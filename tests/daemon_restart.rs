//! Drives real `fanbar daemon` processes. They run unprivileged, so AppleSMC is
//! read-only and the fans are never touched.

use fanbar::client::request_at;
use fanbar::config::Config;
use fanbar::curve::Curve;
use fanbar::link::Link;
use fanbar::protocol::{encode_status, Request};
use fanbar::{Mode, StatusSnapshot};
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant};

const CURVE: &str = "35:1800,38:2600,42:3600,46:4300";

struct Fixture {
    dir: PathBuf,
}

impl Fixture {
    /// Short path: Unix socket paths are limited to 104 bytes on macOS.
    fn new(name: &str) -> Self {
        Self::with_mode(name, Mode::Screen)
    }

    fn with_mode(name: &str, mode: Mode) -> Self {
        assert_ne!(
            unsafe { libc::geteuid() },
            0,
            "Run daemon integration tests as an unprivileged user"
        );
        let dir = PathBuf::from(format!("/tmp/fanbar-{name}-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let config = Config {
            mode,
            ..Config::default()
        };
        config.save_to(&dir.join("config.json")).unwrap();
        Self { dir }
    }

    fn set_exhaust_curve(&self, spec: &str) {
        let path = self.path("config.json");
        let mut config = Config::load_from(Path::new(&path)).unwrap();
        config.exhaust_curve = Curve::parse(spec).unwrap();
        config.save_to(Path::new(&path)).unwrap();
    }

    fn path(&self, name: &str) -> String {
        self.dir.join(name).to_str().unwrap().into()
    }

    fn start_daemon(&self) -> Daemon {
        let socket = self.path("helper.sock");
        let child = Command::new(env!("CARGO_BIN_EXE_fanbar"))
            .args(["daemon", "--socket", &socket])
            .env("FANBAR_CONFIG", self.path("config.json"))
            .spawn()
            .unwrap();
        let daemon = Daemon(child);
        wait_for("daemon to answer", || {
            request_at(&socket, &Request::status()).is_ok()
        });
        daemon
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

struct Daemon(Child);

impl Daemon {
    fn terminate(mut self) {
        unsafe { libc::kill(self.0.id() as i32, libc::SIGTERM) };
        assert!(self.0.wait().unwrap().success());
    }

    /// SIGTERM must wake kqueue immediately. Polling here is only the test's
    /// own wait; the daemon is not allowed a 50 ms tick or an SA_RESTART hang.
    fn sigterm_within(mut self, limit: Duration) -> Duration {
        let started = Instant::now();
        let deadline = started + limit;
        unsafe { libc::kill(self.0.id() as i32, libc::SIGTERM) };
        let status = loop {
            if let Some(status) = self.0.try_wait().unwrap() {
                break status;
            }
            assert!(
                Instant::now() < deadline,
                "daemon still running {limit:?} after SIGTERM"
            );
            std::thread::sleep(Duration::from_millis(10));
        };
        let elapsed = started.elapsed();
        assert!(status.success(), "daemon exited {status:?}");
        assert!(elapsed < limit, "SIGTERM took {elapsed:?}");
        elapsed
    }

    fn crash(mut self) {
        self.0.kill().unwrap();
        self.0.wait().unwrap();
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn wait_for(what: &str, mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !ready() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn assert_screen_guard(status: &StatusSnapshot) {
    assert_eq!(status.source, "daemon");
    assert_eq!(status.mode, "screen");
    assert_eq!(status.exhaust_curve, CURVE);
}

#[test]
fn mode_and_curve_survive_restart_and_crash() {
    let fixture = Fixture::new("persist");
    let socket = fixture.path("helper.sock");

    let daemon = fixture.start_daemon();
    let status = request_at(&socket, &Request::exhaust_curve(CURVE)).unwrap();
    assert!(status.ok, "{:?}", status.error);
    daemon.terminate();
    assert!(!Path::new(&socket).exists());

    let daemon = fixture.start_daemon();
    assert_screen_guard(&request_at(&socket, &Request::status()).unwrap());
    daemon.crash();

    let _daemon = fixture.start_daemon();
    assert_screen_guard(&request_at(&socket, &Request::status()).unwrap());
}

/// The 2026-12-24 failure: the app was launched before the helper was installed
/// and stayed on its own Monitor Only engine all night.
#[test]
fn ui_link_adopts_a_late_helper_and_reconnects_after_a_crash() {
    let fixture = Fixture::new("link");
    let mut config = Config::load_from(Path::new(&fixture.path("config.json"))).unwrap();
    config.exhaust_curve = Curve::parse(CURVE).unwrap();
    config
        .save_to(Path::new(&fixture.path("config.json")))
        .unwrap();
    let user_socket = fixture.path("user.sock");
    let candidates = vec![fixture.path("helper.sock"), user_socket.clone()];

    let link = Link::open(candidates, user_socket.clone()).unwrap();
    assert_eq!(link.request(&Request::status()).source, "ui");
    assert!(Path::new(&user_socket).exists());

    let daemon = fixture.start_daemon();
    assert_screen_guard(&link.request(&Request::status()));
    wait_for("the local engine to stop", || {
        !Path::new(&user_socket).exists()
    });

    daemon.crash();
    assert_eq!(link.request(&Request::status()).source, "local");

    let _daemon = fixture.start_daemon();
    assert_screen_guard(&link.request(&Request::status()));

    // Quitting the app leaves the helper in the user's mode.
    link.shutdown();
    let socket = fixture.path("helper.sock");
    assert_screen_guard(&request_at(&socket, &Request::status()).unwrap());
}

#[test]
fn status_summary_is_compact_and_full_includes_sensors() {
    let fixture = Fixture::new("summary");
    fixture.set_exhaust_curve(CURVE);
    let socket = fixture.path("helper.sock");
    let daemon = fixture.start_daemon();

    let summary = request_at(&socket, &Request::status_summary()).unwrap();
    assert!(summary.ok, "{:?}", summary.error);
    assert!(summary.temps.sensors.is_empty());
    let encoded = encode_status(&summary).unwrap();
    assert!(
        encoded.len() < 2048,
        "summary json was {} bytes",
        encoded.len()
    );
    assert_eq!(summary.mode, "screen");
    assert_eq!(summary.exhaust_curve, CURVE);

    let full = request_at(&socket, &Request::status_full()).unwrap();
    assert!(full.ok, "{:?}", full.error);
    if full.hardware == "available" {
        assert!(
            !full.temps.sensors.is_empty(),
            "full status on available hardware omitted sensors"
        );
    }

    let legacy = request_at(&socket, &Request::status()).unwrap();
    assert!(legacy.ok, "{:?}", legacy.error);
    assert_eq!(legacy.mode, "screen");
    if legacy.hardware == "available" {
        assert!(
            !legacy.temps.sensors.is_empty(),
            "legacy status on available hardware omitted sensors"
        );
    }

    daemon.terminate();
}

#[test]
fn sigterm_shuts_down_promptly_under_kqueue() {
    let fixture = Fixture::new("sigterm");
    let socket = fixture.path("helper.sock");
    let daemon = fixture.start_daemon();
    daemon.sigterm_within(Duration::from_millis(1000));
    assert!(!Path::new(&socket).exists(), "socket file was not removed");
}

#[test]
fn auto_mode_idle_daemon_answers_status_and_mode_switch() {
    let fixture = Fixture::with_mode("auto", Mode::Auto);
    let socket = fixture.path("helper.sock");
    let daemon = fixture.start_daemon();

    let summary = request_at(&socket, &Request::status_summary()).unwrap();
    assert!(summary.ok, "{:?}", summary.error);
    assert_eq!(summary.mode, "auto");
    assert!(summary.temps.sensors.is_empty());

    let full = request_at(&socket, &Request::status_full()).unwrap();
    assert!(full.ok, "{:?}", full.error);
    assert_eq!(full.mode, "auto");

    // An unprivileged daemon stays monitor-only, so a mode command is answered
    // and refused rather than applied. The idle loop must still wake for it.
    let switched = request_at(&socket, &Request::mode(Mode::Screen)).unwrap();
    assert!(!switched.ok, "monitor-only daemon applied a mode change");
    assert_eq!(switched.mode, "auto");
    assert_eq!(
        switched.error.as_deref(),
        Some("SMC Control: Monitor Only (Install Helper to Control)")
    );

    daemon.sigterm_within(Duration::from_millis(1000));
    assert!(!Path::new(&socket).exists(), "socket file was not removed");
}
