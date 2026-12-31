use crate::annotations::{Annotation, AnnotationHandle, ArrowStyle, curved_arrow_control};
use cosmic_text::{
    Attrs, AttrsList, Fallback, Family, FontSystem, LayoutLine, PlatformFallback, ShapeBuffer,
    ShapeLine, Shaping, SwashCache, SwashContent, SwashImage, Wrap, fontdb,
};
use image::{AnimationDecoder, Delay, RgbaImage};
use std::fs::File;
use std::io::{BufRead, BufReader, Cursor, Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use tiny_skia::*;
use unicode_script::Script;

// Secondary fallback stack matching GPUI when Fontconfig returns no usable system family.
const GPUI_SYSTEM_FONT_STACK: &[&str] = &[
    "IBM Plex Sans",
    ".ZedMono",
    ".ZedSans",
    "Helvetica",
    "Segoe UI",
    "Ubuntu",
    "Adwaita Sans",
    "Cantarell",
    "Noto Sans",
    "DejaVu Sans",
    "Arial",
];

struct SystemFontconfig {
    primary: Option<&'static str>,
    mono_primary: Option<&'static str>,
    serif_primary: Option<&'static str>,
    common: &'static [&'static str],
    han: &'static [&'static str],
    font_files: Vec<PathBuf>,
}

#[derive(Clone, Copy)]
struct SystemFontconfigFallback(&'static SystemFontconfig);

impl Fallback for SystemFontconfigFallback {
    fn common_fallback(&self) -> &[&'static str] {
        self.0.common
    }

    fn forbidden_fallback(&self) -> &[&'static str] {
        PlatformFallback.forbidden_fallback()
    }

    fn script_fallback(&self, script: Script, locale: &str) -> &[&'static str] {
        match script {
            Script::Han | Script::Bopomofo => self.0.han,
            _ => PlatformFallback.script_fallback(script, locale),
        }
    }
}

#[cfg(target_os = "linux")]
fn query_fc_entries(pattern: &str, max: usize) -> Vec<(String, PathBuf)> {
    let Ok(output) = std::process::Command::new("fc-match")
        .args(["-s", "--format=%{family[0]}\t%{file}\n", pattern])
        .output()
    else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }
    let Ok(stdout) = String::from_utf8(output.stdout) else {
        return Vec::new();
    };
    let mut entries = Vec::new();
    for line in stdout.lines() {
        let Some((family_raw, file_raw)) = line.split_once('\t') else {
            continue;
        };
        let family = family_raw.trim();
        let file = file_raw.trim();
        if family.is_empty() || file.is_empty() {
            continue;
        }
        let path = PathBuf::from(file);
        if !entries
            .iter()
            .any(|(f, p): &(String, PathBuf)| f == family && p == &path)
        {
            entries.push((family.to_string(), path));
            if entries.len() >= max {
                break;
            }
        }
    }
    entries
}

#[cfg(all(test, target_os = "linux"))]
fn query_fc_families(pattern: &str, max: usize) -> Vec<String> {
    let mut families = Vec::new();
    for (family, _) in query_fc_entries(pattern, max * 2) {
        if !families.contains(&family) {
            families.push(family);
            if families.len() >= max {
                break;
            }
        }
    }
    families
}

#[cfg(target_os = "linux")]
fn collect_unique_families_and_paths(
    entries: Vec<(String, PathBuf)>,
    font_files: &mut Vec<PathBuf>,
) -> Vec<String> {
    let mut families = Vec::new();
    for (family, path) in entries {
        if !families.contains(&family) {
            families.push(family);
        }
        if !font_files.contains(&path) {
            font_files.push(path);
        }
    }
    families
}

fn leak_family_list(mut dynamic: Vec<String>, tail: &[&'static str]) -> &'static [&'static str] {
    let mut out: Vec<&'static str> = Vec::with_capacity(dynamic.len() + tail.len());
    for name in dynamic.drain(..) {
        out.push(Box::leak(name.into_boxed_str()));
    }
    for &fallback in tail {
        if !out.contains(&fallback) {
            out.push(fallback);
        }
    }
    Box::leak(out.into_boxed_slice())
}

#[cfg(target_os = "linux")]
fn han_lang_for_locale(locale: &str) -> &'static str {
    let lower = locale.to_ascii_lowercase();
    if lower.starts_with("ja") {
        "ja"
    } else if lower.starts_with("ko") {
        "ko"
    } else if lower.starts_with("zh-tw") || lower.starts_with("zh_tw") {
        "zh-tw"
    } else if lower.starts_with("zh-hk") || lower.starts_with("zh_hk") {
        "zh-hk"
    } else {
        "zh-cn"
    }
}

fn system_fontconfig(locale: &str) -> &'static SystemFontconfig {
    static SYSTEM_FC: OnceLock<SystemFontconfig> = OnceLock::new();
    SYSTEM_FC.get_or_init(|| {
        #[cfg(target_os = "linux")]
        {
            let mut font_files = Vec::new();
            let sans = collect_unique_families_and_paths(
                query_fc_entries("sans-serif", 8),
                &mut font_files,
            );
            let common = leak_family_list(sans, PlatformFallback.common_fallback());
            let primary = common.first().copied();

            let _ = collect_unique_families_and_paths(
                query_fc_entries("sans-serif:weight=bold", 2),
                &mut font_files,
            );
            let mono_primary = collect_unique_families_and_paths(
                query_fc_entries("monospace", 2),
                &mut font_files,
            )
            .into_iter()
            .next()
            .map(|name| &*Box::leak(name.into_boxed_str()));
            let serif_primary =
                collect_unique_families_and_paths(query_fc_entries("serif", 2), &mut font_files)
                    .into_iter()
                    .next()
                    .map(|name| &*Box::leak(name.into_boxed_str()));

            let han_query = format!("sans-serif:lang={}", han_lang_for_locale(locale));
            let han_dynamic =
                collect_unique_families_and_paths(query_fc_entries(&han_query, 6), &mut font_files);
            let han = leak_family_list(
                han_dynamic,
                PlatformFallback.script_fallback(Script::Han, locale),
            );

            let _ =
                collect_unique_families_and_paths(query_fc_entries("emoji", 2), &mut font_files);

            SystemFontconfig {
                primary,
                mono_primary,
                serif_primary,
                common,
                han,
                font_files,
            }
        }
        #[cfg(target_os = "macos")]
        {
            let primary = Some("Helvetica Neue");
            let common = leak_family_list(
                vec!["Helvetica Neue".into(), "PingFang SC".into()],
                PlatformFallback.common_fallback(),
            );
            let han = leak_family_list(
                vec!["PingFang SC".into(), "Hiragino Sans GB".into()],
                PlatformFallback.script_fallback(Script::Han, locale),
            );
            SystemFontconfig {
                primary,
                mono_primary: None,
                serif_primary: None,
                common,
                han,
                font_files: Vec::new(),
            }
        }
        #[cfg(target_os = "windows")]
        {
            let primary = Some("Segoe UI");
            let common = leak_family_list(
                vec![
                    "Segoe UI".into(),
                    "Microsoft YaHei UI".into(),
                    "Microsoft YaHei".into(),
                ],
                PlatformFallback.common_fallback(),
            );
            let han = leak_family_list(
                vec![
                    "Microsoft YaHei UI".into(),
                    "Microsoft YaHei".into(),
                    "SimHei".into(),
                ],
                PlatformFallback.script_fallback(Script::Han, locale),
            );
            SystemFontconfig {
                primary,
                mono_primary: None,
                serif_primary: None,
                common,
                han,
                font_files: Vec::new(),
            }
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
        {
            SystemFontconfig {
                primary: None,
                mono_primary: None,
                serif_primary: None,
                common: PlatformFallback.common_fallback(),
                han: PlatformFallback.script_fallback(Script::Han, locale),
                font_files: Vec::new(),
            }
        }
    })
}

struct TextRenderer {
    font_system: FontSystem,
    swash_cache: SwashCache,
    scratch: ShapeBuffer,
    default_family: Option<String>,
}

impl TextRenderer {
    fn new() -> Self {
        let mut db = fontdb::Database::new();
        let locale = std::env::var("LC_ALL")
            .or_else(|_| std::env::var("LC_MESSAGES"))
            .or_else(|_| std::env::var("LANG"))
            .unwrap_or_else(|_| "en-US".to_string());
        let fc = system_fontconfig(&locale);
        for path in &fc.font_files {
            let _ = db.load_font_file(path);
        }
        if db.is_empty() {
            db.load_system_fonts();
        }
        if let Some(mono) = fc.mono_primary {
            db.set_monospace_family(mono);
        }
        if let Some(primary) = fc.primary {
            db.set_sans_serif_family(primary);
        }
        if let Some(serif) = fc.serif_primary {
            db.set_serif_family(serif);
        }
        let mut font_system = FontSystem::new_with_locale_and_db_and_fallback(
            locale,
            db,
            SystemFontconfigFallback(fc),
        );
        let default_family = resolve_system_default_family(&mut font_system, fc.primary);
        Self {
            font_system,
            swash_cache: SwashCache::new(),
            scratch: ShapeBuffer::default(),
            default_family,
        }
    }

    fn default_attrs(&self) -> Attrs<'_> {
        let mut attrs = Attrs::new();
        if let Some(family) = self.default_family.as_deref() {
            attrs = attrs.family(Family::Name(family));
        } else {
            attrs = attrs.family(Family::SansSerif);
        }
        attrs
    }

    fn shape_line(&mut self, text: &str, size: f32) -> Option<LayoutLine> {
        let attrs = self.default_attrs();
        let attrs_list = AttrsList::new(&attrs);
        let line = ShapeLine::new(
            &mut self.font_system,
            text,
            &attrs_list,
            Shaping::Advanced,
            4,
        );
        let mut layout_lines = Vec::with_capacity(1);
        line.layout_to_buffer(
            &mut self.scratch,
            size,
            None,
            Wrap::None,
            None,
            &mut layout_lines,
            None,
        );
        layout_lines.into_iter().next()
    }
}

fn find_usable_family(font_system: &mut FontSystem, candidate: &str) -> Option<String> {
    let matching_ids: Vec<_> = font_system
        .db()
        .faces()
        .filter(|face| face.families.iter().any(|(fam, _)| fam == candidate))
        .map(|face| face.id)
        .collect();
    for id in matching_ids {
        if let Some(font) = font_system.get_font(id)
            && font.as_swash().charmap().map('m') != 0
        {
            return font_system
                .db()
                .face(id)
                .and_then(|face| face.families.first().map(|(fam, _)| fam.clone()))
                .or_else(|| Some(candidate.to_string()));
        }
    }
    None
}

fn resolve_system_default_family(
    font_system: &mut FontSystem,
    fc_primary: Option<&str>,
) -> Option<String> {
    if let Some(primary) = fc_primary
        && let Some(resolved) = find_usable_family(font_system, primary)
    {
        return Some(resolved);
    }
    for &candidate in GPUI_SYSTEM_FONT_STACK {
        if let Some(resolved) = find_usable_family(font_system, candidate) {
            return Some(resolved);
        }
    }
    None
}

fn text_renderer() -> &'static Mutex<TextRenderer> {
    static TEXT_RENDERER: OnceLock<Mutex<TextRenderer>> = OnceLock::new();
    TEXT_RENDERER.get_or_init(|| Mutex::new(TextRenderer::new()))
}

/// Pre-warms cosmic-text's font database off the UI thread so the first badge or text
/// annotation shapes and rasterizes with zero frame hitch.
pub fn prewarm_fonts() {
    static PREWARMED: OnceLock<()> = OnceLock::new();
    PREWARMED.get_or_init(|| {
        let _ = std::thread::Builder::new()
            .name("slate-font-prewarm".into())
            .spawn(|| {
                let _ = text_renderer();
            });
    });
}

pub fn fast_copy_rgba_to_pixmap(base: &RgbaImage, pixmap: &mut Pixmap) {
    let src = base.as_raw();
    let dst = pixmap.data_mut();
    for (s, d) in src
        .as_chunks::<4>()
        .0
        .iter()
        .zip(dst.as_chunks_mut::<4>().0.iter_mut())
    {
        let a = s[3];
        if a == 255 {
            d.copy_from_slice(s);
        } else if a == 0 {
            d[0] = 0;
            d[1] = 0;
            d[2] = 0;
            d[3] = 0;
        } else {
            let alpha = a as u32;
            d[0] = ((s[0] as u32 * alpha) / 255) as u8;
            d[1] = ((s[1] as u32 * alpha) / 255) as u8;
            d[2] = ((s[2] as u32 * alpha) / 255) as u8;
            d[3] = a;
        }
    }
}

