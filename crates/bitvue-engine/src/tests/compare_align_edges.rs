//! Compare, alignment, compare cache and picture stats edges (#802 U28).

use crate::alignment::{AlignmentConfidence, AlignmentEngine, AlignmentMethod};
use crate::compare::{AlignmentQuality, CompareWorkspace, ResolutionInfo};
use crate::compare_cache::CompareCacheManager;
use crate::frame_identity::{FrameIndexMap, FrameMetadata};
use crate::picture_stats::{
    PictureStatsFilter, PictureStatsSortColumn, PictureStatsTable, SortDirection,
};
use crate::timeline::{FrameMarker, TimelineFrame};
use proptest::prelude::*;

fn map(pts: &[Option<u64>]) -> FrameIndexMap {
    let frames: Vec<FrameMetadata> = pts
        .iter()
        .map(|&p| FrameMetadata { pts: p, dts: p })
        .collect();
    FrameIndexMap::new(&frames)
}

fn pts_map(pts: &[u64]) -> FrameIndexMap {
    map(&pts.iter().map(|&p| Some(p)).collect::<Vec<_>>())
}

// ---------------------------------------------------------------------------
// Alignment
// ---------------------------------------------------------------------------

#[test]
fn pts_match_prefers_the_closer_later_candidate() {
    // A frame at 1000 is within the threshold (500) of both B=990 and B=1000; the later,
    // exact one must win, leaving B=990 unmatched.
    let a = pts_map(&[0, 1000, 2000, 3000, 4000]);
    let b = pts_map(&[0, 990, 1000, 2000, 3000, 4000]);
    let e = AlignmentEngine::new(&a, &b);
    let pair = e.get_pair_for_a(1).unwrap();
    assert_eq!(pair.stream_b_idx, Some(2));
    assert_eq!(pair.pts_delta, Some(0));
    let unmatched = e.get_pair_for_b(1).unwrap();
    assert_eq!((unmatched.stream_a_idx, unmatched.has_gap), (None, true));
    assert_eq!(e.gap_count, 1);
    assert_eq!(e.method, AlignmentMethod::PtsNearest);
}

#[test]
fn pts_alignment_keeps_frames_without_a_pts_as_gaps() {
    // #877 repro: A [0, 1, None], B [0]. A's third frame had no pair at all.
    let a = map(&[Some(0), Some(1), None]);
    let b = map(&[Some(0)]);
    let e = AlignmentEngine::new(&a, &b);
    assert_ne!(e.method, AlignmentMethod::DisplayIdx);
    for i in 0..3 {
        assert_eq!(
            e.frame_pairs
                .iter()
                .filter(|p| p.stream_a_idx == Some(i))
                .count(),
            1,
            "A {i}"
        );
    }
    let missing: Vec<usize> = (0..3).filter(|&i| a.get_pts(i).is_none()).collect();
    assert_eq!(missing.len(), 1);
    let pair = e.get_pair_for_a(missing[0]).unwrap();
    assert_eq!(
        (pair.stream_b_idx, pair.pts_delta, pair.has_gap),
        (None, None, true)
    );
    // The same on the B side.
    let e = AlignmentEngine::new(&b, &a);
    let pair = e.get_pair_for_b(missing[0]).unwrap();
    assert_eq!((pair.stream_a_idx, pair.has_gap), (None, true));
    assert_eq!(e.gap_count, 2);
}

#[test]
fn a_repeated_pts_falls_back_to_display_order() {
    // A repeated PTS makes the PTS quality Bad, so PTS alignment (and its skip of zero deltas
    // in the gap threshold) is never reached with one.
    let a = pts_map(&[0, 0, 1000]);
    let b = pts_map(&[0, 1000]);
    let e = AlignmentEngine::new(&a, &b);
    assert_eq!(e.method, AlignmentMethod::DisplayIdx);
    assert_eq!((e.frame_pairs.len(), e.gap_count), (3, 1));
}

