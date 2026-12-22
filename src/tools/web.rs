//! Веб-тулы: поиск через DuckDuckGo (HTML) и чтение страницы.
//!
//! В Python были ddgs (backend duckduckgo) и trafilatura. Здесь то же
//! поведение, но на чистом Rust: scraper для разметки + свой экстрактор текста.

use rig_core::tool::{Tool, ToolContext};
use scraper::{Html, Selector};
use serde::Deserialize;
use serde_json::json;

use crate::text;

use super::ToolFail;

const BROWSER_UA: &str =
    "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0 Safari/537.36";

// ---------- парсинг поиска ----------

fn unwrap_href(href: &str) -> String {
    // DDG отдаёт редиректы вида //duckduckgo.com/l/?uddg=https%3A%2F%2Fexample.com&...
    let with_scheme = if let Some(rest) = href.strip_prefix("//") {
        format!("https://{rest}")
    } else {
        href.to_string()
    };
    if let Ok(url) = url::Url::parse(&with_scheme) {
        for (key, value) in url.query_pairs() {
            if key == "uddg" {
                return value.into_owned();
            }
        }
    }
    href.to_string()
}

pub fn parse_ddg_html(html: &str, selector_str: &str, max_results: usize) -> Vec<(String, String)> {
    let document = Html::parse_document(html);
    let Ok(selector) = Selector::parse(selector_str) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for element in document.select(&selector) {
        let Some(href) = element.value().attr("href") else {
            continue;
        };
        let url = unwrap_href(href);
        if url.is_empty() || url.contains("duckduckgo.com") {
            continue;
        }
        let title: String = element.text().collect::<String>().trim().to_string();
        out.push((title, url));
        if out.len() >= max_results {
            break;
        }
    }
    out
}

// ---------- извлечение текста страницы ----------

const SKIP_TAGS: &[&str] = &[
    "script", "style", "noscript", "header", "nav", "footer", "aside", "form", "button", "svg",
    "iframe", "select", "textarea", "input",
];
const BLOCK_TAGS: &[&str] = &[
    "p", "div", "section", "article", "main", "li", "tr", "h1", "h2", "h3", "h4", "h5", "h6",
    "blockquote", "pre", "td", "th", "table", "ul", "ol", "figure", "figcaption",
];

fn find_first<'a>(document: &'a Html, tag: &str) -> Option<scraper::ElementRef<'a>> {
    let selector = Selector::parse(tag).ok()?;
    document.select(&selector).next()
}

fn collect_lines(node: ego_tree::NodeRef<'_, scraper::Node>, lines: &mut Vec<String>, current: &mut String) {
    use scraper::Node;
    match node.value() {
        Node::Text(text) => {
            let collapsed = text.text.split_whitespace().collect::<Vec<_>>().join(" ");
            if !collapsed.is_empty() {
                if !current.is_empty() && !current.ends_with(' ') {
                    current.push(' ');
                }
                current.push_str(&collapsed);
            }
        }
        Node::Element(element) => {
            let name = element.name.local.as_str();
            if SKIP_TAGS.contains(&name) {
                return;
            }
            let is_block = BLOCK_TAGS.contains(&name);
            if name == "br" || is_block {
                flush(lines, current);
            }
            for child in node.children() {
                collect_lines(child, lines, current);
            }
            if is_block {
                flush(lines, current);
            }
        }
        _ => {
            for child in node.children() {
                collect_lines(child, lines, current);
            }
        }
    }
}

fn flush(lines: &mut Vec<String>, current: &mut String) {
    let trimmed = current.trim().to_string();
    if !trimmed.is_empty() {
        lines.push(trimmed);
    }
    current.clear();
}

/// Текстовое содержимое страницы: article/main (если есть), иначе body;
/// скрипты, навигация и формы вырезаются.
pub fn extract_text(html: &str) -> String {
    let document = Html::parse_document(html);
    let root = find_first(&document, "article")
        .or_else(|| find_first(&document, "main"))
        .or_else(|| find_first(&document, "body"));
    let Some(root) = root else {
        return String::new();
    };
    let mut lines = Vec::new();
    let mut current = String::new();
    collect_lines(*root, &mut lines, &mut current);
    flush(&mut lines, &mut current);
    lines.join("\n")
}

// ---------- search_web ----------

#[derive(Deserialize)]
pub struct SearchWebArgs {
    pub query: String,
    pub max_results: Option<i64>,
}

pub struct SearchWeb {
    pub http: reqwest::Client,
}

