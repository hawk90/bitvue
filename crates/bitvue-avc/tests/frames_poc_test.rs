//! Frames from `extract_annex_b_frames` carry the POC (H.264 8.2.1), slice type, frame_num and
//! slice header of their own first slice (#931). Before, every frame but the last had POC 0, the
//! last took `stream.slices[frame_index]` (a slice of another picture once pictures have more
//! than one slice), and a one-slice frame kept the type of the frame before it.
//!
//! - x264 clips against FFmpeg 9.1 `-debug pict` (slice "poc:", PicOrderCnt = Min of the two
//!   field counts): one slice per picture, four slices per MBAFF picture with B pyramid, and the
//!   two mmco 5 clips of `poc_test.rs` (two slices per picture).
//! - Streams built bit by bit: access unit delimiters, redundant slices, IDR boundaries, slice
//!   NAL units without a parsed header.
//! - Every prefix of a clip (truncation at every byte): no panic, and every frame agrees with
//!   the slices `parse_avc` parsed from the same prefix.
//! - Property: random pictures of 1..4 slices with random access unit delimiters give one frame
//!   per picture, in order, with the picture's POC, and the frames cover every VCL byte once.

use bitvue_avc::{extract_annex_b_frames, parse_avc, AvcFrame, AvcFrameType};
use proptest::prelude::*;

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

/// SPS: Main, POC type 0 with MaxPicOrderCntLsb 16, MaxFrameNum 16, 2x2 macroblocks.
fn sps() -> Vec<u8> {
    let mut w = BitWriter::default();
    w.u(8, 77).u(8, 0).u(8, 30).ue(0);
    w.ue(0).ue(0).ue(0); // log2_max_frame_num_minus4, poc type 0, log2_max_lsb_minus4
    w.ue(4).flag(false).ue(1).ue(1).flag(true); // refs, gaps, 2x2 MBs, frame_mbs_only
    w.flag(true).flag(false).flag(false);
    annexb_nal(0x67, &w.finish())
}

/// PPS 0 with redundant_pic_cnt_present_flag `redundant`.
fn pps(redundant: bool) -> Vec<u8> {
    let mut w = BitWriter::default();
    w.ue(0).ue(0).flag(false).flag(false).ue(0);
    w.ue(0).ue(0).flag(false).u(2, 0);
    w.se(0).se(0).se(0);
    w.flag(false).flag(false).flag(redundant);
    annexb_nal(0x68, &w.finish())
}

#[derive(Clone, Copy, Debug)]
struct Slice {
    idr: bool,
    nal_ref_idc: u8,
    frame_num: u64,
    lsb: u64,
    first_mb: u64,
    /// Some(redundant_pic_cnt) when the PPS has redundant_pic_cnt_present_flag.
    redundant: Option<u64>,
}

