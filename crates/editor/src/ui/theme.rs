use gpui::{Background, BoxShadow, Hsla, Pixels, Rems, Rgba, hsla, point, px, rems, rgb, rgba};
use std::collections::HashMap;
#[cfg(target_os = "linux")]
use std::fs;
#[cfg(target_os = "linux")]
use std::path::PathBuf;

// Xuan-paper & Song porcelain neutral tokens paired with calm mineral-ink accents.
pub const BG_CANVAS: u32 = 0xF7F6F2;
pub const BG_SIDEBAR: u32 = 0xF1EFEA;
pub const BG_SURFACE: u32 = 0xFFFFFF;
pub const BG_FLOAT: u32 = 0xFFFFFF;
pub const BG_SURFACE_ELEVATED: u32 = 0xEFECE6;
pub const BG_SURFACE_HOVER: u32 = 0xE6E3DC;
pub const BG_INPUT: u32 = 0xEBE9E2;
pub const BG_MAT: u32 = 0xECE8DF;

pub const BORDER_SUBTLE: u32 = 0xE4E2DC;
pub const BORDER_DEFAULT: u32 = 0xD5D2CA;
pub const BORDER_STRONG: u32 = 0xBBB8AE;
pub const BORDER_FLOAT: u32 = 0xD3D0C8;

pub const TEXT_PRIMARY: u32 = 0x18191C;
pub const TEXT_SECONDARY: u32 = 0x4E5056;
pub const TEXT_MUTED: u32 = 0x76787E;
pub const ICON_DISABLED: u32 = 0x9CA3AFAA;

pub const ACCENT_BLUE: u32 = 0x1D63B8;
pub const ACCENT_BLUE_BG: u32 = 0xECF2FA;
pub const ACCENT_BLUE_BORDER: u32 = 0xBED3EE;

pub const ACCENT_TEAL: u32 = 0x168A7B;
pub const ACCENT_TEAL_BG: u32 = 0xE9F6F3;

pub const ACCENT_ROSE: u32 = 0xC94A4A;
pub const ACCENT_ROSE_BG: u32 = 0xFCF0F0;
pub const ACCENT_ROSE_BORDER: u32 = 0xF2C6C6;

pub const ACCENT_EMERALD: u32 = 0x2A8C64;
pub const ACCENT_EMERALD_BG: u32 = 0xECF7F2;
pub const ACCENT_EMERALD_BORDER: u32 = 0xB8E0CE;

/// Desktop-adaptive palette loaded from GTK CSS (`noctalia.css` / `gtk.css`) with
/// automatic light/dark luminance derivation so Studio and OCR windows match
/// system light/dark themes cleanly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StudioTheme {
    pub is_dark: bool,
    pub source_label: String,
    pub bg_canvas: u32,
    pub bg_sidebar: u32,
    pub bg_surface: u32,
    pub bg_surface_elevated: u32,
    pub bg_surface_hover: u32,
    pub bg_input: u32,
    pub bg_mat: u32,
    pub border_subtle: u32,
    pub border_default: u32,
    pub border_strong: u32,
    pub text_primary: u32,
    pub text_secondary: u32,
    pub text_muted: u32,
    pub accent: u32,
    pub accent_fg: u32,
    pub accent_bg: u32,
    pub accent_border: u32,
    pub accent_hover_bg: u32,
    pub danger: u32,
    pub danger_bg: u32,
    pub danger_border: u32,
    pub success: u32,
    pub success_bg: u32,
    pub success_border: u32,
    pub teal: u32,
    pub teal_bg: u32,
    pub teal_border: u32,
    pub violet: u32,
    pub violet_bg: u32,
    pub violet_border: u32,
    pub amber: u32,
    pub amber_bg: u32,
    pub amber_border: u32,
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
            0xFAFAFA,
            ACCENT_ROSE,
            "宣纸浅色".to_string(),
        )
    }
}

