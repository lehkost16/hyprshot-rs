//! Single-process native Wayland session HUD hosting:
//! 1. Click-through `tiny-skia` studio camera viewfinder border (`slate-overlay`),
//!    sized tightly around the capture region with a strict `3px` transparent safety moat.
//! 2. Interactive floating Control Pill (`slate-pill`) on the same Wayland connection,
//!    removing GPUI/Vulkan cold-start delay so border and pill appear together in ~35ms.

use anyhow::{Context, Result};
use slate_capture::{
    HUD_PILL_PAD, HudPillKind, HudPillLayout, HudPillState, PillHitZone, ViewfinderBorderSpec,
    compute_tight_viewfinder_box, render_hud_pill_argb8888, render_viewfinder_border_argb8888,
};
use std::{
    fs,
    os::fd::{AsRawFd, BorrowedFd},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};
use wayland_client::{
    Connection, Dispatch, QueueHandle, WEnum,
    protocol::{
        wl_buffer::WlBuffer,
        wl_callback::{self, WlCallback},
        wl_compositor::WlCompositor,
        wl_output::WlOutput,
        wl_pointer::{self, WlPointer},
        wl_region::WlRegion,
        wl_registry::WlRegistry,
        wl_seat::{self, Capability, WlSeat},
        wl_shm::{self, WlShm},
        wl_shm_pool::WlShmPool,
        wl_surface::WlSurface,
    },
};
use wayland_protocols::wp::{
    cursor_shape::v1::client::{
        wp_cursor_shape_device_v1::{Shape, WpCursorShapeDeviceV1},
        wp_cursor_shape_manager_v1::WpCursorShapeManagerV1,
    },
    viewporter::client::{wp_viewport::WpViewport, wp_viewporter::WpViewporter},
};
use wayland_protocols_wlr::layer_shell::v1::client::{
    zwlr_layer_shell_v1::{Layer, ZwlrLayerShellV1},
    zwlr_layer_surface_v1::{Anchor, KeyboardInteractivity, ZwlrLayerSurfaceV1},
};

pub use slate_ui::BorderColor;

const BTN_LEFT: u32 = 0x110;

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

