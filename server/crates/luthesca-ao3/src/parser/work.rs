//! Parser for an AO3 work page (`/works/:id` and `/works/:id/chapters/:id`).

use std::collections::HashSet;
use std::sync::OnceLock;

use scraper::{ElementRef, Html, Selector};
use serde::{Deserialize, Serialize};

use crate::error::{Ao3Error, Result};
use crate::parser::html::{
    collapse_whitespace, extract_digits_after, parse_number, parse_selector as css,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkPage {
    pub ao3_id: String,
    pub title: String,
    pub authors: Vec<String>,
    pub summary: Option<String>,
    pub fandoms: Vec<String>,
    pub relationships: Vec<String>,
    pub characters: Vec<String>,
    pub additional_tags: Vec<String>,
    pub warnings: Vec<String>,
    pub categories: Vec<String>,
    pub rating: Option<String>,
    pub language: Option<String>,
    pub published_at: Option<String>,
    pub complete: Option<bool>,
    pub word_count: Option<u64>,
    pub kudos: Option<u64>,
    pub comment_count: Option<u64>,
    pub hits: Option<u64>,
    pub bookmarks: Option<u64>,
    pub chapter_count: usize,
    pub chapters: Vec<Chapter>,
    pub comment_form_present: bool,
    pub restricted: bool,
}

impl WorkPage {
    pub fn is_partial_chapters(&self) -> bool {
        self.chapter_count > 1 && self.chapters.len() < self.chapter_count
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Chapter {
    pub index: usize,
    pub title: Option<String>,
    pub ao3_id: Option<String>,
    pub summary_html: Option<String>,
    pub notes_before_html: Option<String>,
    pub body_html: String,
    pub notes_after_html: Option<String>,
}

/// Parses an AO3 work page HTML into a [`WorkPage`].
pub fn parse_work_page(html: &str) -> Result<WorkPage> {
    let document = Html::parse_document(html);
    let selectors = selectors()?;

    let title = extract_title(&document, selectors)?;
    let meta = first_in_document(&document, &selectors.meta);
    let chapters = extract_chapters(&document, selectors);
    let chapter_count = extract_chapter_count(&document, meta, selectors, &chapters);
    let comment_form_present = first_in_document(&document, &selectors.comment_form).is_some();
    let restricted = document.select(&selectors.restricted_img).any(|el| {
        el.value()
            .attr("alt")
            .is_some_and(|alt| alt.contains("Restricted"))
    });

    Ok(WorkPage {
        ao3_id: extract_ao3_id(&document, selectors),
        title,
        authors: extract_authors(&document, selectors),
        summary: extract_summary(&document, selectors),
        fandoms: tag_names(meta, &selectors.fandom_tags),
        relationships: tag_names(meta, &selectors.relationship_tags),
        characters: tag_names(meta, &selectors.character_tags),
        additional_tags: tag_names(meta, &selectors.freeform_tags),
        warnings: tag_names(meta, &selectors.warning_tags),
        categories: tag_names(meta, &selectors.category_tags),
        rating: tag_names(meta, &selectors.rating_tags).into_iter().next(),
        language: meta_value(meta, &selectors.language),
        published_at: meta_value(meta, &selectors.published)
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty()),
        complete: meta_value(meta, &selectors.status_label)
            .map(|label| label.to_ascii_lowercase().contains("completed")),
        word_count: meta_value(meta, &selectors.words).and_then(|v| parse_number(&v)),
        kudos: meta_value(meta, &selectors.kudos).and_then(|v| parse_number(&v)),
        comment_count: meta_value(meta, &selectors.comments).and_then(|v| parse_number(&v)),
        hits: meta_value(meta, &selectors.hits).and_then(|v| parse_number(&v)),
        bookmarks: meta_value(meta, &selectors.bookmarks).and_then(|v| parse_number(&v)),
        chapter_count,
        chapters,
        comment_form_present,
        restricted,
    })
}

struct Selectors {
    title: Selector,
    restricted_img: Selector,
    byline: Selector,
    byline_link: Selector,
    meta: Selector,
    work_preface: Selector,
    summary_block: Selector,
    rating_tags: Selector,
    warning_tags: Selector,
    category_tags: Selector,
    fandom_tags: Selector,
    relationship_tags: Selector,
    character_tags: Selector,
    freeform_tags: Selector,
    language: Selector,
    published: Selector,
    status_label: Selector,
    words: Selector,
    comments: Selector,
    kudos: Selector,
    hits: Selector,
    bookmarks: Selector,
    chapters_stat: Selector,
    chapters: Selector,
    chapter_id_units: Selector,
    chapter_units: Selector,
    nested_chapter: Selector,
    chapter_body: Selector,
    chapter_title: Selector,
    chapter_title_link: Selector,
    chapter_summary: Selector,
    chapter_notes: Selector,
    chapter_endnotes: Selector,
    chapter_index_options: Selector,
    landmark_heading: Selector,
    comment_form: Selector,
    work_paths: Selector,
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
        title: css("h2.title")?,
        restricted_img: css("h2.title img, div.preface img")?,
        byline: css("h3.byline")?,
        byline_link: css("a")?,
        meta: css("dl.meta")?,
        work_preface: css("div.preface")?,
        summary_block: css("div.summary blockquote")?,
        rating_tags: css("dd.rating.tags a.tag")?,
        warning_tags: css("dd.warning.tags a.tag")?,
        category_tags: css("dd.category.tags a.tag")?,
        fandom_tags: css("dd.fandom.tags a.tag")?,
        relationship_tags: css("dd.relationship.tags a.tag")?,
        character_tags: css("dd.character.tags a.tag")?,
        freeform_tags: css("dd.freeform.tags a.tag")?,
        language: css("dd.language")?,
        published: css("dd.published")?,
        status_label: css("dt.status")?,
        words: css("dd.words")?,
        comments: css("dd.comments")?,
        kudos: css("dd.kudos")?,
        hits: css("dd.hits")?,
        bookmarks: css("dd.bookmarks")?,
        chapters_stat: css("dd.chapters")?,
        chapters: css("#chapters")?,
        chapter_id_units: css(r#"#chapters div.chapter[id^="chapter-"]"#)?,
        chapter_units: css("#chapters > div.chapter")?,
        nested_chapter: css(r#"div.chapter[id^="chapter-"]"#)?,
        chapter_body: css("div.userstuff")?,
        chapter_title: css("h3.title")?,
        chapter_title_link: css("a")?,
        chapter_summary: css("div#summary blockquote, div.summary.module blockquote")?,
        chapter_notes: css("div#notes blockquote, div.notes.module:not(.end) blockquote")?,
        chapter_endnotes: css("div.end.notes blockquote")?,
        chapter_index_options: css("#chapter_index option")?,
        landmark_heading: css("h3.landmark")?,
        comment_form: css(
            r#"#add_comment, div[id^="comment_form_for_"], form[id^="comment_for_"]"#,
        )?,
        work_paths: css("a[href], form[action]")?,
    })
}

fn first<'a>(element: ElementRef<'a>, selector: &Selector) -> Option<ElementRef<'a>> {
    element.select(selector).next()
}

