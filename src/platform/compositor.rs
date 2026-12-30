//! Compositor metadata and thin backend adapter for capabilities not covered by
//! standard Wayland protocols (focused output query, foreign window geometry, in-place Pin).

#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use anyhow::{Context, Result};
use serde_json::Value;
use slate_capture::WindowCandidate;
use std::collections::HashMap;
#[cfg(unix)]
use std::io::{Read, Write};
#[cfg(unix)]
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use crate::platform::geometry::Geometry;

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct MonitorInfo {
    pub name: String,
    pub scale: f64,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl MonitorInfo {
    pub fn geometry(&self) -> Result<Geometry> {
        Geometry::new(self.x, self.y, self.width, self.height)
    }
}

/// Thin abstraction isolating compositor-specific IPC from standard Wayland paths.
pub(crate) trait CompositorBackend: Sync {
    fn name(&self) -> &'static str;
    fn query_monitors_fallback(&self) -> Option<Vec<MonitorInfo>>;
    fn focused_monitor(&self, monitors: &[MonitorInfo]) -> Option<MonitorInfo>;
    fn window_candidates(&self, monitors: &[MonitorInfo]) -> HashMap<String, Vec<WindowCandidate>>;
    fn spawn_pin_at_rect(
        &self,
        exe: &Path,
        image_path: &Path,
        monitor: &MonitorInfo,
        local_x: i32,
        local_y: i32,
        debug: bool,
    ) -> bool;
    fn spawn_sticky_note(
        &self,
        _exe: &Path,
        _monitor: Option<&MonitorInfo>,
        _local_pos: Option<(i32, i32)>,
        _debug: bool,
    ) -> bool {
        false
    }
    fn window_position_by_pid(
        &self,
        _pid: u32,
        _monitors: &[MonitorInfo],
    ) -> Option<(String, i32, i32)> {
        None
    }
}

struct HyprlandBackend;
struct GenericWaylandBackend;
#[cfg(target_os = "macos")]
struct MacBackend;
#[cfg(target_os = "windows")]
struct WindowsBackend;

static HYPRLAND_BACKEND: HyprlandBackend = HyprlandBackend;
static GENERIC_WAYLAND_BACKEND: GenericWaylandBackend = GenericWaylandBackend;
#[cfg(target_os = "macos")]
static MAC_BACKEND: MacBackend = MacBackend;
#[cfg(target_os = "windows")]
static WINDOWS_BACKEND: WindowsBackend = WindowsBackend;

#[cfg(target_os = "windows")]
impl CompositorBackend for WindowsBackend {
    fn name(&self) -> &'static str {
        "Windows DWM"
    }

    fn query_monitors_fallback(&self) -> Option<Vec<MonitorInfo>> {
        crate::platform::windows::display::query_all_monitors().ok()
    }

    fn focused_monitor(&self, monitors: &[MonitorInfo]) -> Option<MonitorInfo> {
        crate::platform::windows::display::focused_monitor(monitors)
    }

    fn window_candidates(&self, monitors: &[MonitorInfo]) -> HashMap<String, Vec<WindowCandidate>> {
        crate::platform::windows::display::window_candidates(monitors)
    }

    fn spawn_pin_at_rect(
        &self,
        exe: &Path,
        image_path: &Path,
        monitor: &MonitorInfo,
        local_x: i32,
        local_y: i32,
        debug: bool,
    ) -> bool {
        use std::os::windows::process::CommandExt;
        let mut cmd = Command::new(exe);
        cmd.arg("pin")
            .arg("--monitor")
            .arg(&monitor.name)
            .arg("--x")
            .arg(local_x.to_string())
            .arg("--y")
            .arg(local_y.to_string())
            .arg(image_path)
            .creation_flags(crate::platform::windows::process::CREATE_NO_WINDOW);
        if debug {
            cmd.arg("--debug");
        }
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .is_ok()
    }
}

#[cfg(target_os = "macos")]
impl CompositorBackend for MacBackend {
    fn name(&self) -> &'static str {
        "macOS Aqua"
    }

    fn query_monitors_fallback(&self) -> Option<Vec<MonitorInfo>> {
        crate::platform::macos::display::query_all_monitors().ok()
    }

    fn focused_monitor(&self, monitors: &[MonitorInfo]) -> Option<MonitorInfo> {
        crate::platform::macos::display::focused_monitor(monitors)
    }

    fn window_candidates(&self, monitors: &[MonitorInfo]) -> HashMap<String, Vec<WindowCandidate>> {
        crate::platform::macos::display::window_candidates(monitors)
    }

    fn spawn_pin_at_rect(
        &self,
        exe: &Path,
        image_path: &Path,
        _monitor: &MonitorInfo,
        _local_x: i32,
        _local_y: i32,
        debug: bool,
    ) -> bool {
        let mut cmd = Command::new(exe);
        cmd.arg("pin").arg(image_path);
        if debug {
            cmd.arg("--debug");
        }
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .is_ok()
    }
}

