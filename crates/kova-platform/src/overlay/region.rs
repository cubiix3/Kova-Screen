//! The region-selection overlay.
//!
//! # Why this is native Win32 and not a WebView
//!
//! This window sits directly between the hotkey and the screenshot, so its
//! open latency is the app perceived speed. A WebView costs 150-300 ms to spawn
//! and paint its first frame; this window appears in a few milliseconds because
//! it is one `CreateWindowExW` plus one blit of a bitmap we already have.
//!
//! # How it renders
//!
//! The desktop is captured **once**, before the window is shown, and that
//! bitmap is what the overlay paints. Nothing is composited live:
//!
//! 1. Blit the captured desktop into a back buffer.
//! 2. Alpha-blend black over the four regions outside the selection.
//! 3. Stroke the selection border and draw the size readout.
//!
//! Freezing the desktop this way is also what makes the result correct: the
//! pixels the user selects are exactly the pixels they saw when the hotkey
//! fired, even if something animated underneath in the meantime. The selected
//! rectangle is then cropped straight out of that same bitmap, so no second
//! capture -- and no chance of a mismatch -- is ever needed.
//!
//! A single window spans the whole virtual desktop rather than one per monitor,
//! which makes a drag that crosses a monitor boundary work with no extra code.

use kova_screen_core::{Bitmap, Error, PixelFormat, Point, Rect, Result};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_OVER, AlphaBlend, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, BeginPaint,
    COLORONCOLOR, CreateCompatibleBitmap, CreateCompatibleDC, CreateDIBSection, CreatePen,
    CreateSolidBrush, DIB_RGB_COLORS, DT_CENTER, DT_SINGLELINE, DT_VCENTER, DeleteDC, DeleteObject,
    DrawTextW, EndPaint, FillRect, GdiFlush, GetDC, HBRUSH, HDC, HGDIOBJ, InvalidateRect,
    PAINTSTRUCT, PS_SOLID, Rectangle, ReleaseDC, SRCCOPY, SelectObject, SetBkMode,
    SetStretchBltMode, SetTextColor, StretchBlt, TRANSPARENT,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, ReleaseCapture, SetCapture, VK_DOWN, VK_ESCAPE, VK_LEFT, VK_RETURN, VK_RIGHT,
    VK_SHIFT, VK_SPACE, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    GWLP_USERDATA, GetCursorPos, GetMessageW, GetWindowLongPtrW, HCURSOR, IDC_CROSS, KillTimer,
    LWA_ALPHA, LoadCursorW, MSG, PostQuitMessage, SW_SHOW, SetForegroundWindow,
    SetLayeredWindowAttributes, SetTimer, SetWindowDisplayAffinity, SetWindowLongPtrW, ShowWindow,
    TranslateMessage, WDA_EXCLUDEFROMCAPTURE, WM_DESTROY, WM_ERASEBKGND, WM_KEYDOWN,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_NCCREATE, WM_PAINT, WM_RBUTTONDOWN, WM_TIMER,
    WNDCLASSEXW, WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows_core::{HSTRING, PCWSTR};

use crate::win32::{self, ModuleHandle};

mod selection;
use selection::{Adjustment, move_region, pixel_hex};

/// The result of showing the overlay.
#[derive(Debug, Clone)]
pub struct Selection {
    /// The chosen rectangle, in virtual-desktop physical pixels.
    pub rect: Rect,
    /// The selected pixels, cropped from the frozen desktop capture.
    ///
    /// Returned alongside the rectangle so the caller never has to re-capture,
    /// which would risk grabbing a different frame than the one selected.
    pub bitmap: Bitmap,
}

/// What a still-capture overlay picked.
///
/// A drag and "this display" both return the frozen pixels. A click returns
/// the window so the caller can capture it with Windows Graphics Capture,
/// which stays correct when other windows cover it.
#[derive(Debug, Clone)]
pub enum StillPick {
    Pixels(Selection),
    Window(kova_capture::window::WindowId),
}

/// What a recording overlay picked. There is no frozen frame: recording
/// captures live pixels afterwards.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordPick {
    Region(Rect),
    Window(kova_capture::window::WindowId),
    Monitor(kova_capture::monitor::MonitorId),
}

#[derive(Debug, Clone, Copy)]
enum PickOutcome {
    Region(Rect),
    Window(kova_capture::window::WindowId),
    Monitor(kova_capture::monitor::MonitorId),
}

struct OverlayRequest {
    include_cursor: bool,
    last_region: Option<Rect>,
    /// Skip the full-desktop snapshot. The desktop shows through a dim layer.
    live: bool,
    countdown_secs: u32,
    magnifier: bool,
}

/// Colours, taken from the shared Kova palette.
///
/// GDI wants `0x00BBGGRR`, which is the reverse of the `#RRGGBB` the rest of
/// the family writes, so each constant notes the hex it corresponds to.
mod theme {
    /// Selection border: Kova accent `#86d5f4`.
    pub const BORDER: u32 = 0x00F4_D586;
    /// Readout surface: `#1b1e22`.
    pub const READOUT_BG: u32 = 0x0022_1E1B;
    /// Readout text: `#f0f2f5`.
    pub const READOUT_FG: u32 = 0x00F5_F2F0;
    /// Dim strength over the unselected area, 0-255.
    pub const DIM_ALPHA: u8 = 115;
}

/// Height of the size readout pill, in pixels at 100% scaling.
const READOUT_H: i32 = 26;
const READOUT_W: i32 = 116;

/// Shows the overlay and blocks until the user selects or cancels.
///
/// Returns `Ok(None)` when the user pressed Escape, right-clicked, or released
/// without dragging a usable area -- all of which are ordinary cancellations,
/// not errors.
///
/// Must be called on a thread that can run a message loop. The caller should
/// spawn a thread for it rather than blocking the UI thread, which would freeze
/// the tray while the overlay is up.
pub fn select() -> Result<Option<Selection>> {
    match select_with_cursor(false, None)? {
        Some(StillPick::Pixels(selection)) => Ok(Some(selection)),
        _ => Ok(None),
    }
}

/// Captures the pointer with the frozen desktop, before selection changes it.
///
/// `last_region` is offered again when the user presses Space.
pub fn select_with_cursor(
    include_cursor: bool,
    last_region: Option<Rect>,
) -> Result<Option<StillPick>> {
    let Some((outcome, desktop, origin)) = show_overlay(OverlayRequest {
        include_cursor,
        last_region,
        live: false,
        countdown_secs: 0,
        magnifier: true,
    })?
    else {
        return Ok(None);
    };
    match outcome {
        PickOutcome::Window(id) => Ok(Some(StillPick::Window(id))),
        PickOutcome::Region(rect) => Ok(Some(StillPick::Pixels(crop_selection(
            desktop, origin, rect,
        )?))),
        PickOutcome::Monitor(id) => {
            let monitor = kova_capture::monitor::find(id)
                .ok_or_else(|| Error::Capture("that display is no longer connected".into()))?;
            Ok(Some(StillPick::Pixels(crop_selection(
                desktop,
                origin,
                monitor.bounds,
            )?)))
        }
    }
}

/// Picks a recording target without snapshotting the whole desktop.
///
/// Drag and adjust a region, then press Enter. A window click, Enter before
/// dragging, or Space still selects a window, display, or `last_region` directly.
/// `countdown_secs` holds the overlay before it accepts a selection.
pub fn select_recording(
    last_region: Option<Rect>,
    countdown_secs: u32,
) -> Result<Option<RecordPick>> {
    let Some((outcome, _, _)) = show_overlay(OverlayRequest {
        include_cursor: false,
        last_region,
        live: true,
        countdown_secs,
        magnifier: true,
    })?
    else {
        return Ok(None);
    };
    Ok(Some(match outcome {
        PickOutcome::Region(rect) => RecordPick::Region(rect),
        PickOutcome::Window(id) => RecordPick::Window(id),
        PickOutcome::Monitor(id) => RecordPick::Monitor(id),
    }))
}

fn crop_selection(desktop: Bitmap, origin: Point, rect: Rect) -> Result<Selection> {
    let bitmap = desktop.crop(rect.to_local(origin))?;
    Ok(Selection { rect, bitmap })
}

