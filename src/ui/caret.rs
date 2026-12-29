//! Live-words bubble next to the text cursor (Win32).
//!
//! A tiny top-most popup that shows the recognizer's current (not yet
//! final) words right next to the caret of the field the user dictates
//! into, so the eyes never leave the text. Since rc.4 (the overlay is a
//! single round button) it also shows Persian error messages and, on
//! request, the recovery texts. It is display only: it never takes focus
//! and never receives the mouse:
//!
//! * `WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST` plus
//!   `WS_EX_TRANSPARENT | WS_EX_LAYERED` (clicks fall through to the field);
//! * only ever shown through `SetWindowPos(SWP_NOACTIVATE)`;
//! * its class (`sones_caret_bubble`) is one of Sones' own window classes,
//!   so text is never typed into it.
//!
//! The caret position comes from `GetGUIThreadInfo` of the foreground
//! thread (`rcCaret` in `hwndCaret` client coordinates). Applications that
//! do not expose a Win32 caret get the bubble next to the mouse pointer.
//! Placement decisions are in [`crate::ui::layout::bubble_origin`].

use std::cell::RefCell;
use std::ptr::NonNull;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, ClientToScreen, CreateSolidBrush, DT_CALCRECT, DT_LEFT, DT_RIGHT, DT_RTLREADING,
    DT_WORDBREAK, DeleteObject, DrawTextW, EndPaint, FillRect, FrameRect, GetDC, GetMonitorInfoW,
    HBRUSH, HFONT, HGDIOBJ, InvalidateRect, MONITOR_DEFAULTTONEAREST, MONITORINFO,
    MonitorFromPoint, PAINTSTRUCT, ReleaseDC, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GUITHREADINFO, GWLP_USERDATA, GetCursorPos,
    GetForegroundWindow, GetGUIThreadInfo, GetWindowLongPtrW, GetWindowThreadProcessId,
    HWND_TOPMOST, LWA_ALPHA, RegisterClassW, SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SWP_SHOWWINDOW, SetLayeredWindowAttributes, SetWindowLongPtrW, SetWindowPos,
    WINDOW_EX_STYLE, WM_DESTROY, WM_ERASEBKGND, WM_MOUSEACTIVATE, WM_NCHITTEST, WM_PAINT,
    WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
    WS_POPUP,
};

use crate::ui::floating::{TextDirection, text_direction};
use crate::ui::layout::{self, BUBBLE_MAX_WIDTH};

const MA_NOACTIVATE: isize = 3;
/// `HTTRANSPARENT`: the bubble is not a hit-test target.
const HT_TRANSPARENT: isize = -1;
/// Inner padding (pixels at 96 DPI).
const PAD: i32 = 8;
/// Characters of the live hypothesis or a message shown (newest words).
const MAX_CHARS: usize = 220;
/// Characters of recovery text shown on request (newest entries).
const MAX_INFO_CHARS: usize = 600;

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF(u32::from(r) | (u32::from(g) << 8) | (u32::from(b) << 16))
}

/// How the bubble's text is styled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BubbleKind {
    /// Live (not yet final) words.
    Live,
    /// Information the user asked for (recovery texts).
    Info,
    /// A Persian error or warning (orange).
    Alert,
}

struct BubbleState {
    text: String,
    high_contrast: bool,
    kind: BubbleKind,
    font: HFONT,
    /// DPI the bubble metrics are scaled for (the font's DPI).
    dpi: u32,
}

/// The caret bubble window. Created, driven and dropped on the overlay's
/// thread.
pub struct CaretBubble {
    hwnd: HWND,
    /// From `Box::leak`; reachable from the window procedure through
    /// `GWLP_USERDATA` and freed in `Drop` after the window is gone. The
    /// `RefCell` keeps the paint path's shared borrow and this side's
    /// writes from aliasing.
    state: NonNull<RefCell<BubbleState>>,
    visible: bool,
    last: Option<(i32, i32, i32, i32)>,
}

