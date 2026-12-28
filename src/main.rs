#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use anyhow::Result;
use clap::Parser;

mod app;
mod capture;
mod cli;
mod config;
mod editor_state;
mod hub;
mod platform;
mod stage;

pub use cli::{Args, Subcommands, default_filename};

#[cfg(target_os = "windows")]
fn init_dpi_awareness() {
    use windows_sys::Win32::UI::HiDpi::{
        DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, PROCESS_PER_MONITOR_DPI_AWARE,
        SetProcessDpiAwareness, SetProcessDpiAwarenessContext,
    };
    // Ensure Win32 rect/DWM/DPI calls match GPUI before any window or monitor query.
    unsafe {
        if SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) == 0 {
            let _ = SetProcessDpiAwareness(PROCESS_PER_MONITOR_DPI_AWARE);
        }
    }
}

fn main() -> Result<()> {
    #[cfg(target_os = "windows")]
    init_dpi_awareness();
    let args = Args::parse();
    let _ = env_logger::Builder::from_env(
        env_logger::Env::default().default_filter_or(if args.debug { "debug" } else { "warn" }),
    )
    .try_init();
    app::run(args)
}

#[cfg(test)]
mod tests;
