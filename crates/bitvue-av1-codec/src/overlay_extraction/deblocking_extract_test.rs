//! `extract_deblocking_data_from_parsed` on real frames (what the sidecar calls), and the run
//! merging and edge rules of `same_kind` / `edge_at` on their own.

use super::*;
use crate::frame_header_full::{parse_frame_header_full_for_layer, RefFrameState};
use crate::overlay_extraction::StreamAnalyzer;
use crate::ObuType;

const DELTA_LF: &[u8] = include_bytes!("../../../../test_data/av1_aomenc_delta_lf.ivf");
const PLAIN: &[u8] = include_bytes!("../../../../test_data/av1_aomenc_testsrc2.ivf");
const SEGMENTED: &[u8] = include_bytes!("../../../../test_data/av1_aomenc_deltaq_segmentation.ivf");

/// Every frame of `clip` as the sidecar sees it: the analyzed frame and its own full header.
fn frames_of(clip: &[u8]) -> Vec<(std::sync::Arc<ParsedFrame>, FrameHeader)> {
    let mut analyzer = StreamAnalyzer::new(clip).unwrap();
    let seq = analyzer.sequence_header().clone();
    let (_, packets) = crate::ivf::parse_ivf_frames(clip).unwrap();
    let mut ref_state = RefFrameState::new();
    let mut out = Vec::new();
    for (index, packet) in packets.iter().enumerate() {
        let parsed = analyzer.analyze(index).unwrap();
        let mut header = None;
        for obu in crate::parse_all_obus(&packet.data).unwrap() {
            if matches!(obu.header.obu_type, ObuType::Frame | ObuType::FrameHeader) {
                header = Some(
                    parse_frame_header_full_for_layer(
                        &obu.payload,
                        &seq,
                        &mut ref_state,
                        obu.header.temporal_id,
                        obu.header.spatial_id,
                    )
                    .unwrap(),
                );
            }
        }
        out.push((parsed, header.unwrap()));
    }
    out
}

/// The data is the header's frame size and loop filter with the edges of the frame's decoded
/// coding units, filtered with the header's segmentation and `delta_lf_multi` and the frame's
/// lossless segments.
#[test]
fn the_edges_of_a_real_frame_come_from_its_units_and_header() {
    let mut frames_with_edges = 0;
    for clip in [DELTA_LF, SEGMENTED, PLAIN] {
        for (parsed, header) in frames_of(clip) {
            let data = extract_deblocking_data_from_parsed(&parsed, &header).unwrap();
            assert_eq!((data.width, data.height), (header.width, header.height));
            assert_eq!(
                format!("{:?}", data.loop_filter),
                format!("{:?}", header.loop_filter)
            );
            let units = parse_all_coding_units(&parsed).unwrap();
            let want = if header.loop_filter.level[..2] == [0, 0] {
                Vec::new()
            } else {
                deblocking_edges(
                    &FilterParams {
                        width: header.width,
                        height: header.height,
                        loop_filter: &header.loop_filter,
                        segmentation: &header.segmentation,
                        segment_lossless: parsed.segment_lossless,
                        delta_lf_multi: header.delta_lf_multi,
                    },
                    &units,
                )
            };
            assert_eq!(data.edges, want);
            frames_with_edges += usize::from(!data.edges.is_empty());
        }
    }
    assert!(frames_with_edges >= 10, "{frames_with_edges}");
}

