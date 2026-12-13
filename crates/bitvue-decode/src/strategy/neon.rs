//! NEON SIMD YUV to RGB conversion implementation for ARM/Apple Silicon
//!
//! This implementation uses ARM NEON instructions for 3-4x speedup
//! compared to the scalar baseline.

use super::{ConversionError, ConversionResult, StrategyCapabilities, YuvConversionStrategy};
use std::arch::aarch64::*;

/// NEON strategy - ARM/Apple Silicon SIMD implementation
#[derive(Debug, Clone, Copy)]
pub struct NeonStrategy;

impl NeonStrategy {
    pub const fn new() -> Self {
        Self
    }
}

impl Default for NeonStrategy {
    fn default() -> Self {
        Self::new()
    }
}

impl YuvConversionStrategy for NeonStrategy {
    fn capabilities(&self) -> StrategyCapabilities {
        StrategyCapabilities::neon()
    }

    fn is_available(&self) -> bool {
        std::arch::is_aarch64_feature_detected!("neon")
    }

    fn name(&self) -> &'static str {
        "NEON"
    }

    fn convert_yuv420_to_rgb(
        &self,
        y_plane: &[u8],
        u_plane: &[u8],
        v_plane: &[u8],
        width: usize,
        height: usize,
        rgb: &mut [u8],
        bit_depth: u8,
    ) -> ConversionResult<()> {
        self.validate_yuv420_params(y_plane, u_plane, v_plane, width, height, rgb, bit_depth)?;

        match bit_depth {
            8 => unsafe {
                yuv420_to_rgb_neon_impl(y_plane, u_plane, v_plane, width, height, rgb);
                Ok(())
            },
            10 => unsafe {
                yuv420_to_rgb_neon_impl_10bit(y_plane, u_plane, v_plane, width, height, rgb);
                Ok(())
            },
            12 => unsafe {
                yuv420_to_rgb_neon_impl_12bit(y_plane, u_plane, v_plane, width, height, rgb);
                Ok(())
            },
            _ => Err(ConversionError::UnsupportedBitDepth(bit_depth)),
        }
    }

    fn convert_yuv422_to_rgb(
        &self,
        y_plane: &[u8],
        u_plane: &[u8],
        v_plane: &[u8],
        width: usize,
        height: usize,
        rgb: &mut [u8],
        bit_depth: u8,
    ) -> ConversionResult<()> {
        // Validate inputs - YUV422 has half horizontal chroma resolution
        let y_expected = width * height;
        let uv_expected = width.div_ceil(2) * height;
        let rgb_expected = width * height * 3;

        if y_plane.len() < y_expected {
            return Err(ConversionError::PlaneSizeMismatch {
                expected: y_expected,
                actual: y_plane.len(),
            });
        }

        if u_plane.len() < uv_expected {
            return Err(ConversionError::PlaneSizeMismatch {
                expected: uv_expected,
                actual: u_plane.len(),
            });
        }

        if v_plane.len() < uv_expected {
            return Err(ConversionError::PlaneSizeMismatch {
                expected: uv_expected,
                actual: v_plane.len(),
            });
        }

        if rgb.len() < rgb_expected {
            return Err(ConversionError::PlaneSizeMismatch {
                expected: rgb_expected,
                actual: rgb.len(),
            });
        }

        if !matches!(bit_depth, 8 | 10 | 12) {
            return Err(ConversionError::UnsupportedBitDepth(bit_depth));
        }

        match bit_depth {
            8 => unsafe {
                yuv422_to_rgb_neon_impl(y_plane, u_plane, v_plane, width, height, rgb);
                Ok(())
            },
            10 => unsafe {
                yuv422_to_rgb_neon_impl_10bit(y_plane, u_plane, v_plane, width, height, rgb);
                Ok(())
            },
            12 => unsafe {
                yuv422_to_rgb_neon_impl_12bit(y_plane, u_plane, v_plane, width, height, rgb);
                Ok(())
            },
            _ => Err(ConversionError::UnsupportedBitDepth(bit_depth)),
        }
    }

    fn convert_yuv444_to_rgb(
        &self,
        y_plane: &[u8],
        u_plane: &[u8],
        v_plane: &[u8],
        width: usize,
        height: usize,
        rgb: &mut [u8],
        bit_depth: u8,
    ) -> ConversionResult<()> {
        // Validate inputs - YUV444 has full chroma resolution
        let y_expected = width * height;
        let rgb_expected = width * height * 3;

        if y_plane.len() < y_expected {
            return Err(ConversionError::PlaneSizeMismatch {
                expected: y_expected,
                actual: y_plane.len(),
            });
        }

        if u_plane.len() < y_expected {
            return Err(ConversionError::PlaneSizeMismatch {
                expected: y_expected,
                actual: u_plane.len(),
            });
        }

        if v_plane.len() < y_expected {
            return Err(ConversionError::PlaneSizeMismatch {
                expected: y_expected,
                actual: v_plane.len(),
            });
        }

        if rgb.len() < rgb_expected {
            return Err(ConversionError::PlaneSizeMismatch {
                expected: rgb_expected,
                actual: rgb.len(),
            });
        }

        if !matches!(bit_depth, 8 | 10 | 12) {
            return Err(ConversionError::UnsupportedBitDepth(bit_depth));
        }

        match bit_depth {
            8 => unsafe {
                yuv444_to_rgb_neon_impl(y_plane, u_plane, v_plane, width, height, rgb);
                Ok(())
            },
            10 => unsafe {
                yuv444_to_rgb_neon_impl_10bit(y_plane, u_plane, v_plane, width, height, rgb);
                Ok(())
            },
            12 => unsafe {
                yuv444_to_rgb_neon_impl_12bit(y_plane, u_plane, v_plane, width, height, rgb);
                Ok(())
            },
            _ => Err(ConversionError::UnsupportedBitDepth(bit_depth)),
        }
    }
}

