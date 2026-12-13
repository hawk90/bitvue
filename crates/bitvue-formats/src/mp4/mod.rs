//! ISO Base Media File Format (MP4) parser
//!
//! Implements minimal MP4 parsing to extract AV1 video samples.
//! No external dependencies - pure Rust implementation.
//!
//! References:
//! - ISO/IEC 14496-12 (ISO Base Media File Format)
//! - AV1 Codec ISO Media File Format Binding

mod box_header;
mod fragment;
mod moov;
mod sample_table;

pub use box_header::BoxHeader;

use box_header::{read_box_type, read_u32};
use fragment::{parse_moof, Trex};
use moov::parse_moov;

use bitvue_engine::BitvueError;
use std::borrow::Cow;
use std::io::{Cursor, Seek, SeekFrom};

// ============================================================================
// Constants
// ============================================================================

/// Maximum entry count to prevent DoS via massive allocations
const MAX_ENTRY_COUNT: u32 = 10_000_000;

/// Maximum samples of one track: the crate-wide limit
use crate::MAX_SAMPLES_PER_TRACK as MAX_TOTAL_SAMPLES;

/// Maximum nesting depth for MP4 boxes to prevent stack overflow
const MAX_BOX_DEPTH: u8 = 16;

/// Maximum sample size to prevent memory exhaustion (100MB)
const MAX_SAMPLE_SIZE: usize = 100 * 1024 * 1024;

/// MP4 container information
#[derive(Debug, Clone, Default)]
pub struct Mp4Info {
    /// File brand (from ftyp box)
    pub brand: Option<String>,
    /// Compatible brands
    pub compatible_brands: Vec<String>,
    /// Video codec (e.g. "av01", "avc1", "hev1")
    pub codec: Option<String>,
    /// Timescale (units per second)
    pub timescale: u32,
    /// Total number of samples
    pub sample_count: usize,
    /// `track_ID` (`tkhd`) of the track these samples come from
    pub track_id: Option<u32>,
    /// Handler type of the track these samples come from (`hdlr`, e.g. "vide", "soun")
    pub handler_type: Option<String>,
    /// Chunk offsets (`stco`/`co64`)
    pub chunk_offsets: Vec<u64>,
    /// Sample-to-chunk runs (`stsc`): `(first_chunk, samples_per_chunk)`, `first_chunk` 1-based
    pub sample_to_chunk: Vec<(u32, u32)>,
    /// File offset of each sample, in sample (decode) order; derived from the chunk offsets,
    /// `stsc` and the sample sizes once the sample table is complete
    pub sample_offsets: Vec<u64>,
    /// Sample sizes
    pub sample_sizes: Vec<u32>,
    /// Sample durations (in timescale units)
    pub sample_durations: Vec<u32>,
    /// Decode timestamps (DTS) in timescale units
    pub timestamps: Vec<u64>,
    /// Composition time offsets (for PTS calculation)
    pub composition_offsets: Vec<i32>,
    /// Presentation timestamps (PTS) in timescale units
    pub presentation_timestamps: Vec<u64>,
    /// Key frame indices (sync samples)
    pub key_frames: Vec<u32>,
}

/// Codec validator for sample extraction
type CodecValidator = fn(&str) -> bool;

/// Parse MP4 file and extract samples with codec validation
///
/// Generic sample extraction that validates the codec and returns zero-copy
/// Cow slices that borrow from the input data when possible.
///
/// # Arguments
///
/// * `data` - MP4 file data
/// * `codec_name` - Human-readable codec name for error messages
/// * `validator` - Function that returns true if codec string is valid
fn extract_samples_with_validator<'a>(
    data: &'a [u8],
    codec_name: &str,
    validator: CodecValidator,
) -> Result<Vec<Cow<'a, [u8]>>, BitvueError> {
    let info = parse_mp4(data)?;
    check_codec(&info, codec_name, validator)?;

    // Validate sample count to prevent DoS
    if info.sample_sizes.len() > MAX_TOTAL_SAMPLES {
        return Err(BitvueError::InvalidData(format!(
            "Sample count {} exceeds maximum allowed {}",
            info.sample_sizes.len(),
            MAX_TOTAL_SAMPLES
        )));
    }

    if info.sample_offsets.is_empty() {
        return Err(BitvueError::InvalidData(
            "No chunk offsets found in MP4".to_string(),
        ));
    }
    if info.sample_offsets.len() != info.sample_sizes.len() {
        return Err(BitvueError::InvalidData(format!(
            "{} sample offsets for {} sample sizes",
            info.sample_offsets.len(),
            info.sample_sizes.len()
        )));
    }

    let ranges = sample_ranges(&info, data.len())?;
    check_no_overlap(&ranges)?;

    // Zero-copy: borrowed slices of the input
    Ok(ranges
        .into_iter()
        .map(|(start, end)| Cow::Borrowed(&data[start..end]))
        .collect())
}

