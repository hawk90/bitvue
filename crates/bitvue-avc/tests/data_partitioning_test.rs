//! Slice data partitioning (Extended profile, nal_unit_type 2 / 3 / 4; #957). The slice header
//! of a partitioned slice is in partition A (7.3.2.9.1: slice_header(), slice_id ue(v),
//! slice_data()); partitions B and C start with slice_id, then colour_plane_id when the SPS has
//! separate_colour_plane_flag and redundant_pic_cnt when the PPS has
//! redundant_pic_cnt_present_flag (7.3.2.9.2, 7.3.2.9.3). Before, `parse_avc` parsed no
//! partition A, so a partitioned picture had no slice: no 7.4.1.2.4 picture boundary, no POC,
//! and `extract_annex_b_frames` merged every partitioned picture after the first into one frame.
//!
//! No encoder at hand writes data partitioning (x264 and FFmpeg's encoders do not; FFmpeg 9.1's
//! H.264 decoder skips nal_unit_type 2..4 and its trace_headers bitstream filter cannot
//! decompose them), so every stream here is built bit by bit:
//! - each boundary case on its own (7.4.1.2.4 fields carried only by partitions A, partitions
//!   B / C without their A, across an access unit delimiter, redundant and colour plane
//!   partitions with the same slice_id);
//! - the partition headers at their bounds (largest ue(v), every flag combination, cut short);
//! - the overlay walker on a partition A (slice_id, then macroblock layers without residual);
//! - every prefix of a partitioned stream (truncation at every byte);
//! - property: random pictures with partitioned and unpartitioned slices in random order and
//!   partitions B / C interleaved anywhere after their partition A.

use bitvue_avc::{
    extract_annex_b_frames, extract_mb_type_grid, extract_mv_grid, parse_avc, parse_nal_units,
    parse_partition_bc_header, parse_partition_slice_id, parse_pps, parse_sps, AvcFrame,
    AvcFrameType, AvcStream, PartitionHeader,
};
use proptest::prelude::*;

// ---------------------------------------------------------------------------
// Bit writer and stream builder (POC type 0, CAVLC, 2x2 macroblocks)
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

/// SPS 0: Extended profile (88), POC type 0 with MaxPicOrderCntLsb 16, MaxFrameNum 16, 2x2
/// macroblocks.
fn sps_extended() -> Vec<u8> {
    let mut w = BitWriter::default();
    w.u(8, 88).u(8, 0).u(8, 30).ue(0);
    w.ue(0).ue(0).ue(0);
    w.ue(1).flag(false).ue(1).ue(1).flag(true);
    w.flag(true).flag(false).flag(false);
    annexb_nal(0x67, &w.finish())
}

/// SPS 1: High 4:4:4 Predictive (244), chroma_format_idc 3 with separate_colour_plane_flag,
/// otherwise as SPS 0. (Data partitioning is an Extended profile tool; the syntax of 7.3.2.9 does
/// not depend on the profile, and only this SPS can carry colour_plane_id.)
fn sps_separate_planes() -> Vec<u8> {
    let mut w = BitWriter::default();
    w.u(8, 244).u(8, 0).u(8, 30).ue(1);
    w.ue(3).flag(true).ue(0).ue(0).flag(false).flag(false);
    w.ue(0).ue(0).ue(0);
    w.ue(1).flag(false).ue(1).ue(1).flag(true);
    w.flag(true).flag(false).flag(false);
    annexb_nal(0x67, &w.finish())
}

/// PPS `id` on SPS `sps_id`, CAVLC, one reference index, redundant_pic_cnt_present_flag
/// `redundant`.
fn pps(id: u64, sps_id: u64, redundant: bool) -> Vec<u8> {
    let mut w = BitWriter::default();
    w.ue(id).ue(sps_id).flag(false).flag(false).ue(0);
    w.ue(0).ue(0).flag(false).u(2, 0);
    w.se(0).se(0).se(0);
    w.flag(false).flag(false).flag(redundant);
    annexb_nal(0x68, &w.finish())
}

/// PPS 0: SPS 0, no redundant_pic_cnt. PPS 1: SPS 0, redundant_pic_cnt. PPS 2: SPS 1 (colour
/// planes), redundant_pic_cnt.
fn parameter_sets() -> Vec<u8> {
    let mut out = sps_extended();
    out.extend(sps_separate_planes());
    out.extend(pps(0, 0, false));
    out.extend(pps(1, 0, true));
    out.extend(pps(2, 1, true));
    out
}

const PPS_PLANES: u64 = 2;

