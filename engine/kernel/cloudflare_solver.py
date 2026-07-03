"""
engine/kernel/cloudflare_solver.py
==================================
Unified click-based solver for Cloudflare Turnstile and Interstitial challenges.
Supports all 5 browser engines by dynamically branching between Selenium-based
coordinate clicks and Playwright-based mouse clicks.
"""

import time
import logging
from typing import Optional, Any

logger = logging.getLogger(__name__)

def _print_log(msg: str, level: str = "INFO") -> None:
    """Print to log output formatted for the validator console."""
    color = ""
    if level == "ERROR":
        color = "\033[31m"  # Red
    elif level == "WARNING":
        color = "\033[33m"  # Yellow
    elif level == "SUCCESS":
        color = "\033[32m"  # Green
        level = "INFO"
    
    reset = "\033[0m"
    print(f"{color}[CloudflareSolver] [{level}] {msg}{reset}")


def _detect_challenge(browser: Any, driver_mode: str) -> Optional[str]:
    """
    Detect if a Cloudflare challenge is present on the page.
    Returns "interstitial", "turnstile", or None.
    """
    try:
        # Check page title
        title = (browser.title or "").lower()
        if "just a moment" in title or "please wait" in title:
            return "interstitial"
        
        # Check page source/content
        source = ""
        try:
            if driver_mode in ("camoufox", "patchright"):
                source = browser._page.content() or ""
            else:
                source = browser.page_source or ""
        except Exception:
            pass
            
        source_lower = source.lower()
        if "cf-challenge-running" in source_lower or "cf-challenge" in source_lower:
            return "interstitial"
            
        # Check if Turnstile iframe is present (Playwright has native shadow DOM piercing)
        if driver_mode in ("camoufox", "patchright"):
            page = browser._page
            if page.locator('iframe[src*="challenges.cloudflare.com"]').count() > 0:
                return "turnstile"
        else:
            # Selenium-based: search for iframe recursively through shadow DOM
            has_iframe = False
            try:
                has_iframe = browser.execute_script("""
                    var found = false;
                    function collect(node) {
                        if (!node || found) return;
                        if (node.tagName === 'IFRAME') {
                            var src = node.getAttribute('src') || '';
                            if (src.includes('challenges.cloudflare.com')) {
                                found = true;
                                return;
                            }
                        }
                        var shadow = node.shadowRoot;
                        if (shadow) collect(shadow);
                        var children = node.children || [];
                        for (var i = 0; i < children.length; i++) collect(children[i]);
                        if (node.querySelectorAll) {
                            var all = node.querySelectorAll('*');
                            for (var i = 0; i < all.length; i++) {
                                if (all[i].shadowRoot) collect(all[i].shadowRoot);
                            }
                        }
                    }
                    collect(document);
                    return found;
                """)
            except Exception:
                pass
                
            if has_iframe:
                return "turnstile"
            
            # Fallback to standard elements lookup
            iframes = browser.find_elements("xpath", "//iframe[contains(@src, 'challenges.cloudflare.com')]")
            if iframes:
                return "turnstile"
                
        # Fallback check on source
        if "challenges.cloudflare.com" in source_lower or "cf-turnstile" in source_lower:
            return "turnstile"
            
    except Exception as exc:
        logger.debug(f"Error during challenge detection: {exc}")
    
    return None


