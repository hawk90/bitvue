//! SPS edge cases (#974): every 7.4.3.4 range at its boundary (the last valid value parses,
//! the next is rejected), conformance requirements on subpictures and alignment bits, the
//! RBSP cut at every byte and every bit flipped, and random valid SPSs round-tripped through
//! the test-side writer.

bitvue_test_alloc::install!();

mod common;

use bitvue_vvc::sps::{
    ChromaFormat, ChromaQpTable, DpbParameters, GeneralTimingHrdParameters, LadfParameters,
    OlsTimingHrdSublayer, RefPicListEntry, RefPicListStruct, SublayerHrdCpb, SubpicLayout,
};
use bitvue_vvc::{parse_nal_units, parse_sps, NalUnitType, Sps};
use common::{base_sps, sps_bytes, write_sps, W};
use proptest::prelude::*;

fn parse(s: &Sps) -> bitvue_vvc::Result<Sps> {
    parse_sps(&sps_bytes(s).1)
}

/// `edit` applied to the base SPS parses when `ok`, and fails with a message naming `element`
/// otherwise.
fn check(edit: impl Fn(&mut Sps), ok: bool, element: &str) {
    let mut s = base_sps();
    edit(&mut s);
    match parse(&s) {
        Ok(_) => assert!(ok, "{element}: accepted"),
        Err(e) => {
            assert!(!ok, "{element}: rejected: {e}");
            assert!(
                e.to_string().contains(element),
                "{element}: wrong error {e}"
            );
        }
    }
}

/// Like [`check`] for a value at the edge: `at(max)` parses, `at(max + 1)` names `element`.
fn edge(element: &str, at: impl Fn(&mut Sps, u32), max: u32) {
    check(|s| at(s, max), true, element);
    check(|s| at(s, max + 1), false, element);
}

#[test]
fn header_ranges() {
    edge(
        "sps_max_sublayers_minus1",
        |s, v| {
            s.sps_max_sublayers_minus1 = v as u8;
            let n = v as usize;
            s.profile_tier_level.ptl_sublayer_level_present_flag = vec![false; n];
            s.profile_tier_level.sublayer_level_idc = vec![16; n + 1];
            s.dpb_parameters = vec![s.dpb_parameters[0]; n + 1];
        },
        6,
    );
    edge(
        "sps_log2_ctu_size_minus5",
        |s, v| s.sps_log2_ctu_size_minus5 = v as u8,
        2,
    );
    edge(
        "sps_bitdepth_minus8",
        |s, v| s.sps_bitdepth_minus8 = v as u8,
        8,
    );
    edge(
        "sps_log2_max_pic_order_cnt_lsb_minus4",
        |s, v| s.sps_log2_max_pic_order_cnt_lsb_minus4 = v as u8,
        12,
    );
    for lsb in [0u8, 12] {
        edge(
            "sps_poc_msb_cycle_len_minus1",
            |s, v| {
                s.sps_log2_max_pic_order_cnt_lsb_minus4 = lsb;
                s.sps_poc_msb_cycle_flag = true;
                s.sps_poc_msb_cycle_len_minus1 = v as u8;
            },
            32 - u32::from(lsb) - 5,
        );
    }
    edge(
        "sps_num_extra_ph_bytes",
        |s, v| {
            s.sps_num_extra_ph_bytes = v as u8;
            s.sps_extra_ph_bit_present_flag = vec![true; 8 * v as usize];
        },
        2,
    );
    edge(
        "sps_num_extra_sh_bytes",
        |s, v| {
            s.sps_num_extra_sh_bytes = v as u8;
            s.sps_extra_sh_bit_present_flag = vec![false; 8 * v as usize];
        },
        2,
    );
}

#[test]
fn picture_size_and_conformance_window() {
    check(
        |s| s.sps_pic_width_max_in_luma_samples = 0,
        false,
        "sps_pic_width_max_in_luma_samples",
    );
    check(
        |s| s.sps_pic_height_max_in_luma_samples = 0,
        false,
        "sps_pic_height_max_in_luma_samples",
    );
    // Max(8, MinCbSizeY) multiples, up to the level-6.3 bound 25332 (A.4.1).
    check(|s| s.sps_pic_width_max_in_luma_samples = 25328, true, "");
    check(
        |s| s.sps_pic_width_max_in_luma_samples = 25336,
        false,
        "sps_pic_width_max_in_luma_samples",
    );
    check(|s| s.sps_pic_height_max_in_luma_samples = 8, true, "");
    check(
        |s| s.sps_pic_height_max_in_luma_samples = 68,
        false,
        "multiple of 8",
    );
    check(
        |s| {
            s.sps_log2_min_luma_coding_block_size_minus2 = 2;
            s.sps_pic_width_max_in_luma_samples = 72;
        },
        false,
        "multiple of 16",
    );
    check(
        |s| {
            s.sps_log2_min_luma_coding_block_size_minus2 = 2;
            s.sps_pic_width_max_in_luma_samples = 80;
        },
        true,
        "",
    );
    // SubWidthC * (left + right) < width: 4:2:0 64 wide allows 31 chroma columns.
    let win = |s: &mut Sps, l: u32, r: u32, t: u32, b: u32| {
        s.sps_conformance_window_flag = true;
        s.sps_conf_win_left_offset = l;
        s.sps_conf_win_right_offset = r;
        s.sps_conf_win_top_offset = t;
        s.sps_conf_win_bottom_offset = b;
    };
    check(|s| win(s, 30, 1, 0, 31), true, "");
    check(|s| win(s, 31, 1, 0, 0), false, "conformance window");
    check(|s| win(s, 0, 0, 16, 16), false, "conformance window");
    // 4:4:4: SubWidthC 1.
    check(
        |s| {
            s.sps_chroma_format_idc = ChromaFormat::Chroma444;
            win(s, 63, 0, 0, 63);
        },
        true,
        "",
    );
    check(
        |s| {
            s.sps_chroma_format_idc = ChromaFormat::Chroma444;
            win(s, 0, 64, 0, 0);
        },
        false,
        "conformance window",
    );
    // u32::MAX offsets do not overflow the check.
    check(
        |s| win(s, u32::MAX - 1, u32::MAX - 1, 0, 0),
        false,
        "conformance window",
    );
}

fn subpics_2x1(s: &mut Sps) {
    s.sps_pic_width_max_in_luma_samples = 128;
    s.sps_subpic_info_present_flag = true;
    s.sps_num_subpics_minus1 = 1;
    s.sps_independent_subpics_flag = true;
    s.subpics = vec![
        SubpicLayout {
            width_minus1: 0,
            height_minus1: 0,
            treated_as_pic_flag: true,
            ..SubpicLayout::default()
        },
        SubpicLayout {
            ctu_top_left_x: 1,
            width_minus1: 0,
            height_minus1: 0,
            treated_as_pic_flag: true,
            ..SubpicLayout::default()
        },
    ];
    s.sps_subpic_id_len_minus1 = 0;
}

