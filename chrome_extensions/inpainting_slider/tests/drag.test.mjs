// Unit tests for the drag step planners.
//
// The drag reads the piece's start offset from the page, so the target can lie
// on either side of where the piece begins. These tests pin the step sizing
// and the secant probe to be signed toward the target and symmetric, so a gap
// left of the start converges with the same pacing as a gap to the right.

import { createRequire } from 'node:module';
import { fileURLToPath } from 'node:url';
import path from 'node:path';

const require = createRequire(import.meta.url);
const here = path.dirname(fileURLToPath(import.meta.url));
globalThis.UCSlider = {};
require(path.join(here, '..', 'content', 'drag.js'));
const drag = globalThis.UCSlider.drag;

let failures = 0;
function check(name, condition, detail) {
  if (condition) {
    console.log('ok   ' + name);
  } else {
    failures += 1;
    console.log('FAIL ' + name + (detail ? ' :: ' + detail : ''));
  }
}

const right = drag.coarseStep(120, 1, 1);
const left = drag.coarseStep(-120, 1, 1);
check('coarse step travels toward a target on the right', right > 0, String(right));
check('coarse step travels toward a target on the left', left < 0, String(left));
check('coarse step is symmetric about the target', Math.abs(right + left) < 1e-9, right + ' vs ' + left);
check('coarse step caps the piece travel at 9 px plus jitter', Math.abs(right - 10) < 1e-9, String(right));
check('coarse step closes 45 percent of a short remainder', Math.abs(drag.coarseStep(-3, 1, 0.4) + 1.75) < 1e-9, String(drag.coarseStep(-3, 1, 0.4)));
check('coarse step converts piece pixels with the slope', Math.abs(drag.coarseStep(4, 0.5, 0.5) - 4.6) < 1e-9, String(drag.coarseStep(4, 0.5, 0.5)));
check('coarse step keeps the slope on the left side', Math.abs(drag.coarseStep(-4, 0.5, 0.5) + 4.6) < 1e-9, String(drag.coarseStep(-4, 0.5, 0.5)));

const inside = drag.bracketStep(120, 120, 110, { dx: 120, cur: 110 }, { dx: 130, cur: 130 }, 1);
check('bracket step interpolates between the samples around the target', inside === 125, String(inside));
const below = drag.bracketStep(120, 100, 110, { dx: 100, cur: 110 }, null, 2);
check('bracket step steps by the remaining distance over the slope', below === 105, String(below));
const above = drag.bracketStep(120, 100, 130, null, { dx: 100, cur: 130 }, 2);
check('bracket step steps back when only a sample above the target exists', above === 95, String(above));
const clamped = drag.bracketStep(200, 0, 0, { dx: 0, cur: 0 }, null, 0.05);
check('bracket step clamps a mis-measured slope to a 45 px jump', clamped === 45, String(clamped));
const farClamped = drag.bracketStep(-50, 100, 130, null, { dx: 100, cur: 130 }, 0.05);
check('bracket step clamps a leftward jump to 45 px', farClamped === 55, String(farClamped));
check('bracket step returns null without a sample', drag.bracketStep(120, 100, 110, null, null, 1) === null);
check('bracket step returns null when both samples read the same offset', drag.bracketStep(120, 100, 110, { dx: 90, cur: 110 }, { dx: 120, cur: 110 }, 1) === null);
check('bracket step returns null once no handle position is left inside the bracket', drag.bracketStep(120, 100, 110, { dx: 100, cur: 110 }, { dx: 101, cur: 112 }, 1) === null);
check('bracket step tries the untried handle position inside a one pixel bracket', drag.bracketStep(120, 100, 110, { dx: 100, cur: 110 }, { dx: 102, cur: 114 }, 1) === 101);

if (failures > 0) {
  console.log(failures + ' check(s) failed');
  process.exit(1);
}
console.log('all drag checks passed');
