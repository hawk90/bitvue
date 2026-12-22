//! Golden digests of the whole parse output for every H.265 Annex B clip in `test_data/` (#648).
//!
//! A refactor safety net: each digest is FNV-1a 64 over the `Debug` text of one output of the
//! crate, so any change in a parsed field, a frame, a syntax tree node, an overlay grid, a CTU
//! scan or an error message changes it. The values were recorded on the code before the #648
//! function splits; they pin behaviour, not correctness (the oracle tests do that).
//! Re-recorded for #1130: `overlay` is per picture with its decode outcome, the grids no longer
//! fill CTUs the scan did not read, unit nodes' MV grids (`frames`) follow, and the scan reads
//! rangeTabLPS rows 41 and 42 right (`ctu` of hevc_test and sample_hevc).
//! Re-recorded for #1137 (the CTU walk of whole slice segments). The `GOLDEN_DUMP` text of the
//! old and new code was compared record by record; every difference is in `ctu`, `overlay` and
//! `stream_prefix` (which repeats them on truncated clips) and falls in one of these categories:
//!
//! | Category | Records |
//! |---|---|
//! | `ctu` Debug form: `SliceScan.ctus` is a CTU count, not a list of skip / stop results | every Ok |
//! | `ctu` P/B segments the old scan stopped in at the first coded CU, now walked to their end | 139 |
//! | `ctu` I slices (not scanned before) walked to their end | 21 |
//! | `ctu` desyncs of the old scan now walked to their end (transIdxLps, see below): end_of_subset_one_bit 0 (hevc_test 1, sample_hevc 1: #1134), end_of_slice_segment_flag 0 at the last CTB (hevc_test 1, weighted_pred 4), data ran out (hevc_test 1) | 8 |
//! | `ctu` segments with palette mode, the current picture as a reference or ACT (sps_ext 3, the synthetic SCC / multilayer header clips 5) now Unsupported | 8 |
//! | `ctu` the synthetic multilayer clip's I slice (4 bytes of filler as slice data) now a desync | 1 |
//! | `ctu` `hevc_x265_slices_64x64`: first segments that do not end where the next one starts (the reference decoder stops in them too) and the second segments, which have no slice data: desyncs, partly with a new text | 13 |
//! | `overlay` cells of CTUs the walk finished that the old scan did not read: QP / prediction mode / MV block mode | 2021 / 1857 / 24832 |
//! | `overlay` cells that had a value inferred from the slice header (SliceQpY, Intra of an I slice) or read from the Unsupported segments above, now missing (CTU not walked): QP / prediction mode / MV block mode | 8 / 15 / 129 |
//! | `overlay` cells whose value changed (QP 8, prediction mode 37, MV block mode 198), in hevc_test, sample_hevc, sps_rps(_interpred) and weighted_pred: the old scan's transIdxLps rows 43-63 were wrong; with only that table fixed in the old code no such cell is left | 243 |
//! | `overlay` partition blocks of the coding units walked | 174 pictures |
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
    decode_outcome, extract_annex_b_frames, extract_frame_at_index, extract_mv_grid,
    extract_partition_grid, extract_prediction_mode_grid, extract_qp_grid,
    hevc_frames_to_unit_nodes, parse_hevc, parse_hevc_quick, parse_nal_units, parse_pps, parse_sps,
    NalUnit, NalUnitType, SliceHeader,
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

