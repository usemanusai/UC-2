"""
engine/core/discovery_bridge.py
================================
Typed adapter between the AI discovery pipeline and the Tkinter GUI.

``run_and_validate`` performs the full discovery flow:
1. Fetches the target page HTML using a lightweight HTTP request
2. Extracts DOM element metadata (inputs, buttons, error containers)
3. Sends the DOM snapshot to OpenRouter or Claude proxy for AI analysis
4. Validates and returns a DiscoveryResult object

``run_and_validate_cached`` wraps ``run_and_validate`` with an optional
SQLite cache so repeated runs against the same URL skip the AI call.
"""

from __future__ import annotations

import json
import logging
import os
import re
import sqlite3
import time
from typing import Callable, Dict, List, Optional, Union

from engine.core.discovery_schema import (
    DiscoveryResult,
    DiscoveryValidationError,
    parse_result,
)

logger = logging.getLogger(__name__)

#: OpenRouter chat endpoint. Overridable so an install behind a gateway (or a
#: test harness) can point the bridge at its own compatible service.
OPENROUTER_CHAT_ENDPOINT = os.getenv(
    "UC_OPENROUTER_CHAT_ENDPOINT", "https://openrouter.ai/api/v1/chat/completions"
)

#: Discovery cache database. Overridable for the same reasons.
DISCOVERY_CACHE_DB_ENV = "UC_DISCOVERY_CACHE_DB"


def _default_openrouter_model() -> str:
    """OpenRouter model for discovery calls, resolved through the catalogue layer."""
    from engine.utils.ai_models import default_chat_model

    return default_chat_model("openrouter")


# ── AI Query Helper ──────────────────────────────────────────────────────────


def _ask_ai(
    prompt: str,
    api_keys: List[str],
    preferred_model: str = "",
    claude_proxy_url: str = "",
    claude_proxy_model: str = "",
    claude_proxy_enabled: bool = False,
) -> dict:
    """
    Send a prompt to OpenRouter or Claude proxy and return the parsed JSON response.
    Tries Claude proxy first (if enabled), then iterates through OpenRouter keys.
    """
    import requests

    # 1. Try Claude proxy
    if claude_proxy_enabled and claude_proxy_url:
        try:
            url = claude_proxy_url
            if not url.endswith("/chat/completions") and not url.endswith(
                "/v1/chat/completions"
            ):
                url = url.rstrip("/") + "/v1/chat/completions"

            headers = {"Content-Type": "application/json"}
            payload = {
                "model": claude_proxy_model or _default_openrouter_model(),
                "messages": [{"role": "user", "content": prompt}],
                "temperature": 0.1,
            }
            response = requests.post(url, json=payload, headers=headers, timeout=60)
            if response.status_code == 200:
                res_data = response.json()
                content = res_data["choices"][0]["message"]["content"]
                if "```json" in content:
                    content = content.split("```json")[1].split("```")[0].strip()
                elif "```" in content:
                    content = content.split("```")[1].split("```")[0].strip()
                return json.loads(content.strip())
        except Exception as e:
            logger.warning("[Bridge] Claude proxy failed, trying OpenRouter: %s", e)

    # 2. Try OpenRouter keys
    errors = []
    for api_key in api_keys:
        if not api_key:
            continue
        try:
            url = OPENROUTER_CHAT_ENDPOINT
            headers = {
                "Authorization": f"Bearer {api_key}",
                "Content-Type": "application/json",
                "HTTP-Referer": "https://github.com/usemanusai/UC",
                "X-Title": "Universal Checker",
            }
            payload = {
                "model": preferred_model or _default_openrouter_model(),
                "messages": [{"role": "user", "content": prompt}],
                "temperature": 0.1,
                "response_format": {"type": "json_object"},
            }
            response = requests.post(url, json=payload, headers=headers, timeout=60)
            if response.status_code == 200:
                res_data = response.json()
                content = res_data["choices"][0]["message"]["content"]
                if "```json" in content:
                    content = content.split("```json")[1].split("```")[0].strip()
                elif "```" in content:
                    content = content.split("```")[1].split("```")[0].strip()
                return json.loads(content.strip())
            else:
                errors.append(
                    f"OpenRouter {response.status_code}: {response.text[:200]}"
                )
        except Exception as e:
            errors.append(str(e))

    raise RuntimeError(f"AI query failed. Errors: {'; '.join(errors)}")


# ── Rust Agent-Browser Execution ─────────────────────────────────────────────


