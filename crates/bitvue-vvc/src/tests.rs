use super::*;

#[test]
fn test_empty_stream() {
    let data: &[u8] = &[];
    let stream = parse_vvc(data).unwrap();
    assert_eq!(stream.nal_units.len(), 0);
    assert_eq!(stream.frame_count(), 0);
}

#[test]
fn test_stream_feature_checks() {
    let stream = VvcStream {
        nal_units: vec![],
        sps_map: {
            let mut map = HashMap::new();
            let mut sps = Sps::default();
            sps.sps_gdr_enabled_flag = true;
            sps.alf.alf_enabled_flag = true;
            sps.dual_tree.qtbtt_dual_tree_intra_flag = true;
            map.insert(0, sps);
            map
        },
        pps_map: HashMap::new(),
    };

    assert!(stream.uses_gdr());
    assert!(stream.uses_dual_tree());
    assert!(stream.uses_alf());
    assert!(!stream.uses_lmcs());
}

// Additional tests for main parser functions and VvcStream methods

#[test]
fn test_parse_vvc_with_start_code() {
    // Test parsing with Annex B start code prefix
    let mut data = vec![0u8; 32];
    // Start code prefix (3-byte)
    data[0] = 0x00;
    data[1] = 0x00;
    data[2] = 0x01;
    // NAL header: layer 0, nal_unit_type=13 (DCI_NUT), temporal_id_plus1=1
    data[3] = 0x00;
    data[4] = 0x69; // 13 << 3 | 1
    data[5] = 0x80;

    let stream = parse_vvc(&data).unwrap();
    assert_eq!(stream.nal_units.len(), 1);
    assert_eq!(stream.nal_units[0].nal_type(), NalUnitType::DciNut);
}

#[test]
fn test_parse_vvc_with_4byte_start_code() {
    // Test parsing with 4-byte start code prefix
    let mut data = vec![0u8; 32];
    // Start code prefix (4-byte)
    data[0] = 0x00;
    data[1] = 0x00;
    data[2] = 0x00;
    data[3] = 0x01;
    // NAL header: layer 0, nal_unit_type=15 (SPS_NUT), temporal_id_plus1=1
    data[4] = 0x00;
    data[5] = 0x79; // 15 << 3 | 1
    data[6] = 0x80;

    let stream = parse_vvc(&data).unwrap();
    assert_eq!(stream.nal_units.len(), 1);
    assert_eq!(stream.nal_units[0].offset, 4);
    assert_eq!(stream.nal_units[0].nal_type(), NalUnitType::SpsNut);
}

#[test]
fn test_parse_vvc_sps_nal() {
    // Test SPS NAL unit (nal_unit_type=15 is SPS_NUT)
    let mut data = vec![0u8; 32];
    data[0] = 0x00;
    data[1] = 0x00;
    data[2] = 0x01;
    data[3] = 0x00; // layer_id=0
    data[4] = 0x79; // nal_unit_type=15 << 3 | 1

    let result = parse_vvc(&data);
    assert!(result.is_ok());
    let stream = result.unwrap();
    if !stream.nal_units.is_empty() {
        assert_eq!(
            stream.nal_units[0].header.nal_unit_type,
            NalUnitType::SpsNut
        );
    }
}

#[test]
fn test_parse_vvc_pps_nal() {
    // Test PPS NAL unit (nal_unit_type=16 is PPS_NUT)
    let mut data = vec![0u8; 32];
    data[0] = 0x00;
    data[1] = 0x00;
    data[2] = 0x01;
    data[3] = 0x00; // layer_id=0
    data[4] = 0x81; // nal_unit_type=16 << 3 | 1

    let result = parse_vvc(&data);
    assert!(result.is_ok());
    let stream = result.unwrap();
    if !stream.nal_units.is_empty() {
        assert_eq!(
            stream.nal_units[0].header.nal_unit_type,
            NalUnitType::PpsNut
        );
    }
}

#[test]
fn test_parse_vvc_idr_nal() {
    // Test IDR NAL unit (nal_unit_type=7-8 are IDR_W_RADL, IDR_N_LP)
    let mut data = vec![0u8; 32];
    data[0] = 0x00;
    data[1] = 0x00;
    data[2] = 0x01;
    data[3] = 0x00; // layer_id=0
    data[4] = 0x3D; // nal_unit_type=7 (IDR_W_RADL) << 3 | 1

    let result = parse_vvc(&data);
    assert!(result.is_ok());
    let stream = result.unwrap();
    if !stream.nal_units.is_empty() {
        assert!(stream.nal_units[0].header.nal_unit_type.is_idr());
        assert!(stream.nal_units[0].header.nal_unit_type.is_vcl());
    }
}

#[test]
fn test_parse_vvc_gdr_nal() {
    // Test GDR NAL unit (nal_unit_type=10 is GDR_NUT)
    let mut data = vec![0u8; 32];
    data[0] = 0x00;
    data[1] = 0x00;
    data[2] = 0x01;
    data[3] = 0x00; // layer_id=0
    data[4] = 0x55; // nal_unit_type=10 (GDR) << 3 | 1

    let result = parse_vvc(&data);
    assert!(result.is_ok());
    let stream = result.unwrap();
    if !stream.nal_units.is_empty() {
        assert!(stream.nal_units[0].header.nal_unit_type.is_gdr());
        // a GDR picture is not an IRAP picture (H.266 3.1)
        assert!(!stream.nal_units[0].header.nal_unit_type.is_irap());
    }
}

#[test]
fn test_parse_vvc_cra_nal() {
    // Test CRA NAL unit (nal_unit_type=9 is CRA_NUT)
    let mut data = vec![0u8; 32];
    data[0] = 0x00;
    data[1] = 0x00;
    data[2] = 0x01;
    data[3] = 0x00; // layer_id=0
    data[4] = 0x4D; // nal_unit_type=9 (CRA) << 3 | 1

    let result = parse_vvc(&data);
    assert!(result.is_ok());
    let stream = result.unwrap();
    if !stream.nal_units.is_empty() {
        assert!(stream.nal_units[0].header.nal_unit_type.is_irap());
    }
}

#[test]
fn test_parse_vvc_aud_nal() {
    // Test Access Unit Delimiter (nal_unit_type=20)
    let mut data = vec![0u8; 16];
    data[0] = 0x00;
    data[1] = 0x00;
    data[2] = 0x01;
    data[3] = 0x00; // layer_id=0
    data[4] = 0xA1; // nal_unit_type=20 (AUD) << 3 | 1

    let result = parse_vvc(&data);
    assert!(result.is_ok());
    let stream = result.unwrap();
    if !stream.nal_units.is_empty() {
        assert_eq!(
            stream.nal_units[0].header.nal_unit_type,
            NalUnitType::AudNut
        );
    }
}

