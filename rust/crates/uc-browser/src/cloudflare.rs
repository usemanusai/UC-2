//! Click-based solver for Cloudflare Turnstile and interstitial challenges.
//!
//! Port of `engine/kernel/cloudflare_solver.py`. The reference branches five
//! ways (Selenium coordinate clicks, Playwright mouse clicks, a `driverless`
//! CDP path); every branch drives the same three actions, so the port keeps the
//! CDP strategy the reference calls "most reliable" and drops the driver-specific
//! duplicates:
//!
//! 1. detect the challenge from the title, the document source, and a
//!    shadow-DOM-piercing search for the Turnstile iframe;
//! 2. click inside the challenge frame through `Page.createIsolatedWorld`, which
//!    is how the reference bypasses cross-origin restrictions;
//! 3. fall back to a coordinate click at the checkbox offset inside the iframe.
//!
//! Everything runs through [`AutomationPage`], so the flow is testable with a
//! scripted page.

use std::time::Duration;

use serde_json::{json, Value};

use crate::page::AutomationPage;

/// Host serving the Turnstile widget.
pub const CHALLENGE_HOST: &str = "challenges.cloudflare.com";

/// Path fragment of the interstitial challenge platform.
pub const CHALLENGE_PATH: &str = "cdn-cgi/challenge-platform";

/// Title fragments that mark the interstitial page.
pub const INTERSTITIAL_TITLE_MARKERS: [&str; 2] = ["just a moment", "please wait"];

/// Source fragments that mark the interstitial page.
pub const INTERSTITIAL_SOURCE_MARKERS: [&str; 2] = ["cf-challenge-running", "cf-challenge"];

/// Source fragments that mark a Turnstile widget.
pub const TURNSTILE_SOURCE_MARKERS: [&str; 2] = ["challenges.cloudflare.com", "cf-turnstile"];

/// Targets searched for the Turnstile checkbox, in priority order.
pub const CHECKBOX_SELECTORS: [&str; 7] = [
    "input[type=\"checkbox\"]",
    "[role=\"checkbox\"]",
    "span.mark",
    ".mark",
    ".cb-lb",
    ".ctp-checkbox-label",
    "label",
];

/// Additional selector the Selenium coordinate path uses inside the frame.
pub const FRAME_SELECTORS: [&str; 5] = [
    "input[type=\"checkbox\"]",
    "span.mark",
    ".mark",
    ".cb-lb",
    "#challenge-stage",
];

/// Horizontal offset from the iframe's left edge to the checkbox.
pub const CLICK_X_OFFSET: f64 = 35.0;

/// Name of the isolated world the click is evaluated in.
pub const SOLVER_WORLD: &str = "turnstile_solver";

/// Deep search for the Turnstile iframe.
const IFRAME_SCRIPT: &str = r#"
(function() {
    var found = false;
    function collect(node) {
        if (!node || found) return;
        if (node.tagName === 'IFRAME') {
            var src = node.getAttribute('src') || '';
            if (src.indexOf('challenges.cloudflare.com') !== -1) {
                found = true;
                return;
            }
        }
        var shadow = node.shadowRoot;
        if (shadow) collect(shadow);
        var children = node.children || [];
        for (var i = 0; i < children.length; i++) collect(children[i]);
        if (node.querySelectorAll) {
            var all = node.querySelectorAll('*');
            for (var i = 0; i < all.length; i++) {
                if (all[i].shadowRoot) collect(all[i].shadowRoot);
            }
        }
    }
    collect(document);
    return found;
})()
"#;

/// Deep search returning the Turnstile iframe's viewport rectangle.
const IFRAME_RECT_SCRIPT: &str = r#"
(function() {
    var found = null;
    function collect(node) {
        if (!node || found) return;
        if (node.tagName === 'IFRAME') {
            var src = node.getAttribute('src') || '';
            if (src.indexOf('challenges.cloudflare.com') !== -1) {
                found = node;
                return;
            }
        }
        var shadow = node.shadowRoot;
        if (shadow) collect(shadow);
        var children = node.children || [];
        for (var i = 0; i < children.length; i++) collect(children[i]);
        if (node.querySelectorAll) {
            var all = node.querySelectorAll('*');
            for (var i = 0; i < all.length; i++) {
                if (all[i].shadowRoot) collect(all[i].shadowRoot);
            }
        }
    }
    collect(document);
    if (!found) return null;
    var r = found.getBoundingClientRect();
    return {x: r.left, y: r.top, width: r.width, height: r.height};
})()
"#;

