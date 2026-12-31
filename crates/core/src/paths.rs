//! Single source of truth for Slate identity, Wayland surface classes,
//! and XDG storage paths.

use std::env;
use std::path::PathBuf;

pub const APP_NAME: &str = "Slate";
pub const APP_BIN: &str = "slate";

pub const APP_ID: &str = "slate";
pub const APP_ID_STUDIO: &str = "slate-studio";
pub const APP_ID_CAPTURE: &str = "slate-capture";

pub const LAYER_CAPTURE: &str = "slate-capture";
pub const LAYER_PILL: &str = "slate-pill";
pub const LAYER_INPUT_OVERLAY: &str = "slate-input-overlay";
pub const LAYER_COUNTDOWN: &str = "slate-countdown";
pub const LAYER_OVERLAY: &str = "slate-overlay";

pub const CONFIG_FILE: &str = "config.toml";
pub const FAVORITES_FILE: &str = "favorites.json";
pub const STAGE_SOCKET_FILE: &str = "stage.sock";
pub const HUB_SOCKET_FILE: &str = "hub.sock";
pub const AUTOSTART_DESKTOP_FILE: &str = "slate-tray.desktop";

pub fn config_dir() -> Option<PathBuf> {
    dirs::config_dir().map(|d| d.join(APP_BIN))
}

/// Resolve Slate's data directory (`SLATE_DATA_DIR`, else `<data_local_dir>/slate`).
pub fn data_dir() -> Option<PathBuf> {
    if let Ok(explicit) = env::var("SLATE_DATA_DIR")
        && !explicit.trim().is_empty()
    {
        return Some(PathBuf::from(explicit));
    }
    dirs::data_local_dir()
        .or_else(|| dirs::home_dir().map(|h| h.join(".local").join("share")))
        .map(|d| d.join(APP_BIN))
}

pub fn cache_dir() -> Option<PathBuf> {
    dirs::cache_dir().map(|d| d.join(APP_BIN))
}

pub fn runtime_dir() -> PathBuf {
    dirs::runtime_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join(APP_BIN)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    static ENV_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn resolve_slate_xdg_paths_and_env_override() {
        let _guard = ENV_LOCK.lock().unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let cfg_root = tmp.path().join("cfg");
        let data_root = tmp.path().join("data");
        let cache_root = tmp.path().join("cache");
        let runtime_root = tmp.path().join("runtime");

        let prev_xdg_cfg = env::var_os("XDG_CONFIG_HOME");
        let prev_xdg_data = env::var_os("XDG_DATA_HOME");
        let prev_xdg_cache = env::var_os("XDG_CACHE_HOME");
        let prev_xdg_runtime = env::var_os("XDG_RUNTIME_DIR");
        let prev_slate_data = env::var_os("SLATE_DATA_DIR");
        unsafe {
            env::set_var("XDG_CONFIG_HOME", &cfg_root);
            env::set_var("XDG_DATA_HOME", &data_root);
            env::set_var("XDG_CACHE_HOME", &cache_root);
            env::set_var("XDG_RUNTIME_DIR", &runtime_root);
            env::remove_var("SLATE_DATA_DIR");
        }

        assert_eq!(config_dir(), Some(cfg_root.join("slate")));
        assert_eq!(data_dir(), Some(data_root.join("slate")));
        assert_eq!(cache_dir(), Some(cache_root.join("slate")));
        assert_eq!(runtime_dir(), runtime_root.join("slate"));

        let slate_override = tmp.path().join("slate-override");
        unsafe {
            env::set_var("SLATE_DATA_DIR", &slate_override);
        }
        assert_eq!(data_dir(), Some(slate_override));

        unsafe {
            match prev_xdg_cfg {
                Some(v) => env::set_var("XDG_CONFIG_HOME", v),
                None => env::remove_var("XDG_CONFIG_HOME"),
            }
            match prev_xdg_data {
                Some(v) => env::set_var("XDG_DATA_HOME", v),
                None => env::remove_var("XDG_DATA_HOME"),
            }
            match prev_xdg_cache {
                Some(v) => env::set_var("XDG_CACHE_HOME", v),
                None => env::remove_var("XDG_CACHE_HOME"),
            }
            match prev_xdg_runtime {
                Some(v) => env::set_var("XDG_RUNTIME_DIR", v),
                None => env::remove_var("XDG_RUNTIME_DIR"),
            }
            match prev_slate_data {
                Some(v) => env::set_var("SLATE_DATA_DIR", v),
                None => env::remove_var("SLATE_DATA_DIR"),
            }
        }
    }
}
