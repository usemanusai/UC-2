//! Puzzle-type routing and answer verification.
//!
//! Port of `ai_captcha/puzzle_router.py`. The image dispatcher answers one
//! question — "what text is in this picture?" — while real pages ask for tile
//! indices, click coordinates, a drag distance, a rotation angle, an audio
//! transcript, or a signed token. This module is the single place that knows
//! each puzzle kind's route plan, its vendor task mapping, its extension
//! capability, and the structural check every answer must pass before it is
//! typed, clicked, or injected.
//!
//! Nothing here performs I/O on its own: the OCR reader, the vision reader,
//! the vendor solver and the extension solver are injected through traits, so
//! the router is deterministic and testable.

use std::collections::BTreeSet;
use std::future::Future;
use std::pin::Pin;
use std::time::Instant;

use serde_json::{Map, Value};

use crate::ocr::normalize_captcha_text;
use crate::providers::TaskApi;

/// Canonical puzzle kinds.
pub mod kind {
    pub const TEXT_IMAGE: &str = "text_image";
    pub const MATH: &str = "math_captcha";
    pub const NUMERIC: &str = "numeric_text";
    pub const IMAGE_GRID: &str = "image_grid";
    pub const IMAGE_POINT: &str = "image_point";
    pub const CLICK_ORDER: &str = "click_order";
    pub const SLIDER: &str = "slider";
    pub const ROTATE: &str = "rotate";
    pub const AUDIO: &str = "audio_captcha";
    pub const RECAPTCHA_V2: &str = "recaptcha_v2";
    pub const RECAPTCHA_V3: &str = "recaptcha_v3";
    pub const HCAPTCHA: &str = "hcaptcha";
    pub const TURNSTILE: &str = "turnstile";
    pub const GEETEST: &str = "geetest";
    pub const FUNCAPTCHA: &str = "funcaptcha";
    pub const AUTO: &str = "auto";
}

/// Every canonical kind, in the order the documentation lists them.
pub const ALL_KINDS: &[&str] = &[
    kind::TEXT_IMAGE,
    kind::MATH,
    kind::NUMERIC,
    kind::IMAGE_GRID,
    kind::IMAGE_POINT,
    kind::CLICK_ORDER,
    kind::SLIDER,
    kind::ROTATE,
    kind::AUDIO,
    kind::RECAPTCHA_V2,
    kind::RECAPTCHA_V3,
    kind::HCAPTCHA,
    kind::TURNSTILE,
    kind::GEETEST,
    kind::FUNCAPTCHA,
    kind::AUTO,
];

/// Routes a puzzle may take, cheapest and most private first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Route {
    /// Local CPU OCR tier.
    LocalOcr,
    /// Local vision model (proxy bridge or OpenProxy gateway).
    LocalVision,
    /// Vendor task API (CapSolver, 2Captcha, AntiCaptcha).
    Vendor,
    /// Browser-extension solver from the catalogue.
    Extension,
    /// No route produced a verified answer.
    Decline,
}

impl Route {
    /// Stable label used in logs and JSON.
    pub fn as_str(self) -> &'static str {
        match self {
            Route::LocalOcr => "local-ocr",
            Route::LocalVision => "local-vision",
            Route::Vendor => "vendor",
            Route::Extension => "extension",
            Route::Decline => "decline",
        }
    }
}

/// Resolve a caller's puzzle name to its canonical kind.
///
/// Unknown names fall back to [`kind::AUTO`], which routes through every tier
/// rather than guessing a kind that would pick the wrong verifier.
pub fn puzzle_kind(raw: &str) -> &'static str {
    let key = raw.trim().to_ascii_lowercase().replace(['-', ' '], "_");
    match key.as_str() {
        "text" | "text_image" | "image_text" | "image_select" | "imagetotext"
        | "6char_alphanum" | "text_variable" | "ocr" => kind::TEXT_IMAGE,
        "math" | "math_captcha" | "arithmetic" => kind::MATH,
        "numeric" | "numeric_text" | "numbers" => kind::NUMERIC,
        "grid" | "image_grid" | "recaptcha_grid" | "grid_select" => kind::IMAGE_GRID,
        "point" | "image_point" | "click" | "click_point" => kind::IMAGE_POINT,
        "click_order" | "order" | "sequence" => kind::CLICK_ORDER,
        "slider" | "puzzle" | "jigsaw" | "slide" => kind::SLIDER,
        "rotate" | "rotation" => kind::ROTATE,
        "audio" | "audio_captcha" => kind::AUDIO,
        "recaptcha" | "recaptcha_v2" | "recaptchav2" => kind::RECAPTCHA_V2,
        "recaptcha_v3" | "recaptchav3" => kind::RECAPTCHA_V3,
        "hcaptcha" => kind::HCAPTCHA,
        "turnstile" | "cloudflare_turnstile" => kind::TURNSTILE,
        "geetest" => kind::GEETEST,
        "funcaptcha" | "arkose" => kind::FUNCAPTCHA,
        _ => kind::AUTO,
    }
}

/// Ordered routes for a canonical kind, ending implicitly in a decline.
pub fn route_plan(kind: &str) -> Vec<Route> {
    use Route::{Extension, LocalOcr, LocalVision, Vendor};
    match puzzle_kind(kind) {
        kind::TEXT_IMAGE => vec![LocalOcr, LocalVision, Vendor, Extension],
        kind::MATH => vec![LocalOcr, LocalVision, Vendor],
        kind::NUMERIC => vec![LocalOcr, LocalVision, Vendor, Extension],
        kind::IMAGE_GRID | kind::IMAGE_POINT => vec![LocalVision, Vendor, Extension],
        kind::CLICK_ORDER | kind::ROTATE | kind::AUDIO => vec![LocalVision, Vendor],
        kind::SLIDER => vec![LocalVision, Vendor, Extension],
        kind::RECAPTCHA_V2
        | kind::RECAPTCHA_V3
        | kind::HCAPTCHA
        | kind::TURNSTILE
        | kind::GEETEST
        | kind::FUNCAPTCHA => vec![Vendor, Extension],
        _ => vec![LocalOcr, LocalVision, Vendor, Extension],
    }
}

/// Browser-extension capability a kind needs, matching the solver catalogue's
/// `CaptchaKind` names. Kinds with no extension capability return `None`.
pub fn required_capability(kind: &str) -> Option<&'static str> {
    match puzzle_kind(kind) {
        kind::TEXT_IMAGE | kind::MATH => Some("image_text"),
        kind::NUMERIC => Some("numeric_text"),
        kind::IMAGE_GRID | kind::IMAGE_POINT => Some("image_grid"),
        kind::SLIDER | kind::ROTATE => Some("slider"),
        kind::RECAPTCHA_V2 | kind::RECAPTCHA_V3 => Some("recaptcha"),
        kind::HCAPTCHA => Some("hcaptcha"),
        kind::TURNSTILE => Some("turnstile"),
        _ => None,
    }
}

/// Longest text reading accepted for a text CAPTCHA.
pub const MAX_TEXT_LENGTH: usize = 16;
/// Longest numeric reading accepted for a numeric CAPTCHA.
pub const MAX_NUMERIC_DIGITS: usize = 10;
/// Longest audio transcript accepted.
pub const MAX_AUDIO_LENGTH: usize = 24;

/// One CAPTCHA challenge, independent of the route that will solve it.
#[derive(Debug, Clone, Default)]
pub struct Puzzle {
    /// Canonical kind (see [`puzzle_kind`]).
    pub kind: String,
    /// PNG bytes for the challenge; a grid puzzle carries the whole grid.
    pub images: Vec<Vec<u8>>,
    /// The instruction shown to the user.
    pub prompt: String,
    /// Widget site key.
    pub site_key: String,
    /// Page URL the widget lives on.
    pub page_url: String,
    /// Widget action (`login`, `submit`, ...).
    pub action: String,
    /// Minimum score for reCAPTCHA v3.
    pub min_score: f64,
    /// Enterprise widget flag.
    pub enterprise: bool,
    /// Grid rows.
    pub grid_rows: u32,
    /// Grid columns.
    pub grid_cols: u32,
    /// Index of the top-left tile (0 or 1).
    pub grid_base: u32,
    /// How many tiles/points/clicks the puzzle expects; 0 means unknown.
    pub expected_count: usize,
    /// Slider track width in pixels; 0 falls back to the image width.
    pub track_width: u32,
    /// Challenge image dimensions; `(0, 0)` reads the PNG header.
    pub image_size: (u32, u32),
    /// Widget kind for a grid/point puzzle that belongs to a token widget.
    pub widget: String,
    /// Extra vendor parameters (`gt`, `challenge`, `captchaId`, `data`, ...).
    pub metadata: Map<String, Value>,
    /// Answers the form already rejected.
    pub previous: Vec<String>,
    /// Optional expected text length.
    pub expected_length: usize,
    /// Optional allowed characters.
    pub charset: String,
    /// Audio bytes for an audio CAPTCHA.
    pub audio: Vec<u8>,
}

impl Puzzle {
    /// Build a puzzle of `kind`.
    pub fn new(kind: &str) -> Self {
        Puzzle {
            kind: puzzle_kind(kind).to_string(),
            ..Puzzle::default()
        }
    }

    /// Build a single-image puzzle.
    pub fn from_image(image: impl Into<Vec<u8>>, kind: &str) -> Self {
        let mut puzzle = Puzzle::new(kind);
        puzzle.images.push(image.into());
        puzzle
    }

    /// Attach the instruction shown to the user.
    pub fn with_prompt(mut self, prompt: impl Into<String>) -> Self {
        self.prompt = prompt.into();
        self
    }

    /// Attach the widget site key and page URL.
    pub fn with_site(mut self, site_key: impl Into<String>, page_url: impl Into<String>) -> Self {
        self.site_key = site_key.into();
        self.page_url = page_url.into();
        self
    }

    /// Attach the grid geometry.
    pub fn with_grid(mut self, rows: u32, cols: u32, base: u32) -> Self {
        self.grid_rows = rows;
        self.grid_cols = cols;
        self.grid_base = base;
        self
    }

    /// Attach how many selections the puzzle expects.
    pub fn with_expected_count(mut self, count: usize) -> Self {
        self.expected_count = count;
        self
    }

    /// Attach the slider track width.
    pub fn with_track_width(mut self, width: u32) -> Self {
        self.track_width = width;
        self
    }

    /// Attach the image dimensions.
    pub fn with_image_size(mut self, width: u32, height: u32) -> Self {
        self.image_size = (width, height);
        self
    }

    /// Attach the widget kind a grid/point puzzle belongs to.
    pub fn with_widget(mut self, widget: &str) -> Self {
        self.widget = widget.to_string();
        self
    }

    /// Attach one vendor metadata entry.
    pub fn with_metadata(mut self, key: &str, value: Value) -> Self {
        self.metadata.insert(key.to_string(), value);
        self
    }

    /// Attach answers the form already rejected.
    pub fn with_previous(mut self, previous: Vec<String>) -> Self {
        self.previous = previous;
        self
    }

    /// Attach the expected text length.
    pub fn with_expected_length(mut self, length: usize) -> Self {
        self.expected_length = length;
        self
    }

    /// Attach the allowed characters.
    pub fn with_charset(mut self, charset: &str) -> Self {
        self.charset = charset.to_string();
        self
    }

    /// Attach audio bytes.
    pub fn with_audio(mut self, audio: impl Into<Vec<u8>>) -> Self {
        self.audio = audio.into();
        self
    }

    /// The canonical kind, after alias resolution.
    pub fn canonical_kind(&self) -> &'static str {
        puzzle_kind(&self.kind)
    }

    /// Whether the puzzle is a token widget.
    pub fn is_token_widget(&self) -> bool {
        matches!(
            self.canonical_kind(),
            kind::RECAPTCHA_V2
                | kind::RECAPTCHA_V3
                | kind::HCAPTCHA
                | kind::TURNSTILE
                | kind::GEETEST
                | kind::FUNCAPTCHA
        )
    }

    /// Image dimensions, reading the PNG header when not supplied.
    pub fn image_size_or_png(&self) -> (u32, u32) {
        if self.image_size.0 > 0 && self.image_size.1 > 0 {
            return self.image_size;
        }
        self.images
            .first()
            .and_then(|image| png_dimensions(image))
            .unwrap_or((0, 0))
    }
}

/// One route's outcome inside a [`PuzzleAnswer`].
#[derive(Debug, Clone, PartialEq)]
pub struct RouteAttempt {
    /// The route that was tried.
    pub route: Route,
    /// Whether it produced a verified answer.
    pub ok: bool,
    /// Why it succeeded or failed.
    pub detail: String,
    /// Wall time in milliseconds.
    pub elapsed_ms: f64,
}

/// The router's verdict: the verified answer, the route that produced it, and
/// every attempt made on the way.
#[derive(Debug, Clone, PartialEq)]
pub struct PuzzleAnswer {
    /// The normalized answer, when one was verified.
    pub answer: Option<Value>,
    /// The route that produced it, or [`Route::Decline`].
    pub route: Route,
    /// Whether the answer passed its verifier.
    pub verified: bool,
    /// Why the answer was accepted or declined.
    pub reason: String,
    /// Every route attempt, in order.
    pub attempts: Vec<RouteAttempt>,
}

