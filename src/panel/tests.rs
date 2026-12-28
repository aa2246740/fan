use super::{Change, Control, Preset, Reading};
use crate::curve::Curve;
use crate::protocol::Request;
use crate::sensors::ThermalSnapshot;
use crate::status::{FanStatus, StatusSnapshot};
use std::cell::RefCell;
use std::fs;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use Preset::{Automatic, Cooling, Custom};

const ORIGINAL: &str = "35:1800,38:2600,42:3600,46:4300";

struct TempProfile {
    dir: PathBuf,
}

impl TempProfile {
    fn new(label: &str) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "fanbar-panel-test-{label}-{}-{id}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        Self { dir }
    }

    fn path(&self) -> PathBuf {
        self.dir.join("panel-v5.json")
    }
}

impl Drop for TempProfile {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

#[derive(Clone)]
struct HelperState {
    status: StatusSnapshot,
    requests: Vec<Request>,
    fail_next_curve: bool,
}

/// An in-memory protocol peer. It deliberately implements only the panel's
/// socket-level contract and never opens an SMC device or a real Unix socket.
#[derive(Clone)]
struct MemoryHelper(Rc<RefCell<HelperState>>);

impl MemoryHelper {
    fn new(exhaust_c: f32, curve: &str, mode: &str) -> Self {
        Self(Rc::new(RefCell::new(HelperState {
            status: status(exhaust_c, curve, mode),
            requests: Vec::new(),
            fail_next_curve: false,
        })))
    }

    fn request(&self, request: &Request) -> StatusSnapshot {
        let mut state = self.0.borrow_mut();
        state.requests.push(request.clone());
        match request.op.as_str() {
            "status" | "ping" => state.status.clone(),
            "exhaust_curve" | "exhaust-curve" => {
                if state.fail_next_curve {
                    state.fail_next_curve = false;
                    return disconnected(&state.status, "simulated curve write failure");
                }
                state.status.exhaust_curve = request.resolved_curve().unwrap();
                state.status.curve = state.status.exhaust_curve.clone();
                state.status.clone()
            }
            "mode" => {
                let mode = request.resolved_mode().unwrap();
                state.status.mode = mode.clone();
                state.status.holding_manual = mode == "screen";
                state.status.clone()
            }
            other => panic!("unexpected panel request {other}"),
        }
    }

    fn set_temperature(&self, celsius: f32) {
        self.0.borrow_mut().status.temps.exhaust_c = Some(celsius);
    }

    fn replace_curve_externally(&self, curve: &str) {
        let mut state = self.0.borrow_mut();
        state.status.exhaust_curve = curve.into();
        state.status.curve = curve.into();
    }

    fn disconnect(&self) {
        let mut state = self.0.borrow_mut();
        state.status = disconnected(&state.status, "simulated disconnect");
    }

    fn fail_next_curve(&self) {
        self.0.borrow_mut().fail_next_curve = true;
    }

    fn snapshot(&self) -> StatusSnapshot {
        self.0.borrow().status.clone()
    }

    fn requests(&self) -> Vec<Request> {
        self.0.borrow().requests.clone()
    }