/// (clip, aspect, digest) recorded before the #648 refactor. Re-recorded for #1120, which keeps
/// more syntax elements in the parsed structures: the Debug text of the old and new code was
/// compared with the new fields removed, and the only other change is the EOF bit position of
/// a VPS cut inside layer_id_included_flag (read bit by bit now, skipped before).
/// Five `nal_prefix` digests re-recorded for #1129 (rbsp_trailing_bits end check): the Debug text
/// of the old and new code differs in exactly five lines, each a parameter set prefix cut right
/// after its last syntax element and before its rbsp_stop_one_bit, which parsed before and is now
/// an "ends at bit N but rbsp_stop_one_bit is at bit M" error.
const GOLDEN: &[(&str, &str, u64)] = &[
    (
        "hevc_synthetic_pps_multilayer.hevc",
        "stream",
        0x9e7514cf3ef5c6a2,
    ),
    (
        "hevc_synthetic_pps_multilayer.hevc",
        "frames",
        0x56c01c8e85d8c77d,
    ),
    (
        "hevc_synthetic_pps_multilayer.hevc",
        "syntax",
        0x74369b35dd265800,
    ),
    (
        "hevc_synthetic_pps_multilayer.hevc",
        "overlay",
        0x3dcbaeb5253b77c6,
    ),
    (
        "hevc_synthetic_pps_multilayer.hevc",
        "ctu",
        0xc0f4518d2354488a,
    ),
    (
        "hevc_synthetic_pps_multilayer.hevc",
        "nal_prefix",
        0xa9af29042df6ed6a,
    ),
    (
        "hevc_synthetic_pps_multilayer.hevc",
        "stream_prefix",
        0x59aff55833aee453,
    ),
    (
        "hevc_synthetic_scc_headers.hevc",
        "stream",
        0x5331aa4c2f4620ac,
    ),
    (
        "hevc_synthetic_scc_headers.hevc",
        "frames",
        0x97dade75ded1797b,
    ),
    (
        "hevc_synthetic_scc_headers.hevc",
        "syntax",
        0xbe7086d1b0cbc789,
    ),
    (
        "hevc_synthetic_scc_headers.hevc",
        "overlay",
        0x3dcbaeb5253b77c6,
    ),
    ("hevc_synthetic_scc_headers.hevc", "ctu", 0xde26117f9f99b019),
    (
        "hevc_synthetic_scc_headers.hevc",
        "nal_prefix",
        0x093627f2a197d7a2,
    ),
    (
        "hevc_synthetic_scc_headers.hevc",
        "stream_prefix",
        0xed962130770e05d4,
    ),
    ("hevc_test.hevc", "stream", 0x76234e164e0d91e8),
    ("hevc_test.hevc", "frames", 0xd8b102201aaafdf8),
    ("hevc_test.hevc", "syntax", 0xf0ec1f5e9452e7fa),
    ("hevc_test.hevc", "overlay", 0xa2fab918015990b9),
    ("hevc_test.hevc", "ctu", 0x4ed5f6080b76a352),
    ("hevc_test.hevc", "nal_prefix", 0x63525017ac113991),
    ("hevc_test.hevc", "stream_prefix", 0x9a99820e42b96f72),
    (
        "hevc_x265_cra_poc100_64x32.hevc",
        "stream",
        0x4dee21d52612384d,
    ),
    (
        "hevc_x265_cra_poc100_64x32.hevc",
        "frames",
        0x9ceb261bfae54299,
    ),
    (
        "hevc_x265_cra_poc100_64x32.hevc",
        "syntax",
        0xdf743f808ab836bf,
    ),
    (
        "hevc_x265_cra_poc100_64x32.hevc",
        "overlay",
        0x7b8f2443c743f0f6,
    ),
    ("hevc_x265_cra_poc100_64x32.hevc", "ctu", 0xd0373fc88cfb1c0f),
    (
        "hevc_x265_cra_poc100_64x32.hevc",
        "nal_prefix",
        0xd498cff57eb5179a,
    ),
    (
        "hevc_x265_cra_poc100_64x32.hevc",
        "stream_prefix",
        0x7d4fdda07a564c2a,
    ),
    (
        "hevc_x265_cra_rasl_64x32.hevc",
        "stream",
        0x7e5859529bca2575,
    ),
    (
        "hevc_x265_cra_rasl_64x32.hevc",
        "frames",
        0xe352712776715b87,
    ),
    (
        "hevc_x265_cra_rasl_64x32.hevc",
        "syntax",
        0x33ab6156f75476ed,
    ),
    (
        "hevc_x265_cra_rasl_64x32.hevc",
        "overlay",
        0x1102df100d0eeaca,
    ),
    ("hevc_x265_cra_rasl_64x32.hevc", "ctu", 0xf8d938bd243d5aaf),
    (
        "hevc_x265_cra_rasl_64x32.hevc",
        "nal_prefix",
        0xfc187c267a3e1d85,
    ),
    (
        "hevc_x265_cra_rasl_64x32.hevc",
        "stream_prefix",
        0xab664fceb1e86b00,
    ),
    ("hevc_x265_hrd_vui_64x64.hevc", "stream", 0xb6773339d623e5df),
    ("hevc_x265_hrd_vui_64x64.hevc", "frames", 0x19746dc000983af2),
    ("hevc_x265_hrd_vui_64x64.hevc", "syntax", 0x856b96fe1533d39b),
    (
        "hevc_x265_hrd_vui_64x64.hevc",
        "overlay",
        0x8c5dba7a34a125ca,
    ),
    ("hevc_x265_hrd_vui_64x64.hevc", "ctu", 0x37607881d371377b),
    (
        "hevc_x265_hrd_vui_64x64.hevc",
        "nal_prefix",
        0xa8245c754094a854,
    ),
    (
        "hevc_x265_hrd_vui_64x64.hevc",
        "stream_prefix",
        0x3adfb46f77a3b937,
    ),
    ("hevc_x265_radl_64x32.hevc", "stream", 0xbd9a3ed2e07f3042),
    ("hevc_x265_radl_64x32.hevc", "frames", 0x56a80ef2a1dbebf9),
    ("hevc_x265_radl_64x32.hevc", "syntax", 0x3f9f27c4bec7ea1b),
    ("hevc_x265_radl_64x32.hevc", "overlay", 0x7ae2fd527eb28d84),
    ("hevc_x265_radl_64x32.hevc", "ctu", 0xaf27f86b79de8546),
    (
        "hevc_x265_radl_64x32.hevc",
        "nal_prefix",
        0x6bf9fe6c75d41069,
    ),
    (
        "hevc_x265_radl_64x32.hevc",
        "stream_prefix",
        0xcc7a71563eb8d2b0,
    ),
    (
        "hevc_x265_scaling_list_64x64.hevc",
        "stream",
        0x937919de8af980ae,
    ),
    (
        "hevc_x265_scaling_list_64x64.hevc",
        "frames",
        0x6763219d5f6ac8c4,
    ),
    (
        "hevc_x265_scaling_list_64x64.hevc",
        "syntax",
        0xabc3996e3905fbb3,
    ),
    (
        "hevc_x265_scaling_list_64x64.hevc",
        "overlay",
        0x86bfb02737fd1f26,
    ),
    (
        "hevc_x265_scaling_list_64x64.hevc",
        "ctu",
        0x2c4d9004b530916d,
    ),
    (
        "hevc_x265_scaling_list_64x64.hevc",
        "nal_prefix",
        0x95522a9982a89687,
    ),
    (
        "hevc_x265_scaling_list_64x64.hevc",
        "stream_prefix",
        0x2a35e99a21f99bd4,
    ),
    (
        "hevc_x265_skip_corner_lossless_64x64.hevc",
        "stream",
        0xa5960243b4f0cfb8,
    ),
    (
        "hevc_x265_skip_corner_lossless_64x64.hevc",
        "frames",
        0xf90494918badd694,
    ),
    (
        "hevc_x265_skip_corner_lossless_64x64.hevc",
        "syntax",
        0xaef1df864200d12f,
    ),
    (
        "hevc_x265_skip_corner_lossless_64x64.hevc",
        "overlay",
        0xbdf50a939fbf48f8,
    ),
    (
        "hevc_x265_skip_corner_lossless_64x64.hevc",
        "ctu",
        0x1ed98cd717ca30f4,
    ),
    (
        "hevc_x265_skip_corner_lossless_64x64.hevc",
        "nal_prefix",
        0x251fbcffde00e1c9,
    ),
    (
        "hevc_x265_skip_corner_lossless_64x64.hevc",
        "stream_prefix",
        0xbf524c6aea7560ab,
    ),
    (
        "hevc_x265_skip_wpp_sao_64x64.hevc",
        "stream",
        0xb50bf9208abe1c26,
    ),
    (
        "hevc_x265_skip_wpp_sao_64x64.hevc",
        "frames",
        0x5f5a9d4bea85b1c8,
    ),
    (
        "hevc_x265_skip_wpp_sao_64x64.hevc",
        "syntax",
        0x49137376e37ee5d8,
    ),
    (
        "hevc_x265_skip_wpp_sao_64x64.hevc",
        "overlay",
        0xe07a6aaf4061a732,
    ),
    (
        "hevc_x265_skip_wpp_sao_64x64.hevc",
        "ctu",
        0x7999b4b10707d781,
    ),
    (
        "hevc_x265_skip_wpp_sao_64x64.hevc",
        "nal_prefix",
        0x90c0a18baabedf42,
    ),
    (
        "hevc_x265_skip_wpp_sao_64x64.hevc",
        "stream_prefix",
        0xa551e47d46abaeff,
    ),
    ("hevc_x265_slices_64x64.hevc", "stream", 0xfe1e19e5d4fed215),
    ("hevc_x265_slices_64x64.hevc", "frames", 0xb3a074d88e28dc4f),
    ("hevc_x265_slices_64x64.hevc", "syntax", 0x2552b646a89b92ea),
    ("hevc_x265_slices_64x64.hevc", "overlay", 0xec4a235176a53edc),
    ("hevc_x265_slices_64x64.hevc", "ctu", 0xf09034f6ab33e85a),
    (
        "hevc_x265_slices_64x64.hevc",
        "nal_prefix",
        0x9f9854beafa74e76,
    ),
    (
        "hevc_x265_slices_64x64.hevc",
        "stream_prefix",
        0x03001a6618074a6c,
    ),
    ("hevc_x265_sps_ext_64x64.hevc", "stream", 0x744ab5c8b9297e1e),
    ("hevc_x265_sps_ext_64x64.hevc", "frames", 0x5751093dab08f4d2),
    ("hevc_x265_sps_ext_64x64.hevc", "syntax", 0x52e93e967ed3a6c2),
    (
        "hevc_x265_sps_ext_64x64.hevc",
        "overlay",
        0x44dce34581799d87,
    ),
    ("hevc_x265_sps_ext_64x64.hevc", "ctu", 0xa5036368645fbba2),
    (
        "hevc_x265_sps_ext_64x64.hevc",
        "nal_prefix",
        0x54f3c9dc921c9483,
    ),
    (
        "hevc_x265_sps_ext_64x64.hevc",
        "stream_prefix",
        0x0f630e8834e294a3,
    ),
    ("hevc_x265_sps_rps_64x64.hevc", "stream", 0xaf092560472da566),
    ("hevc_x265_sps_rps_64x64.hevc", "frames", 0x8d23927c2a72d5e8),
    ("hevc_x265_sps_rps_64x64.hevc", "syntax", 0x0602a0c95771ecc0),
    (
        "hevc_x265_sps_rps_64x64.hevc",
        "overlay",
        0x796ef119982b3b67,
    ),
    ("hevc_x265_sps_rps_64x64.hevc", "ctu", 0x9b8737667f212e99),
    (
        "hevc_x265_sps_rps_64x64.hevc",
        "nal_prefix",
        0x7c8cffddf3c08ae2,
    ),
    (
        "hevc_x265_sps_rps_64x64.hevc",
        "stream_prefix",
        0xbe9b77434ee392be,
    ),
    (
        "hevc_x265_sps_rps_interpred_64x64.hevc",
        "stream",
        0xfc779197d4f6d508,
    ),
    (
        "hevc_x265_sps_rps_interpred_64x64.hevc",
        "frames",
        0xc6e63ba710f19454,
    ),
    (
        "hevc_x265_sps_rps_interpred_64x64.hevc",
        "syntax",
        0x8461727f0542f780,
    ),
    (
        "hevc_x265_sps_rps_interpred_64x64.hevc",
        "overlay",
        0x796ef119982b3b67,
    ),
    (
        "hevc_x265_sps_rps_interpred_64x64.hevc",
        "ctu",
        0x9b8737667f212e99,
    ),
    (
        "hevc_x265_sps_rps_interpred_64x64.hevc",
        "nal_prefix",
        0x997cd12dd4535762,
    ),
    (
        "hevc_x265_sps_rps_interpred_64x64.hevc",
        "stream_prefix",
        0x368c4a4f777c6562,
    ),
    ("hevc_x265_vps_hrd_64x64.hevc", "stream", 0xec4e1a0fa072c56d),
    ("hevc_x265_vps_hrd_64x64.hevc", "frames", 0xa7ff6bf161cd8e92),
    ("hevc_x265_vps_hrd_64x64.hevc", "syntax", 0xba49202e539b5ec1),
    (
        "hevc_x265_vps_hrd_64x64.hevc",
        "overlay",
        0x8c5dba7a34a125ca,
    ),
    ("hevc_x265_vps_hrd_64x64.hevc", "ctu", 0x37607881d371377b),
    (
        "hevc_x265_vps_hrd_64x64.hevc",
        "nal_prefix",
        0xc624e19911c41d59,
    ),
    (
        "hevc_x265_vps_hrd_64x64.hevc",
        "stream_prefix",
        0xf9233e982a2ead53,
    ),
    (
        "hevc_x265_weighted_pred_400_64x64.hevc",
        "stream",
        0x7621352fffc9aa0c,
    ),
    (
        "hevc_x265_weighted_pred_400_64x64.hevc",
        "frames",
        0x1bcf9698e0ae16cf,
    ),
    (
        "hevc_x265_weighted_pred_400_64x64.hevc",
        "syntax",
        0xaeba8d3430b2dde6,
    ),
    (
        "hevc_x265_weighted_pred_400_64x64.hevc",
        "overlay",
        0x785a550f0dbdff41,
    ),
    (
        "hevc_x265_weighted_pred_400_64x64.hevc",
        "ctu",
        0xff4f4b279815952d,
    ),
    (
        "hevc_x265_weighted_pred_400_64x64.hevc",
        "nal_prefix",
        0x6d37a7dcb332b4f9,
    ),
    (
        "hevc_x265_weighted_pred_400_64x64.hevc",
        "stream_prefix",
        0x16a3a47686ad283c,
    ),
    (
        "hevc_x265_weighted_pred_64x64.hevc",
        "stream",
        0x9d1d6a3cdce58beb,
    ),
    (
        "hevc_x265_weighted_pred_64x64.hevc",
        "frames",
        0x58028e7476b82716,
    ),
    (
        "hevc_x265_weighted_pred_64x64.hevc",
        "syntax",
        0xa9a8542cf046e088,
    ),
    (
        "hevc_x265_weighted_pred_64x64.hevc",
        "overlay",
        0x86b294eba3e3f077,
    ),
    (
        "hevc_x265_weighted_pred_64x64.hevc",
        "ctu",
        0xb8a2fd1b84a375d1,
    ),
    (
        "hevc_x265_weighted_pred_64x64.hevc",
        "nal_prefix",
        0xd24301848b653ae6,
    ),
    (
        "hevc_x265_weighted_pred_64x64.hevc",
        "stream_prefix",
        0x6f9c4829d650cba2,
    ),
    ("sample_hevc.265", "stream", 0x9fae279b595c2e1c),
    ("sample_hevc.265", "frames", 0xadb1aad03425745c),
    ("sample_hevc.265", "syntax", 0x890c6c553c9c7980),
    ("sample_hevc.265", "overlay", 0x0b98d719e389a6e0),
    ("sample_hevc.265", "ctu", 0xf34c115e45a72076),
    ("sample_hevc.265", "nal_prefix", 0x9b5062519e488b24),
    ("sample_hevc.265", "stream_prefix", 0x1497351ecd61c70f),
];

