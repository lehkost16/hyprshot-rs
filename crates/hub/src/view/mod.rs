use crate::model::{
    BoolOpCallback, DecodeVideoPreviewCallback, DispatchDetachedCallback, FileOpCallback,
    HubAction, HubConfig, HubExternalTool, HubRecentItem, HubRuntimeStatus, HubTab,
    OpenPathCallback, RecentKind, RefreshRecentCallback, RefreshStatusCallback, RunCleanupCallback,
    SaveConfigCallback, UnitCallback,
};
use gpui::{
    App, ClickEvent, Context, ElementId, Entity, FocusHandle, Focusable, IntoElement, KeyDownEvent,
    MouseButton, MouseDownEvent, ObjectFit, Render, RenderImage, ScrollHandle, SharedString,
    Window, div, img, prelude::*, px, rgb, rgba, svg,
};
use image::RgbaImage;
use slate_core::color_history;
use slate_core::color_history::{ColorFormat, format_color};
use slate_ui::asr::{self, AsrLanguage};
use slate_ui::config::{
    adjust_fps_for_record_format, effective_gif_fps, effective_longshot_fps, is_gif_format,
    normalize_file_type_key, normalize_longshot_after_save_key, normalize_longshot_direction_key,
    normalize_record_after_save_key, normalize_record_format_key,
    normalize_record_keys_position_key, normalize_record_quality_key,
};
use slate_ui::drag;
use slate_ui::ocr::{self, OcrModelPreset, TranslateDirection, TranslateResult};
use slate_ui::qr;
use slate_ui::renderer::{render_text_card, rgba_to_render_image};
use slate_ui::ui::primitives::{
    ButtonSize, ButtonVariant, hairline_divider, inspector_section_label, keycap, mono_text,
    segmented_item, segmented_trough, status_dot, studio_button, studio_card, studio_icon_button,
    toggle_switch,
};
use slate_ui::ui::text_input::{TextEditor, TextEditorEvent};
use slate_ui::ui::theme::{self, StudioTheme};
use slate_ui::ui::window_frame;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

mod overview;
mod settings;
mod sidebar;
mod vault;
mod widgets;
mod workshop;

use widgets::*;