impl StudioTheme {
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
                    0x1E1E1E,
                    0x262626,
                    0xF5F5F7,
                    0x0A84FF,
                    0xFFFFFF,
                    ACCENT_ROSE,
                    "macOS 深色".to_string(),
                )
            } else {
                Self::light_preset(
                    BG_CANVAS,
                    BG_SIDEBAR,
                    TEXT_PRIMARY,
                    ACCENT_BLUE,
                    0xFAFAFA,
                    ACCENT_ROSE,
                    "macOS 浅色".to_string(),
                )
            }
        }
        #[cfg(target_os = "windows")]
        {
            if windows_apps_use_dark_theme() {
                Self::dark_preset(
                    0x1E1E1E,
                    0x262626,
                    0xF5F5F7,
                    0x2563EB,
                    0xFFFFFF,
                    ACCENT_ROSE,
                    "Windows 深色".to_string(),
                )
            } else {
                Self::light_preset(
                    BG_CANVAS,
                    BG_SIDEBAR,
                    TEXT_PRIMARY,
                    ACCENT_BLUE,
                    0xFAFAFA,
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

    /// Converts a base 16px-rem font size into `Rems` so `window.set_rem_size` scales text cleanly.
    pub fn fs(&self, base_px: f32) -> Rems {
        rems(base_px / 16.0)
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
        let sidebar_bg = *colors
            .get("sidebar_bg_color")
            .or_else(|| colors.get("card_bg_color"))
            .unwrap_or(&window_bg);
        let accent = *colors.get("accent_color")?;
        let accent_fg = *colors.get("accent_fg_color").unwrap_or(&0xFAFAFA);
        let danger = *colors
            .get("destructive_bg_color")
            .or_else(|| colors.get("error_bg_color"))
            .unwrap_or(&ACCENT_ROSE);

        let is_dark = relative_luma(window_bg) < 0.45;
        let label = if is_dark {
            format!("深色主题 · #{accent:06X}")
        } else {
            format!("浅色主题 · #{accent:06X}")
        };

        Some(if is_dark {
            Self::dark_preset(
                window_bg, sidebar_bg, window_fg, accent, accent_fg, danger, label,
            )
        } else {
            Self::light_preset(
                window_bg, sidebar_bg, window_fg, accent, accent_fg, danger, label,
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
        let surface = if relative_luma(canvas) < 0.96 {
            mix_rgb(canvas, 0xFFFFFF, 0.72)
        } else {
            0xFFFFFF
        };
        let success = ACCENT_EMERALD;
        let teal = ACCENT_TEAL;
        let violet = 0xA626A4;
        let amber = 0xC18401;

        Self {
            is_dark: false,
            source_label,
            bg_canvas: canvas,
            bg_sidebar: sidebar,
            bg_surface: surface,
            bg_surface_elevated: mix_rgb(canvas, text_primary, 0.03),
            bg_surface_hover: mix_rgb(canvas, text_primary, 0.08),
            bg_input: mix_rgb(canvas, text_primary, 0.055),
            bg_mat: mix_rgb(canvas, text_primary, 0.045),
            border_subtle: mix_rgb(canvas, text_primary, 0.09),
            border_default: mix_rgb(canvas, text_primary, 0.16),
            border_strong: mix_rgb(canvas, text_primary, 0.28),
            text_primary,
            text_secondary: mix_rgb(text_primary, canvas, 0.24),
            text_muted: mix_rgb(text_primary, canvas, 0.48),
            accent,
            accent_fg,
            accent_bg: mix_rgb(surface, accent, 0.09),
            accent_border: mix_rgb(surface, accent, 0.30),
            accent_hover_bg: mix_rgb(surface, accent, 0.16),
            danger,
            danger_bg: mix_rgb(surface, danger, 0.09),
            danger_border: mix_rgb(surface, danger, 0.30),
            success,
            success_bg: mix_rgb(surface, success, 0.10),
            success_border: mix_rgb(surface, success, 0.30),
            teal,
            teal_bg: mix_rgb(surface, teal, 0.10),
            teal_border: mix_rgb(surface, teal, 0.30),
            violet,
            violet_bg: mix_rgb(surface, violet, 0.09),
            violet_border: mix_rgb(surface, violet, 0.28),
            amber,
            amber_bg: mix_rgb(surface, amber, 0.10),
            amber_border: mix_rgb(surface, amber, 0.30),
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
        let surface = mix_rgb(canvas, 0xFFFFFF, 0.06);
        let success = 0x98C379;
        let teal = 0x56B6C2;
        let violet = 0xC678DD;
        let amber = 0xE5C07B;

        Self {
            is_dark: true,
            source_label,
            bg_canvas: canvas,
            bg_sidebar: sidebar,
            bg_surface: surface,
            bg_surface_elevated: mix_rgb(canvas, 0xFFFFFF, 0.10),
            bg_surface_hover: mix_rgb(canvas, 0xFFFFFF, 0.13),
            bg_input: mix_rgb(canvas, 0x000000, 0.22),
            bg_mat: mix_rgb(canvas, 0x000000, 0.28),
            border_subtle: mix_rgb(canvas, 0xFFFFFF, 0.10),
            border_default: mix_rgb(canvas, 0xFFFFFF, 0.18),
            border_strong: mix_rgb(canvas, 0xFFFFFF, 0.32),
            text_primary,
            text_secondary: mix_rgb(text_primary, canvas, 0.22),
            text_muted: mix_rgb(text_primary, canvas, 0.45),
            accent,
            accent_fg,
            accent_bg: mix_rgb(surface, accent, 0.16),
            accent_border: mix_rgb(surface, accent, 0.42),
            accent_hover_bg: mix_rgb(surface, accent, 0.24),
            danger,
            danger_bg: mix_rgb(surface, danger, 0.16),
            danger_border: mix_rgb(surface, danger, 0.42),
            success,
            success_bg: mix_rgb(surface, success, 0.15),
            success_border: mix_rgb(surface, success, 0.40),
            teal,
            teal_bg: mix_rgb(surface, teal, 0.15),
            teal_border: mix_rgb(surface, teal, 0.40),
            violet,
            violet_bg: mix_rgb(surface, violet, 0.15),
            violet_border: mix_rgb(surface, violet, 0.40),
            amber,
            amber_bg: mix_rgb(surface, amber, 0.15),
            amber_border: mix_rgb(surface, amber, 0.40),
            ui_scale_pct: 100,
        }
    }

    pub fn hairline(&self) -> Hsla {
        if self.is_dark {
            hsla(0.0, 0.0, 1.0, 0.08)
        } else {
            hsla(0.0, 0.0, 0.0, 0.08)
        }
    }

    pub fn hairline_strong(&self) -> Hsla {
        if self.is_dark {
            hsla(0.0, 0.0, 1.0, 0.14)
        } else {
            hsla(0.0, 0.0, 0.0, 0.13)
        }
    }

    pub fn ctl_fill(&self) -> Hsla {
        if self.is_dark {
            hsla(0.0, 0.0, 1.0, 0.06)
        } else {
            hsla(0.0, 0.0, 0.0, 0.045)
        }
    }

    pub fn ctl_hover(&self) -> Hsla {
        if self.is_dark {
            hsla(0.0, 0.0, 1.0, 0.10)
        } else {
            hsla(0.0, 0.0, 0.0, 0.075)
        }
    }

    pub fn ctl_active(&self) -> Hsla {
        if self.is_dark {
            hsla(0.0, 0.0, 1.0, 0.15)
        } else {
            hsla(0.0, 0.0, 0.0, 0.12)
        }
    }

    pub fn nav_selected_bg(&self) -> Hsla {
        with_alpha(self.accent, if self.is_dark { 0.22 } else { 0.12 })
    }

    pub fn segmented_pill_bg(&self) -> Hsla {
        if self.is_dark {
            hsla(0.0, 0.0, 1.0, 0.15)
        } else {
            Hsla::from(rgb(0xFFFFFF))
        }
    }

    pub fn toggle_off_track(&self) -> Hsla {
        if self.is_dark {
            hsla(0.0, 0.0, 1.0, 0.18)
        } else {
            hsla(0.0, 0.0, 0.0, 0.14)
        }
    }

    pub fn thumb_well(&self) -> Hsla {
        if self.is_dark {
            hsla(240.0 / 360.0, 0.06, 0.15, 1.0)
        } else {
            hsla(40.0 / 360.0, 0.12, 0.93, 1.0)
        }
    }

    pub fn float_surface(&self) -> Hsla {
        if self.is_dark {
            Hsla::from(rgba(0x1A1B20F5))
        } else {
            Hsla::from(rgba(0xFFFFFFF7))
        }
    }

    pub fn float_border(&self) -> Hsla {
        if self.is_dark {
            hsla(0.0, 0.0, 1.0, 0.14)
        } else {
            hsla(0.0, 0.0, 0.0, 0.12)
        }
    }

    pub fn capsule_fill(&self) -> Hsla {
        if self.is_dark {
            hsla(0.0, 0.0, 0.10, 0.82)
        } else {
            hsla(0.0, 0.0, 1.0, 0.88)
        }
    }

    /// Crisp solid primary action fill (no surface gradient).
    pub fn primary_pill_bg(&self) -> Background {
        Background::from(rgb(self.accent))
    }

    pub fn primary_pill_hover_bg(&self) -> Background {
        Background::from(rgb(mix_rgb(self.accent, 0x000000, 0.10)))
    }

    /// Light theme gets small soft neutral shadow; dark theme derives depth from surface steps + hairlines.
    pub fn card_shadows(&self) -> Vec<BoxShadow> {
        if self.is_dark {
            Vec::new()
        } else {
            vec![
                BoxShadow {
                    color: hsla(0.0, 0.0, 0.0, 0.045),
                    offset: point(px(0.0), px(1.0)),
                    blur_radius: px(2.0),
                    spread_radius: px(0.0),
                },
                BoxShadow {
                    color: hsla(0.0, 0.0, 0.0, 0.03),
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
                color: hsla(0.0, 0.0, 0.0, 0.08),
                offset: point(px(0.0), px(1.0)),
                blur_radius: px(2.0),
                spread_radius: px(0.0),
            }]
        }
    }

    pub fn float_shadows(&self) -> Vec<BoxShadow> {
        let contact = if self.is_dark { 0.36 } else { 0.08 };
        let ambient = if self.is_dark { 0.42 } else { 0.12 };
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
                color: hsla(0.0, 0.0, 0.0, 0.10),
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

pub fn card_shadow() -> Vec<BoxShadow> {
    vec![BoxShadow {
        color: hsla(0.61, 0.30, 0.12, 0.05),
        offset: point(px(0.0), px(1.0)),
        blur_radius: px(3.0),
        spread_radius: px(0.0),
    }]
}

// Layered soft shadow lifts white floating bars off both light and dark screens without harsh outlines.
pub fn float_shadows() -> Vec<BoxShadow> {
    vec![
        BoxShadow {
            color: hsla(0.61, 0.35, 0.10, 0.10),
            offset: point(px(0.0), px(2.0)),
            blur_radius: px(6.0),
            spread_radius: px(0.0),
        },
        BoxShadow {
            color: hsla(0.61, 0.35, 0.10, 0.16),
            offset: point(px(0.0), px(10.0)),
            blur_radius: px(24.0),
            spread_radius: px(-2.0),
        },
    ]
}

pub fn color_alpha(hex_rgba: u32) -> Rgba {
    rgba(hex_rgba)
}

pub fn rgba_u8(c: [u8; 4]) -> Rgba {
    rgba(((c[0] as u32) << 24) | ((c[1] as u32) << 16) | ((c[2] as u32) << 8) | (c[3] as u32))
}

/// Border colour for capture selection overlays; channels stay in `1..=254` for contrast.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BorderColor {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

/// Screen recording border: soft rose matching Studio & floating pill.
pub const BORDER_RECORD: BorderColor = BorderColor {
    r: 228,
    g: 86,
    b: 73,
};

/// Long screenshot border: cyan-teal so both capture modes stay clearly distinct.
pub const BORDER_LONGSHOT: BorderColor = BorderColor {
    r: 16,
    g: 136,
    b: 188,
};

impl BorderColor {
    /// Resolves a CLI kind string into its deterministic default border colour.
    pub fn for_kind(kind: &str) -> Self {
        match kind {
            "longshot" => BORDER_LONGSHOT,
            _ => BORDER_RECORD,
        }
    }

    /// Resolves the active border colour from the detected desktop theme.
    pub fn for_kind_desktop(kind: &str) -> Self {
        let fallback = Self::for_kind(kind);
        let theme = StudioTheme::detect();
        if !theme.is_dark && theme.accent == ACCENT_BLUE {
            return fallback;
        }
        let hex = match kind {
            "longshot" => theme.teal,
            _ => theme.danger,
        };
        Self {
            r: (((hex >> 16) & 0xFF) as u8).clamp(1, 254),
            g: (((hex >> 8) & 0xFF) as u8).clamp(1, 254),
            b: ((hex & 0xFF) as u8).clamp(1, 254),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_gtk_light_css_into_matching_palette() {
        let css = r#"
@define-color accent_color #4078f2;
@define-color accent_fg_color #fafafa;
@define-color destructive_bg_color #e45649;
@define-color window_bg_color #fafafa;
@define-color window_fg_color #383a42;
@define-color sidebar_bg_color #f0f0f0;
"#;
        let theme = StudioTheme::from_gtk_css(css).expect("light theme parsed");
        assert!(!theme.is_dark);
        assert_eq!(theme.bg_canvas, 0xFAFAFA);
        assert_eq!(theme.bg_sidebar, 0xF0F0F0);
        assert_eq!(theme.text_primary, 0x383A42);
        assert_eq!(theme.accent, 0x4078F2);
        assert_eq!(theme.danger, 0xE45649);
        assert!(theme.bg_surface > theme.bg_canvas);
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
        assert_eq!(theme.bg_canvas, 0x2E3440);
        assert_eq!(theme.bg_sidebar, 0x3B4252);
        assert_eq!(theme.text_primary, 0xECEFF4);
        assert_eq!(theme.accent, 0x81A1C1);
        assert_ne!(theme.bg_surface, theme.bg_canvas);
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
