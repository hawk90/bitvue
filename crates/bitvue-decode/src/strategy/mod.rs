//! YUV to RGB conversion strategies using Strategy Pattern
//!
//! This module provides a pluggable architecture for YUV to RGB conversion
//! with automatic platform detection and optimal strategy selection.

mod registry;
mod scalar;

#[cfg(target_arch = "x86_64")]
mod avx2;

#[cfg(target_arch = "aarch64")]
mod neon;

#[cfg(target_os = "macos")]
mod metal;

pub use registry::{
    available_strategies, best_strategy_type, current_strategy_type, set_strategy,
    StrategyRegistry, StrategyType,
};
pub(crate) use scalar::read_sample;
pub use scalar::ScalarStrategy;

#[cfg(target_arch = "x86_64")]
pub use avx2::Avx2Strategy;

#[cfg(target_arch = "aarch64")]
pub use neon::NeonStrategy;

// ============================================================================
// Core Trait Definitions
// ============================================================================

/// Capabilities advertised by a conversion strategy
#[derive(Debug, Clone, Copy)]
pub struct StrategyCapabilities {
    /// Expected speedup factor compared to scalar (1.0 = baseline)
    pub speedup_factor: f32,

    /// Whether this strategy supports 10-bit video
    pub supports_10bit: bool,

    /// Whether this strategy supports 12-bit video
    pub supports_12bit: bool,

    /// Maximum supported frame dimensions
    pub max_resolution: (u32, u32),

    /// Whether this strategy is hardware-accelerated (GPU, etc.)
    pub is_hardware_accelerated: bool,
}

impl StrategyCapabilities {
    /// Capabilities for scalar (baseline) implementation
    pub const fn scalar() -> Self {
        Self {
            speedup_factor: 1.0,
            supports_10bit: true,
            supports_12bit: true,
            max_resolution: (7680, 4320), // 8K
            is_hardware_accelerated: false,
        }
    }

    /// Capabilities for AVX2 SIMD implementation
    ///
    /// Supports 8, 10, and 12-bit video with SIMD acceleration.
    pub const fn avx2() -> Self {
        Self {
            speedup_factor: 1.0, // exact-match kernel, speed not measured yet (strategy/avx2.rs)
            supports_10bit: true,
            supports_12bit: true,
            max_resolution: (7680, 4320),
            is_hardware_accelerated: false,
        }
    }

    /// Capabilities for NEON SIMD implementation
    ///
    /// Supports 8, 10, and 12-bit video with SIMD acceleration.
    pub const fn neon() -> Self {
        Self {
            speedup_factor: 3.5,
            supports_10bit: true,
            supports_12bit: true,
            max_resolution: (7680, 4320),
            is_hardware_accelerated: false,
        }
    }

    /// Capabilities for Metal GPU implementation (future)
    pub const fn metal() -> Self {
        Self {
            speedup_factor: 9.0,
            supports_10bit: true,
            supports_12bit: true,
            max_resolution: (7680, 4320),
            is_hardware_accelerated: true,
        }
    }
}

/// Result type for conversion operations
pub type ConversionResult<T> = Result<T, ConversionError>;

/// Errors that can occur during YUV to RGB conversion
#[derive(Debug, thiserror::Error)]
pub enum ConversionError {
    #[error("Invalid frame dimensions: {width}x{height}")]
    InvalidDimensions { width: usize, height: usize },

    #[error("Frame size exceeds maximum allowed: {0}x{0}")]
    FrameTooLarge(usize),

    #[error("Plane size mismatch: expected {expected}, got {actual}")]
    PlaneSizeMismatch { expected: usize, actual: usize },

    #[error("U plane missing for YUV420 frame")]
    MissingUPlane,

    #[error("V plane missing for YUV420 frame")]
    MissingVPlane,

    #[error("Bit depth {0} not supported by this strategy")]
    UnsupportedBitDepth(u8),
}

/// Core trait for YUV to RGB conversion strategies
///
/// Implementations of this trait provide platform-specific optimizations
/// for converting YUV video frames to RGB format.
pub trait YuvConversionStrategy: Send + Sync {
    /// Get the capabilities of this strategy
    fn capabilities(&self) -> StrategyCapabilities;

    /// Check if this strategy is available on the current platform
    fn is_available(&self) -> bool {
        true
    }

    /// Get a human-readable name for this strategy
    ///
    /// This must be implemented by each strategy to provide a simple
    /// string name like "Scalar", "AVX2", "NEON", or "Metal".
    fn name(&self) -> &'static str;