#[derive(Clone, Copy, Debug)]
struct Slice {
    idr: bool,
    nal_ref_idc: u8,
    pps_id: u64,
    plane: u64,
    frame_num: u64,
    lsb: u64,
    first_mb: u64,
    redundant: u64,
    /// P (5) or I (7) slice_type.
    p: bool,
}

fn slice(frame_num: u64, lsb: u64, first_mb: u64) -> Slice {
    Slice {
        idr: false,
        nal_ref_idc: 2,
        pps_id: 0,
        plane: 0,
        frame_num,
        lsb,
        first_mb,
        redundant: 0,
        p: false,
    }
}

fn idr(first_mb: u64) -> Slice {
    Slice {
        idr: true,
        nal_ref_idc: 3,
        ..slice(0, 0, first_mb)
    }
}

fn slice_header(w: &mut BitWriter, s: &Slice) {
    w.ue(s.first_mb).ue(if s.p { 5 } else { 7 }).ue(s.pps_id);
    if s.pps_id == PPS_PLANES {
        w.u(2, s.plane);
    }
    w.u(4, s.frame_num);
    if s.idr {
        w.ue(0);
    }
    w.u(4, s.lsb);
    if s.pps_id != 0 {
        w.ue(s.redundant);
    }
    if s.p {
        // num_ref_idx_active_override_flag, ref_pic_list_modification_flag_l0
        w.flag(false).flag(false);
    }
    if s.nal_ref_idc != 0 {
        w.flag(false);
        if s.idr {
            w.flag(false);
        }
    }
    w.se(0);
}

/// A slice without partitioning (nal_unit_type 1 or 5, 7.3.2.8).
fn slice_nal(s: &Slice) -> Vec<u8> {
    let mut w = BitWriter::default();
    slice_header(&mut w, s);
    annexb_nal(
        (s.nal_ref_idc << 5) | if s.idr { 5 } else { 1 },
        &w.finish(),
    )
}

/// Partition A (7.3.2.9.1): slice_header(), slice_id, then `data` as slice_data().
fn part_a_with(s: &Slice, slice_id: u64, data: impl FnOnce(&mut BitWriter)) -> Vec<u8> {
    let mut w = BitWriter::default();
    slice_header(&mut w, s);
    w.ue(slice_id);
    data(&mut w);
    annexb_nal((s.nal_ref_idc << 5) | 2, &w.finish())
}

fn part_a(s: &Slice, slice_id: u64) -> Vec<u8> {
    part_a_with(s, slice_id, |_| {})
}

/// Partition B (3) or C (4) of the slice `s` (7.3.2.9.2, 7.3.2.9.3): slice_id, colour_plane_id
/// and redundant_pic_cnt by the parameter sets of `s`, then some slice_data() bits.
fn part_bc(nal_type: u8, s: &Slice, slice_id: u64) -> Vec<u8> {
    let mut w = BitWriter::default();
    w.ue(slice_id);
    if s.pps_id == PPS_PLANES {
        w.u(2, s.plane);
    }
    if s.pps_id != 0 {
        w.ue(s.redundant);
    }
    w.u(8, 0xA5);
    annexb_nal((s.nal_ref_idc << 5) | nal_type, &w.finish())
}

fn part_b(s: &Slice, slice_id: u64) -> Vec<u8> {
    part_bc(3, s, slice_id)
}

fn part_c(s: &Slice, slice_id: u64) -> Vec<u8> {
    part_bc(4, s, slice_id)
}

fn aud() -> Vec<u8> {
    vec![0, 0, 0, 1, 0x09, 0xF0]
}

fn stream(parts: &[Vec<u8>]) -> Vec<u8> {
    let mut out = parameter_sets();
    for p in parts {
        out.extend_from_slice(p);
    }
    out
}

/// (NAL units, POC, type) per frame.
fn frames_of(parts: &[Vec<u8>]) -> Vec<(usize, i32, AvcFrameType)> {
    extract_annex_b_frames(&stream(parts))
        .unwrap()
        .iter()
        .map(|f| (nal_count(f), f.poc, f.frame_type))
        .collect()
}

fn nal_count(f: &AvcFrame) -> usize {
    bitvue_engine::annex_b::find_nal_ranges(&f.nal_data).len()
}

/// Index of the first NAL unit after the parameter sets.
const FIRST: usize = 5;

/// (nal_index - FIRST, slice index of its partition A) per partition B / C.
fn links(s: &AvcStream) -> Vec<(usize, Option<usize>)> {
    s.partitions
        .iter()
        .map(|p| (p.nal_index - FIRST, p.partition_a.map(|(i, _)| i)))
        .collect()
}

