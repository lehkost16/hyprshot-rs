use gpui::{Background, BoxShadow, Hsla, Pixels, Rems, Rgba, hsla, point, px, rems, rgb, rgba};
use std::collections::HashMap;
#[cfg(target_os = "linux")]
use std::fs;
#[cfg(target_os = "linux")]
use std::path::PathBuf;

// Architectural slate-stone neutral ramp: crisp cool-neutral light & dark tiers.
pub const BG_CANVAS: u32 = 0xF7F8FA;
pub const BG_SIDEBAR: u32 = 0xF1F3F6;
pub const BG_SURFACE: u32 = 0xFFFFFF;
pub const BG_INPUT: u32 = 0xECEFF4;

pub const DARK_BG_CANVAS: u32 = 0x14161A;
pub const DARK_BG_SIDEBAR: u32 = 0x191C21;
pub const DARK_BG_SURFACE: u32 = 0x1F2329;
pub const DARK_BG_INPUT: u32 = 0x101215;

pub const TEXT_PRIMARY: u32 = 0x15181E;
pub const TEXT_SECONDARY: u32 = 0x4A5262;
pub const TEXT_MUTED: u32 = 0x60697A;

pub const DARK_TEXT_PRIMARY: u32 = 0xEFF2F6;

// Single mineral slate-cobalt accent + harmonized muted semantics.
pub const ACCENT_BLUE: u32 = 0x3462A8;
pub const DARK_ACCENT_BLUE: u32 = 0x6E9EE8;
pub const ACCENT_TEAL: u32 = 0x1E756B;
pub const ACCENT_ROSE: u32 = 0xB83D3D;
pub const ACCENT_EMERALD: u32 = 0x247A57;
pub const ACCENT_AMBER: u32 = 0x9C6514;

pub const DARK_ACCENT_TEAL: u32 = 0x5FAFB0;
pub const DARK_ACCENT_ROSE: u32 = 0xE06C6C;
pub const DARK_ACCENT_EMERALD: u32 = 0x6BBF96;
pub const DARK_ACCENT_AMBER: u32 = 0xD9A959;

/// Monospace family used for tabular figures, shortcut keycaps, timers, and color specs.
#[cfg(target_os = "macos")]
pub const FONT_MONO: &str = "Menlo";
#[cfg(target_os = "windows")]
pub const FONT_MONO: &str = "Consolas";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub const FONT_MONO: &str = "monospace";

// Canonical 3-step body type scale (+ title) shared across Hub, Stage, and Capture UI.
pub const FS_META: f32 = 12.0;
pub const FS_BODY: f32 = 13.0;
pub const FS_HEADING: f32 = 14.0;
pub const FS_TITLE: f32 = 16.0;

// Strict 4px spacing scale constants.
pub const SPACE_1: f32 = 4.0;
pub const SPACE_2: f32 = 8.0;
pub const SPACE_3: f32 = 12.0;
pub const SPACE_4: f32 = 16.0;
pub const SPACE_5: f32 = 20.0;
pub const SPACE_6: f32 = 24.0;
pub const SPACE_8: f32 = 32.0;

// Nested corner radius tokens (`inner = outer - padding`, min 4px; 2px micro for OCR boxes).
pub const R_PANEL: f32 = 16.0;
pub const R_CARD: f32 = 12.0;
pub const R_TROUGH: f32 = 10.0;
pub const R_CONTROL: f32 = 8.0;
pub const R_BADGE: f32 = 4.0;
pub const R_MICRO: f32 = 2.0;

// Shared floating control pill dimensions consumed by GPUI pill and Wayland session HUD.
pub const PILL_RECORD_W: f32 = 228.0;
pub const PILL_LONGSHOT_W: f32 = 268.0;
pub const PILL_HEIGHT: f32 = 40.0;

// Shared overlay, scrim, and viewfinder colors (single source outside ad-hoc hex literals).
pub const SCRIM_LIGHTBOX: u32 = 0x121315D9;
pub const SCRIM_BADGE: u32 = 0x161719C8;
pub const SCRIM_DIM_NO_BG: u32 = 0x080A1036;
pub const SCRIM_DIM_ACTIVE: u32 = 0x080A108E;
pub const SCRIM_VEIL_ACTIVE: u32 = 0x080A1068;
pub const INLINE_EDIT_BG_DARK: u32 = 0x1617197A;
pub const INLINE_EDIT_BG_LIGHT: u32 = 0xFFFFFF66;
pub const LOUPE_OUTER_INK: u32 = 0x111114;
pub const LOUPE_INNER_INK: u32 = 0xFFFFFF;
pub const ON_DARK_INK: u32 = 0xFAFAFA;

pub fn mono_font() -> &'static str {
    FONT_MONO
}

/// Computes a concentric inner radius (`(outer - inset).max(R_BADGE)`).
pub fn inner_radius(outer: f32, inset: f32) -> Pixels {
    px((outer - inset).max(R_BADGE))
}

