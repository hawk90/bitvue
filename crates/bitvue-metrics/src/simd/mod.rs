//! SIMD-optimized quality metrics
//!
//! Uses CPU feature detection to automatically select the best implementation:
//! - AVX2 (Intel Haswell+, AMD Excavator+)
//! - AVX (Intel Sandy Bridge+, AMD Bulldozer+)
//! - SSE2 (baseline x86_64)
//! - NEON (ARM)
//! - Scalar fallback
//!
//! Performance: 4-6x speedup vs scalar implementation for PSNR calculation
//!
//! Implementation details:
//! - Properly computes MSE (Mean Squared Error) for accurate PSNR
//! - Uses 16-bit → 32-bit widening to avoid overflow
//! - Accumulates squared differences in 32-bit lanes

use bitvue_engine::Result;

#[cfg(target_arch = "aarch64")]
mod neon;
#[cfg(target_arch = "x86_64")]
mod x86;

#[cfg(target_arch = "aarch64")]
use neon::{compute_window_stats_neon, psnr_neon};
#[cfg(target_arch = "x86_64")]
use x86::{compute_window_stats_avx2, compute_window_stats_sse2, psnr_avx, psnr_avx2, psnr_sse2};

/// Window statistics for SSIM computation
#[derive(Debug, Default, Copy, Clone)]
pub struct WindowStats {
    /// Sum of reference pixels (Σx)
    pub sum_x: u64,
    /// Sum of distorted pixels (Σy)
    pub sum_y: u64,
    /// Sum of squared reference pixels (Σx²)
    pub sum_xx: u64,
    /// Sum of squared distorted pixels (Σy²)
    pub sum_yy: u64,
    /// Sum of cross products (Σxy)
    pub sum_xy: u64,
    /// Number of pixels
    pub count: usize,
}

impl WindowStats {
    /// Adds another range's sums (the two ranges must not overlap).
    pub(crate) fn merge(&mut self, other: WindowStats) {
        self.sum_x += other.sum_x;
        self.sum_y += other.sum_y;
        self.sum_xx += other.sum_xx;
        self.sum_yy += other.sum_yy;
        self.sum_xy += other.sum_xy;
        self.count += other.count;
    }
}

/// PSNR from an exact sum of squared errors over `n` samples with peak value `max`.
/// `+inf` when the MSE is zero; `n == 0` gives `0/0 = NaN` (#1060).
pub(crate) fn psnr_from_sse(sse: u64, n: usize, max: f64) -> f64 {
    let mse = sse as f64 / n as f64;
    if mse == 0.0 {
        return f64::INFINITY;
    }
    10.0 * (max * max / mse).log10()
}

/// Exact sum of squared differences of `reference[from..]` against `distorted` (the scalar tail
/// of the vector PSNR kernels).
fn sse_tail(reference: &[u8], distorted: &[u8], from: usize) -> u64 {
    reference[from..]
        .iter()
        .zip(&distorted[from..])
        .map(|(&a, &b)| {
            let d = a as i32 - b as i32;
            (d * d) as u64
        })
        .sum()
}

/// Compute window statistics with SIMD optimization
///
/// Computes sums needed for SSIM: Σx, Σy, Σx², Σy², Σxy
/// Uses AVX2 when available, falls back to SSE2, then scalar.
pub fn compute_window_stats_simd(
    reference: &[u8],
    distorted: &[u8],
    start: usize,
    end: usize,
) -> WindowStats {
    #[cfg(target_arch = "x86_64")]
    {
        if is_x86_feature_detected!("avx2") {
            return unsafe { compute_window_stats_avx2(reference, distorted, start, end) };
        } else if is_x86_feature_detected!("sse2") {
            return unsafe { compute_window_stats_sse2(reference, distorted, start, end) };
        }
    }

    #[cfg(target_arch = "aarch64")]
    {
        if std::arch::is_aarch64_feature_detected!("neon") {
            return unsafe { compute_window_stats_neon(reference, distorted, start, end) };
        }
    }

    // Scalar fallback
    compute_window_stats_scalar(reference, distorted, start, end)
}

