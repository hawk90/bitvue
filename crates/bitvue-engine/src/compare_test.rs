// Compare module tests
//
// Per generate-tests skill: Arrange-Act-Assert pattern with fixtures
// and edge case coverage.

use super::*;
use crate::{FrameIndexMap, SyncMode};
use crate::frame_identity::FrameMetadata;

// ============================================================================
// Fixtures
// ============================================================================

/// Create test FrameIndexMap for stream A
fn create_test_frame_map_a() -> FrameIndexMap {
    let mut frames = Vec::new();
    for i in 0..100 {
        frames.push(FrameMetadata {
            pts: Some(1000 + i as u64 * 33), // ~30fps
            dts: Some(i as u64 * 33),
        });
    }
    FrameIndexMap::new(&frames)
}

/// Create test FrameIndexMap for stream B
fn create_test_frame_map_b() -> FrameIndexMap {
    let mut frames = Vec::new();
    for i in 0..100 {
        frames.push(FrameMetadata {
            pts: Some(1000 + i as u64 * 33),
            dts: Some(i as u64 * 33),
        });
    }
    FrameIndexMap::new(&frames)
}

/// Create test FrameIndexMap with offset
fn create_test_frame_map_b_offset(offset_ticks: u64) -> FrameIndexMap {
    let mut frames = Vec::new();
    for i in 0..100 {
        frames.push(FrameMetadata {
            pts: Some(1000 + i as u64 * 33 + offset_ticks),
            dts: Some(i as u64 * 33),
        });
    }
    FrameIndexMap::new(&frames)
}

/// Create test FrameIndexMap with gaps
fn create_test_frame_map_with_gaps() -> FrameIndexMap {
    let mut frames = Vec::new();
    // Frames 0-9
    for i in 0..10 {
        frames.push(FrameMetadata {
            pts: Some(i as u64 * 33),
            dts: Some(i as u64 * 33),
        });
    }
    // Frames 20-29 (gap at 10-19)
    for i in 20..30 {
        frames.push(FrameMetadata {
            pts: Some(i as u64 * 33),
            dts: Some(i as u64 * 33),
        });
    }
    FrameIndexMap::new(&frames)
}

/// Create shorter FrameIndexMap (50 frames)
fn create_test_frame_map_b_short() -> FrameIndexMap {
    let mut frames = Vec::new();
    for i in 0..50 {
        frames.push(FrameMetadata {
            pts: Some(1000 + i as u64 * 33),
            dts: Some(i as u64 * 33),
        });
    }
    FrameIndexMap::new(&frames)
}

// ============================================================================
// ResolutionInfo Tests
// ============================================================================

#[cfg(test)]
mod resolution_info_tests {
    use super::*;

    #[test]
    fn test_resolution_info_new() {
        // Arrange & Act
        let info = ResolutionInfo::new((1920, 1080), (1920, 1080));

        // Assert
        assert_eq!(info.stream_a, (1920, 1080));
        assert_eq!(info.stream_b, (1920, 1080));
        assert_eq!(info.tolerance, 0.05);
    }

    #[test]
    fn test_resolution_info_exact_match() {
        // Arrange
        let info = ResolutionInfo::new((1920, 1080), (1920, 1080));

        // Act & Assert
        assert!(info.is_exact_match());
        assert!(info.is_compatible());
        assert_eq!(info.mismatch_percentage(), 0.0);
        assert_eq!(info.scale_indicator(), "1:1");
    }

    #[test]
    fn test_resolution_info_within_tolerance() {
        // Arrange - 1920x1080 vs 1920x1079 (1 pixel diff, < 5%)
        let info = ResolutionInfo::new((1920, 1080), (1920, 1079));

        // Act
        let mismatch = info.mismatch_percentage();

        // Assert
        assert!(mismatch < 0.05); // Less than 5%
        assert!(info.is_compatible());
        assert!(!info.is_exact_match());
    }

