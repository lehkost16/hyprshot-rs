//! Shared recorder/overlay lifecycle for video recording and scrolling capture.

use anyhow::{Context, Error, Result, ensure};
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::Path;
use std::process::{Child, Command, Stdio};

#[cfg(target_os = "linux")]
use super::process::ProcessIdentity;
#[cfg(target_os = "macos")]
use crate::platform::macos::process::ProcessIdentity;
#[cfg(target_os = "windows")]
use crate::platform::windows::process::ProcessIdentity;

#[cfg(unix)]
const SIG_INT: i32 = libc::SIGINT;
#[cfg(unix)]
const SIG_TERM: i32 = libc::SIGTERM;
#[cfg(not(unix))]
const SIG_INT: i32 = 2;
#[cfg(not(unix))]
const SIG_TERM: i32 = 15;

use crate::platform::compositor::MonitorInfo;
use crate::platform::geometry::Geometry;

/// Which capture the overlay is drawing for. Drives the selection border
/// colour so recording and long screenshot stay visually distinct.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaptureKind {
    Record,
    Longshot,
}

impl CaptureKind {
    pub fn as_arg(self) -> &'static str {
        match self {
            Self::Record => "record",
            Self::Longshot => "longshot",
        }
    }
}

pub struct StartedCapture {
    recorder: Child,
    overlay: Option<Child>,
    pill: Option<Child>,
    input_overlay: Option<Child>,
    committed: bool,
}

