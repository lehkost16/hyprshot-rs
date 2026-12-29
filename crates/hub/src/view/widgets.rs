use super::*;
use slate_core::NoteTint;

// =============================================================================
// Hub-Specific Domain Helpers Built Strictly on `slate_ui::ui::{theme, primitives}`
// =============================================================================

pub(super) fn hex_rgb_to_array(hex: u32) -> [u8; 3] {
    [
        ((hex >> 16) & 0xFF) as u8,
        ((hex >> 8) & 0xFF) as u8,
        (hex & 0xFF) as u8,
    ]
}

pub(super) fn next_self_timer_secs(current: u32) -> u32 {
    match current {
        0 => 3,
        3 => 5,
        5 => 10,
        _ => 0,
    }
}

pub(super) fn self_timer_label(secs: u32) -> &'static str {
    match secs {
        3 => "3s",
        5 => "5s",
        10 => "10s",
        _ => "即刻",
    }
}

pub(super) fn note_format_label(short_tag: &str) -> &'static str {
    match short_tag {
        "表" => "表格",
        "键" => "键值",
        "清" => "清单",
        "码" => "代码",
        _ => "文本",
    }
}

pub(super) fn sanitize_preview_tabs(text: &str) -> String {
    text.replace('\t', "  ")
}

/// Real-tint paper wash tokens harmonized with the crisp slate-stone light & dark ramp.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct NotePaperStyle {
    pub well_bg: u32,
    pub swatch_hex: u32,
    pub accent_strip: Option<u32>,
}

pub(super) fn note_paper_style(tint: NoteTint, t: &StudioTheme) -> NotePaperStyle {
    match (tint, t.is_dark) {
        (NoteTint::Paper, false) => NotePaperStyle {
            well_bg: t.bg_canvas,
            swatch_hex: 0xE5E8EE,
            accent_strip: None,
        },
        (NoteTint::Paper, true) => NotePaperStyle {
            well_bg: t.bg_canvas,
            swatch_hex: 0x4C525E,
            accent_strip: None,
        },
        (NoteTint::Amber, false) => NotePaperStyle {
            well_bg: 0xFFFBF0,
            swatch_hex: 0xF0C962,
            accent_strip: Some(0xD4A234),
        },
        (NoteTint::Amber, true) => NotePaperStyle {
            well_bg: 0x26221A,
            swatch_hex: 0xC49A3A,
            accent_strip: Some(0xCCA042),
        },
        (NoteTint::Sage, false) => NotePaperStyle {
            well_bg: 0xF3FAF5,
            swatch_hex: 0x7EC49A,
            accent_strip: Some(0x3B9468),
        },
        (NoteTint::Sage, true) => NotePaperStyle {
            well_bg: 0x1A2520,
            swatch_hex: 0x4E916A,
            accent_strip: Some(0x52A478),
        },
        (NoteTint::Sky, false) => NotePaperStyle {
            well_bg: 0xF2F7FE,
            swatch_hex: 0x82B4EE,
            accent_strip: Some(0x3B76C4),
        },
        (NoteTint::Sky, true) => NotePaperStyle {
            well_bg: 0x1A222E,
            swatch_hex: 0x4E7EB8,
            accent_strip: Some(0x5A90D6),
        },
        (NoteTint::Rose, false) => NotePaperStyle {
            well_bg: 0xFEF5F6,
            swatch_hex: 0xEC9DAA,
            accent_strip: Some(0xC95C74),
        },
        (NoteTint::Rose, true) => NotePaperStyle {
            well_bg: 0x281D22,
            swatch_hex: 0xB56072,
            accent_strip: Some(0xC46A7E),
        },
    }
}

struct HubTooltipView {
    text: SharedString,
    bg: u32,
    fg: u32,
    border: gpui::Hsla,
    shadows: Vec<gpui::BoxShadow>,
    font_size: gpui::Rems,
    max_width: gpui::Pixels,
    pad_x: gpui::Pixels,
    pad_y: gpui::Pixels,
}

impl Render for HubTooltipView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .max_w(self.max_width)
            .px(self.pad_x)
            .py(self.pad_y)
            .rounded(px(theme::R_CONTROL))
            .bg(rgb(self.bg))
            .border_1()
            .border_color(self.border)
            .shadow(self.shadows.clone())
            .text_size(self.font_size)
            .text_color(rgb(self.fg))
            .child(self.text.clone())
    }
}

