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
//! Beyond the fixture (#1005): every sequence and picture header field is written from that
//! syntax by `write_sequence` / `write_picture` for random field values (every branch: RPL sets,
//! weight quantisation, ALF, DT, patches, field coding, temporal ids, overrides) and must read
//! back unchanged, and a few head fields of written variants are checked against ffprobe
//! (`FFPROBE_VARIANTS`). Robustness, frame flow and overlays are in `frames_overlay_test.rs`.

bitvue_test_alloc::install!();

use bitvue_avs3::{
    extract_avs3_frames, frame_rate_from_code, parse_i_picture_header, parse_pb_picture_header,
    parse_sequence_header, scan_nal_units, AlfPictureParams, Avs3Profile, ChromaFormat,
    PictureCoding, PictureHeader, PictureType, RefPicList, Sci, SequenceHeader, SequenceTools,
};
use proptest::prelude::*;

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

    fn se(&mut self, v: i64) -> &mut Self {
        let k = if v > 0 { 2 * v - 1 } else { -2 * v };
        self.ue(u32::try_from(k).unwrap())
    }

    fn flag(&mut self, b: bool) -> &mut Self {
        self.u(1, b.into())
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
fn sequence_header_fields_match_the_syntax() {
    let units = scan_nal_units(FIXTURE);
    let s = parse_sequence_header(units[0].data).unwrap();
    assert_eq!((s.width, s.height), (352, 288));
    assert_eq!(s.chroma_format, ChromaFormat::Yuv420);
    assert_eq!((s.bit_depth_luma, s.bit_depth_chroma), (10, 10)); // ffprobe yuv420p10le
    assert_eq!((s.sample_precision, s.encoding_precision), (2, 2));
    assert_eq!(s.frame_rate_code, 3); // ffprobe 25/1
    assert_eq!(frame_rate_from_code(s.frame_rate_code), Some(25.0));
    assert_eq!((s.aspect_ratio, s.sar_width, s.sar_height), (1, 1, 1));
    assert_eq!(
        (s.bit_rate_lower, s.bit_rate_upper, s.bit_rate),
        (5000, 0, 5000)
    );
    assert!(s.low_delay);
    assert!(!s.temporal_id_enable_flag);
    assert_eq!(
        (s.bbv_buffer_size, s.max_dpb_minus1, s.max_dpb_size()),
        (1000, 3, 4)
    );
    assert!(!s.field_coded_sequence && !s.library_stream_flag && !s.library_picture_enable_flag);
    assert_eq!(s.sample_adaptive_offset_enabled(), Some(true));
    assert_eq!(s.adaptive_loop_filter_enabled(), Some(true));
    let t = s.tools.as_ref().unwrap();
    assert_eq!(s.ctu_size(), Some(64)); // log2_max_cu_width_height field 4 + 2
    assert!(!t.secondary_transform_enable_flag && !t.weight_quant_enable_flag);
    assert!(t.rpls[0].is_empty() && t.rpls[1].is_empty() && t.rpl1_same_as_rpl0_flag);
    assert!(t.cross_patch_loop_filter_enable_flag && t.patch_ref_colocated_flag);
    assert_eq!(t.output_reorder_delay, 0);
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
    assert_eq!(s.encoding_precision, 1, "not coded for Main");
    assert_eq!((s.frame_rate_code, s.bit_rate), (8, (1 << 30) - 1));
    assert!(!s.low_delay);
    assert_eq!(s.sample_adaptive_offset_enabled(), Some(false));
    assert_eq!(s.adaptive_loop_filter_enabled(), Some(false));
}

#[test]
fn picture_headers_match_the_syntax() {
    let r = extract_avs3_frames(FIXTURE, 0).unwrap();
    assert_eq!(r.parse_errors, 0);
    let got: Vec<(PictureType, Option<u8>)> =
        r.frames.iter().map(|f| (f.picture_type, f.qp)).collect();
    // picture_coding_type 1 = P, 2 = B (uavs3d: `== 1 ? SLICE_P : SLICE_B`).
    assert_eq!(
        got,
        [
            (PictureType::I, Some(32)),
            (PictureType::P, Some(40)),
            (PictureType::B, Some(45))
        ]
    );
    let units = scan_nal_units(FIXTURE);
    let seq = parse_sequence_header(units[0].data).unwrap();
    let p = parse_pb_picture_header(units[4].data, &seq).unwrap();
    assert!(p.random_access_decodable);
    assert_eq!((p.bbv_delay, p.decode_order_index), (0, 2));
    assert_eq!(
        (p.bbv_check_times, p.output_delay, p.temporal_id),
        (Some(0), None, None)
    );
    let c = p.coding.as_ref().unwrap();
    assert_eq!(c.num_ref_idx_active_override_flag, Some(false));
    assert!(!c.loop_filter_disable_flag && c.chroma_quant_param_disable_flag);
    assert_eq!(c.alf.as_ref().unwrap().enable, [false; 3]);
    let i = parse_i_picture_header(units[2].data, &seq).unwrap();
    assert_eq!(i.picture_qp(), Some(32));
    assert_eq!(
        (i.bbv_delay, i.time_code, i.decode_order_index),
        (0x1234_5678, None, 0)
    );
    assert!(i.progressive_frame && i.picture_structure && !i.random_access_decodable);
    assert!(i.coding.as_ref().unwrap().fixed_picture_qp_flag);
    let b = parse_pb_picture_header(units[6].data, &seq).unwrap();
    assert_eq!(
        (b.picture_type, b.decode_order_index, b.picture_qp()),
        (PictureType::B, 1, Some(45))
    );
    // FFmpeg's parser marks only the sequence-header packet as a key frame.
    assert_eq!(r.frames.iter().filter(|f| f.is_key_frame()).count(), 1);
    // Main10 has no ESAO / CCSAO: known off.
    assert!(r
        .frames
        .iter()
        .all(|f| f.esao_enable == Some(false) && f.ccsao_enable == Some(false)));
}

// ── every field: writer → parser round trips ─────────────────────────────────

fn write_rpl(w: &mut W, l: &RefPicList) {
    w.ue(l.delta_doi.len() as u32);
    let mut prev = 0;
    for (i, &c) in l.delta_doi.iter().enumerate() {
        let d = if i == 0 { c } else { c - prev };
        w.ue(d.unsigned_abs() as u32);
        if i == 0 || d != 0 {
            w.flag(d < 0);
        }
        prev = c;
    }
}

/// sequence_header() of a Main / Main10 header, from the SCI on (dec_parse_sqh), and the bit
/// position of secondary_transform_enable_flag.
fn write_sequence(s: &SequenceHeader) -> (Vec<u8>, usize) {
    let t = s.tools.as_ref().unwrap();
    let mut w = W::default();
    w.u(
        8,
        (match s.profile {
            Avs3Profile::Main8 => 0x20,
            Avs3Profile::Main10 => 0x22,
            p => panic!("{p:?}"),
        }) as u64,
    );
    w.u(8, s.level.into())
        .flag(s.progressive_sequence)
        .flag(s.field_coded_sequence);
    w.flag(s.library_stream_flag)
        .flag(s.library_picture_enable_flag);
    w.u(1, 1)
        .u(14, s.width.into())
        .u(1, 1)
        .u(14, s.height.into());
    w.u(2, s.chroma_format as u64)
        .u(3, s.sample_precision.into());
    if s.profile == Avs3Profile::Main10 {
        w.u(3, s.encoding_precision.into());
    }
    w.u(1, 1)
        .u(4, s.aspect_ratio.into())
        .u(4, s.frame_rate_code.into());
    w.u(1, 1)
        .u(18, s.bit_rate_lower.into())
        .u(1, 1)
        .u(12, s.bit_rate_upper.into());
    w.flag(s.low_delay).flag(s.temporal_id_enable_flag).u(1, 1);
    w.u(18, s.bbv_buffer_size.into())
        .u(1, 1)
        .u(4, s.max_dpb_minus1.into());
    w.flag(t.rpl1_index_exist_flag)
        .flag(t.rpl1_same_as_rpl0_flag)
        .u(1, 1);
    w.ue(t.rpls[0].len() as u32);
    t.rpls[0].iter().for_each(|l| write_rpl(&mut w, l));
    if !t.rpl1_same_as_rpl0_flag {
        w.ue(t.rpls[1].len() as u32);
        t.rpls[1].iter().for_each(|l| write_rpl(&mut w, l));
    }
    w.ue(t.num_ref_default_active_minus1[0])
        .ue(t.num_ref_default_active_minus1[1]);
    w.u(3, (t.log2_max_cu_size - 2).into())
        .u(2, (t.log2_min_cu_size - 2).into());
    w.u(2, (t.log2_max_part_ratio - 2).into())
        .u(3, (t.max_split_times - 6).into());
    w.u(3, (t.log2_min_qt_size - 2).into())
        .u(3, (t.log2_max_bt_size - 2).into());
    w.u(2, (t.log2_max_eqt_size - 3).into());
    w.u(1, 1).flag(t.weight_quant_enable_flag);
    if t.weight_quant_enable_flag {
        w.flag(t.load_seq_weight_quant_data_flag);
        for &v in t.seq_wq_matrix.iter().flatten() {
            w.ue(v);
        }
    }
    let filter_bit = w.bits.len();
    w.flag(t.secondary_transform_enable_flag)
        .flag(t.sample_adaptive_offset_enabled);
    w.flag(t.adaptive_loop_filter_enabled)
        .flag(t.affine_enable_flag)
        .flag(t.smvd_enable_flag);
    w.flag(t.ipcm_enable_flag)
        .flag(t.amvr_enable_flag)
        .u(4, t.num_of_hmvp_cand.into());
    w.flag(t.umve_enable_flag);
    if t.amvr_enable_flag && t.num_of_hmvp_cand != 0 {
        w.flag(t.emvr_enable_flag);
    }
    w.flag(t.ipf_enable_flag)
        .flag(t.tscpm_enable_flag)
        .u(1, 1)
        .flag(t.dt_intra_enable_flag);
    if let Some(dt) = t.log2_max_dt_size {
        w.u(2, (dt - 4).into());
    }
    w.flag(t.position_based_transform_enable_flag);
    if !s.low_delay {
        w.u(5, t.output_reorder_delay.into());
    }
    w.flag(t.cross_patch_loop_filter_enable_flag)
        .flag(t.patch_ref_colocated_flag);
    w.flag(t.stable_patch_flag);
    if t.stable_patch_flag {
        w.flag(t.uniform_patch_flag);
        if let Some((pw, ph)) = t.patch_size_minus1 {
            w.u(1, 1).ue(pw).ue(ph);
        }
    }
    w.u(2, 0).u(1, 1);
    let mut d = vec![0xB0];
    d.extend(w.bytes());
    (d, filter_bit)
}

/// Picture header from the SCI on (dec_parse_pic_header), for the sequence `s`, and the bit
/// position of fixed_picture_qp_flag. Weight quantisation data and ALF region distances the
/// parser does not keep come from `rng`.
fn write_picture(h: &PictureHeader, s: &SequenceHeader, rng: &mut Rng) -> (Vec<u8>, usize) {
    let t = s.tools.as_ref().unwrap();
    let c = h.coding.as_ref().unwrap();
    let inter = h.picture_type != PictureType::I;
    let mut w = W::default();
    if inter {
        w.flag(h.random_access_decodable).u(32, h.bbv_delay.into());
        w.u(
            2,
            if h.picture_type == PictureType::P {
                1
            } else {
                2
            },
        );
    } else {
        w.u(32, h.bbv_delay.into()).flag(h.time_code.is_some());
        if let Some(tc) = h.time_code {
            w.u(24, tc.into());
        }
    }
    w.u(8, h.decode_order_index.into());
    if let Some(tid) = h.temporal_id {
        w.u(3, tid.into());
    }
    w.ue(h.output_delay.or(h.bbv_check_times).unwrap());
    w.flag(h.progressive_frame);
    if !h.progressive_frame {
        w.flag(h.picture_structure);
    }
    w.flag(h.top_field_first).flag(h.repeat_first_field);
    if let Some(f) = h.top_field_picture_flag {
        w.flag(f).u(1, 0);
    }
    w.flag(c.ref_pic_list_sps_flag[0]);
    if c.ref_pic_list_sps_flag[0] {
        if t.rpls[0].len() > 1 {
            w.ue(c.rpl_idx[0].unwrap());
        }
    } else {
        write_rpl(&mut w, c.rpl[0].as_ref().unwrap());
    }
    if t.rpl1_index_exist_flag {
        w.flag(c.ref_pic_list_sps_flag[1]);
    }
    if c.ref_pic_list_sps_flag[1] {
        if t.rpl1_index_exist_flag && t.rpls[1].len() > 1 {
            w.ue(c.rpl_idx[1].unwrap());
        }
    } else {
        write_rpl(&mut w, c.rpl[1].as_ref().unwrap());
    }
    if let Some(o) = c.num_ref_idx_active_override_flag {
        w.flag(o);
        for v in c.num_ref_idx_active_minus1.iter().flatten() {
            w.ue(*v);
        }
    }
    let qp_bit = w.bits.len();
    w.flag(c.fixed_picture_qp_flag).u(7, c.picture_qp.into());
    if inter && !(h.picture_type == PictureType::B && h.picture_structure) {
        w.u(1, 0);
    }
    w.flag(c.loop_filter_disable_flag);
    if let Some(p) = c.loop_filter_parameter_flag {
        w.flag(p);
    }
    if let Some((a, b)) = c.deblock_offsets {
        w.se(a).se(b);
    }
    w.flag(c.chroma_quant_param_disable_flag);
    if let Some((cb, cr)) = c.chroma_quant_param_delta {
        w.se(cb).se(cr);
    }
    if let Some(e) = c.pic_weight_quant_enable_flag {
        w.flag(e);
        if let Some(idx) = c.pic_weight_quant_data_index {
            w.u(2, idx.into());
            if idx == 1 {
                let param = rng.below(3);
                w.u(1, 0).u(2, param).u(2, rng.below(4));
                if param != 0 {
                    (0..6).for_each(|_| {
                        w.se(rng.below(41) as i64 - 20);
                    });
                }
            } else if idx >= 2 {
                (0..80).for_each(|_| {
                    w.ue(1 + rng.below(255) as u32);
                });
            }
        }
    }
    if let Some(a) = &c.alf {
        a.enable.iter().for_each(|&e| {
            w.flag(e);
        });
        if a.enable[0] {
            let groups = a.luma_filters.len();
            w.ue(groups as u32 - 1);
            for (g, f) in a.luma_filters.iter().enumerate() {
                if g > 0 && groups != 16 {
                    w.ue(1 + rng.below(3) as u32);
                }
                f.iter().for_each(|&v| {
                    w.se(v);
                });
            }
        }
        for f in a.chroma_filters.iter().flatten() {
            f.iter().for_each(|&v| {
                w.se(v);
            });
        }
    }
    if let Some(a) = c.affine_subblock_size_idx {
        w.flag(a);
    }
    w.u(1, 1);
    let mut d = vec![if inter { 0xB6 } else { 0xB3 }];
    d.extend(w.bytes());
    (d, qp_bit)
}

/// xorshift64* for dependent random fields.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
    fn bit(&mut self) -> bool {
        self.next() & 1 == 1
    }
    fn bits(&mut self, n: u32) -> u64 {
        self.next() >> (64 - n)
    }
}

