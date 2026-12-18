//! Header syntax no clip reaches (#910): the bounds of the SPS, PPS and slice header loops and
//! values, pred_weight_table, slice_group_change_cycle, SEI payload headers, and the frame unit
//! nodes of P and B pictures.
//!
//! Bounds are checked on both sides. The error kind of the SPS checks is not asserted: #1026
//! changes it.

use crate::bitreader::BitReader;
use crate::frames::{avc_frame_to_unit_node, extract_annex_b_frames, AvcFrame, AvcFrameType};
use crate::nal::NalUnitType;
use crate::pps::{parse_pps, Pps};
use crate::sei::{parse_sei, SeiParsedData, SeiPayloadType};
use crate::slice::{parse_slice_header, PredWeight, PredWeightTable, SliceHeader, SliceType};
use crate::sps::{parse_scaling_lists, parse_sps, ChromaFormat, HrdParameters, ProfileIdc, Sps};
use crate::test_support::{baseline_sps, pps, Bits, PpsFields};
use std::collections::HashMap;

// ---------------------------------------------------------------------------------------------
// SPS
// ---------------------------------------------------------------------------------------------

/// The SPS fields the tests vary, written in 7.3.2.1.1 order.
#[derive(Clone)]
struct SpsFields {
    profile_idc: u64,
    /// chroma_format_idc and separate_colour_plane_flag, for the profiles that have them.
    chroma: Option<(u64, bool)>,
    poc_type: u64,
    poc_cycle: u64,
    width_minus1: u64,
    height_minus1: u64,
    frame_mbs_only: bool,
    /// frame_crop_left, right, top and bottom offsets, when frame_cropping_flag is 1.
    crop: Option<[u64; 4]>,
    vui: Option<Bits>,
}

impl Default for SpsFields {
    fn default() -> Self {
        Self {
            profile_idc: 66,
            chroma: None,
            poc_type: 2,
            poc_cycle: 0,
            width_minus1: 1,
            height_minus1: 0,
            frame_mbs_only: true,
            crop: None,
            vui: None,
        }
    }
}

fn sps_bits(f: &SpsFields) -> Vec<u8> {
    let mut b = Bits::default();
    b.u(8, f.profile_idc).u(8, 0).u(8, 30).ue(0);
    if let Some((idc, separate)) = f.chroma {
        b.ue(idc);
        if idc == 3 {
            b.u(1, u64::from(separate));
        }
        b.ue(0).ue(0).u(1, 0).u(1, 0);
    }
    b.ue(0).ue(f.poc_type);
    if f.poc_type == 1 {
        b.u(1, 0).se(0).se(0).ue(f.poc_cycle);
        for i in 0..f.poc_cycle {
            b.se(i as i64 - 3);
        }
    }
    b.ue(1).u(1, 0).ue(f.width_minus1).ue(f.height_minus1);
    b.u(1, u64::from(f.frame_mbs_only));
    if !f.frame_mbs_only {
        b.u(1, 0);
    }
    b.u(1, 1);
    match f.crop {
        Some(offsets) => {
            b.u(1, 1);
            for offset in offsets {
                b.ue(offset);
            }
        }
        None => {
            b.u(1, 0);
        }
    }
    match &f.vui {
        Some(vui) => {
            b.u(1, 1);
            b.0.extend_from_slice(&vui.0);
        }
        None => {
            b.u(1, 0);
        }
    }
    b.finish()
}

fn sps_with(f: SpsFields) -> crate::Result<Sps> {
    parse_sps(&sps_bits(&f))
}

fn assert_rejects(result: crate::Result<Sps>, field: &str) {
    match result {
        Err(e) => assert!(e.to_string().contains(field), "{e}"),
        Ok(_) => panic!("{field}: accepted"),
    }
}

#[test]
fn sps_poc_cycle_holds_up_to_255_offsets() {
    let sps = sps_with(SpsFields {
        poc_type: 1,
        poc_cycle: 255,
        ..SpsFields::default()
    })
    .unwrap();
    assert_eq!(sps.num_ref_frames_in_pic_order_cnt_cycle, 255);
    assert_eq!(sps.offset_for_ref_frame.len(), 255);
    assert_eq!(sps.offset_for_ref_frame[254], 251);
    assert_rejects(
        sps_with(SpsFields {
            poc_type: 1,
            poc_cycle: 256,
            ..SpsFields::default()
        }),
        "num_ref_frames_in_pic_order_cnt_cycle 256",
    );
}

/// 16384 macroblocks per side, and PicWidthInMbs * FrameHeightInMbs at most 139264, MaxFS of
/// the highest level (Table A-1, A.3.1).
#[test]
fn sps_picture_size_is_held_below_16384_macroblocks_per_side() {
    let sps = sps_with(SpsFields {
        width_minus1: 16383,
        height_minus1: 0,
        ..SpsFields::default()
    })
    .unwrap();
    assert_eq!(sps.pic_width(), 16384 * 16);
    let sps = sps_with(SpsFields {
        width_minus1: 0,
        height_minus1: 16383,
        ..SpsFields::default()
    })
    .unwrap();
    assert_eq!(sps.pic_height(), 16384 * 16);
    assert_rejects(
        sps_with(SpsFields {
            width_minus1: 16384,
            ..SpsFields::default()
        }),
        "pic_width_in_mbs_minus1 16384",
    );
    assert_rejects(
        sps_with(SpsFields {
            height_minus1: 16384,
            ..SpsFields::default()
        }),
        "pic_height_in_map_units_minus1 16384",
    );
    // Both sides at 16384 pass the per-side bound but not the frame size bound.
    assert_rejects(
        sps_with(SpsFields {
            width_minus1: 16383,
            height_minus1: 16383,
            ..SpsFields::default()
        }),
        "frame size 16384x16384 macroblocks",
    );
}