    /// Convert YUV420 format to RGB
    ///
    /// # Arguments
    /// * `y_plane` - Luminance plane
    /// * `u_plane` - Chroma blue plane
    /// * `v_plane` - Chroma red plane
    /// * `width` - Frame width in pixels
    /// * `height` - Frame height in pixels
    /// * `rgb` - Output buffer for RGB data (must be width * height * 3 bytes)
    /// * `bit_depth` - Video bit depth (8, 10, or 12)
    fn convert_yuv420_to_rgb(
        &self,
        y_plane: &[u8],
        u_plane: &[u8],
        v_plane: &[u8],
        width: usize,
        height: usize,
        rgb: &mut [u8],
        bit_depth: u8,
    ) -> ConversionResult<()>;

    /// Convert YUV422 format to RGB
    ///
    /// YUV422 has horizontal chroma subsampling (2:1).
    /// Each UV sample is shared by 2 horizontal Y samples.
    ///
    /// # Arguments
    /// * `y_plane` - Luminance plane
    /// * `u_plane` - Chroma blue plane
    /// * `v_plane` - Chroma red plane
    /// * `width` - Frame width in pixels
    /// * `height` - Frame height in pixels
    /// * `rgb` - Output buffer for RGB data (must be width * height * 3 bytes)
    /// * `bit_depth` - Video bit depth (8, 10, or 12)
    fn convert_yuv422_to_rgb(
        &self,
        y_plane: &[u8],
        u_plane: &[u8],
        v_plane: &[u8],
        width: usize,
        height: usize,
        rgb: &mut [u8],
        bit_depth: u8,
    ) -> ConversionResult<()>;

    /// Convert YUV444 format to RGB
    ///
    /// YUV444 has no chroma subsampling (4:4:4).
    /// Each pixel has its own Y, U, and V sample.
    ///
    /// # Arguments
    /// * `y_plane` - Luminance plane
    /// * `u_plane` - Chroma blue plane
    /// * `v_plane` - Chroma red plane
    /// * `width` - Frame width in pixels
    /// * `height` - Frame height in pixels
    /// * `rgb` - Output buffer for RGB data (must be width * height * 3 bytes)
    /// * `bit_depth` - Video bit depth (8, 10, or 12)
    fn convert_yuv444_to_rgb(
        &self,
        y_plane: &[u8],
        u_plane: &[u8],
        v_plane: &[u8],
        width: usize,
        height: usize,
        rgb: &mut [u8],
        bit_depth: u8,
    ) -> ConversionResult<()>;

    /// Validate input parameters before conversion
    fn validate_yuv420_params(
        &self,
        y_plane: &[u8],
        u_plane: &[u8],
        v_plane: &[u8],
        width: usize,
        height: usize,
        rgb: &mut [u8],
        bit_depth: u8,
    ) -> ConversionResult<()> {
        // chroma rounds up: an odd last column/row has its own sample (#757)
        check_plane_sizes(
            (y_plane, u_plane, v_plane),
            width,
            height,
            (width.div_ceil(2), height.div_ceil(2)),
            rgb.len(),
        )?;

        if !matches!(bit_depth, 8 | 10 | 12) {
            return Err(ConversionError::UnsupportedBitDepth(bit_depth));
        }

        Ok(())
    }
}

// ============================================================================
// Tests
// ============================================================================

