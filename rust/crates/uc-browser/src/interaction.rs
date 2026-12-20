//! Human input modelling: Bézier mouse paths and persona-driven typing.
//!
//! Port of the typed-input half of `human_jitter.py`:
//!
//! * `bezier_curve` / `bezier_curve_with_easing` — cubic Bézier sampling with
//!   the Python easing default `sin(u·π/2)`.
//! * `_generate_typing_operations` — word-level typo injection using the QWERTY
//!   adjacency map, an inter-keystroke pause, a backspace, and the corrected
//!   character.
//! * `human_typing` — WPM variance (50–250% of the persona), fractional Brownian
//!   motion delay noise, cognitive pauses on 15% of characters, and shifted
//!   symbols/uppercase taking longer.
//!
//! Selenium's `element.send_keys` is replaced by CDP `Input.insertText` and
//! `Input.dispatchKeyEvent` (Backspace), so the same timing model drives a real
//! page without a WebDriver.

use rand::Rng;
use serde_json::json;
use uc_math::langevin::generate_fbm;
use uc_personas::Persona;

use crate::cdp::CdpSession;
use crate::error::{BrowserError, BrowserResult};

/// One keystroke operation in a typing plan.
#[derive(Debug, Clone, PartialEq)]
pub enum TypingOp {
    /// Insert a character.
    Type(char),
    /// Press Backspace once.
    Backspace,
    /// Sleep for the given number of seconds.
    Wait(f64),
}

/// Outcome of a steering operation.
#[derive(Debug, Clone, PartialEq)]
pub struct MouseOutcome {
    /// Whether the 5% misclick branch ran (path out, click, correction back).
    pub misclicked: bool,
    /// Mouse-move events dispatched.
    pub points: usize,
}

/// Outcome of a scroll gesture.
#[derive(Debug, Clone, PartialEq)]
pub struct ScrollStats {
    /// Requested distance in pixels.
    pub amount: i64,
    /// Scroll steps dispatched.
    pub steps: usize,
    /// `1` for down, `-1` for up.
    pub direction: i64,
}

/// Outcome of a typing session.
#[derive(Debug, Clone, PartialEq)]
pub struct TypingStats {
    /// Effective WPM after variance and clamping.
    pub wpm: i64,
    /// Characters inserted, including typo characters before correction.
    pub characters: usize,
    /// Backspaces issued.
    pub corrections: usize,
}

/// Build the keystroke plan for `text`.
///
/// Every alphanumeric word of two or more characters has a 4% chance of one
/// typo, chosen from the QWERTY neighbours of the intended character, followed
/// by a 150–300 ms pause, a backspace, a 50–150 ms pause, and the correction.
pub fn typing_operations<R: Rng + ?Sized>(text: &str, rng: &mut R) -> Vec<TypingOp> {
    let mut operations = Vec::new();
    for part in split_word_runs(text) {
        let is_word = !part.is_empty()
            && part.chars().count() >= 2
            && part.chars().all(|character| character.is_alphanumeric());

        if !is_word || rng.random::<f64>() >= 0.04 {
            operations.extend(part.chars().map(TypingOp::Type));
            continue;
        }

        let characters: Vec<char> = part.chars().collect();
        let index = rng.random_range(0..characters.len());
        let correct = characters[index];
        let candidates = adjacent_keys(correct);
        let typo = if candidates.is_empty() {
            correct
        } else {
            candidates[rng.random_range(0..candidates.len())]
        };
        let typo = match_case_like(correct, typo);

        operations.extend(characters[..index].iter().copied().map(TypingOp::Type));
        operations.push(TypingOp::Type(typo));
        operations.push(TypingOp::Wait(rng.random_range(0.15..0.30)));
        operations.push(TypingOp::Backspace);
        operations.push(TypingOp::Wait(rng.random_range(0.05..0.15)));
        operations.push(TypingOp::Type(correct));
        operations.extend(characters[index + 1..].iter().copied().map(TypingOp::Type));
    }
    operations
}

