//! x265 clips from `test_data/` against values FFmpeg reads from the same bytes.
//!
//! The expected constants come from FFmpeg 9.1: `ffmpeg -i <clip> -c copy -bsf:v trace_headers
//! -f null -` for syntax elements, and `ffmpeg -threads 1 -loglevel debug -i <clip> -f null -`
//! ("Decoded frame with POC") for picture order counts. FFmpeg is not needed to run the tests.
//! Clip commands and SHA-256: `test_data/README.md`.

use bitvue_hevc::{
    extract_annex_b_frames, parse_hevc, BitstreamRestriction, HevcStream, ShortTermRefPicSet,
    SliceType, Sps, SpsRangeExtension, SpsSccExtension,
};

fn clip(name: &str) -> Vec<u8> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test_data");
    std::fs::read(root.join(name)).unwrap_or_else(|e| panic!("{name}: {e}"))
}

fn stream(name: &str) -> HevcStream {
    parse_hevc(&clip(name)).unwrap_or_else(|e| panic!("{name}: {e}"))
}

fn only_sps(s: &HevcStream) -> &Sps {
    assert_eq!(s.sps_map.len(), 1);
    s.sps_map.values().next().unwrap()
}

/// SPS fields after scaling_list_data() / st_ref_pic_set(): (amp, sao, pcm,
/// num_short_term_ref_pic_sets, long_term_ref_pics_present, temporal_mvp, strong_intra_smoothing,
/// vui_parameters_present, vui num_units_in_tick, vui time_scale).
type SpsTail = (bool, bool, bool, u8, bool, bool, bool, bool, u32, u32);

fn sps_tail(sps: &Sps) -> SpsTail {
    let vui = sps.vui_parameters.as_ref();
    (
        sps.amp_enabled_flag,
        sps.sample_adaptive_offset_enabled_flag,
        sps.pcm_enabled_flag,
        sps.num_short_term_ref_pic_sets,
        sps.long_term_ref_pics_present_flag,
        sps.sps_temporal_mvp_enabled_flag,
        sps.strong_intra_smoothing_enabled_flag,
        sps.vui_parameters_present_flag,
        vui.and_then(|v| v.num_units_in_tick).unwrap_or(0),
        vui.and_then(|v| v.time_scale).unwrap_or(0),
    )
}

// ---------------------------------------------------------------------------
// #851: scaling_list_data() and st_ref_pic_set() in the SPS
// ---------------------------------------------------------------------------

/// `--scaling-list` with a custom list file: sps_scaling_list_data_present_flag = 1. The fields
/// after the lists used to be read from inside them.
#[test]
fn scaling_list_clip_sps_fields_after_the_lists_match_ffmpeg() {
    let s = stream("hevc_x265_scaling_list_64x64.hevc");
    let sps = only_sps(&s);
    assert!(sps.scaling_list_enabled_flag);
    assert_eq!(
        sps_tail(sps),
        (false, false, false, 0, false, true, true, true, 1000, 30000)
    );
    assert_eq!(s.frame_rate(), Some(30.0));
    assert_eq!(s.slices.len(), 3);
}

/// ScalingList values, rebuilt from FFmpeg's scaling_list_delta_coeff /
/// scaling_list_dc_coef_minus8 trace (coding order).
#[test]
fn scaling_list_clip_lists_match_ffmpeg() {
    let s = stream("hevc_x265_scaling_list_64x64.hevc");
    let data = only_sps(&s).scaling_list_data.as_ref().expect("lists");
    assert_eq!(
        data.lists[0][0],
        [12, 16, 13, 14, 17, 14, 18, 15, 18, 15, 19, 16, 19, 20, 17, 21]
    );
    // scaling_list_pred_matrix_id_delta[0][2] = 1: a copy of matrixId 1
    assert_eq!(data.lists[0][2], data.lists[0][1]);
    assert_ne!(data.lists[0][1], data.lists[0][0]);
    // scaling_list_pred_matrix_id_delta[0][4] = 0: the default 4x4 list (Table 7-5)
    assert_eq!(data.lists[0][4], [16; 16]);
    // 32x32: matrixId 0 and 3 only, DC coded
    assert_eq!(
        data.lists[3][3],
        [
            18, 20, 19, 22, 21, 20, 24, 23, 22, 21, 26, 25, 24, 23, 22, 28, 27, 26, 25, 24, 23, 30,
            29, 28, 27, 26, 25, 24, 32, 31, 30, 29, 28, 27, 26, 25, 33, 32, 31, 30, 29, 28, 27, 34,
            33, 32, 31, 30, 29, 35, 34, 33, 32, 31, 36, 35, 34, 33, 37, 36, 35, 38, 37, 39
        ]
    );
    assert!(data.lists[3][1].is_empty() && data.lists[3][4].is_empty());
    // scaling_list_dc_coef_minus8 + 8
    assert_eq!(data.dc[0], [20, 26, 26, 23, 22, 25]); // [0][2] copies [0][1]
    assert_eq!(data.dc[1][0], 24);
    assert_eq!(data.dc[1][3], 27);
}

/// The seven explicit SPS sets of the `--multi-pass-opt-rps` clip (FFmpeg trace:
/// num_negative_pics, delta_poc_s0_minus1, ...): (DeltaPocS0, DeltaPocS1), all used by the
/// current picture.
const SPS_RPS_SETS: [(&[i32], &[i32]); 7] = [
    (&[-3], &[]),
    (&[-2], &[1]),
    (&[-1], &[1, 2]),
    (&[-3, -4, -6], &[]),
    (&[-2, -3, -5], &[1]),
    (&[-1, -2], &[1, 2]),
    (&[-1, -2, -4, -5], &[]),
];

