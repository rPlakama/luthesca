//! Parser for `/users/:login/pseuds`.

use scraper::{Html, Selector};
use serde::{Deserialize, Serialize};

use crate::error::{Ao3Error, Result};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pseud {
    pub id: i64,
    pub name: String,
}

pub fn parse_pseuds(html: &str) -> Vec<Pseud> {
    let doc = Html::parse_document(html);
    let Ok(block_selector) = Selector::parse("li.user.pseud") else {
        return Vec::new();
    };
    let Ok(anchor_selector) = Selector::parse("h4 a[href*='/pseuds/']") else {
        return Vec::new();
    };

    let mut pseuds = Vec::new();
    for block in doc.select(&block_selector) {
        for anchor in block.select(&anchor_selector) {
            let Some(href) = anchor.value().attr("href") else {
                continue;
            };
            let Some(id) = pseud_id_from_href(href) else {
                continue;
            };
            let name = anchor.text().collect::<String>().trim().to_string();
            if !name.is_empty() {
                pseuds.push(Pseud { id, name });
            }
        }
    }

    if pseuds.is_empty()
        && let Ok(any_anchor) = Selector::parse("a[href*='/pseuds/']")
    {
        for anchor in doc.select(&any_anchor) {
            let Some(id) = anchor.value().attr("href").and_then(pseud_id_from_href) else {
                continue;
            };
            let name = anchor.text().collect::<String>().trim().to_string();
            if !name.is_empty() {
                pseuds.push(Pseud { id, name });
            }
        }
    }
    pseuds
}

pub fn default_pseud(html: &str) -> Option<Pseud> {
    let doc = Html::parse_document(html);
    let block_selector = Selector::parse("li.user.pseud").ok()?;
    let anchor_selector = Selector::parse("h4 a[href*='/pseuds/']").ok()?;
    let current_selector = Selector::parse("span.current").ok()?;

    if let Some(block) = doc
        .select(&block_selector)
        .find(|block| block.select(&current_selector).next().is_some())
    {
        for anchor in block.select(&anchor_selector) {
            if let Some(id) = anchor.value().attr("href").and_then(pseud_id_from_href) {
                let name = anchor.text().collect::<String>().trim().to_string();
                if !name.is_empty() {
                    return Some(Pseud { id, name });
                }
            }
        }
    }
    parse_pseuds(html).into_iter().next()
}

pub fn pseud_id_from_href(href: &str) -> Option<i64> {
    super::html::extract_digits_after(href, "/pseuds/")?
        .parse::<i64>()
        .ok()
}

pub fn ensure_pseuds_page(html: &str) -> Result<()> {
    if html.contains("class=\"pseud index") || html.contains("/pseuds/") {
        Ok(())
    } else {
        Err(Ao3Error::UpstreamChanged(
            "pseuds page did not look like the AO3 pseud index".into(),
        ))
    }
}