/// Split `text` into runs of word characters (`\w`, i.e. alphanumeric or `_`)
/// and runs of everything else, preserving order and dropping empty runs.
fn split_word_runs(text: &str) -> Vec<String> {
    let mut runs = Vec::new();
    let mut current = String::new();
    let mut current_is_word: Option<bool> = None;
    for character in text.chars() {
        let is_word = character.is_alphanumeric() || character == '_';
        match current_is_word {
            Some(flag) if flag == is_word => current.push(character),
            Some(_) => {
                runs.push(std::mem::take(&mut current));
                current.push(character);
                current_is_word = Some(is_word);
            }
            None => {
                current.push(character);
                current_is_word = Some(is_word);
            }
        }
    }
    if !current.is_empty() {
        runs.push(current);
    }
    runs
}

/// QWERTY neighbours used for typo injection.
fn adjacent_keys(character: char) -> Vec<char> {
    let lowercase = character.to_ascii_lowercase();
    let neighbours = match lowercase {
        'a' => "qwsz",
        'b' => "vghn",
        'c' => "xdfv",
        'd' => "ersfxc",
        'e' => "wsdr",
        'f' => "rtgvcd",
        'g' => "tyhbvf",
        'h' => "yujnbg",
        'i' => "ujko",
        'j' => "uikmnh",
        'k' => "ijlm",
        'l' => "okp",
        'm' => "njk",
        'n' => "bhjm",
        'o' => "iklp",
        'p' => "ol",
        'q' => "wa",
        'r' => "edft",
        's' => "wedxza",
        't' => "rfgy",
        'u' => "yhji",
        'v' => "cfgb",
        'w' => "qase",
        'x' => "zsdc",
        'y' => "tghu",
        'z' => "asx",
        '1' => "2q",
        '2' => "13qw",
        '3' => "24we",
        '4' => "35er",
        '5' => "46rt",
        '6' => "57ty",
        '7' => "68yu",
        '8' => "79io",
        '9' => "80op",
        '0' => "9-p",
        _ => "qwertyuiopasdfghjklzxcvbnm",
    };
    let uppercase = character.is_ascii_uppercase();
    neighbours
        .chars()
        .map(|neighbour| {
            if uppercase {
                neighbour.to_ascii_uppercase()
            } else {
                neighbour
            }
        })
        .collect()
}

/// Match the typo's case to the intended character, as Python does.
fn match_case_like(correct: char, typo: char) -> char {
    if correct.is_ascii_uppercase() && typo.is_ascii_lowercase() {
        typo.to_ascii_uppercase()
    } else if correct.is_ascii_lowercase() && typo.is_ascii_uppercase() {
        typo.to_ascii_lowercase()
    } else {
        typo
    }
}

/// Build the cursor path the Python kernel uses for `move_mouse_stealth`.
///
/// Two control points are offset by 15–35% of the distance, the step count is
/// `max(15, min(dist/8, 80))`, and easing is sine ease-in-out. Targets closer
/// than five pixels collapse to a single point.
pub fn bezier_path<R: Rng + ?Sized>(
    start: (f64, f64),
    target: (f64, f64),
    rng: &mut R,
) -> Vec<(i64, i64)> {
    let distance = ((target.0 - start.0).powi(2) + (target.1 - start.1).powi(2)).sqrt();
    if distance < 5.0 {
        return vec![(target.0 as i64, target.1 as i64)];
    }

    let offset_scale = distance * rng.random_range(0.15..0.35);
    let control_one = (
        start.0 + (target.0 - start.0) * 0.33 + rng.random_range(-offset_scale..offset_scale),
        start.1 + (target.1 - start.1) * 0.33 + rng.random_range(-offset_scale..offset_scale),
    );
    let control_two = (
        start.0 + (target.0 - start.0) * 0.66 + rng.random_range(-offset_scale..offset_scale),
        start.1 + (target.1 - start.1) * 0.66 + rng.random_range(-offset_scale..offset_scale),
    );
    let steps = (distance / 8.0).clamp(15.0, 80.0) as usize;
    bezier_curve_with_easing(start, control_one, control_two, target, steps, |u| {
        (1.0 - (u * std::f64::consts::PI).cos()) / 2.0
    })
}

