//! PES packets: reassembly from transport packets and the PES header (PTS/DTS).

use super::packet::{parse_ts_packet, TS_PACKET_SIZE};
use bitvue_engine::{BitvueError, Result};

/// PES (Packetized Elementary Stream) packet
#[derive(Debug, Clone)]
pub(super) struct PesPacket {
    pub(super) _stream_id: u8,
    pub(super) pts: Option<u64>,
    pub(super) dts: Option<u64>,
    pub(super) payload: Vec<u8>,
}

/// Parse PES packet
pub(super) fn parse_pes(data: &[u8]) -> Result<PesPacket> {
    if data.len() < 6 {
        return Err(BitvueError::InvalidData("PES too short".to_string()));
    }

    // Check PES start code (0x000001)
    if data[0] != 0x00 || data[1] != 0x00 || data[2] != 0x01 {
        return Err(BitvueError::InvalidData(
            "Invalid PES start code".to_string(),
        ));
    }

    let stream_id = data[3];
    let _pes_packet_length = ((data[4] as u16) << 8) | (data[5] as u16);

    let mut offset = 6;
    let mut pts = None;
    let mut dts = None;

    // Parse optional PES header (for video/audio streams)
    if stream_id != 0xBC
        && stream_id != 0xBF
        && stream_id != 0xF0
        && stream_id != 0xF1
        && stream_id != 0xFF
        && stream_id != 0xF2
        && stream_id != 0xF8
    {
        if data.len() < offset + 3 {
            return Err(BitvueError::InvalidData("PES header too short".to_string()));
        }

        let pts_dts_flags = (data[offset + 1] & 0xC0) >> 6;
        let pes_header_length = data[offset + 2] as usize;
        offset += 3;

        // Parse PTS/DTS
        if pts_dts_flags == 0x02 || pts_dts_flags == 0x03 {
            // PTS present
            if data.len() >= offset + 5 {
                pts = Some(parse_timestamp(&data[offset..offset + 5]));
                offset += 5;
            }
        }

        if pts_dts_flags == 0x03 {
            // DTS present
            if data.len() >= offset + 5 {
                dts = Some(parse_timestamp(&data[offset..offset + 5]));
            }
        }

        // Skip remaining header
        offset = 9 + pes_header_length;
    }

    let payload = if offset < data.len() {
        data[offset..].to_vec()
    } else {
        Vec::new()
    };

    Ok(PesPacket {
        _stream_id: stream_id,
        pts,
        dts,
        payload,
    })
}

/// Parse PTS/DTS timestamp (33 bits)
pub(super) fn parse_timestamp(data: &[u8]) -> u64 {
    (((data[0] & 0x0E) as u64) << 29)
        | ((data[1] as u64) << 22)
        | (((data[2] & 0xFE) as u64) << 14)
        | ((data[3] as u64) << 7)
        | ((data[4] as u64) >> 1)
}

/// Calls `on_pes` with every whole PES packet (header included) of `pid`, in order.
///
/// A PES starts at a packet of the PID with payload_unit_start set and runs until the next one
/// (or the end of the data); its header may span several TS packets (#887). Packets of the PID
/// that come before the first start continue a PES whose start is not in the data and are
/// dropped. This is the one reassembly rule for every codec: the AV1 path used to open a buffer
/// for them instead (#892).
pub(super) fn for_each_pes(
    data: &[u8],
    pid: u16,
    mut on_pes: impl FnMut(&[u8]) -> Result<()>,
) -> Result<()> {
    let mut buffer: Option<Vec<u8>> = None;
    for packet_data in data.as_chunks::<TS_PACKET_SIZE>().0 {
        let packet = parse_ts_packet(packet_data)?;
        if packet.pid != pid {
            continue;
        }
        if packet.payload_unit_start {
            if let Some(done) = buffer.replace(packet.payload) {
                on_pes(&done)?;
            }
        } else if let Some(open) = buffer.as_mut() {
            open.extend_from_slice(&packet.payload);
        }
    }
    match buffer {
        Some(last) => on_pes(&last),
        None => Ok(()),
    }
}