fn active_backend() -> &'static dyn CompositorBackend {
    #[cfg(target_os = "macos")]
    {
        &MAC_BACKEND
    }
    #[cfg(target_os = "windows")]
    {
        &WINDOWS_BACKEND
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    if std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some() {
        &HYPRLAND_BACKEND
    } else {
        &GENERIC_WAYLAND_BACKEND
    }
}

pub(crate) fn active_backend_name() -> &'static str {
    active_backend().name()
}

pub(crate) fn query_all_monitors() -> Result<Vec<MonitorInfo>> {
    // Prefer standard Wayland `wl_output` + `zxdg_output_manager_v1` (zero compositor IPC).
    if let Ok(monitors) = crate::platform::utils::wayland_query_monitors()
        && !monitors.is_empty()
    {
        return Ok(monitors);
    }

    if let Some(monitors) = active_backend().query_monitors_fallback()
        && !monitors.is_empty()
    {
        return Ok(monitors);
    }

    anyhow::bail!(
        "Cannot identify compositor monitors; no enabled output could be resolved for recording"
    );
}

pub(crate) fn focused_monitor_in(monitors: &[MonitorInfo]) -> Option<MonitorInfo> {
    if monitors.len() == 1 {
        return monitors.first().cloned();
    }
    active_backend().focused_monitor(monitors)
}

pub(crate) fn focused_monitor() -> Result<MonitorInfo> {
    let monitors = query_all_monitors()?;
    if let Some(focused) = focused_monitor_in(&monitors) {
        return Ok(focused);
    }
    monitors
        .into_iter()
        .next()
        .context("No enabled Wayland monitor found")
}

pub(crate) fn window_candidates(monitors: &[MonitorInfo]) -> HashMap<String, Vec<WindowCandidate>> {
    active_backend().window_candidates(monitors)
}

/// Queries the currently focused (or most recently focused non-Slate) window's
/// `(app_class, window_title)` on Hyprland for filename templates.
pub(crate) fn active_window_info() -> (String, String) {
    #[cfg(target_os = "macos")]
    {
        crate::platform::macos::display::active_window_info()
    }
    #[cfg(target_os = "windows")]
    {
        crate::platform::windows::display::active_window_info()
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        if std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_none() {
            return (String::new(), String::new());
        }
        let is_slate_app = |app: &str| {
            let low = app.trim().to_ascii_lowercase();
            low.is_empty() || low == "slate" || low == "slate-studio" || low == "slate-capture"
        };
        if let Some(bytes) = hypr_ipc_query(
            "j/activewindow",
            &["activewindow", "-j"],
            Duration::from_millis(500),
        ) && let Ok(val) = serde_json::from_slice::<Value>(&bytes)
        {
            let app = val["class"].as_str().unwrap_or("").to_string();
            let title = val["title"].as_str().unwrap_or("").to_string();
            if !is_slate_app(&app) {
                return (app, title);
            }
        }
        // When triggered from the tray or Studio Hub, fall back to the most recently focused non-Slate window.
        if let Some(bytes) =
            hypr_ipc_query("j/clients", &["clients", "-j"], Duration::from_millis(500))
            && let Ok(clients) = serde_json::from_slice::<Vec<Value>>(&bytes)
            && let Some(best) = clients
                .iter()
                .filter(|c| c["mapped"].as_bool() == Some(true))
                .filter(|c| !is_slate_app(c["class"].as_str().unwrap_or("")))
                .min_by_key(|c| c["focusHistoryID"].as_i64().unwrap_or(i64::MAX))
        {
            let app = best["class"].as_str().unwrap_or("").to_string();
            let title = best["title"].as_str().unwrap_or("").to_string();
            return (app, title);
        }
        (String::new(), String::new())
    }
}

pub(crate) fn spawn_pin_at_rect(
    exe: &Path,
    image_path: &Path,
    monitor: &MonitorInfo,
    local_x: i32,
    local_y: i32,
    debug: bool,
) -> bool {
    active_backend().spawn_pin_at_rect(exe, image_path, monitor, local_x, local_y, debug)
}

pub(crate) fn spawn_sticky_note(
    exe: &Path,
    monitor: Option<&MonitorInfo>,
    local_pos: Option<(i32, i32)>,
    debug: bool,
) -> bool {
    active_backend().spawn_sticky_note(exe, monitor, local_pos, debug)
}

pub(crate) fn window_position_by_pid(pid: u32) -> Option<(String, i32, i32)> {
    let monitors = query_all_monitors().ok()?;
    active_backend().window_position_by_pid(pid, &monitors)
}

