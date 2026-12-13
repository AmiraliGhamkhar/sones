//! Safe Windows focus tracking and text injection.
//!
//! This module turns a finished dictation transcript into keystrokes in the
//! application the user was working in when recording started, with strict
//! safety rules (Phase 6 requirements, numbered as in the task):
//!
//! 1. [`focus::capture`] records the foreground window and focused child
//!    control *before* any application overlay is shown.
//! 2. The recorded [`FocusTarget`] (HWND pair + thread + control class) is
//!    tracked for the lifetime of the injection.
//! 3. Floating windows must not steal focus: the lab overlay is created with
//!    `WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW` and moved with `SWP_NOACTIVATE`
//!    ([`lab`], Windows only).
//! 4. Same styles are configured for the overlay window ([`lab`]).
//! 5. `SWP_NOACTIVATE` is used for every overlay position/visibility change.
//! 6. [`Injector::commit`] revalidates the captured target immediately
//!    before any text is committed ([`focus::revalidate`]).
//! 7. Nothing in this module ever calls `SetForegroundWindow`; returning
//!    the user to an old application window requires explicit user action.
//! 8. If focus moved to any other window or control, delivery is refused
//!    ([`RefuseReason::ForegroundChanged`] / [`RefuseReason::FocusChanged`])
//!    and the text is parked in the [`recovery::RecoveryBuffer`].
//! 9. Unicode [`sendinput`] (`KEYEVENTF_UNICODE`) is the primary injection
//!    strategy ([`Strategy::Auto`] / [`Strategy::SendInputOnly`]).
//! 10. [`unicode::plan_unicode`] emits one key event pair per UTF-16 code
//!     unit, so surrogate pairs and Persian/Arabic script go through the
//!     same path as ASCII.
//! 11. Clipboard paste ([`clipboard`]) is only a controlled fallback that
//!     must first pass [`clipboard::decide_fallback`].
//! 12. Existing clipboard data is snapshotted and restored after the paste
//!     ([`clipboard::decide_restore`]).
//! 13. If any clipboard format cannot be read and preserved safely, the
//!     fallback is refused ([`RefuseReason::ForeignClipboardFormats`]) —
//!     destructive replacement is never performed.
//! 14. Clipboard sequence numbers are compared before writing and before
//!     restoring so newer user clipboard content is never overwritten
//!     ([`RefuseReason::ClipboardChangedSinceCapture`]).
//! 15. Unsupported targets (non-edit controls, read-only, disabled) and
//!     failed injection are detected and reported ([`RefuseReason`]).
//! 16. Undelivered text always lands in the [`recovery::RecoveryBuffer`].
//! 17. The buffer has no automatic replay path: [`Injector::replay_recovered`]
//!     runs only on explicit user action and revalidates the user-chosen
//!     target like any other commit.
//!
//! Honest limitation: `SendInput` (and a synthesized Ctrl+V) deliver to the
//! *current* input destination. This module never pretends to inject into an
//! arbitrary background HWND without activation: it revalidates the captured
//! target right before delivery and refuses otherwise. A focus change in the
//! microseconds between the check and the keystrokes is an inherent Win32
//! race; the design minimizes the window and guarantees that no delivery is
//! attempted without an immediately preceding successful revalidation.
//!
//! The orchestration in [`injector`] is pure and mock-tested on every
//! platform; the Win32 adapters ([`sendinput`], [`clipboard`] `win32` parts,
//! [`focus`] capture/query, [`platform`]) and the interactive lab utility
//! ([`lab`], `sones --injection-lab`, synthetic text only) compile on
//! Windows only.