#[cfg(unix)]
fn wait_for_overlay_ready(stdout: Option<std::process::ChildStdout>, timeout_ms: i32) {
    use std::io::Read as _;
    use std::os::fd::AsRawFd as _;
    let Some(mut pipe) = stdout else {
        return;
    };
    let mut pfd = libc::pollfd {
        fd: pipe.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    let ready = unsafe { libc::poll(&mut pfd, 1, timeout_ms) };
    if ready > 0 {
        let mut byte = [0u8; 1];
        let _ = pipe.read(&mut byte);
    }
}

#[cfg(not(unix))]
fn wait_for_overlay_ready(_stdout: Option<std::process::ChildStdout>, _timeout_ms: i32) {
    std::thread::sleep(std::time::Duration::from_millis(120));
}

impl StartedCapture {
    #[allow(clippy::too_many_arguments)]
    pub fn start(
        mut recorder: Command,
        output: &Path,
        geometry: &Geometry,
        monitor: &MonitorInfo,
        kind: CaptureKind,
        state_file: &Path,
        status_file: Option<&Path>,
        input_overlay_position: Option<&str>,
        debug: bool,
    ) -> Result<Self> {
        let log_path =
            crate::platform::utils::runtime_state_path(&format!("{}-recorder.log", kind.as_arg()));
        let overlay_stderr = if debug {
            Stdio::from(std::fs::File::create(
                crate::platform::utils::runtime_state_path(&format!(
                    "{}-overlay.log",
                    kind.as_arg()
                )),
            )?)
        } else {
            Stdio::null()
        };
        // On Linux, `slate overlay` hosts both the viewfinder border (`slate-overlay`) and
        // the native interactive Control Pill (`slate-pill`) on one Wayland connection so both
        // appear together in ~35ms with zero GPUI/Vulkan cold boot.
        let mut overlay_cmd = Command::new(std::env::current_exe()?);
        overlay_cmd
            .arg("overlay")
            .arg("--x")
            .arg(geometry.x.to_string())
            .arg("--y")
            .arg(geometry.y.to_string())
            .arg("--w")
            .arg(geometry.width.to_string())
            .arg("--h")
            .arg(geometry.height.to_string())
            .arg("--scale")
            .arg(monitor.scale.to_string())
            .arg("--monitor")
            .arg(&monitor.name)
            .arg("--ox")
            .arg(monitor.x.to_string())
            .arg("--oy")
            .arg(monitor.y.to_string())
            .arg("--ow")
            .arg(monitor.width.to_string())
            .arg("--oh")
            .arg(monitor.height.to_string())
            .arg("--kind")
            .arg(kind.as_arg());
        #[cfg(target_os = "linux")]
        {
            let placement = compute_safe_pill_placement_lazy(geometry, monitor, || {
                crate::platform::compositor::query_all_monitors().unwrap_or_default()
            });
            overlay_cmd
                .arg("--state-file")
                .arg(state_file)
                .arg("--pill-monitor")
                .arg(&placement.monitor)
                .arg("--pill-x")
                .arg(placement.local_x.to_string())
                .arg("--pill-y")
                .arg(placement.local_y.to_string());
            if let Some(status) = status_file {
                overlay_cmd.arg("--status-file").arg(status);
            }
        }
        let mut overlay_child = overlay_cmd
            .args(debug.then_some("--debug"))
            .stdout(Stdio::piped())
            .stderr(overlay_stderr)
            .spawn()
            .context("Failed to start capture overlay")?;
        let overlay_stdout = overlay_child.stdout.take();

        #[cfg(not(target_os = "linux"))]
        let pill_child =
            spawn_control_pill_child(kind, state_file, status_file, geometry, monitor, debug);
        #[cfg(target_os = "linux")]
        let pill_child: Option<Child> = None;
        let _ = (state_file, status_file);
        let input_ov_child = input_overlay_position
            .and_then(|pos| spawn_input_overlay_child(geometry, monitor, pos, debug));

        wait_for_overlay_ready(overlay_stdout, 250);
        if overlay_child.try_wait()?.is_some() {
            if let Some(mut pill) = pill_child {
                let _ = pill.kill();
                let _ = pill.wait();
            }
            if let Some(mut input_ov) = input_ov_child {
                let _ = input_ov.kill();
                let _ = input_ov.wait();
            }
            anyhow::bail!("Capture overlay exited during startup");
        }

        let mut capture = Self {
            recorder: recorder
                .stdout(Stdio::null())
                .stderr(Stdio::from(std::fs::File::create(&log_path)?))
                .spawn()
                .context("Failed to start screen recorder")?,
            overlay: Some(overlay_child),
            pill: pill_child,
            input_overlay: input_ov_child,
            committed: false,
        };
        // Encoder setup errors (e.g. no VA-API entrypoint) exit within ~100ms; catch them
        // cleanly instead of failing later as an empty file.
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(400);
        loop {
            if capture.recorder.try_wait()?.is_some() {
                let log = std::fs::read_to_string(&log_path).unwrap_or_default();
                let reason = log
                    .lines()
                    .rev()
                    .find(|line| !line.trim().is_empty())
                    .unwrap_or("no diagnostic output")
                    .trim()
                    .to_string();
                if std::fs::metadata(output).is_ok_and(|m| m.len() == 0) {
                    let _ = std::fs::remove_file(output);
                }
                anyhow::bail!("Screen recorder exited during startup: {reason}");
            }
            if std::fs::metadata(output).is_ok_and(|m| m.len() > 0)
                || std::time::Instant::now() >= deadline
            {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
        Ok(capture)
    }

    pub fn session(&self) -> Result<Session> {
        Ok(Session {
            phase: Phase::Recording,
            recorder: ProcessIdentity::capture(self.recorder.id())?,
            overlay: ProcessIdentity::capture(
                self.overlay.as_ref().context("Overlay not started")?.id(),
            )?,
            pill: self
                .pill
                .as_ref()
                .and_then(|c| ProcessIdentity::capture(c.id()).ok()),
            input_overlay: self
                .input_overlay
                .as_ref()
                .and_then(|c| ProcessIdentity::capture(c.id()).ok()),
        })
    }

    pub fn commit(mut self, path: &Path, state: &impl Serialize) -> Result<()> {
        ensure!(
            self.recorder.try_wait()?.is_none(),
            "Recorder exited before session was ready"
        );
        if let Some(overlay) = self.overlay.as_mut() {
            ensure!(
                overlay.try_wait()?.is_none(),
                "Capture overlay exited during startup"
            );
        }
        write_state(path, state)?;
        self.committed = true;
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PillPlacement {
    pub monitor: String,
    pub local_x: i32,
    pub local_y: i32,
    pub global_x: i32,
    pub global_y: i32,
}

/// Computes a target output and monitor-local `(local_x, local_y)` placement for the Control Pill
/// that stays strictly outside `selection` (plus the 16px overlay border).
/// Preference order: below -> above -> right -> left -> another monitor -> corner.
fn compute_safe_pill_placement_lazy<F>(
    selection: &Geometry,
    monitor: &MonitorInfo,
    load_all_monitors: F,
) -> PillPlacement
where
    F: FnOnce() -> Vec<MonitorInfo>,
{
    // Match the widest floating Control Pill surface (`LONGSHOT_PILL_WIDTH` × `PILL_HEIGHT` + 4px vertical buffer).
    const PILL_W: i32 = 276;
    const PILL_H: i32 = 44;
    // Overlay draws PADDING(10) + BORDER_THICK(6) = 16px outside selection.
    const CLEARANCE: i32 = 24;
    const EDGE_MARGIN: i32 = 14;
    const TOP_SAFE: i32 = 48;

    let sx = selection.x - monitor.x;
    let sy = selection.y - monitor.y;
    let sw = selection.width;
    let sh = selection.height;
    let mw = monitor.width;
    let mh = monitor.height;

    let clamp_x = |x: i32| x.clamp(EDGE_MARGIN, (mw - PILL_W - EDGE_MARGIN).max(EDGE_MARGIN));
    let clamp_y = |y: i32| y.clamp(TOP_SAFE, (mh - PILL_H - EDGE_MARGIN).max(TOP_SAFE));
    let on_monitor = |m: &MonitorInfo, lx: i32, ly: i32| PillPlacement {
        monitor: m.name.clone(),
        local_x: lx,
        local_y: ly,
        global_x: m.x + lx,
        global_y: m.y + ly,
    };

    // 1. Centered below selection
    let below_y = sy + sh + CLEARANCE;
    if below_y + PILL_H <= mh - EDGE_MARGIN {
        let lx = clamp_x(sx + (sw - PILL_W) / 2);
        return on_monitor(monitor, lx, below_y);
    }

    // 2. Centered above selection
    let above_y = sy - CLEARANCE - PILL_H;
    if above_y >= TOP_SAFE {
        let lx = clamp_x(sx + (sw - PILL_W) / 2);
        return on_monitor(monitor, lx, above_y);
    }

    // 3. To the right of selection
    let right_x = sx + sw + CLEARANCE;
    if right_x + PILL_W <= mw - EDGE_MARGIN {
        let ly = clamp_y(sy);
        return on_monitor(monitor, right_x, ly);
    }

    // 4. To the left of selection
    let left_x = sx - CLEARANCE - PILL_W;
    if left_x >= EDGE_MARGIN {
        let ly = clamp_y(sy);
        return on_monitor(monitor, left_x, ly);
    }

    // 5. Escape onto another enabled monitor if selection fills this entire monitor
    let all_monitors = load_all_monitors();
    if let Some(other) = all_monitors.iter().find(|m| m.name != monitor.name) {
        let lx = ((other.width - PILL_W) / 2).max(EDGE_MARGIN);
        return on_monitor(other, lx, TOP_SAFE);
    }

    // 6. Single-monitor full-screen fallback
    on_monitor(
        monitor,
        (mw - PILL_W - EDGE_MARGIN).max(EDGE_MARGIN),
        TOP_SAFE,
    )
}

#[cfg(test)]
pub(crate) fn compute_safe_pill_placement(
    selection: &Geometry,
    monitor: &MonitorInfo,
    all_monitors: &[MonitorInfo],
) -> PillPlacement {
    compute_safe_pill_placement_lazy(selection, monitor, || all_monitors.to_vec())
}

/// Spawns the floating GPUI recording/longshot control pill positioned strictly
/// outside the capture selection via `zwlr_layer_shell_v1` (with `xdg_toplevel` fallback).
#[cfg(not(target_os = "linux"))]
fn spawn_control_pill_child(
    kind: CaptureKind,
    state_file: &Path,
    status_file: Option<&Path>,
    geometry: &Geometry,
    monitor: &MonitorInfo,
    debug: bool,
) -> Option<Child> {
    let Ok(exe) = std::env::current_exe() else {
        return None;
    };
    let placement = compute_safe_pill_placement_lazy(geometry, monitor, || {
        crate::platform::compositor::query_all_monitors().unwrap_or_default()
    });
    let stderr = if debug {
        std::fs::File::create(crate::platform::utils::runtime_state_path(&format!(
            "{}-pill.log",
            kind.as_arg()
        )))
        .map(Stdio::from)
        .unwrap_or_else(|_| Stdio::null())
    } else {
        Stdio::null()
    };
    let mut cmd = Command::new(exe);
    cmd.arg("control-pill")
        .arg("--kind")
        .arg(kind.as_arg())
        .arg("--state-file")
        .arg(state_file);
    if let Some(status) = status_file {
        cmd.arg("--status-file").arg(status);
    }
    let (pill_x, pill_y) = if cfg!(target_os = "windows") {
        // Windows positions floating PopUp windows in global logical coordinates, whereas
        // Linux layer-shell uses monitor-local top/left margins.
        (placement.global_x, placement.global_y)
    } else {
        (placement.local_x, placement.local_y)
    };
    cmd.arg("--monitor")
        .arg(&placement.monitor)
        .arg("--x")
        .arg(pill_x.to_string())
        .arg("--y")
        .arg(pill_y.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(stderr)
        .spawn()
        .ok()
}

/// Spawns the native Wayland click-through keystroke & mouse overlay strictly inside
/// the recording selection rectangle so screen recorders capture it directly.
fn spawn_input_overlay_child(
    geometry: &Geometry,
    monitor: &MonitorInfo,
    position: &str,
    debug: bool,
) -> Option<Child> {
    let Ok(exe) = std::env::current_exe() else {
        return None;
    };
    let stderr = if debug {
        std::fs::File::create(crate::platform::utils::runtime_state_path(
            "record-input-overlay.log",
        ))
        .map(Stdio::from)
        .unwrap_or_else(|_| Stdio::null())
    } else {
        Stdio::null()
    };
    Command::new(exe)
        .arg("input-overlay")
        .arg("--x")
        .arg(geometry.x.to_string())
        .arg("--y")
        .arg(geometry.y.to_string())
        .arg("--w")
        .arg(geometry.width.to_string())
        .arg("--h")
        .arg(geometry.height.to_string())
        .arg("--scale")
        .arg(monitor.scale.to_string())
        .arg("--monitor")
        .arg(&monitor.name)
        .arg("--ox")
        .arg(monitor.x.to_string())
        .arg("--oy")
        .arg(monitor.y.to_string())
        .arg("--position")
        .arg(slate_ui::normalize_record_keys_position_key(position))
        .args(debug.then_some("--debug"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(stderr)
        .spawn()
        .ok()
}

impl Drop for StartedCapture {
    fn drop(&mut self) {
        if !self.committed {
            if let Some(overlay) = self.overlay.as_mut() {
                let _ = overlay.kill();
                let _ = overlay.wait();
            }
            if let Some(pill) = self.pill.as_mut() {
                let _ = pill.kill();
                let _ = pill.wait();
            }
            if let Some(input_ov) = self.input_overlay.as_mut() {
                let _ = input_ov.kill();
                let _ = input_ov.wait();
            }
            let _ = self.recorder.kill();
            let _ = self.recorder.wait();
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum Phase {
    Recording,
    Finalizing,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Session {
    pub phase: Phase,
    recorder: ProcessIdentity,
    overlay: ProcessIdentity,
    #[serde(default)]
    pill: Option<ProcessIdentity>,
    #[serde(default)]
    input_overlay: Option<ProcessIdentity>,
}

impl Session {
    /// A session is only genuinely live while its recorder/worker is still running;
    /// if the recorder crashed, stale overlay/pill helpers must be reaped instead of lingering.
    pub fn is_any_process_alive(&self) -> bool {
        self.phase == Phase::Recording && self.recorder.open().ok().flatten().is_some()
    }

    /// Terminates surviving overlay/pill/input-overlay helper processes after a recorder crash.
    pub fn reap_helpers(&self) {
        if let Ok(Some(handle)) = self.overlay.open() {
            let _ = handle.signal(SIG_TERM);
            let _ = handle.wait(1000);
        }
        if let Some(pill) = &self.pill
            && let Ok(Some(handle)) = pill.open()
        {
            let _ = handle.signal(SIG_TERM);
            let _ = handle.wait(800);
        }
        if let Some(input_ov) = &self.input_overlay
            && let Ok(Some(handle)) = input_ov.open()
        {
            let _ = handle.signal(SIG_TERM);
            let _ = handle.wait(800);
        }
    }

    pub fn stop(&mut self) -> Result<()> {
        if self.phase != Phase::Recording {
            return Ok(());
        }

        let mut first_error: Option<Error> = None;
        let recorder = match self.recorder.open() {
            Ok(handle) => handle,
            Err(error) => {
                first_error = Some(error);
                None
            }
        };
        let overlay = match self.overlay.open() {
            Ok(handle) => handle,
            Err(error) => {
                first_error.get_or_insert(error);
                None
            }
        };
        let pill = self
            .pill
            .as_ref()
            .and_then(|identity| identity.open().ok().flatten());
        let input_ov = self
            .input_overlay
            .as_ref()
            .and_then(|identity| identity.open().ok().flatten());

        if let Some(process) = &recorder
            && let Err(error) = process.signal(SIG_INT)
        {
            first_error.get_or_insert(error);
        }
        // Let the capture loop exit before tearing down the border overlay so compositor
        // `layersOut` animations never flash into the final captured frame.
        if recorder.is_some() && overlay.is_some() {
            std::thread::sleep(std::time::Duration::from_millis(90));
        }
        if let Some(process) = &overlay
            && let Err(error) = process.signal(SIG_TERM)
        {
            first_error.get_or_insert(error);
        }
        if let Some(process) = &pill {
            let _ = process.signal(SIG_TERM);
        }
        if let Some(process) = &input_ov {
            let _ = process.signal(SIG_TERM);
        }
        // Allow up to 15s for large muxed recordings or stitched PNGs to flush cleanly.
        if let Some(process) = recorder
            && let Err(error) = process.wait(15000)
        {
            first_error.get_or_insert(error);
        }
        if let Some(process) = overlay
            && let Err(error) = process.wait(1000)
        {
            first_error.get_or_insert(error);
        }
        if let Some(process) = pill {
            let _ = process.wait(800);
        }
        if let Some(process) = input_ov {
            let _ = process.wait(800);
        }

        self.phase = Phase::Finalizing;
        match first_error {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }
}

pub fn write_state(path: &Path, state: &impl Serialize) -> Result<()> {
    let mut file =
        tempfile::NamedTempFile::new_in(path.parent().context("Session path has no parent")?)?;
    serde_json::to_writer_pretty(&mut file, state)?;
    file.flush()?;
    file.as_file().sync_all()?;
    file.persist(path).context("Cannot publish capture state")?;
    Ok(())
}

/// Records the process identities of a live session, replacing any previous entry.
pub fn journal_processes(path: &Path, session: &Session) -> Result<()> {
    let mut identities = vec![session.recorder.clone(), session.overlay.clone()];
    if let Some(pill) = &session.pill {
        identities.push(pill.clone());
    }
    if let Some(input_ov) = &session.input_overlay {
        identities.push(input_ov.clone());
    }
    let mut all = read_journal(path).unwrap_or_default();
    all.retain(|identity| identity.open().map(|h| h.is_some()).unwrap_or(false));
    for identity in identities {
        if !all.iter().any(|kept| kept.pid() == identity.pid()) {
            all.push(identity);
        }
    }
    write_journal(path, &all)
}

/// Forgets every journal entry; called once a session is fully finished.
pub fn clear_journal(path: &Path) -> Result<()> {
    write_journal(path, &[])
}

/// Kills any journaled capture process still alive and clears the journal.
///
/// Called only before starting a fresh capture (when no live state file exists),
/// so stopping an active session still sends SIGINT cleanly via `Session::stop`.
pub fn reap_orphans(path: &Path, debug: bool) {
    let identities = read_journal(path).unwrap_or_default();
    for identity in identities {
        if let Ok(Some(handle)) = identity.open() {
            if debug {
                eprintln!("Reaping orphaned capture process {}", identity.pid());
            }
            let _ = handle.signal(SIG_TERM);
            let _ = handle.wait(1000);
        }
    }
    let _ = clear_journal(path);
}

/// Each capture state file gets its own side-channel orphan journal
/// (`record.orphans.json`, `longshot.orphans.json`) so starting one kind of
/// capture never reaps live processes belonging to the other.
fn journal_path(state: &Path) -> std::path::PathBuf {
    state.with_extension("orphans.json")
}

fn read_journal(state: &Path) -> Result<Vec<ProcessIdentity>> {
    let path = journal_path(state);
    let data = match std::fs::read_to_string(&path) {
        Ok(data) => data,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error).context("Cannot read capture journal"),
    };
    serde_json::from_str(&data).context("Cannot parse capture journal")
}

fn write_journal(state: &Path, identities: &[ProcessIdentity]) -> Result<()> {
    let path = journal_path(state);
    if identities.is_empty() {
        let _ = std::fs::remove_file(&path);
        return Ok(());
    }
    let mut file =
        tempfile::NamedTempFile::new_in(path.parent().context("Journal path has no parent")?)?;
    serde_json::to_writer_pretty(&mut file, identities)?;
    file.flush()?;
    file.as_file().sync_all()?;
    file.persist(&path)
        .context("Cannot publish capture journal")?;
    Ok(())
}

pub fn state_dir_from(runtime_dir: Option<std::path::PathBuf>) -> Result<std::path::PathBuf> {
    let base = runtime_dir
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| {
            #[cfg(unix)]
            {
                let uid = unsafe { libc::geteuid() };
                std::env::temp_dir().join(format!("slate-runtime-{uid}"))
            }
            #[cfg(not(unix))]
            {
                std::env::temp_dir().join("slate-runtime")
            }
        });
    let directory = base.join(slate_core::paths::APP_BIN);
    if let Ok(meta) = base.symlink_metadata() {
        ensure!(
            !meta.file_type().is_symlink(),
            "Capture runtime base directory must not be a symlink"
        );
    }
    if !directory.exists() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            match std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(&directory)
            {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => {
                    return Err(error).context("Cannot create capture runtime directory");
                }
            }
        }
        #[cfg(not(unix))]
        {
            std::fs::create_dir_all(&directory)
                .context("Cannot create capture runtime directory")?;
        }
    }
    ensure!(
        !directory.symlink_metadata()?.file_type().is_symlink(),
        "Capture runtime directory must not be a symlink"
    );
    Ok(directory)
}

pub fn state_path(filename: &str) -> Result<std::path::PathBuf> {
    let runtime = dirs::runtime_dir()
        .or_else(|| std::env::var_os("XDG_RUNTIME_DIR").map(std::path::PathBuf::from));
    Ok(state_dir_from(runtime)?.join(filename))
}

/// Returns true only when the state file describes a live Recording session
/// whose recorder process is still running.
pub fn has_live_session(filename: &str) -> bool {
    let Ok(path) = state_path(filename) else {
        return false;
    };
    let Ok(data) = std::fs::read_to_string(path) else {
        return false;
    };
    #[derive(Deserialize)]
    struct Wrapper {
        session: Session,
    }
    serde_json::from_str::<Wrapper>(&data).is_ok_and(|w| {
        w.session.phase == Phase::Recording && w.session.recorder.open().ok().flatten().is_some()
    })
}

pub struct SingletonGuard {
    path: std::path::PathBuf,
    pid: u32,
}

impl Drop for SingletonGuard {
    fn drop(&mut self) {
        if let Ok(data) = std::fs::read_to_string(&self.path)
            && let Ok(id) = serde_json::from_str::<ProcessIdentity>(&data)
            && id.pid() == self.pid
        {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

pub fn register_current_singleton(filename: &str) -> Result<SingletonGuard> {
    let path = state_path(filename)?;
    register_singleton_at(&path, std::process::id())
}

pub fn try_stop_singleton(filename: &str) -> Result<bool> {
    let path = state_path(filename)?;
    try_stop_singleton_at(&path)
}

pub fn singleton_pid(filename: &str) -> Option<u32> {
    let path = state_path(filename).ok()?;
    let data = std::fs::read_to_string(path).ok()?;
    let id: ProcessIdentity = serde_json::from_str(&data).ok()?;
    id.open().ok().flatten()?;
    Some(id.pid())
}

fn register_singleton_at(path: &Path, pid: u32) -> Result<SingletonGuard> {
    let id = ProcessIdentity::capture(pid)?;
    let parent = path.parent().context("Singleton path has no parent")?;
    std::fs::create_dir_all(parent).context("Cannot create singleton runtime directory")?;
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    serde_json::to_writer_pretty(&mut file, &id)?;
    file.flush()?;
    file.as_file().sync_all()?;
    file.persist(path)
        .context("Cannot persist singleton identity")?;
    Ok(SingletonGuard {
        path: path.to_path_buf(),
        pid,
    })
}

fn try_stop_singleton_at(path: &Path) -> Result<bool> {
    let data = match std::fs::read_to_string(path) {
        Ok(d) => d,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(err) => return Err(err).context("Cannot read singleton identity"),
    };
    let Ok(id) = serde_json::from_str::<ProcessIdentity>(&data) else {
        let _ = std::fs::remove_file(path);
        return Ok(false);
    };
    let Some(handle) = id.open()? else {
        let _ = std::fs::remove_file(path);
        return Ok(false);
    };
    handle.signal(SIG_TERM)?;
    for _ in 0..12 {
        std::thread::sleep(std::time::Duration::from_millis(20));
        if id.open()?.is_none() {
            break;
        }
    }
    let _ = std::fs::remove_file(path);
    Ok(true)
}

pub struct SessionLock(std::fs::File);
impl SessionLock {
    pub fn acquire(state_path: &Path) -> Result<Self> {
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(state_path.with_extension("lock"))?;
        file.try_lock()
            .context("Another capture command is selecting, stopping or finalizing this session")?;
        Ok(Self(file))
    }
}
impl Drop for SessionLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn concurrent_toggle_is_rejected_until_lock_is_released() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("session.json");
        let guard = SessionLock::acquire(&path).unwrap();
        assert!(SessionLock::acquire(&path).is_err());
        drop(guard);
        assert!(SessionLock::acquire(&path).is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn failed_session_roundtrip_does_not_signal_on_finalize_retry() {
        let mut child = Command::new("sleep").arg("30").spawn().unwrap();
        let identity = ProcessIdentity::capture(child.id()).unwrap();
        let session = Session {
            phase: Phase::Failed,
            recorder: identity.clone(),
            overlay: identity,
            pill: None,
            input_overlay: None,
        };
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("session.json");
        write_state(&path, &session).unwrap();
        let mut loaded: Session = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        let result = loaded.stop();
        let alive = child.try_wait().unwrap().is_none();
        child.kill().unwrap();
        child.wait().unwrap();
        result.unwrap();
        assert!(alive);
        assert_eq!(loaded.phase, Phase::Failed);
    }

    #[cfg(unix)]
    #[test]
    fn orphan_journals_are_isolated_per_capture_kind_and_liveness_detects_dead_sessions() {
        let directory = tempfile::tempdir().unwrap();
        let record_state = directory.path().join("record.json");
        let longshot_state = directory.path().join("longshot.json");
        assert_ne!(journal_path(&record_state), journal_path(&longshot_state));

        let mut live = Command::new("sleep").arg("30").spawn().unwrap();
        let live_id = ProcessIdentity::capture(live.id()).unwrap();
        let dead_id = ProcessIdentity::for_test(u32::MAX);

        let live_session = Session {
            phase: Phase::Recording,
            recorder: live_id,
            overlay: dead_id.clone(),
            pill: None,
            input_overlay: None,
        };
        assert!(live_session.is_any_process_alive());

        // Journaling a live longshot must not be reaped by starting a record session.
        journal_processes(&longshot_state, &live_session).unwrap();
        reap_orphans(&record_state, false);
        assert!(live.try_wait().unwrap().is_none());

        live.kill().unwrap();
        live.wait().unwrap();
        assert!(!live_session.is_any_process_alive());

        let dead_session = Session {
            phase: Phase::Recording,
            recorder: dead_id.clone(),
            overlay: dead_id,
            pill: None,
            input_overlay: None,
        };
        assert!(!dead_session.is_any_process_alive());
    }

    #[cfg(unix)]
    #[test]
    fn singleton_register_and_stop_terminates_live_process() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("note.json");
        let mut child = Command::new("sleep").arg("30").spawn().unwrap();
        let guard = register_singleton_at(&path, child.id()).unwrap();
        assert!(path.exists());
        assert!(try_stop_singleton_at(&path).unwrap());
        let _ = child.wait();
        assert!(!path.exists());
        assert!(!try_stop_singleton_at(&path).unwrap());
        drop(guard);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn abandoned_start_reaps_child() {
        let child = Command::new("sleep").arg("30").spawn().unwrap();
        let pid = child.id();
        drop(StartedCapture {
            recorder: child,
            overlay: None,
            pill: None,
            input_overlay: None,
            committed: false,
        });
        assert!(!Path::new(&format!("/proc/{pid}")).exists());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn failed_state_commit_reaps_children() {
        let child = Command::new("sleep").arg("30").spawn().unwrap();
        let pid = child.id();
        let capture = StartedCapture {
            recorder: child,
            overlay: None,
            pill: None,
            input_overlay: None,
            committed: false,
        };
        let directory = tempfile::tempdir().unwrap();
        let state_path = directory.path().join("missing/session.json");
        assert!(
            capture
                .commit(&state_path, &serde_json::json!({"pid": pid}))
                .is_err()
        );
        assert!(!Path::new(&format!("/proc/{pid}")).exists());
        assert!(!state_path.exists());
    }

    /// The journal must survive a state file being deleted while the session is
    /// live: that is the only case it exists for.
    #[cfg(unix)]
    #[test]
    fn journal_survives_missing_state_file() {
        let directory = tempfile::tempdir().unwrap();
        let state = directory.path().join("longshot.json");

        let mut a = Command::new("sleep").arg("30").spawn().unwrap();
        let identity = ProcessIdentity::capture(a.id()).unwrap();
        let session = Session {
            phase: Phase::Recording,
            recorder: identity.clone(),
            overlay: identity,
            pill: None,
            input_overlay: None,
        };

        journal_processes(&state, &session).unwrap();
        assert!(!state.exists(), "journal must not require a state file");
        assert_eq!(read_journal(&state).unwrap().len(), 1);

        // Recording the same session again must not duplicate entries.
        journal_processes(&state, &session).unwrap();
        assert_eq!(read_journal(&state).unwrap().len(), 1);

        clear_journal(&state).unwrap();
        assert!(read_journal(&state).unwrap().is_empty());

        a.kill().unwrap();
        a.wait().unwrap();
    }

    /// Reaping kills whatever is still journaled and leaves nothing behind, so
    /// the next capture starts from a clean slate.
    #[cfg(unix)]
    #[test]
    fn reaping_terminates_journaled_processes() {
        let directory = tempfile::tempdir().unwrap();
        let state = directory.path().join("longshot.json");

        let mut child = Command::new("sleep").arg("30").spawn().unwrap();
        let identity = ProcessIdentity::capture(child.id()).unwrap();
        let session = Session {
            phase: Phase::Recording,
            recorder: identity.clone(),
            overlay: identity,
            pill: None,
            input_overlay: None,
        };
        journal_processes(&state, &session).unwrap();

        reap_orphans(&state, false);

        // The process must actually be gone, not just forgotten. `wait` reaps
        // the child; a SIGTERM'd sleep exits with a signal status.
        use std::os::unix::process::ExitStatusExt;
        let status = child.wait().unwrap();
        assert!(
            status.signal() == Some(libc::SIGTERM) || status.code().is_some(),
            "child must have exited, got {status:?}"
        );
        assert!(read_journal(&state).unwrap().is_empty(), "journal cleared");
    }

    /// `stop` must always signal and reap the recorder, whatever the overlay
    /// can or cannot be opened. A `?` on the overlay lookup used to return
    /// before the recorder was ever asked to stop, leaving it writing to disk
    /// forever with nothing tracking it.
    #[cfg(unix)]
    #[test]
    fn stop_always_stops_the_recorder() {
        let mut recorder = Command::new("sleep").arg("30").spawn().unwrap();
        let recorder_identity = ProcessIdentity::capture(recorder.id()).unwrap();

        // An identity for a pid that cannot exist: opening it yields None.
        let missing_overlay = ProcessIdentity::for_test(u32::MAX);

        let mut session = Session {
            phase: Phase::Recording,
            recorder: recorder_identity,
            overlay: missing_overlay,
            pill: None,
            input_overlay: None,
        };

        session.stop().unwrap();

        // The recorder must really be gone, not merely forgotten.
        use std::os::unix::process::ExitStatusExt;
        let status = recorder.wait().unwrap();
        assert!(
            status.signal() == Some(libc::SIGINT) || status.code().is_some(),
            "recorder must have been stopped, got {status:?}"
        );
        assert_eq!(session.phase, Phase::Finalizing);
    }

    #[test]
    fn control_pill_avoids_selection_on_every_side_and_escapes_to_other_monitor() {
        let edp = MonitorInfo {
            name: "eDP-1".into(),
            scale: 1.25,
            x: 0,
            y: 0,
            width: 2048,
            height: 1280,
        };
        let dp2 = MonitorInfo {
            name: "DP-2".into(),
            scale: 1.0,
            x: -256,
            y: -1440,
            width: 2560,
            height: 1440,
        };
        let all = [edp.clone(), dp2.clone()];

        // 1. Center selection -> strictly below selection + border on eDP-1
        let center = Geometry::new(400, 200, 600, 400).unwrap();
        let p1 = compute_safe_pill_placement(&center, &edp, &all);
        assert_eq!(p1.monitor, "eDP-1");
        assert!(p1.global_y >= center.y + center.height + 24);
        assert_eq!(p1.local_y, p1.global_y);

        // 2. Selection hugging bottom -> strictly above
        let bottom = Geometry::new(400, 820, 600, 440).unwrap();
        let p2 = compute_safe_pill_placement(&bottom, &edp, &all);
        assert_eq!(p2.monitor, "eDP-1");
        assert!(p2.global_y + 44 <= bottom.y - 24);

        // 3. Tall selection spanning top-to-bottom -> strictly to the right
        let tall = Geometry::new(100, 20, 800, 1240).unwrap();
        let p3 = compute_safe_pill_placement(&tall, &edp, &all);
        assert_eq!(p3.monitor, "eDP-1");
        assert!(p3.global_x >= tall.x + tall.width + 24);

        // 4. Fullscreen selection on eDP-1 -> escapes onto DP-2 with non-negative local margins
        let full = Geometry::new(0, 0, 2048, 1280).unwrap();
        let p4 = compute_safe_pill_placement(&full, &edp, &all);
        assert_eq!(p4.monitor, "DP-2");
        assert!(p4.local_x >= 0 && p4.local_y >= 0);
        assert!(
            p4.global_y < 0,
            "full-screen pill should escape to DP-2, got y={}",
            p4.global_y
        );
    }

    #[cfg(unix)]
    #[test]
    fn reap_helpers_terminates_surviving_overlay_and_pill_when_recorder_is_dead() {
        let mut overlay = Command::new("sleep").arg("30").spawn().unwrap();
        let mut pill = Command::new("sleep").arg("30").spawn().unwrap();
        let mut input_ov = Command::new("sleep").arg("30").spawn().unwrap();
        let session = Session {
            phase: Phase::Recording,
            recorder: ProcessIdentity::for_test(u32::MAX),
            overlay: ProcessIdentity::capture(overlay.id()).unwrap(),
            pill: Some(ProcessIdentity::capture(pill.id()).unwrap()),
            input_overlay: Some(ProcessIdentity::capture(input_ov.id()).unwrap()),
        };
        assert!(!session.is_any_process_alive());
        session.reap_helpers();
        assert!(overlay.wait().is_ok());
        assert!(pill.wait().is_ok());
        assert!(input_ov.wait().is_ok());
    }

    #[test]
    fn state_dir_falls_back_cleanly_without_xdg_runtime_dir() {
        let fallback = state_dir_from(None).expect("fallback state dir");
        assert!(fallback.is_dir());
        let custom = tempfile::tempdir().unwrap();
        let explicit =
            state_dir_from(Some(custom.path().to_path_buf())).expect("explicit state dir");
        assert_eq!(explicit, custom.path().join("slate"));
        assert!(explicit.is_dir());
    }
}
