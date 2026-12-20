//! Discovery bridge internals.
//!
//! Port of `engine/core/discovery_bridge.py`. The module is split along its
//! natural seams: the AI query helper ([`ask`]), the HTML fallback path
//! ([`html`]), the prompt templates ([`prompts`]), and the SQLite result cache
//! ([`cache`]). The agent-browser capture and the `run_and_validate` pipeline
//! build on these.

pub mod agent_browser;
pub mod ask;
pub mod cache;
pub mod html;
pub mod manager;
pub mod pipeline;
pub mod prompts;

pub use agent_browser::{
    capture_accessibility_tree, capture_plan, normalize_args, parse_snapshot, patch_extensions,
    patch_rektcaptcha_defaults, shell_command, shell_command_with, workflow_commands,
    AgentBrowserRunner, CaptureOptions, CapturePlan, ChainStyle, CommandOutcome,
    DEVELOPER_MODE_SCRIPT, SESSION_NAME, STEALTH_ARGS,
};
pub use ask::{ask_ai, AiRequest, AiSettings};
pub use cache::{default_cache_path, DiscoveryCache};
pub use html::{extract_attr, extract_dom_elements, fetch_page_html, PAGE_HTML_ELEMENT_LIMIT};
pub use manager::DiscoveryManager;
pub use pipeline::{run_and_validate, run_and_validate_cached, PipelineRequest};
pub use prompts::{
    accessibility_prompt, html_prompt, ACCESSIBILITY_PROMPT_TEMPLATE, DISCOVERY_PROMPT_TEMPLATE,
};
