//! The small amount of Markdown knowledge the library and the editor share.

/// Strips block and inline markers so a line reads as plain text.
pub fn plain_line(line: &str) -> String {
    let mut s = line.trim();
    s = s.trim_start_matches('#').trim_start();
    for p in ["- [ ] ", "- [x] ", "- [X] ", "- ", "* ", "> "] {
        if let Some(rest) = s.strip_prefix(p) {
            s = rest;
            break;
        }
    }
    s.replace("**", "")
        .replace("~~", "")
        .replace("<u>", "")
        .replace("</u>", "")
        .replace('`', "")
        .trim()
        .to_string()
}

fn lines(body: &str) -> impl Iterator<Item = String> + '_ {
    body.lines().map(plain_line).filter(|l| !l.is_empty())
}

pub fn title(body: &str) -> String {
    lines(body).next().map(|l| l.chars().take(80).collect()).unwrap_or_else(|| "New Note".into())
}

pub fn preview(body: &str) -> String {
    lines(body).nth(1).map(|l| l.chars().take(90).collect()).unwrap_or_default()
}

/// `#tags` in the text: a `#` at the start of a word followed by letters.
pub fn tags(body: &str) -> Vec<String> {
    let mut out: Vec<String> = body
        .split_whitespace()
        .filter_map(|w| w.strip_prefix('#'))
        .map(|w| w.trim_end_matches(|c: char| !c.is_alphanumeric()).to_lowercase())
        .filter(|w| w.starts_with(char::is_alphabetic) && w.chars().all(|c| c.is_alphanumeric() || c == '-' || c == '_'))
        .collect();
    out.sort();
    out.dedup();
    out
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineStyle {
    Body,
    Title,
    Heading,
    Subheading,
    Bullet,
    Numbered,
    Check,
}

fn strip_block(line: &str) -> &str {
    for p in ["### ", "## ", "# ", "- [ ] ", "- [x] ", "- [X] ", "- ", "* "] {
        if let Some(rest) = line.strip_prefix(p) {
            return rest;
        }
    }
    let digits = line.len() - line.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    match line.get(digits..).and_then(|r| r.strip_prefix(". ")) {
        Some(rest) if digits > 0 => rest,
        _ => line,
    }
}

/// The byte range of the whole lines touched by `start..end`.
fn line_span(text: &str, start: usize, end: usize) -> (usize, usize) {
    let from = text.get(..start).and_then(|t| t.rfind('\n')).map_or(0, |i| i + 1);
    let to = text.get(end..).and_then(|t| t.find('\n')).map_or(text.len(), |i| end + i);
    (from, to)
}

/// Restyles the lines under the selection (byte offsets). Returns the new end of those lines.
pub fn set_line_style(text: &mut String, start: usize, end: usize, style: LineStyle) -> usize {
    let (from, to) = line_span(text, start, end);
    let new: Vec<String> = text
        .get(from..to)
        .unwrap_or_default()
        .split('\n')
        .enumerate()
        .map(|(n, line)| {
            let bare = strip_block(line);
            let prefix = match style {
                LineStyle::Body => String::new(),
                LineStyle::Title => "# ".into(),
                LineStyle::Heading => "## ".into(),
                LineStyle::Subheading => "### ".into(),
                LineStyle::Bullet => "- ".into(),
                LineStyle::Numbered => format!("{}. ", n + 1),
                LineStyle::Check => "- [ ] ".into(),
            };
            format!("{prefix}{bare}")
        })
        .collect();
    let new = new.join("\n");
    text.replace_range(from..to, &new);
    from + new.len()
}

/// Puts `open`/`close` around the selection, or removes them if they are already there.
pub fn toggle_wrap(text: &mut String, start: usize, end: usize, open: &str, close: &str) -> (usize, usize) {
    let inside = text.get(start..end).is_some();
    if !inside {
        return (start, end);
    }
    let before = text.get(..start).is_some_and(|t| t.ends_with(open));
    let after = text.get(end..).is_some_and(|t| t.starts_with(close));
    if before && after {
        text.replace_range(end..end + close.len(), "");
        text.replace_range(start - open.len()..start, "");
        (start - open.len(), end - open.len())
    } else {
        text.insert_str(end, close);
        text.insert_str(start, open);
        (start + open.len(), end + open.len())
    }
}

/// Ticks or unticks checklist line number `line` (from 0). Returns false if it is not one.
pub fn toggle_check(text: &mut String, line: usize) -> bool {
    let mut at = 0;
    for (n, l) in text.split('\n').enumerate() {
        if n == line {
            let indent = l.len() - l.trim_start().len();
            let mark = at + indent;
            let rest = l.trim_start();
            let new = if rest.starts_with("- [ ]") {
                "- [x]"
            } else if rest.starts_with("- [x]") || rest.starts_with("- [X]") {
                "- [ ]"
            } else {
                return false;
            };
            text.replace_range(mark..mark + 5, new);
            return true;
        }
        at += l.len() + 1;
    }
    false
}

/// What Enter should do at the end of a list line: the prefix for the next line, or `None`.
/// An empty item returns `Some("")`, meaning "end the list".
pub fn continuation(line: &str) -> Option<String> {
    let indent: String = line.chars().take_while(|c| *c == ' ').collect();
    let rest = line.trim_start();
    for (have, next) in [("- [ ] ", "- [ ] "), ("- [x] ", "- [ ] "), ("- [X] ", "- [ ] "), ("- ", "- "), ("* ", "* ")] {
        if let Some(item) = rest.strip_prefix(have) {
            return Some(if item.is_empty() { String::new() } else { format!("{indent}{next}") });
        }
    }
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    let item = rest.get(digits.len()..)?.strip_prefix(". ")?;
    let n: u32 = digits.parse().ok()?;
    Some(if item.is_empty() {
        String::new()
    } else {
        format!("{indent}{}. ", n.saturating_add(1))
    })
}
