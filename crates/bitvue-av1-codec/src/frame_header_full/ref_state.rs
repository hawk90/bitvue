//! The cross-frame state `parse_frame_header_full` threads from frame to frame (see the module
//! doc of `frame_header_full`): what each of the eight reference slots was last refreshed with.

use super::*;

/// Per-reference-slot state, threaded through sequential [`parse_frame_header_full`] calls
/// (frame 0 first) -- see the module doc for why this (and only this) cross-frame state is needed.
#[derive(Debug, Clone)]
pub struct RefFrameState {
    /// The frame type each slot was last refreshed with (spec `RefFrameType`); `None` for a slot
    /// no parsed frame has refreshed yet.
    pub(super) frame_type: [Option<FrameType>; NUM_REF_FRAMES],
    pub(super) ref_order_hint: [u32; NUM_REF_FRAMES],
    /// `gm_params` each slot was last refreshed with (spec `SavedGmParams`).
    pub(super) gm_params: [GmParams; NUM_REF_FRAMES],
    /// `(RefUpscaledWidth, RefFrameHeight)` each slot was last refreshed with; `(0, 0)` for a
    /// slot no parsed frame has refreshed yet.
    pub(super) size: [(u32, u32); NUM_REF_FRAMES],
    /// Segmentation feature data each slot was last refreshed with (spec
    /// `save_segmentation_params`).
    pub(super) segmentation: [SegmentationFeatures; NUM_REF_FRAMES],
    /// Film grain parameters each slot was last refreshed with (spec `save_grain_params`).
    pub(super) film_grain: [FilmGrainInfo; NUM_REF_FRAMES],
}

impl Default for RefFrameState {
    fn default() -> Self {
        Self {
            frame_type: [None; NUM_REF_FRAMES],
            ref_order_hint: [0; NUM_REF_FRAMES],
            gm_params: [[GM_IDENTITY_PARAMS; 8]; NUM_REF_FRAMES],
            size: [(0, 0); NUM_REF_FRAMES],
            segmentation: Default::default(),
            film_grain: Default::default(),
        }
    }
}

impl RefFrameState {
    pub fn new() -> Self {
        Self::default()
    }

    /// Read-only access to the per-slot order hints -- used by
    /// [`crate::tile::motion_field`]'s sequential test harness to snapshot this state *before*
    /// applying [`RefFrameState::apply_refresh`] for the frame just parsed (see
    /// `MotionFieldState::update`'s doc for why the snapshot must be taken beforehand).
    pub fn ref_order_hint(&self) -> &[u32; NUM_REF_FRAMES] {
        &self.ref_order_hint
    }

    /// The frame type each slot holds (spec `RefFrameType`): what a `show_existing_frame` of the
    /// slot shows. `None` for a slot no parsed frame has refreshed yet.
    pub fn ref_frame_type(&self) -> &[Option<FrameType>; NUM_REF_FRAMES] {
        &self.frame_type
    }

    /// Copies slot `from` into every other slot: the state a `show_existing_frame` of a key frame
    /// leaves behind (spec 7.21, `refresh_frame_flags = allFrames`). [`parse_frame_header_full`]
    /// does this itself when it parses such a header.
    pub fn copy_slot_to_all(&mut self, from: usize) {
        let from = from % NUM_REF_FRAMES;
        let (hint, segmentation) = (self.ref_order_hint[from], self.segmentation[from]);
        self.frame_type = [self.frame_type[from]; NUM_REF_FRAMES];
        self.gm_params = [self.gm_params[from]; NUM_REF_FRAMES];
        self.size = [self.size[from]; NUM_REF_FRAMES];
        self.ref_order_hint = [hint; NUM_REF_FRAMES];
        self.segmentation = [segmentation; NUM_REF_FRAMES];
        self.film_grain = std::array::from_fn(|_| self.film_grain[from].clone());
    }

    /// Apply one frame's `refresh_frame_flags`/`order_hint` update directly, without re-running
    /// `parse_frame_header_full` -- mirrors this module's own internal per-frame update
    /// (`ref_state.ref_order_hint[i] = order_hint` for each refreshed slot, see `refresh_ref_slots`
    /// in `parse_frame_header_full`). [`ParsedFrame`](crate::overlay_extraction::ParsedFrame)'s
    /// `order_hint`/`refresh_frame_flags` fields are sourced from the same
    /// bit-position-independent header fields this update reads, so a caller with access to a
    /// `ParsedFrame` never needs a second header parse just to keep this state current.
    pub fn apply_refresh(&mut self, refresh_frame_flags: u8, order_hint: u32) {
        for (i, hint) in self.ref_order_hint.iter_mut().enumerate() {
            if (refresh_frame_flags >> i) & 1 == 1 {
                *hint = order_hint;
            }
        }
    }

    /// The slot `load_previous()` reads (spec 7.20): `ref_frame_idx[primary_ref_frame]`, or `None`
    /// for `PRIMARY_REF_NONE` (`setup_past_independence`).
    pub(super) fn primary_slot(
        primary_ref_frame: u32,
        ref_frame_idx: &[u32; REFS_PER_FRAME],
    ) -> Option<usize> {
        (primary_ref_frame != PRIMARY_REF_NONE)
            .then(|| ref_frame_idx[primary_ref_frame as usize] as usize % NUM_REF_FRAMES)
    }
}

/// `relative_dist(RefOrderHint[ref], OrderHint)` for `LAST..=ALTREF` (spec 5.9.2's `OrderHints`
/// against the current frame): positive for a reference displayed after the frame.
/// `prev_ref_order_hint` is [`RefFrameState`]'s order hints from before this frame's own header;
/// intra frames have no references, so all zero.
pub fn ref_order_distance(
    prev_ref_order_hint: &[u32; NUM_REF_FRAMES],
    ref_frame_idx: Option<&[u8; REFS_PER_FRAME]>,
    order_hint: u32,
    seq: &SequenceHeader,
) -> [i32; REFS_PER_FRAME] {
    let Some(ref_frame_idx) = ref_frame_idx else {
        return [0; REFS_PER_FRAME];
    };
    let bits = order_hint_bits(seq);
    std::array::from_fn(|i| {
        let hint = prev_ref_order_hint[ref_frame_idx[i] as usize % NUM_REF_FRAMES];
        relative_dist(hint, order_hint, seq.enable_order_hint, bits) as i32
    })
}

/// `RefFrameSignBias[LAST..=ALTREF]` (spec 5.9.2): true when a reference is displayed after the
/// current frame -- see [`ref_order_distance`].
pub fn ref_frame_sign_bias(
    prev_ref_order_hint: &[u32; NUM_REF_FRAMES],
    ref_frame_idx: Option<&[u8; REFS_PER_FRAME]>,
    order_hint: u32,
    seq: &SequenceHeader,
) -> [bool; REFS_PER_FRAME] {
    ref_order_distance(prev_ref_order_hint, ref_frame_idx, order_hint, seq).map(|d| d > 0)
}
