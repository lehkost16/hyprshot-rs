//! Smart tabular text detection, parsing, column sizing, and export helpers
//! for Slate's interactive Text & Table Sticky Note (`StickyNoteView`).
//!
//! Supports:
//! - HTML `<table>` snippets (browsers, Feishu/Lark, Notion, Office)
//! - TSV (Excel, WPS, Google Sheets, Feishu/Lark, DB clients) with RFC-4180 quoted cells
//! - GitHub-Flavored Markdown pipe tables (with column alignment preservation)
//! - RFC-4180 CSV with strict false-positive guardrails against regular prose

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TableFormat {
    Html,
    Tsv,
    Markdown,
    Csv,
}

impl TableFormat {
    pub fn badge(self) -> &'static str {
        match self {
            Self::Html => "HTML",
            Self::Tsv => "TSV",
            Self::Markdown => "Markdown",
            Self::Csv => "CSV",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortOrder {
    None,
    Asc,
    Desc,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColumnAlign {
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedTable {
    pub format: TableFormat,
    pub has_header: bool,
    pub alignments: Vec<ColumnAlign>,
    pub rows: Vec<Vec<String>>,
}

impl ParsedTable {
    /// Attempts automatic tabular detection (Markdown → TSV → CSV).
    /// Returns `None` for regular prose or tab-indented source code.
    pub fn detect(raw: &str) -> Option<Self> {
        let normalized = normalize_line_endings(raw);
        let trimmed = normalized.trim_matches('\n');
        if trimmed.trim().is_empty() {
            return None;
        }
        if let Some(md) = parse_markdown_table(trimmed) {
            return Some(md);
        }
        if let Some(tsv) = parse_tsv_table(trimmed) {
            return Some(tsv);
        }
        if let Some(csv) = parse_csv_table(trimmed, false) {
            return Some(csv);
        }
        if let Some(cli) = parse_aligned_cli_table(trimmed) {
            return Some(cli);
        }
        None
    }

    /// Parses text into a table even when automatic heuristics are unsure
    /// (used when the user explicitly toggles Table view or passes `--table`).
    pub fn parse_forced(raw: &str) -> Self {
        let normalized = normalize_line_endings(raw);
        let trimmed = normalized.trim_matches('\n');
        if let Some(detected) = Self::detect(trimmed) {
            return detected;
        }
        if let Some(csv) = parse_csv_table(trimmed, true) {
            return csv;
        }
        if let Some(pipe) = parse_loose_pipe_table(trimmed) {
            return pipe;
        }
        if let Some(spaces) = parse_multispace_table(trimmed) {
            return spaces;
        }
        // Fallback: single-column table of non-empty lines so the view is never broken.
        let mut rows: Vec<Vec<String>> = trimmed
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| vec![l.trim().to_string()])
            .collect();
        if rows.is_empty() {
            rows.push(vec![String::new()]);
        }
        let has_header = rows.len() >= 2;
        Self {
            format: TableFormat::Tsv,
            has_header,
            alignments: vec![ColumnAlign::Left],
            rows,
        }
    }

    pub fn row_count(&self) -> usize {
        self.rows.len()
    }

    pub fn col_count(&self) -> usize {
        self.rows.first().map_or(0, Vec::len)
    }

    pub fn cell(&self, row: usize, col: usize) -> &str {
        self.rows
            .get(row)
            .and_then(|r| r.get(col))
            .map_or("", String::as_str)
    }

    pub fn set_cell(&mut self, row: usize, col: usize, value: String) {
        if let Some(r) = self.rows.get_mut(row)
            && let Some(c) = r.get_mut(col)
        {
            *c = value;
        }
    }

    /// Formats a single row as Excel/Sheets-ready TSV.
    pub fn row_as_tsv(&self, row: usize) -> String {
        let Some(cells) = self.rows.get(row) else {
            return String::new();
        };
        cells
            .iter()
            .map(|c| escape_delimited(c, '\t'))
            .collect::<Vec<_>>()
            .join("\t")
    }

    /// Parses an HTML snippet containing a `<table>` element into a `ParsedTable`.
    pub fn from_html(html: &str) -> Option<Self> {
        parse_html_table(html)
    }

    /// Formats a single column as Excel/Sheets-safe newline-separated values.
    /// Cells containing internal newlines or quotes are RFC-4180 quoted so pasting
    /// back into spreadsheets does not shift subsequent rows.
    pub fn col_as_lines(&self, col: usize, include_header: bool) -> String {
        let start = usize::from(self.has_header && !include_header && self.rows.len() > 1);
        self.rows
            .iter()
            .skip(start)
            .map(|r| {
                let c = r.get(col).map_or("", String::as_str);
                escape_delimited(c, '\t')
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Formats an inclusive rectangular cell range as Excel/Sheets-ready TSV.
    pub fn range_as_tsv(&self, r0: usize, c0: usize, r1: usize, c1: usize) -> String {
        if self.rows.is_empty() || self.col_count() == 0 {
            return String::new();
        }
        let max_r = self.row_count().saturating_sub(1);
        let max_c = self.col_count().saturating_sub(1);
        let (ra, rb) = (r0.min(r1).min(max_r), r0.max(r1).min(max_r));
        let (ca, cb) = (c0.min(c1).min(max_c), c0.max(c1).min(max_c));
        (ra..=rb)
            .map(|r| {
                (ca..=cb)
                    .map(|c| escape_delimited(self.cell(r, c), '\t'))
                    .collect::<Vec<_>>()
                    .join("\t")
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Inserts an empty row at `index` (clamped to `0..=row_count()`).
    pub fn insert_row(&mut self, index: usize) {
        let cols = self.col_count().max(1);
        let at = index.min(self.rows.len());
        self.rows.insert(at, vec![String::new(); cols]);
    }

    /// Removes the row at `index` when at least one row would remain.
    pub fn remove_row(&mut self, index: usize) -> bool {
        if self.rows.len() <= 1 || index >= self.rows.len() {
            return false;
        }
        self.rows.remove(index);
        true
    }

    /// Inserts an empty column at `index` (clamped to `0..=col_count()`).
    pub fn insert_col(&mut self, index: usize) {
        let at = index.min(self.col_count());
        for row in &mut self.rows {
            row.insert(at.min(row.len()), String::new());
        }
        self.alignments
            .insert(at.min(self.alignments.len()), ColumnAlign::Left);
    }

    /// Removes the column at `index` when at least one column would remain.
    pub fn remove_col(&mut self, index: usize) -> bool {
        if self.col_count() <= 1 || index >= self.col_count() {
            return false;
        }
        for row in &mut self.rows {
            if index < row.len() {
                row.remove(index);
            }
        }
        if index < self.alignments.len() {
            self.alignments.remove(index);
        }
        true
    }

    /// Returns row indices in display order, sorting data rows by `col` while keeping
    /// the header row pinned at index `0` when `has_header` is true.
    pub fn sorted_row_indices(&self, col: Option<usize>, order: SortOrder) -> Vec<usize> {
        let start = usize::from(self.has_header && self.rows.len() > 1);
        let mut out: Vec<usize> = (0..self.row_count()).collect();
        if order == SortOrder::None {
            return out;
        }
        let Some(col_idx) = col.filter(|&c| c < self.col_count()) else {
            return out;
        };
        let slice = &mut out[start..];
        slice.sort_by(|&a, &b| {
            let ca = self.cell(a, col_idx).trim();
            let cb = self.cell(b, col_idx).trim();
            let ord = compare_cells(ca, cb);
            match order {
                SortOrder::Asc => ord,
                SortOrder::Desc => ord.reverse(),
                SortOrder::None => std::cmp::Ordering::Equal,
            }
        });
        out
    }

    /// Serializes the entire table as TSV (pastes directly back into Excel/WPS/Feishu).
    pub fn to_tsv(&self) -> String {
        self.rows
            .iter()
            .map(|row| {
                row.iter()
                    .map(|c| escape_delimited(c, '\t'))
                    .collect::<Vec<_>>()
                    .join("\t")
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Serializes the entire table as RFC-4180 CSV.
    pub fn to_csv(&self) -> String {
        self.rows
            .iter()
            .map(|row| {
                row.iter()
                    .map(|c| escape_delimited(c, ','))
                    .collect::<Vec<_>>()
                    .join(",")
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Serializes the entire table as a clean GitHub-Flavored Markdown table.
    pub fn to_markdown(&self) -> String {
        let cols = self.col_count();
        if cols == 0 || self.rows.is_empty() {
            return String::new();
        }
        let header: Vec<String> = if self.has_header {
            self.rows[0].iter().map(|c| escape_md_cell(c)).collect()
        } else {
            (0..cols).map(|i| format!("Col {}", i + 1)).collect()
        };
        let sep: Vec<&'static str> = (0..cols)
            .map(|i| match self.alignments.get(i).copied() {
                Some(ColumnAlign::Center) => ":---:",
                Some(ColumnAlign::Right) => "---:",
                _ => "---",
            })
            .collect();
        let data_start = usize::from(self.has_header);

        let mut lines = Vec::with_capacity(self.rows.len() + 2);
        lines.push(format!("| {} |", header.join(" | ")));
        lines.push(format!("| {} |", sep.join(" | ")));
        for row in self.rows.iter().skip(data_start) {
            let escaped: Vec<String> = row.iter().map(|c| escape_md_cell(c)).collect();
            lines.push(format!("| {} |", escaped.join(" | ")));
        }
        lines.join("\n")
    }

    /// Serializes back to the table's original format after inline edits.
    /// Avoids fabricating synthetic header rows for headerless Markdown tables.
    pub fn to_source_text(&self) -> String {
        match self.format {
            TableFormat::Tsv | TableFormat::Html => self.to_tsv(),
            TableFormat::Markdown if self.has_header => self.to_markdown(),
            TableFormat::Markdown => self
                .rows
                .iter()
                .map(|row| {
                    let cells: Vec<String> = row.iter().map(|c| escape_md_cell(c)).collect();
                    format!("| {} |", cells.join(" | "))
                })
                .collect::<Vec<_>>()
                .join("\n"),
            TableFormat::Csv => self.to_csv(),
        }
    }

    /// Estimates comfortable logical pixel widths per column based on CJK/ASCII visual width.
    pub fn estimate_column_widths(&self, font_size: f32) -> Vec<f32> {
        let cols = self.col_count();
        let char_px = (font_size * 0.62).max(6.5);
        let min_w = (font_size * 4.5).clamp(56.0, 92.0);
        let max_w = (font_size * 22.0).clamp(240.0, 360.0);
        let pad_x = 24.0;

        (0..cols)
            .map(|col| {
                let mut max_units = 4.0f32;
                for row in &self.rows {
                    if let Some(cell) = row.get(col) {
                        for line in cell.lines() {
                            max_units = max_units.max(visual_width_units(line));
                        }
                    }
                }
                (max_units * char_px + pad_x).clamp(min_w, max_w).round()
            })
            .collect()
    }
}

/// Returns `true` when clipboard text clearly represents a spreadsheet/table
/// (TSV or Markdown table). Used by `slate pin` when the clipboard contains BOTH
/// a bitmap and tabular text (e.g. copying cells from Excel / WPS / Feishu / browser).
pub fn is_likely_tabular_clipboard_text(text: &str) -> bool {
    let Some(table) = ParsedTable::detect(text) else {
        return false;
    };
    match table.format {
        TableFormat::Html => table.col_count() >= 2 && table.row_count() >= 2,
        TableFormat::Markdown => table.col_count() >= 2 && table.row_count() >= 2,
        TableFormat::Tsv => {
            table.col_count() >= 2
                && (table.row_count() >= 2
                    || table.rows[0]
                        .iter()
                        .filter(|c| !c.trim().is_empty())
                        .count()
                        >= 2)
        }
        TableFormat::Csv => false,
    }
}

/// Estimates visual character units (CJK/wide glyphs = 2.0, narrow ASCII = 1.0).
pub fn visual_width_units(s: &str) -> f32 {
    s.chars()
        .map(|ch| {
            if is_wide_char(ch) {
                2.0
            } else if ch == '\t' {
                4.0
            } else {
                1.0
            }
        })
        .sum()
}

fn is_wide_char(ch: char) -> bool {
    let cp = ch as u32;
    matches!(
        cp,
        0x1100..=0x115F
            | 0x2E80..=0x303E
            | 0x3041..=0x33FF
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xA000..=0xA4CF
            | 0xAC00..=0xD7A3
            | 0xF900..=0xFAFF
            | 0xFE10..=0xFE19
            | 0xFE30..=0xFE6F
            | 0xFF01..=0xFF60
            | 0xFFE0..=0xFFE6
            | 0x20000..=0x2FFFD
            | 0x30000..=0x3FFFD
    )
}

fn normalize_line_endings(s: &str) -> String {
    s.replace("\r\n", "\n").replace('\r', "\n")
}

fn escape_delimited(cell: &str, delim: char) -> String {
    if cell.contains(delim) || cell.contains('"') || cell.contains('\n') || cell.contains('\r') {
        format!("\"{}\"", cell.replace('"', "\"\""))
    } else {
        cell.to_string()
    }
}

fn escape_md_cell(cell: &str) -> String {
    cell.replace('|', "\\|").replace('\n', "<br>")
}

fn normalize_rows(mut rows: Vec<Vec<String>>) -> Vec<Vec<String>> {
    // Drop trailing completely empty rows.
    while rows
        .last()
        .is_some_and(|r| r.iter().all(|c| c.trim().is_empty()))
    {
        rows.pop();
    }
    let max_cols = rows.iter().map(Vec::len).max().unwrap_or(0);
    for row in &mut rows {
        if row.len() < max_cols {
            row.resize(max_cols, String::new());
        }
    }
    rows
}

fn infer_has_header(rows: &[Vec<String>]) -> bool {
    if rows.len() < 2 {
        return false;
    }
    // If row 0 has at least one non-empty non-pure-numeric label, treat it as header.
    let first = &rows[0];
    let non_empty = first.iter().filter(|c| !c.trim().is_empty()).count();
    if non_empty == 0 {
        return false;
    }
    let numeric_first = first.iter().filter(|c| is_numeric_like(c)).count();
    numeric_first < non_empty
}

fn compare_cells(a: &str, b: &str) -> std::cmp::Ordering {
    match (parse_numeric_like(a), parse_numeric_like(b)) {
        (Some(na), Some(nb)) => na.total_cmp(&nb),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => a.to_lowercase().cmp(&b.to_lowercase()),
    }
}

fn parse_numeric_like(s: &str) -> Option<f64> {
    let t = s
        .trim()
        .trim_start_matches(['$', '¥', '€', '£', '+', '-'])
        .trim_end_matches('%');
    if t.is_empty() {
        return None;
    }
    let sign = if s.trim().starts_with('-') { -1.0 } else { 1.0 };
    t.replace(',', "").parse::<f64>().ok().map(|v| v * sign)
}

fn is_numeric_like(s: &str) -> bool {
    parse_numeric_like(s).is_some()
}

/// Parses RFC-4180 delimited records (TSV or CSV), handling quoted multiline fields.
/// If EOF is hit with an unclosed quote, falls back to unquoted splitting from the
/// start of the unclosed row so a single stray `"` never swallows the rest of the table.
fn parse_delimited(input: &str, delim: char) -> Vec<Vec<String>> {
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;
    let mut field_started = false;
    let mut row_start_byte = 0usize;
    let mut chars = input.char_indices().peekable();

    while let Some((idx, ch)) = chars.next() {
        if in_quotes {
            if ch == '"' {
                if chars.peek().is_some_and(|&(_, next)| next == '"') {
                    chars.next();
                    field.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                field.push(ch);
            }
        } else if ch == '"' && !field_started {
            in_quotes = true;
            field_started = true;
        } else if ch == delim {
            row.push(std::mem::take(&mut field));
            field_started = false;
        } else if ch == '\n' {
            row.push(std::mem::take(&mut field));
            rows.push(std::mem::take(&mut row));
            field_started = false;
            row_start_byte = idx + 1;
        } else {
            field.push(ch);
            field_started = true;
        }
    }
    if in_quotes {
        // Recover by splitting the tail literally so an unclosed quote only affects itself.
        for line in input[row_start_byte..].split('\n') {
            rows.push(line.split(delim).map(ToString::to_string).collect());
        }
    } else if field_started || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows
}

fn parse_tsv_table(input: &str) -> Option<ParsedTable> {
    if !input.contains('\t') {
        return None;
    }
    let raw_rows = parse_delimited(input, '\t');
    let non_empty_rows: Vec<Vec<String>> = raw_rows
        .into_iter()
        .filter(|r| r.iter().any(|c| !c.trim().is_empty()))
        .collect();
    if non_empty_rows.is_empty() {
        return None;
    }

    let multi_col_rows: Vec<&Vec<String>> =
        non_empty_rows.iter().filter(|r| r.len() >= 2).collect();
    if multi_col_rows.is_empty() {
        return None;
    }

    // Reject tab-indented source code where tabs only appear as leading indentation (col 0 empty).
    let rows_with_non_empty_first = multi_col_rows
        .iter()
        .filter(|r| !r[0].trim().is_empty())
        .count();
    if rows_with_non_empty_first == 0 {
        return None;
    }
    // If multi-line and most rows don't have tabs (e.g. prose with one stray tab), skip.
    if non_empty_rows.len() >= 3 && multi_col_rows.len() * 2 < non_empty_rows.len() {
        return None;
    }

    let rows = normalize_rows(non_empty_rows);
    let cols = rows.first().map_or(0, Vec::len);
    if cols < 2 {
        return None;
    }
    let has_header = infer_has_header(&rows);
    let alignments = infer_alignments(&rows, has_header);
    Some(ParsedTable {
        format: TableFormat::Tsv,
        has_header,
        alignments,
        rows,
    })
}

fn parse_markdown_table(input: &str) -> Option<ParsedTable> {
    let lines: Vec<&str> = input
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    if lines.len() < 2 {
        return None;
    }

    // Standard GFM table: header row + separator row (+ optional body rows).
    let sep_aligns = parse_md_separator_row(lines[1]);
    if let Some(mut alignments) = sep_aligns {
        let header = split_md_row(lines[0])?;
        if header.len() < 2 && !(lines[0].starts_with('|') && lines[0].ends_with('|')) {
            return None;
        }
        let mut rows = vec![header];
        for line in &lines[2..] {
            let cells = split_md_row(line)?;
            rows.push(cells);
        }
        let rows = normalize_rows(rows);
        let cols = rows.first().map_or(0, Vec::len);
        if cols == 0 {
            return None;
        }
        alignments.resize(cols, ColumnAlign::Left);
        return Some(ParsedTable {
            format: TableFormat::Markdown,
            has_header: true,
            alignments,
            rows,
        });
    }

    // Also detect enclosed pipe tables without a separator row (`| a | b |` on every line).
    if lines.len() >= 2 && lines.iter().all(|l| l.starts_with('|') && l.ends_with('|')) {
        let mut rows = Vec::with_capacity(lines.len());
        for line in &lines {
            rows.push(split_md_row(line)?);
        }
        let cols = rows[0].len();
        if cols >= 2 && rows.iter().all(|r| r.len() == cols) {
            let has_header = infer_has_header(&rows);
            let alignments = infer_alignments(&rows, has_header);
            return Some(ParsedTable {
                format: TableFormat::Markdown,
                has_header,
                alignments,
                rows,
            });
        }
    }

    None
}

fn parse_loose_pipe_table(input: &str) -> Option<ParsedTable> {
    let lines: Vec<&str> = input
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    if lines.is_empty() || !lines.iter().any(|l| l.contains('|')) {
        return None;
    }
    let mut rows = Vec::new();
    for line in &lines {
        if parse_md_separator_row(line).is_some() {
            continue;
        }
        if let Some(cells) = split_md_row(line) {
            rows.push(cells);
        }
    }
    let rows = normalize_rows(rows);
    let cols = rows.first().map_or(0, Vec::len);
    if cols < 2 {
        return None;
    }
    let has_header = infer_has_header(&rows);
    let alignments = infer_alignments(&rows, has_header);
    Some(ParsedTable {
        format: TableFormat::Markdown,
        has_header,
        alignments,
        rows,
    })
}

fn split_md_row(line: &str) -> Option<Vec<String>> {
    if !line.contains('|') {
        return None;
    }
    let mut s = line.trim();
    if let Some(rest) = s.strip_prefix('|') {
        s = rest;
    }
    if s.ends_with('|') && !s.ends_with("\\|") {
        s = &s[..s.len() - 1];
    }
    let mut cells = Vec::new();
    let mut current = String::new();
    let mut chars = s.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\' && chars.peek() == Some(&'|') {
            chars.next();
            current.push('|');
        } else if ch == '|' {
            cells.push(current.trim().replace("<br>", "\n"));
            current.clear();
        } else {
            current.push(ch);
        }
    }
    cells.push(current.trim().replace("<br>", "\n"));
    if cells.is_empty() { None } else { Some(cells) }
}

fn parse_md_separator_row(line: &str) -> Option<Vec<ColumnAlign>> {
    let cells = split_md_row(line)?;
    if cells.is_empty() {
        return None;
    }
    let mut aligns = Vec::with_capacity(cells.len());
    for cell in cells {
        let t = cell.trim();
        if t.is_empty() {
            return None;
        }
        let left_colon = t.starts_with(':');
        let right_colon = t.ends_with(':');
        let core = t.trim_matches(':');
        if core.is_empty() || !core.chars().all(|c| c == '-') {
            return None;
        }
        let align = match (left_colon, right_colon) {
            (true, true) => ColumnAlign::Center,
            (false, true) => ColumnAlign::Right,
            _ => ColumnAlign::Left,
        };
        aligns.push(align);
    }
    Some(aligns)
}

fn parse_csv_table(input: &str, forced: bool) -> Option<ParsedTable> {
    if !input.contains(',') {
        return None;
    }
    let raw_rows: Vec<Vec<String>> = parse_delimited(input, ',')
        .into_iter()
        .filter(|r| r.iter().any(|c| !c.trim().is_empty()))
        .map(|r| r.into_iter().map(|c| c.trim().to_string()).collect())
        .collect();
    if raw_rows.len() < 2 {
        return None;
    }
    let expected_cols = raw_rows[0].len();
    if expected_cols < 2 {
        return None;
    }

    if !forced {
        // Strict consistency check so prose sentences with commas are never misclassified as CSV.
        let matching = raw_rows.iter().filter(|r| r.len() == expected_cols).count();
        if matching != raw_rows.len() {
            return None;
        }
        let total_cells = raw_rows.len() * expected_cols;
        let total_units: f32 = raw_rows
            .iter()
            .flat_map(|r| r.iter())
            .map(|c| visual_width_units(c))
            .sum();
        let avg_units = total_units / total_cells.max(1) as f32;
        if expected_cols == 2 && (raw_rows.len() < 3 || avg_units > 42.0) {
            return None;
        }
        if avg_units > 72.0 {
            return None;
        }
    }

    let rows = normalize_rows(raw_rows);
    let cols = rows.first().map_or(0, Vec::len);
    if cols < 2 {
        return None;
    }
    let has_header = infer_has_header(&rows);
    let alignments = infer_alignments(&rows, has_header);
    Some(ParsedTable {
        format: TableFormat::Csv,
        has_header,
        alignments,
        rows,
    })
}

fn split_multispace_row(line: &str) -> Vec<String> {
    let mut cells = Vec::new();
    let mut current = String::new();
    let mut space_run = 0usize;
    for ch in line.chars() {
        if ch == ' ' {
            space_run += 1;
        } else {
            if space_run >= 2 {
                cells.push(std::mem::take(&mut current));
            } else if space_run == 1 {
                current.push(' ');
            }
            space_run = 0;
            current.push(ch);
        }
    }
    if !current.is_empty() {
        cells.push(current);
    }
    cells
}

fn parse_aligned_cli_table(input: &str) -> Option<ParsedTable> {
    let raw_lines: Vec<&str> = input.lines().filter(|l| !l.trim().is_empty()).collect();
    if raw_lines.len() < 2 {
        return None;
    }
    // Reject indented code or nested blocks where columns come from leading indentation.
    if raw_lines[0].starts_with([' ', '\t']) {
        return None;
    }
    let indented = raw_lines
        .iter()
        .filter(|l| l.starts_with("  ") || l.starts_with('\t'))
        .count();
    if indented * 4 > raw_lines.len() {
        return None;
    }
    let rows: Vec<Vec<String>> = raw_lines
        .iter()
        .map(|l| split_multispace_row(l.trim()))
        .collect();
    let expected_cols = rows[0].len();
    if !(2..=12).contains(&expected_cols) {
        return None;
    }
    let matching = rows.iter().filter(|r| r.len() == expected_cols).count();
    let multi_col = rows.iter().filter(|r| r.len() >= 2).count();
    if rows.len() == 2 && matching < 2 {
        return None;
    }
    if matching * 4 < rows.len() * 3 || multi_col * 4 < rows.len() * 3 {
        return None;
    }
    let total_cells: usize = rows.iter().map(Vec::len).sum();
    let total_units: f32 = rows
        .iter()
        .flat_map(|r| r.iter())
        .map(|c| visual_width_units(c))
        .sum();
    if total_units / total_cells.max(1) as f32 > 40.0 {
        return None;
    }
    let rows = normalize_rows(rows);
    let cols = rows.first().map_or(0, Vec::len);
    if cols < 2 {
        return None;
    }
    let has_header = infer_has_header(&rows);
    let alignments = infer_alignments(&rows, has_header);
    Some(ParsedTable {
        format: TableFormat::Tsv,
        has_header,
        alignments,
        rows,
    })
}

fn parse_multispace_table(input: &str) -> Option<ParsedTable> {
    let lines: Vec<&str> = input
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    if lines.len() < 2 {
        return None;
    }
    let rows: Vec<Vec<String>> = lines
        .iter()
        .map(|line| split_multispace_row(line))
        .collect();
    if rows.iter().filter(|r| r.len() >= 2).count() * 2 < rows.len() {
        return None;
    }
    let rows = normalize_rows(rows);
    let cols = rows.first().map_or(0, Vec::len);
    if cols < 2 {
        return None;
    }
    let has_header = infer_has_header(&rows);
    let alignments = infer_alignments(&rows, has_header);
    Some(ParsedTable {
        format: TableFormat::Tsv,
        has_header,
        alignments,
        rows,
    })
}

/// Lightweight HTML `<table>` extractor for clipboard payloads copied from
/// browsers, Feishu/Lark, Notion, Excel Web, and Docs without pulling in an HTML crate.
fn parse_html_table(html: &str) -> Option<ParsedTable> {
    let lower = html.to_ascii_lowercase();
    let table_start = lower.find("<table")?;
    let table_rel_end = lower[table_start..].find("</table>")?;
    let table_html = &html[table_start..table_start + table_rel_end + "</table>".len()];
    let table_lower = table_html.to_ascii_lowercase();

    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut header_seen = false;
    let mut col_aligns: Vec<ColumnAlign> = Vec::new();
    let mut pos = 0usize;

    while let Some(rel_tr) = find_tag_open(&table_lower[pos..], "tr") {
        let tr_tag_start = pos + rel_tr;
        let Some(rel_tr_gt) = table_lower[tr_tag_start..].find('>') else {
            break;
        };
        let tr_body_start = tr_tag_start + rel_tr_gt + 1;
        let next_tr = find_tag_open(&table_lower[tr_body_start..], "tr").map(|i| tr_body_start + i);
        let close_tr = table_lower[tr_body_start..]
            .find("</tr>")
            .map(|i| tr_body_start + i);
        let tr_body_end = match (close_tr, next_tr) {
            (Some(c), Some(n)) => c.min(n),
            (Some(c), None) => c,
            (None, Some(n)) => n,
            (None, None) => table_lower.len(),
        };
        let tr_slice = &table_html[tr_body_start..tr_body_end];
        let tr_lower = &table_lower[tr_body_start..tr_body_end];

        let mut cells = Vec::new();
        let mut row_is_header = false;
        let mut cpos = 0usize;
        let mut col_idx = 0usize;
        while let Some((cell_off, tag_name)) = find_next_cell_tag(&tr_lower[cpos..]) {
            let tag_start = cpos + cell_off;
            let Some(rel_gt) = tr_lower[tag_start..].find('>') else {
                break;
            };
            let attrs = &tr_lower[tag_start + tag_name.len() + 1..tag_start + rel_gt];
            let content_start = tag_start + rel_gt + 1;
            let close_pat = format!("</{tag_name}>");
            let next_cell =
                find_next_cell_tag(&tr_lower[content_start..]).map(|(i, _)| content_start + i);
            let close_cell = tr_lower[content_start..]
                .find(&close_pat)
                .map(|i| content_start + i);
            let content_end = match (close_cell, next_cell) {
                (Some(c), Some(n)) => c.min(n),
                (Some(c), None) => c,
                (None, Some(n)) => n,
                (None, None) => tr_lower.len(),
            };
            if tag_name == "th" {
                row_is_header = true;
            }
            if let Some(al) = parse_html_align(attrs) {
                if col_aligns.len() <= col_idx {
                    col_aligns.resize(col_idx + 1, ColumnAlign::Left);
                }
                col_aligns[col_idx] = al;
            }
            let text = strip_html_cell_text(&tr_slice[content_start..content_end]);
            cells.push(text);
            col_idx += 1;
            cpos = content_end;
        }
        if !cells.is_empty() {
            if rows.is_empty() && row_is_header {
                header_seen = true;
            }
            rows.push(cells);
        }
        pos = tr_body_end.saturating_add(1).min(table_lower.len());
    }

    let rows = normalize_rows(rows);
    let cols = rows.first().map_or(0, Vec::len);
    if rows.len() < 2 || cols < 2 {
        return None;
    }
    let has_header = header_seen || infer_has_header(&rows);
    let mut alignments = infer_alignments(&rows, has_header);
    for (idx, al) in col_aligns.into_iter().enumerate() {
        if idx < alignments.len() && al != ColumnAlign::Left {
            alignments[idx] = al;
        }
    }
    Some(ParsedTable {
        format: TableFormat::Html,
        has_header,
        alignments,
        rows,
    })
}

fn find_tag_open(lower: &str, tag: &str) -> Option<usize> {
    let needle = format!("<{tag}");
    let mut offset = 0usize;
    while let Some(rel) = lower[offset..].find(&needle) {
        let abs = offset + rel;
        let after = lower.as_bytes().get(abs + needle.len()).copied();
        if matches!(after, Some(b'>' | b' ' | b'\t' | b'\n' | b'\r' | b'/')) {
            return Some(abs);
        }
        offset = abs + needle.len();
    }
    None
}

fn find_next_cell_tag(lower: &str) -> Option<(usize, &'static str)> {
    let th = find_tag_open(lower, "th").map(|i| (i, "th"));
    let td = find_tag_open(lower, "td").map(|i| (i, "td"));
    match (th, td) {
        (Some(a), Some(b)) => Some(if a.0 <= b.0 { a } else { b }),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    }
}

fn parse_html_align(attrs: &str) -> Option<ColumnAlign> {
    if attrs.contains("text-align:right")
        || attrs.contains("text-align: right")
        || attrs.contains("align=\"right\"")
        || attrs.contains("align='right'")
    {
        Some(ColumnAlign::Right)
    } else if attrs.contains("text-align:center")
        || attrs.contains("text-align: center")
        || attrs.contains("align=\"center\"")
        || attrs.contains("align='center'")
    {
        Some(ColumnAlign::Center)
    } else {
        None
    }
}

fn strip_html_cell_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut i = 0usize;
    let bytes = raw.as_bytes();
    while i < bytes.len() {
        if bytes[i] == b'<' {
            let Some(rel_gt) = raw[i..].find('>') else {
                break;
            };
            let tag = raw[i + 1..i + rel_gt].trim().to_ascii_lowercase();
            if (tag.starts_with("br") || tag == "/p" || tag == "/div" || tag == "/li")
                && !out.ends_with('\n')
                && !out.is_empty()
            {
                out.push('\n');
            }
            i += rel_gt + 1;
        } else {
            let ch = raw[i..].chars().next().unwrap_or(' ');
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    decode_html_entities(&out)
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

fn decode_html_entities(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        rest = &rest[amp..];
        let Some(semi) = rest.find(';') else {
            out.push_str(rest);
            return out;
        };
        let entity = &rest[1..semi];
        let decoded: Option<char> = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some(' '),
            e if e.starts_with("#x") || e.starts_with("#X") => u32::from_str_radix(&e[2..], 16)
                .ok()
                .and_then(char::from_u32),
            e if e.starts_with('#') => e[1..].parse::<u32>().ok().and_then(char::from_u32),
            _ => None,
        };
        if let Some(ch) = decoded {
            out.push(ch);
            rest = &rest[semi + 1..];
        } else {
            out.push('&');
            rest = &rest[1..];
        }
    }
    out.push_str(rest);
    out
}

fn infer_alignments(rows: &[Vec<String>], has_header: bool) -> Vec<ColumnAlign> {
    let cols = rows.first().map_or(0, Vec::len);
    let start = usize::from(has_header && rows.len() > 1);
    (0..cols)
        .map(|col| {
            let mut non_empty = 0usize;
            let mut numeric = 0usize;
            for row in rows.iter().skip(start) {
                if let Some(cell) = row.get(col)
                    && !cell.trim().is_empty()
                {
                    non_empty += 1;
                    if is_numeric_like(cell) {
                        numeric += 1;
                    }
                }
            }
            if non_empty > 0 && numeric * 4 >= non_empty * 3 {
                ColumnAlign::Right
            } else {
                ColumnAlign::Left
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_excel_tsv_with_quoted_multiline_cell() {
        let input =
            "姓名\t部门\t金额\r\n张三\t\"研发部\n基础设施\"\t12,800\r\n李四\t产品部\t9,500\r\n";
        let table = ParsedTable::detect(input).expect("should detect TSV");
        assert_eq!(table.format, TableFormat::Tsv);
        assert!(table.has_header);
        assert_eq!(table.row_count(), 3);
        assert_eq!(table.col_count(), 3);
        assert_eq!(table.cell(1, 1), "研发部\n基础设施");
        assert_eq!(table.alignments[2], ColumnAlign::Right);
        assert!(is_likely_tabular_clipboard_text(input));
        assert_eq!(table.col_as_lines(2, false), "12,800\n9,500");
        assert_eq!(table.row_as_tsv(2), "李四\t产品部\t9,500");
    }

    #[test]
    fn rejects_tab_indented_source_code_as_tsv() {
        let code = "\tfn main() {\n\t\tprintln!(\"hi\");\n\t}";
        assert!(ParsedTable::detect(code).is_none());
        assert!(!is_likely_tabular_clipboard_text(code));
    }

    #[test]
    fn detects_markdown_table_with_alignment_and_escaped_pipe() {
        let md = "| 字段 | 类型 | 说明 |\n| :--- | :---: | ---: |\n| a\\|b | int | 100 |\n| c | str | 200 |";
        let table = ParsedTable::detect(md).expect("should detect markdown table");
        assert_eq!(table.format, TableFormat::Markdown);
        assert!(table.has_header);
        assert_eq!(
            table.alignments,
            vec![ColumnAlign::Left, ColumnAlign::Center, ColumnAlign::Right]
        );
        assert_eq!(table.cell(1, 0), "a|b");
        assert!(table.to_markdown().contains("a\\|b"));
        assert!(is_likely_tabular_clipboard_text(md));
    }

    #[test]
    fn detects_csv_but_ignores_regular_prose_with_commas() {
        let csv = "Name,Role,Score\nAlice,Engineer,98\nBob,Designer,95";
        let table = ParsedTable::detect(csv).expect("should detect CSV");
        assert_eq!(table.format, TableFormat::Csv);
        assert_eq!(table.col_count(), 3);
        assert_eq!(table.cell(2, 1), "Designer");

        let prose = "Hello world, this is a regular paragraph sentence with a comma inside.\nAnd here is another long sentence, also with one comma in the middle.";
        assert!(ParsedTable::detect(prose).is_none());
    }

    #[test]
    fn forced_parse_handles_multispace_cli_output() {
        let ps_out =
            "NAME        STATUS   PORT\napi-server  running  8080\nworker      idle     9090";
        let table = ParsedTable::parse_forced(ps_out);
        assert_eq!(table.row_count(), 3);
        assert_eq!(table.col_count(), 3);
        assert_eq!(table.cell(1, 0), "api-server");
        assert_eq!(table.cell(2, 2), "9090");
    }

    #[test]
    fn detects_aligned_cli_table_and_rejects_indented_code_or_prose() {
        let kubectl = "NAME           READY   STATUS    AGE\napi-5d8f       1/1     Running   2d\nworker-7c9b    1/1     Running   5h";
        let table = ParsedTable::detect(kubectl).expect("should detect kubectl table");
        assert_eq!(table.format, TableFormat::Tsv);
        assert!(table.has_header);
        assert_eq!(table.row_count(), 3);
        assert_eq!(table.col_count(), 4);
        assert_eq!(table.cell(1, 2), "Running");

        let indented = "  let a = 1;  // first\n  let b = 2;  // second\n  let c = 3;  // third";
        assert!(ParsedTable::detect(indented).is_none());

        let prose = "This is a normal paragraph explaining how the service works.\nAnother line follows with no columns at all.";
        assert!(ParsedTable::detect(prose).is_none());
    }

    #[test]
    fn cjk_visual_width_gives_wider_columns_than_ascii() {
        let table = ParsedTable::detect("ID\t名称\n1\t项目进度总览表").unwrap();
        let widths = table.estimate_column_widths(13.0);
        assert!(widths[1] > widths[0]);
    }

    #[test]
    fn unclosed_quote_does_not_swallow_subsequent_rows() {
        let raw = "Key\tVal\n\"oops\t1\nNext\t2";
        let table = ParsedTable::detect(raw).expect("should recover TSV");
        assert_eq!(table.row_count(), 3);
        assert_eq!(table.cell(2, 0), "Next");
        assert_eq!(table.cell(2, 1), "2");
    }

    #[test]
    fn single_dash_markdown_separator_and_headerless_source_preserve_structure() {
        let md = "A | B\n-|-\n1 | 2";
        let mut table = ParsedTable::detect(md).expect("should parse single-dash GFM");
        assert_eq!(table.format, TableFormat::Markdown);
        table.has_header = false;
        assert!(!table.to_source_text().contains("Col 1"));
    }

    #[test]
    fn col_as_lines_escapes_multiline_cells() {
        let tsv = "Name\tNote\nA\t\"line1\nline2\"\nB\tok";
        let table = ParsedTable::detect(tsv).unwrap();
        assert_eq!(table.col_as_lines(1, false), "\"line1\nline2\"\nok");
    }

    #[test]
    fn html_table_parser_extracts_headers_alignment_and_entities() {
        let html = "<table><tr><th>Item</th><th style=\"text-align:right\">Price</th></tr><tr><td>A &amp; B</td><td align=\"right\">120</td></tr><tr><td>C<br>D</td><td>80</td></tr></table>";
        let table = ParsedTable::from_html(html).expect("should parse html table");
        assert_eq!(table.format, TableFormat::Html);
        assert!(table.has_header);
        assert_eq!(
            table.alignments,
            vec![ColumnAlign::Left, ColumnAlign::Right]
        );
        assert_eq!(table.cell(1, 0), "A & B");
        assert_eq!(table.cell(2, 0), "C\nD");
        assert!(is_likely_tabular_clipboard_text("a\tb\n1\t2"));
    }

    #[test]
    fn sort_and_row_col_mutations_keep_header_pinned() {
        let mut table = ParsedTable::detect("Name\tScore\nBob\t20\nAlice\t100\nCara\t5").unwrap();
        let asc = table.sorted_row_indices(Some(1), SortOrder::Asc);
        assert_eq!(asc, vec![0, 3, 1, 2]);
        let desc = table.sorted_row_indices(Some(1), SortOrder::Desc);
        assert_eq!(desc, vec![0, 2, 1, 3]);
        assert_eq!(table.range_as_tsv(0, 0, 1, 1), "Name\tScore\nBob\t20");

        table.insert_row(1);
        assert_eq!(table.row_count(), 5);
        assert!(table.remove_row(1));
        table.insert_col(1);
        assert_eq!(table.col_count(), 3);
        assert!(table.remove_col(1));
        assert_eq!(table.col_count(), 2);
    }
}
