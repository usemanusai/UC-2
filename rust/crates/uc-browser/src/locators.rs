//! Frame-aware element location with render-time and topological fallbacks.
//!
//! Port of `_find_element_in_frames`, `_safe_find_element`,
//! `verify_element_render_time`, `_check_text_in_all_frames`,
//! `_check_outer_html_in_all_frames`, `html_to_dom_node`, and
//! `_ensure_browser_session`.
//!
//! Selenium returns `WebElement` handles that survive a frame switch. DevTools
//! gives each frame its own execution context instead, so a located element is
//! represented as the frame path plus the selector that matched there. Each
//! operation re-resolves the selector in that context.

use std::time::Duration;

use serde_json::{json, Value};

use uc_math::tda::{calculate_subtree_simhash, prune_dom_tree, zss_tree_edit_distance, DomNode};

use crate::page::{js_string, AutomationPage, LogLevel};

/// Risk score at or above which an element is treated as a honeypot.
pub const HONEYPOT_RISK: f64 = 0.6;

/// Polling interval used while waiting for an element.
pub const POLL_INTERVAL: Duration = Duration::from_millis(500);

/// Maximum tree-edit distance accepted by the topological fallback.
pub const MAX_TDA_DISTANCE: f64 = 10.0;

/// Maximum SimHash Hamming distance accepted before the exact TED runs.
pub const MAX_SIMHASH_DISTANCE: u32 = 25;

/// One frame in the document, addressed by its child index path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FramePath {
    /// Child indexes from the main frame, empty for the main frame itself.
    pub indexes: Vec<usize>,
    /// DevTools frame id.
    pub frame_id: String,
}

/// A selector that matched inside one frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Located {
    /// Frame the element lives in; `None` is the main frame.
    pub frame: Option<FramePath>,
    /// Selector that matched.
    pub selector: String,
}

impl Located {
    /// A selector in the main frame.
    pub fn main(selector: impl Into<String>) -> Self {
        Self {
            frame: None,
            selector: selector.into(),
        }
    }
}

/// Failure to resolve a selector in any frame.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{description} not found within {timeout_secs}s (selector: {selector}) in any frame")]
pub struct LocatorError {
    /// Human label for the element.
    pub description: String,
    /// Selector that was searched.
    pub selector: String,
    /// Timeout in seconds.
    pub timeout_secs: u64,
}

/// Render-time verdict for one element.
#[derive(Debug, Clone, PartialEq)]
pub struct RenderVerdict {
    /// Whether the element passed the honeypot checks.
    pub valid: bool,
    /// Accumulated risk score.
    pub risk: f64,
}

impl RenderVerdict {
    fn failed(risk: f64) -> Self {
        Self { valid: false, risk }
    }
}

/// Flatten the page frame tree into `(index path, frame id)` pairs in document order.
pub async fn frame_tree(page: &mut impl AutomationPage) -> Vec<FramePath> {
    let response = match page.cdp("Page.getFrameTree", json!({})).await {
        Ok(response) => response,
        Err(_) => return Vec::new(),
    };
    let mut paths = Vec::new();
    let Some(root) = response.get("frameTree") else {
        return paths;
    };
    if let Some(frame_id) = root
        .get("frame")
        .and_then(|frame| frame.get("id"))
        .and_then(Value::as_str)
    {
        paths.push(FramePath {
            indexes: Vec::new(),
            frame_id: frame_id.to_string(),
        });
    }
    let mut stack: Vec<(Vec<usize>, &Value)> = Vec::new();
    if let Some(children) = root.get("childFrames").and_then(Value::as_array) {
        for (index, child) in children.iter().enumerate() {
            stack.push((vec![index], child));
        }
    }
    while let Some((path, node)) = stack.pop() {
        let frame_id = node
            .get("frame")
            .and_then(|frame| frame.get("id"))
            .and_then(Value::as_str);
        if let Some(frame_id) = frame_id {
            paths.push(FramePath {
                indexes: path.clone(),
                frame_id: frame_id.to_string(),
            });
        }
        if let Some(children) = node.get("childFrames").and_then(Value::as_array) {
            for (index, child) in children.iter().enumerate() {
                let mut child_path = path.clone();
                child_path.push(index);
                stack.push((child_path, child));
            }
        }
    }
    paths.sort_by(|left, right| left.indexes.cmp(&right.indexes));
    paths
}

