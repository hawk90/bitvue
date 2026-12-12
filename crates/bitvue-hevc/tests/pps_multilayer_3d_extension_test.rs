//! pps_multilayer_extension() (H.265 F.7.3.2.3.4, colour_mapping_table() F.7.3.2.3.5,
//! colour_mapping_octants() F.7.3.2.3.6) and pps_3d_extension() (I.7.3.2.3.7, delta_dlt()
//! I.7.3.2.3.8), and the pps_scc_extension() after them (#936). Before, neither extension was
//! read, so the SCC extension behind them was never found.
//!
//! - Synthetic stream `hevc_synthetic_pps_multilayer.hevc` (written by this file's builder, see
//!   `test_data/README.md`) against FFmpeg 9.1 `trace_headers`. FFmpeg does not parse
//!   pps_3d_extension() (AVERROR_PATCHWELCOME), so the 3D extension is checked against the
//!   syntax tables by hand: every branch of delta_dlt() on its own.
//! - Range checks at the limits; truncation at every byte; random extensions round trip with the
//!   SCC extension after them.

use bitvue_hevc::{
    parse_hevc, parse_pps, ColourMappingResidual, ColourMappingTable, DeltaDlt, DepthLookupTable,
    HevcError, Pps, Pps3dExtension, PpsMultilayerExtension, PpsSccExtension, RefLocOffset,
};
use proptest::prelude::*;

// ---------------------------------------------------------------------------
// Bit writer
// ---------------------------------------------------------------------------

#[derive(Default, Clone)]
struct BitWriter {
    bits: Vec<bool>,
}

impl BitWriter {
    fn u(&mut self, n: u32, v: u64) -> &mut Self {
        for i in (0..n).rev() {
            self.bits.push((v >> i) & 1 == 1);
        }
        self
    }

    fn flag(&mut self, b: bool) -> &mut Self {
        self.bits.push(b);
        self
    }

    fn ue(&mut self, v: u64) -> &mut Self {
        let code = v + 1;
        let len = 64 - code.leading_zeros();
        self.u(len - 1, 0);
        self.u(len, code)
    }

    fn se(&mut self, v: i64) -> &mut Self {
        let k = if v > 0 { 2 * v - 1 } else { -2 * v };
        self.ue(k as u64)
    }

    /// rbsp_trailing_bits().
    fn finish(&self) -> Vec<u8> {
        let mut bits = self.bits.clone();
        bits.push(true);
        while !bits.len().is_multiple_of(8) {
            bits.push(false);
        }
        bits.chunks(8)
            .map(|c| c.iter().fold(0u8, |acc, &b| (acc << 1) | b as u8))
            .collect()
    }
}

/// Ceil(Log2(n)).
fn ceil_log2(n: u32) -> u32 {
    32 - n.saturating_sub(1).leading_zeros()
}

fn annexb_nal(nal_type: u8, rbsp: &[u8]) -> Vec<u8> {
    let mut out = vec![0, 0, 0, 1, nal_type << 1, 1];
    let mut zeros = 0;
    for &b in rbsp {
        if zeros >= 2 && b <= 3 {
            out.push(3);
            zeros = 0;
        }
        out.push(b);
        zeros = if b == 0 { zeros + 1 } else { 0 };
    }
    out
}

// ---------------------------------------------------------------------------
// Extension writers (the syntax tables, from the parsed structures)
// ---------------------------------------------------------------------------

fn write_multilayer(w: &mut BitWriter, e: &PpsMultilayerExtension) {
    w.flag(e.poc_reset_info_present_flag)
        .flag(e.pps_infer_scaling_list_flag);
    if e.pps_infer_scaling_list_flag {
        w.u(6, e.pps_scaling_list_ref_layer_id.into());
    }
    w.ue(e.ref_loc_offsets.len() as u64);
    for o in &e.ref_loc_offsets {
        w.u(6, o.ref_loc_offset_layer_id.into());
        for part in [o.scaled_ref_layer_offset, o.ref_region_offset] {
            w.flag(part.is_some());
            for v in part.iter().flatten() {
                w.se((*v).into());
            }
        }
        w.flag(o.resample_phase_set.is_some());
        for v in o.resample_phase_set.iter().flatten() {
            w.ue((*v).into());
        }
    }
    w.flag(e.colour_mapping_table.is_some());
    if let Some(t) = &e.colour_mapping_table {
        write_colour_mapping_table(w, t);
    }
}

fn cm_res_ls_bits(t: &ColourMappingTable) -> u32 {
    (10 + i32::from(t.luma_bit_depth_cm_input_minus8)
        - i32::from(t.luma_bit_depth_cm_output_minus8)
        - i32::from(t.cm_res_quant_bits)
        - (i32::from(t.cm_delta_flc_bits_minus1) + 1))
        .max(0) as u32
}

/// The (idxShiftY, idxCb, idxCr, j) positions of colour_mapping_octants() in coding order.
fn cm_positions(t: &ColourMappingTable) -> Vec<([u32; 3], u8)> {
    let part_num_y = 1u32 << t.cm_y_part_num_log2;
    let depth = u32::from(t.cm_octant_depth);
    let mut leaves = vec![];
    if t.split_octant_flag {
        for k in 0..2 {
            for m in 0..2 {
                for n in 0..2 {
                    leaves.push((1, [part_num_y * k, m, n]));
                }
            }
        }
    } else {
        leaves.push((0, [0, 0, 0]));
    }
    let mut out = vec![];
    for (inp_depth, idx) in leaves {
        for i in 0..part_num_y {
            for j in 0..4 {
                out.push(([idx[0] + (i << (depth - inp_depth)), idx[1], idx[2]], j));
            }
        }
    }
    out
}

