//! The CABAC engine and the CTU walk against a CABAC encoder.
//!
//! The encoder is the arithmetic encoding process of H.264 9.3.4.2 / H.265 9.3.4.x (EncodeDecision,
//! EncodeBypass, EncodeTerminate, EncodeFlush with PutBit's outstanding bits), written here
//! from the spec, not from the decoder. Every bin the tests write is a syntax element of
//! 7.3.8.3–7.3.8.6 in the order the spec gives, with the ctxInc of 9.3.4.2.2 worked out by hand
//! for the picture at hand. A scan that reads one bin too many or too few desyncs, does not find
//! end_of_slice_segment_flag 1 or fails the rbsp_stop_one_bit check, so `reached_end` is the
//! oracle for the bin count.

use super::contexts::{self as c, Contexts, Ctx};
use super::engine::{Engine, RANGE_TAB_LPS, TRANS_IDX_LPS, TRANS_IDX_MPS};
use super::*;
use crate::pps::Pps;
use crate::slice::{SliceHeader, SliceType};
use crate::sps::{ChromaFormat, Sps};
use proptest::prelude::*;

/// The arithmetic encoder (H.264 9.3.4.2; H.265 uses the same engine).
struct Enc {
    low: u32,
    range: u32,
    outstanding: u32,
    first: bool,
    bits: Vec<bool>,
}

impl Enc {
    fn new() -> Self {
        Enc {
            low: 0,
            range: 510,
            outstanding: 0,
            first: true,
            bits: Vec::new(),
        }
    }

    fn put(&mut self, b: bool) {
        if self.first {
            self.first = false;
        } else {
            self.bits.push(b);
        }
        while self.outstanding > 0 {
            self.bits.push(!b);
            self.outstanding -= 1;
        }
    }

    fn renorm(&mut self) {
        while self.range < 256 {
            if self.low < 256 {
                self.put(false);
            } else if self.low >= 512 {
                self.low -= 512;
                self.put(true);
            } else {
                self.low -= 256;
                self.outstanding += 1;
            }
            self.range <<= 1;
            self.low <<= 1;
        }
    }

    fn decision(&mut self, ctx: &mut Ctx, bin: bool) {
        let (state, mps) = ctx;
        let lps = u32::from(RANGE_TAB_LPS[*state as usize][((self.range >> 6) & 3) as usize]);
        self.range -= lps;
        if u8::from(bin) != *mps {
            self.low += self.range;
            self.range = lps;
            if *state == 0 {
                *mps = 1 - *mps;
            }
            *state = TRANS_IDX_LPS[*state as usize];
        } else {
            *state = TRANS_IDX_MPS[*state as usize];
        }
        self.renorm();
    }

    fn bypass(&mut self, bin: bool) {
        self.low <<= 1;
        if bin {
            self.low += self.range;
        }
        if self.low >= 1024 {
            self.put(true);
            self.low -= 1024;
        } else if self.low < 512 {
            self.put(false);
        } else {
            self.low -= 512;
            self.outstanding += 1;
        }
    }

    /// EncodeTerminate; with `bin` 1 also EncodeFlush, whose last bit is the
    /// rbsp_stop_one_bit / alignment_bit_equal_to_one.
    fn terminate(&mut self, bin: bool) {
        self.range -= 2;
        if bin {
            self.low += self.range;
            self.range = 2;
            self.renorm();
            self.put((self.low >> 9) & 1 == 1);
            self.bits.push((self.low >> 8) & 1 == 1);
            self.bits.push(true);
        } else {
            self.renorm();
        }
    }

    /// The bits so far, zero-padded to a byte (rbsp_alignment_zero_bit / alignment zero bits).
    fn bytes(&self) -> Vec<u8> {
        let mut bits = self.bits.clone();
        while !bits.len().is_multiple_of(8) {
            bits.push(false);
        }
        bits.chunks(8)
            .map(|c| c.iter().fold(0u8, |a, &b| (a << 1) | u8::from(b)))
            .collect()
    }
}

