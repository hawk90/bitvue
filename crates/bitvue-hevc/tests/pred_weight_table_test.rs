//! pred_weight_table() (H.265 7.3.6.3) and the reference picture lists it depends on (8.3.4,
//! #935): luma_weight_lX_flag[i] / chroma_weight_lX_flag[i] are coded only when RefPicListX[i]
//! is not the current picture, which it can be with pps_curr_pic_ref_enabled_flag (SCC).
//!
//! - x265 clips with weighted P and B prediction (4:2:0 and 4:0:0) against FFmpeg 9.1
//!   `trace_headers`: every weight and offset of every slice, so the RefPicList construction
//!   changes nothing without the current picture.
//! - SCC slices by hand: FFmpeg reads the flags for every entry, so the expected lists come from
//!   a second implementation of 8.3.4 here that compares PicOrderCnt values, as the syntax table
//!   condition does (the decoder's own construction works on RPS positions).
//! - The 8.3.4 corner cases one by one, truncation at every byte, random RPS / long-term /
//!   list modification / list size configurations round trip.

use bitvue_hevc::slice::{parse_slice_segment_header_with_data_offset, PredWeightTable};
use bitvue_hevc::{
    parse_hevc, parse_pps, parse_sps, HevcError, NalUnitType, Pps, RefPicListEntry, SliceHeader,
    Sps,
};
use proptest::prelude::*;
use std::collections::HashMap;

// ---------------------------------------------------------------------------
// x265 clips against FFmpeg
// ---------------------------------------------------------------------------

fn clip(name: &str) -> Vec<u8> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test_data");
    std::fs::read(root.join(name)).unwrap_or_else(|e| panic!("{name}: {e}"))
}

/// (LumaWeight, luma_offset, [ChromaWeight; 2], [delta_chroma_offset; 2]) of one entry.
type Entry = (i16, i16, [i16; 2], [i32; 2]);
/// (luma_log2_weight_denom, delta_chroma_log2_weight_denom, list 0, list 1).
type Table = (u8, i8, Vec<Entry>, Vec<Entry>);

fn table(t: &PredWeightTable) -> Table {
    let list = |lw: &[i16], lo: &[i16], cw: &[[i16; 2]], co: &[[i32; 2]]| -> Vec<Entry> {
        (0..lw.len())
            .map(|i| (lw[i], lo[i], cw[i], co[i]))
            .collect()
    };
    (
        t.luma_log2_weight_denom,
        t.delta_chroma_log2_weight_denom,
        list(
            &t.luma_weight_l0,
            &t.luma_offset_l0,
            &t.chroma_weight_l0,
            &t.chroma_offset_l0,
        ),
        list(
            &t.luma_weight_l1,
            &t.luma_offset_l1,
            &t.chroma_weight_l1,
            &t.chroma_offset_l1,
        ),
    )
}

fn tables(name: &str) -> Vec<Option<Table>> {
    let s = parse_hevc(&clip(name)).unwrap();
    s.slices
        .iter()
        .map(|sl| sl.header.pred_weight_table.as_ref().map(table))
        .collect()
}

/// `ffmpeg -i hevc_x265_weighted_pred_64x64.hevc -c copy -bsf:v trace_headers -f null -`,
/// through the weight derivations of 7.4.7.3 (LumaWeightL0 = (1 << denom) + delta, ...).
#[test]
fn x265_weighted_pred_420_matches_ffmpeg() {
    let want: Vec<Option<Table>> = vec![
        None,
        None,
        Some((
            4,
            0,
            vec![(79, -63, [32, 33], [2, 8]), (16, 0, [16, 16], [0, 0])],
            vec![],
        )),
        Some((
            5,
            0,
            vec![(97, -33, [64, 64], [0, 1]), (32, 0, [32, 32], [0, 0])],
            vec![(20, 6, [19, 19], [0, 0])],
        )),
        Some((
            5,
            0,
            vec![(63, -15, [63, 62], [0, 0]), (32, 0, [32, 32], [0, 0])],
            vec![(21, 6, [21, 21], [0, 0]), (32, 0, [32, 32], [0, 0])],
        )),
        Some((
            6,
            0,
            vec![
                (85, -5, [85, 86], [0, 0]),
                (64, 0, [64, 64], [0, 0]),
                (64, 0, [64, 64], [0, 0]),
            ],
            vec![(52, 2, [51, 51], [0, 0])],
        )),
        Some((
            5,
            2,
            vec![
                (19, 7, [77, 77], [0, 0]),
                (32, 0, [128, 128], [0, 0]),
                (32, 0, [128, 128], [0, 0]),
            ],
            vec![],
        )),
        Some((
            7,
            0,
            vec![
                (128, 0, [128, 128], [0, 0]),
                (128, 0, [128, 128], [0, 0]),
                (128, 0, [128, 128], [0, 0]),
            ],
            vec![(127, 21, [128, 128], [0, 0])],
        )),
        Some((
            6,
            0,
            vec![(77, -3, [77, 77], [0, 0]), (64, 0, [64, 64], [0, 0])],
            vec![(77, -4, [77, 77], [0, 0]), (64, 0, [64, 64], [0, 0])],
        )),
        Some((
            6,
            1,
            vec![
                (51, 3, [103, 103], [0, 0]),
                (64, 0, [128, 128], [0, 0]),
                (64, 0, [128, 128], [0, 0]),
            ],
            vec![(86, -6, [128, 128], [0, 0])],
        )),
        None,
        Some((
            1,
            6,
            vec![
                (1, 8, [62, 65], [0, 0]),
                (2, 0, [128, 128], [0, 0]),
                (2, 0, [128, 128], [0, 0]),
            ],
            vec![],
        )),
    ];
    assert_eq!(tables("hevc_x265_weighted_pred_64x64.hevc"), want);
}

