use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::Command;

use image::GrayImage;
use windows_sys::Win32::Foundation::HWND;

use crate::tray::show_balloon;
use crate::win_util::{copy_to_clipboard, open_url, show_task_dialog};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

const BTN_PRIMARY: i32 = 100;
const BTN_COPY: i32 = 101;
const BTN_CLOSE: i32 = 102;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WifiConfig {
    pub ssid: String,
    pub password: String,
    pub auth_type: String,
    pub hidden: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QrContent {
    Link { raw: String, url: String },
    Wifi(WifiConfig),
    Text(String),
}

pub fn process_image_file(hwnd: HWND, path: &Path) {
    match image::open(path) {
        Ok(img) => {
            let gray = img.to_luma8();
            process_gray_image(hwnd, &gray);
        }
        Err(e) => {
            show_task_dialog(
                hwnd,
                "Leitor de QR Code",
                "Não foi possível abrir a imagem",
                &format!("Erro ao carregar o arquivo:\n{e}"),
                &[(BTN_CLOSE, "Fechar")],
                true,
            );
        }
    }
}

pub fn process_gray_image(hwnd: HWND, gray: &GrayImage) {
    match decode_qr_from_gray(gray) {
        Some(raw) => {
            let content = parse_qr_content(&raw);
            handle_qr_content(hwnd, content);
        }
        None => {
            show_balloon(
                hwnd,
                "Leitor de QR Code",
                "Nenhum QR Code foi encontrado na imagem selecionada.",
            );
        }
    }
}

pub fn decode_qr_from_gray(gray: &GrayImage) -> Option<String> {
    if let Some(text) = try_decode(gray) {
        return Some(text);
    }

    // Retry inverted (for light-on-dark QR codes)
    let inverted = invert_gray(gray);
    if let Some(text) = try_decode(&inverted) {
        return Some(text);
    }

    // Retry 2x upscaled for small on-screen QR codes
    if gray.width() < 600 && gray.height() < 600 {
        let up = upscale_2x(gray);
        if let Some(text) = try_decode(&up) {
            return Some(text);
        }
        let up_inv = invert_gray(&up);
        if let Some(text) = try_decode(&up_inv) {
            return Some(text);
        }
    }

    None
}

fn try_decode(gray: &GrayImage) -> Option<String> {
    let mut prepared = rqrr::PreparedImage::prepare(gray.clone());
    let grids = prepared.detect_grids();
    for grid in grids {
        if let Ok((_meta, content)) = grid.decode() {
            if !content.is_empty() {
                return Some(content);
            }
        }
    }
    None
}

fn invert_gray(gray: &GrayImage) -> GrayImage {
    let mut out = gray.clone();
    for p in out.pixels_mut() {
        p.0[0] = 255 - p.0[0];
    }
    out
}

fn upscale_2x(gray: &GrayImage) -> GrayImage {
    let (w, h) = gray.dimensions();
    let mut out = GrayImage::new(w * 2, h * 2);
    for y in 0..h {
        for x in 0..w {
            let p = *gray.get_pixel(x, y);
            out.put_pixel(x * 2, y * 2, p);
            out.put_pixel(x * 2 + 1, y * 2, p);
            out.put_pixel(x * 2, y * 2 + 1, p);
            out.put_pixel(x * 2 + 1, y * 2 + 1, p);
        }
    }
    out
}

pub fn parse_qr_content(raw: &str) -> QrContent {
    let trimmed = raw.trim();

    if let Some(wifi) = parse_wifi_qr(trimmed) {
        return QrContent::Wifi(wifi);
    }

    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        return QrContent::Link {
            raw: trimmed.to_string(),
            url: trimmed.to_string(),
        };
    }
    if lower.starts_with("www.") && !trimmed.contains(char::is_whitespace) {
        return QrContent::Link {
            raw: trimmed.to_string(),
            url: format!("https://{trimmed}"),
        };
    }

    QrContent::Text(trimmed.to_string())
}

pub fn parse_wifi_qr(input: &str) -> Option<WifiConfig> {
    let body = input
        .strip_prefix("WIFI:")
        .or_else(|| input.strip_prefix("wifi:"))?;

    let mut ssid = String::new();
    let mut password = String::new();
    let mut auth_type = String::new();
    let mut hidden = false;

    let mut chars = body.chars().peekable();
    while chars.peek().is_some() {
        // Read key until ':'
        let mut key = String::new();
        while let Some(&c) = chars.peek() {
            chars.next();
            if c == ':' {
                break;
            }
            if c == ';' {
                key.clear();
                break;
            }
            key.push(c);
        }

        if key.is_empty() {
            continue;
        }

        // Read value until unescaped ';'
        let mut val = String::new();
        while let Some(c) = chars.next() {
            if c == '\\' {
                if let Some(escaped) = chars.next() {
                    val.push(escaped);
                }
            } else if c == ';' {
                break;
            } else {
                val.push(c);
            }
        }

        match key.to_ascii_uppercase().as_str() {
            "S" => ssid = val,
            "P" => password = val,
            "T" => auth_type = val,
            "H" => hidden = val.eq_ignore_ascii_case("true"),
            _ => {}
        }
    }

    if ssid.is_empty() {
        return None;
    }

    if auth_type.is_empty() {
        auth_type = if password.is_empty() {
            "nopass".to_string()
        } else {
            "WPA".to_string()
        };
    }

    Some(WifiConfig {
        ssid,
        password,
        auth_type,
        hidden,
    })
}

