use super::*;

impl HubView {
    pub(super) fn render_gallery(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = &self.theme;
        let total = self.status.recent_items.len();
        let img_count = self
            .status
            .recent_items
            .iter()
            .filter(|i| i.kind == RecentKind::Image)
            .count();
        let vid_count = total.saturating_sub(img_count);
        let filtered = self.filtered_recent_items(cx);
        let search_focused = self
            .gallery_search_input
            .read(cx)
            .focus_handle
            .is_focused(window);
        let has_query = !self.gallery_search_input.read(cx).content.is_empty();

        let vp_w = f32::from(window.viewport_size().width);
        let s = t.ui_scale();
        let cols = if vp_w >= 1320.0 * s {
            4
        } else if vp_w >= 860.0 * s {
            3
        } else {
            2
        };

        let selected_item = self
            .selected_recent
            .as_ref()
            .and_then(|sel| filtered.iter().find(|item| &item.path == sel).cloned())
            .or_else(|| filtered.first().cloned());

        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_row()
            .child(
                div()
                    .id("gallery-scroll")
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.main_scroll)
                    .p(px(20.0))
                    .flex()
                    .flex_col()
                    .gap(px(16.0))
                    // Search + Open row
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child({
                                let search_ed = self.gallery_search_input.clone();
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .h(t.sp(34.0))
                                    .px(t.sp(10.0))
                                    .rounded(px(9.0))
                                    .bg(t.ctl_fill())
                                    .border_1()
                                    .border_color(if search_focused {
                                        rgb(t.accent).into()
                                    } else {
                                        t.hairline()
                                    })
                                    .flex()
                                    .items_center()
                                    .gap(px(7.0))
                                    .cursor_text()
                                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                                        search_ed.update(cx, |ed, cx| {
                                            ed.focus_handle.focus(window);
                                            cx.notify();
                                        });
                                        window.prevent_default();
                                        cx.stop_propagation();
                                    })
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .child(self.gallery_search_input.clone()),
                                    )
                                    .when(has_query, |row| {
                                        let hover_bg = t.ctl_hover();
                                        row.child(
                                            div()
                                                .size(t.sp(20.0))
                                                .rounded(px(5.0))
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .cursor_pointer()
                                                .hover(move |s| s.bg(hover_bg))
                                                .on_mouse_down(
                                                    MouseButton::Left,
                                                    cx.listener(|this, _, _, cx| {
                                                        cx.stop_propagation();
                                                        this.gallery_search_input
                                                            .update(cx, |ed, _| ed.reset(""));
                                                        cx.notify();
                                                    }),
                                                )
                                                .child(
                                                    svg()
                                                        .path("close.svg")
                                                        .size(t.sp(12.0))
                                                        .text_color(rgb(t.text_muted)),
                                                ),
                                        )
                                    })
                            })
                            .child(small_pill_btn(
                                t,
                                "打开图片",
                                false,
                                cx.listener(|this, _, _, cx| {
                                    this.pick_and_edit_image(cx);
                                }),
                            )),
                    )
                    // Filter + Sort segmented troughs
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                segmented_trough(t)
                                    .child(segmented_pill(
                                        "gallery-filter-all",
                                        t,
                                        format!("全部 {total}"),
                                        self.history_filter == HistoryFilter::All,
                                        cx.listener(|this, _, _, cx| {
                                            this.history_filter = HistoryFilter::All;
                                            cx.notify();
                                        }),
                                    ))
                                    .child(segmented_pill(
                                        "gallery-filter-img",
                                        t,
                                        format!("图片 {img_count}"),
                                        self.history_filter == HistoryFilter::Images,
                                        cx.listener(|this, _, _, cx| {
                                            this.history_filter = HistoryFilter::Images;
                                            cx.notify();
                                        }),
                                    ))
                                    .child(segmented_pill(
                                        "gallery-filter-vid",
                                        t,
                                        format!("视频 {vid_count}"),
                                        self.history_filter == HistoryFilter::Videos,
                                        cx.listener(|this, _, _, cx| {
                                            this.history_filter = HistoryFilter::Videos;
                                            cx.notify();
                                        }),
                                    )),
                            )
                            .child(
                                segmented_trough(t)
                                    .child(segmented_pill(
                                        "gallery-sort-newest",
                                        t,
                                        "最新",
                                        self.history_sort == GallerySort::Newest,
                                        cx.listener(|this, _, _, cx| {
                                            this.history_sort = GallerySort::Newest;
                                            cx.notify();
                                        }),
                                    ))
                                    .child(segmented_pill(
                                        "gallery-sort-largest",
                                        t,
                                        "最大",
                                        self.history_sort == GallerySort::Largest,
                                        cx.listener(|this, _, _, cx| {
                                            this.history_sort = GallerySort::Largest;
                                            cx.notify();
                                        }),
                                    ))
                                    .child(segmented_pill(
                                        "gallery-sort-name",
                                        t,
                                        "名称",
                                        self.history_sort == GallerySort::Name,
                                        cx.listener(|this, _, _, cx| {
                                            this.history_sort = GallerySort::Name;
                                            cx.notify();
                                        }),
                                    )),
                            ),
                    )
                    .child(if filtered.is_empty() {
                        studio_card(t)
                            .py(px(56.0))
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                svg()
                                    .path("library.svg")
                                    .size(t.sp(42.0))
                                    .text_color(rgb(t.text_muted)),
                            )
                            .child(div().text_sm().text_color(rgb(t.text_muted)).child(
                                if has_query {
                                    "未找到匹配的媒体文件"
                                } else {
                                    "暂无截图或录屏文件"
                                },
                            ))
                            .into_any_element()
                    } else {
                        let mut rows = Vec::new();
                        for chunk in filtered.chunks(cols) {
                            let pad = cols.saturating_sub(chunk.len());
                            let mut row = div().w_full().flex().flex_row().gap(px(10.0));
                            for item in chunk {
                                let thumb = self.thumbnails.get(&item.path).cloned();
                                let is_selected =
                                    selected_item.as_ref().is_some_and(|s| s.path == item.path);
                                row = row.child(self.render_gallery_card(
                                    item.clone(),
                                    thumb,
                                    is_selected,
                                    cx,
                                ));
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
                            .gap(px(10.0))
                            .children(rows)
                            .into_any_element()
                    }),
            )
            .child(self.render_gallery_inspector(vp_w, selected_item.as_ref(), cx))
    }

    pub(super) fn render_gallery_card(
        &self,
        item: HubRecentItem,
        thumb: Option<Arc<RenderImage>>,
        is_selected: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = &self.theme;
        let has_thumb = thumb.is_some();
        let path_select = item.path.clone();
        let path_open = item.path.clone();
        let path_drag = item.path.clone();
        let kind = item.kind;
        let ext_label = item
            .path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("FILE")
            .to_ascii_uppercase();
        let meta = format!("{ext_label} · {} · {}", item.size_label, item.age_label);
        let hover_border = if is_selected {
            rgb(t.accent).into()
        } else {
            t.hairline_strong()
        };
        let drag_hover = t.ctl_hover();

        div()
            .flex_1()
            .min_w_0()
            .p(px(4.0))
            .rounded(px(12.0))
            .bg(rgb(t.bg_surface))
            .border_1()
            .border_color(if is_selected {
                rgb(t.accent).into()
            } else {
                t.hairline()
            })
            .shadow(t.card_shadows())
            .cursor_pointer()
            .hover(move |s| s.border_color(hover_border))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                    if ev.click_count >= 2 {
                        match kind {
                            RecentKind::Image => {
                                this.dispatch_action(
                                    HubAction::EditFile(path_open.clone()),
                                    window,
                                    cx,
                                );
                            }
                            RecentKind::Video => (this.on_open_path)(&path_open),
                        }
                    } else {
                        this.select_recent_item(&path_select, cx);
                    }
                }),
            )
            .flex()
            .flex_col()
            .child(
                div()
                    .relative()
                    .w_full()
                    .h(t.sp(132.0))
                    .rounded(px(8.0))
                    .overflow_hidden()
                    .bg(t.thumb_well())
                    .flex()
                    .items_center()
                    .justify_center()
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
                                    this.drag_recent_file(&path_drag, window, cx);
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
                    .py(px(8.0))
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        div()
                            .text_size(t.fs(13.0))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(rgb(if is_selected {
                                t.accent
                            } else {
                                t.text_primary
                            }))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .child(truncate_str(&item.name, 18)),
                    )
                    .child(
                        div()
                            .text_size(t.fs(12.0))
                            .text_color(rgb(t.text_muted))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .child(meta),
                    ),
            )
    }

    pub(super) fn render_gallery_inspector(
        &self,
        viewport_w: f32,
        selected: Option<&HubRecentItem>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = &self.theme;
        let s = t.ui_scale();
        let panel_w = ((if viewport_w < 860.0 * s { 264.0 } else { 288.0 }) * s)
            .min(360.0)
            .round();
        let container = div()
            .w(px(panel_w))
            .flex_shrink_0()
            .h_full()
            .bg(rgb(t.bg_sidebar))
            .border_l_1()
            .border_color(t.hairline())
            .p(px(14.0))
            .flex()
            .flex_col()
            .gap(px(11.0));

        let Some(item) = selected else {
            return container
                .items_center()
                .justify_center()
                .child(
                    svg()
                        .path("library.svg")
                        .size(t.sp(40.0))
                        .text_color(rgb(t.text_muted)),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(rgb(t.text_muted))
                        .child("点选左侧卡片查看操作"),
                )
                .into_any_element();
        };

        let preview = self
            .previews
            .get(&item.path)
            .cloned()
            .or_else(|| self.thumbnails.get(&item.path).cloned());
        let kind = item.kind;
        let ext = item
            .path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("FILE")
            .to_ascii_uppercase();
        let confirm_del = self.pending_delete.as_ref() == Some(&item.path);
        let dir_path = item
            .path
            .parent()
            .map(PathBuf::from)
            .unwrap_or_else(|| item.path.clone());
        let ocr_available = self.status.ocr_available;

        let p_preview = item.path.clone();
        let p_edit = item.path.clone();
        let p_pin = item.path.clone();
        let p_copy = item.path.clone();
        let p_copy_uri_img = item.path.clone();
        let p_drag_img = item.path.clone();
        let p_copy_uri_vid = item.path.clone();
        let p_drag_vid = item.path.clone();
        let p_ocr = item.path.clone();
        let p_qr = item.path.clone();
        let p_play = item.path.clone();
        let p_del = item.path.clone();

        container
            .child(
                div()
                    .w_full()
                    .h(t.sp(176.0))
                    .rounded(px(10.0))
                    .bg(t.thumb_well())
                    .border_1()
                    .border_color(t.hairline())
                    .overflow_hidden()
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, window, cx| match kind {
                            RecentKind::Image => {
                                this.dispatch_action(
                                    HubAction::EditFile(p_preview.clone()),
                                    window,
                                    cx,
                                );
                            }
                            RecentKind::Video => (this.on_open_path)(&p_preview),
                        }),
                    )
                    .child(if let Some(render_img) = preview {
                        img(render_img)
                            .id(("inspector-preview", stable_path_hash(&item.path)))
                            .size_full()
                            .object_fit(ObjectFit::Contain)
                            .into_any_element()
                    } else if kind == RecentKind::Video {
                        svg()
                            .path("play.svg")
                            .size(t.sp(28.0))
                            .text_color(rgb(t.danger))
                            .into_any_element()
                    } else {
                        svg()
                            .path("library.svg")
                            .size(t.sp(28.0))
                            .text_color(rgb(t.text_muted))
                            .into_any_element()
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(3.0))
                    .child(
                        div()
                            .text_sm()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(rgb(t.text_primary))
                            .child(truncate_str(&item.name, 24)),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(t.text_muted))
                            .child(format!("{ext} · {} · {}", item.size_label, item.age_label)),
                    ),
            )
            .child(divider(t))
            // Tier 1: Primary Focal Actions + Tier 2: Compact Quick Workflow Strip
            .when(kind == RecentKind::Image, |col| {
                col.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(12.0))
                        .child(
                            div()
                                .flex()
                                .gap(px(7.0))
                                .child(
                                    studio_pill_button(
                                        "ins-img-edit",
                                        t,
                                        "标注编辑",
                                        Some("capture-annotate.svg"),
                                        PillTone::Primary,
                                        cx.listener(move |this, _, window, cx| {
                                            this.dispatch_action(
                                                HubAction::EditFile(p_edit.clone()),
                                                window,
                                                cx,
                                            );
                                        }),
                                    )
                                    .flex_1(),
                                )
                                .child(
                                    studio_pill_button(
                                        "ins-img-copy",
                                        t,
                                        "复制",
                                        Some("edit-copy.svg"),
                                        PillTone::Secondary,
                                        cx.listener(move |this, _, _, cx| {
                                            this.copy_recent_image(&p_copy, cx);
                                        }),
                                    )
                                    .px(t.sp(12.0)),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(6.0))
                                .child(inspector_section_label(t, "快捷流转"))
                                .child(
                                    div()
                                        .flex()
                                        .gap(px(6.0))
                                        .child(gallery_quick_chip(
                                            "ins-img-pin",
                                            t,
                                            "贴图",
                                            "sticky.svg",
                                            cx.listener(move |this, _, window, cx| {
                                                this.dispatch_action(
                                                    HubAction::PinFile(p_pin.clone()),
                                                    window,
                                                    cx,
                                                );
                                            }),
                                        ))
                                        .when(ocr_available, |r| {
                                            r.child(gallery_quick_chip(
                                                "ins-img-ocr",
                                                t,
                                                "提字",
                                                "ocr.svg",
                                                cx.listener(move |this, _, _, cx| {
                                                    this.start_in_app_ocr_path(&p_ocr, cx);
                                                }),
                                            ))
                                        })
                                        .child(gallery_quick_chip(
                                            "ins-img-qr",
                                            t,
                                            "扫码",
                                            "scan-qr.svg",
                                            cx.listener(move |this, _, _, cx| {
                                                this.scan_qr_from_file(&p_qr, cx);
                                            }),
                                        ))
                                        .child(gallery_drag_chip(
                                            t,
                                            "拖出",
                                            "drag-file.svg",
                                            cx.listener(move |this, _, window, cx| {
                                                this.drag_recent_file(&p_drag_img, window, cx);
                                            }),
                                        )),
                                ),
                        ),
                )
            })
            .when(kind == RecentKind::Video, |col| {
                col.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(10.0))
                        .child(
                            studio_pill_button(
                                "ins-vid-play",
                                t,
                                "播放视频",
                                Some("play.svg"),
                                PillTone::Primary,
                                cx.listener(move |this, _, _, _| {
                                    (this.on_open_path)(&p_play);
                                }),
                            )
                            .w_full(),
                        )
                        .child(div().flex().gap(px(6.0)).child(gallery_drag_chip(
                            t,
                            "拖出文件",
                            "drag-file.svg",
                            cx.listener(move |this, _, window, cx| {
                                this.drag_recent_file(&p_drag_vid, window, cx);
                            }),
                        ))),
                )
            })
            .child(div().flex_1())
            // Tier 3: Quiet File Utilities & Two-Step Safe Delete
            .child(divider(t))
            .child({
                let p_uri = if kind == RecentKind::Image {
                    p_copy_uri_img
                } else {
                    p_copy_uri_vid
                };
                let hover_bg = t.ctl_hover();
                let press_bg = t.ctl_active();
                let del_hover = theme::with_alpha(t.danger, if t.is_dark { 0.18 } else { 0.10 });
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(4.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .id("ins-copy-uri")
                                    .h(t.sp(28.0))
                                    .px(t.sp(8.0))
                                    .rounded(px(7.0))
                                    .flex()
                                    .items_center()
                                    .gap(px(4.0))
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(hover_bg))
                                    .active(move |s| s.bg(press_bg))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.copy_recent_file_uri(&p_uri, cx);
                                    }))
                                    .child(
                                        svg()
                                            .path("combine.svg")
                                            .size(t.sp(13.0))
                                            .text_color(rgb(t.text_muted)),
                                    )
                                    .child(
                                        div()
                                            .whitespace_nowrap()
                                            .text_xs()
                                            .text_color(rgb(t.text_secondary))
                                            .child("复制文件"),
                                    ),
                            )
                            .child(
                                div()
                                    .id("ins-open-dir")
                                    .h(t.sp(28.0))
                                    .px(t.sp(8.0))
                                    .rounded(px(7.0))
                                    .flex()
                                    .items_center()
                                    .gap(px(4.0))
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(hover_bg))
                                    .active(move |s| s.bg(press_bg))
                                    .on_click(cx.listener(move |this, _, _, _| {
                                        (this.on_open_path)(&dir_path);
                                    }))
                                    .child(
                                        svg()
                                            .path("folder-open.svg")
                                            .size(t.sp(13.0))
                                            .text_color(rgb(t.text_muted)),
                                    )
                                    .child(
                                        div()
                                            .whitespace_nowrap()
                                            .text_xs()
                                            .text_color(rgb(t.text_secondary))
                                            .child("目录"),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .id("ins-delete-file")
                            .h(t.sp(28.0))
                            .px(t.sp(8.0))
                            .rounded(px(7.0))
                            .bg(if confirm_del {
                                rgb(t.danger_bg)
                            } else {
                                rgba(0x00000000)
                            })
                            .when(confirm_del, |d| {
                                d.border_1().border_color(rgb(t.danger_border))
                            })
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .cursor_pointer()
                            .hover(move |s| s.bg(del_hover))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.delete_recent_item(&p_del, cx);
                            }))
                            .child(
                                svg().path("trash.svg").size(t.sp(13.5)).text_color(rgb(
                                    if confirm_del { t.danger } else { t.text_muted },
                                )),
                            )
                            .when(confirm_del, |d| {
                                d.child(
                                    div()
                                        .whitespace_nowrap()
                                        .text_xs()
                                        .font_weight(gpui::FontWeight::MEDIUM)
                                        .text_color(rgb(t.danger))
                                        .child("确认删除"),
                                )
                            }),
                    )
            })
            .into_any_element()
    }

    // -------------------------------------------------------------------------
    // View 3: OCR & Translation (Tight Workbench)
    // -------------------------------------------------------------------------
}
