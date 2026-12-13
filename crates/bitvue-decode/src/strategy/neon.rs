//! NEON SIMD YUV to RGB conversion implementation for ARM/Apple Silicon
//!
//! 8-bit pictures convert 8 pixels a step with NEON; 10- and 12-bit pictures convert pixel by
//! pixel with the scalar formula (#1034). Every path gives the scalar strategy's bytes exactly.

use super::scalar::yuv_to_rgb_pixel;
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
        let planes = (y_plane, u_plane, v_plane);
        convert_validated(Layout::Yuv420, planes, width, height, rgb, bit_depth)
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

        let planes = (y_plane, u_plane, v_plane);
        convert_validated(Layout::Yuv422, planes, width, height, rgb, bit_depth)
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

        let planes = (y_plane, u_plane, v_plane);
        convert_validated(Layout::Yuv444, planes, width, height, rgb, bit_depth)
    }
}

/// How the chroma planes relate to the luma plane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Layout {
    /// 4:2:0 - one chroma sample per 2x2 luma samples
    Yuv420,
    /// 4:2:2 - one chroma sample per 2 luma samples of a row
    Yuv422,
    /// 4:4:4 - one chroma sample per luma sample
    Yuv444,
}

impl Layout {
    /// Index of the first chroma sample of luma row `y`, and the shift from a luma column to
    /// its chroma column. Chroma rows and columns round up: an odd last column or row has its
    /// own sample (#757).
    #[inline(always)]
    fn chroma_row(self, y: usize, width: usize) -> (usize, u32) {
        match self {
            Layout::Yuv420 => ((y / 2) * width.div_ceil(2), 1),
            Layout::Yuv422 => (y * width.div_ceil(2), 1),
            Layout::Yuv444 => (y * width, 0),
        }
    }
}

/// Converts a call whose plane and output sizes were checked: 8 bits with the NEON kernels,
/// 10 and 12 bits pixel by pixel; any other depth is refused.
fn convert_validated(
    layout: Layout,
    planes: (&[u8], &[u8], &[u8]),
    width: usize,
    height: usize,
    rgb: &mut [u8],
    bit_depth: u8,
) -> ConversionResult<()> {
    match bit_depth {
        8 => {
            // SAFETY: NEON is part of every aarch64 target; the caller checked that `rgb` holds
            // 3 bytes for every luma sample, and every vector load is checked against its plane.
            unsafe {
                match layout {
                    Layout::Yuv420 => {
                        yuv_subsampled_to_rgb_neon_impl::<true>(planes, width, height, rgb)
                    }
                    Layout::Yuv422 => {
                        yuv_subsampled_to_rgb_neon_impl::<false>(planes, width, height, rgb)
                    }
                    Layout::Yuv444 => yuv444_to_rgb_neon_impl(planes, width, height, rgb),
                }
            }
            Ok(())
        }
        10 | 12 => {
            let shift = i32::from(bit_depth - 8);
            convert_high_bit_depth(layout, planes, width, height, rgb, shift);
            Ok(())
        }
        _ => Err(ConversionError::UnsupportedBitDepth(bit_depth)),
    }
}