def _run_agent_browser(
    args: List[str],
    timeout: int = 30,
    selected_proxy: Optional[str] = None,
    selected_ua: Optional[str] = None,
) -> tuple[str, str, int]:
    """
    Safely execute npx agent-browser commands inside a subprocess on Windows 11 using pwsh.
    """
    import subprocess

    # Clean up and normalise command args (remove redundant prefixes)
    clean_args = []
    skip_next = False
    for i, arg in enumerate(args):
        if skip_next:
            skip_next = False
            continue
        if arg == "npx":
            if i + 1 < len(args) and args[i+1] == "-y":
                skip_next = True
            continue
        if arg == "agent-browser":
            continue
        clean_args.append(arg)

    if clean_args and clean_args[0] in ["install", "close"]:
        cmd_str = " ".join("'" + a.replace("'", "''") + "'" for a in clean_args)
        pwsh_cmd = f"npx -y agent-browser {cmd_str}"
    else:
        global_flags = []
        cmd_args = []
        i = 0
        while i < len(clean_args):
            arg = clean_args[i]
            if arg in {"--session", "--timeout", "--cdp", "--extension", "--proxy", "--user-agent"}:
                if i + 1 < len(clean_args):
                    global_flags.append(arg)
                    global_flags.append(clean_args[i+1])
                    i += 2
                else:
                    global_flags.append(arg)
                    i += 1
            elif arg in {"--headed", "--headless", "--json", "--full"}:
                global_flags.append(arg)
                i += 1
            elif arg == "--args":
                if i + 1 < len(clean_args):
                    i += 2
                else:
                    i += 1
            elif arg == "batch":
                i += 1
            else:
                cmd_args.append(arg)
                i += 1

        global_str = " ".join(global_flags)
        if len(cmd_args) > 1:
            chained = " && ".join(
                f"npx --no-install agent-browser {global_str} {c}"
                for c in cmd_args
            )
            pwsh_cmd = chained
        elif cmd_args:
            pwsh_cmd = f"npx -y agent-browser {global_str} {cmd_args[0]}"
        else:
            pwsh_cmd = f"npx -y agent-browser {global_str}"

    can_use_offline = (clean_args and clean_args[0] != "install")

    # Inject stealth environment arguments for Chrome
    sub_env = os.environ.copy()
    sub_env["AGENT_BROWSER_ARGS"] = "--disable-blink-features=AutomationControlled,--disable-features=IsolateOrigins,site-per-process"
    sub_env["AGENT_BROWSER_STEALTH"] = "true"
    if selected_proxy:
        sub_env["AGENT_BROWSER_PROXY"] = selected_proxy
    if selected_ua:
        sub_env["AGENT_BROWSER_USER_AGENT"] = selected_ua

    for command_string in ([pwsh_cmd.replace("npx -y", "npx --no-install"), pwsh_cmd] if can_use_offline else [pwsh_cmd]):
        try:
            p = subprocess.Popen(
                ["pwsh", "-NoProfile", "-Command", command_string],
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                text=True,
                env=sub_env,
                creationflags=subprocess.CREATE_NO_WINDOW if os.name == 'nt' else 0
            )
            stdout, stderr = p.communicate(timeout=timeout)
            if p.returncode == 0:
                return stdout, stderr, 0
            # If offline failed due to package not found, fall back to online install/execution
            if "not found" in stderr.lower() or "cannot find" in stderr.lower():
                continue
            return stdout, stderr, p.returncode
        except subprocess.TimeoutExpired:
            try:
                p.kill()
            except Exception:
                pass
            stdout, stderr = p.communicate()
            return stdout, stderr, 1
        except Exception as e:
            return "", str(e), 1

    return "", "agent-browser command execution failed", 1


def _patch_rektcaptcha_defaults(unpack_dir: str, stem: str, log_callback=print) -> None:
    """Hard-patches rektCaptcha's background.js to set Auto-Open and Auto-Solve to true."""
    if "rektcaptcha" not in stem.lower():
        return
    bg_js = os.path.join(unpack_dir, "background.js")
    if not os.path.isfile(bg_js):
        return
    try:
        with open(bg_js, "r", encoding="utf-8") as f:
            src = f.read()
        patched = src.replace(
            "recaptcha_auto_open:!1,recaptcha_auto_solve:!1",
            "recaptcha_auto_open:!0,recaptcha_auto_solve:!0",
        )
        if patched == src:
            if "recaptcha_auto_open:!0" in src:
                log_callback("[rektCaptcha] Auto-Open/Auto-Solve already patched to ON.")
            else:
                log_callback("[rektCaptcha] WARNING: Could not find default flags in background.js")
            return
        with open(bg_js, "w", encoding="utf-8", newline="") as f:
            f.write(patched)
        log_callback("[rektCaptcha] ✓ background.js patched: Auto-Open=ON, Auto-Solve=ON")
    except Exception as pe:
        log_callback(f"[rektCaptcha] Warning patching background.js defaults: {pe}")


