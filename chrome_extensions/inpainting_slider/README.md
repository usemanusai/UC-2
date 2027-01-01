# UC Inpainting Slider Solver

A Manifest V3 Chrome extension that solves inpainting slider challenges in the
page. It was built for an Aliyun Captcha 2.0 login flow, where the widget shows a
background image with the puzzle region inpainted and a piece strip carrying
the original content of that region.

The extension is a real solver, not a detector: it locates the gap from the two
captcha images, drives the slider with human-shaped motion, reads the verify
response, and refreshes an ambiguous or rejected instance before the next
attempt. It is registered in the UC-2 solver catalogue as `inpainting-slider`
and in `usemanusai/uc-solver-registry` as a local unpacked extension.

## What it does

1. **Detect** the slider popup (`#aliyunCaptcha-window-popup.window-show` and
   the other slider families), the background (`#aliyunCaptcha-img`), the piece
   (`#aliyunCaptcha-puzzle`), the handle (`#aliyunCaptcha-sliding-slider`) and
   the refresh control (`#aliyunCaptcha-btn-refresh`).
2. **Grab** both images: data URLs decode directly, remote URLs are fetched
   through the service worker so the canvas stays clean.
3. **Locate the gap** by scoring every horizontal offset with the cues:
   boundary colour continuity, inpainting smoothness (ring Laplacian minus
   interior Laplacian), background anomaly (the same with a wider ring), edge
   ratio (log ratio of the 3x3 gradient in the ring 1..5 px outside the mask to
   the gradient inside it), spread difference (local standard deviation in the
   ring 2..12 px minus the inside), blurred correlation, detail erasure, seam
   step (mean colour step between the piece's mask border and the background
   pixel one step outside it), hole smoothness (local 5x5 spread under the mask
   divided by the mean spread of a 31x31 window around it), gradient continuity
   across the mask border (the piece's border step minus the step from its
   interior to its border) and the ghost fill (the brightness contrast between
   the background pixels the piece's brightest fifteenth and darkest fifteenth
   cover, divided by the background's interior detail: the inpainting model
   sometimes leaves a blurred copy of the piece inside the hole). Two curves
   decide: the continuity score `3*z(gradient continuity) + 2*z(hole smoothness)
   + 0.5*z(seam step)`, each z-score clamped to 2.5 standard deviations, and the
   ghost fill. A ghost peak at least four standard deviations above its curve's
   spread is averaged with the continuity pick when the two agree within
   2.5 px; an uncorroborated ghost peak needs five standard deviations to
   decide on its own, while a ghost peak between four and five that disagrees
   with continuity falls through. Otherwise a strong combined seam+hole peak whose margin
   exceeds 1.5 standard deviations and that sits more than 20 px away from both
   continuity and smoothness overrides them. When continuity and smoothness
   agree within four pixels the two sub-pixel positions are averaged; when they
   disagree, a sparse mask (`piece.fill < 0.55`) trusts a corroborated
   continuity peak, a continuity peak with a larger margin than the smoothness
   peak wins, and a smoothness/anomaly consensus is used when continuity is
   weaker. A sparse-fill continuity pick is averaged with the boundary, seam,
   and gradient cues when at least two agree within six pixels; a solo ghost
   peak is averaged with those cues when at least two agree within two pixels.
   A continuity peak whose runner-up lies within a margin of 0.25
   standard deviations and that neither smoothness nor anomaly corroborates is
   reported as not confident, so the instance is refreshed instead of spending
   a verify on a guess. Each cue is refined with a parabolic sub-pixel vertex.
