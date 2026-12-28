use anyhow::{Context, Result};
use image::RgbaImage;
use objc2::runtime::ProtocolObject;
use objc2_app_kit::{
    NSPasteboard, NSPasteboardTypePNG, NSPasteboardTypeString, NSPasteboardTypeTIFF,
    NSPasteboardWriting,
};
use objc2_foundation::{NSArray, NSData, NSString, NSURL};
use std::io::Read as _;
use std::path::Path;

pub fn copy_to_clipboard(image: &RgbaImage) -> Result<()> {
    let png = slate_kernels::codec::encode_png_auto(
        image.as_raw(),
        image.width(),
        image.height(),
        image::codecs::png::CompressionType::Fast,
        image::codecs::png::FilterType::Sub,
    )?;
    copy_png_bytes_to_clipboard(&png)
}

pub fn copy_png_bytes_to_clipboard(png_bytes: &[u8]) -> Result<()> {
    let pb = NSPasteboard::generalPasteboard();
    pb.clearContents();
    let data = NSData::with_bytes(png_bytes);
    let ok = unsafe { pb.setData_forType(Some(&data), NSPasteboardTypePNG) };
    anyhow::ensure!(ok, "NSPasteboard failed to store PNG image");
    Ok(())
}

pub fn copy_gif_bytes_to_clipboard(gif_bytes: &[u8]) -> Result<()> {
    let pb = NSPasteboard::generalPasteboard();
    pb.clearContents();
    let data = NSData::with_bytes(gif_bytes);
    let gif_uti = NSString::from_str("com.compuserve.gif");
    let ok = pb.setData_forType(Some(&data), &gif_uti);
    anyhow::ensure!(ok, "NSPasteboard failed to store GIF image");
    Ok(())
}

pub fn copy_text_to_clipboard(text: &str) -> Result<()> {
    let pb = NSPasteboard::generalPasteboard();
    pb.clearContents();
    let ns_text = NSString::from_str(text);
    let ok = unsafe { pb.setString_forType(&ns_text, NSPasteboardTypeString) };
    anyhow::ensure!(ok, "NSPasteboard failed to store text");
    Ok(())
}

pub fn copy_file_uri_to_clipboard(path: &Path) -> Result<()> {
    let pb = NSPasteboard::generalPasteboard();
    pb.clearContents();
    let ns_path = NSString::from_str(&path.to_string_lossy());
    let url = NSURL::fileURLWithPath(&ns_path);
    let item: &ProtocolObject<dyn NSPasteboardWriting> = ProtocolObject::from_ref(&*url);
    let items = NSArray::from_slice(&[item]);
    let ok = pb.writeObjects(&items);
    anyhow::ensure!(ok, "NSPasteboard failed to store file URL");
    Ok(())
}

pub fn file_uri(path: &Path) -> String {
    use std::os::unix::ffi::OsStrExt as _;
    let abs = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let mut out = String::from("file://");
    for &b in abs.as_os_str().as_bytes() {
        let safe = b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.' | b'~');
        if safe {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

pub fn read_image_from_clipboard() -> Option<Vec<u8>> {
    let pb = NSPasteboard::generalPasteboard();
    if let Some(data) = unsafe { pb.dataForType(NSPasteboardTypePNG) } {
        let bytes = data.to_vec();
        if !bytes.is_empty() {
            return Some(bytes);
        }
    }
    if let Some(data) = unsafe { pb.dataForType(NSPasteboardTypeTIFF) }
        && let Ok(img) = image::load_from_memory(&data.to_vec())
    {
        let rgba = img.into_rgba8();
        return slate_kernels::codec::encode_png_auto(
            rgba.as_raw(),
            rgba.width(),
            rgba.height(),
            image::codecs::png::CompressionType::Fast,
            image::codecs::png::FilterType::Sub,
        )
        .ok();
    }
    None
}

pub fn read_text_from_clipboard() -> Option<String> {
    let pb = NSPasteboard::generalPasteboard();
    unsafe { pb.stringForType(NSPasteboardTypeString) }.map(|s| s.to_string())
}

pub fn read_html_from_clipboard() -> Option<String> {
    None
}

pub fn is_available() -> bool {
    true
}

pub fn serve_from_stdin(mime: Option<&str>) -> Result<()> {
    let mut bytes = Vec::new();
    std::io::stdin()
        .read_to_end(&mut bytes)
        .context("Failed reading clipboard payload from stdin")?;
    match mime {
        Some("image/gif") => copy_gif_bytes_to_clipboard(&bytes),
        Some("text/plain") | Some("text/plain;charset=utf-8") => {
            copy_text_to_clipboard(std::str::from_utf8(&bytes)?)
        }
        _ => copy_png_bytes_to_clipboard(&bytes),
    }
}
