//! PPS, picture header and slice header of real H.266 streams against FFmpeg 9.1
//! `trace_headers`, element by element (#975).
//!
//! For every PPS and slice NAL unit the parsed structure is written back by the test-side
//! writers (`common::hl`, after FFmpeg's syntax template): the trace must equal FFmpeg's line
//! for line (bit position, element, value), the bytes must equal the RBSP up to
//! `slice_data()`, and `slice_data_byte_offset` must be where FFmpeg's `byte_alignment()` ends.

bitvue_test_alloc::install!();

mod common;

use bitvue_vvc::slice::{ParameterSets, PictureHeader, SliceType};
use bitvue_vvc::{
    parse_nal_units, parse_picture_header, parse_pps, parse_slice_header, parse_sps, NalUnitType,
};
use common::hl::{tile_sizes, write_pps, write_slice_header};
use common::{first_trace_difference, read_trace_fixture, W};

struct Clip {
    name: &'static str,
    data: &'static [u8],
    trace: &'static str,
}

macro_rules! clip {
    ($dir:literal, $name:literal) => {
        Clip {
            name: $name,
            data: include_bytes!(concat!($dir, $name, ".266")),
            trace: include_str!(concat!("fixtures/", $name, ".trace")),
        }
    };
}

const CLIPS: [Clip; 6] = [
    clip!("../../../test_data/", "vvc_vvenc_64x64_cra_rasl"),
    clip!("../../../test_data/", "vvc_vvenc_64x64_lowdelay"),
    clip!("../../../test_data/", "vvc_vvenc_64x64_mono8_ctu32_lmcs"),
    clip!("../../../test_data/", "vvc_vvenc_128x64_tiles_wpp"),
    clip!(
        "../../../test_data/",
        "vvc_vvenc_70x38_confwin_hrd_vui_ctu128"
    ),
    clip!(
        "../../bitvue-decode/tests/fixtures/vvc/",
        "sample_176x144_9f_10bit"
    ),
];

/// Every SPS, PPS and slice of a clip through the parsers, in stream order, with the
/// writer's trace and bytes compared against FFmpeg's blocks. Returns the parsed slices.
fn check_clip(clip: &Clip) -> Vec<(NalUnitType, bitvue_vvc::SliceHeader)> {
    let units = parse_nal_units(clip.data).unwrap();
    let blocks = read_trace_fixture(clip.trace);
    let mut ps = ParameterSets::default();
    let mut ph: Option<PictureHeader> = None;
    let mut slices = Vec::new();
    for (i, nal) in units.iter().enumerate() {
        let block = blocks.iter().find(|b| b.nal_index == i);
        let ctx = format!("{} NAL {i}", clip.name);
        match nal.nal_type() {
            NalUnitType::SpsNut => {
                let s = parse_sps(&nal.payload).unwrap();
                ps.sps.insert(s.sps_seq_parameter_set_id, s);
            }
            NalUnitType::PpsNut => {
                let p = parse_pps(&nal.payload).unwrap_or_else(|e| panic!("{ctx}: {e}"));
                let mut w = W::new();
                write_pps(&mut w, &p);
                let block = block.unwrap_or_else(|| panic!("{ctx}: no FFmpeg PPS block"));
                assert_eq!(block.kind, "PPS");
                if let Some(d) = first_trace_difference(&w.log, &block.lines) {
                    panic!("{ctx}: {d}");
                }
                assert_eq!(w.bytes()[2..], nal.payload[..], "{ctx}");
                ps.pps.insert(p.pps_pic_parameter_set_id, p);
            }
            NalUnitType::PhNut => {
                ph = Some(parse_picture_header(&nal.payload, &ps).unwrap());
            }
            t if t.is_vcl() => {
                let s = parse_slice_header(&nal.payload, t, ph.as_ref(), &ps)
                    .unwrap_or_else(|e| panic!("{ctx}: {e}"));
                let ph_ref = s.picture_header(ph.as_ref()).unwrap().clone();
                let (sps, pps) = ps.active(ph_ref.ph_pic_parameter_set_id).unwrap();
                let tiles = pps.tile_layout(sps);
                let num_tiles = if pps.pps_no_pic_partition_flag {
                    1
                } else {
                    let ctb = 1 << (pps.pps_log2_ctu_size_minus5.unwrap() + 5);
                    (tile_sizes(
                        &pps.pps_tile_column_width_minus1,
                        pps.pps_pic_width_in_luma_samples.div_ceil(ctb),
                    )
                    .len()
                        * tile_sizes(
                            &pps.pps_tile_row_height_minus1,
                            pps.pps_pic_height_in_luma_samples.div_ceil(ctb),
                        )
                        .len()) as u32
                };
                assert_eq!(num_tiles, tiles.num_tiles_in_pic(), "{ctx}");
                let num_slices_in_subpic = if pps.pps_rect_slice_flag {
                    if pps.pps_single_slice_per_subpic_flag {
                        1
                    } else {
                        pps.pps_num_slices_in_pic_minus1 + 1
                    }
                } else {
                    0
                };
                let mut w = W::new();
                w.nal_header(t as u8, nal.header.nuh_temporal_id_plus1);
                write_slice_header(
                    &mut w,
                    t as u8,
                    sps,
                    pps,
                    ph.as_ref(),
                    &s,
                    num_slices_in_subpic,
                    num_tiles,
                );
                let block = block.unwrap_or_else(|| panic!("{ctx}: no FFmpeg SH block"));
                assert_eq!(block.kind, "SH");
                if let Some(d) = first_trace_difference(&w.log, &block.lines) {
                    panic!("{ctx}: {d}");
                }
                let end = block.lines.last().unwrap().0 + 1;
                assert_eq!(end % 8, 0, "{ctx}");
                assert_eq!(s.slice_data_byte_offset as u64, end / 8 - 2, "{ctx}");
                assert_eq!(
                    w.bytes()[2..],
                    nal.payload[..s.slice_data_byte_offset],
                    "{ctx}"
                );
                slices.push((t, s));
            }
            _ => {}
        }
    }
    slices
}

