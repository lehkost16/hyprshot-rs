//! Native Wayland click-through keystroke & mouse overlay for screen recording.
//!
//! Uses the standard Wayland `ext-image-copy-capture-v1` cursor session protocol
//! (`ext_image_copy_capture_cursor_session_v1`) for compositor-agnostic, event-driven
//! cursor coordinates across mice, touchpads, and tablets, paired with Linux `evdev`
//! (`/dev/input/event*`) for global keystrokes and click ripples. Renders onto a
//! click-through `zwlr_layer_shell_v1` surface inside the recording region.

use anyhow::{Context, Result};
use slate_capture::{InputOverlayFrame, render_input_overlay_frame};
use std::fs::{self, File};
use std::os::fd::{AsRawFd, BorrowedFd, FromRawFd, OwnedFd};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use wayland_client::protocol::{
    wl_buffer::WlBuffer,
    wl_compositor::WlCompositor,
    wl_output::WlOutput,
    wl_pointer::WlPointer,
    wl_region::WlRegion,
    wl_registry::WlRegistry,
    wl_seat::{self, Capability, WlSeat},
    wl_shm::{self, WlShm},
    wl_shm_pool::WlShmPool,
    wl_surface::WlSurface,
};
use wayland_client::{Connection, Dispatch, QueueHandle, WEnum};
use wayland_protocols::ext::{
    image_capture_source::v1::client::{
        ext_image_capture_source_v1::ExtImageCaptureSourceV1,
        ext_output_image_capture_source_manager_v1::ExtOutputImageCaptureSourceManagerV1,
    },
    image_copy_capture::v1::client::{
        ext_image_copy_capture_cursor_session_v1::{self, ExtImageCopyCaptureCursorSessionV1},
        ext_image_copy_capture_manager_v1::ExtImageCopyCaptureManagerV1,
    },
};
use wayland_protocols::wp::viewporter::client::{
    wp_viewport::WpViewport, wp_viewporter::WpViewporter,
};
use wayland_protocols::xdg::xdg_output::zv1::client::{
    zxdg_output_manager_v1::ZxdgOutputManagerV1,
    zxdg_output_v1::{self, ZxdgOutputV1},
};
use wayland_protocols_wlr::layer_shell::v1::client::{
    zwlr_layer_shell_v1::{Layer, ZwlrLayerShellV1},
    zwlr_layer_surface_v1::{Anchor, KeyboardInteractivity, ZwlrLayerSurfaceV1},
};

pub use super::input_tracker::InputOverlayOptions;
use super::input_tracker::{
    BTN_LEFT, BTN_MIDDLE, BTN_RIGHT, BTN_TOUCH, EV_KEY, InputSignal, InputStateTracker, KEY_A,
    KEY_ENTER, KEY_SPACE,
};

static SHUTDOWN_REQUESTED: AtomicBool = AtomicBool::new(false);

extern "C" fn handle_shutdown_signal(_: libc::c_int) {
    SHUTDOWN_REQUESTED.store(true, Ordering::SeqCst);
}

