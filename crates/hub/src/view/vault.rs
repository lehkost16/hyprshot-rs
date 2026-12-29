use super::*;

fn card_hover_icon_btn(
    id: impl Into<ElementId>,
    t: &StudioTheme,
    icon: &'static str,
    tip: &'static str,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let hover_bg = t.ctl_hover();
    let active_bg = t.ctl_active();
    div()
        .id(id)
        .size(t.sp(24.0))
        .rounded(px(theme::R_BADGE))
        .bg(t.float_surface())
        .border_1()
        .border_color(t.border_subtle())
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg))
        .active(move |s| s.bg(active_bg))
        .tooltip(hub_tooltip(t, tip))
        .on_mouse_down(MouseButton::Left, |_, _, cx| {
            // Prevent outer card selection mouse-down before click fires.
            cx.stop_propagation();
        })
        .on_click(on_click)
        .child(
            svg()
                .path(icon)
                .size(t.sp(14.0))
                .text_color(rgb(t.text_primary)),
        )
}

fn favorite_icon_btn(
    id: impl Into<ElementId>,
    t: &StudioTheme,
    is_fav: bool,
    tip: &'static str,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let hover_bg = t.ctl_hover();
    let active_bg = t.ctl_active();
    let focus_ring = t.focus_ring();
    div()
        .id(id)
        .size(t.sp(28.0))
        .rounded(px(theme::R_CONTROL))
        .border_1()
        .border_color(rgba(0x00000000))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg))
        .active(move |s| s.bg(active_bg))
        .focus(move |s| s.border_color(focus_ring))
        .tooltip(hub_tooltip(t, tip))
        .on_click(on_click)
        .child(
            svg()
                .path(if is_fav {
                    "star-filled.svg"
                } else {
                    "star.svg"
                })
                .size(t.sp(16.0))
                .text_color(rgb(if is_fav {
                    t.warning()
                } else {
                    t.text_secondary
                })),
        )
}

