//! bitvue-metrics: Video quality metrics
//!
//! This crate provides standard video quality metrics for comparing frames:
//! - PSNR (Peak Signal-to-Noise Ratio) - CPU & GPU-accelerated
//! - SSIM (Structural Similarity Index) - CPU & GPU-accelerated

// Allow clippy warnings common in metrics calculation code
#![allow(clippy::field_reassign_with_default)]
#![allow(clippy::too_many_arguments)]
#![allow(clippy::useless_transmute)]
//! - VMAF (Video Multimethod Assessment Fusion) - CPU, libvmaf vendored (optional)
//!
//! # Features
//!
//! - `vmaf`: Enable VMAF support (CPU-only; libvmaf is built from source and statically linked,
//!   needs meson, ninja and a C/C++ compiler at build time)
//! - `parallel`: Enable multi-threaded CPU metrics using rayon
//!
//! # Example
//!
//! ```no_run
//! use bitvue_metrics::{psnr, ssim};
//!
//! let reference = vec![128u8; 1920 * 1080];
//! let distorted = vec![130u8; 1920 * 1080];
//!
//! let psnr_value = psnr(&reference, &distorted, 1920, 1080).unwrap();
//! let ssim_value = ssim(&reference, &distorted, 1920, 1080).unwrap();
//!
//! println!("PSNR: {:.2} dB", psnr_value);
//! println!("SSIM: {:.4}", ssim_value);
//! ```
//!
//! # VMAF Example (requires `vmaf` feature)
//!
//! ```no_run
//! #[cfg(feature = "vmaf")]
//! use bitvue_metrics::vmaf::compute_vmaf;
//!
//! # #[cfg(feature = "vmaf")]
//! # fn example() -> Result<(), Box<dyn std::error::Error>> {
//! let reference_frames = vec![/* YUV frames */];
//! let distorted_frames = vec![/* YUV frames */];
//!
//! let score = compute_vmaf(&reference_frames, &distorted_frames, 1920, 1080, None)?;
//! println!("VMAF Score: {:.2}", score);
//! # Ok(())
//! # }
//! ```

use bitvue_engine::{BitvueError, Result};

#[cfg(feature = "vmaf")]
pub mod vmaf;

mod batch;
pub mod bd_rate;
pub mod simd;

pub use batch::{
    batch_psnr_parallel, batch_psnr_yuv_parallel, batch_ssim_parallel, batch_ssim_yuv_parallel,
};

/// Calculate Peak Signal-to-Noise Ratio (PSNR) between two images
///
/// PSNR is a measure of the quality of a lossy compression/distortion.
/// Higher values indicate better quality (less distortion).
/// Typical values range from 30 dB (low quality) to 50 dB (high quality).
///
/// # Arguments
///
/// * `reference` - Original/reference image data (grayscale, 8-bit)
/// * `distorted` - Compressed/distorted image data (grayscale, 8-bit)
/// * `width` - Image width in pixels
/// * `height` - Image height in pixels
///
/// # Returns
///
/// PSNR value in decibels (dB). Returns `f64::INFINITY` if images are identical.
///
/// # Formula
///
/// PSNR = 10 * log10(MAX^2 / MSE)
/// where MAX = 255 for 8-bit images
/// and MSE = Mean Squared Error
pub fn psnr(reference: &[u8], distorted: &[u8], width: usize, height: usize) -> Result<f64> {
    check_plane(reference, distorted, width, height)?;

    // Use SIMD-optimized PSNR by default with runtime CPU feature detection
    // Falls back to scalar implementation automatically if SIMD not available
    simd::psnr_simd(reference, distorted, width, height)
}

