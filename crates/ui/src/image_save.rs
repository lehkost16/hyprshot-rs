use image::RgbaImage;
use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::{CompressionType, FilterType};
use slate_kernels::codec::{encode_png_auto, flatten_rgba_to_rgb_over_white};
use slate_kernels::naming::{NamingInputs, expand_template};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavePreferences {
    pub file_type: String,
    pub jpeg_quality: u8,
    pub png_level: u8,
    pub filename_template: String,
}

impl Default for SavePreferences {
    fn default() -> Self {
        Self {
            file_type: "png".to_string(),
            jpeg_quality: 90,
            png_level: 6,
            filename_template: "%Y-%m-%d-%H%M%S_slate".to_string(),
        }
    }
}

pub fn save_png(bytes: &[u8], directory: &Path) -> io::Result<PathBuf> {
    if directory.as_os_str().is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "configured save directory is empty",
        ));
    }
    fs::create_dir_all(directory)?;

    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    for suffix in 0u64..100_000 {
        let name = if suffix == 0 {
            format!("slate-{timestamp}.png")
        } else {
            format!("slate-{timestamp}-{suffix}.png")
        };
        let path = directory.join(name);
        match write_new_file(&path, bytes) {
            Ok(()) => return Ok(path),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "could not find a unique output filename",
    ))
}

/// Encodes `img` according to user `SavePreferences` (format, compression, and filename template)
/// and writes it atomically without overwriting existing files, returning PNG bytes when format is
/// PNG so callers can populate the clipboard without re-encoding.
pub fn save_image_with_prefs(
    img: &RgbaImage,
    directory: &Path,
    prefs: &SavePreferences,
) -> io::Result<(PathBuf, Option<Vec<u8>>)> {
    if directory.as_os_str().is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "configured save directory is empty",
        ));
    }
    fs::create_dir_all(directory)?;

    let (ext, bytes) = encode_image(img, prefs)?;
    let (year, month, day, hour, minute, second, millis) = local_calendar_now();
    let random_tag = format!(
        "{:06x}",
        (SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .subsec_nanos()
            ^ std::process::id().rotate_left(7))
            & 0xFF_FFFF
    );
    let template = if prefs.filename_template.trim().is_empty() {
        "%Y-%m-%d-%H%M%S_slate"
    } else {
        prefs.filename_template.trim()
    };
    let has_increment = template.contains("%i");

    for attempt in 1u64..100_000 {
        let inputs = NamingInputs {
            year,
            month,
            day,
            hour,
            minute,
            second,
            millis,
            app_name: "",
            window_title: "",
            increment: attempt,
            random: &random_tag,
        };
        let stem = expand_template(template, &inputs);
        let filename = if attempt == 1 || has_increment {
            format!("{stem}.{ext}")
        } else {
            format!("{stem}_{attempt}.{ext}")
        };
        let path = directory.join(filename);
        match write_new_file(&path, &bytes) {
            Ok(()) => {
                let png_bytes = (ext == "png").then_some(bytes);
                return Ok((path, png_bytes));
            }
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err),
        }
    }

    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "failed to find a unique output filename",
    ))
}

pub fn encode_png_fast(img: &RgbaImage, level: u8) -> io::Result<Vec<u8>> {
    let compression = match level {
        0..=3 => CompressionType::Fast,
        4..=6 => CompressionType::Default,
        _ => CompressionType::Best,
    };
    encode_png_auto(
        img.as_raw(),
        img.width(),
        img.height(),
        compression,
        FilterType::Sub,
    )
    .map_err(|e| io::Error::other(e.to_string()))
}

fn encode_image(img: &RgbaImage, prefs: &SavePreferences) -> io::Result<(&'static str, Vec<u8>)> {
    match prefs.file_type.trim().to_ascii_lowercase().as_str() {
        "jpeg" | "jpg" => {
            let rgb = flatten_rgba_to_rgb_over_white(img.as_raw());
            let mut bytes = Vec::new();
            let quality = prefs.jpeg_quality.clamp(1, 100);
            let mut encoder = JpegEncoder::new_with_quality(&mut bytes, quality);
            encoder
                .encode(
                    &rgb,
                    img.width(),
                    img.height(),
                    image::ExtendedColorType::Rgb8,
                )
                .map_err(|e| io::Error::other(e.to_string()))?;
            Ok(("jpg", bytes))
        }
        "ppm" => {
            let rgb = flatten_rgba_to_rgb_over_white(img.as_raw());
            let header = format!("P6\n{} {}\n255\n", img.width(), img.height());
            let mut bytes = Vec::with_capacity(header.len() + rgb.len());
            bytes.extend_from_slice(header.as_bytes());
            bytes.extend_from_slice(&rgb);
            Ok(("ppm", bytes))
        }
        _ => Ok(("png", encode_png_fast(img, prefs.png_level)?)),
    }
}

