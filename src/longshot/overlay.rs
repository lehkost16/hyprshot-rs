use anyhow::{Context, Result};
use std::{
    os::fd::{AsRawFd, BorrowedFd},
    thread,
    time::Duration,
};
use wayland_client::{
    Connection, Dispatch, QueueHandle,
    protocol::{
        wl_buffer::WlBuffer,
        wl_compositor::WlCompositor,
        wl_output::WlOutput,
        wl_region::WlRegion,
        wl_registry::WlRegistry,
        wl_shm::{self, WlShm},
        wl_shm_pool::WlShmPool,
        wl_surface::WlSurface,
    },
};
use wayland_protocols_wlr::layer_shell::v1::client::{
    zwlr_layer_shell_v1::{Layer, ZwlrLayerShellV1},
    zwlr_layer_surface_v1::{Anchor, KeyboardInteractivity, ZwlrLayerSurfaceV1},
};

const PADDING: i32 = 5;
const BORDER_THICK: i32 = 5;

/// Border colour for the selection overlay, per capture kind.
///
/// Unified with Studio semantics: Rose for recording, Cyan-Teal for longshot,
/// keeping channels balanced (`1..=254`) so the ring stays legible over both
/// light and dark surfaces.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BorderColor {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

/// Screen recording border: soft rose matching Studio & floating pill.
pub const BORDER_RECORD: BorderColor = BorderColor {
    r: 228,
    g: 86,
    b: 73,
};

/// Long screenshot border: cyan-teal so both capture modes stay clearly distinct.
pub const BORDER_LONGSHOT: BorderColor = BorderColor {
    r: 16,
    g: 136,
    b: 188,
};

impl BorderColor {
    /// Resolves a CLI kind string into its deterministic default border colour.
    pub fn for_kind(kind: &str) -> Self {
        match kind {
            "longshot" => BORDER_LONGSHOT,
            _ => BORDER_RECORD,
        }
    }

