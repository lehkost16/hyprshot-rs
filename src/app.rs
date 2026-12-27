use anyhow::Result;
use hyshot_editor::{CaptureMode, HubTab, PillKind};
use std::sync::Arc;

use crate::capture_studio;
use crate::cli::{Args, Subcommands};
use crate::config;
use crate::hub_bridge;
use crate::longshot;
use crate::record;
use crate::tray;
use crate::workflow;

pub fn run(mut args: Args) -> Result<()> {
    let debug = args.debug;

    // Fast-path lightweight internal helper processes without loading full config.
    match &args.subcommand {
        Some(Subcommands::Overlay {
            x,
            y,
            w,
            h,
            scale,
            monitor,
            ox,
            oy,
            kind,
            debug,
        }) => {
            return longshot::overlay::run_overlay(longshot::overlay::OverlayOptions {
                x: *x,
                y: *y,
                w: *w,
                h: *h,
                scale: *scale,
                monitor: monitor.clone(),
                output_x: *ox,
                output_y: *oy,
                color: longshot::overlay::BorderColor::for_kind_desktop(kind),
                debug: *debug,
            });
        }
        Some(Subcommands::InputOverlay {
            x,
            y,
            w,
            h,
            scale,
            monitor,
            ox,
            oy,
            position,
            debug,
        }) => {
            return record::run_input_overlay(record::InputOverlayOptions {
                x: *x,
                y: *y,
                w: *w,
                h: *h,
                scale: *scale,
                monitor: monitor.clone(),
                output_x: *ox,
                output_y: *oy,
                position: hyshot_editor::KeyOverlayPosition::from_key(position),
                debug: *debug,
            });
        }
        Some(Subcommands::ControlPill {
            kind,
            state_file,
            status_file,
            monitor,
            x,
            y,
        }) => {
            let pill_kind = if kind == "longshot" {
                PillKind::Longshot
            } else {
                PillKind::Record
            };
            let stop_subcmd = if kind == "longshot" {
                "longshot"
            } else {
                "record"
            };
            let abort_kind = kind.clone();
            let on_stop = Arc::new(move || {
                if let Ok(exe) = std::env::current_exe() {
                    let mut cmd = std::process::Command::new(exe);
                    cmd.arg(stop_subcmd)
                        .stdin(std::process::Stdio::null())
                        .stdout(std::process::Stdio::null())
                        .stderr(std::process::Stdio::null());
                    #[cfg(target_os = "windows")]
                    {
                        use std::os::windows::process::CommandExt;
                        cmd.creation_flags(crate::windows::process::CREATE_NO_WINDOW);
                    }
                    let _ = cmd.spawn();
                }
            });
            let on_cancel = Arc::new(move || {
                if let Ok(exe) = std::env::current_exe() {
                    let mut cmd = std::process::Command::new(exe);
                    cmd.args(["abort-session", "--kind", &abort_kind])
                        .stdin(std::process::Stdio::null())
                        .stdout(std::process::Stdio::null())
                        .stderr(std::process::Stdio::null());
                    #[cfg(target_os = "windows")]
                    {
                        use std::os::windows::process::CommandExt;
                        cmd.creation_flags(crate::windows::process::CREATE_NO_WINDOW);
                    }
                    let _ = cmd.spawn();
                }
            });
            let target_pos = x.zip(*y);
            return hyshot_editor::run_control_pill(hyshot_editor::ControlPillOptions {
                kind: pill_kind,
                state_file: state_file.clone(),
                status_file: status_file.clone(),
                monitor: monitor.clone(),
                target_pos,
                on_stop,
                on_cancel,
            });
        }
        Some(Subcommands::ClipboardServe { mime }) => {
            return hyshot_editor::clipboard::serve_from_stdin(mime.as_deref());
        }
        Some(Subcommands::OcrResult { file, delete_after }) => {
            let cfg = config::Config::load().unwrap_or_default();
            return capture_studio::run_ocr_result_from_file(file, *delete_after, debug, &cfg);
        }
        Some(Subcommands::NotifyWait {
            summary,
            body,
            timeout,
            file,
            url,
            ocr_file,
        }) => {
            if let Some(path) = file {
                crate::save::run_file_action_notification(summary, body, *timeout, path);
            } else if let Some(ocr_path) = ocr_file {
                crate::save::run_ocr_action_notification(summary, body, *timeout, ocr_path);
            } else if let Some(url) = url {
                hyshot_editor::notify::wait_url_notification(summary, body, url, *timeout);
            }
            return Ok(());
        }
        Some(Subcommands::Tray) => return tray::run_tray(debug),
        Some(Subcommands::LongshotWorker {
            output,
            status_file,
            monitor,
            x,
            y,
            w,
            h,
            ox,
            oy,
            ow,
            oh,
            fps,
            direction,
            debug,
        }) => {
            let geometry = crate::geometry::Geometry::new(*x, *y, *w, *h)?;
            let monitor_geometry = (*ow > 0 && *oh > 0)
                .then(|| crate::geometry::Geometry::new(*ox, *oy, *ow, *oh))
                .transpose()?;
            return longshot::worker::run_longshot_worker(
                longshot::worker::LongshotWorkerOptions {
                    output: output.clone(),
                    status_file: status_file.clone(),
                    monitor: monitor.clone(),
                    geometry,
                    monitor_geometry,
                    fps: *fps,
                    direction: longshot::stitcher::LongshotDirection::from_str_lossy(direction),
                    debug: *debug,
                },
            );
        }
        Some(Subcommands::RecordWorker {
            output,
            monitor,
            x,
            y,
            w,
            h,
            ox,
            oy,
            ow,
            oh,
            fps,
            format,
            quality,
            poster,
            bitrate,
            no_cursor,
            hw,
            audio,
            debug,
        }) => {
            let geometry = crate::geometry::Geometry::new(*x, *y, *w, *h)?;
            let monitor_geometry = (*ow > 0 && *oh > 0)
                .then(|| crate::geometry::Geometry::new(*ox, *oy, *ow, *oh))
                .transpose()?;
            return record::run_record_worker(record::RecordWorkerOptions {
                output: output.clone(),
                monitor: monitor.clone(),
                geometry,
                monitor_geometry,
                fps: *fps,
                format: format.clone(),
                quality: quality.clone(),
                poster: poster.clone(),
                bitrate: bitrate.clone(),
                no_cursor: *no_cursor,
                hw: *hw,
                audio: *audio,
                debug: *debug,
            });
        }
        _ => {}
    }

    let config = match config::Config::load() {
        Ok(cfg) => cfg,
        Err(err)
            if matches!(
                args.subcommand,
                None | Some(Subcommands::Studio | Subcommands::Gallery | Subcommands::Settings)
            ) =>
        {
            eprintln!(
                "Warning: config.toml parse error ({err:#}); falling back to defaults for GUI"
            );
            config::Config::default()
        }
        Err(err) => return Err(err),
    };

    // Ensure the background tray icon is running whenever the user invokes Hyshot.
    if !matches!(args.subcommand, Some(Subcommands::AbortSession { .. })) {
        tray::spawn_tray_detached();
    }

    // Default entry: open passed images in editor; otherwise the main window (or tray only, per config).
    let subcommand = match args.subcommand.take() {
        Some(cmd) => cmd,
        None => {
            if !args.files.is_empty() {
                return workflow::view_files(args.files, debug, &config);
            }
            if config.app.launch_to_tray() {
                // The tray was ensured above; nothing else to show.
                return Ok(());
            }
            return hub_bridge::run(HubTab::Capture, debug, &config);
        }
    };

    match subcommand {
        Subcommands::Capture { delay } => {
            let secs = delay.unwrap_or(config.capture.self_timer_seconds);
            if secs > 0 && !crate::countdown::run_countdown(secs)? {
                return Ok(());
            }
            capture_studio::run_smart_capture(CaptureMode::Full, debug, &config)
        }
        Subcommands::Studio => hub_bridge::run(HubTab::Capture, debug, &config),
        Subcommands::Gallery => hub_bridge::run(HubTab::History, debug, &config),
        Subcommands::Settings => hub_bridge::run(HubTab::Settings, debug, &config),
        Subcommands::Pin {
            image,
            text,
            table,
            image_card,
            monitor,
            x,
            y,
        } => capture_studio::run_pin(
            image,
            text,
            table,
            image_card,
            monitor.as_deref(),
            x.zip(y),
            debug,
            &config,
        ),
        Subcommands::Note { text, table, empty } => {
            capture_studio::run_sticky_note(text, table, empty, debug, &config)
        }
        Subcommands::Edit { images } => workflow::edit_files(images, debug, &config),
        Subcommands::Color => {
            capture_studio::run_smart_capture(CaptureMode::ColorPicker, debug, &config)
        }
        Subcommands::Ocr {
            window,
            no_window,
            stdout,
        } => capture_studio::run_smart_capture_with_options(
            CaptureMode::Ocr,
            debug,
            &config,
            capture_studio::OcrRunOptions {
                open_window: if window {
                    Some(true)
                } else if no_window {
                    Some(false)
                } else {
                    None
                },
                print_stdout: stdout,
            },
        ),
        Subcommands::Scan => capture_studio::run_smart_capture(CaptureMode::ScanQr, debug, &config),
        Subcommands::Qr { text } => capture_studio::run_qr_pin(text, debug, &config),
        Subcommands::External { name } => {
            capture_studio::run_smart_capture(CaptureMode::External(name), debug, &config)
        }
        Subcommands::Longshot {
            geometry,
            direction,
        } => {
            let preselected = geometry
                .as_deref()
                .map(|g| g.parse::<crate::geometry::Geometry>())
                .transpose()?;
            let mut effective_cfg = config.clone();
            if let Some(dir) = direction.as_deref() {
                effective_cfg.longshot.direction =
                    hyshot_editor::normalize_longshot_direction_key(dir).to_string();
            }
            longshot::handle_longshot(debug, &effective_cfg, preselected)
        }
        Subcommands::Record { geometry } => {
            let preselected = geometry
                .as_deref()
                .map(|g| g.parse::<crate::geometry::Geometry>())
                .transpose()?;
            record::handle_record(debug, &config, preselected)
        }
        Subcommands::AbortSession { kind } => {
            if kind == "longshot" {
                longshot::abort_longshot()
            } else {
                record::abort_record()
            }
        }
        Subcommands::Tray
        | Subcommands::Overlay { .. }
        | Subcommands::InputOverlay { .. }
        | Subcommands::ControlPill { .. }
        | Subcommands::ClipboardServe { .. }
        | Subcommands::NotifyWait { .. }
        | Subcommands::OcrResult { .. }
        | Subcommands::LongshotWorker { .. }
        | Subcommands::RecordWorker { .. } => {
            unreachable!()
        }
    }
}
