/**
 * content.js — Isolated world content script (inside Turnstile iframe)
 * =====================================================================
 * Runs in the ISOLATED extension world inside the Turnstile challenge iframe.
 * Uses MutationObserver to detect when the checkbox/click-target appears,
 * then dispatches a full pointer+mouse event sequence to solve it.
 *
 * Strategies (tried in order):
 *   1. Direct checkbox input[type="checkbox"] click
 *   2. Turnstile's span.mark / .cb-lb wrapper click
 *   3. The #challenge-stage container click
 *   4. Label element associated with the checkbox
 *   5. Any visible clickable element inside the challenge body
 */
(function() {
    'use strict';

    const LOG = '[TurnstileHelper:Content]';
    const MAX_SOLVE_TIME_MS = 90000; // 90 seconds max
    const CLICK_COOLDOWN_MS = 4000;  // Wait between click attempts
    const POLL_INTERVAL_MS = 300;    // How often to check for elements

    let solved = false;
    let lastClickTime = 0;
    let startTime = Date.now();
    let observer = null;
    let pollTimer = null;

    console.log(LOG, 'Injected into frame:', window.location.href);

    // ── Shadow DOM recursive element finder ───────────────────────────────
    function querySelectorDeep(root, selector) {
        if (!root) return null;

        // Try direct querySelector first
        try {
            const direct = root.querySelector(selector);
            if (direct) return direct;
        } catch(e) { /* ignore */ }

        // Traverse shadow roots recursively
        const allElements = root.querySelectorAll ? root.querySelectorAll('*') : [];
        for (const el of allElements) {
            if (el.shadowRoot) {
                const found = querySelectorDeep(el.shadowRoot, selector);
                if (found) return found;
            }
        }
        return null;
    }

    function querySelectorAllDeep(root, selector) {
        const results = [];
        if (!root) return results;

        try {
            const direct = root.querySelectorAll(selector);
            results.push(...direct);
        } catch(e) { /* ignore */ }

        const allElements = root.querySelectorAll ? root.querySelectorAll('*') : [];
        for (const el of allElements) {
            if (el.shadowRoot) {
                results.push(...querySelectorAllDeep(el.shadowRoot, selector));
            }
        }
        return results;
    }

    // ── Element visibility check ──────────────────────────────────────────
    function isVisible(el) {
        if (!el) return false;
        try {
            const rect = el.getBoundingClientRect();
            if (rect.width === 0 && rect.height === 0) return false;
            const style = window.getComputedStyle(el);
            if (style.display === 'none' || style.visibility === 'hidden' || style.opacity === '0') return false;
            return true;
        } catch(e) {
            return false;
        }
    }

    // ── Find the clickable target ─────────────────────────────────────────
    function findClickTarget() {
        // Strategy 1: Direct checkbox
        const checkbox = querySelectorDeep(document, 'input[type="checkbox"]');
        if (checkbox && !checkbox.checked) {
            console.log(LOG, 'Found unchecked checkbox');
            return { element: checkbox, type: 'checkbox' };
        }
        if (checkbox && checkbox.checked) {
            console.log(LOG, 'Checkbox already checked — solved!');
            solved = true;
            return null;
        }

        // Check aria-checked
        const ariaCheckbox = querySelectorDeep(document, '[role="checkbox"]');
        if (ariaCheckbox) {
            const checked = ariaCheckbox.getAttribute('aria-checked');
            if (checked === 'true') {
                console.log(LOG, 'ARIA checkbox already checked — solved!');
                solved = true;
                return null;
            }
            console.log(LOG, 'Found unchecked ARIA checkbox');
            return { element: ariaCheckbox, type: 'aria-checkbox' };
        }

        // Strategy 2: Turnstile wrapper elements
        const wrapperSelectors = [
            'span.mark',
            '.mark',
            '.cb-lb',
            '.ctp-checkbox-label',
            'label[for]',
            '#challenge-stage label',
            '#cf-stage label'
        ];
        for (const sel of wrapperSelectors) {
            const el = querySelectorDeep(document, sel);
            if (el && isVisible(el)) {
                console.log(LOG, 'Found click wrapper:', sel);
                return { element: el, type: 'wrapper:' + sel };
            }
        }

        // Strategy 3: Challenge stage containers
        const containerSelectors = [
            '#challenge-stage',
            '#cf-stage',
            '#challenge-body-text',
            '.spacer[style]'
        ];
        for (const sel of containerSelectors) {
            const el = querySelectorDeep(document, sel);
            if (el && isVisible(el)) {
                console.log(LOG, 'Found container target:', sel);
                return { element: el, type: 'container:' + sel };
            }
        }

        // Strategy 4: Any clickable element with a reasonable size
        const allInputs = querySelectorAllDeep(document, 'input, button, [role="button"], [tabindex]');
        for (const el of allInputs) {
            if (isVisible(el)) {
                const rect = el.getBoundingClientRect();
                if (rect.width >= 10 && rect.height >= 10) {
                    console.log(LOG, 'Found generic clickable element:', el.tagName, el.className);
                    return { element: el, type: 'generic-clickable' };
                }
            }
        }

        return null;
    }

    // ── Dispatch a realistic click event sequence ─────────────────────────
    function dispatchRealisticClick(element) {
        if (!element || !isVisible(element)) return false;

        try {
            const rect = element.getBoundingClientRect();
            // Add slight randomness to click position (avoid exact center)
            const offsetX = rect.width * (0.3 + Math.random() * 0.4);
            const offsetY = rect.height * (0.3 + Math.random() * 0.4);
            const clientX = rect.left + offsetX;
            const clientY = rect.top + offsetY;
            const screenX = window.screenX + clientX;
            const screenY = window.screenY + clientY;

            const commonProps = {
                bubbles: true,
                cancelable: true,
                view: window,
                clientX: clientX,
                clientY: clientY,
                screenX: screenX,
                screenY: screenY,
                offsetX: offsetX,
                offsetY: offsetY,
                button: 0,
                buttons: 1,
                detail: 1
            };

            // Focus the element first
            try { element.focus(); } catch(e) { /* ignore */ }

            // Full event sequence: pointer → mouse → click
            const events = [
                new PointerEvent('pointerover',  { ...commonProps, pointerId: 1, pointerType: 'mouse' }),
                new MouseEvent('mouseover',      commonProps),
                new PointerEvent('pointerenter', { ...commonProps, pointerId: 1, pointerType: 'mouse', bubbles: false }),
                new MouseEvent('mouseenter',     { ...commonProps, bubbles: false }),
                new PointerEvent('pointermove',  { ...commonProps, pointerId: 1, pointerType: 'mouse' }),
                new MouseEvent('mousemove',      commonProps),
                new PointerEvent('pointerdown',  { ...commonProps, pointerId: 1, pointerType: 'mouse' }),
                new MouseEvent('mousedown',      commonProps),
                new PointerEvent('pointerup',    { ...commonProps, pointerId: 1, pointerType: 'mouse', buttons: 0 }),
                new MouseEvent('mouseup',        { ...commonProps, buttons: 0 }),
                new MouseEvent('click',          { ...commonProps, buttons: 0 }),
            ];

            for (const ev of events) {
                element.dispatchEvent(ev);
            }

            // Also try the native .click() as a belt-and-suspenders fallback
            setTimeout(() => {
                try { element.click(); } catch(e) { /* ignore */ }
            }, 50);

            console.log(LOG, 'Click sequence dispatched at', Math.round(clientX), Math.round(clientY));
            return true;
        } catch (e) {
            console.error(LOG, 'Click dispatch error:', e);
            return false;
        }
    }

    // ── Check if already solved ───────────────────────────────────────────
    function checkIfSolved() {
        // Check for checked checkbox
        const checkbox = querySelectorDeep(document, 'input[type="checkbox"]');
        if (checkbox && checkbox.checked) return true;

        // Check aria-checked
        const ariaCheckbox = querySelectorDeep(document, '[role="checkbox"][aria-checked="true"]');
        if (ariaCheckbox) return true;

        // Check for success indicators
        const successSelectors = [
            '.success-circle',
            '.check-circle',
            '[data-action="managed"]',
            '.clearfix.ctp-checkbox-container.success'
        ];
        for (const sel of successSelectors) {
            const el = querySelectorDeep(document, sel);
            if (el) return true;
        }

        return false;
    }

    // ── Main solver loop ──────────────────────────────────────────────────
    function attemptSolve() {
        if (solved) return;
        if (Date.now() - startTime > MAX_SOLVE_TIME_MS) {
            console.log(LOG, 'Max solve time exceeded. Stopping.');
            cleanup();
            return;
        }

        // First check if already solved (maybe by another mechanism)
        if (checkIfSolved()) {
            console.log(LOG, 'Challenge already solved!');
            solved = true;
            notifyParent('solved');
            cleanup();
            return;
        }

        // Check cooldown
        if (Date.now() - lastClickTime < CLICK_COOLDOWN_MS) {
            return; // Wait for cooldown
        }

        const target = findClickTarget();
        if (!target) {
            return; // No target found yet, keep polling
        }

        console.log(LOG, 'Attempting click on:', target.type);
        const clicked = dispatchRealisticClick(target.element);
        if (clicked) {
            lastClickTime = Date.now();

            // Check if solved after a short delay
            setTimeout(() => {
                if (checkIfSolved()) {
                    console.log(LOG, 'Challenge SOLVED after click!');
                    solved = true;
                    notifyParent('solved');
                    cleanup();
                }
            }, 2000);
        }
    }

    // ── Notify parent page via postMessage ─────────────────────────────────
    function notifyParent(status) {
        try {
            window.parent.postMessage({
                type: 'turnstile-helper-status',
                status: status,
                timestamp: Date.now()
            }, '*');
        } catch(e) { /* cross-origin, ignore */ }
    }

    // ── Cleanup ───────────────────────────────────────────────────────────
    function cleanup() {
        if (observer) {
            observer.disconnect();
            observer = null;
        }
        if (pollTimer) {
            clearInterval(pollTimer);
            pollTimer = null;
        }
    }

    // ── Start solving ─────────────────────────────────────────────────────

    // 1. Set up MutationObserver to react to DOM changes
    observer = new MutationObserver((mutations) => {
        if (solved) return;
        // When DOM changes, try to solve
        attemptSolve();
    });

    observer.observe(document.documentElement || document.body || document, {
        childList: true,
        subtree: true,
        attributes: true,
        attributeFilter: ['class', 'style', 'aria-checked', 'checked', 'data-action']
    });

    // 2. Also poll at regular intervals as backup
    pollTimer = setInterval(attemptSolve, POLL_INTERVAL_MS);

    // 3. Run immediately
    attemptSolve();

    // 4. Safety timeout
    setTimeout(() => {
        if (!solved) {
            console.log(LOG, 'Global timeout reached. Cleaning up.');
            cleanup();
        }
    }, MAX_SOLVE_TIME_MS);

    console.log(LOG, 'Solver initialized. Watching for Turnstile challenge elements...');
})();
