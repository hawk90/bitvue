//! Picture order count (H.264 8.2.1).
//!
//! The derivation runs once per picture (frame or field), on its first slice. The state it
//! carries is that of 8.2.1.1 - 8.2.1.3 after the picture, including the reset of a
//! memory_management_control_operation 5:
//!
//! - type 0: prevPicOrderCntMsb / prevPicOrderCntLsb come from the previous *reference* picture;
//!   after an mmco 5 they are 0 and TopFieldOrderCnt after the reset (tempPicOrderCnt, 8-1/8-2),
//!   or 0 and 0 when that picture is a bottom field.
//! - types 1 and 2: prevFrameNumOffset / prevFrameNum come from the previous picture of any kind;
//!   after an mmco 5 both are 0 (frame_num of that picture is inferred 0, 7.4.3).

use crate::slice::SliceHeader;
use crate::sps::Sps;

/// What 8.2.1 needs of a picture, taken from its first slice header and NAL unit header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PocInput {
    pub idr: bool,
    /// nal_ref_idc != 0.
    pub reference: bool,
    /// dec_ref_pic_marking() holds memory_management_control_operation 5.
    pub mmco5: bool,
    pub field_pic_flag: bool,
    pub bottom_field_flag: bool,
    pub frame_num: u32,
    pub pic_order_cnt_lsb: u32,
    pub delta_pic_order_cnt_bottom: i32,
    pub delta_pic_order_cnt: [i32; 2],
}

impl PocInput {
    pub fn new(header: &SliceHeader, idr: bool, nal_ref_idc: u8) -> Self {
        Self {
            idr,
            reference: nal_ref_idc != 0,
            mmco5: has_mmco5(header),
            field_pic_flag: header.field_pic_flag,
            bottom_field_flag: header.bottom_field_flag,
            frame_num: header.frame_num,
            pic_order_cnt_lsb: header.pic_order_cnt_lsb,
            delta_pic_order_cnt_bottom: header.delta_pic_order_cnt_bottom,
            delta_pic_order_cnt: header.delta_pic_order_cnt,
        }
    }

    fn bottom_field(&self) -> bool {
        self.field_pic_flag && self.bottom_field_flag
    }

    fn top_field(&self) -> bool {
        self.field_pic_flag && !self.bottom_field_flag
    }
}

/// memory_management_control_operation 5 in the slice header.
pub fn has_mmco5(header: &SliceHeader) -> bool {
    header
        .dec_ref_pic_marking
        .mmco_operations
        .iter()
        .any(|&(op, _, _)| op == 5)
}

/// TopFieldOrderCnt / BottomFieldOrderCnt of a picture and its PicOrderCnt (8-1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PicOrderCnt {
    /// Present for frames and top fields.
    pub top: Option<i64>,
    /// Present for frames and bottom fields.
    pub bottom: Option<i64>,
}

impl PicOrderCnt {
    /// PicOrderCnt( picX ) (8-1): Min of the two for a frame, else the one field's count.
    pub fn value(&self) -> i64 {
        match (self.top, self.bottom) {
            (Some(t), Some(b)) => t.min(b),
            (Some(t), None) => t,
            (None, Some(b)) => b,
            (None, None) => 0,
        }
    }
}

/// The state 8.2.1 carries from one picture to the next.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PocState {
    /// prevPicOrderCntMsb / prevPicOrderCntLsb for the next picture (type 0).
    pub prev_pic_order_cnt_msb: i64,
    pub prev_pic_order_cnt_lsb: i64,
    /// prevFrameNumOffset / prevFrameNum for the next picture (types 1 and 2).
    pub prev_frame_num_offset: i64,
    pub prev_frame_num: u32,
}

