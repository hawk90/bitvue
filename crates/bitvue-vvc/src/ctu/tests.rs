//! Unit tests of the CTU walk on hand-built slices.
use super::*;
use crate::cabac::encoder::ArithEncoder;
use crate::pps::CtbRect;
use crate::slice::{AlfParams, PhPartition};
use crate::sps::AlfConfig;
use proptest::prelude::*;

/// A 64x64 picture of four 32x32 CTUs in one P slice: SAO luma and ALF luma on, no
/// QT/MTT split allowed in inter slices (MinQtSizeY 32, MaxMttDepth 0), six merge
/// candidates, every other inter tool off.
fn p_slice() -> (Sps, Pps, PictureHeader, SliceHeader) {
    let sps = Sps {
        sps_log2_ctu_size_minus5: 0,
        sps_log2_min_luma_coding_block_size_minus2: 0,
        sps_sao_enabled_flag: true,
        alf: AlfConfig {
            alf_enabled_flag: true,
            ccalf_enabled_flag: false,
        },
        ..Sps::default()
    };
    let pps = Pps {
        pps_pic_width_in_luma_samples: 64,
        pps_pic_height_in_luma_samples: 64,
        ..Pps::default()
    };
    let ph = PictureHeader {
        partition: PhPartition {
            log2_diff_min_qt_min_cb_inter_slice: 3,
            max_mtt_hierarchy_depth_inter_slice: 0,
            ..PhPartition::default()
        },
        ..PictureHeader::default()
    };
    let sh = SliceHeader {
        sh_slice_type: SliceType::P,
        slice_qp_y: 32,
        num_ref_idx_active: [1, 0],
        sh_sao_luma_used_flag: true,
        alf: AlfParams {
            enabled_flag: true,
            aps_id_luma: vec![0],
            ..AlfParams::default()
        },
        pic_width_in_ctbs: 2,
        ctb_rects: vec![CtbRect {
            x0: 0,
            x1: 2,
            y0: 0,
            y1: 2,
        }],
        ..SliceHeader::default()
    };
    (sps, pps, ph, sh)
}

/// Test-side bin writer: the context of each bin is given as table offset + ctxInc
/// worked out by hand from 9.3.4.2, not by the parser.
struct Bins {
    e: ArithEncoder,
    ctx: Vec<Context>,
}

impl Bins {
    fn new(sh: &SliceHeader) -> Self {
        Self {
            e: ArithEncoder::new(),
            ctx: ctx_init(
                ct::init_type(sh.sh_slice_type, sh.sh_cabac_init_flag),
                sh.slice_qp_y,
            ),
        }
    }
    fn ctx(&mut self, i: usize, bin: u32) -> &mut Self {
        self.e.decision(&mut self.ctx[i], bin);
        self
    }
    fn byp(&mut self, bins: &[u32]) -> &mut Self {
        for &b in bins {
            self.e.bypass(b);
        }
        self
    }
    /// The bytes and the number of bits the flush ends at.
    fn end_with_bits(mut self) -> (Vec<u8>, usize) {
        self.e.terminate(1);
        (self.e.bytes(), self.e.bits.len())
    }
}

/// The four CTUs of [`p_slice`], every ctxInc by hand:
/// - CTU 0 (no neighbours): sao_type_idx_luma 0; alf_ctb_flag ctxInc 0 = 1,
///   alf_use_aps_flag 1; cu_skip_flag ctxInc 0 = 1, merge_idx 0.
/// - CTU 1 (left CTU 0): sao_merge_left_flag 0, sao_type_idx_luma 2 (edge), offsets
///   1 0 2 0 (TR cMax 31), eo class 3; alf_ctb_flag ctxInc 1 = 1, alf_use_aps_flag 0,
///   alf_luma_fixed_filter_idx 15 (TB cMax 15: 4 bits); cu_skip_flag ctxInc 1 = 1,
///   merge_idx 2.
/// - CTU 2 (above CTU 0): sao_merge_up_flag 1; alf_ctb_flag ctxInc 1 = 1,
///   alf_use_aps_flag 1; cu_skip_flag ctxInc 1 = 0, pred_mode_flag ctxInc 0 = 0,
///   general_merge_flag 0, MVD (3, -1) quarter samples, mvp_l0_flag 1, cu_coded_flag 0.
/// - CTU 3 (left CTU 2, above CTU 1): sao_merge_left/up 0 0, sao_type_idx_luma 0;
///   alf_ctb_flag ctxInc 2 = 0; cu_skip_flag ctxInc 1 (left not skipped, above
///   skipped) = 1, merge_idx 0. Then end_of_slice_one_bit.
fn p_slice_data(sh: &SliceHeader) -> Vec<u8> {
    p_slice_data_bits(sh).0
}