/// Returns the logical `(width, height)` of the monitor hosting `pid`'s window with a single monitor query.
pub(crate) fn current_window_monitor_size(pid: u32) -> Option<(f32, f32)> {
    let monitors = query_all_monitors().ok()?;
    let mon = active_backend()
        .window_position_by_pid(pid, &monitors)
        .and_then(|(name, _, _)| monitors.iter().find(|m| m.name == name).cloned())
        .or_else(|| focused_monitor_in(&monitors))?;
    Some((mon.width as f32, mon.height as f32))
}

/// Raises/focuses an existing window owned by `pid` when the active compositor supports it.
pub(crate) fn focus_window_by_pid(pid: u32) -> bool {
    #[cfg(target_os = "linux")]
    {
        if active_backend().name() == "Hyprland" {
            let arg = format!("pid:{pid}");
            let mut cmd = Command::new("hyprctl");
            cmd.args(["dispatch", "focuswindow", &arg])
                .stdin(Stdio::null());
            return crate::platform::utils::output_with_timeout(cmd, Duration::from_secs(1))
                .is_ok_and(|out| out.status.success());
        }
    }
    let _ = pid;
    false
}

pub(crate) fn find_best_monitor_for_geometry<'a>(
    monitors: &'a [MonitorInfo],
    geometry: &Geometry,
) -> Option<&'a MonitorInfo> {
    // 1. If geometry is fully contained inside a monitor, that's the best match.
    if let Some(m) = monitors
        .iter()
        .find(|m| m.geometry().is_ok_and(|b| b.contains(geometry)))
    {
        return Some(m);
    }
    // 2. Otherwise pick the monitor containing the center point of the geometry.
    let center_x = geometry.x + geometry.width / 2;
    let center_y = geometry.y + geometry.height / 2;
    monitors.iter().find(|m| {
        m.x <= center_x && center_x < m.x + m.width && m.y <= center_y && center_y < m.y + m.height
    })
}

pub(crate) fn get_monitor_info_for_geometry(
    geometry: &Geometry,
    debug: bool,
) -> Result<MonitorInfo> {
    let monitors = query_all_monitors()?;
    let monitor = find_best_monitor_for_geometry(&monitors, geometry)
        .or_else(|| {
            if monitors.len() == 1 {
                monitors.first()
            } else {
                None
            }
        })
        .cloned()
        .context("Selected region must fit entirely within one enabled output; cross-output recording is not supported")?;
    if debug {
        eprintln!("Selected output: {monitor:?}");
    }
    Ok(monitor)
}

impl CompositorBackend for GenericWaylandBackend {
    fn name(&self) -> &'static str {
        "Wayland"
    }

    fn query_monitors_fallback(&self) -> Option<Vec<MonitorInfo>> {
        None
    }

    fn focused_monitor(&self, monitors: &[MonitorInfo]) -> Option<MonitorInfo> {
        monitors.first().cloned()
    }

    fn window_candidates(
        &self,
        _monitors: &[MonitorInfo],
    ) -> HashMap<String, Vec<WindowCandidate>> {
        HashMap::new()
    }

    fn spawn_pin_at_rect(
        &self,
        _exe: &Path,
        _image_path: &Path,
        _monitor: &MonitorInfo,
        _local_x: i32,
        _local_y: i32,
        _debug: bool,
    ) -> bool {
        false
    }
}

fn hypr_socket_path() -> Option<PathBuf> {
    let sig = std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE")?;
    let runtime_dir = std::env::var_os("XDG_RUNTIME_DIR")?;
    Some(
        PathBuf::from(runtime_dir)
            .join("hypr")
            .join(sig)
            .join(".socket.sock"),
    )
}

#[cfg(unix)]
fn hypr_ipc_query_socket(sock_path: &Path, request: &str, timeout: Duration) -> Option<Vec<u8>> {
    let mut stream = UnixStream::connect(sock_path).ok()?;
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));
    stream.write_all(request.as_bytes()).ok()?;
    let mut buf = Vec::with_capacity(8192);
    stream.read_to_end(&mut buf).ok()?;
    (!buf.is_empty()).then_some(buf)
}

#[cfg(not(unix))]
fn hypr_ipc_query_socket(_sock_path: &Path, _request: &str, _timeout: Duration) -> Option<Vec<u8>> {
    None
}

fn hypr_ipc_query(request: &str, cli_args: &[&str], timeout: Duration) -> Option<Vec<u8>> {
    if let Some(sock_path) = hypr_socket_path()
        && let Some(bytes) = hypr_ipc_query_socket(&sock_path, request, timeout)
    {
        return Some(bytes);
    }
    let mut command = Command::new("hyprctl");
    command.args(cli_args).stdin(Stdio::null());
    let output = crate::platform::utils::output_with_timeout(command, timeout).ok()?;
    output.status.success().then_some(output.stdout)
}

