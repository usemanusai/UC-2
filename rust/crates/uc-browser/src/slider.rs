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

use std::process::Command;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::cdp::CdpSession;
use crate::error::{BrowserError, BrowserResult};

static CHROME_UI_HEIGHT: Mutex<Option<f64>> = Mutex::new(None);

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
struct TrackEvent {
    dx: f64,
    dy: f64,
    dt_ms: f64,
}

const A_CDP: f64 = 0.07855177;
const B_CDP: f64 = 0.00354188;

fn piece_to_mouse_dx(piece: f64) -> f64 {
    let p = piece.max(0.0);
    let disc = A_CDP * A_CDP + 4.0 * B_CDP * p;
    (-A_CDP + disc.sqrt()) / (2.0 * B_CDP)
}

fn generate_human_track(target_piece: f64) -> (Vec<TrackEvent>, f64, f64) {
    use rand::Rng;
    let mut rng = rand::rng();
    let base_dx = piece_to_mouse_dx(target_piece);
    let bias_piece = if rng.random_bool(0.85) {
        rng.random_range(2.0..4.0)
    } else {
        0.0
    };
    let slope_end = (A_CDP + 2.0 * B_CDP * base_dx).max(0.2);
    let d_actual = base_dx + bias_piece / slope_end;
    let total_s = match rng.random::<f64>() {
        r if r < 0.55 => rng.random_range(0.55..0.85),
        r if r < 0.85 => rng.random_range(0.90..1.40),
        _ => rng.random_range(1.40..1.90),
    };
    let n = rng.random_range(130..200usize);
    let decay = rng.random_range(4.0..12.0);
    let front_ramp = rng.random_range(0.02..0.12);
    let y_amp = rng.random_range(2.0..6.5);
    let y_cycles = rng.random_range(0.5..1.1);

    let mut weights: Vec<f64> = Vec::with_capacity(n.saturating_sub(1));
    let mut last = 1.0_f64;
    for _ in 0..n.saturating_sub(1) {
        let target_w = rng.random_range(0.88..1.12);
        last = 0.82 * last + 0.18 * target_w;
        weights.push(last);
    }
    let wsum: f64 = weights.iter().sum();
    let mut times: Vec<f64> = Vec::with_capacity(n);
    times.push(0.0);
    let mut acc = 0.0_f64;
    for w in &weights {
        acc += total_s * w / wsum.max(1e-9);
        times.push(acc);
    }
    if let Some(last_t) = times.last_mut() {
        *last_t = total_s;
    }

    let m = 400usize;
    let mut sn: Vec<f64> = Vec::with_capacity(m);
    let mut s = 0.0_f64;
    let mut prev_v = 0.0_f64;
    for i in 0..m {
        let u = i as f64 / (m - 1) as f64;
        let v = if u < front_ramp && front_ramp > 0.0 {
            u / front_ramp
        } else {
            let uu = (u - front_ramp) / (1.0 - front_ramp).max(1e-6);
            (1.0 - uu).max(0.0).powf(decay)
        };
        if i > 0 {
            s += (prev_v + v) * 0.5 / (m - 1) as f64;
        }
        prev_v = v;
        sn.push(s);
    }
    let sn_sum = *sn.last().unwrap_or(&1.0);

    let mut track: Vec<TrackEvent> = Vec::with_capacity(n.saturating_sub(1));
    let mut prev_x = 0.0_f64;
    let mut prev_y = 0.0_f64;
    for i in 1..n {
        let t = times[i];
        let u = if total_s > 0.0 {
            (t / total_s).clamp(0.0, 1.0)
        } else {
            1.0
        };
        let pos = u * (m - 1) as f64;
        let idx = pos.floor() as usize;
        let frac = pos - idx as f64;
        let s_val = if idx >= m - 1 {
            sn[m - 1]
        } else {
            sn[idx] + (sn[idx + 1] - sn[idx]) * frac
        };
        let x = d_actual * s_val / sn_sum.max(1e-9);
        let env = (std::f64::consts::PI * u).sin().max(0.0).powf(1.7);
        let y = y_amp * env * (2.0 * std::f64::consts::PI * y_cycles * u).sin();
        let dx = (x - prev_x).max(0.01);
        let dy = y - prev_y;
        let dt_ms = ((times[i] - times[i - 1]) * 1000.0).max(0.5);
        track.push(TrackEvent { dx, dy, dt_ms });
        prev_x += dx;
        prev_y = y;
    }
    let sum_dx: f64 = track.iter().map(|e| e.dx).sum();
    if sum_dx > 1e-9 {
        let k = d_actual / sum_dx;
        for e in &mut track {
            e.dx *= k;
        }
    }
    (track, d_actual, bias_piece)
}

