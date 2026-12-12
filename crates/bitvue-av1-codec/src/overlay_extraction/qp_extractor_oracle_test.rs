//! The quantizer index of every block against dav1d (#998).
//!
//! Ground truth: dav1d 1.5.5 (single-threaded) with one print in `decode_b`, right after the
//! `delta_q`/`delta_lf` section: the block's position, its `seg_id`, `ts->last_qidx`
//! (`CurrentQIndex`) and `iclip_u8(last_qidx + segmentation.seg_data.d[seg_id].delta_q)` -- the
//! qindex `init_quant_tables` builds that block's `ts->dq[seg_id]` from. For every block of every
//! clip below the AC dequantizer the block used (`ts->dq[seg_id][0][1]`) is `Ac_Qlookup` of that
//! qindex, so the oracle is the value the decoder dequantizes with. Each frame entry is the block
//! count and the FNV-1a digest of the blocks' `"{x} {y} {qindex}\n"` lines sorted by (y, x), with
//! the frame's qindex range in the comment.

use super::super::cu_parser::test_support::decode_clip_frames;
use super::*;

const SEGMENTATION_PALETTE: &[u8] =
    include_bytes!("../../../../test_data/av1_aomenc_segmentation_palette.ivf");
const DELTAQ_SEGMENTATION: &[u8] =
    include_bytes!("../../../../test_data/av1_aomenc_deltaq_segmentation.ivf");

fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, &byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

fn units(frame: &ParsedFrame) -> &[CodingUnit] {
    &frame
        .decoded
        .as_ref()
        .expect("the frame was decoded with the stream's state")
        .units
}

fn qindex(frame: &ParsedFrame, cu: &CodingUnit) -> u8 {
    block_qindex(frame, cu, frame.frame_type.base_qp.expect("base_q_idx"))
}

/// `(block count, digest)` of the first `limit` blocks in decode order (all when `None`).
fn frame_digest(frame: &ParsedFrame, limit: Option<usize>) -> (usize, u64) {
    let units = units(frame);
    let mut blocks: Vec<(u32, u32, u8)> = units
        .iter()
        .take(limit.unwrap_or(units.len()))
        .map(|cu| (cu.x, cu.y, qindex(frame, cu)))
        .collect();
    blocks.sort_by_key(|&(x, y, _)| (y, x));
    let lines: String = blocks
        .iter()
        .map(|(x, y, q)| format!("{x} {y} {q}\n"))
        .collect();
    (blocks.len(), fnv1a(lines.as_bytes()))
}

fn assert_frames_match(clip: &[u8], oracle: &[(usize, u64)]) {
    let frames = decode_clip_frames(clip);
    assert_eq!(frames.len(), oracle.len());
    for (index, (frame, expected)) in frames.iter().zip(oracle).enumerate() {
        assert_eq!(frame_digest(frame, None), *expected, "frame {index}");
    }
}

/// aomenc `--aq-mode=1`: segmentation with `SEG_LVL_ALT_Q` on every segment of the key frame
/// (`base_q_idx` 15, ALT_Q -13, -10, -6, -2, 0, 3, 7, 11), no delta-Q. The inter frames keep
/// segmentation with every block in segment 0 at qindex 120.
#[test]
fn segmentation_palette_block_qindex_matches_dav1d() {
    assert_frames_match(
        SEGMENTATION_PALETTE,
        &[
            (112, 0x4a87_4595_7379_cd9d), // 2..=26
            (127, 0xee01_cf86_18e0_16e8), // 120..=120
            (175, 0x80c0_de62_0305_8094), // 120..=120
            (152, 0x19cd_c08f_488d_4b3d), // 120..=120
            (144, 0x4725_fc9a_52f9_df96), // 120..=120
            (143, 0xd66b_8804_da93_28e4), // 120..=120
            (139, 0xf59e_8338_8acd_bd62), // 120..=120
            (165, 0x3b3e_671c_fe9c_af6e), // 120..=120
        ],
    );
}

