'use strict';

// Main-world hook that forwards the captcha verify response to the content
// script.
//
// The verify call goes out over fetch or XMLHttpRequest and its body carries
// the VerifyCode (T001 pass, F015 wrong position, F001 risk block). The
// content script lives in an isolated world and cannot see the page's network
// traffic, so this hook wraps both transports, clones any response whose URL
// looks like a verify call, and posts bodies that mention VerifyCode back to
// the content script through window.postMessage.

(function () {
  if (window.__ucInpaintingSliderHook) return;
  window.__ucInpaintingSliderHook = true;
  const SOURCE = 'uc-inpainting-slider';
  const INTERESTING = /verify|aliyuncs/i;

  function post(body) {
    const text = String(body);
    try {
      const stash = Array.isArray(window.__ucVerifyBodies) ? window.__ucVerifyBodies : [];
      stash.push({ at: Date.now(), body: text.slice(0, 2000) });
      window.__ucVerifyBodies = stash.slice(-12);
    } catch (error) {
      // The page-world copy is diagnostics only.
    }
    try {
      window.postMessage({ source: SOURCE, type: 'verify', body: text.slice(0, 4000) }, '*');
    } catch (error) {
      // A failed post only costs this observation.
    }
  }

  const originalFetch = window.fetch;
  if (typeof originalFetch === 'function') {
    window.fetch = function () {
      const args = arguments;
      return originalFetch.apply(this, args).then((response) => {
        try {
          const url = (response && response.url) || (args[0] && args[0].url) || String(args[0] || '');
          if (INTERESTING.test(url) && typeof response.clone === 'function') {
            response
              .clone()
              .text()
              .then((text) => {
                if (text && text.indexOf('VerifyCode') >= 0) post(text);
              })
              .catch(() => {});
          }
        } catch (error) {
          // Observation is best-effort.
        }
        return response;
      });
    };
  }

  const xhrOpen = XMLHttpRequest.prototype.open;
  const xhrSend = XMLHttpRequest.prototype.send;
  XMLHttpRequest.prototype.open = function (method, url) {
    try {
      this.__ucUrl = String(url || '');
    } catch (error) {
      this.__ucUrl = '';
    }
    return xhrOpen.apply(this, arguments);
  };
  XMLHttpRequest.prototype.send = function () {
    this.addEventListener('load', function () {
      try {
        const url = this.__ucUrl || this.responseURL || '';
        if (!INTERESTING.test(url)) return;
        const text = typeof this.responseText === 'string' ? this.responseText : '';
        if (text.indexOf('VerifyCode') >= 0) post(text);
      } catch (error) {
        // Observation is best-effort.
      }
    });
    return xhrSend.apply(this, arguments);
  };
})();
