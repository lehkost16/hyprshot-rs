//! In-process libavcodec / libavformat MP4 encoder (VAAPI -> libx264 fallback + PulseAudio AAC).

use anyhow::{Context, Result, bail};
use ffmpeg_next::codec::{self, encoder};
use ffmpeg_next::ffi;
use ffmpeg_next::format::{self, Pixel, Sample};
use ffmpeg_next::media::Type as MediaType;
use ffmpeg_next::software;
use ffmpeg_next::{ChannelLayout, Dictionary, Packet, Rational, frame};
use image::RgbaImage;
use std::ffi::CString;
use std::path::Path;
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, OnceLock};
use std::thread::JoinHandle;
use std::time::Duration;

static FFMPEG_INIT: OnceLock<Result<(), String>> = OnceLock::new();

fn ensure_ffmpeg_init(debug: bool) -> Result<()> {
    FFMPEG_INIT
        .get_or_init(|| {
            ffmpeg_next::init().map_err(|e| e.to_string())?;
            ffmpeg_next::device::register_all();
            Ok(())
        })
        .clone()
        .map_err(|e| anyhow::anyhow!("ffmpeg init failed: {e}"))?;
    ffmpeg_next::log::set_level(if debug {
        ffmpeg_next::log::Level::Warning
    } else {
        ffmpeg_next::log::Level::Error
    });
    Ok(())
}

struct AvBufferGuard(*mut ffi::AVBufferRef);

impl Drop for AvBufferGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { ffi::av_buffer_unref(&mut self.0) };
        }
    }
}

struct EncodedAudioPacket {
    packet: Packet,
    src_tb: Rational,
}

enum VideoBackend {
    Software {
        yuv: frame::Video,
    },
    Vaapi {
        _hw_dev: AvBufferGuard,
        hw_frames: AvBufferGuard,
        nv12: frame::Video,
    },
}

pub(crate) struct LibavSink {
    src_w: u32,
    src_h: u32,
    src_pixfmt: Pixel,
    sws: software::scaling::Context,
    backend: VideoBackend,
    video_enc: encoder::Video,
    video_stream_index: usize,
    video_tb: Rational,
    octx: format::context::Output,
    audio_rx: Option<Receiver<EncodedAudioPacket>>,
    audio_stop: Option<Arc<AtomicBool>>,
    audio_thread: Option<JoinHandle<()>>,
    audio_stream_index: Option<usize>,
    last_pts_ms: Option<i64>,
}

pub(crate) struct LibavOptions<'a> {
    pub output: &'a Path,
    pub width: u32,
    pub height: u32,
    pub pixfmt: &'a str,
    pub fps: u32,
    pub bitrate_spec: &'a str,
    pub hw: bool,
    pub audio: bool,
    pub debug: bool,
}