/// BT.601 conversion of 8 pixels (fixed-point arithmetic with /128):
///
/// - R = Y + (181 * V) >> 7
/// - G = (128Y - 44U - 91V) >> 7
/// - B = Y + (227 * U) >> 7
///
/// `u` and `v` are the raw 8-bit chroma samples of the 8 pixels (centred on 128 here); the
/// result is R, G and B narrowed to 8 bits with saturation (the 0-255 clamp). Always inlined
/// into the row loops, so the coefficient vectors stay hoisted out of them.
///
/// # Safety
/// NEON must be available (it is on every aarch64 target this crate builds for).
#[inline(always)]
unsafe fn bt601_8_pixels_neon(
    y_vec: uint8x8_t,
    u_vec: uint8x8_t,
    v_vec: uint8x8_t,
) -> (uint8x8_t, uint8x8_t, uint8x8_t) {
    let v_coeff: int16x8_t = vdupq_n_s16(181);
    let u_g_coeff: int16x8_t = vdupq_n_s16(44);
    let v_g_coeff: int16x8_t = vdupq_n_s16(91);
    let u_b_coeff: int16x8_t = vdupq_n_s16(227);
    let const_128: int16x8_t = vdupq_n_s16(128);

    // Convert Y to i16 (zero-extend from 8 to 16 bits), U/V to i16 centred on 0
    let y_i16 = vreinterpretq_s16_u16(vmovl_u8(y_vec));
    let u_i16 = vsubq_s16(vreinterpretq_s16_u16(vmovl_u8(u_vec)), const_128);
    let v_i16 = vsubq_s16(vreinterpretq_s16_u16(vmovl_u8(v_vec)), const_128);

    // The products need 32 bits: each half of 4 lanes is widened on its own
    let (r_low, g_low, b_low) = bt601_4_lanes_neon(
        vget_low_s16(y_i16),
        vget_low_s16(u_i16),
        vget_low_s16(v_i16),
        (
            vget_low_s16(v_coeff),
            vget_low_s16(u_g_coeff),
            vget_low_s16(v_g_coeff),
            vget_low_s16(u_b_coeff),
        ),
    );
    let (r_high, g_high, b_high) = bt601_4_lanes_neon(
        vget_high_s16(y_i16),
        vget_high_s16(u_i16),
        vget_high_s16(v_i16),
        (
            vget_high_s16(v_coeff),
            vget_high_s16(u_g_coeff),
            vget_high_s16(v_g_coeff),
            vget_high_s16(u_b_coeff),
        ),
    );

    // Combine low and high halves, narrow back to 8-bit with saturation
    (
        vqmovun_s16(vcombine_s16(r_low, r_high)),
        vqmovun_s16(vcombine_s16(g_low, g_high)),
        vqmovun_s16(vcombine_s16(b_low, b_high)),
    )
}

/// R, G and B of 4 lanes (one half of [`bt601_8_pixels_neon`]); `coeffs` is (V for R, U for
/// G, V for G, U for B).
///
/// # Safety
/// NEON must be available.
#[inline(always)]
unsafe fn bt601_4_lanes_neon(
    y: int16x4_t,
    u: int16x4_t,
    v: int16x4_t,
    coeffs: (int16x4_t, int16x4_t, int16x4_t, int16x4_t),
) -> (int16x4_t, int16x4_t, int16x4_t) {
    let (v_coeff, u_g_coeff, v_g_coeff, u_b_coeff) = coeffs;

    let r = vadd_s16(y, vmovn_s32(vshrq_n_s32(vmull_s16(v, v_coeff), 7)));

    // G = (128Y - 44U - 91V) >> 7: the sum rounded once, as the scalar code does.
    // Rounding 44U and 91V each on its own was off by up to 2 (#841). R and B need no
    // such care: 128Y is a multiple of 128, so Y + (cV >> 7) == (128Y + cV) >> 7.
    let g_wide = vsubq_s32(
        vsubq_s32(vshll_n_s16::<7>(y), vmull_s16(u, u_g_coeff)),
        vmull_s16(v, v_g_coeff),
    );
    let g = vmovn_s32(vshrq_n_s32::<7>(g_wide));

    let b = vadd_s16(y, vmovn_s32(vshrq_n_s32(vmull_s16(u, u_b_coeff), 7)));

    (r, g, b)
}

/// 4 chroma samples, each repeated for the 2 luma pixels it covers:
/// [u0, u1, u2, u3] -> [u0, u0, u1, u1, u2, u2, u3, u3] (the low half of a zip with itself).
///
/// # Safety
/// NEON must be available.
#[inline(always)]
unsafe fn duplicate_chroma_neon(c: uint8x8_t) -> uint8x8_t {
    vzip_u8(c, c).0
}

