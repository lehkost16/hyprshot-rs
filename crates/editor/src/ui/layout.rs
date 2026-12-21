use crate::annotations::{ToolKind, tool_shows_size_picker};

pub const FLOATING_MARGIN: f32 = 6.0;
pub const FLOATING_GAP: f32 = 4.0;
pub const INSPECTOR_GAP: f32 = 8.0;
pub const TOOLBAR_HEIGHT: f32 = 46.0;
pub const SECONDARY_TOOLBAR_HEIGHT: f32 = 40.0;
// Compact bar: 7 grouped tools (Select/Shapes/Connectors/Pen/Mosaic/Text/Badge) + history + Save/Copy CTAs
pub const PRIMARY_TOOLBAR_WIDTH: f32 = 538.0;
pub const BEAUTIFY_INSPECTOR_WIDTH: f32 = 264.0;
pub const BEAUTIFY_INSPECTOR_MIN_HEIGHT: f32 = 444.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DockLayout {
    pub window_width: f32,
    pub window_height: f32,
    pub image_x: f32,
    pub primary_width: f32,
    pub primary_height: f32,
    pub primary_x: f32,
    pub primary_y: f32,
    pub secondary_width: f32,
    pub secondary_height: f32,
    pub secondary_x: f32,
    pub secondary_y: f32,
    pub primary_visible: bool,
    pub secondary_visible: bool,
    pub inspector_visible: bool,
    pub inspector_width: f32,
    pub inspector_height: f32,
    pub inspector_x: f32,
    pub inspector_y: f32,
}

pub fn secondary_toolbar_width_for_tool(tool: Option<ToolKind>) -> f32 {
    let Some(tool) = tool else {
        return 0.0;
    };
    let show_shape_switch = matches!(
        tool,
        ToolKind::Rectangle | ToolKind::Ellipse | ToolKind::Spotlight
    );
    let show_connector_switch = matches!(tool, ToolKind::Arrow | ToolKind::Line);
    let show_pen_switch = matches!(tool, ToolKind::Freehand | ToolKind::Highlight);
    let show_size = tool_shows_size_picker(tool);
    let show_palette = matches!(
        tool,
        ToolKind::Rectangle
            | ToolKind::Ellipse
            | ToolKind::Line
            | ToolKind::Arrow
            | ToolKind::Freehand
            | ToolKind::Highlight
            | ToolKind::Text
            | ToolKind::Badge
    );

    if !show_shape_switch
        && !show_connector_switch
        && !show_pen_switch
        && !show_size
        && !show_palette
    {
        return 0.0;
    }

    // Horizontal padding + active tool badge + divider
    let mut total_w = 24.0f32 + 92.0f32;
    let mut groups = 0;

    if show_shape_switch || show_connector_switch {
        total_w += 96.0; // 3 crisp variant icon buttons
        groups += 1;
    } else if show_pen_switch {
        total_w += 64.0; // 2 crisp pen/highlighter variant buttons
        groups += 1;
    }
    if show_size {
        total_w += 96.0; // Text-only S/M/L font size dots
        groups += 1;
    }
    if show_palette {
        total_w += 168.0; // 6 curated high-contrast swatches
        groups += 1;
    }
    if groups > 1 {
        total_w += (groups - 1) as f32 * 20.0; // divider + gaps
    }
    total_w.ceil()
}

pub fn dock_layout(img_w: f32, img_h: f32, secondary_width: f32, expanded: bool) -> DockLayout {
    dock_layout_with_inspector(img_w, img_h, secondary_width, 0.0, expanded)
}