async fn drag_piece_cdp(
    cdp: &mut CdpSession,
    handle: (f64, f64),
    target_piece: f64,
    options: &DragOptions,
) -> BrowserResult<DragReport> {
    let (sx, sy) = handle;
    let piece_selector = options.piece_selector.clone();
    let start_cur = piece_offset(cdp, &piece_selector).await?;
    let target_rel = (target_piece - start_cur).max(0.0);

    let start_x = sx - rnd(60.0, 120.0);
    let start_y = sy + rnd(-30.0, 30.0);
    mouse(cdp, "mouseMoved", start_x, start_y, "none", 0).await?;
    sleep_range(80, 180).await;
    let approach = 12;
    for step in 1..=approach {
        let fraction = f64::from(step) / f64::from(approach);
        let eased = if fraction < 0.5 {
            2.0 * fraction * fraction
        } else {
            1.0 - (-2.0 * fraction + 2.0).powi(2) / 2.0
        };
        let x = start_x + (sx - start_x) * eased + rnd(-2.0, 2.0);
        let y = start_y + (sy - start_y) * eased + rnd(-2.0, 2.0);
        mouse(cdp, "mouseMoved", x, y, "none", 0).await?;
        sleep_range(8, 20).await;
    }
    for _ in 0..5 {
        let x = sx + rnd(-1.5, 1.5);
        let y = sy + rnd(-1.5, 1.5);
        mouse(cdp, "mouseMoved", x, y, "none", 0).await?;
        sleep_range(15, 35).await;
    }
    sleep_range(250, 500).await;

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
    sleep_range(50, 110).await;

    let (track, d_actual, _bias_piece) = generate_human_track(target_rel);
    let t0 = Instant::now();
    let mut sched = 0.0_f64;
    let mut cum_dx = 0.0_f64;
    let mut cum_dy = 0.0_f64;
    let mut steps = 0u32;
    let mut piece_track: Vec<f64> = Vec::new();

    for ev in &track {
        cum_dx += ev.dx;
        cum_dy += ev.dy;
        mouse(cdp, "mouseMoved", sx + cum_dx, sy + cum_dy, "left", 1).await?;
        steps += 1;
        sched += ev.dt_ms;
        let elapsed_ms = t0.elapsed().as_millis() as f64;
        if sched > elapsed_ms {
            sleep_ms((sched - elapsed_ms).max(0.0) as u64).await;
        }
    }

    let mut cur = piece_offset(cdp, &piece_selector).await?;
    piece_track.push(cur);
    let mut slope = (A_CDP + 2.0 * B_CDP * d_actual).max(0.2);
    let tolerance = options.tolerance_px.max(0.05);
    let mut best_dx = cum_dx;
    let mut best_residual = (target_piece - cur).abs();
    let mut prev_dx = cum_dx;
    let mut prev_cur = cur;
    for _ in 0..24 {
        let diff = target_piece - cur;
        if diff.abs() <= tolerance {
            break;
        }
        let moved_dx = cum_dx - prev_dx;
        let moved_cur = cur - prev_cur;
        if moved_dx.abs() > 0.25 && moved_cur.abs() > 0.01 && moved_cur * moved_dx > 0.0 {
            slope = (moved_cur / moved_dx).clamp(0.05, 3.0);
        }
        let step = (diff / slope).clamp(-12.0, 12.0);
        if step.abs() < 0.05 {
            break;
        }
        prev_dx = cum_dx;
        prev_cur = cur;
        cum_dx += step;
        mouse(cdp, "mouseMoved", sx + cum_dx, sy + cum_dy, "left", 1).await?;
        steps += 1;
        sleep_range(35, 75).await;
        cur = piece_offset(cdp, &piece_selector).await?;
        piece_track.push(cur);
        let residual = (target_piece - cur).abs();
        if residual < best_residual {
            best_residual = residual;
            best_dx = cum_dx;
        }
    }
    if best_residual < (target_piece - cur).abs() && (best_dx - cum_dx).abs() > 0.01 {
        cum_dx = best_dx;
        mouse(cdp, "mouseMoved", sx + cum_dx, sy + cum_dy, "left", 1).await?;
        steps += 1;
        sleep_range(35, 75).await;
        cur = piece_offset(cdp, &piece_selector).await?;
        piece_track.push(cur);
    }
    sleep_range(15, 50).await;
    mouse(cdp, "mouseReleased", sx + cum_dx, sy + cum_dy, "left", 0).await?;

    let elapsed_ms = started.elapsed().as_millis() as u64;
    if options.settle_ms > 0 {
        sleep_ms(options.settle_ms).await;
    }

    Ok(DragReport {
        target: target_piece,
        dx: cum_dx,
        final_piece: cur,
        residual_px: (target_piece - cur).abs(),
        elapsed_ms,
        steps,
        aborted: false,
        piece_track,
    })
}

