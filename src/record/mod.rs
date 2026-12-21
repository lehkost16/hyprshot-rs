mod gif_encode;
#[cfg(target_os = "linux")]
pub(crate) mod input_overlay;
#[cfg(target_os = "macos")]
#[path = "../macos/input_overlay.rs"]
pub(crate) mod input_overlay;
#[cfg(target_os = "windows")]
#[path = "../windows/input_overlay.rs"]
pub(crate) mod input_overlay;
#[allow(dead_code)]
pub(crate) mod input_tracker;
#[cfg(target_os = "linux")]
pub(crate) mod libav_sink;
pub(crate) mod sink;
#[cfg(target_os = "linux")]
pub(crate) mod worker;
#[cfg(target_os = "macos")]
#[path = "../macos/record_worker.rs"]
pub(crate) mod worker;
#[cfg(target_os = "windows")]
#[path = "../windows/record_worker.rs"]
pub(crate) mod worker;

use anyhow::{Context, Result};
use chrono::Local;
use notify_rust::Notification;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use crate::capture_session::{self, Phase, Session, SessionLock};
use crate::config;

pub(crate) use input_overlay::{InputOverlayOptions, run_input_overlay};
pub(crate) use worker::{RecordWorkerOptions, run_record_worker};

fn state_file_path() -> Result<PathBuf> {
    capture_session::state_path("record.json")
}

#[derive(Serialize, Deserialize, Debug)]
struct RecordState {
    session: Session,
    video_path: String,
    recording_path: String,
    #[serde(default)]
    temp_video_path: Option<String>,
    #[serde(default)]
    gif_fps: Option<u32>,
    #[serde(default)]
    gif_quality: Option<String>,
    #[serde(default)]
    after_save: Option<String>,
}

