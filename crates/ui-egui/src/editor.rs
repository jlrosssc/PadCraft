//! The Markdown editor: styles the text as it is typed, so markers fade and structure shows.

use egui::text::{CCursor, CCursorRange, CharIndex, LayoutJob, TextFormat};
use egui::{Color32, FontFamily, FontId, Stroke};
use padcraft_core::markdown;

struct Style {
    ink: Color32,
    faint: Color32,
    accent: Color32,
}

fn format(size: f32, color: Color32) -> TextFormat {
    TextFormat {
        font_id: FontId::new(size, FontFamily::Proportional),
        color,
        ..TextFormat::default()
    }
}

/// Inline markers, longest first.
const MARKS: [(&str, &str); 6] = [("**", "**"), ("~~", "~~"), ("<u>", "</u>"), ("`", "`"), ("*", "*"), ("_", "_")];

fn inline(job: &mut LayoutJob, text: &str, base: &TextFormat, s: &Style) {
    let mut rest = text;
    let mut plain = 0;
    let mut at_word_start = true;
    while plain < rest.len() {
        let Some(tail) = rest.get(plain..) else { break };
        let found = MARKS.iter().find_map(|(open, close)| {
            // A lone underscore inside a word is part of the word.
            if *open == "_" && !at_word_start {
                return None;
            }
            let inner = tail.strip_prefix(open)?;
            let end = inner.find(close).filter(|&e| e > 0 && !inner.starts_with(' '))?;
            Some((*open, *close, end))
        });
        if let Some((open, close, end)) = found {
            job.append(rest.get(..plain).unwrap_or_default(), 0.0, base.clone());
            let marker = TextFormat {
                color: s.faint,
                ..base.clone()
            };
            let mut styled = base.clone();
            match open {
                // The bundled fonts have no bold face, so bold is drawn stronger and spaced.
                "**" => {
                    styled.color = s.accent;
                    styled.extra_letter_spacing = 0.4;
                }
                "~~" => styled.strikethrough = Stroke::new(1.0, base.color),
                "<u>" => styled.underline = Stroke::new(1.0, base.color),
                "`" => styled.font_id.family = FontFamily::Monospace,
                _ => styled.italics = true,
            }
            let inner_from = plain + open.len();
            job.append(open, 0.0, marker.clone());
            job.append(rest.get(inner_from..inner_from + end).unwrap_or_default(), 0.0, styled);
            job.append(close, 0.0, marker);
            rest = rest.get(inner_from + end + close.len()..).unwrap_or_default();
            plain = 0;
            at_word_start = false;
            continue;
        }
        let c = tail.chars().next().unwrap_or(' ');
        if c == '#' && at_word_start && tail.chars().nth(1).is_some_and(char::is_alphabetic) {
            let len = tail
                .char_indices()
                .skip(1)
                .find(|(_, c)| !(c.is_alphanumeric() || matches!(c, '-' | '_')))
                .map_or(tail.len(), |(i, _)| i);
            job.append(rest.get(..plain).unwrap_or_default(), 0.0, base.clone());
            job.append(
                tail.get(..len).unwrap_or_default(),
                0.0,
                TextFormat {
                    color: s.accent,
                    ..base.clone()
                },
            );
            rest = tail.get(len..).unwrap_or_default();
            plain = 0;
            at_word_start = false;
            continue;
        }
        at_word_start = c.is_whitespace() || c == '(';
        plain += c.len_utf8();
    }
    job.append(rest, 0.0, base.clone());
}