/// Desktop-adaptive palette loaded from GTK CSS (`noctalia.css` / `gtk.css`) with
/// automatic light/dark luminance derivation so Hub, Stage, and OCR windows match
/// system light/dark themes cleanly while preserving WCAG contrast.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StudioTheme {
    pub is_dark: bool,
    pub source_label: String,
    pub bg_canvas: u32,
    pub bg_sidebar: u32,
    pub bg_surface: u32,
    pub bg_input: u32,
    pub text_primary: u32,
    pub text_secondary: u32,
    pub text_muted: u32,
    pub accent: u32,
    pub accent_fg: u32,
    pub accent_bg: u32,
    pub accent_border: u32,
    pub danger: u32,
    pub danger_bg: u32,
    pub danger_border: u32,
    pub success: u32,
    pub success_bg: u32,
    pub success_border: u32,
    pub teal: u32,
    pub violet: u32,
    pub amber: u32,
    /// Desktop UI scale in percent (`100..=130`) derived from GTK `gtk-font-name` / DPI.
    pub ui_scale_pct: u16,
}

impl Default for StudioTheme {
    fn default() -> Self {
        Self::light_preset(
            BG_CANVAS,
            BG_SIDEBAR,
            TEXT_PRIMARY,
            ACCENT_BLUE,
            contrast_fg(ACCENT_BLUE),
            ACCENT_ROSE,
            "浅色板岩".to_string(),
        )
    }
}

impl StudioTheme {
    /// Default architectural slate-stone dark preset (`#14161A` canvas + `#6E9EE8` cobalt-ink).
    pub fn dark_default() -> Self {
        Self::dark_preset(
            DARK_BG_CANVAS,
            DARK_BG_SIDEBAR,
            DARK_TEXT_PRIMARY,
            DARK_ACCENT_BLUE,
            contrast_fg(DARK_ACCENT_BLUE),
            DARK_ACCENT_ROSE,
            "深色板岩".to_string(),
        )
    }

    /// Detects the active desktop palette (GTK CSS on Linux, Aqua appearance on macOS).
    pub fn detect() -> Self {
        #[cfg(target_os = "macos")]
        {
            let is_dark = std::process::Command::new("defaults")
                .args(["read", "-g", "AppleInterfaceStyle"])
                .output()
                .ok()
                .filter(|o| o.status.success())
                .is_some_and(|o| String::from_utf8_lossy(&o.stdout).trim() == "Dark");
            if is_dark {
                Self::dark_preset(
                    DARK_BG_CANVAS,
                    DARK_BG_SIDEBAR,
                    DARK_TEXT_PRIMARY,
                    DARK_ACCENT_BLUE,
                    contrast_fg(DARK_ACCENT_BLUE),
                    DARK_ACCENT_ROSE,
                    "macOS 深色".to_string(),
                )
            } else {
                Self::light_preset(
                    BG_CANVAS,
                    BG_SIDEBAR,
                    TEXT_PRIMARY,
                    ACCENT_BLUE,
                    contrast_fg(ACCENT_BLUE),
                    ACCENT_ROSE,
                    "macOS 浅色".to_string(),
                )
            }
        }
        #[cfg(target_os = "windows")]
        {
            if windows_apps_use_dark_theme() {
                Self::dark_preset(
                    DARK_BG_CANVAS,
                    DARK_BG_SIDEBAR,
                    DARK_TEXT_PRIMARY,
                    DARK_ACCENT_BLUE,
                    contrast_fg(DARK_ACCENT_BLUE),
                    DARK_ACCENT_ROSE,
                    "Windows 深色".to_string(),
                )
            } else {
                Self::light_preset(
                    BG_CANVAS,
                    BG_SIDEBAR,
                    TEXT_PRIMARY,
                    ACCENT_BLUE,
                    contrast_fg(ACCENT_BLUE),
                    ACCENT_ROSE,
                    "Windows 浅色".to_string(),
                )
            }
        }
        #[cfg(target_os = "linux")]
        {
            for path in gtk_css_candidates() {
                if let Ok(css) = fs::read_to_string(&path)
                    && let Some(parsed) = Self::from_gtk_css(&css)
                {
                    return parsed;
                }
            }
            Self::default()
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
        {
            Self::default()
        }
    }

    /// Detects the active desktop palette plus UI typography scale.
    pub fn detect_with_ui_scale() -> Self {
        #[cfg_attr(not(target_os = "linux"), allow(unused_mut))]
        let mut theme = Self::detect();
        #[cfg(target_os = "linux")]
        {
            theme.ui_scale_pct = detect_desktop_ui_scale_pct();
        }
        theme
    }

    pub fn ui_scale(&self) -> f32 {
        f32::from(self.ui_scale_pct.clamp(100, 130)) / 100.0
    }

    pub fn rem_size_px(&self) -> f32 {
        (16.0 * self.ui_scale()).round()
    }

    /// Scales a base layout/control dimension in logical pixels proportionally to desktop font scale.
    pub fn sp(&self, base: f32) -> Pixels {
        px((base * self.ui_scale()).round())
    }

    /// Scales a 4px-grid multiple (`steps * 4px`) proportionally to desktop font scale.
    pub fn grid(&self, steps: u8) -> Pixels {
        self.sp(f32::from(steps) * SPACE_1)
    }

    /// Converts a base 16px-rem font size into `Rems` so `window.set_rem_size` scales text cleanly.
    pub fn fs(&self, base_px: f32) -> Rems {
        rems(base_px / 16.0)
    }

    pub fn mono_font(&self) -> &'static str {
        FONT_MONO
    }

    pub fn warning(&self) -> u32 {
        self.amber
    }

