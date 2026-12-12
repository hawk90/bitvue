//! Headers of real MPEG-2 streams against FFmpeg 9.1 `trace_headers`, element by element (#906).
//!
//! `tests/fixtures/<clip>.trace` is `scripts/mpeg2_trace_fixture.py test_data/<clip>.m2v` output.
//! Every sequence header, sequence extension, GOP header, picture header, picture coding
//! extension and slice header that `parse_mpeg2` reports is turned back into FFmpeg's
//! (element, value) lines and compared with the trace in stream order. The clips (FFmpeg
//! `mpeg2video`, commands in `test_data/README.md`) cover I/P/B with two GOPs, 4:2:2 interlaced
//! with loaded quantiser matrices, non-linear q_scale_type, alternate scan, intra_dc_precision 2
//! and a drop-frame time code, a width past 4095 (horizontal_size_extension) and a height past
//! 2800 (slice_vertical_position_extension).

bitvue_test_alloc::install!();

mod common;

use bitvue_mpeg2_codec::{
    parse_mpeg2, parse_mpeg2_quick, GopHeader, Mpeg2Stream, PictureCodingExtension, PictureHeader,
    PictureType, SequenceExtension, SequenceHeader, SliceHeader,
};
use common::{read_trace, Block};

struct Clip {
    name: &'static str,
    data: &'static [u8],
    trace: &'static str,
}

macro_rules! clip {
    ($name:literal) => {
        Clip {
            name: $name,
            data: include_bytes!(concat!("../../../test_data/", $name, ".m2v")),
            trace: include_str!(concat!("fixtures/", $name, ".trace")),
        }
    };
}

const IBP: Clip = clip!("mpeg2_ffmpeg_64x32_ibp");
const INTERLACED_422: Clip = clip!("mpeg2_ffmpeg_64x48_422_interlaced");
const WIDE: Clip = clip!("mpeg2_ffmpeg_4112x16");
const TALL: Clip = clip!("mpeg2_ffmpeg_16x2832");
const MPEG1: &[u8] = include_bytes!("../../../test_data/mpeg1_ffmpeg_48x32.m1v");

type Lines = Vec<(String, i64)>;

fn l(name: &str, v: impl Into<i64>) -> (String, i64) {
    (name.to_string(), v.into())
}

fn seq_lines(s: &SequenceHeader) -> Lines {
    let mut v = vec![
        l("horizontal_size_value", s.horizontal_size_value),
        l("vertical_size_value", s.vertical_size_value),
        l("aspect_ratio_information", s.aspect_ratio_information),
        l("frame_rate_code", s.frame_rate_code),
        l("bit_rate_value", s.bit_rate_value),
        l("vbv_buffer_size_value", s.vbv_buffer_size_value),
        l("constrained_parameters_flag", s.constrained_parameters_flag),
        l("load_intra_quantiser_matrix", s.load_intra_quantiser_matrix),
    ];
    for (i, &m) in s.intra_quantiser_matrix.iter().flatten().enumerate() {
        v.push(l(&format!("intra_quantiser_matrix[{i}]"), m));
    }
    v.push(l(
        "load_non_intra_quantiser_matrix",
        s.load_non_intra_quantiser_matrix,
    ));
    for (i, &m) in s.non_intra_quantiser_matrix.iter().flatten().enumerate() {
        v.push(l(&format!("non_intra_quantiser_matrix[{i}]"), m));
    }
    v
}

fn seq_ext_lines(e: &SequenceExtension) -> Lines {
    vec![
        l(
            "profile_and_level_indication",
            e.profile_and_level_indication,
        ),
        l("progressive_sequence", e.progressive_sequence),
        l("chroma_format", e.chroma_format as u8),
        l("horizontal_size_extension", e.horizontal_size_extension),
        l("vertical_size_extension", e.vertical_size_extension),
        l("bit_rate_extension", e.bit_rate_extension),
        l("vbv_buffer_size_extension", e.vbv_buffer_size_extension),
        l("low_delay", e.low_delay),
        l("frame_rate_extension_n", e.frame_rate_extension_n),
        l("frame_rate_extension_d", e.frame_rate_extension_d),
    ]
}

fn gop_lines(g: &GopHeader) -> Lines {
    // FFmpeg reads time_code as one 25-bit field.
    let tc = (g.drop_frame_flag as i64) << 24
        | (g.time_code_hours as i64) << 19
        | (g.time_code_minutes as i64) << 13
        | (g.marker_bit as i64) << 12
        | (g.time_code_seconds as i64) << 6
        | g.time_code_pictures as i64;
    vec![
        l("time_code", tc),
        l("closed_gop", g.closed_gop),
        l("broken_link", g.broken_link),
    ]
}

