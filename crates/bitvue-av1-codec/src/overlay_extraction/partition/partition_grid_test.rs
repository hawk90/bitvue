//! #762: the partition grid carries the partition tree the parser read, not one made up from the
//! prediction mode with every depth 0.
//!
//! Ground truth is dav1d: each block's `(x, y, w, h, depth, partition)` is what dav1d hands to
//! `decode_b(t, bl, bs, bp)`, for every frame of every repo AV1 clip that dav1d and this decoder
//! both decode the same (see `DAV1D_LEAVES`). The structural tests below check the same grids
//! against the spec (5.11.4 `decode_partition`) without dav1d: block shapes per partition, depth
//! range, frame-edge forcing, exact tiling, and agreement with the prediction-mode grid.

use super::*;
use crate::overlay_extraction::stream_state::frame_units;
use crate::overlay_extraction::{
    extract_prediction_mode_grid_from_parsed, find_sequence_header, parse_all_coding_units,
    StreamDecodeState,
};
use bitvue_engine::partition_grid::PartitionGrid;
use std::sync::{Arc, OnceLock};

/// `(clip, frames, blocks, digest)` from dav1d (`.refs/dav1d`, git `918e7a6`, built with
/// `-Denable_asm=false`) with two `fprintf(stderr, ...)` lines added: `FRAME poc= w= h= sb128=` at
/// the top of `dav1d_decode_frame_init`, and `LEAF poc= x= y= w= h= bl= bp=` (pixels, from `t->bx`,
/// `t->by`, `dav1d_block_dimensions[bs]`) at the top of `decode_b`; run as `dav1d --threads 1 -i
/// <clip> -o /dev/null --muxer null`. Each frame's leaves are sorted and written as
/// `"{frame} {x} {y} {w} {h} {depth} {bp}\n"`, `depth = bl` for 128x128 superblocks and `bl - 1`
/// for 64x64; `digest` is the FNV-1a 64 of all of them (`frame` counts decoded frames in decode
/// order, hidden ones included). Left out: the two fuzz clips dav1d stops on. The 4:2:2 and 4:4:4
/// clips were left out until #864 (chroma residuals not read outside 4:2:0) was fixed.
const DAV1D_LEAVES: &[(&str, usize, usize, u64)] = &[
    ("av1_aomenc_114x136_palette.ivf", 2, 238, 0x479d977874cc7b24),
    ("av1_aomenc_194x72.ivf", 11, 1281, 0xdec0eb6fc31d4127),
    ("av1_aomenc_33x17_420.ivf", 3, 18, 0xf1649baa78f3f815),
    ("av1_aomenc_33x17_420_10bit.ivf", 3, 15, 0x55bac28aefca5628),
    ("av1_aomenc_33x17_422.ivf", 3, 18, 0xf1649baa78f3f815),
    ("av1_aomenc_33x17_444.ivf", 3, 18, 0xf1649baa78f3f815),
    ("av1_aomenc_decoder_model.ivf", 3, 323, 0x9c2a985e60545fce),
    (
        "av1_aomenc_decoder_model_underflow.ivf",
        3,
        323,
        0x9c2a985e60545fce,
    ),
    ("av1_aomenc_delta_lf.ivf", 7, 951, 0xbfcd8cc6410ad121),
    ("av1_aomenc_filmgrain.ivf", 11, 3868, 0xcf8e76224884e01d),
    ("av1_aomenc_filmgrain_cfl.ivf", 11, 3868, 0xcf8e76224884e01d),
    (
        "av1_aomenc_filmgrain_luma.ivf",
        11,
        3868,
        0xcf8e76224884e01d,
    ),
    ("av1_aomenc_globalmotion.ivf", 30, 9387, 0x91a87996ba2bfa7d),
    ("av1_aomenc_intrabc_glyphs.ivf", 2, 486, 0x3b074fbd51ae7c22),
    (
        "av1_aomenc_lossless_testsrc2.ivf",
        3,
        135,
        0x3d5f85012ececacb,
    ),
    ("av1_aomenc_lossless_tiled.ivf", 3, 40, 0xf3aa0f68b5cfe9e8),
    (
        "av1_aomenc_segmentation_palette.ivf",
        8,
        1157,
        0x3c9f63e6d947e367,
    ),
    ("av1_aomenc_skipmode_palette.ivf", 8, 45, 0x10ae11c3ad953487),
    ("av1_aomenc_superres.ivf", 31, 15692, 0x6303f3180fa88495),
    ("av1_aomenc_superres12.ivf", 31, 13126, 0x0a1b9d37e317075b),
    (
        "av1_aomenc_superres_random.ivf",
        31,
        13935,
        0x66c21ccc742c5a40,
    ),
    ("av1_aomenc_testsrc2.ivf", 13, 3513, 0x60ce18082e92762f),
    ("av1_aomenc_tilegroups.ivf", 12, 3025, 0x05690116814d4238),
    ("av1_aomenc_tiles5.ivf", 12, 3002, 0x06404e288fd0b536),
    (
        "av1_aomenc_timing_constant.ivf",
        12,
        1479,
        0x08461420bbffd781,
    ),
    ("av1_rav1e_testsrc2.ivf", 12, 3063, 0xa22e5a028636fc27),
    ("av1_svtav1_intrabc_allowed.ivf", 3, 21, 0xabeb58a2fab23836),
    ("av1_svtav1_testsrc2.ivf", 12, 2168, 0x59e25d538bb54183),
    ("av1_test.ivf", 274, 46654, 0x0a70a0ddaed32e10),
    ("sample_av1.ivf", 60, 11825, 0x77271629ba533be4),
];

