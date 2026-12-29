/// Expands screenshot filename templates supporting `%Y`, `%y`, `%m`, `%d`, `%H`, `%M`,
/// `%S`, `%L` (ms), `%a` (app name), `%t` (window title), `%i` (increment), `%r` (random),
/// and `%%` (literal `%`). Illegal path characters are sanitized cleanly.
pub struct NamingInputs<'a> {
    pub year: i32,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
    pub millis: u32,
    pub app_name: &'a str,
    pub window_title: &'a str,
    pub increment: u64,
    pub random: &'a str,
}

const MAX_STEM_BYTES: usize = 180;

pub fn expand_template(template: &str, inputs: &NamingInputs<'_>) -> String {
    let mut raw = String::with_capacity(template.len() + 24);
    let mut chars = template.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '%' {
            raw.push(c);
            continue;
        }
        let Some(&next) = chars.peek() else {
            raw.push('%');
            continue;
        };
        match next {
            '%' => {
                chars.next();
                raw.push('%');
            }
            'Y' => {
                chars.next();
                raw.push_str(&format!("{:04}", inputs.year));
            }
            'y' => {
                chars.next();
                raw.push_str(&format!("{:02}", inputs.year.rem_euclid(100)));
            }
            'm' => {
                chars.next();
                raw.push_str(&format!("{:02}", inputs.month));
            }
            'd' => {
                chars.next();
                raw.push_str(&format!("{:02}", inputs.day));
            }
            'H' => {
                chars.next();
                raw.push_str(&format!("{:02}", inputs.hour));
            }
            'M' => {
                chars.next();
                raw.push_str(&format!("{:02}", inputs.minute));
            }
            'S' => {
                chars.next();
                raw.push_str(&format!("{:02}", inputs.second));
            }
            'L' => {
                chars.next();
                raw.push_str(&format!("{:03}", inputs.millis));
            }
            'a' => {
                chars.next();
                raw.push_str(&sanitize_token(inputs.app_name, 32));
            }
            't' => {
                chars.next();
                raw.push_str(&sanitize_token(inputs.window_title, 48));
            }
            'i' => {
                chars.next();
                raw.push_str(&inputs.increment.to_string());
            }
            'r' => {
                chars.next();
                raw.push_str(inputs.random);
            }
            _ => {
                raw.push('%');
            }
        }
    }

    let cleaned = sanitize_filename_stem(&raw);
    if cleaned.is_empty() {
        format!(
            "{:04}-{:02}-{:02}-{:02}{:02}{:02}-{:03}_shot",
            inputs.year,
            inputs.month,
            inputs.day,
            inputs.hour,
            inputs.minute,
            inputs.second,
            inputs.millis
        )
    } else {
        cleaned
    }
}

fn sanitize_token(raw: &str, max_chars: usize) -> String {
    let mut out = String::new();
    let mut last_sep = false;
    for ch in raw.trim().chars() {
        if out.chars().count() >= max_chars {
            break;
        }
        if is_illegal(ch) || ch.is_whitespace() {
            if !out.is_empty() && !last_sep {
                out.push('-');
                last_sep = true;
            }
        } else {
            out.push(ch);
            last_sep = false;
        }
    }
    out.trim_matches(['-', '_', '.']).to_string()
}

fn sanitize_filename_stem(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if is_illegal(ch) {
            out.push('_');
        } else {
            out.push(ch);
        }
    }
    let trimmed = out.trim().trim_matches('.');
    // Collapse dangling separators left by empty optional tokens like `_%a` or `___`.
    let mut collapsed = String::with_capacity(trimmed.len());
    let mut prev_sep: Option<char> = None;
    for ch in trimmed.chars() {
        if matches!(ch, '_' | '-') {
            if prev_sep != Some(ch) {
                collapsed.push(ch);
                prev_sep = Some(ch);
            }
        } else {
            collapsed.push(ch);
            prev_sep = None;
        }
    }
    let collapsed = collapsed.trim_matches(['_', '-', ' ']).to_string();

    if collapsed.len() <= MAX_STEM_BYTES {
        return collapsed;
    }
    let mut end = MAX_STEM_BYTES;
    while end > 0 && !collapsed.is_char_boundary(end) {
        end -= 1;
    }
    collapsed[..end]
        .trim_end_matches(['_', '-', ' '])
        .to_string()
}

fn is_illegal(c: char) -> bool {
    matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expands_tokens_and_sanitizes_window_names() {
        let inputs = NamingInputs {
            year: 2026,
            month: 12,
            day: 15,
            hour: 14,
            minute: 5,
            second: 9,
            millis: 42,
            app_name: "org.mozilla.firefox",
            window_title: "Cap / GitHub: PR #1?",
            increment: 3,
            random: "a1b2c3",
        };
        let name = expand_template("%Y-%m-%d_%H%M%S_%a_%t_%i", &inputs);
        assert_eq!(
            name,
            "2026-12-15_140509_org.mozilla.firefox_Cap-GitHub-PR-#1_3"
        );

        // Empty optional app token collapses trailing separator cleanly.
        let bare = NamingInputs {
            app_name: "",
            ..inputs
        };
        assert_eq!(expand_template("%Y-%m-%d_%a", &bare), "2026-12-15");
    }
}
