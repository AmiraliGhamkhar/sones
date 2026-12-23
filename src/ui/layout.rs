//! Platform-independent geometry, visuals and menu logic for the floating
//! round button.
//!
//! The overlay is ONE round button (no panel): left click toggles
//! dictation, a drag moves it, the right-click menu holds everything else.
//! The Win32 renderer (`ui::overlay`) only paints what this module decides
//! and forwards pointer, keyboard and menu input through [`hit_circle`],
//! [`is_drag`] and [`MenuCommand::press`], so every decision is unit-tested
//! on every platform.

use crate::dictation::state::DictationState;
use crate::ui::floating::{UiAction, UiSnapshot, state_label_fa, toggle_action};

/// Button diameter in pixels at 96 DPI (100 % scaling).
pub const BUTTON_DIAMETER: i32 = 56;
/// Pointer travel (pixels at 96 DPI) after which a press becomes a drag
/// instead of a click.
pub const DRAG_THRESHOLD: i32 = 4;
/// Reference DPI of the unscaled sizes.
pub const BASE_DPI: u32 = 96;

/// A rectangle in screen or client coordinates.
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

    /// Width in pixels.
    pub fn width(&self) -> i32 {
        self.right - self.left
    }

    /// Height in pixels.
    pub fn height(&self) -> i32 {
        self.bottom - self.top
    }
}

/// Scale a 96-DPI length to `dpi` (rounded; `dpi` 0 is treated as 96).
pub fn scale(px: i32, dpi: u32) -> i32 {
    let dpi = if dpi == 0 { BASE_DPI } else { dpi } as i64;
    ((i64::from(px) * dpi + i64::from(BASE_DPI / 2)) / i64::from(BASE_DPI)) as i32
}

/// Button diameter (= window width and height) at `dpi`.
pub fn button_size(dpi: u32) -> i32 {
    scale(BUTTON_DIAMETER, dpi).max(24)
}

/// Whether the client point `(x, y)` lies on the round button of
/// diameter `size` (the window region is the same circle, so clicks in the
/// square's corners never reach the window at all).
pub fn hit_circle(x: i32, y: i32, size: i32) -> bool {
    // Pixel centers, doubled to stay in integers.
    let d = i64::from(size);
    let dx = 2 * i64::from(x) + 1 - d;
    let dy = 2 * i64::from(y) + 1 - d;
    dx * dx + dy * dy <= d * d
}

/// Whether a press that started at `from` and is now at `to` (screen
/// pixels) has become a drag at `dpi`.
pub fn is_drag(from: (i32, i32), to: (i32, i32), dpi: u32) -> bool {
    let limit = scale(DRAG_THRESHOLD, dpi).max(1);
    (to.0 - from.0).abs() > limit || (to.1 - from.1).abs() > limit
}

/// Keep a button of diameter `size` whose top-left corner is `origin`
/// fully inside the monitor work area `work`. A saved position from
/// another monitor layout is pulled back on screen.
pub fn clamp_origin(origin: (i32, i32), size: i32, work: Rect) -> (i32, i32) {
    let max_x = (work.right - size).max(work.left);
    let max_y = (work.bottom - size).max(work.top);
    (
        origin.0.clamp(work.left, max_x),
        origin.1.clamp(work.top, max_y),
    )
}

/// What the button shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Visual {
    /// Ready: gray microphone.
    Idle,
    /// Capturing: red, with the input-level ring.
    Listening,
    /// Starting or finalizing: working indicator.
    Working,
    /// An error, a microphone problem or text waiting in recovery: orange,
    /// with the count badge.
    Alert,
}

/// The visual state for a snapshot. Listening wins over recovery (the
/// badge still shows the count); errors win over idle.
pub fn visual(snapshot: &UiSnapshot) -> Visual {
    match snapshot.state {
        DictationState::Listening => Visual::Listening,
        DictationState::Starting | DictationState::Finalizing => Visual::Working,
        DictationState::RecoverableError | DictationState::FatalError => Visual::Alert,
        DictationState::Idle | DictationState::Stopped => {
            if snapshot.error_fa.is_some()
                || !snapshot.microphone_available
                || badge_count(snapshot) > 0
            {
                Visual::Alert
            } else {
                Visual::Idle
            }
        }
    }
}