/// Checks that the planes and the RGB buffer hold a `width` x `height` picture whose chroma
/// planes are `chroma.0` x `chroma.1`. Every size is computed with checked arithmetic: a size
/// that does not fit in `usize` is `InvalidDimensions`, never a wrapped (too small) size that
/// the later writes would trust.
pub(crate) fn check_plane_sizes(
    (y_plane, u_plane, v_plane): (&[u8], &[u8], &[u8]),
    width: usize,
    height: usize,
    chroma: (usize, usize),
    rgb_len: usize,
) -> ConversionResult<()> {
    let too_big = || ConversionError::InvalidDimensions { width, height };
    let y_expected = width.checked_mul(height).ok_or_else(too_big)?;
    let uv_expected = chroma.0.checked_mul(chroma.1).ok_or_else(too_big)?;
    let rgb_expected = y_expected.checked_mul(3).ok_or_else(too_big)?;

    for (expected, actual) in [
        (y_expected, y_plane.len()),
        (uv_expected, u_plane.len()),
        (uv_expected, v_plane.len()),
        (rgb_expected, rgb_len),
    ] {
        if actual < expected {
            return Err(ConversionError::PlaneSizeMismatch { expected, actual });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every strategy available on this machine, by name.
    fn strategies() -> Vec<Box<dyn YuvConversionStrategy>> {
        let mut all: Vec<Box<dyn YuvConversionStrategy>> = vec![Box::new(ScalarStrategy::new())];
        #[cfg(target_arch = "aarch64")]
        all.push(Box::new(NeonStrategy::new()));
        #[cfg(target_arch = "x86_64")]
        all.push(Box::new(Avx2Strategy::new()));
        all
    }

    /// Dimensions whose luma or RGB size does not fit in `usize` are refused before any plane
    /// is read or any RGB byte is written, for every layout and strategy. Without checked
    /// arithmetic the products wrap to small values (0 here) and every size check passes.
    #[test]
    fn dimensions_whose_sizes_overflow_usize_are_refused_before_writing() {
        let plane = vec![0x80u8; 16];
        // (width, height): luma wraps to 0, luma * 3 wraps to 0, and 4:2:2 chroma wraps too.
        let cases = [
            (1usize << 33, 1usize << 31),
            (1usize << 34, 1usize << 31),
            (usize::MAX, 2),
        ];
        for strategy in strategies() {
            for &(width, height) in &cases {
                for layout in 0..3 {
                    let mut rgb = vec![0xA5u8; 1];
                    let result = match layout {
                        0 => strategy.convert_yuv420_to_rgb(
                            &plane, &plane, &plane, width, height, &mut rgb, 8,
                        ),
                        1 => strategy.convert_yuv422_to_rgb(
                            &plane, &plane, &plane, width, height, &mut rgb, 8,
                        ),
                        _ => strategy.convert_yuv444_to_rgb(
                            &plane, &plane, &plane, width, height, &mut rgb, 8,
                        ),
                    };
                    assert!(
                        matches!(result, Err(ConversionError::InvalidDimensions { .. })),
                        "{} layout {layout} {width}x{height}: {result:?}",
                        strategy.name()
                    );
                    assert_eq!(rgb, [0xA5], "{} wrote RGB", strategy.name());
                }
            }
        }
    }

    #[test]
    fn test_capabilities_display() {
        let scalar_caps = StrategyCapabilities::scalar();
        assert_eq!(scalar_caps.speedup_factor, 1.0);
        assert!(scalar_caps.supports_10bit);
        assert!(!scalar_caps.is_hardware_accelerated);
    }

    #[test]
    fn test_avx2_capabilities() {
        let avx2_caps = StrategyCapabilities::avx2();
        assert_eq!(avx2_caps.speedup_factor, 1.0);
        assert!(avx2_caps.supports_10bit); // 10-bit support added
        assert!(avx2_caps.supports_12bit); // 12-bit support added
        assert!(!avx2_caps.is_hardware_accelerated);
    }

    #[test]
    fn test_neon_capabilities() {
        let neon_caps = StrategyCapabilities::neon();
        assert_eq!(neon_caps.speedup_factor, 3.5);
        assert!(neon_caps.supports_10bit); // 10-bit support added
        assert!(neon_caps.supports_12bit); // 12-bit support added
    }

    #[test]
    fn test_metal_capabilities() {
        let metal_caps = StrategyCapabilities::metal();
        assert_eq!(metal_caps.speedup_factor, 9.0);
        assert!(metal_caps.is_hardware_accelerated);
    }

    #[test]
    fn test_conversion_error_display() {
        let err = ConversionError::InvalidDimensions {
            width: 1920,
            height: 1080,
        };
        assert!(err.to_string().contains("1920x1080"));
    }
    /// The default `validate_yuv420_params` on its own (scalar and NEON both call it).
    fn validate(
        y: usize,
        u: usize,
        v: usize,
        rgb: usize,
        width: usize,
        height: usize,
        depth: u8,
    ) -> ConversionResult<()> {
        let mut out = vec![0u8; rgb];
        ScalarStrategy::new().validate_yuv420_params(
            &vec![0u8; y],
            &vec![0u8; u],
            &vec![0u8; v],
            width,
            height,
            &mut out,
            depth,
        )
    }

    fn mismatch(r: ConversionResult<()>) -> (usize, usize) {
        match r {
            Err(ConversionError::PlaneSizeMismatch { expected, actual }) => (expected, actual),
            other => panic!("expected a plane size mismatch, got {other:?}"),
        }
    }

    #[test]
    fn yuv420_params_accept_exactly_sized_planes_for_every_small_size() {
        // chroma rounds up on both axes: 5x3 needs 3x2 chroma samples
        for width in 1..=17usize {
            for height in 1..=17usize {
                let (luma, chroma) = (width * height, width.div_ceil(2) * height.div_ceil(2));
                for depth in [8u8, 10, 12] {
                    validate(luma, chroma, chroma, luma * 3, width, height, depth)
                        .unwrap_or_else(|e| panic!("{width}x{height} {depth}: {e}"));
                }
                // one sample short in any plane, or one byte short of RGB, is refused with the
                // sizes named
                assert_eq!(
                    mismatch(validate(
                        luma - 1,
                        chroma,
                        chroma,
                        luma * 3,
                        width,
                        height,
                        8
                    )),
                    (luma, luma - 1)
                );
                assert_eq!(
                    mismatch(validate(
                        luma,
                        chroma - 1,
                        chroma,
                        luma * 3,
                        width,
                        height,
                        8
                    )),
                    (chroma, chroma - 1)
                );
                assert_eq!(
                    mismatch(validate(
                        luma,
                        chroma,
                        chroma - 1,
                        luma * 3,
                        width,
                        height,
                        8
                    )),
                    (chroma, chroma - 1)
                );
                assert_eq!(
                    mismatch(validate(
                        luma,
                        chroma,
                        chroma,
                        luma * 3 - 1,
                        width,
                        height,
                        8
                    )),
                    (luma * 3, luma * 3 - 1)
                );
            }
        }
    }

    #[test]
    fn yuv420_params_refuse_other_bit_depths_after_the_sizes() {
        for depth in [0u8, 1, 7, 9, 11, 13, 14, 16, 255] {
            assert!(matches!(
                validate(4, 1, 1, 12, 2, 2, depth),
                Err(ConversionError::UnsupportedBitDepth(d)) if d == depth
            ));
        }
        // a size error is reported before the bit depth
        assert!(matches!(
            validate(3, 1, 1, 12, 2, 2, 16),
            Err(ConversionError::PlaneSizeMismatch { .. })
        ));
    }

    #[test]
    fn yuv420_params_overflowing_sizes_are_invalid_dimensions_not_a_panic() {
        // width * height overflows
        assert!(matches!(
            validate(0, 0, 0, 0, usize::MAX, 2, 8),
            Err(ConversionError::InvalidDimensions {
                width: usize::MAX,
                height: 2
            })
        ));
        // width * height fits but * 3 does not
        let width = usize::MAX / 2;
        assert!(matches!(
            validate(0, 0, 0, 0, width, 2, 8),
            Err(ConversionError::InvalidDimensions { height: 2, .. })
        ));
        // zero area: nothing to read, nothing to write
        assert!(validate(0, 0, 0, 0, 0, 5, 8).is_ok());
        assert!(validate(0, 0, 0, 0, 5, 0, 8).is_ok());
    }

    #[test]
    fn every_conversion_error_names_its_numbers() {
        let cases = [
            (
                ConversionError::FrameTooLarge(9000),
                "Frame size exceeds maximum allowed: 9000x9000",
            ),
            (
                ConversionError::PlaneSizeMismatch {
                    expected: 12,
                    actual: 3,
                },
                "Plane size mismatch: expected 12, got 3",
            ),
            (
                ConversionError::MissingUPlane,
                "U plane missing for YUV420 frame",
            ),
            (
                ConversionError::MissingVPlane,
                "V plane missing for YUV420 frame",
            ),
            (
                ConversionError::UnsupportedBitDepth(9),
                "Bit depth 9 not supported by this strategy",
            ),
        ];
        for (err, text) in cases {
            assert_eq!(err.to_string(), text);
        }
    }

    #[test]
    fn every_strategy_advertises_8k_and_high_bit_depth() {
        for caps in [
            StrategyCapabilities::scalar(),
            StrategyCapabilities::avx2(),
            StrategyCapabilities::neon(),
            StrategyCapabilities::metal(),
        ] {
            assert_eq!(caps.max_resolution, (7680, 4320));
            assert!(caps.supports_10bit && caps.supports_12bit);
        }
    }
    /// The public `Default` impls build the same strategies as `new()`.
    #[test]
    #[allow(clippy::default_constructed_unit_structs)]
    fn default_strategies_are_the_named_ones() {
        assert_eq!(ScalarStrategy::default().name(), "Scalar");
        #[cfg(target_arch = "aarch64")]
        assert_eq!(NeonStrategy::default().name(), "NEON");
        #[cfg(target_os = "macos")]
        assert_eq!(metal::MetalStrategy::default().name(), "Metal");
    }
}
