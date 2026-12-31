//! Unified edge-to-edge editable text note view with floating line-hover
//! `[✓] [复制]` micro-pill and `Ctrl+F` filtered copy rows.

use super::theme::{TintPalette, ink_alpha, surface_alpha};
use super::{CopiedFlash, StickyNoteView, truncate_inline};
use gpui::{Context, IntoElement, MouseButton, MouseMoveEvent, div, prelude::*, px, rgb, svg};
use slate_core::note_store::{clean_line_for_copy, is_line_checked, toggle_line_done};
use slate_ui::ui::theme;

impl StickyNoteView {
    pub(crate) fn render_text_body(
        &self,
        pal: TintPalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = &self.theme;
        let opacity = self.pin_opacity;
        let eff_fs = self.effective_font_px();
        let query = if self.search_open {
            self.search_input.read(cx).content.trim().to_string()
        } else {
            String::new()
        };

        // When filtering via Ctrl+F, display matching lines as crisp full-bleed copy rows.
        if !query.is_empty() {
            let q_lower = query.to_lowercase();
            let content = self.source_editor.read(cx).content.clone();
            let matches: Vec<(usize, String)> = content
                .lines()
                .enumerate()
                .filter(|(_, line)| {
                    !line.trim().is_empty() && line.to_lowercase().contains(&q_lower)
                })
                .map(|(idx, line)| (idx, line.to_string()))
                .collect();

            if matches.is_empty() {
                return div()
                    .flex_1()
                    .bg(surface_alpha(pal.card_bg, opacity))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(t.fs(14.0))
                    .text_color(ink_alpha(t.text_muted, opacity))
                    .child("没有匹配的文本行")
                    .into_any_element();
            }

            let flash = self.copied_flash.clone();
            let monospace = self.monospace;
            let s = t.ui_scale();
            let hover_bg = if t.is_dark {
                theme::with_alpha(t.accent, 0.12)
            } else {
                theme::with_alpha(t.accent, 0.06)
            };
            let checked_row_bg = theme::with_alpha(t.success, if t.is_dark { 0.13 } else { 0.08 });
            let checked_chk_bg = theme::with_alpha(t.success, if t.is_dark { 0.18 } else { 0.11 });
            let row_divider = t.hairline();
            let col_divider = pal.soft_col_divider;
            let success_fg = rgb(t.success);
            let check_icon_fg = rgb(theme::contrast_fg(t.success));
            let chk_unchecked_border = theme::with_alpha(t.text_muted, 0.68);
            let max_line_no = matches.iter().map(|(i, _)| i + 1).max().unwrap_or(1);
            let num_w = super::gutter_col_width(max_line_no, s);
            let row_py = t.sp(12.0);
            let match_lh = px((eff_fs * 1.56).round());
            let row_count = matches.len();
            let inner_r = t.sp(11.0);
            let chk_col_w = t.sp(44.0);

            let scroll_list =
                div()
                    .id("sticky-search-lines")
                    .size_full()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .children(matches.into_iter().enumerate().map(
                        |(pos, (line_idx, line_text))| {
                            let is_flashed = flash == Some(CopiedFlash::Line(line_idx))
                                || flash == Some(CopiedFlash::All);
                            let copy_val = clean_line_for_copy(&line_text).to_string();
                            let display_text = if is_line_checked(&line_text)
                                || copy_val.len() != line_text.trim_start().len()
                            {
                                copy_val.clone()
                            } else {
                                line_text.clone()
                            };
                            let line_no = line_idx + 1;
                            let preview = truncate_inline(&copy_val, 22);
                            let is_checked = is_line_checked(&line_text);
                            let is_last_row = pos + 1 == row_count;

                            let mut text_div = div()
                                .flex_1()
                                .min_w_0()
                                .text_size(px(eff_fs))
                                .line_height(match_lh)
                                .text_color(ink_alpha(
                                    if is_flashed {
                                        t.success
                                    } else if is_checked {
                                        t.text_muted
                                    } else {
                                        t.text_primary
                                    },
                                    opacity,
                                ))
                                .when(is_checked, |d| d.line_through())
                                .child(display_text);
                            if monospace {
                                text_div = text_div.font_family(t.mono_font());
                            }

                            let row_bg = if is_flashed {
                                rgb(t.success_bg).into()
                            } else if is_checked {
                                checked_row_bg
                            } else if pos % 2 == 1 {
                                surface_alpha(pal.stripe_bg, opacity)
                            } else {
                                super::theme::transparent()
                            };

                            let mut row_el = div()
                                .flex_shrink_0()
                                .relative()
                                .id(("sticky-match-row", line_idx))
                                .w_full()
                                .bg(row_bg)
                                .when(!is_last_row, |d| d.border_b_1().border_color(row_divider))
                                .flex()
                                .flex_row()
                                .cursor_pointer()
                                .hover(move |s| s.bg(hover_bg))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.copy_with_feedback(
                                        &copy_val,
                                        format!("已复制第 {line_no} 行「{preview}」"),
                                        Some(CopiedFlash::Line(line_idx)),
                                        cx,
                                    );
                                }))
                                .child(
                                    div()
                                        .w(px(num_w))
                                        .flex_shrink_0()
                                        .px(t.sp(10.0))
                                        .py(row_py)
                                        .bg(if is_checked {
                                            checked_chk_bg
                                        } else {
                                            surface_alpha(pal.gutter_bg, opacity)
                                        })
                                        .border_r_1()
                                        .border_color(col_divider)
                                        .text_right()
                                        .text_size(t.fs(12.0))
                                        .font_family(t.mono_font())
                                        .line_height(match_lh)
                                        .text_color(ink_alpha(t.text_muted, opacity))
                                        .child(format!("{line_no}")),
                                )
                                .child(
                                    div()
                                        .w(chk_col_w)
                                        .flex_shrink_0()
                                        .py(row_py)
                                        .bg(if is_checked {
                                            checked_chk_bg
                                        } else {
                                            super::theme::transparent()
                                        })
                                        .border_r_1()
                                        .border_color(col_divider)
                                        .flex()
                                        .items_start()
                                        .justify_center()
                                        .child(
                                            div()
                                                .mt(px(2.0))
                                                .size(t.sp(16.0))
                                                .rounded(px(theme::R_BADGE))
                                                .bg(if is_checked {
                                                    success_fg.into()
                                                } else {
                                                    surface_alpha(pal.card_bg, opacity)
                                                })
                                                .border_1()
                                                .border_color(if is_checked {
                                                    success_fg.into()
                                                } else {
                                                    chk_unchecked_border
                                                })
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .when(is_checked, |b| {
                                                    b.child(
                                                        svg()
                                                            .path("dialog-ok.svg")
                                                            .size(t.sp(12.0))
                                                            .text_color(check_icon_fg),
                                                    )
                                                }),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .px(t.sp(16.0))
                                        .py(row_py)
                                        .child(text_div),
                                )
                                .when(is_checked, |d| {
                                    d.child(
                                        div()
                                            .absolute()
                                            .top(px(0.0))
                                            .bottom(px(0.0))
                                            .left(px(0.0))
                                            .w(px(3.0))
                                            .bg(success_fg),
                                    )
                                });
                            row_el.style().align_items = Some(gpui::AlignItems::Stretch);
                            row_el
                        },
                    ));

