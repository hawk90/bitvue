//! Public-API contract of PSNR / SSIM / BD-rate: known answers, error paths, metamorphic
//! relations (symmetry, offset and scale invariance, anchor/test swap) and differential checks
//! against small independent reference implementations written here.

use bitvue_metrics::bd_rate::{calculate_bd_rate, RdCurve, RdPoint};
use bitvue_metrics::{
    batch_psnr_parallel, batch_psnr_yuv_parallel, batch_ssim_parallel, batch_ssim_yuv_parallel,
    psnr, psnr_u16, psnr_yuv, psnr_yuv16, ssim, ssim_u16, ssim_yuv, ssim_yuv16, YuvFrame,
    YuvFrame16,
};
use proptest::prelude::*;

const MAX_DIMENSION: usize = 15360;

// ---------------------------------------------------------------------------------------------
// Independent references
// ---------------------------------------------------------------------------------------------

fn ref_psnr(r: &[u16], d: &[u16], max: f64) -> f64 {
    let sse: u64 = r
        .iter()
        .zip(d)
        .map(|(&a, &b)| (a as i64 - b as i64).pow(2) as u64)
        .sum();
    if sse == 0 {
        return f64::INFINITY;
    }
    10.0 * (max * max / (sse as f64 / r.len() as f64)).log10()
}

/// Mean over non-overlapping 8x8 blocks (edge blocks clipped) of the single-window SSIM, all in
/// f64 straight from the definition.
fn ref_ssim(r: &[u16], d: &[u16], w: usize, h: usize, l: f64) -> f64 {
    let (c1, c2) = ((0.01 * l).powi(2), (0.03 * l).powi(2));
    let mut blocks = Vec::new();
    for by in (0..h).step_by(8) {
        for bx in (0..w).step_by(8) {
            let idx: Vec<usize> = (by..(by + 8).min(h))
                .flat_map(|y| (bx..(bx + 8).min(w)).map(move |x| y * w + x))
                .collect();
            let n = idx.len() as f64;
            let mx = idx.iter().map(|&i| r[i] as f64).sum::<f64>() / n;
            let my = idx.iter().map(|&i| d[i] as f64).sum::<f64>() / n;
            let vx = idx.iter().map(|&i| (r[i] as f64 - mx).powi(2)).sum::<f64>() / n;
            let vy = idx.iter().map(|&i| (d[i] as f64 - my).powi(2)).sum::<f64>() / n;
            let cov = idx
                .iter()
                .map(|&i| (r[i] as f64 - mx) * (d[i] as f64 - my))
                .sum::<f64>()
                / n;
            blocks.push(
                ((2.0 * mx * my + c1) * (2.0 * cov + c2))
                    / ((mx * mx + my * my + c1) * (vx + vy + c2)),
            );
        }
    }
    blocks.iter().sum::<f64>() / blocks.len() as f64
}

/// SSIM of two constant images `a` and `b`: variances and covariance vanish.
fn constant_ssim(a: f64, b: f64, l: f64) -> f64 {
    let c1 = (0.01 * l).powi(2);
    (2.0 * a * b + c1) / (a * a + b * b + c1)
}

fn widen(v: &[u8]) -> Vec<u16> {
    v.iter().map(|&x| x as u16).collect()
}

fn close(a: f64, b: f64, tol: f64) -> bool {
    a == b || (a - b).abs() <= tol
}

/// `(width, height, reference, distorted)` with 1..=40 on each side.
fn plane_pair() -> impl Strategy<Value = (usize, usize, Vec<u8>, Vec<u8>)> {
    (1usize..=40, 1usize..=40).prop_flat_map(|(w, h)| {
        (
            Just(w),
            Just(h),
            prop::collection::vec(any::<u8>(), w * h),
            prop::collection::vec(any::<u8>(), w * h),
        )
    })
}

// ---------------------------------------------------------------------------------------------
// PSNR
// ---------------------------------------------------------------------------------------------