fn write_colour_mapping_table(w: &mut BitWriter, t: &ColourMappingTable) {
    w.ue(t.cm_ref_layer_id.len() as u64 - 1);
    for &id in &t.cm_ref_layer_id {
        w.u(6, id.into());
    }
    w.u(2, t.cm_octant_depth.into())
        .u(2, t.cm_y_part_num_log2.into());
    w.ue(t.luma_bit_depth_cm_input_minus8.into())
        .ue(t.chroma_bit_depth_cm_input_minus8.into())
        .ue(t.luma_bit_depth_cm_output_minus8.into())
        .ue(t.chroma_bit_depth_cm_output_minus8.into());
    w.u(2, t.cm_res_quant_bits.into())
        .u(2, t.cm_delta_flc_bits_minus1.into());
    if t.cm_octant_depth == 1 {
        w.se(t.cm_adapt_threshold_u_delta.into())
            .se(t.cm_adapt_threshold_v_delta.into());
        w.flag(t.split_octant_flag);
    }
    let bits = cm_res_ls_bits(t);
    for (idx, j) in cm_positions(t) {
        let coded = t.coded_res.iter().find(|r| r.idx == idx && r.vertex == j);
        w.flag(coded.is_some());
        if let Some(r) = coded {
            for c in 0..3 {
                w.ue(r.res_coeff_q[c].into());
                w.u(bits, r.res_coeff_r[c].into());
                if r.res_coeff_q[c] != 0 || r.res_coeff_r[c] != 0 {
                    w.flag(r.res_coeff_s[c]);
                }
            }
        }
    }
}

fn write_3d(w: &mut BitWriter, e: &Pps3dExtension) {
    w.flag(e.dlts_present_flag);
    if !e.dlts_present_flag {
        return;
    }
    w.u(6, e.pps_depth_layers_minus1.into())
        .u(4, e.pps_bit_depth_for_depth_layers_minus8.into());
    let bits = u32::from(e.pps_bit_depth_for_depth_layers_minus8) + 8;
    for d in &e.dlts {
        w.flag(d.dlt_flag);
        if !d.dlt_flag {
            continue;
        }
        w.flag(d.dlt_pred_flag);
        if !d.dlt_pred_flag {
            w.flag(d.dlt_val_flags_present_flag);
        }
        if d.dlt_val_flags_present_flag {
            for j in 0..1u32 << bits {
                w.flag(d.dlt_values.contains(&j));
            }
        } else {
            write_delta_dlt(w, d.delta_dlt.as_ref().unwrap(), bits);
        }
    }
}

fn write_delta_dlt(w: &mut BitWriter, d: &DeltaDlt, bits: u32) {
    w.u(bits, d.num_val_delta_dlt.into());
    if d.num_val_delta_dlt == 0 {
        return;
    }
    if d.num_val_delta_dlt > 1 {
        w.u(bits, d.max_diff.into());
    }
    if d.num_val_delta_dlt > 2 && d.max_diff > 0 {
        w.u(ceil_log2(d.max_diff + 1), (d.min_diff - 1).into());
    }
    w.u(bits, d.delta_dlt_val0.into());
    if d.max_diff > d.min_diff {
        let n = ceil_log2(d.max_diff - d.min_diff + 1);
        for &v in &d.delta_val_diff_minus_min {
            w.u(n, v.into());
        }
    }
}

fn write_scc(w: &mut BitWriter, e: &PpsSccExtension) {
    // No ACT and no palette predictor initializers: only the curr pic ref flag varies here.
    w.flag(e.pps_curr_pic_ref_enabled_flag)
        .flag(false)
        .flag(false);
}

// ---------------------------------------------------------------------------
// Parameter sets and slices
// ---------------------------------------------------------------------------

/// The extensions of one PPS (pps_range_extension() is the minimal one: no transform skip, no
/// chroma QP offset list).
#[derive(Clone, Debug, Default)]
struct Exts {
    range: bool,
    multilayer: Option<PpsMultilayerExtension>,
    three_d: Option<Pps3dExtension>,
    scc: Option<PpsSccExtension>,
}

fn pps_rbsp(id: u64, x: &Exts) -> Vec<u8> {
    pps_bits(id, x).finish()
}

/// The PPS syntax bits before rbsp_trailing_bits().
fn pps_bits(id: u64, x: &Exts) -> BitWriter {
    let mut w = BitWriter::default();
    w.ue(id).ue(0).flag(false).flag(false).u(3, 0);
    w.flag(false).flag(false).ue(0).ue(0);
    w.se(0).flag(false).flag(false).flag(false);
    w.se(0).se(0).flag(false);
    w.flag(false)
        .flag(false)
        .flag(false)
        .flag(false)
        .flag(false);
    w.flag(false).flag(false); // loop filter across slices, deblocking control
    w.flag(false).flag(false).ue(0).flag(false); // scaling list, lists mod, merge level, ext hdr
    let any = x.range || x.multilayer.is_some() || x.three_d.is_some() || x.scc.is_some();
    w.flag(any);
    if any {
        w.flag(x.range)
            .flag(x.multilayer.is_some())
            .flag(x.three_d.is_some())
            .flag(x.scc.is_some())
            .u(4, 0);
        if x.range {
            // cross_component_prediction, chroma_qp_offset_list_enabled, sao scales
            w.flag(false).flag(false).ue(0).ue(0);
        }
        if let Some(e) = &x.multilayer {
            write_multilayer(&mut w, e);
        }
        if let Some(e) = &x.three_d {
            write_3d(&mut w, e);
        }
        if let Some(e) = &x.scc {
            write_scc(&mut w, e);
        }
    }
    w
}