/// NEON implementation of YUV420 to RGB conversion
///
/// # Safety
/// Caller must ensure:
/// - NEON is available on the CPU
/// - All buffers are valid and properly sized
#[target_feature(enable = "neon")]
unsafe fn yuv420_to_rgb_neon_impl(
    y_plane: &[u8],
    u_plane: &[u8],
    v_plane: &[u8],
    width: usize,
    height: usize,
    rgb: &mut [u8],
) {
    let uv_width = width.div_ceil(2); // an odd last column has its own chroma sample (#757)

    // Coefficients for BT.601 color space (fixed-point arithmetic with /128)
    // R = Y + 181/128 * V
    // G = Y - 44/128 * U - 91/128 * V
    // B = Y + 227/128 * U
    //
    // Using vdupq_n_s16 for 16-lane vectors (8-lane versions are vdup_n_s16)
    let v_coeff: int16x8_t = vdupq_n_s16(181);
    let u_g_coeff: int16x8_t = vdupq_n_s16(44);
    let v_g_coeff: int16x8_t = vdupq_n_s16(91);
    let u_b_coeff: int16x8_t = vdupq_n_s16(227);
    let const_128: int16x8_t = vdupq_n_s16(128);

    for y in 0..height {
        let y_row_start = y * width;
        let uv_row = (y / 2) * uv_width;

        for x in (0..width).step_by(8) {
            let y_idx = y_row_start + x;
            let uv_idx = uv_row + (x / 2);

            // Bounds check
            let y_safe = y_idx + 8 <= y_plane.len();
            // vld1_u8 reads 8 chroma bytes though the step uses 4; a step whose 8 bytes would
            // run past the plane end goes to the scalar tail below.
            let uv_safe = uv_idx + 8 <= u_plane.len() && uv_idx + 8 <= v_plane.len();

            // Process 8 pixels at once with NEON
            if x + 8 <= width && y_safe && uv_safe {
                // Load 8 Y pixels as u8
                let y_vec = vld1_u8(y_plane.as_ptr().add(y_idx));

                // Load 4 U and V pixels (8 bytes read; uv_safe covers all 8)
                let u_4 = vld1_u8(u_plane.as_ptr().add(uv_idx));
                let v_4 = vld1_u8(v_plane.as_ptr().add(uv_idx));

                // Duplicate U/V values: [u0, u1, u2, u3] -> [u0, u0, u1, u1, u2, u2, u3, u3]
                // We use vzip to interleave and take the low half
                let u_zipped = vzip_u8(u_4, u_4);
                let v_zipped = vzip_u8(v_4, v_4);

                // vzip_u8 returns uint8x8x2_t - take the first element which has the interleaved values
                let u_vec = u_zipped.0;
                let v_vec = v_zipped.0;

                // Convert Y to i16 (zero-extend from 8 to 16 bits)
                // vmovl_u8 returns int16x8_t (8 lanes)
                let y_i16 = vreinterpretq_s16_u16(vmovl_u8(y_vec));

                // Convert U/V to i16 and subtract 128 (center the chroma values)
                let u_i16 = vsubq_s16(vreinterpretq_s16_u16(vmovl_u8(u_vec)), const_128);
                let v_i16 = vsubq_s16(vreinterpretq_s16_u16(vmovl_u8(v_vec)), const_128);

                // Compute R, G, B using BT.601 coefficients
                // R = Y + (181 * V) >> 7
                // G = Y - ((44 * U) >> 7) - ((91 * V) >> 7)
                // B = Y + (227 * U) >> 7

                // For 8-lane vectors, we need to split into two 4-lane halves
                // Use vget_low/vget_high to split the vectors

                let y_low = vget_low_s16(y_i16);
                let y_high = vget_high_s16(y_i16);
                let u_low = vget_low_s16(u_i16);
                let u_high = vget_high_s16(u_i16);
                let v_low = vget_low_s16(v_i16);
                let v_high = vget_high_s16(v_i16);

                let v_coeff_low = vget_low_s16(v_coeff);
                let v_coeff_high = vget_high_s16(v_coeff);
                let u_g_coeff_low = vget_low_s16(u_g_coeff);
                let u_g_coeff_high = vget_high_s16(u_g_coeff);
                let v_g_coeff_low = vget_low_s16(v_g_coeff);
                let v_g_coeff_high = vget_high_s16(v_g_coeff);
                let u_b_coeff_low = vget_low_s16(u_b_coeff);
                let u_b_coeff_high = vget_high_s16(u_b_coeff);

                // Process low half (first 4 pixels)
                let v_mult_low = vmull_s16(v_low, v_coeff_low);
                let v_scaled_low = vshrq_n_s32(v_mult_low, 7);
                let v_narrow_low = vmovn_s32(v_scaled_low);
                let r_low = vadd_s16(y_low, v_narrow_low);

                // G = (128Y - 44U - 91V) >> 7: the sum rounded once, as the scalar code does.
                // Rounding 44U and 91V each on its own was off by up to 2 (#841). R and B need no
                // such care: 128Y is a multiple of 128, so Y + (cV >> 7) == (128Y + cV) >> 7.
                let g_wide_low = vsubq_s32(
                    vsubq_s32(vshll_n_s16::<7>(y_low), vmull_s16(u_low, u_g_coeff_low)),
                    vmull_s16(v_low, v_g_coeff_low),
                );
                let g_low = vmovn_s32(vshrq_n_s32::<7>(g_wide_low));

                let u_mult_b_low = vmull_s16(u_low, u_b_coeff_low);
                let u_scaled_b_low = vshrq_n_s32(u_mult_b_low, 7);
                let u_narrow_b_low = vmovn_s32(u_scaled_b_low);

                let b_low = vadd_s16(y_low, u_narrow_b_low);

                // Process high half (last 4 pixels)
                let v_mult_high = vmull_s16(v_high, v_coeff_high);
                let v_scaled_high = vshrq_n_s32(v_mult_high, 7);
                let v_narrow_high = vmovn_s32(v_scaled_high);
                let r_high = vadd_s16(y_high, v_narrow_high);

                // G = (128Y - 44U - 91V) >> 7: the sum rounded once, as the scalar code does.
                // Rounding 44U and 91V each on its own was off by up to 2 (#841). R and B need no
                // such care: 128Y is a multiple of 128, so Y + (cV >> 7) == (128Y + cV) >> 7.
                let g_wide_high = vsubq_s32(
                    vsubq_s32(vshll_n_s16::<7>(y_high), vmull_s16(u_high, u_g_coeff_high)),
                    vmull_s16(v_high, v_g_coeff_high),
                );
                let g_high = vmovn_s32(vshrq_n_s32::<7>(g_wide_high));

                let u_mult_b_high = vmull_s16(u_high, u_b_coeff_high);
                let u_scaled_b_high = vshrq_n_s32(u_mult_b_high, 7);
                let u_narrow_b_high = vmovn_s32(u_scaled_b_high);

                let b_high = vadd_s16(y_high, u_narrow_b_high);

                // Combine low and high halves
                let r = vcombine_s16(r_low, r_high);
                let g = vcombine_s16(g_low, g_high);
                let b = vcombine_s16(b_low, b_high);

                // Narrow back to 8-bit with saturation (this handles 0-255 clamping automatically)
                let r_u8 = vqmovun_s16(r);
                let g_u8 = vqmovun_s16(g);
                let b_u8 = vqmovun_s16(b);

                // Store RGB values interleaved
                store_rgb_interleaved_neon(rgb, y_idx * 3, r_u8, g_u8, b_u8);
            } else {
                // Fallback to scalar for remaining pixels
                for i in 0..8.min(width - x) {
                    let idx = y_idx + i;
                    let uv_i = uv_idx + (i / 2);

                    let y_val = y_plane[idx] as i32;
                    let u_val = u_plane[uv_i] as i32 - 128;
                    let v_val = v_plane[uv_i] as i32 - 128;

                    let (r, g, b) = yuv_to_rgb_pixel(y_val, u_val, v_val);
                    rgb[idx * 3] = r;
                    rgb[idx * 3 + 1] = g;
                    rgb[idx * 3 + 2] = b;
                }
            }
        }
    }
}

