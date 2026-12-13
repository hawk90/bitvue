//! Program-specific information: PAT, PMT and the video stream they select.

use super::packet::{parse_ts_packet, TS_PACKET_SIZE};
use bitvue_engine::Result;

/// PAT (Program Association Table) PID
pub(super) const PAT_PID: u16 = 0x0000;

/// AV1 stream type in PMT: PES private data, with a registration descriptor naming "AV01"
/// (AOM "Carriage of AV1 in MPEG-2 TS"), or with no descriptor at all (what ffmpeg 9.1 writes)
pub(super) const STREAM_TYPE_AV1: u8 = 0x06;

/// `format_identifier` of the registration descriptor of an AV1 stream
pub(super) const AV1_REGISTRATION: [u8; 4] = *b"AV01";

/// Registration descriptor tag (ISO/IEC 13818-1 2.6.8)
pub(super) const REGISTRATION_DESCRIPTOR: u8 = 0x05;

/// H.264/AVC stream type in PMT (ISO/IEC 14496-10)
pub(super) const STREAM_TYPE_AVC: u8 = 0x1B;

/// H.265/HEVC stream type in PMT (ISO/IEC 23008-2)
pub(super) const STREAM_TYPE_HEVC: u8 = 0x24;

/// Program Association Table entry
#[derive(Debug, Clone)]
pub(super) struct PatEntry {
    pub(super) _program_number: u16,
    pub(super) pmt_pid: u16,
}

/// Program Map Table stream info
#[derive(Debug, Clone, Default)]
pub(super) struct PmtStream {
    pub(super) stream_type: u8,
    pub(super) elementary_pid: u16,
    /// `format_identifier` of the stream's registration descriptor, if it has one
    pub(super) registration: Option<[u8; 4]>,
    /// Whether the ES_info loop holds any descriptor
    pub(super) has_descriptors: bool,
}

/// What a PMT stream entry carries, as far as track selection is concerned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TsVideoCodec {
    Av1,
    Avc,
    Hevc,
    /// A video stream of a codec this crate does not extract from TS (MPEG-1/2, MPEG-4 Visual,
    /// JPEG 2000, VVC, AVS, VC-1, Dirac)
    Other,
}

impl PmtStream {
    /// The video codec of this stream, `None` for audio, data and anything unknown.
    pub(super) fn video_codec(&self) -> Option<TsVideoCodec> {
        match self.stream_type {
            STREAM_TYPE_AVC => Some(TsVideoCodec::Avc),
            STREAM_TYPE_HEVC => Some(TsVideoCodec::Hevc),
            STREAM_TYPE_AV1
                if self.registration == Some(AV1_REGISTRATION) || !self.has_descriptors =>
            {
                Some(TsVideoCodec::Av1)
            }
            0x01 | 0x02 | 0x10 | 0x21 | 0x33 | 0x42 | 0xD1 | 0xD2 | 0xD4 | 0xEA => {
                Some(TsVideoCodec::Other)
            }
            _ => None,
        }
    }
}

/// The video stream of a TS, by the crate's track-selection rule (see the crate docs): the
/// first video stream of the first program's PMT, whatever its codec.
pub(super) fn select_video_stream(streams: &[PmtStream]) -> Option<(u16, TsVideoCodec)> {
    streams
        .iter()
        .find_map(|s| s.video_codec().map(|codec| (s.elementary_pid, codec)))
}

/// PID of the selected video stream when it is `codec`.
pub(super) fn video_pid_for(streams: &[PmtStream], codec: TsVideoCodec) -> Option<u16> {
    select_video_stream(streams)
        .filter(|&(_, c)| c == codec)
        .map(|(pid, _)| pid)
}

/// Find the PSI section of `table_id` that a packet payload starts: skip the pointer_field (only
/// present when PUSI is set; it gives the number of bytes before the table), check table_id and
/// read section_length. Returns the offset just past section_length and the end of the section's
/// data (before its CRC_32, and at most the end of the payload); `None` when the payload holds no
/// such section header.
fn section_bounds(payload: &[u8], pusi: bool, table_id: u8) -> Option<(usize, usize)> {
    let mut offset = if pusi {
        1 + usize::from(*payload.first()?)
    } else {
        0
    };
    if *payload.get(offset)? != table_id {
        return None;
    }
    offset += 1;
    if offset + 2 > payload.len() {
        return None;
    }
    let section_length =
        (((payload[offset] & 0x0F) as usize) << 8) | (payload[offset + 1] as usize);
    offset += 2;
    // section_length counts the bytes after its own field, CRC_32 included.
    let section_end = offset
        .saturating_add(section_length)
        .saturating_sub(4) // CRC_32
        .min(payload.len());
    Some((offset, section_end))
}

