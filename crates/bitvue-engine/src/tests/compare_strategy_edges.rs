//! Comparison strategies: tier boundaries, size checks, known values and metamorphic
//! properties (#573).

use crate::compare_strategy::*;
use proptest::prelude::*;

/// Goes through the `Default` impls (unit structs, so clippy rejects `T::default()`).
fn dflt<T: Default>() -> T {
    T::default()
}

fn result(t: ComparisonType, score: f64) -> ComparisonResult {
    ComparisonResult::new(t, score)
}

/// Largest f64 below `x`.
fn below(x: f64) -> f64 {
    f64::from_bits(x.to_bits() - 1)
}

#[test]
fn quality_tier_boundaries_are_inclusive() {
    let table = [
        (ComparisonType::PSNR, [40.0, 30.0, 20.0]),
        (ComparisonType::SSIM, [0.95, 0.85, 0.70]),
        (ComparisonType::VMAF, [90.0, 75.0, 60.0]),
    ];
    for (t, [excellent, good, fair]) in table {
        let tier = |s| result(t, s).quality_tier();
        assert_eq!(tier(f64::INFINITY), "Excellent", "{t}");
        assert_eq!(tier(excellent), "Excellent", "{t}");
        assert_eq!(tier(below(excellent)), "Good", "{t}");
        assert_eq!(tier(good), "Good", "{t}");
        assert_eq!(tier(below(good)), "Fair", "{t}");
        assert_eq!(tier(fair), "Fair", "{t}");
        assert_eq!(tier(below(fair)), "Poor", "{t}");
        assert_eq!(tier(f64::NEG_INFINITY), "Poor", "{t}");
        // NaN compares false everywhere and lands in the lowest tier.
        assert_eq!(tier(f64::NAN), "Poor", "{t}");
    }
    for t in [
        ComparisonType::MSE,
        ComparisonType::MAE,
        ComparisonType::Bitwise,
        ComparisonType::Custom,
    ] {
        assert_eq!(result(t, 0.0).quality_tier(), "Unknown", "{t}");
    }
}

#[test]
fn is_excellent_and_is_good_boundaries() {
    // (type, excellent edge, good edge, higher is better)
    let table = [
        (ComparisonType::PSNR, 40.0, 30.0, true),
        (ComparisonType::SSIM, 0.95, 0.85, true),
        (ComparisonType::VMAF, 90.0, 75.0, true),
        (ComparisonType::Bitwise, 99.0, 95.0, true),
        (ComparisonType::MSE, 5.0, 20.0, false),
        (ComparisonType::MAE, 2.0, 10.0, false),
    ];
    for (t, ex, good, higher) in table {
        let step = |x: f64| {
            if higher {
                below(x)
            } else {
                f64::from_bits(x.to_bits() + 1)
            }
        };
        assert!(result(t, ex).is_excellent(), "{t} at {ex}");
        assert!(!result(t, step(ex)).is_excellent(), "{t} past {ex}");
        assert!(result(t, good).is_good(), "{t} at {good}");
        assert!(!result(t, step(good)).is_good(), "{t} past {good}");
        // Excellent implies good.
        assert!(result(t, ex).is_good(), "{t}");
    }
    assert!(!result(ComparisonType::Custom, 1e9).is_excellent());
    assert!(!result(ComparisonType::Custom, 1e9).is_good());
}

#[test]
fn display_of_types_and_errors() {
    let names: Vec<String> = [
        ComparisonType::PSNR,
        ComparisonType::SSIM,
        ComparisonType::VMAF,
        ComparisonType::Bitwise,
        ComparisonType::MSE,
        ComparisonType::MAE,
        ComparisonType::Custom,
    ]
    .iter()
    .map(|t| t.to_string())
    .collect();
    assert_eq!(
        names,
        ["PSNR", "SSIM", "VMAF", "Bitwise", "MSE", "MAE", "Custom"]
    );

    let errors = [
        (
            ComparisonError::SizeMismatch {
                expected: 4,
                got: 3,
            },
            "Size mismatch: expected 4, got 3",
        ),
        (
            ComparisonError::InvalidData {
                message: "x".into(),
            },
            "Invalid data: x",
        ),
        (
            ComparisonError::UnsupportedType {
                comparison_type: ComparisonType::VMAF,
            },
            "Unsupported comparison type: VMAF",
        ),
        (
            ComparisonError::CalculationError {
                message: "y".into(),
            },
            "Calculation error: y",
        ),
    ];
    for (e, want) in errors {
        assert_eq!(e.to_string(), want);
        let _: &dyn std::error::Error = &e;
    }
}

