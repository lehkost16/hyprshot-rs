use crate::cli::default_filename_for;
use crate::config::CaptureConfig;
use chrono::TimeZone;
use std::str::FromStr;
use std::{env, path::PathBuf};

#[test]
fn cli_exposes_version_and_stage_vault_aliases() {
    use clap::{CommandFactory, Parser};

    assert_eq!(crate::cli::Args::command().get_version(), Some("1.0.0"));
    let stage = crate::cli::Args::try_parse_from(["slate", "stage"]).unwrap();
    assert!(matches!(
        stage.subcommand,
        Some(crate::cli::Subcommands::Studio)
    ));
    let vault = crate::cli::Args::try_parse_from(["slate", "vault"]).unwrap();
    assert!(matches!(
        vault.subcommand,
        Some(crate::cli::Subcommands::Gallery)
    ));
}

#[test]
fn filename_includes_milliseconds() {
    let now = match chrono::Local
        .timestamp_millis_opt(1_700_000_000_123)
        .single()
    {
        Some(v) => v,
        None => panic!("Failed to construct timestamp for test"),
    };
    let name = default_filename_for(now, &CaptureConfig::default(), "", "", None);
    assert!(name.ends_with("-123_shot.png"));
}

#[test]
fn filenames_differ_for_distinct_timestamps() {
    let first = match chrono::Local
        .timestamp_millis_opt(1_700_000_000_001)
        .single()
    {
        Some(v) => v,
        None => panic!("Failed to construct first timestamp for test"),
    };
    let second = match chrono::Local
        .timestamp_millis_opt(1_700_000_000_002)
        .single()
    {
        Some(v) => v,
        None => panic!("Failed to construct second timestamp for test"),
    };
    let cfg = CaptureConfig::default();
    let a = default_filename_for(first, &cfg, "", "", None);
    let b = default_filename_for(second, &cfg, "", "", None);
    assert_ne!(a, b);
}

#[test]
fn geometry_parses_and_validates() {
    let geometry = match crate::platform::geometry::Geometry::from_str("10,20 300x400") {
        Ok(v) => v,
        Err(err) => panic!("Failed to parse geometry: {}", err),
    };
    assert_eq!(geometry.x, 10);
    assert_eq!(geometry.y, 20);
    assert_eq!(geometry.width, 300);
    assert_eq!(geometry.height, 400);

    assert!(crate::platform::geometry::Geometry::from_str("10,20 0x400").is_err());
    assert!(crate::platform::geometry::Geometry::from_str("10,20 -1x400").is_err());
    assert!(crate::platform::geometry::Geometry::from_str("10,20 300x0").is_err());
}

#[test]
fn test_default_config() {
    let config = crate::config::Config::default();
    let screens = crate::config::resolve_managed_media_dir(None, "screenshots", false).unwrap();
    let videos = crate::config::resolve_managed_media_dir(None, "recordings", false).unwrap();
    let data_root = crate::config::app_data_dir().unwrap();
    assert_eq!(screens, data_root.join("media").join("screenshots"));
    assert_eq!(videos, data_root.join("media").join("recordings"));
    assert!(config.capture.notification);
    assert_eq!(config.capture.notification_timeout, 3000);
    assert_eq!(config.longshot.fps, 24);
    assert_eq!(config.record.quality, "balanced");
    assert!(!config.record.audio);
    assert!(!config.record.show_keys);
    assert_eq!(config.record.keys_position, "bottom-center");
    assert!(!config.editor.auto_deactivate_tool_after_draw);
}

#[test]
fn record_config_normalizes_simple_options() {
    assert_eq!(slate_ui::normalize_record_quality_key("COMPACT"), "compact");
    assert_eq!(slate_ui::normalize_record_quality_key("high"), "high");
    assert_eq!(
        slate_ui::normalize_record_quality_key("whatever"),
        "balanced"
    );
    assert_eq!(slate_ui::normalize_record_format_key("GIF"), "gif");
    assert_eq!(slate_ui::normalize_record_format_key("webm"), "mp4");
    assert_eq!(slate_ui::normalize_record_format_key("strange"), "mp4");
}