fn register_class() -> Result<(), String> {
    static CLASS: std::sync::OnceLock<Result<(), String>> = std::sync::OnceLock::new();
    CLASS
        .get_or_init(|| {
            let instance =
                // SAFETY: a null module name asks for this executable's own handle; nothing is borrowed.
                unsafe { GetModuleHandleW(None) }.map_err(|e| format!("GetModuleHandleW: {e}"))?;
            let name = wide("sones_caret_bubble");
            let class = WNDCLASSW {
                lpfnWndProc: Some(bubble_wnd_proc),
                hInstance: instance.into(),
                lpszClassName: windows::core::PCWSTR(name.as_ptr()),
                ..Default::default()
            };
            // SAFETY: the WNDCLASSW points at a NUL-terminated class name and a window procedure that live for the whole program.
            if unsafe { RegisterClassW(&class) } == 0 {
                return Err("RegisterClassW(sones_caret_bubble) failed".into());
            }
            Ok(())
        })
        .clone()
}

/// The caret of the foreground thread in screen coordinates
/// `(left, top, height)`, or the mouse pointer when there is none.
pub fn caret_anchor() -> Option<(i32, i32, i32)> {
    // SAFETY: no arguments and no preconditions.
    let foreground = unsafe { GetForegroundWindow() };
    if !foreground.0.is_null() {
        // SAFETY: accepts any window handle; no out-pointer is passed.
        let thread = unsafe { GetWindowThreadProcessId(foreground, None) };
        let mut info = GUITHREADINFO {
            cbSize: core::mem::size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: `info` is a live local with `cbSize` set as the API requires.
        if unsafe { GetGUIThreadInfo(thread, &mut info) }.is_ok() && !info.hwndCaret.0.is_null() {
            let r = info.rcCaret;
            let mut p = POINT {
                x: r.left,
                y: r.top,
            };
            let height = (r.bottom - r.top).max(1);
            // SAFETY: `p` is a live local POINT; any window handle is accepted.
            if unsafe { ClientToScreen(info.hwndCaret, &mut p) }.as_bool() && (r.bottom > r.top) {
                return Some((p.x, p.y, height));
            }
        }
    }
    let mut p = POINT::default();
    // SAFETY: `p` is a live local POINT the call fills.
    unsafe { GetCursorPos(&mut p) }
        .ok()
        .map(|_| (p.x + 4, p.y + 4, 18))
}

fn work_area(x: i32, y: i32) -> layout::Rect {
    // SAFETY: plain value arguments; MONITOR_DEFAULTTONEAREST always returns a monitor.
    let monitor = unsafe { MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST) };
    let mut info = MONITORINFO {
        cbSize: core::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: `info` is a live local with `cbSize` set as the API requires.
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
            bottom: 1080,
        }
    }
}

fn format_for(text: &str) -> u32 {
    if text_direction(text) == TextDirection::RightToLeft {
        DT_WORDBREAK.0 | DT_RTLREADING.0 | DT_RIGHT.0
    } else {
        DT_WORDBREAK.0 | DT_LEFT.0
    }
}