/// The RBSP and the number of whole bytes that hold syntax: every shorter prefix cuts a
/// syntax element (a prefix that only drops rbsp_trailing_bits() still parses).
fn rbsp_and_syntax_bytes(x: &Exts) -> (Vec<u8>, usize) {
    let syntax_bits = pps_bits(5, x).bits.len();
    (pps_rbsp(5, x), syntax_bits.div_ceil(8))
}

fn parse_exts(x: &Exts) -> Result<Pps, HevcError> {
    parse_pps(&pps_rbsp(5, x))
}

fn check(x: &Exts, pps: &Pps) {
    assert_eq!(pps.pps_pic_parameter_set_id, 5);
    assert_eq!(pps.pps_range_extension_flag, x.range);
    assert_eq!(pps.pps_multilayer_extension_flag, x.multilayer.is_some());
    assert_eq!(pps.pps_3d_extension_flag, x.three_d.is_some());
    assert_eq!(pps.pps_scc_extension_flag, x.scc.is_some());
    assert_eq!(pps.multilayer, x.multilayer);
    assert_eq!(pps.three_d, x.three_d);
    assert_eq!(pps.scc, x.scc);
}

fn round_trip(x: &Exts) {
    let pps = parse_exts(x).unwrap_or_else(|e| panic!("{x:?}: {e}"));
    check(x, &pps);
}

fn rejects(x: &Exts, field: &str) {
    match parse_exts(x) {
        Err(HevcError::InvalidData(msg)) => assert!(msg.contains(field), "{field}: {msg}"),
        other => panic!("{field}: expected InvalidData, got {other:?}"),
    }
}

/// VPS with vps_max_layers_minus1 3 (FFmpeg bounds num_ref_loc_offsets by it), Main profile.
fn vps_rbsp() -> Vec<u8> {
    let mut w = BitWriter::default();
    w.u(4, 0).flag(true).flag(true).u(6, 3).u(3, 0).flag(true);
    w.u(16, 0xFFFF);
    w.u(2, 0)
        .flag(false)
        .u(5, 1)
        .u(32, 3 << 29)
        .u(4, 0b1001)
        .u(44, 0)
        .u(8, 93);
    w.flag(false).ue(4).ue(0).ue(0);
    w.u(6, 0).ue(0).flag(false).flag(false);
    w.finish()
}

/// SPS: 64x64 4:2:0 8-bit Main, CTB 64, no RPS sets, no extensions.
fn sps_rbsp() -> Vec<u8> {
    let mut w = BitWriter::default();
    w.u(4, 0).u(3, 0).flag(true);
    w.u(2, 0)
        .flag(false)
        .u(5, 1)
        .u(32, 3 << 29)
        .u(4, 0b1001)
        .u(44, 0)
        .u(8, 93);
    w.ue(0).ue(1).ue(64).ue(64).flag(false);
    w.ue(0).ue(0).ue(4);
    w.flag(false).ue(4).ue(0).ue(0);
    w.ue(0).ue(3).ue(0).ue(3).ue(0).ue(0);
    w.flag(false).flag(false).flag(false).flag(false);
    w.ue(0).flag(false).flag(false).flag(false);
    w.flag(false).flag(false);
    w.finish()
}

/// An IDR_W_RADL I slice that uses PPS `pps_id`, slice_qp_delta `qp`, 4 filler bytes.
fn idr_slice_rbsp(pps_id: u64, qp: i64) -> Vec<u8> {
    let mut w = BitWriter::default();
    w.flag(true).flag(false).ue(pps_id).ue(2).se(qp);
    w.flag(true);
    while !w.bits.len().is_multiple_of(8) {
        w.flag(false);
    }
    let mut out = w.finish();
    out.pop(); // the trailing-bits byte finish() appended to the aligned header
    out.extend_from_slice(&[0xA5, 0x5A, 0x81, 0x80]);
    out
}

// ---------------------------------------------------------------------------
// The synthetic stream (FFmpeg oracle)
// ---------------------------------------------------------------------------

fn residual(
    idx: [u32; 3],
    vertex: u8,
    q: [u32; 3],
    r: [u32; 3],
    s: [bool; 3],
) -> ColourMappingResidual {
    ColourMappingResidual {
        idx,
        vertex,
        res_coeff_q: q,
        res_coeff_r: r,
        res_coeff_s: s,
    }
}

