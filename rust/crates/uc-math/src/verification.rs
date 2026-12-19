//! Neuro-symbolic formal verification bridge.
//!
//! Port of `engine/kernel/math_engine/verification.py`. The Python module built
//! a Z3 constraint system in which every UI coordinate, timestamp, text length
//! and navigation index was a *ground* equality, then asked the solver for
//! satisfiability. Because all constraints are concrete values, satisfiability
//! is exactly the conjunction of the individual predicates; this module checks
//! that conjunction directly and reports the failing step indices, which is the
//! information the unsat-core extraction was recovering.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

/// Action type codes used by the constraint model.
pub mod action_code {
    pub const CLICK: i64 = 0;
    pub const TYPE: i64 = 1;
    pub const SCROLL: i64 = 2;
    pub const WAIT: i64 = 3;
    pub const SUBMIT: i64 = 4;
}

/// One UI action submitted to the verifier.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct UiAction {
    /// `click`, `type`, `scroll`, `wait`, or `submit`.
    #[serde(rename = "type", default = "default_action_type")]
    pub action_type: String,
    /// Bounding-box left edge.
    #[serde(default)]
    pub x: i64,
    /// Bounding-box top edge.
    #[serde(default)]
    pub y: i64,
    /// Bounding-box width.
    #[serde(default)]
    pub width: i64,
    /// Bounding-box height.
    #[serde(default)]
    pub height: i64,
    /// Milliseconds since the sequence started.
    #[serde(default)]
    pub timestamp: i64,
    /// Text typed into the element.
    #[serde(default)]
    pub text: Option<String>,
    /// Element tag name.
    #[serde(default)]
    pub tag: Option<String>,
    /// Logical field name (`email`, `password`, `next`, `submit`).
    #[serde(default)]
    pub field: Option<String>,
}

fn default_action_type() -> String {
    "wait".to_string()
}

impl UiAction {
    /// Numeric code for [`UiAction::type`].
    pub fn type_code(&self) -> i64 {
        match self.action_type.to_lowercase().as_str() {
            "click" => action_code::CLICK,
            "type" => action_code::TYPE,
            "scroll" => action_code::SCROLL,
            "submit" => action_code::SUBMIT,
            _ => action_code::WAIT,
        }
    }

    /// Whether the action carries screen coordinates.
    pub fn interacts(&self) -> bool {
        matches!(
            self.type_code(),
            action_code::CLICK | action_code::TYPE | action_code::SCROLL
        )
    }
}

/// Verification verdict with structured failure details.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct VerificationReport {
    /// True when every constraint holds.
    pub is_valid: bool,
    /// Human-readable explanation, matching the Python message wording.
    pub message: String,
    /// Step indices whose constraints failed.
    pub failed_steps: Vec<usize>,
    /// Constraint labels that failed (the unsat core analogue).
    pub unsat_core: Vec<String>,
}

/// Constraint model over an action sequence.
#[derive(Debug, Clone)]
pub struct ActionVerifier {
    viewport_width: i64,
    viewport_height: i64,
}

impl Default for ActionVerifier {
    fn default() -> Self {
        Self {
            viewport_width: 1920,
            viewport_height: 1080,
        }
    }
}

/// Maximum characters accepted for a single typed action.
pub const MAX_TEXT_LEN: usize = 256;

/// Maximum characters accepted across the whole sequence.
pub const MAX_TOTAL_TEXT_LEN: usize = 1024;

/// Minimum spacing between distinct actions, in milliseconds.
pub const MIN_SEQUENCE_GAP_MS: i64 = 100;

/// Minimum spacing between clicks on the same target, in milliseconds.
pub const MIN_SAME_TARGET_CLICK_GAP_MS: i64 = 300;

impl ActionVerifier {
    /// Build a verifier for a specific viewport.
    pub fn new(viewport_width: i64, viewport_height: i64) -> Self {
        Self {
            viewport_width: viewport_width.max(1),
            viewport_height: viewport_height.max(1),
        }
    }

