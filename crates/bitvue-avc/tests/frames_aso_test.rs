//! `extract_annex_b_frames` groups slices into pictures by the same rule `parse_avc` derives POC
//! with (H.264 7.4.1.2.4, `ParsedSlice::first_in_picture`; #937). Before, a slice started a frame
//! when frame_num changed or first_mb_in_slice was 0, so a Baseline picture whose slices come in
//! arbitrary slice order (ASO, A.2.1) was split at its first_mb_in_slice 0 slice, two
//! non-reference pictures with the same frame_num were merged, and an auxiliary slice
//! (nal_unit_type 19) after an IDR picture became a frame of its own.
//!
//! - x264 Baseline clip with 4 slices per picture and the same clip with the slice NAL units of
//!   each picture reordered (`scripts/avc_reorder_slices.py`): the frames of the reordered stream
//!   hold the same NAL units, POC, frame_num and type as those of the ordered one, whose 8
//!   pictures FFmpeg 9.1 decodes. FFmpeg itself splits the reordered Annex B stream (its parser
//!   and decoder take first_mb_in_slice 0 as a picture start); in an MP4, where each sample is a
//!   whole picture, it decodes pictures whose MB-0 slice stays first to the same frame MD5s
//!   (see `test_data/README.md`).
//! - Streams built bit by bit: each boundary case on its own, the stream's `frame_count()`.
//! - Every prefix of the reordered clip (truncation at every byte).
//! - Property: random pictures with slices in random order, reference and non-reference
//!   pictures sharing frame_num, random access unit delimiters and auxiliary slices.

use bitvue_avc::{extract_annex_b_frames, parse_avc, AvcFrame, AvcFrameType};
use proptest::prelude::*;

// ---------------------------------------------------------------------------
// x264 clips
// ---------------------------------------------------------------------------

fn clip(name: &str) -> Vec<u8> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test_data");
    std::fs::read(root.join(name)).unwrap_or_else(|e| panic!("{name}: {e}"))
}

/// The NAL units (start code included) in a frame's data, sorted: the frame's content
/// regardless of slice order.
fn nal_set(f: &AvcFrame) -> Vec<Vec<u8>> {
    let mut v: Vec<Vec<u8>> = bitvue_engine::annex_b::find_nal_ranges(&f.nal_data)
        .into_iter()
        .map(|r| f.nal_data[r.start..r.end].to_vec())
        .collect();
    v.sort();
    v
}

fn summary(frames: &[AvcFrame]) -> Vec<(AvcFrameType, u32, i32, bool)> {
    frames
        .iter()
        .map(|f| (f.frame_type, f.frame_num, f.poc, f.is_idr))
        .collect()
}

/// The 8 pictures FFmpeg decodes from the ordered clip (IDR every 4, POC type 2), with the
/// reordered clip's slice orders 0123 0321 1230 3210 0312 2013 0132 3012: every picture comes
/// back whole with the same NAL units, POC and type, and its header is that of its first slice
/// in stream order.
#[test]
fn reordered_slices_give_the_same_frames() {
    let ordered = clip("avc_x264_baseline_slices4_64x64.h264");
    let aso = clip("avc_x264_baseline_aso_64x64.h264");
    let a = extract_annex_b_frames(&ordered).unwrap();
    let b = extract_annex_b_frames(&aso).unwrap();
    use AvcFrameType::{I, P};
    let want = [
        (I, 0, 0, true),
        (P, 1, 2, false),
        (P, 2, 4, false),
        (P, 3, 6, false),
        (I, 0, 0, true),
        (P, 1, 2, false),
        (P, 2, 4, false),
        (P, 3, 6, false),
    ];
    assert_eq!(summary(&a), want);
    assert_eq!(summary(&b), want);
    for (fa, fb) in a.iter().zip(&b) {
        assert_eq!(nal_set(fa), nal_set(fb), "frame {}", fa.frame_index);
        assert_eq!(nal_set(fa).len(), 4);
        assert_eq!((fa.offset, fa.size), (fb.offset, fb.size));
    }
    // 16 MBs in 4 slices of 4: the first slice in stream order of each reordered picture
    let first_mb: Vec<u32> = b
        .iter()
        .map(|f| f.slice_header.as_ref().unwrap().first_mb_in_slice)
        .collect();
    assert_eq!(first_mb, [0, 0, 4, 12, 0, 8, 0, 12]);
    for (name, data) in [("ordered", &ordered), ("aso", &aso)] {
        let s = parse_avc(data).unwrap();
        assert_eq!(s.frame_count(), 8, "{name}");
        // one first slice per picture, every slice of a picture has its POC
        let pocs: Vec<i32> = s.slices.iter().map(|s| s.poc).collect();
        assert_eq!(
            pocs,
            [0, 0, 0, 0, 2, 2, 2, 2, 4, 4, 4, 4, 6, 6, 6, 6].repeat(2)
        );
    }
}

