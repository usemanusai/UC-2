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
            "capture_css_selectors": [
                {"key": "Balance", "selector": ".balance-value"},
                {"key": "Expiry", "selector": "#exp-date"}
            ]
        }
        
        # Serialize to native config text
        res = ConfigConverter.to_external(sample_config, ConfigFormat.NATIVE)
        self.assertTrue(res.success)
        native_text = res.data
        self.assertIn("website_target_link=https://test.com/login", native_text)
        self.assertIn("css_selector_key_1=Balance", native_text)
        self.assertIn("css_selector_1=.balance-value", native_text)

        # Parse back to native dict
        parse_res = ConfigConverter.to_native(native_text, ConfigFormat.NATIVE)
        self.assertTrue(parse_res.success)
        parsed_dict = parse_res.data
        
        self.assertEqual(parsed_dict["website_target_link"], "https://test.com/login")
        self.assertEqual(parsed_dict["css_selector_email"], "#username")
        self.assertEqual(parsed_dict["invalid_inner_html"], "Invalid login details")
        self.assertEqual(len(parsed_dict["capture_css_selectors"]), 2)
        self.assertEqual(parsed_dict["capture_css_selectors"][0]["key"], "Balance")
        self.assertEqual(parsed_dict["capture_css_selectors"][0]["selector"], ".balance-value")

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

if __name__ == '__main__':
    unittest.main()
