use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Shell::{
    NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyMenu,
    DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW, GetSystemMetrics, HICON,
    IDI_APPLICATION, IMAGE_ICON, LR_DEFAULTCOLOR, LoadIconW, LoadImageW, MF_SEPARATOR, MF_STRING,
    MSG, PostMessageW, PostQuitMessage, RegisterClassExW, RegisterWindowMessageW, SM_CXSMICON,
    SM_CYSMICON, SetForegroundWindow, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RIGHTBUTTON,
    TrackPopupMenu, TranslateMessage, WM_APP, WM_COMMAND, WM_DESTROY, WM_LBUTTONUP, WM_NULL,
    WM_RBUTTONUP, WNDCLASSEXW, WS_OVERLAPPED,
};

use crate::capture;
use crate::qr;
use crate::win_util::{create_qr_icon, open_image_file_dialog, to_wide};

pub const TRAY_CLASS_NAME: &str = "QrReaderTrayWindowClass";
pub const WM_TRIGGER_CAPTURE: u32 = WM_APP + 2;

const WM_TRAYICON: u32 = WM_APP + 1;
const TRAY_UID: u32 = 1;

const IDM_CAPTURE: usize = 1001;
const IDM_OPEN_FILE: usize = 1002;
const IDM_EXIT: usize = 1003;

static BUSY: AtomicBool = AtomicBool::new(false);
static mut TASKBAR_CREATED_MSG: u32 = 0;
static mut TRAY_ICON_HANDLE: HICON = null_mut();

pub fn run_tray_app() {
    unsafe {
        let hinstance = GetModuleHandleW(null());
        let class_name = to_wide(TRAY_CLASS_NAME);

        let cx = GetSystemMetrics(SM_CXSMICON).max(16);
        let cy = GetSystemMetrics(SM_CYSMICON).max(16);
        let mut hicon = LoadImageW(
            hinstance,
            1usize as *const u16,
            IMAGE_ICON,
            cx,
            cy,
            LR_DEFAULTCOLOR,
        ) as HICON;
        if hicon.is_null() {
            hicon = create_qr_icon();
        }
        if hicon.is_null() {
            hicon = LoadIconW(null_mut(), IDI_APPLICATION);
        }

        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: 0,
            lpfnWndProc: Some(tray_wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: hicon,
            hCursor: null_mut(),
            hbrBackground: null_mut(),
            lpszMenuName: null(),
            lpszClassName: class_name.as_ptr(),
            hIconSm: hicon,
        };

        if RegisterClassExW(&wc) == 0 {
            return;
        }

        let taskbar_msg_name = to_wide("TaskbarCreated");
        TASKBAR_CREATED_MSG = RegisterWindowMessageW(taskbar_msg_name.as_ptr());

        let title = to_wide("Leitor de QR Code");
        let hwnd = CreateWindowExW(
            0,
            class_name.as_ptr(),
            title.as_ptr(),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            hinstance,
            null(),
        );

        if hwnd.is_null() {
            return;
        }

        TRAY_ICON_HANDLE = hicon;
        if !add_tray_icon(hwnd, TRAY_ICON_HANDLE) {
            DestroyWindow(hwnd);
            if !TRAY_ICON_HANDLE.is_null() {
                DestroyIcon(TRAY_ICON_HANDLE);
                TRAY_ICON_HANDLE = null_mut();
            }
            return;
        }

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        remove_tray_icon(hwnd);
        if !TRAY_ICON_HANDLE.is_null() {
            DestroyIcon(TRAY_ICON_HANDLE);
            TRAY_ICON_HANDLE = null_mut();
        }
    }
}