/// Every prefix of the reordered clip: no panic, frames in order inside the prefix, and one
/// frame per picture that has a parsed slice (a picture cut mid-way is still one frame).
#[test]
fn every_prefix_of_the_reordered_clip() {
    let data = clip("avc_x264_baseline_aso_64x64.h264");
    for len in 0..=data.len() {
        let prefix = &data[..len];
        let Ok(frames) = extract_annex_b_frames(prefix) else {
            continue;
        };
        for (i, f) in frames.iter().enumerate() {
            assert_eq!(f.frame_index, i);
            assert!(f.offset + f.size <= len);
        }
        let stream = parse_avc(prefix).unwrap();
        let pictures = stream.frame_count();
        let parsed_frames = frames.iter().filter(|f| f.slice_header.is_some()).count();
        assert_eq!(parsed_frames, pictures, "prefix {len}");
    }
}

// ---------------------------------------------------------------------------
// Bit writer and stream builder (POC type 0, I slices, CAVLC, 2x2 macroblocks)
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

/// SPS: Baseline, POC type 0 with MaxPicOrderCntLsb 16, MaxFrameNum 16, 2x2 macroblocks.
fn sps() -> Vec<u8> {
    let mut w = BitWriter::default();
    w.u(8, 66).u(8, 0).u(8, 30).ue(0);
    w.ue(0).ue(0).ue(0);
    w.ue(4).flag(false).ue(1).ue(1).flag(true);
    w.flag(true).flag(false).flag(false);
    annexb_nal(0x67, &w.finish())
}

/// PPS 0 (and PPS 1, same content) with redundant_pic_cnt_present_flag.
fn pps(id: u64) -> Vec<u8> {
    let mut w = BitWriter::default();
    w.ue(id).ue(0).flag(false).flag(false).ue(0);
    w.ue(0).ue(0).flag(false).u(2, 0);
    w.se(0).se(0).se(0);
    w.flag(false).flag(false).flag(true);
    annexb_nal(0x68, &w.finish())
}

#[derive(Clone, Copy, Debug)]
struct Slice {
    idr: bool,
    nal_ref_idc: u8,
    pps_id: u64,
    frame_num: u64,
    lsb: u64,
    first_mb: u64,
    redundant: u64,
}

fn slice(frame_num: u64, lsb: u64, first_mb: u64) -> Slice {
    Slice {
        idr: false,
        nal_ref_idc: 2,
        pps_id: 0,
        frame_num,
        lsb,
        first_mb,
        redundant: 0,
    }
}

fn non_ref(frame_num: u64, lsb: u64, first_mb: u64) -> Slice {
    Slice {
        nal_ref_idc: 0,
        ..slice(frame_num, lsb, first_mb)
    }
}

fn idr(first_mb: u64) -> Slice {
    Slice {
        idr: true,
        nal_ref_idc: 3,
        ..slice(0, 0, first_mb)
    }
}

