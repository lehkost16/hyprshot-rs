use super::*;

#[derive(Clone, Copy)]
pub(super) enum CardModeView {
    StageFeed(usize),
    Vault { selected: bool },
}

impl HubView {
    pub(super) fn render_vault(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = &self.theme;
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
            .child(
                div()
                    .id("vault-scroll")
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.main_scroll)
                    .p(px(20.0))
                    .flex()
                    .flex_col()
                    .gap(px(16.0))
                    // Single clean search bar (file open stays in sidebar; pin card stays in header)
                    .child({
                        let search_ed = self.gallery_search_input.clone();
                        div()
                            .w_full()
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
                    // Filter + Sort segmented troughs (All / Notes / Images / Videos)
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
                                        "vault-filter-all",
                                        t,
                                        format!("全部 {total}"),
                                        self.vault_filter == VaultFilter::All,
                                        cx.listener(|this, _, _, cx| {
                                            this.refresh_sticky_notes();
                                            this.vault_filter = VaultFilter::All;
                                            cx.notify();
                                        }),
                                    ))
                                    .child(segmented_pill(
                                        "vault-filter-fav",
                                        t,
                                        format!("收藏 {fav_count}"),
                                        self.vault_filter == VaultFilter::Favorites,
                                        cx.listener(|this, _, _, cx| {
                                            this.refresh_sticky_notes();
                                            this.vault_filter = VaultFilter::Favorites;
                                            cx.notify();
                                        }),
                                    ))
                                    .child(segmented_pill(
                                        "vault-filter-notes",
                                        t,
                                        format!("便贴 {note_count}"),
                                        self.vault_filter == VaultFilter::Notes,
                                        cx.listener(|this, _, _, cx| {
                                            this.refresh_sticky_notes();
                                            this.vault_filter = VaultFilter::Notes;
                                            cx.notify();
                                        }),
                                    ))
                                    .child(segmented_pill(
                                        "vault-filter-img",
                                        t,
                                        format!("图片 {img_count}"),
                                        self.vault_filter == VaultFilter::Images,
                                        cx.listener(|this, _, _, cx| {
                                            this.vault_filter = VaultFilter::Images;
                                            cx.notify();
                                        }),
                                    ))
                                    .child(segmented_pill(
                                        "vault-filter-vid",
                                        t,
                                        format!("视频 {vid_count}"),
                                        self.vault_filter == VaultFilter::Videos,
                                        cx.listener(|this, _, _, cx| {
                                            this.vault_filter = VaultFilter::Videos;
                                            cx.notify();
                                        }),
                                    )),
                            )
                            .child(
                                segmented_trough(t)
                                    .child(segmented_pill(
                                        "vault-sort-newest",
                                        t,
                                        "最新",
                                        self.vault_sort == VaultSort::Newest,
                                        cx.listener(|this, _, _, cx| {
                                            this.vault_sort = VaultSort::Newest;
                                            cx.notify();
                                        }),
                                    ))
                                    .child(segmented_pill(
                                        "vault-sort-largest",
                                        t,
                                        "大小",
                                        self.vault_sort == VaultSort::Largest,
                                        cx.listener(|this, _, _, cx| {
                                            this.vault_sort = VaultSort::Largest;
                                            cx.notify();
                                        }),
                                    ))
                                    .child(segmented_pill(
                                        "vault-sort-name",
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
                                    "未找到匹配的暂存项"
                                } else {
                                    "暂无便贴、截图或录屏记录"
                                },
                            ))
                            .into_any_element()
                    } else {
                        let mut rows = Vec::new();
                        for chunk in filtered.chunks(cols) {
                            let pad = cols.saturating_sub(chunk.len());
                            let mut row = div().w_full().flex().flex_row().gap(px(10.0));
                            for entry in chunk {
                                let selected = selected_entry
                                    .as_ref()
                                    .is_some_and(|s| s.selection() == entry.selection());
                                match entry {
                                    VaultEntry::Media(item) => {
                                        let thumb = self.thumbnails.get(&item.path).cloned();
                                        row = row.child(self.render_stage_media_card(
                                            item.clone(),
                                            thumb,
                                            CardModeView::Vault { selected },
                                            cx,
                                        ));
                                    }
                                    VaultEntry::Note(note) => {
                                        row = row.child(self.render_stage_note_card(
                                            note.clone(),
                                            CardModeView::Vault { selected },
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
                            .gap(px(10.0))
                            .children(rows)
                            .into_any_element()
                    }),
            )
            .child(self.render_vault_inspector(vp_w, selected_entry.as_ref(), cx))
    }

    /// Single note card renderer shared by Stage Home (`StageFeed`) and Vault (`Vault`).
    pub(super) fn render_stage_note_card(
        &self,
        note: slate_core::note_store::StickyNoteSummary,
        mode: CardModeView,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = &self.theme;
        let is_selected = matches!(mode, CardModeView::Vault { selected: true });
        let id_select = note.id.clone();
        let id_open_dbl = note.id.clone();
        let id_open_btn = note.id.clone();
        let id_fav = note.id.clone();
        let id_del = note.id.clone();
        let is_fav = self.favorites.is_note_favorited(&note.id);
        let confirm_del =
            self.pending_delete.as_ref() == Some(&VaultSelection::Note(note.id.clone()));
        let content_pin = note.content.clone();
        let content_copy = note.content.clone();
        let age = slate_core::format_relative_age_secs(note.updated_at);
        let hover_border = if is_selected {
            rgb(t.accent).into()
        } else {
            t.hairline_strong()
        };

        let mut card = div()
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
            .flex()
            .flex_col();

        if matches!(mode, CardModeView::Vault { .. }) {
            card = card.on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                    if ev.click_count >= 2 {
                        this.dispatch_action(
                            HubAction::StickyNoteTab(id_open_dbl.clone()),
                            window,
                            cx,
                        );
                    } else {
                        this.select_note_item(&id_select, cx);
                    }
                }),
            );
        }

        let body = div()
            .w_full()
            .h(t.sp(132.0))
            .p(px(12.0))
            .rounded(px(8.0))
            .bg(t.thumb_well())
            .overflow_hidden()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        div()
                            .px(px(5.0))
                            .py(px(1.5))
                            .rounded(px(5.0))
                            .bg(rgb(t.accent_bg))
                            .border_1()
                            .border_color(rgb(t.accent_border))
                            .text_size(t.fs(10.5))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(rgb(t.accent))
                            .child(note.format_tag),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_size(t.fs(12.0))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(rgb(t.text_primary))
                            .child(if matches!(mode, CardModeView::StageFeed(_)) {
                                note.title.clone()
                            } else {
                                "便贴".to_string()
                            }),
                    )
                    .when(is_fav, |row| {
                        row.child(
                            svg()
                                .path("star-filled.svg")
                                .size(t.sp(12.5))
                                .text_color(rgb(t.amber)),
                        )
                    }),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .text_size(t.fs(12.0))
                    .line_height(t.sp(18.0))
                    .text_color(rgb(t.text_secondary))
                    .child(note.preview),
            );

        let body_el = if let CardModeView::StageFeed(idx) = mode {
            let id_nav = note.id.clone();
            body.id(("overview-note", idx))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.select_note_item(&id_nav, cx);
                    this.navigate(Route::Vault, cx);
                }))
                .into_any_element()
        } else {
            body.into_any_element()
        };

        let footer = match mode {
            CardModeView::StageFeed(idx) => div()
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
                        .child(format!("便贴 · {age}")),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .gap(px(2.0))
                        .child(overview_card_icon_btn(
                            ("ov-ncopy", idx),
                            t,
                            "edit-copy.svg",
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                match slate_ui::clipboard::copy_text_to_clipboard(&content_copy) {
                                    Ok(()) => this.set_toast(
                                        ToastState::Success("已复制便贴内容".into()),
                                        true,
                                        cx,
                                    ),
                                    Err(err) => this.set_toast(
                                        ToastState::Error(format!("复制失败: {err}")),
                                        true,
                                        cx,
                                    ),
                                }
                            }),
                        ))
                        .child(overview_card_icon_btn(
                            ("ov-npin", idx),
                            t,
                            "sticky.svg",
                            cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.dispatch_action(
                                    HubAction::PinText(content_pin.clone()),
                                    window,
                                    cx,
                                );
                            }),
                        ))
                        .child(overview_card_icon_btn(
                            ("ov-nopen", idx),
                            t,
                            "open-external.svg",
                            cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.dispatch_action(
                                    HubAction::StickyNoteTab(id_open_btn.clone()),
                                    window,
                                    cx,
                                );
                            }),
                        ))
                        .child(overview_card_icon_btn(
                            ("ov-nfav", idx),
                            t,
                            if is_fav {
                                "star-filled.svg"
                            } else {
                                "star.svg"
                            },
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.toggle_note_favorite(&id_fav, cx);
                            }),
                        ))
                        .child({
                            let hover_bg =
                                theme::with_alpha(t.danger, if t.is_dark { 0.22 } else { 0.12 });
                            div()
                                .id(("ov-ndel", idx))
                                .size(t.sp(26.0))
                                .rounded(px(6.0))
                                .when(confirm_del, |d| d.bg(rgb(t.danger_bg)))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .hover(move |s| s.bg(hover_bg))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.delete_note_item(&id_del, cx);
                                }))
                                .child(svg().path("trash.svg").size(t.sp(13.5)).text_color(rgb(
                                    if confirm_del {
                                        t.danger
                                    } else {
                                        t.text_secondary
                                    },
                                )))
                        }),
                )
                .into_any_element(),
            CardModeView::Vault { .. } => div()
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
                        .child(truncate_str(&note.title, 18)),
                )
                .child(
                    div()
                        .text_size(t.fs(12.0))
                        .text_color(rgb(t.text_muted))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .child(format!("{} · {age}", note.format_tag)),
                )
                .into_any_element(),
        };

        card.child(body_el).child(footer)
    }

    /// Single media card renderer shared by Stage Home (`StageFeed`) and Vault (`Vault`).
    pub(super) fn render_stage_media_card(
        &self,
        item: HubRecentItem,
        thumb: Option<Arc<RenderImage>>,
        mode: CardModeView,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = &self.theme;
        let is_selected = matches!(mode, CardModeView::Vault { selected: true });
        let has_thumb = thumb.is_some();
        let path_select = item.path.clone();
        let path_open = item.path.clone();
        let path_drag = item.path.clone();
        let path_copy = item.path.clone();
        let path_pin = item.path.clone();
        let path_edit = item.path.clone();
        let path_vcopy = item.path.clone();
        let path_vopen = item.path.clone();
        let path_fav = item.path.clone();
        let path_del = item.path.clone();
        let is_fav = self.favorites.is_media_favorited(&item.path);
        let confirm_del =
            self.pending_delete.as_ref() == Some(&VaultSelection::Media(item.path.clone()));
        let kind = item.kind;
        let ext_label = item
            .path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("FILE")
            .to_ascii_uppercase();
        let show_format_tag = matches!(mode, CardModeView::StageFeed(_)) && ext_label != "PNG";
        let meta = match mode {
            CardModeView::StageFeed(_) => format!("{} · {}", item.size_label, item.age_label),
            CardModeView::Vault { .. } => {
                format!("{ext_label} · {} · {}", item.size_label, item.age_label)
            }
        };
        let hover_border = if is_selected {
            rgb(t.accent).into()
        } else {
            t.hairline_strong()
        };
        let drag_hover = t.ctl_hover();

        let mut card = div()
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
            .flex()
            .flex_col();

        if matches!(mode, CardModeView::Vault { .. }) {
            card = card.on_mouse_down(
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
                            RecentKind::Video => this.open_media_lightbox(&path_open, cx),
                        }
                    } else {
                        this.select_recent_item(&path_select, cx);
                    }
                }),
            );
        }

        let well = div()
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
                        .child(ext_label),
                )
            })
            .when(is_fav, |cell| {
                cell.child(
                    div()
                        .absolute()
                        .bottom(px(6.0))
                        .left(px(6.0))
                        .size(t.sp(22.0))
                        .rounded(px(6.0))
                        .bg(t.float_surface())
                        .border_1()
                        .border_color(t.hairline())
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            svg()
                                .path("star-filled.svg")
                                .size(t.sp(12.0))
                                .text_color(rgb(t.amber)),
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
            );

        let well_el = if let CardModeView::StageFeed(idx) = mode {
            let p_nav = item.path.clone();
            well.id(("overview-thumb", idx))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.select_recent_item(&p_nav, cx);
                    this.navigate(Route::Vault, cx);
                }))
                .into_any_element()
        } else {
            well.into_any_element()
        };

        let footer = match mode {
            CardModeView::StageFeed(idx) => div()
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
                                    this.copy_recent_image(&path_copy, cx);
                                }),
                            ))
                            .child(overview_card_icon_btn(
                                ("ov-pin", idx),
                                t,
                                "sticky.svg",
                                cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.dispatch_action(
                                        HubAction::PinFile(path_pin.clone()),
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
                                        HubAction::EditFile(path_edit.clone()),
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
                                    this.copy_recent_file_uri(&path_vcopy, cx);
                                }),
                            ))
                            .child(overview_card_icon_btn(
                                ("ov-open", idx),
                                t,
                                "play.svg",
                                cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.open_media_lightbox(&path_vopen, cx);
                                }),
                            ))
                        })
                        .child(overview_card_icon_btn(
                            ("ov-fav", idx),
                            t,
                            if is_fav {
                                "star-filled.svg"
                            } else {
                                "star.svg"
                            },
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.toggle_media_favorite(&path_fav, cx);
                            }),
                        ))
                        .child({
                            let hover_bg =
                                theme::with_alpha(t.danger, if t.is_dark { 0.22 } else { 0.12 });
                            div()
                                .id(("ov-del", idx))
                                .size(t.sp(26.0))
                                .rounded(px(6.0))
                                .when(confirm_del, |d| d.bg(rgb(t.danger_bg)))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .hover(move |s| s.bg(hover_bg))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.delete_recent_item(&path_del, cx);
                                }))
                                .child(svg().path("trash.svg").size(t.sp(13.5)).text_color(rgb(
                                    if confirm_del {
                                        t.danger
                                    } else {
                                        t.text_secondary
                                    },
                                )))
                        }),
                )
                .into_any_element(),
            CardModeView::Vault { .. } => div()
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
                )
                .into_any_element(),
        };

        card.child(well_el).child(footer)
    }

    pub(super) fn render_vault_inspector(
        &self,
        viewport_w: f32,
        selected: Option<&VaultEntry>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = &self.theme;
        let s = t.ui_scale();
        let panel_w = ((if viewport_w < 860.0 * s { 268.0 } else { 296.0 }) * s)
            .min(368.0)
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

        match selected {
            None => container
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
                .into_any_element(),
            Some(VaultEntry::Note(note)) => {
                let id_open = note.id.clone();
                let id_append = note.id.clone();
                let id_del = note.id.clone();
                let content_pin = note.content.clone();
                let content_img = note.content.clone();
                let content_annot = note.content.clone();
                let content_copy = note.content.clone();
                let age = slate_core::format_relative_age_secs(note.updated_at);
                let confirm_del =
                    self.pending_delete.as_ref() == Some(&VaultSelection::Note(note.id.clone()));
                let del_hover = theme::with_alpha(t.danger, if t.is_dark { 0.18 } else { 0.10 });
                let hover_bg = t.ctl_hover();
                let press_bg = t.ctl_active();

                container
                    .child(
                        div()
                            .id("vault-note-preview")
                            .w_full()
                            .h(t.sp(210.0))
                            .p(px(12.0))
                            .rounded(px(10.0))
                            .bg(t.thumb_well())
                            .border_1()
                            .border_color(t.hairline())
                            .overflow_y_scroll()
                            .text_size(t.fs(12.5))
                            .line_height(t.sp(19.0))
                            .text_color(rgb(t.text_primary))
                            .child(note.content.clone()),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        div()
                                            .px(px(5.0))
                                            .py(px(1.5))
                                            .rounded(px(5.0))
                                            .bg(rgb(t.accent_bg))
                                            .border_1()
                                            .border_color(rgb(t.accent_border))
                                            .text_size(t.fs(10.5))
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .text_color(rgb(t.accent))
                                            .child(note.format_tag),
                                    )
                                    .child(
                                        if self.renaming_note_id.as_deref()
                                            == Some(note.id.as_str())
                                        {
                                            let rename_ed = self.note_rename_input.clone();
                                            let hover_bg = t.ctl_hover();
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .flex()
                                                .items_center()
                                                .gap(px(4.0))
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .h(t.sp(26.0))
                                                        .px(px(7.0))
                                                        .rounded(px(6.0))
                                                        .bg(rgb(t.bg_surface))
                                                        .border_1()
                                                        .border_color(rgb(t.accent))
                                                        .flex()
                                                        .items_center()
                                                        .child(
                                                            div()
                                                                .flex_1()
                                                                .min_w_0()
                                                                .child(rename_ed),
                                                        ),
                                                )
                                                .child(
                                                    div()
                                                        .id("ins-note-rename-ok")
                                                        .size(t.sp(24.0))
                                                        .rounded(px(6.0))
                                                        .flex()
                                                        .items_center()
                                                        .justify_center()
                                                        .cursor_pointer()
                                                        .hover(move |s| s.bg(hover_bg))
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.commit_rename_note(cx);
                                                        }))
                                                        .child(
                                                            svg()
                                                                .path("dialog-ok.svg")
                                                                .size(t.sp(13.0))
                                                                .text_color(rgb(t.success)),
                                                        ),
                                                )
                                                .child(
                                                    div()
                                                        .id("ins-note-rename-cancel")
                                                        .size(t.sp(24.0))
                                                        .rounded(px(6.0))
                                                        .flex()
                                                        .items_center()
                                                        .justify_center()
                                                        .cursor_pointer()
                                                        .hover(move |s| s.bg(hover_bg))
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.cancel_rename_note(cx);
                                                        }))
                                                        .child(
                                                            svg()
                                                                .path("close.svg")
                                                                .size(t.sp(12.0))
                                                                .text_color(rgb(t.text_muted)),
                                                        ),
                                                )
                                                .into_any_element()
                                        } else {
                                            let id_ren = note.id.clone();
                                            let hover_bg = t.ctl_hover();
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .flex()
                                                .items_center()
                                                .gap(px(4.0))
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .overflow_hidden()
                                                        .whitespace_nowrap()
                                                        .text_sm()
                                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                                        .text_color(rgb(t.text_primary))
                                                        .child(truncate_str(&note.title, 20)),
                                                )
                                                .child(
                                                    div()
                                                        .id("ins-note-rename")
                                                        .size(t.sp(24.0))
                                                        .flex_shrink_0()
                                                        .rounded(px(6.0))
                                                        .flex()
                                                        .items_center()
                                                        .justify_center()
                                                        .cursor_pointer()
                                                        .hover(move |s| s.bg(hover_bg))
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                this.start_rename_note(&id_ren, cx);
                                                            },
                                                        ))
                                                        .child(
                                                            svg()
                                                                .path("capture-annotate.svg")
                                                                .size(t.sp(12.5))
                                                                .text_color(rgb(t.text_muted)),
                                                        ),
                                                )
                                                .into_any_element()
                                        },
                                    )
                                    .child({
                                        let id_fav = note.id.clone();
                                        let is_fav = self.favorites.is_note_favorited(&note.id);
                                        let hover_bg = t.ctl_hover();
                                        div()
                                            .id("ins-note-fav")
                                            .h(t.sp(26.0))
                                            .px(t.sp(7.0))
                                            .rounded(px(6.0))
                                            .flex()
                                            .items_center()
                                            .gap(px(4.0))
                                            .cursor_pointer()
                                            .hover(move |s| s.bg(hover_bg))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.toggle_note_favorite(&id_fav, cx);
                                            }))
                                            .child(
                                                svg()
                                                    .path(if is_fav {
                                                        "star-filled.svg"
                                                    } else {
                                                        "star.svg"
                                                    })
                                                    .size(t.sp(13.5))
                                                    .text_color(rgb(if is_fav {
                                                        t.amber
                                                    } else {
                                                        t.text_muted
                                                    })),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(rgb(if is_fav {
                                                        t.amber
                                                    } else {
                                                        t.text_secondary
                                                    }))
                                                    .child(if is_fav {
                                                        "已收藏"
                                                    } else {
                                                        "收藏"
                                                    }),
                                            )
                                    }),
                            )
                            .child(div().text_xs().text_color(rgb(t.text_muted)).child(format!(
                                "便贴 · {} 字符 · {age}",
                                note.content.chars().count()
                            ))),
                    )
                    .child(divider(t))
                    .child(
                        div()
                            .flex()
                            .gap(px(7.0))
                            .child(
                                studio_pill_button(
                                    "ins-note-pin",
                                    t,
                                    "独立贴出",
                                    Some("sticky.svg"),
                                    PillTone::Primary,
                                    cx.listener(move |this, _, window, cx| {
                                        this.dispatch_action(
                                            HubAction::PinText(content_pin.clone()),
                                            window,
                                            cx,
                                        );
                                    }),
                                )
                                .flex_1(),
                            )
                            .child(
                                studio_pill_button(
                                    "ins-note-open",
                                    t,
                                    "工作便贴",
                                    Some("open-external.svg"),
                                    PillTone::Secondary,
                                    cx.listener(move |this, _, window, cx| {
                                        this.dispatch_action(
                                            HubAction::StickyNoteTab(id_open.clone()),
                                            window,
                                            cx,
                                        );
                                    }),
                                )
                                .px(t.sp(10.0)),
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
                                    .flex_wrap()
                                    .gap(px(6.0))
                                    .child(gallery_quick_chip(
                                        "ins-note-append",
                                        t,
                                        "追加剪贴",
                                        "paste.svg",
                                        cx.listener(move |this, _, window, cx| {
                                            this.dispatch_action(
                                                HubAction::AppendClipboardToNote(id_append.clone()),
                                                window,
                                                cx,
                                            );
                                        }),
                                    ))
                                    .child(gallery_quick_chip(
                                        "ins-note-card-img",
                                        t,
                                        "复制卡片",
                                        "edit-copy.svg",
                                        cx.listener(move |this, _, _, cx| {
                                            let rgba = render_text_card(content_img.trim());
                                            match slate_ui::clipboard::copy_to_clipboard(&rgba) {
                                                Ok(()) => this.set_toast(
                                                    ToastState::Success("已复制卡片图片".into()),
                                                    true,
                                                    cx,
                                                ),
                                                Err(err) => this.set_toast(
                                                    ToastState::Error(format!("复制失败: {err}")),
                                                    true,
                                                    cx,
                                                ),
                                            }
                                        }),
                                    ))
                                    .child(gallery_quick_chip(
                                        "ins-note-annotate",
                                        t,
                                        "图片标注",
                                        "capture-annotate.svg",
                                        cx.listener(move |this, _, window, cx| {
                                            this.dispatch_action(
                                                HubAction::AnnotateNoteCard(content_annot.clone()),
                                                window,
                                                cx,
                                            );
                                        }),
                                    )),
                            ),
                    )
                    .child(div().flex_1())
                    .child(divider(t))
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .id("ins-note-copy-text")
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
                                        match slate_ui::clipboard::copy_text_to_clipboard(
                                            &content_copy,
                                        ) {
                                            Ok(()) => this.set_toast(
                                                ToastState::Success("已复制便贴文本".into()),
                                                true,
                                                cx,
                                            ),
                                            Err(err) => this.set_toast(
                                                ToastState::Error(format!("复制失败: {err}")),
                                                true,
                                                cx,
                                            ),
                                        }
                                    }))
                                    .child(
                                        svg()
                                            .path("edit-copy.svg")
                                            .size(t.sp(13.0))
                                            .text_color(rgb(t.text_muted)),
                                    )
                                    .child(
                                        div()
                                            .whitespace_nowrap()
                                            .text_xs()
                                            .text_color(rgb(t.text_secondary))
                                            .child("复制文本"),
                                    ),
                            )
                            .child(
                                div()
                                    .id("ins-delete-note")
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
                                        this.delete_note_item(&id_del, cx);
                                    }))
                                    .child(svg().path("trash.svg").size(t.sp(13.5)).text_color(
                                        rgb(if confirm_del {
                                            t.danger
                                        } else {
                                            t.text_secondary
                                        }),
                                    ))
                                    .child(
                                        div()
                                            .whitespace_nowrap()
                                            .text_xs()
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .text_color(rgb(if confirm_del {
                                                t.danger
                                            } else {
                                                t.text_secondary
                                            }))
                                            .child(if confirm_del {
                                                "确认删除"
                                            } else {
                                                "删除"
                                            }),
                                    ),
                            ),
                    )
                    .into_any_element()
            }
            Some(VaultEntry::Media(item)) => {
                // Pause background inspector GIF/MP4 animation while the full lightbox is open.
                let preview = if self.lightbox_path.is_some() {
                    self.thumbnails.get(&item.path).cloned()
                } else {
                    self.previews
                        .get(&item.path)
                        .cloned()
                        .or_else(|| self.thumbnails.get(&item.path).cloned())
                };
                let kind = item.kind;
                let ext = item
                    .path
                    .extension()
                    .and_then(|s| s.to_str())
                    .unwrap_or("FILE")
                    .to_ascii_uppercase();
                let confirm_del =
                    self.pending_delete.as_ref() == Some(&VaultSelection::Media(item.path.clone()));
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
                let p_pin_vid = item.path.clone();
                let p_fav = item.path.clone();
                let is_fav = self.favorites.is_media_favorited(&item.path);
                let is_gif_vid = item
                    .path
                    .extension()
                    .and_then(|s| s.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("gif"));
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
                                    RecentKind::Video => this.open_media_lightbox(&p_preview, cx),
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
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(6.0))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_sm()
                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                            .text_color(rgb(t.text_primary))
                                            .child(truncate_str(&item.name, 20)),
                                    )
                                    .child({
                                        let hover_bg = t.ctl_hover();
                                        div()
                                            .id("ins-media-fav")
                                            .h(t.sp(26.0))
                                            .px(t.sp(7.0))
                                            .rounded(px(6.0))
                                            .flex()
                                            .items_center()
                                            .gap(px(4.0))
                                            .cursor_pointer()
                                            .hover(move |s| s.bg(hover_bg))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.toggle_media_favorite(&p_fav, cx);
                                            }))
                                            .child(
                                                svg()
                                                    .path(if is_fav {
                                                        "star-filled.svg"
                                                    } else {
                                                        "star.svg"
                                                    })
                                                    .size(t.sp(13.5))
                                                    .text_color(rgb(if is_fav {
                                                        t.amber
                                                    } else {
                                                        t.text_muted
                                                    })),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(rgb(if is_fav {
                                                        t.amber
                                                    } else {
                                                        t.text_secondary
                                                    }))
                                                    .child(if is_fav {
                                                        "已收藏"
                                                    } else {
                                                        "收藏"
                                                    }),
                                            )
                                    }),
                            )
                            .child(div().text_xs().text_color(rgb(t.text_muted)).child(format!(
                                "{ext} · {} · {}",
                                item.size_label, item.age_label
                            ))),
                    )
                    .child(divider(t))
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
                                                        this.drag_recent_file(
                                                            &p_drag_img,
                                                            window,
                                                            cx,
                                                        );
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
                                        "预览",
                                        Some("play.svg"),
                                        PillTone::Primary,
                                        cx.listener(move |this, _, _, cx| {
                                            this.open_media_lightbox(&p_play, cx);
                                        }),
                                    )
                                    .w_full(),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .gap(px(6.0))
                                        .when(is_gif_vid, |r| {
                                            r.child(gallery_quick_chip(
                                                "ins-vid-pin",
                                                t,
                                                "贴图",
                                                "sticky.svg",
                                                cx.listener(move |this, _, window, cx| {
                                                    this.dispatch_action(
                                                        HubAction::PinFile(p_pin_vid.clone()),
                                                        window,
                                                        cx,
                                                    );
                                                }),
                                            ))
                                        })
                                        .child(gallery_drag_chip(
                                            t,
                                            "拖出文件",
                                            "drag-file.svg",
                                            cx.listener(move |this, _, window, cx| {
                                                this.drag_recent_file(&p_drag_vid, window, cx);
                                            }),
                                        )),
                                ),
                        )
                    })
                    .child(div().flex_1())
                    .child(divider(t))
                    .child({
                        let p_uri = if kind == RecentKind::Image {
                            p_copy_uri_img
                        } else {
                            p_copy_uri_vid
                        };
                        let hover_bg = t.ctl_hover();
                        let press_bg = t.ctl_active();
                        let del_hover =
                            theme::with_alpha(t.danger, if t.is_dark { 0.18 } else { 0.10 });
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
                                    .child(svg().path("trash.svg").size(t.sp(13.5)).text_color(
                                        rgb(if confirm_del {
                                            t.danger
                                        } else {
                                            t.text_secondary
                                        }),
                                    ))
                                    .child(
                                        div()
                                            .whitespace_nowrap()
                                            .text_xs()
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .text_color(rgb(if confirm_del {
                                                t.danger
                                            } else {
                                                t.text_secondary
                                            }))
                                            .child(if confirm_del {
                                                "确认删除"
                                            } else {
                                                "删除"
                                            }),
                                    ),
                            )
                    })
                    .into_any_element()
            }
        }
    }

    pub(super) fn render_media_lightbox(
        &self,
        path: &Path,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = &self.theme;
        let item = self.status.recent_items.iter().find(|i| i.path == path);
        let title = item
            .map(|i| i.name.clone())
            .or_else(|| {
                path.file_name()
                    .and_then(|s| s.to_str())
                    .map(str::to_string)
            })
            .unwrap_or_else(|| "录屏预览".to_string());
        let meta = item
            .map(|i| format!("{} · {}", i.size_label, i.age_label))
            .unwrap_or_default();
        let is_gif = path
            .extension()
            .and_then(|s| s.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("gif"));
        let p_pin = path.to_path_buf();
        let p_fav = path.to_path_buf();
        let p_del = path.to_path_buf();
        let is_fav = self.favorites.is_media_favorited(path);
        let confirm_del =
            self.pending_delete.as_ref() == Some(&VaultSelection::Media(path.to_path_buf()));
        let render_img = self.lightbox_image.clone();
        let loading = self.lightbox_loading;

        div()
            .id("vault-media-lightbox-backdrop")
            .absolute()
            .inset_0()
            .bg(rgba(0x090A0EDB))
            .p(px(28.0))
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.close_media_lightbox(cx);
                }),
            )
            .child(
                div()
                    .id("vault-media-lightbox-card")
                    .w_full()
                    .h_full()
                    .max_w(px(1080.0))
                    .max_h(px(760.0))
                    .rounded(px(14.0))
                    .bg(rgb(t.bg_surface))
                    .border_1()
                    .border_color(t.hairline_strong())
                    .shadow(t.card_shadows())
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .child(
                        div()
                            .h(t.sp(46.0))
                            .flex_shrink_0()
                            .bg(rgb(t.bg_surface))
                            .px(px(16.0))
                            .border_b_1()
                            .border_color(t.hairline())
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(12.0))
                            .child(
                                div()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .gap(px(10.0))
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                            .text_color(rgb(t.text_primary))
                                            .child(truncate_str(&title, 42)),
                                    )
                                    .when(!meta.is_empty(), |row| {
                                        row.child(
                                            div()
                                                .text_xs()
                                                .text_color(rgb(t.text_muted))
                                                .child(meta),
                                        )
                                    })
                                    .when(loading, |row| {
                                        row.child(
                                            div()
                                                .text_xs()
                                                .text_color(rgb(t.accent))
                                                .child("加载中…"),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .when(is_gif, |row| {
                                        row.child(
                                            studio_pill_button(
                                                "lightbox-pin",
                                                t,
                                                "贴图",
                                                Some("sticky.svg"),
                                                PillTone::Secondary,
                                                cx.listener(move |this, _, window, cx| {
                                                    this.dispatch_action(
                                                        HubAction::PinFile(p_pin.clone()),
                                                        window,
                                                        cx,
                                                    );
                                                }),
                                            )
                                            .h(t.sp(28.0)),
                                        )
                                    })
                                    .child(
                                        studio_pill_button(
                                            "lightbox-fav",
                                            t,
                                            if is_fav { "已收藏" } else { "收藏" },
                                            Some(if is_fav {
                                                "star-filled.svg"
                                            } else {
                                                "star.svg"
                                            }),
                                            PillTone::Secondary,
                                            cx.listener(move |this, _, _, cx| {
                                                this.toggle_media_favorite(&p_fav, cx);
                                            }),
                                        )
                                        .h(t.sp(28.0)),
                                    )
                                    .child(
                                        studio_pill_button(
                                            "lightbox-delete",
                                            t,
                                            if confirm_del {
                                                "确认删除"
                                            } else {
                                                "删除"
                                            },
                                            Some("trash.svg"),
                                            if confirm_del {
                                                PillTone::Danger
                                            } else {
                                                PillTone::Secondary
                                            },
                                            cx.listener(move |this, _, _, cx| {
                                                this.delete_recent_item(&p_del, cx);
                                            }),
                                        )
                                        .h(t.sp(28.0)),
                                    )
                                    .child(titlebar_icon_btn(
                                        t,
                                        "close.svg",
                                        t.text_primary,
                                        cx.listener(|this, _, _, cx| {
                                            this.close_media_lightbox(cx);
                                        }),
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .w_full()
                            .p(px(16.0))
                            .bg(t.thumb_well())
                            .overflow_hidden()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(if let Some(img_arc) = render_img {
                                img(img_arc)
                                    .id((
                                        if loading {
                                            "lightbox-preview-seed"
                                        } else {
                                            "lightbox-preview-hd"
                                        },
                                        stable_path_hash(path),
                                    ))
                                    .size_full()
                                    .object_fit(ObjectFit::Contain)
                                    .into_any_element()
                            } else {
                                div()
                                    .text_sm()
                                    .text_color(rgb(t.text_muted))
                                    .child(if loading {
                                        "正在解码预览…"
                                    } else {
                                        "暂不支持该文件预览"
                                    })
                                    .into_any_element()
                            }),
                    ),
            )
    }
}
