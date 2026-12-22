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
// Stress tests for VVC codec - large inputs, random patterns, boundary conditions
mod common;

use bitvue_vvc::{
    parse_nal_header, parse_nal_units, parse_pps, parse_sps, parse_vvc, parse_vvc_quick,
    NalUnitType, Sps,
};
use common::{annex_b, base_sps, sps_bytes};

/// An Annex B stream of one SPS NAL unit written from `s`.
fn sps_stream(s: &Sps) -> Vec<u8> {
    annex_b(&[sps_bytes(s).0])
}

#[test]
fn test_parse_vvc_large_input_10kb() {
    let mut data = vec![0u8; 10_240];
    // Add some NAL units
    data[0..4].copy_from_slice(&[0x00, 0x00, 0x00, 0x01]);
    data[4] = 0x20; // VPS
    data[512..516].copy_from_slice(&[0x00, 0x00, 0x00, 0x01]);
    data[516] = 0x21; // SPS
    data[1024..1028].copy_from_slice(&[0x00, 0x00, 0x00, 0x01]);
    data[1028] = 0x22; // PPS

    let result = parse_vvc(&data);
    assert!(result.is_ok());
}

#[test]
fn test_parse_vvc_large_input_100kb() {
    let mut data = vec![0u8; 102_400];
    // Add periodic NAL units
    for i in 0..10 {
        let offset = i * 10_240;
        data[offset..offset + 4].copy_from_slice(&[0x00, 0x00, 0x00, 0x01]);
        data[offset + 4] = 0x20 + (i as u8) % 5;
    }

    let result = parse_vvc(&data);
    assert!(result.is_ok());
}

#[test]
fn test_parse_vvc_random_pattern_1kb() {
    let mut data = vec![0u8; 1024];
    for (i, byte) in data.iter_mut().enumerate() {
        *byte = ((i * 17 + 3) % 256) as u8;
    }

    let result = parse_vvc(&data);
    assert!(result.is_ok());
}

#[test]
fn test_parse_vvc_repeated_start_codes() {
    let mut data = vec![0u8; 256];
    for i in 0..32 {
        data[i * 8..i * 8 + 4].copy_from_slice(&[0x00, 0x00, 0x00, 0x01]);
    }

    let result = parse_vvc(&data);
    assert!(result.is_ok());
}

#[test]
fn test_parse_vvc_max_nal_count() {
    let mut data = vec![0u8; 8192];
    let mut offset = 0;
    for i in 0..128 {
        if offset + 8 > data.len() {
            break;
        }
        data[offset..offset + 4].copy_from_slice(&[0x00, 0x00, 0x00, 0x01]);
        data[offset + 4] = 0x20; // VPS
        offset += 64;
    }

    let result = parse_vvc(&data);
    assert!(result.is_ok());
}

#[test]
fn test_parse_nal_header_all_temporal_ids() {
    // Every nuh_temporal_id_plus1 of a VPS header (type 14): 0 is an error (7.4.2.2), 1..=7 are
    // read as written.
    for tid_plus1 in 0u8..=7 {
        let data = [0x00, (14 << 3) | tid_plus1, 0x00, 0x00];
        let result = parse_nal_header(&data);
        if tid_plus1 == 0 {
            let e = result.unwrap_err().to_string();
            assert!(e.contains("nuh_temporal_id_plus1 is zero"), "{e}");
        } else {
            let h = result.unwrap();
            assert_eq!(
                (h.nal_unit_type, h.nuh_temporal_id_plus1, h.temporal_id()),
                (NalUnitType::VpsNut, tid_plus1, tid_plus1 - 1)
            );
        }
    }
}

#[test]
fn test_parse_vvc_empty() {
    let data: &[u8] = &[];
    let stream = parse_vvc(data).unwrap();
    assert_eq!(stream.nal_units.len(), 0);
}

#[test]
fn test_parse_vvc_no_nals() {
    let data = [0xFF, 0xFF, 0xFF, 0xFF];
    let stream = parse_vvc(&data).unwrap();
    assert_eq!(stream.nal_units.len(), 0);
}