pub struct OverlayOptions {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub scale: f64,
    pub monitor: String,
    pub output_x: i32,
    pub output_y: i32,
    pub output_w: i32,
    pub output_h: i32,
    pub kind: String,
    pub state_file: Option<PathBuf>,
    pub status_file: Option<PathBuf>,
    pub pill_monitor: Option<String>,
    pub pill_x: i32,
    pub pill_y: i32,
    pub color: BorderColor,
    pub debug: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct OutputKey(usize);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SurfaceRole {
    Border,
    Pill,
}

#[derive(Debug, Clone, Copy)]
struct MarginSync(i32, i32);

struct OutputEntry {
    output: WlOutput,
    name: Option<String>,
    scale: i32,
    mode_width: Option<i32>,
    mode_height: Option<i32>,
}

struct PillRuntime {
    surface: WlSurface,
    layer_surface: ZwlrLayerSurfaceV1,
    layout: HudPillLayout,
    mon_w: i32,
    mon_h: i32,
    margin_top: i32,
    margin_left: i32,
    committed_margin: (i32, i32),
    pointer_inside: bool,
    pointer_x: f32,
    pointer_y: f32,
    enter_serial: u32,
    drag_grab: (f32, f32),
    state: HudPillState,
    last_shape: Option<Shape>,
    needs_redraw: bool,
    submitted: bool,
    pending_action: Option<PillAction>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PillAction {
    Stop,
    Cancel,
}

struct State {
    compositor: Option<WlCompositor>,
    shm: Option<WlShm>,
    layer_shell: Option<ZwlrLayerShellV1>,
    viewporter: Option<WpViewporter>,
    cursor_shape_mgr: Option<WpCursorShapeManagerV1>,
    seat: Option<WlSeat>,
    pointer: Option<WlPointer>,
    cursor_shape_dev: Option<WpCursorShapeDeviceV1>,
    outputs: Vec<OutputEntry>,
    border_configured: bool,
    border_configured_w: Option<u32>,
    border_configured_h: Option<u32>,
    pill_configured: bool,
    pill_configured_w: Option<u32>,
    pill_configured_h: Option<u32>,
    pill: Option<PillRuntime>,
    closed: bool,
}

struct ShmSlot {
    buffer: WlBuffer,
    _shm_file: std::fs::File,
    mmap: memmap2::MmapMut,
}

#[derive(Debug, Default, serde::Deserialize)]
struct LiveTelemetry {
    #[serde(default)]
    stitched_px: usize,
    #[serde(default)]
    state: String,
    #[serde(default)]
    axis: String,
}

impl State {
    fn sync_cursor_shape(&mut self) {
        let Some(pill) = self.pill.as_mut() else {
            return;
        };
        if !pill.pointer_inside || pill.enter_serial == 0 {
            return;
        }
        let shape = if pill.state.dragging {
            Shape::Grabbing
        } else {
            match pill.state.hover {
                PillHitZone::Drag => Shape::Grab,
                PillHitZone::Stop | PillHitZone::Cancel => Shape::Pointer,
                PillHitZone::None => Shape::Default,
            }
        };
        if pill.last_shape != Some(shape)
            && let Some(dev) = &self.cursor_shape_dev
        {
            dev.set_shape(pill.enter_serial, shape);
            pill.last_shape = Some(shape);
        }
    }
}

impl Dispatch<WlRegistry, ()> for State {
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
                "wp_cursor_shape_manager_v1" => {
                    state.cursor_shape_mgr = Some(registry.bind(name, version.min(1), qh, ()));
                }
                "wl_seat" if state.seat.is_none() => {
                    state.seat = Some(registry.bind(name, version.min(7), qh, ()));
                }
                "wl_output" => {
                    let idx = state.outputs.len();
                    let output =
                        registry.bind::<WlOutput, _, _>(name, version.min(4), qh, OutputKey(idx));
                    state.outputs.push(OutputEntry {
                        output,
                        name: None,
                        scale: 1,
                        mode_width: None,
                        mode_height: None,
                    });
                }
                _ => {}
            }
        }
    }
}

impl Dispatch<WlOutput, OutputKey> for State {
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
                wayland_client::protocol::wl_output::Event::Mode {
                    flags,
                    width,
                    height,
                    ..
                } => {
                    let is_current = match flags {
                        WEnum::Value(f) => {
                            f.contains(wayland_client::protocol::wl_output::Mode::Current)
                        }
                        WEnum::Unknown(_) => false,
                    };
                    if is_current {
                        entry.mode_width = Some(width);
                        entry.mode_height = Some(height);
                    }
                }
                _ => {}
            }
        }
    }
}

impl Dispatch<WlSeat, ()> for State {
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
            let pointer = seat.get_pointer(qh, ());
            if let Some(mgr) = &state.cursor_shape_mgr {
                state.cursor_shape_dev = Some(mgr.get_pointer(&pointer, qh, ()));
            }
            state.pointer = Some(pointer);
        }
    }
}

