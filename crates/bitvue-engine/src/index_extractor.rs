//! Index Extractor API - T1-1 Indexing Core
//!
//! Deliverable: extract_api:Indexing:Core:AV1:viz_core
//!
//! Codec-agnostic API for extracting frame metadata from bitstreams.
//! Per INDEXING_STRATEGY_SPEC: Quick Index Strategy (fast open)
//!
//! Design:
//! - Trait-based: IndexExtractor trait for codec-specific logic
//! - Quick extraction: Minimal scan for keyframes/OBU boundaries
//! - Stubs: Unsupported codecs return Err with codec name
//! - Progress: Reports progress for UI feedback

use crate::indexing::{FrameMetadata, QuickIndex, SeekPoint};
use crate::BitvueError;
use std::io::{Read, Seek};

// Blanket implementation for all types that implement both Read and Seek
impl<T: Read + Seek> ReadSeek for T {}

/// Index extraction result
pub type ExtractResult<T> = Result<T, BitvueError>;

/// Progress callback: receives progress (0.0-1.0) and status message
pub type ProgressCallback<'a> = Option<&'a dyn Fn(f64, &str)>;

/// Cancellation callback: returns true to request cancellation
pub type CancelCallback<'a> = Option<&'a dyn Fn() -> bool>;

/// Index extractor trait for codec-specific extraction
///
/// Per INDEXING_STRATEGY_SPEC.md:
/// "Trait/API + codec adapters; include stubs for unsupported."
pub trait IndexExtractor {
    /// Get codec name
    fn codec_name(&self) -> &'static str;

    /// Extract quick index from stream
    ///
    /// Quick index: minimal scan for keyframes + OBU boundaries
    /// - Scans file header and first few frames
    /// - Locates all keyframes via minimal parsing
    /// - Returns seek points for fast startup
    ///
    /// Per INDEXING_STRATEGY_SPEC.md Phase 1:
    /// "Scan minimal headers to locate keyframes/OBU boundaries.
    ///  Enables first frame display ASAP."
    fn extract_quick_index(&self, reader: &mut dyn ReadSeek) -> ExtractResult<QuickIndex>;

    /// Extract full frame metadata
    ///
    /// Full extraction: complete frame-by-frame scan
    /// - Parses all frame headers
    /// - Builds complete display_idx → byte_offset map
    /// - Can be cancelled via should_cancel callback
    ///
    /// Per INDEXING_STRATEGY_SPEC.md Phase 2:
    /// "Background task with progress indicator.
    ///  Builds full frame → offset map."
    fn extract_full_index(
        &self,
        reader: &mut dyn ReadSeek,
        progress_callback: ProgressCallback<'_>,
        should_cancel: CancelCallback<'_>,
    ) -> ExtractResult<Vec<FrameMetadata>>;

    /// Check if codec is supported
    fn is_supported(&self) -> bool {
        true
    }
}

/// Trait combining Read + Seek for object safety
pub trait ReadSeek: Read + Seek {}

/// AV1 index extractor
pub struct Av1IndexExtractor;

impl Av1IndexExtractor {
    pub fn new() -> Self {
        Self
    }