fn pic_lines(p: &PictureHeader) -> Lines {
    let mut v = vec![
        l("temporal_reference", p.temporal_reference),
        l("picture_coding_type", p.picture_coding_type as u8),
        l("vbv_delay", p.vbv_delay),
    ];
    if let (Some(fp), Some(fc)) = (p.full_pel_forward_vector, p.forward_f_code) {
        v.push(l("full_pel_forward_vector", fp));
        v.push(l("forward_f_code", fc));
    }
    if let (Some(fp), Some(fc)) = (p.full_pel_backward_vector, p.backward_f_code) {
        v.push(l("full_pel_backward_vector", fp));
        v.push(l("backward_f_code", fc));
    }
    assert_eq!(p.extra_information_count, 0, "FFmpeg writes no extra info");
    v.push(l("extra_bit_picture", 0));
    v
}

fn pce_lines(e: &PictureCodingExtension) -> Lines {
    let mut v = vec![
        l("f_code[0][0]", e.f_code_00),
        l("f_code[0][1]", e.f_code_01),
        l("f_code[1][0]", e.f_code_10),
        l("f_code[1][1]", e.f_code_11),
        l("intra_dc_precision", e.intra_dc_precision),
        l("picture_structure", e.picture_structure as u8),
        l("top_field_first", e.top_field_first),
        l("frame_pred_frame_dct", e.frame_pred_frame_dct),
        l("concealment_motion_vectors", e.concealment_motion_vectors),
        l("q_scale_type", e.q_scale_type),
        l("intra_vlc_format", e.intra_vlc_format),
        l("alternate_scan", e.alternate_scan),
        l("repeat_first_field", e.repeat_first_field),
        l("chroma_420_type", e.chroma_420_type),
        l("progressive_frame", e.progressive_frame),
        l("composite_display_flag", e.composite_display_flag),
    ];
    if e.composite_display_flag {
        v.push(l("v_axis", e.v_axis.unwrap()));
        v.push(l("field_sequence", e.field_sequence.unwrap()));
        v.push(l("sub_carrier", e.sub_carrier.unwrap()));
        v.push(l("burst_amplitude", e.burst_amplitude.unwrap()));
        v.push(l("sub_carrier_phase", e.sub_carrier_phase.unwrap()));
    }
    v
}

fn slice_lines(svp: u8, s: &SliceHeader) -> Lines {
    let mut v = vec![l("slice_vertical_position", svp)];
    if let Some(ext) = s.slice_vertical_position_extension {
        v.push(l("slice_vertical_position_extension", ext));
    }
    if let Some(pb) = s.priority_breakpoint {
        v.push(l("priority_breakpoint", pb));
    }
    v.push(l("quantiser_scale_code", s.quantiser_scale_code));
    if s.intra_slice_flag {
        v.push(l("intra_slice_flag", 1));
        v.push(l("intra_slice", s.intra_slice));
        v.push(l("reserved_bits", s.reserved_bits));
    }
    assert_eq!(s.extra_information_count, 0, "FFmpeg writes no extra info");
    v.push(l("extra_bit_slice", 0));
    v
}

/// The parsed stream as (kind, lines) in the per-kind order of the trace.
fn parsed_blocks(s: &Mpeg2Stream, kind: &str) -> Vec<Lines> {
    match kind {
        "SEQ" => s
            .sequence_headers
            .iter()
            .map(|q| seq_lines(&q.header))
            .collect(),
        "SEQEXT" => s
            .sequence_headers
            .iter()
            .filter_map(|q| q.extension.as_ref().map(seq_ext_lines))
            .collect(),
        "GOP" => s.gop_headers.iter().map(|g| gop_lines(&g.header)).collect(),
        "PIC" => s.pictures.iter().map(|p| pic_lines(&p.header)).collect(),
        "PCE" => s
            .pictures
            .iter()
            .filter_map(|p| p.coding_extension.as_ref().map(pce_lines))
            .collect(),
        "SLICE" => s
            .pictures
            .iter()
            .flat_map(|p| p.slices.iter())
            .map(|sl| slice_lines(sl.slice_vertical_position, &sl.header))
            .collect(),
        other => panic!("no parser for {other}"),
    }
}

/// Compare every `kinds` block of the trace with the parse of the clip; returns blocks checked.
fn check(clip: &Clip, kinds: &[&str]) -> usize {
    let stream = parse_mpeg2(clip.data).unwrap();
    let blocks = read_trace(clip.trace);
    let mut checked = 0;
    for kind in kinds {
        let want: Vec<&Block> = blocks.iter().filter(|b| b.kind == *kind).collect();
        let got = parsed_blocks(&stream, kind);
        assert_eq!(got.len(), want.len(), "{} {kind} count", clip.name);
        for (i, (g, w)) in got.iter().zip(&want).enumerate() {
            assert_eq!(g, &w.lines, "{} {kind} #{i}", clip.name);
            checked += 1;
        }
    }
    checked
}

