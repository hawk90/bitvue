//! Slice-data walk that turns a slice NAL into macroblocks.

use crate::bitreader::BitReader;
use crate::nal::{NalUnit, NalUnitType};
use crate::pps::Pps;
use crate::slice::{parse_partition_a_header_reader, parse_slice_header_reader, SliceType};
use crate::sps::Sps;
use bitvue_engine::BitvueError;
use std::collections::HashMap;

use super::cabac::*;
use super::cavlc::*;
use super::types::*;

/// Parse macroblocks from slice data.
///
/// Parses the slice header to determine slice type and entropy mode, then:
/// - For CAVLC-coded P slices: extracts skip/non-skip MB classification and
///   motion vectors for P_L0_16x16 blocks.
/// - For CABAC or I slices: classifies MBs by slice type without MV data.
///
/// Note: CAVLC residual parsing is not implemented, so after the first
/// non-skip MB the scan stops and remaining MBs get type-based defaults.
pub(super) fn parse_slice_macroblocks(
    nal: &NalUnit,
    sps_map: &HashMap<u8, Sps>,
    pps_map: &HashMap<u8, Pps>,
    fallback_sps: &Sps,
    fallback_qp: i16,
) -> Result<Vec<Macroblock>, BitvueError> {
    let nal_type = nal.header.nal_unit_type;
    let nal_ref_idc = nal.header.nal_ref_idc;

    // Parse the real slice header to get slice type, QP, and entropy mode. A slice data
    // partition A has slice_id after it (7.3.2.9.1), and its macroblock layers leave the
    // residual to partitions B and C (category 3 and 4 syntax elements, 7.2).
    let partition_a = nal_type == NalUnitType::SliceDataA;
    let mut reader = BitReader::new(&nal.payload);
    let parsed = if partition_a {
        parse_partition_a_header_reader(&mut reader, sps_map, pps_map, nal_ref_idc).map(|(h, _)| h)
    } else {
        parse_slice_header_reader(&mut reader, sps_map, pps_map, nal_type, nal_ref_idc)
    };
    let header = match parsed {
        Ok(h) => h,
        Err(_) => {
            // Fall back to dimension-based scaffold
            return Ok(build_scaffold_mbs(nal_type, fallback_sps, fallback_qp));
        }
    };
    let residual_in_nal = !partition_a;

    let pps = match pps_map.get(&header.pic_parameter_set_id) {
        Some(p) => p,
        None => {
            // Unlike the slice-header-parse-failure fallback above, the header (and its real
            // slice_type) is already known here -- build_typed_mbs uses it to distinguish
            // B-slices (B16x16) from P-slices (PLuma), which build_scaffold_mbs can't do (it
            // only sees nal_type, which conflates every non-IDR slice into PLuma regardless of
            // whether it's actually a B slice).
            let pic_width_in_mbs = fallback_sps.pic_width_in_mbs_minus1 + 1;
            let total_mbs = pic_width_in_mbs * (fallback_sps.pic_height_in_map_units_minus1 + 1);
            return Ok(build_typed_mbs(
                header.slice_type,
                0,
                total_mbs,
                pic_width_in_mbs,
                fallback_qp,
            ));
        }
    };
    let sps = match sps_map.get(&pps.seq_parameter_set_id) {
        Some(s) => s,
        None => fallback_sps,
    };

    // header.qp() saturates; the parser already holds SliceQPY to -QpBdOffsetY..=51.
    let slice_qp = header.qp(pps).clamp(0, 51) as i16;
    let pic_width_in_mbs = sps.pic_width_in_mbs_minus1 + 1;
    let pic_height_in_mbs = sps.pic_height_in_map_units_minus1 + 1;
    let total_mbs = pic_width_in_mbs * pic_height_in_mbs;
    let slice_type = header.slice_type;

    // CABAC: decode mb_skip_flag for each MB using the correct context model.
    // Full residual/MV decoding is not implemented, but skip classification is correct.
    if pps.entropy_coding_mode_flag {
        // The reader is positioned at the first byte after the slice header.
        // Extract remaining bytes for the CABAC decoder.
        let bit_offset = reader.bit_position();
        let byte_offset = bit_offset / 8;
        let payload_after_header = nal.payload.get(byte_offset..).unwrap_or(&[]);
        return Ok(parse_cabac_slice_mbs(
            payload_after_header,
            header.first_mb_in_slice,
            total_mbs,
            pic_width_in_mbs,
            slice_qp,
            slice_type,
            header.cabac_init_idc,
        ));
    }

    // CAVLC parsing
    let slice = CavlcSlice {
        slice_type,
        num_ref_l0: header.num_ref_idx_l0_active_minus1,
        residual_in_nal,
        total_mbs,
        pic_width_in_mbs,
        slice_qp,
    };
    Ok(parse_cavlc_slice_mbs(
        &mut reader,
        &slice,
        header.first_mb_in_slice,
    ))
}