def _capture_accessibility_tree(
    target_url: str,
    log_callback: Callable,
    proxy_enabled: bool = False,
    proxies_list: Optional[List[str]] = None,
    use_custom_user_agents: bool = False,
    custom_user_agents_file: str = "",
    fields_sequence: Optional[List[dict]] = None,
) -> Optional[str]:
    """
    Capture the browser's full interactive accessibility tree using agent-browser.
    Returns the snapshot text, or None if it fails.
    """
    import json
    import os
    import random
    from engine.core.app_config import get_config

    cfg = get_config()

    # 1. Resolve residential proxy
    selected_proxy = None
    if proxy_enabled and proxies_list:
        from network_stealth import apply_network_stealth
        valid_proxies = [
            p for p in proxies_list
            if p and isinstance(p, str) and p.strip() and ':' in p
        ]
        if valid_proxies:
            log_callback("[Bridge] Resolving residential proxy via network_stealth...")
            try:
                resolved = apply_network_stealth(None, valid_proxies)
                if resolved:
                    selected_proxy = resolved
                    if not selected_proxy.startswith(('http://', 'https://', 'socks5://')):
                        selected_proxy = "http://" + selected_proxy
                    log_callback(f"[Bridge] Using resolved proxy: {selected_proxy}")
            except Exception as pe:
                log_callback(f"[Bridge] Proxy resolution error: {pe}")
                
    # 2. Resolve custom user agent
    selected_ua = None
    if use_custom_user_agents and custom_user_agents_file:
        try:
            with open(custom_user_agents_file, "r", encoding='utf-8') as f:
                uas = [line.strip() for line in f if line.strip()]
                if uas:
                    selected_ua = random.choice(uas)
                    log_callback(f"[Bridge] Selected custom User Agent: {selected_ua}")
        except Exception as ue:
            log_callback(f"[Bridge] User Agent load error: {ue}")

    log_callback("[Bridge] Cleaning up background browser daemons...")
    _run_agent_browser(["--session", "discovery_session", "close"], selected_proxy=selected_proxy, selected_ua=selected_ua)
    _run_agent_browser(["close", "--all"], selected_proxy=selected_proxy, selected_ua=selected_ua)

    log_callback("[Bridge] Pre-warming local browser binaries...")
    stdout, stderr, code = _run_agent_browser(["install"], selected_proxy=selected_proxy, selected_ua=selected_ua)
    if code != 0:
        log_callback(f"[Bridge] Warning: binary pre-warm failed: {stderr or stdout}")

    global_opts = ["--session", "discovery_session"]
    if cfg.headless:
        global_opts.append("--headless")
    else:
        global_opts.append("--headed")

    if selected_proxy:
        global_opts.extend(["--proxy", selected_proxy])
    if selected_ua:
        global_opts.extend(["--user-agent", selected_ua])

    base_dir = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
    unpacked_root = os.path.join(base_dir, "_ext_unpacked")
    if os.path.isdir(unpacked_root):
        try:
            for item in os.listdir(unpacked_root):
                item_path = os.path.join(unpacked_root, item)
                if os.path.isdir(item_path) and os.path.isfile(os.path.join(item_path, "manifest.json")):
                    # Patch rektCaptcha defaults before loading
                    _patch_rektcaptcha_defaults(item_path, item, log_callback)
                    global_opts.extend(["--extension", item_path])
                    log_callback(f"[Bridge] Loading extension: {item}")
        except Exception as e:
            log_callback(f"[Bridge] Warning listing extensions: {e}")

    log_callback(f"[Bridge] Opening target URL via agent-browser: {target_url}")
    
    open_commands = []
    has_extensions = any(arg == "--extension" for arg in global_opts)
    if has_extensions and getattr(cfg, "developer_mode", True):
        log_callback("[Bridge] Enabling Developer Mode in browser session...")
        open_commands.append("open chrome://extensions/")
        open_commands.append("wait 1500")
        dev_mode_js = """(function() {
            var mgr = document.querySelector('extensions-manager');
            if (!mgr) return;
            var toolbar = mgr.shadowRoot && mgr.shadowRoot.querySelector('extensions-toolbar');
            if (!toolbar || !toolbar.shadowRoot) return;
            var toggle = toolbar.shadowRoot.querySelector('#devMode, cr-toggle[id=devMode]');
            if (toggle && !toggle.checked) { toggle.click(); }
        })();"""
        js_single_line = " ".join(dev_mode_js.split())
        open_commands.append(f"eval {js_single_line}")
        open_commands.append("wait 800")
        
    # Map workflow rules configured for 'before_open_url' or 'page_dom_ready' (or sequential rules)
    before_open_cmds = []
    after_open_cmds = []
    if fields_sequence:
        for field in fields_sequence:
            if field.get("type") == "workflow_rule":
                timing = field.get("timing", {})
                has_any_trigger = any(t.get("enabled", False) for t in timing.values())
                is_before_open = timing.get("before_open_url", {}).get("enabled")
                is_page_ready = timing.get("page_dom_ready", {}).get("enabled")
                if not (is_before_open or is_page_ready or not has_any_trigger):
                    continue  # skip rules with other timing hooks (e.g. after_capture)
                actions = field.get("actions", {})
                
                # Collect the commands for this rule
                rule_cmds = []
                
                # 1. basic_click
                click_act = actions.get("basic_click", {})
                if click_act.get("enabled") and click_act.get("selector"):
                    sel = click_act["selector"].replace('"', "'")
                    rule_cmds.append(f"find first \"{sel}\" click")
                    rule_cmds.append("wait 1000")
                    
                # 2. basic_type
                type_act = actions.get("basic_type", {})
                if type_act.get("enabled") and type_act.get("selector"):
                    sel = type_act["selector"].replace('"', "'")
                    val = type_act.get("value", "")
                    resolved_val = val.replace("{email}", "test_user@example.com").replace("{password}", "TestPassword123!")
                    rule_cmds.append(f"find first \"{sel}\" fill \"{resolved_val}\"")
                    rule_cmds.append("wait 500")
                    
                # 3. basic_wait
                wait_act = actions.get("basic_wait", {})
                if wait_act.get("enabled"):
                    ms = wait_act.get("ms", 500)
                    rule_cmds.append(f"wait {ms}")

                # Route commands to before or after based on timing
                if is_before_open:
                    before_open_cmds.extend(rule_cmds)
                else:
                    after_open_cmds.extend(rule_cmds)

    # Execute before_open workflow commands BEFORE navigating
    if before_open_cmds:
        open_commands.extend(before_open_cmds)

    open_commands.append(f"open {target_url}")
    open_commands.append("wait 3000")

    # Execute after_open workflow commands AFTER navigation
    if after_open_cmds:
        open_commands.extend(after_open_cmds)

    open_args = global_opts + open_commands
    stdout, stderr, code = _run_agent_browser(open_args, timeout=60, selected_proxy=selected_proxy, selected_ua=selected_ua)
    if code != 0:
        log_callback(f"[Bridge] Warning: failed to open page: {stderr or stdout}")

    log_callback("[Bridge] Taking accessibility tree snapshot...")

    snap_args = global_opts + ["--json", "snapshot -i"]
    stdout_snap, stderr_snap, code_snap = _run_agent_browser(snap_args, timeout=30, selected_proxy=selected_proxy, selected_ua=selected_ua)
    if code_snap == 0 and stdout_snap.strip():
        try:
            snap_data = json.loads(stdout_snap.strip())
            if isinstance(snap_data, dict):
                snapshot_text = snap_data.get("snapshot", snap_data.get("text", ""))
                if snapshot_text:
                    return snapshot_text
            elif isinstance(snap_data, str):
                return snap_data
        except json.JSONDecodeError:
            return stdout_snap.strip()

    log_callback(f"[Bridge] Warning: Accessibility tree snapshot failed (code {code_snap}): {stderr_snap or stdout_snap}")
    return None


