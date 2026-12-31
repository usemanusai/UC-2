//! Trusted pointer driver for slider captchas.
//!
//! The inpainting-slider extension locates the gap and publishes the target
//! piece offset on the page; this module performs the drag through CDP
//! Input.dispatchMouseEvent, which Chrome marks trusted, tracking the piece
//! position live and converging with a secant probe so the drop lands within
//! 0.3 px of the gap regardless of the captcha's slider-to-piece easing curve.
//!
//! Everything here is measured from the page: the handle rectangle comes from
//! the widget, and the piece offset is read back after every move, so a wrong
//! easing curve or a stalled piece is visible in the report instead of guessed.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::cdp::CdpSession;
use crate::error::{BrowserError, BrowserResult};

/// Default selector for the Aliyun Captcha 2.0 puzzle piece.
pub const ALIYUN_PIECE_SELECTOR: &str = "#aliyunCaptcha-puzzle";
/// Default selector for the Aliyun Captcha 2.0 slider handle.
pub const ALIYUN_HANDLE_SELECTOR: &str = "#aliyunCaptcha-sliding-slider";

/// How one drag is allowed to proceed.
#[derive(Debug, Clone)]
pub struct DragOptions {
    /// Selector for the element whose inline left offset is the piece position.
    pub piece_selector: String,
    /// Upper bound on coarse drag steps before the refinement loop.
    pub max_steps: u32,
    /// Distance from the target, in pixels, at which the piece is released.
    pub tolerance_px: f64,
    /// Approach moves before the press.
    pub approach_steps: u32,
    /// Pause after the release, in milliseconds.
    pub settle_ms: u64,
}

impl Default for DragOptions {
    fn default() -> Self {
        Self {
            piece_selector: ALIYUN_PIECE_SELECTOR.to_string(),
            max_steps: 140,
            tolerance_px: 0.3,
            approach_steps: 12,
            settle_ms: 2_500,
        }
    }
}

/// What the drag did, measured from the page.
#[derive(Debug, Clone)]
pub struct DragReport {
    /// Requested piece offset.
    pub target: f64,
    /// Horizontal pointer travel from the press point.
    pub dx: f64,
    /// Piece offset read back after the release.
    pub final_piece: f64,
    /// Distance between the target and the released position.
    pub residual_px: f64,
    /// Wall time from press to release, in milliseconds.
    pub elapsed_ms: u64,
    /// Total pointer moves dispatched.
    pub steps: u32,
    /// True when the piece stopped following the pointer and the drag was cut.
    pub aborted: bool,
    /// The piece offset sampled during the refinement loop.
    pub piece_track: Vec<f64>,
}

/// Centre of an element's bounding rectangle, in viewport coordinates.
pub async fn element_center(cdp: &mut CdpSession, selector: &str) -> BrowserResult<(f64, f64)> {
    let script = format!(
        "(() => {{ const el = document.querySelector({selector}); if (!el) return null; const r = el.getBoundingClientRect(); if (r.width <= 0 || r.height <= 0) return null; return {{ x: r.x + r.width / 2, y: r.y + r.height / 2 }}; }})()",
        selector = json_string(selector)
    );
    let value = cdp.evaluate(&script, false).await?;
    let x = value.get("x").and_then(Value::as_f64);
    let y = value.get("y").and_then(Value::as_f64);
    match (x, y) {
        (Some(x), Some(y)) => Ok((x, y)),
        _ => Err(BrowserError::Cdp {
            method: "slider.element_center".to_string(),
            message: format!("element {selector} has no visible box"),
        }),
    }
}

/// Inline left offset of the piece, in pixels, as the page reports it.
pub async fn piece_offset(cdp: &mut CdpSession, selector: &str) -> BrowserResult<f64> {
    let script = format!(
        "(() => {{ const el = document.querySelector({selector}); if (!el) return 0; return parseFloat(el.style.left) || 0; }})()",
        selector = json_string(selector)
    );
    let value = cdp.evaluate(&script, false).await?;
    Ok(value.as_f64().unwrap_or(0.0))
}

