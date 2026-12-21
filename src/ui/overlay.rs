//! Native Win32 floating button (rc.4: a single round button, no panel).
//!
//! A small top-most round window that never takes focus away from the
//! field the user is dictating into:
//!
//! * created with `WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST`,
//!   created hidden, only ever shown through `SetWindowPos(SWP_NOACTIVATE)`,
//!   and answering `WM_MOUSEACTIVATE` with `MA_NOACTIVATE`, so a click
//!   leaves the caret where it was;
//! * its window region is a circle (`CreateEllipticRgn` + `SetWindowRgn`):
//!   clicks in the square's corners reach the window below;
//! * no child controls; it moves by mouse capture plus
//!   `SetWindowPos(SWP_NOACTIVATE)` instead of a caption drag.
//!
//! Interaction: left click toggles dictation (same rule as the global
//! hotkey); dragging moves it (the position is saved as `ui.position_x/y`,
//! kept on screen); right click (or the menu key / Shift+F10 when it has
//! keyboard focus) opens a Persian menu: microphone, recovery texts
//! (show, copy, clear in two steps), high contrast, open the settings
//! file, quit. Space/Enter toggle when the button has keyboard focus
//! (accessibility tools). The window name always says the role and state
//! for screen readers.
//!
//! Visuals: idle gray microphone; listening red with an input-level ring;
//! starting/finalizing a "working" dots glyph; errors / microphone
//! problems / texts in recovery orange with a count badge. Live words,
//! Persian error messages and recovery texts appear in the caret bubble
//! ([`crate::ui::caret`]), display only.
//!
//! The renderer only reads [`UiSnapshot`] and posts [`UiAction`] through
//! the [`UiMailbox`]; it never touches audio, ASR or injection. Decisions
//! (geometry, hit test, menu, visuals) live in [`crate::ui::layout`].

use std::time::{Duration, Instant};

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, CreateEllipticRgn, CreateFontW, CreatePen,
    CreateSolidBrush, DEFAULT_CHARSET, DT_CENTER, DT_SINGLELINE, DT_VCENTER, DeleteObject,
    DrawTextW, Ellipse, EndPaint, GetDC, GetDeviceCaps, GetMonitorInfoW, GetStockObject, HBRUSH,
    HDC, HFONT, HGDIOBJ, HPEN, InvalidateRect, LOGPIXELSX, LineTo, MONITOR_DEFAULTTONEAREST,
    MONITORINFO, MonitorFromPoint, MoveToEx, NULL_BRUSH, NULL_PEN, OUT_DEFAULT_PRECIS, PAINTSTRUCT,
    PS_SOLID, ReleaseDC, RoundRect, SelectObject, SetBkMode, SetTextColor, SetWindowRgn,
    TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, RegisterHotKey, ReleaseCapture, SetCapture, UnregisterHotKey, VK_RETURN,
    VK_SPACE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    GWLP_USERDATA, GetCursorPos, GetForegroundWindow, GetWindowLongPtrW, HMENU, HWND_TOPMOST,
    IsWindow, KillTimer, LoadCursorW, MENU_ITEM_FLAGS, MF_CHECKED, MF_GRAYED, MF_POPUP,
    MF_SEPARATOR, MF_STRING, PostMessageW, PostQuitMessage, RegisterClassW, SWP_HIDEWINDOW,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SetForegroundWindow,
    SetTimer, SetWindowLongPtrW, SetWindowPos, SetWindowTextW, TPM_LAYOUTRTL, TPM_NONOTIFY,
    TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu, WINDOW_EX_STYLE, WM_CAPTURECHANGED,
    WM_CONTEXTMENU, WM_DESTROY, WM_DPICHANGED, WM_ERASEBKGND, WM_HOTKEY, WM_KEYDOWN,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_NULL, WM_PAINT, WM_TIMER,
    WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use crate::ui::caret::BubbleKind;
use crate::ui::floating::{PostResult, UiAction, UiMailbox, UiSnapshot, toggle_action};
use crate::ui::hotkey::Hotkey;
use crate::ui::layout::{self, BubbleContent, LocalState, MenuCommand, MenuNode, Visual};