/// Deep search for a checked Turnstile checkbox.
const CHECKBOX_CHECKED_SCRIPT: &str = r#"
(function() {
    var found = [];
    function collect(node) {
        if (!node) return;
        if (node.tagName === 'INPUT' && node.getAttribute('type') === 'checkbox') {
            found.push(node);
        }
        if (node.getAttribute && node.getAttribute('aria-checked') === 'true') {
            found.push(node);
        }
        var shadow = node.shadowRoot;
        if (shadow) collect(shadow);
        var children = node.children || [];
        for (var i = 0; i < children.length; i++) collect(children[i]);
        if (node.querySelectorAll) {
            var all = node.querySelectorAll('*');
            for (var i = 0; i < all.length; i++) {
                if (all[i].shadowRoot) collect(all[i].shadowRoot);
            }
        }
    }
    collect(document);
    for (var i = 0; i < found.length; i++) {
        if (found[i].checked || found[i].getAttribute('aria-checked') === 'true') return true;
    }
    return false;
})()
"#;

/// Click sequence run inside the challenge frame.
///
/// The reference dispatches the full pointer/mouse sequence rather than
/// `element.click()` alone, because Turnstile scoring looks at the event trail.
pub const FRAME_CLICK_SCRIPT: &str = r#"
(function() {
    var selectors = [
        'input[type="checkbox"]',
        '[role="checkbox"]',
        'span.mark', '.mark', '.cb-lb',
        '.ctp-checkbox-label',
        'label', '#challenge-stage'
    ];

    function findDeep(root, sel) {
        if (!root) return null;
        try {
            var el = root.querySelector(sel);
            if (el) return el;
        } catch(e) {}
        var all = root.querySelectorAll ? root.querySelectorAll('*') : [];
        for (var i = 0; i < all.length; i++) {
            if (all[i].shadowRoot) {
                var found = findDeep(all[i].shadowRoot, sel);
                if (found) return found;
            }
        }
        return null;
    }

    var target = null;
    for (var i = 0; i < selectors.length; i++) {
        target = findDeep(document, selectors[i]);
        if (target) break;
    }

    if (!target) return 'no_target';

    if (target.tagName === 'INPUT' && target.checked) return 'already_checked';
    if (target.getAttribute && target.getAttribute('aria-checked') === 'true') return 'already_checked';

    var rect = target.getBoundingClientRect();
    var cx = rect.left + rect.width * (0.3 + Math.random() * 0.4);
    var cy = rect.top + rect.height * (0.3 + Math.random() * 0.4);

    var props = {
        bubbles: true, cancelable: true, view: window,
        clientX: cx, clientY: cy,
        screenX: window.screenX + cx, screenY: window.screenY + cy,
        button: 0, buttons: 1, detail: 1
    };

    try { target.focus(); } catch(e) {}

    target.dispatchEvent(new PointerEvent('pointerover',  Object.assign({}, props, {pointerId: 1, pointerType: 'mouse'})));
    target.dispatchEvent(new MouseEvent('mouseover',      props));
    target.dispatchEvent(new PointerEvent('pointerdown',  Object.assign({}, props, {pointerId: 1, pointerType: 'mouse'})));
    target.dispatchEvent(new MouseEvent('mousedown',      props));

    props.buttons = 0;
    target.dispatchEvent(new PointerEvent('pointerup',    Object.assign({}, props, {pointerId: 1, pointerType: 'mouse'})));
    target.dispatchEvent(new MouseEvent('mouseup',        props));
    target.dispatchEvent(new MouseEvent('click',          props));

    try { target.click(); } catch(e) {}

    return 'clicked:' + (target.tagName || 'unknown');
})()
"#;

/// Which challenge is on the page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChallengeType {
    /// The "just a moment" interstitial page.
    Interstitial,
    /// A Turnstile widget embedded in the page.
    Turnstile,
}

impl ChallengeType {
    /// Name used in logs, matching the reference text.
    pub fn label(&self) -> &'static str {
        match self {
            ChallengeType::Interstitial => "interstitial",
            ChallengeType::Turnstile => "turnstile",
        }
    }
}