async fn eval_in(
    page: &mut impl AutomationPage,
    frame: Option<&FramePath>,
    script: &str,
) -> Result<Value, String> {
    let Some(frame) = frame else {
        return page.js(script).await;
    };
    let world = page
        .cdp(
            "Page.createIsolatedWorld",
            json!({"frameId": frame.frame_id, "worldName": "uc-locator"}),
        )
        .await?;
    let Some(context_id) = world.get("executionContextId").and_then(Value::as_i64) else {
        return Err("Page.createIsolatedWorld returned no context".to_string());
    };
    let response = page
        .cdp(
            "Runtime.evaluate",
            json!({
                "expression": script,
                "contextId": context_id,
                "returnByValue": true,
                "awaitPromise": true,
            }),
        )
        .await?;
    if response.get("exceptionDetails").is_some() {
        return Err("evaluation threw in frame".to_string());
    }
    Ok(response
        .get("result")
        .and_then(|result| result.get("value"))
        .cloned()
        .unwrap_or(Value::Null))
}

/// Search the main frame and then every subframe, depth first.
pub async fn find_in_frames(page: &mut impl AutomationPage, selector: &str) -> Option<Located> {
    if selector.is_empty() {
        return None;
    }
    let frames = frame_tree(page).await;
    let mut candidates: Vec<Option<FramePath>> = vec![None; 1];
    candidates.extend(
        frames
            .into_iter()
            .filter(|frame| !frame.indexes.is_empty())
            .map(Some),
    );
    for frame in candidates {
        let exists = eval_in(
            page,
            frame.as_ref(),
            &format!(
                "return document.querySelector({}) !== null;",
                js_string(selector)
            ),
        )
        .await
        .unwrap_or(Value::Bool(false));
        if exists == Value::Bool(true) {
            return Some(Located {
                frame,
                selector: selector.to_string(),
            });
        }
    }
    None
}

/// Poll for an element, then fall back to topological DOM matching.
///
/// Every attempt starts from the main frame, matching the reference's
/// `switch_to.default_content()` reset.
pub async fn safe_find(
    page: &mut impl AutomationPage,
    selector: &str,
    timeout: Duration,
    description: &str,
) -> Result<Located, LocatorError> {
    if selector.is_empty() {
        return Err(LocatorError {
            description: description.to_string(),
            selector: String::new(),
            timeout_secs: 0,
        });
    }
    let started = std::time::Instant::now();
    loop {
        if let Some(located) = find_in_frames(page, selector).await {
            let verdict = verify_render_time(page, &located, description).await;
            if verdict.valid {
                return Ok(located);
            }
            page.log(
                LogLevel::Warning,
                &format!(
                    "[RenderVerification] Element '{description}' failed validation (Risk: {:.2}). Skipping as honeypot/trap.",
                    verdict.risk
                ),
            );
        }
        if started.elapsed() > timeout {
            break;
        }
        page.pause(POLL_INTERVAL.as_millis() as u64).await;
    }

    if let Some(located) = topological_fallback(page, description, selector).await {
        let verdict = verify_render_time(page, &located, description).await;
        if verdict.valid {
            page.log(
                LogLevel::Info,
                &format!("[TDA] Located element '{description}' using Topological DOM Matching"),
            );
            return Ok(located);
        }
        page.log(
            LogLevel::Warning,
            &format!(
                "[RenderVerification] Topologically matched element '{description}' failed validation (Risk: {:.2}). Skipping.",
                verdict.risk
            ),
        );
    }

    page.log(
        LogLevel::Error,
        &format!(
            "[Element] Timeout: {description} not found within {}s (selector: {selector}) in any frame.",
            timeout.as_secs()
        ),
    );
    Err(LocatorError {
        description: description.to_string(),
        selector: selector.to_string(),
        timeout_secs: timeout.as_secs(),
    })
}