/// `WM_MOUSEACTIVATE` result: do not activate, do not discard the click.
const MA_NOACTIVATE: isize = 3;
/// Refresh timer id and period (~20 frames per second).
const TIMER_REFRESH: usize = 1;
const REFRESH_MS: u32 = 50;
/// Hotkey id registered on the button window.
const HOTKEY_ID: i32 = 1;
/// How long a new error message stays in the caret bubble.
const ERROR_SHOW: Duration = Duration::from_secs(8);

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF(u32::from(r) | (u32::from(g) << 8) | (u32::from(b) << 16))
}

struct Palette {
    face: COLORREF,
    ring: COLORREF,
    glyph: COLORREF,
    badge: COLORREF,
    badge_text: COLORREF,
    border: COLORREF,
}

fn palette(visual: Visual, high_contrast: bool, warning: bool) -> Palette {
    if high_contrast {
        let face = match visual {
            Visual::Listening => rgb(255, 0, 0),
            Visual::Alert => rgb(255, 140, 0),
            Visual::Working => rgb(0, 0, 160),
            Visual::Idle => rgb(0, 0, 0),
        };
        return Palette {
            face,
            ring: if warning {
                rgb(255, 140, 0)
            } else {
                rgb(0, 255, 0)
            },
            glyph: rgb(255, 255, 255),
            badge: rgb(255, 255, 0),
            badge_text: rgb(0, 0, 0),
            border: rgb(255, 255, 0),
        };
    }
    let face = match visual {
        Visual::Idle => rgb(95, 99, 104),
        Visual::Listening => rgb(217, 48, 37),
        Visual::Working => rgb(66, 103, 178),
        Visual::Alert => rgb(245, 124, 0),
    };
    Palette {
        face,
        ring: if warning {
            rgb(255, 183, 77)
        } else {
            rgb(255, 205, 210)
        },
        glyph: rgb(255, 255, 255),
        badge: rgb(255, 255, 255),
        badge_text: rgb(191, 54, 12),
        border: rgb(32, 33, 36),
    }
}

/// A left-button press in progress.
#[derive(Clone, Copy)]
struct Press {
    /// Cursor (screen) where the press started.
    start: (i32, i32),
    /// Cursor offset from the window origin.
    offset: (i32, i32),
    /// The press moved past the drag threshold.
    dragging: bool,
}

/// Per-window state, owned by [`Overlay`] and reachable from the window
/// procedure through `GWLP_USERDATA`.
struct State {
    mailbox: UiMailbox,
    snapshot: UiSnapshot,
    local: LocalState,
    press: Option<Press>,
    /// Current window origin in screen coordinates.
    origin: (i32, i32),
    /// Window size (diameter) in pixels.
    size: i32,
    /// DPI the size was computed for.
    dpi: u32,
    /// The user chose Quit, or the core went away.
    quit: bool,
    /// Quit also ends the thread's message loop (`PostQuitMessage`).
    post_quit: bool,
    font: HFONT,
    font_badge: HFONT,
    /// The error message last seen and when it first appeared.
    error_seen: Option<(String, Instant)>,
    /// Accessible window name last set.
    name: String,
    /// Live words / messages next to the text cursor.
    bubble: Option<crate::ui::caret::CaretBubble>,
}

/// The native round button. Must be created, driven and dropped on one
/// thread that pumps messages.
pub struct Overlay {
    hwnd: HWND,
    state: Box<State>,
    hotkey_registered: bool,
}

fn class_name() -> Vec<u16> {
    wide("sones_overlay")
}

fn register_class() -> Result<(), String> {
    static CLASS: std::sync::OnceLock<Result<(), String>> = std::sync::OnceLock::new();
    CLASS
        .get_or_init(|| {
            let instance =
                unsafe { GetModuleHandleW(None) }.map_err(|e| format!("GetModuleHandleW: {e}"))?;
            let cursor = unsafe {
                // IDC_HAND: the button is clickable.
                LoadCursorW(
                    None,
                    windows::core::PCWSTR(core::ptr::without_provenance(32649)),
                )
            }
            .map_err(|e| format!("LoadCursorW: {e}"))?;
            let name = class_name();
            let class = WNDCLASSW {
                lpfnWndProc: Some(overlay_wnd_proc),
                hInstance: instance.into(),
                hCursor: cursor,
                lpszClassName: windows::core::PCWSTR(name.as_ptr()),
                ..Default::default()
            };
            if unsafe { RegisterClassW(&class) } == 0 {
                return Err("RegisterClassW(sones_overlay) failed".into());
            }
            Ok(())
        })
        .clone()
}

