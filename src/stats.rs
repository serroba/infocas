//! Descriptive fits for integer counts. The gap screen is a heuristic, not a
//! calibrated hypothesis test. Both parameters and the tail use the same data.

use serde::Serialize;
use std::f64::consts::SQRT_2;

const MIN_SAMPLE: usize = 30;

#[derive(Serialize, Default)]
pub struct Distribution {
    pub n: usize,
    pub min: usize,
    pub median: f64,
    pub mean: f64,
    pub p90: usize,
    pub max: usize,
    pub positive_n: usize,
    pub lognormal: Option<Lognormal>,
    pub power_law_tail: Option<PowerLaw>,
}

#[derive(Serialize)]
pub struct Lognormal {
    pub mu: f64,
    pub sigma: f64,
    pub ks: f64,
    pub plausible: bool,
}

#[derive(Serialize)]
pub struct PowerLaw {
    pub xmin: usize,
    pub n: usize,
    /// Density exponent. The Pareto survival exponent is alpha - 1.
    pub alpha: f64,
    pub ks: f64,
    pub plausible: bool,
}

impl Distribution {
    pub fn fit_label(&self) -> String {
        let Some(lognormal) = &self.lognormal else {
            return if self.positive_n < MIN_SAMPLE {
                format!("insufficient data (<{MIN_SAMPLE} positive)")
            } else {
                "too few distinct values".into()
            };
        };
        let mut fits = vec![];
        if lognormal.plausible {
            fits.push(format!("lognormal (KS {:.3})", lognormal.ks));
        }
        if let Some(tail) = &self.power_law_tail
            && tail.plausible
        {
            fits.push(format!(
                "power-law tail (α {:.2}, x ≥ {}, n {}, KS {:.3})",
                tail.alpha, tail.xmin, tail.n, tail.ks
            ));
        }
        if !fits.is_empty() {
            format!("plausible {}", fits.join(" and "))
        } else if self.power_law_tail.is_none() {
            "poor lognormal fit, insufficient tail".into()
        } else {
            "neither model fits closely".into()
        }
    }
}

/// Summary statistics include zeros. Distribution fits use positive counts.
pub fn describe(values: impl IntoIterator<Item = usize>) -> Distribution {
    let mut data: Vec<_> = values.into_iter().collect();
    let n = data.len();
    if n == 0 {
        return Distribution::default();
    }
    data.sort_unstable();
    let positive = &data[data.partition_point(|&x| x == 0)..];
    Distribution {
        n,
        min: data[0],
        median: (data[(n - 1) / 2] as f64 + data[n / 2] as f64) / 2.0,
        mean: data.iter().map(|&x| x as f64).sum::<f64>() / n as f64,
        p90: data[n - 1 - n / 10],
        max: data[n - 1],
        positive_n: positive.len(),
        lognormal: lognormal(positive),
        power_law_tail: power_law(positive),
    }
}

fn enough_data(data: &[usize]) -> bool {
    data.len() >= MIN_SAMPLE && data.chunk_by(|a, b| a == b).nth(4).is_some()
}

// Compare the empirical staircase and the rounded model at both sides of
// every occupied bin, including the ends of any gaps between observations.
fn ks_gap(data: &[usize], cdf: impl Fn(f64) -> f64) -> f64 {
    let mut gap: f64 = 0.0;
    let mut count = 0;
    for group in data.chunk_by(|a, b| a == b) {
        let x = group[0] as f64;
        gap = gap.max((count as f64 / data.len() as f64 - cdf(x - 0.5)).abs());
        count += group.len();
        gap = gap.max((count as f64 / data.len() as f64 - cdf(x + 0.5)).abs());
    }
    gap
}

fn plausible(ks: f64, n: usize) -> bool {
    ks <= 0.10_f64.min(1.36 / (n as f64).sqrt())
}

fn lognormal(data: &[usize]) -> Option<Lognormal> {
    if !enough_data(data) {
        return None;
    }
    let n = data.len() as f64;
    let logs = data.iter().map(|&x| (x as f64).ln());
    let mu = logs.clone().sum::<f64>() / n;
    let sigma = (logs.map(|x| (x - mu).powi(2)).sum::<f64>() / n).sqrt();
    if sigma == 0.0 {
        return None;
    }
    // Condition on values rounding to a positive integer.
    let survival = |x: f64| 0.5 * libm::erfc((x.ln() - mu) / (sigma * SQRT_2));
    let positive_mass = survival(0.5);
    let ks = ks_gap(data, |x| 1.0 - survival(x) / positive_mass);
    Some(Lognormal {
        mu,
        sigma,
        ks,
        plausible: plausible(ks, data.len()),
    })
}

