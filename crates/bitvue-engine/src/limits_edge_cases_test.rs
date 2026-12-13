//! Edge case and boundary condition tests for resource limits
//!
//! This test suite validates the security and safety limits:
//! - Thread count validation (min/max boundaries)
//! - Buffer size validation (memory exhaustion prevention)
//! - Cache size validation (memory management)
//! - File size limits (DoS prevention)
//! - Frame count limits (resource management)
//! - Frame size limits (memory safety)
//! - Recursion depth limits (stack overflow prevention)
//! - Grid dimension limits (overlay extraction safety)
//! - Arithmetic overflow in validations
//! - Type conversion edge cases
//!
//! Until #775 this file was never compiled (no `mod` pointed at it). The cases are kept as they
//! were written; the ones whose body did not check what the name says now do.

// Several cases pin the chosen limit values against each other on purpose.
#![allow(clippy::assertions_on_constants)]

use super::*;
use crate::BitvueError;

fn invalid_data_message(result: Result<(), BitvueError>) -> String {
    match result {
        Err(BitvueError::InvalidData(msg)) => msg,
        other => panic!("expected InvalidData, got {other:?}"),
    }
}

// ============================================================================
// Category 1: Thread Count Validation
// ============================================================================

#[test]
fn test_thread_count_below_minimum() {
    // At minimum - should succeed
    assert!(
        validate_thread_count(MIN_WORKER_THREADS).is_ok(),
        "Should accept thread count at minimum ({})",
        MIN_WORKER_THREADS
    );
    // Below minimum - should fail
    assert!(
        validate_thread_count(MIN_WORKER_THREADS - 1).is_err(),
        "Should reject thread count below minimum"
    );
    // Zero - should fail
    assert!(
        validate_thread_count(0).is_err(),
        "Should reject zero thread count"
    );
}

#[test]
fn test_thread_count_at_maximum() {
    assert!(
        validate_thread_count(MAX_WORKER_THREADS).is_ok(),
        "Should accept thread count at maximum ({})",
        MAX_WORKER_THREADS
    );
    assert!(
        validate_thread_count(MAX_WORKER_THREADS + 1).is_err(),
        "Should reject thread count above maximum"
    );
}

#[test]
fn test_thread_count_extreme_values() {
    // Each extreme value gets the answer its side of the range calls for, as InvalidData.
    for (count, ok) in [
        (usize::MIN, false),
        (usize::MAX, false),
        (MAX_WORKER_THREADS / 2, true),
        (MAX_WORKER_THREADS * 2, false),
    ] {
        match validate_thread_count(count) {
            Ok(()) => assert!(ok, "thread count {count} should be rejected"),
            Err(BitvueError::InvalidData(_)) => assert!(!ok, "thread count {count} is valid"),
            Err(e) => panic!("Unexpected error type for thread count {count}: {e:?}"),
        }
    }
}

// ============================================================================
// Category 2: Buffer Size Validation
// ============================================================================

#[test]
fn test_buffer_size_boundaries() {
    assert!(
        validate_buffer_size(MAX_BUFFER_SIZE).is_ok(),
        "Should accept buffer at MAX_BUFFER_SIZE"
    );
    assert!(
        validate_buffer_size(MAX_BUFFER_SIZE + 1).is_err(),
        "Should reject buffer above MAX_BUFFER_SIZE"
    );
    // Zero: there is no lower bound, an empty buffer is accepted.
    assert!(validate_buffer_size(0).is_ok());
}

#[test]
fn test_buffer_size_practical_limits() {
    let practical_sizes = [
        1024,              // 1 KB
        1024 * 1024,       // 1 MB
        4 * 1024 * 1024,   // 4 MB
        16 * 1024 * 1024,  // 16 MB
        64 * 1024 * 1024,  // 64 MB
        100 * 1024 * 1024, // 100 MB (MAX_BUFFER_SIZE)
    ];
    for &size in &practical_sizes {
        assert!(
            validate_buffer_size(size).is_ok(),
            "Should accept practical buffer size {} bytes",
            size
        );
    }
}

#[test]
fn test_buffer_size_overflow_scenarios() {
    // The validation compares, it does no arithmetic on the input: the largest values are
    // rejected rather than wrapping around into the accepted range.
    assert!(validate_buffer_size(usize::MAX).is_err());
    assert!(validate_buffer_size(usize::MAX / 2 + 1).is_err());
    assert!(MAX_BUFFER_SIZE.checked_add(1).is_some());
    assert!(MAX_BUFFER_SIZE.checked_mul(2).is_some());
}

// ============================================================================
// Category 3: Cache Size Validation
// ============================================================================

