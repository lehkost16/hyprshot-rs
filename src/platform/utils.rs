use anyhow::{Context, Result};
use std::io::Read;
use std::path::PathBuf;
use std::process::{Child, Command, ExitStatus, Output, Stdio};
use std::thread;
use std::time::{Duration, Instant};

#[cfg(target_os = "linux")]
use wayland_client::{
    Connection, Dispatch, QueueHandle, WEnum,
    protocol::{
        wl_output::{Mode as WlOutputMode, Transform as WlOutputTransform, WlOutput},
        wl_registry::WlRegistry,
    },
};
#[cfg(target_os = "linux")]
use wayland_protocols::xdg::xdg_output::zv1::client::{
    zxdg_output_manager_v1::ZxdgOutputManagerV1, zxdg_output_v1::ZxdgOutputV1,
};

pub fn runtime_state_path(filename: &str) -> PathBuf {
    if let Ok(path) = crate::capture::session::state_path(filename) {
        return path;
    }
    std::env::temp_dir().join(filename)
}

#[cfg(not(target_os = "linux"))]
pub(crate) fn wayland_query_monitors() -> Result<Vec<crate::platform::compositor::MonitorInfo>> {
    anyhow::bail!("Wayland output query is only supported on Linux")
}

#[cfg(target_os = "linux")]
pub(crate) fn wayland_query_monitors() -> Result<Vec<crate::platform::compositor::MonitorInfo>> {
    let conn = Connection::connect_to_env().context("Failed to connect to Wayland")?;
    let mut event_queue = conn.new_event_queue();
    let qh = event_queue.handle();

    let _registry = conn.display().get_registry(&qh, ());

    #[derive(Debug)]
    struct OutputKey(usize);

    struct OutputEntry {
        output: WlOutput,
        name: Option<String>,
        xdg_output: Option<ZxdgOutputV1>,
        pos_x: Option<i32>,
        pos_y: Option<i32>,
        mode_width: Option<i32>,
        mode_height: Option<i32>,
        rotated_90: bool,
        scale: i32,
        logical_x: Option<i32>,
        logical_y: Option<i32>,
        logical_width: Option<i32>,
        logical_height: Option<i32>,
    }

    struct State {
        outputs: Vec<OutputEntry>,
        xdg_output_manager: Option<ZxdgOutputManagerV1>,
    }

    impl Dispatch<WlRegistry, ()> for State {
        fn event(
            state: &mut Self,
            registry: &WlRegistry,
            event: wayland_client::protocol::wl_registry::Event,
            _: &(),
            _: &Connection,
            qh: &QueueHandle<Self>,
        ) {
            if let wayland_client::protocol::wl_registry::Event::Global {
                name,
                interface,
                version,
            } = event
            {
                match interface.as_str() {
                    "wl_output" => {
                        let idx = state.outputs.len();
                        let output = registry.bind::<WlOutput, _, _>(
                            name,
                            version.min(4),
                            qh,
                            OutputKey(idx),
                        );
                        state.outputs.push(OutputEntry {
                            output,
                            name: None,
                            xdg_output: None,
                            pos_x: None,
                            pos_y: None,
                            mode_width: None,
                            mode_height: None,
                            rotated_90: false,
                            scale: 1,
                            logical_x: None,
                            logical_y: None,
                            logical_width: None,
                            logical_height: None,
                        });
                    }
                    "zxdg_output_manager_v1" => {
                        state.xdg_output_manager =
                            Some(registry.bind(name, version.min(3), qh, ()));
                    }
                    _ => {}
                }
            }
        }
    }

    impl Dispatch<WlOutput, OutputKey> for State {
        fn event(
            state: &mut Self,
            _: &WlOutput,
            event: wayland_client::protocol::wl_output::Event,
            data: &OutputKey,
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            let Some(entry) = state.outputs.get_mut(data.0) else {
                return;
            };
            match event {
                wayland_client::protocol::wl_output::Event::Name { name } => {
                    entry.name = Some(name);
                }
                wayland_client::protocol::wl_output::Event::Geometry {
                    x, y, transform, ..
                } => {
                    entry.pos_x = Some(x);
                    entry.pos_y = Some(y);
                    entry.rotated_90 = matches!(
                        transform,
                        WEnum::Value(
                            WlOutputTransform::_90
                                | WlOutputTransform::_270
                                | WlOutputTransform::Flipped90
                                | WlOutputTransform::Flipped270
                        )
                    );
                }
                wayland_client::protocol::wl_output::Event::Mode {
                    flags,
                    width,
                    height,
                    ..
                } => {
                    let is_current = match flags {
                        wayland_client::WEnum::Value(f) => f.contains(WlOutputMode::Current),
                        wayland_client::WEnum::Unknown(_) => false,
                    };
                    if is_current {
                        entry.mode_width = Some(width);
                        entry.mode_height = Some(height);
                    }
                }
                wayland_client::protocol::wl_output::Event::Scale { factor } => {
                    entry.scale = factor.max(1);
                }
                _ => {}
            }
        }
    }

    impl Dispatch<ZxdgOutputV1, OutputKey> for State {
        fn event(
            state: &mut Self,
            _: &ZxdgOutputV1,
            event: wayland_protocols::xdg::xdg_output::zv1::client::zxdg_output_v1::Event,
            data: &OutputKey,
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            let Some(entry) = state.outputs.get_mut(data.0) else {
                return;
            };
            match event {
                wayland_protocols::xdg::xdg_output::zv1::client::zxdg_output_v1::Event::Name { name } => {
                    entry.name = Some(name);
                }
                wayland_protocols::xdg::xdg_output::zv1::client::zxdg_output_v1::Event::LogicalPosition { x, y } => {
                    entry.logical_x = Some(x);
                    entry.logical_y = Some(y);
                }
                wayland_protocols::xdg::xdg_output::zv1::client::zxdg_output_v1::Event::LogicalSize { width, height } => {
                    entry.logical_width = Some(width);
                    entry.logical_height = Some(height);
                }
                _ => {}
            }
        }
    }

    wayland_client::delegate_noop!(State: ignore ZxdgOutputManagerV1);

    let mut state = State {
        outputs: Vec::new(),
        xdg_output_manager: None,
    };

    event_queue
        .roundtrip(&mut state)
        .context("Failed to initialize Wayland outputs")?;

    if let Some(manager) = &state.xdg_output_manager {
        for (idx, entry) in state.outputs.iter_mut().enumerate() {
            let xdg_output = manager.get_xdg_output(&entry.output, &qh, OutputKey(idx));
            entry.xdg_output = Some(xdg_output);
        }
        event_queue
            .roundtrip(&mut state)
            .context("Failed to receive Wayland output geometry")?;
    }

    fn output_logical_size(output: &OutputEntry) -> Option<(i32, i32)> {
        if let (Some(width), Some(height)) = (output.logical_width, output.logical_height)
            && width > 0
            && height > 0
        {
            return Some((width, height));
        }
        let (mut mode_width, mut mode_height) = (output.mode_width?, output.mode_height?);
        if output.rotated_90 {
            std::mem::swap(&mut mode_width, &mut mode_height);
        }
        let scale = output.scale.max(1);
        Some((
            ((mode_width as f64) / (scale as f64)).round() as i32,
            ((mode_height as f64) / (scale as f64)).round() as i32,
        ))
    }

    let mut monitors = Vec::new();
    for (idx, output) in state.outputs.iter().enumerate() {
        let (ox, oy) = match (
            output.logical_x.or(output.pos_x),
            output.logical_y.or(output.pos_y),
        ) {
            (Some(ox), Some(oy)) => (ox, oy),
            _ => continue,
        };
        let (ow, oh) = match output_logical_size(output) {
            Some(v) => v,
            None => continue,
        };
        let name = output
            .name
            .clone()
            .unwrap_or_else(|| format!("output-{}", idx));
        let scale = infer_fractional_scale(
            output.mode_width,
            output.mode_height,
            output.logical_width,
            output.logical_height,
            output.rotated_90,
            output.scale,
        );
        let mon = crate::platform::compositor::MonitorInfo {
            name,
            scale,
            x: ox,
            y: oy,
            width: ow,
            height: oh,
        };
        if mon.geometry().is_ok() {
            monitors.push(mon);
        }
    }

    Ok(monitors)
}

