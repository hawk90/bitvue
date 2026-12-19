//! Overlay data extraction from VVC/H.266 bitstreams: the QP, MV/prediction mode and
//! partition grids of one picture.
//!
//! The CTU syntax is read by `ctu.rs` with the CABAC of 9.3 (`cabac.rs`): SAO/ALF syntax,
//! the coding tree with every split, and each coding unit's prediction mode, merge data and
//! MVDs. Parsing stops at syntax not implemented (intra prediction modes, palette, residual
//! coding) and resumes at the next substream (tile or WPP row). So:
//!
//! Nothing is filled in for what was not parsed (#1133, lesson L3):
//!
//! - QP: `cu_qp_delta` is residual syntax and never read, so QpY is known only where the spec
//!   infers it: with `pps_cu_qp_delta_enabled_flag` 0, `CuQpDeltaVal` is 0 throughout and every
//!   QpY of a slice is its `SliceQpY` (8.7.1). Elsewhere [`QP_MISSING`].
//! - Prediction mode: the CUs actually parsed; I slices without IBC and palette are intra
//!   throughout (inferred, 7.4.11.5); every other block is `BlockMode::None` (not known).
//! - Motion vectors: not derived (merge candidates and MVP, 8.5.2, are not implemented); every
//!   vector is `MISSING`. The parsed MVDs are on [`CodingUnit`].
//! - Partitions: the parsed CUs only; a CTU not parsed has no block.
//!
//! [`frame_provenance`] says what the grids of a picture are, from [`decode_outcome`] in CTUs:
//! Verified when every CTU of the picture was parsed to its end and every substream ends with
//! its terminating bit, the flush's final 1 bit and zero alignment bits exactly at the next
//! entry point or at the slice's trailing bits (7.3.11.1, 9.3.5.6). The parser stops at the
//! first coded CU (residual coding is not implemented), so only pictures whose CUs carry no
//! residual and no intra prediction syntax can be Verified.

use crate::aps::{parse_alf_aps, AlfAps};
use crate::ctu::{self, CuMode, ParsedCu, Split, Tree};
use crate::nal::{NalUnit, NalUnitType};
use crate::pps::{parse_pps, Pps};
use crate::slice::{
    parse_picture_header, parse_slice_header, ParameterSets, PictureHeader, SliceHeader, SliceType,
};
use crate::sps::{parse_sps, Sps};
pub use bitvue_engine::decode_provenance::{DecodeOutcome, Provenance};
use bitvue_engine::{
    limits::{MAX_GRID_BLOCKS, MAX_GRID_DIMENSION},
    mv_overlay::{BlockMode, MVGrid, MotionVector as CoreMV},
    partition_grid::{PartitionBlock, PartitionGrid, PartitionType},
    qp_heatmap::{QPGrid, QP_MISSING},
    BitvueError,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Prediction mode of a VVC coding unit (`CuPredMode`, with skip broken out).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PredMode {
    /// MODE_INTRA
    Intra,
    /// MODE_INTER without `cu_skip_flag`
    Inter,
    /// MODE_IBC (with or without `cu_skip_flag`)
    Ibc,
    /// MODE_INTER with `cu_skip_flag`
    Skip,
    /// MODE_PLT
    Palette,
}

/// The split that produced a coding unit (`SplitMode`/`MttSplitMode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SplitMode {
    /// The CTU itself (no split)
    None,
    /// Quadtree split (QT)
    QuadTree,
    /// Horizontal binary split (BTT_H)
    HorzB,
    /// Vertical binary split (BTT_V)
    VertB,
    /// Horizontal ternary split (TT_H)
    HorzT,
    /// Vertical ternary split (TT_V)
    VertT,
}