// ---------------------------------------------------------------------------
// Engine round trip
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
enum Op {
    Decision(usize, bool),
    Bypass(bool),
    Terminate0,
}

fn op() -> impl Strategy<Value = Op> {
    prop_oneof![
        6 => (0usize..4, any::<bool>()).prop_map(|(c, b)| Op::Decision(c, b)),
        3 => any::<bool>().prop_map(Op::Bypass),
        1 => Just(Op::Terminate0),
    ]
}

proptest! {
    /// Whatever bins and context states go in, the decoder reads the same bins back, then the
    /// terminating bin 1 and the stop bit at the end of the written bytes.
    #[test]
    fn engine_reads_back_what_the_encoder_wrote(
        ops in prop::collection::vec(op(), 0..400),
        states in prop::array::uniform4((0u8..63, 0u8..2)),
        lead in 0usize..3,
    ) {
        let mut enc = Enc::new();
        let mut ectx = states;
        for o in &ops {
            match *o {
                Op::Decision(c, b) => enc.decision(&mut ectx[c], b),
                Op::Bypass(b) => enc.bypass(b),
                Op::Terminate0 => enc.terminate(false),
            }
        }
        enc.terminate(true);
        let mut data = vec![0xAB; lead];
        data.extend(enc.bytes());

        let mut dec = Engine::new(&data, lead).unwrap();
        let mut dctx = Contexts::new(0, 26);
        dctx.s[..4].copy_from_slice(&states);
        for o in &ops {
            match *o {
                Op::Decision(c, b) => prop_assert_eq!(dec.decision(&mut dctx, c).unwrap(), b),
                Op::Bypass(b) => prop_assert_eq!(dec.bypass().unwrap(), b),
                Op::Terminate0 => prop_assert!(!dec.terminate().unwrap()),
            }
        }
        prop_assert_eq!(&dctx.s[..4], &ectx[..]);
        prop_assert!(dec.terminate().unwrap());
        prop_assert_eq!(dec.finish().unwrap(), data.len());
    }
}

/// ivlOffset 510 and 511 at initialization are not allowed (9.3.2.5); 509 is.
#[test]
fn initialization_rejects_an_offset_of_510_and_511() {
    for (first9, ok) in [(509u16, true), (510, false), (511, false), (0, true)] {
        let data = [(first9 >> 1) as u8, ((first9 & 1) << 7) as u8];
        let r = Engine::new(&data, 0);
        assert_eq!(r.is_ok(), ok, "{first9}");
        if let Err(ScanError::Desync(msg)) = r {
            assert!(msg.contains(&first9.to_string()), "{msg}");
        }
    }
}

/// The 9-bit look-ahead may read up to OVERRUN_BITS past the data, no further.
#[test]
fn reads_past_the_end_stop_after_the_overrun_allowance() {
    let mut e = Engine::new(&[0], 0).unwrap();
    // Initialization read 9 bits: the byte and 1 past it. 15 more are allowed (16 in all).
    for _ in 0..15 {
        assert_eq!(e.read_bit().unwrap(), 0);
    }
    assert!(matches!(e.read_bit(), Err(ScanError::Desync(_))));
}

/// After the terminating bin the stop bit must be 1 and the bits after it to the byte boundary 0.
#[test]
fn finish_checks_the_stop_bit_and_the_alignment_zeros() {
    let mut enc = Enc::new();
    enc.bypass(true);
    enc.terminate(true);
    let good = enc.bytes();
    let stop_at = enc.bits.len() - 1;
    let decode = |data: &[u8]| -> Result<usize, ScanError> {
        let mut e = Engine::new(data, 0)?;
        e.bypass()?;
        if !e.terminate()? {
            return Ok(usize::MAX);
        }
        e.finish()
    };
    assert_eq!(decode(&good), Ok(good.len()));
    // The stop bit cleared: the terminating bin still decodes as 1 (only the last offset bit
    // changes), and finish refuses the 0.
    let mut no_stop = good.clone();
    no_stop[stop_at / 8] &= !(1 << (7 - stop_at % 8));
    assert!(
        matches!(decode(&no_stop), Err(ScanError::Desync(m)) if m.contains("stop / alignment bit"))
    );
    if stop_at % 8 != 7 {
        let mut bad = good.clone();
        bad[stop_at / 8] |= 1 << (7 - (stop_at + 1) % 8);
        assert!(
            matches!(decode(&bad), Err(ScanError::Desync(m)) if m.contains("alignment zero bit"))
        );
    }
}

