use std::ptr::{null, null_mut};
use std::sync::Mutex;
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
    IDI_APPLICATION, IMAGE_ICON, KillTimer, LR_DEFAULTCOLOR, LoadIconW, LoadImageW, MF_CHECKED,
    MF_SEPARATOR, MF_STRING, MF_UNCHECKED, MSG, PostMessageW, PostQuitMessage, RegisterClassExW,
    RegisterWindowMessageW, SM_CXSMICON, SM_CYSMICON, SetForegroundWindow, SetTimer,
    TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RIGHTBUTTON, TrackPopupMenu, TranslateMessage, WM_APP,
    WM_COMMAND, WM_DESTROY, WM_LBUTTONUP, WM_NULL, WM_RBUTTONUP, WM_TIMER, WNDCLASSEXW,
    WS_OVERLAPPED,
};

use crate::capture;
use crate::dialog::{DialogKind, DialogResult, show_manual_update_dialog, show_modern_dialog};
use crate::qr;
use crate::updater::{self, CURRENT_VERSION, CheckOutcome, UpdateInfo};
use crate::win_util::{
    create_badged_tray_icon, create_qr_icon, open_image_file_dialog, open_url, to_wide,
};

pub const TRAY_CLASS_NAME: &str = "QrReaderTrayWindowClass";
pub const WM_TRIGGER_CAPTURE: u32 = WM_APP + 2;

const WM_TRAYICON: u32 = WM_APP + 1;
const WM_UPDATE_RESULT: u32 = WM_APP + 3;
const TRAY_UID: u32 = 1;

const TIMER_UPDATE_CHECK: usize = 1;
const TIMER_INITIAL_CHECK: usize = 2;
const UPDATE_INTERVAL_MS: u32 = 5 * 60 * 1000; // 5 minutes
const INITIAL_CHECK_DELAY_MS: u32 = 15 * 1000; // 15 seconds

const IDM_CAPTURE: usize = 1001;
const IDM_OPEN_FILE: usize = 1002;
const IDM_EXIT: usize = 1003;
const IDM_CHECK_UPDATE_NOW: usize = 1004;
const IDM_TOGGLE_AUTO_UPDATE: usize = 1005;
const IDM_APPLY_UPDATE: usize = 1006;
const IDM_ABOUT: usize = 1007;

static BUSY: AtomicBool = AtomicBool::new(false);
static AUTO_UPDATE_ENABLED: AtomicBool = AtomicBool::new(false);
static UPDATE_CHECK_IN_FLIGHT: AtomicBool = AtomicBool::new(false);

static UPDATE_AVAILABLE: Mutex<Option<UpdateInfo>> = Mutex::new(None);
static CACHED_ETAG: Mutex<Option<String>> = Mutex::new(None);
static PENDING_CHECK_OUTCOME: Mutex<Option<CheckOutcome>> = Mutex::new(None);

static mut TASKBAR_CREATED_MSG: u32 = 0;
static mut TRAY_ICON_NORMAL: HICON = null_mut();
static mut TRAY_ICON_BADGED: HICON = null_mut();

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

        let badged = create_badged_tray_icon(hicon);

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
            if !badged.is_null() {
                DestroyIcon(badged);
            }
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
            if !badged.is_null() {
                DestroyIcon(badged);
            }
            return;
        }

        TRAY_ICON_NORMAL = hicon;
        TRAY_ICON_BADGED = if badged.is_null() { hicon } else { badged };

        if !add_tray_icon(hwnd) {
            DestroyWindow(hwnd);
            cleanup_icons();
            return;
        }

        // Load persisted auto-update preference (disabled by default)
        let auto_enabled = updater::is_auto_update_enabled();
        AUTO_UPDATE_ENABLED.store(auto_enabled, Ordering::SeqCst);
        if auto_enabled {
            SetTimer(hwnd, TIMER_UPDATE_CHECK, UPDATE_INTERVAL_MS, None);
            SetTimer(hwnd, TIMER_INITIAL_CHECK, INITIAL_CHECK_DELAY_MS, None);
        }

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        KillTimer(hwnd, TIMER_UPDATE_CHECK);
        KillTimer(hwnd, TIMER_INITIAL_CHECK);
        remove_tray_icon(hwnd);
        cleanup_icons();
    }
}

unsafe fn cleanup_icons() {
    unsafe {
        if !TRAY_ICON_BADGED.is_null() && TRAY_ICON_BADGED != TRAY_ICON_NORMAL {
            DestroyIcon(TRAY_ICON_BADGED);
        }
        TRAY_ICON_BADGED = null_mut();
        if !TRAY_ICON_NORMAL.is_null() {
            DestroyIcon(TRAY_ICON_NORMAL);
            TRAY_ICON_NORMAL = null_mut();
        }
    }
}

