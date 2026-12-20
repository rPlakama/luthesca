//! Built-in API reference endpoint backed directly by `docs/api.md`.
//!
//! Embeds `docs/api.md` at compile time so the in-app `/api` page always stays
//! in sync with the repository documentation without runtime filesystem reads.

use std::collections::HashMap;
use std::sync::OnceLock;

use axum::Router;
use axum::extract::State;
use axum::http::Method;
use axum::response::Json;
use axum::routing::get;
use pulldown_cmark::{CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use serde::Serialize;
use serde_json::{Value, json};

use super::runtime::load_policy;
use super::scopes::{self, Requirement};
use crate::server::auth::Authenticated;
use crate::server::{ApiError, AppState};

const API_DOCS_MARKDOWN: &str =
    include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../../docs/api.md"));

/// One heading entry in the generated table of contents.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct TocEntry {
    pub id: String,
    pub level: u8,
    pub title: String,
}

#[derive(Debug)]
struct RenderedDocs {
    title: String,
    html: String,
    toc: Vec<TocEntry>,
}

static RENDERED: OnceLock<RenderedDocs> = OnceLock::new();

/// Mounts `GET /api/v1/api-docs`.
pub fn router() -> Router<AppState> {
    Router::new().route("/api/v1/api-docs", get(get_api_docs))
}

/// Scope requirement for `/api/v1/api-docs`: any active API key or session.
#[must_use]
pub fn classify(method: &Method) -> Requirement {
    if matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS) {
        Requirement::AnyKey
    } else {
        Requirement::Deny
    }
}

/// `GET /api/v1/api-docs`: rendered `docs/api.md`, TOC, raw markdown, live policy and scopes.
async fn get_api_docs(
    State(state): State<AppState>,
    Authenticated(_session): Authenticated,
) -> Result<Json<Value>, ApiError> {
    let rendered = RENDERED.get_or_init(|| render_markdown(API_DOCS_MARKDOWN));
    let policy = load_policy(&state).await?;
    Ok(Json(json!({
        "title": rendered.title,
        "version": env!("CARGO_PKG_VERSION"),
        "html": rendered.html,
        "markdown": API_DOCS_MARKDOWN,
        "toc": rendered.toc,
        "policy": policy,
        "scopes": scopes::ALL,
    })))
}

fn escape_html(input: &str, out: &mut String) {
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
}

fn slugify(text: &str) -> String {
    let mut slug = String::with_capacity(text.len());
    let mut prev_dash = false;
    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !slug.is_empty() {
            slug.push('-');
            prev_dash = true;
        }
    }
    while slug.ends_with('-') {
        slug.pop();
    }
    if slug.is_empty() {
        "section".to_owned()
    } else {
        slug
    }
}

fn heading_level_num(level: HeadingLevel) -> u8 {
    match level {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
        HeadingLevel::H5 => 5,
        HeadingLevel::H6 => 6,
    }
}

fn is_safe_href(url: &str) -> bool {
    url.starts_with('#') || url.starts_with("https://") || url.starts_with("http://")
}

#[derive(Default)]
struct HeadingCapture {
    level: u8,
    plain_text: String,
    inner_html: String,
}

