//! The `CodingUnit` record one parsed block produces.

use super::super::palette::PaletteInfo;
use super::{MotionVector, PredictionMode, RefFrame, TxSize};
use crate::symbol::ResidualBlockStats;
use crate::tile::partition::PartitionType;
use serde::{Deserialize, Serialize};

/// Coding Unit information
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CodingUnit {
    /// Block position (top-left corner) in pixels
    pub x: u32,
    pub y: u32,
    /// Block width in pixels
    pub width: u32,
    /// Block height in pixels
    pub height: u32,

    /// Skip flag (true = skip encoding, use prediction only)
    pub skip: bool,
    /// `skip_mode` (spec 5.11.5) -- true when this CU used implicit compound prediction with no
    /// explicit ref_frame/mode/MV/residual signaling at all (forced `skip = true`). Always
    /// `false` for key frames. See `SymbolDecoder::read_skip_mode`'s doc.
    pub skip_mode: bool,

    /// Real `segment_id` (spec 5.11.9/5.11.10), `0` when segmentation is disabled/inactive for
    /// this CU or this crate's known gaps apply -- see `parse_coding_unit`'s segment_id wiring
    /// and `crate::frame_header_full::SegmentationInfo`'s doc for the exact scope (spatial context
    /// real; temporal prediction and `!update_map` both fall back to `0`, a documented
    /// approximation that doesn't affect bitstream position).
    pub segment_id: u8,

    /// Prediction mode
    pub mode: PredictionMode,

    /// Reference frames (for INTER)
    /// AV1 supports compound prediction (2 references)
    pub ref_frames: [RefFrame; 2],

    /// `use_intrabc` (spec 5.11.6) -- true if this intra-frame block uses intra block copy
    /// (screen-content-coding: motion-compensation-style copy from already-decoded pixels in the
    /// *current* frame, rather than spatial intra prediction). Always `false` for inter blocks;
    /// only ever `true` when the frame header's `allow_intrabc` was set.
    pub use_intrabc: bool,

    /// Motion vectors (for INTER)
    /// L0 = forward reference, L1 = backward reference
    pub mv: [MotionVector; 2],

    /// Transform size (for residual coding). For CUs with a real `tx_blocks` var-tx breakdown,
    /// this is just the block's own starting/largest class (`Max_Tx_Size_Rect`) -- see
    /// `tx_blocks`'s doc for the real per-leaf sizes.
    pub tx_size: TxSize,

    /// Real per-leaf transform block breakdown from `read_var_tx_size` (spec 5.11.17/18), when
    /// available -- genuinely rectangular leaves supported (`TxBlock`'s doc), not just square.
    /// `Some` for non-`skip` INTER coding units *and* IntraBC coding units (real spec routes both
    /// through the same recursive `read_var_tx_size()` tree, see `compute_inter_tx_blocks`'s doc)
    /// within its width/height range. `None` elsewhere (regular intra, skip, or oversized CUs):
    /// those still use the older uniform `tx_size`-tiled grid (`width.div_ceil(tx_size.size())`
    /// etc, see `parse_coding_unit`'s residual loop) -- a heuristic, not a real bitstream read,
    /// for exactly those CUs.
    pub tx_blocks: Option<Vec<TxBlock>>,

    /// `CurrentQIndex` (spec 5.11.39) in effect for this block: `base_q_idx`, or the value the
    /// superblock's `delta_qindex` left when delta-Q is present. It does not include the block
    /// segment's `SEG_LVL_ALT_Q`: the block's quantizer index is `get_qindex(0, segment_id)` (spec
    /// 7.12.2, `overlay_extraction::qp_extractor::block_qindex`). `None` until the block is parsed.
    pub qp: Option<i16>,

    /// `DeltaLFs[row][col][0..4]` (spec 5.11.5): the loop-filter deltas in effect for this block,
    /// added to the frame's loop filter level by 7.14.4. All zero unless the frame has
    /// `delta_lf_present`; only `[0]` is used without `delta_lf_multi`.
    #[serde(default)]
    pub delta_lf: [i16; 4],

    /// Aggregate residual coefficient statistics, summed across every transform block tiling
    /// this coding unit. `None` for skipped CUs (no residual read at all -- not the same as a
    /// non-skip CU whose transform blocks all happened to signal `all_zero`, which is `Some` with
    /// zero counts). See `SymbolDecoder::read_residual_block`'s doc for what this does and
    /// doesn't capture.
    pub residual: Option<ResidualBlockStats>,

    /// Real `palette_mode_info()` result (spec 5.11.46) -- `y_size`/`uv_size` both `0` (the
    /// default/common case) when this CU doesn't use palette mode for that plane. See
    /// `read_palette_mode_info`'s doc; per-pixel color-index maps (`read_palette_tokens`) are read
    /// for real bitstream sync but not retained here (matches `residual`'s aggregate-not-raw
    /// precedent -- no per-pixel/per-coefficient data is exposed on `CodingUnit` elsewhere either).
    pub palette: PaletteInfo,

    /// Entropy-coded bits this CU's syntax consumed, fractional (`ArithmeticDecoder::bit_position`
    /// difference over `parse_coding_unit`). Covers everything read inside that function (skip,
    /// modes, MVs, tx sizes, residual, ...). The partition symbols that split a superblock into
    /// CUs are read outside it; their share is in `partition_bits`.
    pub bits: f64,

    /// Symbols the arithmetic decoder read for this CU (`ArithmeticDecoder::count` difference).
    /// A multi-symbol read counts once, so this is not libaom's binarized bool count.
    pub symbols: u32,

    /// This CU's share of the partition symbols above it, in bits. Every partition node's cost
    /// is spread over the area it covers inside the frame, so the shares of all leaves under a
    /// node add up to that node's cost. `bits + partition_bits` is what the CU costs in total.
    pub partition_bits: f64,

    /// Same share, counted in symbols (fractional because a node's symbols are split by area).
    pub partition_symbols: f64,

    /// The partition decision that produced this block (dav1d's `decode_b` `bp`): `None` when
    /// the block is a `decode_partition` square (spec 5.11.4) of its own, the terminal partition
    /// (`Horz`..`Vert4`) whose sub-block it is, or `Split` for a 4x4 quadrant of an 8x8 split
    /// (see `tile::partition::parse::LeafOrigin`).
    pub partition: PartitionType,

    /// Depth of that decision: the `Split`s between the superblock and it (0 = the superblock's
    /// own partition; dav1d's `bl` minus the superblock's level).
    pub partition_depth: u8,

    /// `cdef_idx` (spec 5.11.56) of the 64x64 CDEF unit holding this block's top-left corner, as
    /// it stands once the whole superblock is decoded: the frame header strength set the unit is
    /// filtered with, or `-1` when no non-skip block of the unit coded one (spec 7.15: not
    /// filtered) or the frame codes no `cdef_params`. A block spanning several units (128-wide
    /// or 128-high) coded or skipped all of them alike, so they share this value.
    #[serde(default = "no_cdef_idx")]
    pub cdef_idx: i8,
}

