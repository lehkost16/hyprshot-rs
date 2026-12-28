//! Built-in Wayland screen recording worker encoding cursor-free SHM frames in-process.

use anyhow::{Context, Result, bail};
use memmap2::MmapMut;
use std::fs::{self, File};
use std::io::ErrorKind;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::time::{Duration, Instant};
use wayland_client::backend::WaylandError;
use wayland_client::{
    Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum,
    protocol::{
        wl_buffer::WlBuffer,
        wl_output::{self, WlOutput},
        wl_registry::{self, WlRegistry},
        wl_shm::{self, WlShm},
        wl_shm_pool::WlShmPool,
    },
};
use wayland_protocols::ext::{
    image_capture_source::v1::client::{
        ext_image_capture_source_v1::ExtImageCaptureSourceV1,
        ext_output_image_capture_source_manager_v1::ExtOutputImageCaptureSourceManagerV1,
    },
    image_copy_capture::v1::client::{
        ext_image_copy_capture_frame_v1::{self, ExtImageCopyCaptureFrameV1, FailureReason},
        ext_image_copy_capture_manager_v1::{self, ExtImageCopyCaptureManagerV1},
        ext_image_copy_capture_session_v1::{self, ExtImageCopyCaptureSessionV1},
    },
};
use wayland_protocols_wlr::screencopy::v1::client::{
    zwlr_screencopy_frame_v1::{self, ZwlrScreencopyFrameV1},
    zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1,
};

use crate::platform::geometry::Geometry;
use crate::platform::screen_capture::{
    choose_shm_format, convert_shm_chunk, create_shm_file, shm_bytes_to_rgba,
};

static STOP_REQUESTED: AtomicBool = AtomicBool::new(false);
static SIG_PIPE_WRITE_FD: AtomicI32 = AtomicI32::new(-1);

extern "C" fn handle_stop_signal(_sig: libc::c_int) {
    trigger_stop();
}

pub(crate) fn trigger_stop() {
    STOP_REQUESTED.store(true, Ordering::SeqCst);
    let fd = SIG_PIPE_WRITE_FD.load(Ordering::Relaxed);
    if fd >= 0 {
        let byte = [1u8];
        // Safe in a signal handler: write(2) on an atomic fd is async-signal-safe.
        let _ = unsafe { libc::write(fd, byte.as_ptr().cast(), 1) };
    }
}

/// Holds a systemd-logind delay inhibitor fd until dropped after recording/longshot flush completes,
/// while a background thread listens for both `PrepareForShutdown(true)` and `PrepareForSleep(true)`.
pub(crate) struct ShutdownGuard {
    _inhibit_fd: Option<zbus::zvariant::OwnedFd>,
}

pub(crate) fn spawn_shutdown_guard() -> ShutdownGuard {
    let conn = zbus::blocking::Connection::system().ok();
    let inhibit_fd = conn.as_ref().and_then(|c| {
        zbus::blocking::Proxy::new(
            c,
            "org.freedesktop.login1",
            "/org/freedesktop/login1",
            "org.freedesktop.login1.Manager",
        )
        .ok()
        .and_then(|proxy| {
            proxy
                .call::<_, _, zbus::zvariant::OwnedFd>(
                    "Inhibit",
                    &(
                        "shutdown:sleep",
                        "Slate",
                        "Finalizing active capture",
                        "delay",
                    ),
                )
                .ok()
        })
    });

    if let Some(conn) = conn {
        let _ = std::thread::Builder::new()
            .name("slate-shutdown-guard".into())
            .spawn(move || {
                let Ok(rule) = zbus::MatchRule::builder()
                    .msg_type(zbus::message::Type::Signal)
                    .interface("org.freedesktop.login1.Manager")
                    .map(|b| b.build())
                else {
                    return;
                };
                let Ok(stream) =
                    zbus::blocking::MessageIterator::for_match_rule(rule, &conn, Some(8))
                else {
                    return;
                };
                for msg in stream.flatten() {
                    let member = msg.header().member().map(|m| m.as_str().to_string());
                    if matches!(
                        member.as_deref(),
                        Some("PrepareForShutdown" | "PrepareForSleep")
                    ) && let Ok(going_down) = msg.body().deserialize::<bool>()
                        && going_down
                    {
                        trigger_stop();
                        break;
                    }
                }
            });
    }

    ShutdownGuard {
        _inhibit_fd: inhibit_fd,
    }
}

struct SignalWakePipe {
    read_fd: OwnedFd,
    _write_fd: OwnedFd,
    prev_int: libc::sigaction,
    prev_term: libc::sigaction,
}

impl SignalWakePipe {
    fn install() -> Result<Self> {
        STOP_REQUESTED.store(false, Ordering::SeqCst);
        let mut fds = [-1i32; 2];
        if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_NONBLOCK | libc::O_CLOEXEC) } != 0 {
            return Err(std::io::Error::last_os_error()).context("Failed to create signal pipe");
        }
        let read_fd = unsafe { OwnedFd::from_raw_fd(fds[0]) };
        let write_fd = unsafe { OwnedFd::from_raw_fd(fds[1]) };
        SIG_PIPE_WRITE_FD.store(write_fd.as_raw_fd(), Ordering::SeqCst);

        let mut sa: libc::sigaction = unsafe { std::mem::zeroed() };
        sa.sa_sigaction = handle_stop_signal as *const () as usize;
        sa.sa_flags = libc::SA_RESTART;
        unsafe { libc::sigemptyset(&mut sa.sa_mask) };

        let mut prev_int: libc::sigaction = unsafe { std::mem::zeroed() };
        let mut prev_term: libc::sigaction = unsafe { std::mem::zeroed() };
        if unsafe { libc::sigaction(libc::SIGINT, &sa, &mut prev_int) } != 0
            || unsafe { libc::sigaction(libc::SIGTERM, &sa, &mut prev_term) } != 0
        {
            SIG_PIPE_WRITE_FD.store(-1, Ordering::SeqCst);
            return Err(std::io::Error::last_os_error())
                .context("Failed to install signal handler");
        }

        Ok(Self {
            read_fd,
            _write_fd: write_fd,
            prev_int,
            prev_term,
        })
    }

    fn read_fd(&self) -> BorrowedFd<'_> {
        self.read_fd.as_fd()
    }
}