fn assert_sps_rps_sets(sets: &[ShortTermRefPicSet], predicted: bool) {
    assert_eq!(sets.len(), SPS_RPS_SETS.len());
    for (i, (set, (s0, s1))) in sets.iter().zip(SPS_RPS_SETS).enumerate() {
        assert_eq!(set.delta_poc_s0, s0, "set {i}");
        assert_eq!(set.delta_poc_s1, s1, "set {i}");
        assert!(set.used_by_curr_pic_s0.iter().all(|&u| u), "set {i}");
        assert!(set.used_by_curr_pic_s1.iter().all(|&u| u), "set {i}");
        assert_eq!(set.inter_ref_pic_set_prediction_flag, predicted && i > 0);
    }
}

#[test]
fn sps_rps_clip_sets_and_later_fields_match_ffmpeg() {
    let s = stream("hevc_x265_sps_rps_64x64.hevc");
    let sps = only_sps(&s);
    assert_eq!(
        sps_tail(sps),
        (false, true, false, 7, false, true, true, true, 1000, 30000)
    );
    assert_sps_rps_sets(&sps.st_ref_pic_sets, false);
    assert_eq!(s.slices.len(), 8);
}

/// The same clip with sets 1..=6 rewritten as inter RPS predictions of the set before
/// (`scripts/hevc_sps_inter_rps.py`): deltaRps +1, +1, -5 (S1 entries moving into S0), +1, +1
/// with one entry dropped, -3. FFmpeg decodes both clips to the same MD5, so its derivation
/// (7-61, 7-62) gives the explicit sets back; ours must too.
#[test]
fn inter_predicted_sps_rps_derives_the_explicit_sets() {
    let s = stream("hevc_x265_sps_rps_interpred_64x64.hevc");
    let sps = only_sps(&s);
    assert_eq!(
        sps_tail(sps),
        (false, true, false, 7, false, true, true, true, 1000, 30000)
    );
    assert_sps_rps_sets(&sps.st_ref_pic_sets, true);
    assert_eq!(s.slices.len(), 8);
}

// ---------------------------------------------------------------------------
// #859: slice segments after the first one of a picture
// ---------------------------------------------------------------------------

/// The #859 command: 64x64 with 32x32 CTBs (PicSizeInCtbsY 4) and `--slices 2`, so every
/// picture has a second slice segment at slice_segment_address 2, coded in Ceil(Log2(4)) = 2 bits.
const SLICES_CLIP: &str = "hevc_x265_slices_64x64.hevc";

/// Per picture in decode order (FFmpeg trace_headers / "Decoded frame with POC"): nal_unit_type,
/// slice_type, slice_pic_order_cnt_lsb, PicOrderCntVal.
const SLICES_PICTURES: [(u8, SliceType, u32, i32); 8] = [
    (20, SliceType::I, 0, 0),
    (1, SliceType::P, 3, 3),
    (1, SliceType::B, 2, 2),
    (0, SliceType::B, 1, 1),
    (21, SliceType::I, 4, 4),
    (1, SliceType::P, 7, 7),
    (1, SliceType::B, 6, 6),
    (0, SliceType::B, 5, 5),
];

#[test]
fn every_slice_segment_of_the_multi_slice_clip_is_parsed_like_ffmpeg() {
    let s = stream(SLICES_CLIP);
    assert_eq!(s.slices.len(), 16, "two slice segments per picture");
    assert_eq!(s.frame_count(), 8);
    // ffprobe -count_frames: 8 pictures, each the two segments in a row (#971)
    let pictures = s.pictures();
    assert_eq!(
        pictures,
        (0..8).map(|p| 2 * p..2 * p + 2).collect::<Vec<_>>()
    );
    for (i, slice) in s.slices.iter().enumerate() {
        let (nal_type, slice_type, lsb, poc) = SLICES_PICTURES[i / 2];
        let second = i % 2 == 1;
        let h = &slice.header;
        let nal = &s.nal_units[slice.nal_index];
        assert_eq!(nal.header.nal_unit_type as u8, nal_type, "slice {i}");
        assert_eq!(h.first_slice_segment_in_pic_flag, !second, "slice {i}");
        assert!(!h.dependent_slice_segment_flag, "slice {i}");
        assert_eq!(
            h.slice_segment_address,
            if second { 2 } else { 0 },
            "slice {i}"
        );
        assert_eq!(h.slice_type, slice_type, "slice {i}");
        assert_eq!(h.slice_pic_order_cnt_lsb, lsb, "slice {i}");
        assert_eq!(slice.poc, poc, "slice {i}");
    }
}

// ---------------------------------------------------------------------------
// Every slice segment header field up to the entry points, all HEVC clips (#851, #859)
// ---------------------------------------------------------------------------

/// Per slice segment from FFmpeg trace_headers: nal_unit_type, first_slice_segment_in_pic_flag,
/// slice_segment_address, slice_type, slice_pic_order_cnt_lsb, short_term_ref_pic_set_idx (-1:
/// the RPS is coded in the slice header or the picture is IDR), slice_qp_delta,
/// five_minus_max_num_merge_cand (-1: not present), num_entry_point_offsets,
/// entry_point_offset_minus1[0] (-1: none).
///
/// slice_qp_delta and the entry points come after st_ref_pic_set(), the long-term pictures,
/// pred_weight_table() and the collocated / merge fields, so they only match when everything
/// before them is read in step.
type SliceRow = (u8, u8, u32, u32, u32, i32, i32, i32, u32, i64);

