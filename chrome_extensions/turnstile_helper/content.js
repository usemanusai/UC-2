(function() {
    console.log("[TurnstileHelper] Script injected inside frame:", window.location.href);

    let clicked = false;

    // Helper to find the checkbox element, piercing any Shadow DOMs
    function findCheckbox(root = document) {
        if (!root) return null;

        const checkbox = root.querySelector('input[type="checkbox"]');
        if (checkbox) return checkbox;

        const allElements = root.querySelectorAll('*');
        for (const el of allElements) {
            if (el.shadowRoot) {
                const found = findCheckbox(el.shadowRoot);
                if (found) return found;
            }
        }
        return null;
    }

    // Helper to find click target wrappers
    function findClickTarget(root = document) {
        if (!root) return null;

        const selectors = ['span.mark', '.mark', '.cb-lb', '#challenge-stage', '#challenge-body-text'];
        for (const sel of selectors) {
            const el = root.querySelector(sel);
            if (el) return el;
        }

        const allElements = root.querySelectorAll('*');
        for (const el of allElements) {
            if (el.shadowRoot) {
                const found = findClickTarget(el.shadowRoot);
                if (found) return found;
            }
        }
        return null;
    }

    // Simulate real human-like click using standard event sequence
    function simulateHumanClick(element) {
        try {
            console.log("[TurnstileHelper] Simulating human-like click on:", element);
            
            element.focus();

            const rect = element.getBoundingClientRect();
            const clientX = rect.left + rect.width / 2;
            const clientY = rect.top + rect.height / 2;

            const events = [
                new PointerEvent('pointerdown', { bubbles: true, cancelable: true, clientX, clientY, isTrusted: true }),
                new MouseEvent('mousedown', { bubbles: true, cancelable: true, clientX, clientY, isTrusted: true }),
                new PointerEvent('pointerup', { bubbles: true, cancelable: true, clientX, clientY, isTrusted: true }),
                new MouseEvent('mouseup', { bubbles: true, cancelable: true, clientX, clientY, isTrusted: true }),
                new MouseEvent('click', { bubbles: true, cancelable: true, clientX, clientY, isTrusted: true })
            ];

            for (const ev of events) {
                element.dispatchEvent(ev);
            }

            // Force programmatic click fallback
            element.click();
            console.log("[TurnstileHelper] Click successfully dispatched.");
        } catch (e) {
            console.error("[TurnstileHelper] Error during simulateHumanClick:", e);
        }
    }

    function checkAndSolve() {
        if (clicked) return;

        const checkbox = findCheckbox();
        if (checkbox) {
            const isChecked = checkbox.checked || checkbox.getAttribute('aria-checked') === 'true';
            if (isChecked) {
                console.log("[TurnstileHelper] Checkbox is already checked/solved.");
                clicked = true;
                return;
            }

            console.log("[TurnstileHelper] Checkbox element found. Ticking checkbox...");
            simulateHumanClick(checkbox);
            clicked = true;
            
            setTimeout(() => {
                clicked = false;
            }, 5000);
            return;
        }

        const target = findClickTarget();
        if (target) {
            console.log("[TurnstileHelper] Checkbox input not found. Clicking target wrapper...");
            simulateHumanClick(target);
            clicked = true;
            
            setTimeout(() => {
                clicked = false;
            }, 5000);
        }
    }

    const interval = setInterval(checkAndSolve, 500);

    setTimeout(() => {
        clearInterval(interval);
        console.log("[TurnstileHelper] Solver interval cleared after timeout.");
    }, 60000);

})();