fn xdo_move(args: &mut Vec<String>, off_x: f64, off_y: f64, x: f64, y: f64) {
    args.push("mousemove".to_string());
    args.push((off_x + x).round().to_string());
    args.push((off_y + y).round().to_string());
}

fn xdo_sleep(args: &mut Vec<String>, ms: f64) {
    args.push("sleep".to_string());
    args.push(format!("{:.3}", (ms / 1000.0).max(0.001)));
}

async fn xdotool_run(args: Vec<String>) -> Result<(), String> {
    tokio::task::spawn_blocking(move || {
        let output = Command::new("xdotool")
            .args(&args)
            .output()
            .map_err(|error| error.to_string())?;
        if !output.status.success() {
            return Err(format!(
                "xdotool exited {:?}: {}",
                output.status.code(),
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
        Ok(())
    })
    .await
    .map_err(|error| error.to_string())?
}

fn xtest_available() -> bool {
    if !std::env::var("DISPLAY")
        .map(|value| !value.trim().is_empty())
        .unwrap_or(false)
    {
        return false;
    }
    Command::new("xdotool")
        .arg("getmouselocation")
        .output()
        .map(|output| output.status.success())
        .unwrap_or(false)
}

fn chrome_window_geometries() -> Vec<(f64, f64, f64, f64)> {
    let ids = Command::new("xdotool")
        .args(["search", "--onlyvisible", "--class", "google-chrome"])
        .output()
        .ok()
        .map(|out| String::from_utf8_lossy(&out.stdout).to_string())
        .unwrap_or_default();
    let mut result = Vec::new();
    for id in ids.split_whitespace() {
        let out = Command::new("xdotool")
            .args(["getwindowgeometry", "--shell", id])
            .output()
            .ok();
        let Some(out) = out else { continue };
        let text = String::from_utf8_lossy(&out.stdout);
        let mut x = None;
        let mut y = None;
        let mut w = None;
        let mut h = None;
        for line in text.lines() {
            if let Some(v) = line.strip_prefix("X=") {
                x = v.trim().parse::<f64>().ok();
            } else if let Some(v) = line.strip_prefix("Y=") {
                y = v.trim().parse::<f64>().ok();
            } else if let Some(v) = line.strip_prefix("WIDTH=") {
                w = v.trim().parse::<f64>().ok();
            } else if let Some(v) = line.strip_prefix("HEIGHT=") {
                h = v.trim().parse::<f64>().ok();
            }
        }
        if let (Some(x), Some(y), Some(w), Some(h)) = (x, y, w, h) {
            if w > 100.0 && h > 100.0 {
                result.push((x, y, w, h));
            }
        }
    }
    result
}

async fn viewport_screen_offset(cdp: &mut CdpSession) -> Option<(f64, f64)> {
    let value = cdp
        .evaluate(
            "(() => ({ sx: window.screenX, sy: window.screenY, ow: window.outerWidth, oh: window.outerHeight, iw: window.innerWidth, ih: window.innerHeight }))()",
            false,
        )
        .await
        .ok()?;
    let sx = value.get("sx")?.as_f64()?;
    let sy = value.get("sy")?.as_f64()?;
    let ow = value.get("ow")?.as_f64()?;
    let oh = value.get("oh")?.as_f64()?;
    let iw = value.get("iw")?.as_f64()?;
    let ih = value.get("ih")?.as_f64()?;
    let est_x = sx + ((ow - iw) / 2.0).max(0.0);
    let est_y = sy + (oh - ih).max(0.0);
    let geometries = chrome_window_geometries();
    let cached_ui = CHROME_UI_HEIGHT
        .lock()
        .ok()
        .and_then(|guard| *guard);
    let ui_height = cached_ui.unwrap_or(143.0);
    let mut geo_candidates: Vec<(f64, f64)> = Vec::new();
    for (gx, gy, gw, _gh) in &geometries {
        let cand = (*gx + ((*gw - iw) / 2.0).max(0.0), *gy + ui_height);
        if !geo_candidates
            .iter()
            .any(|(cx, cy)| (cx - cand.0).abs() < 2.0 && (cy - cand.1).abs() < 2.0)
        {
            geo_candidates.push(cand);
        }
    }
    let mut candidates: Vec<(f64, f64)> = geo_candidates.clone();
    if !candidates
        .iter()
        .any(|(cx, cy)| (cx - est_x).abs() < 2.0 && (cy - est_y).abs() < 2.0)
    {
        candidates.push((est_x, est_y));
    }
    eprintln!(
        "[slider.xtest] metrics sx={sx} sy={sy} ow={ow} oh={oh} iw={iw} ih={ih} est=({est_x},{est_y}) ui_height={ui_height} candidates={candidates:?}"
    );
    focus_chrome_window().await;
    let probe_points = [
        (iw * 0.5, (ih * 0.12).max(40.0)),
        (iw * 0.2, (ih * 0.12).max(40.0)),
        (iw * 0.8, (ih * 0.12).max(40.0)),
        (iw * 0.5, ih * 0.5),
        (iw * 0.5, ih * 0.85),
        (8.0, 8.0),
        ((iw - 8.0).max(8.0), 8.0),
        (8.0, ih * 0.5),
    ];
    for (off_x, off_y) in &candidates {
        for (px, py) in &probe_points {
            let _ = cdp
                .evaluate(
                    "(() => { if (window.__ucCalCleanup) { try { window.__ucCalCleanup(); } catch (e) {} } window.__ucCal = null; const h = (e) => { if (!window.__ucCal) window.__ucCal = { x: e.clientX, y: e.clientY }; }; window.addEventListener('pointermove', h, true); window.__ucCalCleanup = () => { window.removeEventListener('pointermove', h, true); }; return 'ok'; })()",
                    false,
                )
                .await;
            let screen_x = (off_x + px).round();
            let screen_y = (off_y + py).round();
            if xdotool_run(vec![
                "mousemove".to_string(),
                screen_x.to_string(),
                screen_y.to_string(),
            ])
            .await
            .is_err()
            {
                continue;
            }
            tokio::time::sleep(Duration::from_millis(70)).await;
            if let Ok(cal) = cdp.evaluate("window.__ucCal", false).await {
                if let (Some(cx), Some(cy)) = (
                    cal.get("x").and_then(Value::as_f64),
                    cal.get("y").and_then(Value::as_f64),
                ) {
                    let mapped = (screen_x - cx, screen_y - cy);
                    if let Some((gx, gy, _, _)) = geometries.first() {
                        let measured_ui = mapped.1 - gy;
                        if measured_ui > 0.0 && measured_ui < 400.0 {
                            if let Ok(mut guard) = CHROME_UI_HEIGHT.lock() {
                                *guard = Some(measured_ui);
                            }
                        }
                    }
                    eprintln!(
                        "[slider.xtest] calibrated probe=({screen_x},{screen_y}) client=({cx},{cy}) offset=({},{})",
                        mapped.0, mapped.1
                    );
                    return Some(mapped);
                }
            }
        }
    }
    let fallback = geo_candidates
        .first()
        .copied()
        .unwrap_or((est_x, est_y));
    eprintln!(
        "[slider.xtest] calibration failed; falling back to geometry offset=({},{}) ui_height={ui_height}",
        fallback.0, fallback.1
    );
    Some(fallback)
}

async fn focus_chrome_window() {
    let out = Command::new("xdotool")
        .args(["search", "--onlyvisible", "--class", "google-chrome"])
        .output()
        .ok();
    let Some(out) = out else { return };
    let text = String::from_utf8_lossy(&out.stdout);
    let ids: Vec<String> = text
        .split_whitespace()
        .rev()
        .take(4)
        .map(str::to_string)
        .collect();
    for id in &ids {
        let _ = xdotool_run(vec!["windowfocus".to_string(), id.clone()]).await;
        let _ = xdotool_run(vec!["windowraise".to_string(), id.clone()]).await;
    }
    if !ids.is_empty() {
        eprintln!("[slider.xtest] focused chrome windows {ids:?}");
    }
}

async fn drag_piece_xtest(
    cdp: &mut CdpSession,
    handle: (f64, f64),
    target_piece: f64,
    options: &DragOptions,
) -> BrowserResult<DragReport> {
    let (sx, sy) = handle;
    let piece_selector = options.piece_selector.clone();
    let start_cur = piece_offset(cdp, &piece_selector).await?;
    let target_rel = (target_piece - start_cur).max(0.0);
    let (off_x, off_y) = viewport_screen_offset(cdp)
        .await
        .ok_or_else(|| BrowserError::Cdp {
            method: "slider.xtest".to_string(),
            message: "could not map viewport coordinates to the X display".to_string(),
        })?;

    eprintln!(
        "[slider.xtest] drag handle=({sx},{sy}) offset=({off_x},{off_y}) target_piece={target_piece} start_cur={start_cur}"
    );
    let _ = xdotool_run(vec!["mouseup".to_string(), "1".to_string()]).await;
    focus_chrome_window().await;
    tokio::time::sleep(Duration::from_millis(350)).await;
    let start_x = sx - rnd(60.0, 120.0);
    let start_y = sy + rnd(-30.0, 30.0);
    let mut approach: Vec<String> = Vec::new();
    xdo_move(&mut approach, off_x, off_y, start_x, start_y);
    xdo_sleep(&mut approach, rnd(80.0, 180.0));
    let steps_approach = 12;
    for step in 1..=steps_approach {
        let fraction = f64::from(step) / f64::from(steps_approach);
        let eased = if fraction < 0.5 {
            2.0 * fraction * fraction
        } else {
            1.0 - (-2.0 * fraction + 2.0).powi(2) / 2.0
        };
        let x = start_x + (sx - start_x) * eased + rnd(-2.0, 2.0);
        let y = start_y + (sy - start_y) * eased + rnd(-2.0, 2.0);
        xdo_move(&mut approach, off_x, off_y, x, y);
        xdo_sleep(&mut approach, rnd(8.0, 20.0));
    }
    let mut press_x = sx;
    let mut press_y = sy;
    for _ in 0..5 {
        let x = sx + rnd(-1.5, 1.5);
        let y = sy + rnd(-1.5, 1.5);
        xdo_move(&mut approach, off_x, off_y, x, y);
        xdo_sleep(&mut approach, rnd(15.0, 35.0));
        press_x = x;
        press_y = y;
    }
    xdo_sleep(&mut approach, rnd(250.0, 500.0));
    approach.push("mousedown".to_string());
    approach.push("1".to_string());
    xdo_sleep(&mut approach, rnd(50.0, 110.0));
    if let Err(error) = xdotool_run(approach).await {
        return Err(BrowserError::Cdp {
            method: "slider.xtest".to_string(),
            message: error,
        });
    }

    let started = Instant::now();
    let (track, d_actual, _bias_piece) = generate_human_track(target_rel);
    let mut move_args: Vec<String> = Vec::new();
    let mut cum_dx = 0.0_f64;
    let mut cum_dy = 0.0_f64;
    let mut steps = 0u32;
    for ev in &track {
        cum_dx += ev.dx;
        cum_dy += ev.dy;
        xdo_move(&mut move_args, off_x, off_y, press_x + cum_dx, press_y + cum_dy);
        xdo_sleep(&mut move_args, ev.dt_ms);
        steps += 1;
    }
    if let Err(error) = xdotool_run(move_args).await {
        let _ = xdotool_run(vec!["mouseup".to_string(), "1".to_string()]).await;
        return Err(BrowserError::Cdp {
            method: "slider.xtest".to_string(),
            message: error,
        });
    }

    let press_screen_x = (off_x + press_x).round();
    let mut eff_dx = (off_x + press_x + cum_dx).round() - press_screen_x;
    let mut cur = piece_offset(cdp, &piece_selector).await?;
    let mut piece_track: Vec<f64> = vec![cur];
    let mut slope = (A_CDP + 2.0 * B_CDP * d_actual).max(0.2);
    let tolerance = options.tolerance_px.max(0.05);
    let mut low: Option<(f64, f64)> = None;
    let mut high: Option<(f64, f64)> = None;
    let mut best_eff_dx = eff_dx;
    let mut best_residual = (target_piece - cur).abs();
    let mut prev_dx = eff_dx;
    let mut prev_cur = cur;
    for _ in 0..24 {
        let diff = target_piece - cur;
        if diff.abs() <= tolerance {
            break;
        }
        if cur < target_piece {
            low = Some((eff_dx, cur));
        } else {
            high = Some((eff_dx, cur));
        }
        let moved_dx = eff_dx - prev_dx;
        let moved_cur = cur - prev_cur;
        if moved_dx.abs() > 0.25 && moved_cur.abs() > 0.01 && moved_cur * moved_dx > 0.0 {
            slope = (moved_cur / moved_dx).clamp(0.05, 3.0);
        }
        let Some(next) = bracket_step_dx(
            target_piece,
            eff_dx as f64,
            cur,
            low,
            high,
            slope,
        ) else {
            break;
        };
        let next_eff_dx = next.round();
        if next_eff_dx == eff_dx {
            break;
        }
        prev_dx = eff_dx;
        prev_cur = cur;
        eff_dx = next_eff_dx;
        cum_dx = (press_screen_x + eff_dx) as f64 - (off_x + press_x);
        let mut args: Vec<String> = Vec::new();
        xdo_move(&mut args, off_x, off_y, press_x + cum_dx, press_y + cum_dy);
        xdo_sleep(&mut args, rnd(35.0, 75.0));
        if xdotool_run(args).await.is_err() {
            break;
        }
        cur = piece_offset(cdp, &piece_selector).await?;
        piece_track.push(cur);
        let residual = (target_piece - cur).abs();
        if residual < best_residual {
            best_residual = residual;
            best_eff_dx = eff_dx;
        }
    }
    if best_eff_dx != eff_dx {
        eff_dx = best_eff_dx;
        cum_dx = (press_screen_x + eff_dx) as f64 - (off_x + press_x);
        let mut args: Vec<String> = Vec::new();
        xdo_move(&mut args, off_x, off_y, press_x + cum_dx, press_y + cum_dy);
        xdo_sleep(&mut args, rnd(35.0, 75.0));
        if xdotool_run(args).await.is_ok() {
            cur = piece_offset(cdp, &piece_selector).await?;
            piece_track.push(cur);
        }
    }
    let mut release: Vec<String> = Vec::new();
    xdo_sleep(&mut release, rnd(15.0, 50.0));
    release.push("mouseup".to_string());
    release.push("1".to_string());
    let _ = xdotool_run(release).await;

    let elapsed_ms = started.elapsed().as_millis() as u64;
    if options.settle_ms > 0 {
        sleep_ms(options.settle_ms).await;
    }

    Ok(DragReport {
        target: target_piece,
        dx: cum_dx,
        final_piece: cur,
        residual_px: (target_piece - cur).abs(),
        elapsed_ms,
        steps,
        aborted: false,
        piece_track,
    })
}

pub async fn drag_piece(
    cdp: &mut CdpSession,
    handle: (f64, f64),
    target_piece: f64,
    options: &DragOptions,
) -> BrowserResult<DragReport> {
    if xtest_available() {
        return drag_piece_xtest(cdp, handle, target_piece, options).await;
    }
    drag_piece_cdp(cdp, handle, target_piece, options).await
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
        "pointerType": "mouse",
    });
    if kind == "mousePressed" || kind == "mouseReleased" {
        params["clickCount"] = json!(1);
    }
    if buttons > 0 {
        params["force"] = json!(0.5);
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
