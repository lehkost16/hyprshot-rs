#![allow(clippy::large_unopt_stack_frames)]

use chrono::{DateTime, Local};
use clap::{Parser, Subcommand};
use std::path::PathBuf;

#[derive(Parser, Debug)]
#[command(
    name = "slate",
    version,
    about = "Slate — Desktop Ephemeral Stage: capture, floating cards, structured notes, and offline workshop"
)]
pub struct Args {
    #[command(subcommand)]
    pub subcommand: Option<Subcommands>,

    /// Image files to open directly in the built-in annotation editor.
    #[arg(value_name = "IMAGE")]
    pub files: Vec<PathBuf>,

    #[arg(short, long, help = "Print debug diagnostics")]
    pub debug: bool,
}

#[derive(Subcommand, Clone, Debug)]
pub enum Subcommands {
    #[command(about = "Launch fullscreen interactive Smart Capture")]
    Capture {
        #[arg(
            short = 'd',
            long,
            help = "Delay capture by N seconds with a click-through countdown"
        )]
        delay: Option<u32>,
    },
    #[command(about = "Run the native Wayland system tray icon and menu")]
    Tray,
    #[command(
        alias = "stage",
        about = "Open the Slate dashboard (default without arguments; [app] launch = \"tray\" keeps it in the tray)"
    )]
    Studio,
    #[command(alias = "vault", about = "Open the Slate stage vault")]
    Gallery,
    #[command(about = "Open graphical application settings")]
    Settings,
    #[command(
        about = "Pin clipboard image (or interactive text / table sticky note) as a floating window"
    )]
    Pin {
        #[arg(value_name = "IMAGE")]
        image: Option<PathBuf>,
        #[arg(long)]
        text: Option<String>,
        #[arg(long, help = "Force table grid view when pinning text")]
        table: bool,
        #[arg(
            long,
            help = "Rasterize text as a static image card instead of an interactive sticky note"
        )]
        image_card: bool,
        #[arg(
            long,
            help = "Always pin the raw clipboard bitmap even if tabular text is also present"
        )]
        raw_image: bool,
        #[arg(long, hide = true)]
        monitor: Option<String>,
        #[arg(long, hide = true, allow_negative_numbers = true)]
        x: Option<i32>,
        #[arg(long, hide = true, allow_negative_numbers = true)]
        y: Option<i32>,
    },
    #[command(about = "Toggle or open the floating multi-tab working sticky note")]
    Note {
        #[arg(value_name = "TEXT")]
        text: Option<String>,
        #[arg(
            short = 'c',
            long,
            help = "Create or replace note tab from current clipboard"
        )]
        clipboard: bool,
        #[arg(
            short = 'a',
            long,
            help = "Append clipboard or text to the active sticky note"
        )]
        append: bool,
        #[arg(long, help = "Force table grid view")]
        table: bool,
        #[arg(short = 'e', long, help = "Open a new blank sticky note tab")]
        empty: bool,
        #[arg(long, hide = true)]
        tab: Option<String>,
        #[arg(long, hide = true)]
        show: bool,
        #[arg(long, hide = true)]
        resume: bool,
        #[arg(long, hide = true)]
        serve: bool,
    },
    #[command(about = "Toggle offline voice quick-note dictation (powered by TinyASR)")]
    Voice {
        #[arg(
            short = 'l',
            long,
            help = "Speech recognition language: zh, en, or yue (defaults to [voice].language)"
        )]
        lang: Option<String>,
        #[arg(
            long,
            conflicts_with = "pin",
            help = "Copy recognized text to clipboard without appending to sticky note"
        )]
        copy: bool,
        #[arg(
            long,
            conflicts_with = "copy",
            help = "Pin recognized text as an independent floating note card"
        )]
        pin: bool,
        #[arg(long, help = "Print recognized text to stdout when finished")]
        stdout: bool,
    },
    #[command(about = "Open images in the built-in annotation window")]
    Edit {
        #[arg(value_name = "IMAGE")]
        images: Vec<PathBuf>,
    },
    #[command(about = "Start or stop scrolling screenshot capture")]
    Longshot {
        #[arg(long, allow_hyphen_values = true)]
        geometry: Option<String>,
        #[arg(long)]
        direction: Option<String>,
    },
    #[command(about = "Start or stop region screen recording")]
    Record {
        #[arg(long, allow_hyphen_values = true)]
        geometry: Option<String>,
    },
    #[command(about = "Pick a pixel color from the frozen screen (HEX / RGB / HSL)")]
    Color,
    #[command(about = "Select a screen region for built-in OCR text recognition")]
    Ocr {
        #[arg(
            long,
            conflicts_with = "no_window",
            help = "Open the OCR & translation result window after recognition"
        )]
        window: bool,
        #[arg(
            long,
            conflicts_with = "window",
            help = "Copy text and notify without opening the result window"
        )]
        no_window: bool,
        #[arg(
            long,
            help = "Print recognized text to stdout (skips the result window unless --window is also set)"
        )]
        stdout: bool,
    },
    #[command(about = "Select a screen region to scan a QR code or barcode")]
    Scan,
    #[command(about = "Generate and pin a QR code card from text or clipboard")]
    Qr {
        #[arg(value_name = "TEXT")]
        text: Option<String>,
    },
    #[command(about = "Run a configured external tool (e.g. ocr, translate) on a selected region")]
    External { name: String },
    #[command(hide = true)]
    OcrResult {
        #[arg(long)]
        file: PathBuf,
        #[arg(long)]
        delete_after: bool,
    },
    #[command(hide = true)]
    ControlPill {
        #[arg(long, default_value = "record")]
        kind: String,
        #[arg(long)]
        state_file: PathBuf,
        #[arg(long)]
        status_file: Option<PathBuf>,
        #[arg(long)]
        monitor: Option<String>,
        #[arg(long, allow_negative_numbers = true)]
        x: Option<i32>,
        #[arg(long, allow_negative_numbers = true)]
        y: Option<i32>,
    },
    #[command(hide = true)]
    AbortSession {
        #[arg(long, default_value = "record")]
        kind: String,
    },
    #[command(hide = true)]
    ClipboardServe {
        #[arg(long)]
        mime: Option<String>,
    },
    #[command(hide = true)]
    NotifyWait {
        #[arg(long, allow_hyphen_values = true)]
        summary: String,
        #[arg(long, allow_hyphen_values = true)]
        body: String,
        #[arg(long, default_value_t = 8000)]
        timeout: u32,
        #[arg(long, allow_hyphen_values = true, conflicts_with_all = ["url", "ocr_file"])]
        file: Option<PathBuf>,
        #[arg(long, allow_hyphen_values = true, conflicts_with_all = ["file", "ocr_file"])]
        url: Option<String>,
        #[arg(long, allow_hyphen_values = true, conflicts_with_all = ["file", "url"])]
        ocr_file: Option<PathBuf>,
    },
    #[command(hide = true)]
    Overlay {
        // Monitors positioned left/above origin (0, 0) produce negative coordinates.
        #[arg(long, allow_negative_numbers = true)]
        x: i32,
        #[arg(long, allow_negative_numbers = true)]
        y: i32,
        #[arg(long)]
        w: i32,
        #[arg(long)]
        h: i32,
        #[arg(long)]
        scale: f64,
        #[arg(long)]
        monitor: String,
        #[arg(long, allow_negative_numbers = true)]
        ox: i32,
        #[arg(long, allow_negative_numbers = true)]
        oy: i32,
        #[arg(long, default_value_t = 0)]
        ow: i32,
        #[arg(long, default_value_t = 0)]
        oh: i32,
        #[arg(long, default_value = "record")]
        kind: String,
        #[arg(long)]
        state_file: Option<PathBuf>,
        #[arg(long)]
        status_file: Option<PathBuf>,
        #[arg(long)]
        pill_monitor: Option<String>,
        #[arg(long, allow_negative_numbers = true, default_value_t = 0)]
        pill_x: i32,
        #[arg(long, allow_negative_numbers = true, default_value_t = 0)]
        pill_y: i32,
        #[arg(long)]
        debug: bool,
    },
    #[command(hide = true)]
    InputOverlay {
        #[arg(long, allow_negative_numbers = true)]
        x: i32,
        #[arg(long, allow_negative_numbers = true)]
        y: i32,
        #[arg(long)]
        w: i32,
        #[arg(long)]
        h: i32,
        #[arg(long)]
        scale: f64,
        #[arg(long)]
        monitor: String,
        #[arg(long, allow_negative_numbers = true)]
        ox: i32,
        #[arg(long, allow_negative_numbers = true)]
        oy: i32,
        #[arg(long, default_value = "bottom-center")]
        position: String,
        #[arg(long)]
        debug: bool,
    },
    #[command(hide = true)]
    LongshotWorker {
        #[arg(long)]
        output: PathBuf,
        #[arg(long)]
        status_file: PathBuf,
        #[arg(long)]
        monitor: String,
        #[arg(long, allow_negative_numbers = true)]
        x: i32,
        #[arg(long, allow_negative_numbers = true)]
        y: i32,
        #[arg(long)]
        w: i32,
        #[arg(long)]
        h: i32,
        #[arg(long, allow_negative_numbers = true, default_value_t = 0)]
        ox: i32,
        #[arg(long, allow_negative_numbers = true, default_value_t = 0)]
        oy: i32,
        #[arg(long, default_value_t = 0)]
        ow: i32,
        #[arg(long, default_value_t = 0)]
        oh: i32,
        #[arg(long, default_value_t = 24)]
        fps: u32,
        #[arg(long, default_value = "auto")]
        direction: String,
        #[arg(long)]
        debug: bool,
    },
    #[command(hide = true)]
    RecordWorker {
        #[arg(long)]
        output: PathBuf,
        #[arg(long)]
        monitor: String,
        #[arg(long, allow_negative_numbers = true)]
        x: i32,
        #[arg(long, allow_negative_numbers = true)]
        y: i32,
        #[arg(long)]
        w: i32,
        #[arg(long)]
        h: i32,
        #[arg(long, allow_negative_numbers = true, default_value_t = 0)]
        ox: i32,
        #[arg(long, allow_negative_numbers = true, default_value_t = 0)]
        oy: i32,
        #[arg(long, default_value_t = 0)]
        ow: i32,
        #[arg(long, default_value_t = 0)]
        oh: i32,
        #[arg(long, default_value_t = 30)]
        fps: u32,
        #[arg(long, default_value = "mp4")]
        format: String,
        #[arg(long, default_value = "balanced")]
        quality: String,
        #[arg(long)]
        poster: Option<PathBuf>,
        #[arg(long, default_value = "5 MB")]
        bitrate: String,
        #[arg(long)]
        no_cursor: bool,
        #[arg(long)]
        hw: bool,
        #[arg(long)]
        audio: bool,
        #[arg(long)]
        debug: bool,
    },
}