impl Drop for SignalWakePipe {
    fn drop(&mut self) {
        SIG_PIPE_WRITE_FD.store(-1, Ordering::SeqCst);
        unsafe {
            libc::sigaction(libc::SIGINT, &self.prev_int, std::ptr::null_mut());
            libc::sigaction(libc::SIGTERM, &self.prev_term, std::ptr::null_mut());
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct RecordWorkerOptions {
    pub output: PathBuf,
    pub monitor: String,
    pub geometry: Geometry,
    pub monitor_geometry: Option<Geometry>,
    pub fps: u32,
    pub format: String,
    pub quality: String,
    pub poster: Option<PathBuf>,
    pub bitrate: String,
    pub no_cursor: bool,
    pub hw: bool,
    pub audio: bool,
    pub debug: bool,
}

pub(crate) fn run_record_worker(opts: RecordWorkerOptions) -> Result<()> {
    let sig_pipe = SignalWakePipe::install()?;
    let _shutdown_guard = spawn_shutdown_guard();
    let monitor_geo = resolve_monitor_geometry(&opts)?;

    let conn = Connection::connect_to_env().context("Failed to connect to Wayland")?;
    let mut queue = conn.new_event_queue::<WaylandState>();
    let qh = queue.handle();

    let mut state = WaylandState::default();
    let _registry = conn.display().get_registry(&qh, ());
    queue.roundtrip(&mut state)?;
    // Second roundtrip receives wl_output::Event::Name for bound outputs.
    queue.roundtrip(&mut state)?;

    let shm = state
        .shm
        .clone()
        .context("Compositor does not expose wl_shm")?;
    let output = state
        .outputs
        .iter()
        .find(|o| o.name.as_deref() == Some(opts.monitor.as_str()))
        .map(|o| o.output.clone())
        .with_context(|| format!("Wayland output '{}' not found", opts.monitor))?;

    if let (Some(source_mgr), Some(capture_mgr)) =
        (state.source_mgr.clone(), state.capture_mgr.clone())
    {
        run_ext_capture(
            &mut queue,
            &qh,
            &mut state,
            &shm,
            &output,
            &source_mgr,
            &capture_mgr,
            sig_pipe.read_fd(),
            &opts,
            &monitor_geo,
        )
    } else if let Some(wlr_mgr) = state.wlr_mgr.clone() {
        run_wlr_capture(
            &mut queue,
            &qh,
            &mut state,
            &shm,
            &output,
            &wlr_mgr,
            sig_pipe.read_fd(),
            &opts,
            &monitor_geo,
        )
    } else {
        bail!(
            "Compositor supports neither ext-image-copy-capture-v1 nor zwlr-screencopy-manager-v1"
        );
    }
}

/// Streams cursor-free cropped RGBA8 frames for real-time consumers (e.g. live longshot)
/// until SIGINT/SIGTERM or system shutdown, invoking `on_frame` on Frame 0 and each new update.
pub(crate) fn stream_wayland_rgba_frames(
    monitor: &str,
    geometry: Geometry,
    monitor_geometry: Option<Geometry>,
    fps: u32,
    mut on_frame: impl FnMut(u32, u32, &[u8]) -> Result<()>,
) -> Result<()> {
    let sig_pipe = SignalWakePipe::install()?;
    let monitor_geo = if let Some(geo) = monitor_geometry {
        geo
    } else {
        crate::platform::compositor::query_all_monitors()?
            .into_iter()
            .find(|m| m.name == monitor)
            .ok_or_else(|| anyhow::anyhow!("Monitor '{monitor}' not found"))?
            .geometry()?
    };

    let conn = Connection::connect_to_env().context("Failed to connect to Wayland")?;
    let mut queue = conn.new_event_queue::<WaylandState>();
    let qh = queue.handle();
    let mut state = WaylandState::default();
    let _registry = conn.display().get_registry(&qh, ());
    queue.roundtrip(&mut state)?;
    queue.roundtrip(&mut state)?;

    let shm = state
        .shm
        .clone()
        .context("Compositor does not expose wl_shm")?;
    let output = state
        .outputs
        .iter()
        .find(|o| o.name.as_deref() == Some(monitor))
        .map(|o| o.output.clone())
        .with_context(|| format!("Wayland output '{monitor}' not found"))?;

    let sig_read_fd = sig_pipe.read_fd();
    let interval = frame_interval(fps);

    if let (Some(source_mgr), Some(capture_mgr)) =
        (state.source_mgr.clone(), state.capture_mgr.clone())
    {
        state.reset_ext_session();
        let source = source_mgr.create_source(&output, &qh, ());
        let session = capture_mgr.create_session(
            &source,
            ext_image_copy_capture_manager_v1::Options::empty(),
            &qh,
            (),
        );
        while !state.session_done
            && !state.session_stopped
            && !STOP_REQUESTED.load(Ordering::Relaxed)
        {
            poll_wayland_or_signal(&mut queue, &mut state, sig_read_fd, 200)?;
        }

        let res = (|| -> Result<()> {
            if STOP_REQUESTED.load(Ordering::Relaxed) || state.session_stopped {
                return Ok(());
            }
            let mut slot = allocate_ext_slot(&state, &shm, &qh)?;
            let mut transform = wl_output::Transform::Normal;
            let wlr_mgr = state.wlr_mgr.clone();
            let mut frame_buf = Vec::new();
            let mut scratch = Vec::new();
            let mut in_flight: Option<ExtImageCopyCaptureFrameV1> = None;
            let mut seeded_wlr: Option<(ShmSlot, bool)> = None;

            for _ in 0..3 {
                let frame = issue_ext_frame(&mut state, &session, &slot, &qh);
                let deadline = Instant::now() + Duration::from_millis(60);
                while !state.frame_ready
                    && state.frame_failed.is_none()
                    && !state.session_stopped
                    && !STOP_REQUESTED.load(Ordering::Relaxed)
                {
                    let wait = if wlr_mgr.is_some() {
                        let rem = deadline.saturating_duration_since(Instant::now());
                        if rem.is_zero() {
                            break;
                        }
                        rem.as_millis().min(60) as i32
                    } else {
                        200
                    };
                    poll_wayland_or_signal(&mut queue, &mut state, sig_read_fd, wait)?;
                }
                if STOP_REQUESTED.load(Ordering::Relaxed) || state.session_stopped {
                    frame.destroy();
                    return Ok(());
                }
                if state.frame_ready {
                    frame.destroy();
                    transform = state
                        .frame_transform
                        .unwrap_or(wl_output::Transform::Normal);
                    break;
                }
                if state.frame_failed == Some(FailureReason::BufferConstraints) {
                    frame.destroy();
                    state.session_done = false;
                    state.shm_formats.clear();
                    while !state.session_done
                        && !state.session_stopped
                        && !STOP_REQUESTED.load(Ordering::Relaxed)
                    {
                        poll_wayland_or_signal(&mut queue, &mut state, sig_read_fd, 200)?;
                    }
                    if state.session_stopped || STOP_REQUESTED.load(Ordering::Relaxed) {
                        return Ok(());
                    }
                    slot = allocate_ext_slot(&state, &shm, &qh)?;
                    continue;
                }
                if let Some(reason) = state.frame_failed.take() {
                    frame.destroy();
                    bail!("Wayland frame capture failed: {:?}", reason);
                }
                let mgr = wlr_mgr
                    .as_ref()
                    .context("Missing initial Wayland capture frame")?;
                let Some(wlr_slot) = capture_wlr_snapshot(
                    &mut queue,
                    &qh,
                    &mut state,
                    &shm,
                    &output,
                    mgr,
                    sig_read_fd,
                    0,
                    Some(slot.format),
                )?
                else {
                    frame.destroy();
                    return Ok(());
                };
                in_flight = Some(frame);
                seeded_wlr = Some((wlr_slot, state.wlr_y_invert));
                break;
            }

            if !state.frame_ready && seeded_wlr.is_none() {
                if let Some(f) = in_flight.take() {
                    f.destroy();
                }
                bail!("Failed to capture initial Wayland frame");
            }

            let (eff_w, eff_h) = match &seeded_wlr {
                Some((wlr_slot, _)) => (wlr_slot.width, wlr_slot.height),
                None => transformed_dims(slot.width, slot.height, transform),
            };
            let crop = compute_crop_rect(eff_w, eff_h, &monitor_geo, &geometry);
            match seeded_wlr {
                Some((wlr_slot, y_inv)) => extract_frame_bytes(
                    &wlr_slot.mmap,
                    wlr_slot.width,
                    wlr_slot.height,
                    wlr_slot.stride as usize,
                    wlr_slot.format,
                    wl_output::Transform::Normal,
                    y_inv,
                    false,
                    crop,
                    &mut frame_buf,
                    &mut scratch,
                )?,
                None => extract_frame_bytes(
                    &slot.mmap,
                    slot.width,
                    slot.height,
                    slot.stride as usize,
                    slot.format,
                    transform,
                    false,
                    false,
                    crop,
                    &mut frame_buf,
                    &mut scratch,
                )?,
            }
            on_frame(crop.2, crop.3, &frame_buf)?;

            let mut next_tick = Instant::now() + interval;
            let mut dirty = false;
            if in_flight.is_none() {
                in_flight = Some(issue_ext_frame(&mut state, &session, &slot, &qh));
            }

            while !STOP_REQUESTED.load(Ordering::Relaxed) && !state.session_stopped {
                let now = Instant::now();
                let wait_ms = next_tick
                    .saturating_duration_since(now)
                    .as_millis()
                    .min(120) as i32;
                poll_wayland_or_signal(&mut queue, &mut state, sig_read_fd, wait_ms)?;

                if in_flight.is_some() {
                    if state.frame_ready {
                        if let Some(frame) = in_flight.take() {
                            frame.destroy();
                        }
                        let frame_tf = state.frame_transform.unwrap_or(transform);
                        let frame_crop = if frame_tf == transform
                            && slot.width == eff_w
                            && slot.height == eff_h
                        {
                            crop
                        } else {
                            let (ew, eh) = transformed_dims(slot.width, slot.height, frame_tf);
                            let (cx, cy, _, _) = compute_crop_rect(ew, eh, &monitor_geo, &geometry);
                            (
                                cx.min(ew.saturating_sub(crop.2)),
                                cy.min(eh.saturating_sub(crop.3)),
                                crop.2,
                                crop.3,
                            )
                        };
                        extract_frame_bytes(
                            &slot.mmap,
                            slot.width,
                            slot.height,
                            slot.stride as usize,
                            slot.format,
                            frame_tf,
                            false,
                            false,
                            frame_crop,
                            &mut frame_buf,
                            &mut scratch,
                        )?;
                        dirty = true;
                    } else if let Some(reason) = state.frame_failed.take() {
                        if let Some(frame) = in_flight.take() {
                            frame.destroy();
                        }
                        if reason == FailureReason::BufferConstraints {
                            state.session_done = false;
                            state.shm_formats.clear();
                            while !state.session_done
                                && !state.session_stopped
                                && !STOP_REQUESTED.load(Ordering::Relaxed)
                            {
                                poll_wayland_or_signal(&mut queue, &mut state, sig_read_fd, 50)?;
                            }
                            if !state.session_stopped && !STOP_REQUESTED.load(Ordering::Relaxed) {
                                slot = allocate_ext_slot_preserving_format(
                                    &state,
                                    &shm,
                                    &qh,
                                    slot.format,
                                )?;
                            }
                        }
                    }
                }

                let now = Instant::now();
                if now >= next_tick {
                    if dirty {
                        on_frame(crop.2, crop.3, &frame_buf)?;
                        dirty = false;
                    }
                    advance_tick(&mut next_tick, now, interval);
                    if in_flight.is_none()
                        && !STOP_REQUESTED.load(Ordering::Relaxed)
                        && !state.session_stopped
                    {
                        in_flight = Some(issue_ext_frame(&mut state, &session, &slot, &qh));
                    }
                }
            }

            if let Some(frame) = in_flight.take() {
                frame.destroy();
            }
            Ok(())
        })();

        session.destroy();
        source.destroy();
        let _ = queue.flush();
        return res;
    }

    if let Some(wlr_mgr) = state.wlr_mgr.clone() {
        let needs_buffer_done = wlr_mgr.version() >= 3;
        let Some(mut slot) = capture_wlr_snapshot(
            &mut queue,
            &qh,
            &mut state,
            &shm,
            &output,
            &wlr_mgr,
            sig_read_fd,
            0,
            None,
        )?
        else {
            return Ok(());
        };
        let crop = compute_crop_rect(slot.width, slot.height, &monitor_geo, &geometry);
        let mut frame_buf = Vec::new();
        let mut scratch = Vec::new();
        extract_frame_bytes(
            &slot.mmap,
            slot.width,
            slot.height,
            slot.stride as usize,
            slot.format,
            wl_output::Transform::Normal,
            state.wlr_y_invert,
            false,
            crop,
            &mut frame_buf,
            &mut scratch,
        )?;
        on_frame(crop.2, crop.3, &frame_buf)?;

        let mut next_tick = Instant::now() + interval;
        let mut in_flight: Option<(ZwlrScreencopyFrameV1, bool)> = None;
        let mut dirty = false;

        while !STOP_REQUESTED.load(Ordering::Relaxed) {
            if in_flight.is_none() {
                state.reset_wlr_frame();
                in_flight = Some((wlr_mgr.capture_output(0, &output, &qh, ()), false));
            }
            let now = Instant::now();
            let wait_ms = next_tick
                .saturating_duration_since(now)
                .as_millis()
                .min(120) as i32;
            poll_wayland_or_signal(&mut queue, &mut state, sig_read_fd, wait_ms)?;

            if let Some((frame, copy_sent)) = in_flight.as_mut() {
                if state.wlr_frame_failed {
                    in_flight.take().expect("checked").0.destroy();
                } else if !*copy_sent && wlr_buffers_ready(&state, needs_buffer_done) {
                    if let Ok(cand) =
                        choose_wlr_candidate(&state.wlr_shm_candidates, Some(slot.format))
                    {
                        if !slot.matches(cand.width, cand.height, cand.stride, cand.format) {
                            slot = ShmSlot::allocate(
                                &shm,
                                &qh,
                                cand.width,
                                cand.height,
                                cand.stride,
                                cand.format,
                            )?;
                        }
                        frame.copy(&slot.buffer);
                        *copy_sent = true;
                    } else {
                        in_flight.take().expect("checked").0.destroy();
                    }
                } else if *copy_sent && state.wlr_frame_ready {
                    in_flight.take().expect("checked").0.destroy();
                    let (cx, cy, _, _) =
                        compute_crop_rect(slot.width, slot.height, &monitor_geo, &geometry);
                    let frame_crop = (
                        cx.min(slot.width.saturating_sub(crop.2)),
                        cy.min(slot.height.saturating_sub(crop.3)),
                        crop.2,
                        crop.3,
                    );
                    extract_frame_bytes(
                        &slot.mmap,
                        slot.width,
                        slot.height,
                        slot.stride as usize,
                        slot.format,
                        wl_output::Transform::Normal,
                        state.wlr_y_invert,
                        false,
                        frame_crop,
                        &mut frame_buf,
                        &mut scratch,
                    )?;
                    dirty = true;
                }
            }

            let now = Instant::now();
            if now >= next_tick {
                if dirty {
                    on_frame(crop.2, crop.3, &frame_buf)?;
                    dirty = false;
                }
                advance_tick(&mut next_tick, now, interval);
            }
        }
        if let Some((frame, _)) = in_flight.take() {
            frame.destroy();
        }
        return Ok(());
    }

    bail!("Compositor supports neither ext-image-copy-capture-v1 nor zwlr-screencopy-manager-v1")
}

fn resolve_monitor_geometry(opts: &RecordWorkerOptions) -> Result<Geometry> {
    if let Some(geo) = opts.monitor_geometry {
        return Ok(geo);
    }
    let monitors = crate::platform::compositor::query_all_monitors()?;
    monitors
        .into_iter()
        .find(|m| m.name == opts.monitor)
        .ok_or_else(|| anyhow::anyhow!("Monitor '{}' not found", opts.monitor))?
        .geometry()
}

struct OutputSlot {
    output: WlOutput,
    name: Option<String>,
}

#[derive(Clone, Copy)]
struct WlrShmCandidate {
    format: wl_shm::Format,
    width: u32,
    height: u32,
    stride: u32,
}

#[derive(Default)]
struct WaylandState {
    shm: Option<WlShm>,
    source_mgr: Option<ExtOutputImageCaptureSourceManagerV1>,
    capture_mgr: Option<ExtImageCopyCaptureManagerV1>,
    wlr_mgr: Option<ZwlrScreencopyManagerV1>,
    outputs: Vec<OutputSlot>,
    // ext-image-copy-capture state
    buffer_size: Option<(u32, u32)>,
    shm_formats: Vec<wl_shm::Format>,
    session_done: bool,
    session_stopped: bool,
    frame_transform: Option<wl_output::Transform>,
    frame_ready: bool,
    frame_failed: Option<FailureReason>,
    // wlr-screencopy state
    wlr_shm_candidates: Vec<WlrShmCandidate>,
    wlr_buffer_done: bool,
    wlr_y_invert: bool,
    wlr_frame_ready: bool,
    wlr_frame_failed: bool,
}

impl WaylandState {
    fn reset_ext_session(&mut self) {
        self.buffer_size = None;
        self.shm_formats.clear();
        self.session_done = false;
        self.session_stopped = false;
        self.reset_ext_frame();
    }

    fn reset_ext_frame(&mut self) {
        self.frame_transform = None;
        self.frame_ready = false;
        self.frame_failed = None;
    }

    fn reset_wlr_frame(&mut self) {
        self.wlr_shm_candidates.clear();
        self.wlr_buffer_done = false;
        self.wlr_y_invert = false;
        self.wlr_frame_ready = false;
        self.wlr_frame_failed = false;
    }
}

impl Dispatch<WlRegistry, ()> for WaylandState {
    fn event(
        state: &mut Self,
        registry: &WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = event
        {
            match interface.as_str() {
                "wl_shm" => {
                    state.shm = Some(registry.bind(name, version.min(1), qh, ()));
                }
                "ext_output_image_capture_source_manager_v1" => {
                    state.source_mgr = Some(registry.bind(name, version.min(1), qh, ()));
                }
                "ext_image_copy_capture_manager_v1" => {
                    state.capture_mgr = Some(registry.bind(name, version.min(1), qh, ()));
                }
                "zwlr_screencopy_manager_v1" => {
                    state.wlr_mgr = Some(registry.bind(name, version.min(3), qh, ()));
                }
                "wl_output" => {
                    let idx = state.outputs.len();
                    let output = registry.bind(name, version.min(4), qh, idx);
                    state.outputs.push(OutputSlot { output, name: None });
                }
                _ => {}
            }
        }
    }
}

impl Dispatch<WlOutput, usize> for WaylandState {
    fn event(
        state: &mut Self,
        _: &WlOutput,
        event: wl_output::Event,
        idx: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_output::Event::Name { name } = event
            && let Some(slot) = state.outputs.get_mut(*idx)
        {
            slot.name = Some(name);
        }
    }
}

impl Dispatch<ExtImageCopyCaptureSessionV1, ()> for WaylandState {
    fn event(
        state: &mut Self,
        _: &ExtImageCopyCaptureSessionV1,
        event: ext_image_copy_capture_session_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            ext_image_copy_capture_session_v1::Event::BufferSize { width, height } => {
                state.buffer_size = Some((width, height));
            }
            ext_image_copy_capture_session_v1::Event::ShmFormat {
                format: WEnum::Value(fmt),
            } => {
                state.shm_formats.push(fmt);
            }
            ext_image_copy_capture_session_v1::Event::Done => {
                state.session_done = true;
            }
            ext_image_copy_capture_session_v1::Event::Stopped => {
                state.session_stopped = true;
            }
            _ => {}
        }
    }
}

impl Dispatch<ExtImageCopyCaptureFrameV1, ()> for WaylandState {
    fn event(
        state: &mut Self,
        _: &ExtImageCopyCaptureFrameV1,
        event: ext_image_copy_capture_frame_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            ext_image_copy_capture_frame_v1::Event::Transform {
                transform: WEnum::Value(transform),
            } => {
                state.frame_transform = Some(transform);
            }
            ext_image_copy_capture_frame_v1::Event::Ready => {
                state.frame_ready = true;
            }
            ext_image_copy_capture_frame_v1::Event::Failed { reason } => {
                state.frame_failed = Some(match reason {
                    WEnum::Value(r) => r,
                    WEnum::Unknown(_) => FailureReason::Unknown,
                });
            }
            _ => {}
        }
    }
}

impl Dispatch<ZwlrScreencopyFrameV1, ()> for WaylandState {
    fn event(
        state: &mut Self,
        _: &ZwlrScreencopyFrameV1,
        event: zwlr_screencopy_frame_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwlr_screencopy_frame_v1::Event::Buffer {
                format: WEnum::Value(format),
                width,
                height,
                stride,
            } => {
                state.wlr_shm_candidates.push(WlrShmCandidate {
                    format,
                    width,
                    height,
                    stride,
                });
            }
            zwlr_screencopy_frame_v1::Event::BufferDone => {
                state.wlr_buffer_done = true;
            }
            zwlr_screencopy_frame_v1::Event::Flags {
                flags: WEnum::Value(f),
            } => {
                state.wlr_y_invert = f.contains(zwlr_screencopy_frame_v1::Flags::YInvert);
            }
            zwlr_screencopy_frame_v1::Event::Ready { .. } => {
                state.wlr_frame_ready = true;
            }
            zwlr_screencopy_frame_v1::Event::Failed => {
                state.wlr_frame_failed = true;
            }
            _ => {}
        }
    }
}

