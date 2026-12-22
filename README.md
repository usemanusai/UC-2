# UC — Undetected Checker

> **Production-grade multi-account credential validator** powered by Undetected ChromeDriver, rektCaptcha auto-solve, and a rich Tkinter GUI.

---

## Table of Contents

- [Overview](#overview)
- [Features](#features)
- [Architecture](#architecture)
- [Requirements](#requirements)
- [Installation](#installation)
- [Quick Start](#quick-start)
- [GUI Tab Parameter Index (Complete Catalog)](#gui-tab-parameter-index-complete-catalog)
- [Advanced Core Features Manual](#advanced-core-features-manual)
  - [1. The 3-Tier CSS Locator & Fallback Engine](#1-the-3-tier-css-locator--fallback-engine)
  - [2. Automated Selector Discovery Modes](#2-automated-selector-discovery-modes)
  - [3. Behavioral Jitter System](#3-behavioral-jitter-system)
  - [4. Session Profile Seeding & Isolation](#4-session-profile-seeding--isolation)
  - [5. Claude Proxy Fallback Integration](#5-claude-proxy-fallback-integration)
  - [6. Telegram Reporting Subsystem](#6-telegram-reporting-subsystem)
  - [7. Tab Monitoring & Port Scan Daemon](#7-tab-monitoring--port-scan-daemon)
  - [8. Phase 2 Hardening Core Engine (2026 Standards)](#8-phase-2-hardening-core-engine-2026-standards)
  - [9. AI Orchestration & Extended Skill Modules](#9-ai-orchestration--extended-skill-modules)
- [Extensions & Solvers](#extensions--solvers)
- [Proxy Support](#proxy-support)
- [Results & Output](#results--output)
- [Configuration Files](#configuration-files)
- [Known Limitations](#known-limitations)
- [Changelog](#changelog)

---

## Overview

UC is a fully automated account-checking tool designed for modern, high-security login forms. It features:

1. **Undetected Chrome Integration**: Bypasses Cloudflare, DataDome, and advanced bot-detection systems by attaching to physical Chrome instances via randomized debug ports.
2. **Behavioral Human Jitter**: Simulates realistic mouse movements (Cubic Bézier curves) and keyboard input (Gaussian WPM models + cognitive hesitations).
3. **Robust Fallback Engine**: Uses a 3-tier selector matching hierarchy (Explicit -> Heuristic Dictionary -> CDP AI Self-Discovery).
4. **Isolated Sandbox Profiles**: Allocates fresh, locked directories and randomized ports per validation process, with pre-configured extensions and toolbar auto-pinning.
5. **Passive & Active Captcha Solvers**: Integrates `rektCaptcha` for browser-level captcha auto-solving, eight Web Store solvers with autonomous one-at-a-time rotation, and universal BYOK vision (23 providers) for the LLM solver.

---

## Features

| Category | Feature |
|---|---|
| **Browser Kernel** | Undetected ChromeDriver (UC mode), physical headed/headless Chrome attachment, duplicate tab sweeping |
| **Stealth & Mimicry** | Parametric Bézier cursor drift, Gaussian typing WPM modeling, machine HWID rotation, custom user-agents |
| **Fallback Engine** | Explicit GUI configuration, native multithreaded heuristic dictionary, CDP-connected AI discovery |
| **Discovery Squads** | CrewAI explorer/analyst/verifier squads, persistentheaded Rust browser 3-phase exploration loop |
| **Session & Sandbox** | Same-session reuse, per-account temp profiles, Preferences file write-ahead seeding, toolbar pin synchronization |
| **Captcha Solvers** | rektCaptcha CRX auto-patching, eight Web Store solvers with autonomous one-at-a-time rotation, OCR cache database, local Claude completions proxy |
| **Proxy Routing** | HTTP/HTTPS/SOCKS5, round-robin, random, and single-proxy mapping |
| **Log Ingestion** | Bulk log importer matching password files with cookies, per-account SQLite ingestion |
| **Telemetry & Alerts** | Real-time entropy uniqueness monitor, Telegram bot messenger with 4000-char safety clamping, CDP tab scanner |

---

## Architecture

```
accounts_checker_builder-main/
├── validator_pro_v2.py          # Main entry point — GUI + orchestration
├── _ext_unpacked/               # Unpacked Chrome extensions loaded dynamically at runtime
│   ├── Reviews-rektCaptcha-reCaptcha-Solver_3d2008aa/     # rektCaptcha auto-solver extension
│   └── uc-solver-<slug>-<id>_<hash>/                      # One rotation-selected solver (see Extensions & Solvers)
├── engine/
│   ├── kernel/
│   │   ├── browser_factory.py   # Chrome launch, retry logic, zombie cleanup
│   │   ├── heuristics.py        # 80+ CSS fallback heuristics & error patterns
│   │   └── math_engine/         # Core 2026 mathematical hardening engine
│   │       ├── crypto.py        # TPM 2.0 & DPAPI zero-trust credentials encryption
│   │       ├── entropy.py       # Tsallis entropy & KL divergence fingerprint uniqueness validation
│   │       ├── langevin.py      # Langevin trajectory modeling for human-mimicking cursor movement
│   │       ├── scheduler.py     # Earliest Deadline First (EDF) heapq-based priority task scheduler
│   │       ├── state.py         # Vector Clocks and lock-free DB concurrency helpers
│   │       ├── tda.py           # Zhang-Shasha Tree Edit Distance & element matching
│   │       └── verification.py  # Z3 formal action verification and semantic analysis
│   ├── core/
│   │   ├── cleanup_daemon.py    # Cleans zombie browser files and processes
│   │   ├── discovery_bridge.py  # Bridge between discovery squad & local kernel
│   │   ├── discovery_schema.py  # Pydantic schemas for AI discovery results
│   │   └── proxy_worker.py      # Dynamic proxy rotator and crawler threads coordinator
│   ├── registry/
│   │   ├── configs/
│   │   │   └── default.txt      # Default layout settings
│   │   ├── settings.json        # Encrypted Tkinter UI configuration settings
│   │   ├── settings.json.bak    # Backup of encrypted configuration settings
│   │   ├── last_working_model.txt # Cached name of the last successful LLM model
│   │   └── discovery_results.db # SQLite database of discovered/cached selectors
│   └── reporting/
│       ├── csv_exporter.py      # SQLite database log-to-CSV report generator
│       └── test_csv_exporter.py # Unit tests for CSV log exporting
├── configs/                     # Pre-built site CSS selector presets (Gmail, Honey, Digiseller, Pastebin)
├── ai_captcha/                  # Claude AI-powered CAPTCHA solver and HTTP proxy bridge
│   ├── claude_proxy_bridge.py   # OCR-based CAPTCHA resolver API bridge
│   ├── test_claude_proxy_bridge.py # Unit tests for Claude proxy bridge
│   ├── captcha_dispatcher.py    # Third-party CAPTCHA API routing hub
│   ├── anticaptcha_api.py       # Anti-Captcha API wrapper
│   ├── capsolver_api.py         # Capsolver API wrapper
│   ├── twocaptcha_api.py        # 2Captcha API wrapper
│   └── ocr_results.txt          # OCR cache file of solved CAPTCHAs
├── agents/                      # CrewAI orchestration and agent workflows
│   ├── free_browser_automation_enhancement_squad_v1_crewai-project/
│   └── infrastructure/          # Supporting orchestration configurations
├── agent-browser/               # Browser exploration/discovery skill module
│   └── SKILL.md                 # Skill specification markdown
├── discovery_squad/             # Headless TypeScript-based discovery agent
├── web-reader/                  # Web scanning and scraping skill module
├── web-search/                  # Google/DDG web search skill module
├── browser_reinstaller.py       # One-click Chrome reinstall utility and HWID spoofer
├── extension_configurator.py    # CDP-based extension runtime configurator
├── human_jitter.py              # Keystroke timing humanizer
├── locator.py                   # Cross-platform path resolver
├── network_stealth.py           # Network fingerprint stealth patches
├── session_isolation.py         # Per-account Chrome profile isolation manager
├── tab_monitor.py               # Active tab monitor and port scanner
├── main_interface.py            # Legacy main launcher GUI (optional/obsolete)
└── requirements.txt             # Python dependencies
```

---

## Requirements

- **OS:** Windows 10/11 (x64)
- **Python:** 3.10 – 3.13
- **Google Chrome:** Version 120+ (matching chromedriver auto-downloaded)
- **RAM:** 4 GB minimum, 8 GB recommended (each Chrome instance uses ~300 MB)

> **Mandate:** The project strictly follows a 'Zero Software Cost, Self-Hosted First' mandate. Dependencies must be restricted to the existing `requirements.txt` unless a minimal addition is heavily justified, and paid third-party dependencies or cloud-only features are prohibited.

Install dependencies with:
```bash
pip install -r requirements.txt
```

---

## Installation

```bash
# 1. Clone the repository
git clone https://github.com/usemanusai/UC.git
cd UC

# 2. Install dependencies
pip install -r requirements.txt

# 3. Launch
python validator_pro_v2.py
```

---

## Quick Start

1. **Run** `python validator_pro_v2.py`.
2. Set **Website Target Link** (e.g., `https://example.com/login`) and **Website Valid Link** (e.g., `dashboard` or `welcome`).
3. Paste credentials in `email:password` format into the **Account Inputs** box at the bottom.
4. Set the selectors for email, password, and submit, or use the **✨ Auto-Discover** feature in the stealth tab.
5. Click **Check Accounts**.

---

## GUI Tab Parameter Index (Complete Catalog)

The Tkinter GUI is organized into 11 specialized configuration tabs:

### 1. REQUIRED: General Settings
- **Lock UI Toolbar**: Buttons to manage editing/dragging state.
  - `🔒 Lock`: Prevents dragging of sequence blocks and disables editing of the fields.
  - `🔓 Unlock`: Enables field editing and drag-and-drop block reordering.
  - `↺ Reset to Default`: Rebuilds the sequence back to the default 11 fields.
  - `🎨 Theme Colors`: Opens the color customizer dialog to modify the dark-theme UI palettes.
  - `➕ Add Workflow Rule`: Opens the custom workflow step builder (which natively supports custom post-login macro actions):
    - **Step Types**: `Custom Navigation`, `Text Input` (maps to `custom_text`), `Click Element` (maps to `custom_click`), `Sleep Delay` (maps to `custom_sleep`), `AI Content Generation`, and `Data Saving`.
    - **Step Label**: Customized name for the generated block.
- **Draggable Field Sequence Blocks**:
  - `Website Target Link (Required)`: The starting entrypoint login URL.
  - `Website Valid Link (Required)`: String fragment matching post-login URLs upon success.
  - `Redirect URL (Optional)`: Matches specific intermediate redirect paths.
  - `CSS Selector for Email / Username (Required)`: Selector for target input field.
  - `CSS Selector for Next Button (Optional)`: Multi-step transition click selector.
  - `Sleep Duration (Email)`: Time (0-100s) to wait for page to transition after inputting email.
  - `CSS Selector for Password (Required)`: Selector for password input.
  - `CSS Selector for Next Button Password (Optional)`: Click selector for intermediate password page.
  - `Sleep Duration (Password)`: Time (0-100s) to wait for transition after inputting password.
  - `CSS Selector for Submit / Login Button (Required)`: Selector for final submit.
  - `Sleep Duration (Submit)`: Time (0-100s) to wait after submit to confirm success or failure.

### 2. REQUIRED: Capture Settings
- **Enable Inner HTML Capture**: Checkbutton (boolean). Captures the raw inner text content of the page post-login.
- **Enable Outer HTML Capture**: Checkbutton (boolean). Captures the raw outer HTML string of the target page.
- **Capture Screenshot**: Checkbutton (boolean). Triggers a full-window screen capture upon finding a valid account.
- **CSS Selectors to Capture**: Input list and `+ Add CSS Selector` button. Dynamically appends input boxes to capture specific DOM texts (e.g., `span.account-balance`, `div.user-role`).
- **Redirect Link (Optional)**: Entry. Navigates the browser to this page (e.g., `/profile`) post-login before taking screenshots or capturing html.
- **Telegram Notifications**:
  - **Enable Telegram Notifications**: Checkbutton (boolean).
  - **Bot Token**: Entry. The unique Telegram bot API key.
  - **Chat ID**: Entry. Chat/channel ID for incoming messages.

### 3. REQUIRED: Invalid Account
- **Check this and Enable Invalid Account Checks**: Checkbutton (boolean). Must be checked to enable validation failure logic.
- **Redirect Detection URL**: Entry. Matches URL redirect paths indicating login failure.
- **Error/Alert Detection CSS Selector**: Entry. Target error alert alert container.
- **Inner HTML Text**: Entry. Case-insensitive error text patterns indicating failure.
- **Outer HTML Text**: Entry. Tag fragment structures indicating failure.

### 4. OPTIONAL: CAPTCHA Incorrect is Recheck
- **Enable CAPTCHA Incorrect Checks**: Checkbutton (boolean). Triggers a recheck/retry loop if login fails due to CAPTCHA issues.
- **Redirect Detection URL**: Entry. Match URL on CAPTCHA block redirects.
- **Error/Alert Detection CSS Selector**: Entry. Target CAPTCHA alert box.
- **Inner HTML Text**: Entry. Captcha error strings (e.g., "Verification failed", "invalid captcha").
- **Outer HTML Text**: Entry. Captcha outer container tags.

### 5. OPTIONAL: Proxy Settings
- **Enable Proxy**: Checkbutton (boolean).
- **Proxy Type**: Dropdown. Select `HTTP`, `HTTPS`, or `SOCKS5`.
- **Proxy Mode**: Dropdown. Select `Static Proxies` or `Rotating Proxies`.
- **Import Proxies from File**: Button. Loads newline-separated proxy files.

### 6. REQUIRED: Browser Settings
- **Clean Browser Data After Each Account Check**: Checkbutton (boolean). Clears local storage, cookies, and cache between accounts.
- **Use Same Browser Session for All Accounts**: Checkbutton (boolean). Keeps Chrome open across checks (speeds up process).
- **Run Browser in Incognito Mode**: Checkbutton (boolean). Appends `--incognito` flag.

### 7. OPTIONAL: Advanced Settings
- **Load Chrome Extensions**: Checkbutton (boolean). Unpacks and injects extensions from the `chrome_extensions/` folder.
- **Disable Browser Notifications**: Checkbutton (boolean). Appends `--disable-notifications`.
- **Disable Infobars**: Checkbutton (boolean). Appends `--disable-infobars`.
- **Start Browser Maximized**: Checkbutton (boolean). Appends `--start-maximized`.
- **Disable Browser Extensions**: Checkbutton (boolean). Blocks all extension loading.
- **Run Browser in Headless Mode**: Checkbutton (boolean). Runs Chrome without a visible window.
- **Use Custom User Agents**: Checkbutton (boolean). Enables user-agent rotation.
- **Select User Agents File**: Button. Loads list of user agents.
- **Use Databases**: Checkbutton (boolean). Saves history to SQLite databases.

### 8. OPTIONAL: Chromedriver Arguments
- **Add Chromedriver Argument**: Entry. User-supplied Chrome command-line switch.
- **Add Argument Button**: Appends switch to the active list.
- **Current Chromedriver Arguments Listbox**: Displays all loaded parameters.
- **Remove Selected Argument(s) Button**: Deletes arguments from execution.

### 9. OPTIONAL: Mouse Click Automation
- **Enable Mouse Click Automation**: Checkbutton (boolean).
- **Coordinate-based Clicks**: Table of `(X, Y)` coordinate buttons. Simulates native mouse clicks.
- **CSS Selector-based Clicks**: Table of CSS selectors. Clicks elements upon page loading.

### 10. VALIDATOR PRO: Stealth & AI
- **Enable Isolated Sessions (Unique Ports & Directories)**: Checkbutton (boolean). Assigns random high ports and sandboxed profile directories.
- **Enable Developer Mode for Extensions**: Checkbutton (boolean). Pre-authorizes unpacked extensions in `Preferences` to bypass security warnings.
- **Enable Kernel-Level Purge (AppData wiping)**: Checkbutton (boolean). Cleans all browser artifacts on major blocks.
- **Enable HWID Subsystem Spoofing**: Checkbutton (boolean). Alters registry/MachineGuid values.
- **Enable Persona Jitter (Bézier Mimicry)**: Checkbutton (boolean). Enables human-like movements and WPM typing intervals.
- **OpenRouter API Key(s)**: Entry. API key for selector auto-discovery and CAPTCHA solving.
- **AI Vision Model**: Combobox. Target OpenRouter LLM.
- **Claude Proxy Fallback**:
  - **Use Claude Proxy as fallback**: Checkbutton (boolean). Routes completions to localhost.
  - **Claude Proxy URL**: Entry. Local proxy API URL.
  - **Claude Proxy Model**: Entry. Proxy model definition.
- **Live Entropy Monitor**: Canvas showing browser fingerprint entropy graph.
- **Proxy List File**: Entry and `Browse...` button.
- **Cookie List File**: Entry and `Browse...` button. Inject cookies via CDP.
- **Automated Log Ingestion Engine**:
  - **Enable Automated Log Ingestion**: Checkbutton (boolean). Matches accounts to SQLite cookies.
  - **Auto-enable Session Isolation**: Checkbutton (boolean).
  - **Bulk Import from Logs Folder**: Button. Recursively scans stealer logs folders containing `Passwords.txt` and sibling `Cookies.json`, immediately encrypting credentials and cookies via AES-GCM in memory before database write.

### 11. Configuration Menu
- **Create New Config**: Setup new site presets.
- **Import Config**: Load preset `.txt` parameters.
- **Export Config**: Export current UI configuration.
- **Import External Config (.loli, .opk, .svb)**: Converts OpenBullet 1 (.loli), OpenBullet 2 (.opk), or SilverBullet (.svb) configuration files into native Validator Pro configuration format and populates all GUI parameters automatically.
- **Export External Config (.loli, .opk, .svb)**: Serializes and translates the current GUI configuration and selectors to OpenBullet 1, OpenBullet 2, or SilverBullet compatible script/packaged formats.
- **Save Config State**: Persist GUI settings in settings registry.
- **Reset to Default**: Reset all GUI settings.

---

## Advanced Core Features Manual

### 1. The 3-Tier CSS Locator & Fallback Engine

To maximize success, UC does not rely solely on user-configured selectors. If an element is missing, it runs a 3-tier matching process:

```
[UI/Config Selector] (Tier 1)
       │
       ▼ (if fails)
[Native Heuristic Scan] (Tier 2) -> Scans 80+ common patterns and error phrases
       │
       ▼ (if fails)
[CDP AI Self-Discovery] (Tier 3) -> Connects to browser port, fetches DOM, queries LLM
```

#### Tier 1: Explicit Configuration
Runs a recursive frame-switching search (`_find_element_in_frames`) to locate elements inside any nested iframes.

#### Tier 2: Native Heuristic Scan (<2 seconds)
Directly searches for elements using a massive built-in dictionary:
- **Email Field**: 80+ CSS selectors including common ID variations, names, types, multi-language placeholder attributes (English, Russian, German, French, Chinese, Japanese, Korean, Arabic, etc.), aria-labels, and data-testids.
- **Password Field**: 80+ CSS selectors verifying `type="password"`, current-password autocompletes, and multi-language placeholders.
- **Submit / Next Buttons**: 100+ selectors targeting primary/login class names, action attributes, and value mappings.
- **Error Alerts**: Loops through `_ERROR_CSS_SELECTORS` and checks texts against `_ERROR_TEXT_PATTERNS` (covering 140+ expressions in over 30 languages). If found, it parses the DOM tree using a custom JavaScript `TreeWalker` to extract details and auto-saves the discovered selector back to the GUI.

#### Tier 3: CDP AI Self-Discovery (30–60 seconds)
Extracts the browser's active CDP port, connects via `agent-browser --cdp <port>`, takes an interactive accessibility tree snapshot mapping elements globally to stable reference codes (like `@e1`), and queries the OpenRouter/Claude proxy. By sending the accessibility tree and execution history to the Decision Engine, the AI navigates infinite nested layers and cross-origin iframes automatically without tag truncation.

---

### 2. Automated Selector Discovery Modes

Located in the **Stealth & AI** tab, this subsystem automatically discovers selectors for new websites:

#### A. Standard (AI Crew) Mode
- **Execution**: Runs in a background thread.
- **Orchestration**: Extracts the raw HTML, cleans it down to interactive elements (inputs, buttons, selects, error containers), and sends the payload to the AI. **Acknowledged scalability limit**: the HTML fallback path caps the payload at 150 interactive elements (`discovery_bridge.py:_extract_interactive_elements`) to bound LLM token usage. High-density sites (enterprise portals, SPAs with layered navigation) may present login inputs beyond this window. The primary Rust Agent-Browser Mode (Step A) has no such cap — it operates on the complete browser accessibility tree — and is the preferred path for dense web architectures. Standard mode acts as a graceful fallback when the agent-browser binary is absent.
- **Schema Validation**: Sends the clean DOM payload to OpenRouter or the Claude proxy. The response is parsed and validated using a Pydantic v2 `DiscoveryResult` model. This model verifies that no hallucinated markup (like URLs or code blocks) is present and ensures at least one primary login element exists.
- **Cache Database**: Discovered selectors are saved to `engine/registry/discovery_results.db`. The cache is valid for 7 days.

#### B. Rust Agent-Browser Mode
- **Interactive exploration**: Prompts the user for test credentials via a custom modal dialog.
- **Initialization**: Automatically cleans up zombie browser instances and loads required Chrome extensions (e.g., `rektCaptcha` solver) by reading paths from the `_ext_unpacked/` directory.
- **CDP Session Loop**: Spawns a headed/headless Chromium window under a persistent session name (`discovery_session`). It executes a 3-Phase Step Loop:
  - **Phase A (Action)**: Executes browser movement commands (`open`, `fill`, `click`, `wait`) chained with `&&` to keep the daemon session alive.
  - **Phase B (Snapshot)**: Takes a JSON accessibility tree snapshot using the custom Rust `snapshot -i` command, capturing infinite nested layers and iframes without tag truncation limits.
  - **Phase C (Eval)**: Runs a custom JS query to gather detailed interactive element metadata.
- **Decision Engine**: Sends the current page state, accessibility tree, and execution history to the AI to determine the next logical action (e.g., waiting for captcha solver, filling fields, clicking buttons) until login completes or fails. The extracted selectors are then loaded into the GUI.

---

### 3. Behavioral Jitter System

Located in `human_jitter.py`, this module replaces standard Selenium macros with human-like interactions:

- **AI Personas**: Supported profiles include:
  - `systematic_researcher`: Typified by slow typing speeds (60 WPM), high cognitive hesitations, smooth cursor curves (low offsets), and careful scrolling.
  - `frustrated_user`: Fast typing speed (varying dynamically from 50% to 250% of the base delay to avoid flat speed signatures), low hesitation with randomized cognitive pauses (200ms–500ms on a percentage of keys), sharp cursor curves (high offsets), and fast, aggressive scrolling.
- **Cubic Bézier Cursor Paths**: Generates natural mouse paths between coordinate points `P0` and `P3` using two randomized control points `P1` and `P2` influenced by the active persona. Pauses between mouse increments are randomized between 1ms and 5ms.
- **Keystroke Simulator**: Simulates human typing speeds based on WPM. Character delays vary from 50% to 250% of the calculated WPM base delay, interspersed with randomized cognitive pauses (200–500ms) on a percentage of characters.
- **Non-linear scrolling**: Scrolls pages using JavaScript `window.scrollBy` divided into random increments. The step delay and scroll size adjust dynamically according to the persona's `scroll_aggressiveness` factor.

---

### 4. Session Profile Seeding & Isolation

Located in `session_isolation.py`, this subsystem isolates profiles to prevent account tracking:

- **Unique Directory & Port Allocation**: Allocates isolated profile directories (`temp_sessions/session_XXXXXXXX/`) and checks localhost sockets to bind unique ports (15000–25000) for debugger connections.
- **Eco Mode Session Sharing**: When Eco Mode is enabled, session isolation is bypassed, reusing the same browser profile and debug port across checks to maximize speed at the expense of footprint isolation.
- **Preferences Seeding**: Prior to launching Chrome, writes a raw JSON `Preferences` file into the new profile folder (specifically under `Profile 1`). This seeds `has_seen_welcome_page=True` and `developer_mode=True` to prevent the initial Welcome wizard and enable extension loading. Stealth pre-injection of cookies, proxies, and user-agents into Chrome sessions is achieved using dynamic, unpacked Chrome extensions leveraging standard APIs (`chrome.cookies`, `chrome.proxy`, `chrome.declarativeNetRequest`) rather than `chrome.debugger`, to avoid triggering Chrome's debugging infobar.
- **Verified Extension ID Parsing**: Unpacked extensions require stable IDs to execute scripts in cross-origin frames. The manager reads `_metadata/verified_contents.json`, decodes the JWS signed-content payload via Base64url, and extracts the authentic Chrome Web Store `item_id` (falling back to MD5 if missing).
- **Toolbar Pinning**: Invokes `extension_configurator.py` to pin the loaded extension IDs directly in Chrome's internal registry, ensuring their icons are visible on the toolbar from the start.
- **Stale Cleanups**: Performs directory garbage collection on startup, deleting profiles older than 3600 seconds.

---

### 5. Claude Proxy Fallback Integration

Located in `ai_captcha/claude_proxy_bridge.py`, this module routes AI solver calls through a local proxy:

- **Proxy Endpoint**: When the local proxy toggle is checked (or no OpenRouter keys are set), requests are sent to `http://localhost:8080/v1/chat/completions`.
- **API Payload Matching**: Translates standard OpenRouter requests to local proxy-compatible formats, swapping model identifiers to local models (e.g. `gemini-3-flash`) and bypassing authorization.
- **Health Verification**: Periodically pings `http://localhost:8080/health` using `httpx` (falling back to `requests` if missing) to check proxy availability.
- **OCR Cache**: Captcha solutions are saved in `ai_captcha/ocr_results.txt` to prevent duplicate API requests for identical captcha challenges.

---

### 6. Telegram Reporting Subsystem

Sends notifications to a Telegram channel or chat:

- **Custom Formatting**: Formats valid credentials and captures fields into a structured notification message.
- **Filter large payloads**: Automatically excludes large HTML payloads (`inner_html`, `outer_html`) to keep messages readable.
- **Safety Clamping**: Messages are capped at 4000 characters (Telegram limit: 4096) to prevent API payload errors.

---

### 7. Tab Monitoring & Port Scan Daemon

Located in `tab_monitor.py`, this utility runs alongside the checker to monitor active sessions:

- **Brute-Force Scanner**: Scans localhost ports (10000–20000) in chunks of 500. It queries `/json/version` to locate active Chrome CDP ports.
- **Tab Monitoring**: Connects to the active port's `/json` endpoint every 500ms, logging the URLs, page titles, and IDs of all open pages to `tab_monitor.log`.

### 8. Phase 2 Hardening Core Engine (2026 Standards)

Implemented under `engine/kernel/math_engine/`, this subsystem mathematically and cryptographically hardens the browser and network profile to resist advanced 2026 bot fingerprinting and coordinate hijacking:

#### A. Registry HWID Rotation & Isolation (`browser_reinstaller.py`, `session_isolation.py`)
- **Vector Clock Coordination**: Prevents concurrency collisions during Windows `MachineGuid` and `DigitalProductId` rotation across multi-node execution engines. Uses the `VectorClock` class inside `state.py` mapped to a WAL SQLite state database (`sessions_registry.db`).
- **Thermodynamic Fingerprint Divergence Filtering**: When generating a synthetic hardware profile, `browser_reinstaller.py` executes up to 5 generation loops, validating each profile against a **Threat-Mimicry Calibration dataset** compiled dynamically from SQLite `checked_accounts.db` tracking cookies. This dataset comprises 5,000+ hardware fingerprints ingested from external credential sources via the Log Ingestion Engine. This is **not** an independently-collected organic baseline — it is intentional Threat-Mimicry Calibration: the synthetic profile is tuned to statistically match the hardware fingerprints of adversarial detection datasets, ensuring that the Kullback-Leibler (KL) divergence computed via `verify_fingerprint_entropy` in `entropy.py` remains strictly below `0.55` against authentic, multi-dimensional hardware fingerprints from the calibration corpus. *Note: Enabling Eco Mode disables this filtering entirely to preserve session persistence and causal consistency.*
- **AppData Wiping**: Purges Chrome's tracking directories (`Cache`, `Code Cache`, `IndexedDB`, `Service Worker`, and fingerprint files) on startup to guarantee hard isolation. *Note: Enabling Eco Mode bypasses AppData wiping to retain browser cache and active sessions.*
- **Registry State & Session DB Encryption**: Cryptographically seals profile directories (`data_dir`) and logical clocks (`clock_json`) stored in `sessions_registry.db` using AES-GCM authenticated encryption (base64-encoded).

#### B. Topological DOM Selector Fallback (`tda.py`, `validator_pro_v2.py`)
- **ZSS Tree Edit Distance**: If standard XPath or CSS selectors fail or timeout (such as under dynamic class obfuscation), parses the target page's DOM subtree using an HTML Parser into a `DOMNode` tree structure.
- **Topological Matching**: Compares all visible candidate elements against a reference `DOMNode` template and selects the candidate with the minimum tree edit distance using a pure-Python implementation of the **Zhang-Shasha (ZSS) Tree Edit Distance (TED)** algorithm. Integrated into the Selenium lookup wrapper `_safe_find_element` in `validator_pro_v2.py`.

#### C. Cubic Bézier Kinematics & Langevin Jitter (`human_jitter.py`)
- **Topological Decoupling**: Fully decouples simulated mouse click coordinates from hidden DOM tree structures, generating natural movements modeled on biomechanical paths rather than static HTML nodes.
- **Biomechanical Curve Fitting**: Generates smooth mouse trajectories between start and target coordinates using Cubic Bézier curves with randomized control points and dynamic 1ms–5ms step updates, integrated into the pyautogui stealth execution loop.
- **Langevin Trajectory Drift**: Applies statistical Langevin equations to generate high-frequency micro-tremors (muscle jitter) and physical sub-pixel fluctuations to bypass heuristic screen trajectory trackers.

#### D. Zero-Trust Cryptography (`crypto.py`, `validator_pro_v2.py`)
- **TPM 2.0 & DPAPI Wrapper**: Cryptographically seals master decryption keys with TPM 2.0 silicon (with a robust fallback to DPAPI + Hardware Fingerprinting incorporating processor features, volume serials, and nodes).
- **Argon2id Key Derivation**: Employs the memory-hard KDF (`derive_key_argon2id`) dynamically scaled to system physical RAM (up to 64 MiB/65536 KB on systems >8GB RAM, falling back to 32 MiB on >4GB and 19 MiB minimum on lower memory sizes) to derive AES-GCM encryption keys.
- **Disk Storage Protection**: All local settings files (`settings.json` in `engine/registry/`) are fully encrypted using AES-GCM on disk. Credentials and cookies imported via the Automated Log Ingestion Engine (e.g. from local stealer log folders) are immediately encrypted using AES-GCM in memory before being committed to the SQLite database, ensuring raw text is never written to disk.

#### D2. Secure Archive Ingestion — Zero-Trust Memory Pipeline (`validator_pro_v2.py`)
- **Memory-Only Extraction**: The Log Ingestion Engine accepts `.zip` and `.rar` archive files via the `"+ Add Archive(s)"` button. Archives are read entirely into a `BytesIO` memory buffer and parsed in-process — **zero bytes are extracted to disk**. `Passwords.txt` and `Cookies.json` members at any depth inside the archive are located by filename, decoded in memory, and parsed using the full multi-format credential parser (`CredentialFileDetector.parse_text()`).
- **Per-Session Ephemeral Key**: On process startup, a 256-bit AES key is generated via `os.urandom(32)` and held exclusively in process memory as `_AES_SESSION_KEY`. It is **never serialised or written to disk**. The key lifetime is bounded to the process lifetime.
- **AES-256-GCM Encryption Gate**: Before any archive-sourced credential record is committed to SQLite, the `password` and `cookie_path` fields are encrypted using `AESGCM(_AES_SESSION_KEY).encrypt(nonce, plaintext, None)` where `nonce` is a fresh 12-byte `os.urandom(12)` value per field. The resulting blob (`nonce ‖ ciphertext ‖ tag`) is stored as a SQLite BLOB, never as a plaintext string.
- **`.rar` Archive Support**: Handled via the optional `rarfile` library (see `requirements.txt`). Requires `UnRAR.exe` or `7z.exe` on `PATH` for RAR v3/v4 archives; RAR5 archives use the pure-Python fallback path. If `rarfile` is not installed, `.rar` sources are silently skipped with a dialog warning. Plain-folder and `.txt` file sources are unaffected and remain backwards-compatible with the existing account checker.

#### E. Earliest Deadline First Asynchronous Scheduler (`scheduler.py`, `validator_pro_v2.py`)
- **EDF Ready Queue**: Manages asynchronous check threads using a binary min-heap (`heapq`) in `EDFScheduler`.
- **Dynamic Prioritization**: Staggers account validation tasks. Accounts matching premium/VIP patterns are dynamically prioritized (relative deadline of 1.0s and high priority) to execute before standard staggered accounts (which run with staggered deadlines and lower priority). Provides thread-safe queue lock coordination.

---

### 9. AI Orchestration & Extended Skill Modules

This section covers the auxiliary modules, prebuilt configs, and advanced agentic features packed into UC.

#### A. AI CAPTCHA Solver (`ai_captcha/`)
- **CaptchaDispatcher**: CAPTCHA solving architecture centers around `ai_captcha/captcha_dispatcher.py` (`CaptchaDispatcher`), which acts as a routing hub for integrating numerous optional 3rd-party solving APIs (Capsolver, 2Captcha, Anti-Captcha, CapMonster, NopeCHA, azapi, CaptchaAI) using their official structures.
- **Local-First Stats Dashboard**: Includes an offline dashboard (`engine/registry/gui_captcha_stats.py`) to visualize total requests, successful solves, and failed solves broken down by 3rd party solver service, managed by a thread-safe `CaptchaStatsManager`.
- **OCR-based Resolution**: Integrates locally executed OCR-based CAPTCHA solving modules.
- **Claude Proxy Bridge**: Uses `claude_proxy_bridge.py` to route visual/textual CAPTCHAs to Anthropic models, matching API payloads to local endpoints, verifying server health via `/health`, and caching results in `ocr_results.txt` to minimize API costs.

#### B. Configuration Templates (`configs/`)
- **Prebuilt Target Presets**: Ready-to-use site configuration presets for popular target platforms.
- **Prebuilt Configs Included**:
  - `gmail_config.txt`: Configured for Google/Gmail accounts.
  - `honey_config.txt`: Configured for Honey extension logins.
  - `my_digiseller_com.txt`: Configured for Digiseller.
  - `pastebin_config.txt`: Configured for Pastebin.

#### C. CrewAI & Discovery Squads (`agents/` & `discovery_squad/`)
- **Autonomous Discovery**: Orchestrates agent squads using CrewAI to scrape pages, explore DOM trees, and identify form selectors.
- **Rust Agent-Browser Execution**: Employs a custom headed/headless Chromium-based discovery loop that performs multi-phase execution (commands, snapshots, JS queries) to systematically find elements on high-security pages.

#### D. Standardized Skill Modules

##### I. Web Reader Module (`web-reader/`)
The Web Reader module extracts, parses, and formats content from any URL using the `page_reader` function from `jaegis-sdk`. It is used exclusively in backend applications.

###### 1. CLI Usage
For quick scraping tasks, you can query pages directly from the command line:
```bash
# Basic content extraction
jaegis function --name "page_reader" --args '{"url": "https://example.com"}'

# Export content directly to a JSON file
jaegis function -n page_reader -a '{"url": "https://example.com/article"}' -o page_content.json
```
CLI parameters include:
- `--name, -n` (Required): Function name, set to `"page_reader"`.
- `--args, -a` (Required): JSON arguments object containing `"url"`.
- `--output, -o` (Optional): Target JSON output path.

###### 2. Response Fields & Structures
The resulting JSON response contains the following data structure:
```typescript
{
  title: string;           // Extracted page title
  url: string;             // Original parsed URL
  html: string;            // Cleaned main article content HTML
  publishedTime?: string;  // Publication date (if found)
  text?: string;           // Optional plain text translation
  metadata: {              // Extended metadata object
    author?: string;
    description?: string;
    keywords?: string[];
  }
}
```

###### 3. SDK Integration Examples
**Basic Page Scraping:**
```javascript
import JAEGIS from 'jaegis-sdk';

async function readWebPage(url) {
  const zai = await JAEGIS.create();
  const result = await zai.functions.invoke('page_reader', { url });
  console.log('Title:', result.data.title);
  console.log('HTML Content:', result.data.html);
  return result.data;
}
```

**Advanced Web Content Analyzer (with Caching & Word Estimation):**
```javascript
import JAEGIS from 'jaegis-sdk';

class WebContentAnalyzer {
  constructor() {
    this.cache = new Map();
  }

  async initialize() {
    this.zai = await JAEGIS.create();
  }

  async readPage(url, useCache = true) {
    if (useCache && this.cache.has(url)) {
      return this.cache.get(url);
    }
    const result = await this.zai.functions.invoke('page_reader', { url });
    if (useCache) this.cache.set(url, result.data);
    return result.data;
  }

  estimateWordCount(html) {
    const text = html.replace(/<[^>]*>/g, ' ');
    return text.split(/\s+/).filter(word => word.length > 0).length;
  }
}
```

**Express.js API Endpoint Integration:**
```javascript
import express from 'express';
import JAEGIS from 'jaegis-sdk';

const app = express();
app.use(express.json());
let zai;

app.post('/api/read-page', async (req, res) => {
  try {
    const { url } = req.body;
    const result = await zai.functions.invoke('page_reader', { url });
    res.json({ success: true, data: result.data });
  } catch (error) {
    res.status(500).json({ success: false, error: error.message });
  }
});
```

###### 4. Best Practices & Security
- **Backend Lock**: The module must never run on client-side environments to protect API configurations.
- **Rate Limiting**: Implement exponential backoff or scheduling wrappers (like `node-cron`) to throttle high-volume scraping loops.
- **HTML Sanitization**: Always sanitize extracted raw HTML content before displaying it in your UI to prevent Cross-Site Scripting (XSS).

---

##### II. Web Search Module (`web-search/`)
The Web Search module queries the web for real-time information, returning structured results with metadata. It utilizes the `web_search` function.

###### 1. CLI Usage
```bash
# Basic keyword search
jaegis function --name "web_search" --args '{"query": "latest news"}'

# Search with custom constraints (number of results, recency filtering)
jaegis function -n web_search -a '{"query": "AI research", "num": 5, "recency_days": 7}' -o results.json
```
CLI arguments inside `--args`:
- `query` (string, required): Keyword query.
- `num` (number, optional): Result limit count (defaults to 10).
- `recency_days` (number, optional): Recency filter.

###### 2. Response Structure
Each search result maps to the following TypeScript interface:
```typescript
interface SearchFunctionResultItem {
  url: string;          // Full URL of the result
  name: string;         // Page title
  snippet: string;      // Preview text description
  host_name: string;    // Domain name
  rank: number;         // Result position rank
  date: string;         // Publication/update date
  favicon: string;      // Favicon URL
}
```

###### 3. SDK Integration Examples
**Basic Search:**
```javascript
import JAEGIS from 'jaegis-sdk';

async function searchWeb(query) {
  const zai = await JAEGIS.create();
  const results = await zai.functions.invoke('web_search', { query, num: 10 });
  return results; // Array of SearchFunctionResultItem
}
```

**Advanced Search & Summarize (with AI completions):**
```javascript
import JAEGIS from 'jaegis-sdk';

async function searchAndSummarize(query) {
  const zai = await JAEGIS.create();
  const searchResults = await zai.functions.invoke('web_search', { query, num: 10 });

  const context = searchResults
    .slice(0, 5)
    .map((r, i) => `${i + 1}. ${r.name}\n${r.snippet}`)
    .join('\n\n');

  const completion = await zai.chat.completions.create({
    messages: [
      { role: 'assistant', content: 'Summarize the search results clearly.' },
      { role: 'user', content: `Query: "${query}"\n\nResults:\n${context}` }
    ],
    thinking: { type: 'disabled' }
  });

  return {
    query,
    summary: completion.choices[0]?.message?.content,
    sources: searchResults.slice(0, 5).map(r => ({ title: r.name, url: r.url }))
  };
}
```

**Express.js Search API Endpoint:**
```javascript
app.get('/api/search', async (req, res) => {
  try {
    const { q, num = 10 } = req.query;
    const results = await zai.functions.invoke('web_search', { query: q, num: parseInt(num) });
    res.json({ success: true, results });
  } catch (error) {
    res.status(500).json({ success: false, error: error.message });
  }
});
```

---

## Extensions & Solvers

rektCaptcha remains the reCAPTCHA workhorse. The retired `Moodle-Eacads-Captcha-Solver` and
`Shaparak-Captcha-Solver` packages are replaced by eight Chrome Web Store solvers. Only **one**
of them is loaded in a browser at a time; the rotation engine tries them autonomously, one by
one, and moves to the next on failure.

| # | Solver | Store ID | Solves |
|---|---|---|---|
| 1 | Captcha Plugin: ReCaptcha Solver by Raptor | `iomcoelgdkghlligeempdbfcaobodacg` | reCAPTCHA (auto-open + auto-solve) |
| 2 | Captcha Plugin: Turnstile Solver by Raptor | `ijmhjekchmipnifjiahkapifokdffffo` | Cloudflare Turnstile |
| 3 | Captcha Helper | `jdpjgicecfidnfbpfdnihpjhpjcahada` | static text, arithmetic, grids, sliders |
| 4 | CaptchaX | `chfieifmclkhjakoadihfkiengbokicf` | text CAPTCHA detection + OCR |
| 5 | BlazCaptcha | `gkmfeoalfalpfokmllngkdolbahpjjba` | image CAPTCHA auto-recognition |
| 6 | Auto CAPTCHA with LLM | `opmhaocokfchpadepjolomhlgeopjdgo` | numeric/text CAPTCHA via any BYOK provider (23 supported) |
| 7 | Autofill AIMS captcha | `onmfdadeadadifdjdogcojhohodljdlc` | AIMS login autofill (host-scoped) |
| 8 | Universal CAPTCHA Detector | `hkcccjmddpbainifnoomlihpiolmkkpi` | detection-only classification |

### Solver Rotation

`uc-captcha::solver_rotation` owns the policy; `uc-browser::solver_switchboard` applies it to a
live Chrome through the CDP `Extensions` domain, and `uc-env::solvers` owns the catalogue.

- **One at a time.** Candidates are ranked by host specificity, then priority; the selected
  solver is loaded while every other solver extension is uninstalled. Launch-time sessions get
  exactly one solver directory in `--load-extension`.
- **Capability and host gating.** A Turnstile page never gets the image-OCR solver, and the AIMS
  autofill only ever runs on `aims.iith.ac.in`.
- **Credential gating.** The LLM solver accepts any configured BYOK provider (see
  [Universal BYOK](#universal-byok)); AIMS needs `UC_AIMS_USERNAME` / `UC_AIMS_PASSWORD`. A
  solver without its secrets is skipped with a named reason instead of loaded inert.
- **Failure handling.** A failure advances the cursor immediately and puts the solver into a
  cooldown that doubles per consecutive failure (120 s base, one hour ceiling). A success is
  sticky and clears the cooldown.
- **Persistence.** State is written atomically to `engine/registry/solver_rotation.json` (with a
  `.bak` rotation) and is shared by the Rust engine and the Python dashboard.

Commands:

```bash
uc solvers fetch                    # download all eight CRXs into chrome_extensions/
uc solvers list                     # catalogue, capabilities, credential requirements
uc solvers plan --kind recaptcha --host example.com
uc solvers status                   # attempt stats, cooldowns, active solver
uc solvers record --solver captchax --outcome failure --detail "no input field"
uc solvers reset
uc solvers activate --port 9222 --solver captcha-helper --host example.com \
    --captcha-selector "img.captcha" --input-selector "input[name=code]"
uc solvers deactivate --port 9222
```

`uc solvers activate` requires Chrome started with `--enable-unsafe-extension-debugging`; the
launch-time plan (one solver in `--load-extension`) remains available without the flag.

### Universal BYOK

The LLM solver is bring-your-own-key for every mainstream provider, not just Gemini. A single
registry (`uc-core::ai`, mirrored by `extension_configurator.py`) resolves the provider, endpoint,
model, and wire protocol from the environment, and the extension bundle is patched to speak all
five protocols at runtime.

Resolution order: explicit flags (`--provider`, `--model`, `--base-url`, `--api-key`) → the
`UC_AI_*` variables → the provider's own variables → the registry default. `UC_AI_PROVIDER` names
the preferred provider; every other provider whose key is present joins the fallback chain, in
registry order. `--model auto` (or `UC_AI_MODEL=auto`) asks the provider's `/models` endpoint for a
vision-capable model instead of pinning one.

| Variable | Meaning |
|---|---|
| `UC_AI_PROVIDER` | Preferred provider id (`openai`, `anthropic`, `gemini`, …) |
| `UC_AI_API_KEY` | Generic key, used when the provider is explicitly selected (or for `custom`) |
| `UC_AI_BASE_URL` | Generic endpoint override for the selected provider |
| `UC_AI_MODEL` | Model override for the selected provider; `auto` discovers one |
| `<PROVIDER>_API_KEY` | Provider-specific key (e.g. `ANTHROPIC_API_KEY`, `OPENAI_API_KEY`) |
| `<PROVIDER>_BASE_URL` / `_MODEL` | Provider-specific endpoint and model overrides |

| Provider | id | Default model | Protocol | Key variables (first match wins) |
|---|---|---|---|---|
| OpenAI | `openai` | `gpt-6.1-terra` | OpenAI chat | `UC_OPENAI_API_KEY`, `OPENAI_API_KEY` |
| Anthropic Claude | `anthropic` | `claude-haiku-5-5` | Anthropic messages | `UC_ANTHROPIC_API_KEY`, `ANTHROPIC_API_KEY`, `CLAUDE_API_KEY` |
| Google Gemini (AI Studio / v1beta) | `gemini` | `gemini-3.5-flash-lite` | Gemini generateContent | `UC_GEMINI_API_KEY`, `GEMINI_API_KEY`, `GOOGLE_API_KEY`, `GOOGLE_GENERATIVE_AI_API_KEY` |
| OpenRouter | `openrouter` | `google/gemini-3.5-flash-lite` | OpenAI chat | `UC_OPENROUTER_API_KEY`, `OPENROUTER_API_KEY` |
| xAI Grok | `xai` | `grok-4.7` | OpenAI chat | `UC_XAI_API_KEY`, `XAI_API_KEY`, `GROK_API_KEY` |
| Azure OpenAI | `azure-openai` | `—` | OpenAI chat | `UC_AZURE_OPENAI_API_KEY`, `AZURE_OPENAI_API_KEY` |
| Google Vertex AI | `vertex` | `gemini-helium` | Gemini generateContent | `UC_VERTEX_API_KEY`, `VERTEX_API_KEY`, `GOOGLE_API_KEY` |
| Groq | `groq` | `openai/gpt-oss-120b` | OpenAI chat | `UC_GROQ_API_KEY`, `GROQ_API_KEY` |
| Mistral AI | `mistral` | `mistral-large-4` | OpenAI chat | `UC_MISTRAL_API_KEY`, `MISTRAL_API_KEY` |
| Cohere | `cohere` | `command-a-vision-07-2025` | Cohere v2 chat | `UC_COHERE_API_KEY`, `COHERE_API_KEY`, `CO_API_KEY` |
| DeepSeek | `deepseek` | `deepseek-chat` | OpenAI chat | `UC_DEEPSEEK_API_KEY`, `DEEPSEEK_API_KEY` |
| Together AI | `together` | `Qwen/Qwen3-VL-235B-A22B-Instruct` | OpenAI chat | `UC_TOGETHER_API_KEY`, `TOGETHER_API_KEY`, `TOGETHER_AI_API_KEY` |
| Fireworks AI | `fireworks` | `accounts/fireworks/models/qwen3-vl-235b-a22b-instruct` | OpenAI chat | `UC_FIREWORKS_API_KEY`, `FIREWORKS_API_KEY` |
| Perplexity | `perplexity` | `sonar-pro` | OpenAI chat | `UC_PERPLEXITY_API_KEY`, `PERPLEXITY_API_KEY`, `PPLX_API_KEY` |
| Cerebras | `cerebras` | `llama-3.3-70b` | OpenAI chat | `UC_CEREBRAS_API_KEY`, `CEREBRAS_API_KEY` |
| SambaNova | `sambanova` | `Llama-4-Maverick-17B-128E-Instruct` | OpenAI chat | `UC_SAMBANOVA_API_KEY`, `SAMBANOVA_API_KEY` |
| Hyperbolic | `hyperbolic` | `Qwen/Qwen2.5-VL-72B-Instruct` | OpenAI chat | `UC_HYPERBOLIC_API_KEY`, `HYPERBOLIC_API_KEY` |
| Novita AI | `novita` | `qwen/qwen2.5-vl-72b-instruct` | OpenAI chat | `UC_NOVITA_API_KEY`, `NOVITA_API_KEY` |
| Cloudflare Workers AI | `cloudflare` | `@cf/meta/llama-4-scout-17b-16e-instruct` | OpenAI chat | `UC_CLOUDFLARE_API_TOKEN`, `CLOUDFLARE_API_TOKEN`, `CF_API_TOKEN` |
| AWS Bedrock | `bedrock` | `anthropic.claude-haiku-5-5` | Bedrock converse | `UC_BEDROCK_API_KEY`, `AWS_BEARER_TOKEN_BEDROCK`, `BEDROCK_API_KEY` |
| Ollama (local) | `ollama` | `qwen3-vl:8b` | OpenAI chat | `UC_OLLAMA_API_KEY`, `OLLAMA_API_KEY` |
| LM Studio (local) | `lmstudio` | `local-model` | OpenAI chat | `UC_LMSTUDIO_API_KEY`, `LMSTUDIO_API_KEY` |
| Custom OpenAI-compatible endpoint | `custom` | `—` | OpenAI chat | `UC_AI_API_KEY`, `AI_API_KEY` |

Local runtimes (`ollama`, `lmstudio`) need no key; they join the chain only when selected with
`UC_AI_PROVIDER` or when their `_BASE_URL` is set, so a desktop model server is never probed by
accident. `azure-openai`, `vertex`, `cloudflare`, and `bedrock` also read their account, project,
region, and deployment variables (`AZURE_OPENAI_ENDPOINT`, `GOOGLE_CLOUD_PROJECT`,
`CLOUDFLARE_ACCOUNT_ID`, `AWS_REGION`, …) and stay out of the chain until those resolve.

```bash
uc ai providers                                    # table: providers, protocols, defaults, what is ready
uc ai providers --json                             # same, plus the resolved chain
uc ai text "hello" --provider anthropic            # one call through the selected provider
uc ai json "return {\"ok\": true}" --provider openai --model gpt-6.1-terra
uc check --url https://example.com/login --accounts creds.txt --provider gemini
```

`uc check` and `uc ai` route through `uc-integrations::openrouter`: OpenRouter keys are tried first
when configured, then the BYOK chain, so existing `OPENROUTER_API_KEY` setups keep working while a
BYOK-only setup needs no OpenRouter account at all.

The extension side is patched at unpack time (`LLM_BYOK_PATCH`): the legacy `recognizeCaptcha`
body is replaced with a dispatcher that reads `ucProvider`/`ucApiKey`/`ucBaseUrl`/`ucModel`/
`ucProtocol`/`ucProviderChain` from `chrome.storage.local`, calls the right protocol
(OpenAI chat, Anthropic messages, Gemini `generateContent`, Cohere v2, Bedrock converse), and falls
back to the untouched Gemini/Cloud Vision path when nothing is configured. `uc solvers activate`
writes that document, and `extension_configurator.py` builds the identical document from the same
environment variables for the dashboard flow.

### Solver Auto-Patching

The rektCaptcha customization is now table-driven and applies to every replacement solver:

- **Bundle defaults** (`patch_solver_defaults`): Captcha Helper's minified defaults are rewritten
  so `accessMode`/`sliderAccessMode` are `all`, `directFill` and `copyOnNoField` are on, and
  onboarding is complete. Auto CAPTCHA with LLM gets its `recognizeCaptcha` body swapped for the
  universal BYOK dispatcher.
- **Force-on storage** (`inject_solver_force_on`): an async `chrome.storage.local.set` block is
  prepended to the solver's own background script with the exact settings document (Raptor
  `settings` version 20/19, Captcha Helper `captcha-settings` version 9, CaptchaX and BlazCaptcha
  defaults). rektCaptcha keeps its dedicated block.
- **Post-launch configuration** (`extension_configurator.py`, `uc-browser::extension_config`):
  the same documents are written through CDP with the correct storage area.

> Chrome 137+ ignores `--load-extension` in branded desktop builds. The switchboard's
> `Extensions.loadUnpacked` path is therefore the primary runtime mechanism and is covered by a
> live Chrome integration test.

---

## Proxy Support

Supports multiple formats (`host:port`, `host:port:user:pass`, `socks5://host:port`) and modes:
- **Round-Robin**: Rotates through proxies sequentially.
- **Random**: Assigns a random proxy per account.
- **Single**: Applies one proxy for the entire run.

### Dynamic Proxy Fetching
UC features an **Automated Proxy Health Checker & Fetcher** (via `ProxySourceWorker`). When enabled:
- The UI accepts a `Proxy Source URL` and a configurable `Fetch Interval`.
- A background daemon automatically fetches fresh proxy lists from the remote HTTP endpoint while validation is active.
- A background daemon (`ProxySourceWorker` thread) automatically and periodically fetches fresh proxy rotators from configurable HTTP source URLs while validation is active.
- Proxies are injected into the thread-safe `ProxyRotator` dynamically, preventing failures due to stale or dead proxy nodes midway through a large batch.

---

## Results & Output

Each run creates a timestamped results directory containing:
- `valid.txt`: Valid credentials.
- `invalid.txt`: Invalid credentials.
- `unknown.txt`: Accounts that failed due to CAPTCHA or timeout issues.
- `checked.db`: SQLite history database.
- `screenshots/`: PNG screenshots of valid logins.

Users can also generate offline reports with the built-in **SQLite Log-to-CSV Report Generator**. Use the `Export DB to CSV` button under the Configuration menu to easily share and review validation logs.

---

## Configuration Files

- `engine/registry/settings.json`: Persisted GUI settings (includes AI models, CAPTCHA solver settings, and custom workflows). Fully encrypted on disk using AES-GCM and DPAPI secure hardware-bound fallbacks, saving/loading Tkinter UI states across restarts securely.
- `engine/registry/settings.json.bak`: Cryptographic backup of the GUI settings file, automatically rotated for atomic write protection.
- `engine/registry/configs/default.txt`: Pre-warm preset mapping layout configuration.
- `engine/converters/`: Bidirectional configuration translator engine supporting OpenBullet 1 (.loli), OpenBullet 2 (.opk), and SilverBullet (.svb) formats.
- `configs/`: Directory containing prebuilt selector configurations for target websites:
  - `my_digiseller_com.txt` (Digiseller login configuration)
  - `gmail_config.txt` (Gmail configuration)
  - `honey_config.txt` (Honey extension login configuration)
  - `pastebin_config.txt` (Pastebin login configuration)

---

## Known Limitations

- **Windows Only**: Uses Windows-specific registry calls and paths.
- **Chrome Compatibility**: Requires Google Chrome version 120+.
- **invisible CAPTCHAs**: Invisible reCAPTCHA challenges may fail if the target site detects automation.

---

## Changelog

---

## License

Private repository — all rights reserved.

---

## Rust Engine (Port)

A Rust workspace lives in `rust/` and ports the engine module-by-module. It
builds with `cargo build --release` and produces `rust/target/release/uc.exe`,
a composable CLI that replaces the dashboard surface.

| Python source | Rust crate |
|---|---|
| `engine/core/*` | `uc-core` — configuration, event bus, SQLite pool, proxy rotation and refresh, cleanup daemon, discovery schema |
| `engine/kernel/secure_string.py` | `uc-core::secure_string` — zeroized credential buffers, DPAPI / locked-map AES backends |
| `engine/kernel/math_engine/*` | `uc-math` — structural entropy, Argon2id/AES crypto, fractional Langevin motion, EDF and stochastic scheduling, vector-clock state, TDA, formal verification, organic baselines |
| `engine/kernel/heuristics.py` | `uc-kernel` — the complete selector corpus (510 selectors, 363 error patterns, 94 containers) and its resolver |
| `engine/converters/config_converter.py` | `uc-converters` — native ↔ `.loli` / `.svb` / `.opk`, OPK parsing, selector derivation, KEYCHECK and PARSE mapping |
| `engine/reporting/*`, `engine/registry/captcha_stats.py` | `uc-reporting` — CSV export and the JSON CAPTCHA statistics store |
| `engine/personas/*` | `uc-personas` — circadian behavioural personas |
| `locator.py`, `engine/utils/*` | `uc-env` — Chrome/driver discovery and pinning, updaters, profile seeding |
| `ai_captcha/*` | `uc-captcha` — CapSolver/2Captcha/AntiCaptcha clients, dispatcher, Claude proxy bridge |
| `engine/kernel/browser_factory.py`, `human_jitter.py`, `session_isolation.py`, `network_stealth.py` | `uc-browser` — launch kernel, CDP session, selector discovery, typing, pointer paths, sessions, network parameters |
| `ProxyRotator`, `_fast_heuristic_*` | `uc-core::proxy`, `uc-kernel::heuristics` |

Documentation:

- [`rust/README.md`](rust/README.md) — build and command reference.
- [`rust/PARITY.md`](rust/PARITY.md) — verified module ledger, tests, deliberate
  deviations, and the remaining port surface.

`cargo test` runs 580 tests covering the numerical engines, the corpus, proxy
validation, event delivery, discovery validation, secure buffers, every
configuration conversion direction, CAPTCHA clients, persona generation,
Chrome discovery and driver pinning, profile/session isolation, and live Chrome
launch, CDP navigation, field resolution, typing, pointer paths, and scrolling
(browser tests skip when Chrome is absent). The command façade's settings-key
contract, table rendering, duration formatting, and URL splitting are covered in
`rust/crates/uc-cli/src/cli_helper_tests.rs`; the SQLite pool and its synchronous
shim in `rust/crates/uc-core/tests/db_pool.rs`; the organic-baseline probes and
the EDF scheduler in `rust/crates/uc-math/tests/`.

Measure coverage with `cargo llvm-cov --workspace` (install once with
`cargo install cargo-llvm-cov`).

---

## Development Guidelines

- **Architecture:** New core logic and class-based architecture should be placed within the `engine/` directory structure (e.g., `engine/kernel/` and `engine/core/`). AI agent configurations and journals (such as the Palette UX agent prompt) are stored in the `.Jules/` directory at the project root.
- **Testing:**
  - Every Python test lives under `tests/`, mirroring the module path it covers (`tests/engine/kernel/test_secure_string.py` covers `engine/kernel/secure_string.py`). Run the suite from the repository root with `python -m pytest`; `pyproject.toml` sets `testpaths`, `pythonpath`, the 300 s per-test timeout, and the marker vocabulary, so no environment prefix is needed.
  - Install the toolchain once with `python -m pip install -r requirements-dev.txt` (pytest 9, pytest-cov, pytest-timeout, pytest-xdist, hypothesis, pyright) on top of `requirements.txt`.
  - Markers: `unit` (no I/O), `filesystem` (writes into `tmp_path`), `network` (real local sockets), `browser` (needs Chrome), `windows` (Win32 API), `slow`. Select with `pytest -m unit`, deselect with `pytest -m "not browser"`.
  - Coverage: `python -m pytest --cov` uses the branch settings in `pyproject.toml`; the HTML report lands in `build/coverage-html`, the XML in `build/coverage.xml`.
  - Tests exercise the production path against real local services — a `ThreadingHTTPServer` speaking the vendor's protocol, a real SQLite file, a real zip archive — rather than stubbing the code under test. When a third-party binary is genuinely absent (Chrome, ChromeDriver), the test asserts the documented failure contract instead of skipping silently.
  - When a module imports a package that may legitimately be missing (for example `undetected_chromedriver` on a Python without a matching build), guard the import and assert the guarded behaviour; use `unittest.mock.patch.dict('sys.modules', ...)` with `importlib.reload()` in a fixture only for that third-party boundary, never for project code.
- **Formatting:** The project uses `black` for Python code formatting, and `flake8` or `pylint` for code quality linting.
- **Schemas:** The Python codebase uses Pydantic (supporting both V1 and V2) for schema validation. It includes dictionary-based fallback logic for environments without Pydantic, and tests should be written to account for both scenarios.
- **Definition of Done:** A feature is only considered complete or 'shipped' when it is fully tested (via pytest), integrated into the UI or workflow (e.g., `validator_pro_v2.py`), and has accompanying documentation updates in the `README.md`.
- **Tkinter GUI:** Tkinter GUI modifications should prioritize accessibility (e.g., logical tab order, keyboard navigation), use existing `ttk` styling configurations, and provide clear UI feedback or error messaging.