/// Number on the badge: texts in recovery plus sentences waiting for a
/// text field.
pub fn badge_count(snapshot: &UiSnapshot) -> usize {
    snapshot
        .recovery_count
        .saturating_add(snapshot.pending_segments)
}

/// Badge caption (Persian digits; "+۹" above nine), or `None` for no badge.
pub fn badge_text(count: usize) -> Option<String> {
    match count {
        0 => None,
        1..=9 => Some(persian_digits(&count.to_string())),
        _ => Some("+۹".into()),
    }
}

fn persian_digits(ascii: &str) -> String {
    ascii
        .chars()
        .map(|c| match c.to_digit(10) {
            Some(d) => char::from_u32(0x06F0 + d).unwrap_or(c),
            None => c,
        })
        .collect()
}

/// Badge circle (center x, center y, radius) inside a button of `size`:
/// upper right, fully inside the round window.
pub fn badge_circle(size: i32) -> (i32, i32, i32) {
    let r = (size * 15 / 100).max(6);
    // Center on the 45° diagonal, a third of the size from the middle.
    let offset = size * 236 / 1000;
    (size / 2 + offset, size / 2 - offset, r)
}

/// Bottom of the level scale, dBFS (no ring).
pub const METER_FLOOR_DBFS: i16 = -60;

/// Thickness of the input-level ring for `level_db` dBFS in a button of
/// `size`: linear in dB from [`METER_FLOOR_DBFS`] (none) to 0 dBFS (an
/// eighth of the diameter).
pub fn level_ring_width(level_db: i16, size: i32) -> i32 {
    let max = (size / 8).max(2);
    let floor = i32::from(METER_FLOOR_DBFS);
    let db = i32::from(level_db).clamp(floor, 0);
    (db - floor) * max / -floor
}

/// Accessible window name (read by screen readers and shown in tools):
/// the product, the role and the current state.
pub fn accessible_name(snapshot: &UiSnapshot) -> String {
    let mut name = format!("Sones – دکمهٔ دیکته: {}", state_label_fa(snapshot.state));
    if !snapshot.microphone_available {
        name.push_str("، میکروفون در دسترس نیست");
    }
    if let Some(warning) = snapshot.input_warning {
        name.push_str("، ");
        name.push_str(crate::ui::floating::level_warning_fa(warning));
    }
    let count = badge_count(snapshot);
    if count > 0 {
        name.push_str(&format!("، {count} متن در انتظار"));
    }
    name
}

/// Overlay-local interaction state that is not part of the core snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LocalState {
    /// "Clear recovery" was chosen once and waits for confirmation.
    pub clear_armed: bool,
}

/// What a menu entry (or the button itself) does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuCommand {
    /// Start or stop dictation, depending on state.
    Toggle,
    /// Use this microphone ("default" = the system default).
    Microphone(String),
    /// Show the recovery texts in the bubble.
    ReviewRecovery,
    /// Hide the recovery texts.
    CloseRecoveryReview,
    /// Copy every recovery text to the clipboard.
    CopyRecovery,
    /// First step of clearing recovery: nothing is deleted yet.
    ArmClear,
    /// Second step: clear every recovery text.
    ConfirmClear,
    /// Switch the high-contrast palette.
    HighContrast(bool),
    /// Open the configuration file (handled by the renderer).
    OpenSettings,
    /// Quit (stops and finalizes any active dictation first).
    Quit,
}

impl MenuCommand {
    /// The core action this command posts, and the new local state.
    /// `ArmClear` and `OpenSettings` post nothing.
    pub fn press(&self, state: DictationState) -> (Option<UiAction>, LocalState) {
        let disarmed = LocalState { clear_armed: false };
        match self {
            MenuCommand::Toggle => (Some(toggle_action(state)), disarmed),
            MenuCommand::Microphone(name) => {
                (Some(UiAction::SelectMicrophone(name.clone())), disarmed)
            }
            MenuCommand::ReviewRecovery => (Some(UiAction::ReviewRecovery), disarmed),
            MenuCommand::CloseRecoveryReview => (Some(UiAction::CloseRecoveryReview), disarmed),
            MenuCommand::CopyRecovery => (Some(UiAction::CopyRecovery), disarmed),
            MenuCommand::ArmClear => (None, LocalState { clear_armed: true }),
            MenuCommand::ConfirmClear => (Some(UiAction::ClearRecovery), disarmed),
            MenuCommand::HighContrast(on) => (Some(UiAction::SetHighContrast(*on)), disarmed),
            MenuCommand::OpenSettings => (None, disarmed),
            MenuCommand::Quit => (Some(UiAction::Close), disarmed),
        }
    }
}

