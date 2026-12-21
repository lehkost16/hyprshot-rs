//! Native macOS MP4 muxer/encoder backed by `AVAssetWriter` (VideoToolbox H.264 + AAC).

use anyhow::{Context, Result, bail};
use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_av_foundation::{
    AVAssetWriter, AVAssetWriterInput, AVAssetWriterInputPixelBufferAdaptor, AVFileTypeMPEG4,
    AVMediaTypeAudio, AVMediaTypeVideo, AVVideoAverageBitRateKey, AVVideoCodecKey,
    AVVideoCodecTypeH264, AVVideoCompressionPropertiesKey, AVVideoHeightKey, AVVideoWidthKey,
};
use objc2_core_media::{CMTime, CMTimeAdd, CMTimeMake};
use objc2_core_video::{
    CVPixelBuffer, CVPixelBufferCreate, CVPixelBufferGetBaseAddress, CVPixelBufferGetBytesPerRow,
    CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress,
    kCVPixelFormatType_32BGRA,
};
use objc2_foundation::{NSDictionary, NSNumber, NSString, NSURL};
use std::path::Path;
use std::sync::mpsc;
use std::time::Duration;

pub(crate) struct AvAssetWriterSink {
    writer: Retained<AVAssetWriter>,
    video_input: Retained<AVAssetWriterInput>,
    adaptor: Retained<AVAssetWriterInputPixelBufferAdaptor>,
    audio_input: Option<Retained<AVAssetWriterInput>>,
    enc_w: u32,
    enc_h: u32,
    session_origin: Option<CMTime>,
    last_pts_ms: Option<i64>,
}

