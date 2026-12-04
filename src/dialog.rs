use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::sync::{Arc, Mutex, Once};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows_sys::Win32::Graphics::Dwm::{
    DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE,
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute,
};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontW, CreatePen, CreateSolidBrush, DT_CENTER, DT_END_ELLIPSIS, DT_LEFT,
    DT_SINGLELINE, DT_VCENTER, DeleteObject, DrawTextW, EndPaint, FillRect, GetMonitorInfoW,
    GetTextExtentPoint32W, HBRUSH, HDC, HFONT, HGDIOBJ, InvalidateRect, MONITOR_DEFAULTTONEAREST,
    MONITORINFO, MonitorFromPoint, PAINTSTRUCT, PS_SOLID, RoundRect, SelectObject, SetBkColor,
    SetBkMode, SetTextColor, TRANSPARENT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Controls::{EM_GETSEL, EM_SETMARGINS, EM_SETSEL};
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_CONTROL, VK_ESCAPE, VK_RETURN,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyWindow,
    DispatchMessageW, ES_AUTOVSCROLL, ES_MULTILINE, ES_READONLY, GWLP_USERDATA, GetClientRect,
    GetCursorPos, GetMessageW, GetWindowLongPtrW, GetWindowTextLengthW, GetWindowTextW, HICON,
    IDC_ARROW, IDC_HAND, IMAGE_ICON, KillTimer, LR_DEFAULTCOLOR, LoadCursorW, LoadImageW, MSG,
    PM_NOREMOVE, PeekMessageW, PostMessageW, RegisterClassExW, SW_SHOW, SendMessageW, SetCursor,
    SetForegroundWindow, SetTimer, SetWindowLongPtrW, SetWindowTextW, ShowWindow, TranslateMessage,
    WM_APP, WM_CLOSE, WM_CTLCOLOREDIT, WM_CTLCOLORSTATIC, WM_ERASEBKGND, WM_KEYDOWN,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT, WM_SETCURSOR, WM_SETFONT, WM_TIMER,
    WNDCLASSEXW, WS_CAPTION, WS_CHILD, WS_CLIPCHILDREN, WS_EX_TOPMOST, WS_POPUP, WS_SYSMENU,
    WS_TABSTOP, WS_VISIBLE, WS_VSCROLL,
};

use crate::updater::{self, CURRENT_VERSION, CheckOutcome, UpdateInfo};
use crate::win_util::{copy_to_clipboard, save_text_file_dialog, to_wide};

static REGISTER_DIALOG_CLASS: Once = Once::new();
const DIALOG_CLASS_NAME: &str = "QrReaderModernDialogClass";

const TIMER_FEEDBACK_RESET: usize = 1;
const TIMER_SPINNER: usize = 2;
const WM_MOUSELEAVE: u32 = 0x02A3;
const WM_DIALOG_CHECK_DONE: u32 = WM_APP + 20;
const WM_DIALOG_APPLY_DONE: u32 = WM_APP + 21;
const EC_LEFTMARGIN: usize = 1;
const EC_RIGHTMARGIN: usize = 2;

// Color palette (COLORREF = 0x00BBGGRR)
const COL_BG: u32 = 0x002A_170F; // #0F172A deep slate
const COL_SURFACE: u32 = 0x003B_291E; // #1E293B elevated slate
const COL_TOOLTIP_BG: u32 = 0x001E_110A; // #0A111E dark tooltip pill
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

// Segoe MDL2 Assets / Segoe Fluent Icons glyph codepoints
const ICON_OPEN_LINK: &str = "\u{E8A7}"; // OpenInNewWindow
const ICON_WIFI: &str = "\u{E701}"; // Wifi
const ICON_COPY: &str = "\u{E8C8}"; // Copy
const ICON_SAVE_AS: &str = "\u{E792}"; // SaveAs
const ICON_DOWNLOAD: &str = "\u{E896}"; // Download
const ICON_CLOSE: &str = "\u{E711}"; // Cancel
const ICON_CHECK: &str = "\u{E73E}"; // CheckMark

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DialogKind {
    Link,
    Wifi,
    Text,
    Warning,
    Update,
    UpToDate,
    About,
}