fn slice(frame_num: u64, lsb: u64, first_mb: u64) -> Slice {
    Slice {
        idr: false,
        nal_ref_idc: 2,
        frame_num,
        lsb,
        first_mb,
        redundant: None,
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
    w.ue(s.first_mb).ue(7).ue(0); // I slice, pps 0
    w.u(4, s.frame_num);
    if s.idr {
        w.ue(0);
    }
    w.u(4, s.lsb);
    if let Some(cnt) = s.redundant {
        w.ue(cnt);
    }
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

fn stream(redundant: bool, parts: &[Vec<u8>]) -> Vec<u8> {
    let mut out = sps();
    out.extend(pps(redundant));
    for p in parts {
        out.extend_from_slice(p);
    }
    out
}

fn summary(frames: &[AvcFrame]) -> Vec<(AvcFrameType, u32, i32)> {
    frames
        .iter()
        .map(|f| (f.frame_type, f.frame_num, f.poc))
        .collect()
}

/// Number of NAL units (start codes) in a frame's data.
fn nal_count(f: &AvcFrame) -> usize {
    bitvue_engine::annex_b::find_nal_ranges(&f.nal_data).len()
}

// ---------------------------------------------------------------------------
// Built streams
// ---------------------------------------------------------------------------

/// The issue: two slices per picture. Before, frames 0..2 had POC 0 and the last frame took
/// slices[3] (the second slice of picture 1, POC 2) instead of its own POC 6.
#[test]
fn every_frame_takes_its_own_first_slice_poc() {
    let data = stream(
        false,
        &[
            slice_nal(&idr(0)),
            slice_nal(&idr(2)),
            slice_nal(&slice(1, 2, 0)),
            slice_nal(&slice(1, 2, 2)),
            slice_nal(&slice(2, 4, 0)),
            slice_nal(&slice(2, 4, 2)),
            slice_nal(&slice(3, 6, 0)),
            slice_nal(&slice(3, 6, 2)),
        ],
    );
    let frames = extract_annex_b_frames(&data).unwrap();
    assert_eq!(
        summary(&frames),
        [
            (AvcFrameType::I, 0, 0),
            (AvcFrameType::I, 1, 2),
            (AvcFrameType::I, 2, 4),
            (AvcFrameType::I, 3, 6)
        ]
    );
    for (i, f) in frames.iter().enumerate() {
        assert_eq!(f.frame_index, i);
        assert_eq!(nal_count(f), 2);
        let h = f.slice_header.as_ref().unwrap();
        assert_eq!((h.first_mb_in_slice, h.frame_num), (0, f.frame_num));
    }
    assert!(frames[0].is_idr && !frames[1].is_idr);
}

/// One slice per picture: the frame type is that of the slice (before, a one-slice frame never
/// set it and kept the previous frame's, Unknown for the first).
#[test]
fn one_slice_frames_have_their_slice_type() {
    let data = stream(false, &[slice_nal(&idr(0)), slice_nal(&slice(1, 2, 0))]);
    let frames = extract_annex_b_frames(&data).unwrap();
    assert_eq!(
        summary(&frames),
        [(AvcFrameType::I, 0, 0), (AvcFrameType::I, 1, 2)]
    );
}

/// The POC wraps MaxPicOrderCntLsb (16): lsb 14 -> 2 is +4 (8-3), so frames go 0, 6, 14, 18.
#[test]
fn frame_pocs_follow_the_msb_wrap() {
    let data = stream(
        false,
        &[
            slice_nal(&idr(0)),
            slice_nal(&slice(1, 6, 0)),
            slice_nal(&slice(2, 14, 0)),
            slice_nal(&slice(2, 14, 1)),
            slice_nal(&slice(3, 2, 0)),
        ],
    );
    let pocs: Vec<i32> = extract_annex_b_frames(&data)
        .unwrap()
        .iter()
        .map(|f| f.poc)
        .collect();
    assert_eq!(pocs, [0, 6, 14, 18]);
}

/// An access unit delimiter ends a frame even when the next slice would not start one (same
/// frame_num, first_mb_in_slice != 0); an AUD before the first slice or twice in a row makes
/// no empty frame.
#[test]
fn access_unit_delimiters_end_frames() {
    let data = stream(
        false,
        &[
            aud(),
            slice_nal(&idr(0)),
            aud(),
            aud(),
            slice_nal(&slice(1, 2, 0)),
            aud(),
            slice_nal(&slice(1, 2, 2)),
        ],
    );
    let frames = extract_annex_b_frames(&data).unwrap();
    assert_eq!(
        summary(&frames),
        [
            (AvcFrameType::I, 0, 0),
            (AvcFrameType::I, 1, 2),
            (AvcFrameType::I, 1, 2)
        ]
    );
    assert_eq!(
        frames[2].slice_header.as_ref().unwrap().first_mb_in_slice,
        2
    );
}

/// A redundant slice (redundant_pic_cnt > 0) starting at macroblock 0 belongs to the primary
/// picture's access unit (7.4.1.2.3): it stays in the frame and takes its POC.
#[test]
fn redundant_slices_stay_in_the_primary_frame() {
    let red = Slice {
        redundant: Some(1),
        ..slice(1, 2, 0)
    };
    let primary = Slice {
        redundant: Some(0),
        ..slice(1, 2, 0)
    };
    let next = Slice {
        redundant: Some(0),
        ..slice(2, 4, 0)
    };
    let first = Slice {
        redundant: Some(0),
        ..idr(0)
    };
    let data = stream(
        true,
        &[
            slice_nal(&first),
            slice_nal(&primary),
            slice_nal(&red),
            slice_nal(&next),
        ],
    );
    let frames = extract_annex_b_frames(&data).unwrap();
    assert_eq!(
        summary(&frames),
        [
            (AvcFrameType::I, 0, 0),
            (AvcFrameType::I, 1, 2),
            (AvcFrameType::I, 2, 4)
        ]
    );
    assert_eq!(nal_count(&frames[1]), 2);
}

/// IdrPicFlag alone starts a frame: an IDR slice that repeats the frame_num of the picture
/// before and does not start at macroblock 0.
#[test]
fn idr_flag_change_starts_a_frame() {
    let data = stream(
        false,
        &[
            slice_nal(&idr(0)),
            slice_nal(&slice(0, 2, 1)),
            slice_nal(&idr(1)),
        ],
    );
    let frames = extract_annex_b_frames(&data).unwrap();
    assert_eq!(frames.len(), 3);
    assert_eq!(
        frames.iter().map(|f| f.is_idr).collect::<Vec<_>>(),
        [true, false, true]
    );
}

/// VCL NAL units without a parsed slice header: a data partition (type 2, never parsed) joins
/// the frame it follows; a frame made only of unparsed units has type Unknown, POC 0, no
/// header; when its first unit is unparsed, a later slice gives the frame its header and POC.
#[test]
fn unparsed_vcl_units_join_frames() {
    let partition = vec![0, 0, 0, 1, 0x42, 0x80];
    // A slice whose PPS (9) does not exist: parse_slice_header fails
    let mut w = BitWriter::default();
    w.ue(0).ue(7).ue(9);
    let orphan = annexb_nal(0x41, &w.finish());

    // Unparsed units only
    let frames = extract_annex_b_frames(&[partition.clone(), orphan.clone()].concat()).unwrap();
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0].frame_type, AvcFrameType::Unknown);
    assert_eq!((frames[0].poc, frames[0].frame_num), (0, 0));
    assert!(frames[0].slice_header.is_none());
    assert_eq!(nal_count(&frames[0]), 2);

    // A partition after a slice joins its frame
    let data = stream(
        false,
        &[
            slice_nal(&idr(0)),
            slice_nal(&slice(1, 2, 0)),
            partition.clone(),
            slice_nal(&slice(2, 4, 0)),
        ],
    );
    let frames = extract_annex_b_frames(&data).unwrap();
    assert_eq!(frames.iter().map(nal_count).collect::<Vec<_>>(), [1, 2, 1]);
    assert_eq!(frames[1].poc, 2);

    // An unparsed unit first, after an AUD: the slice behind it names the frame
    let data = stream(
        false,
        &[
            slice_nal(&idr(0)),
            aud(),
            orphan,
            slice_nal(&slice(1, 2, 1)),
            slice_nal(&slice(2, 4, 0)),
        ],
    );
    let frames = extract_annex_b_frames(&data).unwrap();
    assert_eq!(
        summary(&frames),
        [
            (AvcFrameType::I, 0, 0),
            (AvcFrameType::I, 1, 2),
            (AvcFrameType::I, 2, 4)
        ]
    );
    assert_eq!(nal_count(&frames[1]), 2);
    assert_eq!(
        frames[1].slice_header.as_ref().unwrap().first_mb_in_slice,
        1
    );
}

