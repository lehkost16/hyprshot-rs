//! Windows region recording worker (`GifSink` in-process for GIF, native Media Foundation
//! `IMFSinkWriter` H.264 for MP4) plus paced Win32 GDI RGBA frame streaming for Longshot.

use anyhow::Result;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::platform::geometry::Geometry;
use crate::capture::record::sink::{GifSink, VideoSink, raw_frame_to_rgba, write_video_poster};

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
    let event_raw = crate::platform::windows::process::create_current_stop_event().map(|h| h as usize);
    std::thread::spawn(move || {
        let event = event_raw.map(|p| p as windows_sys::Win32::Foundation::HANDLE);
        while !STOP_REQUESTED.load(Ordering::Relaxed) {
            if crate::platform::windows::process::is_stop_event_signaled(event) {
                STOP_REQUESTED.store(true, Ordering::Relaxed);
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    });
    ShutdownGuard
}

fn physical_capture_rect(monitor_name: &str, geometry: &Geometry) -> (i32, i32, i32, i32) {
    let monitors = crate::platform::windows::display::query_all_monitors().unwrap_or_default();
    let mon = monitors
        .iter()
        .find(|m| m.name == monitor_name)
        .or_else(|| crate::platform::compositor::find_best_monitor_for_geometry(&monitors, geometry));
    let scale = mon.map_or(1.0, |m| m.scale.max(0.5));
    let (px_x, px_y) = if let Some(m) = mon
        && let Some((phys_x, phys_y, _, _)) =
            crate::platform::windows::display::physical_monitor_rect(&m.name)
    {
        (
            phys_x + ((geometry.x - m.x) as f64 * scale).round() as i32,
            phys_y + ((geometry.y - m.y) as f64 * scale).round() as i32,
        )
    } else {
        (
            (geometry.x as f64 * scale).round() as i32,
            (geometry.y as f64 * scale).round() as i32,
        )
    };
    let px_w = (geometry.width as f64 * scale).round().max(2.0) as i32;
    let px_h = (geometry.height as f64 * scale).round().max(2.0) as i32;
    (px_x, px_y, px_w, px_h)
}

fn run_paced_loop(fps: u32, mut step: impl FnMut(Duration) -> Result<()>) -> Result<()> {
    let fps = fps.clamp(5, 60);
    let period = Duration::from_secs_f64(1.0 / f64::from(fps));
    let start = Instant::now();
    let mut next_tick = start;
    while !STOP_REQUESTED.load(Ordering::Relaxed) {
        step(start.elapsed())?;
        next_tick += period;
        if let Some(sleep_dur) = next_tick.checked_duration_since(Instant::now()) {
            std::thread::sleep(sleep_dur);
        } else {
            next_tick = Instant::now();
        }
    }
    Ok(())
}

pub(crate) fn run_record_worker(opts: RecordWorkerOptions) -> Result<()> {
    let _guard = spawn_shutdown_guard();
    let (px_x, px_y, raw_w, raw_h) = physical_capture_rect(&opts.monitor, &opts.geometry);
    let is_gif = slate_ui::is_gif_format(&opts.format);
    let fps = opts.fps.clamp(5, 60);

    let (mut sink, enc_w, enc_h): (Box<dyn VideoSink>, i32, i32) = if is_gif {
        (
            Box::new(GifSink::new(&opts.output, &opts.quality)?),
            raw_w,
            raw_h,
        )
    } else {
        // Even dimensions required for H.264 via native Windows Media Foundation.
        let w = (raw_w & !1).max(2);
        let h = (raw_h & !1).max(2);
        (
            Box::new(crate::platform::windows::mf_sink::MediaFoundationSink::new(
                &opts.output,
                w as u32,
                h as u32,
                fps,
                &opts.bitrate,
            )?),
            w,
            h,
        )
    };

    let mut wrote_poster = false;
    run_paced_loop(fps, |pts| {
        let frame = if is_gif {
            crate::platform::screen_capture::capture_region_rgba(px_x, px_y, enc_w, enc_h)?
        } else {
            crate::platform::screen_capture::capture_region_bgra(px_x, px_y, enc_w, enc_h)?
        };
        if !wrote_poster {
            wrote_poster = true;
            if let Some(poster) = opts.poster.as_deref() {
                if is_gif {
                    write_video_poster(poster, &frame, enc_w as u32, enc_h as u32);
                } else if let Some(rgba) =
                    raw_frame_to_rgba(&frame, enc_w as u32, enc_h as u32, "bgr0")
                {
                    write_video_poster(poster, &rgba, enc_w as u32, enc_h as u32);
                }
            }
        }
        sink.push_frame(&frame, enc_w as u32, enc_h as u32, pts)
    })?;
    sink.finish()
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
    run_paced_loop(fps, |_| {
        let rgba = crate::platform::screen_capture::capture_region_rgba(px_x, px_y, px_w, px_h)?;
        on_frame(px_w as u32, px_h as u32, &rgba)
    })
}