/// 4:0:0 (ChromaArrayType 0): no delta_chroma_log2_weight_denom and no chroma flags; the chroma
/// weights stay at 1 << 0.
#[test]
fn x265_weighted_pred_400_matches_ffmpeg() {
    let e = |lw: i16, lo: i16| (lw, lo, [1, 1], [0, 0]);
    let want: Vec<Option<Table>> = vec![
        None,
        None,
        Some((3, 0, vec![e(39, 1), e(8, 0)], vec![])),
        Some((0, 0, vec![e(3, 0), e(1, 0)], vec![e(1, -24)])),
        Some((0, 0, vec![e(2, 0), e(1, 0)], vec![e(1, -10), e(1, 0)])),
        Some((6, 0, vec![e(85, 0), e(64, 0), e(64, 0)], vec![e(51, 0)])),
        Some((7, 0, vec![e(77, 0), e(128, 0), e(128, 0)], vec![])),
        Some((
            7,
            0,
            vec![e(128, 0), e(128, 0), e(128, 0)],
            vec![e(127, 25)],
        )),
        Some((6, 0, vec![e(77, 0), e(64, 0)], vec![e(77, -1), e(64, 0)])),
        Some((6, 0, vec![e(51, 0), e(64, 0), e(64, 0)], vec![e(85, 0)])),
        Some((7, 0, vec![e(43, 0), e(128, 0), e(128, 0)], vec![])),
        Some((6, 0, vec![e(43, 0), e(64, 0), e(64, 0)], vec![e(126, 0)])),
    ];
    assert_eq!(tables("hevc_x265_weighted_pred_400_64x64.hevc"), want);
}

/// Without pps_curr_pic_ref_enabled_flag no entry is the current picture: the lists of the x265
/// clip hold only RPS pictures, as many as num_ref_idx_lX_active_minus1 + 1.
#[test]
fn x265_ref_pic_lists_hold_no_current_picture() {
    let s = parse_hevc(&clip("hevc_x265_weighted_pred_64x64.hevc")).unwrap();
    for sl in &s.slices {
        let h = &sl.header;
        let pps = &s.pps_map[&h.slice_pic_parameter_set_id];
        let sps = &s.sps_map[&pps.pps_seq_parameter_set_id];
        let (l0, l1) = h.ref_pic_lists(sps, pps);
        if h.is_intra() {
            assert!(l0.is_empty() && l1.is_empty());
            continue;
        }
        assert!(!l0.contains(&RefPicListEntry::CurrPic) && !l1.contains(&RefPicListEntry::CurrPic));
        assert_eq!(l0.len(), usize::from(h.num_ref_idx_l0_active()));
        assert_eq!(l1.len(), usize::from(h.num_ref_idx_l1_active()));
    }
}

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

    fn bytes(bits: &[bool]) -> Vec<u8> {
        bits.chunks(8)
            .map(|c| c.iter().fold(0u8, |acc, &b| (acc << 1) | b as u8) << (8 - c.len()))
            .collect()
    }

    /// rbsp_trailing_bits().
    fn finish(&self) -> Vec<u8> {
        let mut bits = self.bits.clone();
        bits.push(true);
        while !bits.len().is_multiple_of(8) {
            bits.push(false);
        }
        Self::bytes(&bits)
    }
}

fn ceil_log2(n: u32) -> u32 {
    32 - n.saturating_sub(1).leading_zeros()
}

