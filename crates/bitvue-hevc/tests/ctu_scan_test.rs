//! Slice segment data start (#923) and the CTU walk of whole slice segments (#1137).
//!
//! - Oracle: the byte after byte_alignment() of every slice segment header equals the position
//!   FFmpeg 9.1 reports (`ffmpeg -i <clip> -c copy -bsf:v trace_headers -f null -`, last
//!   alignment_bit_equal_to_* + 1, minus the 2-byte NAL unit header). The element-level oracle
//!   of the walk is the reference decoder trace (`src/ctu_scan/hm_oracle_tests.rs`).
//! - Ground truth by construction: a static picture (x265 CSV: 100 % skip in every P/B frame) is
//!   all skip, and every slice ends with end_of_slice_segment_flag 1 and exact trailing bits; in
//!   the lossless clip only the last 16x16 CTU changes, so CTUs 0..15 are skipped and CTU 15 is
//!   not.
//! - Regression: the old start (two bytes into the header) does not parse.
//! - Error injection: truncation at every byte and random bit flips never panic.
//!
//! Clip commands and SHA-256: `test_data/README.md`.

use bitvue_hevc::ctu_scan::{scan_slice, walk_picture, CuPred, ScanError, Segment, SliceScan};
use bitvue_hevc::slice::parse_slice_segment_header_with_data_offset;
use bitvue_hevc::{
    extract_prediction_mode_grid, parse_hevc, parse_nal_units, HevcStream, NalUnit, SliceHeader,
    SliceType,
};
use proptest::prelude::*;

fn clip(name: &str) -> Vec<u8> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test_data");
    std::fs::read(root.join(name)).unwrap_or_else(|e| panic!("{name}: {e}"))
}

const STATIC: &str = "hevc_x265_skip_wpp_sao_64x64.hevc";
const CORNER: &str = "hevc_x265_skip_corner_lossless_64x64.hevc";

struct Clip {
    stream: HevcStream,
    nals: Vec<NalUnit>,
}

fn load(name: &str) -> Clip {
    let data = clip(name);
    Clip {
        stream: parse_hevc(&data).unwrap(),
        nals: parse_nal_units(&data).unwrap(),
    }
}

impl Clip {
    fn slices(&self) -> impl Iterator<Item = &NalUnit> {
        self.nals.iter().filter(|n| n.is_vcl())
    }

    fn header(&self, nal: &NalUnit) -> (SliceHeader, usize) {
        parse_slice_segment_header_with_data_offset(
            &nal.payload,
            &self.stream.sps_map,
            &self.stream.pps_map,
            nal.header.nal_unit_type,
            None,
        )
        .unwrap()
    }

    fn scan_at(&self, nal: &NalUnit, data: &[u8], offset: usize) -> Result<SliceScan, ScanError> {
        let (h, _) = self.header(nal);
        let pps = &self.stream.pps_map[&h.slice_pic_parameter_set_id];
        let sps = &self.stream.sps_map[&pps.pps_seq_parameter_set_id];
        scan_slice(sps, pps, &h, data, offset)
    }

    fn scan(&self, nal: &NalUnit) -> Result<SliceScan, ScanError> {
        let (_, off) = self.header(nal);
        self.scan_at(nal, &nal.payload, off)
    }
}

/// Every picture of the clip walked with its slice segments and their entry points: per
/// picture, the coding units' prediction ('S' skip, 'I' intra, 'P' inter) by CTU, and whether
/// every segment ended where the spec says.
fn walk_pictures(c: &Clip) -> Vec<(Vec<String>, bool)> {
    let mut out = Vec::new();
    let mut pic: Vec<&NalUnit> = Vec::new();
    let slices: Vec<&NalUnit> = c.slices().collect();
    for (k, nal) in slices.iter().enumerate() {
        pic.push(nal);
        let last = slices.get(k + 1).is_none_or(|n| n.payload[0] & 0x80 != 0);
        if !last {
            continue;
        }
        let headers: Vec<(SliceHeader, usize)> = pic.iter().map(|n| c.header(n)).collect();
        let pps = &c.stream.pps_map[&headers[0].0.slice_pic_parameter_set_id];
        let sps = &c.stream.sps_map[&pps.pps_seq_parameter_set_id];
        let segments: Vec<Segment> = pic
            .iter()
            .zip(&headers)
            .map(|(n, (h, off))| Segment {
                header: h,
                pps,
                data: &n.payload,
                raw: Some(&n.raw_payload),
                data_offset: *off,
            })
            .collect();
        let walk = walk_picture(sps, &segments, false);
        let ctb = 16;
        let mut ctus = vec![String::new(); 16];
        for cu in &walk.cus {
            let addr = (cu.y / ctb * 4 + cu.x / ctb) as usize;
            ctus[addr].push(match cu.pred {
                CuPred::Skip => 'S',
                CuPred::Intra => 'I',
                CuPred::Inter => 'P',
            });
        }
        let ok = walk.segments.iter().all(|s| s.result.is_ok()) && walk.decoded.iter().all(|&d| d);
        out.push((ctus, ok));
        pic.clear();
    }
    out
}

