use crate::capture_ui::{ColorFormat, format_color};
use crate::color_history;
use crate::config::{
    adjust_fps_for_record_format, effective_gif_fps, effective_longshot_fps, is_gif_format,
    normalize_file_type_key, normalize_longshot_after_save_key, normalize_record_after_save_key,
    normalize_record_format_key, normalize_record_keys_position_key, normalize_record_quality_key,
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

    // -------------------------------------------------------------------------
    // Slim Left Rail
    // -------------------------------------------------------------------------

    fn render_sidebar(&self, viewport_w: f32, cx: &mut Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        let s = t.ui_scale();
        let rail_w = ((if viewport_w < 760.0 * s { 184.0 } else { 200.0 }) * s).round();
        let recording = self.status.recording_active;
        let longshot = self.status.longshot_active;
        let tray_running = self.status.tray_running;
        let gallery_count = self.status.recent_items.len();
        let active_dot = ((self.active_color[0] as u32) << 16)
            | ((self.active_color[1] as u32) << 8)
            | (self.active_color[2] as u32);

        div()
            .w(px(rail_w))
            .flex_shrink_0()
            .h_full()
            .bg(rgb(t.bg_sidebar))
            .border_r_1()
            .border_color(t.hairline())
            .flex()
            .flex_col()
            // Quiet flat brand header aligned to scaled stage header
            .child(
                div()
                    .h(t.sp(48.0))
                    .w_full()
                    .px(px(16.0))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .cursor_grab()
                    .on_mouse_down(MouseButton::Left, |ev, window, _| {
                        if ev.click_count >= 2 {
                            window.zoom_window();
                        } else {
                            window.start_window_move();
                        }
                    })
                    .child(
                        svg()
                            .path("hyshot-mark.svg")
                            .size(t.sp(20.0))
                            .text_color(rgb(t.text_primary)),
                    )
                    .child(
                        div()
                            .text_size(t.fs(14.0))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(rgb(t.text_primary))
                            .child("Hyshot"),
                    ),
            )
            // Only show active session controls when recording or longshot is live
            .when(recording || longshot, |rail| {
                let stop_label = if recording {
                    "停止录屏"
                } else {
                    "停止长图"
                };
                let stop_tone = if recording {
                    PillTone::Danger
                } else {
                    PillTone::Primary
                };
                let stop_action = if recording {
                    HubAction::Record
                } else {
                    HubAction::Longshot
                };
                let abort_kind = if recording { "record" } else { "longshot" };
                rail.child(
                    div()
                        .px(px(12.0))
                        .pb(px(12.0))
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .child(
                            studio_pill_button(
                                "sidebar-stop-session",
                                t,
                                stop_label,
                                Some("stop.svg"),
                                stop_tone,
                                cx.listener(move |this, _, window, cx| {
                                    this.dispatch_action(stop_action.clone(), window, cx);
                                }),
                            )
                            .w_full()
                            .h(t.sp(32.0)),
                        )
                        .child(
                            studio_pill_button(
                                "sidebar-abort-session",
                                t,
                                "放弃",
                                None,
                                PillTone::Secondary,
                                cx.listener(move |this, _, window, cx| {
                                    this.dispatch_action(
                                        HubAction::AbortSession(abort_kind.to_string()),
                                        window,
                                        cx,
                                    );
                                }),
                            )
                            .w_full()
                            .h(t.sp(28.0)),
                        ),
                )
            })
            // Group 1: Core
            .child(
                div()
                    .px(px(12.0))
                    .pt(px(8.0))
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(sidebar_nav_item(
                        t,
                        "开始",
                        "studio-home.svg",
                        self.route == Route::Overview,
                        None,
                        None,
                        cx.listener(|this, _, _, cx| {
                            this.navigate(Route::Overview, cx);
                        }),
                    ))
                    .child(sidebar_nav_item(
                        t,
                        "画廊",
                        "library.svg",
                        self.route == Route::Gallery,
                        if gallery_count > 0 {
                            Some(gallery_count.to_string())
                        } else {
                            None
                        },
                        None,
                        cx.listener(|this, _, _, cx| {
                            this.navigate(Route::Gallery, cx);
                        }),
                    )),
            )
            // Group 2: Tools (20px separation above, 8px below quiet group label)
            .child(
                div()
                    .px(px(12.0))
                    .pt(px(20.0))
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(rail_group_label(t, "工具"))
                    .child(sidebar_nav_item(
                        t,
                        "识字翻译",
                        "ocr.svg",
                        self.route == Route::ToolOcr,
                        None,
                        None,
                        cx.listener(|this, _, _, cx| {
                            this.navigate(Route::ToolOcr, cx);
                        }),
                    ))
                    .child(sidebar_nav_item(
                        t,
                        "取色",
                        "palette.svg",
                        self.route == Route::ToolColor,
                        None,
                        Some(active_dot),
                        cx.listener(|this, _, _, cx| {
                            this.navigate(Route::ToolColor, cx);
                        }),
                    ))
                    .child(sidebar_nav_item(
                        t,
                        "码签",
                        "qr-code.svg",
                        self.route == Route::ToolQr,
                        None,
                        None,
                        cx.listener(|this, _, _, cx| {
                            this.navigate(Route::ToolQr, cx);
                        }),
                    )),
            )
            .child(div().flex_1())
            // Quiet Footer: Settings + Open Image + Plain Tray Status
            .child(
                div()
                    .p(px(12.0))
                    .border_t_1()
                    .border_color(t.hairline())
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(sidebar_nav_item(
                        t,
                        "设置",
                        "settings.svg",
                        self.route == Route::Settings,
                        None,
                        None,
                        cx.listener(|this, _, _, cx| {
                            this.navigate(Route::Settings, cx);
                        }),
                    ))
                    .child(sidebar_nav_item(
                        t,
                        "打开图片",
                        "folder-open.svg",
                        false,
                        None,
                        None,
                        cx.listener(|this, _, _, cx| {
                            this.pick_and_edit_image(cx);
                        }),
                    ))
                    .child({
                        let hover_bg = t.ctl_hover();
                        div()
                            .id("sidebar-tray-status")
                            .h(t.sp(28.0))
                            .px(t.sp(8.0))
                            .rounded(px(6.0))
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .when(!tray_running, |d| {
                                d.cursor_pointer().hover(move |s| s.bg(hover_bg)).on_click(
                                    cx.listener(|this, _, _, cx| {
                                        (this.on_launch_tray)();
                                        this.status.tray_running = true;
                                        this.set_toast(
                                            ToastState::Success("后台托盘已启动".into()),
                                            true,
                                            cx,
                                        );
                                    }),
                                )
                            })
                            .child(
                                div()
                                    .size(t.sp(6.0))
                                    .rounded_full()
                                    .bg(rgb(if tray_running {
                                        t.success
                                    } else {
                                        t.text_muted
                                    })),
                            )
                            .child(
                                div()
                                    .whitespace_nowrap()
                                    .text_size(t.fs(12.0))
                                    .text_color(rgb(if tray_running {
                                        t.text_muted
                                    } else {
                                        t.text_secondary
                                    }))
                                    .child(if tray_running {
                                        "托盘已开启"
                                    } else {
                                        "开启系统托盘"
                                    }),
                            )
                    }),
            )
    }

    // -------------------------------------------------------------------------
    // Quiet 48px Stage Header (Title + Contextual Action + Window Controls)
    // -------------------------------------------------------------------------

    fn render_stage_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        let confirm_reset = self.confirm_reset;
        let has_palette = !self.color_palette.is_empty();

        let title = match self.route {
            Route::Overview => "开始",
            Route::Gallery => "画廊",
            Route::ToolOcr => "识字翻译",
            Route::ToolColor => "取色",
            Route::ToolQr => "码签",
            Route::Settings => "设置",
        };

        div()
            .h(t.sp(48.0))
            .w_full()
            .px(px(24.0))
            .bg(rgb(t.bg_canvas))
            .border_b_1()
            .border_color(t.hairline())
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .cursor_grab()
            .on_mouse_down(MouseButton::Left, |ev, window, _| {
                if ev.click_count >= 2 {
                    window.zoom_window();
                } else {
                    window.start_window_move();
                }
            })
            .child(
                div()
                    .text_size(t.fs(16.0))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(rgb(t.text_primary))
                    .child(title),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .when(!matches!(self.toast, ToastState::Idle), |row| {
                        row.child(match &self.toast {
                            ToastState::Success(msg) => div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .px(px(8.0))
                                .text_size(t.fs(12.0))
                                .text_color(rgb(t.success))
                                .child(div().size(t.sp(6.0)).rounded_full().bg(rgb(t.success)))
                                .child(msg.clone())
                                .into_any_element(),
                            ToastState::Error(msg) => div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .px(px(8.0))
                                .text_size(t.fs(12.0))
                                .text_color(rgb(t.danger))
                                .child(div().size(t.sp(6.0)).rounded_full().bg(rgb(t.danger)))
                                .child(truncate_str(msg, 24))
                                .into_any_element(),
                            ToastState::Idle => div().into_any_element(),
                        })
                    })
                    .when(
                        matches!(self.route, Route::Overview | Route::Gallery),
                        |row| {
                            let hover_bg = t.ctl_hover();
                            let press_bg = t.ctl_active();
                            row.child(
                                div()
                                    .id("header-refresh-gallery")
                                    .h(t.sp(28.0))
                                    .px(t.sp(8.0))
                                    .rounded(px(6.0))
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .whitespace_nowrap()
                                    .text_size(t.fs(12.0))
                                    .text_color(rgb(t.text_secondary))
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(hover_bg))
                                    .active(move |s| s.bg(press_bg))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.refresh_recent_items(true, cx);
                                    }))
                                    .child(
                                        svg()
                                            .path("refresh.svg")
                                            .size(t.sp(14.0))
                                            .text_color(rgb(t.text_secondary)),
                                    )
                                    .child("刷新"),
                            )
                        },
                    )
                    .when(self.route == Route::ToolColor && has_palette, |row| {
                        row.child(
                            studio_pill_button(
                                "header-clear-palette",
                                t,
                                "清空色板",
                                None,
                                PillTone::Secondary,
                                cx.listener(|this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.clear_palette(cx);
                                }),
                            )
                            .h(t.sp(28.0)),
                        )
                    })
                    .when(self.route == Route::Settings, |row| {
                        row.child(
                            studio_pill_button(
                                "header-reset-config",
                                t,
                                if confirm_reset {
                                    "确认重置"
                                } else {
                                    "恢复默认"
                                },
                                None,
                                if confirm_reset {
                                    PillTone::Danger
                                } else {
                                    PillTone::Secondary
                                },
                                cx.listener(|this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.reset_to_defaults(cx);
                                }),
                            )
                            .h(t.sp(28.0)),
                        )
                    })
                    .child(titlebar_icon_btn(
                        t,
                        "maximize.svg",
                        t.text_secondary,
                        |_, window, cx| {
                            cx.stop_propagation();
                            window.zoom_window();
                        },
                    ))
                    .child(titlebar_icon_btn(
                        t,
                        "close.svg",
                        t.text_primary,
                        |_, window, cx| {
                            cx.stop_propagation();
                            window.remove_window();
                            cx.quit();
                        },
                    )),
            )
    }

    // -------------------------------------------------------------------------
    // View 1: Direct 1-Click Entry Strip + Rising Recent Captures Grid
    // -------------------------------------------------------------------------

    fn render_overview(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        let recording = self.status.recording_active;
        let longshot = self.status.longshot_active;
        let timer_secs = self.config.self_timer_seconds;
        let total_recent = self.status.recent_items.len();

        let capture_label = if timer_secs == 0 {
            "截屏".to_string()
        } else {
            format!("{timer_secs}s 截屏")
        };

        let vp_w = f32::from(window.viewport_size().width);
        let vp_h = f32::from(window.viewport_size().height);
        let s = t.ui_scale();
        let cols = if vp_w >= 1120.0 * s {
            4
        } else if vp_w >= 760.0 * s {
            3
        } else {
            2
        };
        let rows = if vp_h >= 680.0 * s { 3 } else { 2 };
        let preview_limit = cols * rows;
        let preview: Vec<(usize, HubRecentItem)> = self
            .status
            .recent_items
            .iter()
            .take(preview_limit)
            .cloned()
            .enumerate()
            .collect();
        let preview_rows: Vec<Vec<(usize, HubRecentItem)>> =
            preview.chunks(cols).map(|chunk| chunk.to_vec()).collect();

        let primary_hover = t.primary_pill_hover_bg();
        let primary_active = rgb(theme::mix_rgb(t.accent, 0x000000, 0.18));
        let primary_keycap_bg = theme::with_alpha(t.accent_fg, 0.16);
        let primary_keycap_border = theme::with_alpha(t.accent_fg, 0.24);

        div()
            .id("overview-scroll")
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scroll()
            .track_scroll(&self.main_scroll)
            .p(px(24.0))
            .flex()
            .flex_col()
            .gap(px(24.0))
            // Band 1: Unified 4-Trigger Action Strip + Quiet Delay Row
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    // Row 1: 4 Direct 1-Click Triggers with aligned viewfinder keycaps
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(12.0))
                            .child(
                                div()
                                    .id("quick-capture")
                                    .flex_1()
                                    .min_w_0()
                                    .h(t.sp(40.0))
                                    .px(t.sp(12.0))
                                    .rounded(px(8.0))
                                    .bg(t.primary_pill_bg())
                                    .shadow(t.accent_cta_shadows())
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(8.0))
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(primary_hover))
                                    .active(move |s| s.bg(primary_active))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        let act = if timer_secs == 0 {
                                            HubAction::SmartCapture
                                        } else {
                                            HubAction::SmartCaptureDelayed(timer_secs)
                                        };
                                        this.dispatch_action(act, window, cx);
                                    }))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(8.0))
                                            .child(
                                                svg()
                                                    .path("capture-area.svg")
                                                    .size(t.sp(16.0))
                                                    .text_color(rgb(t.accent_fg)),
                                            )
                                            .child(
                                                div()
                                                    .whitespace_nowrap()
                                                    .text_size(t.fs(13.0))
                                                    .font_weight(gpui::FontWeight::MEDIUM)
                                                    .text_color(rgb(t.accent_fg))
                                                    .child(capture_label),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .h(t.sp(20.0))
                                            .px(t.sp(6.0))
                                            .rounded(px(4.0))
                                            .bg(primary_keycap_bg)
                                            .border_1()
                                            .border_color(primary_keycap_border)
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .text_size(t.fs(11.0))
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .text_color(rgb(t.accent_fg))
                                            .child("A"),
                                    ),
                            )
                            .child(direct_action_tile(
                                "quick-record",
                                t,
                                if recording { "停止录屏" } else { "录屏" },
                                if recording {
                                    "stop.svg"
                                } else {
                                    "capture-record.svg"
                                },
                                "R",
                                if recording {
                                    Some(PillTone::Danger)
                                } else {
                                    None
                                },
                                cx.listener(|this, _, window, cx| {
                                    this.dispatch_action(HubAction::Record, window, cx);
                                }),
                            ))
                            .child(direct_action_tile(
                                "quick-longshot",
                                t,
                                if longshot {
                                    "停止长图"
                                } else {
                                    "长截图"
                                },
                                if longshot {
                                    "stop.svg"
                                } else {
                                    "capture-longshot.svg"
                                },
                                "L",
                                if longshot {
                                    Some(PillTone::Primary)
                                } else {
                                    None
                                },
                                cx.listener(|this, _, window, cx| {
                                    this.dispatch_action(HubAction::Longshot, window, cx);
                                }),
                            ))
                            .child(direct_action_tile(
                                "quick-pin",
                                t,
                                "贴图",
                                "sticky.svg",
                                "P",
                                None,
                                cx.listener(|this, _, window, cx| {
                                    this.dispatch_action(HubAction::PinClipboard, window, cx);
                                }),
                            )),
                    )
                    // Row 2: Quiet self-timer strip anchored directly under the capture trigger
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        svg()
                                            .path("timer.svg")
                                            .size(t.sp(14.0))
                                            .text_color(rgb(t.text_muted)),
                                    )
                                    .child(
                                        div()
                                            .whitespace_nowrap()
                                            .text_size(t.fs(12.0))
                                            .text_color(rgb(t.text_muted))
                                            .child("延时"),
                                    ),
                            )
                            .child(
                                segmented_trough(t).children(
                                    [(0u32, "即刻"), (3, "3s"), (5, "5s"), (10, "10s")]
                                        .into_iter()
                                        .map(|(secs, lbl)| {
                                            segmented_pill(
                                                ("quick-timer", secs),
                                                t,
                                                lbl,
                                                timer_secs == secs,
                                                cx.listener(move |this, _, _, cx| {
                                                    this.config.self_timer_seconds = secs;
                                                    this.persist_change(
                                                        if secs == 0 {
                                                            "已设为即刻截屏"
                                                        } else {
                                                            "已更新延时"
                                                        },
                                                        cx,
                                                    );
                                                }),
                                            )
                                        }),
                                ),
                            ),
                    ),
            )
            // Band 2: Spacious Recent Captures Grid with 1-Click Actions
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(section_label(t, "最近"))
                                    .when(total_recent > 0, |row| {
                                        row.child(
                                            div()
                                                .text_size(t.fs(12.0))
                                                .text_color(rgb(t.text_muted))
                                                .child(total_recent.to_string()),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .id("overview-all-gallery")
                                    .text_size(t.fs(13.0))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(rgb(t.accent))
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.navigate(Route::Gallery, cx);
                                    }))
                                    .child("全部画廊"),
                            ),
                    )
                    .child(if preview.is_empty() {
                        surface_card(t)
                            .py(px(48.0))
                            .gap(px(8.0))
                            .items_center()
                            .justify_center()
                            .child(
                                svg()
                                    .path("capture-area.svg")
                                    .size(t.sp(24.0))
                                    .text_color(rgb(t.text_muted)),
                            )
                            .child(
                                div()
                                    .text_size(t.fs(13.0))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(rgb(t.text_secondary))
                                    .child("暂无截图或录屏"),
                            )
                            .child(
                                div()
                                    .text_size(t.fs(12.0))
                                    .text_color(rgb(t.text_muted))
                                    .child("按 A 开始截屏，或按 R 录屏"),
                            )
                            .into_any_element()
                    } else {
                        let mut rendered_rows = Vec::with_capacity(preview_rows.len());
                        for row_items in preview_rows {
                            let pad = cols.saturating_sub(row_items.len());
                            let mut row = div().w_full().flex().flex_row().gap(px(16.0));
                            for (idx, item) in row_items {
                                row = row.child(self.render_overview_thumb_card(idx, item, cx));
                            }
                            for _ in 0..pad {
                                row = row.child(div().flex_1().min_w_0());
                            }
                            rendered_rows.push(row);
                        }
                        div()
                            .w_full()
                            .flex()
                            .flex_col()
                            .gap(px(16.0))
                            .children(rendered_rows)
                            .into_any_element()
                    }),
            )
    }

    fn render_overview_thumb_card(
        &self,
        idx: usize,
        item: HubRecentItem,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = &self.theme;
        let thumb = self.thumbnails.get(&item.path).cloned();
        let has_thumb = thumb.is_some();
        let p_sel = item.path.clone();
        let p_drag = item.path.clone();
        let p_copy = item.path.clone();
        let p_pin = item.path.clone();
        let p_edit = item.path.clone();
        let p_vcopy = item.path.clone();
        let p_vopen = item.path.clone();
        let kind = item.kind;
        let ext = item
            .path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("FILE")
            .to_ascii_uppercase();
        let show_format_tag = ext != "PNG";
        let meta = format!("{} · {}", item.size_label, item.age_label);
        let hover_border = t.hairline_strong();
        let drag_hover = t.ctl_hover();

        // Nested radii: 12px outer card, 4px inset, 8px inner thumbnail well.
        div()
            .flex_1()
            .min_w_0()
            .p(px(4.0))
            .rounded(px(12.0))
            .bg(rgb(t.bg_surface))
            .border_1()
            .border_color(t.hairline())
            .shadow(t.card_shadows())
            .hover(move |s| s.border_color(hover_border))
            .flex()
            .flex_col()
            .child(
                div()
                    .id(("overview-thumb", idx))
                    .relative()
                    .w_full()
                    .h(t.sp(132.0))
                    .rounded(px(8.0))
                    .overflow_hidden()
                    .bg(t.thumb_well())
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.select_recent_item(&p_sel, cx);
                        this.navigate(Route::Gallery, cx);
                    }))
                    .child(if let Some(render_img) = thumb {
                        img(render_img)
                            .size_full()
                            .object_fit(ObjectFit::Contain)
                            .into_any_element()
                    } else if kind == RecentKind::Video {
                        svg()
                            .path("play.svg")
                            .size(t.sp(24.0))
                            .text_color(rgb(t.text_muted))
                            .into_any_element()
                    } else {
                        svg()
                            .path("library.svg")
                            .size(t.sp(24.0))
                            .text_color(rgb(t.text_muted))
                            .into_any_element()
                    })
                    .when(kind == RecentKind::Video && has_thumb, |cell| {
                        cell.child(
                            div()
                                .absolute()
                                .size(t.sp(28.0))
                                .rounded_full()
                                .bg(rgba(0x111114B8))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(
                                    svg()
                                        .path("play.svg")
                                        .size(t.sp(12.0))
                                        .text_color(rgb(0xFFFFFF)),
                                ),
                        )
                    })
                    .when(show_format_tag, |cell| {
                        cell.child(
                            div()
                                .absolute()
                                .top(px(6.0))
                                .left(px(6.0))
                                .h(t.sp(20.0))
                                .px(t.sp(6.0))
                                .rounded(px(5.0))
                                .bg(t.float_surface())
                                .border_1()
                                .border_color(t.hairline())
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(t.fs(10.0))
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(rgb(t.text_secondary))
                                .child(ext),
                        )
                    })
                    .child(
                        div()
                            .absolute()
                            .top(px(6.0))
                            .right(px(6.0))
                            .size(t.sp(24.0))
                            .rounded(px(6.0))
                            .bg(t.float_surface())
                            .border_1()
                            .border_color(t.hairline())
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_grab()
                            .hover(move |s| s.bg(drag_hover))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.drag_recent_file(&p_drag, window, cx);
                                }),
                            )
                            .child(
                                svg()
                                    .path("drag-file.svg")
                                    .size(t.sp(14.0))
                                    .text_color(rgb(t.text_secondary)),
                            ),
                    ),
            )
            .child(
                div()
                    .px(px(8.0))
                    .pt(px(8.0))
                    .pb(px(4.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_size(t.fs(12.0))
                            .text_color(rgb(t.text_muted))
                            .child(meta),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap(px(2.0))
                            .when(kind == RecentKind::Image, |bar| {
                                bar.child(overview_card_icon_btn(
                                    ("ov-copy", idx),
                                    t,
                                    "edit-copy.svg",
                                    cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.copy_recent_image(&p_copy, cx);
                                    }),
                                ))
                                .child(overview_card_icon_btn(
                                    ("ov-pin", idx),
                                    t,
                                    "sticky.svg",
                                    cx.listener(move |this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.dispatch_action(
                                            HubAction::PinFile(p_pin.clone()),
                                            window,
                                            cx,
                                        );
                                    }),
                                ))
                                .child(overview_card_icon_btn(
                                    ("ov-edit", idx),
                                    t,
                                    "capture-annotate.svg",
                                    cx.listener(move |this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.dispatch_action(
                                            HubAction::EditFile(p_edit.clone()),
                                            window,
                                            cx,
                                        );
                                    }),
                                ))
                            })
                            .when(kind == RecentKind::Video, |bar| {
                                bar.child(overview_card_icon_btn(
                                    ("ov-vcopy", idx),
                                    t,
                                    "edit-copy.svg",
                                    cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.copy_recent_file_uri(&p_vcopy, cx);
                                    }),
                                ))
                                .child(overview_card_icon_btn(
                                    ("ov-open", idx),
                                    t,
                                    "open-external.svg",
                                    cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        (this.on_open_path)(&p_vopen);
                                    }),
                                ))
                            }),
                    ),
            )
    }

    // -------------------------------------------------------------------------
    // View 2: Gallery (Master-Detail + Search/Sort + Cross-Tool Coupling)
    // -------------------------------------------------------------------------

    fn render_gallery(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        let total = self.status.recent_items.len();
        let img_count = self
            .status
            .recent_items
            .iter()
            .filter(|i| i.kind == RecentKind::Image)
            .count();
        let vid_count = total.saturating_sub(img_count);
        let filtered = self.filtered_recent_items(cx);
        let search_focused = self
            .gallery_search_input
            .read(cx)
            .focus_handle
            .is_focused(window);
        let has_query = !self.gallery_search_input.read(cx).content.is_empty();

        let vp_w = f32::from(window.viewport_size().width);
        let s = t.ui_scale();
        let cols = if vp_w >= 1320.0 * s {
            4
        } else if vp_w >= 860.0 * s {
            3
        } else {
            2
        };

        let selected_item = self
            .selected_recent
            .as_ref()
            .and_then(|sel| filtered.iter().find(|item| &item.path == sel).cloned())
            .or_else(|| filtered.first().cloned());

        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_row()
            .child(
                div()
                    .id("gallery-scroll")
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.main_scroll)
                    .p(px(20.0))
                    .flex()
                    .flex_col()
                    .gap(px(16.0))
                    // Search + Open row
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child({
                                let search_ed = self.gallery_search_input.clone();
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .h(t.sp(34.0))
                                    .px(t.sp(10.0))
                                    .rounded(px(9.0))
                                    .bg(t.ctl_fill())
                                    .border_1()
                                    .border_color(if search_focused {
                                        rgb(t.accent).into()
                                    } else {
                                        t.hairline()
                                    })
                                    .flex()
                                    .items_center()
                                    .gap(px(7.0))
                                    .cursor_text()
                                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                                        search_ed.update(cx, |ed, cx| {
                                            ed.focus_handle.focus(window);
                                            cx.notify();
                                        });
                                        window.prevent_default();
                                        cx.stop_propagation();
                                    })
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .child(self.gallery_search_input.clone()),
                                    )
                                    .when(has_query, |row| {
                                        let hover_bg = t.ctl_hover();
                                        row.child(
                                            div()
                                                .size(t.sp(20.0))
                                                .rounded(px(5.0))
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .cursor_pointer()
                                                .hover(move |s| s.bg(hover_bg))
                                                .on_mouse_down(
                                                    MouseButton::Left,
                                                    cx.listener(|this, _, _, cx| {
                                                        cx.stop_propagation();
                                                        this.gallery_search_input
                                                            .update(cx, |ed, _| ed.reset(""));
                                                        cx.notify();
                                                    }),
                                                )
                                                .child(
                                                    svg()
                                                        .path("close.svg")
                                                        .size(t.sp(12.0))
                                                        .text_color(rgb(t.text_muted)),
                                                ),
                                        )
                                    })
                            })
                            .child(small_pill_btn(
                                t,
                                "打开图片",
                                false,
                                cx.listener(|this, _, _, cx| {
                                    this.pick_and_edit_image(cx);
                                }),
                            )),
                    )
                    // Filter + Sort segmented troughs
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                segmented_trough(t)
                                    .child(segmented_pill(
                                        "gallery-filter-all",
                                        t,
                                        format!("全部 {total}"),
                                        self.history_filter == HistoryFilter::All,
                                        cx.listener(|this, _, _, cx| {
                                            this.history_filter = HistoryFilter::All;
                                            cx.notify();
                                        }),
                                    ))
                                    .child(segmented_pill(
                                        "gallery-filter-img",
                                        t,
                                        format!("图片 {img_count}"),
                                        self.history_filter == HistoryFilter::Images,
                                        cx.listener(|this, _, _, cx| {
                                            this.history_filter = HistoryFilter::Images;
                                            cx.notify();
                                        }),
                                    ))
                                    .child(segmented_pill(
                                        "gallery-filter-vid",
                                        t,
                                        format!("视频 {vid_count}"),
                                        self.history_filter == HistoryFilter::Videos,
                                        cx.listener(|this, _, _, cx| {
                                            this.history_filter = HistoryFilter::Videos;
                                            cx.notify();
                                        }),
                                    )),
                            )
                            .child(
                                segmented_trough(t)
                                    .child(segmented_pill(
                                        "gallery-sort-newest",
                                        t,
                                        "最新",
                                        self.history_sort == GallerySort::Newest,
                                        cx.listener(|this, _, _, cx| {
                                            this.history_sort = GallerySort::Newest;
                                            cx.notify();
                                        }),
                                    ))
                                    .child(segmented_pill(
                                        "gallery-sort-largest",
                                        t,
                                        "最大",
                                        self.history_sort == GallerySort::Largest,
                                        cx.listener(|this, _, _, cx| {
                                            this.history_sort = GallerySort::Largest;
                                            cx.notify();
                                        }),
                                    ))
                                    .child(segmented_pill(
                                        "gallery-sort-name",
                                        t,
                                        "名称",
                                        self.history_sort == GallerySort::Name,
                                        cx.listener(|this, _, _, cx| {
                                            this.history_sort = GallerySort::Name;
                                            cx.notify();
                                        }),
                                    )),
                            ),
                    )
                    .child(if filtered.is_empty() {
                        studio_card(t)
                            .py(px(56.0))
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                svg()
                                    .path("library.svg")
                                    .size(t.sp(42.0))
                                    .text_color(rgb(t.text_muted)),
                            )
                            .child(div().text_sm().text_color(rgb(t.text_muted)).child(
                                if has_query {
                                    "未找到匹配的媒体文件"
                                } else {
                                    "暂无截图或录屏文件"
                                },
                            ))
                            .into_any_element()
                    } else {
                        let mut rows = Vec::new();
                        for chunk in filtered.chunks(cols) {
                            let pad = cols.saturating_sub(chunk.len());
                            let mut row = div().w_full().flex().flex_row().gap(px(10.0));
                            for item in chunk {
                                let thumb = self.thumbnails.get(&item.path).cloned();
                                let is_selected =
                                    selected_item.as_ref().is_some_and(|s| s.path == item.path);
                                row = row.child(self.render_gallery_card(
                                    item.clone(),
                                    thumb,
                                    is_selected,
                                    cx,
                                ));
                            }
                            for _ in 0..pad {
                                row = row.child(div().flex_1().min_w_0());
                            }
                            rows.push(row);
                        }
                        div()
                            .w_full()
                            .flex()
                            .flex_col()
                            .gap(px(10.0))
                            .children(rows)
                            .into_any_element()
                    }),
            )
            .child(self.render_gallery_inspector(vp_w, selected_item.as_ref(), cx))
    }

    fn render_gallery_card(
        &self,
        item: HubRecentItem,
        thumb: Option<Arc<RenderImage>>,
        is_selected: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = &self.theme;
        let has_thumb = thumb.is_some();
        let path_select = item.path.clone();
        let path_open = item.path.clone();
        let path_drag = item.path.clone();
        let kind = item.kind;
        let ext_label = item
            .path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("FILE")
            .to_ascii_uppercase();
        let meta = format!("{ext_label} · {} · {}", item.size_label, item.age_label);
        let hover_border = if is_selected {
            rgb(t.accent).into()
        } else {
            t.hairline_strong()
        };
        let drag_hover = t.ctl_hover();

        div()
            .flex_1()
            .min_w_0()
            .p(px(4.0))
            .rounded(px(12.0))
            .bg(rgb(t.bg_surface))
            .border_1()
            .border_color(if is_selected {
                rgb(t.accent).into()
            } else {
                t.hairline()
            })
            .shadow(t.card_shadows())
            .cursor_pointer()
            .hover(move |s| s.border_color(hover_border))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                    if ev.click_count >= 2 {
                        match kind {
                            RecentKind::Image => {
                                this.dispatch_action(
                                    HubAction::EditFile(path_open.clone()),
                                    window,
                                    cx,
                                );
                            }
                            RecentKind::Video => (this.on_open_path)(&path_open),
                        }
                    } else {
                        this.select_recent_item(&path_select, cx);
                    }
                }),
            )
            .flex()
            .flex_col()
            .child(
                div()
                    .relative()
                    .w_full()
                    .h(t.sp(132.0))
                    .rounded(px(8.0))
                    .overflow_hidden()
                    .bg(t.thumb_well())
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(if let Some(render_img) = thumb {
                        img(render_img)
                            .size_full()
                            .object_fit(ObjectFit::Contain)
                            .into_any_element()
                    } else if kind == RecentKind::Video {
                        svg()
                            .path("play.svg")
                            .size(t.sp(24.0))
                            .text_color(rgb(t.text_muted))
                            .into_any_element()
                    } else {
                        svg()
                            .path("library.svg")
                            .size(t.sp(24.0))
                            .text_color(rgb(t.text_muted))
                            .into_any_element()
                    })
                    .when(kind == RecentKind::Video && has_thumb, |cell| {
                        cell.child(
                            div()
                                .absolute()
                                .size(t.sp(28.0))
                                .rounded_full()
                                .bg(rgba(0x111114B8))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(
                                    svg()
                                        .path("play.svg")
                                        .size(t.sp(12.0))
                                        .text_color(rgb(0xFFFFFF)),
                                ),
                        )
                    })
                    .child(
                        div()
                            .absolute()
                            .top(px(6.0))
                            .right(px(6.0))
                            .size(t.sp(24.0))
                            .rounded(px(6.0))
                            .bg(t.float_surface())
                            .border_1()
                            .border_color(t.hairline())
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_grab()
                            .hover(move |s| s.bg(drag_hover))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.drag_recent_file(&path_drag, window, cx);
                                }),
                            )
                            .child(
                                svg()
                                    .path("drag-file.svg")
                                    .size(t.sp(14.0))
                                    .text_color(rgb(t.text_secondary)),
                            ),
                    ),
            )
            .child(
                div()
                    .px(px(8.0))
                    .py(px(8.0))
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        div()
                            .text_size(t.fs(13.0))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(rgb(if is_selected {
                                t.accent
                            } else {
                                t.text_primary
                            }))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .child(truncate_str(&item.name, 18)),
                    )
                    .child(
                        div()
                            .text_size(t.fs(12.0))
                            .text_color(rgb(t.text_muted))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .child(meta),
                    ),
            )
    }

    fn render_gallery_inspector(
        &self,
        viewport_w: f32,
        selected: Option<&HubRecentItem>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = &self.theme;
        let s = t.ui_scale();
        let panel_w = ((if viewport_w < 860.0 * s { 264.0 } else { 288.0 }) * s)
            .min(360.0)
            .round();
        let container = div()
            .w(px(panel_w))
            .flex_shrink_0()
            .h_full()
            .bg(rgb(t.bg_sidebar))
            .border_l_1()
            .border_color(t.hairline())
            .p(px(14.0))
            .flex()
            .flex_col()
            .gap(px(11.0));

        let Some(item) = selected else {
            return container
                .items_center()
                .justify_center()
                .child(
                    svg()
                        .path("library.svg")
                        .size(t.sp(40.0))
                        .text_color(rgb(t.text_muted)),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(rgb(t.text_muted))
                        .child("点选左侧卡片查看操作"),
                )
                .into_any_element();
        };

        let preview = self
            .previews
            .get(&item.path)
            .cloned()
            .or_else(|| self.thumbnails.get(&item.path).cloned());
        let kind = item.kind;
        let ext = item
            .path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("FILE")
            .to_ascii_uppercase();
        let confirm_del = self.pending_delete.as_ref() == Some(&item.path);
        let dir_path = item
            .path
            .parent()
            .map(PathBuf::from)
            .unwrap_or_else(|| item.path.clone());
        let ocr_available = self.status.ocr_available;

        let p_preview = item.path.clone();
        let p_edit = item.path.clone();
        let p_pin = item.path.clone();
        let p_copy = item.path.clone();
        let p_copy_uri_img = item.path.clone();
        let p_drag_img = item.path.clone();
        let p_copy_uri_vid = item.path.clone();
        let p_drag_vid = item.path.clone();
        let p_ocr = item.path.clone();
        let p_qr = item.path.clone();
        let p_play = item.path.clone();
        let p_del = item.path.clone();

        container
            .child(
                div()
                    .w_full()
                    .h(t.sp(176.0))
                    .rounded(px(10.0))
                    .bg(t.thumb_well())
                    .border_1()
                    .border_color(t.hairline())
                    .overflow_hidden()
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, window, cx| match kind {
                            RecentKind::Image => {
                                this.dispatch_action(
                                    HubAction::EditFile(p_preview.clone()),
                                    window,
                                    cx,
                                );
                            }
                            RecentKind::Video => (this.on_open_path)(&p_preview),
                        }),
                    )
                    .child(if let Some(render_img) = preview {
                        img(render_img)
                            .id(("inspector-preview", stable_path_hash(&item.path)))
                            .size_full()
                            .object_fit(ObjectFit::Contain)
                            .into_any_element()
                    } else if kind == RecentKind::Video {
                        svg()
                            .path("play.svg")
                            .size(t.sp(28.0))
                            .text_color(rgb(t.danger))
                            .into_any_element()
                    } else {
                        svg()
                            .path("library.svg")
                            .size(t.sp(28.0))
                            .text_color(rgb(t.text_muted))
                            .into_any_element()
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(3.0))
                    .child(
                        div()
                            .text_sm()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(rgb(t.text_primary))
                            .child(truncate_str(&item.name, 24)),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(t.text_muted))
                            .child(format!("{ext} · {} · {}", item.size_label, item.age_label)),
                    ),
            )
            .child(divider(t))
            // Tier 1: Primary Focal Actions + Tier 2: Compact Quick Workflow Strip
            .when(kind == RecentKind::Image, |col| {
                col.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(12.0))
                        .child(
                            div()
                                .flex()
                                .gap(px(7.0))
                                .child(
                                    studio_pill_button(
                                        "ins-img-edit",
                                        t,
                                        "标注编辑",
                                        Some("capture-annotate.svg"),
                                        PillTone::Primary,
                                        cx.listener(move |this, _, window, cx| {
                                            this.dispatch_action(
                                                HubAction::EditFile(p_edit.clone()),
                                                window,
                                                cx,
                                            );
                                        }),
                                    )
                                    .flex_1(),
                                )
                                .child(
                                    studio_pill_button(
                                        "ins-img-copy",
                                        t,
                                        "复制",
                                        Some("edit-copy.svg"),
                                        PillTone::Secondary,
                                        cx.listener(move |this, _, _, cx| {
                                            this.copy_recent_image(&p_copy, cx);
                                        }),
                                    )
                                    .px(t.sp(12.0)),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(6.0))
                                .child(inspector_section_label(t, "快捷流转"))
                                .child(
                                    div()
                                        .flex()
                                        .gap(px(6.0))
                                        .child(gallery_quick_chip(
                                            "ins-img-pin",
                                            t,
                                            "贴图",
                                            "sticky.svg",
                                            cx.listener(move |this, _, window, cx| {
                                                this.dispatch_action(
                                                    HubAction::PinFile(p_pin.clone()),
                                                    window,
                                                    cx,
                                                );
                                            }),
                                        ))
                                        .when(ocr_available, |r| {
                                            r.child(gallery_quick_chip(
                                                "ins-img-ocr",
                                                t,
                                                "提字",
                                                "ocr.svg",
                                                cx.listener(move |this, _, _, cx| {
                                                    this.start_in_app_ocr_path(&p_ocr, cx);
                                                }),
                                            ))
                                        })
                                        .child(gallery_quick_chip(
                                            "ins-img-qr",
                                            t,
                                            "扫码",
                                            "scan-qr.svg",
                                            cx.listener(move |this, _, _, cx| {
                                                this.scan_qr_from_file(&p_qr, cx);
                                            }),
                                        ))
                                        .child(gallery_drag_chip(
                                            t,
                                            "拖出",
                                            "drag-file.svg",
                                            cx.listener(move |this, _, window, cx| {
                                                this.drag_recent_file(&p_drag_img, window, cx);
                                            }),
                                        )),
                                ),
                        ),
                )
            })
            .when(kind == RecentKind::Video, |col| {
                col.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(10.0))
                        .child(
                            studio_pill_button(
                                "ins-vid-play",
                                t,
                                "播放视频",
                                Some("play.svg"),
                                PillTone::Primary,
                                cx.listener(move |this, _, _, _| {
                                    (this.on_open_path)(&p_play);
                                }),
                            )
                            .w_full(),
                        )
                        .child(div().flex().gap(px(6.0)).child(gallery_drag_chip(
                            t,
                            "拖出文件",
                            "drag-file.svg",
                            cx.listener(move |this, _, window, cx| {
                                this.drag_recent_file(&p_drag_vid, window, cx);
                            }),
                        ))),
                )
            })
            .child(div().flex_1())
            // Tier 3: Quiet File Utilities & Two-Step Safe Delete
            .child(divider(t))
            .child({
                let p_uri = if kind == RecentKind::Image {
                    p_copy_uri_img
                } else {
                    p_copy_uri_vid
                };
                let hover_bg = t.ctl_hover();
                let press_bg = t.ctl_active();
                let del_hover = theme::with_alpha(t.danger, if t.is_dark { 0.18 } else { 0.10 });
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(4.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .id("ins-copy-uri")
                                    .h(t.sp(28.0))
                                    .px(t.sp(8.0))
                                    .rounded(px(7.0))
                                    .flex()
                                    .items_center()
                                    .gap(px(4.0))
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(hover_bg))
                                    .active(move |s| s.bg(press_bg))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.copy_recent_file_uri(&p_uri, cx);
                                    }))
                                    .child(
                                        svg()
                                            .path("combine.svg")
                                            .size(t.sp(13.0))
                                            .text_color(rgb(t.text_muted)),
                                    )
                                    .child(
                                        div()
                                            .whitespace_nowrap()
                                            .text_xs()
                                            .text_color(rgb(t.text_secondary))
                                            .child("复制文件"),
                                    ),
                            )
                            .child(
                                div()
                                    .id("ins-open-dir")
                                    .h(t.sp(28.0))
                                    .px(t.sp(8.0))
                                    .rounded(px(7.0))
                                    .flex()
                                    .items_center()
                                    .gap(px(4.0))
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(hover_bg))
                                    .active(move |s| s.bg(press_bg))
                                    .on_click(cx.listener(move |this, _, _, _| {
                                        (this.on_open_path)(&dir_path);
                                    }))
                                    .child(
                                        svg()
                                            .path("folder-open.svg")
                                            .size(t.sp(13.0))
                                            .text_color(rgb(t.text_muted)),
                                    )
                                    .child(
                                        div()
                                            .whitespace_nowrap()
                                            .text_xs()
                                            .text_color(rgb(t.text_secondary))
                                            .child("目录"),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .id("ins-delete-file")
                            .h(t.sp(28.0))
                            .px(t.sp(8.0))
                            .rounded(px(7.0))
                            .bg(if confirm_del {
                                rgb(t.danger_bg)
                            } else {
                                rgba(0x00000000)
                            })
                            .when(confirm_del, |d| {
                                d.border_1().border_color(rgb(t.danger_border))
                            })
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .cursor_pointer()
                            .hover(move |s| s.bg(del_hover))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.delete_recent_item(&p_del, cx);
                            }))
                            .child(
                                svg().path("trash.svg").size(t.sp(13.5)).text_color(rgb(
                                    if confirm_del { t.danger } else { t.text_muted },
                                )),
                            )
                            .when(confirm_del, |d| {
                                d.child(
                                    div()
                                        .whitespace_nowrap()
                                        .text_xs()
                                        .font_weight(gpui::FontWeight::MEDIUM)
                                        .text_color(rgb(t.danger))
                                        .child("确认删除"),
                                )
                            }),
                    )
            })
            .into_any_element()
    }

    // -------------------------------------------------------------------------
    // View 3: OCR & Translation (Tight Workbench)
    // -------------------------------------------------------------------------

    fn render_tool_ocr(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        let ocr_available = self.status.ocr_available;
        let translator_available = self.status.translator_available;
        let primary = self.config.ocr.primary_preset();
        let primary_ready = self.is_preset_cached_installed(primary);
        let source_text = self.ocr_source_input.read(cx).content.clone();
        let source_empty = source_text.trim().is_empty();
        let has_text = !source_empty;
        let source_label = self
            .ocr_source_label
            .clone()
            .unwrap_or_else(|| "可输入或粘贴文本".to_string());
        let full_text_copy = source_text.clone();
        let full_text_qr = source_text.clone();
        let translated = self.ocr_translated.clone();
        let translate_error = self.ocr_translate_error.clone();
        let translating = self.ocr_translating;
        let current_dir = self.ocr_translate_dir;
        let source_lines: Vec<String> = source_text
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(str::to_string)
            .collect();
        let translated_lines: Vec<String> = translated
            .as_ref()
            .map(|res| {
                res.text
                    .lines()
                    .map(str::trim)
                    .filter(|l| !l.is_empty())
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        let stack_columns = f32::from(window.viewport_size().width) < 840.0 * t.ui_scale();

        div()
            .id("tool-ocr-scroll")
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scroll()
            .track_scroll(&self.main_scroll)
            .p(px(24.0))
            .flex()
            .flex_col()
            .gap(px(16.0))
            .child(
                div()
                    .w_full()
                    .flex()
                    .gap(px(12.0))
                    .when(ocr_available, |row| {
                        row.child(tool_hero_trigger(
                            t,
                            "框选屏幕提字",
                            "选取桌面区域识别",
                            "ocr.svg",
                            true,
                            cx.listener(|this, _, window, cx| {
                                this.dispatch_action(HubAction::Ocr, window, cx);
                            }),
                        ))
                    })
                    .child(tool_hero_trigger(
                        t,
                        "导入剪贴板",
                        "识别图片或载入文字",
                        "sticky.svg",
                        false,
                        cx.listener(|this, _, _, cx| {
                            this.start_in_app_ocr_clipboard(cx);
                        }),
                    ))
                    .child(tool_hero_trigger(
                        t,
                        "本地图片",
                        "从文件提取文字",
                        "folder-open.svg",
                        false,
                        cx.listener(|this, _, _, cx| {
                            this.pick_and_ocr_file(cx);
                        }),
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .text_size(t.fs(13.0))
                                    .text_color(rgb(t.text_secondary))
                                    .child(format!("当前来源: {source_label}")),
                            )
                            .when(self.ocr_busy, |d| {
                                d.child(
                                    div()
                                        .text_size(t.fs(13.0))
                                        .font_weight(gpui::FontWeight::MEDIUM)
                                        .text_color(rgb(t.accent))
                                        .child("识别中…"),
                                )
                            }),
                    )
                    .child(
                        div()
                            .px(t.sp(10.0))
                            .py(t.sp(4.5))
                            .rounded(px(999.0))
                            .bg(t.ctl_fill())
                            .border_1()
                            .border_color(t.hairline())
                            .whitespace_nowrap()
                            .text_xs()
                            .text_color(rgb(if primary_ready {
                                t.text_secondary
                            } else {
                                t.amber
                            }))
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.navigate_settings(SettingsSection::OcrModels, cx);
                                }),
                            )
                            .child(if primary_ready {
                                format!("模型: {} · 切换", primary.label())
                            } else {
                                format!("{} 未下载 · 去配置", primary.label())
                            }),
                    ),
            )
            // Unified Translation Control Bar bridging Source -> Translation
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(10.0))
                    .child(
                        segmented_trough(t).children(
                            [
                                TranslateDirection::Auto,
                                TranslateDirection::ToZh,
                                TranslateDirection::ToEn,
                            ]
                            .into_iter()
                            .enumerate()
                            .map(|(i, dir)| {
                                filter_pill(
                                    ("ocr-trans-dir", i),
                                    t,
                                    dir.label().to_string(),
                                    current_dir == dir,
                                    cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.ocr_translate_dir = dir;
                                        let cur = this
                                            .ocr_source_input
                                            .read(cx)
                                            .content
                                            .trim()
                                            .to_string();
                                        if !cur.is_empty() && !this.ocr_translating {
                                            this.run_translation_for(cur, cx);
                                        } else {
                                            cx.notify();
                                        }
                                    }),
                                )
                            }),
                        ),
                    )
                    .when(translator_available, |row| {
                        row.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .child(
                                    studio_pill_button(
                                        "ocr-trans-clipboard",
                                        t,
                                        "译剪贴板",
                                        None,
                                        PillTone::Secondary,
                                        cx.listener(|this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.translate_clipboard_directly(cx);
                                        }),
                                    )
                                    .h(t.sp(32.0))
                                    .px(t.sp(12.0)),
                                )
                                .child(
                                    studio_pill_button(
                                        "ocr-trans-run",
                                        t,
                                        if translating {
                                            "翻译中…"
                                        } else {
                                            "立即翻译"
                                        },
                                        Some("translate.svg"),
                                        PillTone::Primary,
                                        cx.listener(|this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.translate_ocr_content(cx);
                                        }),
                                    )
                                    .h(t.sp(32.0))
                                    .px(t.sp(14.0)),
                                ),
                        )
                    }),
            )
            // Symmetrical Input (Source) | Output (Translation) Workbench
            .child(
                div()
                    .w_full()
                    .flex()
                    .when(stack_columns, |d| d.flex_col())
                    .when(!stack_columns, |d| d.flex_row())
                    .gap(px(16.0))
                    // Left Column: Source Text + Per-Line Quick Copy
                    .child(
                        surface_card_box(t)
                            .when(!stack_columns, |d| d.flex_1().min_w_0())
                            .when(stack_columns, |d| d.w_full())
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(6.0))
                                            .child(
                                                svg()
                                                    .path("ocr.svg")
                                                    .size(t.sp(16.0))
                                                    .text_color(rgb(t.text_secondary)),
                                            )
                                            .child(
                                                div()
                                                    .text_sm()
                                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                                    .text_color(rgb(t.text_primary))
                                                    .child(if source_lines.len() > 1 {
                                                        format!("原文 · {} 行", source_lines.len())
                                                    } else {
                                                        "原文".to_string()
                                                    }),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(6.0))
                                            .child(small_pill_btn(
                                                t,
                                                "贴入剪贴板",
                                                false,
                                                cx.listener(|this, _, window, cx| {
                                                    this.paste_clipboard_into_source(cx);
                                                    this.ocr_source_input
                                                        .read(cx)
                                                        .focus_handle
                                                        .focus(window);
                                                    window.prevent_default();
                                                    cx.stop_propagation();
                                                }),
                                            ))
                                            .when(has_text, |row| {
                                                row.child(small_pill_btn(
                                                    t,
                                                    "复制原文",
                                                    false,
                                                    cx.listener(move |this, _, _, cx| {
                                                        let _ =
                                                            crate::clipboard::copy_text_to_clipboard(
                                                                &full_text_copy,
                                                            );
                                                        this.toast = ToastState::Success(
                                                            "已复制原文".into(),
                                                        );
                                                        cx.notify();
                                                    }),
                                                ))
                                                .child(small_pill_btn(
                                                    t,
                                                    "清空",
                                                    false,
                                                    cx.listener(|this, _, window, cx| {
                                                        this.clear_ocr_workspace(cx);
                                                        this.ocr_source_input
                                                            .read(cx)
                                                            .focus_handle
                                                            .focus(window);
                                                        window.prevent_default();
                                                        cx.stop_propagation();
                                                    }),
                                                ))
                                            }),
                                    ),
                            )
                            .child(multiline_input_box(
                                t,
                                "ocr-source-scroll",
                                self.ocr_source_input.clone(),
                                "输入或粘贴中/英文（Shift+Enter 换行，Enter 翻译）",
                                window,
                                cx,
                            )),
                    )
                    // Right Column: Symmetrical Always-Visible Translation Result Panel
                    .child(
                        surface_card_box(t)
                            .when(!stack_columns, |d| d.flex_1().min_w_0())
                            .when(stack_columns, |d| d.w_full())
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(6.0))
                                            .child(
                                                svg()
                                                    .path("translate.svg")
                                                    .size(t.sp(16.0))
                                                    .text_color(rgb(if translated.is_some() {
                                                        t.accent
                                                    } else {
                                                        t.text_secondary
                                                    })),
                                            )
                                            .child(
                                                div()
                                                    .text_sm()
                                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                                    .text_color(rgb(if translated.is_some() {
                                                        t.accent
                                                    } else {
                                                        t.text_primary
                                                    }))
                                                    .child(
                                                        translated
                                                            .as_ref()
                                                            .map(TranslateResult::badge_label)
                                                            .unwrap_or_else(|| "译文".to_string()),
                                                    ),
                                            ),
                                    )
                                    .when_some(translated.clone(), |bar, res| {
                                        let copy_t = res.text.clone();
                                        bar.child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(6.0))
                                                .child(small_pill_btn(
                                                    t,
                                                    "回填原文",
                                                    false,
                                                    cx.listener(|this, _, _, cx| {
                                                        cx.stop_propagation();
                                                        this.swap_translation_to_source(cx);
                                                    }),
                                                ))
                                                .child(small_pill_btn(
                                                    t,
                                                    "复制译文",
                                                    true,
                                                    cx.listener(move |this, _, _, cx| {
                                                        cx.stop_propagation();
                                                        let _ =
                                                            crate::clipboard::copy_text_to_clipboard(
                                                                &copy_t,
                                                            );
                                                        this.toast = ToastState::Success(
                                                            "已复制译文".into(),
                                                        );
                                                        cx.notify();
                                                    }),
                                                )),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .id("ocr-translated-scroll")
                                    .w_full()
                                    .min_h(t.sp(156.0))
                                    .max_h(t.sp(280.0))
                                    .overflow_y_scroll()
                                    .px(px(12.0))
                                    .py(px(10.0))
                                    .rounded(px(8.0))
                                    .bg(if translated.is_some() {
                                        rgb(t.accent_bg).into()
                                    } else {
                                        t.ctl_fill()
                                    })
                                    .border_1()
                                    .border_color(if translate_error.is_some() {
                                        rgb(t.danger_border).into()
                                    } else if translated.is_some() {
                                        rgb(t.accent_border).into()
                                    } else {
                                        t.hairline()
                                    })
                                    .child(if translating {
                                        div()
                                            .text_sm()
                                            .text_color(rgb(t.accent))
                                            .child("正在翻译…")
                                            .into_any_element()
                                    } else if let Some(err) = translate_error {
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap(px(10.0))
                                            .child(
                                                div()
                                                    .text_sm()
                                                    .text_color(rgb(t.danger))
                                                    .child(format!("翻译失败：{err}")),
                                            )
                                            .child(
                                                div().flex().child(small_pill_btn(
                                                    t,
                                                    "重试",
                                                    false,
                                                    cx.listener(|this, _, _, cx| {
                                                        cx.stop_propagation();
                                                        this.translate_ocr_content(cx);
                                                    }),
                                                )),
                                            )
                                            .into_any_element()
                                    } else if translated.is_some() {
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap(px(4.0))
                                            .children(translated_lines.iter().map(|line| {
                                                div()
                                                    .text_size(t.fs(14.5))
                                                    .text_color(rgb(t.text_primary))
                                                    .child(line.clone())
                                            }))
                                            .into_any_element()
                                    } else if !translator_available {
                                        div()
                                            .text_sm()
                                            .text_color(rgb(t.text_muted))
                                            .child("未检测到 curl，无法发起在线翻译")
                                            .into_any_element()
                                    } else {
                                        div()
                                            .text_sm()
                                            .text_color(rgb(t.text_muted))
                                            .child(
                                                "点击「立即翻译」、按 Enter 或切换目标语言即可在此显示译文",
                                            )
                                            .into_any_element()
                                    }),
                            ),
                    ),
            )
            .when(has_text, |page| {
                page.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_end()
                        .child(
                            studio_pill_button(
                                "ocr-hub-generate-qr",
                                t,
                                "生成二维码",
                                Some("qr-code.svg"),
                                PillTone::Secondary,
                                cx.listener(move |this, _, window, cx| {
                                    this.dispatch_action(
                                        HubAction::GenerateQr(Some(full_text_qr.clone())),
                                        window,
                                        cx,
                                    );
                                }),
                            )
                            .h(t.sp(32.0)),
                        ),
                )
            })
    }

    // -------------------------------------------------------------------------
    // View 4: Color Picker & Synced Palette
    // -------------------------------------------------------------------------

    fn render_tool_color(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        let active = self.active_color;
        let hex_val = format_color(active, ColorFormat::Hex);
        let rgb_val = format_color(active, ColorFormat::Rgb);
        let hsl_val = format_color(active, ColorFormat::Hsl);
        let color_note = format!("{hex_val}\n{rgb_val}\n{hsl_val}");
        let color_note_pin = color_note.clone();
        let color_u32 = ((active[0] as u32) << 16) | ((active[1] as u32) << 8) | (active[2] as u32);
        let palette = self.color_palette.clone();

        div()
            .id("tool-color-scroll")
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scroll()
            .track_scroll(&self.main_scroll)
            .p(px(24.0))
            .flex()
            .flex_col()
            .gap(px(16.0))
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_row()
                    .gap(px(12.0))
                    .child(color_picker_hero_card(
                        t,
                        cx.listener(|this, _, window, cx| {
                            this.dispatch_action(HubAction::ColorPicker, window, cx);
                        }),
                    ))
                    .child(
                        surface_card_box(t)
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .w_full()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(14.0))
                                    .child(
                                        div()
                                            .size(t.sp(84.0))
                                            .flex_shrink_0()
                                            .rounded(px(10.0))
                                            .bg(rgb(color_u32))
                                            .border_1()
                                            .border_color(t.hairline_strong()),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .flex()
                                            .flex_col()
                                            .gap(px(4.0))
                                            .child(color_value_row(
                                                t,
                                                "HEX",
                                                &hex_val,
                                                cx.listener(|this, _, _, cx| {
                                                    this.copy_active_color_format(
                                                        ColorFormat::Hex,
                                                        cx,
                                                    );
                                                }),
                                            ))
                                            .child(color_value_row(
                                                t,
                                                "RGB",
                                                &rgb_val,
                                                cx.listener(|this, _, _, cx| {
                                                    this.copy_active_color_format(
                                                        ColorFormat::Rgb,
                                                        cx,
                                                    );
                                                }),
                                            ))
                                            .child(color_value_row(
                                                t,
                                                "HSL",
                                                &hsl_val,
                                                cx.listener(|this, _, _, cx| {
                                                    this.copy_active_color_format(
                                                        ColorFormat::Hsl,
                                                        cx,
                                                    );
                                                }),
                                            )),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .justify_end()
                                    .gap(px(6.0))
                                    .child(small_pill_btn(
                                        t,
                                        "生成色卡 →",
                                        false,
                                        cx.listener(move |this, _, _, cx| {
                                            this.open_in_card_page(
                                                CardMode::TextNote,
                                                &color_note,
                                                None,
                                                cx,
                                            );
                                        }),
                                    ))
                                    .child(small_pill_btn(
                                        t,
                                        "直接贴图",
                                        true,
                                        cx.listener(move |this, _, window, cx| {
                                            this.dispatch_action(
                                                HubAction::PinText(color_note_pin.clone()),
                                                window,
                                                cx,
                                            );
                                        }),
                                    )),
                            ),
                    ),
            )
            .child(
                surface_card(t)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(rgb(t.text_primary))
                                    .child(format!("历史色板（{} / 24）", palette.len())),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(t.text_muted))
                                    .child("点击色块复制 HEX"),
                            ),
                    )
                    .child(divider(t))
                    .child(if palette.is_empty() {
                        div()
                            .py(px(40.0))
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap(px(10.0))
                            .child(
                                svg()
                                    .path("palette.svg")
                                    .size(t.sp(44.0))
                                    .text_color(rgb(t.text_muted)),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(rgb(t.text_muted))
                                    .child("尚无取色历史 · 左侧「屏幕放大取色」会自动沉淀色卡"),
                            )
                            .into_any_element()
                    } else {
                        div()
                            .w_full()
                            .flex()
                            .flex_wrap()
                            .gap(px(10.0))
                            .children(palette.into_iter().map(|c| {
                                let is_cur = c == active;
                                let c_hex = color_history::format_hex(c);
                                let c_u32 =
                                    ((c[0] as u32) << 16) | ((c[1] as u32) << 8) | (c[2] as u32);
                                let hover_b = t.hairline_strong();
                                let del_hover = t.danger;
                                div()
                                    .w(t.sp(124.0))
                                    .p(px(8.0))
                                    .rounded(px(10.0))
                                    .bg(if is_cur {
                                        rgb(t.accent_bg).into()
                                    } else {
                                        t.ctl_fill()
                                    })
                                    .border_1()
                                    .border_color(if is_cur {
                                        rgb(t.accent).into()
                                    } else {
                                        t.hairline()
                                    })
                                    .flex()
                                    .flex_col()
                                    .gap(px(6.0))
                                    .cursor_pointer()
                                    .hover(move |s| {
                                        s.border_color(if is_cur {
                                            rgb(t.accent).into()
                                        } else {
                                            hover_b
                                        })
                                    })
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, _, cx| {
                                            this.select_palette_color(c, cx);
                                        }),
                                    )
                                    .child(
                                        div()
                                            .w_full()
                                            .h(t.sp(44.0))
                                            .rounded(px(7.0))
                                            .bg(rgb(c_u32))
                                            .border_1()
                                            .border_color(t.hairline()),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .child(
                                                div()
                                                    .whitespace_nowrap()
                                                    .text_size(t.fs(12.5))
                                                    .font_weight(gpui::FontWeight::MEDIUM)
                                                    .text_color(rgb(t.text_primary))
                                                    .child(c_hex),
                                            )
                                            .child(
                                                div()
                                                    .px(px(4.0))
                                                    .text_sm()
                                                    .text_color(rgb(t.text_muted))
                                                    .hover(move |s| s.text_color(rgb(del_hover)))
                                                    .on_mouse_down(
                                                        MouseButton::Left,
                                                        cx.listener(move |this, _, _, cx| {
                                                            cx.stop_propagation();
                                                            this.remove_palette_color(c, cx);
                                                        }),
                                                    )
                                                    .child("×"),
                                            ),
                                    )
                            }))
                            .into_any_element()
                    }),
            )
    }

    // -------------------------------------------------------------------------
    // View 5: QR & Text Note Card
    // -------------------------------------------------------------------------

    fn render_tool_qr(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        let card_mode = self.card_mode;
        let current_text = self.card_text_input.read(cx).content.trim().to_string();
        let decoded_qr = self.card_decoded_qr.clone();
        let preview_img = self.card_preview_img.clone();
        let stack_preview = f32::from(window.viewport_size().width) < 820.0 * t.ui_scale();

        div()
            .id("tool-qr-scroll")
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scroll()
            .track_scroll(&self.main_scroll)
            .p(px(24.0))
            .flex()
            .flex_col()
            .gap(px(16.0))
            .child(
                div()
                    .w_full()
                    .flex()
                    .gap(px(12.0))
                    .child(tool_hero_trigger(
                        t,
                        "屏幕扫码",
                        "框选二维码并复制",
                        "scan-qr.svg",
                        true,
                        cx.listener(|this, _, window, cx| {
                            this.dispatch_action(HubAction::ScanQr, window, cx);
                        }),
                    ))
                    .child(tool_hero_trigger(
                        t,
                        "图片解码",
                        "从本地图片识别",
                        "folder-open.svg",
                        false,
                        cx.listener(|this, _, _, cx| {
                            this.pick_and_scan_qr_file(cx);
                        }),
                    ))
                    .child(tool_hero_trigger(
                        t,
                        "读取剪贴板",
                        "载入文本生成卡片",
                        "edit-copy.svg",
                        false,
                        cx.listener(|this, _, _, cx| {
                            this.load_clipboard_into_card(cx);
                        }),
                    )),
            )
            .child(
                div()
                    .w_full()
                    .flex()
                    .when(stack_preview, |d| d.flex_col())
                    .when(!stack_preview, |d| d.flex_row())
                    .gap(px(12.0))
                    .child(
                        surface_card_box(t)
                            .when(!stack_preview, |d| d.flex_1().min_w_0())
                            .when(stack_preview, |d| d.w_full())
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                            .text_color(rgb(t.text_primary))
                                            .child("内容与样式"),
                                    )
                                    .child(
                                        segmented_trough(t)
                                            .child(filter_pill(
                                                "card-mode-qr",
                                                t,
                                                "二维码".to_string(),
                                                card_mode == CardMode::QrCode,
                                                cx.listener(|this, _, _, cx| {
                                                    this.card_mode = CardMode::QrCode;
                                                    this.rebuild_card_preview(cx);
                                                }),
                                            ))
                                            .child(filter_pill(
                                                "card-mode-note",
                                                t,
                                                "便签卡".to_string(),
                                                card_mode == CardMode::TextNote,
                                                cx.listener(|this, _, _, cx| {
                                                    this.card_mode = CardMode::TextNote;
                                                    this.rebuild_card_preview(cx);
                                                }),
                                            )),
                                    ),
                            )
                            .child(divider(t))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(div().flex_1().min_w_0().child(inline_input_box(
                                        t,
                                        self.card_text_input.clone(),
                                        "输入网址或文字后按 Enter 实时预览",
                                        window,
                                        cx,
                                    )))
                                    .child(small_pill_btn(
                                        t,
                                        "预览",
                                        true,
                                        cx.listener(|this, _, _, cx| {
                                            this.rebuild_card_preview(cx);
                                        }),
                                    )),
                            )
                            .when_some(decoded_qr, |col, decoded| {
                                let is_url = qr::is_http_url(&decoded);
                                let copy_d = decoded.clone();
                                let open_d = decoded.clone();
                                col.child(divider(t)).child(
                                    div()
                                        .p(px(10.0))
                                        .rounded(px(8.0))
                                        .bg(rgb(t.success_bg))
                                        .border_1()
                                        .border_color(rgb(t.success_border))
                                        .flex()
                                        .flex_col()
                                        .gap(px(6.0))
                                        .child(
                                            div()
                                                .text_size(t.fs(13.0))
                                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                                .text_color(rgb(t.success))
                                                .child("二维码解析结果"),
                                        )
                                        .child(
                                            div()
                                                .text_sm()
                                                .text_color(rgb(t.text_primary))
                                                .child(decoded),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .gap(px(6.0))
                                                .child(small_pill_btn(
                                                    t,
                                                    "复制内容",
                                                    false,
                                                    cx.listener(move |this, _, _, cx| {
                                                        let _ =
                                                            crate::clipboard::copy_text_to_clipboard(
                                                                &copy_d,
                                                            );
                                                        this.toast =
                                                            ToastState::Success("已复制".into());
                                                        cx.notify();
                                                    }),
                                                ))
                                                .when(is_url, |r| {
                                                    r.child(small_pill_btn(
                                                        t,
                                                        "打开链接",
                                                        true,
                                                        cx.listener(move |this, _, _, _| {
                                                            (this.on_open_path)(Path::new(
                                                                &open_d,
                                                            ));
                                                        }),
                                                    ))
                                                }),
                                        ),
                                )
                            }),
                    )
                    .child(
                        surface_card_box(t)
                            .when(!stack_preview, |d| d.w(t.sp(292.0)).flex_shrink_0())
                            .when(stack_preview, |d| d.w_full())
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(rgb(t.text_primary))
                                    .child("实时卡片预览"),
                            )
                            .child(divider(t))
                            .child(
                                div()
                                    .w_full()
                                    .h(t.sp(196.0))
                                    .rounded(px(10.0))
                                    .bg(t.thumb_well())
                                    .border_1()
                                    .border_color(t.hairline())
                                    .p(px(10.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(if let Some(render_img) = preview_img {
                                        img(render_img)
                                            .size_full()
                                            .object_fit(ObjectFit::Contain)
                                            .into_any_element()
                                    } else {
                                        svg()
                                            .path(match card_mode {
                                                CardMode::QrCode => "qr-code.svg",
                                                CardMode::TextNote => "sticky.svg",
                                            })
                                            .size(t.sp(40.0))
                                            .text_color(rgb(t.text_muted))
                                            .into_any_element()
                                    }),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(4.0))
                                    .child(small_pill_btn(
                                        t,
                                        "复制",
                                        false,
                                        cx.listener(|this, _, _, cx| {
                                            this.copy_card_preview(cx);
                                        }),
                                    ))
                                    .child(small_pill_btn(
                                        t,
                                        "保存",
                                        false,
                                        cx.listener(|this, _, _, cx| {
                                            this.save_card_preview(cx);
                                        }),
                                    ))
                                    .child(small_pill_btn(
                                        t,
                                        "贴到桌面",
                                        true,
                                        cx.listener(move |this, _, window, cx| {
                                            let action = match (card_mode, current_text.is_empty())
                                            {
                                                (CardMode::QrCode, false) => {
                                                    HubAction::GenerateQr(Some(
                                                        current_text.clone(),
                                                    ))
                                                }
                                                (CardMode::QrCode, true) => {
                                                    HubAction::GenerateQr(None)
                                                }
                                                (CardMode::TextNote, false) => {
                                                    HubAction::PinText(current_text.clone())
                                                }
                                                (CardMode::TextNote, true) => {
                                                    HubAction::PinClipboard
                                                }
                                            };
                                            this.dispatch_action(action, window, cx);
                                        }),
                                    )),
                            ),
                    ),
            )
    }

    // -------------------------------------------------------------------------
    // View 6: Settings (4 Clean Sub-Sections)
    // -------------------------------------------------------------------------

    fn render_settings(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        let section = self.settings_section;

        div()
            .id("settings-scroll")
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scroll()
            .track_scroll(&self.main_scroll)
            .p(px(24.0))
            .flex()
            .flex_col()
            .gap(px(18.0))
            .child(
                segmented_trough(t)
                    .child(filter_pill(
                        "settings-tab-general",
                        t,
                        "常规".to_string(),
                        section == SettingsSection::General,
                        cx.listener(|this, _, _, cx| {
                            this.settings_section = SettingsSection::General;
                            cx.notify();
                        }),
                    ))
                    .child(filter_pill(
                        "settings-tab-capture",
                        t,
                        "截图与录屏".to_string(),
                        section == SettingsSection::Capture,
                        cx.listener(|this, _, _, cx| {
                            this.settings_section = SettingsSection::Capture;
                            cx.notify();
                        }),
                    ))
                    .child(filter_pill(
                        "settings-tab-ocr",
                        t,
                        "OCR".to_string(),
                        section == SettingsSection::OcrModels,
                        cx.listener(|this, _, _, cx| {
                            this.settings_section = SettingsSection::OcrModels;
                            cx.notify();
                        }),
                    ))
                    .child(filter_pill(
                        "settings-tab-external",
                        t,
                        "自定义".to_string(),
                        section == SettingsSection::External,
                        cx.listener(|this, _, _, cx| {
                            this.settings_section = SettingsSection::External;
                            cx.notify();
                        }),
                    )),
            )
            .child(match section {
                SettingsSection::General => self.render_general_settings(cx).into_any_element(),
                SettingsSection::Capture => self.render_capture_settings(cx).into_any_element(),
                SettingsSection::OcrModels => self.render_ocr_settings(cx).into_any_element(),
                SettingsSection::External => {
                    self.render_external_settings(window, cx).into_any_element()
                }
            })
    }

    fn render_general_settings(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        let media_root = self
            .status
            .screenshots_dir_resolved
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| self.status.screenshots_dir_resolved.clone());
        let media_root_label = compact_home_path(&media_root);
        let naming_preset = normalize_filename_preset(&self.config.filename_template);
        let notification = self.config.notification;
        let tray_running = self.status.tray_running;
        let tray_autostart = self.status.tray_autostart;
        let launch = if self.config.launch.eq_ignore_ascii_case("tray") {
            "tray"
        } else {
            "studio"
        };
        let health_checks = self.status.health_checks.clone();

        div()
            .flex()
            .flex_col()
            .gap(px(16.0))
            .child(settings_group(
                t,
                "存储",
                None,
                surface_card(t)
                    .child(path_row(
                        t,
                        "folder-open.svg",
                        "数据目录",
                        &media_root_label,
                        "打开",
                        cx.listener(move |this, _, _, _| {
                            let _ = std::fs::create_dir_all(&media_root);
                            (this.on_open_path)(&media_root);
                        }),
                    ))
                    .child(divider(t))
                    .child(segmented_row(
                        t,
                        "draw-text.svg",
                        "文件命名",
                        naming_preset,
                        &[
                            (DEFAULT_FILENAME_PRESET, "时间戳"),
                            ("%a_%Y%m%d-%H%M%S", "应用+时间"),
                            ("shot_%Y%m%d_%i", "序号"),
                        ],
                        cx,
                        |this, val, cx| {
                            this.config.filename_template = val.to_string();
                            this.persist_change("已保存", cx);
                        },
                    )),
            ))
            .child(settings_group(
                t,
                "应用",
                None,
                surface_card(t)
                    .child(segmented_row(
                        t,
                        "settings.svg",
                        "启动方式",
                        launch,
                        &[("studio", "打开工作台"), ("tray", "驻留托盘")],
                        cx,
                        |this, val, cx| {
                            this.config.launch = val.to_string();
                            this.persist_change("已保存", cx);
                        },
                    ))
                    .child(divider(t))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(10.0))
                            .child(row_icon_label(t, "hyshot-mark.svg", "系统托盘"))
                            .child(if tray_running {
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(div().size(t.sp(7.0)).rounded_full().bg(rgb(t.success)))
                                    .child(
                                        div()
                                            .text_size(t.fs(13.0))
                                            .text_color(rgb(t.success))
                                            .child("运行中"),
                                    )
                                    .into_any_element()
                            } else {
                                small_pill_btn(
                                    t,
                                    "启动",
                                    true,
                                    cx.listener(|this, _, _, cx| {
                                        (this.on_launch_tray)();
                                        this.status.tray_running = true;
                                        this.toast = ToastState::Success("托盘已启动".into());
                                        cx.notify();
                                    }),
                                )
                                .into_any_element()
                            }),
                    )
                    .child(divider(t))
                    .child(compact_toggle_row(
                        t,
                        "play.svg",
                        "开机自启",
                        tray_autostart,
                        cx.listener(|this, _, _, cx| {
                            let next = !this.status.tray_autostart;
                            match (this.on_toggle_tray_autostart)(next) {
                                Ok(()) => {
                                    this.status.tray_autostart = next;
                                    this.toast = ToastState::Success(if next {
                                        "已开启自启".into()
                                    } else {
                                        "已关闭自启".into()
                                    });
                                }
                                Err(err) => {
                                    this.toast = ToastState::Error(format!("{err}"));
                                }
                            }
                            cx.notify();
                        }),
                    ))
                    .child(divider(t))
                    .child(compact_toggle_row(
                        t,
                        "sparkles.svg",
                        "桌面通知",
                        notification,
                        cx.listener(|this, _, _, cx| {
                            this.config.notification = !this.config.notification;
                            this.persist_change("已保存", cx);
                        }),
                    )),
            ))
            .when(cfg!(target_os = "macos"), |col| {
                col.child(settings_group(
                    t,
                    "全局快捷键",
                    Some("菜单栏托盘运行中生效，也可在 config.toml [hotkeys] 自定义".into()),
                    surface_card(t)
                        .child(segmented_row(
                            t,
                            "capture-area.svg",
                            "智能截图",
                            self.config.hotkeys_capture.as_str(),
                            &[
                                ("alt+shift+a", "⌥⇧A"),
                                ("cmd+shift+1", "⌘⇧1"),
                                ("ctrl+shift+a", "⌃⇧A"),
                            ],
                            cx,
                            |this, val, cx| {
                                this.config.hotkeys_capture = val.to_string();
                                this.persist_change("已保存（重启托盘生效）", cx);
                            },
                        ))
                        .child(divider(t))
                        .child(segmented_row(
                            t,
                            "capture-record.svg",
                            "区域录屏",
                            self.config.hotkeys_record.as_str(),
                            &[
                                ("alt+shift+r", "⌥⇧R"),
                                ("cmd+shift+2", "⌘⇧2"),
                                ("ctrl+shift+r", "⌃⇧R"),
                            ],
                            cx,
                            |this, val, cx| {
                                this.config.hotkeys_record = val.to_string();
                                this.persist_change("已保存（重启托盘生效）", cx);
                            },
                        ))
                        .child(divider(t))
                        .child(segmented_row(
                            t,
                            "capture-longshot.svg",
                            "滚动长截图",
                            self.config.hotkeys_longshot.as_str(),
                            &[
                                ("alt+shift+l", "⌥⇧L"),
                                ("cmd+shift+6", "⌘⇧6"),
                                ("ctrl+shift+l", "⌃⇧L"),
                            ],
                            cx,
                            |this, val, cx| {
                                this.config.hotkeys_longshot = val.to_string();
                                this.persist_change("已保存（重启托盘生效）", cx);
                            },
                        ))
                        .child(divider(t))
                        .child(segmented_row(
                            t,
                            "ocr.svg",
                            "文字识别",
                            self.config.hotkeys_ocr.as_str(),
                            &[
                                ("alt+shift+o", "⌥⇧O"),
                                ("cmd+shift+7", "⌘⇧7"),
                                ("ctrl+shift+o", "⌃⇧O"),
                            ],
                            cx,
                            |this, val, cx| {
                                this.config.hotkeys_ocr = val.to_string();
                                this.persist_change("已保存（重启托盘生效）", cx);
                            },
                        )),
                ))
            })
            .child(settings_group(
                t,
                if cfg!(target_os = "macos") {
                    "系统权限与状态"
                } else {
                    "环境状态"
                },
                Some(t.source_label.clone()),
                surface_card(t)
                    .child(div().flex().flex_wrap().gap(px(8.0)).children(
                        health_checks.into_iter().map(|hc| {
                            div()
                                .px(t.sp(11.0))
                                .py(t.sp(5.0))
                                .rounded(px(999.0))
                                .bg(t.ctl_fill())
                                .border_1()
                                .border_color(t.hairline())
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(div().size(t.sp(7.0)).rounded_full().bg(rgb(if hc.ok {
                                    t.success
                                } else {
                                    t.danger
                                })))
                                .child(
                                    div()
                                        .text_size(t.fs(12.5))
                                        .text_color(rgb(t.text_primary))
                                        .child(hc.name),
                                )
                        }),
                    ))
                    .when(cfg!(target_os = "macos"), |c| {
                        c.child(divider(t)).child(path_row(
                            t,
                            "settings.svg",
                            "系统隐私设置",
                            "授予屏幕录制与输入监控权限",
                            "打开系统设置",
                            cx.listener(|this, _, _, _| {
                                (this.on_open_path)(Path::new(
                                    "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture",
                                ));
                            }),
                        ))
                    }),
            ))
    }

    fn render_capture_settings(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        let file_type = normalize_file_type_key(&self.config.file_type);
        let self_timer_str = self.config.self_timer_seconds.to_string();
        let active_tool = normalize_default_tool(&self.config.editor.active_tool);
        let auto_deactivate = self.config.editor.auto_deactivate_tool_after_draw;
        let exit_copy = self.config.editor.exit_after_copy;
        let exit_save = self.config.editor.exit_after_save;

        let rec_format = normalize_record_format_key(&self.config.record_format);
        let rec_is_gif = is_gif_format(rec_format);
        let rec_quality = normalize_record_quality_key(&self.config.record_quality);
        let rec_fps = if rec_is_gif {
            effective_gif_fps(self.config.record_fps).to_string()
        } else {
            self.config.record_fps.to_string()
        };
        let rec_fps_options: &[(&'static str, &'static str)] = if rec_is_gif {
            &[("10", "10fps"), ("15", "15fps"), ("24", "24fps")]
        } else {
            &[("24", "24fps"), ("30", "30fps"), ("60", "60fps")]
        };
        let rec_hide_cursor = self.config.record_hide_cursor;
        let rec_audio = self.config.record_audio;
        let rec_show_keys = self.config.record_show_keys;
        let rec_keys_pos = normalize_record_keys_position_key(&self.config.record_keys_position);
        let rec_after = normalize_record_after_save_key(&self.config.record_after_save);
        let ls_fps = effective_longshot_fps(self.config.longshot_fps).to_string();
        let ls_after = normalize_longshot_after_save_key(&self.config.longshot_after_save);

        div()
            .flex()
            .flex_col()
            .gap(px(16.0))
            .child(settings_group(
                t,
                "截图与标注",
                None,
                surface_card(t)
                    .child(segmented_row_id(
                        "shot-format",
                        t,
                        "capture-area.svg",
                        "格式",
                        file_type,
                        &[("png", "PNG"), ("jpeg", "JPEG")],
                        cx,
                        |this, val, cx| {
                            this.config.file_type = val.to_string();
                            this.persist_change("已保存", cx);
                        },
                    ))
                    .child(divider(t))
                    .child(segmented_row(
                        t,
                        "timer.svg",
                        "默认延时",
                        &self_timer_str,
                        &[("0", "关闭"), ("3", "3s"), ("5", "5s"), ("10", "10s")],
                        cx,
                        |this, val, cx| {
                            if let Ok(v) = val.parse::<u32>() {
                                this.config.self_timer_seconds = v;
                                this.persist_change("已保存", cx);
                            }
                        },
                    ))
                    .child(divider(t))
                    .child(icon_segmented_row(
                        "shot-tool",
                        t,
                        "capture-annotate.svg",
                        "默认工具",
                        active_tool,
                        &[
                            ("None", "capture-area.svg", None),
                            ("Rectangle", "draw-rectangle.svg", None),
                            ("Arrow", "draw-arrow.svg", None),
                            ("Pencil", "draw-freehand.svg", None),
                            ("Mosaic", "pixelart-trace.svg", None),
                        ],
                        cx,
                        |this, val, cx| {
                            this.config.editor.active_tool = val.to_string();
                            this.persist_change("已保存", cx);
                        },
                    ))
                    .child(divider(t))
                    .child(compact_toggle_row(
                        t,
                        "cursor-pointer.svg",
                        "画完回指针",
                        auto_deactivate,
                        cx.listener(|this, _, _, cx| {
                            this.config.editor.auto_deactivate_tool_after_draw =
                                !this.config.editor.auto_deactivate_tool_after_draw;
                            this.persist_change("已保存", cx);
                        }),
                    ))
                    .child(divider(t))
                    .child(compact_toggle_row(
                        t,
                        "edit-copy.svg",
                        "复制后关闭",
                        exit_copy,
                        cx.listener(|this, _, _, cx| {
                            this.config.editor.exit_after_copy =
                                !this.config.editor.exit_after_copy;
                            this.persist_change("已保存", cx);
                        }),
                    ))
                    .child(divider(t))
                    .child(compact_toggle_row(
                        t,
                        "document-save.svg",
                        "保存后关闭",
                        exit_save,
                        cx.listener(|this, _, _, cx| {
                            this.config.editor.exit_after_save =
                                !this.config.editor.exit_after_save;
                            this.persist_change("已保存", cx);
                        }),
                    )),
            ))
            .child(settings_group(
                t,
                "录屏",
                None,
                surface_card(t)
                    .child(segmented_row_id(
                        "rec-format",
                        t,
                        "capture-record.svg",
                        "格式",
                        rec_format,
                        &[("mp4", "MP4"), ("gif", "GIF")],
                        cx,
                        |this, val, cx| {
                            this.config.record_format = val.to_string();
                            this.config.record_fps =
                                adjust_fps_for_record_format(this.config.record_fps, val);
                            this.persist_change("已保存", cx);
                        },
                    ))
                    .child(divider(t))
                    .child(segmented_row_id(
                        "rec-quality",
                        t,
                        "sliders.svg",
                        "画质",
                        rec_quality,
                        &[("compact", "紧凑"), ("balanced", "均衡"), ("high", "高清")],
                        cx,
                        |this, val, cx| {
                            this.config.record_quality = val.to_string();
                            this.persist_change("已保存", cx);
                        },
                    ))
                    .child(divider(t))
                    .child(segmented_row_id(
                        "rec-fps",
                        t,
                        "timer.svg",
                        "帧率",
                        &rec_fps,
                        rec_fps_options,
                        cx,
                        |this, val, cx| {
                            if let Ok(v) = val.parse::<u32>() {
                                this.config.record_fps = v;
                                this.persist_change("已保存", cx);
                            }
                        },
                    ))
                    .child(divider(t))
                    .child(compact_toggle_row(
                        t,
                        "cursor-pointer.svg",
                        "录制光标",
                        !rec_hide_cursor,
                        cx.listener(|this, _, _, cx| {
                            this.config.record_hide_cursor = !this.config.record_hide_cursor;
                            this.persist_change("已保存", cx);
                        }),
                    ))
                    .when(!rec_is_gif, |card| {
                        card.child(divider(t)).child(compact_toggle_row(
                            t,
                            "volume-on.svg",
                            "录制声音",
                            rec_audio,
                            cx.listener(|this, _, _, cx| {
                                this.config.record_audio = !this.config.record_audio;
                                this.persist_change("已保存", cx);
                            }),
                        ))
                    })
                    .child(divider(t))
                    .child(compact_toggle_row(
                        t,
                        "keyboard.svg",
                        "显示键位",
                        rec_show_keys,
                        cx.listener(|this, _, _, cx| {
                            this.config.record_show_keys = !this.config.record_show_keys;
                            this.persist_change("已保存", cx);
                        }),
                    ))
                    .when(rec_show_keys, |card| {
                        card.child(divider(t)).child(segmented_row_id(
                            "rec-keys-pos",
                            t,
                            "horizontal.svg",
                            "键位位置",
                            rec_keys_pos,
                            &[
                                ("bottom-left", "左下"),
                                ("bottom-center", "居中"),
                                ("bottom-right", "右下"),
                            ],
                            cx,
                            |this, val, cx| {
                                this.config.record_keys_position = val.to_string();
                                this.persist_change("已保存", cx);
                            },
                        ))
                    })
                    .child(divider(t))
                    .child(icon_segmented_row(
                        "rec-after",
                        t,
                        "dialog-ok.svg",
                        "完成后",
                        rec_after,
                        &[
                            ("save", "document-save.svg", Some("保存")),
                            ("copy", "edit-copy.svg", Some("复制")),
                            ("open", "open-external.svg", Some("打开")),
                        ],
                        cx,
                        |this, val, cx| {
                            this.config.record_after_save = val.to_string();
                            this.persist_change("已保存", cx);
                        },
                    )),
            ))
            .child(settings_group(
                t,
                "长截图",
                None,
                surface_card(t)
                    .child(segmented_row_id(
                        "ls-fps",
                        t,
                        "timer.svg",
                        "帧率",
                        &ls_fps,
                        &[("24", "24fps"), ("30", "30fps"), ("60", "60fps")],
                        cx,
                        |this, val, cx| {
                            if let Ok(v) = val.parse::<u32>() {
                                this.config.longshot_fps = v;
                                this.persist_change("已保存", cx);
                            }
                        },
                    ))
                    .child(divider(t))
                    .child(icon_segmented_row(
                        "ls-after",
                        t,
                        "capture-longshot.svg",
                        "完成后",
                        ls_after,
                        &[
                            ("save", "document-save.svg", Some("保存")),
                            ("copy", "edit-copy.svg", Some("复制")),
                            ("edit", "capture-annotate.svg", Some("标注")),
                            ("open", "open-external.svg", Some("打开")),
                        ],
                        cx,
                        |this, val, cx| {
                            this.config.longshot_after_save = val.to_string();
                            this.persist_change("已保存", cx);
                        },
                    )),
            ))
    }

    fn render_ocr_settings(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        let ocr_order = self.config.ocr.ordered_all_presets();
        let ocr_total = ocr_order.len();
        let ocr_auto_dl = self.config.ocr.auto_download;
        let ocr_downloading = self.ocr_downloading;

        settings_group(
            t,
            "离线 OCR 模型",
            None,
            surface_card(t)
                .child(compact_toggle_row(
                    t,
                    "ocr.svg",
                    "自动下载",
                    ocr_auto_dl,
                    cx.listener(|this, _, _, cx| {
                        this.toggle_ocr_auto_download(cx);
                    }),
                ))
                .child(divider(t))
                .children(ocr_order.into_iter().enumerate().map(|(idx, preset)| {
                    let installed = self.is_preset_cached_installed(preset);
                    let is_downloading = ocr_downloading == Some(preset);
                    let can_up = idx > 0;
                    let can_down = idx + 1 < ocr_total;
                    let is_primary = idx == 0;

                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(10.0))
                        .py(px(4.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap(px(10.0))
                                .child(
                                    div()
                                        .px(t.sp(8.0))
                                        .py(t.sp(3.0))
                                        .rounded(px(6.0))
                                        .bg(rgb(if is_primary { t.accent_bg } else { t.bg_input }))
                                        .text_size(t.fs(12.5))
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .text_color(rgb(if is_primary {
                                            t.accent
                                        } else {
                                            t.text_secondary
                                        }))
                                        .child(format!("#{}", idx + 1)),
                                )
                                .child(
                                    div()
                                        .whitespace_nowrap()
                                        .text_sm()
                                        .font_weight(gpui::FontWeight::MEDIUM)
                                        .text_color(rgb(t.text_primary))
                                        .child(preset.label()),
                                )
                                .child(
                                    div()
                                        .text_size(t.fs(12.5))
                                        .text_color(rgb(t.text_muted))
                                        .child(preset.subtitle()),
                                ),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .px(t.sp(9.0))
                                        .py(t.sp(3.0))
                                        .rounded(px(999.0))
                                        .bg(if installed {
                                            rgb(t.success_bg).into()
                                        } else {
                                            t.ctl_fill()
                                        })
                                        .border_1()
                                        .border_color(if installed {
                                            rgb(t.success_border).into()
                                        } else {
                                            t.hairline()
                                        })
                                        .whitespace_nowrap()
                                        .text_xs()
                                        .text_color(rgb(if installed {
                                            t.success
                                        } else {
                                            t.text_muted
                                        }))
                                        .child(if installed { "已就绪" } else { "未下载" }),
                                )
                                .child(reorder_btn(
                                    t,
                                    "↑",
                                    can_up,
                                    cx.listener(move |this, _, _, cx| {
                                        this.move_ocr_preset(idx, -1, cx);
                                    }),
                                ))
                                .child(reorder_btn(
                                    t,
                                    "↓",
                                    can_down,
                                    cx.listener(move |this, _, _, cx| {
                                        this.move_ocr_preset(idx, 1, cx);
                                    }),
                                ))
                                .child(if is_downloading {
                                    div()
                                        .px(t.sp(10.0))
                                        .py(t.sp(4.5))
                                        .rounded(px(6.0))
                                        .bg(rgb(t.bg_input))
                                        .whitespace_nowrap()
                                        .text_size(t.fs(12.5))
                                        .text_color(rgb(t.text_secondary))
                                        .child("下载中…")
                                        .into_any_element()
                                } else if !installed {
                                    small_pill_btn(
                                        t,
                                        "下载",
                                        true,
                                        cx.listener(move |this, _, _, cx| {
                                            this.download_ocr_preset(preset, cx);
                                        }),
                                    )
                                    .into_any_element()
                                } else {
                                    icon_square_btn(
                                        t,
                                        "trash.svg",
                                        t.text_secondary,
                                        cx.listener(move |this, _, _, cx| {
                                            this.delete_ocr_preset(preset, cx);
                                        }),
                                    )
                                    .into_any_element()
                                }),
                        )
                })),
        )
    }

    fn render_external_settings(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = &self.theme;
        let ext_items: Vec<(String, HubExternalTool)> = self
            .config
            .external
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();

        settings_group(
            t,
            "自定义命令",
            None,
            surface_card(t)
                .when(ext_items.is_empty(), |card| {
                    card.child(
                        div()
                            .py(px(8.0))
                            .text_sm()
                            .text_color(rgb(t.text_muted))
                            .child("暂无自定义命令"),
                    )
                })
                .children(ext_items.into_iter().map(|(name, tool)| {
                    let run_name = name.clone();
                    let del_name = name.clone();
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(10.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap(px(9.0))
                                .child(
                                    svg()
                                        .path(if name.eq_ignore_ascii_case("ocr") {
                                            "ocr.svg"
                                        } else {
                                            "sparkles.svg"
                                        })
                                        .size(t.sp(17.0))
                                        .text_color(rgb(t.text_secondary)),
                                )
                                .child(
                                    div()
                                        .text_sm()
                                        .font_weight(gpui::FontWeight::MEDIUM)
                                        .text_color(rgb(t.text_primary))
                                        .child(name),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .text_size(t.fs(12.5))
                                        .text_color(rgb(t.text_muted))
                                        .child(truncate_str(&tool.command, 44)),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(small_pill_btn(
                                    t,
                                    "运行",
                                    false,
                                    cx.listener(move |this, _, window, cx| {
                                        this.dispatch_action(
                                            HubAction::External(run_name.clone()),
                                            window,
                                            cx,
                                        );
                                    }),
                                ))
                                .child(icon_square_btn(
                                    t,
                                    "trash.svg",
                                    t.text_secondary,
                                    cx.listener(move |this, _, _, cx| {
                                        this.delete_external_tool(&del_name, cx);
                                    }),
                                )),
                        )
                }))
                .child(divider(t))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(div().w(t.sp(130.0)).child(inline_input_box(
                            t,
                            self.new_tool_name_input.clone(),
                            "名称",
                            window,
                            cx,
                        )))
                        .child(div().flex_1().min_w_0().child(inline_input_box(
                            t,
                            self.new_tool_cmd_input.clone(),
                            "命令（如 satty -f {path}）",
                            window,
                            cx,
                        )))
                        .child(small_pill_btn(
                            t,
                            "添加",
                            true,
                            cx.listener(|this, _, _, cx| {
                                this.add_external_tool(cx);
                            }),
                        )),
                ),
        )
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
            .border_1()
            .border_color(t.hairline_strong())
            .flex()
            .flex_row()
            .overflow_hidden()
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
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
                    "3" => this.navigate(Route::ToolOcr, cx),
                    "4" => this.navigate(Route::ToolColor, cx),
                    "5" => this.navigate(Route::ToolQr, cx),
                    "6" => this.navigate(Route::Settings, cx),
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

// =============================================================================
// Shared UI Primitives Aligned to System Theme Tokens
// =============================================================================

fn hex_rgb_to_array(hex: u32) -> [u8; 3] {
    [
        ((hex >> 16) & 0xFF) as u8,
        ((hex >> 8) & 0xFF) as u8,
        (hex & 0xFF) as u8,
    ]
}

fn hex_rgb_to_rgba_u8(hex: u32) -> [u8; 4] {
    [
        ((hex >> 16) & 0xFF) as u8,
        ((hex >> 8) & 0xFF) as u8,
        (hex & 0xFF) as u8,
        255,
    ]
}

fn thumb_cache_path(path: &Path, modified_secs: u64, size_bytes: u64) -> Option<PathBuf> {
    use std::hash::{Hash, Hasher};
    let cache_root = dirs::cache_dir()?.join("hyshot").join("thumbs");
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    path.hash(&mut hasher);
    modified_secs.hash(&mut hasher);
    size_bytes.hash(&mut hasher);
    Some(cache_root.join(format!("{:016x}.png", hasher.finish())))
}

fn decode_scaled_image_rgba(path: &Path, max_w: u32, max_h: u32) -> Option<RgbaImage> {
    let img = image::open(path).ok()?;
    Some(img.thumbnail(max_w, max_h).to_rgba8())
}

fn extract_video_frame_rgba(path: &Path, target_w: u32) -> Option<RgbaImage> {
    if let Some(poster) = crate::video_poster_path(path)
        && poster.is_file()
        && let Some(rgba) = decode_scaled_image_rgba(&poster, target_w, target_w)
    {
        return Some(rgba);
    }
    let is_gif = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("gif"));
    if is_gif {
        return decode_scaled_image_rgba(path, target_w, target_w);
    }
    None
}