// ---------------------------------------------------------------------------
// Parameter sets: 64x64, MaxPicOrderCntLsb 256, sps_max_dec_pic_buffering_minus1 15, long-term
// pictures allowed (none in the SPS), no RPS sets in the SPS, sps_scc_extension() with
// sps_curr_pic_ref_enabled_flag; the PPS sets weighted_pred_flag, weighted_bipred_flag,
// lists_modification_present_flag and (optionally) pps_curr_pic_ref_enabled_flag.
// ---------------------------------------------------------------------------

/// chroma_format_idc 0 (ChromaArrayType 0, no chroma weights) or 3; `high_precision`: 12-bit
/// with sps_range_extension() high_precision_offsets_enabled_flag (WpOffsetHalfRange 2048).
fn sps_rbsp(chroma_format_idc: u64, high_precision: bool) -> Vec<u8> {
    let mut w = BitWriter::default();
    w.u(4, 0).u(3, 0).flag(true);
    w.u(2, 0)
        .flag(false)
        .u(5, 9)
        .u(32, 1 << 22)
        .u(4, 0b1001)
        .u(44, 0)
        .u(8, 93);
    w.ue(0).ue(chroma_format_idc);
    if chroma_format_idc == 3 {
        w.flag(false); // separate_colour_plane_flag
    }
    w.ue(64).ue(64).flag(false);
    let bd = if high_precision { 4 } else { 0 };
    w.ue(bd).ue(bd).ue(4); // bit depths, log2_max_pic_order_cnt_lsb_minus4 4
    w.flag(false).ue(15).ue(0).ue(0); // sps_max_dec_pic_buffering_minus1 15
    w.ue(0).ue(3).ue(0).ue(3).ue(0).ue(0);
    w.flag(false).flag(false).flag(false).flag(false);
    w.ue(0); // num_short_term_ref_pic_sets
    w.flag(true).ue(0); // long_term_ref_pics_present_flag, num_long_term_ref_pics_sps
    w.flag(false).flag(false).flag(false); // temporal mvp, strong intra smoothing, vui
    w.flag(true)
        .flag(high_precision)
        .flag(false)
        .flag(false)
        .flag(true)
        .u(4, 0);
    if high_precision {
        // sps_range_extension(): only high_precision_offsets_enabled_flag
        w.u(6, 0).flag(true).u(2, 0);
    }
    w.flag(true).flag(false).u(2, 0).flag(false); // curr pic ref, no palette, mvr 0
    w.finish()
}

fn pps_rbsp(curr_pic_ref: bool) -> Vec<u8> {
    let mut w = BitWriter::default();
    w.ue(0).ue(0).flag(false).flag(false).u(3, 0);
    w.flag(false).flag(false).ue(0).ue(0);
    w.se(0).flag(false).flag(false).flag(false);
    w.se(0).se(0).flag(false);
    w.flag(true).flag(true); // weighted_pred_flag, weighted_bipred_flag
    w.flag(false).flag(false).flag(false); // bypass, tiles, wpp
    w.flag(false).flag(false); // loop filter across slices, deblocking control
    w.flag(false).flag(true).ue(0).flag(false); // scaling list, lists modification, ..
    w.flag(true)
        .flag(false)
        .flag(false)
        .flag(false)
        .flag(true)
        .u(4, 0);
    w.flag(curr_pic_ref).flag(false).flag(false);
    w.finish()
}

// ---------------------------------------------------------------------------
// Slices, and the reference lists by PicOrderCnt (8.3.2 / 8.3.4 written out separately)
// ---------------------------------------------------------------------------

const CURR_POC: i32 = 100;

/// Per entry: Some((delta_luma_weight, luma_offset)) when luma weights are coded.
type LumaWeights = Vec<Option<(i32, i32)>>;
/// Per entry: Some([(delta_chroma_weight, delta_chroma_offset); 2]) when chroma weights are coded.
type ChromaWeights = Vec<Option<[(i32, i32); 2]>>;

#[derive(Clone, Debug)]
struct SliceCfg {
    /// IDR_W_RADL (no RPS) instead of TRAIL_R.
    idr: bool,
    b: bool,
    /// (delta POC, used_by_curr_pic) of the negative pictures, closest first, and of the
    /// positive ones.
    s0: Vec<(i32, bool)>,
    s1: Vec<(i32, bool)>,
    /// (PocLsbLt, used_by_curr_pic_lt_flag) of the long-term pictures.
    lt: Vec<(u32, bool)>,
    curr_pic_ref: bool,
    /// 12-bit with high_precision_offsets_enabled_flag.
    high_precision: bool,
    num_active_minus1: [u8; 2],
    /// list_entry_l0 / list_entry_l1 when the list is modified (only written when
    /// NumPicTotalCurr > 1).
    list_entry: [Option<Vec<u32>>; 2],
    chroma: bool,
    luma_denom: u32,
    delta_chroma_denom: i32,
    /// Per list and entry: Some((delta_luma_weight, luma_offset)) to code luma weights, and
    /// Some([(delta_chroma_weight, delta_chroma_offset); 2]) for chroma. Ignored (and must be
    /// absent from the stream) where the entry is the current picture.
    luma: [LumaWeights; 2],
    chroma_w: [ChromaWeights; 2],
}

