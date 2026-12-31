//! Clean, screen-fitting table view for `StickyNoteView`.
//!
//! Renders a normal, readable data table without spreadsheet chrome (no `#/A/B`
//! coordinate bar, no row-number gutter, no bottom editing toolbar):
//! - Header row stays pinned while scrolling vertically (and scrolls horizontally
//!   in lockstep with data rows on ultra-wide tables).
//! - Click a header to sort, right-click a header to copy the column, hover a data row
//!   to reveal a right-aligned copy-row button that never obscures column-0 text.
//! - Focused single-click schedules a clipboard-safe copy; drag across cells, Shift+click,
//!   or Ctrl+click multi-selects as TSV; double-click or right-click edits inline cleanly.

use super::theme::{TintPalette, ink_alpha, surface_alpha};
use super::{
    CopiedFlash, InlineEditTarget, StickyNoteView, TableSelection, fit_table_column_widths,
    note_tooltip,
};
use gpui::{
    Context, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, div,
    prelude::*, px, rgb, svg,
};
use slate_core::table::{ColumnAlign, SortOrder};
use slate_ui::ui::theme;
use std::collections::BTreeSet;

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
        let (sort_col, sort_order) = state.sort();
        let col_widths = fit_table_column_widths(&table, eff_fs, avail_w, s, compact);
        let visible_rows: Vec<usize> = state.visible_rows().to_vec();

        let cols = table.col_count();
        let has_header = table.has_header;
        let total_table_w: f32 = col_widths.iter().sum::<f32>();
        let needs_h_scroll = total_table_w > avail_w + 2.0;

        let cell_px = if compact { t.sp(12.0) } else { t.sp(16.0) };
        let cell_py = if compact { t.sp(8.0) } else { t.sp(12.0) };
        let header_py = if compact { t.sp(8.0) } else { t.sp(12.0) };
        let line_h = px((eff_fs * if compact { 1.40 } else { 1.54 }).round());

        let flash = self.copied_flash.clone();
        let selected_cells = self.selected_cells.clone();
        let hovered_row = self.hovered_table_row;
        let selection_summary = selected_cells.as_ref().and_then(|sel| {
            let cnt = sel.len();
            if cnt <= 1 {
                return None;
            }
            let mut rset = BTreeSet::new();
            let mut cset = BTreeSet::new();
            for &(r, c) in &sel.cells {
                rset.insert(r);
                cset.insert(c);
            }
            let label = if cnt == rset.len() * cset.len() {
                format!("已选 {}×{}", rset.len(), cset.len())
            } else {
                format!("已选 {cnt} 格")
            };
            Some(label)
        });
        let editing_cell = match self.editing_item {
            Some(InlineEditTarget::Cell(r, c)) => Some((r, c)),
            _ => None,
        };
        let cell_editor = self.cell_editor.clone();
        let monospace = self.monospace;

        let hover_cell_bg = if t.is_dark {
            theme::with_alpha(t.accent, 0.14)
        } else {
            theme::with_alpha(t.accent, 0.08)
        };
        let selected_bg = if t.is_dark {
            theme::with_alpha(t.accent, 0.20)
        } else {
            theme::with_alpha(t.accent, 0.11)
        };
        let sorted_header_bg = if t.is_dark {
            theme::with_alpha(t.accent, 0.14)
        } else {
            theme::with_alpha(t.accent, 0.07)
        };
        let selected_border = theme::with_alpha(t.accent, if t.is_dark { 0.72 } else { 0.58 });
        let copied_bg = rgb(t.success_bg);
        let row_divider = t.hairline();
        let col_divider = pal.soft_col_divider;
        let inner_r = t.sp(11.0);
        let row_copy_bg = theme::with_alpha(t.bg_surface, 0.96);
        let row_copy_border = t.border_strong();
        let pill_hover_chip = t.ctl_hover();

        let no_matches = visible_rows.is_empty()
            || (has_header && visible_rows.len() == 1 && !query.trim().is_empty());

        let header_row_idx = if has_header && visible_rows.first() == Some(&0) {
            Some(0usize)
        } else {
            None
        };
        let data_rows: &[usize] = if header_row_idx.is_some() {
            &visible_rows[1..]
        } else {
            &visible_rows[..]
        };

        let build_header_row = |cx: &mut Context<Self>| -> gpui::Div {
            let row_idx = 0usize;
            let row_bg = if flash == Some(CopiedFlash::All) {
                rgb(t.success_bg).into()
            } else {
                surface_alpha(pal.table_head_bg, opacity)
            };
            let mut row_div = div()
                .flex_shrink_0()
                .w_full()
                .when(needs_h_scroll, |d| d.min_w(px(total_table_w)))
                .bg(row_bg)
                .border_b_1()
                .border_color(pal.border)
                .flex()
                .flex_row()
                .on_mouse_move(cx.listener(|this, _, _, cx| {
                    if this.hovered_table_row.take().is_some() {
                        cx.notify();
                    }
                }));
            row_div.style().align_items = Some(gpui::AlignItems::Stretch);

            for (col_idx, &w) in col_widths.iter().enumerate() {
                let cell_text = table.cell(row_idx, col_idx).to_string();
                let align = table
                    .alignments
                    .get(col_idx)
                    .copied()
                    .unwrap_or(ColumnAlign::Left);
                let is_editing = editing_cell == Some((row_idx, col_idx));
                let is_sorted = sort_col == Some(col_idx) && sort_order != SortOrder::None;
                let sort_icon = if is_sorted {
                    match sort_order {
                        SortOrder::Asc => Some("arrow-up.svg"),
                        SortOrder::Desc => Some("arrow-down.svg"),
                        SortOrder::None => None,
                    }
                } else {
                    None
                };
                let is_selected = selected_cells
                    .as_ref()
                    .is_some_and(|sel| sel.contains(row_idx, col_idx));
                let is_cell_flashed = flash == Some(CopiedFlash::Cell(row_idx, col_idx))
                    || flash == Some(CopiedFlash::All)
                    || (flash == Some(CopiedFlash::Selection) && is_selected);
                let cell_id = ("sticky-cell", col_idx as u64);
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
                            .py(header_py)
                            .bg(rgb(t.bg_surface))
                            .border_1()
                            .border_color(rgb(t.accent))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(ed_clone),
                    );
                } else {
                    let is_empty_cell = cell_text.trim().is_empty();
                    let mut text_div = div()
                        .min_w_0()
                        .text_size(px(eff_fs))
                        .line_height(line_h)
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(if is_cell_flashed {
                            ink_alpha(t.success, opacity)
                        } else if is_sorted {
                            ink_alpha(t.accent, opacity)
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
                        text_div = text_div.font_family(t.mono_font());
                    }

                    let cell_container = div()
                        .id(cell_id)
                        .relative()
                        .when(is_last_col && !needs_h_scroll, |d| d.flex_1().min_w(px(w)))
                        .when(!is_last_col || needs_h_scroll, |d| {
                            d.w(px(w)).flex_shrink_0()
                        })
                        .min_w_0()
                        .px(cell_px)
                        .py(header_py)
                        .when(!is_last_col, |d| d.border_r_1().border_color(col_divider))
                        .when(is_cell_flashed, |d| d.bg(copied_bg))
                        .when(!is_cell_flashed && is_selected, |d| d.bg(selected_bg))
                        .when(!is_cell_flashed && !is_selected && is_sorted, |d| {
                            d.bg(sorted_header_bg)
                        })
                        .flex()
                        .items_center()
                        .gap(t.sp(5.0))
                        .when(align == ColumnAlign::Right, |d| d.justify_end())
                        .when(align == ColumnAlign::Center, |d| d.justify_center())
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover_cell_bg))
                        .tooltip(note_tooltip(&t, "左键排序 · 右键复制整列 · 双击编辑"))
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                if this.editing_item.is_some() {
                                    this.commit_inline_edit(cx);
                                }
                                this.copy_table_column(col_idx, cx);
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
                                    this.selected_cells = None;
                                    this.table_drag_anchor = None;
                                    this.table_drag_moved = false;
                                    this.start_cell_edit(row_idx, col_idx, cx);
                                    return;
                                }
                                let shift = ev.modifiers.shift;
                                if shift {
                                    let anchor = this
                                        .selected_cells
                                        .as_ref()
                                        .map(|s| s.anchor)
                                        .unwrap_or((row_idx, col_idx));
                                    this.select_table_rect(anchor, (row_idx, col_idx));
                                    this.copy_selected_table_cells(cx);
                                    return;
                                }
                                this.toggle_table_sort(col_idx, cx);
                            }),
                        )
                        .child(text_div)
                        .when_some(sort_icon, |d, icon_path| {
                            d.child(
                                svg()
                                    .path(icon_path)
                                    .size(t.sp(12.0))
                                    .flex_shrink_0()
                                    .text_color(ink_alpha(t.accent, opacity)),
                            )
                        });
                    row_div = row_div.child(cell_container);
                }
            }
            row_div
        };

        let mut grid = div()
            .flex_shrink_0()
            .w_full()
            .when(needs_h_scroll, |d| d.min_w(px(total_table_w)))
            .flex()
            .flex_col();

        if no_matches {
            grid = grid.child(
                div()
                    .w_full()
                    .py(t.sp(28.0))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(t.sp(10.0))
                    .child(
                        div()
                            .text_size(t.fs(14.0))
                            .text_color(ink_alpha(t.text_muted, opacity))
                            .child("没有匹配的数据行"),
                    )
                    .when(!query.trim().is_empty(), |d| {
                        d.child(super::ghost_action_btn(
                            "table-clear-filter",
                            &t,
                            "清空筛选",
                            false,
                            cx.listener(|this, _, _, cx| {
                                this.search_input.update(cx, |ed, cx| {
                                    ed.reset("");
                                    cx.notify();
                                });
                                cx.notify();
                            }),
                        ))
                    }),
            );
        } else {
            for (vis_pos, &row_idx) in data_rows.iter().enumerate() {
                let is_hovered_row = hovered_row == Some(row_idx);
                let row_bg = if flash == Some(CopiedFlash::All) {
                    rgb(t.success_bg).into()
                } else if vis_pos % 2 == 1 {
                    surface_alpha(pal.stripe_bg, opacity)
                } else {
                    super::theme::transparent()
                };

                let mut row_div = div()
                    .relative()
                    .w_full()
                    .bg(row_bg)
                    .border_b_1()
                    .border_color(row_divider)
                    .flex()
                    .flex_row()
                    .on_mouse_move(cx.listener(move |this, _, _, cx| {
                        if this.hovered_table_row != Some(row_idx) {
                            this.hovered_table_row = Some(row_idx);
                            cx.notify();
                        }
                    }));
                row_div.style().align_items = Some(gpui::AlignItems::Stretch);

                for (col_idx, &w) in col_widths.iter().enumerate() {
                    let cell_text = table.cell(row_idx, col_idx).to_string();
                    let align = table
                        .alignments
                        .get(col_idx)
                        .copied()
                        .unwrap_or(ColumnAlign::Left);
                    let is_editing = editing_cell == Some((row_idx, col_idx));
                    let is_selected = selected_cells
                        .as_ref()
                        .is_some_and(|sel| sel.contains(row_idx, col_idx));
                    let is_cell_flashed = flash == Some(CopiedFlash::Cell(row_idx, col_idx))
                        || flash == Some(CopiedFlash::All)
                        || (flash == Some(CopiedFlash::Selection) && is_selected);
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
                        let use_mono_num = align == ColumnAlign::Right && !is_empty_cell;
                        let mut text_div = div()
                            .w_full()
                            .min_w_0()
                            .text_size(if use_mono_num {
                                px((eff_fs - 0.5).max(11.0))
                            } else {
                                px(eff_fs)
                            })
                            .line_height(line_h)
                            .font_weight(if use_mono_num {
                                gpui::FontWeight::MEDIUM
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
                        if monospace || use_mono_num {
                            text_div = text_div.font_family(t.mono_font());
                        }

                        let cell_container = div()
                            .id(cell_id)
                            .relative()
                            .when(is_last_col && !needs_h_scroll, |d| d.flex_1().min_w(px(w)))
                            .when(!is_last_col || needs_h_scroll, |d| {
                                d.w(px(w)).flex_shrink_0()
                            })
                            .min_w_0()
                            .px(cell_px)
                            .py(cell_py)
                            .when(!is_last_col, |d| d.border_r_1().border_color(col_divider))
                            .when(is_cell_flashed, |d| d.bg(copied_bg))
                            .when(!is_cell_flashed && is_selected, |d| d.bg(selected_bg))
                            .flex()
                            .items_center()
                            .when(align == ColumnAlign::Right, |d| d.justify_end())
                            .when(align == ColumnAlign::Center, |d| d.justify_center())
                            .cursor_pointer()
                            .when(!is_selected, |d| d.hover(move |s| s.bg(hover_cell_bg)))
                            .when(is_selected && !is_cell_flashed, |d| {
                                d.child(
                                    div()
                                        .absolute()
                                        .inset_0()
                                        .border_1()
                                        .border_color(selected_border),
                                )
                            })
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.cancel_pending_copy();
                                    if this.editing_item.is_some() {
                                        this.commit_inline_edit(cx);
                                    }
                                    this.selected_cells = None;
                                    this.start_cell_edit(row_idx, col_idx, cx);
                                }),
                            )
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                                    cx.stop_propagation();
                                    if this.editing_item.is_some() {
                                        this.commit_inline_edit(cx);
                                    }
                                    if ev.click_count >= 2 {
                                        this.cancel_pending_copy();
                                        this.selected_cells = None;
                                        this.table_drag_anchor = None;
                                        this.table_drag_moved = false;
                                        this.table_drag_had_focus = false;
                                        this.start_cell_edit(row_idx, col_idx, cx);
                                        return;
                                    }
                                    let shift = ev.modifiers.shift;
                                    let ctrl = ev.modifiers.control || ev.modifiers.platform;
                                    if shift {
                                        this.cancel_pending_copy();
                                        let anchor = this
                                            .selected_cells
                                            .as_ref()
                                            .map(|s| s.anchor)
                                            .unwrap_or((row_idx, col_idx));
                                        this.select_table_rect(anchor, (row_idx, col_idx));
                                        this.table_drag_anchor = None;
                                        this.table_drag_moved = false;
                                        this.table_drag_had_focus = false;
                                        this.copy_selected_table_cells(cx);
                                        return;
                                    }
                                    if ctrl {
                                        this.cancel_pending_copy();
                                        this.toggle_table_cell(row_idx, col_idx);
                                        this.table_drag_anchor = None;
                                        this.table_drag_moved = false;
                                        this.table_drag_had_focus = false;
                                        if !this.copy_selected_table_cells(cx) {
                                            this.show_toast("已取消选择", false, cx);
                                        }
                                        return;
                                    }
                                    this.selected_cells =
                                        Some(TableSelection::single(row_idx, col_idx));
                                    this.table_drag_anchor = Some((row_idx, col_idx));
                                    this.table_drag_moved = false;
                                    this.table_drag_had_focus = window.is_window_active();
                                    cx.notify();
                                }),
                            )
                            .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _, cx| {
                                if ev.pressed_button != Some(MouseButton::Left) {
                                    return;
                                }
                                let Some(anchor) = this.table_drag_anchor else {
                                    return;
                                };
                                if !this.table_drag_moved && anchor == (row_idx, col_idx) {
                                    return;
                                }
                                this.table_drag_moved = true;
                                this.select_table_rect(anchor, (row_idx, col_idx));
                                cx.notify();
                            }))
                            .on_mouse_up(
                                MouseButton::Left,
                                cx.listener(|this, _: &MouseUpEvent, _, cx| {
                                    this.finish_table_drag(cx);
                                }),
                            )
                            .child(text_div);
                        row_div = row_div.child(cell_container);
                    }
                }

                // Right-aligned floating row-copy chip on hover so column-0 text is never obscured.
                if is_hovered_row && editing_cell.is_none() && self.table_drag_anchor.is_none() {
                    row_div = row_div.child(
                        div()
                            .absolute()
                            .top(px(0.0))
                            .bottom(px(0.0))
                            .right(t.sp(8.0))
                            .flex()
                            .items_center()
                            .child(
                                div()
                                    .id(("sticky-row-copy", row_idx))
                                    .size(t.sp(24.0))
                                    .rounded(px(theme::R_BADGE))
                                    .bg(row_copy_bg)
                                    .border_1()
                                    .border_color(row_copy_border)
                                    .shadow(t.raised_pill_shadows())
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(pill_hover_chip))
                                    .tooltip(note_tooltip(&t, "复制整行 (TSV)"))
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation()
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.copy_table_row(row_idx, cx);
                                    }))
                                    .child(
                                        svg()
                                            .path("edit-copy.svg")
                                            .size(t.sp(12.0))
                                            .text_color(rgb(t.text_secondary)),
                                    ),
                            ),
                    );
                }

                grid = grid.child(row_div);
            }
        }

        let body_scroll = div()
            .id("sticky-table-scroll")
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scroll()
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| {
                    this.finish_table_drag(cx);
                }),
            )
            .child(grid.when(selection_summary.is_some(), |g| g.pb(t.sp(42.0))));

        let header_el = header_row_idx.map(|_| build_header_row(cx));
        let table_content = if needs_h_scroll {
            div()
                .id("sticky-table-xscroll")
                .flex_1()
                .min_h_0()
                .w_full()
                .overflow_x_scroll()
                .flex()
                .flex_col()
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .min_w(px(total_table_w))
                        .flex()
                        .flex_col()
                        .when_some(header_el, |d, h| d.child(h))
                        .child(body_scroll),
                )
                .into_any_element()
        } else {
            div()
                .flex_1()
                .min_h_0()
                .w_full()
                .flex()
                .flex_col()
                .when_some(header_el, |d, h| d.child(h))
                .child(body_scroll)
                .into_any_element()
        };

        // Keep scrollable rows strictly above the concentric bottom corner arc so GPUI's
        // rectangular `overflow_y_scroll` clip never bleeds square row tints past the 12px border.
        let mut wrapper = div()
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .rounded_b(inner_r)
            .flex()
            .flex_col()
            .child(table_content)
            .child(
                div()
                    .flex_shrink_0()
                    .h(inner_r)
                    .w_full()
                    .rounded_b(inner_r)
                    .bg(surface_alpha(pal.card_bg, opacity)),
            );

        if let Some(sel_label) = selection_summary {
            let pill_bg = theme::with_alpha(t.bg_surface, 0.96);
            let pill_border = t.border_strong();
            let accent_hsla = rgb(t.accent);
            let hover_chip = t.ctl_hover();
            wrapper = wrapper.child(
                div()
                    .absolute()
                    .bottom(t.sp(12.0))
                    .right(t.sp(12.0))
                    .h(t.sp(28.0))
                    .px(t.sp(8.0))
                    .rounded(px(theme::R_CONTROL))
                    .bg(pill_bg)
                    .border_1()
                    .border_color(pill_border)
                    .shadow(t.raised_pill_shadows())
                    .flex()
                    .items_center()
                    .gap(t.sp(4.0))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .px(t.sp(4.0))
                            .font_family(t.mono_font())
                            .text_size(t.fs(12.0))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(accent_hsla)
                            .child(sel_label),
                    )
                    .child(
                        div()
                            .id("sticky-table-copy-sel")
                            .h(t.sp(20.0))
                            .px(t.sp(8.0))
                            .rounded(px(theme::R_BADGE))
                            .bg(theme::with_alpha(
                                t.accent,
                                if t.is_dark { 0.22 } else { 0.12 },
                            ))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(t.fs(12.0))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(accent_hsla)
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_chip))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.copy_selected_table_cells(cx);
                                }),
                            )
                            .child("复制"),
                    )
                    .child(
                        div()
                            .id("sticky-table-clear-sel")
                            .size(t.sp(20.0))
                            .rounded(px(theme::R_BADGE))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_chip))
                            .tooltip(note_tooltip(&t, "取消选择 (Esc)"))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.clear_table_selection(cx);
                                }),
                            )
                            .child(
                                svg()
                                    .path("close.svg")
                                    .size(t.sp(12.0))
                                    .text_color(rgb(t.text_muted)),
                            ),
                    ),
            );
        }

        wrapper.into_any_element()
    }
}
