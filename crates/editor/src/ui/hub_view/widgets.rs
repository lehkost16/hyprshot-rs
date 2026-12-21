use super::*;

// =============================================================================
// Shared UI Primitives Aligned to System Theme Tokens
// =============================================================================

pub(super) fn hex_rgb_to_array(hex: u32) -> [u8; 3] {
    [
        ((hex >> 16) & 0xFF) as u8,
        ((hex >> 8) & 0xFF) as u8,
        (hex & 0xFF) as u8,
    ]
}

pub(super) fn hex_rgb_to_rgba_u8(hex: u32) -> [u8; 4] {
    [
        ((hex >> 16) & 0xFF) as u8,
        ((hex >> 8) & 0xFF) as u8,
        (hex & 0xFF) as u8,
        255,
    ]
}

pub(super) fn thumb_cache_path(
    path: &Path,
    modified_secs: u64,
    size_bytes: u64,
) -> Option<PathBuf> {
    use std::hash::{Hash, Hasher};
    let cache_root = dirs::cache_dir()?.join("hyshot").join("thumbs");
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
    if let Some(poster) = crate::video_poster_path(path)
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

pub(super) fn surface_card_box(t: &StudioTheme) -> gpui::Div {
    div()
        .p(px(20.0))
        .rounded(px(14.0))
        .bg(rgb(t.bg_surface))
        .border_1()
        .border_color(t.hairline())
        .shadow(t.card_shadows())
        .flex()
        .flex_col()
        .gap(px(12.0))
}

pub(super) fn surface_card(t: &StudioTheme) -> gpui::Div {
    surface_card_box(t).w_full()
}

pub(super) fn divider(t: &StudioTheme) -> impl IntoElement {
    hairline_divider(t)
}

pub(super) fn section_label(t: &StudioTheme, label: &'static str) -> impl IntoElement {
    div()
        .text_size(t.fs(14.0))
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(rgb(t.text_primary))
        .child(label)
}

pub(super) fn overview_card_icon_btn(
    id: impl Into<ElementId>,
    t: &StudioTheme,
    icon: &'static str,
    handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let hover_bg = t.ctl_hover();
    let active_bg = t.ctl_active();
    div()
        .id(id)
        .size(t.sp(26.0))
        .rounded(px(6.0))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg))
        .active(move |s| s.bg(active_bg))
        .on_click(handler)
        .child(
            svg()
                .path(icon)
                .size(t.sp(14.0))
                .text_color(rgb(t.text_secondary)),
        )
}

pub(super) fn quick_utility_chip(
    id: &'static str,
    t: &StudioTheme,
    label: &'static str,
    icon: &'static str,
    shortcut: &'static str,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let hover_bg = t.ctl_hover();
    let press_bg = t.ctl_active();
    div()
        .id(id)
        .h(t.sp(28.0))
        .px(t.sp(9.0))
        .rounded(px(7.0))
        .bg(t.ctl_fill())
        .border_1()
        .border_color(t.hairline())
        .flex()
        .items_center()
        .gap(px(6.0))
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg))
        .active(move |s| s.bg(press_bg))
        .on_click(on_click)
        .child(
            svg()
                .path(icon)
                .size(t.sp(13.5))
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
        .child(
            div()
                .text_size(t.fs(10.5))
                .text_color(rgb(t.text_muted))
                .child(shortcut),
        )
}

pub(super) fn direct_action_tile(
    id: impl Into<ElementId>,
    t: &StudioTheme,
    label: &'static str,
    icon: &'static str,
    hotkey: &'static str,
    active_tone: Option<PillTone>,
    handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    if let Some(tone) = active_tone {
        return studio_pill_button(id, t, label, Some(icon), tone, handler)
            .flex_1()
            .h(t.sp(40.0))
            .px(t.sp(12.0))
            .into_any_element();
    }
    let hover_bg = t.ctl_hover();
    let active_bg = t.ctl_active();
    let hover_b = t.hairline_strong();
    div()
        .id(id)
        .flex_1()
        .min_w_0()
        .h(t.sp(40.0))
        .px(t.sp(12.0))
        .rounded(px(8.0))
        .bg(rgb(t.bg_surface))
        .border_1()
        .border_color(t.hairline())
        .shadow(t.card_shadows())
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg).border_color(hover_b))
        .active(move |s| s.bg(active_bg))
        .on_click(handler)
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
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
                ),
        )
        .child(keycap(t, hotkey))
        .into_any_element()
}