// ---------------------------------------------------------------------------
// x264 clips (test_data/README.md) against FFmpeg 9.1 -debug pict
// ---------------------------------------------------------------------------

fn clip(name: &str) -> Vec<u8> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test_data");
    std::fs::read(root.join(name)).unwrap_or_else(|e| panic!("{name}: {e}"))
}

/// Every frame's POC, frame_num and type are those of every slice `parse_avc` parsed inside its
/// byte range, and the frames' NAL units are all the VCL units, in order.
fn assert_frames_match_slices(data: &[u8], frames: &[AvcFrame]) {
    let stream = parse_avc(data).unwrap();
    let mut slices = stream.slices.iter().peekable();
    for f in frames {
        let end = f.offset + f.size;
        let mut n = 0;
        while let Some(s) = slices.peek() {
            let off = stream.nal_units[s.nal_index].offset;
            if off >= end {
                break;
            }
            assert!(
                off >= f.offset,
                "slice at {off} before frame {}",
                f.frame_index
            );
            assert_eq!(s.poc, f.poc, "frame {}", f.frame_index);
            assert_eq!(s.header.frame_num, f.frame_num);
            n += 1;
            slices.next();
        }
        if f.slice_header.is_some() {
            assert!(n > 0, "frame {} has a header but no slice", f.frame_index);
        }
    }
    assert!(slices.next().is_none(), "slices after the last frame");
}