impl DialogKind {
    fn badge_text(self) -> &'static str {
        match self {
            DialogKind::Link => "LINK",
            DialogKind::Wifi => "WI-FI",
            DialogKind::Text => "TEXTO",
            DialogKind::Warning => "AVISO",
            DialogKind::Update => "UPDATE",
            DialogKind::UpToDate => "ATUAL",
            DialogKind::About => "SOBRE",
        }
    }

    fn badge_color(self) -> u32 {
        match self {
            DialogKind::Link => 0x00E9_A50E,     // #0EA5E9 sky
            DialogKind::Wifi => 0x0081_B910,     // #10B981 emerald
            DialogKind::Text => 0x00F7_55A8,     // #A855F7 purple
            DialogKind::Warning => 0x000B_9EF5,  // #F59E0B amber
            DialogKind::Update => 0x0016_73F9,   // #F97316 orange
            DialogKind::UpToDate => 0x0081_B910, // #10B981 emerald
            DialogKind::About => 0x00F8_BD38,    // #38BDF8 sky-400
        }
    }

    fn primary_icon(self) -> &'static str {
        match self {
            DialogKind::Link | DialogKind::About => ICON_OPEN_LINK,
            DialogKind::Wifi => ICON_WIFI,
            DialogKind::Update => ICON_DOWNLOAD,
            _ => ICON_OPEN_LINK,
        }
    }
}

pub struct ManualUpdateOutcome {
    pub found_update: Option<UpdateInfo>,
    pub should_exit_for_update: bool,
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
    SaveAs,
    Close,
}

struct UiButton {
    id: ButtonId,
    icon: &'static str,
    tooltip: String,
    rect: RECT,
}

struct DialogState {
    kind: DialogKind,
    heading: String,
    base_spinner_heading: String,
    subtitle: String,
    full_content: String,
    default_copy_text: String,
    edit_hwnd: HWND,
    card_rect: RECT,
    tooltip_y: i32,
    btn_top: i32,
    btn_bottom: i32,
    btn_size: i32,
    client_w: i32,
    buttons: Vec<UiButton>,
    hovered: Option<ButtonId>,
    pressed: Option<ButtonId>,
    tracking_mouse: bool,
    feedback_btn: Option<ButtonId>,
    feedback_text: Option<String>,
    live_update_mode: bool,
    spinner_active: bool,
    spinner_tick: usize,
    pending_check: Arc<Mutex<Option<CheckOutcome>>>,
    pending_apply: Arc<Mutex<Option<Result<bool, String>>>>,
    found_update: Option<UpdateInfo>,
    should_exit_for_update: bool,
    result: DialogResult,
    done: bool,
    dpi: i32,
    bg_brush: HBRUSH,
    surface_brush: HBRUSH,
    font_badge: HFONT,
    font_title: HFONT,
    font_sub: HFONT,
    font_body: HFONT,
    font_icon: HFONT,
    font_tooltip: HFONT,
}

impl DialogState {
    fn scale(&self, px: i32) -> i32 {
        (px * self.dpi + 48) / 96
    }

    fn set_edit_text(&mut self, text: &str) {
        self.full_content = text.to_string();
        if !self.edit_hwnd.is_null() {
            let norm = normalize_crlf(text);
            let wide = to_wide(&norm);
            unsafe {
                SetWindowTextW(self.edit_hwnd, wide.as_ptr());
                SendMessageW(self.edit_hwnd, EM_SETSEL, 0, 0);
            }
        }
    }

