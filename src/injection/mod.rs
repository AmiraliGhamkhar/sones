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
//!
//! Step 2 (window/injection safety): every sentence is bound to the window +
//! control focused when it started ([`binding`]); the identity includes the
//! process id and the UI Automation element runtime id ([`uia`]), so a
//! switch to another window *or* another field of the same page is
//! detected. Password fields (style, `EM_GETPASSWORDCHAR`, UIA
//! `IsPassword`), denied applications ([`focus::TargetPolicy`]) and elevated
//! targets are always refused; non-classic controls are accepted only as
//! editable UI Automation elements.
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

/// Sentence-level window binding and explicit-click re-binding (pure).
pub mod binding;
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
/// UI Automation focused-element inspection (Windows only).
#[cfg(windows)]
pub mod uia;
/// UTF-16 Unicode event planning (requirement 10).
pub mod unicode;

pub use binding::{BindingDecision, decide_binding, same_target};
pub use clipboard::{
    ClipboardFormatEntry, ClipboardSnapshot, FormatCapability, RestoreAction, decide_fallback,
    decide_restore,
};
pub use focus::{TargetPolicy, classify_target, classify_target_with, revalidate};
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
///
/// Its identity is the window + control the text is bound to: the
/// foreground HWND, the focused child HWND, the owning process, the control
/// class and — when UI Automation can see it — the focused element's
/// runtime id (`element_id`). The runtime id is what tells two text fields
/// inside one browser or Word window apart (they share one HWND).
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
    /// Process owning the focused control (0 = unknown).
    pub process_id: u32,
    /// UI Automation runtime id of the focused element, joined with `.`
    /// (empty when UI Automation did not report one).
    pub element_id: String,
    /// Lower-case executable file name of `process_id` (empty = unknown).
    pub exe_name: String,
}

impl FocusTarget {
    /// The control fingerprint used for identity checks and logs (never
    /// contains user text).
    pub fn fingerprint(&self) -> String {
        format!(
            "{}:{}:{}:{}",
            self.exe_name, self.focus_class, self.process_id, self.element_id
        )
    }
}

/// What UI Automation reports about the focused element.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UiaFacts {
    /// `UIA_ControlTypePropertyId` (e.g. 50004 Edit, 50030 Document).
    pub control_type: i32,
    /// `UIA_IsPasswordPropertyId`.
    pub is_password: bool,
    /// `UIA_IsEnabledPropertyId`.
    pub enabled: bool,
    /// `UIA_IsKeyboardFocusablePropertyId`.
    pub keyboard_focusable: bool,
    /// ValuePattern: `None` when absent, else `Some(IsReadOnly)`.
    pub value_read_only: Option<bool>,
    /// TextPattern: `None` when absent, else the document range's
    /// `UIA_IsReadOnlyAttributeId` (`None` inside when mixed/unknown).
    pub text_read_only: Option<Option<bool>>,
}

/// UIA control type id: Edit.
pub const UIA_EDIT: i32 = 50004;
/// UIA control type id: Document.
pub const UIA_DOCUMENT: i32 = 50030;

impl UiaFacts {
    /// True when the element accepts typed text: enabled, keyboard
    /// focusable, and either a writable ValuePattern or a TextPattern whose
    /// whole document range is explicitly not read-only. Unknown or mixed
    /// read-only state counts as not editable (fail closed).
    pub fn editable(&self) -> bool {
        if !self.enabled || !self.keyboard_focusable || self.is_password {
            return false;
        }
        let value_writable = self.value_read_only == Some(false);
        let text_writable = self.text_read_only == Some(Some(false))
            && matches!(self.control_type, UIA_EDIT | UIA_DOCUMENT);
        value_writable || text_writable
    }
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
    /// Process owning the focused control (0 = unknown).
    pub process_id: u32,
    /// Lower-case executable file name of that process (empty = unknown).
    pub exe_name: String,
    /// UI Automation runtime id of the focused element (empty = none).
    pub element_id: String,
    /// UI Automation facts about the focused element, when available.
    pub uia: Option<UiaFacts>,
    /// The target process runs at a higher integrity level than Sones
    /// (elevated / UIPI): `SendInput` would be silently dropped.
    pub elevated: bool,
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

    /// Set the owning process id and executable name (builder style).
    pub fn with_process(mut self, process_id: u32, exe_name: &str) -> Self {
        self.process_id = process_id;
        self.exe_name = exe_name.to_ascii_lowercase();
        self
    }

    /// Set the UI Automation element id and facts (builder style).
    pub fn with_uia(mut self, element_id: &str, facts: Option<UiaFacts>) -> Self {
        self.element_id = element_id.to_string();
        self.uia = facts;
        self
    }

    /// Mark the target process as elevated above Sones (builder style).
    pub fn with_elevated(mut self, elevated: bool) -> Self {
        self.elevated = elevated;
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
    /// The focused UI Automation element changed inside the same window
    /// (e.g. another field of the same browser page or document).
    ElementChanged,
    /// The focused control now belongs to another process (HWND reuse).
    ProcessChanged {
        /// Process captured earlier.
        expected: u32,
        /// Process now.
        actual: u32,
    },
    /// The target application is on the `injection.deny_apps` list, or a
    /// UI Automation-only target is not on `injection.allow_apps`.
    AppNotAllowed {
        /// Lower-case executable name.
        exe: String,
    },
    /// The target runs elevated (higher integrity than Sones): Windows
    /// UIPI would silently drop the keystrokes.
    ElevatedTarget,
    /// Focus moved to another field without an explicit user click or key
    /// press after the last delivery (e.g. a window that stole focus), so
    /// the text is not re-bound to it.
    UnconfirmedFocusChange,
    /// `mode = "streaming"`: the final sentence no longer continues the
    /// text already typed while speaking (the recognizer or the medical
    /// pipeline rewrote it). Streaming is append-only and never erases, so
    /// the final sentence is held for recovery instead.
    StreamedTextDiverged,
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
            Self::ElementChanged => write!(f, "focused element changed inside the window"),
            Self::ProcessChanged { expected, actual } => write!(
                f,
                "target process changed (expected {expected}, now {actual})"
            ),
            Self::AppNotAllowed { exe } => write!(f, "application {exe} is not an allowed target"),
            Self::ElevatedTarget => write!(f, "target application runs elevated (UIPI)"),
            Self::UnconfirmedFocusChange => {
                write!(f, "focus moved without a user click; text not re-bound")
            }
            Self::StreamedTextDiverged => write!(
                f,
                "final sentence differs from the text streamed while speaking"
            ),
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