#[test]
fn every_strategy_rejects_a_wrong_reference_or_distorted_size() {
    for t in ComparisonStrategyFactory::supported_types() {
        let s = ComparisonStrategyFactory::create(t).unwrap();
        for (r, d, got) in [(3usize, 4usize, 3usize), (5, 4, 5), (4, 3, 3), (4, 5, 5)] {
            let err = s
                .compare_frames(&vec![1; r], &vec![1; d], 2, 2)
                .unwrap_err();
            match err {
                ComparisonError::SizeMismatch { expected, got: g } => {
                    assert_eq!((expected, g), (4, got), "{t} r={r} d={d}");
                }
                other => panic!("{t}: {other}"),
            }
        }
    }
}

#[test]
fn known_values_for_a_uniform_error_of_one() {
    let r = vec![10u8; 16];
    let d = vec![11u8; 16];
    let psnr = PsnrComparisonStrategy::new()
        .compare_frames(&r, &d, 4, 4)
        .unwrap();
    assert!((psnr.score - 10.0 * (255.0f64 * 255.0).log10()).abs() < 1e-9);
    assert_eq!(psnr.metadata.pixel_count, 16);
    assert_eq!((psnr.metadata.width, psnr.metadata.height), (4, 4));
    assert_eq!(psnr.metadata.min_value, Some(10));
    assert_eq!(psnr.metadata.max_value, Some(10));
    assert_eq!(psnr.metadata.mean_value, Some(10.0));
    let mse = MseComparisonStrategy::new()
        .compare_frames(&r, &d, 4, 4)
        .unwrap();
    assert_eq!(mse.score, 1.0);
    let mae = MaeComparisonStrategy::new()
        .compare_frames(&r, &d, 4, 4)
        .unwrap();
    assert_eq!(mae.score, 1.0);
    // 10 ^ 11 = 0b0001: one differing bit per 8-bit pixel.
    let bw = BitwiseComparisonStrategy::new()
        .compare_frames(&r, &d, 4, 4)
        .unwrap();
    assert_eq!(bw.score, 87.5);
    // With a threshold of 1 an xor of 1 is ignored.
    let bw = BitwiseComparisonStrategy::with_threshold(1)
        .compare_frames(&r, &d, 4, 4)
        .unwrap();
    assert_eq!(bw.score, 100.0);
}

#[test]
fn identical_frames() {
    let f: Vec<u8> = (0..30).map(|i| (i * 7) as u8).collect();
    let psnr = dflt::<PsnrComparisonStrategy>()
        .compare_frames(&f, &f, 6, 5)
        .unwrap();
    assert_eq!(psnr.score, f64::INFINITY);
    assert_eq!(psnr.quality_tier(), "Excellent");
    let ssim = dflt::<SsimComparisonStrategy>()
        .compare_frames(&f, &f, 6, 5)
        .unwrap();
    assert!((ssim.score - 1.0).abs() < 1e-12);
    assert_eq!(
        dflt::<MseComparisonStrategy>()
            .compare_frames(&f, &f, 6, 5)
            .unwrap()
            .score,
        0.0
    );
    assert_eq!(
        dflt::<MaeComparisonStrategy>()
            .compare_frames(&f, &f, 6, 5)
            .unwrap()
            .score,
        0.0
    );
    assert_eq!(
        dflt::<BitwiseComparisonStrategy>()
            .compare_frames(&f, &f, 6, 5)
            .unwrap()
            .score,
        100.0
    );
}

fn all_strategies() -> Vec<Box<dyn ComparisonStrategy>> {
    ComparisonStrategyFactory::supported_types()
        .into_iter()
        .map(|t| ComparisonStrategyFactory::create(t).unwrap())
        .collect()
}

#[test]
fn every_strategy_rejects_an_empty_frame() {
    // #876: PSNR panicked and SSIM/MSE/MAE gave NaN for zero pixels; there is no score to give.
    for s in all_strategies() {
        for (w, h) in [(0, 0), (0, 7), (7, 0)] {
            let r = s.compare_frames(&[], &[], w, h);
            assert!(
                matches!(r, Err(ComparisonError::InvalidData { .. })),
                "{} {w}x{h}: {r:?}",
                s.name()
            );
        }
    }
}

#[test]
fn every_strategy_rejects_an_overflowing_frame_size() {
    for s in all_strategies() {
        let r = s.compare_frames(&[], &[], usize::MAX, 2);
        assert!(
            matches!(r, Err(ComparisonError::InvalidData { .. })),
            "{}: {r:?}",
            s.name()
        );
    }
}

#[test]
fn ssim_window_tiles_partial_edges() {
    // 10x3 frame: windows 8x3 and 2x3. Only the right 2x3 window differs.
    let r = vec![100u8; 30];
    let mut d = r.clone();
    for y in 0..3 {
        d[y * 10 + 8] = 0;
        d[y * 10 + 9] = 0;
    }
    let s = SsimComparisonStrategy::new()
        .compare_frames(&r, &d, 10, 3)
        .unwrap();
    // Left window is 1.0; the result is the mean of two windows, so strictly between.
    assert!(s.score < 1.0 && s.score > 0.0, "{}", s.score);
    let right_only = SsimComparisonStrategy::new()
        .compare_frames(&[100; 6], &[0; 6], 2, 3)
        .unwrap();
    assert!((s.score - (1.0 + right_only.score) / 2.0).abs() < 1e-12);
}