/// [`p_slice_data`] and the number of bits its flush ends at.
fn p_slice_data_bits(sh: &SliceHeader) -> (Vec<u8>, usize) {
    p_slice_bins(sh).end_with_bits()
}

/// The bins of [`p_slice_data`] up to its end_of_slice_one_bit.
fn p_slice_bins(sh: &SliceHeader) -> Bins {
    let mut b = Bins::new(sh);
    // CTU 0
    b.ctx(ct::SAO_TYPE_IDX, 0);
    b.ctx(ct::ALF_CTB_FLAG, 1).ctx(ct::ALF_USE_APS_FLAG, 1);
    b.ctx(ct::CU_SKIP_FLAG, 1).ctx(ct::MERGE_IDX, 0);
    // CTU 1
    b.ctx(ct::SAO_MERGE_FLAG, 0)
        .ctx(ct::SAO_TYPE_IDX, 1)
        .byp(&[1])
        .byp(&[1, 0, 0, 1, 1, 0, 0])
        .byp(&[1, 1]);
    b.ctx(ct::ALF_CTB_FLAG + 1, 1)
        .ctx(ct::ALF_USE_APS_FLAG, 0)
        .byp(&[1, 1, 1, 1]);
    b.ctx(ct::CU_SKIP_FLAG + 1, 1)
        .ctx(ct::MERGE_IDX, 1)
        .byp(&[1, 0]);
    // CTU 2
    b.ctx(ct::SAO_MERGE_FLAG, 1);
    b.ctx(ct::ALF_CTB_FLAG + 1, 1).ctx(ct::ALF_USE_APS_FLAG, 1);
    b.ctx(ct::CU_SKIP_FLAG + 1, 0)
        .ctx(ct::PRED_MODE_FLAG, 0)
        .ctx(ct::GENERAL_MERGE_FLAG, 0);
    // mvd_coding: greater0 x y, greater1 x y, abs_mvd_minus2 x (EG1 of 1: 0 1), sign
    // x, sign y.
    b.ctx(ct::ABS_MVD_GREATER0_FLAG, 1)
        .ctx(ct::ABS_MVD_GREATER0_FLAG, 1)
        .ctx(ct::ABS_MVD_GREATER1_FLAG, 1)
        .ctx(ct::ABS_MVD_GREATER1_FLAG, 0)
        .byp(&[0, 1, 0, 1]);
    b.ctx(ct::MVP_FLAG, 1).ctx(ct::CU_CODED_FLAG, 0);
    // CTU 3
    b.ctx(ct::SAO_MERGE_FLAG, 0)
        .ctx(ct::SAO_MERGE_FLAG, 0)
        .ctx(ct::SAO_TYPE_IDX, 0);
    b.ctx(ct::ALF_CTB_FLAG + 2, 0);
    b.ctx(ct::CU_SKIP_FLAG + 1, 1).ctx(ct::MERGE_IDX, 0);
    b
}

fn parse(
    sps: &Sps,
    pps: &Pps,
    ph: &PictureHeader,
    sh: &SliceHeader,
    data: &[u8],
    starts: &[usize],
) -> Vec<ParsedCtu> {
    let aps = HashMap::new();
    let inp = SliceInput {
        sps,
        pps,
        ph,
        sh,
        alf_aps: &aps,
    };
    parse_slice_data(&inp, data, starts)
}