fn handle_qr_content(hwnd: HWND, content: QrContent) {
    match content {
        QrContent::Link { raw, url } => {
            let btn = show_task_dialog(
                hwnd,
                "QR Code — Link",
                "Link encontrado",
                &raw,
                &[
                    (BTN_PRIMARY, "Abrir no navegador"),
                    (BTN_COPY, "Copiar para área de transferência"),
                    (BTN_CLOSE, "Fechar"),
                ],
                false,
            );

            match btn {
                BTN_PRIMARY => open_url(&url),
                BTN_COPY => {
                    if copy_to_clipboard(&raw).is_ok() {
                        show_balloon(
                            hwnd,
                            "Link copiado",
                            "O link foi copiado para a área de transferência.",
                        );
                    }
                }
                _ => {}
            }
        }
        QrContent::Wifi(wifi) => {
            let pass_display = if wifi.password.is_empty() {
                "(sem senha)".to_string()
            } else {
                wifi.password.clone()
            };
            let hidden_line = if wifi.hidden {
                "\nRede oculta: Sim"
            } else {
                ""
            };
            let details = format!(
                "Rede (SSID): {}\nSegurança: {}\nSenha: {}{}",
                wifi.ssid, wifi.auth_type, pass_display, hidden_line
            );

            let btn = show_task_dialog(
                hwnd,
                "QR Code — Wi-Fi",
                &format!("Rede Wi-Fi: {}", wifi.ssid),
                &details,
                &[
                    (BTN_PRIMARY, "Adicionar rede Wi-Fi"),
                    (BTN_COPY, "Copiar para área de transferência"),
                    (BTN_CLOSE, "Fechar"),
                ],
                false,
            );

            match btn {
                BTN_PRIMARY => match add_wifi_profile(&wifi) {
                    Ok(msg) => {
                        show_balloon(hwnd, "Rede Wi-Fi adicionada", &msg);
                    }
                    Err(err) => {
                        show_task_dialog(
                            hwnd,
                            "QR Code — Wi-Fi",
                            "Não foi possível adicionar a rede Wi-Fi",
                            &err,
                            &[(BTN_CLOSE, "Fechar")],
                            true,
                        );
                    }
                },
                BTN_COPY => {
                    let text_to_copy = if wifi.password.is_empty() {
                        wifi.ssid.clone()
                    } else {
                        wifi.password.clone()
                    };
                    if copy_to_clipboard(&text_to_copy).is_ok() {
                        let msg = if wifi.password.is_empty() {
                            format!("Nome da rede \"{}\" copiado.", wifi.ssid)
                        } else {
                            format!("Senha da rede \"{}\" copiada para a área de transferência.", wifi.ssid)
                        };
                        show_balloon(hwnd, "Wi-Fi copiado", &msg);
                    }
                }
                _ => {}
            }
        }
        QrContent::Text(text) => {
            let btn = show_task_dialog(
                hwnd,
                "QR Code — Conteúdo",
                "Conteúdo lido do QR Code",
                &text,
                &[
                    (BTN_COPY, "Copiar para área de transferência"),
                    (BTN_CLOSE, "Fechar"),
                ],
                false,
            );

            if btn == BTN_COPY && copy_to_clipboard(&text).is_ok() {
                show_balloon(
                    hwnd,
                    "Conteúdo copiado",
                    "O texto do QR Code foi copiado para a área de transferência.",
                );
            }
        }
    }
}

fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(c),
        }
    }
    out
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0F) as usize] as char);
    }
    out
}