const ALL: [&str; 6] = ["SEQ", "SEQEXT", "GOP", "PIC", "PCE", "SLICE"];

#[test]
fn ibp_two_gops_match_ffmpeg_trace() {
    // 2 SEQ + 2 SEQEXT + 2 GOP + 8 PIC + 8 PCE + 16 SLICE.
    assert_eq!(check(&IBP, &ALL), 38);
    let s = parse_mpeg2(IBP.data).unwrap();
    let types: String = s.pictures.iter().map(|p| p.picture_type.name()).collect();
    assert_eq!(types, "IPBBIBBP"); // decode order, -g 6 -bf 2 over 8 frames
    assert_eq!(s.frame_type_counts(), (2, 2, 4));
    assert_eq!(s.dimensions(), Some((64, 32)));
    assert_eq!(s.frame_rate(), Some(25.0));
    assert_eq!(s.aspect_ratio(), Some("1:1 (Square)"));
    assert_eq!(s.profile_level(), Some((4, 8)));
    assert!(s.is_mpeg2());
    // bit_rate_value 0x3FFFF, extension 0: (2^18 - 1) * 400.
    assert_eq!(s.bit_rate(), Some(262_143 * 400));
    let ext = s.sequence_headers[0].extension.as_ref().unwrap();
    assert_eq!((ext.profile_name(), ext.level_name()), ("Main", "Main"));
}

#[test]
fn interlaced_422_with_matrices_matches_ffmpeg_trace() {
    // The sequence display extension (extension id 2) is not parsed and must not disturb the
    // sequence extension pairing.
    assert_eq!(check(&INTERLACED_422, &ALL), 1 + 1 + 1 + 5 + 5 + 20);
    let s = parse_mpeg2(INTERLACED_422.data).unwrap();
    let g = &s.gop_headers[0].header;
    assert_eq!(g.time_code_string(), "01:02:03:04 (drop)");
    assert_eq!(g.total_frames_30fps(), (3600 + 2 * 60 + 3) * 30 + 4);
    let pce = s.pictures[0].coding_extension.as_ref().unwrap();
    assert_eq!(pce.intra_dc_precision_bits(), 10);
    assert_eq!(
        pce.picture_structure,
        bitvue_mpeg2_codec::picture::PictureStructure::Frame
    );
    // q_scale_type 1: quantiser_scale_code 2 is the non-linear 2, not 4.
    let q = &s.pictures[0].slices[0].header;
    assert_eq!((q.quantiser_scale(true), q.quantiser_scale(false)), (2, 4));
    assert_eq!(s.frame_rate(), Some(29.97));
    assert_eq!(s.aspect_ratio(), Some("4:3"));
}

#[test]
fn width_past_4095_uses_horizontal_size_extension() {
    assert_eq!(check(&WIDE, &ALL), 6);
    let s = parse_mpeg2(WIDE.data).unwrap();
    assert_eq!(s.dimensions(), Some((4112, 16))); // ffprobe width/height
    let q = parse_mpeg2_quick(WIDE.data).unwrap();
    assert_eq!(
        (q.width, q.height, q.is_mpeg2),
        (Some(4112), Some(16), true)
    );
    assert_eq!((q.total_frames, q.i_frame_count, q.gop_count), (1, 1, 1));
}

#[test]
fn tall_picture_headers_match_ffmpeg_trace() {
    // Everything but the slices (next test): height 2832 > 2800 puts a
    // slice_vertical_position_extension in front of quantiser_scale_code.
    assert_eq!(check(&TALL, &["SEQ", "SEQEXT", "GOP", "PIC", "PCE"]), 5);
    let s = parse_mpeg2(TALL.data).unwrap();
    assert_eq!(s.dimensions(), Some((16, 2832)));
    // One slice per macroblock row: 2832 / 16 = 177.
    assert_eq!(s.pictures[0].slices.len(), 177);
}

#[test]
fn tall_slices_read_slice_vertical_position_extension() {
    // §6.2.4: vertical_size > 2800 → slice_vertical_position_extension u(3) before
    // quantiser_scale_code.
    assert_eq!(check(&TALL, &["SLICE"]), 177);
    // §6.3.16 mb_row = (slice_vertical_position_extension << 7) + slice_vertical_position - 1:
    // one slice per macroblock row, rows 0..177 in order (128..177 with extension 1).
    let s = parse_mpeg2(TALL.data).unwrap();
    let rows: Vec<u32> = s.pictures[0].slices.iter().map(|sl| sl.mb_row()).collect();
    assert_eq!(rows, (0..177).collect::<Vec<u32>>());
    let ext1 = s.pictures[0]
        .slices
        .iter()
        .filter(|sl| sl.header.slice_vertical_position_extension == Some(1));
    assert_eq!(ext1.count(), 177 - 128);
}