pub fn handle_record(
    debug: bool,
    config: &config::Config,
    preselected: Option<crate::geometry::Geometry>,
) -> Result<()> {
    let silent = !config.capture.notification;
    let notif_timeout = config.capture.notification_timeout;

    let state_file = state_file_path()?;
    let _lock = SessionLock::acquire(&state_file)?;

    // Check if a live recording session is active; stale state files whose
    // processes have already exited are cleared so a new recording can start.
    let active_state: Option<RecordState> = if state_file.exists() {
        match fs::read_to_string(&state_file)
            .ok()
            .and_then(|data| serde_json::from_str::<RecordState>(&data).ok())
        {
            Some(state) if state.session.is_any_process_alive() => Some(state),
            Some(stale) => {
                if debug {
                    eprintln!(
                        "Clearing stale record state (processes already exited): {}",
                        stale.recording_path
                    );
                }
                stale.session.reap_helpers();
                crate::capture_session::reap_orphans(&state_file, debug);
                let _ = fs::remove_file(&state_file);
                if fs::metadata(&stale.recording_path).is_ok_and(|m| m.len() == 0) {
                    let _ = fs::remove_file(&stale.recording_path);
                }
                None
            }
            None => {
                let _ = fs::remove_file(&state_file);
                None
            }
        }
    } else {
        None
    };

    if let Some(mut state) = active_state {
        if debug {
            eprintln!("Stopping recording: {:?}", state);
        }

        // A stop failure must not abort the flow: the processes were already
        // signalled best-effort inside stop(), and returning here would leave
        // the state file as the only record of a session nobody can finish.
        if let Err(error) = state.session.stop() {
            eprintln!("Stopping the recording reported: {error:#}");
        }
        state.session.phase = Phase::Finalizing;
        capture_session::write_state(&state_file, &state)?;
        if let Err(error) = finalize_recording(&state) {
            // Failure ends the session, same as longshot: finalizing the same
            // file again would fail identically. Rename the hidden dotfile so
            // the raw recording stays visible in file managers.
            let _ = fs::remove_file(&state_file);
            let _ = crate::capture_session::clear_journal(&state_file);
            let kept = salvage_failed_recording(Path::new(&state.recording_path));
            if !silent {
                let _ = Notification::new()
                    .summary("录屏保存失败")
                    .body(&format!("{error}\n原始录像保留于: {}", kept.display()))
                    .timeout(notif_timeout as i32)
                    .appname("Hyshot")
                    .show();
            }
            return Err(error).context(format!("Raw recording retained at {}", kept.display()));
        }
        fs::remove_file(&state_file).context("Cannot remove completed recording state")?;
        // Session is fully over; nothing is left to reap.
        let _ = crate::capture_session::clear_journal(&state_file);
        let final_path = &state.video_path;
        let after_save = state
            .after_save
            .as_deref()
            .unwrap_or(&config.record.after_save);
        let mut copied = None;
        if after_save.eq_ignore_ascii_case("copy") {
            copied = Some(copy_file(Path::new(final_path)));
        } else if after_save.eq_ignore_ascii_case("open") {
            crate::save::open_path(Path::new(final_path));
        }
        if !silent && !after_save.eq_ignore_ascii_case("open") {
            let file_name = Path::new(final_path)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or(final_path.as_str());
            let copy_suffix = match copied {
                Some(true) => " · 已复制到剪贴板",
                Some(false) => " · 剪贴板复制失败",
                None => "",
            };
            let body = format!("{file_name}{copy_suffix}");
            crate::save::spawn_notification_with_actions(
                if state.gif_fps.is_some() {
                    "GIF 已存入画廊".to_string()
                } else {
                    "录屏已存入画廊".to_string()
                },
                body,
                String::new(),
                notif_timeout,
                PathBuf::from(final_path),
            );
        }

        if debug {
            eprintln!("Recording stopped. File: {}", final_path);
        }

        Ok(())
    } else {
        // Reap any orphaned recorder/overlay left without a state file before starting fresh.
        crate::capture_session::reap_orphans(&state_file, debug);

        // Start recording
        let save_dir = config::get_recordings_dir(config, debug)?;
        let save_dir = config::ensure_directory(&save_dir.to_string_lossy())?;

        // Select region via Smart Capture (or use pre-selected region)
        let (geometry, effective_config) = match preselected {
            Some(geo) => (geo, config.clone()),
            None => {
                let Some(picked) = crate::capture_studio::pick_region_via_studio(
                    hyshot_editor::CaptureMode::Record,
                    config,
                )?
                else {
                    return Ok(());
                };
                picked
            }
        };
        let rec_cfg = &effective_config.record;

        // Query the monitor containing the selected region, so the overlay border
        // is drawn in the same output coordinate space as the recording.
        let monitor_info = crate::compositor::get_monitor_info_for_geometry(&geometry, debug)?;
        let scale = monitor_info.scale;

        let filename = format!(
            "record_{}.{}",
            Local::now().format("%Y-%m-%d-%H%M%S-%3f"),
            rec_cfg.format
        );
        let video_path = save_dir.join(filename);
        let video_path_str = video_path.to_string_lossy().to_string();

        let is_gif = hyshot_editor::is_gif_format(&rec_cfg.format);
        let capture_fps = if is_gif {
            hyshot_editor::effective_gif_fps(rec_cfg.fps)
        } else {
            rec_cfg.fps
        };
        // GIF containers carry no audio track, so never attach audio capture.
        let capture_audio = rec_cfg.audio && !is_gif;
        let bitrate = rec_cfg.resolved_bitrate();
        let format_key = if is_gif { "gif" } else { "mp4" };
        let recording_path = runtime_recording_path(&video_path, format_key)?;
        let record_path_str = recording_path.to_string_lossy().to_string();
        let poster_path = (!is_gif)
            .then(|| hyshot_editor::video_poster_path(&video_path))
            .flatten();

        if debug {
            eprintln!(
                "Starting screen recording. Target File: {}, Recording File: {}, Region: {:?}, Scale: {}, Format: {}, Bitrate: {}, FPS: {}",
                video_path_str, record_path_str, geometry, scale, format_key, bitrate, capture_fps
            );
        }

        let cmd = build_record_worker_command(
            &recording_path,
            &geometry,
            &monitor_info,
            capture_fps,
            format_key,
            &rec_cfg.quality,
            poster_path.as_deref(),
            bitrate,
            rec_cfg.hide_cursor,
            !is_gif,
            capture_audio,
            debug,
        )?;
        let capture = crate::capture_session::StartedCapture::start(
            cmd,
            &recording_path,
            &geometry,
            &monitor_info,
            crate::capture_session::CaptureKind::Record,
            debug,
        )?;
        let session = capture.session()?;

        // Write state file
        let mut state = RecordState {
            session,
            video_path: video_path_str,
            recording_path: record_path_str.clone(),
            temp_video_path: None,
            gif_fps: is_gif.then_some(capture_fps),
            gif_quality: is_gif.then(|| rec_cfg.quality.clone()),
            after_save: Some(rec_cfg.after_save.clone()),
        };
        // Journal the identities before committing: once the state file is the
        // only owner, losing it would orphan two processes with no way back.
        crate::capture_session::journal_processes(&state_file, &state.session)?;
        capture.commit(&state_file, &state)?;
        let pill = crate::capture_session::spawn_control_pill(
            crate::capture_session::CaptureKind::Record,
            &state_file,
            None,
            &geometry,
            &monitor_info,
            debug,
        );
        if pill.is_some() {
            state.session.attach_pill(pill);
        }
        let mut input_overlay_warning = false;
        if rec_cfg.show_keys {
            let evdev_ok = input_overlay::is_evdev_readable();
            if !evdev_ok {
                input_overlay_warning = true;
            }
            // On Linux Wayland, still spawn the overlay when evdev is unavailable so standard
            // `ext-image-copy-capture-v1` cursor trails work out of the box without `input` group.
            if evdev_ok || cfg!(target_os = "linux") {
                let input_ov = crate::capture_session::spawn_input_overlay(
                    &geometry,
                    &monitor_info,
                    &rec_cfg.keys_position,
                    debug,
                );
                if input_ov.is_some() {
                    state.session.attach_input_overlay(input_ov);
                }
            }
        }
        if state.session.is_any_process_alive() {
            let _ = crate::capture_session::journal_processes(&state_file, &state.session);
            let _ = capture_session::write_state(&state_file, &state);
        }

        // Control Pill already shows active recording; only warn when keystroke permissions are missing.
        if !silent && input_overlay_warning {
            let body = if cfg!(target_os = "macos") {
                "缺少「输入监控」权限，键位显示未启用"
            } else {
                "缺少 /dev/input 权限，仅启用鼠标轨迹，按键与点击反馈需加入 input 组"
            };
            let _ = Notification::new()
                .summary("录屏输入提示")
                .body(body)
                .timeout(notif_timeout as i32)
                .appname("Hyshot")
                .show();
        }

        Ok(())
    }
}

