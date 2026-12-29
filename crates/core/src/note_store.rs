//! Persistent multi-tab sticky workspace (`<data_local_dir>/slate/notes/workspace.json`),
//! structured `TableState`, and line checklist/copy helpers.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum NoteTint {
    #[default]
    Paper,
    Amber,
    Sage,
    Sky,
    Rose,
}

impl NoteTint {
    pub const ALL: [Self; 5] = [Self::Paper, Self::Amber, Self::Sage, Self::Sky, Self::Rose];

    pub fn as_key(self) -> &'static str {
        match self {
            Self::Paper => "Paper",
            Self::Amber => "Amber",
            Self::Sage => "Sage",
            Self::Sky => "Sky",
            Self::Rose => "Rose",
        }
    }

    pub fn from_key(key: &str) -> Self {
        match key.trim().to_ascii_lowercase().as_str() {
            "amber" => Self::Amber,
            "sage" => Self::Sage,
            "sky" => Self::Sky,
            "rose" => Self::Rose,
            _ => Self::Paper,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Paper => "纸白",
            Self::Amber => "暖琥珀",
            Self::Sage => "青苔",
            Self::Sky => "晴空",
            Self::Rose => "玫瑰",
        }
    }
}

use crate::table::{ParsedTable, SortOrder};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_TABS: usize = 12;
const CURRENT_LAYOUT_VERSION: u8 = 2;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct StickyTab {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub content: String,
    pub view_as_table: bool,
    pub has_header: bool,
    #[serde(default)]
    pub raw_override: bool,
    pub custom_size: Option<(f32, f32)>,
    #[serde(default)]
    pub updated_at: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StickyNoteSummary {
    pub id: String,
    pub title: String,
    pub format_tag: &'static str,
    pub preview: String,
    pub content: String,
    pub view_as_table: bool,
    pub updated_at: u64,
}

pub fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

impl StickyTab {
    pub fn empty() -> Self {
        Self {
            id: new_tab_id(),
            title: None,
            content: String::new(),
            view_as_table: false,
            has_header: false,
            raw_override: false,
            custom_size: None,
            updated_at: now_unix_secs(),
        }
    }

    pub fn set_custom_title(&mut self, raw: Option<&str>) {
        let cleaned = raw
            .map(|s| s.replace(['\r', '\n'], " "))
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        self.title = cleaned;
        self.updated_at = now_unix_secs();
    }

    pub fn tab_label(&self, idx: usize) -> String {
        if let Some(custom) = self.title.as_deref().map(str::trim)
            && !custom.is_empty()
        {
            return custom.to_string();
        }
        let Some(first_raw) = self
            .content
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty() && !l.starts_with("```"))
        else {
            return format!("便贴 {}", idx + 1);
        };
        let cleaned = clean_line_for_copy(first_raw);
        let cell = if self.view_as_table {
            cleaned.split('\t').next().unwrap_or(cleaned).trim()
        } else {
            cleaned.trim()
        };
        if cell.is_empty() {
            return format!("便贴 {}", idx + 1);
        }
        let mut out: String = cell.chars().take(12).collect();
        if cell.chars().count() > 12 {
            out.push('…');
        }
        out
    }

    pub fn format_short_tag(&self) -> &'static str {
        if self.view_as_table {
            return "表";
        }
        match crate::note_format::detect_note_format(&self.content) {
            crate::note_format::ParsedNote::Table(_) => "表",
            crate::note_format::ParsedNote::KeyValue { .. } => "键",
            crate::note_format::ParsedNote::Checklist { .. } => "清",
            crate::note_format::ParsedNote::Code(_) => "码",
            crate::note_format::ParsedNote::Text => "文",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct StickyWorkspace {
    pub tabs: Vec<StickyTab>,
    pub active_tab: usize,
    pub tint: NoteTint,
    pub font_size: f32,
    pub opacity: f32,
    pub monospace: bool,
    #[serde(default)]
    pub window_pos: Option<(String, i32, i32)>,
    #[serde(default)]
    pub layout_version: u8,
}

impl Default for StickyWorkspace {
    fn default() -> Self {
        Self {
            tabs: vec![StickyTab::empty()],
            active_tab: 0,
            tint: NoteTint::Paper,
            font_size: 14.5,
            opacity: 1.0,
            monospace: false,
            window_pos: None,
            layout_version: CURRENT_LAYOUT_VERSION,
        }
    }
}

impl StickyWorkspace {
    pub fn normalize(&mut self) {
        if self.tabs.is_empty() {
            self.tabs.push(StickyTab::empty());
        }
        if self.tabs.len() > MAX_TABS {
            self.tabs.truncate(MAX_TABS);
        }
        if self.active_tab >= self.tabs.len() {
            self.active_tab = self.tabs.len() - 1;
        }
        // Reset stale oversized auto-saved dimensions and old 13.5px base default on schema bump.
        if self.layout_version < CURRENT_LAYOUT_VERSION {
            for tab in &mut self.tabs {
                tab.custom_size = None;
            }
            if (self.font_size - 13.5).abs() < 0.05 {
                self.font_size = 14.5;
            }
            self.layout_version = CURRENT_LAYOUT_VERSION;
        }
        for tab in &mut self.tabs {
            if tab.content.trim().is_empty() {
                tab.custom_size = None;
            }
        }
        self.font_size = if self.font_size.is_finite() {
            self.font_size.clamp(12.0, 22.0)
        } else {
            14.5
        };
        self.opacity = if self.opacity.is_finite() {
            self.opacity.clamp(0.35, 1.0)
        } else {
            1.0
        };
    }

    pub fn has_content(&self) -> bool {
        self.tabs.iter().any(|t| !t.content.trim().is_empty())
    }
}

pub fn workspace_path() -> Option<PathBuf> {
    Some(
        crate::paths::data_dir()?
            .join("notes")
            .join("workspace.json"),
    )
}

pub fn load_workspace() -> StickyWorkspace {
    let Some(path) = workspace_path() else {
        return StickyWorkspace::default();
    };
    load_workspace_from(&path)
}

pub fn load_workspace_with_defaults(
    tint: NoteTint,
    font_size: f32,
    opacity: f32,
    monospace: bool,
) -> StickyWorkspace {
    let fallback = StickyWorkspace {
        tint,
        font_size,
        opacity,
        monospace,
        ..StickyWorkspace::default()
    };
    let Some(path) = workspace_path() else {
        let mut ws = fallback;
        ws.normalize();
        return ws;
    };
    load_workspace_from_with_defaults(&path, fallback)
}

pub fn load_workspace_from_with_defaults(
    path: &Path,
    fallback: StickyWorkspace,
) -> StickyWorkspace {
    let raw = match fs::read_to_string(path) {
        Ok(raw) => raw,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            let mut ws = fallback;
            ws.normalize();
            return ws;
        }
        Err(err) => {
            eprintln!("slate note_store: failed to read {}: {err}", path.display());
            let mut ws = fallback;
            ws.normalize();
            return ws;
        }
    };
    let mut ws: StickyWorkspace = match serde_json::from_str(&raw) {
        Ok(ws) => ws,
        Err(err) => {
            if !raw.trim().is_empty() {
                let backup = path.with_extension(format!("json.bak.{}", now_unix_secs()));
                if let Err(b_err) = fs::copy(path, &backup) {
                    eprintln!(
                        "slate note_store: corrupt {} ({err}); backup failed: {b_err}",
                        path.display()
                    );
                } else {
                    eprintln!(
                        "slate note_store: corrupt {} ({err}); backed up to {}",
                        path.display(),
                        backup.display()
                    );
                }
            }
            fallback
        }
    };
    ws.normalize();
    ws
}

pub fn apply_stage_defaults_to_workspace(
    tint: NoteTint,
    font_size: f32,
    opacity: f32,
    monospace: bool,
) {
    let Some(path) = workspace_path() else {
        return;
    };
    let _ = apply_stage_defaults_at(&path, tint, font_size, opacity, monospace);
}

pub fn apply_stage_defaults_at(
    path: &Path,
    tint: NoteTint,
    font_size: f32,
    opacity: f32,
    monospace: bool,
) -> std::io::Result<()> {
    let mut ws = load_workspace_from(path);
    ws.tint = tint;
    ws.font_size = font_size;
    ws.opacity = opacity;
    ws.monospace = monospace;
    ws.normalize();
    write_json_atomic(path, &ws)
}

pub fn save_workspace(ws: &StickyWorkspace) {
    if let Some(path) = workspace_path() {
        let _ = write_json_atomic(&path, ws);
    }
}

pub fn load_workspace_from(path: &Path) -> StickyWorkspace {
    load_workspace_from_with_defaults(path, StickyWorkspace::default())
}

pub fn sticky_workspace_has_content() -> bool {
    load_workspace().has_content()
}

pub fn sticky_workspace_position() -> Option<(String, i32, i32)> {
    load_workspace().window_pos
}

pub fn set_sticky_workspace_position(pos: Option<(String, i32, i32)>) {
    let Some(path) = workspace_path() else {
        return;
    };
    let mut ws = load_workspace_from(&path);
    ws.window_pos = pos;
    let _ = write_json_atomic(&path, &ws);
}

pub fn seed_sticky_workspace(
    content: Option<String>,
    html: Option<String>,
    force_table: bool,
    force_empty: bool,
) -> Option<String> {
    let path = workspace_path()?;
    seed_workspace_at(&path, content, html, force_table, force_empty)
        .ok()
        .flatten()
}

pub fn remove_sticky_tab(tab_id: &str) -> bool {
    let Some(path) = workspace_path() else {
        return false;
    };
    remove_tab_at(&path, tab_id).unwrap_or(false)
}

pub fn list_sticky_notes() -> Vec<StickyNoteSummary> {
    let Some(path) = workspace_path() else {
        return Vec::new();
    };
    list_notes_at(&path)
}

pub fn list_notes_at(path: &Path) -> Vec<StickyNoteSummary> {
    let ws = load_workspace_from(path);
    let mut items: Vec<(bool, StickyNoteSummary)> = ws
        .tabs
        .iter()
        .enumerate()
        .filter(|(_, tab)| !tab.content.trim().is_empty())
        .map(|(idx, tab)| {
            let preview_raw = tab
                .content
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty() && !l.starts_with("```"))
                .take(3)
                .collect::<Vec<_>>()
                .join("\n");
            let mut preview: String = preview_raw.chars().take(120).collect();
            if preview_raw.chars().count() > 120 {
                preview.push('…');
            }
            (
                idx == ws.active_tab,
                StickyNoteSummary {
                    id: tab.id.clone(),
                    title: tab.tab_label(idx),
                    format_tag: tab.format_short_tag(),
                    preview,
                    content: tab.content.clone(),
                    view_as_table: tab.view_as_table,
                    updated_at: tab.updated_at,
                },
            )
        })
        .collect();
    items.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| b.1.updated_at.cmp(&a.1.updated_at))
    });
    items.into_iter().map(|(_, s)| s).collect()
}

