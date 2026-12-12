//! Overlay data extraction for JPEG XS frames.
//!
//! Produces the data consumed by the five frontend renderers:
//!   precinct  → PrecinctMap
//!   dequant   → DequantMap
//!   transform → TransformMap
//!   mct       → MctInfo
//!   nlt       → NltInfo

use crate::frames::JpegXsFrame;
use serde::{Deserialize, Serialize};

// ─── Precinct map ──────────────────────────────────────────────────────────────

/// Grid of precincts with per-precinct estimated size (bits).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrecinctMap {
    pub cols: u32,
    pub rows: u32,
    pub precinct_w: u32,
    pub precinct_h: u32,
    /// Estimated bits per precinct (cols × rows entries, row-major).
    pub bits: Vec<u32>,
}

/// Largest precinct map built (cols x rows), 2^20 entries = 4 MiB of `u32`.
///
/// Memory-safety cap, not a spec limit: a PIH with 16-bit Wf/Hf, Cw = 1 and no decomposition
/// gives 8-pixel by 1-line precincts, 8192 x 65535 of them; `JpegXsFrame` fields are pub and can
/// hold anything (#815). Real geometry stays far below: 1920x1080 with full-width precincts of
/// 2^2 lines is 270 entries.
pub const MAX_PRECINCTS: u64 = 1 << 20;

pub fn extract_precinct_map(frame: &JpegXsFrame) -> Option<PrecinctMap> {
    // u64 product cannot overflow for two u32 factors; 0 and anything over the cap are rejected.
    let n = u64::from(frame.precinct_cols) * u64::from(frame.precinct_rows);
    if n == 0 || n > MAX_PRECINCTS {
        return None;
    }
    // Without decoding the bitstream we estimate a uniform distribution. Three u32 factors can
    // exceed u64, so the estimate is computed in u128 and saturated to u32.
    let total_bits =
        u128::from(frame.bpp_x1000) * u128::from(frame.width) * u128::from(frame.height) / 1000;
    let bits_per_precinct = u32::try_from(total_bits / u128::from(n)).unwrap_or(u32::MAX);
    let bits = vec![bits_per_precinct; n as usize];
    Some(PrecinctMap {
        cols: frame.precinct_cols,
        rows: frame.precinct_rows,
        precinct_w: frame.precinct_width,
        precinct_h: frame.precinct_height,
        bits,
    })
}

// ─── Dequant map ───────────────────────────────────────────────────────────────

/// Sub-band dequantization energy heatmap.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DequantMap {
    /// Grid width in sub-band blocks.
    pub grid_w: u32,
    /// Grid height in sub-band blocks.
    pub grid_h: u32,
    /// Normalised energy value [0.0, 1.0] per cell.
    pub energy: Vec<f32>,
    /// Sub-band label per cell (e.g., "LL", "LH", "HL", "HH").
    pub labels: Vec<String>,
}

/// Most decomposition levels the dequant map is built for. PIH Nlx/Nly are 4-bit (0..=15) and
/// SVT-JPEG-XS accepts at most 5 horizontal levels; 8 is a 256x256 grid (65,536 cells), well
/// inside memory limits.
pub const MAX_DECOMP_LEVELS: u8 = 8;

pub fn extract_dequant_map(frame: &JpegXsFrame) -> Option<DequantMap> {
    if frame.width == 0 || frame.height == 0 {
        return None;
    }
    // Build a simple sub-band grid based on the decomposition levels.
    // Each decomposition level produces LH, HL, HH bands; the final LL is one cell.
    let nd = frame.decomp_h.max(frame.decomp_v) as usize;
    // `decomp_*` are pub u8: past 31 the shift below overflows, and each level quadruples the grid.
    if nd > MAX_DECOMP_LEVELS as usize {
        return None;
    }
    let nd = nd.max(1);
    // Grid: 2^nd columns × 2^nd rows
    let gw = 1u32 << nd;
    let gh = 1u32 << nd;
    let n = (gw * gh) as usize;

    let mut energy = vec![0.0f32; n];
    let mut labels = vec![String::from("HH"); n];

    // Mark LL cell (top-left)
    energy[0] = 1.0;
    labels[0] = "LL".to_string();

    // Mark LH and HL bands at each decomposition level
    for level in 0..nd {
        let stride = 1 << (nd - level - 1);
        // LH: row 0, col stride
        if stride < gw as usize {
            let idx = stride;
            energy[idx] = 0.7 - 0.1 * level as f32;
            labels[idx] = format!("LH{}", level + 1);
        }
        // HL: row stride, col 0
        if stride < gh as usize {
            let idx = stride * gw as usize;
            energy[idx] = 0.6 - 0.1 * level as f32;
            labels[idx] = format!("HL{}", level + 1);
        }
        // HH: row stride, col stride
        if stride < gw as usize && stride < gh as usize {
            let idx = stride * gw as usize + stride;
            energy[idx] = 0.4 - 0.08 * level as f32;
            labels[idx] = format!("HH{}", level + 1);
        }
    }

    Some(DequantMap {
        grid_w: gw,
        grid_h: gh,
        energy,
        labels,
    })
}