impl CompositorBackend for HyprlandBackend {
    fn name(&self) -> &'static str {
        "Hyprland"
    }

    fn query_monitors_fallback(&self) -> Option<Vec<MonitorInfo>> {
        let bytes = hypr_ipc_query("j/monitors", &["monitors", "-j"], Duration::from_secs(3))?;
        let values = serde_json::from_slice::<Vec<Value>>(&bytes).ok()?;
        let list: Vec<MonitorInfo> = values.iter().filter_map(monitor_info_from_hypr).collect();
        (!list.is_empty()).then_some(list)
    }

    fn focused_monitor(&self, monitors: &[MonitorInfo]) -> Option<MonitorInfo> {
        let bytes = hypr_ipc_query("j/monitors", &["monitors", "-j"], Duration::from_secs(2))?;
        let values = serde_json::from_slice::<Vec<Value>>(&bytes).ok()?;
        let focused_name = values
            .iter()
            .find(|v| v["focused"].as_bool() == Some(true))
            .and_then(|v| v["name"].as_str())?;
        monitors
            .iter()
            .find(|m| m.name == focused_name)
            .cloned()
            .or_else(|| {
                values
                    .iter()
                    .find(|v| v["focused"].as_bool() == Some(true))
                    .and_then(monitor_info_from_hypr)
            })
    }

    fn window_candidates(&self, monitors: &[MonitorInfo]) -> HashMap<String, Vec<WindowCandidate>> {
        hypr_window_candidates_and_titles(monitors).0
    }

    fn spawn_pin_at_rect(
        &self,
        exe: &Path,
        image_path: &Path,
        monitor: &MonitorInfo,
        local_x: i32,
        local_y: i32,
        debug: bool,
    ) -> bool {
        let lua = build_hypr_pin_exec_lua(exe, image_path, &monitor.name, local_x, local_y, debug);
        let mut cmd = Command::new("hyprctl");
        cmd.args(["eval", &lua]).stdin(Stdio::null());
        crate::platform::utils::output_with_timeout(cmd, Duration::from_secs(2))
            .is_ok_and(|out| out.status.success())
    }

    fn spawn_sticky_note(
        &self,
        exe: &Path,
        monitor: Option<&MonitorInfo>,
        local_pos: Option<(i32, i32)>,
        debug: bool,
    ) -> bool {
        let lua = build_hypr_note_exec_lua(exe, monitor.map(|m| m.name.as_str()), local_pos, debug);
        let mut cmd = Command::new("hyprctl");
        cmd.args(["eval", &lua]).stdin(Stdio::null());
        crate::platform::utils::output_with_timeout(cmd, Duration::from_secs(2))
            .is_ok_and(|out| out.status.success())
    }

    fn window_position_by_pid(
        &self,
        pid: u32,
        monitors: &[MonitorInfo],
    ) -> Option<(String, i32, i32)> {
        let bytes = hypr_ipc_query("j/clients", &["clients", "-j"], Duration::from_millis(400))?;
        let clients: Vec<Value> = serde_json::from_slice(&bytes).ok()?;
        let client = clients.iter().find(|c| {
            c["pid"].as_u64() == Some(pid as u64) && c["mapped"].as_bool() == Some(true)
        })?;
        let gx = client["at"].get(0)?.as_i64()? as i32;
        let gy = client["at"].get(1)?.as_i64()? as i32;
        let w = client["size"]
            .get(0)
            .and_then(|v| v.as_i64())
            .unwrap_or(200)
            .max(1) as i32;
        let h = client["size"]
            .get(1)
            .and_then(|v| v.as_i64())
            .unwrap_or(120)
            .max(1) as i32;
        let mon = Geometry::new(gx, gy, w, h)
            .ok()
            .and_then(|g| find_best_monitor_for_geometry(monitors, &g))
            .or_else(|| monitors.first())?;
        Some((mon.name.clone(), gx - mon.x, gy - mon.y))
    }
}

pub(crate) fn window_candidates_and_titles(
    monitors: &[MonitorInfo],
) -> (
    HashMap<String, Vec<WindowCandidate>>,
    HashMap<String, Vec<String>>,
) {
    if active_backend().name() == "Hyprland" {
        return hypr_window_candidates_and_titles(monitors);
    }
    (window_candidates(monitors), HashMap::new())
}

#[derive(Clone)]
struct HyprMonitorState {
    id: Option<i64>,
    active_ws_id: i64,
    special_ws_name: Option<String>,
}

fn hypr_window_candidates_and_titles(
    monitors: &[MonitorInfo],
) -> (
    HashMap<String, Vec<WindowCandidate>>,
    HashMap<String, Vec<String>>,
) {
    let hypr_monitors: Vec<Value> =
        hypr_ipc_query("j/monitors", &["monitors", "-j"], Duration::from_secs(2))
            .and_then(|bytes| serde_json::from_slice::<Vec<Value>>(&bytes).ok())
            .unwrap_or_default();

    let Some(client_bytes) =
        hypr_ipc_query("j/clients", &["clients", "-j"], Duration::from_secs(2))
    else {
        return (HashMap::new(), HashMap::new());
    };
    let Ok(clients) = serde_json::from_slice::<Vec<Value>>(&client_bytes) else {
        return (HashMap::new(), HashMap::new());
    };

    hypr_window_candidates_from_values(monitors, &hypr_monitors, &clients)
}