impl SliceCfg {
    fn num_pic_total_curr(&self) -> u32 {
        let used = |v: &[(i32, bool)]| v.iter().filter(|p| p.1).count() as u32;
        used(&self.s0)
            + used(&self.s1)
            + self.lt.iter().filter(|p| p.1).count() as u32
            + u32::from(self.curr_pic_ref)
    }

    fn modified(&self, list: usize) -> Option<&Vec<u32>> {
        self.list_entry[list]
            .as_ref()
            .filter(|_| self.num_pic_total_curr() > 1)
    }

    /// RefPicListX as POCs, in the form of the SCM reference decoder: the used pictures of
    /// each RPS part, then the current picture, indexed modulo NumPicTotalCurr (the same as
    /// repeating the candidates up to NumRpsCurrTempListX), and 8-9 for list 0.
    fn ref_pocs(&self, list: usize) -> Vec<i32> {
        let before: Vec<i32> = self
            .s0
            .iter()
            .filter(|p| p.1)
            .map(|p| CURR_POC + p.0)
            .collect();
        let after: Vec<i32> = self
            .s1
            .iter()
            .filter(|p| p.1)
            .map(|p| CURR_POC + p.0)
            .collect();
        let lt: Vec<i32> = self.lt.iter().filter(|p| p.1).map(|p| p.0 as i32).collect();
        let mut cand = if list == 0 {
            [before, after, lt].concat()
        } else {
            [after, before, lt].concat()
        };
        if self.curr_pic_ref {
            cand.push(CURR_POC);
        }
        let n = usize::from(self.num_active_minus1[list]) + 1;
        let mut out: Vec<i32> = match self.modified(list) {
            Some(e) => e.iter().map(|&i| cand[i as usize]).collect(),
            None => (0..n).map(|r| cand[r % cand.len()]).collect(),
        };
        if list == 0 && self.curr_pic_ref && self.modified(0).is_none() && cand.len() > n {
            out[n - 1] = CURR_POC;
        }
        out
    }

    fn lists(&self) -> usize {
        if self.b {
            2
        } else {
            1
        }
    }

    /// The weight table the parser should return.
    fn want(&self) -> Table {
        let cd = if self.chroma {
            (self.luma_denom as i32 + self.delta_chroma_denom) as u32
        } else {
            0
        };
        let mut lists: [Vec<Entry>; 2] = [vec![], vec![]];
        for (l, out) in lists.iter_mut().enumerate().take(self.lists()) {
            let pocs = self.ref_pocs(l);
            for (i, &poc) in pocs.iter().enumerate() {
                let coded = poc != CURR_POC;
                let (mut lw, mut lo) = (1i16 << self.luma_denom, 0i16);
                if let Some((dw, off)) = self.luma[l][i].filter(|_| coded) {
                    lw += dw as i16;
                    lo = off as i16;
                }
                let (mut cw, mut co) = ([1i16 << cd; 2], [0i32; 2]);
                if let Some(c) = self.chroma_w[l][i].filter(|_| coded && self.chroma) {
                    for j in 0..2 {
                        cw[j] += c[j].0 as i16;
                        co[j] = c[j].1;
                    }
                }
                out.push((lw, lo, cw, co));
            }
        }
        let [l0, l1] = lists;
        (
            self.luma_denom as u8,
            if self.chroma {
                self.delta_chroma_denom as i8
            } else {
                0
            },
            l0,
            l1,
        )
    }
}