// ---------------------------------------------------------------------------
// Slice scans of hand-written slice data
// ---------------------------------------------------------------------------

/// The encoder with the scan's context variables (same initialization, 9.3.2.2).
struct W {
    e: Enc,
    ctx: Contexts,
    out: Vec<u8>,
}

impl W {
    fn new(init_type: usize, qp: i32) -> Self {
        W {
            e: Enc::new(),
            ctx: Contexts::new(init_type, qp),
            out: Vec::new(),
        }
    }
    fn d(&mut self, idx: usize, bin: bool) -> &mut Self {
        self.e.decision(&mut self.ctx.s[idx], bin);
        self
    }
    fn b(&mut self, bin: bool) -> &mut Self {
        self.e.bypass(bin);
        self
    }
    fn t(&mut self, bin: bool) -> &mut Self {
        self.e.terminate(bin);
        self
    }
    /// end_of_subset_one_bit, byte_alignment() and a fresh engine for the next CTU row
    /// (contexts reset: the row above has no second CTB to synchronize from).
    fn next_row(&mut self, init_type: usize, qp: i32) {
        self.t(true);
        self.out.extend(self.e.bytes());
        self.e = Enc::new();
        self.ctx = Contexts::new(init_type, qp);
    }
    fn bytes(&mut self) -> Vec<u8> {
        let mut out = self.out.clone();
        out.extend(self.e.bytes());
        out
    }
}

const SKIP0: usize = c::CU_SKIP;
const SKIP1: usize = c::CU_SKIP + 1;
const SKIP2: usize = c::CU_SKIP + 2;
const SPLIT0: usize = c::SPLIT_CU;
const SAO_TYPE: usize = c::SAO_TYPE;
const SAO_MERGE: usize = c::SAO_MERGE;
const MERGE_IDX: usize = c::MERGE_IDX;
const PRED_MODE: usize = c::PRED_MODE;
const BYPASS: usize = c::TRANSQUANT_BYPASS;

/// A 4:2:0 8-bit SPS of `w`x`h` with MinCbLog2SizeY 3 and CtbLog2SizeY `ctb_log2`.
fn sps(w: u32, h: u32, ctb_log2: u8) -> Sps {
    let clip = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../test_data/hevc_x265_skip_wpp_sao_64x64.hevc"
    );
    let stream = crate::parse_hevc(&std::fs::read(clip).unwrap()).unwrap();
    let mut s = stream.sps_map[&0].clone();
    s.pic_width_in_luma_samples = w;
    s.pic_height_in_luma_samples = h;
    s.chroma_format_idc = ChromaFormat::Chroma420;
    s.separate_colour_plane_flag = false;
    s.bit_depth_luma_minus8 = 0;
    s.bit_depth_chroma_minus8 = 0;
    s.log2_min_luma_coding_block_size_minus3 = 0;
    s.log2_diff_max_min_luma_coding_block_size = ctb_log2.saturating_sub(3);
    // transform blocks 4x4..16x16, no transform tree depth, no PCM, no AMP
    s.log2_min_luma_transform_block_size_minus2 = 0;
    s.log2_diff_max_min_luma_transform_block_size = 2;
    s.max_transform_hierarchy_depth_inter = 0;
    s.max_transform_hierarchy_depth_intra = 0;
    s.pcm_enabled_flag = false;
    s.amp_enabled_flag = false;
    s
}

