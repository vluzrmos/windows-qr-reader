use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::sync::Once;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::{
    DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE,
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute,
};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontW, CreatePen, CreateSolidBrush, DT_CENTER, DT_END_ELLIPSIS, DT_LEFT,
    DT_SINGLELINE, DT_VCENTER, DeleteObject, DrawTextW, EndPaint, FillRect, GetMonitorInfoW,
    HBRUSH, HDC, HFONT, HGDIOBJ, InvalidateRect, MONITOR_DEFAULTTONEAREST, MONITORINFO,
    MonitorFromPoint, PAINTSTRUCT, PS_SOLID, RoundRect, SelectObject, SetBkColor, SetBkMode,
    SetTextColor, TRANSPARENT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Controls::{EM_GETSEL, EM_SETMARGINS, EM_SETSEL};
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, VK_CONTROL, VK_ESCAPE, VK_RETURN,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyWindow,
    DispatchMessageW, ES_AUTOVSCROLL, ES_MULTILINE,
    ES_READONLY, GWLP_USERDATA, GetClientRect, GetCursorPos, GetMessageW, GetWindowLongPtrW,
    GetWindowTextLengthW, GetWindowTextW, HICON, IDC_ARROW, IDC_HAND, IMAGE_ICON, KillTimer,
    LR_DEFAULTCOLOR, LoadCursorW, LoadImageW, MSG, PM_NOREMOVE, PeekMessageW, RegisterClassExW,
    SW_SHOW, SendMessageW, SetCursor, SetForegroundWindow, SetTimer, SetWindowLongPtrW,
    ShowWindow, TranslateMessage, WM_CLOSE, WM_CTLCOLOREDIT, WM_CTLCOLORSTATIC, WM_ERASEBKGND,
    WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT, WM_SETCURSOR, WM_SETFONT,
    WM_TIMER, WNDCLASSEXW, WS_CAPTION, WS_CHILD, WS_CLIPCHILDREN, WS_EX_TOPMOST, WS_POPUP,
    WS_SYSMENU, WS_TABSTOP, WS_VISIBLE, WS_VSCROLL,
};

use crate::win_util::{copy_to_clipboard, to_wide};

static REGISTER_DIALOG_CLASS: Once = Once::new();
const DIALOG_CLASS_NAME: &str = "QrReaderModernDialogClass";

const TIMER_COPIED_RESET: usize = 1;
const EC_LEFTMARGIN: usize = 1;
const EC_RIGHTMARGIN: usize = 2;

// Color palette (COLORREF = 0x00BBGGRR)
const COL_BG: u32 = 0x002A_170F; // #0F172A deep slate
const COL_SURFACE: u32 = 0x003B_291E; // #1E293B elevated slate
const COL_BORDER: u32 = 0x0055_3333; // #334155 border
const COL_TEXT: u32 = 0x00FC_FAF8; // #F8FAFC primary text
const COL_MUTED: u32 = 0x00B8_A394; // #94A3B8 muted text

const COL_PRIMARY: u32 = 0x00E9_A50E; // #0EA5E9 sky-500
const COL_PRIMARY_HOVER: u32 = 0x00F8_BD38; // #38BDF8 sky-400
const COL_SECONDARY: u32 = 0x0055_3333; // #334155 slate-700
const COL_SECONDARY_HOVER: u32 = 0x0069_5547; // #475569 slate-600
const COL_GHOST: u32 = 0x003B_291E; // #1E293B
const COL_GHOST_HOVER: u32 = 0x0055_3333; // #334155
const COL_SUCCESS: u32 = 0x0081_B910; // #10B981 emerald-500

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DialogKind {
    Link,
    Wifi,
    Text,
    Warning,
}

