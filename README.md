# UC — undetected credential validator

> A Rust engine and composable `uc` command line for multi-account credential
> validation against bot-protected login forms, with CDP-driven Chrome control,
> one-at-a-time CAPTCHA solver rotation, and a formal action verifier.

UC was a Python project wrapped in a Tkinter dashboard. The engine now lives in
`rust/` as a workspace of twelve crates behind a single binary, and the dashboard
is retired: every control it hosted has a command ([MIGRATION.md](rust/MIGRATION.md)).
The Python modules stay in the tree as the behavioural reference and as the
oracle the Rust tests are written against.

---

## At a glance

| | |
|---|---|
| **Version** | 2.0.0 (`rust/Cargo.toml`) |
| **Binary** | `uc` (Windows: `uc.exe`), built from `uc-cli` |
| **Toolchain** | Rust 1.100.1, pinned in `rust/rust-toolchain.toml` |
| **Platform** | Windows 10/11 x64 is the primary target; the workspace builds and tests on Linux |
| **Ported surface** | 18,914 of 37,281 Python lines (50.7%), or 83.3% of the 22,701 lines outside the 14,580-line Tkinter monolith — measured against the reference tree at `d94efa4` |
| **Rust tests** | 942 across 40 suites (`cargo test --workspace`) |
| **Reference tests** | 1,755 cases (pytest over `tests/`) |
| **Chrome** | 120+; the engine attaches over DevTools and does not require chromedriver for launch |

Out of scope, by directive: the Tkinter dashboard (`validator_pro_v2.py`,
`main_interface.py`), Selenium/undetected-chromedriver driver shims, and the
scripts that were never part of the engine. [PARITY.md](rust/PARITY.md) accounts
for every Python file, ported or not.

---

## What it does

| Area | Capability |
|---|---|
| **Browser kernel** | Launches physical Chrome with a randomized remote-debugging port, attaches over CDP, prunes duplicate tabs, sweeps zombies between retries, and unlocks stale profile singletons |
| **Login checks** | Per-account runs with selector fallback, human typing rhythm, rule hooks, result classification into `valid.txt` / `custom.txt` / diagnostics, and resumable `accounts.db` state |
| **Selector resolution** | 9,936-entry heuristic corpus (3,585 email, 2,638 password, 2,388 submit, 1,325 next) composed from autofill tokens, test-id attributes, framework hooks, and localised copy; explicit-override tier, and AI discovery over the accessibility tree with an HTML fallback |
| **Stealth** | Parametric Bézier cursor paths, fBm-modulated typing, Gaussian-copula network fingerprint parameters, Win32 `SendInput` injection, Cloudflare Turnstile click-through |
| **CAPTCHA** | Eight Chrome Web Store solvers (reCAPTCHA, Turnstile, hCaptcha, text, grid, slider) plus two local ones — the REA capture suite and the inpainting slider solver — under a single-at-a-time rotation with cooldown gates, plus a local RapidOCR CPU tier, the Claude proxy bridge, provider APIs (2Captcha, CapSolver, AntiCaptcha), and a local BYOK vision path |
| **AI** | 23-provider BYOK registry over five wire protocols, OpenRouter key rotation with backoff, and live model discovery so `auto` resolves to what a provider serves today |
| **Verification** | Formal checks over action sequences — coordinate bounds, click cooldowns, navigation order, text budgets, field-tag match — with failing step indices |
| **Computation** | Structural entropy scan, persistence homology and Mapper, fractional-Langevin motion, EDF scheduling, M/G/1 queue modelling, vector clocks, Argon2id/AES-GCM crypto |
| **Data** | Stealer-log ingestion with cookie pairing and a 5% rejection gate, SQLite export to CSV/JSON, native ↔ `.loli` ↔ `.svb` ↔ `.opk` conversion |
| **Operations** | Cleanup daemon, proxy list refresh, CDP tab monitor, Telegram notifications, solver statistics, self-update from GitHub releases |

---

## How it works

The tables above say what exists; this section says how each part decides what
to do, so a run can be reasoned about rather than guessed at.

### 1. Finding the fields: three tiers

`uc check` never depends on one selector. A field is resolved in order, and the
first tier that answers wins:

| Tier | Source | What happens |
|---|---|---|
| 1 | Explicit selector | `--email-selector` and friends, searched recursively through nested frames |
| 2 | Heuristic corpus | 9,936 selectors (3,585 email, 2,638 password, 2,388 submit, 1,325 next) with multi-language placeholders, `aria-label`s, `data-testid` conventions, component-library hooks, and structural `:has()` fallbacks; the whole ordered list is evaluated in one page-side pass (open shadow roots included) and each candidate is checked for displayed, enabled, and correct `type` |
| 3 | AI discovery | The accessibility tree (or a cleaned HTML fallback) goes to the model, and a validated `DiscoveryResult` comes back |

Tier 2 also carries the error side: 364 multilingual text patterns and 94
container selectors, which is how "wrong password" is told apart from "wrong
CAPTCHA" from "account locked". The verdict is cached per URL for
seven days in `discovery_cache`, so repeated runs of the same site do not pay
for tier 3 again. `uc discover --no-cache` forces a fresh answer, and
`uc browser find --field email` exercises tier 2 alone on a live page.

Tier 3 has one acknowledged limit: the HTML fallback caps its payload at 150
interactive elements to bound token spend, so a very dense single-page app can
hide a login field beyond that window. The accessibility-tree path has no such
cap and is preferred; `--html-only` opts into the smaller one.

### 2. Looking like a person

`uc-personas` builds a persona — device class, temperament, profession,
keystroke dynamics, mouse dynamics, cognitive latencies — anchored to the hour
of the day, and every interaction is derived from it. Each persona is drawn
from a catalogue of 200 named personalities (`night_shift_nurse`,
`forensic_accountant`, `weekend_forager`, …), each carrying its own profession,
pointing device, habit, and trait multipliers that bias the sampled parameters;
`uc persona --list` prints the catalogue and `uc persona --personality <id>`
pins one:

- **Cursor**: cubic Bézier path between the two points with randomized control
  offsets, sampled with 1–5 ms pauses, plus a 5% misclick-and-correct branch
  clamped to the viewport. On Windows, `uc browser hid` can inject the same
  movement through `SendInput` so the events look hardware-level.
- **Typing**: WPM-derived base delay varied 50–250%, interspersed with
  200–500 ms cognitive pauses, fBm delay noise, QWERTY-adjacency typos with
  backspace corrections, and shifted-symbol weighting.
- **Scrolling**: fBm-modulated increments rather than one jump.
- **Fingerprint**: a Gaussian-copula sample of screen, hardware, and TLS/TCP/
  HTTP2 parameters (`uc network params`), consistent across a session.

Every engine takes a seed (`--seed`), so a run can be replayed exactly when
something goes wrong.

### 3. Isolating an account

With `var_isolation` on, each account gets a profile directory under
`temp_sessions/` and a debug port picked from 15000–25000 that is neither
registered nor bindable. Before Chrome starts, a `Preferences` document is
seeded into the profile so the welcome wizard is skipped and developer mode is
on; extension IDs are recovered from `_metadata/verified_contents.json` (JWS
payload, base64url) so scripts can run in cross-origin frames, and the icons are
pinned. Cookie, proxy, and user-agent injection goes through unpacked extensions
using `chrome.cookies`, `chrome.proxy`, and `declarativeNetRequest` rather than
`chrome.debugger`, which would raise the automation infobar.

`uc sessions create|list|cleanup|purge` drives the same registry the daemon
sweeps, deleting anything older than 3600 seconds. Eco Mode (`var_use_same_session`)
trades that isolation for speed by reusing one profile and port.