def _cdp_frame_click(driver: Any) -> bool:
    """
    Use CDP to find the Turnstile iframe's execution context and dispatch
    a click directly inside it, bypassing cross-origin Selenium restrictions.
    """
    try:
        # Get the frame tree to find the Turnstile iframe
        frame_tree = driver.execute_cdp_cmd("Page.getFrameTree", {})
        
        def find_cf_frame(tree_node):
            """Recursively find the Cloudflare challenge frame."""
            frame = tree_node.get("frame", {})
            url = frame.get("url", "")
            if "challenges.cloudflare.com" in url or "cdn-cgi/challenge-platform" in url:
                return frame.get("id")
            for child in tree_node.get("childFrames", []):
                result = find_cf_frame(child)
                if result:
                    return result
            return None
        
        cf_frame_id = find_cf_frame(frame_tree.get("frameTree", {}))
        if not cf_frame_id:
            _print_log("CDP: Could not find Turnstile frame in frame tree.", "WARNING")
            return False
        
        _print_log(f"CDP: Found Turnstile frame: {cf_frame_id}", "INFO")
        
        # Create an isolated world in the frame to execute our click script
        world_result = driver.execute_cdp_cmd("Page.createIsolatedWorld", {
            "frameId": cf_frame_id,
            "worldName": "turnstile_solver",
            "grantUniveralAccess": True
        })
        execution_context_id = world_result.get("executionContextId")
        
        if not execution_context_id:
            _print_log("CDP: Failed to create isolated world.", "WARNING")
            return False
        
        # Execute click script inside the frame's isolated world
        click_script = """
        (function() {
            // Find the checkbox or clickable target
            var selectors = [
                'input[type="checkbox"]',
                '[role="checkbox"]',
                'span.mark', '.mark', '.cb-lb',
                '.ctp-checkbox-label',
                'label', '#challenge-stage'
            ];
            
            function findDeep(root, sel) {
                if (!root) return null;
                try {
                    var el = root.querySelector(sel);
                    if (el) return el;
                } catch(e) {}
                var all = root.querySelectorAll ? root.querySelectorAll('*') : [];
                for (var i = 0; i < all.length; i++) {
                    if (all[i].shadowRoot) {
                        var found = findDeep(all[i].shadowRoot, sel);
                        if (found) return found;
                    }
                }
                return null;
            }
            
            var target = null;
            for (var i = 0; i < selectors.length; i++) {
                target = findDeep(document, selectors[i]);
                if (target) break;
            }
            
            if (!target) return 'no_target';
            
            // Check if already solved
            if (target.tagName === 'INPUT' && target.checked) return 'already_checked';
            if (target.getAttribute && target.getAttribute('aria-checked') === 'true') return 'already_checked';
            
            // Dispatch full realistic event sequence
            var rect = target.getBoundingClientRect();
            var cx = rect.left + rect.width * (0.3 + Math.random() * 0.4);
            var cy = rect.top + rect.height * (0.3 + Math.random() * 0.4);
            
            var props = {
                bubbles: true, cancelable: true, view: window,
                clientX: cx, clientY: cy,
                screenX: window.screenX + cx, screenY: window.screenY + cy,
                button: 0, buttons: 1, detail: 1
            };
            
            try { target.focus(); } catch(e) {}
            
            target.dispatchEvent(new PointerEvent('pointerover',  Object.assign({}, props, {pointerId: 1, pointerType: 'mouse'})));
            target.dispatchEvent(new MouseEvent('mouseover',      props));
            target.dispatchEvent(new PointerEvent('pointerdown',  Object.assign({}, props, {pointerId: 1, pointerType: 'mouse'})));
            target.dispatchEvent(new MouseEvent('mousedown',      props));
            
            props.buttons = 0;
            target.dispatchEvent(new PointerEvent('pointerup',    Object.assign({}, props, {pointerId: 1, pointerType: 'mouse'})));
            target.dispatchEvent(new MouseEvent('mouseup',        props));
            target.dispatchEvent(new MouseEvent('click',          props));
            
            try { target.click(); } catch(e) {}
            
            return 'clicked:' + (target.tagName || 'unknown');
        })()
        """
        
        result = driver.execute_cdp_cmd("Runtime.evaluate", {
            "expression": click_script,
            "contextId": execution_context_id,
            "returnByValue": True,
            "awaitPromise": False
        })
        
        result_value = result.get("result", {}).get("value", "")
        _print_log(f"CDP frame click result: {result_value}", "INFO")
        
        if result_value == "already_checked":
            return True
        if isinstance(result_value, str) and result_value.startswith("clicked:"):
            return True
        return False
        
    except Exception as exc:
        _print_log(f"CDP frame click failed: {exc}", "WARNING")
        return False