impl LibavSink {
    pub(crate) fn new(opts: LibavOptions<'_>) -> Result<Self> {
        ensure_ffmpeg_init(opts.debug)?;
        anyhow::ensure!(
            opts.width > 0 && opts.height > 0,
            "Invalid video dimensions {}x{}",
            opts.width,
            opts.height
        );

        let enc_w = (opts.width + 1) & !1;
        let enc_h = (opts.height + 1) & !1;
        let src_pixfmt = parse_src_pixel(opts.pixfmt)?;
        let bitrate = super::sink::bitrate_bps_from_spec(opts.bitrate_spec);
        let fps = opts.fps.clamp(1, 240);

        let mut octx = format::output(opts.output)
            .with_context(|| format!("Cannot create MP4 output at {}", opts.output.display()))?;
        let global_header = octx.format().flags().contains(format::Flags::GLOBAL_HEADER);

        let (video_enc, backend, sws) = init_video_encoder(
            opts.width,
            opts.height,
            src_pixfmt,
            enc_w,
            enc_h,
            fps,
            bitrate,
            global_header,
            opts.hw,
            opts.debug,
        )?;

        let video_stream_index = {
            let mut stream = octx
                .add_stream(video_enc.codec())
                .context("Failed to add MP4 video stream")?;
            stream.set_parameters(&video_enc);
            stream.set_time_base(Rational(1, 1000));
            stream.index()
        };

        let mut audio_setup = if opts.audio {
            match setup_audio_capture(global_header, opts.debug) {
                Ok(setup) => Some(setup),
                Err(err) => {
                    eprintln!("Desktop audio unavailable, recording video only: {err:#}");
                    None
                }
            }
        } else {
            None
        };

        let audio_stream_index = if let Some(ref setup) = audio_setup {
            let mut stream = octx
                .add_stream(setup.encoder.codec())
                .context("Failed to add MP4 audio stream")?;
            stream.set_parameters(&setup.encoder);
            stream.set_time_base(setup.encoder.time_base());
            Some(stream.index())
        } else {
            None
        };

        let mut mux_opts = Dictionary::new();
        mux_opts.set("movflags", "+faststart");
        octx.write_header_with(mux_opts)
            .context("Failed to write MP4 header")?;

        let video_tb = octx
            .stream(video_stream_index)
            .context("Missing MP4 video stream")?
            .time_base();

        let (audio_rx, audio_stop, audio_thread) = if let Some(setup) = audio_setup.take() {
            let (tx, rx) = mpsc::channel();
            let stop = setup.stop.clone();
            let handle = std::thread::spawn(move || run_audio_capture_loop(setup, tx));
            (Some(rx), Some(stop), Some(handle))
        } else {
            (None, None, None)
        };

        Ok(Self {
            src_w: opts.width,
            src_h: opts.height,
            src_pixfmt,
            sws,
            backend,
            video_enc,
            video_stream_index,
            video_tb,
            octx,
            audio_rx,
            audio_stop,
            audio_thread,
            audio_stream_index,
            last_pts_ms: None,
        })
    }

    fn drain_video_packets(&mut self) -> Result<()> {
        let mut pkt = Packet::empty();
        while self.video_enc.receive_packet(&mut pkt).is_ok() {
            pkt.set_stream(self.video_stream_index);
            pkt.rescale_ts(Rational(1, 1000), self.video_tb);
            pkt.write_interleaved(&mut self.octx)
                .context("Failed writing encoded video packet")?;
        }
        Ok(())
    }

    fn drain_audio_packets(&mut self) -> Result<()> {
        let (Some(rx), Some(stream_idx)) = (self.audio_rx.as_ref(), self.audio_stream_index) else {
            return Ok(());
        };
        let dst_tb = self
            .octx
            .stream(stream_idx)
            .context("Missing MP4 audio stream")?
            .time_base();
        while let Ok(mut item) = rx.try_recv() {
            item.packet.set_stream(stream_idx);
            item.packet.rescale_ts(item.src_tb, dst_tb);
            item.packet
                .write_interleaved(&mut self.octx)
                .context("Failed writing encoded audio packet")?;
        }
        Ok(())
    }
}

impl super::sink::VideoSink for LibavSink {
    fn push_frame(&mut self, bytes: &[u8], width: u32, height: u32, pts: Duration) -> Result<()> {
        anyhow::ensure!(
            width == self.src_w && height == self.src_h,
            "Frame dimension mismatch: expected {}x{}, got {}x{}",
            self.src_w,
            self.src_h,
            width,
            height
        );
        let needed = (width as usize)
            .checked_mul(height as usize)
            .and_then(|n| n.checked_mul(4))
            .context("Frame byte size overflow")?;
        anyhow::ensure!(bytes.len() >= needed, "Truncated raw capture frame");

        let pts_ms = match self.last_pts_ms {
            Some(prev) => (pts.as_millis() as i64).max(prev + 1),
            None => 0,
        };
        self.last_pts_ms = Some(pts_ms);

        let mut src_frame = frame::Video::new(self.src_pixfmt, width, height);
        let dst_stride = src_frame.stride(0);
        let src_row_bytes = width as usize * 4;
        {
            let dst_buf = src_frame.data_mut(0);
            for row in 0..height as usize {
                let s = &bytes[row * src_row_bytes..(row + 1) * src_row_bytes];
                let d = &mut dst_buf[row * dst_stride..row * dst_stride + src_row_bytes];
                d.copy_from_slice(s);
            }
        }

        match &mut self.backend {
            VideoBackend::Software { yuv } => {
                self.sws
                    .run(&src_frame, yuv)
                    .context("YUV420P scaling failed")?;
                yuv.set_pts(Some(pts_ms));
                self.video_enc
                    .send_frame(yuv)
                    .context("Failed sending frame to libx264")?;
            }
            VideoBackend::Vaapi {
                hw_frames, nv12, ..
            } => {
                self.sws
                    .run(&src_frame, nv12)
                    .context("NV12 scaling failed")?;
                let mut hw_frame = frame::Video::empty();
                unsafe {
                    let rc = ffi::av_hwframe_get_buffer(hw_frames.0, hw_frame.as_mut_ptr(), 0);
                    anyhow::ensure!(rc == 0, "av_hwframe_get_buffer failed: {rc}");
                    let rc = ffi::av_hwframe_transfer_data(hw_frame.as_mut_ptr(), nv12.as_ptr(), 0);
                    anyhow::ensure!(rc == 0, "av_hwframe_transfer_data failed: {rc}");
                }
                hw_frame.set_pts(Some(pts_ms));
                self.video_enc
                    .send_frame(&hw_frame)
                    .context("Failed sending frame to h264_vaapi")?;
            }
        }

        self.drain_video_packets()?;
        self.drain_audio_packets()?;
        Ok(())
    }

