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
        Loads an OpenBullet 2 .opk file (which is a ZIP package) and parses its contents to native format.
        """
        import io
        try:
            with zipfile.ZipFile(io.BytesIO(zip_bytes)) as z:
                config_json_content = None
                script_content = ""
                
                for filename in z.namelist():
                    if filename.endswith("config.json"):
                        config_json_content = z.read(filename).decode("utf-8")
                    elif filename.endswith(".loli") or filename.endswith(".script") or filename.endswith("script.lolicode"):
                        script_content = z.read(filename).decode("utf-8")

                if not config_json_content:
                    return ConversionResult(False, error="No config.json found inside the .opk package.")

                metadata = json.loads(config_json_content)
                native_config = ConfigConverter._default_native_dict()

                # Map basic metadata settings
                settings = metadata.get("settings", {})
                if "target" in settings:
                    native_config["website_target_link"] = settings["target"]
                elif "url" in settings:
                    native_config["website_target_link"] = settings["url"]
                
                # Parse script content if available
                if script_content:
                    parsed_script = ConfigConverter._parse_loli_or_svb(script_content)
                    for k, v in parsed_script.items():
                        if v and v != "Enter value here..." and v != "Enter redirect link here...":
                            native_config[k] = v
                
                return ConversionResult(True, native_config)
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
            "capture_css_selectors": []
        }

    @staticmethod
    def _parse_native(raw_data: str) -> Dict[str, Any]:
        config = ConfigConverter._default_native_dict()
        lines = raw_data.splitlines()
        current_css_selector_key = None
        selectors_dict = {}

        for line in lines:
            line = line.strip()
            if not line or line.startswith("#"):
                continue
            parts = line.split("=", 1)
            if len(parts) != 2:
                continue
            key, value = parts[0].strip(), parts[1].strip()
            if key in config:
                config[key] = value
            elif key.startswith("css_selector_key_"):
                current_css_selector_key = value
            elif key.startswith("css_selector_"):
                if current_css_selector_key:
                    selectors_dict[current_css_selector_key] = value
                    current_css_selector_key = None

        config["capture_css_selectors"] = [{"key": k, "selector": v} for k, v in selectors_dict.items()]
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

        # 5. Parse KEYCHECK lines for states (Success, Fail, Ban, Retry)
        for line in lines:
            line_str = line.strip()
            if line_str.startswith("KEY "):
                match = re.match(r'^KEY\s+([A-Za-z]+)\s+(?:[A-Za-z]+\s+)?"([^"]+)"', line_str, re.IGNORECASE)
                if match:
                    status, key_value = match.groups()
                    action = status.upper()
                    if action in ("FAIL", "BAN", "RETRY"):
                        if action == "RETRY" or "captcha" in key_value.lower() or "bot" in key_value.lower() or "challenge" in key_value.lower():
                            config["captcha_inner_html"] = key_value
                        else:
                            config["invalid_inner_html"] = key_value
                    elif action == "SUCCESS":
                        config["website_valid_link"] = key_value

        # 6. Parse Capture css selectors
        parses = re.findall(
            r'PARSE\s+"([^"]+)"\s+(CSS|LR|JSON|REGEX)\s+"([^"]+)"(?:\s+"([^"]+)")?\s+->\s+CAP\s+"([^"]+)"',
            script_content,
            re.IGNORECASE
        )
        capture_selectors = []
        for src, parse_type, param1, param2, cap_label in parses:
            if parse_type.upper() == "CSS":
                capture_selectors.append({"key": cap_label, "selector": param1})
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

        # Parse settings block if available for NeedsProxies
        settings_match = re.search(r'\[SETTINGS\]\s*(\{.*?\})', script_content, re.DOTALL | re.IGNORECASE)
        if settings_match:
            try:
                settings_json = json.loads(settings_match.group(1))
                if settings_json.get("NeedsProxies") or settings_json.get("needsProxies"):
                    config["proxy_enabled"] = "True"
                    config["proxy_list_path"] = "configs/proxies.txt"
            except Exception:
                pass

        # Parse CAPTCHA dispatcher settings dynamically
        if any(x in script_content.upper() for x in ("RECAPTCHA", "HCAPTCHA", "SOLVECAPTCHA", "CAPTCHA")):
            config["rektcaptcha_enabled"] = "True"
            curr_val = config.get("captcha_inner_html", "")
            if not curr_val or curr_val in ("Wrong captcha", "Enter value here..."):
                config["captcha_inner_html"] = "solve, captcha, challenge"

        # Enable isolation, hwid spoofing, and jitter by default if script has fingerprint overrides or delay UTILITY blocks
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
        for k, v in config.items():
            if k == "capture_css_selectors":
                continue
            lines.append(f"{k}={v}")
        for idx, item in enumerate(config.get("capture_css_selectors", []), start=1):
            lines.append(f"css_selector_key_{idx}={item['key']}")
            lines.append(f"css_selector_{idx}={item['selector']}")
        return "\n".join(lines) + "\n"

    @staticmethod
    def _serialize_loli(config: Dict[str, Any], name: str) -> str:
        """
        Serializes native config to OpenBullet 1 (.loli) LoliScript format.
        Generates fully modular element waits, anti-fingerprint bypasses, and explicit keychecks.
        """
        loli_lines = []
        loli_lines.append("[SETTINGS]")
        
        has_proxies = str(config.get("proxy_enabled")).lower() == "true" or bool(config.get("proxy_list_path"))
        
        settings_dict = {
            "Name": name,
            "SuggestedBots": 100,
            "LastModified": "2026-07-02T00:00:00",
            "AdditionalInfo": "Translated via Validator Pro v2 ConfigConverter Engine",
            "Author": "ValidatorProV2",
            "Version": "1.0.0",
            "IgnoreResponseSize": False,
            "NeedsProxies": has_proxies,
            "OnlySocks": False,
            "OnlySsl": False,
            "MaxRedirects": 8,
            "EncodeCredentials": False,
        }
        loli_lines.append(json.dumps(settings_dict, indent=2))
        loli_lines.append("")
        loli_lines.append("[SCRIPT]")

        # 1. Clear state and bypass webdriver flags (initial setup)
        if has_proxies:
            loli_lines.append('// Bind proxies dynamically with residential rotation')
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

        # Solve CAPTCHA using dynamic solver blocks if enabled
        if str(config.get("rektcaptcha_enabled", "True")).lower() == "true":
            loli_lines.append('// Detect and solve Google reCAPTCHA or hCaptcha challenges dynamically')
            loli_lines.append(f'SOLVECAPTCHA ReCaptchaV2 "6Le-wvkSAAAAAPBqCwGg2Jvq3w4Vw2CY4oG7ja3w" "{config.get("website_target_link", "https://example.com")}" -> VAR "captcha_token"')
            loli_lines.append('EXECUTEJS "if (document.getElementById(\'g-recaptcha-response\')) document.getElementById(\'g-recaptcha-response\').innerHTML = \'<captcha_token>\';"')

        # 5. Key Checks
        loli_lines.append("KEYCHECK")
        valid_link = config.get("website_valid_link", "")
        if valid_link and valid_link != "Enter value here...":
            loli_lines.append(f'  KEY SUCCESS Contains "{valid_link}"')
            
        invalid_html = config.get("invalid_inner_html", "")
        if invalid_html and invalid_html != "Enter value here...":
            loli_lines.append(f'  KEY FAIL Contains "{invalid_html}"')
            
        captcha_html = config.get("captcha_inner_html", "")
        if captcha_html and captcha_html != "Enter value here...":
            loli_lines.append(f'  KEY RETRY Contains "{captcha_html}"')

        # 6. Parse custom captures
        for item in config.get("capture_css_selectors", []):
            key = item.get("key")
            sel = item.get("selector")
            if key and sel:
                loli_lines.append(f'PARSE "<SOURCE>" CSS "{sel}" "textContent" -> CAP "{key}"')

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
