use super::*;

#[test]
fn test_empty_data() {
    let result = parse_mp4(&[]);
    assert!(result.is_err());
}

#[test]
fn test_codec_detection() {
    // Create a minimal MP4 structure with ftyp and moov boxes
    // This is a simplified structure just for testing codec detection
    let mut data = Vec::new();

    // ftyp box
    data.extend_from_slice(&24u32.to_be_bytes()); // size
    data.extend_from_slice(b"ftyp"); // type
    data.extend_from_slice(b"isom"); // major brand
    data.extend_from_slice(&0u32.to_be_bytes()); // minor version
    data.extend_from_slice(b"isom"); // compatible brand
    data.extend_from_slice(b"av01"); // compatible brand

    // This is just a basic structure test - a real MP4 would have more boxes
    let result = parse_mp4(&data);
    assert!(result.is_ok());

    let info = result.unwrap();
    assert_eq!(info.brand, Some("isom".to_string()));
    assert!(info.compatible_brands.contains(&"av01".to_string()));
}

#[test]
fn test_extract_non_av1_file() {
    // Test that extract_av1_samples rejects non-AV1 files
    let mut data = Vec::new();

    // Create minimal MP4 with non-AV1 codec
    // ftyp box
    data.extend_from_slice(&20u32.to_be_bytes());
    data.extend_from_slice(b"ftyp");
    data.extend_from_slice(b"isom");
    data.extend_from_slice(&0u32.to_be_bytes());
    data.extend_from_slice(b"isom");

    // For now, this will fail because there's no moov/stsd box
    // But it demonstrates the validation
    let result = extract_av1_samples(&data);
    // Should fail because no codec info or non-AV1 codec
    assert!(result.is_err());
}