pub(super) fn hub_tooltip(
    t: &StudioTheme,
    text: impl Into<SharedString>,
) -> impl Fn(&mut Window, &mut App) -> gpui::AnyView + 'static {
    let text = text.into();
    let bg = t.bg_surface;
    let fg = t.text_primary;
    let border = t.border_strong();
    let shadows = t.raised_pill_shadows();
    let font_size = t.fs(12.0);
    let max_width = t.sp(360.0);
    let pad_x = t.sp(8.0);
    let pad_y = t.sp(4.0);
    move |_window, cx| {
        let text = text.clone();
        let shadows = shadows.clone();
        cx.new(move |_| HubTooltipView {
            text,
            bg,
            fg,
            border,
            shadows,
            font_size,
            max_width,
            pad_x,
            pad_y,
        })
        .into()
    }
}

pub(super) fn thumb_cache_path(
    path: &Path,
    modified_secs: u64,
    size_bytes: u64,
) -> Option<PathBuf> {
    use std::hash::{Hash, Hasher};
    let cache_root = slate_core::paths::cache_dir()?.join("thumbs");
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    path.hash(&mut hasher);
    modified_secs.hash(&mut hasher);
    size_bytes.hash(&mut hasher);
    Some(cache_root.join(format!("{:016x}.png", hasher.finish())))
}

pub(super) fn decode_scaled_image_rgba(path: &Path, max_w: u32, max_h: u32) -> Option<RgbaImage> {
    let img = image::open(path).ok()?;
    Some(img.thumbnail(max_w, max_h).to_rgba8())
}

pub(super) fn extract_video_frame_rgba(path: &Path, target_w: u32) -> Option<RgbaImage> {
    if let Some(poster) = slate_ui::config::video_poster_path(path)
        && poster.is_file()
        && let Some(rgba) = decode_scaled_image_rgba(&poster, target_w, target_w)
    {
        return Some(rgba);
    }
    let is_gif = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("gif"));
    if is_gif {
        return decode_scaled_image_rgba(path, target_w, target_w);
    }
    None
}

pub(super) fn load_or_build_thumbnail(
    path: &Path,
    kind: RecentKind,
    modified_secs: u64,
    size_bytes: u64,
    max_w: u32,
    max_h: u32,
) -> Option<(Arc<RgbaImage>, Arc<RenderImage>)> {
    let cache_path = thumb_cache_path(path, modified_secs, size_bytes);
    if let Some(cp) = &cache_path
        && cp.is_file()
        && let Ok(cached) = image::open(cp)
    {
        let rgba = cached.to_rgba8();
        let render = rgba_to_render_image(&rgba);
        return Some((Arc::new(rgba), render));
    }

    let rgba = match kind {
        RecentKind::Image => decode_scaled_image_rgba(path, max_w, max_h)?,
        RecentKind::Video => {
            let frame = extract_video_frame_rgba(path, max_w)?;
            if frame.width() > max_w || frame.height() > max_h {
                image::DynamicImage::ImageRgba8(frame)
                    .thumbnail(max_w, max_h)
                    .to_rgba8()
            } else {
                frame
            }
        }
    };

    if let Some(cp) = &cache_path {
        if let Some(parent) = cp.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = rgba.save_with_format(cp, image::ImageFormat::Png);
    }

    let render = rgba_to_render_image(&rgba);
    Some((Arc::new(rgba), render))
}

