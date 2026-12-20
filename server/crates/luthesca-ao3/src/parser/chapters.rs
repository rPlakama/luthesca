//! Parsers for AO3's chapter manager surfaces and chapter validation.

use std::sync::OnceLock;

use scraper::{ElementRef, Html, Selector};
use serde::{Deserialize, Serialize};

use crate::error::{Ao3Error, Result};
use crate::parser::compose::{CONTENT_MAX, CONTENT_MIN, NOTES_MAX, SUMMARY_MAX, TITLE_MAX};
use crate::parser::html::{collapse_text, parse_selector as css};

/// One chapter row in AO3's chapter index (`/works/:id/navigate`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManageChapterRow {
    pub chapter_id: String,
    pub title: String,
    pub posted_at: Option<String>,
}

/// Parsed chapter index (`/works/:id/navigate`), including the work title.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManageChaptersPage {
    pub work_title: String,
    pub chapters: Vec<ManageChapterRow>,
}

/// Editable fields for creating or updating one chapter.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChapterInput {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub position: String,
    /// Expected total chapter count (`chapter[wip_length]`, e.g. `"3"` or `"?"`).
    #[serde(default)]
    pub wip_length: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub endnotes: String,
    pub content: String,
}

/// Prefilled fields parsed from `GET /works/:w/chapters/:id/edit`.
pub type ChapterEditPrefill = ChapterInput;

/// Parses `/works/:id/navigate` (chapter index).
pub fn parse_manage_chapters(html: &str) -> Result<ManageChaptersPage> {
    let document = Html::parse_document(html);
    let selectors = selectors()?;
    let list = document
        .select(&selectors.chapter_index)
        .next()
        .ok_or_else(|| {
            Ao3Error::UpstreamChanged(
                "AO3 did not show a chapter index (not the work's owner, or the page changed)"
                    .to_string(),
            )
        })?;
    let work_title = document
        .select(&selectors.work_title_link)
        .next()
        .map(|link| collapse_text(&link))
        .unwrap_or_default();
    let mut chapters = Vec::new();
    for item in list.select(&selectors.index_items) {
        let Some(link) = item.select(&selectors.chapter_link).next() else {
            continue;
        };
        let Some(href) = link.value().attr("href") else {
            continue;
        };
        let Some(chapter_id) = chapter_id_from_path(href) else {
            continue;
        };
        let posted_at = item
            .select(&selectors.datetime)
            .next()
            .map(|node| collapse_text(&node))
            .map(|text| text.trim_matches(['(', ')']).to_string())
            .filter(|text| !text.is_empty());
        let raw_title = collapse_text(&link);
        chapters.push(ManageChapterRow {
            chapter_id,
            title: strip_position_prefix(&raw_title),
            posted_at,
        });
    }
    Ok(ManageChaptersPage {
        work_title,
        chapters,
    })
}

/// Parses `GET /works/:w/chapters/:id/edit` into [`ChapterEditPrefill`].
pub fn parse_chapter_edit_form(html: &str) -> Result<ChapterEditPrefill> {
    let document = Html::parse_document(html);
    let selectors = selectors()?;
    let form = document
        .select(&selectors.chapter_form)
        .next()
        .ok_or_else(|| {
            Ao3Error::UpstreamChanged(
                "AO3 did not show a chapter form (not the chapter's author, or the page changed)"
                    .to_string(),
            )
        })?;
    Ok(ChapterEditPrefill {
        title: input_value(form, &selectors.title),
        position: input_value(form, &selectors.position),
        wip_length: input_value(form, &selectors.wip_length),
        summary: textarea_value(form, &selectors.summary),
        notes: textarea_value(form, &selectors.notes),
        endnotes: textarea_value(form, &selectors.endnotes),
        content: textarea_value(form, &selectors.content),
    })
}

/// Local validation for chapter creation/editing mirroring AO3 limits.
pub fn validate_chapter_input(fields: &ChapterInput) -> Vec<String> {
    let mut errors = Vec::new();
    if fields.title.chars().count() > TITLE_MAX {
        errors.push(format!(
            "Chapter Title must be at most {TITLE_MAX} characters."
        ));
    }
    if fields.summary.chars().count() > SUMMARY_MAX {
        errors.push(format!(
            "Chapter Summary must be at most {SUMMARY_MAX} characters."
        ));
    }
    if fields.notes.chars().count() > NOTES_MAX {
        errors.push(format!(
            "Chapter Notes must be at most {NOTES_MAX} characters."
        ));
    }
    if fields.endnotes.chars().count() > NOTES_MAX {
        errors.push(format!("End Notes must be at most {NOTES_MAX} characters."));
    }
    let content_len = fields.content.trim().chars().count();
    if content_len < CONTENT_MIN {
        errors.push(format!(
            "Chapter Text must be at least {CONTENT_MIN} characters long."
        ));
    } else if fields.content.chars().count() > CONTENT_MAX {
        errors.push(format!(
            "Chapter Text must be at most {CONTENT_MAX} characters long."
        ));
    }
    if !fields.position.trim().is_empty() && fields.position.trim().parse::<i64>().is_err() {
        errors.push("Chapter Number must be a number.".to_string());
    }
    let wip = fields.wip_length.trim();
    if !wip.is_empty() && wip != "?" && wip.parse::<i64>().is_err() {
        errors.push("Total chapters must be a number or \"?\".".to_string());
    }
    errors
}