def _cdp_click(driver: Any, x: float, y: float) -> None:
    """Perform a coordinate-based click using direct CDP events for max compatibility."""
    try:
        # Move mouse
        driver.execute_cdp_cmd("Input.dispatchMouseEvent", {
            "type": "mouseMoved",
            "x": x,
            "y": y
        })
        time.sleep(0.1)
        # Press mouse button
        driver.execute_cdp_cmd("Input.dispatchMouseEvent", {
            "type": "mousePressed",
            "x": x,
            "y": y,
            "button": "left",
            "clickCount": 1
        })
        time.sleep(0.05)
        # Release mouse button
        driver.execute_cdp_cmd("Input.dispatchMouseEvent", {
            "type": "mouseReleased",
            "x": x,
            "y": y,
            "button": "left",
            "clickCount": 1
        })
    except Exception as exc:
        logger.debug(f"CDP click failed: {exc}")


def _solve_playwright_turnstile(page: Any, max_attempts: int, attempt_delay: int) -> bool:
    """Solve Turnstile using Playwright frame-based clicking (Sync)."""
    for attempt in range(1, max_attempts + 1):
        _print_log(f"Playwright Turnstile solve attempt {attempt}/{max_attempts}...", "INFO")
        try:
            # Find the iframe containing the challenge
            cf_frame = None
            for frame in page.frames:
                if "challenges.cloudflare.com" in frame.url:
                    cf_frame = frame
                    break
            
            if not cf_frame:
                _print_log("Turnstile iframe not found in page.frames.", "WARNING")
                time.sleep(attempt_delay)
                continue
            
            # Click checkbox inside frame
            clicked = False
            # Checkbox selectors
            selectors = ['input[type="checkbox"]', 'span.mark', '.mark', '.cb-lb', '#challenge-stage']
            for selector in selectors:
                try:
                    loc = cf_frame.locator(selector).first
                    if loc.count() > 0:
                        _print_log(f"Found Turnstile element inside frame with selector: {selector}. Clicking...", "INFO")
                        loc.hover(timeout=3000)
                        time.sleep(0.5)
                        try:
                            loc.click(timeout=3000, delay=150)
                            clicked = True
                        except Exception:
                            # Playwright JS click fallback
                            loc.evaluate("el => el.click()")
                            clicked = True
                        break
                except Exception as sel_exc:
                    logger.debug(f"Selector '{selector}' click failed: {sel_exc}")
            
            if not clicked:
                _print_log("Could not click checkbox inside frame. Trying coordinate click fallback...", "WARNING")
                try:
                    iframe_loc = page.locator('iframe[src*="challenges.cloudflare.com"]').first
                    box = iframe_loc.bounding_box()
                    if box:
                        click_x = box["x"] + 35
                        click_y = box["y"] + (box["height"] / 2)
                        _print_log(f"Fallback: Clicking coordinates ({click_x}, {click_y})", "INFO")
                        page.mouse.click(click_x, click_y)
                        clicked = True
                except Exception as fb_exc:
                    _print_log(f"Fallback coordinate click failed: {fb_exc}", "WARNING")
            
            time.sleep(5)
            
            # Check if resolved
            solved = True
            for frame in page.frames:
                if "challenges.cloudflare.com" in frame.url:
                    try:
                        is_checked = frame.locator('input[type="checkbox"]').first.is_checked(timeout=1000)
                        if not is_checked:
                            solved = False
                    except Exception:
                        solved = False
                    break
            
            if solved:
                _print_log("Turnstile challenge resolved successfully!", "SUCCESS")
                return True
                
        except Exception as exc:
            _print_log(f"Playwright Turnstile attempt {attempt} failed: {exc}", "WARNING")
            time.sleep(attempt_delay)
            
    return False