    /// Guarantees crisp legible foreground ink on `self.accent` even when a GTK theme provides low-contrast `accent_fg`.
    pub fn accent_fg_safe(&self) -> u32 {
        if contrast_ratio(self.accent, self.accent_fg) >= 4.5 {
            self.accent_fg
        } else {
            contrast_fg(self.accent)
        }
    }

    pub fn from_gtk_css(css: &str) -> Option<Self> {
        let mut colors = HashMap::new();
        for line in css.lines() {
            let trimmed = line.trim();
            if let Some(rest) = trimmed.strip_prefix("@define-color ") {
                let mut parts = rest.splitn(2, char::is_whitespace);
                let Some(name) = parts.next() else {
                    continue;
                };
                let Some(val_raw) = parts.next() else {
                    continue;
                };
                let val = val_raw.trim().trim_end_matches(';').trim();
                if let Some(hex) = parse_hex_rgb(val) {
                    colors.insert(name.trim().to_string(), hex);
                }
            }
        }

        let window_bg = *colors.get("window_bg_color")?;
        let window_fg = *colors.get("window_fg_color")?;
        let is_dark = relative_luma(window_bg) < 0.45;
        let sidebar_bg = *colors
            .get("sidebar_bg_color")
            .or_else(|| colors.get("card_bg_color"))
            .unwrap_or(&window_bg);
        let accent = *colors.get("accent_color")?;
        let raw_accent_fg = *colors
            .get("accent_fg_color")
            .unwrap_or(&contrast_fg(accent));
        let accent_fg = if contrast_ratio(accent, raw_accent_fg) >= 4.5 {
            raw_accent_fg
        } else {
            contrast_fg(accent)
        };
        let default_danger = if is_dark {
            DARK_ACCENT_ROSE
        } else {
            ACCENT_ROSE
        };
        let danger = *colors
            .get("destructive_bg_color")
            .or_else(|| colors.get("error_bg_color"))
            .unwrap_or(&default_danger);

        let label = if is_dark {
            format!("深色板岩 · #{accent:06X}")
        } else {
            format!("浅色板岩 · #{accent:06X}")
        };

        // Anchor the 4-tier neutral surface & ink ramps to Slate's architectural slate-stone
        // palette (blending at most ~10% desktop tint) so flat GTK themes like `#FFFFFF/#E8E8E8`
        // never collapse card elevation or muddy sidebar contrast.
        Some(if is_dark {
            let anchored_canvas = mix_rgb(DARK_BG_CANVAS, window_bg, 0.10);
            let anchored_sidebar = mix_rgb(DARK_BG_SIDEBAR, sidebar_bg, 0.10);
            let anchored_fg = mix_rgb(DARK_TEXT_PRIMARY, window_fg, 0.10);
            Self::dark_preset(
                anchored_canvas,
                anchored_sidebar,
                anchored_fg,
                accent,
                accent_fg,
                danger,
                label,
            )
        } else {
            let anchored_canvas = mix_rgb(BG_CANVAS, window_bg, 0.10);
            let anchored_sidebar = mix_rgb(BG_SIDEBAR, sidebar_bg, 0.10);
            let anchored_fg = mix_rgb(TEXT_PRIMARY, window_fg, 0.10);
            Self::light_preset(
                anchored_canvas,
                anchored_sidebar,
                anchored_fg,
                accent,
                accent_fg,
                danger,
                label,
            )
        })
    }

    fn light_preset(
        canvas: u32,
        sidebar: u32,
        text_primary: u32,
        accent: u32,
        accent_fg: u32,
        danger: u32,
        source_label: String,
    ) -> Self {
        let surface = BG_SURFACE;
        let bg_input = mix_rgb(canvas, text_primary, 0.048);
        let text_secondary = derive_text_role(text_primary, canvas, surface, sidebar, 0.24, 7.0);
        let text_muted = derive_text_role(text_primary, canvas, surface, sidebar, 0.34, 5.0);
        let success = ACCENT_EMERALD;
        let teal = ACCENT_TEAL;
        let violet = 0x6F5899;
        let amber = ACCENT_AMBER;

        Self {
            is_dark: false,
            source_label,
            bg_canvas: canvas,
            bg_sidebar: sidebar,
            bg_surface: surface,
            bg_input,
            text_primary,
            text_secondary,
            text_muted,
            accent,
            accent_fg,
            accent_bg: mix_rgb(surface, accent, 0.08),
            accent_border: mix_rgb(surface, accent, 0.26),
            danger,
            danger_bg: mix_rgb(surface, danger, 0.08),
            danger_border: mix_rgb(surface, danger, 0.28),
            success,
            success_bg: mix_rgb(surface, success, 0.09),
            success_border: mix_rgb(surface, success, 0.28),
            teal,
            violet,
            amber,
            ui_scale_pct: 100,
        }
    }

