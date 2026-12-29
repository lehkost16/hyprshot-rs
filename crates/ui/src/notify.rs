use notify_rust::Notification;
#[cfg(target_os = "linux")]
use std::process::{Command, Stdio};
#[cfg(target_os = "linux")]
use std::time::Duration;

pub fn send(summary: &str, body: impl AsRef<str>, icon: &str, timeout: u32) {
    let _ = Notification::new()
        .appname("Slate")
        .summary(summary)
        .body(body.as_ref())
        .icon(icon)
        .timeout(timeout.min(i32::MAX as u32) as i32)
        .show();
}

pub fn saved(path: &std::path::Path, timeout: u32) {
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("已保存图片");
    send(
        "已存入画廊",
        format!("{name} · 已复制到剪贴板"),
        "document-save",
        timeout,
    );
}

pub fn copied(timeout: u32) {
    send("已复制图片", "已写入剪贴板", "edit-copy", timeout);
}

/// Spawns a detached `slate notify-wait` helper so URL action buttons remain
/// clickable even if the caller exits immediately after showing the toast.
pub fn spawn_url_notification(summary: &str, body: &str, url: &str, timeout_ms: u32) {
    #[cfg(not(target_os = "linux"))]
    {
        let _ = url;
        send(summary, body, "dialog-information", timeout_ms);
    }
    #[cfg(target_os = "linux")]
    {
        let effective_timeout = timeout_ms.max(6000);
        let Ok(exe) = std::env::current_exe() else {
            return;
        };
        if let Ok(mut child) = Command::new(exe)
            .args([
                "notify-wait",
                "--summary",
                summary,
                "--body",
                body,
                "--timeout",
                &effective_timeout.to_string(),
                "--url",
                url,
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            // Reap in a daemon thread so long-lived editor windows never accumulate zombies.
            std::thread::spawn(move || {
                let _ = child.wait();
            });
        }
    }
}

/// Runs inside the isolated detached `slate notify-wait` helper process for URL actions only.
#[cfg(target_os = "linux")]
pub fn wait_url_notification(summary: &str, body: &str, url: &str, timeout_ms: u32) {
    if !crate::qr::is_http_url(url) {
        eprintln!("slate notify: refused to open non-HTTP URL");
        return;
    }
    let effective_timeout = timeout_ms.max(6000);
    let Ok(handle) = Notification::new()
        .appname("Slate")
        .summary(summary)
        .body(body)
        .timeout(effective_timeout.min(i32::MAX as u32) as i32)
        .action("open", "打开链接")
        .show()
    else {
        return;
    };

    // Guard against notification daemons that never emit NotificationClosed.
    let max_wait = Duration::from_millis(u64::from(effective_timeout).saturating_add(120_000));
    std::thread::spawn(move || {
        std::thread::sleep(max_wait);
        std::process::exit(0);
    });

    handle.wait_for_action(|action| {
        if action == "open" && crate::qr::is_http_url(url) {
            let _ = Command::new("xdg-open")
                .arg(url.trim())
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn();
        }
    });
}

/// Spawns a detached `slate notify-wait` helper so clicking the OCR toast
/// opens the full OCR & translation window even after the caller exits.
/// Takes ownership of deleting `ocr_file` if spawning fails or on non-Linux.
pub fn spawn_ocr_notification(
    summary: &str,
    body: &str,
    timeout_ms: u32,
    ocr_file: &std::path::Path,
) {
    #[cfg(not(target_os = "linux"))]
    {
        let _ = std::fs::remove_file(ocr_file);
        send(summary, body, "edit-copy", timeout_ms);
    }
    #[cfg(target_os = "linux")]
    {
        let effective_timeout = timeout_ms.max(8000);
        let Ok(exe) = std::env::current_exe() else {
            let _ = std::fs::remove_file(ocr_file);
            send(summary, body, "edit-copy", timeout_ms);
            return;
        };
        let mut cmd = Command::new(exe);
        cmd.args([
            "notify-wait",
            "--summary",
            summary,
            "--body",
            body,
            "--timeout",
            &effective_timeout.to_string(),
            "--ocr-file",
        ])
        .arg(ocr_file)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            // Detach into its own session so closing the caller never kills the toast watcher.
            unsafe {
                cmd.pre_exec(|| {
                    libc::setsid();
                    Ok(())
                });
            }
        }
        match cmd.spawn() {
            Ok(mut child) => {
                // Reap in a daemon thread so long-lived editor windows never accumulate zombies.
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
            }
            Err(_) => {
                let _ = std::fs::remove_file(ocr_file);
                send(summary, body, "edit-copy", timeout_ms);
            }
        }
    }
}

#[cfg(not(target_os = "linux"))]
pub fn wait_url_notification(summary: &str, body: &str, _url: &str, timeout_ms: u32) {
    send(summary, body, "dialog-information", timeout_ms);
}
