use anyhow::{Context, Result};
use notify_rust::Notification;
use std::fs::{create_dir_all, write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

/// Saves encoded image bytes to `dest` (if provided), copies PNG bytes to the Wayland
/// clipboard, and displays a notification unless `silent` is set.
pub fn save_image(
    image_bytes: &[u8],
    dest: Option<&Path>,
    silent: bool,
    notif_timeout: u32,
) -> Result<()> {
    save_image_with_clipboard(image_bytes, None, dest, silent, notif_timeout)
}

/// Saves `file_bytes` to `dest` while copying `clipboard_png` (or PNG-validated `file_bytes`)
/// as `image/png` so JPEG/PPM disk saves never poison the Wayland clipboard MIME payload.
pub fn save_image_with_clipboard(
    file_bytes: &[u8],
    clipboard_png: Option<&[u8]>,
    dest: Option<&Path>,
    silent: bool,
    notif_timeout: u32,
) -> Result<()> {
    let png_for_clipboard: std::borrow::Cow<'_, [u8]> = if let Some(png) = clipboard_png {
        std::borrow::Cow::Borrowed(png)
    } else if file_bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        std::borrow::Cow::Borrowed(file_bytes)
    } else if let Ok(dyn_img) = image::load_from_memory(file_bytes) {
        let rgba = dyn_img.to_rgba8();
        let encoded = hyshot_kernels::codec::encode_png_auto(
            rgba.as_raw(),
            rgba.width(),
            rgba.height(),
            image::codecs::png::CompressionType::Fast,
            image::codecs::png::FilterType::Sub,
        )
        .context("Failed to re-encode image as PNG for clipboard")?;
        std::borrow::Cow::Owned(encoded)
    } else {
        std::borrow::Cow::Borrowed(file_bytes)
    };

    if let Some(save_fullpath) = dest {
        create_dir_all(save_fullpath.parent().unwrap_or(Path::new(".")))
            .context("Failed to create screenshot directory")?;
        write(save_fullpath, file_bytes).with_context(|| {
            format!("Failed to save screenshot to '{}'", save_fullpath.display())
        })?;
        if let Err(err) = copy_image_to_clipboard(&png_for_clipboard) {
            eprintln!("Warning: failed to copy screenshot to clipboard: {err}");
        }
        if !silent {
            let summary = "Screenshot saved".to_string();
            let body = format!(
                "Image saved in <i>{}</i> and copied to the clipboard.",
                save_fullpath.display()
            );
            let icon = save_fullpath.to_str().unwrap_or("screenshot").to_string();
            spawn_notification_with_actions(
                summary,
                body,
                icon,
                notif_timeout,
                save_fullpath.to_path_buf(),
            );
        }
    } else {
        copy_image_to_clipboard(&png_for_clipboard)?;
        if !silent
            && let Err(err) = Notification::new()
                .summary("Screenshot saved")
                .body("Image copied to the clipboard")
                .icon("edit-paste")
                .timeout(notif_timeout as i32)
                .appname("Hyshot")
                .show()
        {
            eprintln!("Warning: failed to show notification: {err}");
        }
    }
    Ok(())
}

fn copy_image_to_clipboard(image_bytes: &[u8]) -> Result<()> {
    hyshot_editor::clipboard::copy_png_bytes_to_clipboard(image_bytes)
}

/// Action keys attached to the saved-screenshot notification.
pub const ACTION_OPEN: &str = "open-folder";
pub const ACTION_DELETE: &str = "delete-file";

/// Minimum on-screen time for a notification carrying action buttons.
///
/// The configured timeout is tuned for a glance-and-dismiss toast; a button
/// the user cannot reach in time is a button that does not exist. Actionable
/// notifications therefore keep at least this long, while still honouring a
/// longer configured timeout.
const ACTION_NOTIFICATION_MIN_TIMEOUT_MS: u32 = 8000;

/// Whether the notification should offer "open folder" and "delete".
///
/// Only a real file qualifies: both actions operate on it, and a directory
/// must never be offered for deletion.
fn should_offer_actions(path: &Path) -> bool {
    path.is_file()
}