def _solve_selenium_turnstile(driver: Any, max_attempts: int, attempt_delay: int) -> bool:
    """Solve Turnstile using Selenium frame-based clicking with CDP/ActionChains fallbacks."""
    for attempt in range(1, max_attempts + 1):
        _print_log(f"Selenium Turnstile solve attempt {attempt}/{max_attempts}...", "INFO")
        try:
            # Search for Turnstile iframe, traversing Shadow DOM
            iframe = None
            try:
                iframe = driver.execute_script("""
                    var found = null;
                    function collect(node) {
                        if (!node || found) return;
                        if (node.tagName === 'IFRAME') {
                            var src = node.getAttribute('src') || '';
                            if (src.includes('challenges.cloudflare.com')) {
                                found = node;
                                return;
                            }
                        }
                        var shadow = node.shadowRoot;
                        if (shadow) collect(shadow);
                        var children = node.children || [];
                        for (var i = 0; i < children.length; i++) collect(children[i]);
                        if (node.querySelectorAll) {
                            var all = node.querySelectorAll('*');
                            for (var i = 0; i < all.length; i++) {
                                if (all[i].shadowRoot) collect(all[i].shadowRoot);
                            }
                        }
                    }
                    collect(document);
                    return found;
                """)
            except Exception as e:
                logger.debug(f"JS iframe lookup failed: {e}")
                
            if not iframe:
                # Fallback to standard XPath
                iframes = driver.find_elements("xpath", "//iframe[contains(@src, 'challenges.cloudflare.com')]")
                if iframes:
                    iframe = iframes[0]
            
            if not iframe:
                _print_log("Turnstile iframe not found.", "WARNING")
                time.sleep(attempt_delay)
                continue
            
            # Inject isTrusted patch at top level
            try:
                from engine.kernel.hid_spoof import isTrustedPatcher
                isTrustedPatcher.inject(driver)
            except Exception:
                pass
            
            # ── STRATEGY 1: CDP frame-based click (most reliable) ──────────
            # Uses Chrome DevTools Protocol to execute JS directly inside the
            # Turnstile iframe's execution context, bypassing cross-origin.
            clicked = False
            try:
                cdp_result = _cdp_frame_click(driver)
                if cdp_result:
                    _print_log("CDP frame click succeeded!", "SUCCESS")
                    clicked = True
            except Exception as cdp_exc:
                _print_log(f"CDP frame click strategy failed: {cdp_exc}", "WARNING")
            
            # ── STRATEGY 2: Selenium switch_to.frame (traditional) ─────────
            frame_switched = False
            checkbox_element = None
            
            if not clicked:
                try:
                    driver.switch_to.frame(iframe)
                    frame_switched = True
                    
                    # Inject isTrusted inside frame context too
                    try:
                        isTrustedPatcher.inject(driver)
                    except Exception:
                        pass
                    
                    # Query element piercing shadow DOM inside the iframe
                    selectors = ['input[type="checkbox"]', 'span.mark', '.mark', '.cb-lb', '#challenge-stage']
                    for selector in selectors:
                        try:
                            elements = driver.execute_script("""
                                var selector = arguments[0];
                                var found = [];
                                function collect(node) {
                                    if (!node) return;
                                    if (node.matches && node.matches(selector)) {
                                        found.push(node);
                                    }
                                    var shadow = node.shadowRoot;
                                    if (shadow) collect(shadow);
                                    var children = node.children || [];
                                    for (var i = 0; i < children.length; i++) collect(children[i]);
                                    if (node.querySelectorAll) {
                                        var all = node.querySelectorAll('*');
                                        for (var i = 0; i < all.length; i++) {
                                            if (all[i].shadowRoot) collect(all[i].shadowRoot);
                                        }
                                    }
                                }
                                collect(document);
                                return found;
                            """, selector)
                            if elements:
                                _print_log(f"Found element inside iframe with selector: {selector} (Shadow DOM). Clicking...", "INFO")
                                checkbox_element = elements[0]
                                try:
                                    checkbox_element.click()
                                except Exception:
                                    # JS click fallback
                                    driver.execute_script("arguments[0].click();", checkbox_element)
                                clicked = True
                                break
                        except Exception:
                            pass
                    
                    driver.switch_to.default_content()
                    frame_switched = False
                except Exception as fe:
                    logger.debug(f"Frame context switch click failed: {fe}")
                    if frame_switched:
                        try:
                            driver.switch_to.default_content()
                        except Exception:
                            pass
            
            
            # Fall back to coordinate-based click if frame-based click failed
            if not clicked:
                _print_log("Frame-based click failed. Trying coordinate click...", "WARNING")
                
                # Calculate parent page coordinate of the iframe
                rect = None
                try:
                    rect = driver.execute_script("""
                        var iframe = arguments[0];
                        var r = iframe.getBoundingClientRect();
                        return {x: r.left, y: r.top, width: r.width, height: r.height};
                    """, iframe)
                except Exception:
                    pass
                
                if rect:
                    click_x = rect["x"] + 35
                    click_y = rect["y"] + (rect["height"] / 2)
                    
                    # If we have checkbox element, try to calculate its exact viewport position
                    if checkbox_element:
                        try:
                            # Switch back to calculate element relative position
                            driver.switch_to.frame(iframe)
                            cb_rect = driver.execute_script("""
                                var cb = arguments[0];
                                var r = cb.getBoundingClientRect();
                                return {x: r.left, y: r.top, width: r.width, height: r.height};
                            """, checkbox_element)
                            driver.switch_to.default_content()
                            
                            if cb_rect:
                                click_x = rect["x"] + cb_rect["x"] + (cb_rect["width"] / 2)
                                click_y = rect["y"] + cb_rect["y"] + (cb_rect["height"] / 2)
                        except Exception:
                            try:
                                driver.switch_to.default_content()
                            except Exception:
                                pass
                                
                    _print_log(f"CDP Click at coordinates: ({click_x}, {click_y})", "INFO")
                    _cdp_click(driver, click_x, click_y)
                    clicked = True
                    
                # ActionChains fallback if CDP fails
                if not clicked:
                    try:
                        from selenium.webdriver.common.action_chains import ActionChains
                        rect = iframe.rect
                        height = rect.get("height", 65)
                        actions = ActionChains(driver)
                        actions.move_to_element_with_offset(iframe, 35, height / 2).click().perform()
                        clicked = True
                    except Exception as ac_exc:
                        _print_log(f"ActionChains fallback click failed: {ac_exc}", "WARNING")
            
            time.sleep(5)
            
            # Check if resolved
            remaining = driver.find_elements("xpath", "//iframe[contains(@src, 'challenges.cloudflare.com')]")
            if not remaining:
                _print_log("Turnstile challenge resolved successfully!", "SUCCESS")
                return True
            else:
                # Check if checked
                try:
                    driver.switch_to.frame(remaining[0])
                    # Query checkbox via JS shadow DOM traversal
                    inputs = driver.execute_script("""
                        var found = [];
                        function collect(node) {
                            if (!node) return;
                            if (node.tagName === 'INPUT' && node.getAttribute('type') === 'checkbox') {
                                found.push(node);
                            }
                            var shadow = node.shadowRoot;
                            if (shadow) collect(shadow);
                            var children = node.children || [];
                            for (var i = 0; i < children.length; i++) collect(children[i]);
                            if (node.querySelectorAll) {
                                var all = node.querySelectorAll('*');
                                for (var i = 0; i < all.length; i++) {
                                    if (all[i].shadowRoot) collect(all[i].shadowRoot);
                                }
                            }
                        }
                        collect(document);
                        return found;
                    """)
                    if inputs and inputs[0].is_selected():
                        driver.switch_to.default_content()
                        _print_log("Turnstile challenge resolved (checkbox checked)!", "SUCCESS")
                        return True
                    driver.switch_to.default_content()
                except Exception:
                    try:
                        driver.switch_to.default_content()
                    except Exception:
                        pass
                
        except Exception as exc:
            _print_log(f"Selenium Turnstile attempt {attempt} failed: {exc}", "WARNING")
            try:
                driver.switch_to.default_content()
            except Exception:
                pass
            time.sleep(attempt_delay)
            
    return False