fn slice_bits(c: &SliceCfg) -> BitWriter {
    let mut w = BitWriter::default();
    w.flag(true);
    if c.idr {
        w.flag(false);
    }
    w.ue(0).ue(if c.b { 0 } else { 1 });
    if !c.idr {
        w.u(8, CURR_POC as u64).flag(false); // slice_pic_order_cnt_lsb, explicit RPS
        w.ue(c.s0.len() as u64).ue(c.s1.len() as u64);
        let mut prev = 0;
        for &(d, used) in &c.s0 {
            w.ue((prev - d - 1) as u64).flag(used);
            prev = d;
        }
        prev = 0;
        for &(d, used) in &c.s1 {
            w.ue((d - prev - 1) as u64).flag(used);
            prev = d;
        }
        w.ue(c.lt.len() as u64);
        for &(lsb, used) in &c.lt {
            w.u(8, lsb.into()).flag(used).flag(false);
        }
    }
    w.flag(true).ue(c.num_active_minus1[0].into());
    if c.b {
        w.ue(c.num_active_minus1[1].into());
    }
    let total = c.num_pic_total_curr();
    if total > 1 {
        for l in 0..c.lists() {
            w.flag(c.modified(l).is_some());
            for &e in c.modified(l).into_iter().flatten() {
                w.u(ceil_log2(total), e.into());
            }
        }
    }
    if c.b {
        w.flag(false); // mvd_l1_zero_flag
    }
    // pred_weight_table()
    w.ue(c.luma_denom.into());
    if c.chroma {
        w.se(c.delta_chroma_denom.into());
    }
    for l in 0..c.lists() {
        let coded: Vec<bool> = c.ref_pocs(l).iter().map(|&p| p != CURR_POC).collect();
        for (i, &cd) in coded.iter().enumerate() {
            if cd {
                w.flag(c.luma[l][i].is_some());
            }
        }
        if c.chroma {
            for (i, &cd) in coded.iter().enumerate() {
                if cd {
                    w.flag(c.chroma_w[l][i].is_some());
                }
            }
        }
        for (i, &cd) in coded.iter().enumerate() {
            if !cd {
                continue;
            }
            if let Some((dw, off)) = c.luma[l][i] {
                w.se(dw.into()).se(off.into());
            }
            if c.chroma {
                for (dw, off) in c.chroma_w[l][i].into_iter().flatten() {
                    w.se(dw.into()).se(off.into());
                }
            }
        }
    }
    w.ue(0); // five_minus_max_num_merge_cand
    w.se(0); // slice_qp_delta
    w
}

fn slice_rbsp(c: &SliceCfg) -> (Vec<u8>, usize) {
    let mut w = slice_bits(c);
    w.flag(true);
    while !w.bits.len().is_multiple_of(8) {
        w.flag(false);
    }
    let offset = w.bits.len() / 8;
    let mut out = BitWriter::bytes(&w.bits);
    out.extend_from_slice(&[0xA5, 0x5A, 0x81, 0x80]);
    (out, offset)
}

fn maps(c: &SliceCfg) -> (HashMap<u8, Sps>, HashMap<u8, Pps>) {
    let sps = parse_sps(&sps_rbsp(if c.chroma { 3 } else { 0 }, c.high_precision)).unwrap();
    let pps = parse_pps(&pps_rbsp(c.curr_pic_ref)).unwrap();
    (HashMap::from([(0, sps)]), HashMap::from([(0, pps)]))
}

fn nal_type(c: &SliceCfg) -> NalUnitType {
    if c.idr {
        NalUnitType::IdrWRadl
    } else {
        NalUnitType::TrailR
    }
}

fn parse(c: &SliceCfg) -> Result<SliceHeader, HevcError> {
    let (sps, pps) = maps(c);
    let (rbsp, offset) = slice_rbsp(c);
    let (h, got) =
        parse_slice_segment_header_with_data_offset(&rbsp, &sps, &pps, nal_type(c), None)?;
    assert_eq!(got, offset, "slice_segment_data() offset");
    Ok(h)
}

/// The lists the parser builds, as POCs (each RPS entry mapped to its picture).
fn list_pocs(c: &SliceCfg, h: &SliceHeader) -> [Vec<i32>; 2] {
    let (sps, pps) = maps(c);
    let (l0, l1) = h.ref_pic_lists(&sps[&0], &pps[&0]);
    let used = |v: &[(i32, bool)]| -> Vec<i32> {
        v.iter().filter(|p| p.1).map(|p| CURR_POC + p.0).collect()
    };
    let (before, after) = (used(&c.s0), used(&c.s1));
    let lt: Vec<i32> = c.lt.iter().filter(|p| p.1).map(|p| p.0 as i32).collect();
    let poc = |e: &RefPicListEntry| match *e {
        RefPicListEntry::StCurrBefore(i) => before[usize::from(i)],
        RefPicListEntry::StCurrAfter(i) => after[usize::from(i)],
        RefPicListEntry::LtCurr(i) => lt[usize::from(i)],
        RefPicListEntry::CurrPic => CURR_POC,
    };
    [l0.iter().map(poc).collect(), l1.iter().map(poc).collect()]
}

fn round_trip(c: &SliceCfg) {
    let h = parse(c).unwrap_or_else(|e| panic!("{c:?}: {e}"));
    assert_eq!(h.num_pic_total_curr, c.num_pic_total_curr());
    let want_lists = [c.ref_pocs(0), if c.b { c.ref_pocs(1) } else { vec![] }];
    assert_eq!(list_pocs(c, &h), want_lists, "RefPicLists of {c:?}");
    let got = table(h.pred_weight_table.as_ref().expect("weight table"));
    assert_eq!(got, c.want(), "{c:?}");
}

