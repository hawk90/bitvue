//! `ParsedFrame::parse` and `parse_with_ref_state`: from raw OBU data to a `ParsedFrame`.

use super::{ObuRef, ParsedFrame};
use crate::frame_header_full::{parse_frame_header_full_for_layer, RefFrameState};
use crate::{parse_all_obus, parse_frame_header_basic, ObuType};
use bitvue_engine::BitvueError;
use std::sync::Arc;

/// Header sizes in bytes found by [`ParsedFrame::absorb_frame_header`].
struct HeaderSizes {
    /// From `parse_frame_header_basic` (an approximation for inter frames)
    basic: Option<usize>,
    /// From `parse_frame_header_full`: where the tile bytes really start
    full: Option<usize>,
}

impl ParsedFrame {
    /// Parse OBU data and cache all relevant information
    ///
    /// This is the main entry point for overlay extraction.
    /// Call this once, then use the cached data for all extractions.
    ///
    /// # Performance
    ///
    /// - O(n) where n is the OBU data size
    /// - Parses each OBU exactly once
    /// - Stores references to avoid copying payload data
    ///
    /// # Example
    ///
    /// ```ignore
    /// let parsed = ParsedFrame::parse(&obu_data)?;
    /// let qp_grid = extract_qp_grid_from_parsed(&parsed, frame_idx, base_qp)?;
    /// let mv_grid = extract_mv_grid_from_parsed(&parsed, frame_idx)?;
    /// ```
    ///
    /// **Correctness note (axis-7 fix, 2026-08-20):** this parses `obu_data` against a *fresh*
    /// `RefFrameState` (`RefFrameState::new()`), which is only correct for `obu_data`'s frame if
    /// it's frame 0 (or otherwise doesn't need real cross-frame ref-order-hint state to interpret
    /// its own header -- e.g. `skip_mode_params()`'s presence bit, spec 5.9.22). For any other
    /// frame, a real fixture's `header_size_bytes` can come out wrong under a fresh state, which
    /// silently shifts `tile_data`'s start into what's still frame-header bits -- the entropy
    /// decoder then desyncs from its very first read, and every superblock in the frame fails to
    /// parse (caught per-superblock, so the *symptom* is a silently near-empty coding-unit list,
    /// not a propagated error). Confirmed via a real fixture: frames needing `skip_mode_params`'s
    /// real state return 0 coding units this way despite non-trivial `tile_data` length. Callers
    /// that need correct `tile_data`/coding-units for anything other than frame 0 (i.e. every
    /// `bitvue-sidecar` command backing a per-frame grid) MUST use
    /// [`ParsedFrame::parse_with_ref_state`] with a `RefFrameState` threaded from frame 0, not
    /// this method.
    pub fn parse(obu_data: &[u8]) -> Result<Self, BitvueError> {
        Self::parse_with_ref_state(obu_data, &mut RefFrameState::new())
    }

