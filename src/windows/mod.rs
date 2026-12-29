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

/// `sones.exe` started with a command-line option: attach to the console
/// of the process that started it (a terminal), so `--version`, `--help`
/// and the other options print there. No-op when there is none, when the
/// output is redirected already, and off Windows.
pub fn attach_parent_console() {
    #[cfg(windows)]
    win32::attach_parent_console();
}

/// Show a fatal start-up error in a message box (right-to-left Persian
/// text). `sones.exe` has no console, so without it a start-up failure
/// would be silent. Off Windows the caller's stderr message is enough.
pub fn show_fatal_error(message: &str) {
    #[cfg(windows)]
    win32::message_box_error(message);
    #[cfg(not(windows))]
    let _ = message;
}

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

    const ATTACH_PARENT_PROCESS: Dword = u32::MAX;
    const MB_ICONERROR: u32 = 0x0000_0010;
    const MB_RIGHT: u32 = 0x0008_0000;
    const MB_RTLREADING: u32 = 0x0010_0000;
    const MB_SETFOREGROUND: u32 = 0x0001_0000;

    const STD_OUTPUT_HANDLE: Dword = -11i32 as Dword;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn AttachConsole(process_id: Dword) -> Bool;
        fn GetStdHandle(std_handle: Dword) -> *mut core::ffi::c_void;
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn MessageBoxW(
            hwnd: *mut core::ffi::c_void,
            text: *const u16,
            caption: *const u16,
            kind: u32,
        ) -> i32;
    }

    pub(super) fn attach_parent_console() {
        // Output redirected to a file or pipe: the inherited handles work
        // already; leave them alone.
        // SAFETY: no pointers; any result (including null or invalid) is checked before use.
        let out = unsafe { GetStdHandle(STD_OUTPUT_HANDLE) };
        if !out.is_null() && out as isize != -1 {
            return;
        }
        // Fails harmlessly when there is no parent console; std reads the
        // standard handles on every write.
        // SAFETY: no pointers; failure is harmless and ignored.
        let _ = unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
    }

    pub(super) fn message_box_error(message: &str) {
        let text: Vec<u16> = message.encode_utf16().chain(Some(0)).collect();
        let caption: Vec<u16> = "Sones".encode_utf16().chain(Some(0)).collect();
        // SAFETY: text and caption are NUL-terminated UTF-16 buffers that outlive the call; no owner window.
        let _ = unsafe {
            MessageBoxW(
                core::ptr::null_mut(),
                text.as_ptr(),
                caption.as_ptr(),
                MB_ICONERROR | MB_RIGHT | MB_RTLREADING | MB_SETFOREGROUND,
            )
        };
    }

    pub(super) fn install_ctrl_handler() -> Result<(), crate::Error> {
        // SAFETY: `handler` is a plain `extern "system"` function that lives for the whole program.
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
