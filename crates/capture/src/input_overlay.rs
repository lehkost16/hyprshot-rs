//! High-DPI `tiny-skia` + `cosmic-text` renderer for the recording input overlay
//! (`slate input-overlay`): smooth pointer motion trail + click ripple feedback
//! anywhere in the recording region, plus a keyboard-only keycap capsule at the bottom.
//! Outputs premultiplied Wayland `ARGB8888` (`[B, G, R, A]` on little-endian) bytes.

use slate_ui::renderer::{build_rounded_rect_path, measure_text_size, render_text_at};
use slate_ui::ui::theme::{self, R_CARD, StudioTheme};
use tiny_skia::{Color, FillRule, Paint, PathBuilder, Pixmap, Stroke, Transform};

#[derive(Clone, Copy)]
struct OverlayPalette {
    is_dark: bool,
    capsule_bg: Color,
    capsule_border: Color,
    key_bg: Color,
    key_border: Color,
    key_lip: Color,
    key_fg: [u8; 4],
    plus_fg: [u8; 4],
    accent_rgb: (u8, u8, u8),
    accent_fill: Color,
    accent_border: Color,
    accent_fg: [u8; 4],
    active_badge_fg: [u8; 4],
    inactive_badge_fg: [u8; 4],
    click_right_rgb: (u8, u8, u8),
    click_middle_rgb: (u8, u8, u8),
}

fn hex_to_tuple(hex: u32) -> (u8, u8, u8) {
    (
        ((hex >> 16) & 0xFF) as u8,
        ((hex >> 8) & 0xFF) as u8,
        (hex & 0xFF) as u8,
    )
}

fn hex_to_color(hex: u32, a: u8) -> Color {
    let (r, g, b) = hex_to_tuple(hex);
    Color::from_rgba8(r, g, b, a)
}

fn overlay_palette() -> OverlayPalette {
    static PALETTE: std::sync::OnceLock<OverlayPalette> = std::sync::OnceLock::new();
    *PALETTE.get_or_init(|| {
        let t = StudioTheme::detect_with_ui_scale();
        let accent_fg_hex = t.accent_fg_safe();
        let key_hex = if t.is_dark { t.bg_sidebar } else { t.bg_canvas };
        OverlayPalette {
            is_dark: t.is_dark,
            capsule_bg: hex_to_color(t.bg_surface, if t.is_dark { 240 } else { 246 }),
            capsule_border: hex_to_color(t.text_primary, if t.is_dark { 38 } else { 34 }),
            key_bg: hex_to_color(key_hex, 255),
            key_border: hex_to_color(t.text_primary, if t.is_dark { 40 } else { 36 }),
            key_lip: hex_to_color(t.text_primary, if t.is_dark { 26 } else { 28 }),
            key_fg: theme::rgb_u32_to_rgba_u8(t.text_primary),
            plus_fg: theme::rgb_u32_to_rgba_u8(t.text_muted),
            accent_rgb: hex_to_tuple(t.accent),
            accent_fill: hex_to_color(t.accent, 255),
            accent_border: hex_to_color(theme::mix_rgb(t.accent, accent_fg_hex, 0.22), 200),
            accent_fg: theme::rgb_u32_to_rgba_u8(accent_fg_hex),
            active_badge_fg: theme::rgb_u32_to_rgba_u8(theme::mix_rgb(
                accent_fg_hex,
                t.accent,
                0.18,
            )),
            inactive_badge_fg: theme::rgb_u32_to_rgba_u8(t.accent),
            click_right_rgb: hex_to_tuple(t.amber),
            click_middle_rgb: hex_to_tuple(t.teal),
        }
    })
}

pub const INPUT_OVERLAY_LOGICAL_HEIGHT: u32 = 72;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum KeyOverlayPosition {
    BottomLeft,
    #[default]
    BottomCenter,
    BottomRight,
}

