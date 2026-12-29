//! Native Win32 floating button (rc.4: a single round button, no panel).
//!
//! A small top-most round window that never takes focus away from the
//! field the user is dictating into:
//!
//! * created with `WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST`,
//!   created hidden, only ever shown through `SetWindowPos(SWP_NOACTIVATE)`,
//!   and answering `WM_MOUSEACTIVATE` with `MA_NOACTIVATE`, so a click
//!   leaves the caret where it was;
//! * it is a layered window (`WS_EX_LAYERED` + `UpdateLayeredWindow`)
//!   showing an anti-aliased, per-pixel-alpha bitmap: the pixels outside
//!   the circle are fully transparent, so clicks in the square's corners
//!   reach the window below;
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
//! Visuals ([`crate::ui::render`]): ready is a purple-to-blue diagonal
//! gradient with a white microphone; hover brightens and a press darkens
//! it; listening is red with the real input-level ring (amber on low
//! input or clipping); starting/finalizing is deep indigo with a "working"
//! dots glyph; errors / microphone problems / texts in recovery are
//! orange with a count badge. High contrast keeps flat colors. The bitmap
//! is redrawn only when what it shows changes. Live words,
//! Persian error messages and recovery texts appear in the caret bubble
//! ([`crate::ui::caret`]), display only.
//!
//! The renderer only reads [`UiSnapshot`] and posts [`UiAction`] through
//! the [`UiMailbox`]; it never touches audio, ASR or injection. Decisions
//! (geometry, hit test, menu, visuals) live in [`crate::ui::layout`].

use std::cell::RefCell;
use std::ptr::NonNull;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, ANTIALIASED_QUALITY, BI_RGB, BITMAPINFO, BITMAPINFOHEADER,
    BLENDFUNCTION, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, CreateCompatibleDC, CreateDIBSection,
    CreateFontW, DEFAULT_CHARSET, DIB_RGB_COLORS, DT_CENTER, DT_SINGLELINE, DT_VCENTER, DeleteDC,
    DeleteObject, DrawTextW, FONT_QUALITY, GdiFlush, GetDC, GetDeviceCaps, GetMonitorInfoW,
    HBITMAP, HDC, HFONT, HGDIOBJ, LOGPIXELSX, MONITOR_DEFAULTTONEAREST, MONITORINFO,
    MonitorFromPoint, OUT_DEFAULT_PRECIS, ReleaseDC, SelectObject, SetBkMode, SetTextColor,
    TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, RegisterHotKey, ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT,
    TrackMouseEvent, UnregisterHotKey, VK_RETURN, VK_SPACE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    GWLP_USERDATA, GetCursorPos, GetForegroundWindow, GetWindowLongPtrW, HMENU, HWND_TOPMOST,
    IsWindow, KillTimer, LoadCursorW, MENU_ITEM_FLAGS, MF_CHECKED, MF_GRAYED, MF_POPUP,
    MF_SEPARATOR, MF_STRING, PostMessageW, PostQuitMessage, RegisterClassW, SWP_HIDEWINDOW,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SetForegroundWindow,
    SetTimer, SetWindowLongPtrW, SetWindowPos, SetWindowTextW, TPM_LAYOUTRTL, TPM_NONOTIFY,
    TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu, ULW_ALPHA, UpdateLayeredWindow,
    WINDOW_EX_STYLE, WM_CAPTURECHANGED, WM_CONTEXTMENU, WM_DESTROY, WM_DPICHANGED, WM_ERASEBKGND,
    WM_HOTKEY, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_NULL,
    WM_TIMER, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_POPUP,
};