#[test]
fn test_parse_vvc_all_nal_types() {
    // Each listed nal_unit_type as one NAL unit (header and one payload byte): read back with
    // its type.
    let nal_types = [
        0u8, 1, 2, 4, 5, 6, 7, 8, 9, 10, 12, 13, 14, 15, 16, 17, 18, 19, 20,
    ];

    for nal_type in nal_types {
        let mut data = vec![0u8; 64];
        data[0..4].copy_from_slice(&[0x00, 0x00, 0x00, 0x01]);
        data[4] = 0x00;
        data[5] = (nal_type << 3) | 1;
        data[6] = 0x80;

        let stream = parse_vvc(&data).unwrap();
        assert_eq!(stream.nal_units.len(), 1, "type {nal_type}");
        assert_eq!(
            stream.nal_units[0].nal_type(),
            NalUnitType::from_u8(nal_type)
        );
        assert_eq!(stream.nal_units[0].payload, [0x80], "type {nal_type}");
    }
}

#[test]
fn test_parse_vvc_stress_1mb() {
    // 256 NAL units 4096 bytes apart (VPS/SPS/PPS headers, 122 payload bytes each) in 1 MiB:
    // every one found with its type and payload.
    let mut data = vec![0u8; 1_048_576];
    for i in 0..256 {
        let offset = i * 4096;
        data[offset..offset + 4].copy_from_slice(&[0x00, 0x00, 0x00, 0x01]);
        data[offset + 4] = 0x00;
        data[offset + 5] = ((14 + (i as u8 % 3)) << 3) | 1;
        for j in 6..128 {
            data[offset + j] = ((j + i) % 256) as u8 | 1;
        }
    }

    let stream = parse_vvc(&data).unwrap();
    assert_eq!(stream.nal_units.len(), 256);
    for (i, n) in stream.nal_units.iter().enumerate() {
        assert_eq!(n.nal_type() as u8, 14 + (i as u8 % 3));
        assert_eq!(n.payload.len(), 122);
    }
}

#[test]
fn test_parse_vvc_boundary_sizes() {
    // A start code and an SPS header at the front of zeros: no NAL unit until the header fits
    // (6 bytes), then one SPS NAL unit with no payload whatever the trailing zeros.
    let sizes = [
        1, 2, 3, 4, 7, 8, 15, 16, 31, 32, 63, 64, 127, 128, 255, 256, 511, 512,
    ];

    for size in sizes {
        let mut data = vec![0u8; size];
        if size >= 5 {
            data[0..4].copy_from_slice(&[0x00, 0x00, 0x00, 0x01]);
            data[4] = 0x00;
        }
        if size >= 6 {
            data[5] = (15 << 3) | 1;
        }

        let stream = parse_vvc(&data).unwrap();
        let types: Vec<_> = stream.nal_units.iter().map(|n| n.nal_type()).collect();
        let want: &[NalUnitType] = if size >= 6 {
            &[NalUnitType::SpsNut]
        } else {
            &[]
        };
        assert_eq!(types, want, "Failed at size {}", size);
    }
}

#[test]
fn test_parse_vvc_vps_sps_pps_sequence() {
    let mut data = vec![0u8; 4096];
    let mut offset = 0;

    // VPS
    data[offset..offset + 4].copy_from_slice(&[0x00, 0x00, 0x00, 0x01]);
    data[offset + 4] = 0x20;
    offset += 64;

    // SPS
    data[offset..offset + 4].copy_from_slice(&[0x00, 0x00, 0x00, 0x01]);
    data[offset + 4] = 0x21;
    offset += 64;

    // PPS
    data[offset..offset + 4].copy_from_slice(&[0x00, 0x00, 0x00, 0x01]);
    data[offset + 4] = 0x22;
    offset += 64;

    // Slice
    data[offset..offset + 4].copy_from_slice(&[0x00, 0x00, 0x00, 0x01]);
    data[offset + 4] = 0x09; // TRAIL_R

    let result = parse_vvc(&data);
    assert!(result.is_ok());
}

#[test]
fn test_parse_vvc_multiple_slices() {
    let mut data = vec![0u8; 2048];
    let mut offset = 0;

    for i in 0..3 {
        // Slice
        data[offset..offset + 4].copy_from_slice(&[0x00, 0x00, 0x00, 0x01]);
        data[offset + 4] = 0x09; // TRAIL_R
        offset += 128;
    }

    let result = parse_vvc(&data);
    assert!(result.is_ok());
}