#[test]
fn data_offsets_match_ffmpeg() {
    for (name, want) in [
        (
            STATIC,
            &[5, 5, 8, 8, 7, 7, 7, 8, 10, 10, 8, 9, 8, 8, 10, 10][..],
        ),
        (CORNER, &[3, 7, 8, 9, 9, 9, 9, 9][..]),
    ] {
        let c = load(name);
        let got: Vec<usize> = c.slices().map(|n| c.header(n).1).collect();
        assert_eq!(got, want, "{name}");
    }
}

#[test]
fn static_clip_with_wpp_sao_two_slices_is_all_skip() {
    let c = load(STATIC);
    let mut seen = Vec::new();
    for nal in c.slices() {
        let (h, _) = c.header(nal);
        let scan = c.scan(nal).unwrap();
        // 16x16 CTUs, 4 per row, two slices of two WPP rows each
        assert_eq!(scan.first_ctb, h.slice_segment_address);
        assert_eq!(
            (scan.ctus, scan.reached_end),
            (8, true),
            "{:?}",
            h.slice_type
        );
        seen.push((h.slice_type, h.slice_segment_address));
    }
    assert_eq!(seen.len(), 16);
    assert!(seen.contains(&(SliceType::B, 8)) && seen.contains(&(SliceType::P, 8)));
    let pictures = walk_pictures(&c);
    assert_eq!(pictures.len(), 8);
    for (k, (ctus, ok)) in pictures.iter().enumerate() {
        assert!(ok, "picture {k}");
        if k > 0 {
            assert!(
                ctus.iter()
                    .all(|c| !c.is_empty() && c.chars().all(|p| p == 'S')),
                "{k}"
            );
        }
    }
}

#[test]
fn lossless_clip_skips_all_but_the_changing_ctu() {
    let c = load(CORNER);
    let pictures = walk_pictures(&c);
    assert_eq!(pictures.len(), 8);
    assert!(pictures.iter().all(|(_, ok)| *ok));
    let changed: Vec<bool> = pictures[1..]
        .iter()
        .map(|(ctus, _)| {
            assert!(ctus[..15].iter().all(|c| c == "S"));
            ctus[15] != "S"
        })
        .collect();
    assert_eq!(changed, [true, true, true, true, true, false, true]);
    assert!(pictures[0].0.iter().all(|c| c.chars().all(|p| p == 'I')));
    let pps = c.stream.pps_map.values().next().unwrap();
    assert!(pps.transquant_bypass_enabled_flag);
}

#[test]
fn old_start_two_bytes_into_the_header_does_not_parse() {
    for name in [STATIC, CORNER] {
        let c = load(name);
        for nal in c.slices() {
            let good = c.scan(nal).unwrap();
            let old = c.scan_at(nal, &nal.payload, 2);
            assert!(
                !matches!(&old, Ok(s) if s == &good),
                "{name}: offset 2 gave the same scan"
            );
        }
    }
}

#[test]
fn prediction_mode_grid_follows_the_scan() {
    let c = load(CORNER);
    let sps = c.stream.sps_map.values().next().unwrap();
    // parameter sets + the second picture (first P)
    let mut nals: Vec<NalUnit> = c.nals.iter().filter(|n| !n.is_vcl()).cloned().collect();
    nals.push(c.slices().nth(1).unwrap().clone());
    let (w, h, bw, bh, modes) = extract_prediction_mode_grid(&nals, sps).unwrap();
    assert_eq!((w, h, bw, bh), (64, 64, 16, 16));
    let mut want = vec![Some(2u8); 15];
    want.push(Some(1));
    assert_eq!(modes, want);

    // first picture: I slice, all Intra
    let mut nals: Vec<NalUnit> = c.nals.iter().filter(|n| !n.is_vcl()).cloned().collect();
    nals.push(c.slices().next().unwrap().clone());
    let modes = extract_prediction_mode_grid(&nals, sps).unwrap().4;
    assert_eq!(modes, vec![Some(0u8); 16]);
}

#[test]
fn two_slice_picture_fills_the_grid_from_both_segments() {
    let c = load(STATIC);
    let sps = c.stream.sps_map.values().next().unwrap();
    let mut nals: Vec<NalUnit> = c.nals.iter().filter(|n| !n.is_vcl()).cloned().collect();
    nals.extend(c.slices().skip(2).take(2).cloned());
    let modes = extract_prediction_mode_grid(&nals, sps).unwrap().4;
    assert_eq!(modes, vec![Some(2u8); 16]);
}

#[test]
fn offset_at_or_past_the_end_is_a_desync() {
    let c = load(STATIC);
    let nal = c.slices().nth(2).unwrap();
    for off in [nal.payload.len(), nal.payload.len() + 5] {
        assert!(matches!(
            c.scan_at(nal, &nal.payload, off),
            Err(ScanError::Desync(_))
        ));
    }
}