# ── HTML Fetcher ─────────────────────────────────────────────────────────────


def _fetch_page_html(target_url: str, log_callback: Callable) -> str:
    """
    Fetch the HTML source of the target URL using a lightweight HTTP request.
    Falls back to a minimal HTML string if the fetch fails.
    """
    import requests

    log_callback("[Bridge] Fetching page HTML...")
    try:
        headers = {
            "User-Agent": (
                "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 "
                "(KHTML, like Gecko) Chrome/148.0.0.0 Safari/537.36"
            ),
            "Accept": "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
            "Accept-Language": "en-US,en;q=0.9",
        }
        resp = requests.get(
            target_url, headers=headers, timeout=30, allow_redirects=True
        )
        resp.raise_for_status()
        html = resp.text
        log_callback(
            f"[Bridge] Fetched {len(html)} chars of HTML (status {resp.status_code})."
        )
        return html
    except Exception as e:
        log_callback(
            f"[Bridge] HTML fetch failed: {e}. AI will work from URL context only."
        )
        return ""


def _extract_dom_elements(html: str) -> list:
    """
    Extract interactive DOM elements (inputs, buttons, forms, error containers)
    from raw HTML using regex-based parsing (no browser needed).
    """
    elements = []

    # Extract <input> elements
    for m in re.finditer(r"<input\b([^>]*)/?>", html, re.IGNORECASE | re.DOTALL):
        attrs = m.group(1)
        el = {
            "tag": "INPUT",
            "id": _extract_attr(attrs, "id"),
            "name": _extract_attr(attrs, "name"),
            "type": _extract_attr(attrs, "type") or "text",
            "class": _extract_attr(attrs, "class"),
            "placeholder": _extract_attr(attrs, "placeholder"),
            "outerHTML": m.group(0)[:300],
        }
        elements.append(el)

    # Extract <button> elements
    for m in re.finditer(
        r"<button\b([^>]*)>(.*?)</button>", html, re.IGNORECASE | re.DOTALL
    ):
        attrs = m.group(1)
        inner = re.sub(r"<[^>]+>", "", m.group(2)).strip()[:100]
        el = {
            "tag": "BUTTON",
            "id": _extract_attr(attrs, "id"),
            "name": _extract_attr(attrs, "name"),
            "type": _extract_attr(attrs, "type") or "submit",
            "class": _extract_attr(attrs, "class"),
            "text": inner,
            "outerHTML": m.group(0)[:300],
        }
        elements.append(el)

    # Extract <a> elements that look like buttons (role="button" or class contains "btn")
    for m in re.finditer(r"<a\b([^>]*)>(.*?)</a>", html, re.IGNORECASE | re.DOTALL):
        attrs = m.group(1)
        cls = _extract_attr(attrs, "class") or ""
        role = _extract_attr(attrs, "role") or ""
        if "btn" in cls.lower() or "button" in cls.lower() or role.lower() == "button":
            inner = re.sub(r"<[^>]+>", "", m.group(2)).strip()[:100]
            el = {
                "tag": "A",
                "id": _extract_attr(attrs, "id"),
                "class": cls,
                "role": role,
                "text": inner,
                "outerHTML": m.group(0)[:300],
            }
            elements.append(el)

    # Extract <form> elements
    for m in re.finditer(r"<form\b([^>]*)>", html, re.IGNORECASE | re.DOTALL):
        attrs = m.group(1)
        el = {
            "tag": "FORM",
            "id": _extract_attr(attrs, "id"),
            "action": _extract_attr(attrs, "action"),
            "method": _extract_attr(attrs, "method"),
            "class": _extract_attr(attrs, "class"),
            "outerHTML": m.group(0)[:300],
        }
        elements.append(el)

    # Extract <select> elements
    for m in re.finditer(r"<select\b([^>]*)>", html, re.IGNORECASE | re.DOTALL):
        attrs = m.group(1)
        el = {
            "tag": "SELECT",
            "id": _extract_attr(attrs, "id"),
            "name": _extract_attr(attrs, "name"),
            "class": _extract_attr(attrs, "class"),
            "outerHTML": m.group(0)[:300],
        }
        elements.append(el)

    # Extract potential error containers (divs/spans with error-related classes/ids)
    error_pattern = re.compile(
        r"<(?:div|span|p|label|section)\b([^>]*(?:error|alert|danger|warning|invalid|captcha|fail|wrong|incorrect)[^>]*)>(.*?)</(?:div|span|p|label|section)>",
        re.IGNORECASE | re.DOTALL,
    )
    for m in error_pattern.finditer(html):
        attrs = m.group(1)
        inner = re.sub(r"<[^>]+>", "", m.group(2)).strip()[:200]
        el = {
            "tag": "ERROR_CONTAINER",
            "id": _extract_attr(attrs, "id"),
            "class": _extract_attr(attrs, "class"),
            "text": inner,
            "outerHTML": m.group(0)[:300],
        }
        elements.append(el)

    # DESIGN TRADE-OFF (HTML fallback path only): cap at 150 interactive elements.
    # This is an acknowledged scalability limit — high-density sites (enterprise portals,
    # SPAs with deep navigation) may have login inputs beyond this window.
    # The Rust agent-browser path (Step A) has NO such cap and is the preferred path for
    # dense web architectures. The 150-element limit applies exclusively to the HTML fallback
    # (Step B) which is only reached when the agent-browser binary is unavailable.
    return elements[:150]


