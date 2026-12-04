use std::path::{Path, PathBuf};
use std::process::Command;
use std::ptr::{null, null_mut};

use serde::Deserialize;
use sha2::{Digest, Sha256};
use windows_sys::Win32::Networking::WinHttp::{
    URL_COMPONENTS, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
    WINHTTP_ADDREQ_FLAG_ADD, WINHTTP_ADDREQ_FLAG_REPLACE, WINHTTP_FLAG_SECURE,
    WINHTTP_QUERY_ETAG, WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE, WinHttpAddRequestHeaders,
    WinHttpCloseHandle, WinHttpConnect, WinHttpCrackUrl, WinHttpOpen, WinHttpOpenRequest,
    WinHttpQueryDataAvailable, WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse,
    WinHttpSendRequest, WinHttpSetTimeouts,
};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_DWORD, REG_OPTION_NON_VOLATILE,
    RegCloseKey, RegCreateKeyExW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};

use crate::win_util::to_wide;

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
const GITHUB_LATEST_RELEASE_URL: &str =
    "https://api.github.com/repos/vluzrmos/windows-qr-reader/releases/latest";

const PORTABLE_ASSET_NAME: &str = "windows-qr-reader-portable-x64.exe";
const INSTALLER_ASSET_NAME: &str = "windows-qr-reader-setup-x64.exe";
const CHECKSUMS_ASSET_NAME: &str = "SHA256SUMS.txt";

const REG_SUBKEY: &str = "Software\\WindowsQrReader";
const REG_VALUE_AUTO_UPDATE: &str = "AutoUpdateCheck";
const INTERNET_SCHEME_HTTPS: i32 = 2;

#[derive(Debug, Clone)]
pub struct UpdateInfo {
    pub version: String,
    pub tag_name: String,
    pub html_url: String,
    pub release_notes: String,
    pub portable_url: Option<String>,
    pub installer_url: Option<String>,
    pub checksums_url: Option<String>,
}

#[derive(Debug)]
pub enum CheckOutcome {
    UpdateAvailable { info: UpdateInfo, etag: Option<String> },
    UpToDate { etag: Option<String> },
    NotModified,
    Error(String),
}

#[derive(Debug, Deserialize)]
struct GhRelease {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    body: String,
    #[serde(default)]
    assets: Vec<GhAsset>,
}

#[derive(Debug, Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
}

struct HttpResponse {
    status: u32,
    body: Vec<u8>,
    etag: Option<String>,
}

/// Reads the persisted auto-update preference from HKCU\Software\WindowsQrReader.
/// Defaults to `false` (disabled by default — 100% offline until enabled by the user).
pub fn is_auto_update_enabled() -> bool {
    unsafe {
        let subkey = to_wide(REG_SUBKEY);
        let mut hkey: HKEY = null_mut();
        if RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_READ, &mut hkey) != 0 {
            return false;
        }

        let val_name = to_wide(REG_VALUE_AUTO_UPDATE);
        let mut val_type: u32 = 0;
        let mut data: u32 = 0;
        let mut data_len: u32 = std::mem::size_of::<u32>() as u32;
        let rc = RegQueryValueExW(
            hkey,
            val_name.as_ptr(),
            null_mut(),
            &mut val_type,
            &mut data as *mut u32 as *mut u8,
            &mut data_len,
        );
        RegCloseKey(hkey);

        rc == 0 && val_type == REG_DWORD && data != 0
    }
}

/// Persists the auto-update preference to HKCU\Software\WindowsQrReader.
pub fn set_auto_update_enabled(enabled: bool) {
    unsafe {
        let subkey = to_wide(REG_SUBKEY);
        let mut hkey: HKEY = null_mut();
        let rc = RegCreateKeyExW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            0,
            null(),
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            null(),
            &mut hkey,
            null_mut(),
        );
        if rc != 0 {
            return;
        }

        let val_name = to_wide(REG_VALUE_AUTO_UPDATE);
        let data: u32 = if enabled { 1 } else { 0 };
        RegSetValueExW(
            hkey,
            val_name.as_ptr(),
            0,
            REG_DWORD,
            &data as *const u32 as *const u8,
            std::mem::size_of::<u32>() as u32,
        );
        RegCloseKey(hkey);
    }
}