pub fn pixmap_to_rgba_image(pixmap: &Pixmap) -> RgbaImage {
    let width = pixmap.width();
    let height = pixmap.height();
    let mut output = RgbaImage::new(width, height);
    for (src_chunk, dst_chunk) in pixmap
        .data()
        .as_chunks::<4>()
        .0
        .iter()
        .zip(output.as_chunks_mut::<4>().0.iter_mut())
    {
        let a = src_chunk[3];
        if a == 0 {
            dst_chunk[0] = 0;
            dst_chunk[1] = 0;
            dst_chunk[2] = 0;
            dst_chunk[3] = 0;
        } else if a == 255 {
            dst_chunk.copy_from_slice(src_chunk);
        } else {
            let inv_alpha = 255.0 / a as f32;
            dst_chunk[0] = ((src_chunk[0] as f32 * inv_alpha).min(255.0)).round() as u8;
            dst_chunk[1] = ((src_chunk[1] as f32 * inv_alpha).min(255.0)).round() as u8;
            dst_chunk[2] = ((src_chunk[2] as f32 * inv_alpha).min(255.0)).round() as u8;
            dst_chunk[3] = a;
        }
    }
    output
}

pub fn pixmap_to_render_image(mut pixmap: Pixmap) -> Arc<gpui::RenderImage> {
    let width = pixmap.width();
    let height = pixmap.height();
    for chunk in pixmap.data_mut().as_chunks_mut::<4>().0 {
        chunk.swap(0, 2);
    }
    let img = RgbaImage::from_raw(width, height, pixmap.take()).unwrap();
    let frame = image::Frame::new(img);
    Arc::new(gpui::RenderImage::new(vec![frame]))
}

const MAX_ANIMATED_GIF_BYTES: usize = 128 * 1024 * 1024;
const MAX_ANIMATED_GIF_FRAMES: usize = 360;

/// Returns whether raw image bytes start with a GIF87a/GIF89a header.
pub fn is_gif_magic(bytes: &[u8]) -> bool {
    bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a")
}

/// Converts an unpremultiplied `RgbaImage` directly into a premultiplied-BGRA
/// `image::Frame` in one pass for GPUI GPU upload.
fn rgba_to_premultiplied_bgra_frame(base: &RgbaImage, delay: Delay) -> image::Frame {
    let width = base.width();
    let height = base.height();
    let src = base.as_raw();
    let mut bgra = vec![0u8; src.len()];
    for (s, d) in src
        .as_chunks::<4>()
        .0
        .iter()
        .zip(bgra.as_chunks_mut::<4>().0.iter_mut())
    {
        let a = s[3];
        if a == 255 {
            d[0] = s[2];
            d[1] = s[1];
            d[2] = s[0];
            d[3] = 255;
        } else if a == 0 {
            d.fill(0);
        } else {
            let alpha = a as u32;
            d[0] = ((s[2] as u32 * alpha) / 255) as u8;
            d[1] = ((s[1] as u32 * alpha) / 255) as u8;
            d[2] = ((s[0] as u32 * alpha) / 255) as u8;
            d[3] = a;
        }
    }
    let img = RgbaImage::from_raw(width, height, bgra).expect("RGBA->BGRA buffer size mismatch");
    image::Frame::from_parts(img, 0, 0, delay)
}

fn normalize_gif_delay(delay: Delay) -> Delay {
    let dur = std::time::Duration::from(delay);
    if dur < std::time::Duration::from_millis(20) {
        Delay::from_numer_denom_ms(100, 1)
    } else {
        delay
    }
}

fn decode_animated_gif_from_reader<R: BufRead + Seek>(
    reader: R,
    max_dim: Option<(u32, u32)>,
) -> Option<Arc<gpui::RenderImage>> {
    let decoder = image::codecs::gif::GifDecoder::new(reader).ok()?;
    let mut frames_out = Vec::<image::Frame>::new();
    let mut total_bytes: usize = 0;

    for frame_res in decoder.into_frames() {
        let Ok(frame) = frame_res else {
            break;
        };
        let delay = normalize_gif_delay(frame.delay());
        let mut rgba = frame.into_buffer();
        if let Some((mw, mh)) = max_dim
            && (rgba.width() > mw || rgba.height() > mh)
        {
            let sw = mw as f64 / rgba.width() as f64;
            let sh = mh as f64 / rgba.height() as f64;
            let scale = sw.min(sh);
            let tw = ((rgba.width() as f64 * scale).round() as u32).max(1);
            let th = ((rgba.height() as f64 * scale).round() as u32).max(1);
            rgba = image::imageops::resize(&rgba, tw, th, image::imageops::FilterType::Triangle);
        }
        let frame_bytes = rgba.as_raw().len();
        if total_bytes.saturating_add(frame_bytes) > MAX_ANIMATED_GIF_BYTES
            || frames_out.len() >= MAX_ANIMATED_GIF_FRAMES
        {
            break;
        }
        total_bytes += frame_bytes;
        frames_out.push(rgba_to_premultiplied_bgra_frame(&rgba, delay));
    }

    (frames_out.len() > 1).then(|| Arc::new(gpui::RenderImage::new(frames_out)))
}

/// Decodes multi-frame GIF bytes into a GPUI-playable animated `RenderImage`,
/// returning `None` if the payload is single-frame or invalid.
pub fn decode_animated_gif_bytes(bytes: &[u8]) -> Option<Arc<gpui::RenderImage>> {
    if !is_gif_magic(bytes) {
        return None;
    }
    decode_animated_gif_from_reader(Cursor::new(bytes), None)
}

/// Decodes a multi-frame GIF file at full resolution for viewer/pin playback.
pub fn decode_animated_render_image(path: &std::path::Path) -> Option<Arc<gpui::RenderImage>> {
    let mut header = [0u8; 6];
    let mut file = File::open(path).ok()?;
    if file.read_exact(&mut header).is_err() || !is_gif_magic(&header) {
        return None;
    }
    file.seek(SeekFrom::Start(0)).ok()?;
    decode_animated_gif_from_reader(BufReader::new(file), None)
}

/// Decodes a scaled multi-frame GIF preview for gallery inspection while bounding memory.
pub fn decode_scaled_animated_render_image(
    path: &std::path::Path,
    max_w: u32,
    max_h: u32,
) -> Option<Arc<gpui::RenderImage>> {
    let mut header = [0u8; 6];
    let mut file = File::open(path).ok()?;
    if file.read_exact(&mut header).is_err() || !is_gif_magic(&header) {
        return None;
    }
    file.seek(SeekFrom::Start(0)).ok()?;
    decode_animated_gif_from_reader(BufReader::new(file), Some((max_w.max(1), max_h.max(1))))
}

/// Converts an unpremultiplied `RgbaImage` directly into a premultiplied-BGRA
/// `RenderImage` in a single pass, avoiding an intermediate `Pixmap` allocation.
pub fn rgba_to_render_image(base: &RgbaImage) -> Arc<gpui::RenderImage> {
    let frame = rgba_to_premultiplied_bgra_frame(base, Delay::from_numer_denom_ms(0, 1));
    Arc::new(gpui::RenderImage::new(vec![frame]))
}

/// Converts timestamped RGBA frames `(image, delay_ms)` into a GPUI-playable
/// `RenderImage` for in-app video/recording preview.
pub fn rgba_frames_to_render_image(frames: &[(RgbaImage, u32)]) -> Option<Arc<gpui::RenderImage>> {
    if frames.is_empty() {
        return None;
    }
    let out: Vec<image::Frame> = frames
        .iter()
        .map(|(rgba, delay_ms)| {
            let ms = (*delay_ms).clamp(20, 2000);
            rgba_to_premultiplied_bgra_frame(rgba, Delay::from_numer_denom_ms(ms, 1))
        })
        .collect();
    Some(Arc::new(gpui::RenderImage::new(out)))
}

pub fn premultiplied_bgra_to_render_image(
    bgra: Vec<u8>,
    width: u32,
    height: u32,
) -> Option<Arc<gpui::RenderImage>> {
    let buf = RgbaImage::from_raw(width, height, bgra)?;
    let frame = image::Frame::from_parts(buf, 0, 0, Delay::from_numer_denom_ms(0, 1));
    Some(Arc::new(gpui::RenderImage::new(vec![frame])))
}

pub fn render_composed_image(base: &Arc<RgbaImage>, annotations: &[Annotation]) -> RgbaImage {
    let base_w = base.width();
    let base_h = base.height();
    let mut min_x = 0.0f32;
    let mut min_y = 0.0f32;
    let mut max_x = base_w as f32;
    let mut max_y = base_h as f32;

    // Expand export bounds when strokes/arrows/text extend past the original canvas edges.
    for ann in annotations {
        if matches!(
            ann,
            Annotation::Mosaic { .. } | Annotation::Spotlight { .. } | Annotation::Eraser { .. }
        ) {
            continue;
        }
        let b = ann.bounds();
        if b[2] > b[0] && b[3] > b[1] {
            min_x = min_x.min(b[0].floor());
            min_y = min_y.min(b[1].floor());
            max_x = max_x.max(b[2].ceil());
            max_y = max_y.max(b[3].ceil());
        }
    }

    let pad_l = (-min_x).max(0.0).min(base_w as f32) as u32;
    let pad_t = (-min_y).max(0.0).min(base_h as f32) as u32;
    let pad_r = (max_x - base_w as f32).max(0.0).min(base_w as f32) as u32;
    let pad_b = (max_y - base_h as f32).max(0.0).min(base_h as f32) as u32;
    let out_w = base_w + pad_l + pad_r;
    let out_h = base_h + pad_t + pad_b;

    let expanded_base = if pad_l == 0 && pad_t == 0 && pad_r == 0 && pad_b == 0 {
        base.clone()
    } else {
        let mut canvas = RgbaImage::from_pixel(out_w, out_h, image::Rgba([0, 0, 0, 0]));
        image::imageops::replace(
            &mut canvas,
            base.as_ref(),
            i64::from(pad_l),
            i64::from(pad_t),
        );
        Arc::new(canvas)
    };

    let mut pixmap = Pixmap::new(out_w, out_h).expect("Failed to create tiny-skia pixmap");
    fast_copy_rgba_to_pixmap(&expanded_base, &mut pixmap);

    let dx = pad_l as f32;
    let dy = pad_t as f32;
    for ann in annotations {
        if dx != 0.0 || dy != 0.0 {
            let shifted = ann.translated(dx, dy);
            render_annotation(&mut pixmap, &expanded_base, &shifted);
        } else {
            render_annotation(&mut pixmap, &expanded_base, ann);
        }
    }

    pixmap_to_rgba_image(&pixmap)
}

fn to_color(rgba: [u8; 4]) -> Color {
    Color::from_rgba8(rgba[0], rgba[1], rgba[2], rgba[3])
}

/// Traces a smooth quadratic-Bezier spline through midpoints to eliminate polyline jaggedness.
fn build_smooth_freehand_path(points: &[gpui::Point<f32>]) -> Option<tiny_skia::Path> {
    if points.len() < 2 {
        return None;
    }
    let mut pb = PathBuilder::new();
    pb.move_to(points[0].x, points[0].y);
    if points.len() == 2 {
        pb.line_to(points[1].x, points[1].y);
    } else {
        for i in 1..points.len() - 1 {
            let mid_x = (points[i].x + points[i + 1].x) * 0.5;
            let mid_y = (points[i].y + points[i + 1].y) * 0.5;
            pb.quad_to(points[i].x, points[i].y, mid_x, mid_y);
        }
        let last = points[points.len() - 1];
        pb.line_to(last.x, last.y);
    }
    pb.finish()
}