pub(super) fn sidebar_nav_item(
    t: &StudioTheme,
    label: &'static str,
    icon: &'static str,
    active: bool,
    badge: Option<String>,
    dot_hex: Option<u32>,
    handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let hover_bg = if active { t.ctl_fill() } else { t.ctl_hover() };
    let active_bg = t.ctl_active();
    div()
        .id(SharedString::from(format!("nav-{label}")))
        .w_full()
        .h(t.sp(34.0))
        .px(t.sp(8.0))
        .rounded(px(9.0))
        .bg(if active {
            t.ctl_fill()
        } else {
            rgba(0x00000000).into()
        })
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg))
        .active(move |s| s.bg(active_bg))
        .on_click(handler)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(svg().path(icon).size(t.sp(16.0)).text_color(rgb(if active {
                    t.text_primary
                } else {
                    t.text_secondary
                })))
                .child(
                    div()
                        .whitespace_nowrap()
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
        .when_some(badge, |d, b| {
            d.child(
                div()
                    .text_size(t.fs(12.0))
                    .text_color(rgb(t.text_muted))
                    .child(b),
            )
        })
        .when_some(dot_hex, |d, hex| {
            d.child(
                div()
                    .size(t.sp(8.0))
                    .rounded_full()
                    .bg(rgb(hex))
                    .border_1()
                    .border_color(t.hairline_strong()),
            )
        })
}

pub(super) fn titlebar_icon_btn(
    t: &StudioTheme,
    icon: &'static str,
    color_hex: u32,
    handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let hover_bg = t.ctl_hover();
    let active_bg = t.ctl_active();
    div()
        .id(SharedString::from(format!("titlebar-{icon}")))
        .size(t.sp(28.0))
        .rounded(px(8.0))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg))
        .active(move |s| s.bg(active_bg))
        .on_click(handler)
        .child(svg().path(icon).size(t.sp(16.0)).text_color(rgb(color_hex)))
}

pub(super) fn tool_hero_trigger(
    t: &StudioTheme,
    title: &'static str,
    desc: &'static str,
    icon: &'static str,
    primary: bool,
    handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let hover_bg = if primary {
        t.primary_pill_hover_bg()
    } else {
        t.ctl_hover().into()
    };
    let active_bg = if primary {
        rgb(theme::mix_rgb(t.accent, 0x000000, 0.18)).into()
    } else {
        t.ctl_active()
    };
    let hover_b = if primary {
        rgb(t.accent).into()
    } else {
        t.hairline_strong()
    };
    let title_fg = if primary { t.accent_fg } else { t.text_primary };
    let sub_fg = if primary {
        theme::with_alpha(t.accent_fg, 0.80)
    } else {
        rgb(t.text_muted).into()
    };

    div()
        .id(SharedString::from(format!("tool-trigger-{title}")))
        .flex_1()
        .min_w_0()
        .px(t.sp(16.0))
        .py(t.sp(12.0))
        .rounded(px(12.0))
        .bg(if primary {
            t.primary_pill_bg()
        } else {
            rgb(t.bg_surface).into()
        })
        .border_1()
        .border_color(if primary {
            rgb(t.accent).into()
        } else {
            t.hairline()
        })
        .shadow(t.card_shadows())
        .flex()
        .items_center()
        .gap(px(12.0))
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg).border_color(hover_b))
        .active(move |s| s.bg(active_bg))
        .on_click(handler)
        .child(svg().path(icon).size(t.sp(18.0)).text_color(rgb(title_fg)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(
                    div()
                        .text_size(t.fs(13.0))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(rgb(title_fg))
                        .child(title),
                )
                .child(div().text_size(t.fs(12.0)).text_color(sub_fg).child(desc)),
        )
}

