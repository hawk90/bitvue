//! SPS, PPS and slice headers of every H.264 clip in test_data against FFmpeg 9.1
//! `trace_headers`, element by element (#1119).
//!
//! `tests/fixtures/<clip>.trace` is `scripts/avc_trace_fixture.py <clip>` output. Every SPS and
//! PPS NAL unit goes through `parse_sps` / `parse_pps` and every slice through `parse_avc` (the
//! sidecar's path); the test-side writers (`common`, after FFmpeg's syntax template) write the
//! parsed structures back. Their trace must equal FFmpeg's line for line (bit position, element,
//! value) and their bits must equal the NAL unit's RBSP: all of it for a parameter set, up to
//! the end of slice_header() (and FFmpeg's cabac_alignment_one_bit) for a slice, where
//! `parse_slice_header_reader` must also stop.
//!
//! `avc_x264_baseline_aso_64x64` (arbitrary slice order) makes FFmpeg's decoder report missing
//! references, but its trace is complete: the same elements as `avc_x264_baseline_slices4_64x64`.

bitvue_test_alloc::install!();

mod common;

use bitvue_avc::slice::parse_slice_header_reader;
use bitvue_avc::sps::{HrdParameters, VuiParameters};
use bitvue_avc::{
    parse_avc, parse_nal_units, parse_pps, parse_sps, BitReader, ChromaFormat, NalUnit,
    NalUnitType, Pps, ProfileIdc, SliceHeader, SliceType, Sps,
};
use common::{
    annex_b, bits_of, first_trace_difference, read_trace_fixture, write_pps, write_slice_header,
    write_sps, TraceBlock, W,
};
use std::collections::HashMap;

struct Clip {
    name: &'static str,
    data: &'static [u8],
    trace: &'static str,
    /// SPS, PPS and slice NAL units FFmpeg traced.
    counts: (usize, usize, usize),
}

macro_rules! clip {
    ($name:literal, $counts:expr) => {
        Clip {
            name: $name,
            data: include_bytes!(concat!("../../../test_data/", $name, ".h264")),
            trace: include_str!(concat!("fixtures/", $name, ".trace")),
            counts: $counts,
        }
    };
}

const CLIPS: [Clip; 9] = [
    clip!("avc_test", (1, 1, 30)),
    clip!("avc_x264_33x17_444", (1, 1, 3)),
    clip!("avc_x264_34x18_420_10bit", (1, 1, 3)),
    clip!("avc_x264_34x18_422", (1, 1, 3)),
    clip!("avc_x264_baseline_aso_64x64", (2, 2, 32)),
    clip!("avc_x264_baseline_slices4_64x64", (2, 2, 32)),
    clip!("avc_x264_mmco5_poc0_64x32", (1, 1, 60)),
    clip!("avc_x264_mmco5_poc2_64x32", (1, 1, 30)),
    clip!("avc_x264_slices4_mbaff_64x128", (1, 1, 48)),
];

/// The NAL unit as FFmpeg traces it: header byte, then the RBSP.
fn nal_bytes(n: &NalUnit) -> Vec<u8> {
    let mut v = vec![(n.header.nal_ref_idc << 5) | n.header.nal_unit_type as u8];
    v.extend_from_slice(&n.payload);
    v
}

