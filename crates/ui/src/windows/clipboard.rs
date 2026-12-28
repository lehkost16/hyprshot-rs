use anyhow::{Context, Result};
use image::RgbaImage;
use std::io::Read as _;
use std::path::Path;
use windows_sys::Win32::Foundation::{GlobalFree, HANDLE, HWND};
use windows_sys::Win32::Graphics::Gdi::{BI_RGB, BITMAPINFOHEADER};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, RegisterClipboardFormatW,
    SetClipboardData,
};
use windows_sys::Win32::System::Memory::{
    GMEM_MOVEABLE, GMEM_ZEROINIT, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows_sys::Win32::UI::Shell::DROPFILES;

const CF_DIB: u32 = 8;
const CF_UNICODETEXT: u32 = 13;
const CF_HDROP: u32 = 15;

struct ClipboardGuard;

impl ClipboardGuard {
    fn open() -> Result<Self> {
        for _ in 0..10 {
            if unsafe { OpenClipboard(0 as HWND) } != 0 {
                return Ok(Self);
            }
            std::thread::sleep(std::time::Duration::from_millis(12));
        }
        anyhow::bail!("OpenClipboard failed (clipboard busy)")
    }
}

impl Drop for ClipboardGuard {
    fn drop(&mut self) {
        unsafe {
            CloseClipboard();
        }
    }
}

fn png_format_id() -> u32 {
    let name: Vec<u16> = "PNG\0".encode_utf16().collect();
    unsafe { RegisterClipboardFormatW(name.as_ptr()) }
}

fn set_global_bytes(format: u32, bytes: &[u8]) -> Result<()> {
    let hmem = unsafe { GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, bytes.len()) };
    anyhow::ensure!(!hmem.is_null(), "GlobalAlloc failed for clipboard payload");
    let ptr = unsafe { GlobalLock(hmem) } as *mut u8;
    if ptr.is_null() {
        unsafe { GlobalFree(hmem) };
        anyhow::bail!("GlobalLock failed for clipboard payload");
    }
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr, bytes.len());
        GlobalUnlock(hmem);
        if SetClipboardData(format, hmem as HANDLE).is_null() {
            GlobalFree(hmem);
            anyhow::bail!("SetClipboardData failed for format {format}");
        }
    }
    Ok(())
}

/// Builds a standard 32-bit bottom-up BGRA `CF_DIB` payload so legacy Win32 apps
/// (Paint, Word, QQ/WeChat) paste crisp screenshots alongside registered `"PNG"`.
fn encode_cf_dib(image: &RgbaImage) -> Vec<u8> {
    let w = image.width();
    let h = image.height();
    let header_size = std::mem::size_of::<BITMAPINFOHEADER>();
    let pixel_bytes = (w as usize) * (h as usize) * 4;
    let mut out = vec![0u8; header_size + pixel_bytes];
    let hdr = BITMAPINFOHEADER {
        biSize: header_size as u32,
        biWidth: w as i32,
        biHeight: h as i32,
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB,
        biSizeImage: pixel_bytes as u32,
        biXPelsPerMeter: 0,
        biYPelsPerMeter: 0,
        biClrUsed: 0,
        biClrImportant: 0,
    };
    unsafe {
        std::ptr::copy_nonoverlapping((&raw const hdr).cast::<u8>(), out.as_mut_ptr(), header_size);
    }
    let src = image.as_raw();
    let dst = &mut out[header_size..];
    for y in 0..h as usize {
        let src_row = (h as usize - 1 - y) * (w as usize) * 4;
        let dst_row = y * (w as usize) * 4;
        for x in 0..w as usize {
            let s = src_row + x * 4;
            let d = dst_row + x * 4;
            dst[d] = src[s + 2];
            dst[d + 1] = src[s + 1];
            dst[d + 2] = src[s];
            dst[d + 3] = src[s + 3];
        }
    }
    out
}

pub fn copy_to_clipboard(image: &RgbaImage) -> Result<()> {
    let png = slate_kernels::codec::encode_png_auto(
        image.as_raw(),
        image.width(),
        image.height(),
        image::codecs::png::CompressionType::Fast,
        image::codecs::png::FilterType::Sub,
    )?;
    let dib = encode_cf_dib(image);
    let _guard = ClipboardGuard::open()?;
    unsafe {
        EmptyClipboard();
    }
    let png_fmt = png_format_id();
    if png_fmt != 0 {
        let _ = set_global_bytes(png_fmt, &png);
    }
    set_global_bytes(CF_DIB, &dib)
}

pub fn copy_png_bytes_to_clipboard(png_bytes: &[u8]) -> Result<()> {
    let dib = image::load_from_memory(png_bytes)
        .ok()
        .map(|img| encode_cf_dib(&img.to_rgba8()));
    let _guard = ClipboardGuard::open()?;
    unsafe {
        EmptyClipboard();
    }
    let png_fmt = png_format_id();
    let mut stored = false;
    if png_fmt != 0 && set_global_bytes(png_fmt, png_bytes).is_ok() {
        stored = true;
    }
    if let Some(dib_bytes) = dib
        && set_global_bytes(CF_DIB, &dib_bytes).is_ok()
    {
        stored = true;
    }
    anyhow::ensure!(stored, "Windows clipboard failed to store PNG image");
    Ok(())
}