fn is_chapter_unit(element: ElementRef<'_>) -> bool {
    element.value().name() == "div"
        && element.value().classes().any(|class| class == "chapter")
        && element
            .value()
            .attr("id")
            .is_some_and(|id| id.starts_with("chapter-"))
}

fn is_inside_nested_chapter(descendant: ElementRef<'_>, owner: ElementRef<'_>) -> bool {
    for ancestor in descendant.ancestors() {
        if ancestor.id() == descendant.id() {
            continue;
        }
        if ancestor.id() == owner.id() {
            break;
        }
        if ElementRef::wrap(ancestor).is_some_and(is_chapter_unit) {
            return true;
        }
    }
    false
}

fn first_owned<'a>(owner: ElementRef<'a>, selector: &Selector) -> Option<ElementRef<'a>> {
    owner
        .select(selector)
        .find(|candidate| !is_inside_nested_chapter(*candidate, owner))
}

fn first_in_document<'a>(document: &'a Html, selector: &Selector) -> Option<ElementRef<'a>> {
    document.select(selector).next()
}

fn extract_title(document: &Html, selectors: &Selectors) -> Result<String> {
    let title = first_in_document(document, &selectors.title)
        .map(collapsed_text)
        .unwrap_or_default();
    if title.is_empty() {
        return Err(Ao3Error::UpstreamChanged("work title missing".to_string()));
    }
    Ok(title)
}

fn extract_authors(document: &Html, selectors: &Selectors) -> Vec<String> {
    let Some(byline) = first_in_document(document, &selectors.byline) else {
        return Vec::new();
    };
    let linked: Vec<String> = byline
        .select(&selectors.byline_link)
        .map(collapsed_text)
        .filter(|name| !name.is_empty())
        .collect();
    if !linked.is_empty() {
        return linked;
    }
    let anonymous = collapsed_text(byline);
    if anonymous.is_empty() {
        Vec::new()
    } else {
        vec![anonymous]
    }
}

fn extract_summary(document: &Html, selectors: &Selectors) -> Option<String> {
    let preface = first_in_document(document, &selectors.work_preface)?;
    let summary = first(preface, &selectors.summary_block)?;
    non_empty_inner_html(summary)
}

fn tag_names(container: Option<ElementRef<'_>>, selector: &Selector) -> Vec<String> {
    let Some(container) = container else {
        return Vec::new();
    };
    container
        .select(selector)
        .map(collapsed_text)
        .filter(|name| !name.is_empty())
        .collect()
}

