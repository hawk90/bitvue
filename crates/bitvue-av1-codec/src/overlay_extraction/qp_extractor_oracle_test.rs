//! The quantizer index of every block against dav1d (#998).
//!
//! Ground truth: dav1d 1.5.5 (single-threaded) with one print in `decode_b`, right after the
//! `delta_q`/`delta_lf` section: the block's position, its `seg_id`, `ts->last_qidx`
//! (`CurrentQIndex`) and `iclip_u8(last_qidx + segmentation.seg_data.d[seg_id].delta_q)` -- the
//! qindex `init_quant_tables` builds that block's `ts->dq[seg_id]` from. For every block of every
//! clip below the AC dequantizer the block used (`ts->dq[seg_id][0][1]`) is `Ac_Qlookup` of that
//! qindex, so the oracle is the value the decoder dequantizes with. Each frame entry is the block
//! count and the FNV-1a digest of the blocks' `"{x} {y} {qindex}\n"` lines sorted by (y, x), with
//! the frame's qindex range in the comment. The segment-id entries are the same over
//! `"{x} {y} {segment_id}\n"` (dav1d's `b->seg_id`), with the id range in the comment (#1007).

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
    digest_of(frame, limit, |cu| qindex(frame, cu))
}

/// The same over the blocks' segment ids.
fn segment_digest(frame: &ParsedFrame, limit: Option<usize>) -> (usize, u64) {
    digest_of(frame, limit, |cu| cu.segment_id)
}

fn digest_of(
    frame: &ParsedFrame,
    limit: Option<usize>,
    value: impl Fn(&CodingUnit) -> u8,
) -> (usize, u64) {
    let units = units(frame);
    let mut blocks: Vec<(u32, u32, u8)> = units
        .iter()
        .take(limit.unwrap_or(units.len()))
        .map(|cu| (cu.x, cu.y, value(cu)))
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
    // The overlay grid has a cell per 4x4 pixels (#1008; it was 64x64, one value per cell from
    // its first block: 26, 18, 2, 2): every segment's qindex shows, in as many cells as its
    // blocks cover.
    let grid = extract_qp_grid_from_parsed(key, 0, 15).unwrap();
    assert_eq!(
        (grid.grid_w, grid.grid_h, grid.block_w, grid.block_h),
        (32, 32, 4, 4)
    );
    assert_eq!((grid.qp_min, grid.qp_max), (2, 26));
    let mut per_qindex = std::collections::BTreeMap::new();
    for &q in &grid.qp {
        *per_qindex.entry(q).or_insert(0usize) += 1;
    }
    let mut want = std::collections::BTreeMap::new();
    for cu in units(key) {
        *want.entry(i16::from(qindex(key, cu))).or_insert(0usize) +=
            (cu.width.min(128 - cu.x) / 4 * (cu.height.min(128 - cu.y) / 4)) as usize;
    }
    assert_eq!(per_qindex, want);
    assert_eq!(
        per_qindex.keys().copied().collect::<Vec<_>>(),
        [2, 5, 9, 13, 15, 18, 22, 26]
    );
    // dav1d's (0, 0) 16x16 block is in segment 7 (26), its (64, 0) block in segment 5 (18).
    assert_eq!(
        (grid.get(0, 0), grid.get(3, 3), grid.get(16, 0)),
        (Some(26), Some(26), Some(18))
    );
}

