//! Windows click-through keyboard HUD + pointer trail & click ripple overlay
//! backed by `GetCursorPos` + `GetAsyncKeyState` + GPUI.

use anyhow::Result;
use gpui::{
    AppContext, Application, Bounds, Context, IntoElement, ObjectFit, Render, RenderImage, Window,
    WindowBackgroundAppearance, WindowBounds, WindowDecorations, WindowKind, WindowOptions, div,
    img, point, prelude::*, px, rgba, size,
};
use slate_capture::{InputOverlayFrame, render_input_overlay_frame};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::POINT;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
use windows_sys::Win32::UI::WindowsAndMessaging::GetCursorPos;

pub use crate::capture::record::input_tracker::InputOverlayOptions;
use crate::capture::record::input_tracker::{InputSignal, InputStateTracker, MouseButtonKind};

pub fn is_evdev_readable() -> bool {
    true
}

const VK_TO_EVDEV: &[(i32, u16)] = &[
    (0x1B, 1),   // Esc
    (0x31, 2),   // 1
    (0x32, 3),   // 2
    (0x33, 4),   // 3
    (0x34, 5),   // 4
    (0x35, 6),   // 5
    (0x36, 7),   // 6
    (0x37, 8),   // 7
    (0x38, 9),   // 8
    (0x39, 10),  // 9
    (0x30, 11),  // 0
    (0x08, 14),  // Backspace
    (0x09, 15),  // Tab
    (0x51, 16),  // Q
    (0x57, 17),  // W
    (0x45, 18),  // E
    (0x52, 19),  // R
    (0x54, 20),  // T
    (0x59, 21),  // Y
    (0x55, 22),  // U
    (0x49, 23),  // I
    (0x4F, 24),  // O
    (0x50, 25),  // P
    (0x0D, 28),  // Enter
    (0xA2, 29),  // LCtrl
    (0xA3, 97),  // RCtrl
    (0x41, 30),  // A
    (0x53, 31),  // S
    (0x44, 32),  // D
    (0x46, 33),  // F
    (0x47, 34),  // G
    (0x48, 35),  // H
    (0x4A, 36),  // J
    (0x4B, 37),  // K
    (0x4C, 38),  // L
    (0xA0, 42),  // LShift
    (0xA1, 54),  // RShift
    (0x5A, 44),  // Z
    (0x58, 45),  // X
    (0x43, 46),  // C
    (0x56, 47),  // V
    (0x42, 48),  // B
    (0x4E, 49),  // N
    (0x4D, 50),  // M
    (0xA4, 56),  // LAlt
    (0xA5, 100), // RAlt
    (0x20, 57),  // Space
    (0x5B, 125), // LWin
    (0x5C, 126), // RWin
    (0x26, 103), // Up
    (0x28, 108), // Down
    (0x25, 105), // Left
    (0x27, 106), // Right
    (0x2E, 111), // Delete
];

struct InputOverlayView {
    current: Option<Arc<RenderImage>>,
}

impl Render for InputOverlayView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .bg(rgba(0x00000000))
            .when_some(self.current.clone(), |d, image| {
                d.child(img(image).size_full().object_fit(ObjectFit::Fill))
            })
    }
}