    /// Same as [`ParsedFrame::parse`], but threads a caller-supplied `RefFrameState` into the
    /// frame-header parse used to locate `tile_data`'s real start (`header_size_bytes`), instead
    /// of assuming a fresh/default state. `ref_state` should reflect every frame from 0 up to
    /// (but not including) `obu_data`'s own frame -- see [`RefFrameState`]'s doc and this
    /// method's callers (`bitvue-sidecar`'s `frame_analysis`/`deblocking`/`residual_analysis`/
    /// `codec_extended_info`/`coding_flow` modules) for the standard sequential-scan pattern that
    /// builds it. Mutates `ref_state` in place with this frame's own contribution as a side
    /// effect (matching [`crate::frame_header_full::parse_frame_header_full`]'s own contract),
    /// so callers that need the pre-this-frame state again afterward should clone it first.
    pub fn parse_with_ref_state(
        obu_data: &[u8],
        ref_state: &mut RefFrameState,
    ) -> Result<Self, BitvueError> {
        let obu_data: Arc<[u8]> = Arc::from(obu_data);

        // Handle empty data: return a default ParsedFrame immediately.
        // Callers that extract grids from empty data receive the default 1920x1080
        // scaffold, which is the documented behaviour for this module.
        if obu_data.is_empty() {
            return Ok(Self::scaffold(obu_data));
        }

        let obus_vec = collect_obus_resilient(&obu_data);

        // Build lightweight OBU references
        let mut frame = Self::scaffold(Arc::clone(&obu_data));
        frame.obus.reserve(obus_vec.len());
        // The tile bytes of the frame parsed last; moved into `frame` once the loop is done.
        let mut tile_data = Vec::new();
        // Retained across the loop so the frame-header OBU (which comes after the sequence
        // header in every real stream) can use it -- see reference_select/allow_intrabc's doc.
        let mut seq_header: Option<crate::SequenceHeader> = None;

        for obu in &obus_vec {
            // The payload ends where the OBU ends; header_size alone left out the obu_size field,
            // so the ranges drifted off the payloads by its length, accumulating (#232).
            let payload_end = (obu.offset as usize)
                .saturating_add(obu.total_size as usize)
                .min(obu_data.len());
            let payload_start = payload_end.saturating_sub(obu.payload.len());

            frame.obus.push(ObuRef {
                obu_type: obu.header.obu_type,
                payload_start,
                payload_end,
            });

            // Extract information based on OBU type
            match obu.header.obu_type {
                ObuType::SequenceHeader => {
                    if let Ok(seq_hdr) = crate::parse_sequence_header(&obu.payload) {
                        frame.apply_sequence_header(&seq_hdr);
                        seq_header = Some(seq_hdr);
                    }
                }
                ObuType::Frame => frame.absorb_frame_obu(
                    &obu.payload,
                    (obu.header.temporal_id, obu.header.spatial_id),
                    seq_header.as_ref(),
                    ref_state,
                    &mut tile_data,
                ),
                ObuType::FrameHeader => frame.absorb_frame_header_obu(
                    &obu.payload,
                    (obu.header.temporal_id, obu.header.spatial_id),
                    seq_header.as_ref(),
                    ref_state,
                    &mut tile_data,
                ),
                ObuType::TileGroup => frame.absorb_tile_group_obu(&obu.payload, &mut tile_data),
                _ => {}
            }
        }

        frame.finish_superblock_grid();

        frame.tile_data = Arc::from(tile_data);
        Ok(frame)
    }

    /// An `OBU_FRAME`: the header and the first tile group in one payload.
    fn absorb_frame_obu(
        &mut self,
        payload: &[u8],
        layer: (u8, u8),
        seq: Option<&crate::SequenceHeader>,
        ref_state: &mut RefFrameState,
        tile_data: &mut Vec<u8>,
    ) {
        // OBU_FRAME packs frame_header() + byte_alignment() + tile_group() into one
        // payload (spec 5.10) -- unlike a standalone FrameHeader OBU, the tile bytes
        // live right here, after header_size_bytes. Most real encoders (including
        // this crate's own IVF test fixture) emit this combined form rather than
        // separate FrameHeader+TileGroup OBUs, so without this split, tile_data stays
        // empty and every real-CU-parsing consumer (QP/MV/partition/prediction-mode/
        // transform grids, deblocking boundary strength) silently falls back to
        // scaffold data -- found via `get_deblocking_analysis` returning a decode
        // error on real fixture frames that should have real tile data.
        //
        // `header_size_bytes` for the tile_data cut MUST come from `full_hdr`
        // (`parse_frame_header_full`), not `parse_frame_header_basic` -- confirmed via
        // a real dav1d oracle build (`DEBUG_BLOCK_INFO`) that `basic`'s value is
        // exactly what its own doc admits: an approximation for non-KEY frames that
        // skips `frame_size()`/`tile_info()`/`segmentation_params()`/
        // `loop_filter_params()`/`cdef_params()`/`lr_params()`/
        // `global_motion_params()`/etc. entirely. On the real fixture's frame 13 this
        // undershoots by 11 bytes (`basic`=8, `full`=19, oracle's independently-derived
        // true offset=19) -- every inter frame's `tile_data` has silently started 11+
        // bytes into what's still frame-header bits, handing the symbol decoder
        // garbage from its very first read. This was the actual root cause behind the
        // "compounding entropy desync" investigated over many sessions as a
        // coeff_base/coeff_br context-precision suspicion -- that suspicion was never
        // reached because the decoder was never even starting from real tile bytes for
        // inter frames. `basic` is kept only for `is_intra_only` and the
        // tile cut when `seq_header` isn't available yet (a Frame OBU can't
        // spec-legally precede a Sequence Header, so this fallback path is defensive,
        // not a real-stream case).
        let sizes = self.absorb_frame_header(payload, layer, seq, ref_state, tile_data);
        match (seq, sizes) {
            // No sequence header yet (defensive): cut at the basic header's size.
            (
                None,
                HeaderSizes {
                    basic: Some(size), ..
                },
            ) if size < payload.len() => {
                tile_data.extend_from_slice(&payload[size..]);
            }
            (
                Some(_),
                HeaderSizes {
                    full: Some(size), ..
                },
            ) if size < payload.len() => {
                let start = tile_data.len();
                tile_data.extend_from_slice(&payload[size..]);
                self.tile_groups.push(start..tile_data.len());
            }
            _ => {}
        }
    }