/// FNV-1a 64 fed by `write!`.
/// FNV-1a 64 as a `fmt::Write` sink; with `GOLDEN_DUMP=<dir>` the text is also kept and written
/// to `<dir>/<clip>.<aspect>.txt` (a line per record, the line breaks are not hashed), to compare
/// the text of two revisions.
struct Fnv(u64, Option<String>);

impl Fnv {
    fn new() -> Self {
        let keep = std::env::var_os("GOLDEN_DUMP").map(|_| String::new());
        Fnv(0xcbf2_9ce4_8422_2325, keep)
    }

    /// The end of a record (a line of the dump; not hashed).
    fn end(&mut self) {
        if let Some(text) = &mut self.1 {
            text.push('\n');
        }
    }
}

impl Write for Fnv {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        for b in s.bytes() {
            self.0 ^= u64::from(b);
            self.0 = self.0.wrapping_mul(0x0000_0100_0000_01b3);
        }
        if let Some(text) = &mut self.1 {
            text.push_str(s);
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
            // `UnitNode::poc` / `display_order` / `picture_type` came after these digests and
            // are always None here: the text without them is the recorded one.
            let units = hevc_frames_to_unit_nodes(&frames);
            assert!(units
                .iter()
                .all(|u| u.poc.is_none() && u.display_order.is_none() && u.picture_type.is_none()));
            let text = format!("{units:?}")
                .replace(", poc: None, display_order: None, picture_type: None", "");
            write!(h, "|{text}").unwrap();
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
    // Per picture (its parameter sets, then its slice segments), for every SPS: the decode
    // outcome and the grids (#1130: the grids describe one picture).
    let params: Vec<NalUnit> = s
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
    for (id, sps) in sorted(&s.sps_map) {
        for pic in s.pictures() {
            let mut nals = params.clone();
            nals.extend(
                s.slices[pic]
                    .iter()
                    .map(|slice| s.nal_units[slice.nal_index].clone()),
            );
            write!(
                h,
                "{id}|{:?}|{:?}|{:?}|{:?}|{:?}",
                decode_outcome(&nals, sps),
                extract_qp_grid(&nals, sps),
                extract_mv_grid(&nals, sps),
                extract_prediction_mode_grid(&nals, sps),
                extract_partition_grid(&nals, sps)
            )
            .unwrap();
            h.end();
        }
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
        h.end();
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
            if let (Some(dir), Some(text)) = (std::env::var_os("GOLDEN_DUMP"), &h.1) {
                let path = std::path::Path::new(&dir).join(format!("{name}.{aspect}.txt"));
                std::fs::write(path, text).unwrap();
            }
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
