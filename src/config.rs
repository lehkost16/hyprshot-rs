use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::PathBuf;

/// Main configuration structure for Hyshot.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Config {
    pub app: AppConfig,
    pub capture: CaptureConfig,
    pub editor: hyshot_editor::EditorPreferences,
    pub ocr: hyshot_editor::OcrPreferences,
    pub external: BTreeMap<String, ExternalToolConfig>,
    pub longshot: LongshotConfig,
    pub record: RecordConfig,
    #[serde(skip_serializing_if = "HotkeysConfig::is_default")]
    pub hotkeys: HotkeysConfig,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default)]
pub struct HotkeysConfig {
    pub capture: String,
    pub record: String,
    pub longshot: String,
    pub ocr: String,
}

impl Default for HotkeysConfig {
    fn default() -> Self {
        Self {
            capture: "alt+shift+a".to_string(),
            record: "alt+shift+r".to_string(),
            longshot: "alt+shift+l".to_string(),
            ocr: "alt+shift+o".to_string(),
        }
    }
}

impl HotkeysConfig {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct AppConfig {
    /// What bare `hyshot` (app launcher) does: "studio" opens the main window, "tray" only ensures the tray icon.
    pub launch: String,
}

impl AppConfig {
    pub fn launch_to_tray(&self) -> bool {
        self.launch.eq_ignore_ascii_case("tray")
    }
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            launch: "studio".to_string(),
        }
    }
}

pub const DEFAULT_FILENAME_TEMPLATE: &str = "%Y-%m-%d-%H%M%S-%L_shot";

fn is_default_filename_template(value: &String) -> bool {
    value == DEFAULT_FILENAME_TEMPLATE
}