impl CaretBubble {
    /// Create the bubble hidden. `font` stays owned by the caller (the
    /// overlay) and must outlive the bubble.
    pub fn create(font: HFONT) -> Result<Self, String> {
        register_class()?;
        let instance =
            // SAFETY: a null module name asks for this executable's own handle; nothing is borrowed.
            unsafe { GetModuleHandleW(None) }.map_err(|e| format!("GetModuleHandleW: {e}"))?;
        let state = Box::new(BubbleState {
            text: String::new(),
            high_contrast: false,
            kind: BubbleKind::Live,
            font,
            dpi: layout::BASE_DPI,
        });
        let name = wide("sones_caret_bubble");
        let title = wide("sones live");
        // SAFETY: class and title are NUL-terminated UTF-16 buffers that outlive the call; the class was registered by this module; no create parameter is passed.
        let hwnd = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(
                    WS_EX_TOOLWINDOW.0
                        | WS_EX_NOACTIVATE.0
                        | WS_EX_TOPMOST.0
                        | WS_EX_TRANSPARENT.0
                        | WS_EX_LAYERED.0,
                ),
                windows::core::PCWSTR(name.as_ptr()),
                windows::core::PCWSTR(title.as_ptr()),
                WS_POPUP,
                0,
                0,
                10,
                10,
                None,
                None,
                Some(instance.into()),
                None,
            )
        }
        .map_err(|e| format!("CreateWindowExW(caret bubble): {e}"))?;
        let state = NonNull::from(Box::leak(Box::new(RefCell::new(*state))));
        // SAFETY: `hwnd` is the window just created on this thread; the
        // pointer stays valid until `Drop` clears GWLP_USERDATA, destroys
        // the window and only then frees the box.
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, state.as_ptr() as isize);
            let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 235, LWA_ALPHA);
        }
        Ok(Self {
            hwnd,
            state,
            visible: false,
            last: None,
        })
    }

    /// The bubble state. Borrows are short and never held across a Win32
    /// call that can re-enter the window procedure.
    fn cell(&self) -> &RefCell<BubbleState> {
        // SAFETY: `state` comes from `Box::leak` in `create` and is freed
        // only in `Drop`, so it is valid for as long as `self`.
        unsafe { self.state.as_ref() }
    }

    /// Scale padding and size limits for `dpi`: the DPI `font` was made
    /// for, so text and box grow together on high-DPI displays.
    pub fn set_dpi(&mut self, dpi: u32) {
        self.cell().borrow_mut().dpi = dpi;
        self.last = None;
    }

    /// Window handle (tests, diagnostics).
    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    /// Show live words next to the caret, or hide the bubble when empty.
    pub fn update(&mut self, text: &str, high_contrast: bool) {
        self.show(text, high_contrast, BubbleKind::Live);
    }

    /// Show `text` styled as `kind` next to the caret (display only), or
    /// hide the bubble when it is empty.
    pub fn show(&mut self, text: &str, high_contrast: bool, kind: BubbleKind) {
        let limit = if kind == BubbleKind::Info {
            MAX_INFO_CHARS
        } else {
            MAX_CHARS
        };
        let text = layout::tail_chars(text.trim(), limit);
        if text.is_empty() {
            self.hide();
            return;
        }
        let Some(anchor) = caret_anchor() else {
            self.hide();
            return;
        };
        let changed = {
            let mut state = self.cell().borrow_mut();
            let changed =
                state.text != text || state.high_contrast != high_contrast || state.kind != kind;
            if changed {
                state.text = text.to_string();
                state.high_contrast = high_contrast;
                state.kind = kind;
            }
            changed
        };
        let (w, h) = self.measure(text);
        let rtl = text_direction(text) == TextDirection::RightToLeft;
        let (x, y) = layout::bubble_origin(anchor, (w, h), work_area(anchor.0, anchor.1), rtl);
        let geometry = (x, y, w, h);
        if self.last != Some(geometry) || !self.visible {
            // SAFETY: plain call on a window this module created, on its thread; nothing is borrowed (messages it sends re-enter the window procedure, which only borrows the state through its RefCell).
            unsafe {
                let _ = SetWindowPos(
                    self.hwnd,
                    Some(HWND_TOPMOST),
                    x,
                    y,
                    w,
                    h,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
            }
            self.last = Some(geometry);
            self.visible = true;
        }
        if changed {
            // SAFETY: plain call on our own window; no rectangle pointer.
            unsafe {
                let _ = InvalidateRect(Some(self.hwnd), None, false);
            }
        }
    }

    /// Hide without activating anything.
    pub fn hide(&mut self) {
        if !self.visible {
            return;
        }
        // SAFETY: plain call on a window this module created, on its thread; nothing is borrowed (messages it sends re-enter the window procedure, which only borrows the state through its RefCell).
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
        self.visible = false;
    }

    fn measure(&self, text: &str) -> (i32, i32) {
        let (dpi, font) = {
            let state = self.cell().borrow();
            (state.dpi, state.font)
        };
        let pad = layout::scale(PAD, dpi);
        let max_w = layout::scale(BUBBLE_MAX_WIDTH, dpi);
        let (min_w, min_h) = (layout::scale(40, dpi), layout::scale(24, dpi));
        let max_h = layout::scale(320, dpi);
        if text.is_empty() {
            return (min_w, min_h);
        }
        let mut buf: Vec<u16> = text.encode_utf16().collect();
        let mut r = RECT {
            left: 0,
            top: 0,
            right: max_w - 2 * pad,
            bottom: 0,
        };
        // SAFETY: device contexts obtained here are released/deleted in the same block or by the owning guard; pointers passed are live locals.
        unsafe {
            let hdc = GetDC(Some(self.hwnd));
            let old = SelectObject(hdc, HGDIOBJ(font.0));
            DrawTextW(
                hdc,
                &mut buf,
                &mut r,
                windows::Win32::Graphics::Gdi::DRAW_TEXT_FORMAT(format_for(text) | DT_CALCRECT.0),
            );
            SelectObject(hdc, old);
            ReleaseDC(Some(self.hwnd), hdc);
        }
        let w = (r.right - r.left + 2 * pad).clamp(min_w, max_w);
        let h = (r.bottom - r.top + 2 * pad).clamp(min_h, max_h);
        (w, h)
    }
}