pub fn run_input_overlay(options: InputOverlayOptions) -> Result<()> {
    let stop_event_raw = crate::platform::windows::process::create_current_stop_event().map(|h| h as usize);
    let stop = Arc::new(AtomicBool::new(false));
    let logical_w = options.w.max(64);
    let logical_h = options.h.max(48);
    let scale = options.scale.max(1.0) as f32;
    let phys_w = ((logical_w as f32) * scale).round().max(1.0) as u32;
    let phys_h = ((logical_h as f32) * scale).round().max(1.0) as u32;
    let origin_x = options.x as f32;
    let origin_y = options.y as f32;
    let phys_origin = crate::platform::windows::display::physical_monitor_rect(&options.monitor).map(
        |(px_x, px_y, _, _)| {
            (
                px_x,
                px_y,
                options.x - options.output_x,
                options.y - options.output_y,
            )
        },
    );

    let tracker = Arc::new(Mutex::new(InputStateTracker::new_with_bounds(
        options.position,
        logical_w as f32,
        logical_h as f32,
    )));

    let poll_stop = stop.clone();
    let poll_tracker = tracker.clone();
    std::thread::spawn(move || {
        let stop_event = stop_event_raw.map(|p| p as windows_sys::Win32::Foundation::HANDLE);
        let mut prev_keys = vec![false; VK_TO_EVDEV.len()];
        let mut prev_mouse = [false; 3];
        let mouse_vks = [
            (0x01, MouseButtonKind::Left),
            (0x02, MouseButtonKind::Right),
            (0x04, MouseButtonKind::Middle),
        ];
        while !poll_stop.load(Ordering::Relaxed) {
            if crate::platform::windows::process::is_stop_event_signaled(stop_event) {
                poll_stop.store(true, Ordering::Relaxed);
                break;
            }
            let now = Instant::now();
            let mut pt = POINT { x: 0, y: 0 };
            let has_pt = unsafe { GetCursorPos(&raw mut pt) } != 0;
            if let Ok(mut tr) = poll_tracker.lock() {
                if has_pt {
                    let (lx, ly) = if let Some((mon_px, mon_py, local_x, local_y)) = phys_origin {
                        (
                            (pt.x - mon_px) as f32 / scale - local_x as f32,
                            (pt.y - mon_py) as f32 / scale - local_y as f32,
                        )
                    } else {
                        (
                            (pt.x as f32 / scale) - origin_x,
                            (pt.y as f32 / scale) - origin_y,
                        )
                    };
                    tr.handle(InputSignal::CursorMove { x: lx, y: ly }, now);
                }
                for (idx, &(vk, evdev)) in VK_TO_EVDEV.iter().enumerate() {
                    let down = unsafe { (GetAsyncKeyState(vk) as u16) & 0x8000 != 0 };
                    if down != prev_keys[idx] {
                        prev_keys[idx] = down;
                        tr.handle(
                            if down {
                                InputSignal::KeyPress(evdev)
                            } else {
                                InputSignal::KeyRelease(evdev)
                            },
                            now,
                        );
                    }
                }
                for (idx, &(vk, btn)) in mouse_vks.iter().enumerate() {
                    let down = unsafe { (GetAsyncKeyState(vk) as u16) & 0x8000 != 0 };
                    if down != prev_mouse[idx] {
                        prev_mouse[idx] = down;
                        tr.handle(
                            if down {
                                InputSignal::MousePress(btn)
                            } else {
                                InputSignal::MouseRelease(btn)
                            },
                            now,
                        );
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(16));
        }
    });

    let app_stop = stop.clone();
    let app = Application::new();
    app.run(move |cx| {
        let bounds = Bounds::new(
            point(px(options.x as f32), px(options.y as f32)),
            size(px(logical_w as f32), px(logical_h as f32)),
        );
        let display_id = cx
            .displays()
            .into_iter()
            .find(|d| {
                let b = d.bounds();
                let cx_pt = options.x as f32 + logical_w as f32 * 0.5;
                let cy_pt = options.y as f32 + logical_h as f32 * 0.5;
                cx_pt >= f32::from(b.origin.x)
                    && cx_pt < f32::from(b.origin.x + b.size.width)
                    && cy_pt >= f32::from(b.origin.y)
                    && cy_pt < f32::from(b.origin.y + b.size.height)
            })
            .map(|d| d.id());
        let _ = cx.open_window(
            WindowOptions {
                display_id,
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(logical_w as f32), px(logical_h as f32))),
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
                    let ui_stop = app_stop.clone();
                    let ui_tracker = tracker.clone();
                    cx.spawn(async move |this, cx| {
                        let mut last_frame: Option<InputOverlayFrame> = None;
                        loop {
                            cx.background_executor()
                                .timer(Duration::from_millis(16))
                                .await;
                            if ui_stop.load(Ordering::Relaxed) {
                                let _ = cx.update(|cx| cx.quit());
                                return;
                            }
                            let frame = ui_tracker
                                .lock()
                                .ok()
                                .map(|mut tr| tr.build_frame(Instant::now()))
                                .unwrap_or_default();
                            let unchanged = last_frame.as_ref().is_some_and(|prev| {
                                prev.keycaps == frame.keycaps
                                    && (prev.opacity - frame.opacity).abs() < 0.015
                                    && prev.trail.is_empty()
                                    && frame.trail.is_empty()
                                    && prev.ripples.is_empty()
                                    && frame.ripples.is_empty()
                                    && prev.cursor_hold == frame.cursor_hold
                            });
                            if unchanged {
                                continue;
                            }
                            let next_img = if frame.is_empty() {
                                None
                            } else {
                                let bgra =
                                    render_input_overlay_frame(&frame, phys_w, phys_h, scale);
                                slate_ui::renderer::premultiplied_bgra_to_render_image(
                                    bgra, phys_w, phys_h,
                                )
                            };
                            last_frame = Some(frame);
                            let keep = this
                                .update(cx, |view: &mut InputOverlayView, cx| {
                                    view.current = next_img;
                                    cx.notify();
                                })
                                .is_ok();
                            if !keep {
                                return;
                            }
                        }
                    })
                    .detach();
                    InputOverlayView { current: None }
                })
            },
        );
    });
    stop.store(true, Ordering::Relaxed);
    Ok(())
}
