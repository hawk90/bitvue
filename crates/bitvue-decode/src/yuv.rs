//! YUV to RGB conversion utilities with SIMD optimization
//!
//! This module provides YUV to RGB conversion using a strategy pattern
//! that automatically selects the best available implementation for the
//! current platform (AVX2, NEON, or scalar fallback).

use crate::decoder::{ChromaFormat, DecodedFrame};
use crate::strategy::{
    best_strategy_type, read_sample, ConversionError as StrategyConversionError, ScalarStrategy,
    StrategyType, YuvConversionStrategy,
};
// Debug logging now uses abseil::vlog!

#[cfg(target_arch = "x86_64")]
use crate::strategy::Avx2Strategy;

#[cfg(target_arch = "aarch64")]
use crate::strategy::NeonStrategy;

// Re-export the strategy module for advanced users who want to
// manually select strategies
pub use crate::strategy;

// ============================================================================
// Constants
// ============================================================================

/// Maximum allowed frame size (8K RGB)
const MAX_FRAME_SIZE: usize = 7680 * 4320 * 3;

// ============================================================================
// Public API
// ============================================================================

/// Converts a decoded YUV frame to RGB with validation and SIMD acceleration
///
/// This function automatically selects the best available conversion strategy
/// for the current platform:
/// - **x86_64**: AVX2 strategy (converts with the scalar code for now, see `strategy/avx2.rs`)
/// - **ARM/Apple Silicon**: NEON (~3.5x speedup)
/// - **Other**: Scalar baseline (1.0x)
///
/// # Arguments
/// * `frame` - The decoded YUV frame to convert
///
/// # Returns
/// A Vec<u8> containing RGB24 data (width * height * 3 bytes)
///
/// # Errors
/// Returns a zero-filled buffer if frame dimensions are invalid or exceed
/// the maximum allowed size.
pub fn yuv_to_rgb(frame: &DecodedFrame) -> Vec<u8> {
    let width = frame.width as usize;
    let height = frame.height as usize;

    let required_size = match rgb_buffer_len(width, height) {
        Ok(size) => size,
        Err(zeroed) => return zeroed,
    };

    let mut rgb = vec![0u8; required_size];

    abseil::vlog!(
        2,
        "Converting {:?} frame to RGB ({}x{}, {}bit, {} bytes)",
        frame.chroma_format,
        width,
        height,
        frame.bit_depth,
        required_size
    );

    convert_frame(frame, width, height, &mut rgb);
    rgb
}

/// The RGB24 size of a `width` x `height` picture, or, when that overflows or exceeds
/// `MAX_FRAME_SIZE` (overflow/DoS guard), the zero-filled buffer `yuv_to_rgb` returns instead.
fn rgb_buffer_len(width: usize, height: usize) -> Result<usize, Vec<u8>> {
    let required_size = match width.checked_mul(height) {
        Some(v) => v,
        None => {
            abseil::vlog!(1, "Frame dimensions overflow: {}x{}", width, height);
            return Err(vec![0; MAX_FRAME_SIZE.min(1920 * 1080 * 3)]);
        }
    };

    let required_size = match required_size.checked_mul(3) {
        Some(v) => v,
        None => {
            abseil::vlog!(1, "Frame size overflow: {}x{}x3", width, height);
            return Err(vec![0; MAX_FRAME_SIZE.min(1920 * 1080 * 3)]);
        }
    };

    if required_size > MAX_FRAME_SIZE {
        abseil::vlog!(
            1,
            "Frame size {}x{} exceeds maximum allowed {}",
            width,
            height,
            MAX_FRAME_SIZE / 3
        );
        return Err(vec![0; MAX_FRAME_SIZE]);
    }
    Ok(required_size)
}

/// Converts `frame` into `rgb` by its chroma format; a missing chroma plane or a failed
/// conversion gives grayscale from luma instead.
fn convert_frame(frame: &DecodedFrame, width: usize, height: usize, rgb: &mut [u8]) {
    let bit_depth = frame.bit_depth;
    let y_plane = &frame.y_plane[..];
    let (layout, format) = match frame.chroma_format {
        ChromaFormat::Monochrome => {
            convert_monochrome(y_plane, width, height, rgb, bit_depth);
            return;
        }
        ChromaFormat::Yuv420 => (Layout::Yuv420, "YUV420"),
        ChromaFormat::Yuv422 => (Layout::Yuv422, "YUV422"),
        ChromaFormat::Yuv444 => (Layout::Yuv444, "YUV444"),
    };
    let planes = (y_plane, frame.u_plane.as_deref(), frame.v_plane.as_deref());
    if let Err(e) = convert_chroma(layout, planes, width, height, rgb, bit_depth) {
        abseil::vlog!(
            1,
            "{} conversion failed: {}, falling back to grayscale",
            format,
            e
        );
        convert_monochrome(y_plane, width, height, rgb, bit_depth);
    }
}

