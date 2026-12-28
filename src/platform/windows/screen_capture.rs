use anyhow::{Context, Result, bail};
use image::RgbaImage;
use std::collections::HashMap;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CAPTUREBLT, CreateCompatibleBitmap,
    CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, GetDIBits, ReleaseDC,
    SRCCOPY, SelectObject,
};

use crate::platform::compositor::MonitorInfo;

pub(crate) fn probe_capture_protocol() -> (&'static str, bool) {
    ("Win32 GDI / DWM", true)
}

/// Captures a physical virtual-screen rectangle `(x, y, w, h)` into tightly packed top-down BGRA8 bytes.
pub(crate) fn capture_region_bgra(x: i32, y: i32, w: i32, h: i32) -> Result<Vec<u8>> {
    anyhow::ensure!(w > 0 && h > 0, "Invalid capture region {w}x{h}");
    unsafe {
        let screen_dc = GetDC(std::ptr::null_mut() as HWND);
        anyhow::ensure!(!screen_dc.is_null(), "GetDC(NULL) failed");
        let mem_dc = CreateCompatibleDC(screen_dc);
        if mem_dc.is_null() {
            ReleaseDC(std::ptr::null_mut(), screen_dc);
            bail!("CreateCompatibleDC failed");
        }
        let bmp = CreateCompatibleBitmap(screen_dc, w, h);
        if bmp.is_null() {
            DeleteDC(mem_dc);
            ReleaseDC(std::ptr::null_mut(), screen_dc);
            bail!("CreateCompatibleBitmap failed");
        }
        let prev = SelectObject(mem_dc, bmp);
        let blt_ok = BitBlt(mem_dc, 0, 0, w, h, screen_dc, x, y, SRCCOPY | CAPTUREBLT);
        if blt_ok == 0 {
            SelectObject(mem_dc, prev);
            DeleteObject(bmp);
            DeleteDC(mem_dc);
            ReleaseDC(std::ptr::null_mut(), screen_dc);
            bail!("BitBlt screen capture failed");
        }

        let mut bmi: BITMAPINFO = std::mem::zeroed();
        bmi.bmiHeader = BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h, // top-down DIB
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            biSizeImage: 0,
            biXPelsPerMeter: 0,
            biYPelsPerMeter: 0,
            biClrUsed: 0,
            biClrImportant: 0,
        };
        let mut buf = vec![0u8; (w as usize) * (h as usize) * 4];
        let rows = GetDIBits(
            mem_dc,
            bmp,
            0,
            h as u32,
            buf.as_mut_ptr().cast(),
            &raw mut bmi,
            DIB_RGB_COLORS,
        );

        SelectObject(mem_dc, prev);
        DeleteObject(bmp);
        DeleteDC(mem_dc);
        ReleaseDC(std::ptr::null_mut(), screen_dc);

        anyhow::ensure!(rows > 0, "GetDIBits failed");
        Ok(buf)
    }
}

/// Captures a physical virtual-screen rectangle `(x, y, w, h)` into tightly packed opaque RGBA8 bytes.
pub(crate) fn capture_region_rgba(x: i32, y: i32, w: i32, h: i32) -> Result<Vec<u8>> {
    let mut buf = capture_region_bgra(x, y, w, h)?;
    // Convert BGRA -> opaque RGBA in place.
    for px in buf.as_chunks_mut::<4>().0 {
        px.swap(0, 2);
        px[3] = 255;
    }
    Ok(buf)
}

pub(crate) fn capture_monitors(monitors: &[MonitorInfo]) -> Result<HashMap<String, RgbaImage>> {
    if monitors.is_empty() {
        bail!("No enabled Windows display found");
    }
    let mut out = HashMap::with_capacity(monitors.len());
    for mon in monitors {
        let (px_x, px_y, px_w, px_h) = crate::platform::windows::display::physical_monitor_rect(&mon.name)
            .unwrap_or_else(|| {
                let s = mon.scale.max(0.5);
                (
                    (mon.x as f64 * s).round() as i32,
                    (mon.y as f64 * s).round() as i32,
                    (mon.width as f64 * s).round().max(1.0) as i32,
                    (mon.height as f64 * s).round().max(1.0) as i32,
                )
            });
        let rgba = capture_region_rgba(px_x, px_y, px_w, px_h)
            .with_context(|| format!("Failed capturing Windows display {}", mon.name))?;
        let img = RgbaImage::from_raw(px_w as u32, px_h as u32, rgba)
            .context("Invalid captured RGBA buffer dimensions")?;
        out.insert(mon.name.clone(), img);
    }
    anyhow::ensure!(!out.is_empty(), "Win32 GDI returned no monitor frames");
    Ok(out)
}
