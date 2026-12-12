//! SPS of real H.266 streams against FFmpeg 9.1 `trace_headers`, element by element (#974).
//!
//! `tests/fixtures/<clip>.trace` is `scripts/vvc_trace_fixture.py <clip>` output. For every SPS
//! NAL unit the parsed [`Sps`] is written back by the test-side writer (`common::write_sps`,
//! built from FFmpeg's syntax template): its trace must equal FFmpeg's line for line (bit
//! position, element, value) and its bytes must equal the NAL unit's RBSP.

bitvue_test_alloc::install!();

mod common;

use bitvue_vvc::{parse_nal_units, parse_sps, NalUnitType, Sps};
use common::{first_trace_difference, read_trace_fixture, write_sps, W};

pub struct Clip {
    pub name: &'static str,
    pub data: &'static [u8],
    pub trace: &'static str,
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

pub const CLIPS: [Clip; 6] = [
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

fn header_and_payload(n: &bitvue_vvc::NalUnit) -> Vec<u8> {
    let mut v = vec![
        n.header.nuh_layer_id & 0x3f,
        ((n.header.nal_unit_type as u8) << 3) | n.header.nuh_temporal_id_plus1,
    ];
    v.extend_from_slice(&n.payload);
    v
}

#[test]
fn every_sps_matches_ffmpeg_trace_and_rewrites_bit_exact() {
    let mut checked = 0;
    for clip in &CLIPS {
        let units = parse_nal_units(clip.data).unwrap();
        let blocks = read_trace_fixture(clip.trace);
        let sps_blocks: Vec<_> = blocks.iter().filter(|b| b.kind == "SPS").collect();
        assert!(!sps_blocks.is_empty(), "{}", clip.name);
        for b in sps_blocks {
            let nal = &units[b.nal_index];
            assert_eq!(nal.nal_type(), NalUnitType::SpsNut, "{}", clip.name);
            let sps = parse_sps(&nal.payload)
                .unwrap_or_else(|e| panic!("{} NAL {}: {e}", clip.name, b.nal_index));
            let mut w = W::new();
            write_sps(&mut w, &sps);
            if let Some(d) = first_trace_difference(&w.log, &b.lines) {
                panic!("{} NAL {}: {d}", clip.name, b.nal_index);
            }
            assert_eq!(
                w.bytes(),
                header_and_payload(nal),
                "{} NAL {}",
                clip.name,
                b.nal_index
            );
            checked += 1;
        }
    }
    assert_eq!(checked, 2 + 1 + 1 + 1 + 1 + 1);
}

/// The values the issue (#974) found wrong, per clip, from FFmpeg's trace: size, conformance
/// window, bit depth, chroma format, CTU size and the tool flags the stream summary reports.
#[test]
fn sps_summary_values_per_clip() {
    struct Want {
        size: (u32, u32),
        display: (u32, u32),
        bit_depth: u8,
        chroma_idc: u8,
        ctu: u32,
        dual_tree: bool,
        alf: bool,
        ccalf: bool,
        lmcs: bool,
        sao: bool,
        max_sublayers_minus1: u8,
    }
    let wants = [
        Want {
            size: (64, 64),
            display: (64, 64),
            bit_depth: 10,
            chroma_idc: 1,
            ctu: 64,
            dual_tree: true,
            alf: true,
            ccalf: true,
            lmcs: false,
            sao: true,
            max_sublayers_minus1: 5,
        },
        Want {
            size: (64, 64),
            display: (64, 64),
            bit_depth: 10,
            chroma_idc: 1,
            ctu: 64,
            dual_tree: true,
            alf: true,
            ccalf: true,
            lmcs: false,
            sao: true,
            max_sublayers_minus1: 0,
        },
        Want {
            size: (64, 64),
            display: (64, 64),
            bit_depth: 8,
            chroma_idc: 0,
            ctu: 32,
            dual_tree: false,
            alf: false,
            ccalf: false,
            lmcs: true,
            sao: true,
            max_sublayers_minus1: 0,
        },
        Want {
            size: (128, 64),
            display: (128, 64),
            bit_depth: 10,
            chroma_idc: 1,
            ctu: 32,
            dual_tree: true,
            alf: true,
            ccalf: true,
            lmcs: false,
            sao: true,
            max_sublayers_minus1: 5,
        },
        Want {
            size: (72, 40),
            display: (70, 38),
            bit_depth: 8,
            chroma_idc: 1,
            ctu: 128,
            dual_tree: true,
            alf: true,
            ccalf: true,
            lmcs: false,
            sao: true,
            max_sublayers_minus1: 5,
        },
        Want {
            size: (176, 144),
            display: (176, 144),
            bit_depth: 10,
            chroma_idc: 1,
            ctu: 64,
            dual_tree: true,
            alf: true,
            ccalf: true,
            lmcs: false,
            sao: true,
            max_sublayers_minus1: 5,
        },
    ];
    for (clip, want) in CLIPS.iter().zip(wants) {
        let units = parse_nal_units(clip.data).unwrap();
        let nal = units
            .iter()
            .find(|n| n.nal_type() == NalUnitType::SpsNut)
            .unwrap();
        let sps: Sps = parse_sps(&nal.payload).unwrap();
        let got = (
            (
                sps.sps_pic_width_max_in_luma_samples,
                sps.sps_pic_height_max_in_luma_samples,
            ),
            (sps.display_width(), sps.display_height()),
            sps.bit_depth(),
            sps.sps_chroma_format_idc.idc(),
            sps.ctu_size(),
            sps.has_dual_tree_intra(),
            (
                sps.alf.alf_enabled_flag,
                sps.alf.ccalf_enabled_flag,
                sps.lmcs.lmcs_enabled_flag,
                sps.sps_sao_enabled_flag,
            ),
            sps.sps_max_sublayers_minus1,
        );
        let expected = (
            want.size,
            want.display,
            want.bit_depth,
            want.chroma_idc,
            want.ctu,
            want.dual_tree,
            (want.alf, want.ccalf, want.lmcs, want.sao),
            want.max_sublayers_minus1,
        );
        assert_eq!(got, expected, "{}", clip.name);
    }
}