// ---------------------------------------------------------------------------
// Slices, POC and frames
// ---------------------------------------------------------------------------

/// An IDR picture, then two partitioned pictures (two slices with A, B, C each, then one with
/// A, C): every partition A is a slice with its header, slice_id and POC, each picture is one
/// frame with all its partitions, and each partition B / C names its partition A (before: two
/// frames, the partitioned pictures merged into one without a header or POC).
#[test]
fn partitioned_pictures_are_slices_with_poc() {
    let p1 = slice(1, 2, 0);
    let p1b = slice(1, 2, 2);
    let p2 = slice(2, 4, 0);
    let parts = [
        slice_nal(&idr(0)),
        part_a(&p1, 0),
        part_b(&p1, 0),
        part_c(&p1, 0),
        part_a(&p1b, 1),
        part_b(&p1b, 1),
        part_c(&p1b, 1),
        part_a(&p2, 0),
        part_c(&p2, 0),
    ];
    let s = parse_avc(&stream(&parts)).unwrap();
    let got: Vec<_> = s
        .slices
        .iter()
        .map(|s| {
            (
                s.nal_index - FIRST,
                s.slice_id,
                s.first_in_picture,
                s.poc,
                s.header.first_mb_in_slice,
            )
        })
        .collect();
    assert_eq!(
        got,
        [
            (0, None, true, 0, 0),
            (1, Some(0), true, 2, 0),
            (4, Some(1), false, 2, 2),
            (7, Some(0), true, 4, 0),
        ]
    );
    assert_eq!(s.frame_count(), 3);
    assert_eq!(
        links(&s),
        [
            (2, Some(1)),
            (3, Some(1)),
            (5, Some(2)),
            (6, Some(2)),
            (8, Some(3))
        ]
    );
    let header = s.partitions[0].partition_a.unwrap().1;
    assert_eq!(
        header,
        PartitionHeader {
            slice_id: 0,
            colour_plane_id: 0,
            redundant_pic_cnt: 0
        }
    );
    use AvcFrameType::I;
    assert_eq!(frames_of(&parts), [(1, 0, I), (6, 2, I), (2, 4, I)]);
    let frames = extract_annex_b_frames(&stream(&parts)).unwrap();
    assert!(frames[0].is_idr && !frames[1].is_idr && !frames[2].is_idr);
    assert_eq!(frames[2].frame_num, 2);
}

/// FFmpeg 9.1's H.264 parser (`ffprobe -show_packets` on this stream written to a file) cuts it
/// into packets at bytes 0..55 (parameter sets and the IDR slice), 55..93 (A, B, C, A, C of
/// frame_num 1) and 93..101 (A of frame_num 2): the frames here are the same byte ranges, the
/// first one from its slice. (Its decoder skips nal_unit_type 2..4 and conceals; trace_headers
/// reports "Decomposition unimplemented" for them.)
#[test]
fn ffmpeg_parser_cuts_the_same_pictures() {
    let p1 = slice(1, 2, 0);
    let p1b = slice(1, 2, 2);
    let data = stream(&[
        slice_nal(&idr(0)),
        part_a(&p1, 0),
        part_b(&p1, 0),
        part_c(&p1, 0),
        part_a(&p1b, 1),
        part_c(&p1b, 1),
        part_a(&slice(2, 4, 0), 0),
    ]);
    assert_eq!(data.len(), 101);
    let frames = extract_annex_b_frames(&data).unwrap();
    let ranges: Vec<(usize, usize)> = frames
        .iter()
        .map(|f| (f.offset, f.offset + f.size))
        .collect();
    assert_eq!(ranges, [(parameter_sets().len(), 55), (55, 93), (93, 101)]);
}