fn power_law(data: &[usize]) -> Option<PowerLaw> {
    let n = data.len();
    if n < MIN_SAMPLE {
        return None;
    }
    // Lower the upper-quartile cutoff for short samples, keeping ties
    // together. Avoid fitting at 1 where the continuous approximation is poor.
    let rank = (n - 1 - n / 4).min(n - MIN_SAMPLE);
    let xmin = data[rank].max(2);
    let tail = &data[data.partition_point(|&x| x < xmin)..];
    if !enough_data(tail) || data[n - 1] as f64 / (xmin as f64) < 4.0 {
        return None;
    }
    let lower = xmin as f64 - 0.5;
    let denominator: f64 = tail.iter().map(|&x| (x as f64 / lower).ln()).sum();
    let alpha = 1.0 + tail.len() as f64 / denominator;
    let ks = ks_gap(tail, |x| 1.0 - (x / lower).powf(1.0 - alpha));
    Some(PowerLaw {
        xmin,
        n: tail.len(),
        alpha,
        ks,
        plausible: plausible(ks, tail.len()),
    })
}

/// Least-squares slope (with intercept) and Pearson correlation.
pub fn regression(pairs: &[(f64, f64)]) -> Option<(f64, f64)> {
    if pairs.len() < 2 {
        return None;
    }
    let n = pairs.len() as f64;
    // Work with offsets so repeated non-integer constants have zero variance.
    let (x0, y0) = pairs[0];
    let shifted = pairs.iter().map(|&(x, y)| (x - x0, y - y0));
    let mx = shifted.clone().map(|p| p.0).sum::<f64>() / n;
    let my = shifted.clone().map(|p| p.1).sum::<f64>() / n;
    let (mut xx, mut yy, mut xy) = (0.0, 0.0, 0.0);
    for (x, y) in shifted {
        xx += (x - mx).powi(2);
        yy += (y - my).powi(2);
        xy += (x - mx) * (y - my);
    }
    let slope = xy / xx;
    let r = xy / (xx.sqrt() * yy.sqrt());
    (slope.is_finite() && r.is_finite()).then_some((slope, r.clamp(-1.0, 1.0)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summaries_keep_zeros_and_use_nearest_rank() {
        let d = describe((0..10).rev());
        assert_eq!((d.n, d.positive_n, d.min, d.p90, d.max), (10, 9, 0, 8, 9));
        assert_eq!((d.mean, d.median), (4.5, 4.5));
        assert_eq!(describe([4, 2, 6]).median, 4.0);
        assert!(d.fit_label().contains("insufficient"));
    }

    #[test]
    fn empty_constant_and_narrow_samples_do_not_imply_scaling() {
        for d in [describe([]), describe([0; 100]), describe([2; 100])] {
            assert!(d.lognormal.is_none() && d.power_law_tail.is_none());
        }
        assert!(describe(200..400).power_law_tail.is_none());
        let bimodal = describe((200..300).chain(500..600));
        assert!(bimodal.fit_label().contains("poor"));
    }

    #[test]
    fn rounded_lognormal_sample_fits() {
        // Symmetric, approximately Gaussian log-counts binned in 0.2 steps.
        let d = describe((-20..=20).flat_map(|i| {
            let z = i as f64 / 5.0;
            let count = (30.0 * (-z * z / 2.0).exp()).round() as usize;
            std::iter::repeat_n((6.0 + z).exp().round() as usize, count)
        }));
        assert!(d.lognormal.unwrap().plausible);
    }

    #[test]
    fn pareto_quantiles_recover_density_exponent() {
        let d = describe((0..1000).map(|i| {
            let survival = (i as f64 + 0.5) / 1000.0;
            (10.0 / survival.sqrt()).round() as usize
        }));
        assert!(d.fit_label().contains("α"));
        let tail = d.power_law_tail.unwrap();
        assert!((tail.alpha - 3.0).abs() < 0.05);
        assert!(tail.n >= 250);
    }

    #[test]
    fn regression_handles_intercept_and_undefined_correlation() {
        let (slope, r) = regression(&[(1., 3.), (2., 1.), (3., -1.)]).unwrap();
        assert!((slope + 2.).abs() < 1e-12 && (r + 1.).abs() < 1e-12);
        assert_eq!(regression(&[(0., 0.1), (1., 0.1), (2., 0.1)]), None);
        assert_eq!(regression(&[(0., 1.), (1., 1.)]), None);
        assert_eq!(regression(&[(0., 1.), (0., 2.)]), None);
        assert_eq!(regression(&[]), None);
    }
}
