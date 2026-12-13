//! Golden digests of the whole parse output for every H.265 Annex B clip in `test_data/` (#648).
//!
//! A refactor safety net: each digest is FNV-1a 64 over the `Debug` text of one output of the
//! crate, so any change in a parsed field, a frame, a syntax tree node, an overlay grid, a CTU
//! scan or an error message changes it. The values were recorded on the code before the #648
//! function splits; they pin behaviour, not correctness (the oracle tests do that).
//!
//! Per clip:
//! - `stream`: parse_hevc (maps in key order), parse_hevc_quick, frame_count / pictures / IDR / IRAP
//! - `frames`: extract_annex_b_frames, extract_frame_at_index for every index, unit nodes
//! - `syntax`: build_syntax_tree
//! - `overlay`: QP / MV / prediction mode / partition grids for every SPS
//! - `ctu`: slice header with its data offset and scan_slice for every VCL NAL unit
//! - `nal_prefix`: parse_vps / parse_sps / parse_pps on every prefix of every parameter set
//!   payload and the slice segment header on every prefix (up to 64 bytes) of every VCL payload,
//!   errors included
//! - `stream_prefix`: everything above but the per-NAL prefixes on 16 truncations of the clip
//!
//! `GOLDEN_PRINT=1 cargo test -p bitvue-hevc --test golden_parse_output_test -- --nocapture`
//! prints the table.

use bitvue_hevc::ctu_scan::scan_slice;
use bitvue_hevc::slice::{parse_slice_segment_header, parse_slice_segment_header_with_data_offset};
use bitvue_hevc::syntax::build_syntax_tree;
use bitvue_hevc::{
    extract_annex_b_frames, extract_frame_at_index, extract_mv_grid, extract_partition_grid,
    extract_prediction_mode_grid, extract_qp_grid, hevc_frames_to_unit_nodes, parse_hevc,
    parse_hevc_quick, parse_nal_units, parse_pps, parse_sps, NalUnitType, SliceHeader,
};
use std::collections::{BTreeMap, HashMap};
use std::fmt::Write;

const CLIPS: &[&str] = &[
    "hevc_synthetic_pps_multilayer.hevc",
    "hevc_synthetic_scc_headers.hevc",
    "hevc_test.hevc",
    "hevc_x265_cra_poc100_64x32.hevc",
    "hevc_x265_cra_rasl_64x32.hevc",
    "hevc_x265_hrd_vui_64x64.hevc",
    "hevc_x265_radl_64x32.hevc",
    "hevc_x265_scaling_list_64x64.hevc",
    "hevc_x265_skip_corner_lossless_64x64.hevc",
    "hevc_x265_skip_wpp_sao_64x64.hevc",
    "hevc_x265_slices_64x64.hevc",
    "hevc_x265_sps_ext_64x64.hevc",
    "hevc_x265_sps_rps_64x64.hevc",
    "hevc_x265_sps_rps_interpred_64x64.hevc",
    "hevc_x265_vps_hrd_64x64.hevc",
    "hevc_x265_weighted_pred_400_64x64.hevc",
    "hevc_x265_weighted_pred_64x64.hevc",
    "sample_hevc.265",
];

