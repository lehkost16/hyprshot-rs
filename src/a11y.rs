//! Cross-platform OS accessibility element candidate provider for Smart Capture snapping.
//!
//! Each platform queries its native standard accessibility API directly (no visual guessing fallback):
//! - Linux: AT-SPI (`org.a11y.Bus` over `zbus`)
//! - macOS: `AXUIElement` (`ApplicationServices.framework`, requires Accessibility permission)
//! - Windows: `UIAutomation` (`IUIAutomation` over COM)
//!
//! For privacy and speed, only geometry, visibility state, and (on Linux) toolkit/role metadata
//! for Chromium scale detection are queried — never text/value/title.

use crate::compositor::MonitorInfo;
use hyshot_editor::WindowCandidate;
use std::collections::HashMap;

pub(crate) fn element_candidates(
    monitors: &[MonitorInfo],
    window_rects: &HashMap<String, Vec<WindowCandidate>>,
) -> HashMap<String, Vec<WindowCandidate>> {
    #[cfg(target_os = "linux")]
    {
        linux::collect_atspi_candidates(monitors, window_rects)
    }
    #[cfg(target_os = "macos")]
    {
        let _ = window_rects;
        macos::collect_ax_candidates(monitors)
    }
    #[cfg(target_os = "windows")]
    {
        let _ = window_rects;
        windows::collect_uia_candidates(monitors)
    }
}