fn current_tray_icon_and_tip() -> (HICON, String) {
    let update_ver = UPDATE_AVAILABLE
        .lock()
        .ok()
        .and_then(|guard| guard.as_ref().map(|u| u.version.clone()));

    unsafe {
        if let Some(ver) = update_ver {
            (
                TRAY_ICON_BADGED,
                format!("Leitor de QR Code — Atualização v{ver} disponível!\nClique direito para atualizar"),
            )
        } else {
            (
                TRAY_ICON_NORMAL,
                "Leitor de QR Code\nClique esquerdo: selecionar área\nClique direito: menu"
                    .to_string(),
            )
        }
    }
}

unsafe fn add_tray_icon(hwnd: HWND) -> bool {
    let (hicon, tip_str) = current_tray_icon_and_tip();
    let mut nid: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = hwnd;
    nid.uID = TRAY_UID;
    nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
    nid.uCallbackMessage = WM_TRAYICON;
    nid.hIcon = hicon;

    let tip = to_wide(&tip_str);
    let max_len = nid.szTip.len().saturating_sub(1).min(tip.len());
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

unsafe fn refresh_tray_icon(hwnd: HWND) {
    let (hicon, tip_str) = current_tray_icon_and_tip();
    let mut nid: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = hwnd;
    nid.uID = TRAY_UID;
    nid.uFlags = NIF_ICON | NIF_TIP;
    nid.hIcon = hicon;

    let tip = to_wide(&tip_str);
    let max_len = nid.szTip.len().saturating_sub(1).min(tip.len());
    nid.szTip[..max_len].copy_from_slice(&tip[..max_len]);

    unsafe {
        Shell_NotifyIconW(NIM_MODIFY, &nid);
    }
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

        let update_ver = UPDATE_AVAILABLE
            .lock()
            .ok()
            .and_then(|g| g.as_ref().map(|u| u.version.clone()));

        if let Some(ver) = update_ver {
            let item_update = to_wide(&format!("Atualização disponível (v{ver})..."));
            AppendMenuW(hmenu, MF_STRING, IDM_APPLY_UPDATE, item_update.as_ptr());
            AppendMenuW(hmenu, MF_SEPARATOR, 0, null());
        }

        let item_capture = to_wide("Capturar área da tela");
        let item_open = to_wide("Abrir arquivo de imagem...");
        let item_check_now = to_wide("Verificar atualizações");
        let item_auto = to_wide("Verificar atualizações automaticamente");
        let item_about = to_wide("Sobre");
        let item_exit = to_wide("Sair");

        AppendMenuW(hmenu, MF_STRING, IDM_CAPTURE, item_capture.as_ptr());
        AppendMenuW(hmenu, MF_STRING, IDM_OPEN_FILE, item_open.as_ptr());
        AppendMenuW(hmenu, MF_SEPARATOR, 0, null());
        AppendMenuW(hmenu, MF_STRING, IDM_CHECK_UPDATE_NOW, item_check_now.as_ptr());

        let auto_flags = MF_STRING
            | if AUTO_UPDATE_ENABLED.load(Ordering::SeqCst) {
                MF_CHECKED
            } else {
                MF_UNCHECKED
            };
        AppendMenuW(hmenu, auto_flags, IDM_TOGGLE_AUTO_UPDATE, item_auto.as_ptr());

        AppendMenuW(hmenu, MF_SEPARATOR, 0, null());
        AppendMenuW(hmenu, MF_STRING, IDM_ABOUT, item_about.as_ptr());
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

fn spawn_background_update_check(hwnd: HWND) {
    if UPDATE_CHECK_IN_FLIGHT
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return;
    }

    let hwnd_raw = hwnd as isize;
    let etag = CACHED_ETAG.lock().ok().and_then(|g| g.clone());

    std::thread::spawn(move || {
        let outcome = updater::check_for_update(etag.as_deref());
        if let Ok(mut pending) = PENDING_CHECK_OUTCOME.lock() {
            *pending = Some(outcome);
        }
        UPDATE_CHECK_IN_FLIGHT.store(false, Ordering::SeqCst);
        unsafe {
            PostMessageW(hwnd_raw as HWND, WM_UPDATE_RESULT, 0, 0);
        }
    });
}

fn handle_background_update_result(hwnd: HWND) {
    let Some(outcome) = PENDING_CHECK_OUTCOME
        .lock()
        .ok()
        .and_then(|mut g| g.take())
    else {
        return;
    };

    match outcome {
        CheckOutcome::UpdateAvailable { info, etag } => {
            if let Some(et) = etag {
                if let Ok(mut guard) = CACHED_ETAG.lock() {
                    *guard = Some(et);
                }
            }

            let is_new = UPDATE_AVAILABLE
                .lock()
                .ok()
                .map(|g| g.as_ref().map(|u| u.version.as_str()) != Some(info.version.as_str()))
                .unwrap_or(true);

            let ver = info.version.clone();
            if let Ok(mut guard) = UPDATE_AVAILABLE.lock() {
                *guard = Some(info);
            }

            unsafe {
                refresh_tray_icon(hwnd);
            }

            if is_new {
                show_balloon(
                    hwnd,
                    "Atualização disponível",
                    &format!(
                        "Nova versão v{ver} disponível. Clique com o botão direito no ícone para atualizar."
                    ),
                );
            }
        }
        CheckOutcome::UpToDate { etag } => {
            if let Some(et) = etag {
                if let Ok(mut guard) = CACHED_ETAG.lock() {
                    *guard = Some(et);
                }
            }
        }
        CheckOutcome::NotModified | CheckOutcome::Error(_) => {}
    }
}

fn handle_update_dialog(hwnd: HWND, prefound: Option<UpdateInfo>) {
    if BUSY
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return;
    }

    let outcome = show_manual_update_dialog(prefound);

    if let Some(info) = outcome.found_update {
        if let Ok(mut guard) = UPDATE_AVAILABLE.lock() {
            *guard = Some(info);
        }
        unsafe {
            refresh_tray_icon(hwnd);
        }
    }

    BUSY.store(false, Ordering::SeqCst);

    if outcome.should_exit_for_update {
        unsafe {
            DestroyWindow(hwnd);
        }
    }
}