proptest! {
    /// Differential: the dispatched SIMD PSNR equals the exact-integer reference (1e-12 dB only
    /// absorbs `log10`; both divide the same exact integer SSE).
    #[test]
    fn psnr_matches_reference((w, h, r, d) in plane_pair()) {
        let got = psnr(&r, &d, w, h).unwrap();
        let want = ref_psnr(&widen(&r), &widen(&d), 255.0);
        prop_assert!(close(got, want, 1e-12), "{}x{}: {} vs {}", w, h, got, want);
    }

    /// Metamorphic: swapping reference and distorted leaves PSNR unchanged (squared error).
    #[test]
    fn psnr_is_symmetric((w, h, r, d) in plane_pair()) {
        prop_assert_eq!(psnr(&r, &d, w, h).unwrap(), psnr(&d, &r, w, h).unwrap());
    }

    /// Metamorphic: adding the same constant to both planes (without clipping) keeps every
    /// difference, so PSNR is bit-identical.
    #[test]
    fn psnr_ignores_a_common_offset(
        (w, h, r, d) in plane_pair(),
        k in 0u8..=55,
    ) {
        let squash = |v: &[u8]| -> Vec<u8> { v.iter().map(|&x| x % 201).collect() };
        let (r, d) = (squash(&r), squash(&d));
        let (rk, dk): (Vec<u8>, Vec<u8>) =
            (r.iter().map(|&x| x + k).collect(), d.iter().map(|&x| x + k).collect());
        prop_assert_eq!(psnr(&r, &d, w, h).unwrap(), psnr(&rk, &dk, w, h).unwrap());
    }

    /// 8-bit PSNR and the u16 path at bit_depth 8 are the same function.
    #[test]
    fn psnr_u16_at_8_bits_equals_psnr((w, h, r, d) in plane_pair()) {
        let a = psnr(&r, &d, w, h).unwrap();
        let b = psnr_u16(&widen(&r), &widen(&d), w, h, 8).unwrap();
        prop_assert!(close(a, b, 1e-12), "{} vs {}", a, b);
    }
}

#[test]
fn psnr_known_answers() {
    // 1x1, off by 2: MSE 4.
    let want = 10.0 * (65025.0f64 / 4.0).log10();
    assert!((psnr(&[128], &[130], 1, 1).unwrap() - want).abs() < 1e-12);
    // All-zero vs all-max: MSE = 255^2, PSNR exactly 0 dB (odd size, below the lane limit).
    assert_eq!(psnr(&[0; 33 * 7], &[255; 33 * 7], 33, 7).unwrap(), 0.0);
    // Identical all-zero and all-max planes are +inf, never NaN.
    for v in [0u8, 255] {
        let p = psnr(&[v; 17 * 5], &[v; 17 * 5], 17, 5).unwrap();
        assert!(p.is_infinite() && p > 0.0, "{v}: {p}");
    }
}

#[test]
fn psnr_rejects_bad_dimensions_and_lengths() {
    // Error injection on every validation branch; the buffers are never touched.
    assert!(psnr(&[], &[], MAX_DIMENSION + 1, 0).is_err());
    assert!(psnr(&[], &[], 0, MAX_DIMENSION + 1).is_err());
    let p = vec![0u8; 12];
    assert!(psnr(&p[..11], &p, 4, 3).is_err(), "short reference");
    assert!(psnr(&p, &p[..11], 4, 3).is_err(), "short distorted");
    assert!(psnr(&p, &p, 4, 4).is_err(), "both shorter than w*h");
    let msg = psnr(&p, &p[..11], 4, 3).unwrap_err().to_string();
    assert!(msg.contains("expected 12, got 12 and 11"), "{msg}");
    // The limit itself is accepted on either axis (an empty plane at the maximum size).
    assert!(psnr(&[], &[], MAX_DIMENSION, 0).is_ok());
    assert!(psnr(&[], &[], 0, MAX_DIMENSION).is_ok());
}

#[test]
fn psnr_of_an_empty_plane_is_nan() {
    // Current behaviour (#1060): 0/0 MSE reaches log10 and comes out as Ok(NaN), while
    // psnr_u16 returns +inf for the same input.
    assert!(psnr(&[], &[], 0, 0).unwrap().is_nan());
    assert!(psnr(&[], &[], 0, 5).unwrap().is_nan());
    assert!(psnr_u16(&[], &[], 0, 0, 10).unwrap().is_infinite());
}

