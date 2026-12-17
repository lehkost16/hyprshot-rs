//! Native Wayland click-through keystroke & mouse overlay for screen recording.
//!
//! Reads standard Linux `evdev` events (`/dev/input/event*`) when the current user
//! has permission (`input` group) and renders crisp high-DPI keycaps and a vector
//! mouse indicator onto a compact `zwlr_layer_shell_v1` surface inside the recording
//! region so both `wl-screenrec` and the built-in `record-worker` capture it cleanly.

use anyhow::{Context, Result};
use hyshot_editor::{InputOverlayFrame, render_input_overlay_frame};
use std::fs::{self, File};
use std::os::fd::{AsRawFd, BorrowedFd, FromRawFd, OwnedFd};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use wayland_client::protocol::{
    wl_buffer::WlBuffer,
    wl_compositor::WlCompositor,
    wl_output::WlOutput,
    wl_region::WlRegion,
    wl_registry::WlRegistry,
    wl_shm::{self, WlShm},
    wl_shm_pool::WlShmPool,
    wl_surface::WlSurface,
};
use wayland_client::{Connection, Dispatch, QueueHandle};
use wayland_protocols::wp::viewporter::client::{
    wp_viewport::WpViewport, wp_viewporter::WpViewporter,
};
use wayland_protocols_wlr::layer_shell::v1::client::{
    zwlr_layer_shell_v1::{Layer, ZwlrLayerShellV1},
    zwlr_layer_surface_v1::{Anchor, KeyboardInteractivity, ZwlrLayerSurfaceV1},
};

pub use super::input_tracker::InputOverlayOptions;
use super::input_tracker::{
    BTN_LEFT, BTN_MIDDLE, BTN_RIGHT, EV_KEY, InputSignal, InputStateTracker, KEY_A, KEY_ENTER,
    KEY_SPACE, compute_overlay_box,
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
        || test_bit(&key_bits, BTN_MIDDLE as usize);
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
}

struct WaylandState {
    compositor: Option<WlCompositor>,
    shm: Option<WlShm>,
    layer_shell: Option<ZwlrLayerShellV1>,
    viewporter: Option<WpViewporter>,
    outputs: Vec<OutputEntry>,
    configured: bool,
    closed: bool,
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
                "wl_output" => {
                    let idx = state.outputs.len();
                    let output =
                        registry.bind::<WlOutput, _, _>(name, version.min(4), qh, OutputKey(idx));
                    state.outputs.push(OutputEntry {
                        output,
                        name: None,
                        scale: 1,
                    });
                }
                _ => {}
            }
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

wayland_client::delegate_noop!(WaylandState: ignore WlCompositor);
wayland_client::delegate_noop!(WaylandState: ignore WlShm);
wayland_client::delegate_noop!(WaylandState: ignore WlShmPool);
wayland_client::delegate_noop!(WaylandState: ignore WlSurface);
wayland_client::delegate_noop!(WaylandState: ignore WlBuffer);
wayland_client::delegate_noop!(WaylandState: ignore WlRegion);
wayland_client::delegate_noop!(WaylandState: ignore ZwlrLayerShellV1);
wayland_client::delegate_noop!(WaylandState: ignore WpViewporter);
wayland_client::delegate_noop!(WaylandState: ignore WpViewport);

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
    let file = crate::screen_capture::create_shm_file(size)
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

pub fn run_input_overlay(options: InputOverlayOptions) -> Result<()> {
    install_signal_handlers();

    let mut devices = scan_input_devices();
    if devices.is_empty() {
        anyhow::bail!("无法读取 /dev/input/event* 设备（请确认用户已在 input 组中）");
    }

    let conn = Connection::connect_to_env().context("Failed to connect to Wayland")?;
    let mut event_queue = conn.new_event_queue();
    let qh = event_queue.handle();
    let _registry = conn.display().get_registry(&qh, ());

    let mut state = WaylandState {
        compositor: None,
        shm: None,
        layer_shell: None,
        viewporter: None,
        outputs: Vec::new(),
        configured: false,
        closed: false,
    };
    event_queue.roundtrip(&mut state)?;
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

    let (output_wl, output_scale_int) = state
        .outputs
        .iter()
        .find(|o| o.name.as_deref() == Some(options.monitor.as_str()))
        .or_else(|| state.outputs.first())
        .map(|o| (o.output.clone(), o.scale.max(1)))
        .context("No Wayland outputs found")?;

    let (margin_left, margin_top, logical_w, logical_h) = compute_overlay_box(
        options.x - options.output_x,
        options.y - options.output_y,
        options.w,
        options.h,
        options.position,
    );

    let surface = compositor.create_surface(&qh, ());
    let layer_surface = layer_shell.get_layer_surface(
        &surface,
        Some(&output_wl),
        Layer::Overlay,
        "hyshot-input-overlay".to_string(),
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
            "input-overlay: monitor={} pos=({margin_left},{margin_top}) logical={}x{} phys={}x{} scale={render_scale} devices={}",
            options.monitor,
            logical_w,
            logical_h,
            phys_w,
            phys_h,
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

    let mut tracker = InputStateTracker::new(options.position);
    let mut last_rendered: Option<InputOverlayFrame> = Some(InputOverlayFrame {
        keycaps: Vec::new(),
        mouse: None,
        opacity: 0.0,
        align: options.position,
    });
    let mut last_rescan = Instant::now();
    let mut raw_buf = [LinuxInputEvent::default(); 64];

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
                        tracker.handle(sig, ev_now);
                    }
                }
            }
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
            prev.keycaps == frame.keycaps
                && prev.mouse == frame.mouse
                && (prev.opacity - frame.opacity).abs() < 0.015
        });
        if !unchanged {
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
            last_rendered = Some(frame);
        }
    }

    Ok(())
}