#[test]
fn test_config_serialization() {
    let config = crate::config::Config::default();
    let toml_str = toml::to_string(&config).expect("Failed to serialize config");
    assert!(!toml_str.contains("[paths]"));
    assert!(!toml_str.contains("save_dir"));
    assert!(toml_str.contains("[capture]"));
    assert!(toml_str.contains("[stage]"));
    assert!(toml_str.contains("[editor]"));
    assert!(!toml_str.contains("[advanced]"));
}

#[test]
fn test_config_deserialization_and_legacy_field_tolerance() {
    let toml_str = r#"
        [paths]
        screenshots_dir = "~/Documents"

        [capture]
        notification = false
        save_file = false

        [advanced]
        delay_ms = 500

        [editor]
        auto_activate_default_tool = false
        active_tool = "Arrow"

        [record]
        save_dir = "~/Videos/Old"
        format = "webm"
        codec = "vp9"
        hwaccel = "none"
        gif_encoder = "ffmpeg"
        command_args = ["--foo"]
    "#;

    let mut config: crate::config::Config =
        toml::from_str(toml_str).expect("Failed to deserialize config");
    config.record.sanitize();
    assert!(!config.capture.notification);
    assert_eq!(config.editor.active_tool, "Arrow");
    assert_eq!(config.record.format, "mp4");
}

#[test]
fn example_config_parses_cleanly() {
    let example = include_str!("../config.example.toml");
    let config: crate::config::Config =
        toml::from_str(example).expect("config.example.toml must parse cleanly");
    assert_eq!(config.capture.file_type, "png");
    assert_eq!(config.editor.active_tool, "Rectangle");
    assert!(!config.editor.auto_deactivate_tool_after_draw);
}

#[test]
fn test_partial_config() {
    let toml_str = r#"
        [record]
        show_keys = true
    "#;

    let config: crate::config::Config = match toml::from_str(toml_str) {
        Ok(v) => v,
        Err(err) => panic!("Failed to deserialize partial config: {}", err),
    };
    assert!(config.record.show_keys);
    assert!(config.capture.notification);
}

#[test]
fn test_expand_path_tilde() {
    let result = match crate::config::expand_path("~/Pictures") {
        Ok(v) => v,
        Err(err) => panic!("Failed to expand path: {}", err),
    };
    let home = match dirs::home_dir() {
        Some(v) => v,
        None => panic!("Failed to resolve home directory"),
    };
    assert_eq!(result, home.join("Pictures"));

    let result = match crate::config::expand_path("~") {
        Ok(v) => v,
        Err(err) => panic!("Failed to expand home path: {}", err),
    };
    assert_eq!(result, home);
}

#[test]
fn test_expand_path_env_vars() {
    #[cfg(windows)]
    let (var, expected) = (
        "USERPROFILE",
        env::var("USERPROFILE").expect("USERPROFILE is set"),
    );
    #[cfg(not(windows))]
    let (var, expected) = ("HOME", env::var("HOME").expect("HOME is set"));
    let result = crate::config::expand_path(&format!("${var}/screenshots")).unwrap();
    assert_eq!(result, PathBuf::from(expected).join("screenshots"));
}

#[test]
fn test_expand_path_xdg_pictures() {
    let result = match crate::config::expand_path("$XDG_PICTURES_DIR/screenshots") {
        Ok(v) => v,
        Err(err) => panic!("Failed to expand XDG pictures path: {}", err),
    };
    if let Some(pictures_dir) = dirs::picture_dir() {
        assert_eq!(result, pictures_dir.join("screenshots"));
    } else {
        let home = match dirs::home_dir() {
            Some(v) => v,
            None => panic!("Failed to resolve home directory"),
        };
        assert_eq!(result, home.join("Pictures/screenshots"));
    }

    let vid_result = crate::config::expand_path("$XDG_VIDEOS_DIR/Screenrecords").unwrap();
    if let Some(videos_dir) = dirs::video_dir() {
        assert_eq!(vid_result, videos_dir.join("Screenrecords"));
    }
}

#[test]
fn test_expand_path_empty() {
    let result = match crate::config::expand_path("") {
        Ok(v) => v,
        Err(err) => panic!("Failed to expand empty path: {}", err),
    };
    assert_eq!(result, PathBuf::from("."));
}

#[test]
fn test_expand_path_no_expansion() {
    let result = match crate::config::expand_path("/absolute/path") {
        Ok(v) => v,
        Err(err) => panic!("Failed to expand absolute path: {}", err),
    };
    assert_eq!(result, PathBuf::from("/absolute/path"));

    let result = match crate::config::expand_path("relative/path") {
        Ok(v) => v,
        Err(err) => panic!("Failed to expand relative path: {}", err),
    };
    assert_eq!(result, PathBuf::from("relative/path"));
}

