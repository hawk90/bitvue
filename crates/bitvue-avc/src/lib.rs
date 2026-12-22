//! H.264/AVC bitstream parser for bitvue.
//!
//! This crate provides parsing capabilities for H.264/AVC (Advanced Video Coding)
//! bitstreams, extracting NAL units, parameter sets, and slice headers.
//!
//! # Features
//!
//! - NAL unit parsing with start code detection
//! - SPS (Sequence Parameter Set) parsing
//! - PPS (Picture Parameter Set) parsing

// Allow clippy warnings common in parser code
#![allow(clippy::field_reassign_with_default)]
#![allow(clippy::too_many_arguments)]
//! - Slice header parsing
//! - SEI (Supplemental Enhancement Information) parsing
//! - Syntax tree extraction for visualization
//!
//! # Example
//!
//! ```ignore
//! use bitvue_avc::{parse_avc, AvcStream};
//!
//! let data: &[u8] = &[/* AVC bitstream data */];
//! let stream = parse_avc(data)?;
//!
//! for nal in &stream.nal_units {
//!     println!("NAL type: {:?}", nal.nal_type());
//! }
//! ```

pub mod bitreader;
pub mod error;
pub mod frames;
pub mod nal;
pub mod overlay_extraction;
pub mod poc;
pub mod pps;
pub mod sei;
pub mod slice;
pub mod sps;

pub use bitreader::{remove_emulation_prevention_bytes, BitReader};
pub use error::{AvcError, Result};
pub use frames::{
    avc_frame_to_unit_node, avc_frames_to_unit_nodes, extract_annex_b_frames,
    extract_frame_at_index, pictures, AvcFrame, AvcFrameType, Picture,
};
pub use nal::{
    find_nal_units, parse_nal_header, parse_nal_units, NalUnit, NalUnitHeader, NalUnitType,
};
pub use overlay_extraction::{
    decode_outcome, extract_mb_type_grid, extract_mv_grid, extract_partition_grid,
    extract_prediction_mode_grid, extract_qp_grid, extract_ref_idx_grid, frame_provenance,
    picture_slices, DecodeOutcome, Macroblock, MbType, MotionVector, Provenance, SliceMacroblocks,
};
pub use pps::{parse_pps, Pps};
pub use sei::{parse_sei, SeiMessage, SeiPayloadType};
pub use slice::{
    parse_partition_a_header, parse_partition_bc_header, parse_partition_slice_id,
    parse_slice_header, PartitionHeader, SliceHeader, SliceType,
};
pub use sps::{parse_sps, ChromaFormat, ProfileIdc, Sps};

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Parsed H.264/AVC bitstream.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AvcStream {
    /// All NAL units in the stream.
    pub nal_units: Vec<NalUnit>,
    /// Sequence Parameter Sets (indexed by sps_id).
    pub sps_map: HashMap<u8, Sps>,
    /// Picture Parameter Sets (indexed by pps_id).
    pub pps_map: HashMap<u8, Pps>,
    /// Parsed slice headers.
    pub slices: Vec<ParsedSlice>,
    /// SEI messages.
    pub sei_messages: Vec<SeiMessage>,
    /// Slice data partitions B and C (nal_unit_type 3, 4) whose slice_id parses.
    #[serde(default)]
    pub partitions: Vec<ParsedPartition>,
}

/// A parsed slice with its header and associated metadata.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParsedSlice {
    /// Index of the NAL unit containing this slice.
    pub nal_index: usize,
    /// Parsed slice header.
    pub header: SliceHeader,
    /// PicOrderCnt of the picture (frame or field) the slice belongs to (H.264 8.2.1). For a
    /// picture with memory_management_control_operation 5 this is the value after the reset,
    /// 0, which output order uses; the counts the picture is decoded with are in
    /// [`poc::derive`].
    pub poc: i32,
    /// Frame number.
    pub frame_num: u32,
    /// The slice is the first one of a new primary coded picture: 7.4.1.2.4, or a second slice
    /// at macroblock 0 of a colour plane, or the first slice after an access unit delimiter.
    /// Slices of a picture may come in any order (arbitrary slice order), so it need not be at
    /// first_mb_in_slice 0. A redundant slice (redundant_pic_cnt > 0) never is.
    #[serde(default)]
    pub first_in_picture: bool,
    /// slice_id of a slice data partition A (nal_unit_type 2, 7.3.2.9.1); None for a slice
    /// without partitioning (nal_unit_type 1, 5).
    #[serde(default)]
    pub slice_id: Option<u32>,
}

