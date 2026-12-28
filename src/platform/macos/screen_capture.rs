#![allow(deprecated)]

use anyhow::{Context, Result, bail};
use block2::RcBlock;
use image::RgbaImage;
use objc2::AnyThread as _;
use objc2::rc::Retained;
use objc2_core_graphics::{
    CGDataProviderCopyData, CGImage, CGImageGetBytesPerRow, CGImageGetDataProvider,
    CGImageGetHeight, CGImageGetWidth, CGPreflightScreenCaptureAccess,
    CGRequestScreenCaptureAccess,
};
use objc2_foundation::{NSArray, NSError};
use objc2_screen_capture_kit::{
    SCContentFilter, SCDisplay, SCScreenshotManager, SCShareableContent, SCStreamConfiguration,
};
use std::collections::HashMap;
use std::sync::mpsc;
use std::time::Duration;

use crate::platform::compositor::MonitorInfo;
use crate::platform::macos::geometry::{bgra_strided_to_rgba, parse_display_id};

pub(crate) fn probe_capture_protocol() -> (&'static str, bool) {
    ("ScreenCaptureKit", CGPreflightScreenCaptureAccess())
}

pub(crate) fn capture_monitors(monitors: &[MonitorInfo]) -> Result<HashMap<String, RgbaImage>> {
    if monitors.is_empty() {
        bail!("No enabled macOS display found");
    }
    if !CGPreflightScreenCaptureAccess() {
        let _ = CGRequestScreenCaptureAccess();
        bail!("缺少 macOS「屏幕录制」权限：请在 系统设置 → 隐私与安全性 → 屏幕录制 中允许 Slate");
    }

    let content = fetch_shareable_content()?;
    let sc_displays = unsafe { content.displays() };
    let empty_windows: Retained<NSArray<objc2_screen_capture_kit::SCWindow>> = NSArray::new();

    let mut out = HashMap::with_capacity(monitors.len());
    for mon in monitors {
        let target_id = parse_display_id(&mon.name);
        let sc_disp = sc_displays.iter().find(|d| {
            let did = unsafe { d.displayID() };
            target_id.is_some_and(|tid| tid == did)
        });
        let Some(sc_disp) = sc_disp else {
            continue;
        };

        let img = capture_single_display(&sc_disp, &empty_windows, mon)?;
        out.insert(mon.name.clone(), img);
    }

    anyhow::ensure!(
        !out.is_empty(),
        "ScreenCaptureKit returned no monitor frames"
    );
    Ok(out)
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

fn capture_single_display(
    display: &SCDisplay,
    excluded: &NSArray<objc2_screen_capture_kit::SCWindow>,
    mon: &MonitorInfo,
) -> Result<RgbaImage> {
    let filter = unsafe {
        SCContentFilter::initWithDisplay_excludingWindows(
            SCContentFilter::alloc(),
            display,
            excluded,
        )
    };
    let phys_w = ((mon.width as f64) * mon.scale).round().max(1.0) as usize;
    let phys_h = ((mon.height as f64) * mon.scale).round().max(1.0) as usize;

    let cfg = unsafe { SCStreamConfiguration::new() };
    unsafe {
        cfg.setWidth(phys_w);
        cfg.setHeight(phys_h);
        cfg.setShowsCursor(false);
        cfg.setScalesToFit(false);
    }

    let (tx, rx) = mpsc::channel::<Result<objc2_core_foundation::CFRetained<CGImage>, String>>();
    let block = RcBlock::new(move |img: *mut CGImage, err: *mut NSError| {
        if !err.is_null() {
            let msg = unsafe { &*err }.localizedDescription().to_string();
            let _ = tx.send(Err(msg));
        } else if let Some(nn) = std::ptr::NonNull::new(img) {
            let retained = unsafe { objc2_core_foundation::CFRetained::retain(nn) };
            let _ = tx.send(Ok(retained));
        } else {
            let _ = tx.send(Err("SCScreenshotManager returned nil CGImage".into()));
        }
    });

    unsafe {
        SCScreenshotManager::captureImageWithFilter_configuration_completionHandler(
            &filter,
            &cfg,
            Some(&block),
        );
    }

    let cg_img = rx
        .recv_timeout(Duration::from_secs(5))
        .context("Timed out waiting for SCScreenshotManager")?
        .map_err(|e| anyhow::anyhow!("SCScreenshotManager capture failed: {e}"))?;

    let w = CGImageGetWidth(Some(&cg_img));
    let h = CGImageGetHeight(Some(&cg_img));
    let bpr = CGImageGetBytesPerRow(Some(&cg_img));
    let provider =
        CGImageGetDataProvider(Some(&cg_img)).context("Missing CGImage data provider")?;
    let cf_data =
        CGDataProviderCopyData(Some(&provider)).context("CGDataProviderCopyData failed")?;
    let raw = unsafe { std::slice::from_raw_parts(cf_data.byte_ptr(), cf_data.length() as usize) };
    let rgba = bgra_strided_to_rgba(raw, w, h, bpr, true);
    RgbaImage::from_raw(w as u32, h as u32, rgba).context("Invalid captured RGBA buffer dimensions")
}