#[derive(Clone, PartialEq, Eq)]
enum ToastState {
    Idle,
    Success(String),
    Error(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Route {
    Stage,
    ToolOcr,
    ToolColor,
    ToolQr,
    Settings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SettingsSection {
    GeneralStage,
    Capture,
    ModelsTools,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VaultFilter {
    All,
    Favorites,
    Notes,
    Images,
    Videos,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VaultSort {
    Newest,
    Largest,
    Name,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum VaultSelection {
    Media(PathBuf),
    Note(String),
}

#[derive(Debug, Clone)]
enum VaultEntry {
    Media(HubRecentItem),
    Note(slate_core::note_store::StickyNoteSummary),
}

impl VaultEntry {
    fn updated_at(&self) -> u64 {
        match self {
            Self::Media(i) => i.modified_secs,
            Self::Note(n) => n.updated_at,
        }
    }

    fn size_bytes(&self) -> u64 {
        match self {
            Self::Media(i) => i.size_bytes,
            Self::Note(n) => n.content.len() as u64,
        }
    }

    fn sort_name(&self) -> String {
        match self {
            Self::Media(i) => i.name.to_ascii_lowercase(),
            Self::Note(n) => n.title.to_lowercase(),
        }
    }

    fn selection(&self) -> VaultSelection {
        match self {
            Self::Media(i) => VaultSelection::Media(i.path.clone()),
            Self::Note(n) => VaultSelection::Note(n.id.clone()),
        }
    }

    fn id_key(&self) -> String {
        match self {
            Self::Media(i) => i.path.to_string_lossy().into_owned(),
            Self::Note(n) => n.id.clone(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CardMode {
    QrCode,
    TextNote,
}

pub struct HubView {
    focus_handle: FocusHandle,
    main_scroll: ScrollHandle,
    theme: StudioTheme,
    route: Route,
    settings_section: SettingsSection,
    vault_filter: VaultFilter,
    vault_sort: VaultSort,
    gallery_search_input: Entity<TextEditor>,
    focus_search_pending: bool,
    blur_search_pending: bool,
    config: HubConfig,
    default_config: HubConfig,
    status: HubRuntimeStatus,
    on_save: SaveConfigCallback,
    on_open_path: OpenPathCallback,
    on_copy_image: FileOpCallback,
    on_delete_file: FileOpCallback,
    on_refresh_recent: RefreshRecentCallback,
    on_refresh_status: RefreshStatusCallback,
    on_dispatch_detached: DispatchDetachedCallback,
    on_toggle_tray_autostart: BoolOpCallback,
    on_launch_tray: UnitCallback,
    on_decode_video_preview: DecodeVideoPreviewCallback,
    on_run_cleanup: RunCleanupCallback,
    selected_action: Arc<Mutex<Option<HubAction>>>,
    toast: ToastState,
    toast_gen: u64,
    confirm_reset: bool,
    titlebar_drag_origin: Option<gpui::Point<gpui::Pixels>>,

    // Stage Grid + Inspector state
    selected_vault: Option<VaultSelection>,
    pending_delete: Option<VaultSelection>,
    renaming_note_id: Option<String>,
    note_rename_input: Entity<TextEditor>,
    focus_note_rename_pending: bool,
    favorites: slate_core::VaultFavorites,
    sticky_notes: Vec<slate_core::note_store::StickyNoteSummary>,
    active_note_tint: slate_core::NoteTint,
    thumbnails: HashMap<PathBuf, Arc<RenderImage>>,
    thumb_rgba: HashMap<PathBuf, Arc<RgbaImage>>,
    thumbs_loading: HashSet<PathBuf>,
    previews: HashMap<PathBuf, Arc<RenderImage>>,
    previews_loading: HashSet<PathBuf>,
    lightbox_path: Option<PathBuf>,
    lightbox_image: Option<Arc<RenderImage>>,
    lightbox_loading: bool,

    // OCR & Translation state
    ocr_source_label: Option<String>,
    ocr_source_input: Entity<TextEditor>,
    ocr_busy: bool,
    ocr_auto_translate_after_ocr: bool,
    ocr_translate_dir: TranslateDirection,
    ocr_translated: Option<TranslateResult>,
    ocr_translate_error: Option<String>,
    ocr_translating: bool,

    // Color Palette state
    color_palette: Vec<[u8; 3]>,
    active_color: [u8; 3],

    // QR & Note Card state
    card_mode: CardMode,
    card_text_input: Entity<TextEditor>,
    card_preview_rgba: Option<RgbaImage>,
    card_preview_img: Option<Arc<RenderImage>>,
    card_preview_error: Option<String>,
    card_decoded_qr: Option<String>,

    // Settings state
    new_tool_name_input: Entity<TextEditor>,
    new_tool_cmd_input: Entity<TextEditor>,
    ocr_installed: [bool; 3],
    ocr_downloading: Option<OcrModelPreset>,
    confirm_delete_ocr: Option<OcrModelPreset>,
    asr_installed: [bool; 3],
    asr_downloading: Option<AsrLanguage>,
    confirm_delete_asr: Option<AsrLanguage>,
    recording_hotkey: Option<HotkeyTarget>,
    _hub_ipc: Option<slate_core::StageIpcServer>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HotkeyTarget {
    Capture,
    Record,
    Longshot,
    Ocr,
}

fn route_from_ipc_id(id: &str) -> Route {
    match id {
        "settings" => Route::Settings,
        "ocr" => Route::ToolOcr,
        "color" => Route::ToolColor,
        "qr" => Route::ToolQr,
        // `capture` / `history` / `vault` all land smoothly on the unified Stage workspace.
        _ => Route::Stage,
    }
}

fn key_event_to_hotkey_spec(
    key: &str,
    ctrl: bool,
    alt: bool,
    shift: bool,
    platform: bool,
) -> Option<String> {
    let lower = key.trim().to_ascii_lowercase();
    let normalized_key = match lower.as_str() {
        "" | "control" | "ctrl" | "shift" | "alt" | "option" | "super" | "meta" | "command"
        | "os" | "win" | "capslock" | "numlock" | "scrolllock" | "lcontrol" | "rcontrol"
        | "lshift" | "rshift" | "lalt" | "ralt" | "lsuper" | "rsuper" => return None,
        "print" | "prtsc" => "printscreen",
        other => other,
    };
    let is_fn_or_print = normalized_key == "printscreen"
        || normalized_key
            .strip_prefix('f')
            .and_then(|n| n.parse::<u8>().ok())
            .is_some_and(|n| (1..=12).contains(&n));
    let has_mod = ctrl || alt || shift || platform;
    if !has_mod && !is_fn_or_print {
        return None;
    }
    let mut parts = Vec::new();
    if ctrl {
        parts.push("ctrl");
    }
    if alt {
        parts.push("alt");
    }
    if shift {
        parts.push("shift");
    }
    if platform {
        parts.push("super");
    }
    parts.push(normalized_key);
    let spec = parts.join("+");
    slate_ui::config::parse_hotkey_spec(&spec).map(|_| spec)
}

fn format_hotkey_display(spec: &str) -> String {
    let trimmed = spec.trim();
    if trimmed.is_empty() {
        return "未设置".to_string();
    }
    let Some((mods, key)) = slate_ui::config::parse_hotkey_spec(trimmed) else {
        return trimmed.to_string();
    };
    let mut out = Vec::with_capacity(mods.len() + 1);
    for m in mods {
        out.push(match m {
            "ctrl" => "Ctrl",
            "alt" => "Alt",
            "shift" => "Shift",
            "super" if cfg!(target_os = "macos") => "Cmd",
            "super" if cfg!(target_os = "windows") => "Win",
            "super" => "Super",
            other => other,
        });
    }
    let key_label = if key.len() == 1 {
        key.to_ascii_uppercase()
    } else {
        match key.as_str() {
            "printscreen" => "PrintScreen".to_string(),
            "pageup" => "PageUp".to_string(),
            "pagedown" => "PageDown".to_string(),
            other => {
                let mut ch = other.chars();
                match ch.next() {
                    Some(first) => format!("{}{}", first.to_ascii_uppercase(), ch.as_str()),
                    None => String::new(),
                }
            }
        }
    };
    out.push(&key_label);
    out.join(" + ")
}

impl Focusable for HubView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl HubView {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        cx: &mut Context<Self>,
        initial_tab: HubTab,
        config: HubConfig,
        default_config: HubConfig,
        status: HubRuntimeStatus,
        on_save: SaveConfigCallback,
        on_open_path: OpenPathCallback,
        on_copy_image: FileOpCallback,
        on_delete_file: FileOpCallback,
        on_refresh_recent: RefreshRecentCallback,
        on_refresh_status: RefreshStatusCallback,
        on_dispatch_detached: DispatchDetachedCallback,
        on_toggle_tray_autostart: BoolOpCallback,
        on_launch_tray: UnitCallback,
        on_decode_video_preview: DecodeVideoPreviewCallback,
        on_run_cleanup: RunCleanupCallback,
        selected_action: Arc<Mutex<Option<HubAction>>>,
    ) -> Self {
        let theme = StudioTheme::detect_with_ui_scale();
        let ui_scale = theme.ui_scale();
        let default_accent_rgb = hex_rgb_to_array(theme.accent);

        let (route, settings_section) = match initial_tab {
            HubTab::Capture | HubTab::History => (Route::Stage, SettingsSection::GeneralStage),
            HubTab::Settings => (Route::Settings, SettingsSection::GeneralStage),
        };

        let gallery_search_input = cx.new(|cx| {
            let mut ed = TextEditor::new(cx);
            ed.apply_theme(&theme);
            ed.auto_focus = false;
            ed.fill_container = true;
            ed.single_line = true;
            ed.min_height = (20.0 * ui_scale).round();
            ed.font_size = 13.0 * ui_scale;
            ed.placeholder = "搜索".to_string();
            ed
        });
        cx.subscribe(
            &gallery_search_input,
            |this: &mut HubView, _, ev: &TextEditorEvent, cx| match ev {
                TextEditorEvent::Changed | TextEditorEvent::Commit => cx.notify(),
                TextEditorEvent::Cancel => {
                    this.blur_search_pending = true;
                    cx.notify();
                }
            },
        )
        .detach();

        let ocr_source_input = cx.new(|cx| {
            let mut ed = TextEditor::new(cx);
            ed.apply_theme(&theme);
            ed.auto_focus = false;
            ed.fill_container = true;
            ed.soft_wrap = true;
            ed.min_height = (148.0 * ui_scale).round();
            ed.font_size = 14.0 * ui_scale;
            ed
        });
        cx.subscribe(
            &ocr_source_input,
            |this: &mut HubView, _, ev: &TextEditorEvent, cx| match ev {
                TextEditorEvent::Changed => this.sync_ocr_input_changed(cx),
                TextEditorEvent::Commit => this.translate_ocr_content(cx),
                TextEditorEvent::Cancel => {}
            },
        )
        .detach();

        let card_text_input = cx.new(|cx| {
            let mut ed = TextEditor::new(cx);
            ed.apply_theme(&theme);
            ed.auto_focus = false;
            ed.fill_container = true;
            ed.enter_inserts_newline = true;
            ed.soft_wrap = true;
            ed.min_height = (136.0 * ui_scale).round();
            ed.font_size = 13.0 * ui_scale;
            ed
        });
        cx.subscribe(
            &card_text_input,
            |this: &mut HubView, _, ev: &TextEditorEvent, cx| match ev {
                TextEditorEvent::Changed | TextEditorEvent::Commit => {
                    this.rebuild_card_preview(cx);
                }
                TextEditorEvent::Cancel => {}
            },
        )
        .detach();

        let new_tool_name_input = cx.new(|cx| {
            let mut ed = TextEditor::new(cx);
            ed.apply_theme(&theme);
            ed.auto_focus = false;
            ed.fill_container = true;
            ed.single_line = true;
            ed.min_height = (20.0 * ui_scale).round();
            ed.font_size = 13.0 * ui_scale;
            ed
        });
        cx.subscribe(&new_tool_name_input, |_, _, ev: &TextEditorEvent, cx| {
            if matches!(ev, TextEditorEvent::Changed) {
                cx.notify();
            }
        })
        .detach();

        let new_tool_cmd_input = cx.new(|cx| {
            let mut ed = TextEditor::new(cx);
            ed.apply_theme(&theme);
            ed.auto_focus = false;
            ed.fill_container = true;
            ed.single_line = true;
            ed.min_height = (20.0 * ui_scale).round();
            ed.font_size = 13.0 * ui_scale;
            ed
        });
        cx.subscribe(
            &new_tool_cmd_input,
            |this: &mut HubView, _, ev: &TextEditorEvent, cx| match ev {
                TextEditorEvent::Changed => cx.notify(),
                TextEditorEvent::Commit => this.add_external_tool(cx),
                TextEditorEvent::Cancel => {}
            },
        )
        .detach();

        let note_rename_input = cx.new(|cx| {
            let mut ed = TextEditor::new(cx);
            ed.apply_theme(&theme);
            ed.auto_focus = false;
            ed.fill_container = true;
            ed.single_line = true;
            ed.min_height = (20.0 * ui_scale).round();
            ed.font_size = 13.0 * ui_scale;
            ed.placeholder = "输入名称（留空恢复默认）".to_string();
            ed
        });
        cx.subscribe(
            &note_rename_input,
            |this: &mut HubView, _, ev: &TextEditorEvent, cx| match ev {
                TextEditorEvent::Changed => {}
                TextEditorEvent::Commit => this.commit_rename_note(cx),
                TextEditorEvent::Cancel => this.cancel_rename_note(cx),
            },
        )
        .detach();

        let ocr_installed = [
            ocr::is_preset_installed(OcrModelPreset::V6Medium),
            ocr::is_preset_installed(OcrModelPreset::V6Small),
            ocr::is_preset_installed(OcrModelPreset::V6Tiny),
        ];
        let asr_installed = [
            asr::is_language_installed(AsrLanguage::Zh),
            asr::is_language_installed(AsrLanguage::En),
            asr::is_language_installed(AsrLanguage::Yue),
        ];
        let color_palette = color_history::load_history();
        let active_color = color_palette.first().copied().unwrap_or(default_accent_rgb);
        let favorites = slate_core::load_favorites();
        let sticky_notes = slate_core::note_store::list_sticky_notes();
        let active_note_tint = slate_core::note_store::load_workspace().tint;
        let selected_vault = status
            .catalog_items
            .first()
            .and_then(|item| match item.kind {
                slate_core::StageItemKind::Note => Some(VaultSelection::Note(item.id.clone())),
                slate_core::StageItemKind::Image | slate_core::StageItemKind::Video => {
                    item.path.clone().map(VaultSelection::Media)
                }
                _ => None,
            })
            .or_else(|| {
                status
                    .recent_items
                    .first()
                    .map(|item| VaultSelection::Media(item.path.clone()))
            })
            .or_else(|| {
                sticky_notes
                    .first()
                    .map(|n| VaultSelection::Note(n.id.clone()))
            });

        let (hub_ipc, hub_ipc_rx) = match slate_core::StageIpcServer::start_hub() {
            Some((srv, rx)) => (Some(srv), Some(rx)),
            None => (None, None),
        };
        let mut view = Self {
            focus_handle: cx.focus_handle(),
            main_scroll: ScrollHandle::new(),
            theme,
            route,
            settings_section,
            vault_filter: VaultFilter::All,
            vault_sort: VaultSort::Newest,
            gallery_search_input,
            focus_search_pending: false,
            blur_search_pending: false,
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
            selected_action,
            toast: ToastState::Idle,
            toast_gen: 0,
            confirm_reset: false,
            titlebar_drag_origin: None,
            selected_vault,
            pending_delete: None,
            renaming_note_id: None,
            note_rename_input,
            focus_note_rename_pending: false,
            favorites,
            sticky_notes,
            active_note_tint,
            thumbnails: HashMap::new(),
            thumb_rgba: HashMap::new(),
            thumbs_loading: HashSet::new(),
            previews: HashMap::new(),
            previews_loading: HashSet::new(),
            lightbox_path: None,
            lightbox_image: None,
            lightbox_loading: false,
            ocr_source_label: None,
            ocr_source_input,
            ocr_busy: false,
            ocr_auto_translate_after_ocr: false,
            ocr_translate_dir: TranslateDirection::Auto,
            ocr_translated: None,
            ocr_translate_error: None,
            ocr_translating: false,
            color_palette,
            active_color,
            card_mode: CardMode::QrCode,
            card_text_input,
            card_preview_rgba: None,
            card_preview_img: None,
            card_preview_error: None,
            card_decoded_qr: None,
            new_tool_name_input,
            new_tool_cmd_input,
            ocr_installed,
            ocr_downloading: None,
            confirm_delete_ocr: None,
            asr_installed,
            asr_downloading: None,
            confirm_delete_asr: None,
            recording_hotkey: None,
            _hub_ipc: hub_ipc,
        };
        if let Some(rx) = hub_ipc_rx {
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(120))
                        .await;
                    let mut cmds = Vec::new();
                    while let Ok(cmd) = rx.try_recv() {
                        cmds.push(cmd);
                    }
                    if cmds.is_empty() {
                        continue;
                    }
                    let alive = this
                        .update(cx, |view, cx| {
                            for cmd in cmds {
                                match cmd {
                                    slate_core::StageIpcCommand::ActivateTab { id } => {
                                        view.navigate(route_from_ipc_id(&id), cx);
                                        cx.activate(true);
                                    }
                                    slate_core::StageIpcCommand::FocusHub => {
                                        cx.activate(true);
                                        cx.notify();
                                    }
                                    slate_core::StageIpcCommand::Close => {
                                        cx.quit();
                                        return;
                                    }
                                    _ => {}
                                }
                            }
                        })
                        .is_ok();
                    if !alive {
                        break;
                    }
                }
            })
            .detach();
        }
        view.load_missing_thumbnails(cx);
        if let Some(VaultSelection::Media(first_path)) = view.selected_vault.clone() {
            view.ensure_preview_loaded(&first_path, cx);
        }
        view.start_live_watcher(cx);
        view
    }

    fn set_toast(&mut self, toast: ToastState, auto_dismiss: bool, cx: &mut Context<Self>) {
        self.toast_gen = self.toast_gen.wrapping_add(1);
        let token = self.toast_gen;
        self.toast = toast;
        cx.notify();
        if auto_dismiss && !matches!(self.toast, ToastState::Idle) {
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(3200))
                    .await;
                let _ = this.update(cx, |view, cx| {
                    if view.toast_gen == token {
                        view.toast = ToastState::Idle;
                        cx.notify();
                    }
                });
            })
            .detach();
        }
    }

    fn apply_detected_theme(&mut self, fresh: StudioTheme, cx: &mut Context<Self>) -> bool {
        if fresh == self.theme {
            return false;
        }
        self.theme = fresh;
        let t = &self.theme;
        let ui_scale = t.ui_scale();
        self.gallery_search_input.update(cx, |ed, _| {
            ed.apply_theme(t);
            ed.min_height = (20.0 * ui_scale).round();
            ed.font_size = 13.0 * ui_scale;
        });
        self.ocr_source_input.update(cx, |ed, _| {
            ed.apply_theme(t);
            ed.min_height = (148.0 * ui_scale).round();
            ed.font_size = 14.0 * ui_scale;
        });
        self.card_text_input.update(cx, |ed, _| {
            ed.apply_theme(t);
            ed.min_height = (136.0 * ui_scale).round();
            ed.font_size = 13.0 * ui_scale;
        });
        self.new_tool_name_input.update(cx, |ed, _| {
            ed.apply_theme(t);
            ed.min_height = (20.0 * ui_scale).round();
            ed.font_size = 13.0 * ui_scale;
        });
        self.new_tool_cmd_input.update(cx, |ed, _| {
            ed.apply_theme(t);
            ed.min_height = (20.0 * ui_scale).round();
            ed.font_size = 13.0 * ui_scale;
        });
        self.note_rename_input.update(cx, |ed, _| {
            ed.apply_theme(t);
            ed.min_height = (20.0 * ui_scale).round();
            ed.font_size = 13.0 * ui_scale;
        });
        true
    }

    fn sync_theme_from_desktop(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let fresh = cx
                .background_executor()
                .spawn(async move { StudioTheme::detect_with_ui_scale() })
                .await;
            let _ = this.update(cx, |view, cx| {
                if view.apply_detected_theme(fresh, cx) {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Periodically refreshes runtime session status, media directories, workspace tint, and desktop theme
    /// on a background executor without stalling UI frames.
    fn start_live_watcher(&self, cx: &mut Context<Self>) {
        let on_status = self.on_refresh_status.clone();
        let on_recent = self.on_refresh_recent.clone();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(2500))
                    .await;
                let Some((s_dir, r_dir)) = this
                    .read_with(cx, |view, _| {
                        (
                            view.status.screenshots_dir_resolved.clone(),
                            view.status.recordings_dir_resolved.clone(),
                        )
                    })
                    .ok()
                else {
                    break;
                };
                let status_cb = on_status.clone();
                let recent_cb = on_recent.clone();
                let (live_status, fresh_items, fresh_notes, fresh_tint, fresh_theme) = cx
                    .background_executor()
                    .spawn(async move {
                        let st = status_cb();
                        let items = recent_cb(&s_dir, &r_dir);
                        let notes = slate_core::note_store::list_sticky_notes();
                        let tint = slate_core::note_store::load_workspace().tint;
                        let theme = StudioTheme::detect_with_ui_scale();
                        (st, items, notes, tint, theme)
                    })
                    .await;
                let updated = this.update(cx, |view, cx| {
                    let mut changed = false;
                    let (rec, ls, voice, tray) = live_status;
                    if view.status.recording_active != rec
                        || view.status.longshot_active != ls
                        || view.status.voice_active != voice
                        || view.status.tray_running != tray
                    {
                        view.status.recording_active = rec;
                        view.status.longshot_active = ls;
                        view.status.voice_active = voice;
                        view.status.tray_running = tray;
                        changed = true;
                    }
                    if view.active_note_tint != fresh_tint {
                        view.active_note_tint = fresh_tint;
                        changed = true;
                    }
                    if view.apply_detected_theme(fresh_theme, cx) {
                        changed = true;
                    }
                    if view.sticky_notes != fresh_notes {
                        view.sticky_notes = fresh_notes;
                        if let Some(VaultSelection::Note(id)) = view.selected_vault.as_ref()
                            && !view.sticky_notes.iter().any(|n| &n.id == id)
                        {
                            view.selected_vault = None;
                        }
                        if let Some(VaultSelection::Note(id)) = view.pending_delete.as_ref()
                            && !view.sticky_notes.iter().any(|n| &n.id == id)
                        {
                            view.pending_delete = None;
                        }
                        changed = true;
                    }
                    let same_files =
                        view.status.recent_items.len() == fresh_items.len()
                            && view.status.recent_items.iter().zip(fresh_items.iter()).all(
                                |(a, b)| {
                                    a.path == b.path
                                        && a.modified_secs == b.modified_secs
                                        && a.size_bytes == b.size_bytes
                                },
                            );
                    if !same_files {
                        view.apply_refreshed_items(fresh_items, false, cx);
                        changed = true;
                    }
                    if changed {
                        cx.notify();
                    }
                });
                if updated.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn any_input_focused(&self, window: &Window, cx: &Context<Self>) -> bool {
        match self.route {
            Route::Stage => {
                self.gallery_search_input
                    .read(cx)
                    .focus_handle
                    .is_focused(window)
                    || self
                        .note_rename_input
                        .read(cx)
                        .focus_handle
                        .is_focused(window)
            }
            Route::ToolOcr => self
                .ocr_source_input
                .read(cx)
                .focus_handle
                .is_focused(window),
            Route::ToolQr => self
                .card_text_input
                .read(cx)
                .focus_handle
                .is_focused(window),
            Route::Settings => {
                self.new_tool_name_input
                    .read(cx)
                    .focus_handle
                    .is_focused(window)
                    || self
                        .new_tool_cmd_input
                        .read(cx)
                        .focus_handle
                        .is_focused(window)
            }
            Route::ToolColor => false,
        }
    }

    fn navigate(&mut self, route: Route, cx: &mut Context<Self>) {
        self.sync_theme_from_desktop(cx);
        self.route = route;
        self.confirm_reset = false;
        self.pending_delete = None;
        self.recording_hotkey = None;
        if route == Route::ToolColor {
            self.color_palette = color_history::load_history();
            if let Some(latest) = self.color_palette.first().copied() {
                self.active_color = latest;
            }
        } else if route == Route::Stage {
            self.refresh_sticky_notes();
        }
        cx.notify();
    }

    fn refresh_sticky_notes(&mut self) {
        self.sticky_notes = slate_core::note_store::list_sticky_notes();
        self.active_note_tint = slate_core::note_store::load_workspace().tint;
    }

    fn navigate_settings(&mut self, section: SettingsSection, cx: &mut Context<Self>) {
        self.sync_theme_from_desktop(cx);
        self.route = Route::Settings;
        self.settings_section = section;
        self.confirm_reset = false;
        self.pending_delete = None;
        self.recording_hotkey = None;
        cx.notify();
    }

    fn cycle_self_timer(&mut self, cx: &mut Context<Self>) {
        let next = next_self_timer_secs(self.config.self_timer_seconds);
        self.config.self_timer_seconds = next;
        let label = if next == 0 {
            "已设为即刻截图"
        } else {
            "已更新截图延时"
        };
        self.persist_change(label, cx);
    }

    fn dispatch_action(&mut self, action: HubAction, window: &mut Window, cx: &mut Context<Self>) {
        if action.is_detached() {
            self.dispatch_detached(action, cx);
            return;
        }
        if let Ok(mut slot) = self.selected_action.lock() {
            *slot = Some(action);
        }
        window.remove_window();
        cx.quit();
    }

    fn dispatch_detached(&mut self, action: HubAction, cx: &mut Context<Self>) {
        let cb = self.on_dispatch_detached.clone();
        let is_abort = matches!(action, HubAction::AbortSession(_));
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { cb(action) })
                .await;
            let _ = this.update(cx, |view, cx| match res {
                Ok(()) => {
                    if is_abort {
                        view.status.recording_active = false;
                        view.status.longshot_active = false;
                        view.set_toast(ToastState::Success("已结束当前会话".into()), true, cx);
                    }
                }
                Err(err) => {
                    view.set_toast(ToastState::Error(format!("启动失败: {err}")), true, cx);
                }
            });
        })
        .detach();
    }

    fn pick_and_edit_image(&mut self, cx: &mut Context<Self>) {
        let start_dir = self.status.screenshots_dir_resolved.clone();
        cx.spawn(async move |this, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move {
                    rfd::FileDialog::new()
                        .set_directory(&start_dir)
                        .add_filter(
                            "图片",
                            &[
                                "png", "jpg", "jpeg", "webp", "bmp", "gif", "tif", "tiff", "ico",
                            ],
                        )
                        .pick_file()
                })
                .await;
            if let Some(path) = picked {
                let _ = this.update(cx, |view, cx| {
                    view.dispatch_detached(HubAction::EditFile(path), cx);
                });
            }
        })
        .detach();
    }

    fn filtered_vault_entries(&self, cx: &Context<Self>) -> Vec<VaultEntry> {
        let query = self
            .gallery_search_input
            .read(cx)
            .content
            .trim()
            .to_lowercase();
        let include_media = match self.vault_filter {
            VaultFilter::All
            | VaultFilter::Favorites
            | VaultFilter::Images
            | VaultFilter::Videos => true,
            VaultFilter::Notes => false,
        };
        let include_notes = matches!(
            self.vault_filter,
            VaultFilter::All | VaultFilter::Favorites | VaultFilter::Notes
        );
        let mut entries = Vec::new();
        if include_media {
            for item in &self.status.recent_items {
                let kind_ok = match self.vault_filter {
                    VaultFilter::All => true,
                    VaultFilter::Favorites => self.favorites.is_media_favorited(&item.path),
                    VaultFilter::Images => item.kind == RecentKind::Image,
                    VaultFilter::Videos => item.kind == RecentKind::Video,
                    VaultFilter::Notes => false,
                };
                if kind_ok && (query.is_empty() || item.name.to_lowercase().contains(&query)) {
                    entries.push(VaultEntry::Media(item.clone()));
                }
            }
        }
        if include_notes {
            for note in &self.sticky_notes {
                if self.vault_filter == VaultFilter::Favorites
                    && !self.favorites.is_note_favorited(&note.id)
                {
                    continue;
                }
                let fmt_label = note_format_label(note.format_tag).to_lowercase();
                if query.is_empty()
                    || note.title.to_lowercase().contains(&query)
                    || note.content.to_lowercase().contains(&query)
                    || note.format_tag.to_lowercase().contains(&query)
                    || fmt_label.contains(&query)
                {
                    entries.push(VaultEntry::Note(note.clone()));
                }
            }
        }
        match self.vault_sort {
            VaultSort::Newest => {
                entries.sort_by(|a, b| {
                    b.updated_at()
                        .cmp(&a.updated_at())
                        .then_with(|| a.id_key().cmp(&b.id_key()))
                });
            }
            VaultSort::Largest => {
                entries.sort_by(|a, b| {
                    b.size_bytes()
                        .cmp(&a.size_bytes())
                        .then_with(|| a.id_key().cmp(&b.id_key()))
                });
            }
            VaultSort::Name => {
                entries.sort_by_key(VaultEntry::sort_name);
            }
        }
        entries
    }

    fn step_vault_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        let entries = self.filtered_vault_entries(cx);
        if entries.is_empty() {
            return;
        }
        let current = self
            .selected_vault
            .as_ref()
            .and_then(|sel| entries.iter().position(|e| &e.selection() == sel))
            .unwrap_or(0);
        let len = entries.len() as isize;
        let next = (current as isize + delta).clamp(0, len - 1) as usize;
        match entries[next].selection() {
            VaultSelection::Media(path) => self.select_recent_item(&path, cx),
            VaultSelection::Note(id) => self.select_note_item(&id, cx),
        }
    }

    fn load_missing_thumbnails(&mut self, cx: &mut Context<Self>) {
        let pending: Vec<(PathBuf, RecentKind, u64, u64)> = self
            .status
            .recent_items
            .iter()
            .filter(|item| {
                !self.thumbnails.contains_key(&item.path)
                    && !self.thumbs_loading.contains(&item.path)
            })
            .map(|item| {
                (
                    item.path.clone(),
                    item.kind,
                    item.modified_secs,
                    item.size_bytes,
                )
            })
            .collect();
        if pending.is_empty() {
            return;
        }
        for (p, _, _, _) in &pending {
            self.thumbs_loading.insert(p.clone());
        }
        cx.spawn(async move |this, cx| {
            for chunk in pending.chunks(4) {
                let tasks: Vec<_> = chunk
                    .iter()
                    .map(|(path, kind, mtime, bytes)| {
                        let p = path.clone();
                        let k = *kind;
                        let m = *mtime;
                        let sz = *bytes;
                        let task = cx
                            .background_executor()
                            .spawn(async move { load_or_build_thumbnail(&p, k, m, sz, 320, 200) });
                        (path.clone(), task)
                    })
                    .collect();
                let mut batch = Vec::with_capacity(tasks.len());
                let mut finished_paths = Vec::with_capacity(tasks.len());
                for (path, task) in tasks {
                    finished_paths.push(path.clone());
                    if let Some((rgba, render)) = task.await {
                        batch.push((path, rgba, render));
                    }
                }
                let ok = this
                    .update(cx, |view, cx| {
                        for p in finished_paths {
                            view.thumbs_loading.remove(&p);
                        }
                        if !batch.is_empty() {
                            for (path, rgba, render) in batch {
                                view.thumb_rgba.insert(path.clone(), rgba);
                                view.thumbnails.insert(path, render);
                            }
                            cx.notify();
                        }
                    })
                    .is_ok();
                if !ok {
                    break;
                }
            }
        })
        .detach();
    }

    fn ensure_preview_loaded(&mut self, path: &Path, cx: &mut Context<Self>) {
        let Some(item) = self.status.recent_items.iter().find(|i| i.path == path) else {
            return;
        };
        if self.previews.contains_key(path) || self.previews_loading.contains(path) {
            return;
        }
        let target = path.to_path_buf();
        let kind = item.kind;
        let decode_vid = self.on_decode_video_preview.clone();
        self.previews_loading.insert(target.clone());
        cx.spawn(async move |this, cx| {
            let p_bg = target.clone();
            let decoded = cx
                .background_executor()
                .spawn(async move {
                    match kind {
                        RecentKind::Image => {
                            slate_ui::renderer::decode_scaled_animated_render_image(&p_bg, 640, 420)
                                .or_else(|| {
                                    decode_scaled_image_rgba(&p_bg, 960, 640)
                                        .map(|rgba| rgba_to_render_image(&rgba))
                                })
                        }
                        RecentKind::Video => {
                            slate_ui::renderer::decode_scaled_animated_render_image(&p_bg, 640, 420)
                                .or_else(|| (decode_vid)(&p_bg, 640, 420))
                                .or_else(|| {
                                    extract_video_frame_rgba(&p_bg, 720)
                                        .map(|rgba| rgba_to_render_image(&rgba))
                                })
                        }
                    }
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.previews_loading.remove(&target);
                if let Some(img) = decoded {
                    view.previews.insert(target, img);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn open_media_lightbox(&mut self, path: &Path, cx: &mut Context<Self>) {
        let target = path.to_path_buf();
        self.lightbox_path = Some(target.clone());
        self.lightbox_image = self
            .previews
            .get(&target)
            .cloned()
            .or_else(|| self.thumbnails.get(&target).cloned());
        self.lightbox_loading = true;
        cx.notify();

        let decode_vid = self.on_decode_video_preview.clone();
        cx.spawn(async move |this, cx| {
            let p_bg = target.clone();
            let decoded = cx
                .background_executor()
                .spawn(async move {
                    slate_ui::renderer::decode_animated_render_image(&p_bg)
                        .or_else(|| (decode_vid)(&p_bg, 1080, 720))
                        .or_else(|| {
                            extract_video_frame_rgba(&p_bg, 1080)
                                .map(|rgba| rgba_to_render_image(&rgba))
                        })
                        .or_else(|| {
                            decode_scaled_image_rgba(&p_bg, 1280, 840)
                                .map(|rgba| rgba_to_render_image(&rgba))
                        })
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                if view.lightbox_path.as_deref() == Some(target.as_path()) {
                    view.lightbox_loading = false;
                    if let Some(img) = decoded {
                        view.lightbox_image = Some(img);
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn close_media_lightbox(&mut self, cx: &mut Context<Self>) {
        self.lightbox_path = None;
        self.lightbox_image = None;
        self.lightbox_loading = false;
        cx.notify();
    }

    fn select_recent_item(&mut self, path: &Path, cx: &mut Context<Self>) {
        self.selected_vault = Some(VaultSelection::Media(path.to_path_buf()));
        self.pending_delete = None;
        self.renaming_note_id = None;
        self.ensure_preview_loaded(path, cx);
        cx.notify();
    }

    fn select_note_item(&mut self, id: &str, cx: &mut Context<Self>) {
        self.selected_vault = Some(VaultSelection::Note(id.to_string()));
        self.pending_delete = None;
        if self.renaming_note_id.as_deref() != Some(id) {
            self.renaming_note_id = None;
        }
        cx.notify();
    }

    pub(super) fn start_rename_note(&mut self, id: &str, cx: &mut Context<Self>) {
        let existing_custom = slate_core::note_store::load_workspace()
            .tabs
            .into_iter()
            .find(|t| t.id == id)
            .and_then(|t| t.title)
            .unwrap_or_default();
        self.note_rename_input.update(cx, |ed, cx| {
            ed.reset(&existing_custom);
            cx.notify();
        });
        self.renaming_note_id = Some(id.to_string());
        self.focus_note_rename_pending = true;
        cx.notify();
    }

    pub(super) fn commit_rename_note(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.renaming_note_id.take() else {
            return;
        };
        let raw = self.note_rename_input.read(cx).content.clone();
        let trimmed = raw.trim();
        if slate_core::note_store::rename_sticky_tab(&id, Some(trimmed)) {
            let _ = slate_core::send_stage_ipc(&slate_core::StageIpcCommand::Reload);
            self.refresh_sticky_notes();
            self.set_toast(
                ToastState::Success(if trimmed.is_empty() {
                    "已恢复默认标题".into()
                } else {
                    "已重命名便贴".into()
                }),
                true,
                cx,
            );
        } else {
            self.set_toast(ToastState::Error("重命名便贴失败".into()), true, cx);
        }
    }

    pub(super) fn cancel_rename_note(&mut self, cx: &mut Context<Self>) {
        if self.renaming_note_id.take().is_some() {
            cx.notify();
        }
    }

    fn apply_refreshed_items(
        &mut self,
        items: Vec<HubRecentItem>,
        notify_toast: bool,
        cx: &mut Context<Self>,
    ) {
        let keep: HashSet<PathBuf> = items.iter().map(|i| i.path.clone()).collect();
        self.thumbnails.retain(|p, _| keep.contains(p));
        self.thumb_rgba.retain(|p, _| keep.contains(p));
        self.thumbs_loading.retain(|p| keep.contains(p));
        self.previews.retain(|p, _| keep.contains(p));
        self.previews_loading.retain(|p| keep.contains(p));
        self.pending_delete = self.pending_delete.take().filter(|sel| match sel {
            VaultSelection::Media(p) => keep.contains(p),
            VaultSelection::Note(id) => self.sticky_notes.iter().any(|n| &n.id == id),
        });
        if let Some(VaultSelection::Media(p)) = self.selected_vault.as_ref()
            && !keep.contains(p)
        {
            self.selected_vault = None;
        }
        if self.selected_vault.is_none() {
            self.selected_vault = items
                .first()
                .map(|i| VaultSelection::Media(i.path.clone()))
                .or_else(|| {
                    self.sticky_notes
                        .first()
                        .map(|n| VaultSelection::Note(n.id.clone()))
                });
        }
        self.status.recent_items = items;
        self.load_missing_thumbnails(cx);
        if let Some(VaultSelection::Media(sel)) = self.selected_vault.clone() {
            self.ensure_preview_loaded(&sel, cx);
        }
        if notify_toast {
            self.set_toast(ToastState::Success("已刷新舞台".to_string()), true, cx);
        } else {
            cx.notify();
        }
    }

    fn refresh_recent_items(&mut self, notify_toast: bool, cx: &mut Context<Self>) {
        self.refresh_sticky_notes();
        let refresh = self.on_refresh_recent.clone();
        let s_dir = self.status.screenshots_dir_resolved.clone();
        let r_dir = self.status.recordings_dir_resolved.clone();
        cx.spawn(async move |this, cx| {
            let items = cx
                .background_executor()
                .spawn(async move { refresh(&s_dir, &r_dir) })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.apply_refreshed_items(items, notify_toast, cx);
            });
        })
        .detach();
    }

    fn copy_recent_image(&mut self, path: &Path, cx: &mut Context<Self>) {
        let copy_cb = self.on_copy_image.clone();
        let target = path.to_path_buf();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { copy_cb(&target) })
                .await;
            let _ = this.update(cx, |view, cx| match res {
                Ok(()) => view.set_toast(ToastState::Success("图片已复制".to_string()), true, cx),
                Err(err) => view.set_toast(ToastState::Error(format!("复制失败: {err}")), true, cx),
            });
        })
        .detach();
    }

    fn copy_recent_file_uri(&mut self, path: &Path, cx: &mut Context<Self>) {
        match slate_ui::clipboard::copy_file_uri_to_clipboard(path) {
            Ok(()) => self.set_toast(
                ToastState::Success("文件已复制到剪贴板".to_string()),
                true,
                cx,
            ),
            Err(err) => self.set_toast(ToastState::Error(format!("复制文件失败: {err}")), true, cx),
        }
    }

    fn drag_recent_file(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        // Use pre-decoded in-memory RGBA thumbnail so drag-start never blocks on disk I/O.
        let preview_rgba = self.thumb_rgba.get(path).map(|arc| arc.as_ref());
        if !drag::begin_file_drag(window, path, preview_rgba) {
            self.set_toast(
                ToastState::Error("当前会话未启动拖拽".to_string()),
                true,
                cx,
            );
        }
    }

    fn delete_recent_item(&mut self, path: &Path, cx: &mut Context<Self>) {
        let target_sel = VaultSelection::Media(path.to_path_buf());
        if self.pending_delete.as_ref() != Some(&target_sel) {
            self.pending_delete = Some(target_sel);
            cx.notify();
            return;
        }
        self.pending_delete = None;
        let del_cb = self.on_delete_file.clone();
        let target = path.to_path_buf();
        cx.spawn(async move |this, cx| {
            let target_bg = target.clone();
            let res = cx
                .background_executor()
                .spawn(async move { del_cb(&target_bg) })
                .await;
            let _ = this.update(cx, |view, cx| match res {
                Ok(()) => {
                    view.status.recent_items.retain(|i| i.path != target);
                    view.thumbnails.remove(&target);
                    view.thumb_rgba.remove(&target);
                    view.previews.remove(&target);
                    if view.favorites.remove_media(&target) {
                        let _ = slate_core::save_favorites(&view.favorites);
                    }
                    if view.lightbox_path.as_deref() == Some(target.as_path()) {
                        view.lightbox_path = None;
                        view.lightbox_image = None;
                        view.lightbox_loading = false;
                    }
                    if view.selected_vault.as_ref() == Some(&VaultSelection::Media(target)) {
                        view.selected_vault = view
                            .status
                            .recent_items
                            .first()
                            .map(|i| VaultSelection::Media(i.path.clone()))
                            .or_else(|| {
                                view.sticky_notes
                                    .first()
                                    .map(|n| VaultSelection::Note(n.id.clone()))
                            });
                        if let Some(VaultSelection::Media(next_sel)) = view.selected_vault.clone() {
                            view.ensure_preview_loaded(&next_sel, cx);
                        }
                    }
                    view.set_toast(ToastState::Success("已删除文件".to_string()), true, cx);
                }
                Err(err) => {
                    view.set_toast(ToastState::Error(format!("删除失败: {err}")), true, cx);
                }
            });
        })
        .detach();
    }

    fn delete_note_item(&mut self, id: &str, cx: &mut Context<Self>) {
        let target_sel = VaultSelection::Note(id.to_string());
        if self.pending_delete.as_ref() != Some(&target_sel) {
            self.pending_delete = Some(target_sel);
            cx.notify();
            return;
        }
        self.pending_delete = None;
        if slate_core::note_store::remove_sticky_tab(id) {
            if self.favorites.remove_note(id) {
                let _ = slate_core::save_favorites(&self.favorites);
            }
            self.refresh_sticky_notes();
            if self.selected_vault.as_ref() == Some(&target_sel) {
                self.selected_vault = self
                    .sticky_notes
                    .first()
                    .map(|n| VaultSelection::Note(n.id.clone()))
                    .or_else(|| {
                        self.status
                            .recent_items
                            .first()
                            .map(|i| VaultSelection::Media(i.path.clone()))
                    });
                if let Some(VaultSelection::Media(p)) = self.selected_vault.clone() {
                    self.ensure_preview_loaded(&p, cx);
                }
            }
            self.set_toast(ToastState::Success("已删除便贴".into()), true, cx);
        } else {
            self.set_toast(ToastState::Error("删除便贴失败".into()), true, cx);
        }
    }

    pub(super) fn toggle_media_favorite(&mut self, path: &Path, cx: &mut Context<Self>) {
        let added = self.favorites.toggle_media(path);
        let _ = slate_core::save_favorites(&self.favorites);
        self.set_toast(
            ToastState::Success(if added {
                "已收藏（定时清理将保留）".into()
            } else {
                "已取消收藏".into()
            }),
            true,
            cx,
        );
    }

    pub(super) fn toggle_note_favorite(&mut self, id: &str, cx: &mut Context<Self>) {
        let added = self.favorites.toggle_note(id);
        let _ = slate_core::save_favorites(&self.favorites);
        self.set_toast(
            ToastState::Success(if added {
                "已收藏便贴".into()
            } else {
                "已取消收藏".into()
            }),
            true,
            cx,
        );
    }

    pub(super) fn run_cleanup_now(&mut self, cx: &mut Context<Self>) {
        let cb = self.on_run_cleanup.clone();
        let days = self.config.auto_cleanup_days.max(1);
        cx.spawn(async move |this, cx| {
            let report = cx
                .background_executor()
                .spawn(async move { cb(days) })
                .await;
            let _ = this.update(cx, |view, cx| {
                if report.removed_files > 0 {
                    view.refresh_recent_items(false, cx);
                    let mb = report.freed_bytes as f64 / (1024.0 * 1024.0);
                    view.set_toast(
                        ToastState::Success(format!(
                            "已清理 {} 项（释放 {:.1} MB）",
                            report.removed_files, mb
                        )),
                        true,
                        cx,
                    );
                } else {
                    view.set_toast(
                        ToastState::Success("暂无超期未收藏的历史文件".into()),
                        true,
                        cx,
                    );
                }
            });
        })
        .detach();
    }

    // -------------------------------------------------------------------------
    // OCR & Translation Actions
    // -------------------------------------------------------------------------

    fn set_ocr_source(
        &mut self,
        source_label: Option<String>,
        text: String,
        cx: &mut Context<Self>,
    ) {
        self.ocr_source_label = source_label;
        self.ocr_translated = None;
        self.ocr_translate_error = None;
        self.ocr_source_input.update(cx, |ed, cx| {
            ed.reset(&text);
            cx.notify();
        });
        cx.notify();
    }

    fn sync_ocr_input_changed(&mut self, cx: &mut Context<Self>) {
        let content = self.ocr_source_input.read(cx).content.clone();
        if content.trim().is_empty() {
            self.ocr_source_label = None;
            self.ocr_translated = None;
            self.ocr_translate_error = None;
        } else {
            self.ocr_source_label = Some("手动输入".to_string());
        }
        cx.notify();
    }

    fn clear_ocr_workspace(&mut self, cx: &mut Context<Self>) {
        self.ocr_auto_translate_after_ocr = false;
        self.set_ocr_source(None, String::new(), cx);
        self.set_toast(ToastState::Idle, false, cx);
    }

    fn start_in_app_ocr_path(&mut self, path: &Path, cx: &mut Context<Self>) {
        if self.ocr_busy {
            return;
        }
        let source_name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("图片")
            .to_string();
        let target = path.to_path_buf();
        let prefs = self.config.ocr.clone();
        self.ocr_busy = true;
        self.ocr_auto_translate_after_ocr = false;
        self.ocr_source_label = Some(source_name);
        self.ocr_translated = None;
        self.ocr_translate_error = None;
        self.route = Route::ToolOcr;
        self.set_toast(ToastState::Success("正在识别文字…".to_string()), false, cx);

        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let rgba = image::open(&target)?.to_rgba8();
                    ocr::recognize_image_with_prefs(&rgba, &prefs)
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.apply_ocr_outcome(result, cx);
            });
        })
        .detach();
    }

    fn start_clipboard_image_ocr(
        &mut self,
        bytes: Vec<u8>,
        auto_translate: bool,
        cx: &mut Context<Self>,
    ) {
        let prefs = self.config.ocr.clone();
        self.ocr_busy = true;
        self.ocr_auto_translate_after_ocr = auto_translate;
        self.ocr_source_label = Some("剪贴板图片".to_string());
        self.ocr_translated = None;
        self.ocr_translate_error = None;
        self.route = Route::ToolOcr;
        self.set_toast(
            ToastState::Success("正在识别剪贴板图片…".to_string()),
            false,
            cx,
        );

        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let rgba = image::load_from_memory(&bytes)?.to_rgba8();
                    ocr::recognize_image_with_prefs(&rgba, &prefs)
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.apply_ocr_outcome(result, cx);
            });
        })
        .detach();
    }

    fn start_in_app_ocr_clipboard(&mut self, cx: &mut Context<Self>) {
        if self.ocr_busy {
            return;
        }
        if let Some(bytes) = slate_ui::clipboard::read_image_from_clipboard() {
            self.start_clipboard_image_ocr(bytes, false, cx);
            return;
        }

        if let Some(text) = slate_ui::clipboard::read_text_from_clipboard() {
            let trimmed = text.trim().to_string();
            if !trimmed.is_empty() {
                self.route = Route::ToolOcr;
                self.set_ocr_source(Some("剪贴板文本".to_string()), trimmed, cx);
                self.set_toast(
                    ToastState::Success("已载入剪贴板文字".to_string()),
                    true,
                    cx,
                );
                return;
            }
        }

        self.set_toast(
            ToastState::Error("剪贴板中没有图片或文字".to_string()),
            true,
            cx,
        );
    }

    fn pick_and_ocr_file(&mut self, cx: &mut Context<Self>) {
        let start_dir = self.status.screenshots_dir_resolved.clone();
        cx.spawn(async move |this, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move {
                    rfd::FileDialog::new()
                        .set_directory(&start_dir)
                        .add_filter(
                            "图片",
                            &["png", "jpg", "jpeg", "webp", "bmp", "tif", "tiff"],
                        )
                        .pick_file()
                })
                .await;
            if let Some(path) = picked {
                let _ = this.update(cx, |view, cx| {
                    view.start_in_app_ocr_path(&path, cx);
                });
            }
        })
        .detach();
    }

    fn apply_ocr_outcome(&mut self, result: anyhow::Result<Vec<String>>, cx: &mut Context<Self>) {
        self.ocr_busy = false;
        let auto_translate = std::mem::take(&mut self.ocr_auto_translate_after_ocr);
        self.refresh_ocr_installed();
        match result {
            Ok(lines) if lines.is_empty() => {
                self.ocr_source_input.update(cx, |ed, cx| {
                    ed.reset("");
                    cx.notify();
                });
                self.set_toast(ToastState::Success("未检测到文字".to_string()), true, cx);
            }
            Ok(lines) => {
                let joined = lines.join("\n");
                if !auto_translate {
                    let _ = slate_ui::clipboard::copy_text_to_clipboard(&joined);
                }
                let source_label = self.ocr_source_label.clone();
                self.set_ocr_source(source_label, joined.clone(), cx);
                if auto_translate {
                    self.run_translation_for(joined, cx);
                    return;
                }
                self.set_toast(
                    ToastState::Success("识别完成并已复制原文".to_string()),
                    true,
                    cx,
                );
            }
            Err(err) => {
                self.set_toast(ToastState::Error(format!("识别失败: {err}")), true, cx);
            }
        }
    }

    fn translate_ocr_content(&mut self, cx: &mut Context<Self>) {
        if self.ocr_translating {
            return;
        }
        let source = self.ocr_source_input.read(cx).content.trim().to_string();
        if source.is_empty() {
            self.set_toast(
                ToastState::Error("请先输入原文，或点击「导入剪贴板」".to_string()),
                true,
                cx,
            );
            return;
        }
        self.run_translation_for(source, cx);
    }

    fn run_translation_for(&mut self, source: String, cx: &mut Context<Self>) {
        let direction = self.ocr_translate_dir;
        self.ocr_translating = true;
        self.ocr_translate_error = None;
        self.set_toast(ToastState::Success("正在翻译…".to_string()), false, cx);

        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { ocr::translate_text_with_direction(&source, direction) })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.ocr_translating = false;
                match result {
                    Ok(res) => {
                        view.ocr_translated = Some(res);
                        view.ocr_translate_error = None;
                        view.set_toast(ToastState::Success("翻译完成".to_string()), true, cx);
                    }
                    Err(err) => {
                        let msg = err.to_string();
                        view.ocr_translate_error = Some(msg.clone());
                        view.set_toast(ToastState::Error(format!("翻译失败: {msg}")), true, cx);
                    }
                }
            });
        })
        .detach();
    }

    fn swap_translation_to_source(&mut self, cx: &mut Context<Self>) {
        let Some(res) = self.ocr_translated.clone() else {
            return;
        };
        if self.ocr_translate_dir != TranslateDirection::Auto {
            self.ocr_translate_dir = match res.target_lang {
                "zh" => TranslateDirection::ToEn,
                _ => TranslateDirection::ToZh,
            };
        }
        self.set_ocr_source(Some("译文回填".to_string()), res.text, cx);
    }

    // -------------------------------------------------------------------------
    // Color & Palette Actions
    // -------------------------------------------------------------------------

    fn select_palette_color(&mut self, rgb_val: [u8; 3], cx: &mut Context<Self>) {
        self.active_color = rgb_val;
        let hex = color_history::format_hex(rgb_val);
        let _ = slate_ui::clipboard::copy_text_to_clipboard(&hex);
        self.set_toast(ToastState::Success(format!("已复制 {hex}")), true, cx);
    }

    fn copy_active_color_format(&mut self, fmt: ColorFormat, cx: &mut Context<Self>) {
        let formatted = format_color(self.active_color, fmt);
        let _ = slate_ui::clipboard::copy_text_to_clipboard(&formatted);
        self.set_toast(ToastState::Success(format!("已复制 {formatted}")), true, cx);
    }

    fn remove_palette_color(&mut self, rgb_val: [u8; 3], cx: &mut Context<Self>) {
        self.color_palette = color_history::remove_color(rgb_val);
        if self.active_color == rgb_val {
            self.active_color = self
                .color_palette
                .first()
                .copied()
                .unwrap_or_else(|| hex_rgb_to_array(self.theme.accent));
        }
        cx.notify();
    }

    fn clear_palette(&mut self, cx: &mut Context<Self>) {
        color_history::clear_history();
        self.color_palette.clear();
        self.set_toast(ToastState::Success("已清空色板".to_string()), true, cx);
    }

    // -------------------------------------------------------------------------
    // QR Code & Note Card Actions
    // -------------------------------------------------------------------------

    fn open_in_card_page(
        &mut self,
        mode: CardMode,
        text: &str,
        decoded_banner: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.card_mode = mode;
        self.card_decoded_qr = decoded_banner;
        self.card_text_input.update(cx, |ed, _| ed.reset(text));
        self.route = Route::ToolQr;
        self.rebuild_card_preview(cx);
    }

    fn rebuild_card_preview(&mut self, cx: &mut Context<Self>) {
        let raw = self.card_text_input.read(cx).content.trim().to_string();
        if raw.is_empty() {
            self.card_preview_rgba = None;
            self.card_preview_img = None;
            self.card_preview_error = None;
            cx.notify();
            return;
        }
        match self.card_mode {
            CardMode::QrCode => match qr::encode_qr_card(&raw) {
                Ok(rgba) => {
                    self.card_preview_img = Some(rgba_to_render_image(&rgba));
                    self.card_preview_rgba = Some(rgba);
                    self.card_preview_error = None;
                }
                Err(err) => {
                    self.card_preview_img = None;
                    self.card_preview_rgba = None;
                    self.card_preview_error = Some(format!("{err}"));
                }
            },
            CardMode::TextNote => {
                let rgba = render_text_card(&raw);
                self.card_preview_img = Some(rgba_to_render_image(&rgba));
                self.card_preview_rgba = Some(rgba);
                self.card_preview_error = None;
            }
        }
        cx.notify();
    }

    fn load_clipboard_into_card(&mut self, cx: &mut Context<Self>) {
        if let Some(clip) = slate_ui::clipboard::read_text_from_clipboard() {
            let trimmed = clip.trim().to_string();
            if !trimmed.is_empty() {
                self.card_text_input.update(cx, |ed, _| ed.reset(&trimmed));
                self.card_decoded_qr = None;
                self.rebuild_card_preview(cx);
                self.set_toast(
                    ToastState::Success("已载入剪贴板文本".to_string()),
                    true,
                    cx,
                );
                return;
            }
        }
        self.set_toast(
            ToastState::Error("剪贴板中没有文本内容".to_string()),
            true,
            cx,
        );
    }

    fn pick_and_scan_qr_file(&mut self, cx: &mut Context<Self>) {
        let start_dir = self.status.screenshots_dir_resolved.clone();
        cx.spawn(async move |this, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move {
                    rfd::FileDialog::new()
                        .set_directory(&start_dir)
                        .add_filter(
                            "图片",
                            &["png", "jpg", "jpeg", "webp", "bmp", "tif", "tiff"],
                        )
                        .pick_file()
                })
                .await;
            if let Some(path) = picked {
                let _ = this.update(cx, |view, cx| {
                    view.scan_qr_from_file(&path, cx);
                });
            }
        })
        .detach();
    }

    fn scan_qr_from_file(&mut self, path: &Path, cx: &mut Context<Self>) {
        let target = path.to_path_buf();
        self.set_toast(
            ToastState::Success("正在解析二维码…".to_string()),
            false,
            cx,
        );

        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let rgba = image::open(&target)?.to_rgba8();
                    qr::decode_image(&rgba)
                })
                .await;
            let _ = this.update(cx, |view, cx| match result {
                Ok(Some(decoded)) => {
                    let _ = slate_ui::clipboard::copy_text_to_clipboard(&decoded);
                    view.open_in_card_page(CardMode::QrCode, &decoded, Some(decoded.clone()), cx);
                    view.set_toast(ToastState::Success("已解码并复制".to_string()), true, cx);
                }
                Ok(None) => {
                    view.set_toast(
                        ToastState::Error("图片中未检测到二维码".to_string()),
                        true,
                        cx,
                    );
                }
                Err(err) => {
                    view.set_toast(ToastState::Error(format!("扫码失败: {err}")), true, cx);
                }
            });
        })
        .detach();
    }

    fn copy_card_preview(&mut self, cx: &mut Context<Self>) {
        let Some(rgba) = &self.card_preview_rgba else {
            self.set_toast(
                ToastState::Error("请先输入内容生成卡片".to_string()),
                true,
                cx,
            );
            return;
        };
        match slate_ui::clipboard::copy_to_clipboard(rgba) {
            Ok(()) => self.set_toast(ToastState::Success("卡片图片已复制".to_string()), true, cx),
            Err(err) => self.set_toast(ToastState::Error(format!("复制失败: {err}")), true, cx),
        }
    }

    fn save_card_preview(&mut self, cx: &mut Context<Self>) {
        let Some(rgba) = self.card_preview_rgba.clone() else {
            self.set_toast(
                ToastState::Error("请先输入内容生成卡片".to_string()),
                true,
                cx,
            );
            return;
        };
        let out_dir = self.status.screenshots_dir_resolved.clone();
        self.set_toast(ToastState::Success("正在保存卡片…".to_string()), false, cx);
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let png_bytes = slate_kernels::codec::encode_png_auto(
                        rgba.as_raw(),
                        rgba.width(),
                        rgba.height(),
                        image::codecs::png::CompressionType::Default,
                        image::codecs::png::FilterType::Adaptive,
                    )?;
                    let saved = slate_ui::image_save::save_png(&png_bytes, &out_dir)?;
                    Ok::<PathBuf, anyhow::Error>(saved)
                })
                .await;
            let _ = this.update(cx, |view, cx| match res {
                Ok(saved) => {
                    let name = saved
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("card.png")
                        .to_string();
                    view.selected_vault = Some(VaultSelection::Media(saved.clone()));
                    view.refresh_recent_items(false, cx);
                    view.set_toast(ToastState::Success(format!("已保存 {name}")), true, cx);
                }
                Err(err) => {
                    view.set_toast(ToastState::Error(format!("保存失败: {err}")), true, cx);
                }
            });
        })
        .detach();
    }

    // -------------------------------------------------------------------------
    // Settings & Offline Model Management
    // -------------------------------------------------------------------------

    fn set_hotkey_value(
        &mut self,
        target: HotkeyTarget,
        value: String,
        label: &str,
        cx: &mut Context<Self>,
    ) {
        match target {
            HotkeyTarget::Capture => self.config.hotkeys_capture = value,
            HotkeyTarget::Record => self.config.hotkeys_record = value,
            HotkeyTarget::Longshot => self.config.hotkeys_longshot = value,
            HotkeyTarget::Ocr => self.config.hotkeys_ocr = value,
        }
        self.persist_change(label, cx);
    }

    fn handle_hotkey_record_key(
        &mut self,
        target: HotkeyTarget,
        ev: &KeyDownEvent,
        cx: &mut Context<Self>,
    ) {
        let mods = &ev.keystroke.modifiers;
        let key = ev.keystroke.key.as_str();
        let has_mod = mods.control || mods.alt || mods.shift || mods.platform;
        if !has_mod && matches!(key, "escape" | "Escape") {
            self.recording_hotkey = None;
            cx.notify();
            return;
        }
        if let Some(spec) =
            key_event_to_hotkey_spec(key, mods.control, mods.alt, mods.shift, mods.platform)
        {
            self.recording_hotkey = None;
            let toast = if cfg!(target_os = "windows") {
                format!("已设为 {}", format_hotkey_display(&spec))
            } else {
                format!("已设为 {}（重启托盘生效）", format_hotkey_display(&spec))
            };
            self.set_hotkey_value(target, spec, &toast, cx);
        }
    }

    fn persist_change(&mut self, label: &str, cx: &mut Context<Self>) {
        self.confirm_reset = false;
        match (self.on_save)(&self.config) {
            Ok(()) => self.set_toast(ToastState::Success(label.to_string()), true, cx),
            Err(err) => self.set_toast(ToastState::Error(err.to_string()), true, cx),
        }
    }

    fn add_external_tool(&mut self, cx: &mut Context<Self>) {
        let name = self
            .new_tool_name_input
            .read(cx)
            .content
            .trim()
            .to_ascii_lowercase();
        let command = self.new_tool_cmd_input.read(cx).content.trim().to_string();
        if name.is_empty() || command.is_empty() {
            self.set_toast(ToastState::Error("需填名称与命令".to_string()), true, cx);
            return;
        }
        self.config
            .external
            .insert(name.clone(), HubExternalTool { command });
        self.new_tool_name_input.update(cx, |ed, _| ed.reset(""));
        self.new_tool_cmd_input.update(cx, |ed, _| ed.reset(""));
        self.persist_change(&format!("已添加 {name}"), cx);
    }

    fn delete_external_tool(&mut self, name: &str, cx: &mut Context<Self>) {
        self.config.external.remove(name);
        self.persist_change(&format!("已删除 {name}"), cx);
    }

    fn reset_to_defaults(&mut self, cx: &mut Context<Self>) {
        if !self.confirm_reset {
            self.confirm_reset = true;
            cx.notify();
            return;
        }
        let preserved_external = self.config.external.clone();
        self.config = self.default_config.clone();
        self.config.external = preserved_external;
        self.active_note_tint = self.config.stage.note_tint();
        self.refresh_ocr_installed();
        self.persist_change("已恢复默认", cx);
    }

    fn is_preset_cached_installed(&self, preset: OcrModelPreset) -> bool {
        self.ocr_installed[preset.cache_index()]
    }

    fn refresh_ocr_installed(&mut self) {
        self.ocr_installed = [
            ocr::is_preset_installed(OcrModelPreset::V6Medium),
            ocr::is_preset_installed(OcrModelPreset::V6Small),
            ocr::is_preset_installed(OcrModelPreset::V6Tiny),
        ];
        self.status.ocr_available = ocr::is_available_for(&self.config.ocr);
    }

    fn move_ocr_preset(&mut self, index: usize, delta: isize, cx: &mut Context<Self>) {
        let mut order = self.config.ocr.ordered_all_presets();
        let target = index as isize + delta;
        if target < 0 || target as usize >= order.len() || index >= order.len() {
            return;
        }
        order.swap(index, target as usize);
        self.config.ocr.model_priority = order.iter().map(|p| p.id().to_string()).collect();
        self.config.ocr.sanitize();
        self.refresh_ocr_installed();
        self.persist_change("已更新 OCR 优先级", cx);

        let top = self.config.ocr.primary_preset();
        if self.config.ocr.auto_download && !self.is_preset_cached_installed(top) {
            self.download_ocr_preset(top, cx);
        }
    }

    fn toggle_ocr_auto_download(&mut self, cx: &mut Context<Self>) {
        self.config.ocr.auto_download = !self.config.ocr.auto_download;
        self.refresh_ocr_installed();
        self.persist_change("已保存", cx);

        let top = self.config.ocr.primary_preset();
        if self.config.ocr.auto_download && !self.is_preset_cached_installed(top) {
            self.download_ocr_preset(top, cx);
        }
    }

    fn toggle_ocr_open_result_window(&mut self, cx: &mut Context<Self>) {
        self.config.ocr.open_result_window = !self.config.ocr.open_result_window;
        self.persist_change("已保存", cx);
    }

    fn download_ocr_preset(&mut self, preset: OcrModelPreset, cx: &mut Context<Self>) {
        if self.ocr_downloading.is_some() {
            self.set_toast(
                ToastState::Success("已有模型正在下载，请稍候".to_string()),
                true,
                cx,
            );
            return;
        }
        self.ocr_downloading = Some(preset);
        self.set_toast(
            ToastState::Success(format!("正在下载 {}…", preset.label())),
            false,
            cx,
        );

        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { ocr::download_preset(preset) })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.ocr_downloading = None;
                view.refresh_ocr_installed();
                match result {
                    Ok(_) => {
                        view.set_toast(
                            ToastState::Success(format!("已下载 {}", preset.label())),
                            true,
                            cx,
                        );
                    }
                    Err(err) => {
                        view.set_toast(ToastState::Error(format!("下载失败: {err}")), true, cx);
                    }
                }
            });
        })
        .detach();
    }

    fn delete_ocr_preset(&mut self, preset: OcrModelPreset, cx: &mut Context<Self>) {
        self.confirm_delete_ocr = None;
        match ocr::delete_preset_files(preset) {
            Ok(()) => {
                self.refresh_ocr_installed();
                self.set_toast(
                    ToastState::Success(format!("已删除 {}", preset.label())),
                    true,
                    cx,
                );
            }
            Err(err) => {
                self.set_toast(ToastState::Error(format!("删除失败: {err}")), true, cx);
            }
        }
    }

    fn is_asr_cached_installed(&self, lang: AsrLanguage) -> bool {
        self.asr_installed[lang.cache_index()]
    }

    fn refresh_asr_installed(&mut self) {
        self.asr_installed = [
            asr::is_language_installed(AsrLanguage::Zh),
            asr::is_language_installed(AsrLanguage::En),
            asr::is_language_installed(AsrLanguage::Yue),
        ];
    }

    fn toggle_voice_auto_download(&mut self, cx: &mut Context<Self>) {
        self.config.voice.auto_download = !self.config.voice.auto_download;
        self.persist_change("已保存", cx);
    }

    fn download_asr_language(&mut self, lang: AsrLanguage, cx: &mut Context<Self>) {
        if self.asr_downloading.is_some() {
            self.set_toast(
                ToastState::Success("已有语音模型正在下载，请稍候".to_string()),
                true,
                cx,
            );
            return;
        }
        self.asr_downloading = Some(lang);
        self.set_toast(
            ToastState::Success(format!("正在下载 {}…", lang.label())),
            false,
            cx,
        );

        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { asr::download_language(lang) })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.asr_downloading = None;
                view.refresh_asr_installed();
                match result {
                    Ok(_) => {
                        view.set_toast(
                            ToastState::Success(format!("已下载 {}", lang.label())),
                            true,
                            cx,
                        );
                    }
                    Err(err) => {
                        view.set_toast(ToastState::Error(format!("下载失败: {err}")), true, cx);
                    }
                }
            });
        })
        .detach();
    }

    fn delete_asr_language(&mut self, lang: AsrLanguage, cx: &mut Context<Self>) {
        self.confirm_delete_asr = None;
        match asr::delete_language_files(lang) {
            Ok(()) => {
                self.refresh_asr_installed();
                self.set_toast(
                    ToastState::Success(format!("已删除 {}", lang.label())),
                    true,
                    cx,
                );
            }
            Err(err) => {
                self.set_toast(ToastState::Error(format!("删除失败: {err}")), true, cx);
            }
        }
    }
}