    fn clear_requests(&self) {
        self.0.borrow_mut().requests.clear();
    }
}

fn status(exhaust_c: f32, exhaust_curve: &str, mode: &str) -> StatusSnapshot {
    StatusSnapshot {
        ok: true,
        temps: ThermalSnapshot {
            exhaust_c: Some(exhaust_c),
            ..ThermalSnapshot::default()
        },
        fans: vec![
            FanStatus {
                id: 0,
                name: "Left".into(),
                rpm: 2600,
                min_rpm: 1200,
                max_rpm: 4200,
                target_rpm: 2600,
                mode: 1,
            },
            FanStatus {
                id: 1,
                name: "Right".into(),
                rpm: 2650,
                min_rpm: 1200,
                max_rpm: 4800,
                target_rpm: 2650,
                mode: 1,
            },
        ],
        mode: mode.into(),
        curve: exhaust_curve.into(),
        exhaust_curve: exhaust_curve.into(),
        fin_curve: String::new(),
        screen_cpu_curve: String::new(),
        smc_available: true,
        smc_writable: true,
        helper: true,
        holding_manual: mode == "screen",
        control: "test helper".into(),
        hardware: "available".into(),
        source: "panel-test".into(),
        error: None,
    }
}

fn disconnected(status: &StatusSnapshot, message: &str) -> StatusSnapshot {
    let mut copy = status.clone();
    copy.ok = false;
    copy.helper = false;
    copy.smc_writable = false;
    copy.holding_manual = false;
    copy.fans.clear();
    copy.error = Some(message.into());
    copy
}

fn shifted(original: &str, threshold: f32, cool: bool) -> String {
    let mut curve = Curve::parse(original).unwrap();
    let offset = threshold - 46.0 - if cool { 1.5 } else { 0.0 };
    for point in &mut curve.points {
        point.temp_c += offset;
    }
    curve.spec()
}

fn select(control: &mut Control, helper: &MemoryHelper, preset: Preset) -> Reading {
    control.refresh(|r| helper.request(r), Some(Change::Select(preset)), false)
}

fn edit(control: &mut Control, helper: &MemoryHelper, value: f32) -> Reading {
    control.refresh(|r| helper.request(r), Some(Change::Edit(value)), false)
}

fn poll(control: &mut Control, helper: &MemoryHelper) -> Reading {
    control.refresh(|r| helper.request(r), None, false)
}

fn assert_only_panel_protocol(requests: &[Request]) {
    for request in requests {
        assert!(
            matches!(
                request.op.as_str(),
                "status" | "ping" | "mode" | "exhaust_curve" | "exhaust-curve"
            ),
            "panel sent forbidden command: {:?}",
            request
        );
        assert_ne!(
            request.op, "rpm",
            "panel must never issue a manual RPM command"
        );
        assert_ne!(request.resolved_mode().as_deref(), Some("max"));
        assert_ne!(request.resolved_mode().as_deref(), Some("manual"));
    }
}

#[test]
fn first_refresh_reads_only_and_leaves_the_helper_curve_untouched() {
    let temp = TempProfile::new("first-refresh");
    let helper = MemoryHelper::new(44.0, ORIGINAL, "screen");
    let mut control = Control::load(temp.path());

    let reading = control.refresh(|request| helper.request(request), None, false);

    assert!(!reading.failed);
    assert_eq!(reading.preset, Automatic);
    assert_eq!(reading.threshold, 46.0);
    assert_eq!(helper.snapshot().exhaust_curve, ORIGINAL);
    assert_eq!(helper.requests().len(), 1);
    assert_eq!(helper.requests()[0].op, "status");
    assert!(!temp.path().exists(), "a read must not create a profile");
}

#[test]
fn dragging_rounds_to_half_degrees_and_always_translates_the_original_curve() {
    let temp = TempProfile::new("drag");
    let helper = MemoryHelper::new(44.0, ORIGINAL, "screen");
    let mut control = Control::load(temp.path());

    let half = edit(&mut control, &helper, 46.25);
    assert!(!half.failed);
    assert_eq!(half.threshold, 46.5);
    assert_eq!(
        helper.snapshot().exhaust_curve,
        shifted(ORIGINAL, 46.5, true)
    );

    for threshold in [42.0, 50.0, 46.0] {
        let reading = edit(&mut control, &helper, threshold);
        assert!(!reading.failed);
        assert_eq!(reading.threshold, threshold);
        assert_eq!(
            helper.snapshot().exhaust_curve,
            shifted(ORIGINAL, threshold, true)
        );
    }
    assert_eq!(select(&mut control, &helper, Automatic).preset, Automatic);
    assert_eq!(
        helper.snapshot().exhaust_curve,
        ORIGINAL,
        "returning to automatic must not drift"
    );
    assert_only_panel_protocol(&helper.requests());
}

#[test]
fn threshold_translation_is_monotonic_in_both_directions() {
    let original = "42:1600,44:2000,47:3200,50:4300";
    let temp = TempProfile::new("monotonic");
    let helper = MemoryHelper::new(44.0, original, "screen");
    let mut control = Control::load(temp.path());

    for threshold in [42.0, 42.5, 43.0, 44.0, 46.0, 48.5, 50.0, 48.0, 44.5, 42.0] {
        let reading = edit(&mut control, &helper, threshold);
        assert!(!reading.failed);
        let curve = Curve::parse(&helper.snapshot().exhaust_curve).unwrap();
        assert_eq!(curve.spec(), shifted(original, threshold, true));
        for window in curve.points.windows(2) {
            assert!(window[0].temp_c < window[1].temp_c);
            assert!(window[0].rpm <= window[1].rpm);
        }
    }
}

#[test]
fn cool_boosts_only_above_threshold_then_settles_reenters_and_quits() {
    let temp = TempProfile::new("boost");
    let helper = MemoryHelper::new(48.0, ORIGINAL, "screen");
    let mut control = Control::load(temp.path());

    let start = select(&mut control, &helper, Cooling);
    assert!(!start.failed);
    assert!(start.preset == Cooling && start.boosting && control.needs_boost_cleanup());
    assert_eq!(
        Curve::parse(&helper.snapshot().exhaust_curve)
            .unwrap()
            .points
            .last()
            .unwrap()
            .rpm,
        4800
    );

    helper.clear_requests();
    let while_hot = control.refresh(|request| helper.request(request), None, false);
    assert!(while_hot.boosting && control.needs_boost_cleanup());
    assert_eq!(
        helper.requests().len(),
        1,
        "a live boost must not keep rewriting the curve"
    );

    helper.set_temperature(42.0);
    let settled = control.refresh(|request| helper.request(request), None, false);
    assert!(!settled.boosting && !control.needs_boost_cleanup());
    assert_eq!(
        helper.snapshot().exhaust_curve,
        shifted(ORIGINAL, 42.0, true)
    );

    helper.set_temperature(48.0);
    assert_eq!(select(&mut control, &helper, Automatic).preset, Automatic);
    let reentered = select(&mut control, &helper, Cooling);
    assert!(reentered.boosting && control.needs_boost_cleanup());

    let quitting = control.refresh(|request| helper.request(request), None, true);
    assert!(!quitting.boosting && !control.needs_boost_cleanup());
    assert_eq!(
        helper.snapshot().exhaust_curve,
        shifted(ORIGINAL, 42.0, true)
    );
    assert_only_panel_protocol(&helper.requests());
}

#[test]
fn expired_boost_settles_while_hot_and_does_not_restart_without_a_new_selection() {
    let temp = TempProfile::new("boost-expiry");
    let helper = MemoryHelper::new(48.0, ORIGINAL, "screen");
    let mut control = Control::load(temp.path());

    let starting = select(&mut control, &helper, Cooling);
    assert!(starting.boosting && control.needs_boost_cleanup());

    control.boost_until = Some(std::time::Duration::ZERO);
    helper.clear_requests();

    let settled = control.refresh(|request| helper.request(request), None, false);
    assert!(!settled.failed);
    assert_eq!(settled.preset, Cooling);
    assert!(!settled.boosting);
    assert!(!control.needs_boost_cleanup());
    assert_eq!(
        helper.snapshot().exhaust_curve,
        shifted(ORIGINAL, 42.0, true)
    );

    helper.clear_requests();
    let after = control.refresh(|request| helper.request(request), None, false);
    assert!(!after.failed);
    assert!(!after.boosting);
    assert!(!control.needs_boost_cleanup());
    assert_eq!(helper.requests().len(), 1);
    assert_eq!(helper.requests()[0].op, "status");
    assert_only_panel_protocol(&helper.requests());
}

#[test]
fn system_handoff_then_restore_returns_to_screen_guard_without_max_or_manual() {
    let temp = TempProfile::new("system");
    let helper = MemoryHelper::new(45.0, ORIGINAL, "screen");
    let mut control = Control::load(temp.path());

    assert!(!edit(&mut control, &helper, 44.0).failed);
    let handed_off = control.refresh(
        |request| helper.request(request),
        Some(Change::System),
        false,
    );
    assert!(!handed_off.failed);
    assert_eq!(handed_off.status.mode, "auto");
    assert!(!handed_off.status.holding_manual);
    assert_eq!(handed_off.threshold, 44.0);

    let restored = control.refresh(
        |request| helper.request(request),
        Some(Change::Select(Automatic)),
        false,
    );
    assert!(!restored.failed);
    assert_eq!(restored.status.mode, "screen");
    assert!(restored.status.holding_manual);
    assert_eq!(restored.status.exhaust_curve, ORIGINAL);
    assert_eq!(restored.preset, Automatic);
    assert_eq!(restored.threshold, 44.0);
    assert_only_panel_protocol(&helper.requests());
}

#[test]
fn disconnect_external_change_and_write_failure_do_not_corrupt_the_baseline() {
    let temp = TempProfile::new("recovery");
    let helper = MemoryHelper::new(45.0, ORIGINAL, "screen");
    let mut control = Control::load(temp.path());

    helper.disconnect();
    let disconnected = select(&mut control, &helper, Cooling);
    assert!(disconnected.failed);
    assert_eq!(
        helper.requests().len(),
        1,
        "a disconnected helper receives no write"
    );

    let helper = MemoryHelper::new(45.0, ORIGINAL, "screen");
    let mut control = Control::load(temp.path());
    assert!(!edit(&mut control, &helper, 44.0).failed);
    let external = "37:1700,41:2500,45:3300,49:4100";
    helper.replace_curve_externally(external);
    helper.clear_requests();
    let observed = control.refresh(|request| helper.request(request), None, false);
    assert!(!observed.failed);
    assert_eq!(
        helper.requests().len(),
        1,
        "external changes must be observed, not overwritten"
    );
    assert!(!edit(&mut control, &helper, 47.0).failed);
    assert_eq!(
        helper.snapshot().exhaust_curve,
        shifted(external, 47.0, true)
    );

    let temp = TempProfile::new("write-failure");
    let helper = MemoryHelper::new(48.0, ORIGINAL, "screen");
    let mut control = Control::load(temp.path());
    helper.fail_next_curve();
    let failed = select(&mut control, &helper, Cooling);
    assert!(failed.failed && !failed.boosting);
    assert!(control.boost_until.is_none());
    assert_eq!(helper.snapshot().exhaust_curve, ORIGINAL);

    let recovered = control.refresh(|request| helper.request(request), None, false);
    assert!(!recovered.failed);
    let retry = select(&mut control, &helper, Cooling);
    assert!(!retry.failed && retry.boosting && control.needs_boost_cleanup());
    assert_only_panel_protocol(&helper.requests());
}

#[test]
fn interrupted_boost_is_retired_once_and_an_external_override_is_respected() {
    let temp = TempProfile::new("interrupt");
    let helper = MemoryHelper::new(50.0, ORIGINAL, "screen");
    let mut control = Control::load(temp.path());
    assert!(!edit(&mut control, &helper, 45.5).boosting);
    assert!(select(&mut control, &helper, Cooling).boosting);
    let boost = helper.snapshot().exhaust_curve;
    let mut relaunched = Control::load(temp.path());
    let read = relaunched.refresh(|r| helper.request(r), None, false);
    assert!(!read.boosting && read.preset == Cooling && !read.failed);
    assert_eq!(read.threshold, 45.5);
    assert_eq!(read.status.exhaust_curve, shifted(ORIGINAL, 42.0, true));
    helper.clear_requests();
    helper.replace_curve_externally(&boost);
    let mut relaunched = Control::load(temp.path());
    let read = relaunched.refresh(|r| helper.request(r), None, false);
    assert!(!read.boosting && read.preset == Automatic);
    assert_eq!(read.status.exhaust_curve, boost);
    assert_eq!(helper.requests(), vec![Request::status_summary()]);
}

#[test]
fn unavailable_readings_and_failed_profile_storage_never_write_to_helper() {
    let temp = TempProfile::new("unwritable");
    let helper = MemoryHelper::new(48.0, ORIGINAL, "screen");
    fs::write(temp.path(), b"not a directory").unwrap();
    let mut control = Control::load(temp.path().join("settings.json"));
    assert!(select(&mut control, &helper, Cooling).failed);
    assert_eq!(helper.requests(), vec![Request::status_summary()]);
    let mut control = Control::load(temp.path());
    helper.0.borrow_mut().status.temps.exhaust_c = None;
    assert!(select(&mut control, &helper, Cooling).failed);
    helper.set_temperature(48.);
    helper.0.borrow_mut().status.smc_writable = false;
    assert!(select(&mut control, &helper, Cooling).failed);
    assert!(helper.requests().iter().all(|r| r.op == "status"));
}

#[test]
fn write_that_lost_its_ack_is_reconciled_without_rebasing() {
    let temp = TempProfile::new("lost-ack");
    let helper = MemoryHelper::new(36.0, ORIGINAL, "screen");
    let mut control = Control::load(temp.path());
    assert!(!edit(&mut control, &helper, 48.0).failed);
    let change = Change::Edit(44.0);
    let read = control.refresh(
        |r| {
            let s = helper.request(r);
            if r.op == "exhaust_curve" {
                disconnected(&s, "lost ack")
            } else {
                s
            }
        },
        Some(change),
        false,
    );
    assert!(read.failed);
    let mut relaunched = Control::load(temp.path());
    let read = relaunched.refresh(|r| helper.request(r), None, false);
    assert!(read.preset == Custom && !read.failed);
    assert_eq!(read.threshold, 44.);
    assert_eq!(
        relaunched
            .refresh(
                |r| helper.request(r),
                Some(Change::Select(Automatic)),
                false
            )
            .status
            .exhaust_curve,
        ORIGINAL
    );
}

fn legacy(temp: &TempProfile, threshold: f32, cool: bool, peak: Option<u32>) -> Vec<u8> {
    let json = serde_json::json!({
        "selected": {"original": ORIGINAL, "threshold":threshold, "cool":cool, "peak":peak},
        "previous":null,
    });
    let bytes = serde_json::to_vec(&json).unwrap();
    fs::write(temp.path(), &bytes).unwrap();
    bytes
}

#[test]
fn legacy_slider_is_read_only_until_a_click_and_survives_preset_switches_and_restarts() {
    for (value, expected) in [
        (50., "37.5:1800,40.5:2600,44.5:3600,48.5:4300"),
        (42.5, "30:1800,33:2600,37:3600,41:4300"),
    ] {
        let temp = TempProfile::new("legacy");
        let before = legacy(&temp, value, true, None);
        let helper = MemoryHelper::new(35., expected, "screen");
        let mut control = Control::load(temp.path());
        let r = poll(&mut control, &helper);
        assert_eq!((r.preset, r.threshold), (Custom, value));
        assert_eq!(r.status.exhaust_curve, expected);
        assert_eq!(helper.requests(), vec![Request::status_summary()]);
        assert_eq!(fs::read(temp.path()).unwrap(), before);
        for (preset, spec) in [
            (Automatic, ORIGINAL),
            (Cooling, "29.5:1800,32.5:2600,36.5:3600,40.5:4300"),
            (Custom, expected),
        ] {
            let r = select(&mut control, &helper, preset);
            assert!(!r.failed && !r.boosting);
            assert_eq!((r.preset, r.threshold), (preset, value));
            assert_eq!(r.status.exhaust_curve, spec);
            control = Control::load(temp.path());
            helper.clear_requests();
            let r = poll(&mut control, &helper);
            assert_eq!((r.preset, r.threshold), (preset, value));
            assert_eq!(r.status.exhaust_curve, spec);
            assert_eq!(helper.requests(), vec![Request::status_summary()]);
        }
    }
}

#[test]
fn legacy_auto_preserves_calibration_and_a_step_right_always_delays_cooling() {
    for t in [44., 46., 48.5] {
        let temp = TempProfile::new("legacy-auto");
        let before = legacy(&temp, t, false, None);
        let helper = MemoryHelper::new(35., &shifted(ORIGINAL, t, false), "screen");
        let mut control = Control::load(temp.path());
        let r = poll(&mut control, &helper);
        assert_eq!(r.preset, if t == 46. { Automatic } else { Custom });
        assert_eq!(r.threshold, t);
        assert_eq!(fs::read(temp.path()).unwrap(), before);
        assert_eq!(helper.requests(), vec![Request::status_summary()]);
        let r = select(&mut control, &helper, Custom);
        assert_eq!(r.status.exhaust_curve, shifted(ORIGINAL, t, t == 46.));
        let r = edit(&mut control, &helper, t + 0.5);
        assert_eq!(r.status.exhaust_curve, shifted(ORIGINAL, t + 0.5, t == 46.));
    }
}

#[test]
fn legacy_interrupted_boost_returns_to_its_own_custom_curve() {
    let temp = TempProfile::new("legacy-peak");
    legacy(&temp, 50., true, Some(4800));
    let helper = MemoryHelper::new(
        51.,
        "37.5:1800,40.5:2600,44.5:3600,48.5:4300,50:4300,50.1:4800",
        "screen",
    );
    let mut control = Control::load(temp.path());
    let read = poll(&mut control, &helper);
    assert_eq!((read.preset, read.threshold), (Custom, 50.));
    assert_eq!(read.status.exhaust_curve, shifted(ORIGINAL, 50., true));
    assert!(!read.boosting && !control.needs_boost_cleanup());
}

#[test]
fn identical_curves_still_save_the_selected_preset_without_rewriting_the_helper() {
    for (t, preset) in [(42., Cooling), (47.5, Automatic)] {
        let temp = TempProfile::new("same");
        let helper = MemoryHelper::new(42., ORIGINAL, "screen");
        let mut control = Control::load(temp.path());
        assert_eq!(edit(&mut control, &helper, t).preset, Custom);
        for next in [preset, Custom] {
            helper.clear_requests();
            let r = select(&mut control, &helper, next);
            assert_eq!((r.preset, r.threshold), (next, t));
            assert_eq!(helper.requests(), vec![Request::status_summary()]);
            control = Control::load(temp.path());
            let r = poll(&mut control, &helper);
            assert_eq!((r.preset, r.threshold), (next, t));
            assert!(!r.boosting);
        }
    }
}

#[test]
fn only_cooling_can_start_a_boost_and_leaving_it_immediately_settles() {
    let temp = TempProfile::new("hot");
    let helper = MemoryHelper::new(49., ORIGINAL, "screen");
    let mut control = Control::load(temp.path());
    for t in [50., 45., 42.] {
        let r = edit(&mut control, &helper, t);
        assert_eq!(r.preset, Custom);
        assert!(!r.boosting && !control.needs_boost_cleanup());
        let r = select(&mut control, &helper, Cooling);
        assert!(r.boosting && control.needs_boost_cleanup());
        assert_eq!(r.threshold, t);
        assert!(r.status.exhaust_curve.ends_with("42:4300,42.1:4800"));
        let r = select(&mut control, &helper, Custom);
        assert!(!r.boosting && !control.needs_boost_cleanup());
        assert_eq!(r.status.exhaust_curve, shifted(ORIGINAL, t, true));
    }
    assert_only_panel_protocol(&helper.requests());
}

#[test]
fn rejected_edits_and_disconnect_do_not_replace_the_saved_slider_position() {
    let temp = TempProfile::new("rejected");
    let helper = MemoryHelper::new(36., ORIGINAL, "screen");
    let mut control = Control::load(temp.path());
    for expected in [46., 50.] {
        helper.fail_next_curve();
        let r = edit(&mut control, &helper, 42.5);
        assert!(r.failed);
        assert_eq!(r.threshold, expected);
        control = Control::load(temp.path());
        assert_eq!(poll(&mut control, &helper).threshold, expected);
        assert!(!edit(&mut control, &helper, 50.).failed);
    }
    let before = fs::read(temp.path()).unwrap();
    helper.disconnect();
    let r = edit(&mut control, &helper, 45.);
    assert!(r.failed);
    assert_eq!(r.threshold, 50.);
    assert_eq!(fs::read(temp.path()).unwrap(), before);
}

#[test]
fn rejected_screen_activation_keeps_the_prior_setting_even_if_the_curve_was_staged() {
    // 47.5° has the same curve as Automatic, while 44° requires a write.
    for attempted in [47.5, 44.] {
        let temp = TempProfile::new("rejected-screen");
        let helper = MemoryHelper::new(36., ORIGINAL, "screen");
        let mut control = Control::load(temp.path());
        assert!(!edit(&mut control, &helper, 50.).failed);
        assert!(!select(&mut control, &helper, Automatic).failed);
        let r = control.refresh(|r| helper.request(r), Some(Change::System), false);
        assert_eq!(r.status.mode, "auto");
        let r = control.refresh(
            |r| {
                if r.op == "mode" {
                    disconnected(&helper.snapshot(), "rejected")
                } else {
                    helper.request(r)
                }
            },
            Some(Change::Edit(attempted)),
            false,
        );
        assert!(r.failed);
        assert_eq!(r.threshold, 50.);
        let r = poll(&mut Control::load(temp.path()), &helper);
        assert_eq!(r.status.mode, "auto");
        assert_eq!(r.threshold, 50.);
        let mut control = Control::load(temp.path());
        let r = select(&mut control, &helper, Custom);
        assert_eq!(r.status.exhaust_curve, shifted(ORIGINAL, 50., true));
        assert_eq!(r.status.mode, "screen");
        assert_eq!(r.threshold, 50.);
    }
}

#[test]
fn lost_boost_ack_or_rejected_exit_is_cleaned_on_immediate_quit() {
    for entering in [true, false] {
        let temp = TempProfile::new("quit-lost-ack");
        let helper = MemoryHelper::new(45., ORIGINAL, "screen");
        let mut control = Control::load(temp.path());
        let r = if entering {
            control.refresh(
                |r| {
                    let snap = helper.request(r);
                    if r.op == "exhaust_curve" {
                        disconnected(&snap, "lost ack")
                    } else {
                        snap
                    }
                },
                Some(Change::Select(Cooling)),
                false,
            )
        } else {
            assert!(select(&mut control, &helper, Cooling).boosting);
            helper.fail_next_curve();
            select(&mut control, &helper, Automatic)
        };
        assert!(r.failed && control.needs_boost_cleanup());
        assert!(helper.snapshot().exhaust_curve.ends_with("42.1:4800"));
        let r = control.refresh(|r| helper.request(r), None, true);
        assert!(!r.failed && !control.needs_boost_cleanup());
        assert_eq!(r.status.exhaust_curve, shifted(ORIGINAL, 42., true));
    }
}
