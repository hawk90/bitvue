//! x86_64 kernels (AVX2, AVX, SSE2) for [`super`]. Each is `unsafe` only because of
//! `#[target_feature]`: the caller must have detected the feature at runtime.

use super::{compute_window_stats_scalar, psnr_from_sse, sse_tail, WindowStats};
use bitvue_engine::Result;

/// Sum of the eight 32-bit lanes, each read as `i32` and sign-extended to u64 (the window-stats
/// convention; a lane past `i32::MAX` has already overflowed, #1059).
#[target_feature(enable = "avx2")]
unsafe fn hsum_epi32_256(v: std::arch::x86_64::__m256i) -> u64 {
    let mut lanes = [0i32; 8];
    std::arch::x86_64::_mm256_storeu_si256(lanes.as_mut_ptr() as *mut _, v);
    lanes.iter().map(|&x| x as u64).sum()
}

/// SSE2 counterpart of [`hsum_epi32_256`] for four lanes.
#[target_feature(enable = "sse2")]
unsafe fn hsum_epi32_128(v: std::arch::x86_64::__m128i) -> u64 {
    let mut lanes = [0i32; 4];
    std::arch::x86_64::_mm_storeu_si128(lanes.as_mut_ptr() as *mut _, v);
    lanes.iter().map(|&x| x as u64).sum()
}