/// What the CAVLC macroblock walk needs from the slice header and its parameter sets.
#[derive(Clone, Copy)]
struct CavlcSlice {
    slice_type: SliceType,
    num_ref_l0: u32,
    /// False in a slice data partition A: the residual is in partitions B and C.
    residual_in_nal: bool,
    total_mbs: u32,
    pic_width_in_mbs: u32,
    slice_qp: i16,
}

/// CAVLC slice_data() (7.3.4) from `first_mb`: mb_skip_run, then for each non-skipped
/// macroblock mb_type and the L0 mb_pred()/sub_mb_pred() of a P_L0_16x16, P_L0_L0_16x8/8x16
/// or P_8x8/P_8x8ref0 macroblock. The walk stops at a read failure, at any other macroblock
/// type, or at a residual it cannot skip; the macroblocks after that get slice-type defaults.
fn parse_cavlc_slice_mbs(
    reader: &mut BitReader,
    slice: &CavlcSlice,
    first_mb: u32,
) -> Vec<Macroblock> {
    let CavlcSlice {
        slice_type,
        num_ref_l0,
        residual_in_nal,
        total_mbs,
        pic_width_in_mbs,
        slice_qp,
    } = *slice;
    let mut mbs = Vec::with_capacity(total_mbs as usize);
    let mut mb_addr = first_mb;

    while mb_addr < total_mbs {
        // For P/B slices: read mb_skip_run (ue)
        if !slice_type.is_intra() {
            let mb_skip_run = match reader.read_ue() {
                Ok(v) => v,
                Err(_) => break,
            };
            push_skip_run(&mut mbs, &mut mb_addr, mb_skip_run, slice);
            if mb_addr >= total_mbs {
                break;
            }
        }

        // Parse mb_type for this non-skip MB
        let mb_type_raw = match reader.read_ue() {
            Ok(v) => v,
            Err(_) => break,
        };
        let mb_type = decode_p_mb_type(mb_type_raw, slice_type);
        let mb = Macroblock::at(mb_addr, pic_width_in_mbs, mb_type, false, slice_qp);

        let prediction = match mb_type_raw {
            _ if slice_type.is_intra() => None,
            0 => Some(read_p_l0_16x16_pred(reader, num_ref_l0)),
            1 | 2 => Some(read_p_l0_16x8_8x16_pred(reader, num_ref_l0)),
            3 | 4 => Some(read_p_8x8_sub_mb_pred(reader, num_ref_l0)),
            _ => None,
        };
        let Some(prediction) = prediction else {
            // Non-P16x16/P16x8/P8x16/P8x8 non-skip MB: emit without MV, cannot parse further.
            mbs.push(mb);
            mb_addr += 1;
            break;
        };
        let Some((mv, ref_idx)) = prediction else {
            break;
        };

        // Emit this MB then try to advance past its CAVLC residuals.
        // CBP index 0 means no coded blocks (CBP=0): most common in P-frames.
        // If skip succeeds we continue parsing; otherwise scaffold the rest.
        mbs.push(Macroblock {
            mv_l0: Some(mv),
            ref_idx_l0: Some(ref_idx.min(127) as i8),
            ..mb
        });
        mb_addr += 1;
        if !try_skip_cavlc_residuals(reader, residual_in_nal) {
            break;
        }
    }

    // Fill remaining MBs with slice-type defaults (no MV data)
    let default_type = slice_default_mb_type(slice_type);
    while mb_addr < total_mbs {
        mbs.push(Macroblock::at(
            mb_addr,
            pic_width_in_mbs,
            default_type,
            false,
            slice_qp,
        ));
        mb_addr += 1;
    }

    mbs
}

