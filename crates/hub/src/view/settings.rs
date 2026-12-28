use super::*;

fn nearest_option_key<'a>(val: f32, options: &[(f32, &'a str)]) -> &'a str {
    options
        .iter()
        .min_by(|a, b| (a.0 - val).abs().total_cmp(&(b.0 - val).abs()))
        .map(|(_, k)| *k)
        .unwrap_or("1.0")
}

impl HubView {
    pub(super) fn render_settings(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = &self.theme;
        let section = self.settings_section;

        div()
            .id("settings-scroll")
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scroll()
            .track_scroll(&self.main_scroll)
            .p(px(24.0))
            .flex()
            .flex_col()
            .gap(px(18.0))
            .child(
                segmented_trough(t)
                    .child(filter_pill(
                        "settings-tab-general",
                        t,
                        "常规".to_string(),
                        section == SettingsSection::General,
                        cx.listener(|this, _, _, cx| {
                            this.settings_section = SettingsSection::General;
                            cx.notify();
                        }),
                    ))
                    .child(filter_pill(
                        "settings-tab-stage",
                        t,
                        "舞台与浮卡".to_string(),
                        section == SettingsSection::Stage,
                        cx.listener(|this, _, _, cx| {
                            this.settings_section = SettingsSection::Stage;
                            cx.notify();
                        }),
                    ))
                    .child(filter_pill(
                        "settings-tab-capture",
                        t,
                        "采集与录屏".to_string(),
                        section == SettingsSection::Capture,
                        cx.listener(|this, _, _, cx| {
                            this.settings_section = SettingsSection::Capture;
                            cx.notify();
                        }),
                    ))
                    .child(filter_pill(
                        "settings-tab-ocr",
                        t,
                        "离线模型".to_string(),
                        section == SettingsSection::OcrModels,
                        cx.listener(|this, _, _, cx| {
                            this.settings_section = SettingsSection::OcrModels;
                            cx.notify();
                        }),
                    ))
                    .child(filter_pill(
                        "settings-tab-external",
                        t,
                        "自定义".to_string(),
                        section == SettingsSection::External,
                        cx.listener(|this, _, _, cx| {
                            this.settings_section = SettingsSection::External;
                            cx.notify();
                        }),
                    )),
            )
            .child(match section {
                SettingsSection::General => self.render_general_settings(cx).into_any_element(),
                SettingsSection::Stage => self.render_stage_settings(cx).into_any_element(),
                SettingsSection::Capture => self.render_capture_settings(cx).into_any_element(),
                SettingsSection::OcrModels => self.render_ocr_settings(cx).into_any_element(),
                SettingsSection::External => {
                    self.render_external_settings(window, cx).into_any_element()
                }
            })
    }

    pub(super) fn render_stage_settings(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        let tint_key = slate_core::NoteTint::from_key(&self.config.stage.default_tint).as_key();
        let fs_key = nearest_option_key(
            self.config.stage.default_font_size,
            &[(12.5, "12.5"), (14.5, "14.5"), (16.5, "16.5"), (19.0, "19")],
        );
        let op_key = nearest_option_key(
            self.config.stage.default_opacity,
            &[(1.0, "1.0"), (0.92, "0.92"), (0.82, "0.82"), (0.70, "0.70")],
        );
        let monospace = self.config.stage.default_monospace;
        let auto_fmt = self.config.stage.auto_format_clipboard;

        div().flex().flex_col().gap(px(16.0)).child(settings_group(
            t,
            "浮卡与便贴默认",
            Some("保存后同步应用到当前工作便贴与新创建的独立浮卡".into()),
            surface_card(t)
                .child(segmented_row_id(
                    "stage-tint",
                    t,
                    "palette.svg",
                    "默认纸张色调",
                    tint_key,
                    &[
                        ("Paper", "纸白"),
                        ("Amber", "暖琥珀"),
                        ("Sage", "青苔"),
                        ("Sky", "晴空"),
                        ("Rose", "玫瑰"),
                    ],
                    cx,
                    |this, val, cx| {
                        this.config.stage.default_tint = val.to_string();
                        this.persist_change("已保存", cx);
                    },
                ))
                .child(divider(t))
                .child(segmented_row_id(
                    "stage-font-size",
                    t,
                    "draw-text.svg",
                    "默认字号",
                    fs_key,
                    &[
                        ("12.5", "小"),
                        ("14.5", "标准"),
                        ("16.5", "较大"),
                        ("19", "大"),
                    ],
                    cx,
                    |this, val, cx| {
                        if let Ok(v) = val.parse::<f32>() {
                            this.config.stage.default_font_size = v;
                            this.persist_change("已保存", cx);
                        }
                    },
                ))
                .child(divider(t))
                .child(segmented_row_id(
                    "stage-opacity",
                    t,
                    "sliders.svg",
                    "默认不透明度",
                    op_key,
                    &[
                        ("1.0", "100%"),
                        ("0.92", "92%"),
                        ("0.82", "82%"),
                        ("0.70", "70%"),
                    ],
                    cx,
                    |this, val, cx| {
                        if let Ok(v) = val.parse::<f32>() {
                            this.config.stage.default_opacity = v;
                            this.persist_change("已保存", cx);
                        }
                    },
                ))
                .child(divider(t))
                .child(compact_toggle_row(
                    t,
                    "keyboard.svg",
                    "默认等宽字体",
                    monospace,
                    cx.listener(|this, _, _, cx| {
                        this.config.stage.default_monospace = !this.config.stage.default_monospace;
                        this.persist_change("已保存", cx);
                    }),
                ))
                .child(divider(t))
                .child(compact_toggle_row(
                    t,
                    "table.svg",
                    "剪贴板自动识别排版",
                    auto_fmt,
                    cx.listener(|this, _, _, cx| {
                        this.config.stage.auto_format_clipboard =
                            !this.config.stage.auto_format_clipboard;
                        this.persist_change("已保存", cx);
                    }),
                )),
        ))
    }

