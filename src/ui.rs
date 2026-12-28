//! Native macOS menu-bar UI (`NSStatusBar`). No Dock icon.
//!
//! The main thread only draws. A worker thread owns the [`Link`] and does all
//! socket I/O; it leaves each status in a mailbox and wakes the main queue.

use crate::daemon;
use crate::engine::Mode;
use crate::link::Link;
use crate::panel::{self, Change, Control, Preset, Reading};
use crate::protocol::{socket_candidates, DEFAULT_USER_SOCKET};
use crate::safety;
use crate::status::StatusSnapshot;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, ProtocolObject};
use objc2::{define_class, msg_send, sel, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSMenu, NSMenuDelegate, NSMenuItem, NSStatusBar,
    NSStatusItem,
};
use objc2_foundation::{NSObjectProtocol, NSRunLoop, NSRunLoopCommonModes, NSString, NSTimer};
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, sync_channel, Receiver, Sender, SyncSender};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

const STATUS_ITEM_WIDTH: f64 = 30.;
const POLL_INTERVAL: f64 = 2.;
const POLL_TOLERANCE: f64 = 0.5;

unsafe extern "C" {
    fn FBPrefersChinese() -> bool;
    fn FBInstall(button: *mut c_void, menu: *mut c_void, action: extern "C" fn(i32, f64));
    fn FBDisplay(
        temperature: f64,
        rpm: f64,
        threshold: f64,
        mode: i32,
        state: i32,
        surge: bool,
        reply: bool,
        target_rpm: f64,
    );
}

// Called by FBPanel only on the main thread. Commit once at mouse-up, not on
// every drag event. All helper requests are made by run_worker.
extern "C" fn panel_action(action: i32, threshold: f64) {
    let Some(ui) = UI.with(|slot| slot.borrow().clone()) else {
        return;
    };
    if action == 0 {
        ui.poll();
    } else if let Some(change) = panel_change(action, threshold) {
        let _ = ui.ivars().jobs.send(Job::Change(change));
    }
}

// FBAction identifiers are independent of the FBMode display states.
fn panel_change(action: i32, threshold: f64) -> Option<Change> {
    match action {
        1 => Some(Change::Select(Preset::Automatic)),
        2 => Some(Change::Select(Preset::Cooling)),
        3 => Some(Change::Select(Preset::Custom)),
        4 if threshold.is_finite() => Some(Change::Edit(threshold as f32)),
        _ => None,
    }
}

fn panel_mode(status: &StatusSnapshot, preset: Preset) -> i32 {
    if !panel::connected(status) {
        return 0;
    }
    match status.mode.as_str() {
        "auto" => 4,
        "screen" => match preset {
            Preset::Automatic => 1,
            Preset::Cooling => 2,
            Preset::Custom => 5,
        },
        _ => 3,
    }
}

/// The worker only has to stop the in-process engine, which takes milliseconds
/// unless a socket request is still timing out.
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(1);

const SUMMARY_ROWS: usize = 4;
const DETAIL_ROWS: usize = 8;
const MENU_ACTIONS: [Change; 2] = [Change::Select(Preset::Automatic), Change::System];

thread_local! {
    /// Set on the main thread only. Cleared on termination, after which a late
    /// main-queue callback finds nothing to update.
    static UI: RefCell<Option<Retained<FanBarUi>>> = const { RefCell::new(None) };
}

// --- Worker thread ----------------------------------------------------------

enum Job {
    Poll,
    Change(Change),
    /// Release any in-process engine, then acknowledge.
    Shutdown(SyncSender<()>),
}

#[derive(Default)]
struct Mailbox {
    status: Mutex<VecDeque<(Reading, bool)>>,
    poll_queued: AtomicBool,
}

impl Mailbox {
    fn deliver(&self, reading: Reading, reply: bool) {
        self.status
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push_back((reading, reply));
        // SAFETY: the callback takes no context and runs only on the main queue.
        unsafe {
            dispatch_async_f(
                &raw const _dispatch_main_q,
                std::ptr::null_mut(),
                show_status,
            )
        };
    }

    fn take(&self) -> Option<(Reading, bool)> {
        self.status
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .pop_front()
    }
}