/// The scalar conversion of `count` pixels from luma index `y_idx`; pixel `i` takes chroma
/// sample `uv_idx + (i >> chroma_shift)` (1 for 4:2:0 / 4:2:2, 0 for 4:4:4). The row tails
/// and the steps the vector loads cannot cover.
#[inline(always)]
fn convert_8bit_pixels_scalar(
    planes: (&[u8], &[u8], &[u8]),
    rgb: &mut [u8],
    (y_idx, uv_idx, count, chroma_shift): (usize, usize, usize, u32),
) {
    let (y_plane, u_plane, v_plane) = planes;
    for i in 0..count {
        let idx = y_idx + i;
        let uv_i = uv_idx + (i >> chroma_shift);

        let y_val = y_plane[idx] as i32;
        let u_val = u_plane[uv_i] as i32 - 128;
        let v_val = v_plane[uv_i] as i32 - 128;

        let (r, g, b) = yuv_to_rgb_pixel(y_val, u_val, v_val);
        rgb[idx * 3] = r;
        rgb[idx * 3 + 1] = g;
        rgb[idx * 3 + 2] = b;
    }
}

/// NEON conversion of an 8-bit 4:2:0 (`HALF_ROWS`) or 4:2:2 picture (chroma halved
/// horizontally; 4:2:0 also vertically), row by row.
///
/// # Safety
/// Caller must ensure:
/// - NEON is available on the CPU
/// - `rgb` holds 3 bytes for every luma sample of the picture
#[target_feature(enable = "neon")]
unsafe fn yuv_subsampled_to_rgb_neon_impl<const HALF_ROWS: bool>(
    planes: (&[u8], &[u8], &[u8]),
    width: usize,
    height: usize,
    rgb: &mut [u8],
) {
    let uv_width = width.div_ceil(2); // an odd last column has its own chroma sample (#757)
    for y in 0..height {
        let uv_row = if HALF_ROWS { y / 2 } else { y } * uv_width;
        convert_subsampled_row_neon(planes, rgb, y * width, uv_row, width);
    }
}

/// One row of a 4:2:0 or 4:2:2 picture (chroma halved horizontally): 8 pixels a step with
/// NEON, in scalar code where the step would read past a plane or the row.
///
/// # Safety
/// NEON must be available; `rgb` holds 3 bytes for every luma sample of the picture.
#[inline(always)]
unsafe fn convert_subsampled_row_neon(
    planes: (&[u8], &[u8], &[u8]),
    rgb: &mut [u8],
    y_row_start: usize,
    uv_row: usize,
    width: usize,
) {
    let (y_plane, u_plane, v_plane) = planes;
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
            // Load 8 Y pixels, 4 U and V pixels (8 bytes read; uv_safe covers all 8) each
            // repeated for 2 pixels
            let y_vec = vld1_u8(y_plane.as_ptr().add(y_idx));
            let u_vec = duplicate_chroma_neon(vld1_u8(u_plane.as_ptr().add(uv_idx)));
            let v_vec = duplicate_chroma_neon(vld1_u8(v_plane.as_ptr().add(uv_idx)));

            let (r, g, b) = bt601_8_pixels_neon(y_vec, u_vec, v_vec);
            store_rgb_interleaved_neon(rgb, y_idx * 3, r, g, b);
        } else {
            // Fallback to scalar for remaining pixels
            convert_8bit_pixels_scalar(planes, rgb, (y_idx, uv_idx, 8.min(width - x), 1));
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
/// - `rgb` holds 3 bytes for every luma sample of the picture
#[target_feature(enable = "neon")]
unsafe fn yuv444_to_rgb_neon_impl(
    planes: (&[u8], &[u8], &[u8]),
    width: usize,
    height: usize,
    rgb: &mut [u8],
) {
    let (y_plane, u_plane, v_plane) = planes;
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

                let (r, g, b) = bt601_8_pixels_neon(y_vec, u_vec, v_vec);
                store_rgb_interleaved_neon(rgb, y_idx * 3, r, g, b);
            } else {
                // Fallback to scalar for remaining pixels
                convert_8bit_pixels_scalar(planes, rgb, (y_idx, y_idx, 8.min(width - x), 0));
            }
        }
    }
}

/// 10- and 12-bit pictures of any layout, pixel by pixel with the scalar formula: each sample
/// is shifted down by `shift` and cut to 8 bits as the scalar code does. NEON is not used
/// here yet (#1034).
fn convert_high_bit_depth(
    layout: Layout,
    planes: (&[u8], &[u8], &[u8]),
    width: usize,
    height: usize,
    rgb: &mut [u8],
    shift: i32,
) {
    match layout {
        Layout::Yuv444 => {
            convert_high_bit_depth_rows::<0>(layout, planes, width, height, rgb, shift)
        }
        _ => convert_high_bit_depth_rows::<1>(layout, planes, width, height, rgb, shift),
    }
}