#[test]
fn sps_frame_size_is_held_to_139264_macroblocks() {
    // 1024 x 136 = 139264 frame macroblocks; field coding doubles the map units.
    for (frame_mbs_only, height_minus1) in [(true, 135), (false, 67)] {
        let fields = SpsFields {
            width_minus1: 1023,
            height_minus1,
            frame_mbs_only,
            ..SpsFields::default()
        };
        let sps = sps_with(fields.clone()).unwrap();
        assert_eq!(
            (sps.pic_width(), sps.pic_height()),
            (1024 * 16, 136 * 16),
            "frame_mbs_only {frame_mbs_only}"
        );
        assert_rejects(
            sps_with(SpsFields {
                height_minus1: height_minus1 + 1,
                ..fields
            }),
            &format!(
                "frame size 1024x{} macroblocks",
                if frame_mbs_only { 137 } else { 138 }
            ),
        );
    }
}

/// CropUnitX * (left + right) below PicWidthInSamplesL and CropUnitY * (top + bottom) below
/// the frame height in samples (7.4.2.1.1).
#[test]
fn sps_cropping_is_held_inside_the_picture() {
    // 32x16 luma samples. 4:2:0: CropUnitX 2, CropUnitY 2 (4 with field coding).
    // Monochrome: CropUnitX 1, CropUnitY 1 (2 with field coding).
    let mono = Some((0, false));
    #[rustfmt::skip]
    let cases = [
        (None, true, [15, 0, 7, 0], [8, 8, 0, 0], 2, 2),
        (None, true, [0, 15, 0, 7], [0, 0, 4, 4], 2, 2),
        (None, false, [7, 8, 3, 4], [7, 8, 4, 4], 2, 4),
        (mono, true, [30, 1, 0, 15], [31, 1, 0, 0], 1, 1),
        (mono, true, [0, 31, 15, 0], [0, 0, 16, 0], 1, 1),
        (mono, false, [0, 0, 8, 7], [0, 0, 8, 8], 32, 2),
    ];
    for (chroma, frame_mbs_only, ok, bad, width, height) in cases {
        let fields = SpsFields {
            profile_idc: if chroma.is_some() { 100 } else { 66 },
            chroma,
            frame_mbs_only,
            ..SpsFields::default()
        };
        let sps = sps_with(SpsFields {
            crop: Some(ok),
            ..fields.clone()
        })
        .unwrap();
        assert_eq!(
            (sps.display_width(), sps.display_height()),
            (width, height),
            "{ok:?}"
        );
        assert_rejects(
            sps_with(SpsFields {
                crop: Some(bad),
                ..fields
            }),
            "frame_crop",
        );
    }
    // Offsets whose sum does not fit in u32.
    for crop in [[1 << 31, 1 << 31, 0, 0], [0, 0, 1 << 31, 1 << 31]] {
        assert_rejects(
            sps_with(SpsFields {
                crop: Some(crop),
                ..SpsFields::default()
            }),
            "frame_crop",
        );
    }
}

/// A hand-built SPS whose cropping exceeds the picture gives a display size of 0.
#[test]
fn display_size_of_a_hand_built_sps_cropped_past_the_picture_is_0() {
    let mut sps = sps_with(SpsFields::default()).unwrap();
    sps.frame_cropping_flag = true;
    sps.frame_crop_right_offset = 16;
    sps.frame_crop_bottom_offset = 8;
    assert_eq!((sps.display_width(), sps.display_height()), (0, 0));
    sps.frame_crop_left_offset = u32::MAX;
    sps.frame_crop_top_offset = u32::MAX;
    assert_eq!((sps.display_width(), sps.display_height()), (0, 0));
}

/// VUI with only chroma_loc_info and bitstream_restriction.
fn vui(chroma_loc: Option<(u64, u64)>, restriction: Option<(u64, u64)>) -> Bits {
    let mut b = Bits::default();
    b.u(1, 0).u(1, 0).u(1, 0);
    match chroma_loc {
        Some((top, bottom)) => {
            b.u(1, 1).ue(top).ue(bottom);
        }
        None => {
            b.u(1, 0);
        }
    }
    b.u(1, 0).u(1, 0).u(1, 0).u(1, 0);
    match restriction {
        Some((reorder, buffering)) => {
            b.u(1, 1)
                .u(1, 1)
                .ue(2)
                .ue(1)
                .ue(16)
                .ue(16)
                .ue(reorder)
                .ue(buffering);
        }
        None => {
            b.u(1, 0);
        }
    }
    b
}

#[test]
fn vui_bounds_chroma_location_and_frame_buffering() {
    let with_vui = |v: Bits| {
        sps_with(SpsFields {
            vui: Some(v),
            ..SpsFields::default()
        })
    };
    let ok = with_vui(vui(Some((64, 64)), Some((16, 32)))).unwrap();
    let v = ok.vui_parameters.unwrap();
    assert_eq!(
        (
            v.chroma_sample_loc_type_top_field,
            v.chroma_sample_loc_type_bottom_field,
            v.max_num_reorder_frames,
            v.max_dec_frame_buffering
        ),
        (64, 64, 16, 32)
    );
    // The bitstream restriction fields before them are kept too (#1119: they were read past).
    assert_eq!(
        (
            v.motion_vectors_over_pic_boundaries_flag,
            v.max_bytes_per_pic_denom,
            v.max_bits_per_mb_denom,
            v.log2_max_mv_length_horizontal,
            v.log2_max_mv_length_vertical
        ),
        (true, 2, 1, 16, 16)
    );
    for (v, field) in [
        (
            vui(Some((65, 0)), None),
            "chroma_sample_loc_type_top_field 65",
        ),
        (
            vui(Some((0, 65)), None),
            "chroma_sample_loc_type_bottom_field 65",
        ),
        (vui(None, Some((17, 32))), "max_num_reorder_frames 17"),
        (vui(None, Some((16, 33))), "max_dec_frame_buffering 33"),
    ] {
        assert_rejects(with_vui(v), field);
    }
}