/// A VVC coding unit whose prediction mode was parsed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CodingUnit {
    /// Top-left luma position
    pub x: u32,
    pub y: u32,
    /// Luma size
    pub width: u32,
    pub height: u32,
    pub pred_mode: PredMode,
    /// `cu_skip_flag`
    pub skip_flag: bool,
    /// `general_merge_flag`
    pub merge_flag: bool,
    /// The split of the parent coding tree node
    pub split_mode: SplitMode,
    /// `cqtDepth`
    pub cqt_depth: u8,
    /// `mttDepth`
    pub mtt_depth: u8,
    /// Tree type (0 = single tree, 1 = dual tree luma, 2 = dual tree chroma)
    pub tree_type: u8,
    /// `MvdL0`, `MvdL1` of an AMVP CU (IBC: L0), after `AmvrShift`, in 1/16 luma samples
    pub mvd_l0: Option<MotionVector>,
    pub mvd_l1: Option<MotionVector>,
}

/// Motion vector (difference) in 1/16 luma samples.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct MotionVector {
    pub x: i32,
    pub y: i32,
}

impl MotionVector {
    /// Create new motion vector
    pub fn new(x: i32, y: i32) -> Self {
        Self { x, y }
    }

    /// Zero motion vector
    pub fn zero() -> Self {
        Self { x: 0, y: 0 }
    }
}

/// A VVC coding tree unit with the coding units parsed in it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CodingTreeUnit {
    /// CTU position in pixels
    pub x: u32,
    /// CTU position in pixels
    pub y: u32,
    /// `CtbSizeY`
    pub size: u32,
    /// `SliceQpY` of its slice
    pub slice_qp: i16,
    /// `I` slice without IBC and palette: every CU is intra whatever was parsed (7.4.11.5)
    pub all_intra: bool,
    /// Coding units parsed, in decoding order
    pub coding_units: Vec<CodingUnit>,
    /// Whether the whole CTU syntax was parsed (its CUs cover it)
    pub complete: bool,
    /// Why the parse of its substream stopped in this CTU (not set on the CTUs after it)
    pub stop: Option<String>,
}

impl CodingTreeUnit {
    /// Create new CTU
    pub fn new(x: u32, y: u32, size: u32) -> Self {
        Self {
            x,
            y,
            size,
            slice_qp: 0,
            all_intra: false,
            coding_units: Vec::new(),
            complete: false,
            stop: None,
        }
    }

    /// Add a coding unit to this CTU
    pub fn add_cu(&mut self, cu: CodingUnit) {
        self.coding_units.push(cu);
    }
}

/// The slices of one picture, parsed up to `slice_data()`, with the parameter sets in effect.
#[derive(Debug, Clone)]
pub struct PictureSlices<'a> {
    pub sps: Sps,
    pub pps: Pps,
    /// The picture header NAL unit's header, when the slices do not carry their own.
    pub ph: Option<PictureHeader>,
    /// ALF APSs by id, as received up to the picture's slices.
    pub alf_aps: HashMap<u8, AlfAps>,
    /// Each coded slice NAL unit of the picture with its header, in decoding order.
    pub slices: Vec<(&'a NalUnit, SliceHeader)>,
    /// Coded slice NAL units of the picture whose header did not parse (left out of `slices`).
    pub failed_slices: usize,
}

impl PictureSlices<'_> {
    /// Luma size of the picture (the PPS size, not the SPS maximum).
    pub fn size(&self) -> (u32, u32) {
        (
            self.pps.pps_pic_width_in_luma_samples,
            self.pps.pps_pic_height_in_luma_samples,
        )
    }

    /// The CTUs of slice `sh` (one of [`Self::slices`]).
    pub fn ctus(&self, nal: &NalUnit, sh: &SliceHeader) -> Vec<CodingTreeUnit> {
        parse_slice_ctus(nal, sh, self)
    }
}

