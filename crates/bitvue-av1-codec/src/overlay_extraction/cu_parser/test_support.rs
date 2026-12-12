//! Fixture access shared by the `cu_parser` test modules.

pub(super) const AV1_IVF_FIXTURE: &[u8] = include_bytes!("../../../../../test_data/av1_test.ivf");

pub(crate) fn find_seq_header_bytes(frames: &[crate::ivf::IvfFrame]) -> Option<Vec<u8>> {
    for frame in frames.iter().take(8) {
        let mut iter = crate::obu::ObuIterator::new(&frame.data);
        while let Some(Ok(found)) = iter.next_obu_with_offset() {
            if found.obu.header.obu_type == crate::obu::ObuType::SequenceHeader {
                return Some(frame.data[found.offset..found.offset + found.consumed].to_vec());
            }
        }
    }
    None
}

/// Every frame OBU of an IVF clip (hidden frames included), decoded in order with one
/// [`crate::overlay_extraction::StreamDecodeState`] like the sidecar does; `show_existing_frame`
/// units update the state and yield nothing.
pub(crate) fn decode_clip_frames(
    ivf: &[u8],
) -> Vec<std::sync::Arc<crate::overlay_extraction::ParsedFrame>> {
    let (_hdr, frames) = crate::ivf::parse_ivf_frames(ivf).unwrap();
    let seq_bytes = find_seq_header_bytes(&frames).expect("stream has a sequence header");
    let seq = crate::parse_sequence_header(
        &crate::obu::ObuIterator::new(&seq_bytes)
            .next_obu_with_offset()
            .unwrap()
            .unwrap()
            .obu
            .payload,
    )
    .unwrap();
    let mut state = crate::overlay_extraction::StreamDecodeState::new();
    let mut decoded = Vec::new();
    for chunk in &frames {
        let units = crate::overlay_extraction::stream_state::frame_units(
            &chunk.data,
            seq.reduced_still_picture_header,
        );
        for unit in &units {
            let obu_data = [seq_bytes.as_slice(), unit.as_slice()].concat();
            decoded.push(state.decode_next(&obu_data, &seq).unwrap());
        }
        if units.is_empty() {
            let obu_data = [seq_bytes.as_slice(), chunk.data.as_slice()].concat();
            state.skip_unit(&obu_data).unwrap();
        }
    }
    decoded
}
