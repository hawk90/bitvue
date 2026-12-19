//! Overlay data of JPEG XS frames.
//!
//!   precinct  → [`PrecinctMap`]: size, Q and R of every precinct, from the precinct headers
//!   transform → [`TransformMap`]: the wavelet bands the picture header gives
//!   mct       → [`MctInfo`]: the colour transform the picture header gives
//!   nlt       → [`NltInfo`]: the NLT segment
//!
//! Nothing is estimated or filled in (#1133, lesson L3). A precinct the walk did not keep (see
//! [`crate::precinct`]) has no size, Q or R. The frame's [`Provenance`] counts precincts:
//! [`Provenance::Verified`] when every precinct of every slice was read and the slices end
//! exactly where the next slice's SLH and, last, the EOC start; [`Provenance::Unverified`] when
//! the walk stopped early; [`Provenance::Scaffold`] when it read no precinct. No packet is
//! decoded: the check is that the precinct sizes account for the codestream exactly.

use crate::frames::JpegXsFrame;
use crate::nlt::NltType;
use crate::precinct::{walk_precincts, PrecinctWalk};
pub use bitvue_engine::decode_provenance::{DecodeOutcome, Provenance};
use serde::{Deserialize, Serialize};

// ─── Precinct map ──────────────────────────────────────────────────────────────

/// Grid of precincts with what each precinct header says.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrecinctMap {
    pub cols: u32,
    pub rows: u32,
    pub precinct_w: u32,
    pub precinct_h: u32,
    /// Coded bits of each precinct, header included ((header bytes + Lprc) * 8); cols x rows
    /// entries, row-major, `None` for a precinct the walk did not keep.
    pub bits: Vec<Option<u32>>,
    /// Q\[p\] of each precinct, `None` as in `bits`.
    pub quantization: Vec<Option<u8>>,
    /// R\[p\] of each precinct, `None` as in `bits`.
    pub refinement: Vec<Option<u8>>,
}

/// The codestream of `frame` in `data`, the buffer it was extracted from.
fn codestream<'a>(data: &'a [u8], frame: &JpegXsFrame) -> Option<&'a [u8]> {
    data.get(frame.offset..frame.offset.checked_add(frame.size)?)
}

fn walk(data: &[u8], frame: &JpegXsFrame) -> Option<PrecinctWalk> {
    walk_precincts(codestream(data, frame)?)
}

/// What the precinct walk read of `frame`, in precincts; `None` when the frame has no precinct
/// layout (no picture header or component table, an empty picture, or more precincts than the
/// grid limit), or is not in `data`. `data` is the buffer `frame` was extracted from.
pub fn decode_outcome(data: &[u8], frame: &JpegXsFrame) -> Option<DecodeOutcome> {
    let w = walk(data, frame)?;
    let read = w.precincts_read() as u32;
    Some(DecodeOutcome {
        units_total: w.precincts.len() as u32,
        units_decoded: read,
        // A slice is kept only when it ends where the next one (last: the EOC) starts: what was
        // read always ends where it must, and a walk that kept every precinct ends where the
        // codestream ends.
        end_conformant: true,
    })
}

/// The [`Provenance`] of the frame's precinct map (see the module documentation).
pub fn frame_provenance(data: &[u8], frame: &JpegXsFrame) -> Provenance {
    decode_outcome(data, frame).map_or(Provenance::Scaffold, |o| o.provenance())
}

/// Precinct map of `frame`, from the slice and precinct headers of its codestream in `data` (the
/// buffer `frame` was extracted from). `None` when [`decode_outcome`] is `None`.
pub fn extract_precinct_map(data: &[u8], frame: &JpegXsFrame) -> Option<PrecinctMap> {
    let w = walk(data, frame)?;
    // Lprc is 24 bits and the header under 2^10 bytes, so the bits fit u32.
    let bits = w
        .precincts
        .iter()
        .map(|p| p.map(|p| (p.coded_bytes() * 8) as u32))
        .collect();
    Some(PrecinctMap {
        cols: w.cols,
        rows: w.rows,
        precinct_w: w.precinct_width,
        precinct_h: w.precinct_height,
        bits,
        quantization: w
            .precincts
            .iter()
            .map(|p| p.map(|p| p.quantization))
            .collect(),
        refinement: w
            .precincts
            .iter()
            .map(|p| p.map(|p| p.refinement))
            .collect(),
    })
}