fn is_zero_u32(v: &u32) -> bool {
    *v == 0
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct CaptureConfig {
    pub notification: bool,
    pub notification_timeout: u32,
    pub file_type: String,
    pub jpeg_quality: u32,
    pub png_level: u32,
    #[serde(skip_serializing_if = "is_default_filename_template")]
    pub filename_template: String,
    #[serde(skip_serializing_if = "is_zero_u32")]
    pub self_timer_seconds: u32,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ExternalToolConfig {
    /// Shell command template with `{path}` substituted for the temporary PNG path.
    pub command: String,
}

fn is_default_longshot_direction(value: &String) -> bool {
    value == "auto"
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct LongshotConfig {
    pub fps: u32,
    pub sad_threshold: f32,
    pub max_skip: usize,
    pub target_overlap: f32,
    pub after_save: String,
    #[serde(skip_serializing_if = "is_default_longshot_direction")]
    pub direction: String,
}

fn is_default_keys_position(value: &String) -> bool {
    value == "bottom-center"
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct RecordConfig {
    pub hide_cursor: bool,
    pub fps: u32,
    pub quality: String,
    pub audio: bool,
    pub show_keys: bool,
    #[serde(skip_serializing_if = "is_default_keys_position")]
    pub keys_position: String,
    pub format: String,
    pub after_save: String,
}

impl RecordConfig {
    pub fn sanitize(&mut self) {
        self.format = normalize_record_format(&self.format);
        self.quality = normalize_record_quality(&self.quality);
        self.after_save = normalize_record_after_save(&self.after_save);
        self.keys_position =
            hyshot_editor::normalize_record_keys_position_key(&self.keys_position).to_string();
    }

    pub fn resolved_bitrate(&self) -> &'static str {
        match self.quality.as_str() {
            "compact" => "2 MB",
            "high" => "12 MB",
            _ => "5 MB",
        }
    }
}

pub fn normalize_record_format(value: &str) -> String {
    hyshot_editor::normalize_record_format_key(value).to_string()
}

pub fn normalize_record_quality(value: &str) -> String {
    hyshot_editor::normalize_record_quality_key(value).to_string()
}

pub fn normalize_record_after_save(value: &str) -> String {
    hyshot_editor::normalize_record_after_save_key(value).to_string()
}

pub fn normalize_longshot_after_save(value: &str) -> String {
    hyshot_editor::normalize_longshot_after_save_key(value).to_string()
}

pub fn normalize_longshot_direction(value: &str) -> String {
    hyshot_editor::normalize_longshot_direction_key(value).to_string()
}

impl Default for CaptureConfig {
    fn default() -> Self {
        Self {
            notification: true,
            notification_timeout: 3000,
            file_type: "png".to_string(),
            jpeg_quality: 100,
            png_level: 6,
            filename_template: DEFAULT_FILENAME_TEMPLATE.to_string(),
            self_timer_seconds: 0,
        }
    }
}

impl Default for LongshotConfig {
    fn default() -> Self {
        Self {
            fps: 24,
            sad_threshold: 8.0,
            max_skip: 6,
            target_overlap: 0.30,
            after_save: "save".to_string(),
            direction: "auto".to_string(),
        }
    }
}

impl Default for RecordConfig {
    fn default() -> Self {
        Self {
            hide_cursor: false,
            fps: 30,
            quality: "balanced".to_string(),
            audio: false,
            show_keys: false,
            keys_position: "bottom-center".to_string(),
            format: "mp4".to_string(),
            after_save: "save".to_string(),
        }
    }
}

fn resolve_xdg_dir_var(var_name: &str) -> Option<String> {
    if let Ok(explicit) = env::var(var_name)
        && !explicit.trim().is_empty()
    {
        return Some(explicit);
    }
    let fallback = match var_name {
        "XDG_PICTURES_DIR" => {
            dirs::picture_dir().or_else(|| dirs::home_dir().map(|h| h.join("Pictures")))
        }
        "XDG_VIDEOS_DIR" => {
            dirs::video_dir().or_else(|| dirs::home_dir().map(|h| h.join("Videos")))
        }
        "XDG_DOCUMENTS_DIR" => {
            dirs::document_dir().or_else(|| dirs::home_dir().map(|h| h.join("Documents")))
        }
        "XDG_CONFIG_HOME" => dirs::config_dir(),
        "XDG_DATA_HOME" => dirs::data_local_dir(),
        "XDG_RUNTIME_DIR" => dirs::runtime_dir().or_else(|| Some(env::temp_dir())),
        _ => None,
    };
    fallback.map(|p| p.to_string_lossy().into_owned())
}

/// Expand `~`, XDG directory variables, and `$VAR` environment variables in a path.
pub fn expand_path(path: &str) -> Result<PathBuf> {
    let path = path.trim();
    if path.is_empty() {
        return Ok(PathBuf::from("."));
    }

    let path = if path.starts_with("~/") || path == "~" {
        let home = dirs::home_dir().context("Failed to get home directory")?;
        if path == "~" {
            home
        } else {
            home.join(&path[2..])
        }
    } else {
        PathBuf::from(path)
    };

    let path_str = path.to_string_lossy();
    let mut result = String::new();
    let mut chars = path_str.chars().peekable();

    while let Some(ch) = chars.next() {
        if ch == '$' {
            let braced = chars.peek() == Some(&'{');
            if braced {
                chars.next();
            }
            let mut var_name = String::new();
            while let Some(&next_ch) = chars.peek() {
                if next_ch.is_alphanumeric() || next_ch == '_' {
                    var_name.push(chars.next().expect("peeked char"));
                } else {
                    break;
                }
            }
            let closed_brace = if braced && chars.peek() == Some(&'}') {
                chars.next();
                true
            } else {
                false
            };

            if let Some(xdg_val) = resolve_xdg_dir_var(&var_name) {
                result.push_str(&xdg_val);
            } else if !var_name.is_empty() {
                if let Ok(value) = env::var(&var_name) {
                    result.push_str(&value);
                } else if braced {
                    result.push_str("${");
                    result.push_str(&var_name);
                    if closed_brace {
                        result.push('}');
                    }
                } else {
                    result.push('$');
                    result.push_str(&var_name);
                }
            } else {
                result.push('$');
                if braced {
                    result.push('{');
                    if closed_brace {
                        result.push('}');
                    }
                }
            }
        } else {
            result.push(ch);
        }
    }

    Ok(PathBuf::from(result))
}

pub fn ensure_directory(path: &str) -> Result<PathBuf> {
    let expanded_path = expand_path(path)?;

    let existed = expanded_path.exists();
    if !existed {
        fs::create_dir_all(&expanded_path).context(format!(
            "Failed to create directory: {}",
            expanded_path.display()
        ))?;
    }

    if !expanded_path.is_dir() {
        return Err(anyhow::anyhow!(
            "Path exists but is not a directory: {}",
            expanded_path.display()
        ));
    }

    if !existed {
        let test_file = expanded_path.join(".hyshot_test");
        match fs::write(&test_file, b"test") {
            Ok(_) => {
                let _ = fs::remove_file(&test_file);
                Ok(expanded_path)
            }
            Err(e) => Err(anyhow::anyhow!(
                "Directory is not writable: {} - {}",
                expanded_path.display(),
                e
            )),
        }
    } else {
        Ok(expanded_path)
    }
}

/// Root application data directory (`$XDG_DATA_HOME/hyshot`, default `~/.local/share/hyshot`).
pub fn app_data_dir() -> Result<PathBuf> {
    if let Ok(explicit) = env::var("HYSHOT_DATA_DIR")
        && !explicit.trim().is_empty()
    {
        return expand_path(&explicit);
    }
    Ok(dirs::data_local_dir()
        .or_else(|| dirs::home_dir().map(|h| h.join(".local").join("share")))
        .context("Failed to determine local data directory")?
        .join("hyshot"))
}

/// Managed media root (`~/.local/share/hyshot/media`).
pub fn app_media_dir() -> Result<PathBuf> {
    Ok(app_data_dir()?.join("media"))
}

/// Resolve screenshots directory inside Hyshot's managed data dir (`HYSHOT_DIR` overrides for scripts/tests).
pub fn get_screenshots_dir(_config: &Config, debug: bool) -> Result<PathBuf> {
    resolve_managed_media_dir(env::var("HYSHOT_DIR").ok().as_deref(), "screenshots", debug)
}

/// Resolve recordings directory inside Hyshot's managed data dir (`HYSHOT_DIR` overrides for scripts/tests).
pub fn get_recordings_dir(_config: &Config, debug: bool) -> Result<PathBuf> {
    resolve_managed_media_dir(env::var("HYSHOT_DIR").ok().as_deref(), "recordings", debug)
}

pub(crate) fn resolve_managed_media_dir(
    env_override: Option<&str>,
    subdir: &str,
    debug: bool,
) -> Result<PathBuf> {
    if let Some(env_path) = env_override.filter(|s| !s.trim().is_empty()) {
        let expanded = expand_path(env_path)?;
        if debug {
            eprintln!(
                "Using {subdir} directory from HYSHOT_DIR: {}",
                expanded.display()
            );
        }
        return Ok(expanded);
    }
    let managed = app_media_dir()?.join(subdir);
    if debug {
        eprintln!("Using managed {subdir} directory: {}", managed.display());
    }
    Ok(managed)
}

impl Config {
    pub fn config_dir() -> Result<PathBuf> {
        Ok(dirs::config_dir()
            .context("Failed to determine config directory")?
            .join("hyshot"))
    }

    pub fn config_path() -> Result<PathBuf> {
        Ok(Self::config_dir()?.join("config.toml"))
    }

    pub fn load() -> Result<Self> {
        let config_path = Self::config_path()?;
        if !config_path.exists() {
            return Ok(Self::default());
        }

        let content = fs::read_to_string(&config_path).context(format!(
            "Failed to read config file: {}",
            config_path.display()
        ))?;

        let mut config: Config =
            toml::from_str(&content).context("Failed to parse config file. Check TOML syntax.")?;
        config.record.sanitize();
        config.ocr.sanitize();
        config.longshot.after_save = normalize_longshot_after_save(&config.longshot.after_save);
        config.longshot.direction = normalize_longshot_direction(&config.longshot.direction);
        // Clamp longshot thresholds on load so invalid user edits never fail post-scroll.
        let ls_defaults = LongshotConfig::default();
        config.longshot.fps = config.longshot.fps.clamp(2, 60);
        if !config.longshot.sad_threshold.is_finite() || config.longshot.sad_threshold <= 0.0 {
            config.longshot.sad_threshold = ls_defaults.sad_threshold;
        }
        config.longshot.max_skip = config.longshot.max_skip.clamp(1, 30);
        if !config.longshot.target_overlap.is_finite()
            || !(0.05..=0.95).contains(&config.longshot.target_overlap)
        {
            config.longshot.target_overlap = ls_defaults.target_overlap;
        }
        Ok(config)
    }

    pub fn save(&self) -> Result<()> {
        let config_path = Self::config_path()?;
        self.save_to(&config_path)
    }

    pub(crate) fn save_to(&self, config_path: &std::path::Path) -> Result<()> {
        use std::io::Write;
        let config_dir = config_path.parent().context("Config path has no parent")?;
        fs::create_dir_all(config_dir).context("Failed to create config directory")?;

        let toml_string =
            toml::to_string_pretty(self).context("Failed to serialize config to TOML")?;
        let commented_toml = Self::add_comments(&toml_string);

        let mut temp = tempfile::NamedTempFile::new_in(config_dir)
            .context("Failed to create config temporary file")?;
        temp.write_all(commented_toml.as_bytes())
            .context("Failed to write config")?;
        temp.as_file().sync_all().context("Failed to sync config")?;
        temp.persist(config_path)
            .context("Failed to replace config")?;
        Ok(())
    }

    pub fn exists() -> bool {
        Self::config_path().map(|p| p.exists()).unwrap_or(false)
    }

    fn add_comments(toml: &str) -> String {
        let header = "# Hyshot configuration file\n\
                      # Edit via GUI (`hyshot settings`) or directly in this file.\n\n";
        let mut result = String::from(header);

        for line in toml.lines() {
            if line.starts_with("[app]") {
                result.push_str("# Launch behaviour: \"studio\" opens the main window, \"tray\" stays in the tray\n");
            } else if line.starts_with("[capture]") {
                result.push_str("\n# Screenshot format and notification settings\n");
            } else if line.starts_with("[editor]") {
                result.push_str("\n# Inline annotation & floating Pin window preferences\n");
            } else if line.starts_with("[ocr]") {
                result.push_str(
                    "\n# Built-in offline OCR model priority, auto-download, and result window\n",
                );
            } else if line.starts_with("[external.") {
                result.push_str(
                    "\n# External tool command ({path} is replaced with a temporary PNG)\n",
                );
            } else if line.starts_with("[longshot]") {
                result.push_str("\n# Scrolling screenshot settings\n");
            } else if line.starts_with("[record]") {
                result.push_str("\n# Screen recording settings\n");
            }

            result.push_str(line);
            result.push('\n');
        }

        result
    }
}