pub fn activate_sticky_tab(tab_id: &str) -> bool {
    let Some(path) = workspace_path() else {
        return false;
    };
    activate_tab_at(&path, tab_id).unwrap_or(false)
}

pub fn activate_tab_at(path: &Path, tab_id: &str) -> std::io::Result<bool> {
    let mut ws = load_workspace_from(path);
    let Some(idx) = ws.tabs.iter().position(|t| t.id == tab_id) else {
        return Ok(false);
    };
    ws.active_tab = idx;
    ws.tabs[idx].updated_at = now_unix_secs();
    write_json_atomic(path, &ws)?;
    Ok(true)
}

pub fn rename_sticky_tab(tab_id: &str, title: Option<&str>) -> bool {
    let Some(path) = workspace_path() else {
        return false;
    };
    rename_tab_at(&path, tab_id, title).unwrap_or(false)
}

pub fn rename_tab_at(path: &Path, tab_id: &str, title: Option<&str>) -> std::io::Result<bool> {
    let mut ws = load_workspace_from(path);
    let Some(tab) = ws.tabs.iter_mut().find(|t| t.id == tab_id) else {
        return Ok(false);
    };
    tab.set_custom_title(title);
    write_json_atomic(path, &ws)?;
    Ok(true)
}

pub fn append_sticky_workspace(addition: &str) -> Option<String> {
    let path = workspace_path()?;
    append_workspace_at(&path, addition).ok().flatten()
}