use crate::ui::caret::BubbleKind;
use crate::ui::floating::{PostResult, UiAction, UiMailbox, UiSnapshot, toggle_action};
use crate::ui::hotkey::Hotkey;
use crate::ui::layout::{self, BubbleContent, LocalState, MenuCommand, MenuNode};
use crate::ui::render::{self, BadgeMask, FrameSpec, Interaction};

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
///
/// It lives in a `RefCell` because Win32 re-enters the window procedure
/// while other code runs on the same thread: `SetWindowPos` and
/// `ReleaseCapture` send messages synchronously, and `TrackPopupMenu` runs a
/// modal loop that dispatches `WM_TIMER`, paint and mouse messages. A plain
/// `&mut State` taken in each call would then alias another live `&mut`
/// (undefined behaviour); the `RefCell` turns that into a checked borrow, and
/// a re-entrant message that finds the state busy goes to `DefWindowProcW`.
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
    /// The pointer is over the button (tracked with `TrackMouseEvent`).
    hovered: bool,
    /// A `WM_MOUSELEAVE` notification is armed.
    tracking_leave: bool,
    /// The layered window's bitmap (button size), reused between frames.
    surface: Option<Surface>,
    /// Scratch bitmap for the badge caption's coverage.
    badge_surface: Option<Surface>,
    /// CPU frame buffer, reused between frames (no per-frame allocation).
    pixels: Vec<u32>,
    /// Badge caption coverage, reused between frames.
    badge_coverage: Vec<u8>,
    /// The frame on screen; redraw only when it changes.
    frame: Option<FrameSpec>,
}

/// A 32-bit top-down DIB section selected into a memory DC.
struct Surface {
    dc: HDC,
    bitmap: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u32,
    side: i32,
}

impl Surface {
    fn new(side: i32) -> Option<Self> {
        let side = side.max(1);
        // SAFETY: the screen DC is released in this block; the memory DC and DIB section are owned by the returned Surface (freed in its Drop); BITMAPINFO and the bits out-pointer are live locals.
        unsafe {
            let screen = GetDC(None);
            let dc = CreateCompatibleDC(Some(screen));
            ReleaseDC(None, screen);
            if dc.0.is_null() {
                return None;
            }
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: core::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: side,
                    // Negative: top-down rows, matching the renderer.
                    biHeight: -side,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut core::ffi::c_void = core::ptr::null_mut();
            let Ok(bitmap) = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0)
            else {
                let _ = DeleteDC(dc);
                return None;
            };
            if bits.is_null() {
                let _ = DeleteObject(HGDIOBJ(bitmap.0));
                let _ = DeleteDC(dc);
                return None;
            }
            let old = SelectObject(dc, HGDIOBJ(bitmap.0));
            Some(Self {
                dc,
                bitmap,
                old,
                bits: bits.cast(),
                side,
            })
        }
    }

    fn pixels(&mut self) -> &mut [u32] {
        // SAFETY: `bits` is the DIB section's `side * side` 32-bit pixels,
        // owned by `bitmap`, which lives as long as `self`.
        unsafe { core::slice::from_raw_parts_mut(self.bits, (self.side * self.side) as usize) }
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        // SAFETY: restores the original bitmap, then deletes the DIB section and memory DC this Surface owns, once.
        unsafe {
            SelectObject(self.dc, self.old);
            let _ = DeleteObject(HGDIOBJ(self.bitmap.0));
            let _ = DeleteDC(self.dc);
        }
    }
}

/// The native round button. Must be created, driven and dropped on one
/// thread that pumps messages.
pub struct Overlay {
    hwnd: HWND,
    /// From `Box::into_raw`; freed in `Drop` after the window is gone.
    state: NonNull<RefCell<State>>,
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
                // SAFETY: a null module name asks for this executable's own handle; nothing is borrowed.
                unsafe { GetModuleHandleW(None) }.map_err(|e| format!("GetModuleHandleW: {e}"))?;
            // SAFETY: loads a predefined system cursor (no instance); nothing is borrowed.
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
            // SAFETY: the WNDCLASSW points at a NUL-terminated class name and a window procedure that live for the whole program.
            if unsafe { RegisterClassW(&class) } == 0 {
                return Err("RegisterClassW(sones_overlay) failed".into());
            }
            Ok(())
        })
        .clone()
}

fn make_font(height: i32, weight: i32, quality: FONT_QUALITY) -> HFONT {
    let face = wide("Segoe UI");
    // SAFETY: `face` is a NUL-terminated UTF-16 buffer that outlives the call; the font is owned and deleted by the caller.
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
            quality,
            0,
            windows::core::PCWSTR(face.as_ptr()),
        )
    }
}

/// Screen DPI as the process sees it (96 for a DPI-unaware process, whose
/// windows Windows scales itself).
fn screen_dpi() -> u32 {
    // SAFETY: the screen DC is released in the same block; GetDeviceCaps only reads it.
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
            bottom: 1040,
        }
    }
}