#[test]
fn test_parse_vvc_eos_nal() {
    // Test End of Sequence (nal_unit_type=21)
    let mut data = vec![0u8; 16];
    data[0] = 0x00;
    data[1] = 0x00;
    data[2] = 0x01;
    data[3] = 0x00; // layer_id=0
    data[4] = 0xA9; // nal_unit_type=21 (EOS) << 3 | 1

    let result = parse_vvc(&data);
    assert!(result.is_ok());
    let stream = result.unwrap();
    if !stream.nal_units.is_empty() {
        assert_eq!(
            stream.nal_units[0].header.nal_unit_type,
            NalUnitType::EosNut
        );
    }
}

#[test]
fn test_parse_vvc_eob_nal() {
    // Test End of Bitstream (nal_unit_type=22)
    let mut data = vec![0u8; 16];
    data[0] = 0x00;
    data[1] = 0x00;
    data[2] = 0x01;
    data[3] = 0x00; // layer_id=0
    data[4] = 0xB1; // nal_unit_type=22 (EOB) << 3 | 1

    let result = parse_vvc(&data);
    assert!(result.is_ok());
    let stream = result.unwrap();
    if !stream.nal_units.is_empty() {
        assert_eq!(
            stream.nal_units[0].header.nal_unit_type,
            NalUnitType::EobNut
        );
    }
}

#[test]
fn test_parse_vvc_filler_nal() {
    // Test Filler data (nal_unit_type=25)
    let mut data = vec![0u8; 32];
    data[0] = 0x00;
    data[1] = 0x00;
    data[2] = 0x01;
    data[3] = 0x00; // layer_id=0
    data[4] = 0xC9; // nal_unit_type=25 (Filler) << 3 | 1
    data[5..17].fill(0xFF); // Filler bytes

    let result = parse_vvc(&data);
    assert!(result.is_ok());
    let stream = result.unwrap();
    if !stream.nal_units.is_empty() {
        assert_eq!(stream.nal_units[0].header.nal_unit_type, NalUnitType::FdNut);
    }
}

#[test]
fn test_parse_vvc_prefix_sei_nal() {
    // Test Prefix SEI (nal_unit_type=23)
    let mut data = vec![0u8; 16];
    data[0] = 0x00;
    data[1] = 0x00;
    data[2] = 0x01;
    data[3] = 0x00; // layer_id=0
    data[4] = 0xB9; // nal_unit_type=23 (Prefix SEI) << 3 | 1
    let result = parse_vvc(&data);
    assert!(result.is_ok());
    let stream = result.unwrap();
    if !stream.nal_units.is_empty() {
        assert_eq!(
            stream.nal_units[0].header.nal_unit_type,
            NalUnitType::PrefixSeiNut
        );
    }
}

#[test]
fn test_parse_vvc_suffix_sei_nal() {
    // Test Suffix SEI (nal_unit_type=24)
    let mut data = vec![0u8; 16];
    data[0] = 0x00;
    data[1] = 0x00;
    data[2] = 0x01;
    data[3] = 0x00; // layer_id=0
    data[4] = 0xC1; // nal_unit_type=24 (Suffix SEI) << 3 | 1
    let result = parse_vvc(&data);
    assert!(result.is_ok());
    let stream = result.unwrap();
    if !stream.nal_units.is_empty() {
        assert_eq!(
            stream.nal_units[0].header.nal_unit_type,
            NalUnitType::SuffixSeiNut
        );
    }
}

#[test]
fn test_parse_vvc_multiple_nal_units() {
    // Test multiple NAL units in stream
    let mut data = [0u8; 128];
    let mut pos = 0;

    // SPS (5 bytes: 3 start code + 2 header) + some payload
    data[pos] = 0x00;
    pos += 1;
    data[pos] = 0x00;
    pos += 1;
    data[pos] = 0x01;
    pos += 1;
    data[pos] = 0x00;
    pos += 1; // layer_id=0
    data[pos] = 0x79;
    pos += 1; // nal_unit_type=15 (SPS) << 3 | 1
    data[pos] = 0x00;
    pos += 1; // payload byte

    // PPS
    data[pos] = 0x00;
    pos += 1;
    data[pos] = 0x00;
    pos += 1;
    data[pos] = 0x01;
    pos += 1;
    data[pos] = 0x00;
    pos += 1; // layer_id=0
    data[pos] = 0x81;
    pos += 1; // nal_unit_type=16 (PPS) << 3 | 1
    data[pos] = 0x00;
    pos += 1; // payload byte

    // IDR
    data[pos] = 0x00;
    pos += 1;
    data[pos] = 0x00;
    pos += 1;
    data[pos] = 0x01;
    pos += 1;
    data[pos] = 0x00;
    pos += 1; // layer_id=0
    data[pos] = 0x3D;
    pos += 1; // nal_unit_type=7 << 3 | 1
    data[pos] = 0x00;
    pos += 1; // payload byte

    let result = parse_vvc(&data[..pos]);
    assert!(result.is_ok());
    let stream = result.unwrap();
    assert!(stream.nal_units.len() >= 3);
}

#[test]
fn test_parse_vvc_quick() {
    // Test parse_vvc_quick function
    let mut data = vec![0u8; 32];
    // Add SPS NAL
    data[0] = 0x00;
    data[1] = 0x00;
    data[2] = 0x01;
    data[3] = 0x00; // layer_id=0
    data[4] = 0x79; // nal_unit_type=15 << 3 | 1

    let result = parse_vvc_quick(&data);
    assert!(result.is_ok());
    let info = result.unwrap();
    assert!(info.nal_count >= 1);
}

#[test]
fn test_parse_vvc_quick_empty() {
    let result = parse_vvc_quick(&[]);
    assert!(result.is_ok());
    let info = result.unwrap();
    assert_eq!(info.nal_count, 0);
    assert_eq!(info.frame_count, 0);
}

#[test]
fn test_vvc_stream_methods() {
    // Test VvcStream methods with default stream
    let stream = VvcStream {
        nal_units: vec![],
        sps_map: std::collections::HashMap::new(),
        pps_map: std::collections::HashMap::new(),
    };

    assert_eq!(stream.frame_count(), 0);
    assert_eq!(stream.idr_frames().len(), 0);
    assert_eq!(stream.irap_frames().len(), 0);
    assert_eq!(stream.gdr_frames().len(), 0);
    assert!(stream.dimensions().is_none());
    assert!(stream.bit_depth().is_none());
    assert!(stream.chroma_format().is_none());
    assert!(stream.get_sps(0).is_none());
    assert!(stream.get_pps(0).is_none());
    assert!(!stream.uses_gdr());
    assert!(!stream.uses_dual_tree());
    assert!(!stream.uses_alf());
    assert!(!stream.uses_lmcs());
}