/// NEON implementation of YUV422 to RGB conversion
///
/// YUV422 has horizontal chroma subsampling (2:1).
/// Each UV sample is shared by 2 horizontal Y samples.
///
/// # Safety
/// Caller must ensure:
/// - NEON is available on the CPU
/// - All buffers are valid and properly sized
#[target_feature(enable = "neon")]
unsafe fn yuv422_to_rgb_neon_impl(
    y_plane: &[u8],
    u_plane: &[u8],
    v_plane: &[u8],
    width: usize,
    height: usize,
    rgb: &mut [u8],
) {
    let uv_width = width.div_ceil(2); // an odd last column has its own chroma sample (#757)

    // Coefficients for BT.601 color space (fixed-point arithmetic with /128)
    let v_coeff: int16x8_t = vdupq_n_s16(181);
    let u_g_coeff: int16x8_t = vdupq_n_s16(44);
    let v_g_coeff: int16x8_t = vdupq_n_s16(91);
    let u_b_coeff: int16x8_t = vdupq_n_s16(227);
    let const_128: int16x8_t = vdupq_n_s16(128);

    for y in 0..height {
        let y_row_start = y * width;
        let uv_row = y * uv_width;

        for x in (0..width).step_by(8) {
            let y_idx = y_row_start + x;
            let uv_idx = uv_row + (x / 2);

            // Bounds check
            let y_safe = y_idx + 8 <= y_plane.len();
            // vld1_u8 reads 8 chroma bytes though the step uses 4; a step whose 8 bytes would
            // run past the plane end goes to the scalar tail below.
            let uv_safe = uv_idx + 8 <= u_plane.len() && uv_idx + 8 <= v_plane.len();

            // Process 8 pixels at once with NEON
            if x + 8 <= width && y_safe && uv_safe {
                // Load 8 Y pixels as u8
                let y_vec = vld1_u8(y_plane.as_ptr().add(y_idx));

                // Load 4 U and V pixels (8 bytes read; uv_safe covers all 8), duplicate to 8
                let u_4 = vld1_u8(u_plane.as_ptr().add(uv_idx));
                let v_4 = vld1_u8(v_plane.as_ptr().add(uv_idx));

                // Duplicate each UV value: [u0, u1, u2, u3] -> [u0, u0, u1, u1, u2, u2, u3, u3]
                let u_zipped = vzip_u8(u_4, u_4);
                let v_zipped = vzip_u8(v_4, v_4);
                let u_vec = u_zipped.0;
                let v_vec = v_zipped.0;

                // Convert to i16 and subtract 128
                let y_i16 = vreinterpretq_s16_u16(vmovl_u8(y_vec));
                let u_i16 = vsubq_s16(vreinterpretq_s16_u16(vmovl_u8(u_vec)), const_128);
                let v_i16 = vsubq_s16(vreinterpretq_s16_u16(vmovl_u8(v_vec)), const_128);

                // Compute R, G, B using BT.601 coefficients
                let y_low = vget_low_s16(y_i16);
                let y_high = vget_high_s16(y_i16);
                let u_low = vget_low_s16(u_i16);
                let u_high = vget_high_s16(u_i16);
                let v_low = vget_low_s16(v_i16);
                let v_high = vget_high_s16(v_i16);

                let v_coeff_low = vget_low_s16(v_coeff);
                let v_coeff_high = vget_high_s16(v_coeff);
                let u_g_coeff_low = vget_low_s16(u_g_coeff);
                let u_g_coeff_high = vget_high_s16(u_g_coeff);
                let v_g_coeff_low = vget_low_s16(v_g_coeff);
                let v_g_coeff_high = vget_high_s16(v_g_coeff);
                let u_b_coeff_low = vget_low_s16(u_b_coeff);
                let u_b_coeff_high = vget_high_s16(u_b_coeff);

                // Process low half
                let v_mult_low = vmull_s16(v_low, v_coeff_low);
                let v_scaled_low = vshrq_n_s32(v_mult_low, 7);
                let v_narrow_low = vmovn_s32(v_scaled_low);
                let r_low = vadd_s16(y_low, v_narrow_low);

                // G = (128Y - 44U - 91V) >> 7: the sum rounded once, as the scalar code does.
                // Rounding 44U and 91V each on its own was off by up to 2 (#841). R and B need no
                // such care: 128Y is a multiple of 128, so Y + (cV >> 7) == (128Y + cV) >> 7.
                let g_wide_low = vsubq_s32(
                    vsubq_s32(vshll_n_s16::<7>(y_low), vmull_s16(u_low, u_g_coeff_low)),
                    vmull_s16(v_low, v_g_coeff_low),
                );
                let g_low = vmovn_s32(vshrq_n_s32::<7>(g_wide_low));

                let u_mult_b_low = vmull_s16(u_low, u_b_coeff_low);
                let u_scaled_b_low = vshrq_n_s32(u_mult_b_low, 7);
                let u_narrow_b_low = vmovn_s32(u_scaled_b_low);

                let b_low = vadd_s16(y_low, u_narrow_b_low);

                // Process high half
                let v_mult_high = vmull_s16(v_high, v_coeff_high);
                let v_scaled_high = vshrq_n_s32(v_mult_high, 7);
                let v_narrow_high = vmovn_s32(v_scaled_high);
                let r_high = vadd_s16(y_high, v_narrow_high);

                // G = (128Y - 44U - 91V) >> 7: the sum rounded once, as the scalar code does.
                // Rounding 44U and 91V each on its own was off by up to 2 (#841). R and B need no
                // such care: 128Y is a multiple of 128, so Y + (cV >> 7) == (128Y + cV) >> 7.
                let g_wide_high = vsubq_s32(
                    vsubq_s32(vshll_n_s16::<7>(y_high), vmull_s16(u_high, u_g_coeff_high)),
                    vmull_s16(v_high, v_g_coeff_high),
                );
                let g_high = vmovn_s32(vshrq_n_s32::<7>(g_wide_high));

                let u_mult_b_high = vmull_s16(u_high, u_b_coeff_high);
                let u_scaled_b_high = vshrq_n_s32(u_mult_b_high, 7);
                let u_narrow_b_high = vmovn_s32(u_scaled_b_high);

                let b_high = vadd_s16(y_high, u_narrow_b_high);

                // Combine and narrow to 8-bit
                let r = vcombine_s16(r_low, r_high);
                let g = vcombine_s16(g_low, g_high);
                let b = vcombine_s16(b_low, b_high);

                let r_u8 = vqmovun_s16(r);
                let g_u8 = vqmovun_s16(g);
                let b_u8 = vqmovun_s16(b);

                store_rgb_interleaved_neon(rgb, y_idx * 3, r_u8, g_u8, b_u8);
            } else {
                // Fallback to scalar for remaining pixels
                for i in 0..8.min(width - x) {
                    let idx = y_idx + i;
                    let uv_i = uv_idx + (i / 2);

                    let y_val = y_plane[idx] as i32;
                    let u_val = u_plane[uv_i] as i32 - 128;
                    let v_val = v_plane[uv_i] as i32 - 128;

                    let (r, g, b) = yuv_to_rgb_pixel(y_val, u_val, v_val);
                    rgb[idx * 3] = r;
                    rgb[idx * 3 + 1] = g;
                    rgb[idx * 3 + 2] = b;
                }
            }
        }
    }
}

