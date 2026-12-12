//! bitvue-formats: Container format parsers for bitvue
//!
//! This crate provides parsers for container formats (MP4, MKV, TS) with zero external
//! dependencies beyond the Rust standard library.
//!

// Allow clippy warnings common in parser code
#![allow(clippy::field_reassign_with_default)]
#![allow(clippy::too_many_arguments)]
#![allow(clippy::doc_overindented_list_items)]
#![allow(clippy::useless_conversion)]
//! # Supported Formats
//!
//! - **MP4** (ISO Base Media File Format) - For extracting video samples (AV1, H.264, H.265)
//! - **MKV** (Matroska) - For extracting video samples (AV1, H.264, H.265)
//! - **TS** (MPEG-2 Transport Stream) - For extracting video samples (AV1, H.264, H.265)
//!
//! # Supported Codecs
//!
//! ## Phase 12A (Current)
//! - **AV1**: Fully supported in MP4, MKV, TS
//! - **H.264/AVC**: Sample extraction from MP4 (avc1/avc3) and MKV (V_MPEG4/ISO/AVC)
//! - **H.265/HEVC**: Sample extraction from MP4 (hev1/hvc1) and MKV (V_MPEGH/ISO/HEVC)
//!
//! ## Phase 12B/C (Planned)
//! - **H.264/AVC**: Full TS parsing with PMT stream type detection
//! - **H.265/HEVC**: Full TS parsing with PMT stream type detection
//!
//! # Examples
//!
//! ## Extract AV1 samples
//! ```no_run
//! use bitvue_formats::mp4;
//! use std::fs;
//!
//! let data = fs::read("video.mp4").unwrap();
//! let samples = mp4::extract_av1_samples(&data).unwrap();
//! println!("Extracted {} AV1 samples", samples.len());
//! ```
//!
//! ## Extract H.264 samples
//! ```no_run
//! use bitvue_formats::mp4;
//! use std::fs;
//!
//! let data = fs::read("video_h264.mp4").unwrap();
//! let samples = mp4::extract_avc_samples(&data).unwrap();
//! println!("Extracted {} H.264 samples", samples.len());
//! ```
//!
//! ## Extract H.265 samples
//! ```no_run
//! use bitvue_formats::mkv;
//! use std::fs;
//!
//! let data = fs::read("video_hevc.mkv").unwrap();
//! let samples = mkv::extract_hevc_samples(&data).unwrap();
//! println!("Extracted {} H.265 samples", samples.len());
//! ```

/// Most samples one track may hold, the same in every container: MP4 sample tables (all `stsz`,
/// `stts`, `ctts` boxes and fragments of the track together), MKV frames (laced ones counted one
/// by one) and TS samples (as each function lists them: PES packets, access units or NAL units).
/// Past it parsing is an error, not a silent cut. 1 000 000 samples is over 9 hours at 30 fps;
/// an MP4 track's tables at the limit hold about 36 MB (#892, raised from 100 000, which refused
/// MP4 tracks of 56 minutes at 30 fps).
pub const MAX_SAMPLES_PER_TRACK: usize = 1_000_000;

/// Appends one sample of a track, or fails when the track already holds
/// [`MAX_SAMPLES_PER_TRACK`]; `what` names the track in the error.
pub(crate) fn push_sample<T>(
    samples: &mut Vec<T>,
    sample: T,
    what: &str,
) -> Result<(), bitvue_engine::BitvueError> {
    if samples.len() >= MAX_SAMPLES_PER_TRACK {
        return Err(bitvue_engine::BitvueError::InvalidData(format!(
            "{what} has more than {MAX_SAMPLES_PER_TRACK} samples"
        )));
    }
    samples.push(sample);
    Ok(())
}

pub mod container;
pub mod ivf_writer;
pub mod mkv;
pub mod mp4;
pub mod ts;

// Re-export main types and functions
pub use container::{detect_container_format, is_supported_format, ContainerFormat};
pub use ivf_writer::IvfWriter;
pub use mkv::MkvInfo;
pub use mp4::{BoxHeader, Mp4Info};
pub use ts::{TsInfo, VideoSample};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn push_sample_stops_at_the_track_limit() {
        let mut samples = vec![(); MAX_SAMPLES_PER_TRACK - 1];
        push_sample(&mut samples, (), "track").unwrap();
        assert_eq!(samples.len(), MAX_SAMPLES_PER_TRACK);
        let err = push_sample(&mut samples, (), "MKV track 3").unwrap_err();
        assert_eq!(
            err.to_string(),
            "Invalid data: MKV track 3 has more than 1000000 samples"
        );
        assert_eq!(samples.len(), MAX_SAMPLES_PER_TRACK);
    }
}

#[cfg(test)]
bitvue_test_alloc::install!();