def _solve_playwright_interstitial(page: Any, max_attempts: int, attempt_delay: int) -> bool:
    """Solve Interstitial challenge using Playwright frame-based clicking."""
    for attempt in range(1, max_attempts + 1):
        _print_log(f"Playwright Interstitial solve attempt {attempt}/{max_attempts}...", "INFO")
        try:
            cf_frame = None
            for frame in page.frames:
                if "challenges.cloudflare.com" in frame.url:
                    cf_frame = frame
                    break
            
            if cf_frame:
                _print_log("Turnstile iframe found inside Interstitial. Solving Turnstile first...", "INFO")
                _solve_playwright_turnstile(page, max_attempts=1, attempt_delay=1)
            
            time.sleep(attempt_delay)
            
            # Verify if resolved
            title = (page.title() or "").lower()
            if "just a moment" not in title and "please wait" not in title:
                content = (page.content() or "").lower()
                if "cf-challenge-running" not in content and "challenges.cloudflare.com" not in content:
                    _print_log("Interstitial challenge resolved successfully!", "SUCCESS")
                    return True
                
        except Exception as exc:
            _print_log(f"Playwright Interstitial attempt {attempt} failed: {exc}", "WARNING")
            time.sleep(attempt_delay)
            
    return False


def _solve_selenium_interstitial(driver: Any, max_attempts: int, attempt_delay: int) -> bool:
    """Solve Interstitial challenge using Selenium frame-based clicking."""
    for attempt in range(1, max_attempts + 1):
        _print_log(f"Selenium Interstitial solve attempt {attempt}/{max_attempts}...", "INFO")
        try:
            # Check if Turnstile iframe is present
            iframe = None
            try:
                iframe = driver.execute_script("""
                    var found = null;
                    function collect(node) {
                        if (!node || found) return;
                        if (node.tagName === 'IFRAME') {
                            var src = node.getAttribute('src') || '';
                            if (src.includes('challenges.cloudflare.com')) {
                                found = node;
                                return;
                            }
                        }
                        var shadow = node.shadowRoot;
                        if (shadow) collect(shadow);
                        var children = node.children || [];
                        for (var i = 0; i < children.length; i++) collect(children[i]);
                        if (node.querySelectorAll) {
                            var all = node.querySelectorAll('*');
                            for (var i = 0; i < all.length; i++) {
                                if (all[i].shadowRoot) collect(all[i].shadowRoot);
                            }
                        }
                    }
                    collect(document);
                    return found;
                """)
            except Exception:
                pass
                
            if iframe:
                _print_log("Turnstile iframe found inside Interstitial. Solving Turnstile first...", "INFO")
                _solve_selenium_turnstile(driver, max_attempts=1, attempt_delay=1)
            
            time.sleep(attempt_delay)
            
            # Verify if resolved
            title = (driver.title or "").lower()
            if "just a moment" not in title and "please wait" not in title:
                source = (driver.page_source or "").lower()
                if "cf-challenge-running" not in source and "challenges.cloudflare.com" not in source:
                    _print_log("Interstitial challenge resolved successfully!", "SUCCESS")
                    return True
                
        except Exception as exc:
            _print_log(f"Selenium Interstitial attempt {attempt} failed: {exc}", "WARNING")
            time.sleep(attempt_delay)
            
    return False