/// (clip, aspect, digest) recorded before the #648 refactor.
const GOLDEN: &[(&str, &str, u64)] = &[
    (
        "hevc_synthetic_pps_multilayer.hevc",
        "stream",
        0x366cde2f530e617d,
    ),
    (
        "hevc_synthetic_pps_multilayer.hevc",
        "frames",
        0x7e5e28e78dcc2e29,
    ),
    (
        "hevc_synthetic_pps_multilayer.hevc",
        "syntax",
        0x74369b35dd265800,
    ),
    (
        "hevc_synthetic_pps_multilayer.hevc",
        "overlay",
        0xb95fb7dc2f53fc85,
    ),
    (
        "hevc_synthetic_pps_multilayer.hevc",
        "ctu",
        0x6e4ac728f6ec5109,
    ),
    (
        "hevc_synthetic_pps_multilayer.hevc",
        "nal_prefix",
        0x13d90e824bd6bc6d,
    ),
    (
        "hevc_synthetic_pps_multilayer.hevc",
        "stream_prefix",
        0x9b76b10d32096b88,
    ),
    (
        "hevc_synthetic_scc_headers.hevc",
        "stream",
        0x7f4c12270ea5781c,
    ),
    (
        "hevc_synthetic_scc_headers.hevc",
        "frames",
        0x110a7a86216e4035,
    ),
    (
        "hevc_synthetic_scc_headers.hevc",
        "syntax",
        0xbe7086d1b0cbc789,
    ),
    (
        "hevc_synthetic_scc_headers.hevc",
        "overlay",
        0x0621666676487a1f,
    ),
    ("hevc_synthetic_scc_headers.hevc", "ctu", 0x4901c9b645f27ca4),
    (
        "hevc_synthetic_scc_headers.hevc",
        "nal_prefix",
        0xbe4a2a35a1146934,
    ),
    (
        "hevc_synthetic_scc_headers.hevc",
        "stream_prefix",
        0xbbe13039d1584ec3,
    ),
    ("hevc_test.hevc", "stream", 0x7adbfa1683805045),
    ("hevc_test.hevc", "frames", 0xc2735e22a976f59e),
    ("hevc_test.hevc", "syntax", 0xf0ec1f5e9452e7fa),
    ("hevc_test.hevc", "overlay", 0x60bd6c48a9c82bf3),
    ("hevc_test.hevc", "ctu", 0x3b776cfd7bb962af),
    ("hevc_test.hevc", "nal_prefix", 0x4869c8061de2a28c),
    ("hevc_test.hevc", "stream_prefix", 0x828bcf699c60c914),
    (
        "hevc_x265_cra_poc100_64x32.hevc",
        "stream",
        0xef0a9a974f820217,
    ),
    (
        "hevc_x265_cra_poc100_64x32.hevc",
        "frames",
        0xac09ac5fa8f3a115,
    ),
    (
        "hevc_x265_cra_poc100_64x32.hevc",
        "syntax",
        0xdf743f808ab836bf,
    ),
    (
        "hevc_x265_cra_poc100_64x32.hevc",
        "overlay",
        0xfa4cd674c67a9fde,
    ),
    ("hevc_x265_cra_poc100_64x32.hevc", "ctu", 0x9801c7d02c3ed555),
    (
        "hevc_x265_cra_poc100_64x32.hevc",
        "nal_prefix",
        0xfbd4c11c17ed6e1c,
    ),
    (
        "hevc_x265_cra_poc100_64x32.hevc",
        "stream_prefix",
        0xae01f3efec6cc1ce,
    ),
    (
        "hevc_x265_cra_rasl_64x32.hevc",
        "stream",
        0xa01383ccaa3bbf19,
    ),
    (
        "hevc_x265_cra_rasl_64x32.hevc",
        "frames",
        0x035d364736cc8dc7,
    ),
    (
        "hevc_x265_cra_rasl_64x32.hevc",
        "syntax",
        0x33ab6156f75476ed,
    ),
    (
        "hevc_x265_cra_rasl_64x32.hevc",
        "overlay",
        0xeb866d408a39c872,
    ),
    ("hevc_x265_cra_rasl_64x32.hevc", "ctu", 0xb60c42f905addb2d),
    (
        "hevc_x265_cra_rasl_64x32.hevc",
        "nal_prefix",
        0xcc698fab1fbd86bd,
    ),
    (
        "hevc_x265_cra_rasl_64x32.hevc",
        "stream_prefix",
        0x770ca46c9bb66d39,
    ),
    ("hevc_x265_hrd_vui_64x64.hevc", "stream", 0x20455a43b861e19f),
    ("hevc_x265_hrd_vui_64x64.hevc", "frames", 0xfb3741d86f9ff17e),
    ("hevc_x265_hrd_vui_64x64.hevc", "syntax", 0x856b96fe1533d39b),
    (
        "hevc_x265_hrd_vui_64x64.hevc",
        "overlay",
        0x0db9a315d40a1518,
    ),
    ("hevc_x265_hrd_vui_64x64.hevc", "ctu", 0xed196b8c2da702fd),
    (
        "hevc_x265_hrd_vui_64x64.hevc",
        "nal_prefix",
        0xda5f2e128446a53e,
    ),
    (
        "hevc_x265_hrd_vui_64x64.hevc",
        "stream_prefix",
        0x3e9ff1095a0db419,
    ),
    ("hevc_x265_radl_64x32.hevc", "stream", 0x6647f507004a3c04),
    ("hevc_x265_radl_64x32.hevc", "frames", 0x1053ba3f3b2fe217),
    ("hevc_x265_radl_64x32.hevc", "syntax", 0x3f9f27c4bec7ea1b),
    ("hevc_x265_radl_64x32.hevc", "overlay", 0x6e23332b69006a51),
    ("hevc_x265_radl_64x32.hevc", "ctu", 0x2f2361d7091109b8),
    (
        "hevc_x265_radl_64x32.hevc",
        "nal_prefix",
        0xe213031db54fc3f9,
    ),
    (
        "hevc_x265_radl_64x32.hevc",
        "stream_prefix",
        0xdf5c9185facc78c7,
    ),
    (
        "hevc_x265_scaling_list_64x64.hevc",
        "stream",
        0x60a15d415180dc67,
    ),
    (
        "hevc_x265_scaling_list_64x64.hevc",
        "frames",
        0x6eb4236068fd08de,
    ),
    (
        "hevc_x265_scaling_list_64x64.hevc",
        "syntax",
        0xabc3996e3905fbb3,
    ),
    (
        "hevc_x265_scaling_list_64x64.hevc",
        "overlay",
        0xe9374b30c2ffc3a2,
    ),
    (
        "hevc_x265_scaling_list_64x64.hevc",
        "ctu",
        0x4f1c224a741007ef,
    ),
    (
        "hevc_x265_scaling_list_64x64.hevc",
        "nal_prefix",
        0x03be11634287879a,
    ),
    (
        "hevc_x265_scaling_list_64x64.hevc",
        "stream_prefix",
        0xe0688b879563254f,
    ),
    (
        "hevc_x265_skip_corner_lossless_64x64.hevc",
        "stream",
        0x14c519a470b98136,
    ),
    (
        "hevc_x265_skip_corner_lossless_64x64.hevc",
        "frames",
        0xc4104a62f7f7dd1c,
    ),
    (
        "hevc_x265_skip_corner_lossless_64x64.hevc",
        "syntax",
        0xaef1df864200d12f,
    ),
    (
        "hevc_x265_skip_corner_lossless_64x64.hevc",
        "overlay",
        0x733136424ce20898,
    ),
    (
        "hevc_x265_skip_corner_lossless_64x64.hevc",
        "ctu",
        0xcefda18d9bb5b2c2,
    ),
    (
        "hevc_x265_skip_corner_lossless_64x64.hevc",
        "nal_prefix",
        0xcb25dda9294c75d8,
    ),
    (
        "hevc_x265_skip_corner_lossless_64x64.hevc",
        "stream_prefix",
        0x41ed78274ef1ac5e,
    ),
    (
        "hevc_x265_skip_wpp_sao_64x64.hevc",
        "stream",
        0xc4f8ad26b0c35c7e,
    ),
    (
        "hevc_x265_skip_wpp_sao_64x64.hevc",
        "frames",
        0x57b5bbc2a2730c54,
    ),
    (
        "hevc_x265_skip_wpp_sao_64x64.hevc",
        "syntax",
        0x49137376e37ee5d8,
    ),
    (
        "hevc_x265_skip_wpp_sao_64x64.hevc",
        "overlay",
        0x44c2f5c2f087a25a,
    ),
    (
        "hevc_x265_skip_wpp_sao_64x64.hevc",
        "ctu",
        0x83d82154dc70330f,
    ),
    (
        "hevc_x265_skip_wpp_sao_64x64.hevc",
        "nal_prefix",
        0xfbea31367c7db658,
    ),
    (
        "hevc_x265_skip_wpp_sao_64x64.hevc",
        "stream_prefix",
        0x6ffdbadaa242c0d0,
    ),
    ("hevc_x265_slices_64x64.hevc", "stream", 0x57718359d89b0f26),
    ("hevc_x265_slices_64x64.hevc", "frames", 0x40e125e883255bdf),
    ("hevc_x265_slices_64x64.hevc", "syntax", 0x2552b646a89b92ea),
    ("hevc_x265_slices_64x64.hevc", "overlay", 0x7c73eac94fcb8c0f),
    ("hevc_x265_slices_64x64.hevc", "ctu", 0x8c351c429bcb4238),
    (
        "hevc_x265_slices_64x64.hevc",
        "nal_prefix",
        0xb439d48b2231859a,
    ),
    (
        "hevc_x265_slices_64x64.hevc",
        "stream_prefix",
        0xf1c7997d2fe3c772,
    ),
    ("hevc_x265_sps_ext_64x64.hevc", "stream", 0x7d8cc5fea3b13f67),
    ("hevc_x265_sps_ext_64x64.hevc", "frames", 0xf9a132f5a94425da),
    ("hevc_x265_sps_ext_64x64.hevc", "syntax", 0x52e93e967ed3a6c2),
    (
        "hevc_x265_sps_ext_64x64.hevc",
        "overlay",
        0x0db9a315d40a1518,
    ),
    ("hevc_x265_sps_ext_64x64.hevc", "ctu", 0xed196b8c2da702fd),
    (
        "hevc_x265_sps_ext_64x64.hevc",
        "nal_prefix",
        0x8d6a18a763ecf0e6,
    ),
    (
        "hevc_x265_sps_ext_64x64.hevc",
        "stream_prefix",
        0x9b717334bf7da4c3,
    ),
    ("hevc_x265_sps_rps_64x64.hevc", "stream", 0xe2be5f54e484205d),
    ("hevc_x265_sps_rps_64x64.hevc", "frames", 0x20ef9af1eca91a34),
    ("hevc_x265_sps_rps_64x64.hevc", "syntax", 0x0602a0c95771ecc0),
    (
        "hevc_x265_sps_rps_64x64.hevc",
        "overlay",
        0x4b282876a67da467,
    ),
    ("hevc_x265_sps_rps_64x64.hevc", "ctu", 0x6bd834678de489f4),
    (
        "hevc_x265_sps_rps_64x64.hevc",
        "nal_prefix",
        0x89dd750ef765c9ea,
    ),
    (
        "hevc_x265_sps_rps_64x64.hevc",
        "stream_prefix",
        0x3142eac095bb3b4a,
    ),
    (
        "hevc_x265_sps_rps_interpred_64x64.hevc",
        "stream",
        0xb4ddb153bfc0f6e7,
    ),
    (
        "hevc_x265_sps_rps_interpred_64x64.hevc",
        "frames",
        0xa6539a9d1fc2ff0a,
    ),
    (
        "hevc_x265_sps_rps_interpred_64x64.hevc",
        "syntax",
        0x8461727f0542f780,
    ),
    (
        "hevc_x265_sps_rps_interpred_64x64.hevc",
        "overlay",
        0x4b282876a67da467,
    ),
    (
        "hevc_x265_sps_rps_interpred_64x64.hevc",
        "ctu",
        0x6bd834678de489f4,
    ),
    (
        "hevc_x265_sps_rps_interpred_64x64.hevc",
        "nal_prefix",
        0x56373f55bfe3730e,
    ),
    (
        "hevc_x265_sps_rps_interpred_64x64.hevc",
        "stream_prefix",
        0x96ca80d26eecf129,
    ),
    ("hevc_x265_vps_hrd_64x64.hevc", "stream", 0xa679613f37159b91),
    ("hevc_x265_vps_hrd_64x64.hevc", "frames", 0x8fbb48ba8d15704e),
    ("hevc_x265_vps_hrd_64x64.hevc", "syntax", 0xba49202e539b5ec1),
    (
        "hevc_x265_vps_hrd_64x64.hevc",
        "overlay",
        0x0db9a315d40a1518,
    ),
    ("hevc_x265_vps_hrd_64x64.hevc", "ctu", 0xed196b8c2da702fd),
    (
        "hevc_x265_vps_hrd_64x64.hevc",
        "nal_prefix",
        0x88c194832132893d,
    ),
    (
        "hevc_x265_vps_hrd_64x64.hevc",
        "stream_prefix",
        0xeaf9ccc12a4b3713,
    ),
    (
        "hevc_x265_weighted_pred_400_64x64.hevc",
        "stream",
        0x43dc778355fc0cfe,
    ),
    (
        "hevc_x265_weighted_pred_400_64x64.hevc",
        "frames",
        0x054eecd195b2fd4d,
    ),
    (
        "hevc_x265_weighted_pred_400_64x64.hevc",
        "syntax",
        0xaeba8d3430b2dde6,
    ),
    (
        "hevc_x265_weighted_pred_400_64x64.hevc",
        "overlay",
        0xf23ce96ccba04d0e,
    ),
    (
        "hevc_x265_weighted_pred_400_64x64.hevc",
        "ctu",
        0x0d2f23ed5f9f4386,
    ),
    (
        "hevc_x265_weighted_pred_400_64x64.hevc",
        "nal_prefix",
        0x96263ee539f4c294,
    ),
    (
        "hevc_x265_weighted_pred_400_64x64.hevc",
        "stream_prefix",
        0x4c24da40616e4291,
    ),
    (
        "hevc_x265_weighted_pred_64x64.hevc",
        "stream",
        0x7e2a893e1aed01d4,
    ),
    (
        "hevc_x265_weighted_pred_64x64.hevc",
        "frames",
        0x27e0cd14e3893526,
    ),
    (
        "hevc_x265_weighted_pred_64x64.hevc",
        "syntax",
        0xa9a8542cf046e088,
    ),
    (
        "hevc_x265_weighted_pred_64x64.hevc",
        "overlay",
        0xf89095202141fe82,
    ),
    (
        "hevc_x265_weighted_pred_64x64.hevc",
        "ctu",
        0x540f9c94e2368518,
    ),
    (
        "hevc_x265_weighted_pred_64x64.hevc",
        "nal_prefix",
        0x30f42f5a0b8dbf55,
    ),
    (
        "hevc_x265_weighted_pred_64x64.hevc",
        "stream_prefix",
        0x50a435c189fc1f41,
    ),
    ("sample_hevc.265", "stream", 0x1b67b71015249762),
    ("sample_hevc.265", "frames", 0xd62f6130d9900b46),
    ("sample_hevc.265", "syntax", 0x890c6c553c9c7980),
    ("sample_hevc.265", "overlay", 0x1726d2886b5453f3),
    ("sample_hevc.265", "ctu", 0x3d8d09e5afb05890),
    ("sample_hevc.265", "nal_prefix", 0xbb0d2de27a4462ca),
    ("sample_hevc.265", "stream_prefix", 0x9cccf4f94fd57f3a),
];

