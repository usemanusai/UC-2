/**
 * patch.js — MAIN world script
 * ==============================
 * Runs inside the Turnstile iframe's MAIN JS context (same origin as the
 * challenge page script). This gives us access to the real DOM and event
 * system that Turnstile's own code uses.
 *
 * Strategy:
 *   1. Intercept addEventListener so that when Turnstile's code listens for
 *      click/pointerdown/pointerup/mousedown/mouseup events, the listener
 *      receives a wrapped event where isTrusted always returns true.
 *   2. Intercept dispatchEvent to mark dispatched events as "trusted" via
 *      a WeakSet before they reach listeners.
 */
(function() {
    'use strict';

    const LOG_PREFIX = '[TurnstileHelper:MAIN]';

    // ── Track events we dispatch so we can mark them trusted ──────────────
    const _trustedEvents = new WeakSet();

    // ── Wrap event to override isTrusted ──────────────────────────────────
    function wrapEvent(originalEvent) {
        if (!originalEvent) return originalEvent;
        try {
            return new Proxy(originalEvent, {
                get(target, prop, receiver) {
                    if (prop === 'isTrusted') return true;
                    const val = Reflect.get(target, prop, target);
                    if (typeof val === 'function') return val.bind(target);
                    return val;
                }
            });
        } catch (e) {
            return originalEvent;
        }
    }

    // ── Patch addEventListener ────────────────────────────────────────────
    const _origAddEventListener = EventTarget.prototype.addEventListener;
    const INTERCEPT_TYPES = new Set([
        'click', 'mousedown', 'mouseup', 'pointerdown', 'pointerup',
        'pointermove', 'mousemove', 'touchstart', 'touchend', 'touchmove',
        'keydown', 'keyup', 'keypress', 'input', 'change', 'focus', 'blur'
    ]);

    EventTarget.prototype.addEventListener = function(type, listener, options) {
        if (INTERCEPT_TYPES.has(type) && typeof listener === 'function') {
            const wrappedListener = function(event) {
                return listener.call(this, wrapEvent(event));
            };
            // Store reference so removeEventListener can still work
            listener._wrappedTurnstile = wrappedListener;
            return _origAddEventListener.call(this, type, wrappedListener, options);
        }
        return _origAddEventListener.call(this, type, listener, options);
    };

    // ── Patch removeEventListener ─────────────────────────────────────────
    const _origRemoveEventListener = EventTarget.prototype.removeEventListener;
    EventTarget.prototype.removeEventListener = function(type, listener, options) {
        if (listener && listener._wrappedTurnstile) {
            return _origRemoveEventListener.call(this, type, listener._wrappedTurnstile, options);
        }
        return _origRemoveEventListener.call(this, type, listener, options);
    };

    // ── Patch dispatchEvent to mark our events ────────────────────────────
    const _origDispatchEvent = EventTarget.prototype.dispatchEvent;
    EventTarget.prototype.dispatchEvent = function(event) {
        _trustedEvents.add(event);
        return _origDispatchEvent.call(this, event);
    };

    console.log(LOG_PREFIX, 'Event interception patches installed (Proxy-based isTrusted override).');
})();
