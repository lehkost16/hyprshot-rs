#![allow(deprecated)]

//! macOS click-through keystroke & mouse overlay backed by `CGEventTapCreate` + GPUI.

use anyhow::{Result, bail};
use gpui::{
    AppContext, Application, Bounds, Context, IntoElement, ObjectFit, Render, RenderImage, Window,
    WindowBackgroundAppearance, WindowBounds, WindowDecorations, WindowKind, WindowOptions, div,
    img, point, prelude::*, px, rgba, size,
};
use objc2_core_foundation::{
    CFMachPortCreateRunLoopSource, CFRunLoop, CFRunLoopAddSource, CFRunLoopRun, CFRunLoopStop,
    kCFRunLoopCommonModes,
};
use objc2_core_graphics::{
    CGEvent, CGEventField, CGEventFlags, CGEventGetFlags, CGEventGetIntegerValueField,
    CGEventGetLocation, CGEventMask, CGEventTapCreate, CGEventTapEnable, CGEventTapLocation,
    CGEventTapOptions, CGEventTapPlacement, CGEventTapProxy, CGEventType,
    CGPreflightListenEventAccess, CGRequestListenEventAccess,
};
use slate_capture::{InputOverlayFrame, render_input_overlay_frame};
use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

pub use crate::capture::record::input_tracker::InputOverlayOptions;
use crate::capture::record::input_tracker::{
    InputSignal, InputStateTracker, MouseButtonKind, mac_vk_to_evdev,
};

pub fn is_evdev_readable() -> bool {
    CGPreflightListenEventAccess()
}

static STOP_OVERLAY: AtomicBool = AtomicBool::new(false);
static TRACKER: OnceLock<Mutex<InputStateTracker>> = OnceLock::new();
static REGION_ORIGIN: OnceLock<(f32, f32)> = OnceLock::new();
static TAP_FLAGS: Mutex<CGEventFlags> = Mutex::new(CGEventFlags::empty());

extern "C" fn handle_stop_signal(_sig: libc::c_int) {
    STOP_OVERLAY.store(true, Ordering::Relaxed);
}

