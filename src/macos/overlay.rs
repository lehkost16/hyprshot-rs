//! Floating click-through recording / longshot selection border rendered via GPUI on macOS.

use anyhow::Result;
use gpui::{
    AppContext, Application, Bounds, Context, IntoElement, Render, Window,
    WindowBackgroundAppearance, WindowBounds, WindowDecorations, WindowKind, WindowOptions, div,
    point, prelude::*, px, rgb, rgba, size,
};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BorderColor {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl BorderColor {
    pub fn for_kind(kind: &str) -> Self {
        match kind {
            "longshot" => Self {
                r: 16,
                g: 136,
                b: 188,
            },
            _ => Self {
                r: 228,
                g: 86,
                b: 73,
            },
        }
    }

    pub fn for_kind_desktop(kind: &str) -> Self {
        let fallback = Self::for_kind(kind);
        let theme = hyshot_editor::ui::theme::StudioTheme::detect();
        if !theme.is_dark && theme.accent == hyshot_editor::ui::theme::ACCENT_BLUE {
            return fallback;
        }
        let hex = match kind {
            "longshot" => theme.teal,
            _ => theme.danger,
        };
        Self {
            r: (((hex >> 16) & 0xFF) as u8).clamp(1, 254),
            g: (((hex >> 8) & 0xFF) as u8).clamp(1, 254),
            b: ((hex & 0xFF) as u8).clamp(1, 254),
        }
    }
}

pub struct OverlayOptions {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    #[allow(dead_code)]
    pub scale: f64,
    #[allow(dead_code)]
    pub monitor: String,
    #[allow(dead_code)]
    pub output_x: i32,
    #[allow(dead_code)]
    pub output_y: i32,
    pub color: BorderColor,
    #[allow(dead_code)]
    pub debug: bool,
}

static STOP_OVERLAY: AtomicBool = AtomicBool::new(false);

extern "C" fn handle_overlay_signal(_sig: libc::c_int) {
    STOP_OVERLAY.store(true, Ordering::Relaxed);
}

struct BorderOverlayView {
    color: u32,
}

impl Render for BorderOverlayView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .bg(rgba(0x00000000))
            .border_2()
            .border_color(rgb(self.color))
            .rounded(px(4.0))
    }
}

pub fn run_overlay(options: OverlayOptions) -> Result<()> {
    STOP_OVERLAY.store(false, Ordering::Relaxed);
    unsafe {
        libc::signal(
            libc::SIGINT,
            handle_overlay_signal as *const () as libc::sighandler_t,
        );
        libc::signal(
            libc::SIGTERM,
            handle_overlay_signal as *const () as libc::sighandler_t,
        );
    }

    let pad = 4i32;
    let bx = (options.x - pad) as f32;
    let by = (options.y - pad) as f32;
    let bw = (options.w + pad * 2).max(8) as f32;
    let bh = (options.h + pad * 2).max(8) as f32;
    let hex_color = ((options.color.r as u32) << 16)
        | ((options.color.g as u32) << 8)
        | (options.color.b as u32);

    let app = Application::new();
    app.run(move |cx| {
        let bounds = Bounds::new(point(px(bx), px(by)), size(px(bw), px(bh)));
        let _ = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(bw), px(bh))),
                app_id: Some("hyshot".into()),
                window_background: WindowBackgroundAppearance::Transparent,
                window_decorations: Some(WindowDecorations::Client),
                kind: WindowKind::PopUp,
                is_resizable: false,
                focus: false,
                ..Default::default()
            },
            |window, cx| {
                hyshot_editor::window_ext::configure_floating_window(window);
                hyshot_editor::window_ext::set_click_through(window, true);
                cx.new(|cx| {
                    cx.spawn(async move |_view, cx| {
                        loop {
                            cx.background_executor()
                                .timer(Duration::from_millis(50))
                                .await;
                            if STOP_OVERLAY.load(Ordering::Relaxed) {
                                let _ = cx.update(|cx| cx.quit());
                                return;
                            }
                        }
                    })
                    .detach();
                    BorderOverlayView { color: hex_color }
                })
            },
        );
    });
    Ok(())
}
