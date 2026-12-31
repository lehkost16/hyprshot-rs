//! Slate shared GPUI primitives: strict 4px grid, nested corner radii (`12 -> 8 -> 4`),
//! neutral surface steps + 1px graphite hairlines, contrast-verified foregrounds,
//! visible focus borders, and release-click ergonomics.

use crate::ui::theme::{self, StudioTheme};
use gpui::{
    App, ClickEvent, Div, ElementId, InteractiveElement, IntoElement, ParentElement, Stateful,
    Styled, Window, div, prelude::*, px, rgb, rgba, svg,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ButtonVariant {
    Primary,
    Secondary,
    Ghost,
    Danger,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ButtonSize {
    Sm,
    Md,
    Lg,
}

impl ButtonSize {
    pub fn height_px(self) -> f32 {
        match self {
            Self::Sm => 28.0,
            Self::Md => 32.0,
            Self::Lg => 36.0,
        }
    }

    pub fn pad_x_px(self) -> f32 {
        match self {
            Self::Sm => 8.0,
            Self::Md => 12.0,
            Self::Lg => 16.0,
        }
    }

    pub fn font_px(self) -> f32 {
        match self {
            Self::Sm => 12.0,
            Self::Md | Self::Lg => 13.0,
        }
    }
}

/// Legacy button tone alias kept for backwards compatibility during Wave 2 migration.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PillTone {
    Primary,
    Secondary,
    Danger,
    Teal,
}

/// Neutral raised surface container on the 4px spacing grid (`12px` card radius + 1px hairline).
pub fn studio_card(t: &StudioTheme) -> Div {
    div()
        .w_full()
        .rounded(px(theme::R_CARD))
        .bg(rgb(t.bg_surface))
        .border_1()
        .border_color(t.border_subtle())
        .shadow(t.card_shadows())
        .flex()
        .flex_col()
}

/// Subtle 1px alpha hairline separator inside grouped surfaces.
pub fn hairline_divider(t: &StudioTheme) -> impl IntoElement {
    div().w_full().h(px(1.0)).bg(t.border_subtle())
}

/// Static circular indicator dot (no pulse/glow loops).
pub fn status_dot(color_hex: u32, size_px: f32) -> impl IntoElement {
    div()
        .flex_shrink_0()
        .size(px(size_px))
        .rounded_full()
        .bg(rgb(color_hex))
}

/// Monospace container for tabular figures, timers, shortcut keycaps, and HEX/RGB/HSL values.
pub fn mono_text(t: &StudioTheme) -> Div {
    div().font_family(t.mono_font())
}

/// Unified Unslop button: 4px grid, `8px` control radius, optional 16px SVG icon,
/// optional right monospace keycap, contrast-checked fg, focus border, and release `on_click`.
#[allow(clippy::too_many_arguments)]
pub fn studio_button(
    id: impl Into<ElementId>,
    t: &StudioTheme,
    label: impl Into<String>,
    icon: Option<&'static str>,
    shortcut: Option<&'static str>,
    variant: ButtonVariant,
    size: ButtonSize,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let label = label.into();
    let focus_ring = t.focus_ring();
    let base = div()
        .id(id)
        .h(t.sp(size.height_px()))
        .px(t.sp(size.pad_x_px()))
        .rounded(px(theme::R_CONTROL))
        .border_1()
        .flex()
        .items_center()
        .justify_center()
        .gap(t.sp(theme::SPACE_2))
        .cursor_pointer()
        .focus(move |s| s.border_color(focus_ring));

    let (styled, text_fg, icon_fg, is_solid_accent) = match variant {
        ButtonVariant::Primary => {
            let fg = t.accent_fg_safe();
            let hover_bg = t.primary_pill_hover_bg();
            let active_bg = t.primary_pill_active_bg();
            (
                base.bg(t.primary_pill_bg())
                    .border_color(rgb(t.accent))
                    .shadow(t.accent_cta_shadows())
                    .hover(move |s| s.bg(hover_bg))
                    .active(move |s| s.bg(active_bg)),
                fg,
                fg,
                true,
            )
        }
        ButtonVariant::Secondary => {
            let hover_bg = t.ctl_hover();
            let hover_border = t.border_strong();
            let active_bg = t.ctl_active();
            (
                base.bg(rgb(t.bg_surface))
                    .border_color(t.border_subtle())
                    .hover(move |s| s.bg(hover_bg).border_color(hover_border))
                    .active(move |s| s.bg(active_bg)),
                t.text_primary,
                t.text_secondary,
                false,
            )
        }
        ButtonVariant::Ghost => {
            let hover_bg = t.ctl_hover();
            let hover_fg = t.text_primary;
            let active_bg = t.ctl_active();
            (
                base.bg(rgba(0x00000000))
                    .border_color(rgba(0x00000000))
                    .hover(move |s| s.bg(hover_bg).text_color(rgb(hover_fg)))
                    .active(move |s| s.bg(active_bg)),
                t.text_secondary,
                t.text_secondary,
                false,
            )
        }
        ButtonVariant::Danger => {
            let fg = theme::contrast_fg(t.danger);
            let hover_target = if t.is_dark { 0xFFFFFF } else { 0x000000 };
            let hover_bg = rgb(theme::mix_rgb(t.danger, hover_target, 0.10));
            let active_bg = rgb(theme::mix_rgb(t.danger, 0x000000, 0.18));
            (
                base.bg(rgb(t.danger))
                    .border_color(rgb(t.danger))
                    .hover(move |s| s.bg(hover_bg))
                    .active(move |s| s.bg(active_bg)),
                fg,
                fg,
                true,
            )
        }
    };

    styled
        .on_click(on_click)
        .when_some(icon, |row, path| {
            row.child(svg().path(path).size(t.sp(16.0)).text_color(rgb(icon_fg)))
        })
        .child(
            div()
                .whitespace_nowrap()
                .text_size(t.fs(size.font_px()))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(rgb(text_fg))
                .child(label),
        )
        .when_some(shortcut, |row, key| {
            if is_solid_accent {
                row.child(keycap_on_accent(t, key, text_fg))
            } else {
                row.child(keycap(t, key))
            }
        })
}

/// Square icon-only button (`28px` / `32px` / `36px`, `8px` radius, centered 16px SVG icon).
pub fn studio_icon_button(
    id: impl Into<ElementId>,
    t: &StudioTheme,
    icon: &'static str,
    variant: ButtonVariant,
    size: ButtonSize,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let focus_ring = t.focus_ring();
    let base = div()
        .id(id)
        .size(t.sp(size.height_px()))
        .rounded(px(theme::R_CONTROL))
        .border_1()
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .focus(move |s| s.border_color(focus_ring));

    let (styled, icon_fg) = match variant {
        ButtonVariant::Primary => {
            let fg = t.accent_fg_safe();
            let hover_bg = t.primary_pill_hover_bg();
            let active_bg = t.primary_pill_active_bg();
            (
                base.bg(t.primary_pill_bg())
                    .border_color(rgb(t.accent))
                    .shadow(t.accent_cta_shadows())
                    .hover(move |s| s.bg(hover_bg))
                    .active(move |s| s.bg(active_bg)),
                fg,
            )
        }
        ButtonVariant::Secondary => {
            let hover_bg = t.ctl_hover();
            let hover_border = t.border_strong();
            let active_bg = t.ctl_active();
            (
                base.bg(rgb(t.bg_surface))
                    .border_color(t.border_subtle())
                    .hover(move |s| s.bg(hover_bg).border_color(hover_border))
                    .active(move |s| s.bg(active_bg)),
                t.text_primary,
            )
        }
        ButtonVariant::Ghost => {
            let hover_bg = t.ctl_hover();
            let active_bg = t.ctl_active();
            (
                base.bg(rgba(0x00000000))
                    .border_color(rgba(0x00000000))
                    .hover(move |s| s.bg(hover_bg))
                    .active(move |s| s.bg(active_bg)),
                t.text_secondary,
            )
        }
        ButtonVariant::Danger => {
            let fg = theme::contrast_fg(t.danger);
            let hover_target = if t.is_dark { 0xFFFFFF } else { 0x000000 };
            let hover_bg = rgb(theme::mix_rgb(t.danger, hover_target, 0.10));
            let active_bg = rgb(theme::mix_rgb(t.danger, 0x000000, 0.18));
            (
                base.bg(rgb(t.danger))
                    .border_color(rgb(t.danger))
                    .hover(move |s| s.bg(hover_bg))
                    .active(move |s| s.bg(active_bg)),
                fg,
            )
        }
    };

    styled
        .on_click(on_click)
        .child(svg().path(icon).size(t.sp(16.0)).text_color(rgb(icon_fg)))
}

/// Compatibility button wrapper preserved for Wave 2 callers (`ButtonSize::Lg` = 36px, contrast-safe fg).
pub fn studio_pill_button(
    id: impl Into<ElementId>,
    t: &StudioTheme,
    label: impl Into<String>,
    icon: Option<&'static str>,
    tone: PillTone,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    match tone {
        PillTone::Primary => studio_button(
            id,
            t,
            label,
            icon,
            None,
            ButtonVariant::Primary,
            ButtonSize::Lg,
            on_click,
        ),
        PillTone::Secondary => studio_button(
            id,
            t,
            label,
            icon,
            None,
            ButtonVariant::Secondary,
            ButtonSize::Lg,
            on_click,
        ),
        PillTone::Danger => studio_button(
            id,
            t,
            label,
            icon,
            None,
            ButtonVariant::Danger,
            ButtonSize::Lg,
            on_click,
        ),
        PillTone::Teal => {
            let fg = theme::contrast_fg(t.teal);
            let hover_target = if t.is_dark { 0xFFFFFF } else { 0x000000 };
            let hover_bg = rgb(theme::mix_rgb(t.teal, hover_target, 0.10));
            let active_bg = rgb(theme::mix_rgb(t.teal, 0x000000, 0.18));
            let focus_ring = t.focus_ring();
            div()
                .id(id)
                .h(t.sp(ButtonSize::Lg.height_px()))
                .px(t.sp(12.0))
                .rounded(px(theme::R_CONTROL))
                .bg(rgb(t.teal))
                .border_1()
                .border_color(rgb(t.teal))
                .flex()
                .items_center()
                .justify_center()
                .gap(px(theme::SPACE_2))
                .cursor_pointer()
                .hover(move |s| s.bg(hover_bg))
                .active(move |s| s.bg(active_bg))
                .focus(move |s| s.border_color(focus_ring))
                .on_click(on_click)
                .when_some(icon, |row, path| {
                    row.child(svg().path(path).size(t.sp(16.0)).text_color(rgb(fg)))
                })
                .child(
                    div()
                        .whitespace_nowrap()
                        .text_size(t.fs(13.0))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(rgb(fg))
                        .child(label.into()),
                )
        }
    }
}

/// Compact 36×20 capsule toggle switch (2px inset, 16px thumb) with release-click ergonomics.
pub fn toggle_switch(
    id: impl Into<ElementId>,
    t: &StudioTheme,
    checked: bool,
    on_toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let track_bg: gpui::Hsla = if checked {
        rgb(t.accent).into()
    } else {
        t.toggle_off_track()
    };
    let active_bg: gpui::Hsla = if checked {
        rgb(theme::mix_rgb(t.accent, 0x000000, 0.16)).into()
    } else {
        t.ctl_active()
    };
    let thumb_fg = if checked {
        t.accent_fg_safe()
    } else {
        0xFFFFFF
    };
    div()
        .id(id)
        .w(t.sp(36.0))
        .h(t.sp(20.0))
        .p(px(2.0))
        .rounded_full()
        .bg(track_bg)
        .flex()
        .items_center()
        .justify_end()
        .when(!checked, |d| d.justify_start())
        .cursor_pointer()
        .active(move |s| s.bg(active_bg))
        .on_click(on_toggle)
        .child(
            div()
                .size(t.sp(16.0))
                .rounded_full()
                .bg(rgb(thumb_fg))
                .shadow(t.thumb_shadows()),
        )
}

/// Compatibility alias forwarding to `toggle_switch`.
pub fn studio_toggle(
    id: impl Into<ElementId>,
    t: &StudioTheme,
    checked: bool,
    on_toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    toggle_switch(id, t, checked, on_toggle)
}

/// Connected segmented control track (`10px` outer radius, `2px` pad -> `8px` nested inner items).
pub fn segmented_trough(t: &StudioTheme) -> Div {
    div()
        .p(px(2.0))
        .rounded(px(theme::R_TROUGH))
        .bg(t.ctl_fill())
        .border_1()
        .border_color(t.border_subtle())
        .flex()
        .flex_row()
        .items_center()
        .gap(px(2.0))
}

/// Single option inside a `segmented_trough` (`8px` inner radius, active surface step + 1px hairline).
pub fn segmented_item(
    id: impl Into<ElementId>,
    t: &StudioTheme,
    label: impl Into<String>,
    active: bool,
    on_select: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let hover_fg = t.text_primary;
    let press_bg = t.ctl_active();
    let focus_ring = t.focus_ring();
    let pill_bg = if active {
        t.segmented_pill_bg()
    } else {
        rgba(0x00000000).into()
    };
    let border_col = if active {
        t.border_subtle()
    } else {
        rgba(0x00000000).into()
    };
    div()
        .id(id)
        .h(t.sp(28.0))
        .px(t.sp(12.0))
        .rounded(theme::inner_radius(theme::R_TROUGH, 2.0))
        .bg(pill_bg)
        .border_1()
        .border_color(border_col)
        .when(active, |d| d.shadow(t.raised_pill_shadows()))
        .flex()
        .items_center()
        .justify_center()
        .whitespace_nowrap()
        .text_size(t.fs(12.0))
        .font_weight(if active {
            gpui::FontWeight::MEDIUM
        } else {
            gpui::FontWeight::NORMAL
        })
        .text_color(rgb(if active {
            t.text_primary
        } else {
            t.text_secondary
        }))
        .cursor_pointer()
        .hover(move |s| s.text_color(rgb(hover_fg)))
        .active(move |s| s.bg(press_bg))
        .focus(move |s| s.border_color(focus_ring))
        .on_click(on_select)
        .child(label.into())
}

/// Compatibility alias forwarding to `segmented_item`.
pub fn segmented_pill(
    id: impl Into<ElementId>,
    t: &StudioTheme,
    label: impl Into<String>,
    active: bool,
    on_select: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    segmented_item(id, t, label, active, on_select)
}

/// Quiet section label for inspector panels and setting groups (sentence case, muted ink).
pub fn inspector_section_label(t: &StudioTheme, label: &'static str) -> impl IntoElement {
    div()
        .text_size(t.fs(12.0))
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(rgb(t.text_muted))
        .child(label)
}

/// Signature monospace shortcut keycap (`4px` radius, `1px` hairline) mirroring Slate's reticle.
pub fn keycap(t: &StudioTheme, label: &'static str) -> impl IntoElement {
    div()
        .h(t.sp(20.0))
        .min_w(t.sp(20.0))
        .px(t.sp(theme::SPACE_1))
        .rounded(px(theme::R_BADGE))
        .bg(t.ctl_fill())
        .border_1()
        .border_color(t.border_subtle())
        .flex()
        .items_center()
        .justify_center()
        .font_family(t.mono_font())
        .text_size(t.fs(12.0))
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(rgb(t.text_muted))
        .child(label)
}

/// Contrast-matched signature keycap placed inside solid accent/danger buttons.
pub fn keycap_on_accent(t: &StudioTheme, label: &'static str, fg_hex: u32) -> impl IntoElement {
    div()
        .h(t.sp(20.0))
        .min_w(t.sp(20.0))
        .px(t.sp(theme::SPACE_1))
        .rounded(px(theme::R_BADGE))
        .bg(theme::with_alpha(fg_hex, 0.16))
        .border_1()
        .border_color(theme::with_alpha(fg_hex, 0.24))
        .flex()
        .items_center()
        .justify_center()
        .font_family(t.mono_font())
        .text_size(t.fs(12.0))
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(rgb(fg_hex))
        .child(label)
}