    #[test]
    fn test_resolution_info_outside_tolerance() {
        // Arrange - 1920x1080 vs 1280x720 (much larger difference)
        let info = ResolutionInfo::new((1920, 1080), (1280, 720));

        // Act & Assert
        assert!(!info.is_compatible());
        assert!(info.mismatch_percentage() > 0.05);
    }

    #[test]
    fn test_resolution_info_zero_resolution() {
        // Arrange
        let info = ResolutionInfo::new((0, 0), (0, 0));

        // Act & Assert
        assert_eq!(info.mismatch_percentage(), 0.0);
        assert!(info.is_compatible());
    }

    #[test]
    fn test_resolution_info_scale_indicator() {
        // Arrange
        let info = ResolutionInfo::new((1920, 1080), (1280, 720));

        // Act
        let indicator = info.scale_indicator();

        // Assert
        assert!(indicator.contains("1920x1080"));
        assert!(indicator.contains("1280x720"));
        assert!(indicator.contains("vs"));
    }
}

// ============================================================================
// AlignmentQuality Tests
// ============================================================================

#[cfg(test)]
mod alignment_quality_tests {
    use super::*;

    #[test]
    fn test_alignment_quality_exact() {
        // Arrange & Act
        let quality = AlignmentQuality::Exact;

        // Assert
        assert_eq!(quality.display_text(), "Exact");
        assert_eq!(quality.color_hint(), AlignmentQualityColor::Green);
    }

    #[test]
    fn test_alignment_quality_nearest() {
        // Arrange & Act
        let quality = AlignmentQuality::Nearest;

        // Assert
        assert_eq!(quality.display_text(), "Nearest");
        assert_eq!(quality.color_hint(), AlignmentQualityColor::Yellow);
    }

    #[test]
    fn test_alignment_quality_gap() {
        // Arrange & Act
        let quality = AlignmentQuality::Gap;

        // Assert
        assert_eq!(quality.display_text(), "Gap");
        assert_eq!(quality.color_hint(), AlignmentQualityColor::Red);
    }
}

// ============================================================================
// SyncControls Tests
// ============================================================================

#[cfg(test)]
mod sync_controls_tests {
    use super::*;

    #[test]
    fn test_sync_controls_new() {
        // Arrange & Act
        let controls = SyncControls::new();

        // Assert
        assert_eq!(controls.mode, SyncMode::Off);
        assert!(!controls.manual_offset_enabled);
        assert_eq!(controls.manual_offset, 0);
        assert!(!controls.show_alignment_info);
    }

    #[test]
    fn test_sync_controls_default() {
        // Arrange & Act
        let controls = SyncControls::default();

        // Assert
        assert_eq!(controls.mode, SyncMode::Off);
    }

    #[test]
    fn test_sync_controls_toggle_sync() {
        // Arrange
        let mut controls = SyncControls::new();

        // Act - Off to Playhead
        controls.toggle_sync();

        // Assert
        assert_eq!(controls.mode, SyncMode::Playhead);

        // Act - Playhead to Full
        controls.toggle_sync();

        // Assert
        assert_eq!(controls.mode, SyncMode::Full);

        // Act - Full to Off
        controls.toggle_sync();

        // Assert
        assert_eq!(controls.mode, SyncMode::Off);
    }

    #[test]
    fn test_sync_controls_set_mode() {
        // Arrange
        let mut controls = SyncControls::new();

        // Act
        controls.set_mode(SyncMode::Full);

        // Assert
        assert_eq!(controls.mode, SyncMode::Full);
    }

    #[test]
    fn test_sync_controls_manual_offset() {
        // Arrange
        let mut controls = SyncControls::new();

        // Act - Enable manual offset
        controls.enable_manual_offset();
        assert!(controls.manual_offset_enabled);

        // Act - Set offset
        controls.set_offset(5);
        assert_eq!(controls.manual_offset, 5);

        // Act - Adjust offset
        controls.adjust_offset(2);
        assert_eq!(controls.manual_offset, 7);

        // Act - Disable
        controls.disable_manual_offset();

        // Assert
        assert!(!controls.manual_offset_enabled);
        assert_eq!(controls.manual_offset, 0);
    }

