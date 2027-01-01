'use strict';

// Popup controller: renders the solver state the content script publishes and
// edits the settings the MCP session and the content script both read from
// chrome.storage.local.

const DEFAULTS = {
  ucAutoSolve: true,
  ucDragMode: 'synthetic',
  ucTargetHost: '',
  ucMaxAttempts: 4,
  ucF001PauseMs: 75000,
  ucWrongPositionPauseMs: 90000,
  ucSolvedCooldownMs: 25000,
  ucTerminalCooldownMs: 600000,
  ucRefreshOnAmbiguous: true,
  ucMaxRefreshes: 2,
  ucVerifyTimeoutMs: 8000
};

const FIELDS = ['ucAutoSolve', 'ucDragMode', 'ucTargetHost', 'ucMaxAttempts', 'ucF001PauseMs', 'ucWrongPositionPauseMs', 'ucRefreshOnAmbiguous', 'ucMaxRefreshes', 'ucVerifyTimeoutMs'];

function activeTab() {
  return new Promise((resolve) => {
    chrome.tabs.query({ active: true, currentWindow: true }, (tabs) => resolve(tabs && tabs[0] ? tabs[0] : null));
  });
}

function readSettings() {
  return new Promise((resolve) => {
    chrome.storage.local.get(null, (values) => resolve(Object.assign({}, DEFAULTS, values || {})));
  });
}

function writeSettings(values) {
  return new Promise((resolve) => {
    chrome.storage.local.set(values, () => resolve());
  });
}

function renderSettings(values) {
  for (const field of FIELDS) {
    const element = document.getElementById(field);
    if (!element) continue;
    if (element.type === 'checkbox') element.checked = values[field] !== false && values[field] !== false;
    else element.value = values[field] === undefined ? '' : values[field];
  }
  const auto = document.getElementById('ucAutoSolve');
  auto.checked = values.ucAutoSolve !== false;
}

function collectSettings() {
  const values = {};
  for (const field of FIELDS) {
    const element = document.getElementById(field);
    if (!element) continue;
    if (element.type === 'checkbox') values[field] = element.checked;
    else if (element.type === 'number') values[field] = Number(element.value) || DEFAULTS[field];
    else values[field] = element.value;
  }
  return values;
}

function renderStatus(status) {
  const state = (status && status.state) || {};
  const set = (id, value) => {
    const element = document.getElementById(id);
    if (element) element.textContent = value === undefined || value === null || value === '' ? '-' : String(value);
  };
  set('status-state', state.state);
  set('status-attempt', state.attempt);
  set('status-target', state.target);
  set('status-why', state.why);
  set('status-code', state.verifyCode);
  set('status-error', state.error);
  set('status-updated', state.updatedAt ? new Date(state.updatedAt).toLocaleTimeString() : '');
  set('status-url', status && status.url ? status.url : '');
  const badge = document.getElementById('badge');
  const name = String(state.state || 'idle');
  badge.textContent = name;
  badge.className = 'badge ' + name;
  const log = document.getElementById('log');
  log.textContent = status && Array.isArray(status.log) && status.log.length ? status.log.join('\n') : '-';
}

function requestStatus() {
  return activeTab().then((tab) => {
    if (!tab || tab.id === undefined) return null;
    return new Promise((resolve) => {
      chrome.tabs.sendMessage(tab.id, { type: 'uc-status-request' }, (response) => {
        if (chrome.runtime.lastError || !response) {
          chrome.storage.local.get(['ucLastRun'], (values) => {
            const last = values && values.ucLastRun;
            resolve(last ? { state: { state: last.state, attempt: last.attempt, target: last.target, why: last.why, verifyCode: last.verifyCode, error: last.error, updatedAt: last.updatedAt }, log: last.log || [], url: last.url } : null);
          });
          return;
        }
        resolve(response);
      });
    });
  });
}

function sendToTab(message) {
  return activeTab().then((tab) => {
    if (!tab || tab.id === undefined) return;
    chrome.tabs.sendMessage(tab.id, message, () => {
      void chrome.runtime.lastError;
    });
  });
}

document.addEventListener('DOMContentLoaded', () => {
  readSettings().then(renderSettings);
  requestStatus().then(renderStatus);
  document.getElementById('run').addEventListener('click', () => sendToTab({ type: 'uc-run' }).then(() => setTimeout(() => requestStatus().then(renderStatus), 400)));
  document.getElementById('stop').addEventListener('click', () => sendToTab({ type: 'uc-stop' }).then(() => setTimeout(() => requestStatus().then(renderStatus), 300)));
  document.getElementById('refresh').addEventListener('click', () => requestStatus().then(renderStatus));
  document.getElementById('save').addEventListener('click', () => {
    const values = collectSettings();
    writeSettings(values).then(() => {
      const saved = document.getElementById('saved');
      saved.textContent = 'saved';
      setTimeout(() => { saved.textContent = ''; }, 1500);
    });
  });
  setInterval(() => requestStatus().then(renderStatus), 1000);
});