/// Each input reaches the filter from where it belongs: the frame size and `delta_lf_multi` from
/// the header, the lossless segments from the analyzed frame. Changing one changes the edges the
/// way `deblocking_edges` says.
#[test]
fn the_frame_size_delta_lf_multi_and_lossless_segments_each_reach_the_filter() {
    let (parsed, header) = frames_of(DELTA_LF).swap_remove(1);
    let units = parse_all_coding_units(&parsed).unwrap();
    let edges = |parsed: &ParsedFrame, header: &FrameHeader| {
        extract_deblocking_data_from_parsed(parsed, header)
            .unwrap()
            .edges
    };
    let model = |header: &FrameHeader, lossless: [bool; 8]| {
        deblocking_edges(
            &FilterParams {
                width: header.width,
                height: header.height,
                loop_filter: &header.loop_filter,
                segmentation: &header.segmentation,
                segment_lossless: lossless,
                delta_lf_multi: header.delta_lf_multi,
            },
            &units,
        )
    };
    let base = edges(&parsed, &header);
    assert_eq!(base, model(&header, parsed.segment_lossless));

    // a smaller frame in the header: no edge past it
    let mut cropped = header.clone();
    cropped.width = header.width / 2;
    let got = edges(&parsed, &cropped);
    assert_ne!(got, base);
    assert!(got.iter().all(|e| e.x < cropped.width));
    assert_eq!(got, model(&cropped, parsed.segment_lossless));

    // delta_lf_multi: each pass reads its own DeltaLF component; some frame of the clip has one
    // that differs from component 0
    let mut changed = 0;
    for (parsed, header) in frames_of(DELTA_LF) {
        let units = parse_all_coding_units(&parsed).unwrap();
        let mut multi = header.clone();
        multi.delta_lf_multi = !header.delta_lf_multi;
        let got = edges(&parsed, &multi);
        let want = deblocking_edges(
            &FilterParams {
                width: multi.width,
                height: multi.height,
                loop_filter: &multi.loop_filter,
                segmentation: &multi.segmentation,
                segment_lossless: parsed.segment_lossless,
                delta_lf_multi: multi.delta_lf_multi,
            },
            &units,
        );
        assert_eq!(got, want);
        changed += usize::from(got != edges(&parsed, &header));
    }
    assert!(changed > 0);

    // every segment lossless: 4x4 transforms everywhere
    let mut lossless = (*parsed).clone();
    lossless.segment_lossless = [true; 8];
    let got = edges(&lossless, &header);
    assert_ne!(got, base);
    assert_eq!(got, model(&header, [true; 8]));
}

/// Spec 7.14.1: the filter is off only when both luma levels are 0; one of them is enough to
/// report edges. Without `delta_lf` or segment features each direction keeps its own level.
#[test]
fn only_both_luma_levels_at_zero_turn_the_filter_off() {
    let (parsed, mut header) = frames_of(PLAIN).swap_remove(0);
    assert!(!header.delta_lf_present && !header.segmentation.enabled);
    header.loop_filter.level = [0, 0, 9, 9];
    let off = extract_deblocking_data_from_parsed(&parsed, &header).unwrap();
    assert!(off.edges.is_empty());
    assert_eq!(
        off.loop_filter.level,
        [0, 0, 9, 9],
        "the header's levels are reported"
    );

    for (level, vertical_filtered) in [([20, 0], true), ([0, 20], false)] {
        header.loop_filter.level = [level[0], level[1], 0, 0];
        let data = extract_deblocking_data_from_parsed(&parsed, &header).unwrap();
        assert!(!data.edges.is_empty());
        // only the direction with a level is filtered
        assert!(data
            .edges
            .iter()
            .filter(|e| e.filtered)
            .all(|e| e.vertical == vertical_filtered));
        assert!(data.edges.iter().any(|e| e.filtered));
    }
}

/// A frame without tile data has nothing to decode: an error, not an empty picture; a frame whose
/// decode yields no unit has no edges.
#[test]
fn a_frame_without_units_has_no_edges_and_one_without_tiles_is_an_error() {
    let (parsed, header) = frames_of(DELTA_LF).swap_remove(0);
    let mut no_tiles = (*parsed).clone();
    no_tiles.decoded = None;
    no_tiles.tile_data = std::sync::Arc::from([]);
    assert!(extract_deblocking_data_from_parsed(&no_tiles, &header).is_err());

    let mut no_units = (*parsed).clone();
    no_units.decoded = Some(super::super::ParsedCodingUnits {
        units: std::sync::Arc::new(Vec::new()),
        outcome: Default::default(),
    });
    let data = extract_deblocking_data_from_parsed(&no_units, &header).unwrap();
    assert!(data.edges.is_empty());
    assert_eq!((data.width, data.height), (header.width, header.height));
}

fn edge(x: u32, y: u32, vertical: bool) -> DeblockingEdge {
    DeblockingEdge {
        x,
        y,
        length: 8,
        vertical,
        filter_size: 8,
        filtered: true,
        level: 12,
    }
}