/// AVX2-optimized window statistics computation
#[target_feature(enable = "avx2")]
pub(super) unsafe fn compute_window_stats_avx2(
    reference: &[u8],
    distorted: &[u8],
    start: usize,
    end: usize,
) -> WindowStats {
    use std::arch::x86_64::*;

    let mut stats = WindowStats::default();
    let len = end - start;
    let chunks = len / 32;

    // Accumulators for 8 lanes of 32-bit sums
    let mut sum_x_acc = _mm256_setzero_si256();
    let mut sum_y_acc = _mm256_setzero_si256();
    let mut sum_xx_acc = _mm256_setzero_si256();
    let mut sum_yy_acc = _mm256_setzero_si256();
    let mut sum_xy_acc = _mm256_setzero_si256();

    // OPTIMIZATION: Calculate safe iteration count once to avoid bounds checks in loop
    let safe_len = reference.len().min(distorted.len());
    let safe_chunks = if start >= safe_len {
        0
    } else {
        ((safe_len - start) / 32).min(chunks)
    };

    for i in 0..safe_chunks {
        let offset = start + i * 32;

        // Load 32 bytes
        let x_vec = _mm256_loadu_si256(reference.as_ptr().add(offset) as *const __m256i);
        let y_vec = _mm256_loadu_si256(distorted.as_ptr().add(offset) as *const __m256i);

        // Expand to 16-bit
        let x_lo = _mm256_unpacklo_epi8(x_vec, _mm256_setzero_si256());
        let x_hi = _mm256_unpackhi_epi8(x_vec, _mm256_setzero_si256());
        let y_lo = _mm256_unpacklo_epi8(y_vec, _mm256_setzero_si256());
        let y_hi = _mm256_unpackhi_epi8(y_vec, _mm256_setzero_si256());

        // Convert to 32-bit and accumulate sums
        let x_lo_32 = _mm256_unpacklo_epi16(x_lo, _mm256_setzero_si256());
        let x_hi_32 = _mm256_unpackhi_epi16(x_lo, _mm256_setzero_si256());
        let x_lo2_32 = _mm256_unpacklo_epi16(x_hi, _mm256_setzero_si256());
        let x_hi2_32 = _mm256_unpackhi_epi16(x_hi, _mm256_setzero_si256());

        let y_lo_32 = _mm256_unpacklo_epi16(y_lo, _mm256_setzero_si256());
        let y_hi_32 = _mm256_unpackhi_epi16(y_lo, _mm256_setzero_si256());
        let y_lo2_32 = _mm256_unpacklo_epi16(y_hi, _mm256_setzero_si256());
        let y_hi2_32 = _mm256_unpackhi_epi16(y_hi, _mm256_setzero_si256());

        sum_x_acc = _mm256_add_epi32(sum_x_acc, x_lo_32);
        sum_x_acc = _mm256_add_epi32(sum_x_acc, x_hi_32);
        sum_x_acc = _mm256_add_epi32(sum_x_acc, x_lo2_32);
        sum_x_acc = _mm256_add_epi32(sum_x_acc, x_hi2_32);

        sum_y_acc = _mm256_add_epi32(sum_y_acc, y_lo_32);
        sum_y_acc = _mm256_add_epi32(sum_y_acc, y_hi_32);
        sum_y_acc = _mm256_add_epi32(sum_y_acc, y_lo2_32);
        sum_y_acc = _mm256_add_epi32(sum_y_acc, y_hi2_32);

        // Compute squares and cross products
        let xx_lo = _mm256_mullo_epi16(x_lo, x_lo);
        let xx_hi = _mm256_mullo_epi16(x_hi, x_hi);
        let yy_lo = _mm256_mullo_epi16(y_lo, y_lo);
        let yy_hi = _mm256_mullo_epi16(y_hi, y_hi);
        let xy_lo = _mm256_mullo_epi16(x_lo, y_lo);
        let xy_hi = _mm256_mullo_epi16(x_hi, y_hi);

        // Unpack to 32-bit and accumulate
        let xx_lo_32 = _mm256_unpacklo_epi16(xx_lo, _mm256_setzero_si256());
        let xx_hi_32 = _mm256_unpackhi_epi16(xx_lo, _mm256_setzero_si256());
        let xx_lo2_32 = _mm256_unpacklo_epi16(xx_hi, _mm256_setzero_si256());
        let xx_hi2_32 = _mm256_unpackhi_epi16(xx_hi, _mm256_setzero_si256());

        let yy_lo_32 = _mm256_unpacklo_epi16(yy_lo, _mm256_setzero_si256());
        let yy_hi_32 = _mm256_unpackhi_epi16(yy_lo, _mm256_setzero_si256());
        let yy_lo2_32 = _mm256_unpacklo_epi16(yy_hi, _mm256_setzero_si256());
        let yy_hi2_32 = _mm256_unpackhi_epi16(yy_hi, _mm256_setzero_si256());

        let xy_lo_32 = _mm256_unpacklo_epi16(xy_lo, _mm256_setzero_si256());
        let xy_hi_32 = _mm256_unpackhi_epi16(xy_lo, _mm256_setzero_si256());
        let xy_lo2_32 = _mm256_unpacklo_epi16(xy_hi, _mm256_setzero_si256());
        let xy_hi2_32 = _mm256_unpackhi_epi16(xy_hi, _mm256_setzero_si256());

        sum_xx_acc = _mm256_add_epi32(sum_xx_acc, xx_lo_32);
        sum_xx_acc = _mm256_add_epi32(sum_xx_acc, xx_hi_32);
        sum_xx_acc = _mm256_add_epi32(sum_xx_acc, xx_lo2_32);
        sum_xx_acc = _mm256_add_epi32(sum_xx_acc, xx_hi2_32);

        sum_yy_acc = _mm256_add_epi32(sum_yy_acc, yy_lo_32);
        sum_yy_acc = _mm256_add_epi32(sum_yy_acc, yy_hi_32);
        sum_yy_acc = _mm256_add_epi32(sum_yy_acc, yy_lo2_32);
        sum_yy_acc = _mm256_add_epi32(sum_yy_acc, yy_hi2_32);

        sum_xy_acc = _mm256_add_epi32(sum_xy_acc, xy_lo_32);
        sum_xy_acc = _mm256_add_epi32(sum_xy_acc, xy_hi_32);
        sum_xy_acc = _mm256_add_epi32(sum_xy_acc, xy_lo2_32);
        sum_xy_acc = _mm256_add_epi32(sum_xy_acc, xy_hi2_32);
    }

    // Extract and sum SIMD accumulators
    stats.sum_x = hsum_epi32_256(sum_x_acc);
    stats.sum_y = hsum_epi32_256(sum_y_acc);
    stats.sum_xx = hsum_epi32_256(sum_xx_acc);
    stats.sum_yy = hsum_epi32_256(sum_yy_acc);
    stats.sum_xy = hsum_epi32_256(sum_xy_acc);

    stats.count = chunks * 32;

    // Remainder with scalar code
    stats.merge(compute_window_stats_scalar(
        reference,
        distorted,
        start + stats.count,
        end,
    ));
    stats
}