/// One entry of the right-click menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuNode {
    /// A command with its Persian caption.
    Item {
        /// Win32 menu command id (unique, non-zero).
        id: u32,
        /// Persian caption.
        label: String,
        /// What it does.
        command: MenuCommand,
        /// Shown with a check mark.
        checked: bool,
        /// Selectable.
        enabled: bool,
    },
    /// A separator line.
    Separator,
    /// A submenu.
    Submenu {
        /// Persian caption.
        label: String,
        /// Its entries.
        items: Vec<MenuNode>,
        /// Selectable.
        enabled: bool,
    },
}

const ID_TOGGLE: u32 = 1;
const ID_MIC_BASE: u32 = 100;
const ID_REVIEW: u32 = 200;
const ID_CLOSE_REVIEW: u32 = 201;
const ID_COPY: u32 = 202;
const ID_ARM_CLEAR: u32 = 203;
const ID_CONFIRM_CLEAR: u32 = 204;
const ID_CONTRAST: u32 = 300;
const ID_SETTINGS: u32 = 400;
const ID_QUIT: u32 = 900;
/// Most microphones listed in the menu.
const MAX_MICROPHONES: usize = 64;

fn item(id: u32, label: &str, command: MenuCommand, checked: bool, enabled: bool) -> MenuNode {
    MenuNode::Item {
        id,
        label: label.into(),
        command,
        checked,
        enabled,
    }
}

/// The right-click menu for the current state. `settings_path_exists`:
/// whether a configuration file exists to open.
pub fn menu(snapshot: &UiSnapshot, local: LocalState, settings_path_exists: bool) -> Vec<MenuNode> {
    let toggle = match toggle_action(snapshot.state) {
        UiAction::Stop => "توقف دیکته",
        _ => "شروع دیکته",
    };
    let idle = matches!(
        snapshot.state,
        DictationState::Idle | DictationState::Stopped | DictationState::FatalError
    );
    let current = snapshot.microphone_name.as_str();
    let mut microphones = vec![item(
        ID_MIC_BASE,
        "پیش‌فرض سیستم",
        MenuCommand::Microphone("default".into()),
        current.eq_ignore_ascii_case("default"),
        idle,
    )];
    for (i, name) in snapshot
        .available_microphones
        .iter()
        .take(MAX_MICROPHONES)
        .enumerate()
    {
        microphones.push(item(
            ID_MIC_BASE + 1 + i as u32,
            name,
            MenuCommand::Microphone(name.clone()),
            name.eq_ignore_ascii_case(current),
            idle,
        ));
    }
    // Untyped text (the recovery store): no submenu, only the entries that
    // apply, shown while there is text (or its review is open).
    let count = snapshot.recovery_count;
    let has_recovery = count > 0;
    let mut untyped = Vec::new();
    if has_recovery {
        untyped.push(item(
            ID_COPY,
            &format!("کپی متن تایپ‌نشده ({})", persian_digits(&count.to_string())),
            MenuCommand::CopyRecovery,
            false,
            true,
        ));
    }
    if snapshot.inspect_recovery {
        untyped.push(item(
            ID_CLOSE_REVIEW,
            "بستن نمایش متن تایپ‌نشده",
            MenuCommand::CloseRecoveryReview,
            false,
            true,
        ));
    } else if has_recovery {
        untyped.push(item(
            ID_REVIEW,
            "نمایش متن تایپ‌نشده",
            MenuCommand::ReviewRecovery,
            false,
            true,
        ));
    }
    if has_recovery {
        untyped.push(if local.clear_armed {
            item(
                ID_CONFIRM_CLEAR,
                "تأیید: پاک کردن متن تایپ‌نشده",
                MenuCommand::ConfirmClear,
                false,
                true,
            )
        } else {
            item(
                ID_ARM_CLEAR,
                "پاک کردن متن تایپ‌نشده…",
                MenuCommand::ArmClear,
                false,
                true,
            )
        });
    }
    let mut nodes = vec![
        item(ID_TOGGLE, toggle, MenuCommand::Toggle, false, true),
        MenuNode::Separator,
    ];
    if !untyped.is_empty() {
        nodes.extend(untyped);
        nodes.push(MenuNode::Separator);
    }
    nodes.extend([
        MenuNode::Submenu {
            label: "میکروفون".into(),
            items: microphones,
            enabled: true,
        },
        item(
            ID_CONTRAST,
            "کنتراست بالا",
            MenuCommand::HighContrast(!snapshot.high_contrast),
            snapshot.high_contrast,
            true,
        ),
        item(
            ID_SETTINGS,
            "باز کردن فایل تنظیمات",
            MenuCommand::OpenSettings,
            false,
            settings_path_exists,
        ),
        MenuNode::Separator,
        item(ID_QUIT, "خروج", MenuCommand::Quit, false, true),
    ]);
    nodes
}