impl PuzzleAnswer {
    /// Whether a verified answer was produced.
    pub fn solved(&self) -> bool {
        self.verified && self.answer.is_some()
    }
}

/// Result of checking one raw answer against a puzzle's constraints.
#[derive(Debug, Clone, PartialEq)]
pub struct Verification {
    /// Whether the answer passed.
    pub ok: bool,
    /// The normalized answer.
    pub value: Option<Value>,
    /// Why the answer passed or failed.
    pub reason: String,
}

impl Verification {
    fn ok(value: Value, reason: impl Into<String>) -> Self {
        Verification {
            ok: true,
            value: Some(value),
            reason: reason.into(),
        }
    }

    fn fail(reason: impl Into<String>) -> Self {
        Verification {
            ok: false,
            value: None,
            reason: reason.into(),
        }
    }
}

// ── PNG geometry ─────────────────────────────────────────────────────────────

/// Return `(width, height)` from a PNG's IHDR chunk, or `None`.
pub fn png_dimensions(data: &[u8]) -> Option<(u32, u32)> {
    if data.len() < 24 || &data[..8] != b"\x89PNG\r\n\x1a\n" || &data[12..16] != b"IHDR" {
        return None;
    }
    let width = u32::from_be_bytes([data[16], data[17], data[18], data[19]]);
    let height = u32::from_be_bytes([data[20], data[21], data[22], data[23]]);
    Some((width, height))
}

// ── Arithmetic ───────────────────────────────────────────────────────────────

/// Pull the arithmetic expression out of a math CAPTCHA prompt.
pub fn extract_arithmetic_expression(prompt: &str) -> Option<String> {
    let bytes: Vec<char> = prompt.chars().collect();
    let mut start = None;
    let mut end = None;
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index].is_ascii_digit() {
            let mut cursor = index;
            let mut last_digit = index;
            let mut saw_operator = false;
            while cursor < bytes.len() {
                let ch = bytes[cursor];
                if ch.is_ascii_digit() {
                    last_digit = cursor;
                    cursor += 1;
                } else if matches!(
                    ch,
                    '+' | '-' | '*' | 'x' | 'X' | '×' | '÷' | '−' | '–' | '/'
                ) {
                    saw_operator = true;
                    cursor += 1;
                } else if ch.is_whitespace() {
                    cursor += 1;
                } else {
                    break;
                }
            }
            if saw_operator && last_digit > index {
                start = Some(index);
                end = Some(last_digit);
                break;
            }
            index = last_digit + 1;
        } else {
            index += 1;
        }
    }
    let (start, end) = (start?, end?);
    let expression: String = bytes[start..=end].iter().collect();
    Some(normalize_operators(&expression))
}

fn normalize_operators(expression: &str) -> String {
    expression
        .chars()
        .map(|ch| match ch {
            'x' | 'X' | '×' => '*',
            '÷' => '/',
            '−' | '–' => '-',
            other => other,
        })
        .collect()
}

/// Evaluate an integer arithmetic expression, or return `None`.
///
/// Supports `+ - * /` and parentheses with exact integer division; a division
/// with a remainder, a zero divisor, or malformed input returns `None`.
pub fn evaluate_arithmetic(expression: &str) -> Option<i64> {
    let normalized = normalize_operators(expression);
    let mut tokens: Vec<String> = Vec::new();
    let mut current = String::new();
    for ch in normalized.chars() {
        if ch.is_ascii_digit() {
            current.push(ch);
        } else if matches!(ch, '+' | '-' | '*' | '/' | '(' | ')') {
            if !current.is_empty() {
                tokens.push(std::mem::take(&mut current));
            }
            tokens.push(ch.to_string());
        } else if ch.is_whitespace() {
            if !current.is_empty() {
                tokens.push(std::mem::take(&mut current));
            }
        } else {
            return None;
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    if tokens.is_empty() {
        return None;
    }
    let mut parser = ArithmeticParser {
        tokens: &tokens,
        position: 0,
    };
    let value = parser.parse().ok()?;
    if parser.position != tokens.len() {
        return None;
    }
    Some(value)
}

struct ArithmeticParser<'a> {
    tokens: &'a [String],
    position: usize,
}

impl ArithmeticParser<'_> {
    fn peek(&self) -> Option<&str> {
        self.tokens.get(self.position).map(String::as_str)
    }

    fn take(&mut self) -> Option<String> {
        let token = self.tokens.get(self.position)?.clone();
        self.position += 1;
        Some(token)
    }

    fn parse(&mut self) -> Result<i64, ()> {
        self.expression()
    }

    fn expression(&mut self) -> Result<i64, ()> {
        let mut value = self.term()?;
        while let Some(operator) = self.peek() {
            if operator != "+" && operator != "-" {
                break;
            }
            let operator = self.take().ok_or(())?;
            let right = self.term()?;
            value = if operator == "+" {
                value.checked_add(right).ok_or(())?
            } else {
                value.checked_sub(right).ok_or(())?
            };
        }
        Ok(value)
    }

    fn term(&mut self) -> Result<i64, ()> {
        let mut value = self.factor()?;
        while let Some(operator) = self.peek() {
            if operator != "*" && operator != "/" {
                break;
            }
            let operator = self.take().ok_or(())?;
            let right = self.factor()?;
            if operator == "*" {
                value = value.checked_mul(right).ok_or(())?;
            } else {
                if right == 0 || value % right != 0 {
                    return Err(());
                }
                value /= right;
            }
        }
        Ok(value)
    }

    fn factor(&mut self) -> Result<i64, ()> {
        let token = self.take().ok_or(())?;
        if token == "(" {
            let value = self.expression()?;
            if self.take().as_deref() != Some(")") {
                return Err(());
            }
            return Ok(value);
        }
        if token == "-" {
            return self.factor().map(|value| -value);
        }
        token.parse::<i64>().map_err(|_| ())
    }
}

// ── Parsing helpers ──────────────────────────────────────────────────────────

fn as_text(raw: &Value) -> String {
    match raw {
        Value::Null => String::new(),
        Value::String(text) => text.clone(),
        Value::Number(number) => number.to_string(),
        Value::Bool(flag) => flag.to_string(),
        Value::Array(items) => items.iter().map(as_text).collect::<Vec<_>>().join(" "),
        Value::Object(object) => ["text", "answer", "value", "code", "content"]
            .iter()
            .find_map(|key| object.get(*key).and_then(Value::as_str))
            .unwrap_or_default()
            .to_string(),
    }
}

fn extract_json(raw: &Value) -> Option<Value> {
    match raw {
        Value::Object(_) | Value::Array(_) => Some(raw.clone()),
        Value::String(text) => {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                return None;
            }
            let body = if let Some(rest) = trimmed.strip_prefix("```") {
                let rest = rest.trim_start_matches('`');
                rest.split_once('\n').map(|(_, tail)| tail).unwrap_or(rest)
            } else {
                trimmed
            };
            let body = body.trim().trim_end_matches('`').trim();
            if let Ok(value) = serde_json::from_str::<Value>(body) {
                return Some(value);
            }
            for (open, close) in [('[', ']'), ('{', '}')] {
                if let (Some(start), Some(end)) = (body.find(open), body.rfind(close)) {
                    if end > start {
                        if let Ok(value) = serde_json::from_str::<Value>(&body[start..=end]) {
                            return Some(value);
                        }
                    }
                }
            }
            None
        }
        _ => None,
    }
}

fn scan_integers(text: &str) -> Vec<i64> {
    let mut values = Vec::new();
    let mut current = String::new();
    for ch in text.chars() {
        if ch.is_ascii_digit() || (ch == '-' && current.is_empty()) {
            current.push(ch);
        } else if !current.is_empty() {
            if let Ok(value) = current.parse::<i64>() {
                values.push(value);
            }
            current.clear();
        }
    }
    if !current.is_empty() {
        if let Ok(value) = current.parse::<i64>() {
            values.push(value);
        }
    }
    values
}

fn scan_first_number(text: &str) -> Option<f64> {
    let mut current = String::new();
    let mut seen_dot = false;
    for ch in text.chars() {
        if ch.is_ascii_digit() || (ch == '-' && current.is_empty()) {
            current.push(ch);
        } else if ch == '.' && !seen_dot && !current.is_empty() {
            seen_dot = true;
            current.push(ch);
        } else if !current.is_empty() {
            break;
        }
    }
    current.parse::<f64>().ok()
}

fn parse_index_list(raw: &Value) -> Option<Vec<i64>> {
    let data = match raw {
        Value::String(text) => match extract_json(raw) {
            Some(value) => value,
            None => {
                let values = scan_integers(text);
                return (!values.is_empty()).then_some(values);
            }
        },
        other => extract_json(other)?,
    };
    let data = match data {
        Value::Object(object) => ["indices", "tiles", "indexes", "selected", "answer", "value"]
            .iter()
            .find_map(|key| object.get(*key).cloned())?,
        other => other,
    };
    match data {
        Value::Array(items) => {
            let mut indices = Vec::with_capacity(items.len());
            for item in items {
                if let Some(value) = item.as_i64() {
                    indices.push(value);
                } else if let Some(value) = item.as_f64() {
                    if value.fract() == 0.0 {
                        indices.push(value as i64);
                    } else {
                        return None;
                    }
                } else {
                    let text = item.as_str()?;
                    indices.push(text.trim().parse::<i64>().ok()?);
                }
            }
            Some(indices)
        }
        Value::String(text) => {
            let values = scan_integers(&text);
            (!values.is_empty()).then_some(values)
        }
        _ => None,
    }
}

fn parse_points(raw: &Value) -> Option<Vec<(i64, i64)>> {
    let data = match raw {
        Value::String(text) => match extract_json(raw) {
            Some(value) => value,
            None => {
                let values = scan_integers(text);
                if values.len() < 2 || !values.len().is_multiple_of(2) {
                    return None;
                }
                let (pairs, _) = values.as_chunks::<2>();
                return Some(pairs.iter().map(|pair| (pair[0], pair[1])).collect());
            }
        },
        other => extract_json(other)?,
    };
    let data = match data {
        Value::Object(object) => [
            "points",
            "clicks",
            "coordinates",
            "coords",
            "answer",
            "value",
        ]
        .iter()
        .find_map(|key| object.get(*key).cloned())?,
        other => other,
    };
    match data {
        Value::Array(items) => {
            let mut points: Vec<(i64, i64)> = Vec::with_capacity(items.len());
            let mut labels: Vec<f64> = Vec::with_capacity(items.len());
            for item in items {
                match item {
                    Value::Object(object) => {
                        let pair = object
                            .get("point_2d")
                            .or_else(|| object.get("point"))
                            .and_then(Value::as_array)
                            .filter(|pair| pair.len() == 2);
                        let (x, y) = match pair {
                            Some(pair) => (pair[0].as_f64()?, pair[1].as_f64()?),
                            None => (object.get("x")?.as_f64()?, object.get("y")?.as_f64()?),
                        };
                        points.push((x.round() as i64, y.round() as i64));
                        match object.get("label") {
                            Some(Value::Number(number)) => labels.push(number.as_f64()?),
                            Some(Value::String(text)) => {
                                labels.push(text.trim().parse::<f64>().ok()?)
                            }
                            _ => {}
                        }
                    }
                    Value::Array(pair) if pair.len() == 2 => {
                        let x = pair[0].as_f64()?;
                        let y = pair[1].as_f64()?;
                        points.push((x.round() as i64, y.round() as i64));
                    }
                    _ => return None,
                }
            }
            if labels.len() == points.len() && points.len() > 1 {
                let mut order: Vec<usize> = (0..points.len()).collect();
                order.sort_by(|a, b| labels[*a].total_cmp(&labels[*b]));
                points = order.into_iter().map(|index| points[index]).collect();
            }
            Some(points)
        }
        Value::String(text) => {
            let values = scan_integers(&text);
            if values.len() < 2 || !values.len().is_multiple_of(2) {
                return None;
            }
            let (pairs, _) = values.as_chunks::<2>();
            Some(pairs.iter().map(|pair| (pair[0], pair[1])).collect())
        }
        _ => None,
    }
}

fn parse_number(raw: &Value, keys: &[&str]) -> Option<f64> {
    let data = match raw {
        Value::String(text) => match extract_json(raw) {
            Some(value) => value,
            None => return scan_first_number(text),
        },
        other => extract_json(other)?,
    };
    match data {
        Value::Object(object) => {
            for key in keys {
                match object.get(*key) {
                    Some(Value::Number(number)) => return number.as_f64(),
                    Some(Value::String(text)) => {
                        if let Some(value) = scan_first_number(text) {
                            return Some(value);
                        }
                    }
                    _ => {}
                }
            }
            None
        }
        Value::Number(number) => number.as_f64(),
        Value::String(text) => scan_first_number(&text),
        _ => None,
    }
}

fn extract_token(raw: &Value) -> Option<String> {
    match raw {
        Value::Object(object) => [
            "gRecaptchaResponse",
            "token",
            "code",
            "captcha",
            "value",
            "answer",
        ]
        .iter()
        .find_map(|key| object.get(*key).and_then(Value::as_str))
        .map(|token| token.trim().to_string())
        .filter(|token| !token.is_empty()),
        Value::String(text) => {
            let trimmed = text.trim();
            if trimmed.starts_with('{') {
                let parsed: Value = serde_json::from_str(trimmed).ok()?;
                return extract_token(&parsed);
            }
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        }
        _ => None,
    }
}