wayland_client::delegate_noop!(WaylandState: ignore WlShm);
wayland_client::delegate_noop!(WaylandState: ignore WlShmPool);
wayland_client::delegate_noop!(WaylandState: ignore WlBuffer);
wayland_client::delegate_noop!(WaylandState: ignore ExtOutputImageCaptureSourceManagerV1);
wayland_client::delegate_noop!(WaylandState: ignore ExtImageCopyCaptureManagerV1);
wayland_client::delegate_noop!(WaylandState: ignore ExtImageCaptureSourceV1);
wayland_client::delegate_noop!(WaylandState: ignore ZwlrScreencopyManagerV1);

struct ShmSlot {
    _file: File,
    mmap: MmapMut,
    pool: WlShmPool,
    buffer: WlBuffer,
    width: u32,
    height: u32,
    stride: u32,
    format: wl_shm::Format,
}

impl ShmSlot {
    fn allocate(
        shm: &WlShm,
        qh: &QueueHandle<WaylandState>,
        width: u32,
        height: u32,
        stride: u32,
        format: wl_shm::Format,
    ) -> Result<Self> {
        let byte_len = (stride as usize)
            .checked_mul(height as usize)
            .context("Capture buffer size overflow")?;
        let file = create_shm_file(byte_len)?;
        let mmap = unsafe { MmapMut::map_mut(&file)? };
        let pool = shm.create_pool(file.as_fd(), byte_len as i32, qh, ());
        let buffer = pool.create_buffer(
            0,
            width as i32,
            height as i32,
            stride as i32,
            format,
            qh,
            (),
        );
        Ok(Self {
            _file: file,
            mmap,
            pool,
            buffer,
            width,
            height,
            stride,
            format,
        })
    }