    /// Parse OBU headers to find frame boundaries
    ///
    /// Minimal parsing: only what's needed for indexing
    /// - OBU type
    /// - OBU size
    /// - Frame type (for keyframe detection)
    fn scan_obu_headers(
        &self,
        reader: &mut dyn ReadSeek,
        file_size: u64,
        quick_mode: bool,
    ) -> ExtractResult<Vec<SeekPoint>> {
        let mut seek_points = Vec::new();
        let mut display_idx = 0;
        let mut _last_keyframe_offset: Option<u64> = None;

        loop {
            let offset = reader.stream_position()?;

            if offset >= file_size {
                break;
            }

            let Some(header) = self.read_obu_header(reader)? else {
                break; // EOF
            };
            let obu_type = header.obu_type;

            // Without a size field the OBU runs to the end of the data, which a header scan
            // cannot find.
            let Some(obu_size) = header.obu_size else {
                break;
            };

            // OBU types per AV1 spec
            const OBU_SEQUENCE_HEADER: u8 = 1;
            const OBU_FRAME_HEADER: u8 = 3;
            const OBU_FRAME: u8 = 6;

            // Check if this is a keyframe OBU
            let is_keyframe_obu = matches!(obu_type, OBU_SEQUENCE_HEADER | OBU_FRAME);

            // For quick mode, only extract keyframes
            if is_keyframe_obu {
                let sp = SeekPoint {
                    display_idx,
                    byte_offset: offset,
                    is_keyframe: true,
                    pts: None, // PTS extraction requires container parsing
                };

                seek_points.push(sp);
                _last_keyframe_offset = Some(offset);
                display_idx += 1;

                // In quick mode, stop after finding a few keyframes
                if quick_mode && seek_points.len() >= 5 {
                    break;
                }
            } else if obu_type == OBU_FRAME_HEADER {
                // Frame header OBU - might be for an inter frame
                // Only include in full scan
                if !quick_mode {
                    // Would need to parse frame header to determine if keyframe
                    // For now, assume non-keyframe
                    display_idx += 1;
                }
            }

            // Skip to next OBU (an OBU of size 0, e.g. a temporal delimiter, has nothing to skip)
            reader.seek(std::io::SeekFrom::Current(obu_size as i64))?;
        }

        // Ensure we have at least one keyframe
        if seek_points.is_empty() {
            return Err(BitvueError::Parse {
                offset: 0,
                message: "No keyframes found in stream".to_string(),
            });
        }

        Ok(seek_points)
    }

    /// Reads an OBU header (AV1 spec 5.3.1-5.3.3): the header byte, the extension byte when
    /// `obu_extension_flag` is set, and the `obu_size` field when `obu_has_size_field` is set.
    ///
    /// Returns `None` when the data ends before the header byte. Any other read error, and the
    /// data ending inside the header, is an error.
    fn read_obu_header(&self, reader: &mut dyn Read) -> ExtractResult<Option<ObuHeader>> {
        let mut first = [0u8; 1];
        match reader.read_exact(&mut first) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
            Err(e) => return Err(e.into()),
        }
        let obu_type = (first[0] >> 3) & 0x0F;
        let has_extension = (first[0] & 0x04) != 0;
        let has_size_field = (first[0] & 0x02) != 0;

        let mut header_len = 1u64;
        if has_extension {
            let mut ext = [0u8; 1];
            reader.read_exact(&mut ext)?;
            header_len += 1;
        }
        let obu_size = if has_size_field {
            let (size, len) = self.read_leb128(reader)?;
            header_len += len;
            Some(size)
        } else {
            None
        };
        Ok(Some(ObuHeader {
            obu_type,
            header_len,
            obu_size,
        }))
    }

    /// Read LEB128 variable-length integer; returns the value and the number of bytes read.
    fn read_leb128(&self, reader: &mut dyn Read) -> ExtractResult<(u64, u64)> {
        let mut result = 0u64;
        let mut shift = 0;
        let mut len = 0u64;

        loop {
            let mut byte = [0u8];
            reader.read_exact(&mut byte)?;
            len += 1;

            result |= ((byte[0] & 0x7F) as u64) << shift;

            if (byte[0] & 0x80) == 0 {
                break;
            }

            shift += 7;
            if shift > 56 {
                return Err(BitvueError::Parse {
                    offset: 0,
                    message: "LEB128 overflow".to_string(),
                });
            }
        }

        Ok((result, len))
    }
}

/// The parts of an OBU header the index scan needs.
struct ObuHeader {
    obu_type: u8,
    /// Header byte, optional extension byte and `obu_size` field, in bytes.
    header_len: u64,
    /// `obu_size`, or `None` without `obu_has_size_field`.
    obu_size: Option<u64>,
}

impl Default for Av1IndexExtractor {
    fn default() -> Self {
        Self::new()
    }
}