#[test]
fn test_parse_vvc_with_eos() {
    let mut data = vec![0u8; 512];

    // VPS
    data[0..4].copy_from_slice(&[0x00, 0x00, 0x00, 0x01]);
    data[4] = 0x20;

    // EOS
    data[64..68].copy_from_slice(&[0x00, 0x00, 0x00, 0x01]);
    data[68] = 0x0A; // EOS

    // SPS
    data[128..132].copy_from_slice(&[0x00, 0x00, 0x00, 0x01]);
    data[132] = 0x21;

    let result = parse_vvc(&data);
    assert!(result.is_ok());
}

#[test]
fn test_parse_vvc_different_profiles() {
    // general_profile_idc of a written SPS, through parse_vvc and parse_vvc_quick.
    use bitvue_vvc::Profile;
    let profiles = [
        Profile::Main10,
        Profile::Main10StillPicture,
        Profile::Main12,
        Profile::Main10444,
    ];

    for profile in profiles {
        let mut s = base_sps();
        s.profile_tier_level.general_profile_idc = profile;
        let data = sps_stream(&s);
        let stream = parse_vvc(&data).unwrap();
        assert_eq!(
            stream.sps_map[&0].profile_tier_level.general_profile_idc,
            profile
        );
        assert_eq!(parse_vvc_quick(&data).unwrap().profile, Some(profile.idc()));
    }
}

#[test]
fn test_parse_vvc_max_layers() {
    // nuh_layer_id 63 (the largest, reserved) is kept as read.
    let mut data = vec![0u8; 128];
    data[0..4].copy_from_slice(&[0x00, 0x00, 0x00, 0x01]);
    data[4] = 0x3F;
    data[5] = (14 << 3) | 1;
    data[6] = 0x80;

    let stream = parse_vvc(&data).unwrap();
    assert_eq!(stream.nal_units.len(), 1);
    assert_eq!(stream.nal_units[0].header.nuh_layer_id, 63);
    assert_eq!(stream.nal_units[0].nal_type(), NalUnitType::VpsNut);
}

#[test]
fn test_parse_vvc_chroma_formats() {
    // sps_chroma_format_idc 0..=3 of a written SPS.
    use bitvue_vvc::ChromaFormat;
    for chroma in [
        ChromaFormat::Monochrome,
        ChromaFormat::Chroma420,
        ChromaFormat::Chroma422,
        ChromaFormat::Chroma444,
    ] {
        let mut s = base_sps();
        s.sps_chroma_format_idc = chroma;
        let stream = parse_vvc(&sps_stream(&s)).unwrap();
        assert_eq!(stream.chroma_format(), Some(chroma));
    }
}

#[test]
fn test_parse_vvc_with_tiles() {
    // A vvenc clip with 2x1 tiles: the PPS tile layout.
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../test_data/vvc_vvenc_128x64_tiles_wpp.266"
    );
    let stream = parse_vvc(&std::fs::read(path).unwrap()).unwrap();
    let pps = stream.pps_map.values().next().unwrap();
    let sps = stream.get_sps(pps.pps_seq_parameter_set_id).unwrap();
    assert!(!pps.pps_no_pic_partition_flag);
    assert!(pps.tile_layout(sps).num_tiles_in_pic() > 1);
}

#[test]
fn test_parse_vvc_with_alf() {
    // The tool flag of a written SPS, through parse_vvc and parse_vvc_quick; off in the base.
    let mut s = base_sps();
    let data = sps_stream(&s);
    assert!(!parse_vvc(&data).unwrap().uses_alf());
    assert!(!parse_vvc_quick(&data).unwrap().uses_alf);
    s.alf.alf_enabled_flag = true;
    let data = sps_stream(&s);
    assert!(parse_vvc(&data).unwrap().uses_alf());
    assert!(parse_vvc_quick(&data).unwrap().uses_alf);
}