/// [`convert_high_bit_depth`] for a chroma column shift known at compile time. A row whose
/// samples all lie in their planes is read from row slices; a row that runs past a plane
/// (allowed: the size check counts samples, not bytes) reads each sample with its own check,
/// a missing one as 0.
#[inline(always)]
fn convert_high_bit_depth_rows<const CHROMA_SHIFT: u32>(
    layout: Layout,
    planes: (&[u8], &[u8], &[u8]),
    width: usize,
    height: usize,
    rgb: &mut [u8],
    shift: i32,
) {
    if width == 0 {
        return;
    }
    let (y_plane, u_plane, v_plane) = planes;
    let chroma_width = ((width - 1) >> CHROMA_SHIFT) + 1;
    let sample = |lo: u8, hi: u8| i32::from((u16::from_le_bytes([lo, hi]) >> shift) as u8);
    for y in 0..height {
        let row = y * width;
        let (uv_row, _) = layout.chroma_row(y, width);
        let out = &mut rgb[row * 3..(row + width) * 3];
        let luma = y_plane.get(row * 2..(row + width) * 2);
        let chroma = uv_row * 2..(uv_row + chroma_width) * 2;
        match (luma, u_plane.get(chroma.clone()), v_plane.get(chroma)) {
            (Some(luma), Some(u_row), Some(v_row)) => {
                let (u_row, v_row) = (u_row.as_chunks::<2>().0, v_row.as_chunks::<2>().0);
                let pixels = out.as_chunks_mut::<3>().0.iter_mut();
                for (x, (px, l)) in pixels.zip(luma.as_chunks::<2>().0).enumerate() {
                    let (u, v) = (u_row[x >> CHROMA_SHIFT], v_row[x >> CHROMA_SHIFT]);
                    let (r, g, b) = yuv_to_rgb_pixel(
                        sample(l[0], l[1]),
                        sample(u[0], u[1]) - 128,
                        sample(v[0], v[1]) - 128,
                    );
                    *px = [r, g, b];
                }
            }
            _ => {
                for (x, px) in out.as_chunks_mut::<3>().0.iter_mut().enumerate() {
                    let uv_i = uv_row + (x >> CHROMA_SHIFT);
                    let (r, g, b) = yuv_to_rgb_pixel(
                        read_sample_16bit_shifted(y_plane, row + x, shift),
                        read_sample_16bit_shifted(u_plane, uv_i, shift) - 128,
                        read_sample_16bit_shifted(v_plane, uv_i, shift) - 128,
                    );
                    *px = [r, g, b];
                }
            }
        }
    }
}

/// Store RGB values interleaved (optimized NEON version with vector operations)
///
/// Precondition: offset + 24 <= rgb.len() (caller must validate)
///
/// Kept as byte stores on purpose: one `vst3_u8` measured 13% faster for 4:4:4 but 2-4% slower
/// for 4:2:0 at 1080p (#779), and no path may get slower.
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

