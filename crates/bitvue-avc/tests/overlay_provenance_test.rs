bitvue_test_alloc::install!();

// Frame provenance of the H.264 overlay grids on the clips in test_data (#1130): Verified only
// when every macroblock was read and every slice ends where it must, and no grid cell of a
// macroblock the walk did not read carries a value.

use bitvue_avc::nal::{NalUnit, NalUnitType};
use bitvue_avc::{
    decode_outcome, extract_mb_type_grid, extract_mv_grid, extract_prediction_mode_grid,
    extract_qp_grid, extract_ref_idx_grid, frame_provenance, frames, parse_avc, Provenance, Sps,
};
use bitvue_engine::mv_overlay::BlockMode;
use bitvue_engine::qp_heatmap::QP_MISSING;

fn clip(name: &str) -> Vec<u8> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test_data");
    std::fs::read(root.join(name)).unwrap_or_else(|e| panic!("{name}: {e}"))
}

/// Every picture of `name` as its parameter sets followed by its slice NAL units, with the SPS.
fn pictures(name: &str) -> (Vec<Vec<NalUnit>>, Sps) {
    let stream = parse_avc(&clip(name)).unwrap();
    let params: Vec<NalUnit> = stream
        .nal_units
        .iter()
        .filter(|n| matches!(n.header.nal_unit_type, NalUnitType::Sps | NalUnitType::Pps))
        .cloned()
        .collect();
    let pics = frames::pictures(&stream)
        .iter()
        .map(|p| {
            let mut nals = params.clone();
            nals.extend(p.nal_units.iter().map(|&k| stream.nal_units[k].clone()));
            nals
        })
        .collect();
    (pics, stream.sps_map.values().next().unwrap().clone())
}

/// (Verified, Unverified, Scaffold) pictures of a clip.
fn census(name: &str) -> (usize, usize, usize) {
    let (pics, sps) = pictures(name);
    let mut c = (0, 0, 0);
    for pic in &pics {
        match frame_provenance(pic, &sps) {
            Provenance::Verified => c.0 += 1,
            Provenance::Unverified => c.1 += 1,
            Provenance::Scaffold => c.2 += 1,
        }
    }
    c
}

/// Provenance ranked Scaffold < Unverified < Verified.
fn rank(p: Provenance) -> u8 {
    match p {
        Provenance::Scaffold => 0,
        Provenance::Unverified => 1,
        Provenance::Verified => 2,
    }
}

const CLIPS: [&str; 44] = [
    "avc_jm_cabac_444_8x8_qp6_48x32.h264",
    "avc_jm_cabac_444_field_qp10_48x32.h264",
    "avc_jm_cabac_i16_444_field_qp18_48x32.h264",
    "avc_jm_cabac_i16_444_qp18_48x32.h264",
    "avc_jm_cabac_idc1_field_48x32.h264",
    "avc_jm_cabac_idc2_ipcm_48x32.h264",
    "avc_test.h264",
    "avc_x264_33x17_444.h264",
    "avc_x264_34x18_420_10bit.h264",
    "avc_x264_34x18_422.h264",
    "avc_x264_baseline_aso_64x64.h264",
    "avc_x264_baseline_slices4_64x64.h264",
    "avc_x264_cabac_400_48x32.h264",
    "avc_x264_cabac_422_48x32.h264",
    "avc_x264_cabac_444_48x32.h264",
    "avc_x264_cabac_8x8dct_96x64.h264",
    "avc_x264_cabac_intra_64x48.h264",
    "avc_x264_cabac_lossless_10bit_48x32.h264",
    "avc_x264_cabac_mvjump_48x32.h264",
    "avc_x264_cabac_pb_refs3_96x64.h264",
    "avc_x264_cabac_qp1_10bit_48x32.h264",
    "avc_x264_cabac_qp1_48x32.h264",
    "avc_x264_cabac_slices3_cip_qp44_96x64.h264",
    "avc_x264_cavlc_400_48x32.h264",
    "avc_x264_cavlc_400_noise_intra_qp32_96x64.h264",
    "avc_x264_cavlc_400_noise_p_qp24_96x64.h264",
    "avc_x264_cavlc_422_48x32.h264",
    "avc_x264_cavlc_422_noise_qp26_64x48.h264",
    "avc_x264_cavlc_422_noise_qp36_64x48.h264",
    "avc_x264_cavlc_444_48x32.h264",
    "avc_x264_cavlc_8x8dct_96x64.h264",
    "avc_x264_cavlc_desat_intra_qp44_96x64.h264",
    "avc_x264_cavlc_gray_intra_qp36_96x64.h264",
    "avc_x264_cavlc_gray_pb_qp44_96x64.h264",
    "avc_x264_cavlc_intra_64x48.h264",
    "avc_x264_cavlc_lossless_10bit_48x32.h264",
    "avc_x264_cavlc_pb_refs3_96x64.h264",
    "avc_x264_cavlc_qp1_10bit_48x32.h264",
    "avc_x264_cavlc_qp1_48x32.h264",
    "avc_x264_cavlc_slices3_cip_qp44_96x64.h264",
    "avc_x264_mmco5_poc0_64x32.h264",
    "avc_x264_mmco5_poc2_64x32.h264",
    "avc_x264_slices4_mbaff_64x128.h264",
    "sample_h264.264",
];