/// Timing for the solve loop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SolverOptions {
    /// Attempts before giving up.
    pub max_attempts: usize,
    /// Pause between failed attempts.
    pub attempt_delay: Duration,
    /// Pause after a click before verifying.
    pub settle_delay: Duration,
}

impl Default for SolverOptions {
    fn default() -> Self {
        SolverOptions {
            max_attempts: 5,
            attempt_delay: Duration::from_secs(4),
            settle_delay: Duration::from_secs(5),
        }
    }
}

/// Result of a solve attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SolveOutcome {
    /// No challenge was present; the caller can continue.
    NotDetected,
    /// The challenge cleared or the checkbox became checked.
    Solved {
        /// Attempt that resolved it.
        attempts: usize,
    },
    /// Every attempt failed.
    Failed {
        /// Attempts made.
        attempts: usize,
    },
}

impl SolveOutcome {
    /// Whether the page is usable after the call.
    pub fn is_clear(&self) -> bool {
        matches!(
            self,
            SolveOutcome::NotDetected | SolveOutcome::Solved { .. }
        )
    }
}

/// Decide the challenge from already-collected signals.
///
/// Signal order matches `_detect_challenge`, which matters because an
/// interstitial page also serves a Turnstile iframe.
pub fn challenge_from_signals(
    title: &str,
    source: &str,
    has_turnstile_iframe: bool,
) -> Option<ChallengeType> {
    let title = title.to_lowercase();
    if INTERSTITIAL_TITLE_MARKERS
        .iter()
        .any(|marker| title.contains(marker))
    {
        return Some(ChallengeType::Interstitial);
    }
    let source = source.to_lowercase();
    if INTERSTITIAL_SOURCE_MARKERS
        .iter()
        .any(|marker| source.contains(marker))
    {
        return Some(ChallengeType::Interstitial);
    }
    if has_turnstile_iframe {
        return Some(ChallengeType::Turnstile);
    }
    if TURNSTILE_SOURCE_MARKERS
        .iter()
        .any(|marker| source.contains(marker))
    {
        return Some(ChallengeType::Turnstile);
    }
    None
}

/// Find the challenge frame id in a `Page.getFrameTree` document.
pub fn find_challenge_frame(tree: &Value) -> Option<String> {
    let node = tree.get("frameTree").unwrap_or(tree);
    let frame = node.get("frame")?;
    let url = frame.get("url").and_then(Value::as_str).unwrap_or_default();
    if url.contains(CHALLENGE_HOST) || url.contains(CHALLENGE_PATH) {
        return frame.get("id").and_then(Value::as_str).map(str::to_string);
    }
    for child in node
        .get("childFrames")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
    {
        if let Some(found) = find_challenge_frame(child) {
            return Some(found);
        }
    }
    None
}

/// Detect an active Cloudflare challenge.
pub async fn detect_challenge<P: AutomationPage>(page: &mut P) -> Option<ChallengeType> {
    let title = page
        .js("document.title")
        .await
        .ok()
        .and_then(|value| value.as_str().map(str::to_string))
        .unwrap_or_default();
    let lowered = title.to_lowercase();
    if INTERSTITIAL_TITLE_MARKERS
        .iter()
        .any(|marker| lowered.contains(marker))
    {
        return Some(ChallengeType::Interstitial);
    }

    let source = page
        .js("document.documentElement ? document.documentElement.outerHTML : ''")
        .await
        .ok()
        .and_then(|value| value.as_str().map(str::to_string))
        .unwrap_or_default();
    if INTERSTITIAL_SOURCE_MARKERS
        .iter()
        .any(|marker| source.to_lowercase().contains(marker))
    {
        return Some(ChallengeType::Interstitial);
    }

    let has_iframe = has_turnstile_iframe(page).await;
    challenge_from_signals(&title, &source, has_iframe)
}

async fn has_turnstile_iframe<P: AutomationPage>(page: &mut P) -> bool {
    page.js(IFRAME_SCRIPT)
        .await
        .ok()
        .and_then(|value| value.as_bool())
        .unwrap_or(false)
}

