//! Built-in QR code and barcode scanning + QR card generation via `rxing`.

use anyhow::Result;
use image::RgbaImage;
use notify_rust::Notification;
use rxing::{BarcodeFormat, DecodeHints, EncodeHintValue, EncodeHints, MultiFormatWriter, Writer};

pub fn is_available() -> bool {
    true
}

pub fn decode_image(image: &RgbaImage) -> Result<Option<String>> {
    let width = image.width();
    let height = image.height();
    if width == 0 || height == 0 {
        return Ok(None);
    }

    let luma = rgba_to_luma(image);
    let mut hints = DecodeHints {
        TryHarder: Some(true),
        AlsoInverted: Some(true),
        ..Default::default()
    };

    let mut texts = Vec::new();
    if let Ok(results) =
        rxing::helpers::detect_multiple_in_luma_with_hints(luma.clone(), width, height, &mut hints)
    {
        for result in results {
            let text = clean_decoded_text(result.getText());
            if !text.is_empty() && !texts.contains(&text) {
                texts.push(text);
            }
        }
    }

    // Fallback to filtered single-code reader for rotated or noisy captures.
    if texts.is_empty()
        && let Ok(result) = rxing::helpers::detect_in_luma_filtered_with_hints(
            luma, width, height, None, &mut hints,
        )
    {
        let text = clean_decoded_text(result.getText());
        if !text.is_empty() {
            texts.push(text);
        }
    }

    if texts.is_empty() {
        Ok(None)
    } else {
        Ok(Some(texts.join("\n")))
    }
}

/// Practical UTF-8 byte ceiling so generated QR codes stay reliably encodable and phone-scannable.
pub const MAX_QR_CONTENT_BYTES: usize = 1024;

/// Generates a crisp square QR code image on exact integer module boundaries
/// with a standard 4-module quiet zone and no caption text.
pub fn encode_qr_card(text: &str) -> Result<RgbaImage> {
    let content = text.trim();
    anyhow::ensure!(!content.is_empty(), "二维码内容不能为空");
    let byte_len = content.len();
    anyhow::ensure!(
        byte_len <= MAX_QR_CONTENT_BYTES,
        "二维码内容过长（{byte_len} / {MAX_QR_CONTENT_BYTES} 字节），请精简或切换为文本浮卡"
    );
    let hints = EncodeHints::default().with(EncodeHintValue::Margin("0".to_string()));
    let matrix = MultiFormatWriter
        .encode_with_hints(content, &BarcodeFormat::QR_CODE, 0, 0, &hints)
        .map_err(|e| anyhow::anyhow!("生成二维码失败: {e}"))?;

    const QUIET_MODULES: u32 = 4;
    let raw_w = matrix.getWidth();
    let raw_h = matrix.getHeight();
    let total_modules = raw_w.max(raw_h) + QUIET_MODULES * 2;
    // 10px/module yields exact integer logical pixels on 1.0x, 1.25x, and 2.0x displays for V1–V5.
    let module_px = if total_modules <= 45 {
        10
    } else {
        (400 / total_modules).max(4)
    };
    let side = total_modules * module_px;
    let ox = (total_modules - raw_w) / 2;
    let oy = (total_modules - raw_h) / 2;

    let fg = image::Rgba([20, 23, 31, 255]);
    let mut img = RgbaImage::from_pixel(side, side, image::Rgba([255, 255, 255, 255]));
    for y in 0..raw_h {
        for x in 0..raw_w {
            if matrix.get(x, y) {
                let px0 = (ox + x) * module_px;
                let py0 = (oy + y) * module_px;
                for dy in 0..module_px {
                    for dx in 0..module_px {
                        img.put_pixel(px0 + dx, py0 + dy, fg);
                    }
                }
            }
        }
    }

    Ok(img)
}

fn rgba_to_luma(image: &RgbaImage) -> Vec<u8> {
    let mut luma = Vec::with_capacity((image.width() * image.height()) as usize);
    for [r, g, b, a] in image.pixels().map(|p| p.0) {
        // Composite transparency onto white so dark QR modules over alpha stay high-contrast.
        let alpha = a as u32;
        let inv = 255 - alpha;
        let r = (r as u32 * alpha + 255 * inv) / 255;
        let g = (g as u32 * alpha + 255 * inv) / 255;
        let b = (b as u32 * alpha + 255 * inv) / 255;
        luma.push(((77 * r + 150 * g + 29 * b) >> 8) as u8);
    }
    luma
}

