use anyhow::{Context, Result};
use rayon::prelude::*;

// ── Configuration ────────────────────────────────────────────────────

/// Number of column groups for 1D sampling (3 regions × 3 columns each).
#[cfg(test)]
const COL_GROUPS: usize = 9;
/// Minimum overlap fraction for matching.
const MIN_OVERLAP_FRAC: f32 = 0.10;
/// Number of frames of history for velocity estimation.
#[cfg(test)]
const VELOCITY_HISTORY: usize = 5;
/// Acceptable match: SAD < threshold * this → reliable.
const RELIABLE_MULTIPLIER: f32 = 2.5;

// ── Helpers ──────────────────────────────────────────────────────────

/// Detect static top (Header) and bottom (Footer) borders by analyzing row variance across frames.
#[cfg(test)]
pub fn detect_static_borders(y_planes: &[&[u8]], w: usize, h: usize) -> (usize, usize) {
    if y_planes.len() < 2 || w == 0 || h == 0 {
        return (0, 0);
    }

    let max_header = h / 3;
    let max_footer = h / 3;

    // Check top rows
    let mut top_border = 0;
    for r in 0..max_header {
        let row_off = r * w;
        let mut row_diff = 0u64;
        let first_row = &y_planes[0][row_off..row_off + w];

        for plane in &y_planes[1..] {
            let other_row = &plane[row_off..row_off + w];
            for col in (0..w).step_by(2) {
                row_diff += (first_row[col] as i16 - other_row[col] as i16).unsigned_abs() as u64;
            }
        }
        let sampled_cols = w.div_ceil(2);
        let avg_diff = row_diff as f32 / ((y_planes.len() - 1) * sampled_cols) as f32;
        if avg_diff < 2.5 {
            top_border = r + 1;
        } else {
            break;
        }
    }

    // Check bottom rows
    let mut bottom_border = 0;
    for b in 0..max_footer {
        let r = h - 1 - b;
        let row_off = r * w;
        let mut row_diff = 0u64;
        let first_row = &y_planes[0][row_off..row_off + w];

        for plane in &y_planes[1..] {
            let other_row = &plane[row_off..row_off + w];
            for col in (0..w).step_by(2) {
                row_diff += (first_row[col] as i16 - other_row[col] as i16).unsigned_abs() as u64;
            }
        }
        let sampled_cols = w.div_ceil(2);
        let avg_diff = row_diff as f32 / ((y_planes.len() - 1) * sampled_cols) as f32;
        if avg_diff < 2.5 {
            bottom_border = b + 1;
        } else {
            break;
        }
    }

    (top_border, bottom_border)
}

/// Column sampling within active content bounds [top_border, H - bottom_border].
#[cfg(test)]
fn column_sample(
    gray: &[u8],
    w: usize,
    h: usize,
    top_border: usize,
    bottom_border: usize,
) -> Vec<f32> {
    let active_h = h.saturating_sub(top_border + bottom_border);
    if active_h == 0 {
        return Vec::new();
    }

    // Sample 9 evenly spaced 3px-wide strips across [10%..88%] of width,
    // staying clear of left margins and right-edge scrollbars.
    let left_margin = (w as f32) * 0.10;
    let span = (w as f32) * 0.78;
    let mut col_ranges = Vec::with_capacity(COL_GROUPS);
    for g in 0..COL_GROUPS {
        let frac = g as f32 / (COL_GROUPS.saturating_sub(1).max(1)) as f32;
        let center = (left_margin + span * frac).round() as usize;
        let start = center.saturating_sub(1).min(w.saturating_sub(3));
        let end = (start + 3).min(w);
        col_ranges.push((start, end));
    }

    let mut out = vec![0.0f32; active_h * COL_GROUPS];
    out.par_chunks_exact_mut(COL_GROUPS)
        .enumerate()
        .for_each(|(row_idx, row_out)| {
            let actual_row = top_border + row_idx;
            let row_base = actual_row * w;
            for g in 0..COL_GROUPS {
                let (start, end) = col_ranges[g];
                let mut sum: u32 = 0;
                let mut count: u32 = 0;
                for col in start..end {
                    sum += gray[row_base + col] as u32;
                    count += 1;
                }
                row_out[g] = if count > 0 {
                    sum as f32 / count as f32
                } else {
                    0.0
                };
            }
        });
    out
}

/// Generate ordered offset candidates centered on `predict`, expanding outward.
fn predict_offset_sequence(max: i32, predict: i32) -> Vec<i32> {
    if max < 1 {
        return vec![0];
    }
    let p = predict.clamp(-max, max);
    let mut offsets = Vec::with_capacity((2 * max + 1) as usize);
    offsets.push(0);
    offsets.push(p);
    let mut d = 1i32;
    while offsets.len() < (2 * max + 1) as usize {
        for &cand in &[p + d, p - d, d, -d] {
            if cand != 0 && cand.abs() <= max && !offsets.contains(&cand) {
                offsets.push(cand);
            }
        }
        d += 1;
    }
    offsets
}

/// 2D patch verification to eliminate line skipping and disambiguate top candidates.
#[cfg(test)]
fn verify_2d_mad(
    y_a: &[u8],
    y_b: &[u8],
    w: usize,
    active_h: usize,
    top_border: usize,
    off: i32,
) -> f32 {
    let (a_start, b_start, overlap) = if off > 0 {
        let o = off as usize;
        (o, 0, active_h - o)
    } else if off < 0 {
        let o = (-off) as usize;
        (0, o, active_h - o)
    } else {
        (0, 0, active_h)
    };

    if overlap < 10 {
        return 255.0;
    }

    let strip_count = 5;
    let strip_h = 8;
    let step = overlap / (strip_count + 1);

    let mut total_diff: u64 = 0;
    let mut total_pixels: usize = 0;

    for s in 1..=strip_count {
        let rel_row = s * step;
        if rel_row + strip_h > overlap {
            break;
        }
        let a_row_base = (top_border + a_start + rel_row) * w;
        let b_row_base = (top_border + b_start + rel_row) * w;

        for r in 0..strip_h {
            let row_a_start = a_row_base + r * w;
            let row_b_start = b_row_base + r * w;
            for col in (0..w).step_by(2) {
                total_diff += (y_a[row_a_start + col] as i16 - y_b[row_b_start + col] as i16)
                    .unsigned_abs() as u64;
                total_pixels += 1;
            }
        }
    }

    if total_pixels == 0 {
        255.0
    } else {
        total_diff as f32 / total_pixels as f32
    }
}

/// Coarse-to-Fine matching: 1D SAD candidates + 2D MAD verification.
#[cfg(test)]
struct FrameSample<'a> {
    cols: &'a [f32],
    y: &'a [u8],
}

#[cfg(test)]
struct MatchInput<'a> {
    previous: FrameSample<'a>,
    current: FrameSample<'a>,
    w: usize,
    active_h: usize,
    top_border: usize,
    predict: i32,
    min_overlap: usize,
    sad_threshold: f32,
    debug: bool,
}