/// A slice data partition B or C (nal_unit_type 3, 4; 7.3.2.9.2, 7.3.2.9.3). It belongs to the
/// slice whose partition A has the same slice_id, colour_plane_id and redundant_pic_cnt in the
/// same access unit (7.4.2.8, 7.4.1.2.5).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParsedPartition {
    /// Index of the NAL unit of this partition.
    pub nal_index: usize,
    /// slice_id, the first syntax element of the partition: read without parameter sets.
    pub slice_id: u32,
    /// The partition A of the same slice (an index in [`AvcStream::slices`]) and this
    /// partition's header, read with that partition A's SPS and PPS. None when no partition A
    /// of the access unit so far matches (it was lost, its header did not parse, or the
    /// partition comes before it).
    pub partition_a: Option<(usize, PartitionHeader)>,
}

impl AvcStream {
    /// Get SPS by ID.
    pub fn get_sps(&self, id: u8) -> Option<&Sps> {
        self.sps_map.get(&id)
    }

    /// Get PPS by ID.
    pub fn get_pps(&self, id: u8) -> Option<&Pps> {
        self.pps_map.get(&id)
    }

    /// Get video dimensions from SPS.
    pub fn dimensions(&self) -> Option<(u32, u32)> {
        self.sps_map
            .values()
            .next()
            .map(|sps| (sps.display_width(), sps.display_height()))
    }

    /// Get frame rate from SPS timing info.
    pub fn frame_rate(&self) -> Option<f64> {
        for sps in self.sps_map.values() {
            if let Some(ref vui) = sps.vui_parameters {
                if vui.timing_info_present_flag && vui.time_scale > 0 && vui.num_units_in_tick > 0 {
                    // H.264 frame rate = time_scale / (2 * num_units_in_tick) for interlaced
                    // or time_scale / num_units_in_tick for progressive
                    let fps = vui.time_scale as f64 / (2.0 * vui.num_units_in_tick as f64);
                    return Some(fps);
                }
            }
        }
        None
    }

    /// Get bit depth for luma.
    pub fn bit_depth_luma(&self) -> Option<u8> {
        self.sps_map.values().next().map(|sps| sps.bit_depth_luma())
    }

    /// Get bit depth for chroma.
    pub fn bit_depth_chroma(&self) -> Option<u8> {
        self.sps_map
            .values()
            .next()
            .map(|sps| sps.bit_depth_chroma())
    }

    /// Get chroma format.
    pub fn chroma_format(&self) -> Option<ChromaFormat> {
        self.sps_map
            .values()
            .next()
            .map(|sps| sps.chroma_format_idc)
    }

    /// Count pictures: the slices that start a new primary coded picture
    /// ([`ParsedSlice::first_in_picture`]). A field pair counts as two.
    pub fn frame_count(&self) -> usize {
        self.slices.iter().filter(|s| s.first_in_picture).count()
    }

    /// Get all IDR frames.
    pub fn idr_frames(&self) -> Vec<&ParsedSlice> {
        self.slices
            .iter()
            .filter(|s| {
                let nal = &self.nal_units[s.nal_index];
                matches!(nal.header.nal_unit_type, NalUnitType::IdrSlice)
            })
            .collect()
    }

    /// Get profile string.
    pub fn profile_string(&self) -> Option<String> {
        self.sps_map
            .values()
            .next()
            .map(|sps| sps.profile_idc.to_string())
    }

    /// Get level string (e.g., "4.1").
    pub fn level_string(&self) -> Option<String> {
        self.sps_map.values().next().map(|sps| {
            let major = sps.level_idc / 10;
            let minor = sps.level_idc % 10;
            format!("{}.{}", major, minor)
        })
    }
}