pub fn scan_and_notify(
    image: &RgbaImage,
    show_notification: bool,
    timeout_ms: u32,
) -> Result<Option<String>> {
    let Some(decoded) = decode_image(image)? else {
        if show_notification {
            let _ = Notification::new()
                .summary("未识别到二维码")
                .body("选区内没有可解码的二维码或条形码")
                .timeout(timeout_ms as i32)
                .appname("Slate")
                .show();
        }
        return Ok(None);
    };

    let _ = crate::clipboard::copy_text_to_clipboard(&decoded);

    if show_notification {
        let preview = truncate_preview(&decoded, 120);
        if is_http_url(&decoded) {
            crate::notify::spawn_url_notification(
                "二维码链接已复制",
                &preview,
                &decoded,
                timeout_ms,
            );
        } else {
            let _ = Notification::new()
                .summary("二维码内容已复制")
                .body(&preview)
                .timeout(timeout_ms as i32)
                .appname("Slate")
                .show();
        }
    }

    Ok(Some(decoded))
}

fn clean_decoded_text(raw: &str) -> String {
    raw.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn is_http_url(text: &str) -> bool {
    let t = text.trim();
    if t.is_empty() || t.chars().any(|c| c.is_ascii_control() || c.is_whitespace()) {
        return false;
    }
    let rest = if t.len() >= 8 && t[..8].eq_ignore_ascii_case("https://") {
        &t[8..]
    } else if t.len() >= 7 && t[..7].eq_ignore_ascii_case("http://") {
        &t[7..]
    } else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    !host.is_empty() && !host.starts_with(':')
}

fn truncate_preview(text: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for (idx, ch) in text.chars().enumerate() {
        if idx >= max_chars {
            out.push('…');
            break;
        }
        out.push(ch);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_and_url_detection_handle_multiline_and_links() {
        assert_eq!(
            clean_decoded_text("  https://example.com/a  \n"),
            "https://example.com/a"
        );
        assert!(is_http_url("https://example.com/path?q=1"));
        assert!(is_http_url("HTTPS://Example.COM/path"));
        assert!(is_http_url("http://localhost:8080"));
        assert!(!is_http_url("https://"));
        assert!(!is_http_url("https:///only-path"));
        assert!(!is_http_url("https://a.com/has space"));
        assert!(!is_http_url("https://a.com\nhttps://b.com"));
        assert!(!is_http_url("WIFI:S:Home;T:WPA;P:pass;;"));
    }

    #[test]
    fn built_in_decoder_reads_qr_inverted_qr_and_returns_none_for_blank() {
        use rxing::{BarcodeFormat, MultiFormatWriter, Writer};

        let writer = MultiFormatWriter;
        let matrix = writer
            .encode(
                "https://example.com/slate-qr",
                &BarcodeFormat::QR_CODE,
                220,
                220,
            )
            .unwrap();
        let w = matrix.getWidth();
        let h = matrix.getHeight();
        let normal = RgbaImage::from_fn(w, h, |x, y| {
            if matrix.get(x, y) {
                image::Rgba([0, 0, 0, 255])
            } else {
                image::Rgba([255, 255, 255, 255])
            }
        });
        assert_eq!(
            decode_image(&normal).unwrap().as_deref(),
            Some("https://example.com/slate-qr")
        );

        let inverted = RgbaImage::from_fn(w, h, |x, y| {
            if matrix.get(x, y) {
                image::Rgba([255, 255, 255, 255])
            } else {
                image::Rgba([0, 0, 0, 255])
            }
        });
        assert_eq!(
            decode_image(&inverted).unwrap().as_deref(),
            Some("https://example.com/slate-qr")
        );

        let blank = RgbaImage::from_pixel(64, 64, image::Rgba([255, 255, 255, 255]));
        assert_eq!(decode_image(&blank).unwrap(), None);
    }

    #[test]
    fn encode_qr_card_roundtrips_through_decode_image() {
        let card = encode_qr_card("https://example.com/slate-card").unwrap();
        assert_eq!(card.width(), card.height());
        assert_eq!(card.width() % 10, 0);
        // Standard 4-module quiet zone at 10px/module leaves a clean white border without double padding.
        assert_eq!(card.get_pixel(0, 0).0, [255, 255, 255, 255]);
        assert_eq!(card.get_pixel(40, 40).0, [20, 23, 31, 255]);
        assert_eq!(
            decode_image(&card).unwrap().as_deref(),
            Some("https://example.com/slate-card")
        );
    }

    #[test]
    fn encode_qr_card_enforces_max_content_bytes_and_roundtrips_at_limit() {
        let at_limit = "a".repeat(MAX_QR_CONTENT_BYTES);
        let card = encode_qr_card(&at_limit).expect("payload at limit should encode");
        assert_eq!(
            decode_image(&card).unwrap().as_deref(),
            Some(at_limit.as_str())
        );

        let over_limit = "a".repeat(MAX_QR_CONTENT_BYTES + 1);
        let err = encode_qr_card(&over_limit).unwrap_err().to_string();
        assert!(err.contains("过长"));
    }
}
