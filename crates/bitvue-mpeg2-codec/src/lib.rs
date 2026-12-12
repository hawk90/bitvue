//! MPEG-2 Video bitstream parser for bitvue.
//!
//! This crate provides parsing capabilities for MPEG-2 Video (ISO/IEC 13818-2)
//! bitstreams, extracting sequence headers, GOP headers, and picture data.
//!
//! # Features
//!
//! - Start code parsing
//! - Sequence header parsing
//! - Sequence extension parsing
//! - GOP (Group of Pictures) header parsing
//! - Picture header and coding extension parsing
//! - Slice header parsing
//!
//! # Example
//!
//! ```ignore
//! use bitvue_mpeg2_codec::{parse_mpeg2, Mpeg2Stream};
//!
//! let data: &[u8] = &[/* MPEG-2 bitstream data */];
//! let stream = parse_mpeg2(data)?;
//!
//! println!("Dimensions: {:?}", stream.dimensions());
//! println!("Frame count: {}", stream.pictures.len());
//! ```

pub mod bitreader;
pub mod error;
pub mod gop;
pub mod picture;
pub mod sequence;
pub mod slice;
pub mod start_code;

pub use bitreader::BitReader;
pub use error::{Mpeg2Error, Result};
pub use gop::GopHeader;
pub use picture::{PictureCodingExtension, PictureHeader, PictureType};
pub use sequence::{ChromaFormat, SequenceExtension, SequenceHeader};
pub use slice::{SliceContext, SliceHeader};
pub use start_code::{find_start_codes, StartCode, StartCodeType};

use serde::{Deserialize, Serialize};

/// Parsed MPEG-2 Video stream.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Mpeg2Stream {
    /// Sequence headers found in the stream.
    pub sequence_headers: Vec<ParsedSequence>,
    /// GOP headers.
    pub gop_headers: Vec<ParsedGop>,
    /// Pictures (frames).
    pub pictures: Vec<ParsedPicture>,
    /// All start codes with their byte offsets.
    pub start_codes: Vec<(usize, StartCode)>,
}

/// Parsed sequence with header and optional extension.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParsedSequence {
    /// Byte offset in stream.
    pub offset: usize,
    /// Sequence header.
    pub header: SequenceHeader,
    /// Sequence extension (for MPEG-2, not MPEG-1).
    pub extension: Option<SequenceExtension>,
    /// scalable_mode of a sequence_scalable_extension (§6.2.2.5), if one follows.
    pub scalable_mode: Option<u8>,
}

/// scalable_mode "data partitioning" (table 6-10).
pub const SCALABLE_MODE_DATA_PARTITIONING: u8 = 0;

impl ParsedSequence {
    /// horizontal_size / vertical_size with the sequence extension's size extensions (§6.3.5).
    pub fn dimensions(&self) -> (u32, u32) {
        let mut width = self.header.horizontal_size_value as u32;
        let mut height = self.header.vertical_size_value as u32;
        if let Some(ref ext) = self.extension {
            width |= (ext.horizontal_size_extension as u32) << 12;
            height |= (ext.vertical_size_extension as u32) << 12;
        }
        (width, height)
    }

    /// bit_rate in bit/s: (bit_rate_extension << 18 | bit_rate_value) * 400 (§6.3.3, §6.3.5).
    pub fn bit_rate(&self) -> u64 {
        let ext = self.extension.as_ref().map_or(0, |e| e.bit_rate_extension);
        (((ext as u64) << 18) | self.header.bit_rate_value as u64) * 400
    }

    /// What the slices of this sequence need to read their headers.
    pub fn slice_context(&self) -> SliceContext {
        SliceContext {
            vertical_size: self.dimensions().1,
            data_partitioning: self.scalable_mode == Some(SCALABLE_MODE_DATA_PARTITIONING),
        }
    }
}

/// Parsed GOP header.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParsedGop {
    /// Byte offset in stream.
    pub offset: usize,
    /// GOP header data.
    pub header: GopHeader,
}