/// PPS 0: range + multilayer (inferred scaling list, three reference location offsets with each
/// part present / absent, values at their limits, a split colour mapping table) + SCC.
/// PPS 1: multilayer with an unsplit depth-0 colour mapping table and CMResLSBits 0, then SCC.
/// PPS 2: multilayer only, nothing in it.
fn synthetic_exts() -> [Exts; 3] {
    let split = ColourMappingTable {
        cm_ref_layer_id: vec![1, 62],
        cm_octant_depth: 1,
        cm_y_part_num_log2: 1,
        luma_bit_depth_cm_input_minus8: 2,
        chroma_bit_depth_cm_input_minus8: 1,
        luma_bit_depth_cm_output_minus8: 0,
        chroma_bit_depth_cm_output_minus8: 8,
        cm_res_quant_bits: 1,
        cm_delta_flc_bits_minus1: 2,
        cm_adapt_threshold_u_delta: -32768,
        cm_adapt_threshold_v_delta: 32767,
        split_octant_flag: true,
        // CMResLSBits = 10 + 10 - 8 - 1 - 3 = 8
        coded_res: vec![
            residual([0, 0, 0], 0, [3, 0, 1], [255, 0, 0], [true, false, false]),
            residual([1, 0, 1], 3, [0, 0, 0], [0, 1, 0], [false, true, false]),
            residual([2, 1, 1], 2, [2, 1, 0], [7, 0, 128], [false, true, true]),
            residual([3, 1, 1], 1, [0, 0, 0], [0, 0, 0], [false, false, false]),
        ],
    };
    let flat = ColourMappingTable {
        cm_ref_layer_id: vec![0],
        cm_octant_depth: 0,
        cm_y_part_num_log2: 3,
        luma_bit_depth_cm_input_minus8: 0,
        chroma_bit_depth_cm_input_minus8: 0,
        luma_bit_depth_cm_output_minus8: 8,
        chroma_bit_depth_cm_output_minus8: 0,
        cm_res_quant_bits: 3,
        cm_delta_flc_bits_minus1: 3,
        // CMResLSBits = Max(0, 10 + 8 - 16 - 3 - 4) = 0: no res_coeff_r bits
        coded_res: vec![
            residual([0, 0, 0], 1, [1, 0, 3], [0; 3], [true, false, false]),
            residual([7, 0, 0], 3, [0, 2, 0], [0; 3], [false, true, false]),
        ],
        ..ColourMappingTable::default()
    };
    let curr = PpsSccExtension {
        pps_curr_pic_ref_enabled_flag: true,
        ..PpsSccExtension::default()
    };
    [
        Exts {
            range: true,
            multilayer: Some(PpsMultilayerExtension {
                poc_reset_info_present_flag: true,
                pps_infer_scaling_list_flag: true,
                pps_scaling_list_ref_layer_id: 62,
                ref_loc_offsets: vec![
                    RefLocOffset {
                        ref_loc_offset_layer_id: 1,
                        scaled_ref_layer_offset: Some([-16384, 16383, 0, -1]),
                        ref_region_offset: None,
                        resample_phase_set: Some([31, 0, 63, 8]),
                    },
                    RefLocOffset {
                        ref_loc_offset_layer_id: 2,
                        scaled_ref_layer_offset: None,
                        ref_region_offset: Some([7, -16384, 16383, 2]),
                        resample_phase_set: None,
                    },
                    RefLocOffset {
                        ref_loc_offset_layer_id: 62,
                        ..RefLocOffset::default()
                    },
                ],
                colour_mapping_table: Some(split),
            }),
            three_d: None,
            scc: Some(curr.clone()),
        },
        Exts {
            range: false,
            multilayer: Some(PpsMultilayerExtension {
                colour_mapping_table: Some(flat),
                ..PpsMultilayerExtension::default()
            }),
            three_d: None,
            scc: Some(curr),
        },
        Exts {
            multilayer: Some(PpsMultilayerExtension::default()),
            ..Exts::default()
        },
    ]
}

fn synthetic_stream() -> Vec<u8> {
    let mut out = annexb_nal(32, &vps_rbsp());
    out.extend(annexb_nal(33, &sps_rbsp()));
    for (id, x) in synthetic_exts().iter().enumerate() {
        out.extend(annexb_nal(34, &pps_rbsp(id as u64, x)));
    }
    for (id, qp) in [(0, 3), (1, -2), (2, 0)] {
        out.extend(annexb_nal(20, &idr_slice_rbsp(id, qp)));
    }
    out
}

fn clip(name: &str) -> Vec<u8> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test_data");
    std::fs::read(root.join(name)).unwrap_or_else(|e| panic!("{name}: {e}"))
}

