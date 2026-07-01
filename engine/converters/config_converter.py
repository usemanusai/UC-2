import os
import json
import re
import zipfile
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
            elif file_format == ConfigFormat.LOLI or file_format == ConfigFormat.SVB:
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
                # OpenBullet 2 configs typically have a config.json containing settings and metadata.
                # The actual script is often in a file named readme.md or a LoliCode file (e.g. script.loli).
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
                    # Merge script parsing details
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
    # Internal Parsers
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
            "capture_css_selectors": []  # List of dicts with {"key": ..., "selector": ...}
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
        Parses LoliScript or SilverBullet config structure to native config parameters.
        Iterates over blocks, requests, and element actions to resolve settings.
        """
        config = ConfigConverter._default_native_dict()
        
        # 1. Search for urls in REQUEST or NAVIGATE blocks
        urls = re.findall(r'(?:REQUEST\s+(?:POST|GET|HEAD)\s+|NAVIGATE\s+)"([^"]+)"', script_content, re.IGNORECASE)
        if urls:
            config["website_target_link"] = urls[0]
            # If there are multiple requests, try to guess the success or second URL
            if len(urls) > 1:
                config["website_valid_link"] = urls[-1]

        # 2. Extract ElementActions / Selenium-like blocks for form elements
        # OpenBullet and SilverBullet browser configs use syntax like:
        # ELEMENTACTION SendKeys "selector" "value"
        # ELEMENTACTION Click "selector"
        # INPUT "selector" "value"
        # CLICK "selector"
        actions = re.findall(
            r'(?:ELEMENTACTION\s+(SendKeys|Click|Type)\s+"([^"]+)"(?:\s+"([^"]+)")?|'
            r'(INPUT|CLICK|TYPE)\s+"([^"]+)"(?:\s+"([^"]+)")?)',
            script_content,
            re.IGNORECASE
        )
        
        last_input_action = None # Keep track to find next-buttons
        
        for act in actions:
            # Normalize regex capture groups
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

        # 3. Parse KEYCHECK lines for invalid, success, and CAPTCHA states
        for line in script_content.splitlines():
            line_str = line.strip()
            if line_str.startswith("KEY "):
                match = re.match(r'^KEY\s+([A-Za-z]+)\s+(?:[A-Za-z]+\s+)?"([^"]+)"', line_str, re.IGNORECASE)
                if match:
                    status, key_value = match.groups()
                    action = status.upper()
                    if action in ("FAIL", "BAN", "RETRY"):
                        if action == "RETRY" or "captcha" in key_value.lower() or "bot" in key_value.lower():
                            config["captcha_inner_html"] = key_value
                        else:
                            config["invalid_inner_html"] = key_value
                    elif action == "SUCCESS":
                        config["website_valid_link"] = key_value

        # 4. Extract parses for custom captured data
        # PARSE "<SOURCE>" CSS "selector" "attribute" -> CAP "label"
        # PARSE "<SOURCE>" LR "left" "right" -> CAP "label"
        parses = re.findall(
            r'PARSE\s+"([^"]+)"\s+(CSS|LR|JSON|REGEX)\s+"([^"]+)"(?:\s+"([^"]+)")?\s+->\s+CAP\s+"([^"]+)"',
            script_content,
            re.IGNORECASE
        )
        
        capture_selectors = []
        for src, parse_type, param1, param2, cap_label in parses:
            if parse_type.upper() == "CSS":
                capture_selectors.append({"key": cap_label, "selector": param1})
            elif parse_type.upper() == "LR":
                # For left-right parser, we don't have a direct CSS selector, but we can generate a label description
                pass

        if capture_selectors:
            config["capture_css_selectors"] = capture_selectors

        return config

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
        
        # Serialize custom capture CSS selectors
        for idx, item in enumerate(config.get("capture_css_selectors", []), start=1):
            lines.append(f"css_selector_key_{idx}={item['key']}")
            lines.append(f"css_selector_{idx}={item['selector']}")
            
        return "\n".join(lines) + "\n"

    @staticmethod
    def _serialize_loli(config: Dict[str, Any], name: str) -> str:
        """Serializes native config to OpenBullet 1 (.loli) LoliScript format."""
        loli_lines = []
        # Header/Settings block
        loli_lines.append("[SETTINGS]")
        settings_dict = {
            "Name": name,
            "SuggestedBots": 100,
            "LastModified": "2026-07-02T00:00:00",
            "AdditionalInfo": "Translated via Validator Pro v2 ConfigConverter Engine",
            "Author": "ValidatorProV2",
            "Version": "1.0.0",
            "IgnoreResponseSize": False,
            "NeedsProxies": True,
            "OnlySocks": False,
            "OnlySsl": False,
            "MaxRedirects": 8,
            "EncodeCredentials": False,
        }
        loli_lines.append(json.dumps(settings_dict, indent=2))
        loli_lines.append("")
        loli_lines.append("[SCRIPT]")

        # Browser-based operations matching our selenium flow
        loli_lines.append(f'NAVIGATE "{config.get("website_target_link", "https://example.com")}"')
        loli_lines.append(f'BROWSERACTION ClearCookies')
        
        # Email Input
        email_sel = config.get("css_selector_email", "")
        if email_sel and email_sel != "Enter value here...":
            loli_lines.append(f'ELEMENTACTION SendKeys "{email_sel}" "<USER>"')
            
        # Email Next Button if present
        next_sel = config.get("css_selector_next_button", "")
        if next_sel and next_sel != "Enter value here...":
            loli_lines.append(f'ELEMENTACTION Click "{next_sel}"')
            loli_lines.append(f'UTILITY Delay "{config.get("sleep_email", "25")}00"')
            
        # Password Input
        pass_sel = config.get("css_selector_password", "")
        if pass_sel and pass_sel != "Enter value here...":
            loli_lines.append(f'ELEMENTACTION SendKeys "{pass_sel}" "<PASS>"')

        # Password Next Button if present
        next_pass_sel = config.get("css_selector_next_button_password", "")
        if next_pass_sel and next_pass_sel != "Enter value here...":
            loli_lines.append(f'ELEMENTACTION Click "{next_pass_sel}"')
            loli_lines.append(f'UTILITY Delay "{config.get("sleep_password", "25")}00"')

        # Submit
        submit_sel = config.get("css_selector_submit", "")
        if submit_sel and submit_sel != "Enter value here...":
            loli_lines.append(f'ELEMENTACTION Click "{submit_sel}"')
            loli_lines.append(f'UTILITY Delay "{config.get("sleep_submit", "25")}00"')

        # Key Checks
        loli_lines.append("KEYCHECK")
        
        # Success KeyCheck
        valid_link = config.get("website_valid_link", "")
        if valid_link and valid_link != "Enter value here...":
            loli_lines.append(f'  KEY SUCCESS Contains "{valid_link}"')
            
        # Failure/Invalid KeyCheck
        invalid_html = config.get("invalid_inner_html", "")
        if invalid_html and invalid_html != "Enter value here...":
            loli_lines.append(f'  KEY FAIL Contains "{invalid_html}"')
            
        # Captcha KeyCheck
        captcha_html = config.get("captcha_inner_html", "")
        if captcha_html and captcha_html != "Enter value here...":
            loli_lines.append(f'  KEY RETRY Contains "{captcha_html}"')

        # Capture selectors
        for item in config.get("capture_css_selectors", []):
            key = item.get("key")
            sel = item.get("selector")
            if key and sel:
                loli_lines.append(f'PARSE "<SOURCE>" CSS "{sel}" "textContent" -> CAP "{key}"')

        return "\n".join(loli_lines)

    @staticmethod
    def _serialize_svb(config: Dict[str, Any], name: str) -> str:
        """Serializes native config to SilverBullet (.svb) format (extends LoliScript)."""
        # SilverBullet is mostly compatible with LoliScript but supports custom elements.
        return ConfigConverter._serialize_loli(config, name)

    @staticmethod
    def _serialize_opk(config: Dict[str, Any], name: str) -> bytes:
        """Serializes native config to an OpenBullet 2 .opk package (ZIP archive)."""
        import io
        zip_buffer = io.BytesIO()
        
        with zipfile.ZipFile(zip_buffer, "w", zipfile.ZIP_DEFLATED) as z:
            # 1. Generate config.json settings file
            config_json = {
                "name": name,
                "author": "ValidatorProV2",
                "version": "1.0.0",
                "settings": {
                    "needsProxies": True,
                    "suggestedBots": 100,
                    "target": config.get("website_target_link", "https://example.com"),
                    "description": "Translated via Validator Pro v2 ConfigConverter Engine",
                }
            }
            z.writestr("config.json", json.dumps(config_json, indent=2))
            
            # 2. Generate script file (using LoliCode style or standard script syntax)
            script_content = ConfigConverter._serialize_loli(config, name)
            z.writestr("script.loli", script_content)
            
            # 3. Add a simple README
            readme = f"# {name}\n\nConverted by Validator Pro v2 ConfigConverter Engine."
            z.writestr("readme.md", readme)
            
        return zip_buffer.getvalue()
