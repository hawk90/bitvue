//! VPS, SPS, PPS and slice segment headers of every `test_data/hevc_*.hevc` clip against FFmpeg
//! 9.1 `trace_headers`, element by element (#1120).
//!
//! `tests/fixtures/<clip>.trace` is `scripts/hevc_trace_fixture.py <clip>` output. For every
//! header NAL unit the structure `bitvue_hevc` parsed (the parameter sets with `parse_vps` /
//! `parse_sps` / `parse_pps`, the slices as `parse_hevc` returns them) is written back by the
//! test-side writers (`common`, built from FFmpeg's syntax template): the trace must equal
//! FFmpeg's line for line (bit position, element, value), and the bytes must equal the NAL
//! unit's RBSP (for a slice segment header, the RBSP up to the end of byte_alignment()).
//!
//! `x265_clip_oracle_test.rs` checks a few derived values of some of these clips by hand.

bitvue_test_alloc::install!();

mod common;

use bitvue_hevc::{parse_hevc, parse_pps, parse_sps, vps::parse_vps, NalUnit, NalUnitType};
use common::hl::{write_pps, write_slice_header};
use common::{first_trace_difference, read_trace_fixture, write_sps, write_vps, W};
use std::collections::HashMap;

struct Clip {
    name: &'static str,
    data: &'static [u8],
    trace: &'static str,
    /// (VPS, SPS, PPS, slice segment headers) checked.
    counts: [usize; 4],
}

macro_rules! clip {
    ($name:literal, $counts:expr) => {
        Clip {
            name: $name,
            data: include_bytes!(concat!("../../../test_data/", $name, ".hevc")),
            trace: include_str!(concat!("fixtures/", $name, ".trace")),
            counts: $counts,
        }
    };
}

/// Every HEVC clip of `test_data/`. FFmpeg reports errors on two of them, neither in a header:
/// - `hevc_synthetic_pps_multilayer`: "PPS id out of range" / "Skipping invalid undecodable
///   NALU: 34" come from the decoder's probe of the multilayer PPSs; `trace_headers` reads every
///   VPS, SPS, PPS and slice header in full.
/// - `hevc_x265_slices_64x64`: the second slice segment of each picture is a header with no
///   slice data after it, so FFmpeg fails the unit ("Failed to read unit 1") after reading the
///   whole header and byte_alignment(). Those blocks are marked `failed` in the fixture and are
///   compared like the others; they are the last unit of their packet, so no unit goes untraced.
const CLIPS: [Clip; 17] = [
    clip!("hevc_synthetic_pps_multilayer", [1, 1, 3, 3]),
    clip!("hevc_synthetic_scc_headers", [1, 1, 1, 3]),
    clip!("hevc_test", [1, 1, 1, 30]),
    clip!("hevc_x265_cra_poc100_64x32", [1, 1, 1, 104]),
    clip!("hevc_x265_cra_rasl_64x32", [1, 1, 1, 9]),
    clip!("hevc_x265_hrd_vui_64x64", [1, 1, 1, 3]),
    clip!("hevc_x265_radl_64x32", [1, 1, 1, 7]),
    clip!("hevc_x265_scaling_list_64x64", [1, 1, 1, 3]),
    clip!("hevc_x265_skip_corner_lossless_64x64", [1, 1, 1, 8]),
    clip!("hevc_x265_skip_wpp_sao_64x64", [1, 1, 1, 16]),
    clip!("hevc_x265_slices_64x64", [1, 1, 1, 16]),
    clip!("hevc_x265_sps_ext_64x64", [1, 1, 1, 3]),
    clip!("hevc_x265_sps_rps_64x64", [1, 1, 1, 8]),
    clip!("hevc_x265_sps_rps_interpred_64x64", [1, 1, 1, 8]),
    clip!("hevc_x265_vps_hrd_64x64", [1, 1, 1, 3]),
    clip!("hevc_x265_weighted_pred_400_64x64", [1, 1, 1, 12]),
    clip!("hevc_x265_weighted_pred_64x64", [1, 1, 1, 12]),
];