fn no_cdef_idx() -> i8 {
    -1
}

/// `{:?}` of coding units (one, or any collection of them) without each one's `bits`/`symbols`/`partition_*` cost fields.
///
/// Those four are an analysis measure derived from the decoder position, not parsed syntax. The
/// golden digests hash the `Debug` text of what the parse produced, so they leave them out:
/// adding them left every recorded digest intact. The trailing `partition`/`partition_depth`
/// (#762) fall in the same cut and are left out too; the partition tests pin them directly.
/// Test support, not API.
#[doc(hidden)]
pub fn debug_without_cost_fields(coding_units: &impl std::fmt::Debug) -> String {
    let mut text = format!("{coding_units:?}");
    while let Some(start) = text.find(", bits: ") {
        let end = start
            + text[start..]
                .find(" }")
                .expect("the cost fields end the CodingUnit");
        text.replace_range(start..end, "");
    }
    // `delta_lf` (#591) is left out for the same reason; the clip that signals it asserts the
    // values directly.
    while let Some(start) = text.find(", delta_lf: [") {
        let end = start + text[start..].find(']').expect("`delta_lf` is an array") + 1;
        text.replace_range(start..end, "");
    }
    text
}

/// One leaf transform block from a real `read_var_tx_size` walk (spec 5.11.17/18), in absolute
/// 4x4 ("MI") units for position, real pixel dimensions for size -- see `CodingUnit::tx_blocks`'s
/// doc. `width_px`/`height_px` (rather than a single square `TxSize`, this crate's original
/// square-only leaf representation) support genuinely rectangular leaves from non-square starting
/// blocks (see `read_var_tx_size`'s doc) -- for a square leaf these are simply equal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TxBlock {
    pub x4: u32,
    pub y4: u32,
    pub width_px: u32,
    pub height_px: u32,
}

impl CodingUnit {
    /// Create new coding unit (default INTRA)
    pub fn new(x: u32, y: u32, width: u32, height: u32) -> Self {
        let tx_size = TxSize::from_dimensions(width, height);
        Self {
            x,
            y,
            width,
            height,
            skip: false,
            skip_mode: false,
            segment_id: 0,
            mode: PredictionMode::DcPred,
            ref_frames: [RefFrame::Intra, RefFrame::Intra],
            use_intrabc: false,
            mv: [MotionVector::zero(), MotionVector::zero()],
            tx_size,
            tx_blocks: None,
            qp: None,
            delta_lf: [0; 4],
            residual: None,
            palette: PaletteInfo::default(),
            bits: 0.0,
            symbols: 0,
            partition_bits: 0.0,
            partition_symbols: 0.0,
            partition: PartitionType::None,
            partition_depth: 0,
            cdef_idx: -1,
        }
    }

    /// Check if this is an INTRA block
    pub fn is_intra(&self) -> bool {
        self.ref_frames[0] == RefFrame::Intra
    }

    /// Check if this is an INTER block
    pub fn is_inter(&self) -> bool {
        !self.is_intra()
    }

    /// `CurrentQIndex` for this block (see `qp`), or `base_qp` if it was not parsed. Not the
    /// block's quantizer index when its segment has `SEG_LVL_ALT_Q`.
    pub fn effective_qp(&self, base_qp: i16) -> i16 {
        self.qp.unwrap_or(base_qp)
    }
}
