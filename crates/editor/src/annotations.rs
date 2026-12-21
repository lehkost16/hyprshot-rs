use crate::config::EditorToolState;
use gpui::Point;

/// Curated 6-color high-contrast annotation palette calibrated for both light and dark UIs.
pub const PALETTE: &[[u8; 4]] = &[
    [239, 68, 68, 255],   // Vermilion Red (default primary)
    [245, 158, 11, 255],  // Warm Amber
    [16, 185, 129, 255],  // Emerald Green
    [59, 130, 246, 255],  // Studio Blue
    [30, 41, 59, 255],    // Slate Ink (light backgrounds)
    [248, 250, 252, 255], // Porcelain White (dark/terminal backgrounds)
];

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ToolSizeSpec {
    /// Small, Medium (default), and Large logical-pixel presets.
    pub presets: [f32; 3],
    pub min: f32,
    pub max: f32,
    pub step: f32,
}

impl ToolSizeSpec {
    pub fn default_value(self) -> f32 {
        self.presets[1]
    }

    pub fn clamp(self, value: f32) -> f32 {
        value.clamp(self.min, self.max)
    }

    pub fn adjust(self, current: f32, delta_steps: i32) -> f32 {
        self.clamp((current + delta_steps as f32 * self.step).round())
    }

    pub fn nearest_preset_index(self, current: f32) -> usize {
        self.presets
            .iter()
            .enumerate()
            .min_by(|(_, a), (_, b)| (current - **a).abs().total_cmp(&(current - **b).abs()))
            .map(|(i, _)| i)
            .unwrap_or(1)
    }
}

/// Shared logical-pixel stroke width for shapes and lines (Rect, Ellipse, Line, Arrow, Freehand).
pub const UNIFIED_STROKE_WIDTH: f32 = 3.5;

/// Whether the secondary attribute bar exposes an explicit S/M/L size picker.
/// Only Text exposes sizing; all stroke/shape tools stay locked to calibrated defaults.
pub fn tool_shows_size_picker(tool: ToolKind) -> bool {
    tool == ToolKind::Text
}

/// Maps legacy privacy tool variants (`SecureBlur` / `Blur` / `BlackOut`) to `Mosaic`.
pub fn normalize_ui_tool(tool: ToolKind) -> ToolKind {
    match tool {
        ToolKind::SecureBlur | ToolKind::Blur | ToolKind::BlackOut => ToolKind::Mosaic,
        other => other,
    }
}

/// Unified logical-pixel size specification for every annotation tool.
/// Defaults are calibrated for crisp, balanced strokes on 2K/4K HiDPI displays.
pub fn tool_size_spec(tool: ToolKind) -> Option<ToolSizeSpec> {
    match tool {
        ToolKind::Rectangle | ToolKind::Ellipse | ToolKind::Arrow | ToolKind::Line => {
            Some(ToolSizeSpec {
                presets: [2.5, UNIFIED_STROKE_WIDTH, 5.5],
                min: 1.0,
                max: 16.0,
                step: 0.5,
            })
        }
        ToolKind::Freehand => Some(ToolSizeSpec {
            presets: [2.5, UNIFIED_STROKE_WIDTH, 6.0],
            min: 1.0,
            max: 20.0,
            step: 0.5,
        }),
        ToolKind::Highlight => Some(ToolSizeSpec {
            presets: [16.0, 20.0, 28.0],
            min: 8.0,
            max: 44.0,
            step: 2.0,
        }),
        ToolKind::Mosaic => Some(ToolSizeSpec {
            presets: [12.0, 16.0, 24.0],
            min: 6.0,
            max: 48.0,
            step: 2.0,
        }),
        ToolKind::Blur | ToolKind::SecureBlur => Some(ToolSizeSpec {
            presets: [10.0, 14.0, 22.0],
            min: 4.0,
            max: 36.0,
            step: 2.0,
        }),
        ToolKind::Spotlight => Some(ToolSizeSpec {
            presets: [48.0, 60.0, 76.0],
            min: 20.0,
            max: 90.0,
            step: 5.0,
        }),
        ToolKind::Text => Some(ToolSizeSpec {
            presets: [20.0, 28.0, 40.0],
            min: 12.0,
            max: 80.0,
            step: 2.0,
        }),
        ToolKind::Badge => Some(ToolSizeSpec {
            presets: [14.0, 16.0, 20.0],
            min: 10.0,
            max: 36.0,
            step: 1.0,
        }),
        ToolKind::Select | ToolKind::Eraser | ToolKind::BlackOut => None,
    }
}

pub fn resolve_tool_defaults(tool: ToolKind, tool_state: &EditorToolState) -> (f32, [u8; 4], bool) {
    let spec = tool_size_spec(tool);
    let default_width = spec.map_or(UNIFIED_STROKE_WIDTH, ToolSizeSpec::default_value);
    if let Some(ts) = tool_state.tool_settings.get(tool.name()) {
        let color = ts.stroke_color_rgba.unwrap_or(PALETTE[0]);
        // Only Text exposes user sizing; fixed stroke tools ignore stale persisted widths so
        // boxes, lines, arrows, and freehand strokes always match identically.
        let width = match spec {
            Some(s) if tool_shows_size_picker(tool) => {
                s.clamp(ts.stroke_width.unwrap_or(default_width))
            }
            _ => default_width,
        };
        let filled = matches!(tool, ToolKind::Rectangle | ToolKind::Ellipse)
            && ts.fill_color_rgba.is_some_and(|f| f[3] > 0);
        (width, color, filled)
    } else {
        (default_width, PALETTE[0], false)
    }
}