fn wait_with_timeout(child: &mut Child, timeout: Duration) -> Result<ExitStatus> {
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait().context("Failed to poll process status")? {
            return Ok(status);
        }
        if start.elapsed() >= timeout {
            let _ = child.kill();
            let _ = child.wait();
            return Err(anyhow::anyhow!("Process timed out after {:?}", timeout));
        }
        thread::sleep(Duration::from_millis(10));
    }
}

// Run a short-lived command with a timeout and capture Output; used for hyprctl.
pub fn output_with_timeout(mut cmd: Command, timeout: Duration) -> Result<Output> {
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn().context("Failed to spawn command")?;
    let mut stdout = child
        .stdout
        .take()
        .context("Failed to capture command stdout")?;
    let mut stderr = child
        .stderr
        .take()
        .context("Failed to capture command stderr")?;
    let out_handle = thread::spawn(move || -> std::io::Result<Vec<u8>> {
        let mut buf = Vec::new();
        stdout.read_to_end(&mut buf)?;
        Ok(buf)
    });
    let err_handle = thread::spawn(move || -> std::io::Result<Vec<u8>> {
        let mut buf = Vec::new();
        stderr.read_to_end(&mut buf)?;
        Ok(buf)
    });
    let status = match wait_with_timeout(&mut child, timeout) {
        Ok(status) => status,
        Err(err) => {
            let _ = out_handle.join();
            let _ = err_handle.join();
            return Err(err);
        }
    };
    let stdout = out_handle
        .join()
        .unwrap_or_else(|_| Ok(Vec::new()))
        .context("Failed to read command stdout")?;
    let stderr = err_handle
        .join()
        .unwrap_or_else(|_| Ok(Vec::new()))
        .context("Failed to read command stderr")?;
    Ok(Output {
        status,
        stdout,
        stderr,
    })
}