/// Parse PAT (Program Association Table)
pub(super) fn parse_pat(payload: &[u8], pusi: bool) -> Result<Vec<PatEntry>> {
    let Some((mut offset, section_end)) = section_bounds(payload, pusi, 0x00) else {
        return Ok(Vec::new());
    };

    // Skip transport_stream_id (2), version (1), section_number (1), last_section_number (1)
    offset += 5;

    let mut entries = Vec::new();

    while offset + 4 <= section_end {
        let program_number = ((payload[offset] as u16) << 8) | (payload[offset + 1] as u16);
        let pmt_pid = (((payload[offset + 2] & 0x1F) as u16) << 8) | (payload[offset + 3] as u16);

        if program_number != 0 {
            // Skip network PID (program_number == 0)
            entries.push(PatEntry {
                _program_number: program_number,
                pmt_pid,
            });
        }

        offset += 4;
    }

    Ok(entries)
}

/// Parse PMT (Program Map Table)
pub(super) fn parse_pmt(payload: &[u8], pusi: bool) -> Result<Vec<PmtStream>> {
    let Some((offset, section_end)) = section_bounds(payload, pusi, 0x02) else {
        return Ok(Vec::new());
    };

    // Skip program_number (2), version (1), section_number (1), last_section_number (1), then
    // PCR_PID (2) -- ISO/IEC 13818-1 puts it before program_info_length (#261).
    let Some(offset) = offset.checked_add(5 + 2) else {
        return Ok(Vec::new());
    };

    if offset + 2 > payload.len() {
        return Ok(Vec::new());
    }

    let program_info_length =
        (((payload[offset] & 0x0F) as u16) << 8) | (payload[offset + 1] as u16);
    // Use checked arithmetic to prevent overflow
    let Some(offset) = offset
        .checked_add(2)
        .and_then(|v| v.checked_add(program_info_length as usize))
    else {
        return Ok(Vec::new());
    };

    Ok(pmt_streams(payload, offset, section_end))
}

/// The PMT's elementary stream entries from `offset` to `end` (`end` is at most the payload end);
/// an entry cut by `end` is left out.
fn pmt_streams(payload: &[u8], mut offset: usize, end: usize) -> Vec<PmtStream> {
    let mut streams = Vec::new();
    while offset + 5 <= end {
        let stream_type = payload[offset];
        let elementary_pid =
            (((payload[offset + 1] & 0x1F) as u16) << 8) | (payload[offset + 2] as u16);
        let es_info_length =
            (((payload[offset + 3] & 0x0F) as u16) << 8) | (payload[offset + 4] as u16);
        // The descriptors, as far as the section holds them.
        let info_start = offset + 5;
        let info_end = (info_start + es_info_length as usize).min(end);
        let info = payload.get(info_start..info_end).unwrap_or_default();

        streams.push(PmtStream {
            stream_type,
            elementary_pid,
            registration: registration_of(info),
            has_descriptors: !info.is_empty(),
        });

        // Use checked arithmetic to prevent overflow
        offset = match offset
            .checked_add(5)
            .and_then(|v| v.checked_add(es_info_length as usize))
        {
            Some(v) => v,
            None => break,
        };
    }
    streams
}

/// `format_identifier` of the first whole registration descriptor in a descriptor loop.
pub(super) fn registration_of(mut descriptors: &[u8]) -> Option<[u8; 4]> {
    while let [tag, length, rest @ ..] = descriptors {
        let body = rest.get(..*length as usize)?;
        if *tag == REGISTRATION_DESCRIPTOR {
            return body.first_chunk::<4>().copied();
        }
        descriptors = &rest[*length as usize..];
    }
    None
}

/// The elementary streams of the first program, from the last PAT and PMT sections seen.
///
/// The first program is the first entry of the PAT (the network PID, program 0, left out); only
/// its PMT is read, so a second program's PMT can no longer replace the first one's streams (the
/// last PMT seen of any program used to win). A section is only read from a packet that starts
/// one (payload_unit_start): a later packet of a long section used to be read as a section of
/// its own, which found nothing and wiped the streams found before.
pub(super) fn program_streams(data: &[u8]) -> Result<Vec<PmtStream>> {
    let mut pmt_pid: Option<u16> = None;
    let mut pmt_streams = Vec::new();

    for packet_data in data.as_chunks::<TS_PACKET_SIZE>().0 {
        let packet = parse_ts_packet(packet_data)?;
        if !packet.payload_unit_start || packet.payload.is_empty() {
            continue;
        }
        if packet.pid == PAT_PID {
            pmt_pid = parse_pat(&packet.payload, true)?
                .first()
                .map(|program| program.pmt_pid);
        } else if Some(packet.pid) == pmt_pid {
            pmt_streams = parse_pmt(&packet.payload, true)?;
        }
    }

    Ok(pmt_streams)
}
