//! x265 clips from `test_data/` against values FFmpeg reads from the same bytes.
//!
//! The expected constants come from FFmpeg 9.1: `ffmpeg -i <clip> -c copy -bsf:v trace_headers
//! -f null -` for syntax elements, and `ffmpeg -threads 1 -loglevel debug -i <clip> -f null -`
//! ("Decoded frame with POC") for picture order counts. FFmpeg is not needed to run the tests.
//! Clip commands and SHA-256: `test_data/README.md`.

use bitvue_hevc::{parse_hevc, HevcStream, ShortTermRefPicSet, SliceType, Sps};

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

bitvue_test_alloc::install!();
