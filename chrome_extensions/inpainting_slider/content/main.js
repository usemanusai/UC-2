'use strict';

// Orchestrator for the inpainting slider solver.
//
// One run watches for the slider popup, locates the gap from the two captcha
// images, publishes the target, drives the drag (in the page, or hands it to
// the MCP session in external mode), reads the verify code, and refreshes an
// ambiguous or rejected instance before the next attempt.

(function () {
  const UC = (globalThis.UCSlider = globalThis.UCSlider || {});
  if (UC.main) return;

  const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
  const DEFAULTS = {
    ucAutoSolve: true,
    ucDragMode: 'synthetic',
    ucTargetHost: '',
    ucTargetPath: '',
    ucMaxAttempts: 4,
    ucF001PauseMs: 75000,
    ucWrongPositionPauseMs: 90000,
    ucSolvedCooldownMs: 25000,
    ucTerminalCooldownMs: 600000,
    ucRefreshOnAmbiguous: true,
    ucMaxRefreshes: 2,
    ucDetectIntervalMs: 1200,
    ucVerifyTimeoutMs: 8000,
    ucWaitForPopupMs: 90000
  };

  let settings = Object.assign({}, DEFAULTS);
  let running = false;
  let stopped = false;
  let watcher = null;
  let pauseWake = null;
  let solvedUntil = 0;

  function loadSettings() {
    return new Promise((resolve) => {
      try {
        chrome.storage.local.get(null, (values) => {
          settings = Object.assign({}, DEFAULTS, values || {});
          resolve(settings);
        });
      } catch (error) {
        resolve(settings);
      }
    });
  }

  function hostAllowed() {
    const target = String(settings.ucTargetHost || '').trim().toLowerCase();
    if (!target) return true;
    const host = location.hostname.toLowerCase();
    return host === target || host.endsWith('.' + target);
  }

  function active() {
    return settings.ucAutoSolve !== false && hostAllowed();
  }

  async function sleepInterruptible(ms) {
    const deadline = Date.now() + ms;
    while (Date.now() < deadline && !stopped) {
      const slice = Math.min(1000, deadline - Date.now());
      await new Promise((resolve) => {
        pauseWake = resolve;
        setTimeout(resolve, slice);
      });
      pauseWake = null;
    }
  }

  async function waitForPopup(timeoutMs) {
    const deadline = Date.now() + timeoutMs;
    while (Date.now() < deadline && !stopped) {
      const widget = UC.dom.detect();
      if (widget) return widget;
      await sleep(Math.max(200, Number(settings.ucDetectIntervalMs) || 1200));
    }
    return null;
  }

  // Wait for the verify code, the popup closing, or the deadline.
  async function waitOutcome(widget, timeoutMs) {
    const deadline = Date.now() + timeoutMs;
    while (Date.now() < deadline && !stopped) {
      const code = UC.verify.latest().code;
      if (code) return { outcome: 'verify_code', code: code };
      if (!UC.dom.popupVisible(widget)) {
        await sleep(600);
        const late = UC.verify.latest().code;
        return { outcome: 'popup_closed', code: late || '' };
      }
      await sleep(200);
    }
    return { outcome: stopped ? 'stopped' : 'timeout', code: UC.verify.latest().code || '' };
  }

  function failureCode(code) {
    return code === 'F001' || code === 'F015' || (code !== '' && code !== 'T001');
  }

  async function ensureFreshInstance(widget, previousSrc) {
    const current = UC.dom.backgroundSrc(widget);
    if (current && current !== previousSrc) return { rotated: true };
    const result = await UC.verify.refresh(widget, 8000);
    return { rotated: result.ok, result: result };
  }

  async function waitForStable(widget, timeoutMs) {
    const deadline = Date.now() + (timeoutMs || 6000);
    let lastKey = '';
    let stableSince = 0;
    let latest = widget;
    while (Date.now() < deadline) {
      const current = UC.dom.detect();
      if (!current) return null;
      if (current.family !== 'aliyun') return current;
      latest = current;
      const bgSrc = UC.dom.backgroundSrc(current);
      const pzSrc = UC.dom.pieceSrc(current);
      const bg = current.background;
      const pz = current.piece;
      const loaded = Boolean(bg && pz && bg.complete && pz.complete && bg.naturalWidth > 0 && pz.naturalWidth > 0);
      const atRest = Math.abs(UC.dom.pieceOffset(current)) <= 0.5;
      const real = Boolean(bgSrc && pzSrc && !bgSrc.startsWith('data:') && !pzSrc.startsWith('data:'));
      const key = bgSrc + '|' + pzSrc + '|' + (atRest ? 'rest' : 'moving');
      if (loaded && atRest && real && key === lastKey) {
        if (!stableSince) stableSince = Date.now();
        if (Date.now() - stableSince >= 1000) return current;
      } else {
        lastKey = key;
        stableSince = 0;
      }
      await sleep(250);
    }
    return latest;
  }

  async function solveAttempt(widget, attempt) {
    // A driver outside the page may switch the mode while a run is already in
    // flight (the MCP session writes chrome.storage before it calls in), so the
    // mode is read again right before the drag is chosen.
    await loadSettings();
    const mode = settings.ucDragMode === 'external' ? 'external' : 'synthetic';
    const stable = await waitForStable(widget, 6000);
    if (!stable) return { result: 'failed' };
    widget = stable;
    UC.verify.reset();
    UC.status.publish(
      { state: 'detecting', attempt: attempt, verifyCode: '', error: '', popup: '1', mode: mode },
      'attempt ' + attempt + ' detecting'
    );

    const bgSrc = UC.dom.backgroundSrc(widget);
    const pzSrc = UC.dom.pieceSrc(widget);
    if (!bgSrc || !pzSrc) {
      UC.status.publish({ state: 'error', error: 'captcha images not found' }, 'background or piece image missing');
      return { result: 'failed' };
    }
    const [bg, pz] = await Promise.all([UC.images.load(bgSrc), UC.images.load(pzSrc)]);
    const metrics = UC.metrics.computeMetrics(bg, pz);
    const decision = UC.decide(metrics);
    UC.status.publish(
      {
        pieceWidth: metrics.piece.w,
        bgWidth: bg.width,
        target: decision.target,
        why: decision.why,
        confident: String(decision.confident)
      },
      'piece ' + metrics.piece.w + 'x' + metrics.piece.h + ' target ' + decision.target + ' via ' + decision.why
    );

    let debugAt = 0;
    if (settings.ucDebug) {
      // Diagnostic capture: the exact images, metrics, and target this attempt
      // used, so an offline run can compare the estimate with the verify code.
      try {
        debugAt = Date.now();
        const record = {
            at: debugAt,
            attempt: attempt,
            target: decision.target,
            why: decision.why,
            cues: decision.cues,
            spread: decision.spread,
            piece: metrics.piece,
            boundary: metrics.boundary,
            smooth: metrics.smooth,
            anomaly: metrics.anomaly,
            corr: metrics.corr,
            detail: metrics.detail,
            bgSrc: bgSrc,
            pzSrc: pzSrc,
            bgWidth: bg.width,
            bgHeight: bg.height
        };
        chrome.storage.local.get(['ucDebugLog'], (stored) => {
          const log = Array.isArray(stored && stored.ucDebugLog) ? stored.ucDebugLog : [];
          log.push(record);
          chrome.storage.local.set({ ucLastDebug: record, ucDebugLog: log.slice(-10) });
        });
      } catch (error) {
        // Diagnostics are best effort.
      }
    }

    let refreshes = 0;
    while (!decision.confident && settings.ucRefreshOnAmbiguous && refreshes < (Number(settings.ucMaxRefreshes) || 0)) {
      refreshes += 1;
      UC.status.publish({ state: 'refreshing' }, 'ambiguous instance, refreshing ' + refreshes);
      await UC.verify.refresh(widget, 8000);
      await sleep(2500);
      const freshWidget = UC.dom.detect();
      if (!freshWidget) return { result: 'failed' };
      return solveAttempt(freshWidget, attempt);
    }

    // A rotation can leave the piece at the previous instance's offset while
    // the handle returns to rest; dragging from there would move the handle
    // below its rest position, which the widget ignores. Refresh the instance
    // so the piece starts at zero like a fresh popup.
    if (Math.abs(UC.dom.pieceOffset(widget)) > 0.5) {
      UC.status.publish({ state: 'refreshing' }, 'piece not at rest, refreshing');
      await UC.verify.refresh(widget, 8000);
      await sleep(2500);
      const resetWidget = UC.dom.detect();
      if (!resetWidget) return { result: 'failed' };
      return solveAttempt(resetWidget, attempt);
    }

    let handle = UC.dom.handleCenter(widget);
    if (!handle) {
      // The widget animates its handle in; give it a moment before giving up.
      for (let wait = 0; wait < 6 && !handle; wait += 1) {
        await sleep(500);
        const refreshed = UC.dom.detect();
        handle = refreshed ? UC.dom.handleCenter(refreshed) : null;
      }
    }
    if (!handle) {
      UC.status.publish({ state: 'error', error: 'slider handle has no visible box' }, 'handle missing');
      return { result: 'retry' };
    }
    UC.status.publish(
      {
        state: 'ready',
        mode: mode,
        handleX: handle.x,
        handleY: handle.y,
        pieceSelector: UC.dom.ALIYUN.piece
      },
      'ready target=' + decision.target + ' handle=' + handle.x.toFixed(1) + ',' + handle.y.toFixed(1)
    );

    let dragReport = null;
    if (mode === 'synthetic') {
      dragReport = await UC.drag.dragTo(widget, decision.target, {}, null);
      UC.status.publish(
        { state: 'verifying' },
        'dragged dx=' + dragReport.dx.toFixed(1) + ' final=' + dragReport.finalPiece + ' residual=' + dragReport.residualPx.toFixed(2)
      );
    }
    let timeoutMs = Number(settings.ucVerifyTimeoutMs) || 8000;
    if (mode === 'external') timeoutMs = Math.max(timeoutMs, 15000);
    let outcome = await waitOutcome(widget, timeoutMs);

    if (mode === 'external' && outcome.outcome === 'timeout' && !stopped) {
      // No driver picked the target up: solve it in the page instead.
      UC.status.publish({ state: 'dragging' }, 'external driver idle, dragging in page');
      dragReport = await UC.drag.dragTo(widget, decision.target, {}, null);
      UC.status.publish(
        { state: 'verifying' },
        'dragged dx=' + dragReport.dx.toFixed(1) + ' final=' + dragReport.finalPiece + ' residual=' + dragReport.residualPx.toFixed(2)
      );
      outcome = await waitOutcome(widget, Number(settings.ucVerifyTimeoutMs) || 8000);
    }

    const code = outcome.code || '';
    UC.status.publish({ verifyCode: code }, 'outcome ' + outcome.outcome + ' code=' + (code || 'none'));
    if (settings.ucDebug && debugAt) {
      try {
        chrome.storage.local.get(['ucDebugLog'], (stored) => {
          const log = Array.isArray(stored && stored.ucDebugLog) ? stored.ucDebugLog : [];
          for (let i = log.length - 1; i >= 0; i -= 1) {
            if (log[i] && log[i].at === debugAt) {
              log[i].verifyCode = code || outcome.outcome;
              log[i].verifyBody = String((UC.verify.latest() || {}).body || '').slice(0, 600);
              log[i].mode = mode;
              break;
            }
          }
          chrome.storage.local.set({ ucDebugLog: log.slice(-12) });
        });
      } catch (error) {
        // Diagnostics are best effort.
      }
    }
    if (code === 'T001' || (outcome.outcome === 'popup_closed' && !failureCode(code))) {
      solvedUntil = Date.now() + (Number(settings.ucSolvedCooldownMs) || 25000);
      UC.status.publish({ state: 'solved', popup: '0' }, 'solved');
      return { result: 'solved' };
    }
    if (outcome.outcome === 'stopped') return { result: 'failed' };
    return { result: 'retry', code: code, bgSrc: bgSrc };
  }

  async function run(reason) {
    if (running) return;
    if (!active()) return;
    running = true;
    stopped = false;
    try {
      const waitMs = Number(settings.ucWaitForPopupMs) || 90000;
      const widget = await waitForPopup(waitMs);
      if (!widget) {
        UC.status.publish({ state: 'idle', popup: '0' }, 'no slider popup within ' + waitMs + 'ms (' + (reason || 'watcher') + ')');
        return;
      }
      if (widget.family !== 'aliyun') {
        UC.status.publish(
          { state: 'unsupported', error: 'slider family ' + widget.family + ' is detected but not solved by this build' },
          'unsupported slider family ' + widget.family
        );
        return;
      }
      const maxAttempts = Math.max(1, Number(settings.ucMaxAttempts) || 4);
      let lastBg = '';
      for (let attempt = 1; attempt <= maxAttempts && !stopped; attempt += 1) {
        const current = UC.dom.detect();
        if (!current) {
          UC.status.publish({ state: 'idle', popup: '0' }, 'popup gone before attempt ' + attempt);
          return;
        }
        const outcome = await solveAttempt(current, attempt);
        if (outcome.result === 'solved') return;
        if (outcome.result === 'failed') {
          solvedUntil = Date.now() + (Number(settings.ucTerminalCooldownMs) || 600000);
          return;
        }
        const code = outcome.code || '';
        if (code === 'F011' || code === 'F010' || code === 'F001' || code === 'F009') {
          solvedUntil = Date.now() + (Number(settings.ucTerminalCooldownMs) || 600000);
          UC.status.publish({ state: 'failed', verifyCode: code, error: 'blocked ' + code }, code + ' stopping retries');
          return;
        }
        if (attempt >= maxAttempts) break;
        const pause = Number(settings.ucWrongPositionPauseMs) || 90000;
        UC.status.publish({ state: 'pausing', error: '' }, 'pause ' + pause + 'ms after ' + (code || 'no verify code'));
        await sleepInterruptible(pause);
        if (stopped) return;
        const fresh = UC.dom.detect();
        if (!fresh) {
          UC.status.publish({ state: 'idle', popup: '0' }, 'popup gone during pause');
          return;
        }
        lastBg = outcome.bgSrc || UC.dom.backgroundSrc(fresh);
        const rotation = await ensureFreshInstance(fresh, lastBg);
        UC.status.publish({ state: 'refreshing' }, rotation.rotated ? 'fresh instance ready' : 'refresh did not change the instance');
      }
      if (!stopped) {
        solvedUntil = Date.now() + (Number(settings.ucTerminalCooldownMs) || 600000);
        UC.status.publish({ state: 'failed', error: 'attempts exhausted' }, 'attempts exhausted');
      }
    } catch (error) {
      solvedUntil = Date.now() + (Number(settings.ucTerminalCooldownMs) || 600000);
      UC.status.publish(
        { state: 'error', error: String(error && error.message ? error.message : error) },
        'error ' + String(error && error.message ? error.message : error)
      );
    } finally {
      running = false;
    }
  }

  function watch() {
    if (watcher) clearInterval(watcher);
    watcher = setInterval(() => {
      if (running || !active() || Date.now() < solvedUntil) return;
      const widget = UC.dom.detect();
      if (widget && widget.family === 'aliyun') {
        run('watcher');
      } else if (widget && UC.status.read().state.state !== 'unsupported') {
        UC.status.publish(
          { state: 'unsupported', error: 'slider family ' + widget.family + ' is detected but not solved by this build' },
          'unsupported slider family ' + widget.family
        );
      }
    }, Math.max(300, Number(settings.ucDetectIntervalMs) || 1200));
  }

  chrome.runtime.onMessage.addListener((message, sender, sendResponse) => {
    if (!message || typeof message !== 'object') return false;
    if (message.type === 'uc-run') {
      loadSettings().then(() => run('popup'));
      sendResponse({ ok: true });
      return false;
    }
    if (message.type === 'uc-stop') {
      stopped = true;
      if (pauseWake) pauseWake();
      UC.status.publish({ state: 'idle' }, 'stopped from popup');
      sendResponse({ ok: true });
      return false;
    }
    if (message.type === 'uc-status-request') {
      sendResponse(UC.status.read());
      return false;
    }
    return false;
  });

  chrome.storage.onChanged.addListener((changes, area) => {
    if (area !== 'local') return;
    loadSettings().then(() => {
      if (!active() && running) {
        stopped = true;
        if (pauseWake) pauseWake();
      }
    });
  });

  loadSettings().then(() => {
    watch();
    if (active()) {
      const widget = UC.dom.detect();
      if (widget) run('load');
    }
  });

  UC.main = { run: run, active: active, settings: () => settings };
})();
