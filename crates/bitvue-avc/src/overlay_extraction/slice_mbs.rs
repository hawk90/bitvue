//! Slice-data walk that turns a slice NAL unit into the macroblocks it actually read.
//!
//! The walk follows slice_data() (7.3.4) only as far as it implements the syntax, and reports
//! only the macroblocks it read. It used to pad every slice up to the end of the picture with
//! macroblocks of a type guessed from the slice type and the slice QP, and a slice whose header
//! did not parse with macroblocks guessed from the NAL unit type (#1130): a frame that was not
//! decoded looked like a uniform frame.
//!
//! CAVLC: every mb_skip_run, and the macroblock_layer() of every inter macroblock (P and B,
//! including P_8x8 / B_8x8 sub_mb_pred) up to and including mb_qp_delta. The walk stops after an
//! intra macroblock's mb_type (mb_pred of intra macroblocks is not read) and after the
//! mb_qp_delta of a macroblock whose residual() is in the NAL unit (residual blocks are not
//! parsed, #1105). In a slice data partition A the residual is in partitions B and C, so the walk
//! can read every inter macroblock of the slice.
//!
//! CABAC: see [`super::cabac`]; only leading skipped macroblocks.
//!
//! Not walked at all (no macroblocks): MBAFF frames (mb_field_decoding_flag and macroblock-pair
//! addressing), slice groups (FMO: NextMbAddress needs the map), SI slices.

use crate::bitreader::BitReader;
use crate::nal::{NalUnit, NalUnitType};
use crate::pps::Pps;
use crate::slice::{
    parse_partition_a_header_reader, parse_slice_header_reader, SliceHeader, SliceType,
};
use crate::sps::Sps;
use bitvue_engine::BitvueError;
use std::collections::HashMap;

use super::cabac::walk_cabac_skip_run;
use super::cavlc::inter_cbp;
use super::types::*;

/// What the walk read from one slice.
#[derive(Debug, Clone)]
pub(super) struct SliceWalk {
    /// The slice header.
    pub(super) header: SliceHeader,
    /// PicWidthInMbs and PicSizeInMbs of the picture the slice belongs to (7-13, 7-19).
    pub(super) pic_width_in_mbs: u32,
    pub(super) pic_size_in_mbs: u32,
    /// The macroblocks read, in decoding order from first_mb_in_slice (consecutive addresses).
    /// A macroblock the walk did not reach is not here.
    pub(super) mbs: Vec<Macroblock>,
    /// Every macroblock of the slice was read and the slice data ends at
    /// rbsp_slice_trailing_bits() (CAVLC: more_rbsp_data() false exactly at the
    /// rbsp_stop_one_bit; CABAC: end_of_slice_flag 1 with the stop bit as the last bit read).
    pub(super) complete: bool,
}

