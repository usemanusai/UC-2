'use strict';

// Human-shaped drag for slider handles, driven in the page.
//
// The pointer is moved along an eased approach path, pressed on the handle,
// and then moved while the piece position is read back after every move. The
// step size follows the measured slider-to-piece slope in whichever direction
// the target lies from the piece's start offset, a secant probe refines the
// last few pixels, and the release lands within a fraction of a pixel of the
// target. The same motion the host-side CDP driver performs is reproduced
// here with pointer and mouse events so the extension also works alone.

(function () {
  const UC = (globalThis.UCSlider = globalThis.UCSlider || {});

  const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
  const rnd = (min, max) => min + Math.random() * (max - min);

  function dispatchMouse(target, type, x, y, buttons) {
    target.dispatchEvent(
      new MouseEvent(type, {
        bubbles: true,
        cancelable: true,
        view: window,
        clientX: x,
        clientY: y,
        screenX: x,
        screenY: y,
        button: 0,
        buttons: buttons,
        detail: 1
      })
    );
  }

  function dispatchPointer(target, type, x, y, buttons) {
    if (typeof PointerEvent !== 'function') return;
    target.dispatchEvent(
      new PointerEvent(type, {
        bubbles: true,
        cancelable: true,
        view: window,
        clientX: x,
        clientY: y,
        screenX: x,
        screenY: y,
        button: 0,
        buttons: buttons,
        pointerId: 1,
        pointerType: 'mouse',
        isPrimary: true,
        width: 1,
        height: 1,
        pressure: buttons ? 0.5 : 0
      })
    );
  }

  function moveTo(target, x, y, buttons) {
    dispatchPointer(target, 'pointermove', x, y, buttons);
    dispatchMouse(target, 'mousemove', x, y, buttons);
  }

  // Pointer travel for one coarse step toward the target: the piece step
  // closes 45 percent of the remaining distance, caps at 9 px, and keeps a
  // small jitter in the direction of travel; the measured slider-to-piece
  // slope converts it to pointer pixels. The sign follows the side the target
  // lies on, so a gap left of the piece's start is approached with the same
  // pacing as a gap to the right.
  function coarseStep(remain, slope, jitter) {
    const direction = remain >= 0 ? 1 : -1;
    const stepPiece = (Math.min(Math.abs(remain) * 0.45, 9) + jitter) * direction;
    return stepPiece / slope;
  }

  // Next pointer position from the bracket around the target. The widget maps
  // pointer travel to piece offset through a curve and quantises the handle to
  // whole pixels, so the last sample below the target and the last sample above
  // it bound the offset: linear interpolation between them lands on the nearest
  // reachable position. A sample on one side only steps by the remaining
  // distance over the measured slope, and every step is clamped so a stalled or
  // mis-measured slope cannot throw the pointer across the track.
  function bracketStep(target, dx, cur, low, high, slope) {
    if (low && high) {
      if (Math.abs(high.cur - low.cur) <= 1e-6) return null;
      const a = Math.min(low.dx, high.dx);
      const b = Math.max(low.dx, high.dx);
      const interpolated = low.dx + ((target - low.cur) * (high.dx - low.dx)) / (high.cur - low.cur);
      let next = Math.round(interpolated);
      if (next <= a) next = Math.round(a) + 1;
      if (next >= b) next = Math.round(b) - 1;
      if (next <= a || next >= b) return null;
      return next;
    }
    if (!low && !high) return null;
    const step = Math.min(45, Math.max(1, Math.abs(target - cur) / slope));
    const next = Math.round(dx + (low ? step : -step));
    return next === Math.round(dx) ? null : next;
  }

  async function dragTo(widget, targetPiece, options, onStep) {
    const settings = options || {};
    const maxSteps = settings.maxSteps || 140;
    const tolerance = settings.tolerancePx || 0.3;
    const handle = UC.dom.handleCenter(widget);
    if (!handle) throw new Error('slider handle has no visible box');
    const sx = handle.x;
    const sy = handle.y;
    const pieceOffset = () => UC.dom.pieceOffset(widget);
    const started = Date.now();

    let mx = rnd(200, 1500);
    let my = rnd(200, 800);
    moveTo(document, mx, my, 0);
    await sleep(rnd(80, 180));

    const approach = 12;
    for (let i = 1; i <= approach; i += 1) {
      const f = i / approach;
      const eased = f < 0.5 ? 2 * f * f : 1 - Math.pow(-2 * f + 2, 2) / 2;
      const x = mx + (sx - mx) * eased + rnd(-3, 3);
      const y = my + (sy - my) * eased + rnd(-3, 3);
      moveTo(document, x, y, 0);
      await sleep(rnd(8, 20));
    }
    moveTo(widget.handle, sx + rnd(-1, 1), sy + rnd(-1, 1), 0);
    await sleep(rnd(120, 260));

    const pressX = sx + rnd(-0.5, 0.5);
    const pressY = sy + rnd(-0.5, 0.5);
    dispatchPointer(widget.handle, 'pointerdown', pressX, pressY, 1);
    dispatchMouse(widget.handle, 'mousedown', pressX, pressY, 1);
    await sleep(rnd(70, 160));

    let dx = 0;
    let slope = 0.35;
    let guard = 0;
    let steps = 0;
    let aborted = false;
    const startCur = pieceOffset();
    let cur = startCur;
    let prevDx = dx;
    let prevCur = startCur;

    for (let i = 0; i < maxSteps; i += 1) {
      cur = pieceOffset();
      if (Math.abs(cur - startCur) <= 0.001 && Math.abs(dx) > 12) {
        guard += 1;
        if (guard >= 3) {
          aborted = true;
          break;
        }
      } else {
        guard = 0;
      }
      const movedDx = dx - prevDx;
      const movedCur = cur - prevCur;
      if (Math.abs(movedDx) > 0.8 && Math.abs(movedCur) > 0.05 && movedCur * movedDx > 0) {
        slope = Math.max(0.05, Math.min(3, movedCur / movedDx));
      }
      prevDx = dx;
      prevCur = cur;
      const remain = targetPiece - cur;
      if (Math.abs(remain) <= 7) break;
      dx += coarseStep(remain, slope, rnd(0.5, 1.5));
      moveTo(document, sx + dx, sy + Math.sin(dx * 0.07) * rnd(0.4, 1.6), 1);
      steps += 1;
      if (onStep) onStep({ dx: dx, piece: cur });
      await sleep(rnd(9, 24));
      if (Math.random() < 0.1) await sleep(rnd(40, 100));
    }

    if (!aborted) {
      cur = pieceOffset();
      let low = null;
      let high = null;
      for (let i = 0; i < 26; i += 1) {
        const diff = targetPiece - cur;
        if (Math.abs(diff) < tolerance) break;
        if (cur < targetPiece) low = { dx: dx, cur: cur };
        else high = { dx: dx, cur: cur };
        const next = bracketStep(targetPiece, dx, cur, low, high, slope);
        if (next === null) break;
        dx = next;
        moveTo(document, sx + dx, sy + rnd(-0.6, 0.6), 1);
        steps += 1;
        await sleep(rnd(30, 65));
        cur = pieceOffset();
        if (onStep) onStep({ dx: dx, piece: cur });
      }
      await sleep(rnd(180, 320));
      moveTo(document, sx + dx, sy + rnd(-0.4, 0.4), 1);
      steps += 1;
      await sleep(rnd(120, 240));
      for (let i = 0; i < 6; i += 1) {
        cur = pieceOffset();
        const diff = targetPiece - cur;
        if (Math.abs(diff) < 0.12) break;
        dx += Math.max(-1.2, Math.min(1.2, diff / Math.max(0.05, slope)));
        moveTo(document, sx + dx, sy, 1);
        steps += 1;
        await sleep(rnd(60, 110));
      }
      cur = pieceOffset();
      dispatchPointer(document, 'pointerup', sx + dx, sy, 0);
      dispatchMouse(document, 'mouseup', sx + dx, sy, 0);
    }

    return {
      target: targetPiece,
      dx: dx,
      finalPiece: cur,
      residualPx: Math.abs(targetPiece - cur),
      ms: Date.now() - started,
      steps: steps,
      aborted: aborted
    };
  }

  UC.drag = { dragTo: dragTo, coarseStep: coarseStep, bracketStep: bracketStep };
})();
