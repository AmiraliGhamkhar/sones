//! Platform-independent geometry and button logic for the floating overlay.
//!
//! The Win32 renderer (`ui::overlay`) only paints what this module decides
//! and forwards clicks through [`hit_test`] and [`Button::action`], so the
//! decisions are unit-tested on every platform.

use crate::dictation::state::DictationState;
use crate::ui::floating::{UiAction, UiSnapshot, toggle_action};

/// Overlay client width in pixels (before DPI scaling).
pub const WIDTH: i32 = 380;
/// Overlay client height in pixels (before DPI scaling).
pub const HEIGHT: i32 = 172;
/// Height of the draggable header strip.
pub const HEADER_HEIGHT: i32 = 30;
/// Number of buttons in the bottom row.
pub const BUTTONS: usize = 3;

/// A rectangle in overlay client coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    /// Left edge (inclusive).
    pub left: i32,
    /// Top edge (inclusive).
    pub top: i32,
    /// Right edge (exclusive).
    pub right: i32,
    /// Bottom edge (exclusive).
    pub bottom: i32,
}

impl Rect {
    /// Whether the point lies inside the rectangle.
    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.left && x < self.right && y >= self.top && y < self.bottom
    }
}

/// Header strip: status line and drag handle.
pub fn header_rect() -> Rect {
    Rect {
        left: 0,
        top: 0,
        right: WIDTH,
        bottom: HEADER_HEIGHT,
    }
}

/// Microphone level meter: a small bar at the right end of the header.
pub fn level_meter_rect() -> Rect {
    Rect {
        left: WIDTH - 10 - 60,
        top: (HEADER_HEIGHT - 8) / 2,
        right: WIDTH - 10,
        bottom: (HEADER_HEIGHT - 8) / 2 + 8,
    }
}

/// Header status text area (left of the level meter).
pub fn status_text_rect() -> Rect {
    Rect {
        left: 10,
        top: 0,
        right: level_meter_rect().left - 8,
        bottom: HEADER_HEIGHT,
    }
}

/// Bottom of the meter scale, dBFS (an empty bar).
pub const METER_FLOOR_DBFS: i16 = -60;

/// Filled width of the level meter for `level_db` dBFS: linear in dB from
/// [`METER_FLOOR_DBFS`] (empty) to 0 dBFS (full).
pub fn level_meter_fill(level_db: i16) -> i32 {
    let meter = level_meter_rect();
    let width = meter.right - meter.left;
    let floor = i32::from(METER_FLOOR_DBFS);
    let db = i32::from(level_db).clamp(floor, 0);
    (db - floor) * width / -floor
}

/// Area for finalized (stable) text.
pub fn final_text_rect() -> Rect {
    Rect {
        left: 10,
        top: HEADER_HEIGHT + 4,
        right: WIDTH - 10,
        bottom: HEADER_HEIGHT + 70,
    }
}

/// Area for the live provisional hypothesis, visually subordinate.
pub fn provisional_text_rect() -> Rect {
    Rect {
        left: 10,
        top: HEADER_HEIGHT + 72,
        right: WIDTH - 10,
        bottom: HEADER_HEIGHT + 96,
    }
}

/// Rectangle of bottom-row button `index` (0-based, left to right).
pub fn button_rect(index: usize) -> Rect {
    let gap = 10;
    let width = (WIDTH - gap * (BUTTONS as i32 + 1)) / BUTTONS as i32;
    let left = gap + index as i32 * (width + gap);
    Rect {
        left,
        top: HEIGHT - 38,
        right: left + width,
        bottom: HEIGHT - 8,
    }
}

/// What a pointer press at a client coordinate refers to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hit {
    /// The header: start moving the overlay.
    Drag,
    /// Bottom-row button by index.
    Button(usize),
    /// Nothing interactive.
    None,
}

/// Map a client coordinate to the control under it.
pub fn hit_test(x: i32, y: i32) -> Hit {
    if header_rect().contains(x, y) {
        return Hit::Drag;
    }
    (0..BUTTONS)
        .find(|&i| button_rect(i).contains(x, y))
        .map_or(Hit::None, Hit::Button)
}