const SLICE_ORACLE: &[(&str, &[SliceRow])] = &[
    (
        "hevc_test.hevc",
        &[
            (20, 1, 0, 2, 0, -1, 8, -1, 3, 865),
            (1, 1, 0, 1, 5, -1, 8, 2, 3, 4),
            (1, 1, 0, 0, 3, -1, 9, 2, 3, 2),
            (0, 1, 0, 0, 1, -1, 10, 2, 3, 1),
            (0, 1, 0, 0, 2, -1, 10, 2, 3, 1),
            (0, 1, 0, 0, 4, -1, 10, 2, 3, 1),
            (1, 1, 0, 1, 10, -1, 8, 2, 3, 4),
            (1, 1, 0, 0, 8, -1, 9, 2, 3, 2),
            (0, 1, 0, 0, 6, -1, 10, 2, 3, 2),
            (0, 1, 0, 0, 7, -1, 10, 2, 3, 2),
            (0, 1, 0, 0, 9, -1, 10, 2, 3, 2),
            (1, 1, 0, 1, 11, -1, 8, 2, 3, 4),
            (1, 1, 0, 1, 12, -1, 8, 2, 3, 4),
            (1, 1, 0, 1, 15, -1, 8, 2, 3, 4),
            (1, 1, 0, 0, 14, -1, 9, 2, 3, 2),
            (0, 1, 0, 0, 13, -1, 10, 2, 3, 2),
            (1, 1, 0, 1, 20, -1, 8, 2, 3, 4),
            (1, 1, 0, 0, 18, -1, 9, 2, 3, 2),
            (0, 1, 0, 0, 16, -1, 10, 2, 3, 2),
            (0, 1, 0, 0, 17, -1, 10, 2, 3, 2),
            (0, 1, 0, 0, 19, -1, 10, 2, 3, 2),
            (1, 1, 0, 1, 21, -1, 8, 2, 3, 4),
            (1, 1, 0, 1, 25, -1, 8, 2, 3, 4),
            (1, 1, 0, 0, 23, -1, 9, 2, 3, 2),
            (0, 1, 0, 0, 22, -1, 10, 2, 3, 2),
            (0, 1, 0, 0, 24, -1, 10, 2, 3, 2),
            (1, 1, 0, 1, 29, -1, 8, 2, 3, 4),
            (1, 1, 0, 0, 27, -1, 9, 2, 3, 3),
            (0, 1, 0, 0, 26, -1, 10, 2, 3, 2),
            (0, 1, 0, 0, 28, -1, 10, 2, 3, 2),
        ],
    ),
    (
        "sample_hevc.265",
        &[
            (20, 1, 0, 2, 0, -1, 8, -1, 4, 1427),
            (1, 1, 0, 1, 3, -1, 8, 2, 4, 671),
            (1, 1, 0, 0, 2, -1, 9, 2, 4, 219),
            (0, 1, 0, 0, 1, -1, 10, 2, 4, 145),
            (1, 1, 0, 1, 7, -1, 8, 2, 4, 707),
            (1, 1, 0, 0, 5, -1, 9, 2, 4, 200),
            (0, 1, 0, 0, 4, -1, 10, 2, 4, 128),
            (0, 1, 0, 0, 6, -1, 10, 2, 4, 105),
            (1, 1, 0, 1, 11, -1, 8, 2, 4, 575),
            (1, 1, 0, 0, 9, -1, 9, 2, 4, 164),
            (0, 1, 0, 0, 8, -1, 10, 2, 4, 75),
            (0, 1, 0, 0, 10, -1, 10, 2, 4, 143),
            (1, 1, 0, 1, 16, -1, 8, 2, 4, 401),
            (1, 1, 0, 0, 14, -1, 9, 2, 4, 174),
            (0, 1, 0, 0, 12, -1, 10, 2, 4, 92),
            (0, 1, 0, 0, 13, -1, 10, 2, 4, 110),
            (0, 1, 0, 0, 15, -1, 10, 2, 4, 73),
            (1, 1, 0, 1, 21, -1, 8, 2, 4, 404),
            (1, 1, 0, 0, 19, -1, 9, 2, 4, 79),
            (0, 1, 0, 0, 17, -1, 10, 2, 4, 107),
            (0, 1, 0, 0, 18, -1, 10, 2, 4, 55),
            (0, 1, 0, 0, 20, -1, 10, 2, 4, 107),
            (1, 1, 0, 1, 24, -1, 8, 2, 4, 274),
            (1, 1, 0, 0, 23, -1, 9, 2, 4, 83),
            (0, 1, 0, 0, 22, -1, 10, 2, 4, 65),
            (1, 1, 0, 1, 25, -1, 8, 2, 4, 247),
            (1, 1, 0, 1, 28, -1, 8, 2, 4, 186),
            (1, 1, 0, 0, 27, -1, 9, 2, 4, 71),
            (0, 1, 0, 0, 26, -1, 10, 2, 4, 45),
            (1, 1, 0, 1, 31, -1, 8, 2, 4, 365),
            (1, 1, 0, 0, 30, -1, 9, 2, 4, 98),
            (0, 1, 0, 0, 29, -1, 10, 2, 4, 90),
            (1, 1, 0, 1, 36, -1, 8, 2, 4, 199),
            (1, 1, 0, 0, 34, -1, 9, 2, 4, 117),
            (0, 1, 0, 0, 32, -1, 10, 2, 4, 114),
            (0, 1, 0, 0, 33, -1, 10, 2, 4, 64),
            (0, 1, 0, 0, 35, -1, 10, 2, 4, 91),
            (1, 1, 0, 1, 40, -1, 8, 2, 4, 257),
            (1, 1, 0, 0, 38, -1, 9, 2, 4, 146),
            (0, 1, 0, 0, 37, -1, 10, 2, 4, 56),
            (0, 1, 0, 0, 39, -1, 10, 2, 4, 56),
            (1, 1, 0, 1, 43, -1, 8, 2, 4, 175),
            (1, 1, 0, 0, 42, -1, 9, 2, 4, 134),
            (0, 1, 0, 0, 41, -1, 10, 2, 4, 65),
            (1, 1, 0, 1, 47, -1, 8, 2, 4, 334),
            (1, 1, 0, 0, 45, -1, 9, 2, 4, 66),
            (0, 1, 0, 0, 44, -1, 10, 2, 4, 76),
            (0, 1, 0, 0, 46, -1, 10, 2, 4, 41),
            (1, 1, 0, 1, 50, -1, 8, 2, 4, 235),
            (1, 1, 0, 0, 49, -1, 9, 2, 4, 56),
            (0, 1, 0, 0, 48, -1, 10, 2, 4, 28),
            (1, 1, 0, 1, 54, -1, 8, 2, 4, 252),
            (1, 1, 0, 0, 52, -1, 9, 2, 4, 181),
            (0, 1, 0, 0, 51, -1, 10, 2, 4, 64),
            (0, 1, 0, 0, 53, -1, 10, 2, 4, 45),
            (1, 1, 0, 1, 59, -1, 8, 2, 4, 147),
            (1, 1, 0, 0, 57, -1, 9, 2, 4, 55),
            (0, 1, 0, 0, 55, -1, 10, 2, 4, 37),
            (0, 1, 0, 0, 56, -1, 10, 2, 4, 33),
            (0, 1, 0, 0, 58, -1, 10, 2, 4, 51),
        ],
    ),
    (
        "hevc_x265_radl_64x32.hevc",
        &[
            (20, 1, 0, 2, 0, -1, 8, -1, 0, -1),
            (1, 1, 0, 1, 1, -1, 8, 3, 0, -1),
            (19, 1, 0, 2, 0, -1, 6, -1, 0, -1),
            (7, 1, 0, 0, 255, -1, 11, 3, 0, -1),
            (6, 1, 0, 0, 254, -1, 12, 3, 0, -1),
            (1, 1, 0, 1, 1, -1, 8, 3, 0, -1),
            (1, 1, 0, 1, 2, -1, 8, 3, 0, -1),
        ],
    ),
    (
        "hevc_x265_cra_rasl_64x32.hevc",
        &[
            (20, 1, 0, 2, 0, -1, 8, -1, 0, -1),
            (1, 1, 0, 1, 3, -1, 8, 3, 0, -1),
            (1, 1, 0, 0, 2, -1, 9, 3, 0, -1),
            (0, 1, 0, 0, 1, -1, 10, 3, 0, -1),
            (21, 1, 0, 2, 6, -1, 7, -1, 0, -1),
            (9, 1, 0, 0, 5, -1, 9, 3, 0, -1),
            (8, 1, 0, 0, 4, -1, 10, 3, 0, -1),
            (1, 1, 0, 1, 8, -1, 8, 3, 0, -1),
            (0, 1, 0, 0, 7, -1, 10, 3, 0, -1),
        ],
    ),
    (
        "hevc_x265_slices_64x64.hevc",
        &[
            (20, 1, 0, 2, 0, -1, 8, -1, 0, -1),
            (20, 0, 2, 2, 0, -1, 8, -1, 0, -1),
            (1, 1, 0, 1, 3, -1, 8, 2, 0, -1),
            (1, 0, 2, 1, 3, -1, 8, 2, 0, -1),
            (1, 1, 0, 0, 2, -1, 9, 2, 0, -1),
            (1, 0, 2, 0, 2, -1, 9, 2, 0, -1),
            (0, 1, 0, 0, 1, -1, 10, 2, 0, -1),
            (0, 0, 2, 0, 1, -1, 10, 2, 0, -1),
            (21, 1, 0, 2, 4, -1, 7, -1, 0, -1),
            (21, 0, 2, 2, 4, -1, 7, -1, 0, -1),
            (1, 1, 0, 1, 7, -1, 8, 2, 0, -1),
            (1, 0, 2, 1, 7, -1, 8, 2, 0, -1),
            (1, 1, 0, 0, 6, -1, 9, 2, 0, -1),
            (1, 0, 2, 0, 6, -1, 9, 2, 0, -1),
            (0, 1, 0, 0, 5, -1, 10, 2, 0, -1),
            (0, 0, 2, 0, 5, -1, 10, 2, 0, -1),
        ],
    ),
    (
        "hevc_x265_scaling_list_64x64.hevc",
        &[
            (20, 1, 0, 2, 0, -1, 8, -1, 0, -1),
            (1, 1, 0, 1, 2, -1, 8, 3, 0, -1),
            (0, 1, 0, 0, 1, -1, 10, 3, 0, -1),
        ],
    ),
    (
        "hevc_x265_sps_rps_64x64.hevc",
        &[
            (20, 1, 0, 2, 0, -1, 0, -1, 0, -1),
            (1, 1, 0, 1, 3, 0, 0, 2, 0, -1),
            (1, 1, 0, 0, 2, 1, 1, 2, 0, -1),
            (0, 1, 0, 0, 1, 2, 2, 2, 0, -1),
            (1, 1, 0, 1, 6, 3, 0, 2, 0, -1),
            (1, 1, 0, 0, 5, 4, 1, 2, 0, -1),
            (0, 1, 0, 0, 4, 5, 2, 2, 0, -1),
            (1, 1, 0, 1, 7, 6, 0, 2, 0, -1),
        ],
    ),
    (
        "hevc_x265_sps_rps_interpred_64x64.hevc",
        &[
            (20, 1, 0, 2, 0, -1, 0, -1, 0, -1),
            (1, 1, 0, 1, 3, 0, 0, 2, 0, -1),
            (1, 1, 0, 0, 2, 1, 1, 2, 0, -1),
            (0, 1, 0, 0, 1, 2, 2, 2, 0, -1),
            (1, 1, 0, 1, 6, 3, 0, 2, 0, -1),
            (1, 1, 0, 0, 5, 4, 1, 2, 0, -1),
            (0, 1, 0, 0, 4, 5, 2, 2, 0, -1),
            (1, 1, 0, 1, 7, 6, 0, 2, 0, -1),
        ],
    ),
];