fn install_signal_handlers() {
    SHUTDOWN_REQUESTED.store(false, Ordering::SeqCst);
    unsafe {
        let mut sa: libc::sigaction = std::mem::zeroed();
        sa.sa_sigaction = handle_shutdown_signal as *const () as usize;
        // Omit SA_RESTART so poll(2) wakes immediately on SIGTERM/SIGINT.
        sa.sa_flags = 0;
        libc::sigemptyset(&mut sa.sa_mask);
        libc::sigaction(libc::SIGTERM, &sa, std::ptr::null_mut());
        libc::sigaction(libc::SIGINT, &sa, std::ptr::null_mut());
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct LinuxInputEvent {
    tv_sec: libc::time_t,
    tv_usec: libc::suseconds_t,
    type_: u16,
    code: u16,
    value: i32,
}

fn eviocgbit(ev: u16, len: usize) -> libc::Ioctl {
    ((2u64 << 30) | ((len as u64) << 16) | ((b'E' as u64) << 8) | (0x20u64 + ev as u64))
        as libc::Ioctl
}

fn test_bit(bits: &[u8], bit: usize) -> bool {
    let idx = bit / 8;
    let mask = 1u8 << (bit % 8);
    bits.get(idx).is_some_and(|b| (b & mask) != 0)
}

fn open_evdev_device(path: &std::path::Path) -> Option<OwnedFd> {
    let c_path = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()).ok()?;
    let fd = unsafe {
        libc::open(
            c_path.as_ptr(),
            libc::O_RDONLY | libc::O_NONBLOCK | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return None;
    }
    let owned = unsafe { OwnedFd::from_raw_fd(fd) };

    let mut ev_bits = [0u8; 8];
    let rc = unsafe {
        libc::ioctl(
            owned.as_raw_fd(),
            eviocgbit(0, ev_bits.len()),
            ev_bits.as_mut_ptr(),
        )
    };
    if rc < 0 || !test_bit(&ev_bits, EV_KEY as usize) {
        return None;
    }

    let mut key_bits = [0u8; 96];
    let rc = unsafe {
        libc::ioctl(
            owned.as_raw_fd(),
            eviocgbit(EV_KEY, key_bits.len()),
            key_bits.as_mut_ptr(),
        )
    };
    if rc < 0 {
        return None;
    }

    let has_keyboard = test_bit(&key_bits, KEY_A as usize)
        || (test_bit(&key_bits, KEY_ENTER as usize) && test_bit(&key_bits, KEY_SPACE as usize));
    let has_mouse = test_bit(&key_bits, BTN_LEFT as usize)
        || test_bit(&key_bits, BTN_RIGHT as usize)
        || test_bit(&key_bits, BTN_MIDDLE as usize)
        || test_bit(&key_bits, BTN_TOUCH as usize);
    if has_keyboard || has_mouse {
        Some(owned)
    } else {
        None
    }
}

fn scan_input_devices() -> Vec<(PathBuf, OwnedFd)> {
    let Ok(entries) = fs::read_dir("/dev/input") else {
        return Vec::new();
    };
    let mut paths: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|s| s.to_str())
                .is_some_and(|name| name.starts_with("event"))
        })
        .collect();
    paths.sort();

    let mut out = Vec::new();
    for path in paths {
        if let Some(fd) = open_evdev_device(&path) {
            out.push((path, fd));
        }
    }
    out
}

/// Checks whether the current user can open at least one keyboard/pointer `/dev/input/event*`
/// device without elevated privileges.
pub fn is_evdev_readable() -> bool {
    !scan_input_devices().is_empty()
}

#[derive(Debug)]
struct OutputKey(usize);

struct OutputEntry {
    output: WlOutput,
    name: Option<String>,
    scale: i32,
    logical_size: Option<(i32, i32)>,
}

struct WaylandState {
    compositor: Option<WlCompositor>,
    shm: Option<WlShm>,
    layer_shell: Option<ZwlrLayerShellV1>,
    viewporter: Option<WpViewporter>,
    xdg_output_mgr: Option<ZxdgOutputManagerV1>,
    seat: Option<WlSeat>,
    pointer: Option<WlPointer>,
    source_mgr: Option<ExtOutputImageCaptureSourceManagerV1>,
    capture_mgr: Option<ExtImageCopyCaptureManagerV1>,
    outputs: Vec<OutputEntry>,
    configured: bool,
    closed: bool,
    cursor_on_output: bool,
    cursor_left: bool,
    /// Cursor positions received from `ext_image_copy_capture_cursor_session_v1`
    /// since the last event-loop drain.
    pending_cursor_positions: Vec<(i32, i32)>,
    debug: bool,
}

impl Dispatch<WlRegistry, ()> for WaylandState {
    fn event(
        state: &mut Self,
        registry: &WlRegistry,
        event: wayland_client::protocol::wl_registry::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wayland_client::protocol::wl_registry::Event::Global {
            name,
            interface,
            version,
        } = event
        {
            match interface.as_str() {
                "wl_compositor" => {
                    state.compositor = Some(registry.bind(name, version.min(5), qh, ()));
                }
                "wl_shm" => {
                    state.shm = Some(registry.bind(name, version.min(1), qh, ()));
                }
                "zwlr_layer_shell_v1" => {
                    state.layer_shell = Some(registry.bind(name, version.min(4), qh, ()));
                }
                "wp_viewporter" => {
                    state.viewporter = Some(registry.bind(name, version.min(1), qh, ()));
                }
                "zxdg_output_manager_v1" => {
                    state.xdg_output_mgr = Some(registry.bind(name, version.min(3), qh, ()));
                }
                "wl_seat" if state.seat.is_none() => {
                    state.seat = Some(registry.bind(name, version.min(7), qh, ()));
                }
                "ext_output_image_capture_source_manager_v1" => {
                    state.source_mgr = Some(registry.bind(name, version.min(1), qh, ()));
                }
                "ext_image_copy_capture_manager_v1" => {
                    state.capture_mgr = Some(registry.bind(name, version.min(1), qh, ()));
                }
                "wl_output" => {
                    let idx = state.outputs.len();
                    let output =
                        registry.bind::<WlOutput, _, _>(name, version.min(4), qh, OutputKey(idx));
                    state.outputs.push(OutputEntry {
                        output,
                        name: None,
                        scale: 1,
                        logical_size: None,
                    });
                }
                _ => {}
            }
        }
    }
}

