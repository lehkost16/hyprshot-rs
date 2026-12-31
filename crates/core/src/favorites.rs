//! Persistent Vault favorites (protected from auto-cleanup) and expired-media cleanup.

use crate::paths;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct VaultFavorites {
    pub media: BTreeSet<String>,
    pub notes: BTreeSet<String>,
}

impl VaultFavorites {
    pub fn media_key(path: &Path) -> String {
        path.to_string_lossy().into_owned()
    }

    pub fn is_media_favorited(&self, path: &Path) -> bool {
        let key = Self::media_key(path);
        if self.media.contains(&key) {
            return true;
        }
        path.canonicalize()
            .ok()
            .is_some_and(|canon| self.media.contains(&Self::media_key(&canon)))
    }

    pub fn is_note_favorited(&self, id: &str) -> bool {
        self.notes.contains(id)
    }

    pub fn toggle_media(&mut self, path: &Path) -> bool {
        let key = Self::media_key(path);
        if self.media.remove(&key) {
            if let Ok(canon) = path.canonicalize() {
                self.media.remove(&Self::media_key(&canon));
            }
            false
        } else {
            self.media.insert(key);
            true
        }
    }

    pub fn toggle_note(&mut self, id: &str) -> bool {
        if self.notes.remove(id) {
            false
        } else {
            self.notes.insert(id.to_string());
            true
        }
    }

    pub fn remove_media(&mut self, path: &Path) -> bool {
        let mut removed = self.media.remove(&Self::media_key(path));
        if let Ok(canon) = path.canonicalize() {
            removed |= self.media.remove(&Self::media_key(&canon));
        }
        removed
    }

    pub fn remove_note(&mut self, id: &str) -> bool {
        self.notes.remove(id)
    }
}

pub fn favorites_path() -> Option<PathBuf> {
    paths::data_dir().map(|dir| dir.join(paths::FAVORITES_FILE))
}

pub fn load_favorites() -> VaultFavorites {
    let Some(path) = favorites_path() else {
        return VaultFavorites::default();
    };
    load_favorites_at(&path)
}

pub fn load_favorites_at(path: &Path) -> VaultFavorites {
    let raw = match fs::read_to_string(path) {
        Ok(raw) => raw,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return VaultFavorites::default();
        }
        Err(err) => {
            eprintln!("slate favorites: failed to read {}: {err}", path.display());
            return VaultFavorites::default();
        }
    };
    match serde_json::from_str(&raw) {
        Ok(favs) => favs,
        Err(err) => {
            if !raw.trim().is_empty() {
                let backup = path.with_extension(format!("json.bak.{}", now_unix_secs()));
                if let Err(b_err) = fs::copy(path, &backup) {
                    eprintln!(
                        "slate favorites: corrupt {} ({err}); backup failed: {b_err}",
                        path.display()
                    );
                } else {
                    eprintln!(
                        "slate favorites: corrupt {} ({err}); backed up to {}",
                        path.display(),
                        backup.display()
                    );
                }
            }
            VaultFavorites::default()
        }
    }
}

pub fn save_favorites(favs: &VaultFavorites) -> std::io::Result<()> {
    let Some(path) = favorites_path() else {
        return Ok(());
    };
    save_favorites_at(&path, favs)
}

pub fn save_favorites_at(path: &Path, favs: &VaultFavorites) -> std::io::Result<()> {
    use std::io::Write;
    use std::sync::atomic::{AtomicU64, Ordering};
    static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_extension(format!("json.tmp.{}.{seq}", std::process::id()));
    let json =
        serde_json::to_string_pretty(favs).map_err(|e| std::io::Error::other(e.to_string()))?;
    let res = (|| -> std::io::Result<()> {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(json.as_bytes())?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp, path)
    })();
    if res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    res
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CleanupReport {
    pub removed_files: usize,
    pub freed_bytes: u64,
}

fn is_cleanable_media_ext(path: &Path) -> bool {
    path.extension()
        .and_then(|s| s.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "png" | "jpg" | "jpeg" | "webp" | "bmp" | "gif" | "mp4" | "webm" | "mkv"
            )
        })
}

/// Removes un-favorited media files older than `retention_days` from `dirs`,
/// skipping dotfiles (active hidden recordings) and non-media files.
pub fn cleanup_expired_media_in_dirs(
    dirs: &[&Path],
    retention_days: u32,
    favorites: &VaultFavorites,
    now_secs: u64,
) -> CleanupReport {
    if retention_days == 0 {
        return CleanupReport::default();
    }
    let max_age_secs = u64::from(retention_days).saturating_mul(86_400);
    let cutoff = now_secs.saturating_sub(max_age_secs);
    let mut report = CleanupReport::default();
    let mut visited_dirs = BTreeSet::new();

    for &dir in dirs {
        let key = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
        if !visited_dirs.insert(key) {
            continue;
        }
        let Ok(entries) = fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            if name.starts_with('.') || !is_cleanable_media_ext(&path) {
                continue;
            }
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if !meta.is_file() {
                continue;
            }
            if favorites.is_media_favorited(&path) {
                continue;
            }
            let modified_secs = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs())
                .unwrap_or(now_secs);
            if modified_secs < cutoff && fs::remove_file(&path).is_ok() {
                report.removed_files += 1;
                report.freed_bytes = report.freed_bytes.saturating_add(meta.len());
            }
        }
    }

    report
}

pub fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn favorites_roundtrip_and_toggle() {
        let dir = tempfile::tempdir().unwrap();
        let store = dir.path().join("favorites.json");
        let img = dir.path().join("shot.png");
        fs::write(&img, b"png").unwrap();

        let mut favs = VaultFavorites::default();
        assert!(favs.toggle_media(&img));
        assert!(favs.toggle_note("tab-1"));
        save_favorites_at(&store, &favs).unwrap();

        let loaded = load_favorites_at(&store);
        assert!(loaded.is_media_favorited(&img));
        assert!(loaded.is_note_favorited("tab-1"));

        let mut loaded = loaded;
        assert!(!loaded.toggle_media(&img));
        assert!(!loaded.is_media_favorited(&img));
    }

    #[test]
    fn cleanup_deletes_only_expired_unfavorited_media() {
        let dir = tempfile::tempdir().unwrap();
        let old_media = dir.path().join("old.png");
        let fav_media = dir.path().join("keep_fav.mp4");
        let hidden = dir.path().join(".recording.mp4");
        let other = dir.path().join("readme.txt");

        fs::write(&old_media, b"1234567890").unwrap();
        fs::write(&fav_media, b"fav_video_bytes").unwrap();
        fs::write(&hidden, b"active").unwrap();
        fs::write(&other, b"text").unwrap();

        let mut favs = VaultFavorites::default();
        favs.toggle_media(&fav_media);

        // Simulate `now` being 10 days in the future so all files appear 10 days old.
        let future_now = now_unix_secs() + 10 * 86_400;
        let report = cleanup_expired_media_in_dirs(&[dir.path()], 7, &favs, future_now);

        assert_eq!(report.removed_files, 1);
        assert_eq!(report.freed_bytes, 10);
        assert!(!old_media.exists());
        assert!(fav_media.exists(), "favorited media must survive cleanup");
        assert!(hidden.exists(), "hidden temp recordings must survive");
        assert!(other.exists(), "non-media files must survive");
    }
}