/// Calculate Structural Similarity Index (SSIM) between two images
///
/// SSIM is a perceptual metric that considers changes in structural information,
/// luminance, and contrast. It correlates better with human perception than PSNR.
/// Values range from -1 to 1, where 1 indicates perfect similarity.
///
/// Uses SIMD optimization for window statistics computation (4-6x speedup).
///
/// # Arguments
///
/// * `reference` - Original/reference image data (grayscale, 8-bit)
/// * `distorted` - Compressed/distorted image data (grayscale, 8-bit)
/// * `width` - Image width in pixels
/// * `height` - Image height in pixels
///
/// # Returns
///
/// SSIM value between -1 and 1 (typically 0.8-1.0 for good quality).
///
/// # Formula
///
/// SSIM(x, y) = (2*μx*μy + C1)(2*σxy + C2) / (μx^2 + μy^2 + C1)(σx^2 + σy^2 + C2)
/// where:
/// - μx, μy = mean of x and y
/// - σx^2, σy^2 = variance of x and y
/// - σxy = covariance of x and y
/// - C1, C2 = stabilization constants
pub fn ssim(reference: &[u8], distorted: &[u8], width: usize, height: usize) -> Result<f64> {
    check_plane(reference, distorted, width, height)?;
    Ok(mean_block_ssim(width, height, 255.0, |x, y, ww, wh| {
        // A block is `wh` rows of `ww` pixels, not one contiguous run of `ww * wh` samples.
        let mut stats = simd::WindowStats::default();
        for row in y..y + wh {
            // In bounds: `check_plane` pinned both lengths to `width * height`, and
            // MAX_DIMENSION keeps the index arithmetic far below `usize::MAX`.
            let start = row * width + x;
            debug_assert!(start + ww <= reference.len() && start + ww <= distorted.len());
            stats.merge(simd::compute_window_stats_simd(
                reference,
                distorted,
                start,
                start + ww,
            ));
        }
        BlockSums {
            n: stats.count as f64,
            sx: stats.sum_x as f64,
            sy: stats.sum_y as f64,
            sxx: stats.sum_xx as f64,
            syy: stats.sum_yy as f64,
            sxy: stats.sum_xy as f64,
        }
    }))
}

/// Largest accepted width or height (16K). Also keeps `width * height` and every SSIM sample
/// index far below `usize::MAX`.
const MAX_DIMENSION: usize = 15360;

/// Checks the dimensions and that both planes hold exactly `width * height` samples.
fn check_plane<T>(reference: &[T], distorted: &[T], width: usize, height: usize) -> Result<()> {
    if width > MAX_DIMENSION || height > MAX_DIMENSION {
        return Err(BitvueError::InvalidData(format!(
            "Dimensions exceed maximum: {}x{} (max {}x{})",
            width, height, MAX_DIMENSION, MAX_DIMENSION
        )));
    }
    let size = width.checked_mul(height).ok_or_else(|| {
        BitvueError::InvalidData(format!("Width * height overflow: {} * {}", width, height))
    })?;
    if reference.len() != size || distorted.len() != size {
        return Err(BitvueError::InvalidData(format!(
            "Image size mismatch: expected {}, got {} and {}",
            size,
            reference.len(),
            distorted.len()
        )));
    }
    Ok(())
}

/// Sample count and the five sums of one SSIM block, as f64.
struct BlockSums {
    n: f64,
    sx: f64,
    sy: f64,
    sxx: f64,
    syy: f64,
    sxy: f64,
}

impl BlockSums {
    /// Single-window SSIM from the block's means, variances and covariance.
    fn ssim(&self, c1: f64, c2: f64) -> f64 {
        let (mx, my) = (self.sx / self.n, self.sy / self.n);
        let vx = self.sxx / self.n - mx * mx;
        let vy = self.syy / self.n - my * my;
        let cov = self.sxy / self.n - mx * my;
        ((2.0 * mx * my + c1) * (2.0 * cov + c2)) / ((mx * mx + my * my + c1) * (vx + vy + c2))
    }
}

/// SSIM block size: non-overlapping 8x8 blocks, right/bottom blocks clipped to the plane.
const SSIM_WINDOW: usize = 8;

/// `(C1, C2)` for dynamic range `l`: `(0.01 L)^2`, `(0.03 L)^2`.
fn ssim_constants(l: f64) -> (f64, f64) {
    ((0.01 * l) * (0.01 * l), (0.03 * l) * (0.03 * l))
}