fn slice_nal(s: &Slice) -> Vec<u8> {
    let mut w = BitWriter::default();
    w.ue(s.first_mb).ue(7).ue(s.pps_id);
    w.u(4, s.frame_num);
    if s.idr {
        w.ue(0);
    }
    w.u(4, s.lsb);
    w.ue(s.redundant);
    if s.nal_ref_idc != 0 {
        w.flag(false);
        if s.idr {
            w.flag(false);
        }
    }
    w.se(0);
    annexb_nal(
        (s.nal_ref_idc << 5) | if s.idr { 5 } else { 1 },
        &w.finish(),
    )
}

fn aud() -> Vec<u8> {
    vec![0, 0, 0, 1, 0x09, 0xF0]
}

/// A slice of an auxiliary coded picture (nal_unit_type 19): a slice_layer_without_partitioning
/// RBSP like the primary one (7.3.2.8).
fn aux(first_mb: u64) -> Vec<u8> {
    let mut nal = slice_nal(&slice(0, 0, first_mb));
    nal[4] = (2 << 5) | 19;
    nal
}

/// Slice extension (20) and partitions B / C (3 / 4): VCL units without a parsed header.
fn raw(nal_type: u8) -> Vec<u8> {
    vec![0, 0, 0, 1, (2 << 5) | nal_type, 0x80]
}

fn stream(parts: &[Vec<u8>]) -> Vec<u8> {
    let mut out = sps();
    out.extend(pps(0));
    out.extend(pps(1));
    for p in parts {
        out.extend_from_slice(p);
    }
    out
}

