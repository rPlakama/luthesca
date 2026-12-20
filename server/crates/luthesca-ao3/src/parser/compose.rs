//! Parsing AO3's new-work and edit-work forms and validating composed works
//! before posting.

use std::sync::OnceLock;

use scraper::{ElementRef, Html, Selector};
use serde::{Deserialize, Serialize};

use crate::error::{Ao3Error, Result};
use crate::parser::html::{collapse_text, parse_selector as css};

/// AO3 limits mirrored from `config/config.yml`.
pub const TITLE_MAX: usize = 255;
pub const SUMMARY_MAX: usize = 1_250;
pub const NOTES_MAX: usize = 5_000;
pub const TAG_MAX: usize = 150;
pub const USER_DEFINED_TAGS_MAX: usize = 75;
pub const CONTENT_MIN: usize = 10;
pub const CONTENT_MAX: usize = 510_000;

/// One select/checkbox option from AO3's work form.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Choice {
    pub value: String,
    pub label: String,
    pub selected: bool,
}

/// The options AO3's `/works/new` page offers the signed-in user.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkFormOptions {
    pub ratings: Vec<Choice>,
    pub warnings: Vec<Choice>,
    pub categories: Vec<Choice>,
    /// Numeric language ids from AO3's form.
    pub languages: Vec<Choice>,
    /// Creator pseud ids from the byline field / select.
    pub pseuds: Vec<Choice>,
}

impl WorkFormOptions {
    pub fn default_language(&self) -> Option<&Choice> {
        self.languages
            .iter()
            .find(|choice| choice.selected)
            .or_else(|| self.languages.first())
    }

    pub fn default_rating(&self) -> Option<&Choice> {
        self.ratings
            .iter()
            .find(|choice| choice.selected)
            .or_else(|| self.ratings.first())
    }

    pub fn default_pseud(&self) -> Option<&Choice> {
        self.pseuds
            .iter()
            .find(|choice| choice.selected)
            .or_else(|| self.pseuds.first())
    }
}

/// Composer submission fields for creating a work (publish or draft).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkDraftInput {
    pub title: String,
    #[serde(default)]
    pub pseud_id: String,
    pub rating: String,
    #[serde(default)]
    pub warnings: Vec<String>,
    pub fandom: String,
    #[serde(default)]
    pub categories: Vec<String>,
    #[serde(default)]
    pub relationships: String,
    #[serde(default)]
    pub characters: String,
    #[serde(default)]
    pub additional_tags: String,
    pub language_id: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub collections: String,
    #[serde(default)]
    pub recipients: String,
    #[serde(default)]
    pub chapter_title: String,
    pub content: String,
}

/// Editable metadata of an existing work, as rendered by `GET /works/:id/edit`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkEditPrefill {
    pub title: String,
    pub rating: String,
    #[serde(default)]
    pub warnings: Vec<String>,
    pub fandom: String,
    #[serde(default)]
    pub categories: Vec<String>,
    #[serde(default)]
    pub relationships: String,
    #[serde(default)]
    pub characters: String,
    #[serde(default)]
    pub additional_tags: String,
    pub language_id: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub endnotes: String,
    #[serde(default)]
    pub collections: String,
    #[serde(default)]
    pub recipients: String,
}

/// Parses AO3's `/works/new` page into [`WorkFormOptions`].
pub fn parse_new_work_form(html: &str) -> Result<WorkFormOptions> {
    let document = Html::parse_document(html);
    let selectors = selectors()?;
    let form = document.select(&selectors.form).next().ok_or_else(|| {
        Ao3Error::UpstreamChanged(
            "AO3 did not show the new-work form (not signed in, or posting is unavailable)"
                .to_string(),
        )
    })?;

    let ratings = options(form, &selectors.rating_options);
    let warnings = checkbox_values(form, &selectors.warning_boxes);
    let categories = checkbox_values(form, &selectors.category_boxes);
    let mut languages = options(form, &selectors.language_options);
    languages.retain(|choice| !choice.value.trim().is_empty());
    let mut pseuds = checkbox_values(form, &selectors.author_ids);
    pseuds.extend(options(form, &selectors.author_selections));
    for pseud in &mut pseuds {
        if pseud.label.is_empty() {
            pseud.label = format!("Pseud #{}", pseud.value);
        }
    }

    Ok(WorkFormOptions {
        ratings,
        warnings,
        categories,
        languages,
        pseuds,
    })
}

