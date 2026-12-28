//! Full-bleed structured Sticky Note views (`KeyValue`, `Checklist`, and `Code`).
//!
//! Designed on a HiDPI-scaled 4px grid with zero nested card-in-card cages,
//! zero noisy footer clutter, 0ms click copy, clipboard-safe double-click/right-click
//! inline editing, and `Ctrl+F` live filtering.

use super::theme::{TintPalette, ink_alpha, surface_alpha};
use super::{CopiedFlash, InlineEditTarget, StickyNoteView, truncate_inline};
use gpui::{Context, IntoElement, MouseButton, MouseDownEvent, div, prelude::*, px, rgb, svg};
use slate_core::note_format::{
    ChecklistRow, KvEntry, ParsedCode, clean_code_line_for_copy, toggle_checklist_row_in_text,
};
use slate_ui::clipboard::{copy_text_to_clipboard, read_text_from_clipboard};
use slate_ui::ui::theme;
use std::time::{Duration, Instant};

impl StickyNoteView {
    pub(crate) fn render_kv_body(
        &self,
        entries: &[KvEntry],
        pal: TintPalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = &self.theme;
        let s = t.ui_scale();
        let opacity = self.pin_opacity;
        let eff_fs = self.effective_font_px();
        let compact = self.compact_layout;
        let cell_py = if compact { t.sp(6.0) } else { t.sp(11.0) };
        let cell_px = if compact { t.sp(12.0) } else { t.sp(16.0) };
        let line_h = px((eff_fs * if compact { 1.36 } else { 1.48 }).round());
        let query = if self.search_open {
            self.search_input.read(cx).content.trim().to_lowercase()
        } else {
            String::new()
        };

        let visible: Vec<(usize, KvEntry)> = entries
            .iter()
            .enumerate()
            .filter(|(_, e)| {
                query.is_empty()
                    || e.key.to_lowercase().contains(&query)
                    || e.copy_value.to_lowercase().contains(&query)
            })
            .map(|(i, e)| (i, e.clone()))
            .collect();

        if visible.is_empty() {
            return div()
                .flex_1()
                .bg(surface_alpha(pal.card_bg, opacity))
                .flex()
                .items_center()
                .justify_center()
                .text_size(t.fs(14.0))
                .text_color(ink_alpha(t.text_muted, opacity))
                .child("没有匹配的键值项")
                .into_any_element();
        }

        let max_key_units = visible
            .iter()
            .map(|(_, e)| slate_core::table::visual_width_units(&e.key))
            .fold(6.0f32, f32::max)
            .clamp(6.0, 22.0);
        let key_w = (max_key_units * (13.0 * s) * 0.60 + 32.0 * s)
            .clamp(96.0 * s, 232.0 * s)
            .round();

        let flash = self.copied_flash.clone();
        let editing_kv = match self.editing_item {
            Some(InlineEditTarget::Kv(i)) => Some(i),
            _ => None,
        };
        let cell_editor = self.cell_editor.clone();
        let hover_bg = if t.is_dark {
            theme::with_alpha(t.accent, 0.14)
        } else {
            theme::with_alpha(t.accent, 0.075)
        };
        let copied_bg = rgb(t.success_bg);
        let row_divider = t.hairline();
        let col_divider = pal.soft_col_divider;
        let row_count = visible.len();
        let inner_r = t.sp(11.0);

        let mut list = div()
            .id("sticky-kv-scroll")
            .flex_1()
            .min_h_0()
            .w_full()
            .rounded_b(inner_r)
            .overflow_y_scroll()
            .flex()
            .flex_col();

        for (pos, (idx, entry)) in visible.into_iter().enumerate() {
            let is_editing = editing_kv == Some(idx);
            let is_last_row = pos + 1 == row_count;
            let is_key_flashed =
                flash == Some(CopiedFlash::KvKey(idx)) || flash == Some(CopiedFlash::All);
            let is_val_flashed =
                flash == Some(CopiedFlash::KvVal(idx)) || flash == Some(CopiedFlash::All);
            let row_bg = if pos % 2 == 1 {
                surface_alpha(pal.stripe_bg, opacity)
            } else {
                super::theme::transparent()
            };

            let key_copy_pair = format!("{}{}{}", entry.key, entry.sep, entry.raw_value);
            let key_label = entry.key.clone();
            let val_copy = entry.copy_value.clone();
            let val_preview = truncate_inline(&val_copy, 22);
            let key_preview = truncate_inline(&key_label, 18);

            let key_cell = div()
                .id(("sticky-kv-key", idx))
                .w(px(key_w))
                .flex_shrink_0()
                .px(cell_px)
                .py(cell_py)
                .when(is_last_row, |d| d.rounded_bl(inner_r))
                .border_r_1()
                .border_color(col_divider)
                .bg(if is_key_flashed {
                    copied_bg.into()
                } else {
                    surface_alpha(pal.gutter_bg, opacity)
                })
                .flex()
                .items_center()
                .cursor_pointer()
                .hover(move |s| s.bg(hover_bg))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, _, cx| {
                    let payload = if ev.modifiers().shift {
                        key_label.as_str()
                    } else {
                        key_copy_pair.as_str()
                    };
                    this.copy_with_feedback(
                        payload,
                        format!("已复制「{key_preview}」"),
                        Some(CopiedFlash::KvKey(idx)),
                        cx,
                    );
                }))
                .child(
                    div()
                        .w_full()
                        .text_size(t.fs(13.0))
                        .font_family("monospace")
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(ink_alpha(
                            if is_key_flashed {
                                t.success
                            } else {
                                t.text_secondary
                            },
                            opacity,
                        ))
                        .child(entry.key),
                );

