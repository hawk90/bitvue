//! VPS, SPS, PPS and slice segment headers of every `test_data/hevc_*.hevc` clip against FFmpeg
//! 9.1 `trace_headers`, element by element (#1120).
//!
//! `tests/fixtures/<clip>.trace` is `scripts/hevc_trace_fixture.py <clip>` output. For every
//! header NAL unit the structure `bitvue_hevc` parsed (the parameter sets with `parse_vps` /
//! `parse_sps` / `parse_pps`, the slices as `parse_hevc` returns them) is written back by the
//! test-side writers (`common`, built from FFmpeg's syntax template): the trace must equal
//! FFmpeg's line for line (bit position, element, value), and the bytes must equal the NAL
//! unit's RBSP (for a slice segment header, the RBSP up to the end of byte_alignment()).
//!
//! The header tools no clip has (tiles, dependent slices, long-term pictures, PCM, sub-layer
//! profiles, ...) are in a synthetic stream the writers build (`synthetic_stream`), traced by
//! FFmpeg the same way:
//! `BITVUE_WRITE_HEVC_HEADER_TOOLS=/tmp/h.hevc cargo test -p bitvue-hevc --test
//! ffmpeg_header_oracle_test synthetic`, then `scripts/hevc_trace_fixture.py /tmp/h.hevc >
//! crates/bitvue-hevc/tests/fixtures/hevc_synthetic_header_tools.trace`.
//!
//! `x265_clip_oracle_test.rs` checks a few derived values of some of these clips by hand.

bitvue_test_alloc::install!();

mod common;

use bitvue_hevc::hrd::HrdParameters;
use bitvue_hevc::slice::RefPicListModification;
use bitvue_hevc::vps::SubLayerProfileTierLevel;
use bitvue_hevc::{
    parse_hevc, parse_nal_units, parse_pps, parse_sps, vps::parse_vps, InterRpsPrediction, NalUnit,
    NalUnitType, PcmParameters, PpsRangeExtension, ShortTermRefPicSet, SliceHeader, SliceType,
};
use common::hl::{write_pps, write_slice_header};
use common::{first_trace_difference, read_trace_fixture, write_sps, write_vps, W};
use std::collections::HashMap;

struct Clip {
    name: &'static str,
    data: &'static [u8],
    trace: &'static str,
    /// (VPS, SPS, PPS, slice segment headers) checked.
    counts: [usize; 4],
}

macro_rules! clip {
    ($name:literal, $counts:expr) => {
        Clip {
            name: $name,
            data: include_bytes!(concat!("../../../test_data/", $name, ".hevc")),
            trace: include_str!(concat!("fixtures/", $name, ".trace")),
            counts: $counts,
        }
    };
}

/// Every HEVC clip of `test_data/`. FFmpeg reports errors on two of them, neither in a header:
/// - `hevc_synthetic_pps_multilayer`: "PPS id out of range" / "Skipping invalid undecodable
///   NALU: 34" come from the decoder's probe of the multilayer PPSs; `trace_headers` reads every
///   VPS, SPS, PPS and slice header in full.
/// - `hevc_x265_slices_64x64`: the second slice segment of each picture is a header with no
///   slice data after it, so FFmpeg fails the unit ("Failed to read unit 1") after reading the
///   whole header and byte_alignment(). Those blocks are marked `failed` in the fixture and are
///   compared like the others; they are the last unit of their packet, so no unit goes untraced.
const CLIPS: [Clip; 17] = [
    clip!("hevc_synthetic_pps_multilayer", [1, 1, 3, 3]),
    clip!("hevc_synthetic_scc_headers", [1, 1, 1, 3]),
    clip!("hevc_test", [1, 1, 1, 30]),
    clip!("hevc_x265_cra_poc100_64x32", [1, 1, 1, 104]),
    clip!("hevc_x265_cra_rasl_64x32", [1, 1, 1, 9]),
    clip!("hevc_x265_hrd_vui_64x64", [1, 1, 1, 3]),
    clip!("hevc_x265_radl_64x32", [1, 1, 1, 7]),
    clip!("hevc_x265_scaling_list_64x64", [1, 1, 1, 3]),
    clip!("hevc_x265_skip_corner_lossless_64x64", [1, 1, 1, 8]),
    clip!("hevc_x265_skip_wpp_sao_64x64", [1, 1, 1, 16]),
    clip!("hevc_x265_slices_64x64", [1, 1, 1, 16]),
    clip!("hevc_x265_sps_ext_64x64", [1, 1, 1, 3]),
    clip!("hevc_x265_sps_rps_64x64", [1, 1, 1, 8]),
    clip!("hevc_x265_sps_rps_interpred_64x64", [1, 1, 1, 8]),
    clip!("hevc_x265_vps_hrd_64x64", [1, 1, 1, 3]),
    clip!("hevc_x265_weighted_pred_400_64x64", [1, 1, 1, 12]),
    clip!("hevc_x265_weighted_pred_64x64", [1, 1, 1, 12]),
];

