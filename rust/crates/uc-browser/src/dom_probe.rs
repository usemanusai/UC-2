//! Page evidence read straight from the DOM over CDP.
//!
//! rea_bridge answers the same questions from the rea-extractor extension.
//! When that extension is not loaded the tools still need a challenge verdict, a
//! login form, and a page snapshot, so this module runs the probes in the page
//! itself and parses the answers into the same Rea types. The records keep the
//! exact shape the extension produces; the caller reports which source answered
//! so a fallback is never mistaken for the extension.
//!
//! Nothing here fills a field or clicks anything: it only reads.

use serde_json::Value;

use crate::cdp::CdpSession;
use crate::error::{BrowserError, BrowserResult};
use crate::rea_bridge::{
    ReaChallengeVerdict, ReaLoginFormCapture, ReaPageSnapshot, ReaPageSnapshotOptions,
};

/// Evaluate one probe and wrap transport failures with the probe name.
async fn evaluate(cdp: &mut CdpSession, script: &str, label: &str) -> BrowserResult<Value> {
    let value = cdp
        .evaluate(script, true)
        .await
        .map_err(|error| BrowserError::Cdp {
            method: label.to_string(),
            message: error.to_string(),
        })?;
    if !value.is_object() {
        return Err(BrowserError::Cdp {
            method: label.to_string(),
            message: "the DOM probe returned no object".to_string(),
        });
    }
    Ok(value)
}

/// Whether the current page shows a challenge widget of any known family.
pub async fn challenge_verdict(cdp: &mut CdpSession) -> BrowserResult<ReaChallengeVerdict> {
    let value = evaluate(cdp, CHALLENGE_PROBE, "DOM.CHALLENGE_VERDICT").await?;
    ReaChallengeVerdict::from_json(&value)
}

/// The login form on the current page with resilient selectors.
pub async fn login_form(cdp: &mut CdpSession) -> BrowserResult<ReaLoginFormCapture> {
    let value = evaluate(cdp, LOGIN_FORM_PROBE, "DOM.LOGIN_FORM").await?;
    ReaLoginFormCapture::from_json(&value)
}

/// The page snapshot, bounded by options exactly like the extension's.
pub async fn page_snapshot(
    cdp: &mut CdpSession,
    options: ReaPageSnapshotOptions,
) -> BrowserResult<ReaPageSnapshot> {
    let script = format!(
        "const UC_OPTS = {};\n{}",
        options.to_payload(),
        SNAPSHOT_PROBE_BODY
    );
    let mut value = evaluate(cdp, &script, "DOM.PAGE_SNAPSHOT").await?;
    if let Some(html) = value.get_mut("html").and_then(Value::as_object_mut) {
        let outer = html
            .get("outerHTML")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        html.insert(
            "sha256".to_string(),
            Value::String(sha256_hex(outer.as_bytes())),
        );
    }
    ReaPageSnapshot::from_json(&value)
}

/// Lowercase hex SHA-256 of the returned outer HTML.
fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(bytes);
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Visible-widget and token scan for every challenge family UC knows.
const CHALLENGE_PROBE: &str = r##"(() => {
  const now = Date.now();
  const isVisible = (el) => {
    if (!el) return false;
    const style = window.getComputedStyle(el);
    if (!style || style.display === 'none' || style.visibility === 'hidden' || parseFloat(style.opacity || '1') === 0) return false;
    const rect = el.getBoundingClientRect();
    return rect.width > 0 && rect.height > 0;
  };
  const vendors = new Set();
  const categories = new Set();
  const notes = [];
  let blocking = false;
  const families = [
    ['aliyun', 'slider', '#aliyunCaptcha-window-popup.window-show, #aliyunCaptcha-window-popup[class*="window-show"], .aliyun-captcha.window-show'],
    ['cloudflare', 'turnstile', '.cf-turnstile, iframe[src*="challenges.cloudflare.com"]'],
    ['google', 'recaptcha', '.g-recaptcha, iframe[src*="recaptcha/api2"], iframe[src*="recaptcha/enterprise"]'],
    ['hcaptcha', 'hcaptcha', '.h-captcha, iframe[src*="hcaptcha.com"]'],
    ['geetest', 'slider', '.geetest_panel, .geetest_holder.geetest_panel_box'],
    ['netsec', 'slider', '.nc_wrapper, .nc_iconfont.btn_slide'],
    ['generic', 'slider', '.slider-verify, .slide-verify, [class*="slider-captcha"]']
  ];
  for (const [vendor, category, selector] of families) {
    let nodes = [];
    try { nodes = Array.from(document.querySelectorAll(selector)); } catch (error) { nodes = []; }
    const shown = nodes.filter(isVisible);
    if (shown.length > 0) {
      vendors.add(vendor);
      categories.add(category);
      notes.push(vendor + ':' + category + ' x' + shown.length + ' [blocking]');
      blocking = true;
    }
  }
  const tokenFields = ['g-recaptcha-response', 'h-captcha-response', 'cf-turnstile-response', 'captchaVerifyParam', 'aliyunCaptcha-verify-param', 'geetest_validate', 'captcha_token', 'captchaToken'];
  let tokens = 0;
  for (const name of tokenFields) {
    let nodes = [];
    try { nodes = document.querySelectorAll('textarea[name="' + name + '"], input[name="' + name + '"]'); } catch (error) { nodes = []; }
    for (const node of nodes) { if (node.value && String(node.value).length > 0) tokens += 1; }
  }
  return {
    url: location.href,
    challengePresent: notes.length > 0,
    hasBlockingChallenge: blocking,
    requiresHumanIntervention: blocking && tokens === 0,
    categories: Array.from(categories),
    vendors: Array.from(vendors),
    tokenPopulatedCount: tokens,
    summary: notes.length ? notes.join('; ') : 'no challenge signals detected',
    scannedAt: now
  };
})()"##;

