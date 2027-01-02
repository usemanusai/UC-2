'use strict';

// Gap-location metrics for inpainting slider captchas.
//
// The background is the scene with the mask region inpainted and the piece
// carries the original content of that region. Inpainting fills the hole with
// a smooth patch conditioned on the mask boundary, so at the true gap:
//
//   * the piece border continues the background just outside the mask
//     (boundary discontinuity),
//   * the background is smoother inside the mask than in a ring around it
//     (smoothness, background anomaly),
//   * the piece's blurred colours correlate with the blurred background, and
//   * the piece's fine detail lines up with flat background detail.
//
// Every offset is scored from the two images alone; nothing is guessed from
// the slider geometry. The port is arithmetic-for-arithmetic with the proven
// host-side solver, including the wrap-around dilation and the parabolic
// sub-pixel refinement.

(function () {
  const UC = (globalThis.UCSlider = globalThis.UCSlider || {});

  function toGray(img) {
    const out = new Float32Array(img.width * img.height);
    const data = img.data;
    for (let i = 0, p = 0; i < out.length; i += 1, p += 4) {
      out[i] = (data[p] + data[p + 1] + data[p + 2]) / 3;
    }
    return out;
  }

  function toMask(img) {
    const out = new Uint8Array(img.width * img.height);
    const data = img.data;
    for (let i = 0; i < out.length; i += 1) {
      out[i] = data[i * 4 + 3] > 127 ? 1 : 0;
    }
    return out;
  }

  function laplacian(gray, width, height) {
    const out = new Float32Array(width * height);
    for (let y = 1; y < height - 1; y += 1) {
      for (let x = 1; x < width - 1; x += 1) {
        const i = y * width + x;
        out[i] = Math.abs(
          4 * gray[i] - gray[i - width] - gray[i + width] - gray[i - 1] - gray[i + 1]
        );
      }
    }
    return out;
  }

  function dilate(mask, width, height, radius) {
    let current = mask;
    for (let step = 0; step < radius; step += 1) {
      const next = new Uint8Array(current.length);
      for (let y = 0; y < height; y += 1) {
        const up = ((y - 1 + height) % height) * width;
        const down = ((y + 1) % height) * width;
        const row = y * width;
        for (let x = 0; x < width; x += 1) {
          const left = (x - 1 + width) % width;
          const right = (x + 1) % width;
          next[row + x] =
            current[row + x] ||
            current[up + x] ||
            current[down + x] ||
            current[row + left] ||
            current[row + right];
        }
      }
      current = next;
    }
    return current;
  }

  // Boundary pairs for the four neighbour directions.
  //
  // The reference solver shifts the mask by (dy, dx) with zero fill and takes
  // the mask pixels that the shifted copy does not cover, then compares each
  // such piece pixel with the background one step further along (dy, dx). That
  // is reproduced here exactly: a mask pixel qualifies when its neighbour at
  // (y - dy, x - dx) is outside the mask (or outside the piece), and the pair
  // is only kept when (y + dy, x + dx) is still inside the piece.
  function boundaryPairs(mask, width, height) {
    const pairs = [];
    const dirs = [
      [0, 1],
      [0, -1],
      [1, 0],
      [-1, 0]
    ];
    for (const [dy, dx] of dirs) {
      for (let y = 0; y < height; y += 1) {
        for (let x = 0; x < width; x += 1) {
          if (!mask[y * width + x]) continue;
          const by = y - dy;
          const bx = x - dx;
          if (by >= 0 && by < height && bx >= 0 && bx < width && mask[by * width + bx]) continue;
          const ny = y + dy;
          const nx = x + dx;
          if (ny < 0 || ny >= height || nx < 0 || nx >= width) continue;
          pairs.push(y, x, ny, nx);
        }
      }
    }
    return pairs;
  }

  // Colour discontinuity across the mask border for every horizontal offset.
  function boundaryDiff(bg, pz) {
    const width = bg.width;
    const height = bg.height;
    const pw = pz.width;
    const ph = pz.height;
    const mask = toMask(pz);
    const pairs = boundaryPairs(mask, pw, ph);
    const count = pairs.length / 4;
    const offsets = width - pw + 1;
    const scores = new Float64Array(offsets);
    if (count === 0) return scores;
    for (let offset = 0; offset < offsets; offset += 1) {
      let sum = 0;
      let seen = 0;
      for (let k = 0; k < pairs.length; k += 4) {
        const py = pairs[k];
        const px = pairs[k + 1];
        const oy = pairs[k + 2];
        const ox = pairs[k + 3];
        const bx = offset + ox;
        if (bx < 0 || bx >= width || oy < 0 || oy >= height) continue;
        const pieceIndex = (py * pw + px) * 4;
        const bgIndex = (oy * width + bx) * 4;
        sum +=
          (Math.abs(pz.data[pieceIndex] - bg.data[bgIndex]) +
            Math.abs(pz.data[pieceIndex + 1] - bg.data[bgIndex + 1]) +
            Math.abs(pz.data[pieceIndex + 2] - bg.data[bgIndex + 2])) /
          3;
        seen += 1;
      }
      scores[offset] = seen > 0 ? sum / seen : 0;
    }
    return scores;
  }

  // Per-row prefix sums of a background-sized field, for interval sums.
  function rowPrefix(field, width, height) {
    const prefix = new Float64Array(height * (width + 1));
    for (let y = 0; y < height; y += 1) {
      let running = 0;
      const base = y * (width + 1);
      prefix[base] = 0;
      for (let x = 0; x < width; x += 1) {
        running += field[y * width + x];
        prefix[base + x + 1] = running;
      }
    }
    return prefix;
  }

  function intervalSum(prefix, width, y, from, to) {
    const base = y * (width + 1);
    const start = Math.max(0, Math.min(width, from));
    const stop = Math.max(0, Math.min(width, to));
    if (stop <= start) return 0;
    return prefix[base + stop] - prefix[base + start];
  }

  // Mean Laplacian inside the shifted mask minus the mean in a ring around it.
  //
  // The ring is built in background coordinates with the reference solver's
  // wrap-around dilation, so a piece strip as wide as the piece itself (the
  // real widget's strip is exactly that) dilates the same way here as there.
  // Rows of the mask are held as column intervals; dilation is interval
  // expansion, which keeps every offset's ring exact without touching every
  // background pixel.
  function ringFieldContrast(bg, pz, field, innerDilate, ring, combine) {
    const width = bg.width;
    const height = bg.height;
    const pw = pz.width;
    const ph = pz.height;
    const mask = toMask(pz);
    const prefix = rowPrefix(field, width, height);
    const pieceRows = new Array(ph);
    for (let y = 0; y < ph; y += 1) {
      const runs = [];
      let runStart = -1;
      for (let x = 0; x <= pw; x += 1) {
        const inside = x < pw && mask[y * pw + x];
        if (inside && runStart < 0) runStart = x;
        if (!inside && runStart >= 0) {
          runs.push([runStart, x - 1]);
          runStart = -1;
        }
      }
      pieceRows[y] = runs;
    }

    function accumulate(offset, radius, out) {
      for (let y = 0; y < ph; y += 1) {
        const runs = pieceRows[y];
        if (runs.length === 0) continue;
        for (let dy = -radius; dy <= radius; dy += 1) {
          const targetRow = (((y + dy) % height) + height) % height;
          const expand = radius - Math.abs(dy);
          for (const [a, b] of runs) {
            const from = offset + a - expand;
            const to = offset + b + expand;
            if (to < 0 || from > width - 1) continue;
            if (from < 0 || to > width - 1) {
              // Wrapped interval: split into the two sides of the background.
              const wrapped = [[from, to]];
              for (const [lo, hi] of wrapped) {
                if (lo < 0) {
                  out.push([targetRow, width + lo, width - 1]);
                  out.push([targetRow, 0, Math.min(hi, width - 1)]);
                } else {
                  out.push([targetRow, lo, Math.min(hi, width - 1)]);
                }
              }
            } else {
              out.push([targetRow, from, to]);
            }
          }
        }
      }
    }

    function coverageSum(intervals) {
      if (intervals.length === 0) return { sum: 0, count: 0 };
      intervals.sort((left, right) => left[0] - right[0] || left[1] - right[1]);
      let sum = 0;
      let count = 0;
      let currentRow = intervals[0][0];
      let currentFrom = intervals[0][1];
      let currentTo = intervals[0][2];
      const flush = () => {
        sum += intervalSum(prefix, width, currentRow, currentFrom, currentTo + 1);
        count += currentTo - currentFrom + 1;
      };
      for (let i = 1; i < intervals.length; i += 1) {
        const [row, from, to] = intervals[i];
        if (row === currentRow && from <= currentTo + 1) {
          if (to > currentTo) currentTo = to;
        } else {
          flush();
          currentRow = row;
          currentFrom = from;
          currentTo = to;
        }
      }
      flush();
      return { sum: sum, count: count };
    }

    function subtractCoverage(outerIntervals, innerIntervals) {
      // outer minus inner, both as [row, from, to] intervals
      const byRow = new Map();
      const push = (row, from, to) => {
        if (!byRow.has(row)) byRow.set(row, []);
        byRow.get(row).push([from, to]);
      };
      for (const [row, from, to] of outerIntervals) push(row, from, to);
      for (const [row, from, to] of innerIntervals) {
        if (!byRow.has(row)) continue;
        const pieces = [];
        for (const [ofrom, oto] of byRow.get(row)) {
          if (to < ofrom || from > oto) {
            pieces.push([ofrom, oto]);
            continue;
          }
          if (ofrom < from) pieces.push([ofrom, from - 1]);
          if (oto > to) pieces.push([to + 1, oto]);
        }
        byRow.set(row, pieces);
      }
      const result = [];
      for (const [row, pieces] of byRow.entries()) {
        for (const [from, to] of pieces) {
          if (to >= from) result.push([row, from, to]);
        }
      }
      return result;
    }

    const offsets = width - pw + 1;
    const scores = new Float64Array(offsets);
    for (let offset = 0; offset < offsets; offset += 1) {
      const inside = [];
      for (let y = 0; y < ph; y += 1) {
        for (const [a, b] of pieceRows[y]) {
          const from = offset + a;
          const to = offset + b;
          if (to < 0 || from > width - 1) continue;
          inside.push([y, Math.max(0, from), Math.min(width - 1, to)]);
        }
      }
      const outerDilated = [];
      accumulate(offset, ring, outerDilated);
      const innerDilated = [];
      accumulate(offset, innerDilate, innerDilated);
      const insideCoverage = coverageSum(inside);
      const outerCoverage = coverageSum(subtractCoverage(outerDilated, innerDilated));
      const hi = insideCoverage.count > 0 ? insideCoverage.sum / insideCoverage.count : 0;
      const ho = outerCoverage.count > 0 ? outerCoverage.sum / outerCoverage.count : 0;
      scores[offset] = combine(hi, ho);
    }
    return scores;
  }

  // Ring contrast over the Laplacian: how much rougher the background is in
  // the ring outside the mask than inside it.
  function ringContrast(bg, pz, innerDilate, ring) {
    const gray = toGray(bg);
    const lap = laplacian(gray, bg.width, bg.height);
    return ringFieldContrast(bg, pz, lap, innerDilate, ring, function (inside, outer) {
      return outer - inside;
    });
  }

  function smoothness(bg, pz) {
    return ringContrast(bg, pz, 2, 8);
  }

  function bgAnomaly(bg, pz) {
    return ringContrast(bg, pz, 1, 10);
  }

  // Per-pixel background gradient: the 3x3 mean of |dx| + |dy|, where dx and dy
  // are backward differences.
  function gradientField(gray, width, height) {
    const raw = new Float64Array(width * height);
    for (let y = 0; y < height; y += 1) {
      for (let x = 0; x < width; x += 1) {
        const i = y * width + x;
        const dx = Math.abs(gray[i] - (x > 0 ? gray[i - 1] : gray[i]));
        const dy = Math.abs(gray[i] - (y > 0 ? gray[i - width] : gray[i]));
        raw[i] = dx + dy;
      }
    }
    const out = new Float64Array(width * height);
    for (let y = 0; y < height; y += 1) {
      for (let x = 0; x < width; x += 1) {
        let sum = 0;
        let count = 0;
        for (let dy = -1; dy <= 1; dy += 1) {
          const yy = y + dy;
          if (yy < 0 || yy >= height) continue;
          for (let dx = -1; dx <= 1; dx += 1) {
            const xx = x + dx;
            if (xx < 0 || xx >= width) continue;
            sum += raw[yy * width + xx];
            count += 1;
          }
        }
        out[y * width + x] = count > 0 ? sum / count : 0;
      }
    }
    return out;
  }

  // Per-pixel local standard deviation of the background over a square window.
  function localStdField(gray, width, height, radius) {
    const out = new Float64Array(width * height);
    for (let y = 0; y < height; y += 1) {
      for (let x = 0; x < width; x += 1) {
        let sum = 0;
        let sumSq = 0;
        let count = 0;
        for (let dy = -radius; dy <= radius; dy += 1) {
          const yy = y + dy;
          if (yy < 0 || yy >= height) continue;
          for (let dx = -radius; dx <= radius; dx += 1) {
            const xx = x + dx;
            if (xx < 0 || xx >= width) continue;
            const value = gray[yy * width + xx];
            sum += value;
            sumSq += value * value;
            count += 1;
          }
        }
        const mean = count > 0 ? sum / count : 0;
        const variance = count > 0 ? Math.max(0, sumSq / count - mean * mean) : 0;
        out[y * width + x] = Math.sqrt(variance);
      }
    }
    return out;
  }

  // Log ratio of the gradient in the ring just outside the mask to the gradient
  // inside it. The inpainting fill is smoother than the photo around the hole,
  // and measuring the gradient instead of the Laplacian keeps the cue usable
  // when the fill carries low-frequency structure of its own.
  function edgeRatio(bg, pz) {
    const gray = toGray(bg);
    const field = gradientField(gray, bg.width, bg.height);
    return ringFieldContrast(bg, pz, field, 1, 5, function (inside, outer) {
      return Math.log((outer + 0.5) / (inside + 0.5));
    });
  }

  // Difference between the local standard deviation in a wide ring and inside
  // the mask: a filled hole carries less local spread than the photo it
  // replaced.
  function spreadDiff(bg, pz) {
    const gray = toGray(bg);
    const field = localStdField(gray, bg.width, bg.height, 2);
    return ringFieldContrast(bg, pz, field, 2, 12, function (inside, outer) {
      return outer - inside;
    });
  }

  // Sum of z-scored cue curves over the offsets that carry a full mask.
  function fuseCurves(curves, valid) {
    const offsets = curves[0].length;
    const fused = new Float64Array(offsets);
    for (const curve of curves) {
      let mean = 0;
      let count = 0;
      for (let x = 0; x < offsets; x += 1) {
        if (!valid[x]) continue;
        mean += curve[x];
        count += 1;
      }
      mean /= Math.max(count, 1);
      let variance = 0;
      for (let x = 0; x < offsets; x += 1) {
        if (!valid[x]) continue;
        variance += (curve[x] - mean) * (curve[x] - mean);
      }
      const sd = Math.sqrt(variance / Math.max(count, 1)) || 1;
      for (let x = 0; x < offsets; x += 1) fused[x] += (curve[x] - mean) / sd;
    }
    return fused;
  }

  function gaussianKernel(sigma) {
    const radius = Math.max(1, Math.ceil(3 * sigma));
    const kernel = new Float32Array(radius * 2 + 1);
    let total = 0;
    for (let i = -radius; i <= radius; i += 1) {
      const value = Math.exp(-(i * i) / (2 * sigma * sigma));
      kernel[i + radius] = value;
      total += value;
    }
    for (let i = 0; i < kernel.length; i += 1) kernel[i] /= total;
    return { kernel: kernel, radius: radius };
  }

  function gaussianBlur(source, width, height, sigma) {
    const { kernel, radius } = gaussianKernel(sigma);
    const horizontal = new Float32Array(width * height);
    for (let y = 0; y < height; y += 1) {
      const row = y * width;
      for (let x = 0; x < width; x += 1) {
        let sum = 0;
        for (let k = -radius; k <= radius; k += 1) {
          let sx = x + k;
          if (sx < 0) sx = 0;
          if (sx >= width) sx = width - 1;
          sum += source[row + sx] * kernel[k + radius];
        }
        horizontal[row + x] = sum;
      }
    }
    const out = new Float32Array(width * height);
    for (let y = 0; y < height; y += 1) {
      for (let x = 0; x < width; x += 1) {
        let sum = 0;
        for (let k = -radius; k <= radius; k += 1) {
          let sy = y + k;
          if (sy < 0) sy = 0;
          if (sy >= height) sy = height - 1;
          sum += horizontal[sy * width + x] * kernel[k + radius];
        }
        out[y * width + x] = sum;
      }
    }
    return out;
  }

  function pearson(a, b) {
    const n = a.length;
    if (n === 0) return 0;
    let meanA = 0;
    let meanB = 0;
    for (let i = 0; i < n; i += 1) {
      meanA += a[i];
      meanB += b[i];
    }
    meanA /= n;
    meanB /= n;
    let num = 0;
    let varA = 0;
    let varB = 0;
    for (let i = 0; i < n; i += 1) {
      const da = a[i] - meanA;
      const db = b[i] - meanB;
      num += da * db;
      varA += da * da;
      varB += db * db;
    }
    if (varA <= 1e-12 || varB <= 1e-12) return 0;
    return num / Math.sqrt(varA * varB);
  }

  // Correlation between the blurred piece and the blurred background.
  function blurCorr(bg, pz, sigma) {
    const width = bg.width;
    const height = bg.height;
    const pw = pz.width;
    const ph = pz.height;
    const blurSigma = sigma || 1.5;
    const bgBlur = gaussianBlur(toGray(bg), width, height, blurSigma);
    const alpha = new Float32Array(pw * ph);
    const weighted = new Float32Array(pw * ph);
    for (let i = 0; i < pw * ph; i += 1) {
      const a = pz.data[i * 4 + 3] / 255;
      alpha[i] = a;
      weighted[i] = ((pz.data[i * 4] + pz.data[i * 4 + 1] + pz.data[i * 4 + 2]) / 3) * a;
    }
    const blurredWeighted = gaussianBlur(weighted, pw, ph, blurSigma);
    const blurredAlpha = gaussianBlur(alpha, pw, ph, blurSigma);
    const pieceBlur = new Float32Array(pw * ph);
    const opaqueCols = new Array(pw);
    let opaqueCount = 0;
    for (let x = 0; x < pw; x += 1) {
      const rows = [];
      for (let y = 0; y < ph; y += 1) {
        const i = y * pw + x;
        const a = blurredAlpha[i];
        pieceBlur[i] = a > 0.05 ? blurredWeighted[i] / Math.max(a, 0.05) : 0;
        if (alpha[i] > 0.9) {
          rows.push(y);
          opaqueCount += 1;
        }
      }
      opaqueCols[x] = rows;
    }
    const offsets = width - pw + 1;
    const scores = new Float64Array(offsets);
    if (opaqueCount === 0) return scores;
    const aValues = new Float32Array(opaqueCount);
    let cursor = 0;
    for (let px = 0; px < pw; px += 1) {
      for (const py of opaqueCols[px]) aValues[cursor++] = pieceBlur[py * pw + px];
    }
    const bValues = new Float32Array(opaqueCount);
    for (let offset = 0; offset < offsets; offset += 1) {
      let cursorB = 0;
      let valid = true;
      for (let px = 0; px < pw && valid; px += 1) {
        const column = offset + px;
        if (column < 0 || column >= width) {
          valid = false;
          break;
        }
        for (const py of opaqueCols[px]) {
          if (py < 0 || py >= height) {
            valid = false;
            break;
          }
          bValues[cursorB++] = bgBlur[py * width + column];
        }
      }
      scores[offset] = valid ? pearson(aValues, bValues) : 0;
    }
    return scores;
  }

  function boxMean(source, width, height, radius) {
    const out = new Float32Array(width * height);
    const size = radius * 2 + 1;
    for (let y = 0; y < height; y += 1) {
      for (let x = 0; x < width; x += 1) {
        let sum = 0;
        for (let dy = -radius; dy <= radius; dy += 1) {
          let sy = y + dy;
          if (sy < 0) sy = 0;
          if (sy >= height) sy = height - 1;
          for (let dx = -radius; dx <= radius; dx += 1) {
            let sx = x + dx;
            if (sx < 0) sx = 0;
            if (sx >= width) sx = width - 1;
            sum += source[sy * width + sx];
          }
        }
        out[y * width + x] = sum / (size * size);
      }
    }
    return out;
  }

  // Correlation between the piece's fine detail and the background's flatness.
  function detailErase(bg, pz) {
    const width = bg.width;
    const height = bg.height;
    const pw = pz.width;
    const ph = pz.height;
    const bgDetail = boxMean(laplacian(toGray(bg), width, height), width, height, 1);
    const pieceDetail = boxMean(laplacian(toGray(pz), pw, ph), pw, ph, 1);
    const mask = toMask(pz);
    const innerCols = new Array(pw);
    const aValues = [];
    const positions = [];
    for (let x = 0; x < pw; x += 1) {
      const rows = [];
      for (let y = 0; y < ph; y += 1) {
        const i = y * pw + x;
        if (!mask[i]) continue;
        const up = ((y - 1 + ph) % ph) * pw + x;
        const down = ((y + 1) % ph) * pw + x;
        const left = y * pw + ((x - 1 + pw) % pw);
        const right = y * pw + ((x + 1) % pw);
        if (!mask[up] || !mask[down] || !mask[left] || !mask[right]) continue;
        rows.push(y);
        aValues.push(pieceDetail[i]);
        positions.push(y, x);
      }
      innerCols[x] = rows;
    }
    const offsets = width - pw + 1;
    const scores = new Float64Array(offsets);
    const count = aValues.length;
    if (count === 0) return scores;
    const a = Float32Array.from(aValues);
    const b = new Float32Array(count);
    for (let offset = 0; offset < offsets; offset += 1) {
      let cursor = 0;
      let valid = true;
      for (let px = 0; px < pw && valid; px += 1) {
        const rows = innerCols[px];
        if (rows.length === 0) continue;
        const column = offset + px;
        if (column < 0 || column >= width) {
          valid = false;
          break;
        }
        for (let r = 0; r < rows.length; r += 1) {
          const py = rows[r];
          if (py < 0 || py >= height) {
            valid = false;
            break;
          }
          b[cursor++] = bgDetail[py * width + column];
        }
      }
      scores[offset] = valid && cursor === count ? pearson(a, b) : 0;
    }
    return scores;
  }

  // Gradient continuity across the mask border.
  //
  // At the true gap the piece's border pixels continue the background, so the
  // step from the piece's border pixel to the background just outside it
  // matches the step from the piece's interior to its border. The mean
  // absolute difference of those two steps is minimised where the piece
  // belongs.
  // Brightness contrast of the piece's ghost inside the background, divided
  // by the background's own detail under the mask. The inpainting model
  // sometimes leaves a blurred copy of the piece in the hole, a glow where the
  // piece's brightest part was; the brightness difference between the
  // background pixels the piece's brightest fifteenth and darkest fifteenth
  // cover peaks where that ghost sits. Maximise the curve.
  function percentile(values, p) {
    const sorted = Array.prototype.slice.call(values).sort(function (a, b) {
      return a - b;
    });
    if (sorted.length === 0) return 0;
    const pos = (sorted.length - 1) * (p / 100);
    const low = Math.floor(pos);
    const high = Math.ceil(pos);
    if (low === high) return sorted[low];
    return sorted[low] + (sorted[high] - sorted[low]) * (pos - low);
  }

  function ghostFill(bg, pz) {
    const width = bg.width;
    const height = bg.height;
    const pw = pz.width;
    const ph = pz.height;
    const gray = toGray(bg);
    const mask = toMask(pz);
    const lap = laplacian(gray, width, height);
    const ys = [];
    const xs = [];
    const lum = [];
    for (let y = 0; y < ph; y += 1) {
      for (let x = 0; x < pw; x += 1) {
        if (!mask[y * pw + x]) continue;
        const p = (y * pw + x) * 4;
        ys.push(y);
        xs.push(x);
        lum.push((pz.data[p] + pz.data[p + 1] + pz.data[p + 2]) / 3);
      }
    }
    const highCut = percentile(lum, 85);
    const lowCut = percentile(lum, 15);
    const offsets = width - pw + 1;
    const scores = new Float64Array(offsets);
    for (let off = 0; off < offsets; off += 1) {
      let hiSum = 0;
      let hiCount = 0;
      let loSum = 0;
      let loCount = 0;
      let detail = 0;
      let total = 0;
      for (let k = 0; k < ys.length; k += 1) {
        const col = xs[k] + off;
        if (col < 0 || col >= width) continue;
        const i = ys[k] * width + col;
        detail += lap[i];
        total += 1;
        if (lum[k] >= highCut) {
          hiSum += gray[i];
          hiCount += 1;
        }
        if (lum[k] <= lowCut) {
          loSum += gray[i];
          loCount += 1;
        }
      }
      if (total === 0) {
        scores[off] = 0;
        continue;
      }
      const contrast = hiCount >= 4 && loCount >= 4 ? hiSum / hiCount - loSum / loCount : 0;
      scores[off] = contrast / (detail / total + 1);
    }
    return scores;
  }

  function gradientContinuity(bg, pz) {
    const width = bg.width;
    const pw = pz.width;
    const ph = pz.height;
    const mask = toMask(pz);
    const offsets = width - pw + 1;
    const scores = new Float64Array(offsets).fill(Infinity);
    const dirs = [
      [0, 1],
      [0, -1],
      [1, 0],
      [-1, 0]
    ];
    const groups = [];
    for (const [dy, dx] of dirs) {
      const oy = [];
      const ox = [];
      const pb = [];
      const step = [];
      for (let y = 0; y < ph; y += 1) {
        for (let x = 0; x < pw; x += 1) {
          if (!mask[y * pw + x]) continue;
          const ny = y + dy;
          const nx = x + dx;
          if (ny < 0 || ny >= ph || nx < 0 || nx >= pw) continue;
          if (mask[ny * pw + nx]) continue;
          const iy = Math.min(ph - 1, Math.max(0, 2 * y - ny));
          const ix = Math.min(pw - 1, Math.max(0, 2 * x - nx));
          const i = (y * pw + x) * 4;
          const j = (iy * pw + ix) * 4;
          oy.push(ny);
          ox.push(nx);
          for (let c = 0; c < 3; c += 1) {
            pb.push(pz.data[i + c]);
            step.push(pz.data[i + c] - pz.data[j + c]);
          }
        }
      }
      groups.push({ oy: oy, ox: ox, pb: pb, step: step, n: oy.length });
    }
    for (let offset = 0; offset < offsets; offset += 1) {
      let sum = 0;
      let seen = 0;
      for (const group of groups) {
        for (let k = 0; k < group.n; k += 1) {
          const col = offset + group.ox[k];
          if (col < 0 || col >= width) continue;
          const j = (group.oy[k] * width + col) * 4;
          for (let c = 0; c < 3; c += 1) {
            const bout = bg.data[j + c];
            const border = group.pb[k * 3 + c];
            sum += Math.abs(bout - border - group.step[k * 3 + c]);
          }
          seen += 1;
        }
      }
      scores[offset] = seen >= 20 ? sum / (seen * 3) : Infinity;
    }
    return scores;
  }

  // Fused continuity score: 3 * gradient continuity + 2 * hole smoothness +
  // 0.5 * seam step over the valid offsets. The smoothness curve is maximised,
  // so it enters negated. Every z-score is clamped to two and a half standard
  // deviations before weighting so one cue's outlier cannot outvote the rest.
  function continuityCurve(zGrad, zSmooth, zSeam, valid) {
    const offsets = zGrad.length;
    const out = new Float64Array(offsets).fill(Infinity);
    const clamp = function (value) {
      return Math.min(2.5, Math.max(-2.5, value));
    };
    for (let x = 0; x < offsets; x += 1) {
      if (!valid[x]) continue;
      out[x] = 3 * clamp(zGrad[x]) + 2 * clamp(-zSmooth[x]) + 0.5 * clamp(zSeam[x]);
    }
    return out;
  }

  // Parabolic vertex refinement around an integer argmin/argmax.
  function subpix(arr, index, sign) {
    if (index <= 0 || index >= arr.length - 1) return index;
    const direction = sign === undefined ? 1 : sign;
    const a = arr[index - 1] * direction;
    const b = arr[index] * direction;
    const c = arr[index + 1] * direction;
    if (!Number.isFinite(a) || !Number.isFinite(b) || !Number.isFinite(c)) return index;
    const denominator = a - 2 * b + c;
    if (Math.abs(denominator) < 1e-9) return index;
    const offset = (0.5 * (a - c)) / denominator;
    return index + Math.max(-1, Math.min(1, offset));
  }

  function median(values) {
    if (values.length === 0) return 0;
    const sorted = Array.from(values).sort((a, b) => a - b);
    const middle = Math.floor(sorted.length / 2);
    if (sorted.length % 2 === 1) return sorted[middle];
    return (sorted[middle - 1] + sorted[middle]) / 2;
  }

  function argExtreme(values, valid, mode) {
    let best = -1;
    let bestValue = mode === 'min' ? Infinity : -Infinity;
    for (let x = 0; x < values.length; x += 1) {
      if (!valid[x]) continue;
      const value = values[x];
      if (mode === 'min' ? value < bestValue : value > bestValue) {
        bestValue = value;
        best = x;
      }
    }
    return best < 0 ? 0 : best;
  }

  function round(value, digits) {
    const factor = Math.pow(10, digits);
    return Math.round(value * factor) / factor;
  }

  // Every cue's per-offset curve, reduced to the same report the host solver prints.
  // Seam step: mean colour step between the piece's mask border and the
  // background pixel one step outside it. The piece carries the original
  // content of the hole, so where it covers the hole its border continues the
  // background. Flat areas score just as low, which is why the decision fuses
  // this curve with the hole's smoothness instead of trusting it alone.
  function seamDiff(bg, pz) {
    const width = bg.width;
    const height = bg.height;
    const pw = pz.width;
    const ph = pz.height;
    const mask = toMask(pz);
    const offsets = width - pw + 1;
    const scores = new Float64Array(offsets).fill(Infinity);
    const values = [];
    const outY = [];
    const outX = [];
    const dirs = [
      [0, 1],
      [0, -1],
      [1, 0],
      [-1, 0]
    ];
    for (const [dy, dx] of dirs) {
      for (let y = 0; y < ph; y += 1) {
        for (let x = 0; x < pw; x += 1) {
          if (!mask[y * pw + x]) continue;
          const ny = y - dy;
          const nx = x - dx;
          if (ny >= 0 && ny < ph && nx >= 0 && nx < pw && mask[ny * pw + nx]) continue;
          if (ny < 0 || ny >= ph || nx < 0 || nx >= pw) continue;
          const i = (y * pw + x) * 4;
          values.push((pz.data[i] + pz.data[i + 1] + pz.data[i + 2]) / 3);
          outY.push(ny);
          outX.push(nx);
        }
      }
    }
    for (let offset = 0; offset < offsets; offset += 1) {
      let sum = 0;
      let seen = 0;
      for (let k = 0; k < values.length; k += 1) {
        const col = offset + outX[k];
        if (col < 0 || col >= width) continue;
        const j = (outY[k] * width + col) * 4;
        sum += Math.abs(values[k] - (bg.data[j] + bg.data[j + 1] + bg.data[j + 2]) / 3);
        seen += 1;
      }
      scores[offset] = seen >= 20 ? sum / seen : Infinity;
    }
    return scores;
  }

  // Relative smoothness of the background under the mask: the local spread in
  // a 5x5 window divided by the mean spread of a 31x31 window around it. The
  // inpainting fill is smoother than the photo it replaced, so the ratio dips
  // where the mask covers the hole and stays near one elsewhere, including on
  // flat parts of the photo that carry no texture at all.
  function holeSmooth(bg, pz) {
    const width = bg.width;
    const height = bg.height;
    const pw = pz.width;
    const ph = pz.height;
    const mask = toMask(pz);
    const gray = toGray(bg);
    const spread = localStdField(gray, width, height, 2);
    const wide = boxMean(spread, width, height, 15);
    const field = new Float64Array(width * height);
    for (let i = 0; i < field.length; i += 1) field[i] = spread[i] / (wide[i] + 0.5);
    const offsets = width - pw + 1;
    const scores = new Float64Array(offsets).fill(Infinity);
    const ys = [];
    const xs = [];
    for (let y = 0; y < ph; y += 1) {
      for (let x = 0; x < pw; x += 1) {
        if (!mask[y * pw + x]) continue;
        ys.push(y);
        xs.push(x);
      }
    }
    for (let offset = 0; offset < offsets; offset += 1) {
      let sum = 0;
      let seen = 0;
      for (let k = 0; k < ys.length; k += 1) {
        const col = offset + xs[k];
        if (col < 0 || col >= width) continue;
        sum += field[ys[k] * width + col];
        seen += 1;
      }
      scores[offset] = seen >= 20 ? sum / seen : Infinity;
    }
    return scores;
  }

  // Z-scored copy of a curve over the offsets that hold a full mask.
  function zCurve(curve, valid) {
    const offsets = curve.length;
    let mean = 0;
    let count = 0;
    for (let x = 0; x < offsets; x += 1) {
      if (!valid[x]) continue;
      mean += curve[x];
      count += 1;
    }
    mean /= Math.max(count, 1);
    let variance = 0;
    for (let x = 0; x < offsets; x += 1) {
      if (!valid[x]) continue;
      variance += (curve[x] - mean) * (curve[x] - mean);
    }
    const sd = Math.sqrt(variance / Math.max(count, 1)) || 1;
    const out = new Float64Array(offsets);
    for (let x = 0; x < offsets; x += 1) out[x] = valid[x] ? (curve[x] - mean) / sd : Infinity;
    return out;
  }

  function computeMetrics(bg, pz) {
    const width = bg.width;
    const pw = pz.width;
    const ph = pz.height;
    const mask = toMask(pz);
    let top = -1;
    let bottom = -1;
    let left = pw;
    let right = -1;
    let area = 0;
    for (let y = 0; y < ph; y += 1) {
      for (let x = 0; x < pw; x += 1) {
        if (!mask[y * pw + x]) continue;
        if (top < 0) top = y;
        bottom = y;
        if (x < left) left = x;
        if (x > right) right = x;
        area += 1;
      }
    }
    const fill = area / Math.max(1, (right - left + 1) * (bottom - top + 1));
    const boundary = boundaryDiff(bg, pz);
    const smooth = smoothness(bg, pz);
    const corr = blurCorr(bg, pz, 1.5);
    const detail = detailErase(bg, pz);
    const anomaly = bgAnomaly(bg, pz);
    const edge = edgeRatio(bg, pz);
    const spread = spreadDiff(bg, pz);
    const offsets = boundary.length;
    const valid = new Uint8Array(offsets);
    for (let x = 0; x < offsets; x += 1) {
      valid[x] = x >= 4 && x <= width - pw - 4 ? 1 : 0;
    }
    const boundaryX = argExtreme(boundary, valid, 'min');
    const smoothX = argExtreme(smooth, valid, 'max');
    let smoothSecondX = -1;
    let smoothSecond = -Infinity;
    for (let x = 0; x < offsets; x += 1) {
      if (!valid[x] || Math.abs(x - smoothX) < 10) continue;
      if (smooth[x] > smoothSecond) {
        smoothSecond = smooth[x];
        smoothSecondX = x;
      }
    }
    const smoothMargin = smoothSecondX >= 0 ? smooth[smoothX] - smoothSecond : 0;
    const corrX = argExtreme(corr, valid, 'max');
    const detailX = argExtreme(detail, valid, 'min');
    const anomalyX = argExtreme(anomaly, valid, 'max');
    const edgeX = argExtreme(edge, valid, 'max');
    const spreadX = argExtreme(spread, valid, 'max');
    const fused = fuseCurves([edge, spread], valid);
    const fusedX = argExtreme(fused, valid, 'max');
    let secondX = -1;
    let second = -Infinity;
    for (let x = 0; x < offsets; x += 1) {
      if (!valid[x] || Math.abs(x - fusedX) < 10) continue;
      if (fused[x] > second) {
        second = fused[x];
        secondX = x;
      }
    }
    const margin = secondX >= 0 ? fused[fusedX] - second : 0;
    const seamCurve = seamDiff(bg, pz);
    const holeCurve = holeSmooth(bg, pz);
    const gradCurve = gradientContinuity(bg, pz);
    const zSeam = zCurve(seamCurve, valid);
    const zHole = zCurve(holeCurve, valid);
    const combined = new Float64Array(offsets);
    for (let x = 0; x < offsets; x += 1) combined[x] = valid[x] ? zSeam[x] + 2 * zHole[x] : Infinity;
    const combinedX = argExtreme(combined, valid, 'min');
    let combinedSecondX = -1;
    let combinedSecond = Infinity;
    for (let x = 0; x < offsets; x += 1) {
      if (!valid[x] || Math.abs(x - combinedX) < 10) continue;
      if (combined[x] < combinedSecond) {
        combinedSecond = combined[x];
        combinedSecondX = x;
      }
    }
    const combinedMargin = combinedSecondX >= 0 ? combinedSecond - combined[combinedX] : 0;
    const seamX = argExtreme(seamCurve, valid, 'min');
    const holeX = argExtreme(holeCurve, valid, 'min');
    const gradX = argExtreme(gradCurve, valid, 'min');
    const zGrad = zCurve(gradCurve, valid);
    const zSmooth = zCurve(smooth, valid);
    const ghostCurve = ghostFill(bg, pz);
    const zGhost = zCurve(ghostCurve, valid);
    const ghostX = argExtreme(ghostCurve, valid, 'max');
    let ghostSecondX = -1;
    let ghostSecond = -Infinity;
    for (let x = 0; x < offsets; x += 1) {
      if (!valid[x] || Math.abs(x - ghostX) < 10) continue;
      if (ghostCurve[x] > ghostSecond) {
        ghostSecond = ghostCurve[x];
        ghostSecondX = x;
      }
    }
    const ghostMargin = ghostSecondX >= 0 ? ghostCurve[ghostX] - ghostSecond : 0;
    const continuity = continuityCurve(zGrad, zSmooth, zSeam, valid);
    const continuityX = argExtreme(continuity, valid, 'min');
    let continuitySecondX = -1;
    let continuitySecond = Infinity;
    for (let x = 0; x < offsets; x += 1) {
      if (!valid[x] || Math.abs(x - continuityX) < 10) continue;
      if (continuity[x] < continuitySecond) {
        continuitySecond = continuity[x];
        continuitySecondX = x;
      }
    }
    const continuityMargin = continuitySecondX >= 0 ? continuitySecond - continuity[continuityX] : 0;
    const low = Math.max(0, boundaryX - 8);
    const high = Math.min(offsets, boundaryX + 9);
    const neighbours = [];
    for (let x = low; x < high; x += 1) {
      if (x !== boundaryX) neighbours.push(boundary[x]);
    }
    const base = high - low > 3 && neighbours.length > 0 ? median(neighbours) : boundary[boundaryX];
    const validScores = [];
    for (let x = 0; x < offsets; x += 1) {
      if (valid[x]) validScores.push(boundary[x]);
    }
    const profile = {};
    for (let x = Math.max(0, boundaryX - 6); x < Math.min(offsets, boundaryX + 7); x += 1) {
      profile[x] = round(boundary[x], 2);
    }
    return {
      piece: { w: pw, h: ph, rows: [top, bottom], area: area, fill: round(fill, 4) },
      boundary: {
        x: boundaryX,
        xf: round(subpix(boundary, boundaryX, 1), 2),
        score: round(boundary[boundaryX], 2),
        base: round(base, 2),
        dip: round(base - boundary[boundaryX], 2),
        global_median: round(median(validScores), 2),
        profile_near_best: profile
      },
      smooth: {
        x: smoothX,
        xf: round(subpix(smooth, smoothX, -1), 2),
        score: round(smooth[smoothX], 2),
        second_x: smoothSecondX,
        second: smoothSecondX >= 0 ? round(smoothSecond, 2) : 0,
        margin: round(smoothMargin, 3)
      },
      corr: { x: corrX, score: round(corr[corrX], 3) },
      detail: { x: detailX, score: round(detail[detailX], 3) },
      anomaly: { x: anomalyX, xf: round(subpix(anomaly, anomalyX, -1), 2), score: round(anomaly[anomalyX], 2) },
      edge: { x: edgeX, xf: round(subpix(edge, edgeX, -1), 2), score: round(edge[edgeX], 3) },
      spread: { x: spreadX, xf: round(subpix(spread, spreadX, -1), 2), score: round(spread[spreadX], 3) },
      seam: { x: seamX, score: round(seamCurve[seamX], 3) },
      hole: { x: holeX, score: round(holeCurve[holeX], 4) },
      gradcont: { x: gradX, score: round(gradCurve[gradX], 3) },
      ghost: {
        x: ghostX,
        xf: round(subpix(ghostCurve, ghostX, -1), 2),
        score: round(ghostCurve[ghostX], 3),
        z: round(zGhost[ghostX], 3),
        second_x: ghostSecondX,
        second: ghostSecondX >= 0 ? round(ghostSecond, 3) : 0,
        margin: round(ghostMargin, 3)
      },
      continuity: {
        x: continuityX,
        xf: round(subpix(continuity, continuityX, 1), 2),
        score: round(continuity[continuityX], 3),
        second_x: continuitySecondX,
        second: continuitySecondX >= 0 ? round(continuitySecond, 3) : 0,
        margin: round(continuityMargin, 3)
      },
      combined: {
        x: combinedX,
        xf: round(subpix(combined, combinedX, 1), 2),
        score: round(combined[combinedX], 3),
        second_x: combinedSecondX,
        second: combinedSecondX >= 0 ? round(combinedSecond, 3) : 0,
        margin: round(combinedMargin, 3)
      },
      fused: {
        x: fusedX,
        xf: round(subpix(fused, fusedX, -1), 2),
        score: round(fused[fusedX], 3),
        second_x: secondX,
        second: secondX >= 0 ? round(second, 3) : 0,
        margin: round(margin, 3)
      }
    };
  }

  UC.metrics = {
    toGray: toGray,
    toMask: toMask,
    laplacian: laplacian,
    dilate: dilate,
    boundaryDiff: boundaryDiff,
    ringContrast: ringContrast,
    ringFieldContrast: ringFieldContrast,
    smoothness: smoothness,
    bgAnomaly: bgAnomaly,
    gradientField: gradientField,
    localStdField: localStdField,
    edgeRatio: edgeRatio,
    spreadDiff: spreadDiff,
    fuseCurves: fuseCurves,
    seamDiff: seamDiff,
    holeSmooth: holeSmooth,
    gradientContinuity: gradientContinuity,
    ghostFill: ghostFill,
    percentile: percentile,
    continuityCurve: continuityCurve,
    zCurve: zCurve,
    gaussianBlur: gaussianBlur,
    blurCorr: blurCorr,
    detailErase: detailErase,
    subpix: subpix,
    median: median,
    computeMetrics: computeMetrics
  };

  if (typeof module !== 'undefined' && module.exports) {
    module.exports = UC.metrics;
  }
})();