/// 7.3.2.1.1 reads chroma_format_idc and the bit depths for profile_idc 100, 110, 122, 244,
/// 44, 83, 86, 118, 128, 138, 139, 134 and 135.
#[test]
#[ignore = "#1104: profile_idc 134, 135, 138 and 139 skip the chroma_format_idc block"]
fn sps_reads_the_chroma_format_of_every_profile_that_has_it() {
    for profile_idc in [100, 110, 122, 244, 44, 83, 86, 118, 128, 138, 139, 134, 135] {
        let sps = sps_with(SpsFields {
            profile_idc,
            chroma: Some((3, false)),
            width_minus1: 4,
            height_minus1: 2,
            ..SpsFields::default()
        })
        .unwrap_or_else(|e| panic!("profile_idc {profile_idc}: {e}"));
        assert_eq!(
            (sps.chroma_format_idc, sps.pic_width(), sps.pic_height()),
            (ChromaFormat::Yuv444, 80, 48),
            "profile_idc {profile_idc}"
        );
    }
}

#[test]
fn sps_profile_names_and_high_profile_set() {
    let high = [100, 110, 122, 244, 44, 86, 118, 128];
    for raw in 0..=255u8 {
        let p = ProfileIdc::from_u8(raw);
        if p != ProfileIdc::Unknown {
            assert_eq!(p as u8, raw);
        }
        assert_eq!(p.is_high_profile(), high.contains(&raw), "{raw}");
    }
    assert_eq!(ProfileIdc::from_u8(83), ProfileIdc::ScalableBaseline);
    assert_eq!(ProfileIdc::Cavlc444.to_string(), "CAVLC 4:4:4");
}

/// scaling_list() keeps its delta_scale values up to the one that makes nextScale 0
/// (7.3.2.1.1.1; #1119: the lists were read past): an absent list, a full 4x4 list, a list
/// that selects the default (first delta -8), one that stops after 3 deltas, a full 8x8 list, an
/// 8x8 list whose nextScale wraps to 0.
#[test]
fn scaling_lists_keep_their_delta_scale_values() {
    let full_4x4: Vec<i32> = (0..16).map(|i| if i % 2 == 0 { 1 } else { -1 }).collect();
    let full_8x8: Vec<i32> = (0..64).map(|i| i % 3 - 1).collect();
    let mut b = Bits::default();
    b.u(1, 0);
    b.u(1, 1);
    for d in &full_4x4 {
        b.se(i64::from(*d));
    }
    b.u(1, 1).se(-8);
    b.u(1, 1).se(5).se(-3).se(-10);
    b.u(1, 0).u(1, 0);
    b.u(1, 1);
    for d in &full_8x8 {
        b.se(i64::from(*d));
    }
    b.u(1, 1);
    for _ in 0..8 {
        b.se(127);
    }
    let data = b.finish();
    let mut r = BitReader::new(&data);
    let lists = parse_scaling_lists(&mut r, 8, crate::AvcError::InvalidSps).unwrap();
    assert_eq!(
        lists,
        vec![
            None,
            Some(full_4x4),
            Some(vec![-8]),
            Some(vec![5, -3, -10]),
            None,
            None,
            Some(full_8x8),
            // 8 + 8 * 127 = 1024: nextScale wraps to 0 at the 8th delta.
            Some(vec![127; 8]),
        ]
    );
    assert!(!r.more_rbsp_data());

    let mut b = Bits::default();
    b.u(1, 1).se(3).se(-128).se(128);
    let data = b.finish();
    let err = parse_scaling_lists(&mut BitReader::new(&data), 1, crate::AvcError::InvalidPps)
        .unwrap_err();
    assert!(err.to_string().contains("delta_scale 128 outside"), "{err}");
}

// ---------------------------------------------------------------------------------------------
// PPS
// ---------------------------------------------------------------------------------------------

/// PPS 0 of SPS 0 with two slice groups of `map_type`, its map fields `map`, then the fields of
/// `pps()` after num_slice_groups_minus1.
fn two_group_pps(map_type: u64, map: impl FnOnce(&mut Bits)) -> Vec<u8> {
    let mut b = Bits::default();
    b.ue(0).ue(0).u(1, 0).u(1, 0).ue(1).ue(map_type);
    map(&mut b);
    b.ue(0).ue(0).u(1, 0).u(2, 0).se(0).se(0).se(0);
    b.u(1, 0).u(1, 0).u(1, 0);
    b.finish()
}

#[test]
fn pps_explicit_slice_group_map_holds_up_to_a_million_map_units() {
    // slice_group_map_type 6: pic_size_in_map_units_minus1, then one 1-bit slice_group_id each.
    let ids = |count: u64| {
        move |b: &mut Bits| {
            b.ue(count - 1);
            b.0.extend((0..count).map(|i| i % 3 == 0));
        }
    };
    let pps = parse_pps(&two_group_pps(6, ids(1_000_001))).unwrap();
    assert_eq!(
        (pps.num_slice_groups_minus1, pps.slice_group_map_type),
        (1, 6)
    );
    assert_eq!(pps.weighted_bipred_idc, 0);
    let err = parse_pps(&two_group_pps(6, |b| {
        b.ue(1_000_001);
    }))
    .unwrap_err();
    assert!(
        err.to_string()
            .contains("pic_size_in_map_units_minus1 1000001"),
        "{err}"
    );
}

/// num_ref_idx_l0/l1_default_active_minus1 are 0..=31 (7.4.2.2).
#[test]
fn pps_default_reference_counts_are_held_to_32() {
    let p = parse_pps(&pps(PpsFields {
        num_ref_idx_l0_minus1: 31,
        num_ref_idx_l1_minus1: 31,
        ..PpsFields::default()
    }))
    .unwrap();
    assert_eq!(
        (
            p.num_ref_idx_l0_default_active_minus1,
            p.num_ref_idx_l1_default_active_minus1
        ),
        (31, 31)
    );
    for (l0, l1, field) in [
        (32, 0, "num_ref_idx_l0_default_active_minus1 32"),
        (0, 32, "num_ref_idx_l1_default_active_minus1 32"),
        (
            u64::from(u32::MAX - 1),
            0,
            "num_ref_idx_l0_default_active_minus1",
        ),
    ] {
        let err = parse_pps(&pps(PpsFields {
            num_ref_idx_l0_minus1: l0,
            num_ref_idx_l1_minus1: l1,
            ..PpsFields::default()
        }))
        .unwrap_err();
        assert!(err.to_string().contains(field), "{err}");
    }
}

