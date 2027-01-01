// Unit tests for the gap metrics and the decision rule.
//
// The fixtures are synthetic inpainting scenes: a textured background whose
// hole was replaced with a smooth fill, and a piece carrying the original
// texture of that hole. The solver has to find the hole from the two images
// alone, so the tests assert the located offset against the known truth, and
// also cover the sub-pixel refinement and the decision ordering.

import { createRequire } from 'node:module';
import { fileURLToPath } from 'node:url';
import path from 'node:path';

const require = createRequire(import.meta.url);
const here = path.dirname(fileURLToPath(import.meta.url));
const metrics = require(path.join(here, '..', 'content', 'metrics.js'));
const decide = require(path.join(here, '..', 'content', 'decide.js'));

let failures = 0;
function check(name, condition, detail) {
  if (condition) {
    console.log('ok   ' + name);
  } else {
    failures += 1;
    console.log('FAIL ' + name + (detail ? ' :: ' + detail : ''));
  }
}

function texture(x, y) {
  const r = 128 + 60 * Math.sin(x * 0.31) + 30 * Math.cos(y * 0.47) + 18 * Math.sin((x + y) * 0.9);
  const g = 120 + 50 * Math.cos(x * 0.23 + y * 0.11) + 25 * Math.sin(y * 0.7);
  const b = 130 + 55 * Math.sin(x * 0.17 - y * 0.29) + 20 * Math.cos((x - y) * 0.5);
  return [clamp(r), clamp(g), clamp(b)];
}

function clamp(value) {
  return Math.max(0, Math.min(255, Math.round(value)));
}

function smoothFill(x, y, x0, y0, size) {
  const fx = (x - x0) / size;
  const fy = (y - y0) / size;
  const r = 110 + 40 * fx;
  const g = 115 + 35 * fy;
  const b = 120 + 30 * (fx + fy) / 2;
  return [clamp(r), clamp(g), clamp(b)];
}

function scene(options) {
  const width = options.width;
  const height = options.height;
  const pieceW = options.pieceW;
  const pieceH = options.pieceH;
  const holeX = options.holeX;
  const holeY = options.holeY;
  const margin = options.margin === undefined ? 12 : options.margin;
  const bg = { width: width, height: height, data: new Uint8ClampedArray(width * height * 4) };
  for (let y = 0; y < height; y += 1) {
    for (let x = 0; x < width; x += 1) {
      const index = (y * width + x) * 4;
      const inside = x >= holeX + margin && x < holeX + pieceW - margin && y >= holeY + 2 && y < holeY + pieceH - 2;
      const rgb = inside ? smoothFill(x, y, holeX, holeY, pieceW) : texture(x, y);
      bg.data[index] = rgb[0];
      bg.data[index + 1] = rgb[1];
      bg.data[index + 2] = rgb[2];
      bg.data[index + 3] = 255;
    }
  }
  // The puzzle strip is as tall as the background; its alpha carries the piece
  // shape and its colours are the original content of the hole.
  const pz = { width: pieceW, height: height, data: new Uint8ClampedArray(pieceW * height * 4) };
  for (let y = 0; y < height; y += 1) {
    for (let x = 0; x < pieceW; x += 1) {
      const index = (y * pieceW + x) * 4;
      const opaque = x >= margin && x < pieceW - margin && y >= holeY + 2 && y < holeY + pieceH - 2;
      const rgb = texture(holeX + x, y);
      pz.data[index] = rgb[0];
      pz.data[index + 1] = rgb[1];
      pz.data[index + 2] = rgb[2];
      pz.data[index + 3] = opaque ? 255 : 0;
    }
  }
  return { bg: bg, pz: pz };
}

function locate(options) {
  const { bg, pz } = scene(options);
  const report = metrics.computeMetrics(bg, pz);
  const decision = decide(report);
  return { report: report, decision: decision };
}

// --- sub-pixel refinement -------------------------------------------------
{
  const curve = [10, 6, 4, 6, 10];
  const vertex = metrics.subpix(curve, 2, 1);
  check('subpix finds the vertex of a symmetric dip', Math.abs(vertex - 2) < 1e-9, String(vertex));
  const skewed = [12, 5, 6, 9, 14];
  const refined = metrics.subpix(skewed, 1, 1);
  check('subpix moves toward the lower neighbour', refined > 1 && refined < 2, String(refined));
  check('subpix clamps at the edges', metrics.subpix(curve, 0, 1) === 0);
}