#[test]
fn bit_rate_combines_the_extension_before_scaling() {
    // §6.3.3: bit_rate = (bit_rate_extension << 18 | bit_rate_value) * 400. The interlaced clip was
    // encoded with -maxrate 120M: extension 1, value 37856, (262144 + 37856) * 400 = 120 Mbit/s.
    let s = parse_mpeg2(INTERLACED_422.data).unwrap();
    assert_eq!(s.bit_rate(), Some(120_000_000));
    let q = parse_mpeg2_quick(INTERLACED_422.data).unwrap();
    assert_eq!(q.bit_rate, Some(120_000_000));
}

#[test]
fn escape_bit_profiles_are_named() {
    // profile_and_level_indication 0x85 (escape bit 1): the 4:2:2 profile at Main level, which
    // ffprobe reports as profile "4:2:2", level 5. The escape bit is not part of the profile.
    let s = parse_mpeg2(INTERLACED_422.data).unwrap();
    let ext = s.sequence_headers[0].extension.as_ref().unwrap();
    assert_eq!(ext.profile_and_level_indication, 0x85);
    assert_ne!(ext.profile_name(), "Unknown");
    assert_eq!(s.profile_level(), Some((0, 5)));
    assert_eq!((ext.profile_name(), ext.level_name()), ("4:2:2", "Main"));
}

#[test]
fn mpeg1_stream_has_no_extensions() {
    // FFmpeg's trace_headers does not read MPEG-1; ffprobe: 48x32, pictures I P B P in decode
    // order (packet positions 0, 1031, 1222, 1245), bit_rate 104857200 (0x3FFFF * 400).
    let s = parse_mpeg2(MPEG1).unwrap();
    assert!(!s.is_mpeg2());
    assert_eq!(s.dimensions(), Some((48, 32)));
    assert_eq!(s.profile_level(), None);
    assert_eq!(s.bit_rate(), Some(104_857_200));
    assert_eq!(s.frame_rate(), Some(24.0));
    let pics: Vec<(usize, &str)> = s
        .pictures
        .iter()
        .map(|p| (p.offset, p.picture_type.name()))
        .collect();
    // The first packet also holds the sequence and GOP headers: its picture starts at 0x14.
    assert_eq!(pics, [(0x14, "I"), (1031, "P"), (1222, "B"), (1245, "P")]);
    assert!(s.pictures.iter().all(|p| p.coding_extension.is_none()));
    // MPEG-1 B pictures carry full_pel_backward_vector and backward_f_code too.
    let b = &s.pictures[2].header;
    assert_eq!(b.picture_coding_type, PictureType::B);
    assert!(b.backward_f_code.is_some() && b.forward_f_code.is_some());
    let q = parse_mpeg2_quick(MPEG1).unwrap();
    assert!(!q.is_mpeg2);
    assert_eq!(
        (
            q.width,
            q.height,
            q.i_frame_count,
            q.p_frame_count,
            q.b_frame_count
        ),
        (Some(48), Some(32), 1, 2, 1)
    );
}

#[test]
fn quick_parse_agrees_with_full_parse_on_every_clip() {
    for clip in [&IBP, &INTERLACED_422, &WIDE, &TALL] {
        let s = parse_mpeg2(clip.data).unwrap();
        let q = parse_mpeg2_quick(clip.data).unwrap();
        let (w, h) = s.dimensions().unwrap();
        assert_eq!((q.width, q.height), (Some(w), Some(h)), "{}", clip.name);
        let (i, p, b) = s.frame_type_counts();
        assert_eq!(
            (
                q.i_frame_count,
                q.p_frame_count,
                q.b_frame_count,
                q.total_frames
            ),
            (i, p, b, s.pictures.len()),
            "{}",
            clip.name
        );
        assert_eq!(q.gop_count, s.gop_headers.len(), "{}", clip.name);
        assert_eq!(q.frame_rate, s.frame_rate(), "{}", clip.name);
        assert!(q.is_mpeg2, "{}", clip.name);
        // Both bit rates are (bit_rate_extension << 18 | bit_rate_value) * 400, with or without
        // an extension (#1000: the interlaced clip has extension 1).
        let seq = &s.sequence_headers[0];
        let ext = seq.extension.as_ref().unwrap().bit_rate_extension as u64;
        let want = Some((ext << 18 | seq.header.bit_rate_value as u64) * 400);
        assert_eq!((q.bit_rate, s.bit_rate()), (want, want), "{}", clip.name);
    }
}
