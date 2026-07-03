/**
 * host_observer.js — Parent page observer
 * =========================================
 * Runs on the HOST page (e.g. onlyfans.com login page) in the isolated world.
 * Watches for Turnstile iframes being injected into the DOM (including inside
 * Shadow DOMs) and logs their presence. Also listens for postMessage from the
 * content.js running inside the Turnstile iframe to know when it's solved.
 */
(function() {
    'use strict';

    const LOG = '[TurnstileHelper:Host]';
    let turnstileDetected = false;

    // ── Listen for solution messages from the iframe content script ────────
    window.addEventListener('message', function(event) {
        if (event.data && event.data.type === 'turnstile-helper-status') {
            console.log(LOG, 'Received status from Turnstile iframe:', event.data.status);
            if (event.data.status === 'solved') {
                turnstileDetected = false;
                console.log(LOG, 'Turnstile challenge reported SOLVED by extension.');
            }
        }
    });

    // ── Scan for Turnstile iframes (including inside Shadow DOMs) ─────────
    function findTurnstileFrames(root) {
        const frames = [];
        if (!root) return frames;

        try {
            const iframes = root.querySelectorAll('iframe');
            for (const iframe of iframes) {
                const src = iframe.getAttribute('src') || '';
                if (src.includes('challenges.cloudflare.com') || src.includes('cdn-cgi/challenge-platform')) {
                    frames.push(iframe);
                }
            }
        } catch(e) { /* ignore */ }

        // Traverse Shadow DOMs
        try {
            const allElements = root.querySelectorAll('*');
            for (const el of allElements) {
                if (el.shadowRoot) {
                    frames.push(...findTurnstileFrames(el.shadowRoot));
                }
            }
        } catch(e) { /* ignore */ }

        return frames;
    }

    function scanForTurnstile() {
        const frames = findTurnstileFrames(document);
        if (frames.length > 0 && !turnstileDetected) {
            turnstileDetected = true;
            console.log(LOG, `Detected ${frames.length} Turnstile iframe(s) on host page.`);
            for (const frame of frames) {
                console.log(LOG, '  iframe src:', frame.getAttribute('src'));
                // Ensure the iframe is visible (some sites hide it)
                try {
                    const rect = frame.getBoundingClientRect();
                    console.log(LOG, `  iframe dimensions: ${rect.width}x${rect.height} at (${rect.left}, ${rect.top})`);
                } catch(e) { /* ignore */ }
            }
        }
    }

    // ── MutationObserver on the host page ──────────────────────────────────
    const observer = new MutationObserver(() => {
        scanForTurnstile();
    });

    observer.observe(document.documentElement || document.body || document, {
        childList: true,
        subtree: true
    });

    // Initial scan
    scanForTurnstile();

    // Periodic scan as backup (Shadow DOM mutations may not trigger MutationObserver)
    setInterval(scanForTurnstile, 2000);

    console.log(LOG, 'Host page observer active. Watching for Turnstile iframes...');
})();