#[test]
fn test_expand_path_undefined_var() {
    let result = match crate::config::expand_path("$UNDEFINED_VAR_12345/test") {
        Ok(v) => v,
        Err(err) => panic!("Failed to expand undefined var path: {}", err),
    };
    assert_eq!(result, PathBuf::from("$UNDEFINED_VAR_12345/test"));
}

#[test]
fn test_managed_media_dir_respects_env_override_and_defaults_to_app_data() {
    let overridden =
        crate::config::resolve_managed_media_dir(Some("/env/path"), "screenshots", false)
            .expect("Failed to resolve screenshots dir (env)");
    assert_eq!(overridden, PathBuf::from("/env/path"));

    let managed = crate::config::resolve_managed_media_dir(None, "recordings", false)
        .expect("Failed to resolve managed recordings dir");
    assert_eq!(
        managed,
        crate::config::app_data_dir()
            .unwrap()
            .join("media")
            .join("recordings")
    );
}
#[test]
fn built_in_editor_cli_and_default() {
    use clap::Parser;
    let args =
        crate::cli::Args::try_parse_from(["slate", "edit", "/tmp/image with spaces.png"]).unwrap();
    match args.subcommand.unwrap() {
        crate::cli::Subcommands::Edit { images } => {
            assert_eq!(
                images,
                vec![std::path::PathBuf::from("/tmp/image with spaces.png")]
            );
        }
        _ => panic!("expected edit command"),
    }
    assert!(
        toml::to_string(&crate::config::Config::default())
            .unwrap()
            .find("[annotate]")
            .is_none()
    );
}

#[test]
fn explicit_editor_preferences_roundtrip_without_style_memory() {
    let mut config = crate::config::Config::default();
    config.editor.active_tool = "Pencil".into();
    config.editor.exit_after_save = true;
    let serialized = toml::to_string_pretty(&config).unwrap();
    let decoded: crate::config::Config = toml::from_str(&serialized).unwrap();
    assert_eq!(decoded.editor, config.editor);
}

#[test]
fn config_save_replaces_complete_document() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("nested/config.toml");
    let mut config = crate::config::Config::default();
    config.save_to(&path).unwrap();
    config.editor.exit_after_copy = true;
    config.record.show_keys = true;
    config.save_to(&path).unwrap();
    let loaded: crate::config::Config =
        toml::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert!(loaded.editor.exit_after_copy);
    assert!(loaded.record.show_keys);
    assert_eq!(
        std::fs::read_dir(path.parent().unwrap()).unwrap().count(),
        1
    );
}

#[test]
fn overlay_subcommand_accepts_negative_monitor_and_selection_coords() {
    use clap::Parser;
    let args = crate::cli::Args::try_parse_from([
        "slate",
        "overlay",
        "--x",
        "-100",
        "--y",
        "-500",
        "--w",
        "300",
        "--h",
        "200",
        "--scale",
        "1",
        "--monitor",
        "DP-2",
        "--ox",
        "-256",
        "--oy",
        "-1440",
        "--kind",
        "record",
    ])
    .unwrap();
    match args.subcommand.unwrap() {
        crate::cli::Subcommands::Overlay {
            x,
            y,
            w,
            h,
            monitor,
            ox,
            oy,
            kind,
            ..
        } => {
            assert_eq!((x, y, w, h), (-100, -500, 300, 200));
            assert_eq!((ox, oy), (-256, -1440));
            assert_eq!(monitor, "DP-2");
            assert_eq!(kind, "record");
        }
        other => panic!("expected overlay subcommand, got {other:?}"),
    }
}