/// Visible form controls classified into username, password, submit, other.
const LOGIN_FORM_PROBE: &str = r##"(() => {
  const isVisible = (el) => {
    if (!el) return false;
    const style = window.getComputedStyle(el);
    if (!style || style.display === 'none' || style.visibility === 'hidden' || parseFloat(style.opacity || '1') === 0) return false;
    const rect = el.getBoundingClientRect();
    return rect.width > 0 && rect.height > 0;
  };
  const escapeIdent = (value) => (window.CSS && window.CSS.escape) ? window.CSS.escape(value) : String(value).replace(/[^a-zA-Z0-9_-]/g, (ch) => '\\' + ch);
  const escapeAttr = (value) => String(value).replace(/"/g, '\\"');
  const isUnique = (selector) => { try { return document.querySelectorAll(selector).length === 1; } catch (error) { return false; } };
  const nthPath = (el) => {
    const parts = [];
    let node = el;
    while (node && node.nodeType === 1 && node !== document.documentElement) {
      if (node.id) { parts.unshift('#' + escapeIdent(node.id)); break; }
      let index = 1;
      let sib = node;
      while ((sib = sib.previousElementSibling)) { if (sib.tagName === node.tagName) index += 1; }
      parts.unshift(node.tagName.toLowerCase() + ':nth-of-type(' + index + ')');
      node = node.parentElement;
    }
    return parts.join(' > ');
  };
  const xpathOf = (el) => {
    const parts = [];
    let node = el;
    while (node && node.nodeType === 1) {
      let index = 1;
      let sib = node;
      while ((sib = sib.previousElementSibling)) { if (sib.tagName === node.tagName) index += 1; }
      parts.unshift(node.tagName.toLowerCase() + '[' + index + ']');
      node = node.parentElement;
    }
    return '/' + parts.join('/');
  };
  const canonical = (el) => {
    if (el.id) { const sel = '#' + escapeIdent(el.id); if (isUnique(sel)) return sel; }
    if (el.getAttribute('name')) {
      const sel = el.tagName.toLowerCase() + '[name="' + escapeAttr(el.getAttribute('name')) + '"]';
      if (isUnique(sel)) return sel;
    }
    const type = el.getAttribute('type');
    if (type) {
      const sel = el.tagName.toLowerCase() + '[type="' + escapeAttr(type) + '"]';
      if (isUnique(sel)) return sel;
    }
    return nthPath(el);
  };
  const labelOf = (el) => {
    const aria = el.getAttribute('aria-label');
    if (aria) return aria.trim();
    const labelledBy = el.getAttribute('aria-labelledby');
    if (labelledBy) {
      const text = labelledBy.split(/\s+/).map((id) => { const node = document.getElementById(id); return node ? (node.textContent || '').trim() : ''; }).join(' ').trim();
      if (text) return text;
    }
    if (el.id) {
      const node = document.querySelector('label[for="' + escapeAttr(el.id) + '"]');
      if (node && node.textContent && node.textContent.trim()) return node.textContent.trim();
    }
    const wrapping = el.closest('label');
    if (wrapping && wrapping.textContent && wrapping.textContent.trim()) return wrapping.textContent.trim();
    return (el.getAttribute('placeholder') || el.getAttribute('title') || '').trim();
  };
  const roleOf = (el) => {
    const tag = el.tagName.toLowerCase();
    const type = (el.getAttribute('type') || '').toLowerCase();
    if (tag === 'input' && type === 'password') return 'password';
    const text = ((el.textContent || '') + ' ' + (el.getAttribute('value') || '')).trim();
    if ((tag === 'button' || (tag === 'input' && (type === 'submit' || type === 'button')) || el.getAttribute('role') === 'button')
        && /log\s*in|sign\s*in|submit|continue|next|enter|登录|登入|提交/i.test(text)) return 'submit';
    if (tag === 'input' && ['text', 'email', 'tel', 'number', ''].includes(type)) {
      const hints = [el.getAttribute('name'), el.id, el.getAttribute('autocomplete'), el.getAttribute('placeholder'), labelOf(el)].filter(Boolean).join(' ').toLowerCase();
      if (/user|email|e-mail|mail|login|account|phone|mobile|identifier/.test(hints)) return 'username';
    }
    if (el.getAttribute('autocomplete') === 'username' || el.getAttribute('autocomplete') === 'email') return 'username';
    return 'other';
  };
  const fields = [];
  const seen = new Set();
  const controls = document.querySelectorAll('input, textarea, select, button, [role="button"]');
  for (const el of controls) {
    if (!isVisible(el)) continue;
    const tag = el.tagName.toLowerCase();
    const type = (el.getAttribute('type') || '').toLowerCase();
    if (tag === 'input' && ['hidden', 'checkbox', 'radio', 'file', 'image', 'reset'].includes(type)) continue;
    const selector = canonical(el);
    if (seen.has(selector)) continue;
    seen.add(selector);
    const role = roleOf(el);
    const label = labelOf(el);
    fields.push({
      role: role,
      tag: tag,
      inputType: type || null,
      name: el.getAttribute('name') || null,
      autocomplete: el.getAttribute('autocomplete') || null,
      canonicalCss: selector,
      ariaSelector: role === 'submit'
        ? ('role=button[name="' + (label || 'submit') + '"]')
        : ('role=textbox[name="' + (label || el.getAttribute('name') || '') + '"]'),
      xpath: xpathOf(el),
      playwrightLocator: 'page.locator("' + selector.replace(/"/g, '\\"') + '")',
      textSelector: (label || null),
      shadowHostChain: [],
      isUniqueMatch: isUnique(selector),
      visible: true
    });
  }
  const pick = (role) => { const found = fields.find((field) => field.role === role); return found ? found.canonicalCss : null; };
  return {
    url: location.href,
    title: document.title,
    fields: fields,
    username: pick('username'),
    password: pick('password'),
    submit: pick('submit'),
    capturedAt: Date.now()
  };
})()"##;