pub fn dock_layout_with_inspector(
    img_w: f32,
    img_h: f32,
    secondary_width: f32,
    inspector_width: f32,
    expanded: bool,
) -> DockLayout {
    let primary_width = PRIMARY_TOOLBAR_WIDTH;
    let max_toolbar_width = primary_width.max(secondary_width);
    let primary_visible = expanded;
    let secondary_visible = primary_visible && secondary_width > 0.0;
    let inspector_visible = primary_visible && inspector_width > 0.0;

    let stage_width = if primary_visible {
        img_w.max(max_toolbar_width + FLOATING_MARGIN * 2.0)
    } else {
        img_w
    };
    let image_x = ((stage_width - img_w) * 0.5).floor().max(0.0);
    let primary_y = img_h + FLOATING_MARGIN;
    let secondary_y = primary_y + TOOLBAR_HEIGHT + FLOATING_GAP;

    let stage_height = if !primary_visible {
        img_h
    } else {
        img_h
            + TOOLBAR_HEIGHT
            + FLOATING_MARGIN * 2.0
            + if secondary_visible {
                SECONDARY_TOOLBAR_HEIGHT + FLOATING_GAP
            } else {
                0.0
            }
    };

    let window_width = if inspector_visible {
        stage_width + INSPECTOR_GAP + inspector_width + FLOATING_MARGIN
    } else {
        stage_width
    };
    let window_height = if inspector_visible {
        stage_height.max(BEAUTIFY_INSPECTOR_MIN_HEIGHT + FLOATING_MARGIN * 2.0)
    } else {
        stage_height
    };

    // Align toolbars centered when image is narrow, or bottom-right of the stage on wider captures.
    let primary_x = if img_w < max_toolbar_width + FLOATING_MARGIN * 2.0 {
        ((stage_width - primary_width) * 0.5).floor().max(0.0)
    } else {
        (stage_width - (FLOATING_MARGIN + primary_width)).max(0.0)
    };
    let secondary_x = if img_w < max_toolbar_width + FLOATING_MARGIN * 2.0 {
        ((stage_width - secondary_width) * 0.5).floor().max(0.0)
    } else {
        (stage_width - (FLOATING_MARGIN + secondary_width)).max(0.0)
    };

    let inspector_x = stage_width + INSPECTOR_GAP;
    let inspector_y = FLOATING_MARGIN;
    let inspector_height = if inspector_visible {
        (window_height - FLOATING_MARGIN * 2.0).max(BEAUTIFY_INSPECTOR_MIN_HEIGHT)
    } else {
        0.0
    };

    DockLayout {
        window_width,
        window_height,
        image_x,
        primary_width,
        primary_height: TOOLBAR_HEIGHT,
        primary_x,
        primary_y,
        secondary_width,
        secondary_height: SECONDARY_TOOLBAR_HEIGHT,
        secondary_x,
        secondary_y,
        primary_visible,
        secondary_visible,
        inspector_visible,
        inspector_width: if inspector_visible {
            inspector_width
        } else {
            0.0
        },
        inspector_height,
        inspector_x,
        inspector_y,
    }
}

pub fn fit_image_to_screen(
    image_width: f32,
    image_height: f32,
    screen_width: f32,
    screen_height: f32,
) -> (f32, f32, f32) {
    let max_display_w = (screen_width - 60.0).max(320.0);
    let max_display_h = (screen_height
        - (60.0
            + TOOLBAR_HEIGHT
            + SECONDARY_TOOLBAR_HEIGHT
            + FLOATING_MARGIN * 2.0
            + FLOATING_GAP))
        .max(1.0);

    let scale_w = if image_width > max_display_w {
        max_display_w / image_width
    } else {
        1.0
    };
    let scale_h = if image_height > max_display_h {
        max_display_h / image_height
    } else {
        1.0
    };
    let fit_scale = scale_w.min(scale_h);
    (
        (image_width * fit_scale).round(),
        (image_height * fit_scale).round(),
        fit_scale,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dock_aligns_to_bottom_right_on_wide_images() {
        let dock = dock_layout(900.0, 500.0, 420.0, true);
        assert_eq!(dock.window_width, 900.0);
        assert_eq!(dock.image_x, 0.0);
        assert_eq!(
            dock.primary_x + dock.primary_width,
            dock.window_width - FLOATING_MARGIN
        );
        assert_eq!(
            dock.secondary_x + dock.secondary_width,
            dock.window_width - FLOATING_MARGIN
        );
        assert_eq!(dock.primary_y, 500.0 + FLOATING_MARGIN);
    }

    #[test]
    fn dock_keeps_toolbar_visible_and_centers_small_images() {
        let dock = dock_layout(200.0, 120.0, 300.0, true);
        assert!(dock.primary_visible);
        assert!(dock.secondary_visible);
        assert!(dock.window_width >= PRIMARY_TOOLBAR_WIDTH + FLOATING_MARGIN * 2.0);
        assert!(dock.image_x > 0.0);
    }

    #[test]
    fn dock_collapsing_releases_secondary_space() {
        let dock_expanded = dock_layout(900.0, 500.0, 420.0, true);
        let dock_collapsed = dock_layout(900.0, 500.0, 420.0, false);
        assert_eq!(dock_collapsed.window_height, 500.0);
        assert!(!dock_collapsed.primary_visible);
        assert!(dock_expanded.window_height > dock_collapsed.window_height);
        assert_eq!(
            secondary_toolbar_width_for_tool(Some(ToolKind::Mosaic)),
            0.0
        );
        assert!(secondary_toolbar_width_for_tool(Some(ToolKind::Text)) > 0.0);
    }

    #[test]
    fn dock_layout_places_beautify_inspector_right_of_stage() {
        let dock = dock_layout_with_inspector(800.0, 320.0, 0.0, BEAUTIFY_INSPECTOR_WIDTH, true);
        assert!(dock.inspector_visible);
        assert_eq!(dock.image_x, 0.0);
        assert!(dock.inspector_x >= 800.0);
        assert!(dock.window_width > 800.0 + BEAUTIFY_INSPECTOR_WIDTH);
        assert!(dock.window_height >= BEAUTIFY_INSPECTOR_MIN_HEIGHT);
        assert!(dock.primary_x + dock.primary_width <= dock.inspector_x);
    }
}