/// Whether the page holds a Turnstile widget, including one rendered inside a
/// closed shadow root that the page's own DOM cannot see.
async fn turnstile_present<P: AutomationPage>(page: &mut P) -> bool {
    has_turnstile_iframe(page).await || turnstile_rect_via_ax(page).await.is_some()
}

/// The Turnstile iframe's viewport rectangle, read through the accessibility
/// tree.
///
/// A managed challenge renders the widget inside a closed shadow root, where
/// `node.shadowRoot` is null and `IFRAME_RECT_SCRIPT` cannot see it. The
/// accessibility tree still lists the iframe as an `Iframe` node carrying a
/// `backendDOMNodeId`, and `DOM.getBoxModel` resolves that id to the widget's
/// rectangle. The DOM agent is switched off again before returning so it does
/// not stay attached to the page.
async fn turnstile_rect_via_ax<P: AutomationPage>(page: &mut P) -> Option<(f64, f64, f64, f64)> {
    let tree = page
        .cdp("Accessibility.getFullAXTree", json!({}))
        .await
        .ok()?;
    let nodes = tree.get("nodes").and_then(Value::as_array)?;
    let mut best: Option<(f64, f64, f64, f64, f64)> = None;
    for node in nodes {
        let role = node
            .pointer("/role/value")
            .and_then(Value::as_str)
            .unwrap_or("");
        if role != "Iframe" {
            continue;
        }
        let name = node
            .pointer("/name/value")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_lowercase();
        if !name.contains("cloudflare") && !name.contains("challenge") {
            continue;
        }
        let Some(backend) = node.get("backendDOMNodeId").and_then(Value::as_i64) else {
            continue;
        };
        let Ok(model) = page
            .cdp("DOM.getBoxModel", json!({"backendNodeId": backend}))
            .await
        else {
            continue;
        };
        let Some((left, right, top, bottom)) = quad_bounds(&model) else {
            continue;
        };
        let area = (right - left) * (bottom - top);
        if best
            .map(|(largest, _, _, _, _)| area > largest)
            .unwrap_or(true)
        {
            best = Some((area, left, right, top, bottom));
        }
    }
    if best.is_some() {
        let _ = page.cdp("DOM.disable", json!({})).await;
    }
    best.map(|(_, left, right, top, bottom)| (left, top, right - left, bottom - top))
}

/// Bounding box of a `DOM.getBoxModel` content quad.
fn quad_bounds(model: &Value) -> Option<(f64, f64, f64, f64)> {
    let quad = model.pointer("/model/content")?.as_array()?;
    let xs: Vec<f64> = quad.iter().step_by(2).filter_map(Value::as_f64).collect();
    let ys: Vec<f64> = quad
        .iter()
        .skip(1)
        .step_by(2)
        .filter_map(Value::as_f64)
        .collect();
    if xs.len() < 4 || ys.len() < 4 {
        return None;
    }
    let left = xs.iter().cloned().fold(f64::INFINITY, f64::min);
    let right = xs.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
    let top = ys.iter().cloned().fold(f64::INFINITY, f64::min);
    let bottom = ys.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
    if right <= left || bottom <= top {
        return None;
    }
    Some((left, right, top, bottom))
}

async fn checkbox_checked<P: AutomationPage>(page: &mut P) -> bool {
    page.js(CHECKBOX_CHECKED_SCRIPT)
        .await
        .ok()
        .and_then(|value| value.as_bool())
        .unwrap_or(false)
}