fn rand_rpl(rng: &mut Rng, max: u64) -> RefPicList {
    let n = rng.below(max + 1);
    let mut c = 0i64;
    let delta_doi = (0..n)
        .map(|i| {
            let d = rng.below(9) as i64 - 4;
            c = if i == 0 {
                d.max(1) * if rng.bit() { -1 } else { 1 }
            } else {
                c + d
            };
            c
        })
        .collect();
    RefPicList { delta_doi }
}

fn rand_sequence(rng: &mut Rng) -> SequenceHeader {
    let main10 = rng.bit();
    let sample_precision = rng.bits(3) as u8;
    let aspect_ratio = rng.bits(4) as u8;
    let sar = match aspect_ratio {
        1 => (1, 1),
        2 => (4, 3),
        3 => (16, 9),
        4 => (221, 100),
        _ => (0, 0),
    };
    let low_delay = rng.bit();
    let max_dpb_minus1 = rng.bits(4) as u8;
    let mut rpls0 = Vec::new();
    for _ in 0..rng.below(4) {
        rpls0.push(rand_rpl(rng, u64::from(max_dpb_minus1) + 1));
    }
    let same = rng.bit();
    let rpls1 = if same {
        rpls0.clone()
    } else {
        (0..rng.below(4))
            .map(|_| rand_rpl(rng, u64::from(max_dpb_minus1) + 1))
            .collect()
    };
    let wq = rng.bit();
    let load = wq && rng.bit();
    let amvr = rng.bit();
    let hmvp = rng.bits(4) as u8;
    let dt = rng.bit();
    let stable = rng.bit();
    let uniform = stable && rng.bit();
    let (lower, upper) = (rng.bits(18) as u32, rng.bits(12) as u32);
    let mut s = SequenceHeader {
        profile: if main10 {
            Avs3Profile::Main10
        } else {
            Avs3Profile::Main8
        },
        level: rng.bits(8) as u8,
        progressive_sequence: rng.bit(),
        field_coded_sequence: rng.bit(),
        library_stream_flag: rng.bit(),
        library_picture_enable_flag: rng.bit(),
        width: rng.bits(14) as u32,
        height: rng.bits(14) as u32,
        chroma_format: ChromaFormat::from(rng.bits(2) as u8),
        sample_precision,
        encoding_precision: if main10 { rng.bits(3) as u8 } else { 1 },
        bit_depth_luma: if sample_precision == 2 { 10 } else { 8 },
        bit_depth_chroma: if sample_precision == 2 { 10 } else { 8 },
        aspect_ratio,
        sar_width: sar.0,
        sar_height: sar.1,
        frame_rate_code: rng.bits(4) as u8,
        bit_rate_lower: lower,
        bit_rate_upper: upper,
        bit_rate: upper << 18 | lower,
        low_delay,
        temporal_id_enable_flag: rng.bit(),
        bbv_buffer_size: rng.bits(18) as u32,
        max_dpb_minus1,
        tools: Some(SequenceTools {
            rpl1_index_exist_flag: rng.bit(),
            rpl1_same_as_rpl0_flag: same,
            rpls: [rpls0, rpls1],
            num_ref_default_active_minus1: [rng.below(15) as u32, rng.below(15) as u32],
            log2_max_cu_size: rng.bits(3) as u8 + 2,
            log2_min_cu_size: rng.bits(2) as u8 + 2,
            log2_max_part_ratio: rng.bits(2) as u8 + 2,
            max_split_times: rng.bits(3) as u8 + 6,
            log2_min_qt_size: rng.bits(3) as u8 + 2,
            log2_max_bt_size: rng.bits(3) as u8 + 2,
            log2_max_eqt_size: rng.bits(2) as u8 + 3,
            weight_quant_enable_flag: wq,
            seq_wq_matrix: load.then(|| (0..80).map(|_| 1 + rng.below(255) as u32).collect()),
            load_seq_weight_quant_data_flag: load,
            secondary_transform_enable_flag: rng.bit(),
            sample_adaptive_offset_enabled: rng.bit(),
            adaptive_loop_filter_enabled: rng.bit(),
            affine_enable_flag: rng.bit(),
            smvd_enable_flag: rng.bit(),
            ipcm_enable_flag: rng.bit(),
            amvr_enable_flag: amvr,
            num_of_hmvp_cand: hmvp,
            umve_enable_flag: rng.bit(),
            emvr_enable_flag: amvr && hmvp != 0 && rng.bit(),
            ipf_enable_flag: rng.bit(),
            tscpm_enable_flag: rng.bit(),
            dt_intra_enable_flag: dt,
            log2_max_dt_size: dt.then(|| rng.bits(2) as u8 + 4),
            position_based_transform_enable_flag: rng.bit(),
            output_reorder_delay: if low_delay { 0 } else { rng.bits(5) as u8 },
            cross_patch_loop_filter_enable_flag: rng.bit(),
            patch_ref_colocated_flag: rng.bit(),
            stable_patch_flag: stable,
            uniform_patch_flag: uniform,
            patch_size_minus1: uniform.then(|| (rng.below(256) as u32, rng.below(144) as u32)),
            filter_flags_bit: 0,
        }),
    };
    // The bit position of secondary_transform_enable_flag, where the writer puts it.
    let bit = write_sequence(&s).1;
    s.tools.as_mut().unwrap().filter_flags_bit = bit;
    s
}