pub fn append_workspace_at(path: &Path, addition: &str) -> std::io::Result<Option<String>> {
    let trimmed = addition.trim_end_matches(['\r', '\n']);
    if trimmed.trim().is_empty() {
        return Ok(None);
    }
    let mut ws = load_workspace_from(path);
    let tab = &mut ws.tabs[ws.active_tab];
    if tab.content.trim().is_empty() {
        tab.content = trimmed.to_string();
    } else {
        let base = tab.content.trim_end_matches(['\r', '\n']);
        tab.content = format!("{base}\n{trimmed}");
    }
    if !tab.raw_override {
        let detected = ParsedTable::detect(&tab.content);
        tab.view_as_table = detected.is_some();
        if let Some(tbl) = detected {
            tab.has_header = tbl.has_header;
        }
    }
    tab.updated_at = now_unix_secs();
    let id = tab.id.clone();
    write_json_atomic(path, &ws)?;
    Ok(Some(id))
}

pub fn remove_tab_at(path: &Path, tab_id: &str) -> std::io::Result<bool> {
    let mut ws = load_workspace_from(path);
    let Some(idx) = ws.tabs.iter().position(|t| t.id == tab_id) else {
        return Ok(false);
    };
    if ws.tabs.len() <= 1 {
        ws.tabs[0] = StickyTab::empty();
        ws.active_tab = 0;
    } else {
        ws.tabs.remove(idx);
        if ws.active_tab >= ws.tabs.len() {
            ws.active_tab = ws.tabs.len() - 1;
        } else if idx < ws.active_tab {
            ws.active_tab = ws.active_tab.saturating_sub(1);
        }
    }
    ws.normalize();
    write_json_atomic(path, &ws)?;
    Ok(true)
}