// ---------------------------------------------------------------------------------------------
// Slice header
// ---------------------------------------------------------------------------------------------

fn maps(sps: Vec<u8>, pps: Vec<u8>) -> (HashMap<u8, Sps>, HashMap<u8, Pps>) {
    let sps = parse_sps(&sps).unwrap();
    let pps = parse_pps(&pps).unwrap();
    (HashMap::from([(0, sps)]), HashMap::from([(0, pps)]))
}

fn header(
    m: &(HashMap<u8, Sps>, HashMap<u8, Pps>),
    nal_type: NalUnitType,
    ref_idc: u8,
    bits: &mut Bits,
) -> crate::Result<SliceHeader> {
    parse_slice_header(&bits.finish(), &m.0, &m.1, nal_type, ref_idc)
}

#[test]
fn slice_group_change_cycle_is_read_for_map_types_3_to_5_only() {
    for map_type in 2..=6u64 {
        let pps = two_group_pps(map_type, |b| match map_type {
            2 => {
                b.ue(0).ue(1);
            }
            3..=5 => {
                b.u(1, 1).ue(0);
            }
            _ => {
                b.ue(1).u(2, 0b01);
            }
        });
        let m = maps(baseline_sps(2, 1), pps);
        // I slice, nal_ref_idc 0: slice_qp_delta, then 12 one-bits.
        let mut b = Bits::default();
        b.ue(0).ue(7).ue(0).u(4, 0).se(0).u(12, 0xFFF);
        let h = header(&m, NalUnitType::NonIdrSlice, 0, &mut b).unwrap();
        assert_eq!(
            h.slice_group_change_cycle != 0,
            (3..=5).contains(&map_type),
            "slice_group_map_type {map_type}"
        );
    }
}

/// QCIF (99 map units), SliceGroupChangeRate 1: Ceil(Log2(99 + 1)) = 7 bits (7.4.3).
#[test]
#[ignore = "#1024: slice_group_change_cycle is read with ceil(log2(PicSizeInMapUnits)) + 1 bits"]
fn slice_group_change_cycle_length_follows_7_4_3() {
    let pps = two_group_pps(3, |b| {
        b.u(1, 0).ue(0);
    });
    let m = maps(baseline_sps(11, 9), pps);
    let mut b = Bits::default();
    b.ue(0).ue(7).ue(0).u(4, 0).se(0).u(7, 5);
    let h = header(&m, NalUnitType::NonIdrSlice, 0, &mut b).unwrap();
    assert_eq!(h.slice_group_change_cycle, 5);
}

/// 4x4 map units: ceil(log2(16)) + 1 = 5 bits as read today (#1024; 7.4.3 gives 4).
#[test]
fn slice_group_change_cycle_length_as_read_today() {
    let pps = two_group_pps(3, |b| {
        b.u(1, 0).ue(0);
    });
    let m = maps(baseline_sps(4, 4), pps);
    let mut b = Bits::default();
    b.ue(0).ue(7).ue(0).u(4, 0).se(0).u(5, 5);
    let h = header(&m, NalUnitType::NonIdrSlice, 0, &mut b).unwrap();
    assert_eq!(h.slice_group_change_cycle, 5);
}

/// num_ref_idx_active_override_flag sets num_ref_idx_l0/l1_active_minus1 to at most 31
/// (7.4.3: 0..=15 for a frame, 0..=31 for a field; 31 is held for both).
#[test]
fn slice_reference_count_overrides_are_held_to_32() {
    let m = maps(baseline_sps(2, 1), pps(PpsFields::default()));
    // P: override l0; B: override l0 and l1. nal_ref_idc 0, no list modification.
    let p = |l0: u64| {
        let mut b = Bits::default();
        b.ue(0).ue(0).ue(0).u(4, 0).u(1, 1).ue(l0).u(1, 0).se(0);
        b
    };
    let b_slice = |l0: u64, l1: u64| {
        let mut b = Bits::default();
        b.ue(0).ue(1).ue(0).u(4, 0).u(1, 0).u(1, 1).ue(l0).ue(l1);
        b.u(1, 0).u(1, 0).se(0);
        b
    };
    let h = header(&m, NalUnitType::NonIdrSlice, 0, &mut p(31)).unwrap();
    assert_eq!(h.num_ref_idx_l0_active_minus1, 31);
    let h = header(&m, NalUnitType::NonIdrSlice, 0, &mut b_slice(31, 31)).unwrap();
    assert_eq!(
        (
            h.num_ref_idx_l0_active_minus1,
            h.num_ref_idx_l1_active_minus1
        ),
        (31, 31)
    );
    for (mut bits, field) in [
        (p(32), "num_ref_idx_l0_active_minus1 32"),
        (p(u64::from(u32::MAX - 1)), "num_ref_idx_l0_active_minus1"),
        (b_slice(32, 0), "num_ref_idx_l0_active_minus1 32"),
        (b_slice(0, 32), "num_ref_idx_l1_active_minus1 32"),
    ] {
        let err = header(&m, NalUnitType::NonIdrSlice, 0, &mut bits).unwrap_err();
        assert!(err.to_string().contains(field), "{err}");
    }
}

/// A P slice header up to ref_pic_list_modification_flag_l0 = 1, nal_ref_idc 0.
fn p_header_with_list_modification() -> Bits {
    let mut b = Bits::default();
    b.ue(0).ue(0).ue(0).u(4, 0).u(1, 0).u(1, 1);
    b
}