/// Mean SSIM over the [`SSIM_WINDOW`] blocks in raster order, with the constants for dynamic
/// range `l`. `block_sums(x, y, w, h)` sums one block.
fn mean_block_ssim(
    width: usize,
    height: usize,
    l: f64,
    mut block_sums: impl FnMut(usize, usize, usize, usize) -> BlockSums,
) -> f64 {
    let (c1, c2) = ssim_constants(l);
    let mut ssim_sum = 0.0;
    let mut count = 0usize;
    for y in (0..height).step_by(SSIM_WINDOW) {
        for x in (0..width).step_by(SSIM_WINDOW) {
            let (ww, wh) = (SSIM_WINDOW.min(width - x), SSIM_WINDOW.min(height - y));
            ssim_sum += block_sums(x, y, ww, wh).ssim(c1, c2);
            count += 1;
        }
    }
    ssim_sum / count as f64
}

/// Largest sample value for `bit_depth` (1..=16), or an error for anything else.
fn max_sample(bit_depth: u8) -> Result<f64> {
    if !(1..=16).contains(&bit_depth) {
        return Err(BitvueError::InvalidData(format!(
            "Unsupported bit depth: {bit_depth} (expected 1..=16)"
        )));
    }
    Ok(((1u32 << bit_depth) - 1) as f64)
}

fn check_plane16(
    reference: &[u16],
    distorted: &[u16],
    width: usize,
    height: usize,
    bit_depth: u8,
) -> Result<f64> {
    check_plane(reference, distorted, width, height)?;
    max_sample(bit_depth)
}

/// PSNR for high-bit-depth planes (samples stored in `u16`, values `0..2^bit_depth`), using the
/// full sample range: `MAX = 2^bit_depth - 1`. Same formula as [`psnr`] (which is the 8-bit
/// special case); returns `f64::INFINITY` for identical planes.
pub fn psnr_u16(
    reference: &[u16],
    distorted: &[u16],
    width: usize,
    height: usize,
    bit_depth: u8,
) -> Result<f64> {
    let max = check_plane16(reference, distorted, width, height, bit_depth)?;
    if reference.is_empty() {
        return Ok(f64::INFINITY);
    }
    let sse: u64 = reference
        .iter()
        .zip(distorted)
        .map(|(&a, &b)| {
            let d = a as i64 - b as i64;
            (d * d) as u64
        })
        .sum();
    Ok(simd::psnr_from_sse(sse, reference.len(), max))
}

/// SSIM for high-bit-depth planes, same 8x8-block mean-SSIM as [`ssim`] but with the dynamic
/// range `L = 2^bit_depth - 1`.
pub fn ssim_u16(
    reference: &[u16],
    distorted: &[u16],
    width: usize,
    height: usize,
    bit_depth: u8,
) -> Result<f64> {
    let l = check_plane16(reference, distorted, width, height, bit_depth)?;
    // Same blocks and formula as `mean_block_ssim` + `BlockSums::ssim`, written out: routing
    // this scalar loop through them measured 3-10% slower (criterion `ssim/luma10`).
    let (c1, c2) = ssim_constants(l);
    let mut ssim_sum = 0.0;
    let mut count = 0usize;
    for y in (0..height).step_by(SSIM_WINDOW) {
        for x in (0..width).step_by(SSIM_WINDOW) {
            let (ww, wh) = (SSIM_WINDOW.min(width - x), SSIM_WINDOW.min(height - y));
            let n = (ww * wh) as f64;
            let (mut sx, mut sy, mut sxx, mut syy, mut sxy) = (0.0f64, 0.0f64, 0.0, 0.0, 0.0);
            for row in 0..wh {
                let start = (y + row) * width + x;
                for i in start..start + ww {
                    let (a, b) = (reference[i] as f64, distorted[i] as f64);
                    sx += a;
                    sy += b;
                    sxx += a * a;
                    syy += b * b;
                    sxy += a * b;
                }
            }
            let (mx, my) = (sx / n, sy / n);
            let (vx, vy, cov) = (sxx / n - mx * mx, syy / n - my * my, sxy / n - mx * my);
            ssim_sum += ((2.0 * mx * my + c1) * (2.0 * cov + c2))
                / ((mx * mx + my * my + c1) * (vx + vy + c2));
            count += 1;
        }
    }
    Ok(ssim_sum / count as f64)
}

/// High-bit-depth counterpart of [`YuvFrame`]: planes hold `u16` samples of `bit_depth` bits.
pub struct YuvFrame16<'a> {
    pub y: &'a [u16],
    pub u: &'a [u16],
    pub v: &'a [u16],
    pub width: usize,
    pub height: usize,
    pub chroma_width: usize,
    pub chroma_height: usize,
    pub bit_depth: u8,
}