unsafe extern "C-unwind" fn event_tap_cb(
    _proxy: CGEventTapProxy,
    ev_type: CGEventType,
    event: NonNull<CGEvent>,
    _user_info: *mut c_void,
) -> *mut CGEvent {
    let ev = unsafe { event.as_ref() };
    let now = Instant::now();
    let mut signals: [Option<InputSignal>; 4] = [None, None, None, None];
    let mut n = 0usize;

    match ev_type {
        CGEventType::KeyDown | CGEventType::KeyUp => {
            let vk =
                CGEventGetIntegerValueField(Some(ev), CGEventField::KeyboardEventKeycode) as u16;
            if let Some(code) = mac_vk_to_evdev(vk) {
                signals[0] = Some(if ev_type == CGEventType::KeyDown {
                    InputSignal::KeyPress(code)
                } else {
                    InputSignal::KeyRelease(code)
                });
                n = 1;
            }
        }
        CGEventType::FlagsChanged => {
            let next = CGEventGetFlags(Some(ev));
            if let Ok(mut prev) = TAP_FLAGS.lock() {
                let pairs = [
                    (CGEventFlags::MaskCommand, 125u16),
                    (CGEventFlags::MaskControl, 29u16),
                    (CGEventFlags::MaskAlternate, 56u16),
                    (CGEventFlags::MaskShift, 42u16),
                ];
                for (mask, code) in pairs {
                    let was = prev.contains(mask);
                    let is = next.contains(mask);
                    if was != is && n < signals.len() {
                        signals[n] = Some(if is {
                            InputSignal::KeyPress(code)
                        } else {
                            InputSignal::KeyRelease(code)
                        });
                        n += 1;
                    }
                }
                *prev = next;
            }
        }
        CGEventType::MouseMoved
        | CGEventType::LeftMouseDragged
        | CGEventType::RightMouseDragged
        | CGEventType::OtherMouseDragged => {
            let loc = CGEventGetLocation(Some(ev));
            let (ox, oy) = REGION_ORIGIN.get().copied().unwrap_or((0.0, 0.0));
            signals[0] = Some(InputSignal::CursorMove {
                x: loc.x as f32 - ox,
                y: loc.y as f32 - oy,
            });
            n = 1;
        }
        CGEventType::LeftMouseDown => {
            let loc = CGEventGetLocation(Some(ev));
            let (ox, oy) = REGION_ORIGIN.get().copied().unwrap_or((0.0, 0.0));
            signals[0] = Some(InputSignal::CursorMove {
                x: loc.x as f32 - ox,
                y: loc.y as f32 - oy,
            });
            signals[1] = Some(InputSignal::MousePress(MouseButtonKind::Left));
            n = 2;
        }
        CGEventType::LeftMouseUp => {
            signals[0] = Some(InputSignal::MouseRelease(MouseButtonKind::Left));
            n = 1;
        }
        CGEventType::RightMouseDown => {
            let loc = CGEventGetLocation(Some(ev));
            let (ox, oy) = REGION_ORIGIN.get().copied().unwrap_or((0.0, 0.0));
            signals[0] = Some(InputSignal::CursorMove {
                x: loc.x as f32 - ox,
                y: loc.y as f32 - oy,
            });
            signals[1] = Some(InputSignal::MousePress(MouseButtonKind::Right));
            n = 2;
        }
        CGEventType::RightMouseUp => {
            signals[0] = Some(InputSignal::MouseRelease(MouseButtonKind::Right));
            n = 1;
        }
        CGEventType::OtherMouseDown | CGEventType::OtherMouseUp => {
            let btn_num =
                CGEventGetIntegerValueField(Some(ev), CGEventField::MouseEventButtonNumber);
            let btn = match btn_num {
                2 => MouseButtonKind::Middle,
                3 => MouseButtonKind::SideBack,
                4 => MouseButtonKind::SideFwd,
                _ => MouseButtonKind::Middle,
            };
            if ev_type == CGEventType::OtherMouseDown {
                let loc = CGEventGetLocation(Some(ev));
                let (ox, oy) = REGION_ORIGIN.get().copied().unwrap_or((0.0, 0.0));
                signals[0] = Some(InputSignal::CursorMove {
                    x: loc.x as f32 - ox,
                    y: loc.y as f32 - oy,
                });
                signals[1] = Some(InputSignal::MousePress(btn));
                n = 2;
            } else {
                signals[0] = Some(InputSignal::MouseRelease(btn));
                n = 1;
            }
        }
        CGEventType::ScrollWheel => {
            let dy =
                CGEventGetIntegerValueField(Some(ev), CGEventField::ScrollWheelEventDeltaAxis1);
            if dy > 0 {
                signals[0] = Some(InputSignal::MouseScroll(slate_capture::MouseScrollDir::Up));
                n = 1;
            } else if dy < 0 {
                signals[0] = Some(InputSignal::MouseScroll(
                    slate_capture::MouseScrollDir::Down,
                ));
                n = 1;
            }
        }
        _ => {}
    }

    if n > 0
        && let Some(tracker) = TRACKER.get()
        && let Ok(mut guard) = tracker.lock()
    {
        for sig in signals[..n].iter().flatten() {
            guard.handle(*sig, now);
        }
    }
    event.as_ptr()
}

struct InputOverlayView {
    image: Option<Arc<RenderImage>>,
    last_frame: Option<InputOverlayFrame>,
}

impl Render for InputOverlayView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .bg(rgba(0x00000000))
            .when_some(self.image.clone(), |d, render_img| {
                d.child(img(render_img).size_full().object_fit(ObjectFit::Fill))
            })
    }
}

