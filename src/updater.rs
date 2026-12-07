use std::path::{Path, PathBuf};
use std::process::Command;
use std::ptr::{null, null_mut};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Deserialize;
use sha2::{Digest, Sha256};
use windows_sys::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, GetLastError};
use windows_sys::Win32::Networking::WinHttp::{
    URL_COMPONENTS, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_ADDREQ_FLAG_ADD,
    WINHTTP_ADDREQ_FLAG_REPLACE, WINHTTP_FLAG_SECURE, WINHTTP_OPTION_REDIRECT_POLICY,
    WINHTTP_OPTION_REDIRECT_POLICY_NEVER, WINHTTP_QUERY_CUSTOM, WINHTTP_QUERY_ETAG,
    WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_LOCATION, WINHTTP_QUERY_RETRY_AFTER,
    WINHTTP_QUERY_STATUS_CODE, WinHttpAddRequestHeaders, WinHttpCloseHandle, WinHttpConnect,
    WinHttpCrackUrl, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryDataAvailable,
    WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest,
    WinHttpSetOption, WinHttpSetTimeouts,
};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_DWORD, REG_OPTION_NON_VOLATILE, REG_QWORD,
    REG_SZ, RegCloseKey, RegCreateKeyExW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};

use crate::win_util::to_wide;

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
const GITHUB_REPO_URL: &str = "https://github.com/vluzrmos/windows-qr-reader";
const GITHUB_WEB_LATEST_RELEASE_URL: &str =
    "https://github.com/vluzrmos/windows-qr-reader/releases/latest";
const GITHUB_API_LATEST_RELEASE_URL: &str =
    "https://api.github.com/repos/vluzrmos/windows-qr-reader/releases/latest";

const PORTABLE_ASSET_NAME: &str = "windows-qr-reader-portable-x64.exe";
const INSTALLER_ASSET_NAME: &str = "windows-qr-reader-setup-x64.exe";
const CHECKSUMS_ASSET_NAME: &str = "SHA256SUMS.txt";

const REG_SUBKEY: &str = "Software\\WindowsQrReader";
const REG_VALUE_AUTO_UPDATE: &str = "AutoUpdateCheck";
const REG_VALUE_LAST_UPDATE_CHECK: &str = "LastUpdateCheck";
const REG_VALUE_LAST_UPDATE_ETAG: &str = "LastUpdateEtag";
const REG_VALUE_UPDATE_BACKOFF_UNTIL: &str = "UpdateBackoffUntil";

pub const AUTO_CHECK_INTERVAL_SECS: u64 = 12 * 60 * 60;
const MIN_BACKOFF_SECS: u64 = 60;
const DEFAULT_BACKOFF_SECS: u64 = 3600;
const MAX_BACKOFF_SECS: u64 = 86_400;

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
    UpdateAvailable(UpdateInfo),
    UpToDate,
    Skipped,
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
    location: Option<String>,
    retry_after: Option<String>,
    rate_limit_reset: Option<String>,
}

fn read_reg_u64(value_name: &str) -> u64 {
    unsafe {
        let subkey = to_wide(REG_SUBKEY);
        let mut hkey: HKEY = null_mut();
        if RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_READ, &mut hkey) != 0 {
            return 0;
        }

        let val_name = to_wide(value_name);
        let mut val_type: u32 = 0;
        let mut buf = [0u8; 8];
        let mut data_len: u32 = buf.len() as u32;
        let rc = RegQueryValueExW(
            hkey,
            val_name.as_ptr(),
            null_mut(),
            &mut val_type,
            buf.as_mut_ptr(),
            &mut data_len,
        );
        RegCloseKey(hkey);

        if rc != 0 {
            return 0;
        }
        if val_type == REG_QWORD && data_len == 8 {
            u64::from_le_bytes(buf)
        } else if val_type == REG_DWORD && data_len == 4 {
            u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]) as u64
        } else {
            0
        }
    }
}

fn write_reg_u64(value_name: &str, value: u64) {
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

        let val_name = to_wide(value_name);
        let bytes = value.to_le_bytes();
        RegSetValueExW(
            hkey,
            val_name.as_ptr(),
            0,
            REG_QWORD,
            bytes.as_ptr(),
            bytes.len() as u32,
        );
        RegCloseKey(hkey);
    }
}

