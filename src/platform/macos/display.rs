use anyhow::Result;
use objc2_app_kit::NSWorkspace;
use objc2_core_foundation::{CFDictionary, CFNumber, CFNumberType, CFString, CGRect};
use objc2_core_graphics::{
    CGDirectDisplayID, CGDisplayBounds, CGDisplayCopyDisplayMode, CGDisplayModeGetPixelWidth,
    CGEventCreate, CGEventGetLocation, CGGetActiveDisplayList,
    CGRectMakeWithDictionaryRepresentation, CGWindowListCopyWindowInfo, CGWindowListOption,
    kCGNullWindowID, kCGWindowBounds, kCGWindowLayer, kCGWindowOwnerName, kCGWindowOwnerPID,
};
use slate_capture::WindowCandidate;
use std::collections::HashMap;
use std::ffi::c_void;

use crate::platform::compositor::MonitorInfo;

pub(crate) fn query_all_monitors() -> Result<Vec<MonitorInfo>> {
    let mut ids = [0u32; 32];
    let mut count: u32 = 0;
    let err = unsafe { CGGetActiveDisplayList(ids.len() as u32, ids.as_mut_ptr(), &mut count) };
    anyhow::ensure!(
        err == objc2_core_graphics::CGError::Success && count > 0,
        "CGGetActiveDisplayList failed ({err:?}, count={count})"
    );

    let mut monitors = Vec::with_capacity(count as usize);
    for &id in &ids[..count as usize] {
        monitors.push(monitor_info_for_display(id));
    }
    Ok(monitors)
}

fn monitor_info_for_display(id: CGDirectDisplayID) -> MonitorInfo {
    let bounds = CGDisplayBounds(id);
    let logical_w = bounds.size.width.round().max(1.0);
    let logical_h = bounds.size.height.round().max(1.0);
    let scale = CGDisplayCopyDisplayMode(id)
        .map(|mode| {
            let px_w = CGDisplayModeGetPixelWidth(Some(&mode)) as f64;
            let raw = px_w / logical_w;
            if raw.is_finite() && raw >= 0.5 {
                raw
            } else {
                1.0
            }
        })
        .unwrap_or(1.0);

    MonitorInfo {
        name: format!("display-{id}"),
        scale,
        x: bounds.origin.x.round() as i32,
        y: bounds.origin.y.round() as i32,
        width: logical_w as i32,
        height: logical_h as i32,
    }
}

pub(crate) fn focused_monitor(monitors: &[MonitorInfo]) -> Option<MonitorInfo> {
    if monitors.len() == 1 {
        return monitors.first().cloned();
    }
    if let Some(ev) = CGEventCreate(None) {
        let pt = CGEventGetLocation(Some(&ev));
        let cx = pt.x.round() as i32;
        let cy = pt.y.round() as i32;
        if let Some(hit) = monitors
            .iter()
            .find(|m| m.x <= cx && cx < m.x + m.width && m.y <= cy && cy < m.y + m.height)
        {
            return Some(hit.clone());
        }
    }
    monitors.first().cloned()
}