    fn finish(mut self: Box<Self>) -> Result<()> {
        if let Some(stop) = self.audio_stop.take() {
            stop.store(true, Ordering::Relaxed);
        }
        if let Some(handle) = self.audio_thread.take() {
            let _ = handle.join();
        }
        self.drain_audio_packets()?;
        self.video_enc
            .send_eof()
            .context("Failed flushing video encoder")?;
        self.drain_video_packets()?;
        self.octx
            .write_trailer()
            .context("Failed writing MP4 trailer")?;
        Ok(())
    }
}

impl Drop for LibavSink {
    fn drop(&mut self) {
        if let Some(stop) = self.audio_stop.take() {
            stop.store(true, Ordering::Relaxed);
        }
        if let Some(handle) = self.audio_thread.take() {
            let _ = handle.join();
        }
    }
}

fn parse_src_pixel(pixfmt: &str) -> Result<Pixel> {
    match pixfmt {
        "rgba" => Ok(Pixel::RGBA),
        "bgra" => Ok(Pixel::BGRA),
        "bgr0" => Ok(Pixel::from(ffi::AVPixelFormat::AV_PIX_FMT_BGR0)),
        "rgb0" => Ok(Pixel::from(ffi::AVPixelFormat::AV_PIX_FMT_RGB0)),
        other => bail!("Unsupported capture pixel format '{other}'"),
    }
}

#[allow(clippy::too_many_arguments)]
fn init_video_encoder(
    src_w: u32,
    src_h: u32,
    src_pixfmt: Pixel,
    enc_w: u32,
    enc_h: u32,
    fps: u32,
    bitrate: usize,
    global_header: bool,
    hw: bool,
    debug: bool,
) -> Result<(encoder::Video, VideoBackend, software::scaling::Context)> {
    if hw {
        match init_vaapi_video(
            src_w,
            src_h,
            src_pixfmt,
            enc_w,
            enc_h,
            fps,
            bitrate,
            global_header,
        ) {
            Ok(vaapi) => return Ok(vaapi),
            Err(err) => {
                if debug {
                    eprintln!("h264_vaapi unavailable, falling back to libx264: {err:#}");
                }
            }
        }
    }
    init_x264_video(
        src_w,
        src_h,
        src_pixfmt,
        enc_w,
        enc_h,
        fps,
        bitrate,
        global_header,
    )
}