/// SSE2-optimized window statistics computation
#[target_feature(enable = "sse2")]
pub(super) unsafe fn compute_window_stats_sse2(
    reference: &[u8],
    distorted: &[u8],
    start: usize,
    end: usize,
) -> WindowStats {
    use std::arch::x86_64::*;

    let mut stats = WindowStats::default();
    let len = end - start;
    let chunks = len / 16;

    // Accumulators for 4 lanes of 32-bit sums
    let mut sum_x_acc = _mm_setzero_si128();
    let mut sum_y_acc = _mm_setzero_si128();
    let mut sum_xx_acc = _mm_setzero_si128();
    let mut sum_yy_acc = _mm_setzero_si128();
    let mut sum_xy_acc = _mm_setzero_si128();

    // OPTIMIZATION: Calculate safe iteration count once to avoid bounds checks in loop
    let safe_len = reference.len().min(distorted.len());
    let safe_chunks = if start >= safe_len {
        0
    } else {
        ((safe_len - start) / 16).min(chunks)
    };

    for i in 0..safe_chunks {
        let offset = start + i * 16;

        // Load 16 bytes
        let x_vec = _mm_loadu_si128(reference.as_ptr().add(offset) as *const __m128i);
        let y_vec = _mm_loadu_si128(distorted.as_ptr().add(offset) as *const __m128i);

        // Expand to 16-bit
        let x_lo = _mm_unpacklo_epi8(x_vec, _mm_setzero_si128());
        let x_hi = _mm_unpackhi_epi8(x_vec, _mm_setzero_si128());
        let y_lo = _mm_unpacklo_epi8(y_vec, _mm_setzero_si128());
        let y_hi = _mm_unpackhi_epi8(y_vec, _mm_setzero_si128());

        // Convert to 32-bit and accumulate
        let x_lo_32 = _mm_unpacklo_epi16(x_lo, _mm_setzero_si128());
        let x_hi_32 = _mm_unpackhi_epi16(x_lo, _mm_setzero_si128());
        let x_lo2_32 = _mm_unpacklo_epi16(x_hi, _mm_setzero_si128());
        let x_hi2_32 = _mm_unpackhi_epi16(x_hi, _mm_setzero_si128());

        let y_lo_32 = _mm_unpacklo_epi16(y_lo, _mm_setzero_si128());
        let y_hi_32 = _mm_unpackhi_epi16(y_lo, _mm_setzero_si128());
        let y_lo2_32 = _mm_unpacklo_epi16(y_hi, _mm_setzero_si128());
        let y_hi2_32 = _mm_unpackhi_epi16(y_hi, _mm_setzero_si128());

        sum_x_acc = _mm_add_epi32(sum_x_acc, x_lo_32);
        sum_x_acc = _mm_add_epi32(sum_x_acc, x_hi_32);
        sum_x_acc = _mm_add_epi32(sum_x_acc, x_lo2_32);
        sum_x_acc = _mm_add_epi32(sum_x_acc, x_hi2_32);

        sum_y_acc = _mm_add_epi32(sum_y_acc, y_lo_32);
        sum_y_acc = _mm_add_epi32(sum_y_acc, y_hi_32);
        sum_y_acc = _mm_add_epi32(sum_y_acc, y_lo2_32);
        sum_y_acc = _mm_add_epi32(sum_y_acc, y_hi2_32);

        // Compute squares and cross products
        let xx_lo = _mm_mullo_epi16(x_lo, x_lo);
        let xx_hi = _mm_mullo_epi16(x_hi, x_hi);
        let yy_lo = _mm_mullo_epi16(y_lo, y_lo);
        let yy_hi = _mm_mullo_epi16(y_hi, y_hi);
        let xy_lo = _mm_mullo_epi16(x_lo, y_lo);
        let xy_hi = _mm_mullo_epi16(x_hi, y_hi);

        // Unpack to 32-bit and accumulate
        let xx_lo_32 = _mm_unpacklo_epi16(xx_lo, _mm_setzero_si128());
        let xx_hi_32 = _mm_unpackhi_epi16(xx_lo, _mm_setzero_si128());
        let xx_lo2_32 = _mm_unpacklo_epi16(xx_hi, _mm_setzero_si128());
        let xx_hi2_32 = _mm_unpackhi_epi16(xx_hi, _mm_setzero_si128());

        let yy_lo_32 = _mm_unpacklo_epi16(yy_lo, _mm_setzero_si128());
        let yy_hi_32 = _mm_unpackhi_epi16(yy_lo, _mm_setzero_si128());
        let yy_lo2_32 = _mm_unpacklo_epi16(yy_hi, _mm_setzero_si128());
        let yy_hi2_32 = _mm_unpackhi_epi16(yy_hi, _mm_setzero_si128());

        let xy_lo_32 = _mm_unpacklo_epi16(xy_lo, _mm_setzero_si128());
        let xy_hi_32 = _mm_unpackhi_epi16(xy_lo, _mm_setzero_si128());
        let xy_lo2_32 = _mm_unpacklo_epi16(xy_hi, _mm_setzero_si128());
        let xy_hi2_32 = _mm_unpackhi_epi16(xy_hi, _mm_setzero_si128());

        sum_xx_acc = _mm_add_epi32(sum_xx_acc, xx_lo_32);
        sum_xx_acc = _mm_add_epi32(sum_xx_acc, xx_hi_32);
        sum_xx_acc = _mm_add_epi32(sum_xx_acc, xx_lo2_32);
        sum_xx_acc = _mm_add_epi32(sum_xx_acc, xx_hi2_32);

        sum_yy_acc = _mm_add_epi32(sum_yy_acc, yy_lo_32);
        sum_yy_acc = _mm_add_epi32(sum_yy_acc, yy_hi_32);
        sum_yy_acc = _mm_add_epi32(sum_yy_acc, yy_lo2_32);
        sum_yy_acc = _mm_add_epi32(sum_yy_acc, yy_hi2_32);

        sum_xy_acc = _mm_add_epi32(sum_xy_acc, xy_lo_32);
        sum_xy_acc = _mm_add_epi32(sum_xy_acc, xy_hi_32);
        sum_xy_acc = _mm_add_epi32(sum_xy_acc, xy_lo2_32);
        sum_xy_acc = _mm_add_epi32(sum_xy_acc, xy_hi2_32);
    }

    // Extract and sum SIMD accumulators
    stats.sum_x = hsum_epi32_128(sum_x_acc);
    stats.sum_y = hsum_epi32_128(sum_y_acc);
    stats.sum_xx = hsum_epi32_128(sum_xx_acc);
    stats.sum_yy = hsum_epi32_128(sum_yy_acc);
    stats.sum_xy = hsum_epi32_128(sum_xy_acc);

    stats.count = chunks * 16;

    // Remainder with scalar code
    stats.merge(compute_window_stats_scalar(
        reference,
        distorted,
        start + stats.count,
        end,
    ));
    stats
}