fn run_worker(link: Link, jobs: Receiver<Job>, mailbox: Arc<Mailbox>) {
    let mut control = Control::for_user();
    for job in jobs {
        match job {
            Job::Poll => {
                let reading = control.refresh(|r| link.request(r), None, false);
                mailbox.poll_queued.store(false, Ordering::SeqCst);
                mailbox.deliver(reading, false);
            }
            Job::Change(change) => mailbox.deliver(
                control.refresh(|r| link.request(r), Some(change), false),
                true,
            ),
            Job::Shutdown(done) => {
                if control.needs_boost_cleanup() {
                    control.refresh(|r| link.request(r), None, true);
                }
                link.shutdown();
                let _ = done.send(());
                return;
            }
        }
    }
}

// libdispatch is part of libSystem, which every process links.
unsafe extern "C" {
    static _dispatch_main_q: c_void;
    fn dispatch_async_f(
        queue: *const c_void,
        context: *mut c_void,
        work: extern "C" fn(*mut c_void),
    );
}

extern "C" fn show_status(_context: *mut c_void) {
    if MainThreadMarker::new().is_none() {
        return;
    }
    let ui = UI.try_with(|ui| ui.borrow().clone()).ok().flatten();
    if let Some(ui) = ui {
        if let Some((reading, reply)) = ui.ivars().mailbox.take() {
            ui.show(reading, reply);
        }
    }
}

// --- Main thread ------------------------------------------------------------

struct UiIvars {
    language: Language,
    status_item: Retained<NSStatusItem>,
    summary_items: [Retained<NSMenuItem>; SUMMARY_ROWS],
    detail_items: [Retained<NSMenuItem>; DETAIL_ROWS],
    mode_items: [Retained<NSMenuItem>; MENU_ACTIONS.len()],
    jobs: Sender<Job>,
    mailbox: Arc<Mailbox>,
    menu_open: Cell<bool>,
    latest_status: RefCell<Option<StatusSnapshot>>,
    last_tooltip: RefCell<String>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = UiIvars]
    struct FanBarUi;

    unsafe impl NSObjectProtocol for FanBarUi {}

    unsafe impl NSMenuDelegate for FanBarUi {
        #[unsafe(method(menuWillOpen:))]
        fn menu_will_open(&self, _menu: &NSMenu) {
            self.ivars().menu_open.set(true);
            self.render_menu();
            self.poll();
        }

        #[unsafe(method(menuDidClose:))]
        fn menu_did_close(&self, _menu: &NSMenu) {
            self.ivars().menu_open.set(false);
        }
    }

    impl FanBarUi {
        #[unsafe(method(tick:))]
        fn tick(&self, _timer: Option<&AnyObject>) {
            if safety::restore_requested() {
                self.terminate();
                return;
            }
            self.poll();
        }

        #[unsafe(method(selectMode:))]
        fn select_mode(&self, sender: &NSMenuItem) {
            if let Some(change) = MENU_ACTIONS.get(sender.tag() as usize) {
                let _ = self.ivars().jobs.send(Job::Change(*change));
            }
        }

        #[unsafe(method(quit:))]
        fn quit(&self, _sender: Option<&AnyObject>) {
            self.terminate();
        }
    }
);

impl FanBarUi {
    fn new(mtm: MainThreadMarker, jobs: Sender<Job>, mailbox: Arc<Mailbox>) -> Retained<Self> {
        let status_item = NSStatusBar::systemStatusBar().statusItemWithLength(STATUS_ITEM_WIDTH);
        // SAFETY: called only on the main thread after AppKit initialization.
        let language = if unsafe { FBPrefersChinese() } {
            Language::Chinese
        } else {
            Language::English
        };
        let titles = language.action_titles();
        let this = Self::alloc(mtm).set_ivars(UiIvars {
            language,
            status_item,
            summary_items: std::array::from_fn(|_| info_item(mtm)),
            detail_items: std::array::from_fn(|_| info_item(mtm)),
            mode_items: std::array::from_fn(|index| {
                let item = menu_item(mtm, titles[index]);
                item.setTag(index as isize);
                item.setEnabled(false);
                item
            }),
            jobs,
            mailbox,
            menu_open: Cell::new(false),
            latest_status: RefCell::new(None),
            last_tooltip: RefCell::default(),
        });
        let this: Retained<Self> = unsafe { msg_send![super(this), init] };
        this.build_menu(mtm);
        this.start_timer();
        this
    }