/// Convert monochrome (Y only) to grayscale RGB
fn convert_monochrome(y_plane: &[u8], width: usize, height: usize, rgb: &mut [u8], bit_depth: u8) {
    for i in 0..(width * height) {
        let y_val = read_sample(y_plane, i, bit_depth);
        let rgb_idx = i * 3;
        rgb[rgb_idx] = y_val;
        rgb[rgb_idx + 1] = y_val;
        rgb[rgb_idx + 2] = y_val;
    }
}

/// How the chroma planes of a frame relate to its luma plane.
#[derive(Debug, Clone, Copy)]
enum Layout {
    Yuv420,
    Yuv422,
    Yuv444,
}

/// The strategy `best_strategy_type()` names; one this build does not have (and Metal, not
/// implemented yet, and Auto, which the registry never returns) is the scalar code.
fn best_strategy() -> &'static dyn YuvConversionStrategy {
    match best_strategy_type() {
        #[cfg(target_arch = "x86_64")]
        StrategyType::Avx2 => &Avx2Strategy,
        #[cfg(target_arch = "aarch64")]
        StrategyType::Neon => &NeonStrategy,
        _ => &ScalarStrategy,
    }
}

/// Converts a frame with chroma planes using the best available strategy; a missing U or V
/// plane is an error.
fn convert_chroma(
    layout: Layout,
    (y_plane, u_plane, v_plane): (&[u8], Option<&[u8]>, Option<&[u8]>),
    width: usize,
    height: usize,
    rgb: &mut [u8],
    bit_depth: u8,
) -> Result<(), StrategyConversionError> {
    let u_plane = u_plane.ok_or(StrategyConversionError::MissingUPlane)?;
    let v_plane = v_plane.ok_or(StrategyConversionError::MissingVPlane)?;

    let strategy = best_strategy();
    abseil::vlog!(
        2,
        "Using {} strategy for {:?} conversion ({}x{}, {}bit)",
        strategy.name(),
        layout,
        width,
        height,
        bit_depth
    );

    let (y, u, v) = (y_plane, u_plane, v_plane);
    match layout {
        Layout::Yuv420 => strategy.convert_yuv420_to_rgb(y, u, v, width, height, rgb, bit_depth),
        Layout::Yuv422 => strategy.convert_yuv422_to_rgb(y, u, v, width, height, rgb, bit_depth),
        Layout::Yuv444 => strategy.convert_yuv444_to_rgb(y, u, v, width, height, rgb, bit_depth),
    }
}

/// Converts RGB data to an image::RgbImage
///
/// Takes ownership of the RGB data to avoid unnecessary copying.
/// The image crate requires ownership of the pixel data.
pub fn rgb_to_image(rgb: Vec<u8>, width: u32, height: u32) -> Result<image::RgbImage, String> {
    let data_len = rgb.len();
    image::RgbImage::from_raw(width, height, rgb).ok_or_else(|| {
        format!(
            "Failed to create image from RGB data: width={}, height={}, data_len={}",
            width, height, data_len
        )
    })
}

/// Get the current conversion strategy type
pub fn current_strategy() -> StrategyType {
    strategy::current_strategy_type()
}

/// Get information about available conversion strategies
pub fn available_strategies() -> Vec<(StrategyType, bool, String)> {
    strategy::available_strategies()
}

/// Set a specific conversion strategy (for testing/benchmarking)
pub fn set_strategy(strategy_type: StrategyType) -> Result<(), String> {
    strategy::set_strategy(strategy_type)
}

