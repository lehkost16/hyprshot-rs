//! Multi-protocol Wayland screen capture:
//! 1. `ext_image_copy_capture_v1` + `ext_output_image_capture_source_v1` (official Wayland standard)
//! 2. `zwlr_screencopy_manager_v1` via `grim-rs` (legacy wlroots compatibility)
//! 3. `org.freedesktop.portal.Screenshot` via D-Bus (GNOME / sandboxed fallback)

use anyhow::{Context, Result, bail};
use image::{RgbaImage, imageops};
use memmap2::MmapMut;
use rayon::prelude::*;
use std::collections::HashMap;
use std::fs::File;
use std::os::fd::{AsFd, FromRawFd};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};
use wayland_client::{
    Connection, Dispatch, QueueHandle, WEnum,
    protocol::{
        wl_buffer::WlBuffer,
        wl_output::{self, WlOutput},
        wl_registry::{self, WlRegistry},
        wl_shm::{self, WlShm},
        wl_shm_pool::WlShmPool,
    },
};
use wayland_protocols::ext::{
    image_capture_source::v1::client::{
        ext_image_capture_source_v1::ExtImageCaptureSourceV1,
        ext_output_image_capture_source_manager_v1::ExtOutputImageCaptureSourceManagerV1,
    },
    image_copy_capture::v1::client::{
        ext_image_copy_capture_frame_v1::{self, ExtImageCopyCaptureFrameV1, FailureReason},
        ext_image_copy_capture_manager_v1::{self, ExtImageCopyCaptureManagerV1},
        ext_image_copy_capture_session_v1::{self, ExtImageCopyCaptureSessionV1},
    },
};
use zbus::{
    MatchRule,
    blocking::{Connection as DbusConnection, MessageIterator, Proxy},
    zvariant::{OwnedObjectPath, OwnedValue, Value},
};

use crate::platform::compositor::MonitorInfo;

/// Captures each requested monitor image using the best available standard Wayland protocol.
pub(crate) fn capture_monitors(monitors: &[MonitorInfo]) -> Result<HashMap<String, RgbaImage>> {
    if monitors.is_empty() {
        bail!("No enabled Wayland monitor found");
    }

    // 1. Official Wayland standard: ext-image-copy-capture-v1
    if let Ok(Some(images)) = capture_via_ext_image_copy(monitors)
        && !images.is_empty()
    {
        return Ok(images);
    }

    // 2. Legacy wlroots protocol: zwlr-screencopy-v1 (via grim-rs)
    if let Ok(images) = capture_via_grim(monitors)
        && !images.is_empty()
    {
        return Ok(images);
    }

    // 3. Freedesktop portal fallback (GNOME / sandboxed environments)
    capture_via_xdg_portal(monitors)
        .context("All Wayland screen capture protocols failed (ext-image-copy-capture, wlr-screencopy, xdg-desktop-portal)")
}

/// Probes the highest-priority capture protocol advertised in the active session.
pub(crate) fn probe_capture_protocol() -> (&'static str, bool) {
    if let Ok((has_ext, has_wlr)) = probe_wayland_capture_globals() {
        if has_ext {
            return ("ext-image-copy-capture", true);
        }
        if has_wlr {
            return ("wlr-screencopy", true);
        }
    }
    if is_portal_available() {
        return ("xdg-desktop-portal", true);
    }
    ("Wayland Capture", false)
}