struct Frame {
    parsed: Arc<ParsedFrame>,
    grid: PartitionGrid,
}

/// Every frame of `clip` with tile data, in decode order, decoded as `StreamAnalyzer` decodes a
/// packet (the production path: reference state, saved CDFs and motion fields carried).
fn decode_clip(clip: &str) -> Vec<Frame> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../test_data")
        .join(clip);
    let data = std::fs::read(&path).unwrap();
    let (_h, packets) = crate::parse_ivf_frames(&data).unwrap();
    let (seq_bytes, seq) = find_sequence_header(&packets).expect("sequence header");
    let mut state = StreamDecodeState::new();
    let mut frames = Vec::new();
    for packet in &packets {
        for unit in frame_units(&packet.data, seq.reduced_still_picture_header) {
            let obu = [seq_bytes.as_slice(), unit.as_slice()].concat();
            let parsed = state.decode_next(&obu, &seq).unwrap();
            if parsed.has_tile_data() {
                let grid = extract_partition_grid_from_parsed(&parsed).unwrap();
                frames.push(Frame { parsed, grid });
            }
        }
    }
    frames
}

/// The clips of `DAV1D_LEAVES`, decoded once for all tests.
fn corpus() -> &'static [(&'static str, Vec<Frame>)] {
    static CORPUS: OnceLock<Vec<(&'static str, Vec<Frame>)>> = OnceLock::new();
    CORPUS.get_or_init(|| {
        DAV1D_LEAVES
            .iter()
            .map(|&(clip, ..)| (clip, decode_clip(clip)))
            .collect()
    })
}

fn all_frames() -> impl Iterator<Item = (&'static str, usize, &'static Frame)> {
    corpus()
        .iter()
        .flat_map(|(clip, frames)| frames.iter().enumerate().map(move |(i, f)| (*clip, i, f)))
}

fn fnv1a64(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3)
    })
}

/// The leaves of `frames` in the `DAV1D_LEAVES` text form.
fn leaf_text(frames: &[Frame]) -> (usize, String) {
    let mut count = 0;
    let mut text = String::new();
    for (i, frame) in frames.iter().enumerate() {
        let mut leaves: Vec<_> = frame
            .grid
            .blocks
            .iter()
            .map(|b| (b.x, b.y, b.width, b.height, b.depth, b.partition as u8))
            .collect();
        leaves.sort_unstable();
        count += leaves.len();
        for (x, y, w, h, d, p) in leaves {
            text += &format!("{i} {x} {y} {w} {h} {d} {p}\n");
        }
    }
    (count, text)
}

#[test]
fn every_block_matches_what_dav1d_decodes_on_every_frame_of_every_clip() {
    let mut mismatches = Vec::new();
    for ((clip, frames), &(_, n_frames, n_blocks, digest)) in corpus().iter().zip(DAV1D_LEAVES) {
        let (count, text) = leaf_text(frames);
        let got = (frames.len(), count, fnv1a64(&text));
        if got != (n_frames, n_blocks, digest) {
            mismatches.push(format!(
                "{clip}: (frames, blocks, digest) = {got:x?}, dav1d {:x?}",
                (n_frames, n_blocks, digest)
            ));
        }
    }
    assert!(mismatches.is_empty(), "{mismatches:#?}");
}

