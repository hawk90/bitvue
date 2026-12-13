//! aarch64 NEON kernels for [`super`]. Each is `unsafe` only because of `#[target_feature]`:
//! the caller must have detected NEON at runtime.

use super::{compute_window_stats_scalar, psnr_from_sse, sse_tail, WindowStats};
use bitvue_engine::Result;

/// Sum of the four u32 lanes, widened to u64.
#[target_feature(enable = "neon")]
unsafe fn hsum_u32x4(v: std::arch::aarch64::uint32x4_t) -> u64 {
    let mut lanes = [0u32; 4];
    std::arch::aarch64::vst1q_u32(lanes.as_mut_ptr(), v);
    lanes.iter().map(|&x| x as u64).sum()
}

/// NEON-optimized window statistics computation for ARM
#[target_feature(enable = "neon")]
pub(super) unsafe fn compute_window_stats_neon(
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
    stats.sum_x = hsum_u32x4(sum_x_acc);
    stats.sum_y = hsum_u32x4(sum_y_acc);
    stats.sum_xx = hsum_u32x4(sum_xx_acc);
    stats.sum_yy = hsum_u32x4(sum_yy_acc);
    stats.sum_xy = hsum_u32x4(sum_xy_acc);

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

/// NEON-optimized PSNR for ARM (Apple Silicon, etc.)
#[target_feature(enable = "neon")]
pub(super) unsafe fn psnr_neon(
    reference: &[u8],
    distorted: &[u8],
    _width: usize,
    _height: usize,
) -> Result<f64> {
    use std::arch::aarch64::*;

    let size = reference.len();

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

    // Lanes widened to u64 here; each lane itself is u32 and can wrap first (#1059).
    let simd_sum = hsum_u32x4(mse_accumulator);
    // Scalar remainder (< 16 samples), then the PSNR of the exact total.
    let sse = simd_sum + sse_tail(reference, distorted, chunks * 16);
    Ok(psnr_from_sse(sse, size, 255.0))
}