impl IndexExtractor for Av1IndexExtractor {
    fn codec_name(&self) -> &'static str {
        "AV1"
    }

    fn extract_quick_index(&self, reader: &mut dyn ReadSeek) -> ExtractResult<QuickIndex> {
        // Get file size
        let file_size = reader.seek(std::io::SeekFrom::End(0))?;

        // Rewind to start
        reader.seek(std::io::SeekFrom::Start(0))?;

        // Scan for keyframes (quick mode)
        let seek_points = self.scan_obu_headers(reader, file_size, true)?;

        // Estimate frame count based on keyframes
        let estimated_frame_count = if seek_points.len() >= 2 {
            // Estimate based on keyframe interval
            // This is a rough estimate
            let avg_interval = file_size / seek_points.len() as u64;
            Some((file_size / avg_interval.max(1)) as usize)
        } else {
            None
        };

        let mut quick_index = QuickIndex::new(seek_points, file_size);
        quick_index.estimated_frame_count = estimated_frame_count;

        Ok(quick_index)
    }

    fn extract_full_index(
        &self,
        reader: &mut dyn ReadSeek,
        progress_callback: ProgressCallback<'_>,
        should_cancel: CancelCallback<'_>,
    ) -> ExtractResult<Vec<FrameMetadata>> {
        // Get file size
        let file_size = reader.seek(std::io::SeekFrom::End(0))?;

        // Rewind to start
        reader.seek(std::io::SeekFrom::Start(0))?;

        let mut frames = Vec::new();
        let mut display_idx = 0;
        let mut decode_idx = 0;

        loop {
            // Check cancellation
            if let Some(cancel_fn) = should_cancel {
                if cancel_fn() {
                    return Err(BitvueError::InvalidData(
                        "Indexing cancelled by user".to_string(),
                    ));
                }
            }

            let offset = reader.stream_position()?;

            if offset >= file_size {
                break;
            }

            // Report progress
            if let Some(callback) = progress_callback {
                let progress = offset as f64 / file_size as f64;
                callback(progress, &format!("Scanning frame {}", display_idx));
            }

            let Some(header) = self.read_obu_header(reader)? else {
                break; // EOF
            };
            let obu_type = header.obu_type;

            // No size field - cannot reliably parse
            let Some(obu_size) = header.obu_size else {
                break;
            };

            // OBU types
            const OBU_SEQUENCE_HEADER: u8 = 1;
            const OBU_FRAME_HEADER: u8 = 3;
            const OBU_FRAME: u8 = 6;

            // Determine if keyframe
            let is_keyframe = matches!(obu_type, OBU_SEQUENCE_HEADER | OBU_FRAME);

            // Create frame metadata
            if matches!(obu_type, OBU_FRAME_HEADER | OBU_FRAME) || is_keyframe {
                let frame = FrameMetadata {
                    display_idx,
                    decode_idx,
                    byte_offset: offset,
                    size: header.header_len.saturating_add(obu_size),
                    is_keyframe,
                    pts: None, // Would need container parsing
                    dts: None,
                    frame_type: Some(if is_keyframe {
                        "I".to_string()
                    } else {
                        "P".to_string()
                    }),
                };

                frames.push(frame);
                display_idx += 1;
                decode_idx += 1;
            }

            // Skip to next OBU
            reader.seek(std::io::SeekFrom::Current(obu_size as i64))?;
        }

        // Report completion
        if let Some(callback) = progress_callback {
            callback(1.0, &format!("Indexed {} frames", frames.len()));
        }

        Ok(frames)
    }

    fn is_supported(&self) -> bool {
        true
    }
}

/// H.264 index extractor
///
/// Deliverable: extract_api:Indexing:Core:H264:viz_core
pub struct H264IndexExtractor;

impl H264IndexExtractor {
    pub fn new() -> Self {
        Self
    }

