//! Symbol-for-symbol comparisons against recorded dav1d traces.

use super::test_support::*;
use crate::overlay_extraction::DecodeOutcome;

/// Ground truth from a dav1d 1.5.1 build with `DEBUG_BLOCK_INFO` enabled (single-threaded,
/// decoding `test_data/av1_test.ivf`): the arithmetic decoder's `rng` right after each
/// `partition` symbol of the first 128x128 superblock of frame 0 (`poc=0`), and right after
/// the *first block's* `skip` symbol.
///
/// ```text
/// poc=0,y=0,x=0,bl=0,ctx=0,bp=3: r=63552
/// poc=0,y=0,x=0,bl=1,ctx=0,bp=3: r=50112
/// poc=0,y=0,x=0,bl=2,ctx=0,bp=3: r=54632
/// poc=0,y=0,x=0,bl=3,ctx=0,bp=7: r=51232
/// Post-skip[0]: r=49528
/// ```
///
/// The point is the order: AV1 decodes a block as soon as its partition is known, so the first
/// block must be visited right after the 4th partition symbol (`r=51232`) and its `skip` must
/// come next, before any further partition symbol. The parser used to read the superblock's
/// whole partition tree first and every block afterwards.
#[test]
fn frame_0_blocks_are_decoded_between_partition_symbols_like_dav1d() {
    let (_hdr, frames) = crate::ivf::parse_ivf_frames(AV1_IVF_FIXTURE).unwrap();
    let seq_bytes = find_seq_header_bytes(&frames).expect("fixture has a sequence header");
    let obu_data: Vec<u8> = [seq_bytes.as_slice(), frames[0].data.as_slice()].concat();
    let parsed = super::super::parser::ParsedFrame::parse(&obu_data).unwrap();
    let params = parsed.coding_params();

    // dav1d reads no delta_q for this frame (it would show up as `Post-delta_q` right after
    // `Post-cdef_idx` on the first block, which sits at a superblock origin).
    assert!(!params.delta_q_enabled, "frame 0 has delta_q_present = 0");

    let base_qp = parsed.frame_type.base_qp.unwrap() as i16;
    let qcat = (base_qp > 20) as u8 + (base_qp > 60) as u8 + (base_qp > 120) as u8;
    let mut state = crate::tile::TileState {
        decoder: crate::SymbolDecoder::new_with_qcat(&parsed.tile_data, qcat).unwrap(),
        tile_ctx: crate::tile::TileContext::new(
            (parsed.dimensions.sb_cols * parsed.dimensions.sb_size).div_ceil(4),
            (parsed.dimensions.sb_rows * parsed.dimensions.sb_size).div_ceil(4),
        ),
    };
    state.tile_ctx.start_superblock_row();

    // Stop at the first leaf and report where the decoder stood when it was reached.
    let mut first_leaf = None;
    let result = crate::tile::partition::parse_partition_recursive(
        &mut state,
        0,
        0,
        crate::tile::BlockSize::Block128x128,
        params.mi_rows,
        params.mi_cols,
        0,
        &mut |state, leaf, _origin| {
            first_leaf = Some((leaf.x, leaf.y, leaf.size, state.decoder.decoder.range));
            Err(bitvue_engine::BitvueError::InvalidData(
                "stop at the first leaf".to_string(),
            ))
        },
    );
    assert!(result.is_err());
    let (x, y, size, range) = first_leaf.expect("a leaf was reached");
    assert_eq!((x, y), (0, 0));
    assert_eq!(
        (size.width(), size.height()),
        (8, 16),
        "VERT_B's first block is the full-height left one"
    );
    assert_eq!(
        range, 51232,
        "the first leaf follows the 4th partition symbol"
    );
}

/// Ground truth from the same dav1d 1.5.1 trace (see
/// `frame_0_blocks_are_decoded_between_partition_symbols_like_dav1d`): the decoder's `rng`
/// after each syntax element of frame 0's first block, up to its first coefficient token.
///
/// ```text
/// poc=0,y=0,x=0,bl=0..3 ...                   r=63552, 50112, 54632, 51232   (partition x4)
/// Post-skip[0]: r=49528          Post-cdef_idx[0]: r=49864
/// Post-ymode[0]: r=47640         Post-uvmode[0]: r=60524
/// Post-y_pal[1]: r=49216         Post-pal[pl=0,sz=2,...]: r=43528
/// Post-uv_pal[0]: r=57128        Post-y-pal-indices: r=33029   (128 symbols)
/// Post-tx[7]: r=49524            Post-non-zero[2][0][0]: r=48266
/// Post-txtp-intra[7->1][0][6->2]: r=59440
/// Post-eob_bin_128[0][0][4]: r=59456  Post-eob_hi_bit: r=56960  Post-eob[9]: r=56840
/// Post-lo_tok[2][0][1][9=3=1]: r=55611
/// ```
///
/// The block is an 8x16 palette block with `tx=7` (`RTX_8X16`): one rectangular transform
/// (not a 16x16 one, which would read a 256-coefficient `eob_bin` alphabet), a transform type
/// chosen from the 7-symbol intra set because the *smaller* side is 8, then `eob` and the
/// end-of-block token. Each value pins a decision that was once wrong here: `tx_size` for a
/// rectangular block and its per-axis context, and the `get_tx_set` side that picks the CDF.
#[test]
fn frame_0_first_block_matches_the_dav1d_trace_through_its_end_of_block_token() {
    const ORACLE: &[u32] = &[
        63552, 50112, 54632, 51232, // partition symbols
        49528, 49864, 47640, 60524, // skip, cdef_idx, ymode, uvmode
        49216, 43528, 57128, 33029, // y_pal, palette colours, uv_pal, palette indices
        49524, 48266, 59440, // tx_size, all_zero, transform type
        59456, 56960, 56840, 55611, // eob_bin, eob_hi_bit, eob, first token
    ];
    let (_hdr, frames) = crate::ivf::parse_ivf_frames(AV1_IVF_FIXTURE).unwrap();
    let seq_bytes = find_seq_header_bytes(&frames).expect("fixture has a sequence header");
    let obu_data: Vec<u8> = [seq_bytes.as_slice(), frames[0].data.as_slice()].concat();
    let parsed = super::super::parser::ParsedFrame::parse(&obu_data).unwrap();
    let params = parsed.coding_params();

    let base_qp = parsed.frame_type.base_qp.unwrap() as i16;
    let qcat = (base_qp > 20) as u8 + (base_qp > 60) as u8 + (base_qp > 120) as u8;
    let mut state = crate::tile::TileState {
        decoder: crate::SymbolDecoder::new_with_qcat(&parsed.tile_data, qcat).unwrap(),
        tile_ctx: crate::tile::TileContext::new(
            (parsed.dimensions.sb_cols * parsed.dimensions.sb_size).div_ceil(4),
            (parsed.dimensions.sb_rows * parsed.dimensions.sb_size).div_ceil(4),
        ),
    };
    state.tile_ctx.start_superblock_row();
    state.decoder.decoder.range_trace = Some(Vec::new());

    let mut sb_ctx = crate::tile::SuperblockCtx::new(0, 0, parsed.dimensions.sb_size);
    let _ = crate::tile::partition::parse_partition_recursive(
        &mut state,
        0,
        0,
        crate::tile::BlockSize::Block128x128,
        params.mi_rows,
        params.mi_cols,
        0,
        &mut |state, leaf, _origin| {
            let rect = crate::tile::BlockRect {
                x: leaf.x,
                y: leaf.y,
                width: leaf.size.width(),
                height: leaf.size.height(),
            };
            // Decode the first block only; whatever follows its end-of-block token is
            // covered by later oracle checkpoints.
            let _ = crate::tile::parse_coding_unit(state, &mut sb_ctx, rect, &params, base_qp);
            Err(bitvue_engine::BitvueError::InvalidData(
                "stop after the first block".to_string(),
            ))
        },
    );
    let trace: Vec<u32> = state
        .decoder
        .decoder
        .range_trace
        .take()
        .unwrap()
        .into_iter()
        .map(|(rng, _, _)| rng)
        .collect();

    // The four partition symbols come first, back to back.
    assert_eq!(&trace[..4], &ORACLE[..4]);
    // Everything after is an in-order subsequence; the palette index map is the longest gap
    // (127 context-coded symbols between `uv_pal` and `tx_size`).
    let mut at = 4;
    for (i, want) in ORACLE.iter().enumerate().skip(4) {
        let found = trace[at..]
            .iter()
            .take(140)
            .position(|r| r == want)
            .unwrap_or_else(|| {
                panic!("oracle checkpoint #{i} (r={want}) not reached after symbol {at}")
            });
        at += found + 1;
    }
}

