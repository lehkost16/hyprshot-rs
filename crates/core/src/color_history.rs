//! Persistent MRU color swatch history (`<data_local_dir>/slate/colors.txt`),
//! shared between `slate color` and Studio's Color Palette workspace.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

const MAX_COLORS: usize = 24;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorFormat {
    Hex,
    Rgb,
    Hsl,
}

impl ColorFormat {
    pub fn next(self) -> Self {
        match self {
            Self::Hex => Self::Rgb,
            Self::Rgb => Self::Hsl,
            Self::Hsl => Self::Hex,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Hex => "HEX",
            Self::Rgb => "RGB",
            Self::Hsl => "HSL",
        }
    }
}

pub fn format_color(rgb: [u8; 3], fmt: ColorFormat) -> String {
    match fmt {
        ColorFormat::Hex => format!("#{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2]),
        ColorFormat::Rgb => format!("rgb({}, {}, {})", rgb[0], rgb[1], rgb[2]),
        ColorFormat::Hsl => {
            let r = rgb[0] as f32 / 255.0;
            let g = rgb[1] as f32 / 255.0;
            let b = rgb[2] as f32 / 255.0;
            let max = r.max(g).max(b);
            let min = r.min(g).min(b);
            let l = (max + min) * 0.5;
            let d = max - min;
            let (h, s) = if d <= 1e-6 {
                (0.0, 0.0)
            } else {
                let s = d / (1.0 - (2.0 * l - 1.0).abs());
                let mut h = if (max - r).abs() <= 1e-6 {
                    ((g - b) / d) % 6.0
                } else if (max - g).abs() <= 1e-6 {
                    (b - r) / d + 2.0
                } else {
                    (r - g) / d + 4.0
                };
                h *= 60.0;
                if h < 0.0 {
                    h += 360.0;
                }
                (h, s)
            };
            format!(
                "hsl({}, {}%, {}%)",
                h.round() as i32,
                (s * 100.0).round() as i32,
                (l * 100.0).round() as i32
            )
        }
    }
}

pub fn format_hex(rgb: [u8; 3]) -> String {
    format!("#{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2])
}

pub fn parse_color_string(input: &str) -> Option<[u8; 3]> {
    let trimmed = input.trim();
    if let Some(hex) = trimmed.strip_prefix('#') {
        if hex.len() == 6 {
            let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
            let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
            let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
            return Some([r, g, b]);
        }
        return None;
    }

    let lower = trimmed.to_ascii_lowercase();
    if let Some(inner) = lower.strip_prefix("rgb(").and_then(|s| s.strip_suffix(')')) {
        let parts: Vec<&str> = inner.split(',').map(str::trim).collect();
        if parts.len() == 3 {
            let r = parts[0].parse::<u8>().ok()?;
            let g = parts[1].parse::<u8>().ok()?;
            let b = parts[2].parse::<u8>().ok()?;
            return Some([r, g, b]);
        }
        return None;
    }

    if let Some(inner) = lower.strip_prefix("hsl(").and_then(|s| s.strip_suffix(')')) {
        let parts: Vec<&str> = inner.split(',').map(str::trim).collect();
        if parts.len() == 3 {
            let h = parts[0].parse::<f32>().ok()?;
            let s = parts[1].trim_end_matches('%').parse::<f32>().ok()? / 100.0;
            let l = parts[2].trim_end_matches('%').parse::<f32>().ok()? / 100.0;
            return Some(hsl_to_rgb(h, s.clamp(0.0, 1.0), l.clamp(0.0, 1.0)));
        }
    }

    None
}

fn hsl_to_rgb(h_deg: f32, s: f32, l: f32) -> [u8; 3] {
    if s <= 1e-6 {
        let v = (l * 255.0).round().clamp(0.0, 255.0) as u8;
        return [v, v, v];
    }
    let h = ((h_deg % 360.0) + 360.0) % 360.0 / 60.0;
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - (h % 2.0 - 1.0).abs());
    let m = l - c * 0.5;
    let (r1, g1, b1) = if h < 1.0 {
        (c, x, 0.0)
    } else if h < 2.0 {
        (x, c, 0.0)
    } else if h < 3.0 {
        (0.0, c, x)
    } else if h < 4.0 {
        (0.0, x, c)
    } else if h < 5.0 {
        (x, 0.0, c)
    } else {
        (c, 0.0, x)
    };
    [
        ((r1 + m) * 255.0).round().clamp(0.0, 255.0) as u8,
        ((g1 + m) * 255.0).round().clamp(0.0, 255.0) as u8,
        ((b1 + m) * 255.0).round().clamp(0.0, 255.0) as u8,
    ]
}

fn history_path() -> Option<PathBuf> {
    Some(crate::paths::data_dir()?.join("colors.txt"))
}

pub(crate) fn load_from(path: &Path) -> Vec<[u8; 3]> {
    let Ok(content) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let mut colors = Vec::new();
    for line in content.lines() {
        if let Some(rgb) = parse_color_string(line)
            && !colors.contains(&rgb)
        {
            colors.push(rgb);
            if colors.len() >= MAX_COLORS {
                break;
            }
        }
    }
    colors
}

fn save_to(path: &Path, colors: &[[u8; 3]]) {
    use std::sync::atomic::{AtomicU64, Ordering};
    static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

    let Some(parent) = path.parent() else {
        return;
    };
    if let Err(err) = fs::create_dir_all(parent) {
        eprintln!(
            "slate color_history: failed to create dir {}: {err}",
            parent.display()
        );
        return;
    }
    let body: String = colors
        .iter()
        .take(MAX_COLORS)
        .map(|&rgb| format!("{}\n", format_hex(rgb)))
        .collect();
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = parent.join(format!(".colors.txt.part.{}.{seq}", std::process::id()));
    let res = (|| -> std::io::Result<()> {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(body.as_bytes())?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp, path)
    })();
    if let Err(err) = res {
        let _ = fs::remove_file(&tmp);
        eprintln!(
            "slate color_history: failed to save {}: {err}",
            path.display()
        );
    }
}