pub fn seed_workspace_at(
    path: &Path,
    content: Option<String>,
    html: Option<String>,
    force_table: bool,
    force_empty: bool,
) -> std::io::Result<Option<String>> {
    let mut ws = load_workspace_from(path);

    if force_empty {
        if ws.tabs[ws.active_tab].content.trim().is_empty() {
            ws.tabs[ws.active_tab].view_as_table = force_table;
            ws.tabs[ws.active_tab].raw_override = false;
            ws.tabs[ws.active_tab].custom_size = None;
        } else {
            let mut tab = StickyTab::empty();
            tab.view_as_table = force_table;
            let insert_at = (ws.active_tab + 1).min(ws.tabs.len());
            ws.tabs.insert(insert_at, tab);
            ws.active_tab = insert_at;
            ws.normalize();
        }
        let id = ws.tabs[ws.active_tab].id.clone();
        write_json_atomic(path, &ws)?;
        return Ok(Some(id));
    }

    let html_tbl = html.as_deref().and_then(ParsedTable::from_html);
    let (effective_text, is_table, has_header) = if let Some(tbl) = html_tbl {
        (tbl.to_tsv(), true, tbl.has_header)
    } else {
        let raw = content.unwrap_or_default();
        if raw.trim().is_empty() && !force_table {
            return Ok(None);
        }
        if let Some(tbl) = ParsedTable::detect(&raw) {
            (raw, true, tbl.has_header)
        } else if force_table {
            let tbl = ParsedTable::parse_forced(&raw);
            (raw, true, tbl.has_header)
        } else {
            (raw, false, false)
        }
    };

    let needle = effective_text.trim();
    if let Some(idx) = ws.tabs.iter().position(|t| t.content.trim() == needle) {
        ws.active_tab = idx;
        ws.tabs[idx].view_as_table = is_table || force_table;
        ws.tabs[idx].has_header = has_header;
        ws.tabs[idx].raw_override = false;
        ws.tabs[idx].custom_size = None;
        ws.tabs[idx].updated_at = now_unix_secs();
    } else if ws.tabs[ws.active_tab].content.trim().is_empty() {
        let tab = &mut ws.tabs[ws.active_tab];
        tab.content = effective_text;
        tab.view_as_table = is_table;
        tab.has_header = has_header;
        tab.raw_override = false;
        tab.custom_size = None;
        tab.updated_at = now_unix_secs();
    } else {
        ws.tabs.insert(
            0,
            StickyTab {
                id: new_tab_id(),
                title: None,
                content: effective_text,
                view_as_table: is_table,
                has_header,
                raw_override: false,
                custom_size: None,
                updated_at: now_unix_secs(),
            },
        );
        ws.active_tab = 0;
        ws.normalize();
    }

    let id = ws.tabs[ws.active_tab].id.clone();
    write_json_atomic(path, &ws)?;
    Ok(Some(id))
}

