//! Paper tints and surface-vs-ink opacity helpers for `StickyNoteView`.

use gpui::{Hsla, rgba};
use slate_ui::ui::theme::{self, StudioTheme};

pub(crate) use slate_core::note_store::NoteTint;
pub(crate) use slate_ui::ui::theme::NotePaperPalette as TintPalette;

pub(crate) trait NoteTintExt {
    fn swatch_hex(self, is_dark: bool) -> u32;
    fn palette(self, t: &StudioTheme) -> TintPalette;
}

impl NoteTintExt for NoteTint {
    fn swatch_hex(self, is_dark: bool) -> u32 {
        let base = if is_dark {
            StudioTheme::dark_default()
        } else {
            StudioTheme::default()
        };
        base.note_paper_palette(self).swatch_hex
    }

    fn palette(self, t: &StudioTheme) -> TintPalette {
        t.note_paper_palette(self)
    }
}

/// Applies translucency to surfaces while keeping foreground text crisp and legible.
pub(crate) fn surface_alpha(hex: u32, surface_opacity: f32) -> Hsla {
    theme::with_alpha(hex, surface_opacity.clamp(0.28, 1.0))
}

/// Keeps ink high-contrast even when the sticky note background is turned translucent.
pub(crate) fn ink_alpha(hex: u32, surface_opacity: f32) -> Hsla {
    let text_a = (0.78 + 0.22 * surface_opacity.clamp(0.0, 1.0)).clamp(0.84, 1.0);
    theme::with_alpha(hex, text_a)
}

pub(crate) fn hex_rgb_to_rgba_u8(hex: u32) -> [u8; 4] {
    [
        ((hex >> 16) & 0xFF) as u8,
        ((hex >> 8) & 0xFF) as u8,
        (hex & 0xFF) as u8,
        255,
    ]
}

pub(crate) fn transparent() -> Hsla {
    rgba(0x00000000).into()
}
