//! macOS ScreenCaptureKit recording worker (`AvAssetWriterSink` for MP4, `GifSink` for GIF)
//! plus live RGBA streaming adapter for `LiveStitcher` longshot.

use anyhow::Result;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::platform::geometry::Geometry;
use crate::platform::macos::avwriter_sink::AvAssetWriterSink;
use crate::platform::macos::frames::{StreamEvent, run_stream};
use crate::capture::record::sink::{GifSink, VideoSink, write_video_poster};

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
    pub no_cursor: bool,
    #[allow(dead_code)]
    pub hw: bool,
    pub audio: bool,
    #[allow(dead_code)]
    pub debug: bool,
}

static STOP_REQUESTED: AtomicBool = AtomicBool::new(false);

extern "C" fn handle_stop_signal(_sig: libc::c_int) {
    STOP_REQUESTED.store(true, Ordering::Relaxed);
}

pub(crate) struct ShutdownGuard;

pub(crate) fn trigger_stop() {
    STOP_REQUESTED.store(true, Ordering::Relaxed);
}

pub(crate) fn spawn_shutdown_guard() -> ShutdownGuard {
    install_signal_handlers();
    ShutdownGuard
}

fn install_signal_handlers() {
    STOP_REQUESTED.store(false, Ordering::Relaxed);
    unsafe {
        libc::signal(
            libc::SIGINT,
            handle_stop_signal as *const () as libc::sighandler_t,
        );
        libc::signal(
            libc::SIGTERM,
            handle_stop_signal as *const () as libc::sighandler_t,
        );
    }
}

pub(crate) fn run_record_worker(opts: RecordWorkerOptions) -> Result<()> {
    install_signal_handlers();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_poller = stop.clone();
    std::thread::spawn(move || {
        while !stop_poller.load(Ordering::Relaxed) {
            if STOP_REQUESTED.load(Ordering::Relaxed) {
                stop_poller.store(true, Ordering::Relaxed);
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    });

    let is_gif = slate_ui::is_gif_format(&opts.format);
    let mut gif_sink: Option<Box<dyn VideoSink>> = None;
    let mut mp4_sink: Option<AvAssetWriterSink> = None;
    let mut wrote_poster = false;

    let res = run_stream(
        &opts.monitor,
        &opts.geometry,
        opts.fps,
        opts.no_cursor,
        opts.audio && !is_gif,
        stop.clone(),
        |ev| match ev {
            StreamEvent::Video {
                rgba,
                width,
                height,
                pts,
                cm_pts,
            } => {
                if !wrote_poster {
                    wrote_poster = true;
                    if let Some(poster) = opts.poster.as_deref() {
                        write_video_poster(poster, &rgba, width, height);
                    }
                }
                if is_gif {
                    let sink = match gif_sink.as_mut() {
                        Some(s) => s,
                        None => {
                            gif_sink.insert(Box::new(GifSink::new(&opts.output, &opts.quality)?))
                        }
                    };
                    sink.push_frame(&rgba, width, height, pts)?;
                } else {
                    let sink = match mp4_sink.as_mut() {
                        Some(s) => s,
                        None => mp4_sink.insert(AvAssetWriterSink::new(
                            &opts.output,
                            width,
                            height,
                            &opts.bitrate,
                            opts.audio,
                        )?),
                    };
                    sink.push_video_cm(&rgba, width, height, cm_pts)?;
                }
                Ok(())
            }
            StreamEvent::Audio(sample) => {
                if let Some(sink) = mp4_sink.as_mut() {
                    sink.push_audio_sample(&sample.0);
                }
                Ok(())
            }
        },
    );

    stop.store(true, Ordering::Relaxed);
    res?;
    if let Some(sink) = gif_sink.take() {
        sink.finish()?;
    } else if let Some(sink) = mp4_sink.take() {
        Box::new(sink).finish()?;
    }
    Ok(())
}

/// Streams cursor-free cropped RGBA8 frames from `SCStream` for real-time Longshot stitching.
pub(crate) fn stream_wayland_rgba_frames(
    monitor: &str,
    geometry: Geometry,
    _monitor_geometry: Option<Geometry>,
    fps: u32,
    mut on_frame: impl FnMut(u32, u32, &[u8]) -> Result<()>,
) -> Result<()> {
    install_signal_handlers();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_poller = stop.clone();
    std::thread::spawn(move || {
        while !stop_poller.load(Ordering::Relaxed) {
            if STOP_REQUESTED.load(Ordering::Relaxed) {
                stop_poller.store(true, Ordering::Relaxed);
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    });

    let res = run_stream(monitor, &geometry, fps, true, false, stop.clone(), |ev| {
        if let StreamEvent::Video {
            rgba,
            width,
            height,
            ..
        } = ev
        {
            on_frame(width, height, &rgba)?;
        }
        Ok(())
    });
    stop.store(true, Ordering::Relaxed);
    res
}