/// Each 7.4.1.2.4 field carried only by partitions A splits pictures that do not restart at
/// MB 0: pic_order_cnt_lsb (two non-reference pictures sharing frame_num), nal_ref_idc 0 / non-0,
/// pic_parameter_set_id. Partitions A in arbitrary slice order stay one picture.
#[test]
fn picture_boundaries_from_partition_a_headers() {
    let nr = |lsb, mb| Slice {
        nal_ref_idc: 0,
        ..slice(1, lsb, mb)
    };
    let mut other_pps = slice(1, 6, 1);
    other_pps.pps_id = 1;
    let parts = [
        slice_nal(&idr(0)),
        part_a(&nr(2, 3), 0),
        part_a(&nr(2, 0), 1),
        part_a(&nr(4, 2), 0),
        part_a(&slice(1, 4, 1), 0),
        part_a(&other_pps, 0),
        part_b(&other_pps, 0),
    ];
    let s = parse_avc(&stream(&parts)).unwrap();
    assert_eq!(
        s.slices
            .iter()
            .map(|s| (s.first_in_picture, s.poc))
            .collect::<Vec<_>>(),
        [
            (true, 0),
            (true, 2),
            (false, 2),
            (true, 4),
            (true, 4),
            (true, 6)
        ]
    );
    assert_eq!(s.frame_count(), 5);
    let n: Vec<usize> = frames_of(&parts).iter().map(|f| f.0).collect();
    assert_eq!(n, [1, 2, 1, 1, 2]);
    // the partition B with the redundant_pic_cnt of PPS 1 found its partition A
    assert_eq!(links(&s), [(6, Some(5))]);
}

/// A partition B / C whose partition A is not in its access unit names none: before any
/// partition A, after the IDR picture, with another slice_id, after a new picture started,
/// across an access unit delimiter, and after a partition A whose header does not parse (PPS 9
/// does not exist). It joins the current frame and never starts one (not after the IDR picture
/// either, whose IdrPicFlag differs); with no current frame it opens one that the next parsed
/// slice joins unless that slice is an IDR slice (IdrPicFlag 1 against the partition's 0).
#[test]
fn partitions_without_their_partition_a() {
    let p1 = slice(1, 2, 0);
    let p2 = slice(2, 4, 0);
    let p3 = slice(3, 6, 0);
    let mut lost = slice(4, 8, 0);
    lost.pps_id = 9;
    let parts = [
        part_b(&p1, 0),
        slice_nal(&idr(0)),
        part_b(&p1, 0),
        part_a(&p1, 0),
        part_c(&p1, 1),
        part_a(&p2, 1),
        part_b(&p1, 0),
        aud(),
        part_c(&p1, 0),
        part_a(&p3, 1),
        part_a(&lost, 0),
        part_b(&p1, 0),
    ];
    let s = parse_avc(&stream(&parts)).unwrap();
    assert_eq!(
        links(&s),
        [
            (0, None),
            (2, None),
            (4, None),
            (6, None),
            (8, None),
            (11, None)
        ]
    );
    assert_eq!(s.frame_count(), 4);
    use AvcFrameType::{Unknown, I};
    assert_eq!(
        frames_of(&parts),
        [(1, 0, Unknown), (2, 0, I), (2, 2, I), (2, 4, I), (4, 6, I)]
    );
    let frames = extract_annex_b_frames(&stream(&parts)).unwrap();
    assert!(!frames[0].is_idr && frames[1].is_idr);
}

/// Two partitions A with the same slice_id in one picture (not allowed, 7.4.2.8): a partition B
/// after both names the later one.
#[test]
fn repeated_slice_id_names_the_latest_partition_a() {
    let parts = [
        slice_nal(&idr(0)),
        part_a(&slice(1, 2, 0), 0),
        part_a(&slice(1, 2, 2), 0),
        part_b(&slice(1, 2, 0), 0),
    ];
    let s = parse_avc(&stream(&parts)).unwrap();
    assert_eq!(links(&s), [(3, Some(2))]);
}

/// Redundant partitions (PPS 1) with the slice_id of their primary partition: a partition B / C
/// names the partition A with its own redundant_pic_cnt, the latest one first, even when a
/// redundant partition A came in between. Redundant partitions A are slices of the access unit
/// that do not start a picture.
#[test]
fn redundant_partitions_name_the_partition_a_with_their_redundant_pic_cnt() {
    let primary = Slice {
        pps_id: 1,
        ..slice(1, 2, 0)
    };
    let red1 = Slice {
        redundant: 1,
        ..primary
    };
    let red2 = Slice {
        redundant: 2,
        ..primary
    };
    let parts = [
        slice_nal(&idr(0)),
        part_a(&primary, 0),
        part_a(&red1, 0),
        part_b(&red1, 0),
        part_c(&primary, 0),
        part_b(&red2, 0),
        part_a(&red2, 0),
        part_c(&red2, 0),
        part_a(&slice(2, 4, 0), 0),
    ];
    let s = parse_avc(&stream(&parts)).unwrap();
    assert_eq!(
        s.slices
            .iter()
            .map(|s| (s.first_in_picture, s.header.redundant_pic_cnt))
            .collect::<Vec<_>>(),
        [(true, 0), (true, 0), (false, 1), (false, 2), (true, 0)]
    );
    // the partition B of red2 before red2's partition A has none
    assert_eq!(
        links(&s),
        [(3, Some(2)), (4, Some(1)), (5, None), (7, Some(3))]
    );
    let red = s.partitions[0].partition_a.unwrap().1;
    assert_eq!(red.redundant_pic_cnt, 1);
    assert_eq!(s.frame_count(), 3);
    let n: Vec<usize> = frames_of(&parts).iter().map(|f| f.0).collect();
    assert_eq!(n, [1, 7, 1]);
}