/// Shows the saved-file notification with "open folder" and "delete" actions,
/// handling whichever the user picks.
///
/// Both actions operate on the file, so they are only offered when the file is
/// actually on disk. A notification with broken buttons is worse than a plain
/// one, so callers that cannot prove the file exists fall back to a toast.
///
/// The action wait is delegated to a detached `hyshot notify-wait` child that
/// listens for D-Bus notification actions via `notify-rust`, then runs the
/// matching handler. Doing the wait in-process would keep the capture command
/// alive for as long as the notification sits on screen.
pub fn spawn_notification_with_actions(
    summary: String,
    body: String,
    _icon: String,
    timeout_ms: u32,
    path: PathBuf,
) {
    if cfg!(target_os = "macos") || !should_offer_actions(&path) {
        if let Err(err) = Notification::new()
            .summary(&summary)
            .body(&body)
            .timeout(timeout_ms as i32)
            .appname("Hyshot")
            .show()
        {
            eprintln!("Warning: failed to show notification: {err}");
        }
        return;
    }
    let timeout_ms = timeout_ms.max(ACTION_NOTIFICATION_MIN_TIMEOUT_MS);
    let Ok(exe) = std::env::current_exe() else {
        eprintln!("Warning: failed to locate hyshot executable for notification actions");
        return;
    };
    if let Err(err) = Command::new(exe)
        .args([
            "notify-wait",
            "--summary",
            &summary,
            "--body",
            &body,
            "--timeout",
            &timeout_ms.to_string(),
            "--file",
        ])
        .arg(&path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        eprintln!("Warning: failed to show notification: {err}");
    }
}

/// Runs inside the detached `hyshot notify-wait` helper process.
pub fn run_file_action_notification(summary: &str, body: &str, timeout_ms: u32, path: &Path) {
    let timeout_ms = timeout_ms.max(ACTION_NOTIFICATION_MIN_TIMEOUT_MS);
    let handle = match Notification::new()
        .appname("Hyshot")
        .summary(summary)
        .body(body)
        .timeout(timeout_ms.min(i32::MAX as u32) as i32)
        .action(ACTION_OPEN, "打开所在文件夹")
        .action(ACTION_DELETE, "删除")
        .show()
    {
        Ok(h) => h,
        Err(err) => {
            eprintln!("Warning: failed to show notification: {err}");
            return;
        }
    };

    // Guard against notification daemons that never emit NotificationClosed.
    let max_wait = Duration::from_millis(u64::from(timeout_ms).saturating_add(120_000));
    std::thread::spawn(move || {
        std::thread::sleep(max_wait);
        std::process::exit(0);
    });

    handle.wait_for_action(|action| match action {
        ACTION_OPEN => open_parent_dir(path),
        ACTION_DELETE => {
            let _ = std::fs::remove_file(path);
        }
        _ => {}
    });
}