pub fn build_wlan_profile_xml(wifi: &WifiConfig) -> String {
    let ssid_xml = xml_escape(&wifi.ssid);
    let ssid_hex = hex_encode(wifi.ssid.as_bytes());
    let non_broadcast = if wifi.hidden {
        "\n    <nonBroadcast>true</nonBroadcast>"
    } else {
        ""
    };

    let auth_upper = wifi.auth_type.to_ascii_uppercase();
    let (auth, encryption, key_xml) = if auth_upper == "NOPASS" || wifi.password.is_empty() {
        ("open", "none", String::new())
    } else if auth_upper == "WEP" {
        (
            "open",
            "WEP",
            format!(
                "\n      <sharedKey>\n        <keyType>networkKey</keyType>\n        <protected>false</protected>\n        <keyMaterial>{}</keyMaterial>\n      </sharedKey>",
                xml_escape(&wifi.password)
            ),
        )
    } else if auth_upper.contains("WPA3") || auth_upper.contains("SAE") {
        (
            "WPA3SAE",
            "AES",
            format!(
                "\n      <sharedKey>\n        <keyType>passPhrase</keyType>\n        <protected>false</protected>\n        <keyMaterial>{}</keyMaterial>\n      </sharedKey>",
                xml_escape(&wifi.password)
            ),
        )
    } else {
        (
            "WPA2PSK",
            "AES",
            format!(
                "\n      <sharedKey>\n        <keyType>passPhrase</keyType>\n        <protected>false</protected>\n        <keyMaterial>{}</keyMaterial>\n      </sharedKey>",
                xml_escape(&wifi.password)
            ),
        )
    };

    format!(
        r#"<?xml version="1.0"?>
<WLANProfile xmlns="http://www.microsoft.com/networking/WLAN/profile/v1">
  <name>{ssid_xml}</name>
  <SSIDConfig>
    <SSID>
      <hex>{ssid_hex}</hex>
      <name>{ssid_xml}</name>
    </SSID>{non_broadcast}
  </SSIDConfig>
  <connectionType>ESS</connectionType>
  <connectionMode>auto</connectionMode>
  <MSM>
    <security>
      <authEncryption>
        <authentication>{auth}</authentication>
        <encryption>{encryption}</encryption>
        <useOneX>false</useOneX>
      </authEncryption>{key_xml}
    </security>
  </MSM>
</WLANProfile>
"#
    )
}

fn add_wifi_profile(wifi: &WifiConfig) -> Result<String, String> {
    let xml = build_wlan_profile_xml(wifi);
    let temp_path = std::env::temp_dir().join(format!(
        "qr-reader-wifi-{}.xml",
        std::process::id()
    ));

    std::fs::write(&temp_path, xml.as_bytes())
        .map_err(|e| format!("Falha ao criar arquivo temporário de perfil Wi-Fi: {e}"))?;

    let add_arg = format!("filename={}", temp_path.display());
    let output = Command::new("netsh")
        .args(["wlan", "add", "profile", &add_arg, "user=current"])
        .creation_flags(CREATE_NO_WINDOW)
        .output();

    // Always clean up temporary XML containing the password
    let _ = std::fs::remove_file(&temp_path);

    let output = output.map_err(|e| format!("Falha ao executar netsh: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        return Err(format!(
            "O Windows retornou um erro ao adicionar o perfil Wi-Fi:\n{}{}",
            stdout.trim(),
            if stderr.trim().is_empty() {
                String::new()
            } else {
                format!("\n{}", stderr.trim())
            }
        ));
    }

    // Attempt to connect right away (non-fatal if adapter is out of range)
    let name_arg = format!("name={}", wifi.ssid);
    let _ = Command::new("netsh")
        .args(["wlan", "connect", &name_arg])
        .creation_flags(CREATE_NO_WINDOW)
        .output();

    Ok(format!(
        "A rede \"{}\" foi adicionada ao Windows.",
        wifi.ssid
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_links() {
        assert_eq!(
            parse_qr_content("https://example.com/test"),
            QrContent::Link {
                raw: "https://example.com/test".into(),
                url: "https://example.com/test".into()
            }
        );
        assert_eq!(
            parse_qr_content("www.google.com"),
            QrContent::Link {
                raw: "www.google.com".into(),
                url: "https://www.google.com".into()
            }
        );
    }

    #[test]
    fn parses_wifi_with_escapes() {
        let raw = r"WIFI:T:WPA;S:Minha\;Rede;P:s3nha\:123\\!;H:true;;";
        let parsed = parse_qr_content(raw);
        assert_eq!(
            parsed,
            QrContent::Wifi(WifiConfig {
                ssid: "Minha;Rede".into(),
                password: "s3nha:123\\!".into(),
                auth_type: "WPA".into(),
                hidden: true,
            })
        );
    }

    #[test]
    fn builds_valid_wlan_xml() {
        let cfg = WifiConfig {
            ssid: "Cafe & WiFi".into(),
            password: "pass<123>".into(),
            auth_type: "WPA".into(),
            hidden: false,
        };
        let xml = build_wlan_profile_xml(&cfg);
        assert!(xml.contains("<name>Cafe &amp; WiFi</name>"));
        assert!(xml.contains("<keyMaterial>pass&lt;123&gt;</keyMaterial>"));
        assert!(xml.contains("<authentication>WPA2PSK</authentication>"));
    }
}
