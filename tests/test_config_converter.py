import unittest
import os
import json
import zipfile
from engine.converters.config_converter import ConfigConverter, ConfigFormat, ConversionResult

class TestConfigConverter(unittest.TestCase):
    def test_native_serialization_and_parsing(self):
        sample_config = {
            "website_target_link": "https://test.com/login",
            "website_valid_link": "https://test.com/dashboard",
            "css_selector_email": "#username",
            "css_selector_password": "#password",
            "css_selector_submit": ".btn-submit",
            "invalid_inner_html": "Invalid login details",
            "ban_patterns": ["Too many requests", "Account locked"],
            "custom_headers": {"X-Request-ID": "abc123", "Accept-Language": "en-US"},
            "capture_css_selectors": [
                {"key": "Balance", "selector": ".balance-value", "type": "css",
                 "source": "<SOURCE>", "attribute": "textContent",
                 "is_capture": True, "recursive": False},
                {"key": "Expiry", "selector": "#exp-date", "type": "css",
                 "source": "<SOURCE>", "attribute": "textContent",
                 "is_capture": True, "recursive": False},
            ]
        }

        # Serialize to native config text
        res = ConfigConverter.to_external(sample_config, ConfigFormat.NATIVE)
        self.assertTrue(res.success)
        native_text = res.data
        self.assertIn("website_target_link=https://test.com/login", native_text)

        # New rich format: cap_N_<field>=<value>
        self.assertIn("cap_1_key=Balance", native_text)
        self.assertIn("cap_1_selector=.balance-value", native_text)
        self.assertIn("cap_2_key=Expiry", native_text)

        # ban_patterns round-trip
        self.assertIn("ban_pattern_1=Too many requests", native_text)
        self.assertIn("ban_pattern_2=Account locked", native_text)

        # custom_headers round-trip
        self.assertIn("custom_header_key_1=X-Request-ID", native_text)
        self.assertIn("custom_header_val_1=abc123", native_text)
        self.assertIn("custom_header_key_2=Accept-Language", native_text)

        # Parse back to native dict
        parse_res = ConfigConverter.to_native(native_text, ConfigFormat.NATIVE)
        self.assertTrue(parse_res.success)
        parsed_dict = parse_res.data

        self.assertEqual(parsed_dict["website_target_link"], "https://test.com/login")
        self.assertEqual(parsed_dict["css_selector_email"], "#username")
        self.assertEqual(parsed_dict["invalid_inner_html"], "Invalid login details")

        # captures
        caps = parsed_dict["capture_css_selectors"]
        self.assertEqual(len(caps), 2)
        self.assertEqual(caps[0]["key"], "Balance")
        self.assertEqual(caps[0]["selector"], ".balance-value")
        self.assertEqual(caps[0]["type"], "css")

        # ban_patterns
        self.assertEqual(parsed_dict["ban_patterns"], ["Too many requests", "Account locked"])

        # custom_headers
        self.assertEqual(parsed_dict["custom_headers"].get("X-Request-ID"), "abc123")
        self.assertEqual(parsed_dict["custom_headers"].get("Accept-Language"), "en-US")


    def test_loli_serialization_and_parsing(self):
        sample_config = {
            "website_target_link": "https://example.com/signin",
            "website_valid_link": "Welcome, User",
            "css_selector_email": "#email_input",
            "css_selector_password": "#password_input",
            "css_selector_submit": "#submit_btn",
            "invalid_inner_html": "Password is incorrect",
            "captcha_inner_html": "Please solve CAPTCHA",
            "capture_css_selectors": [
                {"key": "Points", "selector": ".points-span"}
            ]
        }
        
        # Serialize to LoliScript
        res = ConfigConverter.to_external(sample_config, ConfigFormat.LOLI, name="TestLoli")
        self.assertTrue(res.success)
        loli_script = res.data
        
        self.assertIn('NAVIGATE "https://example.com/signin"', loli_script)
        self.assertIn('ELEMENTACTION SendKeys "#email_input" "<USER>"', loli_script)
        self.assertIn('ELEMENTACTION Click "#submit_btn"', loli_script)
        self.assertIn('KEY SUCCESS Contains "Welcome, User"', loli_script)
        self.assertIn('KEY FAIL Contains "Password is incorrect"', loli_script)
        self.assertIn('KEY RETRY Contains "Please solve CAPTCHA"', loli_script)
        self.assertIn('PARSE "<SOURCE>" CSS ".points-span" "textContent" -> CAP "Points"', loli_script)

        # Parse back LoliScript
        parse_res = ConfigConverter.to_native(loli_script, ConfigFormat.LOLI)
        self.assertTrue(parse_res.success)
        parsed_dict = parse_res.data
        
        self.assertEqual(parsed_dict["website_target_link"], "https://example.com/signin")
        self.assertEqual(parsed_dict["css_selector_email"], "#email_input")
        self.assertEqual(parsed_dict["css_selector_password"], "#password_input")
        self.assertEqual(parsed_dict["css_selector_submit"], "#submit_btn")
        self.assertEqual(parsed_dict["invalid_inner_html"], "Password is incorrect")
        self.assertEqual(parsed_dict["captcha_inner_html"], "Please solve CAPTCHA")
        self.assertEqual(len(parsed_dict["capture_css_selectors"]), 1)
        self.assertEqual(parsed_dict["capture_css_selectors"][0]["key"], "Points")
        self.assertEqual(parsed_dict["capture_css_selectors"][0]["selector"], ".points-span")

    def test_opk_serialization_and_parsing(self):
        sample_config = {
            "website_target_link": "https://opk-target.com/login",
            "css_selector_email": "input[name='login']",
            "css_selector_password": "input[name='pass']",
            "css_selector_submit": "button.submit"
        }
        
        # Serialize to OPK bytes
        res = ConfigConverter.to_external(sample_config, ConfigFormat.OPK, name="TestOPK")
        self.assertTrue(res.success)
        opk_bytes = res.data
        self.assertIsInstance(opk_bytes, bytes)

        # Parse from OPK bytes
        parse_res = ConfigConverter.from_opk_bytes(opk_bytes)
        self.assertTrue(parse_res.success)
        parsed_dict = parse_res.data
        
        self.assertEqual(parsed_dict["website_target_link"], "https://opk-target.com/login")
        self.assertEqual(parsed_dict["css_selector_email"], "input[name='login']")
        self.assertEqual(parsed_dict["css_selector_password"], "input[name='pass']")
        self.assertEqual(parsed_dict["css_selector_submit"], "button.submit")

    def test_request_body_selector_derivation(self):
        # 1. URL encoded payload test
        url_encoded_script = (
            "REQUEST POST \"https://api.site.com/auth\"\n"
            "  CONTENT \"email_address=<USER>&secret_code=<PASS>&action=login\"\n"
            "  CONTENTTYPE \"application/x-www-form-urlencoded\"\n"
            "KEYCHECK\n"
            "  KEY SUCCESS Contains \"Welcome\""
        )
        res = ConfigConverter.to_native(url_encoded_script, ConfigFormat.LOLI)
        self.assertTrue(res.success)
        config = res.data
        self.assertEqual(config["website_target_link"], "https://api.site.com/auth")
        self.assertEqual(config["css_selector_email"], "input[name='email_address'], [name='email_address']")
        self.assertEqual(config["css_selector_password"], "input[name='secret_code'], [name='secret_code']")

        # 2. JSON payload test
        json_script = (
            "REQUEST POST \"https://api.site.com/login\"\n"
            "  CONTENT \"{\\\"usr\\\": \\\"<USER>\\\", \\\"pwd\\\": \\\"<PASS>\\\"}\"\n"
            "  CONTENTTYPE \"application/json\"\n"
        )
        res = ConfigConverter.to_native(json_script, ConfigFormat.LOLI)
        self.assertTrue(res.success)
        config = res.data
        self.assertEqual(config["css_selector_email"], "input[name='usr'], [name='usr']")
        self.assertEqual(config["css_selector_password"], "input[name='pwd'], [name='pwd']")

    def test_javascript_selector_analysis(self):
        js_script = (
            "NAVIGATE \"https://site.com\"\n"
            "EXECUTEJS \"document.querySelector('#user-email').value = '<USER>'\"\n"
            "EXECUTEJS \"document.getElementById('user-pass').value = '<PASS>'\"\n"
            "EXECUTEJS \"document.querySelector('button.login-button').click()\"\n"
        )
        res = ConfigConverter.to_native(js_script, ConfigFormat.LOLI)
        self.assertTrue(res.success)
        config = res.data
        self.assertEqual(config["css_selector_email"], "#user-email")
        self.assertEqual(config["css_selector_password"], "#user-pass")
        self.assertEqual(config["css_selector_submit"], "button.login-button")

    def test_fields_sequence_bidirectional_conversion(self):
        # 1. Test parsing complex sequence with custom sleep/clicks
        custom_script = (
            "NAVIGATE \"https://myportal.com/login\"\n"
            "ELEMENTACTION SendKeys \"#user\" \"<USER>\"\n"
            "ELEMENTACTION Click \"button.next-btn\"\n"
            "UTILITY Delay \"2500\"\n"
            "ELEMENTACTION SendKeys \"#pass\" \"<PASS>\"\n"
            "ELEMENTACTION Click \"button.submit-btn\"\n"
            "UTILITY Delay \"5000\"\n"
        )
        res = ConfigConverter.to_native(custom_script, ConfigFormat.LOLI)
        self.assertTrue(res.success)
        config = res.data
        
        self.assertIn("fields_sequence", config)
        seq = config["fields_sequence"]
        self.assertEqual(seq[0]["id"], "website_target_link")
        self.assertEqual(seq[1]["id"], "css_selector_email")
        self.assertEqual(seq[2]["id"], "css_selector_next_button")
        self.assertEqual(seq[3]["type"], "custom_sleep")
        self.assertEqual(seq[3]["value"], "2.5")
        self.assertEqual(seq[4]["id"], "css_selector_password")
        self.assertEqual(seq[5]["id"], "css_selector_submit")
        self.assertEqual(seq[6]["type"], "custom_sleep")
        self.assertEqual(seq[6]["value"], "5.0")

        # 2. Test serializing custom sequence
        sample_config = {
            "website_target_link": "https://custom-auth.org",
            "css_selector_email": "#usr",
            "css_selector_password": "#pwd",
            "css_selector_submit": "#login",
            "jitter_enabled": "False",
            "hwid_spoof_enabled": "False",
            "isolation_enabled": "False",
            "fields_sequence": [
                {"id": "website_target_link", "type": "default"},
                {"id": "css_selector_email", "type": "default"},
                {"id": "custom1", "type": "custom_click", "selector": "#terms-checkbox"},
                {"id": "custom2", "type": "custom_sleep", "value": "1.5"},
                {"id": "css_selector_password", "type": "default"},
                {"id": "css_selector_submit", "type": "default"}
            ]
        }
        res_ext = ConfigConverter.to_external(sample_config, ConfigFormat.LOLI)
        self.assertTrue(res_ext.success)
        script = res_ext.data
        
        # Verify the order of output script blocks
        lines = [line.strip() for line in script.splitlines() if line.strip() and not line.strip().startswith("#")]
        
        # Extract indices of key actions to verify ordering
        idx_nav = next(i for i, l in enumerate(lines) if "NAVIGATE" in l)
        idx_email = next(i for i, l in enumerate(lines) if "SendKeys" in l and "<USER>" in l)
        idx_click = next(i for i, l in enumerate(lines) if "Click" in l and "#terms-checkbox" in l)
        idx_delay = next(i for i, l in enumerate(lines) if "Delay" in l and "1500" in l)
        idx_pass = next(i for i, l in enumerate(lines) if "SendKeys" in l and "<PASS>" in l)
        idx_submit = next(i for i, l in enumerate(lines) if "Click" in l and "#login" in l)
        
        self.assertTrue(idx_nav < idx_email < idx_click < idx_delay < idx_pass < idx_submit)

    def test_advanced_stealth_proxy_and_captcha_conversions(self):
        # 1. Parse config with captcha solver and proxies enabled
        script_content = (
            "[SETTINGS]\n"
            "{\n"
            "  \"NeedsProxies\": true\n"
            "}\n"
            "[SCRIPT]\n"
            "NAVIGATE \"https://testsite.com\"\n"
            "SOLVECAPTCHA ReCaptchaV2 \"key\" \"url\" -> VAR \"token\"\n"
            "KEYCHECK\n"
            "  KEY SUCCESS Contains \"Dashboard\""
        )
        res = ConfigConverter.to_native(script_content, ConfigFormat.LOLI)
        self.assertTrue(res.success)
        config = res.data
        self.assertEqual(config["proxy_enabled"], "True")
        self.assertEqual(config["rektcaptcha_enabled"], "True")
        self.assertEqual(config["hwid_spoof_enabled"], "True")
        self.assertEqual(config["isolation_enabled"], "True")

        # 2. Serialize config with proxy, captcha solver, and HWID fingerprinting enabled
        sample_config = {
            "website_target_link": "https://example.com/register",
            "proxy_enabled": "True",
            "rektcaptcha_enabled": "True",
            "hwid_spoof_enabled": "True",
            "isolation_enabled": "True",
            "jitter_enabled": "True"
        }
        res_ext = ConfigConverter.to_external(sample_config, ConfigFormat.LOLI)
        self.assertTrue(res_ext.success)
        script = res_ext.data
        
        self.assertIn('"NeedsProxies": true', script)
        self.assertIn("USEPROXY TRUE", script)
        self.assertIn("SOLVECAPTCHA ReCaptchaV2", script)
        self.assertIn("WebGLRenderingContext.prototype.getParameter", script)
        self.assertIn("AudioBuffer.prototype.getChannelData", script)
        self.assertIn("window.localStorage.clear()", script)

    def test_hcaptcha_type_parsing_and_serialization(self):
        """Subtask 6a — hCaptcha type mapped correctly in both directions."""
        script = (
            "[SETTINGS]\n{\"NeedsProxies\": false}\n[SCRIPT]\n"
            "NAVIGATE \"https://site.com\"\n"
            "SOLVECAPTCHA HCaptcha \"mykey123\" \"https://site.com\" -> VAR \"token\"\n"
            "KEYCHECK\n  KEY SUCCESS Contains \"Welcome\""
        )
        res = ConfigConverter.to_native(script, ConfigFormat.LOLI)
        self.assertTrue(res.success)
        cfg = res.data
        self.assertEqual(cfg["captcha_type"], "hcaptcha")
        self.assertEqual(cfg["captcha_response_field"], "h-captcha-response")
        self.assertEqual(cfg["captcha_sitekey"], "mykey123")

        # Serialize back — must emit HCaptcha keyword
        cfg["website_target_link"] = "https://site.com"
        cfg["rektcaptcha_enabled"] = "True"
        cfg["hwid_spoof_enabled"] = "False"
        cfg["isolation_enabled"] = "False"
        cfg["jitter_enabled"] = "False"
        out = ConfigConverter.to_external(cfg, ConfigFormat.LOLI)
        self.assertTrue(out.success)
        self.assertIn("SOLVECAPTCHA HCaptcha", out.data)
        self.assertIn("h-captcha-response", out.data)

    def test_proxy_socks5_credentials_parsing(self):
        """Subtask 6b — SOCKS5 OnlySocks and inline auth credentials."""
        script = (
            "[SETTINGS]\n"
            "{\"NeedsProxies\": true, \"OnlySocks\": true}\n"
            "[SCRIPT]\n"
            "PROXY socks5://alice:s3cr3t@10.0.0.1:1080\n"
            "NAVIGATE \"https://login.example.com\""
        )
        res = ConfigConverter.to_native(script, ConfigFormat.LOLI)
        self.assertTrue(res.success)
        cfg = res.data
        self.assertEqual(cfg["proxy_enabled"], "True")
        self.assertEqual(cfg["proxy_protocol"], "socks5")
        self.assertEqual(cfg["proxy_username"], "alice")
        self.assertEqual(cfg["proxy_password"], "s3cr3t")

        # Serialize — must emit OnlySocks true and credentials in USEPROXY line
        cfg["hwid_spoof_enabled"] = "False"
        cfg["isolation_enabled"] = "False"
        cfg["jitter_enabled"] = "False"
        cfg["rektcaptcha_enabled"] = "False"
        out = ConfigConverter.to_external(cfg, ConfigFormat.LOLI)
        self.assertTrue(out.success)
        self.assertIn('"OnlySocks": true', out.data)
        self.assertIn("alice:s3cr3t", out.data)

    def test_custom_headers_round_trip(self):
        """Subtask 6c — SETHEADER blocks parsed into custom_headers and re-serialized."""
        script = (
            "[SETTINGS]\n{\"NeedsProxies\": false}\n[SCRIPT]\n"
            "SETHEADER \"User-Agent\" \"Mozilla/5.0 Chrome/125\"\n"
            "SETHEADER \"Accept-Language\" \"en-US,en;q=0.9\"\n"
            "NAVIGATE \"https://example.com\""
        )
        res = ConfigConverter.to_native(script, ConfigFormat.LOLI)
        self.assertTrue(res.success)
        cfg = res.data
        self.assertEqual(cfg["custom_headers"].get("User-Agent"), "Mozilla/5.0 Chrome/125")
        self.assertEqual(cfg["custom_headers"].get("Accept-Language"), "en-US,en;q=0.9")

        # Serialize back — headers must be re-emitted as SETHEADER lines
        cfg["hwid_spoof_enabled"] = "False"
        cfg["isolation_enabled"] = "False"
        cfg["jitter_enabled"] = "False"
        cfg["rektcaptcha_enabled"] = "False"
        out = ConfigConverter.to_external(cfg, ConfigFormat.LOLI)
        self.assertTrue(out.success)
        self.assertIn('SETHEADER "User-Agent"', out.data)
        self.assertIn('SETHEADER "Accept-Language"', out.data)

    def test_function_blocks_and_lr_json_capture_parsing(self):
        """Subtask 6d — FUNCTION transforms and LR/JSON capture blocks parsed correctly."""
        script = (
            "[SETTINGS]\n{\"NeedsProxies\": false}\n[SCRIPT]\n"
            "FUNCTION MD5 \"<PASS>\" -> VAR \"hashed_pass\"\n"
            "FUNCTION Base64Encode \"hashed_pass\" -> VAR \"encoded\"\n"
            "NAVIGATE \"https://example.com\"\n"
            "KEYCHECK\n  KEY SUCCESS Contains \"OK\"\n"
            'PARSE "<SOURCE>" LR "token=" ";" -> CAP "session_token"\n'
            'PARSE "<SOURCE>" JSON "$.user.id" -> CAP "user_id"\n'
        )
        res = ConfigConverter.to_native(script, ConfigFormat.LOLI)
        self.assertTrue(res.success)
        cfg = res.data

        transforms = cfg.get("pre_auth_transforms", [])
        self.assertEqual(len(transforms), 2)
        self.assertEqual(transforms[0]["op"], "md5")
        self.assertEqual(transforms[0]["output"], "hashed_pass")
        self.assertEqual(transforms[1]["op"], "base64encode")

        captures = cfg.get("capture_css_selectors", [])
        lr_cap = next((c for c in captures if c.get("type") == "lr"), None)
        json_cap = next((c for c in captures if c.get("type") == "json"), None)
        self.assertIsNotNone(lr_cap)
        self.assertEqual(lr_cap["left"], "token=")
        self.assertEqual(lr_cap["key"], "session_token")
        self.assertIsNotNone(json_cap)
        self.assertEqual(json_cap["path"], "$.user.id")

        # Serialize — FUNCTION lines must be re-emitted
        cfg["hwid_spoof_enabled"] = "False"
        cfg["isolation_enabled"] = "False"
        cfg["jitter_enabled"] = "False"
        cfg["rektcaptcha_enabled"] = "False"
        out = ConfigConverter.to_external(cfg, ConfigFormat.LOLI)
        self.assertTrue(out.success)
        self.assertIn('FUNCTION MD5 "<PASS>" -> VAR "hashed_pass"', out.data)
        self.assertIn('PARSE "<SOURCE>" LR "token=" ";" -> CAP "session_token"', out.data)
        self.assertIn('PARSE "<SOURCE>" JSON "$.user.id" -> CAP "user_id"', out.data)

    def test_keycheck_valid_invalid_redirect_round_trip(self):
        """Phase 1 - Full keycheck: URL redirects, plain text, CSS-targeted checks."""
        loli = """
[SETTINGS]
Name = RedirectTest
[SCRIPT]
NAVIGATE "https://shop.example.com/login"
KEYCHECK
  KEY SUCCESS URL Contains "/dashboard"
  KEY SUCCESS Contains "Welcome back"
  KEY FAIL URL Contains "?error=invalid"
  KEY FAIL CSS "#err-msg" Contains "Wrong password"
  KEY RETRY URL Contains "/captcha-challenge"
  KEY RETRY CSS ".cap-box" Contains "solve captcha"
  KEY BAN Contains "Too many attempts"
"""
        res = ConfigConverter.to_native(loli, ConfigFormat.LOLI)
        self.assertTrue(res.success, res.error)
        d = res.data

        # SUCCESS
        self.assertEqual(d.get("redirect_url"), "/dashboard")
        self.assertEqual(d.get("website_valid_link"), "Welcome back")

        # FAIL
        self.assertEqual(d.get("invalid_redirect"), "?error=invalid")
        self.assertEqual(d.get("invalid_error_selector"), "#err-msg")
        self.assertEqual(d.get("invalid_inner_html"), "Wrong password")

        # RETRY (captcha)
        self.assertEqual(d.get("captcha_redirect"), "/captcha-challenge")
        self.assertEqual(d.get("captcha_error_selector"), ".cap-box")
        self.assertEqual(d.get("captcha_inner_html"), "solve captcha")

        # BAN
        self.assertIn("Too many attempts", d.get("ban_patterns", []))

        # Serialize back — verify all KEY lines are re-emitted correctly
        out = ConfigConverter.to_external(d, ConfigFormat.LOLI)
        self.assertTrue(out.success, out.error)
        script = out.data
        self.assertIn('KEY SUCCESS URL Contains "/dashboard"', script)
        self.assertIn('KEY SUCCESS Contains "Welcome back"', script)
        self.assertIn('KEY FAIL URL Contains "?error=invalid"', script)
        self.assertIn('KEY FAIL CSS "#err-msg" Contains "Wrong password"', script)
        self.assertIn('KEY RETRY URL Contains "/captcha-challenge"', script)
        self.assertIn('KEY RETRY CSS ".cap-box" Contains "solve captcha"', script)
        self.assertIn('KEY BAN Contains "Too many attempts"', script)

    def test_css_targeted_outer_html_keycheck(self):
        """Phase 1 subtask - OuterHTML CSS-targeted KEY FAIL and KEY RETRY checks."""
        loli = """
[SETTINGS]
Name = OuterHTMLTest
[SCRIPT]
NAVIGATE "https://example.com/login"
KEYCHECK
  KEY FAIL CSS "#form-error" OuterHTML Contains "error-container alert"
  KEY RETRY CSS ".captcha-wrapper" OuterHTML Contains "recaptcha-badge"
"""
        res = ConfigConverter.to_native(loli, ConfigFormat.LOLI)
        self.assertTrue(res.success, res.error)
        d = res.data

        self.assertEqual(d.get("invalid_error_selector"), "#form-error")
        self.assertIn("error", d.get("invalid_outer_html", ""))
        self.assertEqual(d.get("captcha_error_selector"), ".captcha-wrapper")
        self.assertIn("recaptcha", d.get("captcha_outer_html", ""))

        # Serialize back
        out = ConfigConverter.to_external(d, ConfigFormat.LOLI)
        self.assertTrue(out.success, out.error)
        self.assertIn('KEY FAIL CSS "#form-error" OuterHTML Contains', out.data)
        self.assertIn('KEY RETRY CSS ".captcha-wrapper" OuterHTML Contains', out.data)

    def test_multi_source_captures_with_flags_and_var_destination(self):
        """Phase 2 - PARSE blocks: source variations, attribute, flags, VAR vs CAP."""
        loli = """
[SETTINGS]
Name = CaptureTest
[SCRIPT]
NAVIGATE "https://api.example.com/auth"
PARSE "<SOURCE>" CSS ".balance" "textContent" -> CAP "balance"
PARSE "<HEADERS>" LR "Set-Cookie: token=" ";" -> VAR "session_token"
PARSE "<COOKIES>" JSON "$.auth_token" -> CAP "auth_token"
PARSE "<ADDRESS>" REGEX "code=([A-Z0-9]+)" Recursive=TRUE Prefix="CODE:" -> CAP "promo_code"
"""
        res = ConfigConverter.to_native(loli, ConfigFormat.LOLI)
        self.assertTrue(res.success, res.error)
        captures = res.data.get("capture_css_selectors", [])
        self.assertGreaterEqual(len(captures), 4)

        by_key = {c["key"]: c for c in captures}

        # CSS from <SOURCE>
        bal = by_key.get("balance", {})
        self.assertEqual(bal.get("type"), "css")
        self.assertEqual(bal.get("source"), "<SOURCE>")
        self.assertEqual(bal.get("attribute"), "textContent")
        self.assertTrue(bal.get("is_capture", True))

        # LR from <HEADERS> -> VAR
        tok = by_key.get("session_token", {})
        self.assertEqual(tok.get("type"), "lr")
        self.assertEqual(tok.get("source"), "<HEADERS>")
        self.assertEqual(tok.get("left"), "Set-Cookie: token=")
        self.assertFalse(tok.get("is_capture", True))   # VAR destination

        # JSON from <COOKIES>
        auth = by_key.get("auth_token", {})
        self.assertEqual(auth.get("type"), "json")
        self.assertEqual(auth.get("source"), "<COOKIES>")
        self.assertEqual(auth.get("path"), "$.auth_token")

        # REGEX from <ADDRESS> with flags
        promo = by_key.get("promo_code", {})
        self.assertEqual(promo.get("type"), "regex")
        self.assertEqual(promo.get("source"), "<ADDRESS>")
        self.assertTrue(promo.get("recursive", False))
        self.assertEqual(promo.get("prefix", ""), "CODE:")

        # Serialize back — verify all PARSE lines with correct sources/attrs/flags/dest
        out = ConfigConverter.to_external(res.data, ConfigFormat.LOLI)
        self.assertTrue(out.success, out.error)
        script = out.data
        self.assertIn('PARSE "<SOURCE>" CSS ".balance" "textContent" -> CAP "balance"', script)
        self.assertIn('PARSE "<HEADERS>" LR "Set-Cookie: token=" ";" -> VAR "session_token"', script)
        self.assertIn('PARSE "<COOKIES>" JSON "$.auth_token" -> CAP "auth_token"', script)
        self.assertIn('Recursive=TRUE', script)
        self.assertIn('Prefix="CODE:"', script)
        self.assertIn('-> CAP "promo_code"', script)

if __name__ == '__main__':
    unittest.main()

