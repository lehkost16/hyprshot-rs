//! Unified ephemeral-stage domain types, catalog aggregator, and local Unix-socket IPC.

use crate::note_store::StickyNoteSummary;
use crate::paths;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum StageItemKind {
    Image,
    Video,
    Note,
    Palette,
    Qr,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StageItem {
    pub id: String,
    pub kind: StageItemKind,
    pub title: String,
    pub subtitle: String,
    pub updated_at: u64,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub path: Option<PathBuf>,
    #[serde(default)]
    pub format_tag: Option<String>,
    #[serde(default)]
    pub preview: Option<String>,
    #[serde(default)]
    pub size_bytes: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StageCatalog {
    items: Vec<StageItem>,
}

impl StageCatalog {
    pub fn from_parts(mut media: Vec<StageItem>, notes: &[StickyNoteSummary]) -> Self {
        media.reserve(notes.len());
        for note in notes {
            let subtitle = note
                .preview
                .lines()
                .map(str::trim)
                .find(|l| !l.is_empty())
                .unwrap_or(note.format_tag)
                .to_string();
            media.push(StageItem {
                id: note.id.clone(),
                kind: StageItemKind::Note,
                title: note.title.clone(),
                subtitle,
                updated_at: note.updated_at,
                pinned: false,
                path: None,
                format_tag: Some(note.format_tag.to_string()),
                preview: Some(note.preview.clone()),
                size_bytes: note.content.len() as u64,
            });
        }
        media.sort_by(|a, b| {
            b.updated_at
                .cmp(&a.updated_at)
                .then_with(|| a.id.cmp(&b.id))
        });
        Self { items: media }
    }

    pub fn from_media_and_workspace(media: Vec<StageItem>) -> Self {
        let notes = crate::note_store::list_sticky_notes();
        Self::from_parts(media, &notes)
    }

    pub fn items(&self) -> &[StageItem] {
        &self.items
    }

    pub fn into_items(self) -> Vec<StageItem> {
        self.items
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn filter(&self, kind: Option<StageItemKind>, query: &str) -> Vec<&StageItem> {
        let q = query.trim().to_lowercase();
        self.items
            .iter()
            .filter(|item| kind.is_none_or(|k| item.kind == k))
            .filter(|item| {
                q.is_empty()
                    || item.title.to_lowercase().contains(&q)
                    || item.subtitle.to_lowercase().contains(&q)
                    || item
                        .preview
                        .as_deref()
                        .is_some_and(|p| p.to_lowercase().contains(&q))
                    || item
                        .format_tag
                        .as_deref()
                        .is_some_and(|t| t.to_lowercase().contains(&q))
            })
            .collect()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum StageIpcCommand {
    Reload,
    Focus,
    Append { text: String },
    ActivateTab { id: String },
    Close,
    PinClipboard,
    FocusHub,
}

pub type NoteIpcCommand = StageIpcCommand;

pub fn stage_socket_path() -> PathBuf {
    paths::runtime_dir().join(paths::STAGE_SOCKET_FILE)
}

pub fn hub_socket_path() -> PathBuf {
    paths::runtime_dir().join(paths::HUB_SOCKET_FILE)
}

pub fn format_relative_age_secs(updated_at: u64) -> String {
    if updated_at == 0 {
        return String::new();
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let diff = now.saturating_sub(updated_at);
    if diff < 60 {
        "刚刚".to_string()
    } else if diff < 3600 {
        format!("{} 分钟前", diff / 60)
    } else if diff < 86_400 {
        format!("{} 小时前", diff / 3600)
    } else {
        format!("{} 天前", diff / 86_400)
    }
}

pub fn stage_note_socket_path() -> PathBuf {
    stage_socket_path()
}

#[cfg(unix)]
pub fn send_stage_ipc(cmd: &StageIpcCommand) -> bool {
    send_stage_ipc_at(&stage_socket_path(), cmd)
}

#[cfg(not(unix))]
pub fn send_stage_ipc(_cmd: &StageIpcCommand) -> bool {
    false
}

pub fn send_note_ipc(cmd: &NoteIpcCommand) -> bool {
    send_stage_ipc(cmd)
}

#[cfg(unix)]
pub fn send_hub_ipc(cmd: &StageIpcCommand) -> bool {
    send_stage_ipc_at(&hub_socket_path(), cmd)
}

#[cfg(not(unix))]
pub fn send_hub_ipc(_cmd: &StageIpcCommand) -> bool {
    false
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StageIpcError {
    AlreadyRunning(PathBuf),
    Connect(String),
    Serialize(String),
    Io(String),
    NoAck,
}

impl std::fmt::Display for StageIpcError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::AlreadyRunning(p) => write!(
                f,
                "IPC socket already owned by active instance: {}",
                p.display()
            ),
            Self::Connect(e) => write!(f, "IPC connect failed: {e}"),
            Self::Serialize(e) => write!(f, "IPC serialize failed: {e}"),
            Self::Io(e) => write!(f, "IPC I/O failed: {e}"),
            Self::NoAck => write!(f, "IPC server did not acknowledge command"),
        }
    }
}

impl std::error::Error for StageIpcError {}

const IPC_READ_WRITE_TIMEOUT_MS: u64 = 2_000;
const IPC_MAX_LINE_BYTES: usize = 256 * 1024;

#[cfg(unix)]
pub fn send_stage_ipc_at_checked(
    path: &std::path::Path,
    cmd: &StageIpcCommand,
) -> Result<(), StageIpcError> {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::os::unix::net::UnixStream;
    use std::time::Duration;

    let mut stream =
        UnixStream::connect(path).map_err(|e| StageIpcError::Connect(e.to_string()))?;
    let timeout = Some(Duration::from_millis(250));
    let _ = stream.set_write_timeout(timeout);
    let _ = stream.set_read_timeout(timeout);
    let mut line =
        serde_json::to_string(cmd).map_err(|e| StageIpcError::Serialize(e.to_string()))?;
    line.push('\n');
    stream
        .write_all(line.as_bytes())
        .and_then(|_| stream.flush())
        .map_err(|e| StageIpcError::Io(e.to_string()))?;
    let mut ack = String::new();
    let limited = stream.take(1024);
    BufReader::new(limited)
        .read_line(&mut ack)
        .map_err(|e| StageIpcError::Io(e.to_string()))?;
    if ack.trim() == "ok" {
        Ok(())
    } else {
        Err(StageIpcError::NoAck)
    }
}

#[cfg(unix)]
pub fn send_stage_ipc_at(path: &std::path::Path, cmd: &StageIpcCommand) -> bool {
    send_stage_ipc_at_checked(path, cmd).is_ok()
}

#[cfg(unix)]
pub struct StageIpcServer {
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    path: PathBuf,
    inode: Option<u64>,
}

#[cfg(unix)]
impl StageIpcServer {
    pub fn start() -> Option<(Self, std::sync::mpsc::Receiver<StageIpcCommand>)> {
        Self::start_at(stage_socket_path())
    }

    pub fn start_hub() -> Option<(Self, std::sync::mpsc::Receiver<StageIpcCommand>)> {
        Self::start_at(hub_socket_path())
    }

    pub fn start_at(path: PathBuf) -> Option<(Self, std::sync::mpsc::Receiver<StageIpcCommand>)> {
        use std::io::{BufRead, BufReader, Read, Write};
        use std::os::unix::fs::MetadataExt;
        use std::os::unix::net::{UnixListener, UnixStream};
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::{Arc, mpsc};
        use std::time::Duration;

        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        // Probe an existing socket before unlinking so we never hijack a live instance.
        if path.exists() {
            match UnixStream::connect(&path) {
                Ok(_) => {
                    eprintln!(
                        "slate ipc: active instance already owns socket {}; refusing to replace",
                        path.display()
                    );
                    return None;
                }
                Err(err)
                    if matches!(
                        err.kind(),
                        std::io::ErrorKind::ConnectionRefused | std::io::ErrorKind::NotFound
                    ) =>
                {
                    let _ = std::fs::remove_file(&path);
                }
                Err(err) => {
                    eprintln!(
                        "slate ipc: cannot probe existing socket {} ({err}); refusing to remove",
                        path.display()
                    );
                    return None;
                }
            }
        }
        let listener = UnixListener::bind(&path).ok()?;
        let inode = std::fs::symlink_metadata(&path).ok().map(|m| m.ino());
        let stop = Arc::new(AtomicBool::new(false));
        let stop_thread = stop.clone();
        let (tx, rx) = mpsc::channel();

        std::thread::Builder::new()
            .name("slate-stage-ipc".into())
            .spawn(move || {
                let io_timeout = Some(Duration::from_millis(IPC_READ_WRITE_TIMEOUT_MS));
                for stream in listener.incoming() {
                    if stop_thread.load(Ordering::Relaxed) {
                        break;
                    }
                    let Ok(mut stream) = stream else {
                        continue;
                    };
                    let _ = stream.set_read_timeout(io_timeout);
                    let _ = stream.set_write_timeout(io_timeout);
                    let reader_stream = match stream.try_clone() {
                        Ok(s) => s,
                        Err(_) => continue,
                    };
                    let mut buf = Vec::new();
                    let read_res =
                        BufReader::new(reader_stream.take((IPC_MAX_LINE_BYTES + 1) as u64))
                            .read_until(b'\n', &mut buf);
                    if read_res.is_err() || buf.len() > IPC_MAX_LINE_BYTES {
                        continue;
                    }
                    let Ok(line) = std::str::from_utf8(&buf) else {
                        continue;
                    };
                    let Ok(cmd) = serde_json::from_str::<StageIpcCommand>(line.trim()) else {
                        continue;
                    };
                    let _ = stream.write_all(b"ok\n");
                    let _ = stream.flush();
                    if tx.send(cmd).is_err() {
                        break;
                    }
                }
            })
            .ok()?;

        Some((Self { stop, path, inode }, rx))
    }
}

#[cfg(unix)]
impl Drop for StageIpcServer {
    fn drop(&mut self) {
        use std::os::unix::fs::MetadataExt;
        use std::os::unix::net::UnixStream;
        use std::sync::atomic::Ordering;
        use std::time::Duration;

        self.stop.store(true, Ordering::Relaxed);
        // Unblock the blocking `accept()` loop cleanly.
        if let Ok(stream) = UnixStream::connect(&self.path) {
            let _ = stream.set_write_timeout(Some(Duration::from_millis(100)));
            let _ = stream.set_read_timeout(Some(Duration::from_millis(100)));
        }
        // Only remove the socket if it still matches the inode this server bound.
        let same_inode = match self.inode {
            Some(expected) => std::fs::symlink_metadata(&self.path)
                .ok()
                .is_some_and(|m| m.ino() == expected),
            None => true,
        };
        if same_inode {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

#[cfg(not(unix))]
pub struct StageIpcServer;

#[cfg(not(unix))]
impl StageIpcServer {
    pub fn start() -> Option<(Self, std::sync::mpsc::Receiver<StageIpcCommand>)> {
        None
    }

    pub fn start_hub() -> Option<(Self, std::sync::mpsc::Receiver<StageIpcCommand>)> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stage_catalog_merges_sorts_and_filters_mixed_items() {
        let media = vec![
            StageItem {
                id: "img-old".into(),
                kind: StageItemKind::Image,
                title: "alpha.png".into(),
                subtitle: "PNG · 10 KB".into(),
                updated_at: 100,
                pinned: false,
                path: Some(PathBuf::from("/tmp/alpha.png")),
                format_tag: Some("PNG".into()),
                preview: None,
                size_bytes: 10240,
            },
            StageItem {
                id: "vid-new".into(),
                kind: StageItemKind::Video,
                title: "demo.mp4".into(),
                subtitle: "MP4 · 2 MB".into(),
                updated_at: 300,
                pinned: false,
                path: Some(PathBuf::from("/tmp/demo.mp4")),
                format_tag: Some("MP4".into()),
                preview: None,
                size_bytes: 2_000_000,
            },
        ];
        let notes = vec![StickyNoteSummary {
            id: "tab-mid".into(),
            title: "Deploy Checklist".into(),
            format_tag: "清",
            preview: "run cargo test\nship release".into(),
            content: "run cargo test\nship release".into(),
            view_as_table: false,
            updated_at: 200,
        }];

        let catalog = StageCatalog::from_parts(media, &notes);
        let ids: Vec<&str> = catalog.items().iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids, vec!["vid-new", "tab-mid", "img-old"]);

        assert_eq!(
            catalog
                .filter(Some(StageItemKind::Note), "")
                .iter()
                .map(|i| i.id.as_str())
                .collect::<Vec<_>>(),
            vec!["tab-mid"]
        );
        assert_eq!(
            catalog
                .filter(None, "cargo test")
                .iter()
                .map(|i| i.id.as_str())
                .collect::<Vec<_>>(),
            vec!["tab-mid"]
        );
        assert_eq!(
            catalog
                .filter(Some(StageItemKind::Image), "alpha")
                .iter()
                .map(|i| i.id.as_str())
                .collect::<Vec<_>>(),
            vec!["img-old"]
        );
        assert!(
            catalog
                .filter(Some(StageItemKind::Video), "alpha")
                .is_empty()
        );
    }

    #[cfg(unix)]
    #[test]
    fn stage_ipc_server_roundtrips_all_commands() {
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("stage.sock");
        let (_server, rx) = StageIpcServer::start_at(sock.clone()).expect("bind socket");

        let commands = [
            StageIpcCommand::Reload,
            StageIpcCommand::Append {
                text: "echo hi".to_string(),
            },
            StageIpcCommand::ActivateTab {
                id: "tab-42".to_string(),
            },
            StageIpcCommand::PinClipboard,
            StageIpcCommand::FocusHub,
            StageIpcCommand::Close,
        ];
        for cmd in commands {
            assert!(send_stage_ipc_at(&sock, &cmd));
            assert_eq!(
                rx.recv_timeout(std::time::Duration::from_secs(1)).unwrap(),
                cmd
            );
        }
    }
}
