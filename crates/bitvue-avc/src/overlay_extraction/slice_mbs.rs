//! Slice-data walk that turns a slice NAL unit into the macroblocks it actually read.
//!
//! The walk follows slice_data() (7.3.4) only as far as it implements the syntax, and reports
//! only the macroblocks it read. It used to pad every slice up to the end of the picture with
//! macroblocks of a type guessed from the slice type and the slice QP, and a slice whose header
//! did not parse with macroblocks guessed from the NAL unit type (#1130): a frame that was not
//! decoded looked like a uniform frame.
//!
//! CAVLC (I, P, SP and B slices): every macroblock_layer() (7.3.5) completely: mb_type, I_PCM
//! samples, mb_pred() / sub_mb_pred(), coded_block_pattern, transform_size_8x8_flag,
//! mb_qp_delta and residual() with every residual_block_cavlc() (7.3.5.3, 9.2; coeff_token with
//! nC from the neighbouring blocks, levels, total_zeros, run_before), for ChromaArrayType 0 to 3.
//! A slice is complete when its last macroblock ends exactly at the rbsp_stop_one_bit. In a
//! slice data partition A the residual is in partitions B and C, so the walk reads the
//! partition A syntax of every macroblock (the nC rule for constrained_intra_pred_flag with data
//! partitioning, 9.2.1, belongs to partitions B and C and is not needed).
//!
//! CABAC (I, P, SP and B slices): every macroblock the same way, see [`super::cabac_mb`]; a
//! slice is complete when end_of_slice_flag 1 ends it with the rbsp_stop_one_bit as the last bit
//! the arithmetic decoder read.
//!
//! Not walked at all (no macroblocks): MBAFF frames (mb_field_decoding_flag and macroblock-pair
//! addressing and neighbours, 6.4.10), slice groups (FMO: NextMbAddress needs the map), SI
//! slices.

use crate::bitreader::BitReader;
use crate::nal::{NalUnit, NalUnitType};
use crate::pps::Pps;
use crate::slice::{
    parse_partition_a_header_reader, parse_slice_header_reader, SliceHeader, SliceType,
};
use crate::sps::Sps;
use bitvue_engine::BitvueError;
use std::collections::HashMap;

use super::cabac_mb::walk_cabac_slice;
use super::cavlc::{cbp, coeff_token_table, read_residual_block, Block};
use super::types::*;

/// What the walk read from one slice.
#[derive(Debug, Clone)]
pub(super) struct SliceWalk {
    /// The slice header.
    pub(super) header: SliceHeader,
    /// Bit position in the NAL unit's RBSP (`NalUnit::payload`) right after the slice header
    /// (for a partition A, after slice_id): where slice_data() starts.
    pub(super) data_start_bit: usize,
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
    /// The syntax elements of every macroblock read, when asked for
    /// ([`parse_slice_macroblocks_traced`]): the comparison with the reference decoder's trace.
    pub(super) syntax: Vec<MbSyntax>,
}

/// The syntax elements the CAVLC walk read for one macroblock, in the form of
/// `scripts/avc_jm_trace_fixture.py` (see there): what is compared with the reference decoder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct MbSyntax {
    pub(super) mb_addr: u32,
    /// Bit position of the macroblock's first syntax element from the start of slice_data();
    /// `None` for a skipped macroblock after the first of its mb_skip_run.
    pub(super) offset: Option<usize>,
    pub(super) elements: Vec<String>,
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
    walk_slice(nal, sps_map, pps_map, false)
}

/// [`parse_slice_macroblocks`] that also records the syntax elements of every CAVLC macroblock
/// in [`SliceWalk::syntax`].
#[cfg(test)]
pub(super) fn parse_slice_macroblocks_traced(
    nal: &NalUnit,
    sps_map: &HashMap<u8, Sps>,
    pps_map: &HashMap<u8, Pps>,
) -> Result<SliceWalk, BitvueError> {
    walk_slice(nal, sps_map, pps_map, true)
}