fn hypr_window_candidates_from_values(
    monitors: &[MonitorInfo],
    hypr_monitors: &[Value],
    clients: &[Value],
) -> (
    HashMap<String, Vec<WindowCandidate>>,
    HashMap<String, Vec<String>>,
) {
    let mut state_by_name: HashMap<String, HyprMonitorState> = HashMap::new();
    let mut state_by_id: HashMap<i64, HyprMonitorState> = HashMap::new();
    for m in hypr_monitors {
        let Some(name) = m["name"].as_str() else {
            continue;
        };
        let Some(active_ws_id) = m["activeWorkspace"]["id"].as_i64() else {
            continue;
        };
        let id = m["id"].as_i64();
        let special_ws_name = m["specialWorkspace"]["name"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);
        let st = HyprMonitorState {
            id,
            active_ws_id,
            special_ws_name,
        };
        state_by_name.insert(name.to_string(), st.clone());
        if let Some(id) = id {
            state_by_id.insert(id, st);
        }
    }

    let mut per_monitor: HashMap<String, Vec<WindowCandidate>> = HashMap::new();
    let mut titles_by_monitor: HashMap<String, Vec<String>> = HashMap::new();
    for monitor in monitors {
        let mon_state = state_by_name.get(&monitor.name);
        let mut visible_clients: Vec<(&Value, bool, bool, u8, i64, WindowCandidate, String)> =
            Vec::new();
        for c in clients {
            // Skip hidden and monocle-occluded windows (`visible: false` on Hyprland 0.57+).
            if c["mapped"].as_bool() != Some(true)
                || c["hidden"].as_bool() == Some(true)
                || c["visible"].as_bool() == Some(false)
            {
                continue;
            }
            let client_mon_id = c["monitor"].as_i64();
            let pinned = c["pinned"].as_bool() == Some(true);
            let floating = c["floating"].as_bool().unwrap_or(false);
            let ws_name = c["workspace"]["name"].as_str().unwrap_or("");
            let ws_id = c["workspace"]["id"].as_i64();
            let is_special = ws_name.starts_with("special:")
                || c["workspace"]["type"].as_str() == Some("special");

            // Check workspace/special/pinned visibility on the client's monitor so inactive
            // workspaces (`visible: true` on Hyprland) never bleed across monitors or overlays.
            let target_state = client_mon_id
                .and_then(|id| state_by_id.get(&id))
                .or(mon_state);
            let Some(target_state) = target_state else {
                continue;
            };
            if pinned {
                if let (Some(c_mid), Some(m_state)) = (client_mon_id, mon_state)
                    && let Some(m_id) = m_state.id
                    && c_mid != m_id
                {
                    continue;
                }
            } else if is_special {
                if mon_state.and_then(|s| s.special_ws_name.as_deref()) != Some(ws_name) {
                    continue;
                }
                if let (Some(c_mid), Some(m_state)) = (client_mon_id, mon_state)
                    && let Some(m_id) = m_state.id
                    && c_mid != m_id
                {
                    continue;
                }
            } else {
                if ws_id != Some(target_state.active_ws_id) {
                    continue;
                }
                if let (Some(c_mid), Some(m_state)) = (client_mon_id, mon_state)
                    && let Some(m_id) = m_state.id
                    && c_mid != m_id
                    && !floating
                {
                    continue;
                }
            }

            let Some(at) = c["at"].as_array() else {
                continue;
            };
            let Some(sz) = c["size"].as_array() else {
                continue;
            };
            let (Some(gx), Some(gy), Some(w), Some(h)) = (
                at.first().and_then(|v| v.as_i64()),
                at.get(1).and_then(|v| v.as_i64()),
                sz.first().and_then(|v| v.as_i64()),
                sz.get(1).and_then(|v| v.as_i64()),
            ) else {
                continue;
            };
            if w <= 16 || h <= 16 {
                continue;
            }
            let lx = (gx as i32 - monitor.x) as f32;
            let ly = (gy as i32 - monitor.y) as f32;
            let x0 = lx.clamp(0.0, monitor.width as f32);
            let y0 = ly.clamp(0.0, monitor.height as f32);
            let x1 = (lx + w as f32).clamp(0.0, monitor.width as f32);
            let y1 = (ly + h as f32).clamp(0.0, monitor.height as f32);
            if x1 - x0 <= 16.0 || y1 - y0 <= 16.0 {
                continue;
            }
            let raw_title = c["title"].as_str().unwrap_or("").to_string();
            let title = c["class"]
                .as_str()
                .filter(|s| !s.is_empty())
                .or_else(|| c["title"].as_str())
                .unwrap_or("")
                .to_string();
            let fs_mode = c["fullscreen"]
                .as_i64()
                .map(|v| v.clamp(0, 2) as u8)
                .or_else(|| c["fullscreen"].as_bool().map(|b| u8::from(b) * 2))
                .unwrap_or(0);
            let focus_rank = c["focusHistoryID"].as_i64().unwrap_or(i64::MAX);
            visible_clients.push((
                c,
                is_special,
                floating,
                fs_mode,
                focus_rank,
                WindowCandidate {
                    x: x0,
                    y: y0,
                    w: x1 - x0,
                    h: y1 - y0,
                    title,
                    source: slate_capture::SnapSource::Window,
                },
                raw_title,
            ));
        }

        let top_fs2_fh = visible_clients
            .iter()
            .filter(|(_, special, _, fs_mode, _, _, _)| !*special && *fs_mode == 2)
            .map(|(_, _, _, _, fh, _, _)| *fh)
            .min();

        let mut ranked: Vec<(_, WindowCandidate, String)> = visible_clients
            .into_iter()
            .map(|(_, is_special, floating, fs_mode, fh, cand, raw_title)| {
                let key = if is_special {
                    (0u8, false, false, fs_mode == 0, fh, !floating)
                } else {
                    let is_overlay_layer = floating || fs_mode != 0;
                    let behind_fs2 = top_fs2_fh.is_some_and(|fs_fh| fh > fs_fh);
                    let not_top_floating_or_fs2 = !(floating || fs_mode == 2);
                    (
                        1u8,
                        !is_overlay_layer,
                        behind_fs2,
                        not_top_floating_or_fs2,
                        fh,
                        fs_mode == 0,
                    )
                };
                (key, cand, raw_title)
            })
            .collect();
        // Match Hyprland z-order: open special > active floating/fs2 by focus > fs1 > tiled.
        ranked.sort_by_key(|(key, _, _)| *key);
        let mut out = Vec::with_capacity(ranked.len());
        let mut raw_titles = Vec::with_capacity(ranked.len());
        for (_, cand, raw_title) in ranked {
            out.push(cand);
            raw_titles.push(raw_title);
        }
        per_monitor.insert(monitor.name.clone(), out);
        titles_by_monitor.insert(monitor.name.clone(), raw_titles);
    }
    (per_monitor, titles_by_monitor)
}

