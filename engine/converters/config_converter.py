import os
import json
import re
import zipfile
import urllib.parse
from enum import Enum
from typing import Dict, Any, List, Tuple, Optional

class ConfigFormat(Enum):
    NATIVE = "native"
    LOLI = "loli"      # OpenBullet 1 (.loli)
    OPK = "opk"        # OpenBullet 2 (.opk)
    SVB = "svb"        # SilverBullet (.svb)

class ConversionResult:
    def __init__(self, success: bool, data: Any = None, error: Optional[str] = None):
        self.success = success
        self.data = data
        self.error = error

class ConfigConverter:
    """
    Bidirectional translation and conversion engine between Native Validator Pro v2
    configurations and OpenBullet 1 (.loli), OpenBullet 2 (.opk), and SilverBullet (.svb).
    Includes selector derivation from request bodies, JS statement analysis, and stealth block generation.
    """

    @staticmethod
    def to_native(raw_data: str, file_format: ConfigFormat) -> ConversionResult:
        """
        Parses external config formats (LoliScript, LoliCode, etc.) and translates
        them into the Native config structure.
        """
        try:
            if file_format == ConfigFormat.NATIVE:
                return ConversionResult(True, ConfigConverter._parse_native(raw_data))
            elif file_format in (ConfigFormat.LOLI, ConfigFormat.SVB):
                return ConversionResult(True, ConfigConverter._parse_loli_or_svb(raw_data))
            elif file_format == ConfigFormat.OPK:
                return ConversionResult(False, error="Direct parsing of OPK binary data requires from_opk_bytes method.")
            else:
                return ConversionResult(False, error=f"Unsupported format: {file_format}")
        except Exception as e:
            return ConversionResult(False, error=f"Parsing error: {str(e)}")

    @staticmethod
    def from_opk_bytes(zip_bytes: bytes) -> ConversionResult:
        """
        Loads an OpenBullet 2 .opk file (ZIP package) and parses its contents to native format.

        Handles all real-world OB2 OPK layouts:
          - config.json / Config.json / Configs/config.json (case-insensitive, any depth)
          - Script files: .loli / .lolicode / .loliScript / .script / .lolicode
          - Fallback: first .json file in archive
          - Fallback: treat raw bytes as plain LoliScript text
        """
        import io

        # ── FALLBACK: plain-text LoliScript (not a ZIP) ──────────────────────
        try:
            zipfile.ZipFile(io.BytesIO(zip_bytes))
        except zipfile.BadZipFile:
            try:
                text = zip_bytes.decode("utf-8", errors="ignore").strip()
                if text:
                    parsed = ConfigConverter._parse_loli_or_svb(text)
                    return ConversionResult(True, parsed)
            except Exception as e:
                return ConversionResult(False, error=f"Not a valid ZIP or LoliScript: {e}")

        try:
            with zipfile.ZipFile(io.BytesIO(zip_bytes)) as z:
                names = z.namelist()

                config_json_content = None
                script_content = ""
                fallback_json_name = None

                for filename in names:
                    lower = filename.lower()
                    basename = lower.rsplit("/", 1)[-1]   # last path component

                    # Config JSON — case-insensitive, any directory depth
                    if basename in ("config.json", "config.jsonc") and config_json_content is None:
                        try:
                            config_json_content = z.read(filename).decode("utf-8", errors="ignore")
                        except Exception:
                            pass

                    # LoliScript content — any recognised extension
                    elif (lower.endswith(".loli") or lower.endswith(".lolicode") or
                          lower.endswith(".loliScript".lower()) or lower.endswith(".script") or
                          lower.endswith("script.lolicode") or lower.endswith(".ls")) and not script_content:
                        try:
                            script_content = z.read(filename).decode("utf-8", errors="ignore")
                        except Exception:
                            pass

                    # Track first JSON file as fallback
                    elif lower.endswith(".json") and fallback_json_name is None:
                        fallback_json_name = filename

                # If still no config.json, try the first .json fallback
                if not config_json_content and fallback_json_name:
                    try:
                        config_json_content = z.read(fallback_json_name).decode("utf-8", errors="ignore")
                    except Exception:
                        pass

                # If we have absolutely no JSON at all, but have a script — parse the script directly
                if not config_json_content and not script_content:
                    # Last resort: try every file as text and pick the first decodable one
                    for fname in names:
                        try:
                            raw = z.read(fname).decode("utf-8", errors="ignore")
                            if raw.strip():
                                script_content = raw
                                break
                        except Exception:
                            continue

                if not config_json_content and not script_content:
                    return ConversionResult(
                        False,
                        error=(
                            "Could not find a recognisable config or script file inside the .opk package.\n"
                            f"Archive contents: {', '.join(names) or '(empty)'}"
                        )
                    )

                native_config = ConfigConverter._default_native_dict()

                # ── Parse config.json metadata ────────────────────────────────
                if config_json_content:
                    try:
                        metadata = json.loads(config_json_content)
                        settings = metadata.get("settings", metadata)  # OB2 wraps in "settings"; bare dicts don't
                        for url_key in ("target", "url", "startUrl", "starturl", "StartUrl"):
                            if url_key in settings:
                                native_config["website_target_link"] = settings[url_key]
                                break
                        # OB2 proxy settings
                        proxy_mode = settings.get("proxySettings", {}).get("proxyMode", "")
                        if proxy_mode and proxy_mode.lower() not in ("none", ""):
                            native_config["proxy_mode"] = proxy_mode
                        # Script may be embedded inside config JSON
                        if not script_content:
                            for script_key in ("script", "loliScript", "lolicode", "Script"):
                                if script_key in metadata:
                                    script_content = metadata[script_key]
                                    break
                    except json.JSONDecodeError:
                        # config_json_content is actually a script — treat it as such
                        if not script_content:
                            script_content = config_json_content
                        config_json_content = None

                # ── Parse LoliScript/SVB content ──────────────────────────────
                if script_content:
                    try:
                        parsed_script = ConfigConverter._parse_loli_or_svb(script_content)
                        for k, v in parsed_script.items():
                            if v and v not in ("Enter value here...", "Enter redirect link here..."):
                                native_config[k] = v
                    except Exception:
                        pass

                return ConversionResult(True, native_config)

        except zipfile.BadZipFile:
            return ConversionResult(False, error="The selected file is not a valid .opk / ZIP archive.")
        except Exception as e:
            return ConversionResult(False, error=f"Failed to parse OPK: {str(e)}")


    @staticmethod
    def to_external(native_dict: Dict[str, Any], target_format: ConfigFormat, name: str = "ConvertedConfig") -> ConversionResult:
        """
        Translates a Native config structure to external formats (LoliScript, OPK package, etc.).
        """
        try:
            if target_format == ConfigFormat.NATIVE:
                return ConversionResult(True, ConfigConverter._serialize_native(native_dict))
            elif target_format == ConfigFormat.LOLI:
                return ConversionResult(True, ConfigConverter._serialize_loli(native_dict, name))
            elif target_format == ConfigFormat.SVB:
                return ConversionResult(True, ConfigConverter._serialize_svb(native_dict, name))
            elif target_format == ConfigFormat.OPK:
                return ConversionResult(True, ConfigConverter._serialize_opk(native_dict, name))
            else:
                return ConversionResult(False, error=f"Unsupported target format: {target_format}")
        except Exception as e:
            return ConversionResult(False, error=f"Serialization error: {str(e)}")

    # ----------------------------------------
    # Internal Parsers & Derivation Engines
    # ----------------------------------------

    @staticmethod
    def _default_native_dict() -> Dict[str, Any]:
        return {
            "website_target_link": "Enter value here...",
            "website_valid_link": "Enter value here...",
            "redirect_url": "Enter redirect link here...",
            "css_selector_email": "Enter value here...",
            "sleep_email": "25",
            "css_selector_password": "Enter value here...",
            "sleep_password": "25",
            "css_selector_submit": "Enter value here...",
            "sleep_submit": "25",
            "css_selector_next_button": "Enter value here...",
            "css_selector_next_button_password": "Enter value here...",
            "invalid_redirect": "Enter value here...",
            "invalid_error_selector": "Enter value here...",
            "invalid_inner_html": "Wrong username or password",
            "invalid_outer_html": "Enter value here...",
            "captcha_redirect": "Enter value here...",
            "captcha_error_selector": "Enter value here...",
            "captcha_inner_html": "Wrong captcha",
            "captcha_outer_html": "Enter value here...",
            "redirect_link": "Enter redirect link here...",
            "inner_html_capture": "False",
            "outer_html_capture": "False",
            "telegram_enabled": "False",
            "telegram_bot_token": "",
            "telegram_chat_id": "",
            "openrouter_keys": "",
            "openrouter_model": "",
            "proxy_list_path": "",
            "cookie_list_path": "",
            "isolation_enabled": "True",
            "jitter_enabled": "True",
            "reinstall_enabled": "True",
            "hwid_spoof_enabled": "True",
            "log_ingestion_enabled": "False",
            "log_ingestion_isolate": "True",
            "rektcaptcha_enabled": "True",
            "proxy_enabled": "False",
            "capture_css_selectors": [],
            # --- Extended keys populated by advanced parsing ---
            "captcha_type": "recaptcha_v2",           # recaptcha_v2|hcaptcha|geetest|funcaptcha|image_select|math_captcha|audio_captcha
            "captcha_sitekey": "",                    # Site key extracted from SOLVECAPTCHA commands
            "captcha_pageurl": "",                    # Page URL passed to solver
            "captcha_enterprise": "False",            # Enterprise reCAPTCHA flag
            "captcha_response_field": "g-recaptcha-response",  # DOM field name to inject token into
            "proxy_protocol": "http",                 # http | socks4 | socks5
            "proxy_username": "",                     # Inline proxy auth credentials
            "proxy_password": "",
            "ban_patterns": [],                       # KEY BAN/RETRY pattern strings
            "custom_headers": {},                     # HEADER name->value dict
            "pre_auth_transforms": [],                # FUNCTION block ops [{op, input_var, output_var, params}]
        }

    @staticmethod
    def _parse_native(raw_data: str) -> Dict[str, Any]:
        config = ConfigConverter._default_native_dict()
        lines = raw_data.splitlines()

        # Collectors for indexed sub-keys
        capture_raw: Dict[str, Dict] = {}   # idx -> item dict
        ban_raw:     Dict[str, str]  = {}   # idx -> value
        hdr_key_raw: Dict[str, str]  = {}   # idx -> header name
        hdr_val_raw: Dict[str, str]  = {}   # idx -> header value
        tfm_raw:     Dict[str, Dict] = {}   # idx -> transform dict

        for line in lines:
            line = line.strip()
            if not line or line.startswith("#"):
                continue
            parts = line.split("=", 1)
            if len(parts) != 2:
                continue
            key, value = parts[0].strip(), parts[1].strip()

            # ── scalar keys that exist in the default dict ────────────────
            if key in config and not isinstance(config[key], (list, dict)):
                config[key] = value
                continue

            # ── ban_patterns: ban_pattern_N=value ─────────────────────────
            if key.startswith("ban_pattern_"):
                idx = key[len("ban_pattern_"):]
                ban_raw[idx] = value
                continue

            # ── custom_headers: custom_header_key_N / custom_header_val_N ──
            if key.startswith("custom_header_key_"):
                idx = key[len("custom_header_key_"):]
                hdr_key_raw[idx] = value
                continue
            if key.startswith("custom_header_val_"):
                idx = key[len("custom_header_val_"):]
                hdr_val_raw[idx] = value
                continue

            # ── pre_auth_transforms: transform_N_<field>=value ────────────
            tfm_m = re.match(r'^transform_(\d+)_(.+)$', key)
            if tfm_m:
                idx, field = tfm_m.group(1), tfm_m.group(2)
                tfm_raw.setdefault(idx, {})[field] = value
                continue

            # ── rich captures: cap_N_<field>=value ───────────────────────
            cap_m = re.match(r'^cap_(\d+)_(.+)$', key)
            if cap_m:
                idx, field = cap_m.group(1), cap_m.group(2)
                capture_raw.setdefault(idx, {})[field] = value
                continue

            # ── legacy bare css_selector_key_N / css_selector_N ──────────
            # (kept for backward compatibility with old native files)
            bare_key_m = re.match(r'^css_selector_key_(\d+)$', key)
            if bare_key_m:
                idx = bare_key_m.group(1)
                capture_raw.setdefault(idx, {})["key"] = value
                if "type" not in capture_raw[idx]:
                    capture_raw[idx]["type"] = "css"
                continue
            bare_sel_m = re.match(r'^css_selector_(\d+)$', key)
            if bare_sel_m:
                idx = bare_sel_m.group(1)
                capture_raw.setdefault(idx, {})["selector"] = value
                if "type" not in capture_raw[idx]:
                    capture_raw[idx]["type"] = "css"
                continue

        # ── Rebuild structured lists/dicts ────────────────────────────────
        if ban_raw:
            config["ban_patterns"] = [ban_raw[k] for k in sorted(ban_raw, key=int)]

        if hdr_key_raw or hdr_val_raw:
            headers: Dict[str, str] = {}
            for idx in sorted(set(list(hdr_key_raw) + list(hdr_val_raw)), key=int):
                hname = hdr_key_raw.get(idx, "")
                hval  = hdr_val_raw.get(idx, "")
                if hname:
                    headers[hname] = hval
            config["custom_headers"] = headers

        if tfm_raw:
            config["pre_auth_transforms"] = [
                tfm_raw[k] for k in sorted(tfm_raw, key=int)
            ]

        if capture_raw:
            captures = []
            for idx in sorted(capture_raw, key=int):
                item = capture_raw[idx]
                # normalise boolean fields
                item["is_capture"] = str(item.get("is_capture", "True")).lower() == "true"
                item["recursive"]  = str(item.get("recursive",  "False")).lower() == "true"
                captures.append(item)
            config["capture_css_selectors"] = captures

        return config


    @staticmethod
    def _parse_loli_or_svb(script_content: str) -> Dict[str, Any]:
        """
        Parses LoliScript / SilverBullet scripts into a native configuration dictionary.
        Extracts targets, wait states, derives selectors from HTTP payloads, and analyzes JS blocks.
        """
        config = ConfigConverter._default_native_dict()
        lines = script_content.splitlines()

        # 1. Target URL extraction
        urls = re.findall(r'(?:REQUEST\s+(?:POST|GET|HEAD)\s+|NAVIGATE\s+)"([^"]+)"', script_content, re.IGNORECASE)
        if urls:
            config["website_target_link"] = urls[0]
            if len(urls) > 1:
                config["website_valid_link"] = urls[-1]

        # 2. Extract ElementActions / Selenium-like blocks for form elements
        actions = re.findall(
            r'(?:ELEMENTACTION\s+(SendKeys|Click|Type|WaitForElement|Wait)\s+"([^"]+)"(?:\s+"([^"]+)")?|'
            r'(INPUT|CLICK|TYPE)\s+"([^"]+)"(?:\s+"([^"]+)")?)',
            script_content,
            re.IGNORECASE
        )
        
        last_input_action = None
        for act in actions:
            action_type = (act[0] or act[3] or "").upper()
            selector = act[1] or act[4] or ""
            value = act[2] or act[5] or ""
            
            if action_type in ("SENDKEYS", "TYPE", "INPUT"):
                if "<USER>" in value or "<USERNAME>" in value or "email" in selector.lower() or "user" in selector.lower():
                    config["css_selector_email"] = selector
                    last_input_action = "email"
                elif "<PASS>" in value or "<PASSWORD>" in value or "pass" in selector.lower():
                    config["css_selector_password"] = selector
                    last_input_action = "password"
            elif action_type in ("CLICK", "CLICKACTION"):
                if last_input_action == "email":
                    config["css_selector_next_button"] = selector
                    last_input_action = None
                elif last_input_action == "password" or not config["css_selector_submit"] or config["css_selector_submit"] == "Enter value here...":
                    config["css_selector_submit"] = selector
                    last_input_action = None

        # 3. Request POST body extraction & selector derivation
        for line in lines:
            line_str = line.strip()
            if "CONTENT " in line_str.upper():
                match = re.search(r'\bCONTENT\s+"(.*)"', line_str, re.IGNORECASE)
                if match:
                    body = match.group(1)
                    body_clean = body.replace('\\"', '"')
                    if "<USER>" in body_clean or "<PASS>" in body_clean or "<USERNAME>" in body_clean or "<PASSWORD>" in body_clean:
                        derived_email_selector, derived_pass_selector = ConfigConverter._derive_selectors_from_body(body_clean)
                        if derived_email_selector:
                            config["css_selector_email"] = derived_email_selector
                        if derived_pass_selector:
                            config["css_selector_password"] = derived_pass_selector

        # 4. Javascript block analysis
        js_blocks = re.findall(r'EXECUTEJS\s+"([^"]+)"', script_content, re.IGNORECASE)
        for js_code in js_blocks:
            js_email_sel, js_pass_sel, js_click_sel = ConfigConverter._analyze_js_selectors(js_code)
            if js_email_sel:
                config["css_selector_email"] = js_email_sel
            if js_pass_sel:
                config["css_selector_password"] = js_pass_sel
            if js_click_sel and (not config["css_selector_submit"] or config["css_selector_submit"] == "Enter value here..."):
                config["css_selector_submit"] = js_click_sel

        # 5. Parse KEYCHECK block — full bidirectional mapping
        # Handles: URL redirects, CSS-targeted selectors, source-scoped checks
        # KEY <STATUS> <SCOPE?> <PARAM1?> <CONDITION> "<VALUE>"
        # Examples:
        #   KEY FAIL URL Contains "error=true"          -> invalid_redirect
        #   KEY FAIL CSS "#err" Contains "Wrong pass"   -> invalid_error_selector + invalid_inner_html
        #   KEY FAIL CSS "#err" OuterHTML "<div..."     -> invalid_error_selector + invalid_outer_html
        #   KEY SUCCESS URL Contains "/dashboard"       -> redirect_url
        #   KEY SUCCESS Contains "Welcome"              -> website_valid_link
        #   KEY RETRY URL Contains "/captcha"           -> captcha_redirect
        #   KEY RETRY CSS ".cap" Contains "solve"       -> captcha_error_selector + captcha_inner_html
        # KEY line regex: handles URL scope, CSS-selector scope, and plain body scope.
        # Forms handled:
        #   KEY STATUS Contains "value"
        #   KEY STATUS URL Contains "value"
        #   KEY STATUS CSS "selector" Contains "value"
        #   KEY STATUS CSS "selector" OuterHTML Contains "value"
        _KEY_URL_RE  = re.compile(
            r'^KEY\s+(?P<status>[A-Za-z]+)\s+URL\s+\w+\s+"(?P<value>[^"]+)"', re.IGNORECASE)
        _KEY_CSS_RE  = re.compile(
            r'^KEY\s+(?P<status>[A-Za-z]+)\s+CSS\s+"(?P<sel>[^"]+)"\s+(?P<cond>\w+(?:\s+\w+)?)\s+"(?P<value>[^"]+)"',
            re.IGNORECASE)
        _KEY_PLAIN_RE = re.compile(
            r'^KEY\s+(?P<status>[A-Za-z]+)\s+(?:Contains|Matches|Equals)\s+"(?P<value>[^"]+)"', re.IGNORECASE)

        # Collect ban_patterns separately — BAN never maps to invalid_inner_html
        ban_patterns = list(config.get("ban_patterns", []))

        for line in lines:
            ls = line.strip()
            if not ls.upper().startswith("KEY "):
                continue

            # URL-scoped check
            m = _KEY_URL_RE.match(ls)
            if m:
                status = m.group("status").upper()
                value  = m.group("value")
                if status == "SUCCESS":
                    config["redirect_url"]  = value
                    config["redirect_link"] = value
                elif status in ("FAIL",):
                    config["invalid_redirect"] = value
                elif status == "RETRY":
                    config["captcha_redirect"] = value
                elif status == "BAN":
                    if value not in ban_patterns:
                        ban_patterns.append(value)
                continue

            # CSS-selector-scoped check
            m = _KEY_CSS_RE.match(ls)
            if m:
                status = m.group("status").upper()
                sel    = m.group("sel")
                cond   = m.group("cond").upper().replace(" ", "")
                value  = m.group("value")
                if status == "SUCCESS":
                    if not config["website_valid_link"] or config["website_valid_link"] in ("Enter value here...", ""):
                        config["website_valid_link"] = value
                elif status in ("FAIL",):
                    config["invalid_error_selector"] = sel
                    if "OUTERHTML" in cond:
                        config["invalid_outer_html"] = value
                    else:
                        config["invalid_inner_html"] = value
                elif status == "RETRY":
                    config["captcha_error_selector"] = sel
                    if "OUTERHTML" in cond:
                        config["captcha_outer_html"] = value
                    else:
                        config["captcha_inner_html"] = value
                elif status == "BAN":
                    if value not in ban_patterns:
                        ban_patterns.append(value)
                continue

            # Plain body-text check (no scope keyword)
            m = _KEY_PLAIN_RE.match(ls)
            if m:
                status = m.group("status").upper()
                value  = m.group("value")
                if status == "SUCCESS":
                    config["website_valid_link"] = value
                elif status == "FAIL":
                    config["invalid_inner_html"] = value
                elif status == "RETRY":
                    config["captcha_inner_html"] = value
                elif status == "BAN":
                    if value not in ban_patterns:
                        ban_patterns.append(value)

        if ban_patterns:
            config["ban_patterns"] = ban_patterns

        # 6. Parse PARSE blocks — full multi-source, multi-type, multi-flag, VAR/CAP
        # Canonical form:
        #   PARSE "<source>" <TYPE> "<param1>" "<param2>" [Recursive=TRUE] [Prefix="x"] [Suffix="y"]
        #   -> CAP "<label>"  |  -> VAR "<label>"
        _PARSE_RE = re.compile(
            r'PARSE\s+"(?P<source>[^"]*)"\s+'
            r'(?P<ptype>CSS|LR|JSON|REGEX)\s+'
            r'"(?P<param1>[^"]+)"'
            r'(?:\s+"(?P<param2>[^"]+)")?'
            r'(?P<flags>(?:\s+\w+=(?:TRUE|FALSE|"[^"]*"))*)'
            r'\s+->\s+(?P<dest>CAP|VAR)\s+"(?P<label>[^"]+)"',
            re.IGNORECASE
        )
        capture_selectors = []
        for pm in _PARSE_RE.finditer(script_content):
            source   = pm.group("source")   or "<SOURCE>"
            ptype    = pm.group("ptype").upper()
            param1   = pm.group("param1")   or ""
            param2   = pm.group("param2")   or ""
            flags_raw = pm.group("flags")   or ""
            dest     = pm.group("dest").upper()
            label    = pm.group("label")    or ""

            # Parse inline flags
            recursive = bool(re.search(r'Recursive=TRUE', flags_raw, re.IGNORECASE))
            prefix_m  = re.search(r'Prefix="([^"]*)"', flags_raw, re.IGNORECASE)
            suffix_m  = re.search(r'Suffix="([^"]*)"', flags_raw, re.IGNORECASE)
            cap_prefix = prefix_m.group(1) if prefix_m else ""
            cap_suffix = suffix_m.group(1) if suffix_m else ""

            item: dict = {
                "key":        label,
                "type":       ptype.lower(),
                "source":     source,
                "is_capture": dest == "CAP",
                "recursive":  recursive,
            }
            if cap_prefix:
                item["prefix"] = cap_prefix
            if cap_suffix:
                item["suffix"] = cap_suffix

            if ptype == "CSS":
                item["selector"]  = param1
                item["attribute"] = param2 if param2 else "textContent"
            elif ptype == "LR":
                item["left"]  = param1
                item["right"] = param2
            elif ptype == "JSON":
                item["path"] = param1
            elif ptype == "REGEX":
                item["pattern"] = param1

            capture_selectors.append(item)

        if capture_selectors:
            config["capture_css_selectors"] = capture_selectors

        # 7. Reconstruct dynamic fields sequence for GUI DND compatibility
        fields_seq = []
        import time
        custom_idx = 1
        
        # We start with the target url block if URLs were extracted
        if urls:
            fields_seq.append({
                "id": "website_target_link",
                "type": "default",
                "label": "Website Target Link (Required):",
                "var_name": "website_target_link"
            })
            
        # Parse commands in order
        for line in lines:
            line_str = line.strip()
            if not line_str or line_str.startswith("#") or line_str.startswith("["):
                continue
                
            # Match NAVIGATE (if url is different or multiple NAVIGATEs)
            nav_match = re.match(r'^NAVIGATE\s+"([^"]+)"', line_str, re.IGNORECASE)
            if nav_match:
                if not any(f["id"] == "website_target_link" for f in fields_seq):
                    fields_seq.append({
                        "id": "website_target_link",
                        "type": "default",
                        "label": "Website Target Link (Required):",
                        "var_name": "website_target_link"
                    })
                continue
                
            # Match ELEMENTACTION
            el_match = re.match(r'^ELEMENTACTION\s+([A-Za-z]+)\s+"([^"]+)"(?:\s+"([^"]+)")?', line_str, re.IGNORECASE)
            if el_match:
                action_type, selector, value = el_match.groups()
                action_type = action_type.upper()
                value = value or ""
                
                if action_type == "SENDKEYS" or action_type == "TYPE":
                    if "<USER>" in value or "<USERNAME>" in value:
                        fields_seq.append({
                            "id": "css_selector_email",
                            "type": "default",
                            "label": "CSS Selector for Email / Username (Required):",
                            "var_name": "css_selector_email",
                            "selector": selector
                        })
                    elif "<PASS>" in value or "<PASSWORD>" in value:
                        fields_seq.append({
                            "id": "css_selector_password",
                            "type": "default",
                            "label": "CSS Selector for Password (Required):",
                            "var_name": "css_selector_password",
                            "selector": selector
                        })
                    else:
                        fields_seq.append({
                            "id": f"custom_field_{int(time.time())}_{custom_idx}",
                            "type": "custom_text",
                            "label": f"Custom Text {custom_idx}",
                            "var_name": f"custom_field_{int(time.time())}_{custom_idx}",
                            "selector": selector,
                            "value": value
                        })
                        custom_idx += 1
                elif action_type == "CLICK":
                    if "next" in selector.lower():
                        if "pass" in selector.lower() or "pwd" in selector.lower():
                            fields_seq.append({
                                "id": "css_selector_next_button_password",
                                "type": "default",
                                "label": "CSS Selector for Next Button (Optional):",
                                "var_name": "css_selector_next_button_password",
                                "selector": selector
                            })
                        else:
                            fields_seq.append({
                                "id": "css_selector_next_button",
                                "type": "default",
                                "label": "CSS Selector for Next Button (Optional):",
                                "var_name": "css_selector_next_button",
                                "selector": selector
                            })
                    elif "submit" in selector.lower() or "login" in selector.lower() or "signin" in selector.lower() or not any(f["id"] == "css_selector_submit" for f in fields_seq):
                        fields_seq.append({
                            "id": "css_selector_submit",
                            "type": "default",
                            "label": "CSS Selector for Submit / Login Button (Required):",
                            "var_name": "css_selector_submit",
                            "selector": selector
                        })
                    else:
                        fields_seq.append({
                            "id": f"custom_field_{int(time.time())}_{custom_idx}",
                            "type": "custom_click",
                            "label": f"Custom Click {custom_idx}",
                            "var_name": f"custom_field_{int(time.time())}_{custom_idx}",
                            "selector": selector
                        })
                        custom_idx += 1
                continue
                
            # Match UTILITY Delay
            delay_match = re.match(r'^UTILITY\s+Delay\s+"([^"]+)"', line_str, re.IGNORECASE)
            if delay_match:
                val = delay_match.group(1)
                try:
                    seconds = str(float(val) / 1000.0)
                except Exception:
                    seconds = val
                fields_seq.append({
                    "id": f"custom_field_{int(time.time())}_{custom_idx}",
                    "type": "custom_sleep",
                    "label": f"Custom Sleep {custom_idx}",
                    "var_name": f"custom_field_{int(time.time())}_{custom_idx}",
                    "value": seconds
                })
                custom_idx += 1
                continue

        # If we reconstructed fields, set it in the configuration
        if fields_seq:
            config["fields_sequence"] = fields_seq

        # Parse settings block — proxy type, auth, and proxy enable flags
        settings_match = re.search(r'\[SETTINGS\]\s*(\{.*?\})', script_content, re.DOTALL | re.IGNORECASE)
        if settings_match:
            try:
                settings_json = json.loads(settings_match.group(1))
                if settings_json.get("NeedsProxies") or settings_json.get("needsProxies"):
                    config["proxy_enabled"] = "True"
                    if not config["proxy_list_path"]:
                        config["proxy_list_path"] = "configs/proxies.txt"
                if settings_json.get("OnlySocks") or settings_json.get("onlySocks"):
                    config["proxy_protocol"] = "socks5"
            except Exception:
                pass

        # Parse inline proxy credentials from USEPROXY / PROXY commands
        # Format: PROXY socks5://user:pass@host:port  OR  USEPROXY host:port:user:pass
        proxy_cred_match = re.search(
            r'(?:USEPROXY|PROXY)\s+(?:(socks[45]|http)://)?(?:([^:]+):([^@]+)@)?([^:\s]+):(\d+)',
            script_content, re.IGNORECASE
        )
        if proxy_cred_match:
            proto, usr, pwd, host, port = proxy_cred_match.groups()
            if proto:
                config["proxy_protocol"] = proto.lower()
            if usr:
                config["proxy_username"] = usr
            if pwd:
                config["proxy_password"] = pwd
            config["proxy_enabled"] = "True"

        # Parse KEY BAN and RETRY patterns as ban_patterns for retry heuristics
        ban_patterns = []
        for line in lines:
            ls = line.strip()
            ban_match = re.match(r'^KEY\s+(BAN|RETRY)\s+(?:[A-Za-z]+\s+)?"([^"]+)"', ls, re.IGNORECASE)
            if ban_match:
                ban_patterns.append(ban_match.group(2))
        if ban_patterns:
            config["ban_patterns"] = ban_patterns
            # Map first ban pattern to captcha_error_selector if it smells like a captcha
            captcha_terms = ("captcha", "challenge", "robot", "bot", "verify", "blocked", "rate")
            for bp in ban_patterns:
                if any(t in bp.lower() for t in captcha_terms):
                    config["captcha_error_selector"] = bp
                    break

        # Parse custom HEADER / SETHEADER blocks
        header_matches = re.findall(
            r'(?:SETHEADER|HEADER)\s+"([^"]+)"\s+"([^"]+)"',
            script_content, re.IGNORECASE
        )
        if header_matches:
            config["custom_headers"] = {hname: hval for hname, hval in header_matches}

        # Parse COOKIEJAR / SETCOOKIE / BROWSERACTION SetCookie -> cookie_list_path hint
        if re.search(r'(COOKIEJAR|SETCOOKIE|BROWSERACTION\s+SetCookie)', script_content, re.IGNORECASE):
            if not config.get("cookie_list_path"):
                config["cookie_list_path"] = "configs/cookies.txt"

        # Parse multi-type CAPTCHA via unified SOLVECAPTCHA regex
        # Matches: SOLVECAPTCHA <TypeWord> "sitekey" "pageurl" -> VAR "name"
        _SOLVECAP_PAT = re.compile(
            r'SOLVECAPTCHA\s+(\S+)\s+"([^"]*)"\s+"([^"]*)"',
            re.IGNORECASE
        )
        solvecap_match = _SOLVECAP_PAT.search(script_content)
        _BARE_TYPE_MAP = {
            "HCAPTCHA":    ("hcaptcha",    "h-captcha-response"),
            "GEETEST":     ("geetest",     ""),
            "FUNCAPTCHA":  ("funcaptcha",  ""),
            "RECAPTCHAV3": ("recaptcha_v3","g-recaptcha-response"),
        }
        _WORD_TYPE = {
            "recaptchav2": ("recaptcha_v2", "g-recaptcha-response"),
            "recaptchav3": ("recaptcha_v3", "g-recaptcha-response"),
            "hcaptcha":    ("hcaptcha",     "h-captcha-response"),
            "geetest":     ("geetest",      ""),
            "funcaptcha":  ("funcaptcha",   ""),
            "imagetotext": ("image_select",  ""),
            "audiocaptcha":("audio_captcha", ""),
        }
        if solvecap_match:
            type_word  = solvecap_match.group(1).lower().replace("-", "")
            sitekey    = solvecap_match.group(2)
            pageurl    = solvecap_match.group(3)
            ctype, resp_field = _WORD_TYPE.get(type_word, ("recaptcha_v2", "g-recaptcha-response"))
            config["rektcaptcha_enabled"]  = "True"
            config["captcha_type"]         = ctype
            config["captcha_sitekey"]      = sitekey
            config["captcha_pageurl"]      = pageurl
            if resp_field:
                config["captcha_response_field"] = resp_field
            if not config.get("website_target_link") or config["website_target_link"] == "Enter value here...":
                config["website_target_link"] = pageurl
            curr_val = config.get("captcha_inner_html", "")
            if not curr_val or curr_val in ("Wrong captcha", "Enter value here..."):
                config["captcha_inner_html"] = "solve, captcha, challenge"
        else:
            for kw, (ctype, resp_field) in _BARE_TYPE_MAP.items():
                if kw in script_content.upper():
                    config["rektcaptcha_enabled"] = "True"
                    config["captcha_type"]        = ctype
                    if resp_field:
                        config["captcha_response_field"] = resp_field
                    curr_val = config.get("captcha_inner_html", "")
                    if not curr_val or curr_val in ("Wrong captcha", "Enter value here..."):
                        config["captcha_inner_html"] = "solve, captcha, challenge"
                    break
            if "CAPTCHA" in script_content.upper() and config.get("rektcaptcha_enabled") != "True":
                config["rektcaptcha_enabled"] = "True"
                curr_val = config.get("captcha_inner_html", "")
                if not curr_val or curr_val in ("Wrong captcha", "Enter value here..."):
                    config["captcha_inner_html"] = "solve, captcha, challenge"

        # Parse FUNCTION transform blocks (MD5, SHA256, BASE64, URLENCODE, etc.)
        func_ops = {
            "MD5": "md5", "SHA256": "sha256", "SHA1": "sha1",
            "BASE64ENCODE": "base64encode", "BASE64DECODE": "base64decode",
            "URLENCODE": "urlencode", "URLDECODE": "urldecode",
            "HMACSHA256": "hmacsha256",
        }
        pre_transforms = []
        for line in lines:
            ls = line.strip()
            func_match = re.match(
                r'^FUNCTION\s+([A-Za-z0-9]+)\s+"([^"]+)"(?:\s+"([^"]+)")?\s+->\s+VAR\s+"([^"]+)"',
                ls, re.IGNORECASE
            )
            if func_match:
                op_raw, input_val, extra_param, output_var = func_match.groups()
                op_key = func_ops.get(op_raw.upper(), op_raw.lower())
                transform = {"op": op_key, "input": input_val, "output": output_var}
                if extra_param:
                    transform["param"] = extra_param
                pre_transforms.append(transform)
        if pre_transforms:
            config["pre_auth_transforms"] = pre_transforms

        # Enable isolation, hwid spoofing, and jitter by default if script has fingerprint overrides
        if "EXECUTEJS" in script_content or "Delay" in script_content:
            config["hwid_spoof_enabled"] = "True"
            config["isolation_enabled"] = "True"
            config["jitter_enabled"] = "True"

        return config



    @staticmethod
    def _derive_selectors_from_body(body: str) -> Tuple[Optional[str], Optional[str]]:
        """
        Derives CSS selectors by parsing URL-encoded or JSON payload structures and mapping
        keys corresponding to user credentials to HTML attributes (e.g. input[name='user']).
        """
        email_sel = None
        pass_sel = None
        
        # Check if JSON
        if body.strip().startswith("{") and body.strip().endswith("}"):
            try:
                data = json.loads(body)
                for k, v in data.items():
                    val_str = str(v)
                    if "<USER>" in val_str or "<USERNAME>" in val_str:
                        email_sel = f"input[name='{k}'], [name='{k}']"
                    elif "<PASS>" in val_str or "<PASSWORD>" in val_str:
                        pass_sel = f"input[name='{k}'], [name='{k}']"
            except Exception:
                pass
        else:
            # URL-encoded query parameters
            try:
                pairs = urllib.parse.parse_qsl(body, keep_blank_values=True)
                for k, v in pairs:
                    if "<USER>" in v or "<USERNAME>" in v:
                        email_sel = f"input[name='{k}'], [name='{k}']"
                    elif "<PASS>" in v or "<PASSWORD>" in v:
                        pass_sel = f"input[name='{k}'], [name='{k}']"
            except Exception:
                pass
                
        return email_sel, pass_sel

    @staticmethod
    def _analyze_js_selectors(js_code: str) -> Tuple[Optional[str], Optional[str], Optional[str]]:
        """
        Extracts DOM selectors by analyzing document queries inside EXECUTEJS statements.
        Handles querySelector, getElementById, getElementsByName, getElementsByClassName.
        """
        email_sel = None
        pass_sel = None
        click_sel = None

        # Helper matching querySelector('selector')
        q_matches = re.findall(r'document\.querySelector\([\'"]([^\'"]+)[\'"]\)(?:\.value|\.click\(\))?', js_code)
        # Helper matching getElementById('id')
        id_matches = re.findall(r'document\.getElementById\([\'"]([^\'"]+)[\'"]\)', js_code)
        # Helper matching getElementsByName('name')
        name_matches = re.findall(r'document\.getElementsByName\([\'"]([^\'"]+)[\'"]\)', js_code)
        # Helper matching getElementsByClassName('class')
        class_matches = re.findall(r'document\.getElementsByClassName\([\'"]([^\'"]+)[\'"]\)', js_code)

        # Parse assignments or invocations in JS code
        # e.g., selector.value = '<USER>'
        for match in q_matches:
            if "<USER>" in js_code or "<USERNAME>" in js_code:
                if any(x in match.lower() for x in ("user", "mail", "login")):
                    email_sel = match
            if "<PASS>" in js_code or "<PASSWORD>" in js_code:
                if "pass" in match.lower():
                    pass_sel = match
            if ".click()" in js_code or "submit" in match.lower() or "btn" in match.lower():
                click_sel = match

        for match in id_matches:
            selector = f"#{match}"
            if "<USER>" in js_code:
                if any(x in match.lower() for x in ("user", "mail", "login")):
                    email_sel = selector
            if "<PASS>" in js_code:
                if "pass" in match.lower():
                    pass_sel = selector
            if ".click()" in js_code or "submit" in match.lower():
                click_sel = selector

        for match in name_matches:
            selector = f"[name='{match}']"
            if "<USER>" in js_code:
                if any(x in match.lower() for x in ("user", "mail", "login")):
                    email_sel = selector
            if "<PASS>" in js_code:
                if "pass" in match.lower():
                    pass_sel = selector

        for match in class_matches:
            selector = f".{match}"
            if ".click()" in js_code or "submit" in match.lower():
                click_sel = selector

        return email_sel, pass_sel, click_sel

    # ----------------------------------------
    # Internal Serializers
    # ----------------------------------------

    @staticmethod
    def _serialize_native(config: Dict[str, Any]) -> str:
        lines = []

        # ── scalar/simple keys ────────────────────────────────────────────
        _SKIP = {"capture_css_selectors", "ban_patterns", "custom_headers", "pre_auth_transforms"}
        for k, v in config.items():
            if k in _SKIP:
                continue
            lines.append(f"{k}={v}")

        # ── ban_patterns ──────────────────────────────────────────────────
        for idx, bp in enumerate(config.get("ban_patterns", []), start=1):
            lines.append(f"ban_pattern_{idx}={bp}")

        # ── custom_headers ────────────────────────────────────────────────
        for idx, (hname, hval) in enumerate(
            (config.get("custom_headers") or {}).items(), start=1
        ):
            lines.append(f"custom_header_key_{idx}={hname}")
            lines.append(f"custom_header_val_{idx}={hval}")

        # ── pre_auth_transforms ───────────────────────────────────────────
        for idx, tfm in enumerate(config.get("pre_auth_transforms", []), start=1):
            for field, val in tfm.items():
                lines.append(f"transform_{idx}_{field}={val}")

        # ── rich capture_css_selectors ────────────────────────────────────
        # Stores full metadata so round-trip preserves source, type, attribute, flags.
        for idx, item in enumerate(config.get("capture_css_selectors", []), start=1):
            for field, val in item.items():
                lines.append(f"cap_{idx}_{field}={val}")

        return "\n".join(lines) + "\n"

    @staticmethod
    def _serialize_loli(config: Dict[str, Any], name: str) -> str:
        """
        Serializes native config to OpenBullet 1 (.loli) LoliScript format.
        Generates fully modular element waits, anti-fingerprint bypasses, and explicit keychecks.
        """
        loli_lines = []
        loli_lines.append("[SETTINGS]")

        has_proxies   = str(config.get("proxy_enabled")).lower() == "true" or bool(config.get("proxy_list_path"))
        proxy_proto   = config.get("proxy_protocol", "http").lower()
        only_socks    = proxy_proto in ("socks4", "socks5")

        settings_dict = {
            "Name": name,
            "SuggestedBots": 100,
            "LastModified": "2026-07-02T00:00:00",
            "AdditionalInfo": "Translated via Validator Pro v2 ConfigConverter Engine",
            "Author": "ValidatorProV2",
            "Version": "1.0.0",
            "IgnoreResponseSize": False,
            "NeedsProxies": has_proxies,
            "OnlySocks": only_socks,
            "OnlySsl": False,
            "MaxRedirects": 8,
            "EncodeCredentials": False,
        }
        loli_lines.append(json.dumps(settings_dict, indent=2))
        loli_lines.append("")
        loli_lines.append("[SCRIPT]")

        # 1. Clear state and bypass webdriver flags (initial setup)
        if has_proxies:
            # Build full proxy URI with credentials if present
            proxy_user = config.get("proxy_username", "")
            proxy_pass = config.get("proxy_password", "")
            if proxy_user and proxy_pass:
                loli_lines.append(f'// Bind {proxy_proto} proxies with credentials')
                loli_lines.append(f'USEPROXY {proxy_proto}://{proxy_user}:{proxy_pass}@<proxy_host>:<proxy_port>')
            else:
                loli_lines.append(f'// Bind {proxy_proto} proxies dynamically with residential rotation')
                loli_lines.append('USEPROXY TRUE')
            
        if str(config.get("isolation_enabled", "True")).lower() == "true":
            loli_lines.append('BROWSERACTION ClearCookies')
            loli_lines.append('EXECUTEJS "window.localStorage.clear(); window.sessionStorage.clear();"')
            
        loli_lines.append('EXECUTEJS "Object.defineProperty(navigator, \'webdriver\', {get: () => undefined})"')
        loli_lines.append('EXECUTEJS "window.chrome = {runtime: {}}"')
        
        # 2026-grade TLS & hardware fingerprint spoofing
        if str(config.get("hwid_spoof_enabled", "True")).lower() == "true":
            loli_lines.append('// Spoof WebGL fingerprint vendor and renderer')
            loli_lines.append('EXECUTEJS "const getParam = WebGLRenderingContext.prototype.getParameter; WebGLRenderingContext.prototype.getParameter = function(p) { if (p===37445) return \'Intel Inc.\'; if (p===37446) return \'Intel(R) Iris(TM) Plus Graphics 640\'; return getParam.apply(this, arguments); };"')
            loli_lines.append('// Spoof AudioContext channel latency and sampleRate')
            loli_lines.append('EXECUTEJS "const origGetChannelData = AudioBuffer.prototype.getChannelData; AudioBuffer.prototype.getChannelData = function() { const data = origGetChannelData.apply(this, arguments); for (let i=0; i<data.length; i+=100) { data[i] += (Math.random() - 0.5) * 1e-5; } return data; };"')
            loli_lines.append('// Spoof Screen and Client dimensions')
            loli_lines.append('EXECUTEJS "Object.defineProperty(window.screen, \'width\', {get: () => 1920}); Object.defineProperty(window.screen, \'height\', {get: () => 1080});"')
            
        # Human Jitter simulation
        if str(config.get("jitter_enabled", "True")).lower() == "true":
            loli_lines.append('// Jitter delay')
            loli_lines.append('UTILITY Delay "1500"')

        fields_seq = config.get("fields_sequence")
        if fields_seq:
            # Reorder-preserving serialization based on the active GUI fields sequence
            for field in fields_seq:
                f_id = field.get("id")
                f_type = field.get("type", "default")
                
                if f_id == "website_target_link":
                    url = config.get("website_target_link", "https://example.com")
                    loli_lines.append(f'NAVIGATE "{url}"')
                elif f_id == "css_selector_email":
                    sel = config.get("css_selector_email", "")
                    if sel and sel != "Enter value here...":
                        loli_lines.append(f'ELEMENTACTION WaitForElement "{sel}"')
                        loli_lines.append(f'ELEMENTACTION SendKeys "{sel}" "<USER>"')
                elif f_id == "css_selector_next_button":
                    sel = config.get("css_selector_next_button", "")
                    if sel and sel != "Enter value here...":
                        loli_lines.append(f'ELEMENTACTION Click "{sel}"')
                        loli_lines.append(f'UTILITY Delay "{config.get("sleep_email", "25")}00"')
                elif f_id == "css_selector_password":
                    sel = config.get("css_selector_password", "")
                    if sel and sel != "Enter value here...":
                        loli_lines.append(f'ELEMENTACTION WaitForElement "{sel}"')
                        loli_lines.append(f'ELEMENTACTION SendKeys "{sel}" "<PASS>"')
                elif f_id == "css_selector_next_button_password":
                    sel = config.get("css_selector_next_button_password", "")
                    if sel and sel != "Enter value here...":
                        loli_lines.append(f'ELEMENTACTION Click "{sel}"')
                        loli_lines.append(f'UTILITY Delay "{config.get("sleep_password", "25")}00"')
                elif f_id == "css_selector_submit":
                    sel = config.get("css_selector_submit", "")
                    if sel and sel != "Enter value here...":
                        loli_lines.append(f'ELEMENTACTION WaitForElement "{sel}"')
                        loli_lines.append(f'ELEMENTACTION Click "{sel}"')
                        loli_lines.append(f'UTILITY Delay "{config.get("sleep_submit", "25")}00"')
                elif f_type == "custom_text":
                    sel = field.get("selector", "")
                    val = field.get("value", "")
                    if sel and val:
                        loli_lines.append(f'ELEMENTACTION WaitForElement "{sel}"')
                        loli_lines.append(f'ELEMENTACTION SendKeys "{sel}" "{val}"')
                elif f_type == "custom_click":
                    sel = field.get("selector", "")
                    if sel:
                        loli_lines.append(f'ELEMENTACTION WaitForElement "{sel}"')
                        loli_lines.append(f'ELEMENTACTION Click "{sel}"')
                elif f_type == "custom_sleep":
                    val = field.get("value", "5")
                    try:
                        val_ms = int(float(val) * 1000)
                        loli_lines.append(f'UTILITY Delay "{val_ms}"')
                    except Exception:
                        loli_lines.append(f'UTILITY Delay "{val}"')
        else:
            # Fallback to standard sequence
            loli_lines.append(f'NAVIGATE "{config.get("website_target_link", "https://example.com")}"')
            
            # Email input with element wait
            email_sel = config.get("css_selector_email", "")
            if email_sel and email_sel != "Enter value here...":
                loli_lines.append(f'ELEMENTACTION WaitForElement "{email_sel}"')
                loli_lines.append(f'ELEMENTACTION SendKeys "{email_sel}" "<USER>"')
                
            # Email Transition Button
            next_sel = config.get("css_selector_next_button", "")
            if next_sel and next_sel != "Enter value here...":
                loli_lines.append(f'ELEMENTACTION Click "{next_sel}"')
                loli_lines.append(f'UTILITY Delay "{config.get("sleep_email", "25")}00"')
                
            # Password input with element wait
            pass_sel = config.get("css_selector_password", "")
            if pass_sel and pass_sel != "Enter value here...":
                loli_lines.append(f'ELEMENTACTION WaitForElement "{pass_sel}"')
                loli_lines.append(f'ELEMENTACTION SendKeys "{pass_sel}" "<PASS>"')

            # Password Transition Button
            next_pass_sel = config.get("css_selector_next_button_password", "")
            if next_pass_sel and next_pass_sel != "Enter value here...":
                loli_lines.append(f'ELEMENTACTION Click "{next_pass_sel}"')
                loli_lines.append(f'UTILITY Delay "{config.get("sleep_password", "25")}00"')

            # Final Submit Button click and wait state
            submit_sel = config.get("css_selector_submit", "")
            if submit_sel and submit_sel != "Enter value here...":
                loli_lines.append(f'ELEMENTACTION WaitForElement "{submit_sel}"')
                loli_lines.append(f'ELEMENTACTION Click "{submit_sel}"')
                loli_lines.append(f'UTILITY Delay "{config.get("sleep_submit", "25")}00"')

        # --- FUNCTION transform blocks (pre-auth transforms) ---
        for transform in config.get("pre_auth_transforms", []):
            op       = transform.get("op", "").upper()
            inp      = transform.get("input", "")
            out      = transform.get("output", "")
            param    = transform.get("param", "")
            op_loli  = {
                "MD5": "MD5", "SHA256": "SHA256", "SHA1": "SHA1",
                "BASE64ENCODE": "Base64Encode", "BASE64DECODE": "Base64Decode",
                "URLENCODE": "UrlEncode", "URLDECODE": "UrlDecode",
                "HMACSHA256": "HmacSHA256",
            }.get(op, op.capitalize())
            if inp and out:
                if param:
                    loli_lines.append(f'FUNCTION {op_loli} "{inp}" "{param}" -> VAR "{out}"')
                else:
                    loli_lines.append(f'FUNCTION {op_loli} "{inp}" -> VAR "{out}"')

        # --- Custom request headers ---
        for hname, hval in config.get("custom_headers", {}).items():
            loli_lines.append(f'SETHEADER "{hname}" "{hval}"')

        # --- Cookie warmup injection from cookie_list_path ---
        cookie_path = config.get("cookie_list_path", "")
        if cookie_path:
            loli_lines.append(f'// Load cookies from {cookie_path}')
            loli_lines.append('BROWSERACTION SetCookie "<cookie_name>" "<cookie_value>"')

        # Solve CAPTCHA — type-aware multi-dispatcher
        if str(config.get("rektcaptcha_enabled", "True")).lower() == "true":
            ctype       = config.get("captcha_type", "recaptcha_v2").lower()
            sitekey     = config.get("captcha_sitekey", "") or "6Le-wvkSAAAAAPBqCwGg2Jvq3w4Vw2CY4oG7ja3w"
            pageurl     = config.get("captcha_pageurl", "") or config.get("website_target_link", "https://example.com")
            resp_field  = config.get("captcha_response_field", "g-recaptcha-response")

            _TYPE_LOLI = {
                "recaptcha_v2":  f'SOLVECAPTCHA ReCaptchaV2 "{sitekey}" "{pageurl}" -> VAR "captcha_token"',
                "recaptcha_v3":  f'SOLVECAPTCHA ReCaptchaV3 "{sitekey}" "{pageurl}" -> VAR "captcha_token"',
                "hcaptcha":      f'SOLVECAPTCHA HCaptcha "{sitekey}" "{pageurl}" -> VAR "captcha_token"',
                "geetest":       f'SOLVECAPTCHA GeeTest "{sitekey}" "{pageurl}" -> VAR "captcha_token"',
                "funcaptcha":    f'SOLVECAPTCHA FunCaptcha "{sitekey}" "{pageurl}" -> VAR "captcha_token"',
                "image_select":  f'SOLVECAPTCHA ImageToText "{pageurl}" -> VAR "captcha_token"',
                "math_captcha":  f'SOLVECAPTCHA ImageToText "{pageurl}" -> VAR "captcha_token"',
                "audio_captcha": f'SOLVECAPTCHA AudioCaptcha "{pageurl}" -> VAR "captcha_token"',
            }
            loli_lines.append(f'// Solve {ctype} challenge')
            loli_lines.append(_TYPE_LOLI.get(ctype, _TYPE_LOLI["recaptcha_v2"]))
            # Inject solved token into the correct DOM response field
            if resp_field:
                loli_lines.append(
                    f'EXECUTEJS "var f=document.getElementById(\'{resp_field}\') || '
                    f'document.querySelector(\'[name=\\"{resp_field}\\"]\'); '
                    f'if(f) f.value=\'<captcha_token>\';"'
                )

        # 5. Key Checks — full bidirectional serialization
        loli_lines.append("KEYCHECK")

        # SUCCESS conditions
        redirect_url = config.get("redirect_url", "")
        valid_link   = config.get("website_valid_link", "")
        _PLACEHOLDER = ("Enter value here...", "Enter redirect link here...", "")

        if redirect_url and redirect_url not in _PLACEHOLDER:
            loli_lines.append(f'  KEY SUCCESS URL Contains "{redirect_url}"')
        if valid_link and valid_link not in _PLACEHOLDER:
            loli_lines.append(f'  KEY SUCCESS Contains "{valid_link}"')

        # FAIL conditions
        invalid_redirect = config.get("invalid_redirect", "")
        invalid_sel      = config.get("invalid_error_selector", "")
        invalid_inner    = config.get("invalid_inner_html", "")
        invalid_outer    = config.get("invalid_outer_html", "")

        if invalid_redirect and invalid_redirect not in _PLACEHOLDER:
            loli_lines.append(f'  KEY FAIL URL Contains "{invalid_redirect}"')
        if invalid_sel and invalid_sel not in _PLACEHOLDER:
            if invalid_outer and invalid_outer not in _PLACEHOLDER:
                loli_lines.append(f'  KEY FAIL CSS "{invalid_sel}" OuterHTML Contains "{invalid_outer}"')
            if invalid_inner and invalid_inner not in _PLACEHOLDER:
                loli_lines.append(f'  KEY FAIL CSS "{invalid_sel}" Contains "{invalid_inner}"')
        elif invalid_inner and invalid_inner not in _PLACEHOLDER:
            loli_lines.append(f'  KEY FAIL Contains "{invalid_inner}"')

        # RETRY conditions (captcha)
        captcha_redirect = config.get("captcha_redirect", "")
        captcha_sel      = config.get("captcha_error_selector", "")
        captcha_inner    = config.get("captcha_inner_html", "")
        captcha_outer    = config.get("captcha_outer_html", "")

        if captcha_redirect and captcha_redirect not in _PLACEHOLDER:
            loli_lines.append(f'  KEY RETRY URL Contains "{captcha_redirect}"')
        if captcha_sel and captcha_sel not in _PLACEHOLDER:
            if captcha_outer and captcha_outer not in _PLACEHOLDER:
                loli_lines.append(f'  KEY RETRY CSS "{captcha_sel}" OuterHTML Contains "{captcha_outer}"')
            if captcha_inner and captcha_inner not in _PLACEHOLDER:
                loli_lines.append(f'  KEY RETRY CSS "{captcha_sel}" Contains "{captcha_inner}"')
        elif captcha_inner and captcha_inner not in _PLACEHOLDER:
            loli_lines.append(f'  KEY RETRY Contains "{captcha_inner}"')

        # BAN patterns
        for bp in config.get("ban_patterns", []):
            loli_lines.append(f'  KEY BAN Contains "{bp}"')

        # 6. Captures — full multi-source, multi-type, multi-flag, VAR/CAP serialization
        for item in config.get("capture_css_selectors", []):
            key      = item.get("key", "")
            ptype    = item.get("type", "css").lower()
            source   = item.get("source", "<SOURCE>") or "<SOURCE>"
            is_cap   = item.get("is_capture", True)
            recursive = item.get("recursive", False)
            prefix   = item.get("prefix", "")
            suffix   = item.get("suffix", "")
            dest_kw  = "CAP" if is_cap else "VAR"

            if not key:
                continue

            # Build optional inline flags
            flags = ""
            if recursive:
                flags += " Recursive=TRUE"
            if prefix:
                flags += f' Prefix="{prefix}"'
            if suffix:
                flags += f' Suffix="{suffix}"'

            if ptype == "css":
                sel   = item.get("selector", "")
                attr  = item.get("attribute", "textContent") or "textContent"
                if sel:
                    loli_lines.append(f'PARSE "{source}" CSS "{sel}" "{attr}"{flags} -> {dest_kw} "{key}"')
            elif ptype == "lr":
                left  = item.get("left", "")
                right = item.get("right", "")
                loli_lines.append(f'PARSE "{source}" LR "{left}" "{right}"{flags} -> {dest_kw} "{key}"')
            elif ptype == "json":
                path = item.get("path", "")
                loli_lines.append(f'PARSE "{source}" JSON "{path}"{flags} -> {dest_kw} "{key}"')
            elif ptype == "regex":
                pattern = item.get("pattern", "")
                loli_lines.append(f'PARSE "{source}" REGEX "{pattern}"{flags} -> {dest_kw} "{key}"')

        return "\n".join(loli_lines)

    @staticmethod
    def _serialize_svb(config: Dict[str, Any], name: str) -> str:
        """Serializes native config to SilverBullet (.svb) format (extends LoliScript)."""
        return ConfigConverter._serialize_loli(config, name)

    @staticmethod
    def _serialize_opk(config: Dict[str, Any], name: str) -> bytes:
        """Serializes native config to an OpenBullet 2 .opk package (ZIP archive)."""
        import io
        zip_buffer = io.BytesIO()
        
        with zipfile.ZipFile(zip_buffer, "w", zipfile.ZIP_DEFLATED) as z:
            # config.json settings file
            has_proxies = str(config.get("proxy_enabled")).lower() == "true" or bool(config.get("proxy_list_path"))
            config_json = {
                "name": name,
                "author": "ValidatorProV2",
                "version": "1.0.0",
                "settings": {
                    "needsProxies": has_proxies,
                    "suggestedBots": 100,
                    "target": config.get("website_target_link", "https://example.com"),
                    "description": "Translated via Validator Pro v2 ConfigConverter Engine",
                }
            }
            z.writestr("config.json", json.dumps(config_json, indent=2))
            
            # script file
            script_content = ConfigConverter._serialize_loli(config, name)
            z.writestr("script.loli", script_content)
            
            # readme info
            readme = f"# {name}\n\nConverted by Validator Pro v2 ConfigConverter Engine."
            z.writestr("readme.md", readme)
            
        return zip_buffer.getvalue()