    /// Verify an entire action sequence against the formal constraints.
    pub fn verify_sequence(&self, actions: &[UiAction]) -> VerificationReport {
        let mut failed_steps: Vec<usize> = Vec::new();
        let mut unsat_core: Vec<String> = Vec::new();
        let mut total_text_len = 0usize;

        let mut email_idx: i64 = -1;
        let mut next_btn_idx: i64 = -1;
        let mut password_idx: i64 = -1;
        let mut submit_idx: i64 = -1;

        for (index, action) in actions.iter().enumerate() {
            let code = action.type_code();
            let mut step_failed = false;

            if action.interacts() {
                if action.x < 0 || action.y < 0 {
                    step_failed = true;
                    unsat_core.push(format!("act_{index}_origin"));
                }
                if action.x + action.width > self.viewport_width {
                    step_failed = true;
                    unsat_core.push(format!("act_{index}_right_bound"));
                }
                if action.y + action.height > self.viewport_height {
                    step_failed = true;
                    unsat_core.push(format!("act_{index}_bottom_bound"));
                }
                if action.width < 0 || action.height < 0 {
                    step_failed = true;
                    unsat_core.push(format!("act_{index}_negative_size"));
                }
            } else if action.x != -1 || action.y != -1 || action.width != 0 || action.height != 0 {
                step_failed = true;
                unsat_core.push(format!("act_{index}_non_interactive_coordinates"));
            }

            if action.timestamp < 0 {
                step_failed = true;
                unsat_core.push(format!("act_{index}_negative_time"));
            }

            if index > 0 {
                let previous = &actions[index - 1];
                let required_gap = if code == action_code::CLICK
                    && previous.type_code() == action_code::CLICK
                    && action.x == previous.x
                    && action.y == previous.y
                {
                    MIN_SAME_TARGET_CLICK_GAP_MS
                } else {
                    MIN_SEQUENCE_GAP_MS
                };
                if action.timestamp - previous.timestamp < required_gap {
                    step_failed = true;
                    unsat_core.push(format!("act_{index}_spacing"));
                }
            }

            match code {
                action_code::CLICK => {
                    if action.width <= 0 && action.height <= 0 {
                        step_failed = true;
                        unsat_core.push(format!("act_{index}_zero_area_click"));
                    }
                }
                action_code::TYPE => {
                    if action.width <= 0 || action.height <= 0 {
                        step_failed = true;
                        unsat_core.push(format!("act_{index}_untyped_size"));
                    }
                    let text_len = action.text.as_deref().map(str::chars).map(Iterator::count).unwrap_or(0);
                    if text_len == 0 {
                        step_failed = true;
                        unsat_core.push(format!("act_{index}_empty_text"));
                    }
                    if text_len > MAX_TEXT_LEN {
                        step_failed = true;
                        unsat_core.push(format!("act_{index}_text_too_long"));
                    }
                    total_text_len += text_len;
                }
                _ => {}
            }

            if let Some(tag) = action.tag.as_deref().map(str::to_uppercase) {
                if !tag.is_empty() {
                    if code == action_code::TYPE
                        && !matches!(tag.as_str(), "INPUT" | "TEXTAREA" | "SELECT" | "IFRAME")
                    {
                        step_failed = true;
                        unsat_core.push(format!("act_{index}_untypeable_tag"));
                    }
                    if action.interacts() && tag == "HIDDEN" {
                        step_failed = true;
                        unsat_core.push(format!("act_{index}_hidden_tag"));
                    }
                }
            }

            let field = action.field.as_deref().unwrap_or("").to_lowercase();
            let text = action.text.as_deref().unwrap_or("").to_lowercase();
            match code {
                action_code::TYPE => {
                    if field.contains("email") || field.contains("user") || text.contains("email") || text.contains("user") {
                        email_idx = index as i64;
                    } else if field.contains("password") || field.contains("pass") {
                        password_idx = index as i64;
                    }
                }
                action_code::CLICK => {
                    let tag_lower = action.tag.as_deref().unwrap_or("").to_lowercase();
                    if field.contains("next") || text.contains("next") || tag_lower.contains("next") {
                        next_btn_idx = index as i64;
                    } else if field.contains("submit")
                        || field.contains("login")
                        || text.contains("submit")
                        || text.contains("login")
                    {
                        submit_idx = index as i64;
                    }
                }
                action_code::SUBMIT => submit_idx = index as i64,
                _ => {}
            }

            if step_failed {
                failed_steps.push(index);
            }
        }

        if total_text_len > MAX_TOTAL_TEXT_LEN {
            unsat_core.push("total_text_length".to_string());
        }

        if password_idx >= 0 && (email_idx < 0 || email_idx >= password_idx) {
            unsat_core.push("email_before_password".to_string());
        }
        if email_idx >= 0 && next_btn_idx >= 0 && email_idx >= next_btn_idx {
            unsat_core.push("email_before_next".to_string());
        }
        if next_btn_idx >= 0 && password_idx >= 0 && next_btn_idx >= password_idx {
            unsat_core.push("next_before_password".to_string());
        }
        if password_idx >= 0 && submit_idx >= 0 && password_idx >= submit_idx {
            unsat_core.push("password_before_submit".to_string());
        }

        if failed_steps.is_empty() && unsat_core.is_empty() {
            VerificationReport {
                is_valid: true,
                message: "Logical SAT: Action sequence formally verified.".to_string(),
                failed_steps: Vec::new(),
                unsat_core: Vec::new(),
            }
        } else {
            let mut explanation =
                String::from("Logical UNSAT: Action sequence violated formal constraints. ");
            if unsat_core.is_empty() {
                explanation.push_str(
                    "Viewport boundaries, sequential timing, text limits, tag interaction, or navigation order constraints violated.",
                );
            } else {
                explanation.push_str(&format!(
                    "Failed elements/assumptions: {}.",
                    unsat_core.join(", ")
                ));
            }
            VerificationReport {
                is_valid: false,
                message: explanation,
                failed_steps,
                unsat_core,
            }
        }
    }
}

