use super::*;

impl HubView {
    // -------------------------------------------------------------------------
    // Calm Left Navigation Rail (`228px` scaled, 1px right hairline)
    // -------------------------------------------------------------------------

    pub(super) fn render_sidebar(
        &self,
        viewport_w: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = &self.theme;
        let s = t.ui_scale();
        let rail_w = ((if viewport_w < 840.0 * s { 204.0 } else { 228.0 }) * s).round();
        let recording = self.status.recording_active;
        let longshot = self.status.longshot_active;
        let voice = self.status.voice_active;
        let tray_running = self.status.tray_running;
        let stage_count = self.status.recent_items.len() + self.sticky_notes.len();
        let active_dot = ((self.active_color[0] as u32) << 16)
            | ((self.active_color[1] as u32) << 8)
            | (self.active_color[2] as u32);
        let failed_checks = self.status.health_checks.iter().filter(|h| !h.ok).count();
        let external_names: Vec<String> = self.config.external.keys().cloned().collect();

        div()
            .w(px(rail_w))
            .flex_shrink_0()
            .h_full()
            .bg(rgb(t.bg_sidebar))
            .border_r_1()
            .border_color(t.border_subtle())
            .flex()
            .flex_col()
            // Flat 48px Brand Header
            .child(
                div()
                    .h(t.sp(48.0))
                    .w_full()
                    .px(t.sp(16.0))
                    .border_b_1()
                    .border_color(t.border_subtle())
                    .flex()
                    .items_center()
                    .gap(t.sp(8.0))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, ev: &MouseDownEvent, window, _| {
                            if ev.click_count >= 2 {
                                this.titlebar_drag_origin = None;
                                window.zoom_window();
                            } else {
                                this.titlebar_drag_origin = Some(ev.position);
                            }
                        }),
                    )
                    .child(
                        svg()
                            .path("slate-mark.svg")
                            .size(t.sp(18.0))
                            .text_color(rgb(t.text_primary)),
                    )
                    .child(
                        div()
                            .text_size(t.fs(14.0))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(rgb(t.text_primary))
                            .child("Slate"),
                    ),
            )
            // Active Session Strip (only when Recording / Longshot / Voice is live)
            .when(recording || longshot || voice, |rail| {
                let (live_title, stop_label, dot_color, stop_variant, stop_action, abort_kind) =
                    if recording {
                        (
                            "录屏进行中",
                            "停止录屏",
                            t.danger,
                            ButtonVariant::Danger,
                            HubAction::Record,
                            Some("record"),
                        )
                    } else if longshot {
                        (
                            "长图拼接中",
                            "停止长图",
                            t.accent,
                            ButtonVariant::Primary,
                            HubAction::Longshot,
                            Some("longshot"),
                        )
                    } else {
                        (
                            "语音速记中",
                            "停止速记",
                            t.danger,
                            ButtonVariant::Danger,
                            HubAction::VoiceNote,
                            None,
                        )
                    };
                rail.child(
                    div().px(t.sp(12.0)).pt(t.sp(12.0)).child(
                        div()
                            .w_full()
                            .p(t.sp(8.0))
                            .rounded(px(theme::R_CONTROL))
                            .bg(rgb(t.bg_surface))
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
                                    .px(t.sp(4.0))
                                    .child(status_dot(dot_color, 6.0))
                                    .child(
                                        div()
                                            .text_size(t.fs(12.0))
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .text_color(rgb(t.text_primary))
                                            .child(live_title),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(t.sp(4.0))
                                    .child(
                                        studio_button(
                                            "sidebar-stop-session",
                                            t,
                                            stop_label,
                                            Some("stop.svg"),
                                            None,
                                            stop_variant,
                                            ButtonSize::Sm,
                                            cx.listener(move |this, _, window, cx| {
                                                this.dispatch_action(
                                                    stop_action.clone(),
                                                    window,
                                                    cx,
                                                );
                                            }),
                                        )
                                        .flex_1(),
                                    )
                                    .when_some(abort_kind, |row, kind| {
                                        row.child(studio_button(
                                            "sidebar-abort-session",
                                            t,
                                            "放弃",
                                            None,
                                            None,
                                            ButtonVariant::Ghost,
                                            ButtonSize::Sm,
                                            cx.listener(move |this, _, window, cx| {
                                                this.dispatch_action(
                                                    HubAction::AbortSession(kind.to_string()),
                                                    window,
                                                    cx,
                                                );
                                            }),
                                        ))
                                    }),
                            ),
                    ),
                )
            })
            // Scrollable Navigation Groups (Stage · Direct Tools · External · Settings)
            .child(
                div()
                    .id("sidebar-nav-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(t.sp(12.0))
                    .py(t.sp(12.0))
                    .flex()
                    .flex_col()
                    .gap(t.sp(4.0))
                    .child(sidebar_nav_item(
                        "nav-stage",
                        t,
                        "舞台",
                        "studio-home.svg",
                        self.route == Route::Stage,
                        (stage_count > 0).then(|| stage_count.to_string()),
                        None,
                        None,
                        cx.listener(|this, _, _, cx| {
                            this.navigate(Route::Stage, cx);
                        }),
                    ))
                    .child(sidebar_group_label(t, "工具"))
                    .child(sidebar_nav_item(
                        "nav-ocr",
                        t,
                        "识字翻译",
                        "ocr.svg",
                        self.route == Route::ToolOcr,
                        None,
                        None,
                        None,
                        cx.listener(|this, _, _, cx| {
                            this.navigate(Route::ToolOcr, cx);
                        }),
                    ))
                    .child(sidebar_nav_item(
                        "nav-color",
                        t,
                        "取色板",
                        "palette.svg",
                        self.route == Route::ToolColor,
                        None,
                        (!self.color_palette.is_empty()).then_some(active_dot),
                        None,
                        cx.listener(|this, _, _, cx| {
                            this.navigate(Route::ToolColor, cx);
                        }),
                    ))
                    .child(sidebar_nav_item(
                        "nav-qr",
                        t,
                        "码签工坊",
                        "qr-code.svg",
                        self.route == Route::ToolQr,
                        None,
                        None,
                        None,
                        cx.listener(|this, _, _, cx| {
                            this.navigate(Route::ToolQr, cx);
                        }),
                    ))
                    .when(!external_names.is_empty(), |col| {
                        col.child(sidebar_group_label(t, "自定义命令")).children(
                            external_names.into_iter().enumerate().map(|(idx, name)| {
                                let run_name = name.clone();
                                sidebar_nav_item(
                                    ("nav-ext", idx),
                                    t,
                                    name,
                                    "terminal.svg",
                                    false,
                                    None,
                                    None,
                                    None,
                                    cx.listener(move |this, _, window, cx| {
                                        this.dispatch_action(
                                            HubAction::External(run_name.clone()),
                                            window,
                                            cx,
                                        );
                                    }),
                                )
                            }),
                        )
                    })
                    .child(sidebar_group_label(t, "系统"))
                    .child(sidebar_nav_item(
                        "nav-settings",
                        t,
                        "设置",
                        "settings.svg",
                        self.route == Route::Settings,
                        None,
                        None,
                        None,
                        cx.listener(|this, _, _, cx| {
                            this.navigate(Route::Settings, cx);
                        }),
                    )),
            )
            // Quiet Footer: Open Image + Tray Status + Diagnostics Alert (when any check fails)
            .child(
                div()
                    .p(t.sp(12.0))
                    .border_t_1()
                    .border_color(t.border_subtle())
                    .flex()
                    .flex_col()
                    .gap(t.sp(4.0))
                    .child(sidebar_nav_item(
                        "nav-open-image",
                        t,
                        "打开图片…",
                        "folder-open.svg",
                        false,
                        None,
                        None,
                        Some("O"),
                        cx.listener(|this, _, _, cx| {
                            this.pick_and_edit_image(cx);
                        }),
                    ))
                    .child({
                        let hover_bg = t.ctl_hover();
                        let active_bg = t.ctl_active();
                        div()
                            .id("sidebar-tray-status")
                            .h(t.sp(32.0))
                            .px(t.sp(8.0))
                            .rounded(px(theme::R_CONTROL))
                            .flex()
                            .items_center()
                            .gap(t.sp(8.0))
                            .when(!tray_running, |d| {
                                d.cursor_pointer()
                                    .hover(move |s| s.bg(hover_bg))
                                    .active(move |s| s.bg(active_bg))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        match (this.on_launch_tray)() {
                                            Ok(()) => {
                                                this.status.tray_running = true;
                                                this.set_toast(
                                                    ToastState::Success("系统托盘已启动".into()),
                                                    true,
                                                    cx,
                                                );
                                            }
                                            Err(err) => {
                                                this.status.tray_running = false;
                                                this.set_toast(ToastState::Error(err), true, cx);
                                            }
                                        }
                                    }))
                            })
                            .child(status_dot(
                                if tray_running {
                                    t.success
                                } else {
                                    t.text_muted
                                },
                                6.0,
                            ))
                            .child(
                                div()
                                    .whitespace_nowrap()
                                    .text_size(t.fs(12.0))
                                    .text_color(rgb(if tray_running {
                                        t.text_muted
                                    } else {
                                        t.text_secondary
                                    }))
                                    .child(if tray_running {
                                        "托盘运行中"
                                    } else {
                                        "启动系统托盘"
                                    }),
                            )
                    })
                    .when(failed_checks > 0, |col| {
                        let hover_bg = t.ctl_hover();
                        col.child(
                            div()
                                .id("sidebar-health-alert")
                                .h(t.sp(32.0))
                                .px(t.sp(8.0))
                                .rounded(px(theme::R_CONTROL))
                                .flex()
                                .items_center()
                                .gap(t.sp(8.0))
                                .cursor_pointer()
                                .hover(move |s| s.bg(hover_bg))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.navigate_settings(SettingsSection::GeneralStage, cx);
                                }))
                                .child(status_dot(t.warning(), 6.0))
                                .child(
                                    div()
                                        .whitespace_nowrap()
                                        .text_size(t.fs(12.0))
                                        .text_color(rgb(t.warning()))
                                        .child(format!("{failed_checks} 项环境待检查")),
                                ),
                        )
                    }),
            )
    }

    // -------------------------------------------------------------------------
    // Top 48px Stage Header (Title + Integrated Search + Toast + Window Controls)
    // -------------------------------------------------------------------------

    pub(super) fn render_stage_header(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = &self.theme;
        let confirm_reset = self.confirm_reset;
        let has_palette = !self.color_palette.is_empty();
        let search_focused = self
            .gallery_search_input
            .read(cx)
            .focus_handle
            .is_focused(window);
        let has_query = !self.gallery_search_input.read(cx).content.is_empty();

        let title = match self.route {
            Route::Stage => "舞台",
            Route::ToolOcr => "识字翻译",
            Route::ToolColor => "取色板",
            Route::ToolQr => "码签工坊",
            Route::Settings => "设置",
        };

        div()
            .h(t.sp(48.0))
            .w_full()
            .px(t.sp(24.0))
            .bg(rgb(t.bg_canvas))
            .border_b_1()
            .border_color(t.border_subtle())
            .flex()
            .items_center()
            .justify_between()
            .gap(t.sp(16.0))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseDownEvent, window, _| {
                    if ev.click_count >= 2 {
                        this.titlebar_drag_origin = None;
                        window.zoom_window();
                    } else {
                        this.titlebar_drag_origin = Some(ev.position);
                    }
                }),
            )
            // Left: Page Title + Integrated Search Bar on Stage
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(t.sp(16.0))
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(t.fs(16.0))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(rgb(t.text_primary))
                            .child(title),
                    )
                    .when(self.route == Route::Stage, |row| {
                        let search_ed = self.gallery_search_input.clone();
                        row.child(
                            div()
                                .flex_1()
                                .min_w(t.sp(220.0))
                                .max_w(t.sp(440.0))
                                .h(t.sp(32.0))
                                .px(t.sp(8.0))
                                .rounded(px(theme::R_CONTROL))
                                .bg(t.ctl_fill())
                                .border_1()
                                .border_color(if search_focused {
                                    t.focus_ring()
                                } else {
                                    t.border_subtle()
                                })
                                .flex()
                                .items_center()
                                .gap(t.sp(8.0))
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
                                    svg()
                                        .path("search.svg")
                                        .size(t.sp(16.0))
                                        .text_color(rgb(t.text_muted)),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .child(self.gallery_search_input.clone()),
                                )
                                .child(if has_query {
                                    studio_icon_button(
                                        "stage-search-clear",
                                        t,
                                        "close.svg",
                                        ButtonVariant::Ghost,
                                        ButtonSize::Sm,
                                        cx.listener(|this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.gallery_search_input
                                                .update(cx, |ed, _| ed.reset(""));
                                            cx.notify();
                                        }),
                                    )
                                    .size(t.sp(20.0))
                                    .into_any_element()
                                } else {
                                    keycap(t, "/").into_any_element()
                                }),
                        )
                    }),
            )
            // Right: Toast + Route Contextual Action + Window Controls
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap(t.sp(8.0))
                    // Keep header buttons from triggering window drag on mouse-down.
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .when(!matches!(self.toast, ToastState::Idle), |row| {
                        row.child(match &self.toast {
                            ToastState::Success(msg) => div()
                                .flex()
                                .items_center()
                                .gap(t.sp(8.0))
                                .px(t.sp(8.0))
                                .text_size(t.fs(12.0))
                                .text_color(rgb(t.success))
                                .child(status_dot(t.success, 6.0))
                                .child(
                                    div()
                                        .max_w(t.sp(220.0))
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_ellipsis()
                                        .child(msg.clone()),
                                )
                                .into_any_element(),
                            ToastState::Error(msg) => {
                                let full_msg = msg.clone();
                                let tip_msg = msg.clone();
                                div()
                                    .id("header-error-toast")
                                    .flex()
                                    .items_center()
                                    .gap(t.sp(8.0))
                                    .px(t.sp(8.0))
                                    .h(t.sp(28.0))
                                    .rounded(px(theme::R_CONTROL))
                                    .text_size(t.fs(12.0))
                                    .text_color(rgb(t.danger))
                                    .cursor_pointer()
                                    .tooltip(hub_tooltip(t, tip_msg))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        match slate_ui::clipboard::copy_text_to_clipboard(&full_msg)
                                        {
                                            Ok(()) => this.set_toast(
                                                ToastState::Success("已复制错误信息".into()),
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
                                    .child(status_dot(t.danger, 6.0))
                                    .child(
                                        div()
                                            .max_w(t.sp(200.0))
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_ellipsis()
                                            .child(msg.clone()),
                                    )
                                    .into_any_element()
                            }
                            ToastState::Idle => div().into_any_element(),
                        })
                    })
                    .when(self.route == Route::Stage, |row| {
                        row.child(studio_button(
                            "header-refresh-stage",
                            t,
                            "刷新",
                            Some("refresh.svg"),
                            None,
                            ButtonVariant::Ghost,
                            ButtonSize::Sm,
                            cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.refresh_recent_items(true, cx);
                            }),
                        ))
                    })
                    .when(self.route == Route::ToolColor && has_palette, |row| {
                        row.child(studio_button(
                            "header-clear-palette",
                            t,
                            "清空色板",
                            None,
                            None,
                            ButtonVariant::Secondary,
                            ButtonSize::Sm,
                            cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.clear_palette(cx);
                            }),
                        ))
                    })
                    .when(self.route == Route::Settings, |row| {
                        row.child(studio_button(
                            "header-reset-config",
                            t,
                            if confirm_reset {
                                "确认重置"
                            } else {
                                "恢复默认"
                            },
                            None,
                            None,
                            if confirm_reset {
                                ButtonVariant::Danger
                            } else {
                                ButtonVariant::Secondary
                            },
                            ButtonSize::Sm,
                            cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.reset_to_defaults(cx);
                            }),
                        ))
                    })
                    .child(
                        studio_icon_button(
                            "header-win-maximize",
                            t,
                            "maximize.svg",
                            ButtonVariant::Ghost,
                            ButtonSize::Sm,
                            |_, window, cx| {
                                cx.stop_propagation();
                                window.zoom_window();
                            },
                        )
                        .tooltip(hub_tooltip(t, "最大化 / 还原")),
                    )
                    .child(
                        studio_icon_button(
                            "header-win-close",
                            t,
                            "close.svg",
                            ButtonVariant::Ghost,
                            ButtonSize::Sm,
                            |_, window, cx| {
                                cx.stop_propagation();
                                window.remove_window();
                                cx.quit();
                            },
                        )
                        .tooltip(hub_tooltip(t, "关闭窗口 (Esc)")),
                    ),
            )
    }
}