impl Drop for CaretBubble {
    fn drop(&mut self) {
        // SAFETY: clears our own window's user data, destroys the window, and only then frees the state the window procedure could reach.
        unsafe {
            SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
            let _ = DestroyWindow(self.hwnd);
            // The window procedure can no longer reach the state: free it.
            drop(Box::from_raw(self.state.as_ptr()));
        }
    }
}

fn paint(hwnd: HWND, state: &BubbleState) {
    let (bg, fg, border) = match (state.high_contrast, state.kind) {
        (true, BubbleKind::Alert) => (rgb(0, 0, 0), rgb(255, 255, 255), rgb(255, 140, 0)),
        (true, _) => (rgb(0, 0, 0), rgb(255, 255, 0), rgb(255, 255, 0)),
        (false, BubbleKind::Alert) => (rgb(32, 33, 36), rgb(255, 196, 140), rgb(245, 124, 0)),
        (false, BubbleKind::Info) => (rgb(32, 33, 36), rgb(235, 235, 235), rgb(130, 177, 255)),
        (false, BubbleKind::Live) => (rgb(32, 33, 36), rgb(235, 235, 235), rgb(95, 99, 104)),
    };
    let mut ps = PAINTSTRUCT::default();
    // SAFETY: inside WM_PAINT for our own window; `ps` is a live local and EndPaint follows.
    let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
    let mut client = RECT::default();
    // SAFETY: GDI calls on the paint DC of our own window; every object created here is deleted here, and pointers are live locals.
    unsafe {
        let _ = windows::Win32::UI::WindowsAndMessaging::GetClientRect(hwnd, &mut client);
        let brush: HBRUSH = CreateSolidBrush(bg);
        FillRect(hdc, &client, brush);
        let _ = DeleteObject(HGDIOBJ(brush.0));
        let brush: HBRUSH = CreateSolidBrush(border);
        FrameRect(hdc, &client, brush);
        let _ = DeleteObject(HGDIOBJ(brush.0));
    }
    // `DrawTextW` with an empty string faults (the slice pointer is dangling
    // with a zero count): a hidden or emptied bubble only gets its frame.
    if state.text.is_empty() {
        // SAFETY: pairs with BeginPaint above on the same window and PAINTSTRUCT.
        unsafe {
            let _ = EndPaint(hwnd, &ps);
        }
        return;
    }
    // SAFETY: GDI calls on the paint DC of our own window; the previous font is restored below.
    let old_font = unsafe {
        SetBkMode(hdc, TRANSPARENT);
        SetTextColor(hdc, fg);
        SelectObject(hdc, HGDIOBJ(state.font.0))
    };
    let mut buf: Vec<u16> = state.text.encode_utf16().collect();
    let pad = layout::scale(PAD, state.dpi);
    let mut r = RECT {
        left: client.left + pad,
        top: client.top + pad,
        right: client.right - pad,
        bottom: client.bottom - pad,
    };
    // SAFETY: `buf` and the RECT are live locals; the DC is the paint DC of our own window.
    unsafe {
        DrawTextW(
            hdc,
            &mut buf,
            &mut r,
            windows::Win32::Graphics::Gdi::DRAW_TEXT_FORMAT(format_for(&state.text)),
        );
        SelectObject(hdc, old_font);
        let _ = EndPaint(hwnd, &ps);
    }
}

unsafe extern "system" fn bubble_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_MOUSEACTIVATE {
        return LRESULT(MA_NOACTIVATE);
    }
    if msg == WM_NCHITTEST {
        return LRESULT(HT_TRANSPARENT);
    }
    // SAFETY: reading this window's own user data has no preconditions.
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const RefCell<BubbleState>;
    if ptr.is_null() || msg == WM_DESTROY {
        // SAFETY: default handling of a message for our own window.
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    // SAFETY: the pointer is the boxed `RefCell<BubbleState>` owned by
    // `CaretBubble`, cleared before the box is freed, and only used on this
    // thread. Only a shared reference is made.
    let cell = unsafe { &*ptr };
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => match cell.try_borrow() {
            Ok(state) => {
                paint(hwnd, &state);
                LRESULT(0)
            }
            // SAFETY: default handling (validates the region) of a message
            // for our own window.
            Err(_) => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
        },
        // SAFETY: default handling of a message for our own window, with the arguments we received.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