/// Parse H.264/AVC bitstream from Annex B byte stream.
pub fn parse_avc(data: &[u8]) -> Result<AvcStream> {
    let nal_units = parse_nal_units(data)?;

    let mut sps_map = HashMap::new();
    let mut pps_map = HashMap::new();
    let mut slices = Vec::new();
    let mut sei_messages = Vec::new();
    let mut partitions = Vec::new();

    // POC state (8.2.1) and the picture the last slice belonged to: its first slice header,
    // IdrPicFlag, nal_ref_idc and POC.
    let mut poc_state = poc::PocState::default();
    let mut current_picture: Option<CurrentPicture> = None;
    // The partitions A of the current access unit (indices in `slices`), for the partitions
    // B and C after them.
    let mut access_unit_partitions_a: Vec<usize> = Vec::new();

    for (nal_index, nal) in nal_units.iter().enumerate() {
        let nal_type = nal.header.nal_unit_type;
        let ref_idc = nal.header.nal_ref_idc;
        match nal_type {
            NalUnitType::Sps => {
                if let Ok(sps) = sps::parse_sps(&nal.payload) {
                    sps_map.insert(sps.seq_parameter_set_id, sps);
                }
            }
            NalUnitType::Pps => {
                if let Ok(pps) = pps::parse_pps(&nal.payload) {
                    pps_map.insert(pps.pic_parameter_set_id, pps);
                }
            }
            NalUnitType::Sei => {
                if let Ok(messages) = parse_sei(&nal.payload) {
                    sei_messages.extend(messages);
                }
            }
            // An access unit delimiter starts a new access unit (7.4.1.2.3): the next primary
            // slice starts a new picture.
            NalUnitType::Aud => {
                current_picture = None;
                access_unit_partitions_a.clear();
            }
            // A slice: without partitioning (7.3.2.8), or partition A, which holds the slice
            // header followed by slice_id (7.3.2.9.1).
            t if t.has_slice_header() => {
                let parsed = if nal_type == NalUnitType::SliceDataA {
                    slice::parse_partition_a_header(&nal.payload, &sps_map, &pps_map, ref_idc)
                        .map(|(header, id)| (header, Some(id)))
                } else {
                    slice::parse_slice_header(&nal.payload, &sps_map, &pps_map, nal_type, ref_idc)
                        .map(|header| (header, None))
                };
                if let Ok((header, slice_id)) = parsed {
                    let is_idr = nal_type == NalUnitType::IdrSlice;
                    let sps = pps_map
                        .get(&header.pic_parameter_set_id)
                        .and_then(|pps| sps_map.get(&pps.seq_parameter_set_id));
                    let (poc, first_in_picture) = slice_poc(
                        sps,
                        &header,
                        is_idr,
                        ref_idc,
                        &mut poc_state,
                        &mut current_picture,
                    );
                    if first_in_picture {
                        access_unit_partitions_a.clear();
                    }
                    if slice_id.is_some() {
                        access_unit_partitions_a.push(slices.len());
                    }
                    slices.push(ParsedSlice {
                        nal_index,
                        frame_num: header.frame_num,
                        header,
                        poc,
                        first_in_picture,
                        slice_id,
                    });
                }
            }
            t if t.is_partition_b_or_c() => {
                if let Ok(slice_id) = slice::parse_partition_slice_id(&nal.payload) {
                    let partition_a = find_partition_a(
                        &nal.payload,
                        slice_id,
                        &access_unit_partitions_a,
                        &slices,
                        &sps_map,
                        &pps_map,
                    );
                    partitions.push(ParsedPartition {
                        nal_index,
                        slice_id,
                        partition_a,
                    });
                }
            }
            _ => {}
        }
    }

    Ok(AvcStream {
        nal_units,
        sps_map,
        pps_map,
        slices,
        sei_messages,
        partitions,
    })
}

/// The partition A of a partition B or C with `slice_id` among the partitions A of the access
/// unit (`candidates`, indices in `slices`), latest first: the one whose slice_id,
/// colour_plane_id and redundant_pic_cnt the partition repeats, its header read with that
/// partition A's parameter sets (7.3.2.9.2: colour_plane_id and redundant_pic_cnt are present
/// by the SPS and PPS flags).
fn find_partition_a(
    payload: &[u8],
    slice_id: u32,
    candidates: &[usize],
    slices: &[ParsedSlice],
    sps_map: &HashMap<u8, Sps>,
    pps_map: &HashMap<u8, Pps>,
) -> Option<(usize, PartitionHeader)> {
    candidates.iter().rev().find_map(|&index| {
        let a = &slices[index];
        if a.slice_id != Some(slice_id) {
            return None;
        }
        let pps = pps_map.get(&a.header.pic_parameter_set_id)?;
        let sps = sps_map.get(&pps.seq_parameter_set_id)?;
        let header = slice::parse_partition_bc_header(payload, sps, pps).ok()?;
        (header.colour_plane_id == a.header.colour_plane_id
            && header.redundant_pic_cnt == a.header.redundant_pic_cnt)
            .then_some((index, header))
    })
}

/// The picture the last slice belonged to, for [`slice_poc`].
struct CurrentPicture {
    /// Its first slice header, IdrPicFlag and nal_ref_idc.
    first: (SliceHeader, bool, u8),
    poc: i32,
    /// Colour planes (bit colour_plane_id) that already had a slice with first_mb_in_slice 0.
    planes_at_mb0: u8,
}