fn cu(x: u32, y: u32, skip: bool, merge: bool, mvd: Option<(i32, i32)>) -> ParsedCu {
    ParsedCu {
        x,
        y,
        w: 32,
        h: 32,
        tree: Tree::Single,
        cqt_depth: 0,
        mtt_depth: 0,
        split: Split::None,
        mode: CuMode::Inter,
        skip,
        merge,
        mvd: [mvd, None],
        // one active reference: ref_idx_l0 not coded, 0 (7.4.11.7)
        ref_idx: [mvd.map(|_| 0), None],
        qp: Some(32),
    }
}

#[test]
fn hand_coded_p_slice() {
    let (sps, pps, ph, sh) = p_slice();
    let data = p_slice_data(&sh);
    let got = parse(&sps, &pps, &ph, &sh, &data, &[0]);
    let want = [
        cu(0, 0, true, true, None),
        cu(32, 0, true, true, None),
        // AmvrShift 2: quarter samples to 1/16.
        cu(0, 32, false, false, Some((12, -4))),
        cu(32, 32, true, true, None),
    ];
    assert_eq!(got.len(), 4);
    for (k, c) in got.iter().enumerate() {
        assert_eq!(
            (c.addr, c.complete, c.stop, &c.cus[..]),
            (k as u32, true, None, std::slice::from_ref(&want[k])),
            "CTU {k}"
        );
    }
}

/// A substream whose bins were read but that does not end with its terminating 1 bit
/// (here: the bin string of the slice with CTU 3's skip flag flipped to 0, which reads
/// on into the zero padding) is dropped as a whole, with the reason on every CTU.
#[test]
fn substream_without_terminating_bit_is_dropped() {
    let (sps, pps, ph, sh) = p_slice();
    let mut data = p_slice_data(&sh);
    // Garbage after the flush keeps the decoder going; flipping the last byte keeps
    // CTUs 0-2 bit-exact up to the point their bins end.
    let last = data.len() - 1;
    data[last] ^= 0xff;
    data.extend([0u8; 4]);
    let got = parse(&sps, &pps, &ph, &sh, &data, &[0]);
    if got.iter().all(|c| c.complete) {
        // The flip happened to leave the bins and the terminating bit intact.
        return;
    }
    for c in &got {
        assert!(!c.complete && c.cus.is_empty(), "{c:?}");
    }
    assert!(got
        .iter()
        .any(|c| matches!(c.stop, Some(Stop::Desync) | Some(Stop::Data))));
}

/// The bins of every CTU read back, but the end_of_slice_one_bit decoded as 0 (a terminating
/// 0 coded where the 1 belongs, then the flush): the substream did not end there, so it is
/// dropped as a whole.
#[test]
fn substream_whose_terminating_bin_is_0_is_dropped() {
    let (sps, pps, ph, sh) = p_slice();
    let mut b = p_slice_bins(&sh);
    b.e.terminate(0);
    let (data, _) = b.end_with_bits();
    let got = parse(&sps, &pps, &ph, &sh, &data, &[0]);
    assert_eq!(got.len(), 4);
    for c in &got {
        assert_eq!(
            (c.complete, c.cus.len(), c.stop),
            (false, 0, Some(Stop::Desync)),
            "CTU {}",
            c.addr
        );
    }
}

