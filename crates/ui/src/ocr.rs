//! Built-in PaddleOCR (MNN) text recognition via `ocr-rs` with EN/ZH translation.

use anyhow::{Context, Result};
use image::{DynamicImage, RgbaImage};
use ocr_rs::{DetOptions, OcrEngine, OcrEngineConfig, OcrResult_};
use serde_json::Value;
use std::collections::HashSet;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub const DEFAULT_MODEL_BASE_URL: &str =
    "https://raw.githubusercontent.com/zibo-chen/ocr-rs/v2.4.1/models";

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OcrModelPreset {
    V6Medium,
    V6Small,
    V6Tiny,
}

impl OcrModelPreset {
    pub const ALL: [Self; 3] = [Self::V6Medium, Self::V6Small, Self::V6Tiny];

    pub fn id(self) -> &'static str {
        match self {
            Self::V6Medium => "v6-medium",
            Self::V6Small => "v6-small",
            Self::V6Tiny => "v6-tiny",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::V6Medium => "PP-OCRv6 Medium",
            Self::V6Small => "PP-OCRv6 Small",
            Self::V6Tiny => "PP-OCRv6 Tiny",
        }
    }

    pub fn subtitle(self) -> &'static str {
        match self {
            Self::V6Medium => "高精度 · 约 70 MB",
            Self::V6Small => "均衡 · 约 16 MB",
            Self::V6Tiny => "极速轻量 · 约 3 MB",
        }
    }

    pub fn filenames(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::V6Medium => (
                "PP-OCRv6_medium_det.mnn",
                "PP-OCRv6_medium_rec.mnn",
                "ppocr_keys_v6_medium.txt",
            ),
            Self::V6Small => (
                "PP-OCRv6_small_det.mnn",
                "PP-OCRv6_small_rec.mnn",
                "ppocr_keys_v6_small.txt",
            ),
            Self::V6Tiny => (
                "PP-OCRv6_tiny_det.mnn",
                "PP-OCRv6_tiny_rec.mnn",
                "ppocr_keys_v6_tiny.txt",
            ),
        }
    }

    pub fn from_id(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "v6-medium" => Some(Self::V6Medium),
            "v6-small" => Some(Self::V6Small),
            "v6-tiny" => Some(Self::V6Tiny),
            _ => None,
        }
    }

    pub fn cache_index(self) -> usize {
        match self {
            Self::V6Medium => 0,
            Self::V6Small => 1,
            Self::V6Tiny => 2,
        }
    }
}

fn default_model_priority() -> Vec<String> {
    OcrModelPreset::ALL
        .iter()
        .map(|preset| preset.id().to_string())
        .collect()
}

fn default_auto_download() -> bool {
    true
}

