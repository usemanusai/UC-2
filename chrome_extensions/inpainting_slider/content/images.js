'use strict';

// Image decoding for the captcha background and piece.
//
// The content script draws each image into an offscreen canvas to read its
// pixels. A cross-origin image without CORS headers would taint that canvas,
// so any non-data URL is fetched through the service worker first: the
// extension context carries the host permissions and returns a data URL that
// decodes cleanly.

(function () {
  const UC = (globalThis.UCSlider = globalThis.UCSlider || {});

  function loadImage(src) {
    return new Promise((resolve, reject) => {
      const image = new Image();
      image.decoding = 'sync';
      image.onload = () => resolve(image);
      image.onerror = () => reject(new Error('image failed to load'));
      image.src = src;
    });
  }

  function fetchThroughWorker(src) {
    return new Promise((resolve, reject) => {
      chrome.runtime.sendMessage({ type: 'uc-fetch-image', url: src }, (response) => {
        if (chrome.runtime.lastError) {
          reject(new Error(chrome.runtime.lastError.message || 'worker message failed'));
          return;
        }
        if (!response || !response.ok) {
          reject(new Error(response && response.error ? response.error : 'worker fetch failed'));
          return;
        }
        resolve(response.dataUrl);
      });
    });
  }

  function decode(image) {
    const width = image.naturalWidth || image.width;
    const height = image.naturalHeight || image.height;
    if (!width || !height) throw new Error('image has no pixels');
    const canvas = document.createElement('canvas');
    canvas.width = width;
    canvas.height = height;
    const context = canvas.getContext('2d', { willReadFrequently: true });
    context.drawImage(image, 0, 0, width, height);
    const pixels = context.getImageData(0, 0, width, height);
    return { width: width, height: height, data: pixels.data };
  }

  async function load(src) {
    if (!src) throw new Error('image source is empty');
    const needsWorker = !src.startsWith('data:') && !src.startsWith('blob:');
    const source = needsWorker ? await fetchThroughWorker(src) : src;
    const image = await loadImage(source);
    return decode(image);
  }

  UC.images = { load: load, loadImage: loadImage, decode: decode };
})();
