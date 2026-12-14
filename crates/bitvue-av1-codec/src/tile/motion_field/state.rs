//! Per-slot motion field state and the choice of up to three temporal sources (spec 7.9/7.10).

use super::saved::MotionFieldGrid;

/// One selected temporal source, `dav1d_refmvs_init_frame`'s per-source computed state
/// (`refmvs.c:882-898`).
#[derive(Debug, Clone, Copy)]
pub struct MfmvSource {
    /// Physical DPB slot (0..=7) this source's saved grid comes from.
    pub slot: usize,
    /// That source's order-hint delta to the CURRENT frame (`mfmv_ref2cur`).
    pub ref2cur: i32,
    /// That source's OWN 7 references' order-hint deltas back to the source itself
    /// (`mfmv_ref2ref[n][0..7]`), indexed by the *stored block's* ref (0..=6). `0` = invalid/skip
    /// this cell (dav1d: `if (!ref2ref) continue;`, `refmvs.c:727`).
    pub ref2ref: [i32; 7],
    /// Whether this source is one of the four references before the current frame in the
    /// reference list (LAST..GOLD, dav1d `ref - 4 < 0`): the projected position moves the
    /// opposite way for those.
    pub forward: bool,
}

/// Per-physical-DPB-slot state a sequential test harness threads across frames: this crate's
/// existing [`crate::frame_header_full::RefFrameState`] (order hints) plus the two additional
/// pieces spec 7.9/7.10 need that nothing in this crate tracked before this module: each slot's
/// *own* 7 reference order hints (snapshotted when that slot was last refreshed) and each slot's
/// saved [`MotionFieldGrid`].
#[derive(Debug, Clone, Default)]
pub struct MotionFieldState {
    pub ref_state: crate::frame_header_full::RefFrameState,
    /// slot -> that slot's own 7 refs' order hints, as they were when the frame that refreshed
    /// this slot was itself parsed.
    pub(super) ref_ref_order_hint: [[u32; 7]; 8],
    pub(super) grids: [Option<std::sync::Arc<MotionFieldGrid>>; 8],
    /// slot -> the CDFs the frame that last refreshed this slot saved (spec `save_cdfs`), which a
    /// later frame with that slot as its `primary_ref_frame` starts from.
    cdfs: [Option<std::sync::Arc<crate::symbol::CdfContext>>; 8],
    /// slot -> `SavedSegmentIds` (spec 7.20) of the frame that last refreshed it; `None` = zeros.
    segment_ids: [Option<std::sync::Arc<crate::tile::SegmentMap>>; 8],
}

impl MotionFieldState {
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether `slot` holds motion vectors a later frame could project.
    pub fn has_motion_field(&self, slot: u8) -> bool {
        self.grids[slot as usize & 7].is_some()
    }

    /// The CDFs saved in `slot`, if any frame has refreshed it.
    pub fn saved_cdf(&self, slot: u8) -> Option<&crate::symbol::CdfContext> {
        self.cdfs[slot as usize & 7].as_deref()
    }

    /// Saves `cdf` into every slot set in `refresh_frame_flags`.
    pub fn store_cdf(&mut self, refresh_frame_flags: u8, cdf: &crate::symbol::CdfContext) {
        let shared = std::sync::Arc::new(cdf.clone());
        for (index, slot) in self.cdfs.iter_mut().enumerate() {
            if refresh_frame_flags & (1 << index) != 0 {
                *slot = Some(std::sync::Arc::clone(&shared));
            }
        }
    }

    /// The segmentation map saved in `slot` (spec `SavedSegmentIds`); `None` = zeros.
    pub fn saved_segment_ids(&self, slot: u8) -> Option<&std::sync::Arc<crate::tile::SegmentMap>> {
        self.segment_ids[slot as usize & 7].as_ref()
    }

    /// Saves `map` (`None` = zeros) into every slot set in `refresh_frame_flags` (spec 7.20).
    pub fn store_segment_ids(
        &mut self,
        refresh_frame_flags: u8,
        map: Option<std::sync::Arc<crate::tile::SegmentMap>>,
    ) {
        for (index, slot) in self.segment_ids.iter_mut().enumerate() {
            if refresh_frame_flags & (1 << index) != 0 {
                slot.clone_from(&map);
            }
        }
    }