    fn rebuild_buttons(&mut self, primary_label: Option<&str>, allow_copy_save: bool) {
        let pad = self.scale(22);
        let gap = self.scale(10);
        let mut buttons = Vec::new();
        let mut x_cursor = pad;

        if let Some(label) = primary_label {
            buttons.push(UiButton {
                id: ButtonId::Primary,
                icon: self.kind.primary_icon(),
                tooltip: label.to_string(),
                rect: RECT {
                    left: x_cursor,
                    top: self.btn_top,
                    right: x_cursor + self.btn_size,
                    bottom: self.btn_bottom,
                },
            });
            x_cursor += self.btn_size + gap;
        }

        if allow_copy_save {
            buttons.push(UiButton {
                id: ButtonId::Copy,
                icon: ICON_COPY,
                tooltip: "Copiar para área de transferência".to_string(),
                rect: RECT {
                    left: x_cursor,
                    top: self.btn_top,
                    right: x_cursor + self.btn_size,
                    bottom: self.btn_bottom,
                },
            });
            x_cursor += self.btn_size + gap;

            buttons.push(UiButton {
                id: ButtonId::SaveAs,
                icon: ICON_SAVE_AS,
                tooltip: "Salvar como... (.txt ou outra extensão)".to_string(),
                rect: RECT {
                    left: x_cursor,
                    top: self.btn_top,
                    right: x_cursor + self.btn_size,
                    bottom: self.btn_bottom,
                },
            });
        }

        buttons.push(UiButton {
            id: ButtonId::Close,
            icon: ICON_CLOSE,
            tooltip: "Fechar (Esc)".to_string(),
            rect: RECT {
                left: self.client_w - pad - self.btn_size,
                top: self.btn_top,
                right: self.client_w - pad,
                bottom: self.btn_bottom,
            },
        });

        self.buttons = buttons;
        self.hovered = None;
        self.pressed = None;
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
    let (res, _) = run_dialog(
        kind,
        window_title,
        heading,
        selectable_content,
        default_copy_text,
        primary_button_label,
        false,
        None,
    );
    res
}

/// Opens the modern dialog immediately in "checking..." state, runs the GitHub check
/// in a background thread, updates the UI live with the result (up-to-date, update
/// available, or error), and supports live download/install if the user accepts.
pub fn show_manual_update_dialog(prefound: Option<UpdateInfo>) -> ManualUpdateOutcome {
    let (kind, heading, body, primary) = if let Some(ref info) = prefound {
        (
            DialogKind::Update,
            format!("Atualização v{} disponível", info.version),
            format_update_available_body(info),
            Some("Baixar e instalar atualização"),
        )
    } else {
        (
            DialogKind::Update,
            "Verificando atualizações".to_string(),
            format!(
                "Versão atual: v{CURRENT_VERSION}\nBuild: {} ({})\nRepositório: https://github.com/vluzrmos/windows-qr-reader\n\nStatus: Conectando ao GitHub...",
                env!("BUILD_GIT_HASH"),
                env!("BUILD_TARGET"),
            ),
            None,
        )
    };

    let (_, outcome) = run_dialog(
        kind,
        "Leitor de QR Code — Atualizações",
        &heading,
        &body,
        Some("https://github.com/vluzrmos/windows-qr-reader"),
        primary,
        true,
        prefound,
    );
    outcome
}

fn format_update_available_body(info: &UpdateInfo) -> String {
    let mode_label = if updater::is_installed_mode() {
        "Instalador automático"
    } else {
        "Executável portátil"
    };
    let notes = if info.release_notes.is_empty() {
        "Sem notas adicionais nesta release.".to_string()
    } else {
        info.release_notes.clone()
    };
    format!(
        "Versão atual: v{CURRENT_VERSION}\nNova versão: v{}\nModo: {mode_label}\nRelease: {}\n\nNovidades:\n{notes}",
        info.version, info.html_url
    )
}

#[allow(clippy::too_many_arguments)]
fn run_dialog(
    kind: DialogKind,
    window_title: &str,
    heading: &str,
    selectable_content: &str,
    default_copy_text: Option<&str>,
    primary_button_label: Option<&str>,
    live_update_mode: bool,
    prefound_update: Option<UpdateInfo>,
) -> (DialogResult, ManualUpdateOutcome) {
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
            360,
            null_mut(),
            null_mut(),
            hinstance,
            null(),
        );

        if hwnd.is_null() {
            if !app_icon.is_null() {
                DestroyIcon(app_icon);
            }
            return (
                DialogResult::Closed,
                ManualUpdateOutcome {
                    found_update: prefound_update,
                    should_exit_for_update: false,
                },
            );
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

        let win_w = s(520);
        let win_h = s(360);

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
        let card_top = s(90);
        let btn_size = s(42);
        let btn_bottom = ch - s(18);
        let btn_top = btn_bottom - btn_size;
        let tooltip_h = s(26);
        let tooltip_y = btn_top - tooltip_h - s(6);
        let card_bottom = tooltip_y - s(10);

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
        let font_icon = make_font("Segoe MDL2 Assets", s(18), 400);
        let font_tooltip = make_font("Segoe UI", s(12), 600);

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
            SendMessageW(edit_hwnd, EM_SETSEL, 0, 0);
        }