/// Separate colour planes (SPS 1): partitions A of the three planes share slice_id 0; each
/// partition B / C names the one of its colour_plane_id, and the three are one picture (one
/// MB-0 slice per plane).
#[test]
fn colour_plane_partitions_share_slice_id() {
    let plane = |plane| Slice {
        pps_id: PPS_PLANES,
        plane,
        ..slice(1, 2, 0)
    };
    let parts = [
        slice_nal(&idr(0)),
        part_a(&plane(0), 0),
        part_a(&plane(1), 0),
        part_a(&plane(2), 0),
        part_b(&plane(1), 0),
        part_c(&plane(0), 0),
        part_b(&plane(2), 0),
        part_c(&plane(3), 0),
    ];
    let s = parse_avc(&stream(&parts)).unwrap();
    assert_eq!(
        links(&s),
        [(4, Some(2)), (5, Some(1)), (6, Some(3)), (7, None)]
    );
    let planes: Vec<u8> = s
        .partitions
        .iter()
        .filter_map(|p| p.partition_a.map(|(_, h)| h.colour_plane_id))
        .collect();
    assert_eq!(planes, [1, 0, 2]);
    assert_eq!(s.frame_count(), 2);
    assert_eq!(
        frames_of(&parts).iter().map(|f| f.0).collect::<Vec<_>>(),
        [1, 7]
    );
}

/// A partition A after an IDR picture (IdrPicFlag 0 against 1) starts a picture even with the
/// IDR picture's frame_num and pic_order_cnt_lsb, and its header has no idr_pic_id: the slice
/// QP and slice_id after it come out right.
#[test]
fn partition_a_has_idr_pic_flag_0() {
    let parts = [
        slice_nal(&idr(0)),
        part_a(&slice(0, 0, 1), 37),
        part_b(&slice(0, 0, 1), 37),
    ];
    let s = parse_avc(&stream(&parts)).unwrap();
    assert_eq!(s.slices.len(), 2);
    assert!(s.slices[1].first_in_picture);
    assert_eq!(s.slices[1].slice_id, Some(37));
    assert_eq!(s.slices[1].header.idr_pic_id, 0);
    assert_eq!(s.slices[1].header.slice_qp_delta, 0);
    assert_eq!(links(&s), [(2, Some(1))]);
    assert_eq!(s.idr_frames().len(), 1);
    assert_eq!(
        bitvue_avc::parse_avc_quick(&stream(&parts))
            .unwrap()
            .frame_count,
        2
    );
}

// ---------------------------------------------------------------------------
// Partition headers at their bounds
// ---------------------------------------------------------------------------

fn rbsp(f: impl FnOnce(&mut BitWriter)) -> Vec<u8> {
    let mut w = BitWriter::default();
    f(&mut w);
    w.finish()
}

fn payload(nal: &[u8]) -> Vec<u8> {
    parse_nal_units(nal).unwrap()[0].payload.clone()
}