/// Candidate tags chosen for the topological fallback.
pub fn fallback_tags(description: &str, selector: &str) -> (Vec<&'static str>, DomNode) {
    let description = description.to_lowercase();
    let selector = selector.to_lowercase();
    let looks_like_input = ["input", "email", "username", "password", "user", "pwd"]
        .iter()
        .any(|needle| description.contains(needle))
        || selector.contains("in_sel");
    let looks_like_button = ["button", "submit", "btn", "click"]
        .iter()
        .any(|needle| description.contains(needle))
        || selector.contains("sub_sel");
    if looks_like_input {
        (vec!["input"], DomNode::new("INPUT", "", Vec::new()))
    } else if looks_like_button {
        (
            vec!["button", "input", "a"],
            DomNode::new("BUTTON", "", Vec::new()),
        )
    } else {
        (
            vec!["input", "button", "a", "div", "span"],
            DomNode::new("DIV", "", Vec::new()),
        )
    }
}

/// Locate the candidate whose pruned subtree is closest to the template.
pub async fn topological_fallback(
    page: &mut impl AutomationPage,
    description: &str,
    selector: &str,
) -> Option<Located> {
    let (tags, template) = fallback_tags(description, selector);
    let query = tags
        .iter()
        .map(|tag| tag.to_string())
        .collect::<Vec<_>>()
        .join(",");
    const PATH_JS: &str = r#"
(function(selector) {
    function cssPath(el) {
        if (!el || !el.tagName) return null;
        var parts = [];
        while (el && el.nodeType === 1 && el !== document.documentElement) {
            var part = el.tagName.toLowerCase();
            var parent = el.parentNode;
            if (parent) {
                var siblings = Array.prototype.filter.call(parent.children, function(child) {
                    return child.tagName === el.tagName;
                });
                if (siblings.length > 1) {
                    part += ':nth-of-type(' + (siblings.indexOf(el) + 1) + ')';
                }
            }
            parts.unshift(part);
            el = el.parentNode;
        }
        return parts.join(' > ');
    }
    var candidates = Array.prototype.slice.call(document.querySelectorAll(selector));
    return candidates
        .filter(function(el) { return el.getClientRects().length > 0; })
        .map(function(el) { return {html: el.outerHTML, path: cssPath(el)}; });
})(%SELECTOR%)
"#;
    let script = PATH_JS.replace("%SELECTOR%", &js_string(&query));
    let response = page.js(&script).await.ok()?;
    let entries = response.as_array()?;
    if entries.is_empty() {
        return None;
    }
    let target_pruned = prune_dom_tree(&template);
    let target_hash = target_pruned
        .as_ref()
        .map(calculate_subtree_simhash)
        .unwrap_or(0);

    let mut best: Option<(f64, String)> = None;
    for entry in entries {
        let Some(html) = entry.get("html").and_then(Value::as_str) else {
            continue;
        };
        let Some(path) = entry.get("path").and_then(Value::as_str) else {
            continue;
        };
        let node = html_to_dom_node(html);
        let Some(candidate_pruned) = prune_dom_tree(&node) else {
            continue;
        };
        let Some(target_pruned) = target_pruned.as_ref() else {
            continue;
        };
        let distance = (calculate_subtree_simhash(&candidate_pruned) ^ target_hash).count_ones();
        if distance > MAX_SIMHASH_DISTANCE {
            continue;
        }
        let edit = zss_tree_edit_distance(&candidate_pruned, target_pruned);
        if best
            .as_ref()
            .map(|(best_distance, _)| edit < *best_distance)
            .unwrap_or(true)
        {
            best = Some((edit, path.to_string()));
        }
    }
    match best {
        Some((distance, selector)) if distance < MAX_TDA_DISTANCE => Some(Located::main(selector)),
        _ => None,
    }
}

