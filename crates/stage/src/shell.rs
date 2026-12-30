//! Shared floating card shell helpers across `image_card` and `note_card`.
//!
//! Preserves GPUI's Wayland transparent-surface invariant: outer drop shadows
//! are omitted on tight `size_full()` transparent roots so compositor blur
//! pixels cannot clip into dark square corners, and child radii match concentrically.

use anyhow::{Context, Result};
use gpui::{
    AnyView, App, Context as GpuiContext, Div, FocusHandle, Hsla, IntoElement, Pixels, Render,
    SharedString, Window, div, prelude::*, px, rgb,
};
use image::RgbaImage;
use slate_ui::ui::theme::{self, StudioTheme};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub const CARD_OUTER_RADIUS: f32 = 12.0;
pub const CARD_INNER_RADIUS: f32 = 11.0;
pub const MIN_CARD_OPACITY: f32 = 0.35;
pub const MAX_CARD_OPACITY: f32 = 1.0;

pub const SHORTCUT_CLOSE: &str = "Esc";
pub const SHORTCUT_QR_CARD: &str = "Ctrl+Q";
pub const SHORTCUT_COPY_CARD_IMAGE: &str = "Ctrl+Shift+C";

const HANDOFF_KEEP_FILES: usize = 12;

/// Returns concentric `(outer, inner)` corner radii scaled to the active UI scale.
pub fn card_radii(ui_scale: f32) -> (Pixels, Pixels) {
    let s = if ui_scale.is_finite() && ui_scale > 0.25 {
        ui_scale
    } else {
        1.0
    };
    (
        px((CARD_OUTER_RADIUS * s).round()),
        px((CARD_INNER_RADIUS * s).round()),
    )
}

/// Builds the transparent floating card root with concentric corners and no outer root shadow.
pub fn card_root_shell(focus_handle: &FocusHandle, ui_scale: f32, bg: Hsla, border: Hsla) -> Div {
    let (outer_r, _) = card_radii(ui_scale);
    div()
        .relative()
        .track_focus(focus_handle)
        .size_full()
        .rounded(outer_r)
        .overflow_hidden()
        .bg(bg)
        .border_1()
        .border_color(border)
        .flex()
        .flex_col()
}

pub fn clamp_card_opacity(opacity: f32) -> f32 {
    if !opacity.is_finite() {
        return MAX_CARD_OPACITY;
    }
    opacity.clamp(MIN_CARD_OPACITY, MAX_CARD_OPACITY)
}

pub fn sanitize_display_scale(scale: Option<f32>) -> f32 {
    scale.filter(|s| s.is_finite() && *s > 0.25).unwrap_or(1.0)
}

pub fn logical_scale_for_display(zoom: f32, display_scale: f32) -> f32 {
    zoom / sanitize_display_scale(Some(display_scale))
}

/// Maps physical image pixels to rounded logical surface points (`zoom = 1.0` => 1:1 on `display_scale`).
pub fn logical_image_size(phys_w: u32, phys_h: u32, zoom: f32, display_scale: f32) -> (f32, f32) {
    let eff = logical_scale_for_display(zoom, display_scale);
    (
        (phys_w as f32 * eff).round().max(1.0),
        (phys_h as f32 * eff).round().max(1.0),
    )
}

pub fn begin_card_image_drag(window: &Window, image: &RgbaImage) -> Option<PathBuf> {
    slate_ui::drag::stage_and_begin_image_drag(window, image)
}

/// Spawns the current `slate` binary detached with null stdio and reaps it on a helper thread.
pub fn spawn_self_detached<I, S>(args: I) -> bool
where
    I: IntoIterator<Item = S>,
    S: AsRef<std::ffi::OsStr>,
{
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    match std::process::Command::new(exe)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
    {
        Ok(mut child) => {
            std::thread::spawn(move || {
                let _ = child.wait();
            });
            true
        }
        Err(_) => false,
    }
}

/// Focuses a running Hub window via IPC, falling back to launching `slate stage`.
pub fn open_or_focus_hub() -> bool {
    if slate_core::stage::send_hub_ipc(&slate_core::stage::StageIpcCommand::FocusHub) {
        return true;
    }
    spawn_self_detached(["stage"])
}

struct CardTooltipView {
    text: SharedString,
    shortcut: Option<SharedString>,
    bg: u32,
    fg: u32,
    key_bg: Hsla,
    key_border: Hsla,
    key_fg: u32,
    border: Hsla,
    shadows: Vec<gpui::BoxShadow>,
    mono_font: &'static str,
    font_size: gpui::Rems,
    key_font_size: gpui::Rems,
}

impl Render for CardTooltipView {
    fn render(&mut self, _window: &mut Window, _cx: &mut GpuiContext<Self>) -> impl IntoElement {
        div()
            .px(px(theme::SPACE_2))
            .py(px(theme::SPACE_1))
            .rounded(px(theme::R_CONTROL))
            .bg(rgb(self.bg))
            .border_1()
            .border_color(self.border)
            .shadow(self.shadows.clone())
            .flex()
            .items_center()
            .gap(px(theme::SPACE_2))
            .child(
                div()
                    .text_size(self.font_size)
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(rgb(self.fg))
                    .whitespace_nowrap()
                    .child(self.text.clone()),
            )
            .when_some(self.shortcut.clone(), |row, sc| {
                row.child(
                    div()
                        .px(px(theme::SPACE_1))
                        .py(px(1.0))
                        .rounded(px(theme::R_BADGE))
                        .bg(self.key_bg)
                        .border_1()
                        .border_color(self.key_border)
                        .font_family(self.mono_font)
                        .text_size(self.key_font_size)
                        .text_color(rgb(self.key_fg))
                        .whitespace_nowrap()
                        .child(sc),
                )
            })
    }
}