impl DialogKind {
    fn badge_text(self) -> &'static str {
        match self {
            DialogKind::Link => "LINK",
            DialogKind::Wifi => "WI-FI",
            DialogKind::Text => "TEXTO",
            DialogKind::Warning => "AVISO",
        }
    }

    fn badge_color(self) -> u32 {
        match self {
            DialogKind::Link => 0x00E9_A50E,    // #0EA5E9 sky
            DialogKind::Wifi => 0x0081_B910,    // #10B981 emerald
            DialogKind::Text => 0x00F7_55A8,    // #A855F7 purple
            DialogKind::Warning => 0x000B_9EF5, // #F59E0B amber
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DialogResult {
    PrimaryAction,
    Closed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ButtonId {
    Primary,
    Copy,
    Close,
}

struct UiButton {
    id: ButtonId,
    label: String,
    rect: RECT,
}

struct DialogState {
    kind: DialogKind,
    heading: String,
    subtitle: String,
    default_copy_text: String,
    edit_hwnd: HWND,
    card_rect: RECT,
    buttons: Vec<UiButton>,
    hovered: Option<ButtonId>,
    pressed: Option<ButtonId>,
    copied_label: Option<String>,
    result: DialogResult,
    done: bool,
    dpi: i32,
    bg_brush: HBRUSH,
    surface_brush: HBRUSH,
    font_badge: HFONT,
    font_title: HFONT,
    font_sub: HFONT,
    font_body: HFONT,
    font_btn: HFONT,
}

impl DialogState {
    fn scale(&self, px: i32) -> i32 {
        (px * self.dpi + 48) / 96
    }

    fn hit_test(&self, x: i32, y: i32) -> Option<ButtonId> {
        for btn in &self.buttons {
            if x >= btn.rect.left
                && x <= btn.rect.right
                && y >= btn.rect.top
                && y <= btn.rect.bottom
            {
                return Some(btn.id);
            }
        }
        None
    }
}

pub fn show_modern_dialog(
    kind: DialogKind,
    window_title: &str,
    heading: &str,
    selectable_content: &str,
    default_copy_text: Option<&str>,
    primary_button_label: Option<&str>,
) -> DialogResult {
    unsafe {
        let hinstance = GetModuleHandleW(null());
        let class_name = to_wide(DIALOG_CLASS_NAME);

        let app_icon = LoadImageW(
            hinstance,
            1usize as *const u16,
            IMAGE_ICON,
            32,
            32,
            LR_DEFAULTCOLOR,
        ) as HICON;

        REGISTER_DIALOG_CLASS.call_once(|| {
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(dialog_wnd_proc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: hinstance,
                hIcon: app_icon,
                hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                hbrBackground: null_mut(),
                lpszMenuName: null(),
                lpszClassName: class_name.as_ptr(),
                hIconSm: app_icon,
            };
            RegisterClassExW(&wc);
        });

        let title_w = to_wide(window_title);
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST,
            class_name.as_ptr(),
            title_w.as_ptr(),
            WS_POPUP | WS_CAPTION | WS_SYSMENU | WS_CLIPCHILDREN,
            0,
            0,
            520,
            340,
            null_mut(),
            null_mut(),
            hinstance,
            null(),
        );

        if hwnd.is_null() {
            if !app_icon.is_null() {
                DestroyIcon(app_icon);
            }
            return DialogResult::Closed;
        }

        // Apply Windows 11 modern dark titlebar, rounded corners & slate border
        let dark: u32 = 1;
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
            &dark as *const u32 as *const c_void,
            std::mem::size_of::<u32>() as u32,
        );
        let corner: u32 = DWMWCP_ROUND as u32;
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE as u32,
            &corner as *const u32 as *const c_void,
            std::mem::size_of::<u32>() as u32,
        );
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_CAPTION_COLOR as u32,
            &COL_BG as *const u32 as *const c_void,
            std::mem::size_of::<u32>() as u32,
        );
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_TEXT_COLOR as u32,
            &COL_TEXT as *const u32 as *const c_void,
            std::mem::size_of::<u32>() as u32,
        );
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR as u32,
            &COL_BORDER as *const u32 as *const c_void,
            std::mem::size_of::<u32>() as u32,
        );

        let dpi = (GetDpiForWindow(hwnd) as i32).max(96);
        let s = |px: i32| (px * dpi + 48) / 96;

        let win_w = s(540);
        let win_h = s(350);

        // Center on the monitor containing the mouse cursor
        let mut cursor = POINT { x: 0, y: 0 };
        GetCursorPos(&mut cursor);
        let hmon = MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST);
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        let (pos_x, pos_y) = if GetMonitorInfoW(hmon, &mut mi) != 0 {
            let wr = mi.rcWork;
            (
                wr.left + ((wr.right - wr.left) - win_w) / 2,
                wr.top + ((wr.bottom - wr.top) - win_h) / 2,
            )
        } else {
            (200, 200)
        };

        windows_sys::Win32::UI::WindowsAndMessaging::SetWindowPos(
            hwnd,
            null_mut(),
            pos_x,
            pos_y,
            win_w,
            win_h,
            0,
        );

        let mut client = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        GetClientRect(hwnd, &mut client);
        let cw = client.right - client.left;
        let ch = client.bottom - client.top;

        let pad = s(22);
        let card_top = s(92);
        let btn_h = s(38);
        let btn_bottom = ch - pad;
        let btn_top = btn_bottom - btn_h;
        let card_bottom = btn_top - s(18);

        let card_rect = RECT {
            left: pad,
            top: card_top,
            right: cw - pad,
            bottom: card_bottom,
        };

        let bg_brush = CreateSolidBrush(COL_BG);
        let surface_brush = CreateSolidBrush(COL_SURFACE);

        let font_badge = make_font("Segoe UI", s(12), 700);
        let font_title = make_font("Segoe UI", s(21), 600);
        let font_sub = make_font("Segoe UI", s(13), 400);
        let font_body = make_font("Consolas", s(15), 400);
        let font_btn = make_font("Segoe UI", s(14), 600);

        // Create native read-only multiline selectable EDIT box inside the card
        let edit_class = to_wide("EDIT");
        let normalized_text = normalize_crlf(selectable_content);
        let edit_text_w = to_wide(&normalized_text);
        let inset = s(10);
        let edit_hwnd = CreateWindowExW(
            0,
            edit_class.as_ptr(),
            edit_text_w.as_ptr(),
            WS_CHILD
                | WS_VISIBLE
                | WS_TABSTOP
                | WS_VSCROLL
                | (ES_MULTILINE as u32)
                | (ES_READONLY as u32)
                | (ES_AUTOVSCROLL as u32),
            card_rect.left + inset,
            card_rect.top + inset,
            (card_rect.right - card_rect.left) - inset * 2,
            (card_rect.bottom - card_rect.top) - inset * 2,
            hwnd,
            null_mut(),
            hinstance,
            null(),
        );

        if !edit_hwnd.is_null() {
            SendMessageW(edit_hwnd, WM_SETFONT, font_body as WPARAM, 1);
            let margin_px = s(4) as usize;
            SendMessageW(
                edit_hwnd,
                EM_SETMARGINS,
                EC_LEFTMARGIN | EC_RIGHTMARGIN,
                ((margin_px << 16) | margin_px) as LPARAM,
            );
            // Put caret at start without pre-highlighting everything
            SendMessageW(edit_hwnd, EM_SETSEL, 0, 0);
        }

        // Build bottom button layout
        let gap = s(10);
        let close_w = s(86);
        let close_rect = RECT {
            left: cw - pad - close_w,
            top: btn_top,
            right: cw - pad,
            bottom: btn_bottom,
        };

        let mut buttons = Vec::new();
        let mut right_cursor = close_rect.left - gap;

        if default_copy_text.is_some() {
            let copy_w = if primary_button_label.is_some() {
                s(188)
            } else {
                s(230)
            };
            let copy_rect = RECT {
                left: right_cursor - copy_w,
                top: btn_top,
                right: right_cursor,
                bottom: btn_bottom,
            };
            right_cursor = copy_rect.left - gap;
            buttons.push(UiButton {
                id: ButtonId::Copy,
                label: "Copiar para transferência".to_string(),
                rect: copy_rect,
            });
        }

        if let Some(primary_label) = primary_button_label {
            let primary_rect = RECT {
                left: pad,
                top: btn_top,
                right: right_cursor.max(pad + s(150)),
                bottom: btn_bottom,
            };
            buttons.push(UiButton {
                id: ButtonId::Primary,
                label: primary_label.to_string(),
                rect: primary_rect,
            });
        }

        buttons.push(UiButton {
            id: ButtonId::Close,
            label: "Fechar".to_string(),
            rect: close_rect,
        });

        let subtitle = if default_copy_text.is_some() {
            "Selecione parte do texto abaixo ou clique em Copiar".to_string()
        } else {
            "Detalhes do aviso".to_string()
        };

        let mut state = Box::new(DialogState {
            kind,
            heading: heading.to_string(),
            subtitle,
            default_copy_text: default_copy_text.unwrap_or(selectable_content).to_string(),
            edit_hwnd,
            card_rect,
            buttons,
            hovered: None,
            pressed: None,
            copied_label: None,
            result: DialogResult::Closed,
            done: false,
            dpi,
            bg_brush,
            surface_brush,
            font_badge,
            font_title,
            font_sub,
            font_body,
            font_btn,
        });

        SetWindowLongPtrW(
            hwnd,
            GWLP_USERDATA,
            (&mut *state as *mut DialogState) as isize,
        );

        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
        InvalidateRect(hwnd, null(), 1);

        let mut msg: MSG = std::mem::zeroed();
        while !state.done {
            if GetMessageW(&mut msg, null_mut(), 0, 0) <= 0 {
                break;
            }

            // Support Ctrl+A inside the read-only EDIT box & ESC to close
            if msg.message == WM_KEYDOWN {
                let vk = msg.wParam as u16;
                if vk == VK_ESCAPE {
                    state.result = DialogResult::Closed;
                    state.done = true;
                    continue;
                }
                if vk == b'A' as u16 && (GetKeyState(VK_CONTROL as i32) as u16 & 0x8000) != 0 {
                    if !state.edit_hwnd.is_null() {
                        SendMessageW(state.edit_hwnd, EM_SETSEL, 0, -1);
                        continue;
                    }
                }
                if vk == VK_RETURN && msg.hwnd == hwnd {
                    if state.buttons.iter().any(|b| b.id == ButtonId::Primary) {
                        state.result = DialogResult::PrimaryAction;
                    } else {
                        state.result = DialogResult::Closed;
                    }
                    state.done = true;
                    continue;
                }
            }

            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        KillTimer(hwnd, TIMER_COPIED_RESET);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        DestroyWindow(hwnd);

        while PeekMessageW(&mut msg, hwnd, 0, 0, PM_NOREMOVE) != 0 {
            if GetMessageW(&mut msg, hwnd, 0, 0) <= 0 {
                break;
            }
        }

        DeleteObject(state.bg_brush);
        DeleteObject(state.surface_brush);
        DeleteObject(state.font_badge);
        DeleteObject(state.font_title);
        DeleteObject(state.font_sub);
        DeleteObject(state.font_body);
        DeleteObject(state.font_btn);
        if !app_icon.is_null() {
            DestroyIcon(app_icon);
        }

        state.result
    }
}