    /// Scan for NAL units in H.264 Annex B byte stream
    ///
    /// Looks for start codes: 0x000001 or 0x00000001
    /// Parses NAL unit headers to identify frame types
    fn scan_nal_units(
        &self,
        reader: &mut dyn ReadSeek,
        file_size: u64,
        quick_mode: bool,
    ) -> ExtractResult<Vec<SeekPoint>> {
        let mut seek_points = Vec::new();
        // pictures so far: the display index of the next one (decode order: no reordering here)
        let mut display_idx = 0;
        let mut boundary = crate::annex_b::AvcPictureBoundary::default();
        let mut buffer = [0u8; 4];

        loop {
            let offset = reader.stream_position()?;

            if offset >= file_size {
                break;
            }

            // Read 4 bytes for start code detection
            match reader.read_exact(&mut buffer) {
                Ok(_) => {}
                Err(_) => break, // EOF
            }

            // Check for start codes: 0x00000001 or 0x000001
            let (_start_code_len, has_start_code) = if buffer == [0x00, 0x00, 0x00, 0x01] {
                (4, true)
            } else if buffer[0..3] == [0x00, 0x00, 0x01] {
                // Rewind 1 byte since we read 4
                reader.seek(std::io::SeekFrom::Current(-1))?;
                (3, true)
            } else {
                // Not a start code, move forward 1 byte and try again
                reader.seek(std::io::SeekFrom::Start(offset + 1))?;
                (0, false)
            };

            if !has_start_code {
                continue;
            }

            let Some((head, head_len)) = read_nal_head(reader)? else {
                break;
            };

            // One seek point per picture, not per slice (#966): the first VCL NAL unit of each
            // picture, by the picture boundaries readable without slice headers.
            if boundary.push(&head[..head_len]) != Some(true) {
                continue;
            }
            let is_keyframe = head[0] & 0x1F == NAL_IDR_SLICE;
            let picture = display_idx;
            display_idx += 1;

            // In quick mode, only collect keyframes
            if quick_mode && !is_keyframe {
                continue;
            }

            seek_points.push(SeekPoint {
                display_idx: picture,
                byte_offset: offset,
                is_keyframe,
                pts: None,
            });

            // In quick mode, limit collection
            if quick_mode && seek_points.len() >= 100 {
                break;
            }

            // Note: Proper implementation would parse NAL unit size
            // For now, continue scanning for next start code
        }

        if seek_points.is_empty() {
            return Err(BitvueError::Parse {
                offset: 0,
                message: "No frames found in H.264 stream".to_string(),
            });
        }

        Ok(seek_points)
    }

    /// Find next NAL unit start code from current position
    fn find_next_start_code(
        &self,
        reader: &mut dyn ReadSeek,
        file_size: u64,
    ) -> ExtractResult<Option<u64>> {
        let mut buffer = [0u8; 4];
        let start_offset = reader.stream_position()?;

        for search_offset in start_offset..file_size {
            reader.seek(std::io::SeekFrom::Start(search_offset))?;

            if reader.read_exact(&mut buffer).is_err() {
                return Ok(None);
            }

            // Check for 4-byte start code
            if buffer == [0x00, 0x00, 0x00, 0x01] {
                return Ok(Some(search_offset));
            }

            // Check for 3-byte start code
            if buffer[0..3] == [0x00, 0x00, 0x01] {
                return Ok(Some(search_offset));
            }
        }

        Ok(None)
    }

    /// Build the metadata of the frame NAL that starts at `nal_start`, and leave the reader at
    /// the start code that ends it (or wherever the size search stopped, at end of stream).
    ///
    /// The reader must sit just after the NAL header; `index` is both the display and the
    /// decode index (this extractor does not reorder).
    fn read_frame(
        &self,
        reader: &mut dyn ReadSeek,
        file_size: u64,
        nal_start: u64,
        unit_type: u8,
        index: usize,
    ) -> ExtractResult<FrameMetadata> {
        // Find next start code to determine NAL unit size
        let next_start = self.find_next_start_code(reader, file_size)?;

        let size = next_start.unwrap_or(file_size) - nal_start;
        let is_keyframe = unit_type == NAL_IDR_SLICE;

        let frame = FrameMetadata {
            display_idx: index,
            decode_idx: index,
            byte_offset: nal_start,
            size,
            is_keyframe,
            pts: None, // Would need container parsing
            dts: None,
            frame_type: Some(if is_keyframe { "I" } else { "P" }.to_string()),
        };

        // Seek to next start code position
        if let Some(next_offset) = next_start {
            reader.seek(std::io::SeekFrom::Start(next_offset))?;
        }

        Ok(frame)
    }

    /// Leave the reader at the next start code (the end of the NAL unit it is in) and return
    /// that position, or the file size when there is none.
    fn skip_to_next_start_code(
        &self,
        reader: &mut dyn ReadSeek,
        file_size: u64,
    ) -> ExtractResult<u64> {
        let next_start = self.find_next_start_code(reader, file_size)?;
        if let Some(next_offset) = next_start {
            reader.seek(std::io::SeekFrom::Start(next_offset))?;
        }
        Ok(next_start.unwrap_or(file_size))
    }
}

impl Default for H264IndexExtractor {
    fn default() -> Self {
        Self::new()
    }
}

/// nal_unit_type of a slice of an IDR picture.
const NAL_IDR_SLICE: u8 = 5;