/// NEON implementation of YUV444 to RGB conversion
///
/// YUV444 has no chroma subsampling (4:4:4).
/// Each pixel has its own Y, U, and V sample.
///
/// # Safety
/// Caller must ensure:
/// - NEON is available on the CPU
/// - All buffers are valid and properly sized
#[target_feature(enable = "neon")]
unsafe fn yuv444_to_rgb_neon_impl(
    y_plane: &[u8],
    u_plane: &[u8],
    v_plane: &[u8],
    width: usize,
    height: usize,
    rgb: &mut [u8],
) {
    // Coefficients for BT.601 color space (fixed-point arithmetic with /128)
    let v_coeff: int16x8_t = vdupq_n_s16(181);
    let u_g_coeff: int16x8_t = vdupq_n_s16(44);
    let v_g_coeff: int16x8_t = vdupq_n_s16(91);
    let u_b_coeff: int16x8_t = vdupq_n_s16(227);
    let const_128: int16x8_t = vdupq_n_s16(128);

    for y in 0..height {
        let y_row_start = y * width;

        for x in (0..width).step_by(8) {
            let y_idx = y_row_start + x;

            // Bounds check
            let y_safe = y_idx + 8 <= y_plane.len();
            let uv_safe = y_idx + 8 <= u_plane.len() && y_idx + 8 <= v_plane.len();

            // Process 8 pixels at once with NEON
            if x + 8 <= width && y_safe && uv_safe {
                // Load 8 Y, U, and V pixels (no subsampling)
                let y_vec = vld1_u8(y_plane.as_ptr().add(y_idx));
                let u_vec = vld1_u8(u_plane.as_ptr().add(y_idx));
                let v_vec = vld1_u8(v_plane.as_ptr().add(y_idx));

                // Convert to i16 and subtract 128 for U/V
                let y_i16 = vreinterpretq_s16_u16(vmovl_u8(y_vec));
                let u_i16 = vsubq_s16(vreinterpretq_s16_u16(vmovl_u8(u_vec)), const_128);
                let v_i16 = vsubq_s16(vreinterpretq_s16_u16(vmovl_u8(v_vec)), const_128);

                // Compute R, G, B using BT.601 coefficients
                let y_low = vget_low_s16(y_i16);
                let y_high = vget_high_s16(y_i16);
                let u_low = vget_low_s16(u_i16);
                let u_high = vget_high_s16(u_i16);
                let v_low = vget_low_s16(v_i16);
                let v_high = vget_high_s16(v_i16);

                let v_coeff_low = vget_low_s16(v_coeff);
                let v_coeff_high = vget_high_s16(v_coeff);
                let u_g_coeff_low = vget_low_s16(u_g_coeff);
                let u_g_coeff_high = vget_high_s16(u_g_coeff);
                let v_g_coeff_low = vget_low_s16(v_g_coeff);
                let v_g_coeff_high = vget_high_s16(v_g_coeff);
                let u_b_coeff_low = vget_low_s16(u_b_coeff);
                let u_b_coeff_high = vget_high_s16(u_b_coeff);

                // Process low half
                let v_mult_low = vmull_s16(v_low, v_coeff_low);
                let v_scaled_low = vshrq_n_s32(v_mult_low, 7);
                let v_narrow_low = vmovn_s32(v_scaled_low);
                let r_low = vadd_s16(y_low, v_narrow_low);

                // G = (128Y - 44U - 91V) >> 7: the sum rounded once, as the scalar code does.
                // Rounding 44U and 91V each on its own was off by up to 2 (#841). R and B need no
                // such care: 128Y is a multiple of 128, so Y + (cV >> 7) == (128Y + cV) >> 7.
                let g_wide_low = vsubq_s32(
                    vsubq_s32(vshll_n_s16::<7>(y_low), vmull_s16(u_low, u_g_coeff_low)),
                    vmull_s16(v_low, v_g_coeff_low),
                );
                let g_low = vmovn_s32(vshrq_n_s32::<7>(g_wide_low));

                let u_mult_b_low = vmull_s16(u_low, u_b_coeff_low);
                let u_scaled_b_low = vshrq_n_s32(u_mult_b_low, 7);
                let u_narrow_b_low = vmovn_s32(u_scaled_b_low);

                let b_low = vadd_s16(y_low, u_narrow_b_low);

                // Process high half
                let v_mult_high = vmull_s16(v_high, v_coeff_high);
                let v_scaled_high = vshrq_n_s32(v_mult_high, 7);
                let v_narrow_high = vmovn_s32(v_scaled_high);
                let r_high = vadd_s16(y_high, v_narrow_high);

                // G = (128Y - 44U - 91V) >> 7: the sum rounded once, as the scalar code does.
                // Rounding 44U and 91V each on its own was off by up to 2 (#841). R and B need no
                // such care: 128Y is a multiple of 128, so Y + (cV >> 7) == (128Y + cV) >> 7.
                let g_wide_high = vsubq_s32(
                    vsubq_s32(vshll_n_s16::<7>(y_high), vmull_s16(u_high, u_g_coeff_high)),
                    vmull_s16(v_high, v_g_coeff_high),
                );
                let g_high = vmovn_s32(vshrq_n_s32::<7>(g_wide_high));

                let u_mult_b_high = vmull_s16(u_high, u_b_coeff_high);
                let u_scaled_b_high = vshrq_n_s32(u_mult_b_high, 7);
                let u_narrow_b_high = vmovn_s32(u_scaled_b_high);

                let b_high = vadd_s16(y_high, u_narrow_b_high);

                // Combine and narrow to 8-bit
                let r = vcombine_s16(r_low, r_high);
                let g = vcombine_s16(g_low, g_high);
                let b = vcombine_s16(b_low, b_high);

                let r_u8 = vqmovun_s16(r);
                let g_u8 = vqmovun_s16(g);
                let b_u8 = vqmovun_s16(b);

                store_rgb_interleaved_neon(rgb, y_idx * 3, r_u8, g_u8, b_u8);
            } else {
                // Fallback to scalar for remaining pixels
                for i in 0..8.min(width - x) {
                    let idx = y_idx + i;

                    let y_val = y_plane[idx] as i32;
                    let u_val = u_plane[idx] as i32 - 128;
                    let v_val = v_plane[idx] as i32 - 128;

                    let (r, g, b) = yuv_to_rgb_pixel(y_val, u_val, v_val);
                    rgb[idx * 3] = r;
                    rgb[idx * 3 + 1] = g;
                    rgb[idx * 3 + 2] = b;
                }
            }
        }
    }
}

/// NEON implementation of YUV420 to RGB conversion for 10-bit video
///
/// 10-bit video is stored as 16-bit samples that need to be normalized to 8-bit.
///
/// # Safety
/// Caller must ensure:
/// - NEON is available on the CPU
/// - All buffers are valid and properly sized
#[target_feature(enable = "neon")]
unsafe fn yuv420_to_rgb_neon_impl_10bit(
    y_plane: &[u8],
    u_plane: &[u8],
    v_plane: &[u8],
    width: usize,
    height: usize,
    rgb: &mut [u8],
) {
    yuv420_to_rgb_neon_impl_nbit(y_plane, u_plane, v_plane, width, height, rgb, 2);
}

/// NEON implementation of YUV420 to RGB conversion for 12-bit video
///
/// 12-bit video is stored as 16-bit samples that need to be normalized to 8-bit.
///
/// # Safety
/// Caller must ensure:
/// - NEON is available on the CPU
/// - All buffers are valid and properly sized
#[target_feature(enable = "neon")]
unsafe fn yuv420_to_rgb_neon_impl_12bit(
    y_plane: &[u8],
    u_plane: &[u8],
    v_plane: &[u8],
    width: usize,
    height: usize,
    rgb: &mut [u8],
) {
    yuv420_to_rgb_neon_impl_nbit(y_plane, u_plane, v_plane, width, height, rgb, 4);
}