fn p_header() -> SliceHeader {
    SliceHeader {
        slice_type: SliceType::P,
        five_minus_max_num_merge_cand: 4, // MaxNumMergeCand 1: no merge_idx
        ..SliceHeader::default()
    }
}

/// initType of a P slice without cabac_init_flag, SliceQpY 26.
const P: usize = 1;
const QP: i32 = 26;

fn scan(sps: &Sps, pps: &Pps, h: &SliceHeader, data: &[u8]) -> Result<SliceScan, ScanError> {
    scan_slice(sps, pps, h, data, 0)
}

fn all_skip(n: u32) -> SliceScan {
    SliceScan {
        first_ctb: 0,
        ctus: n,
        reached_end: true,
    }
}

/// One all-skip 16x16 CTU (split_cu_flag 0, cu_skip_flag 1), no SAO, MaxNumMergeCand 1.
fn one_skip_ctu(w: &mut W) {
    w.d(SPLIT0, false).d(SKIP0, true);
}

/// sao( 0, 0 ) of a CTU without merge candidates: luma band offset, chroma edge offset.
/// `c_max` is (1 << (Min(bitDepth, 10) - 5)) - 1; the offsets use its two ends.
fn write_sao(w: &mut W, luma: bool, chroma: bool, chroma_present: bool, c_max: u32) {
    let offsets = |w: &mut W| {
        for a in [c_max, 0, 1, c_max] {
            for _ in 0..a {
                w.b(true);
            }
            if a < c_max {
                w.b(false);
            }
        }
    };
    if luma {
        w.d(SAO_TYPE, true).b(false); // SaoTypeIdx 1: band offset
        offsets(w);
        for sign in [true, false, true] {
            w.b(sign); // sao_offset_sign for the 3 non-zero offsets
        }
        for bit in [true, false, true, false, true] {
            w.b(bit); // sao_band_position
        }
    }
    if chroma && chroma_present {
        w.d(SAO_TYPE, true).b(true); // Cb SaoTypeIdx 2: edge offset
        offsets(w);
        w.b(false).b(true); // sao_eo_class_chroma
        offsets(w); // Cr: same type, its own offsets, no class
    }
}

/// SAO for every on / off combination of luma and chroma, with and without chroma planes
/// (monochrome, separate colour planes) and at 8, 10 and 12 bits (cMax 7, 31, 31).
#[test]
fn sao_reads_only_the_enabled_components() {
    let pps = Pps::default();
    for (luma, chroma) in [(true, true), (true, false), (false, true)] {
        for plane in ["420", "400", "separate"] {
            for bit_depth_minus8 in [0u8, 2, 4] {
                let mut s = sps(16, 16, 4);
                s.bit_depth_luma_minus8 = bit_depth_minus8;
                s.bit_depth_chroma_minus8 = bit_depth_minus8;
                match plane {
                    "400" => s.chroma_format_idc = ChromaFormat::Monochrome,
                    "separate" => {
                        s.chroma_format_idc = ChromaFormat::Chroma444;
                        s.separate_colour_plane_flag = true;
                    }
                    _ => {}
                }
                let h = SliceHeader {
                    slice_sao_luma_flag: luma,
                    slice_sao_chroma_flag: chroma,
                    ..p_header()
                };
                let c_max = (1u32 << (u32::from(bit_depth_minus8 + 8).min(10) - 5)) - 1;
                let mut w = W::new(P, QP);
                write_sao(&mut w, luma, chroma, plane == "420", c_max);
                one_skip_ctu(&mut w);
                w.t(true);
                let case = format!("luma {luma} chroma {chroma} {plane} {bit_depth_minus8}");
                let r = scan(&s, &pps, &h, &w.bytes());
                if plane == "separate" {
                    assert_eq!(r, Err(ScanError::Unsupported("separate colour planes")));
                } else {
                    assert_eq!(r, Ok(all_skip(1)), "{case}");
                }
            }
        }
    }
}