#[test]
fn app_subcommands_and_direct_file_dispatch_parse_cleanly() {
    use clap::Parser;
    let empty = crate::cli::Args::try_parse_from(["slate"]).unwrap();
    assert!(empty.subcommand.is_none());
    assert!(empty.files.is_empty());

    assert!(matches!(
        crate::cli::Args::try_parse_from(["slate", "capture"])
            .unwrap()
            .subcommand,
        Some(crate::cli::Subcommands::Capture { delay: None })
    ));
    assert!(matches!(
        crate::cli::Args::try_parse_from(["slate", "capture", "--delay", "5"])
            .unwrap()
            .subcommand,
        Some(crate::cli::Subcommands::Capture { delay: Some(5) })
    ));
    assert!(matches!(
        crate::cli::Args::try_parse_from(["slate", "longshot"])
            .unwrap()
            .subcommand,
        Some(crate::cli::Subcommands::Longshot {
            geometry: None,
            direction: None,
        })
    ));
    assert!(matches!(
        crate::cli::Args::try_parse_from(["slate", "tray"])
            .unwrap()
            .subcommand,
        Some(crate::cli::Subcommands::Tray)
    ));
    assert!(matches!(
        crate::cli::Args::try_parse_from(["slate", "studio"])
            .unwrap()
            .subcommand,
        Some(crate::cli::Subcommands::Studio)
    ));
    assert!(matches!(
        crate::cli::Args::try_parse_from(["slate", "gallery"])
            .unwrap()
            .subcommand,
        Some(crate::cli::Subcommands::Gallery)
    ));
    assert!(matches!(
        crate::cli::Args::try_parse_from(["slate", "settings"])
            .unwrap()
            .subcommand,
        Some(crate::cli::Subcommands::Settings)
    ));
    assert!(matches!(
        crate::cli::Args::try_parse_from(["slate", "pin"])
            .unwrap()
            .subcommand,
        Some(crate::cli::Subcommands::Pin {
            image: None,
            text: None,
            table: false,
            image_card: false,
            raw_image: false,
            monitor: None,
            x: None,
            y: None,
        })
    ));

    let open_img = crate::cli::Args::try_parse_from(["slate", "/tmp/demo.png"]).unwrap();
    assert!(open_img.subcommand.is_none());
    assert_eq!(
        open_img.files,
        vec![std::path::PathBuf::from("/tmp/demo.png")]
    );

    let rec_geom =
        crate::cli::Args::try_parse_from(["slate", "record", "--geometry", "-100,-500 300x200"])
            .unwrap();
    match rec_geom.subcommand.unwrap() {
        crate::cli::Subcommands::Record { geometry } => {
            assert_eq!(geometry.as_deref(), Some("-100,-500 300x200"));
        }
        other => panic!("expected Record, got {other:?}"),
    }

    let pill = crate::cli::Args::try_parse_from([
        "slate",
        "control-pill",
        "--kind",
        "record",
        "--state-file",
        "/tmp/record.json",
        "--monitor",
        "DP-2",
        "--x",
        "120",
        "--y",
        "48",
    ])
    .unwrap();
    match pill.subcommand.unwrap() {
        crate::cli::Subcommands::ControlPill {
            kind,
            state_file,
            status_file,
            monitor,
            x,
            y,
        } => {
            assert_eq!(kind, "record");
            assert_eq!(state_file, std::path::PathBuf::from("/tmp/record.json"));
            assert!(status_file.is_none());
            assert_eq!(monitor.as_deref(), Some("DP-2"));
            assert_eq!((x, y), (Some(120), Some(48)));
        }
        other => panic!("expected ControlPill, got {other:?}"),
    }

    // Legacy CLI flags and terminal-only subcommands are removed.
    assert!(crate::cli::Args::try_parse_from(["slate", "longshot", "--edit"]).is_err());
    assert!(crate::cli::Args::try_parse_from(["slate", "--raw", "now"]).is_err());
}

#[test]
fn internal_clipboard_and_notify_helpers_parse_cleanly() {
    use clap::Parser;
    let clip =
        crate::cli::Args::try_parse_from(["slate", "clipboard-serve", "--mime", "image/png"])
            .unwrap();
    match clip.subcommand.unwrap() {
        crate::cli::Subcommands::ClipboardServe { mime } => {
            assert_eq!(mime.as_deref(), Some("image/png"));
        }
        other => panic!("expected ClipboardServe, got {other:?}"),
    }

    let notify = crate::cli::Args::try_parse_from([
        "slate",
        "notify-wait",
        "--summary",
        "-leading-hyphen",
        "--body",
        "-body-text",
        "--timeout",
        "9000",
        "--file",
        "/tmp/shot.png",
    ])
    .unwrap();
    match notify.subcommand.unwrap() {
        crate::cli::Subcommands::NotifyWait {
            summary,
            body,
            timeout,
            file,
            url,
            ocr_file,
        } => {
            assert_eq!(summary, "-leading-hyphen");
            assert_eq!(body, "-body-text");
            assert_eq!(timeout, 9000);
            assert_eq!(file, Some(PathBuf::from("/tmp/shot.png")));
            assert_eq!(url, None);
            assert_eq!(ocr_file, None);
        }
        other => panic!("expected NotifyWait, got {other:?}"),
    }
}