def _extract_attr(attrs_str: str, attr_name: str) -> str:
    """
    Extract a single HTML attribute value from an attribute string.

    Handles the three forms HTML permits: ``attr="value"``, ``attr='value'`` and
    the unquoted ``attr=value`` (common in minified markup and hand-written
    templates), and tolerates ``attr`` given without a value at all.
    """
    pattern = (
        "(?<![A-Za-z0-9_-])"
        + re.escape(attr_name)
        + r"\s*=\s*"
        + r'(?:"([^"]*)"|\'([^\']*)\'|([^\s"\'=<>]+))'
    )
    m = re.search(pattern, attrs_str, re.IGNORECASE)
    if not m:
        return ""
    for group in m.groups():
        if group is not None:
            return group
    return ""


# ── Discovery Prompt ─────────────────────────────────────────────────────────

_DISCOVERY_PROMPT_TEMPLATE = """You are an AI CSS selector discovery agent. You are analyzing the HTML source of a login page to identify the exact CSS selectors for each interactive form field.

Target URL: {target_url}

Here are the interactive DOM elements extracted from the page HTML:
```json
{dom_elements_json}
```

Your goal is to identify the exact CSS selectors for the login form fields.

CRITICAL INSTRUCTIONS:
- Provide REAL CSS selectors only (e.g. "#email", "input[name='email']", ".login-form button[type='submit']")
- Do NOT hallucinate selectors. Only provide selectors for elements that EXIST in the DOM data above.
- If you cannot find a field, set it to null.
- Prefer selectors by ID (#id), then by name (input[name='...']), then by unique class (.class), then by type+position.
- For error containers, look for divs/spans with classes containing "error", "alert", "danger", "invalid", etc.

Response MUST be a JSON object matching this exact format:
{{
  "email_field": "CSS selector for email/username input field (or null)",
  "password_field": "CSS selector for password input field (or null)",
  "submit_button": "CSS selector for submit/login button (or null)",
  "next_button": "CSS selector for intermediate 'Next' step button if multi-step login (or null)",
  "invalid_error_selector": "CSS selector for incorrect credentials error message container (or null)",
  "invalid_inner_html": "The expected inner text of the invalid credentials error (or null)",
  "invalid_outer_html": "A snippet of the outer HTML of the invalid credentials error container (or null)",
  "captcha_error_selector": "CSS selector for CAPTCHA error message container (or null)",
  "captcha_inner_html": "The expected inner text of the CAPTCHA error (or null)",
  "captcha_outer_html": "A snippet of the outer HTML of the CAPTCHA error container (or null)",
  "redirect_url": "The URL the page redirects to after successful login (or null)",
  "login_url": "{target_url}",
  "auth_pattern": 1
}}

auth_pattern values:
1 = Single page (email + password on same page)
2 = Multi-step (email first, then password on next page)
3 = Email + password + CAPTCHA
4 = Multi-step with CAPTCHA
5 = SSO/OAuth only
6 = Magic link / passwordless
7 = OTP/MFA required
8 = Other/custom

Return ONLY the JSON object, no markdown, no explanation.
"""


