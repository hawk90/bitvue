//! H.264/H.265 elementary streams: Annex B NAL units, key frames and access units.

use super::pes::{for_each_pes, parse_pes};
use super::{VideoSample, TS_VIDEO};
use crate::push_sample;
use bitvue_engine::Result;

/// Split an Annex B byte sequence into its NAL units, as slices of `data` (start code stripped).
///
/// A unit ends before the zero bytes in front of the next start code, whatever its length; see
/// [`bitvue_engine::annex_b`].
pub(super) fn split_annex_b_nal_units(data: &[u8]) -> Vec<&[u8]> {
    bitvue_engine::annex_b::find_nal_ranges(data)
        .into_iter()
        .map(|unit| &data[unit.start..unit.end])
        .collect()
}

/// Determine whether an H.264 NAL unit represents a keyframe (IDR slice).
///
/// Per ITU-T H.264 Table 7-1, nal_unit_type 5 is an IDR slice.
pub(super) fn is_avc_keyframe(nal_data: &[u8]) -> bool {
    if nal_data.is_empty() {
        return false;
    }
    let nal_type = nal_data[0] & 0x1F;
    nal_type == 5 // IDR slice
}

/// Determine whether an H.265 NAL unit represents a keyframe (IRAP).
///
/// Per ITU-T H.265 Table 7-1, nal_unit_type values 16–23 are IRAP pictures
/// (BLA, IDR, CRA). Bit layout: nal_unit_type occupies bits [9:4] of the
/// 2-byte NAL header.
pub(super) fn is_hevc_keyframe(nal_data: &[u8]) -> bool {
    if nal_data.len() < 2 {
        return false;
    }
    // HEVC NAL header: forbidden_zero_bit(1) | nal_unit_type(6) | nuh_layer_id(6) | nuh_temporal_id_plus1(3)
    let nal_type = (nal_data[0] >> 1) & 0x3F;
    // IRAP types: BLA_W_LP=16..CRA_NUT=21, RSV_IRAP_VCL22=22, RSV_IRAP_VCL23=23
    (16..=23).contains(&nal_type)
}

/// Extract PES packets and convert them to VideoSamples for a specific PID.
///
/// Reassembles fragmented TS payloads into complete PES packets, strips the
/// PES header to obtain the elementary stream payload, then splits on Annex B
/// start codes to produce individual VideoSample entries.
pub(super) fn extract_video_samples_for_pid<F>(
    data: &[u8],
    video_pid: u16,
    is_keyframe_fn: F,
) -> Result<Vec<VideoSample>>
where
    F: Fn(&[u8]) -> bool,
{
    Ok(extract_nals_for_pid(data, video_pid, is_keyframe_fn)?
        .into_iter()
        .map(|(_, nal)| nal)
        .collect())
}

/// Like `extract_video_samples_for_pid`, with each NAL tagged by the index of the PES packet it
/// came from (what `group_access_units` needs). A PES that does not parse is skipped.
pub(super) fn extract_nals_for_pid<F>(
    data: &[u8],
    video_pid: u16,
    is_keyframe_fn: F,
) -> Result<Vec<(usize, VideoSample)>>
where
    F: Fn(&[u8]) -> bool,
{
    let mut samples: Vec<(usize, VideoSample)> = Vec::new();
    let mut pes_index: usize = 0;
    let mut byte_offset: usize = 0;

    for_each_pes(data, video_pid, |buffer| {
        if let Ok(pes) = parse_pes(buffer) {
            flush_pes(
                &pes.payload,
                (pes.pts, pes.dts),
                pes_index,
                &is_keyframe_fn,
                &mut byte_offset,
                &mut samples,
            )?;
            pes_index += 1;
        }
        Ok(())
    })?;

    Ok(samples)
}

/// Splits one finished PES payload into its Annex B NAL units and appends one `VideoSample` per
/// non-empty NAL (all sharing the PES packet's PTS/DTS), advancing `byte_offset`. Past
/// [`crate::MAX_SAMPLES_PER_TRACK`] NAL units it is an error.
pub(super) fn flush_pes(
    buffer: &[u8],
    (pts, dts): (Option<u64>, Option<u64>),
    pes_index: usize,
    is_keyframe_fn: &impl Fn(&[u8]) -> bool,
    byte_offset: &mut usize,
    samples: &mut Vec<(usize, VideoSample)>,
) -> Result<()> {
    for nal in split_annex_b_nal_units(buffer) {
        if nal.is_empty() {
            continue;
        }
        let key_frame = is_keyframe_fn(nal);
        let size = nal.len();
        push_sample(
            samples,
            (
                pes_index,
                VideoSample {
                    offset: *byte_offset,
                    size,
                    pts,
                    dts,
                    key_frame,
                    data: nal.to_vec(),
                },
            ),
            TS_VIDEO,
        )?;
        *byte_offset += size;
    }
    Ok(())
}

/// Join the NAL units of each access unit (one coded picture) into one sample.
///
/// A new access unit starts at every PES packet and, inside one PES packet, at an access unit
/// delimiter (`is_aud`). The sample carries that unit's NALs in Annex B form (a 4-byte start code
/// before each), the PES packet's PTS/DTS, and is a key frame if any of its NALs is. `offset` is the
/// position in the concatenation of all samples.
pub(super) fn group_access_units(
    nals: Vec<(usize, VideoSample)>,
    is_aud: impl Fn(&[u8]) -> bool,
) -> Vec<VideoSample> {
    const START_CODE: [u8; 4] = [0, 0, 0, 1];
    let mut units: Vec<VideoSample> = Vec::new();
    let mut current_pes = None;

    for (pes, nal) in nals {
        let starts_unit = current_pes != Some(pes) || (is_aud(&nal.data) && !units.is_empty());
        if starts_unit {
            current_pes = Some(pes);
            let offset = units.last().map_or(0, |u| u.offset + u.size);
            units.push(VideoSample {
                offset,
                size: 0,
                pts: nal.pts,
                dts: nal.dts,
                key_frame: false,
                data: Vec::new(),
            });
        }
        let unit = units.last_mut().expect("a unit was started above");
        unit.key_frame |= nal.key_frame;
        unit.data.extend_from_slice(&START_CODE);
        unit.data.extend_from_slice(&nal.data);
        unit.size = unit.data.len();
    }
    units
}

/// H.264 access unit delimiter (nal_unit_type 9).
pub(super) fn is_avc_aud(nal: &[u8]) -> bool {
    nal.first().is_some_and(|b| b & 0x1F == 9)
}

/// H.265 access unit delimiter (nal_unit_type 35).
pub(super) fn is_hevc_aud(nal: &[u8]) -> bool {
    nal.first().is_some_and(|b| (b >> 1) & 0x3F == 35)
}