fn meta_value(container: Option<ElementRef<'_>>, selector: &Selector) -> Option<String> {
    let value = collapsed_text(first(container?, selector)?);
    if value.is_empty() { None } else { Some(value) }
}

fn extract_ao3_id(document: &Html, selectors: &Selectors) -> String {
    let mut chapter_link = None;
    let mut sub_path = None;
    let mut plain_path = None;
    for element in document.select(&selectors.work_paths) {
        let Some(target) = element
            .value()
            .attr("href")
            .or_else(|| element.value().attr("action"))
        else {
            continue;
        };
        for (id, rest) in work_id_paths(target) {
            if rest == "/chapters" || rest.starts_with("/chapters/") {
                chapter_link.get_or_insert(id);
            } else if rest.starts_with('/') {
                sub_path.get_or_insert(id);
            } else {
                plain_path.get_or_insert(id);
            }
        }
    }
    chapter_link
        .or(sub_path)
        .or(plain_path)
        .unwrap_or_default()
        .to_string()
}

fn work_id_paths(target: &str) -> Vec<(&str, &str)> {
    let mut found = Vec::new();
    let mut offset = 0;
    while let Some(position) = target[offset..].find("/works/") {
        let after = offset + position + "/works/".len();
        let rest = &target[after..];
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        if digits > 0 {
            found.push((&rest[..digits], &rest[digits..]));
        }
        offset = after;
    }
    found
}

fn extract_chapters(document: &Html, selectors: &Selectors) -> Vec<Chapter> {
    let Some(container) = first_in_document(document, &selectors.chapters) else {
        return Vec::new();
    };
    let mut units: Vec<ElementRef<'_>> = document.select(&selectors.chapter_id_units).collect();
    if units.is_empty() {
        units = document.select(&selectors.chapter_units).collect();
    }
    if units.is_empty() {
        return first(container, &selectors.chapter_body)
            .map(|body| Chapter {
                index: 1,
                title: None,
                ao3_id: None,
                summary_html: None,
                notes_before_html: None,
                body_html: body_inner_html(body, selectors),
                notes_after_html: None,
            })
            .into_iter()
            .collect();
    }
    let mut parsed: Vec<Chapter> = units
        .into_iter()
        .enumerate()
        .map(|(position, unit)| parse_chapter(unit, position, selectors))
        .collect();
    let mut seen = HashSet::new();
    let mut max_seen = 0usize;
    for chapter in &mut parsed {
        if chapter.index == 0 || !seen.insert(chapter.index) {
            chapter.index = max_seen + 1;
            let _ = seen.insert(chapter.index);
        }
        max_seen = max_seen.max(chapter.index);
    }
    parsed
}

fn parse_chapter(unit: ElementRef<'_>, position: usize, selectors: &Selectors) -> Chapter {
    Chapter {
        index: chapter_index(unit, position, selectors),
        title: chapter_title(unit, selectors),
        ao3_id: chapter_ao3_id(unit, selectors),
        summary_html: first_owned(unit, &selectors.chapter_summary).and_then(non_empty_inner_html),
        notes_before_html: first_owned(unit, &selectors.chapter_notes)
            .and_then(non_empty_inner_html),
        body_html: first_owned(unit, &selectors.chapter_body)
            .map(|body| body_inner_html(body, selectors))
            .unwrap_or_default(),
        notes_after_html: first_owned(unit, &selectors.chapter_endnotes)
            .and_then(non_empty_inner_html),
    }
}

fn chapter_index(unit: ElementRef<'_>, position: usize, selectors: &Selectors) -> usize {
    if let Some(number) = unit
        .value()
        .attr("id")
        .and_then(|id| id.strip_prefix("chapter-"))
        .and_then(|pos| pos.parse::<usize>().ok())
        && number > 0
    {
        return number;
    }
    if let Some(header) = first_owned(unit, &selectors.chapter_title)
        && let Some(number) = first(header, &selectors.chapter_title_link)
            .and_then(|link| displayed_chapter_number(&collapsed_text(link)))
    {
        return number;
    }
    position + 1
}

fn displayed_chapter_number(header: &str) -> Option<usize> {
    header.strip_prefix("Chapter ")?.trim().parse().ok()
}

fn chapter_title(unit: ElementRef<'_>, selectors: &Selectors) -> Option<String> {
    let header = first_owned(unit, &selectors.chapter_title)?;
    let full = collapsed_text(header);
    let header_text = first(header, &selectors.chapter_title_link)
        .map(collapsed_text)
        .unwrap_or_default();
    let remainder = full.strip_prefix(&header_text).unwrap_or(&full).trim();
    let title = remainder.strip_prefix(':').unwrap_or(remainder).trim();
    (!title.is_empty()).then(|| title.to_string())
}