/// FNV-1a 64 fed by `write!`.
struct Fnv(u64);

impl Fnv {
    fn new() -> Self {
        Fnv(0xcbf2_9ce4_8422_2325)
    }
}

impl Write for Fnv {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        for b in s.bytes() {
            self.0 ^= u64::from(b);
            self.0 = self.0.wrapping_mul(0x0000_0100_0000_01b3);
        }
        Ok(())
    }
}

fn clip(name: &str) -> Vec<u8> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test_data");
    std::fs::read(root.join(name)).unwrap_or_else(|e| panic!("{name}: {e}"))
}

fn sorted<V>(m: &HashMap<u8, V>) -> BTreeMap<u8, &V> {
    m.iter().map(|(k, v)| (*k, v)).collect()
}

fn write_stream(h: &mut Fnv, data: &[u8]) {
    match parse_hevc(data) {
        Ok(s) => {
            write!(
                h,
                "{:?}|{:?}|{:?}|{:?}|{:?}",
                s.nal_units,
                sorted(&s.vps_map),
                sorted(&s.sps_map),
                sorted(&s.pps_map),
                s.slices
            )
            .unwrap();
            let idr: Vec<usize> = s.idr_frames().iter().map(|p| p.nal_index).collect();
            let irap: Vec<usize> = s.irap_frames().iter().map(|p| p.nal_index).collect();
            write!(
                h,
                "|{}|{:?}|{:?}|{:?}|{:?}|{:?}",
                s.frame_count(),
                s.pictures(),
                idr,
                irap,
                s.dimensions(),
                s.frame_rate()
            )
            .unwrap();
        }
        Err(e) => write!(h, "Err({e:?})").unwrap(),
    }
    write!(h, "|{:?}", parse_hevc_quick(data)).unwrap();
}

