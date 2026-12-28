//! Native Windows MP4 encoder/muxer backed by Media Foundation `IMFSinkWriter`
//! (hardware H.264 MFT when available, automatic fallback to system software H.264).

use anyhow::{Context, Result, bail};
use std::fs;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::Duration;
use windows::Win32::Media::MediaFoundation::{
    IMFAttributes, IMFByteStream, IMFMediaType, IMFSinkWriter, MF_LOW_LATENCY,
    MF_MPEG4SINK_MOOV_BEFORE_MDAT, MF_MT_ALL_SAMPLES_INDEPENDENT, MF_MT_AVG_BITRATE,
    MF_MT_DEFAULT_STRIDE, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE,
    MF_MT_MAJOR_TYPE, MF_MT_MPEG2_PROFILE, MF_MT_PIXEL_ASPECT_RATIO, MF_MT_SUBTYPE,
    MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, MF_VERSION, MFCreateAttributes, MFCreateMediaType,
    MFCreateMemoryBuffer, MFCreateSample, MFCreateSinkWriterFromURL, MFMediaType_Video,
    MFSTARTUP_LITE, MFShutdown, MFStartup, MFVideoFormat_H264, MFVideoFormat_RGB32,
    MFVideoInterlace_Progressive, eAVEncH264VProfile_Main,
};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows::core::{GUID, PCWSTR};

use crate::capture::record::sink::{VideoSink, bitrate_bps_from_spec};

const HNS_PER_SEC: i64 = 10_000_000;

fn pack_u32_pair(hi: u32, lo: u32) -> u64 {
    ((hi as u64) << 32) | (lo as u64)
}

fn base_video_media_type(
    subtype: &GUID,
    width: u32,
    height: u32,
    fps: u32,
) -> Result<IMFMediaType> {
    let media_type: IMFMediaType =
        unsafe { MFCreateMediaType() }.context("MFCreateMediaType failed")?;
    unsafe {
        media_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        media_type.SetGUID(&MF_MT_SUBTYPE, subtype)?;
        media_type.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        media_type.SetUINT64(&MF_MT_FRAME_SIZE, pack_u32_pair(width, height))?;
        media_type.SetUINT64(&MF_MT_FRAME_RATE, pack_u32_pair(fps, 1))?;
        media_type.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack_u32_pair(1, 1))?;
    }
    Ok(media_type)
}

/// Checks whether Windows Media Foundation is available (absent on Windows N without Media Feature Pack).
pub(crate) fn is_available() -> bool {
    unsafe {
        let com_ok = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
        let mf_ok = MFStartup(MF_VERSION, MFSTARTUP_LITE).is_ok();
        if mf_ok {
            let _ = MFShutdown();
        }
        if com_ok {
            CoUninitialize();
        }
        mf_ok
    }
}

pub(crate) struct MediaFoundationSink {
    writer: Option<IMFSinkWriter>,
    stream_index: u32,
    enc_w: u32,
    enc_h: u32,
    frame_dur_hns: i64,
    last_pts_hns: Option<i64>,
    wrote_any: bool,
    output: PathBuf,
    mf_started: bool,
    com_initialized: bool,
}

impl MediaFoundationSink {
    pub(crate) fn new(
        output: &Path,
        width: u32,
        height: u32,
        fps: u32,
        bitrate_spec: &str,
    ) -> Result<Self> {
        anyhow::ensure!(
            width > 0 && height > 0,
            "Invalid video dimensions {width}x{height}"
        );
        let enc_w = (width & !1).max(2);
        let enc_h = (height & !1).max(2);
        let fps = fps.clamp(5, 60);
        let bitrate = bitrate_bps_from_spec(bitrate_spec).min(u32::MAX as usize) as u32;
        let frame_dur_hns = (HNS_PER_SEC / i64::from(fps)).max(1);

        let com_initialized = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
        if let Err(e) = unsafe { MFStartup(MF_VERSION, MFSTARTUP_LITE) } {
            if com_initialized {
                unsafe { CoUninitialize() };
            }
            return Err(anyhow::Error::from(e).context(
                "Windows Media Foundation 初始化失败（Windows N 系统请安装 Media Feature Pack）",
            ));
        }

        // Guard COM/MF shutdown on early initialization errors.
        let mut sink = Self {
            writer: None,
            stream_index: 0,
            enc_w,
            enc_h,
            frame_dur_hns,
            last_pts_hns: None,
            wrote_any: false,
            output: output.to_path_buf(),
            mf_started: true,
            com_initialized,
        };

        let mut attrs: Option<IMFAttributes> = None;
        unsafe { MFCreateAttributes(&raw mut attrs, 3) }.context("MFCreateAttributes failed")?;
        let attrs = attrs.context("MFCreateAttributes returned null")?;
        unsafe {
            let _ = attrs.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1);
            let _ = attrs.SetUINT32(&MF_LOW_LATENCY, 1);
            let _ = attrs.SetUINT32(&MF_MPEG4SINK_MOOV_BEFORE_MDAT, 1);
        }