/// A P slice with these RPS parts, every entry with luma and chroma weights.
fn cfg(s0: &[(i32, bool)], s1: &[(i32, bool)], lt: &[(u32, bool)], n0: u8) -> SliceCfg {
    let luma = |n: u8| {
        (0..=n)
            .map(|i| Some((i32::from(i) - 3, 10 * i32::from(i) - 20)))
            .collect::<Vec<_>>()
    };
    let chroma = |n: u8| {
        (0..=n)
            .map(|i| Some([(i32::from(i), -i32::from(i)), (-1, 5)]))
            .collect::<Vec<_>>()
    };
    SliceCfg {
        idr: false,
        b: false,
        s0: s0.to_vec(),
        s1: s1.to_vec(),
        lt: lt.to_vec(),
        curr_pic_ref: true,
        high_precision: false,
        num_active_minus1: [n0, 0],
        list_entry: [None, None],
        chroma: true,
        luma_denom: 6,
        delta_chroma_denom: -1,
        luma: [luma(14), luma(14)],
        chroma_w: [chroma(14), chroma(14)],
    }
}

// ---------------------------------------------------------------------------
// 8.3.4 corner cases
// ---------------------------------------------------------------------------

/// The current picture after the RPS pictures (one entry each) and, with fewer active entries
/// than candidates, in the last entry of list 0 (8-9): its flags are not coded.
#[test]
fn current_picture_entries_have_no_weight_flags() {
    // NumPicTotalCurr 3 (before, LT, curr), 2 active: 8-9 puts the current picture at entry 1
    let c = cfg(&[(-1, true)], &[], &[(7, true)], 1);
    assert_eq!(c.ref_pocs(0), [99, 100]);
    round_trip(&c);
    // 3 active: before, LT, curr
    let c = cfg(&[(-1, true)], &[], &[(7, true)], 2);
    assert_eq!(c.ref_pocs(0), [99, 7, 100]);
    round_trip(&c);
    // 6 active: the candidates repeat, current picture at 2 and 5
    let c = cfg(&[(-1, true)], &[], &[(7, true)], 5);
    assert_eq!(c.ref_pocs(0), [99, 7, 100, 99, 7, 100]);
    round_trip(&c);
    // 1 active of 2 candidates: 8-9 makes the only entry the current picture, no flags at all
    let c = cfg(&[(-2, true)], &[], &[], 0);
    assert_eq!(c.ref_pocs(0), [100]);
    round_trip(&c);
}

/// IDR with pps_curr_pic_ref_enabled_flag: NumPicTotalCurr 1, every entry is the current
/// picture; only the denominators are coded.
#[test]
fn idr_p_slice_refers_only_to_itself() {
    for n in [0, 3, 14] {
        let c = SliceCfg {
            idr: true,
            s0: vec![],
            lt: vec![],
            ..cfg(&[], &[], &[], n)
        };
        assert!(c.ref_pocs(0).iter().all(|&p| p == CURR_POC));
        round_trip(&c);
    }
}

/// Unused RPS pictures are not candidates; list 1 takes StCurrAfter first; 8-9 applies to
/// list 0 only.
#[test]
fn b_slice_lists_and_unused_pictures() {
    let mut c = cfg(
        &[(-1, false), (-3, true), (-4, true)],
        &[(2, true), (5, false), (6, true)],
        &[(9, false), (40, true)],
        3,
    );
    c.b = true;
    c.num_active_minus1 = [3, 3];
    // candidates L0: 97 96 102 106 40 100 (6 > 4 active): last entry replaced
    assert_eq!(c.ref_pocs(0), [97, 96, 102, 100]);
    // L1: 102 106 97 96 40 100, no 8-9
    assert_eq!(c.ref_pocs(1), [102, 106, 97, 96]);
    round_trip(&c);
    c.num_active_minus1 = [5, 7];
    assert_eq!(c.ref_pocs(0), [97, 96, 102, 106, 40, 100]);
    assert_eq!(c.ref_pocs(1), [102, 106, 97, 96, 40, 100, 102, 106]);
    round_trip(&c);
}