impl Dispatch<WlSeat, ()> for WaylandState {
    fn event(
        state: &mut Self,
        seat: &WlSeat,
        event: wl_seat::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_seat::Event::Capabilities {
            capabilities: WEnum::Value(caps),
        } = event
            && caps.contains(Capability::Pointer)
            && state.pointer.is_none()
        {
            state.pointer = Some(seat.get_pointer(qh, ()));
        }
    }
}

impl Dispatch<ExtImageCopyCaptureCursorSessionV1, ()> for WaylandState {
    fn event(
        state: &mut Self,
        _: &ExtImageCopyCaptureCursorSessionV1,
        event: ext_image_copy_capture_cursor_session_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            ext_image_copy_capture_cursor_session_v1::Event::Enter => {
                state.cursor_on_output = true;
                if state.debug {
                    eprintln!("input-overlay: cursor-session enter");
                }
            }
            ext_image_copy_capture_cursor_session_v1::Event::Leave => {
                state.cursor_on_output = false;
                state.cursor_left = true;
                if state.debug {
                    eprintln!("input-overlay: cursor-session leave");
                }
            }
            ext_image_copy_capture_cursor_session_v1::Event::Position { x, y } => {
                state.cursor_on_output = true;
                state.cursor_left = false;
                state.pending_cursor_positions.push((x, y));
                if state.debug {
                    eprintln!("input-overlay: cursor-session pos=({x},{y})");
                }
            }
            ext_image_copy_capture_cursor_session_v1::Event::Hotspot { .. } => {}
            _ => {}
        }
    }
}

impl Dispatch<WlOutput, OutputKey> for WaylandState {
    fn event(
        state: &mut Self,
        _: &WlOutput,
        event: wayland_client::protocol::wl_output::Event,
        data: &OutputKey,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let Some(entry) = state.outputs.get_mut(data.0) {
            match event {
                wayland_client::protocol::wl_output::Event::Scale { factor } => {
                    entry.scale = factor.max(1);
                }
                wayland_client::protocol::wl_output::Event::Name { name } => {
                    entry.name = Some(name);
                }
                _ => {}
            }
        }
    }
}

impl Dispatch<ZwlrLayerSurfaceV1, ()> for WaylandState {
    fn event(
        state: &mut Self,
        surface: &ZwlrLayerSurfaceV1,
        event: wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_surface_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_surface_v1::Event::Configure {
                serial,
                ..
            } => {
                surface.ack_configure(serial);
                state.configured = true;
            }
            wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_surface_v1::Event::Closed => {
                state.closed = true;
            }
            _ => {}
        }
    }
}

impl Dispatch<ZxdgOutputV1, OutputKey> for WaylandState {
    fn event(
        state: &mut Self,
        _: &ZxdgOutputV1,
        event: zxdg_output_v1::Event,
        data: &OutputKey,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let Some(entry) = state.outputs.get_mut(data.0) {
            match event {
                zxdg_output_v1::Event::LogicalSize { width, height } if width > 0 && height > 0 => {
                    entry.logical_size = Some((width, height));
                }
                zxdg_output_v1::Event::Name { name } if entry.name.is_none() => {
                    entry.name = Some(name);
                }
                _ => {}
            }
        }
    }
}

