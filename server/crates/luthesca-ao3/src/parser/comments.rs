//! Parser for AO3 rendered comment threads (`?show_comments=true`).

use std::sync::OnceLock;

use scraper::node::Node;
use scraper::{ElementRef, Html, Selector};
use serde::{Deserialize, Serialize};

use crate::error::{Ao3Error, Result};
use crate::parser::html::{collapse_whitespace, parse_selector as css};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Comment {
    pub seq: i64,
    pub comment_id: String,
    pub parent_id: Option<String>,
    pub depth: i64,
    pub author: Option<String>,
    pub author_login: Option<String>,
    pub posted_at: Option<String>,
    pub edited_at: Option<String>,
    pub body_html: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParsedComments {
    pub comments: Vec<Comment>,
    pub total: Option<u64>,
    pub has_more: bool,
}

pub fn parse_comments_page(html: &str) -> Result<ParsedComments> {
    let document = Html::parse_document(html);
    let selectors = selectors()?;
    if first_in_document(&document, &selectors.feedback).is_none() {
        return Err(Ao3Error::UpstreamChanged(
            "comment page marker missing (#feedback)".to_string(),
        ));
    }

    let placeholder = first_in_document(&document, &selectors.placeholder);
    let mut comments = Vec::new();
    if let Some(placeholder) = placeholder
        && let Some(thread) = placeholder
            .children()
            .filter_map(ElementRef::wrap)
            .find(|child| is_element(child, "ol") && child.value().classes().any(|c| c == "thread"))
    {
        let mut seq = 0;
        walk_thread(thread, None, 0, &mut comments, &mut seq, selectors);
    }

    let has_more = placeholder.is_some_and(|el| el.select(&selectors.pagination).next().is_some());
    Ok(ParsedComments {
        comments,
        total: parse_total(&document, selectors),
        has_more,
    })
}

fn walk_thread(
    thread: ElementRef<'_>,
    parent_id: Option<String>,
    depth: i64,
    out: &mut Vec<Comment>,
    seq: &mut i64,
    selectors: &Selectors,
) {
    let mut last: Option<(String, bool)> = None;
    for child in thread.children().filter_map(ElementRef::wrap) {
        if !is_element(&child, "li") {
            continue;
        }
        if child.value().classes().any(|class| class == "comment") {
            let Some(comment_id) = child
                .value()
                .attr("id")
                .and_then(|id| id.strip_prefix("comment_"))
                .map(str::to_string)
                .filter(|id| !id.is_empty())
            else {
                continue;
            };
            let parsed = parse_comment(
                child,
                &comment_id,
                parent_id.clone(),
                depth,
                *seq,
                selectors,
            );
            if let Some(comment) = parsed {
                *seq += 1;
                out.push(comment);
                last = Some((comment_id, true));
            } else {
                last = Some((comment_id, false));
            }
            continue;
        }
        let Some(nested) = child.select(&selectors.thread).next().or_else(|| {
            child
                .children()
                .filter_map(ElementRef::wrap)
                .find(|candidate| is_element(candidate, "ol"))
        }) else {
            continue;
        };
        let reply_parent = match &last {
            Some((id, true)) => Some(id.clone()),
            Some((_, false)) | None => parent_id.clone(),
        };
        walk_thread(nested, reply_parent, depth + 1, out, seq, selectors);
    }
}

fn parse_comment(
    li: ElementRef<'_>,
    comment_id: &str,
    parent_id: Option<String>,
    depth: i64,
    seq: i64,
    selectors: &Selectors,
) -> Option<Comment> {
    let body = li.select(&selectors.body).next()?;
    let byline = li.select(&selectors.byline).next();
    let (author, author_login) = byline.map_or((None, None), |b| commenter(b, selectors));
    let posted_at = byline
        .and_then(|b| b.select(&selectors.posted).next())
        .map(text_of)
        .filter(|text| !text.is_empty());
    let edited_at = li
        .select(&selectors.edited)
        .next()
        .map(text_of)
        .filter(|text| !text.is_empty());

    Some(Comment {
        seq,
        comment_id: comment_id.to_string(),
        parent_id,
        depth,
        author,
        author_login,
        posted_at,
        edited_at,
        body_html: body.inner_html(),
    })
}

fn commenter(byline: ElementRef<'_>, selectors: &Selectors) -> (Option<String>, Option<String>) {
    if let Some(link) = byline.select(&selectors.user_link).next() {
        let name = text_of(link);
        let login = link.value().attr("href").and_then(login_from_user_href);
        let author = (!name.is_empty()).then_some(name);
        return (author, login);
    }
    let plain = byline.children().find_map(|node| {
        if let Node::Text(text) = node.value() {
            let trimmed = text.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        } else {
            None
        }
    });
    (plain, None)
}

fn login_from_user_href(href: &str) -> Option<String> {
    let rest = href.trim().strip_prefix("/users/")?;
    let login = rest
        .split(['/', '?', '#'])
        .next()
        .unwrap_or_default()
        .trim();
    (!login.is_empty()).then(|| login.to_string())
}

fn parse_total(document: &Html, selectors: &Selectors) -> Option<u64> {
    let element = first_in_document(document, &selectors.comments_link)?;
    let text = text_of(element);
    let start = text.find('(')? + 1;
    let digits: String = text[start..]
        .chars()
        .take_while(|ch| ch.is_ascii_digit())
        .collect();
    digits.parse().ok()
}

fn text_of(element: ElementRef<'_>) -> String {
    collapse_whitespace(&element.text().collect::<Vec<_>>().join(" "))
}

fn is_element(element: &ElementRef<'_>, name: &str) -> bool {
    element.value().name() == name
}

fn first_in_document<'a>(document: &'a Html, selector: &Selector) -> Option<ElementRef<'a>> {
    document.select(selector).next()
}

