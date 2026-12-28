use anyhow::{Context, Result, ensure};
use image::{
    RgbaImage,
    codecs::png::{CompressionType, FilterType},
};
use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use wayland_client::{
    Connection, Dispatch, QueueHandle,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{wl_registry, wl_seat},
};
use wayland_protocols::ext::data_control::v1::client::{
    ext_data_control_device_v1, ext_data_control_manager_v1, ext_data_control_offer_v1,
    ext_data_control_source_v1,
};
use wl_clipboard_rs::{copy, paste};

/// Encodes `image` as fast PNG (automatically RGB8 when opaque) and serves it on the
/// Wayland clipboard via a detached `slate clipboard-serve` helper process.
pub fn copy_to_clipboard(image: &RgbaImage) -> Result<()> {
    let png_bytes = slate_kernels::codec::encode_png_auto(
        image.as_raw(),
        image.width(),
        image.height(),
        CompressionType::Fast,
        FilterType::Sub,
    )
    .context("Failed to encode PNG for clipboard")?;
    copy_png_bytes_to_clipboard(&png_bytes)
}

/// Serves pre-encoded PNG bytes on the Wayland clipboard.
pub fn copy_png_bytes_to_clipboard(png_bytes: &[u8]) -> Result<()> {
    copy_bytes_to_clipboard(png_bytes, Some("image/png"))
}

/// Serves raw GIF bytes on the Wayland clipboard so animated GIFs keep all frames.
pub fn copy_gif_bytes_to_clipboard(gif_bytes: &[u8]) -> Result<()> {
    copy_bytes_to_clipboard(gif_bytes, Some("image/gif"))
}

/// Serves UTF-8 text on the Wayland clipboard.
pub fn copy_text_to_clipboard(text: &str) -> Result<()> {
    copy_bytes_to_clipboard(text.as_bytes(), None)
}

/// Serves a file path as `text/uri-list` so file managers and chat apps accept direct file paste.
pub fn copy_file_uri_to_clipboard(path: &Path) -> Result<()> {
    let uri = file_uri(path);
    let payload = format!("{uri}\r\n");
    copy_bytes_to_clipboard(payload.as_bytes(), Some("text/uri-list"))
}

/// Encodes a local path as a percent-encoded `file://` URI.
pub fn file_uri(path: &Path) -> String {
    use std::os::unix::ffi::OsStrExt as _;
    let abs = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let mut uri = String::from("file://");
    for &byte in abs.as_os_str().as_bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~/".contains(&byte) {
            uri.push(byte as char);
        } else {
            uri.push_str(&format!("%{byte:02X}"));
        }
    }
    uri
}

enum ExtReadResult {
    Unsupported,
    Bytes(Vec<u8>),
    EmptyOrTimeout,
}

/// Reads the first available image format from the regular Wayland clipboard.
pub fn read_image_from_clipboard() -> Option<Vec<u8>> {
    const IMAGE_MIMES: &[&str] = &[
        "image/gif",
        "image/png",
        "image/jpeg",
        "image/webp",
        "image/bmp",
    ];
    match try_read_ext_data_control(IMAGE_MIMES) {
        ExtReadResult::Bytes(bytes) => return Some(bytes),
        ExtReadResult::EmptyOrTimeout => return None,
        ExtReadResult::Unsupported => {}
    }
    let offered =
        paste::get_mime_types(paste::ClipboardType::Regular, paste::Seat::Unspecified).ok()?;
    for &mime in IMAGE_MIMES {
        if !offered.contains(mime) {
            continue;
        }
        let Ok((mut reader, _)) = paste::get_contents(
            paste::ClipboardType::Regular,
            paste::Seat::Unspecified,
            paste::MimeType::Specific(mime),
        ) else {
            continue;
        };
        let mut bytes = Vec::new();
        if reader.read_to_end(&mut bytes).is_ok() && !bytes.is_empty() {
            return Some(bytes);
        }
    }
    None
}

/// Reads plain UTF-8 text from the regular Wayland clipboard when non-empty.
pub fn read_text_from_clipboard() -> Option<String> {
    const TEXT_MIMES: &[&str] = &[
        "text/plain;charset=utf-8",
        "UTF8_STRING",
        "text/plain",
        "STRING",
        "TEXT",
    ];
    match try_read_ext_data_control(TEXT_MIMES) {
        ExtReadResult::Bytes(bytes) => {
            return String::from_utf8(bytes)
                .ok()
                .filter(|t| !t.trim().is_empty());
        }
        ExtReadResult::EmptyOrTimeout => return None,
        ExtReadResult::Unsupported => {}
    }
    let Ok((mut reader, _)) = paste::get_contents(
        paste::ClipboardType::Regular,
        paste::Seat::Unspecified,
        paste::MimeType::Text,
    ) else {
        return None;
    };
    let mut text = String::new();
    if reader.read_to_string(&mut text).is_ok() && !text.trim().is_empty() {
        Some(text)
    } else {
        None
    }
}