/// POC of a slice and whether it starts a new picture. The POC is derived (8.2.1) on the first
/// slice of a picture and is the same value for the other slices of it. Redundant slices
/// (redundant_pic_cnt > 0) take the POC of the primary picture and leave the state alone.
///
/// A slice starts a new picture when 7.4.1.2.4 says so, or when it starts at macroblock 0 of a
/// colour plane that already had one: the two pictures around an mmco 5 can share every field
/// 7.4.1.2.4 compares (frame_num 1 before and after, POC type 2). Any other slice belongs to
/// the current picture wherever it starts (arbitrary slice order). This is the one picture
/// boundary rule of the crate: [`frames::extract_annex_b_frames`] groups slices by it.
fn slice_poc(
    sps: Option<&Sps>,
    header: &SliceHeader,
    is_idr: bool,
    ref_idc: u8,
    state: &mut poc::PocState,
    current: &mut Option<CurrentPicture>,
) -> (i32, bool) {
    // Unreachable from parse_avc: the slice header does not parse without its SPS.
    let Some(sps) = sps else {
        return (0, true);
    };
    let plane = 1u8 << (header.colour_plane_id & 3);
    if let Some(cur) = current.as_mut() {
        if header.redundant_pic_cnt > 0 {
            return (cur.poc, false);
        }
        let (first, first_idr, first_ref) = &cur.first;
        let repeated_mb0 = header.first_mb_in_slice == 0 && cur.planes_at_mb0 & plane != 0;
        if !repeated_mb0
            && !poc::first_slice_of_new_picture(
                sps,
                (first, *first_idr, *first_ref),
                (header, is_idr, ref_idc),
            )
        {
            if header.first_mb_in_slice == 0 {
                cur.planes_at_mb0 |= plane;
            }
            return (cur.poc, false);
        }
    }
    let input = poc::PocInput::new(header, is_idr, ref_idc);
    let mut cnt = poc::derive(sps, &input, state);
    if input.mmco5 {
        cnt = poc::after_mmco5(cnt);
    }
    let value = poc::to_i32(cnt.value());
    *current = Some(CurrentPicture {
        first: (header.clone(), is_idr, ref_idc),
        poc: value,
        planes_at_mb0: if header.first_mb_in_slice == 0 {
            plane
        } else {
            0
        },
    });
    (value, true)
}

/// Stream info without the per-picture details: NAL unit and parameter set counts, the first
/// SPS's size, profile and level, and the pictures of [`frames::pictures`] (#966: it used to
/// count one frame per slice NAL unit, so a picture of four slices counted four). Like
/// [`extract_annex_b_frames`] and unlike [`AvcStream::frame_count`], which counts the pictures
/// with a parsed slice, a picture whose slice headers do not parse counts too.
pub fn parse_avc_quick(data: &[u8]) -> Result<AvcQuickInfo> {
    let stream = parse_avc(data)?;
    let count = |t: NalUnitType| {
        stream
            .nal_units
            .iter()
            .filter(|nal| nal.nal_type() == t)
            .count()
    };
    let first_sps = stream
        .nal_units
        .iter()
        .find(|nal| nal.nal_type() == NalUnitType::Sps)
        .and_then(|nal| sps::parse_sps(&nal.payload).ok());
    let pictures = frames::pictures(&stream);

    Ok(AvcQuickInfo {
        nal_count: stream.nal_units.len(),
        sps_count: count(NalUnitType::Sps),
        pps_count: count(NalUnitType::Pps),
        idr_count: pictures.iter().filter(|p| p.is_idr).count(),
        frame_count: pictures.len(),
        width: first_sps.as_ref().map(|sps| sps.display_width()),
        height: first_sps.as_ref().map(|sps| sps.display_height()),
        profile: first_sps.as_ref().map(|sps| sps.profile_idc as u8),
        level: first_sps.as_ref().map(|sps| sps.level_idc),
    })
}

/// Quick stream info without full parsing.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AvcQuickInfo {
    /// Total NAL unit count.
    pub nal_count: usize,
    /// SPS count.
    pub sps_count: usize,
    /// PPS count.
    pub pps_count: usize,
    /// IDR pictures.
    pub idr_count: usize,
    /// Pictures (frames or fields; [`frames::pictures`]).
    pub frame_count: usize,
    /// Video width.
    pub width: Option<u32>,
    /// Video height.
    pub height: Option<u32>,
    /// Profile IDC.
    pub profile: Option<u8>,
    /// Level IDC.
    pub level: Option<u8>,
}

#[cfg(test)]
mod header_tests;
#[cfg(test)]
mod test_support;
#[cfg(test)]
mod tests;

#[cfg(test)]
bitvue_test_alloc::install!();