pub(super) fn color_picker_hero_card(
    t: &StudioTheme,
    handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let hover_bg = t.primary_pill_hover_bg();
    let active_bg = rgb(theme::mix_rgb(t.accent, 0x000000, 0.18));
    div()
        .id("tool-color-pick")
        .w(t.sp(168.0))
        .flex_shrink_0()
        .p(px(20.0))
        .rounded(px(12.0))
        .bg(t.primary_pill_bg())
        .shadow(t.accent_cta_shadows())
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(8.0))
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg))
        .active(move |s| s.bg(active_bg))
        .on_click(handler)
        .child(
            svg()
                .path("color-picker.svg")
                .size(t.sp(20.0))
                .text_color(rgb(t.accent_fg)),
        )
        .child(
            div()
                .whitespace_nowrap()
                .text_size(t.fs(14.0))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(rgb(t.accent_fg))
                .child("屏幕取色"),
        )
        .child(
            div()
                .whitespace_nowrap()
                .text_size(t.fs(12.0))
                .text_color(theme::with_alpha(t.accent_fg, 0.80))
                .child("自动记入色板"),
        )
}

pub(super) fn color_value_row(
    t: &StudioTheme,
    label: &'static str,
    value: &str,
    handler: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let hover_bg = t.ctl_hover();
    div()
        .w_full()
        .min_w_0()
        .px(t.sp(11.0))
        .py(t.sp(6.5))
        .rounded(px(8.0))
        .bg(t.ctl_fill())
        .flex()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg))
        .on_mouse_down(MouseButton::Left, handler)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(10.0))
                .overflow_hidden()
                .child(
                    div()
                        .flex_shrink_0()
                        .w(t.sp(38.0))
                        .text_xs()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(rgb(t.text_muted))
                        .child(label),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .text_sm()
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(rgb(t.text_primary))
                        .child(value.to_string()),
                ),
        )
        .child(
            div()
                .flex_shrink_0()
                .whitespace_nowrap()
                .text_size(t.fs(12.5))
                .text_color(rgb(t.accent))
                .child("复制"),
        )
}

pub(super) fn gallery_quick_chip(
    id: impl Into<ElementId>,
    t: &StudioTheme,
    label: &'static str,
    icon: &'static str,
    handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let hover_bg = t.ctl_hover();
    let press_bg = t.ctl_active();
    div()
        .id(id)
        .flex_1()
        .min_w_0()
        .py(t.sp(7.0))
        .px(px(4.0))
        .rounded(px(8.5))
        .bg(t.ctl_fill())
        .border_1()
        .border_color(t.hairline())
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(4.0))
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg))
        .active(move |s| s.bg(press_bg))
        .on_click(handler)
        .child(
            svg()
                .path(icon)
                .size(t.sp(15.0))
                .text_color(rgb(t.text_primary)),
        )
        .child(
            div()
                .whitespace_nowrap()
                .text_size(t.fs(11.0))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(rgb(t.text_secondary))
                .child(label),
        )
}

/// Wayland file drag requires active pointer-press serial (`on_mouse_down`).
pub(super) fn gallery_drag_chip(
    t: &StudioTheme,
    label: &'static str,
    icon: &'static str,
    handler: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let hover_bg = t.ctl_hover();
    div()
        .flex_1()
        .min_w_0()
        .py(t.sp(7.0))
        .px(px(4.0))
        .rounded(px(8.5))
        .bg(t.ctl_fill())
        .border_1()
        .border_color(t.hairline())
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(4.0))
        .cursor_grab()
        .hover(move |s| s.bg(hover_bg))
        .on_mouse_down(MouseButton::Left, handler)
        .child(
            svg()
                .path(icon)
                .size(t.sp(15.0))
                .text_color(rgb(t.text_primary)),
        )
        .child(
            div()
                .whitespace_nowrap()
                .text_size(t.fs(11.0))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(rgb(t.text_secondary))
                .child(label),
        )
}