    fn dark_preset(
        canvas: u32,
        sidebar: u32,
        text_primary: u32,
        accent: u32,
        accent_fg: u32,
        danger: u32,
        source_label: String,
    ) -> Self {
        let surface = if canvas == DARK_BG_CANVAS {
            DARK_BG_SURFACE
        } else {
            mix_rgb(canvas, 0xFFFFFF, 0.055)
        };
        let bg_input = if canvas == DARK_BG_CANVAS {
            DARK_BG_INPUT
        } else {
            mix_rgb(canvas, 0x000000, 0.20)
        };
        let text_secondary = derive_text_role(text_primary, canvas, surface, sidebar, 0.22, 7.0);
        let text_muted = derive_text_role(text_primary, canvas, surface, sidebar, 0.35, 5.0);
        let success = DARK_ACCENT_EMERALD;
        let teal = DARK_ACCENT_TEAL;
        let violet = 0xA689CC;
        let amber = DARK_ACCENT_AMBER;

        Self {
            is_dark: true,
            source_label,
            bg_canvas: canvas,
            bg_sidebar: sidebar,
            bg_surface: surface,
            bg_input,
            text_primary,
            text_secondary,
            text_muted,
            accent,
            accent_fg,
            accent_bg: mix_rgb(surface, accent, 0.14),
            accent_border: mix_rgb(surface, accent, 0.34),
            danger,
            danger_bg: mix_rgb(surface, danger, 0.14),
            danger_border: mix_rgb(surface, danger, 0.34),
            success,
            success_bg: mix_rgb(surface, success, 0.13),
            success_border: mix_rgb(surface, success, 0.32),
            teal,
            violet,
            amber,
            ui_scale_pct: 100,
        }
    }

    /// Crisp 1px slate hairline derived from the active ink (`10%` light / `9%` dark).
    pub fn hairline(&self) -> Hsla {
        with_alpha(self.text_primary, if self.is_dark { 0.09 } else { 0.10 })
    }

    /// Alias matching Unslop border vocabulary (`border_subtle`).
    pub fn border_subtle(&self) -> Hsla {
        self.hairline()
    }

    pub fn hairline_strong(&self) -> Hsla {
        with_alpha(self.text_primary, if self.is_dark { 0.16 } else { 0.18 })
    }

    pub fn border_strong(&self) -> Hsla {
        self.hairline_strong()
    }

    pub fn focus_ring(&self) -> Hsla {
        with_alpha(self.accent, if self.is_dark { 0.78 } else { 0.70 })
    }

    pub fn ctl_fill(&self) -> Hsla {
        with_alpha(self.text_primary, if self.is_dark { 0.06 } else { 0.045 })
    }

    pub fn ctl_hover(&self) -> Hsla {
        with_alpha(self.text_primary, if self.is_dark { 0.10 } else { 0.075 })
    }

    pub fn ctl_active(&self) -> Hsla {
        with_alpha(self.text_primary, if self.is_dark { 0.15 } else { 0.115 })
    }

    pub fn segmented_pill_bg(&self) -> Hsla {
        if self.is_dark {
            Hsla::from(rgb(mix_rgb(self.bg_surface, self.text_primary, 0.07)))
        } else {
            Hsla::from(rgb(self.bg_surface))
        }
    }

    pub fn toggle_off_track(&self) -> Hsla {
        with_alpha(self.text_primary, if self.is_dark { 0.18 } else { 0.15 })
    }

    /// Neutral archival mat derived directly from the active slate ramp.
    pub fn thumb_well(&self) -> Hsla {
        if self.is_dark {
            Hsla::from(rgb(mix_rgb(self.bg_canvas, 0x000000, 0.22)))
        } else {
            Hsla::from(rgb(self.bg_input))
        }
    }

    /// Floating bar/overlay surface derived from `bg_surface` with subtle translucency.
    pub fn float_surface(&self) -> Hsla {
        with_alpha(self.bg_surface, if self.is_dark { 0.96 } else { 0.97 })
    }

    pub fn float_border(&self) -> Hsla {
        with_alpha(self.text_primary, if self.is_dark { 0.14 } else { 0.12 })
    }

    /// Caret color matching the theme's single accent ink.
    pub fn caret_rgba(&self) -> [u8; 4] {
        rgb_u32_to_rgba_u8(self.accent)
    }

    /// Text selection wash derived from the theme's single accent ink.
    pub fn selection_rgba(&self) -> [u8; 4] {
        let [r, g, b, _] = rgb_u32_to_rgba_u8(self.accent);
        [r, g, b, if self.is_dark { 78 } else { 56 }]
    }

    pub fn selection_bg(&self) -> Hsla {
        with_alpha(self.accent, if self.is_dark { 0.30 } else { 0.22 })
    }

    /// Crisp solid primary action fill (no surface gradient).
    pub fn primary_pill_bg(&self) -> Background {
        Background::from(rgb(self.accent))
    }

    pub fn primary_pill_hover_bg(&self) -> Background {
        let target = if self.is_dark { 0xFFFFFF } else { 0x000000 };
        Background::from(rgb(mix_rgb(self.accent, target, 0.10)))
    }

    pub fn primary_pill_active_bg(&self) -> Background {
        Background::from(rgb(mix_rgb(self.accent, 0x000000, 0.18)))
    }

    /// Light theme gets small soft neutral shadow; dark theme derives depth from surface steps + hairlines.
    pub fn card_shadows(&self) -> Vec<BoxShadow> {
        if self.is_dark {
            Vec::new()
        } else {
            vec![
                BoxShadow {
                    color: hsla(0.0, 0.0, 0.0, 0.04),
                    offset: point(px(0.0), px(1.0)),
                    blur_radius: px(2.0),
                    spread_radius: px(0.0),
                },
                BoxShadow {
                    color: hsla(0.0, 0.0, 0.0, 0.025),
                    offset: point(px(0.0), px(4.0)),
                    blur_radius: px(10.0),
                    spread_radius: px(-2.0),
                },
            ]
        }
    }