/// A writer that starts with the NAL unit's header.
fn writer(nal: &NalUnit) -> W {
    let mut w = W::new();
    w.nal_header(
        nal.header.nal_unit_type as u8,
        nal.header.nuh_layer_id,
        nal.header.nuh_temporal_id_plus1,
    );
    w
}

fn header_and_payload(nal: &NalUnit) -> Vec<u8> {
    let mut v = writer(nal).bytes();
    v.extend_from_slice(&nal.payload);
    v
}

/// Every header NAL unit of the clip through the parsers, in stream order, against FFmpeg's
/// blocks. Returns the counts checked.
fn check_clip(clip: &Clip) -> [usize; 4] {
    check_stream(clip.name, clip.data, clip.trace)
}

fn check_stream(name: &str, data: &[u8], trace: &str) -> [usize; 4] {
    let stream = parse_hevc(data).unwrap_or_else(|e| panic!("{name}: {e}"));
    let blocks: HashMap<usize, _> = read_trace_fixture(trace)
        .into_iter()
        .map(|b| (b.nal_index, b))
        .collect();
    let slices: HashMap<usize, _> = stream.slices.iter().map(|s| (s.nal_index, s)).collect();
    let mut sps_map = HashMap::new();
    let mut pps_map = HashMap::new();
    let mut counts = [0; 4];
    for (i, nal) in stream.nal_units.iter().enumerate() {
        let ctx = format!("{name} NAL {i}");
        let t = nal.nal_type();
        let kind = match t {
            NalUnitType::VpsNut => 0,
            NalUnitType::SpsNut => 1,
            NalUnitType::PpsNut => 2,
            t if t.is_vcl() => 3,
            _ => {
                assert!(!blocks.contains_key(&i), "{ctx}: FFmpeg block on {t:?}");
                continue;
            }
        };
        let block = blocks
            .get(&i)
            .unwrap_or_else(|| panic!("{ctx}: no FFmpeg block for {t:?}"));
        assert_eq!(block.kind, ["VPS", "SPS", "PPS", "SH"][kind], "{ctx}");
        let mut w = writer(nal);
        match kind {
            0 => write_vps(
                &mut w,
                &parse_vps(&nal.payload).unwrap_or_else(|e| panic!("{ctx}: {e}")),
            ),
            1 => {
                let sps = parse_sps(&nal.payload).unwrap_or_else(|e| panic!("{ctx}: {e}"));
                write_sps(&mut w, &sps);
                sps_map.insert(sps.sps_seq_parameter_set_id, sps);
            }
            2 => {
                let pps = parse_pps(&nal.payload).unwrap_or_else(|e| panic!("{ctx}: {e}"));
                write_pps(&mut w, &pps);
                pps_map.insert(pps.pps_pic_parameter_set_id, pps);
            }
            _ => {
                let slice = slices
                    .get(&i)
                    .unwrap_or_else(|| panic!("{ctx}: parse_hevc dropped the slice"));
                let h = &slice.header;
                let pps = &pps_map[&h.slice_pic_parameter_set_id];
                let sps = &sps_map[&pps.pps_seq_parameter_set_id];
                write_slice_header(&mut w, t, sps, pps, h);
            }
        }
        if let Some(d) = first_trace_difference(&w.log, &block.lines) {
            panic!("{ctx}: {d}");
        }
        if kind == 3 {
            assert!(w.aligned(), "{ctx}");
            let end = w.bytes().len();
            assert_eq!(w.bytes()[2..], nal.payload[..end - 2], "{ctx}");
        } else {
            assert_eq!(w.bytes(), header_and_payload(nal), "{ctx}");
        }
        counts[kind] += 1;
    }
    assert_eq!(counts.iter().sum::<usize>(), blocks.len(), "{name}");
    counts
}