#[test]
fn psnr_u16_known_answers_at_high_bit_depths() {
    for bd in [10u8, 12, 16] {
        let max = ((1u32 << bd) - 1) as u16;
        // Full-range error: exactly 0 dB.
        assert_eq!(
            psnr_u16(&[0; 9], &[max; 9], 3, 3, bd).unwrap(),
            0.0,
            "{bd}-bit"
        );
        // Off by one everywhere: MSE 1, PSNR = 20*log10(MAX).
        let want = 20.0 * f64::from(max).log10();
        let got = psnr_u16(&[max; 6], &[max - 1; 6], 2, 3, bd).unwrap();
        assert!((got - want).abs() < 1e-12, "{bd}-bit: {got} vs {want}");
    }
    // bit_depth 1: MAX = 1.
    assert_eq!(psnr_u16(&[0, 1], &[1, 0], 2, 1, 1).unwrap(), 0.0);
}

#[test]
fn plane16_validation_errors() {
    let p = vec![0u16; 6];
    for f in [psnr_u16, ssim_u16] {
        assert!(f(&[], &[], MAX_DIMENSION + 1, 0, 10).is_err());
        assert!(f(&[], &[], 0, MAX_DIMENSION + 1, 10).is_err());
        assert!(f(&p[..5], &p, 2, 3, 10).is_err());
        assert!(f(&p, &p[..5], 2, 3, 10).is_err());
        assert!(f(&p, &p, 2, 3, 0).is_err());
        assert!(f(&p, &p, 2, 3, 17).is_err());
        assert!(f(&p, &p, 2, 3, 16).is_ok());
        assert!(f(&p, &p, 2, 3, 1).is_ok());
        assert!(f(&[], &[], MAX_DIMENSION, 0, 10).is_ok());
        assert!(f(&[], &[], 0, MAX_DIMENSION, 10).is_ok());
    }
}

// ---------------------------------------------------------------------------------------------
// SSIM
// ---------------------------------------------------------------------------------------------

proptest! {
    /// Differential: ssim / ssim_u16 against the f64 reference. Integer sums vs centred f64
    /// sums differ only by rounding: 1e-9.
    #[test]
    fn ssim_matches_reference((w, h, r, d) in plane_pair()) {
        let (r16, d16) = (widen(&r), widen(&d));
        let want = ref_ssim(&r16, &d16, w, h, 255.0);
        let a = ssim(&r, &d, w, h).unwrap();
        let b = ssim_u16(&r16, &d16, w, h, 8).unwrap();
        prop_assert!(close(a, want, 1e-9), "ssim {}x{}: {} vs {}", w, h, a, want);
        prop_assert!(close(b, want, 1e-9), "ssim_u16 {}x{}: {} vs {}", w, h, b, want);
        prop_assert!((-1.0..=1.0 + 1e-12).contains(&a), "out of range: {}", a);
    }

    /// Metamorphic: the SSIM formula is symmetric in x and y, and every operation in the
    /// implementation is too (2*a*b is exact scaling), so swapping is bit-identical.
    #[test]
    fn ssim_is_symmetric((w, h, r, d) in plane_pair()) {
        prop_assert_eq!(ssim(&r, &d, w, h).unwrap(), ssim(&d, &r, w, h).unwrap());
    }

    /// Identical planes: numerator and denominator are the same expression, so exactly 1.
    #[test]
    fn ssim_of_identical_planes_is_exactly_one((w, h, r, _d) in plane_pair()) {
        prop_assert_eq!(ssim(&r, &r, w, h).unwrap(), 1.0);
        prop_assert_eq!(ssim_u16(&widen(&r), &widen(&r), w, h, 12).unwrap(), 1.0);
    }
}

