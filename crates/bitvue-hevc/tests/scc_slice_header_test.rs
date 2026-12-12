//! Screen content coding in the slice segment header and the PPS (#933): use_integer_mv_flag
//! (motion_vector_resolution_control_idc 2), slice_act_y/cb/cr_qp_offset
//! (pps_slice_act_qp_offsets_present_flag), NumPicTotalCurr counting the current picture
//! (pps_curr_pic_ref_enabled_flag, 7-55), and pps_scc_extension() (H.265 7.3.2.3.5, 7.3.6.1,
//! 7.4.3.3.3, 7.4.7.1). Before, none of them were read and every field after them shifted.
//!
//! - Synthetic stream `hevc_synthetic_scc_headers.hevc` (written by this file's builder, see
//!   `test_data/README.md`) against FFmpeg 9.1 `trace_headers`.
//! - Each condition on its own (I / P / B, every idc, ACT with and without slice offsets,
//!   palette predictor initializers mono / 3 components / 16 bits).
//! - Range checks at the limits; truncation at every byte of a slice header.
//! - Round trip: random SCC configurations and slice headers, checked field for field and by
//!   the byte offset of slice_segment_data().

use bitvue_hevc::slice::{parse_slice_segment_header_with_data_offset, SliceHeader};
use bitvue_hevc::{
    parse_hevc, parse_pps, parse_sps, HevcError, NalUnitType, Pps, PpsSccExtension, SliceType, Sps,
};
use proptest::prelude::*;
use std::collections::HashMap;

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
        to_bytes(&bits)
    }
}