/// Jaccard token overlap between an action description and an element description.
pub fn verify_semantic_similarity(
    action_desc: &str,
    target_elem_desc: &str,
    threshold: f64,
) -> bool {
    let tokenize = |value: &str| -> std::collections::BTreeSet<String> {
        value
            .to_lowercase()
            .replace('_', " ")
            .replace('-', " ")
            .split_whitespace()
            .map(str::to_string)
            .collect()
    };
    let left = tokenize(action_desc);
    let right = tokenize(target_elem_desc);
    if left.is_empty() || right.is_empty() {
        return false;
    }
    let intersection = left.intersection(&right).count();
    let union = left.union(&right).count();
    (intersection as f64 / union as f64) >= threshold
}

/// Attempts made by the verification loop, mirroring the Python attempt log.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VerificationAttempt {
    pub attempt: usize,
    pub actions: Vec<UiAction>,
    pub is_valid: bool,
    pub message: String,
}

/// Result of the verifier-in-the-loop cycle.
#[derive(Debug, Clone, PartialEq)]
pub struct LoopOutcome {
    pub success: bool,
    pub actions: Vec<UiAction>,
    pub summary: String,
    pub attempts: Vec<VerificationAttempt>,
}

/// Orchestrates generation, verification, and feedback.
pub struct VerifierInTheLoop {
    verifier: ActionVerifier,
}

impl VerifierInTheLoop {
    /// Wrap an existing constraint model.
    pub fn new(verifier: ActionVerifier) -> Self {
        Self { verifier }
    }

    /// Run at most `max_attempts` generation cycles.
    ///
    /// Every failed attempt appends the same structured feedback block the
    /// Python loop used, so the generator receives actionable constraints.
    pub fn run_verification_loop<F>(
        &self,
        mut generate: F,
        prompt: &str,
        max_attempts: usize,
    ) -> LoopOutcome
    where
        F: FnMut(&str) -> Vec<UiAction>,
    {
        let mut current_prompt = prompt.to_string();
        let mut attempts: Vec<VerificationAttempt> = Vec::new();

        for attempt in 0..max_attempts {
            let actions = generate(&current_prompt);
            let report = self.verifier.verify_sequence(&actions);
            attempts.push(VerificationAttempt {
                attempt: attempt + 1,
                actions: actions.clone(),
                is_valid: report.is_valid,
                message: report.message.clone(),
            });

            if report.is_valid {
                return LoopOutcome {
                    success: true,
                    actions,
                    summary: format!("SAT on attempt {}.", attempt + 1),
                    attempts,
                };
            }

            current_prompt.push_str(&format!(
                "\n[VERIFICATION FAILURE] Attempt {} generated code/actions failed SMT verification: {}\nPlease correct the actions sequence to respect coordinate bounds (x,y >= 0, x+w <= {}, y+h <= {}), ensure strict positive widths/heights for element interaction, and maintain time spacing >= {}ms.",
                attempt + 1,
                report.message,
                self.verifier.viewport_width,
                self.verifier.viewport_height,
                MIN_SEQUENCE_GAP_MS
            ));
        }

        LoopOutcome {
            success: false,
            actions: Vec::new(),
            summary: format!("UNSAT after {} attempts.", max_attempts),
            attempts,
        }
    }
}

impl ActionVerifier {
    /// Viewport width used by the loop feedback text.
    pub fn viewport_width(&self) -> i64 {
        self.viewport_width
    }

    /// Viewport height used by the loop feedback text.
    pub fn viewport_height(&self) -> i64 {
        self.viewport_height
    }

    /// Group a sequence by action code for reporting.
    pub fn histogram(&self, actions: &[UiAction]) -> HashMap<i64, usize> {
        let mut counts: HashMap<i64, usize> = HashMap::new();
        for action in actions {
            let entry = counts.entry(action.type_code()).or_insert(0);
            *entry += 1;
        }
        counts
    }
}