fn load_or_build_thumbnail(
    path: &Path,
    kind: RecentKind,
    modified_secs: u64,
    size_bytes: u64,
    max_w: u32,
    max_h: u32,
) -> Option<(Arc<RgbaImage>, Arc<RenderImage>)> {
    let cache_path = thumb_cache_path(path, modified_secs, size_bytes);
    if let Some(cp) = &cache_path
        && cp.is_file()
        && let Ok(cached) = image::open(cp)
    {
        let rgba = cached.to_rgba8();
        let render = rgba_to_render_image(&rgba);
        return Some((Arc::new(rgba), render));
    }

    let rgba = match kind {
        RecentKind::Image => decode_scaled_image_rgba(path, max_w, max_h)?,
        RecentKind::Video => {
            let frame = extract_video_frame_rgba(path, max_w)?;
            if frame.width() > max_w || frame.height() > max_h {
                image::DynamicImage::ImageRgba8(frame)
                    .thumbnail(max_w, max_h)
                    .to_rgba8()
            } else {
                frame
            }
        }
    };

    if let Some(cp) = &cache_path {
        if let Some(parent) = cp.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = rgba.save_with_format(cp, image::ImageFormat::Png);
    }

    let render = rgba_to_render_image(&rgba);
    Some((Arc::new(rgba), render))
}