// ── Verification ─────────────────────────────────────────────────────────────

fn verify_text(puzzle: &Puzzle, raw: &Value) -> Verification {
    let text = normalize_captcha_text(&as_text(raw));
    if text.is_empty() {
        return Verification::fail("empty reading");
    }
    let length = text.chars().count();
    if length > MAX_TEXT_LENGTH {
        return Verification::fail("reading too long");
    }
    if puzzle.expected_length > 0 && length != puzzle.expected_length {
        return Verification::fail(format!("length {length} != {}", puzzle.expected_length));
    }
    if !puzzle.charset.is_empty() && text.chars().any(|ch| !puzzle.charset.contains(ch)) {
        return Verification::fail("character outside the puzzle charset");
    }
    let rejected: BTreeSet<String> = puzzle
        .previous
        .iter()
        .map(|item| normalize_captcha_text(item).to_lowercase())
        .collect();
    if rejected.contains(&text.to_lowercase()) {
        return Verification::fail("answer was already rejected");
    }
    Verification::ok(Value::String(text), "text")
}

fn verify_math(puzzle: &Puzzle, raw: &Value) -> Verification {
    let text = as_text(raw);
    let text = text.trim();
    if text.is_empty() {
        return Verification::fail("empty reading");
    }
    let compact: String = text.chars().filter(|ch| !ch.is_whitespace()).collect();
    let value: i64 = if compact.chars().all(|ch| ch.is_ascii_digit()) {
        match compact.parse::<i64>() {
            Ok(value) => value,
            Err(_) => return Verification::fail("math answer too long"),
        }
    } else {
        let Some(expression) = extract_arithmetic_expression(text) else {
            return Verification::fail("math answer is not a number");
        };
        match evaluate_arithmetic(&expression) {
            Some(value) => value,
            None => return Verification::fail("math expression cannot be evaluated"),
        }
    };
    let answer = value.to_string();
    if answer.len() > MAX_NUMERIC_DIGITS {
        return Verification::fail("math answer too long");
    }
    if let Some(expression) = extract_arithmetic_expression(&puzzle.prompt) {
        if let Some(expected) = evaluate_arithmetic(&expression) {
            if value != expected {
                return Verification::fail(format!("{value} != {expected}"));
            }
        }
    }
    Verification::ok(Value::String(answer), "math")
}

fn verify_numeric(puzzle: &Puzzle, raw: &Value) -> Verification {
    let text = normalize_captcha_text(&as_text(raw));
    if text.is_empty() {
        return Verification::fail("empty reading");
    }
    if !text.chars().all(|ch| ch.is_ascii_digit()) {
        return Verification::fail("numeric answer is not a number");
    }
    if text.len() > MAX_NUMERIC_DIGITS {
        return Verification::fail("numeric answer too long");
    }
    if puzzle.expected_length > 0 && text.len() != puzzle.expected_length {
        return Verification::fail(format!(
            "length {} != {}",
            text.len(),
            puzzle.expected_length
        ));
    }
    let rejected: BTreeSet<String> = puzzle
        .previous
        .iter()
        .map(|item| normalize_captcha_text(item).to_lowercase())
        .collect();
    if rejected.contains(&text.to_lowercase()) {
        return Verification::fail("answer was already rejected");
    }
    Verification::ok(Value::String(text), "numeric")
}

fn verify_grid(puzzle: &Puzzle, raw: &Value) -> Verification {
    let Some(indices) = parse_index_list(raw) else {
        return Verification::fail("no tile indices");
    };
    let total = i64::from(puzzle.grid_rows) * i64::from(puzzle.grid_cols);
    if total <= 0 {
        return Verification::fail("grid size unknown");
    }
    let base = i64::from(puzzle.grid_base);
    if indices
        .iter()
        .any(|index| *index < base || *index >= base + total)
    {
        return Verification::fail("tile index outside the grid");
    }
    let unique: BTreeSet<i64> = indices.iter().copied().collect();
    if unique.len() != indices.len() {
        return Verification::fail("duplicate tile");
    }
    if indices.is_empty() {
        return Verification::fail("no tiles selected");
    }
    if puzzle.expected_count > 0 && indices.len() != puzzle.expected_count {
        return Verification::fail(format!(
            "{} tiles != {}",
            indices.len(),
            puzzle.expected_count
        ));
    }
    let normalized: Vec<Value> = indices
        .iter()
        .map(|index| Value::from(index - base))
        .collect();
    Verification::ok(Value::Array(normalized), "grid")
}

fn verify_points(puzzle: &Puzzle, raw: &Value) -> Verification {
    let Some(points) = parse_points(raw) else {
        return Verification::fail("no click points");
    };
    let (width, height) = puzzle.image_size_or_png();
    if width == 0 || height == 0 {
        return Verification::fail("image size unknown");
    }
    let (width, height) = (i64::from(width), i64::from(height));
    if points
        .iter()
        .any(|(x, y)| *x < 0 || *y < 0 || *x >= width || *y >= height)
    {
        return Verification::fail("point outside the image");
    }
    if points.is_empty() {
        return Verification::fail("no points");
    }
    if puzzle.expected_count > 0 && points.len() != puzzle.expected_count {
        return Verification::fail(format!(
            "{} points != {}",
            points.len(),
            puzzle.expected_count
        ));
    }
    for (index, (x, y)) in points.iter().enumerate() {
        for (other_x, other_y) in &points[index + 1..] {
            if (x - other_x).abs() <= 2 && (y - other_y).abs() <= 2 {
                return Verification::fail("duplicate point");
            }
        }
    }
    let normalized: Vec<Value> = points
        .iter()
        .map(|(x, y)| serde_json::json!([x, y]))
        .collect();
    Verification::ok(Value::Array(normalized), "points")
}

fn verify_click_order(puzzle: &Puzzle, raw: &Value) -> Verification {
    if let Some(indices) = parse_index_list(raw) {
        if indices.is_empty() {
            return Verification::fail("no clicks");
        }
        let unique: BTreeSet<i64> = indices.iter().copied().collect();
        if unique.len() != indices.len() {
            return Verification::fail("duplicate click");
        }
        if puzzle.expected_count > 0 && indices.len() != puzzle.expected_count {
            return Verification::fail(format!(
                "{} clicks != {}",
                indices.len(),
                puzzle.expected_count
            ));
        }
        if puzzle.grid_rows > 0 && puzzle.grid_cols > 0 {
            let total = i64::from(puzzle.grid_rows) * i64::from(puzzle.grid_cols);
            let base = i64::from(puzzle.grid_base);
            if indices
                .iter()
                .any(|index| *index < base || *index >= base + total)
            {
                return Verification::fail("click index outside the grid");
            }
            let normalized: Vec<Value> = indices
                .iter()
                .map(|index| Value::from(index - base))
                .collect();
            return Verification::ok(Value::Array(normalized), "click-order");
        }
        let limit = if puzzle.expected_count > 0 {
            puzzle.expected_count as i64
        } else {
            i64::MAX
        };
        if indices.iter().any(|index| *index < 0 || *index >= limit) {
            return Verification::fail("click index outside the order");
        }
        let normalized: Vec<Value> = indices.iter().map(|index| Value::from(*index)).collect();
        return Verification::ok(Value::Array(normalized), "click-order");
    }
    let Some(points) = parse_points(raw) else {
        return Verification::fail("no click order");
    };
    let (width, height) = puzzle.image_size_or_png();
    if width == 0 || height == 0 {
        return Verification::fail("image size unknown");
    }
    let (width, height) = (i64::from(width), i64::from(height));
    if points
        .iter()
        .any(|(x, y)| *x < 0 || *y < 0 || *x >= width || *y >= height)
    {
        return Verification::fail("click outside the image");
    }
    if puzzle.expected_count > 0 && points.len() != puzzle.expected_count {
        return Verification::fail(format!(
            "{} clicks != {}",
            points.len(),
            puzzle.expected_count
        ));
    }
    for (index, (x, y)) in points.iter().enumerate() {
        for (other_x, other_y) in &points[index + 1..] {
            if (x - other_x).abs() <= 2 && (y - other_y).abs() <= 2 {
                return Verification::fail("duplicate click");
            }
        }
    }
    let normalized: Vec<Value> = points
        .iter()
        .map(|(x, y)| serde_json::json!([x, y]))
        .collect();
    Verification::ok(Value::Array(normalized), "click-order")
}

fn verify_slider(puzzle: &Puzzle, raw: &Value) -> Verification {
    let Some(offset) = parse_number(raw, &["offset", "x", "distance", "value", "answer"]) else {
        return Verification::fail("no slider offset");
    };
    let offset = offset.round() as i64;
    if offset <= 0 {
        return Verification::fail("offset must be positive");
    }
    let mut width = i64::from(puzzle.track_width);
    if width <= 0 {
        width = i64::from(puzzle.image_size_or_png().0);
    }
    if width > 0 && offset >= width {
        return Verification::fail("offset beyond the track");
    }
    Verification::ok(Value::from(offset), "slider")
}

fn verify_rotate(puzzle: &Puzzle, raw: &Value) -> Verification {
    let _ = puzzle;
    let Some(angle) = parse_number(raw, &["angle", "degrees", "rotation", "value", "answer"])
    else {
        return Verification::fail("no rotation angle");
    };
    let normalized = ((angle + 180.0).rem_euclid(360.0)) - 180.0;
    if normalized.abs() < 0.5 {
        return Verification::fail("zero rotation");
    }
    let rounded = (normalized * 100.0).round() / 100.0;
    Verification::ok(Value::from(rounded), "rotate")
}

fn verify_audio(puzzle: &Puzzle, raw: &Value) -> Verification {
    let text = normalize_captcha_text(&as_text(raw));
    if text.is_empty() {
        return Verification::fail("empty transcript");
    }
    if text.chars().count() > MAX_AUDIO_LENGTH {
        return Verification::fail("transcript too long");
    }
    let rejected: BTreeSet<String> = puzzle
        .previous
        .iter()
        .map(|item| normalize_captcha_text(item).to_lowercase())
        .collect();
    if rejected.contains(&text.to_lowercase()) {
        return Verification::fail("answer was already rejected");
    }
    Verification::ok(Value::String(text), "audio")
}

fn verify_geetest(raw: &Value) -> Verification {
    let Some(Value::Object(object)) = extract_json(raw) else {
        return Verification::fail("geetest solution is not an object");
    };
    let v3 = ["geetest_challenge", "geetest_validate", "geetest_seccode"];
    if v3.iter().all(|field| {
        object
            .get(*field)
            .and_then(Value::as_str)
            .is_some_and(|value| !value.is_empty())
    }) {
        let mut solution = Map::new();
        for field in v3 {
            solution.insert(field.to_string(), object[field].clone());
        }
        return Verification::ok(Value::Object(solution), "geetest-v3");
    }
    let v4 = ["lot_number", "captcha_output", "pass_token", "gen_time"];
    if v4.iter().all(|field| {
        object
            .get(*field)
            .and_then(Value::as_str)
            .is_some_and(|value| !value.is_empty())
    }) {
        let mut solution = Map::new();
        for field in v4 {
            solution.insert(field.to_string(), object[field].clone());
        }
        return Verification::ok(Value::Object(solution), "geetest-v4");
    }
    Verification::fail("geetest solution is missing its fields")
}

fn token_rule(kind: &str) -> (&'static [&'static str], usize) {
    match kind {
        kind::RECAPTCHA_V2 | kind::RECAPTCHA_V3 => (&["03A"], 80),
        kind::HCAPTCHA => (&["P1_", "P0_", "E0_"], 60),
        kind::TURNSTILE => (&["0."], 80),
        kind::FUNCAPTCHA => (&[], 20),
        _ => (&[], 1),
    }
}

fn verify_token(puzzle: &Puzzle, raw: &Value) -> Verification {
    let kind = puzzle.canonical_kind();
    if kind == kind::GEETEST {
        return verify_geetest(raw);
    }
    let Some(token) = extract_token(raw) else {
        return Verification::fail("no token");
    };
    let (prefixes, min_length) = token_rule(kind);
    if token.len() < min_length {
        return Verification::fail(format!("token shorter than {min_length} characters"));
    }
    if !prefixes.is_empty() && !prefixes.iter().any(|prefix| token.starts_with(prefix)) {
        return Verification::fail("token prefix does not match the widget");
    }
    Verification::ok(Value::String(token), "token")
}