/// The checked-in file is this builder's output (BITVUE_WRITE_PPS_MULTILAYER=<path> writes it
/// again), and its PPSs read as `ffmpeg -i hevc_synthetic_pps_multilayer.hevc -c copy -bsf:v
/// trace_headers -f null -` prints them.
#[test]
fn synthetic_multilayer_pps_stream_matches_ffmpeg() {
    let built = synthetic_stream();
    if let Ok(path) = std::env::var("BITVUE_WRITE_PPS_MULTILAYER") {
        std::fs::write(path, &built).unwrap();
    }
    let data = clip("hevc_synthetic_pps_multilayer.hevc");
    assert_eq!(data, built);

    let stream = parse_hevc(&data).unwrap();
    let want = synthetic_exts();
    for (id, x) in want.iter().enumerate() {
        let pps = &stream.pps_map[&(id as u8)];
        assert_eq!(pps.multilayer, x.multilayer, "PPS {id}");
        assert_eq!(pps.scc, x.scc, "PPS {id}");
    }

    // FFmpeg trace_headers, PPS 0: pps_scaling_list_ref_layer_id 62, num_ref_loc_offsets 3,
    // scaled_ref_layer_left/top/right/bottom_offset[1] -16384 16383 0 -1, phase_hor_luma[1] 31,
    // phase_hor_chroma_plus8[1] 63, phase_ver_chroma_plus8[1] 8, ref_region_*_offset[2]
    // 7 -16384 16383 2, cm_ref_layer_id 1 62, cm_octant_depth 1, cm_y_part_num_log2 1,
    // cm_adapt_threshold_u/v_delta -32768 32767, split_octant_flag[0] 1, res_coeff_r[0][0][0][0][0]
    // 255 (8 bits), res_coeff_r[2][1][1][2][2] 128, pps_curr_pic_ref_enabled_flag 1.
    let p0 = stream.pps_map[&0].multilayer.as_ref().unwrap();
    assert_eq!(p0.pps_scaling_list_ref_layer_id, 62);
    assert_eq!(
        p0.ref_loc_offsets[0].scaled_ref_layer_offset,
        Some([-16384, 16383, 0, -1])
    );
    assert_eq!(
        p0.ref_loc_offsets[0].resample_phase_set,
        Some([31, 0, 63, 8])
    );
    assert_eq!(
        p0.ref_loc_offsets[1].ref_region_offset,
        Some([7, -16384, 16383, 2])
    );
    let t = p0.colour_mapping_table.as_ref().unwrap();
    assert_eq!(
        (t.cm_adapt_threshold_u_delta, t.cm_adapt_threshold_v_delta),
        (-32768, 32767)
    );
    assert_eq!(t.coded_res[0].res_coeff_r[0], 255);
    assert_eq!(t.coded_res[2].res_coeff_r[2], 128);
    // FFmpeg PPS 1: res_coeff_q[0][0][0][1][0] 1, [0][0][0][1][2] 3, res_coeff_q[7][0][0][3][1] 2,
    // no res_coeff_r (CMResLSBits 0), pps_curr_pic_ref_enabled_flag 1.
    let t1 = stream.pps_map[&1]
        .multilayer
        .as_ref()
        .unwrap()
        .colour_mapping_table
        .as_ref()
        .unwrap();
    assert_eq!(t1.coded_res.len(), 2);
    assert_eq!(t1.coded_res[1].idx, [7, 0, 0]);
    assert!(
        stream.pps_map[&1]
            .scc
            .as_ref()
            .unwrap()
            .pps_curr_pic_ref_enabled_flag
    );

    // FFmpeg: the three slices after them, with slice_qp_delta 3, -2, 0
    let qps: Vec<i8> = stream
        .slices
        .iter()
        .map(|s| s.header.slice_qp_delta)
        .collect();
    assert_eq!(qps, [3, -2, 0]);
}

// ---------------------------------------------------------------------------
// pps_3d_extension() by hand
// ---------------------------------------------------------------------------

fn three_d(bit_depth_minus8: u8, dlts: Vec<DepthLookupTable>) -> Exts {
    Exts {
        three_d: Some(Pps3dExtension {
            dlts_present_flag: true,
            pps_depth_layers_minus1: dlts.len() as u8 - 1,
            pps_bit_depth_for_depth_layers_minus8: bit_depth_minus8,
            dlts,
        }),
        scc: Some(PpsSccExtension {
            pps_curr_pic_ref_enabled_flag: true,
            ..PpsSccExtension::default()
        }),
        ..Exts::default()
    }
}

fn delta(num: u32, max_diff: u32, min_diff: u32, val0: u32, diffs: Vec<u32>) -> DepthLookupTable {
    DepthLookupTable {
        dlt_flag: true,
        delta_dlt: Some(DeltaDlt {
            num_val_delta_dlt: num,
            max_diff,
            min_diff,
            delta_dlt_val0: val0,
            delta_val_diff_minus_min: diffs,
        }),
        ..DepthLookupTable::default()
    }
}

/// Every branch of delta_dlt(): no values; one (no max_diff); two (max_diff, min_diff inferred
/// equal to it, no per-value diffs); three with max_diff 0 (no min_diff_minus1); three with
/// min_diff == max_diff (no per-value diffs); min_diff < max_diff (per-value diffs of
/// Ceil(Log2(max - min + 1)) bits); dlt_pred_flag 1 (no dlt_val_flags_present_flag, delta_dlt
/// read); dlt_flag 0; a bit map of 256 flags.
#[test]
fn pps_3d_extension_every_delta_dlt_branch() {
    let mut bitmap = DepthLookupTable {
        dlt_flag: true,
        dlt_val_flags_present_flag: true,
        dlt_values: vec![0, 1, 77, 128, 255],
        ..DepthLookupTable::default()
    };
    let mut pred = delta(2, 9, 9, 4, vec![]);
    pred.dlt_pred_flag = true;
    let dlts = vec![
        delta(0, 0, 0, 0, vec![]),
        delta(1, 0, 0, 255, vec![]),
        delta(2, 200, 200, 3, vec![]),
        delta(3, 0, 0, 17, vec![]),
        delta(5, 6, 6, 1, vec![]),
        delta(4, 13, 2, 0, vec![0, 11, 5]),
        // max_diff 255, min_diff 1: min_diff_minus1 in 8 bits, diffs in 8 bits
        delta(3, 255, 1, 255, vec![254, 0]),
        // max - min + 1 = 2: one bit per diff
        delta(3, 2, 1, 9, vec![1, 0]),
        pred,
        DepthLookupTable::default(),
        bitmap.clone(),
    ];
    round_trip(&three_d(0, dlts));

    // 16-bit depth: 65536 bit map flags, 16-bit delta_dlt values
    bitmap.dlt_values = vec![0, 4096, 65535];
    round_trip(&three_d(
        8,
        vec![bitmap, delta(3, 65535, 65535, 65535, vec![])],
    ));
    // dlts_present_flag 0: nothing else
    round_trip(&Exts {
        three_d: Some(Pps3dExtension::default()),
        ..Exts::default()
    });
    // 63 depth layers
    round_trip(&three_d(1, vec![delta(1, 0, 0, 511, vec![]); 63]));
}