/// The sub-block rectangles `(dx, dy, w, h)` of an `n`x`n` node for each partition, from the
/// spec's 5.11.4 `decode_partition` (written out here, not taken from the parser's tables). The
/// 4x4 quadrants of an 8x8 `Split` are the only `Split` blocks (see `LeafOrigin`).
fn sub_blocks(p: PartitionType, n: u32) -> Vec<(u32, u32, u32, u32)> {
    let (h, q) = (n / 2, n / 4);
    match p {
        PartitionType::None => vec![(0, 0, n, n)],
        PartitionType::Horz => vec![(0, 0, n, h), (0, h, n, h)],
        PartitionType::Vert => vec![(0, 0, h, n), (h, 0, h, n)],
        PartitionType::Split if n == 8 => {
            vec![(0, 0, 4, 4), (4, 0, 4, 4), (0, 4, 4, 4), (4, 4, 4, 4)]
        }
        PartitionType::Split => vec![],
        PartitionType::HorzA => vec![(0, 0, h, h), (h, 0, h, h), (0, h, n, h)],
        PartitionType::HorzB => vec![(0, 0, n, h), (0, h, h, h), (h, h, h, h)],
        PartitionType::VertA => vec![(0, 0, h, h), (0, h, h, h), (h, 0, h, n)],
        PartitionType::VertB => vec![(0, 0, h, n), (h, 0, h, h), (h, h, h, h)],
        PartitionType::Horz4 => (0..4).map(|k| (0, k * q, n, q)).collect(),
        PartitionType::Vert4 => (0..4).map(|k| (k * q, 0, q, n)).collect(),
    }
}

/// Partitions the spec allows for an `n`x`n` node: A/B and the 4-way ones need 16x16 or more, and
/// the 4-way ones are not available at 128x128.
fn allowed_at(p: PartitionType, n: u32) -> bool {
    use PartitionType::*;
    match p {
        None | Horz | Vert | Split => true,
        HorzA | HorzB | VertA | VertB => n >= 16,
        Horz4 | Vert4 => (16..=64).contains(&n),
    }
}

#[test]
fn every_partition_type_occurs_and_every_block_is_a_sub_block_of_its_node() {
    let mut seen = std::collections::BTreeMap::new();
    for (clip, i, frame) in all_frames() {
        let sb = frame.grid.sb_size;
        for b in &frame.grid.blocks {
            let n = sb >> b.depth;
            let (ox, oy) = (b.x - b.x % n, b.y - b.y % n);
            let rect = (b.x - ox, b.y - oy, b.width, b.height);
            assert!(
                allowed_at(b.partition, n) && sub_blocks(b.partition, n).contains(&rect),
                "{clip} frame {i}: {b:?} is not a sub-block of the {n}x{n} node at ({ox}, {oy})"
            );
            *seen.entry(b.partition as u8).or_insert(0usize) += 1;
        }
    }
    assert_eq!(
        seen.keys().copied().collect::<Vec<_>>(),
        (0..10).collect::<Vec<u8>>(),
        "all ten partition types: {seen:?}"
    );
}

#[test]
fn depth_spans_every_level_from_the_superblock_down_to_8x8() {
    // 128x128: depth 0 (the superblock) .. 4 (8x8 nodes, whose Split gives 4x4 blocks);
    // 64x64: 0 .. 3.
    let mut depths: std::collections::BTreeMap<u32, std::collections::BTreeSet<u8>> =
        Default::default();
    for (clip, i, frame) in all_frames() {
        let sb = frame.grid.sb_size;
        for b in &frame.grid.blocks {
            depths.entry(sb).or_default().insert(b.depth);
            let is_4x4 = b.width == 4 && b.height == 4;
            assert_eq!(
                is_4x4,
                b.partition == PartitionType::Split,
                "{clip} frame {i}: {b:?}"
            );
            if is_4x4 {
                assert_eq!(sb >> b.depth, 8, "{clip} frame {i}: {b:?}");
            }
        }
    }
    let levels = |sb| depths[&sb].iter().copied().collect::<Vec<_>>();
    assert_eq!(levels(128), vec![0, 1, 2, 3, 4]);
    assert_eq!(levels(64), vec![0, 1, 2, 3]);
}