    #[test]
    fn test_sync_controls_reset_offset() {
        // Arrange
        let mut controls = SyncControls::new();
        controls.set_offset(10);

        // Act
        controls.reset_offset();

        // Assert
        assert_eq!(controls.manual_offset, 0);
    }

    #[test]
    fn test_sync_controls_toggle_alignment_info() {
        // Arrange
        let mut controls = SyncControls::new();
        assert!(!controls.show_alignment_info);

        // Act
        controls.toggle_alignment_info();

        // Assert
        assert!(controls.show_alignment_info);

        // Act - Toggle again
        controls.toggle_alignment_info();

        // Assert
        assert!(!controls.show_alignment_info);
    }

    #[test]
    fn test_sync_controls_offset_saturation() {
        // Arrange
        let mut controls = SyncControls::new();
        controls.manual_offset = i32::MAX;

        // Act - Should saturate
        controls.adjust_offset(1);

        // Assert
        assert_eq!(controls.manual_offset, i32::MAX);
    }
}

// ============================================================================
// CompareWorkspace Tests
// ============================================================================

#[cfg(test)]
mod compare_workspace_tests {
    use super::*;

    #[test]
    fn test_compare_workspace_new() {
        // Arrange
        let stream_a = create_test_frame_map_a();
        let stream_b = create_test_frame_map_b();

        // Act
        let workspace = CompareWorkspace::new(stream_a, stream_b, (1920, 1080), (1920, 1080));

        // Assert
        assert_eq!(workspace.manual_offset, 0);
        assert_eq!(workspace.sync_mode, SyncMode::Off);
        assert!(workspace.resolution_info.is_compatible());
    }

    #[test]
    fn test_compare_workspace_resolution_mismatch() {
        // Arrange
        let stream_a = create_test_frame_map_a();
        let stream_b = create_test_frame_map_b();

        // Act
        let workspace = CompareWorkspace::new(stream_a, stream_b, (1920, 1080), (1280, 720));

        // Assert
        assert!(!workspace.resolution_info.is_compatible());
        assert!(!workspace.is_diff_enabled());
        assert!(workspace.disable_reason.is_some());
        assert!(workspace.disable_reason.unwrap().contains("Resolution mismatch"));
    }

    #[test]
    fn test_compare_workspace_set_sync_mode() {
        // Arrange
        let stream_a = create_test_frame_map_a();
        let stream_b = create_test_frame_map_b();
        let mut workspace = CompareWorkspace::new(stream_a.clone(), stream_b.clone(), (1920, 1080), (1920, 1080));

        // Act
        workspace.set_sync_mode(SyncMode::Full);

        // Assert
        assert_eq!(workspace.sync_mode(), SyncMode::Full);
    }

    #[test]
    fn test_compare_workspace_manual_offset() {
        // Arrange
        let stream_a = create_test_frame_map_a();
        let stream_b = create_test_frame_map_b();
        let mut workspace = CompareWorkspace::new(stream_a.clone(), stream_b.clone(), (1920, 1080), (1920, 1080));

        // Act
        workspace.set_manual_offset(5);

        // Assert
        assert_eq!(workspace.manual_offset(), 5);

        // Act - Adjust
        workspace.adjust_offset(2);

        // Assert
        assert_eq!(workspace.manual_offset(), 7);

        // Act - Reset
        workspace.reset_offset();

        // Assert
        assert_eq!(workspace.manual_offset(), 0);
    }

    #[test]
    fn test_compare_workspace_total_frames() {
        // Arrange
        let stream_a = create_test_frame_map_a(); // 100 frames
        let stream_b_short = create_test_frame_map_b_short(); // 50 frames

        // Act
        let workspace = CompareWorkspace::new(stream_a, stream_b_short, (1920, 1080), (1920, 1080));

        // Assert - Should be max of both
        assert_eq!(workspace.total_frames(), 100);
    }