#[test]
fn every_slice_header_matches_ffmpeg_up_to_the_entry_points() {
    for &(name, rows) in SLICE_ORACLE {
        let s = stream(name);
        assert_eq!(s.slices.len(), rows.len(), "{name}");
        for (i, (slice, row)) in s.slices.iter().zip(rows).enumerate() {
            let h = &slice.header;
            let got: SliceRow = (
                s.nal_units[slice.nal_index].header.nal_unit_type as u8,
                h.first_slice_segment_in_pic_flag as u8,
                h.slice_segment_address,
                h.slice_type as u32,
                h.slice_pic_order_cnt_lsb,
                if h.short_term_ref_pic_set_sps_flag {
                    i32::from(h.short_term_ref_pic_set_idx)
                } else {
                    -1
                },
                i32::from(h.slice_qp_delta),
                if h.slice_type.is_inter() {
                    i32::from(h.five_minus_max_num_merge_cand)
                } else {
                    -1
                },
                h.num_entry_point_offsets,
                h.entry_point_offset_minus1
                    .first()
                    .map_or(-1, |&v| i64::from(v)),
            );
            assert_eq!(&got, row, "{name} slice {i}");
        }
    }
}

/// The slice-coded RPS and the prediction weight tables of the multi-slice clip (FFmpeg trace:
/// num_negative_pics / num_positive_pics, luma_log2_weight_denom; P slices carry
/// pred_weight_table() because the PPS sets weighted_pred_flag).
#[test]
fn slice_coded_rps_and_weight_tables_match_ffmpeg() {
    let s = stream(SLICES_CLIP);
    // (NumNegativePics, NumPositivePics) of each picture's slice-coded RPS, None for IDR
    let rps = [
        None,
        Some((1, 0)),
        Some((1, 1)),
        Some((1, 2)),
        Some((3, 0)),
        Some((1, 0)),
        Some((1, 1)),
        Some((1, 2)),
    ];
    for (i, slice) in s.slices.iter().enumerate() {
        let h = &slice.header;
        let got = h
            .st_ref_pic_set
            .as_ref()
            .map(|r| (r.num_negative_pics(), r.num_positive_pics()));
        assert_eq!(got, rps[i / 2], "slice {i}");
        assert!(
            h.slice_sao_luma_flag && h.slice_sao_chroma_flag,
            "slice {i}"
        );
        match h.slice_type {
            SliceType::P => {
                let t = h.pred_weight_table.as_ref().expect("P slice weight table");
                assert_eq!(t.luma_log2_weight_denom, 7, "slice {i}");
                assert_eq!(t.luma_weight_l0, [128], "slice {i}");
                assert!(h.slice_temporal_mvp_enabled_flag, "slice {i}");
            }
            SliceType::B => {
                assert!(h.pred_weight_table.is_none(), "slice {i}");
                // TRAIL_N pictures override the list sizes: num_ref_idx_l1_active_minus1 1
                let l1 = if i / 2 == 3 || i / 2 == 7 { 1 } else { 0 };
                assert_eq!(h.num_ref_idx_l1_active_minus1, l1, "slice {i}");
            }
            SliceType::I => assert!(h.pred_weight_table.is_none(), "slice {i}"),
        }
    }
}