/// Every SPS, PPS and slice NAL unit of the stream `data` checked against its FFmpeg block in
/// `blocks`. Returns the numbers of SPS, PPS and slice headers checked.
fn check_stream(name: &str, data: &[u8], blocks: &[&TraceBlock]) -> (usize, usize, usize) {
    let units = parse_nal_units(data).unwrap();
    let stream = parse_avc(data).unwrap();
    let mut sps_map: HashMap<u8, Sps> = HashMap::new();
    let mut pps_map: HashMap<u8, Pps> = HashMap::new();
    let mut counts = (0, 0, 0);
    let mut traced = 0;
    for (i, nal) in units.iter().enumerate() {
        let ctx = format!("{name} NAL {i}");
        let block = blocks.iter().find(|b| b.nal_index == i);
        let ref_idc = nal.header.nal_ref_idc;
        let mut w = W::new();
        // For a slice: where the writer's and the parser's slice_header() end.
        let mut header_end = None;
        match nal.nal_type() {
            NalUnitType::Sps => {
                let s = parse_sps(&nal.payload).unwrap_or_else(|e| panic!("{ctx}: {e}"));
                write_sps(&mut w, ref_idc, &s);
                sps_map.insert(s.seq_parameter_set_id, s);
                counts.0 += 1;
            }
            NalUnitType::Pps => {
                let p = parse_pps(&nal.payload).unwrap_or_else(|e| panic!("{ctx}: {e}"));
                let chroma = sps_map[&p.seq_parameter_set_id].chroma_format_idc;
                write_pps(&mut w, ref_idc, &p, chroma);
                pps_map.insert(p.pic_parameter_set_id, p);
                counts.1 += 1;
            }
            t @ (NalUnitType::NonIdrSlice | NalUnitType::IdrSlice) => {
                let parsed = stream
                    .slices
                    .iter()
                    .find(|s| s.nal_index == i)
                    .unwrap_or_else(|| panic!("{ctx}: parse_avc kept no slice"));
                let h = &parsed.header;
                let pps = &pps_map[&h.pic_parameter_set_id];
                let sps = &sps_map[&pps.seq_parameter_set_id];
                let end = write_slice_header(&mut w, ref_idc, t, sps, pps, h);
                // The reader the overlay walker continues from stops where slice_header() ends.
                let mut r = BitReader::new(&nal.payload);
                let again = parse_slice_header_reader(&mut r, &sps_map, &pps_map, t, ref_idc)
                    .unwrap_or_else(|e| panic!("{ctx}: {e}"));
                assert_eq!(format!("{again:?}"), format!("{h:?}"), "{ctx}");
                header_end = Some((end, r.bit_position() as u64 + 8));
                counts.2 += 1;
            }
            _ => {
                assert!(
                    block.is_none(),
                    "{ctx}: FFmpeg traced a {}",
                    block.unwrap().kind
                );
                continue;
            }
        }
        let block = block.unwrap_or_else(|| panic!("{ctx}: no FFmpeg block"));
        traced += 1;
        if let Some(d) = first_trace_difference(&w.log, &block.lines) {
            panic!("{ctx} ({}): {d}", block.kind);
        }
        if let Some((written, parsed)) = header_end {
            assert_eq!(parsed, written, "{ctx}: parser's slice_header() end");
        }
        let rbsp = nal_bytes(nal);
        if block.kind == "SH" {
            assert_eq!(w.bits, bits_of(&rbsp, w.bits.len()), "{ctx}: bits");
        } else {
            assert_eq!(w.bytes(), rbsp, "{ctx}: bytes");
        }
    }
    assert_eq!(traced, blocks.len(), "{}: every FFmpeg block", name);
    // parse_avc keeps the last SPS / PPS of each id: the ones checked last here.
    for (id, s) in &stream.sps_map {
        assert_eq!(format!("{s:?}"), format!("{:?}", sps_map[id]), "{}", name);
    }
    for (id, p) in &stream.pps_map {
        assert_eq!(format!("{p:?}"), format!("{:?}", pps_map[id]), "{}", name);
    }
    counts
}