/// Runs the overlay and returns the pick, the desktop bitmap it was drawn
/// from (a 1×1 placeholder in live mode), and that bitmap's origin.
fn show_overlay(request: OverlayRequest) -> Result<Option<(PickOutcome, Bitmap, Point)>> {
    let desktop_rect = kova_capture::monitor::virtual_desktop_bounds()?;
    // Capture first, then show the window, so the overlay itself can never
    // appear in the frozen frame. Live mode skips that snapshot: a recording
    // only needs the rectangle, and copying every monitor first is the slow part.
    let desktop = if request.live {
        Bitmap::new_zeroed(1, 1, PixelFormat::Bgra8)?
    } else {
        let mut desktop = kova_capture::gdi::capture_rect(desktop_rect)?;
        if request.include_cursor
            && let Err(err) = kova_capture::cursor::draw_into(&mut desktop, desktop_rect)
        {
            tracing::warn!(%err, "could not include cursor in region capture");
        }
        desktop
    };

    let mut state = Box::new(OverlayState::new(desktop_rect, desktop)?);
    state.last_region = request.last_region;
    state.live = request.live;
    state.magnifier = request.magnifier;
    state.countdown_left = request.countdown_secs;
    state.displays = kova_capture::monitor::list()
        .into_iter()
        .map(|monitor| monitor.bounds.to_local(state.origin))
        .collect();
    if let Some(cursor) = cursor_pos() {
        state.cursor = Point::new(cursor.x - desktop_rect.x, cursor.y - desktop_rect.y);
    }
    let state_ptr = std::ptr::from_mut(state.as_mut());

    let class = register_class()?;
    let module = ModuleHandle::current()?;
    let mut ex_style = WS_EX_TOPMOST | WS_EX_TOOLWINDOW;
    if request.live {
        ex_style |= WS_EX_LAYERED;
    }

    // SAFETY: the class is registered, and `state_ptr` outlives the window
    // because `state` is dropped only after the message loop returns.
    let hwnd = unsafe {
        CreateWindowExW(
            // TOOLWINDOW keeps it out of the taskbar and Alt+Tab.
            ex_style,
            PCWSTR(class.as_ptr()),
            PCWSTR(HSTRING::from("Kova Screen").as_ptr()),
            WS_POPUP,
            desktop_rect.x,
            desktop_rect.y,
            desktop_rect.width as i32,
            desktop_rect.height as i32,
            None,
            None,
            Some(module.handle().into()),
            Some(state_ptr.cast()),
        )
    }
    .map_err(|e| Error::Platform(format!("could not create the capture overlay: {e}")))?;

    // SAFETY: `hwnd` is live. The live window is uniformly translucent so the
    // desktop shows through, and excluded from capture so the magnifier's
    // screen sample does not contain the overlay itself.
    unsafe {
        if request.live {
            let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 160, LWA_ALPHA);
            let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
        }
        if request.countdown_secs > 0 && SetTimer(Some(hwnd), 1, 1000, None) == 0 {
            state.countdown_left = 0;
        }
        let _ = ShowWindow(hwnd, SW_SHOW);
    }
    take_foreground(hwnd);

    run_message_loop();

    // The window destroys itself; make sure of it on every path.
    // SAFETY: destroying an already-destroyed window returns an error we ignore.
    unsafe {
        let _ = DestroyWindow(hwnd);
    }

    match state.outcome.take() {
        Some(outcome) => Ok(Some((
            outcome,
            std::mem::replace(
                &mut state.desktop,
                Bitmap::new_zeroed(1, 1, PixelFormat::Bgra8)?,
            ),
            Point::new(desktop_rect.x, desktop_rect.y),
        ))),
        None => Ok(None),
    }
}

fn cursor_pos() -> Option<Point> {
    let mut pt = POINT::default();
    // SAFETY: `pt` is a live local.
    unsafe { GetCursorPos(&mut pt) }.ok()?;
    Some(Point::new(pt.x, pt.y))
}

/// Brings the overlay to the foreground and gives it keyboard focus.
///
/// Focus matters more than it looks: without it, Escape goes to whatever was
/// focused before and the overlay cannot be cancelled with the keyboard.
///
/// `SetForegroundWindow` is refused when Windows decides the calling process
/// has no right to steal focus. We usually do have that right, because the user
/// just pressed our hotkey, but the rules are subtle and the call is made from
/// a worker thread rather than the one that received the input. When it is
/// refused, the documented workaround is to attach our input queue to the
/// current foreground thread, which makes Windows treat the two as one thread
/// for focus purposes, and try again.
fn take_foreground(hwnd: HWND) {
    use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
    use windows::Win32::UI::Input::KeyboardAndMouse::{SetActiveWindow, SetFocus};
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

    // SAFETY: `hwnd` is live for the whole function.
    unsafe {
        if SetForegroundWindow(hwnd).as_bool() {
            let _ = SetFocus(Some(hwnd));
            return;
        }

        let foreground = GetForegroundWindow();
        if foreground.is_invalid() {
            return;
        }

        let other = GetWindowThreadProcessId(foreground, None);
        let ours = GetCurrentThreadId();
        if other == 0 || other == ours {
            return;
        }

        // Attach, retry, detach. Leaving the queues attached would tie our
        // input state to another application for the rest of the session.
        if AttachThreadInput(ours, other, true).as_bool() {
            let _ = SetForegroundWindow(hwnd);
            let _ = SetActiveWindow(hwnd);
            let _ = SetFocus(Some(hwnd));
            let _ = AttachThreadInput(ours, other, false);
        }
    }
}

/// Smallest selection considered deliberate.
///
/// Below this the user almost certainly clicked rather than dragged, and a 3x2
/// pixel screenshot is never what they meant.
const MIN_SELECTION: u32 = 4;

const _: () = assert!(
    MIN_SELECTION > 2,
    "a 2x2 drag must still count as a stray click"
);