#[allow(clippy::too_many_arguments)]
fn init_vaapi_video(
    src_w: u32,
    src_h: u32,
    src_pixfmt: Pixel,
    enc_w: u32,
    enc_h: u32,
    fps: u32,
    bitrate: usize,
    global_header: bool,
) -> Result<(encoder::Video, VideoBackend, software::scaling::Context)> {
    let render_node = super::worker::pick_vaapi_render_device()?;
    let codec =
        encoder::find_by_name("h264_vaapi").context("h264_vaapi codec unavailable in libav")?;

    let dev_cstr = CString::new(render_node.to_string_lossy().as_bytes())?;
    let mut hw_dev_raw: *mut ffi::AVBufferRef = ptr::null_mut();
    let rc = unsafe {
        ffi::av_hwdevice_ctx_create(
            &mut hw_dev_raw,
            ffi::AVHWDeviceType::AV_HWDEVICE_TYPE_VAAPI,
            dev_cstr.as_ptr(),
            ptr::null_mut(),
            0,
        )
    };
    anyhow::ensure!(
        rc == 0 && !hw_dev_raw.is_null(),
        "av_hwdevice_ctx_create({}) failed: {rc}",
        render_node.display()
    );
    let hw_dev = AvBufferGuard(hw_dev_raw);

    let hw_frames_raw = unsafe { ffi::av_hwframe_ctx_alloc(hw_dev.0) };
    anyhow::ensure!(!hw_frames_raw.is_null(), "av_hwframe_ctx_alloc failed");
    let hw_frames = AvBufferGuard(hw_frames_raw);

    unsafe {
        let frames_ctx = &mut *((*hw_frames.0).data as *mut ffi::AVHWFramesContext);
        frames_ctx.format = ffi::AVPixelFormat::AV_PIX_FMT_VAAPI;
        frames_ctx.sw_format = ffi::AVPixelFormat::AV_PIX_FMT_NV12;
        frames_ctx.width = enc_w as i32;
        frames_ctx.height = enc_h as i32;
        frames_ctx.initial_pool_size = 20;
        let rc = ffi::av_hwframe_ctx_init(hw_frames.0);
        anyhow::ensure!(rc == 0, "av_hwframe_ctx_init failed: {rc}");
    }

    let mut ctx = codec::context::Context::new_with_codec(codec);
    if global_header {
        ctx.set_flags(codec::Flags::GLOBAL_HEADER);
    }
    let mut video = ctx.encoder().video()?;
    video.set_width(enc_w);
    video.set_height(enc_h);
    video.set_format(Pixel::VAAPI);
    video.set_time_base(Rational(1, 1000));
    video.set_frame_rate(Some(Rational(fps as i32, 1)));
    video.set_bit_rate(bitrate);
    video.set_gop(fps * 2);

    unsafe {
        (*video.as_mut_ptr()).hw_frames_ctx = ffi::av_buffer_ref(hw_frames.0);
    }

    let opened = video
        .open_with(Dictionary::new())
        .context("Failed opening h264_vaapi encoder")?;

    let sws = software::scaling::Context::get(
        src_pixfmt,
        src_w,
        src_h,
        Pixel::NV12,
        enc_w,
        enc_h,
        software::scaling::Flags::BILINEAR,
    )
    .context("Failed creating NV12 scaler for VAAPI")?;

    Ok((
        opened,
        VideoBackend::Vaapi {
            _hw_dev: hw_dev,
            hw_frames,
            nv12: frame::Video::new(Pixel::NV12, enc_w, enc_h),
        },
        sws,
    ))
}

#[allow(clippy::too_many_arguments)]
fn init_x264_video(
    src_w: u32,
    src_h: u32,
    src_pixfmt: Pixel,
    enc_w: u32,
    enc_h: u32,
    fps: u32,
    bitrate: usize,
    global_header: bool,
) -> Result<(encoder::Video, VideoBackend, software::scaling::Context)> {
    let codec = encoder::find_by_name("libx264")
        .or_else(|| encoder::find(codec::Id::H264))
        .context("No H.264 encoder available in libav")?;

    let mut ctx = codec::context::Context::new_with_codec(codec);
    if global_header {
        ctx.set_flags(codec::Flags::GLOBAL_HEADER);
    }
    let mut video = ctx.encoder().video()?;
    video.set_width(enc_w);
    video.set_height(enc_h);
    video.set_format(Pixel::YUV420P);
    video.set_time_base(Rational(1, 1000));
    video.set_frame_rate(Some(Rational(fps as i32, 1)));
    video.set_bit_rate(bitrate);
    video.set_max_bit_rate(bitrate);
    video.set_gop(fps * 2);

    let mut opts = Dictionary::new();
    opts.set("preset", "veryfast");
    opts.set("tune", "zerolatency");
    opts.set("crf", "20");

    let opened = video
        .open_with(opts)
        .context("Failed opening libx264 encoder")?;

    let sws = software::scaling::Context::get(
        src_pixfmt,
        src_w,
        src_h,
        Pixel::YUV420P,
        enc_w,
        enc_h,
        software::scaling::Flags::BILINEAR,
    )
    .context("Failed creating YUV420P scaler")?;

    Ok((
        opened,
        VideoBackend::Software {
            yuv: frame::Video::new(Pixel::YUV420P, enc_w, enc_h),
        },
        sws,
    ))
}