/// Check a raw answer against the puzzle's structural constraints.
pub fn verify_answer(puzzle: &Puzzle, raw: &Value) -> Verification {
    match puzzle.canonical_kind() {
        kind::TEXT_IMAGE => verify_text(puzzle, raw),
        kind::MATH => verify_math(puzzle, raw),
        kind::NUMERIC => verify_numeric(puzzle, raw),
        kind::IMAGE_GRID => verify_grid(puzzle, raw),
        kind::IMAGE_POINT => verify_points(puzzle, raw),
        kind::CLICK_ORDER => verify_click_order(puzzle, raw),
        kind::SLIDER => verify_slider(puzzle, raw),
        kind::ROTATE => verify_rotate(puzzle, raw),
        kind::AUDIO => verify_audio(puzzle, raw),
        kind::RECAPTCHA_V2
        | kind::RECAPTCHA_V3
        | kind::HCAPTCHA
        | kind::TURNSTILE
        | kind::GEETEST
        | kind::FUNCAPTCHA => verify_token(puzzle, raw),
        kind::AUTO => {
            for candidate in [kind::TEXT_IMAGE, kind::MATH, kind::NUMERIC] {
                let result = match candidate {
                    kind::TEXT_IMAGE => verify_text(puzzle, raw),
                    kind::MATH => verify_math(puzzle, raw),
                    _ => verify_numeric(puzzle, raw),
                };
                if result.ok {
                    return result;
                }
            }
            Verification::fail("no verifier accepted the answer")
        }
        other => Verification::fail(format!("no verifier for {other}")),
    }
}

// ── Vision prompts ───────────────────────────────────────────────────────────

const TEXT_PROMPT: &str = "Read the text in this CAPTCHA image. Reply with the characters only, no spaces, no punctuation, no explanation.";
const MATH_PROMPT: &str =
    "Solve the arithmetic CAPTCHA in this image. Reply with the number only, no explanation.";
const NUMERIC_PROMPT: &str = "Read the number in this CAPTCHA image. Reply with the digits only, no spaces, no punctuation, no explanation.";
const AUDIO_PROMPT: &str = "Transcribe the speech in this audio CAPTCHA. Reply with the characters only, no spaces, no punctuation, no explanation.";

/// Build the instruction sent to the vision model for a puzzle.
pub fn vision_prompt(puzzle: &Puzzle) -> String {
    let instruction = puzzle.prompt.trim();
    match puzzle.canonical_kind() {
        kind::MATH => MATH_PROMPT.to_string(),
        kind::NUMERIC => NUMERIC_PROMPT.to_string(),
        kind::AUDIO => AUDIO_PROMPT.to_string(),
        kind::TEXT_IMAGE => TEXT_PROMPT.to_string(),
        kind::IMAGE_GRID => {
            let rows = if puzzle.grid_rows > 0 { puzzle.grid_rows } else { 3 };
            let cols = if puzzle.grid_cols > 0 { puzzle.grid_cols } else { 3 };
            let base = puzzle.grid_base;
            format!(
                "This is a {rows}x{cols} grid of CAPTCHA tiles. {instruction} Reply with a JSON list of the {base}-based tile indices in row-major order (top-left is {base}). No explanation."
            )
        }
        kind::IMAGE_POINT => format!(
            "This is a CAPTCHA image. {instruction} Reply with a JSON list of click coordinates as [x, y] in a 0-1000 normalized grid (x from the left edge, y from the top edge). No explanation."
        ),
        kind::CLICK_ORDER => format!(
            "This is a CAPTCHA image with numbered circles. {instruction} Reply with a JSON list of their centers as [x, y] in a 0-1000 normalized grid, in click order. No explanation."
        ),
        kind::SLIDER => {
            let mut width = puzzle.track_width;
            if width == 0 {
                width = puzzle.image_size_or_png().0;
            }
            if width > 0 {
                format!(
                    "This is a {width} pixel wide slide-to-verify CAPTCHA. A dark square sits at the left edge (x = 0) and an outlined square marks the gap. Estimate the gap's left edge x coordinate in pixels (0 to {width}). Reply with a JSON object {{\"offset\": N}}. No explanation."
                )
            } else {
                "This is a slide-to-verify CAPTCHA. A dark square sits at the left edge and an outlined square marks the gap. Reply with a JSON object {\"offset\": N} where N is the horizontal distance in pixels the dark square must be dragged to fill the gap. No explanation.".to_string()
            }
        }
        kind::ROTATE => "This image shows an arrow. Reply with a JSON object {\"tail\": [x, y], \"tip\": [x, y]} giving the tail (the plain end) and the tip (the pointed end) of the arrow in a 0-1000 normalized grid (x from the left edge, y from the top edge). No explanation.".to_string(),
        _ => {
            if instruction.is_empty() {
                TEXT_PROMPT.to_string()
            } else {
                instruction.to_string()
            }
        }
    }
}

/// The normalized coordinate grid the vision prompts ask for. Vision-language
/// models report positions on a 0-1000 grid, so the prompts ask in that space
/// and [`normalize_vision_answer`] converts the reply back to pixels.
pub const NORMALIZED_GRID: f64 = 1000.0;

/// Convert a vision model's normalized coordinates to pixels.
///
/// The point and click-order prompts ask for coordinates on a 0-1000 grid
/// because that is the space vision-language models report positions in; the
/// verifiers and the click targets work in pixels. The vision route's reply is
/// converted here using the puzzle's own geometry. Other kinds (the slider
/// prompt asks for pixels directly) and other routes pass through unchanged.
pub fn normalize_vision_answer(puzzle: &Puzzle, raw: &Value) -> Value {
    match puzzle.canonical_kind() {
        kind::IMAGE_POINT | kind::CLICK_ORDER => {
            let Some(points) = parse_points(raw) else {
                return raw.clone();
            };
            let (width, height) = puzzle.image_size_or_png();
            if width == 0 || height == 0 {
                return raw.clone();
            }
            let scaled: Vec<Value> = points
                .iter()
                .map(|(x, y)| {
                    let px = (*x as f64 * f64::from(width) / NORMALIZED_GRID).round() as i64;
                    let py = (*y as f64 * f64::from(height) / NORMALIZED_GRID).round() as i64;
                    serde_json::json!([px, py])
                })
                .collect();
            Value::Array(scaled)
        }
        kind::ROTATE => {
            let Some(Value::Object(object)) = extract_json(raw) else {
                return raw.clone();
            };
            let (Some(tail), Some(tip)) = (object.get("tail"), object.get("tip")) else {
                return raw.clone();
            };
            let pair = |value: &Value| -> Option<(f64, f64)> {
                let array = value.as_array()?;
                if array.len() != 2 {
                    return None;
                }
                Some((array[0].as_f64()?, array[1].as_f64()?))
            };
            let (Some((tail_x, tail_y)), Some((tip_x, tip_y))) = (pair(tail), pair(tip)) else {
                return raw.clone();
            };
            let (width, height) = puzzle.image_size_or_png();
            let (tx, ty, px, py) = if width > 0 && height > 0 {
                (
                    tail_x * f64::from(width) / NORMALIZED_GRID,
                    tail_y * f64::from(height) / NORMALIZED_GRID,
                    tip_x * f64::from(width) / NORMALIZED_GRID,
                    tip_y * f64::from(height) / NORMALIZED_GRID,
                )
            } else {
                (tail_x, tail_y, tip_x, tip_y)
            };
            let angle = (px - tx).atan2(-(py - ty)).to_degrees();
            let rounded = (angle * 100.0).round() / 100.0;
            serde_json::json!({ "angle": rounded })
        }
        _ => raw.clone(),
    }
}

// ── Vendor task mapping ──────────────────────────────────────────────────────

fn vendor_task_type(vendor: &str, kind: &str) -> Option<&'static str> {
    let table: &[(&str, &str)] = match vendor {
        "capsolver" => &[
            (kind::TEXT_IMAGE, "ImageToTextTask"),
            (kind::MATH, "ImageToTextTask"),
            (kind::NUMERIC, "ImageToTextTask"),
            (kind::RECAPTCHA_V2, "ReCaptchaV2TaskProxyLess"),
            (kind::RECAPTCHA_V3, "ReCaptchaV3TaskProxyLess"),
            (kind::HCAPTCHA, "HCaptchaTaskProxyLess"),
            (kind::TURNSTILE, "AntiTurnstileTaskProxyLess"),
            (kind::GEETEST, "GeeTestTaskProxyLess"),
            (kind::FUNCAPTCHA, "FunCaptchaTaskProxyLess"),
        ],
        "2captcha" => &[
            (kind::TEXT_IMAGE, "ImageToTextTask"),
            (kind::MATH, "ImageToTextTask"),
            (kind::NUMERIC, "ImageToTextTask"),
            (kind::RECAPTCHA_V2, "RecaptchaV2TaskProxyless"),
            (kind::RECAPTCHA_V3, "RecaptchaV3TaskProxyless"),
            (kind::HCAPTCHA, "HCaptchaTaskProxyless"),
            (kind::TURNSTILE, "TurnstileTaskProxyless"),
            (kind::GEETEST, "GeeTestTaskProxyless"),
            (kind::FUNCAPTCHA, "FunCaptchaTaskProxyless"),
        ],
        "anticaptcha" => &[
            (kind::TEXT_IMAGE, "ImageToTextTask"),
            (kind::MATH, "ImageToTextTask"),
            (kind::NUMERIC, "ImageToTextTask"),
            (kind::RECAPTCHA_V2, "RecaptchaV2TaskProxyless"),
            (kind::RECAPTCHA_V3, "RecaptchaV3TaskProxyless"),
            (kind::HCAPTCHA, "HCaptchaTaskProxyless"),
            (kind::TURNSTILE, "TurnstileTaskProxyless"),
            (kind::GEETEST, "GeeTestTaskProxyless"),
            (kind::FUNCAPTCHA, "FunCaptchaTaskProxyless"),
        ],
        _ => return None,
    };
    table
        .iter()
        .find(|(candidate, _)| *candidate == kind)
        .map(|(_, task)| *task)
}

fn widget_kind_for(puzzle: &Puzzle) -> Option<&'static str> {
    let canonical = puzzle.canonical_kind();
    if matches!(
        canonical,
        kind::RECAPTCHA_V2
            | kind::RECAPTCHA_V3
            | kind::HCAPTCHA
            | kind::TURNSTILE
            | kind::GEETEST
            | kind::FUNCAPTCHA
    ) {
        return Some(canonical);
    }
    if !puzzle.widget.is_empty() {
        let widget = puzzle_kind(&puzzle.widget);
        if matches!(
            widget,
            kind::RECAPTCHA_V2
                | kind::RECAPTCHA_V3
                | kind::HCAPTCHA
                | kind::TURNSTILE
                | kind::GEETEST
                | kind::FUNCAPTCHA
        ) {
            return Some(widget);
        }
    }
    None
}

/// Return `(task_type, params)` for a vendor, or `None` when the vendor has no
/// task for this kind (for example a standalone slider).
pub fn vendor_task(vendor: &str, puzzle: &Puzzle) -> Option<(String, Map<String, Value>)> {
    let vendor_key = vendor.trim().to_ascii_lowercase();
    let mut kind = puzzle.canonical_kind();
    if matches!(
        kind,
        kind::IMAGE_GRID | kind::IMAGE_POINT | kind::CLICK_ORDER | kind::SLIDER | kind::ROTATE
    ) {
        kind = widget_kind_for(puzzle)?;
    }
    let task_type = vendor_task_type(&vendor_key, kind)?;
    let mut params = Map::new();
    if matches!(kind, kind::TEXT_IMAGE | kind::MATH | kind::NUMERIC) {
        let image = puzzle.images.first()?;
        params.insert("body".to_string(), Value::String(base64_encode(image)));
        return Some((task_type.to_string(), params));
    }
    if puzzle.page_url.is_empty() || puzzle.site_key.is_empty() {
        return None;
    }
    params.insert(
        "websiteURL".to_string(),
        Value::String(puzzle.page_url.clone()),
    );
    if kind == kind::FUNCAPTCHA {
        params.insert(
            "websitePublicKey".to_string(),
            Value::String(puzzle.site_key.clone()),
        );
        if let Some(data) = puzzle.metadata.get("data") {
            params.insert("data".to_string(), data.clone());
        }
        if let Some(subdomain) = puzzle.metadata.get("funcaptchaApiJSSubdomain") {
            params.insert("funcaptchaApiJSSubdomain".to_string(), subdomain.clone());
        }
        return Some((task_type.to_string(), params));
    }
    params.insert(
        "websiteKey".to_string(),
        Value::String(puzzle.site_key.clone()),
    );
    match kind {
        kind::RECAPTCHA_V2 => {
            if puzzle.enterprise {
                let s = puzzle
                    .metadata
                    .get("s")
                    .cloned()
                    .unwrap_or_else(|| Value::String(String::new()));
                params.insert(
                    "enterprisePayload".to_string(),
                    serde_json::json!({ "s": s }),
                );
            }
            if puzzle
                .metadata
                .get("isInvisible")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                params.insert("isInvisible".to_string(), Value::Bool(true));
            }
        }
        kind::RECAPTCHA_V3 => {
            if !puzzle.action.is_empty() {
                params.insert(
                    "pageAction".to_string(),
                    Value::String(puzzle.action.clone()),
                );
            }
            if puzzle.min_score > 0.0 {
                params.insert("minScore".to_string(), Value::from(puzzle.min_score));
            }
            if puzzle.enterprise {
                let s = puzzle
                    .metadata
                    .get("s")
                    .cloned()
                    .unwrap_or_else(|| Value::String(String::new()));
                params.insert(
                    "enterprisePayload".to_string(),
                    serde_json::json!({ "s": s }),
                );
            }
        }
        kind::HCAPTCHA => {
            if puzzle.enterprise {
                let rqdata = puzzle
                    .metadata
                    .get("rqdata")
                    .cloned()
                    .unwrap_or_else(|| Value::String(String::new()));
                params.insert(
                    "enterprisePayload".to_string(),
                    serde_json::json!({ "rqdata": rqdata }),
                );
            }
        }
        kind::TURNSTILE => {
            let mut metadata = Map::new();
            if !puzzle.action.is_empty() {
                metadata.insert("action".to_string(), Value::String(puzzle.action.clone()));
            }
            if let Some(cdata) = puzzle.metadata.get("cdata") {
                metadata.insert("cdata".to_string(), cdata.clone());
            }
            if !metadata.is_empty() {
                params.insert("metadata".to_string(), Value::Object(metadata));
            }
        }
        kind::GEETEST => {
            if let Some(captcha_id) = puzzle.metadata.get("captchaId") {
                params.insert("captchaId".to_string(), captcha_id.clone());
                if let Some(risk_type) = puzzle.metadata.get("riskType") {
                    params.insert("riskType".to_string(), risk_type.clone());
                }
            } else {
                let gt = puzzle
                    .metadata
                    .get("gt")
                    .cloned()
                    .unwrap_or_else(|| Value::String(String::new()));
                let challenge = puzzle
                    .metadata
                    .get("challenge")
                    .cloned()
                    .unwrap_or_else(|| Value::String(String::new()));
                params.insert("gt".to_string(), gt);
                params.insert("challenge".to_string(), challenge);
            }
        }
        _ => {}
    }
    Some((task_type.to_string(), params))
}