fn rand_picture(rng: &mut Rng, s: &SequenceHeader) -> PictureHeader {
    let t = s.tools.as_ref().unwrap();
    let picture_type = [PictureType::I, PictureType::P, PictureType::B][rng.below(3) as usize];
    let inter = picture_type != PictureType::I;
    let progressive_frame = rng.bit();
    let picture_structure = progressive_frame || rng.bit();
    let mut sps = [rng.bit(), false];
    sps[1] = if t.rpl1_index_exist_flag {
        rng.bit()
    } else {
        sps[0]
    };
    let max_dpb = u64::from(s.max_dpb_minus1) + 1;
    let idx0 = match t.rpls[0].len() {
        0 => None,
        1 => Some(0),
        n => Some(rng.below(n as u64) as u32),
    };
    let rpl_idx = [
        if sps[0] { idx0 } else { None },
        if !sps[1] {
            None
        } else if !t.rpl1_index_exist_flag {
            if sps[0] {
                idx0
            } else {
                None
            }
        } else if t.rpls[1].len() > 1 {
            Some(rng.below(t.rpls[1].len() as u64) as u32)
        } else {
            Some(0)
        },
    ];
    let rpl = [
        (!sps[0]).then(|| rand_rpl(rng, max_dpb)),
        (!sps[1]).then(|| rand_rpl(rng, max_dpb)),
    ];
    let over = inter.then(|| rng.bit());
    let minus1 = [
        (over == Some(true)).then(|| rng.below(15) as u32),
        (over == Some(true) && picture_type == PictureType::B).then(|| rng.below(15) as u32),
    ];
    let lf_disable = rng.bit();
    let lf_param = (!lf_disable).then(|| rng.bit());
    let cq_disable = rng.bit();
    let se = |rng: &mut Rng, r: u64| rng.below(2 * r + 1) as i64 - r as i64;
    let pic_wq = t.weight_quant_enable_flag.then(|| rng.bit());
    let alf = t.adaptive_loop_filter_enabled.then(|| {
        let enable = [rng.bit(), rng.bit(), rng.bit()];
        let groups = if enable[0] { 1 + rng.below(16) } else { 0 };
        let filter = |rng: &mut Rng| (0..9).map(|_| se(rng, 64)).collect::<Vec<i64>>();
        AlfPictureParams {
            enable,
            luma_filters: (0..groups).map(|_| filter(rng)).collect(),
            chroma_filters: [
                enable[1].then(|| filter(rng)),
                enable[2].then(|| filter(rng)),
            ],
        }
    });
    let mut h = PictureHeader {
        picture_type,
        random_access_decodable: inter && rng.bit(),
        bbv_delay: rng.bits(32) as u32,
        time_code: (!inter && rng.bit()).then(|| rng.bits(24) as u32),
        decode_order_index: rng.bits(8) as u8,
        temporal_id: s.temporal_id_enable_flag.then(|| rng.bits(3) as u8),
        output_delay: (!s.low_delay).then(|| rng.below(64) as u32),
        bbv_check_times: s.low_delay.then(|| rng.below(1000) as u32),
        progressive_frame,
        picture_structure,
        top_field_first: rng.bit(),
        repeat_first_field: rng.bit(),
        top_field_picture_flag: s.field_coded_sequence.then(|| rng.bit()),
        coding: Some(PictureCoding {
            ref_pic_list_sps_flag: sps,
            rpl_idx,
            rpl,
            num_ref_idx_active_override_flag: over,
            num_ref_idx_active_minus1: minus1,
            fixed_picture_qp_flag: rng.bit(),
            picture_qp: rng.bits(7) as u8,
            picture_qp_bit: 0,
            loop_filter_disable_flag: lf_disable,
            loop_filter_parameter_flag: lf_param,
            deblock_offsets: (lf_param == Some(true)).then(|| (se(rng, 8), se(rng, 8))),
            chroma_quant_param_disable_flag: cq_disable,
            chroma_quant_param_delta: (!cq_disable).then(|| (se(rng, 16), se(rng, 16))),
            pic_weight_quant_enable_flag: pic_wq,
            pic_weight_quant_data_index: (pic_wq == Some(true)).then(|| rng.bits(2) as u8),
            alf,
            affine_subblock_size_idx: (inter && t.affine_enable_flag).then(|| rng.bit()),
        }),
    };
    // picture_qp_bit: where the writer puts fixed_picture_qp_flag.
    let bit = write_picture(&h, s, &mut Rng(1)).1;
    h.coding.as_mut().unwrap().picture_qp_bit = bit;
    h
}

