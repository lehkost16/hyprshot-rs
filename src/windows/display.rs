use anyhow::Result;
use hyshot_editor::WindowCandidate;
use std::collections::HashMap;
use std::path::Path;
use windows_sys::Win32::Foundation::{BOOL, CloseHandle, HWND, LPARAM, RECT};
use windows_sys::Win32::Graphics::Dwm::{
    DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
};
use windows_sys::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITORINFOEXW,
    MonitorFromWindow,
};
use windows_sys::Win32::System::Threading::{
    OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetForegroundWindow, GetWindowRect, GetWindowTextLengthW, GetWindowTextW,
    GetWindowThreadProcessId, IsIconic, IsWindowVisible,
};

use crate::compositor::MonitorInfo;

fn wide_slice_to_string(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

#[derive(Clone, Copy)]
struct MonitorRect {
    phys_x: i32,
    phys_y: i32,
    scale: f64,
}

fn monitor_info_from_hmonitor(hmon: HMONITOR) -> Option<(MonitorInfo, MonitorRect)> {
    let mut info: MONITORINFOEXW = unsafe { std::mem::zeroed() };
    info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
    if unsafe { GetMonitorInfoW(hmon, (&raw mut info.monitorInfo).cast()) } == 0 {
        return None;
    }
    let mut dpi_x: u32 = 96;
    let mut dpi_y: u32 = 96;
    let scale = if unsafe {
        GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &raw mut dpi_x, &raw mut dpi_y)
    } == 0
        && dpi_x >= 48
    {
        (dpi_x as f64 / 96.0).clamp(0.5, 4.0)
    } else {
        1.0
    };
    let r = info.monitorInfo.rcMonitor;
    let phys_w = (r.right - r.left).max(1);
    let phys_h = (r.bottom - r.top).max(1);
    let log_x = ((r.left as f64) / scale).round() as i32;
    let log_y = ((r.top as f64) / scale).round() as i32;
    let log_w = ((phys_w as f64) / scale).round().max(1.0) as i32;
    let log_h = ((phys_h as f64) / scale).round().max(1.0) as i32;
    let raw_name = wide_slice_to_string(&info.szDevice);
    let name = raw_name.trim_start_matches(r"\\.\").to_string();
    Some((
        MonitorInfo {
            name: if name.is_empty() {
                format!("DISPLAY-{}", hmon as usize)
            } else {
                name
            },
            scale,
            x: log_x,
            y: log_y,
            width: log_w,
            height: log_h,
        },
        MonitorRect {
            phys_x: r.left,
            phys_y: r.top,
            scale,
        },
    ))
}

fn window_rect_to_logical(
    rect: (i32, i32, i32, i32),
    phys_mon_origin: (i32, i32),
    scale: f64,
    mon_w: i32,
    mon_h: i32,
) -> Option<(f32, f32, f32, f32)> {
    let (left, top, right, bottom) = rect;
    let pw = right - left;
    let ph = bottom - top;
    if pw < 32 || ph < 24 {
        return None;
    }
    let s = scale.max(0.5);
    // Subtract physical monitor origin before scaling to avoid mixed-DPI/rounding drift.
    let lx = ((left - phys_mon_origin.0) as f64 / s) as f32;
    let ly = ((top - phys_mon_origin.1) as f64 / s) as f32;
    let lw = (pw as f64 / s) as f32;
    let lh = (ph as f64 / s) as f32;
    let x0 = lx.clamp(0.0, mon_w as f32);
    let y0 = ly.clamp(0.0, mon_h as f32);
    let x1 = (lx + lw).clamp(0.0, mon_w as f32);
    let y1 = (ly + lh).clamp(0.0, mon_h as f32);
    if x1 - x0 < 24.0 || y1 - y0 < 20.0 {
        return None;
    }
    Some((x0, y0, x1 - x0, y1 - y0))
}

/// Returns physical Win32 virtual-screen bounds `(x, y, width, height)` for a monitor name.
pub(crate) fn physical_monitor_rect(target_name: &str) -> Option<(i32, i32, i32, i32)> {
    struct Ctx<'a> {
        target: &'a str,
        found: Option<(i32, i32, i32, i32)>,
    }
    unsafe extern "system" fn cb(
        hmon: HMONITOR,
        _hdc: HDC,
        _rect: *mut RECT,
        lparam: LPARAM,
    ) -> BOOL {
        let ctx = unsafe { &mut *(lparam as *mut Ctx<'_>) };
        let mut info: MONITORINFOEXW = unsafe { std::mem::zeroed() };
        info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        if unsafe { GetMonitorInfoW(hmon, (&raw mut info.monitorInfo).cast()) } != 0 {
            let raw_name = wide_slice_to_string(&info.szDevice);
            let name = raw_name.trim_start_matches(r"\\.\");
            if name == ctx.target || format!("DISPLAY-{}", hmon as usize) == ctx.target {
                let r = info.monitorInfo.rcMonitor;
                ctx.found = Some((
                    r.left,
                    r.top,
                    (r.right - r.left).max(1),
                    (r.bottom - r.top).max(1),
                ));
                return 0;
            }
        }
        1
    }
    let mut ctx = Ctx {
        target: target_name,
        found: None,
    };
    unsafe {
        EnumDisplayMonitors(
            std::ptr::null_mut(),
            std::ptr::null(),
            Some(cb),
            (&raw mut ctx) as LPARAM,
        );
    }
    ctx.found
}

pub(crate) fn query_all_monitors() -> Result<Vec<MonitorInfo>> {
    unsafe extern "system" fn cb(
        hmon: HMONITOR,
        _hdc: HDC,
        _rect: *mut RECT,
        lparam: LPARAM,
    ) -> BOOL {
        let list = unsafe { &mut *(lparam as *mut Vec<MonitorInfo>) };
        if let Some((mon, _)) = monitor_info_from_hmonitor(hmon) {
            list.push(mon);
        }
        1
    }
    let mut monitors: Vec<MonitorInfo> = Vec::new();
    unsafe {
        EnumDisplayMonitors(
            std::ptr::null_mut(),
            std::ptr::null(),
            Some(cb),
            (&raw mut monitors) as LPARAM,
        );
    }
    anyhow::ensure!(!monitors.is_empty(), "No Windows display monitors found");
    Ok(monitors)
}

pub(crate) fn focused_monitor(monitors: &[MonitorInfo]) -> Option<MonitorInfo> {
    let hwnd = unsafe { GetForegroundWindow() };
    if !hwnd.is_null() {
        let hmon = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
        if let Some((active, _)) = monitor_info_from_hmonitor(hmon)
            && let Some(matched) = monitors.iter().find(|m| m.name == active.name)
        {
            return Some(matched.clone());
        }
    }
    monitors.first().cloned()
}

pub(crate) fn window_candidates(monitors: &[MonitorInfo]) -> HashMap<String, Vec<WindowCandidate>> {
    struct Ctx<'a> {
        monitors: &'a [MonitorInfo],
        self_pid: u32,
        out: HashMap<String, Vec<WindowCandidate>>,
    }

    unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = unsafe { &mut *(lparam as *mut Ctx<'_>) };
        if unsafe { IsWindowVisible(hwnd) } == 0 || unsafe { IsIconic(hwnd) } != 0 {
            return 1;
        }
        let mut pid: u32 = 0;
        unsafe { GetWindowThreadProcessId(hwnd, &raw mut pid) };
        if pid == 0 || pid == ctx.self_pid {
            return 1;
        }
        let mut cloaked: u32 = 0;
        let cloaked_ok = unsafe {
            DwmGetWindowAttribute(
                hwnd,
                DWMWA_CLOAKED as u32,
                (&raw mut cloaked).cast(),
                std::mem::size_of::<u32>() as u32,
            )
        };
        if cloaked_ok == 0 && cloaked != 0 {
            return 1;
        }
        let mut rect = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        let dwm_ok = unsafe {
            DwmGetWindowAttribute(
                hwnd,
                DWMWA_EXTENDED_FRAME_BOUNDS as u32,
                (&raw mut rect).cast(),
                std::mem::size_of::<RECT>() as u32,
            )
        };
        if dwm_ok != 0 && unsafe { GetWindowRect(hwnd, &raw mut rect) } == 0 {
            return 1;
        }
        let hmon = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
        let Some((active, phys_mon)) = monitor_info_from_hmonitor(hmon) else {
            return 1;
        };
        let Some(mon) = ctx.monitors.iter().find(|m| m.name == active.name) else {
            return 1;
        };
        let Some((x, y, w, h)) = window_rect_to_logical(
            (rect.left, rect.top, rect.right, rect.bottom),
            (phys_mon.phys_x, phys_mon.phys_y),
            phys_mon.scale,
            mon.width,
            mon.height,
        ) else {
            return 1;
        };
        let title = window_title(hwnd);
        ctx.out
            .entry(mon.name.clone())
            .or_default()
            .push(WindowCandidate {
                x,
                y,
                w,
                h,
                title: if title.is_empty() {
                    process_name(pid)
                } else {
                    title
                },
                source: hyshot_editor::SnapSource::Window,
            });
        1
    }

    let mut ctx = Ctx {
        monitors,
        self_pid: std::process::id(),
        out: HashMap::new(),
    };
    unsafe {
        EnumWindows(Some(enum_cb), (&raw mut ctx) as LPARAM);
    }
    ctx.out
}

fn window_title(hwnd: HWND) -> String {
    let len = unsafe { GetWindowTextLengthW(hwnd) };
    if len <= 0 {
        return String::new();
    }
    let mut buf = vec![0u16; (len + 1) as usize];
    let n = unsafe { GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
    if n <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buf[..n as usize])
}

fn process_name(pid: u32) -> String {
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        return String::new();
    }
    let mut buf = vec![0u16; 512];
    let mut len = buf.len() as u32;
    let ok = unsafe { QueryFullProcessImageNameW(handle, 0, buf.as_mut_ptr(), &raw mut len) };
    unsafe { CloseHandle(handle) };
    if ok == 0 || len == 0 {
        return String::new();
    }
    let full = String::from_utf16_lossy(&buf[..len as usize]);
    Path::new(&full)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_string()
}

pub(crate) fn top_level_window_handles(max_count: usize) -> Vec<*mut std::ffi::c_void> {
    struct Ctx {
        self_pid: u32,
        max_count: usize,
        out: Vec<*mut std::ffi::c_void>,
    }

    unsafe extern "system" fn cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = unsafe { &mut *(lparam as *mut Ctx) };
        if ctx.out.len() >= ctx.max_count {
            return 0;
        }
        if unsafe { IsWindowVisible(hwnd) } == 0 || unsafe { IsIconic(hwnd) } != 0 {
            return 1;
        }
        let mut pid: u32 = 0;
        unsafe { GetWindowThreadProcessId(hwnd, &raw mut pid) };
        if pid == 0 || pid == ctx.self_pid {
            return 1;
        }
        let mut cloaked: u32 = 0;
        let cloaked_ok = unsafe {
            DwmGetWindowAttribute(
                hwnd,
                DWMWA_CLOAKED as u32,
                (&raw mut cloaked).cast(),
                std::mem::size_of::<u32>() as u32,
            )
        };
        if cloaked_ok == 0 && cloaked != 0 {
            return 1;
        }
        ctx.out.push(hwnd.cast());
        if ctx.out.len() >= ctx.max_count { 0 } else { 1 }
    }

    let mut ctx = Ctx {
        self_pid: std::process::id(),
        max_count,
        out: Vec::new(),
    };
    unsafe {
        EnumWindows(Some(cb), (&raw mut ctx) as LPARAM);
    }
    ctx.out
}

pub(crate) fn active_window_info() -> (String, String) {
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.is_null() {
        return (String::new(), String::new());
    }
    let mut pid: u32 = 0;
    unsafe { GetWindowThreadProcessId(hwnd, &raw mut pid) };
    let app = if pid > 0 {
        process_name(pid)
    } else {
        String::new()
    };
    let title = window_title(hwnd);
    (app, title)
}

#[cfg(test)]
mod tests {
    use super::window_rect_to_logical;

    #[test]
    fn converts_physical_window_rect_on_scaled_and_secondary_monitors() {
        // 1920x1080 @ 125% primary monitor -> logical 1536x864.
        let r = window_rect_to_logical((250, 125, 1250, 875), (0, 0), 1.25, 1536, 864).unwrap();
        assert_eq!(r, (200.0, 100.0, 800.0, 600.0));

        // Secondary monitor to the left at physical (-1920, 0) @ 100%.
        let sec =
            window_rect_to_logical((-1720, 80, -720, 680), (-1920, 0), 1.0, 1920, 1080).unwrap();
        assert_eq!(sec, (200.0, 80.0, 1000.0, 600.0));

        // Secondary monitor to the right at physical (2560, 0) @ 150% where mon.x would round.
        let right =
            window_rect_to_logical((2710, 150, 3610, 750), (2560, 0), 1.5, 1280, 720).unwrap();
        assert_eq!(right, (100.0, 100.0, 600.0, 400.0));
    }
}