impl KeyOverlayPosition {
    pub fn from_key(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "bottom-left" | "left" => Self::BottomLeft,
            "bottom-right" | "right" => Self::BottomRight,
            _ => Self::BottomCenter,
        }
    }

    pub fn as_key(self) -> &'static str {
        match self {
            Self::BottomLeft => "bottom-left",
            Self::BottomCenter => "bottom-center",
            Self::BottomRight => "bottom-right",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeycapItem {
    pub label: String,
    pub active: bool,
    pub count: u32,
    pub join_plus_after: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseScrollDir {
    Up,
    Down,
    Left,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClickFeedbackKind {
    Left,
    Right,
    Middle,
}

impl ClickFeedbackKind {
    fn accent_rgb(self) -> (u8, u8, u8) {
        let pal = overlay_palette();
        match self {
            Self::Left => pal.accent_rgb,
            Self::Right => pal.click_right_rgb,
            Self::Middle => pal.click_middle_rgb,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CursorTrailPoint {
    /// Recording-region local logical coordinates.
    pub x: f32,
    pub y: f32,
    /// Normalized age `0.0` (newest cursor head) .. `1.0` (faded tail).
    pub age: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ClickRipple {
    pub x: f32,
    pub y: f32,
    pub kind: ClickFeedbackKind,
    /// Normalized animation progress `0.0` (impact) .. `1.0` (dissipated).
    pub progress: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CursorHighlight {
    pub x: f32,
    pub y: f32,
    pub kind: ClickFeedbackKind,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct InputOverlayFrame {
    pub keycaps: Vec<KeycapItem>,
    /// Independent opacity for the bottom keyboard-only capsule (`0.0..=1.0`).
    pub opacity: f32,
    pub align: KeyOverlayPosition,
    /// Ordered oldest -> newest pointer samples in recording-local logical pixels.
    pub trail: Vec<CursorTrailPoint>,
    /// Expanding click ripple rings in recording-local logical pixels.
    pub ripples: Vec<ClickRipple>,
    /// Subtle held-button halo around the live cursor while dragging/pressing.
    pub cursor_hold: Option<CursorHighlight>,
}

impl InputOverlayFrame {
    pub fn has_visible_keys(&self) -> bool {
        !self.keycaps.is_empty() && self.opacity > 0.005
    }

    pub fn is_empty(&self) -> bool {
        !self.has_visible_keys()
            && self.trail.len() < 2
            && self.ripples.is_empty()
            && self.cursor_hold.is_none()
    }
}

struct MeasuredKeycap<'a> {
    item: &'a KeycapItem,
    label_w: f32,
    badge_text: Option<String>,
    badge_w: f32,
    cap_w: f32,
}

/// Renders pointer motion trail, click ripples, and the bottom keyboard-only keycap capsule
/// into premultiplied Wayland `ARGB8888` (`[B, G, R, A]` on LE) bytes.
pub fn render_input_overlay_frame(
    frame: &InputOverlayFrame,
    phys_w: u32,
    phys_h: u32,
    scale: f32,
) -> Vec<u8> {
    let byte_len = (phys_w as usize)
        .saturating_mul(phys_h as usize)
        .saturating_mul(4);
    if byte_len == 0 || frame.is_empty() {
        return vec![0u8; byte_len];
    }
    let Some(mut pixmap) = Pixmap::new(phys_w, phys_h) else {
        return vec![0u8; byte_len];
    };

    let s = scale.clamp(1.0, 4.0);

    // Layer 1: Smooth tapered mouse motion trail.
    if frame.trail.len() >= 2 {
        draw_cursor_trail(&mut pixmap, &frame.trail, s);
    }

    // Layer 2: Held mouse button press halo.
    if let Some(hold) = frame.cursor_hold {
        draw_cursor_hold(&mut pixmap, hold, s);
    }

    // Layer 3: Expanding click ripple feedback rings.
    for ripple in &frame.ripples {
        draw_click_ripple(&mut pixmap, *ripple, s);
    }

    // Layer 4: Keyboard-only keycap capsule docked near the bottom of the recording area.
    if frame.has_visible_keys() {
        draw_keyboard_capsule(&mut pixmap, frame, phys_w, phys_h, s);
    }

    pixmap_to_wayland_argb8888(&pixmap)
}

/// Applies 2-pass interior Laplacian smoothing (pinning tail and head for zero tip lag)
/// followed by Catmull-Rom spline subdivision so fast sweeps form one silky spine.
fn build_smooth_trail_samples(trail: &[CursorTrailPoint]) -> Vec<CursorTrailPoint> {
    let count = trail.len();
    if count <= 2 {
        return trail.to_vec();
    }
    let mut pts = trail.to_vec();
    for _ in 0..2 {
        let prev = pts.clone();
        for i in 1..count - 1 {
            pts[i] = CursorTrailPoint {
                x: prev[i - 1].x * 0.25 + prev[i].x * 0.5 + prev[i + 1].x * 0.25,
                y: prev[i - 1].y * 0.25 + prev[i].y * 0.5 + prev[i + 1].y * 0.25,
                age: prev[i - 1].age * 0.25 + prev[i].age * 0.5 + prev[i + 1].age * 0.25,
            };
        }
    }

    let mut out = Vec::with_capacity(count * 5);
    out.push(pts[0]);
    for i in 0..count - 1 {
        let p0 = if i == 0 { pts[0] } else { pts[i - 1] };
        let p1 = pts[i];
        let p2 = pts[i + 1];
        let p3 = if i + 2 < count {
            pts[i + 2]
        } else {
            pts[count - 1]
        };
        let dist = (p2.x - p1.x).hypot(p2.y - p1.y);
        let substeps = (dist / 3.0).ceil().clamp(2.0, 10.0) as usize;
        for step in 1..=substeps {
            let t = step as f32 / substeps as f32;
            let t2 = t * t;
            let t3 = t2 * t;
            let cr = |a: f32, b: f32, c: f32, d: f32| {
                0.5 * ((2.0 * b)
                    + (-a + c) * t
                    + (2.0 * a - 5.0 * b + 4.0 * c - d) * t2
                    + (-a + 3.0 * b - 3.0 * c + d) * t3)
            };
            out.push(CursorTrailPoint {
                x: cr(p0.x, p1.x, p2.x, p3.x),
                y: cr(p0.y, p1.y, p2.y, p3.y),
                age: (p1.age + (p2.age - p1.age) * t).clamp(0.0, 1.0),
            });
        }
    }
    out
}

/// Builds a single closed polygon whose half-width tapers smoothly from `0.0` at the tail
/// to `max_half_w` at the rounded head, eliminating overlapping segment joints completely.
fn build_tapered_ribbon_path(
    samples: &[CursorTrailPoint],
    max_half_w: f32,
    scale: f32,
) -> Option<tiny_skia::Path> {
    let n = samples.len();
    if n < 2 || max_half_w <= 0.1 {
        return None;
    }

    let mut left_pts = Vec::with_capacity(n);
    let mut right_pts = Vec::with_capacity(n);
    let mut head_tx = 1.0f32;
    let mut head_ty = 0.0f32;
    let denom = (n - 1) as f32;

    for i in 0..n {
        let p = samples[i];
        let (dx, dy) = if i == 0 {
            (samples[1].x - p.x, samples[1].y - p.y)
        } else if i + 1 == n {
            (p.x - samples[i - 1].x, p.y - samples[i - 1].y)
        } else {
            (
                samples[i + 1].x - samples[i - 1].x,
                samples[i + 1].y - samples[i - 1].y,
            )
        };
        let len = dx.hypot(dy);
        let (tx, ty) = if len > 1e-4 {
            (dx / len, dy / len)
        } else {
            (head_tx, head_ty)
        };
        head_tx = tx;
        head_ty = ty;
        let nx = -ty;
        let ny = tx;
        let u = (i as f32 / denom).clamp(0.0, 1.0);
        let hw = max_half_w * u.powf(1.05);
        let sx = p.x * scale;
        let sy = p.y * scale;
        left_pts.push((sx + nx * hw, sy + ny * hw));
        right_pts.push((sx - nx * hw, sy - ny * hw));
    }

    let mut pb = PathBuilder::new();
    pb.move_to(left_pts[0].0, left_pts[0].1);
    for &(lx, ly) in &left_pts[1..] {
        pb.line_to(lx, ly);
    }

    // Semicircular rounded head cap from left normal (+90°) through tangent (0°) to right (-90°).
    let head = samples[n - 1];
    let hx = head.x * scale;
    let hy = head.y * scale;
    let lnx = -head_ty;
    let lny = head_tx;
    const CAP_STEPS: usize = 7;
    for step in 1..CAP_STEPS {
        let angle = (step as f32 / CAP_STEPS as f32) * std::f32::consts::PI;
        let cos_a = angle.cos();
        let sin_a = angle.sin();
        let ox = (lnx * cos_a + head_tx * sin_a) * max_half_w;
        let oy = (lny * cos_a + head_ty * sin_a) * max_half_w;
        pb.line_to(hx + ox, hy + oy);
    }

    for &(rx, ry) in right_pts.iter().rev() {
        pb.line_to(rx, ry);
    }
    pb.close();
    pb.finish()
}

fn draw_cursor_trail(pixmap: &mut Pixmap, trail: &[CursorTrailPoint], scale: f32) {
    let samples = build_smooth_trail_samples(trail);
    let n = samples.len();
    if n < 2 {
        return;
    }
    let head_fresh = (1.0 - samples[n - 1].age.clamp(0.0, 1.0)).powf(1.2);
    if head_fresh <= 0.03 {
        return;
    }

    let (r, g, b) = overlay_palette().accent_rgb;
    let i_lead = (n as f32 * 0.48).floor() as usize;

    // Clean drafting-ink tapered spine (no neon multi-layer cyan glow halo).
    for (slice, max_half_w, base_alpha) in [
        (&samples[..], 3.0 * scale, 68.0f32),
        (&samples[i_lead.min(n - 2)..], 1.5 * scale, 148.0f32),
    ] {
        if let Some(path) = build_tapered_ribbon_path(slice, max_half_w, scale) {
            let alpha = (base_alpha * head_fresh).round().clamp(1.0, 255.0) as u8;
            let mut paint = Paint::default();
            paint.set_color(Color::from_rgba8(r, g, b, alpha));
            paint.anti_alias = true;
            pixmap.fill_path(
                &path,
                &paint,
                FillRule::Winding,
                Transform::identity(),
                None,
            );
        }
    }
}

fn draw_cursor_hold(pixmap: &mut Pixmap, hold: CursorHighlight, scale: f32) {
    let cx = hold.x * scale;
    let cy = hold.y * scale;
    let (r, g, b) = hold.kind.accent_rgb();
    let radius = 10.0 * scale;
    let mut pb = PathBuilder::new();
    pb.push_circle(cx, cy, radius);
    if let Some(circle) = pb.finish() {
        let mut fill = Paint::default();
        fill.set_color(Color::from_rgba8(r, g, b, 18));
        fill.anti_alias = true;
        pixmap.fill_path(
            &circle,
            &fill,
            FillRule::Winding,
            Transform::identity(),
            None,
        );

        let mut rim = Paint::default();
        rim.set_color(Color::from_rgba8(r, g, b, 165));
        rim.anti_alias = true;
        let stroke = Stroke {
            width: (1.25 * scale).max(1.0),
            ..Default::default()
        };
        pixmap.stroke_path(&circle, &rim, &stroke, Transform::identity(), None);
    }
}

fn draw_click_ripple(pixmap: &mut Pixmap, ripple: ClickRipple, scale: f32) {
    let t = ripple.progress.clamp(0.0, 1.0);
    if t >= 1.0 {
        return;
    }
    let ease = 1.0 - (1.0 - t).powi(3);
    let fade = (1.0 - t).powf(1.4);
    let cx = ripple.x * scale;
    let cy = ripple.y * scale;
    let (r, g, b) = ripple.kind.accent_rgb();

    // Brief tactile center impact dot on press.
    if t < 0.32 {
        let pulse_fade = 1.0 - (t / 0.32);
        let fill_r = (3.5 + 4.5 * ease) * scale;
        let mut pb = PathBuilder::new();
        pb.push_circle(cx, cy, fill_r);
        if let Some(path) = pb.finish() {
            let mut paint = Paint::default();
            paint.set_color(Color::from_rgba8(
                r,
                g,
                b,
                (pulse_fade * 46.0).round().clamp(0.0, 255.0) as u8,
            ));
            paint.anti_alias = true;
            pixmap.fill_path(
                &path,
                &paint,
                FillRule::Winding,
                Transform::identity(),
                None,
            );
        }
    }

    // Single crisp expanding ring without colored glow halo or echo rings.
    let outer_r = (6.0 + 16.0 * ease) * scale;
    let outer_w = ((1.75 - 0.75 * t).max(1.0)) * scale;
    let mut pb = PathBuilder::new();
    pb.push_circle(cx, cy, outer_r);
    if let Some(ring) = pb.finish() {
        let mut paint = Paint::default();
        paint.set_color(Color::from_rgba8(
            r,
            g,
            b,
            (fade * 215.0).round().clamp(0.0, 255.0) as u8,
        ));
        paint.anti_alias = true;
        let stroke = Stroke {
            width: outer_w,
            ..Default::default()
        };
        pixmap.stroke_path(&ring, &paint, &stroke, Transform::identity(), None);
    }
}

fn draw_keyboard_capsule(
    target: &mut Pixmap,
    frame: &InputOverlayFrame,
    phys_w: u32,
    phys_h: u32,
    s: f32,
) {
    let opacity = frame.opacity.clamp(0.0, 1.0);
    let log_w = phys_w as f32 / s;
    let strip_h = ((INPUT_OVERLAY_LOGICAL_HEIGHT as f32) * s)
        .round()
        .clamp(1.0, phys_h as f32) as u32;
    let Some(mut strip) = Pixmap::new(phys_w, strip_h) else {
        return;
    };

    let pal = overlay_palette();
    let key_font_px = 13.0 * s;
    let badge_font_px = 11.0 * s;
    let plus_font_px = 12.0 * s;
    let pad_x = 8.0 * s;
    let key_pad_x = 8.0 * s;
    let key_min_w = 32.0 * s;
    let key_h = 32.0 * s;
    let pill_h = 48.0 * s;
    let seq_gap = 8.0 * s;
    let plus_gap = 16.0 * s;

    let mut measured: Vec<MeasuredKeycap<'_>> = frame
        .keycaps
        .iter()
        .map(|item| {
            let label_w = measure_text_size(&item.label, key_font_px).0;
            let (badge_text, badge_w) = if item.count > 1 {
                let txt = format!("×{}", item.count);
                let w = measure_text_size(&txt, badge_font_px).0 + 4.0 * s;
                (Some(txt), w)
            } else {
                (None, 0.0)
            };
            let cap_w = (label_w + badge_w + key_pad_x * 2.0).max(key_min_w);
            MeasuredKeycap {
                item,
                label_w,
                badge_text,
                badge_w,
                cap_w,
            }
        })
        .collect();

    let max_pill_w = ((log_w - 24.0).clamp(80.0, 620.0) * s).min(phys_w as f32 - 8.0 * s);
    let measure_total_w = |caps: &[MeasuredKeycap<'_>]| -> f32 {
        let mut w = pad_x * 2.0;
        for (idx, cap) in caps.iter().enumerate() {
            w += cap.cap_w;
            if idx + 1 < caps.len() {
                w += if cap.item.join_plus_after {
                    plus_gap
                } else {
                    seq_gap
                };
            }
        }
        w
    };
    while measured.len() > 1 && measure_total_w(&measured) > max_pill_w {
        measured.remove(0);
    }

    let pill_w = measure_total_w(&measured).min(phys_w as f32 - 4.0 * s);
    let inset_x = 16.0 * s;
    let pill_x = match frame.align {
        KeyOverlayPosition::BottomLeft => inset_x.min((phys_w as f32 - pill_w).max(2.0 * s)),
        KeyOverlayPosition::BottomCenter => ((phys_w as f32 - pill_w) * 0.5).max(2.0 * s),
        KeyOverlayPosition::BottomRight => (phys_w as f32 - pill_w - inset_x).max(2.0 * s),
    };
    let pill_y = ((strip_h as f32 - pill_h) * 0.5 - 2.0 * s).max(2.0 * s);
    let pill_r = R_CARD * s;

    // Soft neutral contact shadow in light mode; dark mode relies on surface step + hairline.
    if !pal.is_dark {
        for (dy, expand, alpha) in [(3.0 * s, 2.0 * s, 20u8), (1.0 * s, 1.0 * s, 28u8)] {
            if let Some(shadow_path) = build_rounded_rect_path(
                pill_x - expand,
                pill_y + dy - expand * 0.3,
                pill_w + expand * 2.0,
                pill_h + expand * 1.2,
                pill_r + expand,
            ) {
                let mut paint = Paint::default();
                paint.set_color(Color::from_rgba8(0, 0, 0, alpha));
                paint.anti_alias = true;
                strip.fill_path(
                    &shadow_path,
                    &paint,
                    FillRule::Winding,
                    Transform::identity(),
                    None,
                );
            }
        }
    }

    if let Some(pill_path) = build_rounded_rect_path(pill_x, pill_y, pill_w, pill_h, pill_r) {
        let mut bg = Paint::default();
        bg.set_color(pal.capsule_bg);
        bg.anti_alias = true;
        strip.fill_path(
            &pill_path,
            &bg,
            FillRule::Winding,
            Transform::identity(),
            None,
        );

        let mut rim = Paint::default();
        rim.set_color(pal.capsule_border);
        rim.anti_alias = true;
        let stroke = Stroke {
            width: (1.0 * s).max(1.0),
            ..Default::default()
        };
        strip.stroke_path(&pill_path, &rim, &stroke, Transform::identity(), None);
    }

    let mut cursor_x = pill_x + pad_x;
    let cap_y = pill_y + (pill_h - key_h) * 0.5;
    let cap_r = 6.0 * s;

    for (idx, cap) in measured.iter().enumerate() {
        draw_keycap(
            &mut strip,
            cursor_x,
            cap_y,
            cap.cap_w,
            key_h,
            cap_r,
            s,
            pal,
            cap.item.active,
            &cap.item.label,
            cap.label_w,
            cap.badge_text.as_deref(),
            cap.badge_w,
            key_font_px,
            badge_font_px,
        );
        cursor_x += cap.cap_w;

        if idx + 1 < measured.len() {
            if cap.item.join_plus_after {
                render_text_at(
                    &mut strip,
                    "+",
                    cursor_x + plus_gap * 0.5,
                    cap_y + key_h * 0.5,
                    plus_font_px,
                    pal.plus_fg,
                    true,
                );
                cursor_x += plus_gap;
            } else {
                cursor_x += seq_gap;
            }
        }
    }

    let bottom_inset = (16.0 * s).round() as u32;
    let dst_y = phys_h.saturating_sub(strip_h + bottom_inset) as i32;
    let paint = tiny_skia::PixmapPaint {
        opacity,
        ..Default::default()
    };
    target.draw_pixmap(
        0,
        dst_y,
        strip.as_ref(),
        &paint,
        Transform::identity(),
        None,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_keycap(
    pixmap: &mut Pixmap,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
    scale: f32,
    pal: OverlayPalette,
    active: bool,
    label: &str,
    label_w: f32,
    badge_text: Option<&str>,
    badge_w: f32,
    label_font_px: f32,
    badge_font_px: f32,
) {
    // Tactile 1px bottom lip on inactive keys only; active key sits flush with solid accent fill.
    if !active && let Some(lip_path) = build_rounded_rect_path(x, y + 1.0 * scale, w, h, r) {
        let mut paint = Paint::default();
        paint.set_color(pal.key_lip);
        paint.anti_alias = true;
        pixmap.fill_path(
            &lip_path,
            &paint,
            FillRule::Winding,
            Transform::identity(),
            None,
        );
    }

    let face_y = if active { y + 0.5 * scale } else { y };
    let face_h = h - 1.0 * scale;
    if let Some(face_path) = build_rounded_rect_path(x, face_y, w, face_h, r) {
        let mut fill = Paint::default();
        fill.set_color(if active { pal.accent_fill } else { pal.key_bg });
        fill.anti_alias = true;
        pixmap.fill_path(
            &face_path,
            &fill,
            FillRule::Winding,
            Transform::identity(),
            None,
        );

        let mut rim = Paint::default();
        rim.set_color(if active {
            pal.accent_border
        } else {
            pal.key_border
        });
        rim.anti_alias = true;
        let stroke = Stroke {
            width: (1.0 * scale).max(1.0),
            ..Default::default()
        };
        pixmap.stroke_path(&face_path, &rim, &stroke, Transform::identity(), None);
    }

    let text_cy = face_y + face_h * 0.5;
    let content_w = label_w + badge_w;
    let start_x = x + (w - content_w) * 0.5;
    render_text_at(
        pixmap,
        label,
        start_x + label_w * 0.5,
        text_cy,
        label_font_px,
        if active { pal.accent_fg } else { pal.key_fg },
        true,
    );

    if let Some(badge) = badge_text {
        render_text_at(
            pixmap,
            badge,
            start_x + label_w + badge_w * 0.5 + 1.0 * scale,
            text_cy + 0.5 * scale,
            badge_font_px,
            if active {
                pal.active_badge_fg
            } else {
                pal.inactive_badge_fg
            },
            true,
        );
    }
}

fn pixmap_to_wayland_argb8888(pixmap: &Pixmap) -> Vec<u8> {
    let src = pixmap.data();
    let mut out = vec![0u8; src.len()];
    for (dst_px, src_px) in out
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(src.as_chunks::<4>().0.iter())
    {
        dst_px[0] = src_px[2]; // B
        dst_px[1] = src_px[1]; // G
        dst_px[2] = src_px[0]; // R
        dst_px[3] = src_px[3]; // A
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn continuous_ribbon_tapers_smoothly_without_joint_beading() {
        let frame = InputOverlayFrame {
            trail: vec![
                CursorTrailPoint {
                    x: 20.0,
                    y: 60.0,
                    age: 0.9,
                },
                CursorTrailPoint {
                    x: 70.0,
                    y: 60.0,
                    age: 0.55,
                },
                CursorTrailPoint {
                    x: 120.0,
                    y: 60.0,
                    age: 0.25,
                },
                CursorTrailPoint {
                    x: 170.0,
                    y: 60.0,
                    age: 0.0,
                },
            ],
            ..Default::default()
        };
        let w = 220u32;
        let h = 120u32;
        let buf = render_input_overlay_frame(&frame, w, h, 1.0);
        let peak_alpha = |x: usize| -> u8 {
            (40..80)
                .map(|y| buf[(y * w as usize + x) * 4 + 3])
                .max()
                .unwrap_or(0)
        };
        let tail_a = peak_alpha(32);
        let mid_a = peak_alpha(95);
        let head_a = peak_alpha(166);
        assert!(tail_a > 0, "tail spine must be visible");
        assert!(
            head_a > mid_a && mid_a >= tail_a,
            "ribbon should brighten smoothly toward head"
        );
    }

    #[test]
    fn renders_transparent_when_idle_and_visible_pixels_for_keys_trail_and_ripples() {
        let empty = InputOverlayFrame::default();
        let empty_buf = render_input_overlay_frame(&empty, 400, 300, 1.25);
        assert!(empty_buf.iter().all(|&b| b == 0));

        let active = InputOverlayFrame {
            keycaps: vec![
                KeycapItem {
                    label: "Ctrl".into(),
                    active: true,
                    count: 1,
                    join_plus_after: true,
                },
                KeycapItem {
                    label: "P".into(),
                    active: false,
                    count: 2,
                    join_plus_after: false,
                },
            ],
            opacity: 0.75,
            align: KeyOverlayPosition::BottomCenter,
            trail: vec![
                CursorTrailPoint {
                    x: 40.0,
                    y: 40.0,
                    age: 0.8,
                },
                CursorTrailPoint {
                    x: 90.0,
                    y: 65.0,
                    age: 0.3,
                },
                CursorTrailPoint {
                    x: 140.0,
                    y: 80.0,
                    age: 0.0,
                },
            ],
            ripples: vec![ClickRipple {
                x: 140.0,
                y: 80.0,
                kind: ClickFeedbackKind::Left,
                progress: 0.25,
            }],
            cursor_hold: Some(CursorHighlight {
                x: 140.0,
                y: 80.0,
                kind: ClickFeedbackKind::Left,
            }),
        };
        let buf = render_input_overlay_frame(&active, 520, 320, 1.25);
        assert_eq!(buf.len(), 520 * 320 * 4);
        // Upper region (mouse trail & click ripple) has visible pixels
        let upper_max_alpha = buf[..520 * 160 * 4]
            .as_chunks::<4>()
            .0
            .iter()
            .map(|p| p[3])
            .max()
            .unwrap_or(0);
        assert!(upper_max_alpha > 120);
        // Lower region (keyboard capsule modulated by 0.75 opacity) has visible pixels
        let lower_max_alpha = buf[520 * 200 * 4..]
            .as_chunks::<4>()
            .0
            .iter()
            .map(|p| p[3])
            .max()
            .unwrap_or(0);
        assert!(lower_max_alpha > 120 && lower_max_alpha <= 200);
    }
}
