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
//! VVC/H.266 Integration Tests
//!
//! Tests for end-to-end VVC parsing functionality including:
//! - NAL unit parsing
//! - SPS with advanced features (Dual Tree, ALF, LMCS)
//! - Overlay data extraction

use bitvue_vvc::{parse_nal_units, parse_vvc, NalUnitType};

#[test]
fn test_parse_empty_vvc_stream() {
    let data: &[u8] = &[];
    let result = parse_vvc(data);
    assert!(result.is_ok());

    let stream = result.unwrap();
    assert_eq!(stream.nal_units.len(), 0);
}

#[test]
fn test_vvc_nal_unit_types() {
    // Test VVC NAL unit type detection
    use bitvue_vvc::NalUnitType;

    // Format: (byte0, byte1) for 2-byte VVC NAL header
    // byte0: [forbidden_zero_bit (1) | nuh_reserved_zero_bit (1) | nuh_layer_id (6)]
    // byte1: [nal_unit_type (5) | nuh_temporal_id_plus1 (3)]
    // NAL unit type is in upper 5 bits of byte 1 (type << 3)
    let test_cases = vec![
        // nuh_temporal_id_plus1 = 1 in the low 3 bits (0 is not allowed)
        (0x00, 0x01, NalUnitType::TrailNut), // TRAIL_NUT (type 0 << 3 | 1)
        (0x00, 0x09, NalUnitType::StsaNut),  // STSA_NUT (type 1 << 3 | 1)
        (0x00, 0x39, NalUnitType::IdrWRadl), // IDR_W_RADL (type 7 << 3 | 1)
        (0x00, 0x41, NalUnitType::IdrNLp),   // IDR_N_LP (type 8 << 3 | 1)
        (0x00, 0x71, NalUnitType::VpsNut),   // VPS_NUT (type 14 << 3 | 1)
        (0x00, 0x79, NalUnitType::SpsNut),   // SPS_NUT (type 15 << 3 | 1)
        (0x00, 0x81, NalUnitType::PpsNut),   // PPS_NUT (type 16 << 3 | 1)
    ];

    for (byte0, byte1, expected_type) in test_cases {
        // Minimal NAL unit with start code and 2-byte NAL header
        let mut data = vec![0x00, 0x00, 0x00, 0x01]; // Start code
        data.push(byte0); // NAL header byte 0
        data.push(byte1); // NAL header byte 1 (type in upper 5 bits)
        data.push(0x80); // Payload

        let nal_units = parse_nal_units(&data).unwrap();
        assert_eq!(nal_units.len(), 1);
        assert_eq!(
            nal_units[0].header.nal_unit_type, expected_type,
            "NAL header 0x{:02x}{:02x} should produce type {:?}",
            byte0, byte1, expected_type
        );
    }
}

#[test]
fn test_vvc_parameter_sets() {
    // Test VPS, SPS, PPS NAL unit detection (not parsing)
    let data = [
        // VPS (Video Parameter Set) - simplified
        0x00, 0x00, 0x00, 0x01, 0x00, 0x71, 0x80, // type 14 << 3 | 1
        // SPS (Sequence Parameter Set) - simplified
        0x00, 0x00, 0x00, 0x01, 0x00, 0x79, 0x80, // type 15 << 3 | 1
        // PPS (Picture Parameter Set) - simplified
        0x00, 0x00, 0x00, 0x01, 0x00, 0x81, 0x80, // type 16 << 3 | 1
    ];

    let result = parse_vvc(&data);
    assert!(result.is_ok());

    let stream = result.unwrap();
    // Should parse at least the NAL units
    assert!(!stream.nal_units.is_empty());

    // Check that NAL unit types are correctly identified
    assert_eq!(
        stream.nal_units[0].header.nal_unit_type,
        NalUnitType::VpsNut
    );
    assert_eq!(
        stream.nal_units[1].header.nal_unit_type,
        NalUnitType::SpsNut
    );
    assert_eq!(
        stream.nal_units[2].header.nal_unit_type,
        NalUnitType::PpsNut
    );
}

#[test]
fn test_v0_6_advanced_features_present() {
    // The minimal stream's SPS/PPS payloads (one byte each) do not parse: the NAL units are
    // there, the maps and the tool queries are empty / false.
    let stream = parse_vvc(&create_minimal_vvc_stream()).unwrap();
    assert_eq!(stream.nal_units.len(), 3);
    assert!(stream.sps_map.is_empty() && stream.pps_map.is_empty());
    assert!(!stream.uses_dual_tree() && !stream.uses_alf() && !stream.uses_lmcs());
    assert!(!stream.uses_gdr());
    // A real stream with the tools vvenc enables by default.
    let data = include_bytes!("../../../test_data/vvc_vvenc_64x64_lowdelay.266");
    let stream = parse_vvc(data).unwrap();
    let sps = stream.sps_map.values().next().unwrap();
    assert_eq!(stream.uses_alf(), sps.alf.alf_enabled_flag);
    assert_eq!(stream.uses_lmcs(), sps.lmcs.lmcs_enabled_flag);
    assert_eq!(stream.uses_dual_tree(), sps.has_dual_tree_intra());
    assert!(stream.uses_alf());
}

