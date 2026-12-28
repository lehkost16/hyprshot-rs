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
            let hover_bg = if t.is_dark {
                theme::with_alpha(t.accent, 0.12)
            } else {
                theme::with_alpha(t.accent, 0.06)
            };
            let row_divider = t.hairline();
            let row_count = matches.len();

            return div()
                .id("sticky-search-lines")
                .flex_1()
                .min_h_0()
                .w_full()
                .rounded_b(t.sp(11.0))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .children(
                    matches
                        .into_iter()
                        .enumerate()
                        .map(|(pos, (line_idx, line_text))| {
                            let is_flashed = flash == Some(CopiedFlash::Line(line_idx))
                                || flash == Some(CopiedFlash::All);
                            let copy_val = clean_line_for_copy(&line_text).to_string();
                            let line_no = line_idx + 1;
                            let preview = truncate_inline(&copy_val, 22);
                            let is_checked = is_line_checked(&line_text);

                            let mut text_div = div()
                                .flex_1()
                                .min_w_0()
                                .text_size(px(eff_fs))
                                .line_height(px((eff_fs * 1.5).round()))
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
                                .child(line_text);
                            if monospace {
                                text_div = text_div.font_family("monospace");
                            }

                            div()
                                .flex_shrink_0()
                                .id(("sticky-match-row", line_idx))
                                .w_full()
                                .px(t.sp(18.0))
                                .py(t.sp(10.0))
                                .bg(if is_flashed {
                                    rgb(t.success_bg).into()
                                } else {
                                    super::theme::transparent()
                                })
                                .when(pos + 1 < row_count, |d| {
                                    d.border_b_1().border_color(row_divider)
                                })
                                .flex()
                                .items_start()
                                .gap(t.sp(12.0))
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
                                        .min_w(t.sp(26.0))
                                        .text_right()
                                        .text_size(t.fs(12.0))
                                        .font_family("monospace")
                                        .line_height(px((eff_fs * 1.5).round()))
                                        .text_color(ink_alpha(t.text_muted, opacity))
                                        .child(format!("{line_no}")),
                                )
                                .child(text_div)
                        }),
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
        let pad_y = if self.compact_layout {
            t.sp(10.0)
        } else {
            t.sp(16.0)
        };

        div()
            .id("sticky-edit-scroll")
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .rounded_b(t.sp(11.0))
            .overflow_y_scroll()
            .px(pad_x)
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
                                .top(px((hl.rel_top_y - 2.0).max(0.0)))
                                .right(px(0.0))
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .p(px(3.0))
                                .rounded(px(8.0))
                                .bg(surface_alpha(pal.header_bg, 0.96))
                                .border_1()
                                .border_color(t.hairline_strong())
                                .shadow(t.raised_pill_shadows())
                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                    cx.stop_propagation();
                                })
                                .child(
                                    div()
                                        .id("hover-line-done")
                                        .size(t.sp(24.0))
                                        .rounded(px(6.0))
                                        .when(checked, |d| d.bg(rgb(t.success_bg)))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .hover(move |s| s.bg(pill_hover))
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
                                                .size(t.sp(13.0))
                                                .text_color(rgb(if checked {
                                                    t.success
                                                } else {
                                                    t.text_muted
                                                })),
                                        ),
                                )
                                .child(
                                    div()
                                        .id("hover-line-copy")
                                        .size(t.sp(24.0))
                                        .rounded(px(6.0))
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
                                                .size(t.sp(13.0))
                                                .text_color(rgb(t.text_secondary)),
                                        ),
                                ),
                        )
                    }),
            )
            .when(is_empty, |canvas| {
                let primary_hover = t.primary_pill_hover_bg();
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
                                .text_size(t.fs(14.5))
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
                                .mt(t.sp(6.0))
                                .h(t.sp(34.0))
                                .px(t.sp(14.0))
                                .rounded(px(8.0))
                                .bg(t.primary_pill_bg())
                                .shadow(t.accent_cta_shadows())
                                .flex()
                                .items_center()
                                .gap(t.sp(6.0))
                                .text_size(t.fs(13.0))
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(rgb(t.accent_fg))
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
                                        .size(t.sp(14.0))
                                        .text_color(rgb(t.accent_fg)),
                                )
                                .child("粘贴剪贴板"),
                        ),
                )
            })
            .into_any_element()
    }
}
