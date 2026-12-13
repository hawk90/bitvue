use super::*;

#[test]
fn test_is_ts() {
    // Valid TS file (two sync bytes)
    let mut data = vec![0x47; TS_PACKET_SIZE * 2];
    data[TS_PACKET_SIZE] = 0x47;
    assert!(is_ts(&data));

    // Invalid - wrong sync byte
    let data = vec![0x48; TS_PACKET_SIZE];
    assert!(!is_ts(&data));

    // Too short
    assert!(!is_ts(&[0x47]));
}

#[test]
fn test_parse_ts_packet() {
    // Minimal valid TS packet
    let mut data = vec![0; TS_PACKET_SIZE];
    data[0] = 0x47; // sync byte
    data[1] = 0x40; // PUSI = 1, PID high = 0
    data[2] = 0x00; // PID low = 0 (PAT)
    data[3] = 0x10; // Adaptation = 01 (payload only), CC = 0

    let packet = parse_ts_packet(&data).unwrap();
    assert_eq!(packet.pid, 0);
    assert!(packet.payload_unit_start);
}

#[test]
fn test_parse_timestamp() {
    // Example PTS bytes with actual timestamp bits set
    // Format: 4 bits marker + 3 bits timestamp[32:30] + 1 bit marker
    //         16 bits timestamp[29:15] + 1 bit marker
    //         15 bits timestamp[14:0] + 1 bit marker
    let data = [0x21, 0x00, 0x01, 0x00, 0x03]; // Last byte 0x03 gives ts = 1
    let ts = parse_timestamp(&data);
    assert_eq!(ts, 1);

    // Test with a larger timestamp
    let data2 = [0x2F, 0xFF, 0xFF, 0xFF, 0xFF]; // Maximum values in relevant bits
    let ts2 = parse_timestamp(&data2);
    assert!(ts2 > 0);
}

#[test]
fn test_parse_ts_packet_invalid() {
    // Too short
    let data = [0x47, 0x40, 0x00];
    assert!(parse_ts_packet(&data).is_err());

    // Invalid sync byte
    let data = vec![0xFF; TS_PACKET_SIZE];
    assert!(parse_ts_packet(&data).is_err());

    // Empty data
    assert!(parse_ts_packet(&[]).is_err());
}

#[test]
fn test_parse_ts_packet_with_adaptation() {
    // TS packet with adaptation field
    let mut data = vec![0; TS_PACKET_SIZE];
    data[0] = 0x47; // sync byte
    data[1] = 0x00; // PUSI = 0, PID high = 0
    data[2] = 0x00; // PID low = 0
    data[3] = 0x30; // Adaptation = 11 (both adaptation and payload), CC = 0
    data[4] = 10; // Adaptation field length = 10

    let packet = parse_ts_packet(&data).unwrap();
    assert_eq!(packet.pid, 0);
    assert!(!packet.payload_unit_start);
    // Payload should start after header(4) + adaptation_length_field(1) + adaptation(10) = 15
    assert!(packet.payload.len() < TS_PACKET_SIZE);
}

#[test]
fn test_parse_pes_invalid() {
    // Too short
    let data = [0x00, 0x00, 0x01];
    assert!(parse_pes(&data).is_err());

    // Invalid start code
    let data = [0xFF, 0xFF, 0xFF, 0xE0, 0x00, 0x10];
    assert!(parse_pes(&data).is_err());

    // Empty data
    assert!(parse_pes(&[]).is_err());
}

#[test]
fn test_parse_pes_basic() {
    // Minimal valid PES packet
    let data = [
        0x00, 0x00, 0x01, // Start code
        0xE0, // Stream ID (video)
        0x00, 0x00, // PES packet length
        0x80, 0x00, 0x00, // Optional header (no PTS/DTS)
    ];

    let pes = parse_pes(&data).unwrap();
    assert_eq!(pes.pts, None);
    assert!(pes.payload.is_empty());
}

#[test]
fn test_parse_pat_empty() {
    // Empty payload
    let result = parse_pat(&[], false);
    assert!(result.is_ok());
    assert_eq!(result.unwrap().len(), 0);

    // Invalid table ID (with PUSI set, pointer_field = 0)
    let data = [0x00, 0xFF, 0x00]; // pointer_field=0, wrong table_id
    let result = parse_pat(&data, true);
    assert!(result.is_ok());
    assert_eq!(result.unwrap().len(), 0);
}