/// One slice per picture, I P B B B ..., POC type 0.
#[test]
fn x264_one_slice_clip() {
    let data = clip("avc_test.h264");
    let frames = extract_annex_b_frames(&data).unwrap();
    use AvcFrameType::{B, I, P};
    let want = [
        (I, 0),
        (P, 8),
        (B, 4),
        (B, 2),
        (B, 6),
        (P, 16),
        (B, 12),
        (B, 10),
        (B, 14),
        (P, 24),
        (B, 20),
        (B, 18),
        (B, 22),
        (P, 32),
        (B, 28),
        (B, 26),
        (B, 30),
        (P, 40),
        (B, 36),
        (B, 34),
        (B, 38),
        (P, 48),
        (B, 44),
        (B, 42),
        (B, 46),
        (P, 56),
        (B, 52),
        (B, 50),
        (B, 54),
        (P, 58),
    ];
    let got: Vec<_> = frames.iter().map(|f| (f.frame_type, f.poc)).collect();
    assert_eq!(got, want);
    assert_frames_match_slices(&data, &frames);
}

/// Four slices per MBAFF picture (TopFieldOrderCnt = BottomFieldOrderCnt + 1, PicOrderCnt the
/// bottom one), B pyramid: three pictures share frame_num 4 and three 6, so only
/// first_mb_in_slice 0 separates them.
#[test]
fn x264_four_slice_mbaff_clip() {
    let data = clip("avc_x264_slices4_mbaff_64x128.h264");
    let frames = extract_annex_b_frames(&data).unwrap();
    use AvcFrameType::{B, I, P};
    let want = [
        (I, 0, 0),
        (P, 1, 2),
        (P, 2, 10),
        (B, 3, 6),
        (B, 4, 4),
        (B, 4, 8),
        (P, 4, 18),
        (B, 5, 14),
        (B, 6, 12),
        (B, 6, 16),
        (P, 6, 22),
        (B, 7, 20),
    ];
    assert_eq!(summary(&frames), want);
    for f in &frames {
        assert_eq!(nal_count(f), 4, "frame {}", f.frame_index);
        assert_eq!((f.width, f.height), (64, 128));
        let h = f.slice_header.as_ref().unwrap();
        assert_eq!(h.first_mb_in_slice, 0);
        assert_eq!(h.delta_pic_order_cnt_bottom, -1);
    }
    assert_frames_match_slices(&data, &frames);
}