fn default_open_result_window() -> bool {
    false
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct OcrPreferences {
    pub model_priority: Vec<String>,
    pub auto_download: bool,
    pub open_result_window: bool,
}

impl Default for OcrPreferences {
    fn default() -> Self {
        Self {
            model_priority: default_model_priority(),
            auto_download: default_auto_download(),
            open_result_window: default_open_result_window(),
        }
    }
}

impl OcrPreferences {
    pub fn sanitize(&mut self) {
        let mut seen = HashSet::new();
        let mut normalized = Vec::new();
        for entry in &self.model_priority {
            if let Some(preset) = OcrModelPreset::from_id(entry)
                && seen.insert(preset)
            {
                normalized.push(preset.id().to_string());
            }
        }
        if normalized.is_empty() {
            normalized = default_model_priority();
        }
        self.model_priority = normalized;
    }

    pub fn resolved_priority(&self) -> Vec<OcrModelPreset> {
        let mut seen = HashSet::new();
        let mut resolved = Vec::new();
        for entry in &self.model_priority {
            if let Some(preset) = OcrModelPreset::from_id(entry)
                && seen.insert(preset)
            {
                resolved.push(preset);
            }
        }
        if resolved.is_empty() {
            return OcrModelPreset::ALL.to_vec();
        }
        resolved
    }

    pub fn ordered_all_presets(&self) -> Vec<OcrModelPreset> {
        let mut ordered = self.resolved_priority();
        for preset in OcrModelPreset::ALL {
            if !ordered.contains(&preset) {
                ordered.push(preset);
            }
        }
        ordered
    }

    pub fn primary_preset(&self) -> OcrModelPreset {
        self.resolved_priority()
            .into_iter()
            .next()
            .unwrap_or(OcrModelPreset::V6Medium)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OcrModelPaths {
    pub det: PathBuf,
    pub rec: PathBuf,
    pub keys: PathBuf,
}

pub fn default_models_dir() -> Result<PathBuf> {
    if let Some(env_dir) = std::env::var_os("SLATE_OCR_MODELS_DIR")
        && !env_dir.is_empty()
    {
        return Ok(PathBuf::from(env_dir));
    }
    Ok(slate_core::paths::data_dir()
        .context("无法定位用户本地数据目录 (~/.local/share)")?
        .join("models"))
}

fn model_search_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(env_dir) = std::env::var_os("SLATE_OCR_MODELS_DIR")
        && !env_dir.is_empty()
    {
        dirs.push(PathBuf::from(env_dir));
    }
    if let Some(data_dir) = slate_core::paths::data_dir() {
        dirs.push(data_dir.join("models"));
    }
    dirs
}

fn find_preset_in_dir(dir: &Path, preset: OcrModelPreset) -> Option<OcrModelPaths> {
    if !dir.is_dir() {
        return None;
    }
    let (det_name, rec_name, keys_name) = preset.filenames();
    let det = dir.join(det_name);
    let rec = dir.join(rec_name);
    let keys = dir.join(keys_name);
    if det.is_file() && rec.is_file() && keys.is_file() {
        Some(OcrModelPaths { det, rec, keys })
    } else {
        None
    }
}

fn find_generic_models_in_dir(dir: &Path) -> Option<OcrModelPaths> {
    if !dir.is_dir() {
        return None;
    }
    let mut det: Option<PathBuf> = None;
    let mut rec: Option<PathBuf> = None;
    let mut keys: Option<PathBuf> = None;
    let Ok(entries) = fs::read_dir(dir) else {
        return None;
    };
    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();
    for path in paths {
        if !path.is_file() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        let lower = name.to_ascii_lowercase();
        if det.is_none() && lower.ends_with("_det.mnn") {
            det = Some(path);
        } else if rec.is_none() && lower.ends_with("_rec.mnn") {
            rec = Some(path);
        } else if keys.is_none() && lower.contains("keys") && lower.ends_with(".txt") {
            keys = Some(path);
        }
    }

    match (det, rec, keys) {
        (Some(det), Some(rec), Some(keys)) => Some(OcrModelPaths { det, rec, keys }),
        _ => None,
    }
}

fn discover_models_in_dirs_for(dirs: &[PathBuf], prefs: &OcrPreferences) -> Option<OcrModelPaths> {
    for preset in prefs.resolved_priority() {
        for dir in dirs {
            if let Some(found) = find_preset_in_dir(dir, preset) {
                return Some(found);
            }
        }
    }
    for dir in dirs {
        if let Some(found) = find_generic_models_in_dir(dir) {
            return Some(found);
        }
    }
    None
}

/// Discovers PP-OCR MNN model triplets from `SLATE_OCR_MODELS_DIR` or
/// `~/.local/share/slate/models` using the given priority order.
pub fn discover_models_for(prefs: &OcrPreferences) -> Option<OcrModelPaths> {
    let dirs = model_search_dirs();
    discover_models_in_dirs_for(&dirs, prefs)
}

pub fn discover_models() -> Option<OcrModelPaths> {
    discover_models_for(&OcrPreferences::default())
}

fn binary_in_path(name: &str) -> bool {
    let Some(paths) = std::env::var_os("PATH") else {
        return false;
    };
    let with_suffix = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    std::env::split_paths(&paths)
        .any(|dir| dir.join(&with_suffix).is_file() || dir.join(name).is_file())
}

pub fn downloader_available() -> bool {
    binary_in_path("curl")
}

pub fn is_preset_installed(preset: OcrModelPreset) -> bool {
    model_search_dirs()
        .iter()
        .any(|dir| find_preset_in_dir(dir, preset).is_some())
}

pub fn delete_preset_files(preset: OcrModelPreset) -> Result<()> {
    let dir = default_models_dir()?;
    let (det_name, rec_name, keys_name) = preset.filenames();
    for name in [det_name, rec_name, keys_name] {
        let path = dir.join(name);
        match fs::remove_file(&path) {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => {
                return Err(err).with_context(|| format!("删除模型文件失败: {}", path.display()));
            }
        }
    }
    Ok(())
}

pub fn download_preset(preset: OcrModelPreset) -> Result<OcrModelPaths> {
    let dir = default_models_dir()?;
    let base_url = std::env::var("SLATE_OCR_BASE_URL")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_MODEL_BASE_URL.to_string());
    let base_url = base_url.trim_end_matches('/');
    download_preset_to_dir(preset, &dir, base_url)
}

pub(crate) fn download_preset_to_dir(
    preset: OcrModelPreset,
    dir: &Path,
    base_url: &str,
) -> Result<OcrModelPaths> {
    fs::create_dir_all(dir).with_context(|| format!("创建 OCR 模型目录失败: {}", dir.display()))?;
    let (det_name, rec_name, keys_name) = preset.filenames();
    let base = base_url.trim_end_matches('/');
    let pid = std::process::id();

    for (filename, min_bytes) in [
        (det_name, 10_000u64),
        (rec_name, 10_000u64),
        (keys_name, 1_000u64),
    ] {
        let final_path = dir.join(filename);
        if final_path
            .metadata()
            .is_ok_and(|meta| meta.is_file() && meta.len() >= min_bytes)
        {
            continue;
        }

        use std::sync::atomic::{AtomicU64, Ordering};
        static DL_SEQ: AtomicU64 = AtomicU64::new(0);
        let seq = DL_SEQ.fetch_add(1, Ordering::Relaxed);
        let part_path = dir.join(format!(".{filename}.part.{pid}.{seq}"));
        let hdr_path = dir.join(format!(".{filename}.hdr.{pid}.{seq}"));
        let url = format!("{base}/{filename}");
        let mut cmd = Command::new("curl");
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let output = cmd
            .args([
                "-fsSL",
                "--retry",
                "2",
                "--connect-timeout",
                "15",
                "--max-time",
                "180",
                "-D",
            ])
            .arg(&hdr_path)
            .arg("-o")
            .arg(&part_path)
            .arg(&url)
            .stdin(Stdio::null())
            .output()
            .context("无法启动 curl 下载 OCR 模型")?;

        let expected_len = fs::read_to_string(&hdr_path)
            .ok()
            .and_then(|raw| parse_last_content_length(&raw));
        let _ = fs::remove_file(&hdr_path);

        if !output.status.success() {
            let _ = fs::remove_file(&part_path);
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            anyhow::bail!("下载 {filename} 失败: {stderr}");
        }

        let size = fs::metadata(&part_path)
            .with_context(|| format!("无法校验已下载文件: {}", part_path.display()))?
            .len();
        if size == 0 || size < min_bytes {
            let _ = fs::remove_file(&part_path);
            anyhow::bail!("下载的模型文件过小 ({size} B): {filename}");
        }
        if let Some(expected) = expected_len
            && expected > 0
            && size != expected
        {
            let _ = fs::remove_file(&part_path);
            anyhow::bail!("下载的模型文件不完整 ({size}/{expected} B): {filename}");
        }
        if let Ok(f) = fs::OpenOptions::new().write(true).open(&part_path) {
            let _ = f.sync_all();
        }

        fs::rename(&part_path, &final_path).with_context(|| {
            let _ = fs::remove_file(&part_path);
            format!("保存模型文件失败: {}", final_path.display())
        })?;
    }

    Ok(OcrModelPaths {
        det: dir.join(det_name),
        rec: dir.join(rec_name),
        keys: dir.join(keys_name),
    })
}

pub fn is_available_for(prefs: &OcrPreferences) -> bool {
    discover_models_for(prefs).is_some() || (prefs.auto_download && downloader_available())
}

pub fn is_available() -> bool {
    is_available_for(&OcrPreferences::default())
}

pub fn ensure_models_for(prefs: &OcrPreferences) -> Result<OcrModelPaths> {
    let dirs = model_search_dirs();
    // Prefer any already-installed model in user's priority order before triggering a 70 MB download.
    if let Some(found) = discover_models_in_dirs_for(&dirs, prefs) {
        return Ok(found);
    }

    let primary = prefs.primary_preset();
    if prefs.auto_download {
        return download_preset(primary);
    }

    anyhow::bail!("未找到 OCR 模型文件（请在设置中开启自动下载或手动下载模型）")
}

const OCR_EDGE_PAD: u32 = 16;
const OCR_DET_BOX_BORDER: u32 = 5;
const OCR_DET_MAX_SIDE_LEN: u32 = 1280;

#[derive(Debug, Clone, PartialEq)]
pub struct OcrRect {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl OcrRect {
    pub fn width(&self) -> f32 {
        (self.right - self.left).max(0.0)
    }

    pub fn height(&self) -> f32 {
        (self.bottom - self.top).max(0.0)
    }

    pub fn contains(&self, x: f32, y: f32, margin: f32) -> bool {
        x >= self.left - margin
            && x <= self.right + margin
            && y >= self.top - margin
            && y <= self.bottom + margin
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct OcrLine {
    pub text: String,
    pub rect: OcrRect,
    /// Approximate per-character `(left, right)` bounds in original image pixels.
    /// shortcut: proportional width weighting instead of CTC peak alignment; upgrade via RecModel::run_raw when exact glyph alignment is needed.
    pub char_spans: Vec<(f32, f32)>,
}

#[derive(Debug, Clone)]
struct OcrSpan {
    text: String,
    confidence: f32,
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
}

impl OcrSpan {
    #[allow(clippy::too_many_arguments)]
    fn unpad_rect(
        raw_left: f32,
        raw_top: f32,
        raw_w: f32,
        raw_h: f32,
        box_border: u32,
        edge_pad: u32,
        image_width: u32,
        image_height: u32,
    ) -> Option<(f32, f32, f32, f32)> {
        if image_width == 0 || image_height == 0 {
            return None;
        }
        let raw_w = raw_w.max(1.0);
        let raw_h = raw_h.max(1.0);
        // Undo DetModel::detect_expanded border so tight line spacing doesn't falsely overlap.
        let inset_x = (box_border as f32).min(((raw_w - 2.0) * 0.4).max(0.0));
        let inset_y = (box_border as f32).min(((raw_h - 2.0) * 0.4).max(0.0));
        let pad = edge_pad as f32;
        let max_x = image_width as f32;
        let max_y = image_height as f32;
        let left = (raw_left + inset_x - pad).clamp(0.0, max_x);
        let top = (raw_top + inset_y - pad).clamp(0.0, max_y);
        let right = (raw_left + raw_w - inset_x - pad).clamp(0.0, max_x);
        let bottom = (raw_top + raw_h - inset_y - pad).clamp(0.0, max_y);
        if right <= left || bottom <= top {
            return None;
        }
        Some((
            left,
            top,
            right.max(left + 1.0).min(max_x),
            bottom.max(top + 1.0).min(max_y),
        ))
    }

    fn from_ocr_result(
        item: OcrResult_,
        box_border: u32,
        edge_pad: u32,
        image_width: u32,
        image_height: u32,
    ) -> Option<Self> {
        let text = item.text.trim();
        if text.is_empty() {
            return None;
        }
        let rect = item.bbox.rect;
        let (left, top, right, bottom) = Self::unpad_rect(
            rect.left() as f32,
            rect.top() as f32,
            rect.width().max(1) as f32,
            rect.height().max(1) as f32,
            box_border,
            edge_pad,
            image_width,
            image_height,
        )?;
        Some(Self {
            text: text.to_string(),
            confidence: item.confidence,
            left,
            top,
            right,
            bottom,
        })
    }

    fn width(&self) -> f32 {
        (self.right - self.left).max(1.0)
    }

    fn height(&self) -> f32 {
        (self.bottom - self.top).max(1.0)
    }

    fn area(&self) -> f32 {
        self.width() * self.height()
    }

    fn center_y(&self) -> f32 {
        (self.top + self.bottom) * 0.5
    }
}

fn pad_image_replicate(image: &RgbaImage, pad: u32) -> RgbaImage {
    let (w, h) = image.dimensions();
    if pad == 0 || w == 0 || h == 0 {
        return image.clone();
    }
    let out_w = w + pad * 2;
    let out_h = h + pad * 2;
    let mut out = RgbaImage::new(out_w, out_h);
    let src = image.as_raw();
    let dst: &mut [u8] = out.as_mut();
    let row_bytes = (w as usize) * 4;
    let out_row_bytes = (out_w as usize) * 4;
    let pad_usize = pad as usize;

    for y in 0..out_h {
        let sy = y.saturating_sub(pad).min(h - 1) as usize;
        let src_row = &src[sy * row_bytes..(sy + 1) * row_bytes];
        let dst_row = &mut dst[y as usize * out_row_bytes..(y as usize + 1) * out_row_bytes];
        let left_px = &src_row[0..4];
        let right_px = &src_row[row_bytes - 4..row_bytes];
        for x in 0..pad_usize {
            dst_row[x * 4..(x + 1) * 4].copy_from_slice(left_px);
        }
        let mid_start = pad_usize * 4;
        dst_row[mid_start..mid_start + row_bytes].copy_from_slice(src_row);
        let right_start = mid_start + row_bytes;
        for x in 0..pad_usize {
            dst_row[right_start + x * 4..right_start + (x + 1) * 4].copy_from_slice(right_px);
        }
    }
    out
}

fn span_intersection_area(a: &OcrSpan, b: &OcrSpan) -> f32 {
    let x1 = a.left.max(b.left);
    let y1 = a.top.max(b.top);
    let x2 = a.right.min(b.right);
    let y2 = a.bottom.min(b.bottom);
    if x2 <= x1 || y2 <= y1 {
        0.0
    } else {
        (x2 - x1) * (y2 - y1)
    }
}

fn dedupe_overlapping_spans(mut spans: Vec<OcrSpan>) -> Vec<OcrSpan> {
    if spans.len() <= 1 {
        return spans;
    }
    spans.sort_by(|a, b| {
        b.confidence
            .total_cmp(&a.confidence)
            .then_with(|| b.area().total_cmp(&a.area()))
    });
    let mut kept: Vec<OcrSpan> = Vec::with_capacity(spans.len());
    for span in spans {
        let dup = kept.iter().any(|existing| {
            let inter = span_intersection_area(existing, &span);
            if inter <= 0.0 {
                return false;
            }
            let union = existing.area() + span.area() - inter;
            let iou = if union > 0.0 { inter / union } else { 0.0 };
            let contained = inter / span.area().max(1.0);
            iou >= 0.70 || contained >= 0.80
        });
        if !dup {
            kept.push(span);
        }
    }
    kept
}

fn horizontal_gap(a: &OcrSpan, b: &OcrSpan) -> f32 {
    if a.right < b.left {
        b.left - a.right
    } else if b.right < a.left {
        a.left - b.right
    } else {
        0.0
    }
}

fn horizontal_overlap_ratio(a: &OcrSpan, b: &OcrSpan) -> f32 {
    let overlap = (a.right.min(b.right) - a.left.max(b.left)).max(0.0);
    overlap / a.width().min(b.width()).max(1.0)
}

fn same_visual_line(anchor: &OcrSpan, candidate: &OcrSpan) -> bool {
    let min_h = anchor.height().min(candidate.height()).max(1.0);
    let max_h = anchor.height().max(candidate.height()).max(1.0);
    let tiny_punct = anchor.text.chars().count() <= 2 || candidate.text.chars().count() <= 2;
    if !tiny_punct && max_h / min_h > 2.6 {
        return false;
    }
    let v_overlap = (anchor.bottom.min(candidate.bottom) - anchor.top.max(candidate.top)).max(0.0);
    let cy_diff = (anchor.center_y() - candidate.center_y()).abs();
    v_overlap / min_h >= 0.45 && cy_diff <= 0.55 * max_h
}

fn is_cjk_or_fullwidth(ch: char) -> bool {
    matches!(
        ch,
        '\u{3000}'..='\u{30FF}'
            | '\u{3400}'..='\u{4DBF}'
            | '\u{4E00}'..='\u{9FFF}'
            | '\u{AC00}'..='\u{D7AF}'
            | '\u{FF01}'..='\u{FF60}'
            | '\u{FFE0}'..='\u{FFE6}'
            | '‘' | '’' | '“' | '”' | '—' | '…' | '·'
    )
}

fn is_cjk_trailing_punct(ch: char) -> bool {
    matches!(
        ch,
        '，' | '。'
            | '！'
            | '？'
            | '：'
            | '；'
            | '、'
            | '）'
            | '】'
            | '》'
            | '」'
            | '』'
            | '”'
            | '’'
    )
}

fn should_insert_space_between(prev: &OcrSpan, next: &OcrSpan) -> bool {
    let Some(last_ch) = prev.text.chars().last() else {
        return false;
    };
    let Some(first_ch) = next.text.chars().next() else {
        return false;
    };
    let gap = next.left - prev.right;
    let line_h = ((prev.height() + next.height()) * 0.5).max(1.0);

    // Wide visual separation (e.g. table/setting columns) always keeps a space.
    if gap > line_h * 0.75 {
        return true;
    }

    let prev_cjk = is_cjk_or_fullwidth(last_ch);
    let next_cjk = is_cjk_or_fullwidth(first_ch);
    if prev_cjk && next_cjk {
        // Full-width trailing punctuation already carries ~0.5em blank space in its glyph box.
        if is_cjk_trailing_punct(last_ch) {
            return false;
        }
        return gap > line_h * 0.45;
    }
    if prev_cjk || next_cjk {
        return gap > line_h * 0.22;
    }

    let tight_join_after = matches!(
        last_ch,
        '(' | '[' | '{' | '/' | '\\' | '@' | '#' | '$' | '~' | '-' | '_' | '.' | ':'
    );
    let tight_join_before = matches!(
        first_ch,
        ',' | '.' | ';' | ':' | '!' | '?' | ')' | ']' | '}' | '%' | '/' | '\\' | '-' | '_'
    );
    if gap <= line_h * 0.14 && (tight_join_after || tight_join_before) {
        return false;
    }
    if gap <= 0.0 && last_ch.is_ascii_alphanumeric() && first_ch.is_ascii_alphanumeric() {
        return false;
    }
    true
}

fn char_width_weight(ch: char) -> f32 {
    if is_cjk_or_fullwidth(ch) {
        1.0
    } else if ch.is_whitespace() {
        0.32
    } else if matches!(
        ch,
        'i' | 'l'
            | 'I'
            | '1'
            | '.'
            | ','
            | ':'
            | ';'
            | '!'
            | '|'
            | '\''
            | '`'
            | '('
            | ')'
            | '['
            | ']'
            | '-'
            | '/'
    ) {
        0.38
    } else if matches!(ch, 'm' | 'w' | 'M' | 'W' | '@' | '%' | '#' | '&') {
        0.78
    } else if ch.is_ascii_uppercase() || ch.is_ascii_digit() {
        0.62
    } else {
        0.54
    }
}

fn estimate_char_spans(text: &str, left: f32, right: f32) -> Vec<(f32, f32)> {
    let weights: Vec<f32> = text.chars().map(char_width_weight).collect();
    if weights.is_empty() {
        return Vec::new();
    }
    let total: f32 = weights.iter().sum::<f32>().max(f32::EPSILON);
    let width = (right - left).max(0.0);
    let mut cursor = left;
    let mut spans = Vec::with_capacity(weights.len());
    for (idx, w) in weights.iter().enumerate() {
        let next = if idx + 1 == weights.len() {
            right
        } else {
            cursor + width * (*w / total)
        };
        spans.push((cursor, next.max(cursor)));
        cursor = next;
    }
    spans
}

fn merge_ocr_spans_into_lines_with_coords(spans: Vec<OcrSpan>) -> Vec<OcrLine> {
    let mut spans = dedupe_overlapping_spans(spans);
    if spans.is_empty() {
        return Vec::new();
    }

    // Sort by vertical center then left edge so lines cluster top-to-bottom reliably.
    spans.sort_by(|a, b| {
        a.center_y()
            .total_cmp(&b.center_y())
            .then_with(|| a.left.total_cmp(&b.left))
    });

    let mut grouped: Vec<Vec<OcrSpan>> = Vec::new();
    for span in spans {
        let mut best_line: Option<(usize, f32)> = None;
        for (idx, line) in grouped.iter().enumerate() {
            // Two fragments on the same visual line sit side-by-side, never stacked over the same X span.
            if line
                .iter()
                .any(|existing| horizontal_overlap_ratio(existing, &span) > 0.45)
            {
                continue;
            }
            let Some(neighbor) = line
                .iter()
                .min_by(|a, b| horizontal_gap(a, &span).total_cmp(&horizontal_gap(b, &span)))
            else {
                continue;
            };
            if same_visual_line(neighbor, &span) {
                let score = (neighbor.center_y() - span.center_y()).abs();
                if best_line.is_none_or(|(_, best_score)| score < best_score) {
                    best_line = Some((idx, score));
                }
            }
        }
        if let Some((idx, _)) = best_line {
            grouped[idx].push(span);
        } else {
            grouped.push(vec![span]);
        }
    }

    for line in &mut grouped {
        line.sort_by(|a, b| {
            a.left
                .total_cmp(&b.left)
                .then_with(|| a.top.total_cmp(&b.top))
        });
    }

    grouped.sort_by(|a, b| {
        let ay = a.iter().map(OcrSpan::center_y).sum::<f32>() / a.len() as f32;
        let by = b.iter().map(OcrSpan::center_y).sum::<f32>() / b.len() as f32;
        ay.total_cmp(&by).then_with(|| {
            let ax = a.first().map_or(0.0, |s| s.left);
            let bx = b.first().map_or(0.0, |s| s.left);
            ax.total_cmp(&bx)
        })
    });

    grouped
        .into_iter()
        .map(|line| {
            let mut text = String::new();
            let mut char_spans = Vec::new();
            let mut left = f32::INFINITY;
            let mut top = f32::INFINITY;
            let mut right = f32::NEG_INFINITY;
            let mut bottom = f32::NEG_INFINITY;
            for (idx, span) in line.iter().enumerate() {
                if idx > 0 && should_insert_space_between(&line[idx - 1], span) {
                    text.push(' ');
                    let gap_l = line[idx - 1].right.min(span.left);
                    let gap_r = line[idx - 1].right.max(span.left);
                    char_spans.push((gap_l, gap_r));
                }
                text.push_str(&span.text);
                char_spans.extend(estimate_char_spans(&span.text, span.left, span.right));
                left = left.min(span.left);
                top = top.min(span.top);
                right = right.max(span.right);
                bottom = bottom.max(span.bottom);
            }
            OcrLine {
                text,
                rect: OcrRect {
                    left,
                    top,
                    right,
                    bottom,
                },
                char_spans,
            }
        })
        .filter(|line| !line.text.is_empty())
        .collect()
}

#[cfg(test)]
fn merge_ocr_spans_into_lines(spans: Vec<OcrSpan>) -> Vec<String> {
    merge_ocr_spans_into_lines_with_coords(spans)
        .into_iter()
        .map(|line| line.text)
        .collect()
}

pub fn recognize_lines_with_prefs(
    image: &RgbaImage,
    prefs: &OcrPreferences,
) -> Result<Vec<OcrLine>> {
    if image.width() == 0 || image.height() == 0 {
        return Ok(Vec::new());
    }
    let models = ensure_models_for(prefs)?;
    let threads = std::thread::available_parallelism()
        .map(|n| n.get().clamp(2, 8) as i32)
        .unwrap_or(4);
    let det_options = DetOptions::default()
        .with_max_side_len(OCR_DET_MAX_SIDE_LEN)
        .with_box_border(OCR_DET_BOX_BORDER);
    let cfg = OcrEngineConfig::new()
        .with_threads(threads)
        .with_det_options(det_options);
    // Keep engine scoped to this call so MNN weights (~170-290 MB) release right after inference.
    let engine = OcrEngine::new(&models.det, &models.rec, &models.keys, Some(cfg))
        .map_err(|e| anyhow::anyhow!("初始化 OCR 引擎失败: {e}"))?;

    // Edge-replicate tight crops so DBNet has clean background margin around border-touching text.
    let padded = pad_image_replicate(image, OCR_EDGE_PAD);
    let dyn_img = DynamicImage::ImageRgba8(padded);
    let results = engine
        .recognize(&dyn_img)
        .map_err(|e| anyhow::anyhow!("OCR 识别失败: {e}"))?;

    let spans: Vec<OcrSpan> = results
        .into_iter()
        .filter_map(|item| {
            OcrSpan::from_ocr_result(
                item,
                OCR_DET_BOX_BORDER,
                OCR_EDGE_PAD,
                image.width(),
                image.height(),
            )
        })
        .collect();
    Ok(merge_ocr_spans_into_lines_with_coords(spans))
}

pub fn recognize_image_with_prefs(
    image: &RgbaImage,
    prefs: &OcrPreferences,
) -> Result<Vec<String>> {
    Ok(recognize_lines_with_prefs(image, prefs)?
        .into_iter()
        .map(|line| line.text)
        .collect())
}

pub fn recognize_image(image: &RgbaImage) -> Result<Vec<String>> {
    recognize_image_with_prefs(image, &OcrPreferences::default())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TranslateDirection {
    #[default]
    Auto,
    ToZh,
    ToEn,
}

impl TranslateDirection {
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "自动互译",
            Self::ToZh => "译为中文",
            Self::ToEn => "译为英文",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Auto => Self::ToZh,
            Self::ToZh => Self::ToEn,
            Self::ToEn => Self::Auto,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranslateResult {
    pub text: String,
    pub source_lang: Option<String>,
    pub target_lang: &'static str,
    pub provider: &'static str,
}

impl TranslateResult {
    pub fn badge_label(&self) -> String {
        let dir = match self.target_lang {
            "zh" => "→ 中文",
            _ => "→ 英文",
        };
        if let Some(src) = self.source_lang.as_deref() {
            let src_short = if src.starts_with("zh") {
                "中"
            } else if src == "en" {
                "英"
            } else {
                src
            };
            format!("译文 · {src_short} {dir}")
        } else {
            format!("译文 · {dir}")
        }
    }
}

pub fn is_translator_available() -> bool {
    downloader_available()
}

pub fn choose_translate_target(text: &str) -> &'static str {
    let mut cjk_count = 0usize;
    let mut latin_count = 0usize;
    for ch in text.chars() {
        if ('\u{4E00}'..='\u{9FFF}').contains(&ch) || ('\u{3400}'..='\u{4DBF}').contains(&ch) {
            cjk_count += 1;
        } else if ch.is_ascii_alphabetic() {
            latin_count += 1;
        }
    }
    // Weight Han characters higher since mixed English text with a few CJK terms should become Chinese.
    if cjk_count > 0 && cjk_count.saturating_mul(3) >= latin_count {
        "en"
    } else {
        "zh"
    }
}

pub fn resolve_translate_target(text: &str, direction: TranslateDirection) -> &'static str {
    match direction {
        TranslateDirection::Auto => choose_translate_target(text),
        TranslateDirection::ToZh => "zh",
        TranslateDirection::ToEn => "en",
    }
}

pub fn translate_text_with_direction(
    text: &str,
    direction: TranslateDirection,
) -> Result<TranslateResult> {
    let trimmed = text.trim();
    anyhow::ensure!(!trimmed.is_empty(), "待翻译内容为空");
    anyhow::ensure!(
        downloader_available(),
        "未找到 curl，无法调用 Google 翻译服务"
    );

    let target = resolve_translate_target(trimmed, direction);
    match translate_via_google(trimmed, target) {
        Ok(mut res) => {
            if direction == TranslateDirection::Auto && should_flip_auto_target(trimmed, &res) {
                let flipped = if target == "zh" { "en" } else { "zh" };
                if let Ok(retry) = translate_via_google(trimmed, flipped) {
                    res = retry;
                }
            }
            Ok(res)
        }
        Err(google_err) => translate_via_mymemory(trimmed, target)
            .map_err(|mm_err| anyhow::anyhow!("{google_err}；备用接口失败: {mm_err}")),
    }
}

fn should_flip_auto_target(source: &str, res: &TranslateResult) -> bool {
    let Some(detected) = res.source_lang.as_deref() else {
        return false;
    };
    let same_family = (res.target_lang == "zh" && detected.starts_with("zh"))
        || (res.target_lang == "en" && detected == "en");
    same_family && res.text.trim() == source.trim()
}

fn form_urlencode_field(key: &str, value: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(key.len() + value.len() * 2 + 2);
    out.extend_from_slice(key.as_bytes());
    out.push(b'=');
    for &b in value.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b),
            b' ' => out.push(b'+'),
            _ => {
                const HEX: &[u8; 16] = b"0123456789ABCDEF";
                out.push(b'%');
                out.push(HEX[(b >> 4) as usize]);
                out.push(HEX[(b & 0x0F) as usize]);
            }
        }
    }
    out
}

fn run_curl_post(url: &str, body: &[u8]) -> Result<String> {
    let mut cmd = Command::new("curl");
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = cmd
        .args([
            "-fsSL",
            "--connect-timeout",
            "5",
            "--max-time",
            "12",
            "-X",
            "POST",
            "-H",
            "Content-Type: application/x-www-form-urlencoded; charset=utf-8",
            "--data-binary",
            "@-",
            url,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("无法启动 curl 发起翻译请求")?;

    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(body).context("写入翻译请求内容失败")?;
    }
    let output = child.wait_with_output().context("等待翻译请求返回失败")?;
    anyhow::ensure!(
        output.status.success(),
        "翻译请求失败: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn translate_via_google(text: &str, target: &'static str) -> Result<TranslateResult> {
    let tl = if target == "zh" { "zh-CN" } else { "en" };
    let url = format!(
        "https://translate.googleapis.com/translate_a/single?client=gtx&sl=auto&tl={tl}&dt=t"
    );
    let body = form_urlencode_field("q", text);
    let raw = run_curl_post(&url, &body)?;
    let (translated, source_lang) = parse_google_translate_json(&raw)?;
    Ok(TranslateResult {
        text: translated,
        source_lang,
        target_lang: target,
        provider: "google",
    })
}

fn parse_google_translate_json(raw: &str) -> Result<(String, Option<String>)> {
    let json: Value = serde_json::from_str(raw).context("解析翻译响应失败")?;
    let segments = json
        .get(0)
        .and_then(Value::as_array)
        .context("翻译响应缺少文本片段")?;
    let mut out = String::new();
    for seg in segments {
        if let Some(piece) = seg.get(0).and_then(Value::as_str) {
            out.push_str(piece);
        }
    }
    let trimmed = out.trim().to_string();
    anyhow::ensure!(!trimmed.is_empty(), "译文为空");
    let source_lang = json.get(2).and_then(Value::as_str).map(str::to_string);
    Ok((trimmed, source_lang))
}

fn translate_via_mymemory(text: &str, target: &'static str) -> Result<TranslateResult> {
    let pair = if target == "zh" {
        "en%7Czh-CN"
    } else {
        "zh-CN%7Cen"
    };
    let mut results = Vec::new();
    for chunk in split_text_for_chunked_translation(text, 450) {
        let mut query = Vec::from(b"langpair=".as_slice());
        query.extend_from_slice(pair.as_bytes());
        query.push(b'&');
        query.extend_from_slice(&form_urlencode_field("q", &chunk));
        let query_str = String::from_utf8(query).context("构造翻译参数失败")?;
        let url = format!("https://api.mymemory.translated.net/get?{query_str}");
        let mut cmd = Command::new("curl");
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let output = cmd
            .args(["-fsSL", "--connect-timeout", "5", "--max-time", "12", &url])
            .stdin(Stdio::null())
            .output()
            .context("无法启动 curl 发起备用翻译请求")?;
        anyhow::ensure!(
            output.status.success(),
            "备用翻译请求失败: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
        let raw = String::from_utf8_lossy(&output.stdout);
        results.push(parse_mymemory_translate_json(&raw)?);
    }
    Ok(TranslateResult {
        text: results.join("\n"),
        source_lang: None,
        target_lang: target,
        provider: "mymemory",
    })
}

fn parse_last_content_length(headers: &str) -> Option<u64> {
    headers
        .lines()
        .filter_map(|line| {
            let (k, v) = line.split_once(':')?;
            k.trim()
                .eq_ignore_ascii_case("content-length")
                .then(|| v.trim().parse::<u64>().ok())
                .flatten()
        })
        .next_back()
}

fn parse_mymemory_translate_json(raw: &str) -> Result<String> {
    let json: Value = serde_json::from_str(raw).context("解析备用翻译响应失败")?;
    let status = json
        .get("responseStatus")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    anyhow::ensure!(status == 200, "备用翻译接口返回状态码 {status}");
    let translated = json
        .pointer("/responseData/translatedText")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .context("备用译文为空")?;
    // MyMemory returns quota/validation errors inside translatedText even with HTTP/status 200.
    let upper = translated.to_ascii_uppercase();
    for marker in [
        "MYMEMORY WARNING",
        "QUERY LENGTH LIMIT",
        "PLEASE SELECT TWO DISTINCT LANGUAGES",
        "INVALID SOURCE LANGUAGE",
        "INVALID TARGET LANGUAGE",
        "YOU USED ALL AVAILABLE FREE TRANSLATIONS",
    ] {
        if upper.contains(marker) {
            anyhow::bail!("备用翻译接口返回错误: {translated}");
        }
    }
    Ok(translated.to_string())
}

fn split_text_for_chunked_translation(text: &str, max_bytes: usize) -> Vec<String> {
    let mut chunks = Vec::new();
    let mut current = String::new();
    for line in text.lines() {
        let line_len = line.len() + 1;
        if !current.is_empty() && current.len() + line_len > max_bytes {
            chunks.push(std::mem::take(&mut current));
        }
        if line.len() > max_bytes {
            if !current.is_empty() {
                chunks.push(std::mem::take(&mut current));
            }
            let mut slice_start = 0usize;
            for (idx, ch) in line.char_indices() {
                if idx > slice_start && idx - slice_start + ch.len_utf8() > max_bytes {
                    chunks.push(line[slice_start..idx].to_string());
                    slice_start = idx;
                }
            }
            if slice_start < line.len() {
                chunks.push(line[slice_start..].to_string());
            }
            continue;
        }
        if !current.is_empty() {
            current.push('\n');
        }
        current.push_str(line);
    }
    if !current.is_empty() {
        chunks.push(current);
    }
    chunks
}

/// Collapses whitespace/newlines into a compact single-line preview for notifications.
pub fn truncate_preview(text: &str, max_chars: usize) -> String {
    let normalized = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out = String::new();
    for (idx, ch) in normalized.chars().enumerate() {
        if idx >= max_chars {
            out.push('…');
            break;
        }
        out.push(ch);
    }
    out
}

/// Writes recognized OCR text into a private (0600) temp file under the runtime dir.
pub fn write_temp_text_file(text: &str) -> Result<PathBuf> {
    static NEXT_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let seq = NEXT_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp_dir = slate_core::paths::runtime_dir();
    fs::create_dir_all(&tmp_dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&tmp_dir, fs::Permissions::from_mode(0o700));
    }
    let tmp_path = tmp_dir.join(format!(
        "slate-ocr-{}-{stamp}-{seq}.txt",
        std::process::id()
    ));
    let mut opts = fs::OpenOptions::new();
    opts.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.open(&tmp_path)?;
    file.write_all(text.as_bytes())?;
    Ok(tmp_path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discover_models_respects_configured_priority() {
        let dir = tempfile::tempdir().unwrap();
        let models_dir = dir.path().join("models");
        fs::create_dir_all(&models_dir).unwrap();
        for preset in [OcrModelPreset::V6Small, OcrModelPreset::V6Medium] {
            let (det, rec, keys) = preset.filenames();
            fs::write(models_dir.join(det), b"det").unwrap();
            fs::write(models_dir.join(rec), b"rec").unwrap();
            fs::write(models_dir.join(keys), b"keys").unwrap();
        }

        let missing = dir.path().join("missing");
        let default_found = discover_models_in_dirs_for(
            &[missing.clone(), models_dir.clone()],
            &OcrPreferences::default(),
        )
        .unwrap();
        assert_eq!(
            default_found.det,
            models_dir.join("PP-OCRv6_medium_det.mnn")
        );

        let mut custom = OcrPreferences {
            model_priority: vec![
                "v6-small".into(),
                "V6-MEDIUM".into(),
                "unknown".into(),
                "v6-small".into(),
            ],
            auto_download: true,
            open_result_window: false,
        };
        custom.sanitize();
        assert_eq!(custom.model_priority, vec!["v6-small", "v6-medium"]);
        assert_eq!(
            custom.ordered_all_presets(),
            vec![
                OcrModelPreset::V6Small,
                OcrModelPreset::V6Medium,
                OcrModelPreset::V6Tiny,
            ]
        );

        let custom_found = discover_models_in_dirs_for(&[missing, models_dir], &custom).unwrap();
        assert_eq!(
            custom_found.det,
            dir.path().join("models/PP-OCRv6_small_det.mnn")
        );

        let generic_dir = dir.path().join("generic");
        fs::create_dir_all(&generic_dir).unwrap();
        fs::write(generic_dir.join("custom_det.mnn"), b"d").unwrap();
        fs::write(generic_dir.join("custom_rec.mnn"), b"r").unwrap();
        fs::write(generic_dir.join("dict_keys.txt"), b"k").unwrap();
        let generic = discover_models_in_dirs_for(
            std::slice::from_ref(&generic_dir),
            &OcrPreferences::default(),
        )
        .unwrap();
        assert_eq!(generic.det, generic_dir.join("custom_det.mnn"));
    }

    #[test]
    fn download_preset_to_dir_fetches_and_validates_files() {
        if !downloader_available() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let src_dir = tmp.path().join("remote");
        let dst_dir = tmp.path().join("local");
        fs::create_dir_all(&src_dir).unwrap();

        let (det, rec, keys) = OcrModelPreset::V6Tiny.filenames();
        fs::write(src_dir.join(det), vec![b'D'; 12_000]).unwrap();
        fs::write(src_dir.join(rec), vec![b'R'; 12_000]).unwrap();
        fs::write(src_dir.join(keys), vec![b'K'; 1_500]).unwrap();

        let base_url = format!("file://{}", src_dir.display());
        let downloaded =
            download_preset_to_dir(OcrModelPreset::V6Tiny, &dst_dir, &base_url).unwrap();
        assert_eq!(downloaded.det, dst_dir.join(det));
        assert_eq!(fs::metadata(&downloaded.det).unwrap().len(), 12_000);
        assert_eq!(fs::metadata(&downloaded.rec).unwrap().len(), 12_000);
        assert_eq!(fs::metadata(&downloaded.keys).unwrap().len(), 1_500);
        let leftovers: Vec<_> = fs::read_dir(&dst_dir)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().contains(".part."))
            .collect();
        assert!(leftovers.is_empty());

        let bad_dst = tmp.path().join("bad_local");
        fs::write(src_dir.join(det), b"tiny").unwrap();
        let err = download_preset_to_dir(OcrModelPreset::V6Tiny, &bad_dst, &base_url).unwrap_err();
        assert!(err.to_string().contains("过小"));
        let bad_leftovers: Vec<_> = fs::read_dir(&bad_dst)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().contains(".part."))
            .collect();
        assert!(bad_leftovers.is_empty());
    }

    #[test]
    fn choose_translate_target_switches_between_zh_and_en() {
        assert_eq!(choose_translate_target("你好 Slate"), "en");
        assert_eq!(choose_translate_target("Hello Slate 2026"), "zh");
        assert_eq!(
            choose_translate_target("The server returned 错误码 500 yesterday"),
            "zh"
        );
        assert_eq!(
            resolve_translate_target("你好", TranslateDirection::ToZh),
            "zh"
        );
        assert_eq!(
            resolve_translate_target("Hello", TranslateDirection::ToEn),
            "en"
        );
    }

    #[test]
    fn parse_google_and_mymemory_responses_and_urlencode() {
        let encoded = form_urlencode_field("q", "hello 世界\n100% ok");
        assert_eq!(
            String::from_utf8(encoded).unwrap(),
            "q=hello+%E4%B8%96%E7%95%8C%0A100%25+ok"
        );

        let google_raw =
            r#"[[["你好\n","hello\n",null,null,10],["世界","world",null,null,10]],null,"en"]"#;
        let (g_text, g_src) = parse_google_translate_json(google_raw).unwrap();
        assert_eq!(g_text, "你好\n世界");
        assert_eq!(g_src.as_deref(), Some("en"));

        let mm_raw = r#"{"responseStatus":200,"responseData":{"translatedText":"Hello world"}}"#;
        assert_eq!(
            parse_mymemory_translate_json(mm_raw).unwrap(),
            "Hello world"
        );
        assert!(parse_mymemory_translate_json(r#"{"responseStatus":403}"#).is_err());
        assert!(
            parse_mymemory_translate_json(
                r#"{"responseStatus":200,"responseData":{"translatedText":"MYMEMORY WARNING: YOU USED ALL AVAILABLE FREE TRANSLATIONS"}}"#
            )
            .is_err()
        );
        assert!(
            parse_mymemory_translate_json(
                r#"{"responseStatus":200,"responseData":{"translatedText":"QUERY LENGTH LIMIT EXCEEDED. MAX ALLOWED QUERY : 500 CHARS"}}"#
            )
            .is_err()
        );

        let parts = split_text_for_chunked_translation("line1\nline2\nline3", 8);
        assert_eq!(parts, vec!["line1", "line2", "line3"]);
    }

    #[test]
    fn merge_ocr_spans_groups_same_line_fragments_and_preserves_multiline_order() {
        let span = |text: &str, left: f32, top: f32, right: f32, bottom: f32| OcrSpan {
            text: text.to_string(),
            confidence: 0.98,
            left,
            top,
            right,
            bottom,
        };

        // Right-half box returned before left-half box on the same CJK line.
        let cjk_split = merge_ocr_spans_into_lines(vec![
            span("也会识别成分开的", 164.0, 18.0, 320.0, 40.0),
            span("为什么是一行，", 10.0, 20.0, 158.0, 40.0),
        ]);
        assert_eq!(cjk_split, vec!["为什么是一行，也会识别成分开的"]);

        // English words + tight path split + wide-gap UI row.
        let mixed = merge_ocr_spans_into_lines(vec![
            span("WEBM", 360.0, 62.0, 420.0, 82.0),
            span("录屏格式", 20.0, 62.0, 100.0, 82.0),
            span("MP4", 436.0, 62.0, 476.0, 82.0),
            span("/home/nana/", 120.0, 20.0, 230.0, 40.0),
            span("slate", 231.0, 20.0, 290.0, 40.0),
            span("sudo", 20.0, 20.0, 64.0, 40.0),
            span("install", 74.0, 20.0, 114.0, 40.0),
        ]);
        assert_eq!(
            mixed,
            vec!["sudo install /home/nana/slate", "录屏格式 WEBM MP4"]
        );

        // Tightly stacked lines must stay separate even with small vertical margin.
        let stacked = merge_ocr_spans_into_lines(vec![
            span("第二行内容", 20.0, 41.0, 140.0, 61.0),
            span("第一行内容", 20.0, 20.0, 140.0, 40.0),
            span("第三行内容", 20.0, 62.0, 140.0, 82.0),
        ]);
        assert_eq!(stacked, vec!["第一行内容", "第二行内容", "第三行内容"]);

        // Duplicate contained box is deduplicated.
        let deduped = merge_ocr_spans_into_lines(vec![
            OcrSpan {
                text: "Slate".to_string(),
                confidence: 0.99,
                left: 10.0,
                top: 10.0,
                right: 90.0,
                bottom: 34.0,
            },
            OcrSpan {
                text: "Hysh".to_string(),
                confidence: 0.80,
                left: 12.0,
                top: 11.0,
                right: 68.0,
                bottom: 33.0,
            },
        ]);
        assert_eq!(deduped, vec!["Slate"]);
    }

    #[test]
    fn ocr_coords_undo_padding_and_align_inserted_space_spans() {
        let rect = OcrSpan::unpad_rect(11.0, 11.0, 110.0, 34.0, 5, 16, 120, 40).unwrap();
        assert_eq!(rect, (0.0, 0.0, 100.0, 24.0));
        assert!(OcrSpan::unpad_rect(0.0, 0.0, 10.0, 10.0, 0, 16, 120, 40).is_none());

        let lines = merge_ocr_spans_into_lines_with_coords(vec![
            OcrSpan {
                text: "AB".to_string(),
                confidence: 0.99,
                left: 10.0,
                top: 20.0,
                right: 30.0,
                bottom: 40.0,
            },
            OcrSpan {
                text: "CD".to_string(),
                confidence: 0.99,
                left: 80.0,
                top: 20.0,
                right: 100.0,
                bottom: 40.0,
            },
        ]);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].text, "AB CD");
        assert_eq!(lines[0].char_spans.len(), 5);
        assert_eq!(lines[0].char_spans[2], (30.0, 80.0));
        assert_eq!(lines[0].rect.left, 10.0);
        assert_eq!(lines[0].rect.right, 100.0);
    }

    #[test]
    fn ocr_preview_and_temp_file_helpers() {
        let preview = truncate_preview("第一行\n  第二行\t第三行", 8);
        assert_eq!(preview, "第一行 第二行 …");
        assert_eq!(truncate_preview("hello\nworld", 20), "hello world");

        let legacy: OcrPreferences =
            serde_json::from_str(r#"{"model_priority":["v6-small"],"auto_download":false}"#)
                .unwrap();
        assert!(!legacy.open_result_window);
        assert!(!legacy.auto_download);

        let p1 = write_temp_text_file("line1\nline2").unwrap();
        let p2 = write_temp_text_file("line3").unwrap();
        assert_ne!(p1, p2);
        assert_eq!(fs::read_to_string(&p1).unwrap(), "line1\nline2");
        assert_eq!(fs::read_to_string(&p2).unwrap(), "line3");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&p1).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        let _ = fs::remove_file(p1);
        let _ = fs::remove_file(p2);
    }

    #[test]
    #[ignore = "requires local PP-OCR MNN models under ~/.local/share/slate/models"]
    fn live_ocr_recognizes_rendered_text_card() {
        let found = discover_models().expect("expected local OCR models");
        assert_eq!(
            found.det.file_name().and_then(|s| s.to_str()),
            Some("PP-OCRv6_medium_det.mnn")
        );
        let single_line =
            crate::renderer::render_text_card("文字识别为什么是一行 也会被拆开测试 2026");
        let single_out = recognize_image(&single_line).unwrap();
        assert_eq!(
            single_out.len(),
            1,
            "single visual line should stay on one line, got: {single_out:?}"
        );

        let img = crate::renderer::render_text_card("Hello Slate 2026\nOCR Test");
        let lines = recognize_image(&img).unwrap();
        assert_eq!(
            lines.len(),
            2,
            "two lines should stay as two lines, got: {lines:?}"
        );
        let joined = lines.join(" ");
        assert!(
            joined.contains("Slate") || joined.contains("Hello"),
            "unexpected OCR output: {joined:?}"
        );
    }
}