#[test]
fn test_parse_pmt_empty() {
    // Empty payload
    let result = parse_pmt(&[], false);
    assert!(result.is_ok());
    assert_eq!(result.unwrap().len(), 0);

    // Invalid table ID (with PUSI set, pointer_field = 0)
    let data = [0x00, 0x00, 0x00]; // pointer_field=0, wrong table_id (should be 0x02)
    let result = parse_pmt(&data, true);
    assert!(result.is_ok());
    assert_eq!(result.unwrap().len(), 0);
}

#[test]
fn test_ts_info() {
    // Test empty TS info
    let info = TsInfo {
        video_pid: None,
        sample_count: 0,
        samples: Vec::new(),
        timestamps: Vec::new(),
    };
    assert_eq!(info.video_pid, None);
    assert_eq!(info.sample_count, 0);
}

#[test]
fn test_parse_ts_empty() {
    // Empty data should fail
    let result = parse_ts(&[]);
    assert!(result.is_ok()); // Returns empty info, not error

    let info = result.unwrap();
    assert_eq!(info.video_pid, None);
    assert_eq!(info.sample_count, 0);
}

#[test]
fn test_extract_av1_samples_empty() {
    let result = extract_av1_samples(&[]);
    assert!(result.is_ok());
    assert_eq!(result.unwrap().len(), 0);
}

#[test]
fn test_extract_avc_samples_empty() {
    // Empty data: should succeed with no samples (no PMT, no AVC PID)
    let result = extract_avc_samples(&[]);
    assert!(result.is_ok());
    assert_eq!(result.unwrap().len(), 0);
}

#[test]
fn test_extract_hevc_samples_empty() {
    // Empty data: should succeed with no samples (no PMT, no HEVC PID)
    let result = extract_hevc_samples(&[]);
    assert!(result.is_ok());
    assert_eq!(result.unwrap().len(), 0);
}

#[test]
fn test_split_annex_b_empty() {
    let result = split_annex_b_nal_units(&[]);
    assert_eq!(result.len(), 0);
}

#[test]
fn test_split_annex_b_3byte_start_code() {
    // Two NAL units separated by 3-byte start codes
    let data = [
        0x00, 0x00, 0x01, 0x67, 0xAA, 0xBB, // SPS NAL (type 7)
        0x00, 0x00, 0x01, 0x65, 0xCC, 0xDD, // IDR NAL (type 5)
    ];
    let nal_units = split_annex_b_nal_units(&data);
    assert_eq!(nal_units.len(), 2);
    assert_eq!(nal_units[0], [0x67, 0xAA, 0xBB]);
    assert_eq!(nal_units[1], [0x65, 0xCC, 0xDD]);
}

#[test]
fn test_split_annex_b_4byte_start_code() {
    // Two NAL units separated by 4-byte start codes
    let data = [
        0x00, 0x00, 0x00, 0x01, 0x67, 0xAA, // SPS NAL
        0x00, 0x00, 0x00, 0x01, 0x65, 0xBB, // IDR NAL
    ];
    let nal_units = split_annex_b_nal_units(&data);
    assert_eq!(nal_units.len(), 2);
    assert_eq!(nal_units[0], [0x67, 0xAA]);
    assert_eq!(nal_units[1], [0x65, 0xBB]);
}

#[test]
fn test_is_avc_keyframe() {
    // IDR slice (type 5) is keyframe
    assert!(is_avc_keyframe(&[0x65, 0x00])); // 0x65 & 0x1F = 5
                                             // Non-IDR slice (type 1) is not a keyframe
    assert!(!is_avc_keyframe(&[0x41, 0x00])); // 0x41 & 0x1F = 1
                                              // SPS (type 7) is not a keyframe
    assert!(!is_avc_keyframe(&[0x67, 0x00])); // 0x67 & 0x1F = 7
                                              // Empty is not keyframe
    assert!(!is_avc_keyframe(&[]));
}

#[test]
fn test_is_hevc_keyframe() {
    // IDR_W_RADL (type 19 = 0x13): nal_unit_type in bits [6:1] of first byte
    // First byte = (19 << 1) = 0x26
    let idr_nal = [0x26, 0x01];
    assert!(is_hevc_keyframe(&idr_nal));

    // CRA_NUT (type 21 = 0x15): first byte = (21 << 1) = 0x2A
    let cra_nal = [0x2A, 0x01];
    assert!(is_hevc_keyframe(&cra_nal));

    // TRAIL_R (type 1): first byte = (1 << 1) = 0x02 - not keyframe
    let trail_nal = [0x02, 0x01];
    assert!(!is_hevc_keyframe(&trail_nal));

    // Empty is not keyframe
    assert!(!is_hevc_keyframe(&[]));
}
