//! Parser for the signed-in author's works index:
//! `GET /users/:login/works` (posted) and `GET /users/:login/works/drafts`.

use scraper::{ElementRef, Html, Selector};
use serde::{Deserialize, Serialize};

use super::html::collapse_text;
use super::lists::parse_max_page;
use super::search::{LiveWork, parse_work_element};

/// One work on the author's own works or drafts page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MyWorkItem {
    pub work: LiveWork,
    pub draft: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MyWorksPage {
    pub items: Vec<MyWorkItem>,
    pub total_pages: i64,
}

/// Parses one page of the author's posted works index (`GET /users/:login/works`).
///
/// Returns `None` when the page has no work list at all (login wall, challenge,
/// or layout drift).
pub fn parse_my_works(html: &str) -> Option<MyWorksPage> {
    let doc = Html::parse_document(html);
    let list = Selector::parse(
        "ol.work.index.group > li.work.blurb.group, ul.work.index.group > li.work.blurb.group",
    )
    .ok()?;
    let mut items = Vec::new();
    let mut saw_list = false;
    for element in doc.select(&list) {
        saw_list = true;
        let work = parse_work_element(&element).ok()?;
        items.push(MyWorkItem {
            draft: is_draft(&element),
            work,
        });
    }
    if !saw_list
        && !(html.contains("work index group")
            && (html.contains("My Works") || html.contains("Works by") || html.contains("Drafts")))
    {
        return None;
    }
    Some(MyWorksPage {
        items,
        total_pages: parse_max_page(&doc),
    })
}

/// Parses one page of the author's drafts index (`GET /users/:login/works/drafts`).
pub fn parse_my_drafts(html: &str) -> Option<MyWorksPage> {
    let mut page = parse_my_works(html)?;
    for item in &mut page.items {
        item.draft = true;
    }
    Some(page)
}

fn is_draft(element: &ElementRef<'_>) -> bool {
    if let Ok(selector) = Selector::parse("ul.actions a[href*='/post_draft']")
        && element.select(&selector).next().is_some()
    {
        return true;
    }
    if let Ok(selector) = Selector::parse("p.caution.notice")
        && let Some(notice) = element.select(&selector).next()
        && collapse_text(&notice).to_lowercase().contains("draft")
    {
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_my_works_and_drafts_with_flags_and_pagination() {
        let works_html = r#"
        <html><body>
          <h2>Works by alice</h2>
          <ol class="work index group">
            <li id="work_7701" class="work blurb group">
              <div class="header module">
                <h4 class="heading">
                  <a href="/works/7701">Clockwork Ferry</a>
                  by <a rel="author" href="/users/alice">alice</a>
                </h4>
                <h5 class="fandoms heading"><a class="tag">Original Work</a></h5>
                <p class="datetime">12 Jan 2025</p>
              </div>
              <dl class="stats">
                <dd class="words">3,456</dd>
                <dd class="chapters">2/2</dd>
                <dd class="kudos"><a>17</a></dd>
              </dl>
            </li>
          </ol>
          <ol class="pagination">
            <li><span class="current">1</span></li>
            <li><a href="?page=3">3</a></li>
          </ol>
        </body></html>
        "#;
        let page = parse_my_works(works_html).unwrap();
        assert_eq!(page.total_pages, 3);
        assert_eq!(page.items.len(), 1);
        assert!(!page.items[0].draft);
        assert_eq!(page.items[0].work.ao3_id, "7701");
        assert_eq!(page.items[0].work.words, Some(3_456));

        let drafts_html = r#"
        <html><body>
          <h2>Drafts</h2>
          <ul class="work index group">
            <li id="work_8801" class="work blurb group">
              <div class="header module">
                <h4 class="heading"><a href="/works/8801">Unposted Story</a></h4>
                <h5 class="fandoms heading"><a class="tag">Test Fandom</a></h5>
                <p class="datetime">15 Jan 2025</p>
              </div>
              <p class="caution notice">This work is a draft and will be deleted.</p>
              <ul class="actions">
                <li><a href="/works/8801/post_draft">Post Draft</a></li>
              </ul>
            </li>
          </ul>
        </body></html>
        "#;
        let drafts = parse_my_drafts(drafts_html).unwrap();
        assert_eq!(drafts.items.len(), 1);
        assert!(drafts.items[0].draft);
        assert_eq!(drafts.items[0].work.ao3_id, "8801");

        assert!(
            parse_my_works("<html><body><div id=\"login\">Log in</div></body></html>").is_none()
        );
    }
}
