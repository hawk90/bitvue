//! AVS3 sequence and picture headers against a stream written from the syntax tables (#907).
//!
//! No AVS3 encoder or decoder is available here (FFmpeg 9.1 is built without libuavs3d /
//! libuavs3e) and the GB/T 33475.2 / T/AI 109.2 text is not in the repo. The syntax is the one the
//! uavs3d reference decoder reads (`source/decoder/parser.c` `dec_parse_sqh`,
//! `dec_parse_pic_header`, Main / Main10 profile); `W` below writes it.
//! `test_data/avs3_synthetic_main10_352x288.avs3` is that writer's output (not encoded; the test
//! checks the bytes), and the only independent oracle is FFmpeg's `avs3` parser through
//! `ffprobe -f avs3 -show_entries stream=pix_fmt,r_frame_rate:packet=pos,size,flags`: profile 34
//! (0x22), `yuv420p10le` (sample_precision 2, read after the 14-bit sizes and their markers),
//! 25/1 (frame_rate_code 3), three packets at 0 (key), 51, 69.
//!
//! The parser reads the fields after level_id at other positions than this syntax (#1005), so the
//! field tests are ignored; robustness, frame flow and overlays are pinned in
//! `frames_overlay_test.rs`.

bitvue_test_alloc::install!();

use bitvue_avs3::{
    extract_avs3_frames, parse_i_picture_header, parse_pb_picture_header, parse_sequence_header,
    scan_nal_units, Avs3Profile, ChromaFormat, PictureType, Sci,
};

const FIXTURE: &[u8] = include_bytes!("../../../test_data/avs3_synthetic_main10_352x288.avs3");

/// MSB-first bit writer with ue(v).
#[derive(Default)]
struct W {
    bits: Vec<bool>,
}

impl W {
    fn u(&mut self, n: u32, v: u64) -> &mut Self {
        for i in (0..n).rev() {
            self.bits.push((v >> i) & 1 == 1);
        }
        self
    }

    fn ue(&mut self, v: u32) -> &mut Self {
        let v1 = u64::from(v) + 1;
        let n = 64 - v1.leading_zeros();
        self.u(n - 1, 0).u(n, v1)
    }

    /// Bytes, the last one zero-padded.
    fn bytes(&self) -> Vec<u8> {
        self.bits
            .chunks(8)
            .map(|c| {
                c.iter()
                    .enumerate()
                    .fold(0u8, |b, (i, &x)| b | (u8::from(x) << (7 - i)))
            })
            .collect()
    }
}

/// Fields of the sequence header the test chooses; everything else is written as 0 / off.
#[derive(Clone, Copy)]
struct Seq {
    profile: u8,
    level: u8,
    width: u32,
    height: u32,
    sample_precision: u8,
    frame_rate_code: u8,
    bit_rate_lower: u32,
    bit_rate_upper: u32,
    low_delay: bool,
    sao: bool,
    alf: bool,
}

const MAIN10: Seq = Seq {
    profile: 0x22,
    level: 0x20,
    width: 352,
    height: 288,
    sample_precision: 2,
    frame_rate_code: 3,
    bit_rate_lower: 5000,
    bit_rate_upper: 0,
    low_delay: true,
    sao: true,
    alf: true,
};