#[test]
fn test_cache_size_boundaries() {
    assert!(
        validate_cache_size(MAX_CACHE_ENTRIES).is_ok(),
        "Should accept cache at MAX_CACHE_ENTRIES"
    );
    assert!(
        validate_cache_size(MAX_CACHE_ENTRIES + 1).is_err(),
        "Should reject cache above MAX_CACHE_ENTRIES"
    );
}

#[test]
fn test_cache_size_practical_values() {
    for &size in &[1, 10, 100, 500, 1000] {
        assert!(
            validate_cache_size(size).is_ok(),
            "Should accept practical cache size {} entries",
            size
        );
    }
}

#[test]
fn test_cache_size_zero() {
    // There is no lower bound: a zero-entry (disabled) cache is accepted.
    assert!(validate_cache_size(0).is_ok());
}

// ============================================================================
// Category 4: File Size Limits
// ============================================================================

#[test]
fn test_file_size_boundaries() {
    assert_eq!(
        MAX_FILE_SIZE,
        2 * 1024 * 1024 * 1024,
        "MAX_FILE_SIZE should be exactly 2 GB"
    );
    assert!(MAX_FILE_SIZE < u64::MAX, "MAX_FILE_SIZE should fit in u64");
    assert!(
        MAX_FILE_SIZE >= 1_000_000_000,
        "MAX_FILE_SIZE should be at least 1 GB"
    );
}

#[test]
fn test_file_size_practical_videos() {
    // Seconds of raw RGB24 video that fit: 4K@60 is about 4 s, 1080p@30 about 11 s. The limit is
    // for compressed files, not raw frames, so this only pins those numbers.
    let max_4k_duration_sec = MAX_FILE_SIZE / (3840 * 2160 * 3 * 60);
    assert_eq!(max_4k_duration_sec, 1);
    let max_1080p_duration_sec = MAX_FILE_SIZE / (1920 * 1080 * 3 * 30);
    assert_eq!(max_1080p_duration_sec, 11);
}

#[test]
fn test_file_size_comparison() {
    let file_sizes = [
        0u64,
        1,
        1024,
        MAX_FILE_SIZE - 1,
        MAX_FILE_SIZE,
        MAX_FILE_SIZE + 1,
        u64::MAX,
    ];
    let too_large: Vec<bool> = file_sizes.iter().map(|&s| s > MAX_FILE_SIZE).collect();
    assert_eq!(
        too_large,
        [false, false, false, false, false, true, true],
        "only sizes above the limit are too large"
    );
}

// ============================================================================
// Category 5: Frame Count Limits
// ============================================================================

#[test]
fn test_frame_count_boundaries() {
    assert_eq!(
        MAX_FRAMES_PER_FILE, 100_000,
        "MAX_FRAMES_PER_FILE should be 100,000"
    );
    // 100,000 frames at 60fps ≈ 27 minutes
    let max_duration_min = (MAX_FRAMES_PER_FILE as f64) / 60.0 / 60.0;
    assert!(
        max_duration_min >= 27.0,
        "MAX_FRAMES_PER_FILE should allow at least 27 minutes at 60fps, got {max_duration_min}"
    );
}

#[test]
fn test_frame_count_arithmetic() {
    // The product of the two limits still fits a u64, so a total computed from both cannot wrap.
    let total = (MAX_FRAMES_PER_FILE as u64).checked_mul(MAX_FRAME_SIZE as u64);
    assert_eq!(total, Some(100_000 * 100 * 1024 * 1024));
}

#[test]
fn test_frame_count_vs_fps() {
    for fps in [24, 30, 60, 120] {
        let max_duration_sec = MAX_FRAMES_PER_FILE / fps;
        assert!(
            max_duration_sec > 60,
            "At {}fps, should handle at least 1 minute of video",
            fps
        );
    }
}

// ============================================================================
// Category 6: Frame Size Limits
// ============================================================================

#[test]
fn test_frame_size_boundaries() {
    assert_eq!(
        MAX_FRAME_SIZE,
        100 * 1024 * 1024,
        "MAX_FRAME_SIZE should be 100 MB"
    );
    assert!(
        MAX_FRAME_SIZE > (10 * 1024 * 1024),
        "MAX_FRAME_SIZE should accommodate large frames"
    );
    assert!(
        u32::try_from(MAX_FRAME_SIZE).is_ok(),
        "MAX_FRAME_SIZE should fit in usize on 32-bit platforms too"
    );
}

