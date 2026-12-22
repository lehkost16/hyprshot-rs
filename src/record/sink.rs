use anyhow::{Context, Result};
use gifski::collector::{ImgVec, RGBA8};
use image::RgbaImage;
use image::imageops::FilterType;
use std::fs::{self, File};
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::thread::JoinHandle;
use std::time::Duration;

/// Converts byte/s (`"5 MB"`, `"800 KB"`) or Mbps (`"12M"`) specs to bps (default 40 Mbps).
pub(crate) fn bitrate_bps_from_spec(spec: &str) -> usize {
    let lower = spec.trim().to_ascii_lowercase();
    if let Some(num) = lower.strip_suffix("mb")
        && let Ok(val) = num.trim().parse::<f64>()
        && val > 0.0
    {
        return (val * 8.0).round().clamp(2.0, 96.0) as usize * 1_000_000;
    }
    if let Some(num) = lower.strip_suffix("kb")
        && let Ok(val) = num.trim().parse::<f64>()
        && val > 0.0
    {
        return (val * 8.0).round().max(500.0) as usize * 1_000;
    }
    if let Some(num) = lower.strip_suffix('m')
        && let Ok(val) = num.trim().parse::<f64>()
        && val > 0.0
    {
        return (val * 1_000_000.0).round() as usize;
    }
    40_000_000
}

/// Unified per-recording encoder sink. Frames arrive tightly packed with monotonic PTS.
pub(crate) trait VideoSink {
    fn push_frame(&mut self, bytes: &[u8], width: u32, height: u32, pts: Duration) -> Result<()>;
    fn finish(self: Box<Self>) -> Result<()>;
}

/// Direct streaming GIF encoder via `gifski` (zero intermediate video file or ffmpeg).
pub(crate) struct GifSink {
    collector: Option<gifski::Collector>,
    writer_handle: Option<JoinHandle<Result<()>>>,
    frame_idx: usize,
    last_pts: Option<Duration>,
    max_width: usize,
    output: PathBuf,
}

impl GifSink {
    pub(crate) fn new(output: &Path, quality: &str) -> Result<Self> {
        let (gif_quality, max_width) = hyshot_editor::gif_quality_params(quality);
        let settings = gifski::Settings {
            width: None,
            height: None,
            quality: gif_quality,
            fast: false,
            repeat: gifski::Repeat::Infinite,
        };
        let (collector, writer) = gifski::new(settings).context("Failed to initialize gifski")?;
        let out_file = BufWriter::new(
            File::create(output)
                .with_context(|| format!("Cannot create GIF {}", output.display()))?,
        );
        let writer_handle = std::thread::spawn(move || -> Result<()> {
            writer
                .write(out_file, &mut gifski::progress::NoProgress {})
                .map_err(anyhow::Error::from)
        });
        Ok(Self {
            collector: Some(collector),
            writer_handle: Some(writer_handle),
            frame_idx: 0,
            last_pts: None,
            max_width,
            output: output.to_path_buf(),
        })
    }
}

impl VideoSink for GifSink {
    fn push_frame(&mut self, bytes: &[u8], width: u32, height: u32, pts: Duration) -> Result<()> {
        let Some(collector) = self.collector.as_mut() else {
            anyhow::bail!("GifSink already closed");
        };
        if width == 0 || height == 0 {
            return Ok(());
        }
        // gifski requires strictly increasing presentation timestamps across frames.
        let pts_dur = match self.last_pts {
            Some(prev) if pts <= prev => prev + Duration::from_millis(1),
            _ => pts,
        };
        self.last_pts = Some(pts_dur);

        let (out_w, out_h) = super::gif_encode::scaled_gif_dimensions(
            width as usize,
            height as usize,
            self.max_width,
        );
        let pixels = if out_w == width as usize && out_h == height as usize {
            rgba_bytes_to_pixels(bytes)
        } else {
            let img = RgbaImage::from_raw(width, height, bytes.to_vec())
                .context("Invalid RGBA frame buffer size for GIF")?;
            let resized =
                image::imageops::resize(&img, out_w as u32, out_h as u32, FilterType::Lanczos3);
            rgba_bytes_to_pixels(resized.as_raw())
        };

        collector
            .add_frame_rgba(
                self.frame_idx,
                ImgVec::new(pixels, out_w, out_h),
                pts_dur.as_secs_f64(),
            )
            .context("Failed to queue GIF frame")?;
        self.frame_idx += 1;
        Ok(())
    }

    fn finish(mut self: Box<Self>) -> Result<()> {
        // Closing collector signals EOF to gifski's writer thread.
        drop(self.collector.take());
        if let Some(handle) = self.writer_handle.take() {
            handle
                .join()
                .map_err(|_| anyhow::anyhow!("gifski writer thread panicked"))??;
        }
        anyhow::ensure!(
            fs::metadata(&self.output)?.len() > 0,
            "gifski produced an empty GIF"
        );
        Ok(())
    }
}

impl Drop for GifSink {
    fn drop(&mut self) {
        drop(self.collector.take());
        if let Some(handle) = self.writer_handle.take() {
            let _ = handle.join();
        }
    }
}