// ---------------------------------------------------------------------------
// #850: frame extraction and parse_hevc agree on every clip
// ---------------------------------------------------------------------------

/// Each extracted frame carries the header and POC of its picture's first slice segment, the
/// same values parse_hevc gives that segment.
#[test]
fn extracted_frames_match_parse_hevc_on_every_clip() {
    for &(name, rows) in SLICE_ORACLE {
        let data = clip(name);
        let s = parse_hevc(&data).unwrap();
        let firsts: Vec<_> = s
            .slices
            .iter()
            .filter(|p| p.header.first_slice_segment_in_pic_flag)
            .collect();
        let frames = extract_annex_b_frames(&data).unwrap();
        assert_eq!(frames.len(), firsts.len(), "{name}");
        assert_eq!(
            frames.len(),
            rows.iter().filter(|r| r.1 == 1).count(),
            "{name}"
        );
        for (frame, first) in frames.iter().zip(firsts) {
            let i = frame.frame_index;
            assert_eq!(frame.poc, first.poc, "{name} frame {i}");
            let h = frame.slice_header.as_ref().expect("header");
            // the picture's first segment, not the last one seen
            assert!(h.first_slice_segment_in_pic_flag, "{name} frame {i}");
            assert_eq!(h.slice_segment_address, 0, "{name} frame {i}");
            assert_eq!(
                h.slice_pic_order_cnt_lsb,
                first.header.slice_pic_order_cnt_lsb
            );
            assert_eq!(
                h.slice_qp_delta, first.header.slice_qp_delta,
                "{name} frame {i}"
            );
            assert_eq!(
                h.num_entry_point_offsets, first.header.num_entry_point_offsets,
                "{name} frame {i}"
            );
        }
    }
}

