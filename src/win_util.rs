use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{HWND, MAX_PATH};
use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, CreateCompatibleDC, CreateDIBSection,
    DIB_RGB_COLORS, DeleteDC, DeleteObject, SelectObject,
};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
use windows_sys::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows_sys::Win32::UI::Controls::Dialogs::{
    GetOpenFileNameW, GetSaveFileNameW, OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR,
    OFN_OVERWRITEPROMPT, OFN_PATHMUSTEXIST, OPENFILENAMEW,
};
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateIconIndirect, DI_NORMAL, DrawIconEx, HICON, ICONINFO, SW_SHOWNORMAL,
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

pub fn save_text_file_dialog(owner: HWND, default_name: &str) -> Option<PathBuf> {
    let filter: Vec<u16> = "Arquivo de texto (*.txt)\0*.txt\0Todos os arquivos (*.*)\0*.*\0\0"
        .encode_utf16()
        .collect();
    let title = to_wide("Salvar conteúdo do QR Code");
    let def_ext = to_wide("txt");

    let mut file_buf = vec![0u16; MAX_PATH as usize * 4];
    let default_w = to_wide(default_name);
    let copy_len = default_w.len().min(file_buf.len());
    file_buf[..copy_len].copy_from_slice(&default_w[..copy_len]);

    let mut ofn: OPENFILENAMEW = unsafe { std::mem::zeroed() };
    ofn.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
    ofn.hwndOwner = owner;
    ofn.lpstrFilter = filter.as_ptr();
    ofn.nFilterIndex = 1;
    ofn.lpstrFile = file_buf.as_mut_ptr();
    ofn.nMaxFile = file_buf.len() as u32;
    ofn.lpstrTitle = title.as_ptr();
    ofn.lpstrDefExt = def_ext.as_ptr();
    ofn.Flags = OFN_OVERWRITEPROMPT | OFN_PATHMUSTEXIST | OFN_EXPLORER | OFN_NOCHANGEDIR;

    let ok = unsafe { GetSaveFileNameW(&mut ofn) };
    if ok != 0 {
        let len = file_buf.iter().position(|&c| c == 0).unwrap_or(file_buf.len());
        let path = String::from_utf16_lossy(&file_buf[..len]);
        Some(PathBuf::from(path))
    } else {
        None
    }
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

/// Renders a copy of `base_icon` with a vibrant orange-red notification dot (`#F97316`)
/// and dark border in the top-right corner to indicate an available update.
pub fn create_badged_tray_icon(base_icon: HICON) -> HICON {
    const SIZE: i32 = 32;

    unsafe {
        let mut bmi: BITMAPINFO = std::mem::zeroed();
        bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        bmi.bmiHeader.biWidth = SIZE;
        bmi.bmiHeader.biHeight = -SIZE; // top-down
        bmi.bmiHeader.biPlanes = 1;
        bmi.bmiHeader.biBitCount = 32;
        bmi.bmiHeader.biCompression = BI_RGB;

        let mut bits: *mut std::ffi::c_void = null_mut();
        let hbm_color =
            CreateDIBSection(null_mut(), &bmi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        if hbm_color.is_null() || bits.is_null() {
            return null_mut();
        }

        let pixels = std::slice::from_raw_parts_mut(bits as *mut u32, (SIZE * SIZE) as usize);
        pixels.fill(0);

        let mem_dc = CreateCompatibleDC(null_mut());
        if !mem_dc.is_null() {
            let old = SelectObject(mem_dc, hbm_color);
            if !base_icon.is_null() {
                DrawIconEx(mem_dc, 0, 0, base_icon, SIZE, SIZE, 0, null_mut(), DI_NORMAL);
            }
            SelectObject(mem_dc, old);
            DeleteDC(mem_dc);
        }

        // Draw crisp anti-aliased notification dot in the top-right corner (center ~ 24.5, 7.5)
        let cx = 24.5_f32;
        let cy = 7.5_f32;
        let r_inner = 5.3_f32;
        let r_outer = 7.0_f32;

        for y in 0..SIZE {
            for x in 0..SIZE {
                let dx = (x as f32 + 0.5) - cx;
                let dy = (y as f32 + 0.5) - cy;
                let dist = (dx * dx + dy * dy).sqrt();
                if dist <= r_inner {
                    // Vibrant orange-red #F97316 (BGRA: B=16, G=73, R=F9, A=FF)
                    pixels[(y * SIZE + x) as usize] = 0xFFF9_7316;
                } else if dist <= r_outer {
                    // Dark slate outline #0F172A for high contrast on both light & dark taskbars
                    pixels[(y * SIZE + x) as usize] = 0xFF0F_172A;
                }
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