#[test]
fn subpicture_conformance() {
    check(subpics_2x1, true, "");
    // More subpictures than CTUs.
    check(
        |s| {
            s.sps_subpic_info_present_flag = true;
            s.sps_num_subpics_minus1 = 1;
            s.subpics = vec![SubpicLayout::default(); 2];
        },
        false,
        "sps_num_subpics_minus1",
    );
    // Not with resolution change.
    check(
        |s| {
            subpics_2x1(s);
            s.sps_ref_pic_resampling_enabled_flag = true;
            s.sps_res_change_in_clvs_allowed_flag = true;
        },
        false,
        "sps_res_change_in_clvs_allowed_flag",
    );
    // The id length must give every subpicture its own id.
    check(
        |s| {
            s.sps_pic_width_max_in_luma_samples = 192;
            s.sps_subpic_info_present_flag = true;
            s.sps_num_subpics_minus1 = 2;
            s.subpics = (0..3)
                .map(|x| SubpicLayout {
                    ctu_top_left_x: x,
                    treated_as_pic_flag: true,
                    ..SubpicLayout::default()
                })
                .collect();
            s.sps_subpic_id_len_minus1 = 0;
        },
        false,
        "sps_subpic_id_len_minus1",
    );
    edge(
        "sps_subpic_id_len_minus1",
        |s, v| {
            subpics_2x1(s);
            s.sps_subpic_id_len_minus1 = v as u8;
        },
        15,
    );
    // Overlap: the second starts inside the first.
    check(
        |s| {
            subpics_2x1(s);
            s.sps_pic_width_max_in_luma_samples = 192;
            s.subpics[0].width_minus1 = 1;
        },
        false,
        "overlaps",
    );
    // Gap: the last subpicture is inferred to reach the right edge, so leave a row out.
    check(
        |s| {
            subpics_2x1(s);
            s.sps_pic_height_max_in_luma_samples = 128;
            s.subpics[0].height_minus1 = 1;
            s.subpics[1].ctu_top_left_y = 1;
        },
        false,
        "in no subpicture",
    );
    // Out of range positions/sizes.
    check(
        |s| {
            subpics_2x1(s);
            s.sps_pic_width_max_in_luma_samples = 192;
            s.subpics[0].width_minus1 = 3;
        },
        false,
        "sps_subpic_width_minus1",
    );
    check(
        |s| {
            subpics_2x1(s);
            s.sps_pic_height_max_in_luma_samples = 192;
            s.subpics[0].height_minus1 = 3;
        },
        false,
        "sps_subpic_height_minus1",
    );
    // Same-size subpictures that do not divide the picture.
    check(
        |s| {
            s.sps_pic_width_max_in_luma_samples = 192;
            s.sps_subpic_info_present_flag = true;
            s.sps_num_subpics_minus1 = 1;
            s.sps_subpic_same_size_flag = true;
            s.subpics = vec![
                SubpicLayout {
                    width_minus1: 1,
                    treated_as_pic_flag: true,
                    ..SubpicLayout::default()
                },
                SubpicLayout {
                    ctu_top_left_x: 2,
                    treated_as_pic_flag: true,
                    ..SubpicLayout::default()
                },
            ];
        },
        false,
        "sps_subpic_same_size_flag",
    );
    // Same-size with the right count but a different number of subpictures signalled.
    check(
        |s| {
            s.sps_pic_width_max_in_luma_samples = 192;
            s.sps_subpic_info_present_flag = true;
            s.sps_num_subpics_minus1 = 1;
            s.sps_subpic_same_size_flag = true;
            s.subpics = vec![
                SubpicLayout {
                    width_minus1: 0,
                    treated_as_pic_flag: true,
                    ..SubpicLayout::default()
                },
                SubpicLayout {
                    ctu_top_left_x: 1,
                    treated_as_pic_flag: true,
                    ..SubpicLayout::default()
                },
            ];
        },
        false,
        "sps_subpic_same_size_flag",
    );
}

/// The SPS requirements the tests above leave out: `dpb_max_num_reorder_pics` non-decreasing
/// over sublayers, same-size subpictures whose height does not divide the picture, and
/// inter-layer reference entries (`sps_video_parameter_set_id` > 0), which are neither short-
/// nor long-term (`NumLtrpEntries` 0).
#[test]
fn sublayer_reorder_same_size_height_and_inter_layer_entries() {
    let two = |s: &mut Sps, a: u8, b: u8| {
        s.sps_max_sublayers_minus1 = 1;
        s.profile_tier_level.ptl_sublayer_level_present_flag = vec![false];
        s.profile_tier_level.sublayer_level_idc = vec![16, 16];
        s.sps_sublayer_dpb_params_flag = true;
        s.dpb_parameters = [a, b]
            .map(|r| DpbParameters {
                dpb_max_dec_pic_buffering_minus1: 3,
                dpb_max_num_reorder_pics: r,
                ..DpbParameters::default()
            })
            .to_vec();
    };
    check(|s| two(s, 1, 2), true, "");
    check(
        |s| two(s, 2, 1),
        false,
        "dpb_parameters of sublayer 1 below",
    );
    // 2x3 CTUs in subpictures of 1x2 CTUs: the width divides, the height does not.
    check(
        |s| {
            s.sps_pic_width_max_in_luma_samples = 128;
            s.sps_pic_height_max_in_luma_samples = 192;
            s.sps_subpic_info_present_flag = true;
            s.sps_num_subpics_minus1 = 1;
            s.sps_subpic_same_size_flag = true;
            s.subpics = (0..2)
                .map(|x| SubpicLayout {
                    ctu_top_left_x: x,
                    height_minus1: 1,
                    treated_as_pic_flag: true,
                    ..SubpicLayout::default()
                })
                .collect();
        },
        false,
        "sps_subpic_same_size_flag",
    );
    let mut s = base_sps();
    s.sps_video_parameter_set_id = 1;
    s.sps_inter_layer_prediction_enabled_flag = true;
    let ilrp = RefPicListEntry {
        inter_layer_ref_pic_flag: true,
        st_ref_pic_flag: true,
        ilrp_idx: Some(2),
        ..RefPicListEntry::default()
    };
    let mut both = s.ref_pic_list_structs[0][0].clone();
    both.num_ref_entries = 2;
    both.entries.push(ilrp);
    s.ref_pic_list_structs = [vec![both.clone()], vec![both]];
    let p = parse(&s).unwrap();
    let rpl = &p.ref_pic_list_structs[0][0];
    assert_eq!(rpl.entries, s.ref_pic_list_structs[0][0].entries);
    assert_eq!(rpl.entries[1].ilrp_idx, Some(2));
    assert_eq!(rpl.num_ltrp_entries(), 0);
}

#[test]
fn dpb_and_partition_ranges() {
    edge(
        "dpb_max_dec_pic_buffering_minus1",
        |s, v| s.dpb_parameters[0].dpb_max_dec_pic_buffering_minus1 = v as u8,
        15,
    );
    edge(
        "dpb_max_num_reorder_pics",
        |s, v| s.dpb_parameters[0].dpb_max_num_reorder_pics = v as u8,
        4,
    );
    check(
        |s| s.dpb_parameters[0].dpb_max_latency_increase_plus1 = u32::MAX - 1,
        true,
        "",
    );
    // Sublayers non-decreasing.
    let two = |s: &mut Sps, a: u8, b: u8| {
        s.sps_max_sublayers_minus1 = 1;
        s.profile_tier_level.ptl_sublayer_level_present_flag = vec![false];
        s.profile_tier_level.sublayer_level_idc = vec![16, 16];
        s.sps_sublayer_dpb_params_flag = true;
        s.dpb_parameters = vec![
            DpbParameters {
                dpb_max_dec_pic_buffering_minus1: a,
                ..DpbParameters::default()
            },
            DpbParameters {
                dpb_max_dec_pic_buffering_minus1: b,
                ..DpbParameters::default()
            },
        ];
    };
    check(|s| two(s, 3, 3), true, "");
    check(|s| two(s, 4, 3), false, "dpb_parameters");
    // CTU 64: MinCbLog2SizeY up to min(CtbLog2SizeY - 2, 4) + 2.
    edge(
        "sps_log2_min_luma_coding_block_size_minus2",
        |s, v| {
            s.sps_log2_min_luma_coding_block_size_minus2 = v as u8;
            s.sps_pic_width_max_in_luma_samples = 64;
        },
        4,
    );
    check(
        |s| {
            s.sps_log2_ctu_size_minus5 = 0;
            s.sps_log2_min_luma_coding_block_size_minus2 = 4;
        },
        false,
        "sps_log2_min_luma_coding_block_size_minus2",
    );
    edge(
        "sps_log2_diff_min_qt_min_cb_intra_slice_luma",
        |s, v| s.partition.sps_log2_diff_min_qt_min_cb_intra_slice_luma = v as u8,
        4,
    );
    edge(
        "sps_max_mtt_hierarchy_depth_intra_slice_luma",
        |s, v| s.dual_tree.max_mtt_hierarchy_depth_intra_slice_luma = v as u8,
        8,
    );
    edge(
        "sps_log2_diff_max_bt_min_qt_intra_slice_luma",
        |s, v| {
            s.dual_tree.max_mtt_hierarchy_depth_intra_slice_luma = 1;
            s.partition.sps_log2_diff_max_bt_min_qt_intra_slice_luma = v as u8;
        },
        4,
    );
    edge(
        "sps_log2_diff_max_tt_min_qt_intra_slice_luma",
        |s, v| {
            s.dual_tree.max_mtt_hierarchy_depth_intra_slice_luma = 1;
            s.partition.sps_log2_diff_max_tt_min_qt_intra_slice_luma = v as u8;
        },
        4,
    );
    let dual = |s: &mut Sps| {
        s.dual_tree.qtbtt_dual_tree_intra_flag = true;
        s.dual_tree.max_mtt_hierarchy_depth_intra_slice_chroma = 1;
    };
    edge(
        "sps_log2_diff_min_qt_min_cb_intra_slice_chroma",
        |s, v| {
            dual(s);
            s.dual_tree.max_mtt_hierarchy_depth_intra_slice_chroma = 0;
            s.partition.sps_log2_diff_min_qt_min_cb_intra_slice_chroma = v as u8;
        },
        4,
    );
    edge(
        "sps_max_mtt_hierarchy_depth_intra_slice_chroma",
        |s, v| {
            dual(s);
            s.dual_tree.max_mtt_hierarchy_depth_intra_slice_chroma = v as u8;
        },
        8,
    );
    edge(
        "sps_log2_diff_max_bt_min_qt_intra_slice_chroma",
        |s, v| {
            dual(s);
            s.partition.sps_log2_diff_max_bt_min_qt_intra_slice_chroma = v as u8;
        },
        4,
    );
    edge(
        "sps_log2_diff_max_tt_min_qt_intra_slice_chroma",
        |s, v| {
            dual(s);
            s.partition.sps_log2_diff_max_tt_min_qt_intra_slice_chroma = v as u8;
        },
        4,
    );
    edge(
        "sps_log2_diff_min_qt_min_cb_inter_slice",
        |s, v| s.partition.sps_log2_diff_min_qt_min_cb_inter_slice = v as u8,
        4,
    );
    edge(
        "sps_max_mtt_hierarchy_depth_inter_slice",
        |s, v| s.dual_tree.max_mtt_hierarchy_depth_inter_slice = v as u8,
        8,
    );
    edge(
        "sps_log2_diff_max_bt_min_qt_inter_slice",
        |s, v| {
            s.dual_tree.max_mtt_hierarchy_depth_inter_slice = 1;
            s.partition.sps_log2_diff_max_bt_min_qt_inter_slice = v as u8;
        },
        4,
    );
    edge(
        "sps_log2_diff_max_tt_min_qt_inter_slice",
        |s, v| {
            s.dual_tree.max_mtt_hierarchy_depth_inter_slice = 1;
            s.partition.sps_log2_diff_max_tt_min_qt_inter_slice = v as u8;
        },
        4,
    );
    // CTU 128: the TT bound stops at 6 (64x64) while BT may reach 7.
    edge(
        "sps_log2_diff_max_tt_min_qt_intra_slice_luma",
        |s, v| {
            s.sps_log2_ctu_size_minus5 = 2;
            s.dual_tree.max_mtt_hierarchy_depth_intra_slice_luma = 1;
            s.partition.sps_log2_diff_max_tt_min_qt_intra_slice_luma = v as u8;
        },
        4,
    );
    edge(
        "sps_log2_diff_max_bt_min_qt_intra_slice_luma",
        |s, v| {
            s.sps_log2_ctu_size_minus5 = 2;
            s.dual_tree.max_mtt_hierarchy_depth_intra_slice_luma = 1;
            s.partition.sps_log2_diff_max_bt_min_qt_intra_slice_luma = v as u8;
        },
        5,
    );
}

