use anyhow::Result;
use gpui::{
    AppContext, Application, Bounds, Context, IntoElement, Render, Window,
    WindowBackgroundAppearance, WindowBounds, WindowDecorations, WindowKind, WindowOptions, div,
    prelude::*, px, rgb, rgba, size,
};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

static CANCELLED: AtomicBool = AtomicBool::new(false);

extern "C" fn handle_countdown_signal(_sig: libc::c_int) {
    CANCELLED.store(true, Ordering::Relaxed);
}

struct CountdownView {
    remaining: Arc<std::sync::atomic::AtomicU32>,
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
    CANCELLED.store(false, Ordering::Relaxed);
    unsafe {
        libc::signal(
            libc::SIGINT,
            handle_countdown_signal as *const () as libc::sighandler_t,
        );
        libc::signal(
            libc::SIGTERM,
            handle_countdown_signal as *const () as libc::sighandler_t,
        );
    }

    let remaining = Arc::new(std::sync::atomic::AtomicU32::new(seconds));
    let completed = Arc::new(AtomicBool::new(false));
    let completed_ref = completed.clone();

    let app = Application::new();
    app.run(move |cx| {
        let bounds = Bounds::centered(None, size(px(88.0), px(88.0)), cx);
        let rem_for_view = remaining.clone();
        let _ = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(88.0), px(88.0))),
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
                    let rem = rem_for_view.clone();
                    let comp = completed_ref.clone();
                    cx.spawn(async move |view, cx| {
                        let mut tenths = 0u32;
                        loop {
                            cx.background_executor()
                                .timer(Duration::from_millis(100))
                                .await;
                            if CANCELLED.load(Ordering::Relaxed) {
                                let _ = cx.update(|cx| cx.quit());
                                return;
                            }
                            tenths += 1;
                            if tenths.is_multiple_of(10) {
                                let cur = rem.load(Ordering::Relaxed);
                                if cur <= 1 {
                                    comp.store(true, Ordering::Relaxed);
                                    let _ = cx.update(|cx| cx.quit());
                                    return;
                                }
                                rem.store(cur - 1, Ordering::Relaxed);
                                let _ = view.update(cx, |_, cx| cx.notify());
                            }
                        }
                    })
                    .detach();
                    CountdownView {
                        remaining: rem_for_view,
                    }
                })
            },
        );
    });
    Ok(completed.load(Ordering::Relaxed) && !CANCELLED.load(Ordering::Relaxed))
}