// --- one clean scene ------------------------------------------------------
{
  const truth = { width: 320, height: 160, pieceW: 64, pieceH: 44, holeX: 148, holeY: 40 };
  const { report, decision } = locate(truth);
  // A rectangular synthetic hole biases the ring contrast by a pixel or two;
  // the reference solver shows the same bias on this fixture, so the test
  // bounds the cues at three pixels and the decision at three.
  check(
    'flatness cues land within three pixels of the hole',
    Math.abs(report.smooth.x - truth.holeX) <= 3 && Math.abs(report.anomaly.x - truth.holeX) <= 3,
    'smooth=' + report.smooth.x + ' anomaly=' + report.anomaly.x
  );
  check(
    'the fused cue lands within three pixels of the hole',
    Math.abs(report.fused.x - truth.holeX) <= 3,
    'fused=' + report.fused.x + ' margin=' + report.fused.margin
  );
  check(
    'the combined cue lands within three pixels of the hole',
    Math.abs(report.combined.x - truth.holeX) <= 3,
    'combined=' + report.combined.x + ' margin=' + report.combined.margin
  );
  check(
    'the seam and hole cues are reported',
    typeof report.seam.x === 'number' && typeof report.hole.x === 'number',
    'seam=' + report.seam.x + ' hole=' + report.hole.x
  );
  check(
    'the decision follows the continuity cue and the smoothness peak when they agree',
    decision.why.indexOf('continuity+smooth') === 0 && decision.confident === true,
    decision.why
  );
  check(
    'the decided target lands within three pixels of the hole',
    Math.abs(decision.target - truth.holeX) <= 3,
    'target=' + decision.target + ' why=' + decision.why
  );
  // The reference solver's boundary pairing compares a piece edge pixel with
  // the background one step further along, which on a sharp rectangular hole
  // lands away from the hole; the decision must still follow the continuity
  // cue and the smoothness peak.
  check(
    'the decision follows the continuity cue even when the boundary cue differs',
    decision.why.indexOf('continuity') === 0,
    decision.why
  );
  check(
    'the continuity cue and the smoothness peak are reported',
    typeof report.gradcont.x === 'number' && typeof report.continuity.x === 'number' && typeof report.continuity.margin === 'number',
    'gradcont=' + report.gradcont.x + ' continuity=' + report.continuity.x + ' margin=' + report.continuity.margin
  );
  check('the piece report carries its rows', report.piece.w === 64 && report.piece.h === 160 && report.piece.rows[0] === 42 && report.piece.rows[1] === 81, JSON.stringify(report.piece));
  check(
    'the piece report carries its mask fill and the smoothness margin',
    typeof report.piece.fill === 'number' && report.piece.fill > 0 && typeof report.smooth.margin === 'number',
    'fill=' + report.piece.fill + ' margin=' + report.smooth.margin
  );
}

// --- a second scene at another offset -------------------------------------
{
  const truth = { width: 300, height: 140, pieceW: 60, pieceH: 40, holeX: 92, holeY: 30 };
  const { decision } = locate(truth);
  check(
    'a hole further left is located at its own offset',
    Math.abs(decision.target - truth.holeX) <= 3,
    'target=' + decision.target + ' why=' + decision.why
  );
}

// --- decision ordering ----------------------------------------------------
{
  const base = {
    piece: { w: 40, h: 40, rows: [2, 38] },
    smooth: { x: 120, xf: 120.2, score: 2.0 },
    continuity: { x: 122, xf: 122.4, score: -3.0, second_x: 60, second: -2.0, margin: 1.0 }
  };
  const agreed = decide(base);
  check('continuity and smoothness average when they agree', agreed.why === 'continuity+smooth(122,120)' && Math.abs(agreed.target - 121.3) < 0.01, agreed.why + ' ' + agreed.target);
  check('an agreeing continuity decision is reported as confident', agreed.confident === true);

  const solo = Object.assign({}, base, {
    smooth: { x: 60, xf: 60.2, score: 2.0 },
    continuity: { x: 210, xf: 210.4, score: -4.0, second_x: 60, second: -3.4, margin: 0.6 }
  });
  const strong = decide(solo);
  check('a strong continuity peak wins over the smoothness peak', strong.why === 'continuity(margin=0.60)' && Math.abs(strong.target - 210.4) < 0.01, strong.why + ' ' + strong.target);
  check('a strong continuity peak is reported as confident', strong.confident === true);

  const weak = Object.assign({}, base, {
    smooth: { x: 60, xf: 60.2, score: 2.0 },
    continuity: { x: 210, xf: 210.4, score: -3.4, second_x: 60, second: -3.3, margin: 0.1 }
  });
  const uncertain = decide(weak);
  check('a weak uncorroborated continuity peak is not confident', uncertain.confident === false && uncertain.why === 'continuity_weak(210,margin=0.10)', uncertain.why);
  check('a weak continuity peak keeps the sub-pixel position', Math.abs(uncertain.target - 210.4) < 0.01, String(uncertain.target));

  let threw = false;
  try {
    decide({ piece: { w: 40, h: 40, rows: [2, 38] }, smooth: { x: 10, xf: 10.0, score: 1.0 } });
  } catch (error) {
    threw = true;
  }
  check('a metrics report without the continuity cue is rejected', threw);
}