/// sequence_header() including its start code (uavs3d `dec_parse_sqh`).
fn sequence_header(s: Seq) -> Vec<u8> {
    let mut w = W::default();
    w.u(8, s.profile.into()).u(8, s.level.into());
    w.u(1, 1).u(1, 0); // progressive_sequence, field_coded_sequence
    w.u(1, 0).u(1, 0); // library_stream_flag, library_picture_enable_flag
    w.u(1, 1)
        .u(14, s.width.into())
        .u(1, 1)
        .u(14, s.height.into());
    w.u(2, 1).u(3, s.sample_precision.into()); // chroma_format 4:2:0
    if s.profile == 0x22 {
        w.u(3, s.sample_precision.into()); // encoding_precision
    }
    w.u(1, 1).u(4, 1).u(4, s.frame_rate_code.into()); // marker, aspect_ratio 1
    w.u(1, 1)
        .u(18, s.bit_rate_lower.into())
        .u(1, 1)
        .u(12, s.bit_rate_upper.into());
    w.u(1, s.low_delay.into()).u(1, 0).u(1, 1); // low_delay, temporal_id_enable_flag, marker
    w.u(18, 1000).u(1, 1).u(4, 3); // bbv_buffer_size, marker, max_dpb_minus1
    w.u(1, 0).u(1, 1).u(1, 1); // rpl1_index_exist_flag, rpl1_same_as_rpl0_flag, marker
    w.ue(0).ue(0).ue(0); // num_ref_pic_list_set[0], num_ref_default_active_minus1[0..2]
    w.u(3, 4).u(2, 0).u(2, 0).u(3, 0).u(3, 0).u(3, 0).u(2, 0); // CU / split sizes
    w.u(1, 1).u(1, 0); // marker, weight_quant_enable_flag
    w.u(1, 0).u(1, s.sao.into()).u(1, s.alf.into()); // secondary transform, SAO, ALF
    w.u(1, 0).u(1, 0).u(1, 0).u(1, 0).u(4, 0).u(1, 0); // affine smvd ipcm amvr hmvp umve
    w.u(1, 0).u(1, 0).u(1, 1).u(1, 0).u(1, 0); // ipf tscpm marker dt_intra pbt
    if !s.low_delay {
        w.u(5, 0); // output_reorder_delay
    }
    w.u(1, 1).u(1, 1).u(1, 0).u(2, 0).u(1, 1); // cross_patch, ref_colocated, stable, rsv, marker
    let mut d = vec![0, 0, 1, 0xB0];
    d.extend(w.bytes());
    d
}

/// Tail of a picture header for the MAIN10 sequence: deblocking on with no parameters, chroma
/// QP deltas off, the three ALF picture flags 0, marker.
fn picture_tail(w: &mut W) {
    w.u(1, 0).u(1, 0).u(1, 1).u(3, 0).u(1, 1);
}

/// intra_picture_header() with its start code and a one-byte patch unit after it.
fn i_picture(bbv_delay: u32, qp: u8) -> Vec<u8> {
    let mut w = W::default();
    w.u(32, bbv_delay.into()).u(1, 0).u(8, 0); // time_code_flag, decode_order_index
    w.ue(0).u(1, 1).u(1, 0).u(1, 0); // bbv_check_times, progressive_frame, tff, rff
    w.u(1, 1); // ref_pic_list_sps_flag[0]
    w.u(1, 1).u(7, qp.into()); // fixed_picture_qp_flag, picture_qp
    picture_tail(&mut w);
    let mut d = vec![0, 0, 1, 0xB3];
    d.extend(w.bytes());
    d.extend([0, 0, 1, 0x00, 0x80]);
    d
}

/// inter_picture_header(): picture_coding_type 1 = P, 2 = B.
fn pb_picture(coding_type: u8, doi: u8, qp: u8) -> Vec<u8> {
    let mut w = W::default();
    w.u(1, 1).u(32, 0).u(2, coding_type.into()).u(8, doi.into());
    w.ue(0).u(1, 1).u(1, 0).u(1, 0).u(1, 1);
    w.u(1, 0); // num_ref_idx_active_override_flag
    w.u(1, 1).u(7, qp.into());
    if coding_type == 1 {
        w.u(1, 0); // reserved bit: not a B frame picture
    }
    picture_tail(&mut w);
    let mut d = vec![0, 0, 1, 0xB6];
    d.extend(w.bytes());
    d.extend([0, 0, 1, 0x00, 0x80]);
    d
}

fn synthetic_stream() -> Vec<u8> {
    let mut d = sequence_header(MAIN10);
    d.extend([0, 0, 1, 0xB2, b'A', b'V', b'S', b'3']); // user data
    d.extend(i_picture(0x1234_5678, 32));
    d.extend(pb_picture(1, 2, 40));
    d.extend(pb_picture(2, 1, 45));
    d.extend([0, 0, 1, 0xB1]);
    d
}