/// Read a 16-bit little-endian sample, shift it down by `shift` and cut it to 8 bits like the
/// scalar code's `read_sample`, so a sample above the bit depth converts the same way (#841);
/// a sample whose two bytes are not both in the plane reads as 0.
#[inline]
fn read_sample_16bit_shifted(plane: &[u8], idx: usize, shift: i32) -> i32 {
    let byte_idx = idx * 2;
    if byte_idx + 1 < plane.len() {
        let sample16 = u16::from_le_bytes([plane[byte_idx], plane[byte_idx + 1]]);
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

    /// NEON refuses exactly what the scalar code refuses, with the same error: every plane one
    /// sample short, RGB one byte short, bit depths other than 8/10/12, in all three layouts.
    #[test]
    fn neon_refuses_what_scalar_refuses() {
        let (neon, scalar) = (NeonStrategy::new(), ScalarStrategy::new());
        let (w, h) = (9usize, 3usize);
        for layout in 0..3u8 {
            let chroma = chroma_len(layout, w, h);
            let ok = (w * h, chroma, chroma, w * h * 3);
            let cases = [
                (ok, 8u8),
                ((ok.0 - 1, ok.1, ok.2, ok.3), 8),
                ((ok.0, ok.1 - 1, ok.2, ok.3), 8),
                ((ok.0, ok.1, ok.2 - 1, ok.3), 8),
                ((ok.0, ok.1, ok.2, ok.3 - 1), 8),
                (ok, 9),
                (ok, 16),
                (ok, 0),
            ];
            for ((y, u, v, rgb), depth) in cases {
                let call = |s: &dyn YuvConversionStrategy| {
                    let (yp, up, vp) = (vec![1u8; y], vec![2u8; u], vec![3u8; v]);
                    let mut out = vec![0u8; rgb];
                    let r = match layout {
                        0 => s.convert_yuv420_to_rgb(&yp, &up, &vp, w, h, &mut out, depth),
                        1 => s.convert_yuv422_to_rgb(&yp, &up, &vp, w, h, &mut out, depth),
                        _ => s.convert_yuv444_to_rgb(&yp, &up, &vp, w, h, &mut out, depth),
                    };
                    (format!("{r:?}"), out)
                };
                assert_eq!(
                    call(&neon),
                    call(&scalar),
                    "layout {layout} sizes {:?} depth {depth}",
                    (y, u, v, rgb)
                );
            }
        }
    }

    /// 10- and 12-bit planes only `width * height` bytes long pass the size check (it counts
    /// samples, not bytes): the scalar code reads 0 for the missing half, and NEON must give the
    /// same without reading past the plane (its vector-width check fails and the tail path
    /// reads with bounds checks).
    #[test]
    fn high_bit_depth_planes_of_one_byte_per_sample_convert_like_scalar() {
        let (neon, scalar) = (NeonStrategy::new(), ScalarStrategy::new());
        for depth in [10u8, 12] {
            for layout in 0..3u8 {
                for (width, height) in [(8usize, 1usize), (16, 3), (17, 2), (40, 4)] {
                    let chroma = chroma_len(layout, width, height);
                    let y = exact((0..width * height).map(|i| (i * 37 + 3) as u8).collect());
                    let u = exact((0..chroma).map(|i| (i * 11 + 1) as u8).collect());
                    let v = exact((0..chroma).map(|i| (i * 5 + 200) as u8).collect());
                    let args = (&y[..], &u[..], &v[..]);
                    let want = run(&scalar, layout, args, width, height, depth);
                    let got = run(&neon, layout, args, width, height, depth);
                    assert_eq!(
                        first_difference(&got, &want),
                        None,
                        "layout {layout} {width}x{height} {depth}-bit"
                    );
                }
            }
        }
    }

    /// RGB longer than the picture: the bytes past `width * height * 3` are not written, also
    /// when the last vector step ends exactly at the picture's end.
    #[test]
    fn neon_leaves_the_output_past_the_picture_alone() {
        let neon = NeonStrategy::new();
        for depth in [8u8, 10] {
            for layout in 0..3u8 {
                for (width, height) in [(8usize, 2usize), (16, 1), (13, 3)] {
                    let n = width * height;
                    let bytes = if depth > 8 { 2 } else { 1 };
                    let chroma = chroma_len(layout, width, height);
                    let y = vec![0x40u8; n * bytes];
                    let c = vec![0x20u8; chroma * bytes];
                    let mut out = vec![0xA5u8; n * 3 + 24];
                    match layout {
                        0 => neon.convert_yuv420_to_rgb(&y, &c, &c, width, height, &mut out, depth),
                        1 => neon.convert_yuv422_to_rgb(&y, &c, &c, width, height, &mut out, depth),
                        _ => neon.convert_yuv444_to_rgb(&y, &c, &c, width, height, &mut out, depth),
                    }
                    .unwrap();
                    assert!(
                        out[n * 3..].iter().all(|&b| b == 0xA5),
                        "layout {layout} {width}x{height} {depth}-bit"
                    );
                }
            }
        }
    }

    #[test]
    fn neon_is_available_on_aarch64() {
        assert!(NeonStrategy::new().is_available());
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