/// Generic NEON implementation of YUV420 to RGB conversion for n-bit video
///
/// Uses scalar fallback for the bit depth normalization since NEON shift
/// intrinsics require compile-time constant shift values.
#[target_feature(enable = "neon")]
unsafe fn yuv420_to_rgb_neon_impl_nbit(
    y_plane: &[u8],
    u_plane: &[u8],
    v_plane: &[u8],
    width: usize,
    height: usize,
    rgb: &mut [u8],
    shift: i32,
) {
    let uv_width = width.div_ceil(2); // an odd last column has its own chroma sample (#757)

    // Coefficients for BT.601 color space (fixed-point arithmetic with /128)
    let _v_coeff: int16x8_t = vdupq_n_s16(181);
    let _u_g_coeff: int16x8_t = vdupq_n_s16(44);
    let _v_g_coeff: int16x8_t = vdupq_n_s16(91);
    let _u_b_coeff: int16x8_t = vdupq_n_s16(227);
    let _const_128: int16x8_t = vdupq_n_s16(128);

    for y in 0..height {
        let y_row_start = y * width;
        let uv_row = (y / 2) * uv_width;

        for x in (0..width).step_by(8) {
            let y_idx = y_row_start + x;
            let uv_idx = uv_row + (x / 2);

            // Bounds check for 16-bit data (2 bytes per sample)
            // Use checked arithmetic to prevent overflow and bypass bounds check
            let y_safe = y_idx
                .checked_mul(2)
                .and_then(|v| v.checked_add(16))
                .is_some_and(|offset| offset <= y_plane.len());
            let uv_safe = uv_idx
                .checked_mul(2)
                .and_then(|v| v.checked_add(8))
                .is_some_and(|offset| offset <= u_plane.len() && offset <= v_plane.len());

            // Process 8 pixels at once with NEON (or scalar fallback)
            if x + 8 <= width && y_safe && uv_safe {
                // Use scalar for 10/12-bit since NEON shift requires compile-time constants
                // This is still faster than processing the entire frame scalar
                for i in 0..8 {
                    let idx = y_idx + i;
                    let uv_i = uv_idx + (i / 2);

                    let y_val = read_sample_16bit_shifted(y_plane, idx, shift);
                    let u_val = read_sample_16bit_shifted(u_plane, uv_i, shift) - 128;
                    let v_val = read_sample_16bit_shifted(v_plane, uv_i, shift) - 128;

                    let (r, g, b) = yuv_to_rgb_pixel(y_val, u_val, v_val);
                    rgb[idx * 3] = r;
                    rgb[idx * 3 + 1] = g;
                    rgb[idx * 3 + 2] = b;
                }
            } else {
                // Fallback to scalar for remaining pixels
                for i in 0..8.min(width - x) {
                    let idx = y_idx + i;
                    let uv_i = uv_idx + (i / 2);

                    let y_val = read_sample_16bit_shifted(y_plane, idx, shift);
                    let u_val = read_sample_16bit_shifted(u_plane, uv_i, shift) - 128;
                    let v_val = read_sample_16bit_shifted(v_plane, uv_i, shift) - 128;

                    let (r, g, b) = yuv_to_rgb_pixel(y_val, u_val, v_val);
                    rgb[idx * 3] = r;
                    rgb[idx * 3 + 1] = g;
                    rgb[idx * 3 + 2] = b;
                }
            }
        }
    }
}

/// NEON implementation of YUV422 to RGB conversion for 10-bit video
///
/// YUV422 has horizontal chroma subsampling (2:1).
/// Each UV sample is shared by 2 horizontal Y samples.
///
/// # Safety
/// Caller must ensure:
/// - NEON is available on the CPU
/// - All buffers are valid and properly sized
#[target_feature(enable = "neon")]
unsafe fn yuv422_to_rgb_neon_impl_10bit(
    y_plane: &[u8],
    u_plane: &[u8],
    v_plane: &[u8],
    width: usize,
    height: usize,
    rgb: &mut [u8],
) {
    yuv422_to_rgb_neon_impl_nbit(y_plane, u_plane, v_plane, width, height, rgb, 2);
}

/// NEON implementation of YUV422 to RGB conversion for 12-bit video
///
/// YUV422 has horizontal chroma subsampling (2:1).
/// Each UV sample is shared by 2 horizontal Y samples.
///
/// # Safety
/// Caller must ensure:
/// - NEON is available on the CPU
/// - All buffers are valid and properly sized
#[target_feature(enable = "neon")]
unsafe fn yuv422_to_rgb_neon_impl_12bit(
    y_plane: &[u8],
    u_plane: &[u8],
    v_plane: &[u8],
    width: usize,
    height: usize,
    rgb: &mut [u8],
) {
    yuv422_to_rgb_neon_impl_nbit(y_plane, u_plane, v_plane, width, height, rgb, 4);
}

/// Generic NEON implementation of YUV422 to RGB conversion for n-bit video
///
/// Uses scalar fallback for the bit depth normalization since NEON shift
/// intrinsics require compile-time constant shift values.
#[target_feature(enable = "neon")]
unsafe fn yuv422_to_rgb_neon_impl_nbit(
    y_plane: &[u8],
    u_plane: &[u8],
    v_plane: &[u8],
    width: usize,
    height: usize,
    rgb: &mut [u8],
    shift: i32,
) {
    let uv_width = width.div_ceil(2); // an odd last column has its own chroma sample (#757)

    for y in 0..height {
        let y_row_start = y * width;
        let uv_row = y * uv_width;

        for x in (0..width).step_by(8) {
            let y_idx = y_row_start + x;
            let uv_idx = uv_row + (x / 2);

            // Bounds check for 16-bit data
            // Use checked arithmetic to prevent overflow and bypass bounds check
            let y_safe = y_idx
                .checked_mul(2)
                .and_then(|v| v.checked_add(16))
                .is_some_and(|offset| offset <= y_plane.len());
            let uv_safe = uv_idx
                .checked_mul(2)
                .and_then(|v| v.checked_add(8))
                .is_some_and(|offset| offset <= u_plane.len() && offset <= v_plane.len());

            // Process 8 pixels at once with NEON (or scalar fallback)
            if x + 8 <= width && y_safe && uv_safe {
                // Use scalar for 10/12-bit since NEON shift requires compile-time constants
                for i in 0..8 {
                    let idx = y_idx + i;
                    let uv_i = uv_idx + (i / 2);

                    let y_val = read_sample_16bit_shifted(y_plane, idx, shift);
                    let u_val = read_sample_16bit_shifted(u_plane, uv_i, shift) - 128;
                    let v_val = read_sample_16bit_shifted(v_plane, uv_i, shift) - 128;

                    let (r, g, b) = yuv_to_rgb_pixel(y_val, u_val, v_val);
                    rgb[idx * 3] = r;
                    rgb[idx * 3 + 1] = g;
                    rgb[idx * 3 + 2] = b;
                }
            } else {
                // Fallback to scalar for remaining pixels
                for i in 0..8.min(width - x) {
                    let idx = y_idx + i;
                    let uv_i = uv_idx + (i / 2);

                    let y_val = read_sample_16bit_shifted(y_plane, idx, shift);
                    let u_val = read_sample_16bit_shifted(u_plane, uv_i, shift) - 128;
                    let v_val = read_sample_16bit_shifted(v_plane, uv_i, shift) - 128;

                    let (r, g, b) = yuv_to_rgb_pixel(y_val, u_val, v_val);
                    rgb[idx * 3] = r;
                    rgb[idx * 3 + 1] = g;
                    rgb[idx * 3 + 2] = b;
                }
            }
        }
    }
}

