pub mod image_card;
pub mod note_card;
pub mod shell;

pub use image_card::view::EditorView as ImageCardView;
pub use image_card::{
    EditorInput, EditorInput as ImageCardInput, EditorOptions, EditorOptions as ImageCardOptions,
    run, run as run_image_card,
};
pub use note_card::{
    EphemeralPinSeed, StickyNoteOptions, StickyNoteOptions as NoteCardOptions,
    run_sticky_note_window, run_sticky_note_window as run_note_card,
};
pub use slate_core::note_store::{
    StickyNoteSummary, activate_sticky_tab, append_sticky_workspace, list_sticky_notes,
    remove_sticky_tab, rename_sticky_tab, seed_sticky_workspace, set_sticky_workspace_position,
    sticky_workspace_has_content, sticky_workspace_position,
};
pub use slate_core::stage::{
    NoteIpcCommand, StageCatalog, StageIpcCommand, send_note_ipc, send_stage_ipc,
    stage_note_socket_path, stage_socket_path,
};
pub use slate_core::table::{ParsedTable, TableFormat, is_likely_tabular_clipboard_text};