/// Parsed picture with header and extension.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParsedPicture {
    /// Byte offset in stream.
    pub offset: usize,
    /// Picture header.
    pub header: PictureHeader,
    /// Picture coding extension (for MPEG-2).
    pub coding_extension: Option<PictureCodingExtension>,
    /// Temporal reference.
    pub temporal_reference: u16,
    /// Picture type.
    pub picture_type: PictureType,
    /// Slice headers for this picture.
    pub slices: Vec<ParsedSlice>,
}

/// Parsed slice header.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParsedSlice {
    /// Byte offset in stream.
    pub offset: usize,
    /// Slice vertical position (1-175 for SD, higher for HD).
    pub slice_vertical_position: u8,
    /// Slice header data.
    pub header: SliceHeader,
}

impl ParsedSlice {
    /// Macroblock row of the slice's first macroblock (§6.3.16):
    /// `(slice_vertical_position_extension << 7) + slice_vertical_position - 1`.
    pub fn mb_row(&self) -> u32 {
        let ext = self.header.slice_vertical_position_extension.unwrap_or(0) as u32;
        (ext << 7) + self.slice_vertical_position as u32 - 1
    }
}

impl Mpeg2Stream {
    /// Get video dimensions from the first sequence header.
    pub fn dimensions(&self) -> Option<(u32, u32)> {
        self.sequence_headers
            .first()
            .map(ParsedSequence::dimensions)
    }

    /// Frame rate of the first sequence; `None` when its frame_rate_code is forbidden (0) or
    /// reserved (9..=15, table 6-4).
    pub fn frame_rate(&self) -> Option<f64> {
        self.sequence_headers
            .first()
            .map(|seq| seq.header.frame_rate())
            .filter(|&r| r > 0.0)
    }

    /// Aspect ratio of the first sequence: the MPEG-2 aspect ratio (table 6-3) when it has a
    /// sequence extension, the MPEG-1 pel aspect ratio (ISO/IEC 11172-2 §2.4.3.2) otherwise.
    pub fn aspect_ratio(&self) -> Option<&'static str> {
        self.sequence_headers.first().map(|seq| {
            if seq.extension.is_some() {
                seq.header.aspect_ratio_string()
            } else {
                seq.header.pel_aspect_ratio_string()
            }
        })
    }

    /// Bit rate of the first sequence in bit/s (see [`ParsedSequence::bit_rate`]).
    pub fn bit_rate(&self) -> Option<u64> {
        self.sequence_headers.first().map(ParsedSequence::bit_rate)
    }

    /// Check if this is MPEG-2 (has extension) or MPEG-1.
    pub fn is_mpeg2(&self) -> bool {
        self.sequence_headers
            .first()
            .map(|seq| seq.extension.is_some())
            .unwrap_or(false)
    }

    /// Profile and level identification (MPEG-2 only), without the escape bit (table 8-1): the
    /// 4:2:2 profile 0x85 is (0, 5), as FFmpeg reports it. Use
    /// [`SequenceExtension::profile_name`] for the escaped profiles.
    pub fn profile_level(&self) -> Option<(u8, u8)> {
        self.sequence_headers
            .first()
            .and_then(|seq| seq.extension.as_ref())
            .map(|ext| (ext.profile_identification(), ext.level_identification()))
    }

    /// Count I, P, B frames.
    pub fn frame_type_counts(&self) -> (usize, usize, usize) {
        let mut i_count = 0;
        let mut p_count = 0;
        let mut b_count = 0;

        for pic in &self.pictures {
            match pic.picture_type {
                PictureType::I => i_count += 1,
                PictureType::P => p_count += 1,
                PictureType::B => b_count += 1,
                _ => {}
            }
        }

        (i_count, p_count, b_count)
    }
}