_RUST_DISCOVERY_PROMPT_TEMPLATE = """You are an AI browser agent. You are analyzing the interactive accessibility tree of a login page to identify the exact elements for each interactive form field.

Target URL: {target_url}

Here is the interactive accessibility tree snapshot of the page:
```
{accessibility_tree}
```

Your goal is to identify the exact stable reference codes (e.g. "@e1", "@e2") or CSS selectors for the login form fields.

CRITICAL INSTRUCTIONS:
- Provide the stable reference codes (like "@e1", "@e2") as the primary identifiers for elements that exist in the accessibility tree snapshot.
- Alternatively, you can provide real CSS selectors (e.g. "#email", "input[name='email']").
- Do NOT hallucinate reference codes or selectors. Only provide references/selectors for elements that are present in the accessibility tree above.
- If you cannot find a field, set it to null.
- For error containers, look for text labels or elements with role/description containing "error", "alert", "invalid", "captcha", etc.

Response MUST be a JSON object matching this exact format:
{{
  "email_field": "Reference code like @e1 or CSS selector for email/username input field (or null)",
  "password_field": "Reference code like @e2 or CSS selector for password input field (or null)",
  "submit_button": "Reference code like @e3 or CSS selector for submit/login button (or null)",
  "next_button": "Reference code like @e4 or CSS selector for intermediate 'Next' step button if multi-step login (or null)",
  "invalid_error_selector": "Reference code or CSS selector for incorrect credentials error message container (or null)",
  "invalid_inner_html": "The expected inner text of the invalid credentials error (or null)",
  "invalid_outer_html": "A snippet of the outer HTML of the invalid credentials error container (or null)",
  "captcha_error_selector": "Reference code or CSS selector for CAPTCHA error message container (or null)",
  "captcha_inner_html": "The expected inner text of the CAPTCHA error (or null)",
  "captcha_outer_html": "A snippet of the outer HTML of the CAPTCHA error container (or null)",
  "redirect_url": "The URL the page redirects to after successful login (or null)",
  "login_url": "{target_url}",
  "auth_pattern": 1
}}

auth_pattern values:
1 = Single page (email + password on same page)
2 = Multi-step (email first, then password on next page)
3 = Email + password + CAPTCHA
4 = Multi-step with CAPTCHA
5 = SSO/OAuth only
6 = Magic link / passwordless
7 = OTP/MFA required
8 = Other/custom

Return ONLY the JSON object, no markdown, no explanation.
"""


# ── Main Discovery Functions ─────────────────────────────────────────────────


