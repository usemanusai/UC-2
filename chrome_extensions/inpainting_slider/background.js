'use strict';

// Service worker for the UC inpainting slider solver.
//
// Two jobs: keep the settings defaults in chrome.storage.local and fetch
// captcha images for the content script. The fetch lives here because an
// extension-context fetch carries the host permissions and is not subject to
// the page's CORS policy, so the canvas the content script draws stays clean.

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
  ucDebug: false
};

function ensureDefaults() {
  return chrome.storage.local.get(null).then((stored) => {
    const missing = {};
    for (const key of Object.keys(DEFAULTS)) {
      if (stored[key] === undefined) missing[key] = DEFAULTS[key];
    }
    if (Object.keys(missing).length === 0) return stored;
    return chrome.storage.local.set(missing).then(() => Object.assign({}, stored, missing));
  });
}

function arrayBufferToBase64(buffer) {
  const bytes = new Uint8Array(buffer);
  const chunk = 0x8000;
  let binary = '';
  for (let i = 0; i < bytes.length; i += chunk) {
    binary += String.fromCharCode.apply(null, bytes.subarray(i, i + chunk));
  }
  return btoa(binary);
}

async function fetchImage(url) {
  if (!url) return { ok: false, error: 'no url' };
  if (url.startsWith('data:')) return { ok: true, dataUrl: url };
  try {
    const response = await fetch(url, { credentials: 'include', cache: 'no-store' });
    if (!response.ok) return { ok: false, error: 'http ' + response.status };
    const buffer = await response.arrayBuffer();
    const type = response.headers.get('content-type') || 'image/png';
    return { ok: true, dataUrl: 'data:' + type + ';base64,' + arrayBufferToBase64(buffer) };
  } catch (error) {
    return { ok: false, error: String(error && error.message ? error.message : error) };
  }
}

chrome.runtime.onInstalled.addListener(() => {
  ensureDefaults().catch(() => {});
});

chrome.runtime.onStartup.addListener(() => {
  ensureDefaults().catch(() => {});
});

chrome.runtime.onMessage.addListener((message, sender, sendResponse) => {
  if (!message || typeof message !== 'object') return false;
  if (message.type === 'uc-fetch-image') {
    fetchImage(message.url).then(sendResponse);
    return true;
  }
  if (message.type === 'uc-defaults') {
    ensureDefaults().then((values) => sendResponse({ ok: true, values })).catch((error) => sendResponse({ ok: false, error: String(error) }));
    return true;
  }
  if (message.type === 'uc-badge') {
    const text = message.text || '';
    if (sender.tab && sender.tab.id !== undefined) {
      chrome.action.setBadgeText({ tabId: sender.tab.id, text }).catch(() => {});
      chrome.action.setBadgeBackgroundColor({ tabId: sender.tab.id, color: message.color || '#0b7285' }).catch(() => {});
    }
    sendResponse({ ok: true });
    return false;
  }
  return false;
});

ensureDefaults().catch(() => {});