#[test]
fn slice_address_past_the_picture_is_a_desync() {
    let c = load(STATIC);
    let nal = c.slices().nth(2).unwrap();
    let (mut h, off) = c.header(nal);
    let pps = &c.stream.pps_map[&h.slice_pic_parameter_set_id];
    let sps = &c.stream.sps_map[&pps.pps_seq_parameter_set_id];
    h.slice_segment_address = 16;
    assert!(matches!(
        scan_slice(sps, pps, &h, &nal.payload, off),
        Err(ScanError::Desync(_))
    ));
    // the last CTB: one skip CTU, then the slice would have to end
    h.slice_segment_address = 15;
    let r = scan_slice(sps, pps, &h, &nal.payload, off);
    assert!(
        matches!(&r, Err(ScanError::Desync(_))) || r.as_ref().is_ok_and(|s| s.ctus == 1),
        "{r:?}"
    );
}

/// A dependent slice segment on its own has no slice to take its contexts and fields from; a
/// PPS with tiles but no tile layout (hand-built) has no tiles to walk.
#[test]
fn dependent_segments_alone_and_tiles_without_a_layout_are_not_walked() {
    let c = load(STATIC);
    let nal = c.slices().nth(2).unwrap();
    let (mut h, off) = c.header(nal);
    let mut pps = c.stream.pps_map[&h.slice_pic_parameter_set_id].clone();
    let sps = &c.stream.sps_map[&pps.pps_seq_parameter_set_id];
    h.dependent_slice_segment_flag = true;
    assert_eq!(
        scan_slice(sps, &pps, &h, &nal.payload, off),
        Err(ScanError::Unsupported(
            "dependent slice segment whose slice was not walked"
        ))
    );
    h.dependent_slice_segment_flag = false;
    pps.tiles_enabled_flag = true;
    assert_eq!(
        scan_slice(sps, &pps, &h, &nal.payload, off),
        Err(ScanError::Unsupported("tiles without a tile layout"))
    );
}

#[test]
fn cabac_init_flag_swaps_the_tables() {
    // With the wrong initType the same bits decode to something else (or nothing).
    let c = load(STATIC);
    for nal in c
        .slices()
        .filter(|n| c.header(n).0.slice_type != SliceType::I)
    {
        let (mut h, off) = c.header(nal);
        let pps = &c.stream.pps_map[&h.slice_pic_parameter_set_id];
        let sps = &c.stream.sps_map[&pps.pps_seq_parameter_set_id];
        let good = scan_slice(sps, pps, &h, &nal.payload, off).unwrap();
        h.cabac_init_flag = !h.cabac_init_flag;
        let swapped = scan_slice(sps, pps, &h, &nal.payload, off);
        assert!(!matches!(&swapped, Ok(s) if s == &good));
    }
}

#[test]
fn truncation_at_every_byte_never_reaches_the_end() {
    for name in [STATIC, CORNER] {
        let c = load(name);
        for nal in c.slices() {
            let (_, off) = c.header(nal);
            let full = c.scan(nal).unwrap();
            for len in 0..nal.payload.len() {
                let cut = &nal.payload[..len];
                match c.scan_at(nal, cut, off) {
                    Err(_) => {}
                    Ok(s) => assert!(
                        !s.reached_end || s == full,
                        "{name}: {len} of {} bytes reached the end",
                        nal.payload.len()
                    ),
                }
            }
            // and the header parse itself on truncated data errors instead of panicking
            let c2 = &c;
            for len in 0..off {
                let _ = parse_slice_segment_header_with_data_offset(
                    &nal.payload[..len],
                    &c2.stream.sps_map,
                    &c2.stream.pps_map,
                    nal.header.nal_unit_type,
                    None,
                );
            }
        }
    }
}

#[test]
fn header_with_a_zero_alignment_bit_is_rejected() {
    let c = load(STATIC);
    let nal = c.slices().nth(2).unwrap();
    let (_, off) = c.header(nal);
    // byte_alignment() ends the header: its alignment_bit_equal_to_one is the lowest set bit of
    // the last header byte, the zero bits after it fill the byte
    let mut bad = nal.payload.clone();
    let last = bad[off - 1];
    assert_ne!(last, 0);
    bad[off - 1] = last & !(1u8 << last.trailing_zeros());
    assert!(parse_slice_segment_header_with_data_offset(
        &bad,
        &c.stream.sps_map,
        &c.stream.pps_map,
        nal.header.nal_unit_type,
        None
    )
    .is_err());
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(300))]

    #[test]
    fn bit_flips_in_slice_data_never_panic(pick in 0usize..14, flips in prop::collection::vec((any::<usize>(), 0u8..8), 1..6)) {
        let c = load(if pick % 2 == 0 { STATIC } else { CORNER });
        let nal = c.slices().nth(pick % 8).unwrap();
        let (_, off) = c.header(nal);
        let mut data = nal.payload.clone();
        for (i, b) in flips {
            let i = off + i % (data.len() - off);
            data[i] ^= 1 << b;
        }
        if let Ok(s) = c.scan_at(nal, &data, off) {
            prop_assert!(s.ctus >= 1);
            prop_assert!(s.ctus <= 16);
        }
    }
}

bitvue_test_alloc::install!();
