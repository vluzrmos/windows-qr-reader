use std::ptr::{null, null_mut};
use std::sync::Once;

use image::GrayImage;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BeginPaint, BitBlt, CreateCompatibleBitmap,
    CreateCompatibleDC, CreateDIBSection, CreateFontW, CreatePen, CreateSolidBrush, DIB_RGB_COLORS,
    DT_CENTER, DT_SINGLELINE, DT_VCENTER, DeleteDC, DeleteObject, DrawTextW, EndPaint, FillRect,
    GetDC, GetStockObject, HBITMAP, HDC, HGDIOBJ, InvalidateRect, NULL_BRUSH, PAINTSTRUCT,
    PS_SOLID, Rectangle, ReleaseDC, SRCCOPY, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture, VK_ESCAPE};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    GWLP_USERDATA, GetMessageW, GetSystemMetrics, GetWindowLongPtrW, IDC_CROSS, LoadCursorW, MSG,
    PM_NOREMOVE, PeekMessageW, RegisterClassExW, SM_CXSCREEN, SM_CXVIRTUALSCREEN,
    SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SW_SHOW, SetForegroundWindow,
    SetWindowLongPtrW, ShowWindow, TranslateMessage, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT, WM_RBUTTONUP, WNDCLASSEXW, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP,
};

use crate::win_util::to_wide;

static REGISTER_OVERLAY_CLASS: Once = Once::new();
const OVERLAY_CLASS_NAME: &str = "QrReaderCaptureOverlayClass";

struct OverlayState {
    width: i32,
    height: i32,
    orig_dc: HDC,
    dark_dc: HDC,
    back_dc: HDC,
    dragging: bool,
    start_x: i32,
    start_y: i32,
    curr_x: i32,
    curr_y: i32,
    confirmed: bool,
    done: bool,
}

impl OverlayState {
    fn selection_rect(&self) -> (i32, i32, i32, i32) {
        let x1 = self.start_x.min(self.curr_x).clamp(0, self.width);
        let y1 = self.start_y.min(self.curr_y).clamp(0, self.height);
        let x2 = self.start_x.max(self.curr_x).clamp(0, self.width);
        let y2 = self.start_y.max(self.curr_y).clamp(0, self.height);
        (x1, y1, x2, y2)
    }
}