        // Build bottom mnemonic icon button bar
        let gap = s(10);
        let mut buttons = Vec::new();
        let mut x_cursor = pad;

        if let Some(primary_label) = primary_button_label {
            buttons.push(UiButton {
                id: ButtonId::Primary,
                icon: kind.primary_icon(),
                tooltip: primary_label.to_string(),
                rect: RECT {
                    left: x_cursor,
                    top: btn_top,
                    right: x_cursor + btn_size,
                    bottom: btn_bottom,
                },
            });
            x_cursor += btn_size + gap;
        }

        if default_copy_text.is_some() {
            buttons.push(UiButton {
                id: ButtonId::Copy,
                icon: ICON_COPY,
                tooltip: "Copiar para área de transferência".to_string(),
                rect: RECT {
                    left: x_cursor,
                    top: btn_top,
                    right: x_cursor + btn_size,
                    bottom: btn_bottom,
                },
            });
            x_cursor += btn_size + gap;

            buttons.push(UiButton {
                id: ButtonId::SaveAs,
                icon: ICON_SAVE_AS,
                tooltip: "Salvar como... (.txt ou outra extensão)".to_string(),
                rect: RECT {
                    left: x_cursor,
                    top: btn_top,
                    right: x_cursor + btn_size,
                    bottom: btn_bottom,
                },
            });
        }

        buttons.push(UiButton {
            id: ButtonId::Close,
            icon: ICON_CLOSE,
            tooltip: "Fechar (Esc)".to_string(),
            rect: RECT {
                left: cw - pad - btn_size,
                top: btn_top,
                right: cw - pad,
                bottom: btn_bottom,
            },
        });

        let subtitle = if live_update_mode && prefound_update.is_none() {
            "Consultando GitHub Releases em segundo plano...".to_string()
        } else if kind == DialogKind::Update {
            "Clique no ícone de download abaixo para baixar e instalar".to_string()
        } else if kind == DialogKind::About {
            "Informações do aplicativo — selecione qualquer trecho ou copie abaixo".to_string()
        } else if default_copy_text.is_some() {
            "Selecione parte do texto ou passe o mouse nos ícones abaixo".to_string()
        } else {
            "Detalhes do aviso".to_string()
        };

        let pending_check: Arc<Mutex<Option<CheckOutcome>>> = Arc::new(Mutex::new(None));
        let pending_apply: Arc<Mutex<Option<Result<bool, String>>>> = Arc::new(Mutex::new(None));
        let start_spinner = live_update_mode && prefound_update.is_none();

        let mut state = Box::new(DialogState {
            kind,
            heading: if start_spinner {
                format!("{heading}...")
            } else {
                heading.to_string()
            },
            base_spinner_heading: heading.to_string(),
            subtitle,
            full_content: selectable_content.to_string(),
            default_copy_text: default_copy_text.unwrap_or(selectable_content).to_string(),
            edit_hwnd,
            card_rect,
            tooltip_y,
            btn_top,
            btn_bottom,
            btn_size,
            client_w: cw,
            buttons,
            hovered: None,
            pressed: None,
            tracking_mouse: false,
            feedback_btn: None,
            feedback_text: None,
            live_update_mode,
            spinner_active: start_spinner,
            spinner_tick: 0,
            pending_check: Arc::clone(&pending_check),
            pending_apply: Arc::clone(&pending_apply),
            found_update: prefound_update,
            should_exit_for_update: false,
            result: DialogResult::Closed,
            done: false,
            dpi,
            bg_brush,
            surface_brush,
            font_badge,
            font_title,
            font_sub,
            font_body,
            font_icon,
            font_tooltip,
        });

        SetWindowLongPtrW(
            hwnd,
            GWLP_USERDATA,
            (&mut *state as *mut DialogState) as isize,
        );

        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
        InvalidateRect(hwnd, null(), 1);

        if start_spinner {
            SetTimer(hwnd, TIMER_SPINNER, 350, None);
            let hwnd_raw = hwnd as isize;
            let slot = Arc::clone(&pending_check);
            std::thread::spawn(move || {
                let outcome = updater::check_for_update(None);
                if let Ok(mut guard) = slot.lock() {
                    *guard = Some(outcome);
                }
                PostMessageW(hwnd_raw as HWND, WM_DIALOG_CHECK_DONE, 0, 0);
            });
        }