        let url_w: Vec<u16> = output
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let writer = unsafe {
            MFCreateSinkWriterFromURL(
                PCWSTR::from_raw(url_w.as_ptr()),
                None::<&IMFByteStream>,
                Some(&attrs),
            )
        }
        .with_context(|| format!("MFCreateSinkWriterFromURL failed for {}", output.display()))?;

        let out_type = base_video_media_type(&MFVideoFormat_H264, enc_w, enc_h, fps)?;
        unsafe {
            out_type.SetUINT32(&MF_MT_AVG_BITRATE, bitrate)?;
            out_type.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_Main.0 as u32)?;
        }
        let stream_index = unsafe { writer.AddStream(&out_type) }
            .context("IMFSinkWriter::AddStream(H.264) failed")?;

        let in_type = base_video_media_type(&MFVideoFormat_RGB32, enc_w, enc_h, fps)?;
        unsafe {
            // Positive stride declares top-down BGRA rows matching GetDIBits(biHeight = -h).
            in_type.SetUINT32(&MF_MT_DEFAULT_STRIDE, enc_w * 4)?;
            in_type.SetUINT32(&MF_MT_ALL_SAMPLES_INDEPENDENT, 1)?;
        }
        unsafe { writer.SetInputMediaType(stream_index, &in_type, None::<&IMFAttributes>) }
            .context("IMFSinkWriter::SetInputMediaType(RGB32) failed")?;

        unsafe { writer.BeginWriting() }.context("IMFSinkWriter::BeginWriting failed")?;

        sink.writer = Some(writer);
        sink.stream_index = stream_index;
        Ok(sink)
    }
}

impl VideoSink for MediaFoundationSink {
    fn push_frame(&mut self, bgra: &[u8], width: u32, height: u32, pts: Duration) -> Result<()> {
        let Some(writer) = self.writer.as_ref() else {
            bail!("MediaFoundationSink already closed");
        };
        if width != self.enc_w || height != self.enc_h {
            bail!(
                "Frame dimensions {width}x{height} do not match encoder {}x{}",
                self.enc_w,
                self.enc_h
            );
        }
        let expected = (self.enc_w as usize)
            .checked_mul(self.enc_h as usize)
            .and_then(|px| px.checked_mul(4))
            .context("Frame buffer size overflow")?;
        if bgra.len() < expected {
            bail!("Frame buffer too small ({} < {expected})", bgra.len());
        }

        let mut pts_hns = (pts.as_secs_f64() * HNS_PER_SEC as f64).round() as i64;
        if let Some(prev) = self.last_pts_hns
            && pts_hns <= prev
        {
            pts_hns = prev + 1;
        }
        self.last_pts_hns = Some(pts_hns);

        let buffer = unsafe { MFCreateMemoryBuffer(expected as u32) }
            .context("MFCreateMemoryBuffer failed")?;
        let mut dst_ptr = std::ptr::null_mut();
        unsafe { buffer.Lock(&raw mut dst_ptr, None, None) }
            .context("IMFMediaBuffer::Lock failed")?;
        unsafe {
            std::ptr::copy_nonoverlapping(bgra.as_ptr(), dst_ptr, expected);
        }
        let unlock_res = unsafe { buffer.Unlock() };
        unlock_res.context("IMFMediaBuffer::Unlock failed")?;
        unsafe { buffer.SetCurrentLength(expected as u32) }
            .context("IMFMediaBuffer::SetCurrentLength failed")?;

        let sample = unsafe { MFCreateSample() }.context("MFCreateSample failed")?;
        unsafe {
            sample.AddBuffer(&buffer)?;
            sample.SetSampleTime(pts_hns)?;
            sample.SetSampleDuration(self.frame_dur_hns)?;
            writer.WriteSample(self.stream_index, &sample)?;
        }
        self.wrote_any = true;
        Ok(())
    }

    fn finish(mut self: Box<Self>) -> Result<()> {
        let Some(writer) = self.writer.take() else {
            bail!("MediaFoundationSink already finalized");
        };
        if !self.wrote_any {
            drop(writer);
            bail!("No video frames were captured for MP4 recording");
        }
        unsafe { writer.Finalize() }.context("IMFSinkWriter::Finalize failed")?;
        drop(writer);
        let len = fs::metadata(&self.output)
            .with_context(|| format!("Cannot stat MP4 output {}", self.output.display()))?
            .len();
        anyhow::ensure!(len > 0, "Media Foundation produced an empty MP4");
        Ok(())
    }
}

impl Drop for MediaFoundationSink {
    fn drop(&mut self) {
        // Release the COM sink writer before tearing down Media Foundation and COM.
        drop(self.writer.take());
        if self.mf_started {
            self.mf_started = false;
            unsafe {
                let _ = MFShutdown();
            }
        }
        if self.com_initialized {
            self.com_initialized = false;
            unsafe { CoUninitialize() };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::pack_u32_pair;

    #[test]
    fn packs_u32_pair() {
        assert_eq!(pack_u32_pair(1920, 1080), (1920u64 << 32) | 1080u64);
    }
}