/// Controlled clipboard fallback and restoration (requirements 11–14).
pub mod clipboard;
/// Focus capture, tracking and revalidation (requirements 1, 2, 6–8, 15).
pub mod focus;
/// Commit orchestration over a mockable platform (requirements 6–17).
pub mod injector;
/// Interactive synthetic-text injection lab (Windows only).
#[cfg(windows)]
pub mod lab;
/// Win32 implementation of [`injector::InjectionPlatform`] (Windows only).
#[cfg(windows)]
pub mod platform;
/// DPAPI at-rest protection for recovery text.
pub mod protect;
/// Recoverable buffer for undelivered text (requirements 16, 17).
pub mod recovery;
/// Explicit, local-only persistence for pending recovery text.
pub mod recovery_store;
/// Unicode SendInput delivery (requirement 9; Windows only).
#[cfg(windows)]
pub mod sendinput;
/// UTF-16 Unicode event planning (requirement 10).
pub mod unicode;

pub use clipboard::{
    ClipboardFormatEntry, ClipboardSnapshot, FormatCapability, RestoreAction, decide_fallback,
    decide_restore,
};
pub use focus::{classify_target, revalidate};
pub use injector::{
    CommitReport, Delivery, InjectionPlatform, Injector, InjectorConfig, ReplayError, Strategy,
};
pub use recovery::{RecoveryBuffer, RecoveryEntry, TargetDescriptor};
pub use unicode::UnicodeEvent;

/// Portable window identifier (Win32 `HWND` bit pattern).
///
/// `HWND` is a pointer handle; storing it as `isize` keeps the decision
/// layers `Send + Sync` and usable in tests on every platform.
pub type WindowId = isize;

/// The injection target captured before any overlay is shown
/// (requirements 1, 2).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FocusTarget {
    /// Foreground window at capture time.
    pub foreground: WindowId,
    /// Focused child control at capture time (may equal `foreground`).
    pub focus: WindowId,
    /// Thread owning the foreground window (for `GetGUIThreadInfo`).
    pub thread_id: u32,
    /// Window class of the focused control (HWND-reuse detection).
    pub focus_class: String,
    /// Monotonic capture clock (ms).
    pub captured_at_ms: u64,
}

/// Live focus state used for revalidation (requirement 6).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CurrentFocus {
    /// Foreground window now.
    pub foreground: WindowId,
    /// Focused child control now.
    pub focus: WindowId,
    /// Window class of the focused control now.
    pub focus_class: String,
    /// Whether the focused control still exists.
    pub focus_alive: bool,
    /// Whether the focused control accepts input (`IsWindowEnabled`).
    pub focus_enabled: bool,
    /// `GWL_STYLE` of the focused control (read-only / disabled bits).
    pub focus_style: i32,
    /// The focused control is a password field, as reported by the
    /// platform beyond the `ES_PASSWORD` style bit (e.g. a non-zero
    /// `EM_GETPASSWORDCHAR`). [`focus::classify_target`] also checks the
    /// style bit itself, so this is an additional, fail-closed signal.
    pub focus_password: bool,
    /// The foreground window (or the focused control) belongs to Sones'
    /// own user interface (the floating overlay or a lab tool window).
    /// Sones never types into its own windows.
    pub own_window: bool,
}

impl CurrentFocus {
    /// Mark the focused control as a password field (builder style; used
    /// by the Win32 query adapter and by tests).
    pub fn with_password(mut self, password: bool) -> Self {
        self.focus_password = password;
        self
    }

    /// Mark the foreground window as one of Sones' own windows (builder
    /// style; used by the Win32 query adapter and by tests).
    pub fn with_own_window(mut self, own: bool) -> Self {
        self.own_window = own;
        self
    }
}