#[cfg(test)]
fn match_columns(input: MatchInput<'_>) -> (i32, f32) {
    let MatchInput {
        previous,
        current,
        w,
        active_h,
        top_border,
        predict,
        min_overlap,
        sad_threshold,
        debug,
    } = input;
    let max = active_h.saturating_sub(min_overlap);
    if max < 1 {
        return (0, 255.0);
    }

    let offsets = predict_offset_sequence(max as i32, predict);
    let nc = COL_GROUPS;

    let mut min_1d_sad = 255.0f32;
    let mut candidates: Vec<(i32, f32)> = Vec::new();
    let mut stable_count: u32 = 0;

    for &off in &offsets {
        if off.unsigned_abs() as usize > max {
            continue;
        }

        let (a_start, b_start, overlap) = if off > 0 {
            let o = off as usize;
            (o, 0, active_h - o)
        } else if off < 0 {
            let o = (-off) as usize;
            (0, o, active_h - o)
        } else {
            (0, 0, active_h)
        };

        let mut sad = 0.0f64;
        for row in 0..overlap {
            let a_row = (a_start + row) * nc;
            let b_row = (b_start + row) * nc;
            for c in 0..nc {
                let diff = previous.cols[a_row + c] - current.cols[b_row + c];
                sad += (diff * diff) as f64;
            }
        }
        let avg = (sad / (overlap * nc) as f64).sqrt() as f32;

        if avg < min_1d_sad {
            min_1d_sad = avg;
            candidates.push((off, avg));
            if avg < sad_threshold {
                stable_count += 1;
                if stable_count > 8 {
                    break;
                }
            }
        } else if avg < min_1d_sad * 1.15 {
            candidates.push((off, avg));
        }

        if avg < sad_threshold * 0.1 {
            break;
        }
    }

    if candidates.is_empty() {
        return (0, 255.0);
    }

    candidates.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));
    candidates.truncate(5);

    let mut best: (i32, f32) = candidates[0];
    let mut best_2d_mad = verify_2d_mad(previous.y, current.y, w, active_h, top_border, best.0);

    for &(off, avg_1d) in candidates.iter().skip(1) {
        let mad_2d = verify_2d_mad(previous.y, current.y, w, active_h, top_border, off);
        if mad_2d < best_2d_mad * 0.95 {
            best_2d_mad = mad_2d;
            best = (off, avg_1d);
        }
    }

    if debug {
        eprintln!(
            "    col_match: best off={} 1d_sad={:.2} 2d_mad={:.2}",
            best.0, best.1, best_2d_mad
        );
    }
    best
}

/// Velocity estimation from match history.
#[cfg(test)]
fn estimate_velocity(history: &[(usize, i32, f32)]) -> Option<f32> {
    if history.len() < 2 {
        return None;
    }
    let recent = if history.len() > VELOCITY_HISTORY {
        &history[history.len() - VELOCITY_HISTORY..]
    } else {
        history
    };
    let first = recent[0];
    let last = recent[recent.len() - 1];
    let frame_diff = (last.0 - first.0) as f32;
    if frame_diff < 1.0 {
        return None;
    }
    Some(last.1 as f32 / frame_diff)
}

/// Decide how many frames to skip and predict the offset.
#[cfg(test)]
fn calc_skip_and_predict(
    history: &[(usize, i32, f32)],
    h: usize,
    max_skip: usize,
    target_overlap: f32,
) -> (usize, i32) {
    if history.is_empty() {
        return (1, 0);
    }

    let vel = estimate_velocity(history);
    match vel {
        None => (1, history.last().map(|h| h.1).unwrap_or(0)),
        Some(v) if v.abs() < 0.3 => (max_skip, history.last().map(|h| h.1).unwrap_or(0)),
        Some(v) => {
            let target_px = (h as f32 * target_overlap) as i32;
            let target = target_px.max(50);
            let abs_v = v.abs();
            let frames_needed = (target as f32 / abs_v).ceil() as usize;
            let step = frames_needed.clamp(1, max_skip);
            let pred = (step as f32 * v) as i32;
            (step, pred)
        }
    }
}

// The offline source adapter uses two passes: bounded border sampling, then
// incremental matching. Neither the matching engine nor its canvas owns ffmpeg.

use super::canvas::{Canvas, MAX_CANVAS_BYTES};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StitchUpdate {
    FirstFrame,
    Appended,
    NoProgress,
    NoMatch,
}

#[cfg(test)]
struct ReferenceFrame {
    gray: Vec<u8>,
    cols: Vec<f32>,
}

#[cfg(test)]
pub struct Stitcher {
    width: usize,
    height: usize,
    top: usize,
    bottom: usize,
    canvas: Canvas,
    previous: Option<ReferenceFrame>,
    header: Vec<u8>,
    footer: Vec<u8>,
    position: i64,
    history: Vec<(usize, i32, f32)>,
    frame_index: usize,
    next_match: usize,
    placed: usize,
    rejected: usize,
    sad_threshold: f32,
    max_skip: usize,
    target_overlap: f32,
    debug: bool,
}

#[cfg(test)]
impl Stitcher {
    pub fn new(
        width: usize,
        height: usize,
        borders: (usize, usize),
        config: &crate::config::Config,
        debug: bool,
    ) -> Result<Self> {
        let (top, bottom) = borders;
        anyhow::ensure!(
            config.longshot.sad_threshold.is_finite() && config.longshot.sad_threshold > 0.0,
            "longshot.sad_threshold must be finite and positive"
        );
        anyhow::ensure!(
            config.longshot.max_skip > 0
                && config.longshot.target_overlap.is_finite()
                && config.longshot.target_overlap > 0.0
                && config.longshot.target_overlap <= 1.0,
            "Invalid longshot skip/overlap settings"
        );
        anyhow::ensure!(
            top.checked_add(bottom).is_some_and(|sum| sum < height),
            "No active content after border detection"
        );
        Ok(Self {
            width,
            height,
            top,
            bottom,
            canvas: Canvas::new(width, MAX_CANVAS_BYTES)?,
            previous: None,
            header: Vec::new(),
            footer: Vec::new(),
            position: 0,
            history: Vec::new(),
            frame_index: 0,
            next_match: 0,
            placed: 0,
            rejected: 0,
            sad_threshold: config.longshot.sad_threshold,
            max_skip: config.longshot.max_skip.max(1),
            target_overlap: config.longshot.target_overlap,
            debug,
        })
    }

