//! SPS, PPS and slice headers of every H.264 clip in test_data against FFmpeg 9.1
//! `trace_headers`, element by element (#1119).
//!
//! `tests/fixtures/<clip>.trace` is `scripts/avc_trace_fixture.py <clip>` output. Every SPS and
//! PPS NAL unit goes through `parse_sps` / `parse_pps` and every slice through `parse_avc` (the
//! sidecar's path); the test-side writers (`common`, after FFmpeg's syntax template) write the
//! parsed structures back. Their trace must equal FFmpeg's line for line (bit position, element,
//! value) and their bits must equal the NAL unit's RBSP: all of it for a parameter set, up to
//! the end of slice_header() (and FFmpeg's cabac_alignment_one_bit) for a slice, where
//! `parse_slice_header_reader` must also stop.
//!
//! `avc_x264_baseline_aso_64x64` (arbitrary slice order) makes FFmpeg's decoder report missing
//! references, but its trace is complete: the same elements as `avc_x264_baseline_slices4_64x64`.

bitvue_test_alloc::install!();

mod common;

use bitvue_avc::slice::parse_slice_header_reader;
use bitvue_avc::{
    parse_avc, parse_nal_units, parse_pps, parse_sps, BitReader, NalUnit, NalUnitType, Pps, Sps,
};
use common::{
    bits_of, first_trace_difference, read_trace_fixture, write_pps, write_slice_header, write_sps,
    W,
};
use std::collections::HashMap;

struct Clip {
    name: &'static str,
    data: &'static [u8],
    trace: &'static str,
    /// SPS, PPS and slice NAL units FFmpeg traced.
    counts: (usize, usize, usize),
}

macro_rules! clip {
    ($name:literal, $counts:expr) => {
        Clip {
            name: $name,
            data: include_bytes!(concat!("../../../test_data/", $name, ".h264")),
            trace: include_str!(concat!("fixtures/", $name, ".trace")),
            counts: $counts,
        }
    };
}

const CLIPS: [Clip; 9] = [
    clip!("avc_test", (1, 1, 30)),
    clip!("avc_x264_33x17_444", (1, 1, 3)),
    clip!("avc_x264_34x18_420_10bit", (1, 1, 3)),
    clip!("avc_x264_34x18_422", (1, 1, 3)),
    clip!("avc_x264_baseline_aso_64x64", (2, 2, 32)),
    clip!("avc_x264_baseline_slices4_64x64", (2, 2, 32)),
    clip!("avc_x264_mmco5_poc0_64x32", (1, 1, 60)),
    clip!("avc_x264_mmco5_poc2_64x32", (1, 1, 30)),
    clip!("avc_x264_slices4_mbaff_64x128", (1, 1, 48)),
];

/// The NAL unit as FFmpeg traces it: header byte, then the RBSP.
fn nal_bytes(n: &NalUnit) -> Vec<u8> {
    let mut v = vec![(n.header.nal_ref_idc << 5) | n.header.nal_unit_type as u8];
    v.extend_from_slice(&n.payload);
    v
}

/// Every SPS, PPS and slice NAL unit of `clip` checked against its FFmpeg block. Returns the
/// numbers of SPS, PPS and slice headers checked.
fn check_clip(clip: &Clip) -> (usize, usize, usize) {
    let units = parse_nal_units(clip.data).unwrap();
    let stream = parse_avc(clip.data).unwrap();
    let blocks = read_trace_fixture(clip.trace);
    let mut sps_map: HashMap<u8, Sps> = HashMap::new();
    let mut pps_map: HashMap<u8, Pps> = HashMap::new();
    let mut counts = (0, 0, 0);
    let mut traced = 0;
    for (i, nal) in units.iter().enumerate() {
        let ctx = format!("{} NAL {i}", clip.name);
        let block = blocks.iter().find(|b| b.nal_index == i);
        let ref_idc = nal.header.nal_ref_idc;
        let mut w = W::new();
        // For a slice: where the writer's and the parser's slice_header() end.
        let mut header_end = None;
        match nal.nal_type() {
            NalUnitType::Sps => {
                let s = parse_sps(&nal.payload).unwrap_or_else(|e| panic!("{ctx}: {e}"));
                write_sps(&mut w, ref_idc, &s);
                sps_map.insert(s.seq_parameter_set_id, s);
                counts.0 += 1;
            }
            NalUnitType::Pps => {
                let p = parse_pps(&nal.payload).unwrap_or_else(|e| panic!("{ctx}: {e}"));
                write_pps(&mut w, ref_idc, &p);
                pps_map.insert(p.pic_parameter_set_id, p);
                counts.1 += 1;
            }
            t @ (NalUnitType::NonIdrSlice | NalUnitType::IdrSlice) => {
                let parsed = stream
                    .slices
                    .iter()
                    .find(|s| s.nal_index == i)
                    .unwrap_or_else(|| panic!("{ctx}: parse_avc kept no slice"));
                let h = &parsed.header;
                let pps = &pps_map[&h.pic_parameter_set_id];
                let sps = &sps_map[&pps.seq_parameter_set_id];
                let end = write_slice_header(&mut w, ref_idc, t, sps, pps, h);
                // The reader the overlay walker continues from stops where slice_header() ends.
                let mut r = BitReader::new(&nal.payload);
                let again = parse_slice_header_reader(&mut r, &sps_map, &pps_map, t, ref_idc)
                    .unwrap_or_else(|e| panic!("{ctx}: {e}"));
                assert_eq!(format!("{again:?}"), format!("{h:?}"), "{ctx}");
                header_end = Some((end, r.bit_position() as u64 + 8));
                counts.2 += 1;
            }
            _ => {
                assert!(
                    block.is_none(),
                    "{ctx}: FFmpeg traced a {}",
                    block.unwrap().kind
                );
                continue;
            }
        }
        let block = block.unwrap_or_else(|| panic!("{ctx}: no FFmpeg block"));
        traced += 1;
        if let Some(d) = first_trace_difference(&w.log, &block.lines) {
            panic!("{ctx} ({}): {d}", block.kind);
        }
        if let Some((written, parsed)) = header_end {
            assert_eq!(parsed, written, "{ctx}: parser's slice_header() end");
        }
        let rbsp = nal_bytes(nal);
        if block.kind == "SH" {
            assert_eq!(w.bits, bits_of(&rbsp, w.bits.len()), "{ctx}: bits");
        } else {
            assert_eq!(w.bytes(), rbsp, "{ctx}: bytes");
        }
    }
    assert_eq!(traced, blocks.len(), "{}: every FFmpeg block", clip.name);
    // parse_avc keeps the last SPS / PPS of each id: the ones checked last here.
    for (id, s) in &stream.sps_map {
        assert_eq!(
            format!("{s:?}"),
            format!("{:?}", sps_map[id]),
            "{}",
            clip.name
        );
    }
    for (id, p) in &stream.pps_map {
        assert_eq!(
            format!("{p:?}"),
            format!("{:?}", pps_map[id]),
            "{}",
            clip.name
        );
    }
    counts
}

#[test]
fn every_header_of_every_clip_matches_ffmpeg_trace() {
    let mut failures = Vec::new();
    for clip in &CLIPS {
        match std::panic::catch_unwind(|| check_clip(clip)) {
            Ok(counts) => assert_eq!(counts, clip.counts, "{}", clip.name),
            Err(e) => failures.push(format!(
                "{}: {}",
                clip.name,
                e.downcast_ref::<String>()
                    .cloned()
                    .or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string()))
                    .unwrap_or_default()
            )),
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