#[test]
fn display_idx_fallback_with_a_shorter_stream_a() {
    // No PTS at all: index alignment; the extra B frames are gaps without an A partner.
    let a = map(&[None, None]);
    let b = map(&[None, None, None, None]);
    let e = AlignmentEngine::new(&a, &b);
    assert_eq!(e.method, AlignmentMethod::DisplayIdx);
    let pairs: Vec<_> = e
        .frame_pairs
        .iter()
        .map(|p| (p.stream_a_idx, p.stream_b_idx, p.has_gap))
        .collect();
    assert_eq!(
        pairs,
        vec![
            (Some(0), Some(0), false),
            (Some(1), Some(1), false),
            (None, Some(2), true),
            (None, Some(3), true),
        ]
    );
    assert_eq!(e.gap_percentage(), 50.0);
    assert_eq!(e.confidence(), AlignmentConfidence::Low);
}

#[test]
fn display_idx_confidence_boundary_at_five_percent() {
    // 1 gap in 20 frames is 5%: not below 5%, so Low.
    let a = map(&[None; 19]);
    let b = map(&[None; 20]);
    assert_eq!(
        AlignmentEngine::new(&a, &b).confidence(),
        AlignmentConfidence::Low
    );
    let a = map(&[None; 20]);
    assert_eq!(
        AlignmentEngine::new(&a, &b).confidence(),
        AlignmentConfidence::Medium
    );
}

#[test]
fn empty_streams_align_to_nothing_with_high_confidence() {
    let e = AlignmentEngine::new(&map(&[]), &map(&[]));
    assert!(e.frame_pairs.is_empty());
    assert_eq!(e.confidence(), AlignmentConfidence::High);
    assert_eq!(e.gap_percentage(), 0.0);
}

// ---------------------------------------------------------------------------
// Compare workspace
// ---------------------------------------------------------------------------

#[test]
fn aligned_frame_quality_exact_nearest_and_none() {
    let a = pts_map(&[0, 1000, 2000, 3000]);
    let b = pts_map(&[0, 1000, 2100, 3000]);
    let ws = CompareWorkspace::new(a, b, (64, 64), (64, 64));
    assert_eq!(ws.get_aligned_frame(0), Some((0, AlignmentQuality::Exact)));
    assert_eq!(
        ws.get_aligned_frame(2),
        Some((2, AlignmentQuality::Nearest))
    );
    assert_eq!(ws.get_aligned_frame(9), None);
}

#[test]
fn aligned_frame_with_a_gap_marked_pair() {
    // A pair that has a partner but is flagged as a gap reports Gap quality.
    let mut ws = CompareWorkspace::new(pts_map(&[0, 1000]), pts_map(&[0, 1000]), (8, 8), (8, 8));
    ws.alignment.frame_pairs[1].has_gap = true;
    assert_eq!(ws.get_aligned_frame(1), Some((1, AlignmentQuality::Gap)));
}

#[test]
fn resolution_mismatch_with_a_zero_sized_stream() {
    assert_eq!(
        ResolutionInfo::new((0, 0), (0, 0)).mismatch_percentage(),
        0.0
    );
    // One side empty: the difference is twice the average.
    let r = ResolutionInfo::new((0, 10), (10, 10));
    assert_eq!(r.mismatch_percentage(), 2.0);
    assert!(!r.is_compatible());
    let ws = CompareWorkspace::new(pts_map(&[0]), pts_map(&[0]), (0, 10), (10, 10));
    assert!(!ws.is_diff_enabled());
    assert!(ws.disable_reason().unwrap().contains("200% difference"));
}

// ---------------------------------------------------------------------------
// Compare cache
// ---------------------------------------------------------------------------