    #[test]
    fn test_compare_workspace_get_aligned_frame() {
        // Arrange
        let stream_a = create_test_frame_map_a();
        let stream_b = create_test_frame_map_b();
        let workspace = CompareWorkspace::new(stream_a, stream_b, (1920, 1080), (1920, 1080));

        // Act
        let result = workspace.get_aligned_frame(0);

        // Assert - Should find matching frame
        assert!(result.is_some());
        let (b_idx, quality) = result.unwrap();
        assert_eq!(b_idx, 0);
        assert_eq!(quality, AlignmentQuality::Exact);
    }

    #[test]
    fn test_compare_workspace_get_aligned_frame_with_offset() {
        // Arrange
        let stream_a = create_test_frame_map_a();
        let stream_b = create_test_frame_map_b();
        let mut workspace = CompareWorkspace::new(stream_a, stream_b, (1920, 1080), (1920, 1080));
        workspace.set_manual_offset(5);

        // Act
        let result = workspace.get_aligned_frame(0);

        // Assert - Should align to frame 5 in B
        assert!(result.is_some());
        let (b_idx, _) = result.unwrap();
        assert_eq!(b_idx, 5);
    }

    #[test]
    fn test_compare_workspace_get_aligned_frame_not_found() {
        // Arrange
        let stream_a = create_test_frame_map_a(); // 100 frames
        let stream_b = create_test_frame_map_b();
        let workspace = CompareWorkspace::new(stream_a, stream_b, (1920, 1080), (1920, 1080));

        // Act - Frame beyond range
        let result = workspace.get_aligned_frame(200);

        // Assert
        assert!(result.is_none());
    }

    #[test]
    fn test_compare_workspace_resolution_info() {
        // Arrange
        let stream_a = create_test_frame_map_a();
        let stream_b = create_test_frame_map_b();
        let workspace = CompareWorkspace::new(stream_a, stream_b, (1920, 1080), (1920, 1080));

        // Act
        let info = workspace.resolution_info();

        // Assert
        assert_eq!(info.stream_a, (1920, 1080));
        assert_eq!(info.stream_b, (1920, 1080));
    }

    #[test]
    fn test_compare_workspace_diff_enabled() {
        // Arrange
        let stream_a = create_test_frame_map_a();
        let stream_b = create_test_frame_map_b();

        // Act - Same resolution
        let workspace = CompareWorkspace::new(stream_a, stream_b, (1920, 1080), (1920, 1080));

        // Assert
        assert!(workspace.is_diff_enabled());
        assert!(workspace.disable_reason().is_none());
    }
}

// ============================================================================
// Edge Cases
// ============================================================================

#[cfg(test)]
mod edge_case_tests {
    use super::*;

    #[test]
    fn test_resolution_info_both_zero() {
        // Arrange & Act
        let info = ResolutionInfo::new((0, 0), (0, 0));

        // Assert
        assert_eq!(info.mismatch_percentage(), 0.0);
        assert!(info.is_compatible());
    }

    #[test]
    fn test_resolution_info_one_zero() {
        // Arrange & Act
        let info = ResolutionInfo::new((1920, 1080), (0, 0));

        // Assert
        assert!(info.mismatch_percentage() > 0.99); // Almost 100% mismatch
        assert!(!info.is_compatible());
    }

    #[test]
    fn test_sync_controls_negative_offset() {
        // Arrange
        let mut controls = SyncControls::new();

        // Act
        controls.set_offset(-10);

        // Assert
        assert_eq!(controls.manual_offset, -10);

        // Act - Adjust negative
        controls.adjust_offset(-5);

        // Assert
        assert_eq!(controls.manual_offset, -15);
    }

    #[test]
    fn test_compare_workspace_negative_offset() {
        // Arrange
        let stream_a = create_test_frame_map_a();
        let stream_b = create_test_frame_map_b();
        let mut workspace = CompareWorkspace::new(stream_a, stream_b, (1920, 1080), (1920, 1080));

        // Act
        workspace.set_manual_offset(-5);

        // Assert
        assert_eq!(workspace.manual_offset(), -5);

        // Frame 0 - 5 = -5 falls before the first frame: no partner, not clamped to 0 (#758)
        assert_eq!(workspace.get_aligned_frame(0), None);
        assert_eq!(workspace.get_aligned_frame(4), None);
        assert_eq!(workspace.get_aligned_frame(5).map(|(b, _)| b), Some(0));
    }