// ---------------------------------------------------------------------------
// #861: PicOrderCntVal (8.3.1) at IRAP pictures with NoRaslOutputFlag 1
// ---------------------------------------------------------------------------

/// x265 `--log2-max-poc-lsb 4` (x265 raises it to MaxPicOrderCntLsb 64), `--temporal-layers 2`
/// (unreferenced B pictures are TSA_N with TemporalId 1) and a CRA at POC 100: lsb 36, msb 64.
const CRA_CLIP: &str = "hevc_x265_cra_poc100_64x32.hevc";

/// FFmpeg "Decoded frame with POC", decode order.
const CRA_CLIP_POCS: [i32; 104] = [
    0, 3, 2, 1, 6, 5, 4, 9, 8, 7, 12, 11, 10, 15, 14, 13, 18, 17, 16, 21, 20, 19, 24, 23, 22, 27,
    26, 25, 30, 29, 28, 33, 32, 31, 36, 35, 34, 39, 38, 37, 42, 41, 40, 45, 44, 43, 48, 47, 46, 51,
    50, 49, 54, 53, 52, 57, 56, 55, 60, 59, 58, 63, 62, 61, 66, 65, 64, 69, 68, 67, 72, 71, 70, 75,
    74, 73, 78, 77, 76, 81, 80, 79, 84, 83, 82, 87, 86, 85, 90, 89, 88, 93, 92, 91, 96, 95, 94, 99,
    98, 97, 100, 103, 102, 101,
];

fn pocs(data: &[u8]) -> Vec<i32> {
    parse_hevc(data)
        .unwrap()
        .slices
        .iter()
        .map(|s| s.poc)
        .collect()
}

/// Offset of the CRA's NAL unit header.
fn cra_offset(data: &[u8]) -> usize {
    data.windows(4)
        .position(|w| w == [0, 0, 1, 21 << 1])
        .unwrap()
        + 3
}

/// A CRA in the middle of a coded video sequence keeps PicOrderCntMsb: 100, not its lsb 36.
#[test]
fn a_mid_stream_cra_continues_the_poc() {
    assert_eq!(pocs(&clip(CRA_CLIP)), CRA_CLIP_POCS);
}

/// The CRA rewritten to BLA_W_LP (21 -> 16): NoRaslOutputFlag 1, PicOrderCntMsb 0. FFmpeg:
/// ..., 98, 97, 36, 39, 38, 37.
#[test]
fn a_bla_sets_the_poc_msb_to_zero() {
    let mut data = clip(CRA_CLIP);
    let cra = cra_offset(&data);
    data[cra] = 16 << 1;
    let mut want = CRA_CLIP_POCS[..100].to_vec();
    want.extend([36, 39, 38, 37]);
    assert_eq!(pocs(&data), want);
}

/// The stream cut to the parameter sets and the CRA onward: the CRA is the first picture in the
/// bitstream, so NoRaslOutputFlag is 1 (8.1.3) and PicOrderCntMsb 0: 36, 39, 38, 37.
/// FFmpeg 9.1 gives -28, -25, -26, -27 here: it zeroes the msb for BLA only, and unwraps a first
/// CRA's lsb 36 against an initial prevPicOrderCnt of 0. The constants follow the spec.
#[test]
fn the_first_picture_cra_has_msb_zero() {
    let data = clip(CRA_CLIP);
    let first_vcl = data
        .windows(4)
        .position(|w| w == [0, 0, 1, 20 << 1])
        .unwrap();
    let mut cut = data[..first_vcl].to_vec();
    cut.extend_from_slice(&data[cra_offset(&data) - 3..]);
    assert_eq!(pocs(&cut), [36, 39, 38, 37]);
}

/// An end of sequence NAL unit before the CRA: the CRA is the first picture after it, so
/// NoRaslOutputFlag is 1 and its POC is its lsb 36 (8.1.3, 8.3.1). FFmpeg 9.1 keeps 100, 103,
/// 102, 101 (same reason as above); the constants follow the spec.
#[test]
fn a_cra_after_end_of_sequence_has_msb_zero() {
    let data = clip(CRA_CLIP);
    let cra = cra_offset(&data) - 3;
    let mut with_eos = data[..cra].to_vec();
    with_eos.extend_from_slice(&[0, 0, 1, 36 << 1, 1]); // EOS_NUT
    with_eos.extend_from_slice(&data[cra..]);
    let mut want = CRA_CLIP_POCS[..100].to_vec();
    want.extend([36, 39, 38, 37]);
    assert_eq!(pocs(&with_eos), want);
    // A CRA that does not follow an EOS is unaffected by one earlier in the stream.
    let idr = data
        .windows(4)
        .position(|w| w == [0, 0, 1, 20 << 1])
        .unwrap();
    let mut early_eos = data[..idr].to_vec();
    early_eos.extend_from_slice(&[0, 0, 1, 36 << 1, 1]);
    early_eos.extend_from_slice(&data[idr..]);
    assert_eq!(pocs(&early_eos), CRA_CLIP_POCS);
}

