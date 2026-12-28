//! Clean, screen-fitting table view for `StickyNoteView`.
//!
//! Renders a normal, readable data table without spreadsheet chrome (no `#/A/B`
//! coordinate bar, no row-number gutter, no bottom editing toolbar):
//! - Columns fit proportionally inside the available window width and wrap cell text
//!   so wide tables stay visible on screen without horizontal scrolling.
//! - Single-click copies a cell in 0ms; double-click or right-click edits inline
//!   (restoring the pre-click clipboard within 500ms).

use super::theme::{TintPalette, ink_alpha, surface_alpha};
use super::{
    CopiedFlash, InlineEditTarget, StickyNoteView, fit_table_column_widths, truncate_inline,
};
use gpui::{Context, IntoElement, MouseButton, MouseDownEvent, div, prelude::*, px, rgb};
use slate_core::table::ColumnAlign;
use slate_ui::clipboard::{copy_text_to_clipboard, read_text_from_clipboard};
use slate_ui::ui::theme;
use std::time::{Duration, Instant};

impl StickyNoteView {
    pub(crate) fn render_table_body(
        &mut self,
        pal: TintPalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = self.theme.clone();
        let s = t.ui_scale();
        let opacity = self.pin_opacity;
        let eff_fs = self.effective_font_px();
        let compact = self.compact_layout;
        let avail_w = (self.last_win_size.0 - 2.0).max(280.0 * s);
        let query = if self.search_open {
            self.search_input.read(cx).content.clone()
        } else {
            String::new()
        };

        let Some(state) = self.active_table_state_mut() else {
            return div()
                .flex_1()
                .bg(surface_alpha(pal.card_bg, opacity))
                .flex()
                .items_center()
                .justify_center()
                .text_size(t.fs(14.0))
                .text_color(ink_alpha(t.text_muted, opacity))
                .child("暂无表格数据")
                .into_any_element();
        };
        state.ensure_filter(&query);

        let table = state.table().clone();
        let col_widths = fit_table_column_widths(&table, eff_fs, avail_w, s);
        let visible_rows: Vec<usize> = state.visible_rows().to_vec();

        let cols = table.col_count();
        let has_header = table.has_header;
        let total_table_w: f32 = col_widths.iter().sum::<f32>();
        let needs_h_scroll = total_table_w > avail_w + 2.0;

        let cell_px = if compact { t.sp(10.0) } else { t.sp(14.0) };
        let cell_py = if compact { t.sp(5.0) } else { t.sp(9.0) };
        let line_h = px((eff_fs * if compact { 1.35 } else { 1.45 }).round());

        let flash = self.copied_flash.clone();
        let editing_cell = match self.editing_item {
            Some(InlineEditTarget::Cell(r, c)) => Some((r, c)),
            _ => None,
        };
        let cell_editor = self.cell_editor.clone();
        let monospace = self.monospace;

        let hover_cell_bg = if t.is_dark {
            theme::with_alpha(t.accent, 0.14)
        } else {
            theme::with_alpha(t.accent, 0.075)
        };
        let copied_bg = rgb(t.success_bg);
        let row_divider = t.hairline();
        let col_divider = pal.soft_col_divider;

        let inner_r = t.sp(11.0);
        let mut grid = div()
            .flex_shrink_0()
            .w_full()
            .when(needs_h_scroll, |d| d.min_w(px(total_table_w)))
            .flex()
            .flex_col();

        if visible_rows.is_empty()
            || (has_header && visible_rows.len() == 1 && !query.trim().is_empty())
        {
            grid = grid.child(
                div()
                    .w_full()
                    .py(t.sp(24.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(t.fs(14.0))
                    .text_color(ink_alpha(t.text_muted, opacity))
                    .child("没有匹配的数据行"),
            );
        } else {
            let row_count = visible_rows.len();
            for (vis_pos, &row_idx) in visible_rows.iter().enumerate() {
                let is_header_row = has_header && row_idx == 0;
                let is_last_row = vis_pos + 1 == row_count;
                let row_bg = if flash == Some(CopiedFlash::All) {
                    rgb(t.success_bg).into()
                } else if is_header_row {
                    surface_alpha(pal.table_head_bg, opacity)
                } else if vis_pos % 2 == 1 {
                    surface_alpha(pal.stripe_bg, opacity)
                } else {
                    super::theme::transparent()
                };

                let mut row_div = div()
                    .w_full()
                    .bg(row_bg)
                    .when(is_last_row, |d| d.rounded_b(inner_r))
                    .when(!is_last_row || is_header_row, |d| {
                        d.border_b_1().border_color(if is_header_row {
                            pal.border
                        } else {
                            row_divider
                        })
                    })
                    .flex()
                    .flex_row();
                row_div.style().align_items = Some(gpui::AlignItems::Stretch);

                for (col_idx, &w) in col_widths.iter().enumerate() {
                    let cell_text = table.cell(row_idx, col_idx).to_string();
                    let align = table
                        .alignments
                        .get(col_idx)
                        .copied()
                        .unwrap_or(ColumnAlign::Left);
                    let is_editing = editing_cell == Some((row_idx, col_idx));
                    let is_cell_flashed = flash == Some(CopiedFlash::Cell(row_idx, col_idx))
                        || flash == Some(CopiedFlash::All);
                    let cell_id = ("sticky-cell", ((row_idx as u64) << 16) | (col_idx as u64));
                    let is_last_col = col_idx + 1 == cols;

                    if is_editing {
                        let ed_clone = cell_editor.clone();
                        row_div = row_div.child(
                            div()
                                .id(cell_id)
                                .when(is_last_col && !needs_h_scroll, |d| d.flex_1().min_w(px(w)))
                                .when(!is_last_col || needs_h_scroll, |d| {
                                    d.w(px(w)).flex_shrink_0()
                                })
                                .px(cell_px)
                                .py(cell_py)
                                .bg(rgb(t.bg_surface))
                                .border_1()
                                .border_color(rgb(t.accent))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .child(ed_clone),
                        );
                    } else {
                        let is_empty_cell = cell_text.trim().is_empty();
                        let copy_text = cell_text.clone();
                        let preview = truncate_inline(&cell_text, 22);
                        let mut text_div = div()
                            .w_full()
                            .min_w_0()
                            .text_size(px(eff_fs))
                            .line_height(line_h)
                            .font_weight(if is_header_row {
                                gpui::FontWeight::SEMIBOLD
                            } else {
                                gpui::FontWeight::NORMAL
                            })
                            .text_color(if is_cell_flashed {
                                ink_alpha(t.success, opacity)
                            } else if is_empty_cell {
                                theme::with_alpha(t.text_muted, 0.38)
                            } else {
                                ink_alpha(t.text_primary, opacity)
                            })
                            .when(align == ColumnAlign::Right, |d| d.text_right())
                            .when(align == ColumnAlign::Center, |d| d.text_center())
                            .child(if is_empty_cell {
                                "—".to_string()
                            } else {
                                cell_text
                            });
                        if monospace {
                            text_div = text_div.font_family("monospace");
                        }

                        let cell_container = div()
                            .id(cell_id)
                            .when(is_last_col && !needs_h_scroll, |d| d.flex_1().min_w(px(w)))
                            .when(!is_last_col || needs_h_scroll, |d| {
                                d.w(px(w)).flex_shrink_0()
                            })
                            .min_w_0()
                            .px(cell_px)
                            .py(cell_py)
                            .when(is_last_row && col_idx == 0, |d| d.rounded_bl(inner_r))
                            .when(is_last_row && is_last_col, |d| d.rounded_br(inner_r))
                            .when(!is_last_col, |d| d.border_r_1().border_color(col_divider))
                            .when(is_cell_flashed, |d| d.bg(copied_bg))
                            .flex()
                            .items_center()
                            .when(align == ColumnAlign::Right, |d| d.justify_end())
                            .when(align == ColumnAlign::Center, |d| d.justify_center())
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_cell_bg))
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    if this.editing_item.is_some() {
                                        this.commit_inline_edit(cx);
                                    }
                                    this.start_cell_edit(row_idx, col_idx, cx);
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
                                        // Restore clipboard if first click of this double-click just copied the cell.
                                        if let Some((target, ts, prev)) =
                                            this.pre_click_clipboard.take()
                                            && target == InlineEditTarget::Cell(row_idx, col_idx)
                                            && ts.elapsed() <= Duration::from_millis(500)
                                        {
                                            if let Some(prev_text) = prev {
                                                let _ = copy_text_to_clipboard(&prev_text);
                                            }
                                            this.copied_flash = None;
                                            this.toast = None;
                                        }
                                        this.start_cell_edit(row_idx, col_idx, cx);
                                        return;
                                    }
                                    let prev = read_text_from_clipboard();
                                    this.pre_click_clipboard = Some((
                                        InlineEditTarget::Cell(row_idx, col_idx),
                                        Instant::now(),
                                        prev,
                                    ));
                                    this.copy_with_feedback(
                                        &copy_text,
                                        if preview.is_empty() {
                                            "单元格为空".to_string()
                                        } else {
                                            format!("已复制「{preview}」")
                                        },
                                        Some(CopiedFlash::Cell(row_idx, col_idx)),
                                        cx,
                                    );
                                }),
                            )
                            .child(text_div);
                        row_div = row_div.child(cell_container);
                    }
                }
                grid = grid.child(row_div);
            }
        }

        div()
            .id("sticky-table-scroll")
            .flex_1()
            .min_h_0()
            .w_full()
            .rounded_b(inner_r)
            .overflow_scroll()
            .child(grid)
            .into_any_element()
    }
}