/// A 2x2-CTB (32x32, CTB 16) all-skip picture where every CTB has luma edge offset and chroma
/// band offset (Cb's SaoTypeIdx, which Cr takes over, differs from luma's), written with
/// contexts initialized at `qp`.
fn four_ctbs_luma_edge_chroma_band(qp: i32) -> Vec<u8> {
    let offsets = |w: &mut W| {
        for a in [7u32, 0, 1, 7] {
            for _ in 0..a {
                w.b(true);
            }
            if a < 7 {
                w.b(false);
            }
        }
    };
    let band_tail = |w: &mut W| {
        for sign in [false, true, true] {
            w.b(sign);
        }
        for bit in [true, true, false, false, true] {
            w.b(bit);
        }
    };
    let mut w = W::new(P, qp);
    for (addr, skip) in [(0u32, SKIP0), (1, SKIP1), (2, SKIP1), (3, SKIP2)] {
        if addr % 2 == 1 {
            w.d(SAO_MERGE, false);
        }
        if addr >= 2 {
            w.d(SAO_MERGE, false);
        }
        w.d(SAO_TYPE, true).b(true); // luma SaoTypeIdx 2: edge
        offsets(&mut w);
        w.b(true).b(false); // sao_eo_class_luma
        w.d(SAO_TYPE, true).b(false); // Cb SaoTypeIdx 1: band
        offsets(&mut w);
        band_tail(&mut w);
        offsets(&mut w); // Cr: band like Cb
        band_tail(&mut w);
        w.d(SPLIT0, false).d(skip, true).t(addr == 3);
    }
    w.bytes()
}

/// SaoTypeIdx[2] is SaoTypeIdx[1] (Cb), not the luma type (7.4.9.3.2).
#[test]
fn cr_takes_the_cb_sao_type() {
    let s = sps(32, 32, 4);
    let h = SliceHeader {
        slice_sao_luma_flag: true,
        slice_sao_chroma_flag: true,
        ..p_header()
    };
    let data = four_ctbs_luma_edge_chroma_band(QP);
    assert_eq!(scan(&s, &Pps::default(), &h, &data), Ok(all_skip(4)));
}

/// The contexts start from SliceQpY = 26 + init_qp_minus26 + slice_qp_delta (7-54, 9.3.2.2).
#[test]
fn contexts_are_initialized_at_slice_qp() {
    let s = sps(32, 32, 4);
    for (init_qp_minus26, slice_qp_delta) in [(5i8, -5i8), (-6, 0), (0, 9), (12, -2)] {
        let pps = Pps {
            init_qp_minus26,
            ..Pps::default()
        };
        let h = SliceHeader {
            slice_sao_luma_flag: true,
            slice_sao_chroma_flag: true,
            slice_qp_delta,
            ..p_header()
        };
        let qp = 26 + i32::from(init_qp_minus26) + i32::from(slice_qp_delta);
        let data = four_ctbs_luma_edge_chroma_band(qp);
        let case = format!("{init_qp_minus26} {slice_qp_delta}");
        assert_eq!(scan(&s, &pps, &h, &data), Ok(all_skip(4)), "{case}");
    }
}