pub fn render_annotation(pixmap: &mut Pixmap, base: &Arc<RgbaImage>, ann: &Annotation) {
    match ann {
        Annotation::Rectangle {
            start,
            end,
            color,
            width,
        } => {
            let x = start.x.min(end.x);
            let y = start.y.min(end.y);
            let w = (start.x - end.x).abs();
            let h = (start.y - end.y).abs();
            if w < 1.0 || h < 1.0 {
                return;
            }
            let corner_r = (width * 1.5).clamp(4.0, 10.0).min(w * 0.2).min(h * 0.2);
            if let Some(path) = build_rounded_rect_path(x, y, w, h, corner_r) {
                let mut paint = Paint::default();
                paint.set_color(to_color(*color));
                paint.anti_alias = true;
                let stroke = Stroke {
                    width: *width,
                    line_cap: LineCap::Round,
                    line_join: LineJoin::Round,
                    ..Default::default()
                };
                pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }
        }
        Annotation::Ellipse {
            start,
            end,
            color,
            width,
        } => {
            let x = start.x.min(end.x);
            let y = start.y.min(end.y);
            let w = (start.x - end.x).abs();
            let h = (start.y - end.y).abs();
            if w < 1.0 || h < 1.0 {
                return;
            }
            let cx = x + w / 2.0;
            let cy = y + h / 2.0;
            let rx = w / 2.0;
            let ry = h / 2.0;
            let kappa = 0.552_284_8;
            let ox = rx * kappa;
            let oy = ry * kappa;
            let mut pb = PathBuilder::new();
            pb.move_to(cx - rx, cy);
            pb.cubic_to(cx - rx, cy - oy, cx - ox, cy - ry, cx, cy - ry);
            pb.cubic_to(cx + ox, cy - ry, cx + rx, cy - oy, cx + rx, cy);
            pb.cubic_to(cx + rx, cy + oy, cx + ox, cy + ry, cx, cy + ry);
            pb.cubic_to(cx - ox, cy + ry, cx - rx, cy + oy, cx - rx, cy);
            pb.close();
            if let Some(path) = pb.finish() {
                let mut paint = Paint::default();
                paint.set_color(to_color(*color));
                paint.anti_alias = true;
                let stroke = Stroke {
                    width: *width,
                    line_cap: LineCap::Round,
                    line_join: LineJoin::Round,
                    ..Default::default()
                };
                pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }
        }
        Annotation::Line {
            start,
            end,
            color,
            width,
        } => {
            let mut pb = PathBuilder::new();
            pb.move_to(start.x, start.y);
            pb.line_to(end.x, end.y);
            if let Some(path) = pb.finish() {
                let mut paint = Paint::default();
                paint.set_color(to_color(*color));
                paint.anti_alias = true;
                let stroke = Stroke {
                    width: *width,
                    line_cap: LineCap::Round,
                    ..Default::default()
                };
                pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }
        }
        Annotation::Arrow {
            start,
            end,
            color,
            width,
            style,
        } => {
            let mut pb = PathBuilder::new();
            let head_len = (width * 3.8).clamp(11.0, 28.0);
            let head_angle = std::f32::consts::PI / 7.5;
            let sin_a = head_angle.sin();
            let cos_a = head_angle.cos();

            let push_head =
                |pb: &mut PathBuilder, tip: gpui::Point<f32>, dir_x: f32, dir_y: f32| {
                    let len = (dir_x * dir_x + dir_y * dir_y).sqrt();
                    if len > 5.0 {
                        let udx = dir_x / len;
                        let udy = dir_y / len;
                        let x1 = tip.x - head_len * (udx * cos_a - udy * sin_a);
                        let y1 = tip.y - head_len * (udy * cos_a + udx * sin_a);
                        let x2 = tip.x - head_len * (udx * cos_a + udy * sin_a);
                        let y2 = tip.y - head_len * (udy * cos_a - udx * sin_a);
                        pb.move_to(x1, y1);
                        pb.line_to(tip.x, tip.y);
                        pb.line_to(x2, y2);
                    }
                };

            match style {
                ArrowStyle::Curved => {
                    let ctrl = curved_arrow_control(*start, *end);
                    pb.move_to(start.x, start.y);
                    pb.quad_to(ctrl.x, ctrl.y, end.x, end.y);
                    push_head(&mut pb, *end, end.x - ctrl.x, end.y - ctrl.y);
                }
                ArrowStyle::Standard => {
                    pb.move_to(start.x, start.y);
                    pb.line_to(end.x, end.y);
                    push_head(&mut pb, *end, end.x - start.x, end.y - start.y);
                }
            }

            if let Some(path) = pb.finish() {
                let mut paint = Paint::default();
                paint.set_color(to_color(*color));
                paint.anti_alias = true;
                let stroke = Stroke {
                    width: *width,
                    line_cap: LineCap::Round,
                    line_join: LineJoin::Round,
                    ..Default::default()
                };
                pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }
        }
        Annotation::Freehand {
            points,
            color,
            width,
        } => {
            if let Some(path) = build_smooth_freehand_path(points) {
                let mut paint = Paint::default();
                paint.set_color(to_color(*color));
                paint.anti_alias = true;
                let stroke = Stroke {
                    width: *width,
                    line_cap: LineCap::Round,
                    line_join: LineJoin::Round,
                    ..Default::default()
                };
                pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }
        }
        Annotation::Highlight {
            points,
            color,
            width,
            straight,
        } => {
            if points.len() < 2 {
                return;
            }
            let path = if *straight {
                let mut pb = PathBuilder::new();
                pb.move_to(points[0].x, points[0].y);
                let last = points.last().unwrap();
                pb.line_to(last.x, last.y);
                pb.finish()
            } else {
                build_smooth_freehand_path(points)
            };
            if let Some(path) = path {
                let mut paint = Paint::default();
                let mut c = *color;
                c[3] = 112; // Standard 112 alpha for highlighter
                paint.set_color(to_color(c));
                paint.anti_alias = true;
                let stroke = Stroke {
                    width: *width,
                    line_cap: LineCap::Square,
                    line_join: LineJoin::Round,
                    ..Default::default()
                };
                pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }
        }
        Annotation::Mosaic { rect, block_size } => {
            apply_mosaic(pixmap, *rect, (*block_size).round().max(4.0) as u32);
        }
        Annotation::Spotlight { rect, dim_alpha } => {
            render_spotlight(pixmap, *rect, *dim_alpha);
        }
        Annotation::Badge {
            pos,
            number,
            color,
            radius,
        } => {
            let r = *radius;
            let cx = pos.x;
            let cy = pos.y;
            let mut pb = PathBuilder::new();
            pb.push_circle(cx, cy, r);
            if let Some(path) = pb.finish() {
                let mut paint = Paint::default();
                paint.set_color(to_color(*color));
                paint.anti_alias = true;
                pixmap.fill_path(
                    &path,
                    &paint,
                    FillRule::Winding,
                    Transform::identity(),
                    None,
                );

                let mut stroke_paint = Paint::default();
                let luma =
                    0.299 * color[0] as f32 + 0.587 * color[1] as f32 + 0.114 * color[2] as f32;
                let is_light_fill = luma > 185.0;
                let ring_color = if is_light_fill {
                    Color::from_rgba8(30, 41, 59, 220)
                } else {
                    Color::WHITE
                };
                let text_color = if is_light_fill {
                    [30, 41, 59, 255]
                } else {
                    [255, 255, 255, 255]
                };
                stroke_paint.set_color(ring_color);
                stroke_paint.anti_alias = true;
                let stroke = Stroke {
                    width: (r * 0.13).clamp(1.6, 3.5),
                    ..Default::default()
                };
                pixmap.stroke_path(&path, &stroke_paint, &stroke, Transform::identity(), None);

                let label = (*number).max(1).to_string();
                let font_scale = if label.len() >= 3 {
                    0.85
                } else if label.len() == 2 {
                    1.02
                } else {
                    1.2
                };
                render_text_at(pixmap, &label, cx, cy, r * font_scale, text_color, true);
            }
        }
        Annotation::Text {
            pos,
            text,
            color,
            font_size,
        } => {
            render_text_at(pixmap, text, pos.x, pos.y, *font_size, *color, false);
        }
        Annotation::Eraser { rect } => {
            // Restore original pixels from base image in rect
            let min_x = rect[0].min(rect[2]);
            let min_y = rect[1].min(rect[3]);
            let max_x = rect[0].max(rect[2]);
            let max_y = rect[1].max(rect[3]);
            let x0 = (min_x.max(0.0) as u32).min(pixmap.width());
            let y0 = (min_y.max(0.0) as u32).min(pixmap.height());
            let x1 = (max_x.max(0.0) as u32).min(pixmap.width());
            let y1 = (max_y.max(0.0) as u32).min(pixmap.height());

            let w = pixmap.width();
            let base_raw = base.as_raw();
            let data = pixmap.data_mut();

            for py in y0..y1 {
                let row_off = (py * w) as usize * 4;
                for px in x0..x1 {
                    let idx = row_off + (px as usize * 4);
                    let a = base_raw[idx + 3];
                    if a == 255 {
                        data[idx..idx + 4].copy_from_slice(&base_raw[idx..idx + 4]);
                    } else if a == 0 {
                        data[idx..idx + 4].fill(0);
                    } else {
                        let alpha = a as u32;
                        data[idx] = ((base_raw[idx] as u32 * alpha + 127) / 255) as u8;
                        data[idx + 1] = ((base_raw[idx + 1] as u32 * alpha + 127) / 255) as u8;
                        data[idx + 2] = ((base_raw[idx + 2] as u32 * alpha + 127) / 255) as u8;
                        data[idx + 3] = a;
                    }
                }
            }
        }
    }
}

fn apply_mosaic(pixmap: &mut Pixmap, rect: [f32; 4], block_size: u32) {
    let x0 = (rect[0].min(rect[2]).max(0.0) as u32).min(pixmap.width());
    let y0 = (rect[1].min(rect[3]).max(0.0) as u32).min(pixmap.height());
    let x1 = (rect[0].max(rect[2]).max(0.0) as u32).min(pixmap.width());
    let y1 = (rect[1].max(rect[3]).max(0.0) as u32).min(pixmap.height());
    let rw = x1.saturating_sub(x0);
    let rh = y1.saturating_sub(y0);
    if rw == 0 || rh == 0 {
        return;
    }
    let Some(patch) = slate_kernels::redact::mosaic_patch(
        pixmap.data(),
        pixmap.width(),
        pixmap.height(),
        (x0, y0, rw, rh),
        block_size,
    ) else {
        return;
    };
    let fw = pixmap.width() as usize;
    let rw_usize = rw as usize;
    let data = pixmap.data_mut();
    for dy in 0..rh as usize {
        let src = dy * rw_usize * 4;
        let dst = ((y0 as usize + dy) * fw + x0 as usize) * 4;
        data[dst..dst + rw_usize * 4].copy_from_slice(&patch[src..src + rw_usize * 4]);
    }
}

fn render_spotlight(pixmap: &mut Pixmap, rect: [f32; 4], dim_alpha: f32) {
    let min_x = rect[0].min(rect[2]);
    let min_y = rect[1].min(rect[3]);
    let max_x = rect[0].max(rect[2]);
    let max_y = rect[1].max(rect[3]);
    let w = max_x - min_x;
    let h = max_y - min_y;
    if w < 4.0 || h < 4.0 {
        return;
    }
    let pw = pixmap.width();
    let ph = pixmap.height();
    let Some(mut hole_mask) = Mask::new(pw, ph) else {
        return;
    };
    let r = (w.min(h) * 0.12).clamp(6.0, 22.0);
    let cutout = build_rounded_rect_path(min_x, min_y, w, h, r);
    if let Some(path) = cutout.as_ref() {
        hole_mask.fill_path(path, FillRule::Winding, true, Transform::identity());
    }
    let alpha_max = dim_alpha.clamp(0.15, 0.90);
    let mask_bytes = hole_mask.data();
    let data = pixmap.data_mut();
    for (i, &hole_cov) in mask_bytes.iter().enumerate() {
        let outside = (255 - hole_cov) as f32 / 255.0;
        if outside > 0.0 {
            blend_premultiplied(data, i * 4, 10.0, 14.0, 24.0, outside * alpha_max);
        }
    }
    if let Some(path) = cutout {
        let mut rim = Paint::default();
        rim.set_color(Color::from_rgba8(255, 255, 255, 190));
        rim.anti_alias = true;
        let stroke = Stroke {
            width: 1.8,
            ..Default::default()
        };
        pixmap.stroke_path(&path, &rim, &stroke, Transform::identity(), None);
    }
}