/// Logical overlay buttons.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    /// Start or stop dictation, depending on state.
    Toggle,
    /// Open the pending-recovery review panel.
    Review,
    /// Quit the application.
    Quit,
    /// Copy recovery text to the clipboard.
    Copy,
    /// First press arms clearing; nothing is deleted yet.
    ArmClear,
    /// Second press confirms and clears recovery text.
    ConfirmClear,
    /// Leave the recovery review panel.
    Back,
}

/// Overlay-local interaction state that is not part of the core snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LocalState {
    /// The clear button was pressed once and waits for confirmation.
    pub clear_armed: bool,
}

/// The three bottom-row buttons for the current view.
pub fn buttons(snapshot: &UiSnapshot, local: LocalState) -> [Button; BUTTONS] {
    if snapshot.inspect_recovery {
        let clear = if local.clear_armed {
            Button::ConfirmClear
        } else {
            Button::ArmClear
        };
        [Button::Copy, clear, Button::Back]
    } else {
        [Button::Toggle, Button::Review, Button::Quit]
    }
}

impl Button {
    /// Persian caption for the button in the given state.
    pub fn label_fa(self, state: DictationState) -> &'static str {
        match self {
            Button::Toggle => match toggle_action(state) {
                UiAction::Stop => "توقف",
                _ => "شروع",
            },
            Button::Review => "متن‌های بازیابی",
            Button::Quit => "خروج",
            Button::Copy => "کپی",
            Button::ArmClear => "پاک کردن",
            Button::ConfirmClear => "تأیید پاک کردن",
            Button::Back => "بازگشت",
        }
    }

    /// The core action a press sends, and the new local state.
    /// `ArmClear` sends nothing: deletion always needs a second press.
    pub fn press(self, state: DictationState) -> (Option<UiAction>, LocalState) {
        let disarmed = LocalState { clear_armed: false };
        match self {
            Button::Toggle => (Some(toggle_action(state)), disarmed),
            Button::Review => (Some(UiAction::ReviewRecovery), disarmed),
            Button::Quit => (Some(UiAction::Close), disarmed),
            Button::Copy => (Some(UiAction::CopyRecovery), disarmed),
            Button::ArmClear => (None, LocalState { clear_armed: true }),
            Button::ConfirmClear => (Some(UiAction::ClearRecovery), disarmed),
            Button::Back => (Some(UiAction::CloseRecoveryReview), disarmed),
        }
    }
}

/// Maximum width of the caret preview bubble (pixels).
pub const BUBBLE_MAX_WIDTH: i32 = 520;
/// Gap between the caret and the bubble (pixels).
pub const BUBBLE_GAP: i32 = 6;

/// Screen position of the caret preview bubble.
///
/// `caret` is the caret rectangle in screen coordinates (left, top, height),
/// `size` the bubble size and `work` the monitor work area. The bubble sits
/// just below the caret (above it when there is no room below), with its
/// right edge at the caret for right-to-left text and its left edge at the
/// caret otherwise, and is kept inside the work area.
pub fn bubble_origin(
    caret: (i32, i32, i32),
    size: (i32, i32),
    work: Rect,
    rtl: bool,
) -> (i32, i32) {
    let (cx, ctop, ch) = caret;
    let (w, h) = size;
    let mut x = if rtl { cx - w + 12 } else { cx - 12 };
    let mut y = ctop + ch.max(1) + BUBBLE_GAP;
    if y + h > work.bottom {
        y = ctop - h - BUBBLE_GAP;
    }
    x = x.min(work.right - w).max(work.left);
    y = y.min(work.bottom - h).max(work.top);
    (x, y)
}