pub fn abort_record() -> Result<()> {
    let state_file = state_file_path()?;
    let _lock = SessionLock::acquire(&state_file)?;
    if !state_file.exists() {
        return Ok(());
    }
    if let Ok(data) = fs::read_to_string(&state_file)
        && let Ok(mut state) = serde_json::from_str::<RecordState>(&data)
    {
        let _ = state.session.stop();
        let _ = fs::remove_file(&state.recording_path);
    }
    let _ = fs::remove_file(&state_file);
    let _ = crate::capture_session::clear_journal(&state_file);
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn build_record_worker_command(
    output: &Path,
    geometry: &crate::geometry::Geometry,
    monitor: &crate::compositor::MonitorInfo,
    fps: u32,
    format: &str,
    quality: &str,
    poster: Option<&Path>,
    bitrate: &str,
    no_cursor: bool,
    hw: bool,
    audio: bool,
    debug: bool,
) -> Result<Command> {
    let exe = std::env::current_exe().context("Cannot locate current hyshot binary")?;
    let mut cmd = Command::new(exe);
    cmd.arg("record-worker")
        .arg("--output")
        .arg(output)
        .arg("--monitor")
        .arg(&monitor.name)
        .arg("--x")
        .arg(geometry.x.to_string())
        .arg("--y")
        .arg(geometry.y.to_string())
        .arg("--w")
        .arg(geometry.width.to_string())
        .arg("--h")
        .arg(geometry.height.to_string())
        .arg("--ox")
        .arg(monitor.x.to_string())
        .arg("--oy")
        .arg(monitor.y.to_string())
        .arg("--ow")
        .arg(monitor.width.to_string())
        .arg("--oh")
        .arg(monitor.height.to_string())
        .arg("--fps")
        .arg(fps.to_string())
        .arg("--format")
        .arg(format)
        .arg("--quality")
        .arg(quality)
        .arg("--bitrate")
        .arg(bitrate);
    if let Some(poster_path) = poster {
        cmd.arg("--poster").arg(poster_path);
    }
    if no_cursor {
        cmd.arg("--no-cursor");
    }
    if hw {
        cmd.arg("--hw");
    }
    if audio {
        cmd.arg("--audio");
    }
    if debug {
        cmd.arg("--debug");
    }
    Ok(cmd)
}

fn runtime_recording_path(final_path: &Path, ext: &str) -> Result<PathBuf> {
    let stem = final_path
        .file_stem()
        .and_then(|s| s.to_str())
        .context("Failed to build temporary recording file name")?;
    let filename = format!(".{}.recording.{}", stem, ext);
    let parent = final_path
        .parent()
        .context("Failed to determine recording output directory")?;
    Ok(parent.join(filename))
}

fn salvage_failed_recording(video: &Path) -> PathBuf {
    let Some(file_name) = video.file_name().and_then(|n| n.to_str()) else {
        return video.to_path_buf();
    };
    let Some(stripped) = file_name.strip_prefix('.') else {
        return video.to_path_buf();
    };
    let Some((stem, ext)) = stripped.rsplit_once(".recording.") else {
        return video.to_path_buf();
    };
    let stamp = stem.strip_prefix("record_").unwrap_or(stem);
    let target = video.with_file_name(format!("record_failed_{stamp}.{ext}"));
    match fs::rename(video, &target) {
        Ok(()) => target,
        Err(_) => video.to_path_buf(),
    }
}

fn copy_file(path: &Path) -> bool {
    hyshot_editor::clipboard::copy_file_uri_to_clipboard(path).is_ok()
}

fn finalize_recording(state: &RecordState) -> Result<()> {
    anyhow::ensure!(
        fs::metadata(&state.recording_path)?.len() > 0,
        "Recording is empty"
    );
    move_finished_recording(&state.recording_path, &state.video_path)?;
    Ok(())
}

fn move_finished_recording(from: &str, to: &str) -> Result<()> {
    let dst = Path::new(to);
    anyhow::ensure!(
        !dst.exists(),
        "Cannot publish recording '{}' as '{}' without overwriting",
        from,
        to
    );
    if fs::hard_link(from, to).is_ok() {
        if let Err(error) = fs::remove_file(from) {
            eprintln!("Cannot remove intermediate recording: {error}");
        }
        return Ok(());
    }
    // Fallback for filesystems without hardlink support (FAT32/exFAT/FUSE/cross-device).
    if fs::rename(from, to).is_ok() {
        return Ok(());
    }
    fs::copy(from, to).with_context(|| format!("Cannot copy recording '{}' to '{}'", from, to))?;
    if let Err(error) = fs::remove_file(from) {
        eprintln!("Cannot remove intermediate recording: {error}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn publishing_never_overwrites_and_retains_source_on_failure() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source.mp4");
        let target = dir.path().join("target.mp4");
        fs::write(&source, b"new recording").unwrap();
        fs::write(&target, b"existing recording").unwrap();
        assert!(
            move_finished_recording(source.to_str().unwrap(), target.to_str().unwrap()).is_err()
        );
        assert_eq!(fs::read(&source).unwrap(), b"new recording");
        assert_eq!(fs::read(&target).unwrap(), b"existing recording");
        fs::remove_file(&target).unwrap();
        move_finished_recording(source.to_str().unwrap(), target.to_str().unwrap()).unwrap();
        assert!(!source.exists());
        assert_eq!(fs::read(&target).unwrap(), b"new recording");
    }

    #[test]
    fn runtime_recording_path_uses_hidden_file_next_to_final_output() {
        let final_path = Path::new("/tmp/videos/record_2026-08-17-120000.mp4");
        let temp_path = runtime_recording_path(final_path, "mp4").unwrap();
        let name = temp_path.file_name().and_then(|s| s.to_str()).unwrap();

        assert_eq!(name, ".record_2026-08-17-120000.recording.mp4");
        assert_eq!(
            temp_path,
            Path::new("/tmp/videos/.record_2026-08-17-120000.recording.mp4")
        );
    }

    #[test]
    fn salvage_failed_recording_renames_hidden_temp_to_visible_file() {
        let dir = tempfile::tempdir().unwrap();
        let hidden = dir
            .path()
            .join(".record_2026-12-17-120000-000.recording.mp4");
        fs::write(&hidden, b"raw video").unwrap();
        let kept = salvage_failed_recording(&hidden);
        assert!(!hidden.exists());
        assert_eq!(
            kept.file_name().and_then(|s| s.to_str()),
            Some("record_failed_2026-12-17-120000-000.mp4")
        );
        assert!(kept.exists());
    }

    #[test]
    fn build_record_worker_command_forwards_cursor_and_monitor_geometry() {
        let geo = crate::geometry::Geometry::new(-100, 20, 640, 480).unwrap();
        let mon = crate::compositor::MonitorInfo {
            name: "DP-1".to_string(),
            scale: 1.5,
            x: -2560,
            y: 0,
            width: 2560,
            height: 1440,
        };
        let cmd = build_record_worker_command(
            Path::new("/tmp/out.mp4"),
            &geo,
            &mon,
            60,
            "mp4",
            "high",
            Some(Path::new("/tmp/out.png")),
            "12 MB",
            true,
            true,
            false,
            false,
        )
        .unwrap();
        let args: Vec<String> = cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(args.first().map(String::as_str), Some("record-worker"));
        assert!(args.windows(2).any(|w| w == ["--format", "mp4"]));
        assert!(args.windows(2).any(|w| w == ["--quality", "high"]));
        assert!(args.windows(2).any(|w| w == ["--poster", "/tmp/out.png"]));
        assert!(args.contains(&"--no-cursor".to_string()));
        assert!(args.contains(&"--hw".to_string()));
        assert!(!args.contains(&"--audio".to_string()));
        assert!(args.windows(2).any(|w| w == ["--ox", "-2560"]));
    }
}