/// NEON implementation of YUV444 to RGB conversion for 10-bit video
///
/// YUV444 has no chroma subsampling (4:4:4).
/// Each pixel has its own Y, U, and V sample.
///
/// # Safety
/// Caller must ensure:
/// - NEON is available on the CPU
/// - All buffers are valid and properly sized
#[target_feature(enable = "neon")]
unsafe fn yuv444_to_rgb_neon_impl_10bit(
    y_plane: &[u8],
    u_plane: &[u8],
    v_plane: &[u8],
    width: usize,
    height: usize,
    rgb: &mut [u8],
) {
    yuv444_to_rgb_neon_impl_nbit(y_plane, u_plane, v_plane, width, height, rgb, 2);
}

/// NEON implementation of YUV444 to RGB conversion for 12-bit video
///
/// YUV444 has no chroma subsampling (4:4:4).
/// Each pixel has its own Y, U, and V sample.
///
/// # Safety
/// Caller must ensure:
/// - NEON is available on the CPU
/// - All buffers are valid and properly sized
#[target_feature(enable = "neon")]
unsafe fn yuv444_to_rgb_neon_impl_12bit(
    y_plane: &[u8],
    u_plane: &[u8],
    v_plane: &[u8],
    width: usize,
    height: usize,
    rgb: &mut [u8],
) {
    yuv444_to_rgb_neon_impl_nbit(y_plane, u_plane, v_plane, width, height, rgb, 4);
}

/// Generic NEON implementation of YUV444 to RGB conversion for n-bit video
///
/// Uses scalar fallback for the bit depth normalization since NEON shift
/// intrinsics require compile-time constant shift values.
#[target_feature(enable = "neon")]
unsafe fn yuv444_to_rgb_neon_impl_nbit(
    y_plane: &[u8],
    u_plane: &[u8],
    v_plane: &[u8],
    width: usize,
    height: usize,
    rgb: &mut [u8],
    shift: i32,
) {
    for y in 0..height {
        let y_row_start = y * width;

        for x in (0..width).step_by(8) {
            let y_idx = y_row_start + x;

            // Bounds check for 16-bit data (YUV444 has no chroma subsampling)
            // Use checked arithmetic to prevent overflow and bypass bounds check
            let y_safe = y_idx
                .checked_mul(2)
                .and_then(|v| v.checked_add(16))
                .is_some_and(|offset| offset <= y_plane.len());
            let uv_safe = y_idx
                .checked_mul(2)
                .and_then(|v| v.checked_add(16))
                .is_some_and(|offset| offset <= u_plane.len() && offset <= v_plane.len());

            // Process 8 pixels at once with NEON (or scalar fallback)
            if x + 8 <= width && y_safe && uv_safe {
                // Use scalar for 10/12-bit since NEON shift requires compile-time constants
                for i in 0..8 {
                    let idx = y_idx + i;

                    let y_val = read_sample_16bit_shifted(y_plane, idx, shift);
                    let u_val = read_sample_16bit_shifted(u_plane, idx, shift) - 128;
                    let v_val = read_sample_16bit_shifted(v_plane, idx, shift) - 128;

                    let (r, g, b) = yuv_to_rgb_pixel(y_val, u_val, v_val);
                    rgb[idx * 3] = r;
                    rgb[idx * 3 + 1] = g;
                    rgb[idx * 3 + 2] = b;
                }
            } else {
                // Fallback to scalar for remaining pixels
                for i in 0..8.min(width - x) {
                    let idx = y_idx + i;

                    let y_val = read_sample_16bit_shifted(y_plane, idx, shift);
                    let u_val = read_sample_16bit_shifted(u_plane, idx, shift) - 128;
                    let v_val = read_sample_16bit_shifted(v_plane, idx, shift) - 128;

                    let (r, g, b) = yuv_to_rgb_pixel(y_val, u_val, v_val);
                    rgb[idx * 3] = r;
                    rgb[idx * 3 + 1] = g;
                    rgb[idx * 3 + 2] = b;
                }
            }
        }
    }
}

/// Store RGB values interleaved (optimized NEON version with vector operations)
///
/// Precondition: offset + 24 <= rgb.len() (caller must validate)
///
/// Uses NEON vector operations for efficient RGB interleaving:
/// 1. vst1_u8 for fast vector stores to temp buffers
/// 2. Structured arrays for cache-friendly access
/// 3. Direct pointer writes (no bounds check - caller validated)
#[inline]
unsafe fn store_rgb_interleaved_neon(
    rgb: &mut [u8],
    offset: usize,
    r: uint8x8_t,
    g: uint8x8_t,
    b: uint8x8_t,
) {
    // Extract to temporary buffers using fast NEON vector stores
    let r_buf = {
        let mut tmp = [0u8; 8];
        vst1_u8(tmp.as_mut_ptr(), r);
        tmp
    };
    let g_buf = {
        let mut tmp = [0u8; 8];
        vst1_u8(tmp.as_mut_ptr(), g);
        tmp
    };
    let b_buf = {
        let mut tmp = [0u8; 8];
        vst1_u8(tmp.as_mut_ptr(), b);
        tmp
    };

    // Build RGB triplets in arrays for cache-friendly access
    // Pixels 0-3: R0,G0,B0,R1,G1,B1,R2,G2,B2,R3,G3,B3 (12 bytes)
    let rgb_part1 = [
        r_buf[0], g_buf[0], b_buf[0], // Pixel 0
        r_buf[1], g_buf[1], b_buf[1], // Pixel 1
        r_buf[2], g_buf[2], b_buf[2], // Pixel 2
        r_buf[3], g_buf[3], b_buf[3], // Pixel 3
    ];

    // Pixels 4-7: R4,G4,B4,R5,G5,B5,R6,G6,B6,R7,G7,B7 (12 bytes)
    let rgb_part2 = [
        r_buf[4], g_buf[4], b_buf[4], // Pixel 4
        r_buf[5], g_buf[5], b_buf[5], // Pixel 5
        r_buf[6], g_buf[6], b_buf[6], // Pixel 6
        r_buf[7], g_buf[7], b_buf[7], // Pixel 7
    ];

    // Copy to output using pointer arithmetic
    // No bounds check needed - caller validated offset + 24 <= rgb.len()
    let dst = rgb.as_mut_ptr().add(offset);

    // First 12 bytes (pixels 0-3)
    *dst.add(0) = rgb_part1[0];
    *dst.add(1) = rgb_part1[1];
    *dst.add(2) = rgb_part1[2];
    *dst.add(3) = rgb_part1[3];
    *dst.add(4) = rgb_part1[4];
    *dst.add(5) = rgb_part1[5];
    *dst.add(6) = rgb_part1[6];
    *dst.add(7) = rgb_part1[7];
    *dst.add(8) = rgb_part1[8];
    *dst.add(9) = rgb_part1[9];
    *dst.add(10) = rgb_part1[10];
    *dst.add(11) = rgb_part1[11];

    // Last 12 bytes (pixels 4-7)
    *dst.add(12) = rgb_part2[0];
    *dst.add(13) = rgb_part2[1];
    *dst.add(14) = rgb_part2[2];
    *dst.add(15) = rgb_part2[3];
    *dst.add(16) = rgb_part2[4];
    *dst.add(17) = rgb_part2[5];
    *dst.add(18) = rgb_part2[6];
    *dst.add(19) = rgb_part2[7];
    *dst.add(20) = rgb_part2[8];
    *dst.add(21) = rgb_part2[9];
    *dst.add(22) = rgb_part2[10];
    *dst.add(23) = rgb_part2[11];
}