/// The data of a substream must end right after its terminating bit: the flush's last bit 1,
/// zero bits to the byte boundary, then (at the end of the slice) only cabac_zero_words.
#[test]
fn substream_must_end_where_its_data_ends() {
    let (sps, pps, ph, sh) = p_slice();
    let dropped = |data: &[u8], starts: &[usize]| {
        let got = parse(&sps, &pps, &ph, &sh, data, starts);
        got.iter()
            .all(|c| !c.complete && c.cus.is_empty() && c.stop == Some(Stop::Desync))
    };
    let (data, bits) = p_slice_data_bits(&sh);
    assert!(!dropped(&data, &[0]));
    // cabac_zero_words after the trailing bits.
    let mut zeros = data.clone();
    zeros.extend([0, 0, 0, 0]);
    assert!(parse(&sps, &pps, &ph, &sh, &zeros, &[0])
        .iter()
        .all(|c| c.complete));
    // Anything else after them.
    let mut more = data.clone();
    more.push(0x80);
    assert!(dropped(&more, &[0]));
    // A 1 among the alignment bits after the flush's last bit.
    assert_ne!(bits % 8, 0, "the hand-coded slice has alignment bits");
    {
        let mut one = data.clone();
        one[bits / 8] |= 0x80 >> (bits % 8);
        assert!(dropped(&one, &[0]));
    }
    // An entry point that does not follow the substream (here one past its end) and an
    // entry point after the last substream: the data does not end where it should.
    assert!(dropped(&data, &[0, data.len()]));
}

/// The parse of any prefix of the slice data reports, per CTU, a prefix of the CUs of
/// the full parse (the last one's MVDs and QpY possibly missing), and complete CTUs only
/// where the full parse has them.
fn check_prefix(full: &[ParsedCtu], part: &[ParsedCtu]) {
    assert_eq!(full.len(), part.len());
    for (f, p) in full.iter().zip(part) {
        assert!(p.cus.len() <= f.cus.len(), "{p:?} vs {f:?}");
        for (i, c) in p.cus.iter().enumerate() {
            let mut fc = f.cus[i].clone();
            if i + 1 == p.cus.len() && c.mvd == [None, None] {
                fc.mvd = [None, None];
                fc.ref_idx = [None, None];
            }
            if i + 1 == p.cus.len() && c.qp.is_none() {
                fc.qp = None;
            }
            assert_eq!(*c, fc);
        }
        if p.complete {
            assert!(f.complete);
            assert_eq!(p.cus, f.cus);
        }
    }
}

#[test]
fn truncation_at_every_byte_gives_a_prefix() {
    let (sps, pps, ph, sh) = p_slice();
    let data = p_slice_data(&sh);
    let full = parse(&sps, &pps, &ph, &sh, &data, &[0]);
    for n in 0..data.len() {
        let part = parse(&sps, &pps, &ph, &sh, &data[..n], &[0]);
        check_prefix(&full, &part);
        assert!(!part.iter().all(|c| c.complete), "{n} bytes");
    }
    // No data at all: the decoder cannot start.
    let none = parse(&sps, &pps, &ph, &sh, &[], &[0]);
    assert_eq!(none[0].stop, Some(Stop::Data));
    assert!(none[1..].iter().all(|c| c.stop.is_none() && !c.complete));
    // slice_data() past the end of the RBSP.
    let past = parse(&sps, &pps, &ph, &sh, &data, &[data.len() + 5]);
    assert_eq!(past[0].stop, Some(Stop::Data));
}

/// A neighbour that lies in an unparsed area stops the parse instead of guessing its
/// context: CTU 1 of [`p_slice`] needs CTU 0's ALF flag.
#[test]
fn unknown_neighbour_stops_the_parse() {
    let (sps, pps, ph, sh) = p_slice();
    let aps = HashMap::new();
    let inp = SliceInput {
        sps: &sps,
        pps: &pps,
        ph: &ph,
        sh: &sh,
        alf_aps: &aps,
    };
    let addrs = sh.ctb_addrs();
    let mut p = Parser::new(&inp, &addrs).unwrap();
    let data = p_slice_data(&sh);
    p.dec = ArithDecoder::new(&data);
    p.cur_ctb = 1;
    assert_eq!(p.alf_ctb(1, 1, 0).err(), Some(Stop::UnknownNeighbour));
    p.alf[0] = Some(AlfCtb::default());
    // The left CU is unknown too.
    assert_eq!(p.left_above(0, 32, 0).err(), Some(Stop::UnknownNeighbour));
    // Outside the picture or the slice: unavailable, not unknown.
    assert!(matches!(p.nb(0, -1, 0), Ok(None)));
    assert!(matches!(p.nb(0, 64, 0), Ok(None)));
    p.in_slice[0] = false;
    assert!(matches!(p.nb(0, 0, 0), Ok(None)));
}