/// The four partition constraint values of group `g` (0 intra luma, 1 intra chroma, 2 inter):
/// `log2_diff_min_qt_min_cb`, `max_mtt_hierarchy_depth`, `log2_diff_max_bt_min_qt`,
/// `log2_diff_max_tt_min_qt`.
fn partition_group(s: &mut Sps, g: usize) -> [&mut u8; 4] {
    let (p, d) = (&mut s.partition, &mut s.dual_tree);
    match g {
        0 => [
            &mut p.sps_log2_diff_min_qt_min_cb_intra_slice_luma,
            &mut d.max_mtt_hierarchy_depth_intra_slice_luma,
            &mut p.sps_log2_diff_max_bt_min_qt_intra_slice_luma,
            &mut p.sps_log2_diff_max_tt_min_qt_intra_slice_luma,
        ],
        1 => [
            &mut p.sps_log2_diff_min_qt_min_cb_intra_slice_chroma,
            &mut d.max_mtt_hierarchy_depth_intra_slice_chroma,
            &mut p.sps_log2_diff_max_bt_min_qt_intra_slice_chroma,
            &mut p.sps_log2_diff_max_tt_min_qt_intra_slice_chroma,
        ],
        _ => [
            &mut p.sps_log2_diff_min_qt_min_cb_inter_slice,
            &mut d.max_mtt_hierarchy_depth_inter_slice,
            &mut p.sps_log2_diff_max_bt_min_qt_inter_slice,
            &mut p.sps_log2_diff_max_tt_min_qt_inter_slice,
        ],
    }
}

/// CTU 128 (CtbLog2SizeY 7, MinCbLog2SizeY 2), where Min(6, CtbLog2SizeY) is not CtbLog2SizeY,
/// for each SPS group (7.4.3.4): MinQtLog2 up to 6 (qt 4), the depth up to 2 * (7 - 2) = 10,
/// the TT size up to 6 and the BT size up to 7 for luma and inter but 6 for chroma.
#[test]
fn partition_bounds_at_ctu_128() {
    let groups = [
        ("intra_slice_luma", 5),
        ("intra_slice_chroma", 4),
        ("inter_slice", 5),
    ];
    for (g, (kind, bt_max)) in groups.into_iter().enumerate() {
        let set = move |s: &mut Sps, field: usize, mtt: u8, v: u32| {
            s.sps_log2_ctu_size_minus5 = 2;
            s.sps_log2_min_luma_coding_block_size_minus2 = 0;
            if g == 1 {
                s.dual_tree.qtbtt_dual_tree_intra_flag = true;
            }
            let f = partition_group(s, g);
            *f[0] = 0;
            *f[1] = mtt;
            *f[2] = 0;
            *f[3] = 0;
            *partition_group(s, g)[field] = v as u8;
        };
        edge(
            &format!("sps_log2_diff_min_qt_min_cb_{kind}"),
            |s, v| set(s, 0, 0, v),
            4,
        );
        edge(
            &format!("sps_max_mtt_hierarchy_depth_{kind}"),
            |s, v| set(s, 1, 0, v),
            10,
        );
        edge(
            &format!("sps_log2_diff_max_bt_min_qt_{kind}"),
            |s, v| set(s, 2, 1, v),
            bt_max,
        );
        edge(
            &format!("sps_log2_diff_max_tt_min_qt_{kind}"),
            |s, v| set(s, 3, 1, v),
            4,
        );
    }
}

