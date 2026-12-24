//! Framework-independent contract for the floating dictation surface.
//!
//! The renderer only reads [`UiSnapshot`] and posts [`UiAction`] values. It
//! never owns an audio stream, ASR engine, or session controller. The bounded
//! mailbox and nonblocking snapshot access let a UI repaint without waiting
//! for worker or capture activity.

use std::sync::mpsc::{SyncSender, TrySendError};
use std::sync::{Arc, RwLock, TryLockError, mpsc};

use crate::audio::LevelWarning;
use crate::dictation::state::DictationState;

/// Reading direction inferred from the first strong script character.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextDirection {
    /// Persian/Arabic-script content should be laid out right-to-left.
    RightToLeft,
    /// Latin and other default-script content should be laid out left-to-right.
    LeftToRight,
    /// No strong script character has arrived yet.
    Auto,
}

/// Guess the display direction without rewriting or reordering transcript text.
pub fn text_direction(text: &str) -> TextDirection {
    for ch in text.chars() {
        let cp = ch as u32;
        if matches!(cp, 0x0590..=0x08FF | 0xFB1D..=0xFDFF | 0xFE70..=0xFEFF | 0x1EE00..=0x1EEFF) {
            return TextDirection::RightToLeft;
        }
        if ch.is_ascii_alphabetic() || ch.is_alphabetic() {
            return TextDirection::LeftToRight;
        }
    }
    TextDirection::Auto
}

/// Data needed to paint the overlay; transcript strings are never logged here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UiSnapshot {
    /// Current controller state.
    pub state: DictationState,
    /// Whether a usable microphone was found at the last device probe.
    pub microphone_available: bool,
    /// Configured microphone selection (device name or "default").
    pub microphone_name: String,
    /// Current configured overlay location in desktop coordinates.
    pub overlay_position: (i32, i32),
    /// Whether to use the high-contrast palette.
    pub high_contrast: bool,
    /// Locally enumerated microphone names for the settings chooser.
    pub available_microphones: Vec<String>,
    /// Final, stable text only.
    pub finalized_text: String,
    /// Live hypothesis; visually subordinate to finalized text.
    pub provisional_text: String,
    /// Recoverable or fatal error rendered in Persian.
    pub error_fa: Option<String>,
    /// Live sentences held because no valid text field has focus
    /// (`injection.target = "follow_focus"`); shown in the overlay.
    pub pending_segments: usize,
    /// Smoothed microphone RMS level in dBFS while capturing (`None` when
    /// not listening); drives the overlay level meter.
    pub input_level_db: Option<i16>,
    /// Input too quiet or clipping, while capturing.
    pub input_warning: Option<LevelWarning>,
    /// Whether a transcript inspection/details panel is open.
    pub inspect_text: bool,
    /// Whether the explicit pending-recovery review panel is open.
    pub inspect_recovery: bool,
    /// User-reviewed local recovery text; empty unless explicitly opened.
    pub recovery_text: String,
    /// Number of texts waiting in the recovery store (this session and
    /// earlier ones); drives the button's count badge. No text content.
    pub recovery_count: usize,
    /// Show the live words next to the text cursor (`ui.caret_preview`).
    pub caret_preview: bool,
}

impl Default for UiSnapshot {
    fn default() -> Self {
        Self {
            state: DictationState::Idle,
            microphone_available: false,
            microphone_name: "default".into(),
            overlay_position: (24, 24),
            high_contrast: false,
            available_microphones: Vec::new(),
            finalized_text: String::new(),
            provisional_text: String::new(),
            error_fa: None,
            pending_segments: 0,
            input_level_db: None,
            input_warning: None,
            inspect_text: false,
            inspect_recovery: false,
            recovery_text: String::new(),
            recovery_count: 0,
            caret_preview: true,
        }
    }
}

/// Actions from a renderer to the session owner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UiAction {
    /// Start or resume, subject to the controller state machine.
    Start,
    /// Gracefully finalize the current episode.
    Stop,
    /// Toggle the text inspection panel.
    ToggleInspection,
    /// Persist the new overlay screen coordinate.
    SetOverlayPosition {
        /// Screen X coordinate of the overlay's top-left corner, in pixels.
        x: i32,
        /// Screen Y coordinate of the overlay's top-left corner, in pixels.
        y: i32,
    },
    /// Select a listed microphone by exact device name, or "default".
    SelectMicrophone(String),
    /// Save the high-contrast preference.
    SetHighContrast(bool),
    /// Open/refresh the explicit local recovery review panel.
    ReviewRecovery,
    /// Close the recovery review panel without changing stored text.
    CloseRecoveryReview,
    /// Copy recovery text to the clipboard (explicit action; replaces clipboard).
    CopyRecovery,
    /// Explicitly clear memory and local pending recovery text.
    ClearRecovery,
    /// Close the UI/application.
    Close,
}