    pub fn raised_pill_shadows(&self) -> Vec<BoxShadow> {
        if self.is_dark {
            Vec::new()
        } else {
            vec![BoxShadow {
                color: hsla(0.0, 0.0, 0.0, 0.07),
                offset: point(px(0.0), px(1.0)),
                blur_radius: px(2.0),
                spread_radius: px(0.0),
            }]
        }
    }

    pub fn float_shadows(&self) -> Vec<BoxShadow> {
        let contact = if self.is_dark { 0.34 } else { 0.07 };
        let ambient = if self.is_dark { 0.40 } else { 0.11 };
        vec![
            BoxShadow {
                color: hsla(0.0, 0.0, 0.0, contact),
                offset: point(px(0.0), px(2.0)),
                blur_radius: px(6.0),
                spread_radius: px(0.0),
            },
            BoxShadow {
                color: hsla(0.0, 0.0, 0.0, ambient),
                offset: point(px(0.0), px(10.0)),
                blur_radius: px(24.0),
                spread_radius: px(-6.0),
            },
        ]
    }

    /// Neutral contact shadow for primary buttons (no colored glow).
    pub fn accent_cta_shadows(&self) -> Vec<BoxShadow> {
        if self.is_dark {
            Vec::new()
        } else {
            vec![BoxShadow {
                color: hsla(0.0, 0.0, 0.0, 0.09),
                offset: point(px(0.0), px(1.0)),
                blur_radius: px(2.0),
                spread_radius: px(0.0),
            }]
        }
    }

    pub fn thumb_shadows(&self) -> Vec<BoxShadow> {
        vec![
            BoxShadow {
                color: hsla(0.0, 0.0, 0.0, 0.18),
                offset: point(px(0.0), px(0.5)),
                blur_radius: px(1.5),
                spread_radius: px(0.0),
            },
            BoxShadow {
                color: hsla(0.0, 0.0, 0.0, 0.08),
                offset: point(px(0.0), px(2.0)),
                blur_radius: px(4.0),
                spread_radius: px(0.0),
            },
        ]
    }
}

pub fn with_alpha(rgb_hex: u32, alpha: f32) -> Hsla {
    let mut color = Hsla::from(rgb(rgb_hex));
    color.a = alpha.clamp(0.0, 1.0);
    color
}

pub fn rgb_u32_to_rgba_u8(rgb_hex: u32) -> [u8; 4] {
    [
        ((rgb_hex >> 16) & 0xFF) as u8,
        ((rgb_hex >> 8) & 0xFF) as u8,
        (rgb_hex & 0xFF) as u8,
        255,
    ]
}

/// WCAG 2.1 linearized relative luminance in `[0.0, 1.0]`.
pub fn wcag_relative_luminance(rgb_hex: u32) -> f32 {
    fn channel(c: u32) -> f32 {
        let s = (c & 0xFF) as f32 / 255.0;
        if s <= 0.04045 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    }
    0.2126 * channel(rgb_hex >> 16) + 0.7152 * channel(rgb_hex >> 8) + 0.0722 * channel(rgb_hex)
}

/// WCAG 2.1 contrast ratio in `[1.0, 21.0]`.
pub fn contrast_ratio(a: u32, b: u32) -> f32 {
    let la = wcag_relative_luminance(a);
    let lb = wcag_relative_luminance(b);
    let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

/// Selects crisp high-contrast dark ink or warm white foreground for any solid background.
pub fn contrast_fg(bg_hex: u32) -> u32 {
    const DARK_INK: u32 = 0x141619;
    const LIGHT_INK: u32 = 0xFAFAFA;
    if contrast_ratio(bg_hex, DARK_INK) >= contrast_ratio(bg_hex, LIGHT_INK) {
        DARK_INK
    } else {
        LIGHT_INK
    }
}

/// Derives a secondary/muted ink color from `primary` toward `canvas` while enforcing
/// `min_contrast` against all three structural surfaces (`canvas`, `surface`, and `sidebar`).
fn derive_text_role(
    primary: u32,
    canvas: u32,
    surface: u32,
    sidebar: u32,
    target_mix: f32,
    min_contrast: f32,
) -> u32 {
    let mut t = target_mix.clamp(0.0, 0.60);
    for _ in 0..24 {
        let candidate = mix_rgb(primary, canvas, t);
        if contrast_ratio(candidate, canvas) >= min_contrast
            && contrast_ratio(candidate, surface) >= min_contrast
            && contrast_ratio(candidate, sidebar) >= min_contrast
        {
            return candidate;
        }
        t = (t - 0.025).max(0.0);
        if t == 0.0 {
            break;
        }
    }
    primary
}

#[cfg(target_os = "windows")]
fn windows_apps_use_dark_theme() -> bool {
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
    let subkey: Vec<u16> = "Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize\0"
        .encode_utf16()
        .collect();
    let value_name: Vec<u16> = "AppsUseLightTheme\0".encode_utf16().collect();
    let mut data: u32 = 1;
    let mut size: u32 = std::mem::size_of::<u32>() as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            value_name.as_ptr(),
            RRF_RT_REG_DWORD,
            std::ptr::null_mut(),
            (&raw mut data).cast(),
            &raw mut size,
        )
    };
    status == 0 && data == 0
}