/// ref_pic_lists_modification(): the current picture is wherever list_entry points (several
/// times, or not at all), and 8-9 does not apply to a modified list 0.
#[test]
fn modified_lists_put_the_current_picture_where_list_entry_says() {
    let mut c = cfg(&[(-1, true), (-2, true)], &[(1, true)], &[], 3);
    c.b = true;
    c.num_active_minus1 = [3, 2];
    // candidates L0: 99 98 101 100, L1: 101 99 98 100 (NumPicTotalCurr 4: 2-bit entries)
    c.list_entry = [Some(vec![3, 3, 0, 3]), Some(vec![0, 1, 2])];
    assert_eq!(c.ref_pocs(0), [100, 100, 99, 100]);
    assert_eq!(c.ref_pocs(1), [101, 99, 98]);
    round_trip(&c);
    // modified list 0 without the current picture, with 1 active entry (8-9 would replace it)
    c.num_active_minus1 = [0, 0];
    c.list_entry = [Some(vec![2]), Some(vec![3])];
    assert_eq!(c.ref_pocs(0), [101]);
    assert_eq!(c.ref_pocs(1), [100]);
    round_trip(&c);
}

/// Without pps_curr_pic_ref_enabled_flag every entry codes its flags, as before #935.
#[test]
fn without_current_picture_reference_every_flag_is_coded() {
    let mut c = cfg(&[(-1, true)], &[(3, true)], &[(50, true)], 14);
    c.curr_pic_ref = false;
    c.b = true;
    c.num_active_minus1 = [14, 14];
    round_trip(&c);
    // Monochrome: no chroma syntax
    c.chroma = false;
    round_trip(&c);
}

/// Weights at the limits next to current-picture entries: delta_luma_weight -128 / 127,
/// luma_offset -128 / 127 and delta_chroma_offset -512 / 511 (WpOffsetHalfRange 128, 8-bit,
/// no high precision offsets), both denominators 0 and 7; one past them is rejected.
#[test]
fn weight_values_at_their_limits() {
    for (denom, delta) in [(0, 0), (7, 0), (0, 7), (7, -7)] {
        let mut c = cfg(&[(-1, true)], &[], &[], 3);
        c.luma_denom = denom;
        c.delta_chroma_denom = delta;
        // entries 1 and 3 are the current picture (99 100 99 100, 8-9 on the last)
        assert_eq!(c.ref_pocs(0), [99, 100, 99, 100]);
        c.luma[0] = vec![Some((-128, -128)), Some((5, 5)), Some((127, 127)), None];
        c.chroma_w[0] = vec![
            Some([(-128, -512), (127, 511)]),
            None,
            Some([(127, 511), (-128, -512)]),
            Some([(9, 9), (9, 9)]),
        ];
        round_trip(&c);
    }
    let base = || {
        let mut c = cfg(&[(-1, true)], &[], &[], 0);
        c.curr_pic_ref = false;
        c
    };
    for (luma, chroma, field) in [
        ((-129, 0), (0, 0), "delta_luma_weight"),
        ((128, 0), (0, 0), "delta_luma_weight"),
        ((0, -129), (0, 0), "luma_offset"),
        ((0, 128), (0, 0), "luma_offset"),
        ((0, 0), (-129, 0), "delta_chroma_weight"),
        ((0, 0), (128, 0), "delta_chroma_weight"),
        ((0, 0), (0, -513), "delta_chroma_offset"),
        ((0, 0), (0, 512), "delta_chroma_offset"),
    ] {
        let mut c = base();
        c.luma[0][0] = Some(luma);
        c.chroma_w[0][0] = Some([chroma, (0, 0)]);
        rejects(parse(&c), field);
    }
    // 12-bit with high_precision_offsets_enabled_flag: WpOffsetHalfRange 2048
    let mut c = base();
    c.high_precision = true;
    c.luma[0][0] = Some((0, -2048));
    c.chroma_w[0][0] = Some([(0, -8192), (0, 8191)]);
    round_trip(&c);
    c.luma[0][0] = Some((0, 2047));
    round_trip(&c);
    c.luma[0][0] = Some((0, 2048));
    rejects(parse(&c), "luma_offset");
    c.luma[0][0] = Some((0, 0));
    c.chroma_w[0][0] = Some([(0, 8192), (0, 0)]);
    rejects(parse(&c), "delta_chroma_offset");
}

fn rejects<T: std::fmt::Debug>(r: Result<T, HevcError>, field: &str) {
    match r {
        Err(HevcError::InvalidData(msg)) => assert!(msg.contains(field), "{field}: {msg}"),
        other => panic!("{field}: expected InvalidData, got {other:?}"),
    }
}

/// Every prefix of a slice header with current-picture entries in both lists fails.
#[test]
fn truncation_at_every_byte() {
    let mut c = cfg(&[(-1, true), (-5, true)], &[(4, true)], &[(30, true)], 4);
    c.b = true;
    c.num_active_minus1 = [4, 5];
    round_trip(&c);
    let (sps, pps) = maps(&c);
    let (rbsp, offset) = slice_rbsp(&c);
    for len in 0..offset {
        let r = parse_slice_segment_header_with_data_offset(
            &rbsp[..len],
            &sps,
            &pps,
            NalUnitType::TrailR,
            None,
        );
        assert!(r.is_err(), "prefix {len}");
    }
}

