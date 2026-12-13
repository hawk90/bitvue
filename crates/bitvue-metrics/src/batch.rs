//! Multi-frame batch metrics on the rayon pool (feature `parallel`). Without the feature every
//! function is a stub that returns an error.

use crate::YuvFrame;
use bitvue_engine::{BitvueError, Result};

#[cfg(feature = "parallel")]
use crate::{psnr_yuv, simd, ssim, ssim_yuv};

#[cfg(feature = "parallel")]
use rayon::prelude::*;

/// Multi-threaded batch PSNR computation (Rayon - Rust alternative to OpenMP)
///
/// Computes PSNR for multiple frame pairs in parallel using all available CPU cores.
/// Uses SIMD optimizations automatically per-core.
///
/// # Performance
///
/// - Uses Rayon for work-stealing parallelism (similar to OpenMP)
/// - SIMD vectorization per thread (AVX2/AVX/SSE2/NEON)
/// - Scales well with CPU core count
///
/// # Example
///
/// ```no_run
/// use bitvue_metrics::batch_psnr_parallel;
///
/// let ref_frames = vec![vec![128u8; 1920*1080]; 100];  // 100 frames
/// let dist_frames = vec![vec![130u8; 1920*1080]; 100];
///
/// let scores = batch_psnr_parallel(&ref_frames, &dist_frames, 1920, 1080).unwrap();
/// println!("Average PSNR: {:.2} dB", scores.iter().sum::<f64>() / scores.len() as f64);
/// ```
#[cfg(feature = "parallel")]
pub fn batch_psnr_parallel(
    reference_frames: &[Vec<u8>],
    distorted_frames: &[Vec<u8>],
    width: usize,
    height: usize,
) -> Result<Vec<f64>> {
    // Each thread uses SIMD optimizations
    par_pairs(reference_frames, distorted_frames, |r, d| {
        simd::psnr_simd(r, d, width, height)
    })
}

/// Multi-threaded batch SSIM computation (Rayon - Rust alternative to OpenMP)
///
/// Computes SSIM for multiple frame pairs in parallel using all available CPU cores.
///
/// # Performance
///
/// - Uses Rayon for work-stealing parallelism
/// - Scales well with CPU core count
/// - Ideal for processing large video sequences
#[cfg(feature = "parallel")]
pub fn batch_ssim_parallel(
    reference_frames: &[Vec<u8>],
    distorted_frames: &[Vec<u8>],
    width: usize,
    height: usize,
) -> Result<Vec<f64>> {
    par_pairs(reference_frames, distorted_frames, |r, d| {
        ssim(r, d, width, height)
    })
}

/// Multi-threaded batch YUV PSNR computation
#[cfg(feature = "parallel")]
pub fn batch_psnr_yuv_parallel(
    reference_frames: &[YuvFrame],
    distorted_frames: &[YuvFrame],
) -> Result<Vec<(f64, f64, f64)>> {
    par_pairs(reference_frames, distorted_frames, psnr_yuv)
}

/// Multi-threaded batch YUV SSIM computation
#[cfg(feature = "parallel")]
pub fn batch_ssim_yuv_parallel(
    reference_frames: &[YuvFrame],
    distorted_frames: &[YuvFrame],
) -> Result<Vec<(f64, f64, f64)>> {
    par_pairs(reference_frames, distorted_frames, ssim_yuv)
}

/// Runs `metric` over the frame pairs on the rayon pool (Rust's OpenMP counterpart), after
/// checking both sides have the same number of frames. Results keep the input order.
#[cfg(feature = "parallel")]
fn par_pairs<T: Sync, R: Send>(
    reference_frames: &[T],
    distorted_frames: &[T],
    metric: impl Fn(&T, &T) -> Result<R> + Sync + Send,
) -> Result<Vec<R>> {
    if reference_frames.len() != distorted_frames.len() {
        return Err(BitvueError::InvalidData(format!(
            "Frame count mismatch: {} reference vs {} distorted",
            reference_frames.len(),
            distorted_frames.len()
        )));
    }
    reference_frames
        .par_iter()
        .zip(distorted_frames.par_iter())
        .map(|(r, d)| metric(r, d))
        .collect()
}

#[cfg(not(feature = "parallel"))]
fn parallel_disabled<R>() -> Result<R> {
    Err(BitvueError::InvalidData(
        "Parallel processing not enabled. Rebuild with --features parallel".to_string(),
    ))
}

// Fallback stubs when parallel feature is not enabled
#[cfg(not(feature = "parallel"))]
pub fn batch_psnr_parallel(
    _reference_frames: &[Vec<u8>],
    _distorted_frames: &[Vec<u8>],
    _width: usize,
    _height: usize,
) -> Result<Vec<f64>> {
    parallel_disabled()
}

#[cfg(not(feature = "parallel"))]
pub fn batch_ssim_parallel(
    _reference_frames: &[Vec<u8>],
    _distorted_frames: &[Vec<u8>],
    _width: usize,
    _height: usize,
) -> Result<Vec<f64>> {
    parallel_disabled()
}

#[cfg(not(feature = "parallel"))]
pub fn batch_psnr_yuv_parallel(
    _reference_frames: &[YuvFrame],
    _distorted_frames: &[YuvFrame],
) -> Result<Vec<(f64, f64, f64)>> {
    parallel_disabled()
}

#[cfg(not(feature = "parallel"))]
pub fn batch_ssim_yuv_parallel(
    _reference_frames: &[YuvFrame],
    _distorted_frames: &[YuvFrame],
) -> Result<Vec<(f64, f64, f64)>> {
    parallel_disabled()
}