/// Drag the piece from its start position to target_piece, measured from the
/// piece's own inline offset.
///
/// The start offset is read from the page, so the drag travels in whichever
/// direction the gap lies from where the piece begins: a gap to the left of
/// the start is approached with the same step sizing, slope tracking, stall
/// guard, and secant refinement as a gap to the right.
///
/// handle is the centre of the slider handle in viewport coordinates.
pub async fn drag_piece(
    cdp: &mut CdpSession,
    handle: (f64, f64),
    target_piece: f64,
    options: &DragOptions,
) -> BrowserResult<DragReport> {
    let (sx, sy) = handle;
    let piece_selector = options.piece_selector.clone();

    let mut mx = rnd(200.0, 1500.0);
    let mut my = rnd(200.0, 800.0);
    mouse(cdp, "mouseMoved", mx, my, "none", 0).await?;
    sleep_range(80, 180).await;

    let approach = options.approach_steps.max(1);
    for step in 1..=approach {
        let fraction = f64::from(step) / f64::from(approach);
        let eased = if fraction < 0.5 {
            2.0 * fraction * fraction
        } else {
            1.0 - (-2.0 * fraction + 2.0).powi(2) / 2.0
        };
        let x = mx + (sx - mx) * eased + rnd(-3.0, 3.0);
        let y = my + (sy - my) * eased + rnd(-3.0, 3.0);
        mouse(cdp, "mouseMoved", x, y, "none", 0).await?;
        sleep_range(8, 20).await;
        mx = x;
        my = y;
    }
    mouse(
        cdp,
        "mouseMoved",
        sx + rnd(-1.0, 1.0),
        sy + rnd(-1.0, 1.0),
        "none",
        0,
    )
    .await?;
    sleep_range(120, 260).await;

    let started = Instant::now();
    mouse(
        cdp,
        "mousePressed",
        sx + rnd(-0.5, 0.5),
        sy + rnd(-0.5, 0.5),
        "left",
        1,
    )
    .await?;
    sleep_range(70, 160).await;

    let mut dx = 0.0_f64;
    let mut slope = 0.35_f64;
    let mut steps = 0u32;
    let mut guard = 0u32;
    let start_cur = piece_offset(cdp, &piece_selector).await?;
    let mut cur = start_cur;
    let mut prev_dx = dx;
    let mut prev_cur = start_cur;
    let mut aborted = false;
    let mut track: Vec<f64> = Vec::new();

    for _ in 0..options.max_steps {
        cur = piece_offset(cdp, &piece_selector).await?;
        track.push(cur);
        if (cur - start_cur).abs() <= 0.001 && dx.abs() > 12.0 {
            guard += 1;
            if guard >= 3 {
                aborted = true;
                break;
            }
        } else {
            guard = 0;
        }
        let moved_dx = dx - prev_dx;
        let moved_cur = cur - prev_cur;
        if moved_dx.abs() > 0.8 && moved_cur.abs() > 0.05 && moved_cur * moved_dx > 0.0 {
            slope = (moved_cur / moved_dx).clamp(0.05, 3.0);
        }
        prev_dx = dx;
        prev_cur = cur;
        let remain = target_piece - cur;
        if remain.abs() <= 7.0 {
            break;
        }
        dx += coarse_step_dx(remain, slope, rnd(0.5, 1.5));
        let y = sy + (dx * 0.07).sin() * rnd(0.4, 1.6);
        mouse(cdp, "mouseMoved", sx + dx, y, "left", 1).await?;
        steps += 1;
        sleep_range(9, 24).await;
        if chance(0.1) {
            sleep_range(40, 100).await;
        }
    }

    if !aborted {
        cur = piece_offset(cdp, &piece_selector).await?;
        // The widget maps pointer travel to piece offset through a curve and
        // quantises the handle to whole pixels, so the last sample below the
        // target and the last sample above it bracket the reachable offset.
        // Interpolating between the two lands on the nearest reachable piece
        // position; the loop stops once the bracket cannot be narrowed further.
        let mut low: Option<(f64, f64)> = None;
        let mut high: Option<(f64, f64)> = None;
        for _ in 0..26 {
            let diff = target_piece - cur;
            if diff.abs() < options.tolerance_px {
                break;
            }
            if cur < target_piece {
                low = Some((dx, cur));
            } else {
                high = Some((dx, cur));
            }
            match bracket_step_dx(target_piece, dx, cur, low, high, slope) {
                Some(value) => dx = value,
                None => break,
            }
            mouse(cdp, "mouseMoved", sx + dx, sy + rnd(-0.6, 0.6), "left", 1).await?;
            steps += 1;
            sleep_range(30, 65).await;
            cur = piece_offset(cdp, &piece_selector).await?;
            track.push(cur);
        }
        sleep_range(180, 320).await;
        mouse(cdp, "mouseMoved", sx + dx, sy + rnd(-0.4, 0.4), "left", 1).await?;
        steps += 1;
        sleep_range(120, 240).await;
        for _ in 0..6 {
            cur = piece_offset(cdp, &piece_selector).await?;
            let diff = target_piece - cur;
            if diff.abs() < 0.12 {
                break;
            }
            dx += (diff / slope.max(0.05)).clamp(-1.2, 1.2);
            mouse(cdp, "mouseMoved", sx + dx, sy, "left", 1).await?;
            steps += 1;
            sleep_range(60, 110).await;
        }
        cur = piece_offset(cdp, &piece_selector).await?;
        mouse(cdp, "mouseReleased", sx + dx, sy, "left", 0).await?;
    }

    let elapsed_ms = started.elapsed().as_millis() as u64;
    if options.settle_ms > 0 {
        sleep_ms(options.settle_ms).await;
    }

    Ok(DragReport {
        target: target_piece,
        dx,
        final_piece: cur,
        residual_px: (target_piece - cur).abs(),
        elapsed_ms,
        steps,
        aborted,
        piece_track: track,
    })
}