#[test]
fn test_parse_vvc_with_lmcs() {
    // The tool flag of a written SPS, through parse_vvc and parse_vvc_quick; off in the base.
    let mut s = base_sps();
    let data = sps_stream(&s);
    assert!(!parse_vvc(&data).unwrap().uses_lmcs());
    assert!(!parse_vvc_quick(&data).unwrap().uses_lmcs);
    s.lmcs.lmcs_enabled_flag = true;
    let data = sps_stream(&s);
    assert!(parse_vvc(&data).unwrap().uses_lmcs());
    assert!(parse_vvc_quick(&data).unwrap().uses_lmcs);
}

#[test]
fn test_parse_vvc_dual_tree() {
    // The tool flag of a written SPS, through parse_vvc and parse_vvc_quick; off in the base.
    let mut s = base_sps();
    let data = sps_stream(&s);
    assert!(!parse_vvc(&data).unwrap().uses_dual_tree());
    assert!(!parse_vvc_quick(&data).unwrap().uses_dual_tree);
    s.dual_tree.qtbtt_dual_tree_intra_flag = true;
    let data = sps_stream(&s);
    assert!(parse_vvc(&data).unwrap().uses_dual_tree());
    assert!(parse_vvc_quick(&data).unwrap().uses_dual_tree);
}

#[test]
fn test_parse_vvc_qp_grid() {
    let mut data = vec![0u8; 1024];
    let mut offset = 0;

    // VPS
    data[offset..offset + 4].copy_from_slice(&[0x00, 0x00, 0x00, 0x01]);
    data[offset + 4] = 0x20;
    offset += 64;

    // SPS
    data[offset..offset + 4].copy_from_slice(&[0x00, 0x00, 0x00, 0x01]);
    data[offset + 4] = 0x21;
    offset += 128;

    // Slice
    data[offset..offset + 4].copy_from_slice(&[0x00, 0x00, 0x00, 0x01]);
    data[offset + 4] = 0x09;

    let result = parse_vvc(&data);
    assert!(result.is_ok());
}

#[test]
fn test_parse_vvc_motion_vectors() {
    // The MVDs of AMVP coding units in the P pictures of a low-delay clip, each picture's
    // slices parsed with the parameter sets before them.
    use bitvue_vvc::overlay_extraction::picture_slices;
    use bitvue_vvc::ParameterSets;
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../test_data/vvc_vvenc_64x64_lowdelay.266"
    );
    let units = parse_nal_units(&std::fs::read(path).unwrap()).unwrap();
    let mut mvds = 0;
    for i in (0..units.len()).filter(|&i| units[i].is_vcl()) {
        let mut pic: Vec<_> = units[..i].iter().filter(|u| !u.is_vcl()).cloned().collect();
        pic.push(units[i].clone());
        let Some(p) = picture_slices(&pic, &ParameterSets::default()) else {
            continue;
        };
        for (nal, sh) in &p.slices {
            for c in p.ctus(nal, sh) {
                mvds += c
                    .coding_units
                    .iter()
                    .filter(|cu| cu.mvd_l0.is_some())
                    .count();
            }
        }
    }
    assert!(mvds > 0, "no MVD parsed");
}

#[test]
fn test_parse_vvc_idr_frames() {
    let mut data = vec![0u8; 2048];
    let mut offset = 0;

    for i in 0..3 {
        // SPS
        data[offset..offset + 4].copy_from_slice(&[0x00, 0x00, 0x00, 0x01]);
        data[offset + 4] = 0x21;
        offset += 32;

        // PPS
        data[offset..offset + 4].copy_from_slice(&[0x00, 0x00, 0x00, 0x01]);
        data[offset + 4] = 0x22;
        offset += 32;

        // IDR slice
        data[offset..offset + 4].copy_from_slice(&[0x00, 0x00, 0x00, 0x01]);
        data[offset + 4] = 0x07; // IDR_W_RADL
        offset += 64;
    }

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
fn test_parse_vvc_with_gdr() {
    let mut data = vec![0u8; 512];

    // SPS
    data[0..4].copy_from_slice(&[0x00, 0x00, 0x00, 0x01]);
    data[4] = 0x21;

    // GDR NAL
    data[64..68].copy_from_slice(&[0x00, 0x00, 0x00, 0x01]);
    data[68] = 0x0C; // GDR

    let result = parse_vvc(&data);
    assert!(result.is_ok());
}

bitvue_test_alloc::install!();