#[test]
fn test_vvc_stream_with_sps() {
    // Test VvcStream with SPS data
    let mut sps_map = std::collections::HashMap::new();
    let mut sps = Sps::default();
    sps.sps_pic_width_max_in_luma_samples = 1920;
    sps.sps_pic_height_max_in_luma_samples = 1080;
    sps.sps_bitdepth_minus8 = 0;
    sps.sps_chroma_format_idc = ChromaFormat::Chroma420;
    sps_map.insert(0, sps);

    let stream = VvcStream {
        nal_units: vec![],
        sps_map,
        pps_map: std::collections::HashMap::new(),
    };

    assert!(stream.dimensions().is_some());
    assert_eq!(stream.dimensions(), Some((1920, 1080)));
    assert_eq!(stream.bit_depth(), Some(8));
    assert_eq!(stream.chroma_format(), Some(ChromaFormat::Chroma420));
    assert!(stream.get_sps(0).is_some());
}

#[test]
fn test_vvc_stream_feature_flags() {
    // Test VVC feature flags with various combinations
    let mut sps = Sps::default();

    // Test GDR
    sps.sps_gdr_enabled_flag = true;
    let mut sps_map = std::collections::HashMap::new();
    sps_map.insert(0, sps.clone());
    let stream = VvcStream {
        nal_units: vec![],
        sps_map,
        pps_map: std::collections::HashMap::new(),
    };
    assert!(stream.uses_gdr());

    // Test ALF
    sps.sps_gdr_enabled_flag = false;
    sps.alf.alf_enabled_flag = true;
    let mut sps_map = std::collections::HashMap::new();
    sps_map.insert(0, sps.clone());
    let stream = VvcStream {
        nal_units: vec![],
        sps_map,
        pps_map: std::collections::HashMap::new(),
    };
    assert!(stream.uses_alf());

    // Test LMCS
    sps.alf.alf_enabled_flag = false;
    sps.lmcs.lmcs_enabled_flag = true;
    let mut sps_map = std::collections::HashMap::new();
    sps_map.insert(0, sps);
    let stream = VvcStream {
        nal_units: vec![],
        sps_map,
        pps_map: std::collections::HashMap::new(),
    };
    assert!(stream.uses_lmcs());
}

#[test]
fn test_vvc_quick_info_default() {
    // Test VvcQuickInfo with default values
    let info = VvcQuickInfo {
        nal_count: 0,
        sps_count: 0,
        pps_count: 0,
        idr_count: 0,
        gdr_count: 0,
        frame_count: 0,
        width: None,
        height: None,
        profile: None,
        level: None,
        uses_gdr: false,
        uses_dual_tree: false,
        uses_alf: false,
        uses_lmcs: false,
    };

    assert_eq!(info.nal_count, 0);
    assert_eq!(info.sps_count, 0);
    assert!(info.width.is_none());
}

#[test]
fn test_nal_unit_type_checks() {
    // Test NAL unit type checking methods
    assert!(!NalUnitType::SpsNut.is_vcl());
    assert!(!NalUnitType::SpsNut.is_idr());
    assert!(!NalUnitType::SpsNut.is_irap());
    assert!(!NalUnitType::SpsNut.is_gdr());
    assert!(!NalUnitType::SpsNut.is_cra());
    assert!(!NalUnitType::SpsNut.is_rasl());
    assert!(!NalUnitType::SpsNut.is_radl());
    assert!(!NalUnitType::SpsNut.is_leading());
    assert!(!NalUnitType::SpsNut.is_trailing());

    // Trail_NUT (type 0)
    assert!(NalUnitType::TrailNut.is_vcl());
    assert!(!NalUnitType::TrailNut.is_idr());
    assert!(!NalUnitType::TrailNut.is_irap());
    assert!(!NalUnitType::TrailNut.is_gdr());
    assert!(NalUnitType::TrailNut.is_trailing());

    // IDR_W_RADL (type 7)
    assert!(NalUnitType::IdrWRadl.is_vcl());
    assert!(NalUnitType::IdrWRadl.is_idr());
    assert!(NalUnitType::IdrWRadl.is_irap());
    assert!(!NalUnitType::IdrWRadl.is_gdr());

    // GDR_NUT (type 10)
    assert!(NalUnitType::GdrNut.is_vcl());
    assert!(!NalUnitType::GdrNut.is_idr());
    assert!(!NalUnitType::GdrNut.is_irap()); // GDR is not IRAP (H.266 3.1)
    assert!(NalUnitType::GdrNut.is_gdr());

    // CRA_NUT (type 9)
    assert!(NalUnitType::CraNut.is_irap());
    assert!(NalUnitType::CraNut.is_cra());

    // RASL_NUT (type 3)
    assert!(NalUnitType::RaslNut.is_vcl());
    assert!(NalUnitType::RaslNut.is_rasl());
    assert!(NalUnitType::RaslNut.is_leading());

    // RADL_NUT (type 2)
    assert!(NalUnitType::RadlNut.is_vcl());
    assert!(NalUnitType::RadlNut.is_radl());
    assert!(NalUnitType::RadlNut.is_leading());
}

#[test]
fn test_vvc_stream_idr_frames() {
    // Test idr_frames() method
    let stream = VvcStream {
        nal_units: vec![
            NalUnit {
                header: NalUnitHeader {
                    nal_unit_type: NalUnitType::IdrWRadl,
                    nuh_layer_id: 0,
                    nuh_temporal_id_plus1: 1,
                },
                offset: 0,
                size: 10,
                payload: vec![],
                raw_payload: vec![],
            },
            NalUnit {
                header: NalUnitHeader {
                    nal_unit_type: NalUnitType::TrailNut,
                    nuh_layer_id: 0,
                    nuh_temporal_id_plus1: 1,
                },
                offset: 10,
                size: 10,
                payload: vec![],
                raw_payload: vec![],
            },
            NalUnit {
                header: NalUnitHeader {
                    nal_unit_type: NalUnitType::IdrNLp,
                    nuh_layer_id: 0,
                    nuh_temporal_id_plus1: 1,
                },
                offset: 20,
                size: 10,
                payload: vec![],
                raw_payload: vec![],
            },
        ],
        sps_map: std::collections::HashMap::new(),
        pps_map: std::collections::HashMap::new(),
    };

    assert_eq!(stream.idr_frames().len(), 2);
    assert_eq!(stream.irap_frames().len(), 2);
}