#[test]
fn test_frame_size_vs_resolution() {
    // 4K YUV420: 3840*2160*1.5 ≈ 12.4 MB
    let frame_4k_yuv420 = 3840 * 2160 * 3 / 2;
    assert!(
        MAX_FRAME_SIZE > frame_4k_yuv420,
        "MAX_FRAME_SIZE should accommodate 4K YUV420 frames"
    );
    // 8K YUV420: 7680*4320*1.5 ≈ 49.8 MB
    let frame_8k_yuv420 = 7680 * 4320 * 3 / 2;
    assert!(
        MAX_FRAME_SIZE > frame_8k_yuv420,
        "MAX_FRAME_SIZE should accommodate 8K YUV420 frames"
    );
}

// ============================================================================
// Category 7: Recursion Depth Limits
// ============================================================================

#[test]
fn test_recursion_depth_boundaries() {
    assert_eq!(
        MAX_RECURSION_DEPTH, 100,
        "MAX_RECURSION_DEPTH should be 100"
    );
    assert!(
        MAX_RECURSION_DEPTH > 10,
        "MAX_RECURSION_DEPTH should accommodate typical AV1 nesting"
    );
}

#[test]
fn test_recursion_depth_stack_usage() {
    // At 1 KB per frame the deepest allowed recursion stays far below an 8 MB stack.
    let max_stack_usage = MAX_RECURSION_DEPTH * 1024;
    assert!(
        max_stack_usage < 8 * 1024 * 1024,
        "MAX_RECURSION_DEPTH should use less than 8 MB stack"
    );
}

// ============================================================================
// Category 8: Grid Dimension Limits
// ============================================================================

#[test]
fn test_grid_blocks_boundaries() {
    assert_eq!(
        MAX_GRID_BLOCKS,
        512 * 512,
        "MAX_GRID_BLOCKS should be 262,144 (512x512)"
    );
    // For 8K (7680x4320) with 16x16 blocks: 480x270 = 129,600 blocks
    let blocks_8k = 7680usize.div_ceil(16) * 4320usize.div_ceil(16);
    assert_eq!(blocks_8k, 129_600);
    assert!(
        MAX_GRID_BLOCKS > blocks_8k,
        "MAX_GRID_BLOCKS should accommodate 8K resolution with 16x16 blocks"
    );
}

#[test]
fn test_grid_dimension_boundaries() {
    assert_eq!(MAX_GRID_DIMENSION, 512, "MAX_GRID_DIMENSION should be 512");
    // For 16x16 blocks, 512 blocks * 16 pixels = 8192 pixels
    let max_pixels = MAX_GRID_DIMENSION as u64 * 16;
    assert!(
        max_pixels >= 8192,
        "MAX_GRID_DIMENSION should allow 8K resolution"
    );
}

#[test]
fn test_grid_blocks_vs_dimension() {
    let max_blocks_from_dim = MAX_GRID_DIMENSION as usize * MAX_GRID_DIMENSION as usize;
    assert_eq!(
        MAX_GRID_BLOCKS, max_blocks_from_dim,
        "MAX_GRID_BLOCKS should equal MAX_GRID_DIMENSION^2"
    );
}

// ============================================================================
// Category 9: Arithmetic Overflow Protection
// ============================================================================

#[test]
fn test_multiplication_overflow() {
    // width * height of the largest grid-sized frames fits a u32, so neither a u32 nor a usize
    // product can wrap.
    for (width, height) in [(1920u32, 1080u32), (3840, 2160), (7680, 4320), (8192, 8192)] {
        assert!(width.checked_mul(height).is_some(), "{width}x{height}");
    }
}

#[test]
fn test_addition_overflow() {
    // An offset one past each boundary neither wraps nor slips under the buffer limit.
    for (offset, ok) in [
        (0usize, true),
        (MAX_BUFFER_SIZE - 1, true),
        (MAX_BUFFER_SIZE, false),
    ] {
        let next = offset.checked_add(1).expect("no wrap near the limit");
        assert_eq!(
            validate_buffer_size(next).is_ok(),
            ok,
            "offset {offset} + 1"
        );
    }
}

#[test]
fn test_type_conversion_limits() {
    // u32 to usize
    assert_eq!(
        u32::try_from(MAX_FRAME_SIZE).map(|v| v as usize),
        Ok(MAX_FRAME_SIZE)
    );
    // u64 to usize: 2 GB fits a 64-bit usize; on 32-bit it would not.
    #[cfg(target_pointer_width = "64")]
    assert_eq!(usize::try_from(MAX_FILE_SIZE), Ok(2 * 1024 * 1024 * 1024));
    #[cfg(target_pointer_width = "32")]
    assert!(usize::try_from(MAX_FILE_SIZE).is_err());
}

// ============================================================================
// Category 10: Constant Consistency
// ============================================================================

