//! Windows region recording worker (`GifSink` in-process for GIF, `ffmpeg` pipe for MP4)
//! plus paced Win32 GDI RGBA frame streaming for real-time `LiveStitcher` longshot.

use anyhow::{Context, Result};
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::geometry::Geometry;
use crate::record::sink::{GifSink, VideoSink, write_video_poster};

#[derive(Debug, Clone)]
pub(crate) struct RecordWorkerOptions {
    pub output: PathBuf,
    pub monitor: String,
    pub geometry: Geometry,
    #[allow(dead_code)]
    pub monitor_geometry: Option<Geometry>,
    pub fps: u32,
    pub format: String,
    pub quality: String,
    pub poster: Option<PathBuf>,
    pub bitrate: String,
    #[allow(dead_code)]
    pub no_cursor: bool,
    #[allow(dead_code)]
    pub hw: bool,
    #[allow(dead_code)]
    pub audio: bool,
    #[allow(dead_code)]
    pub debug: bool,
}

static STOP_REQUESTED: AtomicBool = AtomicBool::new(false);

pub(crate) struct ShutdownGuard;

pub(crate) fn trigger_stop() {
    STOP_REQUESTED.store(true, Ordering::Relaxed);
}

pub(crate) fn spawn_shutdown_guard() -> ShutdownGuard {
    STOP_REQUESTED.store(false, Ordering::Relaxed);
    let event_raw = crate::windows::process::create_current_stop_event().map(|h| h as usize);
    std::thread::spawn(move || {
        let event = event_raw.map(|p| p as windows_sys::Win32::Foundation::HANDLE);
        while !STOP_REQUESTED.load(Ordering::Relaxed) {
            if crate::windows::process::is_stop_event_signaled(event) {
                STOP_REQUESTED.store(true, Ordering::Relaxed);
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    });
    ShutdownGuard
}

fn physical_capture_rect(monitor_name: &str, geometry: &Geometry) -> (i32, i32, i32, i32) {
    let monitors = crate::windows::display::query_all_monitors().unwrap_or_default();
    let mon = monitors
        .iter()
        .find(|m| m.name == monitor_name)
        .or_else(|| crate::compositor::find_best_monitor_for_geometry(&monitors, geometry));
    let scale = mon.map_or(1.0, |m| m.scale.max(0.5));
    let px_x = (geometry.x as f64 * scale).round() as i32;
    let px_y = (geometry.y as f64 * scale).round() as i32;
    let px_w = (geometry.width as f64 * scale).round().max(2.0) as i32;
    let px_h = (geometry.height as f64 * scale).round().max(2.0) as i32;
    (px_x, px_y, px_w, px_h)
}

fn bitrate_ffmpeg_arg(spec: &str) -> String {
    let upper = spec.trim().to_ascii_uppercase();
    if let Some(mb) = upper
        .strip_suffix("MB")
        .and_then(|s| s.trim().parse::<u32>().ok())
    {
        format!("{}M", mb.max(1))
    } else if let Some(kb) = upper
        .strip_suffix("KB")
        .and_then(|s| s.trim().parse::<u32>().ok())
    {
        format!("{}k", kb.max(100))
    } else {
        "5M".to_string()
    }
}

pub(crate) fn run_record_worker(opts: RecordWorkerOptions) -> Result<()> {
    let _guard = spawn_shutdown_guard();
    let (px_x, px_y, raw_w, raw_h) = physical_capture_rect(&opts.monitor, &opts.geometry);
    let is_gif = hyshot_editor::is_gif_format(&opts.format);
    let fps = opts.fps.clamp(5, 60);
    let frame_period = Duration::from_secs_f64(1.0 / f64::from(fps));

    if is_gif {
        let mut sink = GifSink::new(&opts.output, &opts.quality)?;
        let start = Instant::now();
        let mut next_tick = start;
        let mut wrote_poster = false;
        while !STOP_REQUESTED.load(Ordering::Relaxed) {
            let rgba = crate::screen_capture::capture_region_rgba(px_x, px_y, raw_w, raw_h)?;
            if !wrote_poster {
                wrote_poster = true;
                if let Some(poster) = opts.poster.as_deref() {
                    write_video_poster(poster, &rgba, raw_w as u32, raw_h as u32);
                }
            }
            sink.push_frame(&rgba, raw_w as u32, raw_h as u32, start.elapsed())?;
            next_tick += frame_period;
            if let Some(sleep_dur) = next_tick.checked_duration_since(Instant::now()) {
                std::thread::sleep(sleep_dur);
            } else {
                next_tick = Instant::now();
            }
        }
        return Box::new(sink).finish();
    }

    // MP4 mode: even dimensions for H.264 yuv420p via ffmpeg.exe on PATH.
    let enc_w = (raw_w & !1).max(2);
    let enc_h = (raw_h & !1).max(2);
    let bitrate = bitrate_ffmpeg_arg(&opts.bitrate);
    let mut child = Command::new("ffmpeg")
        .args([
            "-y",
            "-loglevel",
            "error",
            "-f",
            "rawvideo",
            "-pix_fmt",
            "rgba",
            "-s",
            &format!("{enc_w}x{enc_h}"),
            "-r",
            &fps.to_string(),
            "-i",
            "pipe:0",
            "-c:v",
            "libx264",
            "-preset",
            "veryfast",
            "-pix_fmt",
            "yuv420p",
            "-b:v",
            &bitrate,
            "-movflags",
            "+faststart",
        ])
        .arg(&opts.output)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::inherit())
        .spawn()
        .context("Windows MP4 录屏需要系统 PATH 中安装 ffmpeg（GIF 录屏无需外部依赖）")?;

    let mut stdin = child.stdin.take().context("Failed to open ffmpeg stdin")?;
    let mut next_tick = Instant::now();
    let mut wrote_poster = false;

    while !STOP_REQUESTED.load(Ordering::Relaxed) {
        let rgba = crate::screen_capture::capture_region_rgba(px_x, px_y, enc_w, enc_h)?;
        if !wrote_poster {
            wrote_poster = true;
            if let Some(poster) = opts.poster.as_deref() {
                write_video_poster(poster, &rgba, enc_w as u32, enc_h as u32);
            }
        }
        if stdin.write_all(&rgba).is_err() {
            break;
        }
        next_tick += frame_period;
        if let Some(sleep_dur) = next_tick.checked_duration_since(Instant::now()) {
            std::thread::sleep(sleep_dur);
        } else {
            next_tick = Instant::now();
        }
    }
    drop(stdin);
    let status = child.wait().context("Waiting for ffmpeg to finalize MP4")?;
    anyhow::ensure!(status.success(), "ffmpeg exited with {status}");
    Ok(())
}

/// Streams paced Win32 GDI RGBA8 frames for real-time vertical/horizontal Longshot stitching.
pub(crate) fn stream_wayland_rgba_frames(
    monitor: &str,
    geometry: Geometry,
    _monitor_geometry: Option<Geometry>,
    fps: u32,
    mut on_frame: impl FnMut(u32, u32, &[u8]) -> Result<()>,
) -> Result<()> {
    let _guard = spawn_shutdown_guard();
    let (px_x, px_y, px_w, px_h) = physical_capture_rect(monitor, &geometry);
    let fps = fps.clamp(5, 60);
    let period = Duration::from_secs_f64(1.0 / f64::from(fps));
    let mut next_tick = Instant::now();

    while !STOP_REQUESTED.load(Ordering::Relaxed) {
        let rgba = crate::screen_capture::capture_region_rgba(px_x, px_y, px_w, px_h)?;
        on_frame(px_w as u32, px_h as u32, &rgba)?;
        next_tick += period;
        if let Some(sleep_dur) = next_tick.checked_duration_since(Instant::now()) {
            std::thread::sleep(sleep_dur);
        } else {
            next_tick = Instant::now();
        }
    }
    Ok(())
}