pub fn copy_gif_bytes_to_clipboard(gif_bytes: &[u8]) -> Result<()> {
    let name: Vec<u16> = "GIF\0".encode_utf16().collect();
    let gif_fmt = unsafe { RegisterClipboardFormatW(name.as_ptr()) };
    let _guard = ClipboardGuard::open()?;
    unsafe {
        EmptyClipboard();
    }
    anyhow::ensure!(gif_fmt != 0, "RegisterClipboardFormatW(GIF) failed");
    set_global_bytes(gif_fmt, gif_bytes)
}

pub fn copy_text_to_clipboard(text: &str) -> Result<()> {
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let bytes: &[u8] =
        unsafe { std::slice::from_raw_parts(wide.as_ptr().cast::<u8>(), wide.len() * 2) };
    let _guard = ClipboardGuard::open()?;
    unsafe {
        EmptyClipboard();
    }
    set_global_bytes(CF_UNICODETEXT, bytes)
}

pub(super) fn encode_dropfiles(path: &Path) -> Vec<u8> {
    let abs = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let path_str = abs.to_string_lossy();
    let clean = path_str.strip_prefix(r"\\?\").unwrap_or(&path_str);
    let wide: Vec<u16> = clean.encode_utf16().chain([0, 0]).collect();
    let header_size = std::mem::size_of::<DROPFILES>();
    let mut payload = vec![0u8; header_size + wide.len() * 2];
    let drop_hdr = DROPFILES {
        pFiles: header_size as u32,
        pt: windows_sys::Win32::Foundation::POINT { x: 0, y: 0 },
        fNC: 0,
        fWide: 1,
    };
    unsafe {
        std::ptr::copy_nonoverlapping(
            (&raw const drop_hdr).cast::<u8>(),
            payload.as_mut_ptr(),
            header_size,
        );
        std::ptr::copy_nonoverlapping(
            wide.as_ptr().cast::<u8>(),
            payload.as_mut_ptr().add(header_size),
            wide.len() * 2,
        );
    }
    payload
}

pub fn copy_file_uri_to_clipboard(path: &Path) -> Result<()> {
    let payload = encode_dropfiles(path);
    let _guard = ClipboardGuard::open()?;
    unsafe {
        EmptyClipboard();
    }
    set_global_bytes(CF_HDROP, &payload)
}

pub fn file_uri(path: &Path) -> String {
    let abs = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let raw = abs.to_string_lossy();
    let clean = raw.strip_prefix(r"\\?\").unwrap_or(&raw).replace('\\', "/");
    let mut out = String::from("file:///");
    for &b in clean.as_bytes() {
        let safe =
            b.is_ascii_alphanumeric() || matches!(b, b'/' | b':' | b'-' | b'_' | b'.' | b'~');
        if safe {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn read_global_bytes(format: u32) -> Option<Vec<u8>> {
    let h = unsafe { GetClipboardData(format) };
    if h.is_null() {
        return None;
    }
    let size = unsafe { GlobalSize(h) };
    if size == 0 {
        return None;
    }
    let ptr = unsafe { GlobalLock(h) } as *const u8;
    if ptr.is_null() {
        return None;
    }
    let bytes = unsafe { std::slice::from_raw_parts(ptr, size) }.to_vec();
    unsafe { GlobalUnlock(h) };
    Some(bytes)
}

pub fn read_image_from_clipboard() -> Option<Vec<u8>> {
    let _guard = ClipboardGuard::open().ok()?;
    let png_fmt = png_format_id();
    if png_fmt != 0
        && let Some(bytes) = read_global_bytes(png_fmt)
        && !bytes.is_empty()
    {
        return Some(bytes);
    }
    let dib = read_global_bytes(CF_DIB)?;
    let mut bmp = Vec::with_capacity(14 + dib.len());
    bmp.extend_from_slice(b"BM");
    bmp.extend_from_slice(&((14 + dib.len()) as u32).to_le_bytes());
    bmp.extend_from_slice(&[0u8; 4]);
    let hdr_size = u32::from_le_bytes(dib.get(0..4)?.try_into().ok()?);
    bmp.extend_from_slice(&(14 + hdr_size).to_le_bytes());
    bmp.extend_from_slice(&dib);
    let img = image::load_from_memory(&bmp).ok()?.to_rgba8();
    slate_kernels::codec::encode_png_auto(
        img.as_raw(),
        img.width(),
        img.height(),
        image::codecs::png::CompressionType::Fast,
        image::codecs::png::FilterType::Sub,
    )
    .ok()
}

pub fn read_text_from_clipboard() -> Option<String> {
    let _guard = ClipboardGuard::open().ok()?;
    let bytes = read_global_bytes(CF_UNICODETEXT)?;
    let u16s: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .take_while(|&v| v != 0)
        .collect();
    Some(String::from_utf16_lossy(&u16s))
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