/// Render-time verification: display, size, stealth styles, and trap movement.
pub async fn verify_render_time(
    page: &mut impl AutomationPage,
    located: &Located,
    description: &str,
) -> RenderVerdict {
    const PROBE: &str = r#"
(function(selector) {
    var el = document.querySelector(selector);
    if (!el) return null;
    var style = window.getComputedStyle(el);
    var rect = el.getBoundingClientRect();
    var before = el.getBoundingClientRect();
    el.dispatchEvent(new MouseEvent('mouseover', {bubbles: true, cancelable: true}));
    var after = el.getBoundingClientRect();
    return {
        rectCount: el.getClientRects().length,
        width: Math.round(rect.width),
        height: Math.round(rect.height),
        x: Math.round(rect.left),
        y: Math.round(rect.top),
        opacity: style.opacity,
        display: style.display,
        visibility: style.visibility,
        left: el.style.left,
        top: el.style.top,
        textIndent: style.textIndent,
        mutated: Math.abs(before.width - after.width) > 5 || Math.abs(before.left - after.left) > 5
    };
})(%SELECTOR%)
"#;
    let script = PROBE.replace("%SELECTOR%", &js_string(&located.selector));
    let probe = match eval_in(page, located.frame.as_ref(), &script).await {
        Ok(value) => value,
        Err(error) => {
            page.log(
                LogLevel::Warning,
                &format!("[RenderVerification] Verification error for '{description}': {error}"),
            );
            return RenderVerdict {
                valid: true,
                risk: 0.0,
            };
        }
    };
    if probe.is_null() {
        return RenderVerdict::failed(1.0);
    }
    let number = |key: &str| probe.get(key).and_then(Value::as_f64).unwrap_or(0.0);
    let text = |key: &str| {
        probe
            .get(key)
            .map(|value| match value {
                Value::String(text) => text.clone(),
                other => other.to_string(),
            })
            .unwrap_or_default()
    };
    if number("rectCount") <= 0.0 {
        return RenderVerdict::failed(1.0);
    }
    let width = number("width");
    let height = number("height");
    if width <= 0.0 || height <= 0.0 {
        return RenderVerdict::failed(1.0);
    }

    let mut risk = 0.0;
    let opacity = text("opacity");
    let display = text("display");
    let visibility = text("visibility");
    if opacity == "0" || display == "none" || visibility == "hidden" {
        risk += 0.8;
    }
    let offscreen = ["left", "top", "textIndent"]
        .iter()
        .any(|key| text(key).contains("-999"));
    if offscreen {
        risk += 0.9;
    }
    if number("x") < 0.0 || number("y") < 0.0 {
        risk += 0.7;
    }
    if probe.get("mutated") == Some(&Value::Bool(true)) {
        risk += 0.5;
    }
    RenderVerdict {
        valid: risk < HONEYPOT_RISK,
        risk,
    }
}

/// True when `needle` appears in the source of the page or any subframe.
pub async fn text_in_all_frames(page: &mut impl AutomationPage, needle: &str) -> bool {
    if needle.is_empty() {
        return false;
    }
    let script = format!(
        "return String(document.documentElement ? document.documentElement.outerHTML : '').indexOf({}) !== -1;",
        js_string(needle)
    );
    search_all_frames(page, &script).await
}

/// True when any element in the page or a subframe has exactly `outer_html`.
pub async fn outer_html_in_all_frames(page: &mut impl AutomationPage, outer_html: &str) -> bool {
    if outer_html.is_empty() {
        return false;
    }
    let script = format!(
        r#"(function() {{
    var elems = document.getElementsByTagName('*');
    for (var i = 0; i < elems.length; i++) {{
        if (elems[i].outerHTML === {}) return true;
    }}
    return false;
}})()"#,
        js_string(outer_html)
    );
    search_all_frames(page, &script).await
}

async fn search_all_frames(page: &mut impl AutomationPage, script: &str) -> bool {
    let frames = frame_tree(page).await;
    let mut targets: Vec<Option<FramePath>> = vec![None];
    targets.extend(
        frames
            .into_iter()
            .filter(|frame| !frame.indexes.is_empty())
            .map(Some),
    );
    for target in targets {
        if eval_in(page, target.as_ref(), script).await == Ok(Value::Bool(true)) {
            return true;
        }
    }
    false
}

