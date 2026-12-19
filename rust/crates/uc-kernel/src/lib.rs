//! Browser kernel, stealth adapters, heuristics, and interaction engines.
//!
//! This crate currently ships the deterministic heuristic layer:
//!
//! * [`heuristics`] — the ported selector corpus and its resolution engine.
//! * [`heuristics_data`] — generated verbatim from the Python heuristic tables.

pub mod heuristics;
pub mod heuristics_data;

pub use heuristics::{
    ErrorKind, ErrorSignal, FieldKind, HeuristicDetector, HeuristicFinder, HeuristicSettings,
    Probe, ProbedElement, SelectorCandidate,
};

/// Failures surfaced by the kernel layer.
#[derive(Debug, thiserror::Error)]
pub enum KernelError {
    /// A selector matched an element in an unusable state.
    #[error("selector '{selector}' matched an unusable element: {reason}")]
    UnusableElement { selector: String, reason: String },

    /// No selector in the corpus matched.
    #[error("no heuristic selector matched field '{field}' across {selectors} candidates")]
    NoMatch { field: String, selectors: usize },

    /// The probe failed at the transport or page level.
    #[error("probe error: {0}")]
    Probe(String),

    /// Configuration could not be applied to the discovered selector.
    #[error("settings error: {0}")]
    Settings(String),
}
