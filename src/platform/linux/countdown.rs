//! Native click-through Wayland `zwlr_layer_shell_v1` countdown badge for delayed screenshots.
//!
//! Uses an empty `wl_region` input mask so the user can open hover menus and tooltips freely
//! while the countdown ticks down.

use anyhow::{Context, Result};
use memmap2::MmapMut;
use std::os::fd::{AsFd, AsRawFd};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use wayland_client::{
    Connection, Dispatch, QueueHandle,
    protocol::{
        wl_buffer::{self, WlBuffer},
        wl_compositor::WlCompositor,
        wl_output::{self, WlOutput},
        wl_region::WlRegion,
        wl_registry::{self, WlRegistry},
        wl_shm::{self, WlShm},
        wl_shm_pool::WlShmPool,
        wl_surface::WlSurface,
    },
};
use wayland_protocols_wlr::layer_shell::v1::client::{
    zwlr_layer_shell_v1::{Layer, ZwlrLayerShellV1},
    zwlr_layer_surface_v1::{self, Anchor, KeyboardInteractivity, ZwlrLayerSurfaceV1},
};

const BADGE_W: u32 = 112;
const BADGE_H: u32 = 112;

static COUNTDOWN_CANCELLED: AtomicBool = AtomicBool::new(false);

extern "C" fn handle_countdown_signal(_sig: libc::c_int) {
    COUNTDOWN_CANCELLED.store(true, Ordering::SeqCst);
}

struct SignalGuard {
    prev_int: libc::sighandler_t,
    prev_term: libc::sighandler_t,
}

impl Drop for SignalGuard {
    fn drop(&mut self) {
        // Restore prior handlers so subsequent capture/editor sessions keep default Ctrl+C behavior.
        unsafe {
            libc::signal(libc::SIGINT, self.prev_int);
            libc::signal(libc::SIGTERM, self.prev_term);
        }
    }
}