fn surface_card_box(t: &StudioTheme) -> gpui::Div {
    div()
        .p(px(20.0))
        .rounded(px(12.0))
        .bg(rgb(t.bg_surface))
        .border_1()
        .border_color(t.hairline())
        .shadow(t.card_shadows())
        .flex()
        .flex_col()
        .gap(px(12.0))
}

fn surface_card(t: &StudioTheme) -> gpui::Div {
    surface_card_box(t).w_full()
}

fn divider(t: &StudioTheme) -> impl IntoElement {
    hairline_divider(t)
}

fn section_label(t: &StudioTheme, label: &'static str) -> impl IntoElement {
    div()
        .text_size(t.fs(14.0))
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(rgb(t.text_primary))
        .child(label)
}

fn rail_group_label(t: &StudioTheme, label: &'static str) -> impl IntoElement {
    div()
        .px(px(8.0))
        .pb(px(4.0))
        .text_size(t.fs(12.0))
        .font_weight(gpui::FontWeight::NORMAL)
        .text_color(rgb(t.text_muted))
        .child(label)
}

fn overview_card_icon_btn(
    id: impl Into<ElementId>,
    t: &StudioTheme,
    icon: &'static str,
    handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let hover_bg = t.ctl_hover();
    let active_bg = t.ctl_active();
    div()
        .id(id)
        .size(t.sp(26.0))
        .rounded(px(6.0))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg))
        .active(move |s| s.bg(active_bg))
        .on_click(handler)
        .child(
            svg()
                .path(icon)
                .size(t.sp(14.0))
                .text_color(rgb(t.text_secondary)),
        )
}