fn blend_premultiplied(data: &mut [u8], idx: usize, r: f32, g: f32, b: f32, src_alpha: f32) {
    if src_alpha <= 0.0 {
        return;
    }
    let inv_a = 1.0 - src_alpha;
    data[idx] = (r * src_alpha + data[idx] as f32 * inv_a).min(255.0) as u8;
    data[idx + 1] = (g * src_alpha + data[idx + 1] as f32 * inv_a).min(255.0) as u8;
    data[idx + 2] = (b * src_alpha + data[idx + 2] as f32 * inv_a).min(255.0) as u8;
    data[idx + 3] = (255.0 * src_alpha + data[idx + 3] as f32 * inv_a).min(255.0) as u8;
}

fn blit_swash_image(
    pixmap: &mut Pixmap,
    image: &SwashImage,
    origin_x: i32,
    origin_y: i32,
    color: [u8; 4],
) {
    let img_w = image.placement.width as usize;
    let img_h = image.placement.height as usize;
    if img_w == 0 || img_h == 0 {
        return;
    }

    let pix_w = pixmap.width() as i32;
    let pix_h = pixmap.height() as i32;
    let data = pixmap.data_mut();
    let alpha_f = color[3] as f32 / 255.0;
    let cr = color[0] as f32;
    let cg = color[1] as f32;
    let cb = color[2] as f32;

    for row in 0..img_h {
        let py = origin_y + row as i32;
        if py < 0 || py >= pix_h {
            continue;
        }
        for col in 0..img_w {
            let px = origin_x + col as i32;
            if px < 0 || px >= pix_w {
                continue;
            }
            let idx = ((py * pix_w + px) * 4) as usize;
            match image.content {
                SwashContent::Mask => {
                    let cov = image.data[row * img_w + col];
                    if cov > 0 {
                        blend_premultiplied(data, idx, cr, cg, cb, (cov as f32 / 255.0) * alpha_f);
                    }
                }
                SwashContent::Color => {
                    let src = (row * img_w + col) * 4;
                    let sa = image.data[src + 3];
                    if sa > 0 {
                        blend_premultiplied(
                            data,
                            idx,
                            image.data[src] as f32,
                            image.data[src + 1] as f32,
                            image.data[src + 2] as f32,
                            (sa as f32 / 255.0) * alpha_f,
                        );
                    }
                }
                SwashContent::SubpixelMask => {
                    let src = (row * img_w + col) * 3;
                    let cov = (image.data[src] as u16
                        + image.data[src + 1] as u16
                        + image.data[src + 2] as u16)
                        / 3;
                    if cov > 0 {
                        blend_premultiplied(data, idx, cr, cg, cb, (cov as f32 / 255.0) * alpha_f);
                    }
                }
            }
        }
    }
}

pub fn render_text_at(
    pixmap: &mut Pixmap,
    text: &str,
    x: f32,
    y: f32,
    size: f32,
    color: [u8; 4],
    center: bool,
) {
    if text.is_empty() || size <= 0.0 {
        return;
    }

    let mut guard = text_renderer()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let state = &mut *guard;

    if center {
        let Some(layout) = state.shape_line(text, size) else {
            return;
        };
        let mut placements = Vec::with_capacity(layout.glyphs.len());
        let mut min_x = i32::MAX;
        let mut min_y = i32::MAX;
        let mut max_x = i32::MIN;
        let mut max_y = i32::MIN;

        for glyph in &layout.glyphs {
            let phys = glyph.physical((0.0, 0.0), 1.0);
            if let Some(image) = state
                .swash_cache
                .get_image(&mut state.font_system, phys.cache_key)
                .as_ref()
            {
                let gx = phys.x + image.placement.left;
                let gy = phys.y - image.placement.top;
                let w = image.placement.width as i32;
                let h = image.placement.height as i32;
                if w > 0 && h > 0 {
                    min_x = min_x.min(gx);
                    min_y = min_y.min(gy);
                    max_x = max_x.max(gx + w);
                    max_y = max_y.max(gy + h);
                }
                placements.push((phys.cache_key, gx, gy));
            }
        }
        if min_x < max_x && min_y < max_y {
            let dx = (x - (min_x + max_x) as f32 * 0.5).round() as i32;
            let dy = (y - (min_y + max_y) as f32 * 0.5).round() as i32;
            for (cache_key, gx, gy) in placements {
                if let Some(image) = state
                    .swash_cache
                    .get_image(&mut state.font_system, cache_key)
                    .as_ref()
                {
                    blit_swash_image(pixmap, image, gx + dx, gy + dy, color);
                }
            }
        }
        return;
    }

    let mut cur_y = y;
    for line_str in text.split('\n') {
        if !line_str.is_empty()
            && let Some(layout) = state.shape_line(line_str, size)
        {
            // Match GPUI's paint_line baseline offset so committed text stays aligned with TextEditor.
            let padding_top = (size - layout.max_ascent - layout.max_descent) / 2.0;
            let baseline_y = cur_y + padding_top + layout.max_ascent;

            for glyph in &layout.glyphs {
                let phys = glyph.physical((x, baseline_y), 1.0);
                if let Some(image) = state
                    .swash_cache
                    .get_image(&mut state.font_system, phys.cache_key)
                    .as_ref()
                {
                    let gx = phys.x + image.placement.left;
                    let gy = phys.y - image.placement.top;
                    blit_swash_image(pixmap, image, gx, gy, color);
                }
            }
        }
        cur_y += size;
    }
}

pub fn measure_text_size(text: &str, size: f32) -> (f32, f32) {
    if text.is_empty() || size <= 0.0 {
        return (0.0, size.max(0.0));
    }
    let mut guard = text_renderer()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut max_w = 0.0f32;
    let mut lines = 0usize;
    for line_str in text.split('\n') {
        lines += 1;
        if !line_str.is_empty()
            && let Some(layout) = guard.shape_line(line_str, size)
        {
            max_w = max_w.max(layout.w);
        }
    }
    (max_w.max(size * 0.5), (lines.max(1) as f32) * size)
}

fn rgb_channels(rgb_hex: u32) -> (u8, u8, u8) {
    (
        ((rgb_hex >> 16) & 0xFF) as u8,
        ((rgb_hex >> 8) & 0xFF) as u8,
        (rgb_hex & 0xFF) as u8,
    )
}

fn ellipse_path(start: gpui::Point<f32>, end: gpui::Point<f32>) -> Option<tiny_skia::Path> {
    let x = start.x.min(end.x);
    let y = start.y.min(end.y);
    let w = (start.x - end.x).abs();
    let h = (start.y - end.y).abs();
    if w < 1.0 || h < 1.0 {
        return None;
    }
    let cx = x + w / 2.0;
    let cy = y + h / 2.0;
    let rx = w / 2.0;
    let ry = h / 2.0;
    let kappa = 0.552_284_8;
    let ox = rx * kappa;
    let oy = ry * kappa;
    let mut pb = PathBuilder::new();
    pb.move_to(cx - rx, cy);
    pb.cubic_to(cx - rx, cy - oy, cx - ox, cy - ry, cx, cy - ry);
    pb.cubic_to(cx + ox, cy - ry, cx + rx, cy - oy, cx + rx, cy);
    pb.cubic_to(cx + rx, cy + oy, cx + ox, cy + ry, cx, cy + ry);
    pb.cubic_to(cx - ox, cy + ry, cx - rx, cy + oy, cx - rx, cy);
    pb.close();
    pb.finish()
}

pub fn render_annotation_hover(pixmap: &mut Pixmap, ann: &Annotation, scale: f32, accent_rgb: u32) {
    let s = scale.max(0.75);
    let (ar, ag, ab) = rgb_channels(accent_rgb);
    let mut halo_paint = Paint::default();
    halo_paint.set_color(Color::from_rgba8(ar, ag, ab, 92));
    halo_paint.anti_alias = true;

    match ann {
        Annotation::Rectangle {
            start, end, width, ..
        } => {
            let x = start.x.min(end.x);
            let y = start.y.min(end.y);
            let w = (start.x - end.x).abs();
            let h = (start.y - end.y).abs();
            if w >= 1.0 && h >= 1.0 {
                let corner_r = (width * 1.5).clamp(4.0, 10.0).min(w * 0.2).min(h * 0.2);
                if let Some(path) = build_rounded_rect_path(x, y, w, h, corner_r) {
                    let stroke = Stroke {
                        width: width + 5.0 * s,
                        line_cap: LineCap::Round,
                        line_join: LineJoin::Round,
                        ..Default::default()
                    };
                    pixmap.stroke_path(&path, &halo_paint, &stroke, Transform::identity(), None);
                }
            }
        }
        Annotation::Ellipse {
            start, end, width, ..
        } => {
            if let Some(path) = ellipse_path(*start, *end) {
                let stroke = Stroke {
                    width: width + 5.0 * s,
                    line_cap: LineCap::Round,
                    line_join: LineJoin::Round,
                    ..Default::default()
                };
                pixmap.stroke_path(&path, &halo_paint, &stroke, Transform::identity(), None);
            }
        }
        Annotation::Line {
            start, end, width, ..
        } => {
            let mut pb = PathBuilder::new();
            pb.move_to(start.x, start.y);
            pb.line_to(end.x, end.y);
            if let Some(path) = pb.finish() {
                let stroke = Stroke {
                    width: width + 5.0 * s,
                    line_cap: LineCap::Round,
                    ..Default::default()
                };
                pixmap.stroke_path(&path, &halo_paint, &stroke, Transform::identity(), None);
            }
        }
        Annotation::Arrow {
            start,
            end,
            width,
            style,
            ..
        } => {
            let mut pb = PathBuilder::new();
            pb.move_to(start.x, start.y);
            match style {
                ArrowStyle::Curved => {
                    let ctrl = curved_arrow_control(*start, *end);
                    pb.quad_to(ctrl.x, ctrl.y, end.x, end.y);
                }
                ArrowStyle::Standard => {
                    pb.line_to(end.x, end.y);
                }
            }
            if let Some(path) = pb.finish() {
                let stroke = Stroke {
                    width: width + 5.0 * s,
                    line_cap: LineCap::Round,
                    line_join: LineJoin::Round,
                    ..Default::default()
                };
                pixmap.stroke_path(&path, &halo_paint, &stroke, Transform::identity(), None);
            }
            let mut ring_paint = Paint::default();
            ring_paint.set_color(Color::from_rgba8(ar, ag, ab, 170));
            ring_paint.anti_alias = true;
            let ring_stroke = Stroke {
                width: 1.5 * s,
                ..Default::default()
            };
            for pt in [*start, *end] {
                let mut ring = PathBuilder::new();
                ring.push_circle(pt.x, pt.y, 4.2 * s);
                if let Some(p) = ring.finish() {
                    pixmap.stroke_path(&p, &ring_paint, &ring_stroke, Transform::identity(), None);
                }
            }
        }
        Annotation::Freehand { points, width, .. }
        | Annotation::Highlight { points, width, .. } => {
            if let Some(path) = build_smooth_freehand_path(points) {
                let stroke = Stroke {
                    width: width + 5.0 * s,
                    line_cap: LineCap::Round,
                    line_join: LineJoin::Round,
                    ..Default::default()
                };
                pixmap.stroke_path(&path, &halo_paint, &stroke, Transform::identity(), None);
            }
        }
        Annotation::Mosaic { .. }
        | Annotation::Spotlight { .. }
        | Annotation::Text { .. }
        | Annotation::Badge { .. }
        | Annotation::Eraser { .. } => {
            let bounds = ann.bounds();
            let pad = 3.5 * s;
            let x0 = bounds[0].min(bounds[2]) - pad;
            let y0 = bounds[1].min(bounds[3]) - pad;
            let x1 = bounds[0].max(bounds[2]) + pad;
            let y1 = bounds[1].max(bounds[3]) + pad;
            let w = (x1 - x0).max(2.0);
            let h = (y1 - y0).max(2.0);
            if let Some(path) = build_rounded_rect_path(x0, y0, w, h, 4.5 * s) {
                let mut outline_paint = Paint::default();
                outline_paint.set_color(Color::from_rgba8(ar, ag, ab, 165));
                outline_paint.anti_alias = true;
                let stroke = Stroke {
                    width: 1.5 * s,
                    ..Default::default()
                };
                pixmap.stroke_path(&path, &outline_paint, &stroke, Transform::identity(), None);
            }
        }
    }
}