/// Move the cursor along a Bézier path with 1–5 ms pauses between events.
///
/// When `click_on_misclick` is set, the Python branch's 5% probability applies:
/// the pointer bounces outside the element bounds, clicks, pauses 150–400 ms,
/// and returns before the caller's own click lands.
pub async fn move_mouse_stealth<R: Rng>(
    session: &mut CdpSession,
    start: (f64, f64),
    target: (f64, f64),
    element_size: (f64, f64),
    click_on_misclick: bool,
    rng: &mut R,
) -> BrowserResult<MouseOutcome> {
    if click_on_misclick && rng.random::<f64>() < 0.05 {
        let width = element_size.0.max(1.0);
        let height = element_size.1.max(1.0);
        let offset_x = rng.random_range(5..=25) as f64;
        let offset_y = rng.random_range(5..=25) as f64;
        let direction_x = if rng.random::<bool>() { 1.0 } else { -1.0 };
        let direction_y = if rng.random::<bool>() { 1.0 } else { -1.0 };
        let misclick = (
            (target.0 + direction_x * (width / 2.0 + offset_x)).clamp(0.0, 1920.0),
            (target.1 + direction_y * (height / 2.0 + offset_y)).clamp(0.0, 1080.0),
        );

        let outbound = bezier_path(start, misclick, rng);
        for (x, y) in &outbound {
            dispatch_mouse_move(session, *x as f64, *y as f64).await?;
            sleep_pause(rng, 0.001, 0.005).await;
        }
        click_at(session, misclick.0, misclick.1).await?;
        sleep_pause(rng, 0.15, 0.40).await;

        let correction = bezier_path(misclick, target, rng);
        for (x, y) in &correction {
            dispatch_mouse_move(session, *x as f64, *y as f64).await?;
            sleep_pause(rng, 0.001, 0.005).await;
        }
        let points = outbound.len() + correction.len();
        tracing::info!(
            "[Jitter] Misclick at ({:.0}, {:.0}) corrected to ({:.0}, {:.0}).",
            misclick.0,
            misclick.1,
            target.0,
            target.1
        );
        return Ok(MouseOutcome {
            misclicked: true,
            points,
        });
    }

    let path = bezier_path(start, target, rng);
    for (x, y) in &path {
        dispatch_mouse_move(session, *x as f64, *y as f64).await?;
        sleep_pause(rng, 0.001, 0.005).await;
    }
    tracing::info!(
        "[Jitter] Moved mouse (Cubic Bezier) to ({:.0}, {:.0}).",
        target.0,
        target.1
    );
    Ok(MouseOutcome {
        misclicked: false,
        points: path.len(),
    })
}

/// Perform an fBm-modulated scroll gesture.
pub async fn scroll<R: Rng>(
    session: &mut CdpSession,
    persona: &Persona,
    rng: &mut R,
) -> BrowserResult<ScrollStats> {
    let aggressiveness = persona.scroll_aggressiveness.clamp(0.0, 1.0);
    let maximum = (300.0 * (1.0 + aggressiveness * 2.0)) as i64;
    let amount = rng.random_range(250..=maximum.max(250));
    let direction = if rng.random::<f64>() > 0.25 { 1 } else { -1 };
    let steps = rng.random_range(5..=12);
    let increments = normalized_abs_increments(steps, rng);

    for share in &increments {
        let step = (amount as f64 * share * direction as f64) as i64;
        session
            .evaluate(&format!("window.scrollBy(0, {step});"), false)
            .await?;
        let pause = rng.random_range(0.05..0.2) + 0.1 * (1.0 - aggressiveness);
        tokio::time::sleep(std::time::Duration::from_secs_f64(pause)).await;
    }
    tracing::info!("[Jitter] Performed fBm scroll: {amount}px in {steps} steps");
    Ok(ScrollStats {
        amount,
        steps,
        direction,
    })
}

