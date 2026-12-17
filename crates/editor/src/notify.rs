use notify_rust::Notification;
use std::process::{Command, Stdio};
use std::time::Duration;

pub fn send(summary: &str, body: impl AsRef<str>, icon: &str, timeout: u32) {
    let _ = Notification::new()
        .appname("Hyshot")
        .summary(summary)
        .body(body.as_ref())
        .icon(icon)
        .timeout(timeout.min(i32::MAX as u32) as i32)
        .show();
}

pub fn saved(path: impl std::fmt::Display, timeout: u32) {
    send(
        "Hyshot",
        format!("已成功保存图片至 {}", path),
        "document-save",
        timeout,
    );
}

pub fn copied(timeout: u32) {
    send("Hyshot", "已成功复制到剪贴板", "edit-copy", timeout);
}

/// Spawns a detached `hyshot notify-wait` helper so URL action buttons remain
/// clickable even if the caller exits immediately after showing the toast.
pub fn spawn_url_notification(summary: &str, body: &str, url: &str, timeout_ms: u32) {
    #[cfg(target_os = "macos")]
    {
        let _ = url;
        send(summary, body, "dialog-information", timeout_ms);
        return;
    }
    #[cfg(not(target_os = "macos"))]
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

/// Runs inside the detached `hyshot notify-wait` helper process for URL actions.
pub fn wait_url_notification(summary: &str, body: &str, url: &str, timeout_ms: u32) {
    let effective_timeout = timeout_ms.max(6000);
    let Ok(handle) = Notification::new()
        .appname("Hyshot")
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

    let opener = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    handle.wait_for_action(|action| {
        if action == "open" {
            let _ = Command::new(opener)
                .arg(url)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn();
        }
    });
}
