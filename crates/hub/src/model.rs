use crate::view::HubView;
use anyhow::Result;
use gpui::{
    AppContext, Application, Bounds, WindowBackgroundAppearance, WindowBounds, WindowKind,
    WindowOptions, px, size,
};
use slate_ui::assets::EditorAssets;
use slate_ui::config::EditorPreferences;
use slate_ui::ocr::OcrPreferences;
use slate_ui::ui::theme::StudioTheme;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

pub const HUB_WINDOW_WIDTH: f32 = 1200.0;
pub const HUB_WINDOW_HEIGHT: f32 = 800.0;
pub const HUB_MIN_WIDTH: f32 = 740.0;
pub const HUB_MIN_HEIGHT: f32 = 520.0;

fn resolve_hub_window_size(
    screen_size: Option<(f32, f32)>,
    ui_scale: f32,
) -> ((f32, f32), (f32, f32)) {
    let s = ui_scale.clamp(1.0, 1.3);
    let target_w = (1160.0 * s).round().max(HUB_WINDOW_WIDTH);
    let target_h = (760.0 * s).round().max(HUB_WINDOW_HEIGHT);
    let base_min_w = (HUB_MIN_WIDTH * s).round();
    let base_min_h = (HUB_MIN_HEIGHT * s).round();
    let Some((sw, sh)) =
        screen_size.filter(|&(w, h)| w.is_finite() && h.is_finite() && w > 200.0 && h > 200.0)
    else {
        return ((target_w, target_h), (base_min_w, base_min_h));
    };
    // Keep default roomy for scaled desktop typography while clamping inside smaller HiDPI viewports.
    let w = target_w.min((sw * 0.90).floor()).max(HUB_MIN_WIDTH.min(sw));
    let h = target_h
        .min((sh * 0.88).floor())
        .max(HUB_MIN_HEIGHT.min(sh));
    ((w, h), (base_min_w.min(w), base_min_h.min(h)))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HubTab {
    Capture,
    History,
    Settings,
}

#[derive(Debug, Clone, PartialEq)]
pub struct HubExternalTool {
    pub command: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HealthCheckItem {
    pub name: String,
    pub ok: bool,
}

/// Snapshot of user-editable application configuration passed across the
/// root-crate / `slate-hub` boundary without creating a crate cycle.
#[derive(Debug, Clone, PartialEq)]
pub struct HubConfig {
    /// "studio" opens this window on plain launch; "tray" keeps Slate tray-only.
    pub launch: String,
    pub notification: bool,
    pub file_type: String,
    pub filename_template: String,
    pub self_timer_seconds: u32,
    pub auto_cleanup: bool,
    pub auto_cleanup_days: u32,
    pub stage: slate_ui::StagePreferences,
    pub editor: EditorPreferences,
    pub ocr: OcrPreferences,
    pub voice: slate_ui::VoicePreferences,
    pub external: BTreeMap<String, HubExternalTool>,
    pub longshot_fps: u32,
    pub longshot_after_save: String,
    pub longshot_direction: String,
    pub record_hide_cursor: bool,
    pub record_fps: u32,
    pub record_quality: String,
    pub record_audio: bool,
    pub record_show_keys: bool,
    pub record_keys_position: String,
    pub record_format: String,
    pub record_after_save: String,
    pub hotkeys_capture: String,
    pub hotkeys_record: String,
    pub hotkeys_longshot: String,
    pub hotkeys_ocr: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecentKind {
    Image,
    Video,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HubRecentItem {
    pub path: PathBuf,
    pub name: String,
    pub kind: RecentKind,
    pub age_label: String,
    pub size_label: String,
    pub modified_secs: u64,
    pub size_bytes: u64,
}

impl HubRecentItem {
    pub fn to_stage_item(&self) -> slate_core::StageItem {
        let ext = self
            .path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("FILE")
            .to_ascii_uppercase();
        slate_core::StageItem {
            id: self.path.to_string_lossy().into_owned(),
            kind: match self.kind {
                RecentKind::Image => slate_core::StageItemKind::Image,
                RecentKind::Video => slate_core::StageItemKind::Video,
            },
            title: self.name.clone(),
            subtitle: format!("{ext} · {} · {}", self.size_label, self.age_label),
            updated_at: self.modified_secs,
            pinned: false,
            path: Some(self.path.clone()),
            format_tag: Some(ext),
            preview: None,
            size_bytes: self.size_bytes,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct HubRuntimeStatus {
    pub recording_active: bool,
    pub longshot_active: bool,
    pub voice_active: bool,
    pub tray_running: bool,
    pub tray_autostart: bool,
    pub ocr_available: bool,
    pub translator_available: bool,
    pub screenshots_dir_resolved: PathBuf,
    pub recordings_dir_resolved: PathBuf,
    pub recent_items: Vec<HubRecentItem>,
    pub catalog_items: Vec<slate_core::StageItem>,
    pub health_checks: Vec<HealthCheckItem>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HubAction {
    SmartCapture,
    SmartCaptureDelayed(u32),
    PinClipboard,
    PinText(String),
    VoiceNote,
    StickyNote,
    NewEmptyStickyNote,
    StickyNoteTab(String),
    AppendClipboardToNote(String),
    AnnotateNoteCard(String),
    Longshot,
    Record,
    AbortSession(String),
    ColorPicker,
    Ocr,
    OcrWindow,
    OcrFile(PathBuf),
    ScanQr,
    GenerateQr(Option<String>),
    External(String),
    EditFile(PathBuf),
    PinFile(PathBuf),
    OpenPath(PathBuf),
}

impl HubAction {
    /// Actions that run in a detached child or system handler while keeping Studio Hub open.
    pub fn is_detached(&self) -> bool {
        matches!(
            self,
            Self::EditFile(_)
                | Self::PinFile(_)
                | Self::PinClipboard
                | Self::PinText(_)
                | Self::VoiceNote
                | Self::StickyNote
                | Self::NewEmptyStickyNote
                | Self::StickyNoteTab(_)
                | Self::AppendClipboardToNote(_)
                | Self::AnnotateNoteCard(_)
                | Self::GenerateQr(_)
                | Self::OcrFile(_)
                | Self::AbortSession(_)
                | Self::OpenPath(_)
        )
    }
}

pub type SaveConfigCallback = Arc<dyn Fn(&HubConfig) -> Result<()> + Send + Sync>;
pub type OpenPathCallback = Arc<dyn Fn(&Path) + Send + Sync>;
pub type FileOpCallback = Arc<dyn Fn(&Path) -> Result<()> + Send + Sync>;
pub type RefreshRecentCallback = Arc<dyn Fn(&Path, &Path) -> Vec<HubRecentItem> + Send + Sync>;
pub type RefreshStatusCallback = Arc<dyn Fn() -> (bool, bool, bool, bool) + Send + Sync>;
pub type DispatchDetachedCallback = Arc<dyn Fn(HubAction) -> Result<()> + Send + Sync>;
pub type BoolOpCallback = Arc<dyn Fn(bool) -> Result<()> + Send + Sync>;
pub type UnitCallback = Arc<dyn Fn() -> std::result::Result<(), String> + Send + Sync>;
pub type DecodeVideoPreviewCallback =
    Arc<dyn Fn(&Path, u32, u32) -> Option<Arc<gpui::RenderImage>> + Send + Sync>;
pub type RunCleanupCallback = Arc<dyn Fn(u32) -> slate_core::CleanupReport + Send + Sync>;

pub struct HubOptions {
    pub initial_tab: HubTab,
    pub screen_size: Option<(f32, f32)>,
    pub config: HubConfig,
    pub default_config: HubConfig,
    pub status: HubRuntimeStatus,
    pub on_save: SaveConfigCallback,
    pub on_open_path: OpenPathCallback,
    pub on_copy_image: FileOpCallback,
    pub on_delete_file: FileOpCallback,
    pub on_refresh_recent: RefreshRecentCallback,
    pub on_refresh_status: RefreshStatusCallback,
    pub on_dispatch_detached: DispatchDetachedCallback,
    pub on_toggle_tray_autostart: BoolOpCallback,
    pub on_launch_tray: UnitCallback,
    pub on_decode_video_preview: DecodeVideoPreviewCallback,
    pub on_run_cleanup: RunCleanupCallback,
}

pub fn run_hub(options: HubOptions) -> Result<Option<HubAction>> {
    let selected_action: Arc<Mutex<Option<HubAction>>> = Arc::new(Mutex::new(None));
    let selected_ref = selected_action.clone();

    let ui_scale = StudioTheme::detect_with_ui_scale().ui_scale();
    let ((win_w, win_h), (min_w, min_h)) = resolve_hub_window_size(options.screen_size, ui_scale);
    let app = Application::new().with_assets(EditorAssets);
    app.run(move |cx| {
        let bounds = Bounds::centered(None, size(px(win_w), px(win_h)), cx);
        let initial_tab = options.initial_tab;
        let config = options.config;
        let default_config = options.default_config;
        let status = options.status;
        let on_save = options.on_save;
        let on_open_path = options.on_open_path;
        let on_copy_image = options.on_copy_image;
        let on_delete_file = options.on_delete_file;
        let on_refresh_recent = options.on_refresh_recent;
        let on_refresh_status = options.on_refresh_status;
        let on_dispatch_detached = options.on_dispatch_detached;
        let on_toggle_tray_autostart = options.on_toggle_tray_autostart;
        let on_launch_tray = options.on_launch_tray;
        let on_decode_video_preview = options.on_decode_video_preview;
        let on_run_cleanup = options.on_run_cleanup;
        let action_slot = selected_action.clone();

        let _ = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(min_w), px(min_h))),
                titlebar: Some(gpui::TitlebarOptions {
                    title: Some("Slate".into()),
                    ..Default::default()
                }),
                app_id: Some(slate_core::paths::APP_ID_STUDIO.into()),
                window_background: WindowBackgroundAppearance::Opaque,
                window_decorations: Some(slate_ui::ui::window_frame::normal_window_decorations()),
                kind: WindowKind::Normal,
                is_resizable: true,
                focus: true,
                ..Default::default()
            },
            |_, cx| {
                cx.new(|cx| {
                    HubView::new(
                        cx,
                        initial_tab,
                        config,
                        default_config,
                        status,
                        on_save,
                        on_open_path,
                        on_copy_image,
                        on_delete_file,
                        on_refresh_recent,
                        on_refresh_status,
                        on_dispatch_detached,
                        on_toggle_tray_autostart,
                        on_launch_tray,
                        on_decode_video_preview,
                        on_run_cleanup,
                        action_slot,
                    )
                })
            },
        );
        cx.activate(true);
    });

    let chosen = selected_ref.lock().ok().and_then(|mut slot| slot.take());
    Ok(chosen)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_hub_window_size_scales_with_font_and_clamps_small_hidpi() {
        // 2560x1600 @ 1.25x -> 2048x1280 logical
        assert_eq!(
            resolve_hub_window_size(Some((2048.0, 1280.0)), 1.0),
            ((1200.0, 800.0), (740.0, 520.0))
        );
        assert_eq!(
            resolve_hub_window_size(Some((2048.0, 1280.0)), 1.24),
            ((1438.0, 942.0), (918.0, 645.0))
        );
        // 1920x1080 @ 1.5x -> 1280x720 logical
        assert_eq!(
            resolve_hub_window_size(Some((1280.0, 720.0)), 1.24),
            ((1152.0, 633.0), (918.0, 633.0))
        );
        assert_eq!(
            resolve_hub_window_size(None, 1.0),
            ((1200.0, 800.0), (740.0, 520.0))
        );
    }
}
