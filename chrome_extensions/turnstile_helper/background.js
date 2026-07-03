/**
 * background.js — Extension service worker
 * ==========================================
 * Manages extension lifecycle, logs activity, and can programmatically
 * inject content scripts into frames that the static manifest rules
 * might miss (e.g. dynamically created iframes).
 */

const LOG = '[TurnstileHelper:BG]';

// ── Log extension install/update ──────────────────────────────────────
chrome.runtime.onInstalled.addListener((details) => {
    console.log(LOG, `Extension ${details.reason}. Version: ${chrome.runtime.getManifest().version}`);
});

// ── Listen for navigation events to detect Turnstile frames ───────────
chrome.webNavigation.onCommitted.addListener((details) => {
    const url = details.url || '';
    if (url.includes('challenges.cloudflare.com') || url.includes('cdn-cgi/challenge-platform')) {
        console.log(LOG, `Turnstile frame navigated: tabId=${details.tabId}, frameId=${details.frameId}, url=${url}`);
    }
}, {
    url: [
        { urlContains: 'challenges.cloudflare.com' },
        { urlContains: 'cdn-cgi/challenge-platform' }
    ]
});

// ── Listen for web requests to detect challenge loads ─────────────────
chrome.webRequest.onCompleted.addListener((details) => {
    if (details.type === 'sub_frame') {
        console.log(LOG, `Challenge sub_frame loaded: ${details.url} (tab: ${details.tabId})`);
    }
}, {
    urls: [
        '*://challenges.cloudflare.com/*',
        '*://*.cloudflare.com/cdn-cgi/challenge-platform/*'
    ]
});

console.log(LOG, 'Service worker started. Monitoring for Turnstile challenge frames.');