pub fn render_annotation_selection(pixmap: &mut Pixmap, ann: &Annotation, scale: f32) {
    render_annotation_selection_with_style(pixmap, ann, scale, crate::ui::theme::ACCENT_BLUE, None);
}

pub fn render_annotation_selection_with_style(
    pixmap: &mut Pixmap,
    ann: &Annotation,
    scale: f32,
    accent_rgb: u32,
    hovered_handle: Option<AnnotationHandle>,
) {
    let s = scale.max(0.75);
    let (ar, ag, ab) = rgb_channels(accent_rgb);
    let handles = ann.handles();
    let is_endpoint_only = !handles.is_empty()
        && handles
            .iter()
            .all(|(h, _)| matches!(h, AnnotationHandle::Start | AnnotationHandle::End));

    if !is_endpoint_only {
        let bounds = ann.bounds();
        let pad = 4.5 * s;
        let x0 = bounds[0].min(bounds[2]) - pad;
        let y0 = bounds[1].min(bounds[3]) - pad;
        let x1 = bounds[0].max(bounds[2]) + pad;
        let y1 = bounds[1].max(bounds[3]) + pad;
        let w = (x1 - x0).max(2.0);
        let h = (y1 - y0).max(2.0);
        if let Some(path) = build_rounded_rect_path(x0, y0, w, h, 4.0 * s) {
            let mut backdrop_paint = Paint::default();
            backdrop_paint.set_color(Color::from_rgba8(255, 255, 255, 110));
            backdrop_paint.anti_alias = true;
            let backdrop_stroke = Stroke {
                width: 2.2 * s,
                dash: StrokeDash::new(vec![5.0 * s, 3.5 * s], 0.0),
                ..Default::default()
            };
            pixmap.stroke_path(
                &path,
                &backdrop_paint,
                &backdrop_stroke,
                Transform::identity(),
                None,
            );

            let mut stroke_paint = Paint::default();
            stroke_paint.set_color(Color::from_rgba8(ar, ag, ab, 235));
            stroke_paint.anti_alias = true;
            let stroke = Stroke {
                width: 1.5 * s,
                dash: StrokeDash::new(vec![5.0 * s, 3.5 * s], 0.0),
                ..Default::default()
            };
            pixmap.stroke_path(&path, &stroke_paint, &stroke, Transform::identity(), None);
        }
    }

    if handles.is_empty() {
        return;
    }

    let base_r = if is_endpoint_only { 4.8 * s } else { 4.3 * s };
    let mut shadow_paint = Paint::default();
    shadow_paint.set_color(Color::from_rgba8(15, 23, 42, 85));
    shadow_paint.anti_alias = true;
    let shadow_stroke = Stroke {
        width: 2.8 * s,
        ..Default::default()
    };

    let mut white_paint = Paint::default();
    white_paint.set_color(Color::WHITE);
    white_paint.anti_alias = true;

    let mut accent_paint = Paint::default();
    accent_paint.set_color(Color::from_rgba8(ar, ag, ab, 255));
    accent_paint.anti_alias = true;

    let rim_stroke = Stroke {
        width: 1.6 * s,
        ..Default::default()
    };

    for (handle, pt) in handles {
        let is_hot = hovered_handle == Some(handle);
        let handle_r = if is_hot { base_r + 0.9 * s } else { base_r };
        let corner_r = if is_endpoint_only { handle_r } else { 2.0 * s };
        if let Some(path) = build_rounded_rect_path(
            pt.x - handle_r,
            pt.y - handle_r,
            handle_r * 2.0,
            handle_r * 2.0,
            corner_r,
        ) {
            pixmap.stroke_path(
                &path,
                &shadow_paint,
                &shadow_stroke,
                Transform::identity(),
                None,
            );
            if is_hot {
                pixmap.fill_path(
                    &path,
                    &accent_paint,
                    FillRule::Winding,
                    Transform::identity(),
                    None,
                );
                pixmap.stroke_path(
                    &path,
                    &white_paint,
                    &rim_stroke,
                    Transform::identity(),
                    None,
                );
            } else {
                pixmap.fill_path(
                    &path,
                    &white_paint,
                    FillRule::Winding,
                    Transform::identity(),
                    None,
                );
                pixmap.stroke_path(
                    &path,
                    &accent_paint,
                    &rim_stroke,
                    Transform::identity(),
                    None,
                );
            }
        }
    }
}

/// Renders clipboard, sticky-note, or OCR text (including tabular TSV/Markdown/CSV)
/// onto a refined Song-porcelain card ready for image pinning or export.
pub fn render_text_card(text: &str) -> RgbaImage {
    if let Some(table) = slate_core::table::ParsedTable::detect(text) {
        return render_table_card(&table);
    }

    const PAD_X: f32 = 28.0;
    const PAD_TOP: f32 = 26.0;
    const PAD_BOTTOM: f32 = 24.0;
    const FONT_SIZE: f32 = 16.0;
    const LINE_H: f32 = 25.0;
    const MAX_LINE_W: f32 = 460.0;
    const MAX_LINES: usize = 32;

    let mut wrapped: Vec<String> = Vec::new();
    for raw_line in text.lines() {
        if wrapped.len() >= MAX_LINES {
            break;
        }
        if raw_line.is_empty() {
            wrapped.push(String::new());
            continue;
        }
        let mut current = String::new();
        for ch in raw_line.chars() {
            current.push(ch);
            if current.chars().count() >= 18
                && measure_text_size(&current, FONT_SIZE).0 > MAX_LINE_W
            {
                current.pop();
                if !current.is_empty() {
                    wrapped.push(std::mem::take(&mut current));
                    if wrapped.len() >= MAX_LINES {
                        break;
                    }
                }
                current.push(ch);
            }
        }
        if !current.is_empty() && wrapped.len() < MAX_LINES {
            wrapped.push(current);
        }
    }
    if wrapped.is_empty() {
        wrapped.push(String::new());
    }

    let mut content_w = 180.0f32;
    for line in &wrapped {
        if !line.is_empty() {
            content_w = content_w.max(measure_text_size(line, FONT_SIZE).0);
        }
    }
    let width = ((content_w + PAD_X * 2.0).ceil() as u32).clamp(240, 580);
    let height =
        ((PAD_TOP + wrapped.len() as f32 * LINE_H + PAD_BOTTOM).ceil() as u32).clamp(82, 860);

    let mut pixmap = Pixmap::new(width, height).expect("Failed to create text card pixmap");
    let t = crate::ui::theme::StudioTheme::default();
    let paper = t.note_paper_palette(slate_core::NoteTint::Paper);
    let [bg_r, bg_g, bg_b, _] = crate::ui::theme::rgb_u32_to_rgba_u8(paper.card_bg);
    let [ac_r, ac_g, ac_b, _] = crate::ui::theme::rgb_u32_to_rgba_u8(t.accent);
    let [bd_r, bd_g, bd_b, _] = crate::ui::theme::rgb_u32_to_rgba_u8(crate::ui::theme::mix_rgb(
        paper.card_bg,
        t.text_primary,
        0.14,
    ));
    pixmap.fill(Color::from_rgba8(bg_r, bg_g, bg_b, 255));

    // Subtle top accent bar derived from StudioTheme
    if let Some(accent) = Rect::from_xywh(0.0, 0.0, width as f32, 3.0) {
        let mut paint = Paint::default();
        paint.set_color(Color::from_rgba8(ac_r, ac_g, ac_b, 255));
        pixmap.fill_rect(accent, &paint, Transform::identity(), None);
    }
    // Delicate slate hairline border derived from StudioTheme
    if let Some(border) = Rect::from_xywh(0.5, 0.5, width as f32 - 1.0, height as f32 - 1.0) {
        let path = PathBuilder::from_rect(border);
        let mut paint = Paint::default();
        paint.set_color(Color::from_rgba8(bd_r, bd_g, bd_b, 255));
        let stroke = Stroke {
            width: 1.0,
            ..Default::default()
        };
        pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
    }

    for (idx, line) in wrapped.iter().enumerate() {
        if !line.is_empty() {
            render_text_at(
                &mut pixmap,
                line,
                PAD_X,
                PAD_TOP + idx as f32 * LINE_H,
                FONT_SIZE,
                [24, 25, 28, 255],
                false,
            );
        }
    }

    pixmap_to_rgba_image(&pixmap)
}

fn wrap_cell_text(cell: &str, max_w: f32, font_size: f32, max_lines: usize) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let lines: Vec<&str> = cell.lines().collect();
    if lines.is_empty() {
        return out;
    }
    for (li, raw_line) in lines.iter().enumerate() {
        if out.len() >= max_lines {
            break;
        }
        if raw_line.is_empty() {
            out.push(String::new());
            continue;
        }
        let mut current = String::new();
        let chars: Vec<char> = raw_line.chars().collect();
        let mut ci = 0usize;
        while ci < chars.len() {
            current.push(chars[ci]);
            if current.chars().count() > 1 && measure_text_size(&current, font_size).0 > max_w {
                current.pop();
                if out.len() + 1 >= max_lines {
                    let mut clipped = current;
                    while !clipped.is_empty()
                        && measure_text_size(&format!("{clipped}…"), font_size).0 > max_w
                    {
                        clipped.pop();
                    }
                    clipped.push('…');
                    out.push(clipped);
                    return out;
                }
                if !current.is_empty() {
                    out.push(std::mem::take(&mut current));
                }
                current.push(chars[ci]);
            }
            ci += 1;
        }
        if !current.is_empty() {
            if out.len() + 1 >= max_lines && li + 1 < lines.len() {
                while !current.is_empty()
                    && measure_text_size(&format!("{current}…"), font_size).0 > max_w
                {
                    current.pop();
                }
                current.push('…');
            }
            out.push(current);
        }
    }
    out
}