/// Indices of the slices whose picture has NoRaslOutputFlag 1.
fn no_rasl(data: &[u8]) -> Vec<usize> {
    parse_hevc(data)
        .unwrap()
        .slices
        .iter()
        .enumerate()
        .filter(|(_, s)| s.no_rasl_output_flag)
        .map(|(i, _)| i)
        .collect()
}

/// NoRaslOutputFlag (8.1.3) per slice, for each #861 case: the IDR only; the IDR and the CRA
/// rewritten to a BLA; the CRA that is the first picture of the cut stream; the CRA after an
/// end of sequence NAL unit; an EOS before the IDR (the IDR has the flag anyway, the mid-stream
/// CRA still does not); two EOS before the CRA (one flag); an EOS before a trailing picture
/// (not IRAP, so no flag, and the next IRAP does not inherit it); an EOS at the end.
#[test]
fn no_rasl_output_flag_follows_8_1_3() {
    let data = clip(CRA_CLIP);
    let cra = cra_offset(&data) - 3;
    let eos = [0u8, 0, 1, 36 << 1, 1];
    let splice = |at: usize, insert: &[u8]| {
        let mut out = data[..at].to_vec();
        out.extend_from_slice(insert);
        out.extend_from_slice(&data[at..]);
        out
    };
    assert_eq!(no_rasl(&data), [0]);

    let mut bla = data.clone();
    bla[cra + 3] = 16 << 1;
    assert_eq!(no_rasl(&bla), [0, 100]);

    let idr = data
        .windows(4)
        .position(|w| w == [0, 0, 1, 20 << 1])
        .unwrap();
    let mut cut = data[..idr].to_vec();
    cut.extend_from_slice(&data[cra..]);
    assert_eq!(no_rasl(&cut), [0]);

    assert_eq!(no_rasl(&splice(cra, &eos)), [0, 100]);
    assert_eq!(no_rasl(&splice(idr, &eos)), [0]);
    assert_eq!(no_rasl(&splice(cra, &[eos, eos].concat())), [0, 100]);

    // The NAL unit after the IDR is a trailing picture (POC 3).
    let second = idr
        + 4
        + data[idr + 4..]
            .windows(3)
            .position(|w| w == [0, 0, 1])
            .unwrap();
    assert_eq!(data[second + 3] >> 1, 1, "TRAIL_R after the IDR");
    let trail_after_eos = splice(second, &eos);
    assert_eq!(no_rasl(&trail_after_eos), [0]);
    assert_eq!(pocs(&trail_after_eos), CRA_CLIP_POCS);

    let mut eos_at_end = data.clone();
    eos_at_end.extend_from_slice(&eos);
    assert_eq!(no_rasl(&eos_at_end), [0]);
}

/// Every slice segment of a picture carries its first segment's NoRaslOutputFlag: in the
/// `--slices 2` clip both segments of the IDR have it, none of the CRA's (POC 4, mid-stream).
#[test]
fn later_slice_segments_carry_the_picture_s_no_rasl_output_flag() {
    assert_eq!(no_rasl(&clip("hevc_x265_slices_64x64.hevc")), [0, 1]);
}

// ---------------------------------------------------------------------------
// #924: vui_parameters() to the end, hrd_parameters(), sps_extension()
// ---------------------------------------------------------------------------