#[test]
fn blocks_at_the_frame_edge_start_inside_and_take_the_partitions_the_edge_forces() {
    // Spec 5.11.4: a node with its lower half outside the frame (`!hasRows`) can only be HORZ or
    // SPLIT, one with its right half outside (`!hasCols`) only VERT or SPLIT, and one with both
    // outside is SPLIT without a symbol.
    let (mut straddling, mut forced) = (0, 0);
    for (clip, i, frame) in all_frames() {
        let (w, h, sb) = (
            frame.parsed.dimensions.width,
            frame.parsed.dimensions.height,
            frame.grid.sb_size,
        );
        let (mi_cols, mi_rows) = (2 * w.div_ceil(8), 2 * h.div_ceil(8));
        for b in &frame.grid.blocks {
            // Inside the 8-aligned `MiCols` x `MiRows` area (a 4x4 can start past an odd width).
            assert!(
                b.x / 4 < mi_cols && b.y / 4 < mi_rows,
                "{clip} frame {i}: {b:?} starts outside"
            );
            straddling += usize::from(b.x + b.width > w || b.y + b.height > h);
            let n = sb >> b.depth;
            let (ox, oy) = (b.x - b.x % n, b.y - b.y % n);
            let half4 = n / 8;
            let has_rows = oy / 4 + half4 < mi_rows;
            let has_cols = ox / 4 + half4 < mi_cols;
            if !(has_rows && has_cols) {
                forced += 1;
                let ok = match (has_rows, has_cols) {
                    (false, true) => b.partition == PartitionType::Horz,
                    (true, false) => b.partition == PartitionType::Vert,
                    _ => false, // both outside: SPLIT, which never ends in a block above 8x8
                };
                assert!(ok, "{clip} frame {i}: {b:?} in a {n}x{n} node at the edge");
            }
        }
    }
    assert!(straddling > 0 && forced > 0, "{straddling} {forced}");
}

#[test]
fn blocks_tile_the_frame_exactly_once_without_crossing_a_superblock() {
    // Metamorphic: whatever the tree, its leaves cover every 4x4 unit of the frame (`MiCols` x
    // `MiRows`) exactly once, and each stays inside its superblock.
    for (clip, i, frame) in all_frames() {
        let outcome = frame.parsed.decoded.as_ref().unwrap().outcome;
        assert_eq!(outcome.superblocks_decoded, outcome.superblocks_total);
        let (w, h, sb) = (
            frame.parsed.dimensions.width,
            frame.parsed.dimensions.height,
            frame.grid.sb_size,
        );
        let (mi_cols, mi_rows) = (2 * w.div_ceil(8), 2 * h.div_ceil(8));
        let mut cover = vec![0u8; (mi_cols * mi_rows) as usize];
        for b in &frame.grid.blocks {
            assert_eq!(
                b.x / sb,
                (b.x + b.width - 1) / sb,
                "{clip} frame {i}: {b:?}"
            );
            assert_eq!(
                b.y / sb,
                (b.y + b.height - 1) / sb,
                "{clip} frame {i}: {b:?}"
            );
            for r in b.y / 4..((b.y + b.height) / 4).min(mi_rows) {
                for c in b.x / 4..((b.x + b.width) / 4).min(mi_cols) {
                    cover[(r * mi_cols + c) as usize] += 1;
                }
            }
        }
        let bad = cover.iter().position(|&n| n != 1);
        assert_eq!(
            bad,
            None,
            "{clip} frame {i}: unit covered {:?}",
            bad.map(|p| cover[p])
        );
    }
}

#[test]
fn blocks_are_the_coding_units_the_prediction_mode_grid_is_built_from() {
    for (clip, i, frame) in all_frames() {
        let units = parse_all_coding_units(&frame.parsed).unwrap();
        let rects: Vec<_> = units
            .iter()
            .map(|u| (u.x, u.y, u.width, u.height))
            .collect();
        let blocks: Vec<_> = frame
            .grid
            .blocks
            .iter()
            .map(|b| (b.x, b.y, b.width, b.height))
            .collect();
        assert_eq!(blocks, rects, "{clip} frame {i}");

        // Each prediction-mode cell takes its mode from a unit that overlaps it, so some
        // partition block overlapping the cell has that unit's mode.
        let modes = extract_prediction_mode_grid_from_parsed(&frame.parsed).unwrap();
        for cy in 0..modes.grid_h {
            for cx in 0..modes.grid_w {
                let Some(mode) = modes.get(cx, cy) else {
                    continue;
                };
                let (x0, y0) = (cx * modes.block_w, cy * modes.block_h);
                let found = units.iter().any(|u| {
                    u.mode == mode
                        && u.x < x0 + modes.block_w
                        && u.x + u.width > x0
                        && u.y < y0 + modes.block_h
                        && u.y + u.height > y0
                });
                assert!(found, "{clip} frame {i}: cell ({cx}, {cy}) {mode:?}");
            }
        }
    }
}

#[test]
fn grid_partition_type_keeps_every_value() {
    for v in 0..10u8 {
        let av1 = Av1Partition::from_u8(v).unwrap();
        assert_eq!(grid_partition_type(av1) as u8, v, "{av1:?}");
    }
}
