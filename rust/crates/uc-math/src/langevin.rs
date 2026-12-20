//! Fractional Langevin equation and fractional Brownian motion motor control.
//!
//! Port of `engine/kernel/math_engine/langevin.py`: viscoelastic biological
//! noise, muscle damping, and a real-time Bubble Entropy feedback loop that
//! re-calibrates the noise floor until the trajectory is statistically human.

use nalgebra::{DMatrix, DVector};
use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};
use statrs::distribution::{ContinuousCDF, Normal};

use crate::MathError;

/// Hurst parameter range used by the motor controller.
pub const DEFAULT_HURST_RANGE: (f64, f64) = (0.35, 0.85);

/// Numerical nugget added to the covariance diagonal.
pub const COVARIANCE_NUGGET: f64 = 1e-9;

/// Generate a fractional Brownian motion path of length `steps`.
///
/// Builds the fBm covariance `C(t, s) = ½(t^2H + s^2H − |t − s|^2H)`, scales by
/// `sigma²`, and factors it through Cholesky. When the matrix is not positive
/// definite the eigenvalue factorisation is used, matching the SciPy fallback
/// (`L = V · sqrt(λ)`).
pub fn generate_fbm(
    steps: usize,
    hurst: f64,
    sigma: f64,
    rng: &mut impl Rng,
) -> Result<Vec<f64>, MathError> {
    if steps <= 1 {
        return Ok(vec![0.0; steps]);
    }
    let exponent = 2.0 * hurst;
    let unit = 1.0 / steps as f64;
    let times: Vec<f64> = (1..=steps).map(|i| (i as f64 * unit).max(0.01)).collect();

    let mut covariance = DMatrix::<f64>::zeros(steps, steps);
    for row in 0..steps {
        for column in 0..steps {
            let t = times[row];
            let s = times[column];
            let value = 0.5 * (t.powf(exponent) + s.powf(exponent) - (t - s).abs().powf(exponent));
            covariance[(row, column)] = sigma * sigma * value;
        }
        covariance[(row, row)] += COVARIANCE_NUGGET;
    }

    let factor = match covariance.clone().cholesky() {
        Some(cholesky) => cholesky.l(),
        None => {
            let eigen = covariance.symmetric_eigen();
            let scaled = eigen.eigenvectors.clone()
                * DMatrix::from_diagonal(&DVector::from_iterator(
                    steps,
                    eigen.eigenvalues.iter().map(|v| v.max(0.0).sqrt()),
                ));
            scaled
        }
    };

    let normal = Normal::new(0.0, 1.0).map_err(|e| MathError::Numerical(e.to_string()))?;
    let noise = DVector::from_iterator(
        steps,
        (0..steps).map(|_| normal.inverse_cdf(rng.random::<f64>())),
    );
    let path = factor * noise;
    let origin = path[0];
    Ok(path.iter().map(|value| *value - origin).collect())
}

/// Number of swaps Bubble Sort needs to order `values`.
pub fn bubble_sort_swaps(values: &[f64]) -> usize {
    let mut working = values.to_vec();
    let length = working.len();
    let mut swaps = 0usize;
    for i in 0..length {
        for j in 0..length.saturating_sub(i + 1) {
            if working[j] > working[j + 1] {
                working.swap(j, j + 1);
                swaps += 1;
            }
        }
    }
    swaps
}

/// Rényi entropy of order two over the swap-count distribution.
fn collision_entropy(series: &[f64], dimension: usize) -> f64 {
    let vectors = series.len().saturating_sub(dimension.saturating_sub(1));
    if vectors == 0 {
        return 0.0;
    }
    let max_swaps = dimension.saturating_sub(1) * dimension / 2;
    let mut counts = vec![0.0; max_swaps + 1];
    for start in 0..vectors {
        let window = &series[start..start + dimension];
        let swaps = bubble_sort_swaps(window);
        if swaps <= max_swaps {
            counts[swaps] += 1.0;
        }
    }
    let probabilities: Vec<f64> = counts.iter().map(|count| count / vectors as f64).collect();
    let sum_squares: f64 = probabilities.iter().map(|p| p * p).sum::<f64>();
    if sum_squares <= 0.0 {
        return 0.0;
    }
    -sum_squares.ln()
}

/// Bubble Entropy of a one-dimensional series.
///
/// `bEn = (H_R(m+1) − H_R(m)) / ln((m+1)/(m−1))`.
pub fn compute_bubble_entropy(series: &[f64], m: usize) -> f64 {
    let embedding = m.max(1);
    if series.len() < embedding + 2 {
        return 0.0;
    }
    let h_m = collision_entropy(series, embedding);
    let h_m_plus_one = collision_entropy(series, embedding + 1);
    let denominator = if embedding > 1 {
        ((embedding as f64 + 1.0) / (embedding as f64 - 1.0)).ln()
    } else {
        1.0
    };
    if denominator == 0.0 {
        return 0.0;
    }
    (h_m_plus_one - h_m) / denominator
}