    fn matches(&self, width: u32, height: u32, stride: u32, format: wl_shm::Format) -> bool {
        self.width == width
            && self.height == height
            && self.stride == stride
            && self.format == format
    }
}

impl Drop for ShmSlot {
    fn drop(&mut self) {
        self.buffer.destroy();
        self.pool.destroy();
    }
}

#[allow(clippy::too_many_arguments)]
fn run_ext_capture(
    queue: &mut EventQueue<WaylandState>,
    qh: &QueueHandle<WaylandState>,
    state: &mut WaylandState,
    shm: &WlShm,
    output: &WlOutput,
    source_mgr: &ExtOutputImageCaptureSourceManagerV1,
    capture_mgr: &ExtImageCopyCaptureManagerV1,
    sig_read_fd: BorrowedFd<'_>,
    opts: &RecordWorkerOptions,
    monitor_geo: &Geometry,
) -> Result<()> {
    state.reset_ext_session();
    let capture_opt = if opts.no_cursor {
        ext_image_copy_capture_manager_v1::Options::empty()
    } else {
        ext_image_copy_capture_manager_v1::Options::PaintCursors
    };
    let source = source_mgr.create_source(output, qh, ());
    let session = capture_mgr.create_session(&source, capture_opt, qh, ());

    while !state.session_done && !state.session_stopped && !STOP_REQUESTED.load(Ordering::Relaxed) {
        poll_wayland_or_signal(queue, state, sig_read_fd, 200)?;
    }

    let res = (|| -> Result<()> {
        if STOP_REQUESTED.load(Ordering::Relaxed) || state.session_stopped {
            return Ok(());
        }

        let mut slot = allocate_ext_slot(state, shm, qh)?;
        let mut transform = wl_output::Transform::Normal;
        let wlr_mgr = state.wlr_mgr.clone();

        // Wait briefly for ext-image-copy-capture Frame 0. Compositors with damage tracking
        // (like Hyprland) pause ext_image_copy_capture until the next repaint, so on an idle
        // static screen grab Frame 0 via wlr-screencopy (`copy`) after 50ms so ffmpeg starts
        // immediately within StartedCapture's 400ms startup probe.
        let mut frame_buf = Vec::new();
        let mut scratch = Vec::new();
        let mut in_flight: Option<ExtImageCopyCaptureFrameV1> = None;
        let mut seeded_wlr: Option<(ShmSlot, bool)> = None;

        for _attempt in 0..3 {
            let frame = issue_ext_frame(state, &session, &slot, qh);
            let deadline = Instant::now() + Duration::from_millis(50);
            while !state.frame_ready
                && state.frame_failed.is_none()
                && !state.session_stopped
                && !STOP_REQUESTED.load(Ordering::Relaxed)
            {
                let remaining = if wlr_mgr.is_some() {
                    let rem = deadline.saturating_duration_since(Instant::now());
                    if rem.is_zero() {
                        break;
                    }
                    rem.as_millis().min(50) as i32
                } else {
                    200
                };
                poll_wayland_or_signal(queue, state, sig_read_fd, remaining)?;
            }

            if STOP_REQUESTED.load(Ordering::Relaxed) || state.session_stopped {
                frame.destroy();
                return Ok(());
            }
            if state.frame_ready {
                frame.destroy();
                transform = state
                    .frame_transform
                    .unwrap_or(wl_output::Transform::Normal);
                break;
            }
            if state.frame_failed == Some(FailureReason::BufferConstraints) {
                frame.destroy();
                state.session_done = false;
                state.shm_formats.clear();
                while !state.session_done
                    && !state.session_stopped
                    && !STOP_REQUESTED.load(Ordering::Relaxed)
                {
                    poll_wayland_or_signal(queue, state, sig_read_fd, 200)?;
                }
                if state.session_stopped || STOP_REQUESTED.load(Ordering::Relaxed) {
                    return Ok(());
                }
                slot = allocate_ext_slot(state, shm, qh)?;
                continue;
            }
            if let Some(reason) = state.frame_failed.take() {
                frame.destroy();
                bail!("Wayland frame capture failed: {:?}", reason);
            }

            // Static idle screen fallback: keep ext frame in flight for future updates while seeding
            // Frame 0 via wlr-screencopy.
            let mgr = wlr_mgr
                .as_ref()
                .context("Missing initial Wayland capture frame")?;
            let overlay_cursor = if opts.no_cursor { 0 } else { 1 };
            let Some(wlr_slot) = capture_wlr_snapshot(
                queue,
                qh,
                state,
                shm,
                output,
                mgr,
                sig_read_fd,
                overlay_cursor,
                Some(slot.format),
            )?
            else {
                frame.destroy();
                return Ok(());
            };
            in_flight = Some(frame);
            seeded_wlr = Some((wlr_slot, state.wlr_y_invert));
            break;
        }

        if !state.frame_ready && seeded_wlr.is_none() {
            if let Some(frame) = in_flight.take() {
                frame.destroy();
            }
            bail!("Failed to capture initial Wayland frame");
        }

        let is_gif = slate_ui::is_gif_format(&opts.format);
        let allow_direct = !is_gif
            && seeded_wlr
                .as_ref()
                .is_none_or(|(wlr_slot, y_inv)| !*y_inv && wlr_slot.format == slot.format)
            && direct_ffmpeg_pixel_format(slot.format, transform).is_some();
        let ffmpeg_pixfmt = if allow_direct {
            direct_ffmpeg_pixel_format(slot.format, transform).unwrap_or("rgba")
        } else {
            "rgba"
        };

        let (eff_w, eff_h) = match &seeded_wlr {
            Some((wlr_slot, _)) => (wlr_slot.width, wlr_slot.height),
            None => transformed_dims(slot.width, slot.height, transform),
        };
        let crop = compute_crop_rect(eff_w, eff_h, monitor_geo, &opts.geometry);

        match seeded_wlr {
            Some((wlr_slot, wlr_y_invert)) => {
                extract_frame_bytes(
                    &wlr_slot.mmap,
                    wlr_slot.width,
                    wlr_slot.height,
                    wlr_slot.stride as usize,
                    wlr_slot.format,
                    wl_output::Transform::Normal,
                    wlr_y_invert,
                    allow_direct,
                    crop,
                    &mut frame_buf,
                    &mut scratch,
                )?;
            }
            None => {
                extract_frame_bytes(
                    &slot.mmap,
                    slot.width,
                    slot.height,
                    slot.stride as usize,
                    slot.format,
                    transform,
                    false,
                    allow_direct,
                    crop,
                    &mut frame_buf,
                    &mut scratch,
                )?;
            }
        }

        let mut encoder = open_video_sink(opts, crop.2, crop.3, ffmpeg_pixfmt)?;
        maybe_write_poster(opts, &frame_buf, crop.2, crop.3, ffmpeg_pixfmt);
        let rec_start = Instant::now();
        if let Err(err) = encoder.push_frame(&frame_buf, crop.2, crop.3, Duration::ZERO) {
            if let Some(frame) = in_flight.take() {
                frame.destroy();
            }
            return Err(err);
        }

        let interval = frame_interval(opts.fps);
        let mut next_tick = Instant::now() + interval;
        if in_flight.is_none() {
            in_flight = Some(issue_ext_frame(state, &session, &slot, qh));
        }

        let loop_res: Result<()> = (|| {
            while !STOP_REQUESTED.load(Ordering::Relaxed) && !state.session_stopped {
                let now = Instant::now();
                let wait_ms = next_tick
                    .saturating_duration_since(now)
                    .as_millis()
                    .min(200) as i32;
                poll_wayland_or_signal(queue, state, sig_read_fd, wait_ms)?;

                if in_flight.is_some() {
                    if state.frame_ready {
                        if let Some(frame) = in_flight.take() {
                            frame.destroy();
                        }
                        let frame_tf = state.frame_transform.unwrap_or(transform);
                        let frame_crop =
                            if frame_tf == transform && slot.width == eff_w && slot.height == eff_h
                            {
                                crop
                            } else {
                                let (ew, eh) = transformed_dims(slot.width, slot.height, frame_tf);
                                let (cx, cy, _, _) =
                                    compute_crop_rect(ew, eh, monitor_geo, &opts.geometry);
                                (
                                    cx.min(ew.saturating_sub(crop.2)),
                                    cy.min(eh.saturating_sub(crop.3)),
                                    crop.2,
                                    crop.3,
                                )
                            };
                        extract_frame_bytes(
                            &slot.mmap,
                            slot.width,
                            slot.height,
                            slot.stride as usize,
                            slot.format,
                            frame_tf,
                            false,
                            allow_direct && frame_tf == transform,
                            frame_crop,
                            &mut frame_buf,
                            &mut scratch,
                        )?;
                    } else if let Some(reason) = state.frame_failed.take() {
                        if let Some(frame) = in_flight.take() {
                            frame.destroy();
                        }
                        if reason == FailureReason::BufferConstraints {
                            state.session_done = false;
                            state.shm_formats.clear();
                            while !state.session_done
                                && !state.session_stopped
                                && !STOP_REQUESTED.load(Ordering::Relaxed)
                            {
                                poll_wayland_or_signal(queue, state, sig_read_fd, 50)?;
                            }
                            if !state.session_stopped && !STOP_REQUESTED.load(Ordering::Relaxed) {
                                slot = allocate_ext_slot_preserving_format(
                                    state,
                                    shm,
                                    qh,
                                    slot.format,
                                )?;
                            }
                        }
                    }
                }

                let now = Instant::now();
                if now >= next_tick {
                    encoder.push_frame(
                        &frame_buf,
                        crop.2,
                        crop.3,
                        now.saturating_duration_since(rec_start),
                    )?;
                    advance_tick(&mut next_tick, now, interval);
                    if in_flight.is_none()
                        && !STOP_REQUESTED.load(Ordering::Relaxed)
                        && !state.session_stopped
                    {
                        in_flight = Some(issue_ext_frame(state, &session, &slot, qh));
                    }
                }
            }
            Ok(())
        })();

        if let Some(frame) = in_flight.take() {
            frame.destroy();
        }
        loop_res?;
        encoder.finish()
    })();

    session.destroy();
    source.destroy();
    let _ = queue.flush();
    res
}