fn write_frames(h: &mut Fnv, data: &[u8]) {
    match extract_annex_b_frames(data) {
        Ok(frames) => {
            write!(h, "{frames:?}").unwrap();
            for i in 0..=frames.len() {
                write!(h, "|{:?}", extract_frame_at_index(data, i)).unwrap();
            }
            write!(h, "|{:?}", hevc_frames_to_unit_nodes(&frames)).unwrap();
        }
        Err(e) => write!(h, "Err({e:?})").unwrap(),
    }
}

fn write_syntax(h: &mut Fnv, data: &[u8]) {
    let Ok(s) = parse_hevc(data) else { return };
    let mut tree = build_syntax_tree(&s);
    // build_syntax_tree shows `values().next()` of the parameter set map under every VPS / SPS /
    // PPS NAL unit: with more than one entry the pick follows HashMap order, so drop those
    // subtrees (keep the NAL unit header node) to keep the digest deterministic (#1027).
    if s.vps_map.len() > 1 || s.sps_map.len() > 1 || s.pps_map.len() > 1 {
        for list in tree.children.iter_mut().filter(|n| n.name == "NAL Units") {
            for nal in &mut list.children {
                nal.children.truncate(1);
            }
        }
    }
    write!(h, "{tree:?}").unwrap();
}