#[test]
fn ssim_of_constant_planes_has_a_closed_form() {
    // Includes 1x1 and other sizes smaller than the 8x8 window, and odd sizes with clipped
    // edge blocks: every block has zero variance, so each block (and the mean) is the same.
    for &(w, h) in &[(1, 1), (3, 5), (8, 8), (13, 11), (1, 20), (20, 1)] {
        for &(a, b) in &[(0u8, 255u8), (128, 130), (200, 50), (0, 0), (255, 255)] {
            let got = ssim(&vec![a; w * h], &vec![b; w * h], w, h).unwrap();
            let want = constant_ssim(a as f64, b as f64, 255.0);
            assert!(close(got, want, 1e-12), "{w}x{h} {a}/{b}: {got} vs {want}");
        }
    }
    // 16-bit: the constants follow L = 65535.
    let got = ssim_u16(&[0; 4], &[65535; 4], 2, 2, 16).unwrap();
    assert!(close(got, constant_ssim(0.0, 65535.0, 65535.0), 1e-12));
    // The same codes read as 10-bit (L = 1023) instead of 8-bit give a different C1.
    let as10 = ssim_u16(&[100; 4], &[200; 4], 2, 2, 10).unwrap();
    assert!(close(as10, constant_ssim(100.0, 200.0, 1023.0), 1e-12));
    assert!((as10 - constant_ssim(100.0, 200.0, 255.0)).abs() > 1e-6);
}

#[test]
fn ssim_rejects_bad_dimensions_and_lengths() {
    assert!(ssim(&[], &[], MAX_DIMENSION + 1, 0).is_err());
    assert!(ssim(&[], &[], 0, MAX_DIMENSION + 1).is_err());
    let p = vec![0u8; 12];
    assert!(ssim(&p[..11], &p, 4, 3).is_err(), "short reference");
    assert!(ssim(&p, &p[..11], 4, 3).is_err(), "short distorted");
    let msg = ssim(&p[..11], &p, 4, 3).unwrap_err().to_string();
    assert!(msg.contains("expected 12, got 11 and 12"), "{msg}");
    assert!(ssim(&[], &[], MAX_DIMENSION, 0).is_ok());
    assert!(ssim(&[], &[], 0, MAX_DIMENSION).is_ok());
}

#[test]
fn ssim_of_an_empty_plane_is_nan() {
    // Current behaviour (#1060): no window, mean of zero windows = 0/0.
    assert!(ssim(&[], &[], 0, 0).unwrap().is_nan());
    assert!(ssim(&[], &[], 7, 0).unwrap().is_nan());
    assert!(ssim_u16(&[], &[], 0, 3, 10).unwrap().is_nan());
}

// ---------------------------------------------------------------------------------------------
// YUV wrappers
// ---------------------------------------------------------------------------------------------

struct Planes {
    y: Vec<u8>,
    u: Vec<u8>,
    v: Vec<u8>,
}

fn planes(seed: u8, w: usize, h: usize) -> Planes {
    let gen = |n: usize, s: u8| -> Vec<u8> {
        (0..n)
            .map(|i| (i as u8).wrapping_mul(31).wrapping_add(s))
            .collect()
    };
    let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
    Planes {
        y: gen(w * h, seed),
        u: gen(cw * ch, seed.wrapping_mul(3)),
        v: gen(cw * ch, seed.wrapping_mul(7)),
    }
}

fn frame8(p: &Planes, w: usize, h: usize) -> YuvFrame<'_> {
    YuvFrame {
        y: &p.y,
        u: &p.u,
        v: &p.v,
        width: w,
        height: h,
        chroma_width: w.div_ceil(2),
        chroma_height: h.div_ceil(2),
    }
}

#[test]
fn yuv_metrics_are_the_per_plane_metrics() {
    let (w, h) = (19, 13); // odd: 10x7 chroma
    let (a, b) = (planes(1, w, h), planes(90, w, h));
    let (fa, fb) = (frame8(&a, w, h), frame8(&b, w, h));
    let (cw, ch) = (10, 7);
    assert_eq!(
        psnr_yuv(&fa, &fb).unwrap(),
        (
            psnr(&a.y, &b.y, w, h).unwrap(),
            psnr(&a.u, &b.u, cw, ch).unwrap(),
            psnr(&a.v, &b.v, cw, ch).unwrap()
        )
    );
    assert_eq!(
        ssim_yuv(&fa, &fb).unwrap(),
        (
            ssim(&a.y, &b.y, w, h).unwrap(),
            ssim(&a.u, &b.u, cw, ch).unwrap(),
            ssim(&a.v, &b.v, cw, ch).unwrap()
        )
    );
}