/// Parses `GET /works/:id/edit` into [`WorkEditPrefill`].
pub fn parse_edit_work_form(html: &str) -> Result<WorkEditPrefill> {
    let document = Html::parse_document(html);
    let form = document
        .select(&css("form#work-form")?)
        .next()
        .ok_or_else(|| {
            Ao3Error::UpstreamChanged(
                "AO3 did not show the work editor (not the work's author, or the page changed)"
                    .to_string(),
            )
        })?;
    let checked = |name: &str| -> Vec<String> {
        let Ok(selector) = css(&format!("input[type='checkbox'][name='{name}'][checked]")) else {
            return Vec::new();
        };
        form.select(&selector)
            .filter_map(|node| node.value().attr("value").map(str::to_string))
            .collect()
    };
    Ok(WorkEditPrefill {
        title: attr_value(form, "input[name='work[title]']"),
        rating: selected_value(form, "select[name='work[rating_string]']"),
        warnings: checked("work[archive_warning_strings][]"),
        fandom: attr_value(form, "input[name='work[fandom_string]']"),
        categories: checked("work[category_strings][]"),
        relationships: attr_value(form, "input[name='work[relationship_string]']"),
        characters: attr_value(form, "input[name='work[character_string]']"),
        additional_tags: attr_value(form, "input[name='work[freeform_string]']"),
        language_id: selected_value(form, "select[name='work[language_id]']"),
        summary: textarea_value(form, "textarea[name='work[summary]']"),
        notes: textarea_value(form, "textarea[name='work[notes]']"),
        endnotes: textarea_value(form, "textarea[name='work[endnotes]']"),
        collections: attr_value(form, "input[name='work[collection_names]']"),
        recipients: attr_value(form, "input[name='work[recipients]']"),
    })
}

/// Local validation for creating a work, mirroring AO3's model limits.
pub fn validate_work_input(input: &WorkDraftInput) -> Vec<String> {
    let mut errors = Vec::new();
    let title = input.title.trim();
    if title.is_empty() {
        errors.push("Work Title is required.".to_string());
    } else if title.chars().count() > TITLE_MAX {
        errors.push(format!(
            "Work Title must be at most {TITLE_MAX} characters."
        ));
    }
    if input.fandom.trim().is_empty() {
        errors.push("Fandoms is required (comma separated tag names).".to_string());
    }
    if input.rating.trim().is_empty() {
        errors.push("Rating is required.".to_string());
    }
    if input
        .warnings
        .iter()
        .all(|warning| warning.trim().is_empty())
    {
        errors.push("At least one Archive Warning is required.".to_string());
    }
    if input.language_id.trim().is_empty() {
        errors.push("Language is required.".to_string());
    }
    if input.pseud_id.trim().is_empty() {
        errors.push("A creator pseud is required.".to_string());
    }
    if input.summary.chars().count() > SUMMARY_MAX {
        errors.push(format!("Summary must be at most {SUMMARY_MAX} characters."));
    }
    if input.notes.chars().count() > NOTES_MAX {
        errors.push(format!("Notes must be at most {NOTES_MAX} characters."));
    }
    for (label, tags) in [
        ("Fandom", &input.fandom),
        ("Relationship", &input.relationships),
        ("Character", &input.characters),
        ("Additional Tags", &input.additional_tags),
    ] {
        for tag in tags.split(',') {
            let tag = tag.trim();
            if tag.chars().count() > TAG_MAX {
                errors.push(format!(
                    "Each {label} tag must be at most {TAG_MAX} characters (\"{}\").",
                    shortened(tag)
                ));
            }
        }
    }
    let user_defined = count_tags(&input.fandom)
        + count_tags(&input.relationships)
        + count_tags(&input.characters)
        + count_tags(&input.additional_tags);
    if user_defined > USER_DEFINED_TAGS_MAX {
        errors.push(format!(
            "Fandom, relationship, character and additional tags may not add up to more than \
             {USER_DEFINED_TAGS_MAX} (you have {user_defined})."
        ));
    }
    let content_len = input.content.trim().chars().count();
    if content_len < CONTENT_MIN {
        errors.push(format!(
            "Work Text must be at least {CONTENT_MIN} characters long."
        ));
    } else if input.content.chars().count() > CONTENT_MAX {
        errors.push(format!(
            "Work Text must be at most {CONTENT_MAX} characters long."
        ));
    }
    if input.chapter_title.chars().count() > TITLE_MAX {
        errors.push(format!(
            "Chapter Title must be at most {TITLE_MAX} characters."
        ));
    }
    errors
}

