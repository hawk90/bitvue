bitvue_test_alloc::install!();

// The macroblocks the overlay walk decodes against FFmpeg's decode of the same pictures (#1130).
//
// `tests/fixtures/<clip>.mb` is `scripts/avc_mb_fixture.py <clip>` output: FFmpeg 9.1's
// `-debug mb_type+qp` for the macroblocks this walk decodes (the `decoded_macroblocks` dump
// below) and the macroblock after each decoded run, per picture in decode order. Every cell the
// walk decodes must be in the fixture and agree with it: the macroblock type category (FFmpeg's type and partition characters) and,
// where the walk knows it, QP_Y. Every cell the walk does not decode must be missing in the
// grids. CI needs no FFmpeg.
//
// The CAVLC (#1105) and CABAC (#1022) walks read every macroblock of every clip but the MBAFF
// one: every cell of every one of their pictures is compared with FFmpeg, and every picture must
// be Verified (`every_picture_but_mbaff_is_read_whole_and_verified`). Their syntax elements are
// compared with the reference decoder's trace in the crate's `jm_oracle_tests`. In field
// pictures (the avc_jm_cabac_*field* clips) the fixture's addresses are those of the field.
//
// Left out: avc_x264_baseline_aso_64x64 (arbitrary slice order: FFmpeg does not support ASO and
// conceals the slices it takes for lost, so its macroblocks are no reference; the walk's output
// for it is the same as for avc_x264_baseline_slices4_64x64, which is checked).

use bitvue_avc::nal::{NalUnit, NalUnitType};
use bitvue_avc::{
    extract_mb_type_grid, extract_qp_grid, frame_provenance, frames, parse_avc, Provenance, Sps,
};
use bitvue_engine::qp_heatmap::QP_MISSING;
use std::collections::BTreeMap;

const CLIPS: [&str; 43] = [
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

fn clip(name: &str) -> Vec<u8> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test_data");
    std::fs::read(root.join(name)).unwrap_or_else(|e| panic!("{name}: {e}"))
}

/// Per picture of `name` in decode order: `None` for a frame, `Some(bottom_field_flag)` for a
/// field.
fn parities(name: &str) -> Vec<Option<bool>> {
    let stream = parse_avc(&clip(name)).unwrap();
    frames::pictures(&stream)
        .iter()
        .map(|p| {
            let h = &p.first_slice(&stream).unwrap().header;
            h.field_pic_flag.then_some(h.bottom_field_flag)
        })
        .collect()
}

/// Every picture of `name` in decode order as its parameter sets followed by its slice NAL
/// units, with the SPS.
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

/// Per picture, the walk's macroblocks: (address, mb_type grid index, QP_Y if known).
fn decoded(name: &str) -> Vec<Vec<(usize, u8, Option<i16>)>> {
    let (pics, sps) = pictures(name);
    pics.iter()
        .map(|pic| {
            let (_, _, _, _, types) = extract_mb_type_grid(pic, &sps).unwrap();
            let qp = extract_qp_grid(pic, &sps).unwrap().qp;
            for (k, &q) in qp.iter().enumerate() {
                assert!(
                    q == QP_MISSING || types[k].is_some(),
                    "{name}: QP in undecoded cell {k}"
                );
            }
            types
                .iter()
                .enumerate()
                .filter_map(|(k, t)| t.map(|t| (k, t, (qp[k] != QP_MISSING).then_some(qp[k]))))
                .collect()
        })
        .collect()
}

/// One fixture cell: FFmpeg's type character, partition character, QP_Y, and whether it is the
/// macroblock after a decoded run (where the walk stopped, `+` in the fixture).
type Cell = (char, char, i16, bool);

/// `fixtures/<stem>.mb`: (picture count, per picture its cells by address).
fn fixture(text: &str) -> (usize, BTreeMap<usize, BTreeMap<usize, Cell>>) {
    let mut pictures = 0;
    let mut out = BTreeMap::new();
    for line in text.lines().filter(|l| !l.starts_with('#')) {
        let mut tok = line.split_whitespace();
        match tok.next() {
            Some("pictures") => pictures = tok.next().unwrap().parse().unwrap(),
            Some(pic) => {
                let pic: usize = pic.parse().unwrap();
                let _ffmpeg_picture_type = tok.next().unwrap();
                let mut cells = BTreeMap::new();
                for c in tok {
                    // [+]<address>[-<last address>]:<type><partition>:<QP_Y>, '.' for a blank
                    // partition.
                    let stop = c.starts_with('+');
                    let mut f = c.trim_start_matches('+').split(':');
                    let range = f.next().unwrap();
                    let (first, last) = range.split_once('-').unwrap_or((range, range));
                    let mut tp = f.next().unwrap().chars();
                    let t = tp.next().unwrap();
                    let p = tp.next().unwrap();
                    let q: i16 = f.next().unwrap().parse().unwrap();
                    for addr in first.parse::<usize>().unwrap()..=last.parse().unwrap() {
                        cells.insert(addr, (t, if p == '.' { ' ' } else { p }, q, stop));
                    }
                }
                out.insert(pic, cells);
            }
            None => {}
        }
    }
    (pictures, out)
}

