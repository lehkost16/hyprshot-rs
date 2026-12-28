//! Cross-platform OS accessibility hit-test provider for Smart Capture snapping.
//!
//! Each platform queries its native standard accessibility API on demand at the cursor position
//! and walks the ancestor chain (`Parent`) so deep Electron/web trees never hit BFS depth/node caps:
//! - Linux: AT-SPI `Component.GetAccessibleAtPoint` + `Accessible.Parent` (`zbus`)
//! - macOS: `AXUIElementCopyElementAtPosition` + `AXParent` (`ApplicationServices.framework`)
//! - Windows: `IUIAutomation::ElementFromPoint` + `ControlViewWalker::GetParentElement` (COM)
//!
//! For privacy and speed, only geometry, visibility state, and (on Linux Chromium) role/toolkit
//! metadata for scale conversion are queried — never text/value/title.

use crate::platform::compositor::MonitorInfo;
use slate_capture::WindowCandidate;
use std::collections::HashMap;

pub(crate) struct SnapHitSession {
    #[cfg(target_os = "linux")]
    inner: linux::AtspiHitSession,
    #[cfg(target_os = "macos")]
    inner: macos::AxHitSession,
    #[cfg(target_os = "windows")]
    inner: windows::UiaHitSession,
}

impl SnapHitSession {
    pub(crate) fn new(
        monitors: &[MonitorInfo],
        window_rects: &HashMap<String, Vec<WindowCandidate>>,
        window_titles: &HashMap<String, Vec<String>>,
    ) -> Self {
        #[cfg(target_os = "macos")]
        let _ = window_titles;
        #[cfg(target_os = "windows")]
        let _ = (window_rects, window_titles);
        Self {
            #[cfg(target_os = "linux")]
            inner: linux::AtspiHitSession::new(monitors, window_rects, window_titles),
            #[cfg(target_os = "macos")]
            inner: macos::AxHitSession::new(monitors, window_rects),
            #[cfg(target_os = "windows")]
            inner: windows::UiaHitSession::new(monitors),
        }
    }