/// The track's codec must pass `validator`; otherwise an error naming what was found.
fn check_codec(
    info: &Mp4Info,
    codec_name: &str,
    validator: CodecValidator,
) -> Result<(), BitvueError> {
    match &info.codec {
        Some(codec) if validator(codec) => Ok(()),
        Some(codec) => Err(BitvueError::InvalidData(format!(
            "Not an {} file: found codec '{}'",
            codec_name, codec
        ))),
        None => Err(BitvueError::InvalidData(
            "No codec information found in MP4".to_string(),
        )),
    }
}

/// The byte range of every sample, in sample (decode) order. A sample above `MAX_SAMPLE_SIZE`, or
/// one that does not fit a file of `file_len` bytes, is an error.
fn sample_ranges(info: &Mp4Info, file_len: usize) -> Result<Vec<(usize, usize)>, BitvueError> {
    let mut ranges: Vec<(usize, usize)> = Vec::with_capacity(info.sample_sizes.len());
    for (&offset, &size) in info.sample_offsets.iter().zip(info.sample_sizes.iter()) {
        // Validate u64 to usize conversion to prevent truncation on 32-bit
        let offset = usize::try_from(offset).map_err(|_| {
            BitvueError::InvalidData(format!(
                "Sample offset {} exceeds platform address space",
                offset
            ))
        })?;
        let size = usize::try_from(size).map_err(|_| {
            BitvueError::InvalidData(format!(
                "Sample size {} exceeds platform address space",
                size
            ))
        })?;

        // SECURITY: Validate sample size to prevent memory exhaustion
        if size > MAX_SAMPLE_SIZE {
            return Err(BitvueError::InvalidData(format!(
                "Sample size {} exceeds maximum allowed {}",
                size, MAX_SAMPLE_SIZE
            )));
        }

        // Check for overflow in offset + size
        let end = offset.checked_add(size).ok_or_else(|| {
            BitvueError::InvalidData("Sample offset + size would overflow".to_string())
        })?;

        // Check against file size
        if end > file_len {
            return Err(BitvueError::InvalidData(format!(
                "Sample at offset {} with size {} exceeds file size {}",
                offset, size, file_len
            )));
        }
        ranges.push((offset, end));
    }
    Ok(ranges)
}

/// No two samples may share a byte: neighbours in file order are compared, whatever the sample
/// order is.
fn check_no_overlap(ranges: &[(usize, usize)]) -> Result<(), BitvueError> {
    let mut by_offset: Vec<(usize, usize)> = ranges.to_vec();
    by_offset.sort_unstable();
    for pair in by_offset.windows(2) {
        if pair[0].1 > pair[1].0 {
            return Err(BitvueError::InvalidData(format!(
                "Samples overlap: current sample ends at {} but next starts at {}",
                pair[0].1, pair[1].0
            )));
        }
    }
    Ok(())
}

/// Parse MP4 file and extract AV1 samples
///
/// Returns zero-copy Cow slices that borrow from the input data when possible,
/// avoiding unnecessary memory allocation.
pub fn extract_av1_samples(data: &[u8]) -> Result<Vec<Cow<'_, [u8]>>, BitvueError> {
    extract_samples_with_validator(data, "AV1", |codec| {
        bitvue_engine::Codec::from_mp4_sample_entry(codec) == Some(bitvue_engine::Codec::Av1)
    })
}

/// Parse MP4 file and extract H.264/AVC samples
///
/// Extracts NAL units from MP4 container for H.264/AVC video streams.
/// Supports both 'avc1' (AVC in MP4) and 'avc3' (AVC without parameter sets) codec types.
///
/// Returns zero-copy Cow slices that borrow from the input data when possible,
/// avoiding unnecessary memory allocation.
pub fn extract_avc_samples(data: &[u8]) -> Result<Vec<Cow<'_, [u8]>>, BitvueError> {
    extract_samples_with_validator(data, "H.264/AVC", |codec| {
        bitvue_engine::Codec::from_mp4_sample_entry(codec) == Some(bitvue_engine::Codec::Avc)
    })
}