#[test]
fn test_limit_relationships() {
    assert!(
        (MAX_FRAME_SIZE as u64) < MAX_FILE_SIZE,
        "Single frame should be smaller than max file"
    );
    // MAX_FRAMES_PER_FILE frames of 1 MB would exceed MAX_FILE_SIZE: the two limits are not
    // derived from each other and are validated independently.
    let typical_frame_size = 1024 * 1024;
    let estimated_total = (MAX_FRAMES_PER_FILE as u64) * typical_frame_size;
    assert!(estimated_total > MAX_FILE_SIZE);
}

#[test]
fn test_limit_reasonableness() {
    assert!(MAX_WORKER_THREADS >= 4, "Should support at least 4 threads");
    assert!(
        MAX_WORKER_THREADS <= 128,
        "Should not support excessive threads"
    );
    assert!(
        MAX_BUFFER_SIZE >= 1024 * 1024,
        "Should support at least 1 MB buffers"
    );
    assert!(
        MAX_BUFFER_SIZE <= 1024 * 1024 * 1024,
        "Should not support excessive buffers"
    );
    assert!(
        MAX_FILE_SIZE >= 100 * 1024 * 1024,
        "Should support at least 100 MB files"
    );
    assert!(
        MAX_FILE_SIZE <= 10 * 1024 * 1024 * 1024,
        "Should not support excessive files"
    );
}

#[test]
fn test_limit_documentation_consistency() {
    assert_eq!(MAX_WORKER_THREADS, 32, "Comment says 32 threads");
    assert_eq!(MIN_WORKER_THREADS, 1, "Comment says minimum 1");
    assert_eq!(MAX_CACHE_ENTRIES, 1000, "Comment says 1000 entries");
    assert_eq!(MAX_BUFFER_SIZE, 100 * 1024 * 1024, "Comment says 100 MB");
    assert_eq!(MAX_FILE_SIZE, 2 * 1024 * 1024 * 1024, "Comment says 2 GB");
    assert_eq!(MAX_FRAMES_PER_FILE, 100_000, "Comment says 100,000");
    assert_eq!(MAX_FRAME_SIZE, 100 * 1024 * 1024, "Comment says 100 MB");
    assert_eq!(MAX_RECURSION_DEPTH, 100, "Comment says 100");
    assert_eq!(MAX_GRID_BLOCKS, 512 * 512, "Comment says 512x512");
    assert_eq!(MAX_GRID_DIMENSION, 512, "Comment says 512");
}

// ============================================================================
// Category 11: Validation Error Messages
// ============================================================================

#[test]
fn test_validation_error_messages() {
    assert_eq!(
        invalid_data_message(validate_thread_count(0)),
        "Thread count 0 is below minimum 1"
    );
    assert_eq!(
        invalid_data_message(validate_thread_count(MAX_WORKER_THREADS + 1)),
        "Thread count 33 exceeds maximum 32"
    );
    assert_eq!(
        invalid_data_message(validate_buffer_size(MAX_BUFFER_SIZE + 1)),
        "Buffer size 104857601 bytes exceeds maximum 104857600 bytes"
    );
    assert_eq!(
        invalid_data_message(validate_cache_size(MAX_CACHE_ENTRIES + 1)),
        "Cache size 1001 entries exceeds maximum 1000 entries"
    );
}

// ============================================================================
// Category 12: Edge Case Combinations
// ============================================================================

#[test]
fn test_combined_validations() {
    assert!(
        validate_thread_count(4).is_ok(),
        "4 threads should be valid"
    );
    assert!(
        validate_buffer_size(10 * 1024 * 1024).is_ok(),
        "10 MB buffer should be valid"
    );
    assert!(
        validate_cache_size(100).is_ok(),
        "100 cache entries should be valid"
    );
    for result in [
        validate_thread_count(0),
        validate_buffer_size(MAX_BUFFER_SIZE + 1),
        validate_cache_size(MAX_CACHE_ENTRIES + 1),
    ] {
        assert!(result.is_err(), "Invalid configurations should fail");
    }
}

#[test]
fn test_limit_cross_product() {
    let thread_count = 4;
    let buffer_size = 10 * 1024 * 1024;
    let cache_entries = 100;
    assert!(validate_thread_count(thread_count).is_ok());
    assert!(validate_buffer_size(buffer_size).is_ok());
    assert!(validate_cache_size(cache_entries).is_ok());
    // Total memory usage should be reasonable
    let total_memory = (thread_count * buffer_size) + (cache_entries * buffer_size);
    assert!(
        total_memory < 10 * 1024 * 1024 * 1024,
        "Total memory usage should be reasonable for typical systems"
    );
}
