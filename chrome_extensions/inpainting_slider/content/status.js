'use strict';

// Published solver state.
//
// Every state change is written to a hidden DOM node in the page, which the
// MCP session reads over CDP to know what the extension found and what it is
// waiting for, and mirrored to chrome.storage.local so the popup can show the
// last run on any tab.

(function () {
  const UC = (globalThis.UCSlider = globalThis.UCSlider || {});
  const NODE_ID = 'uc-inpainting-slider-status';
  const STORAGE_KEY = 'ucLastRun';

  const state = {
    state: 'idle',
    attempt: 0,
    target: '',
    why: '',
    mode: '',
    verifyCode: '',
    handleX: '',
    handleY: '',
    pieceSelector: UC.dom ? UC.dom.ALIYUN.piece : '#aliyunCaptcha-puzzle',
    error: '',
    popup: '0',
    confident: '',
    pieceWidth: '',
    bgWidth: '',
    updatedAt: 0
  };
  const log = [];

  function node() {
    let element = document.getElementById(NODE_ID);
    if (element) return element;
    if (!document.documentElement) return null;
    element = document.createElement('div');
    element.id = NODE_ID;
    element.setAttribute('data-uc-slider', '1');
    element.hidden = true;
    element.style.display = 'none';
    document.documentElement.appendChild(element);
    return element;
  }

  function flush() {
    const element = node();
    if (!element) return;
    for (const key of Object.keys(state)) {
      element.dataset[key] = String(state[key]);
    }
    element.dataset.log = log.slice(-12).join(' | ').slice(0, 1200);
  }

  function publish(patch, message) {
    Object.assign(state, patch || {});
    state.updatedAt = Date.now();
    if (message) {
      log.push(new Date().toISOString().slice(11, 19) + ' ' + message);
      if (log.length > 60) log.shift();
    }
    flush();
    try {
      chrome.storage.local.set({
        [STORAGE_KEY]: {
          state: state.state,
          attempt: state.attempt,
          target: state.target,
          why: state.why,
          verifyCode: state.verifyCode,
          error: state.error,
          updatedAt: state.updatedAt,
          url: location.href,
          log: log.slice(-30)
        }
      });
    } catch (error) {
      // Storage is a mirror; the DOM node is the source of truth.
    }
    try {
      const badge = state.state === 'solved' ? 'OK' : state.state === 'failed' ? '!' : state.state === 'idle' ? '' : '...';
      chrome.runtime.sendMessage({ type: 'uc-badge', text: badge, color: state.state === 'failed' ? '#c92a2a' : '#0b7285' });
    } catch (error) {
      // The worker may be asleep; the badge is cosmetic.
    }
  }

  function read() {
    return { state: Object.assign({}, state), log: log.slice(-30), url: location.href, title: document.title };
  }

  UC.status = { publish: publish, read: read, log: log, node: node };
})();