/// slice_id at 0 and at the largest ue(v) the reader takes, every combination of the
/// colour_plane_id / redundant_pic_cnt presence flags, and each header cut short.
#[test]
fn partition_header_fields_and_presence_flags() {
    let sps_plain = parse_sps(&payload(&sps_extended())).unwrap();
    let sps_planes = parse_sps(&payload(&sps_separate_planes())).unwrap();
    let pps_plain = parse_pps(&payload(&pps(0, 0, false))).unwrap();
    let pps_red = parse_pps(&payload(&pps(1, 0, true))).unwrap();
    let max = u64::from(u32::MAX - 1);
    for slice_id in [0, 1, 255, max] {
        for (sps, planes) in [(&sps_plain, false), (&sps_planes, true)] {
            for (pps, red) in [(&pps_plain, false), (&pps_red, true)] {
                let mut bits = BitWriter::default();
                bits.ue(slice_id);
                if planes {
                    bits.u(2, 3);
                }
                if red {
                    bits.ue(127);
                }
                let full = bits.bits.clone();
                let data = bits.finish();
                let want = PartitionHeader {
                    slice_id: slice_id as u32,
                    colour_plane_id: if planes { 3 } else { 0 },
                    redundant_pic_cnt: if red { 127 } else { 0 },
                };
                assert_eq!(parse_partition_bc_header(&data, sps, pps).unwrap(), want);
                assert_eq!(parse_partition_slice_id(&data).unwrap(), slice_id as u32);
                // Every cut inside the fields, padded with zeros to the byte (no stop bit): a cut
                // at or before the last 1 bit loses it, so an error or another header; a cut in
                // the zeros after it, an error or the same header.
                let last_one = full.iter().rposition(|&b| b).unwrap();
                for cut in 0..full.len() {
                    let bytes: Vec<u8> = full[..cut]
                        .chunks(8)
                        .map(|c| {
                            let v = c.iter().fold(0u8, |acc, &b| (acc << 1) | b as u8);
                            v << (8 - c.len())
                        })
                        .collect();
                    let r = parse_partition_bc_header(&bytes, sps, pps);
                    let at = format!("cut {cut} of slice_id {slice_id} planes {planes} red {red}");
                    match r {
                        Ok(h) if cut <= last_one => assert_ne!(h, want, "{at}"),
                        Ok(h) => assert_eq!(h, want, "{at}"),
                        Err(_) => {}
                    }
                    if cut == 0 {
                        assert!(r.is_err(), "{at}");
                    }
                }
            }
        }
    }
    // ue(v) past 32 bits and empty data are errors
    let too_big = rbsp(|w| {
        w.u(33, 0).u(1, 1).u(32, 0);
    });
    assert!(parse_partition_slice_id(&too_big).is_err());
    assert!(parse_partition_slice_id(&[]).is_err());
    assert!(parse_partition_bc_header(&[], &sps_plain, &pps_plain).is_err());
}

/// A partition A whose data ends inside slice_id (no stop bit after the header): the header
/// alone is not a partition A, so it is no slice. A partition B with no payload byte is no
/// partition.
#[test]
fn partition_a_cut_inside_slice_id_is_no_slice() {
    let p1 = slice(1, 2, 0);
    let mut w = BitWriter::default();
    slice_header(&mut w, &p1);
    // slice_id 1000 needs 19 bits: keep its leading zeros only, padded with zeros
    w.u(9, 0);
    while !w.bits.len().is_multiple_of(8) {
        w.bits.push(false);
    }
    let bytes: Vec<u8> = w
        .bits
        .chunks(8)
        .map(|c| c.iter().fold(0u8, |acc, &b| (acc << 1) | b as u8))
        .collect();
    let mut nal = vec![0, 0, 0, 1, (2 << 5) | 2];
    nal.extend(&bytes);
    nal.push(0x80); // keep the payload from ending in zero bytes the NAL parser would drop
    let parts = [slice_nal(&idr(0)), nal, vec![0, 0, 0, 1, (2 << 5) | 3]];
    let s = parse_avc(&stream(&parts)).unwrap();
    assert_eq!(s.slices.len(), 1);
    assert!(s.partitions.is_empty());
}

// ---------------------------------------------------------------------------
// Overlay walker on a partition A
// ---------------------------------------------------------------------------

/// A P partition A: MB 0 P_L0_16x16 with mvd (3, -2), coded_block_pattern code 1 and
/// mb_qp_delta, then mb_skip_run 3. The residual of MB 0 is in partitions B / C, so the walker
/// goes on to the 3 skipped macroblocks; it reads slice_id first (before, slice_id 5 was taken
/// for mb_skip_run and MB 0 came out skipped).
#[test]
fn overlay_reads_partition_a_without_residual() {
    let p = Slice {
        p: true,
        ..slice(1, 2, 0)
    };
    let a = part_a_with(&p, 5, |w| {
        w.ue(0).ue(0).se(3).se(-2).ue(1).se(0).ue(3);
    });
    let data = stream(&[slice_nal(&idr(0)), a]);
    let nals = parse_nal_units(&data).unwrap();
    let sps = parse_sps(&nals[0].payload).unwrap();
    let only_a = [nals[0].clone(), nals[2].clone(), nals[6].clone()];
    let (_, _, _, _, types) = extract_mb_type_grid(&only_a, &sps).unwrap();
    // PLuma 3, PSkip 10
    assert_eq!(types, [Some(3), Some(10), Some(10), Some(10)]);
    // The mvd (3, -2) is not the motion vector (that needs the MV prediction of 8.4.1.3, not
    // derived): the MV grid reports the mode and leaves the vector missing (#1130).
    let mv = extract_mv_grid(&only_a, &sps).unwrap();
    assert!(mv.mv_l0[0].is_missing());
    assert_eq!(
        mv.mode.unwrap()[0],
        bitvue_engine::mv_overlay::BlockMode::Inter
    );
}