fn make_font(height: i32, weight: i32) -> HFONT {
    let face = wide("Segoe UI");
    unsafe {
        CreateFontW(
            height,
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            0,
            windows::core::PCWSTR(face.as_ptr()),
        )
    }
}

/// Screen DPI as the process sees it (96 for a DPI-unaware process, whose
/// windows Windows scales itself).
fn screen_dpi() -> u32 {
    unsafe {
        let hdc = GetDC(None);
        let dpi = GetDeviceCaps(Some(hdc), LOGPIXELSX);
        ReleaseDC(None, hdc);
        if dpi > 0 {
            dpi as u32
        } else {
            layout::BASE_DPI
        }
    }
}

/// Work area of the monitor nearest to the point.
fn work_area(x: i32, y: i32) -> layout::Rect {
    let monitor = unsafe { MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST) };
    let mut info = MONITORINFO {
        cbSize: core::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
        let w = info.rcWork;
        layout::Rect {
            left: w.left,
            top: w.top,
            right: w.right,
            bottom: w.bottom,
        }
    } else {
        layout::Rect {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
        }
    }
}

/// `origin` moved fully onto the monitor nearest to the button's center.
fn on_screen(origin: (i32, i32), size: i32) -> (i32, i32) {
    let work = work_area(origin.0 + size / 2, origin.1 + size / 2);
    layout::clamp_origin(origin, size, work)
}

/// Make the window region the button's circle (the system owns the
/// region after a successful call).
fn set_round_region(hwnd: HWND, size: i32) {
    unsafe {
        let region = CreateEllipticRgn(0, 0, size + 1, size + 1);
        if SetWindowRgn(hwnd, Some(region), true) == 0 {
            let _ = DeleteObject(HGDIOBJ(region.0));
            tracing::warn!("SetWindowRgn failed; the button stays square");
        }
    }
}

/// Re-scale the button for `dpi` (a move to a monitor with another
/// scale, or the first DPI query): size, badge font and window region.
/// `at`: the top-left corner Windows suggests for the new scale.
fn apply_dpi(hwnd: HWND, state: &mut State, dpi: u32, at: Option<(i32, i32)>) {
    if dpi == state.dpi && at.is_none() {
        return;
    }
    let old_size = state.size;
    state.dpi = dpi;
    state.size = layout::button_size(dpi);
    let font_badge = make_font(-layout::scale(12, dpi), 700);
    unsafe {
        let _ = DeleteObject(HGDIOBJ(state.font_badge.0));
    }
    state.font_badge = font_badge;
    // A drag in progress keeps the same relative grip on the button.
    if let Some(press) = state.press.as_mut() {
        press.offset = (
            press.offset.0 * state.size / old_size.max(1),
            press.offset.1 * state.size / old_size.max(1),
        );
    }
    state.origin = on_screen(at.unwrap_or(state.origin), state.size);
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            None,
            state.origin.0,
            state.origin.1,
            state.size,
            state.size,
            SWP_NOACTIVATE | SWP_NOZORDER,
        );
    }
    set_round_region(hwnd, state.size);
    unsafe {
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
}

/// The path of the user's configuration file, when it exists.
fn settings_path() -> Option<std::path::PathBuf> {
    let path = std::env::var_os("SONES_CONFIG")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(crate::config::default_config_path);
    path.is_file().then_some(path)
}