fn dispatch_until_deadline<T>(
    conn: &Connection,
    queue: &mut wayland_client::EventQueue<T>,
    state: &mut T,
    deadline: std::time::Instant,
) -> Result<bool> {
    use std::os::fd::AsRawFd as _;
    queue.dispatch_pending(state)?;
    conn.flush()?;
    if let Some(guard) = conn.prepare_read() {
        let remaining_ms = deadline
            .saturating_duration_since(std::time::Instant::now())
            .as_millis()
            .min(i32::MAX as u128) as i32;
        if remaining_ms <= 0 {
            return Ok(false);
        }
        let mut pfd = libc::pollfd {
            fd: guard.connection_fd().as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        let ready = unsafe { libc::poll(&mut pfd, 1, remaining_ms) };
        if ready < 0 {
            let err = std::io::Error::last_os_error();
            if err.kind() == std::io::ErrorKind::Interrupted {
                return Ok(true);
            }
            return Err(err.into());
        }
        if ready == 0 {
            return Ok(false);
        }
        let _ = guard.read();
    }
    queue.dispatch_pending(state)?;
    Ok(true)
}

fn probe_wayland_capture_globals() -> Result<(bool, bool)> {
    let conn = Connection::connect_to_env()?;
    let mut queue = conn.new_event_queue();
    let qh = queue.handle();

    struct ProbeState {
        has_ext_source: bool,
        has_ext_capture: bool,
        has_wlr_screencopy: bool,
    }

    impl Dispatch<WlRegistry, ()> for ProbeState {
        fn event(
            state: &mut Self,
            _: &WlRegistry,
            event: wl_registry::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let wl_registry::Event::Global { interface, .. } = event {
                match interface.as_str() {
                    "ext_output_image_capture_source_manager_v1" => state.has_ext_source = true,
                    "ext_image_copy_capture_manager_v1" => state.has_ext_capture = true,
                    "zwlr_screencopy_manager_v1" => state.has_wlr_screencopy = true,
                    _ => {}
                }
            }
        }
    }

    let mut state = ProbeState {
        has_ext_source: false,
        has_ext_capture: false,
        has_wlr_screencopy: false,
    };
    let _registry = conn.display().get_registry(&qh, ());
    queue.roundtrip(&mut state)?;
    Ok((
        state.has_ext_source && state.has_ext_capture,
        state.has_wlr_screencopy,
    ))
}

fn is_portal_available() -> bool {
    let Ok(conn) = DbusConnection::session() else {
        return false;
    };
    Proxy::new(
        &conn,
        "org.freedesktop.DBus",
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
    )
    .ok()
    .and_then(|p| {
        p.call::<_, _, bool>("NameHasOwner", &("org.freedesktop.portal.Desktop",))
            .ok()
    })
    .unwrap_or(false)
}

fn capture_via_grim(monitors: &[MonitorInfo]) -> Result<HashMap<String, RgbaImage>> {
    let mut grim = grim_rs::Grim::new().context("Failed to connect to Wayland screencopy")?;
    let mut images = HashMap::with_capacity(monitors.len());
    for monitor in monitors {
        let captured = match grim.capture_output(&monitor.name) {
            Ok(c) => c,
            Err(_) if monitors.len() > 1 => continue,
            Err(err) => {
                return Err(err)
                    .with_context(|| format!("Failed to capture output '{}'", monitor.name));
            }
        };
        let w = captured.width();
        let h = captured.height();
        let img = RgbaImage::from_raw(w, h, captured.into_data())
            .context("Captured output buffer size mismatch")?;
        images.insert(monitor.name.clone(), img);
    }
    Ok(images)
}

fn capture_via_ext_image_copy(
    monitors: &[MonitorInfo],
) -> Result<Option<HashMap<String, RgbaImage>>> {
    let conn = Connection::connect_to_env().context("Failed to connect to Wayland")?;
    let mut queue = conn.new_event_queue();
    let qh = queue.handle();

    struct OutputSlot {
        output: WlOutput,
        name: Option<String>,
    }

    struct ExtState {
        shm: Option<WlShm>,
        source_mgr: Option<ExtOutputImageCaptureSourceManagerV1>,
        capture_mgr: Option<ExtImageCopyCaptureManagerV1>,
        outputs: Vec<OutputSlot>,
        // Active session constraints
        buffer_size: Option<(u32, u32)>,
        shm_formats: Vec<wl_shm::Format>,
        session_done: bool,
        session_stopped: bool,
        // Active frame result
        frame_transform: wl_output::Transform,
        frame_ready: bool,
        frame_failed: Option<FailureReason>,
    }

    impl ExtState {
        fn reset_session(&mut self) {
            self.buffer_size = None;
            self.shm_formats.clear();
            self.session_done = false;
            self.session_stopped = false;
            self.reset_frame();
        }

        fn reset_frame(&mut self) {
            self.frame_transform = wl_output::Transform::Normal;
            self.frame_ready = false;
            self.frame_failed = None;
        }
    }

    impl Dispatch<WlRegistry, ()> for ExtState {
        fn event(
            state: &mut Self,
            registry: &WlRegistry,
            event: wl_registry::Event,
            _: &(),
            _: &Connection,
            qh: &QueueHandle<Self>,
        ) {
            if let wl_registry::Event::Global {
                name,
                interface,
                version,
            } = event
            {
                match interface.as_str() {
                    "wl_shm" => {
                        state.shm = Some(registry.bind(name, version.min(1), qh, ()));
                    }
                    "ext_output_image_capture_source_manager_v1" => {
                        state.source_mgr = Some(registry.bind(name, version.min(1), qh, ()));
                    }
                    "ext_image_copy_capture_manager_v1" => {
                        state.capture_mgr = Some(registry.bind(name, version.min(1), qh, ()));
                    }
                    "wl_output" => {
                        let idx = state.outputs.len();
                        let output = registry.bind(name, version.min(4), qh, idx);
                        state.outputs.push(OutputSlot { output, name: None });
                    }
                    _ => {}
                }
            }
        }
    }

    impl Dispatch<WlOutput, usize> for ExtState {
        fn event(
            state: &mut Self,
            _: &WlOutput,
            event: wl_output::Event,
            idx: &usize,
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let wl_output::Event::Name { name } = event
                && let Some(slot) = state.outputs.get_mut(*idx)
            {
                slot.name = Some(name);
            }
        }
    }

    impl Dispatch<ExtImageCopyCaptureSessionV1, ()> for ExtState {
        fn event(
            state: &mut Self,
            _: &ExtImageCopyCaptureSessionV1,
            event: ext_image_copy_capture_session_v1::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            match event {
                ext_image_copy_capture_session_v1::Event::BufferSize { width, height } => {
                    state.buffer_size = Some((width, height));
                }
                ext_image_copy_capture_session_v1::Event::ShmFormat {
                    format: WEnum::Value(fmt),
                } => {
                    state.shm_formats.push(fmt);
                }
                ext_image_copy_capture_session_v1::Event::Done => {
                    state.session_done = true;
                }
                ext_image_copy_capture_session_v1::Event::Stopped => {
                    state.session_stopped = true;
                }
                _ => {}
            }
        }
    }

    impl Dispatch<ExtImageCopyCaptureFrameV1, ()> for ExtState {
        fn event(
            state: &mut Self,
            _: &ExtImageCopyCaptureFrameV1,
            event: ext_image_copy_capture_frame_v1::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            match event {
                ext_image_copy_capture_frame_v1::Event::Transform {
                    transform: WEnum::Value(transform),
                } => {
                    state.frame_transform = transform;
                }
                ext_image_copy_capture_frame_v1::Event::Ready => {
                    state.frame_ready = true;
                }
                ext_image_copy_capture_frame_v1::Event::Failed { reason } => {
                    state.frame_failed = Some(match reason {
                        WEnum::Value(r) => r,
                        WEnum::Unknown(_) => FailureReason::Unknown,
                    });
                }
                _ => {}
            }
        }
    }

    wayland_client::delegate_noop!(ExtState: ignore WlShm);
    wayland_client::delegate_noop!(ExtState: ignore WlShmPool);
    wayland_client::delegate_noop!(ExtState: ignore WlBuffer);
    wayland_client::delegate_noop!(ExtState: ignore ExtOutputImageCaptureSourceManagerV1);
    wayland_client::delegate_noop!(ExtState: ignore ExtImageCopyCaptureManagerV1);
    wayland_client::delegate_noop!(ExtState: ignore ExtImageCaptureSourceV1);

    let mut state = ExtState {
        shm: None,
        source_mgr: None,
        capture_mgr: None,
        outputs: Vec::new(),
        buffer_size: None,
        shm_formats: Vec::new(),
        session_done: false,
        session_stopped: false,
        frame_transform: wl_output::Transform::Normal,
        frame_ready: false,
        frame_failed: None,
    };

    let _registry = conn.display().get_registry(&qh, ());
    queue.roundtrip(&mut state)?;

    let (Some(shm), Some(source_mgr), Some(capture_mgr)) = (
        state.shm.clone(),
        state.source_mgr.clone(),
        state.capture_mgr.clone(),
    ) else {
        return Ok(None);
    };

    // Second roundtrip populates wl_output names.
    queue.roundtrip(&mut state)?;

    let mut images = HashMap::with_capacity(monitors.len());

    for monitor in monitors {
        let Some(output) = state
            .outputs
            .iter()
            .find(|o| o.name.as_deref() == Some(monitor.name.as_str()))
            .map(|o| o.output.clone())
        else {
            continue;
        };

        state.reset_session();
        let source = source_mgr.create_source(&output, &qh, ());
        let session = capture_mgr.create_session(
            &source,
            ext_image_copy_capture_manager_v1::Options::empty(),
            &qh,
            (),
        );

        // Timeout prevents indefinite hang on static/DPMS-off outputs where compositors defer frames.
        let session_deadline = std::time::Instant::now() + std::time::Duration::from_millis(1200);
        while !state.session_done && !state.session_stopped {
            if !dispatch_until_deadline(&conn, &mut queue, &mut state, session_deadline)? {
                state.session_stopped = true;
                break;
            }
        }

        let mut captured_img: Option<RgbaImage> = None;
        for _attempt in 0..2 {
            if state.session_stopped {
                break;
            }
            let Some((width, height)) = state.buffer_size.filter(|&(w, h)| w > 0 && h > 0) else {
                break;
            };
            let Some(format) = choose_shm_format(&state.shm_formats) else {
                session.destroy();
                source.destroy();
                let _ = queue.flush();
                return Ok(None);
            };

            let stride = width.checked_mul(4).context("Capture stride overflow")?;
            let byte_len = (stride as usize)
                .checked_mul(height as usize)
                .context("Capture buffer size overflow")?;
            let shm_file = create_shm_file(byte_len)?;
            let mmap = unsafe { MmapMut::map_mut(&shm_file)? };

            let pool = shm.create_pool(shm_file.as_fd(), byte_len as i32, &qh, ());
            let buffer = pool.create_buffer(
                0,
                width as i32,
                height as i32,
                stride as i32,
                format,
                &qh,
                (),
            );

            state.reset_frame();
            let frame = session.create_frame(&qh, ());
            frame.attach_buffer(&buffer);
            frame.damage_buffer(0, 0, width as i32, height as i32);
            frame.capture();

            let frame_deadline = std::time::Instant::now() + std::time::Duration::from_millis(1500);
            while !state.frame_ready && state.frame_failed.is_none() && !state.session_stopped {
                if !dispatch_until_deadline(&conn, &mut queue, &mut state, frame_deadline)? {
                    state.session_stopped = true;
                    break;
                }
            }

            frame.destroy();
            buffer.destroy();
            pool.destroy();

            if state.frame_ready {
                let rgba = shm_bytes_to_rgba(&mmap, format)?;
                let (out_rgba, out_w, out_h) =
                    if state.frame_transform == wl_output::Transform::Normal {
                        (rgba, width, height)
                    } else {
                        grim_rs::apply_image_transform(
                            &rgba,
                            width,
                            height,
                            grim_rs::OutputTransform::from(state.frame_transform),
                        )
                    };
                captured_img = Some(
                    RgbaImage::from_raw(out_w, out_h, out_rgba)
                        .context("ext-image-copy-capture buffer size mismatch")?,
                );
                break;
            }

            if state.frame_failed == Some(FailureReason::BufferConstraints) {
                state.session_done = false;
                state.shm_formats.clear();
                let retry_deadline =
                    std::time::Instant::now() + std::time::Duration::from_millis(1000);
                while !state.session_done && !state.session_stopped {
                    if !dispatch_until_deadline(&conn, &mut queue, &mut state, retry_deadline)? {
                        state.session_stopped = true;
                        break;
                    }
                }
                continue;
            }
            break;
        }

        session.destroy();
        source.destroy();

        if let Some(img) = captured_img {
            images.insert(monitor.name.clone(), img);
        } else if monitors.len() == 1 {
            return Ok(None);
        }
    }

    source_mgr.destroy();
    capture_mgr.destroy();
    let _ = queue.flush();

    if images.is_empty() {
        Ok(None)
    } else {
        Ok(Some(images))
    }
}

pub(crate) fn choose_shm_format(formats: &[wl_shm::Format]) -> Option<wl_shm::Format> {
    const PREFERRED: &[wl_shm::Format] = &[
        wl_shm::Format::Abgr8888,
        wl_shm::Format::Xbgr8888,
        wl_shm::Format::Argb8888,
        wl_shm::Format::Xrgb8888,
        wl_shm::Format::Bgra8888,
        wl_shm::Format::Bgrx8888,
        wl_shm::Format::Rgba8888,
        wl_shm::Format::Rgbx8888,
        wl_shm::Format::Abgr2101010,
        wl_shm::Format::Xbgr2101010,
        wl_shm::Format::Argb2101010,
        wl_shm::Format::Xrgb2101010,
    ];
    PREFERRED.iter().copied().find(|fmt| formats.contains(fmt))
}

pub(crate) fn create_shm_file(byte_len: usize) -> Result<File> {
    #[cfg(target_os = "linux")]
    {
        let fd = unsafe { libc::memfd_create(c"slate-capture".as_ptr(), libc::MFD_CLOEXEC) };
        if fd >= 0 {
            let file = unsafe { File::from_raw_fd(fd) };
            file.set_len(byte_len as u64)?;
            return Ok(file);
        }
    }
    let file = tempfile::tempfile().context("Failed to allocate SHM capture file")?;
    file.set_len(byte_len as u64)?;
    Ok(file)
}

pub(crate) fn convert_shm_chunk(raw: &[u8], out: &mut [u8], format: wl_shm::Format) {
    match format {
        wl_shm::Format::Abgr8888 => {
            out.copy_from_slice(raw);
        }
        wl_shm::Format::Xbgr8888 => {
            out.copy_from_slice(raw);
            for px in out.as_chunks_mut::<4>().0 {
                px[3] = 255;
            }
        }
        wl_shm::Format::Argb8888 => {
            for (src, dst) in raw
                .as_chunks::<4>()
                .0
                .iter()
                .zip(out.as_chunks_mut::<4>().0.iter_mut())
            {
                dst[0] = src[2];
                dst[1] = src[1];
                dst[2] = src[0];
                dst[3] = src[3];
            }
        }
        wl_shm::Format::Xrgb8888 => {
            for (src, dst) in raw
                .as_chunks::<4>()
                .0
                .iter()
                .zip(out.as_chunks_mut::<4>().0.iter_mut())
            {
                dst[0] = src[2];
                dst[1] = src[1];
                dst[2] = src[0];
                dst[3] = 255;
            }
        }
        wl_shm::Format::Bgra8888 => {
            for (src, dst) in raw
                .as_chunks::<4>()
                .0
                .iter()
                .zip(out.as_chunks_mut::<4>().0.iter_mut())
            {
                dst[0] = src[1];
                dst[1] = src[2];
                dst[2] = src[3];
                dst[3] = src[0];
            }
        }
        wl_shm::Format::Bgrx8888 => {
            for (src, dst) in raw
                .as_chunks::<4>()
                .0
                .iter()
                .zip(out.as_chunks_mut::<4>().0.iter_mut())
            {
                dst[0] = src[1];
                dst[1] = src[2];
                dst[2] = src[3];
                dst[3] = 255;
            }
        }
        wl_shm::Format::Rgba8888 => {
            for (src, dst) in raw
                .as_chunks::<4>()
                .0
                .iter()
                .zip(out.as_chunks_mut::<4>().0.iter_mut())
            {
                dst[0] = src[3];
                dst[1] = src[2];
                dst[2] = src[1];
                dst[3] = src[0];
            }
        }
        wl_shm::Format::Rgbx8888 => {
            for (src, dst) in raw
                .as_chunks::<4>()
                .0
                .iter()
                .zip(out.as_chunks_mut::<4>().0.iter_mut())
            {
                dst[0] = src[3];
                dst[1] = src[2];
                dst[2] = src[1];
                dst[3] = 255;
            }
        }
        wl_shm::Format::Argb2101010 | wl_shm::Format::Xrgb2101010 => {
            let opaque = format == wl_shm::Format::Xrgb2101010;
            for (src, dst) in raw
                .as_chunks::<4>()
                .0
                .iter()
                .zip(out.as_chunks_mut::<4>().0.iter_mut())
            {
                let v = u32::from_le_bytes(*src);
                dst[0] = ((((v >> 20) & 0x3ff) * 255 + 511) / 1023) as u8;
                dst[1] = ((((v >> 10) & 0x3ff) * 255 + 511) / 1023) as u8;
                dst[2] = (((v & 0x3ff) * 255 + 511) / 1023) as u8;
                dst[3] = if opaque {
                    255
                } else {
                    (((v >> 30) & 0x3) * 85) as u8
                };
            }
        }
        wl_shm::Format::Abgr2101010 | wl_shm::Format::Xbgr2101010 => {
            let opaque = format == wl_shm::Format::Xbgr2101010;
            for (src, dst) in raw
                .as_chunks::<4>()
                .0
                .iter()
                .zip(out.as_chunks_mut::<4>().0.iter_mut())
            {
                let v = u32::from_le_bytes(*src);
                dst[0] = (((v & 0x3ff) * 255 + 511) / 1023) as u8;
                dst[1] = ((((v >> 10) & 0x3ff) * 255 + 511) / 1023) as u8;
                dst[2] = ((((v >> 20) & 0x3ff) * 255 + 511) / 1023) as u8;
                dst[3] = if opaque {
                    255
                } else {
                    (((v >> 30) & 0x3) * 85) as u8
                };
            }
        }
        _ => unreachable!(),
    }
}

pub(crate) fn shm_bytes_to_rgba(raw: &[u8], format: wl_shm::Format) -> Result<Vec<u8>> {
    if !raw.len().is_multiple_of(4) {
        bail!("Unexpected SHM buffer length: {}", raw.len());
    }
    match format {
        wl_shm::Format::Abgr8888
        | wl_shm::Format::Xbgr8888
        | wl_shm::Format::Argb8888
        | wl_shm::Format::Xrgb8888
        | wl_shm::Format::Bgra8888
        | wl_shm::Format::Bgrx8888
        | wl_shm::Format::Rgba8888
        | wl_shm::Format::Rgbx8888
        | wl_shm::Format::Argb2101010
        | wl_shm::Format::Xrgb2101010
        | wl_shm::Format::Abgr2101010
        | wl_shm::Format::Xbgr2101010 => {}
        other => bail!("Unsupported SHM capture format: {other:?}"),
    }

    let mut out = vec![0u8; raw.len()];
    if format == wl_shm::Format::Abgr8888 {
        out.copy_from_slice(raw);
        return Ok(out);
    }

    if raw.len() >= 65_536 {
        raw.par_chunks(16_384)
            .zip(out.par_chunks_mut(16_384))
            .for_each(|(src, dst)| convert_shm_chunk(src, dst, format));
    } else {
        convert_shm_chunk(raw, &mut out, format);
    }
    Ok(out)
}

fn capture_via_xdg_portal(monitors: &[MonitorInfo]) -> Result<HashMap<String, RgbaImage>> {
    let conn = DbusConnection::session().context("Failed to connect to session D-Bus")?;
    let unique = conn
        .unique_name()
        .context("Session D-Bus connection has no unique name")?
        .as_str()
        .trim_start_matches(':')
        .replace('.', "_");
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let token = format!("slate_{}_{stamp}", std::process::id());
    let request_path = format!("/org/freedesktop/portal/desktop/request/{unique}/{token}");

    let rule = MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .interface("org.freedesktop.portal.Request")?
        .member("Response")?
        .path(request_path.as_str())?
        .build();
    let mut stream = MessageIterator::for_match_rule(rule, &conn, Some(4))?;

    let proxy = Proxy::new(
        &conn,
        "org.freedesktop.portal.Desktop",
        "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.Screenshot",
    )?;
    let mut options: HashMap<&str, Value<'_>> = HashMap::new();
    options.insert("handle_token", Value::from(token.as_str()));
    options.insert("interactive", Value::from(false));
    let _handle: OwnedObjectPath = proxy.call("Screenshot", &("", options))?;

    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(stream.next().transpose());
    });
    let msg = rx
        .recv_timeout(std::time::Duration::from_secs(15))
        .map_err(|_| {
            anyhow::anyhow!("Timed out waiting for xdg-desktop-portal screenshot response")
        })??
        .context("D-Bus closed while waiting for xdg-desktop-portal screenshot response")?;
    let (response_code, results): (u32, HashMap<String, OwnedValue>) = msg.body().deserialize()?;
    if response_code != 0 {
        bail!("xdg-desktop-portal screenshot cancelled or denied (code {response_code})");
    }
    let uri: String = results
        .get("uri")
        .context("Portal screenshot response missing 'uri'")?
        .try_clone()?
        .try_into()?;
    let path = decode_file_uri(&uri).context("Portal returned non-file screenshot URI")?;
    let desktop = image::open(&path)
        .with_context(|| format!("Failed to open portal screenshot '{}'", path.display()))?
        .to_rgba8();

    Ok(slice_desktop_image_for_monitors(&desktop, monitors))
}