    /// What a `show_existing_frame` of a key frame in `slot` does to the other slots (spec 7.21,
    /// dav1d `obu.c`): they all take the shown frame's CDFs and segmentation map, and none of
    /// them keeps motion vectors (`refmvs` is dropped). The header state (`ref_state`) the parser
    /// already refreshed when it read the `show_existing_frame` header.
    pub fn refresh_all_from(&mut self, slot: u8) {
        let slot = slot as usize & 7;
        let (cdf, hints) = (self.cdfs[slot].clone(), self.ref_ref_order_hint[slot]);
        let segment_ids = self.segment_ids[slot].clone();
        for i in 0..8 {
            self.cdfs[i] = cdf.clone();
            self.segment_ids[i] = segment_ids.clone();
            self.ref_ref_order_hint[i] = hints;
            self.grids[i] = None;
        }
    }

    /// Called once per frame, after that frame's CUs are parsed, for every slot set in
    /// `refresh_frame_flags`. `prev_ref_order_hint`: a snapshot of `self.ref_state`'s order hints
    /// taken by the caller *before* this frame's own `parse_frame_header_full` call (which, fed
    /// `&mut self.ref_state` directly per the existing threading pattern, already applies this
    /// frame's own `ref_order_hint` update as a side effect -- by the time this method runs,
    /// `self.ref_state` reflects the POST-update state, too late to read this frame's own
    /// resolved references from). `has_motion`: whether the frame keeps motion vectors for later
    /// frames -- dav1d allocates them only for inter frames and frames with `allow_intrabc`, so a
    /// slot holding any other intra frame offers no temporal candidates (`rp_ref[i] == NULL`).
    /// This mirrors `dav1d_refmvs_init_frame`'s `ref_ref_poc` being the
    /// state as of when the frame owning a slot was itself decoded, not after.
    pub fn update(
        &mut self,
        prev_ref_order_hint: &[u32; 8],
        refresh_frame_flags: u8,
        ref_frame_idx: Option<&[u8; 7]>,
        grid: MotionFieldGrid,
        has_motion: bool,
    ) {
        let this_frame_ref_hints: [u32; 7] = match ref_frame_idx {
            Some(idx) => std::array::from_fn(|m| prev_ref_order_hint[idx[m] as usize]),
            None => [0; 7], // intra frame: no references, matches dav1d leaving ref_ref_poc unused
        };
        let grid = std::sync::Arc::new(grid);
        for i in 0..8 {
            if (refresh_frame_flags >> i) & 1 == 1 {
                self.ref_ref_order_hint[i] = this_frame_ref_hints;
                self.grids[i] = has_motion.then(|| std::sync::Arc::clone(&grid));
            }
        }
        // ref_state.ref_order_hint's own update already happened as a side effect of the caller's
        // parse_frame_header_full(..., &mut self.ref_state) call -- nothing to do here.
    }
}