/// `origin` moved fully onto the monitor nearest to the button's center.
fn on_screen(origin: (i32, i32), size: i32) -> (i32, i32) {
    let work = work_area(origin.0 + size / 2, origin.1 + size / 2);
    layout::clamp_origin(origin, size, work)
}

/// The badge caption font: grayscale anti-aliasing, so the rendered
/// text is a clean coverage mask for the layered bitmap.
fn badge_font(dpi: u32) -> HFONT {
    make_font(-layout::scale(12, dpi), 700, ANTIALIASED_QUALITY)
}

/// Re-scale the button for `dpi` (a move to a monitor with another
/// scale, or the first DPI query): size, badge font and bitmaps.
/// `at`: the top-left corner Windows suggests for the new scale.
fn apply_dpi(hwnd: HWND, state: &mut State, dpi: u32, at: Option<(i32, i32)>) {
    if dpi == state.dpi && at.is_none() {
        return;
    }
    let old_size = state.size;
    state.dpi = dpi;
    state.size = layout::button_size(dpi);
    let font_badge = badge_font(dpi);
    // SAFETY: deletes GDI objects this module created and no longer selects; each is deleted once.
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
    // SAFETY: plain call on a window this module created, on its thread; nothing is borrowed (messages it sends re-enter the window procedure, which only borrows the state through its RefCell).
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
    state.surface = None;
    state.badge_surface = None;
    state.frame = None;
    redraw(hwnd, state);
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
            // SAFETY: a null module name asks for this executable's own handle; nothing is borrowed.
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
            font: make_font(-layout::scale(17, dpi), 400, CLEARTYPE_QUALITY),
            font_badge: badge_font(dpi),
            error_seen: None,
            name: name.clone(),
            bubble: None,
            hovered: false,
            tracking_leave: false,
            surface: None,
            badge_surface: None,
            pixels: Vec::new(),
            badge_coverage: Vec::new(),
            frame: None,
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
        // SAFETY: class and title are NUL-terminated UTF-16 buffers that outlive the call; the class was registered by this module; no create parameter is passed.
        let hwnd = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(
                    WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0 | WS_EX_TOPMOST.0 | WS_EX_LAYERED.0,
                ),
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
        // Per-Monitor v2: the monitor the button opens on may not have
        // the system DPI the first guess used.
        if let Some(window_dpi) = crate::ui::dpi::window_dpi(hwnd)
            && window_dpi != dpi
        {
            apply_dpi(hwnd, &mut state, window_dpi, None);
        }
        // A layered window shows nothing until its first bitmap.
        redraw(hwnd, &mut state);
        let state = NonNull::from(Box::leak(Box::new(RefCell::new(*state))));
        // SAFETY: `hwnd` is the window just created on this thread; the
        // pointer stays valid until `Drop` clears GWLP_USERDATA, destroys the
        // window and only then frees the box.
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, state.as_ptr() as isize);
            let _ = SetTimer(Some(hwnd), TIMER_REFRESH, REFRESH_MS, None);
        }
        Ok(Self {
            hwnd,
            state,
            hotkey_registered: false,
        })
    }

    /// The window state. Borrows are short and never held across a Win32
    /// call that can re-enter the window procedure.
    fn cell(&self) -> &RefCell<State> {
        // SAFETY: `state` comes from `Box::leak` in `create` and is freed
        // only in `Drop`, so it is valid for as long as `self`.
        unsafe { self.state.as_ref() }
    }

    /// Window handle (for tests and diagnostics).
    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    /// Button diameter in pixels (window width and height).
    pub fn size(&self) -> i32 {
        self.cell().borrow().size
    }

    /// Show without activating.
    pub fn show(&self) {
        // SAFETY: plain call on a window this module created, on its thread; nothing is borrowed (messages it sends re-enter the window procedure, which only borrows the state through its RefCell).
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
    }

    /// Register the global start/stop hotkey on this window.
    pub fn register_hotkey(&mut self, hotkey: &Hotkey) -> Result<(), String> {
        // SAFETY: registers a hotkey on our own window; unregistered in Drop.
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
        refresh(self.hwnd, &mut self.cell().borrow_mut());
    }

    /// The last snapshot painted.
    pub fn snapshot(&self) -> UiSnapshot {
        self.cell().borrow().snapshot.clone()
    }

    /// Alpha (0–255) of the button bitmap on screen at client pixel
    /// `(x, y)`, or `None` before the first frame (tests: the corners
    /// must be transparent so clicks there reach the window below).
    pub fn frame_alpha(&self, x: i32, y: i32) -> Option<u8> {
        let state = self.cell().borrow();
        state.frame.as_ref()?;
        let n = state.size;
        if !(0..n).contains(&x) || !(0..n).contains(&y) {
            return None;
        }
        state
            .pixels
            .get((y * n + x) as usize)
            .map(|&v| (v >> 24) as u8)
    }

    /// The accessible window name currently set.
    pub fn accessible_name(&self) -> String {
        self.cell().borrow().name.clone()
    }

    /// Whether the user asked to quit (or the core closed).
    pub fn quit_requested(&self) -> bool {
        self.cell().borrow().quit
    }
}