#[test]
fn tool_ranges() {
    edge(
        "sps_log2_transform_skip_max_size_minus2",
        |s, v| {
            s.sps_transform_skip_enabled_flag = true;
            s.sps_log2_transform_skip_max_size_minus2 = v as u8;
        },
        3,
    );
    // QP table: start -26 - QpBdOffset (10-bit: -38) .. 36, points up to 36 - start.
    let table = |s: &mut Sps, start: i32, points: u32| {
        s.chroma_qp_tables = vec![ChromaQpTable {
            qp_table_start_minus26: start,
            num_points_in_qp_table_minus1: points,
            delta_qp_in_val_minus1: vec![0; points as usize + 1],
            delta_qp_diff_val: vec![0; points as usize + 1],
        }];
    };
    check(|s| table(s, -38, 0), true, "");
    check(|s| table(s, -39, 0), false, "sps_qp_table_start_minus26");
    check(|s| table(s, 37, 0), false, "sps_qp_table_start_minus26");
    edge(
        "sps_num_points_in_qp_table_minus1",
        |s, v| table(s, 30, v),
        6,
    );
    check(
        |s| {
            table(s, 0, 0);
            s.chroma_qp_tables[0].delta_qp_in_val_minus1[0] = 256;
        },
        false,
        "sps_delta_qp_in_val_minus1",
    );
    edge(
        "sps_num_ref_pic_lists",
        |s, v| {
            s.sps_num_ref_pic_lists = [v as u8; 2];
            s.ref_pic_list_structs[0] = vec![s.ref_pic_list_structs[0][0].clone(); v as usize];
        },
        64,
    );
    edge(
        "num_ref_entries",
        |s, v| {
            s.ref_pic_list_structs[0][0] = RefPicListStruct {
                num_ref_entries: v,
                ltrp_in_header_flag: false,
                entries: vec![
                    RefPicListEntry {
                        st_ref_pic_flag: true,
                        ..RefPicListEntry::default()
                    };
                    v as usize
                ],
            };
        },
        29,
    );
    edge(
        "abs_delta_poc_st",
        |s, v| s.ref_pic_list_structs[0][0].entries[0].abs_delta_poc_st = v,
        32767,
    );
    edge(
        "sps_six_minus_max_num_merge_cand",
        |s, v| s.sps_six_minus_max_num_merge_cand = v as u8,
        5,
    );
    for sbtmvp in [false, true] {
        edge(
            "sps_five_minus_max_num_subblock_merge_cand",
            |s, v| {
                s.sps_sbtmvp_enabled_flag = sbtmvp;
                s.sps_affine_enabled_flag = true;
                s.sps_five_minus_max_num_subblock_merge_cand = v as u8;
            },
            5 - u32::from(sbtmvp),
        );
    }
    edge(
        "sps_max_num_merge_cand_minus_max_num_gpm_cand",
        |s, v| {
            s.sps_six_minus_max_num_merge_cand = 2;
            s.sps_gpm_enabled_flag = true;
            s.sps_max_num_merge_cand_minus_max_num_gpm_cand = v as u8;
        },
        2,
    );
    edge(
        "sps_log2_parallel_merge_level_minus2",
        |s, v| s.sps_log2_parallel_merge_level_minus2 = v as u8,
        4,
    );
    edge(
        "sps_min_qp_prime_ts",
        |s, v| {
            s.sps_palette_enabled_flag = true;
            s.sps_min_qp_prime_ts = v as u8;
        },
        8,
    );
    edge(
        "sps_six_minus_max_num_ibc_merge_cand",
        |s, v| {
            s.sps_ibc_enabled_flag = true;
            s.sps_six_minus_max_num_ibc_merge_cand = v as u8;
        },
        5,
    );
    let ladf = |s: &mut Sps, lowest: i32, off: i32, th: u32| {
        s.sps_ladf_enabled_flag = true;
        s.ladf = Some(LadfParameters {
            sps_num_ladf_intervals_minus2: 0,
            sps_ladf_lowest_interval_qp_offset: lowest,
            sps_ladf_qp_offset: vec![off],
            sps_ladf_delta_threshold_minus1: vec![th],
        });
    };
    check(|s| ladf(s, -63, 63, (2 << 10) - 3), true, "");
    check(
        |s| ladf(s, -64, 0, 0),
        false,
        "sps_ladf_lowest_interval_qp_offset",
    );
    check(|s| ladf(s, 0, 64, 0), false, "sps_ladf_qp_offset");
    check(
        |s| ladf(s, 0, 0, (2 << 10) - 2),
        false,
        "sps_ladf_delta_threshold_minus1",
    );
    // Virtual boundaries: at most 3, none in a dimension of at most 8, positions below
    // Ceil(size / 8) - 1, not with resolution change.
    let vb = |s: &mut Sps, x: Vec<u32>, y: Vec<u32>| {
        s.sps_virtual_boundaries_enabled_flag = true;
        s.sps_virtual_boundaries_present_flag = true;
        s.sps_virtual_boundary_pos_x_minus1 = x;
        s.sps_virtual_boundary_pos_y_minus1 = y;
    };
    check(|s| vb(s, vec![6, 6, 6], vec![0]), true, "");
    check(
        |s| vb(s, vec![0; 4], vec![]),
        false,
        "sps_num_virtual_boundaries",
    );
    check(
        |s| vb(s, vec![7], vec![]),
        false,
        "sps_virtual_boundary_pos_minus1",
    );
    check(
        |s| {
            s.sps_pic_height_max_in_luma_samples = 8;
            vb(s, vec![], vec![0]);
        },
        false,
        "sps_num_virtual_boundaries",
    );
    check(
        |s| {
            vb(s, vec![0], vec![]);
            s.sps_ref_pic_resampling_enabled_flag = true;
            s.sps_res_change_in_clvs_allowed_flag = true;
        },
        false,
        "sps_res_change_in_clvs_allowed_flag",
    );
    // Range extension only above 10 bits.
    check(
        |s| {
            s.sps_extension_flag = true;
            s.sps_range_extension_flag = true;
        },
        false,
        "sps_range_extension_flag",
    );
    check(
        |s| {
            s.sps_bitdepth_minus8 = 3;
            s.sps_extension_flag = true;
            s.sps_range_extension_flag = true;
        },
        true,
        "",
    );
}

fn hrd(s: &mut Sps, tick: u32, scale: u32, cpb_cnt: u32, duration: u32) {
    s.sps_timing_hrd_params_present_flag = true;
    s.general_timing_hrd_parameters = Some(GeneralTimingHrdParameters {
        num_units_in_tick: tick,
        time_scale: scale,
        general_nal_hrd_params_present_flag: true,
        hrd_cpb_cnt_minus1: cpb_cnt,
        ..GeneralTimingHrdParameters::default()
    });
    s.ols_timing_hrd_parameters = vec![OlsTimingHrdSublayer {
        sublayer: 0,
        fixed_pic_rate_general_flag: true,
        fixed_pic_rate_within_cvs_flag: true,
        elemental_duration_in_tc_minus1: duration,
        nal: vec![SublayerHrdCpb::default(); cpb_cnt as usize + 1],
        ..OlsTimingHrdSublayer::default()
    }];
}

#[test]
fn hrd_and_vui_ranges() {
    check(|s| hrd(s, 1, u32::MAX, 31, 2047), true, "");
    check(|s| hrd(s, 0, 1, 0, 0), false, "num_units_in_tick");
    check(|s| hrd(s, 1, 0, 0, 0), false, "time_scale");
    check(|s| hrd(s, 1, 1, 32, 0), false, "hrd_cpb_cnt_minus1");
    check(
        |s| hrd(s, 1, 1, 0, 2048),
        false,
        "elemental_duration_in_tc_minus1",
    );
    // low_delay_hrd_flag: only with one CPB and no fixed rate.
    check(
        |s| {
            hrd(s, 1, 1, 0, 0);
            s.ols_timing_hrd_parameters[0].fixed_pic_rate_general_flag = false;
            s.ols_timing_hrd_parameters[0].fixed_pic_rate_within_cvs_flag = false;
            s.ols_timing_hrd_parameters[0].low_delay_hrd_flag = true;
        },
        true,
        "",
    );
    let p = {
        let mut s = base_sps();
        hrd(&mut s, 1, 1, 0, 0);
        s.ols_timing_hrd_parameters[0].fixed_pic_rate_general_flag = false;
        s.ols_timing_hrd_parameters[0].fixed_pic_rate_within_cvs_flag = false;
        s.ols_timing_hrd_parameters[0].low_delay_hrd_flag = true;
        parse(&s).unwrap()
    };
    assert!(p.ols_timing_hrd_parameters[0].low_delay_hrd_flag);
    assert!(!p.ols_timing_hrd_parameters[0].fixed_pic_rate_within_cvs_flag);
    // VUI: 5 flag bits + chroma_loc flag + overscan + colour = 8 bits, 1 byte payload.
    let vui = |s: &mut Sps, size_minus1: u16| {
        s.sps_vui_parameters_present_flag = true;
        s.sps_vui_payload_size_minus1 = size_minus1;
    };
    check(|s| vui(s, 0), true, "");
    check(|s| vui(s, 1023), true, "");
    check(|s| vui(s, 1024), false, "sps_vui_payload_size_minus1");
    check(
        |s| {
            vui(s, 0);
            s.vui.vui_colour_description_present_flag = true;
        },
        false,
        "more than the 1-byte vui_payload",
    );
    edge(
        "vui_chroma_sample_loc_type_frame",
        |s, v| {
            vui(s, 1);
            s.vui.vui_progressive_source_flag = true;
            s.vui.vui_chroma_loc_info_present_flag = true;
            s.vui.vui_chroma_sample_loc_type_frame = v;
        },
        6,
    );
}

/// Bits of an SPS for raw edits: the RBSP without the trailing bits, as a bit vector.
fn bits_before_trailing(s: &Sps) -> Vec<bool> {
    let mut w = W::new();
    write_sps(&mut w, s);
    let stop = w
        .log
        .iter()
        .rposition(|(_, n, _)| n == "rbsp_stop_one_bit")
        .unwrap();
    w.bits.truncate(w.log[stop].0 as usize);
    w.bits.split_off(16)
}

fn rbsp_from_bits(mut bits: Vec<bool>) -> Vec<u8> {
    bits.push(true);
    while !bits.len().is_multiple_of(8) {
        bits.push(false);
    }
    let mut w = W::new();
    w.bits = bits;
    w.bytes()
}

