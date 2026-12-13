//! MPEG-2 Transport Stream (TS) demuxer
//!
//! Parses MPEG-2 TS files to extract AV1 video streams.
//! TS is widely used in broadcasting and streaming (HLS, MPEG-DASH).
//!
//! Reference: ISO/IEC 13818-1 (MPEG-2 Systems)

mod annex_b;
mod packet;
mod pes;
mod psi;

use annex_b::{
    extract_nals_for_pid, extract_video_samples_for_pid, group_access_units, is_avc_aud,
    is_avc_keyframe, is_hevc_aud, is_hevc_keyframe,
};
use packet::{TS_PACKET_SIZE, TS_SYNC_BYTE};
use pes::{for_each_pes, parse_pes};
use psi::{program_streams, video_pid_for, TsVideoCodec};

use crate::push_sample;
use bitvue_engine::Result;

/// The track's name in the error past [`crate::MAX_SAMPLES_PER_TRACK`].
const TS_VIDEO: &str = "TS video stream";

/// A video sample extracted from a TS stream
#[derive(Debug, Clone)]
pub struct VideoSample {
    /// Byte offset of this sample in the concatenation of all samples of the stream
    pub offset: usize,
    /// Size of the sample in bytes
    pub size: usize,
    /// Presentation timestamp (90 kHz clock)
    pub pts: Option<u64>,
    /// Decode timestamp (90 kHz clock)
    pub dts: Option<u64>,
    /// Whether this is a keyframe (IDR for H.264, IRAP for HEVC)
    pub key_frame: bool,
    /// Sample bytes: the whole access unit in Annex B form (4-byte start codes) when it comes from
    /// `extract_*_video_samples`
    pub data: Vec<u8>,
}

/// TS demuxer information
#[derive(Debug)]
pub struct TsInfo {
    /// Video stream PID
    pub video_pid: Option<u16>,
    /// Number of samples extracted
    pub sample_count: usize,
    /// AV1 samples (OBU data)
    pub samples: Vec<Vec<u8>>,
    /// Presentation timestamp (90 kHz) of each sample; `None` for a PES without a PTS (it used
    /// to be stamped 0, which could not be told from a real 0, #892)
    pub timestamps: Vec<Option<u64>>,
}

/// Check if data is a TS file
pub fn is_ts(data: &[u8]) -> bool {
    if data.len() < TS_PACKET_SIZE {
        return false;
    }

    // Check first sync byte
    if data[0] != TS_SYNC_BYTE {
        return false;
    }

    // Check second packet sync byte (if exists)
    if data.len() >= TS_PACKET_SIZE * 2 {
        return data[TS_PACKET_SIZE] == TS_SYNC_BYTE;
    }

    true
}

/// Extract AV1 samples from TS file
pub fn extract_av1_samples(data: &[u8]) -> Result<Vec<Vec<u8>>> {
    let info = parse_ts(data)?;
    Ok(info.samples)
}

/// Extract H.264/AVC samples from TS file.
///
/// Reassembles the PES packets of the selected video stream (see the crate's track-selection
/// rule) when it is H.264 (stream type 0x1B), and extracts individual NAL units by splitting on
/// Annex B start codes (0x000001 / 0x00000001).
///
/// Returns a `Vec<Vec<u8>>` where each inner Vec is one raw NAL unit payload
/// with start codes stripped. When the selected video stream is not H.264 (or there is none),
/// the list is empty rather than an error, so callers can tell "no stream" from "parse failure".
pub fn extract_avc_samples(data: &[u8]) -> Result<Vec<Vec<u8>>> {
    nal_units_of(data, TsVideoCodec::Avc, is_avc_keyframe)
}

/// Extract H.265/HEVC samples from TS file: as [`extract_avc_samples`], for a selected video
/// stream of stream type 0x24.
pub fn extract_hevc_samples(data: &[u8]) -> Result<Vec<Vec<u8>>> {
    nal_units_of(data, TsVideoCodec::Hevc, is_hevc_keyframe)
}