/// The command of the enabled menu entry with Win32 id `id`.
pub fn command_for(menu: &[MenuNode], id: u32) -> Option<MenuCommand> {
    for node in menu {
        match node {
            MenuNode::Item {
                id: item_id,
                command,
                enabled,
                ..
            } if *item_id == id && *enabled => return Some(command.clone()),
            MenuNode::Submenu { items, enabled, .. } if *enabled => {
                if let Some(command) = command_for(items, id) {
                    return Some(command);
                }
            }
            _ => {}
        }
    }
    None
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
/// newest dictated words stay visible.
pub fn tail_chars(text: &str, max_chars: usize) -> &str {
    let count = text.chars().count();
    if count <= max_chars {
        return text;
    }
    let skip = count - max_chars;
    let start = text.char_indices().nth(skip).map_or(0, |(i, _)| i);
    &text[start..]
}

/// What the caret bubble shows, by priority.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BubbleContent {
    /// Nothing: the bubble is hidden.
    Hidden,
    /// Live (not yet final) words.
    Live(String),
    /// Information the user asked for (recovery texts).
    Info(String),
    /// An error or warning in Persian.
    Alert(String),
}

/// Decide the bubble content. `fresh_error`: the snapshot's error appeared
/// recently enough to still be shown (the renderer times it).
pub fn bubble_content(snapshot: &UiSnapshot, fresh_error: bool) -> BubbleContent {
    if snapshot.inspect_recovery {
        let text = if snapshot.recovery_text.is_empty() {
            "متن تایپ‌نشده‌ای نیست.".to_string()
        } else {
            snapshot.recovery_text.clone()
        };
        return BubbleContent::Info(text);
    }
    if fresh_error && let Some(error) = snapshot.error_fa.as_ref() {
        return BubbleContent::Alert(error.clone());
    }
    let listening = matches!(
        snapshot.state,
        DictationState::Listening | DictationState::Finalizing
    );
    if listening && snapshot.pending_segments > 0 {
        return BubbleContent::Alert(crate::ui::floating::pending_message_fa(
            snapshot.pending_segments,
        ));
    }
    if listening && snapshot.caret_preview && !snapshot.provisional_text.trim().is_empty() {
        return BubbleContent::Live(snapshot.provisional_text.clone());
    }
    BubbleContent::Hidden
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn circle_hit_test_excludes_the_corners() {
        let size = button_size(96);
        assert_eq!(size, 56);
        assert!(hit_circle(size / 2, size / 2, size));
        assert!(hit_circle(0, size / 2, size));
        assert!(hit_circle(size - 1, size / 2, size));
        assert!(hit_circle(size / 2, 0, size));
        assert!(!hit_circle(0, 0, size));
        assert!(!hit_circle(size - 1, size - 1, size));
        assert!(!hit_circle(4, 4, size));
        assert!(!hit_circle(-1, size / 2, size));
        assert!(!hit_circle(size, size / 2, size));
        // Every hit lies inside the square window.
        for y in -2..size + 2 {
            for x in -2..size + 2 {
                if hit_circle(x, y, size) {
                    assert!(x >= 0 && y >= 0 && x < size && y < size, "({x},{y})");
                }
            }
        }
    }

    #[test]
    fn sizes_scale_with_dpi() {
        assert_eq!(button_size(96), 56);
        assert_eq!(button_size(120), 70);
        assert_eq!(button_size(144), 84);
        assert_eq!(button_size(192), 112);
        assert_eq!(button_size(0), 56, "unknown DPI = 100 %");
        assert_eq!(scale(DRAG_THRESHOLD, 192), 8);
    }

    #[test]
    fn small_moves_are_clicks_and_larger_ones_drags() {
        assert!(!is_drag((100, 100), (103, 97), 96));
        assert!(is_drag((100, 100), (105, 100), 96));
        assert!(is_drag((100, 100), (100, 94), 96));
        // At 200 % the threshold doubles.
        assert!(!is_drag((100, 100), (107, 100), 192));
        assert!(is_drag((100, 100), (109, 100), 192));
    }

    #[test]
    fn button_fits_on_screen_at_any_position_and_dpi() {
        let works = [
            Rect {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1040,
            },
            Rect {
                left: -1280,
                top: -200,
                right: 0,
                bottom: 824,
            },
            Rect {
                left: 0,
                top: 0,
                right: 40,
                bottom: 40,
            },
        ];
        for dpi in [96, 120, 144, 192, 288] {
            let size = button_size(dpi);
            for work in works {
                for x in (-5000..5000).step_by(397) {
                    for y in (-5000..5000).step_by(397) {
                        let (cx, cy) = clamp_origin((x, y), size, work);
                        assert!(cx >= work.left && cy >= work.top);
                        if work.width() >= size && work.height() >= size {
                            assert!(cx + size <= work.right, "x {x} dpi {dpi}");
                            assert!(cy + size <= work.bottom, "y {y} dpi {dpi}");
                        }
                    }
                }
            }
        }
        // A position already on screen is kept.
        let work = works[0];
        assert_eq!(clamp_origin((24, 24), 56, work), (24, 24));
    }

    #[test]
    fn badge_sits_inside_the_round_window() {
        for dpi in [96, 144, 192] {
            let size = button_size(dpi);
            let (cx, cy, r) = badge_circle(size);
            let half = f64::from(size) / 2.0;
            let dist = (f64::from(cx) - half).hypot(f64::from(cy) - half);
            assert!(dist + f64::from(r) <= half + 1.0, "dpi {dpi}");
            assert!(cx > size / 2 && cy < size / 2, "upper right");
        }
        assert_eq!(badge_text(0), None);
        assert_eq!(badge_text(3).as_deref(), Some("۳"));
        assert_eq!(badge_text(12).as_deref(), Some("+۹"));
    }

    #[test]
    fn visual_follows_state_errors_and_recovery() {
        let mut snap = UiSnapshot {
            microphone_available: true,
            ..UiSnapshot::default()
        };
        assert_eq!(visual(&snap), Visual::Idle);
        snap.state = DictationState::Listening;
        snap.recovery_count = 2;
        assert_eq!(visual(&snap), Visual::Listening, "listening wins");
        snap.state = DictationState::Finalizing;
        assert_eq!(visual(&snap), Visual::Working);
        snap.state = DictationState::Stopped;
        assert_eq!(visual(&snap), Visual::Alert, "recovery waiting");
        snap.recovery_count = 0;
        assert_eq!(visual(&snap), Visual::Idle);
        snap.error_fa = Some("خطا".into());
        assert_eq!(visual(&snap), Visual::Alert);
        snap.error_fa = None;
        snap.microphone_available = false;
        assert_eq!(visual(&snap), Visual::Alert);
        snap.state = DictationState::RecoverableError;
        assert_eq!(visual(&snap), Visual::Alert);
    }

    #[test]
    fn level_ring_is_linear_in_db_and_clamped() {
        let size = 56;
        let max = size / 8;
        assert_eq!(level_ring_width(-100, size), 0);
        assert_eq!(level_ring_width(METER_FLOOR_DBFS, size), 0);
        assert_eq!(level_ring_width(-30, size), max / 2);
        assert_eq!(level_ring_width(0, size), max);
        assert_eq!(level_ring_width(6, size), max);
    }

    #[test]
    fn menu_maps_every_command_and_needs_two_steps_to_clear() {
        let mut snap = UiSnapshot {
            available_microphones: vec!["USB Mic".into(), "Headset".into()],
            microphone_name: "USB Mic".into(),
            recovery_count: 2,
            ..UiSnapshot::default()
        };
        let local = LocalState::default();
        let m = menu(&snap, local, true);
        assert_eq!(command_for(&m, ID_TOGGLE), Some(MenuCommand::Toggle));
        assert_eq!(
            MenuCommand::Toggle.press(DictationState::Idle).0,
            Some(UiAction::Start)
        );
        assert_eq!(
            MenuCommand::Toggle.press(DictationState::Listening).0,
            Some(UiAction::Stop)
        );
        assert_eq!(
            command_for(&m, ID_MIC_BASE + 2),
            Some(MenuCommand::Microphone("Headset".into()))
        );
        assert_eq!(
            command_for(&m, ID_MIC_BASE),
            Some(MenuCommand::Microphone("default".into()))
        );
        // The current microphone is checked.
        let Some(MenuNode::Submenu { items, .. }) = m
            .iter()
            .find(|node| matches!(node, MenuNode::Submenu { label, .. } if label == "میکروفون"))
        else {
            panic!("microphone submenu");
        };
        assert!(matches!(&items[1], MenuNode::Item { checked: true, .. }));
        assert_eq!(
            command_for(&m, ID_REVIEW),
            Some(MenuCommand::ReviewRecovery)
        );
        assert_eq!(command_for(&m, ID_COPY), Some(MenuCommand::CopyRecovery));
        assert_eq!(command_for(&m, ID_CONFIRM_CLEAR), None, "not armed yet");
        let (action, armed) = command_for(&m, ID_ARM_CLEAR)
            .unwrap()
            .press(DictationState::Idle);
        assert_eq!(action, None, "first step deletes nothing");
        assert!(armed.clear_armed);
        let m = menu(&snap, armed, true);
        let (action, after) = command_for(&m, ID_CONFIRM_CLEAR)
            .unwrap()
            .press(DictationState::Idle);
        assert_eq!(action, Some(UiAction::ClearRecovery));
        assert!(!after.clear_armed);
        assert_eq!(
            command_for(&m, ID_CONTRAST)
                .unwrap()
                .press(DictationState::Idle)
                .0,
            Some(UiAction::SetHighContrast(true))
        );
        assert_eq!(
            command_for(&m, ID_SETTINGS),
            Some(MenuCommand::OpenSettings)
        );
        assert_eq!(
            command_for(&m, ID_QUIT)
                .unwrap()
                .press(DictationState::Idle)
                .0,
            Some(UiAction::Close)
        );
        // Settings without a file, recovery without texts, microphones
        // while listening: disabled.
        snap.recovery_count = 0;
        snap.state = DictationState::Listening;
        let m = menu(&snap, LocalState::default(), false);
        assert_eq!(command_for(&m, ID_SETTINGS), None);
        assert_eq!(command_for(&m, ID_COPY), None);
        assert_eq!(command_for(&m, ID_MIC_BASE + 1), None);
        // Open review: the entry closes it instead.
        snap.inspect_recovery = true;
        let m = menu(&snap, LocalState::default(), false);
        assert_eq!(
            command_for(&m, ID_CLOSE_REVIEW),
            Some(MenuCommand::CloseRecoveryReview)
        );
        // Ids are unique.
        fn ids(nodes: &[MenuNode], out: &mut Vec<u32>) {
            for node in nodes {
                match node {
                    MenuNode::Item { id, .. } => out.push(*id),
                    MenuNode::Submenu { items, .. } => ids(items, out),
                    MenuNode::Separator => {}
                }
            }
        }
        let mut all = Vec::new();
        ids(&menu(&snap, LocalState::default(), true), &mut all);
        let count = all.len();
        all.sort_unstable();
        all.dedup();
        assert_eq!(all.len(), count);
        assert!(!all.contains(&0), "0 means 'no selection' to Win32");
    }

    #[test]
    fn untyped_text_entries_are_top_level_and_only_shown_when_needed() {
        let mut snap = UiSnapshot::default();
        let labels = |m: &[MenuNode]| -> Vec<String> {
            m.iter()
                .filter_map(|node| match node {
                    MenuNode::Item { label, .. } => Some(label.clone()),
                    MenuNode::Submenu { label, .. } => Some(label.clone()),
                    MenuNode::Separator => None,
                })
                .collect()
        };
        // Nothing waiting: no untyped-text entry and no recovery submenu.
        let m = menu(&snap, LocalState::default(), true);
        assert!(
            !labels(&m)
                .iter()
                .any(|l| l.contains("تایپ‌نشده") || l.contains("بازیابی")),
            "{:?}",
            labels(&m)
        );
        assert_eq!(command_for(&m, ID_COPY), None);
        assert_eq!(command_for(&m, ID_REVIEW), None);
        assert_eq!(command_for(&m, ID_ARM_CLEAR), None);
        // Text waiting: copy (with the count), show and clear, right after
        // Start/Stop, outside any submenu.
        snap.recovery_count = 2;
        let m = menu(&snap, LocalState::default(), true);
        let MenuNode::Item { label, command, .. } = &m[2] else {
            panic!("copy entry right after Start/Stop");
        };
        assert_eq!(command, &MenuCommand::CopyRecovery);
        assert!(
            label.contains("کپی متن تایپ‌نشده") && label.contains('۲'),
            "{label}"
        );
        assert_eq!(
            m.iter()
                .filter(|node| matches!(node, MenuNode::Submenu { .. }))
                .count(),
            1,
            "only the microphone submenu"
        );
        assert_eq!(
            command_for(&m, ID_REVIEW),
            Some(MenuCommand::ReviewRecovery)
        );
        assert_eq!(command_for(&m, ID_ARM_CLEAR), Some(MenuCommand::ArmClear));
    }

    #[test]
    fn accessible_name_names_the_role_state_and_count() {
        let mut snap = UiSnapshot {
            microphone_available: true,
            ..UiSnapshot::default()
        };
        let name = accessible_name(&snap);
        assert!(name.starts_with("Sones"), "{name}");
        assert!(name.contains("آماده"), "{name}");
        snap.recovery_count = 3;
        snap.state = DictationState::Listening;
        let name = accessible_name(&snap);
        assert!(
            name.contains("در حال شنیدن") && name.contains('3'),
            "{name}"
        );
    }

    #[test]
    fn bubble_shows_recovery_then_errors_then_pending_then_live_words() {
        let mut snap = UiSnapshot {
            state: DictationState::Listening,
            provisional_text: "بیمار".into(),
            ..UiSnapshot::default()
        };
        assert_eq!(
            bubble_content(&snap, false),
            BubbleContent::Live("بیمار".into())
        );
        snap.caret_preview = false;
        assert_eq!(bubble_content(&snap, false), BubbleContent::Hidden);
        snap.pending_segments = 1;
        assert!(matches!(
            bubble_content(&snap, false),
            BubbleContent::Alert(_)
        ));
        snap.error_fa = Some("خطا".into());
        assert_eq!(
            bubble_content(&snap, true),
            BubbleContent::Alert("خطا".into())
        );
        snap.inspect_recovery = true;
        assert!(matches!(
            bubble_content(&snap, true),
            BubbleContent::Info(_)
        ));
        // Errors show even with the live preview off and while idle.
        let idle = UiSnapshot {
            error_fa: Some("خطا".into()),
            caret_preview: false,
            ..UiSnapshot::default()
        };
        assert_eq!(
            bubble_content(&idle, true),
            BubbleContent::Alert("خطا".into())
        );
        assert_eq!(bubble_content(&idle, false), BubbleContent::Hidden);
    }

    #[test]
    fn bubble_sits_below_the_caret_and_stays_on_screen() {
        let work = Rect {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
        };
        assert_eq!(
            bubble_origin((800, 300, 20), (200, 30), work, true),
            (612, 326)
        );
        assert_eq!(
            bubble_origin((800, 300, 20), (200, 30), work, false),
            (788, 326)
        );
        assert_eq!(
            bubble_origin((800, 1020, 18), (200, 30), work, false),
            (788, 984)
        );
        assert_eq!(bubble_origin((5, 300, 20), (200, 30), work, true).0, 0);
        assert_eq!(
            bubble_origin((1910, 300, 20), (200, 30), work, false).0,
            1720
        );
    }

    #[test]
    fn tail_keeps_the_newest_characters_on_char_boundaries() {
        assert_eq!(tail_chars("abc", 5), "abc");
        assert_eq!(tail_chars("abcdef", 3), "def");
        assert_eq!(tail_chars("سلام دنیا", 4), "دنیا");
    }
}