/// Walk the slice data of `nal` (a coded slice or slice data partition A) with the parameter
/// sets in `sps_map` / `pps_map`.
///
/// An error when the slice header does not parse, its parameter sets are missing, or the slice
/// is of a kind the walk does not follow (MBAFF, slice groups, SI): no macroblock of it is
/// decoded, and none is made up.
pub(super) fn parse_slice_macroblocks(
    nal: &NalUnit,
    sps_map: &HashMap<u8, Sps>,
    pps_map: &HashMap<u8, Pps>,
) -> Result<SliceWalk, BitvueError> {
    let nal_type = nal.header.nal_unit_type;
    let nal_ref_idc = nal.header.nal_ref_idc;
    let err = |what: String| BitvueError::Decode(what);

    // A slice data partition A has slice_id after its header (7.3.2.9.1), and its macroblock
    // layers leave the residual to partitions B and C (category 3 and 4 syntax elements, 7.2).
    let partition_a = nal_type == NalUnitType::SliceDataA;
    let mut reader = BitReader::new(&nal.payload);
    let header = if partition_a {
        parse_partition_a_header_reader(&mut reader, sps_map, pps_map, nal_ref_idc).map(|(h, _)| h)
    } else {
        parse_slice_header_reader(&mut reader, sps_map, pps_map, nal_type, nal_ref_idc)
    }
    .map_err(|e| err(format!("slice header: {e}")))?;
    let pps = pps_map
        .get(&header.pic_parameter_set_id)
        .ok_or_else(|| err(format!("no PPS {}", header.pic_parameter_set_id)))?;
    let sps = sps_map
        .get(&pps.seq_parameter_set_id)
        .ok_or_else(|| err(format!("no SPS {}", pps.seq_parameter_set_id)))?;

    let (pic_width_in_mbs, pic_height_in_mbs) = picture_size_in_mbs(sps, header.field_pic_flag);
    let pic_size_in_mbs = pic_width_in_mbs
        .checked_mul(pic_height_in_mbs)
        .ok_or_else(|| err("PicSizeInMbs overflows u32".into()))?;
    if sps.mb_adaptive_frame_field_flag && !header.field_pic_flag {
        return Err(err("MBAFF frame: not walked".into()));
    }
    if pps.num_slice_groups_minus1 > 0 {
        return Err(err("slice groups: not walked".into()));
    }
    if header.slice_type == SliceType::Si {
        return Err(err("SI slice: not walked".into()));
    }

    // SliceQPY (7-30); the header parser holds it to -QpBdOffsetY..=51.
    let slice_qp = header.qp(pps);
    let first_mb = header.first_mb_in_slice;
    let mut walk = SliceWalk {
        header: header.clone(),
        pic_width_in_mbs,
        pic_size_in_mbs,
        mbs: Vec::new(),
        complete: false,
    };
    if first_mb >= pic_size_in_mbs {
        return Ok(walk);
    }

    if pps.entropy_coding_mode_flag {
        if header.slice_type.is_intra() {
            return Ok(walk);
        }
        // cabac_alignment_one_bit until byte aligned (7.3.4); the header parser stops before them.
        while !reader.is_byte_aligned() {
            if !reader.read_bit().unwrap_or(false) {
                return Ok(walk);
            }
        }
        let start = reader.bit_position() / 8;
        let qp = slice_qp as i16;
        let mbs = &mut walk.mbs;
        walk.complete = walk_cabac_skip_run(
            &nal.payload,
            start,
            first_mb,
            pic_size_in_mbs,
            header.slice_type.is_b(),
            header.cabac_init_idc,
            slice_qp,
            |mb_addr| mbs.push(skipped_mb(mb_addr, pic_width_in_mbs, &header, qp)),
        );
        return Ok(walk);
    }

    let slice = CavlcSlice {
        slice_type: header.slice_type,
        num_ref: [
            header.num_ref_idx_l0_active_minus1,
            header.num_ref_idx_l1_active_minus1,
        ],
        residual_in_nal: !partition_a,
        chroma_array_type: chroma_array_type(sps),
        transform_8x8_mode: pps.transform_8x8_mode_flag,
        direct_8x8_inference: sps.direct_8x8_inference_flag,
        qp_bd_offset: 6 * i32::from(sps.bit_depth_luma_minus8),
        pic_width_in_mbs,
        pic_size_in_mbs,
        header: &header,
    };
    walk.complete = walk_cavlc_slice(&mut reader, &slice, first_mb, slice_qp, &mut walk.mbs);
    Ok(walk)
}

/// PicWidthInMbs and PicHeightInMbs (7-13, 7-17, 7-18) of a frame or field picture.
pub(super) fn picture_size_in_mbs(sps: &Sps, field_pic_flag: bool) -> (u32, u32) {
    let width = sps.pic_width_in_mbs_minus1.saturating_add(1);
    let map_units = sps.pic_height_in_map_units_minus1.saturating_add(1);
    let frame_height = if sps.frame_mbs_only_flag {
        map_units
    } else {
        map_units.saturating_mul(2)
    };
    let height = if field_pic_flag {
        frame_height / 2
    } else {
        frame_height
    };
    (width, height)
}

