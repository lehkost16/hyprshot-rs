use anyhow::Result;
use gpui::{
    AppContext, Application, Bounds, Context, IntoElement, Render, Window,
    WindowBackgroundAppearance, WindowBounds, WindowDecorations, WindowKind, WindowOptions, div,
    prelude::*, px, rgb, rgba, size,
};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::Duration;

struct CountdownView {
    remaining: Arc<AtomicU32>,
}

impl Render for CountdownView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let secs = self.remaining.load(Ordering::Relaxed);
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x18181BE8))
            .border_1()
            .border_color(rgba(0xFFFFFF2E))
            .rounded(px(28.0))
            .text_color(rgb(0xFFFFFF))
            .text_size(px(30.0))
            .font_weight(gpui::FontWeight::BOLD)
            .child(format!("{secs}"))
    }
}

pub fn run_countdown(seconds: u32) -> Result<bool> {
    if seconds == 0 {
        return Ok(true);
    }
    let stop_event = crate::platform::windows::process::create_current_stop_event();
    let cancelled = Arc::new(AtomicBool::new(false));
    let cancelled_bg = cancelled.clone();
    let remaining = Arc::new(AtomicU32::new(seconds));
    let rem_bg = remaining.clone();

    let app = Application::new();
    app.run(move |cx| {
        let bounds = Bounds::centered(None, size(px(96.0), px(96.0)), cx);
        let _ = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(96.0), px(96.0))),
                app_id: Some(slate_core::paths::APP_ID.into()),
                window_background: WindowBackgroundAppearance::Transparent,
                window_decorations: Some(WindowDecorations::Client),
                kind: WindowKind::PopUp,
                is_resizable: false,
                focus: false,
                ..Default::default()
            },
            |window, cx| {
                slate_ui::window_ext::configure_floating_window(window);
                slate_ui::window_ext::set_click_through(window, true);
                cx.new(|cx| {
                    cx.spawn(async move |this, cx| {
                        for step in (1..=seconds).rev() {
                            rem_bg.store(step, Ordering::Relaxed);
                            let _ = this.update(cx, |_, cx| cx.notify());
                            for _ in 0..20 {
                                cx.background_executor()
                                    .timer(Duration::from_millis(50))
                                    .await;
                                if crate::platform::windows::process::is_stop_event_signaled(stop_event) {
                                    cancelled_bg.store(true, Ordering::Relaxed);
                                    let _ = cx.update(|cx| cx.quit());
                                    return;
                                }
                            }
                        }
                        let _ = cx.update(|cx| cx.quit());
                    })
                    .detach();
                    CountdownView { remaining }
                })
            },
        );
    });
    Ok(!cancelled.load(Ordering::Relaxed))
}