#[test]
fn pps_3d_extension_ranges_are_checked() {
    let mut x = three_d(0, vec![DepthLookupTable::default(); 63]);
    x.three_d.as_mut().unwrap().pps_depth_layers_minus1 = 63;
    x.three_d
        .as_mut()
        .unwrap()
        .dlts
        .push(DepthLookupTable::default());
    rejects(&x, "pps_depth_layers_minus1");
    rejects(
        &three_d(9, vec![DepthLookupTable::default()]),
        "pps_bit_depth_for_depth_layers_minus8",
    );
    // min_diff_minus1 = max_diff (2 bits for max_diff 3: 3 fits the field, MinDiff 4 > MaxDiff)
    rejects(
        &three_d(0, vec![delta(3, 3, 4, 0, vec![])]),
        "min_diff_minus1",
    );
    // max_diff 6, min_diff 2: diffs 0..=4 in 3 bits, 5 does not fit the range
    rejects(
        &three_d(0, vec![delta(3, 6, 2, 0, vec![4, 5])]),
        "delta_val_diff_minus_min",
    );
    round_trip(&three_d(0, vec![delta(3, 6, 2, 0, vec![4, 0])]));
    round_trip(&three_d(0, vec![delta(3, 3, 3, 0, vec![])]));
}

// ---------------------------------------------------------------------------
// pps_multilayer_extension() ranges
// ---------------------------------------------------------------------------

fn ml(e: PpsMultilayerExtension) -> Exts {
    Exts {
        multilayer: Some(e),
        ..Exts::default()
    }
}

fn one_offset(o: RefLocOffset) -> Exts {
    ml(PpsMultilayerExtension {
        ref_loc_offsets: vec![o],
        ..PpsMultilayerExtension::default()
    })
}

fn cmt(t: ColourMappingTable) -> Exts {
    ml(PpsMultilayerExtension {
        colour_mapping_table: Some(t),
        ..PpsMultilayerExtension::default()
    })
}

fn base_table() -> ColourMappingTable {
    ColourMappingTable {
        cm_ref_layer_id: vec![0],
        ..ColourMappingTable::default()
    }
}

#[test]
fn pps_multilayer_extension_ranges_are_checked() {
    let mut e = PpsMultilayerExtension {
        pps_infer_scaling_list_flag: true,
        pps_scaling_list_ref_layer_id: 63,
        ..PpsMultilayerExtension::default()
    };
    rejects(&ml(e.clone()), "pps_scaling_list_ref_layer_id");
    e.pps_scaling_list_ref_layer_id = 0;
    e.ref_loc_offsets = vec![RefLocOffset::default(); 63];
    rejects(&ml(e.clone()), "num_ref_loc_offsets");
    e.ref_loc_offsets.pop();
    round_trip(&ml(e));

    rejects(
        &one_offset(RefLocOffset {
            ref_loc_offset_layer_id: 63,
            ..RefLocOffset::default()
        }),
        "ref_loc_offset_layer_id",
    );
    for bad in [-16385, 16384] {
        for i in 0..4 {
            let mut v = [0; 4];
            v[i] = bad;
            rejects(
                &one_offset(RefLocOffset {
                    scaled_ref_layer_offset: Some(v),
                    ..RefLocOffset::default()
                }),
                "scaled_ref_layer_offset",
            );
            rejects(
                &one_offset(RefLocOffset {
                    ref_region_offset: Some(v),
                    ..RefLocOffset::default()
                }),
                "ref_region_offset",
            );
        }
    }
    let names = [
        "phase_hor_luma",
        "phase_ver_luma",
        "phase_hor_chroma_plus8",
        "phase_ver_chroma_plus8",
    ];
    for (i, (name, max)) in names.iter().zip([31, 31, 63, 63]).enumerate() {
        let mut v = [0; 4];
        v[i] = max;
        round_trip(&one_offset(RefLocOffset {
            resample_phase_set: Some(v),
            ..RefLocOffset::default()
        }));
        v[i] = max + 1;
        rejects(
            &one_offset(RefLocOffset {
                resample_phase_set: Some(v),
                ..RefLocOffset::default()
            }),
            name,
        );
    }

    rejects(
        &cmt(ColourMappingTable {
            cm_ref_layer_id: vec![0; 63],
            ..base_table()
        }),
        "num_cm_ref_layers_minus1",
    );
    round_trip(&cmt(ColourMappingTable {
        cm_ref_layer_id: vec![63; 62],
        ..base_table()
    }));
    rejects(
        &cmt(ColourMappingTable {
            cm_octant_depth: 2,
            ..base_table()
        }),
        "cm_octant_depth",
    );
    rejects(
        &cmt(ColourMappingTable {
            cm_octant_depth: 1,
            cm_y_part_num_log2: 3,
            ..base_table()
        }),
        "cm_y_part_num_log2",
    );
    for (i, name) in [
        "luma_bit_depth_cm_input_minus8",
        "chroma_bit_depth_cm_input_minus8",
        "luma_bit_depth_cm_output_minus8",
        "chroma_bit_depth_cm_output_minus8",
    ]
    .iter()
    .enumerate()
    {
        let mut t = base_table();
        let depth = [
            &mut t.luma_bit_depth_cm_input_minus8,
            &mut t.chroma_bit_depth_cm_input_minus8,
            &mut t.luma_bit_depth_cm_output_minus8,
            &mut t.chroma_bit_depth_cm_output_minus8,
        ];
        *depth.into_iter().nth(i).unwrap() = 9;
        rejects(&cmt(t), name);
    }
    for (u, v, name) in [
        (-32769, 0, "cm_adapt_threshold_u_delta"),
        (32768, 0, "cm_adapt_threshold_u_delta"),
        (0, -32769, "cm_adapt_threshold_v_delta"),
        (0, 32768, "cm_adapt_threshold_v_delta"),
    ] {
        rejects(
            &cmt(ColourMappingTable {
                cm_octant_depth: 1,
                cm_adapt_threshold_u_delta: u,
                cm_adapt_threshold_v_delta: v,
                ..base_table()
            }),
            name,
        );
    }
    rejects(
        &cmt(ColourMappingTable {
            coded_res: vec![residual([0, 0, 0], 0, [4, 0, 0], [0; 3], [false; 3])],
            ..base_table()
        }),
        "res_coeff_q",
    );
}