pub(super) fn filter_pill(
    id: impl Into<ElementId>,
    t: &StudioTheme,
    label: String,
    active: bool,
    handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    segmented_pill(id, t, label, active, handler)
}

pub(super) fn small_pill_btn(
    t: &StudioTheme,
    label: &'static str,
    primary: bool,
    handler: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> gpui::Div {
    let base = div()
        .h(t.sp(30.0))
        .px(t.sp(12.0))
        .rounded(px(8.0))
        .flex()
        .items_center()
        .justify_center()
        .whitespace_nowrap()
        .text_size(t.fs(12.5))
        .font_weight(gpui::FontWeight::MEDIUM)
        .cursor_pointer();
    let styled = if primary {
        let hover_bg = t.primary_pill_hover_bg();
        base.bg(t.primary_pill_bg())
            .shadow(t.accent_cta_shadows())
            .text_color(rgb(t.accent_fg))
            .hover(move |s| s.bg(hover_bg))
    } else {
        let hover_bg = t.ctl_hover();
        base.bg(t.ctl_fill())
            .border_1()
            .border_color(t.hairline())
            .text_color(rgb(t.text_primary))
            .hover(move |s| s.bg(hover_bg))
    };
    styled
        .on_mouse_down(MouseButton::Left, handler)
        .child(label)
}

pub(super) fn icon_square_btn(
    t: &StudioTheme,
    icon: &'static str,
    fg_hex: u32,
    handler: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> gpui::Div {
    let hover_bg = t.ctl_hover();
    div()
        .size(t.sp(32.0))
        .rounded(px(8.0))
        .bg(t.ctl_fill())
        .border_1()
        .border_color(t.hairline())
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg))
        .on_mouse_down(MouseButton::Left, handler)
        .child(svg().path(icon).size(t.sp(16.0)).text_color(rgb(fg_hex)))
}