#[allow(clippy::too_many_arguments)]
fn capture_wlr_snapshot(
    queue: &mut EventQueue<WaylandState>,
    qh: &QueueHandle<WaylandState>,
    state: &mut WaylandState,
    shm: &WlShm,
    output: &WlOutput,
    wlr_mgr: &ZwlrScreencopyManagerV1,
    sig_read_fd: BorrowedFd<'_>,
    overlay_cursor: i32,
    preferred_format: Option<wl_shm::Format>,
) -> Result<Option<ShmSlot>> {
    let needs_buffer_done = wlr_mgr.version() >= 3;
    state.reset_wlr_frame();
    let frame = wlr_mgr.capture_output(overlay_cursor, output, qh, ());
    while !wlr_buffers_ready(state, needs_buffer_done)
        && !state.wlr_frame_failed
        && !STOP_REQUESTED.load(Ordering::Relaxed)
    {
        poll_wayland_or_signal(queue, state, sig_read_fd, 200)?;
    }
    if STOP_REQUESTED.load(Ordering::Relaxed) {
        frame.destroy();
        return Ok(None);
    }
    if state.wlr_frame_failed {
        frame.destroy();
        bail!("wlr-screencopy failed to offer buffer formats");
    }

    let cand = choose_wlr_candidate(&state.wlr_shm_candidates, preferred_format)?;
    let slot = ShmSlot::allocate(shm, qh, cand.width, cand.height, cand.stride, cand.format)?;
    frame.copy(&slot.buffer);
    while !state.wlr_frame_ready
        && !state.wlr_frame_failed
        && !STOP_REQUESTED.load(Ordering::Relaxed)
    {
        poll_wayland_or_signal(queue, state, sig_read_fd, 200)?;
    }
    frame.destroy();
    if STOP_REQUESTED.load(Ordering::Relaxed) {
        return Ok(None);
    }
    if !state.wlr_frame_ready {
        bail!("wlr-screencopy failed to copy initial frame");
    }
    Ok(Some(slot))
}