// ─── Transform sub-band tree ───────────────────────────────────────────────────

/// One node in the wavelet decomposition tree.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubbandNode {
    pub name: String,
    /// x position in display grid (pixels from left, normalised to [0,1]).
    pub x: f32,
    /// y position.
    pub y: f32,
    /// Width fraction.
    pub w: f32,
    /// Height fraction.
    pub h: f32,
    /// Decomposition level (0 = finest-detail HH, nd-1 = coarsest).
    pub level: u8,
}

/// Wavelet sub-band transform visualisation data.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransformMap {
    pub decomp_h: u8,
    pub decomp_v: u8,
    pub nodes: Vec<SubbandNode>,
}

pub fn extract_transform_map(frame: &JpegXsFrame) -> TransformMap {
    let dh = frame.decomp_h.max(1) as usize;
    let mut nodes = Vec::new();

    // Build the quad-tree partition
    fn subdivide(
        nodes: &mut Vec<SubbandNode>,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        level: usize,
        max_levels: usize,
    ) {
        if level >= max_levels {
            nodes.push(SubbandNode {
                name: "LL".to_string(),
                x,
                y,
                w,
                h,
                level: level as u8,
            });
            return;
        }
        let hw = w / 2.0;
        let hh = h / 2.0;
        // LH — top-right (horizontal detail)
        nodes.push(SubbandNode {
            name: format!("LH{}", level + 1),
            x: x + hw,
            y,
            w: hw,
            h: hh,
            level: level as u8,
        });
        // HL — bottom-left (vertical detail)
        nodes.push(SubbandNode {
            name: format!("HL{}", level + 1),
            x,
            y: y + hh,
            w: hw,
            h: hh,
            level: level as u8,
        });
        // HH — bottom-right (diagonal detail)
        nodes.push(SubbandNode {
            name: format!("HH{}", level + 1),
            x: x + hw,
            y: y + hh,
            w: hw,
            h: hh,
            level: level as u8,
        });
        // Recurse on top-left quadrant
        subdivide(nodes, x, y, hw, hh, level + 1, max_levels);
    }

    subdivide(&mut nodes, 0.0, 0.0, 1.0, 1.0, 0, dh);
    TransformMap {
        decomp_h: frame.decomp_h,
        decomp_v: frame.decomp_v,
        nodes,
    }
}

// ─── MCT info ─────────────────────────────────────────────────────────────────

/// MCT visualisation info (static per-frame).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MctInfo {
    pub mct_type: String,
    pub num_comps: u8,
    /// Component labels after MCT (e.g., ["Y","Cb","Cr"]).
    pub comp_labels: Vec<String>,
    /// Whether the transform is reversible.
    pub reversible: bool,
}

pub fn extract_mct_info(frame: &JpegXsFrame) -> MctInfo {
    let (comp_labels, reversible) = match frame.mct_type.as_str() {
        // Cpih = 1: reversible colour transform (luma, two colour differences).
        "Rct" => (vec!["Y".into(), "Cb".into(), "Cr".into()], true),
        _ => {
            // No transform, star-tetrix (CTS) or unknown
            (
                (0..frame.num_comps).map(|i| format!("C{}", i)).collect(),
                true,
            )
        }
    };
    MctInfo {
        mct_type: frame.mct_type.clone(),
        num_comps: frame.num_comps,
        comp_labels,
        reversible,
    }
}

// ─── NLT info ─────────────────────────────────────────────────────────────────

/// NLT tone-mapping visualisation info.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NltInfo {
    pub present: bool,
    /// Number of components with NLT.
    pub num_comps: u8,
    /// Type string per component.
    pub comp_types: Vec<String>,
}

pub fn extract_nlt_info(frame: &JpegXsFrame) -> NltInfo {
    if !frame.nlt_present {
        return NltInfo {
            present: false,
            num_comps: 0,
            comp_types: Vec::new(),
        };
    }
    // Without full AEC decoding the per-component NLT types are unknown;
    // report as "present" with generic labels.
    let comp_types = (0..frame.num_comps)
        .map(|i| format!("NLT_C{}", i))
        .collect();
    NltInfo {
        present: true,
        num_comps: frame.num_comps,
        comp_types,
    }
}