fn direct_action_tile(
    id: impl Into<ElementId>,
    t: &StudioTheme,
    label: &'static str,
    icon: &'static str,
    hotkey: &'static str,
    active_tone: Option<PillTone>,
    handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    if let Some(tone) = active_tone {
        return studio_pill_button(id, t, label, Some(icon), tone, handler)
            .flex_1()
            .h(t.sp(40.0))
            .px(t.sp(12.0))
            .into_any_element();
    }
    let hover_bg = t.ctl_hover();
    let active_bg = t.ctl_active();
    let hover_b = t.hairline_strong();
    div()
        .id(id)
        .flex_1()
        .min_w_0()
        .h(t.sp(40.0))
        .px(t.sp(12.0))
        .rounded(px(8.0))
        .bg(rgb(t.bg_surface))
        .border_1()
        .border_color(t.hairline())
        .shadow(t.card_shadows())
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg).border_color(hover_b))
        .active(move |s| s.bg(active_bg))
        .on_click(handler)
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(
                    svg()
                        .path(icon)
                        .size(t.sp(16.0))
                        .text_color(rgb(t.text_secondary)),
                )
                .child(
                    div()
                        .whitespace_nowrap()
                        .text_size(t.fs(13.0))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(rgb(t.text_primary))
                        .child(label),
                ),
        )
        .child(keycap(t, hotkey))
        .into_any_element()
}