fn rgba_bytes_to_pixels(bytes: &[u8]) -> Vec<RGBA8> {
    bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|p| RGBA8::new(p[0], p[1], p[2], p[3]))
        .collect()
}

/// Converts a packed raw capture frame (`rgba`, `rgb0`, `bgra`, `bgr0`) into packed RGBA8.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn raw_frame_to_rgba(
    bytes: &[u8],
    width: u32,
    height: u32,
    pixfmt: &str,
) -> Option<Vec<u8>> {
    let expected = (width as usize)
        .checked_mul(height as usize)?
        .checked_mul(4)?;
    if bytes.len() < expected {
        return None;
    }
    let slice = &bytes[..expected];
    match pixfmt {
        "rgba" => Some(slice.to_vec()),
        "rgb0" => {
            let mut out = slice.to_vec();
            for p in out.as_chunks_mut::<4>().0 {
                p[3] = 255;
            }
            Some(out)
        }
        "bgra" => {
            let mut out = vec![0u8; expected];
            for (src, dst) in slice
                .as_chunks::<4>()
                .0
                .iter()
                .zip(out.as_chunks_mut::<4>().0.iter_mut())
            {
                dst[0] = src[2];
                dst[1] = src[1];
                dst[2] = src[0];
                dst[3] = src[3];
            }
            Some(out)
        }
        "bgr0" => {
            let mut out = vec![0u8; expected];
            for (src, dst) in slice
                .as_chunks::<4>()
                .0
                .iter()
                .zip(out.as_chunks_mut::<4>().0.iter_mut())
            {
                dst[0] = src[2];
                dst[1] = src[1];
                dst[2] = src[0];
                dst[3] = 255;
            }
            Some(out)
        }
        _ => None,
    }
}

/// Best-effort poster PNG generation for video thumbnails (never fails a recording).
pub(crate) fn write_video_poster(poster_path: &Path, rgba: &[u8], width: u32, height: u32) {
    let Some(parent) = poster_path.parent() else {
        return;
    };
    let Some(img) = RgbaImage::from_raw(width, height, rgba.to_vec()) else {
        return;
    };
    let scaled = if width > 480 {
        image::DynamicImage::ImageRgba8(img)
            .resize(480, u32::MAX, FilterType::Triangle)
            .to_rgba8()
    } else {
        img
    };
    if fs::create_dir_all(parent).is_err() {
        return;
    }
    let Ok(bytes) = hyshot_kernels::codec::encode_png_auto(
        scaled.as_raw(),
        scaled.width(),
        scaled.height(),
        image::codecs::png::CompressionType::Fast,
        image::codecs::png::FilterType::Sub,
    ) else {
        return;
    };
    if let Ok(mut tmp) = tempfile::Builder::new().suffix(".png").tempfile_in(parent) {
        use std::io::Write as _;
        if tmp.write_all(&bytes).is_ok() {
            let _ = tmp.persist(poster_path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gif_sink_encodes_multiframe_gif_readable_by_image() {
        use image::AnimationDecoder as _;
        use image::codecs::gif::GifDecoder;

        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("direct.gif");
        let (w, h) = (32u32, 24u32);
        let mut sink = Box::new(GifSink::new(&dest, "balanced").unwrap());
        for f in 0..4u32 {
            let mut rgba = Vec::with_capacity((w * h * 4) as usize);
            for y in 0..h {
                for x in 0..w {
                    rgba.extend_from_slice(&[
                        ((x * 7 + f * 40) % 256) as u8,
                        ((y * 9 + f * 20) % 256) as u8,
                        180,
                        255,
                    ]);
                }
            }
            sink.push_frame(&rgba, w, h, Duration::from_millis(f as u64 * 100))
                .unwrap();
        }
        sink.finish().unwrap();

        let file = File::open(&dest).unwrap();
        let decoder = GifDecoder::new(std::io::BufReader::new(file)).unwrap();
        let frames = decoder.into_frames().collect_frames().unwrap();
        assert_eq!(frames.len(), 4);
        assert_eq!(frames[0].buffer().dimensions(), (w, h));
    }

    #[test]
    fn raw_frame_to_rgba_converts_bgr0_and_write_video_poster_writes_png() {
        let bgr0 = [10u8, 20, 30, 0, 40, 50, 60, 0];
        let rgba = raw_frame_to_rgba(&bgr0, 2, 1, "bgr0").unwrap();
        assert_eq!(rgba, vec![30, 20, 10, 255, 60, 50, 40, 255]);

        let dir = tempfile::tempdir().unwrap();
        let poster = dir.path().join("posters/sample.mp4.png");
        write_video_poster(&poster, &rgba, 2, 1);
        let decoded = image::open(&poster).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (2, 1));
    }

    #[test]
    fn bitrate_bps_from_spec_parses_all_supported_units() {
        assert_eq!(bitrate_bps_from_spec("5MB"), 40_000_000);
        assert_eq!(bitrate_bps_from_spec("800 KB"), 6_400_000);
        assert_eq!(bitrate_bps_from_spec("12M"), 12_000_000);
        assert_eq!(bitrate_bps_from_spec("invalid"), 40_000_000);
    }
}