/// The NAL unit header byte and the byte after it (first_mb_in_slice starts there), the reader
/// left just after the header; `None` at the end of the data. The count is 1 when the header is
/// the last byte.
fn read_nal_head(reader: &mut dyn ReadSeek) -> ExtractResult<Option<([u8; 2], usize)>> {
    let mut head = [0u8; 2];
    if reader.read_exact(&mut head[..1]).is_err() {
        return Ok(None);
    }
    if reader.read_exact(&mut head[1..]).is_err() {
        return Ok(Some((head, 1)));
    }
    reader.seek(std::io::SeekFrom::Current(-1))?;
    Ok(Some((head, 2)))
}

/// Fail with the "cancelled" error when the caller asked to stop.
fn check_cancelled(should_cancel: CancelCallback<'_>) -> ExtractResult<()> {
    match should_cancel {
        Some(cancel_fn) if cancel_fn() => Err(BitvueError::InvalidData(
            "Indexing cancelled by user".to_string(),
        )),
        _ => Ok(()),
    }
}

/// Outcome of looking for a NAL unit at one scan position.
enum NalProbe {
    /// Too few bytes left for a start code, or no header byte after one.
    Truncated,
    /// No start code here; the reader is now one byte past `offset`.
    NotStartCode,
    /// A start code and its header ([`read_nal_head`]); the reader is just after the header
    /// byte.
    Nal { head: [u8; 2], head_len: usize },
}

/// Look for a 3- or 4-byte start code at `offset` (the reader's position) and read the NAL header.
fn probe_nal_unit(reader: &mut dyn ReadSeek, offset: u64) -> ExtractResult<NalProbe> {
    // Read 4 bytes for start code detection
    let mut buffer = [0u8; 4];
    if reader.read_exact(&mut buffer).is_err() {
        return Ok(NalProbe::Truncated); // EOF
    }

    if buffer == [0x00, 0x00, 0x00, 0x01] {
        // 4-byte start code: the header follows.
    } else if buffer[0..3] == [0x00, 0x00, 0x01] {
        // 3-byte start code: the 4th byte read is already the header.
        reader.seek(std::io::SeekFrom::Current(-1))?;
    } else {
        reader.seek(std::io::SeekFrom::Start(offset + 1))?;
        return Ok(NalProbe::NotStartCode);
    }

    Ok(match read_nal_head(reader)? {
        Some((head, head_len)) => NalProbe::Nal { head, head_len },
        None => NalProbe::Truncated,
    })
}

impl IndexExtractor for H264IndexExtractor {
    fn codec_name(&self) -> &'static str {
        "H.264"
    }

    fn extract_quick_index(&self, reader: &mut dyn ReadSeek) -> ExtractResult<QuickIndex> {
        // Get file size
        let file_size = reader.seek(std::io::SeekFrom::End(0))?;

        // Rewind to start
        reader.seek(std::io::SeekFrom::Start(0))?;

        // Scan for keyframes (quick mode)
        let seek_points = self.scan_nal_units(reader, file_size, true)?;

        // Estimate frame count based on keyframe interval
        let estimated_frame_count = if seek_points.len() >= 2 {
            // Assume keyframe every 30-60 frames (typical GOP size)
            let avg_gop_size = 45;
            Some(seek_points.len() * avg_gop_size)
        } else {
            None
        };

        let mut quick_index = QuickIndex::new(seek_points, file_size);
        quick_index.estimated_frame_count = estimated_frame_count;

        Ok(quick_index)
    }

    fn extract_full_index(
        &self,
        reader: &mut dyn ReadSeek,
        progress_callback: ProgressCallback<'_>,
        should_cancel: CancelCallback<'_>,
    ) -> ExtractResult<Vec<FrameMetadata>> {
        // Get file size
        let file_size = reader.seek(std::io::SeekFrom::End(0))?;

        // Rewind to start
        reader.seek(std::io::SeekFrom::Start(0))?;

        let mut frames: Vec<FrameMetadata> = Vec::new();
        let mut boundary = crate::annex_b::AvcPictureBoundary::default();

        loop {
            check_cancelled(should_cancel)?;

            let offset = reader.stream_position()?;

            if offset >= file_size {
                break;
            }

            // Report progress
            if let Some(callback) = progress_callback {
                let progress = offset as f64 / file_size as f64;
                callback(progress, &format!("Scanning frame {}", frames.len()));
            }

            match probe_nal_unit(reader, offset)? {
                NalProbe::Truncated => break,
                NalProbe::NotStartCode => continue,
                NalProbe::Nal { head, head_len } => match boundary.push(&head[..head_len]) {
                    // The first VCL NAL unit of a picture: a frame (#966: one per slice before)
                    Some(true) => {
                        let unit_type = head[0] & 0x1F;
                        let frame =
                            self.read_frame(reader, file_size, offset, unit_type, frames.len())?;
                        frames.push(frame);
                    }
                    // Another slice (or partition) of it: the frame runs to its end
                    Some(false) => {
                        let end = self.skip_to_next_start_code(reader, file_size)?;
                        if let Some(frame) = frames.last_mut() {
                            frame.size = end - frame.byte_offset;
                        }
                    }
                    None => {}
                },
            }
        }

        // Report completion
        if let Some(callback) = progress_callback {
            callback(1.0, &format!("Indexed {} frames", frames.len()));
        }

        if frames.is_empty() {
            return Err(BitvueError::Parse {
                offset: 0,
                message: "No frames found in H.264 stream".to_string(),
            });
        }

        Ok(frames)
    }

    fn is_supported(&self) -> bool {
        true
    }
}