fn normalize_crlf(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 16);
    let mut prev_cr = false;
    for ch in s.chars() {
        if ch == '\n' && !prev_cr {
            out.push('\r');
        }
        out.push(ch);
        prev_cr = ch == '\r';
    }
    out
}

unsafe fn make_font(face: &str, height: i32, weight: i32) -> HFONT {
    let name = to_wide(face);
    unsafe {
        CreateFontW(
            -height,
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            0,
            0,
            0,
            5, // CLEARTYPE_QUALITY
            0,
            name.as_ptr(),
        )
    }
}

unsafe fn get_selected_edit_text(edit_hwnd: HWND) -> Option<String> {
    if edit_hwnd.is_null() {
        return None;
    }
    unsafe {
        let mut start: u32 = 0;
        let mut end: u32 = 0;
        SendMessageW(
            edit_hwnd,
            EM_GETSEL,
            &mut start as *mut u32 as WPARAM,
            &mut end as *mut u32 as LPARAM,
        );
        if end <= start {
            return None;
        }
        let len = GetWindowTextLengthW(edit_hwnd);
        if len <= 0 {
            return None;
        }
        let mut buf = vec![0u16; (len + 1) as usize];
        let copied = GetWindowTextW(edit_hwnd, buf.as_mut_ptr(), buf.len() as i32) as usize;
        let s = (start as usize).min(copied);
        let e = (end as usize).min(copied);
        if e > s {
            Some(String::from_utf16_lossy(&buf[s..e]))
        } else {
            None
        }
    }
}

