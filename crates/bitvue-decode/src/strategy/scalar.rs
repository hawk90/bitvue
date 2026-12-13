//! Scalar (baseline) YUV to RGB conversion implementation
//!
//! This is the fallback implementation that works on all platforms.
//! It provides correct results without any SIMD acceleration.

use super::{ConversionError, ConversionResult, StrategyCapabilities, YuvConversionStrategy};

/// Scalar strategy - baseline implementation that works everywhere
#[derive(Debug, Clone, Copy)]
pub struct ScalarStrategy;

impl ScalarStrategy {
    pub const fn new() -> Self {
        Self
    }
}

impl Default for ScalarStrategy {
    fn default() -> Self {
        Self::new()
    }
}

impl YuvConversionStrategy for ScalarStrategy {
    fn capabilities(&self) -> StrategyCapabilities {
        StrategyCapabilities::scalar()
    }

    fn name(&self) -> &'static str {
        "Scalar"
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
        // Validate inputs
        self.validate_yuv420_params(y_plane, u_plane, v_plane, width, height, rgb, bit_depth)?;

        // Process in 2x2 blocks for better cache locality and reduced UV lookups
        // YUV420 has 1 UV sample per 2x2 Y samples
        // rounded up: an odd last column has its own chroma sample (#757)
        let uv_width = width.div_ceil(2);

        for block_y in (0..height).step_by(2) {
            for block_x in (0..width).step_by(2) {
                // Read UV sample once for 2x2 block
                let uv_idx = (block_y / 2) * uv_width + (block_x / 2);
                let u_val = read_sample(u_plane, uv_idx, bit_depth);
                let v_val = read_sample(v_plane, uv_idx, bit_depth);

                // Process 2x2 block of Y samples with same UV
                for dy in 0..2 {
                    let y = block_y + dy;
                    if y >= height {
                        break;
                    }

                    for dx in 0..2 {
                        let x = block_x + dx;
                        if x >= width {
                            continue;
                        }

                        let y_idx = y * width + x;
                        let y_val = read_sample(y_plane, y_idx, bit_depth);

                        let (r, g, b) = yuv_to_rgb_pixel_u8(y_val, u_val, v_val);

                        let rgb_idx = y_idx * 3;
                        rgb[rgb_idx] = r;
                        rgb[rgb_idx + 1] = g;
                        rgb[rgb_idx + 2] = b;
                    }
                }
            }
        }

        Ok(())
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

        // Convert pixel by pixel
        for y in 0..height {
            for x in 0..width {
                let y_idx = y * width + x;
                let uv_idx = y * width.div_ceil(2) + (x / 2);

                let y_val = read_sample(y_plane, y_idx, bit_depth);
                let u_val = read_sample(u_plane, uv_idx, bit_depth);
                let v_val = read_sample(v_plane, uv_idx, bit_depth);

                let (r, g, b) = yuv_to_rgb_pixel_u8(y_val, u_val, v_val);

                let rgb_idx = y_idx * 3;
                rgb[rgb_idx] = r;
                rgb[rgb_idx + 1] = g;
                rgb[rgb_idx + 2] = b;
            }
        }

        Ok(())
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

        // Convert pixel by pixel
        for y in 0..height {
            for x in 0..width {
                let idx = y * width + x;

                let y_val = read_sample(y_plane, idx, bit_depth);
                let u_val = read_sample(u_plane, idx, bit_depth);
                let v_val = read_sample(v_plane, idx, bit_depth);

                let (r, g, b) = yuv_to_rgb_pixel_u8(y_val, u_val, v_val);

                let rgb_idx = idx * 3;
                rgb[rgb_idx] = r;
                rgb[rgb_idx + 1] = g;
                rgb[rgb_idx + 2] = b;
            }
        }

        Ok(())
    }
}

/// Read a sample from plane data, handling 8/10/12bit
#[inline]
pub(crate) fn read_sample(plane: &[u8], idx: usize, bit_depth: u8) -> u8 {
    if bit_depth > 8 {
        // 10/12bit: read 16-bit sample and normalize to 8-bit
        let byte_idx = idx * 2;
        if byte_idx + 1 < plane.len() {
            let sample16 = u16::from_le_bytes([plane[byte_idx], plane[byte_idx + 1]]);
            // Normalize to 8-bit by right-shifting
            (sample16 >> (bit_depth - 8)) as u8
        } else {
            0
        }
    } else {
        // 8bit: direct read
        plane.get(idx).copied().unwrap_or(0)
    }
}