fn dbg<T: std::fmt::Debug>(v: &T) -> String {
    format!("{v:?}")
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    #[test]
    fn every_sequence_header_field_round_trips(seed in 1u64..) {
        let mut rng = Rng(seed);
        let s = rand_sequence(&mut rng);
        let d = write_sequence(&s).0;
        let got = parse_sequence_header(&d).unwrap();
        prop_assert_eq!(dbg(&got), dbg(&s));
        // Every cut of the header is an error, never a different header.
        let need = d.len() - usize::from(d.last() == Some(&0));
        for k in 0..need.min(d.len()) {
            if let Ok(g) = parse_sequence_header(&d[..k]) {
                prop_assert_eq!(dbg(&g), dbg(&s), "cut {}", k);
            }
        }
    }

    #[test]
    fn every_picture_header_field_round_trips(seed in 1u64..) {
        let mut rng = Rng(seed);
        let s = rand_sequence(&mut rng);
        let h = rand_picture(&mut rng, &s);
        let d = write_picture(&h, &s, &mut rng).0;
        let got = if h.picture_type == PictureType::I {
            parse_i_picture_header(&d, &s)
        } else {
            parse_pb_picture_header(&d, &s)
        }
        .unwrap();
        prop_assert_eq!(dbg(&got), dbg(&h));
        for k in 0..d.len() {
            let cut = if h.picture_type == PictureType::I {
                parse_i_picture_header(&d[..k], &s)
            } else {
                parse_pb_picture_header(&d[..k], &s)
            };
            if let Ok(g) = cut {
                prop_assert_eq!(dbg(&g), dbg(&h), "cut {}", k);
            }
        }
    }
}