/// Parse MPEG-2 Video elementary stream.
pub fn parse_mpeg2(data: &[u8]) -> Result<Mpeg2Stream> {
    let start_codes = find_start_codes(data);

    let mut sequence_headers = Vec::new();
    let mut gop_headers = Vec::new();
    let mut pictures = Vec::new();

    let mut current_picture: Option<ParsedPicture> = None;
    let mut pending_sequence: Option<ParsedSequence> = None;

    for i in 0..start_codes.len() {
        let (offset, sc) = &start_codes[i];

        // Calculate payload end
        let payload_start = offset + 4; // After start code
        let payload_end = if i + 1 < start_codes.len() {
            start_codes[i + 1].0
        } else {
            data.len()
        };

        if payload_start >= payload_end || payload_start >= data.len() {
            continue;
        }

        let payload = &data[payload_start..payload_end.min(data.len())];

        match sc.code_type {
            StartCodeType::SequenceHeader => {
                if let Ok(header) = sequence::parse_sequence_header(payload) {
                    pending_sequence = Some(ParsedSequence {
                        offset: *offset,
                        header,
                        extension: None,
                        scalable_mode: None,
                    });
                }
            }
            StartCodeType::Extension if !payload.is_empty() => {
                let ext_id = payload[0] >> 4;

                // Sequence extension
                if ext_id == 1 {
                    if let Some(ref mut seq) = pending_sequence {
                        if let Ok(ext) = sequence::parse_sequence_extension(payload) {
                            seq.extension = Some(ext);
                        }
                    }
                }
                // Sequence scalable extension: scalable_mode, the 2 bits after the 4-bit
                // identifier, is in the first payload byte.
                else if ext_id == 5 {
                    if let Some(ref mut seq) = pending_sequence {
                        seq.scalable_mode = Some((payload[0] >> 2) & 0x03);
                    }
                }
                // Picture coding extension
                else if ext_id == 8 {
                    if let Some(ref mut pic) = current_picture {
                        if let Ok(ext) = picture::parse_picture_coding_extension(payload) {
                            pic.coding_extension = Some(ext);
                        }
                    }
                }
            }
            StartCodeType::GroupOfPictures => {
                // Finalize pending sequence
                if let Some(seq) = pending_sequence.take() {
                    sequence_headers.push(seq);
                }

                if let Ok(header) = gop::parse_gop_header(payload) {
                    gop_headers.push(ParsedGop {
                        offset: *offset,
                        header,
                    });
                }
            }
            StartCodeType::Picture => {
                // Finalize pending sequence
                if let Some(seq) = pending_sequence.take() {
                    sequence_headers.push(seq);
                }

                // Finalize previous picture
                if let Some(pic) = current_picture.take() {
                    pictures.push(pic);
                }

                if let Ok(header) = picture::parse_picture_header(payload) {
                    current_picture = Some(ParsedPicture {
                        offset: *offset,
                        temporal_reference: header.temporal_reference,
                        picture_type: header.picture_coding_type,
                        header,
                        coding_extension: None,
                        slices: Vec::new(),
                    });
                }
            }
            StartCodeType::Slice(vertical_pos) => {
                if let Some(ref mut pic) = current_picture {
                    let ctx = sequence_headers
                        .last()
                        .map(ParsedSequence::slice_context)
                        .unwrap_or_default();
                    if let Ok(header) = slice::parse_slice_header_in(payload, &ctx) {
                        pic.slices.push(ParsedSlice {
                            offset: *offset,
                            slice_vertical_position: vertical_pos,
                            header,
                        });
                    }
                }
            }
            StartCodeType::SequenceEnd => {
                // Finalize everything
                if let Some(seq) = pending_sequence.take() {
                    sequence_headers.push(seq);
                }
                if let Some(pic) = current_picture.take() {
                    pictures.push(pic);
                }
            }
            _ => {}
        }
    }

    // Finalize any remaining data
    if let Some(seq) = pending_sequence.take() {
        sequence_headers.push(seq);
    }
    if let Some(pic) = current_picture.take() {
        pictures.push(pic);
    }

    Ok(Mpeg2Stream {
        sequence_headers,
        gop_headers,
        pictures,
        start_codes,
    })
}

