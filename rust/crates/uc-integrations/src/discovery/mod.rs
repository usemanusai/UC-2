//! Discovery bridge internals.
//!
//! Port of `engine/core/discovery_bridge.py`. The module is split along its
//! natural seams: the AI query helper ([`ask`]), the HTML fallback path
//! ([`html`]), the prompt templates ([`prompts`]), and the SQLite result cache
//! ([`cache`]). The agent-browser capture and the `run_and_validate` pipeline
//! build on these.

pub mod ask;
pub mod cache;
pub mod html;
pub mod prompts;

pub use ask::{ask_ai, AiRequest};
pub use cache::{default_cache_path, DiscoveryCache};
pub use html::{extract_attr, extract_dom_elements, fetch_page_html, PAGE_HTML_ELEMENT_LIMIT};
pub use prompts::{
    accessibility_prompt, html_prompt, ACCESSIBILITY_PROMPT_TEMPLATE, DISCOVERY_PROMPT_TEMPLATE,
};