/// AVX2-optimized PSNR (Intel Haswell+, AMD Excavator+)
///
/// Uses proper MSE (Mean Squared Error) calculation with SIMD:
/// 1. Compute differences (reference - distorted)
/// 2. Square the differences
/// 3. Accumulate in 32-bit to avoid overflow
/// 4. Sum and divide by pixel count
#[target_feature(enable = "avx2")]
pub(super) unsafe fn psnr_avx2(
    reference: &[u8],
    distorted: &[u8],
    _width: usize,
    _height: usize,
) -> Result<f64> {
    use std::arch::x86_64::*;

    let size = reference.len();

    // Process 32 bytes at a time with AVX2
    let chunks = size / 32;

    // Use 32-bit accumulation to avoid overflow (max diff: 255, max squared: 65025)
    // Accumulator for 4 lanes of 32-bit sums
    let mut mse_lo = _mm256_setzero_si256();
    let mut mse_hi = _mm256_setzero_si256();

    for i in 0..chunks {
        let offset = i * 32;

        // Security: Explicit bounds check to prevent buffer overflow
        // when size is not a multiple of 32
        if offset + 32 > reference.len() || offset + 32 > distorted.len() {
            return Err(bitvue_engine::BitvueError::InvalidData(
                "SIMD buffer overflow: insufficient data for 32-byte read".to_string(),
            ));
        }

        // Load 32 bytes
        let ref_vec = _mm256_loadu_si256(reference.as_ptr().add(offset) as *const __m256i);
        let dist_vec = _mm256_loadu_si256(distorted.as_ptr().add(offset) as *const __m256i);

        // Expand to 16-bit (unsigned to signed conversion with subtraction)
        let ref_lo = _mm256_unpacklo_epi8(ref_vec, _mm256_setzero_si256());
        let ref_hi = _mm256_unpackhi_epi8(ref_vec, _mm256_setzero_si256());
        let dist_lo = _mm256_unpacklo_epi8(dist_vec, _mm256_setzero_si256());
        let dist_hi = _mm256_unpackhi_epi8(dist_vec, _mm256_setzero_si256());

        // Compute differences (16-bit)
        let diff_lo = _mm256_sub_epi16(ref_lo, dist_lo);
        let diff_hi = _mm256_sub_epi16(ref_hi, dist_hi);

        // Square the differences (16-bit * 16-bit = 32-bit)
        let sq_lo = _mm256_mullo_epi16(diff_lo, diff_lo);
        let sq_hi = _mm256_mullo_epi16(diff_hi, diff_hi);

        // Unpack to 32-bit and accumulate
        // Extract low 16 bits of each 32-bit result
        let sq_lo_lo = _mm256_unpacklo_epi16(sq_lo, _mm256_setzero_si256());
        let sq_lo_hi = _mm256_unpackhi_epi16(sq_lo, _mm256_setzero_si256());
        let sq_hi_lo = _mm256_unpacklo_epi16(sq_hi, _mm256_setzero_si256());
        let sq_hi_hi = _mm256_unpackhi_epi16(sq_hi, _mm256_setzero_si256());

        mse_lo = _mm256_add_epi32(mse_lo, sq_lo_lo);
        mse_lo = _mm256_add_epi32(mse_lo, sq_lo_hi);
        mse_hi = _mm256_add_epi32(mse_hi, sq_hi_lo);
        mse_hi = _mm256_add_epi32(mse_hi, sq_hi_hi);
    }

    // Extract and sum all 32-bit values
    let mut mse_array = [0i32; 16];
    _mm256_storeu_si256(mse_array[0..8].as_mut_ptr() as *mut __m256i, mse_lo);
    _mm256_storeu_si256(mse_array[8..16].as_mut_ptr() as *mut __m256i, mse_hi);

    // Lanes widened to u64 here; each lane itself is u32 and can wrap first (#1059).
    let simd_sum: u64 = mse_array.iter().map(|&x| x as u32 as u64).sum();
    // Scalar remainder (< 32 samples), then the PSNR of the exact total.
    let sse = simd_sum + sse_tail(reference, distorted, chunks * 32);
    Ok(psnr_from_sse(sse, size, 255.0))
}

