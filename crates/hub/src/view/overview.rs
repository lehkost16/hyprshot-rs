use super::vault::CardModeView;
use super::*;

fn stage_action_tile(
    id: &'static str,
    t: &StudioTheme,
    label: &'static str,
    icon: &'static str,
    hotkey: &'static str,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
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
        .on_click(on_click)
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
}

impl HubView {
    pub(super) fn render_overview(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = &self.theme;
        let recording = self.status.recording_active;
        let longshot = self.status.longshot_active;
        let voice_active = self.status.voice_active;
        let timer_secs = self.config.self_timer_seconds;
        let catalog = self.unified_stage_catalog();
        let total_stage = catalog.len();

        let capture_label = if timer_secs == 0 {
            "智能截图".to_string()
        } else {
            format!("{timer_secs}s 截图")
        };

        let vp_w = f32::from(window.viewport_size().width);
        let vp_h = f32::from(window.viewport_size().height);
        let s = t.ui_scale();
        let cols = if vp_w >= 1120.0 * s {
            4
        } else if vp_w >= 760.0 * s {
            3
        } else {
            2
        };
        let rows = if vp_h >= 680.0 * s { 3 } else { 2 };
        let preview_limit = cols * rows;
        let preview: Vec<(usize, slate_core::StageItem)> = catalog
            .items()
            .iter()
            .take(preview_limit)
            .cloned()
            .enumerate()
            .collect();
        let preview_rows: Vec<Vec<(usize, slate_core::StageItem)>> =
            preview.chunks(cols).map(|chunk| chunk.to_vec()).collect();

        let primary_hover = t.primary_pill_hover_bg();
        let primary_active = rgb(theme::mix_rgb(t.accent, 0x000000, 0.18));
        let primary_keycap_bg = theme::with_alpha(t.accent_fg, 0.16);
        let primary_keycap_border = theme::with_alpha(t.accent_fg, 0.24);
        let split_hover = t.ctl_hover();
        let split_active = t.ctl_active();
        let rec_fg = if recording { t.danger } else { t.text_primary };
        let ls_fg = if longshot { t.accent } else { t.text_primary };
        let rec_icon = if recording {
            t.danger
        } else {
            t.text_secondary
        };
        let ls_icon = if longshot { t.accent } else { t.text_secondary };

        let voice_chip = if voice_active {
            let active_bg = theme::with_alpha(t.danger, if t.is_dark { 0.22 } else { 0.12 });
            let active_hover = theme::with_alpha(t.danger, if t.is_dark { 0.30 } else { 0.18 });
            let active_border = theme::with_alpha(t.danger, 0.45);
            div()
                .id("quick-voice")
                .h(t.sp(28.0))
                .px(t.sp(9.0))
                .rounded(px(7.0))
                .bg(active_bg)
                .border_1()
                .border_color(active_border)
                .flex()
                .items_center()
                .gap(px(6.0))
                .cursor_pointer()
                .hover(move |s| s.bg(active_hover))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.dispatch_action(HubAction::VoiceNote, window, cx);
                }))
                .child(
                    svg()
                        .path("stop.svg")
                        .size(t.sp(12.5))
                        .text_color(rgb(t.danger)),
                )
                .child(
                    div()
                        .whitespace_nowrap()
                        .text_size(t.fs(12.0))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(rgb(t.danger))
                        .child("停止速记"),
                )
                .child(
                    div()
                        .text_size(t.fs(10.5))
                        .text_color(rgb(t.danger))
                        .child("V"),
                )
                .into_any_element()
        } else {
            quick_utility_chip(
                "quick-voice",
                t,
                "速记",
                "mic.svg",
                "V",
                cx.listener(|this, _, window, cx| {
                    this.dispatch_action(HubAction::VoiceNote, window, cx);
                }),
            )
            .into_any_element()
        };

        div()
            .id("overview-scroll")
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scroll()
            .track_scroll(&self.main_scroll)
            .p(px(24.0))
            .flex()
            .flex_col()
            .gap(px(22.0))
            // Band 1: Core Action Strip + Unified Offline Extension Row
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(12.0))
                            // 1. Primary CTA: Smart Capture (S)
                            .child(
                                div()
                                    .id("quick-capture")
                                    .flex_1()
                                    .min_w_0()
                                    .h(t.sp(40.0))
                                    .px(t.sp(12.0))
                                    .rounded(px(10.0))
                                    .bg(t.primary_pill_bg())
                                    .shadow(t.accent_cta_shadows())
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(8.0))
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(primary_hover))
                                    .active(move |s| s.bg(primary_active))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        let act = if timer_secs == 0 {
                                            HubAction::SmartCapture
                                        } else {
                                            HubAction::SmartCaptureDelayed(timer_secs)
                                        };
                                        this.dispatch_action(act, window, cx);
                                    }))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(8.0))
                                            .child(
                                                svg()
                                                    .path("capture-area.svg")
                                                    .size(t.sp(16.0))
                                                    .text_color(rgb(t.accent_fg)),
                                            )
                                            .child(
                                                div()
                                                    .whitespace_nowrap()
                                                    .text_size(t.fs(13.0))
                                                    .font_weight(gpui::FontWeight::MEDIUM)
                                                    .text_color(rgb(t.accent_fg))
                                                    .child(capture_label),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .h(t.sp(20.0))
                                            .px(t.sp(6.0))
                                            .rounded(px(5.0))
                                            .bg(primary_keycap_bg)
                                            .border_1()
                                            .border_color(primary_keycap_border)
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .text_size(t.fs(11.0))
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .text_color(rgb(t.accent_fg))
                                            .child("S"),
                                    ),
                            )
                            // 2. Working Sticky Note (N)
                            .child(stage_action_tile(
                                "quick-note",
                                t,
                                "工作便贴",
                                "table.svg",
                                "N",
                                cx.listener(|this, _, window, cx| {
                                    this.dispatch_action(HubAction::StickyNote, window, cx);
                                }),
                            ))
                            // 3. Pin Clipboard Card (P)
                            .child(stage_action_tile(
                                "quick-pin",
                                t,
                                "贴浮卡",
                                "sticky.svg",
                                "P",
                                cx.listener(|this, _, window, cx| {
                                    this.dispatch_action(HubAction::PinClipboard, window, cx);
                                }),
                            ))
                            // 4. Split Record / Longshot (R / L)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .h(t.sp(40.0))
                                    .rounded(px(8.0))
                                    .bg(rgb(t.bg_surface))
                                    .border_1()
                                    .border_color(t.hairline())
                                    .shadow(t.card_shadows())
                                    .overflow_hidden()
                                    .flex()
                                    .items_center()
                                    .child(
                                        div()
                                            .id("quick-record")
                                            .flex_1()
                                            .min_w_0()
                                            .h_full()
                                            .px(t.sp(10.0))
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap(px(4.0))
                                            .cursor_pointer()
                                            .hover(move |s| s.bg(split_hover))
                                            .active(move |s| s.bg(split_active))
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.dispatch_action(HubAction::Record, window, cx);
                                            }))
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(5.0))
                                                    .child(
                                                        svg()
                                                            .path(if recording {
                                                                "stop.svg"
                                                            } else {
                                                                "capture-record.svg"
                                                            })
                                                            .size(t.sp(14.5))
                                                            .text_color(rgb(rec_icon)),
                                                    )
                                                    .child(
                                                        div()
                                                            .whitespace_nowrap()
                                                            .text_size(t.fs(12.5))
                                                            .font_weight(gpui::FontWeight::MEDIUM)
                                                            .text_color(rgb(rec_fg))
                                                            .child(if recording {
                                                                "停止"
                                                            } else {
                                                                "录屏"
                                                            }),
                                                    ),
                                            )
                                            .child(keycap(t, "R")),
                                    )
                                    .child(div().w(px(1.0)).h(t.sp(20.0)).bg(t.hairline()))
                                    .child(
                                        div()
                                            .id("quick-longshot")
                                            .flex_1()
                                            .min_w_0()
                                            .h_full()
                                            .px(t.sp(10.0))
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap(px(4.0))
                                            .cursor_pointer()
                                            .hover(move |s| s.bg(split_hover))
                                            .active(move |s| s.bg(split_active))
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.dispatch_action(
                                                    HubAction::Longshot,
                                                    window,
                                                    cx,
                                                );
                                            }))
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(5.0))
                                                    .child(
                                                        svg()
                                                            .path(if longshot {
                                                                "stop.svg"
                                                            } else {
                                                                "capture-longshot.svg"
                                                            })
                                                            .size(t.sp(14.5))
                                                            .text_color(rgb(ls_icon)),
                                                    )
                                                    .child(
                                                        div()
                                                            .whitespace_nowrap()
                                                            .text_size(t.fs(12.5))
                                                            .font_weight(gpui::FontWeight::MEDIUM)
                                                            .text_color(rgb(ls_fg))
                                                            .child(if longshot {
                                                                "停止"
                                                            } else {
                                                                "长图"
                                                            }),
                                                    ),
                                            )
                                            .child(keycap(t, "L")),
                                    ),
                            ),
                    )
                    // Row 2: Unified extension chips (速记 / 识字 / 取色 / 扫码) + self-timer
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(voice_chip)
                                    .child(quick_utility_chip(
                                        "quick-ocr",
                                        t,
                                        "识字",
                                        "ocr.svg",
                                        "T",
                                        cx.listener(|this, _, window, cx| {
                                            this.dispatch_action(HubAction::Ocr, window, cx);
                                        }),
                                    ))
                                    .child(quick_utility_chip(
                                        "quick-color",
                                        t,
                                        "取色",
                                        "color-picker.svg",
                                        "C",
                                        cx.listener(|this, _, window, cx| {
                                            this.dispatch_action(
                                                HubAction::ColorPicker,
                                                window,
                                                cx,
                                            );
                                        }),
                                    ))
                                    .child(quick_utility_chip(
                                        "quick-scan",
                                        t,
                                        "扫码",
                                        "scan-qr.svg",
                                        "Q",
                                        cx.listener(|this, _, window, cx| {
                                            this.dispatch_action(HubAction::ScanQr, window, cx);
                                        }),
                                    )),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        svg()
                                            .path("timer.svg")
                                            .size(t.sp(13.0))
                                            .text_color(rgb(t.text_muted)),
                                    )
                                    .child(
                                        segmented_trough(t).children(
                                            [(0u32, "即刻"), (3, "3s"), (5, "5s"), (10, "10s")]
                                                .into_iter()
                                                .map(|(secs, lbl)| {
                                                    segmented_pill(
                                                        ("quick-timer", secs),
                                                        t,
                                                        lbl,
                                                        timer_secs == secs,
                                                        cx.listener(move |this, _, _, cx| {
                                                            this.config.self_timer_seconds = secs;
                                                            this.persist_change(
                                                                if secs == 0 {
                                                                    "已设为即刻截图"
                                                                } else {
                                                                    "已更新延时"
                                                                },
                                                                cx,
                                                            );
                                                        }),
                                                    )
                                                }),
                                        ),
                                    ),
                            ),
                    ),
            )
            // Band 2: Unified Recent Stage Feed (Media + Notes sorted by updated_at)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(section_label(t, "最近舞台"))
                                    .when(total_stage > 0, |row| {
                                        row.child(
                                            div()
                                                .text_size(t.fs(12.0))
                                                .text_color(rgb(t.text_muted))
                                                .child(total_stage.to_string()),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .id("overview-all-vault")
                                    .text_size(t.fs(13.0))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(rgb(t.accent))
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.navigate(Route::Vault, cx);
                                    }))
                                    .child("全部暂存库"),
                            ),
                    )
                    .child(if preview.is_empty() {
                        surface_card(t)
                            .py(px(44.0))
                            .gap(px(8.0))
                            .items_center()
                            .justify_center()
                            .child(
                                svg()
                                    .path("sticky.svg")
                                    .size(t.sp(24.0))
                                    .text_color(rgb(t.text_muted)),
                            )
                            .child(
                                div()
                                    .text_size(t.fs(13.0))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(rgb(t.text_secondary))
                                    .child("舞台尚空"),
                            )
                            .child(
                                div()
                                    .text_size(t.fs(12.0))
                                    .text_color(rgb(t.text_muted))
                                    .child(
                                        "按 S 智能截图 · N 工作便贴 · P 贴浮卡 · R 录屏 · L 长图 · V 速记",
                                    ),
                            )
                            .into_any_element()
                    } else {
                        let mut rendered_rows = Vec::with_capacity(preview_rows.len());
                        for row_items in preview_rows {
                            let pad = cols.saturating_sub(row_items.len());
                            let mut row = div().w_full().flex().flex_row().gap(px(16.0));
                            for (idx, item) in row_items {
                                row = row.child(self.render_stage_feed_card(idx, item, cx));
                            }
                            for _ in 0..pad {
                                row = row.child(div().flex_1().min_w_0());
                            }
                            rendered_rows.push(row);
                        }
                        div()
                            .w_full()
                            .flex()
                            .flex_col()
                            .gap(px(16.0))
                            .children(rendered_rows)
                            .into_any_element()
                    }),
            )
    }

    fn render_stage_feed_card(
        &self,
        idx: usize,
        item: slate_core::StageItem,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        match item.kind {
            slate_core::StageItemKind::Note => {
                if let Some(note) = self.sticky_notes.iter().find(|n| n.id == item.id).cloned() {
                    return self
                        .render_stage_note_card(note, CardModeView::StageFeed(idx), cx)
                        .into_any_element();
                }
            }
            slate_core::StageItemKind::Image | slate_core::StageItemKind::Video => {
                if let Some(path) = item.path.as_ref()
                    && let Some(recent) = self
                        .status
                        .recent_items
                        .iter()
                        .find(|r| &r.path == path)
                        .cloned()
                {
                    let thumb = self.thumbnails.get(&recent.path).cloned();
                    return self
                        .render_stage_media_card(recent, thumb, CardModeView::StageFeed(idx), cx)
                        .into_any_element();
                }
            }
            _ => {}
        }
        div().flex_1().min_w_0().into_any_element()
    }
}
