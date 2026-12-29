use super::*;
use slate_ui::ocr_view::{
    ClickHandler, OcrActionStripProps, ocr_action_strip, ocr_dual_pane, ocr_source_pane,
    ocr_translate_bar, ocr_translation_pane,
};

impl HubView {
    // -------------------------------------------------------------------------
    // Tool 1: 识字翻译 (Shared Dual-Pane Workbench from `slate_ui::ocr_view`)
    // -------------------------------------------------------------------------

    pub(super) fn render_tool_ocr(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = &self.theme;
        let ocr_available = self.status.ocr_available;
        let translator_available = self.status.translator_available;
        let primary = self.config.ocr.primary_preset();
        let primary_ready = self.is_preset_cached_installed(primary);
        let source_text = self.ocr_source_input.read(cx).content.clone();
        let has_text = !source_text.trim().is_empty();
        let editor_focused = self
            .ocr_source_input
            .read(cx)
            .focus_handle
            .is_focused(window);
        let source_line_count = source_text
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .count();
        let source_meta = if self.ocr_busy {
            Some("正在识别图片文字…".to_string())
        } else {
            self.ocr_source_label
                .as_ref()
                .map(|lbl| format!("来源：{lbl}"))
        };

        let full_text_copy = source_text.clone();
        let full_text_pin = source_text.clone();
        let full_text_qr = source_text;
        let translated = self.ocr_translated.clone();
        let translate_error = self.ocr_translate_error.clone();
        let translating = self.ocr_translating;
        let current_dir = self.ocr_translate_dir;
        let stack_columns = f32::from(window.viewport_size().width) < 880.0 * t.ui_scale();

        let source_actions = if has_text {
            vec![
                studio_button(
                    "ocr-hub-copy-source",
                    t,
                    "复制",
                    None,
                    None,
                    ButtonVariant::Ghost,
                    ButtonSize::Sm,
                    cx.listener(move |this, _, _, cx| {
                        match slate_ui::clipboard::copy_text_to_clipboard(&full_text_copy) {
                            Ok(()) => {
                                this.set_toast(ToastState::Success("已复制原文".into()), true, cx);
                            }
                            Err(err) => {
                                this.set_toast(
                                    ToastState::Error(format!("复制失败: {err}")),
                                    true,
                                    cx,
                                );
                            }
                        }
                    }),
                )
                .into_any_element(),
                studio_button(
                    "ocr-hub-pin-source",
                    t,
                    "贴为浮卡",
                    None,
                    None,
                    ButtonVariant::Ghost,
                    ButtonSize::Sm,
                    cx.listener(move |this, _, window, cx| {
                        this.dispatch_action(HubAction::PinText(full_text_pin.clone()), window, cx);
                    }),
                )
                .into_any_element(),
                studio_button(
                    "ocr-hub-clear-source",
                    t,
                    "清空",
                    None,
                    None,
                    ButtonVariant::Ghost,
                    ButtonSize::Sm,
                    cx.listener(|this, _, window, cx| {
                        this.clear_ocr_workspace(cx);
                        this.ocr_source_input.read(cx).focus_handle.focus(window);
                    }),
                )
                .into_any_element(),
            ]
        } else {
            Vec::new()
        };

        let translation_actions = if let Some(res) = translated.clone() {
            let copy_t = res.text.clone();
            let pin_t = res.text;
            vec![
                studio_button(
                    "ocr-hub-swap-trans",
                    t,
                    "回填原文",
                    None,
                    None,
                    ButtonVariant::Ghost,
                    ButtonSize::Sm,
                    cx.listener(|this, _, _, cx| {
                        this.swap_translation_to_source(cx);
                    }),
                )
                .into_any_element(),
                studio_button(
                    "ocr-hub-pin-trans",
                    t,
                    "贴为浮卡",
                    None,
                    None,
                    ButtonVariant::Ghost,
                    ButtonSize::Sm,
                    cx.listener(move |this, _, window, cx| {
                        this.dispatch_action(HubAction::PinText(pin_t.clone()), window, cx);
                    }),
                )
                .into_any_element(),
                studio_button(
                    "ocr-hub-copy-trans",
                    t,
                    "复制译文",
                    None,
                    None,
                    ButtonVariant::Primary,
                    ButtonSize::Sm,
                    cx.listener(move |this, _, _, cx| {
                        match slate_ui::clipboard::copy_text_to_clipboard(&copy_t) {
                            Ok(()) => {
                                this.set_toast(ToastState::Success("已复制译文".into()), true, cx);
                            }
                            Err(err) => {
                                this.set_toast(
                                    ToastState::Error(format!("复制失败: {err}")),
                                    true,
                                    cx,
                                );
                            }
                        }
                    }),
                )
                .into_any_element(),
            ]
        } else {
            Vec::new()
        };

        let left_pane = ocr_source_pane(
            t,
            "ocr-source-scroll",
            self.ocr_source_input.clone(),
            editor_focused,
            source_line_count,
            has_text,
            "输入或粘贴原文（Enter 翻译，Shift+Enter 换行）",
            source_actions,
        )
        .when(!stack_columns, |d| d.flex_1().min_w_0())
        .when(stack_columns, |d| d.w_full());

        let right_pane = ocr_translation_pane(
            t,
            "ocr-translated-scroll",
            "ocr-hub-retry",
            translated.as_ref(),
            translate_error.as_deref(),
            translating,
            translator_available,
            translation_actions,
            cx.listener(|this, _, _, cx| {
                this.translate_ocr_content(cx);
            }),
        )
        .when(!stack_columns, |d| d.flex_1().min_w_0())
        .when(stack_columns, |d| d.w_full());

        div()
            .id("tool-ocr-scroll")
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scroll()
            .track_scroll(&self.main_scroll)
            .p(t.sp(24.0))
            .flex()
            .flex_col()
            .items_center()
            .child(
                div()
                    .w_full()
                    .max_w(t.sp(1360.0))
                    .flex_1()
                    .flex()
                    .flex_col()
                    .gap(t.sp(16.0))
                    .child(ocr_action_strip(
                        t,
                        OcrActionStripProps {
                            id_prefix: "hub-ocr-strip",
                            capture_screen: ocr_available.then(|| -> ClickHandler {
                                Box::new(cx.listener(|this, _, window, cx| {
                                    this.dispatch_action(HubAction::OcrWindow, window, cx);
                                }))
                            }),
                            import_clipboard: Some(Box::new(cx.listener(|this, _, _, cx| {
                                this.start_in_app_ocr_clipboard(cx);
                            }))),
                            pick_file: Some(Box::new(cx.listener(|this, _, _, cx| {
                                this.pick_and_ocr_file(cx);
                            }))),
                            model_label: primary.label(),
                            model_ready: primary_ready,
                            on_open_models: Some(Box::new(cx.listener(|this, _, _, cx| {
                                this.navigate_settings(SettingsSection::ModelsTools, cx);
                            }))),
                        },
                    ))
                    .child(ocr_translate_bar(
                        "hub-ocr-dir",
                        t,
                        current_dir,
                        translating,
                        translator_available,
                        source_meta,
                        |dir| -> ClickHandler {
                            Box::new(cx.listener(move |this, _, _, cx| {
                                this.ocr_translate_dir = dir;
                                let cur = this.ocr_source_input.read(cx).content.trim().to_string();
                                if !cur.is_empty() && !this.ocr_translating {
                                    this.run_translation_for(cur, cx);
                                } else {
                                    cx.notify();
                                }
                            }))
                        },
                        cx.listener(|this, _, _, cx| {
                            this.translate_ocr_content(cx);
                        }),
                    ))
                    .child(
                        ocr_dual_pane(stack_columns, left_pane, right_pane)
                            .flex_1()
                            .min_h(t.sp(420.0)),
                    )
                    .when(has_text, |page| {
                        page.child(
                            div()
                                .flex()
                                .items_center()
                                .justify_end()
                                .child(studio_button(
                                    "ocr-hub-generate-qr",
                                    t,
                                    "生成二维码",
                                    Some("qr-code.svg"),
                                    None,
                                    ButtonVariant::Secondary,
                                    ButtonSize::Md,
                                    cx.listener(move |this, _, window, cx| {
                                        this.dispatch_action(
                                            HubAction::GenerateQr(Some(full_text_qr.clone())),
                                            window,
                                            cx,
                                        );
                                    }),
                                )),
                        )
                    }),
            )
    }