fn lparam_xy(lparam: LPARAM) -> (i32, i32) {
    let x = (lparam & 0xFFFF) as i16 as i32;
    let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
    (x, y)
}

unsafe fn fill_round_rect(
    hdc: HDC,
    rc: &RECT,
    radius: i32,
    fill_color: u32,
    border_color: u32,
) {
    unsafe {
        let brush = CreateSolidBrush(fill_color);
        let pen = CreatePen(PS_SOLID, 1, border_color);
        let old_brush = SelectObject(hdc, brush as HGDIOBJ);
        let old_pen = SelectObject(hdc, pen as HGDIOBJ);
        RoundRect(hdc, rc.left, rc.top, rc.right, rc.bottom, radius, radius);
        SelectObject(hdc, old_pen);
        SelectObject(hdc, old_brush);
        DeleteObject(pen);
        DeleteObject(brush);
    }
}

unsafe extern "system" fn dialog_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut DialogState;
        if ptr.is_null() {
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        let state = &mut *ptr;

        match msg {
            WM_ERASEBKGND => 1,
            WM_CLOSE => {
                state.result = DialogResult::Closed;
                state.done = true;
                0
            }
            WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT => {
                let hdc = wparam as HDC;
                SetTextColor(hdc, COL_TEXT);
                SetBkColor(hdc, COL_SURFACE);
                state.surface_brush as LRESULT
            }
            WM_SETCURSOR => {
                if state.hovered.is_some() {
                    SetCursor(LoadCursorW(null_mut(), IDC_HAND));
                    return 1;
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_MOUSEMOVE => {
                let (x, y) = lparam_xy(lparam);
                let hit = state.hit_test(x, y);
                if hit != state.hovered {
                    state.hovered = hit;
                    InvalidateRect(hwnd, null(), 0);
                }
                0
            }
            WM_LBUTTONDOWN => {
                let (x, y) = lparam_xy(lparam);
                let hit = state.hit_test(x, y);
                if hit.is_some() {
                    state.pressed = hit;
                    InvalidateRect(hwnd, null(), 0);
                }
                0
            }
            WM_LBUTTONUP => {
                let (x, y) = lparam_xy(lparam);
                let hit = state.hit_test(x, y);
                let was_pressed = state.pressed.take();
                if let Some(btn_id) = hit {
                    if was_pressed == Some(btn_id) {
                        match btn_id {
                            ButtonId::Primary => {
                                state.result = DialogResult::PrimaryAction;
                                state.done = true;
                            }
                            ButtonId::Copy => {
                                let (text, feedback) =
                                    if let Some(sel) = get_selected_edit_text(state.edit_hwnd) {
                                        (sel, "✓ Seleção copiada!")
                                    } else {
                                        (state.default_copy_text.clone(), "✓ Copiado!")
                                    };
                                if copy_to_clipboard(&text).is_ok() {
                                    state.copied_label = Some(feedback.to_string());
                                    SetTimer(hwnd, TIMER_COPIED_RESET, 1800, None);
                                }
                            }
                            ButtonId::Close => {
                                state.result = DialogResult::Closed;
                                state.done = true;
                            }
                        }
                    }
                }
                InvalidateRect(hwnd, null(), 0);
                0
            }
            WM_TIMER => {
                if wparam == TIMER_COPIED_RESET {
                    KillTimer(hwnd, TIMER_COPIED_RESET);
                    state.copied_label = None;
                    InvalidateRect(hwnd, null(), 0);
                }
                0
            }
            WM_PAINT => {
                let mut ps: PAINTSTRUCT = std::mem::zeroed();
                let hdc = BeginPaint(hwnd, &mut ps);

                let mut client = RECT {
                    left: 0,
                    top: 0,
                    right: 0,
                    bottom: 0,
                };
                GetClientRect(hwnd, &mut client);
                FillRect(hdc, &client, state.bg_brush);

                SetBkMode(hdc, TRANSPARENT as i32);
                let pad = state.scale(22);

                // 1. Category pill badge
                let badge_w = state.scale(56);
                let badge_h = state.scale(22);
                let mut badge_rc = RECT {
                    left: pad,
                    top: state.scale(18),
                    right: pad + badge_w,
                    bottom: state.scale(18) + badge_h,
                };
                let badge_col = state.kind.badge_color();
                fill_round_rect(hdc, &badge_rc, state.scale(10), badge_col, badge_col);

                let old_font = SelectObject(hdc, state.font_badge as HGDIOBJ);
                SetTextColor(hdc, 0x0017_0F08); // dark ink on vibrant pill
                let badge_wstr = to_wide(state.kind.badge_text());
                DrawTextW(
                    hdc,
                    badge_wstr.as_ptr(),
                    -1,
                    &mut badge_rc,
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                );

                // 2. Main heading
                SelectObject(hdc, state.font_title as HGDIOBJ);
                SetTextColor(hdc, COL_TEXT);
                let mut title_rc = RECT {
                    left: badge_rc.right + state.scale(10),
                    top: state.scale(14),
                    right: client.right - pad,
                    bottom: state.scale(44),
                };
                let heading_w = to_wide(&state.heading);
                DrawTextW(
                    hdc,
                    heading_w.as_ptr(),
                    -1,
                    &mut title_rc,
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                );

                // 3. Subtitle hint
                SelectObject(hdc, state.font_sub as HGDIOBJ);
                SetTextColor(hdc, COL_MUTED);
                let mut sub_rc = RECT {
                    left: pad,
                    top: state.scale(52),
                    right: client.right - pad,
                    bottom: state.scale(76),
                };
                let sub_w = to_wide(&state.subtitle);
                DrawTextW(
                    hdc,
                    sub_w.as_ptr(),
                    -1,
                    &mut sub_rc,
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                );

                // 4. Rounded dark card container behind the selectable EDIT control
                fill_round_rect(
                    hdc,
                    &state.card_rect,
                    state.scale(12),
                    COL_SURFACE,
                    COL_BORDER,
                );

                // 5. Rounded Fluent buttons
                SelectObject(hdc, state.font_btn as HGDIOBJ);
                for btn in &state.buttons {
                    let is_hovered = state.hovered == Some(btn.id);
                    let (fill, border, text_col, label_text) = match btn.id {
                        ButtonId::Primary => (
                            if is_hovered {
                                COL_PRIMARY_HOVER
                            } else {
                                COL_PRIMARY
                            },
                            COL_PRIMARY_HOVER,
                            0x0017_0F08,
                            btn.label.as_str(),
                        ),
                        ButtonId::Copy => {
                            if let Some(ref fb) = state.copied_label {
                                (COL_SUCCESS, COL_SUCCESS, 0x0017_0F08, fb.as_str())
                            } else {
                                (
                                    if is_hovered {
                                        COL_SECONDARY_HOVER
                                    } else {
                                        COL_SECONDARY
                                    },
                                    COL_BORDER,
                                    COL_TEXT,
                                    btn.label.as_str(),
                                )
                            }
                        }
                        ButtonId::Close => (
                            if is_hovered {
                                COL_GHOST_HOVER
                            } else {
                                COL_GHOST
                            },
                            COL_BORDER,
                            COL_MUTED,
                            btn.label.as_str(),
                        ),
                    };

                    fill_round_rect(hdc, &btn.rect, state.scale(10), fill, border);
                    SetTextColor(hdc, text_col);
                    let mut text_rc = btn.rect;
                    let label_w = to_wide(label_text);
                    DrawTextW(
                        hdc,
                        label_w.as_ptr(),
                        -1,
                        &mut text_rc,
                        DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                    );
                }

                SelectObject(hdc, old_font);
                EndPaint(hwnd, &mut ps);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}
