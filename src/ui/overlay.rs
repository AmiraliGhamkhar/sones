//! Native Win32 floating overlay.
//!
//! A small top-most tool window that never takes focus away from the
//! application the user is dictating into:
//!
//! * created with `WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST`,
//!   created hidden, and only ever shown through
//!   `SetWindowPos(SWP_NOACTIVATE)`;
//! * answers `WM_MOUSEACTIVATE` with `MA_NOACTIVATE`, so clicking it does
//!   not activate it;
//! * has no child controls (buttons are painted and hit-tested here), so no
//!   child window can call `SetFocus` on a click;
//! * moves by mouse capture plus `SetWindowPos(SWP_NOACTIVATE)` instead of
//!   the non-client caption drag, which would activate the window.
//!
//! The renderer only reads [`UiSnapshot`] and posts [`UiAction`] through
//! the [`UiMailbox`]; it never touches audio, ASR or injection. The global
//! hotkey is registered on this window so `WM_HOTKEY` toggles dictation
//! with the same rule as the start/stop button.

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, CreateFontW, CreateSolidBrush,
    DEFAULT_CHARSET, DT_END_ELLIPSIS, DT_RIGHT, DT_RTLREADING, DT_SINGLELINE, DT_VCENTER,
    DT_WORDBREAK, DeleteObject, DrawTextW, EndPaint, FillRect, FrameRect, HBRUSH, HDC, HFONT,
    HGDIOBJ, InvalidateRect, OUT_DEFAULT_PRECIS, PAINTSTRUCT, SelectObject, SetBkMode,
    SetTextColor, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, RegisterHotKey, ReleaseCapture, SetCapture, UnregisterHotKey,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GWLP_USERDATA, GetCursorPos, GetWindowLongPtrW,
    HWND_TOPMOST, KillTimer, LoadCursorW, PostQuitMessage, RegisterClassW, SWP_HIDEWINDOW,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SetTimer, SetWindowLongPtrW,
    SetWindowPos, WINDOW_EX_STYLE, WM_DESTROY, WM_ERASEBKGND, WM_HOTKEY, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_PAINT, WM_TIMER, WNDCLASSW, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use crate::ui::floating::{
    PostResult, TextDirection, UiAction, UiMailbox, UiSnapshot, state_label_fa, text_direction,
    toggle_action,
};
use crate::ui::hotkey::Hotkey;
use crate::ui::layout::{self, Hit, LocalState};

/// `WM_MOUSEACTIVATE` result: do not activate, do not discard the click.
const MA_NOACTIVATE: isize = 3;
/// Refresh timer id and period (~20 frames per second).
const TIMER_REFRESH: usize = 1;
const REFRESH_MS: u32 = 50;
/// Hotkey id registered on the overlay window.
const HOTKEY_ID: i32 = 1;
/// Characters of text kept visible in the small overlay.
const VISIBLE_CHARS: usize = 400;

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF(u32::from(r) | (u32::from(g) << 8) | (u32::from(b) << 16))
}

struct Palette {
    background: COLORREF,
    header: COLORREF,
    text: COLORREF,
    provisional: COLORREF,
    error: COLORREF,
    button: COLORREF,
    border: COLORREF,
    meter: COLORREF,
}

fn palette(high_contrast: bool) -> Palette {
    if high_contrast {
        Palette {
            background: rgb(0, 0, 0),
            header: rgb(0, 0, 0),
            text: rgb(255, 255, 0),
            provisional: rgb(0, 255, 255),
            error: rgb(255, 255, 255),
            button: rgb(0, 0, 0),
            border: rgb(255, 255, 0),
            meter: rgb(0, 255, 0),
        }
    } else {
        Palette {
            background: rgb(32, 33, 36),
            header: rgb(48, 49, 54),
            text: rgb(240, 240, 240),
            provisional: rgb(150, 150, 150),
            error: rgb(255, 138, 128),
            button: rgb(66, 68, 75),
            border: rgb(95, 99, 104),
            meter: rgb(129, 201, 149),
        }
    }
}