fn write_json_atomic<T: Serialize>(path: &Path, value: &T) -> std::io::Result<()> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_extension(format!("json.tmp.{}.{seq}", std::process::id()));
    let json = serde_json::to_vec_pretty(value)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    let res = (|| -> std::io::Result<()> {
        let mut file = fs::File::create(&tmp)?;
        file.write_all(&json)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, path)
    })();
    if let Err(err) = &res {
        let _ = fs::remove_file(&tmp);
        eprintln!(
            "slate note_store: atomic write failed for {}: {err}",
            path.display()
        );
    }
    res
}

pub fn new_tab_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    format!("tab-{nanos:x}")
}

/// Lightweight table state holding the parsed table, sort order, and cached search-filtered row indices.
pub struct TableState {
    table: Arc<ParsedTable>,
    cached_query: String,
    sort_col: Option<usize>,
    sort_order: SortOrder,
    cached_visible_rows: Vec<usize>,
}

impl TableState {
    pub fn new(table: ParsedTable) -> Self {
        let all_rows: Vec<usize> = (0..table.row_count()).collect();
        Self {
            table: Arc::new(table),
            cached_query: String::new(),
            sort_col: None,
            sort_order: SortOrder::None,
            cached_visible_rows: all_rows,
        }
    }

    pub fn table(&self) -> &Arc<ParsedTable> {
        &self.table
    }

    pub fn sort(&self) -> (Option<usize>, SortOrder) {
        (self.sort_col, self.sort_order)
    }

    pub fn toggle_sort(&mut self, col: usize) -> (Option<usize>, SortOrder) {
        let (next_col, next_order) = if self.sort_col == Some(col) {
            match self.sort_order {
                SortOrder::None => (Some(col), SortOrder::Asc),
                SortOrder::Asc => (Some(col), SortOrder::Desc),
                SortOrder::Desc => (None, SortOrder::None),
            }
        } else {
            (Some(col), SortOrder::Asc)
        };
        self.sort_col = next_col;
        self.sort_order = next_order;
        self.recompute_visible_rows();
        (self.sort_col, self.sort_order)
    }

    pub fn mutate(&mut self, f: impl FnOnce(&mut ParsedTable)) {
        let tbl = Arc::make_mut(&mut self.table);
        f(tbl);
        self.recompute_visible_rows();
    }

    pub fn ensure_filter(&mut self, query: &str) {
        if self.cached_query != query {
            self.cached_query = query.to_string();
            self.recompute_visible_rows();
        }
    }

    pub fn visible_rows(&self) -> &[usize] {
        &self.cached_visible_rows
    }