impl Render for HubView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        window.set_rem_size(px(self.theme.rem_size_px()));
        if self.blur_search_pending {
            self.blur_search_pending = false;
            self.focus_handle.focus(window);
        } else if self.focus_search_pending {
            self.focus_search_pending = false;
            self.gallery_search_input
                .read(cx)
                .focus_handle
                .focus(window);
        } else if self.focus_note_rename_pending {
            self.focus_note_rename_pending = false;
            self.note_rename_input.read(cx).focus_handle.focus(window);
        } else if !self.any_input_focused(window, cx) && !self.focus_handle.is_focused(window) {
            self.focus_handle.focus(window);
        }

        let viewport_w = f32::from(window.viewport_size().width);
        let t = &self.theme;

        div()
            .relative()
            .track_focus(&self.focus_handle)
            .size_full()
            .bg(rgb(t.bg_canvas))
            .flex()
            .flex_row()
            .overflow_hidden()
            .on_mouse_move(cx.listener(|this, ev: &gpui::MouseMoveEvent, window, _| {
                let Some(origin) = this.titlebar_drag_origin else {
                    return;
                };
                if ev.pressed_button != Some(MouseButton::Left) {
                    this.titlebar_drag_origin = None;
                    return;
                }
                if (ev.position.x - origin.x).abs() > px(5.0)
                    || (ev.position.y - origin.y).abs() > px(5.0)
                {
                    this.titlebar_drag_origin = None;
                    window.start_window_move();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, _| {
                    this.titlebar_drag_origin = None;
                }),
            )
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                if let Some(target) = this.recording_hotkey {
                    cx.stop_propagation();
                    this.handle_hotkey_record_key(target, ev, cx);
                    return;
                }
                let mods = &ev.keystroke.modifiers;
                let key = ev.keystroke.key.as_str();
                // Global `Ctrl+K` / `Cmd+K` focuses Stage search from any route.
                if (mods.control || mods.platform) && !mods.alt && matches!(key, "k" | "K") {
                    cx.stop_propagation();
                    if this.route != Route::Stage {
                        this.navigate(Route::Stage, cx);
                    }
                    this.focus_search_pending = true;
                    cx.notify();
                    return;
                }
                if this.any_input_focused(window, cx)
                    || window.focused(cx).is_some_and(|h| h != this.focus_handle)
                {
                    return;
                }
                if mods.control || mods.alt || mods.platform {
                    return;
                }
                match key {
                    "escape" | "Escape" => {
                        if this.lightbox_path.is_some() {
                            this.close_media_lightbox(cx);
                        } else if this.confirm_reset
                            || this.pending_delete.is_some()
                            || this.confirm_delete_ocr.is_some()
                            || this.confirm_delete_asr.is_some()
                        {
                            this.confirm_reset = false;
                            this.pending_delete = None;
                            this.confirm_delete_ocr = None;
                            this.confirm_delete_asr = None;
                            cx.notify();
                        } else if this.route == Route::Stage
                            && !this.gallery_search_input.read(cx).content.is_empty()
                        {
                            this.gallery_search_input.update(cx, |ed, _| ed.reset(""));
                            cx.notify();
                        } else {
                            window.remove_window();
                            cx.quit();
                        }
                    }
                    "/" => {
                        cx.stop_propagation();
                        if this.route != Route::Stage {
                            this.navigate(Route::Stage, cx);
                        }
                        this.focus_search_pending = true;
                        cx.notify();
                    }
                    "1" => this.navigate(Route::Stage, cx),
                    "2" => this.navigate(Route::ToolOcr, cx),
                    "3" => this.navigate(Route::ToolColor, cx),
                    "4" => this.navigate(Route::ToolQr, cx),
                    "5" => this.navigate(Route::Settings, cx),
                    "s" | "S" => {
                        let secs = this.config.self_timer_seconds;
                        let act = if secs == 0 {
                            HubAction::SmartCapture
                        } else {
                            HubAction::SmartCaptureDelayed(secs)
                        };
                        this.dispatch_action(act, window, cx);
                    }
                    "space" if this.route == Route::Stage => {
                        let secs = this.config.self_timer_seconds;
                        let act = if secs == 0 {
                            HubAction::SmartCapture
                        } else {
                            HubAction::SmartCaptureDelayed(secs)
                        };
                        this.dispatch_action(act, window, cx);
                    }
                    "r" | "R" => this.dispatch_action(HubAction::Record, window, cx),
                    "l" | "L" => this.dispatch_action(HubAction::Longshot, window, cx),
                    "n" | "N" => this.dispatch_action(HubAction::StickyNote, window, cx),
                    "p" | "P" => this.dispatch_action(HubAction::PinClipboard, window, cx),
                    "v" | "V" if cfg!(target_os = "linux") => {
                        this.dispatch_action(HubAction::VoiceNote, window, cx)
                    }
                    "t" | "T" => this.dispatch_action(HubAction::Ocr, window, cx),
                    "c" | "C" => this.dispatch_action(HubAction::ColorPicker, window, cx),
                    "q" | "Q" => this.dispatch_action(HubAction::ScanQr, window, cx),
                    "o" | "O" => this.pick_and_edit_image(cx),
                    "left" | "Left" | "up" | "Up" if this.route == Route::Stage => {
                        this.step_vault_selection(-1, cx);
                    }
                    "right" | "Right" | "down" | "Down" if this.route == Route::Stage => {
                        this.step_vault_selection(1, cx);
                    }
                    "delete" | "Delete" | "backspace" | "Backspace"
                        if this.route == Route::Stage =>
                    {
                        match this.selected_vault.clone() {
                            Some(VaultSelection::Media(sel)) => this.delete_recent_item(&sel, cx),
                            Some(VaultSelection::Note(id)) => this.delete_note_item(&id, cx),
                            None => {}
                        }
                    }
                    "enter" | "Return" if this.route == Route::Stage => {
                        match this.selected_vault.clone() {
                            Some(VaultSelection::Media(sel)) => {
                                if let Some(item) =
                                    this.status.recent_items.iter().find(|i| i.path == sel)
                                {
                                    match item.kind {
                                        RecentKind::Image => {
                                            this.dispatch_action(
                                                HubAction::EditFile(sel),
                                                window,
                                                cx,
                                            );
                                        }
                                        RecentKind::Video => this.open_media_lightbox(&sel, cx),
                                    }
                                }
                            }
                            Some(VaultSelection::Note(id)) => {
                                this.dispatch_action(HubAction::StickyNoteTab(id), window, cx);
                            }
                            None => {}
                        }
                    }
                    _ => {}
                }
            }))
            .child(self.render_sidebar(viewport_w, cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .child(self.render_stage_header(window, cx))
                    .child(match self.route {
                        Route::Stage => self.render_stage_workspace(window, cx).into_any_element(),
                        Route::ToolOcr => self.render_tool_ocr(window, cx).into_any_element(),
                        Route::ToolColor => self.render_tool_color(window, cx).into_any_element(),
                        Route::ToolQr => self.render_tool_qr(window, cx).into_any_element(),
                        Route::Settings => self.render_settings(window, cx).into_any_element(),
                    }),
            )
            .when_some(self.lightbox_path.as_ref(), |root, path| {
                root.child(self.render_media_lightbox(path, cx))
            })
            .when(
                matches!(
                    window_frame::normal_window_decorations(),
                    gpui::WindowDecorations::Client
                ),
                |d| d.child(window_frame::resize_handles()),
            )
    }
}