pub fn tool_display_label(tool: ToolKind) -> (&'static str, &'static str) {
    match tool {
        ToolKind::Select => ("移动", "V"),
        ToolKind::Rectangle => ("矩形", "1"),
        ToolKind::Ellipse => ("椭圆", "1"),
        ToolKind::Spotlight => ("聚光灯", "1"),
        ToolKind::Arrow => ("箭头", "2"),
        ToolKind::Line => ("直线", "2"),
        ToolKind::Freehand => ("画笔", "3"),
        ToolKind::Highlight => ("荧光笔", "4"),
        ToolKind::Mosaic => ("马赛克", "5"),
        ToolKind::SecureBlur => ("安全模糊", "5"),
        ToolKind::Blur => ("柔化模糊", "5"),
        ToolKind::BlackOut => ("纯黑遮挡", "5"),
        ToolKind::Text => ("文字", "6"),
        ToolKind::Badge => ("序号", "7"),
        ToolKind::Eraser => ("橡皮", "X"),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ArrowStyle {
    #[default]
    Standard,
    Curved,
}

impl ArrowStyle {
    pub fn label(self) -> &'static str {
        match self {
            Self::Standard => "直箭",
            Self::Curved => "弯箭",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TextStyle {
    #[default]
    Plain,
    Outlined,
    Pill,
}

impl TextStyle {
    pub fn label(self) -> &'static str {
        match self {
            Self::Plain => "纯字",
            Self::Outlined => "描边",
            Self::Pill => "胶囊",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SpotlightShape {
    #[default]
    RoundedRect,
    Ellipse,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StrokeType {
    SolidLine,
    DashedLine,
    DottedLine,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ToolGroupState {
    pub preferred_shape: ToolKind,
    pub preferred_connector: ToolKind,
    pub preferred_pen: ToolKind,
    pub arrow_style: ArrowStyle,
}

impl Default for ToolGroupState {
    fn default() -> Self {
        Self {
            preferred_shape: ToolKind::Rectangle,
            preferred_connector: ToolKind::Arrow,
            preferred_pen: ToolKind::Freehand,
            arrow_style: ArrowStyle::Standard,
        }
    }
}

impl ToolGroupState {
    pub fn from_default_tool(default_tool: ToolKind) -> Self {
        let preferred_shape = match default_tool {
            ToolKind::Ellipse | ToolKind::Spotlight => default_tool,
            _ => ToolKind::Rectangle,
        };
        let preferred_connector = if default_tool == ToolKind::Line {
            ToolKind::Line
        } else {
            ToolKind::Arrow
        };
        let preferred_pen = if default_tool == ToolKind::Highlight {
            ToolKind::Highlight
        } else {
            ToolKind::Freehand
        };
        Self {
            preferred_shape,
            preferred_connector,
            preferred_pen,
            arrow_style: ArrowStyle::Standard,
        }
    }

    pub fn record_tool(&mut self, tool: ToolKind) {
        match tool {
            ToolKind::Rectangle | ToolKind::Ellipse | ToolKind::Spotlight => {
                self.preferred_shape = tool
            }
            ToolKind::Arrow | ToolKind::Line => self.preferred_connector = tool,
            ToolKind::Freehand | ToolKind::Highlight => self.preferred_pen = tool,
            _ => {}
        }
    }

    pub fn is_shape_active(active_tool: Option<ToolKind>) -> bool {
        matches!(
            active_tool,
            Some(ToolKind::Rectangle | ToolKind::Ellipse | ToolKind::Spotlight)
        )
    }

    pub fn is_connector_active(active_tool: Option<ToolKind>) -> bool {
        matches!(active_tool, Some(ToolKind::Arrow | ToolKind::Line))
    }

    pub fn is_pen_active(active_tool: Option<ToolKind>) -> bool {
        matches!(active_tool, Some(ToolKind::Freehand | ToolKind::Highlight))
    }

    pub fn toggle_shape(&self, active_tool: Option<ToolKind>) -> Option<ToolKind> {
        if Self::is_shape_active(active_tool) {
            None
        } else {
            Some(self.preferred_shape)
        }
    }

    pub fn toggle_connector(&self, active_tool: Option<ToolKind>) -> Option<ToolKind> {
        if Self::is_connector_active(active_tool) {
            None
        } else {
            Some(self.preferred_connector)
        }
    }

    pub fn toggle_pen(&self, active_tool: Option<ToolKind>) -> Option<ToolKind> {
        if Self::is_pen_active(active_tool) {
            None
        } else {
            Some(self.preferred_pen)
        }
    }

    pub fn shape_icon(&self) -> &'static str {
        match self.preferred_shape {
            ToolKind::Ellipse => "draw-ellipse.svg",
            ToolKind::Spotlight => "spotlight.svg",
            _ => "draw-rectangle.svg",
        }
    }

    pub fn connector_icon(&self) -> &'static str {
        if self.preferred_connector == ToolKind::Line {
            "draw-line.svg"
        } else {
            match self.arrow_style {
                ArrowStyle::Standard => "draw-arrow.svg",
                ArrowStyle::Curved => "arrow-curved.svg",
            }
        }
    }

    pub fn pen_icon(&self) -> &'static str {
        if self.preferred_pen == ToolKind::Highlight {
            "draw-highlight.svg"
        } else {
            "draw-freehand.svg"
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolKind {
    Select,
    Rectangle,
    Ellipse,
    Spotlight,
    Line,
    Arrow,
    Freehand,
    Highlight,
    Mosaic,
    SecureBlur,
    Blur,
    BlackOut,
    Text,
    Badge,
    Eraser,
}

impl ToolKind {
    pub fn name(&self) -> &'static str {
        match self {
            ToolKind::Select => "Select",
            ToolKind::Rectangle => "Rectangle",
            ToolKind::Ellipse => "Ellipse",
            ToolKind::Spotlight => "Spotlight",
            ToolKind::Line => "StraightLine",
            ToolKind::Arrow => "Arrow",
            ToolKind::Freehand => "Pencil",
            ToolKind::Highlight => "MarkerPen",
            ToolKind::Mosaic => "Mosaic",
            ToolKind::SecureBlur => "SecureBlur",
            ToolKind::Blur => "Blur",
            ToolKind::BlackOut => "BlackOut",
            ToolKind::Text => "Text",
            ToolKind::Badge => "SerialNumber",
            ToolKind::Eraser => "Eraser",
        }
    }

    pub fn from_config_value(value: &str) -> Option<Self> {
        match value.trim() {
            "Rectangle" => Some(Self::Rectangle),
            "Ellipse" => Some(Self::Ellipse),
            "Spotlight" => Some(Self::Spotlight),
            "StraightLine" => Some(Self::Line),
            "Arrow" => Some(Self::Arrow),
            "Pencil" => Some(Self::Freehand),
            "MarkerPen" => Some(Self::Highlight),
            "Mosaic" => Some(Self::Mosaic),
            "SecureBlur" => Some(Self::SecureBlur),
            "Blur" => Some(Self::Blur),
            "BlackOut" => Some(Self::BlackOut),
            "Text" => Some(Self::Text),
            "SerialNumber" => Some(Self::Badge),
            "Eraser" => Some(Self::Eraser),
            "Select" => Some(Self::Select),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnnotationHandle {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
    Start,
    End,
}

#[derive(Debug, Clone)]
pub enum Annotation {
    Rectangle {
        start: Point<f32>,
        end: Point<f32>,
        color: [u8; 4],
        width: f32,
        stroke_type: StrokeType,
        fill_color: Option<[u8; 4]>,
    },
    Ellipse {
        start: Point<f32>,
        end: Point<f32>,
        color: [u8; 4],
        width: f32,
        stroke_type: StrokeType,
        fill_color: Option<[u8; 4]>,
    },
    Line {
        start: Point<f32>,
        end: Point<f32>,
        color: [u8; 4],
        width: f32,
        stroke_type: StrokeType,
    },
    Arrow {
        start: Point<f32>,
        end: Point<f32>,
        color: [u8; 4],
        width: f32,
        style: ArrowStyle,
    },
    Freehand {
        points: Vec<Point<f32>>,
        color: [u8; 4],
        width: f32,
    },
    Highlight {
        points: Vec<Point<f32>>,
        color: [u8; 4],
        width: f32,
        straight: bool,
    },
    Mosaic {
        rect: [f32; 4], // [min_x, min_y, max_x, max_y]
        block_size: f32,
    },
    SecureBlur {
        rect: [f32; 4],
        strength: f32,
        seed: u64,
    },
    Blur {
        rect: [f32; 4], // [min_x, min_y, max_x, max_y]
        radius: f32,
    },
    BlackOut {
        rect: [f32; 4],
    },
    Spotlight {
        rect: [f32; 4],
        shape: SpotlightShape,
        dim_alpha: f32,
    },
    Text {
        pos: Point<f32>,
        text: String,
        color: [u8; 4],
        font_size: f32,
        style: TextStyle,
    },
    Badge {
        pos: Point<f32>,
        number: usize,
        color: [u8; 4],
        radius: f32,
    },
    Eraser {
        rect: [f32; 4], // [min_x, min_y, max_x, max_y]
    },
}

impl Annotation {
    #[allow(clippy::too_many_arguments)]
    pub fn start_drawing_styled(
        tool: ToolKind,
        p: Point<f32>,
        color: [u8; 4],
        stroke_width: f32,
        is_filled: bool,
        marker_straight: bool,
        arrow_style: ArrowStyle,
        spotlight_shape: SpotlightShape,
        pixel_scale: f32,
    ) -> Option<Self> {
        let s = pixel_scale.max(0.5);
        let fill_color = if is_filled {
            Some([color[0], color[1], color[2], 72])
        } else {
            None
        };
        match tool {
            ToolKind::Rectangle => Some(Self::Rectangle {
                start: p,
                end: p,
                color,
                width: stroke_width * s,
                stroke_type: StrokeType::SolidLine,
                fill_color,
            }),
            ToolKind::Ellipse => Some(Self::Ellipse {
                start: p,
                end: p,
                color,
                width: stroke_width * s,
                stroke_type: StrokeType::SolidLine,
                fill_color,
            }),
            ToolKind::Spotlight => Some(Self::Spotlight {
                rect: [p.x, p.y, p.x, p.y],
                shape: spotlight_shape,
                dim_alpha: (stroke_width / 100.0).clamp(0.20, 0.90),
            }),
            ToolKind::Line => Some(Self::Line {
                start: p,
                end: p,
                color,
                width: stroke_width * s,
                stroke_type: StrokeType::SolidLine,
            }),
            ToolKind::Arrow => Some(Self::Arrow {
                start: p,
                end: p,
                color,
                width: stroke_width * s,
                style: arrow_style,
            }),
            ToolKind::Freehand => Some(Self::Freehand {
                points: vec![p],
                color,
                width: stroke_width * s,
            }),
            ToolKind::Highlight => Some(Self::Highlight {
                points: vec![p],
                color,
                width: stroke_width.clamp(8.0, 44.0) * s,
                straight: marker_straight,
            }),
            ToolKind::Mosaic => Some(Self::Mosaic {
                rect: [p.x, p.y, p.x, p.y],
                block_size: stroke_width.clamp(6.0, 48.0) * s,
            }),
            ToolKind::SecureBlur => {
                let seed = ((p.x.to_bits() as u64) << 32) ^ (p.y.to_bits() as u64) ^ 0x517C_C1B7;
                Some(Self::SecureBlur {
                    rect: [p.x, p.y, p.x, p.y],
                    strength: stroke_width.clamp(6.0, 40.0) * s,
                    seed,
                })
            }
            ToolKind::Blur => Some(Self::Blur {
                rect: [p.x, p.y, p.x, p.y],
                radius: stroke_width.clamp(4.0, 36.0) * s,
            }),
            ToolKind::BlackOut => Some(Self::BlackOut {
                rect: [p.x, p.y, p.x, p.y],
            }),
            ToolKind::Eraser => Some(Self::Eraser {
                rect: [p.x, p.y, p.x, p.y],
            }),
            _ => None,
        }
    }

    pub fn start_drawing(
        tool: ToolKind,
        p: Point<f32>,
        color: [u8; 4],
        stroke_width: f32,
        is_filled: bool,
        marker_straight: bool,
        pixel_scale: f32,
    ) -> Option<Self> {
        Self::start_drawing_styled(
            tool,
            p,
            color,
            stroke_width,
            is_filled,
            marker_straight,
            ArrowStyle::Standard,
            SpotlightShape::RoundedRect,
            pixel_scale,
        )
    }

    pub fn update_drawing(&mut self, p: Point<f32>) {
        match self {
            Self::Rectangle { end, .. }
            | Self::Ellipse { end, .. }
            | Self::Line { end, .. }
            | Self::Arrow { end, .. } => {
                *end = p;
            }
            Self::Freehand { points, .. } => {
                if points
                    .last()
                    .is_none_or(|last| (last.x - p.x).powi(2) + (last.y - p.y).powi(2) > 4.0)
                {
                    points.push(p);
                }
            }
            Self::Highlight {
                points, straight, ..
            } => {
                if *straight {
                    if points.len() > 1 {
                        points.truncate(1);
                    }
                    points.push(p);
                } else if points
                    .last()
                    .is_none_or(|last| (last.x - p.x).powi(2) + (last.y - p.y).powi(2) > 4.0)
                {
                    points.push(p);
                }
            }
            Self::Mosaic { rect, .. }
            | Self::SecureBlur { rect, .. }
            | Self::Blur { rect, .. }
            | Self::BlackOut { rect }
            | Self::Spotlight { rect, .. }
            | Self::Eraser { rect } => {
                rect[2] = p.x;
                rect[3] = p.y;
            }
            _ => {}
        }
    }

    pub fn update_drawing_constrained(&mut self, p: Point<f32>, shift: bool) {
        if !shift {
            self.update_drawing(p);
            return;
        }
        match self {
            Self::Rectangle { start, end, .. } | Self::Ellipse { start, end, .. } => {
                *end = constrain_square_point(*start, p);
            }
            Self::Line { start, end, .. } | Self::Arrow { start, end, .. } => {
                *end = snap_angle_45(*start, p);
            }
            Self::Highlight {
                points, straight, ..
            } if *straight => {
                if let Some(&origin) = points.first() {
                    let snapped = snap_angle_45(origin, p);
                    if points.len() > 1 {
                        points.truncate(1);
                    }
                    points.push(snapped);
                }
            }
            Self::Mosaic { rect, .. }
            | Self::SecureBlur { rect, .. }
            | Self::Blur { rect, .. }
            | Self::BlackOut { rect }
            | Self::Spotlight { rect, .. }
            | Self::Eraser { rect } => {
                let snapped = constrain_square_point(Point::new(rect[0], rect[1]), p);
                rect[2] = snapped.x;
                rect[3] = snapped.y;
            }
            _ => self.update_drawing(p),
        }
    }

    pub fn finalize_drawing(&mut self) {
        match self {
            Self::Rectangle { start, end, .. } | Self::Ellipse { start, end, .. } => {
                let min_x = start.x.min(end.x);
                let min_y = start.y.min(end.y);
                let max_x = start.x.max(end.x);
                let max_y = start.y.max(end.y);
                *start = Point::new(min_x, min_y);
                *end = Point::new(max_x, max_y);
            }
            Self::Mosaic { rect, .. }
            | Self::SecureBlur { rect, .. }
            | Self::Blur { rect, .. }
            | Self::BlackOut { rect }
            | Self::Spotlight { rect, .. }
            | Self::Eraser { rect } => {
                let min_x = rect[0].min(rect[2]);
                let min_y = rect[1].min(rect[3]);
                let max_x = rect[0].max(rect[2]);
                let max_y = rect[1].max(rect[3]);
                *rect = [min_x, min_y, max_x, max_y];
            }
            _ => {}
        }
    }

    /// Interactive resize/endpoint handles actually supported by this annotation.
    pub fn handles(&self) -> Vec<(AnnotationHandle, Point<f32>)> {
        match self {
            Self::Rectangle { start, end, .. } | Self::Ellipse { start, end, .. } => {
                let min_x = start.x.min(end.x);
                let min_y = start.y.min(end.y);
                let max_x = start.x.max(end.x);
                let max_y = start.y.max(end.y);
                vec![
                    (AnnotationHandle::TopLeft, Point::new(min_x, min_y)),
                    (AnnotationHandle::TopRight, Point::new(max_x, min_y)),
                    (AnnotationHandle::BottomLeft, Point::new(min_x, max_y)),
                    (AnnotationHandle::BottomRight, Point::new(max_x, max_y)),
                ]
            }
            Self::Mosaic { rect, .. }
            | Self::SecureBlur { rect, .. }
            | Self::Blur { rect, .. }
            | Self::BlackOut { rect }
            | Self::Spotlight { rect, .. }
            | Self::Eraser { rect } => {
                let min_x = rect[0].min(rect[2]);
                let min_y = rect[1].min(rect[3]);
                let max_x = rect[0].max(rect[2]);
                let max_y = rect[1].max(rect[3]);
                vec![
                    (AnnotationHandle::TopLeft, Point::new(min_x, min_y)),
                    (AnnotationHandle::TopRight, Point::new(max_x, min_y)),
                    (AnnotationHandle::BottomLeft, Point::new(min_x, max_y)),
                    (AnnotationHandle::BottomRight, Point::new(max_x, max_y)),
                ]
            }
            Self::Line { start, end, .. } | Self::Arrow { start, end, .. } => vec![
                (AnnotationHandle::Start, *start),
                (AnnotationHandle::End, *end),
            ],
            Self::Freehand { .. }
            | Self::Highlight { .. }
            | Self::Text { .. }
            | Self::Badge { .. } => Vec::new(),
        }
    }

    pub fn hit_handle(&self, p: Point<f32>, radius: f32) -> Option<AnnotationHandle> {
        let r = radius.max(8.0);
        let r_sq = r * r;
        self.handles()
            .into_iter()
            .filter_map(|(handle, hp)| {
                let d_sq = (p.x - hp.x).powi(2) + (p.y - hp.y).powi(2);
                (d_sq <= r_sq).then_some((handle, d_sq))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(h, _)| h)
    }

    pub fn drag_handle(&mut self, handle: AnnotationHandle, p: Point<f32>, shift: bool) {
        const MIN_DIM: f32 = 4.0;
        match self {
            Self::Rectangle { start, end, .. } | Self::Ellipse { start, end, .. } => {
                let mut r = [
                    start.x.min(end.x),
                    start.y.min(end.y),
                    start.x.max(end.x),
                    start.y.max(end.y),
                ];
                drag_box_corner(&mut r, handle, p, shift, MIN_DIM);
                *start = Point::new(r[0], r[1]);
                *end = Point::new(r[2], r[3]);
            }
            Self::Mosaic { rect, .. }
            | Self::SecureBlur { rect, .. }
            | Self::Blur { rect, .. }
            | Self::BlackOut { rect }
            | Self::Spotlight { rect, .. }
            | Self::Eraser { rect } => {
                let mut r = [
                    rect[0].min(rect[2]),
                    rect[1].min(rect[3]),
                    rect[0].max(rect[2]),
                    rect[1].max(rect[3]),
                ];
                drag_box_corner(&mut r, handle, p, shift, MIN_DIM);
                *rect = r;
            }
            Self::Line { start, end, .. } | Self::Arrow { start, end, .. } => match handle {
                AnnotationHandle::Start => {
                    *start = if shift { snap_angle_45(*end, p) } else { p };
                }
                AnnotationHandle::End => {
                    *end = if shift { snap_angle_45(*start, p) } else { p };
                }
                _ => {}
            },
            _ => {}
        }
    }

    pub fn set_color(&mut self, new_color: [u8; 4]) -> bool {
        match self {
            Self::Rectangle {
                color, fill_color, ..
            }
            | Self::Ellipse {
                color, fill_color, ..
            } => {
                let next_fill = fill_color.map(|_| [new_color[0], new_color[1], new_color[2], 72]);
                if *color == new_color && *fill_color == next_fill {
                    return false;
                }
                *color = new_color;
                *fill_color = next_fill;
                true
            }
            Self::Line { color, .. }
            | Self::Arrow { color, .. }
            | Self::Freehand { color, .. }
            | Self::Highlight { color, .. }
            | Self::Text { color, .. }
            | Self::Badge { color, .. } => {
                if *color == new_color {
                    return false;
                }
                *color = new_color;
                true
            }
            _ => false,
        }
    }

    pub fn set_filled(&mut self, filled: bool) -> bool {
        match self {
            Self::Rectangle {
                color, fill_color, ..
            }
            | Self::Ellipse {
                color, fill_color, ..
            } => {
                let next = filled.then_some([color[0], color[1], color[2], 72]);
                if *fill_color == next {
                    return false;
                }
                *fill_color = next;
                true
            }
            _ => false,
        }
    }

    pub fn set_arrow_style(&mut self, new_style: ArrowStyle) -> bool {
        if let Self::Arrow { style, .. } = self
            && *style != new_style
        {
            *style = new_style;
            return true;
        }
        false
    }

    pub fn set_text_style(&mut self, new_style: TextStyle) -> bool {
        if let Self::Text { style, .. } = self
            && *style != new_style
        {
            *style = new_style;
            return true;
        }
        false
    }

    pub fn set_text_size(&mut self, new_size: f32) -> bool {
        if let Self::Text { font_size, .. } = self
            && (*font_size - new_size).abs() > 0.1
        {
            *font_size = new_size;
            return true;
        }
        false
    }

    pub fn set_spotlight_shape(&mut self, new_shape: SpotlightShape) -> bool {
        if let Self::Spotlight { shape, .. } = self
            && *shape != new_shape
        {
            *shape = new_shape;
            return true;
        }
        false
    }

    pub fn next_badge_number(annotations: &[Self]) -> usize {
        let max_existing = annotations
            .iter()
            .filter_map(|a| match a {
                Self::Badge { number, .. } => Some(*number),
                _ => None,
            })
            .max()
            .unwrap_or(0);
        (max_existing + 1).min(99)
    }

    /// Returns a copy translated by `(dx, dy)` in image-pixel space so full-screen
    /// annotations can be composited cleanly onto any cropped selection rectangle.
    pub fn translated(&self, dx: f32, dy: f32) -> Self {
        let shift = |p: Point<f32>| Point::new(p.x + dx, p.y + dy);
        let shift_rect = |r: [f32; 4]| [r[0] + dx, r[1] + dy, r[2] + dx, r[3] + dy];
        match self {
            Self::Rectangle {
                start,
                end,
                color,
                width,
                stroke_type,
                fill_color,
            } => Self::Rectangle {
                start: shift(*start),
                end: shift(*end),
                color: *color,
                width: *width,
                stroke_type: *stroke_type,
                fill_color: *fill_color,
            },
            Self::Ellipse {
                start,
                end,
                color,
                width,
                stroke_type,
                fill_color,
            } => Self::Ellipse {
                start: shift(*start),
                end: shift(*end),
                color: *color,
                width: *width,
                stroke_type: *stroke_type,
                fill_color: *fill_color,
            },
            Self::Line {
                start,
                end,
                color,
                width,
                stroke_type,
            } => Self::Line {
                start: shift(*start),
                end: shift(*end),
                color: *color,
                width: *width,
                stroke_type: *stroke_type,
            },
            Self::Arrow {
                start,
                end,
                color,
                width,
                style,
            } => Self::Arrow {
                start: shift(*start),
                end: shift(*end),
                color: *color,
                width: *width,
                style: *style,
            },
            Self::Freehand {
                points,
                color,
                width,
            } => Self::Freehand {
                points: points.iter().copied().map(shift).collect(),
                color: *color,
                width: *width,
            },
            Self::Highlight {
                points,
                color,
                width,
                straight,
            } => Self::Highlight {
                points: points.iter().copied().map(shift).collect(),
                color: *color,
                width: *width,
                straight: *straight,
            },
            Self::Mosaic { rect, block_size } => Self::Mosaic {
                rect: shift_rect(*rect),
                block_size: *block_size,
            },
            Self::SecureBlur {
                rect,
                strength,
                seed,
            } => Self::SecureBlur {
                rect: shift_rect(*rect),
                strength: *strength,
                seed: *seed,
            },
            Self::Blur { rect, radius } => Self::Blur {
                rect: shift_rect(*rect),
                radius: *radius,
            },
            Self::BlackOut { rect } => Self::BlackOut {
                rect: shift_rect(*rect),
            },
            Self::Spotlight {
                rect,
                shape,
                dim_alpha,
            } => Self::Spotlight {
                rect: shift_rect(*rect),
                shape: *shape,
                dim_alpha: *dim_alpha,
            },
            Self::Text {
                pos,
                text,
                color,
                font_size,
                style,
            } => Self::Text {
                pos: shift(*pos),
                text: text.clone(),
                color: *color,
                font_size: *font_size,
                style: *style,
            },
            Self::Badge {
                pos,
                number,
                color,
                radius,
            } => Self::Badge {
                pos: shift(*pos),
                number: *number,
                color: *color,
                radius: *radius,
            },
            Self::Eraser { rect } => Self::Eraser {
                rect: shift_rect(*rect),
            },
        }
    }

    pub fn translate_in_place(&mut self, dx: f32, dy: f32) {
        *self = self.translated(dx, dy);
    }

    /// Bounding box `[min_x, min_y, max_x, max_y]` in image-pixel space.
    pub fn bounds(&self) -> [f32; 4] {
        match self {
            Self::Rectangle {
                start, end, width, ..
            }
            | Self::Ellipse {
                start, end, width, ..
            }
            | Self::Line {
                start, end, width, ..
            } => {
                let half = width * 0.5;
                [
                    start.x.min(end.x) - half,
                    start.y.min(end.y) - half,
                    start.x.max(end.x) + half,
                    start.y.max(end.y) + half,
                ]
            }
            Self::Arrow {
                start,
                end,
                width,
                style,
                ..
            } => {
                let pad = (width * 2.5).max(10.0);
                let mut min_x = start.x.min(end.x);
                let mut min_y = start.y.min(end.y);
                let mut max_x = start.x.max(end.x);
                let mut max_y = start.y.max(end.y);
                if *style == ArrowStyle::Curved {
                    let ctrl = curved_arrow_control(*start, *end);
                    min_x = min_x.min(ctrl.x);
                    min_y = min_y.min(ctrl.y);
                    max_x = max_x.max(ctrl.x);
                    max_y = max_y.max(ctrl.y);
                }
                [min_x - pad, min_y - pad, max_x + pad, max_y + pad]
            }
            Self::Freehand { points, width, .. } | Self::Highlight { points, width, .. } => {
                if points.is_empty() {
                    return [0.0; 4];
                }
                let mut min_x = f32::INFINITY;
                let mut min_y = f32::INFINITY;
                let mut max_x = f32::NEG_INFINITY;
                let mut max_y = f32::NEG_INFINITY;
                for p in points {
                    min_x = min_x.min(p.x);
                    min_y = min_y.min(p.y);
                    max_x = max_x.max(p.x);
                    max_y = max_y.max(p.y);
                }
                let half = width * 0.5;
                [min_x - half, min_y - half, max_x + half, max_y + half]
            }
            Self::Mosaic { rect, .. }
            | Self::SecureBlur { rect, .. }
            | Self::Blur { rect, .. }
            | Self::BlackOut { rect }
            | Self::Spotlight { rect, .. }
            | Self::Eraser { rect } => [
                rect[0].min(rect[2]),
                rect[1].min(rect[3]),
                rect[0].max(rect[2]),
                rect[1].max(rect[3]),
            ],
            Self::Text {
                pos,
                text,
                font_size,
                style,
                ..
            } => {
                let (w, h) = crate::renderer::measure_text_size(text, *font_size);
                let pad = if *style == TextStyle::Pill {
                    (*font_size * 0.35).clamp(6.0, 14.0)
                } else {
                    2.0
                };
                [
                    pos.x - pad,
                    pos.y - pad * 0.6,
                    pos.x + w + pad,
                    pos.y + h + pad * 0.6,
                ]
            }
            Self::Badge { pos, radius, .. } => [
                pos.x - radius,
                pos.y - radius,
                pos.x + radius,
                pos.y + radius,
            ],
        }
    }

    pub fn hit_test_point(&self, p: Point<f32>, hit_margin: f32) -> bool {
        let margin = hit_margin.max(6.0);
        match self {
            Self::Rectangle {
                start,
                end,
                width,
                fill_color,
                ..
            } => {
                let min_x = start.x.min(end.x);
                let min_y = start.y.min(end.y);
                let max_x = start.x.max(end.x);
                let max_y = start.y.max(end.y);
                let tol = (width * 0.5 + margin).max(8.0);
                let in_outer = p.x >= min_x - tol
                    && p.x <= max_x + tol
                    && p.y >= min_y - tol
                    && p.y <= max_y + tol;
                if !in_outer {
                    return false;
                }
                if fill_color.is_some()
                    || (max_x - min_x) <= tol * 2.5
                    || (max_y - min_y) <= tol * 2.5
                {
                    return true;
                }
                let in_inner = p.x > min_x + tol
                    && p.x < max_x - tol
                    && p.y > min_y + tol
                    && p.y < max_y - tol;
                !in_inner
            }
            Self::Ellipse {
                start,
                end,
                width,
                fill_color,
                ..
            } => {
                let cx = (start.x + end.x) * 0.5;
                let cy = (start.y + end.y) * 0.5;
                let rx = ((end.x - start.x).abs() * 0.5).max(1.0);
                let ry = ((end.y - start.y).abs() * 0.5).max(1.0);
                let tol = (width * 0.5 + margin).max(8.0);
                let outer = ((p.x - cx) / (rx + tol)).powi(2) + ((p.y - cy) / (ry + tol)).powi(2);
                if outer > 1.0 {
                    return false;
                }
                if fill_color.is_some() || rx <= tol || ry <= tol {
                    return true;
                }
                let inner = ((p.x - cx) / (rx - tol)).powi(2) + ((p.y - cy) / (ry - tol)).powi(2);
                inner >= 1.0
            }
            Self::Line {
                start, end, width, ..
            } => point_to_segment_distance(p, *start, *end) <= (width * 0.5 + margin).max(10.0),
            Self::Arrow {
                start,
                end,
                width,
                style,
                ..
            } => {
                let tol = (width * 0.5 + margin).max(10.0);
                if *style == ArrowStyle::Curved {
                    let ctrl = curved_arrow_control(*start, *end);
                    let mut prev = *start;
                    (1..=8).any(|step| {
                        let t = step as f32 / 8.0;
                        let inv = 1.0 - t;
                        let cur = Point::new(
                            inv * inv * start.x + 2.0 * inv * t * ctrl.x + t * t * end.x,
                            inv * inv * start.y + 2.0 * inv * t * ctrl.y + t * t * end.y,
                        );
                        let hit = point_to_segment_distance(p, prev, cur) <= tol;
                        prev = cur;
                        hit
                    })
                } else {
                    point_to_segment_distance(p, *start, *end) <= tol
                }
            }
            Self::Freehand { points, width, .. } | Self::Highlight { points, width, .. } => {
                let tol = (width * 0.5 + margin).max(10.0);
                if points.len() == 1 {
                    let dx = p.x - points[0].x;
                    let dy = p.y - points[0].y;
                    return (dx * dx + dy * dy).sqrt() <= tol;
                }
                points
                    .windows(2)
                    .any(|seg| point_to_segment_distance(p, seg[0], seg[1]) <= tol)
            }
            Self::Mosaic { rect, .. }
            | Self::SecureBlur { rect, .. }
            | Self::Blur { rect, .. }
            | Self::BlackOut { rect }
            | Self::Spotlight { rect, .. }
            | Self::Eraser { rect } => {
                let min_x = rect[0].min(rect[2]) - margin;
                let min_y = rect[1].min(rect[3]) - margin;
                let max_x = rect[0].max(rect[2]) + margin;
                let max_y = rect[1].max(rect[3]) + margin;
                p.x >= min_x && p.x <= max_x && p.y >= min_y && p.y <= max_y
            }
            Self::Badge { pos, radius, .. } => {
                let dx = p.x - pos.x;
                let dy = p.y - pos.y;
                (dx * dx + dy * dy).sqrt() <= radius + margin
            }
            Self::Text { .. } => {
                let b = self.bounds();
                p.x >= b[0] - margin
                    && p.x <= b[2] + margin
                    && p.y >= b[1] - margin
                    && p.y <= b[3] + margin
            }
        }
    }

    pub fn hit_index(annotations: &[Self], p: Point<f32>, hit_margin: f32) -> Option<usize> {
        annotations
            .iter()
            .enumerate()
            .rev()
            .find_map(|(idx, ann)| ann.hit_test_point(p, hit_margin).then_some(idx))
    }
}

/// Computes the quadratic Bezier control point for a curved arrow perpendicular to its chord.
pub fn curved_arrow_control(start: Point<f32>, end: Point<f32>) -> Point<f32> {
    let dx = end.x - start.x;
    let dy = end.y - start.y;
    let mid_x = (start.x + end.x) * 0.5;
    let mid_y = (start.y + end.y) * 0.5;
    let bend = 0.34;
    Point::new(mid_x - dy * bend, mid_y + dx * bend)
}

fn constrain_square_point(origin: Point<f32>, p: Point<f32>) -> Point<f32> {
    let dx = p.x - origin.x;
    let dy = p.y - origin.y;
    let side = dx.abs().max(dy.abs());
    let sx = if dx < 0.0 { -1.0 } else { 1.0 };
    let sy = if dy < 0.0 { -1.0 } else { 1.0 };
    Point::new(origin.x + side * sx, origin.y + side * sy)
}

fn snap_angle_45(origin: Point<f32>, p: Point<f32>) -> Point<f32> {
    let dx = p.x - origin.x;
    let dy = p.y - origin.y;
    let len = (dx * dx + dy * dy).sqrt();
    if len <= 1e-3 {
        return p;
    }
    let step = std::f32::consts::FRAC_PI_4;
    let snapped = (dy.atan2(dx) / step).round() * step;
    Point::new(
        origin.x + len * snapped.cos(),
        origin.y + len * snapped.sin(),
    )
}

fn drag_box_corner(
    rect: &mut [f32; 4],
    handle: AnnotationHandle,
    p: Point<f32>,
    shift: bool,
    min_dim: f32,
) {
    let (anchor_x, anchor_y) = match handle {
        AnnotationHandle::TopLeft => (rect[2], rect[3]),
        AnnotationHandle::TopRight => (rect[0], rect[3]),
        AnnotationHandle::BottomLeft => (rect[2], rect[1]),
        AnnotationHandle::BottomRight => (rect[0], rect[1]),
        _ => return,
    };
    let mut target = if shift {
        constrain_square_point(Point::new(anchor_x, anchor_y), p)
    } else {
        p
    };
    match handle {
        AnnotationHandle::TopLeft => {
            target.x = target.x.min(rect[2] - min_dim);
            target.y = target.y.min(rect[3] - min_dim);
            rect[0] = target.x;
            rect[1] = target.y;
        }
        AnnotationHandle::TopRight => {
            target.x = target.x.max(rect[0] + min_dim);
            target.y = target.y.min(rect[3] - min_dim);
            rect[2] = target.x;
            rect[1] = target.y;
        }
        AnnotationHandle::BottomLeft => {
            target.x = target.x.min(rect[2] - min_dim);
            target.y = target.y.max(rect[1] + min_dim);
            rect[0] = target.x;
            rect[3] = target.y;
        }
        AnnotationHandle::BottomRight => {
            target.x = target.x.max(rect[0] + min_dim);
            target.y = target.y.max(rect[1] + min_dim);
            rect[2] = target.x;
            rect[3] = target.y;
        }
        _ => {}
    }
}

fn point_to_segment_distance(p: Point<f32>, a: Point<f32>, b: Point<f32>) -> f32 {
    let abx = b.x - a.x;
    let aby = b.y - a.y;
    let len_sq = abx * abx + aby * aby;
    if len_sq <= 1e-6 {
        return ((p.x - a.x).powi(2) + (p.y - a.y).powi(2)).sqrt();
    }
    let t = (((p.x - a.x) * abx + (p.y - a.y) * aby) / len_sq).clamp(0.0, 1.0);
    let proj_x = a.x + t * abx;
    let proj_y = a.y + t * aby;
    ((p.x - proj_x).powi(2) + (p.y - proj_y).powi(2)).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_tool_name_from_config_value() {
        assert_eq!(
            ToolKind::from_config_value("Rectangle"),
            Some(ToolKind::Rectangle)
        );
        assert_eq!(
            ToolKind::from_config_value("  SerialNumber  "),
            Some(ToolKind::Badge)
        );
        assert_eq!(
            ToolKind::from_config_value("Mosaic"),
            Some(ToolKind::Mosaic)
        );
        assert_eq!(ToolKind::from_config_value("Blur"), Some(ToolKind::Blur));
        assert_eq!(
            ToolKind::from_config_value("Eraser"),
            Some(ToolKind::Eraser)
        );
        assert_eq!(ToolKind::from_config_value("Unknown"), None);
    }

    #[test]
    fn annotation_translation_and_finalize_keep_crop_coordinates_exact() {
        let mut mosaic = Annotation::start_drawing(
            ToolKind::Mosaic,
            Point::new(300.0, 200.0),
            PALETTE[0],
            12.0,
            false,
            false,
            1.0,
        )
        .unwrap();
        mosaic.update_drawing(Point::new(220.0, 140.0));
        mosaic.finalize_drawing();
        let shifted = mosaic.translated(-100.0, -50.0);
        match shifted {
            Annotation::Mosaic { rect, block_size } => {
                assert_eq!(rect, [120.0, 90.0, 200.0, 150.0]);
                assert_eq!(block_size, 12.0);
            }
            other => panic!("expected Mosaic, got {other:?}"),
        }
    }

    #[test]
    fn annotation_hit_index_prefers_topmost_and_respects_hollow_rect() {
        let mut annotations = vec![
            Annotation::Rectangle {
                start: Point::new(20.0, 20.0),
                end: Point::new(200.0, 200.0),
                color: PALETTE[0],
                width: 4.0,
                stroke_type: StrokeType::SolidLine,
                fill_color: None,
            },
            Annotation::Badge {
                pos: Point::new(100.0, 100.0),
                number: 1,
                color: PALETTE[0],
                radius: 16.0,
            },
            Annotation::Arrow {
                start: Point::new(100.0, 100.0),
                end: Point::new(240.0, 100.0),
                color: PALETTE[4],
                width: 4.0,
                style: ArrowStyle::Standard,
            },
        ];
        // Center of hollow rectangle misses the rect itself, hits badge/arrow above it.
        assert_eq!(
            Annotation::hit_index(&annotations, Point::new(100.0, 100.0), 8.0),
            Some(2)
        );
        // Clicking badge edge away from arrow hits badge (1).
        assert_eq!(
            Annotation::hit_index(&annotations, Point::new(88.0, 100.0), 8.0),
            Some(1)
        );
        // Clicking empty center away from badge/arrow misses hollow rectangle.
        assert_eq!(
            Annotation::hit_index(&annotations, Point::new(50.0, 150.0), 8.0),
            None
        );
        // Clicking hollow rectangle border hits rect (0).
        assert_eq!(
            Annotation::hit_index(&annotations, Point::new(20.0, 120.0), 8.0),
            Some(0)
        );

        annotations[1].translate_in_place(30.0, -20.0);
        assert_eq!(
            Annotation::hit_index(&annotations, Point::new(130.0, 80.0), 8.0),
            Some(1)
        );
    }

    #[test]
    fn tool_size_spec_covers_all_drawing_tools_and_supports_12px_text() {
        let text_spec = tool_size_spec(ToolKind::Text).unwrap();
        assert_eq!(text_spec.default_value(), 28.0);
        assert_eq!(text_spec.min, 12.0);
        assert_eq!(text_spec.adjust(16.0, -2), 12.0);
        assert_eq!(text_spec.adjust(12.0, -3), 12.0);
        assert_eq!(text_spec.nearest_preset_index(28.0), 1);
        assert_eq!(text_spec.nearest_preset_index(12.0), 0);

        let badge_spec = tool_size_spec(ToolKind::Badge).unwrap();
        assert_eq!(badge_spec.default_value(), 16.0);
        assert_eq!(badge_spec.adjust(16.0, 1), 17.0);
        assert!(tool_shows_size_picker(ToolKind::Text));
        assert!(!tool_shows_size_picker(ToolKind::Rectangle));

        assert_eq!(
            tool_size_spec(ToolKind::Highlight).unwrap().default_value(),
            20.0
        );
        assert!(tool_size_spec(ToolKind::Mosaic).unwrap().default_value() >= 14.0);
        assert_eq!(normalize_ui_tool(ToolKind::SecureBlur), ToolKind::Mosaic);
        assert_eq!(normalize_ui_tool(ToolKind::Blur), ToolKind::Mosaic);
        assert_eq!(normalize_ui_tool(ToolKind::BlackOut), ToolKind::Mosaic);
        assert_eq!(normalize_ui_tool(ToolKind::Rectangle), ToolKind::Rectangle);
        assert!(tool_size_spec(ToolKind::Select).is_none());
        assert!(tool_size_spec(ToolKind::Eraser).is_none());
    }

    #[test]
    fn annotation_handles_resize_constrain_and_recolor() {
        let mut rect = Annotation::start_drawing(
            ToolKind::Rectangle,
            Point::new(10.0, 10.0),
            PALETTE[0],
            3.5,
            false,
            false,
            1.0,
        )
        .unwrap();
        rect.update_drawing_constrained(Point::new(90.0, 40.0), true);
        rect.finalize_drawing();
        assert_eq!(rect.handles().len(), 4);
        assert_eq!(
            rect.hit_handle(Point::new(91.0, 91.0), 10.0),
            Some(AnnotationHandle::BottomRight)
        );
        rect.drag_handle(AnnotationHandle::TopLeft, Point::new(30.0, 30.0), false);
        assert_eq!(
            rect.hit_handle(Point::new(30.0, 30.0), 8.0),
            Some(AnnotationHandle::TopLeft)
        );
        assert!(rect.set_color(PALETTE[3]));
        assert!(!rect.set_color(PALETTE[3]));

        let mut arrow = Annotation::Arrow {
            start: Point::new(0.0, 0.0),
            end: Point::new(100.0, 10.0),
            color: PALETTE[0],
            width: 3.5,
            style: ArrowStyle::Standard,
        };
        assert_eq!(arrow.handles().len(), 2);
        arrow.drag_handle(AnnotationHandle::End, Point::new(100.0, 12.0), true);
        if let Annotation::Arrow { end, .. } = arrow {
            assert!(
                end.y.abs() < 1e-2,
                "45-deg snap should align horizontal, got {end:?}"
            );
        }

        let badge = Annotation::Badge {
            pos: Point::new(50.0, 50.0),
            number: 1,
            color: PALETTE[0],
            radius: 16.0,
        };
        assert!(badge.handles().is_empty());

        // Curved arrow apex deflects noticeably from its chord and stays selectable along the arc.
        let curved = Annotation::Arrow {
            start: Point::new(0.0, 0.0),
            end: Point::new(200.0, 0.0),
            color: PALETTE[0],
            width: 3.5,
            style: ArrowStyle::Curved,
        };
        let ctrl = curved_arrow_control(Point::new(0.0, 0.0), Point::new(200.0, 0.0));
        assert!((ctrl.y - 68.0).abs() < 1e-3);
        // Midpoint of quadratic Bezier at t=0.5 sits at y = 0.5 * ctrl.y (~34px away from chord).
        assert!(curved.hit_test_point(Point::new(100.0, 34.0), 8.0));
        assert!(!curved.hit_test_point(Point::new(100.0, 0.0), 8.0));
    }

    #[test]
    fn tool_group_state_tracks_preferences_and_icons() {
        let mut groups = ToolGroupState::from_default_tool(ToolKind::Spotlight);
        assert_eq!(groups.preferred_shape, ToolKind::Spotlight);
        assert_eq!(groups.shape_icon(), "spotlight.svg");
        assert_eq!(groups.toggle_shape(None), Some(ToolKind::Spotlight));
        assert_eq!(groups.toggle_shape(Some(ToolKind::Rectangle)), None);

        groups.record_tool(ToolKind::Highlight);
        assert_eq!(groups.preferred_pen, ToolKind::Highlight);
        assert_eq!(groups.pen_icon(), "draw-highlight.svg");
        assert_eq!(groups.toggle_pen(None), Some(ToolKind::Highlight));
        assert_eq!(groups.toggle_pen(Some(ToolKind::Freehand)), None);

        groups.arrow_style = ArrowStyle::Curved;
        assert_eq!(groups.connector_icon(), "arrow-curved.svg");
        groups.record_tool(ToolKind::Line);
        assert_eq!(groups.connector_icon(), "draw-line.svg");
        assert_eq!(groups.toggle_connector(Some(ToolKind::Arrow)), None);
    }
}
