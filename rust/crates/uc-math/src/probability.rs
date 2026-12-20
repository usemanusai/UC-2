//! Probability primitives shared by the entropy, TDA and verification engines.
//!
//! The Python modules used NumPy for every reduction; these implementations are
//! written out explicitly so the exact smoothing and normalisation rules stay
//! identical without pulling a linear-algebra stack into hot paths.

use rand::Rng;

/// Epsilon added by the Python KL implementation before normalisation.
pub const KL_EPSILON: f64 = 1e-12;

/// Shannon entropy in bits over the strictly positive entries.
pub fn shannon_entropy(probabilities: &[f64], base: f64) -> f64 {
    probabilities
        .iter()
        .copied()
        .filter(|p| *p > 0.0)
        .fold(0.0, |acc, p| acc - p * (p.ln() / base.ln()))
}

/// Tsallis entropy `S_q = (1 − Σ p_i^q) / (q − 1)`.
///
/// At `q → 1` the expression falls back to Shannon entropy in natural units,
/// matching the Python limit handling.
pub fn tsallis_entropy(probabilities: &[f64], q: f64) -> f64 {
    let positive: Vec<f64> = probabilities.iter().copied().filter(|p| *p > 0.0).collect();
    if positive.is_empty() {
        return 0.0;
    }
    if (q - 1.0).abs() < 1e-9 {
        return positive.iter().fold(0.0, |acc, p| acc - p * p.ln());
    }
    let sum: f64 = positive.iter().map(|p| p.powf(q)).sum();
    (1.0 - sum) / (q - 1.0)
}

/// Rényi entropy `H_α = log2(Σ p_i^α) / (1 − α)`.
pub fn renyi_entropy(probabilities: &[f64], alpha: f64) -> f64 {
    let positive: Vec<f64> = probabilities.iter().copied().filter(|p| *p > 0.0).collect();
    if positive.is_empty() {
        return 0.0;
    }
    if (alpha - 1.0).abs() < 1e-9 {
        return positive.iter().fold(0.0, |acc, p| acc - p * p.log2());
    }
    let sum: f64 = positive.iter().map(|p| p.powf(alpha)).sum();
    sum.log2() / (1.0 - alpha)
}

/// Kullback-Leibler divergence `Σ p_i log2(p_i / q_i)` after smoothing.
///
/// Both vectors receive [`KL_EPSILON`], are normalised, and only entries where
/// both are positive contribute — the exact Python mask.
pub fn kl_divergence(p: &[f64], q: &[f64]) -> f64 {
    let len = p.len().min(q.len());
    if len == 0 {
        return 0.0;
    }
    let mut left: Vec<f64> = p[..len].iter().map(|v| v + KL_EPSILON).collect();
    let mut right: Vec<f64> = q[..len].iter().map(|v| v + KL_EPSILON).collect();

    let left_sum: f64 = left.iter().sum();
    let right_sum: f64 = right.iter().sum();
    if left_sum <= 0.0 || right_sum <= 0.0 {
        return 0.0;
    }
    for value in &mut left {
        *value /= left_sum;
    }
    for value in &mut right {
        *value /= right_sum;
    }
    let mut total = 0.0;
    let mut any = false;
    for (a, b) in left.iter().zip(right.iter()) {
        if *a > 0.0 && *b > 0.0 {
            any = true;
            total += *a * (*a / *b).log2();
        }
    }
    if any {
        total
    } else {
        0.0
    }
}

/// Jensen-Shannon divergence via the mixture distribution.
pub fn js_divergence(p: &[f64], q: &[f64]) -> f64 {
    let len = p.len().min(q.len());
    if len == 0 {
        return 0.0;
    }
    let p_sum: f64 = p[..len].iter().sum();
    let q_sum: f64 = q[..len].iter().sum();
    let left: Vec<f64> = if p_sum > 0.0 {
        p[..len].iter().map(|v| v / p_sum).collect()
    } else {
        p[..len].to_vec()
    };
    let right: Vec<f64> = if q_sum > 0.0 {
        q[..len].iter().map(|v| v / q_sum).collect()
    } else {
        q[..len].to_vec()
    };
    let mixture: Vec<f64> = left
        .iter()
        .zip(right.iter())
        .map(|(a, b)| 0.5 * (a + b))
        .collect();
    0.5 * kl_divergence(&left, &mixture) + 0.5 * kl_divergence(&right, &mixture)
}

/// Draw a symmetric Dirichlet sample (`alpha = 1` in every dimension).
///
/// For unit shape parameters the Gamma variates reduce to `Exp(1)`, sampled by
/// inverse transform, so the routine is allocation-light and deterministic for
/// a seeded generator.
pub fn dirichlet_sample(rng: &mut impl Rng, dimensions: usize) -> Vec<f64> {
    let count = dimensions.max(1);
    let mut gammas: Vec<f64> = Vec::with_capacity(count);
    let mut total = 0.0;
    for _ in 0..count {
        let uniform = rng.random::<f64>().max(f64::MIN_POSITIVE);
        let gamma = -uniform.ln();
        total += gamma;
        gammas.push(gamma);
    }
    if total <= 0.0 || total.is_nan() {
        return vec![1.0 / count as f64; count];
    }
    gammas.iter().map(|g| g / total).collect()
}

/// Normalise a vector in place; leaves a zero vector untouched.
pub fn normalise(values: &mut [f64]) {
    let sum: f64 = values.iter().sum();
    if sum > 0.0 && sum.is_finite() {
        for value in values {
            *value /= sum;
        }
    }
}

/// Population mean.
pub fn mean(values: &[f64]) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    values.iter().sum::<f64>() / values.len() as f64
}

/// Population variance.
pub fn variance(values: &[f64]) -> f64 {
    if values.len() < 2 {
        return 0.0;
    }
    let mu = mean(values);
    values.iter().map(|v| (*v - mu) * (*v - mu)).sum::<f64>() / values.len() as f64
}

/// Sample standard deviation.
pub fn std_dev(values: &[f64]) -> f64 {
    if values.len() < 2 {
        return 0.0;
    }
    let mu = mean(values);
    let sum: f64 = values.iter().map(|v| (*v - mu) * (*v - mu)).sum();
    (sum / (values.len() as f64 - 1.0)).sqrt()
}