impl DragReport {
    /// Serialise for a tool result.
    pub fn to_json(&self) -> Value {
        json!({
            "target": self.target,
            "dx": self.dx,
            "final_piece": self.final_piece,
            "residual_px": self.residual_px,
            "elapsed_ms": self.elapsed_ms,
            "steps": self.steps,
            "aborted": self.aborted,
            "piece_track": self.piece_track,
        })
    }
}

async fn mouse(
    cdp: &mut CdpSession,
    kind: &str,
    x: f64,
    y: f64,
    button: &str,
    buttons: u8,
) -> BrowserResult<()> {
    let mut params = json!({
        "type": kind,
        "x": x,
        "y": y,
        "button": button,
        "buttons": buttons,
    });
    if kind == "mousePressed" || kind == "mouseReleased" {
        params["clickCount"] = json!(1);
    }
    cdp.call("Input.dispatchMouseEvent", params).await?;
    Ok(())
}

async fn sleep_ms(ms: u64) {
    tokio::time::sleep(Duration::from_millis(ms)).await;
}

/// Pointer travel for one coarse step toward the target.
///
/// The piece step closes 45 percent of the remaining distance, caps at 9 px,
/// and keeps a small jitter in the direction of travel; the measured
/// slider-to-piece slope converts it to pointer pixels. The sign follows the
/// side the target lies on, so a gap left of the piece's start is approached
/// with the same pacing as a gap to the right.
fn coarse_step_dx(remain: f64, slope: f64, jitter: f64) -> f64 {
    let direction = if remain >= 0.0 { 1.0 } else { -1.0 };
    let step_piece = ((remain.abs() * 0.45).min(9.0) + jitter) * direction;
    step_piece / slope
}

/// Next pointer position from the bracket around the target.
///
/// `low` and `high` are the last (dx, piece) samples below and above the
/// target. Linear interpolation between them lands on the nearest reachable
/// piece offset; a sample on one side only steps by the remaining distance
/// over the measured slope, clamped to a 45 px jump so a stalled or
/// mis-measured slope cannot throw the pointer across the track. The widget
/// quantises the handle to whole pixels, so every step is an integer pointer
/// position and `None` means no untried handle position is left inside the
/// bracket.
fn bracket_step_dx(
    target: f64,
    dx: f64,
    cur: f64,
    low: Option<(f64, f64)>,
    high: Option<(f64, f64)>,
    slope: f64,
) -> Option<f64> {
    if let (Some((low_dx, low_cur)), Some((high_dx, high_cur))) = (low, high) {
        if (high_cur - low_cur).abs() <= 1e-6 {
            return None;
        }
        let a = low_dx.min(high_dx);
        let b = low_dx.max(high_dx);
        let interpolated = low_dx + (target - low_cur) * (high_dx - low_dx) / (high_cur - low_cur);
        let mut next = interpolated.round();
        if next <= a {
            next = a.round() + 1.0;
        }
        if next >= b {
            next = b.round() - 1.0;
        }
        if next <= a || next >= b {
            return None;
        }
        return Some(next);
    }
    if low.is_none() && high.is_none() {
        return None;
    }
    let step = ((target - cur).abs() / slope).clamp(1.0, 45.0);
    let next = (dx + if low.is_some() { step } else { -step }).round();
    if next == dx.round() {
        None
    } else {
        Some(next)
    }
}