#[cfg(any(target_os = "macos", target_os = "windows", test))]
fn map_logical_rect_to_monitor(
    monitors: &[MonitorInfo],
    gx: f32,
    gy: f32,
    gw: f32,
    gh: f32,
    win_w: f32,
    win_h: f32,
) -> Option<(String, WindowCandidate)> {
    if gw < 12.0 || gh < 12.0 {
        return None;
    }
    let cx = gx + gw * 0.5;
    let cy = gy + gh * 0.5;
    let mon = monitors.iter().find(|m| {
        cx >= m.x as f32
            && cx < (m.x + m.width) as f32
            && cy >= m.y as f32
            && cy < (m.y + m.height) as f32
    })?;
    let x0 = (gx - mon.x as f32).clamp(0.0, mon.width as f32);
    let y0 = (gy - mon.y as f32).clamp(0.0, mon.height as f32);
    let x1 = (gx + gw - mon.x as f32).clamp(0.0, mon.width as f32);
    let y1 = (gy + gh - mon.y as f32).clamp(0.0, mon.height as f32);
    let cw = x1 - x0;
    let ch = y1 - y0;
    if cw < 12.0 || ch < 12.0 {
        return None;
    }
    if cw >= win_w * 0.98 && ch >= win_h * 0.98 {
        return None;
    }
    Some((
        mon.name.clone(),
        WindowCandidate {
            x: x0,
            y: y0,
            w: cw,
            h: ch,
            title: String::new(),
            source: hyshot_editor::SnapSource::Element,
        },
    ))
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use hyshot_editor::SnapSource;
    use std::collections::VecDeque;
    use std::time::{Duration, Instant};
    use zbus::blocking::{Connection, Proxy};
    use zbus::zvariant::OwnedObjectPath;

    const ATSPI_STATE_DEFUNCT: u32 = 1 << 6;
    const ATSPI_STATE_ICONIFIED: u32 = 1 << 15;
    const ATSPI_STATE_SHOWING: u32 = 1 << 25;
    const ATSPI_STATE_VISIBLE: u32 = 1 << 30;
    const TOTAL_BUDGET: Duration = Duration::from_millis(220);
    const MAX_VISITED_NODES: usize = 512;
    const MAX_DEPTH: usize = 16;
    const MAX_CHILDREN_PER_NODE: usize = 64;

    #[derive(Clone, Copy)]
    struct FrameAnchor {
        mon_name_idx: usize,
        mon_x: f32,
        mon_y: f32,
        origin_x: f32,
        origin_y: f32,
        win_w: f32,
        win_h: f32,
        mon_w: f32,
        mon_h: f32,
        mon_scale: f32,
        is_chromium: bool,
        /// True when AT-SPI frame reported `(0, 0)` (Wayland window-relative coords).
        window_relative: bool,
    }

    pub(super) fn collect_atspi_candidates(
        monitors: &[MonitorInfo],
        window_rects: &HashMap<String, Vec<WindowCandidate>>,
    ) -> HashMap<String, Vec<WindowCandidate>> {
        if monitors.is_empty() {
            return HashMap::new();
        }
        let deadline = Instant::now() + TOTAL_BUDGET;
        let Ok(session) = Connection::session() else {
            return HashMap::new();
        };
        let Ok(bus_proxy) = Proxy::new(&session, "org.a11y.Bus", "/org/a11y/bus", "org.a11y.Bus")
        else {
            return HashMap::new();
        };
        let Ok(addr) = bus_proxy.call::<_, _, String>("GetAddress", &()) else {
            return HashMap::new();
        };
        let Ok(builder) = zbus::blocking::connection::Builder::address(addr.as_str()) else {
            return HashMap::new();
        };
        let Ok(a11y_conn) = builder.method_timeout(Duration::from_millis(80)).build() else {
            return HashMap::new();
        };
        let Ok(apps) = get_children(
            &a11y_conn,
            "org.a11y.atspi.Registry",
            "/org/a11y/atspi/accessible/root",
        ) else {
            return HashMap::new();
        };

        let mut out: HashMap<String, Vec<WindowCandidate>> = HashMap::new();
        let mut anchors: Vec<FrameAnchor> = Vec::new();
        // Queue tracks `(dest, path, depth, anchor_idx, node_scale)` so Chromium's physical-px
        // `document web` subtree scale never leaks onto logical-px browser chrome siblings.
        let mut queue: VecDeque<(String, OwnedObjectPath, usize, usize, f32)> = VecDeque::new();
        let mut visited = 0usize;

        for (dest, path) in apps {
            if Instant::now() >= deadline || visited >= MAX_VISITED_NODES {
                break;
            }
            let Ok(wins) = get_children(&a11y_conn, &dest, path.as_str()) else {
                continue;
            };
            if wins.is_empty() {
                continue;
            }
            let is_chromium = is_chromium_toolkit(&a11y_conn, &dest, path.as_str());
            for (wd, wp) in wins {
                if !is_showing(&a11y_conn, &wd, wp.as_str()) {
                    continue;
                }
                let Some((fx, fy, fw, fh)) = get_extents(&a11y_conn, &wd, wp.as_str()) else {
                    continue;
                };
                let Some(anchor) =
                    match_frame_anchor(monitors, window_rects, fx, fy, fw, fh, is_chromium)
                else {
                    continue;
                };
                let anchor_idx = anchors.len();
                anchors.push(anchor);
                queue.push_back((wd, wp, 0, anchor_idx, 1.0));
            }
        }

        while let Some((dest, path, depth, anchor_idx, mut node_scale)) = queue.pop_front() {
            if Instant::now() >= deadline || visited >= MAX_VISITED_NODES {
                break;
            }
            visited += 1;

            if !is_showing(&a11y_conn, &dest, path.as_str()) {
                continue;
            }
            if depth > 0
                && let Some((rx, ry, rw, rh)) = get_extents(&a11y_conn, &dest, path.as_str())
            {
                let anchor = anchors[anchor_idx];
                if anchor.mon_scale > 1.05 && node_scale <= 1.05 {
                    let is_doc_probe = anchor.is_chromium
                        && (rw as f32 - anchor.win_w * anchor.mon_scale).abs() <= 32.0
                        && (rh as f32) >= anchor.win_h * 0.4
                        && (rh as f32) <= anchor.win_h * anchor.mon_scale + 32.0;
                    let is_doc_web = is_doc_probe
                        && get_role_name(&a11y_conn, &dest, path.as_str()) == "document web";
                    node_scale = resolve_node_scale(anchor, node_scale, rw, rh, is_doc_web);
                }
                if let Some(cand) = map_element_to_monitor(anchor, node_scale, rx, ry, rw, rh) {
                    let mon_name = monitors[anchor.mon_name_idx].name.clone();
                    out.entry(mon_name).or_default().push(cand);
                }
            }
            if depth >= MAX_DEPTH {
                continue;
            }
            if let Ok(children) = get_children(&a11y_conn, &dest, path.as_str()) {
                for (cd, cp) in children.into_iter().take(MAX_CHILDREN_PER_NODE) {
                    queue.push_back((cd, cp, depth + 1, anchor_idx, node_scale));
                }
            }
        }

        out
    }

    fn is_chromium_toolkit(conn: &Connection, dest: &str, path: &str) -> bool {
        let Ok(proxy) = Proxy::new(conn, dest, path, "org.freedesktop.DBus.Properties") else {
            return false;
        };
        let Ok(val) = proxy.call::<_, _, zbus::zvariant::OwnedValue>(
            "Get",
            &("org.a11y.atspi.Application", "ToolkitName"),
        ) else {
            return false;
        };
        let Ok(name) = String::try_from(val) else {
            return false;
        };
        name.eq_ignore_ascii_case("chromium") || name.eq_ignore_ascii_case("electron")
    }

    fn get_role_name(conn: &Connection, dest: &str, path: &str) -> String {
        let Ok(proxy) = Proxy::new(conn, dest, path, "org.a11y.atspi.Accessible") else {
            return String::new();
        };
        proxy.call("GetRoleName", &()).unwrap_or_default()
    }

    fn get_children(
        conn: &Connection,
        dest: &str,
        path: &str,
    ) -> zbus::Result<Vec<(String, OwnedObjectPath)>> {
        let proxy = Proxy::new(conn, dest, path, "org.a11y.atspi.Accessible")?;
        proxy.call("GetChildren", &())
    }

    fn is_showing(conn: &Connection, dest: &str, path: &str) -> bool {
        let Ok(proxy) = Proxy::new(conn, dest, path, "org.a11y.atspi.Accessible") else {
            return false;
        };
        let Ok(state) = proxy.call::<_, _, Vec<u32>>("GetState", &()) else {
            return false;
        };
        let bits = state.first().copied().unwrap_or(0);
        let showing = (bits & ATSPI_STATE_SHOWING) != 0 && (bits & ATSPI_STATE_VISIBLE) != 0;
        let hidden = (bits & (ATSPI_STATE_DEFUNCT | ATSPI_STATE_ICONIFIED)) != 0;
        showing && !hidden
    }

    fn get_extents(conn: &Connection, dest: &str, path: &str) -> Option<(i32, i32, i32, i32)> {
        let proxy = Proxy::new(conn, dest, path, "org.a11y.atspi.Component").ok()?;
        let (x, y, w, h) = proxy
            .call::<_, _, (i32, i32, i32, i32)>("GetExtents", &(0u32,))
            .ok()?;
        (w >= 12 && h >= 12).then_some((x, y, w, h))
    }

    fn match_frame_anchor(
        monitors: &[MonitorInfo],
        window_rects: &HashMap<String, Vec<WindowCandidate>>,
        fx: i32,
        fy: i32,
        fw: i32,
        fh: i32,
        is_chromium: bool,
    ) -> Option<FrameAnchor> {
        let window_relative = fx == 0 && fy == 0;
        let mut best: Option<(f32, FrameAnchor)> = None;
        for (mon_idx, mon) in monitors.iter().enumerate() {
            let Some(cands) = window_rects.get(&mon.name) else {
                continue;
            };
            for win in cands {
                if win.source != SnapSource::Window {
                    continue;
                }
                let dw = (win.w - fw as f32).abs();
                let dh = (win.h - fh as f32).abs();
                // Allow up to 24px tolerance so CSD shadow margins (e.g. Gecko +10px) still anchor.
                if dw <= 24.0 && dh <= 24.0 {
                    let pos_err = if window_relative {
                        0.0
                    } else {
                        (mon.x as f32 + win.x - fx as f32).abs()
                            + (mon.y as f32 + win.y - fy as f32).abs()
                    };
                    let score = dw + dh + pos_err;
                    let (origin_x, origin_y) = if window_relative {
                        let pad_x = (fw as f32 - win.w).max(0.0) * 0.5;
                        let pad_y = (fh as f32 - win.h).max(0.0) * 0.5;
                        (win.x - pad_x, win.y - pad_y)
                    } else {
                        ((fx - mon.x) as f32, (fy - mon.y) as f32)
                    };
                    let anchor = FrameAnchor {
                        mon_name_idx: mon_idx,
                        mon_x: mon.x as f32,
                        mon_y: mon.y as f32,
                        origin_x,
                        origin_y,
                        win_w: win.w,
                        win_h: win.h,
                        mon_w: mon.width as f32,
                        mon_h: mon.height as f32,
                        mon_scale: mon.scale.max(1.0) as f32,
                        is_chromium,
                        window_relative,
                    };
                    if best.is_none_or(|(b, _)| score < b) {
                        best = Some((score, anchor));
                    }
                }
            }
        }
        if let Some((_, anchor)) = best {
            return Some(anchor);
        }
        let cx = fx + fw / 2;
        let cy = fy + fh / 2;
        let (mon_idx, mon) = monitors
            .iter()
            .enumerate()
            .find(|(_, m)| m.x <= cx && cx < m.x + m.width && m.y <= cy && cy < m.y + m.height)?;
        Some(FrameAnchor {
            mon_name_idx: mon_idx,
            mon_x: mon.x as f32,
            mon_y: mon.y as f32,
            origin_x: (fx - mon.x) as f32,
            origin_y: (fy - mon.y) as f32,
            win_w: fw as f32,
            win_h: fh as f32,
            mon_w: mon.width as f32,
            mon_h: mon.height as f32,
            mon_scale: mon.scale.max(1.0) as f32,
            is_chromium,
            window_relative,
        })
    }

    fn resolve_node_scale(
        anchor: FrameAnchor,
        current_scale: f32,
        rw: i32,
        rh: i32,
        is_document_web: bool,
    ) -> f32 {
        if anchor.mon_scale <= 1.05 || current_scale > 1.05 {
            return current_scale;
        }
        let scaled_w = anchor.win_w * anchor.mon_scale;
        let scaled_h = anchor.win_h * anchor.mon_scale;
        let exact_scaled_frame =
            (rw as f32 - scaled_w).abs() <= 32.0 && (rh as f32 - scaled_h).abs() <= 32.0;
        // Tabbed Chromium `document web` matches `win_w * mon_scale` while trimmed by toolbar height.
        let scaled_chromium_doc = anchor.is_chromium
            && is_document_web
            && (rw as f32 - scaled_w).abs() <= 32.0
            && (rh as f32) >= anchor.win_h * 0.4
            && (rh as f32) <= scaled_h + 32.0;
        if exact_scaled_frame || scaled_chromium_doc {
            anchor.mon_scale
        } else {
            current_scale
        }
    }

    fn map_element_to_monitor(
        anchor: FrameAnchor,
        node_scale: f32,
        rx: i32,
        ry: i32,
        rw: i32,
        rh: i32,
    ) -> Option<WindowCandidate> {
        if rw < 12 || rh < 12 {
            return None;
        }
        let s = node_scale.max(1.0);
        let (x, y, w, h) = if anchor.window_relative {
            (
                anchor.origin_x + rx as f32 / s,
                anchor.origin_y + ry as f32 / s,
                rw as f32 / s,
                rh as f32 / s,
            )
        } else {
            (
                rx as f32 / s - anchor.mon_x,
                ry as f32 / s - anchor.mon_y,
                rw as f32 / s,
                rh as f32 / s,
            )
        };
        let x0 = x.clamp(0.0, anchor.mon_w);
        let y0 = y.clamp(0.0, anchor.mon_h);
        let x1 = (x + w).clamp(0.0, anchor.mon_w);
        let y1 = (y + h).clamp(0.0, anchor.mon_h);
        let cw = x1 - x0;
        let ch = y1 - y0;
        if cw < 12.0 || ch < 12.0 {
            return None;
        }
        if cw >= anchor.win_w * 0.98 && ch >= anchor.win_h * 0.98 {
            return None;
        }
        Some(WindowCandidate {
            x: x0,
            y: y0,
            w: cw,
            h: ch,
            title: String::new(),
            source: SnapSource::Element,
        })
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn anchors_wayland_chromium_and_gecko_csd_and_keeps_scroll_docs_logical() {
            let monitors = vec![MonitorInfo {
                name: "eDP-1".into(),
                scale: 1.25,
                x: 0,
                y: 0,
                width: 2048,
                height: 1280,
            }];
            let mut wins = HashMap::new();
            wins.insert(
                "eDP-1".to_string(),
                vec![WindowCandidate {
                    x: 12.0,
                    y: 47.0,
                    w: 2024.0,
                    h: 1221.0,
                    title: "browser".into(),
                    source: SnapSource::Window,
                }],
            );

            // Chromium `--app` window: logical frame, physical `document web` (2530x1527).
            let cr = match_frame_anchor(&monitors, &wins, 0, 0, 2024, 1221, true).unwrap();
            assert_eq!((cr.origin_x, cr.origin_y), (12.0, 47.0));
            let doc_scale = resolve_node_scale(cr, 1.0, 2530, 1527, true);
            assert!((doc_scale - 1.25).abs() < 1e-4);
            let entry = map_element_to_monitor(cr, doc_scale, 1980, 10, 300, 39).unwrap();
            assert!((entry.x - 1596.0).abs() < 0.5);
            assert!((entry.y - 55.0).abs() < 0.5);
            assert!((entry.w - 240.0).abs() < 0.5);
            assert!((entry.h - 31.2).abs() < 0.5);
            assert!(map_element_to_monitor(cr, doc_scale, 0, 0, 2530, 1527).is_none());

            // Tabbed Chromium window: `document web` trimmed vertically by toolbar height.
            let tabbed_scale = resolve_node_scale(cr, 1.0, 2530, 1417, true);
            assert!((tabbed_scale - 1.25).abs() < 1e-4);

            // Zen/Gecko CSD frame (+10px border) stays anchored and keeps tall scrollable doc at 1.0x.
            let gecko = match_frame_anchor(&monitors, &wins, 0, 0, 2034, 1231, false).unwrap();
            assert!((gecko.origin_x - 7.0).abs() < 0.5);
            assert!((gecko.origin_y - 42.0).abs() < 0.5);
            assert!((resolve_node_scale(gecko, 1.0, 1840, 3000, true) - 1.0).abs() < 1e-4);
            let gecko_entry = map_element_to_monitor(gecko, 1.0, 1584, 16, 240, 31).unwrap();
            assert!((gecko_entry.x - 1591.0).abs() < 0.5);
            assert!((gecko_entry.y - 58.0).abs() < 0.5);

            // Secondary monitor with negative global origin subtracts `mon_x` when `!window_relative`.
            let multi = vec![MonitorInfo {
                name: "DP-2".into(),
                scale: 1.5,
                x: -2048,
                y: 0,
                width: 2048,
                height: 1152,
            }];
            let mut mwins = HashMap::new();
            mwins.insert(
                "DP-2".to_string(),
                vec![WindowCandidate {
                    x: 100.0,
                    y: 100.0,
                    w: 1200.0,
                    h: 800.0,
                    title: "app".into(),
                    source: SnapSource::Window,
                }],
            );
            let sec = match_frame_anchor(&multi, &mwins, -1948, 100, 1200, 800, false).unwrap();
            assert!(!sec.window_relative);
            let sec_btn = map_element_to_monitor(sec, 1.0, -1848, 200, 120, 40).unwrap();
            assert!((sec_btn.x - 200.0).abs() < 0.5);
            assert!((sec_btn.y - 200.0).abs() < 0.5);
        }
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use super::*;
    use std::collections::VecDeque;
    use std::ffi::{c_char, c_void};
    use std::ptr;
    use std::time::{Duration, Instant};

    const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
    const K_AX_ERROR_SUCCESS: i32 = 0;
    const K_AX_VALUE_TYPE_CG_POINT: u32 = 1;
    const K_AX_VALUE_TYPE_CG_SIZE: u32 = 2;
    const TOTAL_BUDGET: Duration = Duration::from_millis(200);
    const MAX_APPS: usize = 6;
    const MAX_VISITED_NODES: usize = 400;
    const MAX_DEPTH: usize = 12;
    const MAX_CHILDREN_PER_NODE: isize = 48;

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct AxPoint {
        x: f64,
        y: f64,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct AxSize {
        width: f64,
        height: f64,
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFArrayGetCount(array: *const c_void) -> isize;
        fn CFArrayGetValueAtIndex(array: *const c_void, idx: isize) -> *const c_void;
        fn CFArrayGetTypeID() -> usize;
        fn CFGetTypeID(cf: *const c_void) -> usize;
        fn CFRetain(cf: *const c_void) -> *const c_void;
        fn CFRelease(cf: *const c_void);
        fn CFStringCreateWithCString(
            alloc: *const c_void,
            c_str: *const c_char,
            encoding: u32,
        ) -> *const c_void;
    }

    #[link(name = "ApplicationServices", kind = "framework")]
    unsafe extern "C" {
        fn AXIsProcessTrusted() -> u8;
        fn AXUIElementCreateApplication(pid: i32) -> *const c_void;
        fn AXUIElementSetMessagingTimeout(element: *const c_void, timeout_in_seconds: f32) -> i32;
        fn AXUIElementCopyAttributeValue(
            element: *const c_void,
            attribute: *const c_void,
            value: *mut *const c_void,
        ) -> i32;
        fn AXValueGetTypeID() -> usize;
        fn AXValueGetValue(value: *const c_void, the_type: u32, value_ptr: *mut c_void) -> u8;
    }

    struct CfRef(*const c_void);

    impl Drop for CfRef {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { CFRelease(self.0) };
            }
        }
    }

    fn cf_string(name: &std::ffi::CStr) -> CfRef {
        let ptr = unsafe {
            CFStringCreateWithCString(ptr::null(), name.as_ptr(), K_CF_STRING_ENCODING_UTF8)
        };
        CfRef(ptr)
    }

    fn copy_attr(elem: *const c_void, attr: &CfRef) -> Option<CfRef> {
        if elem.is_null() || attr.0.is_null() {
            return None;
        }
        let mut out: *const c_void = ptr::null();
        let err = unsafe { AXUIElementCopyAttributeValue(elem, attr.0, &raw mut out) };
        if err == K_AX_ERROR_SUCCESS && !out.is_null() {
            Some(CfRef(out))
        } else {
            None
        }
    }

    fn read_bounds(
        elem: *const c_void,
        attr_pos: &CfRef,
        attr_size: &CfRef,
    ) -> Option<(f32, f32, f32, f32)> {
        let ax_value_tid = unsafe { AXValueGetTypeID() };
        let pos_cf = copy_attr(elem, attr_pos)?;
        let size_cf = copy_attr(elem, attr_size)?;
        if unsafe { CFGetTypeID(pos_cf.0) } != ax_value_tid
            || unsafe { CFGetTypeID(size_cf.0) } != ax_value_tid
        {
            return None;
        }
        let mut pt = AxPoint::default();
        let mut sz = AxSize::default();
        let pos_ok = unsafe {
            AXValueGetValue(pos_cf.0, K_AX_VALUE_TYPE_CG_POINT, (&raw mut pt).cast()) != 0
        };
        let sz_ok = unsafe {
            AXValueGetValue(size_cf.0, K_AX_VALUE_TYPE_CG_SIZE, (&raw mut sz).cast()) != 0
        };
        if !pos_ok || !sz_ok || !pt.x.is_finite() || !pt.y.is_finite() {
            return None;
        }
        if !sz.width.is_finite() || !sz.height.is_finite() || sz.width < 12.0 || sz.height < 12.0 {
            return None;
        }
        Some((pt.x as f32, pt.y as f32, sz.width as f32, sz.height as f32))
    }

    fn intersects_any_monitor(monitors: &[MonitorInfo], x: f32, y: f32, w: f32, h: f32) -> bool {
        monitors.iter().any(|m| {
            x + w > m.x as f32
                && x < (m.x + m.width) as f32
                && y + h > m.y as f32
                && y < (m.y + m.height) as f32
        })
    }

    pub(super) fn collect_ax_candidates(
        monitors: &[MonitorInfo],
    ) -> HashMap<String, Vec<WindowCandidate>> {
        if monitors.is_empty() || unsafe { AXIsProcessTrusted() } == 0 {
            return HashMap::new();
        }
        let pids = crate::macos::display::top_level_window_pids(MAX_APPS);
        if pids.is_empty() {
            return HashMap::new();
        }

        let attr_windows = cf_string(c"AXWindows");
        let attr_children = cf_string(c"AXChildren");
        let attr_pos = cf_string(c"AXPosition");
        let attr_size = cf_string(c"AXSize");
        let array_tid = unsafe { CFArrayGetTypeID() };

        let deadline = Instant::now() + TOTAL_BUDGET;
        let mut out: HashMap<String, Vec<WindowCandidate>> = HashMap::new();
        let mut queue: VecDeque<(CfRef, usize, f32, f32)> = VecDeque::new();
        let mut visited = 0usize;

        for pid in pids {
            if Instant::now() >= deadline {
                break;
            }
            let app = CfRef(unsafe { AXUIElementCreateApplication(pid) });
            if app.0.is_null() {
                continue;
            }
            unsafe {
                AXUIElementSetMessagingTimeout(app.0, 0.08);
            }
            let Some(wins) = copy_attr(app.0, &attr_windows) else {
                continue;
            };
            if unsafe { CFGetTypeID(wins.0) } != array_tid {
                continue;
            }
            let count = unsafe { CFArrayGetCount(wins.0) }.min(8);
            for i in 0..count {
                let ptr = unsafe { CFArrayGetValueAtIndex(wins.0, i) };
                if ptr.is_null() {
                    continue;
                }
                let Some((wx, wy, ww, wh)) = read_bounds(ptr, &attr_pos, &attr_size) else {
                    continue;
                };
                if !intersects_any_monitor(monitors, wx, wy, ww, wh) {
                    continue;
                }
                let retained = CfRef(unsafe { CFRetain(ptr) });
                queue.push_back((retained, 0, ww, wh));
            }
        }

        while let Some((elem, depth, win_w, win_h)) = queue.pop_front() {
            if Instant::now() >= deadline || visited >= MAX_VISITED_NODES {
                break;
            }
            visited += 1;

            if depth > 0
                && let Some((x, y, w, h)) = read_bounds(elem.0, &attr_pos, &attr_size)
                && let Some((mon_name, cand)) =
                    map_logical_rect_to_monitor(monitors, x, y, w, h, win_w, win_h)
            {
                out.entry(mon_name).or_default().push(cand);
            }
            if depth >= MAX_DEPTH {
                continue;
            }
            let Some(children) = copy_attr(elem.0, &attr_children) else {
                continue;
            };
            if unsafe { CFGetTypeID(children.0) } != array_tid {
                continue;
            }
            let count = unsafe { CFArrayGetCount(children.0) }.min(MAX_CHILDREN_PER_NODE);
            for i in 0..count {
                let child = unsafe { CFArrayGetValueAtIndex(children.0, i) };
                if !child.is_null() {
                    let retained = CfRef(unsafe { CFRetain(child) });
                    queue.push_back((retained, depth + 1, win_w, win_h));
                }
            }
        }

        out
    }
}