/// The two mmco 5 clips of `poc_test.rs`: two slices per picture, POC reset to 0 at the mmco 5
/// pictures (8.2.1).
#[test]
fn x264_mmco5_clips() {
    let pocs = |name: &str| -> Vec<i32> {
        let data = clip(name);
        let frames = extract_annex_b_frames(&data).unwrap();
        assert!(frames.iter().all(|f| nal_count(f) == 2));
        assert_frames_match_slices(&data, &frames);
        frames.iter().map(|f| f.poc).collect()
    };
    assert_eq!(
        pocs("avc_x264_mmco5_poc2_64x32.h264"),
        [0, 2, 4, 0, 2, 4, 6, 8, 10, 0, 2, 4, 6, 8, 10]
    );
    assert_eq!(
        pocs("avc_x264_mmco5_poc0_64x32.h264"),
        [
            0, 6, 2, 4, 12, 8, 10, 18, 14, 16, 0, -4, -2, 6, 2, 4, 12, 8, 10, 18, 14, 16, 24, 20,
            22, 28, 26, 34, 30, 32
        ]
    );
}

/// Every prefix of the four-slice clip: never panics, and every frame agrees with the slices
/// parsed from that prefix.
#[test]
fn every_prefix_of_the_four_slice_clip() {
    let data = clip("avc_x264_slices4_mbaff_64x128.h264");
    for len in 0..=data.len() {
        let prefix = &data[..len];
        match extract_annex_b_frames(prefix) {
            Ok(frames) => {
                for (i, f) in frames.iter().enumerate() {
                    assert_eq!(f.frame_index, i);
                    assert!(f.offset + f.size <= len);
                }
                if parse_avc(prefix).is_ok() {
                    assert_frames_match_slices(prefix, &frames);
                }
            }
            Err(_) => assert!(parse_avc(prefix).is_err(), "len {len}"),
        }
    }
}

// ---------------------------------------------------------------------------
// Property
// ---------------------------------------------------------------------------

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    /// Pictures of 1..4 slices (first_mb 0..3 in order), each picture's lsb a step of 1..7
    /// from the last (mod 16), random AUDs before pictures: one frame per picture with the
    /// POC `parse_avc` gives its first slice, and the frames hold every VCL NAL unit once.
    #[test]
    fn one_frame_per_picture(
        pics in prop::collection::vec((1usize..=4, 1u64..8, any::<bool>()), 1..12),
    ) {
        let mut parts = Vec::new();
        let mut lsb = 0u64;
        let mut vcl_bytes = 0usize;
        for (i, &(n, step, with_aud)) in pics.iter().enumerate() {
            if with_aud {
                parts.push(aud());
            }
            if i > 0 {
                lsb = (lsb + step) % 16;
            }
            for mb in 0..n as u64 {
                let s = if i == 0 { idr(mb) } else { slice(i as u64 % 16, lsb, mb) };
                let nal = slice_nal(&s);
                vcl_bytes += nal.len();
                parts.push(nal);
            }
        }
        let data = stream(false, &parts);
        let frames = extract_annex_b_frames(&data).unwrap();
        let s = parse_avc(&data).unwrap();
        let firsts: Vec<i32> = s
            .slices
            .iter()
            .filter(|x| x.header.first_mb_in_slice == 0)
            .map(|x| x.poc)
            .collect();
        prop_assert_eq!(frames.len(), pics.len());
        prop_assert_eq!(frames.iter().map(|f| f.poc).collect::<Vec<_>>(), firsts);
        prop_assert_eq!(
            frames.iter().map(nal_count).collect::<Vec<_>>(),
            pics.iter().map(|p| p.0).collect::<Vec<_>>()
        );
        prop_assert_eq!(frames.iter().map(|f| f.size).sum::<usize>(), vcl_bytes);
        for w in frames.windows(2) {
            prop_assert!(w[0].offset + w[0].size <= w[1].offset);
        }
        assert_frames_match_slices(&data, &frames);
    }
}

bitvue_test_alloc::install!();
