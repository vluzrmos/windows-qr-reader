use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::Command;

use image::GrayImage;
use windows_sys::Win32::Foundation::HWND;

use crate::dialog::{DialogKind, DialogResult, show_modern_dialog};
use crate::tray::show_balloon;
use crate::win_util::open_url;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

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
            show_modern_dialog(
                DialogKind::Warning,
                "Leitor de QR Code",
                "Não foi possível abrir a imagem",
                &format!("Erro ao carregar o arquivo:\n{e}"),
                None,
                None,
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
            let res = show_modern_dialog(
                DialogKind::Link,
                "Leitor de QR Code — Link",
                "Link encontrado",
                &raw,
                Some(&raw),
                Some("Abrir no navegador"),
            );

            if res == DialogResult::PrimaryAction {
                open_url(&url);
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
            let default_copy = if wifi.password.is_empty() {
                wifi.ssid.clone()
            } else {
                wifi.password.clone()
            };

            let res = show_modern_dialog(
                DialogKind::Wifi,
                "Leitor de QR Code — Wi-Fi",
                &format!("Rede Wi-Fi: {}", wifi.ssid),
                &details,
                Some(&default_copy),
                Some("Adicionar rede Wi-Fi"),
            );

            if res == DialogResult::PrimaryAction {
                match add_wifi_profile(&wifi) {
                    Ok(msg) => {
                        show_balloon(hwnd, "Rede Wi-Fi adicionada", &msg);
                    }
                    Err(err) => {
                        show_modern_dialog(
                            DialogKind::Warning,
                            "Leitor de QR Code — Wi-Fi",
                            "Não foi possível adicionar a rede Wi-Fi",
                            &err,
                            None,
                            None,
                        );
                    }
                }
            }
        }
        QrContent::Text(text) => {
            show_modern_dialog(
                DialogKind::Text,
                "Leitor de QR Code — Conteúdo",
                "Conteúdo lido do QR Code",
                &text,
                Some(&text),
                None,
            );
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
    use qrcode::{Color, QrCode};

    /// Renders a real QR code into a grayscale image for end-to-end decoding tests.
    fn render_qr_gray(payload: &str, module_px: u32, quiet_zone: u32, inverted: bool) -> GrayImage {
        let code = QrCode::new(payload.as_bytes()).expect("payload should fit in QR code");
        let qr_w = code.width() as u32;
        let total = (qr_w + quiet_zone * 2) * module_px;

        let (dark_val, light_val) = if inverted { (245u8, 15u8) } else { (10u8, 250u8) };
        let mut img = GrayImage::from_pixel(total, total, image::Luma([light_val]));

        for y in 0..qr_w {
            for x in 0..qr_w {
                if code[(x as usize, y as usize)] == Color::Dark {
                    let px_x = (x + quiet_zone) * module_px;
                    let px_y = (y + quiet_zone) * module_px;
                    for dy in 0..module_px {
                        for dx in 0..module_px {
                            img.put_pixel(px_x + dx, px_y + dy, image::Luma([dark_val]));
                        }
                    }
                }
            }
        }
        img
    }

    fn decode_and_parse(payload: &str) -> QrContent {
        let img = render_qr_gray(payload, 6, 4, false);
        let decoded = decode_qr_from_gray(&img)
            .unwrap_or_else(|| panic!("failed to decode QR for payload: {payload}"));
        assert_eq!(decoded, payload);
        parse_qr_content(&decoded)
    }

    // --- Links / URLs ---

    #[test]
    fn decodes_and_parses_links() {
        assert_eq!(
            decode_and_parse("https://example.com/path?a=1&b=2#sec"),
            QrContent::Link {
                raw: "https://example.com/path?a=1&b=2#sec".into(),
                url: "https://example.com/path?a=1&b=2#sec".into(),
            }
        );
        assert_eq!(
            decode_and_parse("http://localhost:8080/health"),
            QrContent::Link {
                raw: "http://localhost:8080/health".into(),
                url: "http://localhost:8080/health".into(),
            }
        );
        assert_eq!(
            decode_and_parse("www.google.com"),
            QrContent::Link {
                raw: "www.google.com".into(),
                url: "https://www.google.com".into(),
            }
        );
        assert_eq!(
            decode_and_parse("HTTPS://RUST-LANG.ORG"),
            QrContent::Link {
                raw: "HTTPS://RUST-LANG.ORG".into(),
                url: "HTTPS://RUST-LANG.ORG".into(),
            }
        );
    }

    // --- Wi-Fi ---

    #[test]
    fn decodes_and_parses_wifi_wpa_with_escapes() {
        let raw = r"WIFI:T:WPA;S:Minha\;Rede;P:s3nha\:123\\!;H:true;;";
        assert_eq!(
            decode_and_parse(raw),
            QrContent::Wifi(WifiConfig {
                ssid: "Minha;Rede".into(),
                password: "s3nha:123\\!".into(),
                auth_type: "WPA".into(),
                hidden: true,
            })
        );
    }

    #[test]
    fn decodes_and_parses_wifi_variants() {
        // Open network (nopass)
        assert_eq!(
            decode_and_parse("WIFI:T:nopass;S:CafePublico;;"),
            QrContent::Wifi(WifiConfig {
                ssid: "CafePublico".into(),
                password: "".into(),
                auth_type: "nopass".into(),
                hidden: false,
            })
        );

        // WPA3 / SAE
        assert_eq!(
            decode_and_parse("WIFI:T:WPA3;S:Escritorio5G;P:S3nhaForte!2026;H:false;;"),
            QrContent::Wifi(WifiConfig {
                ssid: "Escritorio5G".into(),
                password: "S3nhaForte!2026".into(),
                auth_type: "WPA3".into(),
                hidden: false,
            })
        );

        // WEP
        assert_eq!(
            decode_and_parse("WIFI:T:WEP;S:LegacyNet;P:1234567890;;"),
            QrContent::Wifi(WifiConfig {
                ssid: "LegacyNet".into(),
                password: "1234567890".into(),
                auth_type: "WEP".into(),
                hidden: false,
            })
        );

        // Lowercase prefix and omitted T: (defaults to WPA when password is present)
        assert_eq!(
            decode_and_parse("wifi:S:Casa;P:minhasenha;;"),
            QrContent::Wifi(WifiConfig {
                ssid: "Casa".into(),
                password: "minhasenha".into(),
                auth_type: "WPA".into(),
                hidden: false,
            })
        );
    }

    #[test]
    fn wifi_without_ssid_falls_back_to_text() {
        let raw = "WIFI:T:WPA;P:12345678;;";
        assert_eq!(decode_and_parse(raw), QrContent::Text(raw.into()));
    }

    #[test]
    fn builds_valid_wlan_xml_for_all_security_types() {
        // WPA2 with XML special chars
        let wpa2 = WifiConfig {
            ssid: "Cafe & WiFi".into(),
            password: "pass<123>\"'".into(),
            auth_type: "WPA".into(),
            hidden: false,
        };
        let xml = build_wlan_profile_xml(&wpa2);
        assert!(xml.contains("<name>Cafe &amp; WiFi</name>"));
        assert!(xml.contains("<keyMaterial>pass&lt;123&gt;&quot;&apos;</keyMaterial>"));
        assert!(xml.contains("<authentication>WPA2PSK</authentication>"));
        assert!(xml.contains("<encryption>AES</encryption>"));
        assert!(!xml.contains("<nonBroadcast>true</nonBroadcast>"));

        // WPA3 hidden
        let wpa3 = WifiConfig {
            ssid: "Secreta".into(),
            password: "ultra-secret-password".into(),
            auth_type: "WPA3".into(),
            hidden: true,
        };
        let xml3 = build_wlan_profile_xml(&wpa3);
        assert!(xml3.contains("<authentication>WPA3SAE</authentication>"));
        assert!(xml3.contains("<nonBroadcast>true</nonBroadcast>"));

        // WEP
        let wep = WifiConfig {
            ssid: "OldRouter".into(),
            password: "ABCDE".into(),
            auth_type: "WEP".into(),
            hidden: false,
        };
        let xml_wep = build_wlan_profile_xml(&wep);
        assert!(xml_wep.contains("<encryption>WEP</encryption>"));
        assert!(xml_wep.contains("<keyType>networkKey</keyType>"));

        // Open network
        let open = WifiConfig {
            ssid: "Livre".into(),
            password: "".into(),
            auth_type: "nopass".into(),
            hidden: false,
        };
        let xml_open = build_wlan_profile_xml(&open);
        assert!(xml_open.contains("<authentication>open</authentication>"));
        assert!(xml_open.contains("<encryption>none</encryption>"));
        assert!(!xml_open.contains("<sharedKey>"));
    }

    // --- Telefone ---

    #[test]
    fn decodes_phone_qr_codes() {
        for payload in ["tel:+5511999998888", "TEL:+1-800-555-0199"] {
            assert_eq!(decode_and_parse(payload), QrContent::Text(payload.into()));
        }
    }

    // --- E-mail ---

    #[test]
    fn decodes_email_qr_codes() {
        let mailto = "mailto:contato@exemplo.com?subject=Orcamento&body=Ola%20equipe";
        assert_eq!(decode_and_parse(mailto), QrContent::Text(mailto.into()));

        let matmsg = "MATMSG:TO:suporte@exemplo.com;SUB:Duvida;BODY:Preciso de ajuda;;";
        assert_eq!(decode_and_parse(matmsg), QrContent::Text(matmsg.into()));
    }

    // --- SMS ---

    #[test]
    fn decodes_sms_qr_code() {
        let sms = "SMSTO:+5511988887777:Ola, tudo bem?";
        assert_eq!(decode_and_parse(sms), QrContent::Text(sms.into()));
    }

    // --- Contatos (vCard e MeCard) ---

    #[test]
    fn decodes_vcard_and_mecard_qr_codes() {
        let vcard = "BEGIN:VCARD\nVERSION:3.0\nN:Silva;João;;;\nFN:João Silva\nTEL;TYPE=CELL:+5511912345678\nEMAIL:joao@exemplo.com\nEND:VCARD";
        assert_eq!(decode_and_parse(vcard), QrContent::Text(vcard.into()));

        let mecard = "MECARD:N:Souza,Maria;TEL:+5521987654321;EMAIL:maria@exemplo.com;;";
        assert_eq!(decode_and_parse(mecard), QrContent::Text(mecard.into()));
    }

    // --- Geolocalização ---

    #[test]
    fn decodes_geo_qr_code() {
        let geo = "geo:-23.550520,-46.633308?q=Praca+da+Se";
        assert_eq!(decode_and_parse(geo), QrContent::Text(geo.into()));
    }

    // --- PIX (BR Code / EMVCo) ---

    #[test]
    fn decodes_pix_brcode_qr_code() {
        let pix = "00020126360014br.gov.bcb.pix0114+5511999998888520400005303986540510.005802BR5913Fulano de Tal6009Sao Paulo62070503***63041D3D";
        assert_eq!(decode_and_parse(pix), QrContent::Text(pix.into()));
    }

    // --- Evento de calendário (iCalendar) ---

    #[test]
    fn decodes_calendar_event_qr_code() {
        let vevent = "BEGIN:VEVENT\nSUMMARY:Reunião de Projeto\nDTSTART:20261210T140000Z\nDTEND:20261210T150000Z\nLOCATION:Sala 3\nEND:VEVENT";
        assert_eq!(decode_and_parse(vevent), QrContent::Text(vevent.into()));
    }

    // --- Texto Unicode / JSON ---

    #[test]
    fn decodes_unicode_text_and_json_qr_codes() {
        let pt = "Atenção: promoção válida até amanhã (100% grátis)!";
        assert_eq!(decode_and_parse(pt), QrContent::Text(pt.into()));

        let json = r#"{"id":42,"ativo":true,"nome":"QR Reader"}"#;
        assert_eq!(decode_and_parse(json), QrContent::Text(json.into()));
    }

    // --- Condições visuais (modo escuro / invertido, QR pequeno, imagem vazia) ---

    #[test]
    fn decodes_inverted_dark_mode_qr_code() {
        let payload = "https://github.com/rust-lang/rust";
        let inverted_img = render_qr_gray(payload, 6, 4, true);
        let decoded = decode_qr_from_gray(&inverted_img)
            .expect("should decode inverted (light-on-dark) QR code");
        assert_eq!(decoded, payload);
    }

    #[test]
    fn decodes_small_low_res_qr_code() {
        let payload = "tel:+5511999998888";
        let tiny_img = render_qr_gray(payload, 2, 2, false);
        let decoded = decode_qr_from_gray(&tiny_img)
            .expect("should decode small QR code via 2x upscale");
        assert_eq!(decoded, payload);
    }

    #[test]
    fn returns_none_for_blank_image() {
        let blank = GrayImage::from_pixel(200, 200, image::Luma([240u8]));
        assert_eq!(decode_qr_from_gray(&blank), None);
    }
}