    #[test]
    fn test_compare_workspace_different_framerates() {
        // Arrange - Different timing between streams with large offset
        let stream_a = create_test_frame_map_a();
        let stream_b = create_test_frame_map_b_offset(3000); // ~3 second offset
        let workspace = CompareWorkspace::new(stream_a, stream_b, (1920, 1080), (1920, 1080));

        // Act - Try to get aligned frame for stream A frame 0 (PTS=1000)
        // Stream B starts at PTS=4000, so no close match exists
        let result = workspace.get_aligned_frame(0);

        // Assert - With such large offset, no alignment is found
        // This is correct behavior: 3000 ticks (~3 seconds) is too large for matching
        assert!(result.is_none());
    }
}


// ============================================================================
// get_aligned_frame index arithmetic (#758)
// ============================================================================

#[cfg(test)]
mod aligned_frame_offset_tests {
    use super::*;
    use proptest::prelude::*;

    /// `n` frames, ~30fps PTS starting at 1000.
    fn frames(n: usize) -> FrameIndexMap {
        let metadata: Vec<FrameMetadata> = (0..n)
            .map(|i| FrameMetadata {
                pts: Some(1000 + i as u64 * 33),
                dts: Some(i as u64 * 33),
            })
            .collect();
        FrameIndexMap::new(&metadata)
    }

    fn workspace(a: usize, b: usize, offset: i32) -> CompareWorkspace {
        let mut workspace = CompareWorkspace::new(frames(a), frames(b), (64, 64), (64, 64));
        workspace.set_manual_offset(offset);
        workspace
    }

    /// Exact model: A and B share PTS, so A frame `i` pairs with B frame `i` while both exist.
    /// With an offset, A frame `a` takes the partner of A frame `a + offset`, computed in
    /// unbounded integers; outside `0..min(a_len, b_len)` there is no partner.
    fn model(a_len: usize, b_len: usize, offset: i32, a: usize) -> Option<usize> {
        let target = a as i128 + offset as i128;
        (0..a_len.min(b_len) as i128)
            .contains(&target)
            .then_some(target as usize)
    }

    fn partner(workspace: &CompareWorkspace, a: usize) -> Option<usize> {
        workspace.get_aligned_frame(a).map(|(b, quality)| {
            assert_eq!(quality, AlignmentQuality::Exact, "identical PTS pair exactly");
            b
        })
    }

    /// Indices that do not fit in `i32` are not truncated: `usize::MAX` used to wrap to -1 and
    /// clamp to B frame 0, and `2^32 + 1` used to become frame 1.
    #[test]
    fn huge_indices_have_no_partner_instead_of_wrapping() {
        let ws = workspace(10, 10, 0);
        assert_eq!(partner(&ws, usize::MAX), None);
        assert_eq!(partner(&ws, usize::MAX - 1), None);
        #[cfg(target_pointer_width = "64")]
        {
            assert_eq!(partner(&ws, (1usize << 32) + 1), None);
            assert_eq!(partner(&ws, 1usize << 32), None);
            assert_eq!(partner(&ws, (1usize << 31) + 3), None);
        }
        let ws = workspace(10, 10, -1);
        assert_eq!(partner(&ws, usize::MAX), None);
    }

    /// Offset addition does not overflow: `i32::MAX` used to panic ("attempt to add with
    /// overflow") in debug builds and wrap in release.
    #[test]
    fn extreme_offsets_do_not_overflow() {
        for a in [0usize, 1, 2, 9, 10, i32::MAX as usize, usize::MAX] {
            assert_eq!(partner(&workspace(10, 10, i32::MAX), a), None, "MAX a={a}");
            assert_eq!(partner(&workspace(10, 10, i32::MIN), a), None, "MIN a={a}");
        }
        // i32::MIN + a lands back inside the stream only when a is large enough.
        let back = (i32::MIN as i64).unsigned_abs() as usize;
        let ws = workspace(10, 10, i32::MIN);
        assert_eq!(partner(&ws, back), Some(0));
        assert_eq!(partner(&ws, back + 9), Some(9));
        assert_eq!(partner(&ws, back + 10), None);
        assert_eq!(partner(&ws, back - 1), None);
    }