/// Uniform sample from a range. The generator lives only for this call, so a
/// caller never holds one across an await.
fn rnd(min: f64, max: f64) -> f64 {
    use rand::Rng;
    rand::rng().random_range(min..max)
}

/// True with probability p.
fn chance(p: f64) -> bool {
    use rand::Rng;
    rand::rng().random_bool(p)
}

/// Sleep for a random duration in a range; the generator is dropped before
/// the await so the future stays Send.
async fn sleep_range(min: u64, max: u64) {
    let ms = {
        use rand::Rng;
        rand::rng().random_range(min..max)
    };
    tokio::time::sleep(Duration::from_millis(ms)).await;
}

/// JSON-quote a string for embedding in a probe script.
fn json_string(value: &str) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "\"\"".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_the_aliyun_widget() {
        let options = DragOptions::default();
        assert_eq!(options.piece_selector, "#aliyunCaptcha-puzzle");
        assert_eq!(options.max_steps, 140);
        assert!((options.tolerance_px - 0.3).abs() < f64::EPSILON);
        assert_eq!(options.settle_ms, 2_500);
    }

    #[test]
    fn a_report_serialises_every_measurement() {
        let report = DragReport {
            target: 74.81,
            dx: 213.4,
            final_piece: 74.81,
            residual_px: 0.0,
            elapsed_ms: 1_900,
            steps: 42,
            aborted: false,
            piece_track: vec![3.0, 30.0, 74.81],
        };
        let value = report.to_json();
        assert_eq!(value["target"], json!(74.81));
        assert_eq!(value["aborted"], json!(false));
        assert_eq!(value["piece_track"].as_array().map(Vec::len), Some(3));
    }

    #[test]
    fn coarse_steps_travel_toward_the_target_from_either_side() {
        let right = coarse_step_dx(120.0, 1.0, 1.0);
        let left = coarse_step_dx(-120.0, 1.0, 1.0);
        assert!(right > 0.0);
        assert!(left < 0.0);
        assert!((right + left).abs() < f64::EPSILON);
        assert!((right - 10.0).abs() < 1e-9);
        assert!((coarse_step_dx(-3.0, 1.0, 0.4) + 1.75).abs() < 1e-9);
        assert!((coarse_step_dx(4.0, 0.5, 0.5) - 4.6).abs() < 1e-9);
        assert!((coarse_step_dx(-4.0, 0.5, 0.5) + 4.6).abs() < 1e-9);
    }

    #[test]
    fn bracket_steps_interpolate_between_the_samples_around_the_target() {
        let inside = bracket_step_dx(
            120.0,
            120.0,
            110.0,
            Some((120.0, 110.0)),
            Some((130.0, 130.0)),
            1.0,
        );
        assert_eq!(inside, Some(125.0));
        let below = bracket_step_dx(120.0, 100.0, 110.0, Some((100.0, 110.0)), None, 2.0);
        assert_eq!(below, Some(105.0));
        let above = bracket_step_dx(120.0, 100.0, 130.0, None, Some((100.0, 130.0)), 2.0);
        assert_eq!(above, Some(95.0));
        let untried = bracket_step_dx(
            120.0,
            100.0,
            110.0,
            Some((100.0, 110.0)),
            Some((102.0, 114.0)),
            1.0,
        );
        assert_eq!(untried, Some(101.0));
        let exhausted = bracket_step_dx(
            120.0,
            100.0,
            110.0,
            Some((100.0, 110.0)),
            Some((101.0, 112.0)),
            1.0,
        );
        assert!(exhausted.is_none());
    }

    #[test]
    fn bracket_steps_clamp_and_reject_unusable_samples() {
        assert_eq!(
            bracket_step_dx(200.0, 0.0, 0.0, Some((0.0, 0.0)), None, 0.05),
            Some(45.0)
        );
        assert_eq!(
            bracket_step_dx(-50.0, 100.0, 130.0, None, Some((100.0, 130.0)), 0.05),
            Some(55.0)
        );
        assert!(bracket_step_dx(120.0, 100.0, 110.0, None, None, 1.0).is_none());
        assert!(bracket_step_dx(
            120.0,
            100.0,
            110.0,
            Some((90.0, 110.0)),
            Some((120.0, 110.0)),
            1.0
        )
        .is_none());
    }

    #[test]
    fn selectors_are_quoted_for_embedding() {
        assert_eq!(json_string("a\"b"), "\"a\\\"b\"");
    }
}