/// The first picture of `nal_units`: SPS/PPS/APS NAL units in the list update `params`, a
/// picture header NAL unit (7.3.2.7) applies to the slices after it, and the picture ends at
/// the next picture header, access unit delimiter, or slice carrying its own picture header
/// (7.4.2.4.3). Slices whose header does not parse are left out (logged); `None` when no
/// slice parses.
pub fn picture_slices<'a>(
    nal_units: &'a [NalUnit],
    params: &ParameterSets,
) -> Option<PictureSlices<'a>> {
    let mut ps = params.clone();
    let mut ph: Option<PictureHeader> = None;
    let mut slices: Vec<(&NalUnit, SliceHeader)> = Vec::new();
    let mut pps_id = None;
    let mut failed_slices = 0;
    for nal in nal_units {
        match nal.nal_type() {
            NalUnitType::SpsNut => match parse_sps(&nal.payload) {
                Ok(s) => {
                    ps.sps.insert(s.sps_seq_parameter_set_id, s);
                }
                Err(e) => abseil::vlog!(1, "VVC overlay: SPS not parsed: {}", e),
            },
            NalUnitType::PpsNut => match parse_pps(&nal.payload) {
                Ok(p) => {
                    ps.pps.insert(p.pps_pic_parameter_set_id, p);
                }
                Err(e) => abseil::vlog!(1, "VVC overlay: PPS not parsed: {}", e),
            },
            NalUnitType::PrefixApsNut | NalUnitType::SuffixApsNut => {
                match parse_alf_aps(&nal.payload) {
                    Ok(Some(a)) => {
                        ps.alf_aps.insert(a.aps_adaptation_parameter_set_id, a);
                    }
                    Ok(None) => {}
                    Err(e) => abseil::vlog!(1, "VVC overlay: APS not parsed: {}", e),
                }
            }
            NalUnitType::AudNut if !slices.is_empty() => break,
            NalUnitType::PhNut => {
                if !slices.is_empty() {
                    break;
                }
                ph = match parse_picture_header(&nal.payload, &ps) {
                    Ok(h) => Some(h),
                    Err(e) => {
                        abseil::vlog!(1, "VVC overlay: picture header not parsed: {}", e);
                        None
                    }
                };
            }
            t if t.is_vcl() => match parse_slice_header(&nal.payload, t, ph.as_ref(), &ps) {
                Ok(sh) => {
                    if sh.sh_picture_header_in_slice_header_flag && !slices.is_empty() {
                        break;
                    }
                    let id = sh
                        .picture_header(ph.as_ref())
                        .map(|h| h.ph_pic_parameter_set_id);
                    pps_id = pps_id.or(id);
                    slices.push((nal, sh));
                }
                Err(e) => {
                    abseil::vlog!(1, "VVC overlay: slice header not parsed: {}", e);
                    failed_slices += 1;
                }
            },
            _ => {}
        }
    }
    let (sps, pps) = ps.active(pps_id?).ok()?;
    Some(PictureSlices {
        sps: sps.clone(),
        pps: pps.clone(),
        ph,
        alf_aps: ps.alf_aps.clone(),
        slices,
        failed_slices,
    })
}

/// Grid of `ceil(w / block) x ceil(h / block)` checked against the allocation limits.
fn grid_dims(w: u32, h: u32, block: u32) -> Result<(u32, u32, usize), BitvueError> {
    let (gw, gh) = (w.div_ceil(block), h.div_ceil(block));
    if gw > MAX_GRID_DIMENSION || gh > MAX_GRID_DIMENSION {
        return Err(BitvueError::Decode(format!(
            "Grid dimensions {}x{} exceed maximum {}",
            gw, gh, MAX_GRID_DIMENSION
        )));
    }
    let total = gw
        .checked_mul(gh)
        .ok_or_else(|| BitvueError::Decode(format!("Grid dimensions too large: {gw}x{gh}")))?
        as usize;
    if total > MAX_GRID_BLOCKS {
        return Err(BitvueError::Decode(format!(
            "Grid block count {} exceeds maximum {}",
            total, MAX_GRID_BLOCKS
        )));
    }
    Ok((gw, gh, total))
}

fn no_picture() -> BitvueError {
    BitvueError::Decode("no VVC slice with parsable parameter sets".to_string())
}

/// The CTUs of every slice of the first picture.
fn picture_ctus(pic: &PictureSlices) -> Vec<CodingTreeUnit> {
    pic.slices
        .iter()
        .flat_map(|(nal, sh)| parse_slice_ctus(nal, sh, pic))
        .collect()
}