pub(super) fn divider(t: &StudioTheme) -> impl IntoElement {
    hairline_divider(t)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn sidebar_nav_item(
    id: impl Into<ElementId>,
    t: &StudioTheme,
    label: impl Into<String>,
    icon: &'static str,
    active: bool,
    badge: Option<String>,
    dot_hex: Option<u32>,
    shortcut: Option<&'static str>,
    handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let label = label.into();
    let hover_bg = if active {
        t.segmented_pill_bg()
    } else {
        t.ctl_hover()
    };
    let active_bg = t.ctl_active();
    let focus_ring = t.focus_ring();
    div()
        .id(id)
        .w_full()
        .h(t.sp(36.0))
        .px(t.sp(8.0))
        .rounded(px(theme::R_CONTROL))
        .bg(if active {
            t.segmented_pill_bg()
        } else {
            rgba(0x00000000).into()
        })
        .border_1()
        .border_color(if active {
            t.border_subtle()
        } else {
            rgba(0x00000000).into()
        })
        .when(active, |d| d.shadow(t.raised_pill_shadows()))
        .flex()
        .items_center()
        .justify_between()
        .gap(t.sp(8.0))
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg))
        .active(move |s| s.bg(active_bg))
        .focus(move |s| s.border_color(focus_ring))
        .on_click(handler)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(t.sp(8.0))
                .child(svg().path(icon).size(t.sp(16.0)).text_color(rgb(if active {
                    t.accent
                } else {
                    t.text_secondary
                })))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .text_size(t.fs(13.0))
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
                        .child(label),
                ),
        )
        .child(
            div()
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap(t.sp(4.0))
                .when_some(dot_hex, |d, hex| {
                    d.child(
                        div()
                            .size(t.sp(8.0))
                            .rounded_full()
                            .bg(rgb(hex))
                            .border_1()
                            .border_color(t.border_strong()),
                    )
                })
                .when_some(badge, |d, b| {
                    d.child(
                        mono_text(t)
                            .text_size(t.fs(12.0))
                            .text_color(rgb(t.text_muted))
                            .child(b),
                    )
                })
                .when_some(shortcut, |d, key| d.child(keycap(t, key))),
        )
}

pub(super) fn sidebar_group_label(t: &StudioTheme, label: &'static str) -> impl IntoElement {
    div()
        .px(t.sp(8.0))
        .pt(t.sp(16.0))
        .pb(t.sp(4.0))
        .text_size(t.fs(12.0))
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(rgb(t.text_muted))
        .child(label)
}

/// Tabular-monospace color readout row with release `on_click` copy.
pub(super) fn color_value_row(
    id: impl Into<ElementId>,
    t: &StudioTheme,
    label: &'static str,
    value: &str,
    handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let hover_bg = t.ctl_hover();
    let active_bg = t.ctl_active();
    let focus_ring = t.focus_ring();
    div()
        .id(id)
        .w_full()
        .min_w_0()
        .h(t.sp(36.0))
        .px(t.sp(12.0))
        .rounded(px(theme::R_CONTROL))
        .bg(t.ctl_fill())
        .border_1()
        .border_color(t.border_subtle())
        .flex()
        .items_center()
        .justify_between()
        .gap(t.sp(12.0))
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg))
        .active(move |s| s.bg(active_bg))
        .focus(move |s| s.border_color(focus_ring))
        .on_click(handler)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(t.sp(12.0))
                .overflow_hidden()
                .child(
                    mono_text(t)
                        .flex_shrink_0()
                        .w(t.sp(36.0))
                        .text_size(t.fs(12.0))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(rgb(t.text_muted))
                        .child(label),
                )
                .child(
                    mono_text(t)
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .text_size(t.fs(13.0))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(rgb(t.text_primary))
                        .child(value.to_string()),
                ),
        )
        .child(
            div()
                .flex_shrink_0()
                .whitespace_nowrap()
                .text_size(t.fs(12.0))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(rgb(t.accent))
                .child("复制"),
        )
}

/// Wayland file drag requires the active pointer-press serial (`on_mouse_down`).
pub(super) fn gallery_drag_button(
    id: impl Into<ElementId>,
    t: &StudioTheme,
    label: &'static str,
    handler: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let hover_bg = t.ctl_hover();
    let hover_border = t.border_strong();
    let active_bg = t.ctl_active();
    div()
        .id(id)
        .flex_1()
        .min_w_0()
        .h(t.sp(32.0))
        .px(t.sp(8.0))
        .rounded(px(theme::R_CONTROL))
        .bg(rgb(t.bg_surface))
        .border_1()
        .border_color(t.border_subtle())
        .flex()
        .items_center()
        .justify_center()
        .gap(t.sp(8.0))
        .cursor_grab()
        .hover(move |s| s.bg(hover_bg).border_color(hover_border))
        .active(move |s| s.bg(active_bg))
        .on_mouse_down(MouseButton::Left, handler)
        .child(
            svg()
                .path("drag-file.svg")
                .size(t.sp(16.0))
                .text_color(rgb(t.text_secondary)),
        )
        .child(
            div()
                .whitespace_nowrap()
                .text_size(t.fs(12.0))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(rgb(t.text_primary))
                .child(label),
        )
}