impl Overlay {
    /// Create the button hidden at `initial.overlay_position` (pulled on
    /// screen when needed).
    ///
    /// `post_quit`: when the user chooses Quit, also call `PostQuitMessage`
    /// so the application's message loop ends. Tests pass `false` and
    /// drive the window themselves.
    pub fn create(
        mailbox: UiMailbox,
        initial: UiSnapshot,
        post_quit: bool,
    ) -> Result<Self, String> {
        register_class()?;
        let instance =
            unsafe { GetModuleHandleW(None) }.map_err(|e| format!("GetModuleHandleW: {e}"))?;
        let dpi = screen_dpi();
        let size = layout::button_size(dpi);
        let origin = on_screen(initial.overlay_position, size);
        let name = layout::accessible_name(&initial);
        let mut state = Box::new(State {
            mailbox,
            snapshot: initial,
            local: LocalState::default(),
            press: None,
            origin,
            size,
            dpi,
            quit: false,
            post_quit,
            font: make_font(-layout::scale(17, dpi), 400),
            font_badge: make_font(-layout::scale(12, dpi), 700),
            error_seen: None,
            name: name.clone(),
            bubble: None,
        });
        // A bubble failure only loses the preview; dictation still works.
        match crate::ui::caret::CaretBubble::create(state.font) {
            Ok(mut bubble) => {
                bubble.set_dpi(dpi);
                state.bubble = Some(bubble);
            }
            Err(err) => tracing::warn!(error = %err, "caret preview bubble unavailable"),
        }
        let class = class_name();
        let title = wide(&name);
        let hwnd = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0 | WS_EX_TOPMOST.0),
                windows::core::PCWSTR(class.as_ptr()),
                windows::core::PCWSTR(title.as_ptr()),
                WS_POPUP,
                origin.0,
                origin.1,
                size,
                size,
                None,
                None,
                Some(instance.into()),
                None,
            )
        }
        .map_err(|e| format!("CreateWindowExW(overlay): {e}"))?;
        set_round_region(hwnd, size);
        // Per-Monitor v2: the monitor the button opens on may not have
        // the system DPI the first guess used.
        if let Some(window_dpi) = crate::ui::dpi::window_dpi(hwnd)
            && window_dpi != dpi
        {
            apply_dpi(hwnd, &mut state, window_dpi, None);
        }
        let ptr: *mut State = &mut *state;
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr as isize);
            let _ = SetTimer(Some(hwnd), TIMER_REFRESH, REFRESH_MS, None);
        }
        Ok(Self {
            hwnd,
            state,
            hotkey_registered: false,
        })
    }

    /// Window handle (for tests and diagnostics).
    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    /// Button diameter in pixels (window width and height).
    pub fn size(&self) -> i32 {
        self.state.size
    }

    /// Show without activating.
    pub fn show(&self) {
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }
    }

    /// Hide without activating another window.
    pub fn hide(&self) {
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                None,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_HIDEWINDOW,
            );
        }
    }

    /// Register the global start/stop hotkey on this window.
    pub fn register_hotkey(&mut self, hotkey: &Hotkey) -> Result<(), String> {
        unsafe {
            RegisterHotKey(
                Some(self.hwnd),
                HOTKEY_ID,
                HOT_KEY_MODIFIERS(hotkey.win32_modifiers()),
                u32::from(hotkey.vk),
            )
        }
        .map_err(|e| format!("RegisterHotKey: {e}"))?;
        self.hotkey_registered = true;
        Ok(())
    }

    /// Pull the newest snapshot now (also done by the window's timer).
    pub fn refresh(&mut self) {
        refresh(self.hwnd, &mut self.state);
    }

    /// The last snapshot painted.
    pub fn snapshot(&self) -> &UiSnapshot {
        &self.state.snapshot
    }

    /// The accessible window name currently set.
    pub fn accessible_name(&self) -> &str {
        &self.state.name
    }

    /// Whether the user asked to quit (or the core closed).
    pub fn quit_requested(&self) -> bool {
        self.state.quit
    }
}

impl Drop for Overlay {
    fn drop(&mut self) {
        unsafe {
            if self.hotkey_registered {
                let _ = UnregisterHotKey(Some(self.hwnd), HOTKEY_ID);
            }
            let _ = KillTimer(Some(self.hwnd), TIMER_REFRESH);
            SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
            // The bubble borrows `font`: destroy it first.
            self.state.bubble = None;
            let _ = DestroyWindow(self.hwnd);
            let _ = DeleteObject(HGDIOBJ(self.state.font.0));
            let _ = DeleteObject(HGDIOBJ(self.state.font_badge.0));
        }
    }
}