wayland_client::delegate_noop!(WaylandState: ignore WlCompositor);
wayland_client::delegate_noop!(WaylandState: ignore WlShm);
wayland_client::delegate_noop!(WaylandState: ignore WlShmPool);
wayland_client::delegate_noop!(WaylandState: ignore WlSurface);
wayland_client::delegate_noop!(WaylandState: ignore WlBuffer);
wayland_client::delegate_noop!(WaylandState: ignore WlRegion);
wayland_client::delegate_noop!(WaylandState: ignore WlPointer);
wayland_client::delegate_noop!(WaylandState: ignore ZwlrLayerShellV1);
wayland_client::delegate_noop!(WaylandState: ignore WpViewporter);
wayland_client::delegate_noop!(WaylandState: ignore WpViewport);
wayland_client::delegate_noop!(WaylandState: ignore ZxdgOutputManagerV1);
wayland_client::delegate_noop!(WaylandState: ignore ExtOutputImageCaptureSourceManagerV1);
wayland_client::delegate_noop!(WaylandState: ignore ExtImageCaptureSourceV1);
wayland_client::delegate_noop!(WaylandState: ignore ExtImageCopyCaptureManagerV1);

struct ShmSlot {
    buffer: WlBuffer,
    _file: File,
    mmap: memmap2::MmapMut,
}

fn create_shm_slot(
    shm: &WlShm,
    qh: &QueueHandle<WaylandState>,
    width: i32,
    height: i32,
) -> Result<ShmSlot> {
    let stride = width * 4;
    let size = (stride * height) as usize;
    let file = crate::platform::screen_capture::create_shm_file(size)
        .context("Failed to create memfd shm for input overlay")?;
    let mmap = unsafe { memmap2::MmapMut::map_mut(&file).context("Failed to map input shm")? };
    let pool = shm.create_pool(
        unsafe { BorrowedFd::borrow_raw(file.as_raw_fd()) },
        size as i32,
        qh,
        (),
    );
    let buffer = pool.create_buffer(0, width, height, stride, wl_shm::Format::Argb8888, qh, ());
    pool.destroy();
    Ok(ShmSlot {
        buffer,
        _file: file,
        mmap,
    })
}

/// Maps `ext_image_copy_capture_cursor_session_v1::position` coordinates into
/// recording-selection local logical coordinates.
///
/// The Wayland spec defines `position` in transformed buffer pixels (`divisor = scale`),
/// while some compositor versions currently emit output-local logical pixels (`divisor = 1.0`);
/// if a coordinate ever exceeds the output's logical size, the mapper auto-upgrades to `scale`.
struct CursorCoordMapper {
    divisor: f32,
    effective_scale: f32,
    output_logical_size: Option<(i32, i32)>,
    margin_left: f32,
    margin_top: f32,
}

impl CursorCoordMapper {
    fn new(
        effective_scale: f32,
        output_logical_size: Option<(i32, i32)>,
        margin_left: i32,
        margin_top: i32,
        starts_logical: bool,
    ) -> Self {
        let scale = effective_scale.clamp(1.0, 4.0);
        Self {
            divisor: if starts_logical { 1.0 } else { scale },
            effective_scale: scale,
            output_logical_size,
            margin_left: margin_left as f32,
            margin_top: margin_top as f32,
        }
    }

    fn map(&mut self, x: i32, y: i32) -> (f32, f32) {
        if self.divisor <= 1.01
            && self.effective_scale > 1.01
            && let Some((ow, oh)) = self.output_logical_size
            && (x > ow + 4 || y > oh + 4)
        {
            self.divisor = self.effective_scale;
        }
        (
            (x as f32) / self.divisor - self.margin_left,
            (y as f32) / self.divisor - self.margin_top,
        )
    }
}