pub(super) fn input_frame_box(
    t: &StudioTheme,
    editor: Entity<TextEditor>,
    placeholder: &'static str,
    (pad_x, pad_y, min_h): (f32, f32, f32),
    window: &Window,
    cx: &App,
) -> gpui::Div {
    let empty = editor.read(cx).content.is_empty();
    let focused = editor.read(cx).focus_handle.is_focused(window);
    let ed = editor;
    div()
        .relative()
        .px(t.sp(pad_x))
        .py(t.sp(pad_y))
        .rounded(px(theme::R_CONTROL))
        .bg(t.ctl_fill())
        .border_1()
        .border_color(if focused {
            t.focus_ring()
        } else {
            t.border_subtle()
        })
        .min_h(t.sp(min_h))
        .cursor_text()
        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
            ed.update(cx, |state, cx| {
                state.focus_handle.focus(window);
                cx.notify();
            });
            window.prevent_default();
            cx.stop_propagation();
        })
        .when(empty, |d| {
            d.child(
                div()
                    .absolute()
                    .top(t.sp(pad_y))
                    .left(t.sp(pad_x))
                    .right(t.sp(pad_x))
                    .text_size(t.fs(13.0))
                    .text_color(rgb(t.text_muted))
                    .child(placeholder),
            )
        })
}

pub(super) fn inline_input_box(
    t: &StudioTheme,
    editor: Entity<TextEditor>,
    placeholder: &'static str,
    window: &Window,
    cx: &App,
) -> impl IntoElement {
    input_frame_box(
        t,
        editor.clone(),
        placeholder,
        (12.0, 8.0, 36.0),
        window,
        cx,
    )
    .flex()
    .items_center()
    .child(div().flex_1().min_w_0().child(editor))
}

pub(super) fn multiline_input_box(
    t: &StudioTheme,
    scroll_id: &'static str,
    editor: Entity<TextEditor>,
    placeholder: &'static str,
    window: &Window,
    cx: &App,
) -> gpui::Stateful<gpui::Div> {
    input_frame_box(
        t,
        editor.clone(),
        placeholder,
        (12.0, 12.0, 240.0),
        window,
        cx,
    )
    .id(scroll_id)
    .w_full()
    .flex_1()
    .min_h_0()
    .overflow_y_scroll()
    .child(div().w_full().min_w_0().child(editor))
}

pub(super) fn row_icon_label(
    t: &StudioTheme,
    icon: &'static str,
    label: &'static str,
) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap(t.sp(8.0))
        .child(
            svg()
                .path(icon)
                .size(t.sp(16.0))
                .text_color(rgb(t.text_secondary)),
        )
        .child(
            div()
                .whitespace_nowrap()
                .text_size(t.fs(13.0))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(rgb(t.text_primary))
                .child(label),
        )
}

pub(super) fn path_row(
    id: impl Into<ElementId>,
    t: &StudioTheme,
    icon: &'static str,
    label: &'static str,
    path_val: &str,
    action_label: &'static str,
    on_action: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .w_full()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(t.sp(12.0))
        .child(row_icon_label(t, icon, label))
        .child(
            div()
                .flex()
                .items_center()
                .gap(t.sp(8.0))
                .min_w_0()
                .child(
                    mono_text(t)
                        .max_w(t.sp(280.0))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .text_size(t.fs(12.0))
                        .text_color(rgb(t.text_muted))
                        .child(path_val.to_string()),
                )
                .child(studio_button(
                    id,
                    t,
                    action_label,
                    None,
                    None,
                    ButtonVariant::Secondary,
                    ButtonSize::Sm,
                    on_action,
                )),
        )
}

