//! Picture order count (H.264 8.2.1), in particular after memory_management_control_operation 5
//! (#860).
//!
//! - Streams built bit by bit, one per rule of 8.2.1.1 - 8.2.1.3, with the expected values worked
//!   out from the spec equations in the comments.
//! - Metamorphic properties: non-reference pictures never move the POC of reference pictures
//!   (type 0); a reference-only type 2 stream counts 2 per picture from every IDR / mmco 5.
//! - Extreme SPS / slice values: saturate, never panic.
//! - Two x264 clips with mmco 5 inserted (`scripts/avc_insert_mmco5.py`), against FFmpeg where
//!   FFmpeg follows the spec.

use bitvue_avc::{parse_avc, AvcStream};
use proptest::prelude::*;

// ---------------------------------------------------------------------------
// Bit writer
// ---------------------------------------------------------------------------

#[derive(Default)]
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
        let code = if v > 0 {
            (2 * v - 1) as u64
        } else {
            (-2 * v) as u64
        };
        self.ue(code)
    }

    fn finish(&mut self) -> Vec<u8> {
        self.bits.push(true);
        while !self.bits.len().is_multiple_of(8) {
            self.bits.push(false);
        }
        self.bits
            .chunks(8)
            .map(|c| c.iter().fold(0u8, |acc, &b| (acc << 1) | b as u8))
            .collect()
    }
}