fn decode_file_uri(uri: &str) -> Option<PathBuf> {
    let raw = uri.strip_prefix("file://")?;
    let raw = raw.strip_prefix("localhost").unwrap_or(raw);
    let bytes = raw.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3])
            && let Ok(val) = u8::from_str_radix(hex, 16)
        {
            decoded.push(val);
            i += 3;
            continue;
        }
        decoded.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(decoded).ok().map(PathBuf::from)
}

fn slice_desktop_image_for_monitors(
    desktop: &RgbaImage,
    monitors: &[MonitorInfo],
) -> HashMap<String, RgbaImage> {
    let mut out = HashMap::with_capacity(monitors.len());
    if monitors.len() == 1 {
        out.insert(monitors[0].name.clone(), desktop.clone());
        return out;
    }
    let min_x = monitors.iter().map(|m| m.x).min().unwrap_or(0);
    let min_y = monitors.iter().map(|m| m.y).min().unwrap_or(0);
    let max_x = monitors.iter().map(|m| m.x + m.width).max().unwrap_or(1);
    let max_y = monitors.iter().map(|m| m.y + m.height).max().unwrap_or(1);
    let total_w = (max_x - min_x).max(1) as f64;
    let total_h = (max_y - min_y).max(1) as f64;
    let img_w = desktop.width() as f64;
    let img_h = desktop.height() as f64;

    for m in monitors {
        let x0 = (((m.x - min_x) as f64 / total_w) * img_w)
            .round()
            .clamp(0.0, img_w - 1.0) as u32;
        let y0 = (((m.y - min_y) as f64 / total_h) * img_h)
            .round()
            .clamp(0.0, img_h - 1.0) as u32;
        let x1 = (((m.x + m.width - min_x) as f64 / total_w) * img_w)
            .round()
            .clamp((x0 + 1) as f64, img_w) as u32;
        let y1 = (((m.y + m.height - min_y) as f64 / total_h) * img_h)
            .round()
            .clamp((y0 + 1) as f64, img_h) as u32;
        let cropped = imageops::crop_imm(desktop, x0, y0, x1 - x0, y1 - y0).to_image();
        out.insert(m.name.clone(), cropped);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shm_format_conversion_handles_8bit_and_10bit_layouts() {
        // Xrgb8888: [B, G, R, X] -> [R, G, B, 255]
        assert_eq!(
            shm_bytes_to_rgba(&[10, 20, 30, 0], wl_shm::Format::Xrgb8888).unwrap(),
            vec![30, 20, 10, 255]
        );
        // Abgr8888: [R, G, B, A] -> [R, G, B, A]
        assert_eq!(
            shm_bytes_to_rgba(&[11, 22, 33, 128], wl_shm::Format::Abgr8888).unwrap(),
            vec![11, 22, 33, 128]
        );
        // Bgra8888: [A, R, G, B] -> [R, G, B, A]
        assert_eq!(
            shm_bytes_to_rgba(&[200, 10, 20, 30], wl_shm::Format::Bgra8888).unwrap(),
            vec![10, 20, 30, 200]
        );
        // Xrgb2101010: R=1023, G=0, B=512 -> [255, 0, 128, 255]
        let v_xrgb10: u32 = (0x3ff << 20) | 512;
        assert_eq!(
            shm_bytes_to_rgba(&v_xrgb10.to_le_bytes(), wl_shm::Format::Xrgb2101010).unwrap(),
            vec![255, 0, 128, 255]
        );
        // Xbgr2101010: B=1023, G=512, R=0 -> [0, 128, 255, 255]
        let v_xbgr10: u32 = (0x3ff << 20) | (512 << 10);
        assert_eq!(
            shm_bytes_to_rgba(&v_xbgr10.to_le_bytes(), wl_shm::Format::Xbgr2101010).unwrap(),
            vec![0, 128, 255, 255]
        );
    }

    #[test]
    fn decode_file_uri_handles_percent_encoding_and_rejects_other_schemes() {
        assert_eq!(
            decode_file_uri("file:///tmp/my%20shot%20%E6%88%AA%E5%9B%BE.png"),
            Some(PathBuf::from("/tmp/my shot 截图.png"))
        );
        assert_eq!(decode_file_uri("https://example.com/a.png"), None);
    }

    #[test]
    fn slice_desktop_image_maps_negative_origin_dual_monitors() {
        // Desktop bounding box: x in [-256, 2304] (w=2560), y in [-1440, 1280] (h=2720)
        // Use 1:10 scaled test canvas (256x272) for fast verification.
        let desktop = RgbaImage::from_fn(256, 272, |x, y| {
            if y < 144 {
                image::Rgba([255, 0, 0, 255])
            } else if x >= 26 {
                image::Rgba([0, 255, 0, 255])
            } else {
                image::Rgba([0, 0, 0, 255])
            }
        });
        let monitors = vec![
            MonitorInfo {
                name: "DP-2".into(),
                scale: 1.5,
                x: -256,
                y: -1440,
                width: 2560,
                height: 1440,
            },
            MonitorInfo {
                name: "eDP-1".into(),
                scale: 1.25,
                x: 0,
                y: 0,
                width: 2048,
                height: 1280,
            },
        ];
        let sliced = slice_desktop_image_for_monitors(&desktop, &monitors);
        assert_eq!(sliced["DP-2"].dimensions(), (256, 144));
        assert_eq!(
            *sliced["DP-2"].get_pixel(10, 10),
            image::Rgba([255, 0, 0, 255])
        );
        assert_eq!(sliced["eDP-1"].dimensions(), (204, 128));
        assert_eq!(
            *sliced["eDP-1"].get_pixel(10, 10),
            image::Rgba([0, 255, 0, 255])
        );
    }

    #[test]
    #[ignore = "requires a live Wayland compositor"]
    fn live_wayland_capture_and_scaling_smoke_check() {
        let monitors = crate::platform::utils::wayland_query_monitors().unwrap();
        assert!(
            !monitors.is_empty(),
            "expected at least one Wayland monitor"
        );
        println!("wayland_query_monitors: {monitors:?}");
        println!("probe_capture_protocol: {:?}", probe_capture_protocol());

        let ext = capture_via_ext_image_copy(&monitors)
            .unwrap()
            .expect("ext-image-copy-capture should be active");
        let grim = capture_via_grim(&monitors).unwrap();
        for m in &monitors {
            let e = &ext[&m.name];
            let g = &grim[&m.name];
            println!(
                "output {}: ext={:?} grim={:?} sample_ext={:?} sample_grim={:?}",
                m.name,
                e.dimensions(),
                g.dimensions(),
                e.get_pixel(e.width() / 2, e.height() / 2),
                g.get_pixel(g.width() / 2, g.height() / 2),
            );
            assert_eq!(e.dimensions(), g.dimensions());
            assert_eq!(e.get_pixel(e.width() / 2, e.height() / 2)[3], 255);
        }
    }
}