#[test]
fn real_clips_give_the_expected_provenance() {
    // CAVLC (#1105): every macroblock of every picture is read to the slice ends (the element
    // trace of each is compared with the reference decoder's in the crate's jm_oracle_tests),
    // so every picture is Verified.
    for name in CLIPS.iter().filter(|n| n.contains("cavlc")) {
        let (pics, _) = pictures(name);
        assert_eq!(census(name), (pics.len(), 0, 0), "{name}");
    }
    assert_eq!(census("avc_x264_mmco5_poc0_64x32.h264"), (30, 0, 0));
    assert_eq!(census("avc_x264_mmco5_poc2_64x32.h264"), (15, 0, 0));
    assert_eq!(census("avc_x264_baseline_slices4_64x64.h264"), (8, 0, 0));
    assert_eq!(census("avc_x264_baseline_aso_64x64.h264"), (8, 0, 0));
    // CABAC (#1022): the same, frame and field pictures alike, I_PCM included; MBAFF pictures
    // are not walked (Scaffold).
    for name in CLIPS.iter().filter(|n| n.contains("_cabac_")) {
        let (pics, _) = pictures(name);
        assert_eq!(census(name), (pics.len(), 0, 0), "{name}");
    }
    assert_eq!(census("avc_x264_34x18_420_10bit.h264"), (3, 0, 0));
    assert_eq!(census("avc_x264_33x17_444.h264"), (3, 0, 0));
    assert_eq!(census("avc_x264_34x18_422.h264"), (3, 0, 0));
    assert_eq!(census("avc_test.h264"), (30, 0, 0));
    assert_eq!(census("sample_h264.264"), (60, 0, 0));
    assert_eq!(census("avc_x264_slices4_mbaff_64x128.h264"), (0, 0, 12));
}

/// FFmpeg (`-debug mb_type+qp`) decodes the B picture of the 4:2:2 clip as four B_Skip
/// macroblocks, then two coded ones. With rangeTabLPS[41][2] / [42][2] off by one (24 / 26
/// instead of 25 / 27, Table 9-44) the walk read a fifth skip and an end_of_slice_flag; the
/// skip-run walk before #1022 stopped at the fifth macroblock, and the full walk reads both coded
/// ones to the end of the slice.
#[test]
fn cabac_b_skip_run_matches_ffmpeg_on_the_422_clip() {
    let (pics, sps) = pictures("avc_x264_34x18_422.h264");
    let b = &pics[2];
    let o = decode_outcome(b, &sps).unwrap();
    assert_eq!(
        (o.units_decoded, o.units_total, o.end_conformant),
        (6, 6, true)
    );
    let (_, _, _, _, types) = extract_mb_type_grid(b, &sps).unwrap();
    assert_eq!(types[..4], [Some(11); 4], "B_Skip x4");
    assert!(
        types[4..].iter().all(|t| t.is_some_and(|t| t != 11)),
        "{types:?}"
    );
    assert_eq!(extract_qp_grid(b, &sps).unwrap().qp, [34; 6]);
}

/// Every cell of every grid is missing where the walk read no macroblock: the number of cells
/// with a mb_type or mode is the number of macroblocks decoded, and a QP or ref_idx is only in
/// such a cell.
fn assert_no_filler(pic: &[NalUnit], sps: &Sps, what: &str) {
    let o = decode_outcome(pic, sps).unwrap();
    let decoded = o.units_decoded as usize;
    let (_, _, _, _, types) = extract_mb_type_grid(pic, sps).unwrap();
    assert_eq!(types.iter().flatten().count(), decoded, "{what}: mb_type");
    let qp = extract_qp_grid(pic, sps).unwrap();
    for (k, &q) in qp.qp.iter().enumerate() {
        assert!(
            q == QP_MISSING || types[k].is_some(),
            "{what}: QP of cell {k}"
        );
    }
    let (_, _, _, _, modes) = extract_prediction_mode_grid(pic, sps).unwrap();
    assert_eq!(modes.iter().flatten().count(), decoded, "{what}: pred mode");
    let mv = extract_mv_grid(pic, sps).unwrap();
    let mv_modes = mv.mode.unwrap();
    assert_eq!(
        mv_modes.iter().filter(|&&m| m != BlockMode::None).count(),
        decoded,
        "{what}: MV mode"
    );
    // No motion vector is derived (only MVDs are read): every MV is missing.
    assert!(
        mv.mv_l0.iter().chain(&mv.mv_l1).all(|v| v.is_missing()),
        "{what}: MV"
    );
    let (_, _, _, _, l0, l1) = extract_ref_idx_grid(pic, sps).unwrap();
    for (k, t) in types.iter().enumerate() {
        if t.is_none() {
            assert_eq!((l0[k], l1[k]), (None, None), "{what}: ref_idx of cell {k}");
        }
    }
}

