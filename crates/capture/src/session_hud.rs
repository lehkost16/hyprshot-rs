//! Pure-Rust `tiny-skia` vector renderers for the recording / longshot session HUD:
//! 1. Studio camera viewfinder border (`slate-overlay`): dual-contrast rim, soft outward
//!    glow, bold L-shaped viewfinder corner brackets, and midpoint reticle micro-ticks,
//!    strictly clearing the `3px` logical transparent safety moat outside the capture rect.
//! 2. Interactive floating Control Pill (`slate-pill`): native single-process replacement
//!    for the cold-started GPUI pill on Linux Wayland.
//!
//! Both output premultiplied Wayland `ARGB8888` (`[B, G, R, A]` on little-endian) bytes.

use slate_ui::BorderColor;
use slate_ui::renderer::{build_rounded_rect_path, measure_text_size, render_text_at};
use slate_ui::ui::theme::{
    self, BG_SURFACE, DARK_BG_CANVAS, DARK_BG_SURFACE, DARK_TEXT_PRIMARY, R_CARD, R_CONTROL,
    TEXT_PRIMARY, TEXT_SECONDARY,
};
use tiny_skia::{
    Color, FillRule, LineCap, LineJoin, Paint, PathBuilder, Pixmap, Stroke, Transform,
};

pub const VIEWFINDER_OUTER_GAP: i32 = 3;
pub const VIEWFINDER_OUTER_PAD: i32 = 16;

pub const HUD_PILL_PAD: i32 = 4;
pub const HUD_PILL_RECORD_W: f32 = theme::PILL_RECORD_W;
pub const HUD_PILL_LONGSHOT_W: f32 = theme::PILL_LONGSHOT_W;
pub const HUD_PILL_H: f32 = theme::PILL_HEIGHT;

#[derive(Debug, Clone, Copy)]
pub struct ViewfinderBorderSpec {
    pub surface_w: i32,
    pub surface_h: i32,
    pub local_x: i32,
    pub local_y: i32,
    pub rect_w: i32,
    pub rect_h: i32,
    pub scale: f64,
    pub color: BorderColor,
    pub is_longshot: bool,
}

/// Computes the tightest logical layer surface `(left, top, width, height)` clamped to the
/// target monitor that accommodates the capture rect plus `VIEWFINDER_OUTER_PAD` for the
/// moat, dual-contrast border, brackets, and soft outward glow, alongside the capture rect's
/// `(local_x, local_y)` origin inside that surface.
pub fn compute_tight_viewfinder_box(
    rx: i32,
    ry: i32,
    rw: i32,
    rh: i32,
    mon_w: i32,
    mon_h: i32,
) -> Option<(i32, i32, i32, i32, i32, i32)> {
    if rw <= 0 || rh <= 0 || mon_w <= 0 || mon_h <= 0 {
        return None;
    }
    let left = (rx - VIEWFINDER_OUTER_PAD).max(0);
    let top = (ry - VIEWFINDER_OUTER_PAD).max(0);
    let right = (rx + rw + VIEWFINDER_OUTER_PAD).min(mon_w);
    let bottom = (ry + rh + VIEWFINDER_OUTER_PAD).min(mon_h);
    let box_w = right - left;
    let box_h = bottom - top;
    if box_w <= 0 || box_h <= 0 {
        return None;
    }
    Some((left, top, box_w, box_h, rx - left, ry - top))
}

fn rgba_to_argb8888(mut bytes: Vec<u8>) -> Vec<u8> {
    for px in bytes.as_chunks_mut::<4>().0 {
        px.swap(0, 2);
    }
    bytes
}

fn stroke_rounded_rect(
    pixmap: &mut Pixmap,
    rect: (f32, f32, f32, f32),
    radius: f32,
    width: f32,
    color: Color,
) {
    let (x, y, w, h) = rect;
    if w <= 0.5 || h <= 0.5 || width <= 0.1 {
        return;
    }
    let Some(path) = build_rounded_rect_path(x, y, w, h, radius) else {
        return;
    };
    let mut paint = Paint::default();
    paint.set_color(color);
    paint.anti_alias = true;
    let stroke = Stroke {
        width,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Default::default()
    };
    pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
}