fn base64_encode(data: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3f) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((triple >> 6) & 0x3f) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(triple & 0x3f) as usize] as char
        } else {
            '='
        });
    }
    out
}

// ── Router ───────────────────────────────────────────────────────────────────

/// Local OCR reader: image bytes to a text reading.
pub trait OcrReader {
    /// Read one image, or return `None` when the tier declines.
    fn read(&self, image: &[u8]) -> Option<String>;
}

/// Boxed future returned by the async solver traits so the router can hold
/// each route as a trait object.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Vision reader: prompt and image bytes to a raw model reply.
pub trait VisionReader {
    /// Ask the model to answer `prompt` about `image`.
    fn read<'a>(&'a self, prompt: &'a str, image: &'a [u8]) -> BoxFuture<'a, Option<String>>;
}

/// Vendor solver: task type and parameters to a vendor solution.
pub trait VendorSolver {
    /// Send one task and return its solution.
    fn solve<'a>(
        &'a self,
        task_type: &'a str,
        params: Map<String, Value>,
    ) -> BoxFuture<'a, Option<Value>>;
}

/// Extension solver: a browser-extension solver advertising one capability.
pub trait ExtensionSolver {
    /// The capability this solver advertises (`image_grid`, `slider`, ...).
    fn capability(&self) -> &str;
    /// Solve one puzzle, or return `None` when the solver declines.
    fn solve<'a>(&'a self, puzzle: &'a Puzzle) -> BoxFuture<'a, Option<Value>>;
}

/// Model confirmer: image and expected reading to agreement.
pub trait Confirmer {
    /// Ask the model to read the image independently and compare.
    fn confirm<'a>(&'a self, image: &'a [u8], expected: &'a str) -> BoxFuture<'a, Option<bool>>;
}

impl VendorSolver for TaskApi {
    fn solve<'a>(
        &'a self,
        task_type: &'a str,
        params: Map<String, Value>,
    ) -> BoxFuture<'a, Option<Value>> {
        Box::pin(async move { TaskApi::solve(self, task_type, params).await.ok() })
    }
}

impl VendorSolver for crate::dispatcher::CaptchaDispatcher {
    fn solve<'a>(
        &'a self,
        task_type: &'a str,
        params: Map<String, Value>,
    ) -> BoxFuture<'a, Option<Value>> {
        Box::pin(async move {
            crate::dispatcher::CaptchaDispatcher::solve(self, task_type, params).await
        })
    }
}

/// Executes a puzzle's route plan and returns the first verified answer.
pub struct PuzzleRouter<'a> {
    /// Local OCR reader.
    pub ocr: Option<&'a dyn OcrReader>,
    /// Local vision reader.
    pub vision: Option<&'a dyn VisionReader>,
    /// Vendor name and solver.
    pub vendor: Option<(&'a str, &'a dyn VendorSolver)>,
    /// Extension solver.
    pub extension: Option<&'a dyn ExtensionSolver>,
    /// Model confirmer for text readings.
    pub confirmer: Option<&'a dyn Confirmer>,
    /// Whether a text reading needs model confirmation.
    pub require_model: bool,
}

impl<'a> PuzzleRouter<'a> {
    /// Build a router with no routes configured.
    pub fn new() -> Self {
        PuzzleRouter {
            ocr: None,
            vision: None,
            vendor: None,
            extension: None,
            confirmer: None,
            require_model: false,
        }
    }

    /// Attach the local OCR reader.
    pub fn with_ocr(mut self, ocr: &'a dyn OcrReader) -> Self {
        self.ocr = Some(ocr);
        self
    }

    /// Attach the local vision reader.
    pub fn with_vision(mut self, vision: &'a dyn VisionReader) -> Self {
        self.vision = Some(vision);
        self
    }

    /// Attach the vendor solver.
    pub fn with_vendor(mut self, vendor: &'a str, solver: &'a dyn VendorSolver) -> Self {
        self.vendor = Some((vendor, solver));
        self
    }

    /// Attach the extension solver.
    pub fn with_extension(mut self, extension: &'a dyn ExtensionSolver) -> Self {
        self.extension = Some(extension);
        self
    }

    /// Attach the model confirmer.
    pub fn with_confirmer(mut self, confirmer: &'a dyn Confirmer) -> Self {
        self.confirmer = Some(confirmer);
        self
    }

    /// Require model confirmation for text readings.
    pub fn requiring_model(mut self, require: bool) -> Self {
        self.require_model = require;
        self
    }

    fn route_available(&self, route: Route, puzzle: &Puzzle) -> bool {
        match route {
            Route::LocalOcr => self.ocr.is_some() && !puzzle.images.is_empty(),
            Route::LocalVision => {
                self.vision.is_some() && (!puzzle.images.is_empty() || !puzzle.audio.is_empty())
            }
            Route::Vendor => self
                .vendor
                .is_some_and(|(vendor, _)| vendor_task(vendor, puzzle).is_some()),
            Route::Extension => match self.extension {
                Some(solver) => required_capability(puzzle.canonical_kind())
                    .is_some_and(|capability| solver.capability() == capability),
                None => false,
            },
            Route::Decline => false,
        }
    }

    async fn run_route(&self, route: Route, puzzle: &Puzzle) -> Option<Value> {
        match route {
            Route::LocalOcr => self
                .ocr
                .and_then(|reader| reader.read(puzzle.images.first()?))
                .map(Value::String),
            Route::LocalVision => match (self.vision, puzzle.images.first()) {
                (Some(reader), Some(image)) => {
                    let prompt = vision_prompt(puzzle);
                    reader.read(&prompt, image).await.map(Value::String)
                }
                _ => None,
            },
            Route::Vendor => match self.vendor {
                Some((vendor, solver)) => match vendor_task(vendor, puzzle) {
                    Some((task_type, params)) => solver.solve(&task_type, params).await,
                    None => None,
                },
                None => None,
            },
            Route::Extension => match self.extension {
                Some(solver) => solver.solve(puzzle).await,
                None => None,
            },
            Route::Decline => None,
        }
    }

    /// Run the puzzle's route plan and return the first verified answer.
    pub async fn solve(&self, puzzle: &Puzzle) -> PuzzleAnswer {
        let kind = puzzle.canonical_kind();
        let mut attempts: Vec<RouteAttempt> = Vec::new();
        for route in route_plan(kind) {
            if !self.route_available(route, puzzle) {
                continue;
            }
            let started = Instant::now();
            let raw = self.run_route(route, puzzle).await;
            let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
            let Some(raw) = raw else {
                attempts.push(RouteAttempt {
                    route,
                    ok: false,
                    detail: "no answer".to_string(),
                    elapsed_ms,
                });
                continue;
            };
            let raw = if route == Route::LocalVision {
                normalize_vision_answer(puzzle, &raw)
            } else {
                raw
            };
            let verification = verify_answer(puzzle, &raw);
            if !verification.ok {
                attempts.push(RouteAttempt {
                    route,
                    ok: false,
                    detail: verification.reason,
                    elapsed_ms,
                });
                continue;
            }
            if route == Route::LocalOcr
                && matches!(kind, kind::TEXT_IMAGE | kind::MATH | kind::NUMERIC)
            {
                let confirmed = if !self.require_model {
                    Some(true)
                } else {
                    match (self.confirmer, puzzle.images.first()) {
                        (Some(confirmer), Some(image)) => {
                            let expected = verification
                                .value
                                .as_ref()
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_string();
                            confirmer.confirm(image, &expected).await
                        }
                        _ => None,
                    }
                };
                if confirmed != Some(true) {
                    let detail = if confirmed == Some(false) {
                        "model disagreed"
                    } else {
                        "model unavailable"
                    };
                    attempts.push(RouteAttempt {
                        route,
                        ok: false,
                        detail: detail.to_string(),
                        elapsed_ms,
                    });
                    continue;
                }
            }
            attempts.push(RouteAttempt {
                route,
                ok: true,
                detail: verification.reason.clone(),
                elapsed_ms,
            });
            tracing::info!(
                "[PuzzleRouter] {kind} solved by {} ({}) in {:.0} ms",
                route.as_str(),
                verification.reason,
                elapsed_ms
            );
            return PuzzleAnswer {
                answer: verification.value,
                route,
                verified: true,
                reason: verification.reason,
                attempts,
            };
        }
        tracing::info!(
            "[PuzzleRouter] {kind} declined after {} route(s)",
            attempts.len()
        );
        PuzzleAnswer {
            answer: None,
            route: Route::Decline,
            verified: false,
            reason: "every route declined".to_string(),
            attempts,
        }
    }
}