#[test]
fn ref_pic_list_modification_stops_at_1000_entries() {
    let m = maps(baseline_sps(2, 1), pps(PpsFields::default()));
    let mut b = p_header_with_list_modification();
    for i in 0..999 {
        b.ue(i % 3).ue(i);
    }
    b.ue(3).se(-4);
    let h = header(&m, NalUnitType::NonIdrSlice, 0, &mut b).unwrap();
    let mods = &h.ref_pic_list_modification_l0.modifications;
    assert_eq!(mods.len(), 999);
    assert_eq!((mods[0], mods[998]), ((0, 0), (2, 998)));
    assert_eq!(h.slice_qp_delta, -4);

    let mut b = p_header_with_list_modification();
    for _ in 0..1000 {
        b.ue(0).ue(0);
    }
    b.ue(3).se(0);
    let err = header(&m, NalUnitType::NonIdrSlice, 0, &mut b).unwrap_err();
    assert!(err.to_string().contains("modifications exceeded"), "{err}");
}

#[test]
fn ref_pic_list_modification_idc_above_3_ends_the_list() {
    let m = maps(baseline_sps(2, 1), pps(PpsFields::default()));
    let mut b = p_header_with_list_modification();
    b.ue(2).ue(7).ue(4).se(-2);
    let h = header(&m, NalUnitType::NonIdrSlice, 0, &mut b).unwrap();
    assert_eq!(h.ref_pic_list_modification_l0.modifications, [(2, 7)]);
    assert_eq!(h.slice_qp_delta, -2);
}

#[test]
fn mmco_list_stops_at_1000_operations() {
    let m = maps(baseline_sps(2, 1), pps(PpsFields::default()));
    // P slice, nal_ref_idc 1: no list modification, adaptive_ref_pic_marking_mode_flag 1.
    let p_header = || {
        let mut b = Bits::default();
        b.ue(0).ue(0).ue(0).u(4, 0).u(1, 0).u(1, 0).u(1, 1);
        b
    };
    let mut b = p_header();
    for i in 0..999u64 {
        // mmco 1..=6 in turn, with their operands.
        let op = i % 6 + 1;
        b.ue(op);
        match op {
            1 | 2 | 4 | 6 => {
                b.ue(i);
            }
            3 => {
                b.ue(i).ue(i + 1);
            }
            _ => {}
        }
    }
    b.ue(0).se(3);
    let h = header(&m, NalUnitType::NonIdrSlice, 1, &mut b).unwrap();
    let ops = &h.dec_ref_pic_marking.mmco_operations;
    assert_eq!(ops.len(), 999);
    assert_eq!(
        &ops[..6],
        &[
            (1, 0, 0),
            (2, 0, 1),
            (3, 2, 3),
            // max_long_term_frame_idx_plus1 is kept (#1119: it was read past).
            (4, 0, 3),
            (5, 0, 0),
            (6, 0, 5)
        ]
    );
    assert_eq!(h.slice_qp_delta, 3);

    let mut b = p_header();
    for _ in 0..1000 {
        b.ue(5);
    }
    b.ue(0).se(0);
    let err = header(&m, NalUnitType::NonIdrSlice, 1, &mut b).unwrap_err();
    assert!(
        err.to_string().contains("MMCO operations exceeded"),
        "{err}"
    );
}

/// One pred_weight_table entry: luma and (when `chroma`) chroma weight flags set.
fn weight_entry(b: &mut Bits, chroma: bool) {
    b.u(1, 1).se(-3).se(5);
    if chroma {
        b.u(1, 1).se(1).se(-1).se(2).se(-2);
    }
}

/// The entry `weight_entry` writes.
fn weight(chroma: bool) -> PredWeight {
    PredWeight {
        luma_weight_flag: true,
        luma_weight: -3,
        luma_offset: 5,
        chroma_weight_flag: chroma,
        chroma_weight: if chroma { [1, 2] } else { [0, 0] },
        chroma_offset: if chroma { [-1, -2] } else { [0, 0] },
    }
}

#[test]
fn pred_weight_table_is_skipped_for_p_and_b_slices_with_and_without_chroma() {
    let weighted = PpsFields {
        weighted_pred: true,
        weighted_bipred_idc: 1,
        deblocking_filter_control: true,
        ..PpsFields::default()
    };
    // 4:2:0 and monochrome (High profile, chroma_format_idc 0).
    for (sps, chroma) in [
        (baseline_sps(2, 1), true),
        (
            sps_bits(&SpsFields {
                profile_idc: 100,
                chroma: Some((0, false)),
                ..SpsFields::default()
            }),
            false,
        ),
    ] {
        let m = maps(sps, pps(weighted));
        // P: override num_ref_idx_l0_active_minus1 = 1 (two entries).
        let mut b = Bits::default();
        b.ue(0).ue(0).ue(0).u(4, 0).u(1, 1).ue(1).u(1, 0);
        b.ue(2);
        if chroma {
            b.ue(1);
        }
        weight_entry(&mut b, chroma);
        b.u(1, 0);
        if chroma {
            b.u(1, 0);
        }
        b.se(-5).ue(1);
        let h = header(&m, NalUnitType::NonIdrSlice, 0, &mut b).unwrap();
        assert_eq!(
            (h.num_ref_idx_l0_active_minus1, h.slice_qp_delta),
            (1, -5),
            "P, chroma {chroma}"
        );
        assert_eq!(h.disable_deblocking_filter_idc, 1);
        // The table is kept (#1119: it was read past).
        let set = weight(chroma);
        assert_eq!(
            h.pred_weight_table,
            Some(PredWeightTable {
                luma_log2_weight_denom: 2,
                chroma_log2_weight_denom: u32::from(chroma),
                l0: vec![set.clone(), PredWeight::default()],
                l1: vec![],
            }),
            "P, chroma {chroma}"
        );

        // B: l0 one entry, l1 two entries.
        let mut b = Bits::default();
        b.ue(0).ue(1).ue(0).u(4, 0).u(1, 0).u(1, 1).ue(0).ue(1);
        b.u(1, 0).u(1, 0);
        b.ue(2);
        if chroma {
            b.ue(1);
        }
        weight_entry(&mut b, chroma);
        weight_entry(&mut b, chroma);
        weight_entry(&mut b, chroma);
        b.se(7).ue(0).se(1).se(-1);
        let h = header(&m, NalUnitType::NonIdrSlice, 0, &mut b).unwrap();
        assert_eq!(
            (
                h.num_ref_idx_l1_active_minus1,
                h.slice_qp_delta,
                h.disable_deblocking_filter_idc,
                h.slice_alpha_c0_offset_div2,
                h.slice_beta_offset_div2
            ),
            (1, 7, 0, 1, -1),
            "B, chroma {chroma}"
        );
        let t = h.pred_weight_table.unwrap();
        assert_eq!(
            (t.l0, t.l1),
            (vec![set.clone()], vec![set.clone(), set]),
            "B, chroma {chroma}"
        );
    }
}