#[test]
fn reserved_and_extreme_picture_fields() {
    let units = scan_nal_units(FIXTURE);
    let seq = parse_sequence_header(units[0].data).unwrap();
    // picture_coding_type 0 and 3 are not P or B.
    for t in [0u64, 3] {
        let mut w = W::default();
        w.u(1, 1).u(32, 0).u(2, t).u(32, 0).u(32, 0);
        let mut d = vec![0xB6];
        d.extend(w.bytes());
        assert!(parse_pb_picture_header(&d, &seq).is_err(), "type {t}");
    }
    // alf_filter_num_minus1 past 15 is rejected.
    let mut w = W::default();
    w.u(32, 0)
        .u(1, 0)
        .u(8, 0)
        .ue(0)
        .u(1, 1)
        .u(1, 0)
        .u(1, 0)
        .u(1, 1)
        .u(1, 1)
        .u(7, 1);
    w.u(1, 1).u(1, 1); // deblocking off, chroma QP deltas off
    w.u(1, 1).u(1, 0).u(1, 0).ue(16).u(32, 0);
    let mut d = vec![0xB3];
    d.extend(w.bytes());
    assert!(parse_i_picture_header(&d, &seq).is_err());
    // A reference list longer than max_dpb_size (4) is rejected.
    let mut w = W::default();
    w.u(32, 0).u(1, 0).u(8, 0).ue(0).u(1, 1).u(1, 0).u(1, 0);
    w.u(1, 0).ue(5).u(32, 0).u(32, 0);
    let mut d = vec![0xB3];
    d.extend(w.bytes());
    assert!(parse_i_picture_header(&d, &seq).is_err());
}