pub fn default_filename(now: DateTime<Local>) -> String {
    let config = crate::config::Config::load().unwrap_or_default();
    default_filename_for(now, &config.capture, "", "", None)
}

pub fn default_filename_for(
    now: DateTime<Local>,
    capture: &crate::config::CaptureConfig,
    app_name: &str,
    window_title: &str,
    save_dir: Option<&std::path::Path>,
) -> String {
    let ext = match capture.file_type.as_str() {
        "jpeg" => "jpeg",
        "jpg" => "jpg",
        "ppm" => "ppm",
        _ => "png",
    };
    default_filename_for_ext(now, capture, ext, app_name, window_title, save_dir)
}

pub fn default_filename_for_ext(
    now: DateTime<Local>,
    capture: &crate::config::CaptureConfig,
    ext: &str,
    app_name: &str,
    window_title: &str,
    save_dir: Option<&std::path::Path>,
) -> String {
    use chrono::{Datelike, Timelike};
    let ext = ext.trim().trim_start_matches('.');
    let ext = if ext.is_empty() { "png" } else { ext };
    let template = if capture.filename_template.trim().is_empty() {
        crate::config::DEFAULT_FILENAME_TEMPLATE
    } else {
        capture.filename_template.as_str()
    };
    let random = format!(
        "{:06x}",
        (now.timestamp_subsec_nanos() ^ std::process::id()) & 0xFF_FFFF
    );
    let mut increment = 1u64;
    loop {
        let stem = slate_kernels::naming::expand_template(
            template,
            &slate_kernels::naming::NamingInputs {
                year: now.year(),
                month: now.month(),
                day: now.day(),
                hour: now.hour(),
                minute: now.minute(),
                second: now.second(),
                millis: now.timestamp_subsec_millis(),
                app_name,
                window_title,
                increment,
                random: &random,
            },
        );
        let candidate = if increment == 1 || template.contains("%i") {
            format!("{stem}.{ext}")
        } else {
            format!("{stem}_{increment}.{ext}")
        };
        let exists = save_dir.is_some_and(|dir| dir.join(&candidate).exists());
        if !exists || increment >= 9999 {
            return candidate;
        }
        increment += 1;
    }
}
