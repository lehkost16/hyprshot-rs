use anyhow::{Context, Result};
use chrono::Local;
use notify_rust::Notification;
use serde::{Deserialize, Serialize};
use std::{fs, path::Path, process::Command};

use crate::capture_session::{self, Phase, Session, SessionLock};
use crate::config;

mod canvas;
#[cfg(target_os = "linux")]
pub mod overlay;
#[cfg(target_os = "macos")]
#[path = "../macos/overlay.rs"]
pub mod overlay;
#[cfg(target_os = "windows")]
#[path = "../windows/overlay.rs"]
pub mod overlay;
pub mod stitcher;
pub mod worker;

fn state_file_path() -> Result<std::path::PathBuf> {
    capture_session::state_path("longshot.json")
}

#[derive(Serialize, Deserialize, Debug)]
struct LongshotState {
    session: Session,
    output_path: String,
    status_file: Option<String>,
    #[serde(default)]
    after_save: Option<String>,
}

pub fn effective_fps(config: &crate::config::Config) -> u32 {
    hyshot_editor::effective_longshot_fps(config.longshot.fps)
}

pub fn handle_longshot(
    debug: bool,
    config: &config::Config,
    preselected: Option<crate::geometry::Geometry>,
) -> Result<()> {
    let silent = !config.capture.notification;
    let notif_timeout = config.capture.notification_timeout;

    let state_file = state_file_path()?;
    let _lock = SessionLock::acquire(&state_file)?;

    // Check if a live longshot session is active; stale state files whose
    // processes have already exited are cleared so a new capture can start.
    let active_state: Option<LongshotState> = if state_file.exists() {
        match fs::read_to_string(&state_file)
            .ok()
            .and_then(|data| serde_json::from_str::<LongshotState>(&data).ok())
        {
            Some(state) if state.session.is_any_process_alive() => Some(state),
            Some(stale) => {
                if debug {
                    eprintln!(
                        "Clearing stale longshot state (processes already exited): {}",
                        stale.output_path
                    );
                }
                stale.session.reap_helpers();
                capture_session::reap_orphans(&state_file, debug);
                let _ = fs::remove_file(&state_file);
                if let Some(sf) = &stale.status_file {
                    let _ = fs::remove_file(sf);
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
            eprintln!("Stopping longshot recording: {:?}", state);
        }

        // A stop failure must not abort the flow: the processes were already
        // signalled best-effort inside stop(), and returning here would leave
        // the state file as the only record of a session nobody can finish.
        // The stitching attempt below reports the real outcome to the user.
        if let Err(error) = state.session.stop() {
            eprintln!("Stopping the capture reported: {error:#}");
        }
        state.session.phase = Phase::Finalizing;
        capture_session::write_state(&state_file, &state)?;

        let after_save = state
            .after_save
            .as_deref()
            .unwrap_or(&config.longshot.after_save);
        let needs_edit = after_save.eq_ignore_ascii_case("edit");

        let stitch_res: Result<Option<image::RgbImage>> = {
            if let Some(sf) = &state.status_file {
                let _ = fs::remove_file(sf);
            }
            if needs_edit {
                image::open(Path::new(&state.output_path))
                    .with_context(|| format!("实时长图未生成输出文件: {}", state.output_path))
                    .map(|img| Some(img.into_rgb8()))
            } else {
                // Skip decoding a potentially 100+ MiB stitched PNG when the editor won't open.
                validate_png_file(Path::new(&state.output_path))
                    .with_context(|| format!("实时长图未生成有效输出文件: {}", state.output_path))
                    .map(|()| None)
            }
        };

        match stitch_res {
            Ok(maybe_image) => {
                fs::remove_file(&state_file).with_context(|| {
                    format!(
                        "Image saved at {}, but completed session state could not be removed",
                        state.output_path
                    )
                })?;
                let _ = capture_session::clear_journal(&state_file);

                if after_save.eq_ignore_ascii_case("copy")
                    && let Err(error) = copy_png(Path::new(&state.output_path))
                {
                    eprintln!("Longshot saved, but clipboard copy failed: {error:#}");
                }

                // Only notify when remaining silent in background; opening editor/viewer is immediate feedback.
                if !silent && !needs_edit && !after_save.eq_ignore_ascii_case("open") {
                    let out_path = Path::new(&state.output_path);
                    let file_name = out_path
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or(state.output_path.as_str());
                    let body = if after_save.eq_ignore_ascii_case("copy") {
                        format!("{file_name} · 已复制到剪贴板")
                    } else {
                        file_name.to_string()
                    };
                    crate::save::spawn_notification_with_actions(
                        "长截图已存入画廊".to_string(),
                        body,
                        state.output_path.clone(),
                        notif_timeout,
                        std::path::PathBuf::from(&state.output_path),
                    );
                }

                if debug {
                    eprintln!(
                        "Longshot completed successfully. Stitched file: {}",
                        state.output_path
                    );
                }
                drop(_lock);
                // The three outcomes are mutually exclusive: editing shows the
                // image in the editor, opening shows it in the viewer, and
                // doing both at once would present the same image twice.
                if needs_edit && let Some(image) = maybe_image {
                    return edit_stitched(image, Path::new(&state.output_path), debug, config);
                }
                if after_save.eq_ignore_ascii_case("open") {
                    crate::save::open_path(Path::new(&state.output_path));
                }
            }
            Err(err) => {
                let _ = fs::remove_file(&state_file);
                let _ = capture_session::clear_journal(&state_file);

                if !silent {
                    let _ = Notification::new()
                        .summary("长截图拼接失败")
                        .body(&err.to_string())
                        .timeout(notif_timeout as i32)
                        .appname("Hyshot")
                        .show();
                }

                return Err(err);
            }
        }

        Ok(())
    } else {
        // Reap any orphaned recorder/overlay left without a state file before starting fresh.
        capture_session::reap_orphans(&state_file, debug);

        // Start longshot recording
        let save_dir = config::get_screenshots_dir(config, debug)?;
        let save_dir = config::ensure_directory(&save_dir.to_string_lossy())?;

        // Select region via Smart Capture (or use pre-selected region)
        let (geometry, effective_config) = match preselected {
            Some(geo) => (geo, config.clone()),
            None => {
                let Some(picked) = crate::capture_studio::pick_region_via_studio(
                    hyshot_editor::CaptureMode::Longshot,
                    config,
                )?
                else {
                    return Ok(());
                };
                picked
            }
        };

        // Query the monitor containing the selected region, so the overlay border
        // is drawn in the same output coordinate space as the recording.
        let monitor_info = crate::compositor::get_monitor_info_for_geometry(&geometry, debug)?;
        let scale = monitor_info.scale;

        let status_file = capture_session::state_path("longshot.status.json")?;
        let _ = fs::remove_file(&status_file);

        let filename = format!(
            "longshot_{}.png",
            Local::now().format("%Y-%m-%d-%H%M%S-%3f")
        );
        let output_path = save_dir.join(filename);
        let max_fps = effective_fps(&effective_config);

        if debug {
            eprintln!(
                "Starting longshot. Output: {}, Region: {:?}, Scale: {}",
                output_path.display(),
                geometry,
                scale
            );
        }

        let direction =
            stitcher::LongshotDirection::from_str_lossy(&effective_config.longshot.direction);
        let live_cmd = build_longshot_worker_command(
            &output_path,
            &status_file,
            &geometry,
            &monitor_info,
            max_fps,
            direction,
            debug,
        )?;
        let capture = crate::capture_session::StartedCapture::start(
            live_cmd,
            &status_file,
            &geometry,
            &monitor_info,
            crate::capture_session::CaptureKind::Longshot,
            debug,
        )
        .inspect_err(|_| {
            let _ = fs::remove_file(&status_file);
        })?;
        let session = capture.session()?;

        let mut state = LongshotState {
            session,
            output_path: output_path.to_string_lossy().to_string(),
            status_file: Some(status_file.to_string_lossy().to_string()),
            after_save: Some(effective_config.longshot.after_save.clone()),
        };
        capture_session::journal_processes(&state_file, &state.session)?;
        capture.commit(&state_file, &state)?;
        let pill = capture_session::spawn_control_pill(
            capture_session::CaptureKind::Longshot,
            &state_file,
            Some(status_file.as_path()),
            &geometry,
            &monitor_info,
            debug,
        );
        if pill.is_some() {
            state.session.attach_pill(pill);
            let _ = capture_session::journal_processes(&state_file, &state.session);
            let _ = capture_session::write_state(&state_file, &state);
        }

        let _ = direction;
        Ok(())
    }
}

fn build_longshot_worker_command(
    output: &Path,
    status_file: &Path,
    geometry: &crate::geometry::Geometry,
    monitor: &crate::compositor::MonitorInfo,
    fps: u32,
    direction: stitcher::LongshotDirection,
    debug: bool,
) -> Result<Command> {
    let exe = std::env::current_exe().context("Cannot resolve hyshot executable")?;
    let mut cmd = Command::new(exe);
    cmd.arg("longshot-worker")
        .arg("--output")
        .arg(output)
        .arg("--status-file")
        .arg(status_file)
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
        .arg("--direction")
        .arg(direction.as_str());
    if debug {
        cmd.arg("--debug");
    }
    Ok(cmd)
}

pub fn abort_longshot() -> Result<()> {
    let state_file = state_file_path()?;
    let _lock = SessionLock::acquire(&state_file)?;
    if !state_file.exists() {
        return Ok(());
    }
    if let Ok(data) = fs::read_to_string(&state_file)
        && let Ok(mut state) = serde_json::from_str::<LongshotState>(&data)
    {
        let _ = state.session.stop();
        if let Some(sf) = &state.status_file {
            let _ = fs::remove_file(sf);
        }
        let _ = fs::remove_file(&state.output_path);
    }
    let _ = fs::remove_file(&state_file);
    let _ = capture_session::clear_journal(&state_file);
    Ok(())
}

fn edit_stitched(
    image: image::RgbImage,
    path: &Path,
    debug: bool,
    config: &config::Config,
) -> Result<()> {
    let document = hyshot_core::ImageDocument::new(
        image::DynamicImage::ImageRgb8(image).into_rgba8(),
        hyshot_core::ImageSource::Stitched(path.to_owned()),
    )?;
    crate::workflow::edit_document(document, debug, config).with_context(|| {
        format!(
            "Cannot open editor; stitched image is saved at {}",
            path.display()
        )
    })
}

fn validate_png_file(path: &Path) -> Result<()> {
    use std::io::Read as _;
    let mut file = fs::File::open(path)?;
    let mut header = [0u8; 8];
    file.read_exact(&mut header)?;
    anyhow::ensure!(header == *b"\x89PNG\r\n\x1a\n", "output is not a valid PNG");
    Ok(())
}

fn copy_png(path: &Path) -> Result<()> {
    let bytes = fs::read(path).with_context(|| format!("Cannot read {}", path.display()))?;
    hyshot_editor::clipboard::copy_png_bytes_to_clipboard(&bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_png_file_checks_signature_without_full_decode() {
        let dir = tempfile::tempdir().unwrap();
        let valid = dir.path().join("ok.png");
        let bad = dir.path().join("bad.png");
        fs::write(&valid, b"\x89PNG\r\n\x1a\nrest").unwrap();
        fs::write(&bad, b"not a png").unwrap();
        assert!(validate_png_file(&valid).is_ok());
        assert!(validate_png_file(&bad).is_err());
    }
}