/// Parse MP4 file and extract H.265/HEVC samples
///
/// Extracts NAL units from MP4 container for H.265/HEVC video streams.
/// Supports both 'hev1' (HEVC with parameter sets) and 'hvc1' (HEVC in-band parameter sets) codec types.
///
/// Returns zero-copy Cow slices that borrow from the input data when possible,
/// avoiding unnecessary memory allocation.
pub fn extract_hevc_samples(data: &[u8]) -> Result<Vec<Cow<'_, [u8]>>, BitvueError> {
    extract_samples_with_validator(data, "H.265/HEVC", |codec| {
        bitvue_engine::Codec::from_mp4_sample_entry(codec) == Some(bitvue_engine::Codec::Hevc)
    })
}

/// Parse MP4 file structure
pub fn parse_mp4(data: &[u8]) -> Result<Mp4Info, BitvueError> {
    if data.is_empty() {
        return Err(BitvueError::InvalidData("Empty MP4 data".to_string()));
    }

    // No limit on `data.len()`: the caller already holds the file, and samples come back as slices
    // of it. What parsing allocates is bounded per sample table instead (#888, #889).

    let mut cursor = Cursor::new(data);
    let mut info = Mp4Info::default();
    let mut trex: Vec<Trex> = Vec::new();

    // Parse top-level boxes
    while cursor.position() < data.len() as u64 {
        let header = BoxHeader::parse(&mut cursor)?;
        let box_start = header.data_offset;

        // Calculate box end with overflow protection
        let box_end = box_start
            .checked_add(header.data_size())
            .ok_or_else(|| BitvueError::InvalidData("MP4 box end offset overflow".to_string()))?;

        // Validate box_end doesn't exceed file size
        if box_end > data.len() as u64 {
            return Err(BitvueError::InvalidData(format!(
                "MP4 box extends beyond file: box_end {} > file size {}",
                box_end,
                data.len()
            )));
        }

        // Validate box_end fits in platform address space (for 32-bit systems)
        let box_end_usize = box_end.try_into().map_err(|_| {
            BitvueError::InvalidData(format!(
                "MP4 box offset {} exceeds platform address space",
                box_end
            ))
        })?;

        match &header.box_type {
            b"ftyp" => {
                // File type box
                parse_ftyp(&mut cursor, &header, &mut info)?;
            }
            b"moov" => {
                // Movie box - contains metadata (start at depth 0)
                parse_moov(&mut cursor, &header, &mut info, &mut trex, data, 0)?;
            }
            b"moof" => {
                // Movie fragment: more samples for the video track (fragmented MP4, DASH/CMAF)
                parse_moof(&mut cursor, &header, &mut info, &trex)?;
            }
            b"mdat" => {
                // Media data box - skip for now
            }
            _ => {
                // Skip unknown box
            }
        }

        // Move to next box
        cursor.seek(SeekFrom::Start(box_end_usize))?;
    }

    Ok(info)
}

/// Parse ftyp (File Type) box
fn parse_ftyp(
    cursor: &mut Cursor<&[u8]>,
    header: &BoxHeader,
    info: &mut Mp4Info,
) -> Result<(), BitvueError> {
    // major_brand (4) + minor_version (4) are mandatory
    if header.data_size() < 8 {
        return Err(BitvueError::InvalidData(format!(
            "ftyp box has {} data bytes, needs at least 8",
            header.data_size()
        )));
    }
    let brand = read_box_type(cursor)?;
    info.brand = Some(String::from_utf8_lossy(&brand).to_string());

    let _minor_version = read_u32(cursor)?;

    // Compatible brands
    let remaining = header.data_size() - 8; // >= 0, checked above
    for _ in 0..(remaining / 4) {
        let compat = read_box_type(cursor)?;
        info.compatible_brands
            .push(String::from_utf8_lossy(&compat).to_string());
    }

    Ok(())
}

#[cfg(test)]
use self::{box_header::*, fragment::*, moov::*, sample_table::*};

#[cfg(test)]
mod tests;

/// Box-level tests: files and boxes are assembled by hand so every table parser, limit and error path runs.
#[cfg(test)]
mod box_tests;