/// 7.3.3.2 reads chroma weights when ChromaArrayType != 0: not with separate_colour_plane_flag.
#[test]
#[ignore = "#1103: pred_weight_table reads chroma weights when separate_colour_plane_flag is 1"]
fn pred_weight_table_has_no_chroma_with_separate_colour_planes() {
    let sps = sps_bits(&SpsFields {
        profile_idc: 244,
        chroma: Some((3, true)),
        ..SpsFields::default()
    });
    let m = maps(
        sps,
        pps(PpsFields {
            weighted_pred: true,
            ..PpsFields::default()
        }),
    );
    // P slice, colour_plane_id 1, one entry: luma only.
    let mut b = Bits::default();
    b.ue(0).ue(0).ue(0).u(2, 1).u(4, 0).u(1, 0).u(1, 0);
    b.ue(2);
    weight_entry(&mut b, false);
    b.se(-5);
    let h = header(&m, NalUnitType::NonIdrSlice, 0, &mut b).unwrap();
    assert_eq!((h.colour_plane_id, h.slice_qp_delta), (1, -5));
}

#[test]
fn slice_type_wraps_modulo_5() {
    for raw in 0..20 {
        let t = SliceType::from_u32(raw);
        assert_eq!(t as u32, raw % 5);
        assert_eq!(t.is_intra(), matches!(raw % 5, 2 | 4));
        assert_eq!(t.is_p(), matches!(raw % 5, 0 | 3));
        assert_eq!(t.is_b(), raw % 5 == 1);
    }
    assert_eq!(SliceType::from_u32(u32::MAX), SliceType::P);
}

/// slice_type 5..=9 (every slice of the picture has this type) is kept as coded (#1119: only
/// slice_type % 5 was).
#[test]
fn slice_type_is_kept_as_coded() {
    let m = maps(baseline_sps(2, 1), pps(PpsFields::default()));
    for raw in [2u64, 7] {
        let mut b = Bits::default();
        b.ue(0).ue(raw).ue(0).u(4, 0).ue(0).u(1, 0).u(1, 0).se(0);
        let h = header(&m, NalUnitType::IdrSlice, 1, &mut b).unwrap();
        assert_eq!((h.slice_type, h.slice_type_raw), (SliceType::I, raw as u32));
    }
}

// ---------------------------------------------------------------------------------------------
// SEI
// ---------------------------------------------------------------------------------------------

#[test]
fn sei_payload_types_and_names() {
    let named = [
        (0, "Buffering Period"),
        (1, "Picture Timing"),
        (2, "Pan-Scan Rectangle"),
        (3, "Filler Payload"),
        (4, "User Data (ITU-T T.35)"),
        (5, "User Data (Unregistered)"),
        (6, "Recovery Point"),
        (7, "Dec Ref Pic Marking Repetition"),
        (19, "Film Grain Characteristics"),
        (45, "Frame Packing Arrangement"),
        (47, "Display Orientation"),
        (137, "Mastering Display Colour Volume"),
        (144, "Content Light Level Info"),
        (147, "Alternative Transfer Characteristics"),
    ];
    for raw in 0..=300u32 {
        let t = SeiPayloadType::from_u32(raw);
        match named.iter().find(|(r, _)| *r == raw) {
            Some((_, name)) => {
                assert_eq!(t as u32, raw);
                assert_eq!(t.name(), *name);
            }
            None => assert_eq!(t, SeiPayloadType::Unknown, "{raw}"),
        }
    }
    assert_eq!(SeiPayloadType::SparePic.name(), "Unknown");
}

#[test]
fn sei_payload_header_cut_after_the_type_or_inside_the_size_is_dropped() {
    // Type 5, then 0xFF and nothing more: no message.
    assert!(parse_sei(&[5, 0xFF]).unwrap().is_empty());
    assert!(parse_sei(&[5]).unwrap().is_empty());
    assert!(parse_sei(&[0xFF]).unwrap().is_empty());
    // Type 255 + 4 = 259 and size 255 + 1, the payload cut to what is there.
    let msgs = parse_sei(&[0xFF, 4, 0xFF, 1, 9, 9]).unwrap();
    assert_eq!(msgs.len(), 1);
    assert_eq!((msgs[0].payload_type_raw, msgs[0].payload_size), (259, 256));
    assert_eq!(msgs[0].payload, [9, 9]);
}

/// payloadType and payloadSize are a run of 0xFF bytes and a last byte (7.3.2.3.1), without a
/// limit: x264 writes its options as a 600+ byte user_data_unregistered.
#[test]
#[ignore = "#1102: SEI payload types and sizes of 510 and more are rejected"]
fn sei_payload_size_takes_any_number_of_ff_bytes() {
    let mut data = vec![5, 0xFF, 0xFF, 170];
    data.extend(std::iter::repeat_n(0x41, 680));
    data.push(0x80);
    let msgs = parse_sei(&data).unwrap();
    assert_eq!(msgs.len(), 1);
    assert_eq!(msgs[0].payload_size, 680);
    assert!(matches!(
        msgs[0].parsed,
        Some(SeiParsedData::UserDataUnregistered { .. })
    ));
    let msgs = parse_sei(&[0xFF, 0xFF, 0xFF, 3, 1, 0, 0x80]).unwrap();
    assert_eq!(msgs[0].payload_type_raw, 768);

    // The x264 SEI of sample_h264.264 (payloadSize 255 + 255 + 170).
    let data = std::fs::read(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test_data/sample_h264.264"),
    )
    .unwrap();
    let stream = crate::parse_avc(&data).unwrap();
    assert_eq!(stream.sei_messages.len(), 1);
    assert_eq!(stream.sei_messages[0].payload_size, 680);
}