/// The key frame of the clip above, segment by segment: dav1d's blocks per segment and its
/// `segmentation.qidx` (`base_q_idx` + ALT_Q, 2..26). Before #998 every block reported 15.
#[test]
fn segmentation_palette_key_frame_blocks_take_their_segments_qindex() {
    let frames = decode_clip_frames(SEGMENTATION_PALETTE);
    let key = &frames[0];
    assert!(key.segmentation.enabled && !key.delta_q_enabled);
    assert_eq!(key.frame_type.base_qp, Some(15));
    let mut per_segment = [(0usize, None::<u8>); 8];
    for cu in units(key) {
        let (count, q) = &mut per_segment[usize::from(cu.segment_id)];
        *count += 1;
        let block = qindex(key, cu);
        assert!(q.is_none_or(|q| q == block), "one qindex per segment");
        *q = Some(block);
    }
    assert_eq!(
        per_segment,
        [
            (34, Some(2)),
            (24, Some(5)),
            (16, Some(9)),
            (13, Some(13)),
            (6, Some(15)),
            (8, Some(18)),
            (2, Some(22)),
            (9, Some(26)),
        ]
    );
    // The overlay grid (64x64 cells, #1008): each cell shows the first block that covers it,
    // dav1d's (0, 0) in segment 7, (64, 0) in segment 5 and segment-0 blocks at (0, 64)/(64, 64).
    let grid = extract_qp_grid_from_parsed(key, 0, 15).unwrap();
    assert_eq!(grid.qp, vec![26, 18, 2, 2]);
    assert_eq!((grid.qp_min, grid.qp_max), (2, 26));
}

/// rav1e: segmentation with ALT_Q on every frame (every block's qindex differs from
/// `base_q_idx`), no delta-Q.
#[test]
fn rav1e_segmentation_block_qindex_matches_dav1d() {
    assert_frames_match(
        include_bytes!("../../../../test_data/av1_rav1e_testsrc2.ivf"),
        &[
            (377, 0x4c68_6be6_9f31_7168), // 38..=87
            (353, 0x9ec7_77be_6b02_3c40), // 67..=116
            (236, 0xb676_ff0e_df92_cc52), // 96..=145
            (197, 0x54e1_9a87_24e4_30c1), // 133..=149
            (188, 0xc6c2_3c9d_5dc0_5993), // 119..=149
            (398, 0xc542_d656_f90b_5cb6), // 74..=123
            (254, 0xca13_9dbe_6ca3_7c89), // 96..=145
            (212, 0x7c63_79c5_f743_5662), // 119..=149
            (194, 0x94e2_a6e5_8477_ddc7), // 120..=150
            (293, 0xb0a5_d2fa_f8f2_b867), // 100..=130
            (173, 0x5a70_f574_3aca_ddae), // 120..=150
            (188, 0xb0bc_f28c_e4e2_cdba), // 123..=153
        ],
    );
}

/// #988's lossless clips: frames 4-6 of the first have `base_q_idx` 1, 255 and 40 with every
/// segment's ALT_Q taking it to 0, so every block's qindex is 0 (131 blocks were reported at
/// `base_q_idx`); the second keeps `base_q_idx` 0 with unused lossy segments.
#[test]
fn lossless_segment_clips_block_qindex_matches_dav1d() {
    const ORACLE: [(usize, u64); 9] = [
        (45, 0x0cf8_52ec_9a9a_70ea),
        (74, 0xe8ad_fca7_76a3_9eaf),
        (72, 0x8d6e_908e_8f34_b98e),
        (22, 0x2378_5217_d0ca_3061),
        (34, 0xc96c_2232_16a5_9212),
        (60, 0x496f_8e67_37bc_43b3),
        (37, 0xbe2b_3a37_60bb_36bb),
        (46, 0x9ece_e37a_311f_eb2d),
        (1, 0x8e2e_48ec_12f5_92cf),
    ];
    assert_frames_match(
        include_bytes!("../../../../test_data/av1_aomenc_lossless_segq_all_zero.ivf"),
        &ORACLE,
    );
    assert_frames_match(
        include_bytes!("../../../../test_data/av1_aomenc_lossless_segq_lossy_segment.ivf"),
        &ORACLE,
    );
}

