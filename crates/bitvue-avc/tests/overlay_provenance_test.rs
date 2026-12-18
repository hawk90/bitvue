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

const CLIPS: [&str; 10] = [
    "avc_test.h264",
    "avc_x264_33x17_444.h264",
    "avc_x264_34x18_420_10bit.h264",
    "avc_x264_34x18_422.h264",
    "avc_x264_baseline_aso_64x64.h264",
    "avc_x264_baseline_slices4_64x64.h264",
    "avc_x264_mmco5_poc0_64x32.h264",
    "avc_x264_mmco5_poc2_64x32.h264",
    "avc_x264_slices4_mbaff_64x128.h264",
    "sample_h264.264",
];

#[test]
fn real_clips_give_the_expected_provenance() {
    // Verified: P / B pictures whose every macroblock the walk reads (all-skip CABAC slices,
    // CAVLC inter macroblocks without residual). I pictures are never Verified (intra mb_pred is
    // not read); MBAFF pictures are not walked (Scaffold).
    assert_eq!(census("avc_x264_mmco5_poc0_64x32.h264"), (21, 9, 0));
    assert_eq!(census("avc_x264_mmco5_poc2_64x32.h264"), (9, 6, 0));
    assert_eq!(census("avc_x264_34x18_420_10bit.h264"), (2, 0, 1));
    assert_eq!(census("avc_x264_33x17_444.h264"), (1, 1, 1));
    assert_eq!(census("avc_x264_slices4_mbaff_64x128.h264"), (0, 0, 12));
    assert_eq!(census("avc_x264_baseline_slices4_64x64.h264"), (0, 8, 0));
    assert_eq!(census("sample_h264.264"), (0, 54, 6));
}

/// FFmpeg (`-debug mb_type+qp`) decodes the B picture of the 4:2:2 clip as four B_Skip
/// macroblocks, then a coded one. The CABAC walk reads exactly those four: with
/// rangeTabLPS[41][2] / [42][2] off by one (24 / 26 instead of 25 / 27, Table 9-44) it read a
/// fifth skip and an end_of_slice_flag.
#[test]
fn cabac_b_skip_run_matches_ffmpeg_on_the_422_clip() {
    let (pics, sps) = pictures("avc_x264_34x18_422.h264");
    let b = &pics[2];
    let o = decode_outcome(b, &sps).unwrap();
    assert_eq!(
        (o.units_decoded, o.units_total, o.end_conformant),
        (4, 6, false)
    );
    let (_, _, _, _, types) = extract_mb_type_grid(b, &sps).unwrap();
    assert_eq!(
        types,
        [Some(11), Some(11), Some(11), Some(11), None, None],
        "B_Skip x4, then not read"
    );
    assert_eq!(
        extract_qp_grid(b, &sps).unwrap().qp,
        [34, 34, 34, 34, QP_MISSING, QP_MISSING]
    );
}

/// Every cell of every grid is missing where the walk read no macroblock: the number of cells
/// with a mb_type or mode is the number of macroblocks decoded, and a QP or ref_idx is only in
/// such a cell (an intra macroblock's QP is not read: its mb_qp_delta comes after mb_pred).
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
                // Truncated: drop the last byte (it holds the rbsp_stop_one_bit).
                let mut cut = pic.to_vec();
                cut[s].payload.truncate(len - 1);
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