/// sao_merge_left_flag needs a left CTB in the slice, sao_merge_up_flag one above in the slice
/// (7.3.8.3); a merged CTB has no other SAO syntax. 2x2 CTBs, slices starting at 0 and at 1.
#[test]
fn sao_merge_flags_follow_the_slice_start() {
    let s = sps(32, 32, 4);
    let pps = Pps::default();
    let h = |addr| SliceHeader {
        slice_sao_luma_flag: true,
        slice_segment_address: addr,
        first_slice_segment_in_pic_flag: addr == 0,
        ..p_header()
    };
    let band = |w: &mut W| {
        w.d(SAO_TYPE, true).b(false);
        for _ in 0..4 {
            w.b(false); // offsets 0: no signs
        }
        for _ in 0..5 {
            w.b(false);
        }
    };
    // Slice at 0: CTB 0 no merge flags; CTB 1 merge left 1; CTB 2 merge up 0 then SAO;
    // CTB 3 merge left 0, merge up 1.
    let mut w = W::new(P, QP);
    band(&mut w);
    w.d(SPLIT0, false).d(SKIP0, true).t(false);
    w.d(SAO_MERGE, true);
    w.d(SPLIT0, false).d(SKIP1, true).t(false);
    w.d(SAO_MERGE, false);
    band(&mut w);
    w.d(SPLIT0, false).d(SKIP1, true).t(false);
    w.d(SAO_MERGE, false).d(SAO_MERGE, true);
    w.d(SPLIT0, false).d(SKIP2, true).t(true);
    assert_eq!(scan(&s, &pps, &h(0), &w.bytes()), Ok(all_skip(4)));

    // Slice at 1: CTB 1 has its left neighbour outside the slice, CTB 2 the one above, so
    // neither reads a merge flag; CTB 3 reads both. CTB 2's left / above CUs are outside too.
    let mut w = W::new(P, QP);
    band(&mut w);
    w.d(SPLIT0, false).d(SKIP0, true).t(false);
    band(&mut w);
    w.d(SPLIT0, false).d(SKIP0, true).t(false);
    w.d(SAO_MERGE, false).d(SAO_MERGE, true);
    w.d(SPLIT0, false).d(SKIP2, true).t(true);
    let mut want = all_skip(3);
    want.first_ctb = 1;
    assert_eq!(scan(&s, &pps, &h(1), &w.bytes()), Ok(want));
}

/// A 24x24 picture of 16x16 CTBs: only CTB 0 fits, the others split implicitly into the 8x8
/// coding units that are inside the picture (7.3.8.4: no split_cu_flag, no CUs outside).
/// cu_skip_flag ctxInc counts the skipped left / above neighbours (9.3.4.2.2). The last coding
/// unit is skipped, or intra with no residual (part_mode, the most probable mode, chroma mode 4,
/// cbf_cb, cbf_cr and cbf_luma 0).
#[test]
fn ctbs_across_the_picture_edge_split_without_a_flag() {
    let s = sps(24, 24, 4);
    let pps = Pps::default();
    let write = |last_skip: bool| {
        let mut w = W::new(P, QP);
        w.d(SPLIT0, false).d(SKIP0, true).t(false); // CTB 0: one 16x16 CU
        w.d(SKIP1, true).d(SKIP2, true).t(false); // CTB 1: (16,0), (16,8)
        w.d(SKIP1, true).d(SKIP2, true).t(false); // CTB 2: (0,16), (8,16)
        w.d(SKIP2, last_skip); // CTB 3: (16,16)
        if !last_skip {
            w.d(PRED_MODE, true).d(c::PART_MODE, true);
            w.d(c::PREV_INTRA_LUMA, true).b(false);
            w.d(c::INTRA_CHROMA, false);
            w.d(c::CBF_CHROMA, false).d(c::CBF_CHROMA, false);
            w.d(c::CBF_LUMA + 1, false);
        }
        w.t(true);
        w.bytes()
    };
    for last_skip in [true, false] {
        let r = scan(&s, &pps, &p_header(), &write(last_skip));
        assert_eq!(r, Ok(all_skip(4)), "{last_skip}");
    }
}

/// merge_idx: TR with cMax MaxNumMergeCand - 1, the first bin context coded, the rest bypass
/// (9.3.3, Table 9-43); no bins at all when MaxNumMergeCand is 1.
#[test]
fn merge_idx_has_max_num_merge_cand_minus_1_bins_at_most() {
    let s = sps(16, 16, 4);
    let pps = Pps::default();
    for max in 1u32..=5 {
        for v in 0..max {
            let h = SliceHeader {
                five_minus_max_num_merge_cand: (5 - max) as u8,
                ..p_header()
            };
            let mut w = W::new(P, QP);
            w.d(SPLIT0, false).d(SKIP0, true);
            if max > 1 {
                w.d(MERGE_IDX, v > 0);
                for i in 1..max - 1 {
                    if i > v {
                        break;
                    }
                    w.b(i < v);
                }
            }
            w.t(true);
            assert_eq!(scan(&s, &pps, &h, &w.bytes()), Ok(all_skip(1)), "{max} {v}");
        }
    }
}