/// Result of a nonblocking UI-to-controller post.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PostResult {
    /// The action was queued for the owner thread.
    Queued,
    /// The bounded queue is full; the UI can retry on its next frame.
    Busy,
    /// The session owner has exited.
    Closed,
}

/// Thread-safe, nonblocking bridge shared between the renderer and the
/// controller-owning thread. Keep controller/audio/ASR objects out of it.
#[derive(Clone)]
pub struct UiMailbox {
    actions: SyncSender<UiAction>,
    snapshot: Arc<RwLock<UiSnapshot>>,
}

impl UiMailbox {
    /// Create a mailbox and the corresponding nonblocking action receiver.
    pub fn new(capacity: usize) -> (Self, mpsc::Receiver<UiAction>) {
        let (actions, receiver) = mpsc::sync_channel(capacity.max(1));
        (
            Self {
                actions,
                snapshot: Arc::new(RwLock::new(UiSnapshot::default())),
            },
            receiver,
        )
    }

    /// Post an action without waiting for the owner thread.
    pub fn post(&self, action: UiAction) -> PostResult {
        match self.actions.try_send(action) {
            Ok(()) => PostResult::Queued,
            Err(TrySendError::Full(_)) => PostResult::Busy,
            Err(TrySendError::Disconnected(_)) => PostResult::Closed,
        }
    }

    /// Publish a fresh render snapshot. This operation may briefly contend
    /// with a UI snapshot read; callers should skip publication rather than wait.
    pub fn publish(&self, next: UiSnapshot) -> bool {
        match self.snapshot.try_write() {
            Ok(mut current) => {
                *current = next;
                true
            }
            Err(TryLockError::WouldBlock | TryLockError::Poisoned(_)) => false,
        }
    }

    /// Copy the latest frame data without blocking the renderer.
    pub fn try_snapshot(&self) -> Option<UiSnapshot> {
        self.snapshot
            .try_read()
            .ok()
            .map(|snapshot| snapshot.clone())
    }
}

/// The action a single start/stop control (button or global hotkey) posts
/// for the current state: an active episode is stopped, anything else
/// starts a new one. `Finalizing` maps to `Stop`, which the controller
/// treats as an idempotent no-op, so a double press never starts a second
/// episode while the first is still being finalized.
pub fn toggle_action(state: DictationState) -> UiAction {
    match state {
        DictationState::Starting
        | DictationState::Listening
        | DictationState::Finalizing
        | DictationState::RecoverableError => UiAction::Stop,
        DictationState::Idle | DictationState::Stopped | DictationState::FatalError => {
            UiAction::Start
        }
    }
}

/// Short Persian status line for the overlay.
pub fn state_label_fa(state: DictationState) -> &'static str {
    match state {
        DictationState::Idle | DictationState::Stopped => "آماده",
        DictationState::Starting => "در حال آغاز…",
        DictationState::Listening => "در حال شنیدن",
        DictationState::Finalizing => "در حال نهایی‌سازی…",
        DictationState::RecoverableError => "مشکل صدا؛ در حال تلاش دوباره",
        DictationState::FatalError => "خطا",
    }
}

/// Persian overlay notice for sentences waiting for a text field.
pub fn pending_message_fa(count: usize) -> String {
    format!(
        "{count} جمله منتظر یک فیلد متنی است؛ روی فیلد مقصد کلیک کنید (فیلد رمز پذیرفته نمی‌شود)."
    )
}

/// Persian notice: sentences found no valid text field in time and were
/// kept as untyped text (encrypted, local) instead of being typed anywhere.
pub fn untyped_text_message_fa() -> &'static str {
    "متن تایپ نشد چون فیلد متنی فعالی نبود. متن نگه داشته شد: از منوی دکمه «کپی متن تایپ‌نشده» را بزنید و در فیلد مقصد Ctrl+V بزنید."
}