fn sidebar_nav_item(
    t: &StudioTheme,
    label: &'static str,
    icon: &'static str,
    active: bool,
    badge: Option<String>,
    dot_hex: Option<u32>,
    handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let hover_bg = if active { t.ctl_fill() } else { t.ctl_hover() };
    let active_bg = t.ctl_active();
    div()
        .id(SharedString::from(format!("nav-{label}")))
        .w_full()
        .h(t.sp(34.0))
        .px(t.sp(8.0))
        .rounded(px(8.0))
        .bg(if active {
            t.ctl_fill()
        } else {
            rgba(0x00000000).into()
        })
        .when(active, |d| d.border_1().border_color(t.hairline()))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg))
        .active(move |s| s.bg(active_bg))
        .on_click(handler)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(svg().path(icon).size(t.sp(16.0)).text_color(rgb(if active {
                    t.text_primary
                } else {
                    t.text_secondary
                })))
                .child(
                    div()
                        .whitespace_nowrap()
                        .text_size(t.fs(13.0))
                        .font_weight(if active {
                            gpui::FontWeight::MEDIUM
                        } else {
                            gpui::FontWeight::NORMAL
                        })
                        .text_color(rgb(if active {
                            t.text_primary
                        } else {
                            t.text_secondary
                        }))
                        .child(label),
                ),
        )
        .when_some(badge, |d, b| {
            d.child(
                div()
                    .text_size(t.fs(12.0))
                    .text_color(rgb(t.text_muted))
                    .child(b),
            )
        })
        .when_some(dot_hex, |d, hex| {
            d.child(
                div()
                    .size(t.sp(8.0))
                    .rounded_full()
                    .bg(rgb(hex))
                    .border_1()
                    .border_color(t.hairline_strong()),
            )
        })
}