/// Removes leftover `<exe>.old` binary after a portable self-update.
pub fn cleanup_old_portable_binary() {
    if let Ok(exe) = std::env::current_exe() {
        let old = append_ext(&exe, "old");
        if old.exists() {
            let _ = std::fs::remove_file(&old);
        }
    }
}

pub fn is_installed_mode() -> bool {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|dir| dir.join("unins000.exe").exists()))
        .unwrap_or(false)
}

pub fn parse_semver(tag: &str) -> Option<(u32, u32, u32)> {
    let cleaned = tag.trim().trim_start_matches(['v', 'V']);
    let core = cleaned.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u32>().ok()?;
    let minor = parts.next().unwrap_or("0").parse::<u32>().ok()?;
    let patch = parts.next().unwrap_or("0").parse::<u32>().ok()?;
    Some((major, minor, patch))
}

pub fn is_newer_version(remote_tag: &str, current: &str) -> bool {
    match (parse_semver(remote_tag), parse_semver(current)) {
        (Some(remote), Some(curr)) => remote > curr,
        _ => false,
    }
}

fn parse_release_json(json_bytes: &[u8]) -> Result<UpdateInfo, String> {
    let rel: GhRelease = serde_json::from_slice(json_bytes)
        .map_err(|e| format!("Resposta inválida da API do GitHub: {e}"))?;

    let version = rel.tag_name.trim().trim_start_matches(['v', 'V']).to_string();
    let portable_url = rel
        .assets
        .iter()
        .find(|a| a.name.eq_ignore_ascii_case(PORTABLE_ASSET_NAME))
        .map(|a| a.browser_download_url.clone());
    let installer_url = rel
        .assets
        .iter()
        .find(|a| a.name.eq_ignore_ascii_case(INSTALLER_ASSET_NAME))
        .map(|a| a.browser_download_url.clone());
    let checksums_url = rel
        .assets
        .iter()
        .find(|a| a.name.eq_ignore_ascii_case(CHECKSUMS_ASSET_NAME))
        .map(|a| a.browser_download_url.clone());

    Ok(UpdateInfo {
        version,
        tag_name: rel.tag_name,
        html_url: rel.html_url,
        release_notes: rel.body.trim().to_string(),
        portable_url,
        installer_url,
        checksums_url,
    })
}

pub fn check_for_update(cached_etag: Option<&str>) -> CheckOutcome {
    let resp = match winhttp_get(GITHUB_LATEST_RELEASE_URL, cached_etag, true) {
        Ok(r) => r,
        Err(e) => return CheckOutcome::Error(e),
    };

    if resp.status == 304 {
        return CheckOutcome::NotModified;
    }
    if resp.status == 404 {
        // Repository has no published releases yet
        return CheckOutcome::UpToDate { etag: resp.etag };
    }
    if resp.status != 200 {
        return CheckOutcome::Error(format!(
            "GitHub retornou HTTP {} ao verificar atualizações.",
            resp.status
        ));
    }

    match parse_release_json(&resp.body) {
        Ok(info) => {
            if is_newer_version(&info.tag_name, CURRENT_VERSION) {
                CheckOutcome::UpdateAvailable {
                    info,
                    etag: resp.etag,
                }
            } else {
                CheckOutcome::UpToDate { etag: resp.etag }
            }
        }
        Err(e) => CheckOutcome::Error(e),
    }
}

