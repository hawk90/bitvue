//! How the headers of a frame fill a `ParsedFrame`: the empty scaffold every parse starts from, then
//! the sequence header, the approximate basic header and the full header in turn.

use super::{FrameDimensions, FrameTypeInfo, ParsedFrame};
use crate::frame_header::TxfmMode;
use std::sync::Arc;

impl ParsedFrame {
    /// A frame with nothing parsed yet: what the parse returns for empty data (the default
    /// 1920x1080 scaffold the extractors fall back to), and where every other parse starts from.
    pub(super) fn scaffold(obu_data: Arc<[u8]>) -> Self {
        Self {
            obu_data,
            obus: Vec::new(),
            dimensions: FrameDimensions::default(),
            frame_type: FrameTypeInfo::default(),
            tile_data: Arc::from([]),
            delta_q_enabled: false,
            reference_select: false,
            allow_intrabc: false,
            allow_screen_content_tools: false,
            delta_lf_present: false,
            delta_lf_multi: false,
            delta_q_res: 0,
            delta_lf_res: 0,
            reduced_tx_set: false,
            coded_lossless: false,
            segment_lossless: [false; 8],
            segment_qidx_is_zero: [false; 8],
            txfm_mode: TxfmMode::default(),
            use_ref_frame_mvs: false,
            primary_ref_frame: 7,
            disable_frame_end_update_cdf: true,
            order_hint: 0,
            ref_frame_idx: None,
            refresh_frame_flags: 0,
            segmentation: crate::frame_header_full::SegmentationInfo::default(),
            mono_chrome: true,
            subsampling_x: false,
            subsampling_y: false,
            enable_filter_intra: false,
            cdef_bits: 0,
            cdef_enabled: false,
            show_existing_slot: None,
            key_frame: false,
            tiles: None,
            tile_groups: Vec::new(),
            decoded: None,
            ref_frame_sign_bias: [false; 7],
            ref_order_distance: [0; 7],
            loop_restoration: Default::default(),
            superres: false,
            superres_denom: crate::tile::restoration::SUPERRES_NUM,
            upscaled_width: 0,
            skip_mode_present: false,
            skip_mode_refs: [0, 0],
            subpel_filter_switchable: false,
            switchable_motion_mode: false,
            allow_warped_motion: false,
            force_integer_mv: false,
            allow_high_precision_mv: false,
            gm_type: [0u8; 8],
            gm_params: [crate::frame_header_full::GM_IDENTITY_PARAMS; 8],
            ref_scaled: [false; 8],
            enable_interintra_compound: false,
            enable_dual_filter: false,
            enable_masked_compound: false,
            enable_jnt_comp: false,
            enable_warped_motion: false,
        }
    }

    /// Takes the dimensions, chroma format and tool switches from the sequence header.
    pub(super) fn apply_sequence_header(&mut self, seq_hdr: &crate::SequenceHeader) {
        self.dimensions = FrameDimensions {
            width: seq_hdr.max_frame_width,
            height: seq_hdr.max_frame_height,
            sb_size: if seq_hdr.use_128x128_superblock {
                128
            } else {
                64
            },
            sb_cols: 0,
            sb_rows: 0,
        };
        self.mono_chrome = seq_hdr.color_config.mono_chrome;
        self.subsampling_x = seq_hdr.color_config.subsampling_x;
        self.subsampling_y = seq_hdr.color_config.subsampling_y;
        self.enable_filter_intra = seq_hdr.enable_filter_intra;
        self.enable_interintra_compound = seq_hdr.enable_interintra_compound;
        self.enable_dual_filter = seq_hdr.enable_dual_filter;
        self.enable_masked_compound = seq_hdr.enable_masked_compound;
        self.enable_jnt_comp = seq_hdr.enable_jnt_comp;
        self.enable_warped_motion = seq_hdr.enable_warped_motion;
    }

    /// Takes the three values the approximate
    /// [`parse_frame_header_basic`](crate::parse_frame_header_basic) supplies (intra flag, base QP,
    /// delta-q flag). They stand until [`ParsedFrame::apply_full_header`] replaces them,
    /// and are the only ones there are while no sequence header has been seen.
    pub(super) fn apply_basic_header(&mut self, frame_hdr: &crate::frame_header::FrameHeader) {
        // `FrameTypeInfo::is_intra_only`'s doc says "key/intra-only" -- i.e. spec
        // 5.9.2's `FrameIsIntra` (`frame_type == KEY_FRAME || frame_type ==
        // INTRA_ONLY_FRAME`), which is `FrameType::is_intra()`, NOT
        // `FrameType::is_intra_only()` (`bitvue-engine`'s codec-agnostic type --
        // that method only matches AV1's literal, rare INTRA_ONLY_FRAME type,
        // excluding ordinary KEY_FRAME). Using the narrower method meant every
        // real KEY_FRAME in every fixture this session ever parsed was silently
        // routed through `parse_coding_unit`'s INTER branch instead of its INTRA
        // one -- found while verifying the new key-frame `intra_mode`/`kfym`
        // context work (`SymbolDecoder::read_intra_mode`) had zero real frames to
        // exercise it on.
        self.frame_type.is_intra_only = frame_hdr.frame_type.is_intra();
        // `base_q_idx` and `delta_q_present` come after the fields the basic parser guesses at,
        // so they are wrong on nearly every frame (#444): only the full header sets them.
    }

