//! Pure-Rust clipboard text format detection and lossless edit helpers
//! for `StickyNoteView` (table / key-value / checklist / code / plain text).

use crate::note_store::toggle_line_done;
use crate::table::{ParsedTable, visual_width_units};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DetectedFormatKind {
    Table,
    KeyValue,
    Checklist,
    Code,
    Text,
}

impl DetectedFormatKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Table => "表格",
            Self::KeyValue => "键值",
            Self::Checklist => "清单",
            Self::Code => "代码",
            Self::Text => "文本",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KvEntry {
    /// Original 0-based line index in raw text (`None` for JSON object entries).
    pub line_idx: Option<usize>,
    pub key: String,
    pub sep: String,
    pub raw_value: String,
    pub copy_value: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChecklistRow {
    Heading {
        line_idx: usize,
        text: String,
    },
    Item {
        line_idx: usize,
        prefix: String,
        text: String,
        checked: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedCode {
    pub language: Option<String>,
    pub clean_text: String,
    pub lines: Vec<String>,
}

#[derive(Debug, Clone)]
pub enum ParsedNote {
    Table(ParsedTable),
    KeyValue {
        is_json: bool,
        entries: Vec<KvEntry>,
        fence: Option<(usize, usize)>,
    },
    Checklist {
        rows: Vec<ChecklistRow>,
    },
    Code(ParsedCode),
    Text,
}

impl ParsedNote {
    pub fn kind(&self) -> DetectedFormatKind {
        match self {
            Self::Table(_) => DetectedFormatKind::Table,
            Self::KeyValue { .. } => DetectedFormatKind::KeyValue,
            Self::Checklist { .. } => DetectedFormatKind::Checklist,
            Self::Code(_) => DetectedFormatKind::Code,
            Self::Text => DetectedFormatKind::Text,
        }
    }

    pub fn is_structured(&self) -> bool {
        !matches!(self, Self::Text)
    }
}

/// Detects the richest structured representation for copied scratchpad text.
pub fn detect_note_format(raw: &str) -> ParsedNote {
    if raw.trim().is_empty() {
        return ParsedNote::Text;
    }

    if let Some((lang, start, end, inner)) = extract_outer_code_fence(raw) {
        if let Some(tbl) = ParsedTable::detect(&inner) {
            return ParsedNote::Table(tbl);
        }
        if let Some(entries) = parse_flat_json_kv(&inner) {
            return ParsedNote::KeyValue {
                is_json: true,
                entries,
                fence: Some((start, end)),
            };
        }
        let line_slice: Vec<(usize, &str)> = raw
            .lines()
            .enumerate()
            .skip(start + 1)
            .take(end.saturating_sub(start + 1))
            .collect();
        if let Some(entries) = parse_line_kv(&line_slice) {
            return ParsedNote::KeyValue {
                is_json: false,
                entries,
                fence: Some((start, end)),
            };
        }
        let lines = inner.lines().map(ToString::to_string).collect();
        return ParsedNote::Code(ParsedCode {
            language: lang,
            clean_text: inner,
            lines,
        });
    }

    if let Some(tbl) = ParsedTable::detect(raw) {
        return ParsedNote::Table(tbl);
    }

    if let Some(entries) = parse_flat_json_kv(raw) {
        return ParsedNote::KeyValue {
            is_json: true,
            entries,
            fence: None,
        };
    }

    let indexed_lines: Vec<(usize, &str)> = raw.lines().enumerate().collect();
    if let Some(entries) = parse_line_kv(&indexed_lines) {
        return ParsedNote::KeyValue {
            is_json: false,
            entries,
            fence: None,
        };
    }

    if let Some(rows) = parse_checklist(&indexed_lines) {
        return ParsedNote::Checklist { rows };
    }

    if let Some(code) = parse_shell_code(raw) {
        return ParsedNote::Code(code);
    }

    ParsedNote::Text
}

fn extract_outer_code_fence(raw: &str) -> Option<(Option<String>, usize, usize, String)> {
    let lines: Vec<&str> = raw.lines().collect();
    let first = lines.iter().position(|l| !l.trim().is_empty())?;
    let last = lines.iter().rposition(|l| !l.trim().is_empty())?;
    if last <= first {
        return None;
    }
    let open = lines[first].trim();
    let close = lines[last].trim();
    let fence_len = open.bytes().take_while(|&b| b == b'`').count();
    if fence_len < 3 {
        return None;
    }
    let after_fence = &open[fence_len..];
    let close_len = close.bytes().take_while(|&b| b == b'`').count();
    if close_len < fence_len || !close[close_len..].trim().is_empty() {
        return None;
    }
    // Reject multiple separate top-level fenced blocks with the same or longer fence length.
    if lines[first + 1..last].iter().any(|l| {
        let t = l.trim();
        let n = t.bytes().take_while(|&b| b == b'`').count();
        n >= fence_len && t[n..].trim().is_empty()
    }) {
        return None;
    }
    let lang = after_fence
        .split_whitespace()
        .next()
        .map(|s| s.to_ascii_lowercase())
        .filter(|s| !s.is_empty());
    let inner = lines[first + 1..last].join("\n");
    Some((lang, first, last, inner))
}

fn parse_flat_json_kv(raw: &str) -> Option<Vec<KvEntry>> {
    let trimmed = raw.trim();
    if !(trimmed.starts_with('{') && trimmed.ends_with('}')) {
        return None;
    }
    let val: serde_json::Value = serde_json::from_str(trimmed).ok()?;
    let map = val.as_object()?;
    if map.len() < 2 {
        return None;
    }
    let mut entries = Vec::with_capacity(map.len());
    for (k, v) in map {
        let raw_value = serde_json::to_string(v).ok()?;
        if raw_value.len() > 80 && !v.is_string() {
            return None;
        }
        let copy_value = match v {
            serde_json::Value::String(s) => s.clone(),
            serde_json::Value::Null => "null".to_string(),
            other => other.to_string(),
        };
        entries.push(KvEntry {
            line_idx: None,
            key: k.clone(),
            sep: ": ".to_string(),
            raw_value,
            copy_value,
        });
    }
    Some(entries)
}

fn parse_line_kv(lines: &[(usize, &str)]) -> Option<Vec<KvEntry>> {
    let mut entries = Vec::new();
    let mut non_comment = 0usize;

    for &(idx, line) in lines {
        let trimmed = line.trim();
        if trimmed.is_empty()
            || trimmed.starts_with('#')
            || trimmed.starts_with("//")
            || trimmed.starts_with(';')
        {
            continue;
        }
        non_comment += 1;
        if let Some(entry) = parse_single_kv_line(idx, trimmed) {
            entries.push(entry);
        }
    }

    if entries.len() >= 2 && entries.len() * 5 >= non_comment * 4 {
        Some(entries)
    } else {
        None
    }
}

fn parse_single_kv_line(line_idx: usize, trimmed: &str) -> Option<KvEntry> {
    if trimmed.starts_with("- ")
        || trimmed.starts_with("* ")
        || trimmed.starts_with("• ")
        || trimmed.starts_with("> ")
        || trimmed.starts_with("$ ")
    {
        return None;
    }

    let (key, sep, val_raw) = if let Some(pos) = trimmed.find('：') {
        let k = trimmed[..pos].trim();
        let v = trimmed[pos + '：'.len_utf8()..].trim();
        (k, "：".to_string(), v)
    } else if let Some(pos) = find_env_equals(trimmed) {
        let k = trimmed[..pos].trim();
        let v = trimmed[pos + 1..].trim();
        // Reject prose/code assignments where the left-hand key contains spaces.
        if k.chars().any(char::is_whitespace) {
            return None;
        }
        (k, "=".to_string(), v)
    } else {
        let pos = trimmed.find(": ")?;
        let k = trimmed[..pos].trim();
        let v = trimmed[pos + 2..].trim();
        (k, ": ".to_string(), v)
    };

    if !is_valid_kv_key(key) {
        return None;
    }
    let copy_value = unquote_matching(val_raw).to_string();
    Some(KvEntry {
        line_idx: Some(line_idx),
        key: key.to_string(),
        sep,
        raw_value: val_raw.to_string(),
        copy_value,
    })
}

fn find_env_equals(s: &str) -> Option<usize> {
    let bytes = s.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        if b != b'=' {
            continue;
        }
        let prev = i.checked_sub(1).map(|p| bytes[p]);
        let next = bytes.get(i + 1).copied();
        if matches!(prev, Some(b'=' | b'!' | b'<' | b'>' | b':')) || next == Some(b'=') {
            return None;
        }
        return Some(i);
    }
    None
}

fn is_valid_kv_key(key: &str) -> bool {
    if key.is_empty() || visual_width_units(key) > 28.0 {
        return false;
    }
    if key.contains([
        ':', '。', '！', '？', '；', '，', ',', '!', '?', ';', '"', '\'',
    ]) {
        return false;
    }
    if matches!(
        key.to_ascii_lowercase().as_str(),
        "http" | "https" | "ftp" | "file" | "ssh" | "ws" | "wss" | "tcp" | "udp"
    ) {
        return false;
    }
    if key
        .chars()
        .all(|c| c.is_ascii_digit() || matches!(c, '-' | '/' | '.'))
    {
        return false;
    }
    true
}

fn unquote_matching(s: &str) -> &str {
    let bytes = s.as_bytes();
    if bytes.len() >= 2
        && ((bytes[0] == b'"' && bytes[bytes.len() - 1] == b'"')
            || (bytes[0] == b'\'' && bytes[bytes.len() - 1] == b'\''))
    {
        &s[1..s.len() - 1]
    } else {
        s
    }
}

fn parse_checklist(lines: &[(usize, &str)]) -> Option<Vec<ChecklistRow>> {
    let mut rows = Vec::new();
    let mut non_empty = 0usize;
    let mut item_count = 0usize;

    for &(idx, line) in lines {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        non_empty += 1;
        if let Some((prefix, body, checked)) = split_checklist_prefix(trimmed) {
            item_count += 1;
            rows.push(ChecklistRow::Item {
                line_idx: idx,
                prefix: prefix.to_string(),
                text: body.to_string(),
                checked,
            });
        } else {
            rows.push(ChecklistRow::Heading {
                line_idx: idx,
                text: trimmed.to_string(),
            });
        }
    }

    if item_count >= 2 && item_count * 3 >= non_empty * 2 {
        Some(rows)
    } else {
        None
    }
}

fn split_checklist_prefix(trimmed: &str) -> Option<(&str, &str, bool)> {
    const CHECKBOXES: &[(&str, bool)] = &[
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

    if let Some(rest) = trimmed.strip_prefix("✓ ") {
        return Some(("✓ ", rest, true));
    }
    for &(marker, checked) in CHECKBOXES {
        if let Some(rest) = trimmed.strip_prefix(marker) {
            return Some((marker, rest, checked));
        }
    }
    if let Some(len) = numbered_prefix_len(trimmed) {
        return Some((&trimmed[..len], &trimmed[len..], false));
    }
    for bullet in ["- ", "* ", "• "] {
        if let Some(rest) = trimmed.strip_prefix(bullet) {
            return Some((bullet, rest, false));
        }
    }
    None
}

fn numbered_prefix_len(s: &str) -> Option<usize> {
    let digit_end = s
        .char_indices()
        .take_while(|(_, ch)| ch.is_ascii_digit())
        .map(|(i, ch)| i + ch.len_utf8())
        .last()?;
    let rest = &s[digit_end..];
    if rest.starts_with(". ") || rest.starts_with(") ") {
        Some(digit_end + 2)
    } else if rest.starts_with('、') {
        Some(digit_end + '、'.len_utf8())
    } else {
        None
    }
}

const CLI_PREFIXES: &[&str] = &[
    "sudo",
    "git",
    "docker",
    "docker-compose",
    "podman",
    "kubectl",
    "helm",
    "curl",
    "wget",
    "ssh",
    "scp",
    "rsync",
    "cargo",
    "npm",
    "npx",
    "pnpm",
    "yarn",
    "bun",
    "pip",
    "pip3",
    "uv",
    "python",
    "python3",
    "node",
    "pacman",
    "yay",
    "paru",
    "apt",
    "apt-get",
    "dnf",
    "brew",
    "systemctl",
    "journalctl",
    "hyprctl",
    "chmod",
    "chown",
    "mkdir",
    "tar",
    "unzip",
    "grep",
    "rg",
    "sed",
    "awk",
    "jq",
    "ffmpeg",
    "slate",
    "cd",
    "ls",
    "cp",
    "mv",
    "rm",
    "pkill",
    "export",
    "source",
];

fn parse_shell_code(raw: &str) -> Option<ParsedCode> {
    let non_comment: Vec<&str> = raw
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .collect();
    if non_comment.is_empty() {
        return None;
    }
    let cmd_count = non_comment
        .iter()
        .filter(|l| is_shell_command_line(l))
        .count();
    if cmd_count * 5 < non_comment.len() * 3 {
        return None;
    }
    let lines: Vec<String> = raw.lines().map(ToString::to_string).collect();
    Some(ParsedCode {
        language: Some("sh".to_string()),
        clean_text: raw.trim_matches('\n').to_string(),
        lines,
    })
}

fn is_shell_command_line(trimmed: &str) -> bool {
    if trimmed.starts_with("$ ") {
        return true;
    }
    let first = trimmed.split_whitespace().next().unwrap_or("");
    if CLI_PREFIXES.contains(&first) {
        return true;
    }
    // Avoid classifying prose like "go ahead" as shell unless paired with a Go subcommand.
    if first == "go" {
        return trimmed.split_whitespace().nth(1).is_some_and(|sub| {
            matches!(sub, "run" | "build" | "test" | "get" | "mod" | "install")
        });
    }
    false
}

/// Strips leading prompt (`$ `) when copying a single command line.
pub fn clean_code_line_for_copy(line: &str) -> &str {
    let trimmed = line.trim_start();
    trimmed.strip_prefix("$ ").unwrap_or(trimmed)
}

/// Updates a key-value entry in the underlying source text while preserving fences/separators.
pub fn update_kv_entry_in_text(
    raw: &str,
    entry: &KvEntry,
    is_json: bool,
    fence: Option<(usize, usize)>,
    new_value: &str,
) -> String {
    if is_json {
        let mut lines: Vec<String> = raw.lines().map(ToString::to_string).collect();
        let (inner_slice, prefix_lines, suffix_lines) = if let Some((start, end)) = fence {
            let inner = lines[start + 1..end].join("\n");
            let pre = lines[..=start].to_vec();
            let suf = lines[end..].to_vec();
            (inner, pre, suf)
        } else {
            (raw.to_string(), Vec::new(), Vec::new())
        };
        if let Ok(serde_json::Value::Object(mut map)) = serde_json::from_str(&inner_slice) {
            let replacement = match map.get(&entry.key) {
                Some(serde_json::Value::Bool(_)) => new_value
                    .trim()
                    .parse::<bool>()
                    .map(serde_json::Value::Bool)
                    .unwrap_or_else(|_| serde_json::Value::String(new_value.to_string())),
                Some(serde_json::Value::Number(_)) => new_value
                    .trim()
                    .parse::<serde_json::Number>()
                    .map(serde_json::Value::Number)
                    .unwrap_or_else(|_| serde_json::Value::String(new_value.to_string())),
                Some(serde_json::Value::Null) if new_value.trim() == "null" => {
                    serde_json::Value::Null
                }
                _ => serde_json::Value::String(new_value.to_string()),
            };
            map.insert(entry.key.clone(), replacement);
            if let Ok(pretty) = serde_json::to_string_pretty(&map) {
                if fence.is_some() {
                    lines = prefix_lines;
                    lines.push(pretty);
                    lines.extend(suffix_lines);
                    return lines.join("\n");
                }
                return pretty;
            }
        }
        return raw.to_string();
    }

    let Some(target_idx) = entry.line_idx else {
        return raw.to_string();
    };
    let mut lines: Vec<String> = raw.lines().map(ToString::to_string).collect();
    if let Some(line) = lines.get_mut(target_idx) {
        let trimmed_start = line.trim_start();
        let indent = &line[..line.len() - trimmed_start.len()];
        let was_dquoted = entry.raw_value.starts_with('"')
            && entry.raw_value.ends_with('"')
            && entry.raw_value.len() >= 2;
        let was_squoted = entry.raw_value.starts_with('\'')
            && entry.raw_value.ends_with('\'')
            && entry.raw_value.len() >= 2;
        let formatted_val =
            if was_dquoted && !(new_value.starts_with('"') && new_value.ends_with('"')) {
                format!("\"{new_value}\"")
            } else if was_squoted && !(new_value.starts_with('\'') && new_value.ends_with('\'')) {
                format!("'{new_value}'")
            } else {
                new_value.to_string()
            };
        *line = format!("{indent}{}{}{formatted_val}", entry.key, entry.sep);
    }
    lines.join("\n")
}

/// Toggles checked state of the checklist row at `line_idx` inside `raw`.
pub fn toggle_checklist_row_in_text(raw: &str, line_idx: usize) -> String {
    let mut lines: Vec<String> = raw.lines().map(ToString::to_string).collect();
    if let Some(line) = lines.get_mut(line_idx) {
        *line = toggle_line_done(line);
    }
    lines.join("\n")
}

/// Replaces only the body text of the checklist item at `line_idx`, keeping indent and marker.
pub fn update_checklist_item_in_text(raw: &str, line_idx: usize, new_text: &str) -> String {
    let mut lines: Vec<String> = raw.lines().map(ToString::to_string).collect();
    if let Some(line) = lines.get_mut(line_idx) {
        let trimmed = line.trim_start();
        let indent = &line[..line.len() - trimmed.len()];
        if let Some((prefix, _, _)) = split_checklist_prefix(trimmed) {
            *line = format!("{indent}{prefix}{new_text}");
        } else {
            *line = format!("{indent}{new_text}");
        }
    }
    lines.join("\n")
}

/// Appends a new checklist item matching the last item's style (numbered, checkbox, or bullet).
pub fn append_checklist_item(raw: &str, new_text: &str) -> (String, usize) {
    let next_prefix = raw
        .lines()
        .rev()
        .map(str::trim)
        .find_map(|trimmed| {
            let (prefix, _, _) = split_checklist_prefix(trimmed)?;
            if let Some(len) = numbered_prefix_len(prefix) {
                let digits = &prefix[..len];
                let num_str: String = digits.chars().take_while(|c| c.is_ascii_digit()).collect();
                let sep = &digits[num_str.len()..];
                let next_num = num_str.parse::<usize>().unwrap_or(1) + 1;
                return Some(format!("{next_num}{sep}"));
            }
            if prefix.starts_with("- [") {
                return Some("- [ ] ".to_string());
            }
            if prefix.starts_with("* [") {
                return Some("* [ ] ".to_string());
            }
            if prefix.starts_with('[') {
                return Some("[ ] ".to_string());
            }
            if prefix == "✓ " {
                return Some("- [ ] ".to_string());
            }
            Some(prefix.to_string())
        })
        .unwrap_or_else(|| "- [ ] ".to_string());

    let trimmed_end = raw.trim_end_matches('\n');
    let out = if trimmed_end.is_empty() {
        format!("{next_prefix}{new_text}")
    } else {
        format!("{trimmed_end}\n{next_prefix}{new_text}")
    };
    let line_idx = out.lines().count().saturating_sub(1);
    (out, line_idx)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_env_chinese_kv_and_unquotes_values() {
        let env = "API_HOST=https://api.example.com\nAPI_TOKEN=\"secret-123\"\nPORT=8080";
        match detect_note_format(env) {
            ParsedNote::KeyValue {
                is_json, entries, ..
            } => {
                assert!(!is_json);
                assert_eq!(entries.len(), 3);
                assert_eq!(entries[1].copy_value, "secret-123");
                let updated = update_kv_entry_in_text(env, &entries[1], false, None, "new-tok");
                assert!(updated.contains("API_TOKEN=\"new-tok\""));
            }
            other => panic!("expected KeyValue, got {:?}", other.kind()),
        }

        let cn = "账号：admin\n密码：hunter2\n地址：https://example.com";
        match detect_note_format(cn) {
            ParsedNote::KeyValue { entries, .. } => {
                assert_eq!(entries.len(), 3);
                assert_eq!(entries[2].copy_value, "https://example.com");
            }
            other => panic!("expected KeyValue, got {:?}", other.kind()),
        }

        let url_only = "https://example.com\nhttp://localhost:8080";
        assert_eq!(
            detect_note_format(url_only).kind(),
            DetectedFormatKind::Text
        );
    }

    #[test]
    fn detects_flat_json_and_fenced_json_and_updates_entry() {
        let fenced =
            "```json\n{\n  \"host\": \"localhost\",\n  \"port\": 5432,\n  \"tls\": false\n}\n```";
        match detect_note_format(fenced) {
            ParsedNote::KeyValue {
                is_json,
                entries,
                fence,
            } => {
                assert!(is_json);
                assert!(fence.is_some());
                let host = entries.iter().find(|e| e.key == "host").unwrap();
                assert_eq!(host.copy_value, "localhost");
                let updated = update_kv_entry_in_text(fenced, host, true, fence, "db.local");
                assert!(updated.starts_with("```json"));
                assert!(updated.contains("\"host\": \"db.local\""));
            }
            other => panic!("expected fenced JSON KeyValue, got {:?}", other.kind()),
        }
    }

    #[test]
    fn detects_checklist_toggles_updates_and_appends() {
        let list = "上线步骤\n- [ ] 跑测试\n- [x] 打标签";
        match detect_note_format(list) {
            ParsedNote::Checklist { rows } => {
                assert_eq!(rows.len(), 3);
                assert!(matches!(rows[0], ChecklistRow::Heading { .. }));
                let toggled = toggle_checklist_row_in_text(list, 1);
                assert!(toggled.contains("- [x] 跑测试"));
                let edited = update_checklist_item_in_text(&toggled, 1, "跑全部测试");
                assert!(edited.contains("- [x] 跑全部测试"));
                let (appended, idx) = append_checklist_item(&edited, "通知团队");
                assert_eq!(idx, 3);
                assert!(appended.ends_with("- [ ] 通知团队"));
            }
            other => panic!("expected Checklist, got {:?}", other.kind()),
        }

        let numbered = "1、打开终端\n2、执行构建";
        assert_eq!(
            detect_note_format(numbered).kind(),
            DetectedFormatKind::Checklist
        );
        let (next, _) = append_checklist_item(numbered, "安装重启");
        assert!(next.ends_with("3、安装重启"));
    }

    #[test]
    fn detects_fenced_and_unfenced_shell_code_and_ignores_prose() {
        let fenced = "```bash\n$ cargo test\n$ cargo build --release\n```";
        match detect_note_format(fenced) {
            ParsedNote::Code(code) => {
                assert_eq!(code.language.as_deref(), Some("bash"));
                assert_eq!(code.lines.len(), 2);
                assert_eq!(clean_code_line_for_copy(&code.lines[0]), "cargo test");
                assert!(!code.clean_text.contains("```"));
            }
            other => panic!("expected Code, got {:?}", other.kind()),
        }

        let unfenced = "docker compose up -d\nkubectl get pods";
        assert_eq!(
            detect_note_format(unfenced).kind(),
            DetectedFormatKind::Code
        );

        let prose = "今天需要把登录页的圆角调整一下，然后和设计师确认暗色主题的对比度。\n顺便把文档里的安装命令更新掉。";
        assert_eq!(detect_note_format(prose).kind(), DetectedFormatKind::Text);
    }
}
