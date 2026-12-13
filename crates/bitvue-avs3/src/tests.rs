//! Integration tests for the AVS3 parser.

use crate::frames::extract_avs3_frames;
use crate::nal::{scan_nal_units, Sci};

// ── NAL unit scanning ─────────────────────────────────────────────────────────

#[test]
fn scan_empty_buffer() {
    let units = scan_nal_units(&[]);
    assert!(units.is_empty());
}

#[test]
fn scan_no_start_codes() {
    let data = [0xAA, 0xBB, 0xCC, 0xDD];
    let units = scan_nal_units(&data);
    assert!(units.is_empty());
}

#[test]
fn scan_sequence_header_unit() {
    // Minimal synthetic AVS3 buffer: seq header + I-frame start code
    let data = [
        0x00, 0x00, 0x01, 0xB0, // seq header SCI
        0x20, 0x01, // profile=0x20 (Main8), level=1
        0xFF, 0xFF, // padding bytes
        0x00, 0x00, 0x01, 0xB3, // I-frame start
        0x00, 0xFF,
    ];
    let units = scan_nal_units(&data);
    assert_eq!(units.len(), 2);
    assert_eq!(units[0].sci, Sci::SequenceHeader);
    assert_eq!(units[1].sci, Sci::IFrame);
}

// ── Frame extraction ──────────────────────────────────────────────────────────

#[test]
fn extract_empty_buffer_returns_no_frames() {
    let result = extract_avs3_frames(&[], 0).unwrap();
    assert!(result.frames.is_empty());
    assert!(result.sequence_header.is_none());
    assert_eq!(result.parse_errors, 0);
}

#[test]
fn extract_respects_limit() {
    // Three I-frame start codes — limit to 2
    let mut data = Vec::new();
    for _ in 0..3 {
        // Minimal I-frame: SCI byte + 6 more bytes so the parser can read
        data.extend_from_slice(&[0x00, 0x00, 0x01, 0xB3]);
        // Add enough bytes for the bitreader to not hit EOF immediately
        data.extend_from_slice(&[0x00; 10]);
    }
    let result = extract_avs3_frames(&data, 2).unwrap();
    // May succeed or produce parse errors depending on synthetic data validity,
    // but frame count must not exceed limit.
    assert!(result.frames.len() <= 2);
}

// ── Overlay extraction ────────────────────────────────────────────────────────

#[test]
fn qp_grid_none_without_dimensions() {
    use crate::frames::Avs3Frame;
    use crate::overlay_extraction::extract_qp_grid;
    use crate::picture_header::PictureType;
    let frame = Avs3Frame {
        frame_index: 0,
        picture_type: PictureType::I,
        qp: Some(30),
        decode_order_index: 0,
        offset: 0,
        size: 100,
        data: vec![],
        esao_enable: Some(false),
        ccsao_enable: Some(false),
    };
    // No sequence header → no dimensions → None
    let grid = extract_qp_grid(&frame, None);
    assert!(grid.is_none());
}

#[test]
fn esao_map_none_when_disabled() {
    use crate::frames::Avs3Frame;
    use crate::overlay_extraction::extract_esao_map;
    use crate::picture_header::PictureType;

    let frame = Avs3Frame {
        frame_index: 0,
        picture_type: PictureType::I,
        qp: Some(30),
        decode_order_index: 0,
        offset: 0,
        size: 100,
        data: vec![],
        esao_enable: Some(false), // disabled
        ccsao_enable: Some(false),
    };
    assert!(extract_esao_map(&frame, None).is_none());
}