impl AvAssetWriterSink {
    pub(crate) fn new(
        output: &Path,
        width: u32,
        height: u32,
        bitrate_spec: &str,
        audio: bool,
    ) -> Result<Self> {
        anyhow::ensure!(
            width > 0 && height > 0,
            "Invalid video dimensions {width}x{height}"
        );
        let enc_w = (width + 1) & !1;
        let enc_h = (height + 1) & !1;
        let bitrate = bitrate_bps_from_spec(bitrate_spec);

        let ns_path = NSString::from_str(&output.to_string_lossy());
        let url = NSURL::fileURLWithPath(&ns_path);
        let file_type = unsafe { AVFileTypeMPEG4 }.context("AVFileTypeMPEG4 unavailable")?;
        let writer = unsafe {
            AVAssetWriter::assetWriterWithURL_fileType_error(&url, file_type).map_err(|e| {
                anyhow::anyhow!("AVAssetWriter init failed: {}", e.localizedDescription())
            })?
        };
        unsafe { writer.setShouldOptimizeForNetworkUse(true) };

        // Video input (H.264 Hardware / VideoToolbox).
        let comp_props: Retained<NSDictionary<NSString, AnyObject>> = unsafe {
            let br_key = AVVideoAverageBitRateKey.context("Missing AVVideoAverageBitRateKey")?;
            let br_val = NSNumber::numberWithUnsignedInteger(bitrate);
            NSDictionary::from_slices(&[br_key], &[&*br_val as &AnyObject])
        };
        let video_settings: Retained<NSDictionary<NSString, AnyObject>> = unsafe {
            let k_codec = AVVideoCodecKey.context("Missing AVVideoCodecKey")?;
            let v_codec = AVVideoCodecTypeH264.context("Missing AVVideoCodecTypeH264")?;
            let k_w = AVVideoWidthKey.context("Missing AVVideoWidthKey")?;
            let k_h = AVVideoHeightKey.context("Missing AVVideoHeightKey")?;
            let k_comp = AVVideoCompressionPropertiesKey
                .context("Missing AVVideoCompressionPropertiesKey")?;
            let v_w = NSNumber::numberWithUnsignedInteger(enc_w as usize);
            let v_h = NSNumber::numberWithUnsignedInteger(enc_h as usize);
            NSDictionary::from_slices(
                &[k_codec, k_w, k_h, k_comp],
                &[
                    v_codec as &AnyObject,
                    &*v_w as &AnyObject,
                    &*v_h as &AnyObject,
                    &*comp_props as &AnyObject,
                ],
            )
        };

        let video_media = unsafe { AVMediaTypeVideo }.context("AVMediaTypeVideo unavailable")?;
        let video_input = unsafe {
            AVAssetWriterInput::assetWriterInputWithMediaType_outputSettings(
                video_media,
                Some(&video_settings),
            )
        };
        unsafe {
            video_input.setExpectsMediaDataInRealTime(true);
            writer.addInput(&video_input);
        }
        let adaptor = unsafe {
            AVAssetWriterInputPixelBufferAdaptor::assetWriterInputPixelBufferAdaptorWithAssetWriterInput_sourcePixelBufferAttributes(
                &video_input,
                None,
            )
        };

        let audio_input = if audio {
            let k_fmt = NSString::from_str("AVFormatIDKey");
            let k_rate = NSString::from_str("AVSampleRateKey");
            let k_ch = NSString::from_str("AVNumberOfChannelsKey");
            let k_br = NSString::from_str("AVEncoderBitRateKey");
            let v_fmt = NSNumber::numberWithUnsignedInteger(0x61616320); // kAudioFormatMPEG4AAC ('aac ')
            let v_rate = NSNumber::numberWithDouble(48_000.0);
            let v_ch = NSNumber::numberWithInteger(2);
            let v_br = NSNumber::numberWithInteger(128_000);
            let audio_settings: Retained<NSDictionary<NSString, AnyObject>> = unsafe {
                NSDictionary::from_slices(
                    &[&*k_fmt, &*k_rate, &*k_ch, &*k_br],
                    &[
                        &*v_fmt as &AnyObject,
                        &*v_rate as &AnyObject,
                        &*v_ch as &AnyObject,
                        &*v_br as &AnyObject,
                    ],
                )
            };
            let audio_media =
                unsafe { AVMediaTypeAudio }.context("AVMediaTypeAudio unavailable")?;
            let input = unsafe {
                AVAssetWriterInput::assetWriterInputWithMediaType_outputSettings(
                    audio_media,
                    Some(&audio_settings),
                )
            };
            unsafe {
                input.setExpectsMediaDataInRealTime(true);
                writer.addInput(&input);
            }
            Some(input)
        } else {
            None
        };

        if unsafe { !writer.startWriting() } {
            bail!("AVAssetWriter startWriting failed");
        }

        Ok(Self {
            writer,
            video_input,
            adaptor,
            audio_input,
            enc_w,
            enc_h,
            session_origin: None,
            last_pts_ms: None,
        })
    }

    pub(crate) fn push_video_cm(
        &mut self,
        rgba: &[u8],
        width: u32,
        height: u32,
        cm_pts: CMTime,
    ) -> Result<()> {
        if self.session_origin.is_none() {
            unsafe { self.writer.startSessionAtSourceTime(cm_pts) };
            self.session_origin = Some(cm_pts);
        }
        if unsafe { !self.video_input.isReadyForMoreMediaData() } {
            return Ok(());
        }

        let pb = rgba_to_bgra_pixel_buffer(rgba, width, height, self.enc_w, self.enc_h)?;
        let ok = unsafe {
            self.adaptor
                .appendPixelBuffer_withPresentationTime(&pb, cm_pts)
        };
        anyhow::ensure!(ok, "AVAssetWriter adaptor appendPixelBuffer failed");
        Ok(())
    }

    pub(crate) fn push_audio_sample(&mut self, sample: &objc2_core_media::CMSampleBuffer) {
        if self.session_origin.is_none() {
            return;
        }
        let Some(ref audio_in) = self.audio_input else {
            return;
        };
        if unsafe { audio_in.isReadyForMoreMediaData() } {
            unsafe {
                let _ = audio_in.appendSampleBuffer(sample);
            }
        }
    }
}