/// ChromaArrayType (7.4.2.1.1).
fn chroma_array_type(sps: &Sps) -> u8 {
    if sps.separate_colour_plane_flag {
        0
    } else {
        sps.chroma_format_idc as u8
    }
}

/// A skipped macroblock (P_Skip or B_Skip) at QP_Y,PRED. P_Skip predicts from refIdxL0 0
/// (8.4.1.1); B_Skip's references come from direct prediction, which is not derived.
fn skipped_mb(mb_addr: u32, pic_width_in_mbs: u32, header: &SliceHeader, qp: i16) -> Macroblock {
    if header.slice_type.is_b() {
        Macroblock::at(mb_addr, pic_width_in_mbs, MbType::BSkip, true, Some(qp))
    } else {
        Macroblock {
            ref_idx_l0: Some(0),
            ..Macroblock::at(mb_addr, pic_width_in_mbs, MbType::PSkip, true, Some(qp))
        }
    }
}

/// What the CAVLC macroblock walk needs from the slice header and its parameter sets.
struct CavlcSlice<'a> {
    slice_type: SliceType,
    /// num_ref_idx_l0_active_minus1, num_ref_idx_l1_active_minus1.
    num_ref: [u32; 2],
    /// False in a slice data partition A: the residual is in partitions B and C.
    residual_in_nal: bool,
    chroma_array_type: u8,
    transform_8x8_mode: bool,
    direct_8x8_inference: bool,
    /// QpBdOffsetY (7-4).
    qp_bd_offset: i32,
    pic_width_in_mbs: u32,
    pic_size_in_mbs: u32,
    header: &'a SliceHeader,
}

/// How reading one macroblock_layer() ended.
enum MbRead {
    /// Read to its end: the walk goes on.
    Next(Macroblock),
    /// The macroblock's fields are known (`qp` may be `None`), but the walk cannot go past it.
    Last(Macroblock),
    /// A syntax element did not read or is out of its range: the macroblock is not reported.
    Failed,
}

/// CAVLC slice_data() (7.3.4) from `first_mb` (below PicSizeInMbs). Pushes every macroblock it
/// reads onto `mbs` and returns whether the slice data was read to its end.
fn walk_cavlc_slice(
    reader: &mut BitReader,
    slice: &CavlcSlice,
    first_mb: u32,
    slice_qp: i32,
    mbs: &mut Vec<Macroblock>,
) -> bool {
    let total = slice.pic_size_in_mbs;
    let mut mb_addr = first_mb;
    // QP_Y,PRED: SliceQPY for the first macroblock of the slice (7.4.5).
    let mut qp = slice_qp;
    loop {
        if !slice.slice_type.is_intra() {
            let Ok(run) = reader.read_ue() else {
                return false;
            };
            // mb_skip_run ranges over 0..=PicSizeInMbs - CurrMbAddr (7.4.4).
            if run > total - mb_addr {
                return false;
            }
            for _ in 0..run {
                mbs.push(skipped_mb(
                    mb_addr,
                    slice.pic_width_in_mbs,
                    slice.header,
                    qp as i16,
                ));
                mb_addr += 1;
            }
            if run > 0 && !reader.more_rbsp_data() {
                return ends_at_trailing_bits(reader);
            }
        }
        if mb_addr >= total {
            // more data than macroblocks left in the picture
            return false;
        }
        match cavlc_macroblock(reader, slice, mb_addr, &mut qp) {
            MbRead::Next(mb) => mbs.push(mb),
            MbRead::Last(mb) => {
                mbs.push(mb);
                return false;
            }
            MbRead::Failed => return false,
        }
        mb_addr += 1;
        if !reader.more_rbsp_data() {
            return ends_at_trailing_bits(reader);
        }
    }
}