pub fn find_checksum_for_file(sums_text: &str, filename: &str) -> Option<String> {
    for line in sums_text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let hash = parts.next()?;
        let name = parts.next()?.trim_start_matches('*');
        if name.eq_ignore_ascii_case(filename) && hash.len() == 64 {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

pub fn verify_sha256(data: &[u8], expected_hex: &str) -> bool {
    let mut hasher = Sha256::new();
    hasher.update(data);
    let digest = hasher.finalize();
    let actual: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    actual.eq_ignore_ascii_case(expected_hex.trim())
}

/// Downloads, verifies (SHA-256), and applies the update.
/// Returns `Ok(true)` if the update was launched and the current process should exit.
pub fn apply_update(info: &UpdateInfo) -> Result<bool, String> {
    let installed = is_installed_mode();
    let (asset_name, download_url) = if installed {
        let url = info
            .installer_url
            .as_deref()
            .ok_or_else(|| "A release não contém o instalador (.exe).".to_string())?;
        (INSTALLER_ASSET_NAME, url)
    } else {
        let url = info
            .portable_url
            .as_deref()
            .ok_or_else(|| "A release não contém o executável portátil (.exe).".to_string())?;
        (PORTABLE_ASSET_NAME, url)
    };

    // Download binary via WinHTTP
    let bin_resp = winhttp_get(download_url, None, false)?;
    if bin_resp.status != 200 || bin_resp.body.is_empty() {
        return Err(format!(
            "Falha ao baixar a atualização (HTTP {}).",
            bin_resp.status
        ));
    }

    // Verify SHA-256 against SHA256SUMS.txt if present in the release
    if let Some(ref sums_url) = info.checksums_url {
        let sums_resp = winhttp_get(sums_url, None, false)?;
        if sums_resp.status == 200 {
            let sums_text = String::from_utf8_lossy(&sums_resp.body);
            if let Some(expected_hash) = find_checksum_for_file(&sums_text, asset_name) {
                if !verify_sha256(&bin_resp.body, &expected_hash) {
                    return Err(
                        "Falha na verificação de integridade (SHA-256) do arquivo baixado."
                            .to_string(),
                    );
                }
            }
        }
    }

    if installed {
        let temp_setup = std::env::temp_dir().join(format!(
            "windows-qr-reader-setup-{}.exe",
            info.version
        ));
        std::fs::write(&temp_setup, &bin_resp.body)
            .map_err(|e| format!("Falha ao salvar instalador temporário: {e}"))?;

        Command::new(&temp_setup)
            .args([
                "/VERYSILENT",
                "/SUPPRESSMSGBOXES",
                "/NORESTART",
                "/CLOSEAPPLICATIONS",
                "/RESTARTAPPLICATIONS",
            ])
            .spawn()
            .map_err(|e| format!("Falha ao iniciar o instalador: {e}"))?;

        Ok(true)
    } else {
        let current_exe = std::env::current_exe()
            .map_err(|e| format!("Não foi possível localizar o executável atual: {e}"))?;
        let new_exe = append_ext(&current_exe, "new");
        let old_exe = append_ext(&current_exe, "old");

        std::fs::write(&new_exe, &bin_resp.body)
            .map_err(|e| format!("Falha ao gravar nova versão ao lado do executável: {e}"))?;

        if old_exe.exists() {
            let _ = std::fs::remove_file(&old_exe);
        }

        // On Windows, a running .exe can be renamed cleanly while executing
        if let Err(e) = std::fs::rename(&current_exe, &old_exe) {
            let _ = std::fs::remove_file(&new_exe);
            return Err(format!("Não foi possível substituir o executável atual: {e}"));
        }

        if let Err(e) = std::fs::rename(&new_exe, &current_exe) {
            let _ = std::fs::rename(&old_exe, &current_exe);
            return Err(format!("Falha ao mover nova versão: {e}"));
        }

        Command::new(&current_exe)
            .spawn()
            .map_err(|e| format!("Falha ao reiniciar o aplicativo atualizado: {e}"))?;

        Ok(true)
    }
}

fn append_ext(path: &Path, suffix: &str) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(".");
    os.push(suffix);
    PathBuf::from(os)
}

fn winhttp_get(
    url: &str,
    if_none_match: Option<&str>,
    github_api_headers: bool,
) -> Result<HttpResponse, String> {
    unsafe {
        let url_w = to_wide(url);
        let mut host_buf = vec![0u16; 256];
        let mut path_buf = vec![0u16; 2048];
        let mut extra_buf = vec![0u16; 1024];

        let mut comps: URL_COMPONENTS = std::mem::zeroed();
        comps.dwStructSize = std::mem::size_of::<URL_COMPONENTS>() as u32;
        comps.lpszHostName = host_buf.as_mut_ptr();
        comps.dwHostNameLength = host_buf.len() as u32;
        comps.lpszUrlPath = path_buf.as_mut_ptr();
        comps.dwUrlPathLength = path_buf.len() as u32;
        comps.lpszExtraInfo = extra_buf.as_mut_ptr();
        comps.dwExtraInfoLength = extra_buf.len() as u32;

        if WinHttpCrackUrl(url_w.as_ptr(), 0, 0, &mut comps) == 0 {
            return Err("URL inválida para verificação de atualização.".into());
        }

        let host = String::from_utf16_lossy(&host_buf[..comps.dwHostNameLength as usize]);
        let mut full_path = String::from_utf16_lossy(&path_buf[..comps.dwUrlPathLength as usize]);
        if comps.dwExtraInfoLength > 0 {
            full_path.push_str(&String::from_utf16_lossy(
                &extra_buf[..comps.dwExtraInfoLength as usize],
            ));
        }

        let ua = to_wide(&format!("windows-qr-reader/{CURRENT_VERSION}"));
        let h_session = WinHttpOpen(
            ua.as_ptr(),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            null(),
            null(),
            0,
        );
        if h_session.is_null() {
            return Err("Não foi possível iniciar sessão WinHTTP.".into());
        }

        WinHttpSetTimeouts(h_session, 10_000, 10_000, 15_000, 30_000);

        let host_w = to_wide(&host);
        let h_connect = WinHttpConnect(h_session, host_w.as_ptr(), comps.nPort, 0);
        if h_connect.is_null() {
            WinHttpCloseHandle(h_session);
            return Err("Falha ao conectar ao servidor de atualizações.".into());
        }

        let method = to_wide("GET");
        let path_w = to_wide(&full_path);
        let flags = if comps.nScheme == INTERNET_SCHEME_HTTPS {
            WINHTTP_FLAG_SECURE
        } else {
            0
        };
        let h_request = WinHttpOpenRequest(
            h_connect,
            method.as_ptr(),
            path_w.as_ptr(),
            null(),
            null(),
            null(),
            flags,
        );
        if h_request.is_null() {
            WinHttpCloseHandle(h_connect);
            WinHttpCloseHandle(h_session);
            return Err("Falha ao criar requisição HTTP.".into());
        }

        if github_api_headers {
            let hdr = to_wide("Accept: application/vnd.github+json\r\nX-GitHub-Api-Version: 2022-11-28\r\n");
            WinHttpAddRequestHeaders(
                h_request,
                hdr.as_ptr(),
                u32::MAX,
                WINHTTP_ADDREQ_FLAG_ADD | WINHTTP_ADDREQ_FLAG_REPLACE,
            );
        }

        if let Some(etag) = if_none_match {
            let hdr = to_wide(&format!("If-None-Match: {etag}\r\n"));
            WinHttpAddRequestHeaders(
                h_request,
                hdr.as_ptr(),
                u32::MAX,
                WINHTTP_ADDREQ_FLAG_ADD | WINHTTP_ADDREQ_FLAG_REPLACE,
            );
        }

        if WinHttpSendRequest(h_request, null(), 0, null(), 0, 0, 0) == 0
            || WinHttpReceiveResponse(h_request, null_mut()) == 0
        {
            WinHttpCloseHandle(h_request);
            WinHttpCloseHandle(h_connect);
            WinHttpCloseHandle(h_session);
            return Err("Sem conexão ou tempo esgotado ao contatar o GitHub.".into());
        }

        let mut status: u32 = 0;
        let mut status_len: u32 = std::mem::size_of::<u32>() as u32;
        WinHttpQueryHeaders(
            h_request,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            null(),
            &mut status as *mut u32 as *mut _,
            &mut status_len,
            null_mut(),
        );

        let mut etag_buf = vec![0u16; 256];
        let mut etag_bytes = (etag_buf.len() * 2) as u32;
        let etag = if WinHttpQueryHeaders(
            h_request,
            WINHTTP_QUERY_ETAG,
            null(),
            etag_buf.as_mut_ptr() as *mut _,
            &mut etag_bytes,
            null_mut(),
        ) != 0
        {
            let chars = (etag_bytes as usize) / 2;
            let s = String::from_utf16_lossy(&etag_buf[..chars]);
            let trimmed = s.trim_matches('\0').trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            }
        } else {
            None
        };

        let mut body = Vec::new();
        if status == 200 {
            const MAX_DOWNLOAD_BYTES: usize = 64 * 1024 * 1024;
            loop {
                let mut avail: u32 = 0;
                if WinHttpQueryDataAvailable(h_request, &mut avail) == 0 || avail == 0 {
                    break;
                }
                if body.len().saturating_add(avail as usize) > MAX_DOWNLOAD_BYTES {
                    WinHttpCloseHandle(h_request);
                    WinHttpCloseHandle(h_connect);
                    WinHttpCloseHandle(h_session);
                    return Err("Arquivo de atualização excedeu o limite permitido.".into());
                }
                let mut chunk = vec![0u8; avail as usize];
                let mut read: u32 = 0;
                if WinHttpReadData(
                    h_request,
                    chunk.as_mut_ptr() as *mut _,
                    avail,
                    &mut read,
                ) == 0
                    || read == 0
                {
                    break;
                }
                body.extend_from_slice(&chunk[..read as usize]);
            }
        }

        WinHttpCloseHandle(h_request);
        WinHttpCloseHandle(h_connect);
        WinHttpCloseHandle(h_session);

        Ok(HttpResponse { status, body, etag })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_semver_versions() {
        assert_eq!(parse_semver("v0.2.0"), Some((0, 2, 0)));
        assert_eq!(parse_semver("1.4.2-beta.1"), Some((1, 4, 2)));
        assert!(is_newer_version("v0.2.0", "0.1.0"));
        assert!(is_newer_version("v1.0.0", "0.9.9"));
        assert!(!is_newer_version("v0.1.0", "0.1.0"));
        assert!(!is_newer_version("v0.0.9", "0.1.0"));
        assert!(!is_newer_version("invalid", "0.1.0"));
    }

    #[test]
    fn parses_github_release_json_and_assets() {
        let sample = br###"{
            "tag_name": "v0.2.0",
            "html_url": "https://github.com/vluzrmos/windows-qr-reader/releases/tag/v0.2.0",
            "body": "## Novidades\n- Atualizacao automatica",
            "assets": [
                {
                    "name": "windows-qr-reader-portable-x64.exe",
                    "browser_download_url": "https://example.com/portable.exe"
                },
                {
                    "name": "windows-qr-reader-setup-x64.exe",
                    "browser_download_url": "https://example.com/setup.exe"
                },
                {
                    "name": "SHA256SUMS.txt",
                    "browser_download_url": "https://example.com/SHA256SUMS.txt"
                }
            ]
        }"###;

        let info = parse_release_json(sample).expect("should parse release JSON");
        assert_eq!(info.version, "0.2.0");
        assert_eq!(info.portable_url.as_deref(), Some("https://example.com/portable.exe"));
        assert_eq!(info.installer_url.as_deref(), Some("https://example.com/setup.exe"));
        assert_eq!(info.checksums_url.as_deref(), Some("https://example.com/SHA256SUMS.txt"));
    }

    #[test]
    fn verifies_sha256_and_checksums_file() {
        let data = b"hello qr-reader";
        let expected = "8b90d81d78f90f679f4f28fb24bb7f35eb63280a50e0e13c9036b99d048779c1";
        let mut hasher = Sha256::new();
        hasher.update(data);
        let actual: String = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect();
        assert!(verify_sha256(data, &actual));
        assert!(!verify_sha256(data, expected));

        let sums = format!(
            "{actual}  windows-qr-reader-portable-x64.exe\n{expected}  windows-qr-reader-setup-x64.exe\n"
        );
        assert_eq!(
            find_checksum_for_file(&sums, PORTABLE_ASSET_NAME).as_deref(),
            Some(actual.as_str())
        );
    }
}