/// What the CTU parser got through for the first picture in `nal_units`, in CTUs of the
/// picture: those with at least one coding unit parsed, and whether every CTU was parsed to its
/// end with every substream ending where 7.3.11.1 says (see the module documentation), no slice
/// header failing to parse and no CTU in two slices.
pub fn decode_outcome(
    nal_units: &[NalUnit],
    params: &ParameterSets,
) -> Result<DecodeOutcome, BitvueError> {
    let pic = picture_slices(nal_units, params).ok_or_else(no_picture)?;
    picture_outcome(&pic)
}

/// [`decode_outcome`] of the slices of one picture.
///
/// Each CTU of the picture counts once however many slices hold it. No separate check that the
/// slices cover the picture: a CTU parsed to its end always holds a coding unit (its coding tree
/// covers it), so with every CTU complete `units_decoded` is the number of CTUs the slices
/// cover, and `Verified` needs it to equal `units_total`. A CTU outside the picture is never
/// complete (`ctu::parse_slice_data` stops before it).
fn picture_outcome(pic: &PictureSlices) -> Result<DecodeOutcome, BitvueError> {
    let ctu = pic.sps.ctu_size();
    let (w, h) = pic.size();
    let (gw, _gh, total) = grid_dims(w, h, ctu)?;
    let mut seen = vec![false; total];
    let mut decoded = vec![false; total];
    let mut end_conformant = !pic.slices.is_empty() && pic.failed_slices == 0;
    for c in picture_ctus(pic) {
        end_conformant &= c.complete;
        let i = (c.y / ctu * gw + c.x / ctu) as usize;
        match seen.get_mut(i) {
            Some(s) if !*s => *s = true,
            Some(_) => end_conformant = false, // in two slices
            None => continue,                  // outside the picture
        }
        decoded[i] |= !c.coding_units.is_empty();
    }
    Ok(DecodeOutcome {
        units_total: total as u32,
        units_decoded: decoded.iter().filter(|&&d| d).count() as u32,
        end_conformant,
    })
}

/// The [`Provenance`] of the grids of the first picture in `nal_units` (see the module
/// documentation): Scaffold when no slice parses or no CTU was parsed.
pub fn frame_provenance(nal_units: &[NalUnit], params: &ParameterSets) -> Provenance {
    decode_outcome(nal_units, params).map_or(Provenance::Scaffold, |o| o.provenance())
}