### 4. Getting past the CAPTCHA

There are two independent paths, and they can both be on:

- **Solver extensions**: eight Chrome Web Store solvers (the Raptor reCAPTCHA
  and Turnstile solvers, NoneCap hCaptcha, Captcha Helper, CaptchaX,
  BlazCaptcha, Auto CAPTCHA with LLM and the Universal CAPTCHA Detector) plus
  the local REA capture suite and the local inpainting slider solver held in
  one catalogue (ten records) with their real store IDs, capabilities, host
  scope, credentials, and storage documents. The reCAPTCHA and hCaptcha
  records carry the `recaptcha` and `hcaptcha` capabilities, so the rotation
  routes image-grid challenges to them; their solvers click the tiles in the
  page and can take minutes before the token appears. A local record carries an
  unpacked directory instead of a store ID; `UC_<SLUG>_EXTENSION_DIR` relocates
  any local record, and `UC_REA_EXTENSION_DIR` stays honoured for the REA
  suite. `uc solvers plan` picks one per challenge and host (host-specific
  first, then priority, gated by capability, credentials, and cooldown);
  `uc solvers activate` applies that decision to a live Chrome through the CDP
  `Extensions` domain, unloading the others so exactly one runs. Runtime
  switching needs Chrome started with `--enable-unsafe-extension-debugging`;
  without it, the launch-time planner still narrows `--load-extension` to one.
  The catalogue is also read from the external
  [uc-solver-registry](https://github.com/usemanusai/uc-solver-registry), so an
  extension can be added, updated, or removed by a pull request there instead of
  a rebuild here — see [The solver registry](#the-solver-registry).
- **Model-driven solving**: an image is read by the local RapidOCR CPU tier
  first, then its judge panel's shortlist is handed to the local Claude proxy to
  adjudicate, then the proxy reads the image blind, then a provider API
  (`uc captcha solve`) or a BYOK vision provider. Solutions are cached so the
  same challenge is not paid for twice, and every attempt lands in
  `captcha_stats.json`, which `uc stats` reports.

#### The inpainting slider solver

`chrome_extensions/inpainting_slider` is a Manifest V3 extension that solves
inpainting slider challenges (Aliyun Captcha 2.0 and relatives) in the page. It
detects the popup, background, piece, handle and refresh control, reads the two
captcha images, locates the inpainted gap with eleven cues (boundary
continuity, inpainting smoothness, background anomaly, edge ratio, spread
difference, blurred correlation, detail erasure, seam step, hole smoothness,
gradient continuity across the mask border, ghost fill) plus a parabolic
sub-pixel refinement, and drives the handle with piece-position feedback. Two
curves decide the offset: the continuity score, 3*z(gradient continuity) +
2*z(hole smoothness) + 0.5*z(seam step) with each z-score clamped to 2.5
standard deviations, and the ghost fill (the brightness contrast of the piece's
blurred copy inside the hole divided by the background's interior detail). A
ghost peak at least 2.5 px from continuity and 4 standard deviations above its
curve's spread is averaged with the continuity pick; an uncorroborated ghost
peak needs 5 standard deviations to decide alone. A combined seam and hole
margin of at least 1.5 that is more than 20 px from both continuity and
smoothness decides as `combined`. Continuity and smoothness within four pixels
are averaged. Otherwise a piece mask fill below 0.55 with a continuity margin
of at least 0.25 chooses continuity, a continuity margin above the smoothness
margin and at least 0.25 chooses continuity, and a smoothness/anomaly consensus
within four pixels decides as `smooth+anomaly`; a sparse-fill continuity pick
is averaged with the boundary, seam, and gradient cues when at least two of
them agree within six pixels, and a solo ghost peak is averaged with those
cues when at least two agree within two pixels. A weak continuity peak that
the smoothness peak does not corroborate is reported as not confident so the
instance is refreshed instead of spending a verify on it. A main-world fetch/XHR hook forwards the verify
response so the extension can read the `VerifyCode`, and a rejected or
ambiguous instance is refreshed before the next attempt. It is registered as
`inpainting-slider` (priority 16, capability `slider`) and installed at
`/opt/uc-extensions/inpainting_slider` in the UC-2-MCP image.

The extension publishes its state on a hidden `#uc-inpainting-slider-status`
node so a driver outside the page can cooperate with it. `uc-browser::slider`
is that driver: it presses, moves and releases the handle through XTest
(`xdotool`) when a display and `xdotool` are available, falling back to CDP
`Input.dispatchMouseEvent` so Chrome marks the pointer trusted, reading the
piece offset after every move, tracking the slider-to-piece slope from
consecutive samples (the drag works in either direction from wherever the piece
starts) and refining with a bracket that interpolates between the last samples
below and above the target until no untried handle pixel is left. Both paths
refine against the exact target with measured-slope feedback up to 24
iterations and restore the best sample before release, so drags land within
`options.tolerance_px` (default 0.3 px) instead of stopping at a two-pixel
bias. In external drag mode the extension finds the gap and verifies the
answer while the driver performs the motion; alone, the extension drags with
synthetic pointer events.

`uc-browser::DeviceFingerprint` is the per-profile identity behind that stealth
payload: it persists `uc-device-fingerprint.json` in the profile, derives a
coherent User-Agent, platform, locale, timezone, screen, hardware, WebGL, and
noise-seed bundle from the seed and Chrome major version, applies native CDP
overrides before navigation, and registers the stealth payload for new
documents. `UC_FINGERPRINT_OS`, `UC_FINGERPRINT_PATCHES`,
`UC_FINGERPRINT_WEBGL`, `UC_FINGERPRINT_CANVAS`, and `UC_FINGERPRINT_AUDIO`
gate the identity and patches.

Two supporting pieces came out of the same journey: `uc-browser::dom_probe`
answers the evidence questions (challenge verdict, login form, page snapshot)
straight from the DOM over CDP when the REA extension is not loaded, and
`uc-browser::stealth` can now be told to apply no patches
(`apply_patches: false`) or to skip named hosts (`exclude_hosts`), because
the canvas and WebGL perturbation is itself a signal to a risk engine.

#### The local OCR tier

A text CAPTCHA is one line of text, so it is read on the CPU before any model
call is spent. Two interchangeable packages provide the engine, and both expose
the same `from rapidocr import RapidOCR` call:

| Package | Engine | Install | Notes |
|---|---|---|---|
| `rapidocr` | ONNX Runtime, PP-OCRv6 models | `pip install -r requirements-ocr.txt` | Apache-2.0 models, downloaded once (~30 MB) |
| `rapidocrlite` | native C++ PP-OCRv6, no ONNX Runtime, no OpenCV | `pip install rapidocrlite` | `UC_OCR_MODEL_TYPE=lite` uses ~17 MB of bundled weights under a modified OpenRAIL-M licence |

Install one, never both: they write the same `rapidocr` package directory.

The tier runs detection-free (`Global.use_det: False`) by default, because the
PP-OCR detector is a *text-line* detector and merges or drops glyphs on rotated,
overlapping characters. On a synthetic corpus of 14 noisy CAPTCHAs, detection-free
recognition matched 10/14 exactly and 12/12 on the easier 12-image set, where the
detector managed 3/12 — at ~30 ms per image instead of ~450 ms. `UC_OCR_MODE=detect`
restores the detector for segmented or multi-line images.

Readings below `UC_OCR_MIN_CONFIDENCE` (default `0.62`) are discarded rather than
typed, and the answer is then requested from the Claude proxy. Answers the form
already rejected are never offered twice.

`UC_OCR_CONSENSUS=1` makes the tier stricter: it runs the whole ladder and
accepts an answer only when the two best variants agree, declining on a
disagreement so the next solver tries instead of a wrong answer being typed. It
costs the full ladder (~80 ms) rather than one variant, which is why it is off by
default — this tier is one of several solvers, and declining is cheap. Every knob
is an environment variable:

| Variable | Default | Meaning |
|---|---|---|
| `UC_OCR_ENABLED` | on | `0`/`false`/`no`/`off` disables the tier |
| `UC_OCR_MODE` | `line` | `line` (detection-free) or `detect` |
| `UC_OCR_MIN_CONFIDENCE` | `0.62` | gate below which a reading is discarded |
| `UC_OCR_EARLY_EXIT_SCORE` | `0.90` | stop the preprocessing ladder at this score |
| `UC_OCR_MODEL_TYPE` | — | `lite` selects RapidOCRLite's bundled weights |
| `UC_OCR_CONSENSUS` | off | `1` accepts an answer only when two variants agree |
| `UC_OCR_PANEL` | **on** | votes the eleven-judge panel; `0` keeps the ladder alone |
| `UC_OCR_VOTE_SHARE` | `0.85` | share of the panel's confidence the answer must exceed |
| `UC_OCR_VERIFY` | **on** | confirms the answer with a second, differently rendered panel |
| `UC_OCR_VERIFY_SHARE` | `0.85` | share that confirming panel must exceed |
| `UC_OCR_MIN_PANEL_VOTES` | `2` | judges that must back the answer |
| `UC_OCR_ADJUDICATE` | off | `1` lets the model choose among the panel's candidates |
| `UC_OCR_REQUIRE_MODEL` | **on** | types an OCR answer only when a model reads it too; `0` restores the tier ladder |
| `UC_OCR_CONFIRM_MODEL` | resolved from the gateway's live `/v1/models` | explicit pin for the model that confirms an OCR answer |
| `UC_OCR_CONFIRM_BASE_URL` | the proxy default | gateway that serves the confirming model (e.g. the OpenProxy gateway) |
| `UC_OCR_CONFIRM_TOKEN` | the proxy token | bearer token for that gateway |
| `UC_OCR_PERSISTENT` | on | `0` runs one OCR process per image instead of a daemon |
| `UC_OCR_DAEMON_COMMAND` | `python -m ai_captcha.ocr_daemon --stdio` | the persistent command |
| `UC_OCR_COMMAND` | `python -m ai_captcha.ocr_cli --stdin --json` | the one-shot command |

The Rust engine does not link a C++ OCR library: `uc-captcha::ocr` drives an OCR
process and applies the same normalisation, gate, and rejected-answer rule. Any
binary that honours the contract can replace the reference.

A process start plus a model load costs 1–2.5 s, and a check run meets several
images, so the default transport keeps one process alive. `uc-captcha::ocr`
spawns `UC_OCR_DAEMON_COMMAND` once and speaks a framed protocol with it — a
4-byte big-endian length, then the image, and the same framing back with a JSON
reading. The child exits when stdin closes, so a crashed solver cannot orphan it,
and a dead or hung child is killed and respawned on the next read.

`uc check` starts that process once, on a background thread before the first
account, and exchanges a ping with it: the daemon warms its engine before
answering anything, so the ping returning is proof that the model is loaded. The
tier serialises its reads, so the first CAPTCHA waits for the warmup rather than
the run waiting for it, and the model load overlaps with browser launch. Every
account in the run shares the warm tier, and the handle is dropped when the run
ends, which kills the child. The Python validator does the same thing
in-process: `check_accounts_logic` warms the singleton engine on a background
thread at the start of a run.

#### The judge panel

One recogniser means one failure mode: the ladder's variants share the same
weights and the same pixels, so they agree on the same misread. The panel
(`UC_OCR_PANEL`, on by default) replaces that guess with an electorate of eleven
judges, chosen so they *cannot* fail together:

| Judge | What it sees differently |
|---|---|
| `raw`, `gray`, `x2`, `gray_x2` | the ladder's four renderings |
| `bin`, `bin_inv` | Otsu-binarised, and inverted |
| `sharp` | unsharp-masked and doubled |
| `band` | cropped to the ink's bounding box and doubled |
| `rot_neg`, `rot_pos` | rotated 6 degrees either way, which breaks stroke alignment |
| `detect` | the detector-plus-recogniser pipeline instead of full-image recognition |

Judges vote with their own reported confidence, so a sure judge outvotes a
hesitant plurality. An answer is accepted only when the leading text holds *more
than* `UC_OCR_VOTE_SHARE` (default `0.85`) of the panel's confidence and at least
two judges back it; an exact split is a refusal, not a coin flip.

The threshold comes from measurement, not taste. On a 40-challenge corpus of
noisy five-character CAPTCHAs (heavy noise, arcs, rotated glyphs, blur) the panel
priced out like this:

| Vote share | Answered | Right | Wrong |
|---|---|---|---|
| 0.50 | 31/40 | 22 | 9 |
| 0.55 | 28/40 | 22 | 6 |
| 0.60 | 24/40 | 20 | 4 |
| 0.65 | 23/40 | 20 | 3 |
| 0.70 | 21/40 | 19 | 2 |

Against the ladder alone on the same corpus - 25/40 right, 15 wrong typed,
precision 0.63 - a 0.65 share trades 5 correct answers for 12 fewer wrong ones.
The shipped bar is stricter than that, because a wrong answer is typed into the
form and costs the attempt while a refusal costs one model call or one fresh
challenge: see the cross-check below.

#### The cross-check

One panel is still one opinion, so nothing is typed on its word alone. The
shipped tier runs a **second panel over renderings the first never uses** and
requires both to reach the same string:

| Cross-check judge | What it adds |
|---|---|
| `bin_adaptive` | a local threshold, where the panel's Otsu cut is global |
| `gray_x3`, `blur_x2` | a 3x resample and a blurred 2x resample |
| `invert` | the frame with ink and paper swapped |
| `rot_neg12`, `rot_pos12` | a wider rotation than the panel's |
| `band_gray` | the ink band, cropped from greyscale |
| `detect` | the detector pipeline, the one rendering deliberately shared |

The deciding panel must clear `UC_OCR_VOTE_SHARE` and the confirming panel
`UC_OCR_VERIFY_SHARE`; both default to `0.85`. The confirming bar is held at the
deciding one because eight cross-check judges cannot clear 0.90 without reading
the same text: a seven-to-one confirmation scores 0.894 and would be refused.

Votes fold on case before they are tallied, and the spelling the panel's weight
preferred is what reaches the form. Without the fold, judges that read the same
characters and disagreed only about a letter's case were counted as separate
answers, which is how five of the lab's 26 challenges came to be refused.

| Corpus | Ladder alone | With the panel | Case fold and matched bar |
|---|---|---|---|
| Lab page, 26 challenges | 17 typed, 17 right | 21 typed, 21 right | **26 typed, 26 right** |
| 40-challenge noisy corpus | 11 typed, 1 wrong | - | 11 typed, 1 wrong |

The one wrong answer on the noisy corpus is a shared blind spot — ten of eleven
judges read `EGGHL` as `EGGV` and the cross-check agreed — which no share
threshold separates from a correct confirmation.

#### When "perfect" is the requirement

Model confirmation is the standing behaviour wherever a model is configured to
confirm with: an OCR answer is typed only when the proxy's model reads the same
string independently, and a mismatch - or an unreachable proxy - declines the
image entirely so the solve loop takes a fresh challenge. It costs one model
call per CAPTCHA and it is the only setting that can promise the form never
sees an unconfirmed answer, because the panels are one engine looking at one
image and can share a blind spot. Live, that blind spot is real: a run under
the strict panel typed `4B588` with both panels behind it, and the challenge
was something else.

The mode engages where a model is available: in the Python dispatcher when the
proxy tier is on and the local OCR tier is reading the image, and in the Rust
solver when the OpenRouter client has credentials. Where no model is configured
- no proxy, no keys - there is nothing to confirm with, so the strict panel
stays the last word and the tier ladder runs as before. `UC_OCR_REQUIRE_MODEL=0`
switches confirmation off and restores that ladder even when a model is
available.

The confirming model is resolved live from the endpoint's own `/v1/models`
listing rather than pinned to an id that will be retired: the bridge and the
CLI ask the gateway what it currently serves, keep the ids it reports as live
and healthy, rank the vision-capable ones by the gateway's priority (then the
newest version tuple for a plain listing), and cache the result in
`engine/registry/ai_models.json` for six hours. On the OpenProxy gateway that
picks the highest-priority live vision alias, and the choice follows the
gateway's live list as lanes come and go. `UC_OCR_CONFIRM_MODEL` pins a model
explicitly; when nothing resolves the confirmation declines instead of sending
a retired id. `UC_OCR_CONFIRM_BASE_URL` and `UC_OCR_CONFIRM_TOKEN` point the
confirmation at the gateway (or any other endpoint).

The benchmark that motivated the confirmation tier ran on the same gateway: a
150-image corpus (100 fresh served challenges plus 50 perturbed variants) put
the abliterated `Hassim-Sellata/Qwen3.8-27B-OBLITERATED` at 88/100 and 42/50
case-insensitively, typing 122 right against 1 wrong across the 150 runs - the
one wrong is the shared `NQP7W`/`NQP7V` blind spot every model in the benchmark
had. `mradermacher/Gemma-4-12B-OBLITERATED-GGUF` tied it on total accuracy and
was faster on the perturbed variants; the non-abliterated
`deepseek/deepseek-v4-flash-vision-exp` also tied on accuracy, and the baseline
`qwen/qwen3.8-27b` scored lower (82/100), so abliteration cost nothing here.
The UNFILTERED gateway's uncensored vision models were not usable: they never
received the image and returned a tool-trace error or echoed the prompt, so the
working models are on the main OpenProxy gateway. One operational caveat: the
OpenProxy gateway runs a routing harness that can substitute the requested
model (its response reports `model_substituted`). When the elected model cannot
read the image its reply does not match the OCR answer and the confirmation
declines, so the guarantee holds; the benchmark was measured while the gateway
routed to the requested models.

Measured on the same 26 served challenges, the model reading blind
(`qwen3.8-27b`, temperature 0) got 21 of 26 exactly right, and its five misses
were case errors or a dropped character. Confirming the strict panel's 17 answers
against it typed the same 17 and was right 17 times, because the comparison
ignores case and the panel's casing was the correct one. So on this page the
strict panel is already the stronger reader and the confirmation mode is a
belt-and-braces setting rather than an accuracy gain - it is there for a
deployment where a wrong answer is expensive enough to pay a model call to rule
out, not because it measured better here.

Two honest limits, both measured:

- **The judges are correlated.** On easy images ten or eleven of them agree, and
  on systematic misreads they agree on the *wrong* string. Live, the first attempt
  of a run read `RC2HZ` with all eleven judges behind it, and it was wrong. Eleven
  votes is not eleven independent opinions.
- **The recogniser's own score does not separate right from wrong readings.**
  Misreads scored 0.94-0.97 on the corpus, which is why the panel decides every
  image it is enabled for instead of deferring to a confident single read.

When the panel refuses, it reports the candidates behind the refusal, and
`UC_OCR_ADJUDICATE=1` turns those into a tier that asks the proxy's vision model
to choose one of them at temperature 0 - a reply naming anything else is refused
rather than typed, so the model can break a tie but cannot invent a string.

It is off by default because it was measured: with `qwen3.8-27b` on the 17
refusals from that corpus, the model recovered the truth in 6, including 6 of the
8 shortlists that actually contained it, and picked a wrong string 10 times. That
is a good trade for an operator who wants the extra recovery and a bad one for a
tier that would rather take a fresh challenge than type a guess.

`uc captcha health --probe` starts the tier and reports `warm` or `cold`, which
is the fastest way to tell a missing package from a broken command line. Every
tier records its own attempts, so `uc stats` shows how often `local-ocr` answered,
how often `local-ocr-adjudicated` confirmed an answer or settled a refusal from
the panel's shortlist, and how often the run deferred to the proxy.

Measured with RapidOCRLite 5.0.0a18: the warmup costs 2.0 s once, then every
image — including the first CAPTCHA of the run — reads in 20–25 ms. Six images
cost 1.87 s persistent against 9.16 s one-shot (1.3-2.0 s per image).

The panel costs more, and only where it is spent: eleven judges over one warm
daemon read a lab-page CAPTCHA in 228-231 ms on the server, against ~20 ms for
the ladder alone. That is still an order of magnitude below a vision call, and it
is what buys the precision above.

`UC_OCR_PERSISTENT=0` falls back to one process per image and runs
`UC_OCR_COMMAND`, the simpler one-shot contract (image on stdin, answer on
stdout) for an operator-supplied binary that does not speak the framing.

#### Puzzle kinds and verified routes

Not every CAPTCHA is a line of text. A page can ask for tile indices, click
coordinates, a drag distance, a rotation angle, an audio transcript, or a signed
token, and each of those has a different right answer shape.
`ai_captcha/puzzle_router.py` (and its Rust port `uc-captcha::puzzle`) is the
one place that knows, per kind, which routes can solve it, which vendor task
serves it, and what a structurally valid answer looks like. Every route's answer
is verified before it is returned: a reading that fails its verifier is
discarded and the next route runs, and when every route declines the router
returns a decline rather than a guess.

| Kind | Aliases | Routes, in order | Answer check | Vendor task (CapSolver / 2Captcha / AntiCaptcha) |
|---|---|---|---|---|
| `text_image` | `text`, `image_select`, `6char_alphanum`, `ocr` | local OCR → local vision → vendor → extension | normalized text, length, charset, rejected answers | `ImageToTextTask` |
| `math_captcha` | `math`, `arithmetic` | local OCR → local vision → vendor | digits, or an expression the router evaluates; checked against the prompt's expression when it has one | `ImageToTextTask` |
| `numeric_text` | `numeric`, `numbers` | local OCR → local vision → vendor → extension | digits only, length, rejected answers | `ImageToTextTask` |
| `image_grid` | `grid`, `recaptcha_grid` | local vision → vendor → extension | indices inside the grid, no duplicates, expected count | widget task when `widget` is set |
| `image_point` | `point`, `click` | local vision → vendor → extension | points inside the image, no near-duplicates, expected count | widget task when `widget` is set |
| `click_order` | `order`, `sequence` | local vision → vendor | ordered indices inside the order, or distinct points inside the image | widget task when `widget` is set |
| `slider` | `jigsaw`, `slide` | local vision → vendor → extension | positive offset within the track | widget task when `widget` is set |
| `rotate` | `rotation` | local vision → vendor | angle normalized to [-180, 180), non-zero | widget task when `widget` is set |
| `audio_captcha` | `audio` | local vision → vendor | normalized transcript, length, rejected answers | — |
| `recaptcha_v2` / `recaptcha_v3` | `recaptcha`, `recaptchav3` | vendor → extension | `03A…` token, at least 80 characters | `ReCaptchaV2TaskProxyLess` / `ReCaptchaV3TaskProxyLess` (CapSolver), `RecaptchaV2TaskProxyless` / `RecaptchaV3TaskProxyless` (2Captcha, AntiCaptcha) |
| `hcaptcha` | — | vendor → extension | `P1_`/`P0_`/`E0_` token, at least 60 characters | `HCaptchaTaskProxyLess` / `HCaptchaTaskProxyless` |
| `turnstile` | `cloudflare_turnstile` | vendor → extension | `0.` token, at least 80 characters | `AntiTurnstileTaskProxyLess` / `TurnstileTaskProxyless` |
| `geetest` | — | vendor → extension | v3 (`geetest_challenge`, `geetest_validate`, `geetest_seccode`) or v4 (`lot_number`, `captcha_output`, `pass_token`, `gen_time`) | `GeeTestTaskProxyLess` / `GeeTestTaskProxyless` |
| `funcaptcha` | `arkose` | vendor → extension | token of at least 20 characters | `FunCaptchaTaskProxyLess` / `FunCaptchaTaskProxyless` |
| `auto` | anything unknown | local OCR → local vision → vendor → extension | first verifier that accepts | — |

The vendor route is skipped when the vendor has no task for the kind (a
standalone slider, for example) or when the widget's required parameters are
missing; the extension route is skipped unless an installed solver advertises
the kind's capability (`image_text`, `numeric_text`, `image_grid`, `slider`,
`recaptcha`, `hcaptcha`, `turnstile`). A grid or point puzzle that belongs to a
token widget carries `widget` so the vendor task is the widget's task rather
than a generic image task. Text readings keep the model-confirmation rule: when
`require_model` is on and a confirmer is configured, a local OCR answer for
`text_image`, `math_captcha`, or `numeric_text` is accepted only after the model
reads the same string independently.

The vision prompts are written in the coordinate space vision-language models
actually report in, and the router converts the reply back:

- **Grid** asks for the tile indices in row-major order, with no example. A
  concrete example in the prompt is copied verbatim: with `for example [0, 4, 8]`
  the model returned three tiles for a four-tile puzzle and three for a
  two-tile one; without it, three of three live grids were exact.
- **Point** and **click-order** ask for `[x, y]` on a 0-1000 normalized grid;
  `normalize_vision_answer` scales the reply to pixels with the puzzle's own
  image size. The model ignores a request for pixel coordinates and answers on
  the 0-1000 grid anyway, so asking in that space and scaling is the contract
  that holds. Pointing objects of the form `{"point_2d": [x, y], "label": "1"}`
  are accepted and ordered by label.
- **Slider** asks for the gap's left edge in pixels with the track width stated
  in the prompt. Measured on the live model, that landed within 9 px on every
  variant, where the normalized-grid wording missed one by 32 px.
- **Rotate** asks for the arrow's tail and tip on the normalized grid and the
  router computes the angle from them. A direct angle estimate landed up to 19°
  off; the tail/tip angle landed within 10° on every live variant.

Python:

```python
from ai_captcha.captcha_dispatcher import CaptchaDispatcher
from ai_captcha.puzzle_router import Puzzle

dispatcher = CaptchaDispatcher("capsolver", api_key, proxy_base_url=gateway, proxy_token=token)
puzzle = Puzzle.from_image(
    png_bytes, "image_grid", prompt="Select all tiles with a bus",
    grid_rows=3, grid_cols=3, grid_base=0, expected_count=3,
)
answer = dispatcher.solve_puzzle(puzzle)
if answer.solved:
    print(answer.route, answer.answer)   # e.g. "local-vision" [0, 4, 8]
```

Rust:

```bash
uc captcha puzzle --kind image_grid --image grid.png --prompt "Select all tiles with a bus" \
  --grid 3x3 --expected-count 3 --json
uc captcha puzzle --kind slider --image slider.png --track-width 400
uc captcha puzzle --kind recaptcha_v2 --site-key 6Lc... --page-url https://example.com/login
```

`uc captcha puzzle` composes the same routes from the environment: the local
OCR tier (`UC_OCR_*`), the vision model (`UC_OCR_CONFIRM_BASE_URL` /
`UC_OCR_CONFIRM_MODEL` / `UC_OCR_CONFIRM_TOKEN`, or the OpenRouter keys — the
model resolves from the endpoint's live `/v1/models` unless pinned), and
the vendor (`--service` plus `--api-key` or the service's environment variable).
It prints the answer and exits 0 when one was verified, prints `declined: …` and
exits 1 otherwise; `--json` emits the route, the answer, and every attempt with
its reason and timing.

### 5. Routing the AI calls

Three tiers, tried in order:

1. The local Claude proxy, when enabled — OpenRouter-shaped requests rewritten
   for the proxy's model, no authorization header.
2. OpenRouter keys, rotated with backoff on 429/5xx.
3. The BYOK chain — 23 providers over five wire protocols, resolved from
   `UC_AI_PROVIDER`/`UC_AI_API_KEY`/`UC_AI_BASE_URL`/`UC_AI_MODEL` or the
   provider's own variables, refusing to invent a configuration when a required
   account, project, or region is missing.

A BYOK-only setup therefore needs no OpenRouter account, and
`uc ai providers` prints the chain in the order it would be tried with keys
redacted.

### 6. Verifying an action sequence

Before a sequence is executed, or afterwards from a log, `uc verify` evaluates
the full conjunction of constraints over it: coordinates inside the viewport,
minimum spacing between actions, a longer gap between clicks on the same target,
navigation-before-credentials ordering, per-field text within 256 characters,
combined text within 1024, and field-tag agreement. A failure names the failing
step indices and the violated constraint (`act_0_text_too_long`,
`total_text_length`), and the command exits 2 so it composes in scripts.

The Python model encoded those equalities as a Z3 formula and asked the solver
for satisfiability. The Rust checker evaluates the same conjunction directly and
reports the same failing steps, which is the information the unsat-core path
recovered — one fewer dependency, same answers.

### 7. Hardening the machine

`uc browser rotate-hwid` rotates the Windows `MachineGuid` and
`DigitalProductId` only after taking a vector-clock lease, so parallel workers
cannot interleave rotations. The synthetic profile is then checked against the
calibration corpus with a two-sided divergence gate (Youden-J calibrated
interval); Eco Mode skips the gate deliberately, because rejecting a profile
would discard the session it belongs to. `uc browser reinstall-portable` wipes
the fingerprint-bearing trees (`Cache`, `Code Cache`, `IndexedDB`, service
workers) while keeping configuration.

On the network side, `uc network params` derives the spoofed TLS/TCP/HTTP2
parameters including JA4 cipher order, and `uc browser stealth` applies the
runtime patches and reports what the page actually observes.

### 8. Watching and reporting

`uc run` supervises three background services: the cleanup daemon (stale
sessions and zombie Chrome), the proxy refresh worker (fetching a source URL on
an interval and swapping the rotator's list atomically), and the tab monitor
(finding the CDP port by scanning 10000–20000 and logging open tabs every
500 ms). `uc tab-monitor` runs that last one on its own.

`uc notify message|photo` delivers through Telegram with the reference's
formatting: large HTML payloads are dropped from messages, and text is clamped
to 4000 characters below the 4096 API limit.

### 9. Where the numbers come from

The math engines are not decoration — they decide behaviour:

| Engine | Used for |
|---|---|
| Structural entropy (AICC, CDE, graph/Laplacian energy) | Ranking a project's coupling and deciding the refactoring verdict in `uc entropy` |
| Tsallis/Rényi/KL/JS + stratified references | The two-sided divergence gate on synthetic fingerprints |
| Fractional Langevin + Bubble Entropy | Cursor trajectories that keep the Hurst exponent plausible |
| EDF scheduler, M/G/1 monitor | Ordering accounts and throttling when the queue saturates |
| Vector clocks | Lease discipline for registry-wide rotations |
| Persistence homology, Mapper, Zhang–Shasha | Similarity between DOM states and element trees |
| Argon2id + AES-256-GCM | Key derivation and envelopes for settings, sessions, archive records |

Figures that pin behaviour: 9,936 selectors, 364 error patterns, 94 error
containers, 23 AI providers, 10 solvers, 7-day discovery cache, 6-hour model
catalogue, 3600-second stale-session age, 256/1024-character text budgets,
4000-character Telegram clamp.

---

## Settings

Every dashboard setting survived the dashboard; only the widgets did not.
`uc settings show` prints the document, `uc settings update --key … --value …`
writes one key while preserving every key the build does not model, and
[rust/SETTINGS.md](rust/SETTINGS.md) documents all 49 keys with defaults and
meaning.

---

## Install

### Release archive

Tagged releases publish `uc-2.0.0-x86_64-pc-windows-msvc.zip` with a `.sha256`
sidecar; ordinary builds leave the same archive as a CI artifact
(`uc-release-windows`). Verify before unpacking, then put `uc.exe` on `PATH`.

```powershell
Get-FileHash .\uc-2.0.0-x86_64-pc-windows-msvc.zip -Algorithm SHA256
# compare with the .sha256 sidecar
Expand-Archive .\uc-2.0.0-x86_64-pc-windows-msvc.zip -DestinationPath C:\Tools\uc
C:\Tools\uc\uc.exe --version
```

`uc update check --apply` performs the same download and unpack from a running
binary.

### From source

```bash
git clone https://github.com/usemanusai/UC-2.git
cd UC-2/rust
cargo build --release -p uc-cli
./target/release/uc --help
```

The workspace pins `1.100.1` and caps cargo at two jobs
(`.cargo/config.toml`). Both are deliberate: release `rustc` jobs reserve 1–2 GB
of commit charge each, and the stock job count exhausts pageable memory on a
16 GB Windows host (`STATUS_STACK_BUFFER_OVERRUN`, "paging file is too small").

---

## Quick start

```bash
uc config --json                      # effective settings: defaults plus engine/registry/settings.json
uc chrome --json                      # Chrome, ChromeDriver, versions, profile directory
uc host                               # RAM, cores, volume serial, key backend

uc check --url https://app.example/login \
         --accounts creds.txt \
         --valid-link dashboard \
         --results results/
```

`creds.txt` holds `login:password` lines. `uc check` writes `valid.txt`,
`custom.txt`, and per-account diagnostics into the results directory, and
`--db accounts.db` makes a run resumable.

Selector discovery and validation before a full run:

```bash
uc discover https://app.example/login --json            # accessibility tree, then HTML fallback
uc browser find --field email --url https://app.example/login
cat > actions.json <<'JSON'
[
  {"type": "click", "x": 100, "y": 120, "width": 300, "height": 40, "timestamp": 0},
  {"type": "type",  "x": 100, "y": 200, "width": 300, "height": 40, "timestamp": 150, "text": "secret"},
  {"type": "submit","x": 100, "y": 260, "width": 120, "height": 40, "timestamp": 300}
]
JSON
uc verify actions.json                 # exits 2 when the sequence is UNSAT
```

---

## Command reference

`uc --help` lists every surface; these tables are the same set grouped by job.
Every command speaks `--json` where a machine-readable answer is useful.

### Diagnostics and configuration

| Command | Purpose |
|---|---|
| `uc config [--path FILE] [--json]` | Effective configuration and where each value came from |
| `uc settings show [--path FILE] [--plain] [--json]` | The settings document, its origin (main, backup, defaults), and unmodelled keys |
| `uc settings update --key var_headless --value true` | Change one key, preserving every key this build does not model |
| `uc chrome [--headless] [--debug-port N] [--json]` | Chrome/ChromeDriver discovery, versions, profile directory |
| `uc host` | RAM, cores, volume serial, identity integrity, key backend |
| `uc stats [--path FILE] [--json] [--reset]` | CAPTCHA solver counters (replaces the dashboard panel) |
| `uc heuristics [--field email]` | Corpus census and candidate resolution order |

### Validation and page automation

| Command | Purpose |
|---|---|
| `uc check --url … --accounts …` | Run the login sequence per account; `--valid-link`, `--db`, `--limit`, `--headed`, `--json` |
| `uc locate <selector> --url … [--text needle]` | Resolve a selector across frames with render-time honeypot checks |
| `uc rules run rule.json --url …` | Execute workflow rule actions or lifecycle hooks against a live page |
| `uc browser probe [--headed] [--url …] [--extensions]` | Launch, report DevTools state, prune to one tab, exit |
| `uc browser eval "<js>" [--url …] [--await]` | Attach over CDP and print the evaluated result |
| `uc browser find --field email [--url …]` | Resolve a login field with the heuristic corpus |
| `uc browser type --selector "#q" --text "…"` | Type with persona WPM, fBm jitter, and typo corrections |
| `uc browser click --selector "#b"` | Bézier cursor path with misclick and correction, then click |
| `uc browser detect-error --kind invalid [--url …]` | Match an error category against live page text |
| `uc detect-error --kind captcha --text "…"` | Offline detection over supplied text; returns the settings patch |

### Verification and analysis

| Command | Purpose |
|---|---|
| `uc verify actions.json [--width N] [--height N]` | Formal action-sequence verification; exit 2 on UNSAT |
| `uc tda points.json` | Vietoris–Rips persistence summary for a point cloud |
| `uc entropy <project-root> [--json]` | AICC, CDE, graph/Laplacian energy, coupling scores, refactoring verdict |
| `uc fingerprint [--seed N]` | Gaussian-copula behavioural fingerprint |
| `uc persona [--seed N] [--hour H] [--personality ID] [--list]` | Circadian persona from the 200-entry personality catalogue, or the catalogue itself |
| `uc crypto encrypt\|decrypt\|derive` | AES-256-GCM envelope and Argon2id derivation |

### Selector and model discovery

| Command | Purpose |
|---|---|
| `uc discover <url> [--html-only] [--no-cache] [--headed]` | AI selector discovery, cached in `discovery_cache` |
| `uc browser discover --url …` | Heuristic-first discovery on a live DOM, AI tier when configured |
| `uc ai json\|text\|persona <prompt>` | Chat call with key rotation and JSON enforcement |
| `uc ai providers [--refresh]` | The 23-provider BYOK registry and the resolved fallback chain |
| `uc ai models [--provider ID] [--refresh]` | Live model discovery: what each provider serves and what `auto` resolves to |

### The solver registry

The built-in catalogue is compiled in, which is right for the eight store
extensions and the two local records (the capture suite and the inpainting
slider) but wrong for anything that changes without a release. [uc-solver-registry](https://github.com/usemanusai/uc-solver-registry)
holds the catalogue as one JSON file per extension, with CI that validates the
schema, enforces the coherence rules, and downloads every package to read its
manifest back.

`uc solvers registry` fetches the published index, validates it again here, and
merges it over the built-in records. A registry record replaces a built-in one
with the same slug, so a version or a priority can be corrected without a
release.

| Variable | Effect |
|---|---|
| `UC_SOLVER_REGISTRY` | Index to load: an HTTPS URL or a path. Defaults to the published catalogue on `main`. |
| `UC_SOLVER_REGISTRY_OFFLINE` | Set to `1` to skip the network and use only the built-in catalogue. |
| `UC_INPAINTING_SLIDER_EXTENSION_DIR` | Unpacked inpainting slider solver directory. Defaults to `/opt/uc-extensions/inpainting_slider`. |
| `UC_REA_EXTENSION_DIR` | Unpacked REA capture extension directory. Defaults to `%USERPROFILE%\.mcp\rea-chrome-extension`. |

A record names one of three sources, and only one of them is a store:

- `store` — a Chrome Web Store ID, downloaded from the store update endpoint.
- `artifact` — a direct HTTPS URL with a pinned SHA-256, so a private extension
  can ship from a GitHub release, an object store, or any other host without a
  store listing. `uc solvers fetch` downloads it and refuses the bytes unless
  they hash to the pinned digest, so a replaced asset cannot be installed. The
  REA capture suite ships this way: its archive is attached to the
  [rea-v4.4.0 release](https://github.com/usemanusai/uc-solver-registry/releases/tag/rea-v4.4.0)
  in the registry repository.
- `local` — an unpacked directory on this machine, with `%USERPROFILE%` and `~`
  expanded at resolve time.

A registry that cannot be reached or does not validate is reported and the
built-in catalogue is left in place: a network failure must not stop a run.

### CAPTCHA and solvers

| Command | Purpose |
|---|---|
| `uc solvers list\|status\|plan\|record\|reset` | Catalogue, rotation state, cooldowns, attempt telemetry |
| `uc solvers fetch` | Merge the registry, then download every packaged solver — store CRXs verified against `verified_contents`, hosted artifacts verified against their pinned SHA-256; a local record is reported in place, not downloaded |
| `uc solvers registry [--source …] [--dry-run]` | Load the external registry, validate it, and merge it over the built-in catalogue |
| `uc solvers activate --port 9222 --solver captcha-helper` | Activate exactly one solver in a running Chrome |
| `uc captcha solve --task-type … [--params p.json]` | Create and poll a provider task |
| `uc captcha health [--url …] [--probe]` | Claude proxy health probe, local OCR configuration, and `--probe` to start the OCR tier and report whether it came up warm |
| `uc captcha ocr <image> [--json] [--previous …]` | Read an image CAPTCHA with the local CPU OCR tier |
| `uc captcha puzzle --kind … <image> …` | Route one puzzle through the verified routes for its kind and print the verified answer, or decline |

### Browser kernel and stealth

| Command | Purpose |
|---|---|
| `uc browser stealth [--url …] [--languages …]` | Apply fingerprint-hardening patches and report what the page sees |
| `uc browser hid [--x N --y N] [--click left] [--text …]` | Win32 `SendInput` injection (Windows only) |
| `uc browser cloudflare [--url …] [--attempts N]` | Detect and click through a Turnstile or interstitial challenge |
| `uc network params [--seed N]` | Spoofed TLS/TCP/HTTP2 parameters and JA4 cipher order |
| `uc network cookies cookies.json [--url …]` | Inject a cookie array into a fresh session over CDP |
| `uc extension-config --port N` | Post-launch pass writing each extension's `chrome.storage.local` defaults |

### Sessions, extensions and profiles

| Command | Purpose |
|---|---|
| `uc sessions create\|list\|cleanup\|purge\|isolate` | Isolated session registry: ports, profile directories, stale cleanup |
| `uc extensions [--root …] [--prepare] [--json]` | Unpacked directories, Chrome IDs, the `--load-extension` argument |
| `uc browser reinstall-portable --dir PATH` | Wipe fingerprint-bearing state, keep configuration |
| `uc browser purge --yes` | Kill automation Chrome, drop driver caches, delete user data (refuses without `--yes`) |
| `uc browser rotate-hwid` | Rotate Windows `MachineGuid`/`DigitalProductId` behind the vector-clock guard (needs admin) |

### Data: ingestion, conversion, export

| Command | Purpose |
|---|---|
| `uc ingest credentials FILE [--limit N]` | Logins with masked password lengths |
| `uc ingest cookies FILE` | Netscape, JSON, or SQLite jars with values redacted |
| `uc ingest scan PATH … [--workers N] [--max-depth N]` | Folders, files, and ZIPs; pairs credentials with same-directory cookies |
| `uc ingest import PATH … --db accounts.db [--dry-run]` | Validate (5% rejection), encrypt archive records, write accounts |
| `uc convert cfg.loli --to native` | native ↔ `.loli` ↔ `.svb` ↔ `.opk` |
| `uc export --db FILE --table NAME --format csv\|json` | Export a table |
| `uc export-csv results.sqlite hits out.csv` | CSV with the reference exporter's byte format |

### Proxies, daemons and maintenance

| Command | Purpose |
|---|---|
| `uc proxy proxies.txt --mode rotating` | Validate and rotate a proxy list (`host:port`, `host:port:user:pass`, `socks5://…`) |
| `uc network asn --proxy HOST:PORT` | Grade a proxy's egress ASN locally (GeoLite2), then on-line |
| `uc network rotate FILE` | Pick a residential proxy, rotating over datacenter entries |
| `uc run [--sessions DIR] [--proxy-source URL] [--monitor] [--for-secs N]` | Supervise cleanup, proxy refresh, and the tab monitor |
| `uc tab-monitor [--port N] [--polls N] [--interval-ms N]` | Log Chrome's open tabs every half second |
| `uc notify message\|photo` | Telegram delivery; token and chat fall back to settings or `TELEGRAM_BOT_TOKEN` / `TELEGRAM_CHAT_ID` |
| `uc driver update\|prewarm` | Pin the chromedriver matching the installed Chrome; cache its path |
| `uc update check [--apply]` | GitHub release check, optional download and unpack |

---

## Architecture

```
rust/
├── crates/
│   ├── uc-cli/          the `uc` binary: argument surface, JSON reporting, wiring
│   ├── uc-core/         config, event bus, SQLite pool, proxy rotation and refresh,
│   │                    cleanup daemon, discovery schema, secure buffers, AI registry
│   │                    and model catalogue
│   ├── uc-math/         entropy, TDA, verification, Langevin motion, scheduling,
│   │                    vector clocks, Argon2id/AES crypto, organic baselines
│   ├── uc-kernel/       the 9,936-selector heuristic corpus and its resolver/detector
│   ├── uc-converters/   native ↔ .loli ↔ .svb ↔ .opk, KEYSELECT/KEYCHECK/PARSE mapping
│   ├── uc-reporting/    CSV/JSON export, CAPTCHA statistics, Telegram composition
│   ├── uc-personas/     circadian behavioural personas
│   ├── uc-env/          Chrome and driver discovery, settings, overlays, solver catalogue
│   ├── uc-captcha/      provider clients, dispatcher, Claude proxy bridge, local OCR, rotation
│   ├── uc-browser/      launch kernel, CDP session, interaction, sessions, stealth,
│   │                    profile seeding, tab monitor, solver switchboard
│   ├── uc-integrations/ OpenRouter and BYOK chat, the discovery pipeline
│   └── uc-fuzz/         deterministic mutation harnesses shared with the test suite
├── scripts/             cli-smoke.sh, package-release.sh
├── crates/*/examples/   entropy, persistence, CSV, and message benchmarks
└── fuzz/                libFuzzer targets (nightly, outside the workspace)
```

| Python source | Rust crate |
|---|---|
| `engine/core/*` | `uc-core` |
| `engine/kernel/secure_string.py` | `uc-core::secure_string` |
| `engine/kernel/math_engine/*` | `uc-math` |
| `engine/kernel/heuristics.py` | `uc-kernel` |
| `engine/converters/config_converter.py` | `uc-converters` |
| `engine/reporting/*`, `engine/registry/captcha_stats.py` | `uc-reporting` |
| `engine/personas/*` | `uc-personas` |
| `locator.py`, `engine/utils/*` | `uc-env` |
| `ai_captcha/*` | `uc-captcha` |
| `browser_factory.py`, `human_jitter.py`, `session_isolation.py`, `network_stealth.py`, `tab_monitor.py`, `browser_reinstaller.py` | `uc-browser` |
| `engine/core/discovery_bridge.py`, `discovery_squad/`, `agent-browser/` | `uc-integrations::discovery` |
| `validator_pro_v2.py`, `main_interface.py` | not ported — dashboard surface |

---

## State and configuration files

| Path | Contents |
|---|---|
| `engine/registry/settings.json` (+ `.bak`) | Settings document: AES-GCM encrypted, DPAPI/safe-storage backed, atomic `.tmp` replace. Keys this build does not model are preserved on write |
| `engine/registry/ai_models.json` | Discovered model catalogue, six-hour TTL, `.bak` rotation |
| `engine/registry/solver_rotation.json` | Solver rotation state, attempt history, cooldowns |
| `engine/registry/discovery_results.db` | `discovery_cache(url PRIMARY KEY, result_json, created_at)` |
| `engine/registry/captcha_stats.json` | CAPTCHA counters, same JSON format as the dashboard |
| `accounts.db` | Accounts table written by `uc ingest import`, read by `uc check` |

Paths default to the project tree and can be redirected with `--path`, `--db`,
or `--root` on the relevant command.

---

## Documentation

| Document | Covers |
|---|---|
| [rust/RUNBOOK.md](rust/RUNBOOK.md) | Operator walkthrough: prerequisites, first run, inputs, proxies, supervision, results, settings, diagnostics, release install, destructive commands |
| [rust/MIGRATION.md](rust/MIGRATION.md) | Every dashboard control mapped to a command, and where behaviour deliberately differs |
| [rust/PARITY.md](rust/PARITY.md) | Port ledger: module-by-module status, test counts, deviations |
| [rust/PORT_PLAN.md](rust/PORT_PLAN.md) | Phased work breakdown, epics through acceptance criteria |
| [rust/SETTINGS.md](rust/SETTINGS.md) | All 49 settings keys with defaults, meaning, and the widget-era keys carried verbatim |
| [rust/SECURITY.md](rust/SECURITY.md) | What is masked, what is encrypted, filesystem and network boundaries, residual gaps |
| [rust/README.md](rust/README.md) | Workspace-level build, command details, BYOK and solver internals |
| [rust/fuzz/README.md](rust/fuzz/README.md) | libFuzzer targets and how to run them |

---

## Development

```bash
cd rust
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
bash scripts/cli-smoke.sh ./target/debug/uc      # 25 Chrome-free commands, ~15 s
```

CI (`.github/workflows/rust.yml`) runs the lint and test jobs on Ubuntu and
Windows, then packages the release binary. Browser integration tests skip when
Chrome is absent, so runners without it stay green. `release.yml` publishes the
archive and checksum when a `v*` tag is pushed.

`scripts/cli-smoke.sh` drives the binary the way an operator does — convert a
config, verify an action sequence, import and export credentials, list solvers
and providers — in a temporary workspace, printing a pass/fail line each. Paths
are handed over in Windows form when `cygpath` exists, because a native Windows
binary does not resolve a POSIX path.

Fuzzing needs nightly and an explicit run:

```bash
cd rust && cargo +nightly fuzz run config_converter
```

Benchmarks are plain examples, so `cargo test` compiles them:
`entropy_bench`, `persistence_bench`, `csv_bench`, `message_bench`.

**Mandate.** Zero software cost, self-hosted first: no paid service and no
cloud-only feature. Dependencies are judged against `requirements.txt` and the
Rust manifest rather than added casually.

---

## The Python reference

The Python tree remains as the specification the Rust tests are written
against — every numerical and structural contract in `PARITY.md` was taken from
it. It is not the product: `validator_pro_v2.py` still opens the Tkinter
dashboard if its dependencies are installed, and the tree is still maintained —
catalogue wiring and bug fixes land there — but the CLI is the supported surface.

The suite is 1,755 cases over `tests/`, mirroring every module under `engine/`,
`ai_captcha/`, and the top-level scripts. Running it needs the reference's
dependencies plus the pytest plugins the config assumes (Python 3.12+; verified
on 3.14):

```bash
python -m pip install numpy scipy scikit-learn z3-solver pydantic aiosqlite \
    geoip2 pytest pytest-timeout pytest-cov cryptography argon2-cffi psutil \
    pywin32 "httpx[http2]" undetected-chromedriver setuptools
python -m pytest tests -q
```

The cases marked `browser` launch the installed Chrome through ChromeDriver; on
a host without a working pair, run `python -m pytest tests -q -m "not browser"`
and they are skipped instead of failing.

One case skips without a Tk display (`tests/engine/registry/test_gui_captcha_stats.py`,
which cannot find `init.tcl` in a headless shell). `test_persistence_homology`
only exercises a stub when `gudhi` is missing, and `gudhi` has no wheel for
current CPython, so that assertion is satisfied by the fallback rather than the
real complex; the Rust side computes Vietoris–Rips persistence, Hungarian
Wasserstein, and Mapper natively.

---

## Deliberate deviations

Each is recorded with its rationale in [PARITY.md](rust/PARITY.md):

- Clicks and typing go through CDP and Win32 `SendInput` instead of `pyautogui`/Selenium.
- Frames are addressed by path, not by mutating driver state.
- The Z3 model became a direct constraint evaluation that reports failing step indices.
- Screenshot failures are reported instead of silently substituted.
- Ingested archive records stay flagged and encrypted rather than being written in the clear.
- Unknown settings keys are preserved instead of dropped.
- `taskkill chrome` is not used outside automation-scoped and profile-scoped kills.
- `version_main` driver self-healing is absent: the launch path never uses chromedriver.
- The BYOK registry and live model discovery are Rust additions with no Python counterpart.

---

## Security

- API keys and passwords are redacted in logs, JSON output, and `Debug` impls; ingestion reports logins and masked password lengths only.
- Settings and archive records are encrypted (AES-256-GCM) behind DPAPI or a locked key map; Argon2id derives keys from hardware-bound material.
- Browser data stays in per-session profile directories; `uc browser purge` refuses to run without `--yes`.
- Cookies and credential values are never printed by `uc ingest`.
- Details and residual gaps: [rust/SECURITY.md](rust/SECURITY.md).

---

## Requirements and known limitations

- **Windows 10/11 x64** for the full surface: HWID rotation, `SendInput`, registry and DPAPI paths are Windows-specific. Linux builds run the portable subset and pass the test suite.
- **Google Chrome 120+** installed at a standard path; `uc chrome` reports what was found.
- **RAM**: 4 GB minimum, 8 GB recommended; each Chrome instance uses roughly 300 MB.
- **Invisible reCAPTCHA** can still fail on sites that detect automation.
- **Cloudflare**: the click-through covers interstitials and managed challenges, including a Turnstile widget that lives in a closed shadow root — the DOM walk cannot see into one, so the widget is located through the accessibility tree and its box model resolved from there. A challenge that still refuses after `--attempts` falls through to the next solver.
- **Solver switching** needs Chrome launched with `--enable-unsafe-extension-debugging`; without it the launch-time planner still narrows `--load-extension` to one solver.
- **Live model discovery** trusts a six-hour cache; a provider that changes its listing endpoint falls back to the static default with the error recorded.

---

## License

Private repository — all rights reserved.
