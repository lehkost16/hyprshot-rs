use super::*;

impl HubView {
    pub(super) fn render_overview(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = &self.theme;
        let recording = self.status.recording_active;
        let longshot = self.status.longshot_active;
        let timer_secs = self.config.self_timer_seconds;
        let total_recent = self.status.recent_items.len();

        let capture_label = if timer_secs == 0 {
            "截屏".to_string()
        } else {
            format!("{timer_secs}s 截屏")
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
        let preview: Vec<(usize, HubRecentItem)> = self
            .status
            .recent_items
            .iter()
            .take(preview_limit)
            .cloned()
            .enumerate()
            .collect();
        let preview_rows: Vec<Vec<(usize, HubRecentItem)>> =
            preview.chunks(cols).map(|chunk| chunk.to_vec()).collect();

        let primary_hover = t.primary_pill_hover_bg();
        let primary_active = rgb(theme::mix_rgb(t.accent, 0x000000, 0.18));
        let primary_keycap_bg = theme::with_alpha(t.accent_fg, 0.16);
        let primary_keycap_border = theme::with_alpha(t.accent_fg, 0.24);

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
            .gap(px(24.0))
            // Band 1: Unified 4-Trigger Action Strip + Quiet Delay Row
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    // Row 1: 4 Direct 1-Click Triggers with aligned viewfinder keycaps
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(12.0))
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
                                            .child("A"),
                                    ),
                            )
                            .child(direct_action_tile(
                                "quick-record",
                                t,
                                if recording { "停止录屏" } else { "录屏" },
                                if recording {
                                    "stop.svg"
                                } else {
                                    "capture-record.svg"
                                },
                                "R",
                                if recording {
                                    Some(PillTone::Danger)
                                } else {
                                    None
                                },
                                cx.listener(|this, _, window, cx| {
                                    this.dispatch_action(HubAction::Record, window, cx);
                                }),
                            ))
                            .child(direct_action_tile(
                                "quick-longshot",
                                t,
                                if longshot {
                                    "停止长图"
                                } else {
                                    "长截图"
                                },
                                if longshot {
                                    "stop.svg"
                                } else {
                                    "capture-longshot.svg"
                                },
                                "L",
                                if longshot {
                                    Some(PillTone::Primary)
                                } else {
                                    None
                                },
                                cx.listener(|this, _, window, cx| {
                                    this.dispatch_action(HubAction::Longshot, window, cx);
                                }),
                            ))
                            .child(direct_action_tile(
                                "quick-pin",
                                t,
                                "贴图",
                                "sticky.svg",
                                "P",
                                None,
                                cx.listener(|this, _, window, cx| {
                                    this.dispatch_action(HubAction::PinClipboard, window, cx);
                                }),
                            )),
                    )
                    // Row 2: Compact 1-click utility shortcuts (left) + self-timer (right)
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
                                    .child(quick_utility_chip(
                                        "quick-note",
                                        t,
                                        "便贴",
                                        "table.svg",
                                        "N",
                                        cx.listener(|this, _, window, cx| {
                                            this.dispatch_action(HubAction::StickyNote, window, cx);
                                        }),
                                    ))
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
                                    ))
                                    .child(quick_utility_chip(
                                        "quick-open-edit",
                                        t,
                                        "标注图片",
                                        "folder-open.svg",
                                        "O",
                                        cx.listener(|this, _, _, cx| {
                                            this.pick_and_edit_image(cx);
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
                                                                    "已设为即刻截屏"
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
            // Band 2: Spacious Recent Captures Grid with 1-Click Actions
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
                                    .child(section_label(t, "最近"))
                                    .when(total_recent > 0, |row| {
                                        row.child(
                                            div()
                                                .text_size(t.fs(12.0))
                                                .text_color(rgb(t.text_muted))
                                                .child(total_recent.to_string()),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .id("overview-all-gallery")
                                    .text_size(t.fs(13.0))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(rgb(t.accent))
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.navigate(Route::Gallery, cx);
                                    }))
                                    .child("全部画廊"),
                            ),
                    )
                    .child(if preview.is_empty() {
                        surface_card(t)
                            .py(px(48.0))
                            .gap(px(8.0))
                            .items_center()
                            .justify_center()
                            .child(
                                svg()
                                    .path("capture-area.svg")
                                    .size(t.sp(24.0))
                                    .text_color(rgb(t.text_muted)),
                            )
                            .child(
                                div()
                                    .text_size(t.fs(13.0))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(rgb(t.text_secondary))
                                    .child("画面尚空"),
                            )
                            .child(
                                div()
                                    .text_size(t.fs(12.0))
                                    .text_color(rgb(t.text_muted))
                                    .child("按 A 取景截屏 · R 录制动态 · L 拼接长图"),
                            )
                            .into_any_element()
                    } else {
                        let mut rendered_rows = Vec::with_capacity(preview_rows.len());
                        for row_items in preview_rows {
                            let pad = cols.saturating_sub(row_items.len());
                            let mut row = div().w_full().flex().flex_row().gap(px(16.0));
                            for (idx, item) in row_items {
                                row = row.child(self.render_overview_thumb_card(idx, item, cx));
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

    pub(super) fn render_overview_thumb_card(
        &self,
        idx: usize,
        item: HubRecentItem,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = &self.theme;
        let thumb = self.thumbnails.get(&item.path).cloned();
        let has_thumb = thumb.is_some();
        let p_sel = item.path.clone();
        let p_drag = item.path.clone();
        let p_copy = item.path.clone();
        let p_pin = item.path.clone();
        let p_edit = item.path.clone();
        let p_vcopy = item.path.clone();
        let p_vopen = item.path.clone();
        let kind = item.kind;
        let ext = item
            .path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("FILE")
            .to_ascii_uppercase();
        let show_format_tag = ext != "PNG";
        let meta = format!("{} · {}", item.size_label, item.age_label);
        let hover_border = t.hairline_strong();
        let drag_hover = t.ctl_hover();

        // Nested radii: 12px outer card, 4px inset, 8px inner thumbnail well.
        div()
            .flex_1()
            .min_w_0()
            .p(px(4.0))
            .rounded(px(12.0))
            .bg(rgb(t.bg_surface))
            .border_1()
            .border_color(t.hairline())
            .shadow(t.card_shadows())
            .hover(move |s| s.border_color(hover_border))
            .flex()
            .flex_col()
            .child(
                div()
                    .id(("overview-thumb", idx))
                    .relative()
                    .w_full()
                    .h(t.sp(132.0))
                    .rounded(px(8.0))
                    .overflow_hidden()
                    .bg(t.thumb_well())
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.select_recent_item(&p_sel, cx);
                        this.navigate(Route::Gallery, cx);
                    }))
                    .child(if let Some(render_img) = thumb {
                        img(render_img)
                            .size_full()
                            .object_fit(ObjectFit::Contain)
                            .into_any_element()
                    } else if kind == RecentKind::Video {
                        svg()
                            .path("play.svg")
                            .size(t.sp(24.0))
                            .text_color(rgb(t.text_muted))
                            .into_any_element()
                    } else {
                        svg()
                            .path("library.svg")
                            .size(t.sp(24.0))
                            .text_color(rgb(t.text_muted))
                            .into_any_element()
                    })
                    .when(kind == RecentKind::Video && has_thumb, |cell| {
                        cell.child(
                            div()
                                .absolute()
                                .size(t.sp(28.0))
                                .rounded_full()
                                .bg(rgba(0x111114B8))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(
                                    svg()
                                        .path("play.svg")
                                        .size(t.sp(12.0))
                                        .text_color(rgb(0xFFFFFF)),
                                ),
                        )
                    })
                    .when(show_format_tag, |cell| {
                        cell.child(
                            div()
                                .absolute()
                                .top(px(6.0))
                                .left(px(6.0))
                                .h(t.sp(20.0))
                                .px(t.sp(6.0))
                                .rounded(px(5.0))
                                .bg(t.float_surface())
                                .border_1()
                                .border_color(t.hairline())
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(t.fs(10.0))
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(rgb(t.text_secondary))
                                .child(ext),
                        )
                    })
                    .child(
                        div()
                            .absolute()
                            .top(px(6.0))
                            .right(px(6.0))
                            .size(t.sp(24.0))
                            .rounded(px(6.0))
                            .bg(t.float_surface())
                            .border_1()
                            .border_color(t.hairline())
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_grab()
                            .hover(move |s| s.bg(drag_hover))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.drag_recent_file(&p_drag, window, cx);
                                }),
                            )
                            .child(
                                svg()
                                    .path("drag-file.svg")
                                    .size(t.sp(14.0))
                                    .text_color(rgb(t.text_secondary)),
                            ),
                    ),
            )
            .child(
                div()
                    .px(px(8.0))
                    .pt(px(8.0))
                    .pb(px(4.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_size(t.fs(12.0))
                            .text_color(rgb(t.text_muted))
                            .child(meta),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap(px(2.0))
                            .when(kind == RecentKind::Image, |bar| {
                                bar.child(overview_card_icon_btn(
                                    ("ov-copy", idx),
                                    t,
                                    "edit-copy.svg",
                                    cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.copy_recent_image(&p_copy, cx);
                                    }),
                                ))
                                .child(overview_card_icon_btn(
                                    ("ov-pin", idx),
                                    t,
                                    "sticky.svg",
                                    cx.listener(move |this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.dispatch_action(
                                            HubAction::PinFile(p_pin.clone()),
                                            window,
                                            cx,
                                        );
                                    }),
                                ))
                                .child(overview_card_icon_btn(
                                    ("ov-edit", idx),
                                    t,
                                    "capture-annotate.svg",
                                    cx.listener(move |this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.dispatch_action(
                                            HubAction::EditFile(p_edit.clone()),
                                            window,
                                            cx,
                                        );
                                    }),
                                ))
                            })
                            .when(kind == RecentKind::Video, |bar| {
                                bar.child(overview_card_icon_btn(
                                    ("ov-vcopy", idx),
                                    t,
                                    "edit-copy.svg",
                                    cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.copy_recent_file_uri(&p_vcopy, cx);
                                    }),
                                ))
                                .child(overview_card_icon_btn(
                                    ("ov-open", idx),
                                    t,
                                    "open-external.svg",
                                    cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        (this.on_open_path)(&p_vopen);
                                    }),
                                ))
                            }),
                    ),
            )
    }

    // -------------------------------------------------------------------------
    // View 2: Gallery (Master-Detail + Search/Sort + Cross-Tool Coupling)
    // -------------------------------------------------------------------------
}
