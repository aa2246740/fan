//! fanbar — native Apple Silicon thermal and fan controller.
//!
//! Hardware access is isolated behind traits so curve, safety, protocol, and
//! CLI behaviour can be tested without AppleSMC or HID sensors.

pub mod cli;
pub mod client;
pub mod config;
pub mod curve;
pub mod daemon;
pub mod engine;
pub mod format;
pub mod hardware;
pub mod link;
pub mod protocol;
pub mod safety;
pub mod sensors;
pub mod smc;
pub mod status;

#[cfg(target_os = "macos")]
mod panel;
#[cfg(target_os = "macos")]
pub mod ui;

pub use curve::{Curve, CurvePoint};
pub use engine::{Engine, Mode};
pub use status::StatusSnapshot;

pub fn cli_main() -> Result<(), String> {
    cli::cli_main()
}
