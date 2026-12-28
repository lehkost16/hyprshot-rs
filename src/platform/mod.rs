pub mod a11y;
pub mod compositor;
pub mod geometry;
#[cfg(target_os = "linux")]
pub mod linux;
#[cfg(any(target_os = "macos", test))]
pub mod macos;
pub mod utils;
#[cfg(target_os = "windows")]
pub mod windows;

#[cfg(target_os = "linux")]
pub use linux::{countdown, screen_capture, tray};
#[cfg(target_os = "macos")]
pub use macos::{countdown, screen_capture, tray};
#[cfg(target_os = "windows")]
pub use windows::{countdown, screen_capture, tray};