        let mut msg: MSG = std::mem::zeroed();
        while !state.done {
            if GetMessageW(&mut msg, null_mut(), 0, 0) <= 0 {
                break;
            }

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

        KillTimer(hwnd, TIMER_FEEDBACK_RESET);
        KillTimer(hwnd, TIMER_SPINNER);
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
        DeleteObject(state.font_icon);
        DeleteObject(state.font_tooltip);
        if !app_icon.is_null() {
            DestroyIcon(app_icon);
        }

        (
            state.result,
            ManualUpdateOutcome {
                found_update: state.found_update,
                should_exit_for_update: state.should_exit_for_update,
            },
        )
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

unsafe fn draw_tooltip_pill(
    hdc: HDC,
    state: &DialogState,
    client_w: i32,
    anchor_btn: &UiButton,
    text: &str,
    is_success: bool,
) {
    unsafe {
        SelectObject(hdc, state.font_tooltip as HGDIOBJ);
        let text_w = to_wide(text);
        let char_len = text_w.len().saturating_sub(1) as i32;
        let mut sz = SIZE { cx: 0, cy: 0 };
        GetTextExtentPoint32W(hdc, text_w.as_ptr(), char_len, &mut sz);

        let pad_x = state.scale(12);
        let pill_w = sz.cx + pad_x * 2;
        let pill_h = state.scale(26);
        let margin = state.scale(16);

        let btn_center_x = (anchor_btn.rect.left + anchor_btn.rect.right) / 2;
        let mut left = btn_center_x - pill_w / 2;
        if left < margin {
            left = margin;
        }
        if left + pill_w > client_w - margin {
            left = (client_w - margin - pill_w).max(margin);
        }

        let mut rc = RECT {
            left,
            top: state.tooltip_y,
            right: left + pill_w,
            bottom: state.tooltip_y + pill_h,
        };

        let (fill, border, text_col) = if is_success {
            (COL_SUCCESS, COL_SUCCESS, 0x0017_0F08)
        } else {
            (COL_TOOLTIP_BG, COL_BORDER, COL_TEXT)
        };

        fill_round_rect(hdc, &rc, state.scale(12), fill, border);
        SetTextColor(hdc, text_col);
        DrawTextW(
            hdc,
            text_w.as_ptr(),
            -1,
            &mut rc,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
        );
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
                if !state.tracking_mouse {
                    let mut tme = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    TrackMouseEvent(&mut tme);
                    state.tracking_mouse = true;
                }
                let (x, y) = lparam_xy(lparam);
                let hit = state.hit_test(x, y);
                if hit != state.hovered {
                    state.hovered = hit;
                    InvalidateRect(hwnd, null(), 0);
                }
                0
            }
            WM_MOUSELEAVE => {
                state.tracking_mouse = false;
                if state.hovered.is_some() || state.pressed.is_some() {
                    state.hovered = None;
                    state.pressed = None;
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
                                if state.live_update_mode {
                                    if let Some(info) = state.found_update.clone() {
                                        state.spinner_active = true;
                                        state.spinner_tick = 0;
                                        state.base_spinner_heading =
                                            format!("Baixando v{}", info.version);
                                        state.heading = format!("{}...", state.base_spinner_heading);
                                        state.subtitle =
                                            "Baixando e verificando integridade SHA-256..."
                                                .to_string();
                                        state.set_edit_text(&format!(
                                            "Baixando atualização v{} do GitHub...\nVerificando hash SHA-256 antes de instalar.\n\nAguarde alguns segundos.",
                                            info.version
                                        ));
                                        state.rebuild_buttons(None, false);
                                        SetTimer(hwnd, TIMER_SPINNER, 350, None);

                                        let hwnd_raw = hwnd as isize;
                                        let slot = Arc::clone(&state.pending_apply);
                                        std::thread::spawn(move || {
                                            let res = updater::apply_update(&info);
                                            if let Ok(mut guard) = slot.lock() {
                                                *guard = Some(res);
                                            }
                                            PostMessageW(
                                                hwnd_raw as HWND,
                                                WM_DIALOG_APPLY_DONE,
                                                0,
                                                0,
                                            );
                                        });
                                    }
                                } else {
                                    state.result = DialogResult::PrimaryAction;
                                    state.done = true;
                                }
                            }
                            ButtonId::Copy => {
                                let (text, feedback) =
                                    if let Some(sel) = get_selected_edit_text(state.edit_hwnd) {
                                        (sel, "Seleção copiada!")
                                    } else {
                                        (state.default_copy_text.clone(), "Copiado!")
                                    };
                                if copy_to_clipboard(&text).is_ok() {
                                    state.feedback_btn = Some(ButtonId::Copy);
                                    state.feedback_text = Some(feedback.to_string());
                                    SetTimer(hwnd, TIMER_FEEDBACK_RESET, 1800, None);
                                }
                            }
                            ButtonId::SaveAs => {
                                let content_to_save =
                                    get_selected_edit_text(state.edit_hwnd)
                                        .unwrap_or_else(|| state.full_content.clone());
                                if let Some(path) = save_text_file_dialog(hwnd, "qrcode.txt") {
                                    match std::fs::write(&path, content_to_save.as_bytes()) {
                                        Ok(()) => {
                                            let fname = path
                                                .file_name()
                                                .and_then(|n| n.to_str())
                                                .unwrap_or("arquivo");
                                            state.feedback_btn = Some(ButtonId::SaveAs);
                                            state.feedback_text =
                                                Some(format!("Salvo em {fname}"));
                                            SetTimer(hwnd, TIMER_FEEDBACK_RESET, 2200, None);
                                        }
                                        Err(_) => {
                                            state.feedback_btn = None;
                                            state.feedback_text =
                                                Some("Erro ao salvar arquivo".to_string());
                                            SetTimer(hwnd, TIMER_FEEDBACK_RESET, 2200, None);
                                        }
                                    }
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
                if wparam == TIMER_FEEDBACK_RESET {
                    KillTimer(hwnd, TIMER_FEEDBACK_RESET);
                    state.feedback_btn = None;
                    state.feedback_text = None;
                    InvalidateRect(hwnd, null(), 0);
                } else if wparam == TIMER_SPINNER && state.spinner_active {
                    state.spinner_tick = (state.spinner_tick + 1) % 4;
                    let dots = match state.spinner_tick {
                        0 => ".",
                        1 => "..",
                        2 => "...",
                        _ => "",
                    };
                    state.heading = format!("{}{dots}", state.base_spinner_heading);
                    InvalidateRect(hwnd, null(), 0);
                }
                0
            }
            WM_DIALOG_CHECK_DONE => {
                KillTimer(hwnd, TIMER_SPINNER);
                state.spinner_active = false;
                let outcome = state.pending_check.lock().ok().and_then(|mut g| g.take());
                if let Some(outcome) = outcome {
                    match outcome {
                        CheckOutcome::UpdateAvailable { info, .. } => {
                            state.kind = DialogKind::Update;
                            state.heading = format!("Atualização v{} disponível", info.version);
                            state.subtitle =
                                "Clique no ícone de download abaixo para baixar e instalar"
                                    .to_string();
                            let body = format_update_available_body(&info);
                            state.default_copy_text = info.html_url.clone();
                            state.set_edit_text(&body);
                            state.found_update = Some(info);
                            state.rebuild_buttons(Some("Baixar e instalar atualização"), true);
                        }
                        CheckOutcome::UpToDate { .. } | CheckOutcome::NotModified => {
                            state.kind = DialogKind::UpToDate;
                            state.heading = "Você já está na versão mais recente".to_string();
                            state.subtitle =
                                "Nenhuma atualização disponível no momento".to_string();
                            let mode = if updater::is_installed_mode() {
                                "Instalado"
                            } else {
                                "Portátil"
                            };
                            let body = format!(
                                "Status: Aplicativo atualizado!\nVersão instalada: v{CURRENT_VERSION}\nModo: {mode}\nBuild: {} ({}, {})\nRepositório: https://github.com/vluzrmos/windows-qr-reader",
                                env!("BUILD_GIT_HASH"),
                                env!("BUILD_PROFILE"),
                                env!("BUILD_TARGET"),
                            );
                            state.default_copy_text = body.clone();
                            state.set_edit_text(&body);
                            state.rebuild_buttons(None, true);
                        }
                        CheckOutcome::Error(err) => {
                            state.kind = DialogKind::Warning;
                            state.heading =
                                "Não foi possível verificar atualizações".to_string();
                            state.subtitle =
                                "Verifique sua conexão com a internet e tente novamente"
                                    .to_string();
                            state.set_edit_text(&err);
                            state.rebuild_buttons(None, true);
                        }
                    }
                    InvalidateRect(hwnd, null(), 1);
                }
                0
            }
            WM_DIALOG_APPLY_DONE => {
                KillTimer(hwnd, TIMER_SPINNER);
                state.spinner_active = false;
                let res = state.pending_apply.lock().ok().and_then(|mut g| g.take());
                if let Some(res) = res {
                    match res {
                        Ok(true) => {
                            state.should_exit_for_update = true;
                            state.done = true;
                        }
                        Ok(false) => {
                            state.done = true;
                        }
                        Err(err) => {
                            state.kind = DialogKind::Warning;
                            state.heading = "Falha ao atualizar".to_string();
                            state.subtitle =
                                "Não foi possível concluir a atualização".to_string();
                            state.set_edit_text(&err);
                            state.rebuild_buttons(None, true);
                            InvalidateRect(hwnd, null(), 1);
                        }
                    }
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
                let client_w = client.right - client.left;
                FillRect(hdc, &client, state.bg_brush);

                SetBkMode(hdc, TRANSPARENT as i32);
                let pad = state.scale(22);

                // 1. Category pill badge
                let badge_w = match state.kind {
                    DialogKind::Update => state.scale(68),
                    DialogKind::UpToDate | DialogKind::About => state.scale(62),
                    _ => state.scale(56),
                };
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
                SetTextColor(hdc, 0x0017_0F08);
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

                // 5. Floating tooltip pill (for hovered icon button or active feedback)
                if let Some(hovered_id) = state.hovered {
                    if let Some(btn) = state.buttons.iter().find(|b| b.id == hovered_id) {
                        let is_fb = state.feedback_btn == Some(hovered_id);
                        let label = if is_fb {
                            state
                                .feedback_text
                                .as_deref()
                                .unwrap_or(btn.tooltip.as_str())
                        } else {
                            btn.tooltip.as_str()
                        };
                        draw_tooltip_pill(hdc, state, client_w, btn, label, is_fb);
                    }
                } else if let (Some(fb_id), Some(fb_text)) =
                    (state.feedback_btn, &state.feedback_text)
                {
                    if let Some(btn) = state.buttons.iter().find(|b| b.id == fb_id) {
                        draw_tooltip_pill(hdc, state, client_w, btn, fb_text, true);
                    }
                }

                // 6. Mnemonic icon buttons
                SelectObject(hdc, state.font_icon as HGDIOBJ);
                for btn in &state.buttons {
                    let is_hovered = state.hovered == Some(btn.id);
                    let is_fb = state.feedback_btn == Some(btn.id);

                    let (fill, border, icon_col, glyph) = if is_fb {
                        (COL_SUCCESS, COL_SUCCESS, 0x0017_0F08, ICON_CHECK)
                    } else {
                        match btn.id {
                            ButtonId::Primary => (
                                if is_hovered {
                                    COL_PRIMARY_HOVER
                                } else {
                                    COL_PRIMARY
                                },
                                COL_PRIMARY_HOVER,
                                0x0017_0F08,
                                btn.icon,
                            ),
                            ButtonId::Copy | ButtonId::SaveAs => (
                                if is_hovered {
                                    COL_SECONDARY_HOVER
                                } else {
                                    COL_SECONDARY
                                },
                                if is_hovered {
                                    COL_PRIMARY_HOVER
                                } else {
                                    COL_BORDER
                                },
                                COL_TEXT,
                                btn.icon,
                            ),
                            ButtonId::Close => (
                                if is_hovered {
                                    COL_GHOST_HOVER
                                } else {
                                    COL_GHOST
                                },
                                COL_BORDER,
                                if is_hovered { COL_TEXT } else { COL_MUTED },
                                btn.icon,
                            ),
                        }
                    };

                    fill_round_rect(hdc, &btn.rect, state.scale(10), fill, border);
                    SetTextColor(hdc, icon_col);
                    let mut icon_rc = btn.rect;
                    let glyph_w = to_wide(glyph);
                    DrawTextW(
                        hdc,
                        glyph_w.as_ptr(),
                        -1,
                        &mut icon_rc,
                        DT_CENTER | DT_VCENTER | DT_SINGLELINE,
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