// ---------------------------------------------------------------------------------------------
// Frames, bit reader
// ---------------------------------------------------------------------------------------------

fn clip(name: &str) -> Vec<u8> {
    std::fs::read(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../test_data")
            .join(name),
    )
    .unwrap()
}

#[test]
fn unit_nodes_of_p_and_b_pictures_carry_an_mv_grid_and_their_reference_slots() {
    let frames = extract_annex_b_frames(&clip("sample_h264.264")).unwrap();
    let mut seen = [false; 3];
    for frame in &frames {
        let node = avc_frame_to_unit_node(frame, 0);
        let header = frame.slice_header.as_ref().unwrap();
        let t = header.slice_type;
        if t.is_intra() {
            assert!(node.mv_grid.is_none() && node.ref_frames.is_none());
            seen[0] = true;
            continue;
        }
        let l0 = header.num_ref_idx_l0_active_minus1 as usize + 1;
        let l1 = if t.is_b() {
            header.num_ref_idx_l1_active_minus1 as usize + 1
        } else {
            0
        };
        assert_eq!(node.ref_frames, Some((0..l0 + l1).collect::<Vec<_>>()));
        let grid = node.mv_grid.expect("an MV grid of a P or B picture");
        assert_eq!((grid.coded_width, grid.coded_height), (352, 288));
        assert_eq!(grid.mv_l0.len(), 22 * 18);
        seen[1 + usize::from(t.is_b())] = true;
    }
    assert_eq!(seen, [true, true, true], "I, P and B pictures");
}

#[test]
fn unit_node_of_a_frame_without_dimensions_uses_a_1080p_grid() {
    let frames = extract_annex_b_frames(&clip("sample_h264.264")).unwrap();
    let p = frames
        .iter()
        .find(|f| f.frame_type == AvcFrameType::P)
        .unwrap();
    let mut no_size = p.clone();
    no_size.width = 0;
    let grid = avc_frame_to_unit_node(&no_size, 0).mv_grid.unwrap();
    assert_eq!((grid.coded_width, grid.coded_height), (1920, 1088));
    let mut no_height = p.clone();
    (no_height.width, no_height.height) = (32, 0);
    let grid = avc_frame_to_unit_node(&no_height, 0).mv_grid.unwrap();
    assert_eq!((grid.coded_width, grid.coded_height), (1920, 1088));
    let mut tiny = p.clone();
    (tiny.width, tiny.height) = (8, 8);
    let grid = avc_frame_to_unit_node(&tiny, 0).mv_grid.unwrap();
    assert_eq!((grid.coded_width, grid.coded_height), (16, 16));
}

#[test]
fn frame_builder_keeps_the_optional_fields() {
    let header = extract_annex_b_frames(&clip("sample_h264.264")).unwrap()[0]
        .slice_header
        .clone()
        .unwrap();
    let frame: AvcFrame = AvcFrame::builder()
        .frame_index(3)
        .frame_type(AvcFrameType::SP)
        .offset(7)
        .size(9)
        .poc(-2)
        .frame_num(4)
        .is_idr(false)
        .is_ref(true)
        .slice_header(header.clone())
        .width(64)
        .height(48)
        .build()
        .unwrap();
    assert_eq!((frame.width, frame.height), (64, 48));
    assert_eq!(
        frame.slice_header.map(|h| h.first_mb_in_slice),
        Some(header.first_mb_in_slice)
    );
}

#[test]
fn bit_reader_exposes_the_shared_reader() {
    let data = [0b1010_0000, 0xFF];
    let mut reader = BitReader::new(&data);
    reader.inner_mut().read_bits(3).unwrap();
    assert_eq!(reader.inner().position(), 3);
    assert_eq!(reader.bit_position(), 3);
    assert_eq!(reader.read_bits(1).unwrap(), 0);
}

#[test]
fn sei_stops_at_the_rbsp_stop_byte() {
    // Recovery point of 1 byte, then the stop byte and more bytes: one message.
    let msgs = parse_sei(&[6, 1, 0x84, 0x80, 5, 1, 7]).unwrap();
    assert_eq!(msgs.len(), 1);
    assert_eq!(msgs[0].payload_type, SeiPayloadType::RecoveryPoint);
}

#[test]
fn mastering_display_needs_24_bytes() {
    for len in [0usize, 10, 23] {
        let mut data = vec![137, len as u8];
        data.extend(std::iter::repeat_n(1u8, len));
        let msgs = parse_sei(&data).unwrap();
        assert!(msgs[0].parsed.is_none(), "{len} bytes");
    }
    let mut data = vec![137, 24];
    data.extend(1..=24u8);
    let msgs = parse_sei(&data).unwrap();
    assert!(matches!(
        msgs[0].parsed,
        Some(SeiParsedData::MasteringDisplayColourVolume {
            display_primaries_x: [0x0102, 0x0506, 0x090a],
            display_primaries_y: [0x0304, 0x0708, 0x0b0c],
            white_point_x: 0x0d0e,
            white_point_y: 0x0f10,
            max_display_mastering_luminance: 0x1112_1314,
            min_display_mastering_luminance: 0x1516_1718,
            ..
        })
    ));
}

#[test]
fn recovery_point_and_user_data_payloads_are_parsed() {
    // recovery_frame_cnt ue(3) = 00100, exact_match 1, broken_link 0, changing idc 2: 0010_0101 0
    let msgs = parse_sei(&[6, 2, 0b0010_0101, 0b0000_0000]).unwrap();
    assert!(matches!(
        msgs[0].parsed,
        Some(SeiParsedData::RecoveryPoint {
            recovery_frame_cnt: 3,
            exact_match_flag: true,
            broken_link_flag: false,
            changing_slice_group_idc: 2,
        })
    ));
    // user_data_unregistered: a 16-byte UUID is enough, 15 bytes are not.
    for len in [15u8, 16] {
        let mut data = vec![5, len];
        data.extend(0..len);
        let msgs = parse_sei(&data).unwrap();
        assert_eq!(msgs[0].parsed.is_some(), len == 16, "{len} bytes");
    }
}