/// Bring the browser onto `website_link`, retrying up to `max_nav_retries` times.
///
/// Skips the navigation when the browser already sits on the target URL, which
/// the launcher does when it opens `start_url`, so injected cookies survive.
pub async fn ensure_session(
    page: &mut impl AutomationPage,
    website_link: &str,
    max_nav_retries: usize,
) -> bool {
    for attempt in 1..=max_nav_retries {
        let alive = page.js("return document.readyState;").await.is_ok();
        if !alive {
            page.log(
                LogLevel::Warning,
                &format!(
                    "[Session] Session probe failed on navigation attempt {attempt}/{max_nav_retries}: the tab did not answer."
                ),
            );
            if attempt < max_nav_retries {
                page.pause(3000).await;
                continue;
            }
            page.log(
                LogLevel::Error,
                &format!("[Session] All {max_nav_retries} navigation attempts failed."),
            );
            return false;
        }

        let current = match page.js("return String(location.href);").await {
            Ok(Value::String(url)) => url,
            _ => String::new(),
        };
        let target_prefix = website_link.split('*').next().unwrap_or(website_link);
        let already_there = !target_prefix.is_empty()
            && current.starts_with(target_prefix)
            && !current.contains("about:blank")
            && !current.contains("chrome://");
        if already_there && attempt == 1 {
            page.log(
                LogLevel::Info,
                &format!("[Session] Browser already on target URL: {current}. Skipping redundant navigation."),
            );
        } else if let Err(error) = page.go(website_link).await {
            page.log(
                LogLevel::Warning,
                &format!(
                    "[Session] Navigation error on attempt {attempt}/{max_nav_retries}: {error}"
                ),
            );
            if attempt < max_nav_retries {
                page.pause(3000).await;
                continue;
            }
            page.log(
                LogLevel::Error,
                &format!("[Session] All {max_nav_retries} navigation attempts failed."),
            );
            return false;
        }

        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        loop {
            match page.js("return document.readyState;").await {
                Ok(Value::String(state)) if state == "interactive" || state == "complete" => break,
                Ok(_) => page.pause(250).await,
                Err(_) => page.pause(250).await,
            }
            if std::time::Instant::now() > deadline {
                break;
            }
        }
        page.log(
            LogLevel::Info,
            &format!("Navigation to {website_link} succeeded (attempt {attempt})."),
        );
        return true;
    }
    false
}

/// Build a `DomNode` tree from an HTML fragment.
/// Deepest element nesting `html_to_dom_node` will build.
///
/// Blink stops descending past 512 open elements, so a page that nests deeper
/// behaves the same as it does in Chrome: the extra start tags are ignored.
/// The cap also bounds the recursion in the tree walks (`prune_dom_tree`,
/// `calculate_subtree_simhash`, the tree-edit distance) and in `Drop`, which
/// would otherwise overflow the stack on a hostile document.
pub const MAX_DOM_DEPTH: usize = 512;

pub fn html_to_dom_node(html: &str) -> DomNode {
    struct Arena {
        tag: String,
        text: String,
        children: Vec<usize>,
    }

    let mut arena = vec![Arena {
        tag: "!ROOT".to_string(),
        text: String::new(),
        children: Vec::new(),
    }];
    let mut stack = vec![0usize];

    for token in tokenize(html) {
        match token {
            Token::Start(name) => {
                // `stack` holds the sentinel root on top of the open elements, so
                // this leaves exactly `MAX_DOM_DEPTH` nested elements.
                if stack.len() > MAX_DOM_DEPTH {
                    continue;
                }
                arena.push(Arena {
                    tag: name.to_uppercase(),
                    text: String::new(),
                    children: Vec::new(),
                });
                let index = arena.len() - 1;
                if let Some(parent) = stack.last() {
                    arena[*parent].children.push(index);
                }
                stack.push(index);
            }
            Token::End => {
                if stack.len() > 1 {
                    stack.pop();
                }
            }
            Token::Text(text) => {
                if let Some(current) = stack.last() {
                    arena[*current].text.push_str(text.trim());
                }
            }
        }
    }

    fn convert(arena: &mut Vec<Arena>, index: usize) -> DomNode {
        let children: Vec<usize> = std::mem::take(&mut arena[index].children);
        let tag = arena[index].tag.clone();
        let text = arena[index].text.clone();
        DomNode::new(
            tag,
            text,
            children
                .into_iter()
                .map(|child| convert(arena, child))
                .collect(),
        )
    }

    if arena[0].children.is_empty() {
        return DomNode::new("DIV", "", Vec::new());
    }
    let first = arena[0].children[0];
    convert(&mut arena, first)
}