/// Local validation for editing an existing work's metadata.
pub fn validate_work_edit(fields: &WorkEditPrefill) -> Vec<String> {
    let mut errors = Vec::new();
    if fields.title.trim().is_empty() {
        errors.push("Work Title is required.".to_string());
    } else if fields.title.chars().count() > TITLE_MAX {
        errors.push(format!(
            "Work Title must be at most {TITLE_MAX} characters."
        ));
    }
    if fields.rating.trim().is_empty() {
        errors.push("Rating is required.".to_string());
    }
    if fields.warnings.is_empty() {
        errors.push("Archive Warning is required.".to_string());
    }
    if fields.fandom.trim().is_empty() {
        errors.push("Fandoms is required.".to_string());
    }
    if fields.language_id.trim().is_empty() {
        errors.push("Language is required.".to_string());
    }
    if fields.summary.chars().count() > SUMMARY_MAX {
        errors.push(format!("Summary must be at most {SUMMARY_MAX} characters."));
    }
    if fields.notes.chars().count() > NOTES_MAX {
        errors.push(format!("Notes must be at most {NOTES_MAX} characters."));
    }
    if fields.endnotes.chars().count() > NOTES_MAX {
        errors.push(format!("End Notes must be at most {NOTES_MAX} characters."));
    }
    for (label, value) in [
        ("Fandoms", fields.fandom.as_str()),
        ("Relationships", fields.relationships.as_str()),
        ("Characters", fields.characters.as_str()),
        ("Additional Tags", fields.additional_tags.as_str()),
    ] {
        let tags: Vec<&str> = value
            .split(',')
            .map(str::trim)
            .filter(|tag| !tag.is_empty())
            .collect();
        if tags.iter().any(|tag| tag.chars().count() > TAG_MAX) {
            errors.push(format!(
                "Each {label} tag must be at most {TAG_MAX} characters."
            ));
        }
    }
    let tag_count = [
        fields.fandom.as_str(),
        fields.relationships.as_str(),
        fields.characters.as_str(),
        fields.additional_tags.as_str(),
    ]
    .iter()
    .flat_map(|value| value.split(','))
    .map(str::trim)
    .filter(|tag| !tag.is_empty())
    .count();
    if tag_count > USER_DEFINED_TAGS_MAX {
        errors.push(format!(
            "Fandom, relationship, character and additional tags together may not exceed {USER_DEFINED_TAGS_MAX}."
        ));
    }
    errors
}

fn options(form: ElementRef<'_>, selector: &Selector) -> Vec<Choice> {
    form.select(selector)
        .filter_map(|option| {
            let value = option.value().attr("value")?.trim().to_string();
            let label = collapse_text(&option);
            Some(Choice {
                selected: option.value().attr("selected").is_some(),
                value,
                label,
            })
        })
        .collect()
}

fn checkbox_values(form: ElementRef<'_>, selector: &Selector) -> Vec<Choice> {
    form.select(selector)
        .filter_map(|input| {
            let value = input.value().attr("value")?.trim().to_string();
            if value.is_empty() {
                return None;
            }
            Some(Choice {
                label: value.clone(),
                value,
                selected: input.value().attr("checked").is_some(),
            })
        })
        .collect()
}

fn attr_value(form: ElementRef<'_>, selector: &str) -> String {
    let Ok(selector) = css(selector) else {
        return String::new();
    };
    form.select(&selector)
        .next()
        .and_then(|node| node.value().attr("value"))
        .unwrap_or_default()
        .to_string()
}

fn selected_value(form: ElementRef<'_>, selector: &str) -> String {
    let Ok(selector) = css(selector) else {
        return String::new();
    };
    let Ok(option_selector) = css("option[selected]") else {
        return String::new();
    };
    form.select(&selector)
        .next()
        .and_then(|node| {
            node.select(&option_selector)
                .next()
                .and_then(|option| option.value().attr("value"))
                .map(str::to_string)
        })
        .unwrap_or_default()
}

fn textarea_value(form: ElementRef<'_>, selector: &str) -> String {
    form.select(&match css(selector) {
        Ok(sel) => sel,
        Err(_) => return String::new(),
    })
    .next()
    .map(|node| node.text().collect::<String>())
    .unwrap_or_default()
}

fn count_tags(tags: &str) -> usize {
    tags.split(',').filter(|tag| !tag.trim().is_empty()).count()
}