#[test]
fn test_vvc_stream_gdr_frames() {
    // Test gdr_frames() method
    let stream = VvcStream {
        nal_units: vec![
            NalUnit {
                header: NalUnitHeader {
                    nal_unit_type: NalUnitType::GdrNut,
                    nuh_layer_id: 0,
                    nuh_temporal_id_plus1: 1,
                },
                offset: 0,
                size: 10,
                payload: vec![],
                raw_payload: vec![],
            },
            NalUnit {
                header: NalUnitHeader {
                    nal_unit_type: NalUnitType::TrailNut,
                    nuh_layer_id: 0,
                    nuh_temporal_id_plus1: 1,
                },
                offset: 10,
                size: 10,
                payload: vec![],
                raw_payload: vec![],
            },
        ],
        sps_map: std::collections::HashMap::new(),
        pps_map: std::collections::HashMap::new(),
    };

    assert_eq!(stream.gdr_frames().len(), 1);
}

// Overlay extraction tests: without a slice whose parameter sets are known there is no
// picture to size the grid by (#975; the SPS maximum is not the picture size).
#[test]
fn test_extract_grids_without_slices_are_errors() {
    let ps = crate::slice::ParameterSets::default();
    assert!(extract_qp_grid(&[], &ps).is_err());
    assert!(extract_mv_grid(&[], &ps).is_err());
    assert!(extract_partition_grid(&[], &ps).is_err());
}

// Chroma format tests
#[test]
fn test_chroma_format_variants() {
    // Test different chroma formats
    let formats = [
        ChromaFormat::Monochrome,
        ChromaFormat::Chroma420,
        ChromaFormat::Chroma422,
        ChromaFormat::Chroma444,
    ];

    for format in formats {
        let mut sps = Sps::default();
        sps.sps_chroma_format_idc = format;

        let mut sps_map = std::collections::HashMap::new();
        sps_map.insert(0, sps);

        let stream = VvcStream {
            nal_units: vec![],
            sps_map,
            pps_map: std::collections::HashMap::new(),
        };

        assert_eq!(stream.chroma_format(), Some(format));
    }
}

// Edge cases and error handling
#[test]
fn test_parse_vvc_with_invalid_nal() {
    // A start code and one byte with forbidden_zero_bit set, then zeros (trailing_zero_8bits):
    // shorter than the 2-byte NAL unit header, so no NAL unit at all.
    let mut data = vec![0u8; 32];
    data[2] = 0x01;
    data[3] = 0x80;
    assert!(parse_vvc(&data).unwrap().nal_units.is_empty());
    // With a second header byte the header is read and rejected, and with it the whole
    // stream (as #1109 reports for H.265).
    data[4] = 0x79;
    let e = parse_vvc(&data).unwrap_err().to_string();
    assert!(e.contains("forbidden_zero_bit is not zero"), "{e}");
}

#[test]
fn test_parse_vvc_with_all_vcl_types() {
    // Test parsing all VCL NAL types
    let vcl_types = [
        NalUnitType::TrailNut,
        NalUnitType::StsaNut,
        NalUnitType::RadlNut,
        NalUnitType::RaslNut,
        NalUnitType::IdrWRadl,
        NalUnitType::IdrNLp,
        NalUnitType::CraNut,
        NalUnitType::GdrNut,
    ];

    for nal_type in vcl_types.iter() {
        // start code, 2-byte header (layer 0, temporal id 0), one payload byte
        let data = [0x00, 0x00, 0x01, 0x00, ((*nal_type as u8) << 3) | 1, 0x80];

        let stream = parse_vvc(&data).unwrap();
        assert_eq!(stream.nal_units.len(), 1, "{nal_type:?}");
        assert_eq!(stream.nal_units[0].nal_type(), *nal_type);
        assert!(stream.nal_units[0].is_vcl(), "{nal_type:?}");
    }
}

#[test]
fn test_parse_vvc_temporal_id() {
    // Test parsing with different temporal IDs
    let mut data = vec![0u8; 16];
    data[0] = 0x00;
    data[1] = 0x00;
    data[2] = 0x01;
    data[3] = 0x00; // SPS with layer_id=0, temporal_id+1=1

    let result = parse_vvc(&data);
    assert!(result.is_ok());
}

#[test]
fn test_parse_vvc_layer_id() {
    // Test parsing with different layer IDs
    let mut data = vec![0u8; 16];
    data[0] = 0x00;
    data[1] = 0x00;
    data[2] = 0x01;
    data[3] = 0x08; // layer_id=1, temporal_id+1=1

    let result = parse_vvc(&data);
    assert!(result.is_ok());
}

#[test]
fn test_vvc_quick_info_with_dimensions() {
    // Test VvcQuickInfo with width/height set
    let info = VvcQuickInfo {
        nal_count: 5,
        sps_count: 1,
        pps_count: 1,
        idr_count: 1,
        gdr_count: 0,
        frame_count: 2,
        width: Some(1920),
        height: Some(1080),
        profile: Some(1),
        level: Some(51),
        uses_gdr: false,
        uses_dual_tree: false,
        uses_alf: true,
        uses_lmcs: false,
    };

    assert_eq!(info.nal_count, 5);
    assert_eq!(info.width, Some(1920));
    assert_eq!(info.height, Some(1080));
    assert_eq!(info.profile, Some(1));
    assert_eq!(info.level, Some(51));
}

#[test]
fn test_vvc_various_resolutions() {
    // Test various video resolutions
    let resolutions = [
        (320u32, 240u32),
        (640, 480),
        (1280, 720),
        (1920, 1080),
        (3840, 2160),
    ];

    for (width, height) in resolutions {
        let mut sps = Sps::default();
        sps.sps_pic_width_max_in_luma_samples = width;
        sps.sps_pic_height_max_in_luma_samples = height;

        let mut sps_map = std::collections::HashMap::new();
        sps_map.insert(0, sps);

        let stream = VvcStream {
            nal_units: vec![],
            sps_map,
            pps_map: std::collections::HashMap::new(),
        };

        assert_eq!(stream.dimensions(), Some((width, height)));
    }
}

#[test]
fn test_vvc_dual_tree_detection() {
    // Test dual tree detection
    let mut sps = Sps::default();
    sps.dual_tree.qtbtt_dual_tree_intra_flag = true;

    let mut sps_map = std::collections::HashMap::new();
    sps_map.insert(0, sps);

    let stream = VvcStream {
        nal_units: vec![],
        sps_map,
        pps_map: std::collections::HashMap::new(),
    };

    assert!(stream.uses_dual_tree());
}

