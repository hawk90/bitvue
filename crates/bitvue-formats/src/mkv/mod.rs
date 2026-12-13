//! Matroska (MKV) container parser
//!
//! Implements minimal MKV parsing to extract AV1 video samples.
//! No external dependencies - pure Rust implementation.
//!
//! References:
//! - Matroska specification: <https://www.matroska.org/technical/elements.html>
//! - EBML specification: <https://github.com/ietf-wg-cellar/ebml-specification>

mod cluster;
mod ebml;
mod tracks;

use cluster::parse_cluster;
use ebml::{
    element_id, read_element_id, read_element_size, read_element_size_or_unknown, ChildCount,
};
use tracks::{parse_info, parse_tracks};

use bitvue_engine::BitvueError;
use std::io::{Cursor, Seek, SeekFrom};

/// Default `TimestampScale`: 1 ms ticks.
const DEFAULT_TIMESTAMP_SCALE: u64 = 1_000_000;

/// The track's name in the error past [`crate::MAX_SAMPLES_PER_TRACK`].
const MKV_VIDEO: &str = "MKV video track";

/// MKV container information
///
/// The video track is the first `TrackEntry` of type video (1) with a track number, in file
/// order (the crate's track-selection rule); later Tracks elements and video tracks do not
/// replace it (the last one used to win, and a Tracks element after a Cluster switched tracks
/// mid-file, #892).
#[derive(Debug, Clone)]
pub struct MkvInfo {
    /// Codec ID (e.g. "V_AV1")
    pub codec_id: Option<String>,
    /// Track number for video track
    pub video_track_number: Option<u64>,
    /// `DefaultDuration` of the video track, in nanoseconds
    pub default_duration: Option<u64>,
    /// `TimestampScale` of the Segment: nanoseconds per timestamp tick (1 000 000 by default)
    pub timestamp_scale: u64,
    /// Number of samples: one per frame, a laced block counting one per frame in its lace
    pub sample_count: usize,
    /// Sample data
    pub samples: Vec<Vec<u8>>,
    /// Timestamp of each sample in Segment ticks (`timestamp_scale` ns each). `None` for a frame
    /// after the first of a lace whose block has no duration (neither `BlockDuration` nor the
    /// track's `DefaultDuration`), as ffprobe leaves its PTS unset.
    pub timestamps: Vec<Option<u64>>,
    /// Key frame indices, 1-based (SimpleBlock key flag, or a BlockGroup without ReferenceBlock)
    pub key_frames: Vec<u32>,
}

impl Default for MkvInfo {
    fn default() -> Self {
        Self {
            codec_id: None,
            video_track_number: None,
            default_duration: None,
            timestamp_scale: DEFAULT_TIMESTAMP_SCALE,
            sample_count: 0,
            samples: Vec::new(),
            timestamps: Vec::new(),
            key_frames: Vec::new(),
        }
    }
}

/// Parse an MKV file and return the samples of its video track when its CodecID is `codec_id`;
/// otherwise an error naming the codec found (`codec_name` is what was asked for).
fn extract_samples_for_codec(
    data: &[u8],
    codec_id: &str,
    codec_name: &str,
) -> Result<Vec<Vec<u8>>, BitvueError> {
    let info = parse_mkv(data)?;
    match &info.codec_id {
        Some(found) if found == codec_id => Ok(info.samples),
        Some(found) => Err(BitvueError::InvalidData(format!(
            "Not an {} file: found codec '{}'",
            codec_name, found
        ))),
        None => Err(BitvueError::InvalidData(
            "No codec information found in MKV".to_string(),
        )),
    }
}

/// Parse MKV file and extract AV1 samples
pub fn extract_av1_samples(data: &[u8]) -> Result<Vec<Vec<u8>>, BitvueError> {
    extract_samples_for_codec(data, "V_AV1", "AV1")
}

/// Parse MKV file and extract H.264/AVC samples
///
/// Extracts NAL units from MKV container for H.264/AVC video streams.
/// Supports codec ID "V_MPEG4/ISO/AVC" (H.264/AVC in Matroska).
pub fn extract_avc_samples(data: &[u8]) -> Result<Vec<Vec<u8>>, BitvueError> {
    extract_samples_for_codec(data, "V_MPEG4/ISO/AVC", "H.264/AVC")
}