    /// Resolves the active border colour from the detected desktop theme.
    pub fn for_kind_desktop(kind: &str) -> Self {
        let fallback = Self::for_kind(kind);
        let theme = hyshot_editor::ui::theme::StudioTheme::detect();
        if !theme.is_dark && theme.accent == hyshot_editor::ui::theme::ACCENT_BLUE {
            return fallback;
        }
        let hex = match kind {
            "longshot" => theme.teal,
            _ => theme.danger,
        };
        Self {
            r: (((hex >> 16) & 0xFF) as u8).clamp(1, 254),
            g: (((hex >> 8) & 0xFF) as u8).clamp(1, 254),
            b: ((hex & 0xFF) as u8).clamp(1, 254),
        }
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
    pub color: BorderColor,
    pub debug: bool,
}

#[derive(Clone, Copy)]
struct Rect {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
}

#[derive(Clone, Copy)]
struct BorderTarget {
    surface_w: i32,
    surface_h: i32,
    rect: Rect,
    scale: f64,
}

#[derive(Debug)]
struct OutputKey(usize);

struct OutputEntry {
    output: WlOutput,
    name: Option<String>,
    pos_x: Option<i32>,
    pos_y: Option<i32>,
    scale: i32,
    mode_width: Option<i32>,
    mode_height: Option<i32>,
}

struct State {
    compositor: Option<WlCompositor>,
    shm: Option<WlShm>,
    layer_shell: Option<ZwlrLayerShellV1>,
    outputs: Vec<OutputEntry>,
    surface: Option<SurfaceEntry>,
    configured: bool,
    configured_w: Option<u32>,
    configured_h: Option<u32>,
}

struct SurfaceEntry {
    surface: WlSurface,
    _layer_surface: ZwlrLayerSurfaceV1,
    buffer: WlBuffer,
    _shm_file: std::fs::File,
    mmap: memmap2::MmapMut,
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
                "wl_output" => {
                    let idx = state.outputs.len();
                    let output =
                        registry.bind::<WlOutput, _, _>(name, version.min(4), qh, OutputKey(idx));
                    state.outputs.push(OutputEntry {
                        output,
                        name: None,
                        pos_x: None,
                        pos_y: None,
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
                wayland_client::protocol::wl_output::Event::Geometry { x, y, .. } => {
                    entry.pos_x = Some(x);
                    entry.pos_y = Some(y);
                }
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
                        wayland_client::WEnum::Value(f) => {
                            f.contains(wayland_client::protocol::wl_output::Mode::Current)
                        }
                        wayland_client::WEnum::Unknown(_) => false,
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

impl Dispatch<ZwlrLayerSurfaceV1, ()> for State {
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
                width,
                height,
            } => {
                surface.ack_configure(serial);
                state.configured = true;
                state.configured_w = Some(width);
                state.configured_h = Some(height);
            }
            wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_surface_v1::Event::Closed => {
                state.configured = false;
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

/// Geometry of the border ring, extracted so damage accounting and drawing
/// always agree. No drawing behaviour depends on this being separate.
struct BorderGeometry {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
    thick: i32,
}

fn border_geometry(target: &BorderTarget) -> Option<BorderGeometry> {
    let thick = ((BORDER_THICK as f64) * target.scale).round() as i32;
    let padding = ((PADDING as f64) * target.scale).round() as i32;

    let left = ((target.rect.x as f64 * target.scale) as i32 - padding).max(0);
    let right = (((target.rect.x + target.rect.w) as f64 * target.scale) as i32 + padding)
        .min(target.surface_w);
    let top = ((target.rect.y as f64 * target.scale) as i32 - padding).max(0);
    let bottom = (((target.rect.y + target.rect.h) as f64 * target.scale) as i32 + padding)
        .min(target.surface_h);

    if left >= right || top >= bottom {
        return None;
    }
    Some(BorderGeometry {
        left,
        top,
        right,
        bottom,
        thick,
    })
}

fn draw_selection_border(mmap: &mut [u8], target: BorderTarget, color: BorderColor, alpha: u8) {
    let Some(geo) = border_geometry(&target) else {
        return;
    };
    let span_x = geo.right - geo.left;
    let span_y = geo.bottom - geo.top;
    let band = geo.thick.min(span_x).min(span_y);
    if band <= 0 {
        return;
    }

    let radius = band as f32;
    let corner_boost_len = (16.0 * target.scale).round() as i32;
    let inner_x0 = (target.rect.x as f64 * target.scale).floor() as i32;
    let inner_y0 = (target.rect.y as f64 * target.scale).floor() as i32;
    let inner_x1 = ((target.rect.x + target.rect.w) as f64 * target.scale).ceil() as i32;
    let inner_y1 = ((target.rect.y + target.rect.h) as f64 * target.scale).ceil() as i32;

    let write_pixel = |mmap: &mut [u8], x: i32, y: i32| {
        // Never paint inside the captured region even when the selection touches monitor edges.
        if x >= inner_x0 && x < inner_x1 && y >= inner_y0 && y < inner_y1 {
            return;
        }
        let dl = x - geo.left;
        let dr = geo.right - 1 - x;
        let dt = y - geo.top;
        let db = geo.bottom - 1 - y;
        let min_edge = dl.min(dr).min(dt).min(db);
        if min_edge >= band {
            return;
        }

        // Round the outer corner arc strictly inside `[0..band, 0..band]` so every
        // drawn pixel remains inside the 4 damage strips.
        let cx = dl.min(dr);
        let cy = dt.min(db);
        let mut coverage = 1.0f32;
        let mut is_outer_rim = min_edge == 0;
        if cx < band && cy < band {
            let dx = radius - (cx as f32 + 0.5);
            let dy = radius - (cy as f32 + 0.5);
            let dist = (dx * dx + dy * dy).sqrt();
            if dist > radius + 0.45 {
                return;
            }
            if dist > radius - 0.55 {
                coverage = (radius + 0.45 - dist).clamp(0.0, 1.0);
                is_outer_rim = true;
            } else if dist > radius - 1.35 {
                is_outer_rim = true;
            }
        }

        // L-shaped corner accents hold stronger alpha than side spans for instant legibility.
        let in_corner_bracket = (dl < corner_boost_len || dr < corner_boost_len)
            && (dt < corner_boost_len || db < corner_boost_len);
        let base_alpha = if in_corner_bracket {
            alpha.max(230)
        } else {
            alpha
        };

        // 1px dark contrast outer hairline keeps colored selection crisp against light walls.
        let (cr, cg, cb, eff_alpha) = if is_outer_rim && band >= 3 {
            let rim_a = ((base_alpha as f32 * 0.45 * coverage).round() as u32).min(255) as u8;
            (22u8, 24u8, 30u8, rim_a)
        } else {
            let eff_a = ((base_alpha as f32 * coverage).round() as u32).min(255) as u8;
            (color.r, color.g, color.b, eff_a)
        };

        let scale_alpha = |c: u8| ((c as u32 * eff_alpha as u32) / 255) as u8;
        let off = ((y * target.surface_w + x) * 4) as usize;
        if off + 3 < mmap.len() {
            mmap[off] = scale_alpha(cb);
            mmap[off + 1] = scale_alpha(cg);
            mmap[off + 2] = scale_alpha(cr);
            mmap[off + 3] = eff_alpha;
        }
    };

    for y in geo.top..(geo.top + band) {
        for x in geo.left..geo.right {
            write_pixel(mmap, x, y);
        }
    }
    let bot_start = (geo.bottom - band).max(geo.top + band);
    for y in bot_start..geo.bottom {
        for x in geo.left..geo.right {
            write_pixel(mmap, x, y);
        }
    }
    let left_end = (geo.left + band).min(geo.right);
    let right_start = (geo.right - band).max(left_end);
    for y in (geo.top + band)..bot_start {
        for x in geo.left..left_end {
            write_pixel(mmap, x, y);
        }
        for x in right_start..geo.right {
            write_pixel(mmap, x, y);
        }
    }
}

pub fn run_overlay(options: OverlayOptions) -> Result<()> {
    let conn = Connection::connect_to_env().context("Failed to connect to Wayland")?;
    let mut event_queue = conn.new_event_queue();
    let qh = event_queue.handle();

    let _registry = conn.display().get_registry(&qh, ());

    let mut state = State {
        compositor: None,
        shm: None,
        layer_shell: None,
        outputs: Vec::new(),
        surface: None,
        configured: false,
        configured_w: None,
        configured_h: None,
    };

    event_queue
        .roundtrip(&mut state)
        .context("Failed to initialize Wayland globals")?;

    // Perform roundtrip again to ensure output metadata is received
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

    // Find the matching output by name or fallback to first
    let (output_wl, scale_int, mode_width, mode_height) = {
        let output_entry = state
            .outputs
            .iter()
            .find(|o| o.name.as_deref() == Some(options.monitor.as_str()))
            .or_else(|| state.outputs.first())
            .context("No outputs found")?;
        (
            output_entry.output.clone(),
            output_entry.scale.max(1),
            output_entry.mode_width,
            output_entry.mode_height,
        )
    };

    // Calculate margins relative to output top-left using passed active monitor coordinates
    let rect = Rect {
        x: options.x - options.output_x,
        y: options.y - options.output_y,
        w: options.w,
        h: options.h,
    };

    // Create layer surface
    let surface = compositor.create_surface(&qh, ());
    let layer_surface = layer_shell.get_layer_surface(
        &surface,
        Some(&output_wl),
        Layer::Overlay,
        "shot-overlay".to_string(),
        &qh,
        (),
    );

    // Full screen overlay
    layer_surface.set_anchor(Anchor::Top | Anchor::Bottom | Anchor::Left | Anchor::Right);
    layer_surface.set_keyboard_interactivity(KeyboardInteractivity::None);
    layer_surface.set_exclusive_zone(-1);

    // Set mouse pass-through: empty input region
    let input_region = compositor.create_region(&qh, ());
    surface.set_input_region(Some(&input_region));

    surface.commit();
    event_queue
        .roundtrip(&mut state)
        .context("Failed to configure overlay surface")?;

    // The compositor configures the layer surface at logical pixel dimensions (e.g. 2048x1280).
    // The buffer MUST match these logical dimensions exactly — if we provide a larger buffer
    // (e.g. 2560x1600 physical) with buffer_scale=1, the compositor sees a 2560x1600 logical
    // surface on a 2048x1280 configured surface and ignores the content.
    //
    // Correct approach: use logical dimensions as buffer size, draw at logical coords.
    // The compositor handles upscaling to physical pixels internally (fractional scale).
    let w_buf = state
        .configured_w
        .filter(|&w| w > 0)
        .map(|w| w as i32)
        .or_else(|| mode_width.map(|mw| if scale_int > 0 { mw / scale_int } else { mw }))
        .unwrap_or(1920);
    let h_buf = state
        .configured_h
        .filter(|&h| h > 0)
        .map(|h| h as i32)
        .or_else(|| mode_height.map(|mh| if scale_int > 0 { mh / scale_int } else { mh }))
        .unwrap_or(1080);

    if options.debug {
        let _ = std::fs::write(
            crate::utils::runtime_state_path("overlay-debug.log"),
            format!(
                "buf={w_buf}x{h_buf} mode={:?}x{:?} scale_int={scale_int} logical_scale={} rx={} ry={} w={} h={}\n",
                mode_width, mode_height, options.scale, rect.x, rect.y, rect.w, rect.h
            ),
        );
    }

    let stride = w_buf * 4;
    let size = (stride * h_buf) as usize;

    // Create memfd-backed SHM buffer so SIGTERM termination never leaks /tmp files.
    let shm_file = crate::screen_capture::create_shm_file(size)
        .context("Failed to create memfd shm for overlay")?;
    let mmap = unsafe { memmap2::MmapMut::map_mut(&shm_file).context("Failed to map shm")? };

    let pool = shm.create_pool(
        unsafe { BorrowedFd::borrow_raw(shm_file.as_raw_fd()) },
        size as i32,
        &qh,
        (),
    );
    let buffer = pool.create_buffer(0, w_buf, h_buf, stride, wl_shm::Format::Argb8888, &qh, ());
    pool.destroy();

    // buffer_scale stays at 1 (default) — buffer is in logical pixels
    // compositor upscales to physical internally

    state.surface = Some(SurfaceEntry {
        surface,
        _layer_surface: layer_surface,
        buffer,
        _shm_file: shm_file,
        mmap,
    });

    let surface_entry = state.surface.as_mut().unwrap();
    // Draw the border once at full opacity to populate the buffer cleanly
    // before the first commit — avoids race between compositor read and our write
    draw_selection_border(
        &mut surface_entry.mmap,
        BorderTarget {
            surface_w: w_buf,
            surface_h: h_buf,
            rect,
            scale: 1.0,
        },
        options.color,
        255,
    );
    surface_entry
        .surface
        .attach(Some(&surface_entry.buffer), 0, 0);
    surface_entry.surface.damage_buffer(0, 0, w_buf, h_buf);
    surface_entry.surface.commit();
    conn.flush().ok();

    // Animation loop: update alpha in border pixels only (no full clear = no race condition)
    let start_time = std::time::Instant::now();
    loop {
        let elapsed = start_time.elapsed().as_secs_f32();
        // Calm pulse between ~145 and 255 so the active frame always reads clearly.
        let alpha = (((elapsed * 2.0 * std::f32::consts::PI * 1.4).sin() + 1.0) * 0.5 * 110.0
            + 145.0) as u8;

        let surface_entry = state.surface.as_mut().unwrap();
        let target = BorderTarget {
            surface_w: w_buf,
            surface_h: h_buf,
            rect,
            scale: 1.0,
        };
        draw_selection_border(&mut surface_entry.mmap, target, options.color, alpha);

        // Damage only the border ring. The selection interior is transparent,
        // so declaring full-surface damage made the compositor re-blend an
        // entire fullscreen layer every frame — that is what made pointer
        // motion stutter while picking a region.
        if let Some(geo) = border_geometry(&target) {
            let span_x = geo.right - geo.left;
            let span_y = geo.bottom - geo.top;
            let band = geo.thick.min(span_x).min(span_y);
            if band > 0 {
                surface_entry
                    .surface
                    .damage_buffer(geo.left, geo.top, span_x, band);
                surface_entry
                    .surface
                    .damage_buffer(geo.left, geo.bottom - band, span_x, band);
                surface_entry
                    .surface
                    .damage_buffer(geo.left, geo.top, band, span_y);
                surface_entry
                    .surface
                    .damage_buffer(geo.right - band, geo.top, band, span_y);
            }
        }
        surface_entry.surface.commit();
        if conn.flush().is_err() {
            break;
        }

        // Non-blocking socket read so compositor Closed / disconnect events exit cleanly.
        if let Some(guard) = conn.prepare_read() {
            let mut pfd = libc::pollfd {
                fd: guard.connection_fd().as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            let ready = unsafe { libc::poll(&mut pfd, 1, 0) };
            if ready > 0 && guard.read().is_err() {
                break;
            }
        }
        if event_queue.dispatch_pending(&mut state).is_err() || !state.configured {
            break;
        }

        // ~10 FPS is plenty for a breathing outline.
        thread::sleep(Duration::from_millis(100));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(x: i32, y: i32, w: i32, h: i32, sw: i32, sh: i32) -> BorderTarget {
        BorderTarget {
            surface_w: sw,
            surface_h: sh,
            rect: Rect { x, y, w, h },
            scale: 1.0,
        }
    }

    /// Every pixel the draw pass touches must fall inside a damaged rectangle,
    /// otherwise the outline leaves stale trails on screen.
    #[test]
    fn damage_ring_covers_every_drawn_pixel() {
        let t = target(100, 80, 400, 300, 1920, 1080);
        let mut buf = vec![0u8; (t.surface_w * t.surface_h * 4) as usize];
        draw_selection_border(&mut buf, t, BORDER_RECORD, 255);

        let geo = border_geometry(&t).expect("geometry");
        let span_x = geo.right - geo.left;
        let span_y = geo.bottom - geo.top;
        let band = geo.thick.min(span_x).min(span_y);

        let mut covered = vec![false; (t.surface_w * t.surface_h) as usize];
        let mut mark = |x: i32, y: i32, w: i32, h: i32| {
            for yy in y..(y + h).min(t.surface_h) {
                for xx in x..(x + w).min(t.surface_w) {
                    if xx >= 0 && yy >= 0 {
                        covered[(yy * t.surface_w + xx) as usize] = true;
                    }
                }
            }
        };
        mark(geo.left, geo.top, span_x, band);
        mark(geo.left, geo.bottom - band, span_x, band);
        mark(geo.left, geo.top, band, span_y);
        mark(geo.right - band, geo.top, band, span_y);

        for i in 0..covered.len() {
            if buf[i * 4 + 3] != 0 {
                assert!(covered[i], "pixel {i} drawn but not damaged");
            }
        }
    }

    /// Full-surface damage caused the pointer stutter; the ring must stay a
    /// small fraction of the surface.
    #[test]
    fn damage_ring_is_a_small_fraction_of_full_surface() {
        let t = target(0, 0, 1920, 1080, 1920, 1080);
        let geo = border_geometry(&t).expect("geometry");
        let span_x = geo.right - geo.left;
        let span_y = geo.bottom - geo.top;
        let band = geo.thick.min(span_x).min(span_y);

        let ring = 2 * span_x * band + 2 * band * span_y;
        let full = t.surface_w * t.surface_h;
        assert!(
            ring * 20 < full,
            "ring damage {ring} should be under 5% of {full}"
        );
    }

    #[test]
    fn off_surface_selection_has_no_geometry_and_draws_nothing() {
        let t = target(5000, 5000, 100, 100, 1920, 1080);
        assert!(border_geometry(&t).is_none());
        let mut buf = vec![0u8; (t.surface_w * t.surface_h * 4) as usize];
        draw_selection_border(&mut buf, t, BORDER_RECORD, 255);
        assert!(buf.iter().all(|b| *b == 0));
    }

    #[test]
    fn geometry_stays_inside_the_surface() {
        let t = target(-50, -50, 300, 300, 1920, 1080);
        let geo = border_geometry(&t).expect("geometry");
        assert!(geo.left >= 0 && geo.top >= 0);
        assert!(geo.right <= t.surface_w && geo.bottom <= t.surface_h);
    }

    /// The border must actually carry the requested colour, in premultiplied
    /// ARGB8888 byte order. A wrong channel order still produces "a colour",
    /// so only an exact byte check catches it.
    #[test]
    fn border_writes_requested_colour_premultiplied() {
        let t = target(100, 80, 400, 300, 800, 600);
        let mut buf = vec![0u8; (t.surface_w * t.surface_h * 4) as usize];
        draw_selection_border(&mut buf, t, BORDER_RECORD, 255);

        let geo = border_geometry(&t).expect("geometry");
        let mid_x = (geo.left + geo.right) / 2;
        let core_y = geo.top + geo.thick / 2;
        let off = ((core_y * t.surface_w + mid_x) * 4) as usize;
        assert_eq!(buf[off], BORDER_RECORD.b, "blue channel");
        assert_eq!(buf[off + 1], BORDER_RECORD.g, "green channel");
        assert_eq!(buf[off + 2], BORDER_RECORD.r, "red channel");
        assert_eq!(buf[off + 3], 255, "alpha");
    }

    /// At partial alpha every channel scales with it. Getting this wrong is
    /// invisible on white backgrounds and glaringly wrong on dark ones.
    #[test]
    fn border_alpha_premultiplies_all_channels() {
        let t = target(100, 80, 400, 300, 800, 600);
        let mut buf = vec![0u8; (t.surface_w * t.surface_h * 4) as usize];
        let alpha = 128u8;
        draw_selection_border(&mut buf, t, BORDER_RECORD, alpha);

        let geo = border_geometry(&t).expect("geometry");
        let mid_x = (geo.left + geo.right) / 2;
        let core_y = geo.top + geo.thick / 2;
        let off = ((core_y * t.surface_w + mid_x) * 4) as usize;
        let expect = |c: u8| ((c as u32 * alpha as u32) / 255) as u8;
        assert_eq!(buf[off], expect(BORDER_RECORD.b));
        assert_eq!(buf[off + 1], expect(BORDER_RECORD.g));
        assert_eq!(buf[off + 2], expect(BORDER_RECORD.r));
        assert_eq!(buf[off + 3], alpha);
    }

    /// Recording and long screenshot must not share a colour, otherwise the
    /// distinction the colour exists for is lost.
    #[test]
    fn capture_kinds_have_distinct_colours() {
        assert_ne!(BORDER_RECORD, BORDER_LONGSHOT);
        assert_eq!(BorderColor::for_kind("record"), BORDER_RECORD);
        assert_eq!(BorderColor::for_kind("longshot"), BORDER_LONGSHOT);
        // Unknown values must not draw something unexpected.
        assert_eq!(BorderColor::for_kind("bogus"), BORDER_RECORD);
    }

    /// Pure saturated primaries read as alarms rather than selections, and the
    /// old #FF0000 in particular. Guard against regressing back to it.
    #[test]
    fn edge_touching_selection_never_draws_inside_capture_rect() {
        let t = target(0, 0, 400, 300, 1920, 1080);
        let mut buf = vec![0u8; (t.surface_w * t.surface_h * 4) as usize];
        draw_selection_border(&mut buf, t, BORDER_RECORD, 255);
        for y in 0..300 {
            for x in 0..400 {
                let alpha = buf[((y * t.surface_w + x) * 4 + 3) as usize];
                assert_eq!(alpha, 0, "border bled into capture rect at ({x},{y})");
            }
        }
        // Outside right/bottom edges still render the border ring.
        let right_edge_alpha = buf[((150 * t.surface_w + 402) * 4 + 3) as usize];
        assert!(right_edge_alpha > 0, "outer right border should be drawn");
    }

    #[test]
    fn border_colours_are_not_harsh_primaries() {
        for c in [BORDER_RECORD, BORDER_LONGSHOT] {
            let max = c.r.max(c.g).max(c.b);
            let min = c.r.min(c.g).min(c.b);
            assert!(max < 255, "no channel may be fully saturated: {c:?}");
            assert!(min > 0, "no channel may be fully off: {c:?}");
        }
    }
}
