//! Transport packets: the 188-byte packet header, adaptation field and payload.

use bitvue_engine::{BitvueError, Result};

/// TS packet size (188 bytes standard)
pub(super) const TS_PACKET_SIZE: usize = 188;

/// Sync byte for TS packets
pub(super) const TS_SYNC_BYTE: u8 = 0x47;

/// TS packet header
#[derive(Debug, Clone)]
pub(super) struct TsPacket {
    /// Packet Identifier
    pub(super) pid: u16,
    /// Payload Unit Start Indicator
    pub(super) payload_unit_start: bool,
    /// Adaptation field control
    pub(super) _adaptation_field_control: u8,
    /// Continuity counter
    pub(super) _continuity_counter: u8,
    /// Payload data
    pub(super) payload: Vec<u8>,
}

/// Parse a single TS packet
pub(super) fn parse_ts_packet(data: &[u8]) -> Result<TsPacket> {
    if data.len() < 4 {
        return Err(BitvueError::InvalidData("TS packet too short".to_string()));
    }

    // Sync byte
    if data[0] != TS_SYNC_BYTE {
        return Err(BitvueError::InvalidData(format!(
            "Invalid sync byte: 0x{:02X}",
            data[0]
        )));
    }

    // Parse header (4 bytes)
    let byte1 = data[1];
    let byte2 = data[2];
    let byte3 = data[3];

    let payload_unit_start = (byte1 & 0x40) != 0;
    let pid = (((byte1 & 0x1F) as u16) << 8) | (byte2 as u16);
    let adaptation_field_control = (byte3 & 0x30) >> 4;
    let continuity_counter = byte3 & 0x0F;

    // Extract payload
    let mut payload_start: usize = 4;

    // Handle adaptation field
    if adaptation_field_control == 0x02 || adaptation_field_control == 0x03 {
        if data.len() < 5 {
            return Err(BitvueError::InvalidData(
                "Adaptation field length missing".to_string(),
            ));
        }
        let adaptation_length = data[4] as usize;

        // Validate adaptation_length doesn't exceed remaining data
        let remaining_data = data.len().saturating_sub(5);
        if adaptation_length > remaining_data {
            return Err(BitvueError::InvalidData(format!(
                "Adaptation field length {} exceeds remaining data {}",
                adaptation_length, remaining_data
            )));
        }

        // Use checked arithmetic to prevent overflow
        payload_start = match payload_start
            .checked_add(1)
            .and_then(|v| v.checked_add(adaptation_length))
        {
            Some(v) => v,
            None => {
                return Err(BitvueError::InvalidData(
                    "Payload start offset overflow".to_string(),
                ));
            }
        };
    }

    // Extract payload
    let payload = if adaptation_field_control == 0x01 || adaptation_field_control == 0x03 {
        if payload_start < data.len() {
            data[payload_start..].to_vec()
        } else {
            Vec::new()
        }
    } else {
        Vec::new()
    };

    Ok(TsPacket {
        pid,
        payload_unit_start,
        _adaptation_field_control: adaptation_field_control,
        _continuity_counter: continuity_counter,
        payload,
    })
}