    /// A standalone `OBU_FRAME_HEADER`; its tile groups follow as `OBU_TILE_GROUP`s.
    fn absorb_frame_header_obu(
        &mut self,
        payload: &[u8],
        layer: (u8, u8),
        seq: Option<&crate::SequenceHeader>,
        ref_state: &mut RefFrameState,
        tile_data: &mut Vec<u8>,
    ) {
        self.absorb_frame_header(payload, layer, seq, ref_state, tile_data);
    }

    /// The part `OBU_FRAME` and `OBU_FRAME_HEADER` share: this header starts a new frame, so the
    /// tile bytes and tile groups gathered for an earlier frame of the packet are dropped, then
    /// the basic and (given a sequence header) the full header are applied. Returns the header
    /// sizes in bytes, from which an `OBU_FRAME` cuts its tile bytes.
    fn absorb_frame_header(
        &mut self,
        payload: &[u8],
        layer: (u8, u8),
        seq: Option<&crate::SequenceHeader>,
        ref_state: &mut RefFrameState,
        tile_data: &mut Vec<u8>,
    ) -> HeaderSizes {
        tile_data.clear();
        self.tile_groups.clear();
        let mut sizes = HeaderSizes {
            basic: None,
            full: None,
        };
        if let Ok(frame_hdr) = parse_frame_header_basic(payload) {
            self.apply_basic_header(&frame_hdr);
            sizes.basic = Some(frame_hdr.header_size_bytes);
        }
        if let Some(seq) = seq {
            // The slots' order hints as they are right before THIS frame's header: an earlier
            // frame of the same packet may have refreshed them (taken once per packet, the sign
            // bias and order distances of every later frame came from stale hints, #233).
            let prev_ref_order_hint = *ref_state.ref_order_hint();
            if let Ok(full_hdr) =
                parse_frame_header_full_for_layer(payload, seq, ref_state, layer.0, layer.1)
            {
                self.apply_full_header(&full_hdr, seq, &prev_ref_order_hint);
                sizes.full = Some(full_hdr.header_size_bytes);
            }
        }
        sizes
    }

    /// An `OBU_TILE_GROUP`: its payload is appended to `tile_data`, with a range of its own.
    fn absorb_tile_group_obu(&mut self, payload: &[u8], tile_data: &mut Vec<u8>) {
        let start = tile_data.len();
        tile_data.extend_from_slice(payload);
        self.tile_groups.push(start..tile_data.len());
    }

    /// The frame's size in superblocks, once the sequence header has given its size.
    pub(super) fn finish_superblock_grid(&mut self) {
        if self.dimensions.width > 0 && self.dimensions.sb_size > 0 {
            self.dimensions.sb_cols = self.dimensions.width.div_ceil(self.dimensions.sb_size);
            self.dimensions.sb_rows = self.dimensions.height.div_ceil(self.dimensions.sb_size);
        }
    }
}

/// Every OBU of `obu_data` that parses; a failing one is logged, not propagated.
pub(super) fn collect_obus_resilient(obu_data: &[u8]) -> Vec<crate::Obu> {
    // Use resilient parsing: collect whatever OBUs parse successfully and
    // log (but do not propagate) any individual OBU parse errors.
    // This allows overlay extraction to work on truncated or minimal test
    // data without failing the whole operation.
    match parse_all_obus(obu_data) {
        Ok(obus) => obus,
        Err(e) => {
            tracing::warn!(
                "parse_all_obus failed ({}), falling back to resilient OBU iteration",
                e
            );
            // Collect successfully-parsed OBUs, silently dropping errors
            use crate::ObuIterator;
            ObuIterator::new(obu_data)
                .filter_map(|result| result.ok())
                .collect::<Vec<_>>()
        }
    }
}
