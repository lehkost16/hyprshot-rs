//! ScreenCaptureKit (`SCStream`) regional video & desktop-audio capture engine for macOS 14+.

use anyhow::{Context, Result, bail};
use block2::RcBlock;
use dispatch2::DispatchQueue;
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{AnyThread as _, define_class, msg_send};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_core_graphics::{CGPreflightScreenCaptureAccess, CGRequestScreenCaptureAccess};
use objc2_core_media::{
    CMSampleBuffer, CMSampleBufferGetImageBuffer, CMSampleBufferGetPresentationTimeStamp, CMTime,
    CMTimeMake,
};
use objc2_core_video::{
    CVPixelBuffer, CVPixelBufferGetBaseAddress, CVPixelBufferGetBytesPerRow,
    CVPixelBufferGetHeight, CVPixelBufferGetWidth, CVPixelBufferLockBaseAddress,
    CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress, kCVPixelFormatType_32BGRA,
};
use objc2_foundation::{NSArray, NSError, NSObject, NSObjectProtocol};
use objc2_screen_capture_kit::{
    SCContentFilter, SCDisplay, SCShareableContent, SCStream, SCStreamConfiguration,
    SCStreamOutput, SCStreamOutputType,
};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use crate::platform::geometry::Geometry;
use crate::platform::macos::geometry::{
    bgra_strided_to_rgba, compute_display_source_rect, parse_display_id,
};

// ScreenCaptureKit delivers retained CMSampleBuffers on its serial capture queue.
pub(crate) struct SendSampleBuffer(pub(crate) Retained<CMSampleBuffer>);
unsafe impl Send for SendSampleBuffer {}

pub(crate) enum StreamEvent {
    Video {
        rgba: Vec<u8>,
        width: u32,
        height: u32,
        pts: Duration,
        cm_pts: CMTime,
    },
    Audio(SendSampleBuffer),
}

struct OutputState {
    tx: mpsc::SyncSender<StreamEvent>,
    started_at: Instant,
    stop_flag: Arc<AtomicBool>,
}

static ACTIVE_OUTPUT: Mutex<Option<OutputState>> = Mutex::new(None);

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "SlateSCStreamOutput"]
    struct StreamOutputDelegate;

    unsafe impl NSObjectProtocol for StreamOutputDelegate {}

    unsafe impl SCStreamOutput for StreamOutputDelegate {
        #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
        unsafe fn did_output_sample(
            &self,
            _stream: &SCStream,
            sample_buffer: &CMSampleBuffer,
            output_type: SCStreamOutputType,
        ) {
            let Ok(guard) = ACTIVE_OUTPUT.lock() else {
                return;
            };
            let Some(state) = guard.as_ref() else {
                return;
            };
            if state.stop_flag.load(Ordering::Relaxed) {
                return;
            }

            if output_type == SCStreamOutputType::Screen {
                let Some(img_buf) = (unsafe { CMSampleBufferGetImageBuffer(sample_buffer) }) else {
                    return;
                };
                let pb = unsafe { &*((&*img_buf) as *const _ as *const CVPixelBuffer) };
                if unsafe { CVPixelBufferLockBaseAddress(pb, CVPixelBufferLockFlags::ReadOnly) }
                    != 0
                {
                    return;
                }
                let w = CVPixelBufferGetWidth(pb);
                let h = CVPixelBufferGetHeight(pb);
                let bpr = CVPixelBufferGetBytesPerRow(pb);
                let base = CVPixelBufferGetBaseAddress(pb);
                let rgba = if !base.is_null() && w > 0 && h > 0 && bpr >= w * 4 {
                    let slice = unsafe { std::slice::from_raw_parts(base.cast::<u8>(), bpr * h) };
                    bgra_strided_to_rgba(slice, w, h, bpr, true)
                } else {
                    Vec::new()
                };
                let _ =
                    unsafe { CVPixelBufferUnlockBaseAddress(pb, CVPixelBufferLockFlags::ReadOnly) };

                if !rgba.is_empty() {
                    let cm_pts = unsafe { CMSampleBufferGetPresentationTimeStamp(sample_buffer) };
                    let _ = state.tx.try_send(StreamEvent::Video {
                        rgba,
                        width: w as u32,
                        height: h as u32,
                        pts: state.started_at.elapsed(),
                        cm_pts,
                    });
                }
            } else if output_type == SCStreamOutputType::Audio {
                let retained =
                    unsafe { Retained::retain(sample_buffer as *const _ as *mut CMSampleBuffer) };
                if let Some(sb) = retained {
                    let _ = state.tx.try_send(StreamEvent::Audio(SendSampleBuffer(sb)));
                }
            }
        }
    }
);

impl StreamOutputDelegate {
    fn new() -> Retained<Self> {
        let alloc = Self::alloc();
        unsafe { msg_send![alloc, init] }
    }
}