    fn build_menu(&self, mtm: MainThreadMarker) {
        let ivars = self.ivars();
        let menu = new_menu(mtm, "fan");
        for item in &ivars.summary_items {
            menu.addItem(item);
        }
        menu.addItem(&NSMenuItem::separatorItem(mtm));
        for item in &ivars.mode_items {
            unsafe {
                item.setTarget(Some(self));
                item.setAction(Some(sel!(selectMode:)));
            }
            menu.addItem(item);
        }
        menu.addItem(&NSMenuItem::separatorItem(mtm));

        let details_title = ivars.language.text("更多硬件详情", "Hardware details");
        let details = new_menu(mtm, details_title);
        for item in &ivars.detail_items {
            details.addItem(item);
        }
        let details_item = menu_item(mtm, details_title);
        details_item.setSubmenu(Some(&details));
        menu.addItem(&details_item);
        menu.addItem(&NSMenuItem::separatorItem(mtm));

        let quit_item = menu_item(mtm, ivars.language.text("退出 fan", "Quit fan"));
        unsafe {
            quit_item.setTarget(Some(self));
            quit_item.setAction(Some(sel!(quit:)));
        }
        menu.addItem(&quit_item);

        menu.setDelegate(Some(ProtocolObject::from_ref(self)));
        if let Some(button) = ivars.status_item.button(mtm) {
            // The native controller retains the menu and button. It owns the
            // popover lifecycle, not the connection to the helper.
            unsafe {
                FBInstall(
                    Retained::as_ptr(&button).cast_mut().cast(),
                    Retained::as_ptr(&menu).cast_mut().cast(),
                    panel_action,
                );
            }
        }
    }

    /// Common modes keep the timer firing while the menu is open.
    fn start_timer(&self) {
        unsafe {
            let timer = NSTimer::timerWithTimeInterval_target_selector_userInfo_repeats(
                POLL_INTERVAL,
                self,
                sel!(tick:),
                None,
                true,
            );
            timer.setTolerance(POLL_TOLERANCE);
            NSRunLoop::mainRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes);
        }
    }

    /// Ask the worker for a status, unless a request is already on its way.
    fn poll(&self) {
        let ivars = self.ivars();
        if !ivars.mailbox.poll_queued.swap(true, Ordering::SeqCst) {
            let _ = ivars.jobs.send(Job::Poll);
        }
    }

    fn show(&self, reading: Reading, reply: bool) {
        let mut status = reading.status;
        fill_palm_from_sensors(&mut status);
        let mode = panel_mode(&status, reading.preset);
        let state = if reading.failed {
            4
        } else if helper_reconnecting(&status) {
            1
        } else if !status.smc_writable {
            2
        } else if !panel::adjustable(&status) {
            3
        } else {
            0
        };
        let exhaust = status.temps.exhaust_c.map(f64::from).unwrap_or(f64::NAN);
        let rpm = status.display_rpm().map(f64::from).unwrap_or(f64::NAN);
        unsafe {
            FBDisplay(
                exhaust,
                rpm,
                f64::from(reading.threshold),
                mode,
                state,
                reading.boosting,
                reply,
                f64::from(airflow_target(&status)),
            );
        }
        let ivars = self.ivars();
        let hint = ivars.language.tooltip(&status);
        if *ivars.last_tooltip.borrow() != hint {
            if let Some(button) = ivars.status_item.button(self.mtm()) {
                button.setToolTip(Some(&NSString::from_str(&hint)));
            }
            ivars.last_tooltip.replace(hint);
        }
        ivars.latest_status.replace(Some(status));
        if ivars.menu_open.get() {
            self.render_menu();
        }
    }

    fn render_menu(&self) {
        let ivars = self.ivars();
        let latest = ivars.latest_status.borrow();
        let Some(status) = latest.as_ref() else {
            return;
        };
        for (item, title) in ivars
            .summary_items
            .iter()
            .zip(ivars.language.summary_rows(status))
        {
            item.setTitle(&NSString::from_str(&title));
        }
        for (item, title) in ivars
            .detail_items
            .iter()
            .zip(ivars.language.detail_rows(status))
        {
            item.setTitle(&NSString::from_str(&title));
        }
        ivars.mode_items[0].setEnabled(panel::adjustable(status));
        ivars.mode_items[1].setEnabled(panel::connected(status));
        ivars.mode_items[1].setState((panel::connected(status) && status.mode == "auto").into());
    }

    fn terminate(&self) {
        // Holding the reference keeps `self` alive until the process exits.
        let _this = UI.take();
        let (done, finished) = sync_channel(1);
        let _ = self.ivars().jobs.send(Job::Shutdown(done));
        if finished.recv_timeout(SHUTDOWN_TIMEOUT).is_err() && safety::holding_manual() {
            daemon::restore_direct();
        }
        NSApplication::sharedApplication(self.mtm()).terminate(None);
    }
}

