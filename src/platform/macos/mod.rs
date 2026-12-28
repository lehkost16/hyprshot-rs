#![allow(deprecated)]

#[cfg(target_os = "macos")]
pub(crate) mod autostart;
#[cfg(target_os = "macos")]
pub(crate) mod avwriter_sink;
#[cfg(target_os = "macos")]
pub(crate) mod display;
#[cfg(target_os = "macos")]
pub(crate) mod frames;
pub(crate) mod geometry;