fn run_message_loop() {
    let mut msg = MSG::default();
    // SAFETY: `msg` is a live local. GetMessageW returns 0 on WM_QUIT, which
    // the window procedure posts when the overlay finishes.
    while unsafe { GetMessageW(&mut msg, None, 0, 0) }.as_bool() {
        // SAFETY: `msg` was filled by GetMessageW.
        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

/// Everything the window procedure needs. Owned by [`select`], borrowed by the
/// window through `GWLP_USERDATA`.
struct OverlayState {
    /// Origin and extent of the virtual desktop, so window-local coordinates
    /// can be converted back to desktop coordinates.
    origin: Point,
    viewport_w: i32,
    viewport_h: i32,
    desktop: Bitmap,
    /// The frozen desktop as a GDI bitmap, ready to blit.
    frozen: FrozenDesktop,
    /// Reused composition surface; intermediate bright/dim passes stay off-screen.
    back_buffer: FrozenDesktop,
    anchor: Option<Point>,
    cursor: Point,
    dragging: bool,
    adjusted: Option<Rect>,
    adjustment: Option<Adjustment>,
    keyboard_offset: Point,
    color_feedback: Option<String>,
    displays: Vec<Rect>,
    outcome: Option<PickOutcome>,
    last_region: Option<Rect>,
    /// Desktop shows through; no frozen snapshot.
    live: bool,
    magnifier: bool,
    /// Seconds remaining before a selection is accepted. Zero means open.
    countdown_left: u32,
    /// Window under the pointer, in window-local coordinates.
    hover: Option<Rect>,
}

impl OverlayState {
    fn new(rect: Rect, desktop: Bitmap) -> Result<Self> {
        let frozen = FrozenDesktop::new(&desktop)?;
        let back_buffer = FrozenDesktop::new(&desktop)?;
        Ok(Self {
            origin: Point::new(rect.x, rect.y),
            viewport_w: rect.width as i32,
            viewport_h: rect.height as i32,
            desktop,
            frozen,
            back_buffer,
            anchor: None,
            cursor: Point::new(0, 0),
            dragging: false,
            adjusted: None,
            adjustment: None,
            keyboard_offset: Point::new(0, 0),
            color_feedback: None,
            displays: Vec::new(),
            outcome: None,
            last_region: None,
            live: false,
            magnifier: false,
            countdown_left: 0,
            hover: None,
        })
    }

    /// The current selection in window-local coordinates.
    fn selection(&self) -> Option<Rect> {
        if let Some(rect) = self.adjusted {
            return Some(rect);
        }
        let anchor = self.anchor?;
        let rect = Rect::from_corners(anchor, self.cursor);
        (!rect.is_empty()).then_some(rect)
    }

    fn begin_drag(&mut self, point: Point) {
        self.keyboard_offset = Point::new(0, 0);
        self.cursor = self.clamp_endpoint(point);
        self.adjustment = self
            .adjusted
            .and_then(|rect| Adjustment::hit(rect, self.cursor));
        if self.adjustment.is_none() {
            self.adjusted = None;
            self.anchor = Some(self.cursor);
        }
        self.dragging = true;
        self.hover = None;
    }

    fn move_pointer(&mut self, point: Point) {
        self.cursor = self.clamp_endpoint(Point::new(
            point.x + self.keyboard_offset.x,
            point.y + self.keyboard_offset.y,
        ));
        if let Some(adjustment) = self.adjustment {
            self.adjusted = Some(adjustment.apply(self.cursor, self.viewport_w, self.viewport_h));
        }
    }

    fn release_drag(&mut self, point: Point) -> bool {
        self.move_pointer(point);
        self.dragging = false;
        self.adjustment = None;
        self.keyboard_offset = Point::new(0, 0);
        if self.live
            && let Some(rect) = self.selection()
            && rect.width >= MIN_SELECTION
            && rect.height >= MIN_SELECTION
        {
            self.adjusted = Some(rect);
            self.anchor = None;
            return false;
        }
        self.outcome = classify_release(self.selection(), self.origin, self.cursor);
        true
    }

    fn clamp_endpoint(&self, point: Point) -> Point {
        // Rectangle endpoints may reach the exclusive right/bottom edge.
        Point::new(
            point.x.clamp(0, self.viewport_w),
            point.y.clamp(0, self.viewport_h),
        )
    }

    fn nudge_selection(&mut self, key: u16, fast: bool) {
        if let Some(rect) = self.adjusted {
            if !self.dragging {
                let step = if fast { 10 } else { 1 };
                let dx = if key == VK_LEFT.0 {
                    -step
                } else if key == VK_RIGHT.0 {
                    step
                } else {
                    0
                };
                let dy = if key == VK_UP.0 {
                    -step
                } else if key == VK_DOWN.0 {
                    step
                } else {
                    0
                };
                self.adjusted = Some(move_region(rect, dx, dy, self.viewport_w, self.viewport_h));
            }
        } else {
            let next = nudge_point(
                self.cursor,
                key,
                fast,
                self.viewport_w + 1,
                self.viewport_h + 1,
            );
            self.keyboard_offset.x += next.x - self.cursor.x;
            self.keyboard_offset.y += next.y - self.cursor.y;
            self.cursor = next;
        }
    }

    fn display_bounds(&self) -> Rect {
        let cursor = Point::new(
            self.cursor.x.clamp(0, self.viewport_w.saturating_sub(1)),
            self.cursor.y.clamp(0, self.viewport_h.saturating_sub(1)),
        );
        self.displays
            .iter()
            .copied()
            .find(|bounds| bounds.contains(cursor))
            .unwrap_or(Rect::new(
                0,
                0,
                self.viewport_w as u32,
                self.viewport_h as u32,
            ))
    }
}

/// A DIB section holding the frozen desktop, plus the memory DC it is selected
/// into. Both are released on drop.
struct FrozenDesktop {
    dc: HDC,
    bitmap: windows::Win32::Graphics::Gdi::HBITMAP,
    previous: HGDIOBJ,
    width: i32,
    height: i32,
}

impl FrozenDesktop {
    fn new(source: &Bitmap) -> Result<Self> {
        // SAFETY: a null source DC creates a DC compatible with the screen.
        let dc = unsafe { CreateCompatibleDC(None) };
        if dc.is_invalid() {
            return Err(Error::Platform(
                "could not create the overlay device context".into(),
            ));
        }

        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: source.width() as i32,
                // Negative: top-down, matching our Bitmap row order.
                biHeight: -(source.height() as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
        // SAFETY: `info` describes a valid 32bpp DIB; `bits` receives the pixels.
        let bitmap =
            unsafe { CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0) }
                .map_err(|e| {
                    // No owner exists yet if DIB allocation fails.
                    // SAFETY: `dc` was created above and has no other owner yet.
                    unsafe {
                        let _ = DeleteDC(dc);
                    }
                    Error::Platform(format!("could not allocate the overlay bitmap: {e}"))
                })?;

        if bits.is_null() {
            // SAFETY: both handles are valid and unused afterwards.
            unsafe {
                let _ = DeleteObject(HGDIOBJ(bitmap.0));
                let _ = DeleteDC(dc);
            }
            return Err(Error::Platform("the overlay bitmap has no storage".into()));
        }

        // SAFETY: `bits` addresses exactly as many bytes as the source holds.
        unsafe {
            std::ptr::copy_nonoverlapping(
                source.data().as_ptr(),
                bits.cast::<u8>(),
                source.data().len(),
            );
        }

        // SAFETY: both handles are live.
        let previous = unsafe { SelectObject(dc, HGDIOBJ(bitmap.0)) };

        Ok(Self {
            dc,
            bitmap,
            previous,
            width: source.width() as i32,
            height: source.height() as i32,
        })
    }
}

impl Drop for FrozenDesktop {
    fn drop(&mut self) {
        // SAFETY: deselect before deleting, then release both handles once.
        unsafe {
            if !self.previous.is_invalid() {
                SelectObject(self.dc, self.previous);
            }
            let _ = DeleteObject(HGDIOBJ(self.bitmap.0));
            let _ = DeleteDC(self.dc);
        }
    }
}

fn register_class() -> Result<Vec<u16>> {
    let class_name = win32::class_name("KovaScreenRegionOverlay");
    let module = ModuleHandle::current()?;
    // SAFETY: IDC_CROSS is a built-in cursor id.
    let cursor: HCURSOR = unsafe { LoadCursorW(None, IDC_CROSS) }.unwrap_or_default();

    let class = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(window_proc),
        hInstance: module.handle().into(),
        hCursor: cursor,
        lpszClassName: win32::class_ptr(&class_name),
        ..Default::default()
    };

    win32::register_class(&class, "region overlay")?;
    Ok(class_name)
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // BeginPaint can send this synchronously; do not reborrow the state.
    if msg == WM_ERASEBKGND {
        return LRESULT(1);
    }
    // The state pointer is stashed at creation and read back on every message.
    if msg == WM_NCCREATE {
        // SAFETY: for WM_NCCREATE, lparam is a CREATESTRUCTW whose
        // lpCreateParams is the pointer we passed to CreateWindowExW.
        let create = unsafe {
            &*(lparam.0 as *const windows::Win32::UI::WindowsAndMessaging::CREATESTRUCTW)
        };
        // SAFETY: storing a pointer we own for the window lifetime.
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, create.lpCreateParams as isize);
        }
        // SAFETY: default handling for the rest of WM_NCCREATE.
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }

    // SAFETY: reads back the pointer stored above; null before WM_NCCREATE.
    let state_ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut OverlayState;
    if state_ptr.is_null() {
        // SAFETY: no state yet, so nothing custom to do.
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    // SAFETY: the pointer refers to the Box owned by `select`, which outlives
    // the window, and Win32 delivers messages on one thread at a time.
    let state = unsafe { &mut *state_ptr };

    match msg {
        WM_PAINT => {
            paint(hwnd, state);
            LRESULT(0)
        }
        WM_TIMER => {
            if state.countdown_left > 0 {
                state.countdown_left -= 1;
            }
            if state.countdown_left == 0 {
                // SAFETY: `hwnd` is live.
                unsafe {
                    let _ = KillTimer(Some(hwnd), 1);
                }
            }
            invalidate(hwnd);
            LRESULT(0)
        }
        WM_LBUTTONDOWN if state.countdown_left == 0 => {
            let point = point_from_lparam(lparam);
            state.begin_drag(point);
            // Capture keeps receiving moves if the pointer leaves the window,
            // which happens at the very edge of the virtual desktop.
            // SAFETY: `hwnd` is live.
            unsafe {
                SetCapture(hwnd);
            }
            invalidate(hwnd);
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            state.move_pointer(point_from_lparam(lparam));
            if !state.dragging && state.adjusted.is_none() && state.countdown_left == 0 {
                let desktop = Point::new(
                    state.cursor.x + state.origin.x,
                    state.cursor.y + state.origin.y,
                );
                state.hover = kova_capture::window::from_point(desktop)
                    .map(|window| window.bounds.to_local(state.origin));
            }
            if state.dragging || state.magnifier || state.live || state.hover.is_some() {
                invalidate(hwnd);
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            if state.dragging {
                let completed = state.release_drag(point_from_lparam(lparam));
                // SAFETY: balances SetCapture.
                unsafe {
                    let _ = ReleaseCapture();
                }
                if completed {
                    finish(hwnd);
                } else {
                    invalidate(hwnd);
                }
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            handle_key(hwnd, state, wparam.0 as u16);
            LRESULT(0)
        }
        // Right-click is the other conventional cancel.
        WM_RBUTTONDOWN => {
            state.outcome = None;
            finish(hwnd);
            LRESULT(0)
        }
        WM_DESTROY => {
            // SAFETY: ends the loop in `run_message_loop`.
            unsafe {
                PostQuitMessage(0);
            }
            LRESULT(0)
        }
        // SAFETY: everything else gets default handling.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn invalidate(hwnd: HWND) {
    // SAFETY: `hwnd` is live; a null rect invalidates the whole window.
    unsafe {
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
}

/// A drag that clears the minimum becomes a region. Anything smaller is a
/// click on the window under the pointer, or a cancel when there is none.
fn classify_release(selection: Option<Rect>, origin: Point, cursor: Point) -> Option<PickOutcome> {
    if let Some(rect) = selection
        && rect.width >= MIN_SELECTION
        && rect.height >= MIN_SELECTION
    {
        return Some(PickOutcome::Region(Rect::new(
            rect.x + origin.x,
            rect.y + origin.y,
            rect.width,
            rect.height,
        )));
    }
    let desktop = Point::new(cursor.x + origin.x, cursor.y + origin.y);
    kova_capture::window::from_point(desktop).map(|window| PickOutcome::Window(window.id))
}

fn handle_key(hwnd: HWND, state: &mut OverlayState, key: u16) {
    if key == VK_ESCAPE.0 {
        state.outcome = None;
        finish(hwnd);
        return;
    }
    if state.countdown_left > 0 {
        return;
    }
    if key == u16::from(b'C') && !state.live {
        state.color_feedback = Some(match pixel_hex(&state.desktop, state.cursor) {
            Some(hex) => match crate::clipboard::set_text(&hex) {
                Ok(()) => format!("Copied {hex}. Keep selecting, or Esc to close."),
                Err(_) => "Could not copy color. Press C to retry.".into(),
            },
            None => "Move the pointer onto the image to copy a color.".into(),
        });
        invalidate(hwnd);
        return;
    }
    if key == VK_SPACE.0 {
        if let Some(rect) = state.last_region.filter(|rect| !rect.is_empty()) {
            state.outcome = Some(PickOutcome::Region(rect));
            finish(hwnd);
        }
        return;
    }
    if key == VK_RETURN.0 {
        if let Some(rect) = state.adjusted {
            state.outcome = Some(PickOutcome::Region(Rect::new(
                rect.x + state.origin.x,
                rect.y + state.origin.y,
                rect.width,
                rect.height,
            )));
            finish(hwnd);
            return;
        }
        let desktop = Point::new(
            state.cursor.x + state.origin.x,
            state.cursor.y + state.origin.y,
        );
        if let Some(monitor) = kova_capture::monitor::from_point(desktop) {
            state.outcome = Some(PickOutcome::Monitor(monitor.id));
            finish(hwnd);
        }
        return;
    }
    if (state.dragging || state.adjusted.is_some()) && is_arrow(key) {
        // SAFETY: GetAsyncKeyState reads keyboard state and has no pointer inputs.
        let fast = unsafe { GetAsyncKeyState(VK_SHIFT.0 as i32) } < 0;
        state.nudge_selection(key, fast);
        invalidate(hwnd);
    }
}

fn is_arrow(key: u16) -> bool {
    key == VK_LEFT.0 || key == VK_RIGHT.0 || key == VK_UP.0 || key == VK_DOWN.0
}

/// Moves `point` by one pixel, or ten while Shift is held, staying on screen.
fn nudge_point(point: Point, key: u16, fast: bool, width: i32, height: i32) -> Point {
    let step = if fast { 10 } else { 1 };
    let (dx, dy) = if key == VK_LEFT.0 {
        (-step, 0)
    } else if key == VK_RIGHT.0 {
        (step, 0)
    } else if key == VK_UP.0 {
        (0, -step)
    } else if key == VK_DOWN.0 {
        (0, step)
    } else {
        (0, 0)
    };
    let max_x = width.saturating_sub(1).max(0);
    let max_y = height.saturating_sub(1).max(0);
    Point::new(
        (point.x + dx).clamp(0, max_x),
        (point.y + dy).clamp(0, max_y),
    )
}

fn finish(hwnd: HWND) {
    // SAFETY: `hwnd` is live; this triggers WM_DESTROY, which quits the loop.
    unsafe {
        let _ = DestroyWindow(hwnd);
    }
}

/// Extracts window-local coordinates from a mouse message.
fn point_from_lparam(lparam: LPARAM) -> Point {
    // The low and high words are signed 16-bit coordinates.
    let x = (lparam.0 & 0xFFFF) as u16 as i16 as i32;
    let y = ((lparam.0 >> 16) & 0xFFFF) as u16 as i16 as i32;
    Point::new(x, y)
}

fn paint(hwnd: HWND, state: &OverlayState) {
    let mut ps = PAINTSTRUCT::default();
    // SAFETY: `ps` is a live local; BeginPaint is balanced by EndPaint below.
    let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
    if !hdc.is_invalid() {
        if state.live {
            paint_live(hdc, state);
        } else {
            present(hdc, state);
        }
    }

    // SAFETY: balances BeginPaint.
    unsafe {
        let _ = EndPaint(hwnd, &ps);
    }
}

/// Compose off-screen, then publish only the finished frame to the window DC.
fn present(hdc: HDC, state: &OverlayState) {
    draw(state.back_buffer.dc, state);

    // SAFETY: both DCs are live. The buffer covers the entire overlay; the
    // destination paint DC clips the copy to the invalidated region.
    unsafe {
        let _ = windows::Win32::Graphics::Gdi::BitBlt(
            hdc,
            0,
            0,
            state.back_buffer.width,
            state.back_buffer.height,
            Some(state.back_buffer.dc),
            0,
            0,
            SRCCOPY,
        );
    }
}

fn draw(hdc: HDC, state: &OverlayState) {
    let (w, h) = (state.frozen.width, state.frozen.height);

    // 1. The frozen desktop, at full brightness.
    // SAFETY: both DCs are live and the extent matches the frozen bitmap.
    unsafe {
        let _ = windows::Win32::Graphics::Gdi::BitBlt(
            hdc,
            0,
            0,
            w,
            h,
            Some(state.frozen.dc),
            0,
            0,
            SRCCOPY,
        );
    }

    let selection = state.selection();

    // 2. Dim everything outside the selection. With no selection yet the whole
    // screen is dimmed, which is the cue that the overlay is active.
    match selection {
        None => dim_rect(
            hdc,
            RECT {
                left: 0,
                top: 0,
                right: w,
                bottom: h,
            },
        ),
        Some(sel) => {
            let (l, t) = (sel.x, sel.y);
            let (r, b) = (sel.right(), sel.bottom());
            // Four bands around the selection, avoiding any overdraw.
            dim_rect(
                hdc,
                RECT {
                    left: 0,
                    top: 0,
                    right: w,
                    bottom: t,
                },
            );
            dim_rect(
                hdc,
                RECT {
                    left: 0,
                    top: b,
                    right: w,
                    bottom: h,
                },
            );
            dim_rect(
                hdc,
                RECT {
                    left: 0,
                    top: t,
                    right: l,
                    bottom: b,
                },
            );
            dim_rect(
                hdc,
                RECT {
                    left: r,
                    top: t,
                    right: w,
                    bottom: b,
                },
            );
        }
    }

    // 3. The selection border and the size readout.
    if let Some(sel) = selection {
        stroke_selection(hdc, sel);
        draw_readout(hdc, sel, w, h);
    } else if let Some(hover) = state.hover {
        stroke_selection(hdc, hover);
    }

    if state.magnifier {
        let text = state.color_feedback.as_deref().unwrap_or(
            "Drag a region · Click a window · Enter: display · Space: last region · C: copy color · Esc: cancel",
        );
        draw_hint(hdc, state.display_bounds(), text);
    }
    if state.magnifier {
        let panel = magnifier_panel(state.cursor, state.display_bounds(), true);
        draw_magnifier_from_dc(
            hdc,
            state.frozen.dc,
            state.cursor,
            Point::new(0, 0),
            Rect::new(0, 0, w as u32, h as u32),
            panel,
        );
        let text = pixel_hex(&state.desktop, state.cursor)
            .map(|hex| format!("{hex}   C: copy"))
            .unwrap_or_else(|| "Outside image".into());
        draw_label(
            hdc,
            Rect::new(panel.x, panel.y + MAGNIFIER, panel.width, READOUT_H as u32),
            &text,
        );
    }
}

/// Live picker: a translucent full-screen window, no desktop-sized bitmap.
fn paint_live(hdc: HDC, state: &OverlayState) {
    let (w, h) = (state.viewport_w, state.viewport_h);
    // SAFETY: the brush is deleted before returning.
    unsafe {
        let brush = CreateSolidBrush(COLORREF(0x0000_0000));
        FillRect(
            hdc,
            &RECT {
                left: 0,
                top: 0,
                right: w,
                bottom: h,
            },
            brush,
        );
        let _ = DeleteObject(HGDIOBJ(brush.0));
    }

    if state.countdown_left > 0 {
        draw_countdown(hdc, w, h, state.countdown_left);
        return;
    }

    if let Some(sel) = state.selection() {
        stroke_selection(hdc, sel);
        draw_readout(hdc, sel, w, h);
        if state.adjusted.is_some() {
            for x in [sel.x, sel.x + sel.width as i32 / 2, sel.right() - 1] {
                for y in [sel.y, sel.y + sel.height as i32 / 2, sel.bottom() - 1] {
                    if x != sel.x + sel.width as i32 / 2 || y != sel.y + sel.height as i32 / 2 {
                        stroke_selection(hdc, Rect::new(x - 3, y - 3, 7, 7));
                    }
                }
            }
        }
    } else if let Some(hover) = state.hover {
        stroke_selection(hdc, hover);
        draw_readout(hdc, hover, w, h);
    }

    let hint = if state.adjusted.is_some() {
        "Drag inside to move · Drag edges to resize · Arrows: move · Shift: 10 px · Enter: record · Esc: cancel"
    } else {
        "Drag a region · Click a window · Enter: display · Space: last region · Esc: cancel"
    };
    draw_hint(hdc, state.display_bounds(), hint);

    if state.magnifier && state.adjusted.is_none() {
        draw_magnifier_from_screen(hdc, state);
    }
}

fn draw_countdown(hdc: HDC, screen_w: i32, screen_h: i32, seconds: u32) {
    let text = format!("{seconds}");
    let wide: Vec<u16> = HSTRING::from(text.as_str()).to_vec();
    let mut rect = RECT {
        left: 0,
        top: screen_h / 2 - 48,
        right: screen_w,
        bottom: screen_h / 2 + 48,
    };
    // SAFETY: the font is restored and deleted before returning.
    unsafe {
        let font = win32::ui_font(72);
        let previous = SelectObject(hdc, HGDIOBJ(font.0));
        SetBkMode(hdc, TRANSPARENT);
        SetTextColor(hdc, COLORREF(theme::READOUT_FG));
        let mut text_buf = wide;
        DrawTextW(
            hdc,
            &mut text_buf,
            &mut rect,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
        );
        if !previous.is_invalid() {
            SelectObject(hdc, previous);
        }
        let _ = DeleteObject(HGDIOBJ(font.0));
    }
}

fn draw_hint(hdc: HDC, bounds: Rect, text: &str) {
    let width = bounds.width.min(900);
    let left = bounds.x + (bounds.width - width) as i32 / 2;
    draw_label(
        hdc,
        Rect::new(left, bounds.y + 8, width, READOUT_H as u32),
        text,
    );
}

struct PaintObject(HGDIOBJ);

impl Drop for PaintObject {
    fn drop(&mut self) {
        // SAFETY: the object is owned here and has been deselected before drop.
        unsafe {
            let _ = DeleteObject(self.0);
        }
    }
}

fn draw_label(hdc: HDC, bounds: Rect, text: &str) {
    let wide: Vec<u16> = HSTRING::from(text).to_vec();
    let mut rect = RECT {
        left: bounds.x,
        top: bounds.y,
        right: bounds.right(),
        bottom: bounds.bottom(),
    };
    // SAFETY: brush and font are released before returning.
    unsafe {
        let brush: HBRUSH = CreateSolidBrush(COLORREF(theme::READOUT_BG));
        let _brush = PaintObject(HGDIOBJ(brush.0));
        FillRect(hdc, &rect, brush);
        if text.is_empty() {
            return;
        }
        let font = win32::ui_font(14);
        let _font = PaintObject(HGDIOBJ(font.0));
        let previous = SelectObject(hdc, HGDIOBJ(font.0));
        SetBkMode(hdc, TRANSPARENT);
        SetTextColor(hdc, COLORREF(theme::READOUT_FG));
        let mut text_buf = wide;
        DrawTextW(
            hdc,
            &mut text_buf,
            &mut rect,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
        );
        if !previous.is_invalid() {
            SelectObject(hdc, previous);
        }
    }
}

const MAGNIFIER: i32 = 128;
const MAGNIFIER_SRC: i32 = 32;
const MAGNIFIER_SCALE: i32 = MAGNIFIER / MAGNIFIER_SRC;

fn magnifier_panel(cursor: Point, bounds: Rect, color: bool) -> Rect {
    const GAP: i32 = 28;
    let height = MAGNIFIER + if color { READOUT_H } else { 0 };
    let mut x = cursor.x + GAP;
    let mut y = cursor.y + GAP;
    if x + MAGNIFIER > bounds.right() {
        x = cursor.x - GAP - MAGNIFIER;
    }
    if y + height > bounds.bottom() {
        y = cursor.y - GAP - height;
    }
    Rect::new(
        x.clamp(bounds.x, (bounds.right() - MAGNIFIER).max(bounds.x)),
        y.clamp(bounds.y, (bounds.bottom() - height).max(bounds.y)),
        MAGNIFIER as u32,
        height as u32,
    )
}

/// Zooms a patch of `source`, whose origin is `(src_origin_x, src_origin_y)`
/// in the same space as `cursor`.
fn draw_magnifier_from_dc(
    hdc: HDC,
    source: HDC,
    cursor: Point,
    source_origin: Point,
    source_bounds: Rect,
    panel: Rect,
) {
    let src_x = cursor.x - MAGNIFIER_SRC / 2;
    let src_y = cursor.y - MAGNIFIER_SRC / 2;
    let area = Rect::new(src_x, src_y, MAGNIFIER_SRC as u32, MAGNIFIER_SRC as u32);
    let image = Rect::new(panel.x, panel.y, MAGNIFIER as u32, MAGNIFIER as u32);
    draw_label(hdc, image, "");
    let Some(sample) = area.intersect(&source_bounds) else {
        return;
    };
    // SAFETY: both DCs belong to the caller and outlive this blit.
    unsafe {
        let previous = SetStretchBltMode(hdc, COLORONCOLOR);
        let _ = StretchBlt(
            hdc,
            panel.x + (sample.x - src_x) * MAGNIFIER_SCALE,
            panel.y + (sample.y - src_y) * MAGNIFIER_SCALE,
            sample.width as i32 * MAGNIFIER_SCALE,
            sample.height as i32 * MAGNIFIER_SCALE,
            Some(source),
            sample.x + source_origin.x,
            sample.y + source_origin.y,
            sample.width as i32,
            sample.height as i32,
            SRCCOPY,
        );
        if previous != 0 {
            SetStretchBltMode(
                hdc,
                windows::Win32::Graphics::Gdi::STRETCH_BLT_MODE(previous),
            );
        }
    }
    stroke_selection(hdc, image);
    stroke_selection(
        hdc,
        Rect::new(
            panel.x + MAGNIFIER / 2 - 1,
            panel.y + MAGNIFIER / 2 - 1,
            (MAGNIFIER_SCALE + 2) as u32,
            (MAGNIFIER_SCALE + 2) as u32,
        ),
    );
}

struct ScreenDc(HDC);

impl Drop for ScreenDc {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: this guard owns the screen DC returned by GetDC(None).
            unsafe {
                ReleaseDC(None, self.0);
            }
        }
    }
}

fn draw_magnifier_from_screen(hdc: HDC, state: &OverlayState) {
    // SAFETY: the guard releases the screen DC on every path.
    let screen = ScreenDc(unsafe { GetDC(None) });
    if screen.0.is_invalid() {
        return;
    }
    draw_magnifier_from_dc(
        hdc,
        screen.0,
        state.cursor,
        state.origin,
        Rect::new(0, 0, state.viewport_w as u32, state.viewport_h as u32),
        magnifier_panel(state.cursor, state.display_bounds(), false),
    );
}

/// Alpha-blends black over `rect`.
fn dim_rect(hdc: HDC, rect: RECT) {
    let width = rect.right - rect.left;
    let height = rect.bottom - rect.top;
    if width <= 0 || height <= 0 {
        return;
    }

    // A 1x1 black source stretched over the region. Filled with GDI rather than
    // by writing the bitmap's pixel pointer.
    // SAFETY: creates a scratch DC, bitmap and brush, all released below.
    unsafe {
        let src_dc = CreateCompatibleDC(Some(hdc));
        if src_dc.is_invalid() {
            return;
        }
        let bitmap = CreateCompatibleBitmap(hdc, 1, 1);
        if bitmap.is_invalid() {
            let _ = DeleteDC(src_dc);
            return;
        }
        let previous = SelectObject(src_dc, HGDIOBJ(bitmap.0));
        let brush = CreateSolidBrush(COLORREF(0));
        if !brush.is_invalid() {
            FillRect(
                src_dc,
                &RECT {
                    left: 0,
                    top: 0,
                    right: 1,
                    bottom: 1,
                },
                brush,
            );
            let _ = DeleteObject(HGDIOBJ(brush.0));
        }

        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: theme::DIM_ALPHA,
            AlphaFormat: 0,
        };
        let _ = AlphaBlend(
            hdc, rect.left, rect.top, width, height, src_dc, 0, 0, 1, 1, blend,
        );

        if !previous.is_invalid() {
            SelectObject(src_dc, previous);
        }
        let _ = DeleteObject(HGDIOBJ(bitmap.0));
        let _ = DeleteDC(src_dc);
        // Deleted GDI objects can stay in the process count until the queue
        // is flushed. Flush here so a tight repaint loop does not look like a leak.
        let _ = GdiFlush();
    }
}

fn stroke_selection(hdc: HDC, sel: Rect) {
    // SAFETY: pen and brush are created, selected, then restored and deleted.
    unsafe {
        let pen = CreatePen(PS_SOLID, 1, COLORREF(theme::BORDER));
        let previous_pen = SelectObject(hdc, HGDIOBJ(pen.0));
        // A null brush keeps the interior (the bright selection) untouched.
        let previous_brush = SelectObject(
            hdc,
            windows::Win32::Graphics::Gdi::GetStockObject(
                windows::Win32::Graphics::Gdi::NULL_BRUSH,
            ),
        );

        let _ = Rectangle(hdc, sel.x, sel.y, sel.right(), sel.bottom());

        if !previous_brush.is_invalid() {
            SelectObject(hdc, previous_brush);
        }
        if !previous_pen.is_invalid() {
            SelectObject(hdc, previous_pen);
        }
        let _ = DeleteObject(HGDIOBJ(pen.0));
    }
}

/// Draws the `1920 x 1080` pill near the selection.
///
/// Placed below the selection normally, above it when there is no room, and
/// always kept inside the desktop so it cannot be drawn off-screen.
fn draw_readout(hdc: HDC, sel: Rect, screen_w: i32, screen_h: i32) {
    let text = format!("{} x {}", sel.width, sel.height);
    let wide: Vec<u16> = HSTRING::from(text.as_str()).to_vec();

    let mut left = sel.x;
    let mut top = sel.bottom() + 8;
    if top + READOUT_H > screen_h {
        top = sel.y - READOUT_H - 8;
    }
    top = top.clamp(0, (screen_h - READOUT_H).max(0));
    left = left.clamp(0, (screen_w - READOUT_W).max(0));

    let mut rect = RECT {
        left,
        top,
        right: left + READOUT_W,
        bottom: top + READOUT_H,
    };

    // SAFETY: every GDI object created here is restored and deleted below.
    unsafe {
        let brush: HBRUSH = CreateSolidBrush(COLORREF(theme::READOUT_BG));
        FillRect(hdc, &rect, brush);
        let _ = DeleteObject(HGDIOBJ(brush.0));

        let font = win32::ui_font(15);
        let previous_font = SelectObject(hdc, HGDIOBJ(font.0));

        SetBkMode(hdc, TRANSPARENT);
        SetTextColor(hdc, COLORREF(theme::READOUT_FG));
        let mut text_buf = wide.clone();
        DrawTextW(
            hdc,
            &mut text_buf,
            &mut rect,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
        );

        if !previous_font.is_invalid() {
            SelectObject(hdc, previous_font);
        }
        let _ = DeleteObject(HGDIOBJ(font.0));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kova_screen_core::PixelFormat;

    struct TestOverlay {
        hwnd: HWND,
        state: Box<OverlayState>,
    }

    impl TestOverlay {
        fn new(live: bool) -> Self {
            let mut state = Box::new(
                OverlayState::new(Rect::new(-100, -50, 320, 240), desktop(320, 240)).unwrap(),
            );
            state.live = live;
            let class = register_class().unwrap();
            let module = ModuleHandle::current().unwrap();
            // SAFETY: the boxed state outlives the hidden window and this test's messages.
            let hwnd = unsafe {
                CreateWindowExW(
                    WS_EX_TOOLWINDOW,
                    PCWSTR(class.as_ptr()),
                    windows_core::w!("Selector test"),
                    WS_POPUP,
                    0,
                    0,
                    320,
                    240,
                    None,
                    None,
                    Some(module.handle().into()),
                    Some(std::ptr::from_mut(state.as_mut()).cast()),
                )
            }
            .unwrap();
            Self { hwnd, state }
        }

        fn mouse(&mut self, message: u32, x: i32, y: i32) {
            let point = LPARAM((((y as u16 as u32) << 16) | x as u16 as u32) as isize);
            // SAFETY: this test owns the window; the message carries only coordinates.
            unsafe {
                windows::Win32::UI::WindowsAndMessaging::SendMessageW(
                    self.hwnd,
                    message,
                    None,
                    Some(point),
                );
            }
        }

        fn key(&mut self, key: u16) {
            // SAFETY: this test owns the window; the message carries a virtual-key code.
            unsafe {
                windows::Win32::UI::WindowsAndMessaging::SendMessageW(
                    self.hwnd,
                    WM_KEYDOWN,
                    Some(WPARAM(key as usize)),
                    None,
                );
            }
        }
    }

    impl Drop for TestOverlay {
        fn drop(&mut self) {
            use windows::Win32::UI::WindowsAndMessaging::{PM_REMOVE, PeekMessageW, WM_QUIT};
            // SAFETY: the state still lives here; consume only this window's thread-local quit message.
            unsafe {
                let _ = DestroyWindow(self.hwnd);
                let _ = PeekMessageW(&mut MSG::default(), None, WM_QUIT, WM_QUIT, PM_REMOVE);
            }
        }
    }

    #[test]
    fn native_recording_messages_adjust_then_enter_confirms_in_desktop_pixels() {
        let mut overlay = TestOverlay::new(true);
        overlay.mouse(WM_LBUTTONDOWN, 20, 30);
        overlay.mouse(WM_MOUSEMOVE, 80, 90);
        overlay.mouse(WM_LBUTTONUP, 80, 90);
        assert!(overlay.state.outcome.is_none());
        overlay.mouse(WM_LBUTTONDOWN, 50, 60);
        overlay.mouse(WM_LBUTTONUP, 60, 70);
        overlay.key(VK_RETURN.0);
        assert!(
            matches!(overlay.state.outcome, Some(PickOutcome::Region(rect)) if rect == Rect::new(-70, -10, 60, 60))
        );
    }

    #[test]
    fn native_pending_selection_cancels_and_countdown_rejects_drags() {
        for key_cancel in [false, true] {
            let mut overlay = TestOverlay::new(true);
            overlay.state.countdown_left = 1;
            overlay.mouse(WM_LBUTTONDOWN, 20, 30);
            overlay.mouse(WM_LBUTTONUP, 80, 90);
            assert!(overlay.state.selection().is_none());
            overlay.state.countdown_left = 0;
            overlay.mouse(WM_LBUTTONDOWN, 20, 30);
            overlay.mouse(WM_LBUTTONUP, 80, 90);
            if key_cancel {
                overlay.key(VK_ESCAPE.0);
            } else {
                overlay.mouse(WM_RBUTTONDOWN, 0, 0);
            }
            assert!(overlay.state.outcome.is_none());
            assert!(
                // SAFETY: IsWindow accepts a destroyed handle and checks its liveness.
                !unsafe { windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(overlay.hwnd)) }
                    .as_bool()
            );
        }
    }

    #[test]
    fn native_color_copy_keeps_selector_open_and_publishes_the_frozen_pixel() {
        use windows::Win32::System::DataExchange::{GetClipboardData, OpenClipboard};
        use windows::Win32::System::Memory::{GlobalLock, GlobalUnlock};
        use windows::Win32::System::Ole::CF_UNICODETEXT;
        let _lock = crate::clipboard::CLIPBOARD_TEST_LOCK.lock();
        let mut overlay = TestOverlay::new(false);
        overlay.mouse(WM_MOUSEMOVE, 18, 52);
        overlay.key(u16::from(b'C'));
        assert_eq!(
            overlay.state.color_feedback.as_deref(),
            Some("Copied #5A3412. Keep selecting, or Esc to close.")
        );
        assert!(overlay.state.outcome.is_none());
        // SAFETY: the live window belongs to this thread, and clipboard access is serialized above.
        unsafe {
            assert!(
                windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(overlay.hwnd)).as_bool()
            );
            OpenClipboard(Some(overlay.hwnd)).unwrap();
            let clipboard = TestClipboard;
            let handle = GetClipboardData(CF_UNICODETEXT.0 as u32).unwrap();
            let memory = windows::Win32::Foundation::HGLOBAL(handle.0);
            let ptr = GlobalLock(memory).cast::<u16>();
            assert!(!ptr.is_null());
            let copied = std::slice::from_raw_parts(ptr, 8).to_vec();
            let _ = GlobalUnlock(memory);
            drop(clipboard);
            assert_eq!(copied, "#5A3412\0".encode_utf16().collect::<Vec<_>>());
        }
    }

    struct TestClipboard;

    impl Drop for TestClipboard {
        fn drop(&mut self) {
            // SAFETY: constructed only after this thread successfully opens the clipboard.
            unsafe {
                let _ = windows::Win32::System::DataExchange::CloseClipboard();
            }
        }
    }

    #[test]
    fn native_color_copy_reports_a_locked_clipboard_without_closing_the_selector() {
        use std::sync::mpsc;
        use windows::Win32::System::DataExchange::OpenClipboard;
        let _lock = crate::clipboard::CLIPBOARD_TEST_LOCK.lock();
        let mut overlay = TestOverlay::new(false);
        let (holding_tx, holding_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let holder = std::thread::spawn(move || {
            let owner = TestOverlay::new(false);
            // SAFETY: the owner window stays live until after this thread closes the clipboard.
            let opened = unsafe { OpenClipboard(Some(owner.hwnd)) }.is_ok();
            let guard = if opened { Some(TestClipboard) } else { None };
            holding_tx.send(opened).unwrap();
            if guard.is_some() {
                let _ = release_rx.recv();
            }
        });
        assert!(holding_rx.recv().unwrap());
        overlay.key(u16::from(b'C'));
        drop(release_tx);
        holder.join().unwrap();
        assert_eq!(
            overlay.state.color_feedback.as_deref(),
            Some("Could not copy color. Press C to retry.")
        );
        assert!(overlay.state.outcome.is_none());
        assert!(
            // SAFETY: IsWindow reads the liveness of this test's handle.
            unsafe { windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(overlay.hwnd)) }
                .as_bool()
        );
    }

    fn desktop(width: u32, height: u32) -> Bitmap {
        let mut data = Vec::new();
        for y in 0..height {
            for x in 0..width {
                data.extend_from_slice(&[(x % 256) as u8, (y % 256) as u8, 90, 255]);
            }
        }
        Bitmap::from_raw(width, height, PixelFormat::Bgra8, data).unwrap()
    }

    #[test]
    fn mouse_coordinates_decode_including_negative_values() {
        // Positive coordinates.
        let p = point_from_lparam(LPARAM(((300i32 << 16) | 200i32) as isize));
        assert_eq!(p, Point::new(200, 300));

        // A monitor left of the primary produces negative window-local values,
        // which must sign-extend rather than becoming ~65000.
        let packed = (((-50i32 as u16 as i32) << 16) | (-20i32 as u16 as i32)) as isize;
        assert_eq!(point_from_lparam(LPARAM(packed)), Point::new(-20, -50));
    }

    #[test]
    fn selection_normalises_a_drag_in_any_direction() {
        let mut state = OverlayState::new(Rect::new(0, 0, 100, 100), desktop(100, 100)).unwrap();
        state.anchor = Some(Point::new(80, 60));
        state.cursor = Point::new(20, 10);
        assert_eq!(state.selection(), Some(Rect::new(20, 10, 60, 50)));
    }

    #[test]
    fn there_is_no_selection_before_a_drag_begins() {
        let state = OverlayState::new(Rect::new(0, 0, 100, 100), desktop(100, 100)).unwrap();
        assert_eq!(state.selection(), None);
    }

    #[test]
    fn a_zero_area_drag_yields_no_selection() {
        let mut state = OverlayState::new(Rect::new(0, 0, 100, 100), desktop(100, 100)).unwrap();
        state.anchor = Some(Point::new(40, 40));
        state.cursor = Point::new(40, 40);
        assert_eq!(state.selection(), None);
    }

    #[test]
    fn screenshots_finish_on_release_but_recordings_wait_for_confirmation() {
        for live in [false, true] {
            let mut state =
                OverlayState::new(Rect::new(-100, -50, 100, 100), desktop(100, 100)).unwrap();
            state.live = live;
            state.begin_drag(Point::new(10, 20));
            assert_eq!(state.release_drag(Point::new(60, 80)), !live);
            if live {
                assert_eq!(state.adjusted, Some(Rect::new(10, 20, 50, 60)));
                assert!(state.outcome.is_none());
                state.move_pointer(Point::new(99, 99));
                assert_eq!(state.selection(), Some(Rect::new(10, 20, 50, 60)));
            } else {
                assert!(
                    matches!(state.outcome, Some(PickOutcome::Region(rect)) if rect == Rect::new(-90, -30, 50, 60))
                );
            }
        }
    }

    #[test]
    fn recording_drag_can_move_resize_and_replace_the_pending_region() {
        let mut state = OverlayState::new(Rect::new(0, 0, 200, 150), desktop(200, 150)).unwrap();
        state.live = true;
        state.begin_drag(Point::new(20, 30));
        assert!(!state.release_drag(Point::new(80, 90)));
        state.begin_drag(Point::new(50, 60));
        assert!(!state.release_drag(Point::new(60, 70)));
        assert_eq!(state.adjusted, Some(Rect::new(30, 40, 60, 60)));
        state.begin_drag(Point::new(90, 100));
        assert!(!state.release_drag(Point::new(120, 120)));
        assert_eq!(state.adjusted, Some(Rect::new(30, 40, 90, 80)));
        state.begin_drag(Point::new(160, 10));
        assert!(!state.release_drag(Point::new(190, 30)));
        assert_eq!(state.adjusted, Some(Rect::new(160, 10, 30, 20)));
    }

    #[test]
    fn dragging_outside_and_keyboard_nudges_keep_the_final_region_in_bounds() {
        let mut state = OverlayState::new(Rect::new(0, 0, 100, 100), desktop(100, 100)).unwrap();
        state.begin_drag(Point::new(10, 20));
        state.move_pointer(Point::new(60, 70));
        state.nudge_selection(VK_RIGHT.0, true);
        assert!(state.release_drag(Point::new(60, 70)));
        assert!(
            matches!(state.outcome, Some(PickOutcome::Region(rect)) if rect == Rect::new(10, 20, 60, 50))
        );
        state.begin_drag(Point::new(10, 20));
        assert!(state.release_drag(Point::new(130, -20)));
        assert!(
            matches!(state.outcome, Some(PickOutcome::Region(rect)) if rect == Rect::new(10, 0, 90, 20))
        );
    }

    #[test]
    fn keyboard_movement_of_a_pending_region_does_not_depend_on_pointer_position() {
        let mut state = OverlayState::new(Rect::new(0, 0, 100, 100), desktop(100, 100)).unwrap();
        state.live = true;
        state.begin_drag(Point::new(20, 30));
        state.release_drag(Point::new(60, 80));
        state.move_pointer(Point::new(0, 0));
        state.nudge_selection(VK_LEFT.0, true);
        state.nudge_selection(VK_DOWN.0, false);
        assert_eq!(state.adjusted, Some(Rect::new(10, 31, 40, 50)));
    }

    #[test]
    fn magnifier_and_color_readout_stay_on_the_pointer_display() {
        let bounds = Rect::new(1920, 300, 1280, 1024);
        for cursor in [
            Point::new(1920, 300),
            Point::new(3199, 300),
            Point::new(1920, 1323),
            Point::new(3199, 1323),
        ] {
            let panel = magnifier_panel(cursor, bounds, true);
            assert!(panel.x >= bounds.x && panel.y >= bounds.y);
            assert!(panel.right() <= bounds.right() && panel.bottom() <= bounds.bottom());
        }
    }

    #[test]
    fn magnifier_preserves_the_sampled_pixel_at_all_bitmap_corners() {
        use windows::Win32::Graphics::Gdi::GetPixel;
        let bitmap = desktop(320, 240);
        let source = FrozenDesktop::new(&bitmap).unwrap();
        let output = FrozenDesktop::new(&bitmap).unwrap();
        let bounds = Rect::new(0, 0, 320, 240);
        for cursor in [
            Point::new(0, 0),
            Point::new(319, 0),
            Point::new(0, 239),
            Point::new(319, 239),
        ] {
            let panel = magnifier_panel(cursor, bounds, true);
            draw_magnifier_from_dc(
                output.dc,
                source.dc,
                cursor,
                Point::new(0, 0),
                bounds,
                panel,
            );
            // SAFETY: both DCs are owned by this test; GetPixel synchronizes the blit.
            unsafe {
                assert_eq!(
                    GetPixel(output.dc, panel.x + 65, panel.y + 65),
                    GetPixel(source.dc, cursor.x, cursor.y)
                );
            }
        }
    }

    #[test]
    fn the_frozen_desktop_can_be_built_and_released() {
        // Exercises the DIB and DC lifecycle that the overlay depends on.
        for _ in 0..20 {
            let frozen = FrozenDesktop::new(&desktop(320, 240)).expect("frozen desktop");
            assert_eq!((frozen.width, frozen.height), (320, 240));
        }
    }

    #[test]
    fn repaint_keeps_the_outside_dim_and_restores_previous_selections() {
        use windows::Win32::Graphics::Gdi::GetPixel;

        let mut state = OverlayState::new(Rect::new(0, 0, 320, 240), desktop(320, 240)).unwrap();
        let output = FrozenDesktop::new(&desktop(320, 240)).unwrap();
        // GetPixel synchronises GDI drawing before inspecting the destination.
        // SAFETY: callers pass a live memory DC owned by this test.
        let pixel = |dc, x, y| unsafe { GetPixel(dc, x, y) };
        let original = pixel(state.frozen.dc, 30, 30);
        present(output.dc, &state);
        let dimmed = pixel(output.dc, 30, 30);
        assert_ne!(dimmed, original);
        let outside = pixel(output.dc, 280, 200);

        state.anchor = Some(Point::new(10, 10));
        state.cursor = Point::new(100, 100);
        for _ in 0..5 {
            present(output.dc, &state);
            assert_eq!(pixel(output.dc, 30, 30), original);
            assert_eq!(pixel(output.dc, 280, 200), outside);
        }

        state.anchor = Some(Point::new(150, 10));
        state.cursor = Point::new(250, 100);
        present(output.dc, &state);
        assert_eq!(pixel(output.dc, 30, 30), dimmed);
        assert_eq!(pixel(output.dc, 280, 200), outside);
        assert_eq!(pixel(state.frozen.dc, 30, 30), original);
        assert_eq!(pixel(output.dc, 200, 30), pixel(state.frozen.dc, 200, 30));
    }

    #[test]
    fn repeated_composition_releases_all_gdi_objects() {
        use windows::Win32::System::Threading::{
            GR_GDIOBJECTS, GetCurrentProcess, GetGuiResources,
        };
        let cycle = || {
            let state = OverlayState::new(Rect::new(0, 0, 320, 240), desktop(320, 240)).unwrap();
            let output = FrozenDesktop::new(&desktop(320, 240)).unwrap();
            present(output.dc, &state);
        };
        cycle();
        // SAFETY: queries a count for the current-process pseudo handle.
        let count = || unsafe { GetGuiResources(GetCurrentProcess(), GR_GDIOBJECTS) };
        let before = count();
        for _ in 0..100 {
            cycle();
        }
        assert_eq!(count(), before, "overlay DCs or bitmaps leaked");
    }

    #[test]
    fn selection_maps_back_to_desktop_coordinates() {
        // A window on a monitor at (-1920, 0): a local (10, 20) selection must
        // become (-1910, 20) on the virtual desktop.
        let origin = Point::new(-1920, 0);
        let local = Rect::new(10, 20, 100, 50);
        let global = Rect::new(
            local.x + origin.x,
            local.y + origin.y,
            local.width,
            local.height,
        );
        assert_eq!(global, Rect::new(-1910, 20, 100, 50));
        // And the inverse must recover the crop rectangle exactly.
        assert_eq!(global.to_local(origin), local);
    }

    #[test]
    fn cropping_the_frozen_capture_yields_the_selected_pixels() {
        // The end-to-end invariant: what is selected is cropped from the same
        // frozen frame, never re-captured.
        let bmp = desktop(64, 64);
        let selection = Rect::new(16, 8, 32, 16);
        let cropped = bmp.crop(selection).unwrap();
        assert_eq!(cropped.width(), 32);
        assert_eq!(cropped.height(), 16);
        // Top-left of the crop must equal the source pixel at (16, 8).
        let src_index = (8 * 64 + 16) * 4;
        assert_eq!(&cropped.data()[..4], &bmp.data()[src_index..src_index + 4]);
    }

    #[test]
    fn the_minimum_selection_rejects_a_stray_click() {
        // A 1x1 or 2x2 drag is a click, not a selection.
        let rect = Rect::from_corners(Point::new(10, 10), Point::new(11, 11));
        assert!(rect.width < MIN_SELECTION || rect.height < MIN_SELECTION);
        let origin = Point::new(0, 0);
        let dragged = classify_release(Some(Rect::new(4, 4, 20, 12)), origin, Point::new(4, 4));
        assert!(matches!(dragged, Some(PickOutcome::Region(_))));
    }

    #[test]
    fn a_drag_is_translated_into_desktop_coordinates() {
        let origin = Point::new(-1920, 0);
        let outcome = classify_release(Some(Rect::new(10, 20, 30, 40)), origin, Point::new(0, 0));
        assert!(matches!(
            outcome,
            Some(PickOutcome::Region(rect)) if rect == Rect::new(-1910, 20, 30, 40)
        ));
    }

    #[test]
    fn arrow_keys_nudge_by_one_pixel_and_stay_on_screen() {
        let start = Point::new(0, 5);
        assert_eq!(
            nudge_point(start, VK_LEFT.0, false, 100, 100),
            Point::new(0, 5)
        );
        assert_eq!(
            nudge_point(start, VK_RIGHT.0, true, 100, 100),
            Point::new(10, 5)
        );
        assert_eq!(nudge_point(Point::new(95, 0), VK_DOWN.0, true, 100, 8).y, 7);
    }

    #[test]
    fn the_window_class_registers_and_tolerates_re_registration() {
        // The overlay opens many times per session; the second registration
        // must not be treated as a failure.
        register_class().expect("first registration");
        register_class().expect("re-registration must be tolerated");
    }
}
