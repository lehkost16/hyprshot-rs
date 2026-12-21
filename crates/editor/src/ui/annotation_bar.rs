//! Shared annotation toolbar primitives reused by both `capture_ui` and `editor_view`.

use crate::ui::theme::{self, StudioTheme};
use gpui::{
    App, InteractiveElement, IntoElement, MouseButton, MouseDownEvent, ParentElement, Styled,
    Window, div, px, rgb, rgba, svg,
};

pub fn bar_divider(t: &StudioTheme, height: f32) -> impl IntoElement {
    div().w(px(1.0)).h(px(height)).mx(px(2.0)).bg(t.hairline())
}

pub fn sub_icon_toggle(
    t: &StudioTheme,
    icon: &'static str,
    active: bool,
    handler: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let hover_bg = t.ctl_hover();
    div()
        .size(px(28.0))
        .rounded(px(7.0))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .bg(if active {
            theme::with_alpha(t.accent, 0.14)
        } else {
            rgba(0x00000000).into()
        })
        .border_1()
        .border_color(if active {
            theme::with_alpha(t.accent, 0.45)
        } else {
            rgba(0x00000000).into()
        })
        .hover(move |s| s.bg(hover_bg))
        .on_mouse_down(MouseButton::Left, handler)
        .child(svg().path(icon).size(px(18.0)).text_color(if active {
            rgb(t.accent)
        } else {
            rgb(t.text_primary)
        }))
}

pub fn size_dot_btn(
    t: &StudioTheme,
    dot_px: f32,
    active: bool,
    handler: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let hover_fill = t.ctl_hover();
    div()
        .size(px(28.0))
        .rounded(px(7.0))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .bg(if active {
            theme::with_alpha(t.accent, 0.14)
        } else {
            rgba(0x00000000).into()
        })
        .border_1()
        .border_color(if active {
            theme::with_alpha(t.accent, 0.45)
        } else {
            rgba(0x00000000).into()
        })
        .hover(move |s| s.bg(hover_fill))
        .on_mouse_down(MouseButton::Left, handler)
        .child(div().size(px(dot_px)).rounded_full().bg(if active {
            rgb(t.accent)
        } else {
            rgb(t.text_primary)
        }))
}

pub fn color_swatch(
    t: &StudioTheme,
    c: [u8; 4],
    is_active: bool,
    handler: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let is_white = c[0] > 235 && c[1] > 235 && c[2] > 235;
    div()
        .size(px(22.0))
        .rounded_full()
        .bg(theme::rgba_u8(c))
        .border(if is_active { px(2.5) } else { px(1.0) })
        .border_color(if is_active {
            rgb(t.text_primary).into()
        } else if is_white {
            t.hairline_strong()
        } else {
            t.hairline()
        })
        .cursor_pointer()
        .on_mouse_down(MouseButton::Left, handler)
}
