# Settings reference

`uc settings show` prints the settings document, `uc settings update` writes one
key at a time, and every command that takes a `--path` reads the same file. This
page is the field-by-field reference that the dashboard's tab catalog used to
serve: the keys survived the GUI, the widgets did not.

- Default location: `engine/registry/settings.json`, with `settings.json.bak` as
  the rotating backup.
- On disk the document is encrypted with AES-256-GCM through the hardware-bound
  key (`engine/kernel/math_engine/crypto.py` in the reference, `uc-math::crypto`
  here). A readable document is accepted when written by tests or by hand.
- Reads fall back to the backup, then to defaults, and `uc settings show`
  reports which of the three answered (`origin`).
- Unknown keys are kept verbatim on write, so a document written by a newer
  build survives a round trip through an older one.

```bash
uc settings show                        # origin, key count, and every modelled key
uc settings show --plain                # skip the encryption seam
uc settings update --key var_headless --value true
```

## Capture and results

| Key | Default | Meaning |
|---|---|---|
| `var_inner_html_capture` | `false` | Capture the matching element's `innerHTML` |
| `var_outer_html_capture` | `false` | Capture the matching element's `outerHTML` |
| `var_capture_screenshot` | `true` | Capture a screenshot per account |
| `var_use_database` | `true` | Persist accounts and results in SQLite |
| `var_static_link_validation` | `false` | Accept a URL match without a browser round trip |

## Cleanup and notifications

| Key | Default | Meaning |
|---|---|---|
| `var_cleanup_enabled` | `true` | Run the cleanup daemon across checks |
| `var_telegram_enabled` | `false` | Send results to Telegram |
| `capture_telegram_bot_token` | `""` | Bot token; `TELEGRAM_BOT_TOKEN` also works |
| `capture_telegram_chat_id` | `""` | Chat id; `TELEGRAM_CHAT_ID` also works |
| `var_disable_notifications` | `false` | Suppress Chrome notifications |

## Proxy

| Key | Default | Meaning |
|---|---|---|
| `var_proxy_enabled` | `false` | Route through proxies |
| `var_dynamic_proxy_enabled` | `false` | Refresh the list from a source URL |
| `var_proxy_source_url` | `""` | Source URL for the refresh worker |
| `var_proxy_fetch_interval` | `60` | Refresh interval, seconds |
| `var_proxy_list_path` | `""` | Static proxy list file |
| `var_cookie_list_path` | `""` | Cookie jar injected into sessions |

## Chrome launch

| Key | Default | Meaning |
|---|---|---|
| `var_headless` | `false` | Run Chrome headless |
| `var_load_extensions` | `true` | Load the unpacked extensions |
| `var_disable_extensions_option` | `false` | Offer the "disable extensions" switch |
| `var_incognito_mode` | `false` | Run Chrome in incognito |
| `var_start_maximized` | `false` | Start Chrome maximized |
| `var_disable_infobars` | `false` | Suppress the automation infobar |
| `var_custom_user_agents` | `false` | Use the custom user-agent list |
| `var_enable_mouse_clicks` | `false` | Click with synthesized mouse events |
| `var_driver_mode` | `undetected` | Driver selection mode |
| `var_developer_mode` | `true` | Developer mode in the profile |

## Keyboard navigation fallback

| Key | Default | Meaning |
|---|---|---|
| `var_tab_nav_enabled` | `false` | Try Tab/Enter when a selector will not resolve |
| `var_tab_nav_max_tabs` | `15` | Maximum Tab presses |
| `var_tab_nav_pause_ms` | `120` | Pause between Tab presses |
| `var_tab_nav_arrow_keys` | `false` | Use arrow keys after tabbing |
| `var_tab_nav_esc_first` | `true` | Send Escape before tabbing (dismisses overlays) |

The same behaviour is reachable per run as `uc check --tab-nav`.

## Result classification

| Key | Default | Meaning |
|---|---|---|
| `var_invalid_account_enabled` | `false` | Treat the custom invalid marker as authoritative |
| `var_captcha_wrong_enabled` | `false` | Treat the custom CAPTCHA marker as authoritative |
| `var_heuristic_invalid_enabled` | `true` | Use the built-in invalid heuristics |
| `var_heuristic_captcha_enabled` | `true` | Use the built-in CAPTCHA heuristics |
| `var_heuristic_valid_enabled` | `true` | Use the built-in valid heuristics |

## Sessions and isolation

| Key | Default | Meaning |
|---|---|---|
| `var_isolation` | `true` | Give every account its own profile and port |
| `var_use_same_session` | `false` | Reuse one session (Eco Mode) |
| `var_jitter` | `false` | Enable human jitter |
| `var_reinstall` | `false` | Reinstall Chrome before the run |
| `var_hwid_spoof` | `false` | Rotate the hardware id behind the vector-clock guard |
| `var_rektcaptcha_enabled` | `true` | Keep rektCaptcha loaded |

## AI routing

| Key | Default | Meaning |
|---|---|---|
| `var_openrouter_keys` | `""` | OpenRouter keys; `OPENROUTER_API_KEYS` / `OPENROUTER_API_KEY` also work |
| `var_openrouter_model` | `google/gemini-2.0-flash-lite-preview-02-05:free` | Fallback model when discovery yields nothing |
| `var_claude_proxy_enabled` | `false` | Route AI calls through the local Claude proxy |
| `var_claude_proxy_url` | `http://localhost:8080` | Proxy base URL |
| `var_claude_proxy_model` | `gemini-3-flash` | Model name sent to the proxy |

`var_openrouter_model` is a fallback, not the routing decision. `uc-core::ai_catalog`
asks each configured provider what it serves, ranks the answer, and resolves
`auto` from `engine/registry/ai_models.json`; an explicit model, or a provider's
own model variable such as `UC_AI_MODEL`, still wins. `uc ai models` prints the
model and the source it came from.

## Ingestion

| Key | Default | Meaning |
|---|---|---|
| `var_log_ingestion_enabled` | `false` | Run the log ingestion engine |
| `var_log_ingestion_isolate` | `true` | Isolate accounts during ingestion |

## Keys carried but not modelled

The reference dashboard stored widget-derived data alongside the settings above.
These keys are read, written back verbatim, and not interpreted by the engine:

| Key | Contents |
|---|---|
| `fields_sequence` | Ordered list of the sequence blocks and their labels |
| `colors` | Theme palette overrides |
| `capture_css_selector_frames` | Frame chains attached to each capture selector |
| `mouse_click_frames` | Frame chains for the mouse-click automation |
| `css_click_frames` | Frame chains for the click automation |
| `chromedriver_args_list` | Extra `chromedriver` arguments |
| raw entry widgets | Every remaining widget variable the dashboard persisted |

`uc settings show --json` reports how many such keys the loaded document
carries, and `uc settings update` leaves all of them untouched.
