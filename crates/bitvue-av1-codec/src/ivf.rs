//! IVF container parser
//!
//! IVF is a simple container format used for storing AV1 test vectors.
//! Structure:
//! - 32-byte header
//! - Frame entries: 4-byte size + 8-byte timestamp + frame data

use crate::bitreader::BitReader;
use crate::leb128::decode_uleb128;
use crate::obu::parse_obu_header;
use bitvue_engine::BitvueError;
use std::io::Read as _;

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

/// IVF frame entry
#[derive(Debug, Clone)]
pub struct IvfFrame {
    /// Frame size in bytes
    pub size: u32,
    /// Presentation timestamp
    pub timestamp: u64,
    /// Frame data (raw OBU bytes)
    pub data: Vec<u8>,
    /// Temporal layer ID (from frame header OBU)
    pub temporal_id: u8,
}

impl IvfFrame {
    /// Creates a new IvfFrameBuilder for constructing IvfFrame instances
    pub fn builder() -> IvfFrameBuilder {
        IvfFrameBuilder::default()
    }

    /// Get timestamp as TimestampPts for type-safe access
    ///
    /// Provides validation and type safety for timestamp operations.
    /// Returns an error if timestamp is negative (shouldn't happen with u64).
    #[inline]
    pub fn timestamp_pts(&self) -> Result<crate::TimestampPts, BitvueError> {
        // u64 should always be non-negative, but we validate anyway
        crate::TimestampPts::new(self.timestamp as i64)
    }
}

/// Builder for constructing IvfFrame instances
///
/// # Example
///
/// ```
/// use bitvue_av1_codec::ivf::IvfFrame;
///
/// let frame = IvfFrame::builder()
///     .size(1024)
///     .timestamp(0)
///     .data(vec![0x00, 0x00, 0x01])
///     .temporal_id(0)
///     .build()
///     .expect("required fields not set");
/// ```
#[derive(Debug, Default)]
pub struct IvfFrameBuilder {
    size: Option<u32>,
    timestamp: Option<u64>,
    data: Option<Vec<u8>>,
    temporal_id: Option<u8>,
}

impl IvfFrameBuilder {
    /// Set the frame size
    pub fn size(mut self, value: u32) -> Self {
        self.size = Some(value);
        self
    }

    /// Set the timestamp
    ///
    /// Note: Timestamps must be non-negative per media specification.
    /// For type-safe timestamp handling, consider using timestamp_pts() instead.
    pub fn timestamp(mut self, value: u64) -> Self {
        self.timestamp = Some(value);
        self
    }

    /// Set the timestamp from TimestampPts for type safety
    ///
    /// Provides validation that timestamp is non-negative.
    /// This is the preferred method for setting timestamps.
    pub fn timestamp_pts(mut self, pts: crate::TimestampPts) -> Self {
        self.timestamp = Some(pts.value() as u64);
        self
    }

    /// Set the frame data
    pub fn data(mut self, value: Vec<u8>) -> Self {
        self.data = Some(value);
        self
    }

    /// Set the temporal ID
    pub fn temporal_id(mut self, value: u8) -> Self {
        self.temporal_id = Some(value);
        self
    }

    /// Build the IvfFrame
    ///
    /// Returns an error if required fields (size, timestamp, temporal_id) are not set.
    pub fn build(self) -> Result<IvfFrame, BitvueError> {
        Ok(IvfFrame {
            size: self.size.ok_or_else(|| {
                BitvueError::InvalidData("IvfFrame: size is required".to_string())
            })?,
            timestamp: self.timestamp.ok_or_else(|| {
                BitvueError::InvalidData("IvfFrame: timestamp is required".to_string())
            })?,
            data: self.data.unwrap_or_default(),
            temporal_id: self.temporal_id.ok_or_else(|| {
                BitvueError::InvalidData("IvfFrame: temporal_id is required".to_string())
            })?,
        })
    }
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

/// Why an IVF packet list ended before the end of the data. The packets before the cut are
/// kept; the cut and everything after it are not (#928).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IvfTruncation {
    /// 1 to 11 bytes follow the last packet: not a whole 12-byte packet header.
    PartialFrameHeader {
        /// Index the packet would have had.
        index: usize,
        /// File offset of the partial header.
        offset: usize,
        /// Bytes present (less than 12).
        available: usize,
    },
    /// A packet's payload runs past the end of the data (the dav1d CLI's "Failed to read frame
    /// data").
    PayloadCutShort {
        /// Index of the cut packet.
        index: usize,
        /// File offset of its 12-byte header.
        offset: usize,
        /// Payload size its header declares.
        declared: u32,
        /// Payload bytes present.
        available: usize,
    },
    /// A packet declares more than [`IVF_MAX_FRAME_SIZE`] bytes: a garbage size field, nothing
    /// after it can be framed.
    OversizedFrame {
        /// Index of the packet.
        index: usize,
        /// File offset of its 12-byte header.
        offset: usize,
        /// Payload size its header declares.
        declared: u32,
    },
    /// [`IVF_MAX_FRAME_COUNT`] packets were read and data is left.
    FrameCountLimit {
        /// File offset of the first packet not read.
        offset: usize,
    },
}

impl IvfTruncation {
    /// Index of the packet that was not read: the cut one, or the first past the count limit.
    pub fn packet_index(&self) -> usize {
        match *self {
            Self::PartialFrameHeader { index, .. }
            | Self::PayloadCutShort { index, .. }
            | Self::OversizedFrame { index, .. } => index,
            Self::FrameCountLimit { .. } => IVF_MAX_FRAME_COUNT,
        }
    }