/// The `mb_skip_run` skipped macroblocks (P_Skip or B_Skip) from `*mb_addr`, up to the end of
/// the picture.
fn push_skip_run(
    mbs: &mut Vec<Macroblock>,
    mb_addr: &mut u32,
    mb_skip_run: u32,
    slice: &CavlcSlice,
) {
    let skip_type = if slice.slice_type.is_b() {
        MbType::BSkip
    } else {
        MbType::PSkip
    };
    for _ in 0..mb_skip_run {
        if *mb_addr >= slice.total_mbs {
            return;
        }
        mbs.push(Macroblock::at(
            *mb_addr,
            slice.pic_width_in_mbs,
            skip_type,
            true,
            slice.slice_qp,
        ));
        *mb_addr += 1;
    }
}

/// ref_idx_l0 as te(v) (9.1.2) with range `num_ref_l0` (num_ref_idx_l0_active_minus1): absent
/// (0) for range 0, one inverted bit for range 1, ue(v) otherwise. `None` on a read failure.
fn read_te_ref_idx(reader: &mut BitReader, num_ref_l0: u32) -> Option<u32> {
    if num_ref_l0 == 0 {
        Some(0)
    } else if num_ref_l0 == 1 {
        reader.read_bit().ok().map(|b| if b { 0 } else { 1 })
    } else {
        reader.read_ue().ok()
    }
}

/// One mvd_l0 pair: horizontal then vertical, se(v). `None` on a read failure.
fn read_mvd_pair(reader: &mut BitReader) -> Option<(i32, i32)> {
    let mvd_x = reader.read_se().ok()?;
    let mvd_y = reader.read_se().ok()?;
    Some((mvd_x, mvd_y))
}

/// mb_pred() of P_L0_16x16 (7.3.5.1): ref_idx_l0[0], then mvd_l0[0]. Returns the MVD and the
/// reference index; `None` on a read failure.
fn read_p_l0_16x16_pred(reader: &mut BitReader, num_ref_l0: u32) -> Option<(MotionVector, u32)> {
    // te(num_ref_l0): read reference index
    let ref_idx = read_te_ref_idx(reader, num_ref_l0)?;
    // mvd_l0[0][0]: horizontal then vertical, SE-coded
    let (mvd_x, mvd_y) = read_mvd_pair(reader)?;
    Some((MotionVector::new(mvd_x, mvd_y), ref_idx))
}

/// mb_pred() of P_L0_L0_16x8 / P_L0_L0_8x16 (7.3.5.1): two ref_idx_l0, then two mvd_l0 pairs.
/// Returns the mean of the two MVDs and the first reference index; `None` on a read failure.
fn read_p_l0_16x8_8x16_pred(
    reader: &mut BitReader,
    num_ref_l0: u32,
) -> Option<(MotionVector, u32)> {
    // Read 2 reference indices (te() per partition).
    let mut ref_idxs = [0u32; 2];
    for slot in &mut ref_idxs {
        *slot = read_te_ref_idx(reader, num_ref_l0)?;
    }
    // Read 2 MVD pairs.
    let mut sum_x = 0i32;
    let mut sum_y = 0i32;
    for _ in 0..2 {
        let (mvd_x, mvd_y) = read_mvd_pair(reader)?;
        sum_x += mvd_x;
        sum_y += mvd_y;
    }
    Some((MotionVector::new(sum_x / 2, sum_y / 2), ref_idxs[0]))
}

/// sub_mb_pred() of P_8x8 / P_8x8ref0 (7.3.5.2): four sub_mb_type, four ref_idx_l0, then the
/// mvd_l0 pairs of every sub-macroblock partition. Returns the mean of the MVDs and the first
/// reference index; `None` on a read failure.
fn read_p_8x8_sub_mb_pred(reader: &mut BitReader, num_ref_l0: u32) -> Option<(MotionVector, u32)> {
    // Read 4 sub_mb_type values (ue each).
    let mut sub_mb_types = [0u32; 4];
    for smt in &mut sub_mb_types {
        *smt = reader.read_ue().ok()?;
    }
    // Read 4 reference indices (te() each). Skip if B-slice (L1 sub_mb_types
    // would also need reading, but we only track L0 for simplicity).
    let mut first_ref = 0u32;
    for i in 0..4 {
        let ref_idx = read_te_ref_idx(reader, num_ref_l0)?;
        if i == 0 {
            first_ref = ref_idx;
        }
    }
    // Read MVDs: count per sub-partition depends on sub_mb_type.
    let mut sum_x = 0i32;
    let mut sum_y = 0i32;
    let mut total_mvd_count = 0i32;
    for &smt in &sub_mb_types {
        for _ in 0..p_sub_mb_partition_count(smt) {
            let (mvd_x, mvd_y) = read_mvd_pair(reader)?;
            sum_x += mvd_x;
            sum_y += mvd_y;
            total_mvd_count += 1;
        }
    }
    let avg_x = if total_mvd_count > 0 {
        sum_x / total_mvd_count
    } else {
        0
    };
    let avg_y = if total_mvd_count > 0 {
        sum_y / total_mvd_count
    } else {
        0
    };
    Some((MotionVector::new(avg_x, avg_y), first_ref))
}