#[test]
fn high_profile_reads_the_head_and_leaves_the_tools_unknown() {
    // 0x30 / 0x32 add tools after max_dpb_minus1 whose syntax is not known here: the head is
    // read (encoding_precision for 0x32 only), the tools, picture QP and ESAO / CCSAO are None.
    for (profile, depth) in [(0x30u8, 8u8), (0x32, 10)] {
        let s = Seq { profile, ..MAIN10 };
        let mut d = sequence_header(s);
        if profile == 0x32 {
            // the writer adds encoding_precision for 0x22 only
            d = sequence_header(Seq { profile: 0x22, ..s });
            d[4] = 0x32;
        }
        let h = parse_sequence_header(&d[3..]).unwrap();
        assert_eq!(h.profile.bit_depth(), depth);
        assert_eq!((h.width, h.height, h.frame_rate_code), (352, 288, 3));
        assert_eq!((h.bbv_buffer_size, h.max_dpb_minus1), (1000, 3));
        assert!(h.tools.is_none());
        assert_eq!(h.ctu_size(), None);
        assert_eq!(h.sample_adaptive_offset_enabled(), None);
        let mut stream = d.clone();
        stream.extend(i_picture(7, 32));
        let r = extract_avs3_frames(&stream, 0).unwrap();
        assert_eq!(r.parse_errors, 0);
        let f = &r.frames[0];
        assert_eq!(
            (f.picture_type, f.qp, f.esao_enable, f.ccsao_enable),
            (PictureType::I, None, None, None)
        );
        assert_eq!(f.decode_order_index, 0);
    }
}

