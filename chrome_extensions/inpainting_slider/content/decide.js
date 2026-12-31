'use strict';

// Gap decision: pick the piece offset from the fused continuity score.
//
// The continuity score sums three z-scored cues over the valid offsets, each
// clamped to two and a half standard deviations:
//
//   * 3 x gradient continuity across the mask border (the piece's border must
//     continue the background's gradient, which is what carries photos with
//     large flat regions where the smoothness cue has no contrast),
//   * 2 x hole smoothness (the inpainting fill is smoother than the photo it
//     replaced, negated because the curve is maximised),
//   * 0.5 x seam step (the colour step from the piece's border to the
//     background just outside the mask).
//
// When the ghost cue's peak stands four standard deviations above the curve's
// spread (a blurred copy of the piece left in the hole, as the inpainting
// model leaves for bright objects), the ghost decides: it is averaged with the
// continuity pick when the two agree within two and a half pixels and used on
// its own otherwise.
//
// When the smoothness peak agrees with the fused pick within four pixels the
// two sub-pixel positions are averaged for stability. A fused peak that
// nothing corroborates and whose margin over the runner-up is under 0.25 is
// reported as not confident so the caller refreshes the instance instead of
// spending a verify on a guess.

(function () {
  const UC = (globalThis.UCSlider = globalThis.UCSlider || {});

  function round(value, digits) {
    const factor = Math.pow(10, digits);
    return Math.round(value * factor) / factor;
  }

  const GHOST_Z = 4.0;

  function decide(metrics) {
    const sx = metrics.smooth.x;
    const sxf = metrics.smooth.xf === undefined ? sx : metrics.smooth.xf;
    const continuity = metrics.continuity;
    if (!continuity) {
      throw new Error('continuity cue missing from the metrics report');
    }
    const cx = continuity.x;
    const cxf = continuity.xf === undefined ? cx : continuity.xf;
    const margin = continuity.margin === undefined ? 0 : continuity.margin;
    const ghost = metrics.ghost;
    if (ghost && ghost.z !== undefined && ghost.z >= GHOST_Z) {
      const gx = ghost.x;
      const gxf = ghost.xf === undefined ? gx : ghost.xf;
      const cues = { smooth: sx, continuity: cx, ghost: gx };
      const spread = Math.abs(sx - cx);
      if (Math.abs(gxf - cxf) <= 2.5) {
        return {
          confident: true,
          target: round((gxf + cxf) / 2, 2),
          why: 'ghost+continuity(' + gx + ',' + cx + ')',
          cues: cues,
          spread: spread
        };
      }
      return {
        confident: true,
        target: round(gxf, 2),
        why: 'ghost(z=' + ghost.z.toFixed(2) + ')',
        cues: cues,
        spread: spread
      };
    }
    const cues = { smooth: sx, continuity: cx };
    const spread = Math.abs(sx - cx);
    if (Math.abs(sx - cx) <= 4) {
      return {
        confident: true,
        target: round((cxf + sxf) / 2, 2),
        why: 'continuity+smooth(' + cx + ',' + sx + ')',
        cues: cues,
        spread: spread
      };
    }
    if (margin >= 0.25) {
      return {
        confident: true,
        target: round(cxf, 2),
        why: 'continuity(margin=' + margin.toFixed(2) + ')',
        cues: cues,
        spread: spread
      };
    }
    return {
      confident: false,
      target: round(cxf, 2),
      why: 'continuity_weak(' + cx + ',margin=' + margin.toFixed(2) + ')',
      cues: cues,
      spread: spread
    };
  }

  UC.decide = decide;
  if (typeof module !== 'undefined' && module.exports) {
    module.exports = decide;
  }
})();