fn render_markdown(source: &str) -> RenderedDocs {
    let mut options = Options::empty();
    options.insert(Options::ENABLE_TABLES);
    options.insert(Options::ENABLE_STRIKETHROUGH);

    let mut out = String::with_capacity(source.len() + source.len() / 2);
    let mut title = String::new();
    let mut toc = Vec::new();
    let mut slug_counts: HashMap<String, usize> = HashMap::new();
    let mut heading: Option<HeadingCapture> = None;
    let mut link_stack: Vec<bool> = Vec::new();
    let mut in_table_head = false;

    let push = |target: &mut String, h: &mut Option<HeadingCapture>, s: &str| {
        if let Some(cap) = h.as_mut() {
            cap.inner_html.push_str(s);
        } else {
            target.push_str(s);
        }
    };

    for event in Parser::new_ext(source, options) {
        match event {
            Event::Start(Tag::Heading { level, .. }) => {
                heading = Some(HeadingCapture {
                    level: heading_level_num(level),
                    plain_text: String::new(),
                    inner_html: String::new(),
                });
            }
            Event::End(TagEnd::Heading(_)) => {
                if let Some(cap) = heading.take() {
                    let clean_title = cap.plain_text.trim().to_owned();
                    if cap.level == 1 && title.is_empty() {
                        title.clone_from(&clean_title);
                        // Page header already renders the H1 title; omit duplicate H1 from body.
                        continue;
                    }
                    let base = slugify(&clean_title);
                    let count = slug_counts.entry(base.clone()).or_insert(0);
                    *count += 1;
                    let id = if *count == 1 {
                        base
                    } else {
                        format!("{base}-{}", *count)
                    };
                    if cap.level == 2 || cap.level == 3 {
                        toc.push(TocEntry {
                            id: id.clone(),
                            level: cap.level,
                            title: clean_title,
                        });
                    }
                    out.push_str("<h");
                    out.push_str(&cap.level.to_string());
                    out.push_str(" id=\"");
                    escape_html(&id, &mut out);
                    out.push_str("\">");
                    out.push_str(&cap.inner_html);
                    out.push_str("</h");
                    out.push_str(&cap.level.to_string());
                    out.push('>');
                }
            }
            Event::Start(Tag::Paragraph) => push(&mut out, &mut heading, "<p>"),
            Event::End(TagEnd::Paragraph) => push(&mut out, &mut heading, "</p>"),
            Event::Start(Tag::BlockQuote(_)) => push(&mut out, &mut heading, "<blockquote>"),
            Event::End(TagEnd::BlockQuote(_)) => push(&mut out, &mut heading, "</blockquote>"),
            Event::Start(Tag::CodeBlock(kind)) => {
                let lang = match kind {
                    CodeBlockKind::Fenced(info) => info
                        .split_whitespace()
                        .next()
                        .unwrap_or("")
                        .chars()
                        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
                        .collect::<String>(),
                    CodeBlockKind::Indented => String::new(),
                };
                out.push_str("<pre class=\"api-docs__pre\"");
                if !lang.is_empty() {
                    out.push_str(" data-lang=\"");
                    out.push_str(&lang);
                    out.push('"');
                }
                out.push_str("><code>");
            }
            Event::End(TagEnd::CodeBlock) => out.push_str("</code></pre>"),
            Event::Start(Tag::List(Some(start))) => {
                out.push_str("<ol start=\"");
                out.push_str(&start.to_string());
                out.push_str("\">");
            }
            Event::Start(Tag::List(None)) => out.push_str("<ul>"),
            Event::End(TagEnd::List(ordered)) => {
                out.push_str(if ordered { "</ol>" } else { "</ul>" });
            }
            Event::Start(Tag::Item) => out.push_str("<li>"),
            Event::End(TagEnd::Item) => out.push_str("</li>"),
            Event::Start(Tag::Table(_)) => {
                out.push_str("<div class=\"table-wrap\"><table class=\"data-table\">");
            }
            Event::End(TagEnd::Table) => out.push_str("</table></div>"),
            Event::Start(Tag::TableHead) => {
                in_table_head = true;
                out.push_str("<thead><tr>");
            }
            Event::End(TagEnd::TableHead) => {
                in_table_head = false;
                out.push_str("</tr></thead><tbody>");
            }
            Event::Start(Tag::TableRow) => out.push_str("<tr>"),
            Event::End(TagEnd::TableRow) => out.push_str("</tr>"),
            Event::Start(Tag::TableCell) => {
                out.push_str(if in_table_head {
                    "<th scope=\"col\">"
                } else {
                    "<td>"
                });
            }
            Event::End(TagEnd::TableCell) => {
                out.push_str(if in_table_head { "</th>" } else { "</td>" });
            }
            Event::Start(Tag::Emphasis) => push(&mut out, &mut heading, "<em>"),
            Event::End(TagEnd::Emphasis) => push(&mut out, &mut heading, "</em>"),
            Event::Start(Tag::Strong) => push(&mut out, &mut heading, "<strong>"),
            Event::End(TagEnd::Strong) => push(&mut out, &mut heading, "</strong>"),
            Event::Start(Tag::Strikethrough) => push(&mut out, &mut heading, "<del>"),
            Event::End(TagEnd::Strikethrough) => push(&mut out, &mut heading, "</del>"),
            Event::Start(Tag::Link { dest_url, .. }) => {
                let url = dest_url.as_ref();
                if is_safe_href(url) {
                    link_stack.push(true);
                    let mut tag = String::from("<a href=\"");
                    escape_html(url, &mut tag);
                    tag.push('"');
                    if url.starts_with("http://") || url.starts_with("https://") {
                        tag.push_str(" target=\"_blank\" rel=\"noopener noreferrer\"");
                    }
                    tag.push('>');
                    push(&mut out, &mut heading, &tag);
                } else {
                    // Relative repository paths (e.g. ../server/crates/...) are not web routes.
                    link_stack.push(false);
                }
            }
            Event::End(TagEnd::Link) => {
                if link_stack.pop().unwrap_or(false) {
                    push(&mut out, &mut heading, "</a>");
                }
            }
            Event::Code(code) => {
                if let Some(cap) = heading.as_mut() {
                    cap.plain_text.push_str(code.as_ref());
                    cap.inner_html.push_str("<code>");
                    escape_html(code.as_ref(), &mut cap.inner_html);
                    cap.inner_html.push_str("</code>");
                } else {
                    out.push_str("<code>");
                    escape_html(code.as_ref(), &mut out);
                    out.push_str("</code>");
                }
            }
            Event::Text(text) => {
                if let Some(cap) = heading.as_mut() {
                    cap.plain_text.push_str(text.as_ref());
                    escape_html(text.as_ref(), &mut cap.inner_html);
                } else {
                    escape_html(text.as_ref(), &mut out);
                }
            }
            Event::SoftBreak => {
                if let Some(cap) = heading.as_mut() {
                    cap.plain_text.push(' ');
                    cap.inner_html.push(' ');
                } else {
                    out.push('\n');
                }
            }
            Event::HardBreak => push(&mut out, &mut heading, "<br>"),
            Event::Rule => out.push_str("<hr>"),
            Event::Html(raw) | Event::InlineHtml(raw) => {
                // Escape any raw HTML so the embedded renderer stays strictly safe.
                if let Some(cap) = heading.as_mut() {
                    escape_html(raw.as_ref(), &mut cap.inner_html);
                } else {
                    escape_html(raw.as_ref(), &mut out);
                }
            }
            _ => {}
        }
    }

    // Close any open tbody if tables were emitted.
    let html = out.replace("</table></div>", "</tbody></table></div>");
    let title = if title.is_empty() {
        "API access and capabilities".to_owned()
    } else {
        title
    };
    RenderedDocs { title, html, toc }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_embedded_docs_with_toc_tables_and_no_broken_relative_links() {
        let rendered = render_markdown(API_DOCS_MARKDOWN);
        assert_eq!(rendered.title, "API access and capabilities");
        assert!(
            rendered
                .toc
                .iter()
                .any(|entry| entry.id == "endpoint-reference" && entry.level == 2),
            "expected endpoint-reference in TOC: {:?}",
            rendered.toc
        );
        assert!(
            rendered
                .html
                .contains("<div class=\"table-wrap\"><table class=\"data-table\">")
        );
        assert!(rendered.html.contains("</tbody></table></div>"));
        assert!(
            !rendered.html.contains("href=\"../"),
            "relative repo links should be stripped to avoid 404s"
        );
        assert!(
            rendered
                .html
                .contains("<pre class=\"api-docs__pre\" data-lang=\"sh\">")
        );
    }

    #[test]
    fn escapes_raw_html_and_deduplicates_heading_ids() {
        let md = "# Title\n\n## Repeat\n\n<script>alert(1)</script>\n\n## Repeat\n";
        let rendered = render_markdown(md);
        assert_eq!(rendered.title, "Title");
        assert_eq!(rendered.toc.len(), 2);
        assert_eq!(rendered.toc[0].id, "repeat");
        assert_eq!(rendered.toc[1].id, "repeat-2");
        assert!(!rendered.html.contains("<script>"));
        assert!(rendered.html.contains("&lt;script&gt;"));
    }
}
