//! Prompt templates for the discovery pipeline.
//!
//! Port of the two `discovery_bridge` prompts. The Python templates use
//! `str.format`, so literal JSON braces were doubled; these constants hold the
//! formatted text with the placeholders kept as `{target_url}`,
//! `{dom_elements_json}`, and `{accessibility_tree}` for plain substitution.

/// Prompt used by the HTML fallback path.
pub const DISCOVERY_PROMPT_TEMPLATE: &str = r##"You are an AI CSS selector discovery agent. You are analyzing the HTML source of a login page to identify the exact CSS selectors for each interactive form field.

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
{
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
}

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
"##;

/// Prompt used by the agent-browser accessibility-tree path.
pub const ACCESSIBILITY_PROMPT_TEMPLATE: &str = r##"You are an AI browser agent. You are analyzing the interactive accessibility tree of a login page to identify the exact elements for each interactive form field.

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
{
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
}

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
"##;

/// Fill the HTML-mode prompt.
pub fn html_prompt(target_url: &str, dom_elements_json: &str) -> String {
    DISCOVERY_PROMPT_TEMPLATE
        .replace("{target_url}", target_url)
        .replace("{dom_elements_json}", dom_elements_json)
}

/// Fill the accessibility-tree prompt.
pub fn accessibility_prompt(target_url: &str, accessibility_tree: &str) -> String {
    ACCESSIBILITY_PROMPT_TEMPLATE
        .replace("{target_url}", target_url)
        .replace("{accessibility_tree}", accessibility_tree)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn html_prompt_substitutes_both_placeholders() {
        let prompt = html_prompt("https://example.test/login", "[{\"tag\":\"INPUT\"}]");
        assert!(prompt.contains("Target URL: https://example.test/login"));
        assert!(prompt.contains("[{\"tag\":\"INPUT\"}]"));
        assert!(prompt.contains("\"login_url\": \"https://example.test/login\""));
        assert!(!prompt.contains("{target_url}"));
        assert!(!prompt.contains("{dom_elements_json}"));
        assert!(!prompt.contains("{{"));
        assert!(prompt.contains("\"email_field\""));
        assert!(prompt.trim_end().ends_with("no explanation."));
    }

    #[test]
    fn accessibility_prompt_substitutes_the_tree() {
        let prompt = accessibility_prompt("https://example.test", "@e1 textbox \"Email\"");
        assert!(prompt.contains("@e1 textbox \"Email\""));
        assert!(prompt.contains("Target URL: https://example.test"));
        assert!(!prompt.contains("{accessibility_tree}"));
        assert!(prompt.contains("stable reference codes"));
    }
}