/// cu_transquant_bypass_flag comes before cu_skip_flag when the PPS enables it. The coding unit
/// is merged PART_2Nx2N but not skipped: rqt_root_cbf is not coded but inferred 1 (7.4.9.5), and
/// with cbf_cb and cbf_cr 0 at depth 0 of an inter coding unit cbf_luma is inferred 1 (7.4.9.8).
#[test]
fn transquant_bypass_flag_precedes_the_skip_flag() {
    let s = sps(16, 16, 4);
    let pps = Pps {
        transquant_bypass_enabled_flag: true,
        ..Pps::default()
    };
    for bypass in [false, true] {
        let mut w = W::new(P, QP);
        w.d(SPLIT0, false)
            .d(BYPASS, bypass)
            .d(SKIP0, false)
            .d(PRED_MODE, false)
            .d(c::PART_MODE, true) // PART_2Nx2N
            .d(c::MERGE_FLAG, true) // merged 2Nx2N: rqt_root_cbf inferred 1
            .d(c::CBF_CHROMA, false)
            .d(c::CBF_CHROMA, false) // cbf_luma not coded, inferred 1
            .d(c::LAST_X_PREFIX + 6, false)
            .d(c::LAST_Y_PREFIX + 6, false) // last position (0, 0) of the 16x16 block
            .d(c::GREATER1 + 1, false) // a DC level of 1
            .b(false) // its sign
            .t(true);
        assert_eq!(scan(&s, &pps, &p_header(), &w.bytes()), Ok(all_skip(1)));
    }
}

/// With wavefronts and a picture one CTB wide every CTB starts a row: end_of_subset_one_bit,
/// byte_alignment() and a new engine, and no CTB above-right to take contexts from (9.3.2.4),
/// so they are initialized again.
#[test]
fn wavefront_rows_one_ctb_wide_start_from_initialized_contexts() {
    let s = sps(16, 48, 4);
    let pps = Pps {
        entropy_coding_sync_enabled_flag: true,
        ..Pps::default()
    };
    let mut w = W::new(P, QP);
    one_skip_ctu(&mut w);
    w.t(false);
    w.next_row(P, QP);
    w.d(SPLIT0, false).d(SKIP1, true).t(false);
    w.next_row(P, QP);
    w.d(SPLIT0, false).d(SKIP1, true).t(true);
    assert_eq!(scan(&s, &pps, &p_header(), &w.bytes()), Ok(all_skip(3)));
}

/// end_of_subset_one_bit is 1 by definition (7.4.9.1): a 0 at the end of a CTU row is a desync,
/// not a substream that goes on (the walk stops at it, before the bits that follow).
#[test]
fn end_of_subset_one_bit_0_is_a_desync() {
    let s = sps(16, 32, 4);
    let pps = Pps {
        entropy_coding_sync_enabled_flag: true,
        ..Pps::default()
    };
    let mut w = W::new(P, QP);
    one_skip_ctu(&mut w);
    // end_of_slice_segment_flag 0, end_of_subset_one_bit 0, then a 1 that flushes the encoder
    w.t(false).t(false).t(true);
    assert_eq!(
        scan(&s, &pps, &p_header(), &w.bytes()),
        Err(ScanError::Desync(
            "end_of_subset_one_bit is 0 after CTB 0".to_string()
        ))
    );
}

/// CtbLog2SizeY outside 4..=6 only comes from a hand-built SPS; it is refused, not walked.
#[test]
fn ctb_sizes_outside_16_to_64_are_not_scanned() {
    let pps = Pps::default();
    for (ctb_log2, ok) in [(3u8, false), (4, true), (6, true), (7, false)] {
        let s = sps(64, 64, ctb_log2);
        let r = scan(&s, &pps, &p_header(), &[0x00, 0x00, 0x80]);
        assert_eq!(
            matches!(r, Err(ScanError::Unsupported(m)) if m.contains("7.4.3.2.1")),
            !ok,
            "{ctb_log2}: {r:?}"
        );
    }
}

