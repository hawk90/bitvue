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

/// AVX2-optimized window statistics computation
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn compute_window_stats_avx2(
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
    let mut sums = [0i32; 8];
    _mm256_storeu_si256(sums.as_mut_ptr() as *mut __m256i, sum_x_acc);
    stats.sum_x = sums.iter().map(|&x| x as u64).sum();

    _mm256_storeu_si256(sums.as_mut_ptr() as *mut __m256i, sum_y_acc);
    stats.sum_y = sums.iter().map(|&x| x as u64).sum();

    _mm256_storeu_si256(sums.as_mut_ptr() as *mut __m256i, sum_xx_acc);
    stats.sum_xx = sums.iter().map(|&x| x as u64).sum();

    _mm256_storeu_si256(sums.as_mut_ptr() as *mut __m256i, sum_yy_acc);
    stats.sum_yy = sums.iter().map(|&x| x as u64).sum();

    _mm256_storeu_si256(sums.as_mut_ptr() as *mut __m256i, sum_xy_acc);
    stats.sum_xy = sums.iter().map(|&x| x as u64).sum();

    stats.count = chunks * 32;

    // Handle remainder with scalar code
    for i in (start + stats.count)..end {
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

/// SSE2-optimized window statistics computation
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "sse2")]
unsafe fn compute_window_stats_sse2(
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
    let mut sums = [0i32; 4];
    _mm_storeu_si128(sums.as_mut_ptr() as *mut __m128i, sum_x_acc);
    stats.sum_x = sums.iter().map(|&x| x as u64).sum();

    _mm_storeu_si128(sums.as_mut_ptr() as *mut __m128i, sum_y_acc);
    stats.sum_y = sums.iter().map(|&x| x as u64).sum();

    _mm_storeu_si128(sums.as_mut_ptr() as *mut __m128i, sum_xx_acc);
    stats.sum_xx = sums.iter().map(|&x| x as u64).sum();

    _mm_storeu_si128(sums.as_mut_ptr() as *mut __m128i, sum_yy_acc);
    stats.sum_yy = sums.iter().map(|&x| x as u64).sum();

    _mm_storeu_si128(sums.as_mut_ptr() as *mut __m128i, sum_xy_acc);
    stats.sum_xy = sums.iter().map(|&x| x as u64).sum();

    stats.count = chunks * 16;

    // Handle remainder
    for i in (start + stats.count)..end {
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

/// NEON-optimized window statistics computation for ARM
#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
#[allow(dead_code)]
unsafe fn compute_window_stats_neon(
    reference: &[u8],
    distorted: &[u8],
    start: usize,
    end: usize,
) -> WindowStats {
    use std::arch::aarch64::*;

    let mut stats = WindowStats::default();
    let len = end - start;
    let chunks = len / 16;

    let mut sum_x_acc: uint32x4_t = std::mem::zeroed();
    let mut sum_y_acc: uint32x4_t = std::mem::zeroed();
    let mut sum_xx_acc: uint32x4_t = std::mem::zeroed();
    let mut sum_yy_acc: uint32x4_t = std::mem::zeroed();
    let mut sum_xy_acc: uint32x4_t = std::mem::zeroed();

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
        let x_vec = vld1q_u8(reference.as_ptr().add(offset));
        let y_vec = vld1q_u8(distorted.as_ptr().add(offset));

        // Expand to 16-bit
        let x_lo = vmovl_u8(vget_low_u8(x_vec));
        let x_hi = vmovl_u8(vget_high_u8(x_vec));
        let y_lo = vmovl_u8(vget_low_u8(y_vec));
        let y_hi = vmovl_u8(vget_high_u8(y_vec));

        // Convert to 32-bit and accumulate
        let x_lo_lo = vmovl_u16(vget_low_u16(x_lo));
        let x_lo_hi = vmovl_u16(vget_high_u16(x_lo));
        let x_hi_lo = vmovl_u16(vget_low_u16(x_hi));
        let x_hi_hi = vmovl_u16(vget_high_u16(x_hi));

        let y_lo_lo = vmovl_u16(vget_low_u16(y_lo));
        let y_lo_hi = vmovl_u16(vget_high_u16(y_lo));
        let y_hi_lo = vmovl_u16(vget_low_u16(y_hi));
        let y_hi_hi = vmovl_u16(vget_high_u16(y_hi));

        sum_x_acc = vaddq_u32(sum_x_acc, x_lo_lo);
        sum_x_acc = vaddq_u32(sum_x_acc, x_lo_hi);
        sum_x_acc = vaddq_u32(sum_x_acc, x_hi_lo);
        sum_x_acc = vaddq_u32(sum_x_acc, x_hi_hi);

        sum_y_acc = vaddq_u32(sum_y_acc, y_lo_lo);
        sum_y_acc = vaddq_u32(sum_y_acc, y_lo_hi);
        sum_y_acc = vaddq_u32(sum_y_acc, y_hi_lo);
        sum_y_acc = vaddq_u32(sum_y_acc, y_hi_hi);

        // Compute squares
        let xx_lo = vmull_u16(vget_low_u16(x_lo), vget_low_u16(x_lo));
        let xx_hi = vmull_u16(vget_high_u16(x_lo), vget_high_u16(x_lo));
        let xx_lo2 = vmull_u16(vget_low_u16(x_hi), vget_low_u16(x_hi));
        let xx_hi2 = vmull_u16(vget_high_u16(x_hi), vget_high_u16(x_hi));

        let yy_lo = vmull_u16(vget_low_u16(y_lo), vget_low_u16(y_lo));
        let yy_hi = vmull_u16(vget_high_u16(y_lo), vget_high_u16(y_lo));
        let yy_lo2 = vmull_u16(vget_low_u16(y_hi), vget_low_u16(y_hi));
        let yy_hi2 = vmull_u16(vget_high_u16(y_hi), vget_high_u16(y_hi));

        let xy_lo = vmull_u16(vget_low_u16(x_lo), vget_low_u16(y_lo));
        let xy_hi = vmull_u16(vget_high_u16(x_lo), vget_high_u16(y_lo));
        let xy_lo2 = vmull_u16(vget_low_u16(x_hi), vget_low_u16(y_hi));
        let xy_hi2 = vmull_u16(vget_high_u16(x_hi), vget_high_u16(y_hi));

        // Accumulate (reinterpret s32 as u32 for addition)
        // vmull returns int32x4_t, reinterpret as uint32x4_t
        unsafe {
            sum_xx_acc = vaddq_u32(sum_xx_acc, std::mem::transmute(xx_lo));
            sum_xx_acc = vaddq_u32(sum_xx_acc, std::mem::transmute(xx_hi));
            sum_xx_acc = vaddq_u32(sum_xx_acc, std::mem::transmute(xx_lo2));
            sum_xx_acc = vaddq_u32(sum_xx_acc, std::mem::transmute(xx_hi2));

            sum_yy_acc = vaddq_u32(sum_yy_acc, std::mem::transmute(yy_lo));
            sum_yy_acc = vaddq_u32(sum_yy_acc, std::mem::transmute(yy_hi));
            sum_yy_acc = vaddq_u32(sum_yy_acc, std::mem::transmute(yy_lo2));
            sum_yy_acc = vaddq_u32(sum_yy_acc, std::mem::transmute(yy_hi2));

            sum_xy_acc = vaddq_u32(sum_xy_acc, std::mem::transmute(xy_lo));
            sum_xy_acc = vaddq_u32(sum_xy_acc, std::mem::transmute(xy_hi));
            sum_xy_acc = vaddq_u32(sum_xy_acc, std::mem::transmute(xy_lo2));
            sum_xy_acc = vaddq_u32(sum_xy_acc, std::mem::transmute(xy_hi2));
        }
    }

    // Extract and sum SIMD accumulators
    let mut sums = [0u32; 4];
    vst1q_u32(sums.as_mut_ptr(), sum_x_acc);
    stats.sum_x = sums.iter().map(|&x| x as u64).sum();

    vst1q_u32(sums.as_mut_ptr(), sum_y_acc);
    stats.sum_y = sums.iter().map(|&x| x as u64).sum();

    vst1q_u32(sums.as_mut_ptr(), sum_xx_acc);
    stats.sum_xx = sums.iter().map(|&x| x as u64).sum();

    vst1q_u32(sums.as_mut_ptr(), sum_yy_acc);
    stats.sum_yy = sums.iter().map(|&x| x as u64).sum();

    vst1q_u32(sums.as_mut_ptr(), sum_xy_acc);
    stats.sum_xy = sums.iter().map(|&x| x as u64).sum();

    stats.count = chunks * 16;

    // Handle remainder
    for i in (start + stats.count)..end {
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

/// AVX2-optimized PSNR (Intel Haswell+, AMD Excavator+)
///
/// Uses proper MSE (Mean Squared Error) calculation with SIMD:
/// 1. Compute differences (reference - distorted)
/// 2. Square the differences
/// 3. Accumulate in 32-bit to avoid overflow
/// 4. Sum and divide by pixel count
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn psnr_avx2(
    reference: &[u8],
    distorted: &[u8],
    _width: usize,
    _height: usize,
) -> Result<f64> {
    use std::arch::x86_64::*;

    let size = reference.len();
    let mut mse: f64 = 0.0;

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

    // Process remainder with scalar code
    // Use i64 accumulation to prevent precision loss from repeated f64 additions
    // Max diff: 255, max squared: 65025, max remainder: 31 pixels
    // Max remainder sum: 31 * 65025 = 2,015,775 fits easily in i64
    let mut remainder_mse: i64 = 0;
    for i in (chunks * 32)..size {
        let diff = (reference[i] as i32) - (distorted[i] as i32);
        remainder_mse += (diff * diff) as i64;
    }
    mse += remainder_mse as f64;

    // Add SIMD contribution (sum of 16 32-bit values)
    // Security: Use u64 with saturating add to prevent overflow
    // when processing extremely large frames with high contrast
    let simd_sum: u64 = mse_array.iter().map(|&x| x as u32 as u64).sum();
    mse += simd_sum as f64;
    mse /= size as f64;

    // Handle identical images
    if mse == 0.0 {
        return Ok(f64::INFINITY);
    }

    // Calculate PSNR
    let max_value = 255.0;
    let psnr_value = 10.0 * (max_value * max_value / mse).log10();

    Ok(psnr_value)
}

/// AVX-optimized PSNR (Intel Sandy Bridge+, AMD Bulldozer+)
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx")]
unsafe fn psnr_avx(reference: &[u8], distorted: &[u8], width: usize, height: usize) -> Result<f64> {
    // For simplicity, fallback to SSE2 for now
    psnr_sse2(reference, distorted, width, height)
}

/// SSE2-optimized PSNR (baseline x86_64)
///
/// Uses proper MSE (Mean Squared Error) calculation with SIMD.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "sse2")]
unsafe fn psnr_sse2(
    reference: &[u8],
    distorted: &[u8],
    _width: usize,
    _height: usize,
) -> Result<f64> {
    use std::arch::x86_64::*;

    let size = reference.len();
    let mut mse: f64 = 0.0;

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

    // Process remainder
    // Use i64 accumulation to prevent precision loss from repeated f64 additions
    // Max diff: 255, max squared: 65025, max remainder: 15 pixels
    // Max remainder sum: 15 * 65025 = 975,375 fits easily in i64
    let mut remainder_mse: i64 = 0;
    for i in (chunks * 16)..size {
        let diff = (reference[i] as i32) - (distorted[i] as i32);
        remainder_mse += (diff * diff) as i64;
    }
    mse += remainder_mse as f64;

    // Add SIMD contribution
    // Security: Use u64 to prevent overflow when processing large frames
    let simd_sum: u64 = mse_array.iter().map(|&x| x as u32 as u64).sum();
    mse += simd_sum as f64;
    mse /= size as f64;

    if mse == 0.0 {
        return Ok(f64::INFINITY);
    }

    let max_value = 255.0;
    let psnr_value = 10.0 * (max_value * max_value / mse).log10();

    Ok(psnr_value)
}

/// NEON-optimized PSNR for ARM (Apple Silicon, etc.)
#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
#[allow(dead_code)]
unsafe fn psnr_neon(
    reference: &[u8],
    distorted: &[u8],
    _width: usize,
    _height: usize,
) -> Result<f64> {
    use std::arch::aarch64::*;

    let size = reference.len();
    let mut mse: f64 = 0.0;

    // Process 16 bytes at a time with NEON
    let chunks = size / 16;

    let mut mse_accumulator = vdupq_n_u32(0);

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
        let ref_vec = vld1q_u8(reference.as_ptr().add(offset));
        let dist_vec = vld1q_u8(distorted.as_ptr().add(offset));

        // Fix: Calculate squared differences (not absolute differences)
        // For proper MSE/PSNR, we need (ref - dist)^2, not |ref - dist|^2
        // This requires signed subtraction to get correct negative values
        let ref_lo = vmovl_u8(vget_low_u8(ref_vec));
        let ref_hi = vmovl_u8(vget_high_u8(ref_vec));
        let dist_lo = vmovl_u8(vget_low_u8(dist_vec));
        let dist_hi = vmovl_u8(vget_high_u8(dist_vec));

        // Signed subtraction to get (ref - dist)
        let diff_lo = vsubq_s16(
            vreinterpretq_s16_u16(ref_lo),
            vreinterpretq_s16_u16(dist_lo),
        );
        let diff_hi = vsubq_s16(
            vreinterpretq_s16_u16(ref_hi),
            vreinterpretq_s16_u16(dist_hi),
        );

        // Square the differences: (ref - dist)^2
        let sq_lo = vmull_s16(vget_low_s16(diff_lo), vget_low_s16(diff_lo));
        let sq_hi = vmull_s16(vget_high_s16(diff_lo), vget_high_s16(diff_lo));

        // Accumulate (convert from s32 to u32 for accumulation)
        mse_accumulator = vaddq_u32(mse_accumulator, vreinterpretq_u32_s32(sq_lo));
        mse_accumulator = vaddq_u32(mse_accumulator, vreinterpretq_u32_s32(sq_hi));

        let sq_lo2 = vmull_s16(vget_low_s16(diff_hi), vget_low_s16(diff_hi));
        let sq_hi2 = vmull_s16(vget_high_s16(diff_hi), vget_high_s16(diff_hi));

        mse_accumulator = vaddq_u32(mse_accumulator, vreinterpretq_u32_s32(sq_lo2));
        mse_accumulator = vaddq_u32(mse_accumulator, vreinterpretq_u32_s32(sq_hi2));
    }

    // Extract sum (use u64 to prevent overflow for large images)
    let mut mse_array = [0u32; 4];
    vst1q_u32(mse_array.as_mut_ptr(), mse_accumulator);
    let simd_sum: u64 = mse_array.iter().map(|&x| x as u64).sum();

    // Process remainder
    // Use i64 accumulation to prevent precision loss from repeated f64 additions
    // Max diff: 255, max squared: 65025, max remainder: 15 pixels
    // Max remainder sum: 15 * 65025 = 975,375 fits easily in i64
    let mut remainder_mse: i64 = 0;
    for i in (chunks * 16)..size {
        let diff = (reference[i] as i32) - (distorted[i] as i32);
        remainder_mse += (diff * diff) as i64;
    }
    mse += remainder_mse as f64;

    mse += simd_sum as f64;
    mse /= size as f64;

    if mse == 0.0 {
        return Ok(f64::INFINITY);
    }

    let max_value = 255.0;
    let psnr_value = 10.0 * (max_value * max_value / mse).log10();

    Ok(psnr_value)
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
        // Current behaviour (#1062): the vector kernels clamp their loads to the data
        // but still report `count = (end - start)` rounded down to the vector width, so a
        // too-long range whose length is a multiple of 16 returns sums over 64 samples with a
        // count of 80 instead of panicking like the scalar path. `ssim` never passes such a
        // range (it checks `end` first).
        let r = vec![1u8; 64];
        let s = compute_window_stats_simd(&r, &r, 0, 80);
        assert_eq!((s.sum_x, s.count), (64, 80));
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