#[test]
fn yuv_metrics_fail_when_any_plane_is_short() {
    let (w, h) = (16, 8);
    let good = planes(1, w, h);
    for bad_plane in 0..3 {
        let mut bad = planes(2, w, h);
        match bad_plane {
            0 => bad.y.pop(),
            1 => bad.u.pop(),
            _ => bad.v.pop(),
        };
        let (fg, fb) = (frame8(&good, w, h), frame8(&bad, w, h));
        assert!(psnr_yuv(&fg, &fb).is_err(), "psnr plane {bad_plane}");
        assert!(ssim_yuv(&fg, &fb).is_err(), "ssim plane {bad_plane}");
    }
}

#[test]
fn yuv16_metrics_are_the_per_plane_metrics_at_the_reference_bit_depth() {
    let (w, h) = (9, 6);
    let mk =
        |s: u16, n: usize| -> Vec<u16> { (0..n as u16).map(|i| (i * 97 + s) % 1024).collect() };
    let (ry, ru, rv) = (mk(0, 54), mk(5, 15), mk(9, 15));
    let (dy, du, dv) = (mk(3, 54), mk(1, 15), mk(4, 15));
    fn f<'a>(y: &'a [u16], u: &'a [u16], v: &'a [u16], bit_depth: u8) -> YuvFrame16<'a> {
        YuvFrame16 {
            y,
            u,
            v,
            width: 9,
            height: 6,
            chroma_width: 5,
            chroma_height: 3,
            bit_depth,
        }
    }
    let r = f(&ry, &ru, &rv, 10);
    // The distorted frame's bit_depth is not read: the reference decides (current behaviour).
    let d = f(&dy, &du, &dv, 8);
    assert_eq!(
        psnr_yuv16(&r, &d).unwrap(),
        (
            psnr_u16(&ry, &dy, w, h, 10).unwrap(),
            psnr_u16(&ru, &du, 5, 3, 10).unwrap(),
            psnr_u16(&rv, &dv, 5, 3, 10).unwrap()
        )
    );
    assert_eq!(
        ssim_yuv16(&r, &d).unwrap(),
        (
            ssim_u16(&ry, &dy, w, h, 10).unwrap(),
            ssim_u16(&ru, &du, 5, 3, 10).unwrap(),
            ssim_u16(&rv, &dv, 5, 3, 10).unwrap()
        )
    );
    // Each plane's error propagates.
    for bad_plane in 0..3 {
        let (mut by, mut bu, mut bv) = (dy.clone(), du.clone(), dv.clone());
        match bad_plane {
            0 => by.pop(),
            1 => bu.pop(),
            _ => bv.pop(),
        };
        let bad = f(&by, &bu, &bv, 10);
        assert!(psnr_yuv16(&r, &bad).is_err(), "psnr plane {bad_plane}");
        assert!(ssim_yuv16(&r, &bad).is_err(), "ssim plane {bad_plane}");
    }
    // An unsupported reference bit depth is an error.
    assert!(psnr_yuv16(&f(&ry, &ru, &rv, 0), &d).is_err());
    assert!(ssim_yuv16(&f(&ry, &ru, &rv, 17), &d).is_err());
}

// ---------------------------------------------------------------------------------------------
// Batch API (feature `parallel`)
// ---------------------------------------------------------------------------------------------

