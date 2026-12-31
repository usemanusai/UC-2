'use strict';

// Verify-response observation and captcha refresh.
//
// The injected hook posts every verify response body; this module extracts
// the VerifyCode and exposes a wait that ends as soon as a code arrives, the
// popup closes, or the deadline passes. Refreshing clicks the widget's own
// refresh button and waits for the background image to change, so the next
// attempt runs on a fresh instance.

(function () {
  const UC = (globalThis.UCSlider = globalThis.UCSlider || {});
  const SOURCE = 'uc-inpainting-slider';
  const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

  const state = {
    lastCode: '',
    lastBody: '',
    lastAt: 0,
    waiters: []
  };

  function extractCode(body) {
    const direct = /"VerifyCode"\s*:\s*"([^"]+)"/.exec(body);
    if (direct) return direct[1];
    const escaped = /\\"VerifyCode\\"\s*:\s*\\"([^\\"]+)\\"/.exec(body);
    if (escaped) return escaped[1];
    return '';
  }

  function record(body) {
    const code = extractCode(body);
    if (!code) return;
    state.lastCode = code;
    state.lastBody = body.slice(0, 600);
    state.lastAt = Date.now();
    const waiters = state.waiters.slice();
    state.waiters.length = 0;
    for (const waiter of waiters) waiter(code);
  }

  window.addEventListener('message', (event) => {
    if (event.source !== window) return;
    const data = event.data;
    if (!data || data.source !== SOURCE || data.type !== 'verify') return;
    record(String(data.body || ''));
  });

  function reset() {
    state.lastCode = '';
    state.lastBody = '';
    state.lastAt = 0;
  }

  function latest() {
    return { code: state.lastCode, body: state.lastBody, at: state.lastAt };
  }

  function waitForCode(timeoutMs) {
    if (state.lastCode) return Promise.resolve(state.lastCode);
    return new Promise((resolve) => {
      let settled = false;
      const timer = setTimeout(() => {
        if (settled) return;
        settled = true;
        resolve('');
      }, Math.max(1, timeoutMs));
      state.waiters.push((code) => {
        if (settled) return;
        settled = true;
        clearTimeout(timer);
        resolve(code);
      });
    });
  }

  function clickElement(element) {
    if (!element) return false;
    const rect = element.getBoundingClientRect();
    const x = rect.x + rect.width / 2;
    const y = rect.y + rect.height / 2;
    const options = { bubbles: true, cancelable: true, view: window, clientX: x, clientY: y, button: 0, detail: 1 };
    element.dispatchEvent(new PointerEvent('pointerdown', Object.assign({ buttons: 1, pointerId: 1, pointerType: 'mouse', isPrimary: true }, options)));
    element.dispatchEvent(new MouseEvent('mousedown', Object.assign({ buttons: 1 }, options)));
    element.dispatchEvent(new PointerEvent('pointerup', Object.assign({ buttons: 0, pointerId: 1, pointerType: 'mouse', isPrimary: true }, options)));
    element.dispatchEvent(new MouseEvent('mouseup', Object.assign({ buttons: 0 }, options)));
    element.dispatchEvent(new MouseEvent('click', Object.assign({ buttons: 0 }, options)));
    return true;
  }

  // Click the widget's refresh control and wait for a new background image.
  async function refresh(widget, timeoutMs) {
    const before = UC.dom.backgroundSrc(widget);
    const button = (widget && widget.refresh) || UC.dom.pick(UC.dom.ALIYUN.refresh);
    if (!button) return { ok: false, reason: 'no_refresh_button', changed: false };
    clickElement(button);
    const deadline = Date.now() + (timeoutMs || 8000);
    while (Date.now() < deadline) {
      await sleep(300);
      const after = UC.dom.backgroundSrc(widget);
      if (after && after !== before) return { ok: true, changed: true, waitedMs: (timeoutMs || 8000) - (deadline - Date.now()) };
    }
    return { ok: false, reason: 'background_unchanged', changed: false };
  }

  UC.verify = {
    record: record,
    extractCode: extractCode,
    reset: reset,
    latest: latest,
    waitForCode: waitForCode,
    refresh: refresh,
    clickElement: clickElement
  };
})();