fn annexb_nal(header: u8, rbsp: &[u8]) -> Vec<u8> {
    let mut out = vec![0, 0, 0, 1, header];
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
// Stream builder
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
enum PocType {
    /// log2_max_pic_order_cnt_lsb_minus4
    Zero(u64),
    /// offset_for_non_ref_pic, offset_for_top_to_bottom_field, offset_for_ref_frame[]
    One(i64, i64, Vec<i64>),
    Two,
}

#[derive(Clone, Debug)]
struct Seq {
    log2_max_frame_num_minus4: u64,
    poc: PocType,
    /// frame_mbs_only_flag 0: slices carry field_pic_flag.
    fields: bool,
    /// bottom_field_pic_order_in_frame_present_flag.
    bottom_present: bool,
    /// redundant_pic_cnt_present_flag.
    redundant: bool,
}

impl Seq {
    fn type0(log2_lsb_minus4: u64) -> Self {
        Seq {
            log2_max_frame_num_minus4: 0,
            poc: PocType::Zero(log2_lsb_minus4),
            fields: false,
            bottom_present: false,
            redundant: false,
        }
    }

    fn with(poc: PocType) -> Self {
        Seq {
            poc,
            ..Seq::type0(0)
        }
    }
}

/// One slice: an I slice so the header has no reference-list syntax.
#[derive(Clone, Debug, Default)]
struct Pic {
    idr: bool,
    nal_ref_idc: u8,
    mmco5: bool,
    /// Some(bottom_field_flag): a field.
    field: Option<bool>,
    frame_num: u64,
    lsb: u64,
    delta_bottom: i64,
    delta: [i64; 2],
    first_mb: u64,
    redundant_pic_cnt: u64,
}

fn idr() -> Pic {
    Pic {
        idr: true,
        nal_ref_idc: 3,
        ..Pic::default()
    }
}

fn reference(frame_num: u64, lsb: u64) -> Pic {
    Pic {
        nal_ref_idc: 2,
        frame_num,
        lsb,
        ..Pic::default()
    }
}

fn non_reference(frame_num: u64, lsb: u64) -> Pic {
    Pic {
        nal_ref_idc: 0,
        frame_num,
        lsb,
        ..Pic::default()
    }
}

fn mmco5(mut p: Pic) -> Pic {
    p.mmco5 = true;
    p
}

fn sps_rbsp(s: &Seq) -> Vec<u8> {
    let mut w = BitWriter::default();
    w.u(8, 77).u(8, 0).u(8, 30).ue(0); // Main, level 3, sps 0
    w.ue(s.log2_max_frame_num_minus4);
    match &s.poc {
        PocType::Zero(l) => {
            w.ue(0).ue(*l);
        }
        PocType::One(non_ref, to_bottom, cycle) => {
            w.ue(1).flag(false).se(*non_ref).se(*to_bottom);
            w.ue(cycle.len() as u64);
            for &o in cycle {
                w.se(o);
            }
        }
        PocType::Two => {
            w.ue(2);
        }
    }
    w.ue(4).flag(false).ue(1).ue(1); // max_num_ref_frames, gaps, 2x2 MBs
    w.flag(!s.fields);
    if s.fields {
        w.flag(false); // mb_adaptive_frame_field_flag
    }
    w.flag(true).flag(false).flag(false); // direct_8x8, cropping, vui
    w.finish()
}

fn pps_rbsp(s: &Seq) -> Vec<u8> {
    let mut w = BitWriter::default();
    w.ue(0).ue(0).flag(false).flag(s.bottom_present).ue(0); // ids, CAVLC, 1 slice group
    w.ue(0).ue(0).flag(false).u(2, 0); // ref idx, weights
    w.se(0).se(0).se(0); // qp, qs, chroma qp offset
    w.flag(false).flag(false).flag(s.redundant); // deblock ctrl, constrained intra, redundant
    w.finish()
}

fn slice_nal(s: &Seq, p: &Pic) -> Vec<u8> {
    let mut w = BitWriter::default();
    w.ue(p.first_mb).ue(7).ue(0); // I slice, pps 0
    w.u(s.log2_max_frame_num_minus4 as u32 + 4, p.frame_num);
    if s.fields {
        w.flag(p.field.is_some());
        if let Some(bottom) = p.field {
            w.flag(bottom);
        }
    }
    if p.idr {
        w.ue(0);
    }
    match &s.poc {
        PocType::Zero(l) => {
            w.u(*l as u32 + 4, p.lsb);
            if s.bottom_present && p.field.is_none() {
                w.se(p.delta_bottom);
            }
        }
        PocType::One(..) => {
            w.se(p.delta[0]);
            if s.bottom_present && p.field.is_none() {
                w.se(p.delta[1]);
            }
        }
        PocType::Two => {}
    }
    if s.redundant {
        w.ue(p.redundant_pic_cnt);
    }
    if p.nal_ref_idc != 0 {
        if p.idr {
            w.flag(false).flag(false);
        } else {
            w.flag(p.mmco5);
            if p.mmco5 {
                w.ue(5).ue(0);
            }
        }
    }
    w.se(0); // slice_qp_delta
    let nal_type = if p.idr { 5 } else { 1 };
    annexb_nal((p.nal_ref_idc << 5) | nal_type, &w.finish())
}

fn build(s: &Seq, pics: &[Pic]) -> Vec<u8> {
    let mut out = annexb_nal(0x67, &sps_rbsp(s));
    out.extend(annexb_nal(0x68, &pps_rbsp(s)));
    for p in pics {
        out.extend(slice_nal(s, p));
    }
    out
}

fn pocs(s: &Seq, pics: &[Pic]) -> Vec<i32> {
    let stream = parse_avc(&build(s, pics)).unwrap();
    assert_eq!(stream.slices.len(), pics.len(), "every slice parses");
    stream.slices.iter().map(|x| x.poc).collect()
}

// ---------------------------------------------------------------------------
// Type 0 (8.2.1.1)
// ---------------------------------------------------------------------------

/// The issue's stream with a lsb that crosses MaxPicOrderCntLsb / 2: after the mmco 5 picture
/// (POC 0 after the reset), prevPicOrderCntMsb 0 and prevPicOrderCntLsb its TopFieldOrderCnt
/// after the reset, 0, so lsb 2 is POC 2. Without the reset it was 12 then 16 + 2 = 18.
#[test]
fn type0_mmco5_frame_resets_prev_msb_and_lsb() {
    let s = Seq::type0(0); // MaxPicOrderCntLsb 16
    let pics = [idr(), mmco5(reference(1, 12)), reference(1, 2)];
    assert_eq!(pocs(&s, &pics), [0, 0, 2]);
}

/// A frame whose bottom field comes first (delta_pic_order_cnt_bottom -4): PicOrderCnt =
/// Min(12, 8) = 8 = tempPicOrderCnt, TopFieldOrderCnt after the reset 12 - 8 = 4 =
/// prevPicOrderCntLsb. Next lsb 12: 12 - 4 = 8 is not > 8, PicOrderCntMsb 0, POC 12 (with
/// prevPicOrderCntLsb 0 it would be 12 - 16 = -4).
#[test]
fn type0_mmco5_frame_with_bottom_first_keeps_top_minus_temp() {
    let s = Seq {
        bottom_present: true,
        ..Seq::type0(0)
    };
    let mut p = mmco5(reference(1, 12));
    p.delta_bottom = -4;
    let pics = [idr(), p, reference(1, 12)];
    assert_eq!(pocs(&s, &pics), [0, 0, 12]);
}

fn field(p: Pic, bottom: bool) -> Pic {
    Pic {
        field: Some(bottom),
        ..p
    }
}

/// mmco 5 in a bottom field: prevPicOrderCntMsb 0 and prevPicOrderCntLsb 0, whatever its lsb.
/// Next lsb 12 is 12 - 16 = -4 (without the reset, prevPicOrderCntLsb 5: POC 12).
#[test]
fn type0_mmco5_bottom_field_resets_to_zero() {
    let s = Seq {
        fields: true,
        ..Seq::type0(0)
    };
    let pics = [
        idr(),
        field(reference(1, 4), false),
        field(mmco5(reference(1, 5)), true),
        reference(1, 12),
    ];
    assert_eq!(pocs(&s, &pics), [0, 4, 0, -4]);
}

/// mmco 5 in a top field: TopFieldOrderCnt after the reset is 0.
#[test]
fn type0_mmco5_top_field_resets_to_zero() {
    let s = Seq {
        fields: true,
        ..Seq::type0(0)
    };
    let pics = [
        idr(),
        field(mmco5(reference(1, 6)), false),
        field(reference(1, 12), true),
    ];
    // bottom field lsb 12 against (0, 0): 12 - 16 = -4; against the unreset (0, 6): 12
    assert_eq!(pocs(&s, &pics), [0, 0, -4]);
}

/// prevPicOrderCntMsb/Lsb come from the previous *reference* picture: the non-reference
/// picture with lsb 7 does not count, so lsb 9 is compared with the IDR's 0: 9 > 8, POC 9 - 16.
#[test]
fn type0_non_reference_pictures_do_not_update_prev() {
    let s = Seq::type0(0);
    let pics = [idr(), non_reference(1, 7), reference(1, 9)];
    assert_eq!(pocs(&s, &pics), [0, 7, -7]);
}

/// PicOrderCntMsb wraps both ways (8-3) and the second field of a frame takes its own lsb.
#[test]
fn type0_msb_wraps_up_and_down() {
    let s = Seq::type0(0);
    let pics = [
        idr(),
        reference(1, 8),
        reference(2, 15),
        reference(3, 2),  // 2 < 15, 13 >= 8: msb 16 -> 18
        reference(4, 11), // 11 > 2, 9 > 8: msb 0 -> 11
        reference(5, 3),  // 3 < 11, 8 >= 8: msb 16 -> 19
    ];
    assert_eq!(pocs(&s, &pics), [0, 8, 15, 18, 11, 19]);
}

// ---------------------------------------------------------------------------
// Type 1 (8.2.1.2)
// ---------------------------------------------------------------------------

/// offset_for_ref_frame [2, 4] (ExpectedDeltaPerPicOrderCntCycle 6), offset_for_non_ref_pic -1,
/// offset_for_top_to_bottom_field 1:
///
/// | pic | frame_num | absFrameNum | expectedPicOrderCnt | delta[0] | Top, Bottom | POC |
/// |---|---|---|---|---|---|---|
/// | IDR | 0 | 0 | 0 | 0 | 0, 1 | 0 |
/// | ref | 1 | 1 | 2 | 0 | 2, 3 | 2 |
/// | non-ref | 2 | 2 - 1 = 1 | 2 - 1 = 1 | 0 | 1, 2 | 1 |
/// | ref | 2 | 2 | 2 + 4 = 6 | 0 | 6, 7 | 6 |
/// | ref | 3 | 3 | 6 + 2 = 8 | -2 | 6, 7 | 6 |
/// | ref, mmco 5 | 4 | 4 | 6 + 6 = 12 | 0 | 12, 13 -> 0, 1 | 0 |
/// | ref | 1 | 1 (FrameNumOffset 0 after the mmco 5) | 2 | 0 | 2, 3 | 2 |
#[test]
fn type1_expected_poc_cycle_and_mmco5() {
    let s = Seq::with(PocType::One(-1, 1, vec![2, 4]));
    let mut neg = reference(3, 0);
    neg.delta[0] = -2;
    let pics = [
        idr(),
        reference(1, 0),
        non_reference(2, 0),
        reference(2, 0),
        neg,
        mmco5(reference(4, 0)),
        reference(1, 0),
    ];
    assert_eq!(pocs(&s, &pics), [0, 2, 1, 6, 6, 0, 2]);
}

/// num_ref_frames_in_pic_order_cnt_cycle 0: absFrameNum 0, only offset_for_non_ref_pic and the
/// deltas count. delta_pic_order_cnt[1] moves the bottom field of a frame below the top.
#[test]
fn type1_empty_cycle_and_bottom_delta() {
    let s = Seq {
        bottom_present: true,
        ..Seq::with(PocType::One(-3, 0, vec![]))
    };
    let mut p = reference(1, 0);
    p.delta = [5, -7];
    let pics = [idr(), p, non_reference(2, 0)];
    // Top 5, Bottom 5 + 0 - 7 = -2; non-ref: 0 - 3
    assert_eq!(pocs(&s, &pics), [0, -2, -3]);
}

/// Fields under type 1: a bottom field adds offset_for_top_to_bottom_field.
#[test]
fn type1_fields() {
    let s = Seq {
        fields: true,
        ..Seq::with(PocType::One(0, 3, vec![2]))
    };
    let pics = [
        idr(),
        field(reference(1, 0), false), // abs 1: 2
        field(reference(1, 0), true),  // 2 + 3
    ];
    assert_eq!(pocs(&s, &pics), [0, 2, 5]);
}

// ---------------------------------------------------------------------------
// Type 2 (8.2.1.3)
// ---------------------------------------------------------------------------

/// tempPicOrderCnt = 2 * (FrameNumOffset + frame_num), minus 1 for a non-reference picture;
/// after the mmco 5 picture prevFrameNumOffset and prevFrameNum are 0 (without the reset,
/// frame_num 1 < 3 adds MaxFrameNum: 2 * (16 + 1) = 34).
#[test]
fn type2_non_reference_and_mmco5() {
    let s = Seq::with(PocType::Two);
    let pics = [
        idr(),
        reference(1, 0),
        non_reference(2, 0),
        reference(2, 0),
        mmco5(reference(3, 0)),
        reference(1, 0),
    ];
    assert_eq!(pocs(&s, &pics), [0, 2, 3, 4, 0, 2]);
}

/// The picture after an mmco 5 one at frame_num 1 has frame_num 1 again (PrevRefFrameNum is 0
/// after the reset): 7.4.1.2.4 sees no difference between the two, the second slice at
/// macroblock 0 is what starts the new picture.
#[test]
fn type2_picture_after_mmco5_with_the_same_frame_num() {
    let s = Seq::with(PocType::Two);
    let pics = [
        idr(),
        mmco5(reference(1, 0)),
        reference(1, 0),
        reference(2, 0),
    ];
    assert_eq!(pocs(&s, &pics), [0, 0, 2, 4]);
}

/// frame_num wrapping at MaxFrameNum (16) adds MaxFrameNum to FrameNumOffset.
#[test]
fn type2_frame_num_wrap() {
    let s = Seq::with(PocType::Two);
    let mut pics = vec![idr()];
    for i in 1..=18u64 {
        pics.push(reference(i % 16, 0));
    }
    let want: Vec<i32> = (0..=18).map(|i| 2 * i).collect();
    assert_eq!(pocs(&s, &pics), want);
}

// ---------------------------------------------------------------------------
// One derivation per picture (7.4.1.2.4)
// ---------------------------------------------------------------------------

/// Every slice of a picture has its POC, and the state advances once: the second slice of the
/// mmco 5 picture must not see the reset state, the second slice of a non-reference type 2
/// picture must not count again.
#[test]
fn slices_of_one_picture_share_the_poc() {
    let second = |p: &Pic| Pic {
        first_mb: 2,
        ..p.clone()
    };
    let s = Seq::type0(0);
    let a = mmco5(reference(1, 12));
    let b = reference(1, 2);
    let pics = [
        idr(),
        second(&idr()),
        a.clone(),
        second(&a),
        b.clone(),
        second(&b),
    ];
    assert_eq!(pocs(&s, &pics), [0, 0, 0, 0, 2, 2]);

    let s = Seq::with(PocType::Two);
    let n = non_reference(2, 0);
    let r = reference(2, 0);
    let pics = [idr(), reference(1, 0), n.clone(), second(&n), r.clone()];
    assert_eq!(pocs(&s, &pics), [0, 2, 3, 3, 4]);
}

/// A redundant slice (redundant_pic_cnt > 0) takes the primary picture's POC and does not
/// advance the state, even when its header would start a new picture.
#[test]
fn redundant_slices_take_the_primary_poc() {
    let s = Seq {
        redundant: true,
        ..Seq::with(PocType::Two)
    };
    let mut red = reference(1, 0);
    red.redundant_pic_cnt = 1;
    red.first_mb = 0;
    let pics = [idr(), reference(1, 0), red, reference(2, 0)];
    assert_eq!(pocs(&s, &pics), [0, 2, 2, 4]);
}

/// A second IDR picture right after the first (different idr_pic_id is not written here, so
/// the IdrPicFlag switch from the non-IDR picture marks the boundary).
#[test]
fn idr_after_pictures_restarts_at_zero() {
    let s = Seq::type0(0);
    let pics = [idr(), reference(1, 6), idr(), reference(1, 4)];
    assert_eq!(pocs(&s, &pics), [0, 6, 0, 4]);
}

// ---------------------------------------------------------------------------
// Extreme values: saturate, no panic
// ---------------------------------------------------------------------------

#[test]
fn extreme_type1_offsets_saturate() {
    let big = i64::from(i32::MAX);
    let s = Seq {
        log2_max_frame_num_minus4: 12,
        bottom_present: true,
        ..Seq::with(PocType::One(-big, big, vec![big; 255]))
    };
    let mut p = reference((1 << 16) - 1, 0);
    p.delta = [i64::from(i32::MIN) + 1, big];
    let mut q = reference(0, 0); // wraps: FrameNumOffset 65536
    q.delta = [big, big];
    let got = pocs(&s, &[idr(), p, q, non_reference(5, 0)]);
    assert_eq!(got[0], 0);
    assert!(got.iter().all(|&v| (i32::MIN..=i32::MAX).contains(&v)));
    assert_eq!(got[2], i32::MAX);
}

// ---------------------------------------------------------------------------
// Properties
// ---------------------------------------------------------------------------

proptest! {
    #![proptest_config(ProptestConfig::with_cases(300))]

    /// Type 0: inserting non-reference pictures anywhere leaves the POC of every reference
    /// picture as it was (prevPicOrderCnt only follows reference pictures), mmco 5 or not.
    #[test]
    fn non_reference_pictures_never_move_reference_pocs(
        refs in prop::collection::vec((0u64..16, prop::bool::weighted(0.15)), 1..20),
        inserts in prop::collection::vec((0usize..20, 0u64..16), 0..20),
    ) {
        let s = Seq::type0(0);
        let mut base = vec![idr()];
        for (i, &(lsb, m)) in refs.iter().enumerate() {
            let p = reference((i as u64 + 1) % 16, lsb);
            base.push(if m { mmco5(p) } else { p });
        }
        let want = pocs(&s, &base);

        let mut with = base.clone();
        let mut is_ref: Vec<bool> = vec![true; with.len()];
        for &(at, lsb) in inserts.iter().rev() {
            let at = 1 + at % base.len();
            let fn_ = with[at - 1].frame_num;
            with.insert(at, non_reference((fn_ + 1) % 16, lsb));
            is_ref.insert(at, false);
        }
        let got: Vec<i32> = pocs(&s, &with)
            .into_iter()
            .zip(&is_ref)
            .filter(|(_, &r)| r)
            .map(|(v, _)| v)
            .collect();
        prop_assert_eq!(got, want);
    }

    /// Type 2 with reference pictures only, frame_num + 1 mod MaxFrameNum each, mmco 5 anywhere:
    /// POC is 2 * (pictures since the IDR or the last mmco 5), and 0 on the mmco 5 picture.
    #[test]
    fn type2_counts_two_per_picture_from_each_reset(
        resets in prop::collection::vec(prop::bool::weighted(0.1), 1..60),
        log2 in 0u64..3,
    ) {
        let s = Seq {
            log2_max_frame_num_minus4: log2,
            ..Seq::with(PocType::Two)
        };
        let max = 1u64 << (log2 + 4);
        let (mut pics, mut want) = (vec![idr()], vec![0]);
        let (mut fn_, mut since) = (0u64, 0i32);
        for &m in &resets {
            fn_ = (fn_ + 1) % max;
            since += 1;
            let p = reference(fn_, 0);
            if m {
                pics.push(mmco5(p));
                want.push(0);
                fn_ = 0;
                since = 0;
            } else {
                pics.push(p);
                want.push(2 * since);
            }
        }
        prop_assert_eq!(pocs(&s, &pics), want);
    }

    /// Any byte string after a valid SPS / PPS: parse_avc never panics (saturating POC
    /// arithmetic, truncated headers dropped).
    #[test]
    fn garbage_slices_never_panic(
        poc in prop_oneof![
            Just(PocType::Zero(0)),
            Just(PocType::Two),
            Just(PocType::One(7, -9, vec![1, -5, 1000])),
        ],
        bodies in prop::collection::vec(
            (any::<u8>(), prop::collection::vec(any::<u8>(), 0..12)),
            0..12,
        ),
    ) {
        let s = Seq::with(poc);
        let mut data = annexb_nal(0x67, &sps_rbsp(&s));
        data.extend(annexb_nal(0x68, &pps_rbsp(&s)));
        for (h, body) in bodies {
            let header = (h & 0x60) | if h & 1 == 1 { 5 } else { 1 };
            data.extend(annexb_nal(header, &body));
        }
        let _ = parse_avc(&data);
    }
}

// ---------------------------------------------------------------------------
// x264 clips with mmco 5 (test_data/README.md)
// ---------------------------------------------------------------------------

fn clip(name: &str) -> AvcStream {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test_data");
    let data = std::fs::read(root.join(name)).unwrap_or_else(|e| panic!("{name}: {e}"));
    parse_avc(&data).unwrap()
}

/// Per picture (first slice) POC; the second slice of every picture must agree.
fn picture_pocs(s: &AvcStream) -> Vec<i32> {
    let mut out = Vec::new();
    for pair in s.slices.chunks(2) {
        assert_eq!(pair.len(), 2);
        assert_eq!(pair[0].header.first_mb_in_slice, 0);
        assert_ne!(pair[1].header.first_mb_in_slice, 0);
        assert_eq!(pair[0].poc, pair[1].poc);
        out.push(pair[0].poc);
    }
    out
}

/// POC type 2, two slices per picture, mmco 5 on pictures 3 and 9. FFmpeg 9.1
/// (`-debug pict`, slice "poc:") prints the same values except on the two mmco 5 pictures,
/// where it prints the counts they are decoded with (6, 12); the reset value 0 is what they keep
/// afterwards (8.2.1).
#[test]
fn x264_poc_type2_mmco5_clip() {
    let s = clip("avc_x264_mmco5_poc2_64x32.h264");
    assert_eq!(s.sps_map.values().next().unwrap().pic_order_cnt_type, 2);
    assert_eq!(
        picture_pocs(&s),
        [0, 2, 4, 0, 2, 4, 6, 8, 10, 0, 2, 4, 6, 8, 10]
    );
}

/// POC type 0 (MaxPicOrderCntLsb 32), I P B B ... with non-reference B pictures, two slices per
/// picture, mmco 5 on picture 10 (lsb 24); the later lsb values restart from it. Up to picture
/// 10 FFmpeg 9.1 prints these values; after it FFmpeg does not apply the 8.2.1.1 reset
/// (prevPicOrderCntLsb stays 24) and prints each value + 32.
#[test]
fn x264_poc_type0_mmco5_clip() {
    let s = clip("avc_x264_mmco5_poc0_64x32.h264");
    assert_eq!(s.sps_map.values().next().unwrap().pic_order_cnt_type, 0);
    assert_eq!(
        picture_pocs(&s),
        [
            0, 6, 2, 4, 12, 8, 10, 18, 14, 16, 0, -4, -2, 6, 2, 4, 12, 8, 10, 18, 14, 16, 24, 20,
            22, 28, 26, 34, 30, 32
        ]
    );
}

bitvue_test_alloc::install!();