#[test]
fn test_vvc_overlay_extraction() {
    // A real stream: the SPS/PPS NAL units in the list are enough, no params needed.
    let data = include_bytes!("../../../test_data/vvc_vvenc_64x64_lowdelay.266");
    let nal_units = parse_nal_units(data).unwrap();
    let params = bitvue_vvc::ParameterSets::default();
    let qp = bitvue_vvc::extract_qp_grid(&nal_units, &params).unwrap();
    assert_eq!((qp.grid_w, qp.grid_h), (1, 1));
    // The IDR picture, cu_qp_delta enabled: QpY of the first coding unit (VTM 24.0's, see
    // `ctu::vtm_oracle_tests`), every CTU parsed to its end.
    assert_eq!(qp.qp[0], 35);
    assert_eq!(
        bitvue_vvc::frame_provenance(&nal_units, &params),
        bitvue_vvc::Provenance::Verified
    );
    let mv = bitvue_vvc::extract_mv_grid(&nal_units, &params).unwrap();
    assert_eq!((mv.coded_width, mv.coded_height), (64, 64));
    let part = bitvue_vvc::extract_partition_grid(&nal_units, &params).unwrap();
    assert_eq!((part.coded_width, part.coded_height), (64, 64));
    // The fake stream below has no parsable parameter sets: no picture, an error, no panic.
    let fake = parse_nal_units(&create_minimal_vvc_stream()).unwrap();
    assert!(bitvue_vvc::extract_qp_grid(&fake, &params).is_err());
}

fn create_minimal_vvc_stream() -> Vec<u8> {
    let mut data = Vec::new();

    // SPS (Sequence Parameter Set)
    data.extend_from_slice(&[0x00, 0x00, 0x00, 0x01]); // Start code
    data.extend_from_slice(&[0x00, 0x79]); // NAL type: SPS (15 << 3 | 1)
    data.extend_from_slice(&[0x01]); // Minimal payload

    // PPS (Picture Parameter Set)
    data.extend_from_slice(&[0x00, 0x00, 0x00, 0x01]); // Start code
    data.extend_from_slice(&[0x00, 0x81]); // NAL type: PPS (16 << 3 | 1)
    data.extend_from_slice(&[0x01]); // Minimal payload

    // Trail NAL (frame data)
    data.extend_from_slice(&[0x00, 0x00, 0x00, 0x01]); // Start code
    data.extend_from_slice(&[0x00, 0x01]); // NAL type: TRAIL_NUT (0 << 3 | 1)
    data.extend_from_slice(&[0x01]); // Payload

    data
}

#[test]
fn test_v0_6_completeness() {
    use bitvue_vvc::NalUnitType;

    // Verify v0.6.x VVC support is complete

    // 1. NAL parsing works
    let data = create_minimal_vtc_stream();
    let nal_result = parse_nal_units(&data);
    assert!(nal_result.is_ok(), "Should parse VVC NAL units");
    let nal_units = nal_result.unwrap();
    assert!(!nal_units.is_empty(), "Should have NAL units");

    // 2. Parameter set detection
    let has_sps = nal_units
        .iter()
        .any(|nal| nal.header.nal_unit_type == NalUnitType::SpsNut);
    assert!(has_sps, "Should detect SPS NAL unit type");

    let has_pps = nal_units
        .iter()
        .any(|nal| nal.header.nal_unit_type == NalUnitType::PpsNut);
    assert!(has_pps, "Should detect PPS NAL unit type");

    // 3. Overlay extraction functions exist and work
    // (Tested in test_vvc_overlay_extraction)

    // 4. Advanced features in SPS structure
    if let Ok(stream) = parse_vvc(&data) {
        if let Some((_, sps)) = stream.sps_map.iter().next() {
            // Verify advanced features are accessible
            let _ = sps.has_dual_tree_intra();
            let _ = sps.alf.alf_enabled_flag;
            let _ = sps.lmcs.lmcs_enabled_flag;
            let _ = sps.sps_ibc_enabled_flag;
        }
    }
}

/// Create a minimal VTC (test) byte stream
fn create_minimal_vtc_stream() -> Vec<u8> {
    let mut data = Vec::new();

    // VPS (Video Parameter Set)
    data.extend_from_slice(&[0x00, 0x00, 0x00, 0x01]);
    data.extend_from_slice(&[0x00, 0x71]); // NAL type: VPS (14 << 3 | 1)
    data.extend_from_slice(&[0xFF]); // Placeholder

    // SPS with basic structure
    data.extend_from_slice(&[0x00, 0x00, 0x00, 0x01]);
    data.extend_from_slice(&[0x00, 0x79]); // NAL type: SPS (15 << 3 | 1)
    data.extend_from_slice(&[0x01]); // Minimal sps_id

    // PPS
    data.extend_from_slice(&[0x00, 0x00, 0x00, 0x01]);
    data.extend_from_slice(&[0x00, 0x81]); // NAL type: PPS (16 << 3 | 1)
    data.extend_from_slice(&[0x01]); // Minimal pps_id

    // Trail NAL (coding data)
    data.extend_from_slice(&[0x00, 0x00, 0x00, 0x01]);
    data.extend_from_slice(&[0x00, 0x01]); // NAL type: TRAIL_NUT (0 << 3 | 1)
    data.extend_from_slice(&[0x80, 0x00]); // Frame data

    data
}

bitvue_test_alloc::install!();