/// Convert a single YUV pixel to RGB using BT.601 color space (scalar fallback)
///
/// Uses integer arithmetic for 20-30% speedup over floating-point.
#[inline]
fn yuv_to_rgb_pixel(y: i32, u: i32, v: i32) -> (u8, u8, u8) {
    // BT.601 conversion with integer arithmetic
    // Scale Y by 128 for fixed-point arithmetic
    let y_scaled = y * 128;

    // R = Y + 181/128 * V -> (Y * 128 + 181 * V) >> 7
    let r = ((y_scaled + 181 * v) >> 7).clamp(0, 255) as u8;

    // G = Y - 44/128 * U - 91/128 * V -> (Y * 128 - 44 * U - 91 * V) >> 7
    let g = ((y_scaled - 44 * u - 91 * v) >> 7).clamp(0, 255) as u8;

    // B = Y + 227/128 * U -> (Y * 128 + 227 * U) >> 7
    let b = ((y_scaled + 227 * u) >> 7).clamp(0, 255) as u8;

    (r, g, b)
}

/// Read a 16-bit sample and normalize to 8-bit
///
/// NOTE: Kept for future high bit-depth support (10-bit, 12-bit video).
/// Currently unused but will be needed when processing >8-bit content.
#[allow(dead_code)]
#[inline]
fn read_sample_16bit(plane: &[u8], idx: usize, bit_depth: u8) -> i32 {
    let byte_idx = idx * 2;
    if byte_idx + 1 < plane.len() {
        let sample16 = u16::from_le_bytes([plane[byte_idx], plane[byte_idx + 1]]);
        // Normalize to 8-bit by right-shifting
        (sample16 >> (bit_depth - 8)) as i32
    } else {
        0
    }
}

/// Read a 16-bit sample and normalize to 8-bit with given shift amount
///
/// NOTE: Kept for future high bit-depth support with custom shift amounts.
/// Currently unused but provides flexibility for different bit-depth formats.
#[allow(dead_code)]
#[inline]
fn read_sample_16bit_shifted(plane: &[u8], idx: usize, shift: i32) -> i32 {
    let byte_idx = idx * 2;
    if byte_idx + 1 < plane.len() {
        let sample16 = u16::from_le_bytes([plane[byte_idx], plane[byte_idx + 1]]);
        // Normalize to 8 bits by right-shifting, then cut to 8 bits like the scalar code's
        // `read_sample`, so a sample above the bit depth converts the same way (#841)
        i32::from((sample16 >> shift) as u8)
    } else {
        0
    }
}