#[test]
fn alignment_trailing_and_extension_bits() {
    // gci_alignment_zero_bit: base SPS has gci_present_flag 0 at bit 34 then 5 alignment bits.
    let mut s = base_sps();
    let good = bits_before_trailing(&s);
    for i in 35..40 {
        let mut bad = good.clone();
        bad[i] = true;
        let e = parse_sps(&rbsp_from_bits(bad)).unwrap_err().to_string();
        assert!(e.contains("gci_alignment_zero_bit"), "bit {i}: {e}");
    }
    // An extra bit before the trailing bits: the syntax ends before the stop bit.
    let mut extra = good.clone();
    extra.push(false);
    let e = parse_sps(&rbsp_from_bits(extra)).unwrap_err().to_string();
    assert!(e.contains("rbsp_stop_one_bit"), "{e}");
    // A missing last bit.
    let mut short = good.clone();
    short.pop();
    assert!(parse_sps(&rbsp_from_bits(short)).is_err());
    // All zero: no stop bit.
    assert!(parse_sps(&[0u8; 64]).is_err());
    // Trailing zero bytes after the RBSP (trailing_zero_8bits) are fine.
    let mut padded = rbsp_from_bits(good.clone());
    padded.extend([0, 0, 0]);
    assert!(parse_sps(&padded).is_ok());
    // sps_extension_7bits != 0: sps_extension_data_flag bits up to the stop bit are skipped.
    s.sps_extension_flag = true;
    s.sps_extension_7bits = 1;
    let mut ext = bits_before_trailing(&s);
    ext.extend([true, false, true, true, false, false, false, true, true]);
    let p = parse_sps(&rbsp_from_bits(ext)).unwrap();
    assert_eq!(p.sps_extension_7bits, 1);
    assert!(!p.sps_range_extension_flag);
    // A VUI payload with no vui_payload_bit_equal_to_one after vui_parameters().
    let mut s = base_sps();
    s.sps_vui_parameters_present_flag = true;
    s.sps_vui_payload_size_minus1 = 1;
    let mut w = W::new();
    write_sps(&mut w, &s);
    let one = w
        .log
        .iter()
        .find(|(_, n, _)| n == "vui_payload_bit_equal_to_one")
        .unwrap()
        .0 as usize;
    let mut bits = w.bits.clone();
    bits[one] = false;
    let mut w2 = W::new();
    w2.bits = bits;
    let e = parse_sps(&w2.bytes()[2..]).unwrap_err().to_string();
    assert!(e.contains("vui_payload_bit_equal_to_one"), "{e}");
    // The VUI payload running past the end of the SPS.
    let mut s = base_sps();
    s.sps_vui_parameters_present_flag = true;
    s.sps_vui_payload_size_minus1 = 40;
    let mut w = W::new();
    write_sps(&mut w, &s);
    let vui_start = w
        .log
        .iter()
        .find(|(_, n, _)| n == "vui_progressive_source_flag")
        .unwrap()
        .0 as usize;
    let mut bits = w.bits[16..vui_start + 8].to_vec();
    bits.truncate(bits.len());
    assert!(parse_sps(&rbsp_from_bits(bits)).is_err());
}

fn all_spss() -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    for (name, data) in [
        (
            "cra_rasl",
            &include_bytes!("../../../test_data/vvc_vvenc_64x64_cra_rasl.266")[..],
        ),
        (
            "lowdelay",
            &include_bytes!("../../../test_data/vvc_vvenc_64x64_lowdelay.266")[..],
        ),
        (
            "mono8",
            &include_bytes!("../../../test_data/vvc_vvenc_64x64_mono8_ctu32_lmcs.266")[..],
        ),
        (
            "tiles",
            &include_bytes!("../../../test_data/vvc_vvenc_128x64_tiles_wpp.266")[..],
        ),
        (
            "confwin",
            &include_bytes!("../../../test_data/vvc_vvenc_70x38_confwin_hrd_vui_ctu128.266")[..],
        ),
    ] {
        let n = parse_nal_units(data).unwrap();
        let sps = n
            .iter()
            .find(|n| n.nal_type() == NalUnitType::SpsNut)
            .unwrap();
        out.push((name.to_string(), sps.payload.clone()));
    }
    let mut s = base_sps();
    s.sps_vui_parameters_present_flag = true;
    s.sps_vui_payload_size_minus1 = 3;
    hrd(&mut s, 1, 1, 2, 7);
    out.push(("base+hrd+vui".to_string(), sps_bytes(&s).1));
    out
}

/// Cut at every byte: only the whole RBSP parses (the trailing-bit check), nothing panics.
#[test]
fn truncated_at_every_byte() {
    for (name, rbsp) in all_spss() {
        assert!(parse_sps(&rbsp).is_ok(), "{name}");
        for cut in 0..rbsp.len() {
            assert!(parse_sps(&rbsp[..cut]).is_err(), "{name} cut at {cut}");
        }
    }
}

/// Every single-bit flip: no panic; a flip that still parses gives an SPS that writes back to
/// exactly the flipped bytes (every bit is accounted for), except a flip of a bit decoders
/// ignore (`ptl_reserved_zero_bit`, the GCI reserved bits), which writes back the original.
#[test]
fn every_bit_flipped() {
    let trimmed = |v: &[u8]| {
        let end = v.iter().rposition(|b| *b != 0).map_or(0, |i| i + 1);
        v[..end].to_vec()
    };
    for (name, rbsp) in all_spss() {
        let mut w = W::new();
        write_sps(&mut w, &parse_sps(&rbsp).unwrap());
        let field_at = |log: &[common::TraceLine], bit: usize| -> String {
            let pos = bit as u64 + 16;
            let i = log.iter().rposition(|(p, _, _)| *p <= pos).unwrap();
            log[i].1.clone()
        };
        let mut parsed = 0;
        for bit in 0..rbsp.len() * 8 {
            let mut m = rbsp.clone();
            m[bit / 8] ^= 0x80 >> (bit % 8);
            let Ok(s) = parse_sps(&m) else { continue };
            parsed += 1;
            let mut w2 = W::new();
            write_sps(&mut w2, &s);
            let again = w2.bytes()[2..].to_vec();
            let Some(diff) = (0..m.len() * 8).find(|i| {
                again.get(i / 8).map_or(0, |b| b >> (7 - i % 8) & 1) != m[i / 8] >> (7 - i % 8) & 1
            }) else {
                continue;
            };
            let field = field_at(&w2.log, diff);
            if field.contains("reserved") {
                // A bit decoders ignore: written back as the original.
                assert_eq!(
                    trimmed(&again),
                    trimmed(&rbsp),
                    "{name} bit {bit} ({field})"
                );
            } else {
                // Data the parser skips without keeping (sps_extension_data_flag after
                // sps_extension_7bits, vui_reserved_payload_extension_data): the rewrite ends
                // there.
                let skipped = (field == "rbsp_stop_one_bit" || field == "rbsp_alignment_zero_bit")
                    && s.sps_extension_7bits != 0
                    || field == "vui_payload_bit_equal_to_one"
                    || field == "vui_payload_bit_equal_to_zero";
                assert!(
                    skipped,
                    "{name} bit {bit}: rewrite differs at bit {diff} ({field})"
                );
            }
        }
        assert!(parsed > 0, "{name}");
    }
}

/// Mutation guard: the pre-#974 parser stopped after `ptl_multilayer_enabled_flag`, so a real
/// SPS's bit depth and size came from the GCI bits. A parse that skips the GCI and sub-profile
/// fields would not reach the trailing bits.
#[test]
fn issue_974_values_on_real_clips() {
    let lowdelay = include_bytes!("../../../test_data/vvc_vvenc_64x64_lowdelay.266");
    let n = parse_nal_units(lowdelay).unwrap();
    let s = parse_sps(&n[0].payload).unwrap();
    assert_eq!(
        (
            s.sps_pic_width_max_in_luma_samples,
            s.sps_pic_height_max_in_luma_samples
        ),
        (64, 64)
    );
    assert_eq!(s.bit_depth(), 10);
    assert_eq!(s.profile_tier_level.general_level_idc, 16);
    assert_eq!(s.sps_num_ref_pic_lists, [25, 25]);
    assert!(s.sps_dmvr_control_present_in_ph_flag);
}

/// A small PRNG for building random valid SPSs.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: u64) -> u64 {
        if n == 0 {
            0
        } else {
            self.next() % n
        }
    }
    fn flag(&mut self) -> bool {
        self.next() & 1 == 1
    }
    fn upto(&mut self, max: u32) -> u32 {
        self.below(u64::from(max) + 1) as u32
    }
}