/// Persian notice when a sentence typed while speaking changed at the end
/// and could not be corrected safely (nothing more was typed).
pub fn diverged_message_fa() -> &'static str {
    "جمله‌ی آخر هنگام صحبت تایپ شد ولی متن نهایی فرق داشت و اصلاح خودکار امن نبود؛ چیزی اضافه تایپ نشد. جمله را بازبینی کنید. متن نهایی نگه داشته شد: «کپی متن تایپ‌نشده»."
}

/// Persian notice after the untyped text was copied to the clipboard.
pub fn copied_message_fa() -> &'static str {
    "متن تایپ‌نشده کپی شد؛ در فیلد مقصد Ctrl+V بزنید."
}

/// Short Persian warning for an input-level problem (overlay header).
pub fn level_warning_fa(warning: LevelWarning) -> &'static str {
    match warning {
        LevelWarning::TooQuiet => "صدای میکروفون خیلی ضعیف است",
        LevelWarning::Clipping => "صدای میکروفون بیش از حد بلند است",
    }
}

/// Convert known lower-level failures to short, recoverable Persian copy.
/// Unknown details are intentionally not exposed verbatim in the overlay.
pub fn error_message_fa(detail: &str) -> &'static str {
    let normalized = detail.to_ascii_lowercase();
    if normalized.contains("device")
        || normalized.contains("microphone")
        || normalized.contains("audio")
    {
        "دسترسی به میکروفون قطع شد. دستگاه را بررسی کنید و دوباره تلاش کنید."
    } else if normalized.contains("target window changed") {
        "پنجره یا فیلد هدف عوض شد؛ جمله تایپ نشد و نگه داشته شد: از منوی دکمه «کپی متن تایپ‌نشده» را بزنید."
    } else if normalized.contains("model")
        || normalized.contains("engine")
        || normalized.contains("recognition")
    {
        "راه‌اندازی بازشناسی گفتار ناموفق بود. تنظیمات مدل را بررسی کنید."
    } else {
        "مشکلی پیش آمد. متن ثبت‌شده حفظ شده است؛ دوباره تلاش کنید."
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixed_text_direction_tracks_first_strong_character() {
        assert_eq!(
            text_direction("  فارسی and English"),
            TextDirection::RightToLeft
        );
        assert_eq!(
            text_direction("English و فارسی"),
            TextDirection::LeftToRight
        );
        assert_eq!(text_direction(" 123 …"), TextDirection::Auto);
    }

    #[test]
    fn actions_are_delivered_without_blocking() {
        let (mailbox, receiver) = UiMailbox::new(1);
        assert_eq!(mailbox.post(UiAction::Start), PostResult::Queued);
        assert_eq!(mailbox.post(UiAction::Stop), PostResult::Busy);
        assert_eq!(receiver.try_recv(), Ok(UiAction::Start));
        assert_eq!(mailbox.post(UiAction::Stop), PostResult::Queued);
    }

    #[test]
    fn pending_notice_names_the_count() {
        let text = pending_message_fa(2);
        assert!(text.starts_with('2'), "{text}");
        assert!(text.contains("فیلد"), "{text}");
    }

    #[test]
    fn snapshots_are_shared_and_transcript_layers_remain_distinct() {
        let (mailbox, _receiver) = UiMailbox::new(2);
        let snapshot = UiSnapshot {
            microphone_available: true,
            finalized_text: "سلام".into(),
            provisional_text: "there".into(),
            ..UiSnapshot::default()
        };
        assert!(mailbox.publish(snapshot.clone()));
        assert_eq!(mailbox.try_snapshot(), Some(snapshot));
    }

    #[test]
    fn one_control_toggles_without_double_start() {
        use DictationState::*;
        for state in [Idle, Stopped, FatalError] {
            assert_eq!(toggle_action(state), UiAction::Start, "{state:?}");
        }
        for state in [Starting, Listening, Finalizing, RecoverableError] {
            assert_eq!(toggle_action(state), UiAction::Stop, "{state:?}");
        }
    }

    #[test]
    fn every_state_has_a_persian_label() {
        use DictationState::*;
        for state in [
            Idle,
            Starting,
            Listening,
            Finalizing,
            Stopped,
            RecoverableError,
            FatalError,
        ] {
            let label = state_label_fa(state);
            assert!(!label.is_empty());
            assert_eq!(text_direction(label), TextDirection::RightToLeft);
        }
    }

    #[test]
    fn errors_are_presented_in_persian_without_leaking_raw_detail() {
        let msg = error_message_fa("device disappeared: private driver detail");
        assert!(msg.contains("میکروفون"));
        assert!(!msg.contains("private"));
    }
}