fn titlebar_icon_btn(
    t: &StudioTheme,
    icon: &'static str,
    color_hex: u32,
    handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let hover_bg = t.ctl_hover();
    let active_bg = t.ctl_active();
    div()
        .id(SharedString::from(format!("titlebar-{icon}")))
        .size(t.sp(28.0))
        .rounded(px(6.0))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg))
        .active(move |s| s.bg(active_bg))
        .on_click(handler)
        .child(svg().path(icon).size(t.sp(16.0)).text_color(rgb(color_hex)))
}

fn tool_hero_trigger(
    t: &StudioTheme,
    title: &'static str,
    desc: &'static str,
    icon: &'static str,
    primary: bool,
    handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let hover_bg = if primary {
        t.primary_pill_hover_bg()
    } else {
        t.ctl_hover().into()
    };
    let active_bg = if primary {
        rgb(theme::mix_rgb(t.accent, 0x000000, 0.18)).into()
    } else {
        t.ctl_active()
    };
    let hover_b = if primary {
        rgb(t.accent).into()
    } else {
        t.hairline_strong()
    };
    let title_fg = if primary { t.accent_fg } else { t.text_primary };
    let sub_fg = if primary {
        theme::with_alpha(t.accent_fg, 0.80)
    } else {
        rgb(t.text_muted).into()
    };

    div()
        .id(SharedString::from(format!("tool-trigger-{title}")))
        .flex_1()
        .min_w_0()
        .px(t.sp(16.0))
        .py(t.sp(12.0))
        .rounded(px(12.0))
        .bg(if primary {
            t.primary_pill_bg()
        } else {
            rgb(t.bg_surface).into()
        })
        .border_1()
        .border_color(if primary {
            rgb(t.accent).into()
        } else {
            t.hairline()
        })
        .shadow(t.card_shadows())
        .flex()
        .items_center()
        .gap(px(12.0))
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg).border_color(hover_b))
        .active(move |s| s.bg(active_bg))
        .on_click(handler)
        .child(svg().path(icon).size(t.sp(18.0)).text_color(rgb(title_fg)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(
                    div()
                        .text_size(t.fs(13.0))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(rgb(title_fg))
                        .child(title),
                )
                .child(div().text_size(t.fs(12.0)).text_color(sub_fg).child(desc)),
        )
}