/// Extract the QP grid (one value per CTU: QpY of its first coding unit) of the first picture in
/// `nal_units`. QpY is known only where the spec gives it without the residual syntax
/// (`cu_qp_delta_abs`), which the CTU parser does not read; every other CTU is [`QP_MISSING`]:
///
/// - `pps_cu_qp_delta_enabled_flag` 0: `CuQpDeltaVal` is 0 throughout, so every QpY of a slice
///   is its `SliceQpY` (8.7.1), parsed or not.
/// - Otherwise, a parsed coding unit before the one the parse stopped at read no
///   `cu_qp_delta_abs` (it is skipped or has `cu_coded_flag` 0), so its QpY is `qPY_PRED`
///   (8.7.1). The first coding unit of a CTU starts a quantization group whose `qPY_A` and
///   `qPY_B` are `qPY_PREV` (the neighbours lie in other CTBs): `SliceQpY` at the start of a
///   slice, tile or WPP row, else the QpY of the previous CTU's last coding unit, which is
///   itself `SliceQpY` by the same argument, since the parse of a substream is a prefix. The
///   exception is the first quantization group of a CTB row of a tile, which takes the QpY of
///   the coding unit above (8.7.1) when that lies in the same slice and tile. So a CTU's
///   QpY is `SliceQpY` when its first coding unit is not where the parse stopped (the CTU was
///   parsed to its end, or holds a later coding unit) and the CTU above is in another slice or
///   was parsed to its end. The tile condition is not checked: that only leaves known values
///   out.
pub fn extract_qp_grid(
    nal_units: &[NalUnit],
    params: &ParameterSets,
) -> Result<QPGrid, BitvueError> {
    let pic = picture_slices(nal_units, params).ok_or_else(no_picture)?;
    let ctu = pic.sps.ctu_size();
    let (w, h) = pic.size();
    let (gw, _gh, total) = grid_dims(w, h, ctu)?;
    let mut qp = vec![QP_MISSING; total];
    let slice_qp = |sh: &SliceHeader| {
        sh.slice_qp_y
            .clamp(i32::from(i16::MIN) + 1, i32::from(i16::MAX)) as i16
    };
    if !pic.pps.pps_cu_qp_delta_enabled_flag {
        for (_, sh) in &pic.slices {
            for a in sh.ctb_addrs() {
                let (x, y) = (
                    a % sh.pic_width_in_ctbs.max(1),
                    a / sh.pic_width_in_ctbs.max(1),
                );
                if x < gw {
                    if let Some(v) = qp.get_mut((y * gw + x) as usize) {
                        *v = slice_qp(sh);
                    }
                }
            }
        }
        return Ok(QPGrid::new(gw, ctu_rows(h, ctu), ctu, ctu, qp, QP_MISSING));
    }
    // (slice index, parsed to its end, first coding unit not where the parse stopped) by CTU.
    let mut state: Vec<Option<(usize, bool, bool)>> = vec![None; total];
    for (k, (nal, sh)) in pic.slices.iter().enumerate() {
        for c in parse_slice_ctus(nal, sh, &pic) {
            let i = (c.y / ctu * gw + c.x / ctu) as usize;
            if let Some(v) = state.get_mut(i) {
                let first_known = c.complete || c.coding_units.len() >= 2;
                *v = Some((k, c.complete, first_known));
            }
        }
    }
    for i in 0..total {
        let Some((k, _, true)) = state[i] else {
            continue;
        };
        let above_ok = match i.checked_sub(gw as usize).map(|a| state[a]) {
            Some(Some((ka, complete, _))) => ka != k || complete,
            _ => true,
        };
        if above_ok {
            qp[i] = slice_qp(&pic.slices[k].1);
        }
    }
    Ok(QPGrid::new(gw, ctu_rows(h, ctu), ctu, ctu, qp, QP_MISSING))
}

fn ctu_rows(h: u32, ctu: u32) -> u32 {
    h.div_ceil(ctu)
}

/// Overlay block mode of a CU.
fn block_mode(cu: &CodingUnit) -> BlockMode {
    match cu.pred_mode {
        PredMode::Intra | PredMode::Palette => BlockMode::Intra,
        PredMode::Ibc => BlockMode::IntraBc,
        PredMode::Skip => BlockMode::Skip,
        PredMode::Inter => BlockMode::Inter,
    }
}

/// Extract the MV grid (16x16 blocks) of the first picture in `nal_units`: the prediction
/// modes parsed (see the module documentation), `BlockMode::None` where not known, and no
/// vectors (`MISSING`).
pub fn extract_mv_grid(
    nal_units: &[NalUnit],
    params: &ParameterSets,
) -> Result<MVGrid, BitvueError> {
    let pic = picture_slices(nal_units, params).ok_or_else(no_picture)?;
    let (w, h) = pic.size();
    let block = 16u32;
    let (gw, gh, total) = grid_dims(w, h, block)?;
    let mv_l0 = vec![CoreMV::MISSING; total];
    let mv_l1 = vec![CoreMV::MISSING; total];
    let mut modes = vec![BlockMode::None; total];
    let mut paint = |x: u32, y: u32, cw: u32, ch: u32, m: BlockMode| {
        for by in y / block..(y + ch).div_ceil(block).min(gh) {
            for bx in x / block..(x + cw).div_ceil(block).min(gw) {
                modes[(by * gw + bx) as usize] = m;
            }
        }
    };
    for c in picture_ctus(&pic) {
        if c.all_intra {
            paint(c.x, c.y, c.size, c.size, BlockMode::Intra);
        }
        for cu in c.coding_units.iter().filter(|cu| cu.tree_type != 2) {
            paint(cu.x, cu.y, cu.width, cu.height, block_mode(cu));
        }
    }
    Ok(MVGrid::new(w, h, block, block, mv_l0, mv_l1, Some(modes)))
}

