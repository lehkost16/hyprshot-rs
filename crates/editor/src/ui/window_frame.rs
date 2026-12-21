//! Client-side window edge and corner resize strips for Wayland/X11 CSD frames.

use gpui::{
    App, CursorStyle, IntoElement, MouseButton, MouseDownEvent, ResizeEdge, Window,
    WindowDecorations, div, prelude::*, px,
};

/// Uses server-side decorations on tiling Wayland compositors so GPUI enables an opaque
/// swapchain and `set_opaque_region` (avoiding transparent-black seams under fractional scaling).
pub fn normal_window_decorations() -> WindowDecorations {
    #[cfg(target_os = "linux")]
    {
        let desktop = std::env::var("XDG_CURRENT_DESKTOP")
            .unwrap_or_default()
            .to_ascii_lowercase();
        let is_tiling_wl = std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some()
            || std::env::var_os("SWAYSOCK").is_some()
            || std::env::var_os("NIRI_SOCKET").is_some()
            || (!desktop.contains("gnome")
                && !desktop.contains("kde")
                && !desktop.contains("plasma"));
        if is_tiling_wl {
            WindowDecorations::Server
        } else {
            WindowDecorations::Client
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        WindowDecorations::Client
    }
}

const EDGE_HIT: f32 = 6.0;
const CORNER_HIT: f32 = 12.0;

fn edge_handle(
    cursor: CursorStyle,
    edge: ResizeEdge,
    style: impl FnOnce(gpui::Div) -> gpui::Div,
) -> impl IntoElement {
    style(div().absolute().cursor(cursor)).on_mouse_down(
        MouseButton::Left,
        move |_: &MouseDownEvent, window: &mut Window, cx: &mut App| {
            cx.stop_propagation();
            window.start_window_resize(edge);
        },
    )
}

/// Invisible 8-direction resize handles along the window edges and corners.
/// Must be attached as a late child on a `.relative()` root container so hit-testing
/// sits above edge-touching sidebars and headers.
pub fn resize_handles() -> impl IntoElement {
    div()
        .absolute()
        .inset_0()
        .child(edge_handle(
            CursorStyle::ResizeUpDown,
            ResizeEdge::Top,
            |d| {
                d.top_0()
                    .left(px(CORNER_HIT))
                    .right(px(CORNER_HIT))
                    .h(px(EDGE_HIT))
            },
        ))
        .child(edge_handle(
            CursorStyle::ResizeUpDown,
            ResizeEdge::Bottom,
            |d| {
                d.bottom_0()
                    .left(px(CORNER_HIT))
                    .right(px(CORNER_HIT))
                    .h(px(EDGE_HIT))
            },
        ))
        .child(edge_handle(
            CursorStyle::ResizeLeftRight,
            ResizeEdge::Left,
            |d| {
                d.left_0()
                    .top(px(CORNER_HIT))
                    .bottom(px(CORNER_HIT))
                    .w(px(EDGE_HIT))
            },
        ))
        .child(edge_handle(
            CursorStyle::ResizeLeftRight,
            ResizeEdge::Right,
            |d| {
                d.right_0()
                    .top(px(CORNER_HIT))
                    .bottom(px(CORNER_HIT))
                    .w(px(EDGE_HIT))
            },
        ))
        .child(edge_handle(
            CursorStyle::ResizeUpLeftDownRight,
            ResizeEdge::TopLeft,
            |d| d.top_0().left_0().w(px(CORNER_HIT)).h(px(CORNER_HIT)),
        ))
        .child(edge_handle(
            CursorStyle::ResizeUpRightDownLeft,
            ResizeEdge::TopRight,
            |d| d.top_0().right_0().w(px(CORNER_HIT)).h(px(CORNER_HIT)),
        ))
        .child(edge_handle(
            CursorStyle::ResizeUpRightDownLeft,
            ResizeEdge::BottomLeft,
            |d| d.bottom_0().left_0().w(px(CORNER_HIT)).h(px(CORNER_HIT)),
        ))
        .child(edge_handle(
            CursorStyle::ResizeUpLeftDownRight,
            ResizeEdge::BottomRight,
            |d| d.bottom_0().right_0().w(px(CORNER_HIT)).h(px(CORNER_HIT)),
        ))
}