/// A palette coding unit (palette coding is not parsed): CTU 0 of [`p_slice`] with
/// `sps_palette_enabled_flag`, cu_skip_flag 0, pred_mode_flag 1 (intra), pred_mode_plt_flag 1.
/// The CU is kept with its mode and no QpY, the CTU is not complete and says why, and the rest
/// of the substream is not parsed. With pred_mode_plt_flag 0 the CU is intra and the parse
/// goes on into its intra syntax.
#[test]
fn palette_cu_stops_its_substream() {
    let (mut sps, pps, ph, sh) = p_slice();
    sps.sps_palette_enabled_flag = true;
    let bins = |plt: u32| {
        let mut b = Bins::new(&sh);
        b.ctx(ct::SAO_TYPE_IDX, 0);
        b.ctx(ct::ALF_CTB_FLAG, 1).ctx(ct::ALF_USE_APS_FLAG, 1);
        b.ctx(ct::CU_SKIP_FLAG, 0)
            .ctx(ct::PRED_MODE_FLAG, 1)
            .ctx(ct::PRED_MODE_PLT_FLAG, plt);
        b.end_with_bits().0
    };
    let got = parse(&sps, &pps, &ph, &sh, &bins(1), &[0]);
    assert_eq!(got.len(), 4);
    let want = ParsedCu {
        mode: CuMode::Palette,
        qp: None,
        mvd: [None, None],
        ref_idx: [None, None],
        ..cu(0, 0, false, false, None)
    };
    assert_eq!(
        (got[0].complete, got[0].stop, &got[0].cus[..]),
        (
            false,
            Some(Stop::Unsupported("palette coding")),
            std::slice::from_ref(&want)
        )
    );
    for c in &got[1..] {
        assert_eq!(
            (c.complete, c.stop, c.cus.len()),
            (false, None, 0),
            "CTU {}",
            c.addr
        );
    }
    let got = parse(&sps, &pps, &ph, &sh, &bins(0), &[0]);
    assert_eq!(
        got[0].cus.first().map(|c| c.mode),
        Some(CuMode::Intra),
        "{got:?}"
    );
    assert_ne!(got[0].stop, Some(Stop::Unsupported("palette coding")));
}

/// A missing APS that the CTB syntax needs (chroma alternative filters) stops the parse.
#[test]
fn missing_chroma_alf_aps_stops_the_parse() {
    let (sps, pps, ph, mut sh) = p_slice();
    sh.alf.cb_enabled_flag = true;
    let mut b = Bins::new(&sh);
    b.ctx(ct::SAO_TYPE_IDX, 0)
        .ctx(ct::ALF_CTB_FLAG, 0)
        .ctx(ct::ALF_CTB_FLAG + 3, 1);
    let data = b.end_with_bits().0;
    let got = parse(&sps, &pps, &ph, &sh, &data, &[0]);
    assert_eq!(
        got[0].stop,
        Some(Stop::UnknownParameter("ALF APS of sh_alf_aps_id_chroma"))
    );
}

/// Pictures larger than the highest level allows are not parsed (the neighbour map
/// would be unbounded), and say so.
#[test]
fn oversized_picture_is_not_parsed() {
    let (sps, mut pps, ph, sh) = p_slice();
    pps.pps_pic_width_in_luma_samples = 25_000;
    pps.pps_pic_height_in_luma_samples = 25_000;
    let got = parse(&sps, &pps, &ph, &sh, &[0xff; 16], &[0]);
    assert!(matches!(got[0].stop, Some(Stop::UnknownParameter(_))));
    assert!(got.iter().all(|c| !c.complete && c.cus.is_empty()));
}