#[test]
fn setting_the_same_frame_again_keeps_the_caches() {
    let mut m = CompareCacheManager::new();
    m.set_frame_a(3);
    m.set_frame_b(4);
    m.add_decode_cache_a(3, "p".into(), 100);
    m.add_decode_cache_b(4, "p".into(), 100);
    m.set_frame_a(3);
    m.set_frame_b(4);
    assert_eq!(m.stats_a().valid_entries, 1);
    assert_eq!(m.stats_b().valid_entries, 1);
    // A real change invalidates the frame-bound entries of that stream only.
    m.set_frame_b(5);
    assert_eq!(m.current_frame_b(), Some(5));
    assert_eq!(m.stats_a().valid_entries, 1);
    assert_eq!(m.stats_b().valid_entries, 0);
}

#[test]
fn evict_lru_diff_cleans_the_pair_map() {
    let mut m = CompareCacheManager::new();
    m.add_diff_heatmap_cache(1, 2, "abs".into(), "pts".into(), 64, 1000);
    m.add_diff_heatmap_cache(1, 2, "signed".into(), "pts".into(), 64, 1000);
    m.add_diff_heatmap_cache(3, 4, "abs".into(), "pts".into(), 64, 1000);
    assert_eq!(m.diff_entries_for_pair(1, 2).len(), 2);
    let evicted = m.evict_lru_diff(3000);
    assert_eq!(evicted, 3);
    assert!(m.diff_entries_for_pair(1, 2).is_empty());
    assert!(m.diff_entries_for_pair(3, 4).is_empty());
    assert_eq!(m.evict_lru_diff(1), 0);
}

// ---------------------------------------------------------------------------
// Picture stats
// ---------------------------------------------------------------------------

fn frames() -> Vec<TimelineFrame> {
    vec![
        TimelineFrame::new(0, 900, "I".into())
            .with_marker(FrameMarker::Key)
            .with_pts(0)
            .with_dts(0),
        TimelineFrame::new(1, 300, "P".into())
            .with_marker(FrameMarker::Bookmark)
            .with_pts(66)
            .with_dts(33),
        TimelineFrame::new(2, 100, "B".into())
            .with_marker(FrameMarker::SceneChange)
            .with_pts(33)
            .with_dts(66),
        TimelineFrame::new(3, 500, "P".into())
            .with_marker(FrameMarker::Error)
            .with_pts(99)
            .with_dts(99),
        TimelineFrame::new(4, 200, "B".into()),
    ]
}

fn view_ids(t: &PictureStatsTable) -> Vec<usize> {
    t.get_view().iter().map(|r| r.display_idx).collect()
}

#[test]
fn marker_filters() {
    let mut t = PictureStatsTable::new(&frames(), 10, 10);
    for (set, want) in [
        (
            (|f: &mut PictureStatsFilter| f.bookmarks_only = true) as fn(&mut PictureStatsFilter),
            vec![1],
        ),
        (|f| f.scene_changes_only = true, vec![2]),
        (|f| f.errors_only = true, vec![3]),
        (|f| f.keyframes_only = true, vec![0]),
        // Two markers at once: no frame has both.
        (
            |f| {
                f.bookmarks_only = true;
                f.errors_only = true;
            },
            vec![],
        ),
    ] {
        t.filter = PictureStatsFilter::default();
        set(&mut t.filter);
        assert_eq!(view_ids(&t), want);
        assert_eq!(t.filtered_count(), want.len());
    }
}

#[test]
fn bpp_filters_are_inclusive_and_drop_rows_without_bpp() {
    // 10x10: bpp = bytes * 8 / 100.
    let mut t = PictureStatsTable::new(&frames(), 10, 10);
    t.filter.min_bpp = Some(16.0); // 200 bytes
    t.filter.max_bpp = Some(40.0); // 500 bytes
    assert_eq!(view_ids(&t), vec![1, 3, 4]);
    // A zero-sized frame has no bpp and fails any bpp filter.
    let t = {
        let mut t = PictureStatsTable::new(&frames(), 0, 10);
        t.filter.max_bpp = Some(1e9);
        t
    };
    assert!(view_ids(&t).is_empty());
}