fn stroke_corner_brackets(
    pixmap: &mut Pixmap,
    rect: (f32, f32, f32, f32),
    arm: f32,
    radius: f32,
    width: f32,
    color: Color,
) {
    let (left, top, right, bottom) = rect;
    let r = radius.min(arm * 0.65).max(0.0);
    let mut pb = PathBuilder::new();
    // Top-left
    pb.move_to(left, top + arm);
    pb.line_to(left, top + r);
    pb.quad_to(left, top, left + r, top);
    pb.line_to(left + arm, top);
    // Top-right
    pb.move_to(right - arm, top);
    pb.line_to(right - r, top);
    pb.quad_to(right, top, right, top + r);
    pb.line_to(right, top + arm);
    // Bottom-right
    pb.move_to(right, bottom - arm);
    pb.line_to(right, bottom - r);
    pb.quad_to(right, bottom, right - r, bottom);
    pb.line_to(right - arm, bottom);
    // Bottom-left
    pb.move_to(left + arm, bottom);
    pb.line_to(left + r, bottom);
    pb.quad_to(left, bottom, left, bottom - r);
    pb.line_to(left, bottom - arm);

    let Some(path) = pb.finish() else {
        return;
    };
    let mut paint = Paint::default();
    paint.set_color(color);
    paint.anti_alias = true;
    let stroke = Stroke {
        width,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Default::default()
    };
    pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
}

fn fill_tick(pixmap: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, color: Color) {
    let Some(path) = build_rounded_rect_path(x, y, w, h, w.min(h) * 0.5) else {
        return;
    };
    let mut paint = Paint::default();
    paint.set_color(color);
    paint.anti_alias = true;
    pixmap.fill_path(
        &path,
        &paint,
        FillRule::Winding,
        Transform::identity(),
        None,
    );
}