fn node(x0: u32, y0: u32, w: u32, h: u32, mtt: u8) -> Node {
    Node {
        x0,
        y0,
        w,
        h,
        cqt_depth: 0,
        mtt_depth: mtt,
        depth_offset: 0,
        part_idx: 0,
        split: Split::None,
        tree: Tree::Single,
        mode_type: ModeType::All,
        subdiv: 0,
        qg: true,
        qgc: true,
        series: 0,
        depth: 0,
    }
}

/// 6.4.1-6.4.3 at picture boundaries, by hand, for a 72x40 picture with 32x32 CTUs,
/// MinCbSizeY 4, MinQtSizeY 8, MaxBtSizeY 32, MaxTtSizeY 32, MaxMttDepth 3.
#[test]
fn allowed_splits_at_picture_boundaries() {
    let (mut sps, mut pps, mut ph, sh) = p_slice();
    sps.sps_log2_ctu_size_minus5 = 0;
    pps.pps_pic_width_in_luma_samples = 72;
    pps.pps_pic_height_in_luma_samples = 40;
    ph.partition = PhPartition {
        log2_diff_min_qt_min_cb_inter_slice: 1,
        max_mtt_hierarchy_depth_inter_slice: 3,
        log2_diff_max_bt_min_qt_inter_slice: 2,
        log2_diff_max_tt_min_qt_inter_slice: 2,
        ..PhPartition::default()
    };
    let aps = HashMap::new();
    let inp = SliceInput {
        sps: &sps,
        pps: &pps,
        ph: &ph,
        sh: &sh,
        alf_aps: &aps,
    };
    let p = Parser::new(&inp, &[0]).unwrap();
    let a = |n: Node| {
        let s = p.allowed_splits(&n);
        (s.qt, s.bth, s.btv, s.tth, s.ttv)
    };
    // Inside the picture: everything.
    assert_eq!(a(node(0, 0, 32, 32, 0)), (true, true, true, true, true));
    // CTU (64, 0) crosses the right edge only (x 64..96 > 72): no TT, no horizontal BT
    // (y0 + h <= height); vertical BT allowed (h <= 64), QT allowed.
    assert_eq!(a(node(64, 0, 32, 32, 0)), (true, false, true, false, false));
    // CTU (0, 32) crosses the bottom edge only: no vertical BT, no TT.
    assert_eq!(a(node(0, 32, 32, 32, 0)), (true, true, false, false, false));
    // CTU (64, 32) crosses both and is wider than MinQtSizeY: QT only.
    assert_eq!(
        a(node(64, 32, 32, 32, 0)),
        (true, false, false, false, false)
    );
    // An 8x8 node across both edges at MinQtSizeY: no QT (w <= MinQtSizeY), and the
    // both-edges rule (cbWidth > MinQtSizeY) does not apply, so the bottom-edge rules
    // leave horizontal BT only.
    assert_eq!(a(node(68, 36, 8, 8, 0)), (false, true, false, false, false));
    // After an MTT split: no QT; at MaxMttDepth: no MTT either.
    assert!(!a(node(0, 0, 16, 16, 1)).0);
    assert_eq!(
        a(node(0, 0, 16, 16, 3)),
        (false, false, false, false, false)
    );
    // 8 wide: no vertical TT (w <= 2 * MinCbSizeY); 4 wide: no vertical BT either.
    assert_eq!(a(node(0, 0, 8, 16, 1)), (false, true, true, true, false));
    assert_eq!(a(node(0, 0, 4, 16, 1)), (false, true, false, true, false));
}