#[cfg(target_os = "linux")]
fn gtk_css_candidates() -> Vec<PathBuf> {
    let Some(cfg) = dirs::config_dir() else {
        return Vec::new();
    };
    vec![
        cfg.join("gtk-3.0").join("noctalia.css"),
        cfg.join("gtk-4.0").join("noctalia.css"),
        cfg.join("gtk-3.0").join("gtk.css"),
        cfg.join("gtk-4.0").join("gtk.css"),
    ]
}

#[cfg(target_os = "linux")]
fn detect_desktop_ui_scale_pct() -> u16 {
    let Some(cfg) = dirs::config_dir() else {
        return 100;
    };
    for path in [
        cfg.join("gtk-4.0").join("settings.ini"),
        cfg.join("gtk-3.0").join("settings.ini"),
    ] {
        if let Ok(contents) = fs::read_to_string(&path)
            && let Some(pct) = parse_gtk_settings_ui_scale_pct(&contents)
        {
            return pct;
        }
    }
    100
}

pub fn parse_gtk_settings_ui_scale_pct(ini: &str) -> Option<u16> {
    let mut font_pt: Option<f32> = None;
    let mut dpi_scale = 1.0f32;
    for raw in ini.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        let Some((key, val)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let val = val.trim().trim_matches('"').trim_matches('\'');
        if key == "gtk-font-name" {
            if let Some(pt) = val
                .split_whitespace()
                .last()
                .and_then(|s| s.parse::<f32>().ok())
                .filter(|&v| (6.0..=36.0).contains(&v))
            {
                font_pt = Some(pt);
            }
        } else if key == "gtk-xft-dpi"
            && let Ok(dpi) = val.parse::<f32>()
            && dpi > 0.0
        {
            // GTK encodes Xft DPI in 1024ths of a DPI; 96 DPI = 98304.
            dpi_scale = (dpi / 98_304.0).clamp(0.75, 2.0);
        }
    }
    let pt = font_pt?;
    let body_px = pt * (96.0 / 72.0) * dpi_scale;
    // Compare against 10.5pt (14px) standard desktop body baseline.
    let pct = ((body_px / 14.0) * 100.0).round() as u16;
    Some(pct.clamp(100, 130))
}

fn parse_hex_rgb(raw: &str) -> Option<u32> {
    let trimmed = raw.trim().strip_prefix('#')?;
    if trimmed.len() == 6 {
        u32::from_str_radix(trimmed, 16).ok()
    } else if trimmed.len() == 8 {
        u32::from_str_radix(&trimmed[..6], 16).ok()
    } else {
        None
    }
}