#[test]
fn every_sort_column_in_both_directions() {
    let mut t = PictureStatsTable::new(&frames(), 10, 10);
    // (column, ascending, descending). Equal keys keep display order in both directions
    // (stable sort), so descending is not always the reverse of ascending.
    let table = [
        (
            PictureStatsSortColumn::DisplayIdx,
            vec![0, 1, 2, 3, 4],
            vec![4, 3, 2, 1, 0],
        ),
        (
            PictureStatsSortColumn::FrameType,
            vec![2, 4, 0, 1, 3],
            vec![1, 3, 0, 2, 4],
        ),
        (
            PictureStatsSortColumn::SizeBytes,
            vec![2, 4, 1, 3, 0],
            vec![0, 3, 1, 4, 2],
        ),
        (
            PictureStatsSortColumn::SizeBits,
            vec![2, 4, 1, 3, 0],
            vec![0, 3, 1, 4, 2],
        ),
        (
            PictureStatsSortColumn::Bpp,
            vec![2, 4, 1, 3, 0],
            vec![0, 3, 1, 4, 2],
        ),
        // None sorts first.
        (
            PictureStatsSortColumn::Pts,
            vec![4, 0, 2, 1, 3],
            vec![3, 1, 2, 0, 4],
        ),
        (
            PictureStatsSortColumn::Dts,
            vec![4, 0, 1, 2, 3],
            vec![3, 2, 1, 0, 4],
        ),
        // Deltas: 0, +33, -33, 0, None.
        (
            PictureStatsSortColumn::PtsDtsDelta,
            vec![4, 2, 0, 3, 1],
            vec![1, 0, 3, 2, 4],
        ),
        // No QP data: all equal.
        (
            PictureStatsSortColumn::QpAvg,
            vec![0, 1, 2, 3, 4],
            vec![0, 1, 2, 3, 4],
        ),
    ];
    for (col, asc, desc) in table {
        t.set_sort(col);
        if t.sort_direction == SortDirection::Descending {
            t.set_sort(col);
        }
        assert_eq!(
            (t.sort_column, t.sort_direction),
            (col, SortDirection::Ascending)
        );
        assert_eq!(view_ids(&t), asc, "{col:?} asc");
        t.set_sort(col);
        assert_eq!(t.sort_direction, SortDirection::Descending);
        assert_eq!(view_ids(&t), desc, "{col:?} desc");
    }
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 128, failure_persistence: None, ..ProptestConfig::default() })]

    /// Every A index appears in exactly one pair and every B index in exactly one pair, a pair
    /// is a gap exactly when one side is missing, and gap_count matches. PTS may repeat or be
    /// missing (#877: a frame without a PTS is a gap, not left out).
    #[test]
    fn prop_alignment_partitions_both_streams(
        a_pts in proptest::collection::vec(proptest::option::weighted(0.8, 0u64..5000), 0..15),
        b_pts in proptest::collection::vec(proptest::option::weighted(0.8, 0u64..5000), 0..15),
    ) {
        let (ma, mb) = (map(&a_pts), map(&b_pts));
        let e = AlignmentEngine::new(&ma, &mb);
        for i in 0..ma.frame_count() {
            prop_assert_eq!(e.frame_pairs.iter().filter(|p| p.stream_a_idx == Some(i)).count(), 1);
        }
        for i in 0..mb.frame_count() {
            prop_assert_eq!(e.frame_pairs.iter().filter(|p| p.stream_b_idx == Some(i)).count(), 1);
        }
        for p in &e.frame_pairs {
            prop_assert!(p.stream_a_idx.is_some() || p.stream_b_idx.is_some());
            prop_assert_eq!(p.has_gap, p.stream_a_idx.is_none() || p.stream_b_idx.is_none());
        }
        prop_assert_eq!(e.gap_count, e.frame_pairs.iter().filter(|p| p.has_gap).count());
    }
}