pub fn run_input_overlay(options: InputOverlayOptions) -> Result<()> {
    if !CGPreflightListenEventAccess() {
        let _ = CGRequestListenEventAccess();
        bail!("缺少 macOS「输入监控」权限：请在 系统设置 → 隐私与安全性 → 输入监控 中允许 Slate");
    }

    STOP_OVERLAY.store(false, Ordering::Relaxed);
    let logical_w = options.w.max(64);
    let logical_h = options.h.max(48);
    let _ = REGION_ORIGIN.set((options.x as f32, options.y as f32));
    let _ = TRACKER.set(Mutex::new(InputStateTracker::new_with_bounds(
        options.position,
        logical_w as f32,
        logical_h as f32,
    )));
    unsafe {
        libc::signal(
            libc::SIGINT,
            handle_stop_signal as *const () as libc::sighandler_t,
        );
        libc::signal(
            libc::SIGTERM,
            handle_stop_signal as *const () as libc::sighandler_t,
        );
    }

    let margin_left = options.x;
    let margin_top = options.y;
    let scale = options.scale.max(1.0) as f32;
    let phys_w = ((logical_w as f32) * scale).round().max(1.0) as u32;
    let phys_h = ((logical_h as f32) * scale).round().max(1.0) as u32;

    // CFRunLoopStop is documented thread-safe even though CFRetained<CFRunLoop> is !Send.
    struct SendRunLoop(objc2_core_foundation::CFRetained<CFRunLoop>);
    unsafe impl Send for SendRunLoop {}

    let tap_rl: Arc<Mutex<Option<SendRunLoop>>> = Arc::new(Mutex::new(None));
    let tap_rl_bg = tap_rl.clone();
    std::thread::spawn(move || {
        let mask: CGEventMask = (1 << CGEventType::KeyDown.0)
            | (1 << CGEventType::KeyUp.0)
            | (1 << CGEventType::FlagsChanged.0)
            | (1 << CGEventType::MouseMoved.0)
            | (1 << CGEventType::LeftMouseDragged.0)
            | (1 << CGEventType::RightMouseDragged.0)
            | (1 << CGEventType::OtherMouseDragged.0)
            | (1 << CGEventType::LeftMouseDown.0)
            | (1 << CGEventType::LeftMouseUp.0)
            | (1 << CGEventType::RightMouseDown.0)
            | (1 << CGEventType::RightMouseUp.0)
            | (1 << CGEventType::OtherMouseDown.0)
            | (1 << CGEventType::OtherMouseUp.0)
            | (1 << CGEventType::ScrollWheel.0);
        let Some(port) = (unsafe {
            CGEventTapCreate(
                CGEventTapLocation::SessionEventTap,
                CGEventTapPlacement::HeadInsertEventTap,
                CGEventTapOptions::ListenOnly,
                mask,
                Some(event_tap_cb),
                std::ptr::null_mut(),
            )
        }) else {
            return;
        };
        let Some(source) = CFMachPortCreateRunLoopSource(None, Some(&port), 0) else {
            return;
        };
        if let Some(rl) = CFRunLoop::current() {
            unsafe {
                CFRunLoopAddSource(&rl, Some(&source), kCFRunLoopCommonModes);
            }
            CGEventTapEnable(&port, true);
            if let Ok(mut guard) = tap_rl_bg.lock() {
                *guard = Some(SendRunLoop(rl));
            }
            CFRunLoopRun();
        }
    });

    let app = Application::new();
    app.run(move |cx| {
        let bounds = Bounds::new(
            point(px(margin_left as f32), px(margin_top as f32)),
            size(px(logical_w as f32), px(logical_h as f32)),
        );
        let _ = cx.open_window(
            WindowOptions {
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
                    cx.spawn(async move |view, cx| {
                        loop {
                            let sleep_ms = TRACKER
                                .get()
                                .and_then(|t| t.lock().ok())
                                .map(|t| t.next_poll_timeout_ms(Instant::now()).min(33) as u64)
                                .unwrap_or(33);
                            cx.background_executor()
                                .timer(Duration::from_millis(sleep_ms.max(8)))
                                .await;
                            if STOP_OVERLAY.load(Ordering::Relaxed) {
                                let _ = cx.update(|cx| cx.quit());
                                return;
                            }
                            let frame = TRACKER
                                .get()
                                .and_then(|t| t.lock().ok())
                                .map(|mut t| t.build_frame(Instant::now()));
                            if let Some(frame) = frame {
                                let _ = view.update(cx, |this: &mut InputOverlayView, cx| {
                                    let unchanged = this.last_frame.as_ref().is_some_and(|prev| {
                                        prev.keycaps == frame.keycaps
                                            && (prev.opacity - frame.opacity).abs() < 0.015
                                            && prev.trail.is_empty()
                                            && frame.trail.is_empty()
                                            && prev.ripples.is_empty()
                                            && frame.ripples.is_empty()
                                            && prev.cursor_hold == frame.cursor_hold
                                    });
                                    if !unchanged {
                                        if frame.is_empty() {
                                            this.image = None;
                                        } else {
                                            let bytes = render_input_overlay_frame(
                                                &frame, phys_w, phys_h, scale,
                                            );
                                            this.image = slate_ui::renderer::premultiplied_bgra_to_render_image(
                                                bytes, phys_w, phys_h,
                                            );
                                        }
                                        this.last_frame = Some(frame);
                                        cx.notify();
                                    }
                                });
                            }
                        }
                    })
                    .detach();
                    InputOverlayView {
                        image: None,
                        last_frame: None,
                    }
                })
            },
        );
    });

    if let Ok(mut guard) = tap_rl.lock()
        && let Some(rl) = guard.take()
    {
        CFRunLoopStop(&rl.0);
    }
    Ok(())
}
