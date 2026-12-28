//! Command-line interface for humans and local AI agents.

use crate::client;
use crate::daemon;
use crate::engine::{self, Mode};
use crate::format::human_status;
use crate::protocol::Request;
use crate::status::{helper_installed, StatusSnapshot};
use clap::{Parser, Subcommand};

#[derive(Debug, Parser)]
#[command(
    name = "fanbar",
    about = "Native macOS menu-bar thermal and fan controller",
    version
)]
struct Cli {
    /// Override the Unix socket path (also FANBAR_SOCKET).
    #[arg(long, global = true)]
    socket: Option<String>,

    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Run the native menu-bar app (default).
    Ui,
    /// Print live telemetry.
    Status {
        /// Emit JSON instead of human-readable text.
        #[arg(long)]
        json: bool,
    },
    /// Switch cooling mode: auto, cool, quiet, screen, or max.
    Mode { mode: String },
    /// Pin a manual fan RPM (clamped to hardware min..max).
    Rpm { rpm: u32 },
    /// Set and persist a custom fan curve, e.g. 55:2200,65:3000,75:4200,85:5800
    Curve { spec: String },
    /// Set and persist the Screen Guard exhaust curve.
    #[command(name = "exhaust-curve")]
    ExhaustCurve { spec: String },
    /// Run the SMC control loop and Unix socket server.
    Daemon,
}

pub fn cli_main() -> Result<(), String> {
    let cli = Cli::parse();
    match cli.command {
        None | Some(Command::Ui) => {
            #[cfg(target_os = "macos")]
            {
                crate::ui::run_ui(cli.socket)
            }
            #[cfg(not(target_os = "macos"))]
            {
                Err("fanbar ui requires macOS".into())
            }
        }
        Some(Command::Status { json }) => cmd_status(cli.socket.as_deref(), json),
        Some(Command::Mode { mode }) => cmd_mode(cli.socket.as_deref(), &mode),
        Some(Command::Rpm { rpm }) => cmd_rpm(cli.socket.as_deref(), rpm),
        Some(Command::Curve { spec }) => cmd_curve(cli.socket.as_deref(), &spec),
        Some(Command::ExhaustCurve { spec }) => cmd_exhaust_curve(cli.socket.as_deref(), &spec),
        Some(Command::Daemon) => daemon::run_daemon(cli.socket, crate::smc::is_root()),
    }
}

fn cmd_status(socket: Option<&str>, json: bool) -> Result<(), String> {
    // Human text never prints the sensor list, so the summary stays a few hundred
    // bytes. `--json` always asks for a fresh full dump.
    let req = if json {
        Request::status_full()
    } else {
        Request::status_summary()
    };
    let status = match client::request(socket, &req) {
        Ok(status) => status,
        Err(_) => engine::local_snapshot().without_helper(helper_installed()),
    };
    print_status(&status, json);
    if status.ok {
        Ok(())
    } else {
        Err(status.error.unwrap_or_else(|| "status failed".into()))
    }
}

fn cmd_mode(socket: Option<&str>, mode: &str) -> Result<(), String> {
    let parsed = Mode::parse(mode).map_err(|e| e.to_string())?;
    let status = client::request(socket, &Request::mode(parsed))?;
    print_status(&status, false);
    if status.ok {
        Ok(())
    } else {
        Err(status.error.unwrap_or_else(|| "mode change failed".into()))
    }
}

fn cmd_rpm(socket: Option<&str>, rpm: u32) -> Result<(), String> {
    let status = client::request(socket, &Request::rpm(rpm))?;
    print_status(&status, false);
    if status.ok {
        Ok(())
    } else {
        Err(status.error.unwrap_or_else(|| "rpm change failed".into()))
    }
}

fn cmd_curve(socket: Option<&str>, spec: &str) -> Result<(), String> {
    crate::curve::Curve::parse(spec).map_err(|e| e.to_string())?;
    match client::request(socket, &Request::curve(spec)) {
        Ok(status) => {
            print_status(&status, false);
            if status.ok {
                Ok(())
            } else {
                Err(status.error.unwrap_or_else(|| "curve change failed".into()))
            }
        }
        Err(_) => {
            // Persist even if no daemon is running so the next launch picks it up.
            let mut config = crate::config::Config::load().unwrap_or_default();
            config.custom_curve =
                Some(crate::curve::Curve::parse(spec).map_err(|e| e.to_string())?);
            config.save()?;
            println!("saved curve to {}", crate::config::Config::path().display());
            Ok(())
        }
    }
}

fn cmd_exhaust_curve(socket: Option<&str>, spec: &str) -> Result<(), String> {
    crate::curve::Curve::parse(spec).map_err(|e| e.to_string())?;
    match client::request(socket, &Request::exhaust_curve(spec)) {
        Ok(status) => {
            print_status(&status, false);
            if status.ok {
                Ok(())
            } else {
                Err(status
                    .error
                    .unwrap_or_else(|| "exhaust curve change failed".into()))
            }
        }
        Err(_) => {
            let mut config = crate::config::Config::load().unwrap_or_default();
            config.exhaust_curve = crate::curve::Curve::parse(spec).map_err(|e| e.to_string())?;
            config.save()?;
            println!(
                "saved exhaust curve to {}",
                crate::config::Config::path().display()
            );
            Ok(())
        }
    }
}

fn print_status(status: &StatusSnapshot, json: bool) {
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(status).unwrap_or_else(|_| "{}".into())
        );
    } else {
        print!("{}", human_status(status));
    }
}
