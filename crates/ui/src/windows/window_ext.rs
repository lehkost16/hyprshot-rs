use gpui::{Bounds, Pixels, Window};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use windows_sys::Win32::Foundation::{HWND, POINT};
use windows_sys::Win32::Graphics::Dwm::{
    DWMWA_CLOAK, DWMWA_TRANSITIONS_FORCEDISABLED, DwmFlush, DwmSetWindowAttribute,
};
use windows_sys::Win32::Graphics::Gdi::{InvalidateRect, ScreenToClient};
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GWL_EXSTYLE, GWL_STYLE, GetCursorPos, GetWindowLongPtrW, HWND_TOPMOST, IsWindow, PostMessageW,
    SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSENDCHANGING, SWP_NOSIZE, SWP_SHOWWINDOW,
    SetWindowLongPtrW, SetWindowPos, WM_MOUSEMOVE, WS_CAPTION, WS_EX_LAYERED, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_SYSMENU, WS_THICKFRAME,
};

const WM_MOUSELEAVE: u32 = 0x02A3;

fn hwnd_from(window: &Window) -> Option<HWND> {
    let handle = HasWindowHandle::window_handle(window).ok()?;
    let RawWindowHandle::Win32(win32) = handle.as_raw() else {
        return None;
    };
    Some(win32.hwnd.get() as HWND)
}

/// Prepares a hidden Smart Capture overlay before first paint:
/// disables DWM open/close transitions, cloaks the HWND until Frame 1 is presented,
/// and strips any residual window chrome.
pub fn configure_capture_overlay(window: &Window) {
    let Some(hwnd) = hwnd_from(window) else {
        return;
    };
    unsafe {
        let disable_transitions: u32 = 1;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_TRANSITIONS_FORCEDISABLED as u32,
            (&raw const disable_transitions).cast(),
            std::mem::size_of::<u32>() as u32,
        );
        let cloak: u32 = 1;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_CLOAK as u32,
            (&raw const cloak).cast(),
            std::mem::size_of::<u32>() as u32,
        );

        let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
        let chrome_mask =
            (WS_CAPTION | WS_THICKFRAME | WS_MINIMIZEBOX | WS_MAXIMIZEBOX | WS_SYSMENU) as isize;
        SetWindowLongPtrW(hwnd, GWL_STYLE, style & !chrome_mask);

        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex | WS_EX_TOOLWINDOW as isize);
    }
}

/// Moves and shows the cloaked Smart Capture overlay at exact physical monitor coordinates so
/// DirectX resizes its swapchain and draws Frame 1 off-screen before reveal.
pub fn position_capture_overlay_cloaked(
    window: &Window,
    physical_bounds: Option<(i32, i32, i32, i32)>,
) {
    let Some(hwnd) = hwnd_from(window) else {
        return;
    };
    unsafe {
        if let Some((x, y, w, h)) = physical_bounds {
            SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                x,
                y,
                w,
                h,
                SWP_SHOWWINDOW | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
        } else {
            SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
        }
        let _ = InvalidateRect(hwnd, std::ptr::null(), 0);
    }
}

/// Re-asserts exact physical monitor bounds, flushes DWM composition, and uncloaks the
/// Smart Capture overlay in a single VSync with zero black/border flash.
pub fn reveal_capture_overlay(window: &Window, physical_bounds: Option<(i32, i32, i32, i32)>) {
    let Some(hwnd) = hwnd_from(window) else {
        return;
    };
    unsafe {
        if let Some((x, y, w, h)) = physical_bounds {
            SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                x,
                y,
                w,
                h,
                SWP_NOACTIVATE | SWP_NOSENDCHANGING,
            );
        } else {
            SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
        let _ = DwmFlush();
        let cloak: u32 = 0;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_CLOAK as u32,
            (&raw const cloak).cast(),
            std::mem::size_of::<u32>() as u32,
        );
    }
}

/// Marks a Pin, Control Pill, or overlay window as always-on-top and hidden from Alt+Tab.
pub fn configure_floating_window(window: &Window) {
    let Some(hwnd) = hwnd_from(window) else {
        return;
    };
    unsafe {
        let disable_transitions: u32 = 1;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_TRANSITIONS_FORCEDISABLED as u32,
            (&raw const disable_transitions).cast(),
            std::mem::size_of::<u32>() as u32,
        );
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex | WS_EX_TOOLWINDOW as isize);
        SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        );
    }
}