    /// File offset where the unused bytes start.
    pub fn offset(&self) -> usize {
        match *self {
            Self::PartialFrameHeader { offset, .. }
            | Self::PayloadCutShort { offset, .. }
            | Self::OversizedFrame { offset, .. }
            | Self::FrameCountLimit { offset } => offset,
        }
    }
}

impl std::fmt::Display for IvfTruncation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match *self {
            Self::PartialFrameHeader {
                index,
                offset,
                available,
            } => write!(
                f,
                "IVF packet {index} at byte {offset}: {available} of the 12 header bytes, \
                 packet dropped"
            ),
            Self::PayloadCutShort {
                index,
                offset,
                declared,
                available,
            } => write!(
                f,
                "IVF packet {index} at byte {offset}: {available} of {declared} payload bytes, \
                 packet dropped"
            ),
            Self::OversizedFrame {
                index,
                offset,
                declared,
            } => write!(
                f,
                "IVF packet {index} at byte {offset}: size {declared} exceeds the maximum \
                 {IVF_MAX_FRAME_SIZE}, the rest of the file is dropped"
            ),
            Self::FrameCountLimit { offset } => write!(
                f,
                "IVF packet limit {IVF_MAX_FRAME_COUNT} reached at byte {offset}, the rest of \
                 the file is dropped"
            ),
        }
    }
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

/// Reads IVF packets one at a time from a byte stream positioned at the first packet (#939).
///
/// Every read is made whole: a reader may return fewer bytes than asked (a `BufReader` at the
/// end of its buffer, a pipe, a 1-byte-per-call reader) and only a read of 0 bytes is the end of
/// the data. The end between two packets is the clean end; a stream that ends inside a packet,
/// a garbage packet size or the packet count limit ends the list with an [`IvfTruncation`], the
/// same one [`parse_ivf_packets`] reports for the same bytes. A read error other than
/// `Interrupted` (which is retried) is returned as is.
///
/// A packet of size 0 is a whole packet (its 12-byte header is complete, nothing is cut): it is
/// returned with no data and the packets after it are read, as FFmpeg's IVF demuxer does. The
/// dav1d CLI instead stops there with "Failed to read frame data", because its `fread(ptr, 0, 1)`
/// reports 0 items read, not because the size is invalid.
pub struct IvfPacketReader<R> {
    reader: R,
    /// File offset of the next packet.
    offset: usize,
    /// Packets returned so far.
    index: usize,
    /// Set once the end (clean or not) was reached.
    done: bool,
    truncation: Option<IvfTruncation>,
}

impl<R: std::io::Read> IvfPacketReader<R> {
    /// `offset` is the file offset `reader` starts at (the IVF header's `header_size`), only used
    /// to report where a cut is.
    pub fn new(reader: R, offset: usize) -> Self {
        Self {
            reader,
            offset,
            index: 0,
            done: false,
            truncation: None,
        }
    }

    /// The next whole packet, or `None` at the end of the packets (see
    /// [`Self::truncation`] for why they ended).
    pub fn next_packet(&mut self) -> std::io::Result<Option<IvfFrame>> {
        if self.done {
            return Ok(None);
        }
        let mut frame_header = [0u8; IVF_FRAME_HEADER_SIZE];
        let got = read_full(&mut self.reader, &mut frame_header)?;
        let (index, offset) = (self.index, self.offset);
        let cut = if got == 0 {
            None
        } else if index >= IVF_MAX_FRAME_COUNT {
            Some(IvfTruncation::FrameCountLimit { offset })
        } else if got < IVF_FRAME_HEADER_SIZE {
            Some(IvfTruncation::PartialFrameHeader {
                index,
                offset,
                available: got,
            })
        } else {
            let (size_bytes, timestamp_bytes) = frame_header.split_at(4);
            let frame_size = u32::from_le_bytes(size_bytes.try_into().expect("4 bytes"));
            let timestamp = u64::from_le_bytes(timestamp_bytes.try_into().expect("8 bytes"));
            // SECURITY: a size above the limit is not allocated or framed.
            if frame_size as usize > IVF_MAX_FRAME_SIZE {
                Some(IvfTruncation::OversizedFrame {
                    index,
                    offset,
                    declared: frame_size,
                })
            } else {
                // Grows with what arrives, so a cut file never allocates its declared size.
                let mut data = Vec::new();
                std::io::Read::take(&mut self.reader, u64::from(frame_size))
                    .read_to_end(&mut data)?;
                if data.len() < frame_size as usize {
                    Some(IvfTruncation::PayloadCutShort {
                        index,
                        offset,
                        declared: frame_size,
                        available: data.len(),
                    })
                } else {
                    self.index += 1;
                    self.offset += IVF_FRAME_HEADER_SIZE + data.len();
                    return Ok(Some(IvfFrame {
                        size: frame_size,
                        timestamp,
                        temporal_id: extract_temporal_id_from_frame(&data).unwrap_or(0),
                        data,
                    }));
                }
            }
        };
        self.done = true;
        self.truncation = cut;
        Ok(None)
    }

    /// Why the packets ended before the data did; `None` while reading and after a clean end.
    pub fn truncation(&self) -> Option<&IvfTruncation> {
        self.truncation.as_ref()
    }

    pub fn into_truncation(self) -> Option<IvfTruncation> {
        self.truncation
    }
}

