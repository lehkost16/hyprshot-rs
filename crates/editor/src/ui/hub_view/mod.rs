use crate::capture_ui::{ColorFormat, format_color};
use crate::color_history;
use crate::config::{
    adjust_fps_for_record_format, effective_gif_fps, effective_longshot_fps, is_gif_format,
    normalize_file_type_key, normalize_longshot_after_save_key, normalize_longshot_direction_key,
    normalize_record_after_save_key, normalize_record_format_key,
    normalize_record_keys_position_key, normalize_record_quality_key,
};
use crate::hub::{
    BoolOpCallback, DispatchDetachedCallback, FileOpCallback, HubAction, HubConfig,
    HubExternalTool, HubRecentItem, HubRuntimeStatus, HubTab, OpenPathCallback, RecentKind,
    RefreshRecentCallback, RefreshStatusCallback, SaveConfigCallback, UnitCallback,
};
use crate::ocr::{self, OcrModelPreset, TranslateDirection, TranslateResult};
use crate::qr;
use crate::renderer::{render_text_card, rgba_to_render_image};
use crate::ui::primitives::{
    PillTone, hairline_divider, inspector_section_label, keycap, segmented_pill, segmented_trough,
    studio_card, studio_pill_button, studio_toggle,
};
use crate::ui::text_input::{TextEditor, TextEditorEvent};
use crate::ui::theme::{self, StudioTheme};
use crate::ui::window_frame;
use crate::wayland_drag;
use gpui::{
    App, ClickEvent, Context, ElementId, Entity, FocusHandle, Focusable, IntoElement, KeyDownEvent,
    MouseButton, MouseDownEvent, ObjectFit, Render, RenderImage, ScrollHandle, SharedString,
    Window, div, img, prelude::*, px, rgb, rgba, svg,
};
use image::RgbaImage;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