async fn dispatch_mouse_move(session: &mut CdpSession, x: f64, y: f64) -> BrowserResult<()> {
    session
        .call(
            "Input.dispatchMouseEvent",
            json!({"type": "mouseMoved", "x": x, "y": y, "button": "none"}),
        )
        .await?;
    Ok(())
}

async fn click_at(session: &mut CdpSession, x: f64, y: f64) -> BrowserResult<()> {
    for event_type in ["mousePressed", "mouseReleased"] {
        session
            .call(
                "Input.dispatchMouseEvent",
                json!({
                    "type": event_type,
                    "x": x,
                    "y": y,
                    "button": "left",
                    "clickCount": 1,
                }),
            )
            .await?;
    }
    Ok(())
}

async fn sleep_pause<R: Rng + ?Sized>(rng: &mut R, low: f64, high: f64) {
    tokio::time::sleep(std::time::Duration::from_secs_f64(
        rng.random_range(low..high),
    ))
    .await;
}

fn normalized_abs_increments<R: Rng>(steps: usize, rng: &mut R) -> Vec<f64> {
    let path = generate_fbm(steps, 0.55, 1.0, rng).unwrap_or_else(|_| vec![0.0; steps]);
    let mut increments: Vec<f64> = Vec::with_capacity(steps);
    for index in 0..steps.saturating_sub(1) {
        increments.push((path[index + 1] - path[index]).abs());
    }
    let last = increments.last().copied().unwrap_or(0.0);
    increments.push(last);

    let total: f64 = increments.iter().sum();
    if total > 0.0 {
        increments.into_iter().map(|value| value / total).collect()
    } else {
        vec![1.0 / steps as f64; steps]
    }
}

/// Sample a cubic Bézier with the given easing function.
pub fn bezier_curve_with_easing(
    p0: (f64, f64),
    p1: (f64, f64),
    p2: (f64, f64),
    p3: (f64, f64),
    steps: usize,
    easing: impl Fn(f64) -> f64,
) -> Vec<(i64, i64)> {
    let steps = steps.max(1);
    (0..=steps)
        .map(|index| {
            let u = index as f64 / steps as f64;
            let t = easing(u);
            let inverse = 1.0 - t;
            let x = inverse.powi(3) * p0.0
                + 3.0 * inverse.powi(2) * t * p1.0
                + 3.0 * inverse * t.powi(2) * p2.0
                + t.powi(3) * p3.0;
            let y = inverse.powi(3) * p0.1
                + 3.0 * inverse.powi(2) * t * p1.1
                + 3.0 * inverse * t.powi(2) * p2.1
                + t.powi(3) * p3.1;
            (x as i64, y as i64)
        })
        .collect()
}

/// Sample a cubic Bézier with linear easing (the legacy helper).
pub fn bezier_curve(
    p0: (f64, f64),
    p1: (f64, f64),
    p2: (f64, f64),
    p3: (f64, f64),
    steps: usize,
) -> Vec<(i64, i64)> {
    bezier_curve_with_easing(p0, p1, p2, p3, steps, |u| u)
}

