//! Privileged (or user-mode) control loop and Unix-socket server.
//!
//! One control thread does all hardware I/O. It publishes a status after every
//! step, and the socket server answers from that, so a client never waits for
//! a sensor read it did not ask for.

use crate::engine::{Engine, EngineError, Mode};
use crate::hardware;
use crate::protocol::{
    default_bind_socket, encode_status, read_json_line, write_json_line, Request,
    JSON_LINE_BUF_BYTES,
};
use crate::safety;
use crate::sensors::{LiveSensorReader, LiveSensors};
use crate::smc::{self, AbsentSmc, LiveSmc};
use crate::status::StatusSnapshot;
use std::collections::VecDeque;
use std::fs;
use std::io::{self, BufReader, Read};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::fs::{chown, FileTypeExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{sync_channel, SyncSender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, RwLock};
use std::thread;
use std::time::{Duration, Instant};

pub const CONTROL_INTERVAL: Duration = Duration::from_secs(2);
/// An idle (Auto) loop does not refresh by itself, so a status older than one
/// interval is read again on request.
const IDLE_SUMMARY_MAX_AGE: Duration = CONTROL_INTERVAL;
/// While controlling, an older status means the control thread is stuck. Ask it
/// instead of serving stale data forever.
const ACTIVE_SUMMARY_MAX_AGE: Duration = Duration::from_secs(10);
const FULL_MAX_AGE: Duration = Duration::from_secs(10);
const COMMAND_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_QUEUED_COMMANDS: usize = 64;
/// How long the accept loop waits for a request before handing the client to a
/// thread. Local clients write right after connecting.
const INLINE_TIMEOUT: Duration = Duration::from_millis(20);
/// macOS buffers 8 KiB per Unix socket, so a shorter reply cannot block.
const INLINE_REPLY_BYTES: usize = 8 * 1024;

pub enum Backend {
    Live(Engine<LiveSmc, LiveSensorReader>),
    Absent(Engine<AbsentSmc, LiveSensors>),
}

impl Backend {
    pub fn open(helper: bool) -> Self {
        if let Ok(smc) = LiveSmc::open() {
            Backend::Live(Engine::new(smc, LiveSensorReader::default(), helper))
        } else {
            Backend::Absent(Engine::new(AbsentSmc, LiveSensors, helper))
        }
    }

    pub fn snapshot(&mut self, source: &str) -> StatusSnapshot {
        match self {
            Self::Live(engine) => engine.snapshot(source),
            Self::Absent(engine) => engine.snapshot(source),
        }
    }

    pub fn snapshot_full(&mut self, source: &str) -> StatusSnapshot {
        match self {
            Self::Live(engine) => engine.snapshot_full(source),
            Self::Absent(engine) => engine.snapshot_full(source),
        }
    }

    pub fn is_auto_idle(&self) -> bool {
        match self {
            Self::Live(engine) => engine.is_auto_idle(),
            Self::Absent(engine) => engine.is_auto_idle(),
        }
    }

    pub fn tick(&mut self) -> Result<(), EngineError> {
        match self {
            Self::Live(engine) => engine.tick(),
            Self::Absent(engine) => engine.tick(),
        }
    }

    pub fn set_mode(&mut self, mode: Mode) -> Result<StatusSnapshot, EngineError> {
        match self {
            Self::Live(engine) => engine.set_mode(mode),
            Self::Absent(engine) => engine.set_mode(mode),
        }
    }

    pub fn set_rpm(&mut self, rpm: u32) -> Result<StatusSnapshot, EngineError> {
        match self {
            Self::Live(engine) => engine.set_rpm(rpm),
            Self::Absent(engine) => engine.set_rpm(rpm),
        }
    }

    pub fn set_curve(&mut self, spec: &str) -> Result<StatusSnapshot, EngineError> {
        match self {
            Self::Live(engine) => engine.set_curve(spec),
            Self::Absent(engine) => engine.set_curve(spec),
        }
    }

    pub fn set_exhaust_curve(&mut self, spec: &str) -> Result<StatusSnapshot, EngineError> {
        match self {
            Self::Live(engine) => engine.set_exhaust_curve(spec),
            Self::Absent(engine) => engine.set_exhaust_curve(spec),
        }
    }

    pub fn release(&mut self) {
        match self {
            Self::Live(engine) => engine.release_control(),
            Self::Absent(engine) => engine.release_control(),
        }
    }
}

/// A status and its wire form, serialized once.
struct Reply {
    snapshot: StatusSnapshot,
    line: String,
}

impl Reply {
    fn new(snapshot: StatusSnapshot) -> Arc<Self> {
        let line = encode_status(&snapshot).unwrap_or_default();
        Arc::new(Self { snapshot, line })
    }
}

/// What the control thread last saw.
struct Published {
    summary: Arc<Reply>,
    updated_at: Instant,
    auto_idle: bool,
    full: Option<(Instant, Arc<Reply>)>,
}

impl Published {
    fn fresh_summary(&self) -> Option<Arc<Reply>> {
        let max_age = if self.auto_idle {
            IDLE_SUMMARY_MAX_AGE
        } else {
            ACTIVE_SUMMARY_MAX_AGE
        };
        (self.updated_at.elapsed() <= max_age).then(|| self.summary.clone())
    }

    fn fresh_full(&self) -> Option<Arc<Reply>> {
        let (at, reply) = self.full.as_ref()?;
        (at.elapsed() <= FULL_MAX_AGE).then(|| reply.clone())
    }
}

enum Action {
    Mode(Mode),
    Rpm(u32),
    Curve(String),
    ExhaustCurve(String),
    RefreshSummary,
    RefreshFull,
}

struct ControlCmd {
    action: Action,
    reply: SyncSender<Arc<Reply>>,
}

#[derive(Default)]
struct Queue {
    commands: VecDeque<ControlCmd>,
    /// The first status has been published.
    ready: bool,
    /// The control thread is gone; nothing will be answered any more.
    closed: bool,
}

enum Event {
    Command(ControlCmd),
    Tick,
    Stop,
}

pub struct Shared {
    /// Locked only by the control thread, plus shutdown and the panic hook.
    pub backend: Mutex<Backend>,
    /// Set through [`Shared::shutdown`], which also wakes the control thread.
    pub stop: AtomicBool,
    pub source: String,
    queue: Mutex<Queue>,
    queue_changed: Condvar,
    published: RwLock<Option<Arc<Published>>>,
    /// Hits end-of-file when the control thread ends, even by panic, because
    /// the thread owns the other end.
    exit_read: UnixStream,
    exit_write: Mutex<Option<UnixStream>>,
}

impl Shared {
    pub fn new(helper: bool, source: &str) -> Arc<Self> {
        let (exit_read, exit_write) = UnixStream::pair().expect("control exit pipe");
        Arc::new(Self {
            backend: Mutex::new(Backend::open(helper)),
            stop: AtomicBool::new(false),
            source: source.to_string(),
            queue: Mutex::default(),
            queue_changed: Condvar::new(),
            published: RwLock::new(None),
            exit_read,
            exit_write: Mutex::new(Some(exit_write)),
        })
    }

    /// A thread that panicked must not stop fan control for good.
    pub fn lock(&self) -> MutexGuard<'_, Backend> {
        self.backend.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn queue(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Start the control thread, once, and wait for its first status.
    pub fn start(self: &Arc<Self>) {
        let exit = self
            .exit_write
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(exit) = exit {
            let thread = ControlThread {
                shared: self.clone(),
                _exit: exit,
            };
            thread::spawn(move || thread.run());
        }
        let mut queue = self.queue();
        while !queue.ready && !queue.closed {
            queue = self
                .queue_changed
                .wait(queue)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    pub fn handle(self: &Arc<Self>, req: &Request) -> StatusSnapshot {
        self.reply(req).snapshot.clone()
    }

    fn reply(self: &Arc<Self>, req: &Request) -> Arc<Reply> {
        self.start();
        if let Some(reply) = self.cached_reply(req) {
            return reply;
        }
        match parse_action(req) {
            Ok(action) => self.submit(action),
            Err(err) => self.failure(err.to_string()),
        }
    }

    /// The answer to a status request, if a recent enough one is published.
    fn cached_reply(&self, req: &Request) -> Option<Arc<Reply>> {
        if !is_status(req) {
            return None;
        }
        let published = self.published()?;
        match req.detail.as_deref() {
            Some("summary") => published.fresh_summary(),
            Some("full") => None,
            _ => published.fresh_full(),
        }
    }

    fn published(&self) -> Option<Arc<Published>> {
        self.published
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn submit(&self, action: Action) -> Arc<Reply> {
        let (reply, answer) = sync_channel(1);
        {
            let mut queue = self.queue();
            if queue.closed {
                drop(queue);
                return self.failure("control loop stopped");
            }
            if queue.commands.len() >= MAX_QUEUED_COMMANDS {
                drop(queue);
                return self.failure("control loop is busy");
            }
            queue.commands.push_back(ControlCmd { action, reply });
            self.queue_changed.notify_all();
        }
        answer
            .recv_timeout(COMMAND_TIMEOUT)
            .unwrap_or_else(|_| self.failure("control loop did not answer"))
    }

    fn failure(&self, message: impl Into<String>) -> Arc<Reply> {
        let snapshot = match self.published() {
            Some(published) => with_error(published.summary.snapshot.clone(), message),
            None => StatusSnapshot::error(message),
        };
        Reply::new(snapshot)
    }

    /// Block until there is something for the control thread to do. A due tick
    /// goes before queued commands, so clients cannot starve fan control.
    fn next_event(&self, auto_idle: bool, next_tick: Instant) -> Event {
        let mut queue = self.queue();
        loop {
            if self.stop.load(Ordering::SeqCst) || safety::restore_requested() {
                return Event::Stop;
            }
            let wait = next_tick.saturating_duration_since(Instant::now());
            if !auto_idle && wait.is_zero() {
                return Event::Tick;
            }
            if let Some(command) = queue.commands.pop_front() {
                return Event::Command(command);
            }
            queue = if auto_idle {
                self.queue_changed
                    .wait(queue)
                    .unwrap_or_else(PoisonError::into_inner)
            } else {
                self.queue_changed
                    .wait_timeout(queue, wait)
                    .unwrap_or_else(PoisonError::into_inner)
                    .0
            };
        }
    }

    /// Stop the control thread and return the fans to macOS.
    pub fn shutdown(&self) {
        self.stop.store(true, Ordering::SeqCst);
        let never_started = self
            .exit_write
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
            .is_some();
        let mut queue = self.queue();
        queue.closed |= never_started;
        self.queue_changed.notify_all();
        let (queue, _) = self
            .queue_changed
            .wait_timeout_while(queue, COMMAND_TIMEOUT, |queue| !queue.closed)
            .unwrap_or_else(PoisonError::into_inner);
        let closed = queue.closed;
        drop(queue);
        if closed {
            self.lock().release();
        } else {
            // Stuck in a hardware call while holding the backend.
            restore_direct();
        }
    }
}

fn with_error(mut snapshot: StatusSnapshot, message: impl Into<String>) -> StatusSnapshot {
    snapshot.ok = false;
    snapshot.error = Some(message.into());
    snapshot
}

fn is_status(req: &Request) -> bool {
    matches!(req.op.as_str(), "status" | "ping")
}

fn parse_action(req: &Request) -> Result<Action, EngineError> {
    let required = |what: &str| EngineError::Hardware(format!("{what} value required"));
    match req.op.as_str() {
        _ if is_status(req) => Ok(match req.detail.as_deref() {
            Some("summary") => Action::RefreshSummary,
            _ => Action::RefreshFull,
        }),
        "mode" => Mode::parse(&req.resolved_mode().unwrap_or_default()).map(Action::Mode),
        "rpm" => req
            .resolved_rpm()
            .map(Action::Rpm)
            .ok_or_else(|| required("rpm")),
        "curve" => req
            .resolved_curve()
            .map(Action::Curve)
            .ok_or_else(|| required("curve")),
        "exhaust_curve" | "exhaust-curve" => req
            .resolved_curve()
            .map(Action::ExhaustCurve)
            .ok_or_else(|| required("exhaust curve")),
        other => Err(EngineError::Hardware(format!("unknown op {other}"))),
    }
}

/// The only thread that touches the hardware after startup.
struct ControlThread {
    shared: Arc<Shared>,
    /// Closing this wakes the socket server; see [`Shared::exit_read`].
    _exit: UnixStream,
}

impl Drop for ControlThread {
    /// Runs on every way out, including a panic, so no client waits forever.
    fn drop(&mut self) {
        let mut queue = self.shared.queue();
        queue.closed = true;
        queue.commands.clear();
        self.shared.queue_changed.notify_all();
    }
}

impl ControlThread {
    fn run(self) {
        let shared = &self.shared;
        let mut last_error = None;
        let mut next_tick = Instant::now();
        let mut event = if safety::restore_requested() {
            Event::Stop
        } else {
            Event::Tick
        };
        loop {
            let mut backend = shared.lock();
            match event {
                Event::Stop => {
                    backend.release();
                    return;
                }
                Event::Tick => {
                    next_tick = Instant::now() + CONTROL_INTERVAL;
                    let error = control_tick(&mut backend);
                    if error != last_error {
                        if let Some(err) = &error {
                            eprintln!("fanbar control: {err}");
                        }
                        last_error = error;
                    }
                    let full = if shared.published().is_none() {
                        // The first reading of a session covers every sensor.
                        Full::Set(Reply::new(backend.snapshot(&shared.source)))
                    } else {
                        Full::Keep
                    };
                    self.publish(&mut backend, full);
                }
                Event::Command(command) => {
                    let reply = self.execute(&mut backend, command.action);
                    // The client may have given up waiting.
                    let _ = command.reply.try_send(reply);
                }
            }
            let auto_idle = backend.is_auto_idle();
            drop(backend);
            event = shared.next_event(auto_idle, next_tick);
        }
    }

    fn execute(&self, backend: &mut Backend, action: Action) -> Arc<Reply> {
        // While idle the last reading may be hours old, and AppleSMC may have
        // appeared or been lost since.
        let current = self.shared.published().and_then(|p| p.fresh_summary());
        if current.is_none() {
            let _ = control_tick(backend);
        }
        let result = match action {
            Action::Mode(mode) => backend.set_mode(mode),
            Action::Rpm(rpm) => backend.set_rpm(rpm),
            Action::Curve(spec) => backend.set_curve(&spec),
            Action::ExhaustCurve(spec) => backend.set_exhaust_curve(&spec),
            Action::RefreshSummary => return self.publish(backend, Full::Keep),
            Action::RefreshFull => {
                let full = Reply::new(backend.snapshot_full(&self.shared.source));
                self.publish(backend, Full::Set(full.clone()));
                return full;
            }
        };
        // A cached full status would still show the old mode or curve.
        self.publish(backend, Full::Clear);
        Reply::new(match result {
            Ok(status) => status,
            Err(err) => with_error(backend.snapshot(&self.shared.source), err.to_string()),
        })
    }

    /// Make the current state visible to clients. Returns the summary.
    fn publish(&self, backend: &mut Backend, full: Full) -> Arc<Reply> {
        let shared = &self.shared;
        let summary = Reply::new(backend.snapshot(&shared.source).to_summary());
        let full = match full {
            Full::Keep => shared.published().and_then(|p| p.full.clone()),
            Full::Clear => None,
            Full::Set(reply) => Some((Instant::now(), reply)),
        };
        let published = Arc::new(Published {
            summary: summary.clone(),
            updated_at: Instant::now(),
            auto_idle: backend.is_auto_idle(),
            full,
        });
        *shared
            .published
            .write()
            .unwrap_or_else(PoisonError::into_inner) = Some(published);
        let mut queue = shared.queue();
        if !queue.ready {
            queue.ready = true;
            shared.queue_changed.notify_all();
        }
        summary
    }
}

/// What happens to the cached full status when a new state is published.
enum Full {
    Keep,
    Clear,
    Set(Arc<Reply>),
}

pub fn run_daemon(socket: Option<String>, helper: bool) -> Result<(), String> {
    let path = socket.unwrap_or_else(default_bind_socket);
    // launchd sets the same mask. Set it before any threads are created when
    // invoked as a standalone daemon so bind() never exposes a public socket.
    unsafe { libc::umask(0o077) };
    let shared = Shared::new(helper || smc::is_root(), "daemon");
    install_failsafe(shared.clone());
    let owner = control_uid(
        unsafe { libc::geteuid() },
        std::env::var("FANBAR_CONTROL_UID").ok().as_deref(),
    );
    let listener = listen(&path, owner)?;
    let ready = ReadyFds::watch(&[
        listener.as_raw_fd(),
        safety::signal_wake_fd(),
        shared.exit_read.as_raw_fd(),
    ])
    .map_err(|e| format!("kqueue: {e}"))?;

    // Take the fans only after the socket is ours and the failsafe is armed.
    shared.start();
    eprintln!("fanbar daemon listening on {path}");
    let served = serve(&shared, &listener, &ready, owner);
    let stopping = shared.stop.load(Ordering::SeqCst) || safety::restore_requested();
    shared.shutdown();
    let _ = fs::remove_file(&path);
    if !stopping {
        restore_direct();
        // Exit so launchd (KeepAlive) starts a fresh daemon.
        return Err(match served {
            Ok(()) => "control loop stopped unexpectedly".into(),
            Err(err) => format!("socket server: {err}"),
        });
    }
    Ok(())
}

pub fn spawn_user_server(socket: String, shared: Arc<Shared>) -> Result<(), String> {
    let owner = unsafe { libc::geteuid() };
    let listener = listen(&socket, owner)?;
    let ready = ReadyFds::watch(&[listener.as_raw_fd(), shared.exit_read.as_raw_fd()])
        .map_err(|e| format!("kqueue: {e}"))?;
    thread::spawn(move || {
        shared.start();
        if let Err(err) = serve(&shared, &listener, &ready, owner) {
            eprintln!("fanbar socket server: {err}");
        }
        let _ = fs::remove_file(&socket);
    });
    Ok(())
}

fn listen(path: &str, owner: u32) -> Result<UnixListener, String> {
    bind_socket(path)?;
    let listener = UnixListener::bind(path).map_err(|e| format!("bind {path}: {e}"))?;
    listener
        .set_nonblocking(true)
        .map_err(|e| format!("nonblocking {path}: {e}"))?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))
        .map_err(|e| format!("restrict socket {path}: {e}"))?;
    if owner != unsafe { libc::geteuid() } {
        chown(path, Some(owner), None).map_err(|e| format!("set socket owner {path}: {e}"))?;
    }
    Ok(listener)
}

/// Accept clients until another watched descriptor becomes ready.
fn serve(
    shared: &Arc<Shared>,
    listener: &UnixListener,
    ready: &ReadyFds,
    owner: u32,
) -> io::Result<()> {
    loop {
        if ready.wait()?.iter().any(|fd| *fd != listener.as_raw_fd()) {
            return Ok(());
        }
        match listener.accept() {
            Ok((stream, _)) => {
                if peer_allowed(&stream, owner) {
                    accept_client(shared, stream);
                }
            }
            Err(err)
                if matches!(
                    err.kind(),
                    io::ErrorKind::WouldBlock
                        | io::ErrorKind::Interrupted
                        | io::ErrorKind::ConnectionAborted
                ) => {}
            Err(err) => {
                // Typically out of descriptors; the connection stays pending.
                eprintln!("fanbar accept: {err}");
                thread::sleep(Duration::from_millis(200));
            }
        }
    }
}

/// A kqueue that reports which of a fixed set of descriptors are readable.
struct ReadyFds(OwnedFd);

impl ReadyFds {
    const MAX: usize = 4;

    fn watch(fds: &[RawFd]) -> io::Result<Self> {
        let fd = unsafe { libc::kqueue() };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let queue = unsafe { OwnedFd::from_raw_fd(fd) };
        let changes: Vec<libc::kevent> = fds
            .iter()
            .map(|fd| libc::kevent {
                ident: *fd as usize,
                filter: libc::EVFILT_READ,
                flags: libc::EV_ADD,
                ..Self::empty()
            })
            .collect();
        let added = unsafe {
            libc::kevent(
                queue.as_raw_fd(),
                changes.as_ptr(),
                changes.len() as libc::c_int,
                std::ptr::null_mut(),
                0,
                std::ptr::null(),
            )
        };
        if added < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(queue))
    }

    /// Block until at least one descriptor is readable or at end-of-file.
    fn wait(&self) -> io::Result<Vec<RawFd>> {
        let mut events = [Self::empty(); Self::MAX];
        loop {
            let count = unsafe {
                libc::kevent(
                    self.0.as_raw_fd(),
                    std::ptr::null(),
                    0,
                    events.as_mut_ptr(),
                    events.len() as libc::c_int,
                    std::ptr::null(),
                )
            };
            if count >= 0 {
                let ready = &events[..count as usize];
                return Ok(ready.iter().map(|event| event.ident as RawFd).collect());
            }
            let err = io::Error::last_os_error();
            if err.kind() != io::ErrorKind::Interrupted {
                return Err(err);
            }
        }
    }

    fn empty() -> libc::kevent {
        libc::kevent {
            ident: 0,
            filter: 0,
            flags: 0,
            fflags: 0,
            data: 0,
            udata: std::ptr::null_mut(),
        }
    }
}

/// One control step. Recovers from AppleSMC being absent when launchd starts us
/// early in boot, and from a connection that stopped working (e.g. after wake).
fn control_tick(backend: &mut Backend) -> Option<String> {
    if let Backend::Absent(engine) = backend {
        let helper = engine.helper;
        *backend = Backend::open(helper);
    }
    let mut result = backend.tick();
    if let Backend::Live(engine) = backend {
        if matches!(result, Err(EngineError::Hardware(_))) || engine.lost_hardware() {
            if let Ok(smc) = LiveSmc::open() {
                engine.replace_smc(smc);
                result = engine.tick();
            }
        }
    }
    result.err().map(|err| err.to_string())
}

/// Accepted macOS Unix sockets inherit `O_NONBLOCK` from the listener.
/// A nonblocking `write_all` then stops at the 8 KiB socket buffer and the
/// client sees truncated JSON (`EOF while parsing ... column 8192`).
pub(crate) fn configure_accepted_stream(stream: &UnixStream) {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
}

/// Answer from the published status right here if that cannot block; otherwise
/// hand the client to its own thread, so it cannot delay the next one.
fn accept_client(shared: &Arc<Shared>, mut stream: UnixStream) {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(INLINE_TIMEOUT));
    let _ = stream.set_write_timeout(Some(INLINE_TIMEOUT));
    // One read only: a client that trickles bytes must not hold the loop.
    let mut buf = [0u8; 1024];
    let received = match stream.read(&mut buf) {
        Ok(0) => return,
        Ok(n) => &buf[..n],
        Err(_) => &[],
    };
    if received.ends_with(b"\n") {
        let request = std::str::from_utf8(received).map(Request::decode_line);
        if let Ok(Ok(req)) = request {
            if let Some(reply) = shared.cached_reply(&req) {
                if reply.line.len() < INLINE_REPLY_BYTES {
                    let _ = write_json_line(&mut stream, &reply.line);
                    return;
                }
            }
        }
    }
    let shared = shared.clone();
    let received = received.to_vec();
    let spawned = thread::Builder::new().spawn(move || serve_client(shared, stream, received));
    if let Err(err) = spawned {
        eprintln!("fanbar client thread: {err}");
    }
}

/// `received` is what the accept loop already read from the stream.
fn serve_client(shared: Arc<Shared>, mut stream: UnixStream, received: Vec<u8>) {
    configure_accepted_stream(&stream);
    let mut reader =
        BufReader::with_capacity(JSON_LINE_BUF_BYTES, received.as_slice().chain(&stream));
    let line = match read_json_line(&mut reader) {
        Ok(line) => line,
        Err(_) => return,
    };
    drop(reader);
    let reply = match Request::decode_line(&line) {
        Ok(req) => shared.reply(&req),
        Err(err) => Reply::new(StatusSnapshot::error(err)),
    };
    let _ = write_json_line(&mut stream, &reply.line);
}

fn bind_socket(path: &str) -> Result<(), String> {
    if let Ok(metadata) = fs::symlink_metadata(path) {
        if !metadata.file_type().is_socket() {
            return Err(format!("refusing to replace a non-socket: {path}"));
        }
        match UnixStream::connect(path) {
            Err(e) if e.kind() == io::ErrorKind::ConnectionRefused => {
                fs::remove_file(path).map_err(|e| format!("remove stale socket {path}: {e}"))?;
            }
            _ => return Err(format!("socket already in use or inaccessible: {path}")),
        }
    }
    if let Some(parent) = Path::new(path).parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    Ok(())
}

// A launch daemon can start before login. Pin the installation account in
// the root-owned job instead of guessing the current owner of /dev/console.
fn control_uid(euid: u32, configured: Option<&str>) -> u32 {
    if euid != 0 {
        return euid;
    }
    configured
        .and_then(|text| text.parse::<u32>().ok())
        .filter(|uid| *uid != u32::MAX)
        .unwrap_or(0)
}

fn peer_allowed(stream: &UnixStream, owner: u32) -> bool {
    let mut uid = u32::MAX;
    let mut gid = u32::MAX;
    // Require the kernel's peer identity even if a socket owner changes
    // filesystem permissions after startup. Fail closed on lookup errors.
    let result = unsafe { libc::getpeereid(stream.as_raw_fd(), &mut uid, &mut gid) };
    result == 0 && (uid == 0 || uid == owner)
}

pub fn install_failsafe(shared: Arc<Shared>) {
    safety::install_hooks(Arc::new(move || {
        // Runs in the panic hook, where this thread may already hold the lock.
        if let Ok(mut backend) = shared.backend.try_lock() {
            backend.release();
        } else if let Ok(mut smc) = LiveSmc::open() {
            hardware::restore_auto(&mut smc);
        }
    }));
}

pub fn restore_direct() {
    if let Ok(mut smc) = LiveSmc::open() {
        hardware::restore_auto(&mut smc);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client;
    use crate::protocol::Request;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn installed_access_survives_a_prelogin_restart() {
        assert_eq!(control_uid(0, Some("501")), 501);
        for value in [None, Some(""), Some("bad"), Some("-1"), Some("4294967295")] {
            assert_eq!(control_uid(0, value), 0);
        }
        assert_eq!(control_uid(502, Some("501")), 502);
    }

    #[test]
    fn listener_restricts_each_new_socket_and_checks_peer_identity() {
        let uid = unsafe { libc::geteuid() };
        let path = format!("/tmp/fb-private-{}.sock", std::process::id());
        for _ in 0..2 {
            let listener = listen(&path, uid).unwrap();
            assert_eq!(
                fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
            let _client = UnixStream::connect(&path).unwrap();
            let (stream, _) = listener.accept().unwrap();
            assert!(peer_allowed(&stream, uid));
            if uid != 0 {
                assert!(!peer_allowed(&stream, 0));
            }
        }
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn daemon_socket_status_roundtrip_without_hardware() {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = format!("/tmp/fanbar-test-{stamp}.sock");
        let shared = Shared::new(false, "test");
        spawn_user_server(path.clone(), shared.clone()).unwrap();
        thread::sleep(Duration::from_millis(50));
        let status = client::request_at(&path, &Request::status()).unwrap();
        assert!(status.ok);
        shared.stop.store(true, Ordering::SeqCst);
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn unix_socket_roundtrips_status_larger_than_32kib() {
        use crate::curve::Curve;
        use crate::engine::Mode;
        use crate::protocol::{encode_status, JSON_LINE_BUF_BYTES};
        use crate::sensors::{SensorKind, SensorReading, ThermalSnapshot};
        use std::io::BufReader;
        use std::os::unix::net::UnixListener;

        let mut sensors = Vec::new();
        for i in 0..500 {
            sensors.push(SensorReading {
                name: format!("PMU tdie HID sensor {i:03} with a long product label"),
                celsius: 40.0 + (i % 20) as f32,
                kind: SensorKind::Other,
            });
        }
        let snapshot = StatusSnapshot::from_parts(
            ThermalSnapshot::from_readings(sensors),
            Vec::new(),
            Mode::Screen,
            &Curve::exhaust(),
            true,
            true,
            true,
            false,
            "test-large",
        );
        let payload = encode_status(&snapshot).unwrap();
        assert!(
            payload.len() > 32 * 1024,
            "fixture must exceed 32 KiB, got {}",
            payload.len()
        );

        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = format!("/tmp/fanbar-large-{stamp}.sock");
        let listener = UnixListener::bind(&path).unwrap();
        listener.set_nonblocking(true).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let server_stop = stop.clone();
        let server_payload = payload.clone();
        let server = thread::spawn(move || {
            while !server_stop.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        configure_accepted_stream(&stream);
                        let mut reader = BufReader::with_capacity(JSON_LINE_BUF_BYTES, &stream);
                        let _ = crate::protocol::read_json_line(&mut reader);
                        drop(reader);
                        let _ = crate::protocol::write_json_line(&mut stream, &server_payload);
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => break,
                }
            }
        });

        thread::sleep(Duration::from_millis(30));
        let status = client::request_at(&path, &Request::status()).unwrap();
        assert!(status.ok);
        assert_eq!(status.temps.sensors.len(), 500);
        assert_eq!(status.source, "test-large");
        let roundtrip = encode_status(&status).unwrap();
        assert!(roundtrip.len() > 32 * 1024);

        stop.store(true, Ordering::SeqCst);
        let _ = client::request_at(&path, &Request::status());
        let _ = server.join();
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn backend_stays_usable_after_a_client_thread_panics() {
        let shared = Shared::new(false, "test");
        let poisoner = shared.clone();
        let _ = thread::spawn(move || {
            let _guard = poisoner.backend.lock().unwrap();
            panic!("poison the backend lock");
        })
        .join();
        assert!(shared.backend.is_poisoned());
        assert!(shared.handle(&Request::status()).ok);
        let _ = control_tick(&mut shared.lock());
    }

    /// A served engine that never writes the user's config file.
    fn served(name: &str) -> (Arc<Shared>, String) {
        let path = format!("/tmp/fanbar-{name}-{}.sock", std::process::id());
        let shared = Shared::new(false, "test");
        match &mut *shared.lock() {
            Backend::Live(engine) => engine.persist = false,
            Backend::Absent(engine) => engine.persist = false,
        }
        spawn_user_server(path.clone(), shared.clone()).unwrap();
        shared.start();
        (shared, path)
    }

    #[test]
    fn summary_omits_sensors_and_shutdown_stops_the_server() {
        let (shared, path) = served("summary");
        let summary = client::request_at(&path, &Request::status_summary()).unwrap();
        assert!(summary.ok);
        assert!(summary.temps.sensors.is_empty());
        let full = client::request_at(&path, &Request::status_full()).unwrap();
        assert_eq!(
            full.temps.cpu_max.is_some(),
            summary.temps.cpu_max.is_some()
        );
        assert_eq!(full.temps.sensors.is_empty(), full.temps.cpu_max.is_none());

        shared.shutdown();
        let deadline = Instant::now() + Duration::from_secs(5);
        while Path::new(&path).exists() {
            assert!(Instant::now() < deadline, "server did not stop");
            thread::sleep(Duration::from_millis(5));
        }
        assert!(!shared.handle(&Request::status_full()).ok);
    }

    #[test]
    fn cached_full_status_never_outlives_a_settings_change() {
        let (shared, path) = served("invalidate");
        let curve = "36:1700,41:2500,45:3300,49:4100";
        let before = client::request_at(&path, &Request::status()).unwrap();
        assert_ne!(before.exhaust_curve, curve);
        client::request_at(&path, &Request::exhaust_curve(curve)).unwrap();
        for req in [Request::status(), Request::status_summary()] {
            let after = client::request_at(&path, &req).unwrap();
            assert_eq!(after.exhaust_curve, curve);
        }
        shared.shutdown();
    }

    #[test]
    fn bad_requests_report_an_error_with_the_current_state() {
        let (shared, _path) = served("bad");
        let good = shared.handle(&Request::status_summary());
        let mut req = Request::status();
        req.op = "explode".into();
        let bad = shared.handle(&req);
        assert!(!bad.ok);
        assert_eq!(bad.error.as_deref(), Some("unknown op explode"));
        assert_eq!(bad.mode, good.mode);
        shared.shutdown();
    }

    #[test]
    fn silent_clients_do_not_block_status_requests() {
        use std::io::Write;
        let (shared, path) = served("silent");
        let mut slow: Vec<_> = (0..5)
            .map(|_| UnixStream::connect(&path).unwrap())
            .collect();
        slow[0].write_all(b"{\"op\":").unwrap();
        let started = Instant::now();
        assert!(
            client::request_at(&path, &Request::status_summary())
                .unwrap()
                .ok
        );
        assert!(started.elapsed() < Duration::from_secs(1));

        // A request that arrives in pieces is still answered.
        slow[0].write_all(b"\"status\"}\n").unwrap();
        slow[0]
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let line = read_json_line(&mut BufReader::new(&slow[0])).unwrap();
        assert!(crate::protocol::decode_status(&line).unwrap().ok);
        shared.shutdown();
    }

    #[test]
    fn a_dead_control_thread_wakes_the_server_and_fails_requests() {
        let shared = Shared::new(false, "test");
        let ready = ReadyFds::watch(&[shared.exit_read.as_raw_fd()]).unwrap();
        let exit = shared.exit_write.lock().unwrap().take().unwrap();
        let thread = ControlThread {
            shared: shared.clone(),
            _exit: exit,
        };
        let _ = thread::spawn(move || {
            let _thread = thread;
            panic!("control thread died");
        })
        .join();
        assert_eq!(ready.wait().unwrap(), [shared.exit_read.as_raw_fd()]);
        let status = shared.handle(&Request::status());
        assert_eq!(status.error.as_deref(), Some("control loop stopped"));
    }
}