/// Positions and sizes a floating Pin window in exact physical virtual-screen pixels
/// (keeping it topmost without stealing Z-order/frame chrome).
pub fn position_floating_window_physical(window: &Window, x: i32, y: i32, w: i32, h: i32) {
    let Some(hwnd) = hwnd_from(window) else {
        return;
    };
    unsafe {
        SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            x,
            y,
            w.max(1),
            h.max(1),
            SWP_NOACTIVATE | SWP_FRAMECHANGED,
        );
    }
}

fn compute_click_through_exstyle(ex: isize, ignore: bool, pin_topmost: bool) -> isize {
    let layered = WS_EX_LAYERED as isize;
    let transparent = WS_EX_TRANSPARENT as isize;
    let topmost = WS_EX_TOPMOST as isize;
    let mut next = if ignore {
        ex | layered | transparent
    } else {
        // Keep WS_EX_LAYERED so DWM/GPUI transparent surfaces do not drop composition or Z-order.
        (ex | layered) & !transparent
    };
    if pin_topmost {
        next |= topmost;
    }
    next
}

fn apply_click_through_style(hwnd: HWND, ignore: bool) {
    unsafe {
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let next = compute_click_through_exstyle(ex, ignore, true);
        if next != ex {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, next);
        }
        // Always re-assert HWND_TOPMOST after exstyle changes so click-through pins never sink.
        SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        );
    }
}

/// Toggles Win32 click-through (`WS_EX_LAYERED | WS_EX_TRANSPARENT`) while keeping floating pins topmost.
pub fn set_click_through(window: &Window, ignore: bool) {
    let Some(hwnd) = hwnd_from(window) else {
        return;
    };
    apply_click_through_style(hwnd, ignore);
}

#[derive(Clone)]
struct InputRegionEntry {
    rects: Vec<(f32, f32, f32, f32)>,
    pass_through: bool,
}

fn input_regions() -> &'static Mutex<HashMap<isize, InputRegionEntry>> {
    static MAP: OnceLock<Mutex<HashMap<isize, InputRegionEntry>>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

fn watcher_running() -> &'static AtomicBool {
    static RUNNING: AtomicBool = AtomicBool::new(false);
    &RUNNING
}

fn point_in_any_rect(lx: f32, ly: f32, rects: &[(f32, f32, f32, f32)]) -> bool {
    const PAD: f32 = 1.0;
    rects.iter().any(|&(x, y, w, h)| {
        w > 0.0
            && h > 0.0
            && lx >= x - PAD
            && lx <= x + w + PAD
            && ly >= y - PAD
            && ly <= y + h + PAD
    })
}

fn cursor_client_logical(hwnd: HWND) -> Option<(POINT, f32, f32)> {
    let mut pt = POINT { x: 0, y: 0 };
    if unsafe { GetCursorPos(&raw mut pt) } == 0 {
        return None;
    }
    if unsafe { ScreenToClient(hwnd, &raw mut pt) } == 0 {
        return None;
    }
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    let scale = if dpi >= 48 { dpi as f32 / 96.0 } else { 1.0 };
    Some((pt, pt.x as f32 / scale, pt.y as f32 / scale))
}

fn apply_transparent_flag(hwnd: HWND, pass_through: bool) {
    apply_click_through_style(hwnd, pass_through);
}