fn post(hwnd: HWND, state: &mut State, action: UiAction) {
    let quitting = action == UiAction::Close;
    if state.mailbox.post(action) == PostResult::Closed || quitting {
        request_quit(state);
    }
    unsafe {
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
}

fn request_quit(state: &mut State) {
    if !state.quit {
        state.quit = true;
        if state.post_quit {
            unsafe { PostQuitMessage(0) };
        }
    }
}

fn toggle(hwnd: HWND, state: &mut State) {
    let action = toggle_action(state.snapshot.state);
    post(hwnd, state, action);
}

fn move_window(hwnd: HWND, origin: (i32, i32)) {
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            None,
            origin.0,
            origin.1,
            0,
            0,
            SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER,
        );
    }
}

fn refresh(hwnd: HWND, state: &mut State) {
    if crate::windows::os_shutdown_requested() {
        request_quit(state);
    }
    if let Some(next) = state.mailbox.try_snapshot() {
        let moved =
            state.press.is_none() && next.overlay_position != state.snapshot.overlay_position;
        if next != state.snapshot {
            state.snapshot = next;
            unsafe {
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
        }
        if moved {
            let origin = on_screen(state.snapshot.overlay_position, state.size);
            if origin != state.origin {
                state.origin = origin;
                move_window(hwnd, origin);
            }
        }
    }
    // Errors are shown in the bubble for a while after they appear.
    match state.snapshot.error_fa.as_ref() {
        Some(error) => {
            if state
                .error_seen
                .as_ref()
                .is_none_or(|(seen, _)| seen != error)
            {
                state.error_seen = Some((error.clone(), Instant::now()));
            }
        }
        None => state.error_seen = None,
    }
    let name = layout::accessible_name(&state.snapshot);
    if name != state.name {
        let text = wide(&name);
        unsafe {
            let _ = SetWindowTextW(hwnd, windows::core::PCWSTR(text.as_ptr()));
        }
        state.name = name;
    }
    update_bubble(state);
}

/// Live words, Persian messages or recovery texts next to the caret.
fn update_bubble(state: &mut State) {
    let fresh_error = state
        .error_seen
        .as_ref()
        .is_some_and(|(_, at)| at.elapsed() < ERROR_SHOW);
    let content = layout::bubble_content(&state.snapshot, fresh_error);
    let high_contrast = state.snapshot.high_contrast;
    let Some(bubble) = state.bubble.as_mut() else {
        return;
    };
    match content {
        BubbleContent::Hidden => bubble.hide(),
        BubbleContent::Live(text) => bubble.show(&text, high_contrast, BubbleKind::Live),
        BubbleContent::Info(text) => bubble.show(&text, high_contrast, BubbleKind::Info),
        BubbleContent::Alert(text) => bubble.show(&text, high_contrast, BubbleKind::Alert),
    }
}

/// Select a solid pen (or none) and a solid brush (or none); returns the
/// objects to restore and to delete.
struct Tools {
    old_pen: HGDIOBJ,
    old_brush: HGDIOBJ,
    pen: Option<HPEN>,
    brush: Option<HBRUSH>,
}

fn select(hdc: HDC, pen: Option<(i32, COLORREF)>, brush: Option<COLORREF>) -> Tools {
    unsafe {
        let pen_obj = pen.map(|(width, color)| CreatePen(PS_SOLID, width.max(1), color));
        let brush_obj = brush.map(|color| CreateSolidBrush(color));
        let old_pen = SelectObject(
            hdc,
            pen_obj.map_or_else(|| GetStockObject(NULL_PEN), |p| HGDIOBJ(p.0)),
        );
        let old_brush = SelectObject(
            hdc,
            brush_obj.map_or_else(|| GetStockObject(NULL_BRUSH), |b| HGDIOBJ(b.0)),
        );
        Tools {
            old_pen,
            old_brush,
            pen: pen_obj,
            brush: brush_obj,
        }
    }
}

fn release(hdc: HDC, tools: Tools) {
    unsafe {
        SelectObject(hdc, tools.old_pen);
        SelectObject(hdc, tools.old_brush);
        if let Some(pen) = tools.pen {
            let _ = DeleteObject(HGDIOBJ(pen.0));
        }
        if let Some(brush) = tools.brush {
            let _ = DeleteObject(HGDIOBJ(brush.0));
        }
    }
}

fn circle(hdc: HDC, cx: i32, cy: i32, r: i32, fill: COLORREF) {
    let tools = select(hdc, None, Some(fill));
    unsafe {
        let _ = Ellipse(hdc, cx - r, cy - r, cx + r + 1, cy + r + 1);
    }
    release(hdc, tools);
}

/// A microphone glyph centered at (cx, cy) with height `h`.
fn mic_glyph(hdc: HDC, cx: i32, cy: i32, h: i32, color: COLORREF) {
    let body_w = (h * 36 / 100).max(4);
    let body_h = (h * 55 / 100).max(6);
    let top = cy - h / 2;
    let stroke = (h / 12).max(2);
    // Capsule.
    let tools = select(hdc, None, Some(color));
    unsafe {
        let _ = RoundRect(
            hdc,
            cx - body_w / 2,
            top,
            cx + body_w / 2 + 1,
            top + body_h,
            body_w,
            body_w,
        );
    }
    release(hdc, tools);
    // Holder arc (lower half of a circle around the capsule), stem, base.
    let tools = select(hdc, Some((stroke, color)), None);
    let holder_r = body_w * 85 / 100;
    let holder_cy = top + body_h - body_w / 2;
    unsafe {
        let _ = windows::Win32::Graphics::Gdi::Arc(
            hdc,
            cx - holder_r,
            holder_cy - holder_r,
            cx + holder_r,
            holder_cy + holder_r,
            cx - holder_r,
            holder_cy,
            cx + holder_r,
            holder_cy,
        );
        let stem_top = holder_cy + holder_r;
        let bottom = top + h;
        let _ = MoveToEx(hdc, cx, stem_top, None);
        let _ = LineTo(hdc, cx, bottom);
        let _ = MoveToEx(hdc, cx - body_w / 2, bottom, None);
        let _ = LineTo(hdc, cx + body_w / 2 + 1, bottom);
    }
    release(hdc, tools);
}

/// Three dots: "working".
fn dots_glyph(hdc: HDC, cx: i32, cy: i32, size: i32, color: COLORREF) {
    let r = (size / 18).max(2);
    let gap = r * 3;
    for dx in [-gap, 0, gap] {
        circle(hdc, cx + dx, cy, r, color);
    }
}

fn draw_centered(hdc: HDC, text: &str, rect: layout::Rect, color: COLORREF, font: HFONT) {
    if text.is_empty() {
        return;
    }
    let mut buf: Vec<u16> = text.encode_utf16().collect();
    let mut r = windows::Win32::Foundation::RECT {
        left: rect.left,
        top: rect.top,
        right: rect.right,
        bottom: rect.bottom,
    };
    unsafe {
        let old = SelectObject(hdc, HGDIOBJ(font.0));
        SetBkMode(hdc, TRANSPARENT);
        SetTextColor(hdc, color);
        DrawTextW(
            hdc,
            &mut buf,
            &mut r,
            windows::Win32::Graphics::Gdi::DRAW_TEXT_FORMAT(
                DT_CENTER.0 | DT_SINGLELINE.0 | DT_VCENTER.0,
            ),
        );
        SelectObject(hdc, old);
    }
}

fn paint(hwnd: HWND, state: &State) {
    let snap = &state.snapshot;
    let visual = layout::visual(snap);
    let colors = palette(visual, snap.high_contrast, snap.input_warning.is_some());
    let size = state.size;
    let c = size / 2;
    let mut ps = PAINTSTRUCT::default();
    let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
    // Border + face. While listening the face shrinks by the level ring.
    circle(hdc, c, c, c, colors.border);
    let inset = (size / 16).max(2);
    let max_ring = (size / 8).max(2);
    if visual == Visual::Listening {
        let ring = snap
            .input_level_db
            .map_or(0, |db| layout::level_ring_width(db, size));
        circle(hdc, c, c, c - 1, colors.face);
        let inner = c - inset - max_ring;
        if ring > 0 {
            circle(hdc, c, c, inner + ring, colors.ring);
        }
        circle(hdc, c, c, inner, colors.face);
    } else {
        circle(hdc, c, c, c - 1, colors.face);
    }
    match visual {
        Visual::Working => dots_glyph(hdc, c, c, size, colors.glyph),
        Visual::Alert if snap.error_fa.is_some() || !snap.microphone_available => {
            draw_centered(
                hdc,
                "!",
                layout::Rect {
                    left: 0,
                    top: 0,
                    right: size,
                    bottom: size,
                },
                colors.glyph,
                state.font,
            );
        }
        _ => mic_glyph(hdc, c, c, size * 46 / 100, colors.glyph),
    }
    if let Some(text) = layout::badge_text(layout::badge_count(snap)) {
        let (bx, by, br) = layout::badge_circle(size);
        circle(hdc, bx, by, br, colors.badge);
        draw_centered(
            hdc,
            &text,
            layout::Rect {
                left: bx - br,
                top: by - br,
                right: bx + br + 1,
                bottom: by + br + 1,
            },
            colors.badge_text,
            state.font_badge,
        );
    }
    unsafe {
        let _ = EndPaint(hwnd, &ps);
    }
}

fn client_point(lparam: LPARAM) -> (i32, i32) {
    let raw = lparam.0 as u32;
    (
        i32::from((raw & 0xFFFF) as u16 as i16),
        i32::from((raw >> 16) as u16 as i16),
    )
}

fn cursor() -> Option<(i32, i32)> {
    let mut p = POINT::default();
    unsafe { GetCursorPos(&mut p) }.ok().map(|_| (p.x, p.y))
}

fn append_nodes(menu: HMENU, nodes: &[MenuNode]) {
    for node in nodes {
        match node {
            MenuNode::Separator => unsafe {
                let _ = AppendMenuW(menu, MF_SEPARATOR, 0, windows::core::PCWSTR::null());
            },
            MenuNode::Item {
                id,
                label,
                checked,
                enabled,
                ..
            } => {
                let mut flags = MF_STRING;
                if *checked {
                    flags |= MF_CHECKED;
                }
                if !*enabled {
                    flags |= MF_GRAYED;
                }
                // `&` would mark a mnemonic: escape it in device names.
                let text = wide(&label.replace('&', "&&"));
                unsafe {
                    let _ = AppendMenuW(
                        menu,
                        flags,
                        *id as usize,
                        windows::core::PCWSTR(text.as_ptr()),
                    );
                }
            }
            MenuNode::Submenu {
                label,
                items,
                enabled,
            } => {
                let Ok(sub) = (unsafe { CreatePopupMenu() }) else {
                    continue;
                };
                append_nodes(sub, items);
                let mut flags: MENU_ITEM_FLAGS = MF_POPUP | MF_STRING;
                if !*enabled {
                    flags |= MF_GRAYED;
                }
                let text = wide(label);
                unsafe {
                    // The parent menu owns (and destroys) the submenu.
                    let _ = AppendMenuW(
                        menu,
                        flags,
                        sub.0 as usize,
                        windows::core::PCWSTR(text.as_ptr()),
                    );
                }
            }
        }
    }
}

/// Show the Persian menu at the screen point and run the chosen command.
///
/// `TrackPopupMenu` only dismisses reliably when its owner is the
/// foreground window, so the button is made foreground for the menu and
/// the window that was in front before (the user's field) gets the
/// foreground back right after, unless a command opened something else.
fn show_menu(hwnd: HWND, state: &mut State, at: (i32, i32)) {
    let settings = settings_path();
    let nodes = layout::menu(&state.snapshot, state.local, settings.is_some());
    let Ok(menu) = (unsafe { CreatePopupMenu() }) else {
        return;
    };
    append_nodes(menu, &nodes);
    let previous = unsafe { GetForegroundWindow() };
    let chosen = unsafe {
        let _ = SetForegroundWindow(hwnd);
        let id = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY | TPM_LAYOUTRTL,
            at.0,
            at.1,
            None,
            hwnd,
            None,
        );
        let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);
        id.0 as u32
    };
    let command = layout::command_for(&nodes, chosen);
    let opens_window = matches!(command, Some(MenuCommand::OpenSettings));
    if !opens_window
        && !previous.0.is_null()
        && previous != hwnd
        && unsafe { IsWindow(Some(previous)) }.as_bool()
    {
        unsafe {
            let _ = SetForegroundWindow(previous);
        }
    }
    let Some(command) = command else {
        return;
    };
    if command == MenuCommand::OpenSettings {
        if let Some(path) = settings {
            if let Err(err) = std::process::Command::new("notepad.exe").arg(&path).spawn() {
                tracing::warn!(error = %err, "could not open the settings file");
            }
        }
        return;
    }
    let (action, local) = command.press(state.snapshot.state);
    state.local = local;
    if let Some(action) = action {
        post(hwnd, state, action);
    }
}

