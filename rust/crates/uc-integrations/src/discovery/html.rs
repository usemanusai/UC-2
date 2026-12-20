//! HTML fallback path for discovery: page fetch and DOM element extraction.
//!
//! Port of `_fetch_page_html`, `_extract_dom_elements`, and `_extract_attr`.
//! The regex extraction is the bridge's own trade-off: it needs no browser, but
//! only sees server-rendered markup and caps the element list at
//! [`PAGE_HTML_ELEMENT_LIMIT`]. The agent-browser path has no such cap and is
//! preferred whenever it is available.

use std::sync::OnceLock;

use regex::Regex;
use serde_json::{json, Value};

/// Maximum interactive elements the HTML fallback forwards to the model.
pub const PAGE_HTML_ELEMENT_LIMIT: usize = 150;

/// User agent the Python fetcher sends.
pub const FETCH_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/148.0.0.0 Safari/537.36";
/// Timeout for the page fetch.
pub const FETCH_TIMEOUT_SECS: u64 = 30;

/// Fetch the target page HTML, returning an empty string on any failure.
///
/// The caller falls back to URL-only context in that case, exactly like the
/// Python helper, which never propagates a fetch error.
pub async fn fetch_page_html(target_url: &str, log: &dyn Fn(&str)) -> String {
    log("[Bridge] Fetching page HTML...");
    let client = match reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(FETCH_TIMEOUT_SECS))
        .build()
    {
        Ok(client) => client,
        Err(error) => {
            log(&format!(
                "[Bridge] HTML fetch failed: {error}. AI will work from URL context only."
            ));
            return String::new();
        }
    };
    let result = client
        .get(target_url)
        .header("User-Agent", FETCH_USER_AGENT)
        .header(
            "Accept",
            "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
        )
        .header("Accept-Language", "en-US,en;q=0.9")
        .send()
        .await;

    match result {
        Ok(response) => match response.status().is_success() {
            true => {
                let status = response.status().as_u16();
                match response.text().await {
                    Ok(html) => {
                        log(&format!(
                            "[Bridge] Fetched {} chars of HTML (status {status}).",
                            html.chars().count()
                        ));
                        html
                    }
                    Err(error) => {
                        log(&format!(
                            "[Bridge] HTML fetch failed: {error}. AI will work from URL context only."
                        ));
                        String::new()
                    }
                }
            }
            false => {
                let status = response.status();
                log(&format!(
                    "[Bridge] HTML fetch failed: HTTP {status}. AI will work from URL context only."
                ));
                String::new()
            }
        },
        Err(error) => {
            log(&format!(
                "[Bridge] HTML fetch failed: {error}. AI will work from URL context only."
            ));
            String::new()
        }
    }
}

/// Extract one attribute value from an attribute string.
///
/// Matches `name="value"` and `name='value'`, case-insensitively, and returns an
/// empty string when the attribute is absent.
pub fn extract_attr(attrs: &str, name: &str) -> String {
    let pattern = format!(r#"(?i){}\s*=\s*["']([^"']*)["']"#, regex::escape(name));
    match Regex::new(&pattern) {
        Ok(regex) => regex
            .captures(attrs)
            .and_then(|captures| captures.get(1))
            .map(|value| value.as_str().to_string())
            .unwrap_or_default(),
        Err(_) => String::new(),
    }
}

struct ElementRegexes {
    input: Regex,
    button: Regex,
    link: Regex,
    form: Regex,
    select: Regex,
    error_container: Regex,
    tags: Regex,
}

fn regexes() -> &'static ElementRegexes {
    static REGEXES: OnceLock<ElementRegexes> = OnceLock::new();
    REGEXES.get_or_init(|| ElementRegexes {
        input: Regex::new(r"(?is)<input\b([^>]*)/?>").expect("input regex"),
        button: Regex::new(r"(?is)<button\b([^>]*)>(.*?)</button>").expect("button regex"),
        link: Regex::new(r"(?is)<a\b([^>]*)>(.*?)</a>").expect("link regex"),
        form: Regex::new(r"(?is)<form\b([^>]*)>").expect("form regex"),
        select: Regex::new(r"(?is)<select\b([^>]*)>").expect("select regex"),
        error_container: Regex::new(
            r"(?is)<(?:div|span|p|label|section)\b([^>]*(?:error|alert|danger|warning|invalid|captcha|fail|wrong|incorrect)[^>]*)>(.*?)</(?:div|span|p|label|section)>",
        )
        .expect("error container regex"),
        tags: Regex::new(r"<[^>]+>").expect("tag regex"),
    })
}

