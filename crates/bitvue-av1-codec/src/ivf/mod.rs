//! IVF container parser
//!
//! IVF is a simple container format used for storing AV1 test vectors.
//! Structure:
//! - 32-byte header
//! - Frame entries: 4-byte size + 8-byte timestamp + frame data

mod frame;
mod reader;
mod temporal_id;

pub use frame::{IvfFrame, IvfFrameBuilder};
pub use reader::{IvfPacketReader, IvfTruncation};

use bitvue_engine::BitvueError;

/// IVF file header size in bytes
pub const IVF_HEADER_SIZE: usize = 32;

/// IVF frame header size in bytes (size + timestamp)
pub const IVF_FRAME_HEADER_SIZE: usize = 12;

/// Maximum valid IVF frame size (100 MB)
pub const IVF_MAX_FRAME_SIZE: usize = 100 * 1024 * 1024;

/// Maximum number of frames to prevent DoS through millions of tiny frames
pub const IVF_MAX_FRAME_COUNT: usize = 1_000_000;

/// IVF file header (32 bytes)
#[derive(Debug, Clone)]
pub struct IvfHeader {
    /// Signature: "DKIF"
    pub signature: [u8; 4],
    /// Version (should be 0)
    pub version: u16,
    /// Header size (should be 32)
    pub header_size: u16,
    /// FourCC (e.g., "AV01")
    pub fourcc: [u8; 4],
    /// Video width
    pub width: u16,
    /// Video height
    pub height: u16,
    /// Frame rate denominator
    pub framerate_den: u32,
    /// Frame rate numerator
    pub framerate_num: u32,
    /// Number of frames
    pub frame_count: u32,
}

/// Parse IVF header from data
pub fn parse_ivf_header(data: &[u8]) -> Result<IvfHeader, BitvueError> {
    let header: &[u8; 32] = data.first_chunk().ok_or(BitvueError::InsufficientData {
        needed: 32,
        available: data.len(),
    })?;

    let signature = [header[0], header[1], header[2], header[3]];
    if &signature != b"DKIF" {
        return Err(BitvueError::InvalidData(format!(
            "Invalid IVF signature: {:?}",
            signature
        )));
    }

    // Offsets are constants inside the 32-byte array, so none of these reads can fail.
    let u16_at = |at: usize| u16::from_le_bytes([header[at], header[at + 1]]);
    let u32_at = |at: usize| {
        u32::from_le_bytes([header[at], header[at + 1], header[at + 2], header[at + 3]])
    };

    Ok(IvfHeader {
        signature,
        version: u16_at(4),
        header_size: u16_at(6),
        fourcc: [header[8], header[9], header[10], header[11]],
        width: u16_at(12),
        height: u16_at(14),
        framerate_den: u32_at(16),
        framerate_num: u32_at(20),
        frame_count: u32_at(24),
    })
}

/// The packets of an IVF file and, if the list ended before the data did, why.
#[derive(Debug, Clone)]
pub struct IvfPackets {
    /// File header.
    pub header: IvfHeader,
    /// Every whole packet before the end or the cut, in file order.
    pub frames: Vec<IvfFrame>,
    /// Set when bytes after the last packet were not used.
    pub truncation: Option<IvfTruncation>,
}

/// Parse all frames from IVF data, ignoring a cut or garbage after the last whole packet. Use
/// [`parse_ivf_packets`] to learn about it.
pub fn parse_ivf_frames(data: &[u8]) -> Result<(IvfHeader, Vec<IvfFrame>), BitvueError> {
    let packets = parse_ivf_packets(data)?;
    Ok((packets.header, packets.frames))
}

/// Parse all frames from IVF data. Only a missing or foreign file header is an error. A packet
/// cut short, a packet size above [`IVF_MAX_FRAME_SIZE`] or the packet count limit ends the list
/// there, keeping every packet before it, and is returned as `truncation` (#928): the dav1d CLI
/// also decodes the packets before such a cut. The packets are read by [`IvfPacketReader`], the
/// same reader a streaming decode uses (#939), from the header's `header_size` on.
pub fn parse_ivf_packets(data: &[u8]) -> Result<IvfPackets, BitvueError> {
    let header = parse_ivf_header(data)?;
    let start = header.header_size as usize;
    let mut reader = IvfPacketReader::new(data.get(start..).unwrap_or_default(), start);
    let mut frames = Vec::new();
    while let Some(frame) = reader
        .next_packet()
        .expect("reading from a byte slice cannot fail")
    {
        frames.push(frame);
    }
    Ok(IvfPackets {
        header,
        frames,
        truncation: reader.into_truncation(),
    })
}

/// Extract raw OBU data from IVF file (concatenated frame data)
pub fn extract_obu_data(data: &[u8]) -> Result<Vec<u8>, BitvueError> {
    let (_, frames) = parse_ivf_frames(data)?;
    let mut obu_data = Vec::new();
    for frame in frames {
        obu_data.extend(frame.data);
    }
    Ok(obu_data)
}

/// Check if data is IVF format
pub fn is_ivf(data: &[u8]) -> bool {
    data.len() >= 4 && &data[0..4] == b"DKIF"
}

/// Check if data is AV1 in IVF
pub fn is_av1_ivf(data: &[u8]) -> bool {
    data.len() >= 12 && &data[0..4] == b"DKIF" && &data[8..12] == b"AV01"
}

#[cfg(test)]
mod tests;