mod gallery;
mod overview;
mod settings;
mod sidebar;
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
    Overview,
    Gallery,
    ToolOcr,
    ToolColor,
    ToolQr,
    Settings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SettingsSection {
    General,
    Capture,
    OcrModels,
    External,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HistoryFilter {
    All,
    Images,
    Videos,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GallerySort {
    Newest,
    Largest,
    Name,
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
    history_filter: HistoryFilter,
    history_sort: GallerySort,
    gallery_search_input: Entity<TextEditor>,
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
    selected_action: Arc<Mutex<Option<HubAction>>>,
    toast: ToastState,
    last_seen_toast: ToastState,
    toast_gen: u64,
    confirm_reset: bool,

    // Gallery + Inspector state
    selected_recent: Option<PathBuf>,
    pending_delete: Option<PathBuf>,
    thumbnails: HashMap<PathBuf, Arc<RenderImage>>,
    thumb_rgba: HashMap<PathBuf, Arc<RgbaImage>>,
    thumbs_loading: HashSet<PathBuf>,
    previews: HashMap<PathBuf, Arc<RenderImage>>,
    previews_loading: HashSet<PathBuf>,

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
    card_decoded_qr: Option<String>,

    // Settings state
    new_tool_name_input: Entity<TextEditor>,
    new_tool_cmd_input: Entity<TextEditor>,
    ocr_installed: [bool; 3],
    ocr_downloading: Option<OcrModelPreset>,
    recording_hotkey: Option<HotkeyTarget>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HotkeyTarget {
    Capture,
    Record,
    Longshot,
    Ocr,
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
    crate::config::parse_hotkey_spec(&spec).map(|_| spec)
}

fn format_hotkey_display(spec: &str) -> String {
    let trimmed = spec.trim();
    if trimmed.is_empty() {
        return "未设置".to_string();
    }
    let Some((mods, key)) = crate::config::parse_hotkey_spec(trimmed) else {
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
        selected_action: Arc<Mutex<Option<HubAction>>>,
    ) -> Self {
        let theme = StudioTheme::detect_with_ui_scale();
        let ui_scale = theme.ui_scale();
        let text_rgba = hex_rgb_to_rgba_u8(theme.text_primary);
        let muted_rgba = hex_rgb_to_rgba_u8(theme.text_muted);
        let default_accent_rgb = hex_rgb_to_array(theme.accent);

        let (route, settings_section) = match initial_tab {
            HubTab::Capture => (Route::Overview, SettingsSection::General),
            HubTab::History => (Route::Gallery, SettingsSection::General),
            HubTab::Settings => (Route::Settings, SettingsSection::General),
            HubTab::WorkflowSettings => (Route::Settings, SettingsSection::Capture),
        };

        let gallery_search_input = cx.new(|cx| {
            let mut ed = TextEditor::new(cx);
            ed.auto_focus = false;
            ed.fill_container = true;
            ed.single_line = true;
            ed.min_height = (20.0 * ui_scale).round();
            ed.font_size = 13.0 * ui_scale;
            ed.color = text_rgba;
            ed.placeholder = "搜索".to_string();
            ed.placeholder_color = muted_rgba;
            ed
        });
        cx.subscribe(&gallery_search_input, |_, _, ev: &TextEditorEvent, cx| {
            if matches!(ev, TextEditorEvent::Changed | TextEditorEvent::Commit) {
                cx.notify();
            }
        })
        .detach();

        let ocr_source_input = cx.new(|cx| {
            let mut ed = TextEditor::new(cx);
            ed.auto_focus = false;
            ed.fill_container = true;
            ed.min_height = (132.0 * ui_scale).round();
            ed.font_size = 14.5 * ui_scale;
            ed.color = text_rgba;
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
            ed.auto_focus = false;
            ed.fill_container = true;
            ed.min_height = (22.0 * ui_scale).round();
            ed.font_size = 14.0 * ui_scale;
            ed.color = text_rgba;
            ed
        });
        cx.subscribe(
            &card_text_input,
            |this: &mut HubView, _, ev: &TextEditorEvent, cx| match ev {
                TextEditorEvent::Changed => cx.notify(),
                TextEditorEvent::Commit => this.rebuild_card_preview(cx),
                TextEditorEvent::Cancel => {}
            },
        )
        .detach();

        let new_tool_name_input = cx.new(|cx| {
            let mut ed = TextEditor::new(cx);
            ed.auto_focus = false;
            ed.fill_container = true;
            ed.min_height = (22.0 * ui_scale).round();
            ed.font_size = 14.0 * ui_scale;
            ed.color = text_rgba;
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
            ed.auto_focus = false;
            ed.fill_container = true;
            ed.min_height = (22.0 * ui_scale).round();
            ed.font_size = 14.0 * ui_scale;
            ed.color = text_rgba;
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

        let ocr_installed = [
            ocr::is_preset_installed(OcrModelPreset::V6Medium),
            ocr::is_preset_installed(OcrModelPreset::V6Small),
            ocr::is_preset_installed(OcrModelPreset::V6Tiny),
        ];
        let color_palette = color_history::load_history();
        let active_color = color_palette.first().copied().unwrap_or(default_accent_rgb);
        let selected_recent = status.recent_items.first().map(|item| item.path.clone());

        let mut view = Self {
            focus_handle: cx.focus_handle(),
            main_scroll: ScrollHandle::new(),
            theme,
            route,
            settings_section,
            history_filter: HistoryFilter::All,
            history_sort: GallerySort::Newest,
            gallery_search_input,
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
            selected_action,
            toast: ToastState::Idle,
            last_seen_toast: ToastState::Idle,
            toast_gen: 0,
            confirm_reset: false,
            selected_recent,
            pending_delete: None,
            thumbnails: HashMap::new(),
            thumb_rgba: HashMap::new(),
            thumbs_loading: HashSet::new(),
            previews: HashMap::new(),
            previews_loading: HashSet::new(),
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
            card_decoded_qr: None,
            new_tool_name_input,
            new_tool_cmd_input,
            ocr_installed,
            ocr_downloading: None,
            recording_hotkey: None,
        };
        view.load_missing_thumbnails(cx);
        if let Some(first_path) = view.selected_recent.clone() {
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
        let ui_scale = self.theme.ui_scale();
        let text_rgba = hex_rgb_to_rgba_u8(self.theme.text_primary);
        let muted_rgba = hex_rgb_to_rgba_u8(self.theme.text_muted);
        self.gallery_search_input.update(cx, |ed, _| {
            ed.color = text_rgba;
            ed.placeholder_color = muted_rgba;
            ed.min_height = (20.0 * ui_scale).round();
            ed.font_size = 13.0 * ui_scale;
        });
        self.ocr_source_input.update(cx, |ed, _| {
            ed.color = text_rgba;
            ed.min_height = (132.0 * ui_scale).round();
            ed.font_size = 14.5 * ui_scale;
        });
        self.card_text_input.update(cx, |ed, _| {
            ed.color = text_rgba;
            ed.min_height = (22.0 * ui_scale).round();
            ed.font_size = 14.0 * ui_scale;
        });
        self.new_tool_name_input.update(cx, |ed, _| {
            ed.color = text_rgba;
            ed.min_height = (22.0 * ui_scale).round();
            ed.font_size = 14.0 * ui_scale;
        });
        self.new_tool_cmd_input.update(cx, |ed, _| {
            ed.color = text_rgba;
            ed.min_height = (22.0 * ui_scale).round();
            ed.font_size = 14.0 * ui_scale;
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

    /// Periodically refreshes runtime session status, media directories, and desktop theme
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
                let (live_status, fresh_items, fresh_theme) = cx
                    .background_executor()
                    .spawn(async move {
                        let st = status_cb();
                        let items = recent_cb(&s_dir, &r_dir);
                        let theme = StudioTheme::detect_with_ui_scale();
                        (st, items, theme)
                    })
                    .await;
                let updated = this.update(cx, |view, cx| {
                    let mut changed = false;
                    let (rec, ls, tray) = live_status;
                    if view.status.recording_active != rec
                        || view.status.longshot_active != ls
                        || view.status.tray_running != tray
                    {
                        view.status.recording_active = rec;
                        view.status.longshot_active = ls;
                        view.status.tray_running = tray;
                        changed = true;
                    }
                    if view.apply_detected_theme(fresh_theme, cx) {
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
            Route::Gallery => self
                .gallery_search_input
                .read(cx)
                .focus_handle
                .is_focused(window),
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
            Route::Overview | Route::ToolColor => false,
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
        }
        cx.notify();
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

    fn dispatch_action(&mut self, action: HubAction, window: &mut Window, cx: &mut Context<Self>) {
        let keep_hub_open = matches!(
            action,
            HubAction::EditFile(_)
                | HubAction::PinFile(_)
                | HubAction::PinClipboard
                | HubAction::PinText(_)
                | HubAction::GenerateQr(_)
                | HubAction::OcrFile(_)
                | HubAction::AbortSession(_)
                | HubAction::OpenPath(_)
        );
        if keep_hub_open {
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

    fn filtered_recent_items(&self, cx: &Context<Self>) -> Vec<HubRecentItem> {
        let query = self
            .gallery_search_input
            .read(cx)
            .content
            .trim()
            .to_ascii_lowercase();
        let mut items: Vec<HubRecentItem> = self
            .status
            .recent_items
            .iter()
            .filter(|i| match self.history_filter {
                HistoryFilter::All => true,
                HistoryFilter::Images => i.kind == RecentKind::Image,
                HistoryFilter::Videos => i.kind == RecentKind::Video,
            })
            .filter(|i| query.is_empty() || i.name.to_ascii_lowercase().contains(&query))
            .cloned()
            .collect();
        match self.history_sort {
            GallerySort::Newest => {
                items.sort_by_key(|i| std::cmp::Reverse(i.modified_secs));
            }
            GallerySort::Largest => {
                items.sort_by_key(|i| std::cmp::Reverse(i.size_bytes));
            }
            GallerySort::Name => {
                items.sort_by_key(|i| i.name.to_ascii_lowercase());
            }
        }
        items
    }

    fn step_gallery_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        let items = self.filtered_recent_items(cx);
        if items.is_empty() {
            return;
        }
        let current = self
            .selected_recent
            .as_ref()
            .and_then(|sel| items.iter().position(|i| &i.path == sel))
            .unwrap_or(0);
        let len = items.len() as isize;
        let next = (current as isize + delta).clamp(0, len - 1) as usize;
        let path = items[next].path.clone();
        self.select_recent_item(&path, cx);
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
        self.previews_loading.insert(target.clone());
        cx.spawn(async move |this, cx| {
            let p_bg = target.clone();
            let decoded = cx
                .background_executor()
                .spawn(async move {
                    match kind {
                        RecentKind::Image => {
                            crate::renderer::decode_scaled_animated_render_image(&p_bg, 640, 420)
                                .or_else(|| {
                                    decode_scaled_image_rgba(&p_bg, 960, 640)
                                        .map(|rgba| rgba_to_render_image(&rgba))
                                })
                        }
                        RecentKind::Video => extract_video_frame_rgba(&p_bg, 720)
                            .map(|rgba| rgba_to_render_image(&rgba)),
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

    fn select_recent_item(&mut self, path: &Path, cx: &mut Context<Self>) {
        self.selected_recent = Some(path.to_path_buf());
        self.pending_delete = None;
        self.ensure_preview_loaded(path, cx);
        cx.notify();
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
        self.pending_delete = self.pending_delete.take().filter(|p| keep.contains(p));
        if self
            .selected_recent
            .as_ref()
            .is_some_and(|p| !keep.contains(p))
        {
            self.selected_recent = None;
        }
        if self.selected_recent.is_none() {
            self.selected_recent = items.first().map(|i| i.path.clone());
        }
        self.status.recent_items = items;
        self.load_missing_thumbnails(cx);
        if let Some(sel) = self.selected_recent.clone() {
            self.ensure_preview_loaded(&sel, cx);
        }
        if notify_toast {
            self.set_toast(ToastState::Success("已刷新画廊".to_string()), true, cx);
        } else {
            cx.notify();
        }
    }

    fn refresh_recent_items(&mut self, notify_toast: bool, cx: &mut Context<Self>) {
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
        match crate::clipboard::copy_file_uri_to_clipboard(path) {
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
        if !wayland_drag::begin_file_drag(window, path, preview_rgba) {
            self.set_toast(
                ToastState::Error("当前会话未启动拖拽".to_string()),
                true,
                cx,
            );
        }
    }

    fn delete_recent_item(&mut self, path: &PathBuf, cx: &mut Context<Self>) {
        if self.pending_delete.as_ref() != Some(path) {
            self.pending_delete = Some(path.clone());
            cx.notify();
            return;
        }
        self.pending_delete = None;
        let del_cb = self.on_delete_file.clone();
        let target = path.clone();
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
                    if view.selected_recent.as_ref() == Some(&target) {
                        view.selected_recent =
                            view.status.recent_items.first().map(|i| i.path.clone());
                        if let Some(next_sel) = view.selected_recent.clone() {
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
        self.toast = ToastState::Idle;
        cx.notify();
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
        self.toast = ToastState::Success("正在识别文字…".to_string());
        cx.notify();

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
        self.toast = ToastState::Success("正在识别剪贴板图片…".to_string());
        cx.notify();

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
        if let Some(bytes) = crate::clipboard::read_image_from_clipboard() {
            self.start_clipboard_image_ocr(bytes, false, cx);
            return;
        }

        if let Some(text) = crate::clipboard::read_text_from_clipboard() {
            let trimmed = text.trim().to_string();
            if !trimmed.is_empty() {
                self.route = Route::ToolOcr;
                self.set_ocr_source(Some("剪贴板文本".to_string()), trimmed, cx);
                self.toast = ToastState::Success("已载入剪贴板文字".to_string());
                cx.notify();
                return;
            }
        }

        self.toast = ToastState::Error("剪贴板中没有图片或文字".to_string());
        cx.notify();
    }

    fn paste_clipboard_into_source(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = crate::clipboard::read_text_from_clipboard() {
            let trimmed = text.trim().to_string();
            if !trimmed.is_empty() {
                self.set_ocr_source(Some("剪贴板文本".to_string()), trimmed, cx);
                self.toast = ToastState::Success("已贴入剪贴板文本".to_string());
                cx.notify();
                return;
            }
        }
        if let Some(bytes) = crate::clipboard::read_image_from_clipboard() {
            if !self.ocr_busy {
                self.start_clipboard_image_ocr(bytes, false, cx);
            }
            return;
        }
        self.toast = ToastState::Error("剪贴板中没有可粘贴的文本或图片".to_string());
        cx.notify();
    }

    fn translate_clipboard_directly(&mut self, cx: &mut Context<Self>) {
        if self.ocr_translating || self.ocr_busy {
            return;
        }
        // Check image before text so copied browser/app images aren't hijacked by plain-text URLs.
        if let Some(bytes) = crate::clipboard::read_image_from_clipboard() {
            self.start_clipboard_image_ocr(bytes, true, cx);
            return;
        }
        if let Some(text) = crate::clipboard::read_text_from_clipboard() {
            let trimmed = text.trim().to_string();
            if !trimmed.is_empty() {
                self.set_ocr_source(Some("剪贴板文本".to_string()), trimmed.clone(), cx);
                self.run_translation_for(trimmed, cx);
                return;
            }
        }
        self.toast = ToastState::Error("剪贴板中没有可翻译的文本或图片".to_string());
        cx.notify();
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
                self.toast = ToastState::Success("未检测到文字".to_string());
            }
            Ok(lines) => {
                let joined = lines.join("\n");
                if !auto_translate {
                    let _ = crate::clipboard::copy_text_to_clipboard(&joined);
                }
                let source_label = self.ocr_source_label.clone();
                self.set_ocr_source(source_label, joined.clone(), cx);
                if auto_translate {
                    self.run_translation_for(joined, cx);
                    return;
                }
                self.toast = ToastState::Success("识别完成并已复制原文".to_string());
            }
            Err(err) => {
                self.toast = ToastState::Error(format!("识别失败: {err}"));
            }
        }
        cx.notify();
    }

    fn translate_ocr_content(&mut self, cx: &mut Context<Self>) {
        if self.ocr_translating {
            return;
        }
        let source = self.ocr_source_input.read(cx).content.trim().to_string();
        if source.is_empty() {
            self.toast =
                ToastState::Error("请先在原文框输入/粘贴内容，或点击“直接译剪贴板”".to_string());
            cx.notify();
            return;
        }
        self.run_translation_for(source, cx);
    }

    fn run_translation_for(&mut self, source: String, cx: &mut Context<Self>) {
        let direction = self.ocr_translate_dir;
        self.ocr_translating = true;
        self.ocr_translate_error = None;
        self.toast = ToastState::Success("正在翻译…".to_string());
        cx.notify();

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
                        view.toast = ToastState::Success("翻译完成".to_string());
                    }
                    Err(err) => {
                        let msg = err.to_string();
                        view.ocr_translate_error = Some(msg.clone());
                        view.toast = ToastState::Error(format!("翻译失败: {msg}"));
                    }
                }
                cx.notify();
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
        let _ = crate::clipboard::copy_text_to_clipboard(&hex);
        self.toast = ToastState::Success(format!("已复制 {hex}"));
        cx.notify();
    }

    fn copy_active_color_format(&mut self, fmt: ColorFormat, cx: &mut Context<Self>) {
        let formatted = format_color(self.active_color, fmt);
        let _ = crate::clipboard::copy_text_to_clipboard(&formatted);
        self.toast = ToastState::Success(format!("已复制 {formatted}"));
        cx.notify();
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
        self.toast = ToastState::Success("已清空色板".to_string());
        cx.notify();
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
            cx.notify();
            return;
        }
        match self.card_mode {
            CardMode::QrCode => match qr::encode_qr_card(&raw) {
                Ok(rgba) => {
                    self.card_preview_img = Some(rgba_to_render_image(&rgba));
                    self.card_preview_rgba = Some(rgba);
                }
                Err(err) => {
                    self.toast = ToastState::Error(format!("{err}"));
                }
            },
            CardMode::TextNote => {
                let rgba = render_text_card(&raw);
                self.card_preview_img = Some(rgba_to_render_image(&rgba));
                self.card_preview_rgba = Some(rgba);
            }
        }
        cx.notify();
    }

    fn load_clipboard_into_card(&mut self, cx: &mut Context<Self>) {
        if let Some(clip) = crate::clipboard::read_text_from_clipboard() {
            let trimmed = clip.trim().to_string();
            if !trimmed.is_empty() {
                self.card_text_input.update(cx, |ed, _| ed.reset(&trimmed));
                self.card_decoded_qr = None;
                self.rebuild_card_preview(cx);
                self.toast = ToastState::Success("已载入剪贴板文本".to_string());
                return;
            }
        }
        self.toast = ToastState::Error("剪贴板中没有文本内容".to_string());
        cx.notify();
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
        self.toast = ToastState::Success("正在解析二维码…".to_string());
        cx.notify();

        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let rgba = image::open(&target)?.to_rgba8();
                    qr::decode_image(&rgba)
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                match result {
                    Ok(Some(decoded)) => {
                        let _ = crate::clipboard::copy_text_to_clipboard(&decoded);
                        view.open_in_card_page(
                            CardMode::QrCode,
                            &decoded,
                            Some(decoded.clone()),
                            cx,
                        );
                        view.toast = ToastState::Success("已解码并复制".to_string());
                    }
                    Ok(None) => {
                        view.toast = ToastState::Error("图片中未检测到二维码".to_string());
                    }
                    Err(err) => {
                        view.toast = ToastState::Error(format!("扫码失败: {err}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn copy_card_preview(&mut self, cx: &mut Context<Self>) {
        let Some(rgba) = &self.card_preview_rgba else {
            self.toast = ToastState::Error("请先输入内容生成卡片".to_string());
            cx.notify();
            return;
        };
        match crate::clipboard::copy_to_clipboard(rgba) {
            Ok(()) => self.toast = ToastState::Success("卡片图片已复制".to_string()),
            Err(err) => self.toast = ToastState::Error(format!("复制失败: {err}")),
        }
        cx.notify();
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
                    let png_bytes = hyshot_kernels::codec::encode_png_auto(
                        rgba.as_raw(),
                        rgba.width(),
                        rgba.height(),
                        image::codecs::png::CompressionType::Default,
                        image::codecs::png::FilterType::Adaptive,
                    )?;
                    let saved = crate::image_save::save_png(&png_bytes, &out_dir)?;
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
                    view.selected_recent = Some(saved.clone());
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
    // Settings & OCR Model Management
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
            self.toast = ToastState::Error("需填名称与命令".to_string());
            cx.notify();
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
            self.toast = ToastState::Success("已有模型正在下载，请稍候".to_string());
            cx.notify();
            return;
        }
        self.ocr_downloading = Some(preset);
        self.toast = ToastState::Success(format!("正在下载 {}…", preset.label()));
        cx.notify();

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
                        view.toast = ToastState::Success(format!("已下载 {}", preset.label()));
                    }
                    Err(err) => {
                        view.toast = ToastState::Error(format!("下载失败: {err}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn delete_ocr_preset(&mut self, preset: OcrModelPreset, cx: &mut Context<Self>) {
        match ocr::delete_preset_files(preset) {
            Ok(()) => {
                self.refresh_ocr_installed();
                self.toast = ToastState::Success(format!("已删除 {}", preset.label()));
            }
            Err(err) => {
                self.toast = ToastState::Error(format!("删除失败: {err}"));
            }
        }
        cx.notify();
    }
}

impl Render for HubView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        window.set_rem_size(px(self.theme.rem_size_px()));
        if !self.any_input_focused(window, cx) && !self.focus_handle.is_focused(window) {
            self.focus_handle.focus(window);
        }
        if self.toast != self.last_seen_toast {
            self.last_seen_toast = self.toast.clone();
            let is_busy = match &self.toast {
                ToastState::Idle => true,
                ToastState::Success(m) | ToastState::Error(m) => m.ends_with('…'),
            };
            if !is_busy {
                self.toast_gen = self.toast_gen.wrapping_add(1);
                let token = self.toast_gen;
                cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(3200))
                        .await;
                    let _ = this.update(cx, |view, cx| {
                        if view.toast_gen == token {
                            view.toast = ToastState::Idle;
                            view.last_seen_toast = ToastState::Idle;
                            cx.notify();
                        }
                    });
                })
                .detach();
            }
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
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                if let Some(target) = this.recording_hotkey {
                    cx.stop_propagation();
                    this.handle_hotkey_record_key(target, ev, cx);
                    return;
                }
                if this.any_input_focused(window, cx)
                    || window.focused(cx).is_some_and(|h| h != this.focus_handle)
                {
                    return;
                }
                let mods = &ev.keystroke.modifiers;
                if mods.control || mods.alt || mods.platform {
                    return;
                }
                let key = ev.keystroke.key.as_str();
                match key {
                    "escape" | "Escape" => {
                        if this.confirm_reset || this.pending_delete.is_some() {
                            this.confirm_reset = false;
                            this.pending_delete = None;
                            cx.notify();
                        } else {
                            window.remove_window();
                            cx.quit();
                        }
                    }
                    "1" => this.navigate(Route::Overview, cx),
                    "2" => this.navigate(Route::Gallery, cx),
                    "3" => {
                        if !matches!(
                            this.route,
                            Route::ToolOcr | Route::ToolColor | Route::ToolQr
                        ) {
                            this.navigate(Route::ToolOcr, cx);
                        }
                    }
                    "4" => this.navigate(Route::Settings, cx),
                    "a" | "A" | "space" if this.route == Route::Overview => {
                        let secs = this.config.self_timer_seconds;
                        let act = if secs == 0 {
                            HubAction::SmartCapture
                        } else {
                            HubAction::SmartCaptureDelayed(secs)
                        };
                        this.dispatch_action(act, window, cx);
                    }
                    "p" | "P" => this.dispatch_action(HubAction::PinClipboard, window, cx),
                    "r" | "R" => this.dispatch_action(HubAction::Record, window, cx),
                    "l" | "L" if this.route == Route::Overview => {
                        this.dispatch_action(HubAction::Longshot, window, cx);
                    }
                    "t" | "T" if this.route == Route::Overview => {
                        this.dispatch_action(HubAction::Ocr, window, cx);
                    }
                    "c" | "C" if this.route == Route::Overview => {
                        this.dispatch_action(HubAction::ColorPicker, window, cx);
                    }
                    "q" | "Q" if this.route == Route::Overview => {
                        this.dispatch_action(HubAction::ScanQr, window, cx);
                    }
                    "o" | "O" => this.pick_and_edit_image(cx),
                    "left" | "Left" | "up" | "Up" | "k" | "h" if this.route == Route::Gallery => {
                        this.step_gallery_selection(-1, cx);
                    }
                    "right" | "Right" | "down" | "Down" | "j" | "l"
                        if this.route == Route::Gallery =>
                    {
                        this.step_gallery_selection(1, cx);
                    }
                    "delete" | "Delete" | "backspace" | "Backspace"
                        if this.route == Route::Gallery =>
                    {
                        if let Some(sel) = this.selected_recent.clone() {
                            this.delete_recent_item(&sel, cx);
                        }
                    }
                    "enter" | "Return" if this.route == Route::Gallery => {
                        if let Some(sel) = this.selected_recent.clone()
                            && let Some(item) =
                                this.status.recent_items.iter().find(|i| i.path == sel)
                        {
                            match item.kind {
                                RecentKind::Image => {
                                    this.dispatch_action(HubAction::EditFile(sel), window, cx);
                                }
                                RecentKind::Video => (this.on_open_path)(&sel),
                            }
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
                    .child(self.render_stage_header(cx))
                    .child(match self.route {
                        Route::Overview => self.render_overview(window, cx).into_any_element(),
                        Route::Gallery => self.render_gallery(window, cx).into_any_element(),
                        Route::ToolOcr => self.render_tool_ocr(window, cx).into_any_element(),
                        Route::ToolColor => self.render_tool_color(cx).into_any_element(),
                        Route::ToolQr => self.render_tool_qr(window, cx).into_any_element(),
                        Route::Settings => self.render_settings(window, cx).into_any_element(),
                    }),
            )
            .child(window_frame::resize_handles())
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
}