/// Whether FFmpeg's characters for a macroblock fit the walk's mb_type grid index
/// (I4x4=0, I16x16=1, IPCM=2, PLuma=3, P8x8=4, BDirect=5, B16x16=6, B16x8=7, B8x16=8, B8x8=9,
/// PSkip=10, BSkip=11). FFmpeg prints 'i' for I_NxN (4x4 and 8x8), 'I' I_16x16, 'P' I_PCM,
/// 'd' B_Skip, 'D' B_Direct_16x16, 'S' P_Skip, else '>' / '<' / 'X' for the lists used, with
/// the partition '+' 8x8, '-' 16x8, '|' 8x16, ' ' 16x16.
fn same_type(index: u8, (t, p, _, _): Cell) -> bool {
    let inter = |part: &str| "><X".contains(t) && part.contains(p);
    match index {
        0 => t == 'i',
        1 => t == 'I',
        2 => t == 'P',
        3 => t == '>' && " -|".contains(p),
        4 => t == '>' && p == '+',
        5 => t == 'D',
        6 => inter(" "),
        7 => inter("-"),
        8 => inter("|"),
        9 => inter("+"),
        10 => t == 'S',
        11 => t == 'd',
        _ => false,
    }
}

macro_rules! fixtures {
    ($($name:literal),* $(,)?) => {
        [$(($name, include_str!(concat!("fixtures/", $name, ".mb")))),*]
    };
}