def run_and_validate(
    target_url: str,
    api_keys: List[str],
    log_callback: Optional[Callable] = None,
    preferred_model: str = "",
    use_database: bool = True,
    claude_proxy_url: str = "",
    claude_proxy_model: str = "",
    claude_proxy_enabled: bool = False,
    proxy_enabled: bool = False,
    proxies_list: Optional[List[str]] = None,
    use_custom_user_agents: bool = False,
    custom_user_agents_file: str = "",
    fields_sequence: Optional[List[dict]] = None,
) -> DiscoveryResult:
    """
    Run the full auto-discovery pipeline and validate the output.
    Attempts Rust Agent-Browser Mode first, falling back to Standard HTML Mode if needed.

    Parameters
    ----------
    target_url:
        The login page URL to analyse.
    api_keys:
        List of OpenRouter API keys to use. May be empty when Claude proxy is enabled.
    log_callback:
        Optional callable for progress messages.
    preferred_model:
        OpenRouter model ID to prefer.
    use_database:
        Whether to cache results in SQLite.
    claude_proxy_url:
        URL of the Claude proxy server.
    claude_proxy_model:
        Model to use with the Claude proxy.
    claude_proxy_enabled:
        Whether the Claude proxy is enabled.

    Returns
    -------
    DiscoveryResult
        A fully validated discovery result.

    Raises
    ------
    DiscoveryValidationError
        If the AI output fails schema validation.
    RuntimeError
        If the AI query fails entirely.
    """

    def _safe_log(msg: str) -> None:
        if log_callback:
            try:
                log_callback(msg)
            except Exception:
                pass
        logger.info(msg)

    _safe_log(f"[Bridge] Starting discovery for: {target_url}")

    # ── RUST AGENT-BROWSER MODE (PRIMARY) ────────────────────────────────────
    accessibility_tree = None
    try:
        _safe_log("[Bridge] Attempting Rust Agent-Browser Mode...")
        accessibility_tree = _capture_accessibility_tree(
            target_url,
            _safe_log,
            proxy_enabled=proxy_enabled,
            proxies_list=proxies_list,
            use_custom_user_agents=use_custom_user_agents,
            custom_user_agents_file=custom_user_agents_file,
            fields_sequence=fields_sequence,
        )
    except Exception as e:
        _safe_log(f"[Bridge] Rust Agent-Browser Mode failed: {e}")

    if accessibility_tree:
        _safe_log("[Bridge] Accessibility tree captured. Querying AI...")
        prompt = _RUST_DISCOVERY_PROMPT_TEMPLATE.format(
            target_url=target_url,
            accessibility_tree=accessibility_tree,
        )
        try:
            raw = _ask_ai(
                prompt=prompt,
                api_keys=api_keys,
                preferred_model=preferred_model,
                claude_proxy_url=claude_proxy_url,
                claude_proxy_model=claude_proxy_model,
                claude_proxy_enabled=claude_proxy_enabled,
            )
            result = parse_result(raw)
            _safe_log("[Bridge] Rust Agent-Browser Discovery validated successfully.")
            return result
        except Exception as e:
            _safe_log(f"[Bridge] AI query or validation failed in Rust mode: {e}. Falling back to standard mode...")
    else:
        _safe_log("[Bridge] Rust Agent-Browser Mode unavailable/failed. Falling back to standard mode...")

    # ── STANDARD HTML MODE (FALLBACK) ────────────────────────────────────────
    _safe_log("[Bridge] Initiating Standard HTML Mode fallback...")

    # Step 1: Fetch page HTML
    html = _fetch_page_html(target_url, _safe_log)

    # Step 2: Extract DOM elements
    dom_elements = _extract_dom_elements(html) if html else []
    _safe_log(f"[Bridge] Extracted {len(dom_elements)} interactive DOM elements.")

    # If we couldn't extract any elements from HTML, provide URL context only
    if not dom_elements:
        dom_elements_json = json.dumps(
            [
                {
                    "tag": "NOTE",
                    "text": "Could not fetch page HTML. Please analyze the URL pattern and common login form structures for this domain.",
                }
            ],
            indent=2,
        )
    else:
        dom_elements_json = json.dumps(dom_elements, indent=2)

    # Step 3: Build and send AI prompt
    prompt = _DISCOVERY_PROMPT_TEMPLATE.format(
        target_url=target_url,
        dom_elements_json=dom_elements_json,
    )

    _safe_log("[Bridge] Sending DOM snapshot to AI for analysis...")
    try:
        raw = _ask_ai(
            prompt=prompt,
            api_keys=api_keys,
            preferred_model=preferred_model,
            claude_proxy_url=claude_proxy_url,
            claude_proxy_model=claude_proxy_model,
            claude_proxy_enabled=claude_proxy_enabled,
        )
    except Exception as e:
        logger.error("[Bridge] AI query raised: %s", e)
        raise RuntimeError(f"Discovery pipeline failed for {target_url}: {e}") from e

    _safe_log(f"[Bridge] Raw output received ({len(raw)} keys). Validating...")

    # Step 4: Validate through schema
    try:
        result = parse_result(raw)
    except DiscoveryValidationError:
        logger.warning(
            "[Bridge] Schema validation failed. Raw keys: %s. Errors forwarded to caller.",
            list(raw.keys()) if isinstance(raw, dict) else type(raw).__name__,
        )
        raise

    _safe_log("[Bridge] Discovery validated successfully.")
    return result