/// Click inside the challenge frame through an isolated world.
async fn click_in_frame<P: AutomationPage>(page: &mut P) -> bool {
    let tree = match page.cdp("Page.getFrameTree", json!({})).await {
        Ok(tree) => tree,
        Err(error) => {
            tracing::warn!("[CloudflareSolver] [WARNING] CDP frame tree lookup failed: {error}");
            return false;
        }
    };
    tracing::debug!("[CloudflareSolver] Frame tree: {tree}");
    let Some(frame_id) = find_challenge_frame(&tree) else {
        tracing::warn!(
            "[CloudflareSolver] [WARNING] CDP: Could not find Turnstile frame in frame tree."
        );
        return false;
    };
    tracing::info!("[CloudflareSolver] [INFO] CDP: Found Turnstile frame: {frame_id}");

    let world = match page
        .cdp(
            "Page.createIsolatedWorld",
            json!({
                // The reference passes `grantUniveralAccess` (sic); Chrome
                // ignores the misspelled key, and omitting it keeps the same
                // effective behaviour.
                "frameId": frame_id,
                "worldName": SOLVER_WORLD,
            }),
        )
        .await
    {
        Ok(world) => world,
        Err(error) => {
            tracing::warn!("[CloudflareSolver] [WARNING] CDP isolated world failed: {error}");
            return false;
        }
    };
    let Some(context_id) = world.get("executionContextId").cloned() else {
        tracing::warn!("[CloudflareSolver] [WARNING] CDP: Failed to create isolated world.");
        return false;
    };

    let evaluated = match page
        .cdp(
            "Runtime.evaluate",
            json!({
                "expression": FRAME_CLICK_SCRIPT,
                "contextId": context_id,
                "returnByValue": true,
                "awaitPromise": false,
            }),
        )
        .await
    {
        Ok(value) => value,
        Err(error) => {
            tracing::warn!("[CloudflareSolver] [WARNING] CDP frame click failed: {error}");
            return false;
        }
    };
    let result = evaluated
        .get("result")
        .and_then(|result| result.get("value"))
        .cloned()
        .unwrap_or(Value::Null);
    tracing::info!(
        "[CloudflareSolver] [INFO] CDP frame click result: {}",
        result.as_str().unwrap_or(&result.to_string())
    );
    match result.as_str() {
        Some("already_checked") => true,
        Some(value) if value.starts_with("clicked:") => true,
        _ => false,
    }
}

/// Click at page coordinates with the DevTools mouse events.
async fn click_at<P: AutomationPage>(page: &mut P, x: f64, y: f64) {
    // Approach the target along a short path: the widget ignores a bare
    // press/release with no pointer trail.
    let start_x = (x - 180.0).max(0.0);
    let start_y = (y + 120.0).min(900.0);
    let steps = 24;
    for step in 1..=steps {
        let t = step as f64 / steps as f64;
        let px = start_x + (x - start_x) * t;
        let py = start_y + (y - start_y) * t;
        let _ = page
            .cdp(
                "Input.dispatchMouseEvent",
                json!({"type": "mouseMoved", "x": px, "y": py, "button": "none"}),
            )
            .await;
        page.pause(4).await;
    }
    page.pause(120).await;
    let _ = page
        .cdp(
            "Input.dispatchMouseEvent",
            json!({
                "type": "mousePressed",
                "x": x,
                "y": y,
                "button": "left",
                "clickCount": 1,
            }),
        )
        .await;
    page.pause(50).await;
    let _ = page
        .cdp(
            "Input.dispatchMouseEvent",
            json!({
                "type": "mouseReleased",
                "x": x,
                "y": y,
                "button": "left",
                "clickCount": 1,
            }),
        )
        .await;
}

async fn click_at_iframe_offset<P: AutomationPage>(page: &mut P) -> bool {
    let rect = match page.js(IFRAME_RECT_SCRIPT).await {
        Ok(Value::Object(rect)) => {
            let left = rect.get("x").and_then(Value::as_f64).unwrap_or(0.0);
            let top = rect.get("y").and_then(Value::as_f64).unwrap_or(0.0);
            let width = rect.get("width").and_then(Value::as_f64).unwrap_or(0.0);
            let height = rect.get("height").and_then(Value::as_f64).unwrap_or(0.0);
            Some((left, top, width, height))
        }
        _ => turnstile_rect_via_ax(page).await,
    };
    let Some((left, top, width, height)) = rect else {
        return false;
    };
    if width <= 0.0 || height <= 0.0 {
        return false;
    }
    tracing::info!(
        "[CloudflareSolver] [INFO] Turnstile rect: left={left} top={top} width={width} height={height}"
    );
    // The checkbox sits at the left edge of the widget, vertically centred.
    let click_x = left + (width * 0.06).clamp(6.0, 20.0);
    let click_y = top + height / 2.0;
    tracing::info!("[CloudflareSolver] [INFO] CDP Click at coordinates: ({click_x}, {click_y})");
    click_at(page, click_x, click_y).await;
    true
}