/// #988's mixed clip: segments 1 and 3 at qindex 4 and 60, the rest 0. The parser runs out of
/// tile data after 77 blocks (see `oracle_test.rs`); those 77 match dav1d's first 77.
#[test]
fn mixed_lossless_segments_block_qindex_matches_dav1d_while_the_data_lasts() {
    let frames = decode_clip_frames(include_bytes!(
        "../../../../test_data/av1_aomenc_lossless_segq_mixed.ivf"
    ));
    assert_eq!(frames.len(), 1);
    assert_eq!(units(&frames[0]).len(), 77);
    assert_eq!(
        frame_digest(&frames[0], Some(77)),
        (77, 0xe317_e03b_115a_1199) // 0..=60
    );
}

/// aomenc `--deltaq-mode=1 --aq-mode=1`: frame OBUs 0-2 have `delta_q_present` and ALT_Q
/// segments, so a block's qindex is `CurrentQIndex + ALT_Q`; OBU 3 has segmentation only.
/// OBUs 4-6 (`segmentation_update_map = 0`) take their segment ids from the previous frame's map,
/// which the parser does not keep (#1007): they are left out until it does.
#[test]
fn delta_q_with_segmentation_block_qindex_matches_dav1d() {
    const ORACLE: [(usize, u64); 4] = [
        (95, 0x100d_7a2c_8bfc_9fb9),  // 15..=117
        (222, 0xb5e2_cb7e_20ca_6937), // 32..=132
        (182, 0x56f6_9541_87c9_d403), // 97..=117
        (152, 0x4e9f_ef08_372a_9a8c), // 118..=118
    ];
    let frames = decode_clip_frames(DELTAQ_SEGMENTATION);
    assert_eq!(frames.len(), 7);
    for (index, (frame, expected)) in frames.iter().zip(&ORACLE).enumerate() {
        assert!(frame.segmentation.update_map, "frame {index}");
        assert_eq!(frame_digest(frame, None), *expected, "frame {index}");
    }
    assert!(frames[4..].iter().all(|f| !f.segmentation.update_map));

    // Blocks where both terms count: `CurrentQIndex` moved off `base_q_idx` by delta-Q *and* the
    // segment's ALT_Q moved the qindex off `CurrentQIndex` (dav1d: 95 and 176).
    let both = |frame: &ParsedFrame| {
        let base = i16::from(frame.frame_type.base_qp.unwrap());
        units(frame)
            .iter()
            .filter(|cu| {
                let current = cu.qp.unwrap();
                current != base && i16::from(qindex(frame, cu)) != current
            })
            .count()
    };
    assert!(frames[0].delta_q_enabled && frames[1].delta_q_enabled);
    assert_eq!((both(&frames[0]), both(&frames[1])), (95, 176));
}

/// Delta-Q without segmentation: the qindex is `CurrentQIndex` (a regression check that the
/// segment term adds nothing when segmentation is off).
#[test]
fn delta_q_only_block_qindex_matches_dav1d() {
    assert_frames_match(
        include_bytes!("../../../../test_data/av1_aomenc_delta_lf.ivf"),
        &[
            (93, 0xfb98_8e5b_f571_e583),  // 75..=111
            (216, 0xde03_b302_093c_a4a4), // 94..=114
            (189, 0x7ac6_db7f_9646_5645), // 113..=113
            (141, 0xe056_6ae1_40d3_2752), // 118..=118
            (155, 0xdda9_648e_a872_20ab), // 117..=117
            (6, 0x61d5_2232_ef0d_fb6d),   // 120..=120
            (151, 0x9537_a6fb_3168_db59), // 120..=120
        ],
    );
}