impl Dispatch<WlPointer, ()> for State {
    fn event(
        state: &mut Self,
        _: &WlPointer,
        event: wl_pointer::Event,
        _: &(),
        conn: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        let mut update_shape = false;
        if let Some(pill) = state.pill.as_mut() {
            match event {
                wl_pointer::Event::Enter {
                    serial,
                    surface,
                    surface_x,
                    surface_y,
                } => {
                    if surface == pill.surface {
                        pill.pointer_inside = true;
                        pill.enter_serial = serial;
                        pill.last_shape = None;
                        pill.pointer_x = surface_x as f32;
                        pill.pointer_y = surface_y as f32;
                        let next_hover = pill.layout.hit_test(pill.pointer_x, pill.pointer_y);
                        if pill.state.hover != next_hover {
                            pill.state.hover = next_hover;
                            pill.needs_redraw = true;
                        }
                        update_shape = true;
                    }
                }
                wl_pointer::Event::Leave { surface, .. } => {
                    if surface == pill.surface {
                        pill.pointer_inside = false;
                        pill.last_shape = None;
                        if !pill.state.dragging
                            && (pill.state.hover != PillHitZone::None
                                || pill.state.pressed != PillHitZone::None)
                        {
                            pill.state.hover = PillHitZone::None;
                            pill.state.pressed = PillHitZone::None;
                            pill.needs_redraw = true;
                        }
                    }
                }
                wl_pointer::Event::Motion {
                    surface_x,
                    surface_y,
                    ..
                } => {
                    if pill.pointer_inside {
                        pill.pointer_x = surface_x as f32;
                        pill.pointer_y = surface_y as f32;
                        if pill.state.dragging {
                            let max_x = (pill.mon_w - pill.layout.surf_w).max(0);
                            let max_y = (pill.mon_h - pill.layout.surf_h).max(0);
                            // Wayland pointer coords are relative to the compositor's committed
                            // surface origin; anchor deltas to `committed_margin` to avoid drift.
                            let next_left = (pill.committed_margin.1 as f32 + pill.pointer_x
                                - pill.drag_grab.0)
                                .round()
                                .clamp(0.0, max_x as f32)
                                as i32;
                            let next_top = (pill.committed_margin.0 as f32 + pill.pointer_y
                                - pill.drag_grab.1)
                                .round()
                                .clamp(0.0, max_y as f32)
                                as i32;
                            if next_left != pill.margin_left || next_top != pill.margin_top {
                                pill.margin_left = next_left;
                                pill.margin_top = next_top;
                                pill.layer_surface.set_margin(next_top, 0, 0, next_left);
                                pill.surface.commit();
                                let _ = conn.display().sync(qh, MarginSync(next_top, next_left));
                            }
                        } else {
                            let next_hover = pill.layout.hit_test(pill.pointer_x, pill.pointer_y);
                            if pill.state.hover != next_hover {
                                pill.state.hover = next_hover;
                                pill.needs_redraw = true;
                                update_shape = true;
                            }
                        }
                    }
                }
                wl_pointer::Event::Button {
                    button,
                    state: btn_state,
                    ..
                } if button == BTN_LEFT && pill.pointer_inside && !pill.submitted => {
                    let hit = pill.layout.hit_test(pill.pointer_x, pill.pointer_y);
                    match btn_state {
                        WEnum::Value(wl_pointer::ButtonState::Pressed) => {
                            pill.state.pressed = hit;
                            pill.needs_redraw = true;
                            if hit == PillHitZone::Drag {
                                pill.state.dragging = true;
                                pill.drag_grab = (pill.pointer_x, pill.pointer_y);
                                pill.committed_margin = (pill.margin_top, pill.margin_left);
                                update_shape = true;
                            }
                        }
                        WEnum::Value(wl_pointer::ButtonState::Released) => {
                            let was_pressed = pill.state.pressed;
                            pill.state.pressed = PillHitZone::None;
                            if pill.state.dragging {
                                pill.state.dragging = false;
                                pill.committed_margin = (pill.margin_top, pill.margin_left);
                                update_shape = true;
                            } else if was_pressed == PillHitZone::Stop && hit == PillHitZone::Stop {
                                pill.submitted = true;
                                pill.pending_action = Some(PillAction::Stop);
                            } else if was_pressed == PillHitZone::Cancel
                                && hit == PillHitZone::Cancel
                            {
                                pill.submitted = true;
                                pill.pending_action = Some(PillAction::Cancel);
                            }
                            pill.needs_redraw = true;
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
        }
        if update_shape {
            state.sync_cursor_shape();
        }
    }
}

impl Dispatch<WlCallback, MarginSync> for State {
    fn event(
        state: &mut Self,
        _: &WlCallback,
        event: wl_callback::Event,
        data: &MarginSync,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_callback::Event::Done { .. } = event
            && let Some(pill) = state.pill.as_mut()
        {
            pill.committed_margin = (data.0, data.1);
        }
    }
}

impl Dispatch<ZwlrLayerSurfaceV1, SurfaceRole> for State {
    fn event(
        state: &mut Self,
        surface: &ZwlrLayerSurfaceV1,
        event: wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_surface_v1::Event,
        role: &SurfaceRole,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_surface_v1::Event::Configure {
                serial,
                width,
                height,
            } => {
                surface.ack_configure(serial);
                match role {
                    SurfaceRole::Border => {
                        state.border_configured = true;
                        state.border_configured_w = Some(width);
                        state.border_configured_h = Some(height);
                    }
                    SurfaceRole::Pill => {
                        state.pill_configured = true;
                        state.pill_configured_w = Some(width);
                        state.pill_configured_h = Some(height);
                    }
                }
            }
            wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_surface_v1::Event::Closed => {
                state.closed = true;
            }
            _ => {}
        }
    }
}

wayland_client::delegate_noop!(State: ignore WlCompositor);
wayland_client::delegate_noop!(State: ignore WlShm);
wayland_client::delegate_noop!(State: ignore WlShmPool);
wayland_client::delegate_noop!(State: ignore WlSurface);
wayland_client::delegate_noop!(State: ignore WlBuffer);
wayland_client::delegate_noop!(State: ignore WlRegion);
wayland_client::delegate_noop!(State: ignore ZwlrLayerShellV1);
wayland_client::delegate_noop!(State: ignore WpViewporter);
wayland_client::delegate_noop!(State: ignore WpViewport);
wayland_client::delegate_noop!(State: ignore WpCursorShapeManagerV1);
wayland_client::delegate_noop!(State: ignore WpCursorShapeDeviceV1);

fn create_shm_slot(
    shm: &WlShm,
    qh: &QueueHandle<State>,
    width: i32,
    height: i32,
) -> Result<ShmSlot> {
    let stride = width * 4;
    let size = (stride * height) as usize;
    let shm_file = crate::platform::screen_capture::create_shm_file(size)
        .context("Failed to create memfd shm for overlay")?;
    let mmap = unsafe { memmap2::MmapMut::map_mut(&shm_file).context("Failed to map shm")? };
    let pool = shm.create_pool(
        unsafe { BorrowedFd::borrow_raw(shm_file.as_raw_fd()) },
        size as i32,
        qh,
        (),
    );
    let buffer = pool.create_buffer(0, width, height, stride, wl_shm::Format::Argb8888, qh, ());
    pool.destroy();
    Ok(ShmSlot {
        buffer,
        _shm_file: shm_file,
        mmap,
    })
}

fn rgb_from_hex(hex: u32) -> [u8; 3] {
    [
        ((hex >> 16) & 0xFF) as u8,
        ((hex >> 8) & 0xFF) as u8,
        (hex & 0xFF) as u8,
    ]
}

fn recorder_alive(state_file: &Path) -> bool {
    let Ok(raw) = fs::read_to_string(state_file) else {
        return false;
    };
    let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return true;
    };
    let Some(pid) = val
        .get("session")
        .and_then(|s| s.get("recorder"))
        .and_then(|r| r.get("pid"))
        .and_then(|p| p.as_u64())
    else {
        return true;
    };
    Path::new(&format!("/proc/{pid}")).exists()
}

fn spawn_session_action(kind: &str, action: PillAction) {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let mut cmd = Command::new(exe);
    match action {
        PillAction::Stop => {
            cmd.arg(if kind == "longshot" {
                "longshot"
            } else {
                "record"
            });
        }
        PillAction::Cancel => {
            cmd.args(["abort-session", "--kind", kind]);
        }
    }
    let _ = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

pub fn run_overlay(options: OverlayOptions) -> Result<()> {
    install_signal_handlers();
    let conn = Connection::connect_to_env().context("Failed to connect to Wayland")?;
    let mut event_queue = conn.new_event_queue();
    let qh = event_queue.handle();
    let _registry = conn.display().get_registry(&qh, ());

    let mut state = State {
        compositor: None,
        shm: None,
        layer_shell: None,
        viewporter: None,
        cursor_shape_mgr: None,
        seat: None,
        pointer: None,
        cursor_shape_dev: None,
        outputs: Vec::new(),
        border_configured: false,
        border_configured_w: None,
        border_configured_h: None,
        pill_configured: false,
        pill_configured_w: None,
        pill_configured_h: None,
        pill: None,
        closed: false,
    };

    event_queue
        .roundtrip(&mut state)
        .context("Failed to initialize Wayland globals")?;
    // Second roundtrip delivers `wl_output` metadata and `wl_seat::capabilities`.
    event_queue
        .roundtrip(&mut state)
        .context("Failed to query output metadata")?;

    let compositor = state
        .compositor
        .clone()
        .context("wl_compositor not available")?;
    let shm = state.shm.clone().context("wl_shm not available")?;
    let layer_shell = state
        .layer_shell
        .clone()
        .context("zwlr_layer_shell_v1 not available")?;

    let (output_wl, scale_int, mode_width, mode_height) = {
        let entry = state
            .outputs
            .iter()
            .find(|o| o.name.as_deref() == Some(options.monitor.as_str()))
            .or_else(|| state.outputs.first())
            .context("No outputs found")?;
        (
            entry.output.clone(),
            entry.scale.max(1),
            entry.mode_width,
            entry.mode_height,
        )
    };

    let mon_w = if options.output_w > 0 {
        options.output_w
    } else {
        mode_width
            .map(|mw| if scale_int > 0 { mw / scale_int } else { mw })
            .unwrap_or(1920)
    };
    let mon_h = if options.output_h > 0 {
        options.output_h
    } else {
        mode_height
            .map(|mh| if scale_int > 0 { mh / scale_int } else { mh })
            .unwrap_or(1080)
    };

    let rx = options.x - options.output_x;
    let ry = options.y - options.output_y;
    let (box_left, box_top, box_w, box_h, local_x, local_y) =
        compute_tight_viewfinder_box(rx, ry, options.w, options.h, mon_w, mon_h)
            .context("Capture selection lies outside the target monitor")?;

    // Surface 1: click-through camera viewfinder border (`slate-overlay`).
    let border_surface = compositor.create_surface(&qh, ());
    let border_layer = layer_shell.get_layer_surface(
        &border_surface,
        Some(&output_wl),
        Layer::Overlay,
        slate_core::paths::LAYER_OVERLAY.to_string(),
        &qh,
        SurfaceRole::Border,
    );
    border_layer.set_anchor(Anchor::Top | Anchor::Left);
    border_layer.set_size(box_w as u32, box_h as u32);
    border_layer.set_margin(box_top, 0, 0, box_left);
    border_layer.set_keyboard_interactivity(KeyboardInteractivity::None);
    border_layer.set_exclusive_zone(-1);
    let empty_region = compositor.create_region(&qh, ());
    border_surface.set_input_region(Some(&empty_region));
    border_surface.commit();

    // Surface 2: interactive Control Pill (`slate-pill`) created in the same roundtrip.
    let is_longshot = options.kind == "longshot";
    let mut pill_scale = 1.0f64;
    let mut pill_layout = HudPillLayout::for_kind(if is_longshot {
        HudPillKind::Longshot
    } else {
        HudPillKind::Record
    });
    if options.state_file.is_some() {
        let same_mon = options
            .pill_monitor
            .as_deref()
            .is_none_or(|name| name == options.monitor);
        let (pill_out_wl, p_scale, p_mon_w, p_mon_h) = if same_mon {
            (
                output_wl.clone(),
                if options.scale.is_finite() && options.scale >= 1.0 {
                    options.scale
                } else {
                    scale_int as f64
                },
                mon_w,
                mon_h,
            )
        } else {
            let entry = state
                .outputs
                .iter()
                .find(|o| o.name.as_deref() == options.pill_monitor.as_deref())
                .or_else(|| state.outputs.first())
                .context("No outputs found for pill")?;
            let sc = entry.scale.max(1);
            (
                entry.output.clone(),
                sc as f64,
                entry.mode_width.map(|mw| mw / sc).unwrap_or(1920),
                entry.mode_height.map(|mh| mh / sc).unwrap_or(1080),
            )
        };
        pill_scale = p_scale;
        pill_layout = HudPillLayout::for_kind(if is_longshot {
            HudPillKind::Longshot
        } else {
            HudPillKind::Record
        });
        let init_left =
            (options.pill_x - HUD_PILL_PAD).clamp(0, (p_mon_w - pill_layout.surf_w).max(0));
        let init_top =
            (options.pill_y - HUD_PILL_PAD).clamp(0, (p_mon_h - pill_layout.surf_h).max(0));

        let pill_surface = compositor.create_surface(&qh, ());
        let pill_layer = layer_shell.get_layer_surface(
            &pill_surface,
            Some(&pill_out_wl),
            Layer::Overlay,
            slate_core::paths::LAYER_PILL.to_string(),
            &qh,
            SurfaceRole::Pill,
        );
        pill_layer.set_anchor(Anchor::Top | Anchor::Left);
        pill_layer.set_size(pill_layout.surf_w as u32, pill_layout.surf_h as u32);
        pill_layer.set_margin(init_top, 0, 0, init_left);
        pill_layer.set_keyboard_interactivity(KeyboardInteractivity::None);
        pill_layer.set_exclusive_zone(-1);
        pill_surface.commit();

        let theme = slate_ui::ui::theme::StudioTheme::detect();
        state.pill = Some(PillRuntime {
            surface: pill_surface,
            layer_surface: pill_layer,
            layout: pill_layout,
            mon_w: p_mon_w,
            mon_h: p_mon_h,
            margin_top: init_top,
            margin_left: init_left,
            committed_margin: (init_top, init_left),
            pointer_inside: false,
            pointer_x: 0.0,
            pointer_y: 0.0,
            enter_serial: 0,
            drag_grab: (0.0, 0.0),
            state: HudPillState {
                kind: if is_longshot {
                    HudPillKind::Longshot
                } else {
                    HudPillKind::Record
                },
                is_dark: theme.is_dark,
                accent_rgb: [options.color.r, options.color.g, options.color.b],
                danger_rgb: rgb_from_hex(theme.danger),
                warning_rgb: rgb_from_hex(theme.amber),
                elapsed_secs: 0,
                pulse_on: true,
                stitched_px: 0,
                telemetry_state: String::new(),
                telemetry_axis: String::new(),
                hover: PillHitZone::None,
                pressed: PillHitZone::None,
                dragging: false,
                opacity: 0.15,
            },
            last_shape: None,
            needs_redraw: false,
            submitted: false,
            pending_action: None,
        });
    }

    event_queue
        .roundtrip(&mut state)
        .context("Failed to configure overlay surfaces")?;

    let logical_w = state
        .border_configured_w
        .filter(|&w| w > 0)
        .map(|w| w as i32)
        .unwrap_or(box_w);
    let logical_h = state
        .border_configured_h
        .filter(|&h| h > 0)
        .map(|h| h as i32)
        .unwrap_or(box_h);
    let effective_scale = if options.scale.is_finite() && options.scale >= 1.0 {
        options.scale
    } else {
        scale_int as f64
    };
    let (_border_vp, w_buf, h_buf, draw_scale) = if let Some(vp) = &state.viewporter {
        let viewport = vp.get_viewport(&border_surface, &qh, ());
        viewport.set_destination(logical_w, logical_h);
        let pw = ((logical_w as f64) * effective_scale).round().max(1.0) as i32;
        let ph = ((logical_h as f64) * effective_scale).round().max(1.0) as i32;
        (Some(viewport), pw, ph, effective_scale)
    } else {
        (None, logical_w, logical_h, 1.0)
    };

    let mut border_slot = create_shm_slot(&shm, &qh, w_buf, h_buf)?;
    let border_argb = render_viewfinder_border_argb8888(&ViewfinderBorderSpec {
        surface_w: w_buf,
        surface_h: h_buf,
        local_x,
        local_y,
        rect_w: options.w,
        rect_h: options.h,
        scale: draw_scale,
        color: options.color,
        is_longshot,
    });
    border_slot.mmap.copy_from_slice(&border_argb);
    border_surface.attach(Some(&border_slot.buffer), 0, 0);
    border_surface.damage_buffer(0, 0, w_buf, h_buf);
    border_surface.commit();

    let mut pill_vp: Option<WpViewport> = None;
    let mut pill_slots: Option<[ShmSlot; 2]> = None;
    let mut pill_slot_idx = 0usize;
    let mut pill_buf_size = (pill_layout.surf_w, pill_layout.surf_h);
    let mut pill_render_scale = 1.0f32;
    if let Some(pill) = state.pill.as_ref() {
        let plw = state
            .pill_configured_w
            .filter(|&w| w > 0)
            .map(|w| w as i32)
            .unwrap_or(pill.layout.surf_w);
        let plh = state
            .pill_configured_h
            .filter(|&h| h > 0)
            .map(|h| h as i32)
            .unwrap_or(pill.layout.surf_h);
        let (vp, pbw, pbh, prs) = if let Some(vpm) = &state.viewporter {
            let vp = vpm.get_viewport(&pill.surface, &qh, ());
            vp.set_destination(plw, plh);
            let pw = ((plw as f64) * pill_scale).round().max(1.0) as i32;
            let ph = ((plh as f64) * pill_scale).round().max(1.0) as i32;
            (Some(vp), pw, ph, pill_scale as f32)
        } else {
            (None, plw, plh, 1.0)
        };
        pill_vp = vp;
        pill_buf_size = (pbw, pbh);
        pill_render_scale = prs;
        let s0 = create_shm_slot(&shm, &qh, pbw, pbh)?;
        let s1 = create_shm_slot(&shm, &qh, pbw, pbh)?;
        let initial_bytes = render_hud_pill_argb8888(&pill.state, pbw as u32, pbh as u32, prs);
        let mut slots = [s0, s1];
        slots[0].mmap.copy_from_slice(&initial_bytes);
        pill.surface.attach(Some(&slots[0].buffer), 0, 0);
        pill.surface.damage_buffer(0, 0, pbw, pbh);
        pill.surface.commit();
        pill_slots = Some(slots);
        pill_slot_idx = 1;
    }

    if options.debug {
        let _ = fs::write(
            crate::platform::utils::runtime_state_path("overlay-debug.log"),
            format!(
                "mon={mon_w}x{mon_h} box=({box_left},{box_top} {box_w}x{box_h}) buf={w_buf}x{h_buf} scale={draw_scale} pill={}\n",
                state.pill.is_some()
            ),
        );
    }

    let _ = event_queue.roundtrip(&mut state);
    {
        use std::io::Write as _;
        let mut out = std::io::stdout().lock();
        let _ = out.write_all(b"R\n");
        let _ = out.flush();
    }

    let started_at = Instant::now();
    let mut next_tick = Instant::now() + Duration::from_millis(250);
    let mut next_fade = Instant::now() + Duration::from_millis(16);
    let mut ticks: u32 = 0;
    let _keep_alive = (&border_layer, &mut border_slot, &pill_vp);

    loop {
        if SHUTDOWN_REQUESTED.load(Ordering::SeqCst) || state.closed {
            break;
        }
        let now = Instant::now();
        let fading_in = state.pill.as_ref().is_some_and(|p| p.state.opacity < 0.999);
        let timeout_ms = if fading_in {
            next_fade.saturating_duration_since(now).as_millis().min(16) as i32
        } else if state.pill.is_some() {
            next_tick
                .saturating_duration_since(now)
                .as_millis()
                .min(250) as i32
        } else {
            250
        };
        let _ = conn.flush();
        if let Some(guard) = conn.prepare_read() {
            let mut pfd = libc::pollfd {
                fd: guard.connection_fd().as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            let ready = unsafe { libc::poll(&mut pfd, 1, timeout_ms) };
            if ready > 0 && guard.read().is_err() {
                break;
            }
        }
        if event_queue.dispatch_pending(&mut state).is_err() || state.closed {
            break;
        }

        if let Some(action) = state.pill.as_mut().and_then(|p| p.pending_action.take()) {
            spawn_session_action(&options.kind, action);
            break;
        }

        if let Some(pill) = state.pill.as_mut() {
            let now = Instant::now();
            if pill.state.opacity < 0.999 && now >= next_fade {
                next_fade = now + Duration::from_millis(16);
                let t = (started_at.elapsed().as_secs_f32() / 0.12).clamp(0.0, 1.0);
                let ease = 1.0 - (1.0 - t).powi(3);
                pill.state.opacity = 0.15 + 0.85 * ease;
                pill.needs_redraw = true;
            }
            if now >= next_tick {
                next_tick = now + Duration::from_millis(250);
                ticks = ticks.saturating_add(1);
                if ticks > 8
                    && let Some(sf) = options.state_file.as_deref()
                    && (!sf.exists() || !recorder_alive(sf))
                {
                    break;
                }
                let next_elapsed = started_at.elapsed().as_secs();
                if next_elapsed != pill.state.elapsed_secs {
                    pill.state.elapsed_secs = next_elapsed;
                    pill.needs_redraw = true;
                }
                if ticks.is_multiple_of(2) {
                    pill.state.pulse_on = !pill.state.pulse_on;
                    pill.needs_redraw = true;
                }
                if let Some(stf) = options.status_file.as_deref()
                    && let Ok(raw) = fs::read_to_string(stf)
                    && let Ok(tm) = serde_json::from_str::<LiveTelemetry>(&raw)
                    && (tm.stitched_px != pill.state.stitched_px
                        || tm.state != pill.state.telemetry_state
                        || tm.axis != pill.state.telemetry_axis)
                {
                    pill.state.stitched_px = tm.stitched_px;
                    pill.state.telemetry_state = tm.state;
                    pill.state.telemetry_axis = tm.axis;
                    pill.needs_redraw = true;
                }
            }

            if pill.needs_redraw
                && let Some(slots) = pill_slots.as_mut()
            {
                let (pbw, pbh) = pill_buf_size;
                let frame = render_hud_pill_argb8888(
                    &pill.state,
                    pbw as u32,
                    pbh as u32,
                    pill_render_scale,
                );
                let slot = &mut slots[pill_slot_idx];
                slot.mmap.copy_from_slice(&frame);
                pill.surface.attach(Some(&slot.buffer), 0, 0);
                pill.surface.damage_buffer(0, 0, pbw, pbh);
                pill.surface.commit();
                pill_slot_idx = (pill_slot_idx + 1) % 2;
                pill.needs_redraw = false;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use slate_ui::{BORDER_LONGSHOT, BORDER_RECORD};

    #[test]
    fn capture_kinds_have_distinct_non_harsh_colours() {
        assert_ne!(BORDER_RECORD, BORDER_LONGSHOT);
        assert_eq!(BorderColor::for_kind("record"), BORDER_RECORD);
        assert_eq!(BorderColor::for_kind("longshot"), BORDER_LONGSHOT);
        assert_eq!(BorderColor::for_kind("bogus"), BORDER_RECORD);
        for c in [BORDER_RECORD, BORDER_LONGSHOT] {
            assert!(c.r.max(c.g).max(c.b) < 255);
            assert!(c.r.min(c.g).min(c.b) > 0);
        }
    }
}
