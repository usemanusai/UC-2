'use strict';

// Widget discovery and geometry for inpainting slider challenges.
//
// Aliyun Captcha 2.0 is the family the solver was proven on: its popup carries
// the window-show class only while the slider is on screen, the background and
// piece are two images, and the piece reports its position through style.left.
// The other slider families are detected so the extension can report them
// instead of pretending to solve them.

(function () {
  const UC = (globalThis.UCSlider = globalThis.UCSlider || {});

  const ALIYUN = {
    id: 'aliyun',
    popup: '#aliyunCaptcha-window-popup',
    background: '#aliyunCaptcha-img',
    piece: '#aliyunCaptcha-puzzle',
    handle: '#aliyunCaptcha-sliding-slider',
    refresh: '#aliyunCaptcha-btn-refresh',
    shown: (el) => (el.className || '').toString().indexOf('window-show') >= 0
  };

  const FAMILIES = [
    ALIYUN,
    { id: 'geetest', popup: '.geetest_panel', shown: null },
    { id: 'netsec', popup: '.nc_wrapper', shown: null },
    { id: 'generic', popup: '.slider-verify, .slide-verify, [class*="slider-captcha"]', shown: null }
  ];

  function isVisible(el) {
    if (!el) return false;
    const style = window.getComputedStyle(el);
    if (!style || style.display === 'none' || style.visibility === 'hidden') return false;
    if (parseFloat(style.opacity || '1') === 0) return false;
    const rect = el.getBoundingClientRect();
    return rect.width > 0 && rect.height > 0;
  }

  function pick(selector) {
    if (!selector) return null;
    try {
      return document.querySelector(selector);
    } catch (error) {
      return null;
    }
  }

  function detect() {
    for (const family of FAMILIES) {
      const popup = pick(family.popup);
      if (!popup) continue;
      const visible = family.shown ? family.shown(popup) && isVisible(popup) : isVisible(popup);
      if (!visible) continue;
      const widget = { family: family.id, popup: popup };
      if (family === ALIYUN) {
        widget.background = pick(ALIYUN.background);
        widget.piece = pick(ALIYUN.piece);
        widget.handle = pick(ALIYUN.handle);
        widget.refresh = pick(ALIYUN.refresh);
      }
      return widget;
    }
    return null;
  }

  function popupVisible(widget) {
    if (!widget || !widget.popup) return false;
    const family = FAMILIES.find((entry) => entry.id === widget.family);
    if (family && family.shown) return family.shown(widget.popup) && isVisible(widget.popup);
    return isVisible(widget.popup);
  }

  function handleCenter(widget) {
    if (!widget || !widget.handle) return null;
    const rect = widget.handle.getBoundingClientRect();
    if (rect.width <= 0 || rect.height <= 0) return null;
    return { x: rect.x + rect.width / 2, y: rect.y + rect.height / 2, width: rect.width, height: rect.height };
  }

  function pieceOffset(widget) {
    if (!widget || !widget.piece) return 0;
    const value = parseFloat(widget.piece.style.left);
    return Number.isFinite(value) ? value : 0;
  }

  function backgroundSrc(widget) {
    if (!widget || !widget.background) return '';
    return widget.background.currentSrc || widget.background.src || '';
  }

  function pieceSrc(widget) {
    if (!widget || !widget.piece) return '';
    return widget.piece.currentSrc || widget.piece.src || '';
  }

  UC.dom = {
    ALIYUN,
    FAMILIES,
    isVisible,
    pick,
    detect,
    popupVisible,
    handleCenter,
    pieceOffset,
    backgroundSrc,
    pieceSrc
  };
})();
