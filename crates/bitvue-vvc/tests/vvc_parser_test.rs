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
//! Tests for VVC (H.266) parser

use bitvue_vvc::{parse_nal_units, NalUnitType};

#[test]
fn test_parse_vvc_nal_types() {
    // Test VVC NAL unit type identification
    // NAL unit type is in upper 5 bits of byte 1 (type << 3), temporal_id_plus1 = 1 below it
    let nal_types = vec![
        (0b00000001, NalUnitType::TrailNut), // 0 << 3: TRAIL_NUT
        (0b00001001, NalUnitType::StsaNut),  // 1 << 3: STSA_NUT
        (0b00111001, NalUnitType::IdrWRadl), // 7 << 3: IDR_W_RADL
        (0b01000001, NalUnitType::IdrNLp),   // 8 << 3: IDR_N_LP
        (0b01110001, NalUnitType::VpsNut),   // 14 << 3: VPS_NUT
        (0b01111001, NalUnitType::SpsNut),   // 15 << 3: SPS_NUT
        (0b10000001, NalUnitType::PpsNut),   // 16 << 3: PPS_NUT
    ];

    for (header_byte, expected_type) in nal_types {
        let mut data = vec![0x00, 0x00, 0x00, 0x01]; // Start code
        data.push(0x00); // NAL header byte 0
        data.push(header_byte); // NAL header byte 1 (type in upper 5 bits)
        data.push(0x80); // Payload

        let nal_units = parse_nal_units(&data).unwrap();
        assert_eq!(nal_units.len(), 1);
        assert_eq!(
            nal_units[0].header.nal_unit_type, expected_type,
            "NAL type mismatch for header {:08b}",
            header_byte
        );
    }
}

#[test]
fn test_parse_vvc_empty_data() {
    // Test empty data handling
    let data: Vec<u8> = vec![];
    let result = parse_nal_units(&data);
    assert!(result.is_ok(), "Empty data should parse successfully");
    assert!(
        result.unwrap().is_empty(),
        "Empty data should return empty vector"
    );
}

#[test]
fn test_vvc_idr_frame_detection() {
    // Test IDR frame detection
    let idr_with_radl = vec![0x00, 0x00, 0x00, 0x01, 0x00, 0b00111001, 0x80]; // IDR_W_RADL (7 << 3 | 1)
    let idr_no_lp = vec![0x00, 0x00, 0x00, 0x01, 0x00, 0b01000001, 0x80]; // IDR_N_LP (8 << 3 | 1)

    let result1 = parse_nal_units(&idr_with_radl);
    assert!(result1.is_ok());
    if let Ok(nal_units) = result1 {
        assert!(!nal_units.is_empty());
        assert_eq!(nal_units[0].header.nal_unit_type, NalUnitType::IdrWRadl);
    }

    let result2 = parse_nal_units(&idr_no_lp);
    assert!(result2.is_ok());
    if let Ok(nal_units) = result2 {
        assert!(!nal_units.is_empty());
        assert_eq!(nal_units[0].header.nal_unit_type, NalUnitType::IdrNLp);
    }
}

#[test]
fn test_vvc_parameter_set_detection() {
    // Test VPS, SPS, PPS detection
    let data = vec![
        0x00, 0x00, 0x00, 0x01, 0x00, 0b01110001, 0x80, // VPS (type 14 << 3 | 1)
        0x00, 0x00, 0x00, 0x01, 0x00, 0b01111001, 0x80, // SPS (type 15 << 3 | 1)
        0x00, 0x00, 0x00, 0x01, 0x00, 0b10000001, 0x80, // PPS (type 16 << 3 | 1)
    ];

    let result = parse_nal_units(&data);
    assert!(result.is_ok());
    let nal_units = result.unwrap();
    assert_eq!(nal_units.len(), 3, "Should parse 3 NAL units");
    assert_eq!(nal_units[0].header.nal_unit_type, NalUnitType::VpsNut);
    assert_eq!(nal_units[1].header.nal_unit_type, NalUnitType::SpsNut);
    assert_eq!(nal_units[2].header.nal_unit_type, NalUnitType::PpsNut);
}

#[test]
fn test_vvc_trail_frame_detection() {
    // Test trailing picture (most common frame type)
    // TRAIL_NUT (type 0); the header's last 3 bits (temporal_id_plus1) must not be 0
    let data = vec![0x00, 0x00, 0x00, 0x01, 0b00000000, 0x01];

    let result = parse_nal_units(&data);
    assert!(result.is_ok());
    let nal_units = result.unwrap();
    assert!(!nal_units.is_empty());
    assert_eq!(nal_units[0].header.nal_unit_type, NalUnitType::TrailNut);
    assert!(nal_units[0].is_vcl(), "TRAIL_NUT should be VCL");
}

bitvue_test_alloc::install!();