#[test]
fn every_decoded_macroblock_matches_ffmpeg() {
    let all = fixtures!(
        "avc_jm_cabac_444_8x8_qp6_48x32",
        "avc_jm_cabac_444_field_qp10_48x32",
        "avc_jm_cabac_i16_444_field_qp18_48x32",
        "avc_jm_cabac_i16_444_qp18_48x32",
        "avc_jm_cabac_idc1_field_48x32",
        "avc_jm_cabac_idc2_ipcm_48x32",
        "avc_test",
        "avc_x264_33x17_444",
        "avc_x264_34x18_420_10bit",
        "avc_x264_34x18_422",
        "avc_x264_baseline_slices4_64x64",
        "avc_x264_cabac_400_48x32",
        "avc_x264_cabac_422_48x32",
        "avc_x264_cabac_444_48x32",
        "avc_x264_cabac_8x8dct_96x64",
        "avc_x264_cabac_intra_64x48",
        "avc_x264_cabac_lossless_10bit_48x32",
        "avc_x264_cabac_mvjump_48x32",
        "avc_x264_cabac_pb_refs3_96x64",
        "avc_x264_cabac_qp1_10bit_48x32",
        "avc_x264_cabac_qp1_48x32",
        "avc_x264_cabac_slices3_cip_qp44_96x64",
        "avc_x264_cavlc_400_48x32",
        "avc_x264_cavlc_400_noise_intra_qp32_96x64",
        "avc_x264_cavlc_400_noise_p_qp24_96x64",
        "avc_x264_cavlc_422_48x32",
        "avc_x264_cavlc_422_noise_qp26_64x48",
        "avc_x264_cavlc_422_noise_qp36_64x48",
        "avc_x264_cavlc_444_48x32",
        "avc_x264_cavlc_8x8dct_96x64",
        "avc_x264_cavlc_desat_intra_qp44_96x64",
        "avc_x264_cavlc_gray_intra_qp36_96x64",
        "avc_x264_cavlc_gray_pb_qp44_96x64",
        "avc_x264_cavlc_intra_64x48",
        "avc_x264_cavlc_lossless_10bit_48x32",
        "avc_x264_cavlc_pb_refs3_96x64",
        "avc_x264_cavlc_qp1_10bit_48x32",
        "avc_x264_cavlc_qp1_48x32",
        "avc_x264_cavlc_slices3_cip_qp44_96x64",
        "avc_x264_mmco5_poc0_64x32",
        "avc_x264_mmco5_poc2_64x32",
        "avc_x264_slices4_mbaff_64x128",
        "sample_h264",
    );
    let mut checked = (0, 0);
    let mut wrong = Vec::new();
    for (name, (stem, text)) in CLIPS.iter().zip(all) {
        assert!(name.starts_with(stem));
        let (count, ff) = fixture(text);
        let ours = decoded(name);
        assert_eq!(ours.len(), count, "{name}: pictures");
        for (pic, mbs) in ours.iter().enumerate() {
            let empty = BTreeMap::new();
            let cells = ff.get(&pic).unwrap_or(&empty);
            let at = |addr| format!("{name} picture {pic} MB {addr}");
            for &(addr, index, qp) in mbs {
                let Some(&cell) = cells.get(&addr) else {
                    wrong.push(format!("{}: decoded, not in the fixture", at(addr)));
                    continue;
                };
                if !same_type(index, cell) {
                    wrong.push(format!("{}: walk type {index}, FFmpeg {cell:?}", at(addr)));
                } else if cell.3 {
                    // Agrees with FFmpeg, but past where the walk stopped when the fixture was
                    // made.
                    wrong.push(format!(
                        "{}: decoded past the fixture's walk (re-run scripts/avc_mb_fixture.py \
                         if the walk was extended)",
                        at(addr)
                    ));
                }
                // FFmpeg records QP 0 for I_PCM (the deblocking qPp of 8.7.2.2); the walk
                // reports QP_Y, which is QP_Y,PRED (mb_qp_delta absent, 7.4.5).
                if let Some(q) = qp.filter(|_| cell.0 != 'P') {
                    if q != cell.2 {
                        wrong.push(format!("{}: walk QP_Y {q}, FFmpeg {}", at(addr), cell.2));
                    }
                    checked.1 += 1;
                }
                checked.0 += 1;
            }
            let walked = cells.values().filter(|c| !c.3).count();
            if mbs.len() < walked {
                wrong.push(format!(
                    "{name} picture {pic}: the walk decodes {} macroblocks, it decoded {walked}",
                    mbs.len()
                ));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} differences:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
    assert_eq!(checked, (36158, 36138));
}

/// The clip of [`CLIPS`] with MBAFF pictures, which the walk does not read (Scaffold).
const MBAFF: &str = "avc_x264_slices4_mbaff_64x128.h264";

/// Every macroblock of every picture of the clips but the MBAFF one, CAVLC (#1105) and CABAC
/// (#1022), frame and field pictures, is read (so each is compared with FFmpeg in
/// `every_decoded_macroblock_matches_ffmpeg`), and every picture is Verified.
#[test]
fn every_picture_but_mbaff_is_read_whole_and_verified() {
    let mut pictures_checked = 0;
    for name in CLIPS.into_iter().filter(|&n| n != MBAFF) {
        let (pics, sps) = pictures(name);
        for (k, pic) in pics.iter().enumerate() {
            let (_, _, _, _, types) = extract_mb_type_grid(pic, &sps).unwrap();
            let missing = types.iter().filter(|t| t.is_none()).count();
            assert_eq!(missing, 0, "{name} picture {k}: macroblocks not read");
            assert_eq!(
                frame_provenance(pic, &sps),
                Provenance::Verified,
                "{name} picture {k}"
            );
            pictures_checked += 1;
        }
    }
    assert_eq!(pictures_checked, 350);
}

/// The walk's decoded macroblocks of every clip, for scripts/avc_mb_fixture.py:
/// `<clip> <picture> <address>,<address>,... <frame|top|bottom>` per picture with any
/// (addresses of a field picture in the field).
#[test]
#[ignore = "fixture generation input, run by scripts/avc_mb_fixture.py"]
fn decoded_macroblocks() {
    for name in CLIPS {
        for (pic, mbs) in decoded(name).iter().enumerate() {
            if !mbs.is_empty() {
                let addrs: Vec<String> = mbs.iter().map(|m| m.0.to_string()).collect();
                let parity = match parities(name)[pic] {
                    None => "frame",
                    Some(false) => "top",
                    Some(true) => "bottom",
                };
                println!("MB {name} {pic} {} {parity}", addrs.join(","));
            }
        }
    }
}