pub fn select_screen_region() -> Option<GrayImage> {
    unsafe {
        let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN);
        let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN);

        if vw <= 0 || vh <= 0 {
            return None;
        }

        let screen_dc = GetDC(null_mut());
        if screen_dc.is_null() {
            return None;
        }

        // Capture full virtual screen into a 32-bit top-down DIB
        let (orig_dc, orig_bmp, orig_bits) = create_dib_dc(screen_dc, vw, vh)?;
        BitBlt(orig_dc, 0, 0, vw, vh, screen_dc, vx, vy, SRCCOPY);

        // Create darkened copy for the dimmed backdrop
        let (dark_dc, dark_bmp, dark_bits) = match create_dib_dc(screen_dc, vw, vh) {
            Some(v) => v,
            None => {
                DeleteDC(orig_dc);
                DeleteObject(orig_bmp);
                ReleaseDC(null_mut(), screen_dc);
                return None;
            }
        };

        let pixel_count = (vw as usize) * (vh as usize);
        let src = std::slice::from_raw_parts(orig_bits as *const u32, pixel_count);
        let dst = std::slice::from_raw_parts_mut(dark_bits as *mut u32, pixel_count);
        for i in 0..pixel_count {
            // Fast 50% brightness dim on B, G, R channels
            dst[i] = (src[i] & 0xFEFE_FEFE) >> 1 | 0xFF00_0000;
        }

        // Backbuffer DC for flicker-free painting
        let back_dc = CreateCompatibleDC(screen_dc);
        let back_bmp = CreateCompatibleBitmap(screen_dc, vw, vh);
        let old_back_bmp = SelectObject(back_dc, back_bmp);
        ReleaseDC(null_mut(), screen_dc);

        let hinstance = GetModuleHandleW(null());
        let class_name = to_wide(OVERLAY_CLASS_NAME);
        REGISTER_OVERLAY_CLASS.call_once(|| {
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(overlay_wnd_proc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: hinstance,
                hIcon: null_mut(),
                hCursor: LoadCursorW(null_mut(), IDC_CROSS),
                hbrBackground: null_mut(),
                lpszMenuName: null(),
                lpszClassName: class_name.as_ptr(),
                hIconSm: null_mut(),
            };
            RegisterClassExW(&wc);
        });

        let mut state = Box::new(OverlayState {
            width: vw,
            height: vh,
            orig_dc,
            dark_dc,
            back_dc,
            dragging: false,
            start_x: 0,
            start_y: 0,
            curr_x: 0,
            curr_y: 0,
            confirmed: false,
            done: false,
        });

        let title = to_wide("Selecionar QR Code");
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            class_name.as_ptr(),
            title.as_ptr(),
            WS_POPUP,
            vx,
            vy,
            vw,
            vh,
            null_mut(),
            null_mut(),
            hinstance,
            null(),
        );

        let mut result: Option<GrayImage> = None;

        if !hwnd.is_null() {
            SetWindowLongPtrW(
                hwnd,
                GWLP_USERDATA,
                (&mut *state as *mut OverlayState) as isize,
            );

            ShowWindow(hwnd, SW_SHOW);
            SetForegroundWindow(hwnd);
            InvalidateRect(hwnd, null(), 0);

            // Modal message loop for the overlay window
            let mut msg: MSG = std::mem::zeroed();
            while !state.done {
                if GetMessageW(&mut msg, null_mut(), 0, 0) <= 0 {
                    break;
                }
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }

            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            DestroyWindow(hwnd);

            // Drain any pending messages for the destroyed window
            while PeekMessageW(&mut msg, hwnd, 0, 0, PM_NOREMOVE) != 0 {
                if GetMessageW(&mut msg, hwnd, 0, 0) <= 0 {
                    break;
                }
            }

            if state.confirmed {
                let (x1, y1, x2, y2) = state.selection_rect();
                let sel_w = (x2 - x1) as u32;
                let sel_h = (y2 - y1) as u32;
                if sel_w >= 8 && sel_h >= 8 {
                    let mut gray = GrayImage::new(sel_w, sel_h);
                    let stride = vw as usize;
                    for dy in 0..sel_h {
                        let sy = (y1 as usize) + (dy as usize);
                        let row_offset = sy * stride + (x1 as usize);
                        for dx in 0..sel_w {
                            let bgra = src[row_offset + (dx as usize)];
                            let b = (bgra & 0xFF) as u32;
                            let g = ((bgra >> 8) & 0xFF) as u32;
                            let r = ((bgra >> 16) & 0xFF) as u32;
                            let luma = ((77 * r + 150 * g + 29 * b) >> 8) as u8;
                            gray.put_pixel(dx, dy, image::Luma([luma]));
                        }
                    }
                    result = Some(gray);
                }
            }
        }

        // Clean up GDI resources
        SelectObject(back_dc, old_back_bmp);
        DeleteObject(back_bmp);
        DeleteDC(back_dc);

        DeleteDC(dark_dc);
        DeleteObject(dark_bmp);

        DeleteDC(orig_dc);
        DeleteObject(orig_bmp);

        result
    }
}

unsafe fn create_dib_dc(
    ref_dc: HDC,
    width: i32,
    height: i32,
) -> Option<(HDC, HBITMAP, *mut std::ffi::c_void)> {
    unsafe {
        let mem_dc = CreateCompatibleDC(ref_dc);
        if mem_dc.is_null() {
            return None;
        }

        let mut bmi: BITMAPINFO = std::mem::zeroed();
        bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        bmi.bmiHeader.biWidth = width;
        bmi.bmiHeader.biHeight = -height; // top-down
        bmi.bmiHeader.biPlanes = 1;
        bmi.bmiHeader.biBitCount = 32;
        bmi.bmiHeader.biCompression = BI_RGB;

        let mut bits: *mut std::ffi::c_void = null_mut();
        let bmp = CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        if bmp.is_null() || bits.is_null() {
            DeleteDC(mem_dc);
            return None;
        }

        SelectObject(mem_dc, bmp);
        Some((mem_dc, bmp, bits))
    }
}

fn lparam_xy(lparam: LPARAM) -> (i32, i32) {
    let x = (lparam & 0xFFFF) as i16 as i32;
    let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
    (x, y)
}