fn new_menu(mtm: MainThreadMarker, title: &str) -> Retained<NSMenu> {
    let menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str(title));
    menu.setAutoenablesItems(false);
    menu
}

fn menu_item(mtm: MainThreadMarker, title: &str) -> Retained<NSMenuItem> {
    unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            &NSString::from_str(title),
            None,
            &NSString::from_str(""),
        )
    }
}

fn info_item(mtm: MainThreadMarker) -> Retained<NSMenuItem> {
    let item = menu_item(mtm, "—");
    item.setEnabled(false);
    item
}

// --- Texts ------------------------------------------------------------------

/// Helpers older than the palm fields still list the raw sensors.
fn fill_palm_from_sensors(status: &mut StatusSnapshot) {
    let temps = &mut status.temps;
    if temps.palm_c.is_none() {
        temps.ts0p = temps.key_celsius("Ts0P");
        temps.ts1p = temps.key_celsius("Ts1P");
        temps.palm_c = temps.ts0p.into_iter().chain(temps.ts1p).reduce(f32::max);
    }
}

fn helper_reconnecting(status: &StatusSnapshot) -> bool {
    !status.smc_writable && status.control.contains("Reconnecting")
}

fn temp(value: Option<f32>) -> String {
    match value {
        Some(v) => format!("{v:.0}°C"),
        None => "—".into(),
    }
}

// The helper acknowledges a curve change before the fans finish spinning up.
// Only the animation can use this target. All RPM labels remain tachometer data.
fn airflow_target(status: &StatusSnapshot) -> u32 {
    if status.mode != "screen" || !status.holding_manual || !panel::adjustable(status) {
        return 0;
    }
    status
        .fans
        .iter()
        .filter(|f| f.mode == 1 && f.rpm > 0 && (f.min_rpm..=f.max_rpm).contains(&f.target_rpm))
        .map(|f| f.target_rpm)
        .max()
        .unwrap_or(0)
}

/// Fans hunt by a few RPM around a steady target; the exact values are in the
/// details submenu.
fn round_rpm(rpm: u32) -> u32 {
    (rpm + 25) / 50 * 50
}

#[derive(Clone, Copy)]
enum Language {
    Chinese,
    English,
}