fn color_picker_hero_card(
    t: &StudioTheme,
    handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let hover_bg = t.primary_pill_hover_bg();
    let active_bg = rgb(theme::mix_rgb(t.accent, 0x000000, 0.18));
    div()
        .id("tool-color-pick")
        .w(t.sp(168.0))
        .flex_shrink_0()
        .p(px(20.0))
        .rounded(px(12.0))
        .bg(t.primary_pill_bg())
        .shadow(t.accent_cta_shadows())
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(8.0))
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg))
        .active(move |s| s.bg(active_bg))
        .on_click(handler)
        .child(
            svg()
                .path("color-picker.svg")
                .size(t.sp(20.0))
                .text_color(rgb(t.accent_fg)),
        )
        .child(
            div()
                .whitespace_nowrap()
                .text_size(t.fs(14.0))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(rgb(t.accent_fg))
                .child("屏幕取色"),
        )
        .child(
            div()
                .whitespace_nowrap()
                .text_size(t.fs(12.0))
                .text_color(theme::with_alpha(t.accent_fg, 0.80))
                .child("自动记入色板"),
        )
}

fn color_value_row(
    t: &StudioTheme,
    label: &'static str,
    value: &str,
    handler: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let hover_bg = t.ctl_hover();
    div()
        .w_full()
        .min_w_0()
        .px(t.sp(11.0))
        .py(t.sp(6.5))
        .rounded(px(8.0))
        .bg(t.ctl_fill())
        .flex()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg))
        .on_mouse_down(MouseButton::Left, handler)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(10.0))
                .overflow_hidden()
                .child(
                    div()
                        .flex_shrink_0()
                        .w(t.sp(38.0))
                        .text_xs()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(rgb(t.text_muted))
                        .child(label),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .text_sm()
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(rgb(t.text_primary))
                        .child(value.to_string()),
                ),
        )
        .child(
            div()
                .flex_shrink_0()
                .whitespace_nowrap()
                .text_size(t.fs(12.5))
                .text_color(rgb(t.accent))
                .child("复制"),
        )
}