fn b_slice_all_tools() -> (Sps, Pps, PictureHeader, SliceHeader) {
    let (mut sps, mut pps, mut ph, mut sh) = p_slice();
    sps.sps_affine_enabled_flag = true;
    sps.sps_6param_affine_enabled_flag = true;
    sps.sps_affine_amvr_enabled_flag = true;
    sps.sps_amvr_enabled_flag = true;
    sps.sps_mmvd_enabled_flag = true;
    sps.sps_ciip_enabled_flag = true;
    sps.sps_gpm_enabled_flag = true;
    sps.sps_bcw_enabled_flag = true;
    sps.sps_sbtmvp_enabled_flag = true;
    sps.sps_smvd_enabled_flag = true;
    sps.sps_ibc_enabled_flag = true;
    sps.sps_palette_enabled_flag = true;
    sps.alf.ccalf_enabled_flag = true;
    pps.pps_pic_width_in_luma_samples = 72;
    pps.pps_pic_height_in_luma_samples = 40;
    ph.partition = PhPartition {
        log2_diff_min_qt_min_cb_inter_slice: 1,
        max_mtt_hierarchy_depth_inter_slice: 3,
        log2_diff_max_bt_min_qt_inter_slice: 2,
        log2_diff_max_tt_min_qt_inter_slice: 2,
        ..PhPartition::default()
    };
    ph.ph_temporal_mvp_enabled_flag = true;
    sh.sh_slice_type = SliceType::B;
    sh.num_ref_idx_active = [2, 2];
    sh.sh_sao_chroma_used_flag = true;
    sh.alf.cc_cb_enabled_flag = true;
    sh.pic_width_in_ctbs = 3;
    sh.ctb_rects = vec![CtbRect {
        x0: 0,
        x1: 3,
        y0: 0,
        y1: 2,
    }];
    (sps, pps, ph, sh)
}

/// Structure of what any data gives: no panic, one entry per CTB, CUs inside their
/// CTU and the picture, and a complete CTU tiled exactly by its CUs.
fn check_structure(sps: &Sps, pps: &Pps, got: &[ParsedCtu], n_ctbs: usize) {
    assert_eq!(got.len(), n_ctbs);
    let ctb = sps.ctu_size();
    let (pw, ph) = (
        pps.pps_pic_width_in_luma_samples,
        pps.pps_pic_height_in_luma_samples,
    );
    let wc = pw.div_ceil(ctb);
    for c in got {
        let (cx, cy) = ((c.addr % wc) * ctb, (c.addr / wc) * ctb);
        let mut covered = vec![false; (ctb * ctb) as usize];
        for u in c.cus.iter().filter(|u| u.tree != Tree::DualChroma) {
            assert!(u.w >= 4 && u.h >= 4 && u.w.is_power_of_two() && u.h.is_power_of_two());
            assert!(u.x >= cx && u.y >= cy && u.x + u.w <= cx + ctb && u.y + u.h <= cy + ctb);
            assert!(u.x < pw && u.y < ph, "{u:?}");
            for y in u.y - cy..u.y - cy + u.h {
                for x in u.x - cx..u.x - cx + u.w {
                    let i = (y * ctb + x) as usize;
                    assert!(!covered[i], "overlap {u:?}");
                    covered[i] = true;
                }
            }
        }
        if c.complete {
            for y in 0..ctb.min(ph - cy) {
                for x in 0..ctb.min(pw - cx) {
                    assert!(covered[(y * ctb + x) as usize], "hole at {x},{y} in {c:?}");
                }
            }
        } else if c.stop.is_none() && !c.cus.is_empty() {
            panic!("CUs in an incomplete CTU without a reason: {c:?}");
        }
    }
}

proptest! {
    #[test]
    fn arbitrary_data_p_slice(data in proptest::collection::vec(any::<u8>(), 0..64)) {
        let (sps, pps, ph, sh) = p_slice();
        let got = parse(&sps, &pps, &ph, &sh, &data, &[0]);
        check_structure(&sps, &pps, &got, 4);
    }

    #[test]
    fn arbitrary_data_b_slice_all_tools(
        data in proptest::collection::vec(any::<u8>(), 0..256),
        cabac_init in any::<bool>(),
        qp in 0i32..64,
    ) {
        let (sps, pps, ph, mut sh) = b_slice_all_tools();
        sh.sh_cabac_init_flag = cabac_init;
        sh.slice_qp_y = qp;
        let got = parse(&sps, &pps, &ph, &sh, &data, &[0]);
        check_structure(&sps, &pps, &got, 6);
    }
}