fn lua_single_quote(s: &str) -> String {
    s.replace('\\', "\\\\").replace('\'', "\\'")
}

fn build_hypr_pin_exec_lua(
    exe: &Path,
    image_path: &Path,
    monitor_name: &str,
    local_x: i32,
    local_y: i32,
    debug: bool,
) -> String {
    let mut parts = vec![crate::platform::utils::shell_quote(&exe.to_string_lossy())];
    if debug {
        parts.push("--debug".to_string());
    }
    parts.push("pin".to_string());
    parts.push("--monitor".to_string());
    parts.push(crate::platform::utils::shell_quote(monitor_name));
    parts.push(crate::platform::utils::shell_quote(
        &image_path.to_string_lossy(),
    ));
    let shell_cmd = parts.join(" ");
    format!(
        "hl.exec_cmd('{}', {{ float = true, pin = true, no_anim = true, no_blur = true, no_shadow = true, monitor = '{}', move = '{} {}' }})",
        lua_single_quote(&shell_cmd),
        lua_single_quote(monitor_name),
        local_x,
        local_y,
    )
}

fn build_hypr_note_exec_lua(
    exe: &Path,
    monitor_name: Option<&str>,
    local_pos: Option<(i32, i32)>,
    debug: bool,
) -> String {
    let mut parts = vec![crate::platform::utils::shell_quote(&exe.to_string_lossy())];
    if debug {
        parts.push("--debug".to_string());
    }
    parts.push("note".to_string());
    parts.push("--serve".to_string());
    let shell_cmd = parts.join(" ");
    let monitor_opt = monitor_name
        .map(|name| format!(", monitor = '{}'", lua_single_quote(name)))
        .unwrap_or_default();
    let move_opt = local_pos
        .map(|(lx, ly)| format!(", move = '{lx} {ly}'"))
        .unwrap_or_default();
    format!(
        "hl.exec_cmd('{}', {{ float = true, pin = true, no_anim = true, no_blur = true, no_shadow = true{monitor_opt}{move_opt} }})",
        lua_single_quote(&shell_cmd),
    )
}