/// Keep at most `max_chars` characters from the end of `text`, so the
/// newest dictated words stay visible in the small overlay.
pub fn tail_chars(text: &str, max_chars: usize) -> &str {
    let count = text.chars().count();
    if count <= max_chars {
        return text;
    }
    let skip = count - max_chars;
    let start = text.char_indices().nth(skip).map_or(0, |(i, _)| i);
    &text[start..]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buttons_do_not_overlap_and_fit_inside() {
        for i in 0..BUTTONS {
            let r = button_rect(i);
            assert!(r.left >= 0 && r.right <= WIDTH && r.bottom <= HEIGHT);
            assert!(r.top >= provisional_text_rect().bottom);
            if i + 1 < BUTTONS {
                assert!(r.right < button_rect(i + 1).left);
            }
        }
    }

    #[test]
    fn bubble_sits_below_the_caret_and_stays_on_screen() {
        let work = Rect {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
        };
        // Below the caret, right edge near it for RTL.
        assert_eq!(
            bubble_origin((800, 300, 20), (200, 30), work, true),
            (612, 326)
        );
        assert_eq!(
            bubble_origin((800, 300, 20), (200, 30), work, false),
            (788, 326)
        );
        // No room below: above the caret.
        assert_eq!(
            bubble_origin((800, 1020, 18), (200, 30), work, false),
            (788, 984)
        );
        // Clamped at the edges.
        assert_eq!(bubble_origin((5, 300, 20), (200, 30), work, true).0, 0);
        assert_eq!(
            bubble_origin((1910, 300, 20), (200, 30), work, false).0,
            1720
        );
    }

    #[test]
    fn hit_test_maps_regions() {
        assert_eq!(hit_test(5, 5), Hit::Drag);
        for i in 0..BUTTONS {
            let r = button_rect(i);
            assert_eq!(
                hit_test((r.left + r.right) / 2, (r.top + r.bottom) / 2),
                Hit::Button(i)
            );
        }
        assert_eq!(hit_test(WIDTH / 2, HEADER_HEIGHT + 20), Hit::None);
        assert_eq!(hit_test(-1, 5), Hit::None);
    }

    #[test]
    fn normal_view_toggles_and_recovery_view_needs_two_presses_to_clear() {
        let mut snap = UiSnapshot::default();
        let local = LocalState::default();
        assert_eq!(
            buttons(&snap, local),
            [Button::Toggle, Button::Review, Button::Quit]
        );
        assert_eq!(
            Button::Toggle.press(DictationState::Idle).0,
            Some(UiAction::Start)
        );
        assert_eq!(
            Button::Toggle.press(DictationState::Listening).0,
            Some(UiAction::Stop)
        );
        assert_eq!(Button::Toggle.label_fa(DictationState::Listening), "توقف");

        snap.inspect_recovery = true;
        assert_eq!(
            buttons(&snap, local),
            [Button::Copy, Button::ArmClear, Button::Back]
        );
        let (action, armed) = Button::ArmClear.press(DictationState::Idle);
        assert_eq!(action, None, "first press must not delete anything");
        assert!(armed.clear_armed);
        assert_eq!(
            buttons(&snap, armed),
            [Button::Copy, Button::ConfirmClear, Button::Back]
        );
        let (action, after) = Button::ConfirmClear.press(DictationState::Idle);
        assert_eq!(action, Some(UiAction::ClearRecovery));
        assert!(!after.clear_armed);
        let (action, after) = Button::Back.press(DictationState::Idle);
        assert_eq!(action, Some(UiAction::CloseRecoveryReview));
        assert!(!after.clear_armed, "leaving the panel disarms clearing");
    }

    #[test]
    fn level_meter_sits_in_the_header_right_of_the_status_text() {
        let meter = level_meter_rect();
        let header = header_rect();
        assert!(meter.left >= header.left && meter.right <= header.right);
        assert!(meter.top >= header.top && meter.bottom <= header.bottom);
        assert!(status_text_rect().right < meter.left);
    }

    #[test]
    fn level_meter_fill_is_linear_in_db_and_clamped() {
        let width = level_meter_rect().right - level_meter_rect().left;
        assert_eq!(level_meter_fill(-100), 0);
        assert_eq!(level_meter_fill(METER_FLOOR_DBFS), 0);
        assert_eq!(level_meter_fill(-30), width / 2);
        assert_eq!(level_meter_fill(0), width);
        assert_eq!(level_meter_fill(6), width);
    }

    #[test]
    fn tail_keeps_the_newest_characters_on_char_boundaries() {
        assert_eq!(tail_chars("abc", 5), "abc");
        assert_eq!(tail_chars("abcdef", 3), "def");
        assert_eq!(tail_chars("سلام دنیا", 4), "دنیا");
    }
}