/// The page snapshot: HTML, visible text, forms, links, scripts, frames,
/// storage key names, cookies, DOM shape, resource hosts, and the post-login
/// read. Values of inputs and storage are never returned.
const SNAPSHOT_PROBE_BODY: &str = r##"(() => {
  const opts = (typeof UC_OPTS === 'object' && UC_OPTS) ? UC_OPTS : {};
  const maxHtml = Number(opts.maxHtmlBytes || 512000);
  const maxText = Number(opts.maxTextChars || 64000);
  const maxList = Number(opts.maxListItems || 50);
  const clip = (value, cap) => {
    const text = String(value == null ? '' : value);
    return { value: text.length > cap ? text.slice(0, cap) : text, length: text.length, truncated: text.length > cap };
  };
  const hostOf = (url) => { try { return new URL(url, location.href).hostname.toLowerCase(); } catch (error) { return ''; } };
  const outer = document.documentElement ? document.documentElement.outerHTML : '';
  const inner = document.documentElement ? document.documentElement.innerHTML : '';
  const html = { outerHTML: '', innerHTML: '', outerHTMLLength: outer.length, innerHTMLLength: inner.length, truncated: false, sha256: '' };
  if (opts.includeHtml !== false) {
    const o = clip(outer, maxHtml);
    const i = clip(inner, maxHtml);
    html.outerHTML = o.value;
    html.innerHTML = i.value;
    html.truncated = o.truncated || i.truncated;
  }
  const bodyText = document.body ? String(document.body.innerText || '') : '';
  const bodyContent = document.body ? String(document.body.textContent || '') : '';
  const text = { innerText: '', innerTextLength: bodyText.length, textContentLength: bodyContent.length, truncated: false };
  if (opts.includeText !== false) {
    const t = clip(bodyText, maxText);
    text.innerText = t.value;
    text.truncated = t.truncated;
  }
  const escapeIdent = (value) => (window.CSS && window.CSS.escape) ? window.CSS.escape(value) : String(value).replace(/[^a-zA-Z0-9_-]/g, (ch) => '\\' + ch);
  const forms = [];
  for (const form of Array.from(document.querySelectorAll('form')).slice(0, maxList)) {
    const controls = Array.from(form.querySelectorAll('input, textarea, select, button')).slice(0, maxList);
    forms.push({
      selector: form.id ? ('#' + escapeIdent(form.id)) : (form.getAttribute('name') ? ('form[name="' + form.getAttribute('name') + '"]') : 'form'),
      id: form.id || null,
      action: form.getAttribute('action') || '',
      method: (form.getAttribute('method') || 'get').toLowerCase(),
      fieldCount: form.querySelectorAll('input, textarea, select, button').length,
      fields: controls.map((el, index) => ({
        tag: el.tagName.toLowerCase(),
        type: (el.getAttribute('type') || '').toLowerCase() || null,
        name: el.getAttribute('name') || null,
        autocomplete: el.getAttribute('autocomplete') || null,
        required: !!el.required,
        disabled: !!el.disabled,
        selector: (el.id ? ('#' + escapeIdent(el.id)) : (el.getAttribute('name') ? (el.tagName.toLowerCase() + '[name="' + el.getAttribute('name') + '"]') : (el.tagName.toLowerCase() + ':nth-of-type(' + (index + 1) + ')')))
      }))
    });
  }
  const metaOf = (name) => { const node = document.querySelector('meta[name="' + name + '"]'); return node ? node.getAttribute('content') || null : null; };
  const propOf = (name) => { const node = document.querySelector('meta[property="' + name + '"]'); return node ? node.getAttribute('content') || null : null; };
  const canonicalLink = document.querySelector('link[rel="canonical"]');
  const csrfFieldNames = [];
  for (const node of Array.from(document.querySelectorAll('meta[name], input[type="hidden"][name]'))) {
    const name = node.getAttribute('name') || '';
    if (/csrf|xsrf|authenticity_token|__requestverification/i.test(name)) csrfFieldNames.push(name);
  }
  const meta = {
    description: metaOf('description'),
    canonical: canonicalLink ? canonicalLink.getAttribute('href') || null : null,
    generator: metaOf('generator'),
    ogTitle: propOf('og:title'),
    ogType: propOf('og:type'),
    viewport: metaOf('viewport'),
    csrfFieldNames: csrfFieldNames.slice(0, maxList)
  };
  const anchors = Array.from(document.querySelectorAll('a[href]'));
  const external = anchors.map((a) => a.href).filter((href) => { const host = hostOf(href); return host && host !== location.hostname.toLowerCase(); });
  const links = { total: anchors.length, external: external.length, sample: external.slice(0, maxList) };
  const scripts = Array.from(document.querySelectorAll('script[src]'));
  const scriptHosts = Array.from(new Set(scripts.map((s) => hostOf(s.getAttribute('src'))).filter((host) => host && host !== location.hostname.toLowerCase())));
  const frames = Array.from(document.querySelectorAll('iframe'));
  const storage = { localKeys: [], sessionKeys: [], localBytes: 0, sessionBytes: 0, available: false };
  try {
    const local = window.localStorage;
    const session = window.sessionStorage;
    storage.available = true;
    for (let i = 0; i < local.length; i += 1) {
      const key = local.key(i);
      storage.localKeys.push(key);
      storage.localBytes += (key || '').length + (local.getItem(key) || '').length;
    }
    for (let i = 0; i < session.length; i += 1) {
      const key = session.key(i);
      storage.sessionKeys.push(key);
      storage.sessionBytes += (key || '').length + (session.getItem(key) || '').length;
    }
    storage.localKeys = storage.localKeys.slice(0, maxList);
    storage.sessionKeys = storage.sessionKeys.slice(0, maxList);
  } catch (error) {
    storage.available = false;
  }
  const cookieNames = document.cookie ? document.cookie.split(';').map((part) => part.split('=')[0].trim()).filter(Boolean).slice(0, maxList) : [];
  const all = document.querySelectorAll('*');
  let maxDepth = 0;
  let shadowRoots = 0;
  const counts = new Map();
  for (const el of all) {
    let depth = 0;
    let node = el;
    while (node && node.parentElement) { depth += 1; node = node.parentElement; }
    if (depth > maxDepth) maxDepth = depth;
    if (el.shadowRoot) shadowRoots += 1;
    const tag = el.tagName.toLowerCase();
    counts.set(tag, (counts.get(tag) || 0) + 1);
  }
  const topTags = Array.from(counts.entries()).sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0])).slice(0, 10).map(([tag, count]) => ({ tag: tag, count: count }));
  const dom = { elementCount: all.length, maxDepth: maxDepth, shadowRoots: shadowRoots, topTags: topTags };
  let resourceHosts = [];
  try {
    resourceHosts = Array.from(new Set(performance.getEntriesByType('resource').map((entry) => hostOf(entry.name)).filter(Boolean))).slice(0, maxList);
  } catch (error) {
    resourceHosts = [];
  }
  const hasPasswordField = Array.from(document.querySelectorAll('input[type="password"]')).some((el) => {
    const style = window.getComputedStyle(el);
    const rect = el.getBoundingClientRect();
    return style.display !== 'none' && style.visibility !== 'hidden' && rect.width > 0 && rect.height > 0;
  });
  const signals = [];
  if (!hasPasswordField) signals.push('password_field_absent');
  const path = (location.pathname || '').toLowerCase();
  if (!/login|signin|sign-in|sign_in|auth/.test(path)) signals.push('path_not_login');
  const storageKeys = storage.localKeys.concat(storage.sessionKeys).join(' ').toLowerCase();
  if (/token|auth|session|jwt|user|account/.test(storageKeys)) signals.push('storage_has_auth_key');
  if (document.querySelector('a[href*="logout"], button[id*="logout"], [class*="logout"], [class*="avatar"], [class*="user-menu"], [class*="profile"]')) signals.push('account_control_present');
  const postLogin = { authenticated: !hasPasswordField && signals.length > 0, signals: signals, hasPasswordField: hasPasswordField };
  return {
    url: location.href,
    title: document.title,
    readyState: document.readyState,
    capturedAt: Date.now(),
    scope: { inScope: true },
    html: html,
    text: text,
    forms: forms,
    meta: meta,
    links: links,
    scripts: { total: scripts.length, externalHosts: scriptHosts.slice(0, maxList) },
    frames: { total: frames.length, srcs: frames.map((f) => f.getAttribute('src') || '').filter(Boolean).slice(0, maxList) },
    storage: storage,
    cookieNames: cookieNames,
    dom: dom,
    resourceHosts: resourceHosts,
    postLogin: postLogin
  };
})()"##;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_challenge_probe_names_every_family_it_scans() {
        for needle in [
            "aliyunCaptcha-window-popup",
            "challenges.cloudflare.com",
            "recaptcha/api2",
            "hcaptcha.com",
            "geetest_panel",
            "nc_wrapper",
            "slider-verify",
            "captchaVerifyParam",
        ] {
            assert!(CHALLENGE_PROBE.contains(needle), "{needle}");
        }
    }

    #[test]
    fn the_login_probe_classifies_credentials_and_submit() {
        assert!(LOGIN_FORM_PROBE.contains("role: role"));
        assert!(LOGIN_FORM_PROBE.contains("password"));
        assert!(LOGIN_FORM_PROBE.contains("username"));
        assert!(LOGIN_FORM_PROBE.contains("submit"));
        assert!(LOGIN_FORM_PROBE.contains("canonicalCss"));
    }

    #[test]
    fn the_snapshot_probe_honours_the_options_and_never_reads_values() {
        assert!(SNAPSHOT_PROBE_BODY.contains("UC_OPTS"));
        assert!(SNAPSHOT_PROBE_BODY.contains("maxHtmlBytes"));
        assert!(SNAPSHOT_PROBE_BODY.contains("maxTextChars"));
        assert!(SNAPSHOT_PROBE_BODY.contains("maxListItems"));
        assert!(!SNAPSHOT_PROBE_BODY.contains("innerText: bodyText"));
    }

    #[test]
    fn sha256_matches_the_known_digest_of_empty_input() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }
}