/// Solve a Turnstile widget.
pub async fn solve_turnstile<P: AutomationPage>(
    page: &mut P,
    options: &SolverOptions,
) -> SolveOutcome {
    let attempts = options.max_attempts.max(1);
    for attempt in 1..=attempts {
        tracing::info!("[CloudflareSolver] [INFO] Turnstile solve attempt {attempt}/{attempts}...");
        if !turnstile_present(page).await {
            tracing::warn!("[CloudflareSolver] [WARNING] Turnstile iframe not found.");
            page.pause(options.attempt_delay.as_millis() as u64).await;
            continue;
        }

        let mut clicked = click_in_frame(page).await;
        if clicked {
            tracing::info!("[CloudflareSolver] [INFO] CDP frame click succeeded!");
        } else {
            tracing::warn!(
                "[CloudflareSolver] [WARNING] Frame-based click failed. Trying coordinate click..."
            );
            clicked = click_at_iframe_offset(page).await;
        }

        if clicked {
            page.pause(options.settle_delay.as_millis() as u64).await;
        }

        if !turnstile_present(page).await {
            tracing::info!("[CloudflareSolver] [INFO] Turnstile challenge resolved successfully!");
            return SolveOutcome::Solved { attempts: attempt };
        }
        if checkbox_checked(page).await {
            tracing::info!(
                "[CloudflareSolver] [INFO] Turnstile challenge resolved (checkbox checked)!"
            );
            return SolveOutcome::Solved { attempts: attempt };
        }
        page.pause(options.attempt_delay.as_millis() as u64).await;
    }
    SolveOutcome::Failed { attempts }
}

/// Solve the interstitial page, which serves a Turnstile widget to click.
pub async fn solve_interstitial<P: AutomationPage>(
    page: &mut P,
    options: &SolverOptions,
) -> SolveOutcome {
    let attempts = options.max_attempts.max(1);
    let single = SolverOptions {
        max_attempts: 1,
        attempt_delay: Duration::from_secs(1),
        settle_delay: options.settle_delay,
    };
    for attempt in 1..=attempts {
        tracing::info!(
            "[CloudflareSolver] [INFO] Interstitial solve attempt {attempt}/{attempts}..."
        );
        if turnstile_present(page).await {
            tracing::info!(
                "[CloudflareSolver] [INFO] Turnstile iframe found inside Interstitial. Solving Turnstile first..."
            );
            solve_turnstile(page, &single).await;
        }
        page.pause(options.attempt_delay.as_millis() as u64).await;

        let title = page
            .js("document.title")
            .await
            .ok()
            .and_then(|value| value.as_str().map(str::to_string))
            .unwrap_or_default()
            .to_lowercase();
        let title_clear = !INTERSTITIAL_TITLE_MARKERS
            .iter()
            .any(|marker| title.contains(marker));
        if title_clear {
            let source = page
                .js("document.documentElement ? document.documentElement.outerHTML : ''")
                .await
                .ok()
                .and_then(|value| value.as_str().map(str::to_string))
                .unwrap_or_default()
                .to_lowercase();
            if !source.contains(INTERSTITIAL_SOURCE_MARKERS[0]) && !source.contains(CHALLENGE_HOST)
            {
                tracing::info!(
                    "[CloudflareSolver] [INFO] Interstitial challenge resolved successfully!"
                );
                return SolveOutcome::Solved { attempts: attempt };
            }
        }
    }
    SolveOutcome::Failed { attempts }
}