#[test]
fn factory_names_thresholds_and_units() {
    let table = [
        (ComparisonType::PSNR, "PSNR", (40.0, 30.0, 20.0), "dB"),
        (ComparisonType::SSIM, "SSIM", (0.95, 0.85, 0.70), ""),
        (ComparisonType::MSE, "MSE", (0.0, 50.0, 200.0), ""),
        (ComparisonType::MAE, "MAE", (0.0, 5.0, 15.0), ""),
        (ComparisonType::Bitwise, "Bitwise", (99.0, 95.0, 90.0), "%"),
    ];
    for (t, name, (e, g, f), unit) in table {
        let s = ComparisonStrategyFactory::create(t).unwrap();
        assert_eq!(s.comparison_type(), t);
        assert_eq!(s.name(), name);
        assert_eq!(
            (
                s.excellent_threshold(),
                s.good_threshold(),
                s.fair_threshold()
            ),
            (e, g, f)
        );
        assert_eq!(s.score_unit(), unit);
        assert!(ComparisonStrategyFactory::is_supported(t));
    }
    for t in [ComparisonType::VMAF, ComparisonType::Custom] {
        assert!(!ComparisonStrategyFactory::is_supported(t));
        assert!(matches!(
            ComparisonStrategyFactory::create(t),
            Err(ComparisonError::UnsupportedType { comparison_type }) if comparison_type == t
        ));
    }
    assert_eq!(ComparisonStrategyFactory::supported_types().len(), 5);
}

#[test]
fn frame_pairs_stop_at_the_first_error() {
    let s = MseComparisonStrategy::new();
    let good = [1u8, 2, 3, 4];
    let bad = [1u8, 2, 3];
    let ok = s
        .compare_frame_pairs(&[(&good, &good), (&good, &[0, 0, 0, 0])], 2, 2)
        .unwrap();
    assert_eq!(
        ok.iter().map(|r| r.score).collect::<Vec<_>>(),
        vec![0.0, 7.5]
    );
    assert!(matches!(
        s.compare_frame_pairs(&[(&good, &good), (&bad, &good)], 2, 2),
        Err(ComparisonError::SizeMismatch { got: 3, .. })
    ));
    assert!(s.compare_frame_pairs(&[], 2, 2).unwrap().is_empty());
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 128, failure_persistence: None, ..ProptestConfig::default() })]

    /// Metamorphic and differential checks over random frames:
    /// MSE/MAE/PSNR/bitwise are symmetric; PSNR = 10 log10(255^2 / MSE); MAE <= sqrt(MSE);
    /// SSIM of a frame with itself is 1; bitwise score is within [0, 100].
    #[test]
    fn prop_strategy_relations(
        (w, h, r, d) in (1usize..12, 1usize..12).prop_flat_map(|(w, h)| (
            Just(w), Just(h),
            proptest::collection::vec(any::<u8>(), w * h),
            proptest::collection::vec(any::<u8>(), w * h),
        ))
    ) {
        let mse = MseComparisonStrategy::new();
        let mae = MaeComparisonStrategy::new();
        let psnr = PsnrComparisonStrategy::new();
        let bw = BitwiseComparisonStrategy::new();
        let ssim = SsimComparisonStrategy::new();
        for s in all_strategies() {
            prop_assert!(!s.compare_frames(&r, &d, w, h).unwrap().score.is_nan(), "{}", s.name());
        }
        let m = mse.compare_frames(&r, &d, w, h).unwrap().score;
        prop_assert_eq!(m, mse.compare_frames(&d, &r, w, h).unwrap().score);
        let a = mae.compare_frames(&r, &d, w, h).unwrap().score;
        prop_assert_eq!(a, mae.compare_frames(&d, &r, w, h).unwrap().score);
        prop_assert!(a <= m.sqrt() + 1e-9);
        let p = psnr.compare_frames(&r, &d, w, h).unwrap().score;
        if m == 0.0 {
            prop_assert_eq!(p, f64::INFINITY);
        } else {
            prop_assert!((p - 10.0 * (65025.0 / m).log10()).abs() < 1e-9);
        }
        let b = bw.compare_frames(&r, &d, w, h).unwrap().score;
        prop_assert_eq!(b, bw.compare_frames(&d, &r, w, h).unwrap().score);
        prop_assert!((0.0..=100.0).contains(&b));
        prop_assert_eq!(b == 100.0, r == d);
        let s = ssim.compare_frames(&r, &r, w, h).unwrap().score;
        prop_assert!((s - 1.0).abs() < 1e-9);
    }
}
