//! Pixel data, identity paths, stage domain contracts, and pure note/color stores
//! shared across Slate crates without UI or compositor dependencies.

pub mod color_history;
mod document;
pub mod favorites;
mod geometry;
pub mod note_format;
pub mod note_store;
pub mod paths;
pub mod stage;
pub mod table;

pub use color_history::{ColorFormat, format_color};
pub use document::{ImageDocument, ImageSource, MAX_IMAGE_BYTES};
pub use favorites::{
    CleanupReport, VaultFavorites, cleanup_expired_media_in_dirs, load_favorites, now_unix_secs,
    save_favorites,
};
pub use geometry::LogicalRect;
pub use note_store::{
    NoteTint, StickyNoteSummary, StickyTab, StickyWorkspace, TableState, activate_sticky_tab,
    append_sticky_workspace, apply_stage_defaults_to_workspace, list_sticky_notes,
    load_workspace_with_defaults, remove_sticky_tab, rename_sticky_tab, seed_sticky_workspace,
    set_sticky_workspace_position, sticky_workspace_has_content, sticky_workspace_position,
};
pub use stage::{
    NoteIpcCommand, StageCatalog, StageIpcCommand, StageIpcServer, StageItem, StageItemKind,
    format_relative_age_secs, hub_socket_path, send_hub_ipc, send_note_ipc, send_stage_ipc,
    stage_note_socket_path, stage_socket_path,
};
pub use table::{
    ColumnAlign, ParsedTable, TableFormat, is_likely_tabular_clipboard_text, visual_width_units,
};