/// (first_mb_in_slice of the frame's first slice, NAL units, POC) per frame.
fn frames_of(parts: &[Vec<u8>]) -> Vec<(u32, usize, i32)> {
    let frames = extract_annex_b_frames(&stream(parts)).unwrap();
    frames
        .iter()
        .map(|f| {
            (
                f.slice_header.as_ref().map_or(99, |h| h.first_mb_in_slice),
                bitvue_engine::annex_b::find_nal_ranges(&f.nal_data).len(),
                f.poc,
            )
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Boundary cases
// ---------------------------------------------------------------------------

/// Arbitrary slice order: a picture whose MB-0 slice is last or in the middle stays one frame
/// (before: split at MB 0, the slices before it joined the previous frame or opened one).
#[test]
fn slices_in_arbitrary_order_stay_one_frame() {
    let parts = [
        slice_nal(&idr(0)),
        slice_nal(&idr(2)),
        slice_nal(&slice(1, 2, 3)),
        slice_nal(&slice(1, 2, 1)),
        slice_nal(&slice(1, 2, 0)),
        slice_nal(&slice(2, 4, 2)),
        slice_nal(&slice(2, 4, 0)),
        slice_nal(&slice(2, 4, 3)),
    ];
    assert_eq!(frames_of(&parts), [(0, 2, 0), (3, 3, 2), (2, 3, 4)]);
    assert_eq!(parse_avc(&stream(&parts)).unwrap().frame_count(), 3);
}

/// Two non-reference pictures with the same frame_num (B / non-reference P pictures may share
/// it) and different pic_order_cnt_lsb, the second not starting at MB 0: two frames (before:
/// merged, frame_num did not change and MB 0 never came).
#[test]
fn non_reference_pictures_sharing_frame_num_are_two_frames() {
    let parts = [
        slice_nal(&idr(0)),
        slice_nal(&non_ref(1, 2, 0)),
        slice_nal(&non_ref(1, 2, 2)),
        slice_nal(&non_ref(1, 4, 2)),
        slice_nal(&non_ref(1, 4, 0)),
    ];
    assert_eq!(frames_of(&parts), [(0, 1, 0), (0, 2, 2), (2, 2, 4)]);
}

/// Each other 7.4.1.2.4 field on its own splits pictures that do not restart at MB 0:
/// pic_parameter_set_id, nal_ref_idc 0 / non-0.
#[test]
fn other_7_4_1_2_4_fields_split_without_mb0() {
    let mut other_pps = slice(1, 2, 2);
    other_pps.pps_id = 1;
    let parts = [
        slice_nal(&idr(0)),
        slice_nal(&slice(1, 2, 0)),
        slice_nal(&other_pps),
        slice_nal(&non_ref(1, 2, 3)),
    ];
    assert_eq!(
        frames_of(&parts),
        [(0, 1, 0), (0, 1, 2), (2, 1, 2), (3, 1, 2)]
    );
}

/// An auxiliary slice after an IDR picture, before the first frame and inside a picture is left
/// out (before: after the IDR it opened an Unknown frame, IdrPicFlag 0 differed from the
/// picture's). Slice extensions (20) too.
#[test]
fn auxiliary_slices_and_slice_extensions_are_not_frames() {
    let parts = [
        aux(0),
        slice_nal(&idr(0)),
        aux(0),
        raw(20),
        slice_nal(&idr(2)),
        aux(2),
        slice_nal(&slice(1, 2, 0)),
    ];
    assert_eq!(frames_of(&parts), [(0, 2, 0), (0, 1, 2)]);
    let frames = extract_annex_b_frames(&stream(&parts)).unwrap();
    assert!(frames.iter().all(|f| f.frame_type == AvcFrameType::I));
    // only aux: no frame
    assert!(extract_annex_b_frames(&stream(&[aux(0), raw(21)]))
        .unwrap()
        .is_empty());
}

/// Partitions B / C and a slice whose header does not parse join the current frame; an
/// unparsed IDR slice after a non-IDR picture starts one (IdrPicFlag), and the parsed IDR slice
/// after it joins that frame.
#[test]
fn unparsed_units_follow_idr_pic_flag() {
    let mut orphan_idr = slice_nal(&idr(1));
    let n = orphan_idr.len();
    orphan_idr[n - 1] = 0x80; // cut the header short: parse_slice_header fails
    orphan_idr.truncate(7);
    let parts = [
        slice_nal(&idr(0)),
        slice_nal(&slice(1, 2, 0)),
        raw(3),
        raw(4),
        orphan_idr,
        slice_nal(&idr(0)),
    ];
    assert_eq!(frames_of(&parts), [(0, 1, 0), (0, 3, 2), (0, 2, 0)]);
}

/// Redundant slices (redundant_pic_cnt > 0) at MB 0 stay in their primary picture and are not
/// counted as pictures by frame_count().
#[test]
fn redundant_slices_at_mb0_are_not_pictures() {
    let mut red = slice(1, 2, 0);
    red.redundant = 1;
    let parts = [
        slice_nal(&idr(0)),
        slice_nal(&slice(1, 2, 2)),
        slice_nal(&slice(1, 2, 0)),
        slice_nal(&red),
        slice_nal(&slice(2, 4, 0)),
    ];
    assert_eq!(frames_of(&parts), [(0, 1, 0), (2, 3, 2), (0, 1, 4)]);
    let s = parse_avc(&stream(&parts)).unwrap();
    assert_eq!(s.frame_count(), 3);
    assert_eq!(
        s.slices
            .iter()
            .map(|s| s.first_in_picture)
            .collect::<Vec<_>>(),
        [true, true, false, false, true]
    );
}

/// An access unit delimiter starts a new picture in parse_avc too, even when the slice after it
/// repeats every 7.4.1.2.4 field (a non-conforming stream): frames and POC agree.
#[test]
fn access_unit_delimiter_starts_a_picture_in_both() {
    let parts = [
        slice_nal(&idr(0)),
        slice_nal(&slice(1, 2, 2)),
        aud(),
        slice_nal(&slice(1, 2, 3)),
    ];
    assert_eq!(frames_of(&parts), [(0, 1, 0), (2, 1, 2), (3, 1, 2)]);
    let s = parse_avc(&stream(&parts)).unwrap();
    assert_eq!(s.frame_count(), 3);
    // A slice whose header does not parse right after the delimiter opens the frame the next
    // picture's slices join, instead of joining the picture before the delimiter
    let parts = [
        slice_nal(&idr(0)),
        slice_nal(&slice(1, 2, 0)),
        aud(),
        raw(1),
        slice_nal(&slice(2, 4, 0)),
    ];
    assert_eq!(frames_of(&parts), [(0, 1, 0), (0, 1, 2), (0, 2, 4)]);
}

// ---------------------------------------------------------------------------
// Property
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
struct Picture {
    reference: bool,
    /// The picture's slices: a permutation of first_mb 0..4 cut to `count` (MB 0 always among
    /// them, anywhere).
    order: Vec<u64>,
    aud_before: bool,
    aux_after: bool,
}

fn picture() -> impl Strategy<Value = Picture> {
    (
        any::<bool>(),
        (1usize..=4).prop_flat_map(|n| {
            Just((0..4u64).collect::<Vec<_>>())
                .prop_shuffle()
                .prop_map(move |mut v| {
                    if !v[..n].contains(&0) {
                        v[n - 1] = 0;
                    }
                    v.truncate(n);
                    v
                })
        }),
        any::<bool>(),
        any::<bool>(),
    )
        .prop_map(|(reference, order, aud_before, aux_after)| Picture {
            reference,
            order,
            aud_before,
            aux_after,
        })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    /// An IDR then random pictures (reference ones advance frame_num, non-reference ones share
    /// it, POC lsb steps by 2) with slices in random order: one frame per picture, in order,
    /// with the picture's NAL units and POC, its first slice in stream order, and
    /// frame_count() pictures; parse_avc_quick and the byte-level count say as many.
    #[test]
    fn one_frame_per_picture(pics in prop::collection::vec(picture(), 1..8)) {
        let mut parts = vec![slice_nal(&idr(0))];
        // (first_mb_in_slice in stream order, number of slices) per picture
        let mut want: Vec<(u64, usize)> = vec![(0, 1)];
        let mut frame_num = 0;
        for (k, p) in pics.iter().enumerate() {
            let lsb = (2 * (k as u64 + 1)) % 16;
            if p.aud_before {
                parts.push(aud());
            }
            // frame_num of a picture: the previous reference picture's + 1 (7.4.3)
            let fnum = (frame_num + 1) % 16;
            for &mb in &p.order {
                let s = if p.reference { slice(fnum, lsb, mb) } else { non_ref(fnum, lsb, mb) };
                parts.push(slice_nal(&s));
            }
            if p.reference {
                frame_num = fnum;
            }
            if p.aux_after {
                parts.push(aux(0));
            }
            want.push((p.order[0], p.order.len()));
        }
        let data = stream(&parts);
        let frames = extract_annex_b_frames(&data).unwrap();
        prop_assert_eq!(frames.len(), want.len());
        for (f, &(first, n)) in frames.iter().zip(&want) {
            let h = f.slice_header.as_ref().unwrap();
            prop_assert_eq!(u64::from(h.first_mb_in_slice), first);
            prop_assert_eq!(nal_set(f).len(), n);
        }
        let s = parse_avc(&data).unwrap();
        prop_assert_eq!(s.frame_count(), want.len());
        // the quick count and the byte-level rule of the index scans agree (#966)
        prop_assert_eq!(bitvue_avc::parse_avc_quick(&data).unwrap().frame_count, want.len());
        prop_assert_eq!(bitvue_engine::annex_b::count_avc_pictures(&data), want.len());
        // POC type 0 within MaxPicOrderCntLsb 16: the lsb wraps, PicOrderCntMsb grows; the POC
        // of each frame is its first slice's
        let firsts: Vec<i32> = s.slices.iter().filter(|s| s.first_in_picture).map(|s| s.poc).collect();
        prop_assert_eq!(frames.iter().map(|f| f.poc).collect::<Vec<_>>(), firsts);
    }
}

bitvue_test_alloc::install!();
