//! Real-time Wayland scrolling capture worker backed by `LiveStitcher`.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::capture::longshot::stitcher::{LiveStitcher, LongshotDirection};
use crate::config::Config;
use crate::platform::geometry::Geometry;

#[derive(Debug, Clone)]
pub struct LongshotWorkerOptions {
    pub output: PathBuf,
    pub status_file: PathBuf,
    pub monitor: String,
    pub geometry: Geometry,
    pub monitor_geometry: Option<Geometry>,
    pub fps: u32,
    pub direction: LongshotDirection,
    pub debug: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LiveLongshotTelemetry {
    pub stitched_px: usize,
    pub frames: usize,
    pub state: String,
    #[serde(default)]
    pub axis: String,
}

pub fn run_longshot_worker(opts: LongshotWorkerOptions) -> Result<()> {
    let _shutdown_guard = crate::capture::record::worker::spawn_shutdown_guard();
    let config = Config::load().unwrap_or_default();

    let mut stitcher: Option<LiveStitcher> = None;
    let mut last_write = Instant::now() - Duration::from_secs(1);

    let stream_res = crate::capture::record::worker::stream_wayland_rgba_frames(
        &opts.monitor,
        opts.geometry,
        opts.monitor_geometry,
        opts.fps,
        |w, h, rgba| {
            let live = match stitcher.as_mut() {
                Some(s) => s,
                None => {
                    let s = LiveStitcher::new_with_direction(
                        w as usize,
                        h as usize,
                        opts.direction,
                        &config,
                        opts.debug,
                    )?;
                    stitcher.insert(s)
                }
            };
            // On canvas ceiling hit, stop streaming cleanly so accumulated progress is still saved.
            if let Err(err) = live.push_rgba(rgba) {
                if opts.debug {
                    eprintln!("LiveStitcher reached limit, flushing accumulated canvas: {err:#}");
                }
                crate::capture::record::worker::trigger_stop();
                return Ok(());
            }
            if last_write.elapsed() >= Duration::from_millis(90) {
                let _ = write_telemetry(
                    &opts.status_file,
                    &LiveLongshotTelemetry {
                        stitched_px: live.stitched_px(),
                        frames: live.frames(),
                        state: live.status().as_str().to_string(),
                        axis: live.resolved_axis().to_string(),
                    },
                );
                last_write = Instant::now();
            }
            Ok(())
        },
    );
    if let Err(err) = stream_res
        && stitcher.is_none()
    {
        return Err(err);
    }

    let live = stitcher.context("No frames received before longshot stopped")?;
    let stitched_px = live.stitched_px();
    let frames = live.frames();
    let axis = live.resolved_axis().to_string();
    let image = live.finish()?;

    let parent = opts
        .output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    // Fast Sub-filtered PNG encoding keeps large stitched canvases well within shutdown budgets.
    let encoder = image::codecs::png::PngEncoder::new_with_quality(
        &mut temp,
        image::codecs::png::CompressionType::Fast,
        image::codecs::png::FilterType::Sub,
    );
    image::ImageEncoder::write_image(
        encoder,
        image.as_raw(),
        image.width(),
        image.height(),
        image::ExtendedColorType::Rgb8,
    )
    .context("Failed to encode live longshot PNG")?;
    temp.flush()?;
    temp.persist(&opts.output)
        .context("Failed to publish live longshot PNG")?;

    let _ = write_telemetry(
        &opts.status_file,
        &LiveLongshotTelemetry {
            stitched_px,
            frames,
            state: "done".to_string(),
            axis,
        },
    );
    Ok(())
}

fn write_telemetry(path: &Path, telemetry: &LiveLongshotTelemetry) -> Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    serde_json::to_writer(&mut file, telemetry)?;
    file.flush()?;
    file.persist(path)?;
    Ok(())
}