/// A run continues only with an edge of the same direction, filter size, filtering and level
/// that starts where it ends, on the same line.
#[test]
fn a_run_continues_only_with_the_same_edge_right_after_it() {
    for vertical in [true, false] {
        let run = edge(16, 16, vertical);
        let next = if vertical {
            edge(16, 24, true)
        } else {
            edge(24, 16, false)
        };
        assert!(same_kind(&run, &next));
        let changed: [(&str, DeblockingEdge); 7] = [
            (
                "direction",
                DeblockingEdge {
                    vertical: !vertical,
                    ..next.clone()
                },
            ),
            (
                "filter size",
                DeblockingEdge {
                    filter_size: 4,
                    ..next.clone()
                },
            ),
            (
                "filtering",
                DeblockingEdge {
                    filtered: false,
                    ..next.clone()
                },
            ),
            (
                "level",
                DeblockingEdge {
                    level: 13,
                    ..next.clone()
                },
            ),
            // on another line
            (
                "line",
                if vertical {
                    DeblockingEdge {
                        x: 20,
                        ..next.clone()
                    }
                } else {
                    DeblockingEdge {
                        y: 20,
                        ..next.clone()
                    }
                },
            ),
            // a gap before it
            (
                "gap",
                if vertical {
                    DeblockingEdge {
                        y: 28,
                        ..next.clone()
                    }
                } else {
                    DeblockingEdge {
                        x: 28,
                        ..next.clone()
                    }
                },
            ),
            // overlapping it
            (
                "overlap",
                if vertical {
                    DeblockingEdge {
                        y: 20,
                        ..next.clone()
                    }
                } else {
                    DeblockingEdge {
                        x: 20,
                        ..next.clone()
                    }
                },
            ),
        ];
        for (what, other) in changed {
            assert!(!same_kind(&run, &other), "{what} (vertical {vertical})");
        }
    }
}

/// `edge_at` with hand-made cells: a cell next to one no unit covers has no edge, and neither has
/// a cell without a transform size (a zero size is never a transform edge).
#[test]
fn an_edge_needs_both_cells_covered_and_a_transform_size() {
    let covered = Cell {
        block_w: 8,
        block_h: 8,
        tx_w: 8,
        tx_h: 8,
        skip: false,
        is_intra: true,
        level: [10, 10],
    };
    // cell (0, 0) is not covered, (0, 1) and (1, 0) are, at x = 4 / y = 4
    let grid = |row: usize, col: usize| {
        if row == 0 && col == 0 {
            Cell::default()
        } else {
            covered
        }
    };
    assert_eq!(
        edge_at(&grid, 0, 1, 8, 0, 0, 64, 64),
        None,
        "left cell uncovered"
    );
    assert_eq!(
        edge_at(&grid, 1, 0, 0, 8, 1, 64, 64),
        None,
        "upper cell uncovered"
    );
    let all = |_: usize, _: usize| covered;
    assert!(edge_at(&all, 0, 1, 8, 0, 0, 64, 64).is_some());
    assert!(edge_at(&all, 1, 0, 0, 8, 1, 64, 64).is_some());

    let no_tx = |_: usize, _: usize| Cell {
        tx_w: 0,
        tx_h: 0,
        ..covered
    };
    assert_eq!(edge_at(&no_tx, 0, 1, 8, 0, 0, 64, 64), None);
    assert_eq!(edge_at(&no_tx, 1, 0, 0, 8, 1, 64, 64), None);
}

/// Spec 7.14.4: the segment's `SEG_LVL_ALT_LF_Y_V + pass` feature adds its data to the level, but
/// only where segmentation is on and that segment has the feature; the sum is clamped to 0..=63.
#[test]
fn the_segment_loop_filter_feature_adds_only_where_it_is_active() {
    let lf = LoopFilterInfo {
        level: [20, 30, 0, 0],
        ..Default::default()
    };
    let mut seg = SegmentationInfo {
        enabled: true,
        ..Default::default()
    };
    seg.feature_enabled[2][SEG_LVL_ALT_LF_Y_V] = true;
    seg.feature_data[2][SEG_LVL_ALT_LF_Y_V] = 7;
    seg.feature_enabled[2][SEG_LVL_ALT_LF_Y_V + 1] = true;
    seg.feature_data[2][SEG_LVL_ALT_LF_Y_V + 1] = -50;
    let level = |seg: &SegmentationInfo, segment, pass| {
        filter_level(&lf, seg, segment, RefFrame::Intra, 0, 0, pass)
    };
    assert_eq!(level(&seg, 2, 0), 27);
    assert_eq!(level(&seg, 2, 1), 0, "clamped at 0");
    assert_eq!(level(&seg, 1, 0), 20, "another segment");
    seg.enabled = false;
    assert_eq!(level(&seg, 2, 0), 20, "segmentation off");
}