#[test]
fn native_capture_encoder_handles_png_jpeg_and_ppm() {
    let rgba = vec![
        255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255,
    ];
    let png = crate::platform::utils::encode_captured_rgba(&rgba, 2, 2, "png", 100, 6).unwrap();
    assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");

    let fast_png =
        crate::platform::utils::encode_captured_rgba(&rgba, 2, 2, "png", 100, 1).unwrap();
    assert_eq!(&fast_png[..8], b"\x89PNG\r\n\x1a\n");

    let jpg = crate::platform::utils::encode_captured_rgba(&rgba, 2, 2, "jpeg", 90, 6).unwrap();
    assert_eq!(&jpg[..2], &[0xFF, 0xD8]);

    let ppm = crate::platform::utils::encode_captured_rgba(&rgba, 2, 2, "ppm", 100, 6).unwrap();
    assert!(ppm.starts_with(b"P6"));
}

#[test]
fn new_tool_subcommands_parse_cleanly() {
    use clap::Parser;
    let color = crate::cli::Args::try_parse_from(["slate", "color"]).unwrap();
    assert!(matches!(
        color.subcommand,
        Some(crate::cli::Subcommands::Color)
    ));

    let ocr = crate::cli::Args::try_parse_from(["slate", "ocr"]).unwrap();
    match ocr.subcommand {
        Some(crate::cli::Subcommands::Ocr {
            window,
            no_window,
            stdout,
        }) => {
            assert!(!window && !no_window && !stdout);
        }
        other => panic!("expected Ocr, got {other:?}"),
    }

    let ocr_stdout_win =
        crate::cli::Args::try_parse_from(["slate", "ocr", "--stdout", "--window"]).unwrap();
    match ocr_stdout_win.subcommand {
        Some(crate::cli::Subcommands::Ocr {
            window,
            no_window,
            stdout,
        }) => {
            assert!(window && !no_window && stdout);
        }
        other => panic!("expected Ocr, got {other:?}"),
    }

    let ocr_no_win = crate::cli::Args::try_parse_from(["slate", "ocr", "--no-window"]).unwrap();
    match ocr_no_win.subcommand {
        Some(crate::cli::Subcommands::Ocr {
            window,
            no_window,
            stdout,
        }) => {
            assert!(!window && no_window && !stdout);
        }
        other => panic!("expected Ocr, got {other:?}"),
    }

    assert!(crate::cli::Args::try_parse_from(["slate", "ocr", "--window", "--no-window"]).is_err());

    let notify_ocr = crate::cli::Args::try_parse_from([
        "slate",
        "notify-wait",
        "--summary",
        "已复制",
        "--body",
        "-test",
        "--ocr-file",
        "/tmp/ocr.txt",
    ])
    .unwrap();
    match notify_ocr.subcommand {
        Some(crate::cli::Subcommands::NotifyWait {
            ocr_file,
            file,
            url,
            ..
        }) => {
            assert_eq!(ocr_file, Some(std::path::PathBuf::from("/tmp/ocr.txt")));
            assert!(file.is_none());
            assert!(url.is_none());
        }
        other => panic!("expected NotifyWait, got {other:?}"),
    }

    assert!(
        crate::cli::Args::try_parse_from([
            "slate",
            "notify-wait",
            "--summary",
            "s",
            "--body",
            "b",
            "--file",
            "/tmp/a.png",
            "--ocr-file",
            "/tmp/ocr.txt",
        ])
        .is_err()
    );

    let scan = crate::cli::Args::try_parse_from(["slate", "scan"]).unwrap();
    assert!(matches!(
        scan.subcommand,
        Some(crate::cli::Subcommands::Scan)
    ));

    let pin_text = crate::cli::Args::try_parse_from(["slate", "pin", "--text", "hello"]).unwrap();
    match pin_text.subcommand {
        Some(crate::cli::Subcommands::Pin {
            image,
            text,
            table,
            image_card,
            raw_image,
            ..
        }) => {
            assert!(image.is_none());
            assert_eq!(text.as_deref(), Some("hello"));
            assert!(!table);
            assert!(!image_card);
            assert!(!raw_image);
        }
        other => panic!("expected Pin, got {other:?}"),
    }

    let pin_raw = crate::cli::Args::try_parse_from(["slate", "pin", "--raw-image"]).unwrap();
    assert!(matches!(
        pin_raw.subcommand,
        Some(crate::cli::Subcommands::Pin {
            raw_image: true,
            ..
        })
    ));

    let note_cmd =
        crate::cli::Args::try_parse_from(["slate", "note", "--table", "a\tb\n1\t2"]).unwrap();
    match note_cmd.subcommand {
        Some(crate::cli::Subcommands::Note {
            text,
            clipboard,
            append,
            table,
            empty,
            tab,
            show,
            resume,
            serve,
        }) => {
            assert_eq!(text.as_deref(), Some("a\tb\n1\t2"));
            assert!(!clipboard);
            assert!(!append);
            assert!(table);
            assert!(!empty);
            assert!(tab.is_none());
            assert!(!show);
            assert!(!resume);
            assert!(!serve);
        }
        other => panic!("expected Note, got {other:?}"),
    }

    let note_clip = crate::cli::Args::try_parse_from(["slate", "note", "--clipboard"]).unwrap();
    assert!(matches!(
        note_clip.subcommand,
        Some(crate::cli::Subcommands::Note {
            text: None,
            clipboard: true,
            append: false,
            table: false,
            empty: false,
            tab: None,
            show: false,
            resume: false,
            serve: false,
        })
    ));

    let note_append = crate::cli::Args::try_parse_from(["slate", "note", "-a"]).unwrap();
    assert!(matches!(
        note_append.subcommand,
        Some(crate::cli::Subcommands::Note {
            text: None,
            clipboard: false,
            append: true,
            table: false,
            empty: false,
            tab: None,
            show: false,
            resume: false,
            serve: false,
        })
    ));

    let note_tab = crate::cli::Args::try_parse_from(["slate", "note", "--tab", "tab-1"]).unwrap();
    match note_tab.subcommand {
        Some(crate::cli::Subcommands::Note { tab, .. }) => {
            assert_eq!(tab.as_deref(), Some("tab-1"));
        }
        other => panic!("expected Note --tab, got {other:?}"),
    }

    let note_empty = crate::cli::Args::try_parse_from(["slate", "note", "--empty"]).unwrap();
    assert!(matches!(
        note_empty.subcommand,
        Some(crate::cli::Subcommands::Note {
            text: None,
            clipboard: false,
            append: false,
            table: false,
            empty: true,
            tab: None,
            show: false,
            resume: false,
            serve: false,
        })
    ));

    let note_serve = crate::cli::Args::try_parse_from(["slate", "note", "--serve"]).unwrap();
    assert!(matches!(
        note_serve.subcommand,
        Some(crate::cli::Subcommands::Note { serve: true, .. })
    ));

    let qr = crate::cli::Args::try_parse_from(["slate", "qr", "https://example.com"]).unwrap();
    match qr.subcommand {
        Some(crate::cli::Subcommands::Qr { text }) => {
            assert_eq!(text.as_deref(), Some("https://example.com"));
        }
        other => panic!("expected Qr, got {other:?}"),
    }

    let ocr_keep =
        crate::cli::Args::try_parse_from(["slate", "ocr-result", "--file", "/tmp/a.png"]).unwrap();
    match ocr_keep.subcommand {
        Some(crate::cli::Subcommands::OcrResult { file, delete_after }) => {
            assert_eq!(file, std::path::PathBuf::from("/tmp/a.png"));
            assert!(!delete_after);
        }
        other => panic!("expected OcrResult, got {other:?}"),
    }

    let ocr_del = crate::cli::Args::try_parse_from([
        "slate",
        "ocr-result",
        "--delete-after",
        "--file",
        "/tmp/tmp.txt",
    ])
    .unwrap();
    match ocr_del.subcommand {
        Some(crate::cli::Subcommands::OcrResult { file, delete_after }) => {
            assert_eq!(file, std::path::PathBuf::from("/tmp/tmp.txt"));
            assert!(delete_after);
        }
        other => panic!("expected OcrResult, got {other:?}"),
    }
}