fn to_bytes(bits: &[bool]) -> Vec<u8> {
    bits.chunks(8)
        .map(|c| c.iter().fold(0u8, |acc, &b| (acc << 1) | b as u8) << (8 - c.len()))
        .collect()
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
// Parameter sets
// ---------------------------------------------------------------------------

/// SPS: 64x64 4:4:4 8-bit, CTB 64, MaxPicOrderCntLsb 256, one short-term RPS with one used
/// picture (delta POC -1), sps_scc_extension() with these two fields.
#[derive(Clone, Copy, Debug)]
struct SeqCfg {
    curr_pic_ref: bool,
    mvr: u8,
}

fn vps_rbsp() -> Vec<u8> {
    let mut w = BitWriter::default();
    w.u(4, 0)
        .flag(true)
        .flag(true)
        .u(6, 0)
        .u(3, 0)
        .flag(true)
        .u(16, 0xFFFF);
    w.u(2, 0)
        .flag(false)
        .u(5, 9)
        .u(32, 1 << 22)
        .u(4, 0b1001)
        .u(44, 0)
        .u(8, 93);
    w.flag(false).ue(4).ue(0).ue(0); // ordering info
    w.u(6, 0).ue(0).flag(false).flag(false); // layer sets, timing, vps_extension_flag
    w.finish()
}

fn sps_rbsp(s: SeqCfg) -> Vec<u8> {
    let mut w = BitWriter::default();
    w.u(4, 0).u(3, 0).flag(true);
    // profile_tier_level(1, 0): Screen-Extended (9), level 3.1
    w.u(2, 0).flag(false).u(5, 9).u(32, 1 << 22).u(4, 0b1001);
    w.u(44, 0).u(8, 93);
    w.ue(0).ue(3).flag(false); // sps id, 4:4:4, separate_colour_plane_flag
    w.ue(64).ue(64).flag(false); // size, no conformance window
    w.ue(0).ue(0).ue(4); // bit depths, log2_max_pic_order_cnt_lsb_minus4
    w.flag(false).ue(4).ue(0).ue(0); // one ordering entry
    w.ue(0).ue(3).ue(0).ue(3); // MinCb 8, CTB 64, MinTb 4, MaxTb 32
    w.ue(0).ue(0); // transform hierarchy depths
    w.flag(false).flag(false).flag(false).flag(false); // scaling, amp, sao, pcm
    w.ue(1).ue(1).ue(0).ue(0).flag(true); // one st_ref_pic_set: s0 = {-1, used}
    w.flag(false).flag(false).flag(false); // long term, temporal mvp, strong intra smoothing
    w.flag(false); // vui
    w.flag(true)
        .flag(false)
        .flag(false)
        .flag(false)
        .flag(true)
        .u(4, 0); // scc only
    w.flag(s.curr_pic_ref).flag(false); // sps_curr_pic_ref_enabled_flag, palette_mode
    w.u(2, s.mvr.into()).flag(false); // motion_vector_resolution_control_idc, ibf disabled
    w.finish()
}

/// PPS fields that decide what a slice header holds, and the pps_scc_extension() to write.
#[derive(Clone, Debug, Default)]
struct PicCfg {
    slice_chroma_qp_offsets: bool,
    lists_modification: bool,
    deblocking_override: bool,
    /// pps_range_extension() with chroma_qp_offset_list_enabled_flag before the SCC extension.
    chroma_qp_offset_list: bool,
    /// pps_multilayer_extension() / pps_3d_extension() before the SCC extension, both empty
    /// (no reference location offsets, colour mapping or depth lookup tables).
    multilayer: bool,
    three_d: bool,
    scc: Option<PpsSccExtension>,
}

fn write_pps_scc(w: &mut BitWriter, e: &PpsSccExtension) {
    w.flag(e.pps_curr_pic_ref_enabled_flag)
        .flag(e.residual_adaptive_colour_transform_enabled_flag);
    if e.residual_adaptive_colour_transform_enabled_flag {
        w.flag(e.pps_slice_act_qp_offsets_present_flag)
            .se(e.pps_act_y_qp_offset_plus5.into())
            .se(e.pps_act_cb_qp_offset_plus5.into())
            .se(e.pps_act_cr_qp_offset_plus3.into());
    }
    w.flag(e.pps_palette_predictor_initializers_present_flag);
    if e.pps_palette_predictor_initializers_present_flag {
        w.ue(e.pps_num_palette_predictor_initializers.into());
        if e.pps_num_palette_predictor_initializers > 0 {
            w.flag(e.monochrome_palette_flag)
                .ue(e.luma_bit_depth_entry_minus8.into());
            if !e.monochrome_palette_flag {
                w.ue(e.chroma_bit_depth_entry_minus8.into());
            }
            for (comp, values) in e.pps_palette_predictor_initializers.iter().enumerate() {
                let bits = 8 + if comp == 0 {
                    e.luma_bit_depth_entry_minus8
                } else {
                    e.chroma_bit_depth_entry_minus8
                };
                for &v in values {
                    w.u(bits.into(), v.into());
                }
            }
        }
    }
}

fn pps_rbsp(p: &PicCfg) -> Vec<u8> {
    let mut w = BitWriter::default();
    w.ue(0).ue(0).flag(false).flag(false).u(3, 0); // ids, dependent, output flag, extra bits
    w.flag(false).flag(false).ue(0).ue(0); // sign hiding, cabac init, ref idx defaults 1
    w.se(0).flag(false).flag(false).flag(false); // init qp, constrained intra, ts, cu qp delta
    w.se(0).se(0).flag(p.slice_chroma_qp_offsets);
    w.flag(false)
        .flag(false)
        .flag(false)
        .flag(false)
        .flag(false); // weights, bypass, tiles, wpp
    w.flag(false); // pps_loop_filter_across_slices_enabled_flag
    w.flag(p.deblocking_override);
    if p.deblocking_override {
        w.flag(true).flag(false).se(0).se(0);
    }
    w.flag(false).flag(p.lists_modification).ue(0).flag(false);
    let any_ext = p.chroma_qp_offset_list || p.multilayer || p.three_d || p.scc.is_some();
    w.flag(any_ext);
    if any_ext {
        w.flag(p.chroma_qp_offset_list)
            .flag(p.multilayer)
            .flag(p.three_d)
            .flag(p.scc.is_some())
            .u(4, 0);
        if p.chroma_qp_offset_list {
            w.flag(false)
                .flag(true)
                .ue(0)
                .ue(0)
                .se(2)
                .se(-2)
                .ue(0)
                .ue(0);
        }
        if p.multilayer {
            // poc_reset_info_present_flag, pps_infer_scaling_list_flag, num_ref_loc_offsets,
            // colour_mapping_enabled_flag
            w.flag(true).flag(false).ue(0).flag(false);
        }
        if p.three_d {
            w.flag(false); // dlts_present_flag
        }
        if let Some(e) = &p.scc {
            write_pps_scc(&mut w, e);
        }
    }
    w.finish()
}

fn act(slice_offsets: bool) -> PpsSccExtension {
    PpsSccExtension {
        residual_adaptive_colour_transform_enabled_flag: true,
        pps_slice_act_qp_offsets_present_flag: slice_offsets,
        pps_act_y_qp_offset_plus5: 5,
        pps_act_cb_qp_offset_plus5: 5,
        pps_act_cr_qp_offset_plus3: 3,
        ..PpsSccExtension::default()
    }
}

// ---------------------------------------------------------------------------
// Slice headers (TRAIL_R, or IDR_W_RADL for `idr`)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
struct SliceCfg {
    idr: bool,
    /// 0 B, 1 P, 2 I.
    slice_type: u64,
    /// Some(entries): ref_pic_list_modification_flag_l0 set with these list_entry_l0 values
    /// (written only when the PPS and NumPicTotalCurr call for the syntax).
    list_entry_l0: Option<Vec<u64>>,
    use_integer_mv: bool,
    qp_delta: i64,
    chroma: [i64; 2],
    act: [i64; 3],
    cu_chroma_qp_offset: bool,
    /// Some((beta, tc)): deblocking_filter_override_flag set with these offsets.
    deblock: Option<(i64, i64)>,
}

impl SliceCfg {
    fn new(slice_type: u64) -> Self {
        SliceCfg {
            idr: false,
            slice_type,
            list_entry_l0: None,
            use_integer_mv: false,
            qp_delta: 0,
            chroma: [0, 0],
            act: [0, 0, 0],
            cu_chroma_qp_offset: false,
            deblock: None,
        }
    }
}

/// The header bits (no byte_alignment()).
fn slice_bits(s: SeqCfg, p: &PicCfg, c: &SliceCfg) -> BitWriter {
    let scc = p.scc.as_ref();
    let mut w = BitWriter::default();
    w.flag(true);
    if c.idr {
        w.flag(false);
    }
    w.ue(0).ue(c.slice_type);
    let mut total = 0;
    if !c.idr {
        w.u(8, 1).flag(true); // slice_pic_order_cnt_lsb, short_term_ref_pic_set_sps_flag
        total = 1;
    }
    if scc.is_some_and(|e| e.pps_curr_pic_ref_enabled_flag) {
        total += 1;
    }
    if c.slice_type < 2 {
        w.flag(false); // num_ref_idx_active_override_flag
        if p.lists_modification && total > 1 {
            let bits = 32 - (total - 1u32).leading_zeros();
            w.flag(c.list_entry_l0.is_some());
            for &e in c.list_entry_l0.iter().flatten() {
                w.u(bits, e);
            }
            if c.slice_type == 0 {
                w.flag(false);
            }
        }
        if c.slice_type == 0 {
            w.flag(false); // mvd_l1_zero_flag
        }
        w.ue(0); // five_minus_max_num_merge_cand
        if s.mvr == 2 {
            w.flag(c.use_integer_mv);
        }
    }
    w.se(c.qp_delta);
    if p.slice_chroma_qp_offsets {
        w.se(c.chroma[0]).se(c.chroma[1]);
    }
    if scc.is_some_and(|e| e.pps_slice_act_qp_offsets_present_flag) {
        w.se(c.act[0]).se(c.act[1]).se(c.act[2]);
    }
    if p.chroma_qp_offset_list {
        w.flag(c.cu_chroma_qp_offset);
    }
    if p.deblocking_override {
        w.flag(c.deblock.is_some());
        if let Some((beta, tc)) = c.deblock {
            w.flag(false).se(beta).se(tc);
        }
    }
    w
}

/// The slice NAL unit RBSP: header, byte_alignment(), then 4 bytes of slice data.
fn slice_rbsp(s: SeqCfg, p: &PicCfg, c: &SliceCfg) -> (Vec<u8>, usize) {
    let mut w = slice_bits(s, p, c);
    w.flag(true);
    while !w.bits.len().is_multiple_of(8) {
        w.flag(false);
    }
    let offset = w.bits.len() / 8;
    let mut out = to_bytes(&w.bits);
    out.extend_from_slice(&[0xA5, 0x5A, 0x81, 0x80]);
    (out, offset)
}

fn maps(s: SeqCfg, p: &PicCfg) -> (HashMap<u8, Sps>, HashMap<u8, Pps>) {
    let sps = parse_sps(&sps_rbsp(s)).expect("SPS");
    let pps = parse_pps(&pps_rbsp(p)).expect("PPS");
    (HashMap::from([(0, sps)]), HashMap::from([(0, pps)]))
}

fn nal_type(c: &SliceCfg) -> NalUnitType {
    if c.idr {
        NalUnitType::IdrWRadl
    } else {
        NalUnitType::TrailR
    }
}

/// Parse the slice and check the data offset against the writer's.
fn parse(s: SeqCfg, p: &PicCfg, c: &SliceCfg) -> Result<SliceHeader, HevcError> {
    let (sps, pps) = maps(s, p);
    let (rbsp, offset) = slice_rbsp(s, p, c);
    let (h, got) =
        parse_slice_segment_header_with_data_offset(&rbsp, &sps, &pps, nal_type(c), None)?;
    assert_eq!(got, offset, "slice_segment_data() offset");
    Ok(h)
}

/// The fields the writer controls, as the parser should return them.
fn check(s: SeqCfg, p: &PicCfg, c: &SliceCfg, h: &SliceHeader) {
    let act_present = p
        .scc
        .as_ref()
        .is_some_and(|e| e.pps_slice_act_qp_offsets_present_flag);
    let inter = c.slice_type < 2;
    let want_integer = inter
        && if s.mvr == 2 {
            c.use_integer_mv
        } else {
            s.mvr != 0
        };
    assert_eq!(h.use_integer_mv_flag, want_integer, "use_integer_mv_flag");
    assert_eq!(i64::from(h.slice_qp_delta), c.qp_delta);
    if p.slice_chroma_qp_offsets {
        assert_eq!(
            [h.slice_cb_qp_offset, h.slice_cr_qp_offset].map(i64::from),
            c.chroma
        );
    }
    let act = [
        h.slice_act_y_qp_offset,
        h.slice_act_cb_qp_offset,
        h.slice_act_cr_qp_offset,
    ]
    .map(i64::from);
    assert_eq!(act, if act_present { c.act } else { [0, 0, 0] });
    assert_eq!(
        h.cu_chroma_qp_offset_enabled_flag,
        p.chroma_qp_offset_list && c.cu_chroma_qp_offset
    );
    if p.deblocking_override {
        assert_eq!(h.deblocking_filter_override_flag, c.deblock.is_some());
        if let Some((beta, tc)) = c.deblock {
            assert_eq!(
                (
                    i64::from(h.slice_beta_offset_div2),
                    i64::from(h.slice_tc_offset_div2)
                ),
                (beta, tc)
            );
        }
    }
}

fn round_trip(s: SeqCfg, p: &PicCfg, c: &SliceCfg) -> SliceHeader {
    let h = parse(s, p, c).unwrap_or_else(|e| panic!("{c:?}: {e}"));
    check(s, p, c, &h);
    h
}

fn rejects<T: std::fmt::Debug>(r: Result<T, HevcError>, field: &str) {
    match r {
        Err(HevcError::InvalidData(msg)) => assert!(msg.contains(field), "{msg}"),
        other => panic!("{field}: expected InvalidData, got {other:?}"),
    }
}

// ---------------------------------------------------------------------------
// use_integer_mv_flag
// ---------------------------------------------------------------------------

/// idc 2: P and B slices read the flag (both values) right after five_minus_max_num_merge_cand;
/// I slices do not. idc 0 / 1: never read, inferred equal to the idc (7.4.7.1).
#[test]
fn use_integer_mv_flag_follows_motion_vector_resolution_control_idc() {
    let p = PicCfg {
        slice_chroma_qp_offsets: true,
        ..PicCfg::default()
    };
    for mvr in 0..=2u8 {
        let s = SeqCfg {
            curr_pic_ref: false,
            mvr,
        };
        for slice_type in 0..=2 {
            for flag in [false, true] {
                let c = SliceCfg {
                    use_integer_mv: flag,
                    qp_delta: -3,
                    chroma: [5, -7],
                    ..SliceCfg::new(slice_type)
                };
                let h = round_trip(s, &p, &c);
                assert_eq!(
                    h.slice_type,
                    SliceType::from_u32(slice_type as u32).unwrap()
                );
            }
        }
    }
}

// ---------------------------------------------------------------------------
// slice_act_*_qp_offset
// ---------------------------------------------------------------------------

/// The three offsets sit between the chroma offsets and cu_chroma_qp_offset_enabled_flag; they
/// are read only with pps_slice_act_qp_offsets_present_flag (needs ACT on), in every slice type.
#[test]
fn slice_act_qp_offsets_are_read_in_place() {
    let s = SeqCfg {
        curr_pic_ref: false,
        mvr: 2,
    };
    for scc in [None, Some(act(false)), Some(act(true))] {
        let p = PicCfg {
            slice_chroma_qp_offsets: true,
            chroma_qp_offset_list: true,
            deblocking_override: true,
            scc,
            ..PicCfg::default()
        };
        for slice_type in 0..=2 {
            let c = SliceCfg {
                use_integer_mv: true,
                chroma: [-12, 12],
                act: [-12, 12, 7],
                cu_chroma_qp_offset: true,
                deblock: Some((-6, 6)),
                ..SliceCfg::new(slice_type)
            };
            round_trip(s, &p, &c);
        }
    }
}

/// PpsActQpOffsetX + slice_act_x_qp_offset in -12..=12 (7.4.7.1): with PPS offsets 0 the slice
/// offsets are -12..=12; with PPS offsets -12 / +12 / +6 they move to 0..=24 / -24..=0 / -18..=6.
#[test]
fn slice_act_qp_offset_ranges_are_checked() {
    let s = SeqCfg {
        curr_pic_ref: false,
        mvr: 0,
    };
    let names = [
        "slice_act_y_qp_offset",
        "slice_act_cb_qp_offset",
        "slice_act_cr_qp_offset",
    ];
    // (PpsActQpOffsetY, Cb, Cr)
    for pps_offsets in [[0, 0, 0], [-12, 12, 6]] {
        let p = PicCfg {
            scc: Some(PpsSccExtension {
                pps_act_y_qp_offset_plus5: pps_offsets[0] + 5,
                pps_act_cb_qp_offset_plus5: pps_offsets[1] + 5,
                pps_act_cr_qp_offset_plus3: pps_offsets[2] + 3,
                ..act(true)
            }),
            ..PicCfg::default()
        };
        for (i, name) in names.iter().enumerate() {
            let off = i64::from(pps_offsets[i]);
            for (sum, ok) in [(-13, false), (-12, true), (12, true), (13, false)] {
                let mut c = SliceCfg::new(2);
                c.act[i] = sum - off;
                match parse(s, &p, &c) {
                    Ok(h) if ok => check(s, &p, &c, &h),
                    r if !ok => rejects(r, name),
                    r => panic!("{name} {}: {r:?}", c.act[i]),
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// NumPicTotalCurr with pps_curr_pic_ref_enabled_flag (7-55)
// ---------------------------------------------------------------------------

/// One used RPS picture: NumPicTotalCurr 1, so no ref_pic_lists_modification(). With
/// pps_curr_pic_ref_enabled_flag it is 2: the syntax is there with 1-bit list entries, and an
/// IDR picture (no RPS) has NumPicTotalCurr 1.
#[test]
fn current_picture_counts_in_num_pic_total_curr() {
    let s = SeqCfg {
        curr_pic_ref: true,
        mvr: 0,
    };
    let curr = PpsSccExtension {
        pps_curr_pic_ref_enabled_flag: true,
        ..PpsSccExtension::default()
    };
    for (scc, total) in [(None, 1), (Some(curr), 2)] {
        let p = PicCfg {
            lists_modification: true,
            scc,
            ..PicCfg::default()
        };
        for slice_type in [0, 1] {
            let c = SliceCfg {
                list_entry_l0: Some(vec![1]),
                qp_delta: 4,
                ..SliceCfg::new(slice_type)
            };
            let h = round_trip(s, &p, &c);
            assert_eq!(h.num_pic_total_curr, total);
            let m = h.ref_pic_list_modification;
            if total == 2 {
                let m = m.unwrap();
                assert!(m.ref_pic_list_modification_flag_l0);
                assert_eq!(m.list_entry_l0, [1]);
            } else {
                assert!(m.is_none());
            }
        }
        let idr = SliceCfg {
            idr: true,
            ..SliceCfg::new(1)
        };
        let h = round_trip(s, &p, &idr);
        assert_eq!(h.num_pic_total_curr, total - 1);
    }
}

// ---------------------------------------------------------------------------
// pps_scc_extension()
// ---------------------------------------------------------------------------

fn pps_with(scc: PpsSccExtension) -> Result<Pps, HevcError> {
    parse_pps(&pps_rbsp(&PicCfg {
        chroma_qp_offset_list: true,
        scc: Some(scc),
        ..PicCfg::default()
    }))
}

/// Every branch of 7.3.2.3.5 after a pps_range_extension(): ACT offsets at their limits,
/// palette predictor initializers of 3 components (8 / 16 bits), of 1, and none.
#[test]
fn pps_scc_extension_is_read_field_for_field() {
    let palette = |mono: bool, luma: u8, chroma: u8, n: u32| {
        let comps = if mono { 1 } else { 3 };
        PpsSccExtension {
            pps_curr_pic_ref_enabled_flag: true,
            pps_palette_predictor_initializers_present_flag: true,
            pps_num_palette_predictor_initializers: n,
            monochrome_palette_flag: mono,
            luma_bit_depth_entry_minus8: luma,
            chroma_bit_depth_entry_minus8: if mono { 0 } else { chroma },
            pps_palette_predictor_initializers: (0..comps)
                .map(|c| {
                    let bits = 8 + if c == 0 { luma } else { chroma };
                    (0..n)
                        .map(|i| ((1u32 << bits) - 1) ^ (i * 37) & ((1u32 << bits) - 1))
                        .collect()
                })
                .collect(),
            ..PpsSccExtension::default()
        }
    };
    let cases = [
        PpsSccExtension {
            residual_adaptive_colour_transform_enabled_flag: true,
            pps_slice_act_qp_offsets_present_flag: true,
            pps_act_y_qp_offset_plus5: -7,
            pps_act_cb_qp_offset_plus5: 17,
            pps_act_cr_qp_offset_plus3: -9,
            ..PpsSccExtension::default()
        },
        PpsSccExtension {
            residual_adaptive_colour_transform_enabled_flag: true,
            pps_act_y_qp_offset_plus5: 17,
            pps_act_cb_qp_offset_plus5: -7,
            pps_act_cr_qp_offset_plus3: 15,
            ..PpsSccExtension::default()
        },
        palette(false, 0, 8, 3),
        palette(false, 8, 0, 128),
        palette(true, 2, 0, 1),
        PpsSccExtension {
            pps_palette_predictor_initializers_present_flag: true,
            ..PpsSccExtension::default()
        },
        PpsSccExtension::default(),
    ];
    for e in cases {
        let pps = pps_with(e.clone()).unwrap();
        assert!(pps.pps_scc_extension_flag && pps.chroma_qp_offset_list_enabled_flag);
        assert_eq!(pps.scc.as_ref(), Some(&e));
    }
}

/// A pps_multilayer_extension() or pps_3d_extension() before it is read, so the SCC extension
/// after it is found (#936; before, it was left None).
#[test]
fn pps_scc_extension_after_multilayer_and_3d_extensions_is_read() {
    for (multilayer, three_d) in [(true, false), (false, true), (true, true)] {
        let pps = parse_pps(&pps_rbsp(&PicCfg {
            multilayer,
            three_d,
            scc: Some(act(true)),
            ..PicCfg::default()
        }))
        .unwrap();
        assert!(pps.pps_scc_extension_flag);
        assert_eq!(
            (pps.pps_multilayer_extension_flag, pps.pps_3d_extension_flag),
            (multilayer, three_d)
        );
        assert_eq!(pps.scc, Some(act(true)));
        assert_eq!(pps.multilayer.is_some(), multilayer);
        assert_eq!(pps.three_d.is_some(), three_d);
    }
}

#[test]
fn pps_scc_extension_ranges_are_checked() {
    let a = |y: i32, cb: i32, cr: i32| PpsSccExtension {
        pps_act_y_qp_offset_plus5: y,
        pps_act_cb_qp_offset_plus5: cb,
        pps_act_cr_qp_offset_plus3: cr,
        ..act(false)
    };
    rejects(pps_with(a(-8, 0, 0)), "pps_act_y_qp_offset_plus5");
    rejects(pps_with(a(18, 0, 0)), "pps_act_y_qp_offset_plus5");
    rejects(pps_with(a(0, -8, 0)), "pps_act_cb_qp_offset_plus5");
    rejects(pps_with(a(0, 18, 0)), "pps_act_cb_qp_offset_plus5");
    rejects(pps_with(a(0, 0, -10)), "pps_act_cr_qp_offset_plus3");
    rejects(pps_with(a(0, 0, 16)), "pps_act_cr_qp_offset_plus3");

    let mut e = PpsSccExtension {
        pps_palette_predictor_initializers_present_flag: true,
        pps_num_palette_predictor_initializers: 129,
        ..PpsSccExtension::default()
    };
    rejects(
        pps_with(e.clone()),
        "pps_num_palette_predictor_initializers",
    );
    e.pps_num_palette_predictor_initializers = 1;
    e.luma_bit_depth_entry_minus8 = 9;
    e.pps_palette_predictor_initializers = vec![vec![0]; 3];
    rejects(pps_with(e.clone()), "luma_bit_depth_entry_minus8");
    e.luma_bit_depth_entry_minus8 = 0;
    e.chroma_bit_depth_entry_minus8 = 9;
    rejects(pps_with(e), "chroma_bit_depth_entry_minus8");
}

/// Every prefix of a PPS with the SCC extension and of a slice header that uses all of it
/// fails, the whole parses.
#[test]
fn truncation_at_every_byte() {
    let s = SeqCfg {
        curr_pic_ref: true,
        mvr: 2,
    };
    let p = PicCfg {
        slice_chroma_qp_offsets: true,
        lists_modification: true,
        chroma_qp_offset_list: true,
        deblocking_override: true,
        scc: Some(PpsSccExtension {
            pps_curr_pic_ref_enabled_flag: true,
            ..act(true)
        }),
        ..PicCfg::default()
    };
    let pps = pps_rbsp(&p);
    for len in 0..pps.len() {
        assert!(parse_pps(&pps[..len]).is_err(), "PPS prefix {len}");
    }
    let c = SliceCfg {
        list_entry_l0: Some(vec![0]),
        use_integer_mv: true,
        qp_delta: 1,
        chroma: [1, 2],
        act: [3, 4, 5],
        cu_chroma_qp_offset: true,
        deblock: Some((1, -1)),
        ..SliceCfg::new(0)
    };
    round_trip(s, &p, &c);
    let (sps_map, pps_map) = maps(s, &p);
    let (rbsp, offset) = slice_rbsp(s, &p, &c);
    for len in 0..offset {
        let r = parse_slice_segment_header_with_data_offset(
            &rbsp[..len],
            &sps_map,
            &pps_map,
            NalUnitType::TrailR,
            None,
        );
        assert!(r.is_err(), "slice prefix {len}");
    }
}

// ---------------------------------------------------------------------------
// Synthetic stream against FFmpeg trace_headers
// ---------------------------------------------------------------------------

/// The parameter sets and slices of `hevc_synthetic_scc_headers.hevc`.
fn synthetic_parts() -> (SeqCfg, PicCfg, Vec<SliceCfg>) {
    let s = SeqCfg {
        curr_pic_ref: true,
        mvr: 2,
    };
    let p = PicCfg {
        slice_chroma_qp_offsets: true,
        lists_modification: true,
        chroma_qp_offset_list: true,
        deblocking_override: true,
        scc: Some(PpsSccExtension {
            pps_curr_pic_ref_enabled_flag: true,
            residual_adaptive_colour_transform_enabled_flag: true,
            pps_slice_act_qp_offsets_present_flag: true,
            pps_act_y_qp_offset_plus5: 3,
            pps_act_cb_qp_offset_plus5: -2,
            pps_act_cr_qp_offset_plus3: 9,
            pps_palette_predictor_initializers_present_flag: true,
            pps_num_palette_predictor_initializers: 2,
            monochrome_palette_flag: false,
            luma_bit_depth_entry_minus8: 0,
            chroma_bit_depth_entry_minus8: 0,
            pps_palette_predictor_initializers: vec![vec![16, 235], vec![128, 64], vec![128, 192]],
        }),
        ..PicCfg::default()
    };
    let slices = vec![
        SliceCfg {
            idr: true,
            qp_delta: 2,
            chroma: [1, -1],
            act: [-5, 3, -18],
            cu_chroma_qp_offset: true,
            ..SliceCfg::new(2)
        },
        SliceCfg {
            list_entry_l0: Some(vec![1]),
            use_integer_mv: true,
            qp_delta: -4,
            chroma: [-12, 12],
            act: [14, 19, -18],
            deblock: Some((-6, 6)),
            ..SliceCfg::new(1)
        },
        SliceCfg {
            list_entry_l0: None,
            use_integer_mv: false,
            qp_delta: 0,
            act: [1, 2, 3],
            cu_chroma_qp_offset: true,
            deblock: Some((3, -2)),
            ..SliceCfg::new(0)
        },
    ];
    (s, p, slices)
}

fn synthetic_stream() -> Vec<u8> {
    let (s, p, slices) = synthetic_parts();
    let mut out = annexb_nal(32, &vps_rbsp());
    out.extend(annexb_nal(33, &sps_rbsp(s)));
    out.extend(annexb_nal(34, &pps_rbsp(&p)));
    for c in &slices {
        out.extend(annexb_nal(
            if c.idr { 19 } else { 1 },
            &slice_rbsp(s, &p, c).0,
        ));
    }
    out
}

fn clip(name: &str) -> Vec<u8> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test_data");
    std::fs::read(root.join(name)).unwrap_or_else(|e| panic!("{name}: {e}"))
}

/// The checked-in file is this builder's output (set BITVUE_WRITE_SCC_HEADERS=<path> to write
/// it again), and its headers read as `ffmpeg -i hevc_synthetic_scc_headers.hevc -c copy
/// -bsf:v trace_headers -f null -` prints them.
#[test]
fn synthetic_scc_stream_matches_ffmpeg() {
    let built = synthetic_stream();
    if let Ok(path) = std::env::var("BITVUE_WRITE_SCC_HEADERS") {
        std::fs::write(path, &built).unwrap();
    }
    let data = clip("hevc_synthetic_scc_headers.hevc");
    assert_eq!(data, built);

    let stream = parse_hevc(&data).unwrap();
    let sps = stream.sps_map.get(&0).unwrap();
    let scc = sps.sps_extension.scc.as_ref().unwrap();
    assert!(scc.sps_curr_pic_ref_enabled_flag);
    assert_eq!(scc.motion_vector_resolution_control_idc, 2);
    let pps = stream.pps_map.get(&0).unwrap();
    let e = pps.scc.as_ref().unwrap();
    assert!(e.pps_curr_pic_ref_enabled_flag && e.residual_adaptive_colour_transform_enabled_flag);
    assert!(e.pps_slice_act_qp_offsets_present_flag);
    assert_eq!(
        (
            e.pps_act_y_qp_offset_plus5,
            e.pps_act_cb_qp_offset_plus5,
            e.pps_act_cr_qp_offset_plus3
        ),
        (3, -2, 9)
    );
    assert_eq!(e.pps_num_palette_predictor_initializers, 2);
    assert_eq!(
        e.pps_palette_predictor_initializers,
        [[16, 235], [128, 64], [128, 192]]
    );

    // FFmpeg's alignment_bit_equal_to_one at bits 58, 108, 63 of the NAL units (16 header
    // bits): slice_segment_data() at RBSP bytes 6, 12, 6
    let units = bitvue_hevc::nal::parse_nal_units(&data).unwrap();
    let offsets: Vec<usize> = stream
        .slices
        .iter()
        .map(|s| {
            let nal = &units[s.nal_index];
            parse_slice_segment_header_with_data_offset(
                &nal.payload,
                &stream.sps_map,
                &stream.pps_map,
                nal.header.nal_unit_type,
                None,
            )
            .unwrap()
            .1
        })
        .collect();
    assert_eq!(offsets, [6, 12, 6]);

    // FFmpeg: slice_type, num_pic_total_curr-dependent list_entry_l0, use_integer_mv_flag,
    // slice_qp_delta, slice_cb/cr_qp_offset, slice_act_y/cb/cr_qp_offset,
    // cu_chroma_qp_offset_enabled_flag, slice_beta/tc_offset_div2
    let h: Vec<&SliceHeader> = stream.slices.iter().map(|s| &s.header).collect();
    assert_eq!(h.len(), 3);
    let got: Vec<_> = h
        .iter()
        .map(|h| {
            (
                h.slice_type,
                h.ref_pic_list_modification
                    .as_ref()
                    .map(|m| m.list_entry_l0.clone()),
                h.use_integer_mv_flag,
                h.slice_qp_delta,
                (h.slice_cb_qp_offset, h.slice_cr_qp_offset),
                (
                    h.slice_act_y_qp_offset,
                    h.slice_act_cb_qp_offset,
                    h.slice_act_cr_qp_offset,
                ),
                h.cu_chroma_qp_offset_enabled_flag,
                (h.slice_beta_offset_div2, h.slice_tc_offset_div2),
            )
        })
        .collect();
    assert_eq!(
        got,
        [
            (
                SliceType::I,
                None,
                false,
                2,
                (1, -1),
                (-5, 3, -18),
                true,
                (0, 0)
            ),
            (
                SliceType::P,
                Some(vec![1]),
                true,
                -4,
                (-12, 12),
                (14, 19, -18),
                false,
                (-6, 6)
            ),
            (
                SliceType::B,
                Some(vec![]),
                false,
                0,
                (0, 0),
                (1, 2, 3),
                true,
                (3, -2)
            ),
        ]
    );
}

// ---------------------------------------------------------------------------
// Round trip
// ---------------------------------------------------------------------------

fn pps_scc_strategy() -> impl Strategy<Value = Option<PpsSccExtension>> {
    prop::option::of(
        (
            any::<(bool, bool, bool)>(),
            (-7i32..=17, -7i32..=17, -9i32..=15),
        )
            .prop_map(|((curr, act_on, slice_act), (y, cb, cr))| PpsSccExtension {
                pps_curr_pic_ref_enabled_flag: curr,
                residual_adaptive_colour_transform_enabled_flag: act_on,
                pps_slice_act_qp_offsets_present_flag: act_on && slice_act,
                pps_act_y_qp_offset_plus5: if act_on { y } else { 0 },
                pps_act_cb_qp_offset_plus5: if act_on { cb } else { 0 },
                pps_act_cr_qp_offset_plus3: if act_on { cr } else { 0 },
                ..PpsSccExtension::default()
            }),
    )
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    /// Any SCC configuration and slice header comes back field for field, with
    /// slice_segment_data() where the writer put it.
    #[test]
    fn scc_slice_headers_round_trip(
        (curr_pic_ref, mvr) in (any::<bool>(), 0u8..=2),
        flags in any::<(bool, bool, bool, bool, bool)>(),
        scc in pps_scc_strategy(),
        (slice_type, idr, list_mod) in (0u64..=2, any::<bool>(), any::<bool>()),
        (use_integer_mv, cu_chroma) in any::<(bool, bool)>(),
        qp_delta in -26i64..=25,
        chroma in prop::array::uniform2(-12i64..=12),
        act_sums in prop::array::uniform3(-12i64..=12),
        deblock in prop::option::of((-6i64..=6, -6i64..=6)),
        entry in 0u64..=1,
    ) {
        let s = SeqCfg { curr_pic_ref, mvr };
        // slice_act_x_qp_offset = (PpsActQpOffsetX + it) - PpsActQpOffsetX
        let act = match &scc {
            Some(e) => [
                act_sums[0] - i64::from(e.pps_act_y_qp_offset_plus5 - 5),
                act_sums[1] - i64::from(e.pps_act_cb_qp_offset_plus5 - 5),
                act_sums[2] - i64::from(e.pps_act_cr_qp_offset_plus3 - 3),
            ],
            None => act_sums,
        };
        let (chroma_offsets, lists_mod, chroma_list, deblocking, multilayer) = flags;
        let p = PicCfg {
            slice_chroma_qp_offsets: chroma_offsets,
            lists_modification: lists_mod,
            deblocking_override: deblocking,
            chroma_qp_offset_list: chroma_list,
            multilayer: multilayer && scc.is_some() && entry == 1,
            three_d: multilayer && deblocking,
            scc,
        };
        // An IDR picture has no RPS: with the current picture NumPicTotalCurr is 1 and list
        // entries would have no bits, so keep list modification to non-IDR slices.
        let c = SliceCfg {
            idr: idr && slice_type == 2,
            slice_type,
            list_entry_l0: list_mod.then(|| vec![entry]),
            use_integer_mv,
            qp_delta,
            chroma,
            act,
            cu_chroma_qp_offset: cu_chroma,
            deblock: deblock.filter(|_| deblocking),
        };
        round_trip(s, &p, &c);
    }
}

bitvue_test_alloc::install!();