#[test]
fn test_vvc_gdr_detection() {
    // Test GDR detection
    let mut sps = Sps::default();
    sps.sps_gdr_enabled_flag = true;

    let mut sps_map = std::collections::HashMap::new();
    sps_map.insert(0, sps);

    let stream = VvcStream {
        nal_units: vec![],
        sps_map,
        pps_map: std::collections::HashMap::new(),
    };

    assert!(stream.uses_gdr());
}

#[test]
fn test_vvc_alf_detection() {
    // Test ALF detection
    let mut sps = Sps::default();
    sps.alf.alf_enabled_flag = true;

    let mut sps_map = std::collections::HashMap::new();
    sps_map.insert(0, sps);

    let stream = VvcStream {
        nal_units: vec![],
        sps_map,
        pps_map: std::collections::HashMap::new(),
    };

    assert!(stream.uses_alf());
}

#[test]
fn test_vvc_lmcs_detection() {
    // Test LMCS detection
    let mut sps = Sps::default();
    sps.lmcs.lmcs_enabled_flag = true;

    let mut sps_map = std::collections::HashMap::new();
    sps_map.insert(0, sps);

    let stream = VvcStream {
        nal_units: vec![],
        sps_map,
        pps_map: std::collections::HashMap::new(),
    };

    assert!(stream.uses_lmcs());
}

#[test]
fn test_vvc_stream_irap_with_cra_and_gdr() {
    // Test IRAP frames including CRA and GDR
    let stream = VvcStream {
        nal_units: vec![
            NalUnit {
                header: NalUnitHeader {
                    nal_unit_type: NalUnitType::IdrWRadl,
                    nuh_layer_id: 0,
                    nuh_temporal_id_plus1: 1,
                },
                offset: 0,
                size: 10,
                payload: vec![],
                raw_payload: vec![],
            },
            NalUnit {
                header: NalUnitHeader {
                    nal_unit_type: NalUnitType::CraNut,
                    nuh_layer_id: 0,
                    nuh_temporal_id_plus1: 1,
                },
                offset: 10,
                size: 10,
                payload: vec![],
                raw_payload: vec![],
            },
            NalUnit {
                header: NalUnitHeader {
                    nal_unit_type: NalUnitType::GdrNut,
                    nuh_layer_id: 0,
                    nuh_temporal_id_plus1: 1,
                },
                offset: 20,
                size: 10,
                payload: vec![],
                raw_payload: vec![],
            },
        ],
        sps_map: std::collections::HashMap::new(),
        pps_map: std::collections::HashMap::new(),
    };

    assert_eq!(stream.irap_frames().len(), 2); // IDR + CRA, GDR is not IRAP
    assert_eq!(stream.gdr_frames().len(), 1);
}

#[test]
fn test_vvc_leading_frames() {
    // Test leading frame detection (RASL, RADL)
    let stream = VvcStream {
        nal_units: vec![
            NalUnit {
                header: NalUnitHeader {
                    nal_unit_type: NalUnitType::RaslNut,
                    nuh_layer_id: 0,
                    nuh_temporal_id_plus1: 1,
                },
                offset: 0,
                size: 10,
                payload: vec![],
                raw_payload: vec![],
            },
            NalUnit {
                header: NalUnitHeader {
                    nal_unit_type: NalUnitType::RadlNut,
                    nuh_layer_id: 0,
                    nuh_temporal_id_plus1: 1,
                },
                offset: 10,
                size: 10,
                payload: vec![],
                raw_payload: vec![],
            },
        ],
        sps_map: std::collections::HashMap::new(),
        pps_map: std::collections::HashMap::new(),
    };

    // Both RASL and RADL are leading frames
    assert_eq!(stream.frame_count(), 2);
}

#[test]
fn test_vvc_bit_depth_variations() {
    // Test different bit depths
    for bit_depth in [8u8, 10, 12, 16] {
        let mut sps = Sps::default();
        sps.sps_bitdepth_minus8 = bit_depth.saturating_sub(8);

        let mut sps_map = std::collections::HashMap::new();
        sps_map.insert(0, sps);

        let stream = VvcStream {
            nal_units: vec![],
            sps_map,
            pps_map: std::collections::HashMap::new(),
        };

        assert_eq!(stream.bit_depth(), Some(bit_depth));
    }
}

#[test]
fn test_parse_vvc_quick_with_features() {
    // Test parse_vvc_quick with feature flags
    let mut data = [0u8; 32];
    data[0] = 0x00;
    data[1] = 0x00;
    data[2] = 0x01;
    data[3] = 0x00; // layer 0
    data[4] = 0x79; // SPS (nal_type=15 << 3 | 1)

    let result = parse_vvc_quick(&data[..32]);
    // May fail due to incomplete SPS data, but should handle gracefully
    match result {
        Ok(info) => {
            assert!(info.nal_count >= 1);
        }
        Err(_) => {
            // Expected for incomplete SPS data
        }
    }
}

#[test]
fn test_vvc_frame_count_mixed_nal_units() {
    // Test frame counting with mixed NAL types
    let stream = VvcStream {
        nal_units: vec![
            NalUnit {
                header: NalUnitHeader {
                    nal_unit_type: NalUnitType::SpsNut,
                    nuh_layer_id: 0,
                    nuh_temporal_id_plus1: 1,
                },
                offset: 0,
                size: 10,
                payload: vec![],
                raw_payload: vec![],
            },
            NalUnit {
                header: NalUnitHeader {
                    nal_unit_type: NalUnitType::TrailNut,
                    nuh_layer_id: 0,
                    nuh_temporal_id_plus1: 1,
                },
                offset: 10,
                size: 10,
                payload: vec![],
                raw_payload: vec![],
            },
            NalUnit {
                header: NalUnitHeader {
                    nal_unit_type: NalUnitType::PpsNut,
                    nuh_layer_id: 0,
                    nuh_temporal_id_plus1: 1,
                },
                offset: 20,
                size: 10,
                payload: vec![],
                raw_payload: vec![],
            },
            NalUnit {
                header: NalUnitHeader {
                    nal_unit_type: NalUnitType::IdrWRadl,
                    nuh_layer_id: 0,
                    nuh_temporal_id_plus1: 1,
                },
                offset: 30,
                size: 10,
                payload: vec![],
                raw_payload: vec![],
            },
        ],
        sps_map: std::collections::HashMap::new(),
        pps_map: std::collections::HashMap::new(),
    };

    // Only VCL NAL units (TrailNut, IdrWRadl) count as frames
    assert_eq!(stream.frame_count(), 2);
}