impl SearchWeb {
    async fn run(&self, query: &str, max_results: usize) -> Result<String, reqwest::Error> {
        // Как в Python: основной backend, при пустом результате — запасной.
        for (base, selector) in [
            ("https://html.duckduckgo.com/html/", "a.result__a"),
            ("https://lite.duckduckgo.com/lite/", "a.result-link"),
        ] {
            let response = self
                .http
                .get(base)
                .query(&[("q", query)])
                .header("User-Agent", BROWSER_UA)
                .timeout(std::time::Duration::from_secs(30))
                .send()
                .await?;
            if !response.status().is_success() {
                continue;
            }
            let html = response.text().await?;
            let results = parse_ddg_html(&html, selector, max_results);
            if !results.is_empty() {
                let lines: Vec<String> = results
                    .iter()
                    .enumerate()
                    .map(|(i, (title, url))| {
                        let title = if title.is_empty() { "Без названия".to_string() } else { title.clone() };
                        format!("{}. {}\nURL: {}", i + 1, title, url)
                    })
                    .collect();
                return Ok(lines.join("\n\n"));
            }
        }
        Ok("По запросу ничего не найдено.".to_string())
    }
}

impl Tool for SearchWeb {
    const NAME: &'static str = "search_web";
    type Error = ToolFail;
    type Args = SearchWebArgs;
    type Output = String;

    fn description(&self) -> String {
        "Поиск ссылок в интернете. Возвращает список заголовков и прямых URL. Используй короткие ключевые слова для запроса.".to_string()
    }

    fn parameters(&self) -> serde_json::Value {
        json!({
            "type": "object",
            "properties": {
                "query": { "type": "string" },
                "max_results": { "type": "integer", "default": 5 }
            },
            "required": ["query"]
        })
    }

    async fn call(&self, _context: &mut ToolContext, args: Self::Args) -> Result<Self::Output, Self::Error> {
        let max_results = args.max_results.unwrap_or(5).clamp(1, 50) as usize;
        match self.run(&args.query, max_results).await {
            Ok(text) => Ok(text),
            Err(e) => Ok(format!("Ошибка поиска: {e}")),
        }
    }
}

// ---------- fetch_url ----------

#[derive(Deserialize)]
pub struct FetchUrlArgs {
    pub url: String,
    pub max_chars: Option<usize>,
}

pub struct FetchUrl {
    pub http: reqwest::Client,
}

impl Tool for FetchUrl {
    const NAME: &'static str = "fetch_url";
    type Error = ToolFail;
    type Args = FetchUrlArgs;
    type Output = String;

    fn description(&self) -> String {
        "Загружает страницу по URL и читает её текстовое содержимое. Используй после search_web, выбрав наиболее подходящую ссылку.".to_string()
    }

    fn parameters(&self) -> serde_json::Value {
        json!({
            "type": "object",
            "properties": {
                "url": { "type": "string" },
                "max_chars": { "type": "integer", "default": 4000 }
            },
            "required": ["url"]
        })
    }

    async fn call(&self, _context: &mut ToolContext, args: Self::Args) -> Result<Self::Output, Self::Error> {
        let max_chars = args.max_chars.unwrap_or(4000);
        let response = match self
            .http
            .get(&args.url)
            .header("User-Agent", BROWSER_UA)
            .timeout(std::time::Duration::from_secs(30))
            .send()
            .await
        {
            Ok(response) => response,
            Err(e) => return Ok(format!("Ошибка при загрузке URL: {e}")),
        };
        if !response.status().is_success() {
            return Ok("Не удалось загрузить страницу.".to_string());
        }
        let html = match response.text().await {
            Ok(html) => html,
            Err(e) => return Ok(format!("Ошибка при загрузке URL: {e}")),
        };
        let text = extract_text(&html);
        if text.trim().is_empty() {
            return Ok("Не удалось извлечь полезный текст со страницы.".to_string());
        }
        Ok(text::truncate(&text, max_chars))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ddg_results_and_unwraps_redirects() {
        let html = r#"<html><body>
            <a class="result__a" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fexample.com%2Fpage&amp;rut=x">Заголовок</a>
            <a class="result__a" href="https://direct.example.org/a">Прямая</a>
            </body></html>"#;
        let results = parse_ddg_html(html, "a.result__a", 5);
        assert_eq!(results.len(), 2);
        assert_eq!(results[0], ("Заголовок".into(), "https://example.com/page".into()));
        assert_eq!(results[1].1, "https://direct.example.org/a");
    }

    #[test]
    fn extracts_article_text_without_nav() {
        let html = r#"<html><body>
            <header><nav>Меню сайта</nav></header>
            <article><h1>Новость</h1><p>Первый абзац.</p><p>Второй абзац.</p>
            <script>var secret = 1;</script></article>
            <footer>Подвал</footer>
            </body></html>"#;
        let text = extract_text(html);
        assert!(text.contains("Новость"), "{text}");
        assert!(text.contains("Первый абзац."), "{text}");
        assert!(text.contains("Второй абзац."), "{text}");
        assert!(!text.contains("Меню сайта"), "{text}");
        assert!(!text.contains("secret"), "{text}");
        assert!(!text.contains("Подвал"), "{text}");
    }
}