/// The whole text as styled runs. Every character of the input appears exactly once.
pub fn layout(text: &str, dark: bool) -> LayoutJob {
    let s = if dark {
        Style {
            ink: Color32::from_rgb(0xef, 0xe9, 0xdc),
            faint: Color32::from_rgb(0x8d, 0x88, 0x7a),
            accent: Color32::from_rgb(0xf0, 0xb4, 0x29),
        }
    } else {
        Style {
            ink: Color32::from_rgb(0x16, 0x14, 0x0f),
            faint: Color32::from_rgb(0x75, 0x70, 0x62),
            accent: Color32::from_rgb(0x80, 0x56, 0x00),
        }
    };
    let mut job = LayoutJob::default();
    let mut first_text_line = true;
    for line in text.split_inclusive('\n') {
        let (line, newline) = line.strip_suffix('\n').map_or((line, ""), |l| (l, "\n"));
        let trimmed = line.trim_start();
        let (prefix_len, mut size) = if let Some(p) = ["# ", "## ", "### "].iter().find(|p| trimmed.starts_with(**p)) {
            (
                p.len(),
                match p.len() {
                    2 => 26.0,
                    3 => 21.0,
                    _ => 17.5,
                },
            )
        } else if let Some(p) = ["- [ ] ", "- [x] ", "- [X] ", "- ", "* ", "> "].iter().find(|p| trimmed.starts_with(**p)) {
            (p.len(), 15.0)
        } else {
            (0, 15.0)
        };
        // Like a title, the first line is large even without a marker.
        if first_text_line && !trimmed.is_empty() {
            if prefix_len == 0 {
                size = 24.0;
            }
            first_text_line = false;
        }
        let prefix_end = line.len() - trimmed.len() + prefix_len;
        let (prefix, content) = line.split_at_checked(prefix_end).unwrap_or(("", line));
        let mut base = format(size, s.ink);
        let mut marker = format(size, if prefix.contains('#') { s.faint } else { s.accent });
        if prefix.contains('[') {
            marker.font_id.family = FontFamily::Monospace;
        }
        if prefix.contains("[x]") || prefix.contains("[X]") {
            base.color = s.faint;
            base.strikethrough = Stroke::new(1.0, s.faint);
        }
        job.append(prefix, 0.0, marker);
        inline(&mut job, content, &base, &s);
        job.append(newline, 0.0, base);
    }
    job
}

pub fn byte_of(text: &str, chars: usize) -> usize {
    text.char_indices().nth(chars).map_or(text.len(), |(i, _)| i)
}

pub fn chars_to(text: &str, byte: usize) -> usize {
    text.get(..byte).map_or_else(|| text.chars().count(), |t| t.chars().count())
}

pub fn cursor_range(from: usize, to: usize) -> CCursorRange {
    CCursorRange::two(CCursor::new(CharIndex(from)), CCursor::new(CharIndex(to)))
}

/// After Enter at the end of a list item: start the next item, or end the list on an empty one.
/// `cursor` is the character position just after the new line break; returns where it should go.
pub fn continue_list(text: &mut String, cursor: usize) -> Option<usize> {
    let at = byte_of(text, cursor);
    let before = text.get(..at)?.strip_suffix('\n')?;
    let start = before.rfind('\n').map_or(0, |i| i + 1);
    let next = markdown::continuation(before.get(start..)?)?;
    if next.is_empty() {
        text.replace_range(start..at, "");
        Some(chars_to(text, start))
    } else {
        text.insert_str(at, &next);
        Some(cursor + next.chars().count())
    }
}

/// The line number if character `index` falls on a checklist box.
pub fn checkbox_line(text: &str, index: usize) -> Option<usize> {
    let before = text.get(..byte_of(text, index))?;
    let line = before.matches('\n').count();
    let column = before.rsplit('\n').next()?.chars().count();
    let full = text.split('\n').nth(line)?;
    let indent = full.chars().take_while(|c| *c == ' ').count();
    let rest = full.trim_start();
    (["- [ ]", "- [x]", "- [X]"].iter().any(|p| rest.starts_with(p)) && column >= indent && column <= indent + 5).then_some(line)
}

#[cfg(test)]
mod tests {
    #[test]
    fn styling_never_changes_the_text() {
        let text = "Title\n# H **b** *i* ~~s~~ <u>u</u> `c` #tag a_b_c\n- [x] done é\n**open\n\n";
        assert_eq!(super::layout(text, false).text, text);
    }
}