/// ffprobe (FFmpeg 9.1 `avs3` parser) on `sequence_header()` variants of the fixture, each
/// followed by the fixture's I picture: `(profile, sample_precision, frame_rate_code, low_delay)
/// -> (pix_fmt, r_frame_rate, has_b_frames)`. Commands in `test_data/README.md`.
type Variant = (u8, u8, u8, bool);
type Probe = (&'static str, (u32, u32), bool);
const FFPROBE_VARIANTS: [(Variant, Probe); 6] = [
    ((0x22, 2, 3, true), ("yuv420p10le", (25, 1), false)),
    ((0x22, 1, 3, true), ("yuv420p", (25, 1), false)),
    ((0x22, 2, 9, false), ("yuv420p10le", (100, 1), true)),
    ((0x22, 2, 13, true), ("yuv420p10le", (300, 1), false)),
    ((0x22, 2, 1, true), ("yuv420p10le", (24000, 1001), false)),
    ((0x22, 2, 7, true), ("yuv420p10le", (60000, 1001), false)),
];

/// A variant stream for FFPROBE_VARIANTS.
fn variant_stream(profile: u8, sp: u8, frc: u8, low_delay: bool) -> Vec<u8> {
    let mut d = sequence_header(Seq {
        profile,
        sample_precision: sp,
        frame_rate_code: frc,
        low_delay,
        ..MAIN10
    });
    d.extend(i_picture(0, 30));
    d.extend([0, 0, 1, 0xB1]);
    d
}

#[test]
fn head_fields_match_ffprobe_on_variants() {
    for ((profile, sp, frc, ld), (pix_fmt, (num, den), b_frames)) in FFPROBE_VARIANTS {
        let d = variant_stream(profile, sp, frc, ld);
        let r = extract_avs3_frames(&d, 0).unwrap();
        assert_eq!(r.parse_errors, 0);
        let s = r.sequence_header.unwrap();
        let want_depth = if pix_fmt.ends_with("10le") { 10 } else { 8 };
        assert_eq!(s.bit_depth_luma, want_depth, "{frc}");
        let rate = frame_rate_from_code(s.frame_rate_code).unwrap();
        assert!(
            (rate - f64::from(num) / f64::from(den)).abs() < 1e-9,
            "{frc}"
        );
        assert_eq!(!s.low_delay, b_frames);
        assert_eq!(r.frames[0].qp, Some(30));
    }
}

#[test]
#[ignore = "writes the FFPROBE_VARIANTS streams to $AVS3_VARIANT_DIR for ffprobe"]
fn dump_ffprobe_variants() {
    let dir = std::env::var("AVS3_VARIANT_DIR").unwrap();
    for ((profile, sp, frc, ld), _) in FFPROBE_VARIANTS {
        let name = format!(
            "{dir}/avs3_p{profile:x}_sp{sp}_frc{frc}_ld{}.avs3",
            u8::from(ld)
        );
        std::fs::write(name, variant_stream(profile, sp, frc, ld)).unwrap();
    }
}

#[test]
fn reference_picture_list_set_count_limit() {
    // num_ref_pic_list_set: uavs3d reads ue(v) in 0..=64; 65 is rejected, 64 empty sets parse.
    let mut s = parse_sequence_header(scan_nal_units(FIXTURE)[0].data).unwrap();
    for (n, ok) in [(64usize, true), (65, false)] {
        let t = s.tools.as_mut().unwrap();
        t.rpls = [
            vec![RefPicList::default(); n],
            vec![RefPicList::default(); n],
        ];
        let (d, bit) = write_sequence(&s);
        let r = parse_sequence_header(&d);
        assert_eq!(r.is_ok(), ok, "{n}");
        if let Ok(g) = r {
            s.tools.as_mut().unwrap().filter_flags_bit = bit;
            assert_eq!(dbg(&g), dbg(&s));
        }
    }
}

#[test]
fn syntax_offsets_after_a_time_code_and_without_tools() {
    // An I picture with time_code: decode_order_index moves 24 bits on (bit 57, byte 7 after
    // the header start); a High-profile sequence has no picture_qp entry.
    let units = scan_nal_units(FIXTURE);
    let seq = parse_sequence_header(units[0].data).unwrap();
    let mut rng = Rng(7);
    let mut h = loop {
        let h = rand_picture(&mut rng, &seq);
        if h.picture_type == PictureType::I {
            break h;
        }
    };
    h.time_code = Some(0xABCDEF);
    let (data, bit) = write_picture(&h, &seq, &mut rng);
    h.coding.as_mut().unwrap().picture_qp_bit = bit;
    let frame = bitvue_avs3::Avs3Frame {
        frame_index: 0,
        picture_type: PictureType::I,
        qp: h.picture_qp(),
        fixed_picture_qp: h.coding.as_ref().map(|c| c.fixed_picture_qp_flag),
        decode_order_index: h.decode_order_index,
        offset: 10,
        size: data.len() + 3,
        data,
        esao_enable: Some(false),
        ccsao_enable: Some(false),
    };
    let e = bitvue_avs3::picture_header_syntax(&frame, Some(&seq));
    let doi = e.iter().find(|x| x.key == "decode_order_index").unwrap();
    assert_eq!(doi.byte_offset, 10 + 4 + 57 / 8);
    let qp = e.iter().find(|x| x.key == "picture_qp").unwrap();
    assert_eq!(qp.byte_offset, 10 + 4 + (bit + 1) / 8);
    let mut high = seq.clone();
    high.profile = Avs3Profile::High10;
    high.tools = None;
    let e = bitvue_avs3::picture_header_syntax(&frame, Some(&high));
    assert_eq!(
        e.iter().map(|x| x.key.as_str()).collect::<Vec<_>>(),
        ["picture_type", "bbv_delay", "decode_order_index"]
    );
}

#[test]
fn a_bad_picture_after_a_good_sequence_header_is_one_parse_error() {
    // picture_coding_type 0 after the fixture's sequence header: counted, not a frame.
    let mut d = sequence_header(MAIN10);
    d.extend(pb_picture(1, 2, 40));
    let mut bad = pb_picture(1, 3, 41);
    bad[4 + 33 / 8] &= 0x9F; // picture_coding_type, bits 33..34 → 0
    d.extend(bad);
    d.extend(pb_picture(2, 1, 45));
    let r = extract_avs3_frames(&d, 0).unwrap();
    assert_eq!(r.parse_errors, 1);
    assert_eq!(
        r.frames.iter().map(|f| f.qp).collect::<Vec<_>>(),
        [Some(40), Some(45)]
    );
}

#[test]
fn syntax_offsets_of_main_and_of_every_qp_bit_phase() {
    // Main 8-bit: no encoding_precision, aspect_ratio at bit 56 (byte 7), not 58 / 59.
    let mut s = parse_sequence_header(scan_nal_units(FIXTURE)[0].data).unwrap();
    s.profile = Avs3Profile::Main8;
    let e = bitvue_avs3::sequence_header_syntax(&s, 0);
    let ar = e.iter().find(|x| x.key == "aspect_ratio").unwrap();
    assert_eq!(ar.byte_offset, 4 + 56 / 8);
    let fr = e.iter().find(|x| x.key == "frame_rate_code").unwrap();
    assert_eq!(fr.byte_offset, 4 + 60 / 8);
    // picture_qp starts one bit after fixed_picture_qp_flag, in every bit phase.
    let mut phases = [false; 8];
    let mut seed = 1;
    while phases.iter().any(|p| !p) {
        let mut rng = Rng(seed);
        seed += 1;
        let seq = rand_sequence(&mut rng);
        let h = rand_picture(&mut rng, &seq);
        let (data, bit) = write_picture(&h, &seq, &mut rng);
        let f = bitvue_avs3::Avs3Frame {
            frame_index: 0,
            picture_type: h.picture_type,
            qp: h.picture_qp(),
            fixed_picture_qp: h.coding.as_ref().map(|c| c.fixed_picture_qp_flag),
            decode_order_index: h.decode_order_index,
            offset: 0,
            size: data.len() + 3,
            data,
            esao_enable: Some(false),
            ccsao_enable: Some(false),
        };
        let e = bitvue_avs3::picture_header_syntax(&f, Some(&seq));
        let qp = e.iter().find(|x| x.key == "picture_qp").unwrap();
        assert_eq!(qp.byte_offset, 4 + (bit + 1) / 8, "seed {seed}");
        phases[bit % 8] = true;
    }
}
