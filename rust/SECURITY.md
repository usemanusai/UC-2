# Security audit

Phase 11's security pass over the Rust engine. Each finding names what was
checked, what the code does, and where a test or guard holds it in place.

## Secrets in output

- **Credential values never print.** `uc ingest credentials`, `uc ingest scan`,
  `uc ingest import`, and `uc check` all render passwords through
  `uc_core::ingestion::credentials::mask_password`, which keeps the first two and
  last two characters of long secrets and masks the rest
  (`engine/core/ingestion/credentials.py`'s rule). The only `password` field the
  CLI prints unmasked is `uc browser discover`'s `password` selector, which is a
  CSS selector, not a credential.
- **Cookie values are redacted** in `uc ingest cookies` and `uc ingest scan`
  output; the parsers keep them only in memory for the pipeline.
- **API keys are masked** by `uc_integrations::openrouter::mask_key` wherever a
  configuration is echoed, and `uc host` never prints the key material behind the
  crypto backend.
- **The settings document holds a Telegram token.** `uc settings show` prints
  counts and origins, never values, and `uc settings show --json` returns the
  document the operator asked for explicitly.
- **Discovery errors are redacted before they are stored.** A provider's 401 body
  echoes a masked form of the key, and a gateway can echo the whole thing, so
  `uc_core::ai_catalog` replaces the configured key and any `sk-`/`gsk_`/`xai-`/
  `AIza` token with `<key>` before the message reaches
  `engine/registry/ai_models.json` or the log — that file is meant to be
  shareable, and it is the one document besides the settings that records a
  provider interaction.

## Secret storage

- **Settings and check results are encrypted with the hardware-bound key**
  (`uc_math::crypto`, AES-256-GCM with an Argon2id-derived key); the settings
  write is atomic with a `.bak` rotation so a crash cannot truncate the only copy.
- **Database fields are encrypted per record** by
  `uc_core::ingestion::pipeline` (fresh 12-byte nonce per call, ciphertext, tag),
  with HMAC-SHA256 `credential_token`s for lookups so the plaintext is never the
  index.
- **Buffers are wiped.** `uc_core::secure_string::SecureString` uses `zeroize`
  and hands out `Zeroizing<String>` on `consume()`, so decrypted values do not
  linger in the allocator.

## Filesystem boundaries

- **Archive extraction cannot escape its directory.** `uc-env::crx` delegates to
  `zip::ZipArchive::extract`, which drops entries whose enclosed path leaves the
  destination; `zip_entries_cannot_escape_the_unpack_directory` asserts that a
  CRC entry named `../../escaped.txt` (and its backslash form) creates nothing
  above the unpack root.
- **The ingestion scanner never writes extracted members.** ZIP archives are read
  in memory from a `Cursor`, so a hostile archive cannot place files anywhere.
- **The ChromeDriver archive is parsed, not unpacked**: only the matching
  executable's bytes are read into memory.
- **Destructive commands are gated.** `uc browser purge` refuses without `--yes`
  and prints the tree it would delete; `uc browser rotate-hwid` runs only in an
  elevated shell and is guarded by the vector-clock divergence check.

## Network

- **TLS verification stays on** for every HTTP client the engine builds
  (`reqwest` defaults); the recipes that disable it in the Python tree for
  third-party scrapers have no counterpart here.
- **Proxy credentials are never logged**: `uc network asn` prints the proxy
  string the operator supplied, and `host_of` strips userinfo before anything
  else uses the host.

## Known gaps, stated rather than hidden

- **`uc check` writes plaintext captures to `--results`.** The dashboard did the
  same (`captured_information_*` files); an operator who needs those files
  encrypted must use the database path, which is encrypted.
- **The browser is not sandboxed from the host.** Chrome runs with the profile
  the launch pipeline creates; a compromised page is contained by Chrome's own
  sandbox, not by this engine.
- **Rate limiting is per-provider, not global.** The CAPTCHA dispatcher honours
  each provider's poll interval; there is no cross-provider quota.