/// Reads an HTML clipboard payload (`text/html`) when present (e.g. tables copied
/// from browsers, Feishu/Lark, Notion, or Docs).
pub fn read_html_from_clipboard() -> Option<String> {
    const HTML_MIMES: &[&str] = &["text/html", "text/html;charset=utf-8"];
    match try_read_ext_data_control(HTML_MIMES) {
        ExtReadResult::Bytes(bytes) => {
            return String::from_utf8(bytes)
                .ok()
                .filter(|t| !t.trim().is_empty());
        }
        ExtReadResult::EmptyOrTimeout => return None,
        ExtReadResult::Unsupported => {}
    }
    let offered =
        paste::get_mime_types(paste::ClipboardType::Regular, paste::Seat::Unspecified).ok()?;
    for &mime in HTML_MIMES {
        if !offered.contains(mime) {
            continue;
        }
        let Ok((mut reader, _)) = paste::get_contents(
            paste::ClipboardType::Regular,
            paste::Seat::Unspecified,
            paste::MimeType::Specific(mime),
        ) else {
            continue;
        };
        let mut html = String::new();
        if reader.read_to_string(&mut html).is_ok() && !html.trim().is_empty() {
            return Some(html);
        }
    }
    None
}

/// Probes whether the active Wayland compositor supports `ext_data_control_v1` or `zwlr_data_control_v1`.
pub fn is_available() -> bool {
    if ext_data_control_available() {
        return true;
    }
    matches!(
        paste::get_mime_types(paste::ClipboardType::Regular, paste::Seat::Unspecified),
        Ok(_) | Err(paste::Error::ClipboardEmpty) | Err(paste::Error::NoMimeType)
    )
}

fn ext_data_control_available() -> bool {
    let Ok(conn) = Connection::connect_to_env() else {
        return false;
    };
    let Ok((globals, _queue)) = registry_queue_init::<ExtState>(&conn) else {
        return false;
    };
    globals.contents().with_list(|list| {
        list.iter()
            .any(|g| g.interface == "ext_data_control_manager_v1")
    })
}

/// Spawns `slate clipboard-serve` to take ownership of the Wayland clipboard
/// without risking `fork()` inside a multi-threaded GPUI process.
fn copy_bytes_to_clipboard(bytes: &[u8], mime: Option<&str>) -> Result<()> {
    let exe = std::env::current_exe().context("Failed to locate slate executable")?;
    let mut cmd = Command::new(exe);
    cmd.arg("clipboard-serve");
    if let Some(mime) = mime {
        cmd.args(["--mime", mime]);
    }
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .context("Failed to spawn clipboard helper")?;

    let write_res = child
        .stdin
        .take()
        .context("Missing clipboard helper stdin")?
        .write_all(bytes);
    let output = child
        .wait_with_output()
        .context("Failed to wait for clipboard helper")?;
    // Check helper exit status first so real Wayland errors aren't masked by stdin BrokenPipe.
    ensure!(
        output.status.success(),
        "clipboard helper exited with {}: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr).trim()
    );
    write_res.context("Failed to write payload to clipboard helper")?;
    Ok(())
}

/// Runs inside the single-threaded `slate clipboard-serve` fast-path process:
/// prefers standard `ext_data_control_v1`, falling back to `wl-clipboard-rs` (`zwlr_data_control_v1`).
pub fn serve_from_stdin(mime: Option<&str>) -> Result<()> {
    let mut bytes = Vec::new();
    std::io::stdin()
        .read_to_end(&mut bytes)
        .context("Failed to read clipboard payload from stdin")?;

    if try_serve_ext_data_control(&bytes, mime)? {
        return Ok(());
    }

    let mime_type = match mime {
        Some(m) if !m.is_empty() => copy::MimeType::Specific(m.to_string()),
        _ => copy::MimeType::Text,
    };

    let mut opts = copy::Options::new();
    opts.foreground(true);
    let prepared = opts
        .prepare_copy(copy::Source::Bytes(bytes.into()), mime_type)
        .context("Failed to prepare Wayland clipboard selection")?;

    detach_and_serve_wlr(prepared)
}