unsafe fn add_tray_icon(hwnd: HWND, hicon: HICON) -> bool {
    let mut nid: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = hwnd;
    nid.uID = TRAY_UID;
    nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
    nid.uCallbackMessage = WM_TRAYICON;
    nid.hIcon = hicon;

    let tip = to_wide("Leitor de QR Code\nClique esquerdo: selecionar área\nClique direito: menu");
    let max_len = nid.szTip.len().min(tip.len());
    nid.szTip[..max_len].copy_from_slice(&tip[..max_len]);

    for attempt in 0..5 {
        if unsafe { Shell_NotifyIconW(NIM_ADD, &nid) } != 0 {
            return true;
        }
        if attempt < 4 {
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
    }
    false
}

unsafe fn remove_tray_icon(hwnd: HWND) {
    let mut nid: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = hwnd;
    nid.uID = TRAY_UID;
    unsafe {
        Shell_NotifyIconW(NIM_DELETE, &nid);
    }
}

pub fn show_balloon(hwnd: HWND, title: &str, message: &str) {
    unsafe {
        let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
        nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = hwnd;
        nid.uID = TRAY_UID;
        nid.uFlags = NIF_INFO;
        nid.dwInfoFlags = NIIF_INFO;

        let title_w = to_wide(title);
        let tlen = nid.szInfoTitle.len().saturating_sub(1).min(title_w.len());
        nid.szInfoTitle[..tlen].copy_from_slice(&title_w[..tlen]);

        let msg_w = to_wide(message);
        let mlen = nid.szInfo.len().saturating_sub(1).min(msg_w.len());
        nid.szInfo[..mlen].copy_from_slice(&msg_w[..mlen]);

        Shell_NotifyIconW(NIM_MODIFY, &nid);
    }
}

unsafe fn show_context_menu(hwnd: HWND) {
    unsafe {
        let hmenu = CreatePopupMenu();
        if hmenu.is_null() {
            return;
        }

        let item_capture = to_wide("Capturar área da tela");
        let item_open = to_wide("Abrir arquivo de imagem...");
        let item_exit = to_wide("Sair");

        AppendMenuW(hmenu, MF_STRING, IDM_CAPTURE, item_capture.as_ptr());
        AppendMenuW(hmenu, MF_STRING, IDM_OPEN_FILE, item_open.as_ptr());
        AppendMenuW(hmenu, MF_SEPARATOR, 0, null());
        AppendMenuW(hmenu, MF_STRING, IDM_EXIT, item_exit.as_ptr());

        let mut pt = POINT { x: 0, y: 0 };
        GetCursorPos(&mut pt);

        SetForegroundWindow(hwnd);
        TrackPopupMenu(
            hmenu,
            TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RIGHTBUTTON,
            pt.x,
            pt.y,
            0,
            hwnd,
            null(),
        );
        PostMessageW(hwnd, WM_NULL, 0, 0);
        DestroyMenu(hmenu);
    }
}

fn handle_capture_action(hwnd: HWND) {
    if BUSY
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return;
    }

    if let Some(gray_img) = capture::select_screen_region() {
        qr::process_gray_image(hwnd, &gray_img);
    }

    BUSY.store(false, Ordering::SeqCst);
}

fn handle_open_file_action(hwnd: HWND) {
    if BUSY
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return;
    }

    if let Some(path) = open_image_file_dialog(hwnd) {
        qr::process_image_file(hwnd, &path);
    }

    BUSY.store(false, Ordering::SeqCst);
}

unsafe extern "system" fn tray_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        if TASKBAR_CREATED_MSG != 0 && msg == TASKBAR_CREATED_MSG {
            add_tray_icon(hwnd, TRAY_ICON_HANDLE);
            return 0;
        }

        match msg {
            WM_TRAYICON => {
                let event = (lparam & 0xFFFF) as u32;
                match event {
                    WM_LBUTTONUP => {
                        handle_capture_action(hwnd);
                    }
                    WM_RBUTTONUP => {
                        show_context_menu(hwnd);
                    }
                    _ => {}
                }
                0
            }
            WM_TRIGGER_CAPTURE => {
                handle_capture_action(hwnd);
                0
            }
            WM_COMMAND => {
                let cmd = wparam & 0xFFFF;
                match cmd {
                    IDM_CAPTURE => handle_capture_action(hwnd),
                    IDM_OPEN_FILE => handle_open_file_action(hwnd),
                    IDM_EXIT => {
                        DestroyWindow(hwnd);
                    }
                    _ => {}
                }
                0
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}