fn strip_position_prefix(title: &str) -> String {
    let trimmed = title.trim_start();
    let digits: String = trimmed.chars().take_while(char::is_ascii_digit).collect();
    if digits.is_empty() {
        return title.trim().to_string();
    }
    let rest = trimmed[digits.len()..].trim_start();
    let Some(rest) = rest.strip_prefix('.') else {
        return title.trim().to_string();
    };
    rest.trim().to_string()
}

pub(crate) fn chapter_id_from_path(href: &str) -> Option<String> {
    let rest = href
        .split('/')
        .skip_while(|segment| *segment != "chapters")
        .nth(1)?;
    let id: String = rest.chars().take_while(char::is_ascii_digit).collect();
    (!id.is_empty()).then_some(id)
}

fn input_value(form: ElementRef<'_>, selector: &Selector) -> String {
    form.select(selector)
        .next()
        .and_then(|node| node.value().attr("value"))
        .unwrap_or_default()
        .to_string()
}

fn textarea_value(form: ElementRef<'_>, selector: &Selector) -> String {
    form.select(selector)
        .next()
        .map(|node| node.text().collect::<String>())
        .unwrap_or_default()
}

struct Selectors {
    chapter_index: Selector,
    index_items: Selector,
    chapter_link: Selector,
    datetime: Selector,
    work_title_link: Selector,
    chapter_form: Selector,
    title: Selector,
    position: Selector,
    wip_length: Selector,
    summary: Selector,
    notes: Selector,
    endnotes: Selector,
    content: Selector,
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
        chapter_index: css("ol.chapter.index.group")?,
        index_items: css("li")?,
        chapter_link: css("a[href*='/chapters/']")?,
        datetime: css("span.datetime")?,
        work_title_link: css("h2.heading a[href*='/works/']")?,
        chapter_form: css("#chapter-form form, form[id^='edit_chapter_'], form.new_chapter")?,
        title: css("input[name='chapter[title]']")?,
        position: css("input[name='chapter[position]']")?,
        wip_length: css("input[name='chapter[wip_length]']")?,
        summary: css("textarea[name='chapter[summary]']")?,
        notes: css("textarea[name='chapter[notes]']")?,
        endnotes: css("textarea[name='chapter[endnotes]']")?,
        content: css("textarea[name='chapter[content]']")?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_manage_chapters_and_edit_form() {
        let nav_html = r#"
        <html><body>
          <h2 class="heading"><a href="/works/55">The Map and the Mirror</a></h2>
          <ol class="chapter index group">
            <li><a href="/works/55/chapters/78901">1. Opening</a> <span class="datetime">(2025-01-02)</span></li>
            <li><a href="/works/55/chapters/78902">2. Turning Point</a> <span class="datetime">(2025-01-09)</span></li>
          </ol>
        </body></html>
        "#;
        let page = parse_manage_chapters(nav_html).unwrap();
        assert_eq!(page.work_title, "The Map and the Mirror");
        assert_eq!(page.chapters.len(), 2);
        assert_eq!(page.chapters[0].chapter_id, "78901");
        assert_eq!(page.chapters[0].title, "Opening");
        assert_eq!(page.chapters[0].posted_at.as_deref(), Some("2025-01-02"));

        let edit_html = r#"
        <html><body>
          <form id="edit_chapter_78902">
            <input name="chapter[title]" value="Turning Point" />
            <input name="chapter[position]" value="2" />
            <input name="chapter[wip_length]" value="?" />
            <textarea name="chapter[summary]">Brief summary.</textarea>
            <textarea name="chapter[notes]">Author note.</textarea>
            <textarea name="chapter[endnotes]"></textarea>
            <textarea name="chapter[content]">&lt;p&gt;Prose here.&lt;/p&gt;</textarea>
          </form>
        </body></html>
        "#;
        let prefill = parse_chapter_edit_form(edit_html).unwrap();
        assert_eq!(prefill.title, "Turning Point");
        assert_eq!(prefill.position, "2");
        assert_eq!(prefill.wip_length, "?");
        assert_eq!(prefill.content, "<p>Prose here.</p>");
    }

    #[test]
    fn validates_chapter_input_limits() {
        let mut input = ChapterInput {
            title: "One".into(),
            position: "1".into(),
            wip_length: "?".into(),
            content: "At least ten characters of prose.".into(),
            ..ChapterInput::default()
        };
        assert!(validate_chapter_input(&input).is_empty());

        input.content = "short".into();
        input.summary = "s".repeat(SUMMARY_MAX + 1);
        input.position = "first".into();
        input.wip_length = "many".into();
        let errors = validate_chapter_input(&input);
        assert!(errors.iter().any(|e| e.contains("at least 10")));
        assert!(errors.iter().any(|e| e.contains("Chapter Summary")));
        assert!(errors.iter().any(|e| e.contains("Chapter Number")));
        assert!(errors.iter().any(|e| e.contains("Total chapters")));
    }
}