#[cfg(test)]
mod hotkey_tests {
    use super::*;

    #[test]
    fn hotkey_recorder_formats_and_validates_chords() {
        assert_eq!(
            key_event_to_hotkey_spec("a", true, true, false, false),
            Some("ctrl+alt+a".to_string())
        );
        assert_eq!(
            key_event_to_hotkey_spec("s", false, false, true, true),
            Some("shift+super+s".to_string())
        );
        assert_eq!(
            key_event_to_hotkey_spec("f9", false, false, false, false),
            Some("f9".to_string())
        );
        assert_eq!(
            key_event_to_hotkey_spec("Print", false, false, false, false),
            Some("printscreen".to_string())
        );
        // Bare modifiers and plain letters must not be captured as global hotkeys.
        assert_eq!(
            key_event_to_hotkey_spec("shift", false, false, true, false),
            None
        );
        assert_eq!(
            key_event_to_hotkey_spec("a", false, false, false, false),
            None
        );
        assert_eq!(format_hotkey_display(""), "未设置");
        assert_eq!(format_hotkey_display("ctrl+alt+a"), "Ctrl + Alt + A");
    }

    #[test]
    fn ipc_tab_aliases_route_cleanly_to_unified_stage_and_tools() {
        assert_eq!(route_from_ipc_id("capture"), Route::Stage);
        assert_eq!(route_from_ipc_id("history"), Route::Stage);
        assert_eq!(route_from_ipc_id("vault"), Route::Stage);
        assert_eq!(route_from_ipc_id("settings"), Route::Settings);
        assert_eq!(route_from_ipc_id("ocr"), Route::ToolOcr);
        assert_eq!(route_from_ipc_id("color"), Route::ToolColor);
        assert_eq!(route_from_ipc_id("qr"), Route::ToolQr);
    }
}