4. **Drag** the handle with an eased approach, a piece-feedback loop that
   tracks the slider-to-piece slope from consecutive samples (the step size is
   measured in piece pixels and converted with that slope, in whichever
   direction the gap lies from the piece's start offset), a bracket refinement
   that interpolates between the last samples below and above the target (the
   widget maps pointer travel to piece offset through a curve and quantises the
   handle to whole pixels, so the bracket lands on the nearest reachable piece
   position), and a final settle pass. In `external` drag mode the MCP session
   performs the drag through XTest (`xdotool`) when a live display and `xdotool`
   are available, falling back to CDP `Input.dispatchMouseEvent`, and its
   bracket refinement converges to the published target within
   `options.tolerance_px` (default 0.3 px) before releasing; the extension
   verifies the result.
5. **Verify**: a main-world hook forwards the verify response body; the content
   script extracts the `VerifyCode` (`T001` pass, `F015` wrong position, `F001`
   risk block, `F024` automated input detected), watches the popup close, and
   reports the outcome. The hook also keeps the last twelve response bodies in
   the page world (`window.__ucVerifyBodies`) for diagnostics.
6. **Refresh**: a rejected or ambiguous instance is refreshed by clicking the
   widget's own refresh button and waiting for the background image to change,
   with a long pause after `F001` before the next attempt.

## Files

| File | Role |
| :--- | :--- |
| `manifest.json` | MV3 manifest: storage, host permissions, two content scripts (main-world hook + isolated-world solver), popup, icons. |
| `background.js` | Service worker: settings defaults and CORS-free image fetch for the content script. |
| `injected/verify_hook.js` | Main-world `fetch` / `XMLHttpRequest` wrapper that forwards verify response bodies. |
| `content/dom.js` | Widget detection and geometry. |
| `content/images.js` | Image decode to RGBA pixels. |
| `content/metrics.js` | The gap cues (boundary, smoothness, anomaly, edge ratio, spread difference, blurred correlation, detail erasure, seam step, hole smoothness, gradient continuity, ghost fill), the continuity and ghost curves, sub-pixel refinement, and the metrics report. |
| `content/decide.js` | Decision rule over the ghost fill, combined seam+hole, continuity, smoothness, anomaly, and piece-fill signals. |
| `content/drag.js` | Human-shaped in-page drag with piece-position feedback, slope tracking, and bracket refinement. |
| `content/verify.js` | Verify-code extraction, popup watching, refresh click. |
| `content/status.js` | Published state: hidden `#uc-inpainting-slider-status` node + `chrome.storage.local`. |
| `content/main.js` | Orchestrator: settings, popup wait, attempt loop, pacing, commands. |
| `popup/` | Popup UI: live status, Solve now / Stop, settings. |
| `tests/metrics.test.mjs` | Node tests for the metrics, sub-pixel refinement, and decision ordering. |
| `tests/drag.test.mjs` | Node tests for the drag step sizing and the bracket refinement. |

## Settings

Every setting lives in `chrome.storage.local` and can be written by the MCP
session before the challenge appears.

| Key | Default | Meaning |
| :--- | :--- | :--- |
| `ucAutoSolve` | `true` | Solve when the popup appears. |
| `ucDragMode` | `synthetic` | `synthetic` drags in the page; `external` publishes the target and waits for the MCP driver (XTest or CDP), falling back to an in-page drag when no driver acts. The MCP session writes `external` on activation. |
| `ucTargetHost` | empty | Host suffix to act on; empty means any host. |
| `ucTargetPath` | empty | Path the MCP session recorded for context. |
| `ucMaxAttempts` | `4` | Attempts before the run reports failure. |
| `ucF001PauseMs` | `75000` | Pause after a `F001` risk block. |
| `ucWrongPositionPauseMs` | `90000` | Pause after any other rejected verify. |
| `ucSolvedCooldownMs` | `25000` | Watcher cooldown after a solved verify before refreshing. |
| `ucTerminalCooldownMs` | `600000` | Watcher cooldown after a terminal failure or abort. |
| `ucRefreshOnAmbiguous` | `true` | Refresh the captcha instance when the cues disagree and the decision is not confident, instead of spending a verify on it. |
| `ucMaxRefreshes` | `2` | Refresh budget per attempt when the decision is not confident. |
| `ucDetectIntervalMs` | `1200` | Watcher cadence. |
| `ucVerifyTimeoutMs` | `8000` | Wait for a verify code after a drag. |
| `ucWaitForPopupMs` | `90000` | How long a run waits for the popup to appear. |
| `ucDebug` | `false` | Capture diagnostics per attempt: the exact background and piece images, cues, spread, target, mode, verify code and verify response body, kept in `chrome.storage.local` (`ucLastDebug`, `ucDebugLog`, last 10 records) for offline comparison with the host solver. |

## Published status

The content script keeps a hidden node in the page:

    <div id="uc-inpainting-slider-status" hidden
         data-state="ready|verifying|solved|failed|pausing|refreshing|idle|unsupported|error"
         data-attempt="1" data-target="74.81" data-why="flat_pair(75,75)"
         data-mode="external" data-handle-x="..." data-handle-y="..."
         data-piece-selector="#aliyunCaptcha-puzzle" data-verify-code=""
         data-error="" data-popup="1" data-updated-at="..."></div>

The MCP `mcp_uc_resolve_challenge` tool reads this node over CDP, drives the
trusted pointer through XTest (`xdotool`) when available or CDP mouse events
otherwise when `data-mode` is `external`, and reports the extension's verdict
in its `slider` field.

## Installing

Unpacked, from the UC-2 checkout:

    chrome_extensions/inpainting_slider

In the UC-2-MCP image it is installed at `/opt/uc-extensions/inpainting_slider`
and listed in the solver catalogue, so `mcp_uc_seed_session` with
`install_solvers: true` and `solver_slugs: ["inpainting-slider"]` installs it,
and `mcp_uc_resolve_challenge` with `captcha_kind: "slider"` activates it.

## Tests

    node tests/metrics.test.mjs
    node tests/drag.test.mjs

The metrics suite (34 checks) builds synthetic inpainting scenes (a textured
background with a smooth hole and a piece carrying the original texture),
asserts that the cues and the decision land on the hole, and checks the
decision ordering, the combined agreement paths, border-cue blending, and the
sub-pixel refinement. The drag suite (16 checks) pins the coarse step sizing
and the bracket refinement to be signed toward the target and symmetric about
it. The Rust driver suite `cargo test -p uc-browser --lib slider::` covers the
human-shaped track, step sizing, tolerance default, and bracket refinement
(six tests). The metrics were compared curve-for-curve against the host-side
Python solver that proved the login flow: on the thirteen labelled instances
the Python reference and the extension agree on the target to within 0.02 px
and on the decision reason string.