#[cfg(target_os = "windows")]
mod windows {
    use super::*;
    use ::windows::Win32::Foundation::HWND;
    use ::windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
        CoUninitialize,
    };
    use ::windows::Win32::UI::Accessibility::{
        CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationTreeWalker,
    };
    use std::collections::VecDeque;
    use std::time::{Duration, Instant};

    const TOTAL_BUDGET: Duration = Duration::from_millis(220);
    const MAX_WINDOWS: usize = 6;
    const MAX_VISITED_NODES: usize = 512;
    const MAX_DEPTH: usize = 14;
    const MAX_CHILDREN_PER_NODE: usize = 64;

    struct ComGuard(bool);

    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.0 {
                unsafe { CoUninitialize() };
            }
        }
    }

    pub(super) fn collect_uia_candidates(
        monitors: &[MonitorInfo],
    ) -> HashMap<String, Vec<WindowCandidate>> {
        if monitors.is_empty() {
            return HashMap::new();
        }
        let hwnds = crate::windows::display::top_level_window_handles(MAX_WINDOWS);
        if hwnds.is_empty() {
            return HashMap::new();
        }
        let phys_monitors: Vec<(String, i32, i32, i32, i32, f64)> = monitors
            .iter()
            .filter_map(|m| {
                let (px, py, pw, ph) = crate::windows::display::physical_monitor_rect(&m.name)?;
                Some((m.name.clone(), px, py, pw, ph, m.scale.max(0.5)))
            })
            .collect();
        if phys_monitors.is_empty() {
            return HashMap::new();
        }

        let com_ok = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
        let _com = ComGuard(com_ok);

        let Ok(automation): ::windows::core::Result<IUIAutomation> =
            (unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) })
        else {
            return HashMap::new();
        };
        let Ok(walker): ::windows::core::Result<IUIAutomationTreeWalker> =
            (unsafe { automation.ControlViewWalker() })
        else {
            return HashMap::new();
        };

        let deadline = Instant::now() + TOTAL_BUDGET;
        let mut out: HashMap<String, Vec<WindowCandidate>> = HashMap::new();
        let mut queue: VecDeque<(IUIAutomationElement, usize, i32, i32)> = VecDeque::new();
        let mut visited = 0usize;

        for raw_hwnd in hwnds {
            if Instant::now() >= deadline {
                break;
            }
            let Ok(root) = (unsafe { automation.ElementFromHandle(HWND(raw_hwnd)) }) else {
                continue;
            };
            let Ok(rect) = (unsafe { root.CurrentBoundingRectangle() }) else {
                continue;
            };
            let ww = rect.right - rect.left;
            let wh = rect.bottom - rect.top;
            if ww >= 32 && wh >= 24 {
                queue.push_back((root, 0, ww, wh));
            }
        }

        while let Some((elem, depth, win_pw, win_ph)) = queue.pop_front() {
            if Instant::now() >= deadline || visited >= MAX_VISITED_NODES {
                break;
            }
            visited += 1;

            if unsafe { elem.CurrentIsOffscreen() }.is_ok_and(|b| b.as_bool()) {
                continue;
            }
            if depth > 0
                && let Ok(r) = (unsafe { elem.CurrentBoundingRectangle() })
                && let Some((mon_name, cand)) = map_physical_rect_to_monitor(
                    monitors,
                    &phys_monitors,
                    r.left,
                    r.top,
                    r.right,
                    r.bottom,
                    win_pw,
                    win_ph,
                )
            {
                out.entry(mon_name).or_default().push(cand);
            }
            if depth >= MAX_DEPTH {
                continue;
            }
            let Ok(mut child_opt) = (unsafe { walker.GetFirstChildElement(&elem) }).map(Some)
            else {
                continue;
            };
            let mut count = 0usize;
            while let Some(child) = child_opt.take() {
                if count >= MAX_CHILDREN_PER_NODE {
                    break;
                }
                count += 1;
                let next = unsafe { walker.GetNextSiblingElement(&child) }.ok();
                queue.push_back((child, depth + 1, win_pw, win_ph));
                child_opt = next;
            }
        }

        out
    }

    #[allow(clippy::too_many_arguments)]
    fn map_physical_rect_to_monitor(
        monitors: &[MonitorInfo],
        phys_monitors: &[(String, i32, i32, i32, i32, f64)],
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
        win_pw: i32,
        win_ph: i32,
    ) -> Option<(String, WindowCandidate)> {
        let pw = right - left;
        let ph = bottom - top;
        if pw < 16 || ph < 16 {
            return None;
        }
        let cx = left + pw / 2;
        let cy = top + ph / 2;
        let (name, px, py, mon_pw, mon_ph, scale) =
            phys_monitors.iter().find(|(_, px, py, mpw, mph, _)| {
                cx >= *px && cx < px + mpw && cy >= *py && cy < py + mph
            })?;
        let mon = monitors.iter().find(|m| &m.name == name)?;
        // Check full-window skip in physical pixels so mixed-DPI spanning windows stay exact.
        if pw as f64 >= win_pw as f64 * 0.98 && ph as f64 >= win_ph as f64 * 0.98 {
            return None;
        }
        let _ = (mon_pw, mon_ph);
        let s = *scale;
        let gx = mon.x as f32 + ((left - px) as f64 / s) as f32;
        let gy = mon.y as f32 + ((top - py) as f64 / s) as f32;
        let gw = (pw as f64 / s) as f32;
        let gh = (ph as f64 / s) as f32;
        map_logical_rect_to_monitor(monitors, gx, gy, gw, gh, f32::MAX, f32::MAX)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn map_logical_rect_clips_to_monitor_and_skips_full_window() {
        let monitors = vec![MonitorInfo {
            name: "display-1".into(),
            scale: 2.0,
            x: 1440,
            y: 0,
            width: 1728,
            height: 1117,
        }];
        let (name, cand) =
            map_logical_rect_to_monitor(&monitors, 1540.0, 80.0, 220.0, 44.0, 1200.0, 800.0)
                .unwrap();
        assert_eq!(name, "display-1");
        assert_eq!(cand.source, hyshot_editor::SnapSource::Element);
        assert_eq!((cand.x, cand.y, cand.w, cand.h), (100.0, 80.0, 220.0, 44.0));
        assert!(
            map_logical_rect_to_monitor(&monitors, 1440.0, 0.0, 1200.0, 800.0, 1200.0, 800.0)
                .is_none()
        );
    }
}