fn chapter_ao3_id(unit: ElementRef<'_>, selectors: &Selectors) -> Option<String> {
    let header = first_owned(unit, &selectors.chapter_title)?;
    let link = first(header, &selectors.chapter_title_link)?;
    let href = link.value().attr("href")?;
    extract_digits_after(href, "/chapters/").map(str::to_string)
}

fn body_inner_html(element: ElementRef<'_>, selectors: &Selectors) -> String {
    let inner_html = element.inner_html();
    let inner = inner_html.trim();
    let mut body = if let Some(landmark) = first_owned(element, &selectors.landmark_heading) {
        let landmark_html = landmark.html();
        inner
            .strip_prefix(&landmark_html)
            .unwrap_or(inner)
            .trim()
            .to_string()
    } else {
        inner.to_string()
    };
    for nested in element
        .select(&selectors.nested_chapter)
        .filter(|nested| !is_inside_nested_chapter(*nested, element))
    {
        body = body.replacen(&nested.html(), "", 1);
    }
    body.trim().to_string()
}

fn non_empty_inner_html(element: ElementRef<'_>) -> Option<String> {
    let inner_html = element.inner_html();
    let inner = inner_html.trim();
    (!inner.is_empty()).then(|| inner.to_string())
}

fn extract_posted_chapters(meta: Option<ElementRef<'_>>, selectors: &Selectors) -> Option<usize> {
    let raw = meta_value(meta, &selectors.chapters_stat)?;
    let posted = raw.split('/').next()?.trim();
    let count = parse_number(posted)?;
    usize::try_from(count).ok()
}

fn extract_chapter_count(
    document: &Html,
    meta: Option<ElementRef<'_>>,
    selectors: &Selectors,
    chapters: &[Chapter],
) -> usize {
    let posted = extract_posted_chapters(meta, selectors).unwrap_or(0);
    let indexed = document
        .select(&selectors.chapter_index_options)
        .filter(|opt| opt.value().attr("value").is_some_and(|v| !v.is_empty()))
        .count();
    posted.max(indexed).max(chapters.len())
}

fn collapsed_text(element: ElementRef<'_>) -> String {
    collapse_whitespace(&element.text().collect::<String>())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_multi_chapter_work_and_notes() {
        let html = r#"<html><body>
          <dl class="work meta group">
            <dd class="rating tags"><a class="tag">Teen And Up Audiences</a></dd>
            <dd class="fandom tags"><a class="tag">Original Work</a></dd>
            <dd class="language">English</dd>
            <dd class="words">1,234</dd>
            <dd class="chapters">2/2</dd>
          </dl>
          <div class="preface">
            <h2 class="title heading">Clockwork Ferry</h2>
            <h3 class="byline heading"><a rel="author" href="/users/alice">alice</a></h3>
            <div class="summary"><blockquote class="userstuff"><p>Summary here.</p></blockquote></div>
          </div>
          <div id="chapters">
            <div class="chapter" id="chapter-1">
              <div class="chapter preface group">
                <h3 class="title"><a href="/works/77/chapters/701">Chapter 1</a>: Departure</h3>
                <div id="notes" class="notes module"><blockquote class="userstuff"><p>Before</p></blockquote></div>
              </div>
              <div class="userstuff module"><h3 class="landmark heading">Chapter Text</h3><p>Prose 1</p></div>
              <div class="chapter preface group">
                <div class="end notes module"><blockquote class="userstuff"><p>After</p></blockquote></div>
              </div>
            </div>
            <div class="chapter" id="chapter-2">
              <div class="chapter preface group">
                <h3 class="title"><a href="/works/77/chapters/702">Chapter 2</a>: Arrival</h3>
              </div>
              <div class="userstuff module"><h3 class="landmark heading">Chapter Text</h3><p>Prose 2</p></div>
            </div>
          </div>
        </body></html>"#;

        let work = parse_work_page(html).unwrap();
        assert_eq!(work.ao3_id, "77");
        assert_eq!(work.title, "Clockwork Ferry");
        assert_eq!(work.authors, vec!["alice"]);
        assert_eq!(work.word_count, Some(1234));
        assert_eq!(work.chapter_count, 2);
        assert_eq!(work.chapters.len(), 2);
        assert_eq!(work.chapters[0].title.as_deref(), Some("Departure"));
        assert_eq!(
            work.chapters[0].notes_before_html.as_deref(),
            Some("<p>Before</p>")
        );
        assert_eq!(
            work.chapters[0].notes_after_html.as_deref(),
            Some("<p>After</p>")
        );
        assert_eq!(work.chapters[0].body_html, "<p>Prose 1</p>");
        assert_eq!(work.chapters[1].ao3_id.as_deref(), Some("702"));
    }
}