fn walk_slice(
    nal: &NalUnit,
    sps_map: &HashMap<u8, Sps>,
    pps_map: &HashMap<u8, Pps>,
    trace: bool,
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
    let data_start_bit = reader.bit_position();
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
        data_start_bit,
        pic_width_in_mbs,
        pic_size_in_mbs,
        mbs: Vec::new(),
        complete: false,
        syntax: Vec::new(),
    };
    if first_mb >= pic_size_in_mbs {
        return Ok(walk);
    }

    let slice = SliceParams {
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
        bit_depth: [
            8 + usize::from(sps.bit_depth_luma_minus8),
            8 + usize::from(sps.bit_depth_chroma_minus8),
        ],
        pic_width_in_mbs,
        pic_size_in_mbs,
        header: &header,
    };
    let mut trace = Trace {
        on: trace,
        mbs: Vec::new(),
    };
    walk.complete = if pps.entropy_coding_mode_flag {
        // CABAC is not used with slice data partitioning (A.2: no profile has both).
        if partition_a {
            return Ok(walk);
        }
        // cabac_alignment_one_bit until byte aligned (7.3.4); the header parser stops before them.
        while !reader.is_byte_aligned() {
            if !reader.read_bit().unwrap_or(false) {
                return Ok(walk);
            }
        }
        let start = reader.bit_position() / 8;
        walk_cabac_slice(
            &nal.payload,
            start,
            &slice,
            first_mb,
            slice_qp,
            &mut walk.mbs,
            &mut trace,
        )
    } else {
        walk_cavlc_slice(
            &mut reader,
            &slice,
            first_mb,
            slice_qp,
            &mut walk.mbs,
            &mut trace,
        )
    };
    walk.syntax = trace.mbs;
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
pub(super) fn skipped_mb(
    mb_addr: u32,
    pic_width_in_mbs: u32,
    header: &SliceHeader,
    qp: i16,
) -> Macroblock {
    if header.slice_type.is_b() {
        Macroblock::at(mb_addr, pic_width_in_mbs, MbType::BSkip, true, Some(qp))
    } else {
        Macroblock {
            ref_idx_l0: Some(0),
            ..Macroblock::at(mb_addr, pic_width_in_mbs, MbType::PSkip, true, Some(qp))
        }
    }
}

/// What the macroblock walks need from the slice header and its parameter sets.
pub(super) struct SliceParams<'a> {
    pub(super) slice_type: SliceType,
    /// num_ref_idx_l0_active_minus1, num_ref_idx_l1_active_minus1.
    pub(super) num_ref: [u32; 2],
    /// False in a slice data partition A: the residual is in partitions B and C.
    residual_in_nal: bool,
    pub(super) chroma_array_type: u8,
    pub(super) transform_8x8_mode: bool,
    pub(super) direct_8x8_inference: bool,
    /// QpBdOffsetY (7-4).
    pub(super) qp_bd_offset: i32,
    /// BitDepthY, BitDepthC (7-3, 7-5).
    pub(super) bit_depth: [usize; 2],
    pub(super) pic_width_in_mbs: u32,
    pub(super) pic_size_in_mbs: u32,
    pub(super) header: &'a SliceHeader,
}

impl SliceParams<'_> {
    /// Width and height of a macroblock's chroma 4x4 block grid for ChromaArrayType 1 and 2
    /// (2x2, 2x4); ChromaArrayType 3 codes Cb and Cr like luma (4x4).
    pub(super) fn chroma_blocks(&self) -> (usize, usize) {
        match self.chroma_array_type {
            1 => (2, 2),
            2 => (2, 4),
            _ => (4, 4),
        }
    }
}

/// The syntax elements recorded for the comparison with the reference decoder (only when `on`).
pub(super) struct Trace {
    on: bool,
    mbs: Vec<MbSyntax>,
}