impl Drop for Overlay {
    fn drop(&mut self) {
        // SAFETY: tears down only what `create`/`register_hotkey` set up on our own window, once; the state is freed after the window is destroyed.
        unsafe {
            if self.hotkey_registered {
                let _ = UnregisterHotKey(Some(self.hwnd), HOTKEY_ID);
            }
            let _ = KillTimer(Some(self.hwnd), TIMER_REFRESH);
            SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
            // The bubble borrows `font`: destroy it first.
            self.cell().borrow_mut().bubble = None;
            let _ = DestroyWindow(self.hwnd);
            // The window procedure can no longer reach the state: free it.
            let state = Box::from_raw(self.state.as_ptr()).into_inner();
            let _ = DeleteObject(HGDIOBJ(state.font.0));
            let _ = DeleteObject(HGDIOBJ(state.font_badge.0));
        }
    }
}

fn post(hwnd: HWND, state: &mut State, action: UiAction) {
    let quitting = action == UiAction::Close;
    if state.mailbox.post(action) == PostResult::Closed || quitting {
        request_quit(state);
    }
    redraw(hwnd, state);
}

fn request_quit(state: &mut State) {
    if !state.quit {
        state.quit = true;
        if state.post_quit {
            // SAFETY: posts to this thread's queue; no preconditions.
            unsafe { PostQuitMessage(0) };
        }
    }
}

fn toggle(hwnd: HWND, state: &mut State) {
    let action = toggle_action(state.snapshot.state);
    post(hwnd, state, action);
}