fn render_table_card(table: &slate_core::table::ParsedTable) -> RgbaImage {
    const OUTER_PAD: f32 = 18.0;
    const CELL_PAD_X: f32 = 14.0;
    const CELL_PAD_Y: f32 = 8.0;
    const FONT_SIZE: f32 = 14.5;
    const LINE_H: f32 = 20.0;
    const MIN_ROW_H: f32 = 34.0;
    const MAX_LINES_PER_CELL: usize = 4;
    const MAX_ROWS: usize = 28;
    const MAX_COLS: usize = 10;

    let rows = table.row_count().min(MAX_ROWS);
    let cols = table.col_count().clamp(1, MAX_COLS);
    let hidden_rows = table.row_count().saturating_sub(rows);
    let hidden_cols = table.col_count().saturating_sub(cols);

    let mut col_widths = vec![68.0f32; cols];
    for r in 0..rows {
        for (c, col_w) in col_widths.iter_mut().enumerate().take(cols) {
            for line in table.cell(r, c).lines() {
                if !line.is_empty() {
                    let measured = measure_text_size(line, FONT_SIZE).0 + CELL_PAD_X * 2.0;
                    *col_w = col_w.max(measured).min(260.0);
                }
            }
        }
    }

    // Pre-wrap every cell so heights stay accurate and long text never bleeds into neighbors.
    let mut wrapped_cells: Vec<Vec<Vec<String>>> = Vec::with_capacity(rows);
    let mut row_heights: Vec<f32> = Vec::with_capacity(rows);
    for r in 0..rows {
        let mut row_cells = Vec::with_capacity(cols);
        let mut max_lines = 1usize;
        for (c, &col_w) in col_widths.iter().enumerate().take(cols) {
            let avail_w = (col_w - CELL_PAD_X * 2.0).max(24.0);
            let lines = wrap_cell_text(table.cell(r, c), avail_w, FONT_SIZE, MAX_LINES_PER_CELL);
            max_lines = max_lines.max(lines.len());
            row_cells.push(lines);
        }
        wrapped_cells.push(row_cells);
        row_heights.push((max_lines as f32 * LINE_H + CELL_PAD_Y * 2.0).max(MIN_ROW_H));
    }

    let footer_note = match (hidden_rows, hidden_cols) {
        (0, 0) => None,
        (r, 0) => Some(format!("… 已截断，另隐去 {r} 行")),
        (0, c) => Some(format!("… 已截断，另隐去 {c} 列")),
        (r, c) => Some(format!("… 已截断，另隐去 {r} 行 · {c} 列")),
    };
    let footer_h = if footer_note.is_some() { 26.0 } else { 0.0 };

    let grid_w: f32 = col_widths.iter().sum::<f32>().max(220.0);
    let grid_h: f32 = row_heights.iter().sum::<f32>().max(MIN_ROW_H);
    let width = ((grid_w + OUTER_PAD * 2.0).ceil() as u32).clamp(240, 2800);
    let height = ((grid_h + OUTER_PAD * 2.0 + footer_h).ceil() as u32).clamp(96, 2600);

    let mut pixmap = Pixmap::new(width, height).expect("Failed to create table card pixmap");
    let t = crate::ui::theme::StudioTheme::default();
    let paper = t.note_paper_palette(slate_core::NoteTint::Paper);
    let to_c = |hex: u32| {
        let [r, g, b, _] = crate::ui::theme::rgb_u32_to_rgba_u8(hex);
        Color::from_rgba8(r, g, b, 255)
    };
    pixmap.fill(to_c(t.bg_canvas));

    // Inner table card fill
    if let Some(card) = Rect::from_xywh(OUTER_PAD, OUTER_PAD, grid_w, grid_h) {
        let mut paint = Paint::default();
        paint.set_color(to_c(paper.card_bg));
        pixmap.fill_rect(card, &paint, Transform::identity(), None);
    }

    let mut y = OUTER_PAD;
    for r in 0..rows {
        let row_h = row_heights[r];
        let is_header = table.has_header && r == 0;
        let row_fill = if is_header {
            Some(to_c(paper.table_head_bg))
        } else if r % 2 == 1 {
            Some(to_c(paper.stripe_bg))
        } else {
            None
        };
        if let (Some(color), Some(rect)) = (row_fill, Rect::from_xywh(OUTER_PAD, y, grid_w, row_h))
        {
            let mut paint = Paint::default();
            paint.set_color(color);
            pixmap.fill_rect(rect, &paint, Transform::identity(), None);
        }

        // Row bottom hairline
        if r + 1 < rows
            && let Some(line) = Rect::from_xywh(OUTER_PAD, y + row_h - 1.0, grid_w, 1.0)
        {
            let mut paint = Paint::default();
            paint.set_color(if is_header {
                to_c(crate::ui::theme::mix_rgb(
                    paper.card_bg,
                    t.text_primary,
                    0.18,
                ))
            } else {
                to_c(crate::ui::theme::mix_rgb(
                    paper.card_bg,
                    t.text_primary,
                    0.09,
                ))
            });
            pixmap.fill_rect(line, &paint, Transform::identity(), None);
        }

        let mut x = OUTER_PAD;
        for (c, &col_w) in col_widths.iter().enumerate().take(cols) {
            if c + 1 < cols
                && let Some(vline) = Rect::from_xywh(x + col_w - 1.0, y, 1.0, row_h)
            {
                let mut paint = Paint::default();
                paint.set_color(to_c(crate::ui::theme::mix_rgb(
                    paper.card_bg,
                    t.text_primary,
                    0.07,
                )));
                pixmap.fill_rect(vline, &paint, Transform::identity(), None);
            }
            let lines = &wrapped_cells[r][c];
            if !lines.is_empty() {
                let align = table
                    .alignments
                    .get(c)
                    .copied()
                    .unwrap_or(slate_core::table::ColumnAlign::Left);
                let block_h = lines.len() as f32 * LINE_H;
                let base_ty = y + (row_h - block_h) * 0.5 + (LINE_H - FONT_SIZE * 1.15) * 0.5;
                let fg = if is_header {
                    [20, 22, 26, 255]
                } else {
                    [34, 37, 42, 255]
                };
                for (li, line_text) in lines.iter().enumerate() {
                    if line_text.is_empty() {
                        continue;
                    }
                    let text_w = measure_text_size(line_text, FONT_SIZE).0;
                    let tx = match align {
                        slate_core::table::ColumnAlign::Right => {
                            (x + col_w - CELL_PAD_X - text_w).max(x + CELL_PAD_X)
                        }
                        slate_core::table::ColumnAlign::Center => {
                            x + ((col_w - text_w) * 0.5).max(CELL_PAD_X)
                        }
                        slate_core::table::ColumnAlign::Left => x + CELL_PAD_X,
                    };
                    render_text_at(
                        &mut pixmap,
                        line_text,
                        tx,
                        base_ty + li as f32 * LINE_H,
                        FONT_SIZE,
                        fg,
                        false,
                    );
                }
            }
            x += col_w;
        }
        y += row_h;
    }

    if let Some(note) = footer_note {
        render_text_at(
            &mut pixmap,
            &note,
            OUTER_PAD + 4.0,
            OUTER_PAD + grid_h + 7.0,
            12.0,
            [110, 114, 122, 255],
            false,
        );
    }

    // Crisp outer border around the table card + outer frame
    for (bx, by, bw, bh, col) in [
        (
            OUTER_PAD + 0.5,
            OUTER_PAD + 0.5,
            grid_w - 1.0,
            grid_h - 1.0,
            Color::from_rgba8(216, 213, 204, 255),
        ),
        (
            0.5,
            0.5,
            width as f32 - 1.0,
            height as f32 - 1.0,
            Color::from_rgba8(224, 221, 214, 255),
        ),
    ] {
        if let Some(rect) = Rect::from_xywh(bx, by, bw, bh) {
            let path = PathBuilder::from_rect(rect);
            let mut paint = Paint::default();
            paint.set_color(col);
            let stroke = Stroke {
                width: 1.0,
                ..Default::default()
            };
            pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
        }
    }

    pixmap_to_rgba_image(&pixmap)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BeautifyPreset {
    Porcelain,
    Aurora,
    Sunset,
    Slate,
}

impl BeautifyPreset {
    pub const ALL: [Self; 4] = [Self::Porcelain, Self::Aurora, Self::Sunset, Self::Slate];

    pub fn label(self) -> &'static str {
        match self {
            Self::Porcelain => "冷瓷",
            Self::Aurora => "极光",
            Self::Sunset => "落霞",
            Self::Slate => "深岩",
        }
    }

    pub fn gradient_preview_rgb(self) -> (u32, u32) {
        let (s0, s1, _, _) = self.gradient_stops();
        let pack = |c: [u8; 4]| ((c[0] as u32) << 16) | ((c[1] as u32) << 8) | (c[2] as u32);
        (pack(s0), pack(s1))
    }

    fn gradient_stops(self) -> ([u8; 4], [u8; 4], [u8; 4], f32) {
        match self {
            Self::Porcelain => (
                [236, 241, 248, 255],
                [208, 221, 238, 255],
                [255, 255, 255, 190],
                0.30,
            ),
            Self::Aurora => (
                [219, 234, 254, 255],
                [221, 214, 254, 255],
                [255, 255, 255, 195],
                0.30,
            ),
            Self::Sunset => (
                [254, 230, 210, 255],
                [251, 207, 232, 255],
                [255, 255, 255, 195],
                0.28,
            ),
            Self::Slate => (
                [38, 50, 72, 255],
                [15, 23, 42, 255],
                [255, 255, 255, 48],
                0.55,
            ),
        }
    }
}

