//! AV1 in MP4: an `aomenc` IVF clip from `test_data/` muxed into a single-track MP4 here, then read
//! back through the public API (the clips these tests used to need were never in the repository).

mod common;

use bitvue_formats::{detect_container_format, mp4, ContainerFormat};
use common::*;

fn av1_clip_as_mp4() -> (Vec<Vec<u8>>, Vec<u8>) {
    let frames: Vec<Vec<u8>> = ivf_frames(&fixture("av1_aomenc_testsrc2.ivf"))
        .into_iter()
        .map(|(_, f)| f)
        .collect();
    let refs: Vec<&[u8]> = frames.iter().map(Vec::as_slice).collect();
    let mp4 = av1_mp4(&refs);
    (frames, mp4)
}

/// Every temporal unit comes back byte for byte, borrowed from the input, in order.
#[test]
fn av1_samples_from_mp4_equal_the_ivf_frames() {
    let (frames, data) = av1_clip_as_mp4();
    assert!(frames.len() > 1);
    let samples = mp4::extract_av1_samples(&data).unwrap();
    assert_eq!(samples.len(), frames.len());
    for (sample, frame) in samples.iter().zip(&frames) {
        assert!(matches!(sample, std::borrow::Cow::Borrowed(_)));
        assert_eq!(sample.as_ref(), frame.as_slice());
    }
}

/// `parse_mp4` reports the brands, the codec, and one offset and size per sample.
#[test]
fn av1_mp4_structure() {
    let (frames, data) = av1_clip_as_mp4();
    let info = mp4::parse_mp4(&data).unwrap();
    assert_eq!(info.brand.as_deref(), Some("isom"));
    assert_eq!(info.compatible_brands, ["isom", "av01"]);
    assert_eq!(info.codec.as_deref(), Some("av01"));
    assert_eq!(info.sample_count, frames.len());
    let sizes: Vec<u32> = frames.iter().map(|f| f.len() as u32).collect();
    assert_eq!(info.sample_sizes, sizes);
    // ftyp (24 bytes) + mdat header (8), then the samples back to back
    let mut expected = Vec::new();
    let mut at = 32u64;
    for s in &sizes {
        expected.push(at);
        at += *s as u64;
    }
    assert_eq!(info.sample_offsets, expected);
}

/// The other extractors name the codec they found instead of returning AV1 data.
#[test]
fn avc_and_hevc_extractors_reject_av1() {
    let (_, data) = av1_clip_as_mp4();
    let err = mp4::extract_avc_samples(&data).unwrap_err().to_string();
    assert!(err.contains("H.264/AVC") && err.contains("av01"), "{err}");
    let err = mp4::extract_hevc_samples(&data).unwrap_err().to_string();
    assert!(err.contains("H.265/HEVC") && err.contains("av01"), "{err}");
}

/// Detected as MP4 from its bytes, whatever the file is called.
#[test]
fn av1_mp4_is_detected_as_mp4() {
    let (_, data) = av1_clip_as_mp4();
    let dir = tempfile::tempdir().unwrap();
    for name in ["clip.mp4", "clip.ivf", "clip"] {
        let path = dir.path().join(name);
        std::fs::write(&path, &data).unwrap();
        assert_eq!(
            detect_container_format(&path).unwrap(),
            ContainerFormat::MP4,
            "{name}"
        );
    }
}

bitvue_test_alloc::install!();