// ============================================================================
// Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decoder::FrameType;

    #[test]
    fn test_monochrome_conversion() {
        let frame = DecodedFrame {
            width: 2,
            height: 2,
            bit_depth: 8,
            y_plane: vec![0, 128, 255, 64].into_boxed_slice().into(),
            y_stride: 2,
            u_plane: None,
            u_stride: 0,
            v_plane: None,
            v_stride: 0,
            timestamp: 0,
            frame_type: Some(FrameType::Key),
            qp_avg: None,
            chroma_format: ChromaFormat::Monochrome,
        };

        let rgb = yuv_to_rgb(&frame);
        assert_eq!(rgb.len(), 12); // 2x2x3

        // First pixel (Y=0) -> RGB(0,0,0)
        assert_eq!(rgb[0], 0);
        assert_eq!(rgb[1], 0);
        assert_eq!(rgb[2], 0);

        // Second pixel (Y=128)
        assert_eq!(rgb[3], 128);
    }

    #[test]
    fn test_yuv420_conversion_basic() {
        let frame = DecodedFrame {
            width: 2,
            height: 2,
            bit_depth: 8,
            y_plane: vec![0, 128, 255, 64].into_boxed_slice().into(),
            y_stride: 2,
            u_plane: Some(vec![128, 128].into_boxed_slice().into()),
            u_stride: 1,
            v_plane: Some(vec![128, 128].into_boxed_slice().into()),
            v_stride: 1,
            timestamp: 0,
            frame_type: Some(FrameType::Key),
            qp_avg: None,
            chroma_format: ChromaFormat::Yuv420,
        };

        let rgb = yuv_to_rgb(&frame);
        assert_eq!(rgb.len(), 12); // 2x2x3

        // First pixel (Y=0) should be black
        assert_eq!(rgb[0], 0);
        assert_eq!(rgb[1], 0);
        assert_eq!(rgb[2], 0);
    }

    #[test]
    fn test_frame_size_validation() {
        // Test overflow protection
        let huge_frame = DecodedFrame {
            width: 100000, // Would overflow without protection
            height: 100000,
            bit_depth: 8,
            y_plane: vec![0; 100].into_boxed_slice().into(),
            y_stride: 10,
            u_plane: None,
            u_stride: 0,
            v_plane: None,
            v_stride: 0,
            timestamp: 0,
            frame_type: Some(FrameType::Key),
            qp_avg: None,
            chroma_format: ChromaFormat::Monochrome,
        };

        let rgb = yuv_to_rgb(&huge_frame);
        // Should return safe default instead of panicking
        assert!(!rgb.is_empty());
        assert!(rgb.len() <= MAX_FRAME_SIZE);
    }

    #[test]
    fn test_current_strategy() {
        let strategy = current_strategy();
        // Should return a valid strategy type
        match strategy {
            StrategyType::Scalar
            | StrategyType::Avx2
            | StrategyType::Neon
            | StrategyType::Metal => {
                // Valid
            }
            StrategyType::Auto => panic!("Auto should not be returned by current_strategy"),
        }
    }

    #[test]
    fn test_available_strategies() {
        let strategies = available_strategies();
        // Should always have at least Scalar
        assert!(!strategies.is_empty());
        assert!(strategies
            .iter()
            .any(|(t, _, _)| *t == StrategyType::Scalar));
    }

    #[test]
    fn test_set_strategy_scalar() {
        // The global registry has chosen by now (or chooses here); a later Scalar is accepted
        // but changes nothing (#1057), and Auto does not re-detect either.
        let before = current_strategy();
        assert_ne!(before, StrategyType::Auto);
        assert_eq!(set_strategy(StrategyType::Scalar), Ok(()));
        assert_eq!(current_strategy(), before);
        assert_eq!(set_strategy(StrategyType::Auto), Ok(()));
        assert_eq!(current_strategy(), before);
    }

    #[test]
    fn test_yuv420_missing_u_plane() {
        let frame = DecodedFrame {
            width: 2,
            height: 2,
            bit_depth: 8,
            y_plane: vec![0, 128, 255, 64].into_boxed_slice().into(),
            y_stride: 2,
            u_plane: None, // Missing
            u_stride: 0,
            v_plane: Some(vec![128, 128].into_boxed_slice().into()),
            v_stride: 1,
            timestamp: 0,
            frame_type: Some(FrameType::Key),
            qp_avg: None,
            chroma_format: ChromaFormat::Yuv420,
        };

        // Should fall back to grayscale
        let rgb = yuv_to_rgb(&frame);
        assert_eq!(rgb.len(), 12);
    }

    #[test]
    fn test_yuv422_conversion() {
        let frame = DecodedFrame {
            width: 4,
            height: 2,
            bit_depth: 8,
            y_plane: vec![0; 8].into_boxed_slice().into(),
            y_stride: 4,
            u_plane: Some(vec![128; 4].into_boxed_slice().into()),
            u_stride: 2,
            v_plane: Some(vec![128; 4].into_boxed_slice().into()),
            v_stride: 2,
            timestamp: 0,
            frame_type: Some(FrameType::Key),
            qp_avg: None,
            chroma_format: ChromaFormat::Yuv422,
        };

        let rgb = yuv_to_rgb(&frame);
        assert_eq!(rgb.len(), 4 * 2 * 3);
    }

    #[test]
    fn test_yuv444_conversion() {
        let frame = DecodedFrame {
            width: 2,
            height: 2,
            bit_depth: 8,
            y_plane: vec![0; 4].into_boxed_slice().into(),
            y_stride: 2,
            u_plane: Some(vec![128; 4].into_boxed_slice().into()),
            u_stride: 2,
            v_plane: Some(vec![128; 4].into_boxed_slice().into()),
            v_stride: 2,
            timestamp: 0,
            frame_type: Some(FrameType::Key),
            qp_avg: None,
            chroma_format: ChromaFormat::Yuv444,
        };

        let rgb = yuv_to_rgb(&frame);
        assert_eq!(rgb.len(), 2 * 2 * 3);
    }
    fn frame_of(
        width: u32,
        height: u32,
        bit_depth: u8,
        chroma_format: ChromaFormat,
        planes: (Vec<u8>, Option<Vec<u8>>, Option<Vec<u8>>),
    ) -> DecodedFrame {
        let (y, u, v) = planes;
        DecodedFrame {
            width,
            height,
            bit_depth,
            y_plane: y.into_boxed_slice().into(),
            y_stride: width as usize,
            u_plane: u.map(|p| p.into_boxed_slice().into()),
            u_stride: 0,
            v_plane: v.map(|p| p.into_boxed_slice().into()),
            v_stride: 0,
            timestamp: 0,
            frame_type: None,
            qp_avg: None,
            chroma_format,
        }
    }

    #[test]
    fn rgb_buffer_len_at_its_limits() {
        // exactly 8K is allowed, one pixel more is the zeroed 8K buffer
        assert_eq!(rgb_buffer_len(7680, 4320), Ok(MAX_FRAME_SIZE));
        assert_eq!(
            rgb_buffer_len(7680 * 4320 + 1, 1),
            Err(vec![0; MAX_FRAME_SIZE])
        );
        // width * height overflows: a zeroed 1080p buffer
        assert_eq!(rgb_buffer_len(usize::MAX, 2), Err(vec![0; 1920 * 1080 * 3]));
        // width * height fits, * 3 does not (the largest u32 frame): the same
        let max = u32::MAX as usize;
        assert_eq!(rgb_buffer_len(max, max), Err(vec![0; 1920 * 1080 * 3]));
        // zero area is an empty picture, not an error
        assert_eq!(rgb_buffer_len(0, 1080), Ok(0));
        assert_eq!(rgb_buffer_len(1920, 0), Ok(0));
    }

    #[test]
    fn a_zero_sized_frame_converts_to_nothing() {
        for format in [
            ChromaFormat::Monochrome,
            ChromaFormat::Yuv420,
            ChromaFormat::Yuv422,
            ChromaFormat::Yuv444,
        ] {
            let f = frame_of(0, 4, 8, format, (vec![], Some(vec![]), Some(vec![])));
            assert!(yuv_to_rgb(&f).is_empty(), "{format:?}");
        }
    }

    #[test]
    fn a_missing_v_plane_alone_also_falls_back_to_grey() {
        let y = vec![10u8, 90, 170, 250];
        let grey: Vec<u8> = y.iter().flat_map(|&s| [s; 3]).collect();
        for format in [
            ChromaFormat::Yuv420,
            ChromaFormat::Yuv422,
            ChromaFormat::Yuv444,
        ] {
            let f = frame_of(2, 2, 8, format, (y.clone(), Some(vec![0; 4]), None));
            assert_eq!(yuv_to_rgb(&f), grey, "{format:?}");
        }
    }

    #[test]
    fn a_conversion_the_strategy_refuses_falls_back_to_grey() {
        // chroma planes too short for the frame: grey from luma, not garbage or a panic
        let y = vec![30u8, 60, 90, 120, 150, 180];
        let grey: Vec<u8> = y.iter().flat_map(|&s| [s; 3]).collect();
        for format in [
            ChromaFormat::Yuv420,
            ChromaFormat::Yuv422,
            ChromaFormat::Yuv444,
        ] {
            let f = frame_of(3, 2, 8, format, (y.clone(), Some(vec![255]), Some(vec![0])));
            assert_eq!(yuv_to_rgb(&f), grey, "{format:?}");
        }
    }

    #[test]
    fn bit_depths_the_strategies_refuse_come_out_grey_from_the_top_eight_bits() {
        // 16 bit: the strategies refuse it, the grey fallback shifts by 8
        let le = |v: &[u16]| -> Vec<u8> { v.iter().flat_map(|s| s.to_le_bytes()).collect() };
        let y = le(&[0x0000, 0x80FF, 0xFFFF, 0x1234]);
        let chroma = Some(le(&[0x8000; 4]));
        let f = frame_of(
            2,
            2,
            16,
            ChromaFormat::Yuv444,
            (y.clone(), chroma.clone(), chroma),
        );
        let tops = [0x00u8, 0x80, 0xFF, 0x12];
        let grey: Vec<u8> = tops.iter().flat_map(|&s| [s; 3]).collect();
        assert_eq!(yuv_to_rgb(&f), grey);
        let f = frame_of(2, 2, 16, ChromaFormat::Monochrome, (y, None, None));
        assert_eq!(yuv_to_rgb(&f), grey);
        // 9 bit: >> 1, low 8 bits kept (an out-of-range 0x200 wraps to 0)
        let f = frame_of(
            2,
            1,
            9,
            ChromaFormat::Monochrome,
            (le(&[0x1FF, 0x200]), None, None),
        );
        assert_eq!(yuv_to_rgb(&f), vec![0xFF, 0xFF, 0xFF, 0, 0, 0]);
    }

    #[test]
    fn a_short_luma_plane_reads_as_black_past_its_end() {
        // monochrome does not validate: missing samples are 0
        let f = frame_of(
            2,
            2,
            8,
            ChromaFormat::Monochrome,
            (vec![200, 100], None, None),
        );
        assert_eq!(
            yuv_to_rgb(&f),
            vec![200, 200, 200, 100, 100, 100, 0, 0, 0, 0, 0, 0]
        );
        // 10 bit: a sample whose second byte is missing is 0 too
        let f = frame_of(
            2,
            1,
            10,
            ChromaFormat::Monochrome,
            (vec![0xFF, 0x03, 0xFF], None, None),
        );
        assert_eq!(yuv_to_rgb(&f), vec![255, 255, 255, 0, 0, 0]);
    }

    /// The planes of a `DecodedFrame` are packed (`plane_utils::extract_plane` drops the
    /// decoder's padding), so `yuv_to_rgb` does not look at the strides it carries.
    #[test]
    fn the_strides_a_frame_carries_do_not_change_its_colours() {
        let y: Vec<u8> = (0..12).map(|i| i * 20).collect();
        let u: Vec<u8> = (0..6).map(|i| 40 + i * 30).collect();
        let v: Vec<u8> = (0..6).map(|i| 220 - i * 30).collect();
        let packed = frame_of(4, 3, 8, ChromaFormat::Yuv420, (y, Some(u), Some(v)));
        let mut padded = packed.clone();
        padded.y_stride = 64;
        padded.u_stride = 32;
        padded.v_stride = 32;
        assert_eq!(yuv_to_rgb(&padded), yuv_to_rgb(&packed));
    }
    #[test]
    fn set_strategy_passes_the_registry_s_refusal_on() {
        assert_eq!(
            set_strategy(StrategyType::Metal),
            Err("Metal not available or not implemented yet".to_string())
        );
    }
    /// The strategy object `yuv_to_rgb` converts with is the one the registry names (NEON and
    /// scalar give the same bytes, so only the name shows which one ran).
    #[test]
    fn conversions_use_the_strategy_the_registry_chose() {
        let chosen = best_strategy_type();
        let used = best_strategy().name();
        match chosen {
            #[cfg(target_arch = "aarch64")]
            StrategyType::Neon => assert_eq!(used, "NEON"),
            #[cfg(target_arch = "x86_64")]
            StrategyType::Avx2 => assert_eq!(used, "AVX2"),
            _ => assert_eq!(used, "Scalar"),
        }
        #[cfg(target_arch = "aarch64")]
        assert_eq!(used, "NEON");
    }
}
