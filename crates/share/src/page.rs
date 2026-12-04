//! HTML for shared notes. Everything from a note is escaped; raw HTML in Markdown shows as text.

use pulldown_cmark::{CowStr, Event, Options, Parser, Tag, TagEnd, html};

const STYLE: &str = "
:root{color-scheme:light dark;--paper:#fffdf7;--ink:#16140f;--line:#c9c2ae;--accent:#8a5d00}
@media(prefers-color-scheme:dark){:root{--paper:#1c1b18;--ink:#efe9dc;--line:#4a473e;--accent:#f0b429}}
body{background:var(--paper);color:var(--ink);font:16px/1.55 system-ui,sans-serif;max-width:46rem;margin:0 auto;padding:1rem}
header{border-bottom:1px solid var(--line);margin-bottom:1rem;padding-bottom:.5rem;font-size:.85rem}
a{color:var(--accent)}img{max-width:100%}table{border-collapse:collapse}td,th{border:1px solid var(--line);padding:.25rem .5rem}
textarea{box-sizing:border-box;width:100%;min-height:60vh;font:15px/1.5 ui-monospace,monospace;background:transparent;color:inherit;border:1px solid var(--line);border-radius:8px;padding:.75rem}
button{font:inherit;padding:.4rem 1.2rem;margin-top:.5rem;border-radius:8px;border:1px solid var(--accent);background:var(--accent);color:var(--paper);cursor:pointer}
.msg{border:1px solid var(--accent);border-radius:8px;padding:.5rem .75rem}
pre{overflow-x:auto}
";

pub fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            '\r' => out.push_str("&#13;"),
            '\n' => out.push_str("&#10;"),
            c => out.push(c),
        }
    }
    out
}

pub fn document(title: &str, body: &str) -> String {
    format!(
        "<!doctype html><html lang=\"en\"><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>{}</title><style>{STYLE}</style><body>{body}</body></html>",
        escape(title)
    )
}

/// Note Markdown as HTML. Links keep only web and mail addresses; pictures load only from this
/// note's own attachments, so opening a page tells no third party anything.
pub fn markdown(text: &str, note_id: &str, token: &str) -> String {
    let prefix = format!("attachments/{note_id}/");
    let local = |url: &str| url.strip_prefix(&prefix).map(|name| format!("/s/{token}/a/{name}"));
    let mut dropped_image = false;
    let mut underline = text.replace("\r\n", "\n");
    // Underline is the one inline HTML tag the editor writes; mark it before HTML is escaped.
    underline = underline.replace("<u>", "\u{1}").replace("</u>", "\u{2}");
    let events =
        Parser::new_ext(&underline, Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS).filter_map(|event| match event {
            Event::Html(h) | Event::InlineHtml(h) => Some(Event::Text(h)),
            Event::Start(Tag::Link {
                link_type,
                dest_url,
                title,
                id,
            }) => {
                let url = dest_url.to_string();
                let lower = url.to_ascii_lowercase();
                let dest_url: CowStr = match local(&url) {
                    Some(u) => u.into(),
                    None if ["http://", "https://", "mailto:"].iter().any(|p| lower.starts_with(p)) => url.into(),
                    None => "#".into(),
                };
                Some(Event::Start(Tag::Link {
                    link_type,
                    dest_url,
                    title,
                    id,
                }))
            }
            Event::Start(Tag::Image {
                link_type,
                dest_url,
                title,
                id,
            }) => match local(&dest_url) {
                Some(u) => Some(Event::Start(Tag::Image {
                    link_type,
                    dest_url: u.into(),
                    title,
                    id,
                })),
                None => {
                    dropped_image = true;
                    None
                }
            },
            Event::End(TagEnd::Image) if dropped_image => {
                dropped_image = false;
                None
            }
            Event::SoftBreak => Some(Event::HardBreak),
            e => Some(e),
        });
    let mut out = String::new();
    html::push_html(&mut out, events);
    out.replace('\u{1}', "<u>").replace('\u{2}', "</u>")
}