enum Token {
    Start(String),
    End,
    Text(String),
}

fn tokenize(html: &str) -> Vec<Token> {
    let bytes = html.as_bytes();
    let mut tokens = Vec::new();
    let mut index = 0;
    let mut text_start = 0;
    while index < bytes.len() {
        if bytes[index] != b'<' {
            index += 1;
            continue;
        }
        if text_start < index {
            tokens.push(Token::Text(html[text_start..index].to_string()));
        }
        let Some(close) = html[index..].find('>').map(|offset| index + offset) else {
            break;
        };
        let inner = html[index + 1..close].trim();
        if inner.starts_with('!') || inner.starts_with('?') {
            // Doctype or processing instruction.
        } else if inner.starts_with('/') {
            tokens.push(Token::End);
        } else if let Some(tag) = inner.split([' ', '\t', '\n', '\r', '/']).next() {
            if !tag.is_empty() {
                tokens.push(Token::Start(tag.to_lowercase()));
            }
        }
        index = close + 1;
        text_start = index;
    }
    if text_start < html.len() {
        tokens.push(Token::Text(html[text_start..].to_string()));
    }
    tokens
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::ScriptedPage;

    #[test]
    fn builds_dom_nodes_from_fragments() {
        let node =
            html_to_dom_node("<div id=a><span>hello</span><!-- c --><button>x</button></div>");
        assert_eq!(node.tag, "DIV");
        assert_eq!(node.children.len(), 2);
        assert_eq!(node.children[0].tag, "SPAN");
        assert_eq!(node.children[0].text, "hello");
        assert_eq!(node.children[1].tag, "BUTTON");
        assert_eq!(html_to_dom_node("").tag, "DIV");
    }

    #[test]
    fn nesting_stops_at_the_browser_cap() {
        let depth = MAX_DOM_DEPTH * 4;
        let mut html = String::with_capacity(depth * 11);
        for _ in 0..depth {
            html.push_str("<div>");
        }
        for _ in 0..depth {
            html.push_str("</div>");
        }
        let node = html_to_dom_node(&html);
        let mut measured = 1;
        let mut cursor = &node;
        while let Some(child) = cursor.children.first() {
            measured += 1;
            cursor = child;
        }
        assert_eq!(
            measured, MAX_DOM_DEPTH,
            "a document nested deeper than {MAX_DOM_DEPTH} is truncated where Blink truncates it"
        );
        let _ = calculate_subtree_simhash(&node);
        drop(node);
    }

    #[test]
    fn fallback_tags_follow_the_description() {
        let (tags, template) = fallback_tags("Email Input", "#email");
        assert_eq!(tags, vec!["input"]);
        assert_eq!(template.tag, "INPUT");

        let (tags, template) = fallback_tags("Submit Button", "#btn");
        assert_eq!(tags, vec!["button", "input", "a"]);
        assert_eq!(template.tag, "BUTTON");

        let (tags, template) = fallback_tags("Something else", "");
        assert_eq!(tags.len(), 5);
        assert_eq!(template.tag, "DIV");
    }

    #[tokio::test]
    async fn finds_the_main_frame_first_then_subframes() {
        let mut page = ScriptedPage::new();
        page.push_cdp(serde_json::json!({"frameTree": {
            "frame": {"id": "main"},
            "childFrames": [{"frame": {"id": "child"}}]
        }}));
        page.push_bool(false);
        page.push_cdp(serde_json::json!({"executionContextId": 7}));
        page.push_cdp(serde_json::json!({"result": {"value": true}}));
        let located = find_in_frames(&mut page, "#login").await.expect("located");
        assert_eq!(located.selector, "#login");
        assert_eq!(
            located.frame.as_ref().map(|frame| frame.frame_id.as_str()),
            Some("child")
        );
        let created = page
            .cdp_calls()
            .iter()
            .find(|(method, _)| method == "Page.createIsolatedWorld")
            .expect("isolated world");
        assert_eq!(created.1["frameId"], "child");
    }

    #[tokio::test]
    async fn render_check_flags_offscreen_and_trap_elements() {
        let mut page = ScriptedPage::new();
        page.push(serde_json::json!({
            "rectCount": 1, "width": 120, "height": 30, "x": 10, "y": 20,
            "opacity": "1", "display": "block", "visibility": "visible",
            "left": "", "top": "", "textIndent": "0px", "mutated": false
        }));
        let verdict = verify_render_time(&mut page, &Located::main("#a"), "login").await;
        assert!(verdict.valid);
        assert_eq!(verdict.risk, 0.0);

        let mut page = ScriptedPage::new();
        page.push(serde_json::json!({
            "rectCount": 1, "width": 120, "height": 30, "x": -999, "y": 20,
            "opacity": "0", "display": "block", "visibility": "visible",
            "left": "-999px", "top": "", "textIndent": "0px", "mutated": true
        }));
        let verdict = verify_render_time(&mut page, &Located::main("#a"), "login").await;
        assert!(!verdict.valid);
        assert!(
            (verdict.risk - 2.9).abs() < 0.001,
            "{risk}",
            risk = verdict.risk
        );
    }

    #[tokio::test]
    async fn hidden_elements_fail_immediately() {
        let mut page = ScriptedPage::new();
        page.push(serde_json::json!({"rectCount": 0, "width": 0, "height": 0}));
        let verdict = verify_render_time(&mut page, &Located::main("#a"), "login").await;
        assert_eq!(verdict, RenderVerdict::failed(1.0));
    }

    #[tokio::test]
    async fn safe_find_reports_a_timeout_with_the_reference_message() {
        let mut page = ScriptedPage::new();
        page.fallback(serde_json::json!({"frameTree": {"frame": {"id": "main"}}}));
        page.push_cdp(serde_json::json!({"frameTree": {"frame": {"id": "main"}}}));
        let error = safe_find(
            &mut page,
            "#missing",
            Duration::from_millis(1),
            "email field",
        )
        .await
        .expect_err("not found");
        assert_eq!(
            error.to_string(),
            "email field not found within 0s (selector: #missing) in any frame"
        );
        assert!(page
            .logs()
            .iter()
            .any(|line| line.contains("[Element] Timeout: email field")));
    }

    #[tokio::test]
    async fn text_and_outer_html_searches_cover_every_frame() {
        let mut page = ScriptedPage::new();
        page.push_cdp(serde_json::json!({"frameTree": {
            "frame": {"id": "main"},
            "childFrames": [{"frame": {"id": "child"}}]
        }}));
        page.push_bool(false);
        page.push_cdp(serde_json::json!({"executionContextId": 3}));
        page.push_cdp(serde_json::json!({"result": {"value": true}}));
        assert!(text_in_all_frames(&mut page, "Invalid password").await);

        let mut page = ScriptedPage::new();
        page.fallback(serde_json::json!({"frameTree": {"frame": {"id": "main"}}}));
        page.push_bool(false);
        page.push_bool(false);
        assert!(!outer_html_in_all_frames(&mut page, "<div>x</div>").await);
        assert!(!text_in_all_frames(&mut page, "").await);
    }

    #[tokio::test]
    async fn ensure_session_skips_navigation_when_already_there() {
        let mut page = ScriptedPage::new();
        page.push(serde_json::json!("complete"));
        page.push(serde_json::json!("https://example.test/login"));
        page.push(serde_json::json!("complete"));
        assert!(ensure_session(&mut page, "https://example.test", 3).await);
        assert!(page
            .logs()
            .iter()
            .any(|line| line.contains("Skipping redundant navigation")));
        assert!(page
            .cdp_calls()
            .iter()
            .all(|(method, _)| method != "Page.navigate"));
    }

    #[tokio::test]
    async fn ensure_session_navigates_when_on_another_page() {
        let mut page = ScriptedPage::new();
        page.push(serde_json::json!("complete"));
        page.push(serde_json::json!("about:blank"));
        page.push(serde_json::json!("interactive"));
        assert!(ensure_session(&mut page, "https://example.test", 3).await);
        assert!(page
            .cdp_calls()
            .iter()
            .any(|(method, params)| method == "Page.navigate"
                && params["url"] == "https://example.test"));
        assert!(page
            .logs()
            .iter()
            .any(|line| line.contains("succeeded (attempt 1)")));
    }
}