def solve_cloudflare_challenge(
    browser: Any,
    driver_mode: str,
    max_attempts: int = 5,
    attempt_delay: int = 4,
) -> bool:
    """
    Main entrypoint to solve any active Cloudflare challenge.
    
    Parameters
    ----------
    browser : Any
        The browser driver wrapper or instance.
    driver_mode : str
        The active driver mode string (e.g. camoufox, patchright, undetected, stealth, driverless).
    max_attempts : int
        Maximum solve attempts before giving up.
    attempt_delay : int
        Seconds to wait between retry attempts.
        
    Returns
    -------
    bool
        True if the challenge was solved or not detected, False if solving failed.
    """
    challenge_type = _detect_challenge(browser, driver_mode)
    if not challenge_type:
        return True
        
    _print_log(f"Detected active Cloudflare {challenge_type} challenge.", "INFO")
    
    is_playwright = driver_mode in ("camoufox", "patchright")
    
    # Inject isTrusted patch at top level if Selenium
    if not is_playwright:
        try:
            from engine.kernel.hid_spoof import isTrustedPatcher
            isTrustedPatcher.inject(browser)
        except Exception:
            pass
            
    if challenge_type == "turnstile":
        if is_playwright:
            return _solve_playwright_turnstile(browser._page, max_attempts, attempt_delay)
        else:
            return _solve_selenium_turnstile(browser, max_attempts, attempt_delay)
            
    elif challenge_type == "interstitial":
        if is_playwright:
            return _solve_playwright_interstitial(browser._page, max_attempts, attempt_delay)
        else:
            return _solve_selenium_interstitial(browser, max_attempts, attempt_delay)
            
    return False
