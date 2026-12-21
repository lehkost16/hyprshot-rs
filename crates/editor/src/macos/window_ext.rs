use gpui::Window;
use objc2::rc::Retained;
use objc2_app_kit::{
    NSFloatingWindowLevel, NSView, NSWindow, NSWindowCollectionBehavior, NSWindowLevel,
    NSWindowStyleMask,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

const SCREEN_SAVER_WINDOW_LEVEL: NSWindowLevel = 1000;

fn ns_window_from(window: &Window) -> Option<Retained<NSWindow>> {
    let handle = HasWindowHandle::window_handle(window).ok()?;
    let RawWindowHandle::AppKit(appkit) = handle.as_raw() else {
        return None;
    };
    let ns_view: &NSView = unsafe { &*(appkit.ns_view.as_ptr() as *const NSView) };
    ns_view.window()
}

pub(crate) fn ns_view_from(window: &Window) -> Option<&NSView> {
    let handle = HasWindowHandle::window_handle(window).ok()?;
    let RawWindowHandle::AppKit(appkit) = handle.as_raw() else {
        return None;
    };
    Some(unsafe { &*(appkit.ns_view.as_ptr() as *const NSView) })
}

/// Elevates Smart Capture windows above the menu bar, Dock, and fullscreen spaces.
pub fn configure_capture_overlay(window: &Window) {
    let Some(ns_win) = ns_window_from(window) else {
        return;
    };
    ns_win.setStyleMask(NSWindowStyleMask::Borderless);
    if let Some(screen) = ns_win.screen() {
        ns_win.setFrame_display(screen.frame(), true);
    }
    ns_win.setLevel(SCREEN_SAVER_WINDOW_LEVEL);
    ns_win.setCollectionBehavior(
        NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::FullScreenAuxiliary
            | NSWindowCollectionBehavior::Stationary,
    );
    ns_win.setHasShadow(false);
}

/// Marks a Pin, Control Pill, or overlay window as always-on-top across spaces.
pub fn configure_floating_window(window: &Window) {
    let Some(ns_win) = ns_window_from(window) else {
        return;
    };
    ns_win.setLevel(NSFloatingWindowLevel);
    ns_win.setCollectionBehavior(
        NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::FullScreenAuxiliary,
    );
}

/// Enables or disables click-through on macOS floating/pinned windows.
pub fn set_click_through(window: &Window, ignore: bool) {
    let Some(ns_win) = ns_window_from(window) else {
        return;
    };
    ns_win.setIgnoresMouseEvents(ignore);
}