    pub(super) fn render_general_settings(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        let media_root = self
            .status
            .screenshots_dir_resolved
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| self.status.screenshots_dir_resolved.clone());
        let media_root_label = compact_home_path(&media_root);
        let naming_preset = normalize_filename_preset(&self.config.filename_template);
        let auto_cleanup = self.config.auto_cleanup;
        let cleanup_days = match self.config.auto_cleanup_days {
            3 => "3",
            14 => "14",
            30 => "30",
            _ => "7",
        };
        let notification = self.config.notification;
        let tray_running = self.status.tray_running;
        let tray_autostart = self.status.tray_autostart;
        let launch = if self.config.launch.eq_ignore_ascii_case("tray") {
            "tray"
        } else {
            "studio"
        };
        let health_checks = self.status.health_checks.clone();

        div()
            .flex()
            .flex_col()
            .gap(px(16.0))
            .child(settings_group(
                t,
                "存储",
                None,
                surface_card(t)
                    .child(path_row(
                        t,
                        "folder-open.svg",
                        "数据目录",
                        &media_root_label,
                        "打开",
                        cx.listener(move |this, _, _, _| {
                            let _ = std::fs::create_dir_all(&media_root);
                            (this.on_open_path)(&media_root);
                        }),
                    ))
                    .child(divider(t))
                    .child(segmented_row(
                        t,
                        "draw-text.svg",
                        "文件命名",
                        naming_preset,
                        &[
                            (DEFAULT_FILENAME_PRESET, "时间戳"),
                            ("%a_%Y%m%d-%H%M%S", "应用+时间"),
                            ("shot_%Y%m%d_%i", "序号"),
                        ],
                        cx,
                        |this, val, cx| {
                            this.config.filename_template = val.to_string();
                            this.persist_change("已保存", cx);
                        },
                    ))
                    .child(divider(t))
                    .child(compact_toggle_row(
                        t,
                        "trash.svg",
                        "定时清理历史",
                        auto_cleanup,
                        cx.listener(|this, _, _, cx| {
                            this.config.auto_cleanup = !this.config.auto_cleanup;
                            this.persist_change("已保存", cx);
                        }),
                    ))
                    .when(auto_cleanup, |card| {
                        card.child(divider(t))
                            .child(segmented_row_id(
                                "cleanup-days",
                                t,
                                "timer.svg",
                                "保留天数",
                                cleanup_days,
                                &[("3", "3天"), ("7", "7天"), ("14", "14天"), ("30", "30天")],
                                cx,
                                |this, val, cx| {
                                    if let Ok(days) = val.parse::<u32>() {
                                        this.config.auto_cleanup_days = days;
                                        this.persist_change("已保存", cx);
                                    }
                                },
                            ))
                            .child(divider(t))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(10.0))
                                    .child(
                                        div()
                                            .text_size(t.fs(12.0))
                                            .text_color(rgb(t.text_muted))
                                            .child("仅清理超期未收藏的截图与录屏，已收藏项永久保留"),
                                    )
                                    .child(small_pill_btn(
                                        t,
                                        "立即清理",
                                        false,
                                        cx.listener(|this, _, _, cx| {
                                            this.run_cleanup_now(cx);
                                        }),
                                    )),
                            )
                    }),
            ))
            .child(settings_group(
                t,
                "应用",
                None,
                surface_card(t)
                    .child(segmented_row(
                        t,
                        "settings.svg",
                        "启动方式",
                        launch,
                        &[("studio", "打开工作台"), ("tray", "驻留托盘")],
                        cx,
                        |this, val, cx| {
                            this.config.launch = val.to_string();
                            this.persist_change("已保存", cx);
                        },
                    ))
                    .child(divider(t))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(10.0))
                            .child(row_icon_label(t, "slate-mark.svg", "系统托盘"))
                            .child(if tray_running {
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(div().size(t.sp(7.0)).rounded_full().bg(rgb(t.success)))
                                    .child(
                                        div()
                                            .text_size(t.fs(13.0))
                                            .text_color(rgb(t.success))
                                            .child("运行中"),
                                    )
                                    .into_any_element()
                            } else {
                                small_pill_btn(
                                    t,
                                    "启动",
                                    true,
                                    cx.listener(|this, _, _, cx| {
                                        (this.on_launch_tray)();
                                        this.status.tray_running = true;
                                        this.toast = ToastState::Success("托盘已启动".into());
                                        cx.notify();
                                    }),
                                )
                                .into_any_element()
                            }),
                    )
                    .child(divider(t))
                    .child(compact_toggle_row(
                        t,
                        "play.svg",
                        "开机自启",
                        tray_autostart,
                        cx.listener(|this, _, _, cx| {
                            let next = !this.status.tray_autostart;
                            match (this.on_toggle_tray_autostart)(next) {
                                Ok(()) => {
                                    this.status.tray_autostart = next;
                                    this.toast = ToastState::Success(if next {
                                        "已开启自启".into()
                                    } else {
                                        "已关闭自启".into()
                                    });
                                }
                                Err(err) => {
                                    this.toast = ToastState::Error(format!("{err}"));
                                }
                            }
                            cx.notify();
                        }),
                    ))
                    .child(divider(t))
                    .child(compact_toggle_row(
                        t,
                        "sparkles.svg",
                        "桌面通知",
                        notification,
                        cx.listener(|this, _, _, cx| {
                            this.config.notification = !this.config.notification;
                            this.persist_change("已保存", cx);
                        }),
                    )),
            ))
            .when(cfg!(any(target_os = "macos", target_os = "windows")), |col| {
                col.child(settings_group(
                    t,
                    "全局快捷键",
                    Some(
                        if cfg!(target_os = "windows") {
                            "点击按键槽后直接按下组合键，Esc 取消；保存后即时生效"
                        } else {
                            "点击按键槽后直接按下组合键，Esc 取消；保存后重启托盘生效"
                        }
                        .into(),
                    ),
                    surface_card(t)
                        .child(self.hotkey_recorder_row(
                            t,
                            "capture-area.svg",
                            "智能截图",
                            HotkeyTarget::Capture,
                            self.config.hotkeys_capture.as_str(),
                            cx,
                        ))
                        .child(divider(t))
                        .child(self.hotkey_recorder_row(
                            t,
                            "capture-record.svg",
                            "区域录屏",
                            HotkeyTarget::Record,
                            self.config.hotkeys_record.as_str(),
                            cx,
                        ))
                        .child(divider(t))
                        .child(self.hotkey_recorder_row(
                            t,
                            "capture-longshot.svg",
                            "滚动长截图",
                            HotkeyTarget::Longshot,
                            self.config.hotkeys_longshot.as_str(),
                            cx,
                        ))
                        .child(divider(t))
                        .child(self.hotkey_recorder_row(
                            t,
                            "ocr.svg",
                            "文字识别",
                            HotkeyTarget::Ocr,
                            self.config.hotkeys_ocr.as_str(),
                            cx,
                        )),
                ))
            })
            .child(settings_group(
                t,
                if cfg!(target_os = "macos") {
                    "系统权限与状态"
                } else {
                    "环境状态"
                },
                Some(t.source_label.clone()),
                surface_card(t)
                    .child(div().flex().flex_wrap().gap(px(8.0)).children(
                        health_checks.into_iter().map(|hc| {
                            div()
                                .px(t.sp(11.0))
                                .py(t.sp(5.0))
                                .rounded(px(999.0))
                                .bg(t.ctl_fill())
                                .border_1()
                                .border_color(t.hairline())
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(div().size(t.sp(7.0)).rounded_full().bg(rgb(if hc.ok {
                                    t.success
                                } else {
                                    t.danger
                                })))
                                .child(
                                    div()
                                        .text_size(t.fs(12.5))
                                        .text_color(rgb(t.text_primary))
                                        .child(hc.name),
                                )
                        }),
                    ))
                    .when(cfg!(target_os = "macos"), |c| {
                        c.child(divider(t)).child(path_row(
                            t,
                            "settings.svg",
                            "系统隐私设置",
                            "授予屏幕录制与输入监控权限",
                            "打开系统设置",
                            cx.listener(|this, _, _, _| {
                                (this.on_open_path)(Path::new(
                                    "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture",
                                ));
                            }),
                        ))
                    }),
            ))
    }

    fn hotkey_recorder_row(
        &self,
        t: &StudioTheme,
        icon: &'static str,
        label: &'static str,
        target: HotkeyTarget,
        value: &str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let is_recording = self.recording_hotkey == Some(target);
        let has_value = !value.trim().is_empty();
        let display = if is_recording {
            "请按下快捷键…".to_string()
        } else {
            format_hotkey_display(value)
        };
        let row_id = format!("hotkey-record-{label}");
        let clear_id = format!("hotkey-clear-{label}");

        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(row_icon_label(t, icon, label))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .when(!is_recording && has_value, |el| {
                        el.child(
                            div()
                                .id(SharedString::from(clear_id))
                                .px(t.sp(8.0))
                                .py(t.sp(5.0))
                                .rounded(px(7.0))
                                .cursor_pointer()
                                .text_size(t.fs(12.0))
                                .text_color(rgb(t.text_muted))
                                .hover(|s| s.text_color(rgb(t.text_primary)))
                                .child("清除")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.recording_hotkey = None;
                                    let toast = if cfg!(target_os = "windows") {
                                        "已清除"
                                    } else {
                                        "已清除（重启托盘生效）"
                                    };
                                    this.set_hotkey_value(target, String::new(), toast, cx);
                                })),
                        )
                    })
                    .child(
                        div()
                            .id(SharedString::from(row_id))
                            .px(t.sp(12.0))
                            .py(t.sp(5.0))
                            .rounded(px(7.0))
                            .cursor_pointer()
                            .border_1()
                            .border_color(if is_recording {
                                gpui::Hsla::from(rgb(t.accent))
                            } else {
                                t.hairline()
                            })
                            .bg(if is_recording {
                                gpui::Hsla::from(rgba((t.accent << 8) | 0x24))
                            } else {
                                t.ctl_fill()
                            })
                            .text_size(t.fs(12.5))
                            .font_weight(if is_recording {
                                gpui::FontWeight::MEDIUM
                            } else {
                                gpui::FontWeight::NORMAL
                            })
                            .text_color(if is_recording {
                                rgb(t.accent)
                            } else if has_value {
                                rgb(t.text_primary)
                            } else {
                                rgb(t.text_muted)
                            })
                            .child(display)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.recording_hotkey = if this.recording_hotkey == Some(target) {
                                    None
                                } else {
                                    window.focus(&this.focus_handle);
                                    Some(target)
                                };
                                cx.notify();
                            })),
                    ),
            )
    }

    pub(super) fn render_capture_settings(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        let file_type = normalize_file_type_key(&self.config.file_type);
        let self_timer_str = self.config.self_timer_seconds.to_string();
        let active_tool = normalize_default_tool(&self.config.editor.active_tool);
        let auto_deactivate = self.config.editor.auto_deactivate_tool_after_draw;
        let exit_copy = self.config.editor.exit_after_copy;
        let exit_save = self.config.editor.exit_after_save;

        let rec_format = normalize_record_format_key(&self.config.record_format);
        let rec_is_gif = is_gif_format(rec_format);
        let rec_quality = normalize_record_quality_key(&self.config.record_quality);
        let rec_fps = if rec_is_gif {
            effective_gif_fps(self.config.record_fps).to_string()
        } else {
            self.config.record_fps.to_string()
        };
        let rec_fps_options: &[(&'static str, &'static str)] = if rec_is_gif {
            &[("10", "10fps"), ("15", "15fps"), ("24", "24fps")]
        } else {
            &[("24", "24fps"), ("30", "30fps"), ("60", "60fps")]
        };
        let rec_hide_cursor = self.config.record_hide_cursor;
        let rec_audio = self.config.record_audio;
        let rec_show_keys = self.config.record_show_keys;
        let rec_keys_pos = normalize_record_keys_position_key(&self.config.record_keys_position);
        let rec_after = normalize_record_after_save_key(&self.config.record_after_save);
        let ls_fps = effective_longshot_fps(self.config.longshot_fps).to_string();
        let ls_dir = normalize_longshot_direction_key(&self.config.longshot_direction);
        let ls_after = normalize_longshot_after_save_key(&self.config.longshot_after_save);

        div()
            .flex()
            .flex_col()
            .gap(px(16.0))
            .child(settings_group(
                t,
                "截图与标注",
                None,
                surface_card(t)
                    .child(segmented_row_id(
                        "shot-format",
                        t,
                        "capture-area.svg",
                        "格式",
                        file_type,
                        &[("png", "PNG"), ("jpeg", "JPEG")],
                        cx,
                        |this, val, cx| {
                            this.config.file_type = val.to_string();
                            this.persist_change("已保存", cx);
                        },
                    ))
                    .child(divider(t))
                    .child(segmented_row(
                        t,
                        "timer.svg",
                        "默认延时",
                        &self_timer_str,
                        &[("0", "关闭"), ("3", "3s"), ("5", "5s"), ("10", "10s")],
                        cx,
                        |this, val, cx| {
                            if let Ok(v) = val.parse::<u32>() {
                                this.config.self_timer_seconds = v;
                                this.persist_change("已保存", cx);
                            }
                        },
                    ))
                    .child(divider(t))
                    .child(icon_segmented_row(
                        "shot-tool",
                        t,
                        "capture-annotate.svg",
                        "默认工具",
                        active_tool,
                        &[
                            ("None", "capture-area.svg", None),
                            ("Rectangle", "draw-rectangle.svg", None),
                            ("Arrow", "draw-arrow.svg", None),
                            ("Pencil", "draw-freehand.svg", None),
                            ("Mosaic", "pixelart-trace.svg", None),
                        ],
                        cx,
                        |this, val, cx| {
                            this.config.editor.active_tool = val.to_string();
                            this.persist_change("已保存", cx);
                        },
                    ))
                    .child(divider(t))
                    .child(compact_toggle_row(
                        t,
                        "cursor-pointer.svg",
                        "画完回指针",
                        auto_deactivate,
                        cx.listener(|this, _, _, cx| {
                            this.config.editor.auto_deactivate_tool_after_draw =
                                !this.config.editor.auto_deactivate_tool_after_draw;
                            this.persist_change("已保存", cx);
                        }),
                    ))
                    .child(divider(t))
                    .child(compact_toggle_row(
                        t,
                        "edit-copy.svg",
                        "复制后关闭",
                        exit_copy,
                        cx.listener(|this, _, _, cx| {
                            this.config.editor.exit_after_copy =
                                !this.config.editor.exit_after_copy;
                            this.persist_change("已保存", cx);
                        }),
                    ))
                    .child(divider(t))
                    .child(compact_toggle_row(
                        t,
                        "document-save.svg",
                        "保存后关闭",
                        exit_save,
                        cx.listener(|this, _, _, cx| {
                            this.config.editor.exit_after_save =
                                !this.config.editor.exit_after_save;
                            this.persist_change("已保存", cx);
                        }),
                    )),
            ))
            .child(settings_group(
                t,
                "录屏",
                None,
                surface_card(t)
                    .child(segmented_row_id(
                        "rec-format",
                        t,
                        "capture-record.svg",
                        "格式",
                        rec_format,
                        &[("mp4", "MP4"), ("gif", "GIF")],
                        cx,
                        |this, val, cx| {
                            this.config.record_format = val.to_string();
                            this.config.record_fps =
                                adjust_fps_for_record_format(this.config.record_fps, val);
                            this.persist_change("已保存", cx);
                        },
                    ))
                    .child(divider(t))
                    .child(segmented_row_id(
                        "rec-quality",
                        t,
                        "sliders.svg",
                        "画质",
                        rec_quality,
                        &[("compact", "紧凑"), ("balanced", "均衡"), ("high", "高清")],
                        cx,
                        |this, val, cx| {
                            this.config.record_quality = val.to_string();
                            this.persist_change("已保存", cx);
                        },
                    ))
                    .child(divider(t))
                    .child(segmented_row_id(
                        "rec-fps",
                        t,
                        "timer.svg",
                        "帧率",
                        &rec_fps,
                        rec_fps_options,
                        cx,
                        |this, val, cx| {
                            if let Ok(v) = val.parse::<u32>() {
                                this.config.record_fps = v;
                                this.persist_change("已保存", cx);
                            }
                        },
                    ))
                    .child(divider(t))
                    .child(compact_toggle_row(
                        t,
                        "cursor-pointer.svg",
                        "录制光标",
                        !rec_hide_cursor,
                        cx.listener(|this, _, _, cx| {
                            this.config.record_hide_cursor = !this.config.record_hide_cursor;
                            this.persist_change("已保存", cx);
                        }),
                    ))
                    .when(!rec_is_gif, |card| {
                        card.child(divider(t)).child(compact_toggle_row(
                            t,
                            "volume-on.svg",
                            "录制声音",
                            rec_audio,
                            cx.listener(|this, _, _, cx| {
                                this.config.record_audio = !this.config.record_audio;
                                this.persist_change("已保存", cx);
                            }),
                        ))
                    })
                    .child(divider(t))
                    .child(compact_toggle_row(
                        t,
                        "keyboard.svg",
                        "键盘与鼠标动效",
                        rec_show_keys,
                        cx.listener(|this, _, _, cx| {
                            this.config.record_show_keys = !this.config.record_show_keys;
                            this.persist_change("已保存", cx);
                        }),
                    ))
                    .when(rec_show_keys, |card| {
                        card.child(divider(t)).child(segmented_row_id(
                            "rec-keys-pos",
                            t,
                            "horizontal.svg",
                            "键位位置",
                            rec_keys_pos,
                            &[
                                ("bottom-left", "左下"),
                                ("bottom-center", "居中"),
                                ("bottom-right", "右下"),
                            ],
                            cx,
                            |this, val, cx| {
                                this.config.record_keys_position = val.to_string();
                                this.persist_change("已保存", cx);
                            },
                        ))
                    })
                    .child(divider(t))
                    .child(icon_segmented_row(
                        "rec-after",
                        t,
                        "dialog-ok.svg",
                        "完成后",
                        rec_after,
                        &[
                            ("save", "document-save.svg", Some("保存")),
                            ("copy", "edit-copy.svg", Some("复制")),
                            ("open", "open-external.svg", Some("打开")),
                        ],
                        cx,
                        |this, val, cx| {
                            this.config.record_after_save = val.to_string();
                            this.persist_change("已保存", cx);
                        },
                    )),
            ))
            .child(settings_group(
                t,
                "长截图",
                None,
                surface_card(t)
                    .child(segmented_row_id(
                        "ls-fps",
                        t,
                        "timer.svg",
                        "帧率",
                        &ls_fps,
                        &[("24", "24fps"), ("30", "30fps"), ("60", "60fps")],
                        cx,
                        |this, val, cx| {
                            if let Ok(v) = val.parse::<u32>() {
                                this.config.longshot_fps = v;
                                this.persist_change("已保存", cx);
                            }
                        },
                    ))
                    .child(divider(t))
                    .child(segmented_row_id(
                        "ls-direction",
                        t,
                        "horizontal.svg",
                        "滚动方向",
                        ls_dir,
                        &[
                            ("auto", "自动"),
                            ("vertical", "纵向"),
                            ("horizontal", "横向"),
                        ],
                        cx,
                        |this, val, cx| {
                            this.config.longshot_direction = val.to_string();
                            this.persist_change("已保存", cx);
                        },
                    ))
                    .child(divider(t))
                    .child(icon_segmented_row(
                        "ls-after",
                        t,
                        "capture-longshot.svg",
                        "完成后",
                        ls_after,
                        &[
                            ("save", "document-save.svg", Some("保存")),
                            ("copy", "edit-copy.svg", Some("复制")),
                            ("edit", "capture-annotate.svg", Some("标注")),
                            ("open", "open-external.svg", Some("打开")),
                        ],
                        cx,
                        |this, val, cx| {
                            this.config.longshot_after_save = val.to_string();
                            this.persist_change("已保存", cx);
                        },
                    )),
            ))
    }

    pub(super) fn render_ocr_settings(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        let ocr_order = self.config.ocr.ordered_all_presets();
        let ocr_total = ocr_order.len();
        let ocr_auto_dl = self.config.ocr.auto_download;
        let ocr_open_window = self.config.ocr.open_result_window;
        let ocr_downloading = self.ocr_downloading;
        let voice_auto_dl = self.config.voice.auto_download;
        let voice_lang = self.config.voice.resolved_language();
        let voice_target = self.config.voice.default_target.as_str();
        let asr_downloading = self.asr_downloading;

        div()
            .flex()
            .flex_col()
            .gap(px(16.0))
            .child(settings_group(
                t,
                "离线 OCR",
                None,
                surface_card(t)
                    .child(compact_toggle_row(
                        t,
                        "ocr.svg",
                        "自动下载",
                        ocr_auto_dl,
                        cx.listener(|this, _, _, cx| {
                            this.toggle_ocr_auto_download(cx);
                        }),
                    ))
                    .child(divider(t))
                    .child(compact_toggle_row(
                        t,
                        "open-external.svg",
                        "识别后自动打开结果窗口",
                        ocr_open_window,
                        cx.listener(|this, _, _, cx| {
                            this.toggle_ocr_open_result_window(cx);
                        }),
                    ))
                    .child(divider(t))
                    .children(ocr_order.into_iter().enumerate().map(|(idx, preset)| {
                        let installed = self.is_preset_cached_installed(preset);
                        let is_downloading = ocr_downloading == Some(preset);
                        let can_up = idx > 0;
                        let can_down = idx + 1 < ocr_total;
                        let is_primary = idx == 0;

                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(10.0))
                            .py(px(4.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .gap(px(10.0))
                                    .child(
                                        div()
                                            .px(t.sp(8.0))
                                            .py(t.sp(3.0))
                                            .rounded(px(6.0))
                                            .bg(rgb(if is_primary {
                                                t.accent_bg
                                            } else {
                                                t.bg_input
                                            }))
                                            .text_size(t.fs(12.5))
                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                            .text_color(rgb(if is_primary {
                                                t.accent
                                            } else {
                                                t.text_secondary
                                            }))
                                            .child(format!("#{}", idx + 1)),
                                    )
                                    .child(
                                        div()
                                            .whitespace_nowrap()
                                            .text_sm()
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .text_color(rgb(t.text_primary))
                                            .child(preset.label()),
                                    )
                                    .child(
                                        div()
                                            .text_size(t.fs(12.5))
                                            .text_color(rgb(t.text_muted))
                                            .child(preset.subtitle()),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        div()
                                            .px(t.sp(9.0))
                                            .py(t.sp(3.0))
                                            .rounded(px(999.0))
                                            .bg(if installed {
                                                rgb(t.success_bg).into()
                                            } else {
                                                t.ctl_fill()
                                            })
                                            .border_1()
                                            .border_color(if installed {
                                                rgb(t.success_border).into()
                                            } else {
                                                t.hairline()
                                            })
                                            .whitespace_nowrap()
                                            .text_xs()
                                            .text_color(rgb(if installed {
                                                t.success
                                            } else {
                                                t.text_muted
                                            }))
                                            .child(if installed {
                                                "已就绪"
                                            } else {
                                                "未下载"
                                            }),
                                    )
                                    .child(reorder_btn(
                                        t,
                                        "↑",
                                        can_up,
                                        cx.listener(move |this, _, _, cx| {
                                            this.move_ocr_preset(idx, -1, cx);
                                        }),
                                    ))
                                    .child(reorder_btn(
                                        t,
                                        "↓",
                                        can_down,
                                        cx.listener(move |this, _, _, cx| {
                                            this.move_ocr_preset(idx, 1, cx);
                                        }),
                                    ))
                                    .child(if is_downloading {
                                        div()
                                            .px(t.sp(10.0))
                                            .py(t.sp(4.5))
                                            .rounded(px(6.0))
                                            .bg(rgb(t.bg_input))
                                            .whitespace_nowrap()
                                            .text_size(t.fs(12.5))
                                            .text_color(rgb(t.text_secondary))
                                            .child("下载中…")
                                            .into_any_element()
                                    } else if !installed {
                                        small_pill_btn(
                                            t,
                                            "下载",
                                            true,
                                            cx.listener(move |this, _, _, cx| {
                                                this.download_ocr_preset(preset, cx);
                                            }),
                                        )
                                        .into_any_element()
                                    } else {
                                        icon_square_btn(
                                            t,
                                            "trash.svg",
                                            t.text_secondary,
                                            cx.listener(move |this, _, _, cx| {
                                                this.delete_ocr_preset(preset, cx);
                                            }),
                                        )
                                        .into_any_element()
                                    }),
                            )
                    })),
            ))
            .child(settings_group(
                t,
                "离线语音速记 (TinyASR)",
                None,
                surface_card(t)
                    .child(compact_toggle_row(
                        t,
                        "mic.svg",
                        "自动下载",
                        voice_auto_dl,
                        cx.listener(|this, _, _, cx| {
                            this.toggle_voice_auto_download(cx);
                        }),
                    ))
                    .child(divider(t))
                    .child(segmented_row_id(
                        "voice-lang",
                        t,
                        "translate.svg",
                        "默认语言",
                        voice_lang.code(),
                        &[("zh", "中文"), ("en", "EN"), ("yue", "粤语")],
                        cx,
                        |this, val, cx| {
                            this.config.voice.language = val.to_string();
                            this.persist_change("已保存", cx);
                        },
                    ))
                    .child(divider(t))
                    .child(segmented_row_id(
                        "voice-target",
                        t,
                        "sticky.svg",
                        "完成后",
                        voice_target,
                        &[("note", "存入便贴"), ("copy", "仅复制"), ("pin", "贴浮卡")],
                        cx,
                        |this, val, cx| {
                            this.config.voice.default_target = val.to_string();
                            this.persist_change("已保存", cx);
                        },
                    ))
                    .child(divider(t))
                    .children(AsrLanguage::ALL.into_iter().map(|lang| {
                        let installed = self.is_asr_cached_installed(lang);
                        let is_downloading = asr_downloading == Some(lang);
                        let is_default = lang == voice_lang;

                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(10.0))
                            .py(px(4.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .gap(px(10.0))
                                    .child(
                                        div()
                                            .px(t.sp(8.0))
                                            .py(t.sp(3.0))
                                            .rounded(px(6.0))
                                            .bg(rgb(if is_default {
                                                t.accent_bg
                                            } else {
                                                t.bg_input
                                            }))
                                            .text_size(t.fs(12.5))
                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                            .text_color(rgb(if is_default {
                                                t.accent
                                            } else {
                                                t.text_secondary
                                            }))
                                            .child(lang.short_label()),
                                    )
                                    .child(
                                        div()
                                            .whitespace_nowrap()
                                            .text_sm()
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .text_color(rgb(t.text_primary))
                                            .child(lang.label()),
                                    )
                                    .child(
                                        div()
                                            .text_size(t.fs(12.5))
                                            .text_color(rgb(t.text_muted))
                                            .child(lang.subtitle()),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        div()
                                            .px(t.sp(9.0))
                                            .py(t.sp(3.0))
                                            .rounded(px(999.0))
                                            .bg(if installed {
                                                rgb(t.success_bg).into()
                                            } else {
                                                t.ctl_fill()
                                            })
                                            .border_1()
                                            .border_color(if installed {
                                                rgb(t.success_border).into()
                                            } else {
                                                t.hairline()
                                            })
                                            .whitespace_nowrap()
                                            .text_xs()
                                            .text_color(rgb(if installed {
                                                t.success
                                            } else {
                                                t.text_muted
                                            }))
                                            .child(if installed {
                                                "已就绪"
                                            } else {
                                                "未下载"
                                            }),
                                    )
                                    .child(if is_downloading {
                                        div()
                                            .px(t.sp(10.0))
                                            .py(t.sp(4.5))
                                            .rounded(px(6.0))
                                            .bg(rgb(t.bg_input))
                                            .whitespace_nowrap()
                                            .text_size(t.fs(12.5))
                                            .text_color(rgb(t.text_secondary))
                                            .child("下载中…")
                                            .into_any_element()
                                    } else if !installed {
                                        small_pill_btn(
                                            t,
                                            "下载",
                                            true,
                                            cx.listener(move |this, _, _, cx| {
                                                this.download_asr_language(lang, cx);
                                            }),
                                        )
                                        .into_any_element()
                                    } else {
                                        icon_square_btn(
                                            t,
                                            "trash.svg",
                                            t.text_secondary,
                                            cx.listener(move |this, _, _, cx| {
                                                this.delete_asr_language(lang, cx);
                                            }),
                                        )
                                        .into_any_element()
                                    }),
                            )
                    })),
            ))
    }

    pub(super) fn render_external_settings(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = &self.theme;
        let ext_items: Vec<(String, HubExternalTool)> = self
            .config
            .external
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();

        settings_group(
            t,
            "自定义命令",
            None,
            surface_card(t)
                .when(ext_items.is_empty(), |card| {
                    card.child(
                        div()
                            .py(px(8.0))
                            .text_sm()
                            .text_color(rgb(t.text_muted))
                            .child("暂无自定义命令"),
                    )
                })
                .children(ext_items.into_iter().map(|(name, tool)| {
                    let run_name = name.clone();
                    let del_name = name.clone();
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(10.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap(px(9.0))
                                .child(
                                    svg()
                                        .path(if name.eq_ignore_ascii_case("ocr") {
                                            "ocr.svg"
                                        } else {
                                            "sparkles.svg"
                                        })
                                        .size(t.sp(17.0))
                                        .text_color(rgb(t.text_secondary)),
                                )
                                .child(
                                    div()
                                        .text_sm()
                                        .font_weight(gpui::FontWeight::MEDIUM)
                                        .text_color(rgb(t.text_primary))
                                        .child(name),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .text_size(t.fs(12.5))
                                        .text_color(rgb(t.text_muted))
                                        .child(truncate_str(&tool.command, 44)),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(small_pill_btn(
                                    t,
                                    "运行",
                                    false,
                                    cx.listener(move |this, _, window, cx| {
                                        this.dispatch_action(
                                            HubAction::External(run_name.clone()),
                                            window,
                                            cx,
                                        );
                                    }),
                                ))
                                .child(icon_square_btn(
                                    t,
                                    "trash.svg",
                                    t.text_secondary,
                                    cx.listener(move |this, _, _, cx| {
                                        this.delete_external_tool(&del_name, cx);
                                    }),
                                )),
                        )
                }))
                .child(divider(t))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(div().w(t.sp(130.0)).child(inline_input_box(
                            t,
                            self.new_tool_name_input.clone(),
                            "名称",
                            window,
                            cx,
                        )))
                        .child(div().flex_1().min_w_0().child(inline_input_box(
                            t,
                            self.new_tool_cmd_input.clone(),
                            "命令（如 satty -f {path}）",
                            window,
                            cx,
                        )))
                        .child(small_pill_btn(
                            t,
                            "添加",
                            true,
                            cx.listener(|this, _, _, cx| {
                                this.add_external_tool(cx);
                            }),
                        )),
                ),
        )
    }
}