/// `(Y, U, V)` PSNR of two [`YuvFrame16`]s; `bit_depth` is taken from `reference`.
pub fn psnr_yuv16(reference: &YuvFrame16, distorted: &YuvFrame16) -> Result<(f64, f64, f64)> {
    per_plane16(reference, distorted, psnr_u16)
}

/// `(Y, U, V)` SSIM of two [`YuvFrame16`]s; `bit_depth` is taken from `reference`.
pub fn ssim_yuv16(reference: &YuvFrame16, distorted: &YuvFrame16) -> Result<(f64, f64, f64)> {
    per_plane16(reference, distorted, ssim_u16)
}

type PlaneMetric16 = fn(&[u16], &[u16], usize, usize, u8) -> Result<f64>;

/// Applies `metric` to the Y plane (luma size) and to U and V (chroma size), in that order.
fn per_plane16(
    reference: &YuvFrame16,
    distorted: &YuvFrame16,
    metric: PlaneMetric16,
) -> Result<(f64, f64, f64)> {
    let (cw, ch, bd) = (
        reference.chroma_width,
        reference.chroma_height,
        reference.bit_depth,
    );
    Ok((
        metric(
            reference.y,
            distorted.y,
            reference.width,
            reference.height,
            bd,
        )?,
        metric(reference.u, distorted.u, cw, ch, bd)?,
        metric(reference.v, distorted.v, cw, ch, bd)?,
    ))
}

/// YUV frame data with dimensions
pub struct YuvFrame<'a> {
    /// Y plane data
    pub y: &'a [u8],
    /// U plane data
    pub u: &'a [u8],
    /// V plane data
    pub v: &'a [u8],
    /// Luma width
    pub width: usize,
    /// Luma height
    pub height: usize,
    /// Chroma width
    pub chroma_width: usize,
    /// Chroma height
    pub chroma_height: usize,
}

/// Calculate PSNR for YUV frames (Y, U, V planes separately)
///
/// Returns PSNR values for each plane: (Y_PSNR, U_PSNR, V_PSNR)
pub fn psnr_yuv(reference: &YuvFrame, distorted: &YuvFrame) -> Result<(f64, f64, f64)> {
    per_plane(reference, distorted, psnr)
}

/// Calculate SSIM for YUV frames (Y, U, V planes separately)
///
/// Returns SSIM values for each plane: (Y_SSIM, U_SSIM, V_SSIM)
pub fn ssim_yuv(reference: &YuvFrame, distorted: &YuvFrame) -> Result<(f64, f64, f64)> {
    per_plane(reference, distorted, ssim)
}

type PlaneMetric = fn(&[u8], &[u8], usize, usize) -> Result<f64>;

