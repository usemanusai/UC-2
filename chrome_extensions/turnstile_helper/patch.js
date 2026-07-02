try {
    Object.defineProperty(Event.prototype, 'isTrusted', {
        get: function() { return true; },
        configurable: true
    });
    console.log("[TurnstileHelper] Natively patched isTrusted in MAIN world prototype.");
} catch(e) {
    console.error("[TurnstileHelper] MAIN world patch failed:", e);
}