    // -------------------------------------------------------------------------
    // Tool 2: 取色板 (Color Specimen Craft Moment)
    // -------------------------------------------------------------------------

    pub(super) fn render_tool_color(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = &self.theme;
        let active = self.active_color;
        let hex_val = format_color(active, ColorFormat::Hex);
        let rgb_val = format_color(active, ColorFormat::Rgb);
        let hsl_val = format_color(active, ColorFormat::Hsl);
        let color_note = format!("{hex_val}\n{rgb_val}\n{hsl_val}");
        let color_note_pin = color_note.clone();
        let color_u32 = ((active[0] as u32) << 16) | ((active[1] as u32) << 8) | (active[2] as u32);
        let swatch_ink = theme::contrast_fg(color_u32);
        let palette = self.color_palette.clone();
        let stack_specimen = f32::from(window.viewport_size().width) < 840.0 * t.ui_scale();
        let vp_w = f32::from(window.viewport_size().width);
        let s = t.ui_scale();
        let swatch_cols = if vp_w >= 1200.0 * s {
            6
        } else if vp_w >= 960.0 * s {
            5
        } else {
            4
        };

        div()
            .id("tool-color-scroll")
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scroll()
            .track_scroll(&self.main_scroll)
            .p(t.sp(24.0))
            .flex()
            .flex_col()
            .items_center()
            .child(
                div()
                    .w_full()
                    .max_w(t.sp(1160.0))
                    .flex()
                    .flex_col()
                    .gap(t.sp(20.0))
                    // Focal Color Specimen Card
                    .child(
                        studio_card(t)
                            .p(t.sp(20.0))
                            .gap(t.sp(20.0))
                            .child(
                                div()
                                    .w_full()
                                    .flex()
                                    .when(stack_specimen, |d| d.flex_col())
                                    .when(!stack_specimen, |d| d.flex_row())
                                    .gap(t.sp(20.0))
                                    // Tactile Active Specimen Swatch
                                    .child(
                                        div()
                                            .id("color-specimen-swatch")
                                            .when(!stack_specimen, |d| {
                                                d.w(t.sp(216.0)).flex_shrink_0()
                                            })
                                            .when(stack_specimen, |d| d.w_full())
                                            .h(t.sp(152.0))
                                            .p(t.sp(16.0))
                                            .rounded(px(theme::R_CONTROL))
                                            .bg(rgb(color_u32))
                                            .border_1()
                                            .border_color(t.border_subtle())
                                            .flex()
                                            .flex_col()
                                            .justify_between()
                                            .cursor_pointer()
                                            .tooltip(hub_tooltip(t, "点击复制 HEX"))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.copy_active_color_format(ColorFormat::Hex, cx);
                                            }))
                                            .child(
                                                div()
                                                    .text_size(t.fs(12.0))
                                                    .text_color(theme::with_alpha(swatch_ink, 0.72))
                                                    .child("当前色样"),
                                            )
                                            .child(
                                                mono_text(t)
                                                    .text_size(t.fs(20.0))
                                                    .font_weight(gpui::FontWeight::MEDIUM)
                                                    .text_color(rgb(swatch_ink))
                                                    .child(hex_val.clone()),
                                            ),
                                    )
                                    // Spec Table + Actions
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .flex()
                                            .flex_col()
                                            .justify_between()
                                            .gap(t.sp(12.0))
                                            .child(
                                                div()
                                                    .flex()
                                                    .flex_col()
                                                    .gap(t.sp(8.0))
                                                    .child(color_value_row(
                                                        "color-copy-hex",
                                                        t,
                                                        "HEX",
                                                        &hex_val,
                                                        cx.listener(|this, _, _, cx| {
                                                            this.copy_active_color_format(
                                                                ColorFormat::Hex,
                                                                cx,
                                                            );
                                                        }),
                                                    ))
                                                    .child(color_value_row(
                                                        "color-copy-rgb",
                                                        t,
                                                        "RGB",
                                                        &rgb_val,
                                                        cx.listener(|this, _, _, cx| {
                                                            this.copy_active_color_format(
                                                                ColorFormat::Rgb,
                                                                cx,
                                                            );
                                                        }),
                                                    ))
                                                    .child(color_value_row(
                                                        "color-copy-hsl",
                                                        t,
                                                        "HSL",
                                                        &hsl_val,
                                                        cx.listener(|this, _, _, cx| {
                                                            this.copy_active_color_format(
                                                                ColorFormat::Hsl,
                                                                cx,
                                                            );
                                                        }),
                                                    )),
                                            )
                                            .child(
                                                div()
                                                    .flex()
                                                    .flex_wrap()
                                                    .items_center()
                                                    .gap(t.sp(8.0))
                                                    .child(studio_button(
                                                        "tool-color-pick",
                                                        t,
                                                        "屏幕取色",
                                                        Some("color-picker.svg"),
                                                        Some("C"),
                                                        ButtonVariant::Primary,
                                                        ButtonSize::Md,
                                                        cx.listener(|this, _, window, cx| {
                                                            this.dispatch_action(
                                                                HubAction::ColorPicker,
                                                                window,
                                                                cx,
                                                            );
                                                        }),
                                                    ))
                                                    .child(studio_button(
                                                        "tool-color-to-card",
                                                        t,
                                                        "生成卡片",
                                                        Some("qr-code.svg"),
                                                        None,
                                                        ButtonVariant::Secondary,
                                                        ButtonSize::Md,
                                                        cx.listener(move |this, _, _, cx| {
                                                            this.open_in_card_page(
                                                                CardMode::TextNote,
                                                                &color_note,
                                                                None,
                                                                cx,
                                                            );
                                                        }),
                                                    ))
                                                    .child(studio_button(
                                                        "tool-color-pin",
                                                        t,
                                                        "贴为浮卡",
                                                        Some("sticky.svg"),
                                                        None,
                                                        ButtonVariant::Secondary,
                                                        ButtonSize::Md,
                                                        cx.listener(move |this, _, window, cx| {
                                                            this.dispatch_action(
                                                                HubAction::PinText(
                                                                    color_note_pin.clone(),
                                                                ),
                                                                window,
                                                                cx,
                                                            );
                                                        }),
                                                    )),
                                            ),
                                    ),
                            ),
                    )
                    // History Palette Card (`12px` swatch card, `4px` pad -> `8px` nested inner swatch)
                    .child(
                        studio_card(t)
                            .p(t.sp(20.0))
                            .gap(t.sp(12.0))
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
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
                                                    .text_size(t.fs(14.0))
                                                    .font_weight(gpui::FontWeight::MEDIUM)
                                                    .text_color(rgb(t.text_primary))
                                                    .child("历史色板"),
                                            )
                                            .child(
                                                mono_text(t)
                                                    .text_size(t.fs(12.0))
                                                    .text_color(rgb(t.text_muted))
                                                    .child(format!("{} / 24", palette.len())),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(t.sp(8.0))
                                            .when(palette.len() >= 2, |row| {
                                                let all_lines = palette
                                                    .iter()
                                                    .map(|&c| {
                                                        format!(
                                                            "{}  {}",
                                                            format_color(c, ColorFormat::Hex),
                                                            format_color(c, ColorFormat::Rgb)
                                                        )
                                                    })
                                                    .collect::<Vec<_>>()
                                                    .join("\n");
                                                row.child(studio_button(
                                                    "tool-color-pin-all",
                                                    t,
                                                    "全部贴为浮卡",
                                                    Some("sticky.svg"),
                                                    None,
                                                    ButtonVariant::Secondary,
                                                    ButtonSize::Sm,
                                                    cx.listener(move |this, _, window, cx| {
                                                        this.dispatch_action(
                                                            HubAction::PinText(all_lines.clone()),
                                                            window,
                                                            cx,
                                                        );
                                                    }),
                                                ))
                                            })
                                            .child(
                                                div()
                                                    .text_size(t.fs(12.0))
                                                    .text_color(rgb(t.text_muted))
                                                    .child("点击色块复制 HEX"),
                                            ),
                                    ),
                            )
                            .child(divider(t))
                            .child(if palette.is_empty() {
                                div()
                                    .py(t.sp(32.0))
                                    .flex()
                                    .flex_col()
                                    .items_center()
                                    .gap(t.sp(8.0))
                                    .child(
                                        svg()
                                            .path("palette.svg")
                                            .size(t.sp(24.0))
                                            .text_color(rgb(t.text_muted)),
                                    )
                                    .child(
                                        div()
                                            .text_size(t.fs(13.0))
                                            .text_color(rgb(t.text_muted))
                                            .child("尚无取色记录 · 点击「屏幕取色」或按 C 即可记录颜色"),
                                    )
                                    .into_any_element()
                            } else {
                                let eff_cols = if (2..=5).contains(&palette.len()) {
                                    palette.len().min(swatch_cols)
                                } else {
                                    swatch_cols
                                };
                                let mut swatch_rows = Vec::new();
                                for (row_idx, chunk) in palette.chunks(eff_cols).enumerate() {
                                    let pad = eff_cols.saturating_sub(chunk.len());
                                    let mut row =
                                        div().w_full().flex().flex_row().gap(t.sp(12.0));
                                    for (col_idx, &c) in chunk.iter().enumerate() {
                                        let idx = row_idx * eff_cols + col_idx;
                                        let is_cur = c == active;
                                        let c_hex = color_history::format_hex(c);
                                        let c_u32 = ((c[0] as u32) << 16)
                                            | ((c[1] as u32) << 8)
                                            | (c[2] as u32);
                                        let hover_b = t.border_strong();
                                        row = row.child(
                                            div()
                                                .id(("palette-chip", idx))
                                                .flex_1()
                                                .min_w_0()
                                                .p(px(theme::SPACE_1))
                                                .rounded(px(theme::R_CARD))
                                                .bg(rgb(t.bg_surface))
                                                .border_1()
                                                .border_color(if is_cur {
                                                    rgb(t.accent).into()
                                                } else {
                                                    t.border_subtle()
                                                })
                                                .flex()
                                                .flex_col()
                                                .gap(px(theme::SPACE_1))
                                                .cursor_pointer()
                                                .hover(move |s| {
                                                    s.border_color(if is_cur {
                                                        rgb(t.accent).into()
                                                    } else {
                                                        hover_b
                                                    })
                                                })
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.select_palette_color(c, cx);
                                                }))
                                                .child(
                                                    div()
                                                        .w_full()
                                                        .h(t.sp(52.0))
                                                        .rounded(theme::inner_radius(
                                                            theme::R_CARD,
                                                            theme::SPACE_1,
                                                        ))
                                                        .bg(rgb(c_u32))
                                                        .border_1()
                                                        .border_color(t.border_subtle()),
                                                )
                                                .child(
                                                    div()
                                                        .px(px(theme::SPACE_1))
                                                        .py(px(2.0))
                                                        .flex()
                                                        .items_center()
                                                        .justify_between()
                                                        .child(
                                                            mono_text(t)
                                                                .whitespace_nowrap()
                                                                .text_size(t.fs(12.0))
                                                                .font_weight(
                                                                    gpui::FontWeight::MEDIUM,
                                                                )
                                                                .text_color(rgb(t.text_primary))
                                                                .child(c_hex),
                                                        )
                                                        .child(
                                                            studio_icon_button(
                                                                ("palette-del", idx),
                                                                t,
                                                                "close.svg",
                                                                ButtonVariant::Ghost,
                                                                ButtonSize::Sm,
                                                                cx.listener(
                                                                    move |this, _, _, cx| {
                                                                        cx.stop_propagation();
                                                                        this.remove_palette_color(
                                                                            c, cx,
                                                                        );
                                                                    },
                                                                ),
                                                            )
                                                            .size(t.sp(20.0))
                                                            .tooltip(hub_tooltip(t, "移除色块")),
                                                        ),
                                                ),
                                        );
                                    }
                                    for _ in 0..pad {
                                        row = row.child(div().flex_1().min_w_0());
                                    }
                                    swatch_rows.push(row);
                                }
                                div()
                                    .w_full()
                                    .flex()
                                    .flex_col()
                                    .gap(t.sp(12.0))
                                    .children(swatch_rows)
                                    .into_any_element()
                            }),
                    ),
            )
    }

    // -------------------------------------------------------------------------
    // Tool 3: 码签工坊 (Multi-Line Live QR & Text Card Maker)
    // -------------------------------------------------------------------------

    pub(super) fn render_tool_qr(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = &self.theme;
        let card_mode = self.card_mode;
        let current_text = self.card_text_input.read(cx).content.trim().to_string();
        let decoded_qr = self.card_decoded_qr.clone();
        let preview_img = self.card_preview_img.clone();
        let preview_error = self.card_preview_error.clone();
        let byte_len = current_text.len();
        let qr_over_limit = card_mode == CardMode::QrCode && byte_len > qr::MAX_QR_CONTENT_BYTES;
        let stack_preview = f32::from(window.viewport_size().width) < 880.0 * t.ui_scale();

        div()
            .id("tool-qr-scroll")
            .flex_1()
            .min_h_0()
            .w_full()
            .when(stack_preview, |d| d.overflow_y_scroll())
            .when(!stack_preview, |d| d.overflow_hidden())
            .track_scroll(&self.main_scroll)
            .p(t.sp(24.0))
            .flex()
            .flex_col()
            .items_center()
            .child(
                div()
                    .w_full()
                    .max_w(t.sp(1200.0))
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .gap(t.sp(16.0))
                    // Crisp Top Source Strip (replaces 3 heavy equal trigger cards)
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(t.sp(8.0))
                            .child(studio_button(
                                "qr-strip-scan",
                                t,
                                "屏幕扫码",
                                Some("scan-qr.svg"),
                                Some("Q"),
                                ButtonVariant::Primary,
                                ButtonSize::Md,
                                cx.listener(|this, _, window, cx| {
                                    this.dispatch_action(HubAction::ScanQr, window, cx);
                                }),
                            ))
                            .child(studio_button(
                                "qr-strip-file",
                                t,
                                "图片解码",
                                Some("folder-open.svg"),
                                None,
                                ButtonVariant::Secondary,
                                ButtonSize::Md,
                                cx.listener(|this, _, _, cx| {
                                    this.pick_and_scan_qr_file(cx);
                                }),
                            ))
                            .child(studio_button(
                                "qr-strip-clip",
                                t,
                                "粘贴剪贴板",
                                Some("paste.svg"),
                                None,
                                ButtonVariant::Secondary,
                                ButtonSize::Md,
                                cx.listener(|this, _, _, cx| {
                                    this.load_clipboard_into_card(cx);
                                }),
                            )),
                    )
                    // Asymmetric 55/45 Workbench (Multi-line Live Editor | Pinned Preview Mat)
                    .child(
                        div()
                            .w_full()
                            .flex_1()
                            .min_h_0()
                            .when(stack_preview, |d| d.flex_col().min_h(t.sp(420.0)))
                            .when(!stack_preview, |d| d.flex_row().overflow_hidden())
                            .flex()
                            .gap(t.sp(16.0))
                            // Left: Multi-line Content Input + Mode Switch
                            .child(
                                studio_card(t)
                                    .p(t.sp(16.0))
                                    .gap(t.sp(12.0))
                                    .when(!stack_preview, |d| {
                                        d.flex_1().min_w_0().min_h_0().h_full().overflow_hidden()
                                    })
                                    .when(stack_preview, |d| d.w_full())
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
                                                    .gap(t.sp(8.0))
                                                    .child(
                                                        div()
                                                            .text_size(t.fs(14.0))
                                                            .font_weight(gpui::FontWeight::MEDIUM)
                                                            .text_color(rgb(t.text_primary))
                                                            .child("卡片内容"),
                                                    )
                                                    .when(card_mode == CardMode::QrCode, |row| {
                                                        row.child(
                                                            mono_text(t)
                                                                .text_size(t.fs(11.0))
                                                                .text_color(rgb(if qr_over_limit {
                                                                    t.danger
                                                                } else {
                                                                    t.text_muted
                                                                }))
                                                                .child(format!(
                                                                    "{byte_len} / {} B",
                                                                    qr::MAX_QR_CONTENT_BYTES
                                                                )),
                                                        )
                                                    }),
                                            )
                                            .child(
                                                segmented_trough(t)
                                                    .child(segmented_item(
                                                        "card-mode-qr",
                                                        t,
                                                        "二维码",
                                                        card_mode == CardMode::QrCode,
                                                        cx.listener(|this, _, _, cx| {
                                                            this.card_mode = CardMode::QrCode;
                                                            this.rebuild_card_preview(cx);
                                                        }),
                                                    ))
                                                    .child(segmented_item(
                                                        "card-mode-note",
                                                        t,
                                                        "文本浮卡",
                                                        card_mode == CardMode::TextNote,
                                                        cx.listener(|this, _, _, cx| {
                                                            this.card_mode = CardMode::TextNote;
                                                            this.rebuild_card_preview(cx);
                                                        }),
                                                    )),
                                            ),
                                    )
                                    .child(multiline_input_box(
                                        t,
                                        "card-text-scroll",
                                        self.card_text_input.clone(),
                                        "输入链接、多行文本或表格，右侧实时预览",
                                        window,
                                        cx,
                                    ))
                                    .when_some(decoded_qr, |col, decoded| {
                                        let is_url = qr::is_http_url(&decoded);
                                        let copy_d = decoded.clone();
                                        let open_d = decoded.clone();
                                        col.child(divider(t)).child(
                                            div()
                                                .p(t.sp(12.0))
                                                .rounded(px(theme::R_CONTROL))
                                                .bg(t.ctl_fill())
                                                .border_1()
                                                .border_color(t.border_subtle())
                                                .flex()
                                                .flex_col()
                                                .gap(t.sp(8.0))
                                                .child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .gap(t.sp(8.0))
                                                        .child(status_dot(t.success, 6.0))
                                                        .child(
                                                            div()
                                                                .text_size(t.fs(12.0))
                                                                .font_weight(
                                                                    gpui::FontWeight::MEDIUM,
                                                                )
                                                                .text_color(rgb(t.text_primary))
                                                                .child("解码结果"),
                                                        ),
                                                )
                                                .child(
                                                    mono_text(t)
                                                        .text_size(t.fs(12.0))
                                                        .text_color(rgb(t.text_secondary))
                                                        .child(decoded),
                                                )
                                                .child(
                                                    div()
                                                        .flex()
                                                        .gap(t.sp(8.0))
                                                        .child(studio_button(
                                                            "qr-decoded-copy",
                                                            t,
                                                            "复制内容",
                                                            Some("edit-copy.svg"),
                                                            None,
                                                            ButtonVariant::Secondary,
                                                            ButtonSize::Sm,
                                                            cx.listener(move |this, _, _, cx| {
                                                                match slate_ui::clipboard::copy_text_to_clipboard(&copy_d) {
                                                                    Ok(()) => this.set_toast(
                                                                        ToastState::Success("已复制解码内容".into()),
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
                                                        .when(is_url, |r| {
                                                            r.child(studio_button(
                                                                "qr-decoded-open",
                                                                t,
                                                                "打开链接",
                                                                Some("open-external.svg"),
                                                                None,
                                                                ButtonVariant::Primary,
                                                                ButtonSize::Sm,
                                                                cx.listener(move |this, _, _, _| {
                                                                    (this.on_open_path)(Path::new(
                                                                        &open_d,
                                                                    ));
                                                                }),
                                                            ))
                                                        }),
                                                ),
                                        )
                                    }),
                            )
                            // Right: Archival Preview Mat + Export Actions
                            .child(
                                studio_card(t)
                                    .p(t.sp(16.0))
                                    .gap(t.sp(12.0))
                                    .when(!stack_preview, |d| {
                                        d.w(t.sp(344.0))
                                            .flex_shrink_0()
                                            .min_h_0()
                                            .h_full()
                                            .overflow_hidden()
                                    })
                                    .when(stack_preview, |d| d.w_full())
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .child(
                                                div()
                                                    .text_size(t.fs(14.0))
                                                    .font_weight(gpui::FontWeight::MEDIUM)
                                                    .text_color(rgb(t.text_primary))
                                                    .child("实时预览"),
                                            )
                                            .child(
                                                div()
                                                    .text_size(t.fs(12.0))
                                                    .text_color(rgb(t.text_muted))
                                                    .child(match card_mode {
                                                        CardMode::QrCode => "二维码",
                                                        CardMode::TextNote => "浮卡图",
                                                    }),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .w_full()
                                            .flex_1()
                                            .min_h(t.sp(240.0))
                                            .rounded(px(theme::R_CONTROL))
                                            .bg(t.thumb_well())
                                            .border_1()
                                            .border_color(t.border_subtle())
                                            .p(t.sp(12.0))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .child(if let Some(render_img) = preview_img {
                                                img(render_img)
                                                    .size_full()
                                                    .object_fit(ObjectFit::Contain)
                                                    .into_any_element()
                                            } else if let Some(err_msg) = preview_error {
                                                div()
                                                    .flex()
                                                    .flex_col()
                                                    .items_center()
                                                    .gap(t.sp(12.0))
                                                    .px(t.sp(12.0))
                                                    .child(
                                                        div()
                                                            .text_size(t.fs(12.0))
                                                            .text_color(rgb(t.text_secondary))
                                                            .text_center()
                                                            .child(err_msg),
                                                    )
                                                    .when(card_mode == CardMode::QrCode, |col| {
                                                        col.child(studio_button(
                                                            "qr-switch-to-note",
                                                            t,
                                                            "转为文本浮卡",
                                                            Some("sticky.svg"),
                                                            None,
                                                            ButtonVariant::Secondary,
                                                            ButtonSize::Sm,
                                                            cx.listener(|this, _, _, cx| {
                                                                this.card_mode = CardMode::TextNote;
                                                                this.rebuild_card_preview(cx);
                                                            }),
                                                        ))
                                                    })
                                                    .into_any_element()
                                            } else {
                                                svg()
                                                    .path(match card_mode {
                                                        CardMode::QrCode => "qr-code.svg",
                                                        CardMode::TextNote => "sticky.svg",
                                                    })
                                                    .size(t.sp(24.0))
                                                    .text_color(rgb(t.text_muted))
                                                    .into_any_element()
                                            }),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(t.sp(8.0))
                                            .child(
                                                studio_button(
                                                    "qr-preview-copy",
                                                    t,
                                                    "复制",
                                                    Some("edit-copy.svg"),
                                                    None,
                                                    ButtonVariant::Secondary,
                                                    ButtonSize::Sm,
                                                    cx.listener(|this, _, _, cx| {
                                                        this.copy_card_preview(cx);
                                                    }),
                                                )
                                                .flex_1(),
                                            )
                                            .child(
                                                studio_button(
                                                    "qr-preview-save",
                                                    t,
                                                    "保存",
                                                    Some("document-save.svg"),
                                                    None,
                                                    ButtonVariant::Secondary,
                                                    ButtonSize::Sm,
                                                    cx.listener(|this, _, _, cx| {
                                                        this.save_card_preview(cx);
                                                    }),
                                                )
                                                .flex_1(),
                                            )
                                            .child(
                                                studio_button(
                                                    "qr-preview-pin",
                                                    t,
                                                    "贴为浮卡",
                                                    Some("sticky.svg"),
                                                    None,
                                                    ButtonVariant::Primary,
                                                    ButtonSize::Sm,
                                                    cx.listener(move |this, _, window, cx| {
                                                        if qr_over_limit {
                                                            this.set_toast(
                                                                ToastState::Error(format!(
                                                                    "内容超过 {} 字节，请精简或切换为文本浮卡",
                                                                    qr::MAX_QR_CONTENT_BYTES
                                                                )),
                                                                true,
                                                                cx,
                                                            );
                                                            return;
                                                        }
                                                        let action = match (
                                                            card_mode,
                                                            current_text.is_empty(),
                                                        ) {
                                                            (CardMode::QrCode, false) => {
                                                                HubAction::GenerateQr(Some(
                                                                    current_text.clone(),
                                                                ))
                                                            }
                                                            (CardMode::QrCode, true) => {
                                                                HubAction::GenerateQr(None)
                                                            }
                                                            (CardMode::TextNote, false) => {
                                                                HubAction::PinText(
                                                                    current_text.clone(),
                                                                )
                                                            }
                                                            (CardMode::TextNote, true) => {
                                                                HubAction::StickyNote
                                                            }
                                                        };
                                                        this.dispatch_action(action, window, cx);
                                                    }),
                                                )
                                                .flex_1(),
                                            ),
                                    ),
                            ),
                    ),
            )
    }
}
