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
// A ghost peak at least four standard deviations above its curve's spread is
// averaged with the continuity pick when the two agree within two and a half
// pixels; a ghost peak at least five standard deviations above the curve's
// spread decides on its own, while a weaker uncorroborated ghost peak falls
// through to the continuity and smoothness rules.
//
// A strong combined seam+hole peak that disagrees with both continuity and
// smoothness by more than twenty pixels overrides them; this is the dense
// object on a textured scene where the smoothness family locks onto a smooth
// part of the object rather than the inpainted hole.
//
// When the smoothness peak agrees with the fused pick within four pixels the
// two sub-pixel positions are averaged for stability. Otherwise sparse pieces
// (low mask fill) trust a corroborated continuity peak, a continuity peak
// stronger than the smoothness peak wins, and a smoothness/anomaly consensus
// is used when the continuity peak is weaker. A fused peak that nothing
// corroborates and whose margin over the runner-up is under 0.25 is reported
// as not confident so the caller refreshes the instance instead of spending a
// verify on a guess.

(function () {
  const UC = (globalThis.UCSlider = globalThis.UCSlider || {});

  function round(value, digits) {
    const factor = Math.pow(10, digits);
    return Math.round(value * factor) / factor;
  }

  const GHOST_Z = 4.0;
  const GHOST_Z_SOLO = 5.0;
  const LOW_FILL = 0.55;
  const LOW_FILL_AGREE = 6.0;
  const GHOST_AGREE = 2.0;
  const COMBINED_MARGIN = 1.5;
  const COMBINED_APART = 20.0;

  function borderMean(metrics, center, span) {
    const candidates = [];
    const boundary = metrics.boundary;
    if (boundary && typeof boundary.xf === 'number' && Math.abs(boundary.xf - center) <= span) {
      candidates.push(boundary.xf);
    }
    const seam = metrics.seam;
    if (seam && typeof seam.x === 'number' && Math.abs(seam.x - center) <= span) {
      candidates.push(seam.x);
    }
    const grad = metrics.gradcont;
    if (grad && typeof grad.x === 'number' && Math.abs(grad.x - center) <= span) {
      candidates.push(grad.x);
    }
    if (candidates.length < 2) return null;
    return candidates.reduce(function (sum, value) { return sum + value; }, 0) / candidates.length;
  }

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
    const smoothMargin = metrics.smooth.margin === undefined ? 0 : metrics.smooth.margin;
    const spread = Math.abs(sx - cx);
    const anomaly = metrics.anomaly;
    const axf = anomaly
      ? (anomaly.xf === undefined ? anomaly.x : anomaly.xf)
      : null;
    const ghost = metrics.ghost;
    if (ghost && ghost.z !== undefined && ghost.z >= GHOST_Z) {
      const gx = ghost.x;
      const gxf = ghost.xf === undefined ? gx : ghost.xf;
      const cues = { smooth: sx, continuity: cx, ghost: gx };
      if (Math.abs(gxf - cxf) <= 2.5) {
        return {
          confident: true,
          target: round((gxf + cxf) / 2, 2),
          why: 'ghost+continuity(' + gx + ',' + cx + ')',
          cues: cues,
          spread: spread
        };
      }
      if (ghost.z >= GHOST_Z_SOLO) {
        const border = borderMean(metrics, gxf, GHOST_AGREE);
        if (border !== null) {
          return {
            confident: true,
            target: round((gxf + border) / 2, 2),
            why: 'ghost(z=' + ghost.z.toFixed(2) + ',border)',
            cues: Object.assign({}, cues, { border: round(border, 2) }),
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
    }
    const combined = metrics.combined;
    if (
      combined &&
      combined.xf !== undefined &&
      combined.margin !== undefined &&
      combined.margin >= COMBINED_MARGIN &&
      Math.abs(combined.xf - cxf) > COMBINED_APART &&
      Math.abs(combined.xf - sxf) > COMBINED_APART
    ) {
      return {
        confident: true,
        target: round(combined.xf, 2),
        why: 'combined(margin=' + combined.margin.toFixed(2) + ')',
        cues: { smooth: sx, continuity: cx, combined: combined.x },
        spread: spread
      };
    }
    const cues = { smooth: sx, continuity: cx };
    if (Math.abs(sx - cx) <= 4) {
      return {
        confident: true,
        target: round((cxf + sxf) / 2, 2),
        why: 'continuity+smooth(' + cx + ',' + sx + ')',
        cues: cues,
        spread: spread
      };
    }
    const fill = metrics.piece && typeof metrics.piece.fill === 'number' ? metrics.piece.fill : 1;
    if (fill < LOW_FILL && margin >= 0.25) {
      const border = borderMean(metrics, cxf, LOW_FILL_AGREE);
      if (border !== null) {
        return {
          confident: true,
          target: round((cxf + border) / 2, 2),
          why: 'continuity(fill=' + fill.toFixed(2) + ',margin=' + margin.toFixed(2) + ')+border(' + border.toFixed(2) + ')',
          cues: Object.assign({}, cues, { border: round(border, 2) }),
          spread: spread
        };
      }
      return {
        confident: true,
        target: round(cxf, 2),
        why: 'continuity(fill=' + fill.toFixed(2) + ',margin=' + margin.toFixed(2) + ')',
        cues: cues,
        spread: spread
      };
    }
    if (margin > smoothMargin && margin >= 0.25) {
      return {
        confident: true,
        target: round(cxf, 2),
        why: 'continuity(margin=' + margin.toFixed(2) + ')',
        cues: cues,
        spread: spread
      };
    }
    if (axf !== null && Math.abs(sxf - axf) <= 4) {
      return {
        confident: true,
        target: round((sxf + axf) / 2, 2),
        why: 'smooth+anomaly(' + sx + ',' + anomaly.x + ')',
        cues: { smooth: sx, continuity: cx, anomaly: anomaly.x },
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