/// Derive the POC of a picture (8.2.1) and advance `state` past it.
///
/// Returns the field order counts used while decoding the picture. The value an mmco 5 picture
/// keeps after it is decoded (its counts less tempPicOrderCnt) is [`PicOrderCnt::value`] of
/// [`after_mmco5`] of them.
pub fn derive(sps: &Sps, pic: &PocInput, state: &mut PocState) -> PicOrderCnt {
    match sps.pic_order_cnt_type {
        0 => type0(sps, pic, state),
        1 => type1(sps, pic, state),
        2 => type2(sps, pic, state),
        // 3..: not a valid pic_order_cnt_type (7.4.2.1.1); parse_sps rejects them, a hand-built
        // Sps may not.
        _ => PicOrderCnt {
            top: Some(0),
            bottom: Some(0),
        },
    }
}

/// The counts after the mmco 5 reset (8.2.1): tempPicOrderCnt = PicOrderCnt( CurrPic ) is
/// subtracted from each, so PicOrderCnt becomes 0.
pub fn after_mmco5(cnt: PicOrderCnt) -> PicOrderCnt {
    let temp = cnt.value();
    PicOrderCnt {
        top: cnt.top.map(|t| t.saturating_sub(temp)),
        bottom: cnt.bottom.map(|b| b.saturating_sub(temp)),
    }
}

/// Frame / top / bottom counts from the two values a frame has (or the one a field has).
fn counts(pic: &PocInput, top: i64, bottom: i64) -> PicOrderCnt {
    if pic.top_field() {
        PicOrderCnt {
            top: Some(top),
            bottom: None,
        }
    } else if pic.bottom_field() {
        PicOrderCnt {
            top: None,
            bottom: Some(bottom),
        }
    } else {
        PicOrderCnt {
            top: Some(top),
            bottom: Some(bottom),
        }
    }
}

/// 8.2.1.1.
fn type0(sps: &Sps, pic: &PocInput, state: &mut PocState) -> PicOrderCnt {
    let (prev_msb, prev_lsb) = if pic.idr {
        (0, 0)
    } else {
        (state.prev_pic_order_cnt_msb, state.prev_pic_order_cnt_lsb)
    };
    let max_lsb = 1i64 << (u32::from(sps.log2_max_pic_order_cnt_lsb_minus4) + 4);
    let lsb = i64::from(pic.pic_order_cnt_lsb);

    // 8-3
    let msb = if lsb < prev_lsb && prev_lsb - lsb >= max_lsb / 2 {
        prev_msb.saturating_add(max_lsb)
    } else if lsb > prev_lsb && lsb - prev_lsb > max_lsb / 2 {
        prev_msb.saturating_sub(max_lsb)
    } else {
        prev_msb
    };

    // 8-4, 8-5; a bottom field: BottomFieldOrderCnt = PicOrderCntMsb + pic_order_cnt_lsb
    let top = msb.saturating_add(lsb);
    let bottom = if pic.field_pic_flag {
        top
    } else {
        top.saturating_add(i64::from(pic.delta_pic_order_cnt_bottom))
    };
    let cnt = counts(pic, top, bottom);

    if pic.reference {
        if pic.mmco5 {
            // The previous reference picture had an mmco 5: prevPicOrderCntMsb 0,
            // prevPicOrderCntLsb its TopFieldOrderCnt after the reset (0 for a bottom field).
            state.prev_pic_order_cnt_msb = 0;
            state.prev_pic_order_cnt_lsb = if pic.bottom_field() {
                0
            } else {
                after_mmco5(cnt).top.unwrap_or(0)
            };
        } else {
            state.prev_pic_order_cnt_msb = msb;
            state.prev_pic_order_cnt_lsb = lsb;
        }
    }
    cnt
}

/// FrameNumOffset (8-6 / 8-11).
fn frame_num_offset(sps: &Sps, pic: &PocInput, state: &PocState) -> i64 {
    let max_frame_num = 1i64 << (u32::from(sps.log2_max_frame_num_minus4) + 4);
    if pic.idr {
        0
    } else if state.prev_frame_num > pic.frame_num {
        state.prev_frame_num_offset.saturating_add(max_frame_num)
    } else {
        state.prev_frame_num_offset
    }
}

