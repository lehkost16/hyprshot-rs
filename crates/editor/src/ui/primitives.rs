//! Hyshot shared GPUI primitives: 4px spacing grid, neutral surface steps + 1px hairlines,
//! solid action fills (no surface gradients or colored glows), and release-click controls.

use crate::ui::theme::{self, StudioTheme};
use gpui::{
    App, ClickEvent, Div, ElementId, InteractiveElement, IntoElement, ParentElement, Stateful,
    Styled, Window, div, prelude::*, px, rgb, rgba, svg,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PillTone {
    Primary,
    Secondary,
    Danger,
    Teal,
}

/// Neutral raised surface container on the 4px spacing grid.
pub fn studio_card(t: &StudioTheme) -> Div {
    div()
        .w_full()
        .rounded(px(14.0))
        .bg(rgb(t.bg_surface))
        .border_1()
        .border_color(t.hairline())
        .shadow(t.card_shadows())
        .flex()
        .flex_col()
}

/// Subtle 1px alpha hairline separator inside grouped surfaces.
pub fn hairline_divider(t: &StudioTheme) -> impl IntoElement {
    div().w_full().h(px(1.0)).bg(t.hairline())
}

/// Solid action button using `on_click` (fires on release) with `:active` press feedback.
pub fn studio_pill_button(
    id: impl Into<gpui::ElementId>,
    t: &StudioTheme,
    label: impl Into<String>,
    icon: Option<&'static str>,
    tone: PillTone,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let label = label.into();
    let base = div()
        .id(id)
        .h(t.sp(36.0))
        .px(t.sp(12.0))
        .rounded(px(10.0))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(8.0))
        .cursor_pointer();

    let (styled, fg_u32) = match tone {
        PillTone::Primary => {
            let hover_bg = t.primary_pill_hover_bg();
            let active_bg = rgb(theme::mix_rgb(t.accent, 0x000000, 0.18));
            (
                base.bg(t.primary_pill_bg())
                    .shadow(t.accent_cta_shadows())
                    .hover(move |s| s.bg(hover_bg))
                    .active(move |s| s.bg(active_bg)),
                t.accent_fg,
            )
        }
        PillTone::Secondary => {
            let hover_bg = t.ctl_hover();
            let active_bg = t.ctl_active();
            (
                base.bg(rgb(t.bg_surface))
                    .border_1()
                    .border_color(t.hairline())
                    .hover(move |s| s.bg(hover_bg))
                    .active(move |s| s.bg(active_bg)),
                t.text_primary,
            )
        }
        PillTone::Danger => {
            let hover_bg = rgb(theme::mix_rgb(t.danger, 0x000000, 0.12));
            let active_bg = rgb(theme::mix_rgb(t.danger, 0x000000, 0.22));
            (
                base.bg(rgb(t.danger))
                    .hover(move |s| s.bg(hover_bg))
                    .active(move |s| s.bg(active_bg)),
                0xFFFFFF,
            )
        }
        PillTone::Teal => {
            let hover_bg = rgb(theme::mix_rgb(t.teal, 0x000000, 0.12));
            let active_bg = rgb(theme::mix_rgb(t.teal, 0x000000, 0.22));
            (
                base.bg(rgb(t.teal))
                    .hover(move |s| s.bg(hover_bg))
                    .active(move |s| s.bg(active_bg)),
                0xFFFFFF,
            )
        }
    };

    styled
        .on_click(on_click)
        .when_some(icon, |row, path| {
            row.child(svg().path(path).size(t.sp(16.0)).text_color(rgb(fg_u32)))
        })
        .child(
            div()
                .whitespace_nowrap()
                .text_size(t.fs(13.0))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(rgb(fg_u32))
                .child(label),
        )
}

/// Compact 36×20 capsule toggle switch with release-click ergonomics.
pub fn studio_toggle(
    id: impl Into<ElementId>,
    t: &StudioTheme,
    checked: bool,
    on_toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let track_bg = if checked {
        rgb(t.accent).into()
    } else {
        t.toggle_off_track()
    };
    let active_bg = if checked {
        rgb(theme::mix_rgb(t.accent, 0x000000, 0.14)).into()
    } else {
        t.ctl_active()
    };
    div()
        .id(id)
        .w(t.sp(36.0))
        .h(t.sp(20.0))
        .p(px(2.0))
        .rounded(px(999.0))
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
                .bg(rgb(0xFFFFFF))
                .shadow(t.thumb_shadows()),
        )
}

/// Connected segmented control track holding raised active options (nested radius: 8px outer, 6px inner).
pub fn segmented_trough(t: &StudioTheme) -> Div {
    div()
        .p(px(2.0))
        .rounded(px(10.0))
        .bg(t.ctl_fill())
        .border_1()
        .border_color(t.hairline())
        .flex()
        .flex_row()
        .items_center()
        .gap(px(2.0))
}

/// Single option inside a `segmented_trough` with real `on_click` and `:active` press state.
pub fn segmented_pill(
    id: impl Into<ElementId>,
    t: &StudioTheme,
    label: impl Into<String>,
    active: bool,
    on_select: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let hover_fg = t.text_primary;
    let press_bg = t.ctl_active();
    let pill_bg = if active {
        t.segmented_pill_bg()
    } else {
        rgba(0x00000000).into()
    };
    div()
        .id(id)
        .h(t.sp(28.0))
        .px(t.sp(12.0))
        .rounded(px(8.0))
        .bg(pill_bg)
        .when(active, |d| {
            d.border_1()
                .border_color(t.hairline())
                .shadow(t.raised_pill_shadows())
        })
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
        .on_click(on_select)
        .child(label.into())
}

/// Quiet section label for inspector panels and setting groups (sentence case, muted role).
pub fn inspector_section_label(t: &StudioTheme, label: &'static str) -> impl IntoElement {
    div()
        .text_size(t.fs(12.0))
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(rgb(t.text_muted))
        .child(label)
}

/// Subtle shortcut keycap mirroring Hyshot's viewfinder aesthetic.
pub fn keycap(t: &StudioTheme, label: &'static str) -> impl IntoElement {
    div()
        .h(t.sp(20.0))
        .px(t.sp(6.0))
        .rounded(px(5.0))
        .bg(t.ctl_fill())
        .border_1()
        .border_color(t.hairline())
        .flex()
        .items_center()
        .justify_center()
        .text_size(t.fs(11.0))
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(rgb(t.text_muted))
        .child(label)
}