/// Reading every flag (the parse before #935) shifts the table: the same bits read with
/// pps_curr_pic_ref_enabled_flag 0 in the PPS give other weights or fail.
#[test]
fn reading_the_flags_of_current_picture_entries_misparses() {
    let c = cfg(&[(-1, true)], &[], &[(7, true)], 5);
    let (sps, _) = maps(&c);
    let wrong_pps = HashMap::from([(0, {
        let mut p = parse_pps(&pps_rbsp(true)).unwrap();
        p.scc = None;
        p
    })]);
    let (rbsp, _) = slice_rbsp(&c);
    let wrong = parse_slice_segment_header_with_data_offset(
        &rbsp,
        &sps,
        &wrong_pps,
        NalUnitType::TrailR,
        None,
    );
    // An error is a detected misparse too
    if let Ok((h, _)) = wrong {
        assert_ne!(
            h.pred_weight_table.as_ref().map(table),
            Some(c.want()),
            "the misparse happens to agree"
        );
    }
}

// ---------------------------------------------------------------------------
// Round trip
// ---------------------------------------------------------------------------

fn weights(n: usize) -> impl Strategy<Value = (LumaWeights, ChromaWeights)> {
    (
        prop::collection::vec(prop::option::of((-128i32..=127, -128i32..=127)), n),
        prop::collection::vec(
            prop::option::of(prop::array::uniform2((-128i32..=127, -512i32..=511))),
            n,
        ),
    )
}

fn slice_cfg() -> impl Strategy<Value = SliceCfg> {
    (
        // RPS: up to 4 negative / 4 positive pictures (distinct deltas), up to 3 long-term
        // pictures (lsb values that are no RPS or current POC lsb)
        prop::collection::btree_set(1i32..=20, 0..=4),
        prop::collection::btree_set(1i32..=20, 0..=4),
        prop::collection::btree_set(130u32..=250, 0..=3),
        prop::collection::vec(any::<bool>(), 11),
        (any::<bool>(), any::<bool>(), any::<bool>(), any::<bool>()),
        (0u8..=14, 0u8..=14),
        (0u32..=7, 0i32..=7),
        (
            prop::collection::vec(0u32..64, 15),
            prop::collection::vec(0u32..64, 15),
        ),
        (any::<bool>(), any::<bool>()),
        weights(15),
        weights(15),
    )
        .prop_map(
            |(
                s0,
                s1,
                lt,
                used,
                (idr, b, curr, chroma),
                (n0, n1),
                (ld, cd),
                (e0, e1),
                (m0, m1),
                w0,
                w1,
            )| {
                let mut s0: Vec<(i32, bool)> = s0.into_iter().map(|d| (-d, false)).collect();
                let mut s1: Vec<(i32, bool)> = s1.into_iter().map(|d| (d, false)).collect();
                let mut lt: Vec<(u32, bool)> = lt.into_iter().map(|l| (l, false)).collect();
                for (i, p) in s0.iter_mut().chain(s1.iter_mut()).enumerate() {
                    p.1 = used[i];
                }
                for (i, p) in lt.iter_mut().enumerate() {
                    p.1 = used[8 + i];
                }
                let idr = idr && curr;
                if idr {
                    (s0, s1, lt) = (vec![], vec![], vec![]);
                }
                let mut c = SliceCfg {
                    idr,
                    b,
                    s0,
                    s1,
                    lt,
                    curr_pic_ref: curr,
                    high_precision: false,
                    num_active_minus1: [n0, n1],
                    list_entry: [None, None],
                    chroma,
                    luma_denom: ld,
                    delta_chroma_denom: cd - ld as i32,
                    luma: [w0.0, w1.0],
                    chroma_w: [w0.1, w1.1],
                };
                // P and B slices need a picture to refer to
                if c.num_pic_total_curr() == 0 {
                    c.curr_pic_ref = true;
                }
                let total = c.num_pic_total_curr();
                let pick =
                    |e: Vec<u32>, n: u8| e[..=usize::from(n)].iter().map(|&x| x % total).collect();
                c.list_entry = [m0.then(|| pick(e0, n0)), (m1 && b).then(|| pick(e1, n1))];
                c
            },
        )
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1024))]

    /// Any RPS, long-term pictures, list sizes, list modification and weights: the lists match
    /// the PicOrderCnt construction, the weight table and the slice data offset come back.
    #[test]
    fn pred_weight_tables_round_trip(c in slice_cfg()) {
        round_trip(&c);
    }
}

bitvue_test_alloc::install!();