/// Solve whatever Cloudflare challenge is on the page.
///
/// A page without a challenge reports [`SolveOutcome::NotDetected`], which the
/// reference treats as success; callers in the account flow treat every
/// non-`Failed` outcome as "continue".
pub async fn solve_cloudflare_challenge<P: AutomationPage>(
    page: &mut P,
    options: &SolverOptions,
) -> SolveOutcome {
    let Some(challenge) = detect_challenge(page).await else {
        return SolveOutcome::NotDetected;
    };
    tracing::info!(
        "[CloudflareSolver] [INFO] Detected active Cloudflare {} challenge.",
        challenge.label()
    );
    // The reference patches `isTrusted` before clicking so the widget sees a
    // user-gesture event trail; without it Cloudflare scores the click as
    // synthetic. Failure is non-fatal.
    if !crate::hid::IsTrustedPatcher::inject(page).await {
        tracing::warn!(
            "[CloudflareSolver] [WARNING] isTrusted patch not applied; clicking anyway."
        );
    }
    match challenge {
        ChallengeType::Turnstile => solve_turnstile(page, options).await,
        ChallengeType::Interstitial => solve_interstitial(page, options).await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::ScriptedPage;

    #[test]
    fn signals_map_to_the_documented_challenge_types() {
        assert_eq!(
            challenge_from_signals("Just a moment...", "", false),
            Some(ChallengeType::Interstitial)
        );
        assert_eq!(
            challenge_from_signals("Please wait", "", true),
            Some(ChallengeType::Interstitial)
        );
        assert_eq!(
            challenge_from_signals("Login", "<div class=\"cf-challenge-running\">", false),
            Some(ChallengeType::Interstitial)
        );
        assert_eq!(
            challenge_from_signals("Login", "<div>cf-turnstile</div>", false),
            Some(ChallengeType::Turnstile)
        );
        assert_eq!(
            challenge_from_signals("Login", "", true),
            Some(ChallengeType::Turnstile)
        );
        assert_eq!(
            challenge_from_signals("Login", "<div>hello</div>", false),
            None
        );
    }

    #[test]
    fn frame_lookup_walks_nested_children() {
        let tree = json!({
            "frameTree": {
                "frame": {"id": "MAIN", "url": "https://app.test/login"},
                "childFrames": [
                    {"frame": {"id": "OTHER", "url": "https://ads.test/frame"},
                     "childFrames": []},
                    {"frame": {"id": "CF", "url": "https://challenges.cloudflare.com/turnstile"},
                     "childFrames": []}
                ]
            }
        });
        assert_eq!(find_challenge_frame(&tree), Some("CF".to_string()));

        let platform = json!({
            "frameTree": {
                "frame": {"id": "ROOT", "url": "https://app.test/"},
                "childFrames": [
                    {"frame": {"id": "P", "url": "https://app.test/cdn-cgi/challenge-platform/h/b"}}
                ]
            }
        });
        assert_eq!(find_challenge_frame(&platform), Some("P".to_string()));

        let clean = json!({"frameTree": {"frame": {"id": "MAIN", "url": "https://app.test/"}}});
        assert_eq!(find_challenge_frame(&clean), None);
    }

    #[tokio::test]
    async fn a_clean_page_is_reported_as_not_detected() {
        let mut page = ScriptedPage::new();
        page.push(Value::String("Sign in".to_string()));
        page.push(Value::String("<html><body>login</body></html>".to_string()));
        page.push_bool(false);
        assert_eq!(detect_challenge(&mut page).await, None);
        let outcome = solve_cloudflare_challenge(&mut page, &SolverOptions::default()).await;
        assert_eq!(outcome, SolveOutcome::NotDetected);
        assert!(outcome.is_clear());
    }

    #[tokio::test]
    async fn a_turnstile_widget_is_clicked_through_an_isolated_world() {
        let mut page = ScriptedPage::new();
        // detect_challenge: title, source, iframe probe.
        page.push(Value::String("Login".to_string()));
        page.push(Value::String(
            "<div class=\"cf-turnstile\"></div>".to_string(),
        ));
        page.push_bool(true);
        // solve loop: iframe present, the isTrusted patch, the frame tree, and
        // the isolated world.
        page.push_bool(true);
        page.push_cdp(json!({"result": {"type": "undefined"}}));
        page.push_cdp(json!({
            "frameTree": {
                "frame": {"id": "MAIN", "url": "https://app.test/login"},
                "childFrames": [
                    {"frame": {"id": "CF", "url": "https://challenges.cloudflare.com/cdn-cgi"}}
                ]
            }
        }));
        page.push_cdp(json!({"executionContextId": 42}));
        page.push_cdp(json!({"result": {"value": "clicked:INPUT"}}));
        // verification: the iframe is gone.
        page.push_bool(false);

        let options = SolverOptions {
            max_attempts: 3,
            attempt_delay: Duration::ZERO,
            settle_delay: Duration::ZERO,
        };
        let outcome = solve_cloudflare_challenge(&mut page, &options).await;
        assert_eq!(outcome, SolveOutcome::Solved { attempts: 1 });

        let methods: Vec<&str> = page.cdp_calls().iter().map(|(m, _)| m.as_str()).collect();
        assert_eq!(
            methods,
            vec![
                "Runtime.evaluate",
                "Page.getFrameTree",
                "Page.createIsolatedWorld",
                "Runtime.evaluate",
                "Accessibility.getFullAXTree"
            ]
        );
        let (_, patch) = &page.cdp_calls()[0];
        assert!(patch["expression"]
            .as_str()
            .unwrap_or_default()
            .contains("__ucIsTrustedPatched"));
        let (_, world) = &page.cdp_calls()[2];
        assert_eq!(world["frameId"], json!("CF"));
        assert_eq!(world["worldName"], json!(SOLVER_WORLD));
    }

    #[tokio::test]
    async fn an_unanswered_widget_falls_back_to_a_coordinate_click() {
        let mut page = ScriptedPage::new();
        page.push(Value::String("Login".to_string()));
        page.push(Value::String("<div>cf-turnstile</div>".to_string()));
        page.push_bool(true);
        // Attempt 1: iframe present, no frame found, then the rect probe.
        page.push_bool(true);
        page.push_cdp(json!({"frameTree": {"frame": {"id": "MAIN", "url": "https://app.test/"}}}));
        page.push(json!({"x": 100.0, "y": 200.0, "width": 300.0, "height": 65.0}));
        // Verification fails, so the loop reports the attempt count.
        page.push_bool(true);
        page.push_bool(false);

        let options = SolverOptions {
            max_attempts: 1,
            attempt_delay: Duration::ZERO,
            settle_delay: Duration::ZERO,
        };
        let outcome = solve_cloudflare_challenge(&mut page, &options).await;
        assert_eq!(outcome, SolveOutcome::Failed { attempts: 1 });
        assert!(!outcome.is_clear());

        let mouse: Vec<&Value> = page
            .cdp_calls()
            .iter()
            .filter(|(method, _)| method == "Input.dispatchMouseEvent")
            .map(|(_, params)| params)
            .collect();
        let moves = mouse
            .iter()
            .filter(|params| params["type"] == json!("mouseMoved"))
            .count();
        assert!(moves > 1, "the click approaches along a pointer trail");
        let pressed = mouse
            .iter()
            .find(|params| params["type"] == json!("mousePressed"))
            .expect("mousePressed");
        assert_eq!(pressed["x"], json!(118.0));
        assert_eq!(pressed["y"], json!(232.5));
        let released = mouse
            .iter()
            .find(|params| params["type"] == json!("mouseReleased"))
            .expect("mouseReleased");
        assert_eq!(released["x"], json!(118.0));
        assert_eq!(released["y"], json!(232.5));
    }

    #[tokio::test]
    async fn an_interstitial_clears_once_the_title_and_source_are_clean() {
        let mut page = ScriptedPage::new();
        page.push(Value::String("Just a moment...".to_string()));
        page.push(Value::String(
            "<div class=\"cf-challenge-running\">".to_string(),
        ));
        page.push_bool(false);
        // solve_interstitial: no widget, then the verification probes.
        page.push_bool(false);
        page.push(Value::String("Login".to_string()));
        page.push(Value::String("<html><body>login</body></html>".to_string()));

        let options = SolverOptions {
            max_attempts: 2,
            attempt_delay: Duration::ZERO,
            settle_delay: Duration::ZERO,
        };
        let outcome = solve_cloudflare_challenge(&mut page, &options).await;
        assert_eq!(outcome, SolveOutcome::Solved { attempts: 1 });
    }

    #[tokio::test]
    async fn a_persistent_interstitial_reports_failure_after_every_attempt() {
        let mut page = ScriptedPage::new();
        // Detection stops at the title, so the queue carries only the probes
        // the interstitial loop actually makes: iframe then title, twice.
        page.push(Value::String("Just a moment...".to_string()));
        for _ in 0..2 {
            page.push_bool(false);
            page.push(Value::String("Just a moment...".to_string()));
        }
        let options = SolverOptions {
            max_attempts: 2,
            attempt_delay: Duration::ZERO,
            settle_delay: Duration::ZERO,
        };
        let outcome = solve_cloudflare_challenge(&mut page, &options).await;
        assert_eq!(outcome, SolveOutcome::Failed { attempts: 2 });
    }
}