/// Why a capture or delivery was refused.
///
/// Every refusal is surfaced in [`CommitReport::failure`] and (when text was
/// pending) in the [`RecoveryBuffer`] — never silently dropped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RefuseReason {
    /// `GetForegroundWindow` returned no window: there is no input
    /// destination to capture.
    NoForegroundWindow,
    /// The captured focus control no longer exists (destroyed HWND).
    TargetDestroyed,
    /// The foreground window is no longer the captured one.
    ForegroundChanged {
        /// Window captured before overlay/commit.
        expected: WindowId,
        /// Window that is foreground now.
        actual: WindowId,
    },
    /// The focused child control changed (another control or window).
    FocusChanged {
        /// Control captured before overlay/commit.
        expected: WindowId,
        /// Control focused now.
        actual: WindowId,
    },
    /// The focused control's window class changed (HWND reuse).
    ClassChanged {
        /// Class name captured earlier.
        expected: String,
        /// Class name now.
        actual: String,
    },
    /// The target control is not a supported text input.
    UnsupportedControl {
        /// Window class of the refused control.
        class: String,
    },
    /// The target control is read-only (`ES_READONLY`).
    ReadOnlyControl,
    /// The target control is a password field (`ES_PASSWORD` or a
    /// password character). Dictated text is never typed into one.
    PasswordField,
    /// The target is one of Sones' own windows (overlay, lab tool).
    OwnWindow,
    /// The target control is disabled (`WS_DISABLED`).
    ControlDisabled,
    /// `SendInput` delivered fewer events than planned.
    SendInputFailed {
        /// UTF-16 units actually delivered.
        delivered_units: usize,
        /// UTF-16 units planned.
        planned_units: usize,
    },
    /// The clipboard could not be accessed for the fallback.
    ClipboardUnavailable {
        /// Which clipboard step failed.
        detail: String,
    },
    /// The clipboard changed between snapshot and write (race, requirement 14).
    ClipboardChangedSinceCapture,
    /// Existing clipboard formats cannot be preserved safely (requirement 13).
    ForeignClipboardFormats {
        /// Clipboard format ids that cannot be preserved.
        formats: Vec<u32>,
    },
    /// Writing the fallback text to the clipboard failed.
    ClipboardWriteFailed {
        /// Which clipboard write step failed.
        detail: String,
    },
    /// The original clipboard could not be restored after a controlled
    /// fallback. This is reported separately because text may already have
    /// been pasted successfully.
    ClipboardRestoreFailed {
        /// Which restoration step failed.
        detail: String,
    },
}

impl core::fmt::Display for RefuseReason {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::NoForegroundWindow => write!(f, "no foreground window to capture"),
            Self::TargetDestroyed => write!(f, "target window was destroyed"),
            Self::ForegroundChanged { expected, actual } => write!(
                f,
                "foreground window changed (expected {expected}, now {actual})"
            ),
            Self::FocusChanged { expected, actual } => {
                write!(
                    f,
                    "focused control changed (expected {expected}, now {actual})"
                )
            }
            Self::ClassChanged { expected, actual } => {
                write!(f, "target class changed ({expected} -> {actual})")
            }
            Self::UnsupportedControl { class } => {
                write!(f, "unsupported input control class {class}")
            }
            Self::ReadOnlyControl => write!(f, "target control is read-only"),
            Self::PasswordField => write!(f, "target control is a password field"),
            Self::OwnWindow => write!(f, "target is a Sones window"),
            Self::ControlDisabled => write!(f, "target control is disabled"),
            Self::SendInputFailed {
                delivered_units,
                planned_units,
            } => write!(
                f,
                "SendInput delivered {delivered_units} of {planned_units} UTF-16 units"
            ),
            Self::ClipboardUnavailable { detail } => write!(f, "clipboard unavailable: {detail}"),
            Self::ClipboardChangedSinceCapture => {
                write!(f, "clipboard changed since capture (not overwritten)")
            }
            Self::ForeignClipboardFormats { formats } => {
                write!(f, "cannot preserve clipboard formats {formats:?}")
            }
            Self::ClipboardWriteFailed { detail } => write!(f, "clipboard write failed: {detail}"),
            Self::ClipboardRestoreFailed { detail } => {
                write!(f, "clipboard restore failed: {detail}")
            }
        }
    }
}

impl std::error::Error for RefuseReason {}