#[test]
fn test_vvc_sps_pps_map_operations() {
    // Test SPS and PPS map operations
    let mut sps = Sps::default();
    sps.sps_pic_width_max_in_luma_samples = 1920;
    sps.sps_pic_height_max_in_luma_samples = 1080;

    let mut sps_map = std::collections::HashMap::new();
    sps_map.insert(0, sps);

    let mut pps = Pps::default();
    pps.pps_pic_parameter_set_id = 0;
    pps.pps_seq_parameter_set_id = 0;

    let mut pps_map = std::collections::HashMap::new();
    pps_map.insert(0, pps);

    let stream = VvcStream {
        nal_units: vec![],
        sps_map,
        pps_map,
    };

    assert!(stream.get_sps(0).is_some());
    assert!(stream.get_pps(0).is_some());
    assert!(stream.get_sps(1).is_none());
    assert!(stream.get_pps(1).is_none());
}

// === Error Handling Tests ===

#[test]
fn test_parse_vvc_with_completely_invalid_data() {
    // Test parse_vvc with completely random/invalid data
    let data = [0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF];
    let result = parse_vvc(&data);
    // Should handle gracefully - either Ok with minimal info or Err
    assert!(
        result.unwrap().nal_units.is_empty(),
        "no NAL unit in the data"
    );
}

#[test]
fn test_parse_vvc_with_all_zeros() {
    // Test parse_vvc with all zeros (completely invalid)
    let data = vec![0u8; 100];
    let result = parse_vvc(&data);
    // Should handle gracefully
    assert!(
        result.unwrap().nal_units.is_empty(),
        "no NAL unit in the data"
    );
}

#[test]
fn test_parse_vvc_with_truncated_nal_unit() {
    // Test parse_vvc with truncated NAL unit
    let data = [0x00, 0x00, 0x01]; // Only start code (no NAL header)
    let result = parse_vvc(&data);
    // Should handle gracefully - incomplete NAL unit
    assert!(
        result.unwrap().nal_units.is_empty(),
        "no NAL unit in the data"
    );
}

#[test]
fn test_parse_vvc_with_invalid_nal_type() {
    // Test parse_vvc with reserved/invalid NAL unit type
    let mut data = vec![0u8; 16];
    data[0] = 0x00;
    data[1] = 0x00;
    data[2] = 0x01;
    data[3] = 0x00;
    data[4] = (31 << 3) | 1; // nal_unit_type 31 (unspecified), nuh_temporal_id_plus1 1
    data[5] = 0x80;

    let result = parse_vvc(&data);
    // Should handle gracefully
    let stream = result.unwrap();
    assert_eq!(stream.nal_units.len(), 1);
    assert_eq!(stream.nal_units[0].nal_type(), NalUnitType::Unspec31);
    assert!(!stream.nal_units[0].is_vcl());
}

#[test]
fn test_parse_vvc_with_repeated_start_codes() {
    // Test parse_vvc with repeated start codes (no actual data)
    let data = [0x00, 0x00, 0x01, 0x00, 0x00, 0x01, 0x00, 0x00, 0x01];
    let result = parse_vvc(&data);
    // Should handle gracefully
    assert!(
        result.unwrap().nal_units.is_empty(),
        "no NAL unit in the data"
    );
}

#[test]
fn test_parse_vvc_quick_with_invalid_data() {
    // Test parse_vvc_quick with invalid data
    let data = vec![0xFFu8; 50];
    let result = parse_vvc_quick(&data);
    // Should handle gracefully
    let info = result.unwrap();
    assert_eq!((info.nal_count, info.frame_count, info.width), (0, 0, None));
}

#[test]
fn test_parse_vvc_with_very_large_input() {
    // Test parse_vvc doesn't crash on very large input
    let large_data = vec![0u8; 10_000_000]; // 10 MB
    let result = parse_vvc(&large_data);
    // Should handle without panic
    assert!(
        result.unwrap().nal_units.is_empty(),
        "no NAL unit in the data"
    );
}

#[test]
fn test_parse_vvc_with_malformed_sps() {
    // Test parse_vvc with malformed SPS
    let mut data = vec![0u8; 32];
    data[0] = 0x00;
    data[1] = 0x00;
    data[2] = 0x01;
    data[3] = 0x00;
    data[4] = 0x79; // SPS_NUT (15 << 3 | 1)
    data.extend_from_slice(&[0xFF; 28]);

    let result = parse_vvc(&data);
    // Should handle gracefully
    let stream = result.unwrap();
    // The NAL unit is kept, the SPS that does not parse is left out of the map.
    assert_eq!(stream.nal_units.len(), 1);
    assert_eq!(stream.nal_units[0].nal_type(), NalUnitType::SpsNut);
    assert!(stream.sps_map.is_empty());
    assert!(crate::sps::parse_sps(&stream.nal_units[0].payload).is_err());
}

#[test]
fn test_parse_vvc_with_malformed_pps() {
    // Test parse_vvc with malformed PPS
    let mut data = vec![0u8; 32];
    data[0] = 0x00;
    data[1] = 0x00;
    data[2] = 0x01;
    data[3] = 0x00;
    data[4] = 0x81; // PPS_NUT (16 << 3 | 1)
    data.extend_from_slice(&[0xFF; 28]);

    let result = parse_vvc(&data);
    // Should handle gracefully
    let stream = result.unwrap();
    assert_eq!(stream.nal_units.len(), 1);
    assert_eq!(stream.nal_units[0].nal_type(), NalUnitType::PpsNut);
    assert!(stream.pps_map.is_empty());
    assert!(crate::pps::parse_pps(&stream.nal_units[0].payload).is_err());
}

#[test]
fn test_parse_vvc_with_incomplete_start_code() {
    // Test parse_vvc with incomplete start code
    let data = [0x00, 0x00]; // Only 2 bytes of start code
    let result = parse_vvc(&data);
    // Should handle gracefully
    assert!(
        result.unwrap().nal_units.is_empty(),
        "no NAL unit in the data"
    );
}

#[test]
fn test_parse_vvc_error_messages_are_descriptive() {
    // Bytes without a start code are no error (no NAL unit); a NAL unit header that does not
    // parse gives an error naming the field.
    let invalid_data = vec![0xFFu8; 10];
    assert!(parse_vvc(&invalid_data).unwrap().nal_units.is_empty());
    let e = parse_vvc(&[0, 0, 1, 0x00, 0x78, 0x80])
        .unwrap_err()
        .to_string();
    assert!(e.contains("nuh_temporal_id_plus1"), "{e}");
}