/// Displays a floating click-through HiDPI countdown badge for `seconds` seconds on the focused
/// monitor. Returns `Ok(true)` when completed, or `Ok(false)` if cancelled by signal/compositor.
pub fn run_countdown(seconds: u32) -> Result<bool> {
    if seconds == 0 {
        return Ok(true);
    }
    COUNTDOWN_CANCELLED.store(false, Ordering::SeqCst);
    let _signal_guard = unsafe {
        let handler = handle_countdown_signal as *const () as libc::sighandler_t;
        SignalGuard {
            prev_int: libc::signal(libc::SIGINT, handler),
            prev_term: libc::signal(libc::SIGTERM, handler),
        }
    };
    let clamped = seconds.min(30);
    match run_layer_countdown(clamped) {
        Ok(completed) => Ok(completed),
        Err(_) => {
            let deadline = Instant::now() + Duration::from_secs(u64::from(clamped));
            while Instant::now() < deadline {
                if COUNTDOWN_CANCELLED.load(Ordering::SeqCst) {
                    return Ok(false);
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Ok(true)
        }
    }
}

fn run_layer_countdown(seconds: u32) -> Result<bool> {
    let conn = Connection::connect_to_env().context("Cannot connect to Wayland")?;
    let mut queue = conn.new_event_queue::<CountdownState>();
    let qh = queue.handle();

    let mut state = CountdownState::default();
    let _registry = conn.display().get_registry(&qh, ());
    queue.roundtrip(&mut state)?;
    queue.roundtrip(&mut state)?;

    let (Some(compositor), Some(shm), Some(layer_shell)) = (
        state.compositor.clone(),
        state.shm.clone(),
        state.layer_shell.clone(),
    ) else {
        anyhow::bail!("Layer shell unavailable for countdown badge");
    };

    let focused = crate::platform::compositor::focused_monitor().ok();
    let target_name = focused.as_ref().map(|m| m.name.clone());
    let buffer_scale = focused
        .as_ref()
        .map(|m| m.scale.ceil().clamp(1.0, 4.0) as u32)
        .unwrap_or(1);
    let output = target_name.as_deref().and_then(|name| {
        state
            .outputs
            .iter()
            .find(|(_, n)| n.as_deref() == Some(name))
            .map(|(o, _)| o.clone())
    });

    let surface = compositor.create_surface(&qh, ());
    if buffer_scale > 1 {
        surface.set_buffer_scale(buffer_scale as i32);
    }
    let empty_region = compositor.create_region(&qh, ());
    surface.set_input_region(Some(&empty_region));
    empty_region.destroy();

    let layer_surface = layer_shell.get_layer_surface(
        &surface,
        output.as_ref(),
        Layer::Overlay,
        slate_core::paths::LAYER_COUNTDOWN.into(),
        &qh,
        (),
    );
    layer_surface.set_size(BADGE_W, BADGE_H);
    layer_surface.set_anchor(Anchor::Top);
    layer_surface.set_margin(44, 0, 0, 0);
    layer_surface.set_exclusive_zone(-1);
    layer_surface.set_keyboard_interactivity(KeyboardInteractivity::None);
    surface.commit();

    let wait_deadline = Instant::now() + Duration::from_millis(600);
    while !state.configured && !state.closed && Instant::now() < wait_deadline {
        queue.roundtrip(&mut state)?;
    }
    if state.closed {
        return Ok(false);
    }

    // Double-buffered HiDPI SHM slots prevent mutating pixels while compositor reads them.
    let phys_w = BADGE_W * buffer_scale;
    let phys_h = BADGE_H * buffer_scale;
    let stride = (phys_w * 4) as usize;
    let slot_bytes = stride * (phys_h as usize);
    let shm_file = crate::platform::screen_capture::create_shm_file(slot_bytes * 2)?;
    let mut mmap = unsafe { MmapMut::map_mut(&shm_file)? };
    let pool = shm.create_pool(shm_file.as_fd(), (slot_bytes * 2) as i32, &qh, ());
    let buffers = [
        pool.create_buffer(
            0,
            phys_w as i32,
            phys_h as i32,
            stride as i32,
            wl_shm::Format::Argb8888,
            &qh,
            0usize,
        ),
        pool.create_buffer(
            slot_bytes as i32,
            phys_w as i32,
            phys_h as i32,
            stride as i32,
            wl_shm::Format::Argb8888,
            &qh,
            1usize,
        ),
    ];
    state.buffer_free = [true, true];

    let total = Duration::from_secs(u64::from(seconds));
    let started = Instant::now();
    let mut cancelled = false;
    loop {
        let elapsed = started.elapsed();
        if COUNTDOWN_CANCELLED.load(Ordering::SeqCst) || state.closed {
            cancelled = true;
            break;
        }
        if elapsed >= total {
            break;
        }
        let _ = queue.dispatch_pending(&mut state);
        let _ = conn.flush();
        if let Some(guard) = conn.prepare_read() {
            let mut pfd = libc::pollfd {
                fd: guard.connection_fd().as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            if unsafe { libc::poll(&mut pfd, 1, 0) } > 0 {
                let _ = guard.read();
            }
        }
        let _ = queue.dispatch_pending(&mut state);

        let slot = if state.buffer_free[0] {
            0
        } else if state.buffer_free[1] {
            1
        } else {
            std::thread::sleep(Duration::from_millis(16));
            continue;
        };
        let remaining = total.saturating_sub(elapsed);
        let display_sec = remaining.as_secs_f32().ceil().max(1.0) as u32;
        let frac = 1.0 - (elapsed.as_secs_f32() / total.as_secs_f32()).clamp(0.0, 1.0);

        let slice = &mut mmap[slot * slot_bytes..(slot + 1) * slot_bytes];
        render_countdown_badge(slice, phys_w, phys_h, display_sec, frac);
        state.buffer_free[slot] = false;
        surface.attach(Some(&buffers[slot]), 0, 0);
        surface.damage_buffer(0, 0, phys_w as i32, phys_h as i32);
        surface.commit();
        let _ = queue.flush();
        std::thread::sleep(Duration::from_millis(33));
    }

    // Unmap cleanly before Smart Capture freezes the screen so the badge is never captured.
    surface.attach(None, 0, 0);
    surface.commit();
    layer_surface.destroy();
    for buf in buffers {
        buf.destroy();
    }
    pool.destroy();
    surface.destroy();
    // Wait past compositor `layersOut` animation (~350ms) so the fading badge never enters the capture.
    let _ = queue.roundtrip(&mut state);
    std::thread::sleep(Duration::from_millis(380));
    Ok(!cancelled)
}

/// Renders an optical dark circular dial with a crisp progress ring and numeric digit into ARGB8888.
fn render_countdown_badge(buf: &mut [u8], w: u32, h: u32, digit: u32, progress: f32) {
    buf.fill(0);
    let scale = w as f32 / BADGE_W as f32;
    let cx = w as f32 * 0.5;
    let cy = h as f32 * 0.5;
    let outer_r = 46.0f32 * scale;
    let ring_r = 38.0f32 * scale;
    let ring_half = 3.0f32 * scale;
    let sweep_angle = progress.clamp(0.0, 1.0) * std::f32::consts::TAU;

    for y in 0..h {
        let dy = y as f32 + 0.5 - cy;
        for x in 0..w {
            let dx = x as f32 + 0.5 - cx;
            let dist = (dx * dx + dy * dy).sqrt();
            if dist > outer_r + 1.5 {
                continue;
            }
            // Anti-aliased translucent obsidian lens disc.
            let disc_a = ((outer_r + 0.8 - dist).clamp(0.0, 1.0)) * 0.86;
            let mut r = 24.0f32;
            let mut g = 27.0f32;
            let mut b = 36.0f32;
            let mut a = disc_a;

            // Hairline rim
            let rim_d = (dist - (outer_r - 0.8)).abs();
            if rim_d < 1.2 {
                let k = (1.2 - rim_d) * 0.22;
                r = r * (1.0 - k) + 255.0 * k;
                g = g * (1.0 - k) + 255.0 * k;
                b = b * (1.0 - k) + 255.0 * k;
            }

            // Progress ring track + active cobalt arc starting from 12 o'clock clockwise.
            let ring_d = (dist - ring_r).abs();
            if ring_d < ring_half + 1.0 {
                let ring_aa = ((ring_half + 0.8 - ring_d).clamp(0.0, 1.0)).min(1.0);
                let mut angle = dy.atan2(dx) + std::f32::consts::FRAC_PI_2;
                if angle < 0.0 {
                    angle += std::f32::consts::TAU;
                }
                if angle <= sweep_angle {
                    // Active cobalt progress arc (#4078F2)
                    r = r * (1.0 - ring_aa) + 96.0 * ring_aa;
                    g = g * (1.0 - ring_aa) + 158.0 * ring_aa;
                    b = b * (1.0 - ring_aa) + 255.0 * ring_aa;
                    a = a.max(ring_aa * 0.96);
                } else {
                    let track_k = ring_aa * 0.22;
                    r = r * (1.0 - track_k) + 255.0 * track_k;
                    g = g * (1.0 - track_k) + 255.0 * track_k;
                    b = b * (1.0 - track_k) + 255.0 * track_k;
                }
            }

            let alpha_u8 = (a.clamp(0.0, 1.0) * 255.0).round() as u8;
            let premul = |c: f32| (c * a).clamp(0.0, 255.0).round() as u8;
            let idx = ((y * w + x) * 4) as usize;
            buf[idx] = premul(b);
            buf[idx + 1] = premul(g);
            buf[idx + 2] = premul(r);
            buf[idx + 3] = alpha_u8;
        }
    }

    // Draw HiDPI-scaled rounded digits centered inside the dial.
    let text = digit.to_string();
    let chars: Vec<char> = text.chars().collect();
    let dw = (20.0 * scale).round() as i32;
    let dh = (34.0 * scale).round() as i32;
    let gap = (6.0 * scale).round() as i32;
    let thick = (4.0 * scale).round().max(2.0) as i32;
    let total_w = (chars.len() as i32) * dw + ((chars.len() as i32 - 1).max(0)) * gap;
    let start_x = (w as i32 - total_w) / 2;
    let start_y = (h as i32 - dh) / 2;
    for (i, ch) in chars.iter().enumerate() {
        draw_digit(
            buf,
            w,
            h,
            start_x + (i as i32) * (dw + gap),
            start_y,
            dw,
            dh,
            thick,
            *ch,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_digit(
    buf: &mut [u8],
    w: u32,
    h: u32,
    x0: i32,
    y0: i32,
    dw: i32,
    dh: i32,
    t: i32,
    ch: char,
) {
    // 7 segments with rounded capsule caps for crisp HiDPI legibility.
    let segs: [bool; 7] = match ch {
        '0' => [true, true, true, true, true, true, false],
        '1' => [false, true, true, false, false, false, false],
        '2' => [true, true, false, true, true, false, true],
        '3' => [true, true, true, true, false, false, true],
        '4' => [false, true, true, false, false, true, true],
        '5' => [true, false, true, true, false, true, true],
        '6' => [true, false, true, true, true, true, true],
        '7' => [true, true, true, false, false, false, false],
        '8' => [true, true, true, true, true, true, true],
        '9' => [true, true, true, true, false, true, true],
        _ => [false; 7],
    };
    let mid_y = y0 + dh / 2 - t / 2;
    let rects = [
        (x0 + 1, y0, dw - 2, t),                   // top
        (x0 + dw - t, y0 + 1, t, dh / 2 - 1),      // top-right
        (x0 + dw - t, y0 + dh / 2, t, dh / 2 - 1), // bot-right
        (x0 + 1, y0 + dh - t, dw - 2, t),          // bot
        (x0, y0 + dh / 2, t, dh / 2 - 1),          // bot-left
        (x0, y0 + 1, t, dh / 2 - 1),               // top-left
        (x0 + 1, mid_y, dw - 2, t),                // mid
    ];
    for (on, (rx, ry, rw, rh)) in segs.into_iter().zip(rects) {
        if !on {
            continue;
        }
        let cap_r = (t as f32 * 0.5).max(1.0);
        for py in ry..(ry + rh) {
            if py < 0 || py >= h as i32 {
                continue;
            }
            for px in rx..(rx + rw) {
                if px < 0 || px >= w as i32 {
                    continue;
                }
                // Round capsule ends slightly for cleaner HiDPI presentation.
                let lx = (px - rx) as f32 + 0.5;
                let ly = (py - ry) as f32 + 0.5;
                let dx = (cap_r - lx).max(0.0).max(lx - (rw as f32 - cap_r));
                let dy = (cap_r - ly).max(0.0).max(ly - (rh as f32 - cap_r));
                let dist = (dx * dx + dy * dy).sqrt();
                if dist > cap_r + 0.5 {
                    continue;
                }
                let cov = (cap_r + 0.5 - dist).clamp(0.0, 1.0);
                let idx = ((py as u32 * w + px as u32) * 4) as usize;
                let a = (cov * 255.0).round() as u8;
                let blend = |dst: u8, src: u8| -> u8 {
                    ((src as f32 * cov + dst as f32 * (1.0 - cov)).round() as u32).min(255) as u8
                };
                buf[idx] = blend(buf[idx], 250);
                buf[idx + 1] = blend(buf[idx + 1], 248);
                buf[idx + 2] = blend(buf[idx + 2], 246);
                buf[idx + 3] = buf[idx + 3].max(a);
            }
        }
    }
}

#[derive(Default)]
struct CountdownState {
    compositor: Option<WlCompositor>,
    shm: Option<WlShm>,
    layer_shell: Option<ZwlrLayerShellV1>,
    outputs: Vec<(WlOutput, Option<String>)>,
    configured: bool,
    closed: bool,
    buffer_free: [bool; 2],
}

impl Dispatch<WlRegistry, ()> for CountdownState {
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
                "wl_compositor" => {
                    state.compositor = Some(registry.bind(name, version.min(4), qh, ()));
                }
                "wl_shm" => {
                    state.shm = Some(registry.bind(name, version.min(1), qh, ()));
                }
                "zwlr_layer_shell_v1" => {
                    state.layer_shell = Some(registry.bind(name, version.min(4), qh, ()));
                }
                "wl_output" => {
                    let idx = state.outputs.len();
                    let out = registry.bind(name, version.min(4), qh, idx);
                    state.outputs.push((out, None));
                }
                _ => {}
            }
        }
    }
}

impl Dispatch<WlOutput, usize> for CountdownState {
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
            slot.1 = Some(name);
        }
    }
}

impl Dispatch<ZwlrLayerSurfaceV1, ()> for CountdownState {
    fn event(
        state: &mut Self,
        surface: &ZwlrLayerSurfaceV1,
        event: zwlr_layer_surface_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwlr_layer_surface_v1::Event::Configure { serial, .. } => {
                surface.ack_configure(serial);
                state.configured = true;
            }
            zwlr_layer_surface_v1::Event::Closed => {
                state.closed = true;
            }
            _ => {}
        }
    }
}

impl Dispatch<WlBuffer, usize> for CountdownState {
    fn event(
        state: &mut Self,
        _: &WlBuffer,
        event: wl_buffer::Event,
        slot: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if matches!(event, wl_buffer::Event::Release) && *slot < state.buffer_free.len() {
            state.buffer_free[*slot] = true;
        }
    }
}

wayland_client::delegate_noop!(CountdownState: ignore WlCompositor);
wayland_client::delegate_noop!(CountdownState: ignore WlShm);
wayland_client::delegate_noop!(CountdownState: ignore WlShmPool);
wayland_client::delegate_noop!(CountdownState: ignore WlSurface);
wayland_client::delegate_noop!(CountdownState: ignore WlRegion);
wayland_client::delegate_noop!(CountdownState: ignore ZwlrLayerShellV1);