/// Type `text` into the focused element with persona-derived timing.
///
/// The character rate comes from the persona's WPM scaled by 0.5–2.5, clamped to
/// 15–150 WPM; each inter-key delay is further modulated by fractional Brownian
/// motion (`H = 0.60`, `sigma = 0.8`) exactly as the Python implementation.
pub async fn type_text<R: Rng>(
    session: &mut CdpSession,
    text: &str,
    persona: &Persona,
    rng: &mut R,
) -> BrowserResult<TypingStats> {
    let scaled_wpm = persona.wpm as f64 * rng.random_range(0.5..2.5);
    let wpm = (scaled_wpm as i64).clamp(15, 150);
    let characters_per_second = (wpm * 5) as f64 / 60.0;
    let base_delay = 1.0 / characters_per_second;

    let operations = typing_operations(text, rng);
    let noise = fbm_increments(operations.len(), rng);

    let mut characters = 0usize;
    let mut corrections = 0usize;

    for (index, operation) in operations.iter().enumerate() {
        let mut delay = base_delay * rng.random_range(0.5..2.5) * (1.0 + 0.15 * noise[index]);
        delay = delay.max(0.01);

        match operation {
            TypingOp::Type(character) => {
                if character.is_uppercase() || "!@#$%^&*()_+{}|:\"<>?".contains(*character) {
                    delay += rng.random_range(0.08..0.15);
                }
                if rng.random::<f64>() < 0.15 {
                    tokio::time::sleep(std::time::Duration::from_secs_f64(
                        rng.random_range(0.20..0.50),
                    ))
                    .await;
                }
                session
                    .call("Input.insertText", json!({"text": character.to_string()}))
                    .await?;
                characters += 1;
                tokio::time::sleep(std::time::Duration::from_secs_f64(delay)).await;
            }
            TypingOp::Backspace => {
                for event_type in ["rawKeyDown", "keyUp"] {
                    session
                        .call(
                            "Input.dispatchKeyEvent",
                            json!({
                                "type": event_type,
                                "key": "Backspace",
                                "code": "Backspace",
                                "windowsVirtualKeyCode": 8,
                                "nativeVirtualKeyCode": 8,
                            }),
                        )
                        .await?;
                }
                corrections += 1;
                tokio::time::sleep(std::time::Duration::from_secs_f64(delay)).await;
            }
            TypingOp::Wait(duration) => {
                tokio::time::sleep(std::time::Duration::from_secs_f64(*duration)).await;
            }
        }
    }

    tracing::info!("[Jitter] Completed targeted typing session (WPM: {wpm})");
    Ok(TypingStats {
        wpm,
        characters,
        corrections,
    })
}

/// fBm increments with the last value repeated, matching `np.diff` + append.
fn fbm_increments<R: Rng>(length: usize, rng: &mut R) -> Vec<f64> {
    if length <= 1 {
        return vec![0.0; length.max(1)];
    }
    let path = match generate_fbm(length, 0.60, 0.8, rng) {
        Ok(path) => path,
        Err(error) => {
            tracing::debug!("[Jitter] fBm unavailable ({error}); using zero noise.");
            return vec![0.0; length];
        }
    };
    let mut increments: Vec<f64> = Vec::with_capacity(length);
    for index in 0..length.saturating_sub(1) {
        increments.push(path[index + 1] - path[index]);
    }
    let last = increments.last().copied().unwrap_or(0.0);
    increments.push(last);
    increments
}