/// The whole key frame (frame 0, 320x240, 82,966 coded symbols) decodes bit-exactly like
/// dav1d 1.5.1: after every symbol of a multi-symbol alphabet the arithmetic decoder's
/// `(rng, cnt, dif)` equals the reference decoder's.
///
/// The reference values come from a dav1d build with a one-line trace in `ctx_norm`
/// (`MS rng=%u cnt=%d dif=%llx` after each decode, `--threads 1 --limit 1`). They are folded into
/// an FNV-1a-64 of the lines `"{rng} {cnt} {dif}\n"` (`dif` in decimal) so the test needs no
/// 82,966-line fixture. Any wrong CDF, context, symbol order or missing/extra read changes the
/// digest; unlike the first-block test above, this covers every block of the frame --
/// palette maps, rectangular and 64-wide transforms, 1D transform classes, chroma, filter
/// intra, golomb tails.
///
/// Symbols of one-symbol alphabets (the placeholder `partition` read of a 4x4 child) consume no
/// bits and are not part of the trace.
#[test]
fn frame_0_decodes_bit_exactly_like_dav1d() {
    const ORACLE_SYMBOLS: usize = 82_966;
    const ORACLE_DIGEST: u64 = 0xe7c9_0862_8b33_a6a4;

    let (_hdr, frames) = crate::ivf::parse_ivf_frames(AV1_IVF_FIXTURE).unwrap();
    let seq_bytes = find_seq_header_bytes(&frames).expect("fixture has a sequence header");
    let obu_data: Vec<u8> = [seq_bytes.as_slice(), frames[0].data.as_slice()].concat();
    let parsed = super::super::parser::ParsedFrame::parse(&obu_data).unwrap();
    let params = parsed.coding_params();

    let base_qp = parsed.frame_type.base_qp.unwrap() as i16;
    let qcat = (base_qp > 20) as u8 + (base_qp > 60) as u8 + (base_qp > 120) as u8;
    let dims = &parsed.dimensions;
    let mut state = crate::tile::TileState {
        decoder: crate::SymbolDecoder::new_with_qcat(&parsed.tile_data, qcat).unwrap(),
        tile_ctx: crate::tile::TileContext::new(
            (dims.sb_cols * dims.sb_size).div_ceil(4),
            (dims.sb_rows * dims.sb_size).div_ceil(4),
        ),
    };
    state.decoder.decoder.range_trace = Some(Vec::new());

    let mut qp = base_qp;
    for sb_y in 0..dims.sb_rows {
        state.tile_ctx.start_superblock_row();
        for sb_x in 0..dims.sb_cols {
            let (_sb, new_qp) = crate::parse_superblock(
                &mut state,
                sb_x * dims.sb_size,
                sb_y * dims.sb_size,
                dims.sb_size,
                &params,
                qp,
            )
            .expect("frame 0 parses without error");
            qp = new_qp;
        }
    }

    let trace = state.decoder.decoder.range_trace.take().unwrap();
    let mut digest = 0xcbf2_9ce4_8422_2325u64;
    for (rng, cnt, dif) in &trace {
        for byte in format!("{rng} {cnt} {dif}\n").bytes() {
            digest ^= u64::from(byte);
            digest = digest.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    assert_eq!(trace.len(), ORACLE_SYMBOLS, "number of coded symbols");
    assert_eq!(digest, ORACLE_DIGEST, "decoder state diverges from dav1d");
}

/// The fixture's chunk 1 holds a hidden frame (refreshes slot 6) and the shown frame
/// (refreshes slot 2), both with order hint 1: state threaded across it must contain both
/// refreshes, not only the first frame's.
#[test]
fn state_threading_applies_every_frame_of_a_temporal_unit() {
    let (_hdr, frames) = crate::ivf::parse_ivf_frames(AV1_IVF_FIXTURE).unwrap();
    let seq_bytes = find_seq_header_bytes(&frames).expect("fixture has a sequence header");
    let seq = crate::parse_sequence_header(
        &crate::obu::ObuIterator::new(&seq_bytes)
            .next_obu_with_offset()
            .unwrap()
            .unwrap()
            .obu
            .payload,
    )
    .unwrap();
    let state = crate::frame_header_full::thread_ref_state_before(&frames, &seq, 2).unwrap();
    let hints = state.ref_order_hint();
    assert_eq!(hints[6], 1, "hidden frame's refresh of slot 6");
    assert_eq!(hints[2], 1, "shown frame's refresh of slot 2");
    assert_eq!(hints[0], 0, "slot 0 still holds the key frame");
}

/// Decodes the first `count` frames of the fixture in decode order (one entry per Frame OBU,
/// so a hidden frame is its own entry), threading reference state and the motion field, and
/// returns each frame's `(rng, cnt, dif)` trace.
fn decode_fixture_traces(count: usize) -> Vec<Vec<(u32, i32, usize)>> {
    decode_traces(AV1_IVF_FIXTURE, count)
}

/// [`decode_fixture_traces`] for any IVF.
fn decode_traces(ivf: &[u8], count: usize) -> Vec<Vec<(u32, i32, usize)>> {
    decode_outcomes_and_traces(ivf, count)
        .into_iter()
        .map(|(_, trace)| trace)
        .collect()
}

/// `(rng, cnt, dif)` after every symbol of one frame.
type SymbolTrace = Vec<(u32, i32, usize)>;

/// One frame's dav1d oracle: symbol count and FNV-1a digest of its trace.
type FrameOracle = (usize, u64);

/// [`decode_traces`] plus each frame's [`DecodeOutcome`] (what
/// `Provenance::Verified` is judged from).
fn decode_outcomes_and_traces(ivf: &[u8], count: usize) -> Vec<(DecodeOutcome, SymbolTrace)> {
    let (_hdr, frames) = crate::ivf::parse_ivf_frames(ivf).unwrap();
    let seq_bytes = find_seq_header_bytes(&frames).expect("stream has a sequence header");
    let seq = crate::parse_sequence_header(
        &crate::obu::ObuIterator::new(&seq_bytes)
            .next_obu_with_offset()
            .unwrap()
            .unwrap()
            .obu
            .payload,
    )
    .unwrap();
    let mut state = crate::overlay_extraction::StreamDecodeState::new();
    let mut traces = Vec::new();
    for chunk in &frames {
        let units = crate::overlay_extraction::stream_state::frame_units(
            &chunk.data,
            seq.reduced_still_picture_header,
        );
        for unit in &units {
            if traces.len() == count {
                return traces;
            }
            let obu_data = [seq_bytes.as_slice(), unit.as_slice()].concat();
            let frame = state.decode_next(&obu_data, &seq).unwrap();
            let outcome = frame
                .decoded
                .as_ref()
                .map(|d| d.outcome)
                .unwrap_or_default();
            traces.push((outcome, state.last_trace.clone()));
        }
        // A unit without a frame (a `show_existing_frame` header) still updates the state.
        if units.is_empty() {
            let obu_data = [seq_bytes.as_slice(), chunk.data.as_slice()].concat();
            state.skip_unit(&obu_data).unwrap();
        }
    }
    traces
}

/// Every symbol the decoder reads for the first five frames of the fixture (key frame, hidden
/// ARF, shown inter frame, two more inter frames) is identical to dav1d's: the arithmetic
/// decoder's `(rng, cnt, dif)` after each symbol, from a dav1d 1.5.1 debug build with its
/// `msac` instrumented. Comparing the full state (not only the decoded value) catches reads
/// with a wrong probability even when they decode to the same bit. Each tuple is the symbol
/// count and the FNV-1a digest of the `"{rng} {cnt} {dif}\n"` lines of the whole frame.
///
/// Frames 1..=4 exercise: a temporal unit holding two frames (reference state threaded
/// through both), CDFs loaded from a reference (`primary_ref_frame`), MV candidate stacks and
/// contexts, temporal projection, the compound syntax, and chroma transform types inherited
/// from luma.
#[test]
fn first_five_frames_decode_symbol_for_symbol_like_dav1d() {
    const ORACLE: [(usize, u64); 5] = [
        (82_966, 0xe7c9_0862_8b33_a6a4),
        (41_785, 0xf637_9543_fc90_f2b5),
        (4_844, 0x7f2d_df0b_b44d_b942),
        (4_149, 0x083f_d2d3_9c64_6428),
        (2_194, 0x73ce_16d6_2ef2_1c03),
    ];
    let traces = decode_fixture_traces(ORACLE.len());
    assert_eq!(traces.len(), ORACLE.len());
    for (frame, (trace, &(symbols, digest))) in traces.iter().zip(&ORACLE).enumerate() {
        let mut hash = 0xcbf2_9ce4_8422_2325u64;
        for (rng, cnt, dif) in trace {
            for byte in format!("{rng} {cnt} {dif}\n").bytes() {
                hash ^= u64::from(byte);
                hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
            }
        }
        assert_eq!(trace.len(), symbols, "frame {frame}: number of symbols");
        assert_eq!(
            hash, digest,
            "frame {frame}: decoder state diverges from dav1d"
        );
    }
}

/// Decodes every frame of `clip` and requires each frame's symbol count and FNV-1a digest of
/// the `"{rng} {cnt} {dif}\n"` lines to equal `oracle`, which comes from dav1d 1.5.1
/// (instrumented `msac`).
fn assert_clip_decodes_like_dav1d(clip: &[u8], oracle: &[(usize, u64)]) {
    let traces = decode_traces(clip, oracle.len());
    assert_eq!(traces.len(), oracle.len());
    for (frame, (trace, expected)) in traces.iter().zip(oracle).enumerate() {
        assert!(
            trace_matches(trace, expected),
            "frame {frame} diverges from dav1d ({} symbols, expected {})",
            trace.len(),
            expected.0
        );
    }
}

/// All 274 frames of the fixture (every Frame OBU in decode order, hidden frames included)
/// decode symbol for symbol like dav1d 1.5.1. This covers what the first-five-frames test
/// cannot: long reference chains, temporal MV projection when a reference slot holds an intra
/// frame (dav1d keeps no motion vectors for those), the tiny 3-byte tiles, and frames that
/// load CDFs from far back. Each entry is the frame's symbol count and the FNV-1a digest of
/// its `"{rng} {cnt} {dif}\n"` lines.
#[test]
fn whole_fixture_decodes_symbol_for_symbol_like_dav1d() {
    const ORACLE: [(usize, u64); 274] = [
        (82_966, 0xe7c9_0862_8b33_a6a4),
        (41_785, 0xf637_9543_fc90_f2b5),
        (4_844, 0x7f2d_df0b_b44d_b942),
        (4_149, 0x083f_d2d3_9c64_6428),
        (2_194, 0x73ce_16d6_2ef2_1c03),
        (2_466, 0x3e1d_d9cf_06bc_5b6b),
        (2_389, 0x5800_aa55_771b_28a0),
        (1_638, 0x6ef4_dbe4_6c4a_7e36),
        (2_378, 0x514c_3f3f_4119_abae),
        (1_470, 0x1290_f7e6_b86b_2904),
        (1_531, 0x3dc8_7a18_4db8_341a),
        (53, 0xd917_b23f_be83_ec37),
        (7_573, 0xb9b7_f172_4565_b9da),
        (2_856, 0x06cb_0a00_bf47_3238),
        (2_277, 0xbd56_bd67_cd29_db6d),
        (2_076, 0x3d3c_9d8b_f155_c613),
        (2_608, 0x6fe8_a078_4128_2e31),
        (3_228, 0x9911_9c8c_4337_5df3),
        (2_506, 0x243d_e85e_30ee_38e1),
        (2_328, 0xa0b4_cd7c_cd16_820f),
        (2_494, 0x8642_bf98_d2a8_739e),
        (2_097, 0x9a3a_3345_3edb_98ae),
        (54, 0x2bb4_1364_35d1_1e72),
        (13_885, 0x753a_7ad2_87ef_3969),
        (3_128, 0x508e_3425_b38d_6082),
        (3_038, 0xa176_0921_02d1_53b1),
        (4_133, 0xa826_7102_dd0a_8e03),
        (3_264, 0xd3b7_d493_0bf2_a1b8),
        (30_637, 0xbd30_3955_2fba_baec),
        (2_495, 0xacbf_101b_20d1_2218),
        (2_039, 0x3898_bf9b_7442_6bac),
        (2_302, 0xc911_ee02_a185_a1b0),
        (2_684, 0x7da3_4b5f_69b9_d35a),
        (54, 0x2bb4_1364_35d1_1e72),
        (11_846, 0x9641_53b8_0e18_67d4),
        (3_338, 0x7792_eb46_e352_52cd),
        (2_320, 0xd998_ca4c_b9dc_cff1),
        (3_758, 0x1454_de33_f2da_bdc4),
        (2_505, 0xfa83_2b5e_6113_a3d0),
        (3_017, 0xff78_58c8_13a1_3d08),
        (3_116, 0xa68e_ac26_4b87_48e6),
        (2_606, 0x1af6_aa4b_0c2c_1ca2),
        (2_318, 0x15bb_a4e3_8ae9_0bf3),
        (2_767, 0x3015_bde3_0370_039b),
        (54, 0x2bb4_1364_35d1_1e72),
        (38_504, 0xe074_e0a0_347f_0836),
        (2_781, 0x09a6_2650_9896_b7d8),
        (3_251, 0x5318_cd06_70e2_89c8),
        (3_114, 0x7e70_a3ad_c5ed_bbd5),
        (2_267, 0x379d_493c_4dfb_1d48),
        (4_031, 0xaaba_84b8_dd3c_47f0),
        (3_363, 0x527f_8010_3e1d_d041),
        (3_042, 0x3dec_2c00_38b4_f520),
        (2_651, 0xb291_4c29_a113_c92c),
        (2_926, 0xd894_1e20_143a_e743),
        (62, 0x0554_0322_5ed1_7605),
        (12_920, 0x8347_5b42_c770_67dc),
        (4_358, 0xccba_2c27_b88a_0422),
        (3_824, 0xad74_2adb_ed6a_f135),
        (5_316, 0x3643_a955_48a3_38fd),
        (3_776, 0x5d58_4bc9_c69c_1a76),
        (3_981, 0xa4aa_31f9_7f10_d098),
        (2_935, 0x2488_6101_7f8f_42cf),
        (2_865, 0x2956_bafd_6aab_4a29),
        (2_925, 0xc4fc_4a7a_1e71_bc64),
        (3_102, 0x41f4_00be_cb93_b274),
        (55, 0x3add_fc6c_ce8a_08dd),
        (33_754, 0xfb27_67b8_9a62_cf23),
        (4_151, 0x6394_02e8_bcf2_66ce),
        (3_750, 0x5437_c747_cd4b_2a54),
        (2_621, 0xe45c_2d47_ce11_7c9a),
        (6_311, 0x1d38_a2e4_fbd1_2110),
        (3_915, 0x0534_a164_19bb_2141),
        (3_284, 0x401a_f6c3_0a40_1090),
        (3_698, 0xe843_36cf_0945_e209),
        (3_196, 0xff31_fcb4_4d4d_a60a),
        (3_297, 0x701a_4212_5937_112d),
        (56, 0x653f_eac3_a2d4_de26),
        (11_376, 0xb71b_dc4d_b9a0_4cc6),
        (4_291, 0xe730_7a77_1ca5_07c3),
        (2_957, 0xf026_6cff_1c34_e26a),
        (4_570, 0xc8fe_2a4d_2ac3_c12b),
        (3_323, 0x0c2c_b134_247a_81b6),
        (38_935, 0x428a_0b8b_1fa8_9074),
        (3_390, 0xe099_931f_84a6_ea31),
        (2_426, 0x57b3_4b19_1e43_29bd),
        (2_539, 0x3eb0_3fd3_37d2_072d),
        (3_228, 0xb0ad_acac_b628_dc4f),
        (53, 0xd917_b23f_be83_ec37),
        (18_813, 0xff35_6513_b7fd_c65c),
        (3_321, 0xf2c6_e9df_a903_14ef),
        (2_687, 0xadff_a1c1_3388_efb5),
        (3_996, 0x9e04_8174_1642_ca1c),
        (3_223, 0xedec_db08_5e4b_d387),
        (3_320, 0x30a2_ee3c_b5ba_a9ad),
        (3_398, 0x26a9_1259_adb1_af0b),
        (2_915, 0x784a_b2d4_db79_6c3b),
        (2_337, 0xdd31_c7ce_0a9b_7395),
        (3_253, 0x0858_094c_8758_d861),
        (54, 0x2bb4_1364_35d1_1e72),
        (39_311, 0x9d03_42c2_738d_f522),
        (3_688, 0x66ef_4700_5dc2_370c),
        (2_992, 0x348e_6e3e_3098_8643),
        (4_064, 0xc2a8_9f49_8b83_578f),
        (2_924, 0x2cbe_1b67_0fa8_47bd),
        (4_336, 0xbd9d_0436_5ada_d2b0),
        (3_451, 0xe7e8_3fc5_cac5_4bc8),
        (2_946, 0x8ea3_11f5_ffea_f3e1),
        (2_804, 0x7b25_b0eb_c2a8_73d2),
        (3_785, 0x4fb1_209a_8c0a_a959),
        (62, 0x0554_0322_5ed1_7605),
        (14_088, 0x4c4c_d3f4_37ff_311e),
        (4_958, 0xba71_5f2d_125d_6269),
        (4_534, 0x9913_c4d4_d51b_c435),
        (6_903, 0xa97d_98ce_97e2_dbea),
        (4_138, 0xed69_be73_b694_7f5c),
        (4_910, 0xdb63_9d3f_8a89_b466),
        (3_507, 0x3529_dadf_c344_4c4c),
        (2_997, 0x20de_50f2_f710_1b1f),
        (3_305, 0x147e_cab8_6c79_b0d9),
        (3_856, 0x6a3f_27a4_74ce_eadc),
        (55, 0x3add_fc6c_ce8a_08dd),
        (8_248, 0x8770_781b_2990_5cd8),
        (4_645, 0x23f5_8406_8a08_8840),
        (2_934, 0x2e59_a7fb_10ba_32bb),
        (3_216, 0x6f9e_3caa_7ac1_7550),
        (2_994, 0x6cdb_f7ed_5e8a_2a68),
        (4_385, 0x9c2d_e857_3f76_2454),
        (3_511, 0x2267_02fb_9e17_c7ea),
        (4_120, 0x480d_bfb0_6a43_0b34),
        (3_754, 0x1dd9_3a64_4e9a_7a63),
        (4_300, 0x7a55_79b3_40cc_b818),
        (56, 0x0726_72dc_cd18_5d2e),
        (35_063, 0x24eb_990f_19dc_cb7a),
        (4_838, 0xcce7_d81e_ba93_3840),
        (4_243, 0x1560_6a7d_9888_f9ef),
        (7_623, 0xbbf9_c851_2077_e12d),
        (4_018, 0x70b1_9222_553e_13ed),
        (43_211, 0xa5c7_4bf5_04cc_12ac),
        (4_274, 0x5570_c1e4_aa26_8db9),
        (2_897, 0xbaf9_778b_0074_899e),
        (4_769, 0xba22_86fb_ad93_e911),
        (3_476, 0xc7d5_7e4f_1a05_70f6),
        (53, 0xd917_b23f_be83_ec37),
        (22_551, 0xbc9a_5faa_7246_a410),
        (2_612, 0x820b_3c62_e9f9_5757),
        (2_595, 0x4c8a_a839_a629_f99c),
        (3_424, 0x305a_5ee2_7f2f_d7f3),
        (3_211, 0x42e9_a3f8_1556_f74d),
        (3_926, 0xd800_55c7_b2b1_9681),
        (3_518, 0x14c0_a02c_2b6b_92fc),
        (3_205, 0x32a7_629f_4113_42c9),
        (2_751, 0x045c_7950_d33b_24b3),
        (3_655, 0x7705_96a8_4421_45f1),
        (55, 0x1ac1_8227_1339_2db6),
        (43_772, 0x4c85_dc60_fbd2_4811),
        (3_679, 0x8fcc_8e65_2470_f1a4),
        (3_453, 0x0b98_9347_4b11_448e),
        (4_257, 0x800e_46ee_76d3_e3d4),
        (2_893, 0x32e3_6df7_113b_5bae),
        (4_490, 0xb097_cac7_8fbf_9ab4),
        (4_115, 0x137a_3e26_f967_de83),
        (3_613, 0x5681_004b_48b3_1086),
        (3_239, 0x509b_e8dd_f86a_3566),
        (3_894, 0x8bc3_8343_bb01_c8c3),
        (62, 0x0554_0322_5ed1_7605),
        (13_818, 0xf21c_0be0_daab_fd99),
        (6_079, 0x0ac7_bdc4_f883_3b07),
        (3_897, 0x3e42_1102_7220_b2b5),
        (7_638, 0x0305_59a9_d453_31aa),
        (4_189, 0x2667_8304_0227_0d05),
        (5_493, 0xeac2_a811_d54d_7921),
        (3_115, 0x94ab_17e9_0993_9725),
        (3_147, 0xd894_ab5b_6746_93b3),
        (3_153, 0xf26e_a34e_6429_3e61),
        (3_723, 0x296d_21b1_c5cb_d34a),
        (55, 0x4c0a_0324_edfe_5611),
        (8_510, 0x4d72_b043_25ec_3e59),
        (4_682, 0xc3b8_d2be_2f80_7064),
        (3_605, 0x1600_22c7_5df4_4ebe),
        (3_363, 0x3ad1_2c58_ea7c_ca8f),
        (3_446, 0x73dd_6f47_d8d2_cc0a),
        (4_701, 0x71ff_3fdd_21b3_635e),
        (3_404, 0x2fe3_6b7c_f41d_0d15),
        (4_439, 0xed48_5196_65e9_cb26),
        (4_458, 0xe1ac_16e7_88ba_05ca),
        (4_283, 0x32f6_e205_f9f2_a8e8),
        (129, 0x0840_6362_f2b5_3f3f),
        (11_320, 0x201b_c1aa_0776_e508),
        (5_860, 0x60df_9fd4_3fcd_70e2),
        (5_082, 0x67a3_9d2f_c63b_95ce),
        (5_673, 0x7bbc_a327_edbc_95fe),
        (3_808, 0x2e4f_d66f_ccef_cdab),
        (45_673, 0x8fe8_489c_005f_7188),
        (3_465, 0xc39e_6546_21c0_d3ab),
        (2_898, 0x0c91_104e_7ea3_bfc3),
        (2_884, 0x0d40_86c9_9b5a_cb4b),
        (3_875, 0xa6c7_ad23_ee29_e725),
        (55, 0x3add_fc6c_ce8a_08dd),
        (27_756, 0x467a_e092_db48_c245),
        (3_473, 0xa030_a0c4_e9c0_735d),
        (3_120, 0x468e_256d_0a30_e30f),
        (4_809, 0x96e5_98f2_8fd6_7fc9),
        (3_432, 0xd6ad_57bb_9914_fcc3),
        (3_897, 0xc7e7_9eef_1448_08b4),
        (3_689, 0x70ac_b598_c40e_aa05),
        (3_636, 0xca36_dba0_a6d1_878a),
        (2_554, 0x8dae_7d76_63bf_abb4),
        (3_486, 0xcb42_0dcc_c780_fb7f),
        (218, 0x41b1_ba89_7365_ab6d),
        (63_113, 0xcf09_64ec_3e8c_c1fb),
        (3_390, 0xe7a2_c59f_86d3_fd92),
        (10_438, 0x79ca_eb2e_12c3_fef4),
        (4_290, 0xe025_0852_8717_50df),
        (3_272, 0x8d62_7330_c156_d1aa),
        (5_278, 0x9653_65a3_17a3_49b9),
        (4_025, 0x4431_94e7_7d16_01bc),
        (3_380, 0xca50_8770_1dcb_ad67),
        (3_261, 0x0941_204b_f6e6_2ae3),
        (4_633, 0xa5a0_de7b_1d2d_72a8),
        (82, 0x0eaa_9f80_83ff_affb),
        (13_750, 0x45f0_c270_b6cd_10c4),
        (8_172, 0xf0e9_5b4e_c6bd_8c3f),
        (4_319, 0x8ad8_cc84_ff02_8972),
        (8_307, 0x1e0c_ef1c_60c1_950c),
        (4_391, 0x4f98_9253_53d9_a70f),
        (4_788, 0x4e61_49ed_5700_edad),
        (3_054, 0x09f0_e0e3_c128_d7b8),
        (3_591, 0x25ea_d4af_88e0_44dd),
        (3_350, 0x4688_40e5_f28b_c3bf),
        (3_852, 0xb363_3058_c79b_175a),
        (101, 0x0e1e_c9fb_635e_54f8),
        (7_804, 0xdece_4bca_251b_3ac8),
        (3_789, 0x667b_c03d_7b05_aef2),
        (3_059, 0x208a_3167_ebb6_e43e),
        (3_755, 0xeb2d_c249_1ea5_7bf4),
        (3_484, 0x48c8_f981_8244_aaef),
        (4_732, 0x964f_f44e_5e65_e36a),
        (3_927, 0x428e_5c1c_22a2_239e),
        (4_615, 0xa1b4_290e_42fa_3b1d),
        (4_110, 0x45d0_57f7_4df1_2119),
        (5_140, 0x84a6_cbb0_d945_515b),
        (127, 0xba7f_34b4_a3b1_668a),
        (11_506, 0x8832_17a8_f426_8371),
        (6_274, 0x970d_b8ec_d917_f0c0),
        (4_599, 0x1419_5cef_453f_bc15),
        (5_834, 0x1231_f7c3_0844_a880),
        (4_293, 0xf87d_e8f1_57c6_d703),
        (45_839, 0x242d_091e_f91f_7577),
        (4_071, 0x6455_fe04_5c5f_ee9e),
        (2_846, 0x6d70_2fb4_5420_7336),
        (2_623, 0x7f9f_f1b3_38ef_59d5),
        (3_580, 0x0a41_9dca_6d8c_33aa),
        (54, 0x2bb4_1364_35d1_1e72),
        (33_996, 0xdc6e_cc66_f70e_5976),
        (4_158, 0xd781_47af_d129_9bc8),
        (2_888, 0xe56b_155b_07b7_cea4),
        (4_890, 0x0d74_a565_cd35_2492),
        (3_332, 0x7ab0_dcc7_0df6_df1c),
        (3_401, 0x9086_ef8f_4247_0f98),
        (3_398, 0x5d30_21b8_2de5_2016),
        (3_064, 0xc653_54f2_19c0_5b34),
        (2_682, 0xab32_e416_0596_47bb),
        (3_815, 0x9123_462f_a70d_da49),
        (54, 0x2bb4_1364_35d1_1e72),
        (3_740, 0x1822_f919_8fce_5973),
        (3_594, 0xf529_6976_3389_7125),
        (3_821, 0x8441_858a_bb44_ebc5),
        (2_899, 0x30e4_672d_084a_48c3),
        (5_714, 0x7429_dfbe_f1e8_5b37),
        (4_882, 0xf1fc_22f0_3ff6_4642),
        (3_695, 0x9618_bb3c_02ac_e5ee),
        (4_090, 0xa5b4_8d51_fa97_e63c),
        (3_836, 0xb92f_d650_f448_a2c3),
    ];
    assert_clip_decodes_like_dav1d(AV1_IVF_FIXTURE, &ORACLE);
}

/// 12 frames of a synthetic test pattern encoded with rav1e
/// (`test_data/av1_rav1e_testsrc2.ivf`, see `docs/PARITY_CHECKLIST.md`). Unlike the fixture it
/// is a typical encoder output: every frame updates its CDFs at the end of the frame
/// (`disable_frame_end_update_cdf = 0`), frames load their CDFs from a reference, segmentation
/// features carry over between frames, and its key frame uses loop restoration.
#[test]
fn rav1e_clip_decodes_symbol_for_symbol_like_dav1d() {
    const ORACLE: [(usize, u64); 12] = [
        (35_205, 0xf4d9_4bf6_a511_c1c9),
        (22_555, 0x42d5_5223_c818_2a18),
        (11_473, 0x2aba_ef6c_d37e_9aed),
        (8_381, 0x7973_73b8_e2e5_2884),
        (7_941, 0x1819_8407_bce6_6e1c),
        (20_374, 0xcdb0_c9eb_d52b_09d8),
        (10_645, 0x6431_871b_8538_b750),
        (8_469, 0x7b6e_fc92_c08b_1b1a),
        (7_945, 0x13ad_24e2_75f6_7348),
        (12_429, 0x65b6_a13a_35da_e0ef),
        (8_843, 0xab45_9ff6_76ca_d372),
        (7_863, 0x777e_d8ef_8959_bc8f),
    ];
    assert_clip_decodes_like_dav1d(
        include_bytes!("../../../../../test_data/av1_rav1e_testsrc2.ivf"),
        &ORACLE,
    );
}

/// 13 frames (one hidden) encoded with aomenc: IntraBC and delta-q on the key frame,
/// compound prediction with jnt_comp and masked compound, one interpolation filter shared by
/// both axes (`enable_dual_filter = 0`).
#[test]
fn aomenc_clip_decodes_symbol_for_symbol_like_dav1d() {
    const ORACLE: [(usize, u64); 13] = [
        (36_976, 0x8ad9_2b7c_9793_aec0),
        (19_122, 0xcafe_83d0_6a62_253f),
        (12_248, 0xe7cd_6f61_5a51_e547),
        (11_875, 0x5039_7c82_99d0_01eb),
        (8_005, 0x04b3_a8ea_64c4_e504),
        (7_801, 0x6534_6ff8_eeb5_2875),
        (7_760, 0xd58f_2223_14d3_c2af),
        (10_303, 0xe424_7dbb_a1de_5b36),
        (9_710, 0x47ef_35be_d6d3_eba9),
        (8_740, 0x5769_e594_84ed_da30),
        (7_697, 0x3780_efae_761a_0647),
        (7_396, 0xd3e4_edc0_1224_567d),
        (53, 0x0573_dc75_c66c_f904),
    ];
    assert_clip_decodes_like_dav1d(
        include_bytes!("../../../../../test_data/av1_aomenc_testsrc2.ivf"),
        &ORACLE,
    );
}

/// 12 frames encoded with SVT-AV1 4.2.0: IntraBC on the key frame, hierarchical prediction
/// with compound references, interintra, a single shared interpolation filter.
#[test]
fn svt_av1_clip_decodes_symbol_for_symbol_like_dav1d() {
    const ORACLE: [(usize, u64); 12] = [
        (38_011, 0xc2d7_a4e8_4882_c9c3),
        (16_872, 0x6fa0_6593_810f_b287),
        (14_111, 0x4138_60de_4b02_849b),
        (10_287, 0x40e2_4554_944b_70c5),
        (6_905, 0x75e2_1291_f50b_be32),
        (7_013, 0x278c_b5b9_05f5_2a31),
        (10_393, 0x2cea_3cf9_261d_ddf5),
        (9_541, 0x22c6_a392_f6e6_0bb2),
        (7_660, 0x18e9_3670_c2e3_3d8f),
        (12_720, 0x80b8_3fba_1760_50a4),
        (6_213, 0x2aac_3c40_a08b_177a),
        (9_211, 0x17fe_18f1_94a0_2a25),
    ];
    assert_clip_decodes_like_dav1d(
        include_bytes!("../../../../../test_data/av1_svtav1_testsrc2.ivf"),
        &ORACLE,
    );
}

/// 12 frames from aomenc 3.15.1 with `--tile-columns=3 --tile-rows=2`: a 5x2 superblock frame
/// splits into 5 tile columns (`TileColsLog2` is 3, more than the five tiles need) and 2 tile
/// rows, so every tile is one superblock wide. Covers the tile layout, the size field in front
/// of each tile, per-tile reset of the contexts, tiles of a single byte (an all-skip tile), and
/// the CDFs the frame saves coming from `context_update_tile_id`. dav1d decodes one superblock
/// row of every tile column in turn; the comparison trace is merged in that order.
#[test]
fn aomenc_five_tile_columns_clip_decodes_symbol_for_symbol_like_dav1d() {
    const ORACLE: [(usize, u64); 12] = [
        (42_172, 0x011b_98a6_771a_6170),
        (5_625, 0x83e6_efbd_f738_1b22),
        (8_953, 0x23f8_22ea_d51c_f7ce),
        (5_234, 0xeb69_99fe_67bc_f3c2),
        (6_307, 0x2f6c_3410_04a7_8f09),
        (7_516, 0x9e34_69e4_febf_46c4),
        (8_114, 0x0d4c_0ad9_e392_36b1),
        (5_621, 0x0208_146b_c150_27b8),
        (6_203, 0x1a15_a567_b87d_6f54),
        (4_660, 0xd9c3_dee5_d5e2_a269),
        (6_546, 0x723a_3c80_f8de_84f1),
        (4_549, 0x028b_01af_0dc6_c837),
    ];
    const CLIP: &[u8] = include_bytes!("../../../../../test_data/av1_aomenc_tiles5.ivf");
    assert_clip_decodes_like_dav1d(CLIP, &ORACLE);
}

/// 12 frames from aomenc 3.15.1 with `--tile-columns=1 --tile-rows=1 --num-tile-groups=2`:
/// every frame is a `FrameHeader` OBU and two `TileGroup` OBUs, the second starting at tile 2
/// (`tile_start_and_end_present_flag` set).
#[test]
fn aomenc_two_tile_groups_clip_decodes_symbol_for_symbol_like_dav1d() {
    const ORACLE: [(usize, u64); 12] = [
        (39_070, 0xad66_3c4d_7aa4_5276),
        (5_585, 0x1bf0_7dde_229b_26d3),
        (9_058, 0x9e89_17ce_412b_f4a9),
        (5_044, 0x7023_f4dc_08e7_ed95),
        (6_473, 0x4c39_a0c3_55db_eeca),
        (7_841, 0x13f1_12f8_54c7_200f),
        (8_487, 0x4624_7d14_146c_78e9),
        (5_216, 0xbb39_2607_6a0c_8db2),
        (5_532, 0x3856_f83f_52e9_cfe4),
        (4_540, 0xed17_8cc1_ab1b_cacc),
        (6_472, 0xfc89_d7bb_3292_222b),
        (4_361, 0xd787_4c30_4380_a6d4),
    ];
    const CLIP: &[u8] = include_bytes!("../../../../../test_data/av1_aomenc_tilegroups.ivf");
    assert_clip_decodes_like_dav1d(CLIP, &ORACLE);
}

/// `pick` applied to every decoded frame of `ivf` (every Frame OBU in decode order) and how far
/// its tile decode got.
fn per_frame<T>(
    ivf: &[u8],
    pick: impl Fn(
        &crate::overlay_extraction::ParsedFrame,
        crate::overlay_extraction::DecodeOutcome,
    ) -> T,
) -> Vec<T> {
    let (_hdr, frames) = crate::ivf::parse_ivf_frames(ivf).unwrap();
    let seq_bytes = find_seq_header_bytes(&frames).expect("stream has a sequence header");
    let seq = crate::parse_sequence_header(
        &crate::obu::ObuIterator::new(&seq_bytes)
            .next_obu_with_offset()
            .unwrap()
            .unwrap()
            .obu
            .payload,
    )
    .unwrap();
    let mut state = crate::overlay_extraction::StreamDecodeState::new();
    let mut out = Vec::new();
    for chunk in &frames {
        let units = crate::overlay_extraction::stream_state::frame_units(
            &chunk.data,
            seq.reduced_still_picture_header,
        );
        for unit in &units {
            let obu_data = [seq_bytes.as_slice(), unit.as_slice()].concat();
            let frame = state.decode_next(&obu_data, &seq).unwrap();
            let outcome = frame.decoded.as_ref().expect("frame has tile data").outcome;
            out.push(pick(&frame, outcome));
        }
        if units.is_empty() {
            let obu_data = [seq_bytes.as_slice(), chunk.data.as_slice()].concat();
            state.skip_unit(&obu_data).unwrap();
        }
    }
    out
}

/// Per decoded frame of `ivf`: its `gm_type` and `gm_params`, and how far the tile decode got.
fn global_motion_and_outcome(
    ivf: &[u8],
) -> Vec<(
    [u8; 8],
    crate::frame_header_full::GmParams,
    crate::overlay_extraction::DecodeOutcome,
)> {
    per_frame(ivf, |f, outcome| (f.gm_type, f.gm_params, outcome))
}

/// `test_data/av1_aomenc_globalmotion.ivf`: 30 frames of a synthetic zoom, aomenc with
/// `--enable-global-motion=1` (command in `test_data/README.md`). dav1d decodes all of it. Its job
/// is to be the one clip with `gm_type != IDENTITY` frames (ROTZOOM), which no other clip has, so
/// the checks below hold only if the clip keeps exercising global motion.
const GLOBAL_MOTION_CLIP: &[u8] =
    include_bytes!("../../../../../test_data/av1_aomenc_globalmotion.ivf");

#[test]
fn the_global_motion_clip_has_frames_with_a_global_motion_model() {
    let frames = global_motion_and_outcome(GLOBAL_MOTION_CLIP);
    assert_eq!(frames.len(), 30);
    let with_gm: Vec<usize> = (0..frames.len())
        .filter(|&i| frames[i].0.iter().any(|&t| t != 0))
        .collect();
    assert_eq!(with_gm.first(), Some(&4), "first frame with global motion");
    assert!(with_gm.len() >= 4, "frames with global motion: {with_gm:?}");
}

/// The warp parameters of the first global-motion frame (ALTREF, ROTZOOM), as parsed: a zoom-in
/// has a scale below 1 (`params[2] < 1 << 16`), `params[4] = -params[3]` and `params[5] =
/// params[2]` for ROTZOOM, and the references without a model keep the identity. The values
/// themselves are what the decode below depends on: with them the tile decodes to the end.
#[test]
fn the_global_motion_clip_parses_the_warp_of_its_first_global_motion_frame() {
    let frames = global_motion_and_outcome(GLOBAL_MOTION_CLIP);
    let (gm_type, params, _) = &frames[4];
    assert_eq!(gm_type, &[0, 0, 0, 0, 0, 0, 0, 2]);
    assert_eq!(params[7], [145408, 126976, 64378, -40, 40, 64378]);
    for unmodelled in &params[..7] {
        assert_eq!(unmodelled, &crate::frame_header_full::GM_IDENTITY_PARAMS);
    }
}

/// Every frame of the clip decodes to the end with conformant padding (spec 8.2.4), which is what
/// a symbol-for-symbol match with dav1d implies. Before the global motion vector was part of the
/// candidate stack, the first global-motion frame stopped one superblock short and everything
/// after it was off (#324).
#[test]
fn the_global_motion_clip_decodes_verified_on_every_frame() {
    let frames = global_motion_and_outcome(GLOBAL_MOTION_CLIP);
    let unverified: Vec<usize> = (0..frames.len())
        .filter(|&i| !frames[i].2.is_verified())
        .collect();
    assert!(unverified.is_empty(), "unverified frames: {unverified:?}");
}

/// `test_data/av1_aomenc_superres.ivf`: 31 frames (30 shown plus one hidden ALTREF) of `testsrc2`
/// at 352x288, aomenc with `--superres-mode=1 --superres-denominator=9` (command in
/// `test_data/README.md`): every frame is coded 313 columns wide and upscaled to 352. It is the
/// one clip where the coded width differs from the sequence's and where every reference is scaled.
const SUPERRES_CLIP: &[u8] = include_bytes!("../../../../../test_data/av1_aomenc_superres.ivf");

/// The frame size the tile decode walks is the coded one (`FrameWidth`), not the sequence's
/// maximum, and the loop-restoration units are laid out on the upscaled one.
#[test]
fn the_superres_clip_is_coded_narrower_than_it_is_displayed() {
    let frames = per_frame(SUPERRES_CLIP, |f, _| {
        (
            f.superres,
            f.superres_denom,
            f.dimensions.width,
            f.upscaled_width,
            f.ref_scaled,
        )
    });
    assert_eq!(frames.len(), 31);
    for (i, (superres, denom, coded, upscaled, ref_scaled)) in frames.iter().enumerate() {
        assert!(superres, "frame {i}");
        assert_eq!((*denom, *coded, *upscaled), (9, 313, 352), "frame {i}");
        // An inter frame's references all hold the upscaled picture, so none match its width.
        if i > 0 {
            assert_eq!(ref_scaled[1..], [true; 7], "frame {i}");
        }
    }
}

/// Every frame decodes to the end with conformant padding (spec 8.2.4). Getting there needs the
/// coded size, the superres-aware unit grid of `read_lr` (spec 5.11.57), and `is_scaled` turning
/// off `motion_mode` for every reference (spec 5.11.27).
#[test]
fn the_superres_clip_decodes_verified_on_every_frame() {
    let outcomes = per_frame(SUPERRES_CLIP, |_, outcome| outcome);
    let unverified: Vec<usize> = (0..outcomes.len())
        .filter(|&i| !outcomes[i].is_verified())
        .collect();
    assert!(unverified.is_empty(), "unverified frames: {unverified:?}");
}

/// The same clip, checked against dav1d symbol by symbol rather than by its padding alone.
#[test]
fn the_global_motion_clip_decodes_symbol_for_symbol_like_dav1d() {
    const ORACLE: [(usize, u64); 30] = [
        (42_546, 0x29bc_2213_ab74_b07b),
        (9_889, 0x7586_16c5_563b_40d0),
        (8_951, 0x59ab_9ace_5680_d784),
        (8_553, 0x0798_6c0e_f081_8840),
        (8_940, 0x0eda_4fcb_02a4_46d2),
        (6_850, 0x7641_271c_415c_91fd),
        (9_707, 0x6e24_c22c_57b4_c55c),
        (8_287, 0x1d42_8647_c221_4359),
        (9_479, 0x3c39_0857_1788_d357),
        (9_524, 0x7865_6470_dc0c_bf71),
        (9_022, 0xd3e6_bb0a_916f_7e6f),
        (7_628, 0x4658_1c12_bac6_c4bb),
        (10_731, 0xa056_0792_6fdd_79f0),
        (8_311, 0xe040_4667_5971_6797),
        (9_066, 0xd85c_5701_cd17_30c9),
        (8_787, 0x799d_179a_64d7_3229),
        (10_076, 0x18f9_8486_e43f_7721),
        (8_547, 0x8620_b079_e605_58e3),
        (9_781, 0xf180_605f_5fa7_3c1e),
        (8_264, 0x7109_e630_0307_2a56),
        (10_944, 0x3816_e774_6981_c5d3),
        (8_963, 0x96be_1306_ce21_7d53),
        (8_388, 0x5538_e54e_ac79_c17c),
        (9_137, 0xe3bd_1ba3_4c82_458c),
        (10_239, 0x6cf6_ccd2_65f9_2f85),
        (8_848, 0x8715_c045_59c3_a5aa),
        (9_506, 0x48ec_dc7f_53c9_0b1a),
        (8_359, 0x7546_b016_05b3_3d19),
        (10_973, 0x9bd2_1b46_5b71_2c21),
        (9_665, 0xa6bd_01e5_e58d_8532),
    ];
    assert_clip_decodes_like_dav1d(GLOBAL_MOTION_CLIP, &ORACLE);
}

/// The same clip, checked against dav1d symbol by symbol rather than by its padding alone.
#[test]
fn the_superres_clip_decodes_symbol_for_symbol_like_dav1d() {
    const ORACLE: [(usize, u64); 31] = [
        (59_035, 0xf7f1_3475_0726_bd7b),
        (38_007, 0x48ff_92ef_5eed_f46d),
        (24_074, 0xeb3b_1ac5_a8a9_2886),
        (19_663, 0xfe7c_036c_2c7a_2b17),
        (16_765, 0x46bc_3bc9_6012_43a4),
        (15_202, 0x4c85_5d91_e9f5_9724),
        (14_603, 0x401a_fbff_e40b_87f6),
        (16_304, 0x1e3b_47dc_bd38_0944),
        (13_378, 0x8995_8fb1_4a91_96c2),
        (14_238, 0xaf2b_8d95_05cb_cf79),
        (18_001, 0x423d_1c59_eba7_948a),
        (13_957, 0x1311_8ca3_998d_c3ae),
        (15_300, 0x7771_6658_2c6b_f0fd),
        (17_586, 0xc4b8_284e_c7ec_a8bf),
        (15_194, 0xf47f_cf83_6cb8_38e2),
        (13_689, 0xcbce_6480_503a_e755),
        (19_346, 0xa58f_5909_5030_7483),
        (17_722, 0x4e5b_2e4a_5cc4_ab96),
        (14_424, 0xb38a_d1bf_7695_0c2b),
        (14_084, 0x143f_d2d7_d0f3_8be7),
        (18_281, 0xf619_3d0d_ce21_4d1a),
        (14_585, 0xc1b7_bf52_932e_e25a),
        (14_840, 0x9b9c_d0d5_4b3d_3532),
        (18_693, 0xc3c0_f5dd_981d_3046),
        (15_409, 0x82b9_5d4a_2fe5_4be3),
        (15_566, 0xd7d6_6760_4e75_dce2),
        (17_547, 0x87d8_1085_7074_22cf),
        (14_407, 0x17b1_7580_68da_44db),
        (14_703, 0xae20_5a51_f686_f4d4),
        (7_364, 0x6a93_4194_eb1d_0937),
        (15_840, 0x41f4_b652_2e48_9581),
    ];
    assert_clip_decodes_like_dav1d(SUPERRES_CLIP, &ORACLE);
}

/// `test_data/av1_aomenc_superres12.ivf`: the superres clip again with denominator 12, so every
/// frame is coded 235 columns wide. That is a width where the last superblock column is mostly
/// outside the frame, and the clip has inter blocks of 128x128 with a residual: a block wider or
/// taller than 64 is read one 64x64 chunk at a time, each chunk being its luma transforms, then
/// its U transform, then its V transform (spec 5.11.34). Reading all luma before any chroma
/// desynced the first frame that coded such a block (#327).

#[test]
fn the_superres_denominator_12_clip_decodes_symbol_for_symbol_like_dav1d() {
    const ORACLE: [(usize, u64); 31] = [
        (45_744, 0xa453_d818_41db_f664),
        (28_313, 0x4df9_6f62_7413_ea47),
        (19_380, 0xd343_0976_eb24_b972),
        (15_531, 0xeda1_2203_987c_5363),
        (14_781, 0x8dcf_bcab_e33a_860f),
        (14_464, 0x1b5b_eedd_e556_4880),
        (12_726, 0x9154_9e6e_c28e_f21a),
        (12_353, 0xc2d5_ce9b_1eeb_8b21),
        (11_763, 0xaf42_14fb_3660_43ac),
        (13_217, 0xafd1_c772_0560_6d1a),
        (14_462, 0x0578_55db_d65c_c112),
        (11_578, 0xee6b_baaa_fc05_3bae),
        (12_107, 0x27db_efda_b1b2_8e4a),
        (13_003, 0x5553_7d79_0bd8_eefa),
        (12_381, 0xb221_1e1e_3fc9_4ab2),
        (11_276, 0x8d13_63cc_2bae_1feb),
        (15_629, 0xdef0_246a_ccef_34c3),
        (14_419, 0x28a9_9650_2e40_185e),
        (11_828, 0xe7f4_887a_7214_9341),
        (11_853, 0x196c_a976_1370_fe54),
        (14_629, 0x0d77_ce6f_49c3_89e3),
        (12_074, 0x7c0f_d5dc_d4e3_6e7d),
        (12_667, 0xb3b8_9343_bb01_fb30),
        (13_987, 0x5667_3bc8_98ee_ecda),
        (13_045, 0x8561_3eec_9a53_9f00),
        (12_144, 0x2f02_7d0e_31c3_bbf4),
        (13_227, 0xc38e_608a_9577_a450),
        (10_931, 0x0402_3b10_f876_43ab),
        (11_179, 0xab78_c58a_0aa2_9924),
        (11_178, 0x7e4b_8eb4_2741_bfb8),
        (13_348, 0x25bf_223d_a278_9584),
    ];
    assert_clip_decodes_like_dav1d(
        include_bytes!("../../../../../test_data/av1_aomenc_superres12.ivf"),
        &ORACLE,
    );
}

/// `test_data/av1_aomenc_194x72.ivf`: 10 frames (and a hidden one) of `testsrc2` at 194x72. 194 is
/// not a multiple of 8, so `MiCols` (50) is one 4x4 column more than `ceil(194 / 4)` (49): the motion
/// field a frame saves for the next one takes the bottom-right 4x4 of each 8x8 cell, and in the
/// last cell that is column 49. Using 49 saved another block's vector there and the frames that
/// read it as a temporal candidate desynced (#327).

#[test]
fn the_194x72_clip_decodes_symbol_for_symbol_like_dav1d() {
    const ORACLE: [(usize, u64); 11] = [
        (13_859, 0x069f_27b7_c54f_8748),
        (6_490, 0x8fd7_d60b_63db_4e01),
        (3_709, 0xb828_4e25_6bdd_33d5),
        (2_301, 0xd197_8af8_4be5_b583),
        (2_232, 0x2619_29f7_b87e_b3f0),
        (1_909, 0x4557_7de3_a2a3_a2ff),
        (2_261, 0xc364_5073_5b24_29e2),
        (1_807, 0xb695_074c_2dc1_3046),
        (1_826, 0x9267_9fe0_fee6_8fa7),
        (71, 0x239a_1561_0a8e_111b),
        (2_641, 0xdaaa_c14b_5ada_5893),
    ];
    assert_clip_decodes_like_dav1d(
        include_bytes!("../../../../../test_data/av1_aomenc_194x72.ivf"),
        &ORACLE,
    );
}

/// `test_data/av1_aomenc_114x136_palette.ivf`: two frames of `testsrc2` at 114x136 with palette
/// blocks (screen-content tools on, most other tools off, command in `test_data/README.md`).
/// `MiCols` is 30, so a 32x32 block at column 24 reaches two 4x4 columns past the frame. The
/// coefficient contexts (`all_zero`, `dc_sign`) of those columns are not stored and not read
/// (spec 5.11.39, 8.3.2); the superblock-aligned arrays kept them, and the next block under it
/// read a stale value (#327).

#[test]
fn the_114x136_palette_clip_decodes_symbol_for_symbol_like_dav1d() {
    const ORACLE: [(usize, u64); 2] = [
        (15_356, 0x5314_2676_8fde_c64e),
        (3_819, 0x4d64_47a9_8cd3_da20),
    ];
    assert_clip_decodes_like_dav1d(
        include_bytes!("../../../../../test_data/av1_aomenc_114x136_palette.ivf"),
        &ORACLE,
    );
}

/// `test_data/av1_aomenc_superres_random.ivf`: superres with a denominator chosen per frame
/// (`--superres-mode=2`), so the coded width runs from 176 to 352 and almost every frame has
/// references of another size. A reference whose `MiCols`/`MiRows` differ from the current
/// frame's offers no temporal motion vectors (spec 7.9.2); projecting from it anyway filled the
/// candidate list with another frame's geometry and desynced the first such frame (#328).
#[test]
fn the_per_frame_superres_clip_decodes_symbol_for_symbol_like_dav1d() {
    const ORACLE: [(usize, u64); 31] = [
        (47_118, 0x0f9c_7327_e4d0_6ba5),
        (25_958, 0xe9e9_3391_3f88_7151),
        (16_124, 0x237b_68fd_c8fd_6c14),
        (22_002, 0x50ce_30c6_69e6_e9f3),
        (18_016, 0x4e28_9a26_f5db_c0ce),
        (10_422, 0xf0b8_925a_673a_3118),
        (18_287, 0x54cc_d552_79ad_8f5e),
        (10_723, 0x3b72_2af0_3b55_7329),
        (14_183, 0x2f48_a4b5_da6b_c84b),
        (6_882, 0xbb39_0964_385e_1ded),
        (19_553, 0xee69_7940_c4ff_62e7),
        (6_616, 0x2076_821f_bfe1_6b77),
        (10_212, 0xab4a_f199_2c35_710d),
        (19_396, 0x88b6_2059_c962_4cc3),
        (14_010, 0x146f_0aa7_2bc2_aed5),
        (9_832, 0x8e41_6b47_acda_7f87),
        (18_564, 0xedab_2a64_592c_7356),
        (14_096, 0x8aab_9340_df30_7acf),
        (13_018, 0xae14_97d8_ea3c_3911),
        (7_176, 0xbe49_d7e4_ddf7_a63a),
        (12_917, 0x3921_286d_8cb5_935f),
        (12_621, 0x1f4a_516a_cd66_9190),
        (9_040, 0x489e_dd60_91c1_e6f0),
        (8_759, 0x2720_cf6b_ae92_da64),
        (16_771, 0x7074_7a45_18e0_600e),
        (9_759, 0x3a6a_ab8d_cc87_8d90),
        (12_956, 0xdc2a_6733_481f_2292),
        (14_012, 0x390a_1d1b_79fd_13e4),
        (21_151, 0x81a1_288b_6fc0_5833),
        (8_213, 0x57a4_cba6_4f8b_bd1b),
        (11_258, 0x0679_3775_2010_3e50),
    ];
    assert_clip_decodes_like_dav1d(
        include_bytes!("../../../../../test_data/av1_aomenc_superres_random.ivf"),
        &ORACLE,
    );
}

/// One line per frame with film grain, in the form of the instrumented dav1d's output: every
/// parameter of `film_grain_params()` after `load_grain_params`. Frames that only show an
/// existing frame are left out, as dav1d reads no grain for them.
fn film_grain_lines(ivf: &[u8]) -> Vec<String> {
    let (_hdr, frames) = crate::ivf::parse_ivf_frames(ivf).unwrap();
    let seq_bytes = find_seq_header_bytes(&frames).expect("stream has a sequence header");
    let seq = crate::parse_sequence_header(
        &crate::obu::ObuIterator::new(&seq_bytes)
            .next_obu_with_offset()
            .unwrap()
            .unwrap()
            .obu
            .payload,
    )
    .unwrap();
    let points = |p: &[(u8, u8)]| {
        p.iter()
            .map(|(value, scaling)| format!("{value}:{scaling}"))
            .collect::<Vec<_>>()
            .join(",")
    };
    let coeffs = |c: &[i8]| {
        c.iter()
            .map(|v| v.to_string())
            .collect::<Vec<_>>()
            .join(",")
    };
    let mut ref_state = crate::frame_header_full::RefFrameState::new();
    let mut lines = Vec::new();
    for chunk in &frames {
        for payload in crate::frame_header_full::find_frame_header_payloads(&chunk.data) {
            let hdr =
                crate::frame_header_full::parse_frame_header_full(&payload, &seq, &mut ref_state)
                    .unwrap();
            let g = &hdr.film_grain;
            if hdr.show_existing_frame || !g.enabled {
                continue;
            }
            lines.push(format!(
                "seed={} ny={} y={} cfl={} nuv={},{} uv0={} uv1={} ss={} lag={} ary={} aruv0={} aruv1={} asft={} gss={} mult={},{} lm={},{} off={},{} ov={} clip={}",
                g.seed,
                g.y_points.len(),
                points(&g.y_points),
                u8::from(g.chroma_scaling_from_luma),
                g.cb_points.len(),
                g.cr_points.len(),
                points(&g.cb_points),
                points(&g.cr_points),
                g.scaling_shift,
                g.ar_coeff_lag,
                coeffs(&g.ar_coeffs_y),
                coeffs(&g.ar_coeffs_uv),
                coeffs(&g.ar_coeffs_cr),
                g.ar_coeff_shift,
                g.grain_scale_shift,
                g.uv_mult[0],
                g.uv_mult[1],
                g.uv_luma_mult[0],
                g.uv_luma_mult[1],
                g.uv_offset[0],
                g.uv_offset[1],
                u8::from(g.overlap),
                u8::from(g.clip_to_restricted_range),
            ));
        }
    }
    lines
}

/// Every frame's film grain parameters equal dav1d's: `digest` is the FNV-1a of the
/// [`film_grain_lines`] (each followed by a newline), from the instrumented dav1d's own print of
/// `hdr->film_grain.data`; `first` is the first frame's line in full.
fn assert_film_grain_like_dav1d(clip: &[u8], count: usize, digest: u64, first: &str) {
    let lines = film_grain_lines(clip);
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for line in &lines {
        for byte in format!(
            "{line}
"
        )
        .bytes()
        {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    assert_eq!(lines.len(), count, "frames with film grain");
    assert_eq!(lines[0], first);
    assert_eq!(hash, digest, "film grain parameters differ from dav1d's");
}

/// `test_data/av1_aomenc_filmgrain.ivf`: 10 frames with aomenc's film grain test vector 5 on the `testsrc2` source: 4:2:0 with scaling points for all three planes, 13 of 24+1 coefficients per chroma plane (lag 3), and `update_grain = 0` on 9 of the 10 frames, which load the parameters the key frame saved (spec `load_grain_params`) under their own seed.
#[test]
fn the_film_grain_clip_decodes_symbol_for_symbol_like_dav1d() {
    const ORACLE: [(usize, u64); 11] = [
        (43_536, 0x3162_a7ca_c57a_3019),
        (19_378, 0x4d3d_183e_15b9_094d),
        (13_625, 0xbaf5_fb2f_110d_2544),
        (12_535, 0x3b8a_e4bd_517c_f800),
        (10_285, 0x7a4e_f818_b1cb_bf88),
        (10_261, 0xc6ba_e1fa_e8af_387d),
        (11_946, 0x40ff_7bbf_3671_c2a7),
        (11_995, 0x12cb_630b_48bc_348e),
        (10_965, 0xa7ee_06f1_3b4a_ee57),
        (299, 0x10b7_0655_1bdf_dcfb),
        (12_527, 0x49d7_f2f3_a178_9e02),
    ];
    assert_clip_decodes_like_dav1d(
        include_bytes!("../../../../../test_data/av1_aomenc_filmgrain.ivf"),
        &ORACLE,
    );
}

#[test]
fn the_film_grain_clip_has_the_film_grain_parameters_dav1d_reads() {
    assert_film_grain_like_dav1d(
        include_bytes!("../../../../../test_data/av1_aomenc_filmgrain.ivf"),
        10,
        0xf8e1_af8a_3aaa_ba56,
        concat!(
            "seed=1063 ",
            "ny=2 ",
            "y=0:64,255:64 ",
            "cfl=0 ",
            "nuv=9,9 ",
            "uv0=0:96,32:90,64:83,96:76,128:68,159:59,191:48,223:34,255:0 ",
            "uv1=0:0,32:34,64:48,96:59,128:68,159:76,191:83,223:90,255:96 ",
            "ss=11 ",
            "lag=3 ",
            "ary=4,1,3,0,1,-3,8,-3,7,-23,1,-25,0,-10,6,-17,-4,53,36,5,-5,-17,8,66 ",
            "aruv0=-2,2,-5,7,-6,4,-2,-1,1,-2,0,-2,2,-3,-5,13,-13,6,-14,8,-1,18,-36,58,0 ",
            "aruv1=-2,-1,-3,14,-4,-1,-3,0,-1,7,-31,7,2,0,1,0,-7,50,-8,-2,2,2,2,-4,0 ",
            "asft=7 ",
            "gss=0 ",
            "mult=0,0 ",
            "lm=64,64 ",
            "off=0,0 ",
            "ov=1 ",
            "clip=1",
        ),
    );
}

/// `test_data/av1_aomenc_filmgrain_cfl.ivf`: 10 frames with test vector 15: `chroma_scaling_from_luma`, so no chroma points but both chroma coefficient lists (lag 2), and a single luma point.
#[test]
fn the_chroma_scaling_from_luma_film_grain_clip_decodes_symbol_for_symbol_like_dav1d() {
    const ORACLE: [(usize, u64); 11] = [
        (43_536, 0x3162_a7ca_c57a_3019),
        (19_378, 0x4d3d_183e_15b9_094d),
        (13_625, 0xbaf5_fb2f_110d_2544),
        (12_535, 0x3b8a_e4bd_517c_f800),
        (10_285, 0x7a4e_f818_b1cb_bf88),
        (10_261, 0xc6ba_e1fa_e8af_387d),
        (11_946, 0x40ff_7bbf_3671_c2a7),
        (11_995, 0x12cb_630b_48bc_348e),
        (10_965, 0xa7ee_06f1_3b4a_ee57),
        (299, 0x10b7_0655_1bdf_dcfb),
        (12_527, 0x49d7_f2f3_a178_9e02),
    ];
    assert_clip_decodes_like_dav1d(
        include_bytes!("../../../../../test_data/av1_aomenc_filmgrain_cfl.ivf"),
        &ORACLE,
    );
}

#[test]
fn the_chroma_scaling_from_luma_film_grain_clip_has_the_film_grain_parameters_dav1d_reads() {
    assert_film_grain_like_dav1d(
        include_bytes!("../../../../../test_data/av1_aomenc_filmgrain_cfl.ivf"),
        10,
        0xcf63_d9e2_8300_5310,
        concat!(
            "seed=45231 ",
            "ny=1 ",
            "y=0:96 ",
            "cfl=1 ",
            "nuv=0,0 ",
            "uv0= ",
            "uv1= ",
            "ss=11 ",
            "lag=2 ",
            "ary=5,-15,-10,-19,0,-12,6,51,30,-5,-12,56 ",
            "aruv0=2,2,-24,-5,1,1,-18,37,-2,0,-15,39,-70 ",
            "aruv1=2,3,-24,-5,-1,0,-18,38,-2,0,-15,39,-55 ",
            "asft=7 ",
            "gss=0 ",
            "mult=0,0 ",
            "lm=0,0 ",
            "off=0,0 ",
            "ov=1 ",
            "clip=0",
        ),
    );
}

/// `test_data/av1_aomenc_filmgrain_luma.ivf`: 10 frames with test vector 6: 14 luma points (the most there can be) and no chroma points, coefficients or offsets.
#[test]
fn the_luma_only_film_grain_clip_decodes_symbol_for_symbol_like_dav1d() {
    const ORACLE: [(usize, u64); 11] = [
        (43_536, 0x3162_a7ca_c57a_3019),
        (19_378, 0x4d3d_183e_15b9_094d),
        (13_625, 0xbaf5_fb2f_110d_2544),
        (12_535, 0x3b8a_e4bd_517c_f800),
        (10_285, 0x7a4e_f818_b1cb_bf88),
        (10_261, 0xc6ba_e1fa_e8af_387d),
        (11_946, 0x40ff_7bbf_3671_c2a7),
        (11_995, 0x12cb_630b_48bc_348e),
        (10_965, 0xa7ee_06f1_3b4a_ee57),
        (299, 0x10b7_0655_1bdf_dcfb),
        (12_527, 0x49d7_f2f3_a178_9e02),
    ];
    assert_clip_decodes_like_dav1d(
        include_bytes!("../../../../../test_data/av1_aomenc_filmgrain_luma.ivf"),
        &ORACLE,
    );
}

#[test]
fn the_luma_only_film_grain_clip_has_the_film_grain_parameters_dav1d_reads() {
    assert_film_grain_like_dav1d(
        include_bytes!("../../../../../test_data/av1_aomenc_filmgrain_luma.ivf"),
        10,
        0xdc57_545f_a4c7_a483,
        concat!(
            "seed=2754 ",
            "ny=14 ",
            "y=0:96,20:92,39:88,59:84,78:80,98:75,118:70,137:65,157:60,177:53,196:46,216:38,235:27,255:0 ",
            "cfl=0 ",
            "nuv=0,0 ",
            "uv0= ",
            "uv1= ",
            "ss=11 ",
            "lag=3 ",
            "ary=4,1,3,0,1,-3,8,-3,7,-23,1,-25,0,-10,6,-17,-4,53,36,5,-5,-17,8,66 ",
            "aruv0= ",
            "aruv1= ",
            "asft=7 ",
            "gss=0 ",
            "mult=0,0 ",
            "lm=0,0 ",
            "off=0,0 ",
            "ov=1 ",
            "clip=1",
        ),
    );
}

/// The coding blocks of every frame of `ivf` in decode order (one entry per Frame OBU), each as
/// `(x, y, width, height)` in luma samples, through the same stateful decode as
/// [`decode_traces`].
fn decode_leaves(ivf: &[u8]) -> Vec<Vec<(u32, u32, u32, u32)>> {
    let (_hdr, frames) = crate::ivf::parse_ivf_frames(ivf).unwrap();
    let seq_bytes = find_seq_header_bytes(&frames).expect("stream has a sequence header");
    let seq = crate::parse_sequence_header(
        &crate::obu::ObuIterator::new(&seq_bytes)
            .next_obu_with_offset()
            .unwrap()
            .unwrap()
            .obu
            .payload,
    )
    .unwrap();
    let mut state = crate::overlay_extraction::StreamDecodeState::new();
    let mut leaves = Vec::new();
    for chunk in &frames {
        let units = crate::overlay_extraction::stream_state::frame_units(
            &chunk.data,
            seq.reduced_still_picture_header,
        );
        for unit in &units {
            let obu_data = [seq_bytes.as_slice(), unit.as_slice()].concat();
            let parsed = state.decode_next(&obu_data, &seq).unwrap();
            let decoded = parsed.decoded.as_ref().expect("the frame has tile data");
            leaves.push(
                decoded
                    .units
                    .iter()
                    .map(|cu| (cu.x, cu.y, cu.width, cu.height))
                    .collect(),
            );
        }
    }
    leaves
}

/// `test_data/av1_aomenc_33x17_422.ivf` and `_444.ivf` (#864): the block tree of every frame is
/// dav1d's. The oracle is the count and FNV-1a 64 of the `"{x} {y} {w} {h}\n"` lines of the
/// blocks dav1d 1.5.5 decodes (`decode_b`, `--threads 1`), in decode order; the three layouts of
/// the 33x17 clip happen to code the same tree. The parser read no chroma coefficients for a
/// 4:2:2 or 4:4:4 block, so after the first coded block every later symbol was read from the
/// wrong place: the key frame's second 16x16 came out unsplit (4:2:2) or split into 16x4s
/// (4:4:4) where dav1d has four 8x8s.
#[test]
fn the_422_and_444_33x17_clips_have_dav1d_s_block_tree() {
    const ORACLE: [(usize, u64); 3] = [
        (13, 0x3d32_39f4_375f_fb0e),
        (4, 0xa384_e91c_afb3_ed2d),
        (1, 0xc9e5_e0ce_6406_eade),
    ];
    let clips: [(&str, &[u8]); 3] = [
        (
            "420",
            include_bytes!("../../../../../test_data/av1_aomenc_33x17_420.ivf"),
        ),
        (
            "422",
            include_bytes!("../../../../../test_data/av1_aomenc_33x17_422.ivf"),
        ),
        (
            "444",
            include_bytes!("../../../../../test_data/av1_aomenc_33x17_444.ivf"),
        ),
    ];
    for (name, clip) in clips {
        let leaves = decode_leaves(clip);
        assert_eq!(leaves.len(), ORACLE.len(), "{name}: frames");
        for (frame, (blocks, &(count, digest))) in leaves.iter().zip(&ORACLE).enumerate() {
            let mut hash = 0xcbf2_9ce4_8422_2325u64;
            for (x, y, w, h) in blocks {
                for byte in format!("{x} {y} {w} {h}\n").bytes() {
                    hash ^= u64::from(byte);
                    hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
                }
            }
            assert_eq!(blocks.len(), count, "{name} frame {frame}: blocks");
            assert_eq!(hash, digest, "{name} frame {frame}: block tree");
        }
    }
}

/// The 33x17 clips in 4:2:2 and 4:4:4 (#864) decode symbol for symbol like dav1d. A 4:2:2 8x8
/// block has a 4x8 chroma block and transform, a 4:4:4 one an 8x8: the U and V coefficients come
/// right after the luma ones, and were not read at all.
#[test]
fn the_422_and_444_33x17_clips_decode_symbol_for_symbol_like_dav1d() {
    assert_clip_decodes_like_dav1d(
        include_bytes!("../../../../../test_data/av1_aomenc_33x17_422.ivf"),
        &[
            (4_434, 0xedd0_966f_341f_c10d),
            (42, 0xa270_205f_2564_5fc7),
            (8, 0x4624_3bd0_45fb_e297),
        ],
    );
    assert_clip_decodes_like_dav1d(
        include_bytes!("../../../../../test_data/av1_aomenc_33x17_444.ivf"),
        &[
            (5_324, 0xc15c_dc89_8d9e_60ed),
            (42, 0xa270_205f_2564_5fc7),
            (8, 0x4624_3bd0_45fb_e297),
        ],
    );
}

/// `test_data/av1_aomenc_72x40_{422,444}_palette.ivf` (#864): one screen-content key frame each,
/// with luma and (4:2:2) chroma palettes and CfL. The chroma palette index map of a 4:2:2 block is
/// half the block's width and its full height; of a 4:4:4 block, the block's size.
#[test]
fn the_422_and_444_palette_clips_decode_symbol_for_symbol_like_dav1d() {
    assert_clip_decodes_like_dav1d(
        include_bytes!("../../../../../test_data/av1_aomenc_72x40_422_palette.ivf"),
        &[(4_961, 0x4d46_ee1f_6f00_f810)],
    );
    assert_clip_decodes_like_dav1d(
        include_bytes!("../../../../../test_data/av1_aomenc_72x40_444_palette.ivf"),
        &[(5_313, 0x50c5_ac02_045d_28de)],
    );
}

/// `test_data/av1_aomenc_98x50_{422,444}.ivf` (#864): 8 frames each, inter frames included, so
/// chroma transforms that take the co-located luma type (found at `x << ss_x`, `y << ss_y`) and
/// skipped blocks that clear the chroma contexts over their `(w4 + ss_x) >> ss_x` footprint. 98 is
/// not a multiple of 8, so the 4:4:4 chroma contexts are clipped to `MiCols`, not `MiCols / 2`.
#[test]
fn the_422_and_444_inter_clips_decode_symbol_for_symbol_like_dav1d() {
    assert_clip_decodes_like_dav1d(
        include_bytes!("../../../../../test_data/av1_aomenc_98x50_422.ivf"),
        &[
            (8_420, 0xa5cb_5c8d_1916_7240),
            (1_245, 0x43df_748d_8dbc_f45f),
            (880, 0x9341_3c14_e6dc_c44c),
            (530, 0x98b2_455a_382c_7a6f),
            (447, 0xee3f_1191_5053_e71a),
            (481, 0xb9b9_5899_f320_e88f),
            (494, 0x9496_978b_7963_1e33),
            (622, 0x6d04_707c_cdeb_2fda),
        ],
    );
    assert_clip_decodes_like_dav1d(
        include_bytes!("../../../../../test_data/av1_aomenc_98x50_444.ivf"),
        &[
            (8_100, 0xffef_b024_2222_6d61),
            (1_291, 0xa9f6_5a6a_e007_93ec),
            (707, 0xd641_58fb_ed72_1cee),
            (532, 0x1fd9_9732_c319_3f4c),
            (364, 0x9a2f_e41c_d60e_a448),
            (507, 0xb9b4_9bf3_1118_5612),
            (428, 0xbadc_2248_0fd8_3399),
            (445, 0xdd89_bb2d_3391_5aef),
        ],
    );
}

/// `test_data/av1_aomenc_128x128_{422,444}_sb128.ivf` (#864): 128x128 superblocks with 128x128
/// and 128x64 coded blocks, read one 64x64 chunk at a time. A chunk covers `64 >> ss` chroma
/// samples per axis: two 32x32 chroma transforms across and down in 4:4:4, one across and two
/// down in 4:2:2.
#[test]
fn the_422_and_444_128x128_superblock_clips_decode_symbol_for_symbol_like_dav1d() {
    assert_clip_decodes_like_dav1d(
        include_bytes!("../../../../../test_data/av1_aomenc_128x128_422_sb128.ivf"),
        &[
            (8_749, 0xcd06_91dd_9428_6c67),
            (9, 0x4242_d315_1254_e457),
            (8, 0xad5d_b1e1_6844_79c5),
        ],
    );
    assert_clip_decodes_like_dav1d(
        include_bytes!("../../../../../test_data/av1_aomenc_128x128_444_sb128.ivf"),
        &[
            (9_601, 0x35f7_6d09_e796_19e5),
            (9, 0x4242_d315_1254_e457),
            (8, 0xad5d_b1e1_6844_79c5),
        ],
    );
}

/// `test_data/av1_aomenc_24x24_{422,444}_lossless.ivf` (#864): lossless, so every chroma block is
/// cut into 4x4 transforms (4:2:2: a 4x8 chroma block is two; 4:4:4: as many as luma).
#[test]
fn the_422_and_444_lossless_clips_decode_symbol_for_symbol_like_dav1d() {
    assert_clip_decodes_like_dav1d(
        include_bytes!("../../../../../test_data/av1_aomenc_24x24_422_lossless.ivf"),
        &[(6_033, 0x211e_36f7_9289_2258), (9, 0x744c_d559_8891_07a9)],
    );
    assert_clip_decodes_like_dav1d(
        include_bytes!("../../../../../test_data/av1_aomenc_24x24_444_lossless.ivf"),
        &[(8_289, 0xafce_7bbf_243c_5464), (9, 0x744c_d559_8891_07a9)],
    );
}

/// `test_data/av1_aomenc_72x40_420_palette.ivf` (#866): a screen-content key frame and one inter
/// frame coded with `force_integer_mv = 1` and `allow_warped_motion = 1`. The 32x64 block at
/// (64, 0), which reaches past the frame's right and bottom edges, has its left neighbour on the
/// same reference, so warping would be possible but for the integer motion vectors: spec 5.11.27
/// reads `use_obmc` (a boolean), and reading the three-way `motion_mode` desynced symbol 19 of
/// frame 1.
#[test]
fn the_72x40_420_palette_clip_decodes_symbol_for_symbol_like_dav1d() {
    assert_clip_decodes_like_dav1d(
        include_bytes!("../../../../../test_data/av1_aomenc_72x40_420_palette.ivf"),
        &[(4_287, 0x848b_4596_a40b_baa5), (19, 0x42a6_336f_1b53_d12b)],
    );
}

/// `test_data/av1_aomenc_76x44_screen.ivf` (#866): 10 screen-content frames, some with
/// `force_integer_mv`; frame 9 reaches the same `use_obmc` read as the 72x40 clip, for a block
/// inside the frame: the frame edge plays no part.
#[test]
fn the_76x44_screen_clip_decodes_symbol_for_symbol_like_dav1d() {
    assert_clip_decodes_like_dav1d(
        include_bytes!("../../../../../test_data/av1_aomenc_76x44_screen.ivf"),
        &[
            (5_404, 0xdeea_08a1_8e60_5f1b),
            (480, 0x7b6b_6378_e131_e9a4),
            (331, 0x0e91_2d2e_cedb_73d3),
            (41, 0xfe2a_8ee4_5598_c27f),
            (10, 0xbc22_1c40_59ea_7f2b),
            (170, 0x8637_98aa_6d6d_c189),
            (41, 0x2188_dce5_8757_1282),
            (10, 0xaadc_cb16_3e4a_55cb),
            (10, 0x7b44_242b_3b79_3f30),
            (41, 0x421f_9e2d_e868_98c2),
        ],
    );
}

/// `test_data/av1_aomenc_136x72_obmc_warp.ivf` (#866): 136x72 (neither a multiple of 64), OBMC
/// and warped motion on, `--cpu-used=1`: dav1d reads `motion_mode` 189 times (84 translation, 93
/// OBMC, 12 warped), 14 of them (10, 2, 2) for blocks cut by the right or bottom edge.
#[test]
fn the_136x72_obmc_and_warp_clip_decodes_symbol_for_symbol_like_dav1d() {
    assert_clip_decodes_like_dav1d(
        include_bytes!("../../../../../test_data/av1_aomenc_136x72_obmc_warp.ivf"),
        &[
            (9_887, 0xb180_1e46_3034_e080),
            (2_845, 0xce71_bc4b_863c_2681),
            (1_446, 0x5d0c_ad70_0b56_4d9a),
            (870, 0x713b_c40e_4c8e_27b8),
            (652, 0x1635_a62c_3d95_7b4d),
            (728, 0x7727_618c_ac7f_2f8f),
            (721, 0xf220_3e44_1952_7618),
            (604, 0xa631_bdc8_a917_c651),
            (54, 0x34d1_7f8c_cd2a_e9df),
        ],
    );
}

/// `test_data/av1_aomenc_lossless_tiled.ivf` and `av1_aomenc_skipmode_palette.ivf` (#866): their
/// inter frames set `force_integer_mv` (screen content), and frames 1-2 and 1-3, 5-7 read
/// `motion_mode` where dav1d reads `use_obmc`.
#[test]
fn the_lossless_tiled_and_skip_mode_palette_clips_decode_symbol_for_symbol_like_dav1d() {
    assert_clip_decodes_like_dav1d(
        include_bytes!("../../../../../test_data/av1_aomenc_lossless_tiled.ivf"),
        &[
            (4_126, 0xca96_255a_9c6a_3de4),
            (39, 0x906b_24d6_3a8f_bf00),
            (39, 0x906b_24d6_3a8f_bf00),
        ],
    );
    assert_clip_decodes_like_dav1d(
        include_bytes!("../../../../../test_data/av1_aomenc_skipmode_palette.ivf"),
        &[
            (2_713, 0x9d12_07b0_cdbc_e12c),
            (39, 0x906b_24d6_3a8f_bf00),
            (39, 0xbeb8_6a28_0af6_7561),
            (39, 0xe749_519c_5909_72d4),
            (8, 0x9cb0_d6e8_5800_4725),
            (39, 0x515a_f397_7c21_9905),
            (39, 0x6cc1_820b_4695_be52),
            (39, 0xea57_66bf_5813_f02d),
        ],
    );
}

/// `test_data/av1_aomenc_lossless_segq_all_zero.ivf` and `av1_aomenc_lossless_segq_lossy_segment.ivf`
/// (#988): an aomenc `--lossless=1` clip whose inter frames 4-6 were given segmentation with
/// `SEG_LVL_ALT_Q` data (`scripts/patch_av1_segment_lossless.py`). In the first, base_q_idx 1, 255
/// and 40 with every segment brought to qindex 0: still `CodedLossless`, so no loop filter, CDEF,
/// loop restoration or transform mode is coded, and every block is lossless although base_q_idx
/// is not 0. In the second, base_q_idx 0 with segments above qindex 0 that no block uses: not
/// `CodedLossless`, so those sections are coded, while every block (segment 0) is still lossless.
/// Both decode in dav1d to the original clip's pixels and symbols, which these digests are (an
/// instrumented dav1d 1.5.5 prints the same for all three clips).
#[test]
fn segment_lossless_clips_decode_symbol_for_symbol_like_dav1d() {
    const ORACLE: [(usize, u64); 9] = [
        (11_956, 0xb3cb_060d_330b_7b57),
        (9_372, 0x8b59_f3d4_3210_85c6),
        (6_303, 0xd0ba_a222_e50b_70cf),
        (6_954, 0x0c2d_99ea_782f_34a4),
        (5_104, 0x6156_50ea_9d30_350b),
        (4_894, 0x43dc_1eb1_3fcb_e593),
        (7_090, 0xc60b_08c6_3d94_549d),
        (6_517, 0x3050_bc2f_f69d_e8d7),
        (8, 0x3392_7a74_647d_0a4a),
    ];
    assert_clip_decodes_like_dav1d(
        include_bytes!("../../../../../test_data/av1_aomenc_lossless_segq_all_zero.ivf"),
        &ORACLE,
    );
    assert_clip_decodes_like_dav1d(
        include_bytes!("../../../../../test_data/av1_aomenc_lossless_segq_lossy_segment.ivf"),
        &ORACLE,
    );
}

/// `test_data/av1_aomenc_lossless_segq_mixed.ivf` (#988): the key frame of an aomenc lossless
/// `--aq-mode=1` clip (blocks in several segments, every ALT_Q 0) with segments 1 and 3 given ALT_Q
/// 4 and 60 by `scripts/patch_av1_segment_lossless.py`. Blocks of those segments are no longer
/// lossless while the rest are, and the frame is not `CodedLossless`. The encoder did not write
/// the tile for that, so this is a syntax oracle only: dav1d 1.5.5 reads 21,669 symbols before it
/// rejects the frame; the parser reads the same first 19,331 and runs out of data in the 4th
/// superblock. Taking the frame's `CodedLossless` for every block diverges at symbol 167, and
/// taking segment 0's entry for every block at symbol 2,632.
#[test]
fn a_frame_mixing_lossless_and_lossy_segments_reads_like_dav1d_until_its_data_runs_out() {
    let (outcome, trace) = decode_outcomes_and_traces(
        include_bytes!("../../../../../test_data/av1_aomenc_lossless_segq_mixed.ivf"),
        1,
    )
    .remove(0);
    assert_eq!(
        (outcome.superblocks_decoded, outcome.superblocks_total),
        (3, 4)
    );
    assert!(
        trace_matches(&trace, &(19_331, 0xba90_1deb_ffc4_f76f)),
        "{} symbols",
        trace.len()
    );
}

/// Monochrome clips (#886) decode symbol for symbol like dav1d. `cdef_params()` codes the chroma
/// strengths only when there are chroma planes; reading them anyway put every header 6 bits per
/// strength past its end, so the tile data started in the wrong place (every frame of the 33x17
/// clip, every frame after the first of the loop-restoration one). Between them the clips have
/// a hidden frame, `delta_lf_present`, `cdef_bits = 1` and `SgrProj` loop restoration.
#[test]
fn monochrome_clips_decode_symbol_for_symbol_like_dav1d() {
    assert_clip_decodes_like_dav1d(
        include_bytes!("../../../../../test_data/av1_aomenc_33x17_mono.ivf"),
        &[
            (2_592, 0xd372_4f4b_f42c_77fe),
            (42, 0xa270_205f_2564_5fc7),
            (8, 0x4624_3bd0_45fb_e297),
        ],
    );
    assert_clip_decodes_like_dav1d(
        include_bytes!("../../../../../test_data/av1_aomenc_256x144_mono.ivf"),
        &[
            (14_280, 0x525f_1024_821b_ee4b),
            (4_717, 0x20f7_3002_62a7_65df),
            (3_843, 0xc6fd_869c_2136_a9f6),
            (3_497, 0x7974_fefe_311f_d453),
            (35, 0xbd50_ea0b_4217_1865),
        ],
    );
    assert_clip_decodes_like_dav1d(
        include_bytes!("../../../../../test_data/av1_aomenc_352x288_mono_lr.ivf"),
        &[
            (32_437, 0x94db_9488_b3dd_e471),
            (7_122, 0x7046_2e97_c77d_b097),
            (4_593, 0xe64d_d9c4_7c4a_c1d9),
        ],
    );
}

/// The other coding-tool clips of `tests/tool_fixtures.rs` (#871): every frame of each, hidden ones
/// included, decodes symbol for symbol like dav1d. That test only knows `Provenance::Verified`,
/// which a desynchronised decode of a small tile can still reach; this pins the frames it lists
/// to the reference decoder.
#[test]
fn the_tool_fixture_clips_decode_symbol_for_symbol_like_dav1d() {
    assert_clip_decodes_like_dav1d(
        include_bytes!("../../../../../test_data/av1_aomenc_segmentation_palette.ivf"),
        &[
            (19_230, 0xd9cf_ad6a_ee71_b2c6),
            (9_110, 0xd4ce_2f98_857c_fc3a),
            (4_505, 0x7eb0_3763_60c1_50b1),
            (3_593, 0x0c89_05d5_cf0d_8743),
            (3_630, 0xd1bc_e163_5f0b_f9f9),
            (3_839, 0xccf0_4e6e_0ca0_da63),
            (3_359, 0x12b5_6297_590d_30e1),
            (3_548, 0xaf02_00af_a435_e52c),
        ],
    );
    assert_clip_decodes_like_dav1d(
        include_bytes!("../../../../../test_data/av1_svtav1_intrabc_allowed.ivf"),
        &[
            (2_157, 0x40f1_af4b_f92e_fbb6),
            (47, 0x28b1_507f_4ee6_fdb1),
            (51, 0x4723_225f_7d64_5e74),
        ],
    );
    assert_clip_decodes_like_dav1d(
        include_bytes!("../../../../../test_data/av1_aomenc_intrabc_glyphs.ivf"),
        &[
            (23_917, 0x8866_116a_683d_98b0),
            (23_917, 0x8866_116a_683d_98b0),
        ],
    );
    assert_clip_decodes_like_dav1d(
        include_bytes!("../../../../../test_data/av1_aomenc_lossless_testsrc2.ivf"),
        &[
            (22_144, 0xdaa4_f77c_ec0e_089a),
            (38_207, 0xe9f7_23dd_6149_8d97),
            (33_996, 0x5757_2c05_55c1_17b6),
        ],
    );
    assert_clip_decodes_like_dav1d(
        include_bytes!("../../../../../test_data/av1_aomenc_decoder_model.ivf"),
        &[
            (17_200, 0x0b87_147c_7e13_be7a),
            (3_959, 0x6e6e_1bee_3bb9_ed82),
            (3_173, 0x1e6b_99e3_0a29_897f),
        ],
    );
    assert_clip_decodes_like_dav1d(
        include_bytes!("../../../../../test_data/av1_aomenc_delta_lf.ivf"),
        &[
            (16_683, 0xb9f0_b3d1_1590_f964),
            (9_349, 0x3ac5_8ac5_f442_6005),
            (4_853, 0x7d15_1c5a_9f17_86ef),
            (4_105, 0xd793_1566_1f45_4385),
            (4_142, 0x39ba_c4ce_45df_dd57),
            (53, 0xee38_1f86_3672_aa08),
            (6_014, 0xf868_c9fd_a8a4_e928),
        ],
    );
}

/// Whether `trace` is `oracle`'s symbol count and FNV-1a digest of `"{rng} {cnt} {dif}\n"` lines.
fn trace_matches(trace: &[(u32, i32, usize)], &(symbols, digest): &(usize, u64)) -> bool {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for (rng, cnt, dif) in trace {
        for byte in format!("{rng} {cnt} {dif}\n").bytes() {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    trace.len() == symbols && hash == digest
}

/// `Provenance::Verified` (every superblock decoded, every tile's padding where spec 8.2.4 puts
/// it) cannot tell the #866 desync apart from the right decode (#871). With the bug put back,
/// these inter frames read the 3-symbol `motion_mode` where dav1d reads the `use_obmc` boolean.
/// Both decode to SIMPLE with the same renormalisation shift, so on these 2-3 byte tiles the same
/// bits are consumed and the tile still ends where it must: every frame stays `Verified` while its
/// decoder state no longer matches dav1d's. Only the symbol-for-symbol comparison catches it.
#[test]
fn verified_does_not_see_the_866_desync() {
    use crate::tile::coding_unit::motion_mode::REINTRODUCE_866;
    // (clip, dav1d oracle per frame, frames the bug desynchronises)
    let clips: [(&[u8], &[FrameOracle], &[usize]); 2] = [
        (
            include_bytes!("../../../../../test_data/av1_aomenc_skipmode_palette.ivf"),
            &[
                (2_713, 0x9d12_07b0_cdbc_e12c),
                (39, 0x906b_24d6_3a8f_bf00),
                (39, 0xbeb8_6a28_0af6_7561),
                (39, 0xe749_519c_5909_72d4),
                (8, 0x9cb0_d6e8_5800_4725),
                (39, 0x515a_f397_7c21_9905),
                (39, 0x6cc1_820b_4695_be52),
                (39, 0xea57_66bf_5813_f02d),
            ],
            &[1, 2, 3, 5, 6, 7],
        ),
        (
            include_bytes!("../../../../../test_data/av1_aomenc_lossless_tiled.ivf"),
            &[
                (4_126, 0xca96_255a_9c6a_3de4),
                (39, 0x906b_24d6_3a8f_bf00),
                (39, 0x906b_24d6_3a8f_bf00),
            ],
            &[1, 2],
        ),
    ];
    REINTRODUCE_866.with(|on| on.set(true));
    let decoded: Vec<_> = clips
        .iter()
        .map(|(clip, oracle, _)| decode_outcomes_and_traces(clip, oracle.len()))
        .collect();
    REINTRODUCE_866.with(|on| on.set(false));
    for ((_, oracle, desynced), frames) in clips.iter().zip(&decoded) {
        assert_eq!(frames.len(), oracle.len());
        for (i, ((outcome, trace), expected)) in frames.iter().zip(oracle.iter()).enumerate() {
            assert!(outcome.is_verified(), "frame {i}: {outcome:?}");
            assert_eq!(
                !trace_matches(trace, expected),
                desynced.contains(&i),
                "frame {i}: diverges from dav1d exactly on the frames #866 affects"
            );
        }
    }
}