            return div()
                .flex_1()
                .min_h_0()
                .w_full()
                .rounded_b(inner_r)
                .flex()
                .flex_col()
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .overflow_hidden()
                        .child(
                            div()
                                .absolute()
                                .top(px(0.0))
                                .bottom(px(0.0))
                                .left(px(0.0))
                                .w(px(num_w))
                                .bg(surface_alpha(pal.gutter_bg, opacity))
                                .border_r_1()
                                .border_color(col_divider),
                        )
                        .child(
                            div()
                                .absolute()
                                .top(px(0.0))
                                .bottom(px(0.0))
                                .left(px(num_w))
                                .w(chk_col_w)
                                .border_r_1()
                                .border_color(col_divider),
                        )
                        .child(scroll_list),
                )
                // Keep scrolled filtered rows strictly above the concentric bottom corner arc.
                .child(
                    div()
                        .flex_shrink_0()
                        .h(inner_r)
                        .w_full()
                        .rounded_b(inner_r)
                        .flex()
                        .flex_row()
                        .child(
                            div()
                                .w(px(num_w))
                                .h_full()
                                .flex_shrink_0()
                                .rounded_bl(inner_r)
                                .bg(surface_alpha(pal.gutter_bg, opacity))
                                .border_r_1()
                                .border_color(col_divider),
                        )
                        .child(
                            div()
                                .w(chk_col_w)
                                .h_full()
                                .flex_shrink_0()
                                .bg(surface_alpha(pal.card_bg, opacity))
                                .border_r_1()
                                .border_color(col_divider),
                        )
                        .child(
                            div()
                                .flex_1()
                                .h_full()
                                .rounded_br(inner_r)
                                .bg(surface_alpha(pal.card_bg, opacity)),
                        ),
                )
                .into_any_element();
        }

        let ed = self.source_editor.clone();
        let ed_focus = self.source_editor.clone();
        let is_empty = self.cached_content_empty;
        let hovered = self.hovered_line.clone().filter(|_| !is_empty);
        let pad_x = if self.compact_layout {
            t.sp(14.0)
        } else {
            t.sp(20.0)
        };
        let pad_l = if is_empty { pad_x } else { px(0.0) };
        let pad_r = if is_empty { pad_x } else { px(0.0) };
        let ed_vpad_px = self.source_editor.read(cx).vertical_padding;
        let pad_y = if is_empty {
            if self.compact_layout {
                t.sp(10.0)
            } else {
                t.sp(16.0)
            }
        } else {
            px(0.0)
        };
        let pill_h = 30.0 * t.ui_scale();

        div()
            .id("sticky-edit-scroll")
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .rounded_b(t.sp(11.0))
            .overflow_y_scroll()
            .pl(pad_l)
            .pr(pad_r)
            .py(pad_y)
            .cursor_text()
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
                let next = this
                    .source_editor
                    .read(cx)
                    .hovered_logical_line(ev.position)
                    .filter(|hl| !hl.text.trim().is_empty());
                let changed = match (&this.hovered_line, &next) {
                    (Some(a), Some(b)) => {
                        a.line_idx != b.line_idx
                            || (a.rel_top_y - b.rel_top_y).abs() > 0.5
                            || a.text != b.text
                    }
                    (None, None) => false,
                    _ => true,
                };
                if changed {
                    this.hovered_line = next;
                    cx.notify();
                }
            }))
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                ed_focus.update(cx, |state, cx| {
                    state.focus_handle.focus(window);
                    cx.notify();
                });
                window.prevent_default();
                cx.stop_propagation();
            })
            .child(
                div()
                    .relative()
                    .w_full()
                    .child(ed)
                    .when_some(hovered, |wrap, hl| {
                        let checked = is_line_checked(&hl.text);
                        let line_idx = hl.line_idx;
                        let toggled = toggle_line_done(&hl.text);
                        let copy_text = clean_line_for_copy(&hl.text).to_string();
                        let line_no = line_idx + 1;
                        let pill_hover = t.ctl_hover();
                        let ed_for_toggle = self.source_editor.clone();

                        wrap.child(
                            div()
                                .absolute()
                                .top(px((hl.rel_top_y
                                    + ed_vpad_px
                                    + (hl.line_height - pill_h) * 0.5)
                                    .max(2.0)))
                                .right(pad_x)
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .p(px(2.0))
                                .rounded(px(theme::R_CONTROL))
                                .bg(surface_alpha(pal.header_bg, 0.96))
                                .border_1()
                                .border_color(t.border_strong())
                                .shadow(t.raised_pill_shadows())
                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                    cx.stop_propagation();
                                })
                                .child(
                                    div()
                                        .id("hover-line-done")
                                        .size(t.sp(24.0))
                                        .rounded(theme::inner_radius(theme::R_CONTROL, 2.0))
                                        .bg(if checked {
                                            rgb(t.success).into()
                                        } else {
                                            surface_alpha(pal.card_bg, opacity)
                                        })
                                        .border_1()
                                        .border_color(if checked {
                                            rgb(t.success).into()
                                        } else {
                                            theme::with_alpha(t.text_muted, 0.5)
                                        })
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .hover(move |s| s.opacity(0.88))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            cx.stop_propagation();
                                            let next = toggled.clone();
                                            ed_for_toggle.update(cx, |ed, cx| {
                                                ed.replace_line(line_idx, &next, window, cx);
                                            });
                                            this.hovered_line = None;
                                            cx.notify();
                                        }))
                                        .child(
                                            svg()
                                                .path("dialog-ok.svg")
                                                .size(t.sp(12.0))
                                                .text_color(rgb(if checked {
                                                    theme::contrast_fg(t.success)
                                                } else {
                                                    t.text_secondary
                                                })),
                                        ),
                                )
                                .child(div().w(px(1.0)).h(t.sp(16.0)).bg(t.border_subtle()))
                                .child(
                                    div()
                                        .id("hover-line-copy")
                                        .size(t.sp(24.0))
                                        .rounded(theme::inner_radius(theme::R_CONTROL, 2.0))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .hover(move |s| s.bg(pill_hover))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.copy_with_feedback(
                                                &copy_text,
                                                format!("已复制第 {line_no} 行"),
                                                Some(CopiedFlash::Line(line_idx)),
                                                cx,
                                            );
                                        }))
                                        .child(
                                            svg()
                                                .path("edit-copy.svg")
                                                .size(t.sp(12.0))
                                                .text_color(rgb(t.text_secondary)),
                                        ),
                                ),
                        )
                    }),
            )
            .when(is_empty, |canvas| {
                let primary_hover = t.primary_pill_hover_bg();
                let cta_fg = t.accent_fg_safe();
                canvas.child(
                    div()
                        .absolute()
                        .inset_0()
                        .px(t.sp(24.0))
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap(t.sp(8.0))
                        .child(
                            div()
                                .text_size(t.fs(14.0))
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(ink_alpha(t.text_primary, opacity))
                                .child("直接输入，或粘贴剪贴板内容"),
                        )
                        .child(
                            div()
                                .text_size(t.fs(13.0))
                                .text_color(ink_alpha(t.text_muted, opacity))
                                .child("自动识别表格、键值、清单与命令"),
                        )
                        .child(
                            div()
                                .id("sticky-empty-paste")
                                .mt(t.sp(8.0))
                                .h(t.sp(32.0))
                                .px(t.sp(12.0))
                                .rounded(px(theme::R_CONTROL))
                                .bg(t.primary_pill_bg())
                                .shadow(t.accent_cta_shadows())
                                .flex()
                                .items_center()
                                .gap(t.sp(8.0))
                                .text_size(t.fs(13.0))
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(rgb(cta_fg))
                                .cursor_pointer()
                                .hover(move |s| s.bg(primary_hover))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                    cx.stop_propagation();
                                })
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.paste_from_clipboard(window, cx);
                                }))
                                .child(
                                    svg()
                                        .path("paste.svg")
                                        .size(t.sp(16.0))
                                        .text_color(rgb(cta_fg)),
                                )
                                .child("粘贴剪贴板"),
                        )
                        .child(
                            div()
                                .mt(t.sp(8.0))
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .justify_center()
                                .gap(t.sp(12.0))
                                .text_size(t.fs(12.0))
                                .text_color(ink_alpha(t.text_muted, opacity))
                                .children(
                                    [("Ctrl+V", "粘贴"), ("Ctrl+F", "搜索"), ("Ctrl+T", "新建")]
                                        .into_iter()
                                        .map(|(key, desc)| {
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(t.sp(4.0))
                                                .child(
                                                    div()
                                                        .px(t.sp(4.0))
                                                        .py(px(2.0))
                                                        .rounded(px(theme::R_BADGE))
                                                        .bg(t.ctl_fill())
                                                        .border_1()
                                                        .border_color(t.border_subtle())
                                                        .font_family(t.mono_font())
                                                        .text_size(t.fs(12.0))
                                                        .text_color(ink_alpha(
                                                            t.text_secondary,
                                                            opacity,
                                                        ))
                                                        .child(key),
                                                )
                                                .child(desc)
                                        }),
                                ),
                        ),
                )
            })
            .into_any_element()
    }
}
