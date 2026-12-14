//! Black-box contract tests for `sage-resource-monitor` CPU sign normalization (S-53).
//!
//! Contracts locked in:
//! 1. `normalize_cpu_percent` never emits `-0.0` (negative zero), near-zero negative floats,
//!    or non-finite values; positive values `>= 0.005` pass through unchanged.

use sage_resource_monitor::normalize_cpu_percent;

#[test]
fn cpu_percent_normalization_never_emits_negative_zero() {
    for input in [-0.0_f64, 0.0, -0.0049, 0.0049, f64::NAN, f64::NEG_INFINITY] {
        let out = normalize_cpu_percent(input);
        assert!(
            !out.is_sign_negative() && out.to_bits() == 0.0_f64.to_bits(),
            "input={input:?} produced {out:?} (bits={:#x})",
            out.to_bits()
        );
    }
    assert_eq!(normalize_cpu_percent(12.5), 12.5);
    assert_eq!(normalize_cpu_percent(0.01), 0.01);
}