// ─── Transform sub-band tree ───────────────────────────────────────────────────

/// One band of the wavelet decomposition.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubbandNode {
    pub name: String,
    /// x position, as a fraction of the picture width ([0,1]).
    pub x: f32,
    /// y position, as a fraction of the picture height.
    pub y: f32,
    /// Width fraction.
    pub w: f32,
    /// Height fraction.
    pub h: f32,
    /// Decomposition level (0 = finest).
    pub level: u8,
}

/// The wavelet bands of a component without vertical subsampling.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransformMap {
    pub decomp_h: u8,
    pub decomp_v: u8,
    pub nodes: Vec<SubbandNode>,
}

/// The bands of a component with Sy 1: the first Nly levels split both directions (LH top
/// right, HL bottom left, HH bottom right), the next Nlx - Nly levels split the low band
/// horizontally only (H, right half), and the low band that is left comes last (`LL` after a
/// vertical level, `L` without one). This is SVT-JPEG-XS `Pi.c` `pi_compute`'s band layout.
///
/// `None` when Nly > Nlx, which the reference decoder rejects.
pub fn extract_transform_map(frame: &JpegXsFrame) -> Option<TransformMap> {
    let (nlx, nly) = (frame.decomp_h, frame.decomp_v);
    if nly > nlx {
        return None;
    }
    let mut nodes = Vec::with_capacity(3 * usize::from(nly) + usize::from(nlx - nly) + 1);
    let (mut w, mut h) = (1.0f32, 1.0f32);
    let node = |name: String, x, y, w, h, level: u8| SubbandNode {
        name,
        x,
        y,
        w,
        h,
        level,
    };
    for level in 0..nly {
        let (hw, hh) = (w / 2.0, h / 2.0);
        let n = level + 1;
        nodes.push(node(format!("LH{n}"), hw, 0.0, hw, hh, level));
        nodes.push(node(format!("HL{n}"), 0.0, hh, hw, hh, level));
        nodes.push(node(format!("HH{n}"), hw, hh, hw, hh, level));
        (w, h) = (hw, hh);
    }
    for level in nly..nlx {
        let hw = w / 2.0;
        nodes.push(node(format!("H{}", level + 1), hw, 0.0, hw, h, level));
        w = hw;
    }
    let low = if nly > 0 { "LL" } else { "L" };
    nodes.push(node(low.to_string(), 0.0, 0.0, w, h, nlx));
    Some(TransformMap {
        decomp_h: nlx,
        decomp_v: nly,
        nodes,
    })
}

// ─── MCT info ─────────────────────────────────────────────────────────────────

/// The colour transform of a frame, as the picture header gives it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MctInfo {
    /// Cpih: "None", "Rct", "StarTetrix" or "Unknown(n)".
    pub mct_type: String,
    pub num_comps: u8,
    /// Whether the transform is reversible: `Some(true)` for Cpih 1, the reversible colour
    /// transform; `None` otherwise (no transform, a star-tetrix transform whose CTS parameters
    /// this crate does not interpret, or an unknown Cpih).
    pub reversible: Option<bool>,
}

pub fn extract_mct_info(frame: &JpegXsFrame) -> MctInfo {
    MctInfo {
        mct_type: frame.mct_type.clone(),
        num_comps: frame.num_comps,
        reversible: (frame.mct_type == "Rct").then_some(true),
    }
}

// ─── NLT info ─────────────────────────────────────────────────────────────────

/// The nonlinearity of a frame, as its NLT segment gives it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NltInfo {
    pub present: bool,
    /// Tnlt and its parameters; `None` without an NLT segment. One NLT applies to every
    /// component.
    pub nlt: Option<NltType>,
}

pub fn extract_nlt_info(frame: &JpegXsFrame) -> NltInfo {
    NltInfo {
        present: frame.nlt_present,
        nlt: frame.nlt,
    }
}
