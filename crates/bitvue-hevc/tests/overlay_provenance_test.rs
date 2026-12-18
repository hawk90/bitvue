bitvue_test_alloc::install!();

// Frame provenance of the H.265 overlay grids on the clips in test_data (#1130): Verified only
// when every CTU was scanned and every slice segment ends with end_of_slice_segment_flag and its
// rbsp_stop_one_bit, and no mode or motion vector is reported for a CTU the scan did not read
// (QP and the Intra mode of I slices are inferred from the slice header, as the module docs say).

use bitvue_engine::mv_overlay::BlockMode;
use bitvue_engine::qp_heatmap::QP_MISSING;
use bitvue_hevc::*;

fn clip(name: &str) -> Vec<u8> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test_data");
    std::fs::read(root.join(name)).unwrap_or_else(|e| panic!("{name}: {e}"))
}

/// Every picture of `name` as the parameter sets followed by its slice segments, with SPS 0.
fn pictures(name: &str) -> (Vec<Vec<NalUnit>>, Sps) {
    let (pics, sps) = pictures_with_types(name);
    (pics.into_iter().map(|(p, _)| p).collect(), sps)
}

/// [`pictures`], each with whether one of its slice segments is an I slice.
fn pictures_with_types(name: &str) -> (Vec<(Vec<NalUnit>, bool)>, Sps) {
    let stream = parse_hevc(&clip(name)).unwrap();
    let params: Vec<NalUnit> = stream
        .nal_units
        .iter()
        .filter(|n| {
            matches!(
                n.header.nal_unit_type,
                NalUnitType::VpsNut | NalUnitType::SpsNut | NalUnitType::PpsNut
            )
        })
        .cloned()
        .collect();
    let pics = stream
        .pictures()
        .into_iter()
        .map(|p| {
            let mut nals = params.clone();
            let slices = &stream.slices[p];
            nals.extend(slices.iter().map(|s| stream.nal_units[s.nal_index].clone()));
            let has_i = slices.iter().any(|s| s.header.slice_type == SliceType::I);
            (nals, has_i)
        })
        .collect();
    (pics, stream.sps_map[&0].clone())
}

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

fn rank(p: Provenance) -> u8 {
    match p {
        Provenance::Scaffold => 0,
        Provenance::Unverified => 1,
        Provenance::Verified => 2,
    }
}

const CLIPS: [&str; 6] = [
    "hevc_test.hevc",
    "hevc_x265_cra_poc100_64x32.hevc",
    "hevc_x265_skip_corner_lossless_64x64.hevc",
    "hevc_x265_skip_wpp_sao_64x64.hevc",
    "hevc_x265_slices_64x64.hevc",
    "sample_hevc.265",
];

#[test]
fn real_clips_give_the_expected_provenance() {
    // The static clip: every P / B picture all skip in two WPP slice segments (x265 CSV, see
    // ctu_scan_test); the I picture is not scanned.
    assert_eq!(census("hevc_x265_skip_wpp_sao_64x64.hevc"), (7, 0, 1));
    // The lossless clip changes one corner CTU from the second picture on.
    assert_eq!(
        census("hevc_x265_skip_corner_lossless_64x64.hevc"),
        (1, 6, 1)
    );
    // Every picture of these has coded CUs, or slices the scan stops in.
    assert_eq!(census("hevc_x265_slices_64x64.hevc"), (0, 6, 2));
    assert_eq!(census("sample_hevc.265").2, 1);
    assert_eq!(census("sample_hevc.265").0, 0);
}