// NOTE: HEVC/H.265, VP9, and VVC/H.266 indexers are disabled due to cyclic dependency.
// The codec crates (bitvue-hevc, bitvue-vp9, bitvue-vvc) depend on bitvue-engine,
// creating a circular dependency when bitvue-engine tries to depend on them.
// Use the individual codec crates directly in the calling code for HEVC/VP9/VVC parsing.

/// Factory for creating codec-specific extractors
pub struct ExtractorFactory;

impl ExtractorFactory {
    /// Create extractor for codec
    pub fn create(codec: &str) -> Box<dyn IndexExtractor> {
        match codec.to_lowercase().as_str() {
            "av1" => Box::new(Av1IndexExtractor::new()),
            "h264" | "h.264" | "avc" => Box::new(H264IndexExtractor::new()),
            // HEVC/VP9/VVC indexers are disabled due to cyclic dependency
            // Use the individual codec crates directly for parsing
            "hevc" | "h265" | "h.265" | "vvc" | "h266" | "h.266" | "vp9" => {
                Box::new(UnsupportedExtractor {
                    codec: codec.to_string(),
                })
            }
            _ => Box::new(UnsupportedExtractor {
                codec: codec.to_string(),
            }),
        }
    }

    /// Detect codec from file extension
    pub fn from_extension(ext: &str) -> Box<dyn IndexExtractor> {
        match ext.to_lowercase().as_str() {
            "ivf" | "av1" | "obu" => Box::new(Av1IndexExtractor::new()),
            "264" | "h264" => Box::new(H264IndexExtractor::new()),
            // HEVC/VP9/VVC indexers are disabled due to cyclic dependency
            // Use the individual codec crates directly for parsing
            "265" | "h265" | "hevc" | "266" | "h266" | "vvc" | "vp9" => {
                Box::new(UnsupportedExtractor {
                    codec: ext.to_string(),
                })
            }
            _ => Box::new(UnsupportedExtractor {
                codec: ext.to_string(),
            }),
        }
    }
}

/// Unsupported codec extractor
struct UnsupportedExtractor {
    codec: String,
}

impl IndexExtractor for UnsupportedExtractor {
    fn codec_name(&self) -> &'static str {
        "Unsupported"
    }

    fn extract_quick_index(&self, _reader: &mut dyn ReadSeek) -> ExtractResult<QuickIndex> {
        Err(BitvueError::UnsupportedCodec(self.codec.clone()))
    }

    fn extract_full_index(
        &self,
        _reader: &mut dyn ReadSeek,
        _progress_callback: ProgressCallback<'_>,
        _should_cancel: CancelCallback<'_>,
    ) -> ExtractResult<Vec<FrameMetadata>> {
        Err(BitvueError::UnsupportedCodec(self.codec.clone()))
    }

    fn is_supported(&self) -> bool {
        false
    }
}

#[allow(
    unused_imports,
    unused_variables,
    unused_mut,
    dead_code,
    unused_comparisons,
    unused_must_use,
    hidden_glob_reexports,
    unreachable_code,
    non_camel_case_types,
    unused_parens,
    unused_assignments
)]
#[cfg(test)]
mod tests {
    include!("index_extractor_test.rs");
}