/// Convert a single YUV pixel to RGB using BT.601 color space
///
/// Uses integer arithmetic for 20-30% speedup over floating-point.
/// The BT.601 coefficients are expressed as fixed-point with /128:
/// - R = Y + 181/128 * V
/// - G = Y - 44/128 * U - 91/128 * V
/// - B = Y + 227/128 * U
#[inline]
pub(super) fn yuv_to_rgb_pixel(y: i32, u: i32, v: i32) -> (u8, u8, u8) {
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

/// Convert YUV pixel to RGB using integer arithmetic (direct from u8 samples)
///
/// This is a convenience wrapper that takes u8 values directly,
/// subtracting 128 from U and V as needed.
#[inline]
pub(super) fn yuv_to_rgb_pixel_u8(y: u8, u: u8, v: u8) -> (u8, u8, u8) {
    let y_i = y as i32;
    let u_i = (u as i32) - 128; // Center U around 0
    let v_i = (v as i32) - 128; // Center V around 0
    yuv_to_rgb_pixel(y_i, u_i, v_i)
}

// ============================================================================
// Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_scalar_strategy_creation() {
        let strategy = ScalarStrategy::new();
        assert_eq!(strategy.name(), "Scalar");
    }

    #[test]
    fn test_scalar_capabilities() {
        let strategy = ScalarStrategy::new();
        let caps = strategy.capabilities();
        assert_eq!(caps.speedup_factor, 1.0);
        assert!(caps.supports_10bit);
        assert!(caps.supports_12bit);
        assert!(!caps.is_hardware_accelerated);
    }

    #[test]
    fn test_scalar_is_available() {
        let strategy = ScalarStrategy::new();
        assert!(strategy.is_available());
    }

    #[test]
    fn test_read_sample_8bit() {
        let plane = vec![0, 128, 255, 64];
        assert_eq!(read_sample(&plane, 0, 8), 0);
        assert_eq!(read_sample(&plane, 1, 8), 128);
        assert_eq!(read_sample(&plane, 2, 8), 255);
    }

    #[test]
    fn test_read_sample_10bit() {
        // 10-bit value stored as 16-bit LE: 1024 (0x0400)
        // Normalized: 1024 >> (10 - 8) = 1024 >> 2 = 256
        // As u8: 256 % 256 = 0 (wraps to 0)
        let plane = vec![0x00, 0x04, 0x00, 0x08]; // 1024, 2048
        assert_eq!(read_sample(&plane, 0, 10), 0); // 1024 >> 2 = 256 -> 256 as u8 = 0
    }

    #[test]
    fn test_yuv_to_rgb_pixel_black() {
        // Y=0, U=128 (0), V=128 (0) -> black
        let (r, g, b) = yuv_to_rgb_pixel(0, 0, 0);
        assert_eq!((r, g, b), (0, 0, 0));
    }

    #[test]
    fn test_yuv_to_rgb_pixel_white() {
        // Y=255, U=128 (0), V=128 (0) -> white
        let (r, g, b) = yuv_to_rgb_pixel(255, 0, 0);
        assert_eq!((r, g, b), (255, 255, 255));
    }

    #[test]
    fn test_yuv_to_rgb_pixel_red() {
        // Pure red: Y=82, U=90, V=240 (approximately)
        // U centered: 90 - 128 = -38
        // V centered: 240 - 128 = 112
        let (r, g, b) = yuv_to_rgb_pixel(82, -38, 112);
        assert!(r > 200); // High red
        assert!(g < 100); // Low green
        assert!(b < 100); // Low blue
    }

    #[test]
    fn test_yuv420_conversion_basic() {
        let strategy = ScalarStrategy::new();

        // 2x2 frame
        let y_plane = vec![0, 128, 255, 64];
        let u_plane = vec![128, 128];
        let v_plane = vec![128, 128];

        let mut rgb = vec![0u8; 2 * 2 * 3];

        let result =
            strategy.convert_yuv420_to_rgb(&y_plane, &u_plane, &v_plane, 2, 2, &mut rgb, 8);

        assert!(result.is_ok());

        // First pixel (Y=0) should be black
        assert_eq!(rgb[0], 0);
        assert_eq!(rgb[1], 0);
        assert_eq!(rgb[2], 0);
    }

    #[test]
    fn test_yuv420_conversion_invalid_dimensions() {
        let strategy = ScalarStrategy::new();

        let y_plane = vec![0; 100];
        let u_plane = vec![128; 25];
        let v_plane = vec![128; 25];
        let mut rgb = vec![0u8; 300];

        // Wrong dimensions for the data provided
        let result = strategy.convert_yuv420_to_rgb(
            &y_plane, &u_plane, &v_plane, 20, // Too large for y_plane
            20, &mut rgb, 8,
        );

        assert!(result.is_err());
    }

    #[test]
    fn test_yuv420_conversion_insufficient_rgb_buffer() {
        let strategy = ScalarStrategy::new();

        let y_plane = vec![0; 100];
        let u_plane = vec![128; 25];
        let v_plane = vec![128; 25];
        let mut rgb = vec![0u8; 100]; // Too small (need 300)

        let result =
            strategy.convert_yuv420_to_rgb(&y_plane, &u_plane, &v_plane, 10, 10, &mut rgb, 8);

        assert!(result.is_err());
    }

    #[test]
    fn test_yuv420_conversion_unsupported_bit_depth() {
        let strategy = ScalarStrategy::new();

        let y_plane = vec![0; 100];
        let u_plane = vec![128; 25];
        let v_plane = vec![128; 25];
        let mut rgb = vec![0u8; 300];

        let result = strategy.convert_yuv420_to_rgb(
            &y_plane, &u_plane, &v_plane, 10, 10, &mut rgb, 16, // Unsupported bit depth
        );

        assert!(result.is_err());
    }

    #[test]
    fn test_scalar_default() {
        let strategy = ScalarStrategy;
        assert_eq!(strategy.name(), "Scalar");
    }
    /// The BT.601 formula written out independently of `yuv_to_rgb_pixel`: floor division by
    /// 128 in i64, clamped to a byte.
    fn oracle(y: u8, u: u8, v: u8) -> [u8; 3] {
        let (y, u, v) = (i64::from(y), i64::from(u) - 128, i64::from(v) - 128);
        let px = |n: i64| n.div_euclid(128).clamp(0, 255) as u8;
        [
            px(128 * y + 181 * v),
            px(128 * y - 44 * u - 91 * v),
            px(128 * y + 227 * u),
        ]
    }

    #[test]
    fn every_chroma_pair_at_many_lumas_matches_the_written_out_formula() {
        let lumas: Vec<u8> = (0..=255u8)
            .step_by(17)
            .chain([1, 127, 128, 254, 255])
            .collect();
        for &y in &lumas {
            for u in 0..=255u8 {
                for v in 0..=255u8 {
                    let (r, g, b) = yuv_to_rgb_pixel_u8(y, u, v);
                    assert_eq!([r, g, b], oracle(y, u, v), "Y{y} U{u} V{v}");
                }
            }
        }
    }

    #[test]
    fn read_sample_cuts_high_bit_depth_to_its_top_eight_bits() {
        let le = |v: &[u16]| -> Vec<u8> { v.iter().flat_map(|s| s.to_le_bytes()).collect() };
        let plane = le(&[0, 1, 3, 4, 1020, 1023, 4095, 0xFFFF]);
        let ten: Vec<u8> = (0..8).map(|i| read_sample(&plane, i, 10)).collect();
        // >> 2, then the low 8 bits: 0xFFFF >> 2 = 0x3FFF -> 0xFF
        assert_eq!(ten, [0, 0, 0, 1, 255, 255, 0xFF, 0xFF]);
        let twelve: Vec<u8> = (0..8).map(|i| read_sample(&plane, i, 12)).collect();
        assert_eq!(twelve, [0, 0, 0, 0, 63, 63, 255, 0xFF]);
        // an in-range 10-bit sample just above 1023 wraps (1024 >> 2 = 256 -> 0)
        assert_eq!(read_sample(&le(&[1024]), 0, 10), 0);
        // only the first byte of the last sample present: 0, not half a sample
        assert_eq!(read_sample(&[0xFF, 0x03, 0xFF], 1, 10), 0);
        assert_eq!(read_sample(&[0xFF, 0x03], 0, 10), 255);
        // 8 bits past the end reads 0
        assert_eq!(read_sample(&[9, 8], 2, 8), 0);
        assert_eq!(read_sample(&[9, 8], 1, 8), 8);
    }

    /// Convert with `layout` (0 = 4:2:0, 1 = 4:2:2, 2 = 4:4:4) on planes of the given sizes.
    fn convert(
        layout: u8,
        (y, u, v, rgb): (usize, usize, usize, usize),
        width: usize,
        height: usize,
        depth: u8,
    ) -> ConversionResult<()> {
        let s = ScalarStrategy::new();
        let (yp, up, vp) = (vec![0u8; y], vec![128u8; u], vec![128u8; v]);
        let mut out = vec![0u8; rgb];
        match layout {
            0 => s.convert_yuv420_to_rgb(&yp, &up, &vp, width, height, &mut out, depth),
            1 => s.convert_yuv422_to_rgb(&yp, &up, &vp, width, height, &mut out, depth),
            _ => s.convert_yuv444_to_rgb(&yp, &up, &vp, width, height, &mut out, depth),
        }
    }

    #[test]
    fn yuv422_and_444_validate_every_plane_and_the_bit_depth() {
        for (layout, chroma) in [(1u8, 3usize * 3), (2, 5 * 3)] {
            // 5x3: 4:2:2 chroma is 3 wide (rounded up) and full height
            let (w, h, luma) = (5usize, 3usize, 15usize);
            assert!(convert(layout, (luma, chroma, chroma, luma * 3), w, h, 8).is_ok());
            let short = |sizes| match convert(layout, sizes, w, h, 8) {
                Err(ConversionError::PlaneSizeMismatch { expected, actual }) => (expected, actual),
                other => panic!("layout {layout}: {other:?}"),
            };
            assert_eq!(
                short((luma - 1, chroma, chroma, luma * 3)),
                (luma, luma - 1)
            );
            assert_eq!(
                short((luma, chroma - 1, chroma, luma * 3)),
                (chroma, chroma - 1)
            );
            assert_eq!(
                short((luma, chroma, chroma - 1, luma * 3)),
                (chroma, chroma - 1)
            );
            assert_eq!(
                short((luma, chroma, chroma, luma * 3 - 1)),
                (luma * 3, luma * 3 - 1)
            );
            for depth in [0u8, 9, 16] {
                assert!(matches!(
                    convert(layout, (luma * 2, chroma * 2, chroma * 2, luma * 3), w, h, depth),
                    Err(ConversionError::UnsupportedBitDepth(d)) if d == depth
                ));
            }
            // zero area converts nothing
            assert!(convert(layout, (0, 0, 0, 0), 0, 7, 8).is_ok());
        }
    }

    /// 4:2:2 and 4:4:4 multiply the sizes without a check, unlike 4:2:0: an overflowing
    /// size should be `InvalidDimensions` as it is for 4:2:0, but panics in a debug build
    /// (#1033).
    #[test]
    #[ignore = "#1033"]
    fn yuv422_and_444_overflowing_sizes_are_invalid_dimensions() {
        for layout in [1u8, 2] {
            assert!(matches!(
                convert(layout, (0, 0, 0, 0), usize::MAX, 2, 8),
                Err(ConversionError::InvalidDimensions { .. })
            ));
        }
    }

    #[test]
    fn output_past_the_picture_is_left_alone() {
        let s = ScalarStrategy::new();
        for layout in 0..3u8 {
            let (w, h) = (3usize, 3usize);
            let chroma = match layout {
                0 => 4,
                1 => 6,
                _ => 9,
            };
            let (y, c) = (vec![200u8; 9], vec![128u8; chroma]);
            let mut out = vec![0xA5u8; 9 * 3 + 5];
            match layout {
                0 => s.convert_yuv420_to_rgb(&y, &c, &c, w, h, &mut out, 8),
                1 => s.convert_yuv422_to_rgb(&y, &c, &c, w, h, &mut out, 8),
                _ => s.convert_yuv444_to_rgb(&y, &c, &c, w, h, &mut out, 8),
            }
            .unwrap();
            assert!(out[..27].iter().all(|&b| b == 200), "layout {layout}");
            assert!(out[27..].iter().all(|&b| b == 0xA5), "layout {layout}");
        }
    }

    #[test]
    fn yuv420_shares_one_chroma_sample_per_2x2_block_with_odd_edges() {
        // 3x3: chroma 2x2; the last column and row have their own samples (#757)
        let s = ScalarStrategy::new();
        let y = vec![100u8; 9];
        let u = [10u8, 60, 110, 160];
        let v = [250u8, 200, 150, 100];
        let mut out = vec![0u8; 27];
        s.convert_yuv420_to_rgb(&y, &u, &v, 3, 3, &mut out, 8)
            .unwrap();
        for row in 0..3 {
            for col in 0..3 {
                let c = (row / 2) * 2 + col / 2;
                let at = (row * 3 + col) * 3;
                assert_eq!(out[at..at + 3], oracle(100, u[c], v[c]), "({col},{row})");
            }
        }
    }
}
