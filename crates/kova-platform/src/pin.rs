//! Pinned screenshots stay above other windows and keep their original pixels.

use std::cell::Cell;
use std::time::Duration;

use kova_screen_core::{Bitmap, Error, PixelFormat, Rect, Result};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BeginPaint, DC_BRUSH, DIB_RGB_COLORS, DT_END_ELLIPSIS,
    DT_SINGLELINE, DT_VCENTER, DeleteObject, DrawTextW, EndPaint, FillRect, GetStockObject,
    HALFTONE, HBRUSH, HFONT, HGDIOBJ, InvalidateRect, PAINTSTRUCT, SRCCOPY, ScreenToClient,
    SelectObject, SetBkMode, SetBrushOrgEx, SetDCBrushColor, SetStretchBltMode, SetTextColor,
    StretchDIBits, TRANSPARENT,
};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_C, VK_CONTROL, VK_ESCAPE};
use windows::Win32::UI::WindowsAndMessaging::{
    CREATESTRUCTW, CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow,
    DispatchMessageW, GWLP_USERDATA, GetClientRect, GetDlgItem, GetMessageW, GetWindowLongPtrW,
    HMENU, HTCAPTION, HTCLIENT, IDC_ARROW, IsDialogMessageW, LoadCursorW, MB_ICONERROR, MB_OK, MSG,
    MessageBoxW, PostQuitMessage, SW_SHOW, SWP_NOACTIVATE, SWP_NOZORDER, SendMessageW,
    SetWindowLongPtrW, SetWindowPos, ShowWindow, TranslateMessage, WINDOW_EX_STYLE, WM_CLOSE,
    WM_COMMAND, WM_DESTROY, WM_DPICHANGED, WM_ERASEBKGND, WM_KEYDOWN, WM_NCCREATE, WM_NCHITTEST,
    WM_PAINT, WM_SETFONT, WM_SIZE, WNDCLASSEXW, WS_CHILD, WS_CLIPCHILDREN, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP, WS_TABSTOP, WS_VISIBLE,
};
use windows_core::{HSTRING, w};

use crate::win32::{self, ModuleHandle};

const COPY_ID: usize = 1;
const CLOSE_ID: usize = 2;
const HEADER_HEIGHT: i32 = 36;
const MIN_WIDTH: i32 = 280;

/// Opens a reference window. The window thread owns all resources until closed.
pub fn show(mut bitmap: Bitmap, png: Vec<u8>) -> Result<()> {
    if png.is_empty() {
        return Err(Error::Platform(
            "the pinned screenshot has no PNG image".into(),
        ));
    }
    bitmap.convert_to(PixelFormat::Bgra8);
    let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name("kova-pinned-screenshot".into())
        .spawn(move || match PinWindow::create(bitmap, png) {
            Ok(window) => {
                if ready_tx.send(Ok(())).is_ok() {
                    window.run();
                }
            }
            Err(err) => {
                let _ = ready_tx.send(Err(err));
            }
        })
        .map_err(|err| Error::Platform(format!("could not start the pinned window: {err}")))?;
    ready_rx
        .recv_timeout(Duration::from_secs(5))
        .map_err(|_| Error::Platform("the pinned screenshot did not appear in time".into()))?
}

struct DpiContext(DPI_AWARENESS_CONTEXT);

impl Drop for DpiContext {
    fn drop(&mut self) {
        // SAFETY: restores this thread's borrowed DPI context before it exits.
        unsafe { SetThreadDpiAwarenessContext(self.0) };
    }
}

struct PinState {
    bitmap: Bitmap,
    png: Vec<u8>,
    dpi: Cell<u32>,
    font: Cell<HFONT>,
    closed: Cell<bool>,
    copied: Cell<bool>,
}

impl Drop for PinState {
    fn drop(&mut self) {
        // SAFETY: the window and its children are gone; no DC selects our font.
        unsafe {
            let _ = DeleteObject(HGDIOBJ(self.font.get().0));
        }
    }
}

struct PinWindow {
    hwnd: HWND,
    state: Box<PinState>,
    _dpi: DpiContext,
}