impl Trace {
    pub(super) fn start(&mut self, mb_addr: u32, offset: Option<usize>) {
        if self.on {
            self.mbs.push(MbSyntax {
                mb_addr,
                offset,
                elements: Vec::new(),
            });
        }
    }

    pub(super) fn element(&mut self, f: impl FnOnce() -> String) {
        if let Some(mb) = self.mbs.last_mut().filter(|_| self.on) {
            mb.elements.push(f());
        }
    }

    /// A residual block of `kind`: TotalCoeff, TrailingOnes, coeff_token table (`-` for nC < 0),
    /// then, with coefficients, `(<levelVal,...>/<total_zeros>/<runVal digits>)`.
    fn block(&mut self, kind: char, b: Block, nc: i32) {
        let Some(mb) = self.mbs.last_mut().filter(|_| self.on) else {
            return;
        };
        let table = if nc < 0 {
            '-'
        } else {
            char::from(b'0' + coeff_token_table(nc))
        };
        let mut code: String = [
            char::from_digit(u32::from(b.total_coeff), 17).unwrap_or('?'),
            char::from(b'0' + b.trailing_ones),
            table,
        ]
        .into_iter()
        .collect();
        let n = usize::from(b.total_coeff);
        if n > 0 {
            let levels: Vec<String> = b.levels[..n].iter().map(i32::to_string).collect();
            let runs: String = b.runs[..n]
                .iter()
                .map(|&r| char::from_digit(u32::from(r), 17).unwrap_or('?'))
                .collect();
            code.push_str(&format!("({}/{}/{runs})", levels.join(","), b.total_zeros));
        }
        match mb.elements.last_mut() {
            Some(last) if last.starts_with(kind) && last[1..].starts_with(':') => {
                last.push_str(&code)
            }
            _ => mb.elements.push(format!("{kind}:{code}")),
        }
    }
}

impl Trace {
    /// A CABAC residual block of `kind`: coded_block_flag (`-` when it is not coded and inferred
    /// 1), then, with coefficients, `(<levelListIdx>:<level>,...)`.
    pub(super) fn cabac_block(&mut self, kind: char, coded: Option<bool>, levels: &[i32]) {
        let Some(mb) = self.mbs.last_mut().filter(|_| self.on) else {
            return;
        };
        let mut code = String::from(match coded {
            Some(true) => "1",
            Some(false) => "0",
            None => "-",
        });
        if coded != Some(false) {
            let nz: Vec<String> = levels
                .iter()
                .enumerate()
                .filter(|(_, &l)| l != 0)
                .map(|(i, l)| format!("{i}:{l}"))
                .collect();
            code.push_str(&format!("({})", nz.join(",")));
        }
        match mb.elements.last_mut() {
            Some(last) if last.starts_with(kind) && last[1..].starts_with(':') => {
                last.push_str(&code)
            }
            _ => mb.elements.push(format!("{kind}:{code}")),
        }
    }
}

/// TotalCoeff(coeff_token) of each 4x4 block of a macroblock (9.2.1): luma, Cb, Cr, each in
/// raster order of the macroblock's block grid (4x4 for luma and ChromaArrayType 3 chroma, 2x2
/// or 2x4 for ChromaArrayType 1 / 2 chroma AC). 0 for blocks without coefficients in the
/// bitstream; 16 everywhere for I_PCM.
type Counts = [[u8; 16]; 3];

/// The [`Counts`] of every macroblock of the slice read so far: the neighbours of 9.2.1 that are
/// available (6.4.11.4 with 6.4.9: inside the slice, so at or after first_mb_in_slice).
struct Neighbours {
    first_mb: u32,
    width: u32,
    mbs: Vec<Counts>,
}

impl Neighbours {
    /// mbAddrA (left) or mbAddrB (above) of `mb_addr` when available (6.4.9, non-MBAFF).
    fn get(&self, mb_addr: u32, left: bool) -> Option<&Counts> {
        let addr = if left {
            (!mb_addr.is_multiple_of(self.width)).then(|| mb_addr - 1)?
        } else {
            mb_addr.checked_sub(self.width)?
        };
        let k = addr.checked_sub(self.first_mb)?;
        self.mbs.get(k as usize)
    }