impl Language {
    fn text(self, zh: &'static str, en: &'static str) -> &'static str {
        match self {
            Self::Chinese => zh,
            Self::English => en,
        }
    }

    fn action_titles(self) -> [&'static str; MENU_ACTIONS.len()] {
        [
            self.text("恢复原护屏曲线", "Restore default curve"),
            self.text("交还 macOS 调速", "Return control to macOS"),
        ]
    }

    fn tooltip(self, status: &StatusSnapshot) -> String {
        let rpm = match status.display_rpm() {
            Some(rpm) => format!("{} RPM", round_rpm(rpm)),
            None => "—".into(),
        };
        format!(
            "{} {} · {} {} · {} {rpm} · {}",
            self.text("屏下出风口", "Exhaust"),
            temp(status.temps.exhaust_c),
            self.text("掌托", "Palm rest"),
            temp(status.temps.palm_c),
            self.text("风扇", "Fan"),
            self.mode_name(&status.mode),
        )
    }

    fn summary_rows(self, status: &StatusSnapshot) -> [String; SUMMARY_ROWS] {
        let felt = |value: Option<f32>, label: fn(Self, f32) -> &'static str| match value {
            Some(v) => format!("{} · {}", temp(value), label(self, v)),
            None => "—".into(),
        };
        [
            format!(
                "{}{}",
                self.text("屏下出风口  ", "Exhaust  "),
                felt(status.temps.exhaust_c, Self::exhaust_label)
            ),
            format!(
                "{}{}",
                self.text("掌托触感    ", "Palm rest  "),
                felt(status.temps.palm_c, Self::palm_label)
            ),
            format!(
                "{}{}",
                self.text("风扇转速    ", "Fan speed  "),
                self.fan_summary(status)
            ),
            format!(
                "{}{} · {}",
                self.text("运行状态    ", "Status  "),
                self.mode_name(&status.mode),
                self.control_state(status)
            ),
        ]
    }

    fn detail_rows(self, status: &StatusSnapshot) -> [String; DETAIL_ROWS] {
        let t = &status.temps;
        let curve = if status.curve.is_empty() {
            "—"
        } else {
            &status.curve
        };
        let fin = temp(t.fin_c);
        let (th01, th02) = (temp(t.th01), temp(t.th02));
        [
            format!(
                "CPU        {} {} · {} {}",
                self.text("最高", "Max"),
                temp(t.cpu_max),
                self.text("平均", "Avg"),
                temp(t.cpu_avg)
            ),
            format!("GPU        {}", temp(t.gpu)),
            match self {
                Self::Chinese => format!("散热片     {fin}（Th01 {th01} · Th02 {th02}）"),
                Self::English => format!("Heat sink  {fin} (Th01 {th01} · Th02 {th02})"),
            },
            format!(
                "{}{}",
                self.text("电池       ", "Battery  "),
                temp(t.battery)
            ),
            format!(
                "{} TaLP {} · TaRF {} · TaTP {}",
                self.text("出风口明细", "Exhaust sensors"),
                temp(t.ta_lp),
                temp(t.ta_rf),
                temp(t.ta_tp)
            ),
            format!(
                "{} Ts0P {} · Ts1P {}",
                self.text("掌托明细  ", "Palm sensors"),
                temp(t.ts0p),
                temp(t.ts1p)
            ),
            format!(
                "{}{}",
                self.text("左右风扇   ", "Fans  "),
                self.fan_details(status)
            ),
            format!("{}{curve}", self.text("当前曲线   ", "Current curve  ")),
        ]
    }

    fn fan_pair(self, left: u32, right: u32) -> String {
        format!(
            "{} {left} · {} {right} RPM",
            self.text("左", "Left"),
            self.text("右", "Right")
        )
    }

    fn exhaust_label(self, celsius: f32) -> &'static str {
        match celsius {
            v if v < 38.0 => self.text("凉爽", "Cool"),
            v if v < 42.0 => self.text("温热", "Warm"),
            v if v < 46.0 => self.text("偏热", "Hot"),
            v if v < 60.0 => self.text("较烫", "Very hot"),
            _ => self.text("过热全速", "Overheating"),
        }
    }

    fn palm_label(self, celsius: f32) -> &'static str {
        match celsius {
            v if v < 33.0 => self.text("凉爽", "Cool"),
            v if v < 37.0 => self.text("温热", "Warm"),
            _ => self.text("偏热", "Hot"),
        }
    }

    fn fan_summary(self, status: &StatusSnapshot) -> String {
        let Some(display) = status.display_rpm() else {
            return "—".into();
        };
        if display == 0 {
            return self.text("静止 (0 RPM)", "Stopped (0 RPM)").into();
        }
        match (status.left_rpm(), status.right_rpm()) {
            (Some(l), Some(r)) if l.abs_diff(r) > 250 => self.fan_pair(l, r),
            _ => format!("{} RPM", round_rpm(display)),
        }
    }

    fn fan_details(self, status: &StatusSnapshot) -> String {
        let rpm = match (status.left_rpm(), status.right_rpm()) {
            (Some(l), Some(r)) => self.fan_pair(l, r),
            _ => match status.display_rpm() {
                Some(rpm) => format!("{rpm} RPM"),
                None => return "—".into(),
            },
        };
        // Max mode drives each fan to its own limit. Auto has no target of ours.
        let mut targets: Vec<u32> = status.fans.iter().map(|f| f.target_rpm).collect();
        targets.dedup();
        if targets.iter().all(|t| *t == 0) {
            return rpm;
        }
        let targets: Vec<String> = targets.iter().map(u32::to_string).collect();
        let target = targets.join(" / ");
        match self {
            Self::Chinese => format!("{rpm}（目标 {target}）"),
            Self::English => format!("{rpm} (target {target})"),
        }
    }

    fn mode_name(self, mode: &str) -> &'static str {
        match Mode::parse(mode) {
            Ok(Mode::Auto) => self.text("系统自动", "macOS"),
            Ok(Mode::Cool) => self.text("低温优先", "Early cooling"),
            Ok(Mode::Quiet) => self.text("静音模式", "Quiet"),
            Ok(Mode::Max) => self.text("全速散热", "Max speed"),
            Ok(Mode::Manual) => self.text("手动转速", "Manual speed"),
            Ok(Mode::Curve) => self.text("自定义曲线", "Custom curve"),
            Ok(Mode::Screen) => self.text("护屏模式", "Screen Guard"),
            Err(_) => self.text("模式未知", "Unknown mode"),
        }
    }

    fn control_state(self, status: &StatusSnapshot) -> &'static str {
        if helper_reconnecting(status) {
            self.text("Helper 重连中", "Reconnecting to helper")
        } else if status.smc_writable && status.helper {
            self.text("Helper 控制中", "Helper active")
        } else if status.smc_writable {
            self.text("活跃控制中", "Direct control")
        } else {
            self.text("仅监控（未安装 Helper）", "Read only (no helper)")
        }
    }
}