fn write_overlay(h: &mut Fnv, data: &[u8]) {
    let Ok(s) = parse_hevc(data) else { return };
    for (id, sps) in sorted(&s.sps_map) {
        write!(
            h,
            "{id}|{:?}|{:?}|{:?}|{:?}",
            extract_qp_grid(&s.nal_units, sps, 26),
            extract_mv_grid(&s.nal_units, sps),
            extract_prediction_mode_grid(&s.nal_units, sps),
            extract_partition_grid(&s.nal_units, sps)
        )
        .unwrap();
    }
}

fn write_ctu(h: &mut Fnv, data: &[u8]) {
    let Ok(s) = parse_hevc(data) else { return };
    let mut last: Option<SliceHeader> = None;
    for nal in &s.nal_units {
        let nal_type = nal.header.nal_unit_type;
        if !nal_type.is_vcl() {
            continue;
        }
        let r = parse_slice_segment_header_with_data_offset(
            &nal.payload,
            &s.sps_map,
            &s.pps_map,
            nal_type,
            last.as_ref(),
        );
        match &r {
            Ok((header, offset)) => {
                write!(h, "{offset}|").unwrap();
                let pps = s.pps_map.get(&header.slice_pic_parameter_set_id);
                let sps = pps.and_then(|p| s.sps_map.get(&p.pps_seq_parameter_set_id));
                if let (Some(sps), Some(pps)) = (sps, pps) {
                    write!(
                        h,
                        "{:?}",
                        scan_slice(sps, pps, header, &nal.payload, *offset)
                    )
                    .unwrap();
                }
                if !header.dependent_slice_segment_flag {
                    last = Some(header.clone());
                }
            }
            Err(e) => {
                write!(h, "Err({e:?})").unwrap();
                last = None;
            }
        }
        h.write_str(";").unwrap();
    }
}