/// Extract H.264/AVC video samples: one `VideoSample` per access unit (coded picture).
///
/// Unlike `extract_avc_samples`, which lists NAL units, each sample holds all NAL units of one
/// picture (Annex B, 4-byte start codes) with its PTS/DTS and key-frame flag, so
/// `result.len()` is the frame count.
pub fn extract_avc_video_samples(data: &[u8]) -> Result<Vec<VideoSample>> {
    access_units_of(data, TsVideoCodec::Avc, is_avc_keyframe, is_avc_aud)
}

/// Extract H.265/HEVC video samples: one `VideoSample` per access unit (coded picture).
///
/// Unlike `extract_hevc_samples`, which lists NAL units, each sample holds all NAL units of one
/// picture (Annex B, 4-byte start codes) with its PTS/DTS and key-frame flag, so
/// `result.len()` is the frame count.
pub fn extract_hevc_video_samples(data: &[u8]) -> Result<Vec<VideoSample>> {
    access_units_of(data, TsVideoCodec::Hevc, is_hevc_keyframe, is_hevc_aud)
}

/// The NAL units of the selected video stream when it is `codec` (none otherwise).
fn nal_units_of(
    data: &[u8],
    codec: TsVideoCodec,
    is_keyframe: fn(&[u8]) -> bool,
) -> Result<Vec<Vec<u8>>> {
    let Some(video_pid) = video_pid_for(&program_streams(data)?, codec) else {
        return Ok(Vec::new());
    };
    let samples = extract_video_samples_for_pid(data, video_pid, is_keyframe)?;
    Ok(samples.into_iter().map(|s| s.data).collect())
}

/// The access units of the selected video stream when it is `codec` (none otherwise).
fn access_units_of(
    data: &[u8],
    codec: TsVideoCodec,
    is_keyframe: fn(&[u8]) -> bool,
    is_aud: fn(&[u8]) -> bool,
) -> Result<Vec<VideoSample>> {
    let Some(video_pid) = video_pid_for(&program_streams(data)?, codec) else {
        return Ok(Vec::new());
    };
    let nals = extract_nals_for_pid(data, video_pid, is_keyframe)?;
    Ok(group_access_units(nals, is_aud))
}

/// AV1 samples and their PTS.
type Av1Samples = (Vec<Vec<u8>>, Vec<Option<u64>>);

/// Extract the AV1 samples of `video_pid`: one per PES packet that parses and carries a payload.
fn extract_pes_packets(data: &[u8], video_pid: u16) -> Result<Av1Samples> {
    let mut samples = Vec::new();
    let mut timestamps = Vec::new();
    for_each_pes(data, video_pid, |buffer| {
        // A PES that does not parse, or that carries no payload, is not a sample (a zero-length
        // one would count as a temporal unit, #887).
        if let Ok(pes) = parse_pes(buffer) {
            if !pes.payload.is_empty() {
                push_sample(&mut samples, pes.payload, TS_VIDEO)?;
                timestamps.push(pes.pts);
            }
        }
        Ok(())
    })?;
    Ok((samples, timestamps))
}

/// Parse TS file and extract its AV1 video stream: the selected video stream (see the crate's
/// track-selection rule) when it is AV1. Otherwise `video_pid` is `None` and there are no
/// samples.
pub fn parse_ts(data: &[u8]) -> Result<TsInfo> {
    let Some(video_pid) = video_pid_for(&program_streams(data)?, TsVideoCodec::Av1) else {
        return Ok(TsInfo {
            video_pid: None,
            sample_count: 0,
            samples: Vec::new(),
            timestamps: Vec::new(),
        });
    };

    let (samples, timestamps) = extract_pes_packets(data, video_pid)?;

    Ok(TsInfo {
        video_pid: Some(video_pid),
        sample_count: samples.len(),
        samples,
        timestamps,
    })
}

#[cfg(test)]
use self::{annex_b::*, packet::*, pes::*, psi::*};

#[cfg(test)]
mod tests;

/// Stream-level tests: build TS packets / PSI sections / PES packets by hand and run the demux paths on them.
#[cfg(test)]
mod stream_tests;