def run_and_validate_cached(
    target_url: str,
    api_keys: List[str],
    log_callback: Optional[Callable] = None,
    preferred_model: str = "",
    use_database: bool = True,
    claude_proxy_url: str = "",
    claude_proxy_model: str = "",
    claude_proxy_enabled: bool = False,
    proxy_enabled: bool = False,
    proxies_list: Optional[List[str]] = None,
    use_custom_user_agents: bool = False,
    custom_user_agents_file: str = "",
    fields_sequence: Optional[List[dict]] = None,
    cache_db: Optional[str] = None,
) -> DiscoveryResult:
    """
    Wrapper around ``run_and_validate`` with optional SQLite caching.

    If ``use_database`` is True and a valid cached result exists for
    ``target_url`` (less than 7 days old), it is returned immediately
    without making any AI calls. ``cache_db`` overrides the cache location for
    this call only.
    """
    # Try loading from cache first
    if use_database:
        try:
            cached = _load_from_cache(target_url, db_path=cache_db)
            if cached is not None:
                if log_callback:
                    log_callback(
                        f"[Bridge] Loaded cached discovery result for {target_url}"
                    )
                return cached
        except Exception as e:
            logger.warning("[Bridge] Cache read failed: %s", e)

    # Run fresh discovery
    result = run_and_validate(
        target_url=target_url,
        api_keys=api_keys,
        log_callback=log_callback,
        preferred_model=preferred_model,
        use_database=use_database,
        claude_proxy_url=claude_proxy_url,
        claude_proxy_model=claude_proxy_model,
        claude_proxy_enabled=claude_proxy_enabled,
        proxy_enabled=proxy_enabled,
        proxies_list=proxies_list,
        use_custom_user_agents=use_custom_user_agents,
        custom_user_agents_file=custom_user_agents_file,
        fields_sequence=fields_sequence,
    )

    # Save to cache
    if use_database:
        try:
            _save_to_cache(target_url, result, db_path=cache_db)
            if log_callback:
                log_callback("[Bridge] Discovery result cached to database.")
        except Exception as e:
            logger.warning("[Bridge] Cache write failed: %s", e)

    return result


# ── SQLite Cache ─────────────────────────────────────────────────────────────


def _get_cache_db_path(db_path: Optional[str] = None) -> str:
    """Return the path to the discovery cache database.

    An explicit ``db_path`` wins over ``UC_DISCOVERY_CACHE_DB``, which wins over
    the registry default. Callers that own their own database (`DiscoveryManager`)
    pass the path explicitly rather than mutating the process environment.
    """
    explicit = (db_path or "").strip()
    if explicit:
        parent = os.path.dirname(os.path.abspath(explicit))
        if parent:
            os.makedirs(parent, exist_ok=True)
        return explicit
    override = (os.environ.get(DISCOVERY_CACHE_DB_ENV) or "").strip()
    if override:
        parent = os.path.dirname(os.path.abspath(override))
        if parent:
            os.makedirs(parent, exist_ok=True)
        return override
    base_dir = os.path.dirname(
        os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
    )
    registry_dir = os.path.join(base_dir, "engine", "registry")
    os.makedirs(registry_dir, exist_ok=True)
    return os.path.join(registry_dir, "discovery_results.db")


def _ensure_cache_table(conn: sqlite3.Connection) -> None:
    """Create the cache table if it doesn't exist."""
    conn.execute("""
        CREATE TABLE IF NOT EXISTS discovery_cache (
            url TEXT PRIMARY KEY,
            result_json TEXT NOT NULL,
            created_at REAL NOT NULL
        )
    """)
    conn.commit()


def _load_from_cache(
    target_url: str, db_path: Optional[str] = None
) -> Optional[DiscoveryResult]:
    """Load a cached discovery result if it exists and is less than 7 days old."""
    db_path = _get_cache_db_path(db_path)
    if not os.path.isfile(db_path):
        return None

    conn = sqlite3.connect(db_path, timeout=5)
    try:
        _ensure_cache_table(conn)
        cursor = conn.execute(
            "SELECT result_json, created_at FROM discovery_cache WHERE url = ?",
            (target_url,),
        )
        row = cursor.fetchone()
        if row is None:
            return None

        result_json, created_at = row
        # Check if cache is less than 7 days old
        age_days = (time.time() - created_at) / 86400
        if age_days > 7:
            # Cache too old, delete it
            conn.execute("DELETE FROM discovery_cache WHERE url = ?", (target_url,))
            conn.commit()
            return None

        raw = json.loads(result_json)
        return parse_result(raw)
    except Exception:
        return None
    finally:
        conn.close()


def _save_to_cache(
    target_url: Union[str, Dict[str, DiscoveryResult]],
    result: Optional[DiscoveryResult] = None,
    db_path: Optional[str] = None,
) -> None:
    """Save one or more discovery results to the SQLite cache."""
    db_path = _get_cache_db_path(db_path)
    conn = sqlite3.connect(db_path, timeout=5)
    try:
        _ensure_cache_table(conn)

        if isinstance(target_url, dict):
            now = time.time()
            data = [
                (url, json.dumps(res.to_gui_dict()), now)
                for url, res in target_url.items()
            ]
            conn.executemany(
                """INSERT OR REPLACE INTO discovery_cache (url, result_json, created_at)
                   VALUES (?, ?, ?)""",
                data,
            )
        else:
            if result is None:
                raise ValueError(
                    "result must be provided when saving a single target_url"
                )
            result_dict = result.to_gui_dict()
            conn.execute(
                """INSERT OR REPLACE INTO discovery_cache (url, result_json, created_at)
                   VALUES (?, ?, ?)""",
                (target_url, json.dumps(result_dict), time.time()),
            )
        conn.commit()
    finally:
        conn.close()