    /// Takes every value of a fully parsed frame header; `prev_ref_order_hint` is the reference
    /// slots' order hints from before this frame's own header.
    pub(super) fn apply_full_header(
        &mut self,
        full_hdr: &crate::frame_header::FrameHeader,
        seq: &crate::SequenceHeader,
        prev_ref_order_hint: &[u32; 8],
    ) {
        self.delta_q_enabled = full_hdr.delta_q_present;
        // The coded frame size (spec 5.9.5: `FrameWidth`, already divided by the superres ratio),
        // not the sequence's maximum: the tile decode walks this grid.
        if full_hdr.width > 0 && full_hdr.height > 0 {
            self.dimensions.width = full_hdr.width;
            self.dimensions.height = full_hdr.height;
        }
        if full_hdr.base_q_idx.is_some() {
            self.frame_type.base_qp = full_hdr.base_q_idx;
        }
        self.reference_select = full_hdr.reference_select;
        self.allow_intrabc = full_hdr.allow_intrabc;
        self.allow_screen_content_tools = full_hdr.allow_screen_content_tools;
        self.delta_lf_present = full_hdr.delta_lf_present;
        self.delta_lf_multi = full_hdr.delta_lf_multi;
        self.delta_q_res = full_hdr.delta_q_res;
        self.delta_lf_res = full_hdr.delta_lf_res;
        self.reduced_tx_set = full_hdr.reduced_tx_set;
        self.apply_lossless(full_hdr);
        self.txfm_mode = full_hdr.txfm_mode;
        self.use_ref_frame_mvs = full_hdr.use_ref_frame_mvs;
        self.primary_ref_frame = full_hdr.primary_ref_frame;
        self.disable_frame_end_update_cdf = full_hdr.disable_frame_end_update_cdf;
        self.order_hint = full_hdr.order_hint;
        self.ref_frame_idx = full_hdr.ref_frame_idx;
        self.refresh_frame_flags = full_hdr.refresh_frame_flags.unwrap_or(0);
        self.segmentation = full_hdr.segmentation;
        self.cdef_bits = full_hdr.cdef_damping.bits;
        self.cdef_enabled = full_hdr.cdef_damping.enabled;
        self.show_existing_slot = full_hdr.frame_to_show_map_idx;
        self.tiles = full_hdr.tiles.clone();
        self.key_frame = !full_hdr.show_existing_frame
            && full_hdr.frame_type.is_intra()
            && !full_hdr.frame_type.is_intra_only();
        self.ref_frame_sign_bias = crate::frame_header_full::ref_frame_sign_bias(
            prev_ref_order_hint,
            full_hdr.ref_frame_idx.as_ref(),
            full_hdr.order_hint,
            seq,
        );
        self.ref_order_distance = crate::frame_header_full::ref_order_distance(
            prev_ref_order_hint,
            full_hdr.ref_frame_idx.as_ref(),
            full_hdr.order_hint,
            seq,
        );
        self.loop_restoration = full_hdr.loop_restoration.clone();
        self.superres = full_hdr.super_resolution.enabled;
        self.superres_denom = if self.superres {
            full_hdr.super_resolution.scale_denominator as u32
        } else {
            crate::tile::restoration::SUPERRES_NUM
        };
        self.upscaled_width = full_hdr.upscaled_width;
        self.skip_mode_present = full_hdr.skip_mode_present;
        self.skip_mode_refs = full_hdr.skip_mode_refs;
        self.subpel_filter_switchable = full_hdr.subpel_filter_switchable;
        self.switchable_motion_mode = full_hdr.switchable_motion_mode;
        self.allow_warped_motion = full_hdr.allow_warped_motion;
        self.force_integer_mv = full_hdr.force_integer_mv;
        self.allow_high_precision_mv = full_hdr.allow_high_precision_mv;
        self.gm_type = full_hdr.gm_type;
        self.gm_params = full_hdr.gm_params;
        self.ref_scaled = full_hdr.ref_scaled;
    }

    /// Spec 5.9.2 `LosslessArray`/`CodedLossless`: each segment's qindex (its `SEG_LVL_ALT_Q`
    /// applied, #988) is 0 and all five delta-Q terms are zero (an absent term is 0; checking only
    /// the Y/U DC terms called a frame with a non-zero DeltaQUAc lossless, #245). Without a
    /// `base_q_idx` nothing is lossless.
    fn apply_lossless(&mut self, full_hdr: &crate::frame_header::FrameHeader) {
        if let Some(base_q_idx) = full_hdr.base_q_idx {
            let deltas_zero = [
                full_hdr.y_dc_delta_q,
                full_hdr.uv_dc_delta_q,
                full_hdr.uv_ac_delta_q,
                full_hdr.v_dc_delta_q,
                full_hdr.v_ac_delta_q,
            ]
            .iter()
            .all(|delta| delta.unwrap_or(0) == 0);
            let segments = crate::frame_header_full::SegmentLossless::derive(
                base_q_idx,
                deltas_zero,
                &full_hdr.segmentation,
            );
            self.coded_lossless = segments.coded_lossless();
            self.segment_lossless = segments.lossless;
            self.segment_qidx_is_zero = segments.qindex.map(|q| q == 0);
        } else {
            self.coded_lossless = false;
            self.segment_lossless = [false; 8];
            self.segment_qidx_is_zero = [false; 8];
        }
    }
}