#[derive(Default)]
struct ExtState {
    entries: Vec<(String, Vec<u8>)>,
    cancelled: bool,
    offers: std::collections::HashMap<wayland_client::backend::ObjectId, Vec<String>>,
    selection: Option<ext_data_control_offer_v1::ExtDataControlOfferV1>,
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for ExtState {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for ExtState {
    fn event(
        _: &mut Self,
        _: &wl_seat::WlSeat,
        _: wl_seat::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ext_data_control_manager_v1::ExtDataControlManagerV1, ()> for ExtState {
    fn event(
        _: &mut Self,
        _: &ext_data_control_manager_v1::ExtDataControlManagerV1,
        _: ext_data_control_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ext_data_control_device_v1::ExtDataControlDeviceV1, ()> for ExtState {
    fn event(
        state: &mut Self,
        _: &ext_data_control_device_v1::ExtDataControlDeviceV1,
        event: ext_data_control_device_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use wayland_client::Proxy as _;
        match event {
            ext_data_control_device_v1::Event::DataOffer { id } => {
                state.offers.entry(id.id()).or_default();
            }
            ext_data_control_device_v1::Event::Selection { id } => {
                if let Some(prev) = state.selection.take() {
                    prev.destroy();
                }
                state.selection = id;
            }
            ext_data_control_device_v1::Event::PrimarySelection { id: Some(offer) } => {
                offer.destroy();
            }
            _ => {}
        }
    }

    wayland_client::event_created_child!(ExtState, ext_data_control_device_v1::ExtDataControlDeviceV1, [
        ext_data_control_device_v1::EVT_DATA_OFFER_OPCODE => (ext_data_control_offer_v1::ExtDataControlOfferV1, ()),
    ]);
}

impl Dispatch<ext_data_control_offer_v1::ExtDataControlOfferV1, ()> for ExtState {
    fn event(
        state: &mut Self,
        offer: &ext_data_control_offer_v1::ExtDataControlOfferV1,
        event: ext_data_control_offer_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use wayland_client::Proxy as _;
        if let ext_data_control_offer_v1::Event::Offer { mime_type } = event {
            state.offers.entry(offer.id()).or_default().push(mime_type);
        }
    }
}

impl Dispatch<ext_data_control_source_v1::ExtDataControlSourceV1, ()> for ExtState {
    fn event(
        state: &mut Self,
        source: &ext_data_control_source_v1::ExtDataControlSourceV1,
        event: ext_data_control_source_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            ext_data_control_source_v1::Event::Send { mime_type, fd } => {
                if let Some((_, data)) = state.entries.iter().find(|(m, _)| m == &mime_type) {
                    // Write asynchronously so a stalled paste target cannot block the clipboard event loop.
                    let payload = data.clone();
                    std::thread::spawn(move || {
                        let _ = std::fs::File::from(fd).write_all(&payload);
                    });
                }
            }
            ext_data_control_source_v1::Event::Cancelled => {
                source.destroy();
                state.cancelled = true;
            }
            _ => {}
        }
    }
}

/// Reads the first matching MIME type from the active `ext_data_control_v1` selection.
fn try_read_ext_data_control(preferred_mimes: &[&str]) -> ExtReadResult {
    use std::os::fd::{AsFd as _, FromRawFd as _};
    use wayland_client::Proxy as _;

    let Ok(conn) = Connection::connect_to_env() else {
        return ExtReadResult::Unsupported;
    };
    let Ok((globals, mut queue)) = registry_queue_init::<ExtState>(&conn) else {
        return ExtReadResult::Unsupported;
    };
    let qh = queue.handle();
    let Ok(manager) =
        globals.bind::<ext_data_control_manager_v1::ExtDataControlManagerV1, _, _>(&qh, 1..=1, ())
    else {
        return ExtReadResult::Unsupported;
    };
    let Ok(seat) = globals.bind::<wl_seat::WlSeat, _, _>(&qh, 1..=1, ()) else {
        return ExtReadResult::Unsupported;
    };
    let device = manager.get_data_device(&seat, &qh, ());

    let mut state = ExtState::default();
    if queue.roundtrip(&mut state).is_err() || queue.roundtrip(&mut state).is_err() {
        return ExtReadResult::EmptyOrTimeout;
    }

    let Some(offer) = state.selection.as_ref() else {
        device.destroy();
        return ExtReadResult::EmptyOrTimeout;
    };
    let Some(offered) = state.offers.get(&offer.id()) else {
        if let Some(offer) = state.selection.take() {
            offer.destroy();
        }
        device.destroy();
        return ExtReadResult::EmptyOrTimeout;
    };
    let Some(chosen) = preferred_mimes
        .iter()
        .find(|&&m| offered.iter().any(|o| o == m))
    else {
        if let Some(offer) = state.selection.take() {
            offer.destroy();
        }
        device.destroy();
        return ExtReadResult::EmptyOrTimeout;
    };

    let mut fds = [0i32; 2];
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        return ExtReadResult::EmptyOrTimeout;
    }
    let mut reader = unsafe { std::fs::File::from_raw_fd(fds[0]) };
    let writer = unsafe { std::fs::File::from_raw_fd(fds[1]) };
    offer.receive((*chosen).to_string(), writer.as_fd());
    drop(writer);
    let _ = conn.flush();

    let mut bytes = Vec::new();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    let mut buf = [0u8; 16384];
    loop {
        let remaining_ms = deadline
            .saturating_duration_since(std::time::Instant::now())
            .as_millis()
            .min(i32::MAX as u128) as i32;
        if remaining_ms <= 0 {
            break;
        }
        let mut pfd = libc::pollfd {
            fd: fds[0],
            events: libc::POLLIN,
            revents: 0,
        };
        let ready = unsafe { libc::poll(&mut pfd, 1, remaining_ms) };
        if ready <= 0 {
            break;
        }
        match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                bytes.extend_from_slice(&buf[..n]);
                if bytes.len() > 64 * 1024 * 1024 {
                    break;
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }

    if let Some(offer) = state.selection.take() {
        offer.destroy();
    }
    device.destroy();
    let _ = conn.flush();
    if bytes.is_empty() {
        ExtReadResult::EmptyOrTimeout
    } else {
        ExtReadResult::Bytes(bytes)
    }
}

fn try_serve_ext_data_control(bytes: &[u8], mime: Option<&str>) -> Result<bool> {
    let Ok(conn) = Connection::connect_to_env() else {
        return Ok(false);
    };
    let Ok((globals, mut queue)) = registry_queue_init::<ExtState>(&conn) else {
        return Ok(false);
    };
    let qh = queue.handle();
    let Ok(manager) =
        globals.bind::<ext_data_control_manager_v1::ExtDataControlManagerV1, _, _>(&qh, 1..=1, ())
    else {
        return Ok(false);
    };
    let Ok(seat) = globals.bind::<wl_seat::WlSeat, _, _>(&qh, 1..=1, ()) else {
        return Ok(false);
    };

    let entries: Vec<(String, Vec<u8>)> = match mime {
        Some("text/uri-list") => {
            let trimmed = String::from_utf8_lossy(bytes).trim().to_string();
            vec![
                ("text/uri-list".to_string(), bytes.to_vec()),
                (
                    "x-special/gnome-copied-files".to_string(),
                    format!("copy\n{trimmed}").into_bytes(),
                ),
            ]
        }
        Some(m) if !m.is_empty() => vec![(m.to_string(), bytes.to_vec())],
        _ => [
            "text/plain;charset=utf-8",
            "text/plain",
            "UTF8_STRING",
            "STRING",
            "TEXT",
        ]
        .into_iter()
        .map(|m| (m.to_string(), bytes.to_vec()))
        .collect(),
    };

    let device = manager.get_data_device(&seat, &qh, ());
    let source = manager.create_data_source(&qh, ());
    for (m, _) in &entries {
        source.offer(m.clone());
    }
    device.set_selection(Some(&source));

    let mut state = ExtState {
        entries,
        ..ExtState::default()
    };
    queue
        .roundtrip(&mut state)
        .context("Failed to commit ext_data_control selection")?;

    #[cfg(unix)]
    {
        detach_process_for_serving()?;
        let _keep = (conn, manager, seat, device, source);
        while !state.cancelled {
            if queue.blocking_dispatch(&mut state).is_err() {
                break;
            }
        }
        unsafe { libc::_exit(0) };
    }
    #[cfg(not(unix))]
    {
        let _keep = (conn, manager, seat, device, source);
        while !state.cancelled && queue.blocking_dispatch(&mut state).is_ok() {}
        Ok(true)
    }
}

#[cfg(unix)]
fn detach_process_for_serving() -> Result<()> {
    // Safe: `clipboard-serve` hits the top-of-main fast-path before spawning any threads.
    let pid = unsafe { libc::fork() };
    if pid < 0 {
        return Err(std::io::Error::last_os_error())
            .context("Failed to fork background clipboard server");
    }
    if pid > 0 {
        // Exit immediately without running Drop so the Wayland socket stays intact in the child.
        unsafe { libc::_exit(0) };
    }
    unsafe {
        libc::setsid();
        let devnull = libc::open(c"/dev/null".as_ptr(), libc::O_RDWR);
        if devnull >= 0 {
            libc::dup2(devnull, libc::STDIN_FILENO);
            libc::dup2(devnull, libc::STDOUT_FILENO);
            libc::dup2(devnull, libc::STDERR_FILENO);
            if devnull > libc::STDERR_FILENO {
                libc::close(devnull);
            }
        }
    }
    Ok(())
}

#[cfg(unix)]
fn detach_and_serve_wlr(prepared: copy::PreparedCopy) -> Result<()> {
    detach_process_for_serving()?;
    let _ = prepared.serve();
    unsafe { libc::_exit(0) };
}

#[cfg(not(unix))]
fn detach_and_serve_wlr(prepared: copy::PreparedCopy) -> Result<()> {
    prepared
        .serve()
        .context("Failed to serve Wayland clipboard selection")
}