#[allow(clippy::too_many_arguments)]
fn run_wlr_capture(
    queue: &mut EventQueue<WaylandState>,
    qh: &QueueHandle<WaylandState>,
    state: &mut WaylandState,
    shm: &WlShm,
    output: &WlOutput,
    wlr_mgr: &ZwlrScreencopyManagerV1,
    sig_read_fd: BorrowedFd<'_>,
    opts: &RecordWorkerOptions,
    monitor_geo: &Geometry,
) -> Result<()> {
    let overlay_cursor = if opts.no_cursor { 0 } else { 1 };
    let needs_buffer_done = wlr_mgr.version() >= 3;

    let Some(mut slot) = capture_wlr_snapshot(
        queue,
        qh,
        state,
        shm,
        output,
        wlr_mgr,
        sig_read_fd,
        overlay_cursor,
        None,
    )?
    else {
        return Ok(());
    };

    let is_gif = slate_ui::is_gif_format(&opts.format);
    let direct_fmt = if is_gif {
        None
    } else {
        direct_ffmpeg_pixel_format(slot.format, wl_output::Transform::Normal)
    };
    let ffmpeg_pixfmt = direct_fmt.unwrap_or("rgba");
    let crop = compute_crop_rect(slot.width, slot.height, monitor_geo, &opts.geometry);

    let mut frame_buf = Vec::new();
    let mut scratch = Vec::new();
    extract_frame_bytes(
        &slot.mmap,
        slot.width,
        slot.height,
        slot.stride as usize,
        slot.format,
        wl_output::Transform::Normal,
        state.wlr_y_invert,
        direct_fmt.is_some(),
        crop,
        &mut frame_buf,
        &mut scratch,
    )?;

    let mut encoder = open_video_sink(opts, crop.2, crop.3, ffmpeg_pixfmt)?;
    maybe_write_poster(opts, &frame_buf, crop.2, crop.3, ffmpeg_pixfmt);
    let rec_start = Instant::now();
    encoder.push_frame(&frame_buf, crop.2, crop.3, Duration::ZERO)?;

    let interval = frame_interval(opts.fps);
    let mut next_tick = Instant::now() + interval;
    let mut in_flight: Option<(ZwlrScreencopyFrameV1, bool)> = None; // (frame, copy_sent)

    while !STOP_REQUESTED.load(Ordering::Relaxed) {
        if in_flight.is_none() {
            state.reset_wlr_frame();
            in_flight = Some((
                wlr_mgr.capture_output(overlay_cursor, output, qh, ()),
                false,
            ));
        }

        let now = Instant::now();
        let wait_ms = next_tick
            .saturating_duration_since(now)
            .as_millis()
            .min(200) as i32;
        poll_wayland_or_signal(queue, state, sig_read_fd, wait_ms)?;

        if let Some((frame, copy_sent)) = in_flight.as_mut() {
            if state.wlr_frame_failed {
                let frame = in_flight.take().expect("checked").0;
                frame.destroy();
            } else if !*copy_sent && wlr_buffers_ready(state, needs_buffer_done) {
                if let Ok(cand) = choose_wlr_candidate(&state.wlr_shm_candidates, Some(slot.format))
                {
                    if !slot.matches(cand.width, cand.height, cand.stride, cand.format) {
                        slot = ShmSlot::allocate(
                            shm,
                            qh,
                            cand.width,
                            cand.height,
                            cand.stride,
                            cand.format,
                        )?;
                    }
                    frame.copy(&slot.buffer);
                    *copy_sent = true;
                } else {
                    let frame = in_flight.take().expect("checked").0;
                    frame.destroy();
                }
            } else if *copy_sent && state.wlr_frame_ready {
                let frame = in_flight.take().expect("checked").0;
                frame.destroy();
                let (cx, cy, _, _) =
                    compute_crop_rect(slot.width, slot.height, monitor_geo, &opts.geometry);
                let frame_crop = (
                    cx.min(slot.width.saturating_sub(crop.2)),
                    cy.min(slot.height.saturating_sub(crop.3)),
                    crop.2,
                    crop.3,
                );
                extract_frame_bytes(
                    &slot.mmap,
                    slot.width,
                    slot.height,
                    slot.stride as usize,
                    slot.format,
                    wl_output::Transform::Normal,
                    state.wlr_y_invert,
                    direct_fmt.is_some(),
                    frame_crop,
                    &mut frame_buf,
                    &mut scratch,
                )?;
            }
        }

        let now = Instant::now();
        if now >= next_tick {
            encoder.push_frame(
                &frame_buf,
                crop.2,
                crop.3,
                now.saturating_duration_since(rec_start),
            )?;
            advance_tick(&mut next_tick, now, interval);
        }
    }

    if let Some((frame, _)) = in_flight.take() {
        frame.destroy();
    }
    encoder.finish()
}

fn allocate_ext_slot(
    state: &WaylandState,
    shm: &WlShm,
    qh: &QueueHandle<WaylandState>,
) -> Result<ShmSlot> {
    allocate_ext_slot_inner(state, shm, qh, None)
}