#[test]
fn every_header_matches_ffmpeg_trace_and_rewrites_bit_exact() {
    let mut failures = Vec::new();
    for clip in &CLIPS {
        match std::panic::catch_unwind(|| check_clip(clip)) {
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

fn ep(nal: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut zeros = 0;
    for &b in nal {
        if zeros >= 2 && b <= 3 {
            out.push(3);
            zeros = 0;
        }
        out.push(b);
        zeros = if b == 0 { zeros + 1 } else { 0 };
    }
    out
}

fn sub_layer() -> SubLayerProfileTierLevel {
    SubLayerProfileTierLevel {
        sub_layer_profile_present_flag: true,
        sub_layer_level_present_flag: true,
        sub_layer_profile_space: 0,
        sub_layer_tier_flag: false,
        sub_layer_profile_idc: 1,
        sub_layer_level_idc: 60,
        sub_layer_profile_compatibility_flag: 0x6000_0000,
        sub_layer_progressive_source_flag: true,
        sub_layer_interlaced_source_flag: false,
        sub_layer_non_packed_constraint_flag: false,
        sub_layer_frame_only_constraint_flag: true,
        sub_layer_constraint_flags: 1, // sub_layer_inbld_flag
    }
}

/// A stream with the header tools no `test_data/` clip has, written by the test-side writers
/// from the parameter sets of `hevc_x265_sps_rps_interpred_64x64.hevc` with changes: two
/// sub-layers with sub-layer profiles and levels, two layer sets, CTB 16, PCM, long-term
/// pictures in the SPS and the slice, 2x2 non-uniform tiles with WPP, dependent slice segments,
/// slice_reserved_flag, pic_output_flag, a slice-coded st_ref_pic_set predicted with
/// delta_idx_minus1, ref_pic_lists_modification of both lists, slice header extension bytes,
/// pps_range_extension() with a chroma QP offset list and pps_extension_data_flag bits. Each
/// slice segment header is followed by two bytes of filler as slice data.
fn synthetic_stream() -> Vec<u8> {
    let units = parse_nal_units(include_bytes!(
        "../../../test_data/hevc_x265_sps_rps_interpred_64x64.hevc"
    ))
    .unwrap();
    let find = |t| units.iter().find(|n| n.nal_type() == t).unwrap();
    let mut vps = parse_vps(&find(NalUnitType::VpsNut).payload).unwrap();
    let mut sps = parse_sps(&find(NalUnitType::SpsNut).payload).unwrap();
    let mut pps = parse_pps(&find(NalUnitType::PpsNut).payload).unwrap();

    // VPS: two sub-layers with sub-layer profiles, two layer sets, timing + 2 HRDs.
    vps.vps_max_sub_layers_minus1 = 1;
    vps.vps_temporal_id_nesting_flag = true;
    vps.profile_tier_level.sub_layer_profile_tier_level = vec![sub_layer()];
    vps.vps_sub_layer_ordering_info_present_flag = true;
    vps.vps_max_dec_pic_buffering_minus1 = vec![5, 6];
    vps.vps_max_num_reorder_pics = vec![1, 2];
    vps.vps_max_latency_increase_plus1 = vec![0, 3];
    vps.vps_max_layer_id = 0;
    vps.vps_num_layer_sets_minus1 = 1;
    vps.layer_id_included_flag = vec![vec![true]];
    vps.vps_extension_flag = false;

    // SPS: two sub-layers, CTB 16 (4x4 CTBs), PCM, long-term pictures, sub-layer PTL.
    sps.sps_max_sub_layers_minus1 = 1;
    sps.sps_temporal_id_nesting_flag = true;
    sps.profile_tier_level.sub_layers = vec![sub_layer()];
    sps.sps_sub_layer_ordering_info_present_flag = true;
    sps.sps_max_dec_pic_buffering_minus1 = vec![5, 6];
    sps.sps_max_num_reorder_pics = vec![1, 2];
    sps.sps_max_latency_increase_plus1 = vec![0, 3];
    sps.log2_min_luma_coding_block_size_minus3 = 0;
    sps.log2_diff_max_min_luma_coding_block_size = 1;
    sps.log2_min_luma_transform_block_size_minus2 = 0;
    sps.log2_diff_max_min_luma_transform_block_size = 2;
    sps.max_transform_hierarchy_depth_inter = 1;
    sps.max_transform_hierarchy_depth_intra = 2;
    sps.pcm_enabled_flag = true;
    sps.pcm = Some(PcmParameters {
        pcm_sample_bit_depth_luma_minus1: 6,
        pcm_sample_bit_depth_chroma_minus1: 5,
        log2_min_pcm_luma_coding_block_size_minus3: 0,
        log2_diff_max_min_pcm_luma_coding_block_size: 1,
        pcm_loop_filter_disabled_flag: true,
    });
    sps.long_term_ref_pics_present_flag = true;
    sps.num_long_term_ref_pics_sps = 3;
    sps.lt_ref_pic_poc_lsb_sps = vec![5, 17, 200];
    sps.used_by_curr_pic_lt_sps_flag = vec![true, false, true];
    if let Some(v) = sps.vui_parameters.as_mut() {
        if v.hrd_parameters_present_flag {
            let mut h: HrdParameters = v.hrd_parameters.clone().unwrap();
            let s = h.sub_layers[0].clone();
            h.sub_layers = vec![s.clone(), s];
            v.hrd_parameters = Some(h);
        }
    }

    // PPS: 2x2 non-uniform tiles, dependent slices, extra slice header bits, list modification,
    // header extension, range extension and extension data.
    pps.dependent_slice_segments_enabled_flag = true;
    pps.output_flag_present_flag = true;
    pps.num_extra_slice_header_bits = 2;
    pps.cabac_init_present_flag = true;
    pps.num_ref_idx_l0_default_active_minus1 = 1;
    pps.num_ref_idx_l1_default_active_minus1 = 1;
    pps.tiles_enabled_flag = true;
    pps.entropy_coding_sync_enabled_flag = true;
    pps.tile_config = Some(bitvue_hevc::pps::TileConfig {
        num_tile_columns_minus1: 1,
        num_tile_rows_minus1: 1,
        uniform_spacing_flag: false,
        column_width_minus1: vec![0],
        row_height_minus1: vec![2],
    });
    pps.loop_filter_across_tiles_enabled_flag = false;
    pps.lists_modification_present_flag = true;
    pps.slice_segment_header_extension_present_flag = true;
    pps.transform_skip_enabled_flag = true;
    pps.pps_extension_present_flag = true;
    pps.pps_range_extension_flag = true;
    pps.pps_extension_4bits = 0b0101;
    pps.range = Some(PpsRangeExtension {
        log2_max_transform_skip_block_size_minus2: 1,
        cross_component_prediction_enabled_flag: false,
        chroma_qp_offset_list_enabled_flag: true,
        diff_cu_chroma_qp_offset_depth: 1,
        chroma_qp_offset_list_len_minus1: 1,
        cb_qp_offset_list: vec![-3, 4],
        cr_qp_offset_list: vec![5, -12],
        log2_sao_offset_scale_luma: 0,
        log2_sao_offset_scale_chroma: 0,
    });
    pps.chroma_qp_offset_list_enabled_flag = true;
    pps.pps_extension_data_flag = vec![true, false, false, true, true];

    let mut out = Vec::new();
    let mut push = |w: &W| {
        out.extend_from_slice(&[0, 0, 0, 1]);
        out.extend(ep(&w.bytes()));
    };
    let mut w = W::new();
    w.nal_header(32, 0, 1);
    write_vps(&mut w, &vps);
    push(&w);
    let mut w = W::new();
    w.nal_header(33, 0, 1);
    write_sps(&mut w, &sps);
    push(&w);
    let mut w = W::new();
    w.nal_header(34, 0, 1);
    write_pps(&mut w, &pps);
    push(&w);

    let slice = |nut: NalUnitType, tid1: u8, h: &SliceHeader| {
        let mut w = W::new();
        w.nal_header(nut as u8, 0, tid1);
        write_slice_header(&mut w, nut, &sps, &pps, h);
        w.u("data", 16, 0xff80);
        w
    };
    // IDR: an independent segment over tile 0 and a dependent one at CTB 1.
    let idr = SliceHeader {
        first_slice_segment_in_pic_flag: true,
        slice_reserved_flag: vec![true, false],
        slice_type: SliceType::I,
        pic_output_flag: false,
        slice_sao_luma_flag: true,
        slice_sao_chroma_flag: false,
        slice_qp_delta: -2,
        cu_chroma_qp_offset_enabled_flag: true,
        slice_loop_filter_across_slices_enabled_flag: true,
        num_entry_point_offsets: 2,
        offset_len_minus1: 9,
        entry_point_offset_minus1: vec![700, 3],
        slice_segment_header_extension_length: 3,
        slice_segment_header_extension_data_byte: vec![0, 0x81, 0xff],
        ..Default::default()
    };
    let mut ws = vec![(NalUnitType::IdrWRadl, 1, idr.clone())];
    ws.push((
        NalUnitType::IdrWRadl,
        1,
        SliceHeader {
            first_slice_segment_in_pic_flag: false,
            dependent_slice_segment_flag: true,
            slice_segment_address: 1,
            num_entry_point_offsets: 1,
            offset_len_minus1: 0,
            entry_point_offset_minus1: vec![1],
            slice_segment_header_extension_length: 0,
            slice_segment_header_extension_data_byte: vec![],
            ..idr.clone()
        },
    ));
    // B picture: slice-coded RPS predicted from SPS set 3 (delta_idx_minus1 3), long-term
    // pictures from the SPS and coded, list modification in both lists.
    let sets = &sps.st_ref_pic_sets;
    let ref_set = &sets[sets.len() - 4];
    let n = ref_set.num_delta_pocs() + 1;
    let pred = InterRpsPrediction {
        delta_idx_minus1: 3,
        delta_rps_sign: true,
        abs_delta_rps_minus1: 0,
        used_by_curr_pic_flag: (0..n).map(|j| j % 2 == 0).collect(),
        use_delta_flag: (0..n).map(|j| j % 2 == 0 || j == 1).collect(),
    };
    let b = SliceHeader {
        first_slice_segment_in_pic_flag: true,
        slice_reserved_flag: vec![false, true],
        slice_type: SliceType::B,
        pic_output_flag: true,
        slice_pic_order_cnt_lsb: 9,
        short_term_ref_pic_set_sps_flag: false,
        // SPS set 3 is {-3, -4, -6}; deltaRps -1 and use_delta_flag 1, 1, 1, 0 give
        // {-4, -5, -7}, used 1, 0, 1 (7-61). With the two long-term pictures NumPicTotalCurr is
        // 4, so list_entry_lX are 2 bits (FFmpeg's trace agrees).
        st_ref_pic_set: Some(ShortTermRefPicSet {
            inter_ref_pic_set_prediction_flag: true,
            delta_poc_s0: vec![-4, -5, -7],
            used_by_curr_pic_s0: vec![true, false, true],
            prediction: Some(pred),
            ..Default::default()
        }),
        num_long_term_sps: 1,
        num_long_term_pics: 1,
        lt_idx_sps: vec![2],
        poc_lsb_lt: vec![200, 77],
        used_by_curr_pic_lt: vec![true, true],
        delta_poc_msb_present_flag: vec![false, true],
        delta_poc_msb_cycle_lt: vec![0, 4],
        slice_temporal_mvp_enabled_flag: true,
        slice_sao_luma_flag: true,
        slice_sao_chroma_flag: true,
        num_ref_idx_active_override_flag: true,
        num_ref_idx_l0_active_minus1: 2,
        num_ref_idx_l1_active_minus1: 1,
        ref_pic_list_modification: Some(RefPicListModification {
            ref_pic_list_modification_flag_l0: true,
            list_entry_l0: vec![1, 0, 3],
            ref_pic_list_modification_flag_l1: true,
            list_entry_l1: vec![2, 2],
        }),
        mvd_l1_zero_flag: true,
        cabac_init_flag: true,
        collocated_from_l0_flag: false,
        collocated_ref_idx: 1,
        five_minus_max_num_merge_cand: 3,
        slice_qp_delta: 5,
        slice_loop_filter_across_slices_enabled_flag: false,
        num_entry_point_offsets: 0,
        slice_segment_header_extension_length: 1,
        slice_segment_header_extension_data_byte: vec![0x42],
        ..Default::default()
    };
    ws.push((NalUnitType::TrailR, 2, b));
    for (t, tid1, h) in &ws {
        push(&slice(*t, *tid1, h));
    }
    out
}

#[test]
fn synthetic_header_tools_match_ffmpeg_trace_and_rewrite_bit_exact() {
    let data = synthetic_stream();
    if let Some(path) = std::env::var_os("BITVUE_WRITE_HEVC_HEADER_TOOLS") {
        std::fs::write(path, &data).unwrap();
    }
    let counts = check_stream(
        "hevc_synthetic_header_tools",
        &data,
        include_str!("fixtures/hevc_synthetic_header_tools.trace"),
    );
    assert_eq!(counts, [1, 1, 1, 3]);
}