/// Per-window state, owned by [`Overlay`] and reachable from the window
/// procedure through `GWLP_USERDATA`.
struct State {
    mailbox: UiMailbox,
    snapshot: UiSnapshot,
    local: LocalState,
    /// Cursor offset from the window origin while dragging.
    drag: Option<(i32, i32)>,
    /// Current window origin in screen coordinates.
    origin: (i32, i32),
    /// The user pressed Quit, or the core went away.
    quit: bool,
    /// Quit also ends the thread's message loop (`PostQuitMessage`).
    post_quit: bool,
    font: HFONT,
    font_small: HFONT,
    /// Live words next to the text cursor (`ui.caret_preview`).
    bubble: Option<crate::ui::caret::CaretBubble>,
}

/// The native overlay window. Must be created, driven and dropped on one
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
                LoadCursorW(
                    None,
                    windows::core::PCWSTR(core::ptr::without_provenance(32512)),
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

fn make_font(height: i32) -> HFONT {
    let face = wide("Segoe UI");
    unsafe {
        CreateFontW(
            height,
            0,
            0,
            0,
            400,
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

impl Overlay {
    /// Create the overlay hidden at `initial.overlay_position`.
    ///
    /// `post_quit`: when the user presses Quit, also call
    /// `PostQuitMessage` so the application's message loop ends. Tests
    /// pass `false` and drive the window themselves.
    pub fn create(
        mailbox: UiMailbox,
        initial: UiSnapshot,
        post_quit: bool,
    ) -> Result<Self, String> {
        register_class()?;
        let instance =
            unsafe { GetModuleHandleW(None) }.map_err(|e| format!("GetModuleHandleW: {e}"))?;
        let origin = initial.overlay_position;
        let mut state = Box::new(State {
            mailbox,
            snapshot: initial,
            local: LocalState::default(),
            drag: None,
            origin,
            quit: false,
            post_quit,
            font: make_font(-17),
            font_small: make_font(-14),
            bubble: None,
        });
        // A bubble failure only loses the preview; dictation still works.
        match crate::ui::caret::CaretBubble::create(state.font) {
            Ok(bubble) => state.bubble = Some(bubble),
            Err(err) => tracing::warn!(error = %err, "caret preview bubble unavailable"),
        }
        let name = class_name();
        let title = wide("sones");
        let hwnd = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0 | WS_EX_TOPMOST.0),
                windows::core::PCWSTR(name.as_ptr()),
                windows::core::PCWSTR(title.as_ptr()),
                WS_POPUP,
                origin.0,
                origin.1,
                layout::WIDTH,
                layout::HEIGHT,
                None,
                None,
                Some(instance.into()),
                None,
            )
        }
        .map_err(|e| format!("CreateWindowExW(overlay): {e}"))?;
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
            let _ = DeleteObject(HGDIOBJ(self.state.font_small.0));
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

fn refresh(hwnd: HWND, state: &mut State) {
    if crate::windows::os_shutdown_requested() {
        request_quit(state);
    }
    let Some(next) = state.mailbox.try_snapshot() else {
        update_bubble(state);
        return;
    };
    if !next.inspect_recovery {
        state.local = LocalState::default();
    }
    let moved = state.drag.is_none() && next.overlay_position != state.origin;
    if next != state.snapshot {
        state.snapshot = next;
        unsafe {
            let _ = InvalidateRect(Some(hwnd), None, false);
        }
    }
    if moved {
        state.origin = state.snapshot.overlay_position;
        unsafe {
            let _ = SetWindowPos(
                hwnd,
                None,
                state.origin.0,
                state.origin.1,
                0,
                0,
                SWP_NOSIZE | SWP_NOACTIVATE | windows::Win32::UI::WindowsAndMessaging::SWP_NOZORDER,
            );
        }
    }
    update_bubble(state);
}

/// Keep the caret bubble next to the caret (it moves while the user types
/// or clicks) and showing the newest live words while listening.
fn update_bubble(state: &mut State) {
    let snap = &state.snapshot;
    let listening = matches!(
        snap.state,
        crate::dictation::DictationState::Listening | crate::dictation::DictationState::Finalizing
    );
    let text = if snap.caret_preview && listening {
        snap.provisional_text.clone()
    } else {
        String::new()
    };
    let high_contrast = snap.high_contrast;
    if let Some(bubble) = state.bubble.as_mut() {
        bubble.update(&text, high_contrast);
    }
}

fn to_rect(r: layout::Rect) -> RECT {
    RECT {
        left: r.left,
        top: r.top,
        right: r.right,
        bottom: r.bottom,
    }
}

fn draw_text(hdc: HDC, text: &str, rect: layout::Rect, color: COLORREF, extra: u32) {
    if text.is_empty() {
        return;
    }
    let mut buf: Vec<u16> = text.encode_utf16().collect();
    let mut r = to_rect(rect);
    let mut format = extra;
    if text_direction(text) == TextDirection::RightToLeft {
        format |= DT_RTLREADING.0 | DT_RIGHT.0;
    }
    unsafe {
        SetTextColor(hdc, color);
        DrawTextW(
            hdc,
            &mut buf,
            &mut r,
            windows::Win32::Graphics::Gdi::DRAW_TEXT_FORMAT(format),
        );
    }
}

fn fill(hdc: HDC, rect: layout::Rect, color: COLORREF) {
    unsafe {
        let brush: HBRUSH = CreateSolidBrush(color);
        FillRect(hdc, &to_rect(rect), brush);
        let _ = DeleteObject(HGDIOBJ(brush.0));
    }
}

fn frame(hdc: HDC, rect: layout::Rect, color: COLORREF) {
    unsafe {
        let brush: HBRUSH = CreateSolidBrush(color);
        FrameRect(hdc, &to_rect(rect), brush);
        let _ = DeleteObject(HGDIOBJ(brush.0));
    }
}

fn paint(hwnd: HWND, state: &State) {
    let snap = &state.snapshot;
    let colors = palette(snap.high_contrast);
    let mut ps = PAINTSTRUCT::default();
    let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
    let whole = layout::Rect {
        left: 0,
        top: 0,
        right: layout::WIDTH,
        bottom: layout::HEIGHT,
    };
    fill(hdc, whole, colors.background);
    fill(hdc, layout::header_rect(), colors.header);
    frame(hdc, whole, colors.border);
    unsafe {
        SetBkMode(hdc, TRANSPARENT);
        SelectObject(hdc, HGDIOBJ(state.font_small.0));
    }

    let mut status = state_label_fa(snap.state).to_string();
    if !snap.microphone_available {
        status.push_str(" · میکروفون در دسترس نیست");
    }
    if let Some(warning) = snap.input_warning {
        status.push_str(" · ");
        status.push_str(crate::ui::floating::level_warning_fa(warning));
    }
    let status_color = if snap.input_warning.is_some() {
        colors.error
    } else {
        colors.text
    };
    draw_text(
        hdc,
        &status,
        layout::status_text_rect(),
        status_color,
        DT_SINGLELINE.0 | DT_VCENTER.0 | DT_END_ELLIPSIS.0,
    );
    if let Some(level_db) = snap.input_level_db {
        // Microphone level meter (light: one frame + one filled bar).
        let meter = layout::level_meter_rect();
        frame(hdc, meter, colors.border);
        let filled = layout::level_meter_fill(level_db);
        if filled > 0 {
            let bar_color = match snap.input_warning {
                Some(_) => colors.error,
                None => colors.meter,
            };
            fill(
                hdc,
                layout::Rect {
                    right: meter.left + filled,
                    ..meter
                },
                bar_color,
            );
        }
    }

    unsafe {
        SelectObject(hdc, HGDIOBJ(state.font.0));
    }
    if snap.inspect_recovery {
        let text = if snap.recovery_text.is_empty() {
            "متنی برای بازیابی نیست."
        } else {
            layout::tail_chars(&snap.recovery_text, VISIBLE_CHARS)
        };
        let area = layout::Rect {
            bottom: layout::provisional_text_rect().bottom,
            ..layout::final_text_rect()
        };
        draw_text(hdc, text, area, colors.text, DT_WORDBREAK.0);
    } else if let Some(error) = snap.error_fa.as_deref() {
        draw_text(
            hdc,
            error,
            layout::final_text_rect(),
            colors.error,
            DT_WORDBREAK.0,
        );
    } else {
        draw_text(
            hdc,
            layout::tail_chars(&snap.finalized_text, VISIBLE_CHARS),
            layout::final_text_rect(),
            colors.text,
            DT_WORDBREAK.0,
        );
        unsafe {
            SelectObject(hdc, HGDIOBJ(state.font_small.0));
        }
        if snap.pending_segments > 0 {
            // follow_focus: sentences are waiting for a valid text field.
            draw_text(
                hdc,
                &crate::ui::floating::pending_message_fa(snap.pending_segments),
                layout::provisional_text_rect(),
                colors.error,
                DT_SINGLELINE.0 | DT_END_ELLIPSIS.0,
            );
        } else {
            draw_text(
                hdc,
                layout::tail_chars(&snap.provisional_text, 120),
                layout::provisional_text_rect(),
                colors.provisional,
                DT_SINGLELINE.0 | DT_END_ELLIPSIS.0,
            );
        }
    }

    unsafe {
        SelectObject(hdc, HGDIOBJ(state.font_small.0));
    }
    for (i, button) in layout::buttons(snap, state.local).into_iter().enumerate() {
        let rect = layout::button_rect(i);
        fill(hdc, rect, colors.button);
        frame(hdc, rect, colors.border);
        let mut buf: Vec<u16> = button.label_fa(snap.state).encode_utf16().collect();
        let mut r = to_rect(rect);
        unsafe {
            SetTextColor(hdc, colors.text);
            DrawTextW(
                hdc,
                &mut buf,
                &mut r,
                windows::Win32::Graphics::Gdi::DRAW_TEXT_FORMAT(
                    windows::Win32::Graphics::Gdi::DT_CENTER.0
                        | DT_SINGLELINE.0
                        | DT_VCENTER.0
                        | DT_RTLREADING.0,
                ),
            );
        }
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
                let action = toggle_action(state.snapshot.state);
                post(hwnd, state, action);
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let (x, y) = client_point(lparam);
            if layout::hit_test(x, y) == Hit::Drag {
                if let Some((cx, cy)) = cursor() {
                    state.drag = Some((cx - state.origin.0, cy - state.origin.1));
                    unsafe { SetCapture(hwnd) };
                }
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            if let (Some((dx, dy)), Some((cx, cy))) = (state.drag, cursor()) {
                state.origin = (cx - dx, cy - dy);
                unsafe {
                    let _ = SetWindowPos(
                        hwnd,
                        None,
                        state.origin.0,
                        state.origin.1,
                        0,
                        0,
                        SWP_NOSIZE
                            | SWP_NOACTIVATE
                            | windows::Win32::UI::WindowsAndMessaging::SWP_NOZORDER,
                    );
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            if state.drag.take().is_some() {
                unsafe {
                    let _ = ReleaseCapture();
                }
                let (x, y) = state.origin;
                post(hwnd, state, UiAction::SetOverlayPosition { x, y });
                return LRESULT(0);
            }
            let (x, y) = client_point(lparam);
            if let Hit::Button(i) = layout::hit_test(x, y) {
                let button = layout::buttons(&state.snapshot, state.local)[i];
                let (action, local) = button.press(state.snapshot.state);
                state.local = local;
                if let Some(action) = action {
                    post(hwnd, state, action);
                } else {
                    unsafe {
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                }
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
