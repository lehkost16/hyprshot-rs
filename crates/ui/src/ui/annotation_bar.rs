//! Shared modern annotation toolbar primitives reused by both `slate_capture` and `slate_stage`.

use crate::ui::theme::{self, StudioTheme};
use gpui::{
    App, Div, InteractiveElement, IntoElement, MouseButton, MouseDownEvent, ParentElement, Styled,
    Window, div, prelude::*, px, rgb, rgba, svg,
};

pub fn bar_divider(t: &StudioTheme, height: f32) -> impl IntoElement {
    div().w(px(1.0)).h(px(height)).mx(px(2.0)).bg(t.hairline())
}

/// Active tool name paired with a subtle keycap shortcut aligned with `primitives::keycap`.
pub fn tool_identity_pill(
    t: &StudioTheme,
    label: &'static str,
    shortcut: &'static str,
) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap(px(5.0))
        .child(
            div()
                .text_xs()
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(rgb(t.text_primary))
                .whitespace_nowrap()
                .child(label),
        )
        .child(
            div()
                .h(px(18.0))
                .px(px(5.0))
                .rounded(px(5.0))
                .bg(t.ctl_fill())
                .border_1()
                .border_color(t.hairline())
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(10.5))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(rgb(t.text_secondary))
                .child(shortcut),
        )
}

/// Connected segmented control track holding mutually-exclusive annotation variants or sizes.
pub fn variant_trough(t: &StudioTheme) -> Div {
    div()
        .p(px(2.0))
        .rounded(px(9.0))
        .bg(t.ctl_fill())
        .border_1()
        .border_color(t.hairline())
        .flex()
        .flex_row()
        .items_center()
        .gap(px(2.0))
}

/// Primary toolbar icon toggle with theme-adaptive active tint and `:hover`/`:active` ergonomics.
pub fn primary_tool_btn(
    t: &StudioTheme,
    icon: &'static str,
    is_active: bool,
    is_disabled: bool,
    handler: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let icon_color: gpui::Hsla = if is_disabled {
        theme::with_alpha(t.text_muted, 0.42)
    } else if is_active {
        rgb(t.accent).into()
    } else {
        rgb(t.text_primary).into()
    };
    let active_bg = theme::with_alpha(t.accent, if t.is_dark { 0.22 } else { 0.12 });
    let active_border = theme::with_alpha(t.accent, if t.is_dark { 0.45 } else { 0.36 });
    let hover_bg = if is_active {
        theme::with_alpha(t.accent, if t.is_dark { 0.28 } else { 0.17 })
    } else {
        t.ctl_hover()
    };
    let press_bg = t.ctl_active();

    div()
        .id(("ann-tool", icon.as_ptr() as usize))
        .size(px(36.0))
        .rounded(px(8.0))
        .bg(if !is_disabled && is_active {
            active_bg
        } else {
            rgba(0x00000000).into()
        })
        .border_1()
        .border_color(if !is_disabled && is_active {
            active_border
        } else {
            rgba(0x00000000).into()
        })
        .flex()
        .items_center()
        .justify_center()
        .when(!is_disabled, |d| {
            d.cursor_pointer()
                .hover(move |s| s.bg(hover_bg))
                .active(move |s| s.bg(press_bg))
                .on_mouse_down(MouseButton::Left, handler)
        })
        .child(svg().path(icon).size(px(20.0)).text_color(icon_color))
}

/// Icon variant option inside `variant_trough` (raised active pill + tactile press feedback).
pub fn sub_icon_toggle(
    t: &StudioTheme,
    icon: &'static str,
    active: bool,
    handler: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let hover_bg = t.ctl_hover();
    let press_bg = t.ctl_active();
    div()
        .id(("ann-sub", icon.as_ptr() as usize))
        .size(px(28.0))
        .rounded(px(7.0))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .bg(if active {
            t.segmented_pill_bg()
        } else {
            rgba(0x00000000).into()
        })
        .when(active, |d| {
            d.border_1()
                .border_color(t.hairline())
                .shadow(t.raised_pill_shadows())
        })
        .when(!active, |d| d.hover(move |s| s.bg(hover_bg)))
        .active(move |s| s.bg(press_bg))
        .on_mouse_down(MouseButton::Left, handler)
        .child(svg().path(icon).size(px(17.0)).text_color(if active {
            rgb(t.accent)
        } else {
            rgb(t.text_secondary)
        }))
}