struct AudioCaptureSetup {
    ictx: format::context::Input,
    stream_index: usize,
    decoder: ffmpeg_next::decoder::Audio,
    resampler: software::resampling::Context,
    encoder: encoder::Audio,
    stop: Arc<AtomicBool>,
    // Raw Arc pointer passed as AVIOInterruptCB.opaque; reclaimed via Arc::from_raw in Drop.
    stop_cb_ptr: *const AtomicBool,
}

unsafe impl Send for AudioCaptureSetup {}

impl Drop for AudioCaptureSetup {
    fn drop(&mut self) {
        if !self.stop_cb_ptr.is_null() {
            unsafe {
                // Zero callback before decrementing Arc refcount so closing ictx never invokes freed state.
                (*self.ictx.as_mut_ptr()).interrupt_callback.callback = None;
                (*self.ictx.as_mut_ptr()).interrupt_callback.opaque = ptr::null_mut();
                drop(Arc::from_raw(self.stop_cb_ptr));
            }
            self.stop_cb_ptr = ptr::null();
        }
    }
}

unsafe extern "C" fn audio_interrupt_cb(opaque: *mut libc::c_void) -> libc::c_int {
    if opaque.is_null() {
        return 0;
    }
    let flag = unsafe { &*(opaque as *const AtomicBool) };
    i32::from(flag.load(Ordering::Relaxed))
}

fn setup_audio_capture(global_header: bool, debug: bool) -> Result<AudioCaptureSetup> {
    let source = super::worker::default_desktop_audio_source();
    let in_fmt = unsafe { ffi::av_find_input_format(c"pulse".as_ptr()) };
    anyhow::ensure!(!in_fmt.is_null(), "PulseAudio input format unavailable");

    let stop = Arc::new(AtomicBool::new(false));
    let stop_cb_ptr = Arc::into_raw(stop.clone());

    let mut fmt_ctx = unsafe { ffi::avformat_alloc_context() };
    if fmt_ctx.is_null() {
        unsafe { drop(Arc::from_raw(stop_cb_ptr)) };
        bail!("avformat_alloc_context failed");
    }
    unsafe {
        (*fmt_ctx).interrupt_callback = ffi::AVIOInterruptCB {
            callback: Some(audio_interrupt_cb),
            opaque: stop_cb_ptr.cast_mut().cast(),
        };
    }

    let source_cstr = CString::new(source.as_str())?;
    let rc = unsafe {
        ffi::avformat_open_input(&mut fmt_ctx, source_cstr.as_ptr(), in_fmt, ptr::null_mut())
    };
    if rc < 0 {
        unsafe { drop(Arc::from_raw(stop_cb_ptr)) };
        bail!("Cannot open PulseAudio source '{source}' (err {rc})");
    }
    let ictx = unsafe { format::context::Input::wrap(fmt_ctx) };

    if debug {
        eprintln!("Capturing desktop audio from PulseAudio source '{source}'");
    }

    let (stream_index, decoder) = {
        let stream = ictx
            .streams()
            .best(MediaType::Audio)
            .context("No audio stream from PulseAudio source")?;
        let idx = stream.index();
        let dec = codec::context::Context::from_parameters(stream.parameters())?
            .decoder()
            .audio()?;
        (idx, dec)
    };

    let dst_rate = 48_000u32;
    let dst_layout = ChannelLayout::STEREO;
    let dst_sample = Sample::F32(format::sample::Type::Planar);

    let aac = encoder::find(codec::Id::AAC).context("AAC encoder unavailable in libav")?;
    let mut enc_ctx = codec::context::Context::new_with_codec(aac);
    if global_header {
        enc_ctx.set_flags(codec::Flags::GLOBAL_HEADER);
    }
    let mut a_enc = enc_ctx.encoder().audio()?;
    a_enc.set_rate(dst_rate as i32);
    a_enc.set_channel_layout(dst_layout);
    a_enc.set_format(dst_sample);
    a_enc.set_bit_rate(128_000);
    a_enc.set_time_base(Rational(1, dst_rate as i32));
    let encoder = a_enc
        .open_with(Dictionary::new())
        .context("Failed opening AAC encoder")?;

    let src_layout = if decoder.channel_layout().bits() == 0 {
        ChannelLayout::default(decoder.channels() as i32)
    } else {
        decoder.channel_layout()
    };
    let resampler = software::resampling::Context::get(
        decoder.format(),
        src_layout,
        decoder.rate(),
        dst_sample,
        dst_layout,
        dst_rate,
    )
    .context("Failed creating audio resampler")?;

    Ok(AudioCaptureSetup {
        ictx,
        stream_index,
        decoder,
        resampler,
        encoder,
        stop,
        stop_cb_ptr,
    })
}