fn gallery_quick_chip(
    id: impl Into<ElementId>,
    t: &StudioTheme,
    label: &'static str,
    icon: &'static str,
    handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let hover_bg = t.ctl_hover();
    let press_bg = t.ctl_active();
    div()
        .id(id)
        .flex_1()
        .min_w_0()
        .py(t.sp(7.0))
        .px(px(4.0))
        .rounded(px(8.5))
        .bg(t.ctl_fill())
        .border_1()
        .border_color(t.hairline())
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(4.0))
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg))
        .active(move |s| s.bg(press_bg))
        .on_click(handler)
        .child(
            svg()
                .path(icon)
                .size(t.sp(15.0))
                .text_color(rgb(t.text_primary)),
        )
        .child(
            div()
                .whitespace_nowrap()
                .text_size(t.fs(11.0))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(rgb(t.text_secondary))
                .child(label),
        )
}

/// Wayland file drag requires active pointer-press serial (`on_mouse_down`).
fn gallery_drag_chip(
    t: &StudioTheme,
    label: &'static str,
    icon: &'static str,
    handler: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let hover_bg = t.ctl_hover();
    div()
        .flex_1()
        .min_w_0()
        .py(t.sp(7.0))
        .px(px(4.0))
        .rounded(px(8.5))
        .bg(t.ctl_fill())
        .border_1()
        .border_color(t.hairline())
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(4.0))
        .cursor_grab()
        .hover(move |s| s.bg(hover_bg))
        .on_mouse_down(MouseButton::Left, handler)
        .child(
            svg()
                .path(icon)
                .size(t.sp(15.0))
                .text_color(rgb(t.text_primary)),
        )
        .child(
            div()
                .whitespace_nowrap()
                .text_size(t.fs(11.0))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(rgb(t.text_secondary))
                .child(label),
        )
}

fn filter_pill(
    id: impl Into<ElementId>,
    t: &StudioTheme,
    label: String,
    active: bool,
    handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    segmented_pill(id, t, label, active, handler)
}

fn small_pill_btn(
    t: &StudioTheme,
    label: &'static str,
    primary: bool,
    handler: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> gpui::Div {
    let base = div()
        .h(t.sp(30.0))
        .px(t.sp(12.0))
        .rounded(px(8.0))
        .flex()
        .items_center()
        .justify_center()
        .whitespace_nowrap()
        .text_size(t.fs(12.5))
        .font_weight(gpui::FontWeight::MEDIUM)
        .cursor_pointer();
    let styled = if primary {
        let hover_bg = t.primary_pill_hover_bg();
        base.bg(t.primary_pill_bg())
            .shadow(t.accent_cta_shadows())
            .text_color(rgb(t.accent_fg))
            .hover(move |s| s.bg(hover_bg))
    } else {
        let hover_bg = t.ctl_hover();
        base.bg(t.ctl_fill())
            .border_1()
            .border_color(t.hairline())
            .text_color(rgb(t.text_primary))
            .hover(move |s| s.bg(hover_bg))
    };
    styled
        .on_mouse_down(MouseButton::Left, handler)
        .child(label)
}

fn icon_square_btn(
    t: &StudioTheme,
    icon: &'static str,
    fg_hex: u32,
    handler: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> gpui::Div {
    let hover_bg = t.ctl_hover();
    div()
        .size(t.sp(32.0))
        .rounded(px(8.0))
        .bg(t.ctl_fill())
        .border_1()
        .border_color(t.hairline())
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg))
        .on_mouse_down(MouseButton::Left, handler)
        .child(svg().path(icon).size(t.sp(16.0)).text_color(rgb(fg_hex)))
}

fn reorder_btn(
    t: &StudioTheme,
    label: &'static str,
    enabled: bool,
    handler: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let hover_bg = t.ctl_hover();
    div()
        .size(t.sp(28.0))
        .rounded(px(7.0))
        .bg(t.ctl_fill())
        .border_1()
        .border_color(t.hairline())
        .flex()
        .items_center()
        .justify_center()
        .text_sm()
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(rgb(if enabled {
            t.text_primary
        } else {
            t.text_muted
        }))
        .when(enabled, |d| {
            d.cursor_pointer()
                .hover(move |s| s.bg(hover_bg))
                .on_mouse_down(MouseButton::Left, handler)
        })
        .child(label)
}

fn input_frame_box(
    t: &StudioTheme,
    editor: Entity<TextEditor>,
    placeholder: &'static str,
    (pad_x, pad_y, min_h): (f32, f32, f32),
    window: &Window,
    cx: &App,
) -> gpui::Div {
    let empty = editor.read(cx).content.is_empty();
    let focused = editor.read(cx).focus_handle.is_focused(window);
    let ed = editor;
    div()
        .relative()
        .px(px(pad_x))
        .py(px(pad_y))
        .rounded(px(8.0))
        .bg(t.ctl_fill())
        .border_1()
        .border_color(if focused {
            rgb(t.accent).into()
        } else {
            t.hairline()
        })
        .min_h(t.sp(min_h))
        .cursor_text()
        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
            ed.update(cx, |state, cx| {
                state.focus_handle.focus(window);
                cx.notify();
            });
            window.prevent_default();
            cx.stop_propagation();
        })
        .when(empty, |d| {
            d.child(
                div()
                    .absolute()
                    .top(px(pad_y))
                    .left(px(pad_x))
                    .right(px(pad_x))
                    .text_sm()
                    .text_color(rgb(t.text_muted))
                    .child(placeholder),
            )
        })
}

fn inline_input_box(
    t: &StudioTheme,
    editor: Entity<TextEditor>,
    placeholder: &'static str,
    window: &Window,
    cx: &App,
) -> impl IntoElement {
    input_frame_box(
        t,
        editor.clone(),
        placeholder,
        (11.0, 7.0, 36.0),
        window,
        cx,
    )
    .flex()
    .items_center()
    .child(div().flex_1().min_w_0().child(editor))
}

fn multiline_input_box(
    t: &StudioTheme,
    scroll_id: &'static str,
    editor: Entity<TextEditor>,
    placeholder: &'static str,
    window: &Window,
    cx: &App,
) -> impl IntoElement {
    input_frame_box(
        t,
        editor.clone(),
        placeholder,
        (12.0, 10.0, 156.0),
        window,
        cx,
    )
    .id(scroll_id)
    .w_full()
    .max_h(t.sp(280.0))
    .overflow_y_scroll()
    .child(div().w_full().min_w_0().child(editor))
}

fn row_icon_label(t: &StudioTheme, icon: &'static str, label: &'static str) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap(px(9.0))
        .child(
            svg()
                .path(icon)
                .size(t.sp(18.5))
                .text_color(rgb(t.text_secondary)),
        )
        .child(
            div()
                .whitespace_nowrap()
                .text_sm()
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(rgb(t.text_primary))
                .child(label),
        )
}

fn path_row(
    t: &StudioTheme,
    icon: &'static str,
    label: &'static str,
    path_val: &str,
    action_label: &'static str,
    on_action: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .child(row_icon_label(t, icon, label))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(
                    div()
                        .text_size(t.fs(12.5))
                        .text_color(rgb(t.text_muted))
                        .child(truncate_str(path_val, 34)),
                )
                .child(small_pill_btn(t, action_label, false, on_action)),
        )
}

fn switch_control(
    id: impl Into<ElementId>,
    t: &StudioTheme,
    checked: bool,
    handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    studio_toggle(id, t, checked, handler)
}

fn compact_toggle_row(
    t: &StudioTheme,
    icon: &'static str,
    title: &'static str,
    checked: bool,
    handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .child(row_icon_label(t, icon, title))
        .child(switch_control(
            SharedString::from(format!("toggle-row-{title}")),
            t,
            checked,
            handler,
        ))
}

fn compact_segments<F>(
    id_prefix: &'static str,
    t: &StudioTheme,
    selected: &str,
    options: &[(&'static str, &'static str)],
    cx: &mut Context<HubView>,
    on_select: F,
) -> impl IntoElement
where
    F: Fn(&mut HubView, &'static str, &mut Context<HubView>) + Copy + 'static,
{
    segmented_trough(t).children(options.iter().enumerate().map(|(idx, &(val, text))| {
        let active = selected.eq_ignore_ascii_case(val);
        let seg_id = SharedString::from(format!("{id_prefix}-{idx}"));
        segmented_pill(
            seg_id,
            t,
            text,
            active,
            cx.listener(move |this, _, _, cx| {
                on_select(this, val, cx);
            }),
        )
    }))
}

fn segmented_row<F>(
    t: &StudioTheme,
    icon: &'static str,
    label: &'static str,
    selected: &str,
    options: &[(&'static str, &'static str)],
    cx: &mut Context<HubView>,
    on_select: F,
) -> impl IntoElement
where
    F: Fn(&mut HubView, &'static str, &mut Context<HubView>) + Copy + 'static,
{
    segmented_row_id(label, t, icon, label, selected, options, cx, on_select)
}

#[allow(clippy::too_many_arguments)]
fn segmented_row_id<F>(
    id_prefix: &'static str,
    t: &StudioTheme,
    icon: &'static str,
    label: &'static str,
    selected: &str,
    options: &[(&'static str, &'static str)],
    cx: &mut Context<HubView>,
    on_select: F,
) -> impl IntoElement
where
    F: Fn(&mut HubView, &'static str, &mut Context<HubView>) + Copy + 'static,
{
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(row_icon_label(t, icon, label))
        .child(compact_segments(
            id_prefix, t, selected, options, cx, on_select,
        ))
}

#[allow(clippy::too_many_arguments)]
fn icon_segmented_row<F>(
    id_prefix: &'static str,
    t: &StudioTheme,
    icon: &'static str,
    label: &'static str,
    selected: &str,
    options: &[(&'static str, &'static str, Option<&'static str>)],
    cx: &mut Context<HubView>,
    on_select: F,
) -> impl IntoElement
where
    F: Fn(&mut HubView, &'static str, &mut Context<HubView>) + Copy + 'static,
{
    let press_bg = t.ctl_active();
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(row_icon_label(t, icon, label))
        .child(
            segmented_trough(t).children(options.iter().enumerate().map(
                |(idx, &(val, opt_icon, text))| {
                    let active = selected.eq_ignore_ascii_case(val);
                    let seg_id = SharedString::from(format!("{id_prefix}-{idx}"));
                    let hover_fg = t.text_primary;
                    let pill_bg = if active {
                        t.segmented_pill_bg()
                    } else {
                        rgba(0x00000000).into()
                    };
                    div()
                        .id(seg_id)
                        .h(t.sp(28.0))
                        .px(if text.is_some() { t.sp(9.0) } else { t.sp(8.0) })
                        .rounded(px(6.0))
                        .bg(pill_bg)
                        .when(active, |d| {
                            d.border_1()
                                .border_color(t.hairline())
                                .shadow(t.raised_pill_shadows())
                        })
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap(px(5.0))
                        .cursor_pointer()
                        .hover(move |s| s.text_color(rgb(hover_fg)))
                        .active(move |s| s.bg(press_bg))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            on_select(this, val, cx);
                        }))
                        .child(svg().path(opt_icon).size(t.sp(16.0)).text_color(if active {
                            rgb(t.accent)
                        } else {
                            rgb(t.text_secondary)
                        }))
                        .when_some(text, |pill, lbl| {
                            pill.child(
                                div()
                                    .whitespace_nowrap()
                                    .text_size(t.fs(12.0))
                                    .font_weight(if active {
                                        gpui::FontWeight::MEDIUM
                                    } else {
                                        gpui::FontWeight::NORMAL
                                    })
                                    .text_color(rgb(if active {
                                        t.text_primary
                                    } else {
                                        t.text_secondary
                                    }))
                                    .child(lbl),
                            )
                        })
                },
            )),
        )
}

fn settings_group(
    t: &StudioTheme,
    title: &'static str,
    hint: Option<String>,
    content: impl IntoElement,
) -> impl IntoElement {
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(
            div()
                .px(px(2.0))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(inspector_section_label(t, title))
                .when_some(hint, |row, text| {
                    row.child(div().text_xs().text_color(rgb(t.text_muted)).child(text))
                }),
        )
        .child(content)
}

const DEFAULT_FILENAME_PRESET: &str = "%Y-%m-%d-%H%M%S-%L_shot";

fn normalize_filename_preset(template: &str) -> &str {
    match template.trim() {
        "" | "%Y-%m-%d-%H%M%S-%L_shot" | "%Y-%m-%d-%H%M%S-%L_hyshot" => DEFAULT_FILENAME_PRESET,
        other => other,
    }
}

fn normalize_default_tool(value: &str) -> &'static str {
    let v = value.trim();
    if crate::annotations::ToolKind::from_config_value(v).is_none() {
        "None"
    } else if v.eq_ignore_ascii_case("Rectangle")
        || v.eq_ignore_ascii_case("Ellipse")
        || v.eq_ignore_ascii_case("Spotlight")
    {
        "Rectangle"
    } else if v.eq_ignore_ascii_case("Arrow") || v.eq_ignore_ascii_case("StraightLine") {
        "Arrow"
    } else if v.eq_ignore_ascii_case("Pencil") {
        "Pencil"
    } else if v.eq_ignore_ascii_case("Mosaic")
        || v.eq_ignore_ascii_case("SecureBlur")
        || v.eq_ignore_ascii_case("Blur")
        || v.eq_ignore_ascii_case("BlackOut")
    {
        "Mosaic"
    } else {
        "None"
    }
}

fn compact_home_path(path: &Path) -> String {
    if let Some(home_path) = dirs::home_dir()
        && let Ok(rel) = path.strip_prefix(&home_path)
    {
        return format!("~/{}", rel.display());
    }
    path.display().to_string()
}

fn stable_path_hash(path: &Path) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    path.hash(&mut hasher);
    hasher.finish()
}

fn truncate_str(s: &str, max_chars: usize) -> String {
    let mut chars = s.chars();
    let collected: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{collected}…")
    } else {
        collected
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_normalizers_map_legacy_and_unknown_values_to_canonical_keys() {
        assert_eq!(normalize_filename_preset(""), DEFAULT_FILENAME_PRESET);
        assert_eq!(
            normalize_filename_preset("%Y-%m-%d-%H%M%S-%L_hyshot"),
            DEFAULT_FILENAME_PRESET
        );
        assert_eq!(normalize_filename_preset("custom_name"), "custom_name");

        assert_eq!(normalize_default_tool("Ellipse"), "Rectangle");
        assert_eq!(normalize_default_tool("StraightLine"), "Arrow");
        assert_eq!(normalize_default_tool("Blur"), "Mosaic");
        assert_eq!(normalize_default_tool("invalid"), "None");

        assert_eq!(normalize_record_after_save_key("OPEN"), "open");
        assert_eq!(normalize_record_after_save_key("copy"), "copy");
        assert_eq!(normalize_record_after_save_key("edit"), "save");

        assert_eq!(normalize_longshot_after_save_key("EDIT"), "edit");
        assert_eq!(normalize_longshot_after_save_key("unknown"), "save");
    }
}
