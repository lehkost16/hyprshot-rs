use anyhow::Result;
use slate_capture::WindowCandidate;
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
    EnumChildWindows, EnumWindows, GWL_EXSTYLE, GetClassNameW, GetForegroundWindow,
    GetLayeredWindowAttributes, GetWindowLongPtrW, GetWindowRect, GetWindowTextLengthW,
    GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindowVisible, LWA_ALPHA, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
};

use crate::platform::compositor::MonitorInfo;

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

#[derive(Clone, Debug)]
pub(crate) struct WindowHwndInfo {
    pub hwnd: isize,
    pub phys_rect: (i32, i32, i32, i32),
    pub class_name: String,
}

fn window_class_name(hwnd: HWND) -> String {
    let mut buf = [0u16; 128];
    let n = unsafe { GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
    if n <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buf[..n as usize])
}

fn is_ignored_shell_or_overlay_window(hwnd: HWND, class_name: &str) -> bool {
    if matches!(
        class_name,
        "Progman" | "WorkerW" | "EdgeUiInputTopWndClass" | "Shell_InputSwitchTopLevelWindow"
    ) || class_name.starts_with("komoborder")
    {
        return true;
    }
    let ex = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
    // Non-activatable tool windows (e.g. tiling WM focus borders, HUD overlays) must not
    // occlude the real application window behind them.
    if (ex & WS_EX_NOACTIVATE) != 0 && (ex & WS_EX_TOOLWINDOW) != 0 {
        return true;
    }
    if (ex & WS_EX_LAYERED) != 0 {
        // Click-through layered overlays (e.g. HUDs, borders) never block underlying app windows.
        if (ex & WS_EX_TRANSPARENT) != 0 {
            return true;
        }
        let mut alpha: u8 = 255;
        let mut flags: u32 = 0;
        let ok = unsafe {
            GetLayeredWindowAttributes(hwnd, std::ptr::null_mut(), &raw mut alpha, &raw mut flags)
        };
        if ok != 0 && (flags & LWA_ALPHA) != 0 && alpha == 0 {
            return true;
        }
    }
    false
}

fn enumerate_visible_windows(
    monitors: &[MonitorInfo],
) -> (HashMap<String, Vec<WindowCandidate>>, Vec<WindowHwndInfo>) {
    struct Ctx<'a> {
        monitors: &'a [MonitorInfo],
        self_pid: u32,
        candidates: HashMap<String, Vec<WindowCandidate>>,
        hwnds: Vec<WindowHwndInfo>,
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
        let class_name = window_class_name(hwnd);
        if is_ignored_shell_or_overlay_window(hwnd, &class_name) {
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
        ctx.hwnds.push(WindowHwndInfo {
            hwnd: hwnd as isize,
            phys_rect: (rect.left, rect.top, rect.right, rect.bottom),
            class_name,
        });
        ctx.candidates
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
                source: slate_capture::SnapSource::Window,
            });
        1
    }

    let mut ctx = Ctx {
        monitors,
        self_pid: std::process::id(),
        candidates: HashMap::new(),
        hwnds: Vec::new(),
    };
    unsafe {
        EnumWindows(Some(enum_cb), (&raw mut ctx) as LPARAM);
    }
    (ctx.candidates, ctx.hwnds)
}

pub(crate) fn window_candidates(monitors: &[MonitorInfo]) -> HashMap<String, Vec<WindowCandidate>> {
    enumerate_visible_windows(monitors).0
}

pub(crate) fn top_level_window_hwnds(monitors: &[MonitorInfo]) -> Vec<WindowHwndInfo> {
    enumerate_visible_windows(monitors).1
}

/// Finds Chromium/Electron/Helium render host child HWNDs inside a top-level window.
pub(crate) fn find_chromium_render_hwnds(parent: isize) -> Vec<isize> {
    struct Ctx {
        out: Vec<isize>,
    }
    unsafe extern "system" fn cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = unsafe { &mut *(lparam as *mut Ctx) };
        if unsafe { IsWindowVisible(hwnd) } == 0 {
            return 1;
        }
        let cls = window_class_name(hwnd);
        if cls == "Chrome_RenderWidgetHostHWND" || cls == "LegacyRenderWidgetHostHWND" {
            ctx.out.push(hwnd as isize);
        }
        1
    }
    let mut ctx = Ctx { out: Vec::new() };
    unsafe {
        EnumChildWindows(parent as HWND, Some(cb), (&raw mut ctx) as LPARAM);
    }
    ctx.out
}

/// Finds the best visible child HWND inside `parent` containing physical screen point `(px, py)`.
/// Explicitly skips Chromium's GPU-only `Intermediate D3D Window` so web-content hit-tests land
/// directly on `Chrome_RenderWidgetHostHWND`.
pub(crate) fn find_deepest_child_hwnd_at(parent: isize, px: i32, py: i32) -> Option<isize> {
    struct Ctx {
        px: i32,
        py: i32,
        best_chromium: Option<(i64, isize)>,
        best_other: Option<(i64, isize)>,
    }
    unsafe extern "system" fn cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = unsafe { &mut *(lparam as *mut Ctx) };
        if unsafe { IsWindowVisible(hwnd) } == 0 {
            return 1;
        }
        let mut rect = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        if unsafe { GetWindowRect(hwnd, &raw mut rect) } == 0 {
            return 1;
        }
        if ctx.px < rect.left || ctx.px >= rect.right || ctx.py < rect.top || ctx.py >= rect.bottom
        {
            return 1;
        }
        let w = (rect.right - rect.left).max(0) as i64;
        let h = (rect.bottom - rect.top).max(0) as i64;
        if w < 12 || h < 12 {
            return 1;
        }
        let cls = window_class_name(hwnd);
        if cls == "Intermediate D3D Window" {
            return 1;
        }
        let area = w * h;
        if cls == "Chrome_RenderWidgetHostHWND" || cls == "LegacyRenderWidgetHostHWND" {
            if ctx.best_chromium.is_none_or(|(ba, _)| area <= ba) {
                ctx.best_chromium = Some((area, hwnd as isize));
            }
        } else if ctx.best_other.is_none_or(|(ba, _)| area <= ba) {
            ctx.best_other = Some((area, hwnd as isize));
        }
        1
    }
    let mut ctx = Ctx {
        px,
        py,
        best_chromium: None,
        best_other: None,
    };
    unsafe {
        EnumChildWindows(parent as HWND, Some(cb), (&raw mut ctx) as LPARAM);
    }
    ctx.best_chromium.or(ctx.best_other).map(|(_, hwnd)| hwnd)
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