/// A random SPS within every 7.4.3.4 range (subpictures as columns of whole CTUs).
fn random_sps(seed: u64) -> Sps {
    let mut r = Rng(seed | 1);
    let mut s = base_sps();
    s.sps_seq_parameter_set_id = r.below(16) as u8;
    s.sps_chroma_format_idc = ChromaFormat::from_idc(r.below(4) as u8);
    let chroma = s.sps_chroma_format_idc != ChromaFormat::Monochrome;
    s.sps_log2_ctu_size_minus5 = r.below(3) as u8;
    let ctb_log2 = u32::from(s.sps_log2_ctu_size_minus5) + 5;
    s.sps_max_sublayers_minus1 = r.below(7) as u8;
    let ns = usize::from(s.sps_max_sublayers_minus1);
    s.sps_ptl_dpb_hrd_params_present_flag = r.flag();
    let ptl = &mut s.profile_tier_level;
    ptl.general_level_idc = r.below(256) as u8;
    let present: Vec<bool> = (0..ns).map(|_| r.flag()).collect();
    let mut level = vec![0u8; ns + 1];
    level[ns] = ptl.general_level_idc;
    for i in (0..ns).rev() {
        level[i] = if present[i] {
            r.below(256) as u8
        } else {
            level[i + 1]
        };
    }
    ptl.ptl_sublayer_level_present_flag = present;
    ptl.sublayer_level_idc = level;
    let g = &mut ptl.general_constraints_info;
    g.gci_present_flag = r.flag();
    if g.gci_present_flag {
        g.gci_sixteen_minus_max_bitdepth_constraint_idc = r.below(9) as u8;
        g.gci_three_minus_max_log2_ctu_size_constraint_idc = r.below(4) as u8;
        g.gci_num_additional_bits = r.below(12) as u8;
        let extra = g.gci_num_additional_bits > 5;
        g.flags = (0..66).map(|i| (i < 60 || extra) && r.flag()).collect();
        g.num_reserved_bits = g.gci_num_additional_bits - if extra { 6 } else { 0 };
    }
    ptl.ptl_num_sub_profiles = r.below(3) as u8;
    ptl.general_sub_profile_idc = (0..ptl.ptl_num_sub_profiles)
        .map(|_| r.next() as u32)
        .collect();
    if !s.sps_ptl_dpb_hrd_params_present_flag {
        s.profile_tier_level = Default::default();
    }
    s.sps_gdr_enabled_flag = r.flag();
    s.sps_ref_pic_resampling_enabled_flag = r.flag();
    s.sps_res_change_in_clvs_allowed_flag = s.sps_ref_pic_resampling_enabled_flag && r.flag();
    s.sps_log2_min_luma_coding_block_size_minus2 = r.upto((ctb_log2 - 2).min(4)) as u8;
    let min_cb_log2 = u32::from(s.sps_log2_min_luma_coding_block_size_minus2) + 2;
    let unit = 8u32.max(1 << min_cb_log2);
    s.sps_pic_width_max_in_luma_samples = unit * (1 + r.upto(40));
    s.sps_pic_height_max_in_luma_samples = unit * (1 + r.upto(40));
    let (w, h) = (
        s.sps_pic_width_max_in_luma_samples,
        s.sps_pic_height_max_in_luma_samples,
    );
    let (sw, sh) = match s.sps_chroma_format_idc {
        ChromaFormat::Chroma420 => (2, 2),
        ChromaFormat::Chroma422 => (2, 1),
        _ => (1, 1),
    };
    s.sps_conformance_window_flag = r.flag();
    if s.sps_conformance_window_flag {
        s.sps_conf_win_left_offset = r.upto((w - 1) / sw);
        s.sps_conf_win_right_offset = r.upto((w - 1) / sw - s.sps_conf_win_left_offset);
        s.sps_conf_win_top_offset = r.upto((h - 1) / sh);
        s.sps_conf_win_bottom_offset = r.upto((h - 1) / sh - s.sps_conf_win_top_offset);
    }
    let ctb = 1u32 << ctb_log2;
    let (tw, th) = (w.div_ceil(ctb), h.div_ceil(ctb));
    s.subpics = vec![SubpicLayout {
        width_minus1: tw - 1,
        height_minus1: th - 1,
        treated_as_pic_flag: true,
        ..SubpicLayout::default()
    }];
    s.sps_subpic_info_present_flag = !s.sps_res_change_in_clvs_allowed_flag && r.flag();
    if s.sps_subpic_info_present_flag {
        let cols = 1 + r.upto(tw - 1);
        s.sps_num_subpics_minus1 = (cols - 1) as u16;
        s.sps_independent_subpics_flag = cols == 1 || r.flag();
        s.sps_subpic_same_size_flag = cols > 1 && tw % cols == 0 && r.flag();
        let width = tw / cols;
        s.subpics = (0..cols)
            .map(|i| {
                let x = i * width;
                let wm1 = if i + 1 == cols { tw - x - 1 } else { width - 1 };
                let indep = s.sps_independent_subpics_flag;
                SubpicLayout {
                    ctu_top_left_x: x,
                    ctu_top_left_y: 0,
                    width_minus1: wm1,
                    height_minus1: th - 1,
                    treated_as_pic_flag: indep || r.flag(),
                    loop_filter_across_subpic_enabled_flag: !indep && r.flag(),
                }
            })
            .collect();
        let need = 32 - cols.leading_zeros();
        s.sps_subpic_id_len_minus1 = (need.max(1) - 1 + r.upto(15 - (need.max(1) - 1))) as u8;
        s.sps_subpic_id_mapping_explicitly_signalled_flag = r.flag();
        s.sps_subpic_id_mapping_present_flag =
            s.sps_subpic_id_mapping_explicitly_signalled_flag && r.flag();
        if s.sps_subpic_id_mapping_present_flag {
            let bits = u32::from(s.sps_subpic_id_len_minus1) + 1;
            s.sps_subpic_id = (0..cols).map(|_| r.below(1 << bits) as u32).collect();
        }
    }
    s.sps_bitdepth_minus8 = r.below(9) as u8;
    let qp_bd = 6 * i32::from(s.sps_bitdepth_minus8);
    s.sps_entropy_coding_sync_enabled_flag = r.flag();
    s.sps_entry_point_offsets_present_flag = r.flag();
    s.sps_log2_max_pic_order_cnt_lsb_minus4 = r.below(13) as u8;
    s.sps_poc_msb_cycle_flag = r.flag();
    if s.sps_poc_msb_cycle_flag {
        s.sps_poc_msb_cycle_len_minus1 =
            r.upto(27 - u32::from(s.sps_log2_max_pic_order_cnt_lsb_minus4)) as u8;
    }
    s.sps_num_extra_ph_bytes = r.below(3) as u8;
    s.sps_extra_ph_bit_present_flag = (0..8 * s.sps_num_extra_ph_bytes)
        .map(|_| r.flag())
        .collect();
    s.sps_num_extra_sh_bytes = r.below(3) as u8;
    s.sps_extra_sh_bit_present_flag = (0..8 * s.sps_num_extra_sh_bytes)
        .map(|_| r.flag())
        .collect();
    s.sps_sublayer_dpb_params_flag = ns > 0 && r.flag();
    let mut dpb = Vec::new();
    let mut prev = DpbParameters::default();
    for _ in 0..=ns {
        let b = prev.dpb_max_dec_pic_buffering_minus1 as u32
            + r.upto(15 - prev.dpb_max_dec_pic_buffering_minus1 as u32);
        let o =
            prev.dpb_max_num_reorder_pics as u32 + r.upto(b - prev.dpb_max_num_reorder_pics as u32);
        prev = DpbParameters {
            dpb_max_dec_pic_buffering_minus1: b as u8,
            dpb_max_num_reorder_pics: o as u8,
            dpb_max_latency_increase_plus1: r.next() as u32 % u32::MAX,
        };
        dpb.push(prev);
    }
    if !s.sps_sublayer_dpb_params_flag {
        let top = dpb[ns];
        dpb = vec![top; ns + 1];
    }
    s.dpb_parameters = if s.sps_ptl_dpb_hrd_params_present_flag {
        dpb
    } else {
        vec![]
    };
    let max6 = ctb_log2.min(6);
    let p = &mut s.partition;
    p.sps_partition_constraints_override_enabled_flag = r.flag();
    p.sps_log2_diff_min_qt_min_cb_intra_slice_luma = r.upto(max6 - min_cb_log2) as u8;
    let qt_i = u32::from(p.sps_log2_diff_min_qt_min_cb_intra_slice_luma) + min_cb_log2;
    s.dual_tree.max_mtt_hierarchy_depth_intra_slice_luma =
        r.upto(2 * (ctb_log2 - min_cb_log2)) as u8;
    if s.dual_tree.max_mtt_hierarchy_depth_intra_slice_luma != 0 {
        p.sps_log2_diff_max_bt_min_qt_intra_slice_luma = r.upto(ctb_log2 - qt_i) as u8;
        p.sps_log2_diff_max_tt_min_qt_intra_slice_luma = r.upto(max6 - qt_i) as u8;
    }
    s.dual_tree.qtbtt_dual_tree_intra_flag = chroma && r.flag();
    if s.dual_tree.qtbtt_dual_tree_intra_flag {
        p.sps_log2_diff_min_qt_min_cb_intra_slice_chroma = r.upto(max6 - min_cb_log2) as u8;
        let qt_c = u32::from(p.sps_log2_diff_min_qt_min_cb_intra_slice_chroma) + min_cb_log2;
        s.dual_tree.max_mtt_hierarchy_depth_intra_slice_chroma =
            r.upto(2 * (ctb_log2 - min_cb_log2)) as u8;
        if s.dual_tree.max_mtt_hierarchy_depth_intra_slice_chroma != 0 {
            p.sps_log2_diff_max_bt_min_qt_intra_slice_chroma = r.upto(max6 - qt_c) as u8;
            p.sps_log2_diff_max_tt_min_qt_intra_slice_chroma = r.upto(max6 - qt_c) as u8;
        }
    }
    p.sps_log2_diff_min_qt_min_cb_inter_slice = r.upto(max6 - min_cb_log2) as u8;
    let qt_p = u32::from(p.sps_log2_diff_min_qt_min_cb_inter_slice) + min_cb_log2;
    s.dual_tree.max_mtt_hierarchy_depth_inter_slice = r.upto(2 * (ctb_log2 - min_cb_log2)) as u8;
    if s.dual_tree.max_mtt_hierarchy_depth_inter_slice != 0 {
        p.sps_log2_diff_max_bt_min_qt_inter_slice = r.upto(ctb_log2 - qt_p) as u8;
        p.sps_log2_diff_max_tt_min_qt_inter_slice = r.upto(max6 - qt_p) as u8;
    }
    s.sps_max_luma_transform_size_64_flag = ctb > 32 && r.flag();
    s.sps_transform_skip_enabled_flag = r.flag();
    if s.sps_transform_skip_enabled_flag {
        s.sps_log2_transform_skip_max_size_minus2 = r.below(4) as u8;
        s.sps_bdpcm_enabled_flag = r.flag();
    }
    s.sps_mts_enabled_flag = r.flag();
    if s.sps_mts_enabled_flag {
        s.sps_explicit_mts_intra_enabled_flag = r.flag();
        s.sps_explicit_mts_inter_enabled_flag = r.flag();
    }
    s.sps_lfnst_enabled_flag = r.flag();
    s.chroma_qp_tables = vec![];
    s.sps_joint_cbcr_enabled_flag = chroma && r.flag();
    s.sps_same_qp_table_for_chroma_flag = chroma && r.flag();
    if chroma {
        let n = if s.sps_same_qp_table_for_chroma_flag {
            1
        } else if s.sps_joint_cbcr_enabled_flag {
            3
        } else {
            2
        };
        for _ in 0..n {
            let start = -26 - qp_bd + r.upto((62 + qp_bd) as u32) as i32;
            let pts = r.upto((36 - start).min(5) as u32);
            s.chroma_qp_tables.push(ChromaQpTable {
                qp_table_start_minus26: start,
                num_points_in_qp_table_minus1: pts,
                delta_qp_in_val_minus1: (0..=pts).map(|_| r.upto(255)).collect(),
                delta_qp_diff_val: (0..=pts).map(|_| r.upto(255)).collect(),
            });
        }
    }
    s.sps_sao_enabled_flag = r.flag();
    s.alf.alf_enabled_flag = r.flag();
    s.alf.ccalf_enabled_flag = s.alf.alf_enabled_flag && chroma && r.flag();
    s.lmcs.lmcs_enabled_flag = r.flag();
    s.sps_weighted_pred_flag = r.flag();
    s.sps_weighted_bipred_flag = r.flag();
    s.sps_long_term_ref_pics_flag = r.flag();
    s.sps_idr_rpl_present_flag = r.flag();
    s.sps_rpl1_same_as_rpl0_flag = r.flag();
    let weighted = s.sps_weighted_pred_flag || s.sps_weighted_bipred_flag;
    let lists = if s.sps_rpl1_same_as_rpl0_flag { 1 } else { 2 };
    s.ref_pic_list_structs = [vec![], vec![]];
    for l in 0..lists {
        let n = r.upto(4);
        s.sps_num_ref_pic_lists[l] = n as u8;
        for _ in 0..n {
            let ne = r.upto(5);
            let lt_in_header = s.sps_long_term_ref_pics_flag && ne > 0 && r.flag();
            let entries = (0..ne)
                .map(|i| {
                    let st = !s.sps_long_term_ref_pics_flag || r.flag();
                    let abs = if st { r.upto(40) } else { 0 };
                    let effective = if weighted && i != 0 { abs } else { abs + 1 };
                    RefPicListEntry {
                        st_ref_pic_flag: st,
                        abs_delta_poc_st: abs,
                        strp_entry_sign_flag: st && effective > 0 && r.flag(),
                        rpls_poc_lsb_lt: (!st && !lt_in_header).then(|| {
                            r.below(1 << (s.sps_log2_max_pic_order_cnt_lsb_minus4 + 4)) as u32
                        }),
                        ..RefPicListEntry::default()
                    }
                })
                .collect();
            s.ref_pic_list_structs[l].push(RefPicListStruct {
                num_ref_entries: ne,
                ltrp_in_header_flag: lt_in_header,
                entries,
            });
        }
    }
    if s.sps_rpl1_same_as_rpl0_flag {
        s.sps_num_ref_pic_lists[1] = s.sps_num_ref_pic_lists[0];
        s.ref_pic_list_structs[1] = s.ref_pic_list_structs[0].clone();
    }
    s.sps_ref_wraparound_enabled_flag = r.flag();
    s.sps_temporal_mvp_enabled_flag = r.flag();
    s.sps_sbtmvp_enabled_flag = s.sps_temporal_mvp_enabled_flag && r.flag();
    s.sps_amvr_enabled_flag = r.flag();
    s.sps_bdof_enabled_flag = r.flag();
    s.sps_bdof_control_present_in_ph_flag = s.sps_bdof_enabled_flag && r.flag();
    s.sps_smvd_enabled_flag = r.flag();
    s.sps_dmvr_enabled_flag = r.flag();
    s.sps_dmvr_control_present_in_ph_flag = s.sps_dmvr_enabled_flag && r.flag();
    s.sps_mmvd_enabled_flag = r.flag();
    s.sps_mmvd_fullpel_only_enabled_flag = s.sps_mmvd_enabled_flag && r.flag();
    s.sps_six_minus_max_num_merge_cand = r.below(6) as u8;
    let mm = 6 - u32::from(s.sps_six_minus_max_num_merge_cand);
    s.sps_sbt_enabled_flag = r.flag();
    s.sps_affine_enabled_flag = r.flag();
    if s.sps_affine_enabled_flag {
        s.sps_five_minus_max_num_subblock_merge_cand =
            r.upto(5 - u32::from(s.sps_sbtmvp_enabled_flag)) as u8;
        s.sps_6param_affine_enabled_flag = r.flag();
        s.sps_affine_amvr_enabled_flag = s.sps_amvr_enabled_flag && r.flag();
        s.sps_affine_prof_enabled_flag = r.flag();
        s.sps_prof_control_present_in_ph_flag = s.sps_affine_prof_enabled_flag && r.flag();
    }
    s.sps_bcw_enabled_flag = r.flag();
    s.sps_ciip_enabled_flag = r.flag();
    s.sps_gpm_enabled_flag = mm >= 2 && r.flag();
    if s.sps_gpm_enabled_flag && mm >= 3 {
        s.sps_max_num_merge_cand_minus_max_num_gpm_cand = r.upto(mm - 2) as u8;
    }
    s.sps_log2_parallel_merge_level_minus2 = r.upto(ctb_log2 - 2) as u8;
    s.sps_isp_enabled_flag = r.flag();
    s.sps_mrl_enabled_flag = r.flag();
    s.sps_mip_enabled_flag = r.flag();
    s.sps_cclm_enabled_flag = chroma && r.flag();
    let c420 = s.sps_chroma_format_idc == ChromaFormat::Chroma420;
    s.sps_chroma_horizontal_collocated_flag = !c420 || r.flag();
    s.sps_chroma_vertical_collocated_flag = !c420 || r.flag();
    s.sps_palette_enabled_flag = r.flag();
    s.sps_act_enabled_flag = s.sps_chroma_format_idc == ChromaFormat::Chroma444
        && !s.sps_max_luma_transform_size_64_flag
        && r.flag();
    if s.sps_transform_skip_enabled_flag || s.sps_palette_enabled_flag {
        s.sps_min_qp_prime_ts = r.below(9) as u8;
    }
    s.sps_ibc_enabled_flag = r.flag();
    if s.sps_ibc_enabled_flag {
        s.sps_six_minus_max_num_ibc_merge_cand = r.below(6) as u8;
    }
    s.sps_ladf_enabled_flag = r.flag();
    if s.sps_ladf_enabled_flag {
        let n = r.below(4) as u8;
        let th = (2u32 << (8 + u32::from(s.sps_bitdepth_minus8))) - 3;
        s.ladf = Some(LadfParameters {
            sps_num_ladf_intervals_minus2: n,
            sps_ladf_lowest_interval_qp_offset: r.upto(126) as i32 - 63,
            sps_ladf_qp_offset: (0..=n).map(|_| r.upto(126) as i32 - 63).collect(),
            sps_ladf_delta_threshold_minus1: (0..=n).map(|_| r.upto(th)).collect(),
        });
    }
    s.sps_explicit_scaling_list_enabled_flag = r.flag();
    s.sps_scaling_matrix_for_lfnst_disabled_flag =
        s.sps_lfnst_enabled_flag && s.sps_explicit_scaling_list_enabled_flag && r.flag();
    s.sps_scaling_matrix_for_alternative_colour_space_disabled_flag =
        s.sps_act_enabled_flag && s.sps_explicit_scaling_list_enabled_flag && r.flag();
    s.sps_scaling_matrix_designated_colour_space_flag =
        s.sps_scaling_matrix_for_alternative_colour_space_disabled_flag && r.flag();
    s.sps_dep_quant_enabled_flag = r.flag();
    s.sps_sign_data_hiding_enabled_flag = r.flag();
    s.sps_virtual_boundaries_enabled_flag = r.flag();
    s.sps_virtual_boundaries_present_flag =
        s.sps_virtual_boundaries_enabled_flag && !s.sps_res_change_in_clvs_allowed_flag && r.flag();
    if s.sps_virtual_boundaries_present_flag {
        let vb = |r: &mut Rng, size: u32| -> Vec<u32> {
            let n = if size <= 8 { 0 } else { r.upto(3) };
            (0..n).map(|_| r.upto(size.div_ceil(8) - 2)).collect()
        };
        s.sps_virtual_boundary_pos_x_minus1 = vb(&mut r, w);
        s.sps_virtual_boundary_pos_y_minus1 = vb(&mut r, h);
    }
    s.sps_timing_hrd_params_present_flag = s.sps_ptl_dpb_hrd_params_present_flag && r.flag();
    if s.sps_timing_hrd_params_present_flag {
        let nal = r.flag();
        let vcl = r.flag();
        let du = (nal || vcl) && r.flag();
        let g = GeneralTimingHrdParameters {
            num_units_in_tick: 1 + r.upto(1000),
            time_scale: 1 + r.upto(100_000),
            general_nal_hrd_params_present_flag: nal,
            general_vcl_hrd_params_present_flag: vcl,
            general_same_pic_timing_in_all_ols_flag: (nal || vcl) && r.flag(),
            general_du_hrd_params_present_flag: du,
            tick_divisor_minus2: if du { r.below(256) as u8 } else { 0 },
            bit_rate_scale: if nal || vcl { r.below(16) as u8 } else { 0 },
            cpb_size_scale: if nal || vcl { r.below(16) as u8 } else { 0 },
            cpb_size_du_scale: if du { r.below(16) as u8 } else { 0 },
            hrd_cpb_cnt_minus1: if nal || vcl { r.upto(2) } else { 0 },
        };
        s.sps_sublayer_cpb_params_present_flag = ns > 0 && r.flag();
        let first = if s.sps_sublayer_cpb_params_present_flag {
            0
        } else {
            ns
        };
        let cpbs = |r: &mut Rng, on: bool| -> Vec<SublayerHrdCpb> {
            if !on {
                return vec![];
            }
            (0..=g.hrd_cpb_cnt_minus1)
                .map(|_| SublayerHrdCpb {
                    bit_rate_value_minus1: r.upto(100_000),
                    cpb_size_value_minus1: r.upto(100_000),
                    cpb_size_du_value_minus1: if du { r.upto(1000) } else { 0 },
                    bit_rate_du_value_minus1: if du { r.upto(1000) } else { 0 },
                    cbr_flag: r.flag(),
                })
                .collect()
        };
        s.ols_timing_hrd_parameters = (first..=ns)
            .map(|i| {
                let general = r.flag();
                let within = general || r.flag();
                OlsTimingHrdSublayer {
                    sublayer: i as u8,
                    fixed_pic_rate_general_flag: general,
                    fixed_pic_rate_within_cvs_flag: within,
                    elemental_duration_in_tc_minus1: if within { r.upto(2047) } else { 0 },
                    low_delay_hrd_flag: !within
                        && (nal || vcl)
                        && g.hrd_cpb_cnt_minus1 == 0
                        && r.flag(),
                    nal: cpbs(&mut r, nal),
                    vcl: cpbs(&mut r, vcl),
                }
            })
            .collect();
        s.general_timing_hrd_parameters = Some(g);
    }
    s.sps_field_seq_flag = r.flag();
    s.sps_vui_parameters_present_flag = r.flag();
    if s.sps_vui_parameters_present_flag {
        let v = &mut s.vui;
        v.vui_progressive_source_flag = r.flag();
        v.vui_interlaced_source_flag = r.flag();
        v.vui_non_packed_constraint_flag = r.flag();
        v.vui_non_projected_constraint_flag = r.flag();
        v.vui_aspect_ratio_info_present_flag = r.flag();
        if v.vui_aspect_ratio_info_present_flag {
            v.vui_aspect_ratio_constant_flag = r.flag();
            v.vui_aspect_ratio_idc = if r.flag() { 255 } else { r.below(17) as u8 };
            if v.vui_aspect_ratio_idc == 255 {
                v.vui_sar_width = r.below(65536) as u16;
                v.vui_sar_height = r.below(65536) as u16;
            }
        }
        v.vui_overscan_info_present_flag = r.flag();
        v.vui_overscan_appropriate_flag = v.vui_overscan_info_present_flag && r.flag();
        v.vui_colour_description_present_flag = r.flag();
        if v.vui_colour_description_present_flag {
            v.vui_colour_primaries = r.below(256) as u8;
            v.vui_transfer_characteristics = r.below(256) as u8;
            v.vui_matrix_coeffs = r.below(256) as u8;
            v.vui_full_range_flag = r.flag();
        }
        v.vui_chroma_loc_info_present_flag = r.flag();
        // Not-read locations keep the 6 (unspecified) default; without the flag, 4:2:0 keeps
        // it and the other formats get 0 (FFmpeg's inference).
        v.vui_chroma_sample_loc_type_frame = 6;
        v.vui_chroma_sample_loc_type_top_field = 6;
        v.vui_chroma_sample_loc_type_bottom_field = 6;
        if !c420 && !v.vui_chroma_loc_info_present_flag {
            v.vui_chroma_sample_loc_type_frame = 0;
            v.vui_chroma_sample_loc_type_top_field = 0;
            v.vui_chroma_sample_loc_type_bottom_field = 0;
        }
        if v.vui_chroma_loc_info_present_flag {
            if v.vui_progressive_source_flag && !v.vui_interlaced_source_flag {
                v.vui_chroma_sample_loc_type_frame = r.upto(6);
            } else {
                v.vui_chroma_sample_loc_type_top_field = r.upto(6);
                v.vui_chroma_sample_loc_type_bottom_field = r.upto(6);
            }
        }
        // vui_parameters() is at most 86 bits: 11 bytes, plus up to 3 bytes of extension.
        s.sps_vui_payload_size_minus1 = 10 + r.below(4) as u16;
    }
    s.sps_extension_flag = r.flag();
    if s.sps_extension_flag {
        s.sps_range_extension_flag = s.sps_bitdepth_minus8 > 2 && r.flag();
        if s.sps_range_extension_flag {
            s.sps_extended_precision_flag = r.flag();
            s.sps_ts_residual_coding_rice_present_in_sh_flag =
                s.sps_transform_skip_enabled_flag && r.flag();
            s.sps_rrc_rice_extension_flag = r.flag();
            s.sps_persistent_rice_adaptation_enabled_flag = r.flag();
            s.sps_reverse_last_sig_coeff_enabled_flag = r.flag();
        }
    }
    s
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 2000, failure_persistence: None, ..ProptestConfig::default() })]

    /// write -> parse -> write is the identity on random valid SPSs, and the parsed values
    /// equal the ones written.
    #[test]
    fn random_sps_round_trips(seed in any::<u64>()) {
        let s = random_sps(seed);
        let (_, rbsp) = sps_bytes(&s);
        let p = parse_sps(&rbsp).map_err(|e| TestCaseError::fail(format!("{e}")))?;
        let (_, again) = sps_bytes(&p);
        prop_assert_eq!(&again, &rbsp);
        prop_assert_eq!(&p.subpics, &s.subpics);
        prop_assert_eq!(&p.dpb_parameters, &s.dpb_parameters);
        prop_assert_eq!(&p.ref_pic_list_structs, &s.ref_pic_list_structs);
        prop_assert_eq!(&p.profile_tier_level.sublayer_level_idc, &s.profile_tier_level.sublayer_level_idc);
        prop_assert_eq!(&p.vui, &s.vui);
        prop_assert_eq!(&p.chroma_qp_tables, &s.chroma_qp_tables);
        prop_assert_eq!(p.sps_chroma_horizontal_collocated_flag, s.sps_chroma_horizontal_collocated_flag);
        prop_assert_eq!(p.sps_same_qp_table_for_chroma_flag, s.sps_same_qp_table_for_chroma_flag);
        prop_assert_eq!((p.display_width(), p.display_height()), (s.display_width(), s.display_height()));
    }

    /// Arbitrary bytes never panic.
    #[test]
    fn arbitrary_bytes_do_not_panic(data in proptest::collection::vec(any::<u8>(), 0..96)) {
        let _ = parse_sps(&data);
    }
}