unsafe extern "system" fn overlay_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut OverlayState;
        if ptr.is_null() {
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        let state = &mut *ptr;

        match msg {
            WM_ERASEBKGND => 1,
            WM_LBUTTONDOWN => {
                let (x, y) = lparam_xy(lparam);
                state.dragging = true;
                state.start_x = x;
                state.start_y = y;
                state.curr_x = x;
                state.curr_y = y;
                SetCapture(hwnd);
                InvalidateRect(hwnd, null(), 0);
                0
            }
            WM_MOUSEMOVE => {
                if state.dragging {
                    let (x, y) = lparam_xy(lparam);
                    state.curr_x = x;
                    state.curr_y = y;
                    InvalidateRect(hwnd, null(), 0);
                }
                0
            }
            WM_LBUTTONUP => {
                if state.dragging {
                    let (x, y) = lparam_xy(lparam);
                    state.curr_x = x;
                    state.curr_y = y;
                    state.dragging = false;
                    ReleaseCapture();
                    state.confirmed = true;
                    state.done = true;
                }
                0
            }
            WM_RBUTTONUP => {
                if state.dragging {
                    ReleaseCapture();
                }
                state.confirmed = false;
                state.done = true;
                0
            }
            WM_KEYDOWN => {
                if wparam as u16 == VK_ESCAPE {
                    if state.dragging {
                        ReleaseCapture();
                    }
                    state.confirmed = false;
                    state.done = true;
                }
                0
            }
            WM_PAINT => {
                let mut ps: PAINTSTRUCT = std::mem::zeroed();
                let hdc = BeginPaint(hwnd, &mut ps);

                // Draw dimmed background into backbuffer
                BitBlt(
                    state.back_dc,
                    0,
                    0,
                    state.width,
                    state.height,
                    state.dark_dc,
                    0,
                    0,
                    SRCCOPY,
                );

                if state.dragging {
                    let (x1, y1, x2, y2) = state.selection_rect();
                    let sel_w = x2 - x1;
                    let sel_h = y2 - y1;
                    if sel_w > 0 && sel_h > 0 {
                        // Reveal bright original pixels inside selection
                        BitBlt(
                            state.back_dc,
                            x1,
                            y1,
                            sel_w,
                            sel_h,
                            state.orig_dc,
                            x1,
                            y1,
                            SRCCOPY,
                        );

                        // Draw crisp cyan border around selection
                        let pen = CreatePen(PS_SOLID, 2, 0x00FF_D200);
                        let old_pen = SelectObject(state.back_dc, pen);
                        let old_brush =
                            SelectObject(state.back_dc, GetStockObject(NULL_BRUSH) as HGDIOBJ);
                        Rectangle(state.back_dc, x1, y1, x2, y2);
                        SelectObject(state.back_dc, old_brush);
                        SelectObject(state.back_dc, old_pen);
                        DeleteObject(pen);
                    }
                } else {
                    // Draw compact instruction banner at top-center of primary screen
                    let primary_w = GetSystemMetrics(SM_CXSCREEN);
                    let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
                    let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
                    let banner_w = 500;
                    let banner_h = 38;
                    let bx = (-vx) + (primary_w - banner_w) / 2;
                    let by = (-vy) + 28;
                    let mut rc = RECT {
                        left: bx,
                        top: by,
                        right: bx + banner_w,
                        bottom: by + banner_h,
                    };

                    let bg_brush = CreateSolidBrush(0x0024_1C18);
                    FillRect(state.back_dc, &rc, bg_brush);
                    DeleteObject(bg_brush);

                    let border_pen = CreatePen(PS_SOLID, 1, 0x00FF_D200);
                    let old_pen = SelectObject(state.back_dc, border_pen);
                    let old_brush =
                        SelectObject(state.back_dc, GetStockObject(NULL_BRUSH) as HGDIOBJ);
                    Rectangle(state.back_dc, rc.left, rc.top, rc.right, rc.bottom);
                    SelectObject(state.back_dc, old_brush);
                    SelectObject(state.back_dc, old_pen);
                    DeleteObject(border_pen);

                    let font_name = to_wide("Segoe UI");
                    let font = CreateFontW(
                        18,
                        0,
                        0,
                        0,
                        500,
                        0,
                        0,
                        0,
                        0,
                        0,
                        0,
                        5,
                        0,
                        font_name.as_ptr(),
                    );
                    let old_font = SelectObject(state.back_dc, font);
                    SetBkMode(state.back_dc, TRANSPARENT as i32);
                    SetTextColor(state.back_dc, 0x00FF_FFFF);

                    let hint = to_wide(
                        "Arraste para selecionar o QR Code  •  ESC ou botão direito para cancelar",
                    );
                    DrawTextW(
                        state.back_dc,
                        hint.as_ptr(),
                        -1,
                        &mut rc,
                        DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                    );

                    SelectObject(state.back_dc, old_font);
                    DeleteObject(font);
                }

                // Atomic copy from backbuffer to window DC
                BitBlt(
                    hdc,
                    0,
                    0,
                    state.width,
                    state.height,
                    state.back_dc,
                    0,
                    0,
                    SRCCOPY,
                );

                EndPaint(hwnd, &ps);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}