impl Default for PuzzleRouter<'_> {
    fn default() -> Self {
        PuzzleRouter::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn png(width: u32, height: u32) -> Vec<u8> {
        let mut data = b"\x89PNG\r\n\x1a\n".to_vec();
        data.extend_from_slice(&13u32.to_be_bytes());
        data.extend_from_slice(b"IHDR");
        data.extend_from_slice(&width.to_be_bytes());
        data.extend_from_slice(&height.to_be_bytes());
        data.extend_from_slice(&[8, 2, 0, 0, 0, 0, 0, 0, 0]);
        data
    }

    #[test]
    fn aliases_resolve_to_canonical_kinds() {
        for (raw, expected) in [
            ("6char_alphanum", kind::TEXT_IMAGE),
            ("image_select", kind::TEXT_IMAGE),
            ("ImageToText", kind::TEXT_IMAGE),
            ("math", kind::MATH),
            ("numbers", kind::NUMERIC),
            ("grid", kind::IMAGE_GRID),
            ("recaptcha_grid", kind::IMAGE_GRID),
            ("click", kind::IMAGE_POINT),
            ("order", kind::CLICK_ORDER),
            ("jigsaw", kind::SLIDER),
            ("rotation", kind::ROTATE),
            ("audio", kind::AUDIO),
            ("recaptcha", kind::RECAPTCHA_V2),
            ("recaptcha_v3", kind::RECAPTCHA_V3),
            ("hcaptcha", kind::HCAPTCHA),
            ("cloudflare_turnstile", kind::TURNSTILE),
            ("geetest", kind::GEETEST),
            ("arkose", kind::FUNCAPTCHA),
            ("auto", kind::AUTO),
            ("something-new", kind::AUTO),
            ("", kind::AUTO),
        ] {
            assert_eq!(puzzle_kind(raw), expected, "{raw}");
        }
    }

    #[test]
    fn every_kind_has_a_route_plan() {
        for kind in ALL_KINDS {
            assert!(!route_plan(kind).is_empty(), "{kind}");
        }
    }

    #[test]
    fn route_plans_start_at_the_cheapest_route() {
        assert_eq!(
            route_plan(kind::TEXT_IMAGE),
            vec![
                Route::LocalOcr,
                Route::LocalVision,
                Route::Vendor,
                Route::Extension
            ]
        );
        assert_eq!(route_plan(kind::IMAGE_GRID)[0], Route::LocalVision);
        assert_eq!(route_plan(kind::SLIDER)[0], Route::LocalVision);
        assert_eq!(route_plan(kind::RECAPTCHA_V2)[0], Route::Vendor);
        assert_eq!(route_plan(kind::TURNSTILE)[0], Route::Vendor);
    }

    #[test]
    fn capabilities_match_the_solver_catalogue() {
        assert_eq!(required_capability(kind::TEXT_IMAGE), Some("image_text"));
        assert_eq!(required_capability(kind::NUMERIC), Some("numeric_text"));
        assert_eq!(required_capability(kind::IMAGE_GRID), Some("image_grid"));
        assert_eq!(required_capability(kind::IMAGE_POINT), Some("image_grid"));
        assert_eq!(required_capability(kind::SLIDER), Some("slider"));
        assert_eq!(required_capability(kind::RECAPTCHA_V2), Some("recaptcha"));
        assert_eq!(required_capability(kind::HCAPTCHA), Some("hcaptcha"));
        assert_eq!(required_capability(kind::TURNSTILE), Some("turnstile"));
        assert_eq!(required_capability(kind::GEETEST), None);
        assert_eq!(required_capability(kind::FUNCAPTCHA), None);
    }

    #[test]
    fn vendor_task_types_match_each_vendor_contract() {
        for (vendor, kind, task_type) in [
            ("capsolver", kind::TEXT_IMAGE, "ImageToTextTask"),
            ("capsolver", kind::RECAPTCHA_V2, "ReCaptchaV2TaskProxyLess"),
            ("capsolver", kind::RECAPTCHA_V3, "ReCaptchaV3TaskProxyLess"),
            ("capsolver", kind::HCAPTCHA, "HCaptchaTaskProxyLess"),
            ("capsolver", kind::TURNSTILE, "AntiTurnstileTaskProxyLess"),
            ("capsolver", kind::GEETEST, "GeeTestTaskProxyLess"),
            ("capsolver", kind::FUNCAPTCHA, "FunCaptchaTaskProxyLess"),
            ("2captcha", kind::RECAPTCHA_V2, "RecaptchaV2TaskProxyless"),
            ("2captcha", kind::RECAPTCHA_V3, "RecaptchaV3TaskProxyless"),
            ("2captcha", kind::HCAPTCHA, "HCaptchaTaskProxyless"),
            ("2captcha", kind::TURNSTILE, "TurnstileTaskProxyless"),
            ("2captcha", kind::GEETEST, "GeeTestTaskProxyless"),
            ("2captcha", kind::FUNCAPTCHA, "FunCaptchaTaskProxyless"),
            (
                "anticaptcha",
                kind::RECAPTCHA_V2,
                "RecaptchaV2TaskProxyless",
            ),
            ("anticaptcha", kind::TURNSTILE, "TurnstileTaskProxyless"),
            ("anticaptcha", kind::FUNCAPTCHA, "FunCaptchaTaskProxyless"),
        ] {
            let images = if matches!(kind, kind::TEXT_IMAGE | kind::MATH | kind::NUMERIC) {
                vec![b"png".to_vec()]
            } else {
                Vec::new()
            };
            let puzzle = Puzzle {
                kind: kind.to_string(),
                images,
                site_key: "site-key".to_string(),
                page_url: "https://example.com/login".to_string(),
                ..Puzzle::default()
            };
            let task = vendor_task(vendor, &puzzle);
            assert_eq!(
                task.map(|(task_type, _)| task_type),
                Some(task_type.to_string()),
                "{vendor}/{kind}"
            );
        }
    }

    #[test]
    fn image_text_task_carries_the_base64_body() {
        let puzzle = Puzzle::from_image(b"abc".to_vec(), kind::TEXT_IMAGE);
        let (task_type, params) = vendor_task("capsolver", &puzzle).expect("task");
        assert_eq!(task_type, "ImageToTextTask");
        assert_eq!(params["body"], json!("YWJj"));
    }

    #[test]
    fn widget_tasks_carry_the_page_url_and_site_key() {
        let puzzle = Puzzle::new(kind::RECAPTCHA_V2).with_site("key-1", "https://example.com");
        let (task_type, params) = vendor_task("capsolver", &puzzle).expect("task");
        assert_eq!(task_type, "ReCaptchaV2TaskProxyLess");
        assert_eq!(params["websiteURL"], json!("https://example.com"));
        assert_eq!(params["websiteKey"], json!("key-1"));
    }

    #[test]
    fn recaptcha_v3_carries_action_and_score() {
        let mut puzzle = Puzzle::new(kind::RECAPTCHA_V3).with_site("key-1", "https://example.com");
        puzzle.action = "login".to_string();
        puzzle.min_score = 0.7;
        let (_, params) = vendor_task("2captcha", &puzzle).expect("task");
        assert_eq!(params["pageAction"], json!("login"));
        assert_eq!(params["minScore"], json!(0.7));
    }

    #[test]
    fn turnstile_carries_its_metadata() {
        let mut puzzle = Puzzle::new(kind::TURNSTILE).with_site("0x4AAA", "https://example.com");
        puzzle.action = "login".to_string();
        puzzle = puzzle.with_metadata("cdata", json!("abc"));
        let (_, params) = vendor_task("capsolver", &puzzle).expect("task");
        assert_eq!(
            params["metadata"],
            json!({"action": "login", "cdata": "abc"})
        );
    }

    #[test]
    fn geetest_uses_gt_and_challenge_or_captcha_id() {
        let v3 = Puzzle::new(kind::GEETEST)
            .with_site("gt", "https://example.com")
            .with_metadata("gt", json!("gt-value"))
            .with_metadata("challenge", json!("challenge-value"));
        let (_, params) = vendor_task("capsolver", &v3).expect("task");
        assert_eq!(params["gt"], json!("gt-value"));
        assert_eq!(params["challenge"], json!("challenge-value"));

        let v4 = Puzzle::new(kind::GEETEST)
            .with_site("gt", "https://example.com")
            .with_metadata("captchaId", json!("captcha-id"))
            .with_metadata("riskType", json!("slide"));
        let (_, params) = vendor_task("capsolver", &v4).expect("task");
        assert_eq!(params["captchaId"], json!("captcha-id"));
        assert_eq!(params["riskType"], json!("slide"));
    }

    #[test]
    fn funcaptcha_sends_website_public_key() {
        let puzzle = Puzzle::new(kind::FUNCAPTCHA)
            .with_site("public-key", "https://example.com")
            .with_metadata("data", json!("blob"));
        let (_, params) = vendor_task("anticaptcha", &puzzle).expect("task");
        assert_eq!(params["websitePublicKey"], json!("public-key"));
        assert_eq!(params["data"], json!("blob"));
    }

    #[test]
    fn a_widget_without_its_parameters_has_no_vendor_task() {
        assert!(vendor_task("capsolver", &Puzzle::new(kind::RECAPTCHA_V2)).is_none());
        let mut half = Puzzle::new(kind::RECAPTCHA_V2);
        half.site_key = "k".to_string();
        assert!(vendor_task("capsolver", &half).is_none());
        assert!(vendor_task("capsolver", &Puzzle::new(kind::TEXT_IMAGE)).is_none());
        assert!(vendor_task(
            "mystery",
            &Puzzle::new(kind::RECAPTCHA_V2).with_site("k", "u")
        )
        .is_none());
    }

    #[test]
    fn a_standalone_visual_puzzle_has_no_vendor_task() {
        for kind in [
            kind::IMAGE_GRID,
            kind::IMAGE_POINT,
            kind::CLICK_ORDER,
            kind::SLIDER,
            kind::ROTATE,
        ] {
            let puzzle = Puzzle::new(kind).with_site("k", "https://example.com");
            assert!(vendor_task("capsolver", &puzzle).is_none(), "{kind}");
        }
    }

    #[test]
    fn a_grid_inside_a_widget_uses_the_widget_task() {
        let puzzle = Puzzle::new(kind::IMAGE_GRID)
            .with_site("site-key", "https://example.com")
            .with_widget(kind::RECAPTCHA_V2)
            .with_grid(3, 3, 0);
        let (task_type, params) = vendor_task("capsolver", &puzzle).expect("task");
        assert_eq!(task_type, "ReCaptchaV2TaskProxyLess");
        assert_eq!(params["websiteKey"], json!("site-key"));
    }

    #[test]
    fn png_dimensions_reads_the_ihdr_chunk() {
        assert_eq!(png_dimensions(&png(150, 50)), Some((150, 50)));
        assert_eq!(png_dimensions(&png(320, 240)), Some((320, 240)));
        assert_eq!(png_dimensions(b""), None);
        assert_eq!(png_dimensions(b"not a png at all, really not"), None);
    }

    #[test]
    fn evaluate_arithmetic_handles_precedence_and_parentheses() {
        for (expression, expected) in [
            ("3 + 4", 7),
            ("10 - 3", 7),
            ("6 * 7", 42),
            ("8 / 2", 4),
            ("2 + 3 * 4", 14),
            ("(2 + 3) * 4", 20),
            ("7 - 2 - 1", 4),
            ("-5 + 9", 4),
            ("3 x 4", 12),
            ("12 ÷ 4", 3),
        ] {
            assert_eq!(
                evaluate_arithmetic(expression),
                Some(expected),
                "{expression}"
            );
        }
    }

    #[test]
    fn evaluate_arithmetic_rejects_what_it_cannot_prove() {
        for expression in ["", "7 / 2", "4 / 0", "2 +", "(2 + 3", "abc", "2 ^ 3"] {
            assert_eq!(evaluate_arithmetic(expression), None, "{expression}");
        }
    }

    #[test]
    fn extract_arithmetic_expression_finds_the_prompt_expression() {
        assert_eq!(
            extract_arithmetic_expression("3 + 4 = ?"),
            Some("3 + 4".to_string())
        );
        assert_eq!(
            extract_arithmetic_expression("What is 7 × 6?"),
            Some("7 * 6".to_string())
        );
        assert_eq!(
            extract_arithmetic_expression("12 - 5"),
            Some("12 - 5".to_string())
        );
        assert_eq!(extract_arithmetic_expression("Type the characters"), None);
        assert_eq!(extract_arithmetic_expression(""), None);
    }

    #[test]
    fn text_verifier_accepts_a_clean_reading() {
        let puzzle = Puzzle::new(kind::TEXT_IMAGE).with_expected_length(5);
        let result = verify_answer(&puzzle, &json!(" K7-XQ2 "));
        assert!(result.ok);
        assert_eq!(result.value, Some(json!("K7XQ2")));
    }

    #[test]
    fn text_verifier_rejects_wrong_length_charset_and_rejected_answers() {
        let puzzle = Puzzle::new(kind::TEXT_IMAGE).with_expected_length(5);
        assert!(!verify_answer(&puzzle, &json!("K7XQ")).ok);
        assert!(!verify_answer(&puzzle, &json!("")).ok);
        assert!(!verify_answer(&puzzle, &json!("K7XQ2EXTRA")).ok);

        let digits = Puzzle::new(kind::TEXT_IMAGE).with_charset("0123456789");
        assert!(verify_answer(&digits, &json!("12345")).ok);
        assert!(!verify_answer(&digits, &json!("12A45")).ok);

        let rejected = Puzzle::new(kind::TEXT_IMAGE).with_previous(vec!["k7xq2".to_string()]);
        assert!(!verify_answer(&rejected, &json!("K7XQ2")).ok);
    }

    #[test]
    fn math_verifier_checks_the_arithmetic() {
        let puzzle = Puzzle::new(kind::MATH).with_prompt("3 + 4 = ?");
        assert!(verify_answer(&puzzle, &json!("7")).ok);
        assert!(!verify_answer(&puzzle, &json!("8")).ok);
        assert!(!verify_answer(&puzzle, &json!("seven")).ok);
        assert!(!verify_answer(&puzzle, &json!("")).ok);
    }

    #[test]
    fn math_verifier_evaluates_an_expression_reading() {
        let puzzle = Puzzle::new(kind::MATH).with_prompt("3 + 4 = ?");
        let result = verify_answer(&puzzle, &json!("3 + 4 = ?"));
        assert!(result.ok);
        assert_eq!(result.value, Some(json!("7")));
        assert!(!verify_answer(&puzzle, &json!("3 + 5 = ?")).ok);
        assert!(!verify_answer(&puzzle, &json!("3 +")).ok);
    }

    #[test]
    fn math_verifier_without_an_expression_accepts_digits_and_expressions() {
        let puzzle = Puzzle::new(kind::MATH).with_prompt("Enter the result");
        assert!(verify_answer(&puzzle, &json!("42")).ok);
        assert_eq!(
            verify_answer(&puzzle, &json!("4x2")).value,
            Some(json!("8"))
        );
        assert!(!verify_answer(&puzzle, &json!("4x")).ok);
    }

    #[test]
    fn numeric_verifier_accepts_digits_only() {
        let puzzle = Puzzle::new(kind::NUMERIC).with_expected_length(4);
        assert!(verify_answer(&puzzle, &json!(" 4821 ")).ok);
        assert!(!verify_answer(&puzzle, &json!("482")).ok);
        assert!(!verify_answer(&puzzle, &json!("48a1")).ok);
    }

    #[test]
    fn grid_verifier_accepts_indices_inside_the_grid() {
        let puzzle = Puzzle::new(kind::IMAGE_GRID)
            .with_grid(3, 3, 0)
            .with_expected_count(3);
        let result = verify_answer(&puzzle, &json!("[0, 4, 8]"));
        assert!(result.ok);
        assert_eq!(result.value, Some(json!([0, 4, 8])));
        assert_eq!(
            verify_answer(&puzzle, &json!("0, 4, 8")).value,
            Some(json!([0, 4, 8]))
        );
        assert_eq!(
            verify_answer(&puzzle, &json!({"indices": [0, 4, 8]})).value,
            Some(json!([0, 4, 8]))
        );
    }

    #[test]
    fn grid_verifier_rejects_out_of_range_duplicates_and_wrong_count() {
        let puzzle = Puzzle::new(kind::IMAGE_GRID)
            .with_grid(3, 3, 0)
            .with_expected_count(3);
        assert!(!verify_answer(&puzzle, &json!("[0, 4, 9]")).ok);
        assert!(!verify_answer(&puzzle, &json!("[0, 4, 4]")).ok);
        assert!(!verify_answer(&puzzle, &json!("[0, 4]")).ok);
        assert!(!verify_answer(&puzzle, &json!("[]")).ok);
        assert!(!verify_answer(&puzzle, &json!("no idea")).ok);
    }

    #[test]
    fn grid_verifier_honours_a_one_based_prompt() {
        let puzzle = Puzzle::new(kind::IMAGE_GRID)
            .with_grid(2, 2, 1)
            .with_expected_count(2);
        let result = verify_answer(&puzzle, &json!("[1, 4]"));
        assert!(result.ok);
        assert_eq!(result.value, Some(json!([0, 3])));
        assert!(!verify_answer(&puzzle, &json!("[0, 3]")).ok);
    }

    #[test]
    fn grid_verifier_needs_a_grid_size() {
        let puzzle = Puzzle::new(kind::IMAGE_GRID);
        assert!(!verify_answer(&puzzle, &json!("[0]")).ok);
    }

    #[test]
    fn point_verifier_accepts_points_inside_the_image() {
        let puzzle = Puzzle::from_image(png(150, 50), kind::IMAGE_POINT).with_expected_count(2);
        let result = verify_answer(&puzzle, &json!("[[10, 20], [140, 49]]"));
        assert!(result.ok);
        assert_eq!(result.value, Some(json!([[10, 20], [140, 49]])));
        let single = Puzzle::from_image(png(150, 50), kind::IMAGE_POINT).with_expected_count(1);
        assert_eq!(
            verify_answer(&single, &json!({"points": [{"x": 5, "y": 6}]})).value,
            Some(json!([[5, 6]]))
        );
        assert_eq!(
            verify_answer(&puzzle, &json!("(10, 20), (30, 40)")).value,
            Some(json!([[10, 20], [30, 40]]))
        );
    }

    #[test]
    fn point_verifier_rejects_points_outside_the_image_and_duplicates() {
        let puzzle = Puzzle::from_image(png(150, 50), kind::IMAGE_POINT).with_expected_count(2);
        assert!(!verify_answer(&puzzle, &json!("[[150, 20], [10, 10]]")).ok);
        assert!(!verify_answer(&puzzle, &json!("[[10, 20], [10, 21]]")).ok);
        assert!(!verify_answer(&puzzle, &json!("[[10, 20]]")).ok);
        assert!(!verify_answer(&puzzle, &json!("[]")).ok);
    }

    #[test]
    fn point_verifier_needs_the_image_size() {
        let puzzle = Puzzle::new(kind::IMAGE_POINT).with_expected_count(1);
        assert!(!verify_answer(&puzzle, &json!("[[10, 20]]")).ok);
    }

    #[test]
    fn click_order_verifier_preserves_the_order() {
        let puzzle = Puzzle::new(kind::CLICK_ORDER)
            .with_grid(2, 3, 0)
            .with_expected_count(3);
        let result = verify_answer(&puzzle, &json!("[4, 0, 2]"));
        assert!(result.ok);
        assert_eq!(result.value, Some(json!([4, 0, 2])));
        assert!(!verify_answer(&puzzle, &json!("[4, 4, 0]")).ok);
        assert!(!verify_answer(&puzzle, &json!("[4, 0]")).ok);
        assert!(!verify_answer(&puzzle, &json!("[4, 0, 6]")).ok);
    }

    #[test]
    fn click_order_verifier_bounds_indices_without_a_grid() {
        let puzzle = Puzzle::new(kind::CLICK_ORDER).with_expected_count(3);
        assert!(verify_answer(&puzzle, &json!("[1, 0, 2]")).ok);
        assert!(!verify_answer(&puzzle, &json!("[1, 4, 0]")).ok);
        assert!(!verify_answer(&puzzle, &json!("[1, 4, 0, -1000]")).ok);
        assert!(!verify_answer(&puzzle, &json!("[-1, 0, 2]")).ok);
    }

    #[test]
    fn click_order_verifier_accepts_points() {
        let puzzle = Puzzle::from_image(png(100, 100), kind::CLICK_ORDER).with_expected_count(2);
        let result = verify_answer(&puzzle, &json!("[[10, 10], [90, 90]]"));
        assert!(result.ok);
        assert_eq!(result.value, Some(json!([[10, 10], [90, 90]])));
        assert!(!verify_answer(&puzzle, &json!("[[10, 10], [10, 11]]")).ok);
    }

    #[test]
    fn slider_verifier_checks_the_offset() {
        let puzzle = Puzzle::new(kind::SLIDER).with_track_width(300);
        assert_eq!(
            verify_answer(&puzzle, &json!({"offset": 120})).value,
            Some(json!(120))
        );
        assert_eq!(
            verify_answer(&puzzle, &json!("120")).value,
            Some(json!(120))
        );
        assert_eq!(
            verify_answer(&puzzle, &json!("offset: 120")).value,
            Some(json!(120))
        );
        assert!(!verify_answer(&puzzle, &json!({"offset": 0})).ok);
        assert!(!verify_answer(&puzzle, &json!({"offset": -5})).ok);
        assert!(!verify_answer(&puzzle, &json!({"offset": 301})).ok);
        assert!(!verify_answer(&puzzle, &json!({"offset": 300})).ok);
        assert!(!verify_answer(&puzzle, &json!("no offset")).ok);
    }

    #[test]
    fn slider_verifier_falls_back_to_the_image_width() {
        let puzzle = Puzzle::from_image(png(200, 60), kind::SLIDER);
        assert!(verify_answer(&puzzle, &json!({"offset": 150})).ok);
        assert!(!verify_answer(&puzzle, &json!({"offset": 250})).ok);
    }

    #[test]
    fn rotate_verifier_normalizes_the_angle() {
        let puzzle = Puzzle::new(kind::ROTATE);
        assert_eq!(
            verify_answer(&puzzle, &json!({"angle": 90})).value,
            Some(json!(90.0))
        );
        assert_eq!(
            verify_answer(&puzzle, &json!({"angle": -45})).value,
            Some(json!(-45.0))
        );
        assert_eq!(
            verify_answer(&puzzle, &json!({"angle": 370})).value,
            Some(json!(10.0))
        );
        assert!(!verify_answer(&puzzle, &json!({"angle": 0})).ok);
        assert!(!verify_answer(&puzzle, &json!({"angle": 360})).ok);
        assert!(!verify_answer(&puzzle, &json!("upright")).ok);
    }

    #[test]
    fn audio_verifier_checks_the_transcript() {
        let puzzle = Puzzle::new(kind::AUDIO);
        assert_eq!(
            verify_answer(&puzzle, &json!("hello world")).value,
            Some(json!("helloworld"))
        );
        assert!(!verify_answer(&puzzle, &json!("")).ok);
        assert!(!verify_answer(&puzzle, &json!("x".repeat(30))).ok);
    }

    #[test]
    fn token_verifiers_check_prefix_and_length() {
        let recaptcha = Puzzle::new(kind::RECAPTCHA_V2);
        assert!(verify_answer(&recaptcha, &json!(format!("03A{}", "x".repeat(100)))).ok);
        assert!(!verify_answer(&recaptcha, &json!("short")).ok);
        assert!(!verify_answer(&recaptcha, &json!(format!("zzz{}", "x".repeat(100)))).ok);
        assert!(
            verify_answer(
                &recaptcha,
                &json!({"gRecaptchaResponse": format!("03A{}", "x".repeat(100))})
            )
            .ok
        );

        let hcaptcha = Puzzle::new(kind::HCAPTCHA);
        assert!(verify_answer(&hcaptcha, &json!(format!("P1_{}", "x".repeat(80)))).ok);
        assert!(verify_answer(&hcaptcha, &json!(format!("E0_{}", "x".repeat(80)))).ok);
        assert!(!verify_answer(&hcaptcha, &json!(format!("03A{}", "x".repeat(80)))).ok);

        let turnstile = Puzzle::new(kind::TURNSTILE);
        assert!(verify_answer(&turnstile, &json!(format!("0.{}", "x".repeat(100)))).ok);
        assert!(!verify_answer(&turnstile, &json!(format!("03A{}", "x".repeat(100)))).ok);

        let funcaptcha = Puzzle::new(kind::FUNCAPTCHA);
        assert!(verify_answer(&funcaptcha, &json!("x".repeat(30))).ok);
        assert!(!verify_answer(&funcaptcha, &json!("short")).ok);
    }

    #[test]
    fn geetest_verifier_accepts_v3_and_v4_solutions() {
        let puzzle = Puzzle::new(kind::GEETEST);
        let v3 = json!({"geetest_challenge": "c", "geetest_validate": "v", "geetest_seccode": "s"});
        assert!(verify_answer(&puzzle, &v3).ok);
        assert_eq!(verify_answer(&puzzle, &v3).value, Some(v3));
        let v4 =
            json!({"lot_number": "l", "captcha_output": "o", "pass_token": "t", "gen_time": "g"});
        assert!(verify_answer(&puzzle, &v4).ok);
        assert!(!verify_answer(&puzzle, &json!({"geetest_challenge": "c"})).ok);
        assert!(!verify_answer(&puzzle, &json!("not an object")).ok);
    }

    #[test]
    fn auto_accepts_any_text_like_answer() {
        let puzzle = Puzzle::new(kind::AUTO);
        assert!(verify_answer(&puzzle, &json!("K7XQ2")).ok);
        assert!(!verify_answer(&puzzle, &json!("")).ok);
    }

    #[test]
    fn vision_prompts_carry_the_instruction_and_the_shape() {
        let grid = Puzzle::new(kind::IMAGE_GRID)
            .with_prompt("Select all buses")
            .with_grid(3, 3, 0);
        let prompt = vision_prompt(&grid);
        assert!(prompt.contains("Select all buses"));
        assert!(prompt.contains("3x3"));
        assert!(prompt.contains("JSON list"));
        assert!(!prompt.contains("for example"));

        let point = Puzzle::new(kind::IMAGE_POINT).with_prompt("Click the cat");
        assert!(vision_prompt(&point).contains("Click the cat"));
        assert!(vision_prompt(&point).contains("[x, y]"));
        assert!(vision_prompt(&point).contains("0-1000"));
        assert!(!vision_prompt(&point).contains("for example"));

        let order = Puzzle::new(kind::CLICK_ORDER).with_prompt("Click the circles in order.");
        assert!(vision_prompt(&order).contains("0-1000"));
        assert!(vision_prompt(&order).contains("click order"));

        assert!(vision_prompt(&Puzzle::new(kind::SLIDER)).contains("\"offset\""));
        assert!(vision_prompt(&Puzzle::new(kind::SLIDER)).contains("pixels"));
        assert!(
            vision_prompt(&Puzzle::new(kind::SLIDER).with_track_width(400))
                .contains("400 pixel wide")
        );
        assert!(
            vision_prompt(&Puzzle::from_image(png(300, 60), kind::SLIDER))
                .contains("300 pixel wide")
        );
        assert!(vision_prompt(&Puzzle::new(kind::ROTATE)).contains("\"tail\""));
        assert!(vision_prompt(&Puzzle::new(kind::ROTATE)).contains("\"tip\""));
        assert!(vision_prompt(&Puzzle::new(kind::ROTATE)).contains("0-1000"));
        assert!(vision_prompt(&Puzzle::new(kind::MATH)).contains("arithmetic"));
        assert!(vision_prompt(&Puzzle::new(kind::NUMERIC)).contains("number"));
    }

    #[test]
    fn normalize_vision_answer_scales_normalized_coordinates_to_pixels() {
        let point = Puzzle::from_image(png(300, 200), kind::IMAGE_POINT);
        assert_eq!(
            normalize_vision_answer(&point, &json!("[[500, 500]]")),
            json!([[150, 100]])
        );
        assert_eq!(
            normalize_vision_answer(&point, &json!({"points": [[1000, 1000]]})),
            json!([[300, 200]])
        );
        assert_eq!(
            normalize_vision_answer(&point, &json!("no points")),
            json!("no points")
        );

        let order = Puzzle::from_image(png(400, 200), kind::CLICK_ORDER);
        assert_eq!(
            normalize_vision_answer(&order, &json!("[[250, 250], [750, 750]]")),
            json!([[100, 50], [300, 150]])
        );
        assert_eq!(
            normalize_vision_answer(&order, &json!("[2, 0, 1]")),
            json!("[2, 0, 1]")
        );

        let slider = Puzzle::from_image(png(300, 60), kind::SLIDER).with_track_width(300);
        assert_eq!(
            normalize_vision_answer(&slider, &json!({"offset": 87})),
            json!({"offset": 87})
        );

        let rotate = Puzzle::from_image(png(200, 200), kind::ROTATE);
        assert_eq!(
            normalize_vision_answer(&rotate, &json!({"tail": [500, 500], "tip": [1000, 500]})),
            json!({"angle": 90.0})
        );
        assert_eq!(
            normalize_vision_answer(&rotate, &json!({"tail": [500, 500], "tip": [500, 0]})),
            json!({"angle": 0.0})
        );
        assert_eq!(
            normalize_vision_answer(&rotate, &json!({"angle": -45})),
            json!({"angle": -45})
        );
        assert_eq!(
            normalize_vision_answer(&rotate, &json!("upright")),
            json!("upright")
        );

        let grid = Puzzle::from_image(png(300, 300), kind::IMAGE_GRID).with_grid(3, 3, 0);
        assert_eq!(
            normalize_vision_answer(&grid, &json!("[0, 4, 8]")),
            json!("[0, 4, 8]")
        );
    }

    #[test]
    fn parse_points_accepts_pointing_objects_and_orders_by_label() {
        let raw = json!([
            {"point_2d": [300, 400], "label": "2"},
            {"point_2d": [100, 200], "label": "1"}
        ]);
        assert_eq!(parse_points(&raw), Some(vec![(100, 200), (300, 400)]));
        assert_eq!(
            parse_points(&json!([{"point": [10, 20]}])),
            Some(vec![(10, 20)])
        );
    }

    // ── Router ──────────────────────────────────────────────────────────────

    struct FixedOcr(Option<&'static str>);

    impl OcrReader for FixedOcr {
        fn read(&self, _image: &[u8]) -> Option<String> {
            self.0.map(str::to_string)
        }
    }

    struct FixedVision(Option<&'static str>);

    impl VisionReader for FixedVision {
        fn read<'a>(&'a self, _prompt: &'a str, _image: &'a [u8]) -> BoxFuture<'a, Option<String>> {
            let value = self.0.map(str::to_string);
            Box::pin(async move { value })
        }
    }

    struct FixedVendor(Option<Value>);

    impl VendorSolver for FixedVendor {
        fn solve<'a>(
            &'a self,
            _task_type: &'a str,
            _params: Map<String, Value>,
        ) -> BoxFuture<'a, Option<Value>> {
            let value = self.0.clone();
            Box::pin(async move { value })
        }
    }

    struct FixedExtension {
        capability: &'static str,
        answer: Option<Value>,
    }

    impl ExtensionSolver for FixedExtension {
        fn capability(&self) -> &str {
            self.capability
        }

        fn solve<'a>(&'a self, _puzzle: &'a Puzzle) -> BoxFuture<'a, Option<Value>> {
            let value = self.answer.clone();
            Box::pin(async move { value })
        }
    }

    struct FixedConfirmer(Option<bool>);

    impl Confirmer for FixedConfirmer {
        fn confirm<'a>(
            &'a self,
            _image: &'a [u8],
            _expected: &'a str,
        ) -> BoxFuture<'a, Option<bool>> {
            let value = self.0;
            Box::pin(async move { value })
        }
    }

    #[tokio::test]
    async fn the_router_returns_the_first_verified_route() {
        let ocr = FixedOcr(Some("K7XQ2"));
        let vision = FixedVision(Some("WRONG"));
        let router = PuzzleRouter::new().with_ocr(&ocr).with_vision(&vision);
        let answer = router
            .solve(&Puzzle::from_image(b"png".to_vec(), kind::TEXT_IMAGE))
            .await;
        assert!(answer.solved());
        assert_eq!(answer.route, Route::LocalOcr);
        assert_eq!(answer.answer, Some(json!("K7XQ2")));
        assert_eq!(answer.attempts.len(), 1);
        assert!(answer.attempts[0].ok);
    }

    #[tokio::test]
    async fn the_router_falls_through_to_the_vision_model() {
        let ocr = FixedOcr(None);
        let vision = FixedVision(Some("K7XQ2"));
        let router = PuzzleRouter::new().with_ocr(&ocr).with_vision(&vision);
        let answer = router
            .solve(&Puzzle::from_image(b"png".to_vec(), kind::TEXT_IMAGE))
            .await;
        assert_eq!(answer.route, Route::LocalVision);
        assert_eq!(answer.answer, Some(json!("K7XQ2")));
        assert_eq!(answer.attempts.len(), 2);
        assert!(!answer.attempts[0].ok);
    }

    #[tokio::test]
    async fn the_router_falls_through_to_the_vendor() {
        let vision = FixedVision(Some("not a token"));
        let vendor = FixedVendor(Some(json!(format!("03A{}", "x".repeat(100)))));
        let router = PuzzleRouter::new()
            .with_vision(&vision)
            .with_vendor("capsolver", &vendor);
        let puzzle = Puzzle::new(kind::RECAPTCHA_V2).with_site("site-key", "https://example.com");
        let answer = router.solve(&puzzle).await;
        assert_eq!(answer.route, Route::Vendor);
        assert!(answer.solved());
    }

    #[tokio::test]
    async fn the_router_uses_the_extension_solver_when_its_capability_matches() {
        let vision = FixedVision(Some("no idea"));
        let extension = FixedExtension {
            capability: "image_grid",
            answer: Some(json!([0, 4, 8])),
        };
        let router = PuzzleRouter::new()
            .with_vision(&vision)
            .with_extension(&extension);
        let puzzle = Puzzle::new(kind::IMAGE_GRID)
            .with_grid(3, 3, 0)
            .with_expected_count(3);
        let answer = router.solve(&puzzle).await;
        assert_eq!(answer.route, Route::Extension);
        assert_eq!(answer.answer, Some(json!([0, 4, 8])));
    }

    #[tokio::test]
    async fn the_router_skips_an_extension_with_the_wrong_capability() {
        let vision = FixedVision(None);
        let extension = FixedExtension {
            capability: "slider",
            answer: Some(json!("120")),
        };
        let router = PuzzleRouter::new()
            .with_vision(&vision)
            .with_extension(&extension);
        let puzzle = Puzzle::new(kind::IMAGE_GRID)
            .with_grid(3, 3, 0)
            .with_expected_count(3);
        let answer = router.solve(&puzzle).await;
        assert_eq!(answer.route, Route::Decline);
        assert!(!answer.solved());
    }

    #[tokio::test]
    async fn every_route_declining_returns_a_decline() {
        let ocr = FixedOcr(None);
        let vision = FixedVision(None);
        let vendor = FixedVendor(None);
        let router = PuzzleRouter::new()
            .with_ocr(&ocr)
            .with_vision(&vision)
            .with_vendor("capsolver", &vendor);
        let answer = router
            .solve(&Puzzle::from_image(b"png".to_vec(), kind::TEXT_IMAGE))
            .await;
        assert!(!answer.solved());
        assert_eq!(answer.route, Route::Decline);
        assert_eq!(answer.attempts.len(), 3);
    }

    #[tokio::test]
    async fn model_confirmation_gates_the_ocr_route() {
        let puzzle = Puzzle::from_image(b"png".to_vec(), kind::TEXT_IMAGE);
        let ocr = FixedOcr(Some("K7XQ2"));
        let vision = FixedVision(Some("K7XQ2"));

        let disagreeing = FixedConfirmer(Some(false));
        let router = PuzzleRouter::new()
            .with_ocr(&ocr)
            .with_vision(&vision)
            .with_confirmer(&disagreeing)
            .requiring_model(true);
        let answer = router.solve(&puzzle).await;
        assert_eq!(answer.route, Route::LocalVision);
        assert_eq!(answer.attempts[0].detail, "model disagreed");

        let agreeing = FixedConfirmer(Some(true));
        let router = PuzzleRouter::new()
            .with_ocr(&ocr)
            .with_confirmer(&agreeing)
            .requiring_model(true);
        assert_eq!(router.solve(&puzzle).await.route, Route::LocalOcr);

        let unavailable = FixedConfirmer(None);
        let router = PuzzleRouter::new()
            .with_ocr(&ocr)
            .with_confirmer(&unavailable)
            .requiring_model(true);
        assert_eq!(router.solve(&puzzle).await.route, Route::Decline);
    }

    #[tokio::test]
    async fn the_router_rejects_a_rejected_answer_and_takes_the_next_route() {
        let ocr = FixedOcr(Some("K7XQ2"));
        let vision = FixedVision(Some("A9BD4"));
        let router = PuzzleRouter::new().with_ocr(&ocr).with_vision(&vision);
        let puzzle = Puzzle::from_image(b"png".to_vec(), kind::TEXT_IMAGE)
            .with_previous(vec!["K7XQ2".to_string()]);
        let answer = router.solve(&puzzle).await;
        assert_eq!(answer.route, Route::LocalVision);
        assert_eq!(answer.answer, Some(json!("A9BD4")));
    }

    #[tokio::test]
    async fn the_router_solves_a_grid_through_the_vision_model() {
        let vision = FixedVision(Some(r#"{"indices": [0, 4, 8]}"#));
        let router = PuzzleRouter::new().with_vision(&vision);
        let puzzle = Puzzle::from_image(png(300, 300), kind::IMAGE_GRID)
            .with_prompt("Select all buses")
            .with_grid(3, 3, 0)
            .with_expected_count(3);
        let answer = router.solve(&puzzle).await;
        assert_eq!(answer.route, Route::LocalVision);
        assert_eq!(answer.answer, Some(json!([0, 4, 8])));
    }

    #[tokio::test]
    async fn the_router_declines_a_grid_the_model_got_wrong() {
        let vision = FixedVision(Some("[0, 4, 99]"));
        let router = PuzzleRouter::new().with_vision(&vision);
        let puzzle = Puzzle::from_image(png(300, 300), kind::IMAGE_GRID)
            .with_grid(3, 3, 0)
            .with_expected_count(3);
        let answer = router.solve(&puzzle).await;
        assert_eq!(answer.route, Route::Decline);
        assert!(answer.attempts[0].detail.contains("outside the grid"));
    }

    #[tokio::test]
    async fn the_router_solves_a_slider_and_a_rotate_puzzle() {
        let slider_vision = FixedVision(Some(r#"{"offset": 87}"#));
        let router = PuzzleRouter::new().with_vision(&slider_vision);
        let answer = router
            .solve(&Puzzle::from_image(png(300, 60), kind::SLIDER).with_track_width(300))
            .await;
        assert_eq!(answer.answer, Some(json!(87)));

        let rotate_vision = FixedVision(Some(r#"{"angle": -90}"#));
        let router = PuzzleRouter::new().with_vision(&rotate_vision);
        let answer = router
            .solve(&Puzzle::from_image(png(200, 200), kind::ROTATE))
            .await;
        assert_eq!(answer.answer, Some(json!(-90.0)));
    }

    #[tokio::test]
    async fn the_router_scales_a_vision_point_answer_to_pixels() {
        let vision = FixedVision(Some("[[500, 500]]"));
        let router = PuzzleRouter::new().with_vision(&vision);
        let puzzle = Puzzle::from_image(png(300, 200), kind::IMAGE_POINT)
            .with_prompt("Click the star.")
            .with_expected_count(1);
        let answer = router.solve(&puzzle).await;
        assert_eq!(answer.route, Route::LocalVision);
        assert_eq!(answer.answer, Some(json!([[150, 100]])));
    }

    #[tokio::test]
    async fn the_dispatcher_is_a_vendor_solver() {
        use crate::dispatcher::CaptchaDispatcher;
        use crate::providers::test_support::{fast_polling, scripted_server};
        use uc_core::config::CaptchaService;

        let solution: &'static str = Box::leak(
            format!(
                r#"{{"errorId":0,"status":"ready","solution":{{"gRecaptchaResponse":"03A{}"}}}}"#,
                "x".repeat(100)
            )
            .into_boxed_str(),
        );
        let (base_url, _captured, handle) =
            scripted_server(vec![r#"{"errorId":0,"taskId":"task-1"}"#, solution]).await;
        let (interval, attempts) = fast_polling(4);
        let api = TaskApi::with_client(reqwest::Client::new(), "key-123", base_url)
            .with_polling(interval, attempts);
        let dispatcher = CaptchaDispatcher::from_task_api(CaptchaService::Capsolver, api);
        let router = PuzzleRouter::new().with_vendor("capsolver", &dispatcher);
        let puzzle = Puzzle::new(kind::RECAPTCHA_V2).with_site("site-key", "https://example.com");
        let answer = router.solve(&puzzle).await;
        handle.await.expect("server task");
        assert_eq!(answer.route, Route::Vendor);
        assert!(answer.solved());
        assert_eq!(
            answer.answer,
            Some(json!(format!("03A{}", "x".repeat(100))))
        );
    }

    #[tokio::test]
    async fn the_router_solves_a_math_puzzle_and_rejects_a_wrong_sum() {
        let good = FixedOcr(Some("7"));
        let router = PuzzleRouter::new().with_ocr(&good);
        let puzzle = Puzzle::from_image(b"png".to_vec(), kind::MATH).with_prompt("3 + 4 = ?");
        let answer = router.solve(&puzzle).await;
        assert_eq!(answer.route, Route::LocalOcr);
        assert_eq!(answer.answer, Some(json!("7")));

        let bad = FixedOcr(Some("8"));
        let router = PuzzleRouter::new().with_ocr(&bad);
        let answer = router.solve(&puzzle).await;
        assert_eq!(answer.route, Route::Decline);
        assert!(answer.attempts[0].detail.contains("8 != 7"));
    }
}
