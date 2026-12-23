//! Ctrl+C and the signals that end a process, for a host that has something to finish first.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// How often a host that has nothing to do looks whether it was told to end.
pub const POLL: Duration = Duration::from_millis(200);

/// Set by Ctrl+C and by the signals that end a process. A host then ends as if its client had gone.
static ENDING: AtomicBool = AtomicBool::new(false);

/// Whether this process was told to end.
pub fn ending() -> bool {
    ENDING.load(Ordering::SeqCst)
}

/// The second signal ends the process at once.
#[cfg(unix)]
pub fn catch_signals() {
    extern "C" fn end(_: libc::c_int) {
        ENDING.store(true, Ordering::SeqCst);
    }
    for signal in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
        // SAFETY: the handler only stores to an atomic. A signal that is ignored, as under nohup, stays so.
        unsafe {
            let mut action: libc::sigaction = std::mem::zeroed();
            if libc::sigaction(signal, std::ptr::null(), &mut action) == 0 && action.sa_sigaction != libc::SIG_IGN {
                action.sa_sigaction = end as extern "C" fn(libc::c_int) as libc::sighandler_t;
                action.sa_flags = libc::SA_RESTART | libc::SA_RESETHAND;
                libc::sigaction(signal, &action, std::ptr::null_mut());
            }
        }
    }
}

/// The second Ctrl+C ends the process at once.
#[cfg(windows)]
pub fn catch_signals() {
    #[link(name = "kernel32")]
    extern "system" {
        fn SetConsoleCtrlHandler(handler: extern "system" fn(u32) -> i32, add: i32) -> i32;
    }
    extern "system" fn end(event: u32) -> i32 {
        const CTRL_BREAK_EVENT: u32 = 1;
        if ENDING.swap(true, Ordering::SeqCst) {
            return 0;
        }
        // Windows ends the process when this returns for a closed window, and by itself after some seconds.
        while event > CTRL_BREAK_EVENT {
            std::thread::sleep(POLL);
        }
        1
    }
    // SAFETY: the handler runs on a thread of its own and only stores to an atomic.
    unsafe { SetConsoleCtrlHandler(end, 1) };
}

#[cfg(not(any(unix, windows)))]
pub fn catch_signals() {}