/// more_rbsp_data() is false: the slice data ends here if the reader stands exactly at the
/// rbsp_stop_one_bit, not past it.
fn ends_at_trailing_bits(reader: &BitReader) -> bool {
    reader
        .expect_rbsp_trailing_bits("slice_data()", crate::error::AvcError::BitstreamError)
        .is_ok()
}

/// Prediction list use of a macroblock or sub-macroblock partition (Tables 7-13, 7-14, 7-18).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Pred {
    L0,
    L1,
    Bi,
    Direct,
}

impl Pred {
    fn uses(self, list: usize) -> bool {
        match self {
            Pred::L0 => list == 0,
            Pred::L1 => list == 1,
            Pred::Bi => true,
            Pred::Direct => false,
        }
    }
}

/// What mb_pred() / sub_mb_pred() of an inter mb_type reads.
enum InterSyntax {
    /// mb_pred() with these partitions (Pred::Direct for B_Direct_16x16: nothing is read).
    Parts(Vec<Pred>),
    /// sub_mb_pred() (P_8x8, P_8x8ref0, B_8x8); `ref0` for P_8x8ref0 (no ref_idx_l0).
    Sub { ref0: bool },
}

/// mb_type of a P or SP slice (Table 7-13, then Table 7-11 from 5).
fn p_mb_type(raw: u32) -> Option<(MbType, Option<InterSyntax>)> {
    let parts = |n| Some(InterSyntax::Parts(vec![Pred::L0; n]));
    Some(match raw {
        0 => (MbType::PLuma, parts(1)),
        1 | 2 => (MbType::PLuma, parts(2)),
        3 => (MbType::P8x8, Some(InterSyntax::Sub { ref0: false })),
        4 => (MbType::P8x8, Some(InterSyntax::Sub { ref0: true })),
        _ => (i_mb_type(raw - 5)?, None),
    })
}

/// mb_type of a B slice (Table 7-14, then Table 7-11 from 23).
fn b_mb_type(raw: u32) -> Option<(MbType, Option<InterSyntax>)> {
    use Pred::*;
    // Partition predictions of mb_type 4..=21, two per pair (16x8, 8x16).
    const PAIRS: [(Pred, Pred); 9] = [
        (L0, L0),
        (L1, L1),
        (L0, L1),
        (L1, L0),
        (L0, Bi),
        (L1, Bi),
        (Bi, L0),
        (Bi, L1),
        (Bi, Bi),
    ];
    Some(match raw {
        0 => (MbType::BDirect, Some(InterSyntax::Parts(vec![Direct]))),
        1..=3 => {
            let p = [L0, L1, Bi][raw as usize - 1];
            (MbType::B16x16, Some(InterSyntax::Parts(vec![p])))
        }
        4..=21 => {
            let (a, b) = PAIRS[(raw as usize - 4) / 2];
            let t = if raw.is_multiple_of(2) {
                MbType::B16x8
            } else {
                MbType::B8x16
            };
            (t, Some(InterSyntax::Parts(vec![a, b])))
        }
        22 => (MbType::B8x8, Some(InterSyntax::Sub { ref0: false })),
        _ => (i_mb_type(raw - 23)?, None),
    })
}

/// mb_type of an I macroblock (Table 7-11): I_NxN, I_16x16_*, I_PCM.
fn i_mb_type(raw: u32) -> Option<MbType> {
    match raw {
        0 => Some(MbType::I4x4),
        1..=24 => Some(MbType::I16x16),
        25 => Some(MbType::IPCM),
        _ => None,
    }
}