fn handle_about_dialog() {
    if BUSY
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return;
    }

    let repo_url = "https://github.com/vluzrmos/windows-qr-reader";
    let mode = if updater::is_installed_mode() {
        "Instalado"
    } else {
        "Portátil"
    };
    let auto_status = if AUTO_UPDATE_ENABLED.load(Ordering::SeqCst) {
        "Ativada (a cada 5 min)"
    } else {
        "Desativada (100% offline)"
    };
    let body = format!(
        "Nome: Windows QR Reader\nMantenedor: Vagner Luz do Carmo (@vluzrmos)\nGitHub: {repo_url}\nVersão: v{CURRENT_VERSION}\nBuild: {} ({}, {})\nModo: {mode}\nAtualização automática: {auto_status}",
        env!("BUILD_GIT_HASH"),
        env!("BUILD_PROFILE"),
        env!("BUILD_TARGET"),
    );

    let res = show_modern_dialog(
        DialogKind::About,
        "Sobre — Windows QR Reader",
        "Windows QR Reader",
        &body,
        Some(&body),
        Some("Abrir repositório no GitHub"),
    );

    if res == DialogResult::PrimaryAction {
        open_url(repo_url);
    }

    BUSY.store(false, Ordering::SeqCst);
}

fn handle_toggle_auto_update(hwnd: HWND) {
    let next = !AUTO_UPDATE_ENABLED.load(Ordering::SeqCst);
    AUTO_UPDATE_ENABLED.store(next, Ordering::SeqCst);
    updater::set_auto_update_enabled(next);

    unsafe {
        if next {
            SetTimer(hwnd, TIMER_UPDATE_CHECK, UPDATE_INTERVAL_MS, None);
            show_balloon(
                hwnd,
                "Atualizações automáticas ativadas",
                "O app verificará novas versões no GitHub a cada 5 minutos.",
            );
            spawn_background_update_check(hwnd);
        } else {
            KillTimer(hwnd, TIMER_UPDATE_CHECK);
            KillTimer(hwnd, TIMER_INITIAL_CHECK);
            show_balloon(
                hwnd,
                "Atualizações automáticas desativadas",
                "O app permanecerá 100% offline até você verificar manualmente.",
            );
        }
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
            add_tray_icon(hwnd);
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
            WM_TIMER => {
                if wparam == TIMER_INITIAL_CHECK {
                    KillTimer(hwnd, TIMER_INITIAL_CHECK);
                    if AUTO_UPDATE_ENABLED.load(Ordering::SeqCst) {
                        spawn_background_update_check(hwnd);
                    }
                } else if wparam == TIMER_UPDATE_CHECK {
                    if AUTO_UPDATE_ENABLED.load(Ordering::SeqCst) {
                        spawn_background_update_check(hwnd);
                    }
                }
                0
            }
            WM_UPDATE_RESULT => {
                handle_background_update_result(hwnd);
                0
            }
            WM_COMMAND => {
                let cmd = wparam & 0xFFFF;
                match cmd {
                    IDM_CAPTURE => handle_capture_action(hwnd),
                    IDM_OPEN_FILE => handle_open_file_action(hwnd),
                    IDM_APPLY_UPDATE => {
                        let prefound = UPDATE_AVAILABLE.lock().ok().and_then(|g| g.clone());
                        handle_update_dialog(hwnd, prefound);
                    }
                    IDM_CHECK_UPDATE_NOW => handle_update_dialog(hwnd, None),
                    IDM_TOGGLE_AUTO_UPDATE => handle_toggle_auto_update(hwnd),
                    IDM_ABOUT => handle_about_dialog(),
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