/// NumSubMbPart of a P sub_mb_type (Table 7-17): P_L0_8x8=0 → 1, P_L0_8x4=1 → 2,
/// P_L0_4x8=2 → 2, P_L0_4x4=3 → 4.
fn p_sub_mb_partition_count(sub_mb_type: u32) -> u32 {
    match sub_mb_type {
        0 => 1,
        1 | 2 => 2,
        3 => 4,
        _ => 1, // unknown: treat as 1 to avoid stalling
    }
}

/// The macroblock type given to the macroblocks a walk could not read: I16x16 in I and SI
/// slices, B16x16 in B slices, PLuma otherwise.
pub(super) fn slice_default_mb_type(slice_type: SliceType) -> MbType {
    match slice_type {
        SliceType::I | SliceType::Si => MbType::I16x16,
        SliceType::B => MbType::B16x16,
        _ => MbType::PLuma,
    }
}

/// Decode P-slice mb_type from raw ue value.
pub(super) fn decode_p_mb_type(raw: u32, slice_type: SliceType) -> MbType {
    if slice_type.is_intra() {
        // I slice mb_type table
        return match raw {
            0 => MbType::I4x4,
            25 => MbType::IPCM,
            _ => MbType::I16x16,
        };
    }
    // P slice: 0=P16x16, 1=P16x8, 2=P8x16, 3=P8x8, 4=P8x8ref0, 5+=I
    // B slice: 0=BDirect, 1=B16x16, 2=B16x8, 3=B8x16, 4=B8x8, 5+=I
    if slice_type.is_b() {
        return match raw {
            0 => MbType::BDirect,
            1 => MbType::B16x16,
            2..=22 => MbType::B16x8,
            23 => MbType::B8x8,
            _ => MbType::I16x16,
        };
    }
    match raw {
        0 => MbType::PLuma,     // P_L0_16x16
        1 | 2 => MbType::PLuma, // P_L0_L0_16x8 / 8x16
        3 | 4 => MbType::P8x8,
        _ => MbType::I16x16, // I MB in P slice (raw >= 5, subtract 5 for I table)
    }
}

// ---------------------------------------------------------------------------
// Minimal H.264 CABAC decoder — used for mb_skip_flag detection in P/B slices.
// Full residual decoding is not implemented; we only read skip flags so that
// CABAC-coded slices report correct skip/non-skip MB classification.
// ---------------------------------------------------------------------------

/// Build scaffold MBs based only on NAL unit type (no slice header parsed).
pub(super) fn build_scaffold_mbs(nal_type: NalUnitType, sps: &Sps, qp: i16) -> Vec<Macroblock> {
    let pic_width_in_mbs = sps.pic_width_in_mbs_minus1 + 1;
    let total_mbs = pic_width_in_mbs * (sps.pic_height_in_map_units_minus1 + 1);
    let mb_type = if nal_type == NalUnitType::IdrSlice {
        MbType::I16x16
    } else {
        MbType::PLuma
    };
    (0..total_mbs)
        .map(|mb_addr| Macroblock::at(mb_addr, pic_width_in_mbs, mb_type, false, qp))
        .collect()
}

/// Build MBs using correct slice type (no MV data).
pub(super) fn build_typed_mbs(
    slice_type: SliceType,
    first_mb: u32,
    total_mbs: u32,
    width: u32,
    qp: i16,
) -> Vec<Macroblock> {
    let mb_type = slice_default_mb_type(slice_type);
    (first_mb..total_mbs)
        .map(|mb_addr| Macroblock::at(mb_addr, width, mb_type, false, qp))
        .collect()
}