fn run_audio_capture_loop(mut setup: AudioCaptureSetup, tx: Sender<EncodedAudioPacket>) {
    // Reclaim the extra Arc refcount held by interrupt_callback before Drop runs Box::from_raw?
    // Wait: let's fix Drop below so it ONLY calls Arc::from_raw cleanly!
    let frame_size = setup.encoder.frame_size().max(1024) as usize;
    let enc_tb = setup.encoder.time_base();
    let mut left: Vec<f32> = Vec::with_capacity(frame_size * 2);
    let mut right: Vec<f32> = Vec::with_capacity(frame_size * 2);
    let mut next_pts: i64 = 0;

    let mut decoded = frame::Audio::empty();
    let mut resampled = frame::Audio::empty();

    let drain_encoded = |enc: &mut encoder::Audio| {
        let mut pkt = Packet::empty();
        while enc.receive_packet(&mut pkt).is_ok() {
            if tx
                .send(EncodedAudioPacket {
                    packet: pkt,
                    src_tb: enc_tb,
                })
                .is_err()
            {
                return;
            }
            pkt = Packet::empty();
        }
    };

    'outer: while !setup.stop.load(Ordering::Relaxed) {
        for (stream, packet) in setup.ictx.packets() {
            if setup.stop.load(Ordering::Relaxed) {
                break 'outer;
            }
            if stream.index() != setup.stream_index {
                continue;
            }
            if setup.decoder.send_packet(&packet).is_err() {
                continue;
            }
            while setup.decoder.receive_frame(&mut decoded).is_ok() {
                if setup.resampler.run(&decoded, &mut resampled).is_err() {
                    continue;
                }
                let n = resampled.samples();
                if n == 0 {
                    continue;
                }
                left.extend_from_slice(&resampled.plane::<f32>(0)[..n]);
                right.extend_from_slice(&resampled.plane::<f32>(1)[..n]);

                while left.len() >= frame_size && right.len() >= frame_size {
                    let mut chunk = frame::Audio::new(
                        Sample::F32(format::sample::Type::Planar),
                        frame_size,
                        ChannelLayout::STEREO,
                    );
                    chunk.set_rate(48_000);
                    chunk.set_pts(Some(next_pts));
                    chunk.plane_mut::<f32>(0)[..frame_size].copy_from_slice(&left[..frame_size]);
                    chunk.plane_mut::<f32>(1)[..frame_size].copy_from_slice(&right[..frame_size]);
                    left.drain(..frame_size);
                    right.drain(..frame_size);
                    next_pts += frame_size as i64;
                    if setup.encoder.send_frame(&chunk).is_ok() {
                        drain_encoded(&mut setup.encoder);
                    }
                }
            }
        }
        if setup.stop.load(Ordering::Relaxed) {
            break;
        }
    }

    let _ = setup.encoder.send_eof();
    drain_encoded(&mut setup.encoder);
}