    pub(crate) fn hit_test(
        &self,
        monitor_name: &str,
        local_x: f32,
        local_y: f32,
    ) -> Vec<WindowCandidate> {
        self.inner.hit_test(monitor_name, local_x, local_y)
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
            source: slate_capture::SnapSource::Element,
        },
    ))
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use slate_capture::SnapSource;
    use std::sync::Mutex;
    use std::time::{Duration, Instant};
    use zbus::blocking::{Connection, Proxy};
    use zbus::zvariant::{OwnedObjectPath, OwnedValue};

    const ATSPI_STATE_DEFUNCT: u32 = 1 << 6;
    const ATSPI_STATE_ICONIFIED: u32 = 1 << 15;
    const ATSPI_STATE_SHOWING: u32 = 1 << 25;
    const ATSPI_STATE_VISIBLE: u32 = 1 << 30;
    const INIT_BUDGET: Duration = Duration::from_millis(180);
    const HIT_BUDGET: Duration = Duration::from_millis(120);
    const MAX_DRILL_STEPS: usize = 12;
    const MAX_PARENT_STEPS: usize = 48;

    #[derive(Clone, Copy)]
    struct FrameAnchor {
        mon_x: f32,
        mon_y: f32,
        win_x: f32,
        win_y: f32,
        origin_x: f32,
        origin_y: f32,
        atspi_x: f32,
        atspi_y: f32,
        win_w: f32,
        win_h: f32,
        mon_w: f32,
        mon_h: f32,
        mon_scale: f32,
        is_chromium: bool,
        /// True when AT-SPI frame reported `(0, 0)` (Wayland window-relative coords).
        window_relative: bool,
        /// True when non-zero AT-SPI frame origin differs from compositor global position.
        displaced_origin: bool,
    }

    struct RawAtspiFrame {
        dest: String,
        path: String,
        app_name: String,
        win_name: String,
        fx: i32,
        fy: i32,
        fw: i32,
        fh: i32,
        is_chromium: bool,
    }

    struct AtspiFrame {
        mon_name: String,
        win_idx: usize,
        #[cfg(test)]
        title_rank: u8,
        #[cfg(test)]
        class_match: bool,
        dest: String,
        path: String,
        anchor: FrameAnchor,
    }

    struct SessionState {
        conn: Connection,
        frames: Vec<AtspiFrame>,
        windows_by_mon: HashMap<String, Vec<WindowCandidate>>,
    }

    pub(super) struct AtspiHitSession {
        state: Option<Mutex<SessionState>>,
    }

    impl AtspiHitSession {
        pub(super) fn new(
            monitors: &[MonitorInfo],
            window_rects: &HashMap<String, Vec<WindowCandidate>>,
            window_titles: &HashMap<String, Vec<String>>,
        ) -> Self {
            Self {
                state: init_session(monitors, window_rects, window_titles).map(Mutex::new),
            }
        }

        pub(super) fn hit_test(
            &self,
            monitor_name: &str,
            local_x: f32,
            local_y: f32,
        ) -> Vec<WindowCandidate> {
            let Some(lock) = &self.state else {
                return Vec::new();
            };
            let Ok(guard) = lock.lock() else {
                return Vec::new();
            };
            // Only query the frontmost z-ordered window so obscured windows never bleed through.
            let Some((front_win_idx, _)) =
                guard.windows_by_mon.get(monitor_name).and_then(|wins| {
                    wins.iter().enumerate().find(|(_, w)| {
                        w.source == SnapSource::Window
                            && local_x >= w.x
                            && local_x <= w.x + w.w
                            && local_y >= w.y
                            && local_y <= w.y + w.h
                    })
                })
            else {
                return Vec::new();
            };
            let Some(frame) = guard
                .frames
                .iter()
                .find(|f| f.mon_name == monitor_name && f.win_idx == front_win_idx)
            else {
                return Vec::new();
            };

            let deadline = Instant::now() + HIT_BUDGET;
            hit_test_frame(&guard.conn, frame, local_x, local_y, deadline)
        }
    }

    fn init_session(
        monitors: &[MonitorInfo],
        window_rects: &HashMap<String, Vec<WindowCandidate>>,
        window_titles: &HashMap<String, Vec<String>>,
    ) -> Option<SessionState> {
        if monitors.is_empty() {
            return None;
        }
        let visible_classes: Vec<&str> = window_rects
            .values()
            .flat_map(|wins| {
                wins.iter()
                    .filter(|w| w.source == SnapSource::Window && !w.title.trim().is_empty())
                    .map(|w| w.title.as_str())
            })
            .collect();
        if visible_classes.is_empty() {
            return None;
        }

        let deadline = Instant::now() + INIT_BUDGET;
        let session = Connection::session().ok()?;
        let bus_proxy =
            Proxy::new(&session, "org.a11y.Bus", "/org/a11y/bus", "org.a11y.Bus").ok()?;
        let addr: String = bus_proxy.call("GetAddress", &()).ok()?;
        let conn = zbus::blocking::connection::Builder::address(addr.as_str())
            .ok()?
            .method_timeout(Duration::from_millis(65))
            .build()
            .ok()?;
        let apps = get_children(
            &conn,
            "org.a11y.atspi.Registry",
            "/org/a11y/atspi/accessible/root",
        )
        .ok()?;

        let mut raw_frames = Vec::new();
        for (dest, path) in apps {
            if Instant::now() >= deadline {
                break;
            }
            let app_name = get_accessible_name(&conn, &dest, path.as_str());
            if !is_generic_app_name(&app_name)
                && !visible_classes
                    .iter()
                    .any(|cls| app_matches_window_class(&app_name, cls))
            {
                continue;
            }
            let Ok(wins) = get_children(&conn, &dest, path.as_str()) else {
                continue;
            };
            if wins.is_empty() {
                continue;
            }
            let is_chromium = is_chromium_toolkit(&conn, &dest, path.as_str());
            for (wd, wp) in wins {
                if Instant::now() >= deadline {
                    break;
                }
                if wp.as_str().ends_with("/null") || !is_showing(&conn, &wd, wp.as_str()) {
                    continue;
                }
                let Some((fx, fy, fw, fh)) = get_extents(&conn, &wd, wp.as_str()) else {
                    continue;
                };
                let win_name = get_accessible_name(&conn, &wd, wp.as_str());
                raw_frames.push(RawAtspiFrame {
                    dest: wd,
                    path: wp.to_string(),
                    app_name: app_name.clone(),
                    win_name,
                    fx,
                    fy,
                    fw,
                    fh,
                    is_chromium,
                });
            }
        }
        let frames = assign_frame_anchors(monitors, window_rects, window_titles, raw_frames);
        if frames.is_empty() {
            return None;
        }
        Some(SessionState {
            conn,
            frames,
            windows_by_mon: window_rects.clone(),
        })
    }

    fn hit_test_frame(
        conn: &Connection,
        frame: &AtspiFrame,
        local_x: f32,
        local_y: f32,
        deadline: Instant,
    ) -> Vec<WindowCandidate> {
        let a = frame.anchor;
        let (primary_x, primary_y, fallback_xy) = hit_query_points(a, local_x, local_y);
        let mut hit = drill_at_point(
            conn,
            &frame.dest,
            &frame.path,
            primary_x,
            primary_y,
            deadline,
        );
        if hit.is_none()
            && let Some((fx, fy)) = fallback_xy
        {
            hit = drill_at_point(conn, &frame.dest, &frame.path, fx, fy, deadline);
        }
        let Some((leaf_dest, leaf_path)) = hit else {
            return Vec::new();
        };
        if !is_showing(conn, &leaf_dest, &leaf_path) {
            return Vec::new();
        }

        // Collect leaf -> frame child, then reverse so `resolve_node_scale` runs top-down.
        let mut chain_bottom_up: Vec<(bool, i32, i32, i32, i32)> = Vec::new();
        let mut cur_dest = leaf_dest;
        let mut cur_path = leaf_path;
        let check_role = a.is_chromium && a.mon_scale > 1.05;
        let scaled_w = a.win_w * a.mon_scale;
        let scaled_h = a.win_h * a.mon_scale;
        for _ in 0..MAX_PARENT_STEPS {
            if Instant::now() >= deadline || cur_path == frame.path || is_terminal_path(&cur_path) {
                break;
            }
            if let Some((rx, ry, rw, rh)) = get_extents(conn, &cur_dest, &cur_path) {
                let fits_scaled_doc = (rw as f32 - scaled_w).abs() <= 32.0
                    || (rx as f32 + rw as f32) > a.win_w * 1.02
                    || (ry as f32 + rh as f32) > a.win_h * 1.02;
                let is_doc_web = check_role
                    && fits_scaled_doc
                    && (rw as f32) <= scaled_w + 32.0
                    && (rh as f32) >= a.win_h * 0.25
                    && (rh as f32) <= scaled_h + 32.0
                    && get_role_name(conn, &cur_dest, &cur_path) == "document web";
                chain_bottom_up.push((is_doc_web, rx, ry, rw, rh));
            }
            let Some((pd, pp)) = get_parent(conn, &cur_dest, &cur_path) else {
                break;
            };
            if pp == cur_path || is_terminal_path(&pp) {
                break;
            }
            cur_dest = pd;
            cur_path = pp;
        }
        chain_bottom_up.reverse();
        map_chain_to_monitor(a, &chain_bottom_up)
    }

    fn hit_query_points(
        a: FrameAnchor,
        local_x: f32,
        local_y: f32,
    ) -> (i32, i32, Option<(i32, i32)>) {
        if a.window_relative {
            let flx = local_x - a.origin_x;
            let fly = local_y - a.origin_y;
            // Wayland Chromium, Electron, and Gecko all expect physical px in `GetAccessibleAtPoint`.
            let px = (flx * a.mon_scale).round() as i32;
            let py = (fly * a.mon_scale).round() as i32;
            let fallback = (a.mon_scale > 1.05 && !a.is_chromium)
                .then_some((flx.round() as i32, fly.round() as i32));
            (px, py, fallback)
        } else if a.displaced_origin {
            let ax = a.atspi_x + (local_x - a.win_x);
            let ay = a.atspi_y + (local_y - a.win_y);
            if a.is_chromium && a.mon_scale > 1.05 {
                (
                    (ax * a.mon_scale).round() as i32,
                    (ay * a.mon_scale).round() as i32,
                    Some((ax.round() as i32, ay.round() as i32)),
                )
            } else {
                (ax.round() as i32, ay.round() as i32, None)
            }
        } else {
            let gx = a.mon_x + local_x;
            let gy = a.mon_y + local_y;
            if a.is_chromium && a.mon_scale > 1.05 {
                (
                    (gx * a.mon_scale).round() as i32,
                    (gy * a.mon_scale).round() as i32,
                    Some((gx.round() as i32, gy.round() as i32)),
                )
            } else {
                (gx.round() as i32, gy.round() as i32, None)
            }
        }
    }

    fn drill_at_point(
        conn: &Connection,
        dest: &str,
        frame_path: &str,
        x: i32,
        y: i32,
        deadline: Instant,
    ) -> Option<(String, String)> {
        let mut cur_dest = dest.to_string();
        let mut cur_path = frame_path.to_string();
        let mut found = false;
        for _ in 0..MAX_DRILL_STEPS {
            if Instant::now() >= deadline {
                break;
            }
            let Some((nd, np)) = get_accessible_at_point(conn, &cur_dest, &cur_path, x, y) else {
                break;
            };
            if np == cur_path || is_terminal_path(&np) {
                break;
            }
            cur_dest = nd;
            cur_path = np;
            found = true;
        }
        found.then_some((cur_dest, cur_path))
    }

    fn is_terminal_path(path: &str) -> bool {
        path.ends_with("/null") || path.ends_with("/root")
    }

    fn map_chain_to_monitor(
        anchor: FrameAnchor,
        top_down_nodes: &[(bool, i32, i32, i32, i32)],
    ) -> Vec<WindowCandidate> {
        let mut node_scale = 1.0f32;
        let mut out = Vec::with_capacity(top_down_nodes.len());
        for &(is_doc_web, rx, ry, rw, rh) in top_down_nodes {
            node_scale = resolve_node_scale(anchor, node_scale, rx, ry, rw, rh, is_doc_web);
            if let Some(cand) = map_element_to_monitor(anchor, node_scale, rx, ry, rw, rh) {
                out.push(cand);
            }
        }
        out
    }

    fn get_accessible_name(conn: &Connection, dest: &str, path: &str) -> String {
        let Ok(proxy) = Proxy::new(conn, dest, path, "org.freedesktop.DBus.Properties") else {
            return String::new();
        };
        let Ok(val) = proxy.call::<_, _, OwnedValue>("Get", &("org.a11y.atspi.Accessible", "Name"))
        else {
            return String::new();
        };
        String::try_from(val).unwrap_or_default()
    }

    fn normalize_app_token(s: &str) -> String {
        s.chars()
            .filter(|c| !matches!(c, '-' | '_' | ' ' | '.'))
            .flat_map(char::to_lowercase)
            .collect()
    }

    fn is_generic_app_name(app_name: &str) -> bool {
        let norm = normalize_app_token(app_name);
        norm.is_empty() || matches!(norm.as_str(), "electron" | "chromium" | "gtk" | "qt")
    }

    fn app_matches_window_class(app_name: &str, win_class: &str) -> bool {
        let a_raw = app_name.trim().to_ascii_lowercase();
        let w_raw = win_class.trim().to_ascii_lowercase();
        if a_raw.is_empty() || w_raw.is_empty() {
            return false;
        }
        if a_raw == w_raw || w_raw.contains(&a_raw) || a_raw.contains(&w_raw) {
            return true;
        }
        let a = normalize_app_token(&a_raw);
        let w = normalize_app_token(&w_raw);
        !a.is_empty() && !w.is_empty() && (a == w || w.contains(&a) || a.contains(&w))
    }

    fn title_match_rank(atspi_win_name: &str, raw_title: &str) -> u8 {
        let a = atspi_win_name.trim().to_ascii_lowercase();
        let r = raw_title.trim().to_ascii_lowercase();
        if a.is_empty() || r.is_empty() {
            return 1;
        }
        if a == r {
            return 3;
        }
        if a.contains(&r) || r.contains(&a) {
            return 2;
        }
        let a_prefix = a.trim_end_matches(['.', '…', ' ']);
        let r_prefix = r.trim_end_matches(['.', '…', ' ']);
        if a_prefix.chars().count() >= 6
            && r_prefix.chars().count() >= 6
            && (r_prefix.starts_with(a_prefix) || a_prefix.starts_with(r_prefix))
        {
            2
        } else {
            0
        }
    }

    fn is_chromium_toolkit(conn: &Connection, dest: &str, path: &str) -> bool {
        let Ok(proxy) = Proxy::new(conn, dest, path, "org.freedesktop.DBus.Properties") else {
            return false;
        };
        let Ok(val) =
            proxy.call::<_, _, OwnedValue>("Get", &("org.a11y.atspi.Application", "ToolkitName"))
        else {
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

    fn get_parent(conn: &Connection, dest: &str, path: &str) -> Option<(String, String)> {
        let proxy = Proxy::new(conn, dest, path, "org.freedesktop.DBus.Properties").ok()?;
        let val: OwnedValue = proxy
            .call("Get", &("org.a11y.atspi.Accessible", "Parent"))
            .ok()?;
        let (pd, pp): (String, OwnedObjectPath) = val.try_into().ok()?;
        Some((pd, pp.to_string()))
    }

    fn get_accessible_at_point(
        conn: &Connection,
        dest: &str,
        path: &str,
        x: i32,
        y: i32,
    ) -> Option<(String, String)> {
        let proxy = Proxy::new(conn, dest, path, "org.a11y.atspi.Component").ok()?;
        let (nd, np): (String, OwnedObjectPath) =
            proxy.call("GetAccessibleAtPoint", &(x, y, 0u32)).ok()?;
        Some((nd, np.to_string()))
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

    fn build_anchor_for_window(
        mon: &MonitorInfo,
        win: &WindowCandidate,
        fx: i32,
        fy: i32,
        fw: i32,
        fh: i32,
        is_chromium: bool,
    ) -> (f32, f32, bool, FrameAnchor) {
        let window_relative = fx == 0 && fy == 0;
        let dw = (win.w - fw as f32).abs();
        let dh = (win.h - fh as f32).abs();
        let pos_err = if window_relative {
            0.0
        } else {
            (mon.x as f32 + win.x - fx as f32).abs() + (mon.y as f32 + win.y - fy as f32).abs()
        };
        // Non-zero AT-SPI origins far from the compositor rect (e.g. Wayland Qt windows) are
        // treated as AT-SPI-local frame origins rather than global desktop coordinates.
        let displaced_origin = !window_relative
            && ((fx as f32 - (mon.x as f32 + win.x)).abs() > 24.0
                || (fy as f32 - (mon.y as f32 + win.y)).abs() > 24.0);
        let exact_global_pos = !window_relative && !displaced_origin;
        let (origin_x, origin_y) = if window_relative || displaced_origin {
            let pad_x = (fw as f32 - win.w).max(0.0) * 0.5;
            let pad_y = (fh as f32 - win.h).max(0.0) * 0.5;
            (win.x - pad_x, win.y - pad_y)
        } else {
            ((fx - mon.x) as f32, (fy - mon.y) as f32)
        };
        let anchor = FrameAnchor {
            mon_x: mon.x as f32,
            mon_y: mon.y as f32,
            win_x: win.x,
            win_y: win.y,
            origin_x,
            origin_y,
            atspi_x: fx as f32,
            atspi_y: fy as f32,
            win_w: win.w,
            win_h: win.h,
            mon_w: mon.width as f32,
            mon_h: mon.height as f32,
            mon_scale: mon.scale.max(1.0) as f32,
            is_chromium,
            window_relative,
            displaced_origin,
        };
        (dw + dh, pos_err, exact_global_pos, anchor)
    }

    fn is_anchor_eligible(app_name: &str, win_class: &str, title_rank: u8) -> bool {
        if title_rank == 0 {
            return false;
        }
        let class_match = app_matches_window_class(app_name, win_class);
        if title_rank == 1 {
            // Never allow empty-title frames to anchor onto a different app class.
            return class_match;
        }
        class_match || is_generic_app_name(app_name)
    }

    fn assign_frame_anchors(
        monitors: &[MonitorInfo],
        window_rects: &HashMap<String, Vec<WindowCandidate>>,
        window_titles: &HashMap<String, Vec<String>>,
        raw_frames: Vec<RawAtspiFrame>,
    ) -> Vec<AtspiFrame> {
        struct Edge {
            frame_idx: usize,
            mon_name: String,
            win_idx: usize,
            title_rank: u8,
            class_match: bool,
            exact_global_pos: bool,
            size_err_q: i64,
            pos_err_q: i64,
            anchor: FrameAnchor,
        }

        let mut edges = Vec::new();
        for (frame_idx, rf) in raw_frames.iter().enumerate() {
            for mon in monitors {
                let Some(cands) = window_rects.get(&mon.name) else {
                    continue;
                };
                let raw_titles = window_titles.get(&mon.name);
                for (win_idx, win) in cands.iter().enumerate() {
                    if win.source != SnapSource::Window {
                        continue;
                    }
                    let dw = (win.w - rf.fw as f32).abs();
                    let dh = (win.h - rf.fh as f32).abs();
                    // Allow up to 24px tolerance so CSD shadow margins (e.g. Gecko +10px) anchor.
                    if dw > 24.0 || dh > 24.0 {
                        continue;
                    }
                    let raw_title = raw_titles
                        .and_then(|v| v.get(win_idx))
                        .map(String::as_str)
                        .unwrap_or("");
                    let title_rank = title_match_rank(&rf.win_name, raw_title);
                    if !is_anchor_eligible(&rf.app_name, &win.title, title_rank) {
                        continue;
                    }
                    let class_match = app_matches_window_class(&rf.app_name, &win.title);
                    let (size_err, pos_err, exact_global_pos, anchor) = build_anchor_for_window(
                        mon,
                        win,
                        rf.fx,
                        rf.fy,
                        rf.fw,
                        rf.fh,
                        rf.is_chromium,
                    );
                    edges.push(Edge {
                        frame_idx,
                        mon_name: mon.name.clone(),
                        win_idx,
                        title_rank,
                        class_match,
                        exact_global_pos,
                        size_err_q: (size_err * 100.0).round() as i64,
                        pos_err_q: (pos_err * 100.0).round() as i64,
                        anchor,
                    });
                }
            }
        }

        // Highest quality matches claim 1-to-1 slots first so background/other-monitor frames
        // cannot hijack active windows or collide when same-app windows share dimensions.
        edges.sort_by(|a, b| {
            b.title_rank
                .cmp(&a.title_rank)
                .then_with(|| b.class_match.cmp(&a.class_match))
                .then_with(|| b.exact_global_pos.cmp(&a.exact_global_pos))
                .then_with(|| a.size_err_q.cmp(&b.size_err_q))
                .then_with(|| a.pos_err_q.cmp(&b.pos_err_q))
                .then_with(|| a.win_idx.cmp(&b.win_idx))
                .then_with(|| a.frame_idx.cmp(&b.frame_idx))
        });

        let mut used_frames = vec![false; raw_frames.len()];
        let mut used_windows: std::collections::HashSet<(String, usize)> =
            std::collections::HashSet::new();
        let mut frames = Vec::new();
        for edge in edges {
            if used_frames[edge.frame_idx]
                || used_windows.contains(&(edge.mon_name.clone(), edge.win_idx))
            {
                continue;
            }
            used_frames[edge.frame_idx] = true;
            used_windows.insert((edge.mon_name.clone(), edge.win_idx));
            let rf = &raw_frames[edge.frame_idx];
            frames.push(AtspiFrame {
                mon_name: edge.mon_name,
                win_idx: edge.win_idx,
                #[cfg(test)]
                title_rank: edge.title_rank,
                #[cfg(test)]
                class_match: edge.class_match,
                dest: rf.dest.clone(),
                path: rf.path.clone(),
                anchor: edge.anchor,
            });
        }
        frames
    }

    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    fn match_frame_anchor(
        monitors: &[MonitorInfo],
        window_rects: &HashMap<String, Vec<WindowCandidate>>,
        window_titles: &HashMap<String, Vec<String>>,
        fx: i32,
        fy: i32,
        fw: i32,
        fh: i32,
        is_chromium: bool,
        app_name: &str,
        win_name: &str,
    ) -> Option<(String, usize, u8, bool, FrameAnchor)> {
        let mut assigned = assign_frame_anchors(
            monitors,
            window_rects,
            window_titles,
            vec![RawAtspiFrame {
                dest: String::new(),
                path: String::new(),
                app_name: app_name.to_string(),
                win_name: win_name.to_string(),
                fx,
                fy,
                fw,
                fh,
                is_chromium,
            }],
        );
        assigned
            .pop()
            .map(|f| (f.mon_name, f.win_idx, f.title_rank, f.class_match, f.anchor))
    }

    fn resolve_node_scale(
        anchor: FrameAnchor,
        current_scale: f32,
        rx: i32,
        ry: i32,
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
        // Tabbed/sidebar Chromium `document web` renders in physical px even when sidebars shrink `rw`.
        let scaled_chromium_doc = anchor.is_chromium
            && is_document_web
            && ((rw as f32 - scaled_w).abs() <= 32.0
                || (rx as f32 + rw as f32) > anchor.win_w * 1.02
                || (ry as f32 + rh as f32) > anchor.win_h * 1.02)
            && (rw as f32) <= scaled_w + 32.0
            && (rh as f32) >= anchor.win_h * 0.25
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
        } else if anchor.displaced_origin {
            (
                anchor.win_x + (rx as f32 - anchor.atspi_x) / s,
                anchor.win_y + (ry as f32 - anchor.atspi_y) / s,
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
        let min_x = anchor.win_x.clamp(0.0, anchor.mon_w);
        let min_y = anchor.win_y.clamp(0.0, anchor.mon_h);
        let max_x = (anchor.win_x + anchor.win_w).clamp(min_x, anchor.mon_w);
        let max_y = (anchor.win_y + anchor.win_h).clamp(min_y, anchor.mon_h);
        let x0 = x.clamp(min_x, max_x);
        let y0 = y.clamp(min_y, max_y);
        let x1 = (x + w).clamp(min_x, max_x);
        let y1 = (y + h).clamp(min_y, max_y);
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
        fn hit_chain_isolates_chromium_chrome_and_scales_deep_doc_descendants() {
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
                    title: "helium".into(),
                    source: SnapSource::Window,
                }],
            );

            let empty_titles = HashMap::new();
            // Live tabbed Helium chain: logical chrome panel -> physical `document web` -> leaf section.
            let (_, _, _, _, cr) = match_frame_anchor(
                &monitors,
                &wins,
                &empty_titles,
                0,
                0,
                2024,
                1221,
                true,
                "Helium",
                "Cygnus-K - Helium",
            )
            .unwrap();
            let helium_chain = vec![
                (false, 0, 102, 2024, 1119),
                (true, 0, 127, 2530, 1399),
                (false, 93, 220, 2419, 41),
            ];
            let mapped = map_chain_to_monitor(cr, &helium_chain);
            assert_eq!(mapped.len(), 3);
            assert!((mapped[0].y - 149.0).abs() < 0.5);
            assert!((mapped[1].y - 148.6).abs() < 0.5);
            assert!((mapped[2].x - 86.4).abs() < 0.5);
            assert!((mapped[2].y - 223.0).abs() < 0.5);
            assert!((mapped[2].w - 1935.2).abs() < 0.5);
            assert!((mapped[2].h - 32.8).abs() < 0.5);

            // Live Chromium toolbar hit-test query converts logical bookmark center (70, 131) to (73, 105).
            assert_eq!(hit_query_points(cr, 70.0, 131.0), (73, 105, None));

            // Antigravity deep sidebar button stays scaled by ancestor `document web`.
            let ag_chain = vec![
                (false, 0, 0, 2024, 1221),
                (true, 0, 0, 2530, 1527),
                (false, 0, 0, 384, 1527),
                (false, 12, 123, 360, 48),
            ];
            let ag_mapped = map_chain_to_monitor(cr, &ag_chain);
            assert_eq!(ag_mapped.len(), 2);
            assert!((ag_mapped[1].x - 21.6).abs() < 0.5);
            assert!((ag_mapped[1].y - 145.4).abs() < 0.5);
            assert!((ag_mapped[1].w - 288.0).abs() < 0.5);
            assert!((ag_mapped[1].h - 38.4).abs() < 0.5);

            // Sidebar-narrowed `document web` and oversized scrollable lists stay scaled and clamped to window bounds.
            let sidebar_chain = vec![(true, 0, 127, 2100, 1399), (false, 786, -2366, 748, 12969)];
            let sm = map_chain_to_monitor(cr, &sidebar_chain);
            assert_eq!(sm.len(), 2);
            assert!(sm[1].y >= 47.0 && sm[1].y + sm[1].h <= 47.0 + 1221.0 + 0.1);

            // Zen/Gecko CSD frame (+10px border) keeps tall scrollable doc at 1.0x.
            let mut zen_wins = HashMap::new();
            zen_wins.insert(
                "eDP-1".to_string(),
                vec![WindowCandidate {
                    x: 12.0,
                    y: 47.0,
                    w: 2024.0,
                    h: 1221.0,
                    title: "zen".into(),
                    source: SnapSource::Window,
                }],
            );
            let (_, _, _, _, gecko) = match_frame_anchor(
                &monitors,
                &zen_wins,
                &empty_titles,
                0,
                0,
                2034,
                1231,
                false,
                "Zen",
                "Zen Browser",
            )
            .unwrap();
            let gecko_chain = vec![(true, 186, 8, 1840, 3000), (false, 1584, 16, 240, 31)];
            let gm = map_chain_to_monitor(gecko, &gecko_chain);
            assert!((gm[1].x - 1591.0).abs() < 0.5);
            assert!((gm[1].y - 58.0).abs() < 0.5);
            assert_eq!(
                hit_query_points(gecko, 107.0, 142.0),
                (125, 125, Some((100, 100)))
            );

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
            let (_, _, _, _, sec) = match_frame_anchor(
                &multi,
                &mwins,
                &empty_titles,
                -1948,
                100,
                1200,
                800,
                false,
                "app",
                "app",
            )
            .unwrap();
            let sec_btn = map_element_to_monitor(sec, 1.0, -1848, 200, 120, 40).unwrap();
            assert!((sec_btn.x - 200.0).abs() < 0.5);
            assert!((sec_btn.y - 200.0).abs() < 0.5);

            // Reject a conflicting same-app monocle tab title even when geometry matches identically.
            let mut htitles = HashMap::new();
            htitles.insert("eDP-1".to_string(), vec!["Cygnus-K - Helium".to_string()]);
            assert!(
                match_frame_anchor(
                    &monitors,
                    &wins,
                    &htitles,
                    0,
                    0,
                    2024,
                    1221,
                    true,
                    "Helium",
                    "Cygnus-K-Bug - 禅道 - Helium",
                )
                .is_none()
            );
            assert_eq!(
                match_frame_anchor(
                    &monitors,
                    &wins,
                    &htitles,
                    0,
                    0,
                    2024,
                    1221,
                    true,
                    "Helium",
                    "Cygnus-K - Helium",
                )
                .unwrap()
                .2,
                3
            );
        }

        #[test]
        fn anchor_isolation_blocks_cross_app_bleed_and_compensates_displaced_origins() {
            let monitors = vec![
                MonitorInfo {
                    name: "eDP-1".into(),
                    scale: 1.0,
                    x: 0,
                    y: 0,
                    width: 2048,
                    height: 1280,
                },
                MonitorInfo {
                    name: "DP-2".into(),
                    scale: 1.0,
                    x: -2560,
                    y: 0,
                    width: 2560,
                    height: 1440,
                },
            ];
            let mut wins = HashMap::new();
            let mut titles = HashMap::new();
            wins.insert(
                "eDP-1".to_string(),
                vec![
                    WindowCandidate {
                        x: 12.0,
                        y: 47.0,
                        w: 992.0,
                        h: 1221.0,
                        title: "slate-studio".into(),
                        source: SnapSource::Window,
                    },
                    WindowCandidate {
                        x: 1024.0,
                        y: 47.0,
                        w: 992.0,
                        h: 1221.0,
                        title: "wechat".into(),
                        source: SnapSource::Window,
                    },
                ],
            );
            titles.insert(
                "eDP-1".to_string(),
                vec![String::new(), "Weixin".to_string()],
            );
            wins.insert(
                "DP-2".to_string(),
                vec![WindowCandidate {
                    x: 22.0,
                    y: 47.0,
                    w: 992.0,
                    h: 1221.0,
                    title: "helium".into(),
                    source: SnapSource::Window,
                }],
            );
            titles.insert("DP-2".to_string(), vec!["Docs - Helium".to_string()]);

            let raw_frames = vec![
                // Unrelated background app with empty title must NOT anchor onto `slate-studio`.
                RawAtspiFrame {
                    dest: ":1.1".into(),
                    path: "/a".into(),
                    app_name: "com.alibabainc.dingtalk".into(),
                    win_name: String::new(),
                    fx: 0,
                    fy: 0,
                    fw: 992,
                    fh: 1221,
                    is_chromium: true,
                },
                // WeChat Qt reports displaced origin (584, 192) instead of compositor (1024, 47).
                RawAtspiFrame {
                    dest: ":1.2".into(),
                    path: "/b".into(),
                    app_name: "wechat".into(),
                    win_name: "Weixin".into(),
                    fx: 584,
                    fy: 192,
                    fw: 992,
                    fh: 1221,
                    is_chromium: false,
                },
                // Truncated Helium title anchors onto DP-2 `helium` cleanly.
                RawAtspiFrame {
                    dest: ":1.3".into(),
                    path: "/c".into(),
                    app_name: "Helium".into(),
                    win_name: "Docs - Heli...".into(),
                    fx: 0,
                    fy: 0,
                    fw: 992,
                    fh: 1221,
                    is_chromium: true,
                },
            ];
            let assigned = assign_frame_anchors(&monitors, &wins, &titles, raw_frames);
            assert_eq!(assigned.len(), 2);
            assert!(
                assigned
                    .iter()
                    .all(|f| !(f.mon_name == "eDP-1" && f.win_idx == 0))
            );
            let wc = assigned
                .iter()
                .find(|f| f.mon_name == "eDP-1" && f.win_idx == 1)
                .unwrap();
            assert_eq!(hit_query_points(wc.anchor, 1124.0, 147.0), (684, 292, None));
            let elem = map_element_to_monitor(wc.anchor, 1.0, 645, 289, 240, 80).unwrap();
            assert!((elem.x - 1085.0).abs() < 0.5);
            assert!((elem.y - 144.0).abs() < 0.5);
            assert!(assigned.iter().any(|f| f.mon_name == "DP-2"));
        }
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use super::*;
    use std::ffi::{c_char, c_void};
    use std::ptr;

    const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
    const K_AX_ERROR_SUCCESS: i32 = 0;
    const K_AX_VALUE_TYPE_CG_POINT: u32 = 1;
    const K_AX_VALUE_TYPE_CG_SIZE: u32 = 2;
    const MAX_APPS: usize = 6;
    const MAX_PARENT_STEPS: usize = 40;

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
        fn CFGetTypeID(cf: *const c_void) -> usize;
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
        fn AXUIElementCopyElementAtPosition(
            application: *const c_void,
            x: f32,
            y: f32,
            element: *mut *const c_void,
        ) -> i32;
        fn AXUIElementCopyAttributeValue(
            element: *const c_void,
            attribute: *const c_void,
            value: *mut *const c_void,
        ) -> i32;
        fn AXUIElementGetTypeID() -> usize;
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

    pub(super) struct AxHitSession {
        monitors: Vec<MonitorInfo>,
        pids: Vec<i32>,
        trusted: bool,
    }

    impl AxHitSession {
        pub(super) fn new(
            monitors: &[MonitorInfo],
            _window_rects: &HashMap<String, Vec<WindowCandidate>>,
        ) -> Self {
            let trusted = unsafe { AXIsProcessTrusted() } != 0;
            let pids = if trusted {
                crate::platform::macos::display::top_level_window_pids(MAX_APPS)
            } else {
                Vec::new()
            };
            Self {
                monitors: monitors.to_vec(),
                pids,
                trusted,
            }
        }

        pub(super) fn hit_test(
            &self,
            monitor_name: &str,
            local_x: f32,
            local_y: f32,
        ) -> Vec<WindowCandidate> {
            if !self.trusted || self.pids.is_empty() {
                return Vec::new();
            }
            let Some(mon) = self.monitors.iter().find(|m| m.name == monitor_name) else {
                return Vec::new();
            };
            let gx = mon.x as f32 + local_x;
            let gy = mon.y as f32 + local_y;
            let attr_parent = cf_string(c"AXParent");
            let attr_pos = cf_string(c"AXPosition");
            let attr_size = cf_string(c"AXSize");
            let elem_tid = unsafe { AXUIElementGetTypeID() };

            for &pid in &self.pids {
                let app = CfRef(unsafe { AXUIElementCreateApplication(pid) });
                if app.0.is_null() {
                    continue;
                }
                unsafe { AXUIElementSetMessagingTimeout(app.0, 0.06) };
                let mut hit_ptr: *const c_void = ptr::null();
                let err =
                    unsafe { AXUIElementCopyElementAtPosition(app.0, gx, gy, &raw mut hit_ptr) };
                if err != K_AX_ERROR_SUCCESS || hit_ptr.is_null() {
                    continue;
                }
                let mut cur = CfRef(hit_ptr);
                let mut rects = Vec::new();
                for _ in 0..MAX_PARENT_STEPS {
                    if let Some(bounds) = read_bounds(cur.0, &attr_pos, &attr_size) {
                        rects.push(bounds);
                    }
                    let Some(parent) = copy_attr(cur.0, &attr_parent) else {
                        break;
                    };
                    if unsafe { CFGetTypeID(parent.0) } != elem_tid {
                        break;
                    }
                    cur = parent;
                }
                if rects.is_empty() {
                    continue;
                }
                // Treat the outermost ancestor rect as the window bounds for full-window filtering.
                let (_, _, win_w, win_h) = *rects.last().unwrap();
                let out: Vec<WindowCandidate> = rects
                    .into_iter()
                    .filter_map(|(x, y, w, h)| {
                        let (name, cand) =
                            map_logical_rect_to_monitor(&self.monitors, x, y, w, h, win_w, win_h)?;
                        (name == monitor_name).then_some(cand)
                    })
                    .collect();
                if !out.is_empty() {
                    return out;
                }
            }
            Vec::new()
        }
    }
}

#[cfg(target_os = "windows")]
mod windows {
    use super::*;
    use crate::platform::windows::display::{
        WindowHwndInfo, find_chromium_render_hwnds, find_deepest_child_hwnd_at,
        top_level_window_hwnds,
    };
    use ::windows::Win32::Foundation::{HWND, POINT};
    use ::windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
        CoUninitialize,
    };
    use ::windows::Win32::UI::Accessibility::{
        CUIAutomation, IUIAutomation, IUIAutomationCacheRequest, IUIAutomationCondition,
        IUIAutomationElement, TreeScope_Children, TreeScope_Element,
        UIA_BoundingRectanglePropertyId, UIA_ClassNamePropertyId, UIA_IsOffscreenPropertyId,
    };
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    const MAX_DRILL_DEPTH: usize = 28;
    const MAX_UIA_CALLS: usize = 48;
    const MAX_SIBLING_BACKTRACK: usize = 3;
    const MAX_ZERO_RECT_PROBES: usize = 4;
    const HIT_BUDGET: Duration = Duration::from_millis(120);
    const MAX_PREWARM_WINDOWS: usize = 4;

    type PhysRect = (i32, i32, i32, i32);

    struct UiaChildHit {
        area: i64,
        idx: i32,
        rect: PhysRect,
        elem: IUIAutomationElement,
    }

    struct ComGuard(bool);

    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.0 {
                unsafe { CoUninitialize() };
            }
        }
    }

    struct HitRequest {
        target_hwnd: isize,
        is_chromium: bool,
        pt: POINT,
        reply: mpsc::SyncSender<Vec<(i32, i32, i32, i32)>>,
    }

    pub(super) struct UiaHitSession {
        monitors: Vec<MonitorInfo>,
        phys_monitors: Vec<(String, i32, i32, i32, i32, f64)>,
        windows: Vec<WindowHwndInfo>,
        tx: mpsc::Sender<HitRequest>,
    }

    impl UiaHitSession {
        pub(super) fn new(monitors: &[MonitorInfo]) -> Self {
            let phys_monitors = monitors
                .iter()
                .filter_map(|m| {
                    let (px, py, pw, ph) =
                        crate::platform::windows::display::physical_monitor_rect(&m.name)?;
                    Some((m.name.clone(), px, py, pw, ph, m.scale.max(0.5)))
                })
                .collect();
            let windows = top_level_window_hwnds(monitors);
            let prewarm_hwnds: Vec<isize> = windows
                .iter()
                .filter(|w| w.class_name.starts_with("Chrome_WidgetWin"))
                .take(MAX_PREWARM_WINDOWS)
                .map(|w| w.hwnd)
                .collect();

            let (tx, rx) = mpsc::channel::<HitRequest>();
            let _ = std::thread::Builder::new()
                .name("slate-uia".into())
                .spawn(move || uia_worker_loop(rx, prewarm_hwnds));

            Self {
                monitors: monitors.to_vec(),
                phys_monitors,
                windows,
                tx,
            }
        }

        pub(super) fn hit_test(
            &self,
            monitor_name: &str,
            local_x: f32,
            local_y: f32,
        ) -> Vec<WindowCandidate> {
            let Some((_, mon_px, mon_py, _, _, scale)) = self
                .phys_monitors
                .iter()
                .find(|(name, _, _, _, _, _)| name == monitor_name)
            else {
                return Vec::new();
            };
            let pt = POINT {
                x: mon_px + (local_x as f64 * scale).round() as i32,
                y: mon_py + (local_y as f64 * scale).round() as i32,
            };

            // Pick the frontmost z-ordered non-slate window containing `pt` so the fullscreen
            // capture overlay never occludes UIA hit-testing.
            let Some(win) = self.windows.iter().find(|w| {
                let (l, t, r, b) = w.phys_rect;
                pt.x >= l && pt.x < r && pt.y >= t && pt.y < b
            }) else {
                return Vec::new();
            };

            let (reply_tx, reply_rx) = mpsc::sync_channel(1);
            if self
                .tx
                .send(HitRequest {
                    target_hwnd: win.hwnd,
                    is_chromium: win.class_name.starts_with("Chrome_WidgetWin"),
                    pt,
                    reply: reply_tx,
                })
                .is_err()
            {
                return Vec::new();
            }
            let Ok(raw) = reply_rx.recv_timeout(Duration::from_millis(250)) else {
                return Vec::new();
            };
            if raw.is_empty() {
                return Vec::new();
            }

            let (wl, wt, wr, wb) = win.phys_rect;
            let win_pw = (wr - wl).max(1);
            let win_ph = (wb - wt).max(1);
            raw.into_iter()
                .filter_map(|(l, t, r, b)| {
                    let (name, cand) = map_physical_rect_to_monitor(
                        &self.monitors,
                        &self.phys_monitors,
                        l,
                        t,
                        r,
                        b,
                        win_pw,
                        win_ph,
                    )?;
                    (name == monitor_name).then_some(cand)
                })
                .collect()
        }
    }

    fn uia_worker_loop(rx: mpsc::Receiver<HitRequest>, prewarm_hwnds: Vec<isize>) {
        let com_ok = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
        let _com = ComGuard(com_ok);

        let Ok(automation): ::windows::core::Result<IUIAutomation> =
            (unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) })
        else {
            return;
        };
        let Ok(control_cond) = (unsafe { automation.ControlViewCondition() }) else {
            return;
        };
        let Ok(cache_req) = (unsafe { automation.CreateCacheRequest() }) else {
            return;
        };
        unsafe {
            let _ = cache_req.AddProperty(UIA_BoundingRectanglePropertyId);
            let _ = cache_req.AddProperty(UIA_IsOffscreenPropertyId);
            let _ = cache_req.AddProperty(UIA_ClassNamePropertyId);
            let _ = cache_req.SetTreeScope(TreeScope_Element);
        }

        // Proactively nudge Chromium/Electron/Helium top-level and render host HWNDs so both
        // native-UIA and legacy render trees hydrate before the user hovers over web content.
        for hwnd in prewarm_hwnds {
            if let Ok(top) = unsafe { automation.ElementFromHandle(HWND(hwnd as *mut _)) } {
                let _ = unsafe {
                    top.FindFirstBuildCache(TreeScope_Children, &control_cond, &cache_req)
                };
            }
            for render_hwnd in find_chromium_render_hwnds(hwnd) {
                if let Ok(elem) =
                    unsafe { automation.ElementFromHandle(HWND(render_hwnd as *mut _)) }
                {
                    let _ = unsafe {
                        elem.FindFirstBuildCache(TreeScope_Children, &control_cond, &cache_req)
                    };
                }
            }
        }

        while let Ok(req) = rx.recv() {
            let deadline = Instant::now() + HIT_BUDGET;
            let mut calls = 0usize;
            let mut rects = Vec::new();
            // Modern Chromium/Helium hosts its native UIA tree under the top-level
            // `Chrome_WidgetWin_1` (`BrowserRootView -> ... -> Document`), whereas
            // `Chrome_RenderWidgetHostHWND` is an empty legacy stub. For non-Chromium Win32
            // apps, starting at a visible child HWND speeds up deep native control panels.
            if !req.is_chromium
                && let Some(child_hwnd) =
                    find_deepest_child_hwnd_at(req.target_hwnd, req.pt.x, req.pt.y)
                && let Ok(root) =
                    unsafe { automation.ElementFromHandle(HWND(child_hwnd as *mut _)) }
            {
                rects = drill_uia_tree(
                    &root,
                    &control_cond,
                    &cache_req,
                    req.pt,
                    deadline,
                    &mut calls,
                );
            }
            if rects.is_empty()
                && let Ok(root) =
                    unsafe { automation.ElementFromHandle(HWND(req.target_hwnd as *mut _)) }
            {
                rects = drill_uia_tree(
                    &root,
                    &control_cond,
                    &cache_req,
                    req.pt,
                    deadline,
                    &mut calls,
                );
            }
            let _ = req.reply.send(rects);
        }
    }

    fn push_unique_rect(out: &mut Vec<(i32, i32, i32, i32)>, rect: (i32, i32, i32, i32)) {
        if out.last().copied() != Some(rect) {
            out.push(rect);
        }
    }

    fn rect_contains_point(r: (i32, i32, i32, i32), pt: POINT) -> bool {
        let (l, t, ri, b) = r;
        ri - l >= 8 && b - t >= 8 && pt.x >= l && pt.x < ri && pt.y >= t && pt.y < b
    }

    fn rect_area(r: (i32, i32, i32, i32)) -> i64 {
        (r.2 - r.0).max(0) as i64 * (r.3 - r.1).max(0) as i64
    }

    fn is_ignored_uia_class(elem: &IUIAutomationElement) -> bool {
        unsafe { elem.CachedClassName() }.is_ok_and(|cls| {
            let s = cls.to_string();
            s == "Intermediate D3D Window" || s == "MultiContentsBackgroundView"
        })
    }

    fn drill_uia_tree(
        root: &IUIAutomationElement,
        control_cond: &IUIAutomationCondition,
        cache_req: &IUIAutomationCacheRequest,
        pt: POINT,
        deadline: Instant,
        calls: &mut usize,
    ) -> Vec<(i32, i32, i32, i32)> {
        let mut path = Vec::new();
        if let Ok(r) = unsafe { root.CurrentBoundingRectangle() } {
            let tuple = (r.left, r.top, r.right, r.bottom);
            if rect_contains_point(tuple, pt) {
                push_unique_rect(&mut path, tuple);
            }
        }
        let child_chain = drill_node(root, control_cond, cache_req, pt, deadline, 0, calls);
        for rect in child_chain {
            push_unique_rect(&mut path, rect);
        }
        path
    }

    /// Bounded top-down UIA drill with sibling backtracking so full-size backdrop panes
    /// (e.g. `BrowserRootView` siblings or Chromium background views) never shadow real subtrees.
    fn drill_node(
        node: &IUIAutomationElement,
        control_cond: &IUIAutomationCondition,
        cache_req: &IUIAutomationCacheRequest,
        pt: POINT,
        deadline: Instant,
        depth: usize,
        calls: &mut usize,
    ) -> Vec<(i32, i32, i32, i32)> {
        if depth >= MAX_DRILL_DEPTH || *calls >= MAX_UIA_CALLS || Instant::now() >= deadline {
            return Vec::new();
        }
        *calls += 1;
        let Ok(children) =
            (unsafe { node.FindAllBuildCache(TreeScope_Children, control_cond, cache_req) })
        else {
            return Vec::new();
        };
        let len = unsafe { children.Length() }.unwrap_or(0);
        if len <= 0 {
            return Vec::new();
        }

        let mut hits: Vec<UiaChildHit> = Vec::new();
        let mut zero_rect_fallbacks: Vec<IUIAutomationElement> = Vec::new();
        for idx in 0..len {
            let Ok(child) = (unsafe { children.GetElement(idx) }) else {
                continue;
            };
            if unsafe { child.CachedIsOffscreen() }.is_ok_and(|b| b.as_bool()) {
                continue;
            }
            if is_ignored_uia_class(&child) {
                continue;
            }
            let Ok(r) = (unsafe { child.CachedBoundingRectangle() }) else {
                continue;
            };
            let tuple = (r.left, r.top, r.right, r.bottom);
            if rect_contains_point(tuple, pt) {
                hits.push(UiaChildHit {
                    area: rect_area(tuple),
                    idx,
                    rect: tuple,
                    elem: child,
                });
            } else if r.right - r.left <= 0
                && r.bottom - r.top <= 0
                && zero_rect_fallbacks.len() < MAX_ZERO_RECT_PROBES
            {
                zero_rect_fallbacks.push(child);
            }
        }

        // Prefer tightest bounding area; break ties by later UIA order (painted on top).
        hits.sort_by(|a, b| a.area.cmp(&b.area).then_with(|| b.idx.cmp(&a.idx)));

        if !hits.is_empty() {
            let mut best_chain: Vec<PhysRect> = Vec::new();
            for hit in hits.into_iter().take(MAX_SIBLING_BACKTRACK) {
                if *calls >= MAX_UIA_CALLS || Instant::now() >= deadline {
                    if best_chain.is_empty() {
                        best_chain.push(hit.rect);
                    }
                    break;
                }
                let mut chain = vec![hit.rect];
                let deeper = drill_node(
                    &hit.elem,
                    control_cond,
                    cache_req,
                    pt,
                    deadline,
                    depth + 1,
                    calls,
                );
                for d in deeper {
                    push_unique_rect(&mut chain, d);
                }
                let better = if best_chain.is_empty() {
                    true
                } else {
                    let cur_leaf = rect_area(*chain.last().unwrap());
                    let best_leaf = rect_area(*best_chain.last().unwrap());
                    cur_leaf < best_leaf
                        || (cur_leaf == best_leaf && chain.len() > best_chain.len())
                };
                if better {
                    best_chain = chain;
                    // Once we've drilled into a nested subtree (len > 1), no need to probe wider backdrops.
                    if best_chain.len() > 1 {
                        break;
                    }
                }
            }
            return best_chain;
        }

        // Unwrap transparent zero-rect container wrappers (seen in Chromium/WPF trees).
        for wrapper in zero_rect_fallbacks {
            if *calls >= MAX_UIA_CALLS || Instant::now() >= deadline {
                break;
            }
            let chain = drill_node(
                &wrapper,
                control_cond,
                cache_req,
                pt,
                deadline,
                depth + 1,
                calls,
            );
            if !chain.is_empty() {
                return chain;
            }
        }
        Vec::new()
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
        // Check full-window/desktop skip in physical pixels so mixed-DPI spanning windows stay exact.
        if (pw as f64 >= win_pw as f64 * 0.98 && ph as f64 >= win_ph as f64 * 0.98)
            || (pw >= mon_pw - 2 && ph >= mon_ph - 2)
        {
            return None;
        }
        let s = *scale;
        let gx = mon.x as f32 + ((left - px) as f64 / s) as f32;
        let gy = mon.y as f32 + ((top - py) as f64 / s) as f32;
        let gw = (pw as f64 / s) as f32;
        let gh = (ph as f64 / s) as f32;
        map_logical_rect_to_monitor(monitors, gx, gy, gw, gh, f32::MAX, f32::MAX)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn physical_rect_mapping_preserves_fractional_scale_and_filters_full_window() {
            let monitors = vec![MonitorInfo {
                name: "DISPLAY1".into(),
                scale: 1.5,
                x: 0,
                y: 0,
                width: 2560,
                height: 1440,
            }];
            let phys = vec![("DISPLAY1".to_string(), 0, 0, 3840, 2160, 1.5)];
            // Inner web video player rect inside a 1902x2001 Helium window @ 1.5x.
            let (name, cand) =
                map_physical_rect_to_monitor(&monitors, &phys, 87, 400, 1333, 1164, 1902, 2001)
                    .unwrap();
            assert_eq!(name, "DISPLAY1");
            assert!((cand.x - 58.0).abs() < 0.5);
            assert!((cand.y - 266.67).abs() < 0.5);
            assert!((cand.w - 830.67).abs() < 0.5);
            assert!((cand.h - 509.33).abs() < 0.5);

            // Full window rect is filtered out so only inner sub-regions snap as elements.
            assert!(
                map_physical_rect_to_monitor(&monitors, &phys, 14, 73, 1916, 2074, 1902, 2001)
                    .is_none()
            );
        }

        #[test]
        #[ignore = "Requires an interactive Windows desktop with visible application windows"]
        fn live_uia_hit_test_smoke() {
            let monitors = crate::platform::windows::display::query_all_monitors().unwrap();
            let session = UiaHitSession::new(&monitors);
            println!("Enumerated {} top-level windows:", session.windows.len());
            for w in &session.windows {
                println!(
                    "  hwnd={} cls={} rect={:?}",
                    w.hwnd, w.class_name, w.phys_rect
                );
            }
            if let Some(win) = session
                .windows
                .iter()
                .find(|w| w.class_name.starts_with("Chrome_WidgetWin"))
            {
                let (l, t, r, b) = win.phys_rect;
                let cx = (l + r) / 2;
                let cy = (t + b) / 2;
                let (mon_name, mpx, mpy, _, _, scale) = session
                    .phys_monitors
                    .iter()
                    .find(|(_, px, py, pw, ph, _)| {
                        cx >= *px && cx < px + pw && cy >= *py && cy < py + ph
                    })
                    .unwrap();
                let local_x = ((cx - mpx) as f64 / scale) as f32;
                let local_y = ((cy - mpy) as f64 / scale) as f32;
                let t0 = Instant::now();
                let hits = session.hit_test(mon_name, local_x, local_y);
                println!(
                    "Hit-test at ({local_x:.1}, {local_y:.1}) on {} returned {} elements in {:?}:",
                    win.class_name,
                    hits.len(),
                    t0.elapsed()
                );
                for h in &hits {
                    println!("  elem: ({:.1}, {:.1}) {:.1}x{:.1}", h.x, h.y, h.w, h.h);
                }
                assert!(
                    !hits.is_empty(),
                    "Expected UIA elements inside Chromium window"
                );
            }
        }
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
        assert_eq!(cand.source, slate_capture::SnapSource::Element);
        assert_eq!((cand.x, cand.y, cand.w, cand.h), (100.0, 80.0, 220.0, 44.0));
        assert!(
            map_logical_rect_to_monitor(&monitors, 1440.0, 0.0, 1200.0, 800.0, 1200.0, 800.0)
                .is_none()
        );
    }
}