struct Selectors {
    feedback: Selector,
    placeholder: Selector,
    thread: Selector,
    body: Selector,
    byline: Selector,
    user_link: Selector,
    posted: Selector,
    edited: Selector,
    comments_link: Selector,
    pagination: Selector,
}

fn selectors() -> Result<&'static Selectors> {
    static CACHE: OnceLock<std::result::Result<Selectors, String>> = OnceLock::new();
    let compiled = CACHE.get_or_init(|| build_selectors().map_err(|err| err.to_string()));
    compiled
        .as_ref()
        .map_err(|msg| Ao3Error::UpstreamChanged(msg.clone()))
}

fn build_selectors() -> Result<Selectors> {
    Ok(Selectors {
        feedback: css("#feedback")?,
        placeholder: css("#comments_placeholder")?,
        thread: css("ol.thread")?,
        body: css("blockquote.userstuff")?,
        byline: css("h4.byline")?,
        user_link: css(r#"h4.byline a[href^="/users/"]"#)?,
        posted: css("span.posted")?,
        edited: css("p.edited")?,
        comments_link: css("#show_comments_link, #show_comments_link_top")?,
        pagination: css("ol.pagination")?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_nested_comment_thread() {
        let html = r##"<div id="feedback">
          <li id="show_comments_link"><a href="#comments">Hide Comments (2)</a></li>
          <div id="comments_placeholder">
            <ol class="thread">
              <li class="comment" id="comment_10">
                <h4 class="byline"><a href="/users/alice">alice</a><span class="posted">01 Jan 2026</span></h4>
                <blockquote class="userstuff"><p>Loved it!</p></blockquote>
              </li>
              <li><ol class="thread">
                <li class="comment" id="comment_11">
                  <h4 class="byline">guest_reader</h4>
                  <blockquote class="userstuff"><p>Me too!</p></blockquote>
                </li>
              </ol></li>
            </ol>
          </div>
        </div>"##;
        let parsed = parse_comments_page(html).unwrap();
        assert_eq!(parsed.total, Some(2));
        assert_eq!(parsed.comments.len(), 2);
        assert_eq!(parsed.comments[0].comment_id, "10");
        assert_eq!(parsed.comments[0].author_login.as_deref(), Some("alice"));
        assert_eq!(parsed.comments[1].parent_id.as_deref(), Some("10"));
        assert_eq!(parsed.comments[1].depth, 1);
    }
}