fn allocate_ext_slot_preserving_format(
    state: &WaylandState,
    shm: &WlShm,
    qh: &QueueHandle<WaylandState>,
    preferred: wl_shm::Format,
) -> Result<ShmSlot> {
    allocate_ext_slot_inner(state, shm, qh, Some(preferred))
}

fn allocate_ext_slot_inner(
    state: &WaylandState,
    shm: &WlShm,
    qh: &QueueHandle<WaylandState>,
    preferred: Option<wl_shm::Format>,
) -> Result<ShmSlot> {
    let (width, height) = state
        .buffer_size
        .filter(|&(w, h)| w > 0 && h > 0)
        .context("Compositor reported empty capture buffer size")?;
    let format = preferred
        .filter(|fmt| state.shm_formats.contains(fmt))
        .or_else(|| choose_shm_format(&state.shm_formats))
        .context("No supported wl_shm capture format exposed by compositor")?;
    let stride = width.checked_mul(4).context("Capture stride overflow")?;
    ShmSlot::allocate(shm, qh, width, height, stride, format)
}

fn issue_ext_frame(
    state: &mut WaylandState,
    session: &ExtImageCopyCaptureSessionV1,
    slot: &ShmSlot,
    qh: &QueueHandle<WaylandState>,
) -> ExtImageCopyCaptureFrameV1 {
    state.reset_ext_frame();
    let frame = session.create_frame(qh, ());
    frame.attach_buffer(&slot.buffer);
    frame.damage_buffer(0, 0, slot.width as i32, slot.height as i32);
    frame.capture();
    frame
}

fn wlr_buffers_ready(state: &WaylandState, needs_buffer_done: bool) -> bool {
    if needs_buffer_done {
        state.wlr_buffer_done && !state.wlr_shm_candidates.is_empty()
    } else {
        !state.wlr_shm_candidates.is_empty()
    }
}

fn choose_wlr_candidate(
    candidates: &[WlrShmCandidate],
    preferred: Option<wl_shm::Format>,
) -> Result<WlrShmCandidate> {
    let formats: Vec<wl_shm::Format> = candidates.iter().map(|c| c.format).collect();
    let format = preferred
        .filter(|fmt| formats.contains(fmt))
        .or_else(|| choose_shm_format(&formats))
        .context("No supported wlr-screencopy wl_shm format")?;
    candidates
        .iter()
        .copied()
        .find(|c| c.format == format)
        .context("Missing chosen wlr-screencopy candidate")
}

fn poll_wayland_or_signal(
    queue: &mut EventQueue<WaylandState>,
    state: &mut WaylandState,
    sig_read_fd: BorrowedFd<'_>,
    timeout_ms: i32,
) -> Result<()> {
    queue.dispatch_pending(state)?;
    queue.flush()?;
    if STOP_REQUESTED.load(Ordering::Relaxed) {
        return Ok(());
    }
    if let Some(guard) = queue.prepare_read() {
        let mut fds = [
            libc::pollfd {
                fd: guard.connection_fd().as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: sig_read_fd.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
        ];
        let rc = unsafe {
            libc::poll(
                fds.as_mut_ptr(),
                fds.len() as libc::nfds_t,
                timeout_ms.max(0),
            )
        };
        if rc < 0 {
            let err = std::io::Error::last_os_error();
            drop(guard);
            if err.kind() != ErrorKind::Interrupted {
                return Err(err.into());
            }
        } else {
            if fds[0].revents & (libc::POLLIN | libc::POLLERR | libc::POLLHUP) != 0 {
                match guard.read() {
                    Ok(_) => {}
                    Err(WaylandError::Io(e)) if e.kind() == ErrorKind::WouldBlock => {}
                    Err(err) => return Err(err.into()),
                }
            } else {
                drop(guard);
            }
            if fds[1].revents & libc::POLLIN != 0 {
                let mut drain = [0u8; 32];
                unsafe {
                    libc::read(
                        sig_read_fd.as_raw_fd(),
                        drain.as_mut_ptr().cast(),
                        drain.len(),
                    );
                }
            }
        }
    }
    queue.dispatch_pending(state)?;
    Ok(())
}

fn frame_interval(fps: u32) -> Duration {
    Duration::from_secs_f64(1.0 / f64::from(fps.clamp(1, 240)))
}

fn advance_tick(next_tick: &mut Instant, now: Instant, interval: Duration) {
    *next_tick += interval;
    // Prevent catch-up frame storms if the system paused >3 frame periods.
    if now.saturating_duration_since(*next_tick) > interval.saturating_mul(3) {
        *next_tick = now + interval;
    }
}

fn open_video_sink(
    opts: &RecordWorkerOptions,
    width: u32,
    height: u32,
    pixfmt: &str,
) -> Result<Box<dyn super::sink::VideoSink>> {
    if slate_ui::is_gif_format(&opts.format) {
        Ok(Box::new(super::sink::GifSink::new(
            &opts.output,
            &opts.quality,
        )?))
    } else {
        Ok(Box::new(super::libav_sink::LibavSink::new(
            super::libav_sink::LibavOptions {
                output: &opts.output,
                width,
                height,
                pixfmt,
                fps: opts.fps.clamp(1, 240),
                bitrate_spec: &opts.bitrate,
                hw: opts.hw,
                audio: opts.audio,
                debug: opts.debug,
            },
        )?))
    }
}

fn maybe_write_poster(
    opts: &RecordWorkerOptions,
    frame_buf: &[u8],
    width: u32,
    height: u32,
    pixfmt: &str,
) {
    let Some(poster_path) = opts.poster.as_deref() else {
        return;
    };
    if let Some(rgba) = super::sink::raw_frame_to_rgba(frame_buf, width, height, pixfmt) {
        super::sink::write_video_poster(poster_path, &rgba, width, height);
    }
}

pub(crate) fn pick_vaapi_render_device() -> Result<PathBuf> {
    let mut devices: Vec<PathBuf> = fs::read_dir("/dev/dri")
        .context("Failed to list /dev/dri for VAAPI devices")?
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|path| {
            path.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|name| name.starts_with("renderD"))
        })
        .collect();
    devices.sort();
    // Prefer Intel/AMD VAAPI-capable render nodes over NVIDIA (0x10de) on dual-GPU laptops.
    if let Some(preferred) = devices.iter().find(|path| {
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            return false;
        };
        let vendor =
            fs::read_to_string(format!("/sys/class/drm/{name}/device/vendor")).unwrap_or_default();
        !vendor.trim().eq_ignore_ascii_case("0x10de")
    }) {
        return Ok(preferred.clone());
    }
    devices
        .into_iter()
        .next()
        .context("No /dev/dri/renderD* device found for VAAPI encoding")
}

/// Maps `wl_shm` + output transform to a zero-conversion `ffmpeg` rawvideo `-pixel_format`
/// when row bytes can be fed straight from SHM without per-pixel channel swizzling.
pub(crate) fn direct_ffmpeg_pixel_format(
    format: wl_shm::Format,
    transform: wl_output::Transform,
) -> Option<&'static str> {
    if transform != wl_output::Transform::Normal {
        return None;
    }
    match format {
        wl_shm::Format::Argb8888 | wl_shm::Format::Xrgb8888 => Some("bgr0"),
        wl_shm::Format::Abgr8888 | wl_shm::Format::Xbgr8888 => Some("rgb0"),
        _ => None,
    }
}

pub(crate) fn transformed_dims(w: u32, h: u32, transform: wl_output::Transform) -> (u32, u32) {
    match transform {
        wl_output::Transform::_90
        | wl_output::Transform::_270
        | wl_output::Transform::Flipped90
        | wl_output::Transform::Flipped270 => (h, w),
        _ => (w, h),
    }
}