fn move_window(hwnd: HWND, origin: (i32, i32)) {
    // SAFETY: plain call on a window this module created, on its thread; nothing is borrowed (messages it sends re-enter the window procedure, which only borrows the state through its RefCell).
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
            redraw(hwnd, state);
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
        // SAFETY: `text` is a NUL-terminated UTF-16 buffer that outlives the call.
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

/// Rasterize the badge caption with GDI into a coverage mask
/// (`side` × `side`, row-major) for [`render::render`].
fn badge_coverage(state: &mut State, text: &str, side: i32) -> bool {
    if state.badge_surface.as_ref().is_none_or(|s| s.side != side) {
        state.badge_surface = Surface::new(side);
    }
    let font = state.font_badge;
    let Some(surface) = state.badge_surface.as_mut() else {
        return false;
    };
    surface.pixels().fill(0);
    let mut buf: Vec<u16> = text.encode_utf16().collect();
    if buf.is_empty() {
        return false;
    }
    let mut r = RECT {
        left: 0,
        top: 0,
        right: side,
        bottom: side,
    };
    // SAFETY: GDI calls on our memory DC with fonts this module owns; the previous object is restored before returning.
    unsafe {
        let old = SelectObject(surface.dc, HGDIOBJ(font.0));
        SetBkMode(surface.dc, TRANSPARENT);
        SetTextColor(surface.dc, COLORREF(0x00FF_FFFF));
        DrawTextW(
            surface.dc,
            &mut buf,
            &mut r,
            windows::Win32::Graphics::Gdi::DRAW_TEXT_FORMAT(
                DT_CENTER.0 | DT_SINGLELINE.0 | DT_VCENTER.0,
            ),
        );
        SelectObject(surface.dc, old);
        // The bits are read by the CPU next: finish GDI's batch first.
        let _ = GdiFlush();
    }
    let pixels = surface.pixels();
    state.badge_coverage.clear();
    // White text on black: any channel is the (grayscale) coverage; GDI
    // leaves the alpha byte undefined, so it is ignored.
    state.badge_coverage.extend(
        pixels
            .iter()
            .map(|&v| (((v >> 16) & 0xFF).max((v >> 8) & 0xFF).max(v & 0xFF)) as u8),
    );
    true
}

/// The pointer state as a button interaction.
fn interaction(state: &State) -> Interaction {
    Interaction::from_pointer(
        state.hovered,
        state.press.is_some(),
        state.press.is_some_and(|p| p.dragging),
    )
}

/// Draw the current frame into the layered window, only when it differs
/// from the frame on screen.
fn redraw(hwnd: HWND, state: &mut State) {
    let spec = render::frame_spec(&state.snapshot, interaction(state), state.size, state.dpi);
    if state.frame.as_ref() == Some(&spec) {
        return;
    }
    let size = state.size;
    if state.surface.as_ref().is_none_or(|s| s.side != size) {
        state.surface = Surface::new(size);
    }
    if state.surface.is_none() {
        tracing::warn!("button bitmap unavailable; the button is not drawn");
        return;
    }
    let (_, _, side) = render::badge_square(size);
    let has_caption = match spec.badge.as_deref() {
        Some(text) => badge_coverage(state, text, side),
        None => false,
    };
    state.pixels.resize((size * size) as usize, 0);
    let mask = has_caption.then(|| BadgeMask {
        size: side,
        coverage: &state.badge_coverage,
    });
    render::render(&spec, &mut state.pixels, mask.as_ref());
    let Some(surface) = state.surface.as_mut() else {
        return;
    };
    // SAFETY: no arguments; flushes this thread's GDI batch before the bitmap bits are read.
    unsafe {
        let _ = GdiFlush();
    }
    surface.pixels().copy_from_slice(&state.pixels);
    let blend = BLENDFUNCTION {
        BlendOp: AC_SRC_OVER as u8,
        BlendFlags: 0,
        SourceConstantAlpha: 255,
        AlphaFormat: AC_SRC_ALPHA as u8,
    };
    let extent = SIZE { cx: size, cy: size };
    let source = POINT { x: 0, y: 0 };
    // No destination point: the window keeps its position (moves go
    // through SetWindowPos with SWP_NOACTIVATE).
    // SAFETY: our own layered window; the memory DC, SIZE, POINT and BLENDFUNCTION are live locals for the call.
    let shown = unsafe {
        UpdateLayeredWindow(
            hwnd,
            None,
            None,
            Some(&extent),
            Some(surface.dc),
            Some(&source),
            COLORREF(0),
            Some(&blend),
            ULW_ALPHA,
        )
    };
    match shown {
        Ok(()) => state.frame = Some(spec),
        Err(err) => tracing::warn!(error = %err, "UpdateLayeredWindow failed"),
    }
}

/// Track hover from a client-area mouse move; arm `WM_MOUSELEAVE`.
fn track_hover(hwnd: HWND, state: &mut State, lparam: LPARAM) {
    let (x, y) = client_point(lparam);
    let over = layout::hit_circle(x, y, state.size);
    if !state.tracking_leave {
        let mut track = TRACKMOUSEEVENT {
            cbSize: core::mem::size_of::<TRACKMOUSEEVENT>() as u32,
            dwFlags: TME_LEAVE,
            hwndTrack: hwnd,
            dwHoverTime: 0,
        };
        // SAFETY: `track` is a live local with `cbSize` set as the API requires.
        state.tracking_leave = unsafe { TrackMouseEvent(&mut track) }.is_ok();
    }
    if over != state.hovered {
        state.hovered = over;
        redraw(hwnd, state);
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
    // SAFETY: `p` is a live local POINT the call fills.
    unsafe { GetCursorPos(&mut p) }.ok().map(|_| (p.x, p.y))
}

fn append_nodes(menu: HMENU, nodes: &[MenuNode]) {
    for node in nodes {
        match node {
            // SAFETY: `menu` is a live menu we created; item text is a NUL-terminated UTF-16 buffer that outlives the call.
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
                // SAFETY: `menu` is a live menu we created; item text is a NUL-terminated UTF-16 buffer that outlives the call.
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
                // SAFETY: no arguments; the menu is destroyed by DestroyMenu (or by its parent menu).
                let Ok(sub) = (unsafe { CreatePopupMenu() }) else {
                    continue;
                };
                append_nodes(sub, items);
                let mut flags: MENU_ITEM_FLAGS = MF_POPUP | MF_STRING;
                if !*enabled {
                    flags |= MF_GRAYED;
                }
                let text = wide(label);
                // SAFETY: `menu` is a live menu we created; item text is a NUL-terminated UTF-16 buffer that outlives the call.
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
///
/// No borrow of the state is held while the menu is open: its modal loop
/// dispatches `WM_TIMER`, paint and mouse messages to the window procedure.
fn show_menu(hwnd: HWND, cell: &RefCell<State>, at: (i32, i32)) {
    let settings = settings_path();
    let nodes = {
        let state = cell.borrow();
        layout::menu(&state.snapshot, state.local, settings.is_some())
    };
    // SAFETY: no arguments; the menu is destroyed by DestroyMenu (or by its parent menu).
    let Ok(menu) = (unsafe { CreatePopupMenu() }) else {
        return;
    };
    append_nodes(menu, &nodes);
    // SAFETY: no arguments and no preconditions.
    let previous = unsafe { GetForegroundWindow() };
    // SAFETY: the popup menu is ours and destroyed in this block; no borrow of the window state is held while TrackPopupMenu runs its modal loop.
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
        // SAFETY: accepts any handle value, valid or stale; nothing is dereferenced.
        && unsafe { IsWindow(Some(previous)) }.as_bool()
    {
        // SAFETY: plain call with a window handle; nothing is borrowed.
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
    let Ok(mut state) = cell.try_borrow_mut() else {
        return;
    };
    let (action, local) = command.press(state.snapshot.state);
    state.local = local;
    if let Some(action) = action {
        post(hwnd, &mut state, action);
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
    // SAFETY: reading this window's own user data has no preconditions.
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const RefCell<State>;
    if ptr.is_null() || msg == WM_DESTROY {
        // SAFETY: default handling of a message for our own window.
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    // SAFETY: the pointer is the boxed `RefCell<State>` owned by `Overlay`,
    // cleared before the box is freed, and only used on the window's thread.
    // Only a shared reference is made; mutation goes through the RefCell.
    let cell = unsafe { &*ptr };
    if msg == WM_CONTEXTMENU {
        // From a right click (screen point) or the keyboard (-1, -1).
        let (x, y) = client_point(lparam);
        let at = if x == -1 && y == -1 {
            let Ok(state) = cell.try_borrow() else {
                return LRESULT(0);
            };
            (
                state.origin.0 + state.size / 2,
                state.origin.1 + state.size / 2,
            )
        } else {
            (x, y)
        };
        show_menu(hwnd, cell, at);
        return LRESULT(0);
    }
    let Ok(mut guard) = cell.try_borrow_mut() else {
        // Re-entered while the state is in use (a message sent from inside
        // SetWindowPos, ReleaseCapture, ...): default handling.
        // SAFETY: default handling of a message for our own window.
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    };
    let state = &mut *guard;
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
                // SAFETY: default handling of a message for our own window, with the arguments we received.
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
                // SAFETY: plain call on our own window; released on button-up or capture loss.
                unsafe { SetCapture(hwnd) };
                redraw(hwnd, state);
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            state.tracking_leave = false;
            if state.hovered {
                state.hovered = false;
                redraw(hwnd, state);
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            track_hover(hwnd, state, lparam);
            if let (Some(mut press), Some((cx, cy))) = (state.press, cursor()) {
                if !press.dragging && layout::is_drag(press.start, (cx, cy), state.dpi) {
                    press.dragging = true;
                    state.press = Some(press);
                    // A drag is a move, not a press: drop the pressed face.
                    redraw(hwnd, state);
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
            // SAFETY: no arguments; the WM_CAPTURECHANGED it sends finds the state borrowed and gets default handling.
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
            // Released: back to the hover / normal face.
            redraw(hwnd, state);
            LRESULT(0)
        }
        WM_CAPTURECHANGED => {
            // Capture lost mid-press (e.g. a system dialog): a drag keeps
            // the place it reached; a click is cancelled.
            if let Some(press) = state.press.take() {
                if press.dragging {
                    let (x, y) = state.origin;
                    post(hwnd, state, UiAction::SetOverlayPosition { x, y });
                }
                redraw(hwnd, state);
            }
            LRESULT(0)
        }
        // The menu key and Shift+F10 reach WM_CONTEXTMENU through
        // DefWindowProc, as does a right click.
        // SAFETY: default handling of a message for our own window, with the arguments we received.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