pub fn run_ui(socket: Option<String>) -> Result<(), String> {
    become_ui_element();
    let mtm = MainThreadMarker::new().ok_or("fanbar ui must run on the main thread")?;
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);

    let candidates = socket_candidates(socket.as_deref());
    let user_socket = socket.unwrap_or_else(|| DEFAULT_USER_SOCKET.to_string());
    // A helper-backed session does not spin up an in-process engine, but
    // still needs a graceful exit to retire any outstanding boost segment.
    safety::install_hooks(Arc::new(|| {}));

    let (jobs, queue) = channel();
    let mailbox = Arc::new(Mailbox::default());
    let ui = FanBarUi::new(mtm, jobs, mailbox.clone());
    UI.set(Some(ui.clone()));
    std::thread::spawn(move || match Link::open(candidates, user_socket) {
        Ok(link) => run_worker(link, queue, mailbox),
        Err(e) => {
            eprintln!("fanbar: {e}");
            safety::request_restore();
        }
    });
    ui.poll();
    app.run();
    Ok(())
}

fn become_ui_element() {
    #[repr(C)]
    struct ProcessSerialNumber {
        high: u32,
        low: u32,
    }
    #[link(name = "ApplicationServices", kind = "framework")]
    unsafe extern "C" {
        fn TransformProcessType(psn: *const ProcessSerialNumber, transform: u32) -> i32;
    }
    const K_CURRENT_PROCESS: u32 = 2;
    const K_PROCESS_TRANSFORM_TO_UI_ELEMENT: u32 = 4;
    let psn = ProcessSerialNumber {
        high: 0,
        low: K_CURRENT_PROCESS,
    };
    unsafe {
        TransformProcessType(&psn, K_PROCESS_TRANSFORM_TO_UI_ELEMENT);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::curve::Curve;
    use crate::hardware::FanState;
    use crate::sensors::{MockSensors, SensorKind, SensorReading};

    fn status(exhaust: Option<f32>, rpms: &[u32]) -> StatusSnapshot {
        let fans = rpms.iter().enumerate().map(|(id, rpm)| FanState {
            id: id as u8,
            name: String::new(),
            rpm: *rpm,
            min_rpm: 1200,
            max_rpm: 5500,
            target_rpm: 3537,
            mode: 1,
        });
        let mut status = StatusSnapshot::from_parts(
            MockSensors::with_screen_temps(72.0, exhaust, Some(57.0)).snapshot,
            fans.collect(),
            Mode::Screen,
            &Curve::exhaust(),
            true,
            true,
            true,
            true,
            "test",
        );
        status.temps.ts0p = Some(30.0);
        status.temps.ts1p = Some(27.0);
        status.temps.palm_c = Some(30.0);
        status
    }

    #[test]
    fn airflow_uses_only_valid_helper_targets_and_keeps_real_rpm() {
        let mut s = status(Some(39.), &[2800, 2790]);
        s.fans[1].target_rpm = 3780;
        assert_eq!(airflow_target(&s), 3780);
        assert_eq!(s.display_rpm(), Some(2800));
        assert_eq!(Language::Chinese.fan_summary(&s), "2800 RPM");
        s.fans[1].mode = 0;
        assert_eq!(airflow_target(&s), 3537);
        s.fans[0].target_rpm = 6000;
        assert_eq!(airflow_target(&s), 0);
        assert_eq!(airflow_target(&status(Some(39.), &[0])), 0);
        assert_eq!(airflow_target(&status(None, &[2800])), 0);
        s.fans[0].target_rpm = 3780;
        s.holding_manual = false;
        assert_eq!(airflow_target(&s), 0);
        s.holding_manual = true;
        s.mode = "auto".into();
        assert_eq!(airflow_target(&s), 0);
        s.mode = "screen".into();
        s.helper = false;
        assert_eq!(airflow_target(&s), 0);
    }

    #[test]
    fn native_preset_actions_and_display_modes_have_separate_ids() {
        let mut s = status(Some(40.), &[2000]);
        for (action, preset, mode) in [
            (1, Preset::Automatic, 1),
            (2, Preset::Cooling, 2),
            (3, Preset::Custom, 5),
        ] {
            assert!(matches!(panel_change(action, 50.), Some(Change::Select(p)) if p == preset));
            assert_eq!(panel_mode(&s, preset), mode);
        }
        assert!(matches!(panel_change(4, 43.5), Some(Change::Edit(43.5))));
        assert!(panel_change(4, f64::NAN).is_none());
        assert!(panel_change(5, 50.).is_none());
        s.mode = "auto".into();
        assert_eq!(panel_mode(&s, Preset::Custom), 4);
        s.mode = "manual".into();
        assert_eq!(panel_mode(&s, Preset::Custom), 3);
        s.helper = false;
        assert_eq!(panel_mode(&s, Preset::Custom), 0);
    }

    #[test]
    fn popover_does_not_substitute_cpu_or_assume_system_control() {
        assert!(!panel::adjustable(&status(None, &[2900])));
        assert!(panel::adjustable(&status(Some(42.), &[2900])));
        let mut offline = status(Some(50.0), &[]);
        offline.smc_writable = false;
        let offline = offline.without_helper(true);
        assert!(!panel::adjustable(&offline));
        assert!(Language::Chinese.summary_rows(&offline)[3].ends_with("模式未知 · Helper 重连中"));
    }

    #[test]
    fn summary_and_details_read_as_designed() {
        let status = status(Some(41.0), &[3552, 3547]);
        assert_eq!(
            Language::Chinese.tooltip(&status),
            "屏下出风口 41°C · 掌托 30°C · 风扇 3550 RPM · 护屏模式"
        );
        assert_eq!(
            Language::Chinese.summary_rows(&status),
            [
                "屏下出风口  41°C · 温热",
                "掌托触感    30°C · 凉爽",
                "风扇转速    3550 RPM",
                "运行状态    护屏模式 · Helper 控制中",
            ]
        );
        assert_eq!(
            Language::Chinese.detail_rows(&status),
            [
                "CPU        最高 72°C · 平均 71°C",
                "GPU        68°C",
                "散热片     57°C（Th01 56°C · Th02 57°C）",
                "电池       31°C",
                "出风口明细 TaLP 41°C · TaRF 41°C · TaTP 41°C",
                "掌托明细   Ts0P 30°C · Ts1P 27°C",
                "左右风扇   左 3552 · 右 3547 RPM（目标 3537）",
                "当前曲线   38:1600,42:2200,46:3000,50:4000",
            ]
        );
    }

    #[test]
    fn english_menu_and_tooltip_use_the_same_measurements() {
        let en = Language::English;
        let status = status(Some(41.0), &[3552, 3547]);
        assert_eq!(
            en.action_titles(),
            ["Restore default curve", "Return control to macOS"]
        );
        assert_eq!(
            en.tooltip(&status),
            "Exhaust 41°C · Palm rest 30°C · Fan 3550 RPM · Screen Guard"
        );
        assert_eq!(
            en.summary_rows(&status),
            [
                "Exhaust  41°C · Warm",
                "Palm rest  30°C · Cool",
                "Fan speed  3550 RPM",
                "Status  Screen Guard · Helper active",
            ]
        );
        assert_eq!(
            en.detail_rows(&status),
            [
                "CPU        Max 72°C · Avg 71°C",
                "GPU        68°C",
                "Heat sink  57°C (Th01 56°C · Th02 57°C)",
                "Battery  31°C",
                "Exhaust sensors TaLP 41°C · TaRF 41°C · TaTP 41°C",
                "Palm sensors Ts0P 30°C · Ts1P 27°C",
                "Fans  Left 3552 · Right 3547 RPM (target 3537)",
                "Current curve  38:1600,42:2200,46:3000,50:4000",
            ]
        );
    }

    #[test]
    fn english_menu_distinguishes_missing_stopped_and_offline() {
        let en = Language::English;
        let mut offline = status(None, &[]);
        offline.smc_writable = false;
        let offline = offline.without_helper(true);
        assert_eq!(en.summary_rows(&offline)[0], "Exhaust  —");
        assert_eq!(
            en.summary_rows(&offline)[3],
            "Status  Unknown mode · Reconnecting to helper"
        );
        assert_eq!(en.fan_summary(&status(None, &[0, 0])), "Stopped (0 RPM)");
        assert_eq!(
            en.fan_summary(&status(None, &[3000, 3251])),
            "Left 3000 · Right 3251 RPM"
        );
        assert_eq!(en.mode_name("auto"), "macOS");
    }

    #[test]
    fn fan_row_covers_missing_stopped_and_uneven_fans() {
        assert_eq!(Language::Chinese.fan_summary(&status(None, &[])), "—");
        assert_eq!(Language::Chinese.fan_details(&status(None, &[])), "—");
        assert_eq!(
            Language::Chinese.fan_summary(&status(None, &[0, 0])),
            "静止 (0 RPM)"
        );
        assert_eq!(
            Language::Chinese.fan_summary(&status(None, &[3000, 3251])),
            "左 3000 · 右 3251 RPM"
        );
        assert_eq!(
            Language::Chinese.fan_summary(&status(None, &[3000, 3250])),
            "3250 RPM"
        );
        let mut blast = status(None, &[4300, 4700]);
        blast.fans[1].target_rpm = 4744;
        assert!(Language::Chinese
            .fan_details(&blast)
            .ends_with("（目标 3537 / 4744）"));
    }

    #[test]
    fn heat_labels_switch_at_their_thresholds() {
        let exhaust = [37.9, 38.0, 42.0, 46.0, 60.0].map(|v| Language::Chinese.exhaust_label(v));
        assert_eq!(exhaust, ["凉爽", "温热", "偏热", "较烫", "过热全速"]);
        assert_eq!(
            [32.9, 33.0, 37.0].map(|v| Language::Chinese.palm_label(v)),
            ["凉爽", "温热", "偏热"]
        );
        assert!(Language::Chinese.summary_rows(&status(None, &[]))[0].ends_with("—"));
    }

    #[test]
    fn palm_temperature_falls_back_to_an_older_helpers_sensor_list() {
        let mut old = status(Some(41.0), &[]);
        (old.temps.palm_c, old.temps.ts0p, old.temps.ts1p) = (None, None, None);
        old.temps.sensors.push(SensorReading {
            name: "Ts0P".into(),
            celsius: 31.0,
            kind: SensorKind::PalmRest,
        });
        fill_palm_from_sensors(&mut old);
        assert_eq!((old.temps.palm_c, old.temps.ts0p), (Some(31.0), Some(31.0)));
    }
}