#[test]
fn every_pps_and_slice_header_matches_ffmpeg_trace() {
    let mut n = 0;
    for clip in &CLIPS {
        n += check_clip(clip).len();
    }
    assert_eq!(n, 34 + 10 + 4 + 4 + 6 + 9);
}

/// Values the overlay takes from the slice header (#975): slice type from `sh_slice_type`
/// (not the NAL unit type), SliceQpY, the slice's CTBs and its entry points.
#[test]
fn slice_values_per_clip() {
    // lowdelay: IDR_N_LP then TRAIL slices that are B slices (vvenc low delay B).
    let s = check_clip(&CLIPS[1]);
    assert_eq!(s[0].0, NalUnitType::IdrNLp);
    assert_eq!(s[0].1.sh_slice_type, SliceType::I);
    assert!(s[1..]
        .iter()
        .all(|(t, h)| *t == NalUnitType::TrailNut && h.sh_slice_type == SliceType::B));
    for (_, h) in &s {
        assert_eq!(h.ctb_addrs(), vec![0], "64x64 CTU 64: one CTB");
        assert_eq!(h.num_entry_points, 0);
    }
    // tiles + WPP: 4x2 CTBs in 2x2 tiles of 2x1 CTBs (pps_tile_row_height_minus1[0] 0 repeats),
    // one rectangular slice over all of them: an entry point at each new tile, 3.
    let s = check_clip(&CLIPS[3]);
    for (_, h) in &s {
        assert_eq!(h.ctb_addrs(), (0..8).collect::<Vec<_>>());
        assert_eq!(h.ctb_rects.len(), 4);
        assert_eq!(h.num_entry_points, 3);
        assert_eq!(h.sh_entry_point_offset_minus1.len(), 3);
        assert_eq!(h.slice_qp_y, 26 + h.sh_qp_delta, "pps_init_qp_minus26 0");
    }
    // 70x38 with CTU 128: one CTB.
    let s = check_clip(&CLIPS[4]);
    assert!(s.iter().all(|(_, h)| h.ctb_addrs() == vec![0]));
    // Every slice type of the random-access clip comes from sh_slice_type: the CRA and IDR
    // slices are I, the others B.
    let s = check_clip(&CLIPS[0]);
    for (t, h) in &s {
        assert_eq!(h.sh_slice_type == SliceType::I, t.is_irap(), "{t:?}");
    }
}