/// Prediction and NumSubMbPart of a sub_mb_type (Tables 7-17, 7-18).
fn sub_mb_type(b_slice: bool, raw: u32) -> Option<(Pred, u32)> {
    use Pred::*;
    if !b_slice {
        return match raw {
            0 => Some((L0, 1)),
            1 | 2 => Some((L0, 2)),
            3 => Some((L0, 4)),
            _ => None,
        };
    }
    match raw {
        0 => Some((Direct, 4)),
        1 => Some((L0, 1)),
        2 => Some((L1, 1)),
        3 => Some((Bi, 1)),
        4 | 5 => Some((L0, 2)),
        6 | 7 => Some((L1, 2)),
        8 | 9 => Some((Bi, 2)),
        10 => Some((L0, 4)),
        11 => Some((L1, 4)),
        12 => Some((Bi, 4)),
        _ => None,
    }
}

/// ref_idx_lX as te(v) (9.1.2) with range `num_ref_minus1`: one inverted bit for range 1,
/// ue(v) otherwise. `None` on a read failure or a value above the range.
fn read_te_ref_idx(reader: &mut BitReader, num_ref_minus1: u32) -> Option<u32> {
    let v = if num_ref_minus1 == 1 {
        u32::from(!reader.read_bit().ok()?)
    } else {
        reader.read_ue().ok()?
    };
    (v <= num_ref_minus1).then_some(v)
}

/// One mvd_lX pair: horizontal then vertical, se(v). `None` on a read failure.
fn read_mvd_pair(reader: &mut BitReader) -> Option<MotionVector> {
    let x = reader.read_se().ok()?;
    let y = reader.read_se().ok()?;
    Some(MotionVector::new(x, y))
}

/// What mb_pred() / sub_mb_pred() gave the macroblock: first ref_idx and mvd per list.
#[derive(Default)]
struct Motion {
    ref_idx: [Option<i8>; 2],
    mvd: [Option<MotionVector>; 2],
    /// noSubMbPartSizeLessThan8x8Flag (7.3.5).
    no_sub_lt_8x8: bool,
}

/// ref_idx_lX of `preds`, each present when more than one reference is active (7.3.5.1, frame
/// or field picture without MBAFF: mb_field_decoding_flag equals field_pic_flag); an absent one
/// is 0 (7.4.5.1). Returns the first.
fn read_ref_idxs(
    reader: &mut BitReader,
    preds: &[Pred],
    list: usize,
    num_ref_minus1: u32,
    read: bool,
) -> Option<Option<i8>> {
    let mut first = None;
    for _ in preds.iter().filter(|p| p.uses(list)) {
        let v = if read && num_ref_minus1 > 0 {
            read_te_ref_idx(reader, num_ref_minus1)?
        } else {
            0
        };
        first.get_or_insert(v.min(127) as i8);
    }
    Some(first)
}

/// mb_pred() of an inter macroblock with partitions `preds` (7.3.5.1).
fn read_mb_pred(reader: &mut BitReader, slice: &CavlcSlice, preds: &[Pred]) -> Option<Motion> {
    let mut m = Motion {
        no_sub_lt_8x8: true,
        ..Motion::default()
    };
    for list in 0..2 {
        m.ref_idx[list] = read_ref_idxs(reader, preds, list, slice.num_ref[list], true)?;
    }
    for (list, first) in m.mvd.iter_mut().enumerate() {
        for _ in preds.iter().filter(|p| p.uses(list)) {
            let mvd = read_mvd_pair(reader)?;
            first.get_or_insert(mvd);
        }
    }
    Some(m)
}

/// sub_mb_pred() (7.3.5.2).
fn read_sub_mb_pred(reader: &mut BitReader, slice: &CavlcSlice, ref0: bool) -> Option<Motion> {
    let b_slice = slice.slice_type.is_b();
    let mut subs = [(Pred::L0, 1u32); 4];
    for s in &mut subs {
        *s = sub_mb_type(b_slice, reader.read_ue().ok()?)?;
    }
    let preds: Vec<Pred> = subs.iter().map(|s| s.0).collect();
    let mut m = Motion {
        no_sub_lt_8x8: subs.iter().all(|&(p, n)| {
            if p == Pred::Direct {
                slice.direct_8x8_inference
            } else {
                n == 1
            }
        }),
        ..Motion::default()
    };
    for list in 0..2 {
        // P_8x8ref0 has no ref_idx_l0: every one is 0 (7.4.5.1).
        let read = !(ref0 && list == 0);
        m.ref_idx[list] = read_ref_idxs(reader, &preds, list, slice.num_ref[list], read)?;
    }
    for (list, first) in m.mvd.iter_mut().enumerate() {
        for &(_, parts) in subs.iter().filter(|(p, _)| p.uses(list)) {
            for _ in 0..parts {
                let mvd = read_mvd_pair(reader)?;
                first.get_or_insert(mvd);
            }
        }
    }
    Some(m)
}

