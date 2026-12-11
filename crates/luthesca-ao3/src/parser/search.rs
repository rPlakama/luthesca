//! AO3 live search query builder and result/facet parser.

use std::collections::BTreeMap;

use scraper::{ElementRef, Html, Selector};
use serde::{Deserialize, Serialize};

use crate::error::{Ao3Error, Result};
use crate::parser::html::{
    collapse_text as text, extract_digits_after, parse_number, parse_selector as css,
};
use crate::parser::parse::{SpaceMode, percent_encode};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveSearchQuery {
    #[serde(default)]
    pub query: String,
    pub title: Option<String>,
    pub creator: Option<String>,
    pub date: Option<String>,
    pub fandom: Option<String>,
    pub characters: Option<String>,
    pub relationships: Option<String>,
    pub additional_tags: Option<String>,
    pub rating: Option<String>,
    pub warning: Option<String>,
    pub category: Option<String>,
    #[serde(default)]
    pub include_tags: Vec<String>,
    #[serde(default)]
    pub exclude_tags: Vec<String>,
    pub language: Option<String>,
    pub word_count: Option<String>,
    pub hits_min: Option<u64>,
    pub kudos_min: Option<u64>,
    pub comments_min: Option<u64>,
    pub bookmarks_min: Option<u64>,
    pub complete: Option<String>,
    pub crossover: Option<String>,
    #[serde(default)]
    pub single_chapter: bool,
    pub sort: Option<String>,
    pub direction: Option<String>,
    #[serde(default = "default_page")]
    pub page: i64,
}