/// Focus a selector over CDP; typing helpers assume the caller has done this.
pub async fn focus_selector(session: &mut CdpSession, selector: &str) -> BrowserResult<bool> {
    let expression = format!(
        "(() => {{ const el = document.querySelector({}); if (!el) return false; el.focus(); return true; }})()",
        serde_json::to_string(selector)?
    );
    let focused = session.evaluate(&expression, false).await?;
    if focused == serde_json::Value::Bool(true) {
        Ok(true)
    } else {
        Err(BrowserError::DevTools(format!(
            "selector '{selector}' did not match an element"
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launch::LaunchOptions;
    use crate::process::launch;
    use rand::rngs::StdRng;
    use rand::SeedableRng;
    use std::time::Duration;
    use uc_personas::StealthPersonaGenerator;

    #[test]
    fn bezier_endpoints_and_linear_midpoint() {
        let path = bezier_curve((0.0, 0.0), (0.0, 0.0), (10.0, 10.0), (10.0, 10.0), 10);
        assert_eq!(path.first().copied(), Some((0, 0)));
        assert_eq!(path.last().copied(), Some((10, 10)));
        assert_eq!(path.len(), 11);

        let eased =
            bezier_curve_with_easing((0.0, 0.0), (0.0, 0.0), (10.0, 10.0), (10.0, 10.0), 4, |u| {
                u * u
            });
        assert_eq!(eased.first().copied(), Some((0, 0)));
        assert_eq!(eased.last().copied(), Some((10, 10)));
    }

    #[test]
    fn typing_plan_is_reproducible_and_injects_corrections() {
        let text = "the quick brown fox jumps over the lazy dog ".repeat(40);
        let mut first_rng = StdRng::seed_from_u64(7);
        let first = typing_operations(&text, &mut first_rng);
        let mut second_rng = StdRng::seed_from_u64(7);
        let second = typing_operations(&text, &mut second_rng);
        assert_eq!(first, second);

        let backspaces = first
            .iter()
            .filter(|operation| matches!(operation, TypingOp::Backspace))
            .count();
        assert!(backspaces > 0, "expected typo corrections in a long text");
        let typed: String = first
            .iter()
            .filter_map(|operation| match operation {
                TypingOp::Type(character) => Some(*character),
                _ => None,
            })
            .collect();
        assert_eq!(typed.len(), text.chars().count() + backspaces);
    }

    #[test]
    fn short_words_and_punctuation_are_not_mutated() {
        let mut rng = StdRng::seed_from_u64(1);
        let operations = typing_operations("a !?..", &mut rng);
        let typed: String = operations
            .iter()
            .filter_map(|operation| match operation {
                TypingOp::Type(character) => Some(*character),
                _ => None,
            })
            .collect();
        assert_eq!(typed, "a !?..");
        assert!(!operations
            .iter()
            .any(|operation| matches!(operation, TypingOp::Backspace)));
    }

    #[test]
    fn word_runs_split_like_python() {
        assert_eq!(split_word_runs("ab, cd!"), vec!["ab", ", ", "cd", "!"]);
        assert_eq!(split_word_runs(""), Vec::<String>::new());
    }

    #[test]
    fn adjacency_matches_case() {
        assert!(adjacent_keys('a').contains(&'q'));
        assert!(adjacent_keys('A').contains(&'Q'));
        assert_eq!(adjacent_keys('%').len(), 26);
    }

    #[tokio::test]
    async fn types_into_a_real_page() {
        let _browser_guard = crate::test_support::chrome_test_lock().await;
        let Some(binary) = uc_env::find_chrome_binary() else {
            eprintln!("Chrome not installed; skipping typing smoke test.");
            return;
        };
        let dir = tempfile::tempdir().expect("tempdir");
        let options = LaunchOptions::new(binary, dir.path().join("profile"))
            .with_headless(true)
            .with_start_url("data:text/html,<input id=q>")
            .with_timeout(Duration::from_secs(60));
        let mut browser = launch(&options).await.expect("launch");
        browser
            .prune_tabs(None, Some("data:text/html"))
            .await
            .expect("prune");
        let mut session = CdpSession::attach(&browser, Some("data:text/html"))
            .await
            .expect("attach");
        session
            .wait_for_ready_state("complete", Duration::from_secs(30))
            .await
            .expect("ready");

        focus_selector(&mut session, "#q").await.expect("focus");
        let persona = StealthPersonaGenerator::generate_seeded(11, 12);
        let mut rng = StdRng::seed_from_u64(99);
        let stats = type_text(&mut session, "hello there", &persona, &mut rng)
            .await
            .expect("type");
        assert!(stats.characters >= 11);
        assert!((15..=150).contains(&stats.wpm));

        let value = session
            .evaluate("document.querySelector('#q').value", false)
            .await
            .expect("value");
        let value = value.as_str().unwrap_or_default().to_string();
        assert_eq!(value, "hello there");

        browser.kill();
    }

    #[test]
    fn bezier_path_collapses_short_hops() {
        let mut rng = StdRng::seed_from_u64(3);
        let path = bezier_path((10.0, 10.0), (12.0, 12.0), &mut rng);
        assert_eq!(path, vec![(12, 12)]);
    }

    #[test]
    fn bezier_path_matches_step_bounds_and_endpoints() {
        let mut rng = StdRng::seed_from_u64(4);
        let path = bezier_path((0.0, 0.0), (400.0, 200.0), &mut rng);
        assert_eq!(path.first().copied(), Some((0, 0)));
        assert_eq!(path.last().copied(), Some((400, 200)));
        // dist ≈ 447 → 447/8 ≈ 55 steps plus the endpoint.
        assert!((16..=81).contains(&path.len()), "len {}", path.len());
    }

    #[test]
    fn scroll_increments_normalize_to_one() {
        let mut rng = StdRng::seed_from_u64(5);
        let increments = normalized_abs_increments(8, &mut rng);
        assert_eq!(increments.len(), 8);
        let total: f64 = increments.iter().sum();
        assert!((total - 1.0).abs() < 1e-9, "total {total}");
        assert!(increments.iter().all(|value| *value >= 0.0));
    }

    #[tokio::test]
    async fn clicks_and_scrolls_on_a_real_page() {
        let _browser_guard = crate::test_support::chrome_test_lock().await;
        let Some(binary) = uc_env::find_chrome_binary() else {
            eprintln!("Chrome not installed; skipping pointer smoke test.");
            return;
        };
        let page = "data:text/html,<button id=b style=\"position:absolute;left:10px;top:10px;width:100px;height:50px\" onclick=\"document.title='clicked'\">x</button><div style=\"height:4000px\"></div>";
        let dir = tempfile::tempdir().expect("tempdir");
        let options = LaunchOptions::new(binary, dir.path().join("profile"))
            .with_headless(true)
            .with_start_url(page)
            .with_timeout(Duration::from_secs(60));
        let mut browser = launch(&options).await.expect("launch");
        browser
            .prune_tabs(None, Some("data:text/html"))
            .await
            .expect("prune");
        let mut session = CdpSession::attach(&browser, Some("data:text/html"))
            .await
            .expect("attach");
        session
            .wait_for_ready_state("complete", Duration::from_secs(10))
            .await
            .expect("ready");

        let center = session
            .evaluate(
                "(() => { const r = document.querySelector('#b').getBoundingClientRect(); return {x: r.x + r.width / 2, y: r.y + r.height / 2}; })()",
                false,
            )
            .await
            .expect("center");
        let x = center
            .get("x")
            .and_then(serde_json::Value::as_f64)
            .unwrap_or(60.0);
        let y = center
            .get("y")
            .and_then(serde_json::Value::as_f64)
            .unwrap_or(35.0);

        let mut rng = StdRng::seed_from_u64(21);
        let outcome = move_mouse_stealth(
            &mut session,
            (0.0, 0.0),
            (x, y),
            (100.0, 50.0),
            false,
            &mut rng,
        )
        .await
        .expect("move");
        assert!(!outcome.misclicked);
        assert!(outcome.points >= 2);

        session.click_at(x, y).await.expect("click");
        assert_eq!(session.title().await.expect("title"), "clicked");

        let persona = StealthPersonaGenerator::generate_seeded(5, 12);
        session
            .evaluate("window.scrollTo(0, 1000)", false)
            .await
            .expect("seed scroll position");
        let scrolled = scroll(&mut session, &persona, &mut rng)
            .await
            .expect("scroll");
        assert!((5..=12).contains(&scrolled.steps));
        assert!(scrolled.amount >= 250);
        let offset = session
            .evaluate("window.scrollY", false)
            .await
            .expect("scrollY");
        assert_ne!(offset.as_f64().unwrap_or(0.0), 1000.0, "scrollY {offset}");

        browser.kill();
    }
}
