use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{HWND, MAX_PATH};
use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, CreateDIBSection, DIB_RGB_COLORS,
    DeleteObject,
};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
use windows_sys::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows_sys::Win32::UI::Controls::{
    TASKDIALOG_BUTTON, TASKDIALOGCONFIG, TASKDIALOGCONFIG_0, TASKDIALOGCONFIG_1,
    TDF_ALLOW_DIALOG_CANCELLATION, TDF_POSITION_RELATIVE_TO_WINDOW, TD_INFORMATION_ICON,
    TD_WARNING_ICON, TaskDialogIndirect,
};
use windows_sys::Win32::UI::Controls::Dialogs::{
    GetOpenFileNameW, OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_PATHMUSTEXIST, OPENFILENAMEW,
};
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateIconIndirect, HICON, ICONINFO, SW_SHOWNORMAL,
};

const CF_UNICODETEXT: u32 = 13;

pub fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(Some(0)).collect()
}

pub fn copy_to_clipboard(text: &str) -> Result<(), String> {
    let wide = to_wide(text);
    let byte_len = wide.len() * std::mem::size_of::<u16>();

    unsafe {
        if OpenClipboard(null_mut()) == 0 {
            return Err("Não foi possível abrir a área de transferência.".into());
        }

        EmptyClipboard();

        let hmem = GlobalAlloc(GMEM_MOVEABLE, byte_len);
        if hmem.is_null() {
            CloseClipboard();
            return Err("Falha ao alocar memória para a área de transferência.".into());
        }

        let ptr = GlobalLock(hmem) as *mut u16;
        if ptr.is_null() {
            CloseClipboard();
            return Err("Falha ao bloquear memória para a área de transferência.".into());
        }

        std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr, wide.len());
        GlobalUnlock(hmem);

        if SetClipboardData(CF_UNICODETEXT, hmem).is_null() {
            CloseClipboard();
            return Err("Falha ao definir dados na área de transferência.".into());
        }

        CloseClipboard();
    }

    Ok(())
}

pub fn open_url(url: &str) {
    let op = to_wide("open");
    let target = to_wide(url);
    unsafe {
        ShellExecuteW(
            null_mut(),
            op.as_ptr(),
            target.as_ptr(),
            null(),
            null(),
            SW_SHOWNORMAL,
        );
    }
}

pub fn open_image_file_dialog(owner: HWND) -> Option<PathBuf> {
    let filter: Vec<u16> = "Imagens (*.png;*.jpg;*.jpeg;*.bmp;*.webp;*.gif)\0*.png;*.jpg;*.jpeg;*.bmp;*.webp;*.gif\0Todos os arquivos (*.*)\0*.*\0\0"
        .encode_utf16()
        .collect();
    let title = to_wide("Selecionar imagem com QR Code");
    let mut file_buf = vec![0u16; MAX_PATH as usize * 4];

    let mut ofn: OPENFILENAMEW = unsafe { std::mem::zeroed() };
    ofn.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
    ofn.hwndOwner = owner;
    ofn.lpstrFilter = filter.as_ptr();
    ofn.nFilterIndex = 1;
    ofn.lpstrFile = file_buf.as_mut_ptr();
    ofn.nMaxFile = file_buf.len() as u32;
    ofn.lpstrTitle = title.as_ptr();
    ofn.Flags = OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_EXPLORER;

    let ok = unsafe { GetOpenFileNameW(&mut ofn) };
    if ok != 0 {
        let len = file_buf.iter().position(|&c| c == 0).unwrap_or(file_buf.len());
        let path = String::from_utf16_lossy(&file_buf[..len]);
        Some(PathBuf::from(path))
    } else {
        None
    }
}

