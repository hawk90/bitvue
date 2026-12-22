#![allow(hidden_glob_reexports)]
#![allow(unreachable_code)]
#![allow(non_camel_case_types)]
#![allow(unused_assignments)]
#![allow(unused_parens)]
#![allow(unused_imports)]
#![allow(dead_code)]
#![allow(unused_variables)]
#![allow(unused_mut)]
#![allow(unused_comparisons)]
#![allow(unused_doc_comments)]
// Edge case tests for VVC slice and frame parsing
use bitvue_vvc::{parse_nal_header, parse_vvc, NalUnitType};

#[test]
fn test_parse_nal_header_empty_data() {
    let data: &[u8] = &[];
    let result = parse_nal_header(data);
    assert!(result.is_err());
}

#[test]
fn test_parse_nal_header_all_zeros() {
    let data = [0x00; 32];
    let result = parse_nal_header(&data);
    let e = result.unwrap_err().to_string();
    assert!(e.contains("nuh_temporal_id_plus1 is zero"), "{e}");
}

#[test]
fn test_parse_nal_header_all_ones() {
    let data = [0xFF; 32];
    let result = parse_nal_header(&data);
    let e = result.unwrap_err().to_string();
    assert!(e.contains("forbidden_zero_bit is not zero"), "{e}");
}

#[test]
fn test_parse_nal_header_single_byte() {
    let data = [0x80];
    let result = parse_nal_header(&data);
    let e = result.unwrap_err().to_string();
    assert!(e.contains("expected 2 bytes, got 1"), "{e}");
}

#[test]
fn test_parse_nal_header_two_bytes() {
    let data = [0x80, 0x00];
    let result = parse_nal_header(&data);
    let e = result.unwrap_err().to_string();
    assert!(e.contains("forbidden_zero_bit is not zero"), "{e}");
}

#[test]
fn test_parse_nal_header_with_trailing_zeros() {
    let mut data = vec![0u8; 64];
    data[0] = 0x80; // First slice segment flag

    let result = parse_nal_header(&data);
    let e = result.unwrap_err().to_string();
    assert!(e.contains("forbidden_zero_bit is not zero"), "{e}");
}

#[test]
fn test_parse_nal_header_with_trailing_ones() {
    let mut data = vec![0u8; 64];
    data[0] = 0x80;
    data[1..64].fill(0xFF);

    let result = parse_nal_header(&data);
    let e = result.unwrap_err().to_string();
    assert!(e.contains("forbidden_zero_bit is not zero"), "{e}");
}

#[test]
fn test_parse_nal_header_alternating_pattern() {
    let mut data = vec![0u8; 64];
    for (i, byte) in data.iter_mut().enumerate() {
        *byte = if i % 2 == 0 { 0xAA } else { 0x55 };
    }

    let result = parse_nal_header(&data);
    let e = result.unwrap_err().to_string();
    assert!(e.contains("forbidden_zero_bit is not zero"), "{e}");
}

#[test]
fn test_parse_nal_header_incrementing_data() {
    let mut data = vec![0u8; 64];
    for (i, byte) in data.iter_mut().enumerate() {
        *byte = i as u8;
    }

    let result = parse_nal_header(&data);
    // 00 01: layer 0, nal_unit_type 0 (TRAIL), nuh_temporal_id_plus1 1; the rest is not read.
    let h = result.unwrap();
    assert_eq!(
        (h.nal_unit_type, h.nuh_layer_id, h.nuh_temporal_id_plus1),
        (NalUnitType::TrailNut, 0, 1)
    );
}

#[test]
fn test_parse_vvc_empty_stream() {
    let data: &[u8] = &[];
    let stream = parse_vvc(data).unwrap();
    assert_eq!(stream.nal_units.len(), 0);
    assert_eq!(stream.frame_count(), 0);
}

#[test]
fn test_parse_vvc_no_start_codes() {
    let data = [0xFF, 0xFF, 0xFF];
    let stream = parse_vvc(&data).unwrap();
    assert_eq!(stream.nal_units.len(), 0);
}