/// The partitions B / C of that slice next to it add no macroblocks (#958: they have no slice
/// header; before, each was walked as a slice and added a picture of scaffold macroblocks),
/// nor do an auxiliary slice (19) and a slice extension (20).
#[test]
fn overlay_skips_partitions_b_c_and_non_primary_slices() {
    let p = Slice {
        p: true,
        ..slice(1, 2, 0)
    };
    let a = part_a_with(&p, 0, |w| {
        w.ue(0).ue(0).se(3).se(-2).ue(1).se(0).ue(3);
    });
    let mut aux = slice_nal(&slice(1, 2, 0));
    aux[4] = (2 << 5) | 19;
    let ext = vec![0, 0, 0, 1, (2 << 5) | 20, 0x80];
    let data = stream(&[a, part_b(&p, 0), part_c(&p, 0), aux, ext]);
    let nals = parse_nal_units(&data).unwrap();
    let sps = parse_sps(&nals[0].payload).unwrap();
    let (_, _, _, _, types) = extract_mb_type_grid(&nals, &sps).unwrap();
    assert_eq!(types, [Some(3), Some(10), Some(10), Some(10)]);
    let mv = extract_mv_grid(&nals, &sps).unwrap();
    assert_eq!(mv.mv_l0.len(), 4);
    let qp = bitvue_avc::extract_qp_grid(&nals, &sps).unwrap();
    assert_eq!(qp.qp.len(), 4);
}

// ---------------------------------------------------------------------------
// Truncation
// ---------------------------------------------------------------------------

fn sample_stream() -> Vec<u8> {
    let p1 = slice(1, 2, 0);
    let p1b = slice(1, 2, 2);
    let red = Slice {
        pps_id: 1,
        redundant: 1,
        ..slice(1, 2, 0)
    };
    stream(&[
        slice_nal(&idr(0)),
        part_a(&p1b, 1),
        part_a(&p1, 0),
        part_b(&p1b, 1),
        part_c(&p1, 0),
        part_c(&p1b, 1),
        part_b(&p1, 0),
        part_a(&red, 0),
        part_c(&red, 0),
        aud(),
        part_a(&slice(2, 4, 1), 0),
        part_b(&slice(2, 4, 1), 0),
    ])
}

/// Every prefix of a partitioned stream: no panic, each link names a partition A with the
/// partition's slice_id in its access unit before it, frames in order inside the prefix, one
/// frame per picture with a parsed slice.
#[test]
fn every_prefix_of_a_partitioned_stream() {
    let data = sample_stream();
    let full = parse_avc(&data).unwrap();
    assert_eq!(full.slices.len(), 5);
    assert_eq!(full.partitions.len(), 6);
    assert!(full.partitions.iter().all(|p| p.partition_a.is_some()));
    for len in 0..=data.len() {
        let prefix = &data[..len];
        let Ok(s) = parse_avc(prefix) else {
            continue;
        };
        check_links(&s);
        let frames = extract_annex_b_frames(prefix).unwrap();
        for (i, f) in frames.iter().enumerate() {
            assert_eq!(f.frame_index, i);
            assert!(f.offset + f.size <= len);
        }
        let parsed = frames.iter().filter(|f| f.slice_header.is_some()).count();
        assert_eq!(parsed, s.frame_count(), "prefix {len}");
    }
}

fn check_links(s: &AvcStream) {
    for p in &s.partitions {
        if let Some((i, h)) = p.partition_a {
            let a = &s.slices[i];
            assert!(a.nal_index < p.nal_index);
            assert_eq!(a.slice_id, Some(p.slice_id));
            assert_eq!(h.slice_id, p.slice_id);
            assert_eq!(h.redundant_pic_cnt, a.header.redundant_pic_cnt);
            assert_eq!(h.colour_plane_id, a.header.colour_plane_id);
            // no picture starts between the partition A and the partition
            assert!(!s.slices[i + 1..]
                .iter()
                .any(|later| later.nal_index < p.nal_index && later.first_in_picture));
        }
    }
}

// ---------------------------------------------------------------------------
// Property
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
struct PictureSpec {
    reference: bool,
    /// Per slice in stream order: first_mb, partitioned, has B, has C.
    slices: Vec<(u64, bool, bool, bool)>,
    /// Seeds placing each partition B / C after its partition A.
    placement: Vec<u16>,
    aud_before: bool,
}