#[test]
fn no_grid_cell_of_an_unread_macroblock_has_a_value() {
    for name in CLIPS {
        let (pics, sps) = pictures(name);
        for (i, pic) in pics.iter().enumerate() {
            assert_no_filler(pic, &sps, &format!("{name} picture {i}"));
        }
    }
}

/// The slice NAL units of a picture (after its parameter sets).
fn slice_indices(pic: &[NalUnit]) -> Vec<usize> {
    (0..pic.len())
        .filter(|&k| {
            !matches!(
                pic[k].header.nal_unit_type,
                NalUnitType::Sps | NalUnitType::Pps
            )
        })
        .collect()
}

/// Error injection on every Verified picture of the clips: a slice cut short, a slice with
/// flipped bytes, the picture without slices. None stays Verified, none decodes more, and the
/// grids still carry no value where nothing was read.
#[test]
fn damaged_pictures_are_not_verified_and_carry_no_filler() {
    let mut verified = 0;
    for name in CLIPS {
        let (pics, sps) = pictures(name);
        for (i, pic) in pics.iter().enumerate() {
            let full = decode_outcome(pic, &sps).unwrap();
            if !full.is_verified() {
                continue;
            }
            verified += 1;
            let what = format!("{name} picture {i}");
            for &s in &slice_indices(pic) {
                let len = pic[s].payload.len();
                // Truncated: drop the byte with the rbsp_stop_one_bit, the last non-zero one (a
                // CABAC slice may end in cabac_zero_words, 0x0000 each, after it).
                let stop = pic[s].payload.iter().rposition(|&b| b != 0).unwrap();
                let mut cut = pic.to_vec();
                cut[s].payload.truncate(stop);
                let o = decode_outcome(&cut, &sps).unwrap();
                assert!(!o.is_verified(), "{what}: truncated slice {s}");
                assert!(o.units_decoded <= full.units_decoded, "{what}: truncated");
                assert_no_filler(&cut, &sps, &format!("{what} truncated"));
                // Corrupted: every byte of the second half inverted.
                let mut bad = pic.to_vec();
                for b in &mut bad[s].payload[len / 2..] {
                    *b = !*b;
                }
                let o = decode_outcome(&bad, &sps).unwrap();
                assert!(
                    rank(o.provenance()) <= rank(full.provenance()),
                    "{what}: corrupted"
                );
                assert_no_filler(&bad, &sps, &format!("{what} corrupted"));
                // One slice missing: if the picture has others, part of it is not read.
                let mut missing = pic.to_vec();
                missing.remove(s);
                let o = decode_outcome(&missing, &sps).unwrap();
                assert!(!o.is_verified(), "{what}: without slice {s}");
                assert_no_filler(&missing, &sps, &format!("{what} without slice {s}"));
            }
            // No slices at all: Scaffold, every cell missing.
            let params: Vec<NalUnit> = pic
                .iter()
                .filter(|n| matches!(n.header.nal_unit_type, NalUnitType::Sps | NalUnitType::Pps))
                .cloned()
                .collect();
            assert_eq!(
                frame_provenance(&params, &sps),
                Provenance::Scaffold,
                "{what}"
            );
            assert_no_filler(&params, &sps, &format!("{what} without slices"));
        }
    }
    assert!(verified >= 30, "{verified} Verified pictures");
}

/// Metamorphic: cutting a slice at any byte never raises the picture's provenance, and cutting
/// more never decodes more.
#[test]
fn truncating_more_never_raises_provenance() {
    for name in [
        "avc_x264_mmco5_poc0_64x32.h264",
        "avc_x264_34x18_420_10bit.h264",
        "avc_x264_baseline_slices4_64x64.h264",
    ] {
        let (pics, sps) = pictures(name);
        for pic in &pics {
            for &s in &slice_indices(pic) {
                let mut prev = decode_outcome(pic, &sps).unwrap();
                for keep in (0..pic[s].payload.len()).rev() {
                    let mut cut = pic.to_vec();
                    cut[s].payload.truncate(keep);
                    let o = decode_outcome(&cut, &sps).unwrap();
                    assert!(o.units_decoded <= prev.units_decoded, "{name}: keep {keep}");
                    assert!(
                        rank(o.provenance()) <= rank(prev.provenance()),
                        "{name}: keep {keep}"
                    );
                    prev = o;
                }
            }
        }
    }
}