pub(crate) fn run_stream(
    monitor_name: &str,
    geometry: &Geometry,
    fps: u32,
    no_cursor: bool,
    audio: bool,
    stop_flag: Arc<AtomicBool>,
    mut on_event: impl FnMut(StreamEvent) -> Result<()>,
) -> Result<()> {
    if !CGPreflightScreenCaptureAccess() {
        let _ = CGRequestScreenCaptureAccess();
        bail!("缺少 macOS「屏幕录制」权限：请在 系统设置 → 隐私与安全性 → 屏幕录制 中允许 Slate");
    }

    let monitors = crate::platform::macos::display::query_all_monitors()?;
    let mon = crate::platform::compositor::find_best_monitor_for_geometry(&monitors, geometry)
        .or_else(|| monitors.iter().find(|m| m.name == monitor_name))
        .context("Cannot locate target display for ScreenCaptureKit stream")?;
    let target_id = parse_display_id(&mon.name).context("Invalid macOS display identifier")?;

    let content = fetch_shareable_content()?;
    let displays = unsafe { content.displays() };
    let sc_disp: Retained<SCDisplay> = displays
        .iter()
        .find(|d| unsafe { d.displayID() } == target_id)
        .context("Target SCDisplay not found")?;

    let empty_windows: Retained<NSArray<objc2_screen_capture_kit::SCWindow>> = NSArray::new();
    let filter = unsafe {
        SCContentFilter::initWithDisplay_excludingWindows(
            SCContentFilter::alloc(),
            &sc_disp,
            &empty_windows,
        )
    };

    let (sx, sy, sw, sh) = compute_display_source_rect(mon, geometry);
    let phys_w = (sw * mon.scale).round().max(2.0) as usize;
    let phys_h = (sh * mon.scale).round().max(2.0) as usize;

    let cfg = unsafe { SCStreamConfiguration::new() };
    unsafe {
        cfg.setSourceRect(CGRect::new(CGPoint::new(sx, sy), CGSize::new(sw, sh)));
        cfg.setWidth(phys_w);
        cfg.setHeight(phys_h);
        cfg.setShowsCursor(!no_cursor);
        cfg.setCapturesAudio(audio);
        cfg.setMinimumFrameInterval(CMTimeMake(1, fps.clamp(1, 240) as i32));
        cfg.setPixelFormat(kCVPixelFormatType_32BGRA);
    }

    let (tx, rx) = mpsc::sync_channel::<StreamEvent>(8);
    {
        let mut guard = ACTIVE_OUTPUT
            .lock()
            .map_err(|_| anyhow::anyhow!("Stream state mutex poisoned"))?;
        *guard = Some(OutputState {
            tx,
            started_at: Instant::now(),
            stop_flag: stop_flag.clone(),
        });
    }

    let delegate = StreamOutputDelegate::new();
    let output_proto: &ProtocolObject<dyn SCStreamOutput> = ProtocolObject::from_ref(&*delegate);
    let stream = unsafe {
        SCStream::initWithFilter_configuration_delegate(SCStream::alloc(), &filter, &cfg, None)
    };
    let queue = DispatchQueue::new("com.shikoucore.slate.capture", None);

    unsafe {
        stream
            .addStreamOutput_type_sampleHandlerQueue_error(
                output_proto,
                SCStreamOutputType::Screen,
                Some(&queue),
            )
            .map_err(|e| {
                anyhow::anyhow!(
                    "addStreamOutput(Screen) failed: {}",
                    e.localizedDescription()
                )
            })?;
        if audio {
            stream
                .addStreamOutput_type_sampleHandlerQueue_error(
                    output_proto,
                    SCStreamOutputType::Audio,
                    Some(&queue),
                )
                .map_err(|e| {
                    anyhow::anyhow!(
                        "addStreamOutput(Audio) failed: {}",
                        e.localizedDescription()
                    )
                })?;
        }
    }

    start_capture_sync(&stream)?;

    let mut loop_err: Option<anyhow::Error> = None;
    while !stop_flag.load(Ordering::Relaxed) {
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(ev) => {
                if let Err(err) = on_event(ev) {
                    loop_err = Some(err);
                    break;
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }

    stop_capture_sync(&stream);
    if let Ok(mut guard) = ACTIVE_OUTPUT.lock() {
        *guard = None;
    }
    while let Ok(ev) = rx.try_recv() {
        if loop_err.is_none() {
            let _ = on_event(ev);
        }
    }

    match loop_err {
        Some(err) => Err(err),
        None => Ok(()),
    }
}

fn fetch_shareable_content() -> Result<Retained<SCShareableContent>> {
    let (tx, rx) = mpsc::channel::<Result<Retained<SCShareableContent>, String>>();
    let block = RcBlock::new(move |content: *mut SCShareableContent, err: *mut NSError| {
        if !err.is_null() {
            let msg = unsafe { &*err }.localizedDescription().to_string();
            let _ = tx.send(Err(msg));
        } else if let Some(retained) = unsafe { Retained::retain(content) } {
            let _ = tx.send(Ok(retained));
        } else {
            let _ = tx.send(Err("SCShareableContent returned nil".into()));
        }
    });
    unsafe {
        SCShareableContent::getShareableContentExcludingDesktopWindows_onScreenWindowsOnly_completionHandler(
            false, true, &block,
        );
    }
    rx.recv_timeout(Duration::from_secs(5))
        .context("Timed out waiting for SCShareableContent")?
        .map_err(|e| anyhow::anyhow!("SCShareableContent failed: {e}"))
}

fn start_capture_sync(stream: &SCStream) -> Result<()> {
    let (tx, rx) = mpsc::channel::<Option<String>>();
    let block = RcBlock::new(move |err: *mut NSError| {
        let msg = if err.is_null() {
            None
        } else {
            Some(unsafe { &*err }.localizedDescription().to_string())
        };
        let _ = tx.send(msg);
    });
    unsafe { stream.startCaptureWithCompletionHandler(Some(&block)) };
    if let Some(msg) = rx
        .recv_timeout(Duration::from_secs(5))
        .context("Timed out starting SCStream capture")?
    {
        bail!("SCStream startCapture failed: {msg}");
    }
    Ok(())
}

fn stop_capture_sync(stream: &SCStream) {
    let (tx, rx) = mpsc::channel::<()>();
    let block = RcBlock::new(move |_err: *mut NSError| {
        let _ = tx.send(());
    });
    unsafe { stream.stopCaptureWithCompletionHandler(Some(&block)) };
    let _ = rx.recv_timeout(Duration::from_secs(3));
}
