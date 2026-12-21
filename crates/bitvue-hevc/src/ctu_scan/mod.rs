//! The CABAC parse of slice_segment_data() (H.265 7.3.8, 9.3): every coding tree unit of every
//! slice segment of a picture, residual included.
//!
//! For every CTU: sao() (7.3.8.3), the coding quadtree (7.3.8.4), coding units (7.3.8.5) with
//! pcm_sample() (7.3.8.7, followed by the re-initialization of the arithmetic decoder, 9.3.2.5),
//! intra prediction modes (the most probable modes of 8.4.2, the chroma mode of 8.4.3 with the
//! 4:2:2 mapping of Table 8-3), prediction units (7.3.8.6, mvd_coding 7.3.8.9), the transform
//! tree and units (7.3.8.8, 7.3.8.10: split_transform_flag inference, cbf_cb / cbf_cr of the
//! second 4:2:2 chroma block, cu_qp_delta with IsCuQpDeltaCoded, cu_chroma_qp_offset,
//! cross_comp_pred 7.3.8.12) and residual_coding() (7.3.8.11: transform_skip_flag,
//! explicit_rdpcm, the last position, coded_sub_block_flag, sig_coeff_flag with the context
//! derivation of 9.3.4.2.5, greater1 / greater2 with ctxSet, sign data hiding,
//! coeff_abs_level_remaining with the Rice parameter of 9.3.3.11 including
//! persistent_rice_adaptation, extended_precision_processing and cabac_bypass_alignment); then
//! end_of_slice_segment_flag and, at the end of a tile or (with entropy_coding_sync) of a CTU
//! row, end_of_subset_one_bit and byte_alignment(), whose byte must be the next entry point.
//! The context variables are initialized per slice segment, tile and CTU row (9.3.2.2), taken
//! over from the CTU above-right with entropy_coding_sync (9.3.2.4) and from the end of the
//! previous slice segment for a dependent slice segment, as the reference decoder (HM) does.
//! QpY of every coding unit follows 8.6.1 (qPY_PRED from the quantization group's left and
//! above neighbours in the same CTB, qPY_PREV across quantization groups, slices, tiles and
//! CTU rows).
//!
//! Not walked (the slice segment is reported Unsupported, nothing is guessed): screen content
//! coding (palette mode, the current picture as a reference, adaptive colour transform),
//! separate colour planes, layers above 0, and slice segments whose parameter sets fall outside
//! the ranges of 7.4.3.2.1 / 7.4.3.3.

mod contexts;
mod engine;
mod residual;
mod walk;

#[cfg(test)]
mod cabac_table_tests;
#[cfg(test)]
mod hm_oracle_tests;
#[cfg(test)]
mod tests;

use crate::pps::Pps;
use crate::slice::SliceHeader;
use crate::sps::Sps;

/// Why a slice segment was not walked, or the walk broke off.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScanError {
    /// A coding tool or parameter set the walk does not follow (see the module docs).
    Unsupported(&'static str),
    /// The bits do not follow the syntax (the arithmetic decoder left its valid range, an
    /// end_of_subset_one_bit or alignment bit was 0, a substream does not start at its entry
    /// point, a value is out of its range, the data ran out, the slice ran past the picture).
    Desync(String),
}

/// One slice segment of a picture, in decoding order.
#[derive(Debug, Clone, Copy)]
pub struct Segment<'a> {
    /// The slice segment header (for a dependent slice segment with the fields of the preceding
    /// independent one, 7.4.7.1).
    pub header: &'a SliceHeader,
    /// Its picture parameter set.
    pub pps: &'a Pps,
    /// The RBSP after the NAL unit header.
    pub data: &'a [u8],
    /// The NAL unit payload after the NAL unit header with its emulation prevention bytes, for
    /// the entry points (counted in those bytes, 7.4.7.1); `None` skips the entry point check.
    pub raw: Option<&'a [u8]>,
    /// The byte of `data` where slice_segment_data() starts.
    pub data_offset: usize,
}

/// The prediction of a coding unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CuPred {
    /// cu_skip_flag 1.
    Skip,
    /// MODE_INTER.
    Inter,
    /// MODE_INTRA.
    Intra,
}

