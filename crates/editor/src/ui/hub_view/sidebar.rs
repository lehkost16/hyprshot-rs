use super::*;

impl HubView {
    // -------------------------------------------------------------------------
    // Slim Left Rail
    // -------------------------------------------------------------------------

    pub(super) fn render_sidebar(
        &self,
        viewport_w: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = &self.theme;
        let s = t.ui_scale();
        let rail_w = ((if viewport_w < 760.0 * s { 184.0 } else { 200.0 }) * s).round();
        let recording = self.status.recording_active;
        let longshot = self.status.longshot_active;
        let tray_running = self.status.tray_running;
        let gallery_count = self.status.recent_items.len();
        let is_workshop = matches!(
            self.route,
            Route::ToolOcr | Route::ToolColor | Route::ToolQr
        );
        let active_dot = ((self.active_color[0] as u32) << 16)
            | ((self.active_color[1] as u32) << 8)
            | (self.active_color[2] as u32);

        div()
            .w(px(rail_w))
            .flex_shrink_0()
            .h_full()
            .bg(rgb(t.bg_sidebar))
            .flex()
            .flex_col()
            // Quiet flat brand header aligned to scaled stage header
            .child(
                div()
                    .h(t.sp(48.0))
                    .w_full()
                    .px(px(16.0))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .cursor_grab()
                    .on_mouse_down(MouseButton::Left, |ev, window, _| {
                        if ev.click_count >= 2 {
                            window.zoom_window();
                        } else {
                            window.start_window_move();
                        }
                    })
                    .child(
                        svg()
                            .path("hyshot-mark.svg")
                            .size(t.sp(20.0))
                            .text_color(rgb(t.text_primary)),
                    )
                    .child(
                        div()
                            .text_size(t.fs(14.0))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(rgb(t.text_primary))
                            .child("Hyshot"),
                    ),
            )
            // Only show active session controls when recording or longshot is live
            .when(recording || longshot, |rail| {
                let stop_label = if recording {
                    "停止录屏"
                } else {
                    "停止长图"
                };
                let stop_tone = if recording {
                    PillTone::Danger
                } else {
                    PillTone::Primary
                };
                let stop_action = if recording {
                    HubAction::Record
                } else {
                    HubAction::Longshot
                };
                let abort_kind = if recording { "record" } else { "longshot" };
                rail.child(
                    div()
                        .px(px(12.0))
                        .pb(px(12.0))
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .child(
                            studio_pill_button(
                                "sidebar-stop-session",
                                t,
                                stop_label,
                                Some("stop.svg"),
                                stop_tone,
                                cx.listener(move |this, _, window, cx| {
                                    this.dispatch_action(stop_action.clone(), window, cx);
                                }),
                            )
                            .w_full()
                            .h(t.sp(32.0)),
                        )
                        .child(
                            studio_pill_button(
                                "sidebar-abort-session",
                                t,
                                "放弃",
                                None,
                                PillTone::Secondary,
                                cx.listener(move |this, _, window, cx| {
                                    this.dispatch_action(
                                        HubAction::AbortSession(abort_kind.to_string()),
                                        window,
                                        cx,
                                    );
                                }),
                            )
                            .w_full()
                            .h(t.sp(28.0)),
                        ),
                )
            })
            // Simplified 4-pillar Chinese aesthetic navigation: 开始 · 画廊 · 工坊 · 设置
            .child(
                div()
                    .px(px(12.0))
                    .pt(px(10.0))
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(sidebar_nav_item(
                        t,
                        "开始",
                        "studio-home.svg",
                        self.route == Route::Overview,
                        None,
                        None,
                        cx.listener(|this, _, _, cx| {
                            this.navigate(Route::Overview, cx);
                        }),
                    ))
                    .child(sidebar_nav_item(
                        t,
                        "画廊",
                        "library.svg",
                        self.route == Route::Gallery,
                        if gallery_count > 0 {
                            Some(gallery_count.to_string())
                        } else {
                            None
                        },
                        None,
                        cx.listener(|this, _, _, cx| {
                            this.navigate(Route::Gallery, cx);
                        }),
                    ))
                    .child(sidebar_nav_item(
                        t,
                        "工坊",
                        "sparkles.svg",
                        is_workshop,
                        None,
                        (self.route == Route::ToolColor).then_some(active_dot),
                        cx.listener(|this, _, _, cx| {
                            if !matches!(
                                this.route,
                                Route::ToolOcr | Route::ToolColor | Route::ToolQr
                            ) {
                                this.navigate(Route::ToolOcr, cx);
                            }
                        }),
                    ))
                    .child(sidebar_nav_item(
                        t,
                        "设置",
                        "settings.svg",
                        self.route == Route::Settings,
                        None,
                        None,
                        cx.listener(|this, _, _, cx| {
                            this.navigate(Route::Settings, cx);
                        }),
                    )),
            )
            .child(div().flex_1())
            // Quiet Footer: Open Image + Plain Tray Status
            .child(
                div()
                    .p(px(12.0))
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(sidebar_nav_item(
                        t,
                        "打开图片",
                        "folder-open.svg",
                        false,
                        None,
                        None,
                        cx.listener(|this, _, _, cx| {
                            this.pick_and_edit_image(cx);
                        }),
                    ))
                    .child({
                        let hover_bg = t.ctl_hover();
                        div()
                            .id("sidebar-tray-status")
                            .h(t.sp(28.0))
                            .px(t.sp(8.0))
                            .rounded(px(6.0))
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .when(!tray_running, |d| {
                                d.cursor_pointer().hover(move |s| s.bg(hover_bg)).on_click(
                                    cx.listener(|this, _, _, cx| {
                                        (this.on_launch_tray)();
                                        this.status.tray_running = true;
                                        this.set_toast(
                                            ToastState::Success("后台托盘已启动".into()),
                                            true,
                                            cx,
                                        );
                                    }),
                                )
                            })
                            .child(
                                div()
                                    .size(t.sp(6.0))
                                    .rounded_full()
                                    .bg(rgb(if tray_running {
                                        t.success
                                    } else {
                                        t.text_muted
                                    })),
                            )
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
                                        "托盘已开启"
                                    } else {
                                        "开启系统托盘"
                                    }),
                            )
                    }),
            )
    }

    // -------------------------------------------------------------------------
    // Quiet 48px Stage Header (Title + Contextual Action + Window Controls)
    // -------------------------------------------------------------------------

    pub(super) fn render_stage_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        let confirm_reset = self.confirm_reset;
        let has_palette = !self.color_palette.is_empty();

        let is_workshop = matches!(
            self.route,
            Route::ToolOcr | Route::ToolColor | Route::ToolQr
        );
        let title = match self.route {
            Route::Overview => "开始",
            Route::Gallery => "画廊",
            Route::ToolOcr | Route::ToolColor | Route::ToolQr => "工坊",
            Route::Settings => "设置",
        };

        div()
            .h(t.sp(48.0))
            .w_full()
            .px(px(24.0))
            .bg(rgb(t.bg_canvas))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .cursor_grab()
            .on_mouse_down(MouseButton::Left, |ev, window, _| {
                if ev.click_count >= 2 {
                    window.zoom_window();
                } else {
                    window.start_window_move();
                }
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(14.0))
                    .child(
                        div()
                            .text_size(t.fs(16.0))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(rgb(t.text_primary))
                            .child(title),
                    )
                    .when(is_workshop, |row| {
                        row.child(
                            segmented_trough(t)
                                // Prevent header drag (`start_window_move`) on mouse-down before tab `on_click` fires.
                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                    cx.stop_propagation();
                                })
                                .child(filter_pill(
                                    "workshop-tab-ocr",
                                    t,
                                    "识字翻译".to_string(),
                                    self.route == Route::ToolOcr,
                                    cx.listener(|this, _, _, cx| {
                                        this.navigate(Route::ToolOcr, cx);
                                    }),
                                ))
                                .child(filter_pill(
                                    "workshop-tab-color",
                                    t,
                                    "取色板".to_string(),
                                    self.route == Route::ToolColor,
                                    cx.listener(|this, _, _, cx| {
                                        this.navigate(Route::ToolColor, cx);
                                    }),
                                ))
                                .child(filter_pill(
                                    "workshop-tab-qr",
                                    t,
                                    "码签".to_string(),
                                    self.route == Route::ToolQr,
                                    cx.listener(|this, _, _, cx| {
                                        this.navigate(Route::ToolQr, cx);
                                    }),
                                )),
                        )
                    }),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    // Keep header buttons from triggering `start_window_move` on mouse-down.
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .when(!matches!(self.toast, ToastState::Idle), |row| {
                        row.child(match &self.toast {
                            ToastState::Success(msg) => div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .px(px(8.0))
                                .text_size(t.fs(12.0))
                                .text_color(rgb(t.success))
                                .child(div().size(t.sp(6.0)).rounded_full().bg(rgb(t.success)))
                                .child(msg.clone())
                                .into_any_element(),
                            ToastState::Error(msg) => div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .px(px(8.0))
                                .text_size(t.fs(12.0))
                                .text_color(rgb(t.danger))
                                .child(div().size(t.sp(6.0)).rounded_full().bg(rgb(t.danger)))
                                .child(truncate_str(msg, 24))
                                .into_any_element(),
                            ToastState::Idle => div().into_any_element(),
                        })
                    })
                    .when(self.route != Route::Overview, |row| {
                        let timer_secs = self.config.self_timer_seconds;
                        row.child(
                            studio_pill_button(
                                "header-quick-capture",
                                t,
                                "截屏",
                                Some("capture-area.svg"),
                                PillTone::Primary,
                                cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    let act = if timer_secs == 0 {
                                        HubAction::SmartCapture
                                    } else {
                                        HubAction::SmartCaptureDelayed(timer_secs)
                                    };
                                    this.dispatch_action(act, window, cx);
                                }),
                            )
                            .h(t.sp(28.0)),
                        )
                    })
                    .when(
                        matches!(self.route, Route::Overview | Route::Gallery),
                        |row| {
                            let hover_bg = t.ctl_hover();
                            let press_bg = t.ctl_active();
                            row.child(
                                div()
                                    .id("header-refresh-gallery")
                                    .h(t.sp(28.0))
                                    .px(t.sp(8.0))
                                    .rounded(px(6.0))
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .whitespace_nowrap()
                                    .text_size(t.fs(12.0))
                                    .text_color(rgb(t.text_secondary))
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(hover_bg))
                                    .active(move |s| s.bg(press_bg))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.refresh_recent_items(true, cx);
                                    }))
                                    .child(
                                        svg()
                                            .path("refresh.svg")
                                            .size(t.sp(14.0))
                                            .text_color(rgb(t.text_secondary)),
                                    )
                                    .child("刷新"),
                            )
                        },
                    )
                    .when(self.route == Route::ToolColor && has_palette, |row| {
                        row.child(
                            studio_pill_button(
                                "header-clear-palette",
                                t,
                                "清空色板",
                                None,
                                PillTone::Secondary,
                                cx.listener(|this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.clear_palette(cx);
                                }),
                            )
                            .h(t.sp(28.0)),
                        )
                    })
                    .when(self.route == Route::Settings, |row| {
                        row.child(
                            studio_pill_button(
                                "header-reset-config",
                                t,
                                if confirm_reset {
                                    "确认重置"
                                } else {
                                    "恢复默认"
                                },
                                None,
                                if confirm_reset {
                                    PillTone::Danger
                                } else {
                                    PillTone::Secondary
                                },
                                cx.listener(|this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.reset_to_defaults(cx);
                                }),
                            )
                            .h(t.sp(28.0)),
                        )
                    })
                    .child(titlebar_icon_btn(
                        t,
                        "maximize.svg",
                        t.text_secondary,
                        |_, window, cx| {
                            cx.stop_propagation();
                            window.zoom_window();
                        },
                    ))
                    .child(titlebar_icon_btn(
                        t,
                        "close.svg",
                        t.text_primary,
                        |_, window, cx| {
                            cx.stop_propagation();
                            window.remove_window();
                            cx.quit();
                        },
                    )),
            )
    }

    // -------------------------------------------------------------------------
    // View 1: Direct 1-Click Entry Strip + Rising Recent Captures Grid
    // -------------------------------------------------------------------------
}
