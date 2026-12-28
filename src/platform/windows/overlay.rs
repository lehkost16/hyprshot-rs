//! Native Win32 per-pixel alpha layered selection border for Recording and Longshot.
//!
//! Uses a pure `WS_POPUP | WS_EX_LAYERED | WS_EX_TRANSPARENT` window updated via
//! `UpdateLayeredWindow` and marked `WDA_EXCLUDEFROMCAPTURE`:
//! - Zero non-client frame / zero top DWM bar / zero GPU overhead
//! - Drawn strictly outside the capture region with a transparent safety gap
//! - Guaranteed invisible to `BitBlt` longshot and recording captures

use anyhow::{Result, bail};
use std::time::Duration;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM};
use windows_sys::Win32::Graphics::Dwm::{DWMWA_TRANSITIONS_FORCEDISABLED, DwmSetWindowAttribute};
use windows_sys::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION,
    CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, ReleaseDC,
    SelectObject,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, HWND_TOPMOST, MSG, PM_REMOVE,
    PeekMessageW, RegisterClassW, SWP_NOACTIVATE, SWP_SHOWWINDOW, SetWindowDisplayAffinity,
    SetWindowPos, TranslateMessage, ULW_ALPHA, UpdateLayeredWindow, WDA_EXCLUDEFROMCAPTURE,
    WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
    WS_POPUP, WS_VISIBLE,
};

pub use slate_ui::BorderColor;

pub struct OverlayOptions {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub scale: f64,
    pub monitor: String,
    pub output_x: i32,
    pub output_y: i32,
    #[allow(dead_code)]
    pub output_w: i32,
    #[allow(dead_code)]
    pub output_h: i32,
    #[allow(dead_code)]
    pub kind: String,
    #[allow(dead_code)]
    pub state_file: Option<std::path::PathBuf>,
    #[allow(dead_code)]
    pub status_file: Option<std::path::PathBuf>,
    #[allow(dead_code)]
    pub pill_monitor: Option<String>,
    #[allow(dead_code)]
    pub pill_x: i32,
    #[allow(dead_code)]
    pub pill_y: i32,
    pub color: BorderColor,
    #[allow(dead_code)]
    pub debug: bool,
}

unsafe extern "system" fn overlay_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

fn physical_overlay_geometry(options: &OverlayOptions) -> (i32, i32, i32, i32, i32, i32, i32) {
    let scale = options.scale.max(0.5);
    let (cap_x, cap_y) = if let Some((phys_x, phys_y, _, _)) =
        crate::platform::windows::display::physical_monitor_rect(&options.monitor)
    {
        (
            phys_x + ((options.x - options.output_x) as f64 * scale).round() as i32,
            phys_y + ((options.y - options.output_y) as f64 * scale).round() as i32,
        )
    } else {
        (
            (options.x as f64 * scale).round() as i32,
            (options.y as f64 * scale).round() as i32,
        )
    };
    let cap_w = (options.w as f64 * scale).round().max(2.0) as i32;
    let cap_h = (options.h as f64 * scale).round().max(2.0) as i32;

    let gap = (3.0 * scale).round().max(2.0) as i32;
    let thick = (3.0 * scale).round().max(2.0) as i32;
    let halo = (1.0 * scale).round().max(1.0) as i32;
    let pad = gap + thick + halo;

    (
        cap_x - pad,
        cap_y - pad,
        cap_w + pad * 2,
        cap_h + pad * 2,
        halo,
        thick,
        gap,
    )
}

fn fill_hollow_border_bgra(
    buf: &mut [u8],
    w: usize,
    h: usize,
    halo: usize,
    thick: usize,
    color: BorderColor,
) {
    let inner = halo + thick;
    let border_px = [color.b, color.g, color.r, 255u8];
    // Premultiplied subtle white halo so the border remains crisp over dark and bright apps.
    let halo_px = [210u8, 210u8, 210u8, 210u8];

    for y in 0..h {
        let in_y_hole = y >= inner && y + inner < h;
        let in_y_halo_only = y < halo || y + halo >= h;
        let row_off = y * w * 4;
        for x in 0..w {
            let in_x_hole = x >= inner && x + inner < w;
            if in_x_hole && in_y_hole {
                continue;
            }
            let px = if in_y_halo_only || x < halo || x + halo >= w {
                halo_px
            } else {
                border_px
            };
            let idx = row_off + x * 4;
            buf[idx..idx + 4].copy_from_slice(&px);
        }
    }
}