/// Every cell of the QP grid (4x4 pixels, #1008) is the qindex of the one block that covers it,
/// on every frame of every clip with segmentation or delta-Q (whose block qindex the tests
/// above compare with dav1d), and the grid's min/max are the frame's block qindex range.
#[test]
fn every_qp_grid_cell_is_the_qindex_of_the_block_over_it() {
    let clips: [&[u8]; 8] = [
        SEGMENTATION_PALETTE,
        DELTAQ_SEGMENTATION,
        include_bytes!("../../../../test_data/av1_rav1e_testsrc2.ivf"),
        include_bytes!("../../../../test_data/av1_aomenc_lossless_segq_all_zero.ivf"),
        include_bytes!("../../../../test_data/av1_aomenc_lossless_segq_mixed.ivf"),
        include_bytes!("../../../../test_data/av1_aomenc_delta_lf.ivf"),
        include_bytes!("../../../../test_data/av1_libaom_activemap_cyclic_refresh.ivf"),
        include_bytes!("../../../../test_data/av1_aomenc_194x72.ivf"),
    ];
    let mut checked = Vec::new();
    for (clip, data) in clips.iter().enumerate() {
        let frames = decode_clip_frames(data);
        checked.push(frames.len());
        for (index, frame) in frames.iter().enumerate() {
            let at = format!("clip {clip} frame {index}");
            let base = frame.frame_type.base_qp.unwrap();
            let grid = extract_qp_grid_from_parsed(frame, index, i16::from(base)).unwrap();
            let (w, h) = (frame.dimensions.width, frame.dimensions.height);
            assert_eq!((grid.block_w, grid.block_h), (4, 4), "{at}");
            assert_eq!(
                (grid.grid_w, grid.grid_h),
                (w.div_ceil(4), h.div_ceil(4)),
                "{at}"
            );
            // Paint every block's qindex over its 4x4 units; no unit may be painted twice.
            let mut want = vec![-1i16; grid.qp.len()];
            for cu in units(frame) {
                for y in (cu.y / 4)..((cu.y + cu.height).min(h).div_ceil(4)) {
                    for x in (cu.x / 4)..((cu.x + cu.width).min(w).div_ceil(4)) {
                        let cell = &mut want[(y * grid.grid_w + x) as usize];
                        assert_eq!(*cell, -1, "{at}: ({x}, {y}) covered twice");
                        *cell = i16::from(qindex(frame, cu));
                    }
                }
            }
            assert_eq!(grid.qp, want, "{at}");
            let decoded = &frame.decoded.as_ref().unwrap().outcome;
            if decoded.superblocks_decoded == decoded.superblocks_total {
                assert!(
                    !want.contains(&-1),
                    "{at}: a fully decoded frame covers every cell"
                );
            }
            let qs = units(frame).iter().map(|cu| i16::from(qindex(frame, cu)));
            assert_eq!(
                (grid.qp_min, grid.qp_max),
                (qs.clone().min().unwrap(), qs.max().unwrap()),
                "{at}"
            );
        }
    }
    assert_eq!(checked, [8, 7, 12, 9, 1, 7, 14, 11], "frames per clip");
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
/// OBUs 4-6 (`segmentation_update_map = 0`) take their segment ids from the previous frame's map
/// (#1007): OBUs 4 and 5 predict from maps of segment 0 only, OBU 6 (`primary_ref_frame` 6,
/// ALTREF) from one with segments 0..7.
#[test]
fn delta_q_with_segmentation_block_qindex_matches_dav1d() {
    const ORACLE: [(usize, u64); 7] = [
        (95, 0x100d_7a2c_8bfc_9fb9),  // 15..=117
        (222, 0xb5e2_cb7e_20ca_6937), // 32..=132
        (182, 0x56f6_9541_87c9_d403), // 97..=117
        (152, 0x4e9f_ef08_372a_9a8c), // 118..=118
        (150, 0x7023_c70d_2e98_d425), // 117..=117
        (6, 0x61d5_2232_ef0d_fb6d),   // 120..=120
        (185, 0x251a_ac08_928c_2ef2), // 60..=146
    ];
    let frames = decode_clip_frames(DELTAQ_SEGMENTATION);
    assert_eq!(frames.len(), 7);
    for (index, (frame, expected)) in frames.iter().zip(&ORACLE).enumerate() {
        assert_eq!(frame.segmentation.update_map, index < 4, "frame {index}");
        assert_eq!(frame_digest(frame, None), *expected, "frame {index}");
    }

    // OBU 6, block by block as dav1d has it: 102 of its 185 blocks are outside segment 0 (all
    // were reported in segment 0 at qindex 60 before #1007); the block at (0, 0) is in segment 7.
    let last = &frames[6];
    assert!(last.segmentation.enabled && !last.delta_q_enabled);
    assert_eq!(
        units(last).iter().filter(|cu| cu.segment_id != 0).count(),
        102
    );
    let origin = units(last)
        .iter()
        .find(|cu| (cu.x, cu.y) == (0, 0))
        .unwrap();
    assert_eq!((origin.segment_id, qindex(last, origin)), (7, 146));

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

/// Every block's segment id against dav1d's `b->seg_id`, on every frame of every clip with
/// segmentation (#1007). The ids of `segmentation_update_map = 0` frames come from the previous
/// frame's map: OBUs 4-6 of the delta-Q clip, 5 inter frames of `segmentation_palette` and frames
/// 4-6 of the lossless clips (whose maps are all segment 0).
#[test]
fn block_segment_ids_match_dav1d_on_every_segmentation_clip() {
    let check = |clip: &[u8], oracle: &[(usize, u64)]| {
        let frames = decode_clip_frames(clip);
        assert_eq!(frames.len(), oracle.len());
        for (index, (frame, expected)) in frames.iter().zip(oracle).enumerate() {
            assert_eq!(segment_digest(frame, None), *expected, "frame {index}");
        }
    };
    check(
        DELTAQ_SEGMENTATION,
        &[
            (95, 0x1df3_cf0c_73b8_72a1),  // 0..=7
            (222, 0x3d5d_6ebe_cfa3_5e31), // 0..=7
            (182, 0x6be9_c3f2_c41f_1c7c), // 0..=0
            (152, 0xdbd8_61a0_e330_0990), // 0..=0
            (150, 0x8dcc_153a_cf7e_2d23), // 0..=0
            (6, 0x866c_9257_8d57_0acf),   // 0..=0
            (185, 0x9461_27db_c85f_6d4b), // 0..=7
        ],
    );
    check(
        SEGMENTATION_PALETTE,
        &[
            (112, 0xbbb6_7730_82a4_8779), // 0..=7
            (127, 0x7f55_5e15_1bd6_c193), // 0..=0
            (175, 0x68b4_df38_44c6_8001), // 0..=0
            (152, 0x4b93_e597_019e_9f3d), // 0..=0
            (144, 0xc1c9_68f4_ceea_15fa), // 0..=0
            (143, 0xd672_0426_1f83_223d), // 0..=0
            (139, 0xd911_47c0_f5c3_0e7f), // 0..=0
            (165, 0x0b7b_05a8_0858_47a1), // 0..=0
        ],
    );
    check(
        include_bytes!("../../../../test_data/av1_rav1e_testsrc2.ivf"),
        &[
            (377, 0x1c18_596b_25f9_df59), // 0..=4
            (353, 0xe0c9_fc5a_8a20_ee91), // 0..=4
            (236, 0x8600_e6b6_86da_8caf), // 0..=4
            (197, 0x6cbe_c74e_774b_63b6), // 2..=3
            (188, 0x3ac9_51fa_d382_2095), // 0..=3
            (398, 0x5210_008d_3be4_e040), // 0..=4
            (254, 0x38dd_ffb4_6e25_6f3c), // 0..=4
            (212, 0x0937_f636_512f_b4ac), // 0..=3
            (194, 0x1f5b_f24f_c9e2_a313), // 0..=3
            (293, 0x6da8_0728_7607_9616), // 0..=3
            (173, 0xd5c6_b128_e622_47cd), // 0..=3
            (188, 0x8595_baca_6c92_b628), // 0..=3
        ],
    );
    // Every block of the lossless clips is in segment 0 (the digests equal the qindex ones, whose
    // qindex is 0 everywhere too).
    const LOSSLESS: [(usize, u64); 9] = [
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
    check(
        include_bytes!("../../../../test_data/av1_aomenc_lossless_segq_all_zero.ivf"),
        &LOSSLESS,
    );
    check(
        include_bytes!("../../../../test_data/av1_aomenc_lossless_segq_lossy_segment.ivf"),
        &LOSSLESS,
    );
    let mixed = decode_clip_frames(include_bytes!(
        "../../../../test_data/av1_aomenc_lossless_segq_mixed.ivf"
    ));
    assert_eq!(
        segment_digest(&mixed[0], Some(77)),
        (77, 0xe3bb_c148_03d8_4f96) // 0..=7
    );
}

/// libaom real-time mode with an active map and cyclic refresh (`scripts/av1_activemap_enc.c`):
/// the inactive window is segment 7 with `SEG_LVL_SKIP` (so `SegIdPreSkip`), cyclic refresh
/// puts blocks in segments 1 and 2 with ALT_Q, and frame 12 has `segmentation_temporal_update`.
/// Before #1011 the parser read `inter_mode` for the first segment-7 block of frame 1 and lost
/// its place (65 blocks against dav1d's 63); before #1007 frame 12's temporally predicted
/// blocks took segment 0 and the parser lost its place there too.
#[test]
fn skip_segment_and_temporal_update_clip_matches_dav1d_block_by_block() {
    let frames = decode_clip_frames(include_bytes!(
        "../../../../test_data/av1_libaom_activemap_cyclic_refresh.ivf"
    ));
    const QINDEX: [(usize, u64); 14] = [
        (177, 0xbe29_e512_a593_8f96), // 76..=76
        (63, 0x8e61_9484_918a_6081),  // 111..=190
        (57, 0x2792_17bb_532f_e295),  // 134..=210
        (42, 0xd294_defc_683b_d234),  // 156..=230
        (24, 0xa0fe_8e5f_138b_7d21),  // 160..=234
        (30, 0x33b4_4fdf_4751_fdb8),  // 162..=236
        (48, 0x974e_6513_e9b1_b1b1),  // 158..=232
        (45, 0x6520_594e_122d_b17f),  // 172..=245
        (45, 0x0c2e_c1d3_681e_ad21),  // 169..=242
        (51, 0x5a3d_41d9_7a0c_2800),  // 177..=249
        (48, 0x066d_48f9_8bd8_bc76),  // 174..=246
        (51, 0x9155_4daf_dc19_1968),  // 175..=246
        (33, 0xe782_7a13_5d58_93f9),  // 176..=247
        (60, 0x0b45_f881_42be_b719),  // 189..=246
    ];
    const SEGMENT: [(usize, u64); 14] = [
        (177, 0x40e7_7049_67a7_d17f), // 0..=0
        (63, 0xd9e3_feb2_5c38_2765),  // 0..=7
        (57, 0x4f97_b786_6397_d3fa),  // 0..=7
        (42, 0x9a68_bcd2_3fac_0d39),  // 0..=7
        (24, 0x4e94_7bbc_7f59_a848),  // 0..=7
        (30, 0xa02d_e761_ea82_a778),  // 0..=7
        (48, 0xf3f9_68d5_8a01_1f36),  // 0..=7
        (45, 0x3838_fc87_fb18_cd7b),  // 0..=2
        (45, 0xf7bc_1f42_1678_fb40),  // 0..=7
        (51, 0x102a_ad4a_0328_d7cb),  // 0..=7
        (48, 0x6a37_c67f_3a83_3d9d),  // 0..=7
        (51, 0xa904_317b_c284_3b58),  // 0..=7
        (33, 0x06e0_e4ba_678f_0fc0),  // 0..=7
        (60, 0x7001_12c0_46c6_9104),  // 0..=7
    ];
    assert_eq!(frames.len(), 14);
    for (index, frame) in frames.iter().enumerate() {
        assert_eq!(frame_digest(frame, None), QINDEX[index], "frame {index}");
        assert_eq!(segment_digest(frame, None), SEGMENT[index], "frame {index}");
        let seg = &frame.segmentation;
        assert_eq!(seg.enabled, index > 0, "frame {index}");
        assert_eq!(seg.temporal_update, index == 12, "frame {index}");
        if seg.enabled {
            assert!(seg.seg_id_pre_skip && seg.forces_global_mv(7) && seg.disables_skip_mode(7));
        }
    }
    // dav1d's segment-7 blocks: 41, one on frame 1 at (0, 64). Every one is skipped, and every
    // inter one is GLOBALMV with no mode read.
    let skip_segment: Vec<(usize, &CodingUnit)> = frames
        .iter()
        .enumerate()
        .flat_map(|(i, f)| units(f).iter().map(move |cu| (i, cu)))
        .filter(|(_, cu)| cu.segment_id == 7)
        .collect();
    assert_eq!(skip_segment.len(), 41);
    assert_eq!(
        skip_segment
            .iter()
            .filter(|(i, _)| *i == 1)
            .map(|(_, cu)| (cu.x, cu.y))
            .collect::<Vec<_>>(),
        vec![(0, 64)]
    );
    assert!(skip_segment.iter().all(|(_, cu)| cu.skip && !cu.skip_mode));
    let inter = skip_segment
        .iter()
        .filter(|(_, cu)| cu.ref_frames[0] != crate::tile::RefFrame::Intra)
        .count();
    assert!(inter > 0);
    assert!(skip_segment
        .iter()
        .filter(|(_, cu)| cu.ref_frames[0] != crate::tile::RefFrame::Intra)
        .all(|(_, cu)| cu.mode == crate::tile::PredictionMode::GlobalMv));
}