#[cfg(not(feature = "parallel"))]
#[test]
fn batch_functions_report_that_parallel_is_disabled() {
    let frames = vec![vec![0u8; 4]];
    let p = planes(0, 2, 2);
    let yuv = [frame8(&p, 2, 2)];
    let errors = [
        batch_psnr_parallel(&frames, &frames, 2, 2).unwrap_err(),
        batch_ssim_parallel(&frames, &frames, 2, 2).unwrap_err(),
        batch_psnr_yuv_parallel(&yuv, &yuv).unwrap_err(),
        batch_ssim_yuv_parallel(&yuv, &yuv).unwrap_err(),
    ];
    for e in errors {
        assert!(e.to_string().contains("--features parallel"), "{e}");
    }
}

#[cfg(feature = "parallel")]
#[test]
fn batch_functions_match_the_sequential_ones() {
    let (w, h) = (11, 9);
    let a: Vec<Vec<u8>> = (0..5).map(|s| planes(s, w, h).y).collect();
    let b: Vec<Vec<u8>> = (0..5).map(|s| planes(s + 40, w, h).y).collect();
    let seq_p: Vec<f64> = a
        .iter()
        .zip(&b)
        .map(|(x, y)| psnr(x, y, w, h).unwrap())
        .collect();
    let seq_s: Vec<f64> = a
        .iter()
        .zip(&b)
        .map(|(x, y)| ssim(x, y, w, h).unwrap())
        .collect();
    assert_eq!(batch_psnr_parallel(&a, &b, w, h).unwrap(), seq_p);
    assert_eq!(batch_ssim_parallel(&a, &b, w, h).unwrap(), seq_s);
    assert!(batch_psnr_parallel(&a, &b[..4], w, h).is_err());
    assert!(batch_ssim_parallel(&a, &b[..4], w, h).is_err());
    // Current behaviour (#1062): batch PSNR calls `simd::psnr_simd` directly, which
    // ignores width/height, so wrong dimensions are not rejected (batch SSIM goes through `ssim`
    // and does reject them).
    assert!(batch_psnr_parallel(&a, &b, w, h + 1).is_ok());
    assert!(batch_ssim_parallel(&a, &b, w, h + 1).is_err());

    let pa: Vec<Planes> = (0..3).map(|s| planes(s, w, h)).collect();
    let pb: Vec<Planes> = (0..3).map(|s| planes(s + 7, w, h)).collect();
    let fa: Vec<YuvFrame> = pa.iter().map(|p| frame8(p, w, h)).collect();
    let fb: Vec<YuvFrame> = pb.iter().map(|p| frame8(p, w, h)).collect();
    let want_p: Vec<_> = fa
        .iter()
        .zip(&fb)
        .map(|(x, y)| psnr_yuv(x, y).unwrap())
        .collect();
    let want_s: Vec<_> = fa
        .iter()
        .zip(&fb)
        .map(|(x, y)| ssim_yuv(x, y).unwrap())
        .collect();
    assert_eq!(batch_psnr_yuv_parallel(&fa, &fb).unwrap(), want_p);
    assert_eq!(batch_ssim_yuv_parallel(&fa, &fb).unwrap(), want_s);
    assert!(batch_psnr_yuv_parallel(&fa, &fb[..2]).is_err());
    assert!(batch_ssim_yuv_parallel(&fa, &fb[..2]).is_err());
}

// ---------------------------------------------------------------------------------------------
// BD-rate
// ---------------------------------------------------------------------------------------------

fn curve(name: &str, pts: &[(f64, f64)]) -> RdCurve {
    RdCurve {
        name: name.to_string(),
        points: pts
            .iter()
            .map(|&(bitrate_kbps, quality)| RdPoint {
                bitrate_kbps,
                quality,
            })
            .collect(),
    }
}

/// A realistic, strictly increasing RD curve plus a second one that is not a rescaled copy.
fn anchor() -> RdCurve {
    curve(
        "anchor",
        &[
            (400.0, 31.2),
            (900.0, 34.1),
            (1800.0, 36.9),
            (3500.0, 39.0),
            (7000.0, 40.6),
        ],
    )
}

fn other() -> RdCurve {
    curve(
        "other",
        &[(350.0, 31.9), (700.0, 34.4), (1500.0, 37.3), (3000.0, 39.6)],
    )
}

fn map_curve(c: &RdCurve, f: impl Fn(RdPoint) -> RdPoint) -> RdCurve {
    RdCurve {
        name: c.name.clone(),
        points: c.points.iter().copied().map(f).collect(),
    }
}