pub(crate) fn window_candidates(monitors: &[MonitorInfo]) -> HashMap<String, Vec<WindowCandidate>> {
    let mut result: HashMap<String, Vec<WindowCandidate>> = HashMap::new();
    let options =
        CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements;
    let Some(array) = CGWindowListCopyWindowInfo(options, kCGNullWindowID) else {
        return result;
    };
    let self_pid = std::process::id() as i64;
    let count = array.count();
    for idx in 0..count {
        let dict_ptr = unsafe { array.value_at_index(idx) };
        if dict_ptr.is_null() {
            continue;
        }
        let dict = unsafe { &*(dict_ptr as *const CFDictionary) };
        if dict_i64(dict, unsafe { kCGWindowLayer }) != Some(0) {
            continue;
        }
        if dict_i64(dict, unsafe { kCGWindowOwnerPID }) == Some(self_pid) {
            continue;
        }
        let Some(bounds_ptr) = dict_value(dict, unsafe { kCGWindowBounds }) else {
            continue;
        };
        let bounds_dict = unsafe { &*(bounds_ptr as *const CFDictionary) };
        let mut rect = CGRect::default();
        if !unsafe { CGRectMakeWithDictionaryRepresentation(Some(bounds_dict), &mut rect) } {
            continue;
        }
        let w = rect.size.width.round() as i32;
        let h = rect.size.height.round() as i32;
        if w < 16 || h < 16 {
            continue;
        }
        let x = rect.origin.x.round() as i32;
        let y = rect.origin.y.round() as i32;
        let cx = x + w / 2;
        let cy = y + h / 2;
        if let Some(mon) = monitors
            .iter()
            .find(|m| m.x <= cx && cx < m.x + m.width && m.y <= cy && cy < m.y + m.height)
        {
            result
                .entry(mon.name.clone())
                .or_default()
                .push(WindowCandidate {
                    x: (x - mon.x) as f32,
                    y: (y - mon.y) as f32,
                    w: w as f32,
                    h: h as f32,
                    title: String::new(),
                    source: slate_capture::SnapSource::Window,
                });
        }
    }
    result
}

pub(crate) fn top_level_window_pids(max_count: usize) -> Vec<i32> {
    let mut pids = Vec::new();
    let options =
        CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements;
    let Some(array) = CGWindowListCopyWindowInfo(options, kCGNullWindowID) else {
        return pids;
    };
    let self_pid = std::process::id() as i64;
    for idx in 0..array.count() {
        let dict_ptr = unsafe { array.value_at_index(idx) };
        if dict_ptr.is_null() {
            continue;
        }
        let dict = unsafe { &*(dict_ptr as *const CFDictionary) };
        if dict_i64(dict, unsafe { kCGWindowLayer }) != Some(0) {
            continue;
        }
        let Some(pid) = dict_i64(dict, unsafe { kCGWindowOwnerPID }) else {
            continue;
        };
        if pid <= 0 || pid == self_pid {
            continue;
        }
        let pid_i32 = pid as i32;
        if !pids.contains(&pid_i32) {
            pids.push(pid_i32);
            if pids.len() >= max_count {
                break;
            }
        }
    }
    pids
}

pub(crate) fn active_window_info() -> (String, String) {
    let app = NSWorkspace::sharedWorkspace()
        .frontmostApplication()
        .and_then(|a| a.localizedName())
        .map(|s| s.to_string())
        .unwrap_or_default();

    let options =
        CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements;
    if let Some(array) = CGWindowListCopyWindowInfo(options, kCGNullWindowID) {
        for idx in 0..array.count() {
            let dict_ptr = unsafe { array.value_at_index(idx) };
            if dict_ptr.is_null() {
                continue;
            }
            let dict = unsafe { &*(dict_ptr as *const CFDictionary) };
            if dict_i64(dict, unsafe { kCGWindowLayer }) != Some(0) {
                continue;
            }
            if let Some(owner_ptr) = dict_value(dict, unsafe { kCGWindowOwnerName }) {
                let owner = unsafe { &*(owner_ptr as *const CFString) }.to_string();
                if !owner.is_empty() {
                    return (owner, String::new());
                }
            }
        }
    }
    (app, String::new())
}

fn dict_value(dict: &CFDictionary, key: &CFString) -> Option<*const c_void> {
    let key_ptr: *const CFString = key;
    let ptr = unsafe { dict.value(key_ptr.cast()) };
    if ptr.is_null() { None } else { Some(ptr) }
}

fn dict_i64(dict: &CFDictionary, key: &CFString) -> Option<i64> {
    let ptr = dict_value(dict, key)?;
    let num = unsafe { &*(ptr as *const CFNumber) };
    let mut val: i64 = 0;
    let ok = unsafe { num.value(CFNumberType::SInt64Type, (&raw mut val).cast()) };
    ok.then_some(val)
}