// ============================================================================
// Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_neon_strategy_creation() {
        let strategy = NeonStrategy::new();
        assert_eq!(strategy.name(), "NEON");
    }

    #[test]
    fn test_neon_capabilities() {
        let strategy = NeonStrategy::new();
        let caps = strategy.capabilities();
        assert_eq!(caps.speedup_factor, 3.5);
        assert!(caps.supports_10bit); // 10-bit support added
        assert!(caps.supports_12bit); // 12-bit support added
        assert!(!caps.is_hardware_accelerated);
    }

    #[test]
    fn test_neon_default() {
        let strategy = NeonStrategy;
        assert_eq!(strategy.name(), "NEON");
    }

    #[test]
    fn test_yuv_to_rgb_pixel_black() {
        let (r, g, b) = yuv_to_rgb_pixel(0, 0, 0);
        assert_eq!((r, g, b), (0, 0, 0));
    }

    #[test]
    fn test_yuv_to_rgb_pixel_white() {
        let (r, g, b) = yuv_to_rgb_pixel(255, 0, 0);
        assert_eq!((r, g, b), (255, 255, 255));
    }

    #[test]
    fn test_yuv_to_rgb_pixel_clamping() {
        // Test negative values (U and V below 128)
        // Using integer arithmetic with BT.601 coefficients:
        // R = (0 * 128 + 181 * (-200)) >> 7 = -283 >> 7 = -2 -> 0 (clamped)
        // G = (0 * 128 - 44 * (-200) - 91 * (-200)) >> 7 = 27000 >> 7 = 210
        // B = (0 * 128 + 227 * (-200)) >> 7 = -353 >> 7 = -2 -> 0 (clamped)
        let (r, g, b) = yuv_to_rgb_pixel(0, -200, -200);
        assert_eq!((r, g, b), (0, 210, 0));

        // Test overflow
        // R = (300 * 128 + 181 * 200) >> 7 = 44200 >> 7 = 345 -> 255 (clamped)
        // G = (300 * 128 - 44 * 200 - 91 * 200) >> 7 = 11400 >> 7 = 89
        // B = (300 * 128 + 227 * 200) >> 7 = 49800 >> 7 = 389 -> 255 (clamped)
        let (r, g, b) = yuv_to_rgb_pixel(300, 200, 200);
        assert_eq!((r, g, b), (255, 89, 255));
    }

    // ---- NEON equals scalar, bit for bit (#841) ------------------------------------------------

    use crate::strategy::ScalarStrategy;

    /// Converts `layout` (0 = 4:2:0, 1 = 4:2:2, 2 = 4:4:4) with `s`.
    fn run(
        s: &dyn YuvConversionStrategy,
        layout: u8,
        planes: (&[u8], &[u8], &[u8]),
        width: usize,
        height: usize,
        depth: u8,
    ) -> Vec<u8> {
        let (y, u, v) = planes;
        let mut rgb = vec![0u8; width * height * 3];
        match layout {
            0 => s.convert_yuv420_to_rgb(y, u, v, width, height, &mut rgb, depth),
            1 => s.convert_yuv422_to_rgb(y, u, v, width, height, &mut rgb, depth),
            _ => s.convert_yuv444_to_rgb(y, u, v, width, height, &mut rgb, depth),
        }
        .unwrap();
        rgb
    }

    fn chroma_len(layout: u8, width: usize, height: usize) -> usize {
        match layout {
            0 => width.div_ceil(2) * height.div_ceil(2),
            1 => width.div_ceil(2) * height,
            _ => width * height,
        }
    }

    /// `n` samples of `depth` bits as plane bytes (little-endian 16-bit above 8 bits).
    fn plane(samples: impl Iterator<Item = u16>, depth: u8) -> Vec<u8> {
        samples
            .flat_map(|s| {
                if depth > 8 {
                    s.to_le_bytes().to_vec()
                } else {
                    vec![s as u8]
                }
            })
            .collect()
    }

    /// The first pixel where NEON and scalar differ, as (pixel, neon rgb, scalar rgb).
    fn first_difference<'a>(
        neon: &'a [u8],
        scalar: &'a [u8],
    ) -> Option<(usize, &'a [u8], &'a [u8])> {
        neon.chunks(3)
            .zip(scalar.chunks(3))
            .enumerate()
            .find(|(_, (a, b))| a != b)
            .map(|(i, (a, b))| (i, a, b))
    }

    /// Every pair of chroma values (U, V) at 8 bits, each against luma 0, 128 and 255 (the
    /// clamp at both ends), in all three layouts on a 16x2 picture (vector steps only; the
    /// scalar tails are in the proptest below): this is where per-term rounding of G
    /// (`(44U >> 7) + (91V >> 7)`) parted from the scalar code's one rounding of the sum, by up
    /// to 2.
    #[test]
    fn every_8_bit_chroma_pair_converts_exactly_like_scalar() {
        let (neon, scalar) = (NeonStrategy::new(), ScalarStrategy::new());
        let (width, height) = (16usize, 2usize);
        for layout in 0..3u8 {
            let chroma = chroma_len(layout, width, height);
            for luma in [0u16, 128, 255] {
                let y = vec![luma as u8; width * height];
                let mut pairs = (0..=255u16).flat_map(|u| (0..=255u16).map(move |v| (u, v)));
                loop {
                    let chunk: Vec<_> = pairs.by_ref().take(chroma).collect();
                    if chunk.is_empty() {
                        break;
                    }
                    let u = plane(chunk.iter().map(|p| p.0).cycle().take(chroma), 8);
                    let v = plane(chunk.iter().map(|p| p.1).cycle().take(chroma), 8);
                    let args = (&y[..], &u[..], &v[..]);
                    let want = run(&scalar, layout, args, width, height, 8);
                    let got = run(&neon, layout, args, width, height, 8);
                    assert_eq!(
                        first_difference(&got, &want),
                        None,
                        "layout {layout} {width}x{height} luma {luma}"
                    );
                }
            }
        }
    }

    /// Boundary samples at 10 and 12 bits (0, 1, 255, 256, 511, 512, 1023, 1024, 4095 and the
    /// out-of-range 0xFFFF, which the scalar code cuts to its low 8 bits after the shift):
    /// every combination of luma, U and V converts as the scalar code does.
    #[test]
    fn boundary_high_bit_depth_samples_convert_exactly_like_scalar() {
        let (neon, scalar) = (NeonStrategy::new(), ScalarStrategy::new());
        let edges = [0u16, 1, 255, 256, 511, 512, 1023, 1024, 4095, 0xFFFF];
        let mut triples = Vec::new();
        for &y in &edges {
            for &u in &edges {
                for &v in &edges {
                    triples.push((y, u, v));
                }
            }
        }
        for depth in [10u8, 12] {
            // 4:4:4, one triple per pixel; 1000 pixels as 40x25 (vector steps) and 1000x1
            for (width, height) in [(40usize, 25usize), (1000, 1)] {
                let y = plane(triples.iter().map(|t| t.0), depth);
                let u = plane(triples.iter().map(|t| t.1), depth);
                let v = plane(triples.iter().map(|t| t.2), depth);
                let args = (&y[..], &u[..], &v[..]);
                let want = run(&scalar, 2, args, width, height, depth);
                let got = run(&neon, 2, args, width, height, depth);
                assert_eq!(
                    first_difference(&got, &want),
                    None,
                    "{depth}-bit {width}x{height}"
                );
            }
        }
    }

    /// `bytes` in an allocation of exactly `bytes.len()` (no spare capacity), so a vector load
    /// past the end of the plane leaves the allocation and AddressSanitizer reports it.
    fn exact(bytes: Vec<u8>) -> Box<[u8]> {
        bytes.into_boxed_slice()
    }

    /// Planes allocated to exactly the size the call needs, every 8-aligned width from 8 to 64
    /// and heights 2 and 4, all three layouts: the vector step on the last chroma samples
    /// stays inside the U/V planes (a 4-sample chroma step must not load 8 bytes) and the
    /// output equals the scalar code's.
    #[test]
    fn exactly_sized_planes_convert_like_scalar_without_reading_past_them() {
        let (neon, scalar) = (NeonStrategy::new(), ScalarStrategy::new());
        for layout in 0..3u8 {
            for width in (8usize..=64).step_by(8) {
                for height in [2usize, 4] {
                    let chroma = chroma_len(layout, width, height);
                    let y = exact((0..width * height).map(|i| (i * 7) as u8).collect());
                    let u = exact((0..chroma).map(|i| (i * 13 + 5) as u8).collect());
                    let v = exact((0..chroma).map(|i| (i * 29 + 77) as u8).collect());
                    let args = (&y[..], &u[..], &v[..]);
                    let want = run(&scalar, layout, args, width, height, 8);
                    let got = run(&neon, layout, args, width, height, 8);
                    assert_eq!(
                        first_difference(&got, &want),
                        None,
                        "layout {layout} {width}x{height}"
                    );
                }
            }
        }
    }

    proptest::proptest! {
        #![proptest_config(proptest::prelude::ProptestConfig::with_cases(512))]

        /// Differential: for any size (odd ones and ones below the 8-pixel step included), bit
        /// depth, layout and samples (in range for the depth, or any 16-bit value), NEON's RGB
        /// equals the scalar code's byte for byte.
        #[test]
        fn neon_equals_scalar(
            width in 1usize..=41,
            height in 1usize..=6,
            depth in proptest::sample::select(vec![8u8, 10, 12]),
            layout in 0u8..3,
            full_range in proptest::bool::ANY,
            seed in proptest::num::u64::ANY,
        ) {
            let mut state = seed | 1;
            let mut next = move || {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                let raw = (state >> 24) as u16;
                if full_range || depth == 8 { raw & if depth == 8 { 0xFF } else { 0xFFFF } }
                else { raw & ((1u16 << depth) - 1) }
            };
            let chroma = chroma_len(layout, width, height);
            let y = plane((0..width * height).map(|_| next()), depth);
            let u = plane((0..chroma).map(|_| next()), depth);
            let v = plane((0..chroma).map(|_| next()), depth);
            let args = (&y[..], &u[..], &v[..]);
            let want = run(&ScalarStrategy::new(), layout, args, width, height, depth);
            let got = run(&NeonStrategy::new(), layout, args, width, height, depth);
            proptest::prop_assert_eq!(first_difference(&got, &want), None);
        }

        /// Differential on exactly-sized planes (no spare capacity, so an over-read is outside
        /// the allocation): any size, depth and layout, NEON equals scalar byte for byte.
        #[test]
        fn neon_equals_scalar_on_exactly_sized_planes(
            width in 1usize..=72,
            height in 1usize..=6,
            depth in proptest::sample::select(vec![8u8, 10, 12]),
            layout in 0u8..3,
            seed in proptest::num::u64::ANY,
        ) {
            let mut state = seed | 1;
            let mut next = move || {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                (state >> 24) as u16 & ((1u16 << depth) - 1)
            };
            let chroma = chroma_len(layout, width, height);
            let y = exact(plane((0..width * height).map(|_| next()), depth));
            let u = exact(plane((0..chroma).map(|_| next()), depth));
            let v = exact(plane((0..chroma).map(|_| next()), depth));
            let args = (&y[..], &u[..], &v[..]);
            let want = run(&ScalarStrategy::new(), layout, args, width, height, depth);
            let got = run(&NeonStrategy::new(), layout, args, width, height, depth);
            proptest::prop_assert_eq!(first_difference(&got, &want), None);
        }
    }
}