fn spawn_input_region_watcher() {
    if watcher_running().swap(true, Ordering::SeqCst) {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("slate-input-region".into())
        .spawn(|| {
            loop {
                std::thread::sleep(Duration::from_millis(16));
                let mut empty = false;
                {
                    let Ok(mut map) = input_regions().lock() else {
                        break;
                    };
                    let left_down = unsafe { GetAsyncKeyState(VK_LBUTTON as i32) } < 0;
                    map.retain(|&raw_hwnd, entry| {
                        let hwnd = raw_hwnd as HWND;
                        if unsafe { IsWindow(hwnd) } == 0 {
                            return false;
                        }
                        let inside = cursor_client_logical(hwnd)
                            .map(|(pt, lx, ly)| (pt, point_in_any_rect(lx, ly, &entry.rects)));
                        match inside {
                            Some((pt, true)) => {
                                if entry.pass_through && !left_down {
                                    apply_transparent_flag(hwnd, false);
                                    entry.pass_through = false;
                                    let lparam = (((pt.y as i16 as u16 as u32) << 16)
                                        | (pt.x as i16 as u16 as u32))
                                        as isize;
                                    unsafe {
                                        let _ = PostMessageW(hwnd, WM_MOUSEMOVE, 0, lparam);
                                    }
                                }
                            }
                            _ => {
                                if !entry.pass_through {
                                    apply_transparent_flag(hwnd, true);
                                    entry.pass_through = true;
                                    unsafe {
                                        let _ = PostMessageW(hwnd, WM_MOUSELEAVE, 0, 0);
                                    }
                                }
                            }
                        }
                        true
                    });
                    if map.is_empty() {
                        empty = true;
                    }
                }
                if empty {
                    watcher_running().store(false, Ordering::SeqCst);
                    let has_more = input_regions().lock().is_ok_and(|m| !m.is_empty());
                    if has_more && !watcher_running().swap(true, Ordering::SeqCst) {
                        continue;
                    }
                    break;
                }
            }
        });
}

/// Emulates Wayland `wl_surface.set_input_region` on Windows:
/// - `Some(rects)`: only clicks inside `rects` (logical coords, e.g. the 28×28 unlock badge)
///   hit the window; the rest of the window passes clicks straight through to any process below.
/// - `None`: restores normal full-window mouse interaction.
pub fn set_input_region(window: &Window, rects: Option<&[Bounds<Pixels>]>) {
    let Some(hwnd) = hwnd_from(window) else {
        return;
    };
    let key = hwnd as isize;
    match rects {
        Some(slice) => {
            let logical_rects: Vec<(f32, f32, f32, f32)> = slice
                .iter()
                .map(|r| {
                    (
                        f32::from(r.origin.x),
                        f32::from(r.origin.y),
                        f32::from(r.size.width),
                        f32::from(r.size.height),
                    )
                })
                .filter(|&(_, _, w, h)| w > 0.0 && h > 0.0)
                .collect();
            let initially_inside = cursor_client_logical(hwnd)
                .is_some_and(|(_, lx, ly)| point_in_any_rect(lx, ly, &logical_rects));
            let pass_through = !initially_inside;
            apply_transparent_flag(hwnd, pass_through);
            if let Ok(mut map) = input_regions().lock() {
                map.insert(
                    key,
                    InputRegionEntry {
                        rects: logical_rects,
                        pass_through,
                    },
                );
            }
            spawn_input_region_watcher();
        }
        None => {
            if let Ok(mut map) = input_regions().lock() {
                map.remove(&key);
            }
            set_click_through(window, false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{compute_click_through_exstyle, point_in_any_rect};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
    };

    #[test]
    fn input_region_hit_test_matches_unlock_badge_and_passes_rest_through() {
        let rects = [(364.0, 8.0, 28.0, 28.0)];
        assert!(point_in_any_rect(378.0, 22.0, &rects));
        assert!(point_in_any_rect(363.5, 8.0, &rects));
        assert!(!point_in_any_rect(200.0, 150.0, &rects));
        assert!(!point_in_any_rect(10.0, 10.0, &rects));
    }

    #[test]
    fn click_through_exstyle_always_keeps_topmost_and_layered() {
        let base = WS_EX_TOOLWINDOW as isize;
        let enabled = compute_click_through_exstyle(base, true, true);
        assert_ne!(enabled & (WS_EX_TRANSPARENT as isize), 0);
        assert_ne!(enabled & (WS_EX_LAYERED as isize), 0);
        assert_ne!(enabled & (WS_EX_TOPMOST as isize), 0);

        let disabled = compute_click_through_exstyle(enabled, false, true);
        assert_eq!(disabled & (WS_EX_TRANSPARENT as isize), 0);
        assert_ne!(disabled & (WS_EX_LAYERED as isize), 0);
        assert_ne!(disabled & (WS_EX_TOPMOST as isize), 0);
    }
}