/// AVX-optimized PSNR (Intel Sandy Bridge+, AMD Bulldozer+)
#[target_feature(enable = "avx")]
pub(super) unsafe fn psnr_avx(
    reference: &[u8],
    distorted: &[u8],
    width: usize,
    height: usize,
) -> Result<f64> {
    // For simplicity, fallback to SSE2 for now
    psnr_sse2(reference, distorted, width, height)
}

/// SSE2-optimized PSNR (baseline x86_64)
///
/// Uses proper MSE (Mean Squared Error) calculation with SIMD.
#[target_feature(enable = "sse2")]
pub(super) unsafe fn psnr_sse2(
    reference: &[u8],
    distorted: &[u8],
    _width: usize,
    _height: usize,
) -> Result<f64> {
    use std::arch::x86_64::*;

    let size = reference.len();

    // Process 16 bytes at a time with SSE2
    let chunks = size / 16;

    // Accumulators for 32-bit squared differences
    let mut mse_accum_lo = _mm_setzero_si128();
    let mut mse_accum_hi = _mm_setzero_si128();

    for i in 0..chunks {
        let offset = i * 16;

        // Security: Explicit bounds check to prevent buffer overflow
        // when size is not a multiple of 16
        if offset + 16 > reference.len() || offset + 16 > distorted.len() {
            return Err(bitvue_engine::BitvueError::InvalidData(
                "SIMD buffer overflow: insufficient data for 16-byte read".to_string(),
            ));
        }

        // Load 16 bytes
        let ref_vec = _mm_loadu_si128(reference.as_ptr().add(offset) as *const __m128i);
        let dist_vec = _mm_loadu_si128(distorted.as_ptr().add(offset) as *const __m128i);

        // Expand to 16-bit
        let ref_lo = _mm_unpacklo_epi8(ref_vec, _mm_setzero_si128());
        let ref_hi = _mm_unpackhi_epi8(ref_vec, _mm_setzero_si128());
        let dist_lo = _mm_unpacklo_epi8(dist_vec, _mm_setzero_si128());
        let dist_hi = _mm_unpackhi_epi8(dist_vec, _mm_setzero_si128());

        // Compute differences (16-bit)
        let diff_lo = _mm_sub_epi16(ref_lo, dist_lo);
        let diff_hi = _mm_sub_epi16(ref_hi, dist_hi);

        // Square the differences (16-bit * 16-bit = 32-bit)
        let sq_lo = _mm_mullo_epi16(diff_lo, diff_lo);
        let sq_hi = _mm_mullo_epi16(diff_hi, diff_hi);

        // Unpack to 32-bit and accumulate
        let sq_lo_lo = _mm_unpacklo_epi16(sq_lo, _mm_setzero_si128());
        let sq_lo_hi = _mm_unpackhi_epi16(sq_lo, _mm_setzero_si128());
        let sq_hi_lo = _mm_unpacklo_epi16(sq_hi, _mm_setzero_si128());
        let sq_hi_hi = _mm_unpackhi_epi16(sq_hi, _mm_setzero_si128());

        mse_accum_lo = _mm_add_epi32(mse_accum_lo, sq_lo_lo);
        mse_accum_lo = _mm_add_epi32(mse_accum_lo, sq_lo_hi);
        mse_accum_hi = _mm_add_epi32(mse_accum_hi, sq_hi_lo);
        mse_accum_hi = _mm_add_epi32(mse_accum_hi, sq_hi_hi);
    }

    // Extract and sum all 32-bit values (8 values total)
    let mut mse_array = [0i32; 8];
    _mm_storeu_si128(mse_array[0..4].as_mut_ptr() as *mut __m128i, mse_accum_lo);
    _mm_storeu_si128(mse_array[4..8].as_mut_ptr() as *mut __m128i, mse_accum_hi);

    // Lanes widened to u64 here; each lane itself is u32 and can wrap first (#1059).
    let simd_sum: u64 = mse_array.iter().map(|&x| x as u32 as u64).sum();
    // Scalar remainder (< 16 samples), then the PSNR of the exact total.
    let sse = simd_sum + sse_tail(reference, distorted, chunks * 16);
    Ok(psnr_from_sse(sse, size, 255.0))
}