fn picture() -> impl Strategy<Value = PictureSpec> {
    (
        any::<bool>(),
        (1usize..=4).prop_flat_map(|n| {
            (
                Just((0..4u64).collect::<Vec<_>>()).prop_shuffle(),
                prop::collection::vec((any::<bool>(), any::<bool>(), any::<bool>()), n),
            )
                .prop_map(move |(mut order, kinds)| {
                    if !order[..n].contains(&0) {
                        order[n - 1] = 0;
                    }
                    order.truncate(n);
                    order
                        .into_iter()
                        .zip(kinds)
                        .map(|(mb, (part, b, c))| (mb, part, b, c))
                        .collect::<Vec<_>>()
                })
        }),
        prop::collection::vec(any::<u16>(), 8),
        any::<bool>(),
    )
        .prop_map(|(reference, slices, placement, aud_before)| PictureSpec {
            reference,
            slices,
            placement,
            aud_before,
        })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    /// An IDR picture then random pictures whose slices come in random order, each partitioned
    /// (A, optional B and C) or not, with the partitions B / C of the picture interleaved at
    /// random places after their partition A (and B before or after C): one frame per picture
    /// with all its NAL units, each partition B / C linked to the partition A of its slice,
    /// frame_count() pictures, frame POC that of the picture's first slice.
    #[test]
    fn partitions_interleaved_in_any_order(pics in prop::collection::vec(picture(), 1..6)) {
        let mut parts = vec![slice_nal(&idr(0))];
        let mut want_nals = vec![1usize];
        // (nal_index of each partition B / C, nal_index of its partition A)
        let mut want_links: Vec<(usize, usize)> = Vec::new();
        let mut frame_num = 0;
        for (k, p) in pics.iter().enumerate() {
            let lsb = (2 * (k as u64 + 1)) % 16;
            let fnum = (frame_num + 1) % 16;
            if p.aud_before {
                parts.push(aud());
            }
            // the picture's units, partitions B / C inserted after their A at a random place:
            // (NAL unit, Some(slice) for a partition A, Some(slice) for a partition B / C)
            let mut units: Vec<(Vec<u8>, Option<usize>, Option<usize>)> = Vec::new();
            let mut seeds = p.placement.iter().cycle();
            for (slice_id, &(mb, partitioned, b, c)) in p.slices.iter().enumerate() {
                let s = Slice { nal_ref_idc: if p.reference { 2 } else { 0 }, ..slice(fnum, lsb, mb) };
                if !partitioned {
                    units.push((slice_nal(&s), None, None));
                    continue;
                }
                let id = slice_id as u64;
                units.push((part_a(&s, id), Some(slice_id), None));
                let a_at = units.len() - 1;
                for (present, nal) in [(b, part_b(&s, id)), (c, part_c(&s, id))] {
                    if present {
                        let span = units.len() - a_at;
                        let at = a_at + 1 + usize::from(*seeds.next().unwrap()) % span;
                        units.insert(at, (nal, None, Some(slice_id)));
                    }
                }
            }
            let base = FIRST + parts.len();
            for (i, (_, _, bc)) in units.iter().enumerate() {
                if let Some(id) = bc {
                    let a = units.iter().position(|u| u.1 == Some(*id)).unwrap();
                    prop_assert!(a < i);
                    want_links.push((base + i, base + a));
                }
            }
            want_nals.push(units.len());
            parts.extend(units.into_iter().map(|u| u.0));
            if p.reference {
                frame_num = fnum;
            }
        }
        let data = stream(&parts);
        let s = parse_avc(&data).unwrap();
        check_links(&s);
        let got: Vec<(usize, usize)> = s.partitions.iter().map(|p| {
            let (i, _) = p.partition_a.expect("every partition has its A");
            (p.nal_index, s.slices[i].nal_index)
        }).collect();
        prop_assert_eq!(got, want_links);
        prop_assert_eq!(s.frame_count(), want_nals.len());
        let frames = extract_annex_b_frames(&data).unwrap();
        prop_assert_eq!(frames.iter().map(nal_count).collect::<Vec<_>>(), want_nals);
        let firsts: Vec<i32> = s.slices.iter().filter(|s| s.first_in_picture).map(|s| s.poc).collect();
        prop_assert_eq!(frames.iter().map(|f| f.poc).collect::<Vec<_>>(), firsts);
    }
}

bitvue_test_alloc::install!();