/// rangeTabLps is pinned to Table 9-52 here: the encoder above uses the same table, so the
/// round-trip tests cannot catch a wrong entry, and FFmpeg prints no per-CU data for HEVC to
/// compare scans with. The values were checked against FFmpeg 9.1's `ff_h264_cabac_tables`
/// (libavcodec, the table both its H.264 and HEVC decoders use) and are the same as
/// bitvue-avc's Table 9-44, which `crates/bitvue-avc/tests/ffmpeg_mb_oracle_test.rs` checks
/// against FFmpeg's macroblock decode. Rows 41 and 42 read [17, 21, 24, 28] and [16, 20, 23, 26]
/// before #1130.
#[test]
fn range_tab_lps_is_table_9_52() {
    // Table 9-52, rows pStateIdx 0..=63, columns qRangeIdx 0..=3, as the spec prints it.
    #[rustfmt::skip]
    const TABLE_9_52: [[u8; 4]; 64] = [
        [128, 176, 208, 240], [128, 167, 197, 227], [128, 158, 187, 216], [123, 150, 178, 205],
        [116, 142, 169, 195], [111, 135, 160, 185], [105, 128, 152, 175], [100, 122, 144, 166],
        [95, 116, 137, 158], [90, 110, 130, 150], [85, 104, 123, 142], [81, 99, 117, 135],
        [77, 94, 111, 128], [73, 89, 105, 122], [69, 85, 100, 116], [66, 80, 95, 110],
        [62, 76, 90, 104], [59, 72, 86, 99], [56, 69, 81, 94], [53, 65, 77, 89],
        [51, 62, 73, 85], [48, 59, 69, 80], [46, 56, 66, 76], [43, 53, 63, 72],
        [41, 50, 59, 69], [39, 48, 56, 65], [37, 45, 54, 62], [35, 43, 51, 59],
        [33, 41, 48, 56], [32, 39, 46, 53], [30, 37, 43, 50], [29, 35, 41, 48],
        [27, 33, 39, 45], [26, 31, 37, 43], [24, 30, 35, 41], [23, 28, 33, 39],
        [22, 27, 32, 37], [21, 26, 30, 35], [20, 24, 29, 33], [19, 23, 27, 31],
        [18, 22, 26, 30], [17, 21, 25, 28], [16, 20, 23, 27], [15, 19, 22, 25],
        [14, 18, 21, 24], [14, 17, 20, 23], [13, 16, 19, 22], [12, 15, 18, 21],
        [12, 14, 17, 20], [11, 14, 16, 19], [11, 13, 15, 18], [10, 12, 15, 17],
        [10, 12, 14, 16], [9, 11, 13, 15], [9, 11, 12, 14], [8, 10, 12, 14],
        [8, 9, 11, 13], [7, 9, 11, 12], [7, 9, 10, 12], [7, 8, 10, 11],
        [6, 8, 9, 11], [6, 7, 9, 10], [6, 7, 8, 9], [2, 2, 2, 2],
    ];
    for (p, (ours, spec)) in RANGE_TAB_LPS.iter().zip(TABLE_9_52.iter()).enumerate() {
        assert_eq!(ours, spec, "rangeTabLps[{p}]");
    }
    // Every column falls (or stays) with pStateIdx and every row rises with qRangeIdx.
    for p in 0..64 {
        assert!(RANGE_TAB_LPS[p].windows(2).all(|w| w[0] <= w[1]), "row {p}");
        if p > 0 {
            assert!(
                (0..4).all(|q| RANGE_TAB_LPS[p][q] <= RANGE_TAB_LPS[p - 1][q]),
                "row {p}"
            );
        }
    }
}