/// Short label variant option inside `variant_trough` (e.g. `直箭` / `弯箭`).
pub fn segmented_chip_toggle(
    t: &StudioTheme,
    label: &'static str,
    active: bool,
    handler: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let hover_fg = t.text_primary;
    let hover_bg = t.ctl_hover();
    let press_bg = t.ctl_active();
    div()
        .id(("ann-seg", label.as_ptr() as usize))
        .h(px(26.0))
        .px(px(9.0))
        .rounded(px(7.0))
        .bg(if active {
            t.segmented_pill_bg()
        } else {
            rgba(0x00000000).into()
        })
        .when(active, |d| {
            d.border_1()
                .border_color(t.hairline())
                .shadow(t.raised_pill_shadows())
        })
        .flex()
        .items_center()
        .justify_center()
        .whitespace_nowrap()
        .text_size(px(11.5))
        .font_weight(if active {
            gpui::FontWeight::SEMIBOLD
        } else {
            gpui::FontWeight::MEDIUM
        })
        .text_color(rgb(if active { t.accent } else { t.text_secondary }))
        .cursor_pointer()
        .when(!active, |d| {
            d.hover(move |s| s.bg(hover_bg).text_color(rgb(hover_fg)))
        })
        .active(move |s| s.bg(press_bg))
        .on_mouse_down(MouseButton::Left, handler)
        .child(label)
}

/// S/M/L font size dot button inside `variant_trough`.
pub fn size_dot_btn(
    t: &StudioTheme,
    dot_px: f32,
    active: bool,
    handler: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let hover_bg = t.ctl_hover();
    let press_bg = t.ctl_active();
    div()
        .id(("ann-size", dot_px.to_bits()))
        .size(px(28.0))
        .rounded(px(7.0))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .bg(if active {
            t.segmented_pill_bg()
        } else {
            rgba(0x00000000).into()
        })
        .when(active, |d| {
            d.border_1()
                .border_color(t.hairline())
                .shadow(t.raised_pill_shadows())
        })
        .when(!active, |d| d.hover(move |s| s.bg(hover_bg)))
        .active(move |s| s.bg(press_bg))
        .on_mouse_down(MouseButton::Left, handler)
        .child(div().size(px(dot_px)).rounded_full().bg(if active {
            rgb(t.accent)
        } else {
            rgb(t.text_secondary)
        }))
}

/// Modern concentric-ring color swatch with hover halo and active contrast ring.
pub fn color_swatch(
    t: &StudioTheme,
    c: [u8; 4],
    is_active: bool,
    handler: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let is_light = c[0] > 225 && c[1] > 225 && c[2] > 225;
    let hover_bg = t.ctl_hover();
    let press_bg = t.ctl_active();
    let ring_color: gpui::Hsla = if is_active {
        rgb(t.text_primary).into()
    } else {
        rgba(0x00000000).into()
    };

    div()
        .id(("ann-swatch", u32::from_be_bytes(c)))
        .size(px(24.0))
        .p(px(2.0))
        .rounded_full()
        .border(if is_active { px(1.5) } else { px(0.0) })
        .border_color(ring_color)
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .when(!is_active, |d| d.hover(move |s| s.bg(hover_bg)))
        .active(move |s| s.bg(press_bg))
        .on_mouse_down(MouseButton::Left, handler)
        .child(
            div()
                .size(if is_active { px(17.0) } else { px(18.0) })
                .rounded_full()
                .bg(theme::rgba_u8(c))
                .border_1()
                .border_color(if is_light {
                    t.hairline_strong()
                } else {
                    t.hairline()
                }),
        )
}

/// Semantic danger pill for deleting the selected annotation.
pub fn delete_action_pill(
    t: &StudioTheme,
    handler: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let bg = theme::with_alpha(t.danger, if t.is_dark { 0.16 } else { 0.08 });
    let hover_bg = theme::with_alpha(t.danger, if t.is_dark { 0.25 } else { 0.14 });
    let active_bg = theme::with_alpha(t.danger, if t.is_dark { 0.34 } else { 0.22 });
    div()
        .id("ann-delete")
        .h(px(28.0))
        .px(px(9.0))
        .rounded(px(7.0))
        .bg(bg)
        .border_1()
        .border_color(theme::with_alpha(t.danger, 0.24))
        .hover(move |s| s.bg(hover_bg))
        .active(move |s| s.bg(active_bg))
        .flex()
        .items_center()
        .gap(px(4.0))
        .cursor_pointer()
        .on_mouse_down(MouseButton::Left, handler)
        .child(
            svg()
                .path("trash.svg")
                .size(px(14.0))
                .text_color(rgb(t.danger)),
        )
        .child(
            div()
                .text_xs()
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(rgb(t.danger))
                .whitespace_nowrap()
                .child("删除"),
        )
}