fn inner_text(regexes: &ElementRegexes, fragment: &str, limit: usize) -> String {
    let stripped = regexes.tags.replace_all(fragment, "").trim().to_string();
    stripped.chars().take(limit).collect()
}

fn truncated(text: &str) -> String {
    text.chars().take(300).collect()
}

/// Extract interactive DOM elements from raw HTML.
///
/// Order matches the Python helper — inputs, buttons, button-like links, forms,
/// selects, error containers — and the result is capped at
/// [`PAGE_HTML_ELEMENT_LIMIT`].
pub fn extract_dom_elements(html: &str) -> Vec<Value> {
    let regexes = regexes();
    let mut elements: Vec<Value> = Vec::new();

    for captures in regexes.input.captures_iter(html) {
        let full = captures.get(0).map(|m| m.as_str()).unwrap_or_default();
        let attrs = captures.get(1).map(|m| m.as_str()).unwrap_or_default();
        let input_type = extract_attr(attrs, "type");
        elements.push(json!({
            "tag": "INPUT",
            "id": extract_attr(attrs, "id"),
            "name": extract_attr(attrs, "name"),
            "type": if input_type.is_empty() { "text".to_string() } else { input_type },
            "class": extract_attr(attrs, "class"),
            "placeholder": extract_attr(attrs, "placeholder"),
            "outerHTML": truncated(full),
        }));
    }

    for captures in regexes.button.captures_iter(html) {
        let full = captures.get(0).map(|m| m.as_str()).unwrap_or_default();
        let attrs = captures.get(1).map(|m| m.as_str()).unwrap_or_default();
        let inner = captures.get(2).map(|m| m.as_str()).unwrap_or_default();
        let button_type = extract_attr(attrs, "type");
        elements.push(json!({
            "tag": "BUTTON",
            "id": extract_attr(attrs, "id"),
            "name": extract_attr(attrs, "name"),
            "type": if button_type.is_empty() { "submit".to_string() } else { button_type },
            "class": extract_attr(attrs, "class"),
            "text": inner_text(regexes, inner, 100),
            "outerHTML": truncated(full),
        }));
    }

    for captures in regexes.link.captures_iter(html) {
        let full = captures.get(0).map(|m| m.as_str()).unwrap_or_default();
        let attrs = captures.get(1).map(|m| m.as_str()).unwrap_or_default();
        let class = extract_attr(attrs, "class");
        let role = extract_attr(attrs, "role");
        let class_lower = class.to_lowercase();
        if !class_lower.contains("btn")
            && !class_lower.contains("button")
            && role.to_lowercase() != "button"
        {
            continue;
        }
        let inner = captures.get(2).map(|m| m.as_str()).unwrap_or_default();
        elements.push(json!({
            "tag": "A",
            "id": extract_attr(attrs, "id"),
            "class": class,
            "role": role,
            "text": inner_text(regexes, inner, 100),
            "outerHTML": truncated(full),
        }));
    }

    for captures in regexes.form.captures_iter(html) {
        let full = captures.get(0).map(|m| m.as_str()).unwrap_or_default();
        let attrs = captures.get(1).map(|m| m.as_str()).unwrap_or_default();
        elements.push(json!({
            "tag": "FORM",
            "id": extract_attr(attrs, "id"),
            "action": extract_attr(attrs, "action"),
            "method": extract_attr(attrs, "method"),
            "class": extract_attr(attrs, "class"),
            "outerHTML": truncated(full),
        }));
    }

    for captures in regexes.select.captures_iter(html) {
        let full = captures.get(0).map(|m| m.as_str()).unwrap_or_default();
        let attrs = captures.get(1).map(|m| m.as_str()).unwrap_or_default();
        elements.push(json!({
            "tag": "SELECT",
            "id": extract_attr(attrs, "id"),
            "name": extract_attr(attrs, "name"),
            "class": extract_attr(attrs, "class"),
            "outerHTML": truncated(full),
        }));
    }

    for captures in regexes.error_container.captures_iter(html) {
        let full = captures.get(0).map(|m| m.as_str()).unwrap_or_default();
        let attrs = captures.get(1).map(|m| m.as_str()).unwrap_or_default();
        let inner = captures.get(2).map(|m| m.as_str()).unwrap_or_default();
        elements.push(json!({
            "tag": "ERROR_CONTAINER",
            "id": extract_attr(attrs, "id"),
            "class": extract_attr(attrs, "class"),
            "text": inner_text(regexes, inner, 200),
            "outerHTML": truncated(full),
        }));
    }

    elements.truncate(PAGE_HTML_ELEMENT_LIMIT);
    elements
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = r#"
        <html><body>
        <form id="login" action="/session" method="post" class="auth-form">
          <input id="email" name="email" type="email" class="u" placeholder="Email address">
          <input name="password" type="password" class="pw">
          <input name="remember" type="checkbox">
          <button id="go" class="btn primary">Log <b>in</b></button>
          <a class="btn-link" role="button" href="/help">Need <i>help</i>?</a>
          <a href="/plain">plain link</a>
          <select id="region" name="region" class="sel"><option>x</option></select>
          <div id="err" class="alert alert-danger">Wrong credentials</div>
        </form>
        </body></html>
    "#;

    #[test]
    fn extracts_every_element_kind_in_python_order() {
        let elements = extract_dom_elements(PAGE);
        let tags: Vec<&str> = elements
            .iter()
            .map(|element| element["tag"].as_str().unwrap_or_default())
            .collect();
        assert_eq!(
            tags,
            vec![
                "INPUT",
                "INPUT",
                "INPUT",
                "BUTTON",
                "A",
                "FORM",
                "SELECT",
                "ERROR_CONTAINER"
            ]
        );

        let email = &elements[0];
        assert_eq!(email["id"], "email");
        assert_eq!(email["name"], "email");
        assert_eq!(email["type"], "email");
        assert_eq!(email["placeholder"], "Email address");
        assert!(email["outerHTML"].as_str().unwrap().starts_with("<input"));

        assert_eq!(elements[2]["type"], "checkbox");
        assert_eq!(elements[3]["text"], "Log in");
        assert_eq!(elements[4]["text"], "Need help?");
        assert_eq!(elements[4]["role"], "button");
        assert_eq!(elements[5]["action"], "/session");
        assert_eq!(elements[5]["method"], "post");
        assert_eq!(elements[6]["name"], "region");
        assert_eq!(elements[7]["class"], "alert alert-danger");
        assert_eq!(elements[7]["text"], "Wrong credentials");
    }

    #[test]
    fn defaults_and_missing_attributes_match_the_reference() {
        let elements = extract_dom_elements("<input><button>Go</button>");
        assert_eq!(elements[0]["type"], "text");
        assert_eq!(elements[0]["id"], "");
        assert_eq!(elements[1]["type"], "submit");
    }

    #[test]
    fn extract_attr_handles_quotes_and_case() {
        assert_eq!(extract_attr(" ID=\"a\" name='b'", "id"), "a");
        assert_eq!(extract_attr(" ID=\"a\" name='b'", "NAME"), "b");
        assert_eq!(extract_attr("id = \"spaced\"", "id"), "spaced");
        assert_eq!(extract_attr("nothing", "id"), "");
    }

    #[test]
    fn element_list_is_capped_at_the_fallback_limit() {
        let html: String = (0..200)
            .map(|index| format!("<input id=\"f{index}\">"))
            .collect();
        let elements = extract_dom_elements(&html);
        assert_eq!(elements.len(), PAGE_HTML_ELEMENT_LIMIT);
    }

    #[test]
    fn outer_html_and_inner_text_are_truncated() {
        let long_text = "x".repeat(400);
        let html = format!("<button class=\"b\">{long_text}</button>");
        let elements = extract_dom_elements(&html);
        assert_eq!(elements[0]["text"].as_str().unwrap().chars().count(), 100);
        let outer = elements[0]["outerHTML"].as_str().unwrap();
        assert_eq!(outer.chars().count(), 300);
    }

    #[tokio::test]
    async fn fetch_decodes_the_declared_charset() {
        use crate::test_support::MockHttpServer;

        // "Привет" in windows-1251, declared by the Content-Type header.
        let body: Vec<u8> = vec![0xCF, 0xF0, 0xE8, 0xE2, 0xE5, 0xF2];
        let mut response = Vec::new();
        response.extend_from_slice(
            b"HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=windows-1251\r\nContent-Length: 6\r\nConnection: close\r\n\r\n",
        );
        response.extend_from_slice(&body);
        let server = MockHttpServer::start_raw_bytes(vec![response]).await;

        let log = |_message: &str| {};
        let html = fetch_page_html(&format!("{}/page", server.base_url()), &log).await;
        assert_eq!(html, "Привет");
    }

    #[tokio::test]
    async fn fetch_returns_empty_string_for_an_unreachable_host() {
        let messages = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = std::sync::Arc::clone(&messages);
        let log = move |message: &str| sink.lock().expect("lock").push(message.to_string());

        let html = fetch_page_html("http://127.0.0.1:1/nope", &log).await;
        assert!(html.is_empty());
        let messages = messages.lock().expect("lock");
        assert!(messages
            .iter()
            .any(|message| message.contains("HTML fetch failed")));
    }
}
