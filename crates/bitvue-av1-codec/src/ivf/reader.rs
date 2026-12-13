//! Reading IVF packets one at a time, and why a packet list ended early.

use std::io::Read as _;

use super::temporal_id::extract_temporal_id_from_frame;
use super::{IvfFrame, IVF_FRAME_HEADER_SIZE, IVF_MAX_FRAME_COUNT, IVF_MAX_FRAME_SIZE};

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

/// Reads IVF packets one at a time from a byte stream positioned at the first packet (#939).
///
/// Every read is made whole: a reader may return fewer bytes than asked (a `BufReader` at the
/// end of its buffer, a pipe, a 1-byte-per-call reader) and only a read of 0 bytes is the end of
/// the data. The end between two packets is the clean end; a stream that ends inside a packet,
/// a garbage packet size or the packet count limit ends the list with an [`IvfTruncation`], the
/// same one [`parse_ivf_packets`](super::parse_ivf_packets) reports for the same bytes. A read error other than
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