/// The CTUs with a prediction mode are those the scan read, plus those of I slices (Intra,
/// 7.4.9.5); every motion vector is missing; no partition block without a scanned CU.
fn assert_no_filler(pic: &[NalUnit], sps: &Sps, has_i: bool, what: &str) {
    let o = decode_outcome(pic, sps).unwrap();
    let (_, _, _, _, modes) = extract_prediction_mode_grid(pic, sps).unwrap();
    let non_intra = modes
        .iter()
        .filter(|m| matches!(m, Some(1) | Some(2)))
        .count();
    assert!(non_intra <= o.units_decoded as usize, "{what}: modes");
    if !has_i {
        assert_eq!(
            modes.iter().flatten().count(),
            o.units_decoded as usize,
            "{what}: modes"
        );
    }
    let mv = extract_mv_grid(pic, sps).unwrap();
    assert!(
        mv.mv_l0.iter().chain(&mv.mv_l1).all(|v| v.is_missing()),
        "{what}: MV"
    );
    let modes_mv = mv.mode.unwrap();
    if o.units_decoded == 0 && modes.iter().all(|m| m.is_none()) {
        assert!(
            modes_mv.iter().all(|&m| m == BlockMode::None),
            "{what}: MV modes"
        );
    }
    let parts = extract_partition_grid(pic, sps).unwrap();
    assert!(
        parts.blocks.len() <= o.units_decoded as usize * 64,
        "{what}: blocks"
    );
    if o.units_decoded == 0 {
        assert!(parts.blocks.is_empty(), "{what}: blocks");
    }
}

#[test]
fn no_mode_or_motion_vector_is_made_up() {
    for name in CLIPS {
        let (pics, sps) = pictures_with_types(name);
        for (i, (pic, has_i)) in pics.iter().enumerate() {
            assert_no_filler(pic, &sps, *has_i, &format!("{name} picture {i}"));
        }
    }
}

fn slice_indices(pic: &[NalUnit]) -> Vec<usize> {
    (0..pic.len())
        .filter(|&k| pic[k].header.nal_unit_type.is_vcl())
        .collect()
}

/// Error injection on every Verified picture: a slice segment cut short, one with flipped
/// bytes, one missing, and the picture without slice segments.
#[test]
fn damaged_pictures_are_not_verified_and_carry_no_filler() {
    let mut verified = 0;
    for name in CLIPS {
        let (pics, sps) = pictures_with_types(name);
        for (i, (pic, has_i)) in pics.iter().enumerate() {
            let has_i = *has_i;
            let full = decode_outcome(pic, &sps).unwrap();
            if !full.is_verified() {
                continue;
            }
            verified += 1;
            let what = format!("{name} picture {i}");
            for &s in &slice_indices(pic) {
                let len = pic[s].payload.len();
                let mut cut = pic.to_vec();
                cut[s].payload.truncate(len - 1);
                let o = decode_outcome(&cut, &sps).unwrap();
                assert!(!o.is_verified(), "{what}: truncated segment {s}");
                assert!(o.units_decoded <= full.units_decoded, "{what}: truncated");
                assert_no_filler(&cut, &sps, has_i, &format!("{what} truncated"));

                let mut bad = pic.to_vec();
                for b in &mut bad[s].payload[len / 2..] {
                    *b = !*b;
                }
                let o = decode_outcome(&bad, &sps).unwrap();
                assert!(
                    rank(o.provenance()) <= rank(full.provenance()),
                    "{what}: corrupted"
                );
                assert_no_filler(&bad, &sps, has_i, &format!("{what} corrupted"));

                let mut missing = pic.to_vec();
                missing.remove(s);
                let o = decode_outcome(&missing, &sps).unwrap();
                assert!(!o.is_verified(), "{what}: without segment {s}");
                assert_no_filler(
                    &missing,
                    &sps,
                    has_i,
                    &format!("{what} without segment {s}"),
                );
            }
            let params: Vec<NalUnit> = pic
                .iter()
                .filter(|n| !n.header.nal_unit_type.is_vcl())
                .cloned()
                .collect();
            assert_eq!(
                frame_provenance(&params, &sps),
                Provenance::Scaffold,
                "{what}"
            );
            let qp = extract_qp_grid(&params, &sps).unwrap();
            assert!(
                qp.qp.iter().all(|&q| q == QP_MISSING),
                "{what}: QP without slices"
            );
            assert_no_filler(&params, &sps, has_i, &format!("{what} without slices"));
        }
    }
    assert!(verified >= 8, "{verified} Verified pictures");
}

/// Metamorphic: cutting a slice segment at any byte never raises the picture's provenance, and
/// cutting more never scans more CTUs.
#[test]
fn truncating_more_never_raises_provenance() {
    for name in [
        "hevc_x265_skip_wpp_sao_64x64.hevc",
        "hevc_x265_skip_corner_lossless_64x64.hevc",
        "hevc_x265_cra_poc100_64x32.hevc",
    ] {
        let (pics, sps) = pictures(name);
        for pic in pics.iter().take(12) {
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