fn default_page() -> i64 {
    1
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveSeries {
    pub part: Option<String>,
    pub title: String,
    pub href: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveWork {
    pub ao3_id: String,
    pub title: String,
    pub restricted: bool,
    pub authors: Vec<String>,
    pub fandoms: Vec<String>,
    pub rating: Option<String>,
    pub warnings: Vec<String>,
    pub categories: Vec<String>,
    pub complete: Option<bool>,
    pub relationships: Vec<String>,
    pub characters: Vec<String>,
    pub additional_tags: Vec<String>,
    pub datetime: String,
    pub summary_html: Option<String>,
    pub language: Option<String>,
    pub words: Option<u64>,
    pub chapters: Option<String>,
    pub comments: Option<u64>,
    pub kudos: Option<u64>,
    pub bookmarks: Option<u64>,
    pub hits: Option<u64>,
    pub collections: Option<u64>,
    pub series: Vec<LiveSeries>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TagFacet {
    pub name: String,
    pub count: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveTagFacets {
    pub ratings: Vec<TagFacet>,
    pub warnings: Vec<TagFacet>,
    pub categories: Vec<TagFacet>,
    pub fandoms: Vec<TagFacet>,
    pub characters: Vec<TagFacet>,
    pub relationships: Vec<TagFacet>,
    pub freeforms: Vec<TagFacet>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveSearchResults {
    pub summary: String,
    pub total: usize,
    pub works: Vec<LiveWork>,
    pub facets: LiveTagFacets,
}

/// Encodes a tag name into AO3's URL path segment format (`Tag#to_param`).
pub fn ao3_tag_param(tag: &str) -> String {
    let mut escaped = String::with_capacity(tag.len());
    for ch in tag.chars() {
        match ch {
            '/' => escaped.push_str("*s*"),
            '&' => escaped.push_str("*a*"),
            '.' => escaped.push_str("*d*"),
            '?' => escaped.push_str("*q*"),
            '#' => escaped.push_str("*h*"),
            _ => escaped.push(ch),
        }
    }
    percent_encode(&escaped, SpaceMode::Percent20).replace("%2A", "*")
}

/// Builds AO3's `/tags/<tag>/works` path for a tag with optional search filters.
pub fn tag_works_path(
    query: &LiveSearchQuery,
    tag: &str,
    words_from: Option<&str>,
    words_to: Option<&str>,
    page: i64,
) -> String {
    query.tag_works_path(tag, words_from, words_to, page)
}

impl LiveSearchQuery {
    pub fn has_criteria(&self) -> bool {
        !self.query.trim().is_empty()
            || self.title.is_some()
            || self.creator.is_some()
            || self.fandom.is_some()
            || self.characters.is_some()
            || self.relationships.is_some()
            || self.additional_tags.is_some()
            || self.rating.is_some()
            || self.warning.is_some()
            || self.category.is_some()
            || !self.include_tags.is_empty()
            || !self.exclude_tags.is_empty()
            || self.language.is_some()
            || self.word_count.is_some()
            || self.hits_min.is_some()
            || self.kudos_min.is_some()
            || self.comments_min.is_some()
            || self.bookmarks_min.is_some()
            || self.complete.is_some()
            || self.crossover.is_some()
            || self.single_chapter
            || self.date.is_some()
    }

    pub fn path(&self, page: i64) -> String {
        let mut pairs: Vec<(String, String)> = Vec::new();
        push_work_search(&mut pairs, "query", &self.query);
        for (name, value) in [
            ("title", &self.title),
            ("creators", &self.creator),
            ("revised_at", &self.date),
            ("fandom_names", &self.fandom),
            ("character_names", &self.characters),
            ("relationship_names", &self.relationships),
            ("freeform_names", &self.additional_tags),
        ] {
            if let Some(value) = value {
                push_work_search(&mut pairs, name, value);
            }
        }
        if let Some(complete) = &self.complete {
            push_work_search(&mut pairs, "complete", complete);
        }
        if let Some(crossover) = &self.crossover {
            push_work_search(&mut pairs, "crossover", crossover);
        }
        if self.single_chapter {
            push_work_search(&mut pairs, "single_chapter", "1");
        }
        if let Some(words) = &self.word_count {
            push_work_search(&mut pairs, "word_count", words);
        }
        if let Some(language) = &self.language {
            push_work_search(&mut pairs, "language_id", language);
        }
        for (name, value) in [
            ("hits", self.hits_min),
            ("kudos_count", self.kudos_min),
            ("comments_count", self.comments_min),
            ("bookmarks_count", self.bookmarks_min),
        ] {
            if let Some(value) = value {
                push_work_search(&mut pairs, name, &format!(">{value}"));
            }
        }
        let mut tags = self.include_tags.clone();
        if let Some(value) = self
            .rating
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
        {
            if value.chars().all(|c| c.is_ascii_digit()) {
                push_work_search(&mut pairs, "rating_ids", value);
            } else {
                tags.push(value.to_string());
            }
        }
        if let Some(value) = self
            .warning
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
        {
            if value.chars().all(|c| c.is_ascii_digit()) {
                pairs.push((
                    "work_search[archive_warning_ids][]".to_string(),
                    value.to_string(),
                ));
            } else {
                tags.push(value.to_string());
            }
        }
        if let Some(value) = self
            .category
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
        {
            if value.chars().all(|c| c.is_ascii_digit()) {
                pairs.push(("work_search[category_ids][]".to_string(), value.to_string()));
            } else {
                tags.push(value.to_string());
            }
        }
        if !tags.is_empty() {
            push_work_search(&mut pairs, "other_tag_names", &tags.join(", "));
        }
        if !self.exclude_tags.is_empty() {
            push_work_search(
                &mut pairs,
                "excluded_tag_names",
                &self.exclude_tags.join(", "),
            );
        }
        let (sort, direction) = sort_columns(self.sort.as_deref(), self.direction.as_deref());
        if !(sort == "_score" && direction == "desc") {
            push_work_search(&mut pairs, "sort_column", sort);
            push_work_search(&mut pairs, "sort_direction", direction);
        }
        let page = if page > 1 { page } else { self.page.max(1) };
        if page > 1 {
            pairs.push(("page".to_string(), page.to_string()));
        }
        format!("/works/search?{}", encode_query_pairs(&pairs))
    }

    pub fn tag_works_path(
        &self,
        tag: &str,
        words_from: Option<&str>,
        words_to: Option<&str>,
        page: i64,
    ) -> String {
        let mut pairs: Vec<(String, String)> = Vec::new();
        let mut other_tags: Vec<String> = self
            .include_tags
            .iter()
            .filter(|item| !item.eq_ignore_ascii_case(tag))
            .cloned()
            .collect();
        for value in [&self.rating, &self.warning, &self.category]
            .into_iter()
            .flatten()
        {
            if !value.eq_ignore_ascii_case(tag) {
                other_tags.push(value.clone());
            }
        }
        let (raw_sort, _) = sort_columns(
            self.sort.as_deref().or(Some("revised_at")),
            self.direction.as_deref(),
        );
        let sort = if raw_sort == "_score" && self.query.trim().is_empty() {
            "revised_at"
        } else {
            raw_sort
        };
        let has_filters = !self.query.trim().is_empty()
            || !other_tags.is_empty()
            || !self.exclude_tags.is_empty()
            || self.complete.is_some()
            || self.crossover.is_some()
            || self.language.is_some()
            || words_from.is_some_and(|v| !v.trim().is_empty())
            || words_to.is_some_and(|v| !v.trim().is_empty())
            || self.word_count.is_some();

        if sort != "revised_at" || has_filters {
            push_work_search(&mut pairs, "sort_column", sort);
        }
        push_work_search(&mut pairs, "query", &self.query);
        if !other_tags.is_empty() {
            push_work_search(&mut pairs, "other_tag_names", &other_tags.join(", "));
        }
        if !self.exclude_tags.is_empty() {
            push_work_search(
                &mut pairs,
                "excluded_tag_names",
                &self.exclude_tags.join(", "),
            );
        }
        if let Some(complete) = &self.complete {
            push_work_search(&mut pairs, "complete", complete);
        }
        if let Some(crossover) = &self.crossover {
            push_work_search(&mut pairs, "crossover", crossover);
        }
        if let Some(from) = words_from {
            push_work_search(&mut pairs, "words_from", from);
        }
        if let Some(to) = words_to {
            push_work_search(&mut pairs, "words_to", to);
        }
        if words_from.is_none()
            && words_to.is_none()
            && let Some(words) = &self.word_count
        {
            push_work_search(&mut pairs, "word_count", words);
        }
        if let Some(language) = &self.language {
            push_work_search(&mut pairs, "language_id", language);
        }
        let page = if page > 1 { page } else { self.page.max(1) };
        if page > 1 {
            pairs.push(("page".to_string(), page.to_string()));
        }
        let base = format!("/tags/{}/works", ao3_tag_param(tag));
        if pairs.is_empty() {
            base
        } else {
            format!("{base}?{}", encode_query_pairs(&pairs))
        }
    }
}

impl LiveTagFacets {
    pub fn is_empty(&self) -> bool {
        self.ratings.is_empty()
            && self.warnings.is_empty()
            && self.categories.is_empty()
            && self.fandoms.is_empty()
            && self.characters.is_empty()
            && self.relationships.is_empty()
            && self.freeforms.is_empty()
    }

    pub fn from_works(works: &[LiveWork]) -> Self {
        Self {
            ratings: tally_facets(works, |w| w.rating.iter().map(String::as_str)),
            warnings: tally_facets(works, |w| w.warnings.iter().map(String::as_str)),
            categories: tally_facets(works, |w| w.categories.iter().map(String::as_str)),
            fandoms: tally_facets(works, |w| w.fandoms.iter().map(String::as_str)),
            characters: tally_facets(works, |w| w.characters.iter().map(String::as_str)),
            relationships: tally_facets(works, |w| w.relationships.iter().map(String::as_str)),
            freeforms: tally_facets(works, |w| w.additional_tags.iter().map(String::as_str)),
        }
    }
}

pub fn parse_search_results(html: &str) -> Result<LiveSearchResults> {
    let document = Html::parse_document(html);
    let heading = css("h4.heading")?;
    let summary = document
        .select(&heading)
        .next()
        .map(|node| text(&node))
        .map(|t| {
            t.trim()
                .strip_prefix("You searched for:")
                .unwrap_or_else(|| t.trim())
                .trim()
                .to_string()
        })
        .unwrap_or_default();

    let work_selector = css("ol.work.index.group > li.work.blurb.group")?;
    let works: Vec<LiveWork> = document
        .select(&work_selector)
        .filter_map(|element| parse_work_element(&element).ok())
        .collect();

    let total = document
        .select(&css("h3.heading")?)
        .next()
        .and_then(|node| parse_number(&text(&node).replace("Found", "")))
        .or_else(|| {
            let selector = css("h2.heading").ok()?;
            document
                .select(&selector)
                .next()
                .and_then(|node| parse_total_from_heading(&text(&node)))
        })
        .map(|value| value as usize)
        .unwrap_or(works.len());

    if works.is_empty()
        && !document
            .root_element()
            .text()
            .collect::<String>()
            .contains("No results found")
        && total > 0
    {
        return Err(Ao3Error::UpstreamChanged(
            "search results had entries but none parsed".into(),
        ));
    }

    let mut facets = parse_tag_facets(&document);
    if facets.is_empty() && !works.is_empty() {
        facets = LiveTagFacets::from_works(&works);
    }

    Ok(LiveSearchResults {
        summary,
        total,
        works,
        facets,
    })
}

pub(crate) fn parse_work_element(element: &ElementRef<'_>) -> Result<LiveWork> {
    let id_attr = element.value().attr("id").unwrap_or_default();
    let ao3_id = id_attr
        .strip_prefix("work_")
        .map(str::to_string)
        .or_else(|| {
            let href = element
                .select(&css("h4.heading a").ok()?)
                .next()?
                .value()
                .attr("href")?;
            extract_digits_after(href, "/works/").map(str::to_string)
        })
        .filter(|id| !id.is_empty())
        .ok_or_else(|| Ao3Error::UpstreamChanged("search result without a work id".into()))?;

    let title = element
        .select(&css("h4.heading a")?)
        .next()
        .map(|node| text(&node))
        .unwrap_or_default();
    let restricted = element.select(&css("h4.heading img")?).any(|node| {
        node.value()
            .attr("alt")
            .is_some_and(|alt| alt.contains("Restricted"))
    });
    let authors: Vec<String> = element
        .select(&css("h4.heading a[rel=author]")?)
        .map(|node| text(&node))
        .filter(|v| !v.is_empty())
        .collect();
    let fandoms = element
        .select(&css("h5.fandoms a.tag")?)
        .map(|node| text(&node))
        .collect::<Vec<_>>();
    let rating = element
        .select(&css("ul.required-tags span.rating")?)
        .next()
        .map(|node| node.value().attr("title").unwrap_or_default().to_string())
        .filter(|v| !v.is_empty());
    let warning_tags: Vec<String> = element
        .select(&css("ul.tags.commas li.warnings a.tag")?)
        .map(|node| text(&node))
        .filter(|v| !v.is_empty())
        .collect();
    let warnings = if warning_tags.is_empty() {
        element
            .select(&css("ul.required-tags span.warnings")?)
            .next()
            .map(|node| vec![node.value().attr("title").unwrap_or_default().to_string()])
            .unwrap_or_default()
    } else {
        warning_tags
    };
    let categories = element
        .select(&css("ul.required-tags span.category")?)
        .next()
        .map(|node| vec![node.value().attr("title").unwrap_or_default().to_string()])
        .unwrap_or_default();
    let complete = element
        .select(&css("ul.required-tags span.iswip")?)
        .next()
        .map(|node| node.value().classes().any(|class| class == "complete-yes"));

    let group = |selector: &str| -> Result<Vec<String>> {
        Ok(element
            .select(&css(selector)?)
            .map(|node| text(&node))
            .filter(|v| !v.is_empty())
            .collect())
    };
    let relationships = group("ul.tags.commas li.relationships a.tag")?;
    let characters = group("ul.tags.commas li.characters a.tag")?;
    let additional_tags = group("ul.tags.commas li.freeforms a.tag")?;

    let datetime = element
        .select(&css("p.datetime")?)
        .next()
        .map(|node| text(&node))
        .unwrap_or_default();
    let summary_html = element
        .select(&css("blockquote.userstuff.summary")?)
        .next()
        .map(|node| node.inner_html())
        .filter(|html| !html.trim().is_empty());

    let series_strong = css("strong")?;
    let series_link = css("a")?;
    let series = element
        .select(&css("ul.series li")?)
        .map(|node| {
            let part = node
                .select(&series_strong)
                .next()
                .map(|s| text(&s))
                .filter(|v| !v.is_empty());
            let link = node.select(&series_link).next();
            let title = link
                .as_ref()
                .map(text)
                .filter(|v| !v.is_empty())
                .unwrap_or_else(|| text(&node));
            let href = link.and_then(|l| l.value().attr("href").map(str::to_string));
            LiveSeries { part, title, href }
        })
        .collect();

    let stat_text = |selector: &str| -> Option<String> {
        css(selector)
            .ok()
            .and_then(|sel| element.select(&sel).next())
            .map(|node| text(&node))
            .filter(|v| !v.is_empty())
    };
    let stat_number =
        |selector: &str| -> Option<u64> { stat_text(selector).and_then(|v| parse_number(&v)) };

    Ok(LiveWork {
        ao3_id,
        title,
        restricted,
        authors,
        fandoms,
        rating,
        warnings,
        categories,
        complete,
        relationships,
        characters,
        additional_tags,
        datetime,
        summary_html,
        language: stat_text("dl.stats dd.language"),
        words: stat_number("dl.stats dd.words"),
        chapters: stat_text("dl.stats dd.chapters")
            .map(|v| v.replace(" /", "/").replace("/ ", "/")),
        comments: stat_number("dl.stats dd.comments"),
        kudos: stat_number("dl.stats dd.kudos"),
        bookmarks: stat_number("dl.stats dd.bookmarks"),
        hits: stat_number("dl.stats dd.hits"),
        collections: stat_number("dl.stats dd.collections"),
        series,
    })
}

pub(crate) fn parse_total_from_heading(text: &str) -> Option<u64> {
    if let Some((_, tail)) = text.split_once(" of ") {
        return tail.split_whitespace().next().and_then(parse_number);
    }
    let mut words = text.split_whitespace();
    let count = words.next().and_then(parse_number)?;
    if words.any(|word| {
        word.eq_ignore_ascii_case("work")
            || word.eq_ignore_ascii_case("works")
            || word.eq_ignore_ascii_case("bookmark")
            || word.eq_ignore_ascii_case("bookmarks")
    }) {
        Some(count)
    } else {
        None
    }
}

fn tally_facets<'a, I>(works: &'a [LiveWork], extract: impl Fn(&'a LiveWork) -> I) -> Vec<TagFacet>
where
    I: Iterator<Item = &'a str>,
{
    let mut counts: BTreeMap<String, u64> = BTreeMap::new();
    for work in works {
        for raw in extract(work) {
            let trimmed = raw.trim();
            if !trimmed.is_empty() {
                *counts.entry(trimmed.to_string()).or_insert(0) += 1;
            }
        }
    }
    let mut items: Vec<TagFacet> = counts
        .into_iter()
        .map(|(name, count)| TagFacet {
            name,
            count: Some(count),
        })
        .collect();
    items.sort_by(|a, b| {
        b.count
            .unwrap_or(0)
            .cmp(&a.count.unwrap_or(0))
            .then_with(|| a.name.cmp(&b.name))
    });
    items.truncate(10);
    items
}

fn parse_tag_facets(document: &Html) -> LiveTagFacets {
    LiveTagFacets {
        ratings: parse_facet_section(document, "rating"),
        warnings: parse_facet_section(document, "archive_warning"),
        categories: parse_facet_section(document, "category"),
        fandoms: parse_facet_section(document, "fandom"),
        characters: parse_facet_section(document, "character"),
        relationships: parse_facet_section(document, "relationship"),
        freeforms: parse_facet_section(document, "freeform"),
    }
}

fn parse_facet_section(document: &Html, tag_type: &str) -> Vec<TagFacet> {
    let mut out = parse_facet_dd(document, &format!("dd#include_{tag_type}_tags ul li label"));
    if out.is_empty() {
        out = parse_facet_dd(document, &format!("dd#exclude_{tag_type}_tags ul li label"));
    }
    out
}

fn parse_facet_dd(document: &Html, selector_str: &str) -> Vec<TagFacet> {
    let Ok(selector) = Selector::parse(selector_str) else {
        return Vec::new();
    };
    let span_selector = Selector::parse("span").ok();
    let mut out = Vec::new();
    for label in document.select(&selector) {
        let raw = span_selector
            .as_ref()
            .and_then(|sel| label.select(sel).last())
            .map(|span| text(&span))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| text(&label));
        if let Some(facet) = parse_facet_label(&raw) {
            out.push(facet);
        }
    }
    out
}

fn parse_facet_label(raw: &str) -> Option<TagFacet> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(without_close) = trimmed.strip_suffix(')')
        && let Some((head, tail)) = without_close.rsplit_once('(')
    {
        let inner = tail.trim();
        let all_count_chars = !inner.is_empty()
            && inner
                .chars()
                .all(|ch| ch.is_ascii_digit() || ch == ',' || ch == ' ')
            && inner.chars().any(|ch| ch.is_ascii_digit());
        if all_count_chars {
            let name = head.trim();
            if !name.is_empty() {
                return Some(TagFacet {
                    name: name.to_string(),
                    count: parse_number(inner),
                });
            }
        }
    }
    Some(TagFacet {
        name: trimmed.to_string(),
        count: None,
    })
}

fn push_work_search(pairs: &mut Vec<(String, String)>, name: &str, value: &str) {
    let trimmed = value.trim();
    if !trimmed.is_empty() {
        pairs.push((format!("work_search[{name}]"), trimmed.to_string()));
    }
}

fn encode_query_pairs(pairs: &[(String, String)]) -> String {
    pairs
        .iter()
        .map(|(k, v)| {
            format!(
                "{}={}",
                percent_encode(k, SpaceMode::Percent20),
                percent_encode(v, SpaceMode::Percent20)
            )
        })
        .collect::<Vec<_>>()
        .join("&")
}

fn sort_columns(sort: Option<&str>, direction: Option<&str>) -> (&'static str, &'static str) {
    let column = match sort.unwrap_or("best_match") {
        "date" | "revised_at" => "revised_at",
        "created_at" => "created_at",
        "words" | "word_count" => "word_count",
        "kudos" | "kudos_count" => "kudos_count",
        "hits" => "hits",
        "comments" | "comments_count" => "comments_count",
        "bookmarks" | "bookmarks_count" => "bookmarks_count",
        "title" | "title_to_sort_on" => "title_to_sort_on",
        "author" | "authors_to_sort_on" => "authors_to_sort_on",
        _ => "_score",
    };
    let direction = match direction {
        Some("asc") => "asc",
        Some("desc") => "desc",
        _ if matches!(column, "title_to_sort_on" | "authors_to_sort_on") => "asc",
        _ => "desc",
    };
    (column, direction)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_tag_params_and_builds_paths() {
        assert_eq!(
            ao3_tag_param("A/B & C.D?E#F"),
            "A*s*B%20*a*%20C*d*D*q*E*h*F"
        );
        let q = LiveSearchQuery {
            query: "clockwork".into(),
            sort: Some("kudos".into()),
            ..Default::default()
        };
        let path = q.path(2);
        assert!(path.contains("work_search%5Bquery%5D=clockwork"));
        assert!(path.contains("work_search%5Bsort_column%5D=kudos_count"));
        assert!(path.contains("page=2"));
    }

    #[test]
    fn tag_works_path_uses_clean_default_url_and_accepts_ao3_sort_columns() {
        let default_q = LiveSearchQuery {
            sort: Some("revised_at".into()),
            ..Default::default()
        };
        assert_eq!(
            default_q.tag_works_path("Natsuki Subaru/Rem (One-Sided)", None, None, 1),
            "/tags/Natsuki%20Subaru*s*Rem%20%28One-Sided%29/works"
        );
        let none_q = LiveSearchQuery::default();
        assert_eq!(
            none_q.tag_works_path("Fluff", None, None, 1),
            "/tags/Fluff/works"
        );
        let kudos_q = LiveSearchQuery {
            sort: Some("kudos_count".into()),
            ..Default::default()
        };
        assert_eq!(
            kudos_q.tag_works_path("Fluff", None, None, 1),
            "/tags/Fluff/works?work_search%5Bsort_column%5D=kudos_count"
        );
    }
}