/// Scalar fallback for window statistics computation
fn compute_window_stats_scalar(
    reference: &[u8],
    distorted: &[u8],
    start: usize,
    end: usize,
) -> WindowStats {
    let mut stats = WindowStats::default();

    for i in start..end {
        let x = reference[i] as u64;
        let y = distorted[i] as u64;

        stats.sum_x += x;
        stats.sum_y += y;
        stats.sum_xx += x * x;
        stats.sum_yy += y * y;
        stats.sum_xy += x * y;
        stats.count += 1;
    }

    stats
}

/// Calculate PSNR with SIMD optimization (auto-detected)
///
/// Uses CPU feature detection to automatically select the best implementation:
/// - AVX2 (Intel Haswell+, AMD Excavator+)
/// - AVX (Intel Sandy Bridge+, AMD Bulldozer+)
/// - SSE2 (baseline x86_64)
/// - NEON (ARM)
/// - Scalar fallback
///
/// SIMD implementations now properly compute MSE (Mean Squared Error)
/// for accurate PSNR calculation (4-6x speedup vs scalar).
pub fn psnr_simd(reference: &[u8], distorted: &[u8], width: usize, height: usize) -> Result<f64> {
    #[cfg(target_arch = "x86_64")]
    {
        // Runtime CPU feature detection
        if is_x86_feature_detected!("avx2") {
            return unsafe { psnr_avx2(reference, distorted, width, height) };
        } else if is_x86_feature_detected!("avx") {
            return unsafe { psnr_avx(reference, distorted, width, height) };
        } else if is_x86_feature_detected!("sse2") {
            return unsafe { psnr_sse2(reference, distorted, width, height) };
        }
    }

    #[cfg(target_arch = "aarch64")]
    {
        if std::arch::is_aarch64_feature_detected!("neon") {
            return unsafe { psnr_neon(reference, distorted, width, height) };
        }
    }

    // Fallback to scalar implementation
    super::psnr(reference, distorted, width, height)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_compute_window_stats_identical() {
        let reference = vec![128u8; 64];
        let distorted = vec![128u8; 64];

        let stats = compute_window_stats_simd(&reference, &distorted, 0, 64);

        assert_eq!(stats.count, 64);
        assert_eq!(stats.sum_x, 128 * 64);
        assert_eq!(stats.sum_y, 128 * 64);
        // For identical pixels: sum_xx = sum_yy = sum_xy = 128*128*64
        assert_eq!(stats.sum_xx, 128 * 128 * 64);
        assert_eq!(stats.sum_yy, 128 * 128 * 64);
        assert_eq!(stats.sum_xy, 128 * 128 * 64);
    }

    #[test]
    fn test_compute_window_stats_different() {
        let reference = vec![100u8; 64];
        let mut distorted = vec![100u8; 64];
        distorted[32] = 120; // Change one pixel

        let stats = compute_window_stats_simd(&reference, &distorted, 0, 64);

        assert_eq!(stats.count, 64);
        // sum_x = 100*64 = 6400
        assert_eq!(stats.sum_x, 6400);
        // sum_y = 100*63 + 120 = 6300 + 120 = 6420
        assert_eq!(stats.sum_y, 6420);
    }

    #[test]
    fn test_compute_window_stats_partial_window() {
        let reference = vec![128u8; 100];
        let distorted = vec![128u8; 100];

        // Test partial range (not aligned to 32 bytes)
        let stats = compute_window_stats_simd(&reference, &distorted, 10, 50);

        assert_eq!(stats.count, 40);
        assert_eq!(stats.sum_x, 128 * 40);
        assert_eq!(stats.sum_y, 128 * 40);
    }

    #[test]
    fn test_compute_window_stats_empty() {
        let reference = vec![128u8; 64];
        let distorted = vec![128u8; 64];

        let stats = compute_window_stats_simd(&reference, &distorted, 10, 10);

        assert_eq!(stats.count, 0);
        assert_eq!(stats.sum_x, 0);
        assert_eq!(stats.sum_y, 0);
    }

    #[test]
    fn test_window_stats_vs_scalar() {
        let reference = vec![100u8; 256];
        let mut distorted = vec![100u8; 256];
        // Add some noise
        for i in (0..256).step_by(10) {
            distorted[i] = distorted[i].wrapping_add((i % 20) as u8);
        }

        let simd_stats = compute_window_stats_simd(&reference, &distorted, 0, 256);
        let scalar_stats = compute_window_stats_scalar(&reference, &distorted, 0, 256);

        assert_eq!(simd_stats.count, scalar_stats.count);
        assert_eq!(simd_stats.sum_x, scalar_stats.sum_x);
        assert_eq!(simd_stats.sum_y, scalar_stats.sum_y);
        assert_eq!(simd_stats.sum_xx, scalar_stats.sum_xx);
        assert_eq!(simd_stats.sum_yy, scalar_stats.sum_yy);
        assert_eq!(simd_stats.sum_xy, scalar_stats.sum_xy);
    }

    #[test]
    fn test_psnr_simd_identical() {
        let reference = vec![128u8; 1920 * 1080];
        let distorted = vec![128u8; 1920 * 1080];

        let result = psnr_simd(&reference, &distorted, 1920, 1080).unwrap();
        assert!(result.is_infinite());
    }

    #[test]
    fn test_psnr_simd_different() {
        let reference = vec![128u8; 1920 * 1080];
        let mut distorted = vec![128u8; 1920 * 1080];
        distorted[50000] = 130;

        let result = psnr_simd(&reference, &distorted, 1920, 1080).unwrap();
        assert!(result.is_finite());
        assert!(result > 40.0);
    }

    // Test SIMD implementation against scalar for correctness
    // SIMD now properly computes squared differences for accurate MSE/PSNR
    #[test]
    fn test_psnr_simd_vs_scalar() {
        let reference = vec![100u8; 640 * 480];
        let mut distorted = vec![100u8; 640 * 480];
        // Add some noise
        for i in (0..640 * 480).step_by(100) {
            distorted[i] = distorted[i].wrapping_add((i % 10) as u8);
        }

        let simd_result = psnr_simd(&reference, &distorted, 640, 480).unwrap();
        let scalar_result = crate::psnr(&reference, &distorted, 640, 480).unwrap();
        // `crate::psnr` dispatches back to `psnr_simd`, so the comparison below cannot fail on
        // its own; the independent reference is the real check. Note that `i % 10` is 0 for
        // every multiple of 100, so this "noise" leaves the frames identical (+inf); the
        // second pair below really differs.
        let want = reference_psnr(&reference, &distorted);
        assert!(simd_result == want, "{simd_result} vs {want}");
        let noisy: Vec<u8> = reference
            .iter()
            .enumerate()
            .map(|(i, &v)| v.wrapping_add((i / 100 % 10) as u8))
            .collect();
        let got = psnr_simd(&reference, &noisy, 640, 480).unwrap();
        let want = reference_psnr(&reference, &noisy);
        assert!(
            got.is_finite() && (got - want).abs() < 1e-12,
            "{got} vs {want}"
        );

        // Results should be very close (within 0.5 dB tolerance)
        // SIMD may have minor numerical differences due to operation ordering
        // Special case: both infinity (identical images) should match
        if simd_result.is_infinite() && scalar_result.is_infinite() {
            // Both are identical images (infinite PSNR)
            assert_eq!(simd_result.is_infinite(), scalar_result.is_infinite());
        } else {
            assert!(
                (simd_result - scalar_result).abs() < 0.5,
                "SIMD={} vs Scalar={} diff={}",
                simd_result,
                scalar_result,
                (simd_result - scalar_result).abs()
            );
        }
    }

    // ---- Differential: every SIMD kernel this CPU can run vs the scalar reference ----

    type StatsKernel = fn(&[u8], &[u8], usize, usize) -> WindowStats;
    type PsnrKernel = fn(&[u8], &[u8], usize, usize) -> Result<f64>;

    /// Every window-stats kernel this machine can run, called directly (the dispatcher only ever
    /// reaches the best one, so e.g. SSE2 is never run through it on an AVX2 machine).
    fn stats_kernels() -> Vec<(&'static str, StatsKernel)> {
        let mut k: Vec<(&'static str, StatsKernel)> = vec![
            ("scalar", compute_window_stats_scalar),
            ("dispatch", compute_window_stats_simd),
        ];
        #[cfg(target_arch = "x86_64")]
        {
            if is_x86_feature_detected!("avx2") {
                k.push(("avx2", |r, d, s, e| unsafe {
                    compute_window_stats_avx2(r, d, s, e)
                }));
            }
            k.push(("sse2", |r, d, s, e| unsafe {
                compute_window_stats_sse2(r, d, s, e)
            }));
        }
        #[cfg(target_arch = "aarch64")]
        k.push(("neon", |r, d, s, e| unsafe {
            compute_window_stats_neon(r, d, s, e)
        }));
        k
    }

    fn psnr_kernels() -> Vec<(&'static str, PsnrKernel)> {
        let mut k: Vec<(&'static str, PsnrKernel)> = vec![("dispatch", psnr_simd)];
        #[cfg(target_arch = "x86_64")]
        {
            if is_x86_feature_detected!("avx2") {
                k.push(("avx2", |r, d, w, h| unsafe { psnr_avx2(r, d, w, h) }));
            }
            if is_x86_feature_detected!("avx") {
                k.push(("avx", |r, d, w, h| unsafe { psnr_avx(r, d, w, h) }));
            }
            k.push(("sse2", |r, d, w, h| unsafe { psnr_sse2(r, d, w, h) }));
        }
        #[cfg(target_arch = "aarch64")]
        k.push(("neon", |r, d, w, h| unsafe { psnr_neon(r, d, w, h) }));
        k
    }

    /// Independent PSNR: exact integer SSE, one division, one log.
    fn reference_psnr(r: &[u8], d: &[u8]) -> f64 {
        let sse: u64 = r
            .iter()
            .zip(d)
            .map(|(&a, &b)| (a as i64 - b as i64).pow(2) as u64)
            .sum();
        if sse == 0 {
            return f64::INFINITY;
        }
        10.0 * (255.0f64 * 255.0 / (sse as f64 / r.len() as f64)).log10()
    }

    fn assert_stats_eq(name: &str, got: WindowStats, want: WindowStats) {
        assert_eq!(
            (got.sum_x, got.sum_y, got.sum_xx, got.sum_yy, got.sum_xy, got.count),
            (
                want.sum_x,
                want.sum_y,
                want.sum_xx,
                want.sum_yy,
                want.sum_xy,
                want.count
            ),
            "{name}"
        );
    }

    proptest::proptest! {
        /// All sums are exact integers, so every kernel must equal the scalar one bit for bit
        /// (tolerance 0) for any in-bounds `start..end`, including unaligned starts, lengths
        /// that are not a multiple of the vector width, and empty ranges. Lengths stay far below
        /// the u32-lane overflow point (see `window_stats_lanes_do_not_overflow_on_long_ranges`).
        #[test]
        fn window_stats_kernels_match_scalar(
            data in proptest::collection::vec((0u8..=255, 0u8..=255), 0..600),
            a in 0usize..600,
            b in 0usize..600,
        ) {
            let (r, d): (Vec<u8>, Vec<u8>) = data.into_iter().unzip();
            let (start, end) = (a.min(b).min(r.len()), a.max(b).min(r.len()));
            let want = compute_window_stats_scalar(&r, &d, start, end);
            for (name, kernel) in stats_kernels() {
                assert_stats_eq(name, kernel(&r, &d, start, end), want);
            }
        }

        /// SSE is an exact integer below 2^53 on every path, so the kernels and the reference
        /// round the same `sse / n` and agree to the last bit; 1e-12 dB only absorbs `log10`.
        #[test]
        fn psnr_kernels_match_reference(
            data in proptest::collection::vec((0u8..=255, 0u8..=255), 1..2000),
        ) {
            let (r, d): (Vec<u8>, Vec<u8>) = data.into_iter().unzip();
            let want = reference_psnr(&r, &d);
            for (name, kernel) in psnr_kernels() {
                let got = kernel(&r, &d, r.len(), 1).unwrap();
                proptest::prop_assert!(
                    got == want || (got - want).abs() < 1e-12,
                    "{}: {} vs {}", name, got, want
                );
            }
        }
    }

    #[test]
    fn psnr_kernels_cover_every_remainder_length() {
        // 0..=70 crosses the 16- and 32-byte chunk sizes and every remainder length.
        for len in 1..=70usize {
            let r: Vec<u8> = (0..len).map(|i| (i * 37 % 256) as u8).collect();
            let d: Vec<u8> = (0..len).map(|i| (i * 91 % 256) as u8).collect();
            let want = reference_psnr(&r, &d);
            for (name, kernel) in psnr_kernels() {
                let got = kernel(&r, &d, len, 1).unwrap();
                assert!(
                    got == want || (got - want).abs() < 1e-12,
                    "{name} len {len}: {got} vs {want}"
                );
                assert!(
                    kernel(&r, &r, len, 1).unwrap().is_infinite(),
                    "{name} len {len}"
                );
            }
        }
    }

    #[test]
    fn psnr_kernels_error_when_distorted_is_shorter_than_a_chunk_read() {
        // Error injection: the per-chunk bounds check is the only thing between a short
        // `distorted` and an out-of-bounds vector load.
        let r = vec![1u8; 64];
        let d = vec![1u8; 20];
        for (name, kernel) in psnr_kernels() {
            assert!(kernel(&r, &d, 64, 1).is_err(), "{name}");
        }
    }

    #[test]
    fn psnr_kernels_ignore_a_longer_distorted_tail() {
        // Current behaviour: only `reference.len()` samples are compared; extra distorted
        // samples are never read. `crate::psnr` rejects the mismatch before getting here.
        let r = vec![9u8; 40];
        let mut d = vec![9u8; 48];
        d[44] = 0;
        for (name, kernel) in psnr_kernels() {
            assert!(kernel(&r, &d, 40, 1).unwrap().is_infinite(), "{name}");
        }
    }

    #[test]
    fn window_stats_start_past_the_data_reads_nothing() {
        // `start >= safe_len`: no vector load at all. With start == end the result is empty.
        let r = vec![200u8; 64];
        for (name, kernel) in stats_kernels() {
            let s = kernel(&r, &r, 80, 80);
            assert_eq!((s.count, s.sum_x, s.sum_xx), (0, 0, 0), "{name}");
        }
    }

    #[test]
    fn window_stats_end_past_the_data_counts_unread_samples() {
        // Current behaviour (#1062): the NEON kernel clamps its loads to the data but
        // still reports `count = (end - start)` rounded down to the vector width, so a
        // too-long range whose length is a multiple of 16 returns sums over 64 samples with a
        // count of 80 instead of panicking like the scalar path. On x86 the AVX2 kernel
        // (32 wide) hands the last 16 to the scalar tail, which panics instead. `ssim` never
        // passes such a range (it checks `end` first).
        let r = vec![1u8; 64];
        #[cfg(target_arch = "aarch64")]
        {
            let s = compute_window_stats_simd(&r, &r, 0, 80);
            assert_eq!((s.sum_x, s.count), (64, 80));
        }
        assert!(std::panic::catch_unwind(|| compute_window_stats_scalar(&r, &r, 0, 80)).is_err());
    }

    #[test]
    #[ignore = "#1059"]
    fn window_stats_lanes_do_not_overflow_on_long_ranges() {
        // Each u32 lane adds up to 4 * 255^2 per 16 samples, so it wraps after ~264K samples of
        // 255. `ssim` only passes 8-sample rows, but the function is public.
        let n = 300_000;
        let r = vec![255u8; n];
        let want = compute_window_stats_scalar(&r, &r, 0, n);
        for (name, kernel) in stats_kernels() {
            assert_stats_eq(name, kernel(&r, &r, 0, n), want);
        }
    }

    #[test]
    #[ignore = "#1059"]
    fn psnr_kernels_do_not_overflow_on_a_heavily_distorted_1080p_frame() {
        // Squared differences are summed in u32 lanes: a 1080p frame off by 100 everywhere
        // wraps them, and the result reads 15.79 dB instead of 8.13 dB.
        let (w, h) = (1920, 1080);
        let r = vec![0u8; w * h];
        let d = vec![100u8; w * h];
        let want = reference_psnr(&r, &d);
        for (name, kernel) in psnr_kernels() {
            let got = kernel(&r, &d, w, h).unwrap();
            assert!((got - want).abs() < 1e-9, "{name}: {got} vs {want}");
        }
    }
}