/// Extract the partition grid of the first picture in `nal_units`: the parsed CUs only.
pub fn extract_partition_grid(
    nal_units: &[NalUnit],
    params: &ParameterSets,
) -> Result<PartitionGrid, BitvueError> {
    let pic = picture_slices(nal_units, params).ok_or_else(no_picture)?;
    let (w, h) = pic.size();
    let ctu = pic.sps.ctu_size();
    grid_dims(w, h, ctu)?;
    let mut grid = PartitionGrid::new(w, h, ctu);
    for c in picture_ctus(&pic) {
        for cu in &c.coding_units {
            let partition_type = match cu.split_mode {
                SplitMode::None => PartitionType::None,
                SplitMode::QuadTree => PartitionType::Split,
                SplitMode::HorzB => PartitionType::Horz,
                SplitMode::VertB => PartitionType::Vert,
                SplitMode::HorzT => PartitionType::Horz4,
                SplitMode::VertT => PartitionType::Vert4,
            };
            grid.add_block(PartitionBlock::new_vvc(
                cu.x,
                cu.y,
                cu.width,
                cu.height,
                partition_type,
                cu.cqt_depth.saturating_add(cu.mtt_depth),
                cu.tree_type,
            ));
        }
    }
    Ok(grid)
}

/// RBSP offsets of `slice_data()`'s substreams (7.4.8): `sh_entry_point_offset_minus1` counts
/// the NAL unit bytes including emulation prevention bytes, so each start is found in
/// `raw` (the payload with them) and mapped back to the RBSP. `None` when `raw` does not
/// reduce to `rbsp` the way 7.4.2 removes emulation prevention bytes.
fn substream_starts(rbsp: &[u8], raw: &[u8], sh: &SliceHeader) -> Option<Vec<usize>> {
    // rbsp_index_of[raw index] for every raw byte kept in the RBSP.
    let mut kept = Vec::with_capacity(raw.len());
    let mut zeros = 0;
    for (i, &b) in raw.iter().enumerate() {
        if zeros >= 2 && b == 3 {
            zeros = 0;
            continue;
        }
        kept.push(i);
        zeros = if b == 0 { zeros + 1 } else { 0 };
    }
    if kept.len() != rbsp.len() || kept.iter().zip(rbsp).any(|(&i, &b)| raw[i] != b) {
        return None;
    }
    let mut raw_pos = *kept.get(sh.slice_data_byte_offset)?;
    let mut out = vec![sh.slice_data_byte_offset];
    for o in &sh.sh_entry_point_offset_minus1 {
        raw_pos += *o as usize + 1;
        out.push(kept.partition_point(|&i| i < raw_pos));
    }
    Some(out)
}

/// CTUs of one slice in decoding order (`CtbAddrInCurrSlice`, 6.5.1), from `slice_data()`
/// (`ctu.rs`). Every CTB of the slice gets a [`CodingTreeUnit`] carrying `SliceQpY`, with the
/// CUs whose prediction mode was parsed.
pub fn parse_slice_ctus(
    nal: &NalUnit,
    sh: &SliceHeader,
    pic: &PictureSlices,
) -> Vec<CodingTreeUnit> {
    let sps = &pic.sps;
    let ctb = sps.ctu_size();
    let w = sh.pic_width_in_ctbs.max(1);
    let qp = sh
        .slice_qp_y
        .clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16;
    let all_intra = sh.sh_slice_type == SliceType::I
        && !sps.sps_ibc_enabled_flag
        && !sps.sps_palette_enabled_flag;
    let mut out: Vec<CodingTreeUnit> = sh
        .ctb_addrs()
        .iter()
        .map(|&a| CodingTreeUnit {
            slice_qp: qp,
            all_intra,
            ..CodingTreeUnit::new((a % w) * ctb, (a / w) * ctb, ctb)
        })
        .collect();
    let Some(ph) = sh.picture_header(pic.ph.as_ref()) else {
        return out;
    };
    let rbsp = nal.rbsp();
    let starts = substream_starts(rbsp, &nal.raw_payload, sh)
        .unwrap_or_else(|| vec![sh.slice_data_byte_offset]);
    let input = ctu::SliceInput {
        sps,
        pps: &pic.pps,
        ph,
        sh,
        alf_aps: &pic.alf_aps,
    };
    for (c, p) in out
        .iter_mut()
        .zip(ctu::parse_slice_data(&input, rbsp, &starts))
    {
        c.complete = p.complete;
        c.stop = p.stop.map(|s| s.reason().to_string());
        c.coding_units = p.cus.iter().map(coding_unit).collect();
    }
    out
}