fn monitor_info_from_hypr(value: &Value) -> Option<MonitorInfo> {
    if value["disabled"].as_bool() == Some(true) {
        return None;
    }
    let scale = value["scale"].as_f64()?;
    if !scale.is_finite() || scale <= 0.0 {
        return None;
    }
    let mut width = value["width"].as_f64()?;
    let mut height = value["height"].as_f64()?;
    let transform = value["transform"].as_u64().unwrap_or(0);
    if transform > 7 {
        return None;
    }
    if transform % 2 == 1 {
        std::mem::swap(&mut width, &mut height);
    }
    // hyprctl reports mode pixels, not m_size. Transform first, then scale.
    let width = (width / scale).round();
    let height = (height / scale).round();
    if !(1.0..=i32::MAX as f64).contains(&width) || !(1.0..=i32::MAX as f64).contains(&height) {
        return None;
    }
    let monitor = MonitorInfo {
        name: value["name"].as_str()?.to_owned(),
        scale,
        x: i32::try_from(value["x"].as_i64()?).ok()?,
        y: i32::try_from(value["y"].as_i64()?).ok()?,
        width: width as i32,
        height: height as i32,
    };
    monitor.geometry().ok()?;
    Some(monitor)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn monitors() -> Vec<Value> {
        vec![
            json!({"name":"eDP-1","x":0,"y":0,"width":2560,"height":1600,"scale":2.0}),
            json!({"name":"HDMI-A-1","x":1280,"y":0,"width":1920,"height":1080,"scale":1.0}),
        ]
    }

    #[test]
    fn scaled_primary_does_not_shadow_adjacent_output() {
        let selected = Geometry::new(1400, 100, 300, 200).unwrap();
        let mon_list: Vec<MonitorInfo> = monitors()
            .iter()
            .filter_map(monitor_info_from_hypr)
            .collect();
        let monitor = find_best_monitor_for_geometry(&mon_list, &selected).unwrap();
        assert_eq!(monitor.name, "HDMI-A-1");
        assert_eq!(monitor_info_from_hypr(&monitors()[0]).unwrap().width, 1280);
    }

    #[test]
    fn rotation_and_fractional_scale_are_applied_once() {
        let output = json!({"name":"DP-1","x":-1440,"y":-200,"width":3840,"height":2160,"scale":1.5,"transform":1});
        let monitor = monitor_info_from_hypr(&output).unwrap();
        assert_eq!(
            monitor.geometry().unwrap(),
            Geometry::new(-1440, -200, 1440, 2560).unwrap()
        );
    }

    #[test]
    fn cross_output_and_invalid_scale_are_rejected() {
        let mon_list: Vec<MonitorInfo> = monitors()
            .iter()
            .filter_map(monitor_info_from_hypr)
            .collect();
        let cross = Geometry::new(1200, 0, 200, 100).unwrap();
        assert!(
            !mon_list
                .iter()
                .any(|m| m.geometry().is_ok_and(|b| b.contains(&cross)))
        );
        let mut monitor = monitors().remove(0);
        monitor["scale"] = json!(0);
        assert!(monitor_info_from_hypr(&monitor).is_none());
    }

    #[test]
    fn hypr_pin_exec_lua_escapes_paths_and_sets_premap_rules() {
        let lua = build_hypr_pin_exec_lua(
            Path::new("/home/nana/.local/bin/slate"),
            Path::new("/tmp/a b'c.png"),
            "DP-2",
            120,
            140,
            false,
        );
        assert!(lua.starts_with("hl.exec_cmd("));
        assert!(lua.contains("no_anim = true"));
        assert!(lua.contains("no_blur = true"));
        assert!(lua.contains("no_shadow = true"));
        assert!(lua.contains("monitor = 'DP-2'"));
        assert!(lua.contains("move = '120 140'"));
        assert!(lua.contains("--monitor"));
    }

    #[test]
    fn hypr_note_exec_lua_sets_float_and_pin_rules() {
        let lua = build_hypr_note_exec_lua(
            Path::new("/usr/bin/slate"),
            Some("eDP-1"),
            Some((40, 60)),
            true,
        );
        assert!(lua.starts_with("hl.exec_cmd("));
        assert!(lua.contains("float = true"));
        assert!(lua.contains("pin = true"));
        assert!(lua.contains("monitor = 'eDP-1'"));
        assert!(lua.contains("move = '40 60'"));
        assert!(lua.contains("--debug note --serve"));

        let lua_no_move =
            build_hypr_note_exec_lua(Path::new("/usr/bin/slate"), Some("eDP-1"), None, false);
        assert!(!lua_no_move.contains("move ="));
    }

    #[test]
    fn generic_wayland_backend_degrades_gracefully() {
        let mon_list: Vec<MonitorInfo> = monitors()
            .iter()
            .filter_map(monitor_info_from_hypr)
            .collect();
        assert_eq!(GENERIC_WAYLAND_BACKEND.name(), "Wayland");
        assert_eq!(
            GENERIC_WAYLAND_BACKEND.focused_monitor(&mon_list),
            mon_list.first().cloned()
        );
        assert!(
            GENERIC_WAYLAND_BACKEND
                .window_candidates(&mon_list)
                .is_empty()
        );
        assert!(!GENERIC_WAYLAND_BACKEND.spawn_pin_at_rect(
            Path::new("/usr/bin/slate"),
            Path::new("/tmp/a.png"),
            &mon_list[0],
            0,
            0,
            false
        ));
    }

    #[cfg(unix)]
    #[test]
    fn single_monitor_focus_short_circuits_and_socket_query_roundtrips() {
        use std::os::unix::net::UnixListener;

        let single = vec![MonitorInfo {
            name: "eDP-1".into(),
            scale: 1.25,
            x: 0,
            y: 0,
            width: 2048,
            height: 1280,
        }];
        assert_eq!(focused_monitor_in(&single), Some(single[0].clone()));

        let dir = tempfile::tempdir().unwrap();
        let sock_path = dir.path().join(".socket.sock");
        let listener = UnixListener::bind(&sock_path).unwrap();
        let handle = std::thread::spawn(move || {
            let (mut conn, _) = listener.accept().unwrap();
            let mut req = [0u8; 16];
            let n = conn.read(&mut req).unwrap();
            assert_eq!(&req[..n], b"j/monitors");
            conn.write_all(b"[{\"name\":\"eDP-1\"}]").unwrap();
        });
        let resp = hypr_ipc_query_socket(&sock_path, "j/monitors", Duration::from_secs(1)).unwrap();
        assert_eq!(resp, b"[{\"name\":\"eDP-1\"}]");
        handle.join().unwrap();
    }

    #[test]
    fn hypr_window_candidates_handle_special_pinned_zorder_and_inactive_workspaces() {
        let mons = vec![MonitorInfo {
            name: "eDP-1".into(),
            scale: 1.25,
            x: 0,
            y: 0,
            width: 2048,
            height: 1280,
        }];
        let hypr_mons = vec![json!({
            "id": 0,
            "name": "eDP-1",
            "activeWorkspace": {"id": 2, "name": "2"},
            "specialWorkspace": {"id": -98, "name": "special:S-term"}
        })];
        let clients = vec![
            // Inactive workspace tiled client that Hyprland still reports `visible: true`.
            json!({
                "class": "antigravity-app", "title": "hidden-ws", "monitor": 0,
                "workspace": {"id": 3, "name": "3"}, "at": [12, 47], "size": [2024, 1221],
                "mapped": true, "hidden": false, "visible": true, "floating": false, "pinned": false, "fullscreen": 0, "focusHistoryID": 3
            }),
            // True fullscreen client on active workspace (older focus than floating above it).
            json!({
                "class": "helium", "title": "Full", "monitor": 0,
                "workspace": {"id": 2, "name": "2"}, "at": [0, 0], "size": [2048, 1280],
                "mapped": true, "hidden": false, "visible": true, "floating": false, "pinned": false, "fullscreen": 2, "focusHistoryID": 2
            }),
            // Floating dialog focused over fullscreen (`on_focus_under_fullscreen = 1`).
            json!({
                "class": "zenity", "title": "Pick", "monitor": 0,
                "workspace": {"id": 2, "name": "2"}, "at": [400, 300], "size": [600, 400],
                "mapped": true, "hidden": false, "visible": true, "floating": true, "pinned": false, "fullscreen": 0, "focusHistoryID": 1
            }),
            // Pinned client created on ws 4, still shown on ws 2.
            json!({
                "class": "scrcpy", "title": "Phone", "monitor": 0,
                "workspace": {"id": 4, "name": "4"}, "at": [1400, 200], "size": [400, 800],
                "mapped": true, "hidden": false, "visible": true, "floating": true, "pinned": true, "fullscreen": 0, "focusHistoryID": 4
            }),
            // Open special workspace client (`workspace.id == None` on Hyprland 0.57+).
            json!({
                "class": "kitty-dropterm", "title": "Drop", "monitor": 0,
                "workspace": {"address": "special:S-term", "name": "special:S-term", "type": "special"},
                "at": [200, 180], "size": [1600, 880],
                "mapped": true, "hidden": false, "visible": true, "floating": true, "pinned": false, "fullscreen": 0, "focusHistoryID": 0
            }),
            // Closed special workspace client must be filtered out.
            json!({
                "class": "notes", "title": "ClosedSpecial", "monitor": 0,
                "workspace": {"name": "special:notes", "type": "special"},
                "at": [100, 100], "size": [800, 600],
                "mapped": true, "hidden": false, "visible": true, "floating": true, "pinned": false, "fullscreen": 0, "focusHistoryID": 5
            }),
        ];

        let (cands, _) = hypr_window_candidates_from_values(&mons, &hypr_mons, &clients);
        let list = &cands["eDP-1"];
        let classes: Vec<&str> = list.iter().map(|c| c.title.as_str()).collect();
        assert_eq!(
            classes,
            vec!["kitty-dropterm", "zenity", "helium", "scrcpy"]
        );
    }
}