/// Parse MKV file and extract H.265/HEVC samples
///
/// Extracts NAL units from MKV container for H.265/HEVC video streams.
/// Supports codec ID "V_MPEGH/ISO/HEVC" (H.265/HEVC in Matroska).
pub fn extract_hevc_samples(data: &[u8]) -> Result<Vec<Vec<u8>>, BitvueError> {
    extract_samples_for_codec(data, "V_MPEGH/ISO/HEVC", "H.265/HEVC")
}

/// Parse MKV file structure
pub fn parse_mkv(data: &[u8]) -> Result<MkvInfo, BitvueError> {
    if data.len() < 4 {
        return Err(BitvueError::InvalidData(
            "File too small to be MKV".to_string(),
        ));
    }

    let mut cursor = Cursor::new(data);
    let mut info = MkvInfo::default();

    // Pre-allocate capacity for samples - most videos have at least a few hundred frames
    // This reduces reallocations during parsing
    info.samples.reserve(1000);
    info.timestamps.reserve(1000);
    info.key_frames.reserve(100); // Keyframes are typically less frequent

    let segment_end = read_segment_start(&mut cursor, data.len() as u64)?;
    parse_segment(&mut cursor, segment_end, data.len() as u64, &mut info)?;
    Ok(info)
}

/// Skip the EBML header and read the Segment's ID and size; returns where the Segment ends (the
/// end of the file, `file_len`, for an unknown size).
fn read_segment_start(cursor: &mut Cursor<&[u8]>, file_len: u64) -> Result<u64, BitvueError> {
    // Parse EBML header
    let id = read_element_id(cursor)?;
    if id != element_id::EBML {
        return Err(BitvueError::InvalidData(format!(
            "Not a valid EBML file: expected 0x{:X}, got 0x{:X}",
            element_id::EBML,
            id
        )));
    }

    let ebml_size = read_element_size(cursor)?;
    cursor.seek(SeekFrom::Current(ebml_size as i64))?; // Skip EBML header

    // Parse Segment
    let segment_id = read_element_id(cursor)?;
    if segment_id != element_id::SEGMENT {
        return Err(BitvueError::InvalidData(
            "Expected Segment element".to_string(),
        ));
    }

    // An unknown Segment size means "to the end of the file".
    Ok(match read_element_size_or_unknown(cursor)? {
        Some(size) => cursor.position().saturating_add(size),
        None => file_len,
    })
}

/// Parse the children of the Segment (Info, Tracks, Clusters; the rest is skipped) up to
/// `segment_end` or the end of the file, whichever comes first.
fn parse_segment(
    cursor: &mut Cursor<&[u8]>,
    segment_end: u64,
    file_len: u64,
    info: &mut MkvInfo,
) -> Result<(), BitvueError> {
    // SECURITY: Limit number of elements to prevent DoS via crafted files
    // with many small elements.
    let mut children = ChildCount::new("Segment");

    while cursor.position() < segment_end && cursor.position() < file_len {
        children.next()?;
        let element_id = read_element_id(cursor)?;
        let element_size = read_element_size_or_unknown(cursor)?;

        match (element_id, element_size) {
            // An unknown-size Cluster runs until the next Segment child.
            (element_id::CLUSTER, None) => {
                parse_cluster(cursor, file_len, true, info)?;
            }
            (_, None) => {
                return Err(BitvueError::InvalidData(
                    "element has an unknown size, which is only allowed for Segment and Cluster"
                        .to_string(),
                ));
            }
            (element_id::TRACKS, Some(size)) => {
                let element_end = cursor.position() + size;
                parse_tracks(cursor, element_end, info)?;
            }
            (element_id::INFO, Some(size)) => {
                let element_end = cursor.position() + size;
                parse_info(cursor, element_end, info)?;
            }
            (element_id::CLUSTER, Some(size)) => {
                let element_end = cursor.position() + size;
                parse_cluster(cursor, element_end, false, info)?;
            }
            (_, Some(size)) => {
                // Skip elements we do not read
                let element_end = cursor.position() + size;
                cursor.seek(SeekFrom::Start(element_end))?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
use self::{cluster::*, ebml::*};

#[cfg(test)]
mod tests;

/// Tests that do not depend on how element IDs are decoded (#248), plus spec-correct whole-file tests
/// that are `#[ignore]`d until the ID/size decoding is fixed.
#[cfg(test)]
mod element_tests;