/// cm_octant_depth 1 without a split: one octant at depth 0 whose PartNumY rows step by
/// 1 << (cm_octant_depth - 0) = 2.
#[test]
fn unsplit_octant_at_depth_one_steps_y_by_two() {
    let t = ColourMappingTable {
        cm_octant_depth: 1,
        cm_y_part_num_log2: 2,
        coded_res: vec![
            residual([2, 0, 0], 0, [1, 0, 0], [0; 3], [true, false, false]),
            residual([6, 0, 0], 3, [0; 3], [0; 3], [false; 3]),
        ],
        ..base_table()
    };
    assert_eq!(
        cm_positions(&t)
            .iter()
            .map(|p| p.0[0])
            .step_by(4)
            .collect::<Vec<_>>(),
        [0, 2, 4, 6]
    );
    round_trip(&cmt(t));
}

// ---------------------------------------------------------------------------
// Truncation and round trip
// ---------------------------------------------------------------------------

/// Every prefix of a PPS with all four extensions fails; the whole parses.
#[test]
fn truncation_at_every_byte() {
    let mut x = synthetic_exts()[0].clone();
    x.three_d = three_d(
        0,
        vec![
            delta(4, 13, 2, 0, vec![0, 11, 5]),
            DepthLookupTable {
                dlt_flag: true,
                dlt_val_flags_present_flag: true,
                dlt_values: vec![3, 200],
                ..DepthLookupTable::default()
            },
        ],
    )
    .three_d;
    let (rbsp, syntax_bytes) = rbsp_and_syntax_bytes(&x);
    check(&x, &parse_pps(&rbsp).unwrap());
    for len in 0..syntax_bytes {
        assert!(parse_pps(&rbsp[..len]).is_err(), "prefix {len}");
    }
}

fn offsets4() -> impl Strategy<Value = Option<[i32; 4]>> {
    prop::option::of(prop::array::uniform4(-16384i32..=16383))
}

fn ref_loc_offset() -> impl Strategy<Value = RefLocOffset> {
    (
        0u8..=62,
        offsets4(),
        offsets4(),
        prop::option::of((0u32..=31, 0u32..=31, 0u32..=63, 0u32..=63)),
    )
        .prop_map(|(id, scaled, region, phase)| RefLocOffset {
            ref_loc_offset_layer_id: id,
            scaled_ref_layer_offset: scaled,
            ref_region_offset: region,
            resample_phase_set: phase.map(|(a, b, c, d)| [a, b, c, d]),
        })
}