impl PinWindow {
    fn create(bitmap: Bitmap, png: Vec<u8>) -> Result<Self> {
        // SAFETY: changes only the calling window thread; the guard restores it.
        let previous =
            unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        if previous.0.is_null() {
            return Err(Error::Platform(
                "could not set pinned-window DPI awareness".into(),
            ));
        }
        let dpi_context = DpiContext(previous);
        let monitor = kova_capture::monitor::from_cursor()
            .or_else(kova_capture::monitor::primary)
            .ok_or_else(|| Error::Platform("no display is available for the screenshot".into()))?;
        let bounds = initial_bounds(
            bitmap.width(),
            bitmap.height(),
            monitor.work_area,
            monitor.dpi,
        );
        let state = Box::new(PinState {
            bitmap,
            png,
            dpi: Cell::new(monitor.dpi),
            font: Cell::new(win32::ui_font(-scaled(13, monitor.dpi))),
            closed: Cell::new(false),
            copied: Cell::new(false),
        });
        let class_name = win32::class_name("KovaScreenPinnedScreenshot");
        let module = ModuleHandle::current()?;
        let class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(window_proc),
            hInstance: module.handle().into(),
            // SAFETY: the cursor is borrowed from the system for the class lifetime.
            hCursor: unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default(),
            lpszClassName: win32::class_ptr(&class_name),
            ..Default::default()
        };
        win32::register_class(&class, "pinned screenshot")?;
        // SAFETY: the registered class borrows the boxed state until Drop destroys its window.
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                win32::class_ptr(&class_name),
                w!("Kova Screen - Pinned screenshot"),
                WS_POPUP | WS_CLIPCHILDREN,
                bounds.x,
                bounds.y,
                bounds.width as i32,
                bounds.height as i32,
                None,
                None,
                Some(module.handle().into()),
                Some(std::ptr::from_ref(state.as_ref()).cast()),
            )
        }
        .map_err(|err| Error::Platform(format!("could not open the pinned screenshot: {err}")))?;
        let window = Self {
            hwnd,
            state,
            _dpi: dpi_context,
        };
        for (id, title) in [(COPY_ID, w!("&Copy")), (CLOSE_ID, w!("&Close"))] {
            // SAFETY: native child buttons are owned and destroyed by our parent window.
            unsafe {
                CreateWindowExW(
                    WINDOW_EX_STYLE::default(),
                    w!("BUTTON"),
                    title,
                    WS_CHILD | WS_VISIBLE | WS_TABSTOP,
                    0,
                    0,
                    1,
                    1,
                    Some(hwnd),
                    Some(HMENU(id as *mut _)),
                    Some(module.handle().into()),
                    None,
                )
            }
            .map_err(|err| Error::Platform(format!("could not create the pin controls: {err}")))?;
        }
        layout_controls(hwnd, &window.state);
        // SAFETY: the window and all controls are ready and owned by this thread.
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOW);
        }
        Ok(window)
    }

    fn run(&self) {
        let mut message = MSG::default();
        loop {
            // SAFETY: this thread owns the window; GetMessage fills a live local.
            if unsafe { GetMessageW(&mut message, None, 0, 0) }.0 <= 0 {
                break;
            }
            if message.message == WM_KEYDOWN {
                if message.wParam.0 == VK_ESCAPE.0 as usize {
                    // SAFETY: sends a normal close request to our live window.
                    unsafe {
                        SendMessageW(self.hwnd, WM_CLOSE, None, None);
                    }
                    continue;
                }
                // SAFETY: reads the current thread's keyboard state.
                let control_down = unsafe { GetKeyState(VK_CONTROL.0 as i32) } < 0;
                if message.wParam.0 == VK_C.0 as usize && control_down {
                    copy_image(self.hwnd, &self.state);
                    continue;
                }
            }
            // SAFETY: native dialog navigation handles Tab and button mnemonics.
            if unsafe { IsDialogMessageW(self.hwnd, &message) }.as_bool() {
                continue;
            }
            // SAFETY: the message came from this thread's queue.
            unsafe {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
    }
}

impl Drop for PinWindow {
    fn drop(&mut self) {
        if !self.state.closed.get() {
            // SAFETY: our creating thread destroys the window before its boxed state and font.
            unsafe {
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

fn scaled(value: i32, dpi: u32) -> i32 {
    (value * dpi as i32 + 48) / 96
}

fn fit_image(width: u32, height: u32, available_width: i32, available_height: i32) -> (i32, i32) {
    let scale = (available_width.max(1) as f64 / width as f64)
        .min(available_height.max(1) as f64 / height as f64)
        .min(1.0);
    (
        (width as f64 * scale).round().max(1.0) as i32,
        (height as f64 * scale).round().max(1.0) as i32,
    )
}

fn initial_bounds(width: u32, height: u32, work: Rect, dpi: u32) -> Rect {
    let margin = scaled(24, dpi);
    let header = scaled(HEADER_HEIGHT, dpi);
    let max_width = (work.width as i32 - margin * 2).max(1);
    let max_height = (work.height as i32 - margin * 2).max(header + 1);
    let (image_width, image_height) = fit_image(width, height, max_width, max_height - header);
    let window_width = image_width.max(scaled(MIN_WIDTH, dpi)).min(max_width);
    let window_height = image_height + header;
    Rect::new(
        work.x + (work.width as i32 - window_width) / 2,
        work.y + (work.height as i32 - window_height) / 2,
        window_width as u32,
        window_height as u32,
    )
}

fn layout_controls(hwnd: HWND, state: &PinState) {
    let mut client = RECT::default();
    let dpi = state.dpi.get();
    let gap = scaled(4, dpi);
    let button_width = scaled(58, dpi);
    let height = scaled(HEADER_HEIGHT, dpi) - gap * 2;
    // SAFETY: all queried handles are this window or native children it owns.
    unsafe {
        if GetClientRect(hwnd, &mut client).is_err() {
            return;
        }
        for (id, offset) in [(COPY_ID, 2), (CLOSE_ID, 1)] {
            if let Ok(button) = GetDlgItem(Some(hwnd), id as i32) {
                let _ = SetWindowPos(
                    button,
                    None,
                    client.right - offset * (button_width + gap),
                    gap,
                    button_width,
                    height,
                    SWP_NOACTIVATE | SWP_NOZORDER,
                );
                SendMessageW(
                    button,
                    WM_SETFONT,
                    Some(WPARAM(state.font.get().0 as usize)),
                    Some(LPARAM(1)),
                );
            }
        }
    }
}

fn copy_image(hwnd: HWND, state: &PinState) {
    match crate::clipboard::set_image(&state.bitmap, &state.png) {
        Ok(()) => {
            state.copied.set(true);
            // SAFETY: invalidates our live window so the copy status is visible.
            unsafe {
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
        }
        Err(err) => {
            // SAFETY: both strings outlive the modal call; the parent is our live window.
            unsafe {
                MessageBoxW(
                    Some(hwnd),
                    &HSTRING::from(err.to_string()),
                    w!("Could not copy screenshot"),
                    MB_OK | MB_ICONERROR,
                );
            }
        }
    }
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_NCCREATE {
        // SAFETY: Win32 supplies CREATESTRUCTW for WM_NCCREATE; the Box outlives the window.
        unsafe {
            let create = &*(lparam.0 as *const CREATESTRUCTW);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, create.lpCreateParams as isize);
        }
    }
    // SAFETY: reads the state pointer installed during WM_NCCREATE.
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const PinState;
    if ptr.is_null() {
        // SAFETY: default handling before the window has received its state.
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    // SAFETY: PinWindow keeps the Box alive through DestroyWindow and never mutably borrows it.
    let state = unsafe { &*ptr };
    match msg {
        WM_NCHITTEST => {
            let mut point = POINT {
                x: (lparam.0 & 0xffff) as u16 as i16 as i32,
                y: ((lparam.0 >> 16) & 0xffff) as u16 as i16 as i32,
            };
            let mut client = RECT::default();
            // SAFETY: both output structs are live locals; hwnd is this window.
            unsafe {
                let _ = ScreenToClient(hwnd, &mut point);
                let _ = GetClientRect(hwnd, &mut client);
            }
            let controls = point.y < scaled(HEADER_HEIGHT, state.dpi.get())
                && point.x >= client.right - scaled(124, state.dpi.get());
            LRESULT(if controls { HTCLIENT } else { HTCAPTION } as isize)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            paint(hwnd, state);
            LRESULT(0)
        }
        WM_SIZE => {
            layout_controls(hwnd, state);
            LRESULT(0)
        }
        WM_COMMAND => {
            match wparam.0 & 0xffff {
                COPY_ID => copy_image(hwnd, state),
                CLOSE_ID => {
                    // SAFETY: our creating thread closes its own window.
                    unsafe {
                        let _ = DestroyWindow(hwnd);
                    }
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_DPICHANGED => {
            let dpi = (wparam.0 & 0xffff) as u32;
            state.dpi.set(dpi);
            let old_font = state.font.replace(win32::ui_font(-scaled(13, dpi)));
            // SAFETY: Win32 supplies this RECT for WM_DPICHANGED; no paint is active.
            unsafe {
                let suggested = &*(lparam.0 as *const RECT);
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    suggested.left,
                    suggested.top,
                    suggested.right - suggested.left,
                    suggested.bottom - suggested.top,
                    SWP_NOACTIVATE | SWP_NOZORDER,
                );
            }
            layout_controls(hwnd, state);
            // SAFETY: all controls now select the new font; the old font is exclusively ours.
            unsafe {
                let _ = DeleteObject(HGDIOBJ(old_font.0));
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            state.closed.set(true);
            // SAFETY: ends only this pinned window's dedicated message loop.
            unsafe {
                PostQuitMessage(0);
            }
            LRESULT(0)
        }
        // SAFETY: standard handling includes Alt+F4 and WM_CLOSE destruction.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

struct PaintGuard {
    hwnd: HWND,
    ps: PAINTSTRUCT,
}

impl Drop for PaintGuard {
    fn drop(&mut self) {
        // SAFETY: releases the paint DC acquired for this window on this thread.
        unsafe {
            let _ = EndPaint(self.hwnd, &self.ps);
        }
    }
}

fn paint(hwnd: HWND, state: &PinState) {
    let mut paint = PaintGuard {
        hwnd,
        ps: PAINTSTRUCT::default(),
    };
    let mut client = RECT::default();
    let dpi = state.dpi.get();
    let header = scaled(HEADER_HEIGHT, dpi);
    // SAFETY: PaintGuard balances BeginPaint, and font selection is restored;
    // bitmap storage and BITMAPINFO remain alive through the synchronous blit.
    unsafe {
        let dc = BeginPaint(hwnd, &mut paint.ps);
        if dc.is_invalid() {
            return;
        }
        let _ = GetClientRect(hwnd, &mut client);
        SetDCBrushColor(dc, COLORREF(0x0022_1e1b));
        FillRect(dc, &client, HBRUSH(GetStockObject(DC_BRUSH).0));
        let (width, height) = fit_image(
            state.bitmap.width(),
            state.bitmap.height(),
            client.right,
            client.bottom - header,
        );
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: state.bitmap.width() as i32,
                biHeight: -(state.bitmap.height() as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        SetStretchBltMode(dc, HALFTONE);
        let _ = SetBrushOrgEx(dc, 0, 0, None);
        StretchDIBits(
            dc,
            (client.right - width) / 2,
            header + (client.bottom - header - height) / 2,
            width,
            height,
            0,
            0,
            state.bitmap.width() as i32,
            state.bitmap.height() as i32,
            Some(state.bitmap.data().as_ptr().cast()),
            &info,
            DIB_RGB_COLORS,
            SRCCOPY,
        );
        let previous_font = SelectObject(dc, HGDIOBJ(state.font.get().0));
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, COLORREF(0x00f5_f2f0));
        let mut label = if state.copied.get() {
            "Copied to clipboard"
        } else {
            "Pinned · drag to move"
        }
        .encode_utf16()
        .collect::<Vec<_>>();
        let mut text_bounds = RECT {
            left: scaled(10, dpi),
            top: 0,
            right: client.right - scaled(128, dpi),
            bottom: header,
        };
        DrawTextW(
            dc,
            &mut label,
            &mut text_bounds,
            DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS,
        );
        SelectObject(dc, previous_font);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pin_fits_large_images_without_distortion_or_upscaling() {
        assert_eq!(fit_image(4000, 2000, 1000, 800), (1000, 500));
        assert_eq!(fit_image(100, 50, 1000, 800), (100, 50));
        assert_eq!(fit_image(2000, 4000, 1000, 800), (400, 800));
    }

    #[test]
    fn pin_bounds_fit_negative_origin_and_scaled_monitors() {
        for dpi in [96, 120, 144, 192] {
            let work = Rect::new(-1920, -200, 1920, 1040);
            let bounds = initial_bounds(7680, 4320, work, dpi);
            assert!(bounds.x >= work.x && bounds.y >= work.y);
            assert!(bounds.right() <= work.right() && bounds.bottom() <= work.bottom());
            let small = initial_bounds(32, 24, work, dpi);
            assert_eq!(small.height as i32, 24 + scaled(HEADER_HEIGHT, dpi));
        }
    }

    #[test]
    fn pin_rejects_missing_clipboard_image_without_opening_a_window() {
        let bitmap = Bitmap::new_zeroed(1, 1, PixelFormat::Bgra8).unwrap();
        assert!(show(bitmap, Vec::new()).is_err());
    }

    #[test]
    fn pin_window_paints_original_pixels_and_closes_via_native_button() {
        kova_capture::require_interactive_desktop!();
        let _clipboard_lock = crate::clipboard::CLIPBOARD_TEST_LOCK.lock();
        use windows::Win32::Foundation::HGLOBAL;
        use windows::Win32::Graphics::Gdi::{GetDC, GetPixel, ReleaseDC, UpdateWindow};
        use windows::Win32::System::DataExchange::{
            CloseClipboard, GetClipboardData, OpenClipboard,
        };
        use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
        use windows::Win32::UI::WindowsAndMessaging::{GWL_EXSTYLE, GetWindowLongW, IsWindow};
        struct ClipboardRead;
        impl Drop for ClipboardRead {
            fn drop(&mut self) {
                // SAFETY: balances the successful OpenClipboard in this test.
                unsafe {
                    let _ = CloseClipboard();
                }
            }
        }
        let bitmap = Bitmap::from_raw(
            2,
            2,
            PixelFormat::Bgra8,
            vec![
                0, 0, 255, 255, 0, 255, 0, 255, 255, 0, 0, 255, 255, 255, 255, 255,
            ],
        )
        .unwrap();
        let window = PinWindow::create(bitmap, vec![1]).unwrap();
        // SAFETY: all handles belong to the live window created on this test thread;
        // GetDC is paired with ReleaseDC before the close command destroys it.
        unsafe {
            assert_ne!(
                GetWindowLongW(window.hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0,
                0
            );
            let _ = UpdateWindow(window.hwnd);
            let mut rect = RECT::default();
            GetClientRect(window.hwnd, &mut rect).unwrap();
            let x = (rect.right - 2) / 2;
            let y = scaled(HEADER_HEIGHT, window.state.dpi.get());
            let dc = GetDC(Some(window.hwnd));
            let red = GetPixel(dc, x, y);
            let green = GetPixel(dc, x + 1, y);
            ReleaseDC(Some(window.hwnd), dc);
            assert_eq!(red, COLORREF(0x0000_00ff));
            assert_eq!(green, COLORREF(0x0000_ff00));
            SendMessageW(window.hwnd, WM_COMMAND, Some(WPARAM(COPY_ID)), None);
        }
        assert!(window.state.copied.get());
        let clipboard_pixels = {
            // SAFETY: the test mutex serializes clipboard access; the guard closes it
            // after copying the size-checked system-owned DIB, balancing GlobalLock.
            unsafe {
                OpenClipboard(None).unwrap();
                let _clipboard = ClipboardRead;
                let handle = HGLOBAL(GetClipboardData(17).unwrap().0);
                assert!(GlobalSize(handle) >= 124 + 16);
                let bytes = GlobalLock(handle).cast::<u8>();
                assert!(!bytes.is_null());
                let pixels = std::slice::from_raw_parts(bytes.add(124), 16).to_vec();
                let _ = GlobalUnlock(handle);
                pixels
            }
        };
        assert_eq!(clipboard_pixels, window.state.bitmap.data());
        // SAFETY: sends the close button's command to our live window and checks its destruction.
        unsafe {
            SendMessageW(window.hwnd, WM_COMMAND, Some(WPARAM(CLOSE_ID)), None);
            assert!(!IsWindow(Some(window.hwnd)).as_bool());
        }
        assert!(window.state.closed.get());
    }
}