#[cfg(test)]
pub(crate) fn record_to(path: &Path, rgb: [u8; 3]) -> Vec<[u8; 3]> {
    let mut colors = load_from(path);
    colors.retain(|c| *c != rgb);
    colors.insert(0, rgb);
    colors.truncate(MAX_COLORS);
    save_to(path, &colors);
    colors
}

pub fn load_history() -> Vec<[u8; 3]> {
    history_path().map(|p| load_from(&p)).unwrap_or_default()
}

pub fn record_color(rgb: [u8; 3]) -> Vec<[u8; 3]> {
    let mut colors = load_history();
    colors.retain(|c| *c != rgb);
    colors.insert(0, rgb);
    colors.truncate(MAX_COLORS);
    if let Some(p) = history_path() {
        save_to(&p, &colors);
    }
    colors
}

pub fn record_color_str(input: &str) {
    if let Some(rgb) = parse_color_string(input) {
        let _ = record_color(rgb);
    }
}

pub fn remove_color(rgb: [u8; 3]) -> Vec<[u8; 3]> {
    let mut colors = load_history();
    colors.retain(|c| *c != rgb);
    if let Some(path) = history_path() {
        save_to(&path, &colors);
    }
    colors
}

pub fn clear_history() {
    if let Some(path) = history_path() {
        let _ = fs::remove_file(path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hex_rgb_and_hsl_formats() {
        assert_eq!(parse_color_string("#2563EB"), Some([37, 99, 235]));
        assert_eq!(parse_color_string("rgb(37, 99, 235)"), Some([37, 99, 235]));
        let hsl_red = parse_color_string("hsl(0, 100%, 50%)").unwrap();
        assert_eq!(hsl_red, [255, 0, 0]);
        assert_eq!(parse_color_string("not a color"), None);
    }

    #[test]
    fn records_mru_deduplicates_and_caps_at_max() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("colors.txt");
        for i in 0..(MAX_COLORS + 4) {
            record_to(&path, [i as u8, 10, 20]);
        }
        let after_cap = load_from(&path);
        assert_eq!(after_cap.len(), MAX_COLORS);
        assert_eq!(after_cap[0], [(MAX_COLORS + 3) as u8, 10, 20]);

        let updated = record_to(&path, [5, 10, 20]);
        assert_eq!(updated.len(), MAX_COLORS);
        assert_eq!(updated[0], [5, 10, 20]);
        assert_eq!(updated.iter().filter(|&&c| c == [5, 10, 20]).count(), 1);
    }
}