    /// A negative offset pushing the A frame before the start leaves it without a partner
    /// (consistent with debug-YUV's "before the reference" handling, #760/#761), instead of
    /// pairing every such frame with B frame 0.
    #[test]
    fn negative_offset_frames_before_the_start_have_no_partner() {
        let ws = workspace(10, 10, -5);
        for a in 0..5 {
            assert_eq!(partner(&ws, a), None, "a={a}");
        }
        for a in 5..15 {
            assert_eq!(partner(&ws, a), Some(a - 5), "a={a}");
        }
        assert_eq!(partner(&ws, 15), None);
    }

    /// Boundary table: partner exactly at B's first frame, last frame, one past the last, and
    /// one before the first, for offsets 0 and +-1; B shorter than A, longer than A, equal.
    #[test]
    fn partner_boundaries_at_the_first_and_last_frame() {
        for (a_len, b_len) in [(10usize, 10usize), (10, 6), (6, 10), (1, 1)] {
            let last = a_len.min(b_len) - 1;
            for offset in [-1i32, 0, 1] {
                let ws = workspace(a_len, b_len, offset);
                // The A index whose shifted index is 0 / last / last+1 / -1 (when it is >= 0).
                for (target, expected) in [
                    (0i64, Some(0usize)),
                    (last as i64, Some(last)),
                    (last as i64 + 1, None),
                    (-1, None),
                ] {
                    let a = target - offset as i64;
                    if a < 0 {
                        continue;
                    }
                    assert_eq!(
                        partner(&ws, a as usize),
                        expected,
                        "a_len={a_len} b_len={b_len} offset={offset} target={target}"
                    );
                }
                assert_eq!(partner(&ws, a_len), model(a_len, b_len, offset, a_len));
                assert_eq!(partner(&ws, a_len - 1), model(a_len, b_len, offset, a_len - 1));
            }
        }
    }

    /// Equivalence classes over the shifted index `a + offset`: negative, in range, past the
    /// end of the shorter stream, past `usize::MAX`.
    #[test]
    fn equivalence_classes_of_the_shifted_index() {
        let ws = workspace(8, 5, 3);
        assert_eq!(partner(&ws, 0), Some(3)); // in range
        assert_eq!(partner(&ws, 1), Some(4)); // last B frame
        assert_eq!(partner(&ws, 2), None); // past B, A still has frames
        assert_eq!(partner(&ws, usize::MAX - 2), None); // exactly usize::MAX
        assert_eq!(partner(&ws, usize::MAX), None); // past usize::MAX
        let ws = workspace(8, 5, -3);
        assert_eq!(partner(&ws, 2), None); // negative
        assert_eq!(partner(&ws, 3), Some(0));
    }

    proptest! {
        /// `get_aligned_frame` equals the exact unbounded-integer model for arbitrary offsets
        /// and indices, including ones near `usize::MAX` and the `i32` limits.
        #[test]
        fn get_aligned_frame_matches_the_exact_model(
            a_len in 1usize..24,
            b_len in 1usize..24,
            offset in prop_oneof![-40i32..40, any::<i32>(), Just(i32::MIN), Just(i32::MAX)],
            a in prop_oneof![
                0usize..64,
                any::<usize>(),
                (0usize..64).prop_map(|k| usize::MAX - k),
                (0usize..64).prop_map(|k| (i32::MAX as usize).wrapping_add(k)),
            ],
        ) {
            let ws = workspace(a_len, b_len, offset);
            prop_assert_eq!(partner(&ws, a), model(a_len, b_len, offset, a));
        }
    }
}
