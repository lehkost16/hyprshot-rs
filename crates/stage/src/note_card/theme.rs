//! Paper tints and surface-vs-ink opacity helpers for `StickyNoteView`.

use gpui::{Hsla, hsla, rgba};
use slate_ui::ui::theme::{self, StudioTheme};

pub(crate) use slate_core::note_store::NoteTint;

pub(crate) trait NoteTintExt {
    fn swatch_hex(self, is_dark: bool) -> u32;
    fn palette(self, t: &StudioTheme) -> TintPalette;
}

impl NoteTintExt for NoteTint {
    fn swatch_hex(self, is_dark: bool) -> u32 {
        match (self, is_dark) {
            (NoteTint::Paper, false) => 0xECEAE3,
            (NoteTint::Paper, true) => 0x50535A,
            (NoteTint::Amber, false) => 0xF4CF67,
            (NoteTint::Amber, true) => 0xC99E38,
            (NoteTint::Sage, false) => 0x86C9A1,
            (NoteTint::Sage, true) => 0x4E946C,
            (NoteTint::Sky, false) => 0x88BBF4,
            (NoteTint::Sky, true) => 0x4D80BC,
            (NoteTint::Rose, false) => 0xEFA1AE,
            (NoteTint::Rose, true) => 0xB86274,
        }
    }

    fn palette(self, t: &StudioTheme) -> TintPalette {
        match (self, t.is_dark) {
            (NoteTint::Paper, false) => TintPalette {
                card_bg: 0xFFFFFF,
                header_bg: 0xF3F1EC,
                stripe_bg: 0xF8F7F3,
                table_head_bg: 0xF1EFE9,
                gutter_bg: 0xF5F3EE,
                accent_strip: None,
                border: hsla(0.0, 0.0, 0.0, 0.12),
                soft_col_divider: hsla(0.0, 0.0, 0.0, 0.06),
            },
            (NoteTint::Paper, true) => TintPalette {
                card_bg: t.bg_canvas,
                header_bg: t.bg_sidebar,
                stripe_bg: theme::mix_rgb(t.bg_canvas, 0xFFFFFF, 0.03),
                table_head_bg: theme::mix_rgb(t.bg_sidebar, 0xFFFFFF, 0.04),
                gutter_bg: theme::mix_rgb(t.bg_canvas, t.bg_sidebar, 0.65),
                accent_strip: None,
                border: hsla(0.0, 0.0, 1.0, 0.12),
                soft_col_divider: hsla(0.0, 0.0, 1.0, 0.07),
            },
            (NoteTint::Amber, false) => TintPalette {
                card_bg: 0xFFFDF7,
                header_bg: 0xFAF1D2,
                stripe_bg: 0xFCF7E6,
                table_head_bg: 0xF7EBC4,
                gutter_bg: 0xF9F0D4,
                accent_strip: Some(0xE0AE2D),
                border: theme::with_alpha(0xB88B1F, 0.28),
                soft_col_divider: theme::with_alpha(0xB88B1F, 0.08),
            },
            (NoteTint::Amber, true) => TintPalette {
                card_bg: 0x2B261C,
                header_bg: 0x312B1E,
                stripe_bg: 0x2F2A1F,
                table_head_bg: 0x373022,
                gutter_bg: 0x302A1E,
                accent_strip: Some(0xD4A843),
                border: theme::with_alpha(0xE5C07B, 0.22),
                soft_col_divider: theme::with_alpha(0xE5C07B, 0.07),
            },
            (NoteTint::Sage, false) => TintPalette {
                card_bg: 0xFAFEFB,
                header_bg: 0xE2F2E8,
                stripe_bg: 0xEEF7F1,
                table_head_bg: 0xD9ECE0,
                gutter_bg: 0xE6F3EB,
                accent_strip: Some(0x3B9B6E),
                border: theme::with_alpha(0x2A8C64, 0.24),
                soft_col_divider: theme::with_alpha(0x2A8C64, 0.07),
            },
            (NoteTint::Sage, true) => TintPalette {
                card_bg: 0x1E2A24,
                header_bg: 0x23312A,
                stripe_bg: 0x212E27,
                table_head_bg: 0x27382F,
                gutter_bg: 0x223029,
                accent_strip: Some(0x52A87C),
                border: theme::with_alpha(0x8CCBA4, 0.20),
                soft_col_divider: theme::with_alpha(0x8CCBA4, 0.06),
            },
            (NoteTint::Sky, false) => TintPalette {
                card_bg: 0xFAFDFE,
                header_bg: 0xE3EEFB,
                stripe_bg: 0xEEF5FD,
                table_head_bg: 0xDAE8FA,
                gutter_bg: 0xE7F0FC,
                accent_strip: Some(0x387BD1),
                border: theme::with_alpha(0x1D63B8, 0.22),
                soft_col_divider: theme::with_alpha(0x1D63B8, 0.07),
            },
            (NoteTint::Sky, true) => TintPalette {
                card_bg: 0x1E2634,
                header_bg: 0x232D3D,
                stripe_bg: 0x212A39,
                table_head_bg: 0x273347,
                gutter_bg: 0x222C3C,
                accent_strip: Some(0x5792DE),
                border: theme::with_alpha(0x8CBDF5, 0.20),
                soft_col_divider: theme::with_alpha(0x8CBDF5, 0.06),
            },
            (NoteTint::Rose, false) => TintPalette {
                card_bg: 0xFFFBFC,
                header_bg: 0xF8E5EA,
                stripe_bg: 0xFBF0F3,
                table_head_bg: 0xF4DCE2,
                gutter_bg: 0xF7E8EC,
                accent_strip: Some(0xCE5F78),
                border: theme::with_alpha(0xC94A67, 0.22),
                soft_col_divider: theme::with_alpha(0xC94A67, 0.07),
            },
            (NoteTint::Rose, true) => TintPalette {
                card_bg: 0x2D2025,
                header_bg: 0x35252B,
                stripe_bg: 0x312329,
                table_head_bg: 0x3B2930,
                gutter_bg: 0x33242A,
                accent_strip: Some(0xC86B81),
                border: theme::with_alpha(0xEFA1AE, 0.20),
                soft_col_divider: theme::with_alpha(0xEFA1AE, 0.06),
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