    pub fn push_frame(&mut self, rgb: Vec<u8>) -> Result<StitchUpdate> {
        anyhow::ensure!(
            rgb.len() == self.width * self.height * 3,
            "Decoded frame size changed"
        );
        let index = self.frame_index;
        self.frame_index += 1;
        if index < self.next_match {
            return Ok(StitchUpdate::NoProgress);
        }
        let gray = grayscale(&rgb);
        let active_h = self.height - self.top - self.bottom;
        let cols = column_sample(&gray, self.width, self.height, self.top, self.bottom);
        let first = self.previous.is_none();
        let mut offset = 0;
        if let Some(previous) = &self.previous {
            let (dy, sad) = match_columns(MatchInput {
                previous: FrameSample {
                    cols: &previous.cols,
                    y: &previous.gray,
                },
                current: FrameSample {
                    cols: &cols,
                    y: &gray,
                },
                w: self.width,
                active_h,
                top_border: self.top,
                predict: self.history.last().map(|entry| entry.1).unwrap_or(0),
                min_overlap: ((active_h as f32 * MIN_OVERLAP_FRAC).max(20.0) as usize)
                    .min(active_h.saturating_sub(1)),
                sad_threshold: self.sad_threshold,
                debug: self.debug,
            });
            if dy.abs() < 3 && sad < self.sad_threshold * 0.3 {
                return Ok(StitchUpdate::NoProgress);
            }
            if !sad.is_finite() || sad >= self.sad_threshold * RELIABLE_MULTIPLIER {
                self.rejected += 1;
                return Ok(StitchUpdate::NoMatch);
            }
            offset = dy;
        }
        let position = self
            .position
            .checked_add(i64::from(offset))
            .context("Stitch position overflow")?;
        let old_origin = self.canvas.origin();
        let old_end = self.canvas.end();
        let row_bytes = self.width * 3;
        let body = &rgb[self.top * row_bytes..(self.height - self.bottom) * row_bytes];
        let grew = self.canvas.place(body, position)?;
        if first || position < old_origin {
            self.header = rgb[..self.top * row_bytes].to_vec();
        }
        if first || position + active_h as i64 > old_end {
            self.footer = rgb[(self.height - self.bottom) * row_bytes..].to_vec();
        }
        self.previous = Some(ReferenceFrame { gray, cols });
        self.position = position;
        self.placed += 1;
        if !first {
            self.history.push((index, offset, 0.0));
            if self.history.len() > VELOCITY_HISTORY {
                self.history.remove(0);
            }
            let (skip, _) =
                calc_skip_and_predict(&self.history, active_h, self.max_skip, self.target_overlap);
            self.next_match = index.saturating_add(skip);
        }
        Ok(if first {
            StitchUpdate::FirstFrame
        } else if grew {
            StitchUpdate::Appended
        } else {
            StitchUpdate::NoProgress
        })
    }

    pub fn finish(mut self) -> Result<image::RgbImage> {
        anyhow::ensure!(self.previous.is_some(), "No frames decoded");
        anyhow::ensure!(
            self.placed > 1 || self.rejected == 0,
            "No trustworthy overlap found; refusing to save an incomplete long screenshot"
        );
        if self.top > 0 {
            self.canvas
                .place(&self.header, self.canvas.origin() - self.top as i64)?;
        }
        if self.bottom > 0 {
            self.canvas.place(&self.footer, self.canvas.end())?;
        }
        if self.debug {
            eprintln!(
                "Longshot: {} source frames, {} accepted, {} rejected; {}x{} pixels",
                self.frame_index,
                self.placed,
                self.rejected,
                self.width,
                self.canvas.height()
            );
        }
        self.canvas.into_image()
    }
}

#[cfg(test)]
fn grayscale(rgb: &[u8]) -> Vec<u8> {
    rgb.par_chunks_exact(3)
        .map(|p| ((77 * u32::from(p[0]) + 150 * u32::from(p[1]) + 29 * u32::from(p[2])) >> 8) as u8)
        .collect()
}

/// Keep at most five luminance frames spread through the source, never RGB history.
#[cfg(test)]
struct BorderSamples {
    frames: Vec<Vec<u8>>,
    seen: u64,
    random: u64,
}

#[cfg(test)]
impl BorderSamples {
    fn new() -> Self {
        Self {
            frames: Vec::new(),
            seen: 0,
            random: 0x485953484f54,
        }
    }

    fn push(&mut self, gray: Vec<u8>) {
        self.seen += 1;
        if self.frames.len() < 5 {
            self.frames.push(gray);
        } else {
            // Deterministic reservoir sampling keeps the first frame and four samples.
            self.random = self
                .random
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1);
            let index = self.random % (self.seen - 1);
            if index < 4 {
                self.frames[index as usize + 1] = gray;
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiveStatus {
    Ready,
    Stitching,
    SlowDown,
    Lost,
}

impl LiveStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ready | Self::Stitching => "ok",
            Self::SlowDown => "slow_down",
            Self::Lost => "lost",
        }
    }
}

struct LineSignatures {
    hashes: Vec<u64>,
    profiles: Vec<hyshot_kernels::scroll::Profile>,
    detailed: Vec<bool>,
}