/// Maps selection rectangle in global compositor-logical coords into clamped buffer pixels
/// matching `crop_rect_in_pixels` scaling inside `slate-editor`.
pub(crate) fn compute_crop_rect(
    frame_w: u32,
    frame_h: u32,
    monitor_geo: &Geometry,
    sel: &Geometry,
) -> (u32, u32, u32, u32) {
    let fw = frame_w.max(1);
    let fh = frame_h.max(1);
    let mw = monitor_geo.width.max(1);
    let mh = monitor_geo.height.max(1);

    let lx0 = sel.x.max(monitor_geo.x) - monitor_geo.x;
    let ly0 = sel.y.max(monitor_geo.y) - monitor_geo.y;
    let lx1 =
        (sel.x + sel.width).clamp(monitor_geo.x + lx0 + 1, monitor_geo.x + mw) - monitor_geo.x;
    let ly1 =
        (sel.y + sel.height).clamp(monitor_geo.y + ly0 + 1, monitor_geo.y + mh) - monitor_geo.y;

    let scale_x = fw as f64 / mw as f64;
    let scale_y = fh as f64 / mh as f64;

    let px_x = (lx0 as f64 * scale_x).round().clamp(0.0, (fw - 1) as f64) as u32;
    let px_y = (ly0 as f64 * scale_y).round().clamp(0.0, (fh - 1) as f64) as u32;
    let px_w = ((lx1 - lx0) as f64 * scale_x).round().max(1.0) as u32;
    let px_h = ((ly1 - ly0) as f64 * scale_y).round().max(1.0) as u32;
    let cw = px_w.min(fw.saturating_sub(px_x)).max(1);
    let ch = px_h.min(fh.saturating_sub(px_y)).max(1);
    (px_x, px_y, cw, ch)
}

#[allow(clippy::too_many_arguments)]
fn extract_frame_bytes(
    src: &[u8],
    raw_w: u32,
    raw_h: u32,
    raw_stride: usize,
    format: wl_shm::Format,
    transform: wl_output::Transform,
    y_invert: bool,
    direct_copy: bool,
    crop: (u32, u32, u32, u32),
    out: &mut Vec<u8>,
    scratch: &mut Vec<u8>,
) -> Result<()> {
    let (cx, cy, cw, ch) = crop;
    if transform == wl_output::Transform::Normal {
        copy_or_convert_cropped_rows(
            src,
            raw_h,
            raw_stride,
            format,
            y_invert,
            direct_copy,
            cx,
            cy,
            cw,
            ch,
            out,
        );
        return Ok(());
    }

    // Slow path only for rotated outputs: pack unpadded RGBA, apply output transform, then crop.
    let expected_tight = (raw_w as usize) * 4;
    let rgba_full = if raw_stride == expected_tight && !y_invert {
        shm_bytes_to_rgba(src, format)?
    } else {
        copy_or_convert_cropped_rows(
            src, raw_h, raw_stride, format, y_invert, false, 0, 0, raw_w, raw_h, scratch,
        );
        std::mem::take(scratch)
    };
    let (transformed, tw, th) = grim_rs::apply_image_transform(
        &rgba_full,
        raw_w,
        raw_h,
        grim_rs::OutputTransform::from(transform),
    );
    if rgba_full.capacity() > 0 && scratch.capacity() == 0 {
        *scratch = rgba_full;
    }
    copy_or_convert_cropped_rows(
        &transformed,
        th,
        (tw as usize) * 4,
        wl_shm::Format::Abgr8888,
        false,
        true,
        cx,
        cy,
        cw,
        ch,
        out,
    );
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn copy_or_convert_cropped_rows(
    src: &[u8],
    src_height: u32,
    src_stride: usize,
    format: wl_shm::Format,
    y_invert: bool,
    direct_copy: bool,
    cx: u32,
    cy: u32,
    cw: u32,
    ch: u32,
    dst: &mut Vec<u8>,
) {
    let row_bytes = (cw as usize) * 4;
    dst.resize(row_bytes * (ch as usize), 0);
    let x_off = (cx as usize) * 4;

    for row in 0..(ch as usize) {
        let logical_y = cy as usize + row;
        let shm_y = if y_invert {
            (src_height as usize)
                .saturating_sub(1)
                .saturating_sub(logical_y)
        } else {
            logical_y
        };
        let s_start = shm_y * src_stride + x_off;
        let s_end = s_start + row_bytes;
        let d_start = row * row_bytes;
        let d_end = d_start + row_bytes;
        if direct_copy {
            dst[d_start..d_end].copy_from_slice(&src[s_start..s_end]);
        } else {
            convert_shm_chunk(&src[s_start..s_end], &mut dst[d_start..d_end], format);
        }
    }
}

/// Resolves the default PulseAudio/PipeWire desktop monitor source for system audio capture.
pub(crate) fn default_desktop_audio_source() -> String {
    Command::new("pactl")
        .arg("get-default-sink")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
        .map(|sink| format!("{sink}.monitor"))
        .unwrap_or_else(|| "default".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compute_crop_rect_handles_fractional_hidpi_and_negative_monitor_origins() {
        let mon = Geometry::new(-2560, 0, 2560, 1440).unwrap();
        let sel = Geometry::new(-1560, 200, 501, 301).unwrap();
        // 3840x2160 = 1.5x physical buffer on a -2560..0 logical monitor.
        let (x, y, w, h) = compute_crop_rect(3840, 2160, &mon, &sel);
        assert_eq!((x, y, w, h), (1500, 300, 752, 452));

        // Clamps within buffer bounds if selection touches far edge.
        let edge_sel = Geometry::new(-100, 1400, 200, 200).unwrap();
        let (ex, ey, ew, eh) = compute_crop_rect(3840, 2160, &mon, &edge_sel);
        assert!(ex + ew <= 3840 && ey + eh <= 2160);
    }

    #[test]
    fn direct_ffmpeg_pixel_format_matches_unrotated_8bit_shm_layouts() {
        assert_eq!(
            direct_ffmpeg_pixel_format(wl_shm::Format::Xrgb8888, wl_output::Transform::Normal),
            Some("bgr0")
        );
        assert_eq!(
            direct_ffmpeg_pixel_format(wl_shm::Format::Abgr8888, wl_output::Transform::Normal),
            Some("rgb0")
        );
        assert_eq!(
            direct_ffmpeg_pixel_format(wl_shm::Format::Xrgb8888, wl_output::Transform::_90),
            None
        );
        assert_eq!(
            direct_ffmpeg_pixel_format(wl_shm::Format::Xrgb2101010, wl_output::Transform::Normal),
            None
        );
    }

    #[test]
    fn copy_or_convert_cropped_rows_handles_padding_stride_and_y_invert() {
        // 4x3 image with 20-byte stride (4 extra padding bytes per row).
        // Mark pixel (x, y) as [x, y, 0, 255].
        let mut src = vec![0u8; 20 * 3];
        for y in 0..3u8 {
            for x in 0..4u8 {
                let off = y as usize * 20 + x as usize * 4;
                src[off..off + 4].copy_from_slice(&[x, y, 0, 255]);
            }
        }
        let mut out = Vec::new();
        copy_or_convert_cropped_rows(
            &src,
            3,
            20,
            wl_shm::Format::Abgr8888,
            false,
            true,
            1,
            1,
            2,
            2,
            &mut out,
        );
        assert_eq!(
            out,
            vec![1, 1, 0, 255, 2, 1, 0, 255, 1, 2, 0, 255, 2, 2, 0, 255]
        );

        copy_or_convert_cropped_rows(
            &src,
            3,
            20,
            wl_shm::Format::Argb8888,
            true,
            false,
            1,
            0,
            1,
            2,
            &mut out,
        );
        // Argb8888 [B, G, R, A] -> RGBA [R, G, B, A]; y_invert swaps row 0 <-> row 2.
        assert_eq!(out, vec![0, 2, 1, 255, 0, 1, 1, 255]);
    }
}