#[test]
fn bd_rate_swapping_anchor_and_test_inverts_the_result() {
    let ab = calculate_bd_rate(&anchor(), &other()).unwrap();
    let ba = calculate_bd_rate(&other(), &anchor()).unwrap();
    // The average log-rate delta negates, so the rate ratios multiply to 1.
    let ratio = (1.0 + ab.bd_rate_percent / 100.0) * (1.0 + ba.bd_rate_percent / 100.0);
    assert!((ratio - 1.0).abs() < 1e-9, "{ab:?} / {ba:?}");
    assert!(
        (ab.bd_quality + ba.bd_quality).abs() < 1e-9,
        "{ab:?} / {ba:?}"
    );
    assert!(ab.bd_rate_percent < 0.0 && ab.bd_quality > 0.0, "{ab:?}");
    assert_eq!(
        (ab.anchor_name.as_str(), ab.test_name.as_str()),
        ("anchor", "other")
    );
}

#[test]
fn bd_rate_is_invariant_to_scaling_rates_shifting_quality_and_point_order() {
    let base = calculate_bd_rate(&anchor(), &other()).unwrap();
    let scaled = |k: f64| {
        move |p: RdPoint| RdPoint {
            bitrate_kbps: p.bitrate_kbps * k,
            quality: p.quality,
        }
    };
    let shifted = |p: RdPoint| RdPoint {
        bitrate_kbps: p.bitrate_kbps,
        quality: p.quality + 7.5,
    };
    for k in [0.001, 8.0, 1000.0] {
        let r = calculate_bd_rate(
            &map_curve(&anchor(), scaled(k)),
            &map_curve(&other(), scaled(k)),
        )
        .unwrap();
        assert!(
            (r.bd_rate_percent - base.bd_rate_percent).abs() < 1e-6,
            "k={k}: {r:?}"
        );
        assert!(
            (r.bd_quality - base.bd_quality).abs() < 1e-6,
            "k={k}: {r:?}"
        );
    }
    let r = calculate_bd_rate(
        &map_curve(&anchor(), shifted),
        &map_curve(&other(), shifted),
    )
    .unwrap();
    assert!(
        (r.bd_rate_percent - base.bd_rate_percent).abs() < 1e-6,
        "{r:?}"
    );
    assert!((r.bd_quality - base.bd_quality).abs() < 1e-6, "{r:?}");

    let mut reversed = other();
    reversed.points.reverse();
    let r = calculate_bd_rate(&anchor(), &reversed).unwrap();
    assert_eq!(r.bd_rate_percent, base.bd_rate_percent);
    assert_eq!(r.bd_quality, base.bd_quality);
}

#[test]
fn bd_rate_known_answer_over_a_partial_overlap() {
    // Both curves follow log10(rate) = 2 + q/20 (a line, so inside the cubic basis), the test
    // one at half the rate and sampled over a different quality range: only [34, 37] overlaps.
    let pt = |q: f64, k: f64| (k * 10f64.powf(2.0 + q / 20.0), q);
    let a = curve(
        "a",
        &[pt(30.0, 1.0), pt(32.0, 1.0), pt(35.0, 1.0), pt(37.0, 1.0)],
    );
    let t = curve(
        "t",
        &[pt(34.0, 0.5), pt(36.0, 0.5), pt(39.0, 0.5), pt(42.0, 0.5)],
    );
    let r = calculate_bd_rate(&a, &t).unwrap();
    assert!((r.bd_rate_percent + 50.0).abs() < 1e-6, "{r:?}");
    // q = 20*(log10 rate - 2): halving the rate costs 20*log10(2) quality units.
    assert!((r.bd_quality - 20.0 * 2f64.log10()).abs() < 1e-6, "{r:?}");
}