/// Quick parse to extract basic stream info.
pub fn parse_mpeg2_quick(data: &[u8]) -> Result<Mpeg2QuickInfo> {
    let start_codes = find_start_codes(data);

    let mut info = Mpeg2QuickInfo {
        is_mpeg2: false,
        width: None,
        height: None,
        frame_rate: None,
        bit_rate: None,
        i_frame_count: 0,
        p_frame_count: 0,
        b_frame_count: 0,
        total_frames: 0,
        gop_count: 0,
    };

    let mut found_sequence = false;

    for i in 0..start_codes.len() {
        let (offset, sc) = &start_codes[i];

        let payload_start = offset + 4;
        let payload_end = if i + 1 < start_codes.len() {
            start_codes[i + 1].0
        } else {
            data.len()
        };

        if payload_start >= payload_end || payload_start >= data.len() {
            continue;
        }

        let payload = &data[payload_start..payload_end.min(data.len())];

        match sc.code_type {
            StartCodeType::SequenceHeader if !found_sequence => {
                if let Ok(header) = sequence::parse_sequence_header(payload) {
                    info.width = Some(header.horizontal_size_value as u32);
                    info.height = Some(header.vertical_size_value as u32);
                    info.frame_rate = Some(header.frame_rate()).filter(|&r| r > 0.0);
                    info.bit_rate = Some(header.bit_rate_value as u64 * 400);
                    found_sequence = true;
                }
            }
            StartCodeType::Extension
                if found_sequence
                    && !info.is_mpeg2
                    && !payload.is_empty()
                    && (payload[0] >> 4) == 1 =>
            {
                info.is_mpeg2 = true;
                if let Ok(ext) = sequence::parse_sequence_extension(payload) {
                    if let (Some(w), Some(h)) = (info.width, info.height) {
                        info.width = Some(w | ((ext.horizontal_size_extension as u32) << 12));
                        info.height = Some(h | ((ext.vertical_size_extension as u32) << 12));
                    }
                    let ext_rate = ((ext.bit_rate_extension as u64) << 18) * 400;
                    info.bit_rate = info.bit_rate.map(|b| b + ext_rate);
                }
            }
            StartCodeType::GroupOfPictures => {
                info.gop_count += 1;
            }
            StartCodeType::Picture => {
                if let Ok(header) = picture::parse_picture_header(payload) {
                    info.total_frames += 1;
                    match header.picture_coding_type {
                        PictureType::I => info.i_frame_count += 1,
                        PictureType::P => info.p_frame_count += 1,
                        PictureType::B => info.b_frame_count += 1,
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }

    Ok(info)
}

/// Quick stream info without full parsing.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Mpeg2QuickInfo {
    /// Is this MPEG-2 (has extensions) or MPEG-1?
    pub is_mpeg2: bool,
    /// Video width.
    pub width: Option<u32>,
    /// Video height.
    pub height: Option<u32>,
    /// Frame rate; `None` for a forbidden or reserved frame_rate_code.
    pub frame_rate: Option<f64>,
    /// Bit rate in bit/s, with the sequence extension's bit_rate_extension.
    pub bit_rate: Option<u64>,
    /// I-frame count.
    pub i_frame_count: usize,
    /// P-frame count.
    pub p_frame_count: usize,
    /// B-frame count.
    pub b_frame_count: usize,
    /// Total frame count.
    pub total_frames: usize,
    /// GOP count.
    pub gop_count: usize,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_empty_stream() {
        let data: &[u8] = &[];
        let stream = parse_mpeg2(data).unwrap();
        assert_eq!(stream.pictures.len(), 0);
        assert_eq!(stream.sequence_headers.len(), 0);
    }
}

#[cfg(test)]
bitvue_test_alloc::install!();
