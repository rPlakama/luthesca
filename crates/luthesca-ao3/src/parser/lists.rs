//! Parsers for AO3 account lists and directories:
//! bookmarks (+ bookmark edit form), subscriptions, readings / Marked for Later,
//! tag search, and media/fandom indexes.

use scraper::{ElementRef, Html, Selector};
use serde::{Deserialize, Serialize};

use crate::consts;
use crate::parser::html::{collapse_text, extract_digits_after, parse_number};
use crate::parser::parse::percent_decode;
use crate::parser::search::{LiveWork, parse_total_from_heading, parse_work_element};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveBookmark {
    pub bookmark_id: Option<i64>,
    pub work: Option<LiveWork>,
    pub fallback_title: Option<String>,
    pub fallback_href: Option<String>,
    pub bookmarked_at: String,
    pub tags: Vec<String>,
    pub notes_html: Option<String>,
    pub is_private: bool,
    pub is_rec: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveBookmarksPage {
    pub total: usize,
    pub total_pages: i64,
    pub items: Vec<LiveBookmark>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BookmarkEditFields {
    pub notes: String,
    pub tags: String,
    pub collections: String,
    pub private: bool,
    pub rec: bool,
    pub bookmarkable_title: String,
    pub work_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveSubscription {
    pub subscription_id: Option<i64>,
    pub kind: String,
    pub target_id: String,
    pub title: String,
    pub href: Option<String>,
    pub authors: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveSubscriptionsPage {
    pub items: Vec<LiveSubscription>,
    pub total_pages: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveReadingItem {
    pub work: Option<LiveWork>,
    pub viewed_info: String,
    pub marked_for_later: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveReadingsPage {
    pub total_pages: i64,
    pub items: Vec<LiveReadingItem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveTagHit {
    pub kind: String,
    pub name: String,
    pub canonical: bool,
    pub count: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveTagSearchResults {
    pub total: usize,
    pub total_pages: i64,
    pub hits: Vec<LiveTagHit>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveFandom {
    pub name: String,
    pub count: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveMedium {
    pub name: String,
    pub slug: String,
    pub fandoms: Vec<LiveFandom>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveMediumFandoms {
    pub title: String,
    pub groups: Vec<(String, Vec<LiveFandom>)>,
}

pub fn parse_bookmarks(html: &str) -> Option<LiveBookmarksPage> {
    if !html.contains("bookmark index") && !html.contains("Bookmarks") {
        return None;
    }
    let doc = Html::parse_document(html);
    let total_pages = parse_max_page(&doc);
    let Ok(li_sel) = Selector::parse("ol.bookmark.index.group > li.bookmark.blurb.group") else {
        return Some(LiveBookmarksPage::default());
    };
    let Ok(user_sel) = Selector::parse("div.user.module.group") else {
        return Some(LiveBookmarksPage::default());
    };
    let Ok(dt_sel) = Selector::parse("p.datetime") else {
        return Some(LiveBookmarksPage::default());
    };
    let Ok(tag_sel) = Selector::parse("ul.meta.tags a.tag") else {
        return Some(LiveBookmarksPage::default());
    };
    let Ok(notes_sel) = Selector::parse("blockquote.userstuff.notes") else {
        return Some(LiveBookmarksPage::default());
    };
    let Ok(private_sel) = Selector::parse("p.status span.private") else {
        return Some(LiveBookmarksPage::default());
    };
    let Ok(rec_sel) = Selector::parse("p.status span.rec") else {
        return Some(LiveBookmarksPage::default());
    };
    let Ok(heading_link_sel) = Selector::parse("h4.heading a") else {
        return Some(LiveBookmarksPage::default());
    };
    let Ok(deleted_sel) = Selector::parse("p.message") else {
        return Some(LiveBookmarksPage::default());
    };

    let mut items = Vec::new();
    for li in doc.select(&li_sel) {
        let bookmark_id = li
            .value()
            .attr("id")
            .and_then(|id| id.strip_prefix("bookmark_"))
            .and_then(|digits| digits.parse::<i64>().ok());
        let work = parse_work_element(&li).ok();
        let (fallback_title, fallback_href) = if work.is_some() {
            (None, None)
        } else if let Some(link) = li.select(&heading_link_sel).next() {
            (
                Some(collapse_text(&link)),
                link.value().attr("href").map(str::to_string),
            )
        } else {
            let msg = li
                .select(&deleted_sel)
                .next()
                .map(|node| collapse_text(&node))
                .filter(|t| !t.is_empty())
                .unwrap_or_else(|| "Deleted or unavailable bookmark".to_string());
            (Some(msg), None)
        };

        let user_mod = li.select(&user_sel).next();
        let bookmarked_at = user_mod
            .as_ref()
            .and_then(|m| m.select(&dt_sel).next())
            .map(|node| collapse_text(&node))
            .unwrap_or_default();
        let tags = user_mod
            .as_ref()
            .map(|m| {
                m.select(&tag_sel)
                    .map(|node| collapse_text(&node))
                    .filter(|t| !t.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        let notes_html = user_mod
            .as_ref()
            .and_then(|m| m.select(&notes_sel).next())
            .map(|node| node.inner_html().trim().to_string())
            .filter(|h| !h.is_empty());
        let is_private = li.select(&private_sel).next().is_some();
        let is_rec = li.select(&rec_sel).next().is_some();

        items.push(LiveBookmark {
            bookmark_id,
            work,
            fallback_title,
            fallback_href,
            bookmarked_at,
            tags,
            notes_html,
            is_private,
            is_rec,
        });
    }

    let total = Selector::parse("h2.heading")
        .ok()
        .and_then(|sel| doc.select(&sel).next())
        .and_then(|node| parse_total_from_heading(&collapse_text(&node)))
        .map(|v| v as usize)
        .unwrap_or(items.len());

    Some(LiveBookmarksPage {
        total,
        total_pages,
        items,
    })
}

pub fn parse_bookmark_editor(html: &str) -> Option<BookmarkEditFields> {
    let doc = Html::parse_document(html);
    let form_sel = Selector::parse("form[action^='/bookmarks/']").ok()?;
    let form = doc.select(&form_sel).next()?;
    let heading_link = Selector::parse("h2.heading a[href]").ok()?;
    let (bookmarkable_title, work_id) = doc
        .select(&heading_link)
        .next()
        .map(|link| {
            let href = link.value().attr("href").unwrap_or_default();
            let work_id = href
                .split('/')
                .skip_while(|seg| *seg != "works")
                .nth(1)
                .map(str::to_string);
            (collapse_text(&link), work_id)
        })
        .unwrap_or_default();
    let textarea = |name: &str| -> String {
        Selector::parse(&format!("textarea[name='{name}']"))
            .ok()
            .and_then(|sel| form.select(&sel).next())
            .map(|node| node.text().collect::<String>())
            .unwrap_or_default()
    };
    let input = |name: &str| -> String {
        Selector::parse(&format!("input[name='{name}']"))
            .ok()
            .and_then(|sel| form.select(&sel).next())
            .and_then(|node| node.value().attr("value"))
            .unwrap_or_default()
            .to_string()
    };
    let checked = |name: &str| -> bool {
        Selector::parse(&format!("input[type='checkbox'][name='{name}'][checked]"))
            .ok()
            .is_some_and(|sel| form.select(&sel).next().is_some())
    };
    Some(BookmarkEditFields {
        notes: textarea("bookmark[bookmarker_notes]"),
        tags: input("bookmark[tag_string]"),
        collections: input("bookmark[collection_names]"),
        private: checked("bookmark[private]"),
        rec: checked("bookmark[rec]"),
        bookmarkable_title,
        work_id,
    })
}

pub fn validate_bookmark_fields(fields: &BookmarkEditFields) -> Vec<String> {
    let mut errors = Vec::new();
    if fields.notes.chars().count() > consts::BOOKMARK_NOTES_MAX {
        errors.push(format!(
            "Bookmark notes must be at most {} characters.",
            consts::BOOKMARK_NOTES_MAX
        ));
    }
    for tag in fields
        .tags
        .split(',')
        .map(str::trim)
        .filter(|t| !t.is_empty())
    {
        if tag.chars().count() > consts::TAG_MAX_CHARS {
            errors.push(format!(
                "Each bookmark tag must be at most {} characters.",
                consts::TAG_MAX_CHARS
            ));
            break;
        }
    }
    errors
}

pub fn parse_subscriptions(html: &str) -> Option<LiveSubscriptionsPage> {
    if !html.contains("subscription index") && !html.contains("My Subscriptions") {
        return None;
    }
    let doc = Html::parse_document(html);
    let total_pages = parse_max_page(&doc);
    let Ok(dl_sel) = Selector::parse("dl.subscription.index.group") else {
        return Some(LiveSubscriptionsPage::default());
    };
    let Some(dl) = doc.select(&dl_sel).next() else {
        return Some(LiveSubscriptionsPage {
            items: Vec::new(),
            total_pages,
        });
    };

    let mut items = Vec::new();
    let mut pending: Option<LiveSubscription> = None;
    for child in dl.children() {
        let Some(el) = ElementRef::wrap(child) else {
            continue;
        };
        match el.value().name() {
            "dt" => {
                if let Some(prev) = pending.take() {
                    items.push(prev);
                }
                pending = parse_subscription_dt(&el);
            }
            "dd" => {
                if let Some(mut sub) = pending.take() {
                    sub.subscription_id = parse_subscription_dd_id(&el);
                    items.push(sub);
                }
            }
            _ => {}
        }
    }
    if let Some(last) = pending {
        items.push(last);
    }
    Some(LiveSubscriptionsPage { items, total_pages })
}

pub fn parse_readings(html: &str) -> Option<LiveReadingsPage> {
    if !html.contains("reading work index")
        && !html.contains("Marked for Later")
        && !html.contains("History")
    {
        return None;
    }
    let doc = Html::parse_document(html);
    let total_pages = parse_max_page(&doc);
    let Ok(li_sel) = Selector::parse("ol.reading.work.index.group > li.reading.work.blurb.group")
    else {
        return Some(LiveReadingsPage::default());
    };
    let Ok(viewed_sel) = Selector::parse("div.user.module.group h4.viewed.heading") else {
        return Some(LiveReadingsPage::default());
    };

    let mut items = Vec::new();
    for li in doc.select(&li_sel) {
        let work = parse_work_element(&li).ok();
        let viewed_info = li
            .select(&viewed_sel)
            .next()
            .map(|node| collapse_text(&node))
            .unwrap_or_default();
        let marked_for_later = viewed_info.contains("Marked for Later");
        if work.is_some() || !viewed_info.is_empty() {
            items.push(LiveReadingItem {
                work,
                viewed_info,
                marked_for_later,
            });
        }
    }
    Some(LiveReadingsPage { total_pages, items })
}

pub fn parse_tag_search(html: &str) -> LiveTagSearchResults {
    let doc = Html::parse_document(html);
    let total_pages = parse_max_page(&doc);
    let Ok(li_sel) = Selector::parse("ol.tag.index.group > li") else {
        return LiveTagSearchResults::default();
    };
    let Ok(tag_sel) = Selector::parse("a.tag") else {
        return LiveTagSearchResults::default();
    };
    let Ok(canon_sel) = Selector::parse("span.canonical") else {
        return LiveTagSearchResults::default();
    };

    let mut hits = Vec::new();
    for li in doc.select(&li_sel) {
        let Some(link) = li.select(&tag_sel).next() else {
            continue;
        };
        let name = collapse_text(&link);
        if name.is_empty() {
            continue;
        }
        let canonical = li.select(&canon_sel).next().is_some();
        let full = collapse_text(&li);
        let kind = full
            .split_once(':')
            .map(|(prefix, _)| prefix.trim().to_string())
            .filter(|p| !p.is_empty() && p.len() <= 32)
            .unwrap_or_else(|| "Tag".to_string());
        let count = trailing_paren_number(&full).unwrap_or(0);
        hits.push(LiveTagHit {
            kind,
            name,
            canonical,
            count,
        });
    }

    let total = Selector::parse("h3.heading")
        .ok()
        .and_then(|sel| {
            doc.select(&sel)
                .map(|node| collapse_text(&node))
                .find(|h| h.contains("Found"))
        })
        .and_then(|h| parse_number(&h.replace("Found", "")))
        .map(|v| v as usize)
        .unwrap_or(hits.len());

    LiveTagSearchResults {
        total,
        total_pages,
        hits,
    }
}

pub fn parse_media_index(html: &str) -> Vec<LiveMedium> {
    let doc = Html::parse_document(html);
    let Ok(med_sel) = Selector::parse("ul.media.fandom.index.group > li.medium.listbox.group")
    else {
        return Vec::new();
    };
    let Ok(heading_sel) = Selector::parse("h3.heading a") else {
        return Vec::new();
    };
    let Ok(item_sel) = Selector::parse("ol.index.group > li") else {
        return Vec::new();
    };
    let Ok(tag_sel) = Selector::parse("a.tag") else {
        return Vec::new();
    };

    let mut media = Vec::new();
    for li in doc.select(&med_sel) {
        let Some(heading_link) = li.select(&heading_sel).next() else {
            continue;
        };
        let name = collapse_text(&heading_link);
        let href = heading_link.value().attr("href").unwrap_or_default();
        let slug = extract_media_slug(href).unwrap_or_else(|| name.clone());
        let fandoms = parse_fandom_items(&li, &item_sel, &tag_sel);
        if !name.is_empty() {
            media.push(LiveMedium {
                name,
                slug,
                fandoms,
            });
        }
    }
    media
}

pub fn parse_medium_fandoms(html: &str) -> LiveMediumFandoms {
    let doc = Html::parse_document(html);
    let title = Selector::parse("h2.heading")
        .ok()
        .and_then(|sel| doc.select(&sel).next())
        .map(|node| {
            let full = collapse_text(&node);
            full.rsplit_once('>')
                .map_or(full.as_str(), |(_, tail)| tail)
                .trim()
                .to_string()
        })
        .unwrap_or_default();

    let Ok(letter_sel) =
        Selector::parse("ol.alphabet.fandom.index.group > li.letter.listbox.group")
    else {
        return LiveMediumFandoms {
            title,
            groups: Vec::new(),
        };
    };
    let Ok(heading_sel) = Selector::parse("h3.heading") else {
        return LiveMediumFandoms {
            title,
            groups: Vec::new(),
        };
    };
    let Ok(item_sel) = Selector::parse("ul.tags.index.group > li") else {
        return LiveMediumFandoms {
            title,
            groups: Vec::new(),
        };
    };
    let Ok(tag_sel) = Selector::parse("a.tag") else {
        return LiveMediumFandoms {
            title,
            groups: Vec::new(),
        };
    };

    let mut groups = Vec::new();
    for li in doc.select(&letter_sel) {
        let letter = li
            .value()
            .attr("id")
            .and_then(|id| id.strip_prefix("letter-"))
            .map(str::to_string)
            .or_else(|| {
                li.select(&heading_sel).next().and_then(|node| {
                    collapse_text(&node)
                        .split_whitespace()
                        .next()
                        .map(str::to_string)
                })
            })
            .unwrap_or_else(|| "#".to_string());
        let fandoms = parse_fandom_items(&li, &item_sel, &tag_sel);
        if !fandoms.is_empty() {
            groups.push((letter, fandoms));
        }
    }

    LiveMediumFandoms { title, groups }
}

fn parse_subscription_dt(dt: &ElementRef<'_>) -> Option<LiveSubscription> {
    let link_sel = Selector::parse("a[href]").ok()?;
    let author_sel = Selector::parse("a[rel=author]").ok()?;
    let authors: Vec<String> = dt
        .select(&author_sel)
        .map(|node| collapse_text(&node))
        .filter(|name| !name.is_empty())
        .collect();

    if let Some(link) = dt.select(&link_sel).next() {
        let href = link.value().attr("href").unwrap_or_default().to_string();
        let title = collapse_text(&link);
        let (kind, target_id) = classify_subscription_href(&href);
        if title.is_empty() && target_id.is_empty() {
            return None;
        }
        return Some(LiveSubscription {
            subscription_id: None,
            kind,
            target_id,
            title,
            href: Some(href),
            authors,
        });
    }

    let raw = collapse_text(dt);
    if raw.is_empty() {
        return None;
    }
    let kind = if raw.contains("(Work)") {
        "Work"
    } else if raw.contains("(Series)") {
        "Series"
    } else {
        "Other"
    };
    Some(LiveSubscription {
        subscription_id: None,
        kind: kind.to_string(),
        target_id: String::new(),
        title: raw,
        href: None,
        authors,
    })
}

fn classify_subscription_href(href: &str) -> (String, String) {
    let clean = href.split(['?', '#']).next().unwrap_or(href);
    if clean.starts_with("/works/")
        && let Some(id) = extract_digits_after(clean, "/works/")
    {
        return ("Work".to_string(), id.to_string());
    }
    if clean.starts_with("/series/")
        && let Some(id) = extract_digits_after(clean, "/series/")
    {
        return ("Series".to_string(), id.to_string());
    }
    if let Some(rest) = clean.strip_prefix("/users/") {
        let seg = rest.split('/').next().unwrap_or_default();
        if !seg.is_empty() {
            let decoded = percent_decode(seg).unwrap_or_else(|| seg.to_string());
            return ("User".to_string(), decoded);
        }
    }
    ("Other".to_string(), clean.to_string())
}

fn parse_subscription_dd_id(dd: &ElementRef<'_>) -> Option<i64> {
    let form_sel = Selector::parse("form[action]").ok()?;
    let action = dd.select(&form_sel).next()?.value().attr("action")?;
    extract_digits_after(action, "/subscriptions/")?
        .parse()
        .ok()
}

fn parse_fandom_items(
    container: &ElementRef<'_>,
    item_sel: &Selector,
    tag_sel: &Selector,
) -> Vec<LiveFandom> {
    container
        .select(item_sel)
        .filter_map(|item| {
            let link = item.select(tag_sel).next()?;
            let name = collapse_text(&link);
            if name.is_empty() {
                return None;
            }
            let count = trailing_paren_number(&collapse_text(&item));
            Some(LiveFandom { name, count })
        })
        .collect()
}

fn extract_media_slug(href: &str) -> Option<String> {
    let rest = href.strip_prefix("/media/")?;
    let seg = rest.split('/').next()?;
    if seg.is_empty() {
        return None;
    }
    Some(percent_decode(seg).unwrap_or_else(|| seg.to_string()))
}

fn trailing_paren_number(text: &str) -> Option<u64> {
    let open = text.rfind('(')?;
    let close = text[open..].find(')')?;
    parse_number(&text[open + 1..open + close])
}

pub(crate) fn parse_max_page(doc: &Html) -> i64 {
    let Ok(sel) = Selector::parse("ol.pagination a, ol.pagination span.current") else {
        return 1;
    };
    doc.select(&sel)
        .filter_map(|node| collapse_text(&node).parse::<i64>().ok())
        .max()
        .unwrap_or(1)
        .max(1)
}