#[test]
fn bd_rate_needs_four_valid_points_on_each_curve() {
    let three = curve("three", &[(500.0, 30.0), (1000.0, 33.0), (2000.0, 36.0)]);
    let err = calculate_bd_rate(&three, &anchor())
        .unwrap_err()
        .to_string();
    assert!(err.contains("'three'") && err.contains("only 3"), "{err}");
    // Four points, one with a zero bitrate (log10 would be -inf): filtered, then too few.
    let zero = curve(
        "zero",
        &[(0.0, 29.0), (500.0, 30.0), (1000.0, 33.0), (2000.0, 36.0)],
    );
    assert!(calculate_bd_rate(&anchor(), &zero).is_err());
    // Infinite bitrate and NaN quality are filtered the same way.
    let bad = curve(
        "bad",
        &[
            (f64::INFINITY, 29.0),
            (500.0, f64::NAN),
            (1000.0, 33.0),
            (2000.0, 36.0),
        ],
    );
    let err = calculate_bd_rate(&anchor(), &bad).unwrap_err().to_string();
    assert!(err.contains("only 2"), "{err}");
    let empty = curve("empty", &[]);
    assert!(calculate_bd_rate(&empty, &empty).is_err());
}

#[test]
fn bd_rate_with_duplicate_bitrates_is_degenerate() {
    // Two points at the same rate: the BD-quality fit (x = log rate) has only 3 distinct x.
    let dup = curve(
        "dup",
        &[
            (500.0, 30.0),
            (1000.0, 33.0),
            (1000.0, 34.0),
            (4000.0, 38.0),
        ],
    );
    let err = calculate_bd_rate(&anchor(), &dup).unwrap_err().to_string();
    assert!(err.contains("degenerate"), "{err}");
}

#[test]
fn bd_rate_with_duplicate_qualities_returns_a_number() {
    // Current behaviour (#1063): two points at the same quality make the BD-rate fit
    // (x = quality) singular exactly like duplicate bitrates do for BD-quality, but the pivot
    // guard is an absolute 1e-12 while the normal-equation entries are ~q^6 ~ 1e9, so rounding
    // noise passes as a pivot and the result is a finite, meaningless number.
    let dup = curve(
        "dup",
        &[
            (500.0, 30.0),
            (1000.0, 33.0),
            (2000.0, 33.0),
            (4000.0, 38.0),
        ],
    );
    let r = calculate_bd_rate(&anchor(), &dup).unwrap();
    assert!(r.bd_rate_percent.is_finite());
}

#[test]
#[ignore = "#1063"]
fn bd_rate_with_duplicate_qualities_is_degenerate() {
    let dup = curve(
        "dup",
        &[
            (500.0, 30.0),
            (1000.0, 33.0),
            (2000.0, 33.0),
            (4000.0, 38.0),
        ],
    );
    assert!(calculate_bd_rate(&anchor(), &dup).is_err());
}

#[test]
fn bd_rate_handles_a_non_monotonic_curve() {
    // A quality dip at a higher rate (an encoder glitch) is still fit; against itself the
    // delta is zero.
    let wobbly = curve(
        "wobbly",
        &[
            (500.0, 30.0),
            (1000.0, 34.0),
            (2000.0, 33.0),
            (4000.0, 38.0),
        ],
    );
    let r = calculate_bd_rate(&wobbly, &wobbly).unwrap();
    assert!(
        r.bd_rate_percent.abs() < 1e-6 && r.bd_quality.abs() < 1e-6,
        "{r:?}"
    );
}

#[test]
fn bd_rate_rejects_curves_that_only_touch() {
    // Quality domains [30, 36] and [36, 42] share a single point: no interval to average over.
    // The rate domains do overlap, so only the BD-rate (quality-domain) check can reject it.
    let a = curve(
        "a",
        &[
            (500.0, 30.0),
            (1000.0, 32.0),
            (2000.0, 34.0),
            (4000.0, 36.0),
        ],
    );
    let t = curve(
        "t",
        &[
            (1000.0, 36.0),
            (2000.0, 38.0),
            (3000.0, 40.0),
            (4000.0, 42.0),
        ],
    );
    let err = calculate_bd_rate(&a, &t).unwrap_err().to_string();
    assert!(err.contains("overlap"), "{err}");
}

bitvue_test_alloc::install!();