/// `dav1d_refmvs_init_frame`'s source-selection loop (`refmvs.c:855-898`) -- selects up to 3
/// "mfmv" sources by priority (`last` unless `alt-of-last == gold`; then `bwd`/`altref2`/`altref`
/// each gated by a forward-in-time check; then `last2` as a final fallback), and computes each
/// selected source's `ref2cur`/`ref2ref`. `ref_frame_idx`: this frame's own slot mapping (`0..=6`
/// logical ref -> `0..=7` physical slot, real spec `ref_frame_idx[REFS_PER_FRAME]`).
/// `frame_8x8`: the current frame's coded size in 8x8 cells (columns, rows).
/// `ref_order_hint`: a snapshot taken *before* this frame's own `parse_frame_header_full` call --
/// see [`MotionFieldState::update`]'s doc for why `state.ref_state` itself can't be used here.
pub fn select_motion_field_sources(
    state: &MotionFieldState,
    ref_order_hint: &[u32; 8],
    ref_frame_idx: &[u8; 7],
    cur_order_hint: u32,
    enable_order_hint: bool,
    order_hint_bits: u32,
    frame_8x8: (u32, u32),
) -> Vec<MfmvSource> {
    use crate::frame_header_full::relative_dist;
    let dist = |a: u32, b: u32| relative_dist(a, b, enable_order_hint, order_hint_bits);

    // Logical ref index -> physical slot, dav1d's `rp_ref[n]` naming: 0=LAST, 1=LAST2, 4=BWDREF,
    // 5=ALTREF2, 6=ALTREF (refmvs.c:859-880 references these fixed logical positions directly).
    let slot_of = |logical: usize| ref_frame_idx[logical] as usize;
    // A reference of another MiCols/MiRows offers nothing (spec 7.9.2; dav1d `decode.c` only keeps
    // `ref_mvs[i]` when `ref_w == f->bw && ref_h == f->bh`): possible with per-frame superres.
    let has_grid = |slot: usize| {
        state.grids[slot]
            .as_ref()
            .is_some_and(|g| (g.cols_8x8, g.rows_8x8) == frame_8x8)
    };

    let ref_poc = |logical: usize| ref_order_hint[slot_of(logical)];

    let mut candidates: Vec<usize> = Vec::with_capacity(3); // logical ref indices, priority order
    let mut total = 2usize;
    // last (0) unless alt-of-last == gold: dav1d compares this LAST slot's own ref[6] (its ALTREF)
    // order hint against the current frame's GOLD (logical 3) order hint (refmvs.c:859-861).
    let last_slot = slot_of(0);
    if has_grid(last_slot) && state.ref_ref_order_hint[last_slot][6] != ref_poc(3) {
        candidates.push(0);
        total = 3;
    }
    for &logical in &[4usize, 5, 6] {
        if candidates.len() >= total {
            break;
        }
        let slot = slot_of(logical);
        if has_grid(slot) && dist(ref_poc(logical), cur_order_hint) > 0 {
            candidates.push(logical);
        }
    }
    if candidates.len() < total && has_grid(slot_of(1)) {
        candidates.push(1); // last2 fallback
    }

    let mut sources = Vec::with_capacity(candidates.len());
    for logical in candidates {
        let slot = slot_of(logical);
        let rpoc = ref_poc(logical);
        let diff1 = dist(rpoc, cur_order_hint);
        if diff1.unsigned_abs() > 31 {
            continue; // INVALID_REF2CUR, refmvs.c:886-887
        }
        let diff1 = diff1 as i32;
        let ref2cur = if logical < 4 { -diff1 } else { diff1 };
        let ref2ref: [i32; 7] = std::array::from_fn(|m| {
            let diff2 = dist(rpoc, state.ref_ref_order_hint[slot][m]);
            if !(0..=31).contains(&diff2) {
                0
            } else {
                diff2 as i32
            }
        });
        sources.push(MfmvSource {
            slot,
            ref2cur,
            ref2ref,
            forward: logical < 4,
        });
    }
    sources
}

#[cfg(test)]
mod segment_ids_tests {
    use super::*;
    use crate::tile::SegmentMap;
    use std::sync::Arc;

    fn map(first: u8) -> Arc<SegmentMap> {
        let mut cu = crate::tile::CodingUnit::new(0, 0, 4, 4);
        cu.segment_id = first;
        Arc::new(SegmentMap::from_units(&[cu], 2, 2))
    }

    #[test]
    fn a_frame_s_map_goes_into_exactly_the_slots_it_refreshes() {
        let mut state = MotionFieldState::new();
        assert!((0..8).all(|slot| state.saved_segment_ids(slot).is_none()));
        let a = map(3);
        state.store_segment_ids(0b1000_0101, Some(Arc::clone(&a)));
        for slot in 0..8u8 {
            let held = state.saved_segment_ids(slot);
            if [0, 2, 7].contains(&slot) {
                assert!(Arc::ptr_eq(held.unwrap(), &a), "slot {slot}");
            } else {
                assert!(held.is_none(), "slot {slot}");
            }
        }
        // A later frame without a map (zeros) clears the slots it refreshes, keeps the rest.
        state.store_segment_ids(0b0000_0100, None);
        assert!(state.saved_segment_ids(2).is_none());
        assert!(Arc::ptr_eq(state.saved_segment_ids(0).unwrap(), &a));
        // `refresh_frame_flags = 0` touches nothing; the slot index wraps like the other getters.
        state.store_segment_ids(0, Some(map(1)));
        assert!(Arc::ptr_eq(state.saved_segment_ids(8).unwrap(), &a));
    }