/// Decodes a video file into bounded, downscaled `(RgbaImage, delay_ms)` frames for
/// smooth in-app animated preview without launching an external player.
pub(crate) fn decode_video_preview_frames(
    path: &Path,
    max_w: u32,
    max_h: u32,
) -> Option<Vec<(RgbaImage, u32)>> {
    const MAX_PREVIEW_BYTES: usize = 48 * 1024 * 1024;
    const MAX_PREVIEW_FRAMES: usize = 240;
    const MIN_FRAME_STEP_MS: i64 = 66; // ~15 fps cap keeps 15s recordings smooth and light.

    ensure_ffmpeg_init(false).ok()?;
    let mut ictx = format::input(path).ok()?;
    let stream = ictx.streams().best(MediaType::Video)?;
    let stream_idx = stream.index();
    let tb = stream.time_base();
    let tb_num = i64::from(tb.numerator());
    let tb_den = i64::from(tb.denominator()).max(1);
    let mut decoder = codec::context::Context::from_parameters(stream.parameters())
        .ok()?
        .decoder()
        .video()
        .ok()?;

    let mut decoded = frame::Video::empty();
    let mut sws_cache: Option<(Pixel, u32, u32, u32, u32, software::scaling::Context)> = None;
    let mut frames: Vec<(RgbaImage, i64)> = Vec::new();
    let mut total_bytes: usize = 0;
    let mut last_kept_ms: Option<i64> = None;
    let mut fallback_ms: i64 = 0;

    let mut push_decoded = |frame: &frame::Video| -> bool {
        let src_w = frame.width();
        let src_h = frame.height();
        if src_w == 0 || src_h == 0 {
            return true;
        }
        let pts_ms = frame
            .timestamp()
            .map(|ts| ts.saturating_mul(tb_num).saturating_mul(1000) / tb_den)
            .unwrap_or_else(|| {
                let cur = fallback_ms;
                fallback_ms += 33;
                cur
            });
        if let Some(prev) = last_kept_ms
            && pts_ms - prev < MIN_FRAME_STEP_MS
        {
            return true;
        }

        let scale_w = (max_w.max(1) as f64 / src_w as f64).min(1.0);
        let scale_h = (max_h.max(1) as f64 / src_h as f64).min(1.0);
        let scale = scale_w.min(scale_h);
        let target_w = ((src_w as f64 * scale).round() as u32).max(1);
        let target_h = ((src_h as f64 * scale).round() as u32).max(1);

        let frame_bytes = (target_w as usize)
            .saturating_mul(target_h as usize)
            .saturating_mul(4);
        if total_bytes.saturating_add(frame_bytes) > MAX_PREVIEW_BYTES
            || frames.len() >= MAX_PREVIEW_FRAMES
        {
            return false;
        }

        let need_rebuild = !matches!(
            sws_cache,
            Some((fmt, w, h, tw, th, _))
                if fmt == frame.format() && w == src_w && h == src_h && tw == target_w && th == target_h
        );
        if need_rebuild {
            let Ok(ctx) = software::scaling::Context::get(
                frame.format(),
                src_w,
                src_h,
                Pixel::RGBA,
                target_w,
                target_h,
                software::scaling::Flags::BILINEAR,
            ) else {
                return true;
            };
            sws_cache = Some((frame.format(), src_w, src_h, target_w, target_h, ctx));
        }

        let Some((_, _, _, _, _, ref mut sws)) = sws_cache else {
            return true;
        };
        let mut rgba_frame = frame::Video::new(Pixel::RGBA, target_w, target_h);
        if sws.run(frame, &mut rgba_frame).is_err() {
            return true;
        }
        let stride = rgba_frame.stride(0);
        let row_bytes = target_w as usize * 4;
        let src = rgba_frame.data(0);
        let mut out = Vec::with_capacity(row_bytes * target_h as usize);
        for row in 0..target_h as usize {
            out.extend_from_slice(&src[row * stride..row * stride + row_bytes]);
        }
        if let Some(img) = RgbaImage::from_raw(target_w, target_h, out) {
            total_bytes += frame_bytes;
            last_kept_ms = Some(pts_ms);
            frames.push((img, pts_ms));
        }
        frames.len() < MAX_PREVIEW_FRAMES
    };

    let mut full = false;
    'packets: for (s, packet) in ictx.packets() {
        if s.index() != stream_idx {
            continue;
        }
        if decoder.send_packet(&packet).is_err() {
            continue;
        }
        while decoder.receive_frame(&mut decoded).is_ok() {
            if !push_decoded(&decoded) {
                full = true;
                break 'packets;
            }
        }
    }
    if !full {
        let _ = decoder.send_eof();
        while decoder.receive_frame(&mut decoded).is_ok() {
            if !push_decoded(&decoded) {
                break;
            }
        }
    }

    if frames.is_empty() {
        return None;
    }

    let mut result = Vec::with_capacity(frames.len());
    for i in 0..frames.len() {
        let delay_ms = if i + 1 < frames.len() {
            (frames[i + 1].1 - frames[i].1).clamp(33, 500) as u32
        } else if i > 0 {
            (frames[i].1 - frames[i - 1].1).clamp(33, 500) as u32
        } else {
            100
        };
        result.push((frames[i].0.clone(), delay_ms));
    }
    Some(result)
}