/// prevFrameNumOffset / prevFrameNum for the next picture: 0 after an mmco 5.
fn advance_frame_num(pic: &PocInput, state: &mut PocState, frame_num_offset: i64) {
    if pic.mmco5 {
        state.prev_frame_num_offset = 0;
        state.prev_frame_num = 0;
    } else {
        state.prev_frame_num_offset = frame_num_offset;
        state.prev_frame_num = pic.frame_num;
    }
}

/// 8.2.1.2.
fn type1(sps: &Sps, pic: &PocInput, state: &mut PocState) -> PicOrderCnt {
    let offset = frame_num_offset(sps, pic, state);
    let cycle = &sps.offset_for_ref_frame;
    let cycle_len = i64::from(sps.num_ref_frames_in_pic_order_cnt_cycle).min(cycle.len() as i64);

    // 8-7
    let mut abs_frame_num = if cycle_len != 0 {
        offset.saturating_add(i64::from(pic.frame_num))
    } else {
        0
    };
    if !pic.reference && abs_frame_num > 0 {
        abs_frame_num -= 1;
    }

    // 8-8 .. 8-10
    let mut expected = 0i64;
    if abs_frame_num > 0 {
        let cycle_cnt = (abs_frame_num - 1) / cycle_len;
        let in_cycle = ((abs_frame_num - 1) % cycle_len) as usize;
        let per_cycle = cycle[..cycle_len as usize]
            .iter()
            .fold(0i64, |acc, &o| acc.saturating_add(i64::from(o)));
        expected = cycle_cnt.saturating_mul(per_cycle);
        for &o in &cycle[..=in_cycle] {
            expected = expected.saturating_add(i64::from(o));
        }
    }
    if !pic.reference {
        expected = expected.saturating_add(i64::from(sps.offset_for_non_ref_pic));
    }

    // 8-9 / 8-10
    let to_bottom = i64::from(sps.offset_for_top_to_bottom_field);
    let d0 = i64::from(pic.delta_pic_order_cnt[0]);
    let (top, bottom) = if pic.field_pic_flag {
        (
            expected.saturating_add(d0),
            expected.saturating_add(to_bottom).saturating_add(d0),
        )
    } else {
        let top = expected.saturating_add(d0);
        (
            top,
            top.saturating_add(to_bottom)
                .saturating_add(i64::from(pic.delta_pic_order_cnt[1])),
        )
    };
    advance_frame_num(pic, state, offset);
    counts(pic, top, bottom)
}

/// 8.2.1.3.
fn type2(sps: &Sps, pic: &PocInput, state: &mut PocState) -> PicOrderCnt {
    let offset = frame_num_offset(sps, pic, state);
    // 8-12
    let temp = if pic.idr {
        0
    } else {
        let t = offset
            .saturating_add(i64::from(pic.frame_num))
            .saturating_mul(2);
        if pic.reference {
            t
        } else {
            t - 1
        }
    };
    advance_frame_num(pic, state, offset);
    counts(pic, temp, temp)
}

/// Whether `cur` is the first slice of a new primary coded picture after `prev` (7.4.1.2.4).
pub fn first_slice_of_new_picture(
    sps: &Sps,
    prev: (&SliceHeader, bool, u8),
    cur: (&SliceHeader, bool, u8),
) -> bool {
    let (p, p_idr, p_ref) = prev;
    let (c, c_idr, c_ref) = cur;
    p.frame_num != c.frame_num
        || p.pic_parameter_set_id != c.pic_parameter_set_id
        || p.field_pic_flag != c.field_pic_flag
        || (c.field_pic_flag && p.bottom_field_flag != c.bottom_field_flag)
        || ((p_ref == 0) != (c_ref == 0))
        || (sps.pic_order_cnt_type == 0
            && (p.pic_order_cnt_lsb != c.pic_order_cnt_lsb
                || p.delta_pic_order_cnt_bottom != c.delta_pic_order_cnt_bottom))
        || (sps.pic_order_cnt_type == 1 && p.delta_pic_order_cnt != c.delta_pic_order_cnt)
        || p_idr != c_idr
        || (p_idr && c_idr && p.idr_pic_id != c.idr_pic_id)
}