/// Fills as much of `buf` as the data holds: reads until it is full or a read returns 0 bytes,
/// retrying `Interrupted`. Returns the bytes read.
fn read_full<R: std::io::Read>(reader: &mut R, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut filled = 0;
    while filled < buf.len() {
        match reader.read(&mut buf[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(filled)
}

/// Extract temporal_id from frame data: the id in the extension of the first Frame or Frame Header
/// OBU, walking the OBUs of the temporal unit (a real one starts with a temporal delimiter, and
/// often a sequence header, before the frame). `None` when there is no such OBU or the walk cannot
/// continue (malformed header, missing or oversized size field).
fn extract_temporal_id_from_frame(frame_data: &[u8]) -> Option<u8> {
    use crate::obu::ObuType;

    let mut pos = 0usize;

    while pos < frame_data.len() {
        let rest = &frame_data[pos..];
        let obu_header = parse_obu_header(&mut BitReader::new(rest)).ok()?;

        // Look for frame header OBU (type 3) or frame OBU (type 6)
        if obu_header.obu_type == ObuType::FrameHeader || obu_header.obu_type == ObuType::Frame {
            return Some(obu_header.temporal_id);
        }

        // Without a size field the OBU runs to the end of the unit, so nothing follows it.
        if !obu_header.has_size {
            break;
        }
        // obu_size is LEB128 and counts the bytes after itself.
        let (obu_size, size_len) = decode_uleb128(rest.get(obu_header.header_size..)?).ok()?;
        pos = pos
            .checked_add(obu_header.header_size)?
            .checked_add(size_len)?
            .checked_add(usize::try_from(obu_size).ok()?)?;
    }

    None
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
mod tests {
    use super::*;

    #[test]
    fn test_is_ivf() {
        let ivf_data = b"DKIF\x00\x00\x20\x00AV01";
        assert!(is_ivf(ivf_data));
        assert!(!is_ivf(b"notivf"));
    }

    #[test]
    fn test_is_av1_ivf() {
        let mut data = vec![0u8; 32];
        data[0..4].copy_from_slice(b"DKIF");
        data[8..12].copy_from_slice(b"AV01");
        assert!(is_av1_ivf(&data));

        data[8..12].copy_from_slice(b"VP90");
        assert!(!is_av1_ivf(&data));
    }

    #[test]
    fn test_parse_ivf_header() {
        let mut data = vec![0u8; 32];
        data[0..4].copy_from_slice(b"DKIF");
        data[4..6].copy_from_slice(&0u16.to_le_bytes()); // version
        data[6..8].copy_from_slice(&32u16.to_le_bytes()); // header size
        data[8..12].copy_from_slice(b"AV01");
        data[12..14].copy_from_slice(&1920u16.to_le_bytes()); // width
        data[14..16].copy_from_slice(&1080u16.to_le_bytes()); // height
        data[16..20].copy_from_slice(&1u32.to_le_bytes()); // framerate_den
        data[20..24].copy_from_slice(&30u32.to_le_bytes()); // framerate_num
        data[24..28].copy_from_slice(&100u32.to_le_bytes()); // frame_count

        let header = parse_ivf_header(&data).unwrap();
        assert_eq!(&header.signature, b"DKIF");
        assert_eq!(header.version, 0);
        assert_eq!(header.header_size, 32);
        assert_eq!(&header.fourcc, b"AV01");
        assert_eq!(header.width, 1920);
        assert_eq!(header.height, 1080);
        assert_eq!(header.framerate_den, 1);
        assert_eq!(header.framerate_num, 30);
        assert_eq!(header.frame_count, 100);
    }

    #[test]
    fn test_parse_ivf_frames() {
        let mut data = vec![0u8; 32];
        data[0..4].copy_from_slice(b"DKIF");
        data[6..8].copy_from_slice(&32u16.to_le_bytes()); // header size
        data[8..12].copy_from_slice(b"AV01");

        // Add a frame: 4-byte size + 8-byte timestamp + data
        let frame_data = vec![0x12, 0x00, 0x0a, 0x0b]; // OBU header bytes
        data.extend(&(frame_data.len() as u32).to_le_bytes());
        data.extend(&0u64.to_le_bytes());
        data.extend(&frame_data);

        let (_header, frames) = parse_ivf_frames(&data).unwrap();
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].size, 4);
        assert_eq!(frames[0].data, frame_data);
    }

    fn header_bytes(header_size: u16) -> Vec<u8> {
        let mut data = vec![0u8; 32];
        data[0..4].copy_from_slice(b"DKIF");
        data[4..6].copy_from_slice(&1u16.to_le_bytes());
        data[6..8].copy_from_slice(&header_size.to_le_bytes());
        data[8..12].copy_from_slice(b"AV01");
        data[12..14].copy_from_slice(&640u16.to_le_bytes());
        data[14..16].copy_from_slice(&360u16.to_le_bytes());
        data[16..20].copy_from_slice(&1001u32.to_le_bytes());
        data[20..24].copy_from_slice(&30000u32.to_le_bytes());
        data[24..28].copy_from_slice(&7u32.to_le_bytes());
        data
    }

    fn push_frame(data: &mut Vec<u8>, size_field: u32, timestamp: u64, payload: &[u8]) {
        data.extend(size_field.to_le_bytes());
        data.extend(timestamp.to_le_bytes());
        data.extend(payload);
    }

    /// Header + three frames of 3, 0 and 5 bytes with timestamps 10, 20, 30.
    fn three_frames() -> Vec<u8> {
        let mut data = header_bytes(32);
        push_frame(&mut data, 3, 10, &[1, 2, 3]);
        push_frame(&mut data, 0, 20, &[]);
        push_frame(&mut data, 5, 30, &[4, 5, 6, 7, 8]);
        data
    }

    fn is_invalid_data<T: std::fmt::Debug>(result: Result<T, BitvueError>) -> bool {
        matches!(result, Err(BitvueError::InvalidData(_)))
    }

    #[test]
    fn every_header_field_is_read_from_its_own_offset() {
        let mut data = header_bytes(32);
        data.extend([0xee; 9]); // bytes after the 32-byte header are not part of it
        let header = parse_ivf_header(&data).unwrap();
        assert_eq!(&header.signature, b"DKIF");
        assert_eq!(header.version, 1);
        assert_eq!(header.header_size, 32);
        assert_eq!(&header.fourcc, b"AV01");
        assert_eq!((header.width, header.height), (640, 360));
        assert_eq!(header.framerate_den, 1001);
        assert_eq!(header.framerate_num, 30000);
        assert_eq!(header.frame_count, 7);
    }

    #[test]
    fn header_fields_keep_their_maximum_values() {
        let mut data = header_bytes(0xffff);
        data[12..16].copy_from_slice(&[0xff; 4]);
        data[16..28].copy_from_slice(&[0xff; 12]);
        let header = parse_ivf_header(&data).unwrap();
        assert_eq!(header.header_size, u16::MAX);
        assert_eq!((header.width, header.height), (u16::MAX, u16::MAX));
        assert_eq!(header.framerate_den, u32::MAX);
        assert_eq!(header.framerate_num, u32::MAX);
        assert_eq!(header.frame_count, u32::MAX);
    }

    #[test]
    fn every_truncation_of_the_header_reports_how_much_was_needed() {
        let data = header_bytes(32);
        for len in 0..32 {
            match parse_ivf_header(&data[..len]) {
                Err(BitvueError::InsufficientData { needed, available }) => {
                    assert_eq!((needed, available), (32, len), "prefix {len}");
                }
                other => panic!("prefix {len}: {other:?}"),
            }
        }
        assert!(parse_ivf_header(&data).is_ok());
    }

    #[test]
    fn a_flipped_bit_in_the_signature_is_rejected() {
        for byte in 0..4 {
            for bit in 0..8 {
                let mut data = header_bytes(32);
                data[byte] ^= 1 << bit;
                assert!(
                    is_invalid_data(parse_ivf_header(&data)),
                    "byte {byte} bit {bit}"
                );
                assert!(
                    is_invalid_data(parse_ivf_frames(&data)),
                    "frames {byte}/{bit}"
                );
            }
        }
        // Lowercase is not a signature either.
        let mut data = header_bytes(32);
        data[0..4].copy_from_slice(b"dkif");
        assert!(is_invalid_data(parse_ivf_header(&data)));
    }

    #[test]
    fn frames_are_returned_in_order_with_their_size_timestamp_and_data() {
        let (header, frames) = parse_ivf_frames(&three_frames()).unwrap();
        assert_eq!(header.frame_count, 7); // taken from the header, not checked against the frames
        assert_eq!(frames.len(), 3);
        assert_eq!((frames[0].size, frames[0].timestamp), (3, 10));
        assert_eq!(frames[0].data, vec![1, 2, 3]);
        assert_eq!((frames[1].size, frames[1].timestamp), (0, 20));
        assert!(frames[1].data.is_empty());
        assert_eq!((frames[2].size, frames[2].timestamp), (5, 30));
        assert_eq!(frames[2].data, vec![4, 5, 6, 7, 8]);
    }

    #[test]
    fn a_header_without_frames_gives_an_empty_list() {
        let (_, frames) = parse_ivf_frames(&header_bytes(32)).unwrap();
        assert!(frames.is_empty());
    }

    #[test]
    fn frames_start_where_the_header_size_field_says() {
        let mut data = header_bytes(40);
        data.extend([0xaa; 8]); // 8 extra header bytes
        push_frame(&mut data, 2, 99, &[9, 8]);
        let (header, frames) = parse_ivf_frames(&data).unwrap();
        assert_eq!(header.header_size, 40);
        assert_eq!(frames.len(), 1);
        assert_eq!(
            (frames[0].timestamp, &frames[0].data[..]),
            (99, &[9u8, 8][..])
        );
        // A header size that points past the end of the data leaves nothing to read.
        let (_, frames) = parse_ivf_frames(&header_bytes(1000)).unwrap();
        assert!(frames.is_empty());
        let (_, frames) = parse_ivf_frames(&header_bytes(u16::MAX)).unwrap();
        assert!(frames.is_empty());
    }

    /// Packets and truncation of `data`, which must have a valid file header.
    fn packets(data: &[u8]) -> (Vec<IvfFrame>, Option<IvfTruncation>) {
        let p = parse_ivf_packets(data).unwrap();
        (p.frames, p.truncation)
    }

    #[test]
    fn a_partial_frame_header_at_the_end_is_dropped_and_reported() {
        let complete = three_frames();
        assert_eq!(packets(&complete).1, None, "a whole file reports nothing");
        for extra in 1..IVF_FRAME_HEADER_SIZE {
            let mut data = complete.clone();
            data.extend(vec![0x55; extra]);
            let (frames, cut) = packets(&data);
            assert_eq!(frames.len(), 3, "{extra} trailing bytes");
            assert_eq!(
                cut,
                Some(IvfTruncation::PartialFrameHeader {
                    index: 3,
                    offset: complete.len(),
                    available: extra
                }),
                "{extra} trailing bytes"
            );
            let cut = cut.unwrap();
            assert_eq!(cut.offset(), complete.len());
            assert_eq!(cut.packet_index(), 3);
            assert_eq!(
                cut.to_string(),
                format!("IVF packet 3 at byte 76: {extra} of the 12 header bytes, packet dropped")
            );
        }
    }

    #[test]
    fn a_frame_whose_data_is_cut_short_ends_the_list_and_keeps_the_earlier_frames() {
        let mut data = header_bytes(32);
        push_frame(&mut data, 2, 1, &[1, 2]);
        push_frame(&mut data, 4, 2, &[1, 2, 3]); // one byte missing
        let (frames, cut) = packets(&data);
        assert_eq!(frames.len(), 1);
        assert_eq!(
            cut,
            Some(IvfTruncation::PayloadCutShort {
                index: 1,
                offset: 32 + 12 + 2,
                declared: 4,
                available: 3
            })
        );
        assert_eq!(cut.as_ref().unwrap().offset(), 46);
        assert_eq!(cut.as_ref().unwrap().packet_index(), 1);
        assert_eq!(
            cut.unwrap().to_string(),
            "IVF packet 1 at byte 46: 3 of 4 payload bytes, packet dropped"
        );
        // With the byte present it is complete (boundary: data ends exactly at the frame end).
        data.push(4);
        let (frames, cut) = packets(&data);
        assert_eq!(frames.len(), 2);
        assert_eq!(cut, None);
        assert_eq!(frames[1].data, vec![1, 2, 3, 4]);
    }

    /// Error injection, truncation at every byte: the frames that are whole, and the cut named
    /// as a partial header (cut inside the 12 header bytes) or a short payload (after them).
    #[test]
    fn every_prefix_of_a_stream_returns_exactly_the_frames_that_are_complete() {
        let data = three_frames();
        let starts = [32usize, 32 + 12 + 3, 32 + 12 + 3 + 12];
        let ends = [32 + 12 + 3, 32 + 12 + 3 + 12, 32 + 12 + 3 + 12 + 12 + 5];
        for len in 32..=data.len() {
            let expected = ends.iter().filter(|&&end| end <= len).count();
            let (frames, cut) = packets(&data[..len]);
            assert_eq!(frames.len(), expected, "prefix {len}");
            assert_eq!(parse_ivf_frames(&data[..len]).unwrap().1.len(), expected);
            let want = match starts.get(expected) {
                Some(&start) if len > start && len < start + 12 => {
                    Some(IvfTruncation::PartialFrameHeader {
                        index: expected,
                        offset: start,
                        available: len - start,
                    })
                }
                Some(&start) if len >= start + 12 => Some(IvfTruncation::PayloadCutShort {
                    index: expected,
                    offset: start,
                    declared: frames_sizes()[expected],
                    available: len - start - 12,
                }),
                _ => None,
            };
            assert_eq!(cut, want, "prefix {len}");
        }
    }

    /// Payload sizes of [`three_frames`].
    fn frames_sizes() -> [u32; 3] {
        [3, 0, 5]
    }

    #[test]
    fn a_frame_size_above_the_limit_ends_the_list_and_the_limit_itself_does_not() {
        for size in [IVF_MAX_FRAME_SIZE as u32 + 1, u32::MAX, 0x8000_0000] {
            let mut data = header_bytes(32);
            push_frame(&mut data, size, 0, &[]);
            let (frames, cut) = packets(&data);
            assert!(frames.is_empty(), "size {size}");
            assert_eq!(
                cut,
                Some(IvfTruncation::OversizedFrame {
                    index: 0,
                    offset: 32,
                    declared: size
                })
            );
        }
        // Exactly the limit is allowed; the data is simply not there, so the list ends.
        let mut data = header_bytes(32);
        push_frame(&mut data, IVF_MAX_FRAME_SIZE as u32, 0, &[1, 2, 3]);
        let (frames, cut) = packets(&data);
        assert!(frames.is_empty());
        assert_eq!(
            cut,
            Some(IvfTruncation::PayloadCutShort {
                index: 0,
                offset: 32,
                declared: IVF_MAX_FRAME_SIZE as u32,
                available: 3
            })
        );
    }

    /// #928: a garbage size after good packets used to fail the whole parse ("IVF parse error");
    /// the packets before it are kept, as the dav1d CLI decodes them.
    #[test]
    fn an_oversized_frame_after_good_ones_keeps_them() {
        let good = three_frames();
        let mut data = good.clone();
        push_frame(&mut data, u32::MAX, 0, &[]);
        data.extend([0xAB; 40]); // bytes after the garbage size are not framed
        let (frames, cut) = packets(&data);
        assert_eq!(frames.len(), 3);
        assert_eq!(
            cut,
            Some(IvfTruncation::OversizedFrame {
                index: 3,
                offset: good.len(),
                declared: u32::MAX
            })
        );
        assert!(cut
            .unwrap()
            .to_string()
            .starts_with("IVF packet 3 at byte 76: size 4294967295 exceeds the maximum"));
        assert_eq!(
            extract_obu_data(&data).unwrap(),
            extract_obu_data(&good).unwrap()
        );
    }

    /// #928 on the two fuzz clips whose last packet size is garbage (124 MB and 3.8 GB, past the
    /// limit): the packets before it are listed (9 and 1, as the dav1d 1.5.5 CLI reads them)
    /// instead of an "IVF parse error".
    #[test]
    fn the_fuzz_clips_with_a_garbage_last_size_keep_their_earlier_packets() {
        for (clip, kept, offset, declared) in [
            (
                &include_bytes!("../../../test_data/av1_fuzz_dav1d_pending_data.ivf")[..],
                9,
                15_376,
                129_639_883u32,
            ),
            (
                &include_bytes!("../../../test_data/av1_fuzz_dav1d_oversized_picture.ivf")[..],
                1,
                5_596,
                3_829_068_607,
            ),
        ] {
            let p = parse_ivf_packets(clip).unwrap();
            assert_eq!(p.frames.len(), kept);
            assert_eq!(
                p.truncation,
                Some(IvfTruncation::OversizedFrame {
                    index: kept,
                    offset,
                    declared
                })
            );
            let end: usize = 32 + p.frames.iter().map(|f| 12 + f.data.len()).sum::<usize>();
            assert_eq!(end, offset);
            assert_eq!(p.truncation.as_ref().unwrap().offset(), offset);
            assert_eq!(p.truncation.unwrap().packet_index(), kept);
        }
    }

    /// A real clip cut inside its last payload, and the same clip with a garbage size appended:
    /// 249 and 250 of its 250 packets, byte for byte the same as the whole clip's.
    #[test]
    fn a_real_clip_cut_or_with_garbage_keeps_every_whole_packet() {
        const CLIP: &[u8] = include_bytes!("../../../test_data/av1_test.ivf");
        let whole = parse_ivf_packets(CLIP).unwrap();
        assert_eq!((whole.frames.len(), &whole.truncation), (250, &None));
        let last = whole.frames.last().unwrap();
        let last_at = CLIP.len() - 12 - last.data.len();

        let cut = parse_ivf_packets(&CLIP[..CLIP.len() - 1]).unwrap();
        assert_eq!(cut.frames.len(), 249);
        assert_eq!(
            cut.truncation,
            Some(IvfTruncation::PayloadCutShort {
                index: 249,
                offset: last_at,
                declared: last.size,
                available: last.data.len() - 1
            })
        );

        let mut garbage = CLIP.to_vec();
        garbage.extend(0xFFFF_FFF0u32.to_le_bytes());
        garbage.extend([0x5A; 30]);
        let g = parse_ivf_packets(&garbage).unwrap();
        assert_eq!(g.frames.len(), 250);
        assert!(matches!(
            g.truncation,
            Some(IvfTruncation::OversizedFrame { index: 250, .. })
        ));
        for (a, b) in g.frames.iter().zip(&whole.frames) {
            assert_eq!((&a.data, a.timestamp), (&b.data, b.timestamp));
        }
    }

    #[test]
    fn a_header_size_of_zero_makes_the_signature_the_first_frame_size() {
        // "DKIF" read as a little-endian frame size is far above the limit.
        let mut data = header_bytes(0);
        push_frame(&mut data, 1, 0, &[1]);
        let (frames, cut) = packets(&data);
        assert!(frames.is_empty());
        assert_eq!(
            cut,
            Some(IvfTruncation::OversizedFrame {
                index: 0,
                offset: 0,
                declared: u32::from_le_bytes(*b"DKIF")
            })
        );
    }

    #[test]
    fn the_public_limits_have_their_documented_values() {
        assert_eq!(IVF_HEADER_SIZE, 32);
        assert_eq!(IVF_FRAME_HEADER_SIZE, 12);
        assert_eq!(IVF_MAX_FRAME_SIZE, 104_857_600);
        assert_eq!(IVF_MAX_FRAME_COUNT, 1_000_000);
        // The frame size limit as a literal, independent of the constant.
        let mut data = header_bytes(32);
        push_frame(&mut data, 104_857_601, 0, &[]);
        assert!(matches!(
            packets(&data).1,
            Some(IvfTruncation::OversizedFrame { .. })
        ));
        let mut data = header_bytes(32);
        push_frame(&mut data, 104_857_600, 0, &[]);
        assert!(matches!(
            packets(&data).1,
            Some(IvfTruncation::PayloadCutShort { .. })
        ));
    }

    #[test]
    fn a_truncated_frame_ends_the_list_even_when_more_than_a_frame_header_of_bytes_remain() {
        // Declared 100 bytes, only 40 present: the leftovers must not be read as further frames.
        let mut data = header_bytes(32);
        push_frame(&mut data, 2, 1, &[1, 2]);
        push_frame(&mut data, 100, 2, &[0; 40]);
        let (frames, cut) = packets(&data);
        assert_eq!(frames.len(), 1);
        assert_eq!(
            cut,
            Some(IvfTruncation::PayloadCutShort {
                index: 1,
                offset: 46,
                declared: 100,
                available: 40
            })
        );
    }

    #[test]
    fn frames_without_a_frame_obu_report_temporal_id_0() {
        for frame in &parse_ivf_frames(&three_frames()).unwrap().1 {
            assert_eq!(frame.temporal_id, 0);
        }
        // A temporal delimiter followed by nothing that identifies a frame.
        let mut data = header_bytes(32);
        push_frame(&mut data, 2, 0, &[0x12, 0x00]);
        assert_eq!(parse_ivf_frames(&data).unwrap().1[0].temporal_id, 0);
    }

    #[test]
    fn the_frame_count_is_capped_at_the_maximum() {
        let mut data = header_bytes(32);
        data.reserve((IVF_MAX_FRAME_COUNT + 1) * IVF_FRAME_HEADER_SIZE);
        for ts in 0..=IVF_MAX_FRAME_COUNT as u64 {
            push_frame(&mut data, 0, ts, &[]);
        }
        let (frames, cut) = packets(&data);
        assert_eq!(frames.len(), IVF_MAX_FRAME_COUNT);
        assert_eq!(
            frames[IVF_MAX_FRAME_COUNT - 1].timestamp,
            IVF_MAX_FRAME_COUNT as u64 - 1
        );
        let limit_at = 32 + IVF_MAX_FRAME_COUNT * IVF_FRAME_HEADER_SIZE;
        assert_eq!(
            cut,
            Some(IvfTruncation::FrameCountLimit { offset: limit_at })
        );
        assert_eq!(cut.as_ref().unwrap().offset(), limit_at);
        assert_eq!(cut.as_ref().unwrap().packet_index(), IVF_MAX_FRAME_COUNT);
        assert!(cut
            .unwrap()
            .to_string()
            .starts_with("IVF packet limit 1000000 reached at byte"));
        // Exactly the limit, nothing after it: nothing was dropped.
        drop(frames);
        data.truncate(limit_at);
        let (frames, cut) = packets(&data);
        assert_eq!((frames.len(), cut), (IVF_MAX_FRAME_COUNT, None));
    }

    #[test]
    fn corrupting_any_byte_of_a_stream_never_panics() {
        let base = three_frames();
        for pos in 0..base.len() {
            for value in [0x00u8, 0x01, 0x7f, 0x80, 0xff] {
                let mut data = base.clone();
                data[pos] = value;
                let _ = parse_ivf_frames(&data);
                let _ = extract_obu_data(&data);
            }
        }
        let mut state = 0x9e37_79b9_7f4a_7c15u64;
        for _ in 0..3000 {
            let len = {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                (state % 200) as usize
            };
            let mut data = vec![0u8; len];
            for byte in &mut data {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                *byte = state as u8;
            }
            if len >= 4 && state.is_multiple_of(2) {
                data[0..4].copy_from_slice(b"DKIF");
            }
            let _ = parse_ivf_frames(&data);
        }
    }

    #[test]
    fn timestamps_keep_all_64_bits_and_only_non_negative_ones_convert_to_pts() {
        let mut data = header_bytes(32);
        push_frame(&mut data, 0, u64::MAX, &[]);
        push_frame(&mut data, 0, i64::MAX as u64, &[]);
        push_frame(&mut data, 0, 5, &[]);
        let (_, frames) = parse_ivf_frames(&data).unwrap();
        assert_eq!(frames[0].timestamp, u64::MAX);
        assert!(is_invalid_data(frames[0].timestamp_pts()));
        assert_eq!(frames[1].timestamp_pts().unwrap().value(), i64::MAX);
        assert_eq!(frames[2].timestamp_pts().unwrap().value(), 5);
    }

    /// An OBU header byte: type, extension flag, has_size flag.
    fn obu_header_byte(obu_type: u8, extension: bool, has_size: bool) -> u8 {
        (obu_type << 3) | ((extension as u8) << 2) | ((has_size as u8) << 1)
    }

    #[test]
    fn the_temporal_id_comes_from_a_leading_frame_or_frame_header_obu() {
        for obu_type in [3u8, 6] {
            let mut data = header_bytes(32);
            let payload = [obu_header_byte(obu_type, true, true), 3 << 5, 1, 0, 0, 0];
            push_frame(&mut data, payload.len() as u32, 0, &payload);
            let (_, frames) = parse_ivf_frames(&data).unwrap();
            assert_eq!(frames[0].temporal_id, 3, "obu type {obu_type}");
        }
        // Without the extension byte there is no temporal id: 0.
        let mut data = header_bytes(32);
        let payload = [obu_header_byte(6, false, true), 1, 0, 0, 0, 0];
        push_frame(&mut data, payload.len() as u32, 0, &payload);
        let (_, frames) = parse_ivf_frames(&data).unwrap();
        assert_eq!(frames[0].temporal_id, 0);
    }

    /// Temporal id of one frame whose bytes are `payload`.
    fn temporal_id_of(payload: &[u8]) -> u8 {
        let mut data = header_bytes(32);
        push_frame(&mut data, payload.len() as u32, 0, payload);
        parse_ivf_frames(&data).unwrap().1[0].temporal_id
    }

    /// #225: real temporal units start with a temporal delimiter (and often a sequence header);
    /// the id must be read from the Frame OBU behind them.
    #[test]
    fn the_temporal_id_is_found_behind_a_delimiter_and_a_sequence_header() {
        // temporal delimiter, then a Frame OBU with extension (temporal_id 2)
        assert_eq!(temporal_id_of(&[0x12, 0x00, 0x36, 0x40, 0x01, 0x00]), 2);
        // sequence header (1 byte payload), then the Frame OBU
        assert_eq!(
            temporal_id_of(&[0x0A, 0x01, 0xAA, 0x36, 0x40, 0x01, 0x00]),
            2
        );
        // all three
        assert_eq!(
            temporal_id_of(&[0x12, 0x00, 0x0A, 0x01, 0xAA, 0x36, 0x40, 0x01, 0x00]),
            2
        );
        // a frame header OBU instead of a frame OBU
        assert_eq!(temporal_id_of(&[0x12, 0x00, 0x1E, 0x60, 0x00]), 3);
    }

    #[test]
    fn obu_sizes_are_leb128_not_u16() {
        // Sequence header whose size 200 is the two LEB128 bytes C8 01 (read as a u16 that is
        // 0x01C8 = 456), then a Frame OBU with temporal_id 5.
        let mut payload = vec![0x0A, 0xC8, 0x01];
        payload.extend(vec![0u8; 200]);
        payload.extend([0x36, 5 << 5, 0x01, 0x00]);
        assert_eq!(temporal_id_of(&payload), 5);
        // a zero-length padding OBU (type 15) between delimiter and frame
        assert_eq!(
            temporal_id_of(&[0x12, 0x00, 0x7A, 0x00, 0x36, 0x20, 0x01, 0x00]),
            1
        );
    }

    #[test]
    fn a_malformed_obu_walk_gives_temporal_id_0_instead_of_panicking() {
        // size field runs past the end
        assert_eq!(temporal_id_of(&[0x12, 0x00, 0x0A, 0x64, 0x01]), 0);
        // truncated LEB128 size (continuation bit set on the last byte)
        assert_eq!(temporal_id_of(&[0x12, 0x00, 0x0A, 0x80]), 0);
        // size so large that adding it to the position would overflow
        assert_eq!(
            temporal_id_of(&[0x0A, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x7F, 0x36, 0x40]),
            0
        );
        // an OBU without a size field runs to the end: nothing can follow it
        assert_eq!(temporal_id_of(&[0x08, 0x36, 0x40, 0x01, 0x00]), 0);
        // forbidden bit set
        assert_eq!(temporal_id_of(&[0x80, 0x00]), 0);
        // header byte only, extension byte missing
        assert_eq!(temporal_id_of(&[0x12]), 0);
    }

    /// Every frame of a real clip is found by the walk (it used to give `None` behind the leading
    /// temporal delimiter); the clip has no extensions, so the id is 0.
    #[test]
    fn the_walk_finds_the_frame_obu_of_every_frame_of_a_real_clip() {
        const CLIP: &[u8] = include_bytes!("../../../test_data/av1_test.ivf");
        let (_, frames) = parse_ivf_frames(CLIP).unwrap();
        assert_eq!(frames.len(), 250);
        for (i, frame) in frames.iter().enumerate() {
            assert_eq!(
                extract_temporal_id_from_frame(&frame.data),
                Some(0),
                "frame {i} has no Frame OBU found"
            );
        }
    }

    #[test]
    fn extracted_obu_data_is_the_frame_payloads_back_to_back() {
        assert_eq!(
            extract_obu_data(&three_frames()).unwrap(),
            vec![1, 2, 3, 4, 5, 6, 7, 8]
        );
        assert!(extract_obu_data(&header_bytes(32)).unwrap().is_empty());
        assert!(matches!(
            extract_obu_data(b"DKIF"),
            Err(BitvueError::InsufficientData { .. })
        ));
        let mut bad = header_bytes(32);
        bad[0] = b'X';
        assert!(is_invalid_data(extract_obu_data(&bad)));
    }

    #[test]
    fn the_container_checks_need_the_full_marker_and_the_exact_fourcc() {
        assert!(is_ivf(b"DKIF"));
        assert!(!is_ivf(b"DKI"));
        assert!(!is_ivf(b""));
        assert!(!is_ivf(b"dkif"));
        assert!(!is_ivf(b"XDKIF"));

        assert!(is_av1_ivf(b"DKIF\0\0\0\0AV01"));
        assert!(!is_av1_ivf(b"DKIF\0\0\0\0AV0")); // 11 bytes
        assert!(!is_av1_ivf(b"DKIF\0\0\0\0av01"));
        assert!(!is_av1_ivf(b"DKIF\0\0\0\0AV02"));
        assert!(!is_av1_ivf(b"DKIX\0\0\0\0AV01"));
        assert!(!is_av1_ivf(b"XKIF\0\0\0\0AV01"));
        assert!(!is_av1_ivf(b"DKIF"));
        // The FourCC must sit at offset 8.
        assert!(!is_av1_ivf(b"DKIFAV01\0\0\0\0"));
    }

    #[test]
    fn the_builder_requires_size_timestamp_and_temporal_id_and_defaults_the_data() {
        let all = || IvfFrame::builder().size(4).timestamp(9).temporal_id(2);
        let frame = all().build().unwrap();
        assert_eq!((frame.size, frame.timestamp, frame.temporal_id), (4, 9, 2));
        assert!(frame.data.is_empty());
        assert_eq!(all().data(vec![1, 2]).build().unwrap().data, vec![1, 2]);

        for (builder, field) in [
            (IvfFrame::builder().timestamp(9).temporal_id(2), "size"),
            (IvfFrame::builder().size(4).temporal_id(2), "timestamp"),
            (IvfFrame::builder().size(4).timestamp(9), "temporal_id"),
        ] {
            match builder.build() {
                Err(BitvueError::InvalidData(message)) => {
                    assert_eq!(message, format!("IvfFrame: {field} is required"));
                }
                other => panic!("{field}: {other:?}"),
            }
        }
    }

    #[test]
    fn the_builder_accepts_a_typed_timestamp() {
        let pts = crate::TimestampPts::new(1234).unwrap();
        let frame = IvfFrame::builder()
            .size(0)
            .timestamp_pts(pts)
            .temporal_id(0)
            .build()
            .unwrap();
        assert_eq!(frame.timestamp, 1234);
    }
}