unsafe extern "system" fn overlay_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_MOUSEACTIVATE {
        return LRESULT(MA_NOACTIVATE);
    }
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut State;
    if ptr.is_null() || msg == WM_DESTROY {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    // SAFETY: the pointer is the `Box<State>` owned by `Overlay`, cleared
    // before the box is dropped, and only used on the window's thread.
    let state = unsafe { &mut *ptr };
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_DPICHANGED => {
            // Moved to a monitor with another scale (Per-Monitor v2).
            let dpi = u32::from((wparam.0 & 0xFFFF) as u16);
            // SAFETY: for WM_DPICHANGED, lParam points to the suggested
            // window rectangle for the new DPI.
            let at = unsafe { (lparam.0 as *const RECT).as_ref() }.map(|r| (r.left, r.top));
            if dpi > 0 {
                apply_dpi(hwnd, state, dpi, at);
            }
            LRESULT(0)
        }
        WM_PAINT => {
            paint(hwnd, state);
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == TIMER_REFRESH {
                refresh(hwnd, state);
            }
            LRESULT(0)
        }
        WM_HOTKEY => {
            if wparam.0 as i32 == HOTKEY_ID {
                toggle(hwnd, state);
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = wparam.0 as u16;
            if vk == VK_SPACE.0 || vk == VK_RETURN.0 {
                toggle(hwnd, state);
                LRESULT(0)
            } else {
                unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
            }
        }
        WM_LBUTTONDOWN => {
            let (x, y) = client_point(lparam);
            if layout::hit_circle(x, y, state.size)
                && let Some((cx, cy)) = cursor()
            {
                state.press = Some(Press {
                    start: (cx, cy),
                    offset: (cx - state.origin.0, cy - state.origin.1),
                    dragging: false,
                });
                unsafe { SetCapture(hwnd) };
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            if let (Some(mut press), Some((cx, cy))) = (state.press, cursor()) {
                if !press.dragging && layout::is_drag(press.start, (cx, cy), state.dpi) {
                    press.dragging = true;
                }
                if press.dragging {
                    let origin = on_screen((cx - press.offset.0, cy - press.offset.1), state.size);
                    if origin != state.origin {
                        state.origin = origin;
                        move_window(hwnd, origin);
                    }
                }
                state.press = Some(press);
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let Some(press) = state.press.take() else {
                return LRESULT(0);
            };
            unsafe {
                let _ = ReleaseCapture();
            }
            if press.dragging {
                let (x, y) = state.origin;
                post(hwnd, state, UiAction::SetOverlayPosition { x, y });
            } else {
                let (x, y) = client_point(lparam);
                if layout::hit_circle(x, y, state.size) {
                    toggle(hwnd, state);
                }
            }
            LRESULT(0)
        }
        WM_CAPTURECHANGED => {
            // Capture lost mid-press (e.g. a system dialog): a drag keeps
            // the place it reached; a click is cancelled.
            if let Some(press) = state.press.take()
                && press.dragging
            {
                let (x, y) = state.origin;
                post(hwnd, state, UiAction::SetOverlayPosition { x, y });
            }
            LRESULT(0)
        }
        WM_CONTEXTMENU => {
            // From a right click (screen point) or the keyboard (-1, -1).
            let (x, y) = client_point(lparam);
            let at = if x == -1 && y == -1 {
                (
                    state.origin.0 + state.size / 2,
                    state.origin.1 + state.size / 2,
                )
            } else {
                (x, y)
            };
            show_menu(hwnd, state, at);
            LRESULT(0)
        }
        // The menu key and Shift+F10 reach WM_CONTEXTMENU through
        // DefWindowProc, as does a right click.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