pub(super) fn compact_toggle_row(
    t: &StudioTheme,
    icon: &'static str,
    title: &'static str,
    checked: bool,
    handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .w_full()
        .min_h(t.sp(32.0))
        .flex()
        .items_center()
        .justify_between()
        .gap(t.sp(12.0))
        .child(row_icon_label(t, icon, title))
        .child(toggle_switch(
            SharedString::from(format!("toggle-row-{title}")),
            t,
            checked,
            handler,
        ))
}

pub(super) fn compact_segments<F>(
    id_prefix: &'static str,
    t: &StudioTheme,
    selected: &str,
    options: &[(&'static str, &'static str)],
    cx: &mut Context<HubView>,
    on_select: F,
) -> impl IntoElement
where
    F: Fn(&mut HubView, &'static str, &mut Context<HubView>) + Copy + 'static,
{
    segmented_trough(t).children(options.iter().enumerate().map(|(idx, &(val, text))| {
        let active = selected.eq_ignore_ascii_case(val);
        let seg_id = SharedString::from(format!("{id_prefix}-{idx}"));
        segmented_item(
            seg_id,
            t,
            text,
            active,
            cx.listener(move |this, _, _, cx| {
                on_select(this, val, cx);
            }),
        )
    }))
}

pub(super) fn segmented_row<F>(
    t: &StudioTheme,
    icon: &'static str,
    label: &'static str,
    selected: &str,
    options: &[(&'static str, &'static str)],
    cx: &mut Context<HubView>,
    on_select: F,
) -> impl IntoElement
where
    F: Fn(&mut HubView, &'static str, &mut Context<HubView>) + Copy + 'static,
{
    segmented_row_id(label, t, icon, label, selected, options, cx, on_select)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn segmented_row_id<F>(
    id_prefix: &'static str,
    t: &StudioTheme,
    icon: &'static str,
    label: &'static str,
    selected: &str,
    options: &[(&'static str, &'static str)],
    cx: &mut Context<HubView>,
    on_select: F,
) -> impl IntoElement
where
    F: Fn(&mut HubView, &'static str, &mut Context<HubView>) + Copy + 'static,
{
    div()
        .w_full()
        .min_h(t.sp(32.0))
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(t.sp(8.0))
        .child(row_icon_label(t, icon, label))
        .child(compact_segments(
            id_prefix, t, selected, options, cx, on_select,
        ))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn icon_segmented_row<F>(
    id_prefix: &'static str,
    t: &StudioTheme,
    icon: &'static str,
    label: &'static str,
    selected: &str,
    options: &[(&'static str, &'static str, Option<&'static str>)],
    cx: &mut Context<HubView>,
    on_select: F,
) -> impl IntoElement
where
    F: Fn(&mut HubView, &'static str, &mut Context<HubView>) + Copy + 'static,
{
    let press_bg = t.ctl_active();
    let focus_ring = t.focus_ring();
    div()
        .w_full()
        .min_h(t.sp(32.0))
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(t.sp(8.0))
        .child(row_icon_label(t, icon, label))
        .child(
            segmented_trough(t).children(options.iter().enumerate().map(
                |(idx, &(val, opt_icon, text))| {
                    let active = selected.eq_ignore_ascii_case(val);
                    let seg_id = SharedString::from(format!("{id_prefix}-{idx}"));
                    let hover_fg = t.text_primary;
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
                        .id(seg_id)
                        .h(t.sp(28.0))
                        .px(t.sp(8.0))
                        .rounded(theme::inner_radius(theme::R_TROUGH, 2.0))
                        .bg(pill_bg)
                        .border_1()
                        .border_color(border_col)
                        .when(active, |d| d.shadow(t.raised_pill_shadows()))
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap(t.sp(4.0))
                        .cursor_pointer()
                        .hover(move |s| s.text_color(rgb(hover_fg)))
                        .active(move |s| s.bg(press_bg))
                        .focus(move |s| s.border_color(focus_ring))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            on_select(this, val, cx);
                        }))
                        .child(svg().path(opt_icon).size(t.sp(16.0)).text_color(if active {
                            rgb(t.accent)
                        } else {
                            rgb(t.text_secondary)
                        }))
                        .when_some(text, |pill, lbl| {
                            pill.child(
                                div()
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
                                    .child(lbl),
                            )
                        })
                },
            )),
        )
}

pub(super) fn settings_group(
    t: &StudioTheme,
    title: &'static str,
    hint: Option<String>,
    content: impl IntoElement,
) -> impl IntoElement {
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(t.sp(8.0))
        .child(
            div()
                .px(px(2.0))
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(t.sp(8.0))
                .child(inspector_section_label(t, title))
                .when_some(hint, |row, text| {
                    row.child(
                        div()
                            .text_size(t.fs(12.0))
                            .text_color(rgb(t.text_muted))
                            .child(text),
                    )
                }),
        )
        .child(content)
}

pub(super) const DEFAULT_FILENAME_PRESET: &str = "%Y-%m-%d-%H%M%S-%L_shot";

pub(super) fn normalize_filename_preset(template: &str) -> &str {
    match template.trim() {
        "" | "%Y-%m-%d-%H%M%S-%L_shot" => DEFAULT_FILENAME_PRESET,
        other => other,
    }
}

pub(super) fn normalize_default_tool(value: &str) -> &'static str {
    let v = value.trim();
    if slate_ui::annotations::ToolKind::from_config_value(v).is_none() {
        "None"
    } else if v.eq_ignore_ascii_case("Rectangle")
        || v.eq_ignore_ascii_case("Ellipse")
        || v.eq_ignore_ascii_case("Spotlight")
    {
        "Rectangle"
    } else if v.eq_ignore_ascii_case("Arrow") || v.eq_ignore_ascii_case("StraightLine") {
        "Arrow"
    } else if v.eq_ignore_ascii_case("Pencil") {
        "Pencil"
    } else if v.eq_ignore_ascii_case("Mosaic") {
        "Mosaic"
    } else {
        "None"
    }
}

pub(super) fn compact_home_path(path: &Path) -> String {
    if let Some(home_path) = dirs::home_dir()
        && let Ok(rel) = path.strip_prefix(&home_path)
    {
        return format!("~/{}", rel.display());
    }
    path.display().to_string()
}

pub(super) fn stable_path_hash(path: &Path) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    path.hash(&mut hasher);
    hasher.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_normalizers_map_unknown_values_to_canonical_keys() {
        assert_eq!(normalize_filename_preset(""), DEFAULT_FILENAME_PRESET);
        assert_eq!(
            normalize_filename_preset("%Y-%m-%d-%H%M%S-%L_shot"),
            DEFAULT_FILENAME_PRESET
        );
        assert_eq!(normalize_filename_preset("custom_name"), "custom_name");

        assert_eq!(normalize_default_tool("Ellipse"), "Rectangle");
        assert_eq!(normalize_default_tool("StraightLine"), "Arrow");
        assert_eq!(normalize_default_tool("Mosaic"), "Mosaic");
        assert_eq!(normalize_default_tool("invalid"), "None");

        assert_eq!(normalize_record_after_save_key("OPEN"), "open");
        assert_eq!(normalize_record_after_save_key("copy"), "copy");
        assert_eq!(normalize_record_after_save_key("edit"), "save");

        assert_eq!(normalize_longshot_after_save_key("EDIT"), "edit");
        assert_eq!(normalize_longshot_after_save_key("unknown"), "save");
    }

    #[test]
    fn self_timer_cycles_and_note_format_labels_stay_canonical() {
        assert_eq!(next_self_timer_secs(0), 3);
        assert_eq!(next_self_timer_secs(3), 5);
        assert_eq!(next_self_timer_secs(5), 10);
        assert_eq!(next_self_timer_secs(10), 0);
        assert_eq!(next_self_timer_secs(99), 0);
        assert_eq!(self_timer_label(0), "即刻");
        assert_eq!(self_timer_label(3), "3s");
        assert_eq!(self_timer_label(5), "5s");
        assert_eq!(self_timer_label(10), "10s");

        assert_eq!(note_format_label("表"), "表格");
        assert_eq!(note_format_label("键"), "键值");
        assert_eq!(note_format_label("清"), "清单");
        assert_eq!(note_format_label("码"), "代码");
        assert_eq!(note_format_label("文"), "文本");
        assert_eq!(
            sanitize_preview_tabs("2560x1600\t1.25x\t2048x1280"),
            "2560x1600  1.25x  2048x1280"
        );
    }
}
