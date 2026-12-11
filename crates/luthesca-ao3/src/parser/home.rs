//! Live AO3 home modules: favorite tags, news, read-later and unread inbox.
//!
//! One authenticated `GET /` renders all four modules. Parsing is best-effort:
//! a module absent from the page is simply empty.

use scraper::{ElementRef, Html, Selector};
use serde::{Deserialize, Serialize};

use super::html::collapse_text as text;
use super::search::{LiveWork, parse_work_element};

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HomeModules {
    pub favorites: Vec<String>,
    pub news: Vec<HomeNewsPost>,
    pub readings: Vec<HomeReading>,
    pub inbox: Vec<HomeMessage>,
    pub unread_inbox_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HomeNewsPost {
    pub title: String,
    pub href: Option<String>,
    pub meta: String,
    pub summary_html: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HomeReading {
    pub work: LiveWork,
    pub meta: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HomeMessage {
    pub byline: String,
    pub content_html: String,
    pub href: Option<String>,
}

pub fn parse_home(html: &str) -> HomeModules {
    let document = Html::parse_document(html);
    let mut modules = HomeModules::default();

    if let Ok(selector) = Selector::parse("div.favorite.module ul li a") {
        modules.favorites = document
            .select(&selector)
            .map(|node| text(&node))
            .filter(|value| !value.is_empty())
            .collect();
    }

    if let Ok(selector) = Selector::parse("div.latest.news.module li.post") {
        for node in document.select(&selector) {
            let title = select_one(&node, "h4.heading a")
                .map(|link| text(&link))
                .unwrap_or_default();
            if title.is_empty() {
                continue;
            }
            let href = select_one(&node, "h4.heading a")
                .and_then(|link| link.value().attr("href").map(str::to_string));
            let meta = select_one(&node, "p.meta")
                .map(|node| text(&node))
                .unwrap_or_default();
            let summary_html = select_one(&node, "blockquote.userstuff")
                .map(|node| node.inner_html())
                .unwrap_or_default();
            modules.news.push(HomeNewsPost {
                title,
                href,
                meta,
                summary_html,
            });
        }
    }

    if let Ok(selector) = Selector::parse("li.reading.work") {
        for node in document.select(&selector) {
            let Ok(work) = parse_work_element(&node) else {
                continue;
            };
            let meta = select_one(&node, "div.user.module h4.viewed")
                .map(|node| text(&node))
                .unwrap_or_default();
            modules.readings.push(HomeReading { work, meta });
        }
    }

    if let Ok(selector) = Selector::parse("div.latest.messages.module li.unread") {
        for node in document.select(&selector) {
            let byline = select_one(&node, "h4.heading.byline")
                .map(|node| text(&node))
                .unwrap_or_default();
            if byline.is_empty() {
                continue;
            }
            let content_html = select_one(&node, "blockquote.userstuff")
                .map(|node| node.inner_html())
                .unwrap_or_default();
            let href = select_one(&node, "h4.heading.byline a[href*=\"/works/\"]")
                .and_then(|link| link.value().attr("href").map(str::to_string));
            modules.inbox.push(HomeMessage {
                byline,
                content_html,
                href,
            });
        }
    }

    modules.unread_inbox_count = parse_inbox_count(&document).unwrap_or(modules.inbox.len());
    modules
}

fn parse_inbox_count(document: &Html) -> Option<usize> {
    let sel = Selector::parse("div.latest.messages.module h3.heading, a[href*='/inbox']").ok()?;
    for node in document.select(&sel) {
        let label = text(&node);
        if let Some(open) = label.find('(')
            && let Some(close) = label[open..].find(')')
        {
            let digits: String = label[open + 1..open + close]
                .chars()
                .filter(char::is_ascii_digit)
                .collect();
            if let Ok(count) = digits.parse::<usize>() {
                return Some(count);
            }
        }
    }
    None
}

fn select_one<'a>(node: &'a ElementRef<'a>, selector: &str) -> Option<ElementRef<'a>> {
    Selector::parse(selector)
        .ok()
        .and_then(|selector| node.select(&selector).next())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_home_modules_and_unread_count() {
        let html = r#"
        <html><body>
          <div class="favorite module">
            <ul>
              <li><a href="/tags/Slow%20Burn/works">Slow Burn</a></li>
              <li><a href="/tags/Fluff/works">Fluff</a></li>
            </ul>
          </div>
          <div class="latest news module">
            <ul>
              <li class="post">
                <h4 class="heading"><a href="/admin_posts/42">Release Notes</a></h4>
                <p class="meta">Published: 2025-05-01 Comments: 12</p>
                <blockquote class="userstuff"><p>New features deployed.</p></blockquote>
              </li>
            </ul>
          </div>
          <ol class="reading work index group">
            <li id="work_7737400" class="reading work blurb group">
              <div class="header module">
                <h4 class="heading">
                  <a href="/works/7737400">Harbor Lights</a>
                  by <a rel="author" href="/users/alice">alice</a>
                </h4>
                <h5 class="fandoms heading"><a class="tag">Original Work</a></h5>
                <p class="datetime">01 May 2025</p>
              </div>
              <div class="user module group">
                <h4 class="viewed heading">Last visited: 02 May 2025</h4>
              </div>
            </li>
          </ol>
          <div class="latest messages module">
            <h3 class="heading">Unread messages (3)</h3>
            <ul>
              <li class="unread comment">
                <h4 class="heading byline">
                  <a href="/users/bob">bob</a> on <a href="/works/12345/chapters/1">My Fic</a>
                </h4>
                <blockquote class="userstuff"><p>Loved this chapter!</p></blockquote>
              </li>
            </ul>
          </div>
        </body></html>
        "#;

        let modules = parse_home(html);
        assert_eq!(modules.favorites, vec!["Slow Burn", "Fluff"]);
        assert_eq!(modules.news.len(), 1);
        assert_eq!(modules.news[0].title, "Release Notes");
        assert_eq!(modules.news[0].href.as_deref(), Some("/admin_posts/42"));
        assert!(modules.news[0].summary_html.contains("New features"));
        assert_eq!(modules.readings.len(), 1);
        assert_eq!(modules.readings[0].work.ao3_id, "7737400");
        assert!(modules.readings[0].meta.contains("Last visited"));
        assert_eq!(modules.inbox.len(), 1);
        assert_eq!(modules.unread_inbox_count, 3);
        assert_eq!(
            modules.inbox[0].href.as_deref(),
            Some("/works/12345/chapters/1")
        );
    }
}