pub fn build_rounded_rect_path(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<Path> {
    let r = r.min(w * 0.5).min(h * 0.5).max(0.0);
    let k = r * 0.552_284_8;
    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.cubic_to(x + w - r + k, y, x + w, y + r - k, x + w, y + r);
    pb.line_to(x + w, y + h - r);
    pb.cubic_to(x + w, y + h - r + k, x + w - r + k, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h);
    pb.cubic_to(x + r - k, y + h, x, y + h - r + k, x, y + h - r);
    pb.line_to(x, y + r);
    pb.cubic_to(x, y + r - k, x + r - k, y, x + r, y);
    pb.close();
    pb.finish()
}

/// Returns `(out_w, out_h, card_x, card_y, pad)` for a beautified screenshot so live UI
/// coordinate mapping matches exported pixels 1:1.
pub fn beautify_layout_metrics(sw: u32, sh: u32, cfg: BeautifyConfig) -> (u32, u32, u32, u32, u32) {
    if sw == 0 || sh == 0 {
        return (sw, sh, 0, 0, 0);
    }
    let min_dim = sw.min(sh) as f32;
    let pad = if cfg.padding_pct == 0 {
        0
    } else {
        (min_dim * (cfg.padding_pct.min(30) as f32 / 100.0))
            .clamp(12.0, 160.0)
            .round() as u32
    };
    let min_w = sw + pad * 2;
    let min_h = sh + pad * 2;
    let (out_w, out_h) = if let Some(target_ratio) = cfg.aspect.ratio() {
        let cur_ratio = min_w as f32 / min_h.max(1) as f32;
        if cur_ratio < target_ratio {
            (
                ((min_h as f32 * target_ratio).round() as u32).max(min_w),
                min_h,
            )
        } else {
            (
                min_w,
                ((min_w as f32 / target_ratio).round() as u32).max(min_h),
            )
        }
    } else {
        (min_w, min_h)
    };
    let slack_x = out_w.saturating_sub(sw + pad * 2);
    let slack_y = out_h.saturating_sub(sh + pad * 2);
    let card_x = pad + (slack_x * u32::from(cfg.align.0.min(2))) / 2;
    let card_y = pad + (slack_y * u32::from(cfg.align.1.min(2))) / 2;
    (out_w, out_h, card_x, card_y, pad)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BeautifyAspect {
    #[default]
    Auto,
    Square,
    Wide16x9,
    Classic4x3,
    Photo3x2,
    Portrait4x5,
}

impl BeautifyAspect {
    pub const ALL: [Self; 6] = [
        Self::Auto,
        Self::Square,
        Self::Wide16x9,
        Self::Classic4x3,
        Self::Photo3x2,
        Self::Portrait4x5,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "自动",
            Self::Square => "1:1",
            Self::Wide16x9 => "16:9",
            Self::Classic4x3 => "4:3",
            Self::Photo3x2 => "3:2",
            Self::Portrait4x5 => "4:5",
        }
    }

    pub fn ratio(self) -> Option<f32> {
        match self {
            Self::Auto => None,
            Self::Square => Some(1.0),
            Self::Wide16x9 => Some(16.0 / 9.0),
            Self::Classic4x3 => Some(4.0 / 3.0),
            Self::Photo3x2 => Some(3.0 / 2.0),
            Self::Portrait4x5 => Some(4.0 / 5.0),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BeautifyConfig {
    pub preset: BeautifyPreset,
    /// Padding percentage (0..=24) relative to shortest side, or 0 for none.
    pub padding_pct: u32,
    /// Corner radius in pixels (0..=36).
    pub corner_radius: f32,
    /// Shadow intensity multiplier (0.0..=1.5).
    pub shadow_scale: f32,
    pub aspect: BeautifyAspect,
    /// 3x3 alignment `(col, row)` where each is 0 (start), 1 (center), 2 (end).
    pub align: (u8, u8),
}

impl BeautifyConfig {
    pub fn from_preset(preset: BeautifyPreset) -> Self {
        Self {
            preset,
            padding_pct: 9,
            corner_radius: 16.0,
            shadow_scale: 1.0,
            aspect: BeautifyAspect::Auto,
            align: (1, 1),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CombineSide {
    Right,
    Bottom,
    Left,
    Top,
}

/// Joins `base` and `extra` along `side` with a subtle spacing gap and clean alignment.
pub fn combine_images(
    base: &RgbaImage,
    extra: &RgbaImage,
    side: CombineSide,
    gap: u32,
) -> RgbaImage {
    let (bw, bh) = base.dimensions();
    let (ew, eh) = extra.dimensions();
    let (out_w, out_h, bx, by, ex, ey) = match side {
        CombineSide::Right => (
            bw + gap + ew,
            bh.max(eh),
            0,
            (bh.max(eh) - bh) / 2,
            bw + gap,
            (bh.max(eh) - eh) / 2,
        ),
        CombineSide::Left => (
            ew + gap + bw,
            bh.max(eh),
            ew + gap,
            (bh.max(eh) - bh) / 2,
            0,
            (bh.max(eh) - eh) / 2,
        ),
        CombineSide::Bottom => (
            bw.max(ew),
            bh + gap + eh,
            (bw.max(ew) - bw) / 2,
            0,
            (bw.max(ew) - ew) / 2,
            bh + gap,
        ),
        CombineSide::Top => (
            bw.max(ew),
            eh + gap + bh,
            (bw.max(ew) - bw) / 2,
            eh + gap,
            (bw.max(ew) - ew) / 2,
            0,
        ),
    };
    let mut canvas = RgbaImage::from_pixel(out_w, out_h, image::Rgba([0, 0, 0, 0]));
    image::imageops::replace(&mut canvas, base, i64::from(bx), i64::from(by));
    image::imageops::replace(&mut canvas, extra, i64::from(ex), i64::from(ey));
    canvas
}

/// Pre-rendered gradient backdrop, outer SDF shadow, and rounded card mask for a given
/// `(source_w, source_h, BeautifyConfig)` so live annotation drags avoid recomputing `erfc` shadows.
pub struct BeautifyBackdrop {
    backdrop: Pixmap,
    card_mask: Option<Mask>,
    sw: u32,
    sh: u32,
    card_x: u32,
    card_y: u32,
    radius: f32,
    rim_rgba: [u8; 4],
}

impl BeautifyBackdrop {
    pub fn prepare(sw: u32, sh: u32, cfg: BeautifyConfig) -> Option<Self> {
        if sw == 0 || sh == 0 {
            return None;
        }
        let (out_w, out_h, card_x, card_y, pad) = beautify_layout_metrics(sw, sh, cfg);
        let min_dim = sw.min(sh) as f32;
        let radius = cfg.corner_radius.clamp(0.0, min_dim * 0.25);

        let mut backdrop = Pixmap::new(out_w, out_h)?;
        let (stop0, stop1, rim_rgba, base_shadow_strength) = cfg.preset.gradient_stops();
        let shadow_strength = (base_shadow_strength * cfg.shadow_scale).clamp(0.0, 0.85);
        if let Some(grad) = LinearGradient::new(
            tiny_skia::Point::from_xy(0.0, 0.0),
            tiny_skia::Point::from_xy(out_w as f32, out_h as f32),
            vec![
                GradientStop::new(0.0, to_color(stop0)),
                GradientStop::new(1.0, to_color(stop1)),
            ],
            SpreadMode::Pad,
            Transform::identity(),
        ) {
            let mut paint = Paint {
                shader: grad,
                anti_alias: false,
                ..Default::default()
            };
            paint.force_hq_pipeline = false;
            if let Some(full) = Rect::from_xywh(0.0, 0.0, out_w as f32, out_h as f32) {
                backdrop.fill_rect(full, &paint, Transform::identity(), None);
            }
        }

        if shadow_strength > 0.01 && pad > 0 {
            // Closed-form erfc SDF outer shadow keeps translucent shots clean and avoids full-canvas blur passes.
            let shadow_dy = (pad as f32 * 0.22).clamp(4.0, 22.0);
            let blur_sigma = (pad as f32 * 0.34).clamp(6.0, 32.0);
            let shadow_pad =
                ((blur_sigma * 2.6 + shadow_dy).ceil() as usize).min(pad as usize + 64);
            let mask_w = sw as usize + shadow_pad * 2;
            let mask_h = sh as usize + shadow_pad * 2;
            let shadow_mask = slate_kernels::shadow::build_outer_shadow_mask(
                mask_w,
                mask_h,
                shadow_pad,
                radius,
                blur_sigma,
                shadow_dy,
                shadow_strength,
            );
            let ox = card_x as isize - shadow_pad as isize;
            let oy = card_y as isize - shadow_pad as isize;
            let out_w_i = out_w as isize;
            let out_h_i = out_h as isize;
            let out_w_u = out_w as usize;
            let dst = backdrop.data_mut();
            for my in 0..mask_h {
                let cy = oy + my as isize;
                if cy < 0 || cy >= out_h_i {
                    continue;
                }
                let row_mask = my * mask_w;
                let row_dst = (cy as usize) * out_w_u;
                for mx in 0..mask_w {
                    let cov = shadow_mask[row_mask + mx];
                    if cov == 0 {
                        continue;
                    }
                    let cx = ox + mx as isize;
                    if cx < 0 || cx >= out_w_i {
                        continue;
                    }
                    let a = cov as f32 / 255.0;
                    blend_premultiplied(dst, (row_dst + cx as usize) * 4, 11.0, 18.0, 32.0, a);
                }
            }
        }

        let card_mask = Mask::new(sw, sh).and_then(|mut mask| {
            let path = build_rounded_rect_path(0.0, 0.0, sw as f32, sh as f32, radius)?;
            mask.fill_path(&path, FillRule::Winding, true, Transform::identity());
            Some(mask)
        });

        Some(Self {
            backdrop,
            card_mask,
            sw,
            sh,
            card_x,
            card_y,
            radius,
            rim_rgba,
        })
    }

    pub fn compose_pixmap(&self, source: &RgbaImage) -> Pixmap {
        let mut canvas = self.backdrop.clone();
        if let Some(card_mask) = &self.card_mask
            && source.width() == self.sw
            && source.height() == self.sh
        {
            let mask_data = card_mask.data();
            let src_raw = source.as_raw();
            let out_w_usize = canvas.width() as usize;
            let dst = canvas.data_mut();
            let cx_usize = self.card_x as usize;
            let cy_usize = self.card_y as usize;
            let sw_usize = self.sw as usize;
            for y in 0..self.sh as usize {
                for x in 0..sw_usize {
                    let m = mask_data[y * sw_usize + x];
                    if m == 0 {
                        continue;
                    }
                    let s_idx = (y * sw_usize + x) * 4;
                    let sa = (src_raw[s_idx + 3] as f32 / 255.0) * (m as f32 / 255.0);
                    let d_idx = ((y + cy_usize) * out_w_usize + (x + cx_usize)) * 4;
                    blend_premultiplied(
                        dst,
                        d_idx,
                        src_raw[s_idx] as f32,
                        src_raw[s_idx + 1] as f32,
                        src_raw[s_idx + 2] as f32,
                        sa,
                    );
                }
            }
        }

        if let Some(rim_path) = build_rounded_rect_path(
            self.card_x as f32 + 0.5,
            self.card_y as f32 + 0.5,
            self.sw as f32 - 1.0,
            self.sh as f32 - 1.0,
            self.radius,
        ) {
            let mut rim_paint = Paint::default();
            rim_paint.set_color(to_color(self.rim_rgba));
            rim_paint.anti_alias = true;
            let stroke = Stroke {
                width: 1.0,
                ..Default::default()
            };
            canvas.stroke_path(&rim_path, &rim_paint, &stroke, Transform::identity(), None);
        }

        canvas
    }
}

/// Wraps a screenshot in a rounded showcase card with customizable backdrop, padding,
/// shadow, aspect ratio, and 3x3 alignment.
pub fn beautify_image_with_config(source: &RgbaImage, cfg: BeautifyConfig) -> RgbaImage {
    let Some(backdrop) = BeautifyBackdrop::prepare(source.width(), source.height(), cfg) else {
        return source.clone();
    };
    pixmap_to_rgba_image(&backdrop.compose_pixmap(source))
}

/// Wraps a screenshot in a rounded showcase card with default settings for `preset`.
pub fn beautify_image(source: &RgbaImage, preset: BeautifyPreset) -> RgbaImage {
    beautify_image_with_config(source, BeautifyConfig::from_preset(preset))
}

/// Renders the Slate layered-card mark (`slate-mark.svg`) into straight RGBA8 bytes
/// with independent colors for the rear card bracket (`frame_rgba`) and front card (`ring_rgba`).
pub fn render_app_mark_rgba(size: u32, frame_rgba: [u8; 4], ring_rgba: [u8; 4]) -> Vec<u8> {
    let px_size = size.max(16);
    let s = px_size as f32 / 24.0;
    let Some(mut pixmap) = Pixmap::new(px_size, px_size) else {
        return vec![0u8; (px_size * px_size * 4) as usize];
    };

    let k = 0.552_284_8_f32;
    let stroke = Stroke {
        width: 2.0 * s,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Default::default()
    };

    // Rear stacked card L-bracket: M 10.5 20 H 17 A 3 3 0 0 0 20 17 V 10.5
    let br = 3.0_f32;
    let mut back = PathBuilder::new();
    back.move_to(10.5 * s, 20.0 * s);
    back.line_to(17.0 * s, 20.0 * s);
    back.cubic_to(
        (17.0 + k * br) * s,
        20.0 * s,
        20.0 * s,
        (17.0 + k * br) * s,
        20.0 * s,
        17.0 * s,
    );
    back.line_to(20.0 * s, 10.5 * s);
    if let Some(path) = back.finish() {
        let mut paint = Paint::default();
        paint.set_color(Color::from_rgba8(
            frame_rgba[0],
            frame_rgba[1],
            frame_rgba[2],
            frame_rgba[3],
        ));
        paint.anti_alias = true;
        pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
    }

    // Front rounded card rect (4, 4, 12x12, r=2.75) + inner note rule (7.5, 10) -> (12.5, 10).
    let mut front = build_rounded_rect_path(4.0 * s, 4.0 * s, 12.0 * s, 12.0 * s, 2.75 * s);
    if let Some(path) = front.take() {
        let mut paint = Paint::default();
        paint.set_color(Color::from_rgba8(
            ring_rgba[0],
            ring_rgba[1],
            ring_rgba[2],
            ring_rgba[3],
        ));
        paint.anti_alias = true;
        pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
    }

    let mut rule = PathBuilder::new();
    rule.move_to(7.5 * s, 10.0 * s);
    rule.line_to(12.5 * s, 10.0 * s);
    if let Some(path) = rule.finish() {
        let mut paint = Paint::default();
        paint.set_color(Color::from_rgba8(
            ring_rgba[0],
            ring_rgba[1],
            ring_rgba[2],
            ring_rgba[3],
        ));
        paint.anti_alias = true;
        pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
    }

    pixmap_to_rgba_image(&pixmap).into_raw()
}

/// Renders the adaptive Slate tray mark into straight RGBA8 bytes tuned for light or dark bars.
pub fn render_app_icon_rgba_for_theme(size: u32, is_dark_bg: bool) -> Vec<u8> {
    if is_dark_bg {
        render_app_mark_rgba(size, [0xF2, 0xF4, 0xF7, 255], [0x5B, 0xB2, 0xFF, 255])
    } else {
        render_app_mark_rgba(size, [0x1C, 0x21, 0x29, 255], [0x1D, 0x63, 0xB8, 255])
    }
}

/// Renders the adaptive Slate tray mark into straight ARGB32 big-endian bytes for StatusNotifierItem.
pub fn render_app_icon_argb32_for_theme(size: u32, is_dark_bg: bool) -> (i32, i32, Vec<u8>) {
    let px_size = size.max(16);
    let rgba = render_app_icon_rgba_for_theme(px_size, is_dark_bg);
    let mut argb = Vec::with_capacity(rgba.len());
    for px in rgba.as_chunks::<4>().0 {
        argb.push(px[3]);
        argb.push(px[0]);
        argb.push(px[1]);
        argb.push(px[2]);
    }
    (px_size as i32, px_size as i32, argb)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn font_rasterizes_ascii_badge_digits() {
        let mut pixmap = Pixmap::new(100, 100).unwrap();
        render_text_at(
            &mut pixmap,
            "12",
            50.0,
            50.0,
            20.0,
            [255, 255, 255, 255],
            true,
        );
        let non_zero_count = pixmap.data().iter().filter(|&&b| b > 0).count();
        assert!(
            non_zero_count > 0,
            "ASCII badge digits failed to rasterize any pixels"
        );
    }

    #[test]
    fn font_rasterizes_chinese_characters() {
        let mut pixmap = Pixmap::new(200, 100).unwrap();
        render_text_at(
            &mut pixmap,
            "汉字测试 Hello 123",
            10.0,
            10.0,
            24.0,
            [255, 0, 0, 255],
            false,
        );
        let non_zero_count = pixmap.data().iter().filter(|&&b| b > 0).count();
        assert!(
            non_zero_count > 0,
            "Chinese characters failed to rasterize any pixels"
        );
    }

    #[test]
    fn multiline_text_renders_across_lines_with_gpui_default_family() {
        let mut pixmap = Pixmap::new(240, 120).unwrap();
        render_text_at(
            &mut pixmap,
            "第一行\nSecond line",
            10.0,
            10.0,
            24.0,
            [20, 20, 20, 255],
            false,
        );
        let top_half: usize = pixmap.data()[..240 * 35 * 4]
            .iter()
            .filter(|&&b| b > 0)
            .count();
        let lower_half: usize = pixmap.data()[240 * 35 * 4..]
            .iter()
            .filter(|&&b| b > 0)
            .count();
        assert!(
            top_half > 0 && lower_half > 0,
            "Expected ink in both first and second lines"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn shapes_latin_and_cjk_using_system_fontconfig_preferences() {
        let mut guard = text_renderer()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let expected_sans = query_fc_families("sans-serif", 1).into_iter().next();
        if let Some(expected) = expected_sans
            && find_usable_family(&mut guard.font_system, &expected).is_some()
        {
            let layout = guard.shape_line("Hello", 24.0).expect("latin layout");
            let font_id = layout.glyphs.first().expect("latin glyph").font_id;
            let face = guard.font_system.db().face(font_id).expect("latin face");
            assert!(
                face.families.iter().any(|(fam, _)| fam == &expected),
                "expected Latin font family {expected}, got {:?}",
                face.families
            );
        }

        let expected_cjk = query_fc_families("sans-serif:lang=zh-cn", 1)
            .into_iter()
            .next();
        if let Some(expected) = expected_cjk {
            let layout = guard.shape_line("汉字", 24.0).expect("cjk layout");
            let font_id = layout.glyphs.first().expect("cjk glyph").font_id;
            let face = guard.font_system.db().face(font_id).expect("cjk face");
            assert!(
                face.families.iter().any(|(fam, _)| fam == &expected),
                "expected CJK font family {expected}, got {:?}",
                face.families
            );
        }
    }

    #[test]
    fn beautify_image_adds_backdrop_padding_and_preserves_center() {
        let src = RgbaImage::from_pixel(200, 120, image::Rgba([240, 80, 60, 255]));
        let out = beautify_image(&src, BeautifyPreset::Porcelain);
        assert!(out.width() > src.width() && out.height() > src.height());
        let corner = out.get_pixel(2, 2).0;
        let center = out.get_pixel(out.width() / 2, out.height() / 2).0;
        assert_ne!(
            corner,
            [240, 80, 60, 255],
            "corner should show gradient backdrop"
        );
        assert_eq!(
            center,
            [240, 80, 60, 255],
            "center should preserve source pixels"
        );
    }

    #[test]
    fn beautify_backdrop_reuses_cached_shadow_across_compositions() {
        let cfg = BeautifyConfig::from_preset(BeautifyPreset::Porcelain);
        let src_a = RgbaImage::from_pixel(120, 80, image::Rgba([220, 60, 40, 255]));
        let src_b = RgbaImage::from_pixel(120, 80, image::Rgba([40, 160, 230, 255]));
        let backdrop = BeautifyBackdrop::prepare(120, 80, cfg).expect("backdrop");
        let cached_a = pixmap_to_rgba_image(&backdrop.compose_pixmap(&src_a));
        let cached_b = pixmap_to_rgba_image(&backdrop.compose_pixmap(&src_b));
        assert_eq!(
            cached_a.as_raw(),
            beautify_image_with_config(&src_a, cfg).as_raw()
        );
        assert_eq!(
            cached_b.as_raw(),
            beautify_image_with_config(&src_b, cfg).as_raw()
        );
    }

    #[test]
    fn highlight_uses_exact_stroke_width_without_hidden_multiplier() {
        let base = Arc::new(RgbaImage::from_pixel(120, 120, image::Rgba([0, 0, 0, 255])));
        let mut pixmap = Pixmap::new(120, 120).unwrap();
        let hl = Annotation::Highlight {
            points: vec![gpui::Point::new(20.0, 60.0), gpui::Point::new(100.0, 60.0)],
            color: [255, 214, 10, 255],
            width: 20.0,
            straight: true,
        };
        render_annotation(&mut pixmap, &base, &hl);
        let painted_rows = (0..120u32)
            .filter(|&y| pixmap.pixel(60, y).is_some_and(|p| p.alpha() > 0))
            .count();
        assert!(
            (18..=22).contains(&painted_rows),
            "expected ~20px tall highlight stroke, got {painted_rows}px"
        );
    }

    #[test]
    fn rgba_to_render_image_converts_to_premultiplied_bgra_in_one_pass() {
        let img = RgbaImage::from_fn(3, 1, |x, _| match x {
            0 => image::Rgba([200, 100, 50, 255]),
            1 => image::Rgba([120, 80, 40, 0]),
            _ => image::Rgba([255, 100, 50, 128]),
        });
        let render = rgba_to_render_image(&img);
        let bytes = render.as_bytes(0).unwrap();
        assert_eq!(&bytes[0..4], &[50, 100, 200, 255]);
        assert_eq!(&bytes[4..8], &[0, 0, 0, 0]);
        assert_eq!(&bytes[8..12], &[25, 50, 128, 128]);
    }

    #[test]
    fn mosaic_annotation_pixelates_edge_within_bounds() {
        let base = Arc::new(RgbaImage::from_fn(40, 20, |x, _| {
            if x < 20 {
                image::Rgba([0, 0, 0, 255])
            } else {
                image::Rgba([255, 255, 255, 255])
            }
        }));
        let mut pixmap = Pixmap::new(40, 20).unwrap();
        fast_copy_rgba_to_pixmap(&base, &mut pixmap);
        render_annotation(
            &mut pixmap,
            &base,
            &Annotation::Mosaic {
                rect: [16.0, 2.0, 32.0, 18.0],
                block_size: 8.0,
            },
        );
        let out = pixmap_to_rgba_image(&pixmap);
        let averaged = out.get_pixel(19, 10).0[0];
        assert!(
            averaged > 0 && averaged < 255,
            "expected mosaic average at boundary, got {averaged}"
        );
        assert_eq!(
            out.get_pixel(2, 10).0[0],
            0,
            "outside left must stay untouched"
        );
        assert_eq!(
            out.get_pixel(35, 10).0[0],
            255,
            "outside right must stay untouched"
        );
    }

    #[test]
    fn render_text_card_produces_non_empty_card_with_ink() {
        let card = render_text_card("Slate Text Card\n第二行测试");
        assert!(card.width() >= 220 && card.height() >= 76);
        let has_dark_ink = card
            .pixels()
            .any(|p| p.0[0] < 60 && p.0[1] < 60 && p.0[2] < 60 && p.0[3] == 255);
        assert!(has_dark_ink, "expected rendered dark text pixels on card");
    }

    #[test]
    fn render_text_card_renders_structured_table_card() {
        let card = render_text_card("字段\t数值\t状态\n内存\t128\t正常\n延迟\t12\t正常");
        assert!(card.width() >= 240 && card.height() >= 120);
        let has_dark_ink = card
            .pixels()
            .any(|p| p.0[0] < 60 && p.0[1] < 60 && p.0[2] < 60 && p.0[3] == 255);
        assert!(has_dark_ink, "expected rendered dark table ink");
    }

    #[test]
    fn decode_animated_gif_bytes_preserves_frames_bgra_and_clamps_zero_delay() {
        let mut gif_bytes = Vec::new();
        {
            let mut encoder = image::codecs::gif::GifEncoder::new(&mut gif_bytes);
            let f1 = image::Frame::from_parts(
                RgbaImage::from_pixel(4, 4, image::Rgba([255, 0, 0, 255])),
                0,
                0,
                Delay::from_numer_denom_ms(0, 1),
            );
            let f2 = image::Frame::from_parts(
                RgbaImage::from_pixel(4, 4, image::Rgba([0, 255, 0, 255])),
                0,
                0,
                Delay::from_numer_denom_ms(80, 1),
            );
            encoder.encode_frames([f1, f2]).unwrap();
        }

        assert!(is_gif_magic(&gif_bytes));
        let rendered = decode_animated_gif_bytes(&gif_bytes).expect("animated gif decoded");
        assert_eq!(rendered.frame_count(), 2);
        // Frame 0 red [255, 0, 0, 255] maps to premultiplied BGRA [0, 0, 255, 255]
        let p0 = &rendered.as_bytes(0).unwrap()[0..4];
        assert_eq!(p0, &[0, 0, 255, 255]);
        assert!(
            std::time::Duration::from(rendered.delay(0)) >= std::time::Duration::from_millis(100)
        );
        assert_eq!(
            std::time::Duration::from(rendered.delay(1)),
            std::time::Duration::from_millis(80)
        );
    }

    #[test]
    fn decode_animated_gif_bytes_returns_none_for_single_frame_or_non_gif() {
        let mut single_gif = Vec::new();
        {
            let mut encoder = image::codecs::gif::GifEncoder::new(&mut single_gif);
            encoder
                .encode_frame(image::Frame::new(RgbaImage::from_pixel(
                    2,
                    2,
                    image::Rgba([10, 20, 30, 255]),
                )))
                .unwrap();
        }
        assert!(decode_animated_gif_bytes(&single_gif).is_none());
        assert!(decode_animated_gif_bytes(b"not a gif").is_none());
    }

    #[test]
    fn composed_image_auto_expands_canvas_when_annotation_overflows() {
        let base = Arc::new(RgbaImage::from_pixel(
            100,
            80,
            image::Rgba([250, 250, 250, 255]),
        ));
        let anns = vec![Annotation::Arrow {
            start: gpui::Point::new(50.0, 40.0),
            end: gpui::Point::new(130.0, 100.0),
            color: [230, 40, 40, 255],
            width: 4.0,
            style: ArrowStyle::Curved,
        }];
        let out = render_composed_image(&base, &anns);
        assert!(
            out.width() >= 130,
            "expected expanded width >= 130, got {}",
            out.width()
        );
        assert!(
            out.height() >= 100,
            "expected expanded height >= 100, got {}",
            out.height()
        );
    }

    #[test]
    fn beautify_config_honors_aspect_ratio_and_combine_joins_cleanly() {
        let a = RgbaImage::from_pixel(60, 40, image::Rgba([220, 60, 60, 255]));
        let b = RgbaImage::from_pixel(50, 30, image::Rgba([60, 120, 220, 255]));
        let joined_r = combine_images(&a, &b, CombineSide::Right, 10);
        assert_eq!(joined_r.dimensions(), (120, 40));
        let joined_b = combine_images(&a, &b, CombineSide::Bottom, 10);
        assert_eq!(joined_b.dimensions(), (60, 80));

        let mut cfg = BeautifyConfig::from_preset(BeautifyPreset::Porcelain);
        cfg.aspect = BeautifyAspect::Square;
        cfg.align = (2, 0);
        let sq = beautify_image_with_config(&a, cfg);
        assert_eq!(
            sq.width(),
            sq.height(),
            "Square aspect must produce equal dimensions"
        );
    }

    #[test]
    fn hover_and_selection_overlays_paint_accent_feedback_and_hot_handles() {
        let mut hover_pm = Pixmap::new(120, 90).unwrap();
        let rect_ann = Annotation::Rectangle {
            start: gpui::Point::new(20.0, 20.0),
            end: gpui::Point::new(100.0, 70.0),
            color: [220, 40, 40, 255],
            width: 3.0,
        };
        render_annotation_hover(&mut hover_pm, &rect_ann, 1.0, 0x1D63B8);
        assert!(
            hover_pm.pixels().iter().any(|p| p.alpha() > 0),
            "hover halo should paint translucent pixels around hovered shape"
        );

        let mut cold_pm = Pixmap::new(120, 90).unwrap();
        let mut hot_pm = Pixmap::new(120, 90).unwrap();
        render_annotation_selection_with_style(&mut cold_pm, &rect_ann, 1.0, 0x1D63B8, None);
        render_annotation_selection_with_style(
            &mut hot_pm,
            &rect_ann,
            1.0,
            0x1D63B8,
            Some(AnnotationHandle::TopLeft),
        );
        let (_, tl_pt) = rect_ann
            .handles()
            .into_iter()
            .find(|(h, _)| *h == AnnotationHandle::TopLeft)
            .unwrap();
        let (hx, hy) = (tl_pt.x.round() as u32, tl_pt.y.round() as u32);
        let sample_hot = hot_pm.pixel(hx, hy).unwrap();
        let sample_cold = cold_pm.pixel(hx, hy).unwrap();
        assert_ne!(sample_hot, sample_cold);
        assert!(sample_hot.blue() > sample_hot.red());
    }
}