fn relative_luma(rgb_hex: u32) -> f32 {
    let r = ((rgb_hex >> 16) & 0xFF) as f32 / 255.0;
    let g = ((rgb_hex >> 8) & 0xFF) as f32 / 255.0;
    let b = (rgb_hex & 0xFF) as f32 / 255.0;
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

pub fn mix_rgb(a: u32, b: u32, t: f32) -> u32 {
    let t = t.clamp(0.0, 1.0);
    let mix = |ca: u32, cb: u32| -> u32 {
        ((ca as f32 * (1.0 - t) + cb as f32 * t).round() as u32).min(255)
    };
    let r = mix((a >> 16) & 0xFF, (b >> 16) & 0xFF);
    let g = mix((a >> 8) & 0xFF, (b >> 8) & 0xFF);
    let b = mix(a & 0xFF, b & 0xFF);
    (r << 16) | (g << 8) | b
}

/// Layered neutral shadow lifting floating bars off both light and dark screens without hue cast.
pub fn float_shadows() -> Vec<BoxShadow> {
    vec![
        BoxShadow {
            color: hsla(0.0, 0.0, 0.0, 0.08),
            offset: point(px(0.0), px(2.0)),
            blur_radius: px(6.0),
            spread_radius: px(0.0),
        },
        BoxShadow {
            color: hsla(0.0, 0.0, 0.0, 0.14),
            offset: point(px(0.0), px(10.0)),
            blur_radius: px(24.0),
            spread_radius: px(-4.0),
        },
    ]
}

pub fn rgba_u8(c: [u8; 4]) -> Rgba {
    rgba(((c[0] as u32) << 24) | ((c[1] as u32) << 16) | ((c[2] as u32) << 8) | (c[3] as u32))
}

/// Shared paper tint palette consumed by both floating note cards and Hub previews.
#[derive(Clone, Copy, Debug)]
pub struct NotePaperPalette {
    pub swatch_hex: u32,
    pub card_bg: u32,
    pub well_bg: u32,
    pub header_bg: u32,
    pub stripe_bg: u32,
    pub table_head_bg: u32,
    pub gutter_bg: u32,
    pub accent_strip: Option<u32>,
    pub border: Hsla,
    pub soft_col_divider: Hsla,
}

impl StudioTheme {
    pub fn note_paper_palette(&self, tint: slate_core::NoteTint) -> NotePaperPalette {
        use slate_core::NoteTint;
        match (tint, self.is_dark) {
            (NoteTint::Paper, false) => NotePaperPalette {
                swatch_hex: 0xE6E9EF,
                card_bg: self.bg_surface,
                well_bg: self.bg_canvas,
                header_bg: self.bg_sidebar,
                stripe_bg: self.bg_canvas,
                table_head_bg: mix_rgb(self.bg_sidebar, self.bg_canvas, 0.30),
                gutter_bg: mix_rgb(self.bg_canvas, self.bg_sidebar, 0.50),
                accent_strip: None,
                border: self.border_strong(),
                soft_col_divider: self.border_subtle(),
            },
            (NoteTint::Paper, true) => NotePaperPalette {
                swatch_hex: 0x464C56,
                card_bg: self.bg_surface,
                well_bg: self.bg_canvas,
                header_bg: self.bg_sidebar,
                stripe_bg: mix_rgb(self.bg_surface, self.bg_canvas, 0.45),
                table_head_bg: mix_rgb(self.bg_sidebar, self.bg_surface, 0.45),
                gutter_bg: mix_rgb(self.bg_canvas, self.bg_sidebar, 0.55),
                accent_strip: None,
                border: self.border_strong(),
                soft_col_divider: self.border_subtle(),
            },
            (NoteTint::Amber, false) => NotePaperPalette {
                swatch_hex: 0xE6C66C,
                card_bg: 0xFDFBF4,
                well_bg: 0xFDFBF4,
                header_bg: 0xF5EED8,
                stripe_bg: 0xF9F5E8,
                table_head_bg: 0xF2E9CC,
                gutter_bg: 0xF6F0DC,
                accent_strip: Some(0xC99832),
                border: with_alpha(0x9C6514, 0.24),
                soft_col_divider: with_alpha(0x9C6514, 0.11),
            },
            (NoteTint::Amber, true) => NotePaperPalette {
                swatch_hex: 0xB89140,
                card_bg: 0x221F19,
                well_bg: 0x221F19,
                header_bg: 0x28241D,
                stripe_bg: 0x26221B,
                table_head_bg: 0x2E2920,
                gutter_bg: 0x27231C,
                accent_strip: Some(0xC79B46),
                border: with_alpha(0xD9A959, 0.20),
                soft_col_divider: with_alpha(0xD9A959, 0.10),
            },
            (NoteTint::Sage, false) => NotePaperPalette {
                swatch_hex: 0x8BC2A2,
                card_bg: 0xF8FCF9,
                well_bg: 0xF8FCF9,
                header_bg: 0xE6F1EA,
                stripe_bg: 0xEFF7F2,
                table_head_bg: 0xDFEDE4,
                gutter_bg: 0xE9F3EC,
                accent_strip: Some(0x368964),
                border: with_alpha(0x247A57, 0.22),
                soft_col_divider: with_alpha(0x247A57, 0.10),
            },
            (NoteTint::Sage, true) => NotePaperPalette {
                swatch_hex: 0x528E6E,
                card_bg: 0x1A221E,
                well_bg: 0x1A221E,
                header_bg: 0x202924,
                stripe_bg: 0x1D2621,
                table_head_bg: 0x24302A,
                gutter_bg: 0x1F2823,
                accent_strip: Some(0x5DA480),
                border: with_alpha(0x6BBF96, 0.18),
                soft_col_divider: with_alpha(0x6BBF96, 0.10),
            },
            (NoteTint::Sky, false) => NotePaperPalette {
                swatch_hex: 0x8BB2E2,
                card_bg: 0xF8FBFE,
                well_bg: 0xF8FBFE,
                header_bg: 0xE6EEF8,
                stripe_bg: 0xEFF4FB,
                table_head_bg: 0xDFEAF6,
                gutter_bg: 0xEAF1FA,
                accent_strip: Some(0x3B72BD),
                border: with_alpha(0x2558B8, 0.20),
                soft_col_divider: with_alpha(0x2558B8, 0.10),
            },
            (NoteTint::Sky, true) => NotePaperPalette {
                swatch_hex: 0x527CB0,
                card_bg: 0x1A202A,
                well_bg: 0x1A202A,
                header_bg: 0x202733,
                stripe_bg: 0x1D232E,
                table_head_bg: 0x242D3B,
                gutter_bg: 0x1F2632,
                accent_strip: Some(0x6490CC),
                border: with_alpha(0x6E9EF5, 0.18),
                soft_col_divider: with_alpha(0x6E9EF5, 0.10),
            },
            (NoteTint::Rose, false) => NotePaperPalette {
                swatch_hex: 0xE2A0AA,
                card_bg: 0xFDF9FA,
                well_bg: 0xFDF9FA,
                header_bg: 0xF4E7EA,
                stripe_bg: 0xF9F0F2,
                table_head_bg: 0xF0E0E4,
                gutter_bg: 0xF5EAEC,
                accent_strip: Some(0xBA5B70),
                border: with_alpha(0xB83D3D, 0.20),
                soft_col_divider: with_alpha(0xB83D3D, 0.10),
            },
            (NoteTint::Rose, true) => NotePaperPalette {
                swatch_hex: 0xAD606F,
                card_bg: 0x241B1E,
                well_bg: 0x241B1E,
                header_bg: 0x2C2125,
                stripe_bg: 0x281E22,
                table_head_bg: 0x32252A,
                gutter_bg: 0x2A2024,
                accent_strip: Some(0xBD677A),
                border: with_alpha(0xE06C6C, 0.18),
                soft_col_divider: with_alpha(0xE06C6C, 0.10),
            },
        }
    }
}

/// Border colour for capture selection overlays; channels stay in `1..=254` for contrast.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BorderColor {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

/// Screen recording border: calm coral-vermilion matching Studio & floating pill.
pub const BORDER_RECORD: BorderColor = BorderColor {
    r: 232,
    g: 98,
    b: 92,
};

/// Long screenshot border: crisp sky-cobalt so both capture modes stay clearly distinct.
pub const BORDER_LONGSHOT: BorderColor = BorderColor {
    r: 86,
    g: 174,
    b: 238,
};

impl BorderColor {
    /// Resolves a CLI kind string into its deterministic default border colour.
    pub fn for_kind(kind: &str) -> Self {
        match kind {
            "longshot" => BORDER_LONGSHOT,
            _ => BORDER_RECORD,
        }
    }

    /// Resolves the active border colour for capture overlays.
    pub fn for_kind_desktop(kind: &str) -> Self {
        Self::for_kind(kind)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_gtk_light_css_into_matching_palette() {
        // Noctalia Tomorrow Light uses flat `#FFFFFF` window + `#E8E8E8` sidebar + `#4D4D4C` fg;
        // anchoring preserves true card elevation (`bg_surface > bg_canvas > bg_sidebar`) & WCAG contrast.
        let css = r#"
@define-color accent_color #4271ae;
@define-color accent_fg_color #ffffff;
@define-color destructive_bg_color #c82829;
@define-color window_bg_color #ffffff;
@define-color window_fg_color #4d4d4c;
@define-color sidebar_bg_color #e8e8e8;
"#;
        let theme = StudioTheme::from_gtk_css(css).expect("light theme parsed");
        assert!(!theme.is_dark);
        assert_eq!(theme.accent, 0x4271AE);
        assert_eq!(theme.danger, 0xC82829);
        assert_eq!(theme.bg_surface, 0xFFFFFF);
        assert!(theme.bg_surface > theme.bg_canvas);
        assert!(theme.bg_canvas > theme.bg_sidebar);
        for bg in [theme.bg_canvas, theme.bg_surface, theme.bg_sidebar] {
            assert!(contrast_ratio(theme.text_secondary, bg) >= 7.0);
            assert!(contrast_ratio(theme.text_muted, bg) >= 5.0);
        }
    }

    #[test]
    fn parses_gtk_dark_css_with_elevated_surface_contrast() {
        let css = r#"
@define-color accent_color #81a1c1;
@define-color accent_fg_color #2e3440;
@define-color destructive_bg_color #bf616a;
@define-color window_bg_color #2e3440;
@define-color window_fg_color #eceff4;
@define-color sidebar_bg_color #3b4252;
"#;
        let theme = StudioTheme::from_gtk_css(css).expect("dark theme parsed");
        assert!(theme.is_dark);
        assert_eq!(theme.accent, 0x81A1C1);
        assert_eq!(theme.danger, 0xBF616A);
        assert!(theme.bg_surface > theme.bg_canvas);
        assert!(theme.bg_sidebar > theme.bg_canvas);
        for bg in [theme.bg_canvas, theme.bg_surface, theme.bg_sidebar] {
            assert!(contrast_ratio(theme.text_secondary, bg) >= 7.0);
            assert!(contrast_ratio(theme.text_muted, bg) >= 5.0);
        }
    }

    #[test]
    fn default_light_and_dark_themes_enforce_wcag_contrast() {
        for theme in [StudioTheme::default(), StudioTheme::dark_default()] {
            for bg in [theme.bg_canvas, theme.bg_surface, theme.bg_sidebar] {
                assert!(
                    contrast_ratio(theme.text_primary, bg) >= 12.0,
                    "primary text contrast too low"
                );
                assert!(
                    contrast_ratio(theme.text_secondary, bg) >= 7.0,
                    "secondary text contrast too low"
                );
                assert!(
                    contrast_ratio(theme.text_muted, bg) >= 5.0,
                    "muted text contrast too low: {}",
                    contrast_ratio(theme.text_muted, bg)
                );
            }
            assert!(
                contrast_ratio(theme.accent, theme.accent_fg_safe()) >= 4.5,
                "accent foreground contrast too low"
            );
            assert!(
                contrast_ratio(theme.danger, contrast_fg(theme.danger)) >= 4.5,
                "danger foreground contrast too low"
            );
        }
        assert_eq!(contrast_fg(ACCENT_BLUE), 0xFAFAFA);
        assert_eq!(contrast_fg(DARK_ACCENT_BLUE), 0x141619);
        assert_eq!(inner_radius(R_TROUGH, 2.0), px(R_CONTROL));
        assert_eq!(inner_radius(R_CARD, 4.0), px(R_CONTROL));
        assert_eq!(inner_radius(R_CONTROL, 6.0), px(R_BADGE));
    }

    #[test]
    fn parses_gtk_settings_font_size_into_ui_scale_pct() {
        assert_eq!(
            parse_gtk_settings_ui_scale_pct("[Settings]\ngtk-font-name=Maple Mono NF 13\n"),
            Some(124)
        );
        assert_eq!(
            parse_gtk_settings_ui_scale_pct("[Settings]\ngtk-font-name=Cantarell 10\n"),
            Some(100)
        );
        assert_eq!(
            parse_gtk_settings_ui_scale_pct("[Settings]\ngtk-font-name=Inter 24\n"),
            Some(130)
        );
        assert_eq!(
            parse_gtk_settings_ui_scale_pct("[Settings]\ngtk-theme-name=Adwaita\n"),
            None
        );
    }
}