    #[test]
    fn showing_a_key_frame_again_copies_its_map_into_every_slot() {
        let mut state = MotionFieldState::new();
        let (a, b) = (map(3), map(5));
        state.store_segment_ids(0b0000_0001, Some(Arc::clone(&a)));
        state.store_segment_ids(0b0000_0010, Some(Arc::clone(&b)));
        state.refresh_all_from(1);
        for slot in 0..8u8 {
            assert!(Arc::ptr_eq(state.saved_segment_ids(slot).unwrap(), &b));
        }
        // From a slot holding zeros, every slot holds zeros.
        state.store_segment_ids(0b0000_0100, None);
        state.refresh_all_from(2);
        assert!((0..8).all(|slot| state.saved_segment_ids(slot).is_none()));
    }
}

#[cfg(test)]
mod slot_tests {
    use super::*;
    use crate::symbol::CdfContext;

    /// Each getter reads the slot it is asked for (wrapping at 8 like the 3-bit slot index), and
    /// `store_cdf` writes exactly the slots set in `refresh_frame_flags`.
    #[test]
    fn slots_are_written_by_refresh_flags_and_read_by_index() {
        let mut state = MotionFieldState::new();
        assert!(
            (0..16).all(|slot| !state.has_motion_field(slot) && state.saved_cdf(slot).is_none())
        );
        let mut cdf = CdfContext::new();
        cdf.get_skip_cdf_mut(0)[0] ^= 0x155;
        for flags in [0b0000_0001u8, 0b1010_0100, 0b1000_0000] {
            state.store_cdf(flags, &cdf);
            state.update(
                &[0; 8],
                flags,
                Some(&[0; 7]),
                MotionFieldGrid::empty(2, 2),
                true,
            );
        }
        let stored = [0usize, 2, 5, 7];
        for slot in 0..16u8 {
            let set = stored.contains(&(slot as usize % 8));
            assert_eq!(
                state.has_motion_field(slot),
                set,
                "motion field in slot {slot}"
            );
            assert_eq!(state.saved_cdf(slot).is_some(), set, "cdf in slot {slot}");
            if set {
                let mut got = state.saved_cdf(slot).unwrap().clone();
                assert_eq!(got.get_skip_cdf_mut(0)[0], cdf.get_skip_cdf_mut(0)[0]);
            }
        }
        // `refresh_frame_flags = 0` stores nothing.
        let mut empty = MotionFieldState::new();
        empty.store_cdf(0, &cdf);
        assert!((0..8).all(|slot| empty.saved_cdf(slot).is_none()));
    }

    /// dav1d `INVALID_REF2CUR` (`refmvs.c:886-887`): a source 31 order hints from the current
    /// frame still projects, one 32 away is dropped, in either direction.
    #[test]
    fn a_source_up_to_31_hints_away_is_used() {
        for (gap, kept) in [
            (30i32, true),
            (31, true),
            (32, false),
            (-31, true),
            (-32, false),
        ] {
            let mut state = MotionFieldState::new();
            state.update(
                &[0; 8],
                1 << 2,
                Some(&[0; 7]),
                MotionFieldGrid::empty(4, 4),
                true,
            );
            let cur = 64u32;
            let mut hints = [0u32; 8];
            hints[2] = cur.wrapping_add_signed(gap);
            // LAST (logical 0) and LAST2 (1) point at slot 2, the only one with a grid; the
            // backward refs at empty slots.
            let idx = [2, 2, 0, 0, 0, 0, 0];
            let sources = select_motion_field_sources(&state, &hints, &idx, cur, true, 7, (4, 4));
            assert_eq!(
                sources.iter().any(|s| s.slot == 2),
                kept,
                "gap {gap}: {sources:?}"
            );
        }
    }
}
