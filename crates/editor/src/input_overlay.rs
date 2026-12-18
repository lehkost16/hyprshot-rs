//! High-DPI `tiny-skia` + `cosmic-text` renderer for the recording keystroke & mouse
//! capsule overlay (`hyshot input-overlay`). Outputs premultiplied Wayland `ARGB8888`
//! (`[B, G, R, A]` on little-endian) bytes ready to copy straight into an SHM buffer.

use crate::renderer::{build_rounded_rect_path, measure_text_size, render_text_at};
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

impl MouseScrollDir {
    pub fn arrow(self) -> &'static str {
        match self {
            Self::Up => "↑",
            Self::Down => "↓",
            Self::Left => "←",
            Self::Right => "→",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MouseOverlayState {
    pub left: bool,
    pub right: bool,
    pub middle: bool,
    pub side_back: bool,
    pub side_fwd: bool,
    pub scroll: Option<MouseScrollDir>,
    pub click_count: u32,
}

impl MouseOverlayState {
    pub fn has_any_highlight(&self) -> bool {
        self.left
            || self.right
            || self.middle
            || self.side_back
            || self.side_fwd
            || self.scroll.is_some()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct InputOverlayFrame {
    pub keycaps: Vec<KeycapItem>,
    pub mouse: Option<MouseOverlayState>,
    pub opacity: f32,
    pub align: KeyOverlayPosition,
}

impl InputOverlayFrame {
    pub fn is_empty(&self) -> bool {
        self.opacity <= 0.005 || (self.keycaps.is_empty() && self.mouse.is_none())
    }
}

struct MeasuredKeycap<'a> {
    item: &'a KeycapItem,
    label_w: f32,
    badge_text: Option<String>,
    badge_w: f32,
    cap_w: f32,
}

/// Renders the current input overlay state into premultiplied Wayland `ARGB8888` bytes.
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
    let log_w = phys_w as f32 / s;
    let log_h = phys_h as f32 / s;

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
    let sep_gap = 18.0 * s;

    let mouse_tag: Option<String> = frame.mouse.as_ref().and_then(|m| {
        if let Some(dir) = m.scroll {
            Some(dir.arrow().to_string())
        } else if m.side_back {
            Some("M4".to_string())
        } else if m.side_fwd {
            Some("M5".to_string())
        } else if m.click_count > 1 {
            Some(format!("×{}", m.click_count))
        } else {
            None
        }
    });
    let mouse_body_w = 22.0 * s;
    let mouse_body_h = 32.0 * s;
    let mouse_tag_w = mouse_tag
        .as_deref()
        .map(|txt| measure_text_size(txt, badge_font_px).0 + 5.0 * s)
        .unwrap_or(0.0);
    let mouse_section_w = if frame.mouse.is_some() {
        mouse_body_w + mouse_tag_w
    } else {
        0.0
    };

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

    // Trim oldest keycaps from the left so the floating capsule always fits inside narrow captures.
    let max_pill_w = ((log_w - 8.0) * s).max(80.0 * s);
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
        if !caps.is_empty() && mouse_section_w > 0.0 {
            w += sep_gap;
        }
        w + mouse_section_w
    };
    while measured.len() > 1 && measure_total_w(&measured) > max_pill_w {
        measured.remove(0);
    }

    let pill_w = measure_total_w(&measured).min(phys_w as f32 - 4.0 * s);
    let pill_x = match frame.align {
        KeyOverlayPosition::BottomLeft => 4.0 * s,
        KeyOverlayPosition::BottomCenter => ((phys_w as f32 - pill_w) * 0.5).max(2.0 * s),
        KeyOverlayPosition::BottomRight => (phys_w as f32 - pill_w - 4.0 * s).max(2.0 * s),
    };
    let pill_y = ((log_h * s - pill_h) * 0.5 - 2.0 * s).max(2.0 * s);
    let pill_r = 13.0 * s;

    // Soft grounded shadow under the capsule so it stays legible over bright white UI.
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
            pixmap.fill_path(
                &shadow_path,
                &paint,
                FillRule::Winding,
                Transform::identity(),
                None,
            );
        }
    }

    // Obsidian translucent glass capsule + crisp subtle rim.
    if let Some(pill_path) = build_rounded_rect_path(pill_x, pill_y, pill_w, pill_h, pill_r) {
        let mut bg = Paint::default();
        bg.set_color(Color::from_rgba8(20, 22, 29, 226));
        bg.anti_alias = true;
        pixmap.fill_path(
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
        pixmap.stroke_path(&pill_path, &rim, &stroke, Transform::identity(), None);
    }

    let mut cursor_x = pill_x + pad_x;
    let cap_y = pill_y + (pill_h - key_h) * 0.5;
    let cap_r = 7.0 * s;

    for (idx, cap) in measured.iter().enumerate() {
        draw_keycap(
            &mut pixmap,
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
                    &mut pixmap,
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

    if let Some(mouse) = &frame.mouse {
        if !measured.is_empty() {
            let sep_x = cursor_x + sep_gap * 0.5;
            let sep_h = 24.0 * s;
            let sep_y = pill_y + (pill_h - sep_h) * 0.5;
            if let Some(sep_path) =
                build_rounded_rect_path(sep_x - 0.5 * s, sep_y, (1.0 * s).max(1.0), sep_h, 0.5 * s)
            {
                let mut sep_paint = Paint::default();
                sep_paint.set_color(Color::from_rgba8(255, 255, 255, 42));
                pixmap.fill_path(
                    &sep_path,
                    &sep_paint,
                    FillRule::Winding,
                    Transform::identity(),
                    None,
                );
            }
            cursor_x += sep_gap;
        }

        let mouse_y = pill_y + (pill_h - mouse_body_h) * 0.5;
        draw_mouse_glyph(
            &mut pixmap,
            cursor_x,
            mouse_y,
            mouse_body_w,
            mouse_body_h,
            s,
            mouse,
        );
        cursor_x += mouse_body_w;

        if let Some(tag) = mouse_tag.as_deref() {
            render_text_at(
                &mut pixmap,
                tag,
                cursor_x + mouse_tag_w * 0.5 + 1.0 * s,
                pill_y + pill_h * 0.5,
                badge_font_px,
                [125, 211, 252, 245],
                true,
            );
        }
    }

    pixmap_to_wayland_argb8888(&pixmap, frame.opacity.clamp(0.0, 1.0))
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
    // 2px lower bevel gives physical keycap depth.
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

fn draw_mouse_glyph(
    pixmap: &mut Pixmap,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    scale: f32,
    mouse: &MouseOverlayState,
) {
    let r = w * 0.46;
    let mid_x = x + w * 0.5;
    let split_y = y + h * 0.44;
    let k = r * 0.552_284_8;

    // Base capsule body
    if let Some(body) = build_rounded_rect_path(x, y, w, h, r) {
        let mut fill = Paint::default();
        fill.set_color(Color::from_rgba8(40, 45, 58, 255));
        fill.anti_alias = true;
        pixmap.fill_path(&body, &fill, FillRule::Winding, Transform::identity(), None);
    }

    // Left button highlight quadrant
    if mouse.left {
        let mut pb = PathBuilder::new();
        pb.move_to(mid_x, y);
        pb.line_to(mid_x, split_y);
        pb.line_to(x, split_y);
        pb.line_to(x, y + r);
        pb.cubic_to(x, y + r - k, x + r - k, y, x + r, y);
        pb.close();
        if let Some(path) = pb.finish() {
            let mut paint = Paint::default();
            paint.set_color(Color::from_rgba8(14, 165, 233, 255));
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

    // Right button highlight quadrant
    if mouse.right {
        let mut pb = PathBuilder::new();
        pb.move_to(mid_x, y);
        pb.line_to(x + w - r, y);
        pb.cubic_to(x + w - r + k, y, x + w, y + r - k, x + w, y + r);
        pb.line_to(x + w, split_y);
        pb.line_to(mid_x, split_y);
        pb.close();
        if let Some(path) = pb.finish() {
            let mut paint = Paint::default();
            paint.set_color(Color::from_rgba8(168, 85, 247, 255));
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

    // Divider lines & outer crisp outline
    let stroke = Stroke {
        width: (1.25 * scale).max(1.0),
        ..Default::default()
    };
    let mut line_paint = Paint::default();
    line_paint.set_color(Color::from_rgba8(226, 232, 240, 175));
    line_paint.anti_alias = true;

    let mut pb = PathBuilder::new();
    pb.move_to(x, split_y);
    pb.line_to(x + w, split_y);
    pb.move_to(mid_x, y);
    pb.line_to(mid_x, split_y);
    if let Some(dividers) = pb.finish() {
        pixmap.stroke_path(&dividers, &line_paint, &stroke, Transform::identity(), None);
    }

    if let Some(body) = build_rounded_rect_path(x, y, w, h, r) {
        pixmap.stroke_path(&body, &line_paint, &stroke, Transform::identity(), None);
    }

    // Scroll wheel capsule
    let wheel_w = 4.6 * scale;
    let wheel_h = 8.4 * scale;
    let wheel_x = mid_x - wheel_w * 0.5;
    let wheel_y = y + 4.4 * scale;
    if let Some(wheel) = build_rounded_rect_path(wheel_x, wheel_y, wheel_w, wheel_h, wheel_w * 0.5)
    {
        let mut paint = Paint::default();
        paint.set_color(if mouse.middle || mouse.scroll.is_some() {
            Color::from_rgba8(52, 211, 153, 255)
        } else {
            Color::from_rgba8(148, 163, 184, 220)
        });
        paint.anti_alias = true;
        pixmap.fill_path(
            &wheel,
            &paint,
            FillRule::Winding,
            Transform::identity(),
            None,
        );
    }
}

fn pixmap_to_wayland_argb8888(pixmap: &Pixmap, opacity: f32) -> Vec<u8> {
    let src = pixmap.data();
    let mut out = vec![0u8; src.len()];
    if opacity >= 0.999 {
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
    } else {
        let scale_u = (opacity * 255.0).round().clamp(0.0, 255.0) as u32;
        for (dst_px, src_px) in out
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(src.as_chunks::<4>().0.iter())
        {
            dst_px[0] = ((src_px[2] as u32 * scale_u) / 255) as u8;
            dst_px[1] = ((src_px[1] as u32 * scale_u) / 255) as u8;
            dst_px[2] = ((src_px[0] as u32 * scale_u) / 255) as u8;
            dst_px[3] = ((src_px[3] as u32 * scale_u) / 255) as u8;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_transparent_when_idle_and_visible_pixels_for_keys_and_mouse() {
        let empty = InputOverlayFrame {
            keycaps: Vec::new(),
            mouse: None,
            opacity: 1.0,
            align: KeyOverlayPosition::BottomCenter,
        };
        let empty_buf = render_input_overlay_frame(&empty, 300, 90, 1.25);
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
                    label: "Shift".into(),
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
            mouse: Some(MouseOverlayState {
                left: true,
                scroll: Some(MouseScrollDir::Up),
                click_count: 2,
                ..Default::default()
            }),
            opacity: 0.75,
            align: KeyOverlayPosition::BottomCenter,
        };
        let buf = render_input_overlay_frame(&active, 520, 90, 1.25);
        assert_eq!(buf.len(), 520 * 90 * 4);
        let max_alpha = buf
            .as_chunks::<4>()
            .0
            .iter()
            .map(|p| p[3])
            .max()
            .unwrap_or(0);
        assert!(max_alpha > 120 && max_alpha <= 200);
    }
}