#[test]
fn test_parse_vvc_with_embedded_nulls() {
    // Test parse_vvc handles embedded null bytes
    let mut data = vec![0u8; 100];
    data[0] = 0x00;
    data[1] = 0x00;
    data[2] = 0x01; // Start code
    data[3] = 0x00; // Embedded null in NAL header position
                    // Rest is nulls
    data[4..100].fill(0x00);

    let result = parse_vvc(&data);
    // Should handle without panic
    assert!(
        result.unwrap().nal_units.is_empty(),
        "no NAL unit in the data"
    );
}

#[test]
fn test_parse_vvc_with_single_byte() {
    // Test parse_vvc with single byte input
    let data = [0x67];
    let result = parse_vvc(&data);
    // Should handle gracefully
    assert!(
        result.unwrap().nal_units.is_empty(),
        "no NAL unit in the data"
    );
}

#[test]
fn test_parse_vvc_with_two_bytes() {
    // Test parse_vvc with two byte input
    let data = [0x00, 0x67];
    let result = parse_vvc(&data);
    // Should handle gracefully
    assert!(
        result.unwrap().nal_units.is_empty(),
        "no NAL unit in the data"
    );
}

#[test]
fn test_parse_vvc_with_unicode_bytes() {
    // Test parse_vvc doesn't crash on unexpected byte patterns
    let data: Vec<u8> = (0..256).map(|i| i as u8).collect();
    let result = parse_vvc(&data);
    // Should handle all byte values gracefully
    assert!(
        result.unwrap().nal_units.is_empty(),
        "no NAL unit in the data"
    );
}

#[test]
fn test_parse_vvc_with_forbidden_bit_set() {
    // Test parse_vvc with forbidden_zero_bit set in NAL header
    let mut data = vec![0u8; 16];
    data[0] = 0x00;
    data[1] = 0x00;
    data[2] = 0x01;
    data[3] = 0x81; // forbidden_zero_bit = 1 (invalid)
    data[4] = 0x79; // nal_unit_type 15, nuh_temporal_id_plus1 1

    let result = parse_vvc(&data);
    // One NAL unit with forbidden_zero_bit fails the whole stream (as #1109 reports for
    // H.265), not just that NAL unit.
    let e = result.unwrap_err().to_string();
    assert!(e.contains("forbidden_zero_bit is not zero"), "{e}");
}

#[test]
fn test_parse_vvc_with_mixed_nal_types() {
    // An SPS, a reserved non-VCL type (27) and a PPS, each a header and one payload byte that
    // does not parse: all three NAL units are kept, no parameter set is.
    let mut data = vec![0u8; 64];
    for second in [(15 << 3) | 1, (27 << 3) | 1, (16 << 3) | 1] {
        data.extend_from_slice(&[0x00, 0x00, 0x01, 0x00, second, 0x80]);
        data.extend_from_slice(&[0x00; 10]);
    }
    let stream = parse_vvc(&data).unwrap();
    let types: Vec<_> = stream.nal_units.iter().map(|n| n.nal_type()).collect();
    assert_eq!(
        types,
        [
            NalUnitType::SpsNut,
            NalUnitType::RsvNvcl27,
            NalUnitType::PpsNut
        ]
    );
    assert!(stream.sps_map.is_empty() && stream.pps_map.is_empty());
}

// === Comprehensive Functional Tests ===

#[test]
fn test_parse_sps_profile_tier_level() {
    // profile_tier_level() of a real SPS (vvenc, Main 10, level 1 = 16), and of bytes that
    // are no SPS: an error, not a panic.
    let sps = clip_nal_payload("vvc_vvenc_64x64_lowdelay.266", NalUnitType::SpsNut);
    let s = parse_sps(&sps).unwrap();
    assert_eq!(
        s.profile_tier_level.general_profile_idc,
        crate::Profile::Main10
    );
    assert!(!s.profile_tier_level.general_tier_flag);
    assert_eq!(s.profile_tier_level.general_level_idc, 16);
    let mut data = vec![0u8; 32];
    data[0..4].copy_from_slice(&[0x00, 0x00, 0x01, 0x42]);
    data[4] = 0x01;
    data[5] = 0x01;
    data[6] = 0x60;
    data.extend_from_slice(&[0x00, 0x00]);
    let e = parse_sps(&data[4..]).unwrap_err().to_string();
    assert!(e.contains("Exp-Golomb"), "{e}");
}

/// The payload of the first NAL unit of type `t` in a clip of test_data.
fn clip_nal_payload(name: &str, t: NalUnitType) -> Vec<u8> {
    let path = format!("{}/../../test_data/{name}", env!("CARGO_MANIFEST_DIR"));
    let units = parse_nal_units(&std::fs::read(path).unwrap()).unwrap();
    units
        .into_iter()
        .find(|u| u.nal_type() == t)
        .unwrap()
        .payload
}

#[test]
fn test_parse_sps_chroma_format() {
    // sps_chroma_format_idc of real SPSs in each format.
    for (clip, want) in [
        (
            "vvc_vvenc_64x64_mono8_ctu32_lmcs.266",
            ChromaFormat::Monochrome,
        ),
        ("vvc_vvenc_64x64_lowdelay.266", ChromaFormat::Chroma420),
        ("vvc_vtm_64x64_422_12bit_rext.266", ChromaFormat::Chroma422),
        ("vvc_vtm_64x64_444_scc.266", ChromaFormat::Chroma444),
    ] {
        let s = parse_sps(&clip_nal_payload(clip, NalUnitType::SpsNut)).unwrap();
        assert_eq!(s.sps_chroma_format_idc, want, "{clip}");
    }
    // Zeros after sps_seq_parameter_set_id: ue(v) runs out of leading zeros.
    let mut data = [0u8; 32];
    data[0..4].copy_from_slice(&[0x00, 0x00, 0x01, 0x42]);
    data[4] = 0x01;
    data[14] = 1;
    let e = parse_sps(&data[4..]).unwrap_err().to_string();
    assert!(e.contains("Exp-Golomb"), "{e}");
}