pub(super) fn reorder_btn(
    t: &StudioTheme,
    label: &'static str,
    enabled: bool,
    handler: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let hover_bg = t.ctl_hover();
    div()
        .size(t.sp(28.0))
        .rounded(px(7.0))
        .bg(t.ctl_fill())
        .border_1()
        .border_color(t.hairline())
        .flex()
        .items_center()
        .justify_center()
        .text_sm()
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(rgb(if enabled {
            t.text_primary
        } else {
            t.text_muted
        }))
        .when(enabled, |d| {
            d.cursor_pointer()
                .hover(move |s| s.bg(hover_bg))
                .on_mouse_down(MouseButton::Left, handler)
        })
        .child(label)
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
        .px(px(pad_x))
        .py(px(pad_y))
        .rounded(px(8.0))
        .bg(t.ctl_fill())
        .border_1()
        .border_color(if focused {
            rgb(t.accent).into()
        } else {
            t.hairline()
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
                    .top(px(pad_y))
                    .left(px(pad_x))
                    .right(px(pad_x))
                    .text_sm()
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
        (11.0, 7.0, 36.0),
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
) -> impl IntoElement {
    input_frame_box(
        t,
        editor.clone(),
        placeholder,
        (12.0, 10.0, 156.0),
        window,
        cx,
    )
    .id(scroll_id)
    .w_full()
    .max_h(t.sp(280.0))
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
        .gap(px(9.0))
        .child(
            svg()
                .path(icon)
                .size(t.sp(18.5))
                .text_color(rgb(t.text_secondary)),
        )
        .child(
            div()
                .whitespace_nowrap()
                .text_sm()
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(rgb(t.text_primary))
                .child(label),
        )
}

pub(super) fn path_row(
    t: &StudioTheme,
    icon: &'static str,
    label: &'static str,
    path_val: &str,
    action_label: &'static str,
    on_action: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .child(row_icon_label(t, icon, label))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(
                    div()
                        .text_size(t.fs(12.5))
                        .text_color(rgb(t.text_muted))
                        .child(truncate_str(path_val, 34)),
                )
                .child(small_pill_btn(t, action_label, false, on_action)),
        )
}

pub(super) fn switch_control(
    id: impl Into<ElementId>,
    t: &StudioTheme,
    checked: bool,
    handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    studio_toggle(id, t, checked, handler)
}

pub(super) fn compact_toggle_row(
    t: &StudioTheme,
    icon: &'static str,
    title: &'static str,
    checked: bool,
    handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .child(row_icon_label(t, icon, title))
        .child(switch_control(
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
        segmented_pill(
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
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(8.0))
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
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(8.0))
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
                    div()
                        .id(seg_id)
                        .h(t.sp(28.0))
                        .px(if text.is_some() { t.sp(9.0) } else { t.sp(8.0) })
                        .rounded(px(6.0))
                        .bg(pill_bg)
                        .when(active, |d| {
                            d.border_1()
                                .border_color(t.hairline())
                                .shadow(t.raised_pill_shadows())
                        })
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap(px(5.0))
                        .cursor_pointer()
                        .hover(move |s| s.text_color(rgb(hover_fg)))
                        .active(move |s| s.bg(press_bg))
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
        .gap(px(8.0))
        .child(
            div()
                .px(px(2.0))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(inspector_section_label(t, title))
                .when_some(hint, |row, text| {
                    row.child(div().text_xs().text_color(rgb(t.text_muted)).child(text))
                }),
        )
        .child(content)
}

pub(super) const DEFAULT_FILENAME_PRESET: &str = "%Y-%m-%d-%H%M%S-%L_shot";

pub(super) fn normalize_filename_preset(template: &str) -> &str {
    match template.trim() {
        "" | "%Y-%m-%d-%H%M%S-%L_shot" | "%Y-%m-%d-%H%M%S-%L_hyshot" => DEFAULT_FILENAME_PRESET,
        other => other,
    }
}

pub(super) fn normalize_default_tool(value: &str) -> &'static str {
    let v = value.trim();
    if crate::annotations::ToolKind::from_config_value(v).is_none() {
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
    } else if v.eq_ignore_ascii_case("Mosaic")
        || v.eq_ignore_ascii_case("SecureBlur")
        || v.eq_ignore_ascii_case("Blur")
        || v.eq_ignore_ascii_case("BlackOut")
    {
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

pub(super) fn truncate_str(s: &str, max_chars: usize) -> String {
    let mut chars = s.chars();
    let collected: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{collected}…")
    } else {
        collected
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_normalizers_map_legacy_and_unknown_values_to_canonical_keys() {
        assert_eq!(normalize_filename_preset(""), DEFAULT_FILENAME_PRESET);
        assert_eq!(
            normalize_filename_preset("%Y-%m-%d-%H%M%S-%L_hyshot"),
            DEFAULT_FILENAME_PRESET
        );
        assert_eq!(normalize_filename_preset("custom_name"), "custom_name");

        assert_eq!(normalize_default_tool("Ellipse"), "Rectangle");
        assert_eq!(normalize_default_tool("StraightLine"), "Arrow");
        assert_eq!(normalize_default_tool("Blur"), "Mosaic");
        assert_eq!(normalize_default_tool("invalid"), "None");

        assert_eq!(normalize_record_after_save_key("OPEN"), "open");
        assert_eq!(normalize_record_after_save_key("copy"), "copy");
        assert_eq!(normalize_record_after_save_key("edit"), "save");

        assert_eq!(normalize_longshot_after_save_key("EDIT"), "edit");
        assert_eq!(normalize_longshot_after_save_key("unknown"), "save");
    }
}