    fn recompute_visible_rows(&mut self) {
        let ordered = self
            .table
            .sorted_row_indices(self.sort_col, self.sort_order);
        let q = self.cached_query.trim();
        if q.is_empty() {
            self.cached_visible_rows = ordered;
            return;
        }
        let q_lower = q.to_lowercase();
        let has_header = self.table.has_header;
        self.cached_visible_rows = ordered
            .into_iter()
            .filter(|&row_idx| {
                (has_header && row_idx == 0)
                    || self.table.rows[row_idx]
                        .iter()
                        .any(|c| c.to_lowercase().contains(&q_lower))
            })
            .collect();
    }
}

const CHECKLIST_PREFIXES: &[(&str, bool)] = &[
    ("- [ ] ", false),
    ("- [x] ", true),
    ("- [X] ", true),
    ("* [ ] ", false),
    ("* [x] ", true),
    ("* [X] ", true),
    ("[ ] ", false),
    ("[x] ", true),
    ("[X] ", true),
];

pub fn is_line_checked(line: &str) -> bool {
    let trimmed = line.trim_start();
    if trimmed.starts_with("✓ ") {
        return true;
    }
    CHECKLIST_PREFIXES
        .iter()
        .any(|&(marker, checked)| checked && trimmed.starts_with(marker))
}

pub fn toggle_line_done(line: &str) -> String {
    let trimmed = line.trim_start();
    let indent = &line[..line.len() - trimmed.len()];
    for &(marker, checked) in CHECKLIST_PREFIXES {
        if let Some(body) = trimmed.strip_prefix(marker) {
            let flipped = if checked {
                marker.replacen("[x]", "[ ]", 1).replacen("[X]", "[ ]", 1)
            } else {
                marker.replacen("[ ]", "[x]", 1)
            };
            return format!("{indent}{flipped}{body}");
        }
    }
    if let Some(body) = trimmed.strip_prefix("✓ ") {
        format!("{indent}{body}")
    } else {
        format!("{indent}✓ {trimmed}")
    }
}