    /// nC (9.2.1) of block (`x`, `y`) of plane `p` in a `w` x `h` block grid, the current
    /// macroblock `mb_addr` having `cur` so far.
    #[allow(clippy::too_many_arguments)]
    fn nc(
        &self,
        cur: &Counts,
        mb_addr: u32,
        p: usize,
        x: usize,
        y: usize,
        w: usize,
        h: usize,
    ) -> i32 {
        let a = if x > 0 {
            Some(cur[p][y * w + x - 1])
        } else {
            self.get(mb_addr, true).map(|m| m[p][y * w + w - 1])
        };
        let b = if y > 0 {
            Some(cur[p][(y - 1) * w + x])
        } else {
            self.get(mb_addr, false).map(|m| m[p][(h - 1) * w + x])
        };
        match (a, b) {
            (Some(a), Some(b)) => (i32::from(a) + i32::from(b) + 1) >> 1,
            (Some(n), None) | (None, Some(n)) => i32::from(n),
            (None, None) => 0,
        }
    }
}

/// CAVLC slice_data() (7.3.4) from `first_mb` (below PicSizeInMbs). Pushes every macroblock it
/// reads onto `mbs` and returns whether the slice data was read to its end.
fn walk_cavlc_slice(
    reader: &mut BitReader,
    slice: &SliceParams,
    first_mb: u32,
    slice_qp: i32,
    mbs: &mut Vec<Macroblock>,
    trace: &mut Trace,
) -> bool {
    let total = slice.pic_size_in_mbs;
    let data_start = reader.bit_position();
    let mut neighbours = Neighbours {
        first_mb,
        width: slice.pic_width_in_mbs,
        mbs: Vec::new(),
    };
    let mut mb_addr = first_mb;
    // QP_Y,PRED: SliceQPY for the first macroblock of the slice (7.4.5).
    let mut qp = slice_qp;
    loop {
        let mut offset = reader.bit_position() - data_start;
        let mut run_zero = false;
        if !slice.slice_type.is_intra() {
            let Ok(run) = reader.read_ue() else {
                return false;
            };
            // mb_skip_run ranges over 0..=PicSizeInMbs - CurrMbAddr (7.4.4).
            if run > total - mb_addr {
                return false;
            }
            for k in 0..run {
                trace.start(mb_addr, (k == 0).then_some(offset));
                if k == 0 {
                    trace.element(|| format!("k{run}"));
                }
                mbs.push(skipped_mb(
                    mb_addr,
                    slice.pic_width_in_mbs,
                    slice.header,
                    qp as i16,
                ));
                neighbours.mbs.push([[0; 16]; 3]);
                mb_addr += 1;
            }
            if run > 0 {
                if !reader.more_rbsp_data() {
                    return ends_at_trailing_bits(reader);
                }
                offset = reader.bit_position() - data_start;
            }
            run_zero = run == 0;
        }
        if mb_addr >= total {
            // more data than macroblocks left in the picture
            return false;
        }
        trace.start(mb_addr, Some(offset));
        if run_zero {
            trace.element(|| "k0".into());
        }
        let mut counts = [[0; 16]; 3];
        let Some(mb) = cavlc_macroblock(
            reader,
            slice,
            mb_addr,
            &mut qp,
            &neighbours,
            &mut counts,
            trace,
        ) else {
            return false;
        };
        mbs.push(mb);
        neighbours.mbs.push(counts);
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
pub(super) enum Pred {
    L0,
    L1,
    Bi,
    Direct,
}

impl Pred {
    pub(super) fn uses(self, list: usize) -> bool {
        match self {
            Pred::L0 => list == 0,
            Pred::L1 => list == 1,
            Pred::Bi => true,
            Pred::Direct => false,
        }
    }
}

/// What macroblock_layer() reads after an mb_type.
pub(super) enum MbSyntaxKind {
    /// mb_pred() with these partitions (Pred::Direct for B_Direct_16x16: nothing is read).
    Parts(Vec<Pred>),
    /// sub_mb_pred() (P_8x8, P_8x8ref0, B_8x8); `ref0` for P_8x8ref0 (no ref_idx_l0).
    Sub { ref0: bool },
    /// I_NxN: transform_size_8x8_flag, then Intra_4x4 or Intra_8x8 mb_pred().
    IntraNxN,
    /// Intra_16x16 with the CodedBlockPatternLuma and CodedBlockPatternChroma of its mb_type
    /// (Table 7-11).
    Intra16x16 { cbp_luma: u8, cbp_chroma: u8 },
    /// I_PCM.
    Pcm,
}

/// mb_type of a P or SP slice (Table 7-13, then Table 7-11 from 5).
pub(super) fn p_mb_type(raw: u32) -> Option<(MbType, MbSyntaxKind)> {
    let parts = |n| MbSyntaxKind::Parts(vec![Pred::L0; n]);
    Some(match raw {
        0 => (MbType::PLuma, parts(1)),
        1 | 2 => (MbType::PLuma, parts(2)),
        3 => (MbType::P8x8, MbSyntaxKind::Sub { ref0: false }),
        4 => (MbType::P8x8, MbSyntaxKind::Sub { ref0: true }),
        _ => i_mb_type(raw - 5)?,
    })
}

/// mb_type of a B slice (Table 7-14, then Table 7-11 from 23).
pub(super) fn b_mb_type(raw: u32) -> Option<(MbType, MbSyntaxKind)> {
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
        0 => (MbType::BDirect, MbSyntaxKind::Parts(vec![Direct])),
        1..=3 => {
            let p = [L0, L1, Bi][raw as usize - 1];
            (MbType::B16x16, MbSyntaxKind::Parts(vec![p]))
        }
        4..=21 => {
            let (a, b) = PAIRS[(raw as usize - 4) / 2];
            let t = if raw.is_multiple_of(2) {
                MbType::B16x8
            } else {
                MbType::B8x16
            };
            (t, MbSyntaxKind::Parts(vec![a, b]))
        }
        22 => (MbType::B8x8, MbSyntaxKind::Sub { ref0: false }),
        _ => i_mb_type(raw - 23)?,
    })
}