/// Convert to the `i32` of [`crate::ParsedSlice::poc`], saturating values a conforming stream
/// never reaches (8.2.1: -2^31..=2^31 - 1).
pub fn to_i32(v: i64) -> i32 {
    v.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::slice::{DecRefPicMarking, RefPicListModification, SliceType};
    use crate::sps::{ChromaFormat, ProfileIdc};

    pub(crate) fn sps(poc_type: u8) -> Sps {
        Sps {
            profile_idc: ProfileIdc::Main,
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
            pic_order_cnt_type: poc_type,
            log2_max_pic_order_cnt_lsb_minus4: 0,
            delta_pic_order_always_zero_flag: false,
            offset_for_non_ref_pic: 0,
            offset_for_top_to_bottom_field: 0,
            num_ref_frames_in_pic_order_cnt_cycle: 0,
            offset_for_ref_frame: Vec::new(),
            max_num_ref_frames: 1,
            gaps_in_frame_num_value_allowed_flag: false,
            pic_width_in_mbs_minus1: 0,
            pic_height_in_map_units_minus1: 0,
            frame_mbs_only_flag: false,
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

    pub(crate) fn header() -> SliceHeader {
        SliceHeader {
            first_mb_in_slice: 0,
            slice_type: SliceType::I,
            slice_type_raw: 2,
            pic_parameter_set_id: 0,
            colour_plane_id: 0,
            frame_num: 1,
            field_pic_flag: false,
            bottom_field_flag: false,
            idr_pic_id: 0,
            pic_order_cnt_lsb: 4,
            delta_pic_order_cnt_bottom: 0,
            delta_pic_order_cnt: [0, 0],
            redundant_pic_cnt: 0,
            direct_spatial_mv_pred_flag: false,
            num_ref_idx_active_override_flag: false,
            num_ref_idx_l0_active_minus1: 0,
            num_ref_idx_l1_active_minus1: 0,
            ref_pic_list_modification_flag_l0: false,
            ref_pic_list_modification_flag_l1: false,
            ref_pic_list_modification_l0: RefPicListModification::default(),
            ref_pic_list_modification_l1: RefPicListModification::default(),
            pred_weight_table: None,
            dec_ref_pic_marking: DecRefPicMarking::default(),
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

    /// Each condition of 7.4.1.2.4 on its own starts a new picture; the same header does not.
    #[test]
    fn every_7_4_1_2_4_condition_starts_a_new_picture() {
        type Change = fn(&mut SliceHeader, &mut bool, &mut u8);
        let base = header();
        let cases: [(&str, u8, bool, Change); 12] = [
            ("frame_num", 0, true, |h, _, _| h.frame_num = 2),
            ("pps id", 0, true, |h, _, _| h.pic_parameter_set_id = 1),
            ("field_pic_flag", 0, true, |h, _, _| h.field_pic_flag = true),
            ("nal_ref_idc to 0", 0, true, |_, _, r| *r = 0),
            ("nal_ref_idc 2 to 1", 0, false, |_, _, r| *r = 1),
            ("lsb under type 0", 0, true, |h, _, _| {
                h.pic_order_cnt_lsb = 5
            }),
            ("lsb under type 2", 2, false, |h, _, _| {
                h.pic_order_cnt_lsb = 5
            }),
            ("delta bottom, type 0", 0, true, |h, _, _| {
                h.delta_pic_order_cnt_bottom = 1
            }),
            ("delta[1], type 1", 1, true, |h, _, _| {
                h.delta_pic_order_cnt[1] = 1
            }),
            ("delta[0], type 0", 0, false, |h, _, _| {
                h.delta_pic_order_cnt[0] = 1
            }),
            ("IdrPicFlag", 0, true, |_, i, _| *i = true),
            ("first_mb only", 0, false, |h, _, _| h.first_mb_in_slice = 3),
        ];
        for (name, poc_type, want, change) in cases {
            let (mut h, mut idr, mut r) = (base.clone(), false, 2u8);
            change(&mut h, &mut idr, &mut r);
            let got = first_slice_of_new_picture(&sps(poc_type), (&base, false, 2), (&h, idr, r));
            assert_eq!(got, want, "{name}");
        }

        // bottom_field_flag counts only between two fields
        let mut top = base.clone();
        top.field_pic_flag = true;
        let mut bottom = top.clone();
        bottom.bottom_field_flag = true;
        let s = sps(0);
        assert!(first_slice_of_new_picture(
            &s,
            (&top, false, 2),
            (&bottom, false, 2)
        ));
        let mut frame_b = base.clone();
        frame_b.bottom_field_flag = true;
        assert!(!first_slice_of_new_picture(
            &s,
            (&base, false, 2),
            (&frame_b, false, 2)
        ));

        // idr_pic_id counts only between two IDR slices
        let mut other_idr = base.clone();
        other_idr.idr_pic_id = 1;
        assert!(first_slice_of_new_picture(
            &s,
            (&base, true, 3),
            (&other_idr, true, 3)
        ));
        assert!(!first_slice_of_new_picture(
            &s,
            (&base, false, 2),
            (&other_idr, false, 2)
        ));

        // The same picture under each condition that compares a field: two slices of one
        // field, of one POC type 1 picture, of one IDR picture
        assert!(!first_slice_of_new_picture(
            &s,
            (&bottom, false, 2),
            (&bottom, false, 2)
        ));
        let mut t1 = base.clone();
        t1.delta_pic_order_cnt = [3, -1];
        assert!(!first_slice_of_new_picture(
            &sps(1),
            (&t1, false, 2),
            (&t1, false, 2)
        ));
        assert!(!first_slice_of_new_picture(
            &s,
            (&other_idr, true, 3),
            (&other_idr, true, 3)
        ));
    }

    /// The two wrap conditions of 8-3 at their boundaries (MaxPicOrderCntLsb 16, half 8):
    /// MSB + Max when prevPicOrderCntLsb - lsb >= Max / 2, MSB - Max when
    /// lsb - prevPicOrderCntLsb > Max / 2; an IDR picture starts from (0, 0).
    #[test]
    fn type0_msb_wraps_at_exactly_half_forward_and_past_half_backward() {
        let poc = |prev: (i64, i64), lsb: u32, idr: bool| {
            let mut h = header();
            h.pic_order_cnt_lsb = lsb;
            let mut state = PocState {
                prev_pic_order_cnt_msb: prev.0,
                prev_pic_order_cnt_lsb: prev.1,
                ..PocState::default()
            };
            derive(&sps(0), &PocInput::new(&h, idr, 1), &mut state).value()
        };
        // forward: differences 7, 8, 9
        assert_eq!(poc((0, 9), 2, false), 2);
        assert_eq!(poc((0, 10), 2, false), 18);
        assert_eq!(poc((0, 11), 2, false), 18);
        assert_eq!(poc((32, 10), 2, false), 50);
        // backward: differences 7, 8, 9
        assert_eq!(poc((0, 2), 9, false), 9);
        assert_eq!(poc((0, 2), 10, false), 10);
        assert_eq!(poc((0, 2), 11, false), -5);
        assert_eq!(poc((32, 2), 10, false), 42);
        assert_eq!(poc((32, 2), 11, false), 27);
        // equal LSBs
        assert_eq!(poc((32, 2), 2, false), 34);
        // an IDR picture: prevPicOrderCntMsb = prevPicOrderCntLsb = 0 whatever came before, so
        // its LSB is compared with 0 (an LSB past half gives a negative count, as 8-3 says)
        assert_eq!(poc((32, 10), 2, true), 2);
        assert_eq!(poc((32, 2), 8, true), 8);
        assert_eq!(poc((32, 2), 11, true), -5);
    }

    #[test]
    fn a_field_has_only_its_own_count() {
        for (bottom_field_flag, top, bottom) in [(false, true, false), (true, false, true)] {
            let mut h = header();
            h.field_pic_flag = true;
            h.bottom_field_flag = bottom_field_flag;
            let cnt = derive(
                &sps(0),
                &PocInput::new(&h, true, 1),
                &mut PocState::default(),
            );
            assert_eq!((cnt.top.is_some(), cnt.bottom.is_some()), (top, bottom));
        }
        let cnt = derive(
            &sps(0),
            &PocInput::new(&header(), true, 1),
            &mut PocState::default(),
        );
        assert!(cnt.top.is_some() && cnt.bottom.is_some());
    }

    #[test]
    fn invalid_poc_type_gives_zero_and_leaves_the_state() {
        let mut state = PocState {
            prev_pic_order_cnt_msb: 32,
            prev_pic_order_cnt_lsb: 3,
            prev_frame_num_offset: 16,
            prev_frame_num: 7,
        };
        let before = state;
        let cnt = derive(&sps(3), &PocInput::new(&header(), false, 2), &mut state);
        assert_eq!(cnt.value(), 0);
        assert_eq!(state, before);
    }

    #[test]
    fn pic_order_cnt_value_and_reset() {
        let frame = PicOrderCnt {
            top: Some(12),
            bottom: Some(8),
        };
        assert_eq!(frame.value(), 8);
        assert_eq!(
            after_mmco5(frame),
            PicOrderCnt {
                top: Some(4),
                bottom: Some(0)
            }
        );
        let top = PicOrderCnt {
            top: Some(6),
            bottom: None,
        };
        assert_eq!(after_mmco5(top).value(), 0);
        let bottom = PicOrderCnt {
            top: None,
            bottom: Some(-5),
        };
        assert_eq!(bottom.value(), -5);
        assert_eq!(after_mmco5(bottom).bottom, Some(0));
        let none = PicOrderCnt {
            top: None,
            bottom: None,
        };
        assert_eq!(none.value(), 0);
        assert_eq!(to_i32(i64::MAX), i32::MAX);
        assert_eq!(to_i32(i64::MIN), i32::MIN);
        assert_eq!(to_i32(-7), -7);
    }

    /// A hand-built Sps whose num_ref_frames_in_pic_order_cnt_cycle exceeds offset_for_ref_frame
    /// (parse_sps never builds one): the cycle is cut to the entries there are.
    #[test]
    fn type1_cycle_longer_than_its_offsets_uses_the_offsets_there_are() {
        let mut s = sps(1);
        s.num_ref_frames_in_pic_order_cnt_cycle = 5;
        s.offset_for_ref_frame = vec![3];
        let mut state = PocState::default();
        let mut h = header();
        h.frame_num = 2;
        let cnt = derive(&s, &PocInput::new(&h, false, 2), &mut state);
        // absFrameNum 2, one-entry cycle: 1 * 3 + 3
        assert_eq!(cnt.value(), 6);
    }

    #[test]
    fn type1_picks_the_offset_of_frame_num_in_cycle() {
        let mut s = sps(1);
        s.num_ref_frames_in_pic_order_cnt_cycle = 3;
        s.offset_for_ref_frame = vec![3, 5, 7];
        let mut h = header();
        h.frame_num = 2;
        let cnt = derive(&s, &PocInput::new(&h, false, 2), &mut PocState::default());
        // absFrameNum 2: frameNumInPicOrderCntCycle 1, so offsets 0 and 1 (8-9, 8-10)
        assert_eq!(cnt.value(), 3 + 5);
    }
}