fn read_reg_string(value_name: &str) -> Option<String> {
    unsafe {
        let subkey = to_wide(REG_SUBKEY);
        let mut hkey: HKEY = null_mut();
        if RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_READ, &mut hkey) != 0 {
            return None;
        }

        let val_name = to_wide(value_name);
        let mut val_type: u32 = 0;
        let mut byte_len: u32 = 0;
        let rc = RegQueryValueExW(
            hkey,
            val_name.as_ptr(),
            null_mut(),
            &mut val_type,
            null_mut(),
            &mut byte_len,
        );
        if rc != 0 || val_type != REG_SZ || byte_len < 2 {
            RegCloseKey(hkey);
            return None;
        }

        let mut buf = vec![0u16; (byte_len as usize).div_ceil(2)];
        let rc2 = RegQueryValueExW(
            hkey,
            val_name.as_ptr(),
            null_mut(),
            &mut val_type,
            buf.as_mut_ptr() as *mut u8,
            &mut byte_len,
        );
        RegCloseKey(hkey);

        if rc2 != 0 || val_type != REG_SZ {
            return None;
        }

        let u16_len = (byte_len as usize / 2).min(buf.len());
        let s = String::from_utf16_lossy(&buf[..u16_len]);
        let trimmed = s.trim_matches('\0').trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    }
}

fn write_reg_string(value_name: &str, value: &str) {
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

        let val_name = to_wide(value_name);
        let wide = to_wide(value);
        RegSetValueExW(
            hkey,
            val_name.as_ptr(),
            0,
            REG_SZ,
            wide.as_ptr() as *const u8,
            (wide.len() * std::mem::size_of::<u16>()) as u32,
        );
        RegCloseKey(hkey);
    }
}

pub fn get_last_update_check() -> u64 {
    read_reg_u64(REG_VALUE_LAST_UPDATE_CHECK)
}

pub fn set_last_update_check(ts: u64) {
    write_reg_u64(REG_VALUE_LAST_UPDATE_CHECK, ts);
}

pub fn get_last_update_etag() -> Option<String> {
    read_reg_string(REG_VALUE_LAST_UPDATE_ETAG)
}

pub fn set_last_update_etag(etag: &str) {
    write_reg_string(REG_VALUE_LAST_UPDATE_ETAG, etag);
}

pub fn get_update_backoff_until() -> u64 {
    read_reg_u64(REG_VALUE_UPDATE_BACKOFF_UNTIL)
}

pub fn set_update_backoff_until(ts: u64) {
    write_reg_u64(REG_VALUE_UPDATE_BACKOFF_UNTIL, ts);
}

pub fn unix_now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn initial_check_delay_ms(pid: u32) -> u32 {
    (45 + (pid % 60)) * 1000
}

pub fn extract_tag_from_location(location: &str) -> Option<String> {
    let trimmed = location.trim();
    let without_fragment = trimmed.split('#').next().unwrap_or("");
    let without_query = without_fragment.split('?').next().unwrap_or("");
    let (_, after) = without_query.split_once("/releases/tag/")?;
    let tag = after.trim_end_matches('/');
    if tag.is_empty() || tag.contains('/') {
        None
    } else {
        Some(tag.to_string())
    }
}

pub fn build_download_url(tag: &str, asset_name: &str) -> String {
    format!("{GITHUB_REPO_URL}/releases/download/{}/{asset_name}", tag.trim())
}

pub fn build_fallback_update_info(tag: &str) -> UpdateInfo {
    let tag_clean = tag.trim();
    let version = tag_clean.trim_start_matches(['v', 'V']).to_string();
    UpdateInfo {
        version,
        tag_name: tag_clean.to_string(),
        html_url: format!("{GITHUB_REPO_URL}/releases/tag/{tag_clean}"),
        release_notes: String::new(),
        portable_url: Some(build_download_url(tag_clean, PORTABLE_ASSET_NAME)),
        installer_url: Some(build_download_url(tag_clean, INSTALLER_ASSET_NAME)),
        checksums_url: Some(build_download_url(tag_clean, CHECKSUMS_ASSET_NAME)),
    }
}

pub fn should_run_update_check(
    now: u64,
    last_check: u64,
    backoff_until: u64,
    manual: bool,
) -> bool {
    if manual {
        return true;
    }
    if now < backoff_until {
        return false;
    }
    if last_check == 0 {
        return true;
    }
    now.saturating_sub(last_check) >= AUTO_CHECK_INTERVAL_SECS
}