            let val_cell = if is_editing {
                div()
                    .id(("sticky-kv-val", idx))
                    .flex_1()
                    .min_w_0()
                    .px(t.sp(14.0))
                    .py(t.sp(8.0))
                    .bg(rgb(t.bg_surface))
                    .border_1()
                    .border_color(rgb(t.accent))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(cell_editor.clone())
                    .into_any_element()
            } else {
                let is_empty_val = val_copy.is_empty();
                div()
                    .id(("sticky-kv-val", idx))
                    .flex_1()
                    .min_w_0()
                    .px(cell_px)
                    .py(cell_py)
                    .when(is_val_flashed, |d| d.bg(copied_bg))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover_bg))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            if this.editing_item.is_some() {
                                this.commit_inline_edit(cx);
                            }
                            this.start_kv_edit(idx, cx);
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            if this.editing_item.is_some() {
                                this.commit_inline_edit(cx);
                            }
                            if ev.click_count >= 2 {
                                if let Some((target, ts, prev)) = this.pre_click_clipboard.take()
                                    && target == InlineEditTarget::Kv(idx)
                                    && ts.elapsed() <= Duration::from_millis(500)
                                {
                                    if let Some(prev_text) = prev {
                                        let _ = copy_text_to_clipboard(&prev_text);
                                    }
                                    this.copied_flash = None;
                                    this.toast = None;
                                }
                                this.start_kv_edit(idx, cx);
                                return;
                            }
                            let prev = read_text_from_clipboard();
                            this.pre_click_clipboard =
                                Some((InlineEditTarget::Kv(idx), Instant::now(), prev));
                            this.copy_with_feedback(
                                &val_copy,
                                if val_preview.is_empty() {
                                    "值为空".to_string()
                                } else {
                                    format!("已复制「{val_preview}」")
                                },
                                Some(CopiedFlash::KvVal(idx)),
                                cx,
                            );
                        }),
                    )
                    .child(
                        div()
                            .w_full()
                            .text_size(px(eff_fs))
                            .font_family("monospace")
                            .line_height(line_h)
                            .text_color(if is_val_flashed {
                                ink_alpha(t.success, opacity)
                            } else if is_empty_val {
                                theme::with_alpha(t.text_muted, 0.38)
                            } else {
                                ink_alpha(t.text_primary, opacity)
                            })
                            .child(if is_empty_val {
                                "—".to_string()
                            } else {
                                entry.copy_value
                            }),
                    )
                    .into_any_element()
            };

            let mut row_div = div()
                .flex_shrink_0()
                .w_full()
                .bg(row_bg)
                .when(is_last_row, |d| d.rounded_b(inner_r))
                .when(!is_last_row, |d| d.border_b_1().border_color(row_divider))
                .flex()
                .flex_row()
                .child(key_cell)
                .child(val_cell);
            row_div.style().align_items = Some(gpui::AlignItems::Stretch);
            list = list.child(row_div);
        }

        list.into_any_element()
    }

    pub(crate) fn render_checklist_body(
        &self,
        rows: &[ChecklistRow],
        pal: TintPalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = &self.theme;
        let opacity = self.pin_opacity;
        let eff_fs = self.effective_font_px();
        let compact = self.compact_layout;
        let row_py = if compact { t.sp(6.0) } else { t.sp(11.0) };
        let row_px = if compact { t.sp(14.0) } else { t.sp(18.0) };
        let line_h = px((eff_fs * if compact { 1.36 } else { 1.48 }).round());
        let query = if self.search_open {
            self.search_input.read(cx).content.trim().to_lowercase()
        } else {
            String::new()
        };

        let mut total_items = 0usize;
        let mut done_items = 0usize;
        for row in rows {
            if let ChecklistRow::Item { checked, .. } = row {
                total_items += 1;
                if *checked {
                    done_items += 1;
                }
            }
        }
        let progress_ratio = if total_items == 0 {
            0.0
        } else {
            done_items as f32 / total_items as f32
        };

        let visible: Vec<ChecklistRow> = rows
            .iter()
            .filter(|r| {
                if query.is_empty() {
                    return true;
                }
                match r {
                    ChecklistRow::Heading { text, .. } => text.to_lowercase().contains(&query),
                    ChecklistRow::Item { text, .. } => text.to_lowercase().contains(&query),
                }
            })
            .cloned()
            .collect();

        let flash = self.copied_flash.clone();
        let editing_line = match self.editing_item {
            Some(InlineEditTarget::Checklist(line_idx)) => Some(line_idx),
            _ => None,
        };
        let cell_editor = self.cell_editor.clone();
        let hover_bg = if t.is_dark {
            theme::with_alpha(t.accent, 0.12)
        } else {
            theme::with_alpha(t.accent, 0.06)
        };
        let copied_bg = rgb(t.success_bg);
        let ctl_hover = t.ctl_hover();
        let success_fg = rgb(t.success);
        let accent_bg = rgb(t.accent);
        let row_divider = t.hairline();
        let row_count = visible.len();
        let inner_r = t.sp(11.0);

        let mut list = div()
            .id("sticky-checklist-scroll")
            .flex_1()
            .min_h_0()
            .w_full()
            .rounded_b(inner_r)
            .overflow_y_scroll()
            .flex()
            .flex_col();

        if visible.is_empty() {
            list = list.child(
                div()
                    .w_full()
                    .py(t.sp(28.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(t.fs(14.0))
                    .text_color(ink_alpha(t.text_muted, opacity))
                    .child("没有匹配的清单项"),
            );
        } else {
            for (pos, row) in visible.into_iter().enumerate() {
                match row {
                    ChecklistRow::Heading { line_idx, text } => {
                        list = list.child(
                            div()
                                .id(("sticky-cl-head", line_idx))
                                .flex_shrink_0()
                                .w_full()
                                .px(t.sp(18.0))
                                .py(t.sp(9.0))
                                .bg(surface_alpha(pal.gutter_bg, opacity))
                                .border_b_1()
                                .border_color(row_divider)
                                .text_size(t.fs(13.0))
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(ink_alpha(t.text_secondary, opacity))
                                .child(text),
                        );
                    }
                    ChecklistRow::Item {
                        line_idx,
                        prefix,
                        text,
                        checked,
                    } => {
                        let is_editing = editing_line == Some(line_idx);
                        let is_flashed = flash == Some(CopiedFlash::Checklist(line_idx))
                            || flash == Some(CopiedFlash::All);
                        let copy_text = text.clone();
                        let preview = truncate_inline(&copy_text, 22);
                        let num_badge = prefix
                            .chars()
                            .next()
                            .is_some_and(|c| c.is_ascii_digit())
                            .then(|| prefix.trim().to_string());

                        let checkbox = div()
                            .id(("sticky-cl-chk", line_idx))
                            .mt(px(3.0))
                            .size(t.sp(18.0))
                            .flex_shrink_0()
                            .rounded(px(5.0))
                            .bg(if checked {
                                rgb(t.success_bg).into()
                            } else {
                                surface_alpha(pal.card_bg, opacity)
                            })
                            .border_1()
                            .border_color(if checked {
                                rgb(t.success_border).into()
                            } else {
                                t.hairline_strong()
                            })
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(move |s| s.bg(ctl_hover))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let cur = this.source_editor.read(cx).content.clone();
                                let updated = toggle_checklist_row_in_text(&cur, line_idx);
                                this.apply_raw_content_update(updated, cx);
                            }))
                            .when(checked, |b| {
                                b.child(
                                    svg()
                                        .path("dialog-ok.svg")
                                        .size(t.sp(12.0))
                                        .text_color(success_fg),
                                )
                            });

                        let content_el = if is_editing {
                            div()
                                .flex_1()
                                .min_w_0()
                                .px(t.sp(10.0))
                                .py(t.sp(4.0))
                                .rounded(px(6.0))
                                .bg(rgb(t.bg_surface))
                                .border_1()
                                .border_color(rgb(t.accent))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .child(cell_editor.clone())
                                .into_any_element()
                        } else {
                            div()
                                .id(("sticky-cl-text", line_idx))
                                .flex_1()
                                .min_w_0()
                                .cursor_pointer()
                                .on_mouse_down(
                                    MouseButton::Right,
                                    cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        if this.editing_item.is_some() {
                                            this.commit_inline_edit(cx);
                                        }
                                        this.start_checklist_edit(line_idx, cx);
                                    }),
                                )
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                        cx.stop_propagation();
                                        if this.editing_item.is_some() {
                                            this.commit_inline_edit(cx);
                                        }
                                        if ev.click_count >= 2 {
                                            if let Some((target, ts, prev)) =
                                                this.pre_click_clipboard.take()
                                                && target == InlineEditTarget::Checklist(line_idx)
                                                && ts.elapsed() <= Duration::from_millis(500)
                                            {
                                                if let Some(prev_text) = prev {
                                                    let _ = copy_text_to_clipboard(&prev_text);
                                                }
                                                this.copied_flash = None;
                                                this.toast = None;
                                            }
                                            this.start_checklist_edit(line_idx, cx);
                                            return;
                                        }
                                        let prev = read_text_from_clipboard();
                                        this.pre_click_clipboard = Some((
                                            InlineEditTarget::Checklist(line_idx),
                                            Instant::now(),
                                            prev,
                                        ));
                                        this.copy_with_feedback(
                                            &copy_text,
                                            if preview.is_empty() {
                                                "内容为空".to_string()
                                            } else {
                                                format!("已复制「{preview}」")
                                            },
                                            Some(CopiedFlash::Checklist(line_idx)),
                                            cx,
                                        );
                                    }),
                                )
                                .child(
                                    div()
                                        .w_full()
                                        .text_size(px(eff_fs))
                                        .line_height(line_h)
                                        .text_color(ink_alpha(
                                            if is_flashed {
                                                t.success
                                            } else if checked {
                                                t.text_muted
                                            } else {
                                                t.text_primary
                                            },
                                            opacity,
                                        ))
                                        .when(checked, |d| d.line_through())
                                        .child(if text.is_empty() {
                                            "输入内容…".to_string()
                                        } else {
                                            text
                                        }),
                                )
                                .into_any_element()
                        };

                        list = list.child(
                            div()
                                .flex_shrink_0()
                                .w_full()
                                .px(row_px)
                                .py(row_py)
                                .bg(if is_flashed {
                                    copied_bg.into()
                                } else {
                                    super::theme::transparent()
                                })
                                .when(pos + 1 == row_count, |d| d.rounded_b(inner_r))
                                .when(pos + 1 < row_count, |d| {
                                    d.border_b_1().border_color(row_divider)
                                })
                                .flex()
                                .items_start()
                                .gap(t.sp(10.0))
                                .when(!is_editing, |d| d.hover(move |s| s.bg(hover_bg)))
                                .child(checkbox)
                                .when_some(num_badge, |row_el, badge| {
                                    row_el.child(
                                        div()
                                            .flex_shrink_0()
                                            .line_height(px((eff_fs * 1.48).round()))
                                            .text_size(t.fs(12.0))
                                            .font_family("monospace")
                                            .text_color(ink_alpha(t.text_muted, opacity))
                                            .child(badge),
                                    )
                                })
                                .child(content_el),
                        );
                    }
                }
            }
        }

        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            // Slim integrated progress bar + add action
            .child(
                div()
                    .flex_shrink_0()
                    .h(t.sp(40.0))
                    .w_full()
                    .px(t.sp(18.0))
                    .bg(surface_alpha(pal.gutter_bg, opacity))
                    .border_b_1()
                    .border_color(row_divider)
                    .flex()
                    .items_center()
                    .gap(t.sp(12.0))
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(t.fs(12.0))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(ink_alpha(t.text_secondary, opacity))
                            .child(format!("{done_items} / {total_items} 已完成")),
                    )
                    .child(
                        div()
                            .flex_1()
                            .h(t.sp(4.0))
                            .rounded_full()
                            .bg(t.ctl_fill())
                            .overflow_hidden()
                            .child(
                                div()
                                    .h_full()
                                    .w(gpui::relative(progress_ratio))
                                    .rounded_full()
                                    .bg(if total_items > 0 && done_items == total_items {
                                        success_fg
                                    } else {
                                        accent_bg
                                    }),
                            ),
                    )
                    .child(super::ghost_action_btn(
                        "cl-add-item",
                        t,
                        "+ 添加项",
                        false,
                        cx.listener(|this, _, _, cx| this.add_checklist_item(cx)),
                    )),
            )
            .child(list)
            .into_any_element()
    }

    pub(crate) fn render_code_body(
        &self,
        code: &ParsedCode,
        pal: TintPalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = &self.theme;
        let s = t.ui_scale();
        let opacity = self.pin_opacity;
        let compact = self.compact_layout;
        let eff_fs = (self.effective_font_px() - 0.5).max(11.5);
        let code_py = if compact { t.sp(2.0) } else { t.sp(4.0) };
        let code_lh = px((eff_fs * if compact { 1.36 } else { 1.52 }).round());
        let query = if self.search_open {
            self.search_input.read(cx).content.trim().to_lowercase()
        } else {
            String::new()
        };

        let visible: Vec<(usize, String)> = code
            .lines
            .iter()
            .enumerate()
            .filter(|(_, line)| query.is_empty() || line.to_lowercase().contains(&query))
            .map(|(i, l)| (i, l.clone()))
            .collect();

        let lang_label = code.language.as_deref().unwrap_or("code").to_string();
        let line_count = code.lines.len();
        let full_code = code.clean_text.clone();
        let flash = self.copied_flash.clone();
        let hover_bg = if t.is_dark {
            theme::with_alpha(t.accent, 0.14)
        } else {
            theme::with_alpha(t.accent, 0.075)
        };
        let copied_bg = rgb(t.success_bg);
        let row_divider = t.hairline();
        let col_divider = pal.soft_col_divider;
        let num_w = ((line_count.max(1).to_string().len() as f32) * (9.0 * s) + 24.0 * s)
            .max(42.0 * s)
            .round();

        let mut lines_box = div()
            .id("sticky-code-scroll")
            .flex_1()
            .min_h_0()
            .w_full()
            .rounded_b(t.sp(11.0))
            .overflow_scroll()
            .py(t.sp(8.0))
            .flex()
            .flex_col();

        if visible.is_empty() {
            lines_box = lines_box.child(
                div()
                    .w_full()
                    .py(t.sp(28.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(t.fs(14.0))
                    .text_color(ink_alpha(t.text_muted, opacity))
                    .child("没有匹配的代码行"),
            );
        } else {
            for (idx, line) in visible {
                let is_flashed =
                    flash == Some(CopiedFlash::CodeLine(idx)) || flash == Some(CopiedFlash::All);
                let is_comment = line.trim_start().starts_with('#');
                let copy_val = clean_code_line_for_copy(&line).to_string();
                let line_no = idx + 1;
                let preview = truncate_inline(&copy_val, 24);

                let mut row_div = div()
                    .id(("sticky-code-line", idx))
                    .flex_shrink_0()
                    .min_w_full()
                    .when(is_flashed, |d| d.bg(copied_bg))
                    .flex()
                    .flex_row()
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover_bg))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.copy_with_feedback(
                            &copy_val,
                            if preview.is_empty() {
                                format!("第 {line_no} 行为空")
                            } else {
                                format!("已复制第 {line_no} 行「{preview}」")
                            },
                            Some(CopiedFlash::CodeLine(idx)),
                            cx,
                        );
                    }))
                    .child(
                        div()
                            .w(px(num_w))
                            .flex_shrink_0()
                            .px(t.sp(12.0))
                            .py(code_py)
                            .border_r_1()
                            .border_color(col_divider)
                            .text_right()
                            .text_size(t.fs(12.0))
                            .font_family("monospace")
                            .line_height(code_lh)
                            .text_color(ink_alpha(t.text_muted, opacity))
                            .child(format!("{line_no}")),
                    )
                    .child(
                        div()
                            .flex_1()
                            .px(t.sp(16.0))
                            .py(code_py)
                            .whitespace_nowrap()
                            .text_size(px(eff_fs))
                            .font_family("monospace")
                            .line_height(code_lh)
                            .text_color(ink_alpha(
                                if is_flashed {
                                    t.success
                                } else if is_comment {
                                    t.text_muted
                                } else {
                                    t.text_primary
                                },
                                opacity,
                            ))
                            .child(if line.is_empty() {
                                " ".to_string()
                            } else {
                                line
                            }),
                    );
                row_div.style().align_items = Some(gpui::AlignItems::Stretch);
                lines_box = lines_box.child(row_div);
            }
        }

        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex_shrink_0()
                    .h(t.sp(36.0))
                    .w_full()
                    .px(t.sp(16.0))
                    .bg(surface_alpha(pal.gutter_bg, opacity))
                    .border_b_1()
                    .border_color(row_divider)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(t.sp(8.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(t.sp(8.0))
                            .child(
                                div()
                                    .text_size(t.fs(12.0))
                                    .font_family("monospace")
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(ink_alpha(t.text_secondary, opacity))
                                    .child(lang_label),
                            )
                            .child(
                                div()
                                    .text_size(t.fs(12.0))
                                    .text_color(ink_alpha(t.text_muted, opacity))
                                    .child(format!("{line_count} 行")),
                            ),
                    )
                    .child(super::ghost_action_btn(
                        "sticky-code-copy-all",
                        t,
                        "复制整段",
                        flash == Some(CopiedFlash::All),
                        cx.listener(move |this, _, _, cx| {
                            this.copy_with_feedback(
                                &full_code,
                                "已复制整段代码".to_string(),
                                Some(CopiedFlash::All),
                                cx,
                            );
                        }),
                    )),
            )
            .child(lines_box)
            .into_any_element()
    }
}