fn write_nal_prefixes(h: &mut Fnv, data: &[u8]) {
    let Ok(nals) = parse_nal_units(data) else {
        return;
    };
    let mut sps_map = HashMap::new();
    let mut pps_map = HashMap::new();
    let mut last: Option<SliceHeader> = None;
    for nal in &nals {
        let p = &nal.payload;
        let nal_type = nal.header.nal_unit_type;
        match nal_type {
            NalUnitType::VpsNut => {
                for n in 0..=p.len() {
                    write!(h, "{:?}", bitvue_hevc::vps::parse_vps(&p[..n])).unwrap();
                }
            }
            NalUnitType::SpsNut => {
                for n in 0..=p.len() {
                    write!(h, "{:?}", parse_sps(&p[..n])).unwrap();
                }
                if let Ok(sps) = parse_sps(p) {
                    sps_map.insert(sps.sps_seq_parameter_set_id, sps);
                }
            }
            NalUnitType::PpsNut => {
                for n in 0..=p.len() {
                    write!(h, "{:?}", parse_pps(&p[..n])).unwrap();
                }
                if let Ok(pps) = parse_pps(p) {
                    pps_map.insert(pps.pps_pic_parameter_set_id, pps);
                }
            }
            t if t.is_vcl() => {
                for n in 0..=p.len().min(64) {
                    let r = parse_slice_segment_header(
                        &p[..n],
                        &sps_map,
                        &pps_map,
                        nal_type,
                        last.as_ref(),
                    );
                    write!(h, "{r:?}").unwrap();
                }
                match parse_slice_segment_header(p, &sps_map, &pps_map, nal_type, last.as_ref()) {
                    Ok(header) if !header.dependent_slice_segment_flag => last = Some(header),
                    Ok(_) => {}
                    Err(_) => last = None,
                }
            }
            _ => {}
        }
        h.write_str(";").unwrap();
    }
}