pub fn should_query_github_api(now: u64, backoff_until: u64) -> bool {
    now >= backoff_until
}

pub fn should_run_auto_check_now() -> bool {
    should_run_update_check(
        unix_now_secs(),
        get_last_update_check(),
        get_update_backoff_until(),
        false,
    )
}

pub fn compute_backoff_until(
    now: u64,
    retry_after: Option<&str>,
    rate_limit_reset: Option<&str>,
) -> u64 {
    if let Some(secs) = retry_after.and_then(|s| s.trim().parse::<u64>().ok()) {
        return now.saturating_add(secs.clamp(MIN_BACKOFF_SECS, MAX_BACKOFF_SECS));
    }
    if let Some(reset_ts) = rate_limit_reset.and_then(|s| s.trim().parse::<u64>().ok()) {
        if reset_ts > now {
            return reset_ts
                .saturating_add(5)
                .min(now.saturating_add(MAX_BACKOFF_SECS));
        }
    }
    now.saturating_add(DEFAULT_BACKOFF_SECS)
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

pub fn check_for_update(manual: bool) -> CheckOutcome {
    let now = unix_now_secs();
    let last_check = get_last_update_check();
    let backoff_until = get_update_backoff_until();

    if !should_run_update_check(now, last_check, backoff_until, manual) {
        return CheckOutcome::Skipped;
    }

    // Stage 1: Lightweight HEAD request without following redirects (0 API quota)
    let head_resp = match winhttp_request(
        "HEAD",
        GITHUB_WEB_LATEST_RELEASE_URL,
        None,
        false,
        false,
        false,
    ) {
        Ok(r) => r,
        Err(e) => return CheckOutcome::Error(e),
    };

    if head_resp.status == 403 || head_resp.status == 429 {
        let backoff = compute_backoff_until(
            now,
            head_resp.retry_after.as_deref(),
            head_resp.rate_limit_reset.as_deref(),
        );
        set_update_backoff_until(backoff);
        return CheckOutcome::Error(format!(
            "GitHub retornou HTTP {} ao verificar atualizações.",
            head_resp.status
        ));
    }

    if head_resp.status == 200 || head_resp.status == 404 {
        set_last_update_check(now);
        return CheckOutcome::UpToDate;
    }

    if matches!(head_resp.status, 301 | 302 | 303 | 307 | 308) {
        let Some(remote_tag) = head_resp
            .location
            .as_deref()
            .and_then(extract_tag_from_location)
        else {
            set_last_update_check(now);
            return CheckOutcome::UpToDate;
        };

        set_last_update_check(now);

        if !is_newer_version(&remote_tag, CURRENT_VERSION) {
            return CheckOutcome::UpToDate;
        }

        let fallback = build_fallback_update_info(&remote_tag);

        if !should_query_github_api(now, backoff_until) {
            return CheckOutcome::UpdateAvailable(fallback);
        }

        // Stage 2: Optional API enrichment using persisted ETag (never fails the update)
        let persisted_etag = get_last_update_etag();
        let api_resp = match winhttp_request(
            "GET",
            GITHUB_API_LATEST_RELEASE_URL,
            persisted_etag.as_deref(),
            true,
            true,
            true,
        ) {
            Ok(r) => r,
            Err(_) => return CheckOutcome::UpdateAvailable(fallback),
        };

        if api_resp.status == 403 || api_resp.status == 429 {
            let backoff = compute_backoff_until(
                now,
                api_resp.retry_after.as_deref(),
                api_resp.rate_limit_reset.as_deref(),
            );
            set_update_backoff_until(backoff);
            return CheckOutcome::UpdateAvailable(fallback);
        }

        if api_resp.status == 200 {
            if let Some(ref etag) = api_resp.etag {
                set_last_update_etag(etag);
            }
            if let Ok(mut enriched) = parse_release_json(&api_resp.body) {
                if is_newer_version(&enriched.tag_name, CURRENT_VERSION) {
                    if enriched.tag_name.eq_ignore_ascii_case(&remote_tag) {
                        enriched.portable_url = enriched.portable_url.or(fallback.portable_url);
                        enriched.installer_url = enriched.installer_url.or(fallback.installer_url);
                        enriched.checksums_url = enriched.checksums_url.or(fallback.checksums_url);
                    }
                    return CheckOutcome::UpdateAvailable(enriched);
                }
            }
        }

        return CheckOutcome::UpdateAvailable(fallback);
    }

    CheckOutcome::Error(format!(
        "GitHub retornou HTTP {} ao verificar atualizações.",
        head_resp.status
    ))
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

unsafe fn query_header_string(
    h_request: *mut core::ffi::c_void,
    info_level: u32,
    custom_name: Option<&str>,
) -> Option<String> {
    unsafe {
        let custom_wide = custom_name.map(to_wide);
        let name_ptr = custom_wide.as_ref().map_or(null(), |v| v.as_ptr());

        let mut buf = vec![0u16; 1024];
        let mut bytes = (buf.len() * std::mem::size_of::<u16>()) as u32;
        let mut ok = WinHttpQueryHeaders(
            h_request,
            info_level,
            name_ptr,
            buf.as_mut_ptr() as *mut _,
            &mut bytes,
            null_mut(),
        );
        if ok == 0 && GetLastError() == ERROR_INSUFFICIENT_BUFFER && bytes > 0 {
            buf.resize((bytes as usize / 2) + 2, 0);
            bytes = (buf.len() * std::mem::size_of::<u16>()) as u32;
            ok = WinHttpQueryHeaders(
                h_request,
                info_level,
                name_ptr,
                buf.as_mut_ptr() as *mut _,
                &mut bytes,
                null_mut(),
            );
        }
        if ok == 0 {
            return None;
        }
        let chars = ((bytes as usize) / 2).min(buf.len());
        let s = String::from_utf16_lossy(&buf[..chars]);
        let trimmed = s.trim_matches('\0').trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    }
}

fn winhttp_get(
    url: &str,
    if_none_match: Option<&str>,
    github_api_headers: bool,
) -> Result<HttpResponse, String> {
    winhttp_request("GET", url, if_none_match, github_api_headers, true, true)
}

fn winhttp_request(
    method_str: &str,
    url: &str,
    if_none_match: Option<&str>,
    github_api_headers: bool,
    follow_redirects: bool,
    read_body: bool,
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

        let method = to_wide(method_str);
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

        if !follow_redirects {
            let policy: u32 = WINHTTP_OPTION_REDIRECT_POLICY_NEVER;
            WinHttpSetOption(
                h_request as *const _,
                WINHTTP_OPTION_REDIRECT_POLICY,
                &policy as *const u32 as *const _,
                std::mem::size_of::<u32>() as u32,
            );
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

        let etag = query_header_string(h_request, WINHTTP_QUERY_ETAG, None);
        let location = query_header_string(h_request, WINHTTP_QUERY_LOCATION, None);
        let retry_after = query_header_string(h_request, WINHTTP_QUERY_RETRY_AFTER, None);
        let rate_limit_reset =
            query_header_string(h_request, WINHTTP_QUERY_CUSTOM, Some("X-RateLimit-Reset"));

        let mut body = Vec::new();
        if read_body && status == 200 {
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

        Ok(HttpResponse {
            status,
            body,
            etag,
            location,
            retry_after,
            rate_limit_reset,
        })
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

    #[test]
    fn extracts_tag_from_redirect_location() {
        assert_eq!(
            extract_tag_from_location(
                "https://github.com/vluzrmos/windows-qr-reader/releases/tag/v0.2.0"
            )
            .as_deref(),
            Some("v0.2.0")
        );
        assert_eq!(
            extract_tag_from_location(
                "https://github.com/vluzrmos/windows-qr-reader/releases/tag/v0.2.0/"
            )
            .as_deref(),
            Some("v0.2.0")
        );
        assert_eq!(
            extract_tag_from_location(
                "https://github.com/vluzrmos/windows-qr-reader/releases/tag/v0.2.0?utm_source=test"
            )
            .as_deref(),
            Some("v0.2.0")
        );
        assert_eq!(
            extract_tag_from_location(
                "https://github.com/vluzrmos/windows-qr-reader/releases/tag/v0.2.0#assets"
            )
            .as_deref(),
            Some("v0.2.0")
        );
        assert_eq!(
            extract_tag_from_location(
                "https://github.com/vluzrmos/windows-qr-reader/releases/tag/v0.2.0/?a=1#frag"
            )
            .as_deref(),
            Some("v0.2.0")
        );
        assert_eq!(
            extract_tag_from_location("/vluzrmos/windows-qr-reader/releases/tag/v1.0.0")
                .as_deref(),
            Some("v1.0.0")
        );
        assert_eq!(
            extract_tag_from_location("https://github.com/vluzrmos/windows-qr-reader/releases"),
            None
        );
        assert_eq!(
            extract_tag_from_location(
                "https://github.com/vluzrmos/windows-qr-reader/releases/tag/"
            ),
            None
        );
        assert_eq!(
            extract_tag_from_location(
                "https://github.com/vluzrmos/windows-qr-reader/releases/tag/?x=1"
            ),
            None
        );
        assert_eq!(
            extract_tag_from_location(
                "https://github.com/vluzrmos/windows-qr-reader/releases/tag/v0.2.0/extra"
            ),
            None
        );
    }

    #[test]
    fn builds_deterministic_fallback_update_info() {
        let info = build_fallback_update_info("v0.2.0");
        assert_eq!(info.version, "0.2.0");
        assert_eq!(info.tag_name, "v0.2.0");
        assert_eq!(
            info.html_url,
            "https://github.com/vluzrmos/windows-qr-reader/releases/tag/v0.2.0"
        );
        assert!(info.release_notes.is_empty());
        assert_eq!(
            info.portable_url.as_deref(),
            Some("https://github.com/vluzrmos/windows-qr-reader/releases/download/v0.2.0/windows-qr-reader-portable-x64.exe")
        );
        assert_eq!(
            info.installer_url.as_deref(),
            Some("https://github.com/vluzrmos/windows-qr-reader/releases/download/v0.2.0/windows-qr-reader-setup-x64.exe")
        );
        assert_eq!(
            info.checksums_url.as_deref(),
            Some("https://github.com/vluzrmos/windows-qr-reader/releases/download/v0.2.0/SHA256SUMS.txt")
        );
    }

    #[test]
    fn enforces_scheduling_window_backoff_and_manual_override() {
        let now = 1_700_000_000_u64;
        // First run (never checked)
        assert!(should_run_update_check(now, 0, 0, false));
        // Within 12h window
        assert!(!should_run_update_check(now, now - 43_199, 0, false));
        // Exactly at 12h boundary
        assert!(should_run_update_check(now, now - 43_200, 0, false));
        // Past 12h window
        assert!(should_run_update_check(now, now - 50_000, 0, false));
        // Active backoff blocks auto checks even if >12h elapsed
        assert!(!should_run_update_check(now, now - 50_000, now + 100, false));
        // Expired backoff allows auto check
        assert!(should_run_update_check(now, now - 50_000, now, false));
        // Manual check overrides 12h window and backoff gate
        assert!(should_run_update_check(now, now - 10, now + 3600, true));

        // API query gate
        assert!(!should_query_github_api(now, now + 1));
        assert!(should_query_github_api(now, now));
        assert!(should_query_github_api(now, 0));

        // Startup jitter: 45s + (pid % 60)s -> [45_000, 104_000] ms
        assert_eq!(initial_check_delay_ms(0), 45_000);
        assert_eq!(initial_check_delay_ms(59), 104_000);
        assert_eq!(initial_check_delay_ms(60), 45_000);
        assert_eq!(initial_check_delay_ms(125), 50_000);
    }

    #[test]
    fn computes_backoff_from_rate_limit_headers() {
        let now = 1_700_000_000_u64;
        // Retry-After normal, clamped low, clamped high, and takes precedence over X-RateLimit-Reset
        assert_eq!(
            compute_backoff_until(now, Some("120"), Some("1700001000")),
            now + 120
        );
        assert_eq!(compute_backoff_until(now, Some("10"), None), now + 60);
        assert_eq!(
            compute_backoff_until(now, Some("200000"), None),
            now + 86_400
        );

        // X-RateLimit-Reset future, far future, and past/equal
        assert_eq!(
            compute_backoff_until(now, None, Some(&(now + 600).to_string())),
            now + 605
        );
        assert_eq!(
            compute_backoff_until(now, None, Some(&(now + 100_000).to_string())),
            now + 86_400
        );
        assert_eq!(
            compute_backoff_until(now, None, Some(&now.to_string())),
            now + 3600
        );
        assert_eq!(
            compute_backoff_until(now, None, Some(&(now - 10).to_string())),
            now + 3600
        );

        // Missing or invalid headers -> fallback 1h
        assert_eq!(compute_backoff_until(now, None, None), now + 3600);
        assert_eq!(
            compute_backoff_until(now, Some("invalid"), Some("not-a-ts")),
            now + 3600
        );
    }
}