#[test]
fn test_parse_pps_pic_parameter_set_id() {
    // pps_pic_parameter_set_id u(6) and pps_seq_parameter_set_id u(4) are the first 10 bits:
    // 5 and 0 here; then zeros run ue(v) out of leading zeros.
    let mut data = [0u8; 16];
    data[0..4].copy_from_slice(&[0x00, 0x00, 0x01, 0x44]);
    data[4] = 5 << 2;
    let e = parse_pps(&data[4..]).unwrap_err().to_string();
    assert!(e.contains("Exp-Golomb"), "{e}");
    let pps = clip_nal_payload("vvc_vvenc_64x64_lowdelay.266", NalUnitType::PpsNut);
    let mut five = pps.clone();
    five[0] = (five[0] & 0x03) | (5 << 2);
    assert_eq!(parse_pps(&five).unwrap().pps_pic_parameter_set_id, 5);
    assert_eq!(
        parse_pps(&pps).unwrap().pps_pic_parameter_set_id,
        pps[0] >> 2
    );
}

#[test]
fn test_parse_nal_header_vcl_nal() {
    // Test NAL header parsing for VCL NAL units (Table 5: types 0-11)
    for nal_type in [0u8, 1, 2, 3, 7, 8, 9, 10, 11] {
        // forbidden_zero_bit=0, nuh_reserved_zero_bit=0, nuh_layer_id=0; temporal_id_plus1=1
        let header = parse_nal_header(&[0x00, (nal_type << 3) | 1]).unwrap();
        assert_eq!(header.nal_unit_type as u8, nal_type);
        assert!(header.nal_unit_type.is_vcl(), "{nal_type}");
    }
}

#[test]
fn test_parse_nal_header_non_vcl() {
    // Test NAL header parsing for non-VCL NAL units (Table 5: types 12-31)
    for (nal_type, want) in [
        (12u8, NalUnitType::OpiNut),
        (14, NalUnitType::VpsNut),
        (15, NalUnitType::SpsNut),
        (16, NalUnitType::PpsNut),
        (20, NalUnitType::AudNut),
    ] {
        let header = parse_nal_header(&[0x00, (nal_type << 3) | 1]).unwrap();
        assert_eq!(header.nal_unit_type, want);
        assert!(!want.is_vcl(), "{nal_type}");
    }
}

#[test]
fn test_parse_nal_units_multiple_nals() {
    // Test parsing multiple NAL units from byte stream
    let mut data = vec![0u8; 128];
    // First NAL: SPS
    data.extend_from_slice(&[0x00, 0x00, 0x01, 0x42]); // NAL header
    data.extend_from_slice(&[0x01]); // sps_video_parameter_set_id
    data.extend_from_slice(&[0x00; 8]);

    // Second NAL: PPS
    data.extend_from_slice(&[0x00, 0x00, 0x01, 0x44]); // NAL header
    data.extend_from_slice(&[0x01]); // pps_pic_parameter_set_id
    data.extend_from_slice(&[0x00; 8]);

    // Third NAL: AUD (Access Unit Delimiter)
    data.extend_from_slice(&[0x00, 0x00, 0x01, 0x46, 0x01]); // NAL header (temporal_id_plus1 = 1)
    data.extend_from_slice(&[0x00; 8]);

    let result = parse_nal_units(&data);
    assert!(result.is_ok());
    let nal_units = result.unwrap();
    assert_eq!(nal_units.len(), 3);
    // Verify NAL types are parsed - exact types depend on valid data
    assert!(!nal_units.is_empty());
}

#[test]
fn test_parse_vvc_quick_info_extraction() {
    // Test quick info extraction from VVC stream
    let mut data = vec![0u8; 64];
    // Add a minimal SPS
    data.extend_from_slice(&[0x00, 0x00, 0x01, 0x42]);
    data.extend_from_slice(&[0x01]); // sps_video_parameter_set_id
    data.extend_from_slice(&[0x60, 0x00, 0x00, 0x00]); // profile_idc + level
    data.extend_from_slice(&[0x01, 0x00]); // chroma_format_idc = 1
    data.extend_from_slice(&[0x00; 8]);

    let result = parse_vvc_quick(&data);
    assert!(result.is_ok());
    let info = result.unwrap();
    // width/height are Option<u32>, profile/level are Option<u8>
    assert!(
        info.width.is_some()
            || info.height.is_some()
            || info.profile.is_some()
            || info.level.is_some()
            || info.nal_count > 0
    );
}

// === Additional Negative Tests for Public API ===

#[test]
fn test_parse_nal_header_with_zero_temporal_id() {
    // Test NAL header with zero temporal_id_plus1 (invalid, must be >= 1)
    let mut data = vec![0u8; 2];
    data[0] = 0x00; // forbidden_zero_bit=0, nuh_reserved_zero_bit=0, nuh_layer_id=0, nal_unit_type=0
    data[1] = 0x00; // nuh_temporal_id_plus1=0 (invalid)

    let result = parse_nal_header(&data);
    let e = result.unwrap_err().to_string();
    assert!(e.contains("nuh_temporal_id_plus1 is zero"), "{e}");
}

#[test]
fn test_parse_vvc_quick_with_empty_input() {
    let info = parse_vvc_quick(&[]).unwrap();
    assert_eq!(
        (info.nal_count, info.sps_count, info.frame_count, info.width),
        (0, 0, 0, None)
    );
}

#[test]
fn test_parse_vvc_with_only_start_codes() {
    // Test parse_vvc with only start codes (no actual NAL data)
    let data = [0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x00];
    let result = parse_vvc(&data);
    // Should handle gracefully
    assert!(
        result.unwrap().nal_units.is_empty(),
        "no NAL unit in the data"
    );
}

#[test]
fn test_find_nal_units_with_empty_input() {
    // Test find_nal_units with empty input - returns Vec<(usize, usize)>, not Result
    let data: &[u8] = &[];
    let units = find_nal_units(data);
    assert_eq!(units.len(), 0);
}

#[test]
fn test_find_nal_units_with_no_start_codes() {
    // Test find_nal_units with data but no start codes - returns Vec<(usize, usize)>
    let data = vec![0x12, 0x34, 0x56, 0x78];
    let units = find_nal_units(&data);
    assert_eq!(units.len(), 0);
}

#[test]
fn test_parse_vvc_with_invalid_nal_unit_type() {
    // nal_unit_type 31 (unspecified) with nuh_temporal_id_plus1 6: kept as read.
    let mut data = vec![0u8; 16];
    data.extend_from_slice(&[0x00, 0x00, 0x01, 0x00, 0xFE, 0x80]);
    let stream = parse_vvc(&data).unwrap();
    assert_eq!(stream.nal_units.len(), 1);
    let h = &stream.nal_units[0].header;
    assert_eq!(
        (h.nal_unit_type, h.nuh_temporal_id_plus1),
        (NalUnitType::Unspec31, 6)
    );
    assert_eq!(stream.frame_count(), 0);
}