#[test]
fn pps_holds_up_to_8_slice_groups() {
    let groups = |minus1: u64| {
        let mut b = Bits::default();
        b.ue(0).ue(0).u(1, 0).u(1, 0).ue(minus1).ue(0);
        for _ in 0..=minus1 {
            b.ue(0);
        }
        b.ue(0).ue(0).u(1, 0).u(2, 0).se(0).se(0).se(0);
        b.u(1, 0).u(1, 0).u(1, 0);
        b.finish()
    };
    assert_eq!(parse_pps(&groups(7)).unwrap().num_slice_groups_minus1, 7);
    assert!(parse_pps(&groups(8)).is_err());
}

/// POC type 1 with delta_pic_order_always_zero_flag: no delta_pic_order_cnt[0] in the header.
#[test]
fn slice_header_poc_type_1_always_zero_has_no_deltas() {
    let mut b = Bits::default();
    b.u(8, 66).u(8, 0).u(8, 30).ue(0);
    b.ue(0).ue(1).u(1, 1).se(0).se(0).ue(0);
    b.ue(1).u(1, 0).ue(1).ue(0).u(1, 1).u(1, 1).u(1, 0).u(1, 0);
    let m = maps(b.finish(), pps(PpsFields::default()));
    // I slice, nal_ref_idc 0: slice_qp_delta -3 right after frame_num.
    let mut b = Bits::default();
    b.ue(0).ue(7).ue(0).u(4, 0).se(-3);
    let h = header(&m, NalUnitType::NonIdrSlice, 0, &mut b).unwrap();
    assert_eq!((h.delta_pic_order_cnt, h.slice_qp_delta), ([0, 0], -3));
}

#[test]
fn frame_at_index_is_that_frame_of_the_stream() {
    let data = clip("sample_h264.264");
    let frames = extract_annex_b_frames(&data).unwrap();
    let second = crate::frames::extract_frame_at_index(&data, 1).unwrap();
    assert_eq!(second.frame_index, frames[1].frame_index);
    assert_eq!(
        (second.offset, &second.nal_data),
        (frames[1].offset, &frames[1].nal_data)
    );
    assert!(crate::frames::extract_frame_at_index(&data, frames.len()).is_none());
}

/// VUI with NAL and/or VCL HRD parameters (E.1.2) of `cpb_cnt_minus1`, low_delay_hrd_flag 1,
/// then a bitstream restriction of max_num_reorder_frames 3 and max_dec_frame_buffering 5.
fn vui_with_hrd(nal: bool, vcl: bool, cpb_cnt_minus1: u64) -> Bits {
    let hrd = |b: &mut Bits| {
        b.ue(cpb_cnt_minus1).u(4, 1).u(4, 2);
        for i in 0..=cpb_cnt_minus1 {
            b.ue(i).ue(i + 1).u(1, 1);
        }
        b.u(5, 23).u(5, 23).u(5, 23).u(5, 24);
    };
    let mut b = Bits::default();
    b.u(1, 0).u(1, 0).u(1, 0).u(1, 0).u(1, 0);
    b.u(1, u64::from(nal));
    if nal {
        hrd(&mut b);
    }
    b.u(1, u64::from(vcl));
    if vcl {
        hrd(&mut b);
    }
    if nal || vcl {
        b.u(1, 1);
    }
    b.u(1, 0)
        .u(1, 1)
        .u(1, 1)
        .ue(0)
        .ue(0)
        .ue(0)
        .ue(0)
        .ue(3)
        .ue(5);
    b
}

/// cpb_cnt_minus1 is 0..=31 (E.2.2): 32 CPBs, not 33 as before #1119. The HRD parameters are
/// kept (#1119: they were read past).
#[test]
fn vui_keeps_nal_and_vcl_hrd_parameters_of_up_to_32_cpbs() {
    let with_vui = |v: Bits| {
        sps_with(SpsFields {
            vui: Some(v),
            ..SpsFields::default()
        })
    };
    for (nal, vcl) in [(true, false), (false, true), (true, true)] {
        let v = with_vui(vui_with_hrd(nal, vcl, 31))
            .unwrap()
            .vui_parameters
            .unwrap();
        let hrd = HrdParameters {
            cpb_cnt_minus1: 31,
            bit_rate_scale: 1,
            cpb_size_scale: 2,
            bit_rate_value_minus1: (0..32).collect(),
            cpb_size_value_minus1: (1..33).collect(),
            cbr_flag: vec![true; 32],
            initial_cpb_removal_delay_length_minus1: 23,
            cpb_removal_delay_length_minus1: 23,
            dpb_output_delay_length_minus1: 23,
            time_offset_length: 24,
        };
        assert_eq!(
            (
                v.nal_hrd_parameters.as_ref(),
                v.vcl_hrd_parameters.as_ref(),
                v.low_delay_hrd_flag
            ),
            (nal.then_some(&hrd), vcl.then_some(&hrd), true),
            "nal {nal} vcl {vcl}"
        );
        assert_eq!(
            (
                v.nal_hrd_parameters_present_flag,
                v.vcl_hrd_parameters_present_flag,
                v.pic_struct_present_flag,
                v.max_num_reorder_frames,
                v.max_dec_frame_buffering
            ),
            (nal, vcl, false, 3, 5),
            "nal {nal} vcl {vcl}"
        );
    }
    assert_rejects(with_vui(vui_with_hrd(true, false, 32)), "cpb_cnt_minus1 32");
}

#[test]
fn parse_avc_takes_only_partitions_b_and_c_as_partitions() {
    // Filler data, whose 0xFF bytes would read as slice_id 0.
    let stream = crate::parse_avc(&[0, 0, 0, 1, 0x0C, 0xFF, 0xFF, 0x80]).unwrap();
    assert_eq!(stream.nal_units.len(), 1);
    assert!(stream.partitions.is_empty());
}