#[test]
fn test_parse_vvc_only_start_codes() {
    let data = [0x00, 0x00, 0x01, 0x00, 0x00, 0x01];
    let stream = parse_vvc(&data).unwrap();
    // Back-to-back start codes with no payload between them: find_nal_units()
    // locates the second start code immediately at the first NAL's start
    // offset, producing a zero-length (start == end) span that
    // parse_nal_units() then discards. So no NAL units should be produced.
    assert_eq!(stream.nal_units.len(), 0);
}

#[test]
fn test_parse_vvc_malformed_nal() {
    // A 1-byte NAL unit (FF, then trailing zeros) is shorter than the header: skipped. A
    // 2-byte one with forbidden_zero_bit set fails the stream (as #1109 reports for H.265).
    let mut data = vec![0u8; 32];
    data[0..4].copy_from_slice(&[0x00, 0x00, 0x00, 0x01]);
    data[4] = 0xFF; // Invalid NAL type
    assert!(parse_vvc(&data).unwrap().nal_units.is_empty());
    data[5] = 0xFF;
    let e = parse_vvc(&data).unwrap_err().to_string();
    assert!(e.contains("forbidden_zero_bit is not zero"), "{e}");
}

#[test]
fn test_parse_vvc_very_long_nal() {
    let mut data = vec![0u8; 10000];
    data[0..4].copy_from_slice(&[0x00, 0x00, 0x00, 0x01]);
    data[4] = 0x20; // Slice NAL type
    for (i, byte) in data.iter_mut().enumerate().skip(5) {
        *byte = (i % 256) as u8;
    }

    let result = parse_vvc(&data);
    // 20 05: layer 32, nal_unit_type 0, nuh_temporal_id_plus1 5, then 9995 payload bytes
    // (no start code in 05 06 .. ff 00 01 ..: a single 00 before each 01).
    let stream = result.unwrap();
    assert_eq!(stream.nal_units.len(), 1);
    let n = &stream.nal_units[0];
    assert_eq!(
        (n.nal_type(), n.header.nuh_layer_id),
        (NalUnitType::TrailNut, 32)
    );
    assert_eq!(n.size, 9996);
}

#[test]
fn test_parse_vvc_all_zeros() {
    let data = [0x00; 128];
    let result = parse_vvc(&data);
    assert!(result.is_ok());
}

#[test]
fn test_parse_vvc_all_ones() {
    let data = [0xFF; 128];
    let result = parse_vvc(&data);
    assert!(result.is_ok());
}

#[test]
fn test_parse_vvc_consecutive_start_codes() {
    let data = [
        0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x01, 0x00, 0x00, 0x01,
    ];
    let result = parse_vvc(&data);
    assert!(result.is_ok());
}

#[test]
fn test_parse_vvc_mixed_start_code_lengths() {
    let data = [
        0x00, 0x00, 0x01, // 3-byte
        0x00, 0x00, 0x00, 0x01, // 4-byte
        0x00, 0x00, 0x01, // 3-byte
    ];
    let result = parse_vvc(&data);
    assert!(result.is_ok());
}

#[test]
fn test_parse_vvc_zero_temporal_id() {
    let mut data = vec![0u8; 32];
    data[0..4].copy_from_slice(&[0x00, 0x00, 0x00, 0x01]);
    // NAL header with zero temporal_id_plus1 (invalid)
    data[4] = 0x00; // nal_unit_type
    data[5] = 0x00; // nuh_layer_id
    data[6] = 0x00; // nuh_temporal_id_plus1 = 0 (invalid)

    let result = parse_vvc(&data);
    // The three bytes are a 00 00 00 run (trailing zeros): no NAL unit. With nal_unit_type
    // 15 and nuh_temporal_id_plus1 0 the header is read and rejected.
    assert!(result.unwrap().nal_units.is_empty());
    data[4..7].copy_from_slice(&[0x00, 15 << 3, 0x80]);
    let e = parse_vvc(&data).unwrap_err().to_string();
    assert!(e.contains("nuh_temporal_id_plus1 is zero"), "{e}");
}

bitvue_test_alloc::install!();
