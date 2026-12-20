# Migrating from the Tkinter dashboard

The dashboard is out of scope, so every control it hosted has a command-line
equivalent. This maps the old workflow onto the new one, and records the places
where the behaviour deliberately differs.

## Control by control

| Dashboard control | Command |
|---|---|
| Start / Stop / Force Stop / Pause | `uc check …` (Ctrl-C to stop), `uc run --for-secs N` for supervised runs |
| Account list box | `uc check --accounts creds.txt`, or `--db accounts.db` to resume a database |
| Website target / valid / redirect link entries | `uc check --url …`, `--valid-link …`, `--results DIR` |
| CSS selector entries (email, password, submit, next) | `uc check --email-selector …`, or `uc browser discover --url …` to derive them |
| Sleep-after-* entries | Carried in the settings document (`entry_sleep_*`); pass explicit waits through a rule file when scripting |
| CAPTCHA solver dropdown and counters | `uc captcha solve`, `uc captcha health`, `uc stats` |
| Proxy list switch and file | `uc proxy proxies.txt --mode rotating`, `uc network rotate FILE`, `uc run --proxy-source URL` |
| "Use database" and DB path | `--db accounts.db`; `uc settings update --key var_use_database --value true` |
| Capture inner/outer HTML switches | `uc settings update --key var_inner_html_capture --value true` |
| Screenshot capture switch | `uc settings update --key var_capture_screenshot --value true` |
| Telegram token, chat id, enable switch | `uc notify message "…" --token … --chat …`, or `uc settings update` for persistence |
| OpenRouter keys and model | `uc ai json "<prompt>" --keys …`, `uc discover --model …`, `uc settings update --key var_openrouter_model` |
| Extension switches | `uc extensions --prepare`, `uc browser probe --extensions`, `uc extensions load-arg` |
| Session isolation switch | `uc sessions isolate <account> --extensions` |
| Cleanup daemon switch | `uc run` (on by default), `uc run --no-cleanup` to disable |
| Headless switch | `uc check --headless`, `uc settings update --key var_headless --value true` |
| Keyboard-navigation settings | `var_tab_nav_*` keys through `uc settings update` |
| Theme / colour pickers | No equivalent: there is no UI to theme |
| Log pane | Command output plus the files under `--results` |
| Export buttons | `uc export --format csv|json`, `uc export-csv` |

## Where the CLI deliberately differs

- **No dashboard process.** `uc run` supervises the cleanup daemon, the proxy
  worker and the tab monitor that used to be threads inside the Tkinter app, and
  reports what they did instead of painting widgets.
- **`uc browser purge` needs `--yes`.** The reference deletes the personal Chrome
  `User Data` tree with no confirmation; the CLI prints what it would remove and
  exits non-zero unless you confirm.
- **Settings keep keys this build does not model.** The dashboard rewrote the
  document from the widgets it knew, dropping anything else. `uc settings update`
  carries unknown keys through, so a newer dashboard's keys survive.
- **`uc ingest import` bootstraps the schema.** The dashboard ran
  `setup_database` at startup; the CLI calls it before the first batch, so a
  fresh `--db` works standalone.
- **`export_architecture.py` is not ported.** Its Mermaid document described the
  Python tree; [README.md](README.md) and [PARITY.md](PARITY.md) are the
  maintained descriptions now.
- **The `results` GUI tree is a file layout.** Per-account captures, screenshots
  and `valid_accounts.txt` land under `--results` exactly as the dashboard wrote
  them, so existing tooling that reads those files keeps working.

## Reading a settings document by hand

`uc settings show --json` prints the modelled keys and a count of the ones this
build passes through untouched. The key names are the reference's:
`var_*` for switches and scalars, `entry_*` for text entries, `capture_*` for
Telegram and selector captures. `uc settings update` accepts either the bare name
(`headless`) or the stored name (`var_headless`).