/// mb_type of an I macroblock (Table 7-11): I_NxN, I_16x16_<pred>_<chroma>_<luma>, I_PCM.
pub(super) fn i_mb_type(raw: u32) -> Option<(MbType, MbSyntaxKind)> {
    match raw {
        0 => Some((MbType::I4x4, MbSyntaxKind::IntraNxN)),
        1..=24 => {
            let k = (raw - 1) as u8;
            let syntax = MbSyntaxKind::Intra16x16 {
                cbp_luma: if k >= 12 { 15 } else { 0 },
                cbp_chroma: (k / 4) % 3,
            };
            Some((MbType::I16x16, syntax))
        }
        25 => Some((MbType::IPCM, MbSyntaxKind::Pcm)),
        _ => None,
    }
}

/// Prediction and NumSubMbPart of a sub_mb_type (Tables 7-17, 7-18).
pub(super) fn sub_mb_type(b_slice: bool, raw: u32) -> Option<(Pred, u32)> {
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
    trace: &mut Trace,
) -> Option<Option<i8>> {
    let mut first = None;
    for _ in preds.iter().filter(|p| p.uses(list)) {
        let v = if read && num_ref_minus1 > 0 {
            let v = read_te_ref_idx(reader, num_ref_minus1)?;
            trace.element(|| format!("r{list}={v}"));
            v
        } else {
            0
        };
        first.get_or_insert(v.min(127) as i8);
    }
    Some(first)
}