impl LineSignatures {
    fn from_rgb(rgb: &[u8], width: usize, height: usize) -> Self {
        let row_bytes = width * 3;
        let rows: Vec<(u64, hyshot_kernels::scroll::Profile, bool)> = (0..height)
            .into_par_iter()
            .map(|r| {
                hyshot_kernels::scroll::describe_rgb_line(&rgb[r * row_bytes..(r + 1) * row_bytes])
            })
            .collect();
        let mut hashes = Vec::with_capacity(height);
        let mut profiles = Vec::with_capacity(height);
        let mut detailed = Vec::with_capacity(height);
        for (h, p, d) in rows {
            hashes.push(h);
            profiles.push(p);
            detailed.push(d);
        }
        Self {
            hashes,
            profiles,
            detailed,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LongshotDirection {
    #[default]
    Auto,
    Vertical,
    Horizontal,
}

impl LongshotDirection {
    pub fn from_str_lossy(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "vertical" | "v" => Self::Vertical,
            "horizontal" | "h" => Self::Horizontal,
            _ => Self::Auto,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Vertical => "vertical",
            Self::Horizontal => "horizontal",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LockedAxis {
    Vertical,
    Horizontal,
}

/// Real-time incremental vertical stitcher core with online sticky header/footer isolation,
/// blank-row guards, and scroll-back recovery.
struct VerticalCore {
    work_w: usize,
    work_h: usize,
    canvas: Canvas,
    first_frame: Option<Vec<u8>>,
    previous_rgb: Option<Vec<u8>>,
    previous_sig: Option<LineSignatures>,
    top: usize,
    bottom: usize,
    borders_locked: bool,
    pending_top: usize,
    pending_top_hits: u8,
    pending_bottom: usize,
    pending_bottom_hits: u8,
    header: Vec<u8>,
    footer: Vec<u8>,
    position: i64,
    last_offset: i32,
    frames: usize,
    placed: usize,
    consecutive_lost: usize,
    status: LiveStatus,
    sad_threshold: f32,
    debug: bool,
}

impl VerticalCore {
    fn new(width: usize, height: usize, sad_threshold: f32, debug: bool) -> Result<Self> {
        anyhow::ensure!(width > 0 && height > 0, "Empty live longshot dimensions");
        Ok(Self {
            work_w: width,
            work_h: height,
            canvas: Canvas::new(width, MAX_CANVAS_BYTES)?,
            first_frame: None,
            previous_rgb: None,
            previous_sig: None,
            top: 0,
            bottom: 0,
            borders_locked: false,
            pending_top: 0,
            pending_top_hits: 0,
            pending_bottom: 0,
            pending_bottom_hits: 0,
            header: Vec::new(),
            footer: Vec::new(),
            position: 0,
            last_offset: 0,
            frames: 0,
            placed: 0,
            consecutive_lost: 0,
            status: LiveStatus::Ready,
            sad_threshold: sad_threshold.max(4.0),
            debug,
        })
    }

    fn seed_first(&mut self, rgb: Vec<u8>, sig: LineSignatures, frames: usize) {
        self.first_frame = Some(rgb.clone());
        self.previous_rgb = Some(rgb);
        self.previous_sig = Some(sig);
        self.frames = frames;
        self.placed = 1;
        self.status = LiveStatus::Stitching;
    }

    fn stitched_px(&self) -> usize {
        if self.borders_locked {
            self.canvas.height() + self.top + self.bottom
        } else if self.first_frame.is_some() {
            self.work_h
        } else {
            0
        }
    }

    fn push_rgb(&mut self, rgb: Vec<u8>) -> Result<StitchUpdate> {
        anyhow::ensure!(
            rgb.len() == self.work_w * self.work_h * 3,
            "Live longshot RGB frame size mismatch"
        );
        self.frames += 1;
        let work_rgb = rgb;
        let sig = LineSignatures::from_rgb(&work_rgb, self.work_w, self.work_h);

        let (Some(prev_rgb), Some(prev_sig)) = (&self.previous_rgb, &self.previous_sig) else {
            self.first_frame = Some(work_rgb.clone());
            self.previous_rgb = Some(work_rgb);
            self.previous_sig = Some(sig);
            self.placed = 1;
            self.status = LiveStatus::Stitching;
            return Ok(StitchUpdate::FirstFrame);
        };

        // Ignore idle frames without disturbing the anchor or marking them lost.
        let idle_err = hyshot_kernels::scroll::profile_error(&prev_sig.profiles, &sig.profiles, 2);
        if idle_err < 0.75 {
            return Ok(StitchUpdate::NoProgress);
        }

        let (top, bottom) = if self.borders_locked {
            (self.top, self.bottom)
        } else {
            detect_dynamic_borders(prev_sig, &sig, self.work_h)
        };
        let active_h = self.work_h.saturating_sub(top + bottom);
        if active_h < 24 {
            return Ok(StitchUpdate::NoProgress);
        }

        let Some((offset, err)) = match_live_lines(
            prev_rgb,
            prev_sig,
            &work_rgb,
            &sig,
            self.work_w,
            top,
            active_h,
            self.last_offset,
            self.sad_threshold,
        ) else {
            self.consecutive_lost += 1;
            self.status = if self.consecutive_lost >= 2 {
                LiveStatus::Lost
            } else {
                LiveStatus::SlowDown
            };
            if self.debug {
                eprintln!(
                    "Live longshot lost tracking (consecutive={}); keeping last anchor",
                    self.consecutive_lost
                );
            }
            return Ok(StitchUpdate::NoMatch);
        };

        if offset.abs() < 2 {
            self.consecutive_lost = 0;
            self.status = LiveStatus::Stitching;
            return Ok(StitchUpdate::NoProgress);
        }

        let row_bytes = self.work_w * 3;
        let mut top_delta = 0i64;
        if !self.borders_locked {
            self.top = top;
            self.bottom = bottom;
            self.borders_locked = true;
            if let Some(first) = self.first_frame.take() {
                self.header = first[..top * row_bytes].to_vec();
                self.footer = first[(self.work_h - bottom) * row_bytes..].to_vec();
                let first_body = &first[top * row_bytes..(self.work_h - bottom) * row_bytes];
                self.canvas.place(first_body, 0)?;
            }
        } else if offset.abs() >= 4 {
            let (cand_top, cand_bottom) = detect_dynamic_borders(prev_sig, &sig, self.work_h);
            // Allow mid-scroll sticky bars to promote after 2 agreeing moving frames.
            if let Some(new_top) = promote_border(
                self.top,
                cand_top,
                self.bottom,
                self.work_h,
                &mut self.pending_top,
                &mut self.pending_top_hits,
            ) {
                top_delta = (new_top - self.top) as i64;
                self.top = new_top;
                self.header = work_rgb[..self.top * row_bytes].to_vec();
            }
            if let Some(new_bottom) = promote_border(
                self.bottom,
                cand_bottom,
                self.top,
                self.work_h,
                &mut self.pending_bottom,
                &mut self.pending_bottom_hits,
            ) {
                self.bottom = new_bottom;
                self.footer = work_rgb[(self.work_h - self.bottom) * row_bytes..].to_vec();
            }
        }

        let position = self
            .position
            .checked_add(i64::from(offset))
            .and_then(|p| p.checked_add(top_delta))
            .context("Live stitch position overflow")?;
        let active_h = self.work_h.saturating_sub(self.top + self.bottom);
        let old_origin = self.canvas.origin();
        let old_end = self.canvas.end();
        let body = &work_rgb[self.top * row_bytes..(self.work_h - self.bottom) * row_bytes];
        let grew = self.canvas.place(body, position)?;
        if position < old_origin {
            self.header = work_rgb[..self.top * row_bytes].to_vec();
        }
        if position + active_h as i64 > old_end {
            self.footer = work_rgb[(self.work_h - self.bottom) * row_bytes..].to_vec();
        }
        self.position = position;
        self.last_offset = offset;
        self.previous_rgb = Some(work_rgb);
        self.previous_sig = Some(sig);
        self.placed += 1;
        self.consecutive_lost = 0;
        self.status =
            if offset.unsigned_abs() as usize > (active_h * 72) / 100 || err > self.sad_threshold {
                LiveStatus::SlowDown
            } else {
                LiveStatus::Stitching
            };
        Ok(if grew {
            StitchUpdate::Appended
        } else {
            StitchUpdate::NoProgress
        })
    }

    fn finish(mut self) -> Result<image::RgbImage> {
        if self.borders_locked {
            if self.top > 0 {
                self.canvas
                    .place(&self.header, self.canvas.origin() - self.top as i64)?;
            }
            if self.bottom > 0 {
                self.canvas.place(&self.footer, self.canvas.end())?;
            }
            self.canvas.into_image()
        } else if let Some(first) = self.first_frame.take() {
            image::RgbImage::from_raw(self.work_w as u32, self.work_h as u32, first)
                .context("Invalid single-frame longshot image")
        } else {
            anyhow::bail!("No frames captured for longshot")
        }
    }
}

struct PendingAutoAnchor {
    v_rgb: Vec<u8>,
    v_sig: LineSignatures,
    h_rgb: Vec<u8>,
    h_sig: LineSignatures,
}

enum LiveMode {
    PendingAuto {
        anchor: Option<PendingAutoAnchor>,
        frames: usize,
        consecutive_lost: usize,
        status: LiveStatus,
    },
    Locked {
        axis: LockedAxis,
        core: VerticalCore,
    },
}

/// Real-time incremental stitcher supporting vertical, horizontal (via RGB transposition),
/// and automatic first-motion scroll-axis detection.
pub struct LiveStitcher {
    orig_w: usize,
    orig_h: usize,
    sad_threshold: f32,
    debug: bool,
    mode: LiveMode,
}

impl LiveStitcher {
    #[allow(dead_code)]
    pub fn new(
        width: usize,
        height: usize,
        config: &crate::config::Config,
        debug: bool,
    ) -> Result<Self> {
        Self::new_with_direction(width, height, LongshotDirection::Vertical, config, debug)
    }

    pub fn new_with_direction(
        width: usize,
        height: usize,
        direction: LongshotDirection,
        config: &crate::config::Config,
        debug: bool,
    ) -> Result<Self> {
        anyhow::ensure!(width > 0 && height > 0, "Empty live longshot dimensions");
        let sad_threshold = config.longshot.sad_threshold.max(4.0);
        let mode = match direction {
            LongshotDirection::Vertical => LiveMode::Locked {
                axis: LockedAxis::Vertical,
                core: VerticalCore::new(width, height, sad_threshold, debug)?,
            },
            LongshotDirection::Horizontal => LiveMode::Locked {
                axis: LockedAxis::Horizontal,
                core: VerticalCore::new(height, width, sad_threshold, debug)?,
            },
            LongshotDirection::Auto => LiveMode::PendingAuto {
                anchor: None,
                frames: 0,
                consecutive_lost: 0,
                status: LiveStatus::Ready,
            },
        };
        Ok(Self {
            orig_w: width,
            orig_h: height,
            sad_threshold,
            debug,
            mode,
        })
    }

    pub fn status(&self) -> LiveStatus {
        match &self.mode {
            LiveMode::PendingAuto { status, .. } => *status,
            LiveMode::Locked { core, .. } => core.status,
        }
    }

    pub fn frames(&self) -> usize {
        match &self.mode {
            LiveMode::PendingAuto { frames, .. } => *frames,
            LiveMode::Locked { core, .. } => core.frames,
        }
    }

    pub fn resolved_axis(&self) -> &'static str {
        match &self.mode {
            LiveMode::PendingAuto { .. } => "auto",
            LiveMode::Locked {
                axis: LockedAxis::Vertical,
                ..
            } => "vertical",
            LiveMode::Locked {
                axis: LockedAxis::Horizontal,
                ..
            } => "horizontal",
        }
    }

    /// Total stitched extent along the active scroll axis (height for vertical, width for horizontal).
    pub fn stitched_px(&self) -> usize {
        match &self.mode {
            LiveMode::PendingAuto { anchor, .. } => {
                if anchor.is_some() {
                    self.orig_h
                } else {
                    0
                }
            }
            LiveMode::Locked { core, .. } => core.stitched_px(),
        }
    }

    pub fn push_rgba(&mut self, rgba: &[u8]) -> Result<StitchUpdate> {
        anyhow::ensure!(
            rgba.len() == self.orig_w * self.orig_h * 4,
            "Live longshot RGBA frame size mismatch"
        );
        let rgb = hyshot_kernels::codec::rgba_to_rgb(rgba);
        self.push_rgb(rgb)
    }

    pub fn push_rgb(&mut self, rgb: Vec<u8>) -> Result<StitchUpdate> {
        anyhow::ensure!(
            rgb.len() == self.orig_w * self.orig_h * 3,
            "Live longshot RGB frame size mismatch"
        );
        match &mut self.mode {
            LiveMode::Locked {
                axis: LockedAxis::Vertical,
                core,
            } => core.push_rgb(rgb),
            LiveMode::Locked {
                axis: LockedAxis::Horizontal,
                core,
            } => {
                let transposed =
                    hyshot_kernels::scroll::transpose_rgb(&rgb, self.orig_w, self.orig_h);
                core.push_rgb(transposed)
            }
            LiveMode::PendingAuto {
                anchor,
                frames,
                consecutive_lost,
                status,
            } => {
                *frames += 1;
                let cur_v_sig = LineSignatures::from_rgb(&rgb, self.orig_w, self.orig_h);
                let Some(prev) = anchor.as_ref() else {
                    let h_rgb =
                        hyshot_kernels::scroll::transpose_rgb(&rgb, self.orig_w, self.orig_h);
                    let h_sig = LineSignatures::from_rgb(&h_rgb, self.orig_h, self.orig_w);
                    *anchor = Some(PendingAutoAnchor {
                        v_rgb: rgb,
                        v_sig: cur_v_sig,
                        h_rgb,
                        h_sig,
                    });
                    *status = LiveStatus::Stitching;
                    return Ok(StitchUpdate::FirstFrame);
                };

                let idle_err = hyshot_kernels::scroll::profile_error(
                    &prev.v_sig.profiles,
                    &cur_v_sig.profiles,
                    2,
                );
                if idle_err < 0.75 {
                    return Ok(StitchUpdate::NoProgress);
                }

                let (v_top, v_bot) = detect_dynamic_borders(&prev.v_sig, &cur_v_sig, self.orig_h);
                let v_active = self.orig_h.saturating_sub(v_top + v_bot);
                let v_match = (v_active >= 24)
                    .then(|| {
                        match_live_lines(
                            &prev.v_rgb,
                            &prev.v_sig,
                            &rgb,
                            &cur_v_sig,
                            self.orig_w,
                            v_top,
                            v_active,
                            0,
                            self.sad_threshold,
                        )
                    })
                    .flatten()
                    .filter(|(off, _)| off.abs() >= 3);

                let cur_h_rgb =
                    hyshot_kernels::scroll::transpose_rgb(&rgb, self.orig_w, self.orig_h);
                let cur_h_sig = LineSignatures::from_rgb(&cur_h_rgb, self.orig_h, self.orig_w);
                let (h_top, h_bot) = detect_dynamic_borders(&prev.h_sig, &cur_h_sig, self.orig_w);
                let h_active = self.orig_w.saturating_sub(h_top + h_bot);
                let h_match = (h_active >= 24)
                    .then(|| {
                        match_live_lines(
                            &prev.h_rgb,
                            &prev.h_sig,
                            &cur_h_rgb,
                            &cur_h_sig,
                            self.orig_h,
                            h_top,
                            h_active,
                            0,
                            self.sad_threshold,
                        )
                    })
                    .flatten()
                    .filter(|(off, _)| off.abs() >= 3);

                let chosen = match (v_match, h_match) {
                    (Some((_, ve)), Some((_, he))) => {
                        if he < ve {
                            Some(LockedAxis::Horizontal)
                        } else {
                            Some(LockedAxis::Vertical)
                        }
                    }
                    (Some(_), None) => Some(LockedAxis::Vertical),
                    (None, Some(_)) => Some(LockedAxis::Horizontal),
                    (None, None) => None,
                };

                let Some(axis) = chosen else {
                    *consecutive_lost += 1;
                    *status = if *consecutive_lost >= 2 {
                        LiveStatus::Lost
                    } else {
                        LiveStatus::SlowDown
                    };
                    return Ok(StitchUpdate::NoMatch);
                };

                let prev_frames = (*frames).saturating_sub(1);
                let prev_anchor = anchor.take().expect("anchor verified above");
                let (mut core, next_frame) = match axis {
                    LockedAxis::Vertical => {
                        let mut c = VerticalCore::new(
                            self.orig_w,
                            self.orig_h,
                            self.sad_threshold,
                            self.debug,
                        )?;
                        c.seed_first(prev_anchor.v_rgb, prev_anchor.v_sig, prev_frames);
                        (c, rgb)
                    }
                    LockedAxis::Horizontal => {
                        let mut c = VerticalCore::new(
                            self.orig_h,
                            self.orig_w,
                            self.sad_threshold,
                            self.debug,
                        )?;
                        c.seed_first(prev_anchor.h_rgb, prev_anchor.h_sig, prev_frames);
                        (c, cur_h_rgb)
                    }
                };
                let update = core.push_rgb(next_frame)?;
                self.mode = LiveMode::Locked { axis, core };
                Ok(update)
            }
        }
    }

    pub fn finish(self) -> Result<image::RgbImage> {
        match self.mode {
            LiveMode::PendingAuto { anchor, .. } => {
                if let Some(first) = anchor {
                    image::RgbImage::from_raw(self.orig_w as u32, self.orig_h as u32, first.v_rgb)
                        .context("Invalid single-frame longshot image")
                } else {
                    anyhow::bail!("No frames captured for longshot")
                }
            }
            LiveMode::Locked {
                axis: LockedAxis::Vertical,
                core,
            } => core.finish(),
            LiveMode::Locked {
                axis: LockedAxis::Horizontal,
                core,
            } => {
                let transposed = core.finish()?;
                let tw = transposed.width() as usize;
                let th = transposed.height() as usize;
                let raw = hyshot_kernels::scroll::transpose_rgb(transposed.as_raw(), tw, th);
                image::RgbImage::from_raw(th as u32, tw as u32, raw)
                    .context("Invalid horizontal longshot image")
            }
        }
    }
}

fn line_is_static(prev: &LineSignatures, cur: &LineSignatures, r: usize) -> bool {
    if prev.hashes[r] == cur.hashes[r] {
        return true;
    }
    let a = &prev.profiles[r];
    let b = &cur.profiles[r];
    let mut sum = 0u32;
    let mut max_d = 0u8;
    for (&x, &y) in a.iter().zip(b) {
        let d = x.abs_diff(y);
        sum += u32::from(d);
        max_d = max_d.max(d);
    }
    max_d <= 3 || (sum as f32 / a.len() as f32) <= 1.5
}

fn promote_border(
    current: usize,
    candidate: usize,
    other: usize,
    height: usize,
    pending: &mut usize,
    hits: &mut u8,
) -> Option<usize> {
    if candidate > current && candidate + other + 24 < height {
        if *pending > current && candidate.abs_diff(*pending) <= 4 {
            *hits = hits.saturating_add(1);
            *pending = (*pending).min(candidate);
        } else {
            *pending = candidate;
            *hits = 1;
        }
        if *hits >= 2 {
            let promoted = *pending;
            *pending = 0;
            *hits = 0;
            return Some(promoted);
        }
    } else {
        *pending = 0;
        *hits = 0;
    }
    None
}

fn scan_static_border(
    prev: &LineSignatures,
    cur: &LineSignatures,
    limit: usize,
    row_at: impl Fn(usize) -> usize,
) -> usize {
    // Bridge brief dynamic strips (e.g. shadows or thin progress bars) followed by static rows.
    const MAX_STATIC_GAP: usize = 6;
    const MIN_BRIDGE_STATIC_RUN: usize = 4;

    let mut border = 0;
    let mut gap = 0;
    let mut bridge_run = 0;
    for i in 0..limit {
        if line_is_static(prev, cur, row_at(i)) {
            if gap == 0 {
                border = i + 1;
            } else {
                bridge_run += 1;
                if bridge_run >= MIN_BRIDGE_STATIC_RUN {
                    border = i + 1;
                    gap = 0;
                    bridge_run = 0;
                }
            }
        } else {
            gap += 1;
            bridge_run = 0;
            if gap > MAX_STATIC_GAP {
                break;
            }
        }
    }
    border
}

fn detect_dynamic_borders(prev: &LineSignatures, cur: &LineSignatures, h: usize) -> (usize, usize) {
    let max_border = h / 3;
    let top = scan_static_border(prev, cur, max_border, |i| i);
    let bottom_limit = max_border.min(h.saturating_sub(top + 24));
    let bottom = scan_static_border(prev, cur, bottom_limit, |i| h - 1 - i);
    if top + bottom >= (h * 2) / 3 {
        (0, 0)
    } else {
        (top, bottom)
    }
}

#[allow(clippy::too_many_arguments)]
fn match_live_lines(
    prev_rgb: &[u8],
    prev_sig: &LineSignatures,
    cur_rgb: &[u8],
    cur_sig: &LineSignatures,
    w: usize,
    top: usize,
    active_h: usize,
    predict: i32,
    sad_threshold: f32,
) -> Option<(i32, f32)> {
    let min_overlap =
        ((active_h as f32 * MIN_OVERLAP_FRAC).max(20.0) as usize).min(active_h.saturating_sub(1));
    let max_shift = active_h.saturating_sub(min_overlap);
    if max_shift < 1 {
        return None;
    }

    let prev_p = &prev_sig.profiles[top..top + active_h];
    let cur_p = &cur_sig.profiles[top..top + active_h];
    let prev_h = &prev_sig.hashes[top..top + active_h];
    let cur_h = &cur_sig.hashes[top..top + active_h];
    let prev_d = &prev_sig.detailed[top..top + active_h];
    let cur_d = &cur_sig.detailed[top..top + active_h];

    let offsets = predict_offset_sequence(max_shift as i32, predict);
    let mut candidates: Vec<(i32, f32, f32)> = Vec::new();
    let mut best_coarse = f32::MAX;

    for &off in &offsets {
        if off == 0 || off.unsigned_abs() as usize > max_shift {
            continue;
        }
        let (a_start, b_start, overlap) = if off > 0 {
            let o = off as usize;
            (o, 0, active_h - o)
        } else {
            let o = (-off) as usize;
            (0, o, active_h - o)
        };
        let step = (overlap / 48).clamp(1, 4);
        let mut detailed_hits = 0usize;
        let mut hash_hits = 0usize;
        let mut sampled = 0usize;
        for i in (0..overlap).step_by(step) {
            sampled += 1;
            if prev_d[a_start + i] || cur_d[b_start + i] {
                detailed_hits += 1;
                if prev_h[a_start + i] == cur_h[b_start + i] {
                    hash_hits += 1;
                }
            }
        }
        // Blank-row guard: avoid locking onto uniform whitespace margins.
        let min_detail = (sampled / 10).max(3).min(sampled);
        if detailed_hits < min_detail {
            continue;
        }
        let err = hyshot_kernels::scroll::profile_error(
            &prev_p[a_start..a_start + overlap],
            &cur_p[b_start..b_start + overlap],
            step,
        );
        let hash_ratio = hash_hits as f32 / detailed_hits.max(1) as f32;
        let score = err * (1.0 - 0.35 * hash_ratio);
        if score < best_coarse * 1.25 || candidates.len() < 8 {
            if score < best_coarse {
                best_coarse = score;
            }
            candidates.push((off, score, hash_ratio));
            if err < 0.4 && hash_ratio > 0.7 {
                break;
            }
        }
    }

    if candidates.is_empty() {
        return None;
    }
    candidates.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));
    candidates.truncate(6);

    let mut best: Option<(i32, f32)> = None;
    for (off, _, hash_ratio) in candidates {
        let fine = verify_rgb_mae(prev_rgb, cur_rgb, w, top, active_h, off);
        let effective = fine * (1.0 - 0.25 * hash_ratio);
        if best.is_none_or(|(_, b)| effective < b) {
            best = Some((off, effective));
        }
    }

    let (off, err) = best?;
    if err.is_finite() && err < sad_threshold * RELIABLE_MULTIPLIER {
        Some((off, err))
    } else {
        None
    }
}

fn verify_rgb_mae(
    prev_rgb: &[u8],
    cur_rgb: &[u8],
    w: usize,
    top: usize,
    active_h: usize,
    off: i32,
) -> f32 {
    let (a_start, b_start, overlap) = if off > 0 {
        let o = off as usize;
        (o, 0, active_h - o)
    } else {
        let o = (-off) as usize;
        (0, o, active_h - o)
    };
    if overlap < 10 {
        return 255.0;
    }
    let (c_start, c_end) = if w >= 64 {
        (w / 12, (w * 88) / 100)
    } else {
        (0, w)
    };
    let row_step = (overlap / 32).max(1);
    let col_step = ((c_end - c_start) / 64).max(1);
    let row_bytes = w * 3;
    let mut total = 0u64;
    let mut count = 0u64;
    for rel in (0..overlap).step_by(row_step) {
        let ra = (top + a_start + rel) * row_bytes;
        let rb = (top + b_start + rel) * row_bytes;
        for c in (c_start..c_end).step_by(col_step) {
            let ia = ra + c * 3;
            let ib = rb + c * 3;
            total += u64::from(prev_rgb[ia].abs_diff(cur_rgb[ib]))
                + u64::from(prev_rgb[ia + 1].abs_diff(cur_rgb[ib + 1]))
                + u64::from(prev_rgb[ia + 2].abs_diff(cur_rgb[ib + 2]));
            count += 3;
        }
    }
    if count == 0 {
        255.0
    } else {
        total as f32 / count as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_col_sample() {
        let w = 16;
        let h = 4;
        let gray: Vec<u8> = (0..(w * h) as u8).collect();
        let cols = column_sample(&gray, w, h, 0, 0);
        assert_eq!(cols.len(), h * COL_GROUPS);
        for row in 0..h {
            let row_cols = &cols[row * COL_GROUPS..(row + 1) * COL_GROUPS];
            assert_eq!(row_cols.len(), COL_GROUPS);
            for &v in row_cols {
                assert!((0.0..=255.0).contains(&v), "value {} out of range", v);
            }
        }
    }

    #[test]
    fn test_predict_offset_sequence() {
        let seq = predict_offset_sequence(10, 5);
        assert_eq!(seq[0], 0);
        assert!(seq.contains(&5));
        for i in -10i32..=10 {
            assert!(seq.contains(&i), "missing offset {}", i);
        }
    }

    #[test]
    fn test_match_columns_identical() {
        let h = 100;
        let w = 16;
        let y: Vec<u8> = (0..w * h).map(|i| (i % 256) as u8).collect();
        let cols = column_sample(&y, w, h, 0, 0);
        let (off, sad) = match_columns(MatchInput {
            previous: FrameSample { cols: &cols, y: &y },
            current: FrameSample { cols: &cols, y: &y },
            w,
            active_h: h,
            top_border: 0,
            predict: 0,
            min_overlap: 10,
            sad_threshold: 8.0,
            debug: false,
        });
        assert_eq!(off, 0);
        assert!(
            sad < 1.0,
            "sad={} should be near 0 for identical signals",
            sad
        );
    }

    #[test]
    fn column_sample_covers_center_and_ignores_static_right_scrollbar() {
        let w = 200;
        let h = 120;
        let make_frame = |scroll: usize| -> Vec<u8> {
            let mut y = vec![240u8; w * h];
            for r in 0..h {
                // Static left margin [0..16] and static right scrollbar [184..200]
                for c in 184..w {
                    y[r * w + c] = if r < 40 { 80 } else { 220 };
                }
                // Scrolling content concentrated in the middle [60..160]
                let content_val =
                    (((r + scroll) * 53 + (r + scroll) * (r + scroll) * 11) % 200) as u8;
                for c in 60..160 {
                    y[r * w + c] = content_val;
                }
            }
            y
        };
        let f1 = make_frame(0);
        let f2 = make_frame(28);
        let c1 = column_sample(&f1, w, h, 0, 0);
        let c2 = column_sample(&f2, w, h, 0, 0);
        let (off, sad) = match_columns(MatchInput {
            previous: FrameSample { cols: &c1, y: &f1 },
            current: FrameSample { cols: &c2, y: &f2 },
            w,
            active_h: h,
            top_border: 0,
            predict: 0,
            min_overlap: 20,
            sad_threshold: 8.0,
            debug: false,
        });
        assert_eq!(off, 28, "must recover true vertical scroll offset");
        assert!(sad < 1.0, "expected near-zero sad, got {sad}");
    }

    #[test]
    fn test_detect_static_borders() {
        let w = 100;
        let h = 100;
        let mut f1 = vec![0u8; w * h];
        let mut f2 = vec![0u8; w * h];

        for r in 0..20 {
            for c in 0..w {
                f1[r * w + c] = 200;
                f2[r * w + c] = 200;
            }
        }
        for r in 20..100 {
            for c in 0..w {
                f1[r * w + c] = (r % 256) as u8;
                f2[r * w + c] = ((r + 10) % 256) as u8;
            }
        }
        let planes = vec![f1.as_slice(), f2.as_slice()];
        let (top, bottom) = detect_static_borders(&planes, w, h);
        assert_eq!(top, 20);
        assert_eq!(bottom, 0);
    }

    #[test]
    fn static_frame_history_stays_bounded() {
        let config = crate::config::Config::default();
        let mut stitcher = Stitcher::new(16, 60, (0, 0), &config, false).unwrap();
        let frame = vec![100; 16 * 60 * 3];
        for _ in 0..300 {
            stitcher.push_frame(frame.clone()).unwrap();
        }
        assert_eq!(stitcher.history.len(), 0);
        assert_eq!(stitcher.finish().unwrap().dimensions(), (16, 60));
    }

    #[test]
    fn reservoir_never_retains_all_frames() {
        let mut samples = BorderSamples::new();
        for value in 0..10_000 {
            samples.push(vec![(value % 255) as u8; 8]);
        }
        assert_eq!(samples.frames.len(), 5);
        assert_eq!(samples.frames[0], vec![0; 8]);
    }

    #[test]
    fn incremental_stitching_restores_header_and_footer_once() {
        let mut config = crate::config::Config::default();
        config.longshot.max_skip = 1;
        let mut stitcher = Stitcher::new(24, 80, (5, 5), &config, false).unwrap();
        for offset in [0, 10, 20, 10, 30] {
            let frame = synthetic_frame(24, 80, offset, 5);
            stitcher.push_frame(frame).unwrap();
        }
        let result = stitcher.finish().unwrap();
        assert_eq!(result.dimensions(), (24, 110));
        assert_eq!(result.get_pixel(0, 0).0, [255, 20, 30]);
        assert_eq!(result.get_pixel(0, 109).0, [10, 20, 255]);
    }

    fn synthetic_frame(width: usize, height: usize, offset: usize, border: usize) -> Vec<u8> {
        let mut rgb = Vec::with_capacity(width * height * 3);
        for row in 0..height {
            for col in 0..width {
                let pixel = if row < border {
                    [255, 20, 30]
                } else if row >= height - border {
                    [10, 20, 255]
                } else {
                    let value =
                        ((row + offset) * 73 + col * 31 + (row + offset) * (row + offset) * 17)
                            as u8;
                    [value, value, value]
                };
                rgb.extend_from_slice(&pixel);
            }
        }
        rgb
    }

    #[test]
    fn live_stitcher_handles_vertical_sticky_borders_and_lost_recovery() {
        let config = crate::config::Config::default();
        let mut live = LiveStitcher::new(64, 120, &config, false).unwrap();
        assert_eq!(
            live.push_rgb(synthetic_frame(64, 120, 0, 12)).unwrap(),
            StitchUpdate::FirstFrame
        );
        assert_eq!(
            live.push_rgb(synthetic_frame(64, 120, 30, 12)).unwrap(),
            StitchUpdate::Appended
        );
        // Jump to completely unrelated content (no overlap) -> reports NoMatch & keeps last anchor
        let mut jumped = synthetic_frame(64, 120, 90, 12);
        for px in jumped[12 * 64 * 3..108 * 64 * 3].as_chunks_mut::<3>().0 {
            px[0] = 255 - px[0];
            px[1] = px[1].wrapping_add(97);
            px[2] ^= 0xA5;
        }
        assert_eq!(live.push_rgb(jumped).unwrap(), StitchUpdate::NoMatch);
        assert!(matches!(
            live.status(),
            LiveStatus::SlowDown | LiveStatus::Lost
        ));
        // Scroll back near last anchor (30 -> 60) -> recovers seamlessly
        assert_eq!(
            live.push_rgb(synthetic_frame(64, 120, 60, 12)).unwrap(),
            StitchUpdate::Appended
        );
        assert_eq!(live.status(), LiveStatus::Stitching);
        let img = live.finish().unwrap();
        assert_eq!(img.dimensions(), (64, 180));
        assert_eq!(img.get_pixel(0, 0).0, [255, 20, 30]);
        assert_eq!(img.get_pixel(0, 179).0, [10, 20, 255]);
    }

    fn synthetic_horizontal_frame(
        width: usize,
        height: usize,
        offset: usize,
        border: usize,
    ) -> Vec<u8> {
        let mut rgb = Vec::with_capacity(width * height * 3);
        for row in 0..height {
            for col in 0..width {
                let pixel = if col < border {
                    [255, 20, 30]
                } else if col >= width - border {
                    [10, 20, 255]
                } else {
                    let x = col + offset;
                    let value = (x * 73 + row * 31 + x * x * 17) as u8;
                    [value, value, value]
                };
                rgb.extend_from_slice(&pixel);
            }
        }
        rgb
    }

    #[test]
    fn live_stitcher_handles_horizontal_scroll_with_sticky_sidebars() {
        let config = crate::config::Config::default();
        let mut live = LiveStitcher::new_with_direction(
            120,
            64,
            LongshotDirection::Horizontal,
            &config,
            false,
        )
        .unwrap();
        assert_eq!(
            live.push_rgb(synthetic_horizontal_frame(120, 64, 0, 12))
                .unwrap(),
            StitchUpdate::FirstFrame
        );
        assert_eq!(
            live.push_rgb(synthetic_horizontal_frame(120, 64, 30, 12))
                .unwrap(),
            StitchUpdate::Appended
        );
        assert_eq!(
            live.push_rgb(synthetic_horizontal_frame(120, 64, 60, 12))
                .unwrap(),
            StitchUpdate::Appended
        );
        assert_eq!(live.resolved_axis(), "horizontal");
        let img = live.finish().unwrap();
        assert_eq!(img.dimensions(), (180, 64));
        assert_eq!(img.get_pixel(0, 0).0, [255, 20, 30]);
        assert_eq!(img.get_pixel(179, 0).0, [10, 20, 255]);
    }

    #[test]
    fn live_stitcher_auto_detects_horizontal_and_vertical_axes() {
        let config = crate::config::Config::default();
        let mut auto_h =
            LiveStitcher::new_with_direction(120, 64, LongshotDirection::Auto, &config, false)
                .unwrap();
        assert_eq!(auto_h.resolved_axis(), "auto");
        auto_h
            .push_rgb(synthetic_horizontal_frame(120, 64, 0, 10))
            .unwrap();
        assert_eq!(
            auto_h
                .push_rgb(synthetic_horizontal_frame(120, 64, 28, 10))
                .unwrap(),
            StitchUpdate::Appended
        );
        assert_eq!(auto_h.resolved_axis(), "horizontal");
        assert_eq!(auto_h.finish().unwrap().dimensions(), (148, 64));

        let mut auto_v =
            LiveStitcher::new_with_direction(64, 120, LongshotDirection::Auto, &config, false)
                .unwrap();
        auto_v.push_rgb(synthetic_frame(64, 120, 0, 10)).unwrap();
        assert_eq!(
            auto_v.push_rgb(synthetic_frame(64, 120, 28, 10)).unwrap(),
            StitchUpdate::Appended
        );
        assert_eq!(auto_v.resolved_axis(), "vertical");
        assert_eq!(auto_v.finish().unwrap().dimensions(), (64, 148));
    }

    #[test]
    fn detect_dynamic_borders_bridges_thin_dynamic_gap() {
        let (w, h) = (64usize, 120usize);
        let mut f1 = synthetic_frame(w, h, 0, 18);
        let mut f2 = synthetic_frame(w, h, 24, 18);
        // Simulate a 3px dynamic progress bar / shadow inside the sticky header.
        for y in 8..11 {
            for x in 0..w {
                let i = (y * w + x) * 3;
                f1[i..i + 3].copy_from_slice(&[20, 40, 200]);
                f2[i..i + 3].copy_from_slice(&[220, 60, 20]);
            }
        }
        let s1 = LineSignatures::from_rgb(&f1, w, h);
        let s2 = LineSignatures::from_rgb(&f2, w, h);
        let (top, bottom) = detect_dynamic_borders(&s1, &s2, h);
        assert_eq!(top, 18);
        assert_eq!(bottom, 18);
    }

    #[test]
    fn live_stitcher_promotes_mid_scroll_sticky_header() {
        let config = crate::config::Config::default();
        let mut live = LiveStitcher::new(64, 120, &config, false).unwrap();
        // Start scrolling with no sticky borders so top locks at 0 initially.
        live.push_rgb(synthetic_frame(64, 120, 0, 0)).unwrap();
        live.push_rgb(synthetic_frame(64, 120, 20, 0)).unwrap();
        // Now a 14px sticky header appears while the bottom continues scrolling.
        for offset in [40, 60, 80, 100] {
            let mut frame = synthetic_frame(64, 120, offset, 0);
            let sticky = synthetic_frame(64, 120, offset, 14);
            frame[..14 * 64 * 3].copy_from_slice(&sticky[..14 * 64 * 3]);
            assert_eq!(live.push_rgb(frame).unwrap(), StitchUpdate::Appended);
        }
        let img = live.finish().unwrap();
        assert_eq!(img.dimensions(), (64, 234));
        assert_eq!(img.get_pixel(0, 0).0, [255, 20, 30]);
    }
}
