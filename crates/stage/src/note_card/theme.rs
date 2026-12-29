//! Paper tints and surface-vs-ink opacity helpers for `StickyNoteView`.

use gpui::{Hsla, rgba};
use slate_ui::ui::theme::{self, StudioTheme};

pub(crate) use slate_core::note_store::NoteTint;

pub(crate) trait NoteTintExt {
    fn swatch_hex(self, is_dark: bool) -> u32;
    fn palette(self, t: &StudioTheme) -> TintPalette;
}

impl NoteTintExt for NoteTint {
    fn swatch_hex(self, is_dark: bool) -> u32 {
        match (self, is_dark) {
            (NoteTint::Paper, false) => 0xE6E9EF,
            (NoteTint::Paper, true) => 0x464C56,
            (NoteTint::Amber, false) => 0xE6C66C,
            (NoteTint::Amber, true) => 0xB89140,
            (NoteTint::Sage, false) => 0x8BC2A2,
            (NoteTint::Sage, true) => 0x528E6E,
            (NoteTint::Sky, false) => 0x8BB2E2,
            (NoteTint::Sky, true) => 0x527CB0,
            (NoteTint::Rose, false) => 0xE2A0AA,
            (NoteTint::Rose, true) => 0xAD606F,
        }
    }

    fn palette(self, t: &StudioTheme) -> TintPalette {
        match (self, t.is_dark) {
            (NoteTint::Paper, false) => TintPalette {
                card_bg: t.bg_surface,
                header_bg: t.bg_sidebar,
                stripe_bg: t.bg_canvas,
                table_head_bg: theme::mix_rgb(t.bg_sidebar, t.bg_canvas, 0.30),
                gutter_bg: theme::mix_rgb(t.bg_canvas, t.bg_sidebar, 0.50),
                accent_strip: None,
                border: t.border_strong(),
                soft_col_divider: t.border_subtle(),
            },
            (NoteTint::Paper, true) => TintPalette {
                card_bg: t.bg_surface,
                header_bg: t.bg_sidebar,
                stripe_bg: theme::mix_rgb(t.bg_surface, t.bg_canvas, 0.45),
                table_head_bg: theme::mix_rgb(t.bg_sidebar, t.bg_surface, 0.45),
                gutter_bg: theme::mix_rgb(t.bg_canvas, t.bg_sidebar, 0.55),
                accent_strip: None,
                border: t.border_strong(),
                soft_col_divider: t.border_subtle(),
            },
            (NoteTint::Amber, false) => TintPalette {
                card_bg: 0xFDFBF4,
                header_bg: 0xF5EED8,
                stripe_bg: 0xF9F5E8,
                table_head_bg: 0xF2E9CC,
                gutter_bg: 0xF6F0DC,
                accent_strip: Some(0xC99832),
                border: theme::with_alpha(0x9C6514, 0.24),
                soft_col_divider: theme::with_alpha(0x9C6514, 0.11),
            },
            (NoteTint::Amber, true) => TintPalette {
                card_bg: 0x221F19,
                header_bg: 0x28241D,
                stripe_bg: 0x26221B,
                table_head_bg: 0x2E2920,
                gutter_bg: 0x27231C,
                accent_strip: Some(0xC79B46),
                border: theme::with_alpha(0xD9A959, 0.20),
                soft_col_divider: theme::with_alpha(0xD9A959, 0.10),
            },
            (NoteTint::Sage, false) => TintPalette {
                card_bg: 0xF8FCF9,
                header_bg: 0xE6F1EA,
                stripe_bg: 0xEFF7F2,
                table_head_bg: 0xDFEDE4,
                gutter_bg: 0xE9F3EC,
                accent_strip: Some(0x368964),
                border: theme::with_alpha(0x247A57, 0.22),
                soft_col_divider: theme::with_alpha(0x247A57, 0.10),
            },
            (NoteTint::Sage, true) => TintPalette {
                card_bg: 0x1A221E,
                header_bg: 0x202924,
                stripe_bg: 0x1D2621,
                table_head_bg: 0x24302A,
                gutter_bg: 0x1F2823,
                accent_strip: Some(0x5DA480),
                border: theme::with_alpha(0x6BBF96, 0.18),
                soft_col_divider: theme::with_alpha(0x6BBF96, 0.10),
            },
            (NoteTint::Sky, false) => TintPalette {
                card_bg: 0xF8FBFE,
                header_bg: 0xE6EEF8,
                stripe_bg: 0xEFF4FB,
                table_head_bg: 0xDFEAF6,
                gutter_bg: 0xEAF1FA,
                accent_strip: Some(0x3B72BD),
                border: theme::with_alpha(0x2558B8, 0.20),
                soft_col_divider: theme::with_alpha(0x2558B8, 0.10),
            },
            (NoteTint::Sky, true) => TintPalette {
                card_bg: 0x1A202A,
                header_bg: 0x202733,
                stripe_bg: 0x1D232E,
                table_head_bg: 0x242D3B,
                gutter_bg: 0x1F2632,
                accent_strip: Some(0x6490CC),
                border: theme::with_alpha(0x6E9EF5, 0.18),
                soft_col_divider: theme::with_alpha(0x6E9EF5, 0.10),
            },
            (NoteTint::Rose, false) => TintPalette {
                card_bg: 0xFDF9FA,
                header_bg: 0xF4E7EA,
                stripe_bg: 0xF9F0F2,
                table_head_bg: 0xF0E0E4,
                gutter_bg: 0xF5EAEC,
                accent_strip: Some(0xBA5B70),
                border: theme::with_alpha(0xB83D3D, 0.20),
                soft_col_divider: theme::with_alpha(0xB83D3D, 0.10),
            },
            (NoteTint::Rose, true) => TintPalette {
                card_bg: 0x241B1E,
                header_bg: 0x2C2125,
                stripe_bg: 0x281E22,
                table_head_bg: 0x32252A,
                gutter_bg: 0x2A2024,
                accent_strip: Some(0xBD677A),
                border: theme::with_alpha(0xE06C6C, 0.18),
                soft_col_divider: theme::with_alpha(0xE06C6C, 0.10),
            },
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct TintPalette {
    pub(crate) card_bg: u32,
    pub(crate) header_bg: u32,
    pub(crate) stripe_bg: u32,
    pub(crate) table_head_bg: u32,
    pub(crate) gutter_bg: u32,
    pub(crate) accent_strip: Option<u32>,
    pub(crate) border: Hsla,
    pub(crate) soft_col_divider: Hsla,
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