pub(crate) fn encode_captured_rgba(
    rgba: &[u8],
    width: u32,
    height: u32,
    file_type: &str,
    jpeg_quality: u32,
    png_level: u32,
) -> Result<Vec<u8>> {
    use image::{
        ExtendedColorType, ImageEncoder,
        codecs::{
            jpeg::JpegEncoder,
            png::{CompressionType, FilterType},
            pnm::{PnmEncoder, PnmSubtype, SampleEncoding},
        },
    };

    let expected_len = (width as usize)
        .checked_mul(height as usize)
        .and_then(|px| px.checked_mul(4))
        .context("Captured RGBA buffer dimensions overflow")?;
    anyhow::ensure!(
        rgba.len() == expected_len,
        "Captured RGBA buffer dimensions do not match byte length"
    );

    let mut out = Vec::new();
    match file_type.trim().to_lowercase().as_str() {
        "jpeg" | "jpg" => {
            let rgb = slate_kernels::codec::flatten_rgba_to_rgb_over_white(rgba);
            let quality = jpeg_quality.clamp(1, 100) as u8;
            JpegEncoder::new_with_quality(&mut out, quality)
                .write_image(&rgb, width, height, ExtendedColorType::Rgb8)
                .context("Failed to encode JPEG screenshot")?;
        }
        "ppm" => {
            let rgb = slate_kernels::codec::flatten_rgba_to_rgb_over_white(rgba);
            PnmEncoder::new(&mut out)
                .with_subtype(PnmSubtype::Pixmap(SampleEncoding::Binary))
                .write_image(&rgb, width, height, ExtendedColorType::Rgb8)
                .context("Failed to encode PPM screenshot")?;
        }
        _ => {
            let (compression, filter) = match png_level {
                0..=2 => (CompressionType::Fast, FilterType::Sub),
                3..=6 => (CompressionType::Default, FilterType::Adaptive),
                _ => (CompressionType::Best, FilterType::Adaptive),
            };
            out = slate_kernels::codec::encode_png_auto(rgba, width, height, compression, filter)
                .context("Failed to encode PNG screenshot")?;
        }
    }
    Ok(out)
}

/// Quotes a value for safe interpolation into a POSIX shell command.
pub(crate) fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', r"'\''"))
}

/// Recovers fractional output scale from physical mode and `zxdg_output_v1` logical size,
/// snapped to the Wayland 1/120th fractional-scale grid.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn infer_fractional_scale(
    mode_w: Option<i32>,
    mode_h: Option<i32>,
    logical_w: Option<i32>,
    logical_h: Option<i32>,
    rotated_90: bool,
    integer_scale: i32,
) -> f64 {
    if let (Some(mut mw), Some(mut mh), Some(lw), Some(lh)) = (mode_w, mode_h, logical_w, logical_h)
        && mw > 0
        && mh > 0
        && lw > 0
        && lh > 0
    {
        if rotated_90 {
            std::mem::swap(&mut mw, &mut mh);
        }
        let avg = ((mw as f64 / lw as f64) + (mh as f64 / lh as f64)) * 0.5;
        let snapped = (avg * 120.0).round() / 120.0;
        if snapped.is_finite() && snapped >= 0.25 {
            return snapped;
        }
    }
    integer_scale.max(1) as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fractional_scale_inference_recovers_exact_scales_and_rotation() {
        assert_eq!(
            infer_fractional_scale(Some(2560), Some(1600), Some(2048), Some(1280), false, 2),
            1.25
        );
        assert_eq!(
            infer_fractional_scale(Some(3840), Some(2160), Some(2560), Some(1440), false, 2),
            1.5
        );
        assert_eq!(
            infer_fractional_scale(Some(3840), Some(2160), Some(1440), Some(2560), true, 2),
            1.5
        );
        assert_eq!(
            infer_fractional_scale(None, None, None, None, false, 2),
            2.0
        );
    }

    #[test]
    fn shell_quote_neutralises_metacharacters_and_round_trips_through_sh() {
        assert_eq!(shell_quote("/tmp/a b/shot.png"), "'/tmp/a b/shot.png'");
        assert_eq!(shell_quote("it's"), r"'it'\''s'");
        assert_eq!(shell_quote("$(rm -rf /)"), "'$(rm -rf /)'");
        assert_eq!(shell_quote("`id`"), "'`id`'");
        assert_eq!(shell_quote("a;b|c&d"), "'a;b|c&d'");

        #[cfg(unix)]
        for original in [
            "/tmp/a b/x.png",
            "/tmp/a'b;$(rm -rf /).png",
            "$HOME",
            "a\nb",
            "a `id` b",
        ] {
            let script = format!("printf %s {}", shell_quote(original));
            let out = Command::new("sh").arg("-c").arg(&script).output().unwrap();
            assert_eq!(String::from_utf8_lossy(&out.stdout), original);
        }
    }
}
