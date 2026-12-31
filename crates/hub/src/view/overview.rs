use super::*;

fn filter_tab_item(
    id: &'static str,
    t: &StudioTheme,
    label: &'static str,
    count: usize,
    active: bool,
    on_select: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let hover_fg = t.text_primary;
    let press_bg = t.ctl_active();
    let focus_ring = t.focus_ring();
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
        .id(id)
        .h(t.sp(28.0))
        .px(t.sp(12.0))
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
        .on_click(on_select)
        .child(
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
                .child(label),
        )
        .when(count > 0, |row| {
            row.child(
                mono_text(t)
                    .text_size(t.fs(12.0))
                    .text_color(rgb(t.text_muted))
                    .child(count.to_string()),
            )
        })
}

impl HubView {
    /// Unified Stage Workspace (`舞台`): Quick-Stage Launch Strip + Filter/Sort +
    /// Tactile Stage Grid (Media Mats + Real-Tint Note Cards) + Scrollable Right Inspector.
    pub(super) fn render_stage_workspace(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = &self.theme;
        let voice_active = self.status.voice_active;
        let timer_secs = self.config.self_timer_seconds;
        let timer_text = self_timer_label(timer_secs);

        let media_total = self.status.recent_items.len();
        let img_count = self
            .status
            .recent_items
            .iter()
            .filter(|i| i.kind == RecentKind::Image)
            .count();
        let vid_count = media_total.saturating_sub(img_count);
        let note_count = self.sticky_notes.len();
        let fav_count = self
            .status
            .recent_items
            .iter()
            .filter(|i| self.favorites.is_media_favorited(&i.path))
            .count()
            + self
                .sticky_notes
                .iter()
                .filter(|n| self.favorites.is_note_favorited(&n.id))
                .count();
        let total = media_total + note_count;

        let filtered = self.filtered_vault_entries(cx);
        let has_query = !self.gallery_search_input.read(cx).content.trim().is_empty();

        let vp_w = f32::from(window.viewport_size().width);
        let s = t.ui_scale();
        let rail_w = hub_rail_width(vp_w, s);
        let inspector_w = hub_inspector_width(vp_w, s);
        let avail_w = (vp_w - rail_w - inspector_w - 48.0 * s).max(320.0);
        let base_cols = if avail_w >= 1040.0 * s {
            4
        } else if avail_w >= 680.0 * s {
            3
        } else {
            2
        };
        let cols = if (2..=3).contains(&filtered.len()) {
            filtered.len().min(base_cols)
        } else {
            base_cols
        };

        let selected_entry = self
            .selected_vault
            .as_ref()
            .and_then(|sel| filtered.iter().find(|e| &e.selection() == sel).cloned())
            .or_else(|| filtered.first().cloned());

        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_row()
            .overflow_hidden()
            // Left: Scrollable Quick-Stage + Grid Canvas (centered up to 1440px scaled)
            .child(
                div()
                    .id("stage-main-scroll")
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.main_scroll)
                    .p(t.sp(24.0))
                    .flex()
                    .flex_col()
                    .items_center()
                    .child(
                        div()
                            .w_full()
                            .max_w(t.sp(1440.0))
                            .flex()
                            .flex_col()
                            .gap(t.sp(16.0))
                            // Band 1: Compact Quick-Stage Launch Strip (1 Primary + 3 Secondary + Inline Delay)
                            .child(
                                div()
                                    .w_full()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .justify_between()
                                    .gap(t.sp(8.0))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .flex()
                                            .flex_wrap()
                                            .items_center()
                                            .gap(t.sp(8.0))
                                            .child(studio_button(
                                                "stage-quick-capture",
                                                t,
                                                if timer_secs == 0 {
                                                    "智能截图".to_string()
                                                } else {
                                                    format!("{timer_text} 截图")
                                                },
                                                Some("capture-area.svg"),
                                                Some("S"),
                                                ButtonVariant::Primary,
                                                ButtonSize::Md,
                                                cx.listener(move |this, _, window, cx| {
                                                    let act = if timer_secs == 0 {
                                                        HubAction::SmartCapture
                                                    } else {
                                                        HubAction::SmartCaptureDelayed(timer_secs)
                                                    };
                                                    this.dispatch_action(act, window, cx);
                                                }),
                                            ))
                                            .child(studio_button(
                                                "stage-quick-pin",
                                                t,
                                                "贴剪贴板",
                                                Some("paste.svg"),
                                                Some("P"),
                                                ButtonVariant::Secondary,
                                                ButtonSize::Md,
                                                cx.listener(|this, _, window, cx| {
                                                    this.dispatch_action(
                                                        HubAction::PinClipboard,
                                                        window,
                                                        cx,
                                                    );
                                                }),
                                            ))
                                            .child(studio_button(
                                                "stage-quick-note",
                                                t,
                                                "便贴",
                                                Some("sticky.svg"),
                                                Some("N"),
                                                ButtonVariant::Secondary,
                                                ButtonSize::Md,
                                                cx.listener(|this, _, window, cx| {
                                                    this.dispatch_action(
                                                        HubAction::StickyNote,
                                                        window,
                                                        cx,
                                                    );
                                                }),
                                            ))
                                            .when(cfg!(target_os = "linux"), |row| {
                                                row.child(studio_button(
                                                    "stage-util-voice",
                                                    t,
                                                    if voice_active {
                                                        "停止速记"
                                                    } else {
                                                        "语音速记"
                                                    },
                                                    Some(if voice_active {
                                                        "stop.svg"
                                                    } else {
                                                        "mic.svg"
                                                    }),
                                                    Some("V"),
                                                    if voice_active {
                                                        ButtonVariant::Danger
                                                    } else {
                                                        ButtonVariant::Secondary
                                                    },
                                                    ButtonSize::Md,
                                                    cx.listener(|this, _, window, cx| {
                                                        this.dispatch_action(
                                                            HubAction::VoiceNote,
                                                            window,
                                                            cx,
                                                        );
                                                    }),
                                                ))
                                            }),
                                    )
                                    .child({
                                        let hover_bg = t.ctl_hover();
                                        let active_bg = t.ctl_active();
                                        let focus_ring = t.focus_ring();
                                        div()
                                            .id("stage-timer-cycle")
                                            .h(t.sp(28.0))
                                            .px(t.sp(8.0))
                                            .rounded(px(theme::R_CONTROL))
                                            .border_1()
                                            .border_color(rgba(0x00000000))
                                            .flex()
                                            .items_center()
                                            .gap(t.sp(4.0))
                                            .cursor_pointer()
                                            .hover(move |s| s.bg(hover_bg))
                                            .active(move |s| s.bg(active_bg))
                                            .focus(move |s| s.border_color(focus_ring))
                                            .tooltip(hub_tooltip(
                                                t,
                                                "点击切换截图延时（即刻 / 3s / 5s / 10s）",
                                            ))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.cycle_self_timer(cx);
                                            }))
                                            .child(
                                                svg()
                                                    .path("timer.svg")
                                                    .size(t.sp(16.0))
                                                    .text_color(rgb(t.text_secondary)),
                                            )
                                            .child(
                                                div()
                                                    .text_size(t.fs(12.0))
                                                    .text_color(rgb(t.text_secondary))
                                                    .child("延时"),
                                            )
                                            .child(
                                                mono_text(t)
                                                    .text_size(t.fs(12.0))
                                                    .font_weight(gpui::FontWeight::MEDIUM)
                                                    .text_color(rgb(if timer_secs > 0 {
                                                        t.accent
                                                    } else {
                                                        t.text_primary
                                                    }))
                                                    .child(timer_text),
                                            )
                                    }),
                            )
                            // Band 2: Filter + Sort + New Sticky Note
                            .child(
                                div()
                                    .w_full()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .justify_between()
                                    .gap(t.sp(8.0))
                                    .child(
                                        segmented_trough(t)
                                            .child(filter_tab_item(
                                                "stage-filter-all",
                                                t,
                                                "全部",
                                                total,
                                                self.vault_filter == VaultFilter::All,
                                                cx.listener(|this, _, _, cx| {
                                                    this.refresh_sticky_notes();
                                                    this.vault_filter = VaultFilter::All;
                                                    cx.notify();
                                                }),
                                            ))
                                            .child(filter_tab_item(
                                                "stage-filter-fav",
                                                t,
                                                "收藏",
                                                fav_count,
                                                self.vault_filter == VaultFilter::Favorites,
                                                cx.listener(|this, _, _, cx| {
                                                    this.refresh_sticky_notes();
                                                    this.vault_filter = VaultFilter::Favorites;
                                                    cx.notify();
                                                }),
                                            ))
                                            .child(filter_tab_item(
                                                "stage-filter-notes",
                                                t,
                                                "便贴",
                                                note_count,
                                                self.vault_filter == VaultFilter::Notes,
                                                cx.listener(|this, _, _, cx| {
                                                    this.refresh_sticky_notes();
                                                    this.vault_filter = VaultFilter::Notes;
                                                    cx.notify();
                                                }),
                                            ))
                                            .child(filter_tab_item(
                                                "stage-filter-img",
                                                t,
                                                "图片",
                                                img_count,
                                                self.vault_filter == VaultFilter::Images,
                                                cx.listener(|this, _, _, cx| {
                                                    this.vault_filter = VaultFilter::Images;
                                                    cx.notify();
                                                }),
                                            ))
                                            .child(filter_tab_item(
                                                "stage-filter-vid",
                                                t,
                                                "视频",
                                                vid_count,
                                                self.vault_filter == VaultFilter::Videos,
                                                cx.listener(|this, _, _, cx| {
                                                    this.vault_filter = VaultFilter::Videos;
                                                    cx.notify();
                                                }),
                                            )),
                                    )
                                    .child(
                                        segmented_trough(t)
                                            .child(segmented_item(
                                                "stage-sort-newest",
                                                t,
                                                "最新",
                                                self.vault_sort == VaultSort::Newest,
                                                cx.listener(|this, _, _, cx| {
                                                    this.vault_sort = VaultSort::Newest;
                                                    cx.notify();
                                                }),
                                            ))
                                            .child(segmented_item(
                                                "stage-sort-largest",
                                                t,
                                                "大小",
                                                self.vault_sort == VaultSort::Largest,
                                                cx.listener(|this, _, _, cx| {
                                                    this.vault_sort = VaultSort::Largest;
                                                    cx.notify();
                                                }),
                                            ))
                                            .child(segmented_item(
                                                "stage-sort-name",
                                                t,
                                                "名称",
                                                self.vault_sort == VaultSort::Name,
                                                cx.listener(|this, _, _, cx| {
                                                    this.vault_sort = VaultSort::Name;
                                                    cx.notify();
                                                }),
                                            )),
                                    ),
                            )
                            // Band 3: Tactile Stage Grid (Media Mats + Real-Tint Note Cards)
                            .child(if filtered.is_empty() {
                                studio_card(t)
                                    .py(t.sp(48.0))
                                    .px(t.sp(24.0))
                                    .items_center()
                                    .justify_center()
                                    .gap(t.sp(8.0))
                                    .child(
                                        svg()
                                            .path(if has_query {
                                                "search.svg"
                                            } else {
                                                "library.svg"
                                            })
                                            .size(t.sp(24.0))
                                            .text_color(rgb(t.text_muted)),
                                    )
                                    .child(
                                        div()
                                            .text_size(t.fs(14.0))
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .text_color(rgb(t.text_secondary))
                                            .child(if has_query {
                                                "未找到匹配项"
                                            } else {
                                                "暂无暂存内容"
                                            }),
                                    )
                                    .when(!has_query, |card| {
                                        card.child(
                                            div()
                                                .pt(t.sp(4.0))
                                                .flex()
                                                .flex_wrap()
                                                .items_center()
                                                .justify_center()
                                                .gap(t.sp(12.0))
                                                .child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .gap(t.sp(4.0))
                                                        .child(keycap(t, "S"))
                                                        .child(
                                                            div()
                                                                .text_size(t.fs(12.0))
                                                                .text_color(rgb(t.text_muted))
                                                                .child("截图"),
                                                        ),
                                                )
                                                .child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .gap(t.sp(4.0))
                                                        .child(keycap(t, "N"))
                                                        .child(
                                                            div()
                                                                .text_size(t.fs(12.0))
                                                                .text_color(rgb(t.text_muted))
                                                                .child("便贴"),
                                                        ),
                                                )
                                                .child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .gap(t.sp(4.0))
                                                        .child(keycap(t, "P"))
                                                        .child(
                                                            div()
                                                                .text_size(t.fs(12.0))
                                                                .text_color(rgb(t.text_muted))
                                                                .child("贴剪贴板"),
                                                        ),
                                                ),
                                        )
                                    })
                                    .into_any_element()
                            } else {
                                let mut rows = Vec::new();
                                for (row_idx, chunk) in filtered.chunks(cols).enumerate() {
                                    let pad = cols.saturating_sub(chunk.len());
                                    let mut row = div().w_full().flex().flex_row().gap(t.sp(12.0));
                                    for (col_idx, entry) in chunk.iter().enumerate() {
                                        let card_idx = row_idx * cols + col_idx;
                                        let selected = selected_entry
                                            .as_ref()
                                            .is_some_and(|s| s.selection() == entry.selection());
                                        match entry {
                                            VaultEntry::Media(item) => {
                                                let thumb =
                                                    self.thumbnails.get(&item.path).cloned();
                                                row = row.child(self.render_stage_media_card(
                                                    card_idx,
                                                    item.clone(),
                                                    thumb,
                                                    selected,
                                                    cx,
                                                ));
                                            }
                                            VaultEntry::Note(note) => {
                                                row = row.child(self.render_stage_note_card(
                                                    card_idx,
                                                    note.clone(),
                                                    selected,
                                                    cx,
                                                ));
                                            }
                                        }
                                    }
                                    for _ in 0..pad {
                                        row = row.child(div().flex_1().min_w_0());
                                    }
                                    rows.push(row);
                                }
                                div()
                                    .w_full()
                                    .flex()
                                    .flex_col()
                                    .gap(t.sp(12.0))
                                    .children(rows)
                                    .into_any_element()
                            }),
                    ),
            )
            // Right: Scrollable Contextual Inspector
            .child(self.render_vault_inspector(vp_w, selected_entry.as_ref(), cx))
    }
}