pub fn show_task_dialog(
    owner: HWND,
    title: &str,
    main_instruction: &str,
    content: &str,
    buttons: &[(i32, &str)],
    is_warning: bool,
) -> i32 {
    let title_w = to_wide(title);
    let main_w = to_wide(main_instruction);
    let content_w = to_wide(content);

    let button_texts: Vec<Vec<u16>> = buttons.iter().map(|(_, label)| to_wide(label)).collect();
    let td_buttons: Vec<TASKDIALOG_BUTTON> = buttons
        .iter()
        .zip(button_texts.iter())
        .map(|((id, _), text)| TASKDIALOG_BUTTON {
            nButtonID: *id,
            pszButtonText: text.as_ptr(),
        })
        .collect();

    let mut config: TASKDIALOGCONFIG = unsafe { std::mem::zeroed() };
    config.cbSize = std::mem::size_of::<TASKDIALOGCONFIG>() as u32;
    config.hwndParent = owner;
    config.dwFlags = TDF_ALLOW_DIALOG_CANCELLATION | TDF_POSITION_RELATIVE_TO_WINDOW;
    config.pszWindowTitle = title_w.as_ptr();
    config.Anonymous1 = TASKDIALOGCONFIG_0 {
        pszMainIcon: if is_warning {
            TD_WARNING_ICON
        } else {
            TD_INFORMATION_ICON
        },
    };
    config.pszMainInstruction = main_w.as_ptr();
    config.pszContent = content_w.as_ptr();
    config.cButtons = td_buttons.len() as u32;
    config.pButtons = td_buttons.as_ptr();
    config.Anonymous2 = TASKDIALOGCONFIG_1 {
        pszFooterIcon: null(),
    };

    let mut pressed_button: i32 = 0;
    unsafe {
        let hr = TaskDialogIndirect(&config, &mut pressed_button, null_mut(), null_mut());
        if hr != 0 {
            return 0;
        }
    }
    pressed_button
}

/// Generates a crisp 32x32 QR-code-inspired icon in memory (no external .ico file needed).
pub fn create_qr_icon() -> HICON {
    const SIZE: i32 = 32;

    // 16x16 QR pattern scaled 2x to 32x32 for sharp rendering in the system tray
    #[rustfmt::skip]
    const PATTERN: [&str; 16] = [
        "................",
        ".#####..#.#.###.",
        ".#...#....#...#.",
        ".#.###.##.#.#.#.",
        ".#.###.#..#...#.",
        ".#...#.##.#####.",
        ".#####.#........",
        ".......#.##.##..",
        ".##.###.#..#.##.",
        ".#....#..##...#.",
        ".....###.##.###.",
        ".#####.#..#...#.",
        ".#...#.##.##.##.",
        ".#.###....#.#...",
        ".#...#.##.#.###.",
        ".#####..........",
    ];

    unsafe {
        let mut bmi: BITMAPINFO = std::mem::zeroed();
        bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        bmi.bmiHeader.biWidth = SIZE;
        bmi.bmiHeader.biHeight = -SIZE; // top-down
        bmi.bmiHeader.biPlanes = 1;
        bmi.bmiHeader.biBitCount = 32;
        bmi.bmiHeader.biCompression = BI_RGB;

        let mut bits: *mut std::ffi::c_void = null_mut();
        let hbm_color = CreateDIBSection(null_mut(), &bmi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        if hbm_color.is_null() || bits.is_null() {
            return null_mut();
        }

        let pixels = std::slice::from_raw_parts_mut(bits as *mut u32, (SIZE * SIZE) as usize);
        for y in 0..SIZE {
            for x in 0..SIZE {
                let px = (x / 2) as usize;
                let py = (y / 2) as usize;
                let is_dark = PATTERN[py].as_bytes()[px] == b'#';
                // Rounded white tile background with dark slate QR modules (BGRA format)
                let corner = (x == 0 || x == SIZE - 1) && (y == 0 || y == SIZE - 1);
                let color: u32 = if corner {
                    0x0000_0000 // transparent corner
                } else if is_dark {
                    0xFF18_1C24 // dark slate (A=FF, R=18, G=1C, B=24 -> in BGRA: 0xAARRGGBB on little-endian)
                } else {
                    0xFFF8_FAFC // crisp white
                };
                pixels[(y * SIZE + x) as usize] = color;
            }
        }

        let mask_bits = [0u8; ((SIZE * SIZE) / 8) as usize];
        let hbm_mask = CreateBitmap(SIZE, SIZE, 1, 1, mask_bits.as_ptr() as *const _);
        let icon_info = ICONINFO {
            fIcon: 1,
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: hbm_mask,
            hbmColor: hbm_color,
        };

        let hicon = CreateIconIndirect(&icon_info);
        DeleteObject(hbm_color);
        DeleteObject(hbm_mask);
        hicon
    }
}