pub fn run_overlay(options: OverlayOptions) -> Result<()> {
    let stop_event = crate::platform::windows::process::create_current_stop_event();
    let (wx, wy, ww, wh, halo, thick, _gap) = physical_overlay_geometry(&options);

    let class_name: Vec<u16> = "SlateBorderOverlay\0".encode_utf16().collect();
    unsafe {
        let wc = WNDCLASSW {
            style: 0,
            lpfnWndProc: Some(overlay_wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: std::ptr::null_mut(),
            hIcon: std::ptr::null_mut(),
            hCursor: std::ptr::null_mut(),
            hbrBackground: std::ptr::null_mut(),
            lpszMenuName: std::ptr::null(),
            lpszClassName: class_name.as_ptr(),
        };
        RegisterClassW(&raw const wc);

        let ex_style =
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE;
        let hwnd = CreateWindowExW(
            ex_style,
            class_name.as_ptr(),
            std::ptr::null(),
            WS_POPUP | WS_VISIBLE,
            wx,
            wy,
            ww,
            wh,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null(),
        );
        if hwnd.is_null() {
            bail!("Failed to create Windows border overlay window");
        }

        let disable_transitions: u32 = 1;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_TRANSITIONS_FORCEDISABLED as u32,
            (&raw const disable_transitions).cast(),
            std::mem::size_of::<u32>() as u32,
        );
        let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);

        let screen_dc = GetDC(std::ptr::null_mut());
        let mem_dc = CreateCompatibleDC(screen_dc);
        let mut bmi: BITMAPINFO = std::mem::zeroed();
        bmi.bmiHeader = BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: ww,
            biHeight: -wh, // top-down DIB
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            biSizeImage: 0,
            biXPelsPerMeter: 0,
            biYPelsPerMeter: 0,
            biClrUsed: 0,
            biClrImportant: 0,
        };
        let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
        let dib = CreateDIBSection(
            mem_dc,
            &raw const bmi,
            DIB_RGB_COLORS,
            &raw mut bits,
            std::ptr::null_mut(),
            0,
        );
        if dib.is_null() || bits.is_null() {
            if !dib.is_null() {
                DeleteObject(dib);
            }
            DeleteDC(mem_dc);
            ReleaseDC(std::ptr::null_mut(), screen_dc);
            DestroyWindow(hwnd);
            bail!("CreateDIBSection failed for Windows border overlay");
        }

        let byte_len = (ww as usize) * (wh as usize) * 4;
        let slice = std::slice::from_raw_parts_mut(bits.cast::<u8>(), byte_len);
        slice.fill(0);
        fill_hollow_border_bgra(
            slice,
            ww as usize,
            wh as usize,
            halo as usize,
            thick as usize,
            options.color,
        );

        let prev = SelectObject(mem_dc, dib);
        let dst_pt = POINT { x: wx, y: wy };
        let src_pt = POINT { x: 0, y: 0 };
        let win_sz = SIZE { cx: ww, cy: wh };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let _ = UpdateLayeredWindow(
            hwnd,
            screen_dc,
            &raw const dst_pt,
            &raw const win_sz,
            mem_dc,
            &raw const src_pt,
            0,
            &raw const blend,
            ULW_ALPHA,
        );
        SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            wx,
            wy,
            ww,
            wh,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );

        SelectObject(mem_dc, prev);
        DeleteObject(dib);
        DeleteDC(mem_dc);
        ReleaseDC(std::ptr::null_mut(), screen_dc);

        let mut msg: MSG = std::mem::zeroed();
        loop {
            while PeekMessageW(&raw mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                TranslateMessage(&raw const msg);
                DispatchMessageW(&raw const msg);
            }
            if crate::platform::windows::process::is_stop_event_signaled(stop_event) {
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }

        DestroyWindow(hwnd);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::fill_hollow_border_bgra;
    use slate_ui::BORDER_LONGSHOT;

    #[test]
    fn hollow_border_leaves_interior_transparent_and_draws_ring_outside() {
        let (w, h, halo, thick) = (20, 16, 1, 2);
        let mut buf = vec![0u8; w * h * 4];
        fill_hollow_border_bgra(&mut buf, w, h, halo, thick, BORDER_LONGSHOT);
        // Outer corner is halo
        assert_eq!(&buf[0..4], &[210, 210, 210, 210]);
        // Ring pixel at (2, 2) is opaque border color (BGRA)
        let ring_idx = (2 * w + 2) * 4;
        assert_eq!(
            &buf[ring_idx..ring_idx + 4],
            &[BORDER_LONGSHOT.b, BORDER_LONGSHOT.g, BORDER_LONGSHOT.r, 255]
        );
        // Interior pixel at (5, 5) is completely transparent
        let inner_idx = (5 * w + 5) * 4;
        assert_eq!(&buf[inner_idx..inner_idx + 4], &[0, 0, 0, 0]);
    }
}
