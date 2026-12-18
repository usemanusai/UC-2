# Refactor Audit: Cloudflare Solver Shadow DOM traversal Fix

- **Date/Time:** 2026-07-02 20:55:00
- **Refactor Name:** CFShadowDOMFix

## 1. Description of Changes
The previous implementation of the Cloudflare Turnstile solver relied on standard `driver.find_elements` and standard CSS selectors. On pages that encapsulate the Turnstile widget inside Shadow DOM (e.g. OnlyFans, etc.), standard queries fail to detect or interact with the iframe and its internal checkbox. We rewrote the solver to use recursive JavaScript-based Shadow DOM traversal for both iframe detection/selection and checkbox click dispatching.

Additionally, because pages like OnlyFans render their forms and Turnstile widgets asynchronously (Single Page Applications / SPA), running the solver immediately upon navigation success is too early: the iframe and even the Turnstile scripts are not yet present in the DOM at the millisecond the page navigation completes. We are modifying `validator_pro_v2.py` to call `solve_cloudflare_challenge` at two additional critical checkpoints during form interaction:
1. Right before locating/interacting with the email/username field (which follows a 5-second initial load sleep).
2. Right before locating/clicking the submit/login button.

This ensures the Turnstile widget is fully rendered in the DOM when the solver runs.

## 2. Dismantled Logic (Preserved Verbatim)
```python
            elif field_id == "css_selector_email":
                # before_field_interaction lifecycle hook
                trigger_lifecycle_hook("before_field_interaction", {
                    "browser": browser,
                    "email": email,
                    "password": password,
                    "capture_settings": capture_settings
                })
                
                print_action("Locating email/username field...")
```

```python
            elif field_id == "css_selector_submit":
                print_action("Locating and clicking Submit button...")
```

## 3. Risks & Dependencies Checked
- **Non-blocking behavior:** Wrapped both solver calls in a try-except block to ensure any potential solver error or import issues are non-fatal and let the validation process continue.