// --- sparse fill and combined override ------------------------------------
{
  const sparse = {
    piece: { w: 30, h: 50, rows: [2, 48], fill: 0.38 },
    smooth: { x: 100, xf: 100.1, score: 2.0, second_x: 0, second: 1.0, margin: 9.0 },
    continuity: { x: 199, xf: 199.2, score: -3.0, second_x: 60, second: -2.0, margin: 2.5 },
    anomaly: { x: 100, xf: 100.0, score: 2.0 }
  };
  const decided = decide(sparse);
  check(
    'a sparse piece trusts a corroborated continuity peak over a smoothness anomaly pair',
    decided.why === 'continuity(fill=0.38,margin=2.50)' && Math.abs(decided.target - 199.2) < 0.01 && decided.confident === true,
    decided.why + ' ' + decided.target
  );

  const sparseBorder = Object.assign({}, sparse, {
    boundary: { x: 203, xf: 203.2, score: 1.0 },
    seam: { x: 201, score: 0.5 },
    gradcont: { x: 203, score: 0.5 }
  });
  const refined = decide(sparseBorder);
  check(
    'a sparse piece averages agreeing border cues into the continuity pick',
    refined.why === 'continuity(fill=0.38,margin=2.50)+border(202.40)' && Math.abs(refined.target - 200.8) < 0.01,
    refined.why + ' ' + refined.target
  );

  const sparseOne = Object.assign({}, sparse, {
    boundary: { x: 203, xf: 203.2, score: 1.0 },
    seam: { x: 60, score: 0.5 },
    gradcont: { x: 60, score: 0.5 }
  });
  const one = decide(sparseOne);
  check(
    'one agreeing border cue does not move a sparse continuity pick',
    one.why === 'continuity(fill=0.38,margin=2.50)' && Math.abs(one.target - 199.2) < 0.01,
    one.why + ' ' + one.target
  );

  const dense = {
    piece: { w: 24, h: 14, rows: [2, 12], fill: 0.84 },
    smooth: { x: 119, xf: 119.0, score: 2.0, second_x: 0, second: 1.0, margin: 12.0 },
    continuity: { x: 46, xf: 46.0, score: -3.0, second_x: 60, second: -2.0, margin: 2.0 },
    anomaly: { x: 119, xf: 119.0, score: 2.0 }
  };
  const flat = decide(dense);
  check(
    'a dense piece prefers an agreeing smoothness anomaly pair when continuity is weaker',
    flat.why === 'smooth+anomaly(119,119)' && Math.abs(flat.target - 119) < 0.01,
    flat.why + ' ' + flat.target
  );

  const combined = {
    piece: { w: 20, h: 57, rows: [2, 56], fill: 0.72 },
    smooth: { x: 110, xf: 110.0, score: 2.0, second_x: 0, second: 1.0, margin: 0.5 },
    continuity: { x: 110, xf: 110.0, score: -3.0, second_x: 60, second: -2.0, margin: 0.3 },
    anomaly: { x: 109, xf: 109.0, score: 2.0 },
    combined: { x: 255, xf: 255.3, score: -6.0, second_x: 200, second: -4.0, margin: 1.7 }
  };
  const override = decide(combined);
  check(
    'a strong combined peak apart from continuity and smoothness overrides both',
    override.why === 'combined(margin=1.70)' && Math.abs(override.target - 255.3) < 0.01 && override.confident === true,
    override.why + ' ' + override.target
  );
}