#[test]
fn every_header_of_every_clip_matches_ffmpeg_trace() {
    let mut failures = Vec::new();
    for clip in &CLIPS {
        let blocks = read_trace_fixture(clip.trace);
        let blocks: Vec<_> = blocks.iter().collect();
        match std::panic::catch_unwind(|| check_stream(clip.name, clip.data, &blocks)) {
            Ok(counts) => assert_eq!(counts, clip.counts, "{}", clip.name),
            Err(e) => failures.push(format!(
                "{}: {}",
                clip.name,
                e.downcast_ref::<String>()
                    .cloned()
                    .or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string()))
                    .unwrap_or_default()
            )),
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

// ---------------------------------------------------------------------------------------------
// Synthetic streams: the SPS / PPS syntax no clip in test_data has
// ---------------------------------------------------------------------------------------------
//
// `tests/fixtures/synthetic.trace` is FFmpeg 9.1's `trace_headers` of each stream below (an SPS,
// a PPS and an IDR slice that fit it): `AVC_SYNTH_DIR=dir cargo test -p bitvue-avc --test
// ffmpeg_trace_oracle_test -- --ignored dump`, then `scripts/avc_trace_fixture.py --label` per
// file, concatenated in `synthetic()` order.

const SYNTHETIC_TRACE: &str = include_str!("fixtures/synthetic.trace");

/// High profile 4:2:0 8-bit, 64x32, POC type 0, CABAC-free defaults; the variants change it.
fn base_sps() -> Sps {
    Sps {
        profile_idc: ProfileIdc::High,
        constraint_set0_flag: false,
        constraint_set1_flag: false,
        constraint_set2_flag: false,
        constraint_set3_flag: false,
        constraint_set4_flag: false,
        constraint_set5_flag: false,
        level_idc: 30,
        seq_parameter_set_id: 0,
        chroma_format_idc: ChromaFormat::Yuv420,
        separate_colour_plane_flag: false,
        bit_depth_luma_minus8: 0,
        bit_depth_chroma_minus8: 0,
        qpprime_y_zero_transform_bypass_flag: false,
        seq_scaling_matrix_present_flag: false,
        seq_scaling_lists: Vec::new(),
        log2_max_frame_num_minus4: 0,
        pic_order_cnt_type: 0,
        log2_max_pic_order_cnt_lsb_minus4: 2,
        delta_pic_order_always_zero_flag: false,
        offset_for_non_ref_pic: 0,
        offset_for_top_to_bottom_field: 0,
        num_ref_frames_in_pic_order_cnt_cycle: 0,
        offset_for_ref_frame: Vec::new(),
        max_num_ref_frames: 1,
        gaps_in_frame_num_value_allowed_flag: false,
        pic_width_in_mbs_minus1: 3,
        pic_height_in_map_units_minus1: 1,
        frame_mbs_only_flag: true,
        mb_adaptive_frame_field_flag: false,
        direct_8x8_inference_flag: true,
        frame_cropping_flag: false,
        frame_crop_left_offset: 0,
        frame_crop_right_offset: 0,
        frame_crop_top_offset: 0,
        frame_crop_bottom_offset: 0,
        vui_parameters_present_flag: false,
        vui_parameters: None,
    }
}

fn base_pps() -> Pps {
    Pps {
        pic_parameter_set_id: 0,
        seq_parameter_set_id: 0,
        entropy_coding_mode_flag: false,
        bottom_field_pic_order_in_frame_present_flag: false,
        num_slice_groups_minus1: 0,
        slice_group_map_type: 0,
        num_ref_idx_l0_default_active_minus1: 0,
        num_ref_idx_l1_default_active_minus1: 0,
        weighted_pred_flag: false,
        weighted_bipred_idc: 0,
        pic_init_qp_minus26: 0,
        pic_init_qs_minus26: 0,
        chroma_qp_index_offset: 0,
        deblocking_filter_control_present_flag: true,
        constrained_intra_pred_flag: false,
        redundant_pic_cnt_present_flag: false,
        transform_8x8_mode_flag: false,
        pic_scaling_matrix_present_flag: false,
        pic_scaling_lists: Vec::new(),
        second_chroma_qp_index_offset: 0,
    }
}

/// An IDR I slice header (slice_type 7) for `sps` / `pps`, every optional field 0.
fn idr_header() -> SliceHeader {
    SliceHeader {
        first_mb_in_slice: 0,
        slice_type: SliceType::I,
        slice_type_raw: 7,
        pic_parameter_set_id: 0,
        colour_plane_id: 0,
        frame_num: 0,
        field_pic_flag: false,
        bottom_field_flag: false,
        idr_pic_id: 0,
        pic_order_cnt_lsb: 0,
        delta_pic_order_cnt_bottom: 0,
        delta_pic_order_cnt: [0, 0],
        redundant_pic_cnt: 0,
        direct_spatial_mv_pred_flag: false,
        num_ref_idx_active_override_flag: false,
        num_ref_idx_l0_active_minus1: 0,
        num_ref_idx_l1_active_minus1: 0,
        ref_pic_list_modification_flag_l0: false,
        ref_pic_list_modification_flag_l1: false,
        ref_pic_list_modification_l0: Default::default(),
        ref_pic_list_modification_l1: Default::default(),
        pred_weight_table: None,
        dec_ref_pic_marking: Default::default(),
        cabac_init_idc: 0,
        slice_qp_delta: 0,
        sp_for_switch_flag: false,
        slice_qs_delta: 0,
        disable_deblocking_filter_idc: 0,
        slice_alpha_c0_offset_div2: 0,
        slice_beta_offset_div2: 0,
        slice_group_change_cycle: 0,
    }
}

/// The scaling lists of `count` with every kind of list: absent, full (never reaching
/// nextScale 0), the default (first delta -8), cut short where nextScale becomes 0 (after 3
/// deltas, or wrapping after 8 deltas of 127).
fn scaling_lists(count: usize) -> Vec<Option<Vec<i32>>> {
    (0..count)
        .map(|i| {
            let size = if i < 6 { 16 } else { 64 };
            match i % 5 {
                0 => None,
                1 => Some((0..size).map(|j| [3, -1, 0, 2][j % 4]).collect()),
                2 => Some(vec![-8]),
                3 => Some(vec![5, -3, -10]),
                _ => Some(vec![127; 8]),
            }
        })
        .collect()
}

fn hrd(cpb_cnt_minus1: u32) -> HrdParameters {
    let n = cpb_cnt_minus1 + 1;
    HrdParameters {
        cpb_cnt_minus1,
        bit_rate_scale: 3,
        cpb_size_scale: 5,
        bit_rate_value_minus1: (0..n).map(|i| 1000 * (i + 1)).collect(),
        cpb_size_value_minus1: (0..n).map(|i| 3000 * (i + 1) + 7).collect(),
        cbr_flag: (0..n).map(|i| i % 2 == 1).collect(),
        initial_cpb_removal_delay_length_minus1: 23,
        cpb_removal_delay_length_minus1: 15,
        dpb_output_delay_length_minus1: 4,
        time_offset_length: 24,
    }
}

/// The synthetic streams: name, SPS, PPS, the IDR slice header.
fn synthetic() -> Vec<(&'static str, Sps, Pps, SliceHeader)> {
    // 4:2:0 with 8 SPS scaling lists, every VUI field, NAL HRD of 3 CPBs and VCL HRD of 1;
    // CABAC PPS with the 8x8 transform, 8 scaling lists and a second chroma QP offset.
    let mut s1 = base_sps();
    s1.seq_scaling_matrix_present_flag = true;
    s1.seq_scaling_lists = scaling_lists(8);
    s1.vui_parameters_present_flag = true;
    s1.vui_parameters = Some(VuiParameters {
        aspect_ratio_info_present_flag: true,
        aspect_ratio_idc: 255,
        sar_width: 4,
        sar_height: 3,
        overscan_info_present_flag: true,
        overscan_appropriate_flag: true,
        video_signal_type_present_flag: true,
        video_format: 5,
        video_full_range_flag: true,
        colour_description_present_flag: true,
        colour_primaries: 9,
        transfer_characteristics: 16,
        matrix_coefficients: 9,
        chroma_loc_info_present_flag: true,
        chroma_sample_loc_type_top_field: 1,
        chroma_sample_loc_type_bottom_field: 2,
        timing_info_present_flag: true,
        num_units_in_tick: 1001,
        time_scale: 60000,
        fixed_frame_rate_flag: true,
        nal_hrd_parameters_present_flag: true,
        nal_hrd_parameters: Some(hrd(2)),
        vcl_hrd_parameters_present_flag: true,
        vcl_hrd_parameters: Some(hrd(0)),
        low_delay_hrd_flag: true,
        pic_struct_present_flag: true,
        bitstream_restriction_flag: true,
        motion_vectors_over_pic_boundaries_flag: false,
        max_bytes_per_pic_denom: 2,
        max_bits_per_mb_denom: 1,
        log2_max_mv_length_horizontal: 11,
        log2_max_mv_length_vertical: 9,
        max_num_reorder_frames: 0,
        max_dec_frame_buffering: 1,
    });
    let mut p1 = base_pps();
    p1.entropy_coding_mode_flag = true;
    p1.transform_8x8_mode_flag = true;
    p1.pic_scaling_matrix_present_flag = true;
    p1.pic_scaling_lists = scaling_lists(8);
    p1.chroma_qp_index_offset = 2;
    p1.second_chroma_qp_index_offset = -3;
    p1.pic_init_qp_minus26 = -4;
    let mut h1 = idr_header();
    h1.slice_qp_delta = 3;
    h1.disable_deblocking_filter_idc = 2;
    h1.slice_alpha_c0_offset_div2 = -2;
    h1.slice_beta_offset_div2 = 1;

    // 4:4:4 10-bit with 12 SPS scaling lists, lossless bypass, POC type 1 with a cycle of 3,
    // fields allowed (no MBAFF), cropping; CAVLC PPS with 6 scaling lists (no 8x8 transform)
    // and bottom field POC deltas.
    let mut s2 = base_sps();
    s2.profile_idc = ProfileIdc::High444;
    s2.chroma_format_idc = ChromaFormat::Yuv444;
    s2.bit_depth_luma_minus8 = 2;
    s2.bit_depth_chroma_minus8 = 2;
    s2.qpprime_y_zero_transform_bypass_flag = true;
    s2.seq_scaling_matrix_present_flag = true;
    s2.seq_scaling_lists = scaling_lists(12);
    s2.log2_max_frame_num_minus4 = 3;
    s2.pic_order_cnt_type = 1;
    s2.log2_max_pic_order_cnt_lsb_minus4 = 0;
    s2.offset_for_non_ref_pic = -5;
    s2.offset_for_top_to_bottom_field = 3;
    s2.num_ref_frames_in_pic_order_cnt_cycle = 3;
    s2.offset_for_ref_frame = vec![2, -1, 4];
    s2.max_num_ref_frames = 3;
    s2.frame_mbs_only_flag = false;
    s2.pic_height_in_map_units_minus1 = 0;
    s2.frame_cropping_flag = true;
    s2.frame_crop_left_offset = 1;
    s2.frame_crop_right_offset = 2;
    s2.frame_crop_top_offset = 0;
    s2.frame_crop_bottom_offset = 3;
    let mut p2 = base_pps();
    p2.pic_scaling_matrix_present_flag = true;
    p2.pic_scaling_lists = scaling_lists(6);
    p2.bottom_field_pic_order_in_frame_present_flag = true;
    p2.chroma_qp_index_offset = -1;
    p2.second_chroma_qp_index_offset = -1;
    let mut h2 = idr_header();
    h2.delta_pic_order_cnt = [-3, 2];
    h2.slice_qp_delta = -2;
    h2.disable_deblocking_filter_idc = 1;

    // Monochrome High, POC type 1 with delta_pic_order_always_zero_flag, gaps allowed;
    // PPS with redundant_pic_cnt and constrained intra, without the 8x8 fields.
    let mut s3 = base_sps();
    s3.chroma_format_idc = ChromaFormat::Monochrome;
    s3.pic_order_cnt_type = 1;
    s3.log2_max_pic_order_cnt_lsb_minus4 = 0;
    s3.delta_pic_order_always_zero_flag = true;
    s3.offset_for_non_ref_pic = 7;
    s3.gaps_in_frame_num_value_allowed_flag = true;
    s3.vui_parameters_present_flag = true;
    s3.vui_parameters = Some(VuiParameters::default());
    let mut p3 = base_pps();
    p3.redundant_pic_cnt_present_flag = true;
    p3.constrained_intra_pred_flag = true;
    p3.deblocking_filter_control_present_flag = false;
    p3.pic_init_qs_minus26 = 5;
    let mut h3 = idr_header();
    h3.slice_qp_delta = 1;

    vec![
        ("synth_hrd_scaling_420", s1, p1, h1),
        ("synth_scaling_444_poc1", s2, p2, h2),
        ("synth_mono_poc1_redundant", s3, p3, h3),
    ]
}

/// The stream of one synthetic case: its SPS, PPS and IDR slice (the header, then a few bits of
/// slice data and the trailing bits).
fn synthetic_stream(sps: &Sps, pps: &Pps, h: &SliceHeader) -> Vec<u8> {
    let mut ws = W::new();
    write_sps(&mut ws, 3, sps);
    let mut wp = W::new();
    write_pps(&mut wp, 3, pps, sps.chroma_format_idc);
    let mut wh = W::new();
    write_slice_header(&mut wh, 3, NalUnitType::IdrSlice, sps, pps, h);
    wh.u("slice_data", 16, 0xa5c3);
    wh.trailing_bits();
    annex_b(&[ws.bytes(), wp.bytes(), wh.bytes()])
}

/// Writes the synthetic streams to `$AVC_SYNTH_DIR/<name>.h264` for FFmpeg.
#[test]
#[ignore = "fixture generator: AVC_SYNTH_DIR=dir"]
fn dump() {
    let dir = std::env::var("AVC_SYNTH_DIR").expect("AVC_SYNTH_DIR");
    for (name, sps, pps, h) in synthetic() {
        std::fs::write(
            format!("{dir}/{name}.h264"),
            synthetic_stream(&sps, &pps, &h),
        )
        .unwrap();
    }
}

/// The synthetic streams through `parse_avc` against FFmpeg like the clips, and their parsed
/// SPS / PPS / slice header equal to the ones written.
#[test]
fn synthetic_streams_match_ffmpeg_trace() {
    let blocks = read_trace_fixture(SYNTHETIC_TRACE);
    for (name, sps, pps, h) in synthetic() {
        let data = synthetic_stream(&sps, &pps, &h);
        let mine: Vec<_> = blocks.iter().filter(|b| b.label == name).collect();
        assert_eq!(check_stream(name, &data, &mine), (1, 1, 1), "{name}");
        let stream = parse_avc(&data).unwrap();
        assert_eq!(
            format!("{:?}", stream.sps_map[&0]),
            format!("{sps:?}"),
            "{name}"
        );
        assert_eq!(
            format!("{:?}", stream.pps_map[&0]),
            format!("{pps:?}"),
            "{name}"
        );
        assert_eq!(
            format!("{:?}", stream.slices[0].header),
            format!("{h:?}"),
            "{name}"
        );
    }
    let names: Vec<_> = synthetic().iter().map(|c| c.0).collect();
    assert!(blocks.iter().all(|b| names.contains(&b.label.as_str())));
}
