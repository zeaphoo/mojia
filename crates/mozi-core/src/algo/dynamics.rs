//! Dynamics: scoring formulas for dynamic frequency adjustment.
//!
//! Mirrors librime's rime::algo::formula_d and rime::algo::formula_p.
//!
//! These model how user typing history (frequency and recency) dynamically
//! adjusts candidate ranking.

/// Compute time-decayed frequency delta.
///
/// Returns: d + da * exp((ta - t) / 200)
///
/// - `d`: current base frequency
/// - `t`: current time (tick)
/// - `da`: delta amplitude
/// - `ta`: delta time (tick)
pub fn formula_d(d: f64, t: f64, da: f64, ta: f64) -> f64 {
    d + da * ((ta - t) / 200.0).exp()
}

/// Compute probability-like score with saturation curve.
///
/// Combines:
/// - A saturation curve: m = s - (s - u) * pow(1 - exp(-t/10000), 10)
/// - A linear ramp for d < 20: m + (0.5 - m) * (d / kM)
/// - An exponential ramp for d >= 20: m + (1 - m) * (pow(4, d/kM) - 1) / 3
///
/// where kM = 1 / (1 - exp(-0.005))
///
/// Parameters:
/// - `s`: saturated score
/// - `u`: initial score
/// - `t`: elapsed time
/// - `d`: commit count (frequency)
pub fn formula_p(s: f64, u: f64, t: f64, d: f64) -> f64 {
    // kM = 1 / (1 - exp(-0.005))
    const KM: f64 = 200.50062578094217;

    // Saturation curve: m = u + (s - u) * pow(1 - exp(-t/10000), 10)
    // When t=0, m=u; as t→∞, m→s
    let m = u + (s - u) * (1.0 - (-t / 10000.0).exp()).powi(10);

    if d < 20.0 {
        m + (0.5 - m) * (d / KM)
    } else {
        m + (1.0 - m) * ((4.0_f64).powf(d / KM) - 1.0) / 3.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_formula_d_no_decay() {
        let result = formula_d(1.0, 100.0, 0.0, 100.0);
        assert!((result - 1.0).abs() < 0.001);
    }

    #[test]
    fn test_formula_d_with_decay() {
        let result = formula_d(1.0, 200.0, 0.5, 100.0);
        assert!(result > 1.0);
    }

    #[test]
    fn test_formula_p_initial() {
        let result = formula_p(1.0, 0.0, 0.0, 0.0);
        assert!((result - 0.0).abs() < 0.1);
    }
}