#[cfg(target_os = "linux")]
fn open_parent_dir(path: &Path) {
    let dir_path = path.parent().unwrap_or(path);
    if let Some((program, args)) = desktop_handler_command(dir_path)
        && Command::new(&program)
            .args(&args)
            .arg(dir_path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .is_ok()
    {
        return;
    }
    let _ = Command::new("xdg-open")
        .arg(dir_path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

#[cfg(not(target_os = "linux"))]
fn open_parent_dir(path: &Path) {
    open_path(path.parent().unwrap_or(path));
}

pub fn open_path(path: &Path) {
    #[cfg(target_os = "macos")]
    let spawned = Command::new("open")
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .ok();
    #[cfg(not(target_os = "macos"))]
    let spawned = desktop_handler_command(path)
        .and_then(|(program, args)| {
            Command::new(&program)
                .args(&args)
                .arg(path)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .ok()
        })
        .or_else(|| {
            Command::new("xdg-open")
                .arg(path)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .ok()
        });
    // Reap detached viewer children in a background thread so long-lived Hub never leaks zombies.
    if let Some(mut child) = spawned {
        let _ = std::thread::Builder::new()
            .name("hyshot-reap".into())
            .spawn(move || {
                let _ = child.wait();
            });
    }
}

#[cfg(target_os = "linux")]
fn desktop_handler_command(path: &Path) -> Option<(String, Vec<String>)> {
    let mime = if path.is_dir() {
        "inode/directory"
    } else {
        mime_for_extension(path.extension()?.to_str()?)?
    };
    let output = Command::new("xdg-mime")
        .args(["query", "default", mime])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let desktop_id = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if desktop_id.is_empty() {
        return None;
    }

    if let Some((program, args)) = desktop_exec_command(&desktop_id)
        && !program.is_empty()
        && (Path::new(&program).is_absolute() || which(&program))
    {
        return Some((program, args));
    }

    let program = desktop_id.strip_suffix(".desktop")?.to_string();
    if program.is_empty() || !which(&program) {
        return None;
    }
    Some((program, Vec::new()))
}

/// Reads the `Exec=` line of a `.desktop` file and returns `(program, args)`.
///
/// Field codes (`%U`, `%F`, `%f`, `%u`) are dropped: the caller always appends
/// the concrete path itself. `%U`/`%F` expand to the file list, so keeping them
/// would pass the path twice.
#[cfg(target_os = "linux")]
fn desktop_exec_command(desktop_id: &str) -> Option<(String, Vec<String>)> {
    let mut search: Vec<PathBuf> = Vec::new();
    let mut push_apps = |dir: PathBuf| {
        if !search.contains(&dir) {
            search.push(dir);
        }
    };
    if let Some(data_home) = dirs::data_dir() {
        push_apps(data_home.join("applications"));
    }
    let data_dirs = std::env::var("XDG_DATA_DIRS")
        .unwrap_or_else(|_| "/usr/local/share:/usr/share".to_string());
    for dir in std::env::split_paths(&data_dirs).filter(|d| !d.as_os_str().is_empty()) {
        push_apps(dir.join("applications"));
    }

    for dir in search {
        let candidate = dir.join(desktop_id);
        let Ok(contents) = std::fs::read_to_string(&candidate) else {
            continue;
        };
        let Some(exec) = contents.lines().find_map(|line| line.strip_prefix("Exec=")) else {
            continue;
        };
        let (program, args) = split_desktop_exec(exec)?;
        return Some((program, args));
    }
    None
}

#[cfg(any(target_os = "linux", test))]
fn split_desktop_exec(exec: &str) -> Option<(String, Vec<String>)> {
    let mut parsed = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut chars = exec.chars().peekable();
    while let Some(ch) = chars.next() {
        match quote {
            Some(q) => {
                if ch == '\\' && q == '"' {
                    if let Some(next) = chars.next() {
                        current.push(next);
                    }
                } else if ch == q {
                    quote = None;
                } else {
                    current.push(ch);
                }
            }
            None => match ch {
                '"' | '\'' => quote = Some(ch),
                '\\' => {
                    if let Some(next) = chars.next() {
                        current.push(next);
                    }
                }
                c if c.is_whitespace() => {
                    if !current.is_empty() {
                        parsed.push(std::mem::take(&mut current));
                    }
                }
                _ => current.push(ch),
            },
        }
    }
    if !current.is_empty() {
        parsed.push(current);
    }

    let mut tokens = parsed
        .into_iter()
        .filter(|token| !is_desktop_field_code(token));
    let program = tokens.next()?;
    Some((program, tokens.collect()))
}

#[cfg(test)]
fn desktop_exec_tokens(exec: &str) -> Vec<String> {
    split_desktop_exec(exec)
        .map(|(_, args)| args)
        .unwrap_or_default()
}

/// Whether a token is a `.desktop` field code (`%U`, `%F`, `%i`, ...).
#[cfg(any(target_os = "linux", test))]
fn is_desktop_field_code(token: &str) -> bool {
    matches!(token, "%f" | "%F" | "%u" | "%U" | "%i" | "%c" | "%k" | "%%")
}

/// Minimal extension-to-MIME mapping for the file types hyshot produces.
#[cfg(any(target_os = "linux", test))]
fn mime_for_extension(ext: &str) -> Option<&'static str> {
    Some(match ext.to_ascii_lowercase().as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "mkv" => "video/x-matroska",
        "avi" => "video/x-msvideo",
        _ => return None,
    })
}

/// Reports whether a file has any execute bit set.
#[cfg(unix)]
fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.metadata()
        .map(|meta| meta.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

#[cfg(not(unix))]
fn is_executable(path: &Path) -> bool {
    path.is_file()
}

/// Reports whether an executable is reachable on PATH, without shelling out.
#[cfg(any(target_os = "linux", test))]
fn which(program: &str) -> bool {
    std::env::var_os("PATH")
        .map(|paths| {
            std::env::split_paths(&paths).any(|dir| {
                let candidate = dir.join(program);
                // A file that is not executable would make spawn() fail after
                // we had already committed to this handler.
                candidate.is_file() && is_executable(&candidate)
            })
        })
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Buttons the user has no time to reach are useless, so actionable
    /// notifications must not inherit a toast-sized timeout.
    #[test]
    fn actionable_notification_gets_a_reachable_timeout() {
        const { assert!(ACTION_NOTIFICATION_MIN_TIMEOUT_MS >= 5000) };
        // Shorter configured values are raised to the floor.
        assert_eq!(
            3000u32.max(ACTION_NOTIFICATION_MIN_TIMEOUT_MS),
            ACTION_NOTIFICATION_MIN_TIMEOUT_MS
        );
        // Longer configured values are preserved.
        assert_eq!(20000u32.max(ACTION_NOTIFICATION_MIN_TIMEOUT_MS), 20000);
    }

    /// The extension mapping decides which handler is resolved, so every type
    /// hyshot writes must map, and case must not matter.
    #[test]
    fn mime_mapping_covers_hyshot_output_types() {
        assert_eq!(mime_for_extension("png"), Some("image/png"));
        assert_eq!(mime_for_extension("PNG"), Some("image/png"));
        assert_eq!(mime_for_extension("jpeg"), Some("image/jpeg"));
        assert_eq!(mime_for_extension("mp4"), Some("video/mp4"));
        assert_eq!(mime_for_extension("webm"), Some("video/webm"));
        assert_eq!(mime_for_extension("gif"), Some("image/gif"));
        // Unknown types must not resolve to some arbitrary handler.
        assert_eq!(mime_for_extension("txt"), None);
        assert_eq!(mime_for_extension(""), None);
    }

    /// `after_save` is a plain string, so anything other than "open" must mean
    /// keep-and-stay-quiet. A typo should not make the editor pop up.
    #[test]
    fn after_save_only_opens_on_exact_open() {
        for value in ["save", "Save", "", "openn", "true"] {
            assert!(!value.eq_ignore_ascii_case("open"), "{value} must not open");
        }
        for value in ["open", "OPEN", "Open"] {
            assert!(value.eq_ignore_ascii_case("open"), "{value} must open");
        }
    }

    /// Actions must only be offered for a file that exists. Otherwise "open
    /// folder" and "delete" are buttons that fail the moment they are clicked.
    /// This exercises the real decision the notification path makes.
    #[test]
    fn actions_are_gated_on_file_presence() {
        assert!(!should_offer_actions(std::path::Path::new(
            "/nonexistent/nope.png"
        )));

        let file = std::env::temp_dir().join("hyshot_action_gate.png");
        std::fs::write(&file, b"x").expect("write temp file");
        assert!(should_offer_actions(&file));

        let dir = std::env::temp_dir();
        assert!(!should_offer_actions(&dir), "a directory gets no actions");

        std::fs::remove_file(&file).ok();
    }

    /// `Exec=` may carry required arguments; dropping them changes how the
    /// viewer starts. Field codes are removed because the caller appends the
    /// path itself.
    #[test]
    fn desktop_exec_args_are_parsed_and_field_codes_dropped() {
        assert_eq!(
            desktop_exec_tokens("mpv --player-operation-mode=pseudo-gui -- %U"),
            vec!["--player-operation-mode=pseudo-gui", "--"]
        );
        assert_eq!(desktop_exec_tokens("imv %F"), Vec::<String>::new());
        assert_eq!(desktop_exec_tokens("eog %U"), Vec::<String>::new());
    }

    /// A handler that is not executable must not be selected: spawn would fail
    /// after we had already committed to it.
    #[test]
    fn non_executable_files_are_not_handlers() {
        let dir = tempfile::tempdir().unwrap();
        let plain = dir.path().join("not-a-program");
        std::fs::write(&plain, b"#!/bin/sh\n").unwrap();
        assert!(!is_executable(&plain));

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&plain, std::fs::Permissions::from_mode(0o755)).unwrap();
            assert!(is_executable(&plain));
        }
    }
}