/// mb_pred() of an inter macroblock with partitions `preds` (7.3.5.1).
fn read_mb_pred(
    reader: &mut BitReader,
    slice: &SliceParams,
    preds: &[Pred],
    trace: &mut Trace,
) -> Option<Motion> {
    let mut m = Motion {
        no_sub_lt_8x8: true,
        ..Motion::default()
    };
    for list in 0..2 {
        m.ref_idx[list] = read_ref_idxs(reader, preds, list, slice.num_ref[list], true, trace)?;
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
fn read_sub_mb_pred(
    reader: &mut BitReader,
    slice: &SliceParams,
    ref0: bool,
    trace: &mut Trace,
) -> Option<Motion> {
    let b_slice = slice.slice_type.is_b();
    let mut subs = [(Pred::L0, 1u32); 4];
    for s in &mut subs {
        let raw = reader.read_ue().ok()?;
        trace.element(|| format!("s{raw}"));
        *s = sub_mb_type(b_slice, raw)?;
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
        m.ref_idx[list] = read_ref_idxs(reader, &preds, list, slice.num_ref[list], read, trace)?;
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

/// mb_pred() of an I_NxN or Intra_16x16 macroblock (7.3.5.1): prev_intra4x4_pred_mode_flag /
/// rem_intra4x4_pred_mode (16 blocks) or the Intra_8x8 ones (4 blocks), then
/// intra_chroma_pred_mode for ChromaArrayType 1 and 2.
fn read_intra_mb_pred(reader: &mut BitReader, slice: &SliceParams, blocks: usize) -> Option<()> {
    for _ in 0..blocks {
        if !reader.read_bit().ok()? {
            reader.read_bits(3).ok()?;
        }
    }
    if matches!(slice.chroma_array_type, 1 | 2) && reader.read_ue().ok()? > 3 {
        return None;
    }
    Some(())
}

/// pcm_alignment_zero_bits and the pcm_sample_luma / pcm_sample_chroma of an I_PCM macroblock
/// (7.3.5): 256 luma samples and 2 * MbWidthC * MbHeightC chroma samples.
fn read_pcm(reader: &mut BitReader, slice: &SliceParams) -> Option<()> {
    while !reader.is_byte_aligned() {
        if reader.read_bit().ok()? {
            return None;
        }
    }
    let chroma_samples = match slice.chroma_array_type {
        1 => 2 * 64,
        2 => 2 * 128,
        3 => 2 * 256,
        _ => 0,
    };
    let bits = 256 * slice.bit_depth[0] + chroma_samples * slice.bit_depth[1];
    (reader.remaining_bits() >= bits).then_some(())?;
    reader.skip_bits(bits).ok()
}

/// The 4x4 blocks of a macroblock in decoding order: luma4x4BlkIdx -> (x, y) in the 4x4 grid
/// (6.4.3: the 8x8 quadrants in raster order, the 4x4 blocks of each in raster order).
pub(super) fn block_xy(blk: usize) -> (usize, usize) {
    let (b8, b4) = (blk / 4, blk % 4);
    ((b8 % 2) * 2 + b4 % 2, (b8 / 2) * 2 + b4 / 2)
}

/// What residual() needs to know of the macroblock.
struct ResidualShape {
    intra16x16: bool,
    cbp_luma: u8,
    cbp_chroma: u8,
}

/// residual_luma() (7.3.5.3.1) for plane `p` (0 luma; 1, 2 Cb, Cr with ChromaArrayType 3) with
/// CAVLC: Intra16x16DCLevel, then per 8x8 quadrant with its CodedBlockPatternLuma bit the 16 4x4
/// blocks (an 8x8 transform block is coded as four interleaved 4x4 lists, read the same way).
/// `kinds`: the trace letters of the plane's 4x4, Intra16x16DC and Intra16x16AC blocks.
#[allow(clippy::too_many_arguments)]
fn read_residual_luma(
    reader: &mut BitReader,
    neighbours: &Neighbours,
    mb_addr: u32,
    counts: &mut Counts,
    shape: &ResidualShape,
    p: usize,
    kinds: [char; 3],
    trace: &mut Trace,
) -> Option<()> {
    if shape.intra16x16 {
        let nc = neighbours.nc(counts, mb_addr, p, 0, 0, 4, 4);
        let b = read_residual_block(reader, nc, 16)?;
        trace.block(kinds[1], b, nc);
    }
    for blk in 0..16 {
        if shape.cbp_luma & (1 << (blk / 4)) == 0 {
            continue;
        }
        let (x, y) = block_xy(blk);
        let nc = neighbours.nc(counts, mb_addr, p, x, y, 4, 4);
        let (max, kind) = if shape.intra16x16 {
            (15, kinds[2])
        } else {
            (16, kinds[0])
        };
        let b = read_residual_block(reader, nc, max)?;
        counts[p][y * 4 + x] = b.total_coeff;
        trace.block(kind, b, nc);
    }
    Some(())
}

/// residual(0, 15) (7.3.5.3) with CAVLC.
fn read_residual(
    reader: &mut BitReader,
    slice: &SliceParams,
    neighbours: &Neighbours,
    mb_addr: u32,
    counts: &mut Counts,
    shape: &ResidualShape,
    trace: &mut Trace,
) -> Option<()> {
    let luma = |r: &mut BitReader, c: &mut Counts, t: &mut Trace, p, kinds| {
        read_residual_luma(r, neighbours, mb_addr, c, shape, p, kinds, t)
    };
    luma(reader, counts, trace, 0, ['L', 'D', 'E'])?;
    match slice.chroma_array_type {
        1 | 2 => {
            let (w, h) = slice.chroma_blocks();
            // NumC8x8 = 4 / (SubWidthC * SubHeightC); chroma DC has 4 * NumC8x8 coefficients
            // and nC -1 (4:2:0) or -2 (4:2:2).
            let (dc_max, dc_nc) = if h == 2 { (4, -1) } else { (8, -2) };
            if shape.cbp_chroma & 3 != 0 {
                for _ in 0..2 {
                    let b = read_residual_block(reader, dc_nc, dc_max)?;
                    trace.block('C', b, dc_nc);
                }
            }
            if shape.cbp_chroma & 2 != 0 {
                for p in 1..3 {
                    for blk in 0..w * h {
                        let (x, y) = (blk % w, blk / w);
                        let nc = neighbours.nc(counts, mb_addr, p, x, y, w, h);
                        let b = read_residual_block(reader, nc, 15)?;
                        counts[p][blk] = b.total_coeff;
                        trace.block('A', b, nc);
                    }
                }
            }
        }
        3 => {
            luma(reader, counts, trace, 1, ['U', 'F', 'G'])?;
            luma(reader, counts, trace, 2, ['V', 'H', 'G'])?;
        }
        _ => {}
    }
    Some(())
}

/// macroblock_layer() (7.3.5) of a CAVLC macroblock at `mb_addr`, non-MBAFF. `qp` is QP_Y,PRED
/// on entry and the macroblock's QP_Y after it; `counts` gets the TotalCoeff of its blocks.
/// `None` when a syntax element does not read or is out of its range: the macroblock is not
/// reported and the walk stops.
fn cavlc_macroblock(
    reader: &mut BitReader,
    slice: &SliceParams,
    mb_addr: u32,
    qp: &mut i32,
    neighbours: &Neighbours,
    counts: &mut Counts,
    trace: &mut Trace,
) -> Option<Macroblock> {
    let raw = reader.read_ue().ok()?;
    trace.element(|| format!("t{raw}"));
    let (mb_type, syntax) = match slice.slice_type {
        SliceType::I => i_mb_type(raw),
        SliceType::B => b_mb_type(raw),
        _ => p_mb_type(raw),
    }?;
    let mut mb = Macroblock::at(mb_addr, slice.pic_width_in_mbs, mb_type, false, None);

    let mut transform_8x8 = false;
    let mut shape = ResidualShape {
        intra16x16: false,
        cbp_luma: 0,
        cbp_chroma: 0,
    };
    // Whether coded_block_pattern follows, and its column of Table 9-4.
    let mut cbp_column = None;
    let mut inter_8x8_allowed = false;
    match syntax {
        MbSyntaxKind::Pcm => {
            if slice.residual_in_nal {
                read_pcm(reader, slice)?;
                trace.element(|| "pcm".into());
            }
            *counts = [[16; 16]; 3];
            // mb_qp_delta is absent and inferred 0 (7.4.5): QP_Y = QP_Y,PRED.
            return Some(Macroblock {
                qp: Some(*qp as i16),
                ..mb
            });
        }
        MbSyntaxKind::IntraNxN => {
            if slice.transform_8x8_mode {
                transform_8x8 = reader.read_bit().ok()?;
                trace.element(|| format!("x{}", u8::from(transform_8x8)));
            }
            read_intra_mb_pred(reader, slice, if transform_8x8 { 4 } else { 16 })?;
            cbp_column = Some(true);
        }
        MbSyntaxKind::Intra16x16 {
            cbp_luma,
            cbp_chroma,
        } => {
            read_intra_mb_pred(reader, slice, 0)?;
            shape = ResidualShape {
                intra16x16: true,
                cbp_luma,
                cbp_chroma,
            };
        }
        MbSyntaxKind::Parts(_) | MbSyntaxKind::Sub { .. } => {
            let motion = match &syntax {
                MbSyntaxKind::Sub { ref0 } => read_sub_mb_pred(reader, slice, *ref0, trace),
                MbSyntaxKind::Parts(preds) => read_mb_pred(reader, slice, preds, trace),
                _ => None,
            }?;
            mb = Macroblock {
                mvd_l0: motion.mvd[0],
                mvd_l1: motion.mvd[1],
                ref_idx_l0: motion.ref_idx[0],
                ref_idx_l1: motion.ref_idx[1],
                ..mb
            };
            cbp_column = Some(false);
            inter_8x8_allowed =
                motion.no_sub_lt_8x8 && (mb_type != MbType::BDirect || slice.direct_8x8_inference);
        }
    }

    if let Some(intra) = cbp_column {
        // coded_block_pattern me(v) (9.1.2).
        let code = reader.read_ue().ok()?;
        let (cbp_luma, cbp_chroma) = cbp(code, slice.chroma_array_type, intra)?;
        trace.element(|| format!("c{}", cbp_luma | (cbp_chroma << 4)));
        shape.cbp_luma = cbp_luma;
        shape.cbp_chroma = cbp_chroma;
        if cbp_luma > 0 && slice.transform_8x8_mode && inter_8x8_allowed {
            transform_8x8 = reader.read_bit().ok()?;
            trace.element(|| format!("x{}", u8::from(transform_8x8)));
        }
    }
    let _ = transform_8x8; // CAVLC codes 8x8 blocks as 4x4 lists: the flag changes no parse.

    if shape.cbp_luma == 0 && shape.cbp_chroma == 0 && !shape.intra16x16 {
        // No mb_qp_delta: inferred 0 (7.4.5), QP_Y = QP_Y,PRED. No residual.
        return Some(Macroblock {
            qp: Some(*qp as i16),
            ..mb
        });
    }
    let delta = reader.read_se().ok()?;
    // mb_qp_delta ranges over -(26 + QpBdOffsetY / 2)..=25 + QpBdOffsetY / 2 (7.4.5).
    let off = slice.qp_bd_offset;
    if delta < -(26 + off / 2) || delta > 25 + off / 2 {
        return None;
    }
    trace.element(|| format!("q{delta}"));
    // 7-37
    *qp = (*qp + delta + 52 + 2 * off).rem_euclid(52 + off) - off;
    if slice.residual_in_nal {
        read_residual(reader, slice, neighbours, mb_addr, counts, &shape, trace)?;
    }
    Some(Macroblock {
        qp: Some(*qp as i16),
        ..mb
    })
}
