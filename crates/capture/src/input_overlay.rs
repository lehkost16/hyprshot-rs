//! High-DPI `tiny-skia` + `cosmic-text` renderer for the recording input overlay
//! (`slate input-overlay`): smooth pointer motion trail + click ripple feedback
//! anywhere in the recording region, plus a keyboard-only keycap capsule at the bottom.
//! Outputs premultiplied Wayland `ARGB8888` (`[B, G, R, A]` on little-endian) bytes.

use slate_ui::renderer::{build_rounded_rect_path, measure_text_size, render_text_at};
use tiny_skia::{Color, FillRule, Paint, PathBuilder, Pixmap, Stroke, Transform};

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
        match self {
            Self::Left => (45, 110, 198),   // Calm Cerulean Ink
            Self::Right => (138, 86, 172),  // Muted Plum Violet
            Self::Middle => (22, 138, 123), // Jade Teal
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
        let hw = max_half_w * u.powf(1.35);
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

    let i_mid = (n as f32 * 0.28).floor() as usize;
    let i_core = (n as f32 * 0.58).floor() as usize;

    // 3 nested single-polygon ribbons: zero joint overlap, smooth tapered comet tail.
    for (slice, max_half_w, (r, g, b), base_alpha) in [
        (&samples[..], 5.0 * scale, (56u8, 152u8, 236u8), 26.0f32),
        (
            &samples[i_mid.min(n - 2)..],
            3.1 * scale,
            (56u8, 152u8, 236u8),
            78.0f32,
        ),
        (
            &samples[i_core.min(n - 2)..],
            1.55 * scale,
            (215u8, 240u8, 255u8),
            140.0f32,
        ),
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
    let radius = 11.0 * scale;
    let mut pb = PathBuilder::new();
    pb.push_circle(cx, cy, radius);
    if let Some(circle) = pb.finish() {
        let mut fill = Paint::default();
        fill.set_color(Color::from_rgba8(r, g, b, 24));
        fill.anti_alias = true;
        pixmap.fill_path(
            &circle,
            &fill,
            FillRule::Winding,
            Transform::identity(),
            None,
        );

        let mut rim = Paint::default();
        rim.set_color(Color::from_rgba8(r, g, b, 150));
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
    let fade = (1.0 - t).powf(1.45);
    let cx = ripple.x * scale;
    let cy = ripple.y * scale;
    let (r, g, b) = ripple.kind.accent_rgb();

    // Brief soft center impact pulse on press.
    if t < 0.42 {
        let pulse_fade = 1.0 - (t / 0.42);
        let fill_r = (4.0 + 7.0 * ease) * scale;
        let mut pb = PathBuilder::new();
        pb.push_circle(cx, cy, fill_r);
        if let Some(path) = pb.finish() {
            let mut paint = Paint::default();
            paint.set_color(Color::from_rgba8(
                r,
                g,
                b,
                (pulse_fade * 52.0).round().clamp(0.0, 255.0) as u8,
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

    // Soft colored halo + crisp expanding ring + delicate white inner highlight rim.
    let outer_r = (7.0 + 18.5 * ease) * scale;
    let outer_w = ((2.0 - 1.1 * t).max(0.85)) * scale;
    let mut pb = PathBuilder::new();
    pb.push_circle(cx, cy, outer_r);
    if let Some(ring) = pb.finish() {
        let mut halo = Paint::default();
        halo.set_color(Color::from_rgba8(
            r,
            g,
            b,
            (fade * 52.0).round().clamp(0.0, 255.0) as u8,
        ));
        halo.anti_alias = true;
        let halo_stroke = Stroke {
            width: outer_w + 3.2 * scale,
            ..Default::default()
        };
        pixmap.stroke_path(&ring, &halo, &halo_stroke, Transform::identity(), None);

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

    let inner_r = (outer_r - outer_w * 0.65).max(1.0);
    let mut inner_pb = PathBuilder::new();
    inner_pb.push_circle(cx, cy, inner_r);
    if let Some(inner_ring) = inner_pb.finish() {
        let mut highlight = Paint::default();
        highlight.set_color(Color::from_rgba8(
            248,
            252,
            255,
            (fade * 140.0).round().clamp(0.0, 255.0) as u8,
        ));
        highlight.anti_alias = true;
        let hl_stroke = Stroke {
            width: (0.9 * scale).max(0.75),
            ..Default::default()
        };
        pixmap.stroke_path(
            &inner_ring,
            &highlight,
            &hl_stroke,
            Transform::identity(),
            None,
        );
    }

    // Delicate inner harmonic echo ring.
    if t > 0.14 {
        let echo_t = ((t - 0.14) / 0.86).clamp(0.0, 1.0);
        let echo_ease = 1.0 - (1.0 - echo_t).powi(3);
        let echo_fade = (1.0 - echo_t).powf(1.6);
        let echo_r = (5.0 + 14.0 * echo_ease) * scale;
        let mut pb = PathBuilder::new();
        pb.push_circle(cx, cy, echo_r);
        if let Some(ring) = pb.finish() {
            let mut paint = Paint::default();
            paint.set_color(Color::from_rgba8(
                248,
                250,
                252,
                (echo_fade * 110.0).round().clamp(0.0, 255.0) as u8,
            ));
            paint.anti_alias = true;
            let stroke = Stroke {
                width: (1.0 * scale).max(0.85),
                ..Default::default()
            };
            pixmap.stroke_path(&ring, &paint, &stroke, Transform::identity(), None);
        }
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

    let key_font_px = 13.5 * s;
    let badge_font_px = 11.0 * s;
    let plus_font_px = 12.0 * s;
    let pad_x = 12.0 * s;
    let key_pad_x = 9.5 * s;
    let key_min_w = 30.0 * s;
    let key_h = 32.0 * s;
    let pill_h = 50.0 * s;
    let seq_gap = 7.0 * s;
    let plus_gap = 15.0 * s;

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
    let pill_r = 13.0 * s;

    for (dy, expand, alpha) in [(4.0 * s, 2.5 * s, 44u8), (2.0 * s, 1.0 * s, 56u8)] {
        if let Some(shadow_path) = build_rounded_rect_path(
            pill_x - expand,
            pill_y + dy - expand * 0.3,
            pill_w + expand * 2.0,
            pill_h + expand * 1.4,
            pill_r + expand,
        ) {
            let mut paint = Paint::default();
            paint.set_color(Color::from_rgba8(8, 10, 16, alpha));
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

    if let Some(pill_path) = build_rounded_rect_path(pill_x, pill_y, pill_w, pill_h, pill_r) {
        let mut bg = Paint::default();
        bg.set_color(Color::from_rgba8(20, 22, 29, 226));
        bg.anti_alias = true;
        strip.fill_path(
            &pill_path,
            &bg,
            FillRule::Winding,
            Transform::identity(),
            None,
        );

        let mut rim = Paint::default();
        rim.set_color(Color::from_rgba8(255, 255, 255, 42));
        rim.anti_alias = true;
        let stroke = Stroke {
            width: (1.0 * s).max(1.0),
            ..Default::default()
        };
        strip.stroke_path(&pill_path, &rim, &stroke, Transform::identity(), None);
    }

    let mut cursor_x = pill_x + pad_x;
    let cap_y = pill_y + (pill_h - key_h) * 0.5;
    let cap_r = 7.0 * s;

    for (idx, cap) in measured.iter().enumerate() {
        draw_keycap(
            &mut strip,
            cursor_x,
            cap_y,
            cap.cap_w,
            key_h,
            cap_r,
            s,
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
                    [156, 163, 175, 235],
                    true,
                );
                cursor_x += plus_gap;
            } else {
                cursor_x += seq_gap;
            }
        }
    }

    let bottom_inset = (14.0 * s).round() as u32;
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
    active: bool,
    label: &str,
    label_w: f32,
    badge_text: Option<&str>,
    badge_w: f32,
    label_font_px: f32,
    badge_font_px: f32,
) {
    let bevel = 2.0 * scale;
    if let Some(base_path) = build_rounded_rect_path(x, y + bevel, w, h, r) {
        let mut paint = Paint::default();
        paint.set_color(if active {
            Color::from_rgba8(7, 89, 184, 245)
        } else {
            Color::from_rgba8(14, 16, 22, 240)
        });
        paint.anti_alias = true;
        pixmap.fill_path(
            &base_path,
            &paint,
            FillRule::Winding,
            Transform::identity(),
            None,
        );
    }

    let face_y = if active { y + 0.8 * scale } else { y };
    if let Some(face_path) = build_rounded_rect_path(x, face_y, w, h - 1.0 * scale, r) {
        let mut fill = Paint::default();
        fill.set_color(if active {
            Color::from_rgba8(10, 124, 255, 255)
        } else {
            Color::from_rgba8(44, 49, 63, 255)
        });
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
            Color::from_rgba8(186, 230, 253, 120)
        } else {
            Color::from_rgba8(255, 255, 255, 48)
        });
        rim.anti_alias = true;
        let stroke = Stroke {
            width: (1.0 * scale).max(1.0),
            ..Default::default()
        };
        pixmap.stroke_path(&face_path, &rim, &stroke, Transform::identity(), None);
    }

    let text_cy = face_y + (h - 1.0 * scale) * 0.5;
    let content_w = label_w + badge_w;
    let start_x = x + (w - content_w) * 0.5;
    render_text_at(
        pixmap,
        label,
        start_x + label_w * 0.5,
        text_cy,
        label_font_px,
        [248, 250, 252, 255],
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
                [224, 242, 254, 250]
            } else {
                [125, 211, 252, 240]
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