fn shortened(tag: &str) -> String {
    let mut out: String = tag.chars().take(40).collect();
    if tag.chars().count() > 40 {
        out.push('…');
    }
    out
}

struct Selectors {
    form: Selector,
    rating_options: Selector,
    warning_boxes: Selector,
    category_boxes: Selector,
    language_options: Selector,
    author_ids: Selector,
    author_selections: Selector,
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
        form: css("#work-form")?,
        rating_options: css(r#"select[name="work[rating_string]"] option"#)?,
        warning_boxes: css(r#"input[name="work[archive_warning_strings][]"]"#)?,
        category_boxes: css(r#"input[name="work[category_strings][]"]"#)?,
        language_options: css(r#"select[name="work[language_id]"] option"#)?,
        author_ids: css(r#"input[name="work[author_attributes][ids][]"]"#)?,
        author_selections: css(r#"select[name="work[author_attributes][ids][]"] option"#)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn valid_input() -> WorkDraftInput {
        WorkDraftInput {
            title: "A Test Fic".into(),
            pseud_id: "111".into(),
            rating: "General Audiences".into(),
            warnings: vec!["No Archive Warnings Apply".into()],
            fandom: "Test Fandom".into(),
            language_id: "1".into(),
            content: "The lighthouse keeper counted every ship.".into(),
            ..WorkDraftInput::default()
        }
    }

    #[test]
    fn validates_work_input_against_ao3_limits() {
        assert!(validate_work_input(&valid_input()).is_empty());

        let mut blank = valid_input();
        blank.title = "   ".into();
        blank.fandom.clear();
        blank.rating.clear();
        blank.warnings.clear();
        blank.language_id.clear();
        blank.content = "short".into();
        let errors = validate_work_input(&blank);
        for needle in [
            "Work Title is required",
            "Fandoms is required",
            "Rating is required",
            "Archive Warning is required",
            "Language is required",
            "at least 10 characters",
        ] {
            assert!(
                errors.iter().any(|error| error.contains(needle)),
                "missing {needle}: {errors:?}"
            );
        }

        let mut over_limit = valid_input();
        over_limit.title = "x".repeat(TITLE_MAX + 1);
        over_limit.summary = "y".repeat(SUMMARY_MAX + 1);
        over_limit.additional_tags = (0..80)
            .map(|n| format!("tag{n}"))
            .collect::<Vec<_>>()
            .join(",");
        let errors = validate_work_input(&over_limit);
        assert!(errors.iter().any(|error| error.contains("Work Title")));
        assert!(errors.iter().any(|error| error.contains("Summary")));
        assert!(errors.iter().any(|error| error.contains("may not add up")));
    }

    #[test]
    fn parses_new_and_edit_work_forms_and_fails_closed() {
        let html = r#"
        <html><body>
          <form id="work-form">
            <input name="work[title]" value="Clockwork Ferry" />
            <select name="work[rating_string]">
              <option value="General Audiences" selected="selected">General Audiences</option>
              <option value="Mature">Mature</option>
            </select>
            <input type="checkbox" name="work[archive_warning_strings][]" value="No Archive Warnings Apply" checked="checked" />
            <input type="checkbox" name="work[category_strings][]" value="Gen" checked="checked" />
            <input name="work[fandom_string]" value="Original Work" />
            <select name="work[language_id]">
              <option value="1" selected="selected">English</option>
            </select>
            <select name="work[author_attributes][ids][]">
              <option value="111" selected="selected">Alice</option>
            </select>
            <textarea name="work[summary]">A short summary.</textarea>
          </form>
        </body></html>
        "#;
        let opts = parse_new_work_form(html).unwrap();
        assert_eq!(opts.ratings.len(), 2);
        assert_eq!(opts.default_language().unwrap().value, "1");
        assert_eq!(opts.default_pseud().unwrap().label, "Alice");

        let prefill = parse_edit_work_form(html).unwrap();
        assert_eq!(prefill.title, "Clockwork Ferry");
        assert_eq!(prefill.rating, "General Audiences");
        assert_eq!(prefill.warnings, vec!["No Archive Warnings Apply"]);
        assert_eq!(prefill.summary, "A short summary.");
        assert!(validate_work_edit(&prefill).is_empty());

        assert!(parse_new_work_form("<html><body>login</body></html>").is_err());
        assert!(parse_edit_work_form("<html><body>login</body></html>").is_err());
    }
}