/// A writer that starts with the NAL unit's header.
fn writer(nal: &NalUnit) -> W {
    let mut w = W::new();
    w.nal_header(
        nal.header.nal_unit_type as u8,
        nal.header.nuh_layer_id,
        nal.header.nuh_temporal_id_plus1,
    );
    w
}

fn header_and_payload(nal: &NalUnit) -> Vec<u8> {
    let mut v = writer(nal).bytes();
    v.extend_from_slice(&nal.payload);
    v
}

/// Every header NAL unit of the clip through the parsers, in stream order, against FFmpeg's
/// blocks. Returns the counts checked.
fn check_clip(clip: &Clip) -> [usize; 4] {
    let stream = parse_hevc(clip.data).unwrap_or_else(|e| panic!("{}: {e}", clip.name));
    let blocks: HashMap<usize, _> = read_trace_fixture(clip.trace)
        .into_iter()
        .map(|b| (b.nal_index, b))
        .collect();
    let slices: HashMap<usize, _> = stream.slices.iter().map(|s| (s.nal_index, s)).collect();
    let mut sps_map = HashMap::new();
    let mut pps_map = HashMap::new();
    let mut counts = [0; 4];
    for (i, nal) in stream.nal_units.iter().enumerate() {
        let ctx = format!("{} NAL {i}", clip.name);
        let t = nal.nal_type();
        let kind = match t {
            NalUnitType::VpsNut => 0,
            NalUnitType::SpsNut => 1,
            NalUnitType::PpsNut => 2,
            t if t.is_vcl() => 3,
            _ => {
                assert!(!blocks.contains_key(&i), "{ctx}: FFmpeg block on {t:?}");
                continue;
            }
        };
        let block = blocks
            .get(&i)
            .unwrap_or_else(|| panic!("{ctx}: no FFmpeg block for {t:?}"));
        assert_eq!(block.kind, ["VPS", "SPS", "PPS", "SH"][kind], "{ctx}");
        let mut w = writer(nal);
        match kind {
            0 => write_vps(
                &mut w,
                &parse_vps(&nal.payload).unwrap_or_else(|e| panic!("{ctx}: {e}")),
            ),
            1 => {
                let sps = parse_sps(&nal.payload).unwrap_or_else(|e| panic!("{ctx}: {e}"));
                write_sps(&mut w, &sps);
                sps_map.insert(sps.sps_seq_parameter_set_id, sps);
            }
            2 => {
                let pps = parse_pps(&nal.payload).unwrap_or_else(|e| panic!("{ctx}: {e}"));
                write_pps(&mut w, &pps);
                pps_map.insert(pps.pps_pic_parameter_set_id, pps);
            }
            _ => {
                let slice = slices
                    .get(&i)
                    .unwrap_or_else(|| panic!("{ctx}: parse_hevc dropped the slice"));
                let h = &slice.header;
                let pps = &pps_map[&h.slice_pic_parameter_set_id];
                let sps = &sps_map[&pps.pps_seq_parameter_set_id];
                write_slice_header(&mut w, t, sps, pps, h);
            }
        }
        if let Some(d) = first_trace_difference(&w.log, &block.lines) {
            panic!("{ctx}: {d}");
        }
        if kind == 3 {
            assert!(w.aligned(), "{ctx}");
            let end = w.bytes().len();
            assert_eq!(w.bytes()[2..], nal.payload[..end - 2], "{ctx}");
        } else {
            assert_eq!(w.bytes(), header_and_payload(nal), "{ctx}");
        }
        counts[kind] += 1;
    }
    assert_eq!(counts.iter().sum::<usize>(), blocks.len(), "{}", clip.name);
    counts
}

#[test]
fn every_header_matches_ffmpeg_trace_and_rewrites_bit_exact() {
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
