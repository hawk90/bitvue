//! The header of a `show_existing_frame = 1` frame (spec 5.9.2), split out of
//! `parse_frame_header_full`.

use super::*;

/// Everything after `show_existing_frame = 1`: the slot to show, and a header with the shown
/// frame's type, order hint and film grain and every other field at its default. `reader` is
/// positioned right after the flag.
///
/// `frame_type = RefFrameType[frame_to_show_map_idx]` (spec 5.9.2); a slot no parsed frame has
/// refreshed gives [`FrameType::Unknown`] (a conforming stream never shows one). Showing a key
/// frame refreshes every slot with it (`refresh_frame_flags = allFrames`, spec 5.9.2 and the
/// reference frame update process of 7.20/7.21), which `ref_state` gets here, so every consumer
/// threading it sees the refresh. `refresh_frame_flags` itself stays `None`, as before.
pub(super) fn parse_show_existing_frame(
    reader: &mut BitReader,
    seq: &SequenceHeader,
    ref_state: &mut RefFrameState,
) -> Result<FrameHeader> {
    let frame_to_show_map_idx = reader.read_bits(3)?;
    let frame_presentation_time = read_temporal_point_info(reader, seq)?;
    if seq.frame_id_numbers_present {
        // display_frame_id
        let id_len = seq.additional_frame_id_length_minus_1.unwrap_or(0)
            + seq.delta_frame_id_length_minus_2.unwrap_or(0)
            + 3;
        reader.read_bits_u64(id_len)?;
    }
    let slot = frame_to_show_map_idx as usize;
    let frame_type = ref_state.frame_type[slot].unwrap_or(FrameType::Unknown);
    if frame_type == FrameType::Key {
        ref_state.copy_slot_to_all(slot);
    }
    // The shown frame's OrderHint (spec 7.21's load process) is the slot's.
    let order_hint = ref_state.ref_order_hint[slot];
    Ok(FrameHeader {
        frame_type,
        show_frame: true,
        show_existing_frame: true,
        frame_to_show_map_idx: Some(frame_to_show_map_idx as u8),
        error_resilient_mode: false,
        frame_presentation_time,
        buffer_removal_time: Vec::new(),
        base_q_idx: None,
        y_dc_delta_q: None,
        uv_dc_delta_q: None,
        uv_ac_delta_q: None,
        v_dc_delta_q: None,
        v_ac_delta_q: None,
        delta_q_present: false,
        delta_q_residue: None,
        header_size_bytes: reader.byte_position(),
        header_size_bits: reader.position(),
        tiles: None,
        refresh_frame_flags: None,
        ref_frame_idx: None,
        order_hint,
        width: 0,
        height: 0,
        upscaled_width: 0,
        upscaled_height: 0,
        render_width: 0,
        render_height: 0,
        reference_select: false,
        allow_intrabc: false,
        allow_screen_content_tools: false,
        delta_lf_present: false,
        delta_lf_multi: false,
        delta_q_res: 0,
        delta_lf_res: 0,
        skip_mode_present: false,
        skip_mode_refs: [0, 0],
        subpel_filter_switchable: false,
        switchable_motion_mode: false,
        allow_warped_motion: false,
        force_integer_mv: false,
        allow_high_precision_mv: false,
        gm_type: [0u8; 8],
        gm_params: [GM_IDENTITY_PARAMS; 8],
        ref_scaled: [false; 8],
        reduced_tx_set: false,
        txfm_mode: TxfmMode::Largest,
        use_ref_frame_mvs: false,
        primary_ref_frame: 7,
        disable_frame_end_update_cdf: true,
        segmentation: SegmentationInfo::default(),
        loop_filter: LoopFilterInfo::default(),
        cdef_damping: CdefInfo::default(),
        cdef_y_primary_strength: 0,
        cdef_y_secondary_strength: 0,
        cdef_uv_primary_strength: 0,
        cdef_uv_secondary_strength: 0,
        loop_restoration: LoopRestorationInfo::default(),
        // `load_grain_params(frame_to_show_map_idx)`.
        film_grain: ref_state.film_grain[slot].clone(),
        super_resolution: SuperResolutionInfo::default(),
    })
}

#[cfg(test)]
#[path = "show_existing_test.rs"]
mod show_existing_test;