impl HubView {
    /// Tactile Note Card displaying the real `NoteTint` paper wash + quiet format meta + hover actions.
    pub(super) fn render_stage_note_card(
        &self,
        card_idx: usize,
        note: slate_core::note_store::StickyNoteSummary,
        selected: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = &self.theme;
        let paper = note_paper_style(self.active_note_tint, t);
        let group_name = SharedString::from(format!("stage-note-card-{card_idx}"));
        let id_select = note.id.clone();
        let id_open_dbl = note.id.clone();
        let content_copy = note.content.clone();
        let content_pin = note.content.clone();
        let is_fav = self.favorites.is_note_favorited(&note.id);
        let age = slate_core::format_relative_age_secs(note.updated_at);
        let format_name = note_format_label(note.format_tag);
        let hover_border = if selected {
            rgb(t.accent).into()
        } else {
            t.border_strong()
        };

        div()
            .id(("stage-note", card_idx))
            .group(group_name.clone())
            .flex_1()
            .min_w_0()
            .p(px(theme::SPACE_1))
            .rounded(px(theme::R_CARD))
            .bg(rgb(t.bg_surface))
            .border_1()
            .border_color(if selected {
                rgb(t.accent).into()
            } else {
                t.border_subtle()
            })
            .shadow(t.card_shadows())
            .cursor_pointer()
            .hover(move |s| s.border_color(hover_border))
            .flex()
            .flex_col()
            .on_mouse_down(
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
            )
            // Inner Tactile Paper Sheet (`inner_radius = 12 - 4 = 8px`)
            .child(
                div()
                    .relative()
                    .w_full()
                    .h(t.sp(136.0))
                    .rounded(theme::inner_radius(theme::R_CARD, theme::SPACE_1))
                    .bg(rgb(paper.well_bg))
                    .border_1()
                    .border_color(t.border_subtle())
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .when_some(paper.accent_strip, |sheet, strip_hex| {
                        sheet.child(div().w_full().h(px(2.0)).bg(rgb(strip_hex)))
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .p(t.sp(12.0))
                            .flex()
                            .flex_col()
                            .gap(t.sp(8.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(t.sp(8.0))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(t.sp(4.0))
                                            .child(
                                                mono_text(t)
                                                    .text_size(t.fs(11.0))
                                                    .text_color(rgb(t.text_muted))
                                                    .child(format_name),
                                            )
                                            .when(is_fav, |row| {
                                                row.child(
                                                    svg()
                                                        .path("star-filled.svg")
                                                        .size(t.sp(12.0))
                                                        .text_color(rgb(t.warning())),
                                                )
                                            }),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(theme::SPACE_1))
                                            .opacity(if selected { 0.92 } else { 0.0 })
                                            .group_hover(group_name, |s| s.opacity(1.0))
                                            .child(card_hover_icon_btn(
                                                ("card-note-copy", card_idx),
                                                t,
                                                "edit-copy.svg",
                                                "复制文本",
                                                cx.listener(move |this, _, _, cx| {
                                                    cx.stop_propagation();
                                                    match slate_ui::clipboard::copy_text_to_clipboard(
                                                        &content_copy,
                                                    ) {
                                                        Ok(()) => this.set_toast(
                                                            ToastState::Success(
                                                                "已复制便贴内容".into(),
                                                            ),
                                                            true,
                                                            cx,
                                                        ),
                                                        Err(err) => this.set_toast(
                                                            ToastState::Error(format!(
                                                                "复制失败: {err}"
                                                            )),
                                                            true,
                                                            cx,
                                                        ),
                                                    }
                                                }),
                                            ))
                                            .child(card_hover_icon_btn(
                                                ("card-note-pin", card_idx),
                                                t,
                                                "sticky.svg",
                                                "贴为浮卡",
                                                cx.listener(move |this, _, window, cx| {
                                                    cx.stop_propagation();
                                                    this.dispatch_action(
                                                        HubAction::PinText(content_pin.clone()),
                                                        window,
                                                        cx,
                                                    );
                                                }),
                                            )),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_h_0()
                                    .overflow_hidden()
                                    .text_size(t.fs(12.0))
                                    .line_height(t.sp(18.0))
                                    .text_color(rgb(t.text_secondary))
                                    .child(sanitize_preview_tabs(&note.preview)),
                            ),
                    ),
            )
            // Single-line Title (`text_ellipsis`) + Tabular Meta
            .child(
                div()
                    .px(t.sp(8.0))
                    .py(t.sp(8.0))
                    .flex()
                    .flex_col()
                    .gap(px(theme::SPACE_1))
                    .child(
                        div()
                            .w_full()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(t.fs(13.0))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(rgb(if selected {
                                t.accent
                            } else {
                                t.text_primary
                            }))
                            .child(note.title),
                    )
                    .child(
                        mono_text(t)
                            .w_full()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(t.fs(11.0))
                            .text_color(rgb(t.text_muted))
                            .child(format!("便贴 · {age}")),
                    ),
            )
    }

    /// Tactile Media Card with archival mat, Wayland drag handle (`on_mouse_down`),
    /// quiet hover quick-actions, and `text_ellipsis` title + tabular-mono metadata.
    pub(super) fn render_stage_media_card(
        &self,
        card_idx: usize,
        item: HubRecentItem,
        thumb: Option<Arc<RenderImage>>,
        selected: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = &self.theme;
        let group_name = SharedString::from(format!("stage-media-card-{card_idx}"));
        let has_thumb = thumb.is_some();
        let path_select = item.path.clone();
        let path_open = item.path.clone();
        let path_drag = item.path.clone();
        let path_copy = item.path.clone();
        let path_pin = item.path.clone();
        let is_fav = self.favorites.is_media_favorited(&item.path);
        let kind = item.kind;
        let is_gif = item
            .path
            .extension()
            .and_then(|s| s.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("gif"));
        let ext_label = item
            .path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("FILE")
            .to_ascii_uppercase();
        let meta = format!("{ext_label} · {} · {}", item.size_label, item.age_label);
        let hover_border = if selected {
            rgb(t.accent).into()
        } else {
            t.border_strong()
        };
        let drag_hover = t.ctl_hover();

        div()
            .id(("stage-media", card_idx))
            .group(group_name.clone())
            .flex_1()
            .min_w_0()
            .p(px(theme::SPACE_1))
            .rounded(px(theme::R_CARD))
            .bg(rgb(t.bg_surface))
            .border_1()
            .border_color(if selected {
                rgb(t.accent).into()
            } else {
                t.border_subtle()
            })
            .shadow(t.card_shadows())
            .cursor_pointer()
            .hover(move |s| s.border_color(hover_border))
            .flex()
            .flex_col()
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
                            RecentKind::Video => this.open_media_lightbox(&path_open, cx),
                        }
                    } else {
                        this.select_recent_item(&path_select, cx);
                    }
                }),
            )
            // Archival Media Mat (`inner_radius = 12 - 4 = 8px`)
            .child(
                div()
                    .relative()
                    .w_full()
                    .h(t.sp(136.0))
                    .rounded(theme::inner_radius(theme::R_CARD, theme::SPACE_1))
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
                                .size(t.sp(32.0))
                                .rounded_full()
                                .bg(rgba(0x161719C8))
                                .border_1()
                                .border_color(theme::with_alpha(0xFFFFFF, 0.22))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(
                                    svg()
                                        .path("play.svg")
                                        .size(t.sp(16.0))
                                        .text_color(rgb(0xFAFAFA)),
                                ),
                        )
                    })
                    .when(is_fav, |cell| {
                        cell.child(
                            div()
                                .absolute()
                                .bottom(px(theme::SPACE_2))
                                .left(px(theme::SPACE_2))
                                .size(t.sp(24.0))
                                .rounded(px(theme::R_BADGE))
                                .bg(t.float_surface())
                                .border_1()
                                .border_color(t.border_subtle())
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(
                                    svg()
                                        .path("star-filled.svg")
                                        .size(t.sp(12.0))
                                        .text_color(rgb(t.warning())),
                                ),
                        )
                    })
                    // Hover-revealed quick actions (`复制` / `贴为浮卡`) + persistent grab handle (`拖出`)
                    .child(
                        div()
                            .absolute()
                            .top(px(theme::SPACE_2))
                            .right(px(theme::SPACE_2))
                            .flex()
                            .items_center()
                            .gap(px(theme::SPACE_1))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(theme::SPACE_1))
                                    .opacity(if selected { 0.92 } else { 0.0 })
                                    .group_hover(group_name, |s| s.opacity(1.0))
                                    .child(card_hover_icon_btn(
                                        ("card-media-copy", card_idx),
                                        t,
                                        "edit-copy.svg",
                                        if kind == RecentKind::Image {
                                            "复制图片"
                                        } else {
                                            "复制文件"
                                        },
                                        cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            match kind {
                                                RecentKind::Image => {
                                                    this.copy_recent_image(&path_copy, cx);
                                                }
                                                RecentKind::Video => {
                                                    this.copy_recent_file_uri(&path_copy, cx);
                                                }
                                            }
                                        }),
                                    ))
                                    .when(kind == RecentKind::Image || is_gif, |bar| {
                                        bar.child(card_hover_icon_btn(
                                            ("card-media-pin", card_idx),
                                            t,
                                            "sticky.svg",
                                            "贴为浮卡",
                                            cx.listener(move |this, _, window, cx| {
                                                cx.stop_propagation();
                                                this.dispatch_action(
                                                    HubAction::PinFile(path_pin.clone()),
                                                    window,
                                                    cx,
                                                );
                                            }),
                                        ))
                                    }),
                            )
                            // Wayland pointer-press serial requires `on_mouse_down` for file drag.
                            .child(
                                div()
                                    .id(("card-media-drag", card_idx))
                                    .size(t.sp(24.0))
                                    .rounded(px(theme::R_BADGE))
                                    .bg(t.float_surface())
                                    .border_1()
                                    .border_color(t.border_subtle())
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_grab()
                                    .hover(move |s| s.bg(drag_hover))
                                    .tooltip(hub_tooltip(t, "拖出文件到其他应用"))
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
                    ),
            )
            // Clean Single-Line Filename (`text_ellipsis`) + Tabular Meta
            .child(
                div()
                    .px(t.sp(8.0))
                    .py(t.sp(8.0))
                    .flex()
                    .flex_col()
                    .gap(px(theme::SPACE_1))
                    .child(
                        div()
                            .w_full()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(t.fs(13.0))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(rgb(if selected { t.accent } else { t.text_primary }))
                            .child(item.name),
                    )
                    .child(
                        mono_text(t)
                            .w_full()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(t.fs(11.0))
                            .text_color(rgb(t.text_muted))
                            .child(meta),
                    ),
            )
    }

    // -------------------------------------------------------------------------
    // Scrollable Contextual Right Inspector (`304px` scaled, 1px left hairline)
    // -------------------------------------------------------------------------

    pub(super) fn render_vault_inspector(
        &self,
        viewport_w: f32,
        selected: Option<&VaultEntry>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = &self.theme;
        let s = t.ui_scale();
        let panel_w = ((if viewport_w < 920.0 * s { 276.0 } else { 304.0 }) * s)
            .min(372.0)
            .round();

        let shell = div()
            .w(px(panel_w))
            .flex_shrink_0()
            .h_full()
            .bg(rgb(t.bg_surface))
            .border_l_1()
            .border_color(t.border_subtle())
            .flex()
            .flex_col()
            .overflow_hidden();

        let scroll_body = div()
            .id("vault-inspector-scroll")
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scroll()
            .p(t.sp(16.0))
            .flex()
            .flex_col()
            .gap(t.sp(12.0));

        let inner = match selected {
            None => scroll_body
                .items_center()
                .justify_center()
                .child(
                    svg()
                        .path("library.svg")
                        .size(t.sp(24.0))
                        .text_color(rgb(t.text_muted)),
                )
                .child(
                    div()
                        .text_size(t.fs(12.0))
                        .text_color(rgb(t.text_muted))
                        .child("点选左侧卡片查看详情"),
                )
                .into_any_element(),
            Some(VaultEntry::Note(note)) => {
                let paper = note_paper_style(self.active_note_tint, t);
                let id_open = note.id.clone();
                let id_append = note.id.clone();
                let id_del = note.id.clone();
                let id_fav = note.id.clone();
                let is_fav = self.favorites.is_note_favorited(&note.id);
                let content_pin = note.content.clone();
                let content_img = note.content.clone();
                let content_annot = note.content.clone();
                let content_copy = note.content.clone();
                let age = slate_core::format_relative_age_secs(note.updated_at);
                let format_name = note_format_label(note.format_tag);
                let confirm_del =
                    self.pending_delete.as_ref() == Some(&VaultSelection::Note(note.id.clone()));

                scroll_body
                    // Real-Tint Paper Preview Well
                    .child(
                        div()
                            .w_full()
                            .rounded(px(theme::R_CONTROL))
                            .bg(rgb(paper.well_bg))
                            .border_1()
                            .border_color(t.border_subtle())
                            .overflow_hidden()
                            .flex()
                            .flex_col()
                            .when_some(paper.accent_strip, |box_el, strip_hex| {
                                box_el.child(div().w_full().h(px(2.0)).bg(rgb(strip_hex)))
                            })
                            .child(
                                div()
                                    .id("vault-note-preview")
                                    .w_full()
                                    .h(t.sp(196.0))
                                    .p(t.sp(12.0))
                                    .overflow_y_scroll()
                                    .text_size(t.fs(13.0))
                                    .line_height(t.sp(20.0))
                                    .text_color(rgb(t.text_primary))
                                    .child(sanitize_preview_tabs(&note.content)),
                            ),
                    )
                    // Title + Inline Rename + Favorite + Tabular Meta
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(theme::SPACE_1))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(t.sp(4.0))
                                    .child(
                                        if self.renaming_note_id.as_deref()
                                            == Some(note.id.as_str())
                                        {
                                            let rename_ed = self.note_rename_input.clone();
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .flex()
                                                .items_center()
                                                .gap(px(theme::SPACE_1))
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .h(t.sp(28.0))
                                                        .px(t.sp(8.0))
                                                        .rounded(px(theme::R_CONTROL))
                                                        .bg(rgb(t.bg_surface))
                                                        .border_1()
                                                        .border_color(t.focus_ring())
                                                        .flex()
                                                        .items_center()
                                                        .child(
                                                            div()
                                                                .flex_1()
                                                                .min_w_0()
                                                                .child(rename_ed),
                                                        ),
                                                )
                                                .child(studio_icon_button(
                                                    "ins-note-rename-ok",
                                                    t,
                                                    "dialog-ok.svg",
                                                    ButtonVariant::Ghost,
                                                    ButtonSize::Sm,
                                                    cx.listener(|this, _, _, cx| {
                                                        this.commit_rename_note(cx);
                                                    }),
                                                ))
                                                .child(studio_icon_button(
                                                    "ins-note-rename-cancel",
                                                    t,
                                                    "close.svg",
                                                    ButtonVariant::Ghost,
                                                    ButtonSize::Sm,
                                                    cx.listener(|this, _, _, cx| {
                                                        this.cancel_rename_note(cx);
                                                    }),
                                                ))
                                                .into_any_element()
                                        } else {
                                            let id_ren = note.id.clone();
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .flex()
                                                .items_center()
                                                .gap(px(theme::SPACE_1))
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .overflow_hidden()
                                                        .whitespace_nowrap()
                                                        .text_ellipsis()
                                                        .text_size(t.fs(14.0))
                                                        .font_weight(gpui::FontWeight::MEDIUM)
                                                        .text_color(rgb(t.text_primary))
                                                        .child(note.title.clone()),
                                                )
                                                .child(
                                                    studio_icon_button(
                                                        "ins-note-rename",
                                                        t,
                                                        "pencil.svg",
                                                        ButtonVariant::Ghost,
                                                        ButtonSize::Sm,
                                                        cx.listener(move |this, _, _, cx| {
                                                            this.start_rename_note(&id_ren, cx);
                                                        }),
                                                    )
                                                    .tooltip(hub_tooltip(t, "重命名便贴")),
                                                )
                                                .into_any_element()
                                        },
                                    )
                                    .child(favorite_icon_btn(
                                        "ins-note-fav",
                                        t,
                                        is_fav,
                                        if is_fav {
                                            "取消收藏"
                                        } else {
                                            "收藏便贴"
                                        },
                                        cx.listener(move |this, _, _, cx| {
                                            this.toggle_note_favorite(&id_fav, cx);
                                        }),
                                    )),
                            )
                            .child(
                                mono_text(t)
                                    .text_size(t.fs(12.0))
                                    .text_color(rgb(t.text_muted))
                                    .child(format!(
                                        "{format_name} · {} 字 · {age}",
                                        note.content.chars().count()
                                    )),
                            ),
                    )
                    .child(divider(t))
                    // Tier 1: Primary + Secondary
                    .child(
                        div()
                            .flex()
                            .gap(t.sp(8.0))
                            .child(
                                studio_button(
                                    "ins-note-pin",
                                    t,
                                    "贴为浮卡",
                                    Some("sticky.svg"),
                                    None,
                                    ButtonVariant::Primary,
                                    ButtonSize::Md,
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
                                studio_button(
                                    "ins-note-open",
                                    t,
                                    "打开便贴",
                                    Some("open-external.svg"),
                                    None,
                                    ButtonVariant::Secondary,
                                    ButtonSize::Md,
                                    cx.listener(move |this, _, window, cx| {
                                        this.dispatch_action(
                                            HubAction::StickyNoteTab(id_open.clone()),
                                            window,
                                            cx,
                                        );
                                    }),
                                )
                                .flex_1(),
                            ),
                    )
                    // Tier 2: Secondary Actions (2x2 clean grid)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(t.sp(8.0))
                            .child(inspector_section_label(t, "快捷流转"))
                            .child(
                                div()
                                    .flex()
                                    .gap(t.sp(8.0))
                                    .child(
                                        studio_button(
                                            "ins-note-copy-text",
                                            t,
                                            "复制文本",
                                            Some("edit-copy.svg"),
                                            None,
                                            ButtonVariant::Secondary,
                                            ButtonSize::Md,
                                            cx.listener(move |this, _, _, cx| {
                                                match slate_ui::clipboard::copy_text_to_clipboard(
                                                    &content_copy,
                                                ) {
                                                    Ok(()) => this.set_toast(
                                                        ToastState::Success(
                                                            "已复制便贴文本".into(),
                                                        ),
                                                        true,
                                                        cx,
                                                    ),
                                                    Err(err) => this.set_toast(
                                                        ToastState::Error(format!(
                                                            "复制失败: {err}"
                                                        )),
                                                        true,
                                                        cx,
                                                    ),
                                                }
                                            }),
                                        )
                                        .flex_1(),
                                    )
                                    .child(
                                        studio_button(
                                            "ins-note-append",
                                            t,
                                            "追加剪贴",
                                            Some("paste.svg"),
                                            None,
                                            ButtonVariant::Secondary,
                                            ButtonSize::Md,
                                            cx.listener(move |this, _, window, cx| {
                                                this.dispatch_action(
                                                    HubAction::AppendClipboardToNote(
                                                        id_append.clone(),
                                                    ),
                                                    window,
                                                    cx,
                                                );
                                            }),
                                        )
                                        .flex_1(),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .gap(t.sp(8.0))
                                    .child(
                                        studio_button(
                                            "ins-note-card-img",
                                            t,
                                            "复制卡片图",
                                            Some("frame.svg"),
                                            None,
                                            ButtonVariant::Secondary,
                                            ButtonSize::Md,
                                            cx.listener(move |this, _, _, cx| {
                                                let rgba = render_text_card(content_img.trim());
                                                match slate_ui::clipboard::copy_to_clipboard(&rgba)
                                                {
                                                    Ok(()) => this.set_toast(
                                                        ToastState::Success(
                                                            "已复制卡片图片".into(),
                                                        ),
                                                        true,
                                                        cx,
                                                    ),
                                                    Err(err) => this.set_toast(
                                                        ToastState::Error(format!(
                                                            "复制失败: {err}"
                                                        )),
                                                        true,
                                                        cx,
                                                    ),
                                                }
                                            }),
                                        )
                                        .flex_1(),
                                    )
                                    .child(
                                        studio_button(
                                            "ins-note-annotate",
                                            t,
                                            "图片标注",
                                            Some("capture-annotate.svg"),
                                            None,
                                            ButtonVariant::Secondary,
                                            ButtonSize::Md,
                                            cx.listener(move |this, _, window, cx| {
                                                this.dispatch_action(
                                                    HubAction::AnnotateNoteCard(
                                                        content_annot.clone(),
                                                    ),
                                                    window,
                                                    cx,
                                                );
                                            }),
                                        )
                                        .flex_1(),
                                    ),
                            ),
                    )
                    .child(div().flex_1())
                    .child(divider(t))
                    // Tier 3: Two-Step Danger Delete (Release `on_click`)
                    .child(if confirm_del {
                        div()
                            .w_full()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(t.sp(8.0))
                            .child(
                                studio_button(
                                    "ins-confirm-delete-note",
                                    t,
                                    "确认删除",
                                    Some("trash.svg"),
                                    None,
                                    ButtonVariant::Danger,
                                    ButtonSize::Sm,
                                    cx.listener(move |this, _, _, cx| {
                                        this.delete_note_item(&id_del, cx);
                                    }),
                                )
                                .flex_1(),
                            )
                            .child(studio_button(
                                "ins-cancel-delete-note",
                                t,
                                "取消",
                                None,
                                None,
                                ButtonVariant::Ghost,
                                ButtonSize::Sm,
                                cx.listener(|this, _, _, cx| {
                                    this.pending_delete = None;
                                    cx.notify();
                                }),
                            ))
                            .into_any_element()
                    } else {
                        div()
                            .w_full()
                            .flex()
                            .justify_end()
                            .child(studio_button(
                                "ins-delete-note",
                                t,
                                "删除便贴",
                                Some("trash.svg"),
                                None,
                                ButtonVariant::Ghost,
                                ButtonSize::Sm,
                                cx.listener(move |this, _, _, cx| {
                                    this.delete_note_item(&id_del, cx);
                                }),
                            ))
                            .into_any_element()
                    })
                    .into_any_element()
            }
            Some(VaultEntry::Media(item)) => {
                // Pause background inspector animation while the full lightbox is open.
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
                let is_fav = self.favorites.is_media_favorited(&item.path);
                let is_gif_vid = item
                    .path
                    .extension()
                    .and_then(|s| s.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("gif"));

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
                let p_del = item.path.clone();

                scroll_body
                    // Archival Preview Well (recessed on bg_canvas inside white/elevated inspector)
                    .child(
                        div()
                            .id("ins-media-preview-well")
                            .w_full()
                            .h(t.sp(184.0))
                            .rounded(px(theme::R_CONTROL))
                            .bg(rgb(t.bg_canvas))
                            .border_1()
                            .border_color(t.border_subtle())
                            .overflow_hidden()
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, window, cx| match kind {
                                RecentKind::Image => {
                                    this.dispatch_action(
                                        HubAction::EditFile(p_preview.clone()),
                                        window,
                                        cx,
                                    );
                                }
                                RecentKind::Video => this.open_media_lightbox(&p_preview, cx),
                            }))
                            .child(if let Some(render_img) = preview {
                                img(render_img)
                                    .id(("inspector-preview", stable_path_hash(&item.path)))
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
                            }),
                    )
                    // Filename (`text_ellipsis`) + Favorite + Tabular Meta
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(theme::SPACE_1))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(t.sp(8.0))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_ellipsis()
                                            .text_size(t.fs(14.0))
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .text_color(rgb(t.text_primary))
                                            .child(item.name.clone()),
                                    )
                                    .child(favorite_icon_btn(
                                        "ins-media-fav",
                                        t,
                                        is_fav,
                                        if is_fav {
                                            "取消收藏"
                                        } else {
                                            "收藏（自动清理将保留）"
                                        },
                                        cx.listener(move |this, _, _, cx| {
                                            this.toggle_media_favorite(&p_fav, cx);
                                        }),
                                    )),
                            )
                            .child(
                                mono_text(t)
                                    .text_size(t.fs(12.0))
                                    .text_color(rgb(t.text_muted))
                                    .child(format!(
                                        "{ext} · {} · {}",
                                        item.size_label, item.age_label
                                    )),
                            ),
                    )
                    .child(divider(t))
                    // Image Actions (2-tier)
                    .when(kind == RecentKind::Image, |col| {
                        col.child(
                            div()
                                .flex()
                                .gap(t.sp(8.0))
                                .child(
                                    studio_button(
                                        "ins-img-edit",
                                        t,
                                        "标注编辑",
                                        Some("capture-annotate.svg"),
                                        None,
                                        ButtonVariant::Primary,
                                        ButtonSize::Md,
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
                                    studio_button(
                                        "ins-img-copy",
                                        t,
                                        "复制图片",
                                        Some("edit-copy.svg"),
                                        None,
                                        ButtonVariant::Secondary,
                                        ButtonSize::Md,
                                        cx.listener(move |this, _, _, cx| {
                                            this.copy_recent_image(&p_copy, cx);
                                        }),
                                    )
                                    .flex_1(),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(t.sp(8.0))
                                .child(inspector_section_label(t, "快捷流转"))
                                .child(
                                    div()
                                        .flex()
                                        .gap(t.sp(8.0))
                                        .child(
                                            studio_button(
                                                "ins-img-pin",
                                                t,
                                                "贴为浮卡",
                                                Some("sticky.svg"),
                                                None,
                                                ButtonVariant::Secondary,
                                                ButtonSize::Md,
                                                cx.listener(move |this, _, window, cx| {
                                                    this.dispatch_action(
                                                        HubAction::PinFile(p_pin.clone()),
                                                        window,
                                                        cx,
                                                    );
                                                }),
                                            )
                                            .flex_1(),
                                        )
                                        .child(gallery_drag_button(
                                            "ins-img-drag",
                                            t,
                                            "拖出文件",
                                            cx.listener(move |this, _, window, cx| {
                                                this.drag_recent_file(&p_drag_img, window, cx);
                                            }),
                                        )),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .gap(t.sp(8.0))
                                        .when(ocr_available, |r| {
                                            r.child(
                                                studio_button(
                                                    "ins-img-ocr",
                                                    t,
                                                    "识字翻译",
                                                    Some("ocr.svg"),
                                                    None,
                                                    ButtonVariant::Secondary,
                                                    ButtonSize::Md,
                                                    cx.listener(move |this, _, _, cx| {
                                                        this.start_in_app_ocr_path(&p_ocr, cx);
                                                    }),
                                                )
                                                .flex_1(),
                                            )
                                        })
                                        .child(
                                            studio_button(
                                                "ins-img-qr",
                                                t,
                                                "解析二维码",
                                                Some("scan-qr.svg"),
                                                None,
                                                ButtonVariant::Secondary,
                                                ButtonSize::Md,
                                                cx.listener(move |this, _, _, cx| {
                                                    this.scan_qr_from_file(&p_qr, cx);
                                                }),
                                            )
                                            .flex_1(),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .gap(t.sp(8.0))
                                        .child(
                                            studio_button(
                                                "ins-img-copy-uri",
                                                t,
                                                "复制文件",
                                                Some("link.svg"),
                                                None,
                                                ButtonVariant::Secondary,
                                                ButtonSize::Md,
                                                cx.listener(move |this, _, _, cx| {
                                                    this.copy_recent_file_uri(&p_copy_uri_img, cx);
                                                }),
                                            )
                                            .flex_1(),
                                        )
                                        .child(
                                            studio_button(
                                                "ins-img-open-dir",
                                                t,
                                                "打开目录",
                                                Some("folder-open.svg"),
                                                None,
                                                ButtonVariant::Secondary,
                                                ButtonSize::Md,
                                                cx.listener({
                                                    let dir = dir_path.clone();
                                                    move |this, _, _, _| {
                                                        (this.on_open_path)(&dir);
                                                    }
                                                }),
                                            )
                                            .flex_1(),
                                        ),
                                ),
                        )
                    })
                    // Video Actions (2-tier)
                    .when(kind == RecentKind::Video, |col| {
                        col.child(
                            div()
                                .flex()
                                .gap(t.sp(8.0))
                                .child(
                                    studio_button(
                                        "ins-vid-play",
                                        t,
                                        "预览",
                                        Some("play.svg"),
                                        None,
                                        ButtonVariant::Primary,
                                        ButtonSize::Md,
                                        cx.listener(move |this, _, _, cx| {
                                            this.open_media_lightbox(&p_play, cx);
                                        }),
                                    )
                                    .flex_1(),
                                )
                                .child(
                                    studio_button(
                                        "ins-vid-copy-uri",
                                        t,
                                        "复制文件",
                                        Some("link.svg"),
                                        None,
                                        ButtonVariant::Secondary,
                                        ButtonSize::Md,
                                        cx.listener(move |this, _, _, cx| {
                                            this.copy_recent_file_uri(&p_copy_uri_vid, cx);
                                        }),
                                    )
                                    .flex_1(),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(t.sp(8.0))
                                .child(inspector_section_label(t, "快捷流转"))
                                .child(
                                    div()
                                        .flex()
                                        .gap(t.sp(8.0))
                                        .when(is_gif_vid, |r| {
                                            r.child(
                                                studio_button(
                                                    "ins-vid-pin",
                                                    t,
                                                    "贴为浮卡",
                                                    Some("sticky.svg"),
                                                    None,
                                                    ButtonVariant::Secondary,
                                                    ButtonSize::Md,
                                                    cx.listener(move |this, _, window, cx| {
                                                        this.dispatch_action(
                                                            HubAction::PinFile(p_pin_vid.clone()),
                                                            window,
                                                            cx,
                                                        );
                                                    }),
                                                )
                                                .flex_1(),
                                            )
                                        })
                                        .child(gallery_drag_button(
                                            "ins-vid-drag",
                                            t,
                                            "拖出文件",
                                            cx.listener(move |this, _, window, cx| {
                                                this.drag_recent_file(&p_drag_vid, window, cx);
                                            }),
                                        )),
                                )
                                .child(
                                    studio_button(
                                        "ins-vid-open-dir",
                                        t,
                                        "打开目录",
                                        Some("folder-open.svg"),
                                        None,
                                        ButtonVariant::Secondary,
                                        ButtonSize::Md,
                                        cx.listener({
                                            let dir = dir_path.clone();
                                            move |this, _, _, _| {
                                                (this.on_open_path)(&dir);
                                            }
                                        }),
                                    )
                                    .w_full(),
                                ),
                        )
                    })
                    .child(div().flex_1())
                    .child(divider(t))
                    // Tier 3: Two-Step Danger Delete (Release `on_click`)
                    .child(if confirm_del {
                        div()
                            .w_full()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(t.sp(8.0))
                            .child(
                                studio_button(
                                    "ins-confirm-delete-file",
                                    t,
                                    "确认删除",
                                    Some("trash.svg"),
                                    None,
                                    ButtonVariant::Danger,
                                    ButtonSize::Sm,
                                    cx.listener(move |this, _, _, cx| {
                                        this.delete_recent_item(&p_del, cx);
                                    }),
                                )
                                .flex_1(),
                            )
                            .child(studio_button(
                                "ins-cancel-delete-file",
                                t,
                                "取消",
                                None,
                                None,
                                ButtonVariant::Ghost,
                                ButtonSize::Sm,
                                cx.listener(|this, _, _, cx| {
                                    this.pending_delete = None;
                                    cx.notify();
                                }),
                            ))
                            .into_any_element()
                    } else {
                        div()
                            .w_full()
                            .flex()
                            .justify_end()
                            .child(studio_button(
                                "ins-delete-file",
                                t,
                                "删除文件",
                                Some("trash.svg"),
                                None,
                                ButtonVariant::Ghost,
                                ButtonSize::Sm,
                                cx.listener(move |this, _, _, cx| {
                                    this.delete_recent_item(&p_del, cx);
                                }),
                            ))
                            .into_any_element()
                    })
                    .into_any_element()
            }
        };

        shell.child(inner)
    }

    // -------------------------------------------------------------------------
    // Neutral Media Lightbox (`R_PANEL = 16px`, neutral charcoal backdrop)
    // -------------------------------------------------------------------------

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
            .bg(rgba(0x121315D9))
            .p(t.sp(24.0))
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
                    .rounded(px(theme::R_PANEL))
                    .bg(rgb(t.bg_surface))
                    .border_1()
                    .border_color(t.border_strong())
                    .shadow(t.float_shadows())
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .child(
                        div()
                            .h(t.sp(48.0))
                            .flex_shrink_0()
                            .bg(rgb(t.bg_surface))
                            .px(t.sp(16.0))
                            .border_b_1()
                            .border_color(t.border_subtle())
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(t.sp(12.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .gap(t.sp(12.0))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_ellipsis()
                                            .text_size(t.fs(14.0))
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .text_color(rgb(t.text_primary))
                                            .child(title),
                                    )
                                    .when(!meta.is_empty(), |row| {
                                        row.child(
                                            mono_text(t)
                                                .flex_shrink_0()
                                                .text_size(t.fs(12.0))
                                                .text_color(rgb(t.text_muted))
                                                .child(meta),
                                        )
                                    })
                                    .when(loading, |row| {
                                        row.child(
                                            div()
                                                .flex_shrink_0()
                                                .text_size(t.fs(12.0))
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
                                    .gap(t.sp(8.0))
                                    .when(is_gif, |row| {
                                        row.child(studio_button(
                                            "lightbox-pin",
                                            t,
                                            "贴为浮卡",
                                            Some("sticky.svg"),
                                            None,
                                            ButtonVariant::Secondary,
                                            ButtonSize::Sm,
                                            cx.listener(move |this, _, window, cx| {
                                                this.dispatch_action(
                                                    HubAction::PinFile(p_pin.clone()),
                                                    window,
                                                    cx,
                                                );
                                            }),
                                        ))
                                    })
                                    .child(studio_button(
                                        "lightbox-fav",
                                        t,
                                        if is_fav { "已收藏" } else { "收藏" },
                                        Some(if is_fav {
                                            "star-filled.svg"
                                        } else {
                                            "star.svg"
                                        }),
                                        None,
                                        ButtonVariant::Secondary,
                                        ButtonSize::Sm,
                                        cx.listener(move |this, _, _, cx| {
                                            this.toggle_media_favorite(&p_fav, cx);
                                        }),
                                    ))
                                    .child(studio_button(
                                        "lightbox-delete",
                                        t,
                                        if confirm_del {
                                            "确认删除"
                                        } else {
                                            "删除"
                                        },
                                        Some("trash.svg"),
                                        None,
                                        if confirm_del {
                                            ButtonVariant::Danger
                                        } else {
                                            ButtonVariant::Secondary
                                        },
                                        ButtonSize::Sm,
                                        cx.listener(move |this, _, _, cx| {
                                            this.delete_recent_item(&p_del, cx);
                                        }),
                                    ))
                                    .child(studio_icon_button(
                                        "lightbox-close",
                                        t,
                                        "close.svg",
                                        ButtonVariant::Ghost,
                                        ButtonSize::Sm,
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
                            .p(t.sp(16.0))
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
                                    .text_size(t.fs(13.0))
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
