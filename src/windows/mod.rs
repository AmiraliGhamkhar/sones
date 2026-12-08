//! Native Windows entry glue (plus a Unix fallback for development).
//!
//! Phase 1 needs exactly two OS entry points: console control handling so a
//! Ctrl+C / session-end stops the app gracefully, and the shutdown flag that
//! the app loop waits on. The Win32 imports are declared inline (`extern
//! "system"`) rather than pulling the `windows-sys` crate for two functions;
//! when text injection (SendInput), clipboard and DPAPI land in Phase 2–3 we
//! will add `windows-sys` with narrow features and replace these declarations.
//!
//! Signal safety: the Unix SIGINT handler only stores an atomic flag; the
//! Windows control handler runs on its own thread and may call the full
//! trigger path.

use std::sync::OnceLock;

use crate::app::shutdown::ShutdownHandle;

/// True when running on Windows.
pub fn is_windows() -> bool {
    cfg!(windows)
}

static SHUTDOWN: OnceLock<ShutdownHandle> = OnceLock::new();

/// Install OS-level graceful-shutdown handling (Ctrl+C, Ctrl+Break, console
/// close on Windows; SIGINT/SIGTERM on Unix). Safe to call once at startup;
/// later calls keep the first handle and succeed.
pub fn install_shutdown_handler(handle: ShutdownHandle) -> Result<(), crate::Error> {
    let _ = SHUTDOWN.set(handle);
    #[cfg(windows)]
    {
        win32::install_ctrl_handler()
    }
    #[cfg(unix)]
    {
        unix::install_signal_handlers()
    }
    #[cfg(not(any(windows, unix)))]
    {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::shutdown::Shutdown;

    #[test]
    fn install_is_idempotent() {
        let shutdown = Shutdown::new();
        install_shutdown_handler(shutdown.handle()).unwrap();
        install_shutdown_handler(shutdown.handle()).unwrap();
    }

    #[test]
    fn reports_platform() {
        assert_eq!(is_windows(), cfg!(windows));
    }
}

#[cfg(windows)]
mod win32 {
    type Bool = i32;
    type Dword = u32;

    const CTRL_C_EVENT: Dword = 0;
    const CTRL_BREAK_EVENT: Dword = 1;
    const CTRL_CLOSE_EVENT: Dword = 2;
    const CTRL_LOGOFF_EVENT: Dword = 5;
    const CTRL_SHUTDOWN_EVENT: Dword = 6;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn SetConsoleCtrlHandler(
            handler: Option<unsafe extern "system" fn(Dword) -> Bool>,
            add: Bool,
        ) -> Bool;
    }

    unsafe extern "system" fn handler(code: Dword) -> Bool {
        match code {
            CTRL_C_EVENT | CTRL_BREAK_EVENT | CTRL_CLOSE_EVENT | CTRL_LOGOFF_EVENT
            | CTRL_SHUTDOWN_EVENT => {
                if let Some(handle) = super::SHUTDOWN.get() {
                    handle.trigger();
                }
                1
            }
            _ => 0,
        }
    }

    pub(super) fn install_ctrl_handler() -> Result<(), crate::Error> {
        let ok = unsafe { SetConsoleCtrlHandler(Some(handler), 1) };
        if ok == 0 {
            return Err(crate::Error::Platform(
                "SetConsoleCtrlHandler failed (GetLastError not captured)".into(),
            ));
        }
        Ok(())
    }
}

#[cfg(unix)]
mod unix {
    use std::sync::atomic::{AtomicBool, Ordering};

    const SIGINT: i32 = 2;
    const SIGTERM: i32 = 15;
    const SIG_ERR: usize = usize::MAX;

    // Set from the signal handler; polled by the app's wait loop. Only atomic
    // stores happen inside the handler (async-signal-safe).
    pub(super) static SIGNALLED: AtomicBool = AtomicBool::new(false);

    type SigHandler = extern "C" fn(i32);

    unsafe extern "C" {
        fn signal(signum: i32, handler: SigHandler) -> usize;
    }

    extern "C" fn handler(_sig: i32) {
        SIGNALLED.store(true, Ordering::SeqCst);
    }

    pub(super) fn install_signal_handlers() -> Result<(), crate::Error> {
        for sig in [SIGINT, SIGTERM] {
            let prev = unsafe { signal(sig, handler) };
            if prev == SIG_ERR {
                return Err(crate::Error::Platform(format!("signal({sig}) failed")));
            }
        }
        Ok(())
    }
}

/// Polled by the app loop in addition to [`crate::app::shutdown::Shutdown`]:
/// returns true when the OS asked us to stop (Unix signal path).
pub fn os_shutdown_requested() -> bool {
    #[cfg(unix)]
    {
        unix::SIGNALLED.load(std::sync::atomic::Ordering::SeqCst)
    }
    #[cfg(not(unix))]
    {
        false
    }
}