/// Renders the viewfinder border into premultiplied Wayland `ARGB8888` bytes.
pub fn render_viewfinder_border_argb8888(spec: &ViewfinderBorderSpec) -> Vec<u8> {
    let w = spec.surface_w.max(0) as u32;
    let h = spec.surface_h.max(0) as u32;
    let byte_len = (w as usize).saturating_mul(h as usize).saturating_mul(4);
    if byte_len == 0 || spec.rect_w <= 0 || spec.rect_h <= 0 {
        return vec![0u8; byte_len];
    }
    let Some(mut pixmap) = Pixmap::new(w, h) else {
        return vec![0u8; byte_len];
    };

    let scale = spec.scale.clamp(1.0, 4.0);
    let s = scale as f32;
    let gap_px = ((VIEWFINDER_OUTER_GAP as f64) * scale).floor().max(1.0) as i32;

    let ix0 = (spec.local_x as f64 * scale).floor() as i32;
    let iy0 = (spec.local_y as f64 * scale).floor() as i32;
    let ix1 = ((spec.local_x + spec.rect_w) as f64 * scale).ceil() as i32;
    let iy1 = ((spec.local_y + spec.rect_h) as f64 * scale).ceil() as i32;

    // Exact moat rectangle that must remain 100% transparent after all strokes.
    let mx0 = ix0 - gap_px;
    let my0 = iy0 - gap_px;
    let mx1 = ix1 + gap_px;
    let my1 = iy1 + gap_px;
    let mw = (mx1 - mx0) as f32;
    let mh = (my1 - my0) as f32;

    let r = spec.color.r;
    let g = spec.color.g;
    let b = spec.color.b;

    let ring_at = |offset: f32| {
        (
            mx0 as f32 - offset,
            my0 as f32 - offset,
            mw + offset * 2.0,
            mh + offset * 2.0,
        )
    };

    // 1. Crisp architectural perimeter ring outside the 3px transparent moat (zero colored glow halo).
    stroke_rounded_rect(
        &mut pixmap,
        ring_at(3.4 * s),
        5.0 * s,
        1.2 * s,
        Color::from_rgba8(22, 23, 25, 56),
    );
    stroke_rounded_rect(
        &mut pixmap,
        ring_at(2.2 * s),
        4.0 * s,
        2.0 * s,
        Color::from_rgba8(r, g, b, 240),
    );
    stroke_rounded_rect(
        &mut pixmap,
        ring_at(1.0 * s),
        3.0 * s,
        0.9 * s,
        Color::from_rgba8(255, 255, 255, 185),
    );

    // 2. Crisp L-shaped architectural viewfinder corner brackets.
    if spec.rect_w >= 28 && spec.rect_h >= 28 {
        let arm = (16.0 * s).min(mw * 0.25).min(mh * 0.25);
        let (bx, by, bw, bh) = ring_at(2.4 * s);
        stroke_corner_brackets(
            &mut pixmap,
            (bx, by, bx + bw, by + bh),
            arm,
            4.4 * s,
            3.0 * s,
            Color::from_rgba8(r, g, b, 255),
        );
    }

    // 3. Clean midpoint reticle ticks on wider spans (strictly inside VIEWFINDER_OUTER_PAD).
    let tick_len = if spec.is_longshot { 12.0 * s } else { 8.0 * s };
    let tick_thick = 1.6 * s;
    let mid_x = (mx0 + mx1) as f32 * 0.5;
    let mid_y = (my0 + my1) as f32 * 0.5;
    let accent_tick = Color::from_rgba8(r, g, b, 225);
    if mw > 120.0 * s {
        for ty in [my0 as f32 - 5.5 * s, my1 as f32 + 4.0 * s] {
            fill_tick(
                &mut pixmap,
                mid_x - tick_len * 0.5,
                ty,
                tick_len,
                tick_thick,
                accent_tick,
            );
        }
    }
    if mh > 120.0 * s {
        for tx in [mx0 as f32 - 5.5 * s, mx1 as f32 + 4.0 * s] {
            fill_tick(
                &mut pixmap,
                tx,
                mid_y - tick_len * 0.5,
                tick_thick,
                tick_len,
                accent_tick,
            );
        }
    }

    // 4. Strict moat clearing pass so zero stroke or AA pixels can bleed into capture frames.
    let cx0 = mx0.clamp(0, spec.surface_w) as usize;
    let cy0 = my0.clamp(0, spec.surface_h) as usize;
    let cx1 = mx1.clamp(0, spec.surface_w) as usize;
    let cy1 = my1.clamp(0, spec.surface_h) as usize;
    let stride = w as usize * 4;
    let data = pixmap.data_mut();
    for y in cy0..cy1 {
        let row = y * stride;
        data[row + cx0 * 4..row + cx1 * 4].fill(0);
    }

    rgba_to_argb8888(pixmap.take())
}