fn colour_mapping_table() -> impl Strategy<Value = ColourMappingTable> {
    (
        prop::collection::vec(0u8..=63, 1..=4),
        (0u8..=1, 0u8..=3),
        prop::array::uniform4(0u8..=8),
        (0u8..=3, 0u8..=3),
        (-32768i32..=32767, -32768i32..=32767, any::<bool>()),
        any::<u64>(),
    )
        .prop_map(
            |(ids, (depth, y_log2), bd, (quant, flc), (u, v, split), seed)| {
                let mut t = ColourMappingTable {
                    cm_ref_layer_id: ids,
                    cm_octant_depth: depth,
                    cm_y_part_num_log2: y_log2.min(3 - depth),
                    luma_bit_depth_cm_input_minus8: bd[0],
                    chroma_bit_depth_cm_input_minus8: bd[1],
                    luma_bit_depth_cm_output_minus8: bd[2],
                    chroma_bit_depth_cm_output_minus8: bd[3],
                    cm_res_quant_bits: quant,
                    cm_delta_flc_bits_minus1: flc,
                    cm_adapt_threshold_u_delta: if depth == 1 { u } else { 0 },
                    cm_adapt_threshold_v_delta: if depth == 1 { v } else { 0 },
                    split_octant_flag: depth == 1 && split,
                    coded_res: vec![],
                };
                // Pick residuals from the coding positions with a cheap generator off `seed`.
                let bits = cm_res_ls_bits(&t);
                let mut s = seed;
                let mut next = |m: u64| {
                    s = s
                        .wrapping_mul(6364136223846793005)
                        .wrapping_add(1442695040888963407);
                    (s >> 33) % m
                };
                for (idx, j) in cm_positions(&t) {
                    if next(3) != 0 {
                        continue;
                    }
                    let mut r = residual(idx, j, [0; 3], [0; 3], [false; 3]);
                    for c in 0..3 {
                        r.res_coeff_q[c] = next(4) as u32;
                        r.res_coeff_r[c] = next(1 << bits) as u32;
                        r.res_coeff_s[c] =
                            (r.res_coeff_q[c] != 0 || r.res_coeff_r[c] != 0) && next(2) == 1;
                    }
                    t.coded_res.push(r);
                }
                t
            },
        )
}

fn multilayer() -> impl Strategy<Value = PpsMultilayerExtension> {
    (
        any::<(bool, bool)>(),
        0u8..=62,
        prop::collection::vec(ref_loc_offset(), 0..=4),
        prop::option::of(colour_mapping_table()),
    )
        .prop_map(|((poc, infer), id, offsets, cm)| PpsMultilayerExtension {
            poc_reset_info_present_flag: poc,
            pps_infer_scaling_list_flag: infer,
            pps_scaling_list_ref_layer_id: if infer { id } else { 0 },
            ref_loc_offsets: offsets,
            colour_mapping_table: cm,
        })
}

fn delta_dlt(bits: u32) -> impl Strategy<Value = DeltaDlt> {
    let max = (1u32 << bits) - 1;
    (0..=6u32, 0..=max, 0..=max, any::<u64>()).prop_map(move |(num, max_diff, val0, seed)| {
        let max_diff = if num > 1 { max_diff } else { 0 };
        let min_diff = if num > 2 && max_diff > 0 {
            1 + (seed % u64::from(max_diff)) as u32
        } else {
            max_diff
        };
        let diffs = if max_diff > min_diff {
            (1..num)
                .map(|k| ((seed >> (k * 7)) % u64::from(max_diff - min_diff + 1)) as u32)
                .collect()
        } else {
            vec![]
        };
        DeltaDlt {
            num_val_delta_dlt: num,
            max_diff,
            min_diff,
            delta_dlt_val0: if num > 0 { val0 } else { 0 },
            delta_val_diff_minus_min: diffs,
        }
    })
}

fn depth_lookup_table(bits: u32) -> impl Strategy<Value = DepthLookupTable> {
    (
        any::<(bool, bool, bool)>(),
        prop::collection::btree_set(0..1u32 << bits, 0..8),
        delta_dlt(bits),
    )
        .prop_map(|((on, pred, map), values, d)| {
            let map = on && !pred && map;
            DepthLookupTable {
                dlt_flag: on,
                dlt_pred_flag: on && pred,
                dlt_val_flags_present_flag: map,
                dlt_values: if map {
                    values.into_iter().collect()
                } else {
                    vec![]
                },
                delta_dlt: (on && !map).then_some(d),
            }
        })
}

fn three_d_ext() -> impl Strategy<Value = Pps3dExtension> {
    prop_oneof![
        Just(Pps3dExtension::default()),
        (0u8..=2).prop_flat_map(|bd| {
            prop::collection::vec(depth_lookup_table(u32::from(bd) + 8), 1..=3).prop_map(
                move |dlts| Pps3dExtension {
                    dlts_present_flag: true,
                    pps_depth_layers_minus1: dlts.len() as u8 - 1,
                    pps_bit_depth_for_depth_layers_minus8: bd,
                    dlts,
                },
            )
        }),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    /// Any multilayer / 3D extension comes back field for field, and the SCC extension after it
    /// is found.
    #[test]
    fn extensions_round_trip(
        range in any::<bool>(),
        multilayer in prop::option::of(multilayer()),
        three_d in prop::option::of(three_d_ext()),
        scc in prop::option::of(any::<bool>()),
    ) {
        let x = Exts {
            range,
            multilayer,
            three_d,
            scc: scc.map(|curr| PpsSccExtension {
                pps_curr_pic_ref_enabled_flag: curr,
                ..PpsSccExtension::default()
            }),
        };
        round_trip(&x);
    }

    /// Cutting the RBSP anywhere inside the extensions is an error, never a wrong parse.
    #[test]
    fn truncated_extensions_are_an_error(
        multilayer in multilayer(),
        three_d in three_d_ext(),
        cut in any::<prop::sample::Index>(),
    ) {
        let x = Exts {
            range: false,
            multilayer: Some(multilayer),
            three_d: Some(three_d),
            scc: Some(PpsSccExtension::default()),
        };
        let (rbsp, syntax_bytes) = rbsp_and_syntax_bytes(&x);
        let len = cut.index(syntax_bytes);
        prop_assert!(parse_pps(&rbsp[..len]).is_err(), "prefix {}", len);
    }
}

bitvue_test_alloc::install!();