/// Physical parameters of one trajectory.
#[derive(Debug, Clone, Copy)]
pub struct PathParams {
    /// Start point in pixels.
    pub start: (f64, f64),
    /// Target point in pixels.
    pub target: (f64, f64),
    /// Integration steps.
    pub steps: usize,
    /// Time step in seconds.
    pub dt: f64,
    /// Mass.
    pub mass: f64,
    /// Viscosity.
    pub eta: f64,
    /// Proportional gain.
    pub k_p: f64,
    /// Derivative gain.
    pub k_d: f64,
}

impl Default for PathParams {
    fn default() -> Self {
        Self {
            start: (0.0, 0.0),
            target: (0.0, 0.0),
            steps: 60,
            dt: 0.005,
            mass: 1.2,
            eta: 0.4,
            k_p: 2.0,
            k_d: 0.25,
        }
    }
}

/// Stochastic cursor trajectory generator.
#[derive(Debug, Clone)]
pub struct FleMotorControl {
    hurst_range: (f64, f64),
    seed: Option<u64>,
}

impl Default for FleMotorControl {
    fn default() -> Self {
        Self {
            hurst_range: DEFAULT_HURST_RANGE,
            seed: None,
        }
    }
}

impl FleMotorControl {
    /// Build a controller with an explicit Hurst range.
    pub fn new(hurst_range: (f64, f64)) -> Self {
        Self {
            hurst_range,
            seed: None,
        }
    }

    /// Pin the RNG seed for reproducible trajectories in tests.
    pub fn with_seed(hurst_range: (f64, f64), seed: u64) -> Self {
        Self {
            hurst_range,
            seed: Some(seed),
        }
    }

    /// Generate a 2-D trajectory from `start` to `target`.
    ///
    /// Integrates the discretised fractional Langevin equation with a power-law
    /// viscoelastic kernel `γ_j = eta·(k−j+1)^(−α)`, `α = 2 − 2H`, and a
    /// proportional-derivative control force. The Bubble Entropy calibration
    /// loop re-scales the noise floor up to three times.
    pub fn generate_path(&self, params: &PathParams) -> Result<Vec<(f64, f64)>, MathError> {
        let PathParams {
            start,
            target,
            steps,
            dt,
            mass,
            eta,
            k_p,
            k_d,
        } = *params;
        if steps == 0 {
            return Ok(Vec::new());
        }
        let mut rng: StdRng = match self.seed {
            Some(seed) => StdRng::seed_from_u64(seed),
            None => StdRng::from_os_rng(),
        };

        let (start_x, start_y) = start;
        let (target_x, target_y) = target;
        let distance = (target_x - start_x).hypot(target_y - start_y);
        let (h_min, h_max) = self.hurst_range;
        let normalised = (distance / 800.0).min(1.0);
        let hurst = (h_max - normalised * (h_max - h_min)).clamp(h_min, h_max);
        let alpha = 2.0 - 2.0 * hurst;
        let expected_entropy = hurst / 2.0 + 0.75;
        let mut noise_scale = 15.0;

        let mut x = vec![0.0; steps];
        let mut y = vec![0.0; steps];

        for _ in 0..3 {
            let fbm_x = generate_fbm(steps, hurst, 1.0, &mut rng)?;
            let fbm_y = generate_fbm(steps, hurst, 1.0, &mut rng)?;
            let mut fgn_x: Vec<f64> = (1..steps).map(|i| (fbm_x[i] - fbm_x[i - 1]) / dt).collect();
            let mut fgn_y: Vec<f64> = (1..steps).map(|i| (fbm_y[i] - fbm_y[i - 1]) / dt).collect();
            if !fgn_x.is_empty() {
                fgn_x.push(*fgn_x.last().unwrap());
                fgn_y.push(*fgn_y.last().unwrap());
            }

            let mut v_x = vec![0.0; steps];
            let mut v_y = vec![0.0; steps];
            x[0] = start_x;
            y[0] = start_y;

            for k in 0..steps.saturating_sub(1) {
                let mut damping_x = 0.0;
                let mut damping_y = 0.0;
                for j in 0..=k {
                    let gamma = eta * ((k - j + 1) as f64).powf(-alpha);
                    damping_x += gamma * v_x[j];
                    damping_y += gamma * v_y[j];
                }
                let force_x = k_p * (target_x - x[k]) - k_d * v_x[k];
                let force_y = k_p * (target_y - y[k]) - k_d * v_y[k];
                v_x[k + 1] = v_x[k] + (dt / mass) * (-damping_x + force_x + noise_scale * fgn_x[k]);
                v_y[k + 1] = v_y[k] + (dt / mass) * (-damping_y + force_y + noise_scale * fgn_y[k]);
                x[k + 1] = x[k] + dt * v_x[k];
                y[k + 1] = y[k] + dt * v_y[k];
            }

            let speeds: Vec<f64> = v_x
                .iter()
                .zip(v_y.iter())
                .map(|(vx, vy)| vx.hypot(*vy))
                .collect();
            let actual_entropy = compute_bubble_entropy(&speeds, 2);
            if (actual_entropy - expected_entropy).abs() <= 0.05 {
                break;
            }
            let ratio = (expected_entropy / actual_entropy.max(1e-4)).clamp(0.5, 2.0);
            noise_scale *= ratio;
        }

        Ok(x.into_iter().zip(y).collect())
    }
}
