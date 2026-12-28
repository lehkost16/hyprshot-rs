use super::*;

impl HubView {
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
        let source_empty = source_text.trim().is_empty();
        let has_text = !source_empty;
        let source_label = self
            .ocr_source_label
            .clone()
            .unwrap_or_else(|| "可输入或粘贴文本".to_string());
        let full_text_copy = source_text.clone();
        let full_text_pin = source_text.clone();
        let full_text_qr = source_text.clone();
        let translated = self.ocr_translated.clone();
        let translate_error = self.ocr_translate_error.clone();
        let translating = self.ocr_translating;
        let current_dir = self.ocr_translate_dir;
        let source_lines: Vec<String> = source_text
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(str::to_string)
            .collect();
        let translated_lines: Vec<String> = translated
            .as_ref()
            .map(|res| {
                res.text
                    .lines()
                    .map(str::trim)
                    .filter(|l| !l.is_empty())
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        let stack_columns = f32::from(window.viewport_size().width) < 840.0 * t.ui_scale();

        div()
            .id("tool-ocr-scroll")
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scroll()
            .track_scroll(&self.main_scroll)
            .p(px(24.0))
            .flex()
            .flex_col()
            .gap(px(16.0))
            .child(
                div()
                    .w_full()
                    .flex()
                    .gap(px(12.0))
                    .when(ocr_available, |row| {
                        row.child(tool_hero_trigger(
                            t,
                            "框选屏幕提字",
                            "选取桌面区域识别",
                            "ocr.svg",
                            true,
                            cx.listener(|this, _, window, cx| {
                                this.dispatch_action(HubAction::OcrWindow, window, cx);
                            }),
                        ))
                    })
                    .child(tool_hero_trigger(
                        t,
                        "导入剪贴板",
                        "识别图片或载入文字",
                        "sticky.svg",
                        false,
                        cx.listener(|this, _, _, cx| {
                            this.start_in_app_ocr_clipboard(cx);
                        }),
                    ))
                    .child(tool_hero_trigger(
                        t,
                        "本地图片",
                        "从文件提取文字",
                        "folder-open.svg",
                        false,
                        cx.listener(|this, _, _, cx| {
                            this.pick_and_ocr_file(cx);
                        }),
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .text_size(t.fs(13.0))
                                    .text_color(rgb(t.text_secondary))
                                    .child(format!("当前来源: {source_label}")),
                            )
                            .when(self.ocr_busy, |d| {
                                d.child(
                                    div()
                                        .text_size(t.fs(13.0))
                                        .font_weight(gpui::FontWeight::MEDIUM)
                                        .text_color(rgb(t.accent))
                                        .child("识别中…"),
                                )
                            }),
                    )
                    .child(
                        div()
                            .px(t.sp(10.0))
                            .py(t.sp(4.5))
                            .rounded(px(999.0))
                            .bg(t.ctl_fill())
                            .border_1()
                            .border_color(t.hairline())
                            .whitespace_nowrap()
                            .text_xs()
                            .text_color(rgb(if primary_ready {
                                t.text_secondary
                            } else {
                                t.amber
                            }))
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.navigate_settings(SettingsSection::OcrModels, cx);
                                }),
                            )
                            .child(if primary_ready {
                                format!("模型: {} · 切换", primary.label())
                            } else {
                                format!("{} 未下载 · 去配置", primary.label())
                            }),
                    ),
            )
            // Unified Translation Control Bar bridging Source -> Translation
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(10.0))
                    .child(
                        segmented_trough(t).children(
                            [
                                TranslateDirection::Auto,
                                TranslateDirection::ToZh,
                                TranslateDirection::ToEn,
                            ]
                            .into_iter()
                            .enumerate()
                            .map(|(i, dir)| {
                                filter_pill(
                                    ("ocr-trans-dir", i),
                                    t,
                                    dir.label().to_string(),
                                    current_dir == dir,
                                    cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.ocr_translate_dir = dir;
                                        let cur = this
                                            .ocr_source_input
                                            .read(cx)
                                            .content
                                            .trim()
                                            .to_string();
                                        if !cur.is_empty() && !this.ocr_translating {
                                            this.run_translation_for(cur, cx);
                                        } else {
                                            cx.notify();
                                        }
                                    }),
                                )
                            }),
                        ),
                    )
                    .when(translator_available, |row| {
                        row.child(
                            studio_pill_button(
                                "ocr-trans-run",
                                t,
                                if translating {
                                    "翻译中…"
                                } else {
                                    "立即翻译"
                                },
                                Some("translate.svg"),
                                PillTone::Primary,
                                cx.listener(|this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.translate_ocr_content(cx);
                                }),
                            )
                            .h(t.sp(32.0))
                            .px(t.sp(14.0)),
                        )
                    }),
            )
            // Symmetrical Input (Source) | Output (Translation) Workbench
            .child(
                div()
                    .w_full()
                    .flex()
                    .when(stack_columns, |d| d.flex_col())
                    .when(!stack_columns, |d| d.flex_row())
                    .gap(px(16.0))
                    // Left Column: Source Text + Per-Line Quick Copy
                    .child(
                        surface_card_box(t)
                            .when(!stack_columns, |d| d.flex_1().min_w_0())
                            .when(stack_columns, |d| d.w_full())
                            .child(
                                div()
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
                                            .child(
                                                svg()
                                                    .path("ocr.svg")
                                                    .size(t.sp(16.0))
                                                    .text_color(rgb(t.text_secondary)),
                                            )
                                            .child(
                                                div()
                                                    .text_sm()
                                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                                    .text_color(rgb(t.text_primary))
                                                    .child(if source_lines.len() > 1 {
                                                        format!("原文 · {} 行", source_lines.len())
                                                    } else {
                                                        "原文".to_string()
                                                    }),
                                            ),
                                    )
                                    .when(has_text, |row| {
                                        row.child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(6.0))
                                                .child(small_pill_btn(
                                                    t,
                                                    "复制原文",
                                                    false,
                                                    cx.listener(move |this, _, _, cx| {
                                                        let _ =
                                                            slate_ui::clipboard::copy_text_to_clipboard(
                                                                &full_text_copy,
                                                            );
                                                        this.toast = ToastState::Success(
                                                            "已复制原文".into(),
                                                        );
                                                        cx.notify();
                                                    }),
                                                ))
                                                .child(small_pill_btn(
                                                    t,
                                                    "转便贴",
                                                    false,
                                                    cx.listener(move |this, _, window, cx| {
                                                        this.dispatch_action(
                                                            HubAction::PinText(full_text_pin.clone()),
                                                            window,
                                                            cx,
                                                        );
                                                    }),
                                                ))
                                                .child(small_pill_btn(
                                                    t,
                                                    "清空",
                                                    false,
                                                    cx.listener(|this, _, window, cx| {
                                                        this.clear_ocr_workspace(cx);
                                                        this.ocr_source_input
                                                            .read(cx)
                                                            .focus_handle
                                                            .focus(window);
                                                        window.prevent_default();
                                                        cx.stop_propagation();
                                                    }),
                                                )),
                                        )
                                    }),
                            )
                            .child(multiline_input_box(
                                t,
                                "ocr-source-scroll",
                                self.ocr_source_input.clone(),
                                "输入或粘贴中/英文（Shift+Enter 换行，Enter 翻译）",
                                window,
                                cx,
                            )),
                    )
                    // Right Column: Symmetrical Always-Visible Translation Result Panel
                    .child(
                        surface_card_box(t)
                            .when(!stack_columns, |d| d.flex_1().min_w_0())
                            .when(stack_columns, |d| d.w_full())
                            .child(
                                div()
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
                                            .child(
                                                svg()
                                                    .path("translate.svg")
                                                    .size(t.sp(16.0))
                                                    .text_color(rgb(if translated.is_some() {
                                                        t.accent
                                                    } else {
                                                        t.text_secondary
                                                    })),
                                            )
                                            .child(
                                                div()
                                                    .text_sm()
                                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                                    .text_color(rgb(if translated.is_some() {
                                                        t.accent
                                                    } else {
                                                        t.text_primary
                                                    }))
                                                    .child(
                                                        translated
                                                            .as_ref()
                                                            .map(TranslateResult::badge_label)
                                                            .unwrap_or_else(|| "译文".to_string()),
                                                    ),
                                            ),
                                    )
                                    .when_some(translated.clone(), |bar, res| {
                                        let copy_t = res.text.clone();
                                        let pin_t = res.text.clone();
                                        bar.child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(6.0))
                                                .child(small_pill_btn(
                                                    t,
                                                    "回填原文",
                                                    false,
                                                    cx.listener(|this, _, _, cx| {
                                                        cx.stop_propagation();
                                                        this.swap_translation_to_source(cx);
                                                    }),
                                                ))
                                                .child(small_pill_btn(
                                                    t,
                                                    "转便贴",
                                                    false,
                                                    cx.listener(move |this, _, window, cx| {
                                                        cx.stop_propagation();
                                                        this.dispatch_action(
                                                            HubAction::PinText(pin_t.clone()),
                                                            window,
                                                            cx,
                                                        );
                                                    }),
                                                ))
                                                .child(small_pill_btn(
                                                    t,
                                                    "复制译文",
                                                    true,
                                                    cx.listener(move |this, _, _, cx| {
                                                        cx.stop_propagation();
                                                        let _ =
                                                            slate_ui::clipboard::copy_text_to_clipboard(
                                                                &copy_t,
                                                            );
                                                        this.toast = ToastState::Success(
                                                            "已复制译文".into(),
                                                        );
                                                        cx.notify();
                                                    }),
                                                )),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .id("ocr-translated-scroll")
                                    .w_full()
                                    .min_h(t.sp(156.0))
                                    .max_h(t.sp(280.0))
                                    .overflow_y_scroll()
                                    .px(px(12.0))
                                    .py(px(10.0))
                                    .rounded(px(8.0))
                                    .bg(if translated.is_some() {
                                        rgb(t.accent_bg).into()
                                    } else {
                                        t.ctl_fill()
                                    })
                                    .border_1()
                                    .border_color(if translate_error.is_some() {
                                        rgb(t.danger_border).into()
                                    } else if translated.is_some() {
                                        rgb(t.accent_border).into()
                                    } else {
                                        t.hairline()
                                    })
                                    .child(if translating {
                                        div()
                                            .text_sm()
                                            .text_color(rgb(t.accent))
                                            .child("正在翻译…")
                                            .into_any_element()
                                    } else if let Some(err) = translate_error {
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap(px(10.0))
                                            .child(
                                                div()
                                                    .text_sm()
                                                    .text_color(rgb(t.danger))
                                                    .child(format!("翻译失败：{err}")),
                                            )
                                            .child(
                                                div().flex().child(small_pill_btn(
                                                    t,
                                                    "重试",
                                                    false,
                                                    cx.listener(|this, _, _, cx| {
                                                        cx.stop_propagation();
                                                        this.translate_ocr_content(cx);
                                                    }),
                                                )),
                                            )
                                            .into_any_element()
                                    } else if translated.is_some() {
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap(px(4.0))
                                            .children(translated_lines.iter().map(|line| {
                                                div()
                                                    .text_size(t.fs(14.5))
                                                    .text_color(rgb(t.text_primary))
                                                    .child(line.clone())
                                            }))
                                            .into_any_element()
                                    } else if !translator_available {
                                        div()
                                            .text_sm()
                                            .text_color(rgb(t.text_muted))
                                            .child("未检测到 curl，无法发起在线翻译")
                                            .into_any_element()
                                    } else {
                                        div()
                                            .text_sm()
                                            .text_color(rgb(t.text_muted))
                                            .child(
                                                "点击「立即翻译」、按 Enter 或切换目标语言即可在此显示译文",
                                            )
                                            .into_any_element()
                                    }),
                            ),
                    ),
            )
            .when(has_text, |page| {
                page.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_end()
                        .child(
                            studio_pill_button(
                                "ocr-hub-generate-qr",
                                t,
                                "生成二维码",
                                Some("qr-code.svg"),
                                PillTone::Secondary,
                                cx.listener(move |this, _, window, cx| {
                                    this.dispatch_action(
                                        HubAction::GenerateQr(Some(full_text_qr.clone())),
                                        window,
                                        cx,
                                    );
                                }),
                            )
                            .h(t.sp(32.0)),
                        ),
                )
            })
    }

    // -------------------------------------------------------------------------
    // View 4: Color Picker & Synced Palette
    // -------------------------------------------------------------------------

    pub(super) fn render_tool_color(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        let active = self.active_color;
        let hex_val = format_color(active, ColorFormat::Hex);
        let rgb_val = format_color(active, ColorFormat::Rgb);
        let hsl_val = format_color(active, ColorFormat::Hsl);
        let color_note = format!("{hex_val}\n{rgb_val}\n{hsl_val}");
        let color_note_pin = color_note.clone();
        let color_u32 = ((active[0] as u32) << 16) | ((active[1] as u32) << 8) | (active[2] as u32);
        let palette = self.color_palette.clone();

        div()
            .id("tool-color-scroll")
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scroll()
            .track_scroll(&self.main_scroll)
            .p(px(24.0))
            .flex()
            .flex_col()
            .gap(px(16.0))
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_row()
                    .gap(px(12.0))
                    .child(color_picker_hero_card(
                        t,
                        cx.listener(|this, _, window, cx| {
                            this.dispatch_action(HubAction::ColorPicker, window, cx);
                        }),
                    ))
                    .child(
                        surface_card_box(t)
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .w_full()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(14.0))
                                    .child(
                                        div()
                                            .size(t.sp(84.0))
                                            .flex_shrink_0()
                                            .rounded(px(10.0))
                                            .bg(rgb(color_u32))
                                            .border_1()
                                            .border_color(t.hairline_strong()),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .flex()
                                            .flex_col()
                                            .gap(px(4.0))
                                            .child(color_value_row(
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
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .justify_end()
                                    .gap(px(6.0))
                                    .child(small_pill_btn(
                                        t,
                                        "生成色卡 →",
                                        false,
                                        cx.listener(move |this, _, _, cx| {
                                            this.open_in_card_page(
                                                CardMode::TextNote,
                                                &color_note,
                                                None,
                                                cx,
                                            );
                                        }),
                                    ))
                                    .child(small_pill_btn(
                                        t,
                                        "直接贴图",
                                        true,
                                        cx.listener(move |this, _, window, cx| {
                                            this.dispatch_action(
                                                HubAction::PinText(color_note_pin.clone()),
                                                window,
                                                cx,
                                            );
                                        }),
                                    )),
                            ),
                    ),
            )
            .child(
                surface_card(t)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(rgb(t.text_primary))
                                    .child(format!("历史色板（{} / 24）", palette.len())),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .when(palette.len() >= 2, |row| {
                                        let all_kv = palette
                                            .iter()
                                            .enumerate()
                                            .map(|(idx, &c)| {
                                                format!(
                                                    "Color {}: {}  {}",
                                                    idx + 1,
                                                    format_color(c, ColorFormat::Hex),
                                                    format_color(c, ColorFormat::Rgb)
                                                )
                                            })
                                            .collect::<Vec<_>>()
                                            .join("\n");
                                        row.child(small_pill_btn(
                                            t,
                                            "全部转便贴",
                                            false,
                                            cx.listener(move |this, _, window, cx| {
                                                this.dispatch_action(
                                                    HubAction::PinText(all_kv.clone()),
                                                    window,
                                                    cx,
                                                );
                                            }),
                                        ))
                                    })
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(rgb(t.text_muted))
                                            .child("点击色块复制 HEX"),
                                    ),
                            ),
                    )
                    .child(divider(t))
                    .child(if palette.is_empty() {
                        div()
                            .py(px(40.0))
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap(px(10.0))
                            .child(
                                svg()
                                    .path("palette.svg")
                                    .size(t.sp(44.0))
                                    .text_color(rgb(t.text_muted)),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(rgb(t.text_muted))
                                    .child("尚无取色历史 · 左侧「屏幕放大取色」会自动沉淀色卡"),
                            )
                            .into_any_element()
                    } else {
                        div()
                            .w_full()
                            .flex()
                            .flex_wrap()
                            .gap(px(10.0))
                            .children(palette.into_iter().map(|c| {
                                let is_cur = c == active;
                                let c_hex = color_history::format_hex(c);
                                let c_u32 =
                                    ((c[0] as u32) << 16) | ((c[1] as u32) << 8) | (c[2] as u32);
                                let hover_b = t.hairline_strong();
                                let del_hover = t.danger;
                                div()
                                    .w(t.sp(124.0))
                                    .p(px(8.0))
                                    .rounded(px(10.0))
                                    .bg(if is_cur {
                                        rgb(t.accent_bg).into()
                                    } else {
                                        t.ctl_fill()
                                    })
                                    .border_1()
                                    .border_color(if is_cur {
                                        rgb(t.accent).into()
                                    } else {
                                        t.hairline()
                                    })
                                    .flex()
                                    .flex_col()
                                    .gap(px(6.0))
                                    .cursor_pointer()
                                    .hover(move |s| {
                                        s.border_color(if is_cur {
                                            rgb(t.accent).into()
                                        } else {
                                            hover_b
                                        })
                                    })
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, _, cx| {
                                            this.select_palette_color(c, cx);
                                        }),
                                    )
                                    .child(
                                        div()
                                            .w_full()
                                            .h(t.sp(44.0))
                                            .rounded(px(7.0))
                                            .bg(rgb(c_u32))
                                            .border_1()
                                            .border_color(t.hairline()),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .child(
                                                div()
                                                    .whitespace_nowrap()
                                                    .text_size(t.fs(12.5))
                                                    .font_weight(gpui::FontWeight::MEDIUM)
                                                    .text_color(rgb(t.text_primary))
                                                    .child(c_hex),
                                            )
                                            .child(
                                                div()
                                                    .px(px(4.0))
                                                    .text_sm()
                                                    .text_color(rgb(t.text_muted))
                                                    .hover(move |s| s.text_color(rgb(del_hover)))
                                                    .on_mouse_down(
                                                        MouseButton::Left,
                                                        cx.listener(move |this, _, _, cx| {
                                                            cx.stop_propagation();
                                                            this.remove_palette_color(c, cx);
                                                        }),
                                                    )
                                                    .child("×"),
                                            ),
                                    )
                            }))
                            .into_any_element()
                    }),
            )
    }

    // -------------------------------------------------------------------------
    // View 5: QR & Text Note Card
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
        let stack_preview = f32::from(window.viewport_size().width) < 820.0 * t.ui_scale();

        div()
            .id("tool-qr-scroll")
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scroll()
            .track_scroll(&self.main_scroll)
            .p(px(24.0))
            .flex()
            .flex_col()
            .gap(px(16.0))
            .child(
                div()
                    .w_full()
                    .flex()
                    .gap(px(12.0))
                    .child(tool_hero_trigger(
                        t,
                        "屏幕扫码",
                        "框选二维码并复制",
                        "scan-qr.svg",
                        true,
                        cx.listener(|this, _, window, cx| {
                            this.dispatch_action(HubAction::ScanQr, window, cx);
                        }),
                    ))
                    .child(tool_hero_trigger(
                        t,
                        "图片解码",
                        "从本地图片识别",
                        "folder-open.svg",
                        false,
                        cx.listener(|this, _, _, cx| {
                            this.pick_and_scan_qr_file(cx);
                        }),
                    ))
                    .child(tool_hero_trigger(
                        t,
                        "读取剪贴板",
                        "载入文本生成卡片",
                        "edit-copy.svg",
                        false,
                        cx.listener(|this, _, _, cx| {
                            this.load_clipboard_into_card(cx);
                        }),
                    )),
            )
            .child(
                div()
                    .w_full()
                    .flex()
                    .when(stack_preview, |d| d.flex_col())
                    .when(!stack_preview, |d| d.flex_row())
                    .gap(px(12.0))
                    .child(
                        surface_card_box(t)
                            .when(!stack_preview, |d| d.flex_1().min_w_0())
                            .when(stack_preview, |d| d.w_full())
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                            .text_color(rgb(t.text_primary))
                                            .child("内容与样式"),
                                    )
                                    .child(
                                        segmented_trough(t)
                                            .child(filter_pill(
                                                "card-mode-qr",
                                                t,
                                                "二维码".to_string(),
                                                card_mode == CardMode::QrCode,
                                                cx.listener(|this, _, _, cx| {
                                                    this.card_mode = CardMode::QrCode;
                                                    this.rebuild_card_preview(cx);
                                                }),
                                            ))
                                            .child(filter_pill(
                                                "card-mode-note",
                                                t,
                                                "便签卡".to_string(),
                                                card_mode == CardMode::TextNote,
                                                cx.listener(|this, _, _, cx| {
                                                    this.card_mode = CardMode::TextNote;
                                                    this.rebuild_card_preview(cx);
                                                }),
                                            )),
                                    ),
                            )
                            .child(divider(t))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(div().flex_1().min_w_0().child(inline_input_box(
                                        t,
                                        self.card_text_input.clone(),
                                        "输入网址、文本或表格内容后按 Enter 实时预览",
                                        window,
                                        cx,
                                    )))
                                    .child(small_pill_btn(
                                        t,
                                        "预览",
                                        true,
                                        cx.listener(|this, _, _, cx| {
                                            this.rebuild_card_preview(cx);
                                        }),
                                    )),
                            )
                            .when_some(decoded_qr, |col, decoded| {
                                let is_url = qr::is_http_url(&decoded);
                                let copy_d = decoded.clone();
                                let open_d = decoded.clone();
                                col.child(divider(t)).child(
                                    div()
                                        .p(px(10.0))
                                        .rounded(px(8.0))
                                        .bg(rgb(t.success_bg))
                                        .border_1()
                                        .border_color(rgb(t.success_border))
                                        .flex()
                                        .flex_col()
                                        .gap(px(6.0))
                                        .child(
                                            div()
                                                .text_size(t.fs(13.0))
                                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                                .text_color(rgb(t.success))
                                                .child("二维码解析结果"),
                                        )
                                        .child(
                                            div()
                                                .text_sm()
                                                .text_color(rgb(t.text_primary))
                                                .child(decoded),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .gap(px(6.0))
                                                .child(small_pill_btn(
                                                    t,
                                                    "复制内容",
                                                    false,
                                                    cx.listener(move |this, _, _, cx| {
                                                        let _ =
                                                            slate_ui::clipboard::copy_text_to_clipboard(
                                                                &copy_d,
                                                            );
                                                        this.toast =
                                                            ToastState::Success("已复制".into());
                                                        cx.notify();
                                                    }),
                                                ))
                                                .when(is_url, |r| {
                                                    r.child(small_pill_btn(
                                                        t,
                                                        "打开链接",
                                                        true,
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
                    .child(
                        surface_card_box(t)
                            .when(!stack_preview, |d| d.w(t.sp(292.0)).flex_shrink_0())
                            .when(stack_preview, |d| d.w_full())
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(rgb(t.text_primary))
                                    .child("实时卡片预览"),
                            )
                            .child(divider(t))
                            .child(
                                div()
                                    .w_full()
                                    .h(t.sp(196.0))
                                    .rounded(px(10.0))
                                    .bg(t.thumb_well())
                                    .border_1()
                                    .border_color(t.hairline())
                                    .p(px(10.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(if let Some(render_img) = preview_img {
                                        img(render_img)
                                            .size_full()
                                            .object_fit(ObjectFit::Contain)
                                            .into_any_element()
                                    } else {
                                        svg()
                                            .path(match card_mode {
                                                CardMode::QrCode => "qr-code.svg",
                                                CardMode::TextNote => "sticky.svg",
                                            })
                                            .size(t.sp(40.0))
                                            .text_color(rgb(t.text_muted))
                                            .into_any_element()
                                    }),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(4.0))
                                    .child(small_pill_btn(
                                        t,
                                        "复制",
                                        false,
                                        cx.listener(|this, _, _, cx| {
                                            this.copy_card_preview(cx);
                                        }),
                                    ))
                                    .child(small_pill_btn(
                                        t,
                                        "保存",
                                        false,
                                        cx.listener(|this, _, _, cx| {
                                            this.save_card_preview(cx);
                                        }),
                                    ))
                                    .child(small_pill_btn(
                                        t,
                                        "贴到桌面",
                                        true,
                                        cx.listener(move |this, _, window, cx| {
                                            let action = match (card_mode, current_text.is_empty())
                                            {
                                                (CardMode::QrCode, false) => {
                                                    HubAction::GenerateQr(Some(
                                                        current_text.clone(),
                                                    ))
                                                }
                                                (CardMode::QrCode, true) => {
                                                    HubAction::GenerateQr(None)
                                                }
                                                (CardMode::TextNote, false) => {
                                                    HubAction::PinText(current_text.clone())
                                                }
                                                (CardMode::TextNote, true) => {
                                                    HubAction::StickyNote
                                                }
                                            };
                                            this.dispatch_action(action, window, cx);
                                        }),
                                    )),
                            ),
                    ),
            )
    }

    // -------------------------------------------------------------------------
    // View 6: Settings (4 Clean Sub-Sections)
    // -------------------------------------------------------------------------
}