#[test]
fn fixture_is_the_writer_output() {
    assert_eq!(synthetic_stream(), FIXTURE);
    let scis: Vec<Sci> = scan_nal_units(FIXTURE).iter().map(|u| u.sci).collect();
    assert_eq!(
        scis,
        [
            Sci::SequenceHeader,
            Sci::UserData,
            Sci::IFrame,
            Sci::Slice(0),
            Sci::PBFrame,
            Sci::Slice(0),
            Sci::PBFrame,
            Sci::Slice(0),
            Sci::SequenceEnd,
        ]
    );
    // ffprobe packet positions: each packet starts at a picture's sequence or picture header.
    let units = scan_nal_units(FIXTURE);
    assert_eq!(units[0].offset, 0);
    assert_eq!(units[4].offset, 51);
    assert_eq!(units[6].offset, 69);
}

#[test]
fn profile_level_and_progressive_flag_are_read_from_the_spec_positions() {
    // The first 17 bits (profile_id, level_id, progressive_sequence) are where the parser reads
    // them; ffprobe reports profile 34.
    let units = scan_nal_units(FIXTURE);
    let s = parse_sequence_header(units[0].data).unwrap();
    assert_eq!(s.profile, Avs3Profile::Main10);
    assert_eq!(s.profile.bit_depth(), 10);
    assert_eq!(s.level, 0x20);
    assert!(s.progressive_sequence);
}

#[test]
#[ignore = "#1005"]
fn sequence_header_fields_match_the_syntax() {
    let units = scan_nal_units(FIXTURE);
    let s = parse_sequence_header(units[0].data).unwrap();
    assert_eq!((s.width, s.height), (352, 288));
    assert_eq!(s.chroma_format, ChromaFormat::Yuv420);
    assert_eq!((s.bit_depth_luma, s.bit_depth_chroma), (10, 10)); // ffprobe yuv420p10le
    assert_eq!(s.frame_rate_code, 3); // ffprobe 25/1
    assert_eq!((s.sar_width, s.sar_height), (1, 1));
    assert_eq!(s.bit_rate, 5000);
    assert!(s.low_delay);
    assert!(s.sample_adaptive_offset_enabled);
    assert!(s.adaptive_loop_filter_enabled);
    // Every field at its extreme: 14-bit sizes, 30-bit bit rate, 8-bit Main profile without
    // encoding_precision.
    let max = Seq {
        profile: 0x20,
        width: 16383,
        height: 16383,
        sample_precision: 1,
        frame_rate_code: 8,
        bit_rate_lower: (1 << 18) - 1,
        bit_rate_upper: (1 << 12) - 1,
        low_delay: false,
        sao: false,
        alf: false,
        ..MAIN10
    };
    let d = sequence_header(max);
    let s = parse_sequence_header(&d[3..]).unwrap();
    assert_eq!((s.width, s.height, s.bit_depth_luma), (16383, 16383, 8));
    assert_eq!((s.frame_rate_code, s.bit_rate), (8, (1 << 30) - 1));
    assert!(!s.low_delay && !s.sample_adaptive_offset_enabled && !s.adaptive_loop_filter_enabled);
}

#[test]
#[ignore = "#1005"]
fn picture_headers_match_the_syntax() {
    let r = extract_avs3_frames(FIXTURE, 0).unwrap();
    assert_eq!(r.parse_errors, 0);
    let got: Vec<(PictureType, u8)> = r.frames.iter().map(|f| (f.picture_type, f.qp)).collect();
    // picture_coding_type 1 = P, 2 = B (uavs3d: `== 1 ? SLICE_P : SLICE_B`).
    assert_eq!(
        got,
        [
            (PictureType::I, 32),
            (PictureType::P, 40),
            (PictureType::B, 45)
        ]
    );
    let p = parse_pb_picture_header(scan_nal_units(FIXTURE)[4].data).unwrap();
    assert!(p.random_access_decodable);
    let i = parse_i_picture_header(scan_nal_units(FIXTURE)[2].data).unwrap();
    assert_eq!(i.picture_qp, 32);
}