/// One prediction unit of an inter coding unit as parsed (7.3.8.6). Motion vectors are not
/// derived (merge candidates, 8.5.3.2.2, and motion vector predictors, 8.5.3.2.6, need the
/// motion of other pictures).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PredictionUnit {
    /// Luma position and size.
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
    /// merge_idx of a merged (or skipped) prediction unit.
    pub merge_idx: Option<u8>,
    /// inter_pred_idc + 1 (1: L0, 2: L1, 3: Bi) of a prediction unit that is not merged.
    pub inter_dir: Option<u8>,
    /// ref_idx_l0 / ref_idx_l1 (0 when not coded) of the lists it uses.
    pub ref_idx: [Option<u8>; 2],
    /// MvdL0 / MvdL1.
    pub mvd: [Option<(i32, i32)>; 2],
    /// mvp_l0_flag / mvp_l1_flag.
    pub mvp: [Option<u8>; 2],
}

/// One coding unit as parsed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WalkedCu {
    /// Luma position of the coding block (x0, y0).
    pub x: u32,
    pub y: u32,
    /// log2CbSize.
    pub log2_size: u8,
    /// cqtDepth (CtDepth).
    pub depth: u8,
    pub pred: CuPred,
    /// PartMode: 0 PART_2Nx2N, 1 PART_2NxN, 2 PART_Nx2N, 3 PART_NxN, 4 PART_2NxnU, 5 PART_2NxnD,
    /// 6 PART_nLx2N, 7 PART_nRx2N (Table 7-10).
    pub part_mode: u8,
    pub pcm: bool,
    pub transquant_bypass: bool,
    /// IntraPredModeY of each prediction block (one, or four for PART_NxN).
    pub intra_luma: Vec<u8>,
    /// IntraPredModeC of each chroma prediction block (none for ChromaArrayType 0, four for
    /// PART_NxN in 4:4:4).
    pub intra_chroma: Vec<u8>,
    pub pus: Vec<PredictionUnit>,
    /// QpY (8.6.1).
    pub qp_y: i32,
    /// The smallest and largest log2TrafoSize of the CU's transform units; `None` without a
    /// transform tree (skip, PCM, rqt_root_cbf 0).
    pub tu_log2: Option<(u8, u8)>,
    /// Index of the slice segment in the input.
    pub segment: usize,
}

/// The walk of one slice segment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SegmentWalk {
    /// slice_segment_address.
    pub first_ctb: u32,
    /// CTUs parsed completely, from `first_ctb` in tile scan.
    pub ctus: u32,
    /// Ok when the segment was parsed to its end_of_slice_segment_flag 1 and its
    /// rbsp_slice_segment_trailing_bits() with every substream at its entry point.
    pub result: Result<(), ScanError>,
}

/// The walk of the slice segments of one picture.
#[derive(Debug, Clone, Default)]
pub struct PictureWalk {
    /// One entry per input segment.
    pub segments: Vec<SegmentWalk>,
    /// Every coding unit parsed, in decoding order (the coding units of a CTU that was not
    /// parsed to its end are left out).
    pub cus: Vec<WalkedCu>,
    /// Per CtbAddrInRs: the CTU was parsed completely.
    pub decoded: Vec<bool>,
    /// The reference decoder trace form of the walk (`scripts/hevc_hm_trace_fixture.py`), when
    /// asked for.
    pub trace: Vec<String>,
}

/// Walk the slice segments of one picture, in decoding order, with `sps`. With `trace`, the
/// walk also writes the syntax elements in the form of the reference decoder trace.
pub fn walk_picture(sps: &Sps, segments: &[Segment<'_>], trace: bool) -> PictureWalk {
    walk::walk_picture(sps, segments, trace)
}

/// The walk of one independent slice segment as the only one of its picture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SliceScan {
    /// slice_segment_address.
    pub first_ctb: u32,
    /// CTUs parsed.
    pub ctus: u32,
    /// end_of_slice_segment_flag 1 after the last of them, followed by
    /// rbsp_slice_segment_trailing_bits().
    pub reached_end: bool,
}

/// Walk the slice segment data of one slice segment on its own (a dependent slice segment has
/// no preceding segment here and is not walked). `data` is the RBSP after the NAL unit header,
/// `data_offset` the byte where slice_segment_data() starts.
pub fn scan_slice(
    sps: &Sps,
    pps: &Pps,
    header: &SliceHeader,
    data: &[u8],
    data_offset: usize,
) -> Result<SliceScan, ScanError> {
    let seg = Segment {
        header,
        pps,
        data,
        raw: None,
        data_offset,
    };
    let walk = walk_picture(sps, &[seg], false);
    let s = walk
        .segments
        .into_iter()
        .next()
        .ok_or(ScanError::Unsupported("no slice segment"))?;
    s.result.map(|()| SliceScan {
        first_ctb: s.first_ctb,
        ctus: s.ctus,
        reached_end: true,
    })
}