/// Builds a quiet neutral tooltip derived from `StudioTheme` (zero hardcoded hexes).
pub fn card_tooltip(
    t: &StudioTheme,
    text: impl Into<SharedString>,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    card_tooltip_with_shortcut(t, text, None::<&'static str>)
}

/// Builds a quiet neutral tooltip with an optional right-aligned monospace shortcut keycap.
pub fn card_tooltip_with_shortcut(
    t: &StudioTheme,
    text: impl Into<SharedString>,
    shortcut: Option<impl Into<SharedString>>,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text = text.into();
    let shortcut = shortcut.map(Into::into);
    let bg = t.bg_surface;
    let fg = t.text_primary;
    let key_bg = t.ctl_fill();
    let key_border = t.border_subtle();
    let key_fg = t.text_muted;
    let border = t.border_strong();
    let shadows = t.float_shadows();
    let mono_font = t.mono_font();
    let font_size = t.fs(12.0);
    let key_font_size = t.fs(11.0);
    move |_window, cx| {
        let text = text.clone();
        let shortcut = shortcut.clone();
        let shadows = shadows.clone();
        cx.new(move |_| CardTooltipView {
            text,
            shortcut,
            bg,
            fg,
            key_bg,
            key_border,
            key_fg,
            border,
            shadows,
            mono_font,
            font_size,
            key_font_size,
        })
        .into()
    }
}

/// Writes an in-memory card RGBA buffer to `$XDG_RUNTIME_DIR/slate/handoff/` for cross-card opening.
pub fn stage_handoff_png(image: &RgbaImage, prefix: &str) -> Result<PathBuf> {
    let dir = slate_core::paths::runtime_dir().join("handoff");
    stage_handoff_png_in(&dir, image, prefix)
}

pub(crate) fn stage_handoff_png_in(dir: &Path, image: &RgbaImage, prefix: &str) -> Result<PathBuf> {
    std::fs::create_dir_all(dir)
        .with_context(|| format!("failed to create handoff dir {}", dir.display()))?;
    prune_old_files(dir, HANDOFF_KEEP_FILES.saturating_sub(1));
    use std::io::Write;
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let path = dir.join(format!("{prefix}-{stamp}-{seq}.png"));
    let tmp = dir.join(format!(
        ".{prefix}-{stamp}-{seq}.tmp.{}",
        std::process::id()
    ));
    let png = slate_kernels::codec::encode_png_auto(
        image.as_raw(),
        image.width(),
        image.height(),
        image::codecs::png::CompressionType::Fast,
        image::codecs::png::FilterType::Sub,
    )
    .context("failed to encode handoff PNG")?;
    let write_res = (|| -> std::io::Result<()> {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(&png)?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, &path)
    })();
    if let Err(err) = write_res {
        let _ = std::fs::remove_file(&tmp);
        return Err(err).with_context(|| format!("failed to write handoff PNG {}", path.display()));
    }
    Ok(path)
}

fn prune_old_files(dir: &Path, keep: usize) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<(SystemTime, PathBuf)> = entries
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            if !p.is_file() {
                return None;
            }
            let m = e.metadata().ok()?.modified().ok()?;
            Some((m, p))
        })
        .collect();
    files.sort_by_key(|b| std::cmp::Reverse(b.0));
    for (_, old) in files.into_iter().skip(keep) {
        let _ = std::fs::remove_file(old);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_radii_opacity_and_logical_size_preserve_invariants() {
        let (outer, inner) = card_radii(1.25);
        assert!(f32::from(outer) > f32::from(inner));
        assert_eq!(card_radii(f32::NAN), (px(12.0), px(11.0)));

        assert_eq!(clamp_card_opacity(0.1), MIN_CARD_OPACITY);
        assert_eq!(clamp_card_opacity(2.0), MAX_CARD_OPACITY);
        assert_eq!(clamp_card_opacity(f32::NAN), MAX_CARD_OPACITY);

        for (scale, expected_w, expected_h) in [
            (1.0, 1920.0, 1080.0),
            (1.25, 1536.0, 864.0),
            (1.5, 1280.0, 720.0),
            (2.0, 960.0, 540.0),
        ] {
            let (lw, lh) = logical_image_size(1920, 1080, 1.0, scale);
            assert_eq!((lw, lh), (expected_w, expected_h));
        }
        assert_eq!(logical_image_size(2002, 650, 1.0, 1.25), (1602.0, 520.0));
        assert_eq!(logical_image_size(500, 375, 1.0, 1.25), (400.0, 300.0));
        assert_eq!(logical_scale_for_display(1.0, f32::NAN), 1.0);
    }

    #[test]
    fn stage_handoff_png_writes_valid_png_and_prunes_old_files() {
        let dir = tempfile::tempdir().unwrap();
        let img = RgbaImage::from_pixel(4, 3, image::Rgba([20, 40, 60, 255]));
        let mut last = None;
        for i in 0..14 {
            let path = stage_handoff_png_in(dir.path(), &img, &format!("card-{i}")).unwrap();
            assert!(path.is_file());
            last = Some(path);
        }
        let count = std::fs::read_dir(dir.path()).unwrap().count();
        assert!(count <= HANDOFF_KEEP_FILES);
        let decoded = image::open(last.unwrap()).unwrap().to_rgba8();
        assert_eq!(decoded.dimensions(), (4, 3));
    }
}