/// macroblock_layer() (7.3.5) of a CAVLC macroblock at `mb_addr`, non-MBAFF. `qp` is QP_Y,PRED
/// on entry and the macroblock's QP_Y after it, when known.
fn cavlc_macroblock(
    reader: &mut BitReader,
    slice: &CavlcSlice,
    mb_addr: u32,
    qp: &mut i32,
) -> MbRead {
    let Ok(raw) = reader.read_ue() else {
        return MbRead::Failed;
    };
    let typed = match slice.slice_type {
        SliceType::I => i_mb_type(raw).map(|t| (t, None)),
        SliceType::B => b_mb_type(raw),
        _ => p_mb_type(raw),
    };
    let Some((mb_type, syntax)) = typed else {
        return MbRead::Failed;
    };
    let mb = Macroblock::at(mb_addr, slice.pic_width_in_mbs, mb_type, false, None);
    let Some(syntax) = syntax else {
        // Intra: mb_pred() of intra macroblocks and I_PCM samples are not read.
        return MbRead::Last(mb);
    };
    let motion = match &syntax {
        InterSyntax::Parts(preds) => read_mb_pred(reader, slice, preds),
        InterSyntax::Sub { ref0 } => read_sub_mb_pred(reader, slice, *ref0),
    };
    let Some(motion) = motion else {
        return MbRead::Failed;
    };
    let mb = Macroblock {
        mvd_l0: motion.mvd[0],
        mvd_l1: motion.mvd[1],
        ref_idx_l0: motion.ref_idx[0],
        ref_idx_l1: motion.ref_idx[1],
        ..mb
    };

    // coded_block_pattern me(v) (9.1.2), inter column.
    let Some((cbp_luma, cbp_chroma)) = reader
        .read_ue()
        .ok()
        .and_then(|code| inter_cbp(code, slice.chroma_array_type))
    else {
        return MbRead::Failed;
    };
    let direct_16x16 = mb_type == MbType::BDirect;
    if cbp_luma > 0
        && slice.transform_8x8_mode
        && motion.no_sub_lt_8x8
        && (!direct_16x16 || slice.direct_8x8_inference)
        && reader.read_bit().is_err()
    {
        return MbRead::Failed; // transform_size_8x8_flag
    }
    if cbp_luma == 0 && cbp_chroma == 0 {
        // No mb_qp_delta: inferred 0 (7.4.5), QP_Y = QP_Y,PRED. No residual.
        return MbRead::Next(Macroblock {
            qp: Some(*qp as i16),
            ..mb
        });
    }
    let Ok(delta) = reader.read_se() else {
        return MbRead::Failed;
    };
    // mb_qp_delta ranges over -(26 + QpBdOffsetY / 2)..=25 + QpBdOffsetY / 2 (7.4.5).
    let off = slice.qp_bd_offset;
    if delta < -(26 + off / 2) || delta > 25 + off / 2 {
        return MbRead::Failed;
    }
    // 7-37
    *qp = (*qp + delta + 52 + 2 * off).rem_euclid(52 + off) - off;
    let mb = Macroblock {
        qp: Some(*qp as i16),
        ..mb
    };
    if slice.residual_in_nal {
        // residual() follows; its blocks are not parsed.
        MbRead::Last(mb)
    } else {
        MbRead::Next(mb)
    }
}