// --- ghost cue ------------------------------------------------------------
{
  // A dark background carrying a soft bright blob at x = 50 and a piece whose
  // bright core is six pixels in from its left edge: the ghost cue must peak
  // where the core lands on the blob (50 - 6 = 44).
  const width = 90;
  const height = 40;
  const pw = 14;
  const bg = { width: width, height: height, data: new Uint8ClampedArray(width * height * 4) };
  for (let y = 0; y < height; y += 1) {
    for (let x = 0; x < width; x += 1) {
      const d = Math.hypot(x - 50, y - 20);
      const v = clamp(20 + 200 * Math.exp(-(d * d) / 30));
      const p = (y * width + x) * 4;
      bg.data[p] = v;
      bg.data[p + 1] = v;
      bg.data[p + 2] = v;
      bg.data[p + 3] = 255;
    }
  }
  const pz = { width: pw, height: height, data: new Uint8ClampedArray(pw * height * 4) };
  for (let y = 0; y < height; y += 1) {
    for (let x = 0; x < pw; x += 1) {
      const p = (y * pw + x) * 4;
      const inside = y >= 5 && y <= 35 && x >= 2 && x <= 11;
      const core = x >= 4 && x <= 8;
      const v = inside ? (core ? 250 : 40) : 0;
      pz.data[p] = v;
      pz.data[p + 1] = v;
      pz.data[p + 2] = v;
      pz.data[p + 3] = inside ? 255 : 0;
    }
  }
  const curve = metrics.ghostFill(bg, pz);
  let best = 0;
  for (let x = 1; x < curve.length; x += 1) {
    if (curve[x] > curve[best]) best = x;
  }
  check('ghostFill peaks where the piece bright core lands on the blob', Math.abs(best - 44) <= 2, 'best=' + best);
  check('ghostFill is a full offset curve', curve.length === width - pw + 1, String(curve.length));
}

// --- ghost decision --------------------------------------------------------
{
  const base = {
    piece: { w: 40, h: 40, rows: [2, 38] },
    smooth: { x: 120, xf: 120.2, score: 2.0 },
    continuity: { x: 122, xf: 122.4, score: -3.0, second_x: 60, second: -2.0, margin: 1.0 },
    ghost: { x: 200, xf: 200.3, score: 9.0, z: 1.5, second_x: 40, second: 4.0, margin: 5.0 }
  };
  const weak = decide(base);
  check('a weak ghost peak leaves the continuity decision in charge', weak.why === 'continuity+smooth(122,120)', weak.why);

  const strong = Object.assign({}, base, {
    ghost: { x: 121, xf: 121.4, score: 12.0, z: 4.6, second_x: 40, second: 4.0, margin: 8.0 }
  });
  const agreed = decide(strong);
  check('a strong ghost peak agreeing with continuity is averaged', agreed.why === 'ghost+continuity(121,122)' && Math.abs(agreed.target - 121.9) < 0.01 && agreed.confident === true, agreed.why + ' ' + agreed.target);

  const apart = Object.assign({}, base, {
    ghost: { x: 60, xf: 60.4, score: 12.0, z: 5.5, second_x: 200, second: 4.0, margin: 8.0 }
  });
  const solo = decide(apart);
  check('a strong ghost peak apart from continuity decides alone', solo.why === 'ghost(z=5.50)' && Math.abs(solo.target - 60.4) < 0.01 && solo.confident === true, solo.why + ' ' + solo.target);

  const soloBorder = Object.assign({}, apart, {
    boundary: { x: 61, xf: 61.2, score: 1.0 },
    seam: { x: 61, score: 0.5 },
    gradcont: { x: 60, score: 0.5 }
  });
  const ghostRefined = decide(soloBorder);
  check(
    'a solo ghost peak averages agreeing border cues',
    ghostRefined.why === 'ghost(z=5.50,border)' && Math.abs(ghostRefined.target - 60.57) < 0.01,
    ghostRefined.why + ' ' + ghostRefined.target
  );

  const soloOne = Object.assign({}, apart, {
    boundary: { x: 61, xf: 61.2, score: 1.0 },
    seam: { x: 200, score: 0.5 },
    gradcont: { x: 200, score: 0.5 }
  });
  const ghostOne = decide(soloOne);
  check(
    'one agreeing border cue does not move a solo ghost pick',
    ghostOne.why === 'ghost(z=5.50)' && Math.abs(ghostOne.target - 60.4) < 0.01,
    ghostOne.why + ' ' + ghostOne.target
  );

  const medium = Object.assign({}, base, {
    ghost: { x: 60, xf: 60.4, score: 9.0, z: 4.5, second_x: 200, second: 4.0, margin: 8.0 }
  });
  const fallback = decide(medium);
  check('an uncorroborated medium ghost peak leaves the continuity decision in charge', fallback.why === 'continuity+smooth(122,120)', fallback.why);
}

if (failures > 0) {
  console.log('\n' + failures + ' check(s) failed');
  process.exit(1);
}
console.log('\nall checks passed');