pub fn clean_line_for_copy(line: &str) -> &str {
    let trimmed = line.trim_start();
    if let Some(body) = trimmed.strip_prefix("✓ ") {
        return body;
    }
    for &(marker, _) in CHECKLIST_PREFIXES {
        if let Some(body) = trimmed.strip_prefix(marker) {
            return body;
        }
    }
    trimmed
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn seed_workspace_fills_empty_deduplicates_and_caps_tabs() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("workspace.json");

        let first_id = seed_workspace_at(&path, Some("first note".into()), None, false, false)
            .unwrap()
            .expect("should return tab id");
        let ws = load_workspace_from(&path);
        assert_eq!(ws.tabs.len(), 1);
        assert_eq!(ws.tabs[0].content, "first note");

        let tbl_id = seed_workspace_at(&path, Some("a\tb\n1\t2".into()), None, false, false)
            .unwrap()
            .expect("should return table tab id");
        let ws = load_workspace_from(&path);
        assert_eq!(ws.tabs.len(), 2);
        assert_eq!(ws.active_tab, 0);
        assert!(ws.tabs[0].view_as_table);

        // Removing the promoted tab leaves the remaining tab cleanly intact.
        assert!(remove_tab_at(&path, &tbl_id).unwrap());
        let ws = load_workspace_from(&path);
        assert_eq!(ws.tabs.len(), 1);
        assert_eq!(ws.tabs[0].id, first_id);

        seed_workspace_at(&path, Some("a\tb\n1\t2".into()), None, false, false).unwrap();

        // Duplicate content activates existing tab instead of cloning.
        seed_workspace_at(&path, Some("first note".into()), None, false, false).unwrap();
        let ws = load_workspace_from(&path);
        assert_eq!(ws.tabs.len(), 2);
        assert_eq!(ws.active_tab, 1);

        // Blank seed opens a fresh tab.
        seed_workspace_at(&path, None, None, false, true).unwrap();
        let ws = load_workspace_from(&path);
        assert_eq!(ws.tabs.len(), 3);
        assert!(ws.tabs[ws.active_tab].content.is_empty());

        for i in 0..15 {
            seed_workspace_at(&path, Some(format!("note {i}")), None, false, false).unwrap();
        }
        assert_eq!(load_workspace_from(&path).tabs.len(), MAX_TABS);
    }

    #[test]
    fn checklist_and_done_helpers_handle_prefixes_and_copy_clean() {
        assert!(!is_line_checked("  - [ ] ship it"));
        assert_eq!(toggle_line_done("  - [ ] ship it"), "  - [x] ship it");
        assert!(is_line_checked("  - [x] ship it"));
        assert_eq!(toggle_line_done("  - [x] ship it"), "  - [ ] ship it");
        assert_eq!(clean_line_for_copy("  - [x] cargo test"), "cargo test");

        assert!(!is_line_checked("step 1"));
        assert_eq!(toggle_line_done("step 1"), "✓ step 1");
        assert!(is_line_checked("✓ step 1"));
        assert_eq!(toggle_line_done("✓ step 1"), "step 1");
        assert_eq!(clean_line_for_copy("✓ cargo build"), "cargo build");
    }

    #[test]
    fn table_state_filters_and_mutates_cells() {
        let tbl = ParsedTable::detect("Name\tVal\nB\t2\nA\t10").unwrap();
        let mut state = TableState::new(tbl);
        state.mutate(|t| t.set_cell(1, 0, "Z".into()));
        assert_eq!(state.table().cell(1, 0), "Z");
        state.ensure_filter("a");
        assert_eq!(state.visible_rows(), &[0, 2]);
    }

    #[test]
    fn list_activate_and_append_workspace_helpers_roundtrip() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("workspace.json");

        let id1 = seed_workspace_at(&path, Some("cmd-one".into()), None, false, false)
            .unwrap()
            .unwrap();
        let id2 = seed_workspace_at(
            &path,
            Some("HOST=localhost\nPORT=5432".into()),
            None,
            false,
            false,
        )
        .unwrap()
        .unwrap();

        let summaries = list_notes_at(&path);
        assert_eq!(summaries.len(), 2);
        assert_eq!(summaries[0].id, id2);
        assert_eq!(summaries[0].format_tag, "键");

        assert!(activate_tab_at(&path, &id1).unwrap());
        let mut ws = load_workspace_from(&path);
        ws.tabs[ws.active_tab].raw_override = true;
        ws.tabs[ws.active_tab].custom_size = Some((520.0, 360.0));
        write_json_atomic(&path, &ws).unwrap();

        let appended_id = append_workspace_at(&path, "cmd-two\n").unwrap().unwrap();
        assert_eq!(appended_id, id1);
        let ws = load_workspace_from(&path);
        assert_eq!(ws.tabs[ws.active_tab].content, "cmd-one\ncmd-two");
        assert!(ws.tabs[ws.active_tab].raw_override);
        assert_eq!(ws.tabs[ws.active_tab].custom_size, Some((520.0, 360.0)));
    }

    #[test]
    fn rename_tab_persists_custom_title_and_clears_back_to_auto_label() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("workspace.json");

        let id = seed_workspace_at(
            &path,
            Some("first line body\nsecond".into()),
            None,
            false,
            false,
        )
        .unwrap()
        .unwrap();
        assert_eq!(list_notes_at(&path)[0].title, "first line b…");

        assert!(rename_tab_at(&path, &id, Some("  上线清单\n")).unwrap());
        let ws = load_workspace_from(&path);
        assert_eq!(ws.tabs[0].title.as_deref(), Some("上线清单"));
        assert_eq!(list_notes_at(&path)[0].title, "上线清单");

        // Clearing custom title restores automatic first-line title.
        assert!(rename_tab_at(&path, &id, Some("   ")).unwrap());
        let ws = load_workspace_from(&path);
        assert_eq!(ws.tabs[0].title, None);
        assert_eq!(list_notes_at(&path)[0].title, "first line b…");
    }
}