/// Decodes the first video frame from `path` into tightly-packed RGBA8 scaled to `max_w`.
pub(crate) fn decode_first_video_frame_rgba(path: &Path, max_w: u32) -> Option<RgbaImage> {
    ensure_ffmpeg_init(false).ok()?;
    let mut ictx = format::input(path).ok()?;
    let stream = ictx.streams().best(MediaType::Video)?;
    let stream_idx = stream.index();
    let mut decoder = codec::context::Context::from_parameters(stream.parameters())
        .ok()?
        .decoder()
        .video()
        .ok()?;

    let mut decoded = frame::Video::empty();
    for (s, packet) in ictx.packets() {
        if s.index() != stream_idx {
            continue;
        }
        if decoder.send_packet(&packet).is_err() {
            continue;
        }
        if decoder.receive_frame(&mut decoded).is_ok() {
            return scale_video_frame_to_rgba(&decoded, max_w);
        }
    }
    let _ = decoder.send_eof();
    if decoder.receive_frame(&mut decoded).is_ok() {
        return scale_video_frame_to_rgba(&decoded, max_w);
    }
    None
}

fn scale_video_frame_to_rgba(decoded: &frame::Video, max_w: u32) -> Option<RgbaImage> {
    let src_w = decoded.width();
    let src_h = decoded.height();
    if src_w == 0 || src_h == 0 {
        return None;
    }
    let target_w = src_w.min(max_w.max(1));
    let target_h = ((src_h as u64 * target_w as u64) / src_w as u64).max(1) as u32;

    let mut sws = software::scaling::Context::get(
        decoded.format(),
        src_w,
        src_h,
        Pixel::RGBA,
        target_w,
        target_h,
        software::scaling::Flags::BILINEAR,
    )
    .ok()?;
    let mut rgba_frame = frame::Video::new(Pixel::RGBA, target_w, target_h);
    sws.run(decoded, &mut rgba_frame).ok()?;

    let stride = rgba_frame.stride(0);
    let row_bytes = target_w as usize * 4;
    let src = rgba_frame.data(0);
    let mut out = Vec::with_capacity(row_bytes * target_h as usize);
    for row in 0..target_h as usize {
        out.extend_from_slice(&src[row * stride..row * stride + row_bytes]);
    }
    RgbaImage::from_raw(target_w, target_h, out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::record::sink::VideoSink as _;

    #[test]
    fn libav_sink_encodes_and_decodes_first_frame_without_cli() {
        let dir = tempfile::tempdir().unwrap();
        let mp4 = dir.path().join("sample.mp4");
        let (w, h) = (64u32, 48u32);
        let mut sink = Box::new(
            LibavSink::new(LibavOptions {
                output: &mp4,
                width: w,
                height: h,
                pixfmt: "rgba",
                fps: 30,
                bitrate_spec: "2 MB",
                hw: false,
                audio: false,
                debug: false,
            })
            .unwrap(),
        );

        for f in 0..12u32 {
            let mut rgba = Vec::with_capacity((w * h * 4) as usize);
            for y in 0..h {
                for x in 0..w {
                    rgba.extend_from_slice(&[
                        ((x * 3 + f * 20) % 256) as u8,
                        ((y * 5 + f * 10) % 256) as u8,
                        180,
                        255,
                    ]);
                }
            }
            sink.push_frame(&rgba, w, h, Duration::from_millis(f as u64 * 33))
                .unwrap();
        }
        sink.finish().unwrap();

        assert!(std::fs::metadata(&mp4).unwrap().len() > 200);
        let decoded = decode_first_video_frame_rgba(&mp4, 480).unwrap();
        assert_eq!(decoded.dimensions(), (w, h));
        let preview_frames = decode_video_preview_frames(&mp4, 320, 240).unwrap();
        assert!(preview_frames.len() >= 2);
        assert_eq!(preview_frames[0].0.dimensions(), (w, h));
    }
}