// ============================================================================
// Native Control Pill (`slate-pill`)
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HudPillKind {
    Record,
    Longshot,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PillHitZone {
    #[default]
    None,
    Drag,
    Stop,
    Cancel,
}

#[derive(Debug, Clone, Copy)]
pub struct HudPillLayout {
    pub surf_w: i32,
    pub surf_h: i32,
    pub pill_x: f32,
    pub pill_y: f32,
    pub pill_w: f32,
    pub pill_h: f32,
    pub drag_x1: f32,
    pub stop_x0: f32,
    pub stop_x1: f32,
    pub cancel_x0: f32,
    pub cancel_x1: f32,
}

impl HudPillLayout {
    pub fn for_kind(kind: HudPillKind) -> Self {
        let pill_w = match kind {
            HudPillKind::Record => HUD_PILL_RECORD_W,
            HudPillKind::Longshot => HUD_PILL_LONGSHOT_W,
        };
        let pad = HUD_PILL_PAD as f32;
        let pill_x = pad;
        let pill_y = pad;
        let pill_h = HUD_PILL_H;
        // 4px inset (`1px` border + `3px` pad) matches `control_pill.rs` (`32px` controls, `8px` nested radius).
        let inner_right = pill_x + pill_w - 4.0;
        let cancel_x1 = inner_right;
        let cancel_x0 = cancel_x1 - 32.0;
        let stop_x1 = cancel_x0 - 4.0;
        let stop_x0 = stop_x1 - 64.0;
        let drag_x1 = stop_x0 - 9.0;
        Self {
            surf_w: (pill_w + pad * 2.0).round() as i32,
            surf_h: (pill_h + pad * 2.0).round() as i32,
            pill_x,
            pill_y,
            pill_w,
            pill_h,
            drag_x1,
            stop_x0,
            stop_x1,
            cancel_x0,
            cancel_x1,
        }
    }

    pub fn hit_test(&self, x: f32, y: f32) -> PillHitZone {
        let btn_y0 = self.pill_y + 4.0;
        let btn_y1 = self.pill_y + self.pill_h - 4.0;
        if y < btn_y0 || y > btn_y1 {
            return PillHitZone::None;
        }
        if x >= self.cancel_x0 && x <= self.cancel_x1 {
            PillHitZone::Cancel
        } else if x >= self.stop_x0 && x <= self.stop_x1 {
            PillHitZone::Stop
        } else if x >= self.pill_x + 4.0 && x <= self.drag_x1 {
            PillHitZone::Drag
        } else {
            PillHitZone::None
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct HudPillState {
    pub kind: HudPillKind,
    pub is_dark: bool,
    pub accent_rgb: [u8; 3],
    pub danger_rgb: [u8; 3],
    pub warning_rgb: [u8; 3],
    pub elapsed_secs: u64,
    pub pulse_on: bool,
    pub stitched_px: usize,
    pub telemetry_state: String,
    pub telemetry_axis: String,
    pub hover: PillHitZone,
    pub pressed: PillHitZone,
    pub dragging: bool,
    pub opacity: f32,
}

impl HudPillState {
    pub fn is_warning(&self) -> bool {
        matches!(self.telemetry_state.as_str(), "slow_down" | "lost")
    }
}

fn fill_rrect(pixmap: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, r: f32, color: Color) {
    let Some(path) = build_rounded_rect_path(x, y, w, h, r) else {
        return;
    };
    let mut paint = Paint::default();
    paint.set_color(color);
    paint.anti_alias = true;
    pixmap.fill_path(
        &path,
        &paint,
        FillRule::Winding,
        Transform::identity(),
        None,
    );
}

fn fill_circle(pixmap: &mut Pixmap, cx: f32, cy: f32, radius: f32, color: Color) {
    let mut pb = PathBuilder::new();
    pb.push_circle(cx, cy, radius);
    let Some(path) = pb.finish() else {
        return;
    };
    let mut paint = Paint::default();
    paint.set_color(color);
    paint.anti_alias = true;
    pixmap.fill_path(
        &path,
        &paint,
        FillRule::Winding,
        Transform::identity(),
        None,
    );
}

fn hex_rgb(hex: u32) -> [u8; 3] {
    [
        ((hex >> 16) & 0xFF) as u8,
        ((hex >> 8) & 0xFF) as u8,
        (hex & 0xFF) as u8,
    ]
}

fn c_rgba(rgb: [u8; 3], a: u8) -> Color {
    Color::from_rgba8(rgb[0], rgb[1], rgb[2], a)
}

fn text_rgba(rgb: [u8; 3]) -> [u8; 4] {
    [rgb[0], rgb[1], rgb[2], 255]
}

/// Renders the native interactive Control Pill into premultiplied Wayland `ARGB8888` bytes.
pub fn render_hud_pill_argb8888(
    state: &HudPillState,
    phys_w: u32,
    phys_h: u32,
    scale: f32,
) -> Vec<u8> {
    let byte_len = (phys_w as usize)
        .saturating_mul(phys_h as usize)
        .saturating_mul(4);
    if byte_len == 0 {
        return Vec::new();
    }
    let Some(mut pixmap) = Pixmap::new(phys_w, phys_h) else {
        return vec![0u8; byte_len];
    };

    let s = scale.clamp(1.0, 4.0);
    let layout = HudPillLayout::for_kind(state.kind);
    let px_ = layout.pill_x * s;
    let py_ = layout.pill_y * s;
    let pw_ = layout.pill_w * s;
    let ph_ = layout.pill_h * s;
    let pr = R_CARD * s;
    let inner_r = R_CONTROL * s;
    let mid_y = py_ + ph_ * 0.5;

    let slow_or_lost = state.is_warning();
    let indicator_rgb = if slow_or_lost {
        state.warning_rgb
    } else {
        state.accent_rgb
    };
    let surface_rgb = if state.is_dark {
        hex_rgb(DARK_BG_SURFACE)
    } else {
        hex_rgb(BG_SURFACE)
    };
    let text_primary = if state.is_dark {
        hex_rgb(DARK_TEXT_PRIMARY)
    } else {
        hex_rgb(TEXT_PRIMARY)
    };
    let text_secondary = if state.is_dark {
        hex_rgb(theme::mix_rgb(DARK_TEXT_PRIMARY, DARK_BG_CANVAS, 0.28))
    } else {
        hex_rgb(TEXT_SECONDARY)
    };
    let pill_bg = c_rgba(surface_rgb, if state.is_dark { 246 } else { 250 });
    let border_col = if slow_or_lost {
        c_rgba(state.warning_rgb, 155)
    } else {
        c_rgba(text_primary, if state.is_dark { 36 } else { 32 })
    };

    // 1. Soft neutral shadow in light mode only; dark mode derives depth from surface step + hairline.
    if !state.is_dark {
        fill_rrect(
            &mut pixmap,
            px_ - 1.0 * s,
            py_ + 1.0 * s,
            pw_ + 2.0 * s,
            ph_ + 2.0 * s,
            pr + 1.0 * s,
            Color::from_rgba8(0, 0, 0, 26),
        );
    }

    // 2. Architectural rounded container (`R_CARD = 12px`) + crisp 1px hairline (zero white specular sheen).
    fill_rrect(&mut pixmap, px_, py_, pw_, ph_, pr, pill_bg);
    stroke_rounded_rect(
        &mut pixmap,
        (px_ + 0.5 * s, py_ + 0.5 * s, pw_ - 1.0 * s, ph_ - 1.0 * s),
        pr - 0.5 * s,
        (1.0 * s).max(1.0),
        border_col,
    );

    // 3. Draggable status strip highlight on hover/drag (`32px` height, `8px` nested radius).
    let drag_x0 = (layout.pill_x + 4.0) * s;
    let drag_w = (layout.drag_x1 - (layout.pill_x + 4.0)) * s;
    let btn_y = py_ + 4.0 * s;
    let btn_h = 32.0 * s;
    if state.dragging || state.hover == PillHitZone::Drag {
        fill_rrect(
            &mut pixmap,
            drag_x0,
            btn_y,
            drag_w,
            btn_h,
            inner_r,
            c_rgba(
                text_primary,
                if state.dragging {
                    if state.is_dark { 24 } else { 22 }
                } else if state.is_dark {
                    15
                } else {
                    12
                },
            ),
        );
    }

    // 2×3 grip dots.
    let grip_col = c_rgba(text_secondary, 128);
    let grip_x = drag_x0 + 8.0 * s;
    for col_i in 0..2 {
        for row_i in 0..3 {
            let gx = grip_x + col_i as f32 * 4.0 * s;
            let gy = mid_y + (row_i as f32 - 1.0) * 4.0 * s;
            fill_circle(&mut pixmap, gx, gy, 1.0 * s, grip_col);
        }
    }

    // Clean solid status dot (zero glow halo).
    let dot_x = grip_x + 12.0 * s;
    fill_circle(
        &mut pixmap,
        dot_x,
        mid_y,
        3.0 * s,
        c_rgba(indicator_rgb, if state.pulse_on { 255 } else { 110 }),
    );

    // Mode label + elapsed timer + optional longshot pixel count.
    let mode_label = match state.kind {
        HudPillKind::Record => "录屏",
        HudPillKind::Longshot => {
            if slow_or_lost {
                "慢一点"
            } else {
                match state.telemetry_axis.as_str() {
                    "horizontal" => "横向",
                    "vertical" => "纵向",
                    _ => "长图",
                }
            }
        }
    };
    let mut cursor_x = dot_x + 8.0 * s;
    let label_sz = 12.0 * s;
    render_text_at(
        &mut pixmap,
        mode_label,
        cursor_x,
        mid_y - label_sz * 0.5,
        label_sz,
        text_rgba(text_secondary),
        false,
    );
    cursor_x += measure_text_size(mode_label, label_sz).0 + 6.0 * s;

    let mins = state.elapsed_secs / 60;
    let secs = state.elapsed_secs % 60;
    let timer = format!("{mins:02}:{secs:02}");
    let timer_sz = 12.0 * s;
    render_text_at(
        &mut pixmap,
        &timer,
        cursor_x,
        mid_y - timer_sz * 0.5,
        timer_sz,
        text_rgba(text_primary),
        false,
    );
    cursor_x += measure_text_size(&timer, timer_sz).0 + 6.0 * s;

    if state.kind == HudPillKind::Longshot && state.stitched_px > 0 {
        let badge = format!("{}px", state.stitched_px);
        let badge_sz = 12.0 * s;
        let max_right = layout.drag_x1 * s - 4.0 * s;
        if cursor_x + measure_text_size(&badge, badge_sz).0 <= max_right {
            render_text_at(
                &mut pixmap,
                &badge,
                cursor_x,
                mid_y - badge_sz * 0.5,
                badge_sz,
                text_rgba(if slow_or_lost {
                    state.warning_rgb
                } else {
                    text_secondary
                }),
                false,
            );
        }
    }

    // 4. Crisp 1px hairline divider between status strip and action buttons.
    let div_x = (layout.stop_x0 - 5.0) * s;
    fill_rrect(
        &mut pixmap,
        div_x,
        mid_y - 8.0 * s,
        (1.0 * s).max(1.0),
        16.0 * s,
        0.5 * s,
        c_rgba(text_primary, if state.is_dark { 24 } else { 20 }),
    );

    // 5. Stop ("完成") nested control (`64×32`, `8px` radius, outline stop icon).
    let stop_x = layout.stop_x0 * s;
    let stop_w = (layout.stop_x1 - layout.stop_x0) * s;
    let stop_alpha = if state.pressed == PillHitZone::Stop {
        if state.is_dark { 92 } else { 62 }
    } else if state.hover == PillHitZone::Stop {
        if state.is_dark { 72 } else { 42 }
    } else if state.is_dark {
        46
    } else {
        26
    };
    fill_rrect(
        &mut pixmap,
        stop_x,
        btn_y,
        stop_w,
        btn_h,
        inner_r,
        c_rgba(state.accent_rgb, stop_alpha),
    );
    stroke_rounded_rect(
        &mut pixmap,
        (stop_x + 11.0 * s, mid_y - 4.5 * s, 9.0 * s, 9.0 * s),
        2.0 * s,
        (1.5 * s).max(1.2),
        c_rgba(state.accent_rgb, 245),
    );
    render_text_at(
        &mut pixmap,
        "完成",
        stop_x + 39.0 * s,
        mid_y,
        12.0 * s,
        text_rgba(text_primary),
        true,
    );

    // 6. Cancel ("×") nested control (`32×32`, `8px` radius).
    let cancel_x = layout.cancel_x0 * s;
    let cancel_w = (layout.cancel_x1 - layout.cancel_x0) * s;
    let cancel_cx = cancel_x + cancel_w * 0.5;
    if state.hover == PillHitZone::Cancel || state.pressed == PillHitZone::Cancel {
        let ca = if state.pressed == PillHitZone::Cancel {
            if state.is_dark { 72 } else { 42 }
        } else if state.is_dark {
            46
        } else {
            26
        };
        fill_rrect(
            &mut pixmap,
            cancel_x,
            btn_y,
            cancel_w,
            btn_h,
            inner_r,
            c_rgba(state.danger_rgb, ca),
        );
    }
    let x_half = 4.5 * s;
    let mut pb = PathBuilder::new();
    pb.move_to(cancel_cx - x_half, mid_y - x_half);
    pb.line_to(cancel_cx + x_half, mid_y + x_half);
    pb.move_to(cancel_cx + x_half, mid_y - x_half);
    pb.line_to(cancel_cx - x_half, mid_y + x_half);
    if let Some(x_path) = pb.finish() {
        let mut x_paint = Paint::default();
        let x_rgb = if state.hover == PillHitZone::Cancel || state.pressed == PillHitZone::Cancel {
            state.danger_rgb
        } else {
            text_secondary
        };
        x_paint.set_color(c_rgba(x_rgb, 240));
        x_paint.anti_alias = true;
        let x_stroke = Stroke {
            width: (1.55 * s).max(1.2),
            line_cap: LineCap::Round,
            ..Default::default()
        };
        pixmap.stroke_path(&x_path, &x_paint, &x_stroke, Transform::identity(), None);
    }

    let mut bytes = rgba_to_argb8888(pixmap.take());
    if state.opacity < 0.999 {
        let a_scale = state.opacity.clamp(0.0, 1.0);
        for px in bytes.as_chunks_mut::<4>().0 {
            px[0] = (px[0] as f32 * a_scale).round() as u8;
            px[1] = (px[1] as f32 * a_scale).round() as u8;
            px[2] = (px[2] as f32 * a_scale).round() as u8;
            px[3] = (px[3] as f32 * a_scale).round() as u8;
        }
    }
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;
    use slate_ui::{BORDER_LONGSHOT, BORDER_RECORD};

    #[test]
    fn viewfinder_border_preserves_fractional_moat_and_fades_cleanly_at_edges() {
        let scale = 1.25;
        // Interior selection
        let (l, t, bw, bh, lx, ly) = compute_tight_viewfinder_box(200, 120, 400, 300, 2048, 1280)
            .expect("interior tight box");
        assert_eq!((l, t, bw, bh, lx, ly), (184, 104, 432, 332, 16, 16));
        let pw = ((bw as f64) * scale).round() as i32;
        let ph = ((bh as f64) * scale).round() as i32;
        let buf = render_viewfinder_border_argb8888(&ViewfinderBorderSpec {
            surface_w: pw,
            surface_h: ph,
            local_x: lx,
            local_y: ly,
            rect_w: 400,
            rect_h: 300,
            scale,
            color: BORDER_RECORD,
            is_longshot: false,
        });
        let ix0 = (lx as f64 * scale).floor() as i32;
        let iy0 = (ly as f64 * scale).floor() as i32;
        let ix1 = ((lx + 400) as f64 * scale).ceil() as i32;
        let iy1 = ((ly + 300) as f64 * scale).ceil() as i32;
        let gap = ((VIEWFINDER_OUTER_GAP as f64) * scale).floor() as i32;
        for y in (iy0 - gap)..(iy1 + gap) {
            for x in (ix0 - gap)..(ix1 + gap) {
                let a = buf[((y * pw + x) * 4 + 3) as usize];
                assert_eq!(a, 0, "moat/capture pixel ({x},{y}) must be transparent");
            }
        }
        // Outermost edge stays transparent so glow never clips into a hard box.
        assert_eq!(buf[(((ph / 2) * pw) * 4 + 3) as usize], 0);
        // Active ring outside moat is strongly visible.
        assert!(buf[((iy0 * pw + (ix1 + gap + 3)) * 4 + 3) as usize] > 200);

        // Edge-touching selection at (0, 0)
        let (el, et, ebw, ebh, elx, ely) =
            compute_tight_viewfinder_box(0, 0, 400, 300, 2048, 1280).expect("edge tight box");
        assert_eq!((el, et, ebw, ebh, elx, ely), (0, 0, 416, 316, 0, 0));
        let epw = ((ebw as f64) * scale).round() as i32;
        let eph = ((ebh as f64) * scale).round() as i32;
        let ebuf = render_viewfinder_border_argb8888(&ViewfinderBorderSpec {
            surface_w: epw,
            surface_h: eph,
            local_x: elx,
            local_y: ely,
            rect_w: 400,
            rect_h: 300,
            scale,
            color: BORDER_LONGSHOT,
            is_longshot: true,
        });
        for y in 0..375 {
            for x in 0..500 {
                assert_eq!(ebuf[((y * epw + x) * 4 + 3) as usize], 0);
            }
        }
        assert!(ebuf[((150 * epw + 506) * 4 + 3) as usize] > 200);
    }

    #[test]
    fn hud_pill_hit_test_separates_drag_stop_cancel_and_margin() {
        for kind in [HudPillKind::Record, HudPillKind::Longshot] {
            let layout = HudPillLayout::for_kind(kind);
            assert_eq!(layout.hit_test(1.0, 25.0), PillHitZone::None);
            assert_eq!(layout.hit_test(40.0, 25.0), PillHitZone::Drag);
            assert_eq!(
                layout.hit_test((layout.stop_x0 + layout.stop_x1) * 0.5, 25.0),
                PillHitZone::Stop
            );
            assert_eq!(
                layout.hit_test((layout.cancel_x0 + layout.cancel_x1) * 0.5, 25.0),
                PillHitZone::Cancel
            );
            assert_eq!(layout.hit_test(layout.stop_x0, 2.0), PillHitZone::None);
        }
    }

    #[test]
    fn hud_pill_renders_record_and_longshot_warning_cleanly() {
        let rec = HudPillLayout::for_kind(HudPillKind::Record);
        let rec_buf = render_hud_pill_argb8888(
            &HudPillState {
                kind: HudPillKind::Record,
                is_dark: true,
                accent_rgb: [240, 68, 56],
                danger_rgb: [240, 68, 56],
                warning_rgb: [245, 158, 11],
                elapsed_secs: 65,
                pulse_on: true,
                stitched_px: 0,
                telemetry_state: String::new(),
                telemetry_axis: String::new(),
                hover: PillHitZone::Stop,
                pressed: PillHitZone::None,
                dragging: false,
                opacity: 1.0,
            },
            rec.surf_w as u32,
            rec.surf_h as u32,
            1.0,
        );
        assert_eq!(rec_buf.len(), (rec.surf_w * rec.surf_h * 4) as usize);
        // Outermost top-left corner remains transparent; capsule center is opaque.
        assert_eq!(rec_buf[3], 0);
        let mid_off = (((rec.surf_h / 2) * rec.surf_w + rec.surf_w / 2) * 4) as usize;
        assert!(rec_buf[mid_off + 3] > 230);

        let ls = HudPillLayout::for_kind(HudPillKind::Longshot);
        let ls_state = HudPillState {
            kind: HudPillKind::Longshot,
            is_dark: false,
            accent_rgb: [6, 182, 212],
            danger_rgb: [240, 68, 56],
            warning_rgb: [245, 158, 11],
            elapsed_secs: 12,
            pulse_on: false,
            stitched_px: 2480,
            telemetry_state: "slow_down".into(),
            telemetry_axis: "vertical".into(),
            hover: PillHitZone::Cancel,
            pressed: PillHitZone::None,
            dragging: false,
            opacity: 1.0,
        };
        assert!(ls_state.is_warning());
        let ls_buf = render_hud_pill_argb8888(&ls_state, ls.surf_w as u32, ls.surf_h as u32, 1.25);
        assert!(ls_buf.iter().skip(3).step_by(4).any(|&a| a > 230));
    }
}
