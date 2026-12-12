//! Overlay data extraction from VVC/H.266 bitstreams: the QP, MV/prediction mode and
//! partition grids of one picture.
//!
//! The CTU syntax is read by `ctu.rs` with the CABAC of 9.3 (`cabac.rs`): SAO/ALF syntax,
//! the coding tree with every split, and each coding unit's prediction mode, merge data and
//! MVDs. Parsing stops at syntax not implemented (intra prediction modes, palette, residual
//! coding) and resumes at the next substream (tile or WPP row). So:
//!
//! - QP: `SliceQpY` per CTU (7.4.8); `cu_qp_delta` is residual syntax and not applied.
//! - Prediction mode: the CUs actually parsed; I slices without IBC and palette are intra
//!   throughout (inferred, 7.4.11.5); every other block is `BlockMode::None` (not known).
//! - Motion vectors: not derived (merge candidates and MVP, 8.5.2, are not implemented); every
//!   vector is `MISSING`. The parsed MVDs are on [`CodingUnit`].
//! - Partitions: the parsed CUs; a CTU not parsed to its end also gets a whole-CTU block.

use crate::aps::{parse_alf_aps, AlfAps};
use crate::ctu::{self, CuMode, ParsedCu, Split, Tree};
use crate::nal::{NalUnit, NalUnitType};
use crate::pps::{parse_pps, Pps};
use crate::slice::{
    parse_picture_header, parse_slice_header, ParameterSets, PictureHeader, SliceHeader, SliceType,
};
use crate::sps::{parse_sps, Sps};
use bitvue_engine::{
    limits::{MAX_GRID_BLOCKS, MAX_GRID_DIMENSION},
    mv_overlay::{BlockMode, MVGrid, MotionVector as CoreMV},
    partition_grid::{PartitionBlock, PartitionGrid, PartitionType},
    qp_heatmap::QPGrid,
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
                Err(e) => abseil::vlog!(1, "VVC overlay: slice header not parsed: {}", e),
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

/// Extract the QP grid (one value per CTU) of the first picture in `nal_units`.
///
/// Each CTU gets its slice's `SliceQpY` (7.4.8); CTUs of slices that did not parse keep
/// `base_qp`.
pub fn extract_qp_grid(
    nal_units: &[NalUnit],
    params: &ParameterSets,
    base_qp: i16,
) -> Result<QPGrid, BitvueError> {
    let pic = picture_slices(nal_units, params).ok_or_else(no_picture)?;
    let ctu = pic.sps.ctu_size();
    let (w, h) = pic.size();
    let (gw, _gh, total) = grid_dims(w, h, ctu)?;
    let mut qp = vec![base_qp; total];
    for (_, sh) in &pic.slices {
        let q = sh
            .slice_qp_y
            .clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16;
        for a in sh.ctb_addrs() {
            let (x, y) = (
                a % sh.pic_width_in_ctbs.max(1),
                a / sh.pic_width_in_ctbs.max(1),
            );
            if let Some(v) = qp.get_mut((y * gw + x) as usize) {
                *v = q;
            }
        }
    }
    Ok(QPGrid::new(gw, ctu_rows(h, ctu), ctu, ctu, qp, base_qp))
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

/// Extract the partition grid of the first picture in `nal_units`: the parsed CUs, and a
/// whole-CTU block for every CTU not parsed to its end.
pub fn extract_partition_grid(
    nal_units: &[NalUnit],
    params: &ParameterSets,
) -> Result<PartitionGrid, BitvueError> {
    let pic = picture_slices(nal_units, params).ok_or_else(no_picture)?;
    let (w, h) = pic.size();
    let ctu = pic.sps.ctu_size();
    let (gw, _gh, total) = grid_dims(w, h, ctu)?;
    let mut grid = PartitionGrid::new(w, h, ctu);
    let mut complete = vec![false; total];
    for c in picture_ctus(&pic) {
        let i = (c.y / ctu * gw + c.x / ctu) as usize;
        if let Some(v) = complete.get_mut(i) {
            *v = c.complete;
        }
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
    for i in (0..total).filter(|i| !complete[*i]) {
        let (x, y) = (i as u32 % gw * ctu, i as u32 / gw * ctu);
        grid.add_block(PartitionBlock::new(
            x,
            y,
            ctu.min(w - x),
            ctu.min(h - y),
            PartitionType::None,
            0,
        ));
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