/// Applies `metric` to the Y plane (luma size) and to U and V (chroma size), in that order.
fn per_plane(
    reference: &YuvFrame,
    distorted: &YuvFrame,
    metric: PlaneMetric,
) -> Result<(f64, f64, f64)> {
    let (cw, ch) = (reference.chroma_width, reference.chroma_height);
    Ok((
        metric(reference.y, distorted.y, reference.width, reference.height)?,
        metric(reference.u, distorted.u, cw, ch)?,
        metric(reference.v, distorted.v, cw, ch)?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn psnr_u16_uses_the_full_10bit_range() {
        // Every sample off by 4 codes: MSE = 16, MAX = 1023.
        let r = vec![500u16; 64];
        let d = vec![504u16; 64];
        let got = psnr_u16(&r, &d, 8, 8, 10).unwrap();
        let want = 10.0 * (1023.0f64 * 1023.0 / 16.0).log10();
        assert!((got - want).abs() < 1e-9, "{got} vs {want}");
        // Same error against an 8-bit peak would read ~12 dB lower -- the bug being guarded.
        let as_8bit = 10.0 * (255.0f64 * 255.0 / 16.0).log10();
        assert!((got - as_8bit).abs() > 10.0);
    }

    #[test]
    fn psnr_u16_matches_8bit_psnr_for_8bit_data() {
        let r8: Vec<u8> = (0..64).map(|i| (i * 3) as u8).collect();
        let d8: Vec<u8> = r8.iter().map(|&v| v.saturating_add(5)).collect();
        let r16: Vec<u16> = r8.iter().map(|&v| v as u16).collect();
        let d16: Vec<u16> = d8.iter().map(|&v| v as u16).collect();
        let a = psnr(&r8, &d8, 8, 8).unwrap();
        let b = psnr_u16(&r16, &d16, 8, 8, 8).unwrap();
        assert!((a - b).abs() < 1e-9, "{a} vs {b}");
    }

    #[test]
    fn psnr_u16_identical_is_infinite_and_bad_depth_errors() {
        let r = vec![7u16; 16];
        assert!(psnr_u16(&r, &r, 4, 4, 12).unwrap().is_infinite());
        assert!(psnr_u16(&r, &r, 4, 4, 0).is_err());
        assert!(psnr_u16(&r, &r, 4, 4, 17).is_err());
        assert!(psnr_u16(&r, &r[..8], 4, 4, 10).is_err());
    }

    #[test]
    fn ssim_u16_identical_is_one_and_tracks_8bit_ssim() {
        let r8: Vec<u8> = (0..256).map(|i| ((i * 7) % 251) as u8).collect();
        let d8: Vec<u8> = r8.iter().map(|&v| v.saturating_add(v % 9)).collect();
        let r16: Vec<u16> = r8.iter().map(|&v| v as u16).collect();
        let d16: Vec<u16> = d8.iter().map(|&v| v as u16).collect();
        assert!((ssim_u16(&r16, &r16, 16, 16, 10).unwrap() - 1.0).abs() < 1e-12);
        let a = ssim(&r8, &d8, 16, 16).unwrap();
        let b = ssim_u16(&r16, &d16, 16, 16, 8).unwrap();
        // Both sum exact integers (u64 / f64 below 2^53) and share the window math, so only the
        // final f64 rounding can differ.
        assert!((a - b).abs() < 1e-9, "{a} vs {b}");
    }

    /// Deterministic 2D pattern whose rows differ, so a horizontal 64-pixel strip and a real 8x8
    /// block give different statistics.
    fn pattern(width: usize, height: usize, seed: u32) -> Vec<u8> {
        let mut state = seed.wrapping_mul(2654435761).wrapping_add(12345);
        (0..width * height)
            .map(|i| {
                state = state.wrapping_mul(1664525).wrapping_add(1013904223);
                let (x, y) = (i % width, i / width);
                ((x * 3 + y * 11) as u32 + (state >> 27)) as u8
            })
            .collect()
    }

    #[test]
    fn ssim_matches_ssim_u16_on_8bit_input_for_all_shapes() {
        // multiples of 8, non-multiples, single row/column, sub-window, and wide enough for the
        // SIMD 32/16-pixel paths.
        let shapes = [
            (8, 8),
            (16, 16),
            (64, 48),
            (13, 11),
            (17, 9),
            (1, 1),
            (1, 20),
            (20, 1),
            (7, 7),
            (9, 1),
            (1, 9),
            (100, 37),
            (130, 66),
        ];
        for (i, &(w, h)) in shapes.iter().enumerate() {
            let r8 = pattern(w, h, i as u32);
            let d8: Vec<u8> = pattern(w, h, 100 + i as u32)
                .iter()
                .zip(&r8)
                .map(|(&n, &r)| r.saturating_add(n % 13).saturating_sub(n % 5))
                .collect();
            let r16: Vec<u16> = r8.iter().map(|&v| v as u16).collect();
            let d16: Vec<u16> = d8.iter().map(|&v| v as u16).collect();
            let a = ssim(&r8, &d8, w, h).unwrap();
            let b = ssim_u16(&r16, &d16, w, h, 8).unwrap();
            assert!((a - b).abs() < 1e-9, "{w}x{h}: ssim {a} vs ssim_u16 {b}");
        }
    }

    #[test]
    fn test_psnr_identical() {
        let reference = vec![128u8; 100];
        let distorted = vec![128u8; 100];

        let result = psnr(&reference, &distorted, 10, 10).unwrap();
        assert!(result.is_infinite());
    }

    #[test]
    fn test_psnr_different() {
        let reference = vec![128u8; 100];
        let mut distorted = vec![128u8; 100];
        distorted[50] = 130; // Small difference

        let result = psnr(&reference, &distorted, 10, 10).unwrap();
        assert!(result.is_finite());
        assert!(result > 40.0); // Should be high PSNR for small difference
    }

    #[test]
    fn test_psnr_size_mismatch() {
        let reference = vec![128u8; 100];
        let distorted = vec![128u8; 50];

        let result = psnr(&reference, &distorted, 10, 10);
        assert!(result.is_err());
    }

    #[test]
    fn test_ssim_identical() {
        let reference = vec![128u8; 64]; // 8x8
        let distorted = vec![128u8; 64];

        let result = ssim(&reference, &distorted, 8, 8).unwrap();
        assert!((result - 1.0).abs() < 0.001); // Should be very close to 1.0
    }

    #[test]
    fn test_ssim_similar() {
        let reference = vec![128u8; 64]; // 8x8
        let mut distorted = vec![128u8; 64];
        distorted[30] = 130; // Small difference

        let result = ssim(&reference, &distorted, 8, 8).unwrap();
        assert!(result > 0.95); // Should be high SSIM for small difference
        assert!(result < 1.0);
    }

    #[test]
    fn test_ssim_different() {
        let reference = vec![128u8; 256]; // 16x16
        let distorted = vec![200u8; 256]; // Very different

        let result = ssim(&reference, &distorted, 16, 16).unwrap();
        assert!(result < 1.0); // Should be lower SSIM for different images
        assert!(result > 0.0); // But still positive
    }

    #[test]
    fn test_ssim_size_mismatch() {
        let reference = vec![128u8; 100];
        let distorted = vec![128u8; 50];

        let result = ssim(&reference, &distorted, 10, 10);
        assert!(result.is_err());
    }

    #[test]
    fn test_psnr_yuv() {
        // Create simple YUV frames (4:2:0)
        let width = 16;
        let height = 16;
        let chroma_width = 8;
        let chroma_height = 8;

        let ref_y = vec![128u8; width * height];
        let ref_u = vec![128u8; chroma_width * chroma_height];
        let ref_v = vec![128u8; chroma_width * chroma_height];

        let dist_y = vec![130u8; width * height];
        let dist_u = vec![130u8; chroma_width * chroma_height];
        let dist_v = vec![130u8; chroma_width * chroma_height];

        let reference = YuvFrame {
            y: &ref_y,
            u: &ref_u,
            v: &ref_v,
            width,
            height,
            chroma_width,
            chroma_height,
        };

        let distorted = YuvFrame {
            y: &dist_y,
            u: &dist_u,
            v: &dist_v,
            width,
            height,
            chroma_width,
            chroma_height,
        };

        let result = psnr_yuv(&reference, &distorted).unwrap();

        assert!(result.0.is_finite());
        assert!(result.1.is_finite());
        assert!(result.2.is_finite());
    }

    #[test]
    fn test_ssim_yuv() {
        // Create simple YUV frames (4:2:0)
        let width = 16;
        let height = 16;
        let chroma_width = 8;
        let chroma_height = 8;

        let ref_y = vec![128u8; width * height];
        let ref_u = vec![128u8; chroma_width * chroma_height];
        let ref_v = vec![128u8; chroma_width * chroma_height];

        let dist_y = vec![128u8; width * height];
        let dist_u = vec![128u8; chroma_width * chroma_height];
        let dist_v = vec![128u8; chroma_width * chroma_height];

        let reference = YuvFrame {
            y: &ref_y,
            u: &ref_u,
            v: &ref_v,
            width,
            height,
            chroma_width,
            chroma_height,
        };

        let distorted = YuvFrame {
            y: &dist_y,
            u: &dist_u,
            v: &dist_v,
            width,
            height,
            chroma_width,
            chroma_height,
        };

        let result = ssim_yuv(&reference, &distorted).unwrap();

        // Identical frames should have SSIM close to 1.0
        assert!((result.0 - 1.0).abs() < 0.01);
        assert!((result.1 - 1.0).abs() < 0.01);
        assert!((result.2 - 1.0).abs() < 0.01);
    }
}

#[cfg(test)]
bitvue_test_alloc::install!();