fn coding_unit(p: &ParsedCu) -> CodingUnit {
    let mv = |m: Option<(i32, i32)>| m.map(|(x, y)| MotionVector::new(x, y));
    CodingUnit {
        x: p.x,
        y: p.y,
        width: p.w,
        height: p.h,
        pred_mode: match p.mode {
            CuMode::Intra => PredMode::Intra,
            CuMode::Palette => PredMode::Palette,
            CuMode::Ibc => PredMode::Ibc,
            CuMode::Inter if p.skip => PredMode::Skip,
            CuMode::Inter => PredMode::Inter,
        },
        skip_flag: p.skip,
        merge_flag: p.merge,
        split_mode: match p.split {
            Split::None => SplitMode::None,
            Split::Qt => SplitMode::QuadTree,
            Split::BtHor => SplitMode::HorzB,
            Split::BtVer => SplitMode::VertB,
            Split::TtHor => SplitMode::HorzT,
            Split::TtVer => SplitMode::VertT,
        },
        cqt_depth: p.cqt_depth,
        mtt_depth: p.mtt_depth,
        tree_type: match p.tree {
            Tree::Single => 0,
            Tree::DualLuma => 1,
            Tree::DualChroma => 2,
        },
        mvd_l0: mv(p.mvd[0]),
        mvd_l1: mv(p.mvd[1]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The NAL units of the first picture of a clip in test_data whose single slice is
    /// Verified, with the parameter sets before it.
    fn verified_picture() -> Vec<NalUnit> {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../test_data/vvc_vvenc_128x64_pan_wpp_sao.266"
        );
        let units = crate::parse_nal_units(&std::fs::read(path).unwrap()).unwrap();
        let ps = ParameterSets::default();
        for i in (0..units.len()).filter(|&i| units[i].nal_type().is_vcl()) {
            let mut pic: Vec<NalUnit> = units[..i]
                .iter()
                .filter(|u| !u.nal_type().is_vcl())
                .cloned()
                .collect();
            pic.push(units[i].clone());
            if decode_outcome(&pic, &ps).is_ok_and(|o| o.is_verified()) {
                return pic;
            }
        }
        panic!("no Verified picture");
    }

    /// The same slice twice in one picture: every CTU is parsed to its end in both copies and
    /// the picture is covered, but two slices hold each CTU, so it is not Verified, and each CTU
    /// counts once.
    #[test]
    fn a_slice_held_twice_is_not_verified() {
        let nals = verified_picture();
        let pic = picture_slices(&nals, &ParameterSets::default()).unwrap();
        let once = picture_outcome(&pic).unwrap();
        assert!(once.is_verified());
        let mut twice = pic.clone();
        twice.slices.push(pic.slices[0].clone());
        let o = picture_outcome(&twice).unwrap();
        assert_eq!(o.units_decoded, once.units_decoded);
        assert!(!o.end_conformant && !o.is_verified());
    }

    /// A slice whose CTBs lie partly outside the picture or leave part of it uncovered: not
    /// Verified, and the CTUs outside count for nothing.
    #[test]
    fn a_slice_not_matching_the_picture_is_not_verified() {
        let nals = verified_picture();
        let pic = picture_slices(&nals, &ParameterSets::default()).unwrap();
        let total = picture_outcome(&pic).unwrap().units_total;
        let rect = |x1, y1| crate::pps::CtbRect {
            x0: 0,
            x1,
            y0: 0,
            y1,
        };
        let (w, h) = pic.size();
        let ctu = pic.sps.ctu_size();
        let (cols, rows) = (w.div_ceil(ctu), h.div_ceil(ctu));
        for (r, what) in [
            (rect(cols + 1, rows), "wider than the picture"),
            (rect(cols, rows + 1), "taller than the picture"),
            (
                rect(cols.saturating_sub(1).max(1), rows),
                "part of the picture",
            ),
        ] {
            let mut bad = pic.clone();
            bad.slices[0].1.ctb_rects = vec![r];
            if bad.slices[0].1.ctb_addrs() == pic.slices[0].1.ctb_addrs() {
                continue; // a one-CTU-wide picture has no smaller slice
            }
            let o = picture_outcome(&bad).unwrap();
            assert_eq!(o.units_total, total, "{what}");
            assert!(o.units_decoded <= total, "{what}");
            assert!(!o.is_verified(), "{what}: {o:?}");
        }
    }

    /// A coded slice NAL unit whose header does not parse leaves the picture not Verified even
    /// when the slices that parse cover it.
    #[test]
    fn a_slice_header_that_does_not_parse_is_not_verified() {
        let mut nals = verified_picture();
        let mut broken = nals.last().unwrap().clone();
        broken.payload.clear();
        broken.raw_payload.clear();
        nals.push(broken);
        let pic = picture_slices(&nals, &ParameterSets::default()).unwrap();
        assert_eq!((pic.slices.len(), pic.failed_slices), (1, 1));
        let o = decode_outcome(&nals, &ParameterSets::default()).unwrap();
        assert_eq!(o.units_decoded, o.units_total);
        assert!(!o.is_verified());
    }

    fn sh(offset: usize, entries: Vec<u32>) -> SliceHeader {
        SliceHeader {
            slice_data_byte_offset: offset,
            sh_entry_point_offset_minus1: entries,
            ..SliceHeader::default()
        }
    }

    /// 7.4.8: entry point offsets count the emulation prevention bytes of the NAL unit, so
    /// a substream after an `00 00 03` starts one RBSP byte earlier than the raw count.
    #[test]
    fn substream_starts_map_raw_offsets_to_rbsp() {
        // raw: header 2 bytes | 00 00 03 01 | 07 08 | 00 00 03 00 | 09
        let raw = [0xaa, 0xbb, 0, 0, 3, 1, 7, 8, 0, 0, 3, 0, 9];
        let rbsp = [0xaa, 0xbb, 0, 0, 1, 7, 8, 0, 0, 0, 9];
        // substream 0 = raw 2..6 (4 bytes incl. EPB), substream 1 = raw 6..8, 2 = raw 8..
        let s = substream_starts(&rbsp, &raw, &sh(2, vec![3, 1])).unwrap();
        assert_eq!(s, vec![2, 5, 7]);
        // An offset past an EPB that ends in the middle of `00 00 03`: the next kept byte.
        let s = substream_starts(&rbsp, &raw, &sh(2, vec![2])).unwrap();
        assert_eq!(s, vec![2, 4]);
        // Offsets past the end map to the RBSP end.
        let s = substream_starts(&rbsp, &raw, &sh(2, vec![100])).unwrap();
        assert_eq!(s, vec![2, rbsp.len()]);
        // No entry points: one substream.
        assert_eq!(
            substream_starts(&rbsp, &raw, &sh(0, vec![])).unwrap(),
            vec![0]
        );
    }

    #[test]
    fn substream_starts_reject_inconsistent_input() {
        let raw = [0, 0, 3, 1, 2];
        // An RBSP that is not raw minus its EPBs.
        assert!(substream_starts(&[0, 0, 3, 1, 2], &raw, &sh(0, vec![])).is_none());
        assert!(substream_starts(&[0, 0, 1, 9], &raw, &sh(0, vec![])).is_none());
        assert!(substream_starts(&[0, 0, 1], &raw, &sh(0, vec![])).is_none());
        // slice_data() past the RBSP end.
        assert!(substream_starts(&[0, 0, 1, 2], &raw, &sh(4, vec![])).is_none());
        // `03` after a single zero is data, not an EPB.
        let raw = [0, 3, 0, 0, 3];
        assert_eq!(
            substream_starts(&[0, 3, 0, 0], &raw, &sh(1, vec![])).unwrap(),
            vec![1]
        );
    }
}