fn write_new_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?;
    if let Err(error) = file.write_all(bytes) {
        drop(file);
        let _ = fs::remove_file(path);
        return Err(error);
    }
    Ok(())
}

fn local_calendar_now() -> (i32, u32, u32, u32, u32, u32, u32) {
    let dur = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let secs = dur.as_secs() as libc::time_t;
    let millis = dur.subsec_millis();
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    #[cfg(unix)]
    let ok = !unsafe { libc::localtime_r(&secs, &mut tm) }.is_null();
    #[cfg(windows)]
    let ok = {
        let secs64 = secs as i64;
        (unsafe { _localtime64_s(&mut tm, &secs64) }) == 0
    };
    #[cfg(not(any(unix, windows)))]
    let ok = false;
    if !ok {
        return (1970, 1, 1, 0, 0, 0, millis);
    }
    (
        tm.tm_year + 1900,
        (tm.tm_mon + 1) as u32,
        tm.tm_mday as u32,
        tm.tm_hour as u32,
        tm.tm_min as u32,
        tm.tm_sec.clamp(0, 59) as u32,
        millis,
    )
}

#[cfg(windows)]
unsafe extern "C" {
    // MSVC UCRT exposes `_localtime64_s` directly (`localtime_s` is a header-only inline wrapper).
    fn _localtime64_s(tm: *mut libc::tm, time: *const i64) -> libc::c_int;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saves_without_overwriting_existing_output() {
        let directory = tempfile::tempdir().unwrap();
        let output = directory.path().join("nested");
        let first = save_png(b"first", &output).unwrap();
        let second = save_png(b"second", &output).unwrap();
        assert_ne!(first, second);
        assert_eq!(fs::read(first).unwrap(), b"first");
        assert_eq!(fs::read(second).unwrap(), b"second");
    }

    #[test]
    fn rejects_invalid_destination() {
        assert!(save_png(b"png", Path::new("")).is_err());
        let file = tempfile::NamedTempFile::new().unwrap();
        assert!(save_png(b"png", file.path()).is_err());
    }

    #[test]
    fn save_with_prefs_honors_format_template_and_dedup() {
        let dir = tempfile::tempdir().unwrap();
        let img = RgbaImage::from_pixel(120, 80, image::Rgba([20, 120, 220, 255]));
        let prefs = SavePreferences {
            file_type: "jpeg".into(),
            jpeg_quality: 85,
            png_level: 6,
            filename_template: "shot_fixed".into(),
        };
        let (p1, png1) = save_image_with_prefs(&img, dir.path(), &prefs).unwrap();
        let (p2, _) = save_image_with_prefs(&img, dir.path(), &prefs).unwrap();
        assert!(png1.is_none());
        assert_eq!(p1.file_name().unwrap(), "shot_fixed.jpg");
        assert_eq!(p2.file_name().unwrap(), "shot_fixed_2.jpg");
        let decoded = image::open(&p1).unwrap();
        assert_eq!(decoded.width(), 120);
        assert_eq!(decoded.height(), 80);
    }

    #[test]
    fn jpeg_flattens_transparency_over_white_and_opaque_png_drops_alpha() {
        let transparent = RgbaImage::from_pixel(4, 4, image::Rgba([0, 0, 0, 0]));
        let jpeg_prefs = SavePreferences {
            file_type: "jpeg".into(),
            jpeg_quality: 95,
            ..SavePreferences::default()
        };
        let (_, jpeg_bytes) = encode_image(&transparent, &jpeg_prefs).unwrap();
        let decoded = image::load_from_memory(&jpeg_bytes).unwrap().to_rgb8();
        assert!(decoded.get_pixel(0, 0)[0] >= 250);

        let opaque = RgbaImage::from_pixel(4, 4, image::Rgba([10, 20, 30, 255]));
        let png_bytes = encode_png_fast(&opaque, 1).unwrap();
        // PNG IHDR color type 2 = RGB8 (no alpha channel).
        assert_eq!(png_bytes[25], 2);
    }
}