fn write_stream_prefixes(h: &mut Fnv, data: &[u8]) {
    for k in 1..16 {
        let cut = &data[..data.len() * k / 16];
        write_stream(h, cut);
        write_frames(h, cut);
        write_syntax(h, cut);
        write_overlay(h, cut);
        write_ctu(h, cut);
        h.write_str("#").unwrap();
    }
}

type Aspect = (&'static str, fn(&mut Fnv, &[u8]));

const ASPECTS: &[Aspect] = &[
    ("stream", write_stream),
    ("frames", write_frames),
    ("syntax", write_syntax),
    ("overlay", write_overlay),
    ("ctu", write_ctu),
    ("nal_prefix", write_nal_prefixes),
    ("stream_prefix", write_stream_prefixes),
];

fn digests() -> Vec<(&'static str, &'static str, u64)> {
    let mut out = Vec::new();
    for &name in CLIPS {
        let data = clip(name);
        for &(aspect, f) in ASPECTS {
            let mut h = Fnv::new();
            f(&mut h, &data);
            out.push((name, aspect, h.0));
        }
    }
    out
}

#[test]
fn parse_output_matches_the_recorded_digests() {
    let got = digests();
    if std::env::var_os("GOLDEN_PRINT").is_some() {
        for (clip, aspect, d) in &got {
            println!("    (\"{clip}\", \"{aspect}\", 0x{d:016x}),");
        }
    }
    let mismatches: Vec<String> = got
        .iter()
        .zip(GOLDEN.iter().chain(std::iter::repeat(&("", "", 0))))
        .filter(|(g, e)| (g.0, g.1, g.2) != (e.0, e.1, e.2))
        .map(|(g, e)| {
            format!(
                "{} {}: got 0x{:016x}, recorded 0x{:016x}",
                g.0, g.1, g.2, e.2
            )
        })
        .collect();
    assert_eq!(got.len(), GOLDEN.len(), "digest table length");
    assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
}

/// The digest is deterministic within a run (no HashMap order or address leaks into it).
#[test]
fn digests_are_stable_across_two_runs() {
    assert_eq!(digests(), digests());
}

bitvue_test_alloc::install!();
