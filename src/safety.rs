//! Process-wide failsafe: restore Apple automatic fan control on exit.

use std::os::fd::RawFd;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{Arc, Mutex, Once, OnceLock};

static INSTALLED: Once = Once::new();
static HOLDING_MANUAL: AtomicBool = AtomicBool::new(false);
static RESTORE_REQUESTED: AtomicBool = AtomicBool::new(false);
/// Write end of the wake pipe, or -1. The signal handler may only touch atomics.
static WAKE_WRITE_FD: AtomicI32 = AtomicI32::new(-1);

type RestoreFn = Arc<dyn Fn() + Send + Sync>;

static RESTORE: Mutex<Option<RestoreFn>> = Mutex::new(None);

pub fn holding_manual() -> bool {
    HOLDING_MANUAL.load(Ordering::SeqCst)
}

pub fn set_holding_manual(holding: bool) {
    HOLDING_MANUAL.store(holding, Ordering::SeqCst);
}

pub fn request_restore() {
    RESTORE_REQUESTED.store(true, Ordering::SeqCst);
}

pub fn restore_requested() -> bool {
    RESTORE_REQUESTED.load(Ordering::SeqCst)
}

/// Becomes (and stays) readable once a termination signal arrives, so an event
/// loop can block on it. The pipe lives as long as the process.
pub fn signal_wake_fd() -> RawFd {
    static READ_FD: OnceLock<RawFd> = OnceLock::new();
    *READ_FD.get_or_init(|| {
        let mut fds = [-1; 2];
        assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0, "signal pipe");
        for fd in fds {
            unsafe {
                libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
                libc::fcntl(fd, libc::F_SETFL, libc::O_NONBLOCK);
            }
        }
        WAKE_WRITE_FD.store(fds[1], Ordering::SeqCst);
        fds[0]
    })
}

/// Install panic, SIGINT, SIGTERM, and SIGHUP hooks that restore automatic fan
/// control.
pub fn install_hooks(restore: RestoreFn) {
    signal_wake_fd();
    *RESTORE.lock().expect("restore mutex") = Some(restore);
    INSTALLED.call_once(|| {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            run_restore();
            previous(info);
        }));
        for signal in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
            // No SA_RESTART: blocking calls should notice the signal.
            unsafe {
                let mut action: libc::sigaction = std::mem::zeroed();
                action.sa_sigaction = handle_signal as *const () as libc::sighandler_t;
                libc::sigemptyset(&mut action.sa_mask);
                libc::sigaction(signal, &action, std::ptr::null_mut());
            }
        }
    });
}

/// Async-signal-safe: atomics, one `write`, and `errno` left as it was.
extern "C" fn handle_signal(_sig: libc::c_int) {
    request_restore();
    let fd = WAKE_WRITE_FD.load(Ordering::SeqCst);
    if fd >= 0 {
        unsafe {
            let errno = libc::__error();
            let saved = *errno;
            libc::write(fd, (&1u8 as *const u8).cast(), 1);
            *errno = saved;
        }
    }
}

pub fn run_restore() {
    if let Ok(guard) = RESTORE.lock() {
        if let Some(restore) = guard.as_ref() {
            restore();
        }
    }
    set_holding_manual(false);
}

/// RAII guard used by tests and short-lived control sessions.
pub struct RestoreGuard<F: FnMut()> {
    restore: F,
    armed: bool,
}

impl<F: FnMut()> RestoreGuard<F> {
    pub fn new(restore: F) -> Self {
        Self {
            restore,
            armed: true,
        }
    }

    pub fn disarm(&mut self) {
        self.armed = false;
    }
}

impl<F: FnMut()> Drop for RestoreGuard<F> {
    fn drop(&mut self) {
        if self.armed {
            (self.restore)();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn drop_guard_restores_unless_disarmed() {
        let hits = AtomicUsize::new(0);
        {
            let _guard = RestoreGuard::new(|| {
                hits.fetch_add(1, Ordering::SeqCst);
            });
        }
        assert_eq!(hits.load(Ordering::SeqCst), 1);

        {
            let mut guard = RestoreGuard::new(|| {
                hits.fetch_add(1, Ordering::SeqCst);
            });
            guard.disarm();
        }
        assert_eq!(hits.load(Ordering::SeqCst), 1);
    }
}