pub fn run_input_overlay(options: InputOverlayOptions) -> Result<()> {
    install_signal_handlers();

    let mut devices = scan_input_devices();

    let conn = Connection::connect_to_env().context("Failed to connect to Wayland")?;
    let mut event_queue = conn.new_event_queue();
    let qh = event_queue.handle();
    let _registry = conn.display().get_registry(&qh, ());

    let mut state = WaylandState {
        compositor: None,
        shm: None,
        layer_shell: None,
        viewporter: None,
        xdg_output_mgr: None,
        seat: None,
        pointer: None,
        source_mgr: None,
        capture_mgr: None,
        outputs: Vec::new(),
        configured: false,
        closed: false,
        cursor_on_output: false,
        cursor_left: false,
        pending_cursor_positions: Vec::new(),
        debug: options.debug,
    };
    event_queue.roundtrip(&mut state)?;
    // Query `zxdg_output_v1` logical sizes in the same second roundtrip that delivers `wl_output::name`
    // and `wl_seat::capabilities`.
    let _xdg_outputs: Vec<ZxdgOutputV1> = state
        .xdg_output_mgr
        .as_ref()
        .map(|mgr| {
            state
                .outputs
                .iter()
                .enumerate()
                .map(|(idx, o)| mgr.get_xdg_output(&o.output, &qh, OutputKey(idx)))
                .collect()
        })
        .unwrap_or_default();
    event_queue.roundtrip(&mut state)?;

    let compositor = state
        .compositor
        .clone()
        .context("wl_compositor not available")?;
    let shm = state.shm.clone().context("wl_shm not available")?;
    let layer_shell = state
        .layer_shell
        .clone()
        .context("zwlr_layer_shell_v1 not available")?;

    let (output_wl, output_scale_int, output_logical_size) = state
        .outputs
        .iter()
        .find(|o| o.name.as_deref() == Some(options.monitor.as_str()))
        .or_else(|| state.outputs.first())
        .map(|o| (o.output.clone(), o.scale.max(1), o.logical_size))
        .context("No Wayland outputs found")?;

    // Standard Wayland `ext-image-copy-capture-v1` cursor session: compositor-agnostic,
    // event-driven cursor coordinates across mice, touchpads, and tablets without IPC polling.
    let (_cursor_source, _cursor_session) = match (
        state.source_mgr.as_ref(),
        state.capture_mgr.as_ref(),
        state.pointer.as_ref(),
    ) {
        (Some(source_mgr), Some(capture_mgr), Some(pointer)) => {
            let source = source_mgr.create_source(&output_wl, &qh, ());
            let session = capture_mgr.create_pointer_cursor_session(&source, pointer, &qh, ());
            (Some(source), Some(session))
        }
        _ => (None, None),
    };
    let has_wayland_cursor_session = _cursor_session.is_some();

    if devices.is_empty() && !has_wayland_cursor_session {
        anyhow::bail!(
            "无法读取 /dev/input/event* 设备且合成器不支持 ext-image-copy-capture-v1 光标协议（请确认用户已在 input 组中）"
        );
    }

    // Cover the entire recording selection so pointer trails & click ripples render at exact cursor positions
    // while the keyboard-only capsule remains docked at the bottom.
    let margin_left = (options.x - options.output_x).max(0);
    let margin_top = (options.y - options.output_y).max(0);
    let logical_w = options.w.max(64);
    let logical_h = options.h.max(48);

    let surface = compositor.create_surface(&qh, ());
    let layer_surface = layer_shell.get_layer_surface(
        &surface,
        Some(&output_wl),
        Layer::Overlay,
        slate_core::paths::LAYER_INPUT_OVERLAY.to_string(),
        &qh,
        (),
    );
    layer_surface.set_size(logical_w as u32, logical_h as u32);
    layer_surface.set_anchor(Anchor::Top | Anchor::Left);
    layer_surface.set_margin(margin_top, 0, 0, margin_left);
    layer_surface.set_keyboard_interactivity(KeyboardInteractivity::None);
    layer_surface.set_exclusive_zone(-1);

    // Empty input region guarantees mouse clicks pass cleanly through to recorded apps.
    let empty_region = compositor.create_region(&qh, ());
    surface.set_input_region(Some(&empty_region));

    let effective_scale = if options.scale.is_finite() && options.scale >= 1.0 {
        options.scale
    } else {
        output_scale_int as f64
    };
    let (_viewport, phys_w, phys_h, render_scale) = if let Some(vp) = &state.viewporter {
        let viewport = vp.get_viewport(&surface, &qh, ());
        viewport.set_destination(logical_w, logical_h);
        let pw = ((logical_w as f64) * effective_scale).round().max(1.0) as i32;
        let ph = ((logical_h as f64) * effective_scale).round().max(1.0) as i32;
        (Some(viewport), pw, ph, effective_scale as f32)
    } else {
        let int_scale = effective_scale.round().clamp(1.0, 4.0) as i32;
        surface.set_buffer_scale(int_scale);
        (
            None,
            logical_w * int_scale,
            logical_h * int_scale,
            int_scale as f32,
        )
    };

    surface.commit();
    event_queue
        .roundtrip(&mut state)
        .context("Failed to configure input overlay surface")?;

    if options.debug {
        eprintln!(
            "input-overlay: monitor={} pos=({margin_left},{margin_top}) logical={}x{} phys={}x{} scale={render_scale} wayland_cursor={} devices={}",
            options.monitor,
            logical_w,
            logical_h,
            phys_w,
            phys_h,
            has_wayland_cursor_session,
            devices.len()
        );
    }

    // Two SHM slots prevent overwriting a buffer while the compositor still scans it out.
    let mut slots = [
        create_shm_slot(&shm, &qh, phys_w, phys_h)?,
        create_shm_slot(&shm, &qh, phys_w, phys_h)?,
    ];
    let mut slot_idx = 0usize;

    // Commit an initial transparent frame so the surface is mapped cleanly before the first key.
    surface.attach(Some(&slots[slot_idx].buffer), 0, 0);
    surface.damage_buffer(0, 0, phys_w, phys_h);
    surface.commit();
    conn.flush().ok();

    let mut tracker =
        InputStateTracker::new_with_bounds(options.position, logical_w as f32, logical_h as f32);
    let mut coord_mapper = CursorCoordMapper::new(
        effective_scale as f32,
        output_logical_size,
        margin_left,
        margin_top,
        std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some(),
    );
    let mut last_rendered: Option<InputOverlayFrame> = Some(InputOverlayFrame {
        align: options.position,
        ..Default::default()
    });
    let mut last_commit = Instant::now() - Duration::from_secs(1);
    let mut last_rescan = Instant::now();
    let mut raw_buf = [LinuxInputEvent::default(); 64];

    // Drain any initial cursor position delivered during the configure roundtrip.
    let init_now = Instant::now();
    for (px, py) in state.pending_cursor_positions.drain(..) {
        let (lx, ly) = coord_mapper.map(px, py);
        tracker.handle(InputSignal::CursorMove { x: lx, y: ly }, init_now);
    }

    while !SHUTDOWN_REQUESTED.load(Ordering::Relaxed) && !state.closed {
        let now = Instant::now();
        let timeout_ms = tracker.next_poll_timeout_ms(now);

        let wl_guard = conn.prepare_read();
        let wl_fd = wl_guard
            .as_ref()
            .map(|g| g.connection_fd().as_raw_fd())
            .unwrap_or(-1);

        let mut pfds = Vec::with_capacity(devices.len() + 1);
        if wl_fd >= 0 {
            pfds.push(libc::pollfd {
                fd: wl_fd,
                events: libc::POLLIN,
                revents: 0,
            });
        }
        for (_, fd) in &devices {
            pfds.push(libc::pollfd {
                fd: fd.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            });
        }

        let rc = unsafe { libc::poll(pfds.as_mut_ptr(), pfds.len() as libc::nfds_t, timeout_ms) };
        if rc < 0 {
            let err = std::io::Error::last_os_error();
            drop(wl_guard);
            if err.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            break;
        }

        let mut wl_offset = 0usize;
        if let Some(guard) = wl_guard {
            wl_offset = 1;
            if pfds[0].revents & libc::POLLIN != 0 {
                let _ = guard.read();
            } else {
                drop(guard);
            }
            if pfds[0].revents & (libc::POLLHUP | libc::POLLERR) != 0 {
                break;
            }
        }
        let _ = event_queue.dispatch_pending(&mut state);
        if state.closed {
            break;
        }

        let ev_now = Instant::now();
        let mut need_rescan = false;
        let mut urgent_redraw = false;
        let mut pending_rel_dx = 0.0f32;
        let mut pending_rel_dy = 0.0f32;
        let mut pending_mouse_events: Vec<InputSignal> = Vec::new();

        // Feed standard Wayland cursor-session positions first so clicks below align with the exact hotspot.
        if state.cursor_left {
            state.cursor_left = false;
            tracker.handle(InputSignal::CursorLeave, ev_now);
        }
        for (px, py) in state.pending_cursor_positions.drain(..) {
            let (lx, ly) = coord_mapper.map(px, py);
            tracker.handle(InputSignal::CursorMove { x: lx, y: ly }, ev_now);
        }

        for (idx, (_, fd)) in devices.iter().enumerate() {
            let revents = pfds[wl_offset + idx].revents;
            if revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0 {
                need_rescan = true;
                continue;
            }
            if revents & libc::POLLIN == 0 {
                continue;
            }
            loop {
                let n = unsafe {
                    libc::read(
                        fd.as_raw_fd(),
                        raw_buf.as_mut_ptr().cast::<libc::c_void>(),
                        std::mem::size_of_val(&raw_buf),
                    )
                };
                if n <= 0 {
                    if n < 0 {
                        let err = std::io::Error::last_os_error();
                        if err.raw_os_error() == Some(libc::ENODEV) {
                            need_rescan = true;
                        }
                    }
                    break;
                }
                let count = (n as usize) / std::mem::size_of::<LinuxInputEvent>();
                for ev in &raw_buf[..count] {
                    if let Some(sig) = InputSignal::from_raw_evdev(ev.type_, ev.code, ev.value) {
                        match sig {
                            InputSignal::CursorMoveRel { dx, dy } => {
                                pending_rel_dx += dx;
                                pending_rel_dy += dy;
                            }
                            InputSignal::PointerActivityHint => {}
                            InputSignal::MousePress(_)
                            | InputSignal::MouseRelease(_)
                            | InputSignal::TouchDown
                            | InputSignal::TouchUp => {
                                urgent_redraw = true;
                                pending_mouse_events.push(sig);
                            }
                            other => {
                                urgent_redraw = true;
                                tracker.handle(other, ev_now);
                            }
                        }
                    }
                }
            }
        }

        // Only use evdev relative deltas when the compositor lacks `ext-image-copy-capture-v1`.
        if !has_wayland_cursor_session && (pending_rel_dx != 0.0 || pending_rel_dy != 0.0) {
            tracker.handle(
                InputSignal::CursorMoveRel {
                    dx: pending_rel_dx,
                    dy: pending_rel_dy,
                },
                ev_now,
            );
        }
        for sig in pending_mouse_events {
            tracker.handle(sig, ev_now);
        }

        // Periodically rescan for hot-plugged Bluetooth/USB keyboards or mice.
        if need_rescan || ev_now.saturating_duration_since(last_rescan) >= Duration::from_secs(4) {
            let fresh = scan_input_devices();
            if !fresh.is_empty() {
                devices = fresh;
            }
            last_rescan = ev_now;
        }

        let frame = tracker.build_frame(ev_now);
        let unchanged = last_rendered.as_ref().is_some_and(|prev| {
            (prev.is_empty() && frame.is_empty())
                || (prev.keycaps == frame.keycaps
                    && (prev.opacity - frame.opacity).abs() < 0.015
                    && prev.trail.len() < 2
                    && frame.trail.len() < 2
                    && prev.ripples.is_empty()
                    && frame.ripples.is_empty()
                    && prev.cursor_hold == frame.cursor_hold)
        });
        // Pace high-poll-rate (1000Hz) mouse redraws to ~83Hz while flushing clicks/keys immediately.
        let frame_due = urgent_redraw
            || ev_now.saturating_duration_since(last_commit) >= Duration::from_millis(12);
        if !unchanged && frame_due {
            slot_idx = 1 - slot_idx;
            let bytes =
                render_input_overlay_frame(&frame, phys_w as u32, phys_h as u32, render_scale);
            let slot = &mut slots[slot_idx];
            if slot.mmap.len() == bytes.len() {
                slot.mmap.copy_from_slice(&bytes);
                surface.attach(Some(&slot.buffer), 0, 0);
                surface.damage_buffer(0, 0, phys_w, phys_h);
                surface.commit();
                if conn.flush().is_err() {
                    break;
                }
            }
            last_commit = ev_now;
            last_rendered = Some(frame);
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursor_coord_mapper_handles_spec_buffer_pixels_and_auto_upgrades_logical_quirk() {
        // Spec-compliant compositor at 1.25x sends transformed buffer pixels (1250 -> 1000 logical).
        let mut spec = CursorCoordMapper::new(1.25, Some((2048, 1280)), 100, 50, false);
        assert_eq!(spec.map(1250, 625), (900.0, 450.0));

        // Compositor emitting logical coordinates maps 1:1, and auto-switches to 1.25x if upstream
        // starts emitting buffer coordinates exceeding logical output bounds.
        let mut quirky = CursorCoordMapper::new(1.25, Some((2048, 1280)), 100, 50, true);
        assert_eq!(quirky.map(783, 936), (683.0, 886.0));
        assert_eq!(quirky.map(2500, 1000), (1900.0, 750.0));
        assert_eq!(quirky.map(1250, 625), (900.0, 450.0));
    }
}