/// x265 `--hrd` with two temporal sub-layers and every VUI part x265 writes, plus FFmpeg's
/// `hevc_metadata` setting vui_poc_proportional_to_timing_flag. Values: FFmpeg trace_headers.
#[test]
fn hrd_vui_clip_matches_ffmpeg() {
    let s = stream("hevc_x265_hrd_vui_64x64.hevc");
    let sps = only_sps(&s);
    assert_eq!(sps.sps_max_sub_layers_minus1, 1);
    let v = sps.vui_parameters.as_ref().expect("vui");
    assert_eq!(v.aspect_ratio_idc, Some(1));
    assert_eq!(v.overscan_appropriate_flag, Some(false));
    assert_eq!(
        (v.video_format, v.video_full_range_flag),
        (Some(5), Some(true))
    );
    assert_eq!(
        (
            v.colour_primaries,
            v.transfer_characteristics,
            v.matrix_coeffs
        ),
        (Some(1), Some(1), Some(1))
    );
    assert_eq!(
        (
            v.chroma_sample_loc_type_top_field,
            v.chroma_sample_loc_type_bottom_field
        ),
        (Some(1), Some(1))
    );
    assert!(!v.neutral_chroma_indication_flag && !v.field_seq_flag);
    assert!(!v.frame_field_info_present_flag);
    assert!(v.default_display_window_flag);
    assert_eq!(
        [
            v.def_disp_win_left_offset,
            v.def_disp_win_right_offset,
            v.def_disp_win_top_offset,
            v.def_disp_win_bottom_offset
        ],
        [2, 6, 4, 8]
    );
    // hevc_metadata tick_rate=30000/1000 writes the reduced fraction
    assert_eq!((v.num_units_in_tick, v.time_scale), (Some(1), Some(30)));
    assert!(v.poc_proportional_to_timing_flag);
    assert_eq!(v.num_ticks_poc_diff_one_minus1, Some(1));
    assert!(v.hrd_parameters_present_flag);
    let hrd = v.hrd_parameters.as_ref().expect("hrd_parameters");
    assert!(hrd.nal_hrd_parameters_present_flag);
    assert!(!hrd.vcl_hrd_parameters_present_flag);
    assert!(!hrd.sub_pic_hrd_params_present_flag);
    assert_eq!((hrd.bit_rate_scale, hrd.cpb_size_scale), (1, 1));
    assert_eq!(
        (
            hrd.initial_cpb_removal_delay_length_minus1,
            hrd.au_cpb_removal_delay_length_minus1,
            hrd.dpb_output_delay_length_minus1
        ),
        (18, 11, 6)
    );
    assert_eq!(hrd.sub_layers.len(), 2);
    for sub in &hrd.sub_layers {
        assert!(sub.fixed_pic_rate_general_flag && sub.fixed_pic_rate_within_cvs_flag);
        assert_eq!(sub.elemental_duration_in_tc_minus1, Some(0));
        assert!(!sub.low_delay_hrd_flag);
        assert_eq!(sub.cpb_cnt_minus1, 0);
        assert_eq!(sub.nal.len(), 1);
        assert!(sub.vcl.is_empty());
        let cpb = sub.nal[0];
        assert_eq!(
            (cpb.bit_rate_value_minus1, cpb.cpb_size_value_minus1),
            (3124, 15624)
        );
        assert_eq!(
            (cpb.cpb_size_du_value_minus1, cpb.bit_rate_du_value_minus1),
            (None, None)
        );
        assert!(!cpb.cbr_flag);
    }
    assert!(!v.bitstream_restriction_flag);
    assert!(v.bitstream_restriction.is_none());
    assert!(!sps.sps_extension.sps_extension_present_flag);
    assert_eq!(s.frame_rate(), Some(30.0));
    assert_eq!(s.slices.len(), 3);
}

/// The same clip with every SPS tail replaced by `scripts/hevc_sps_vui_tail.py`:
/// bitstream_restriction() and the range, multilayer and SCC extensions, then
/// sps_extension_4bits 0b1010 with three extension data bits. Values: FFmpeg trace_headers.
#[test]
fn sps_extension_clip_matches_ffmpeg() {
    let s = stream("hevc_x265_sps_ext_64x64.hevc");
    let sps = only_sps(&s);
    let v = sps.vui_parameters.as_ref().expect("vui");
    // the VUI before the rewritten tail is untouched
    assert_eq!(v.num_ticks_poc_diff_one_minus1, Some(1));
    assert_eq!(v.hrd_parameters.as_ref().unwrap().sub_layers.len(), 2);
    assert_eq!(
        v.bitstream_restriction,
        Some(BitstreamRestriction {
            tiles_fixed_structure_flag: false,
            motion_vectors_over_pic_boundaries_flag: true,
            restricted_ref_pic_lists_flag: true,
            min_spatial_segmentation_idc: 5,
            max_bytes_per_pic_denom: 2,
            max_bits_per_min_cu_denom: 1,
            log2_max_mv_length_horizontal: 15,
            log2_max_mv_length_vertical: 7,
        })
    );
    let ext = &sps.sps_extension;
    assert!(ext.sps_extension_present_flag);
    assert!(ext.sps_range_extension_flag && ext.sps_multilayer_extension_flag);
    assert!(!ext.sps_3d_extension_flag && ext.sps_scc_extension_flag);
    assert_eq!(ext.sps_extension_4bits, 0b1010);
    assert_eq!(
        ext.range,
        Some(SpsRangeExtension {
            transform_skip_rotation_enabled_flag: true,
            transform_skip_context_enabled_flag: false,
            implicit_rdpcm_enabled_flag: true,
            explicit_rdpcm_enabled_flag: false,
            extended_precision_processing_flag: false,
            intra_smoothing_disabled_flag: true,
            high_precision_offsets_enabled_flag: true,
            persistent_rice_adaptation_enabled_flag: false,
            cabac_bypass_alignment_enabled_flag: true,
        })
    );
    assert_eq!(ext.inter_view_mv_vert_constraint_flag, Some(true));
    assert!(ext.three_d.is_none());
    assert_eq!(
        ext.scc,
        Some(SpsSccExtension {
            sps_curr_pic_ref_enabled_flag: true,
            palette_mode_enabled_flag: true,
            palette_max_size: 4,
            delta_palette_max_predictor_size: 3,
            sps_palette_predictor_initializers_present_flag: true,
            sps_palette_predictor_initializers: vec![vec![16, 200], vec![128, 64], vec![128, 255]],
            motion_vector_resolution_control_idc: 1,
            intra_boundary_filtering_disabled_flag: true,
        })
    );
    // motion_vector_resolution_control_idc 1 puts no use_integer_mv_flag in the slice headers:
    // they parse as in the source clip
    let src = stream("hevc_x265_hrd_vui_64x64.hevc");
    assert_eq!(s.slices.len(), 3);
    for (a, b) in s.slices.iter().zip(&src.slices) {
        assert_eq!(a.poc, b.poc);
        assert_eq!(a.header.slice_type, b.header.slice_type);
        assert_eq!(a.header.slice_qp_delta, b.header.slice_qp_delta);
    }
}

bitvue_test_alloc::install!();