impl crate::record::sink::VideoSink for AvAssetWriterSink {
    fn push_frame(&mut self, bytes: &[u8], width: u32, height: u32, pts: Duration) -> Result<()> {
        let pts_ms = match self.last_pts_ms {
            Some(prev) => (pts.as_millis() as i64).max(prev + 1),
            None => 0,
        };
        self.last_pts_ms = Some(pts_ms);
        let origin = self
            .session_origin
            .unwrap_or_else(|| unsafe { CMTimeMake(0, 1000) });
        let cm_pts = unsafe { CMTimeAdd(origin, CMTimeMake(pts_ms, 1000)) };
        self.push_video_cm(bytes, width, height, cm_pts)
    }

    fn finish(self: Box<Self>) -> Result<()> {
        if self.session_origin.is_none() {
            bail!("Recording stopped before any video frame arrived");
        }
        unsafe {
            self.video_input.markAsFinished();
            if let Some(ref audio_in) = self.audio_input {
                audio_in.markAsFinished();
            }
        }

        let (tx, rx) = mpsc::channel::<()>();
        let block = RcBlock::new(move || {
            let _ = tx.send(());
        });
        unsafe { self.writer.finishWritingWithCompletionHandler(&block) };
        rx.recv_timeout(Duration::from_secs(10))
            .context("Timed out finishing AVAssetWriter MP4")?;
        Ok(())
    }
}

fn rgba_to_bgra_pixel_buffer(
    rgba: &[u8],
    src_w: u32,
    src_h: u32,
    enc_w: u32,
    enc_h: u32,
) -> Result<objc2_core_foundation::CFRetained<CVPixelBuffer>> {
    let mut pb_raw: *mut CVPixelBuffer = std::ptr::null_mut();
    let rc = unsafe {
        CVPixelBufferCreate(
            None,
            enc_w as usize,
            enc_h as usize,
            kCVPixelFormatType_32BGRA,
            None,
            std::ptr::NonNull::from(&mut pb_raw),
        )
    };
    anyhow::ensure!(
        rc == 0 && !pb_raw.is_null(),
        "CVPixelBufferCreate failed ({rc})"
    );
    let pb = unsafe {
        objc2_core_foundation::CFRetained::from_raw(std::ptr::NonNull::new_unchecked(pb_raw))
    };

    let lock_rc = unsafe { CVPixelBufferLockBaseAddress(&pb, CVPixelBufferLockFlags(0)) };
    anyhow::ensure!(
        lock_rc == 0,
        "CVPixelBufferLockBaseAddress failed ({lock_rc})"
    );

    let dst_bpr = CVPixelBufferGetBytesPerRow(&pb);
    let base = CVPixelBufferGetBaseAddress(&pb).cast::<u8>();
    let copy_w = (src_w.min(enc_w)) as usize;
    let copy_h = (src_h.min(enc_h)) as usize;
    let src_bpr = src_w as usize * 4;
    if !base.is_null() && dst_bpr >= enc_w as usize * 4 {
        for row in 0..copy_h {
            let s_off = row * src_bpr;
            let d_off = row * dst_bpr;
            let src_row = &rgba[s_off..s_off + copy_w * 4];
            let dst_row = unsafe { std::slice::from_raw_parts_mut(base.add(d_off), copy_w * 4) };
            for (s, d) in src_row
                .as_chunks::<4>()
                .0
                .iter()
                .zip(dst_row.as_chunks_mut::<4>().0.iter_mut())
            {
                d[0] = s[2];
                d[1] = s[1];
                d[2] = s[0];
                d[3] = s[3];
            }
        }
    }
    let _ = unsafe { CVPixelBufferUnlockBaseAddress(&pb, CVPixelBufferLockFlags(0)) };
    Ok(pb)
}

fn bitrate_bps_from_spec(spec: &str) -> usize {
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
    40_000_000
}
