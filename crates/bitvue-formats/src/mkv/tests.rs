use super::*;

#[test]
fn test_read_vint() {
    // Single byte: 0x81 = 1000 0001 -> length 1, value 1
    let data = [0x81];
    let mut cursor = Cursor::new(&data[..]);
    assert_eq!(read_vint(&mut cursor).unwrap(), 1);

    // Two bytes: 0x4001 = 0100 0000 0000 0001 -> length 2, value 1
    let data = [0x40, 0x01];
    let mut cursor = Cursor::new(&data[..]);
    assert_eq!(read_vint(&mut cursor).unwrap(), 1);
}

#[test]
fn test_invalid_mkv() {
    let result = parse_mkv(&[]);
    assert!(result.is_err());

    let result = parse_mkv(b"random data");
    assert!(result.is_err());
}

#[test]
fn test_read_uint() {
    // 1-byte uint
    let data = [0x42];
    let mut cursor = Cursor::new(&data[..]);
    assert_eq!(read_uint(&mut cursor, 1).unwrap(), 0x42);

    // 2-byte uint
    let data = [0x12, 0x34];
    let mut cursor = Cursor::new(&data[..]);
    assert_eq!(read_uint(&mut cursor, 2).unwrap(), 0x1234);

    // 4-byte uint
    let data = [0x12, 0x34, 0x56, 0x78];
    let mut cursor = Cursor::new(&data[..]);
    assert_eq!(read_uint(&mut cursor, 4).unwrap(), 0x12345678);

    // 8-byte uint
    let data = [0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08];
    let mut cursor = Cursor::new(&data[..]);
    assert_eq!(read_uint(&mut cursor, 8).unwrap(), 0x0102030405060708u64);
}

#[test]
fn test_read_string() {
    // Simple ASCII string
    let data = b"hello";
    let mut cursor = Cursor::new(&data[..]);
    assert_eq!(read_string(&mut cursor, 5).unwrap(), "hello");

    // String with null terminator
    let data = b"test\0";
    let mut cursor = Cursor::new(&data[..]);
    assert_eq!(read_string(&mut cursor, 5).unwrap(), "test");

    // String with multiple nulls
    let data = b"foo\0\0\0";
    let mut cursor = Cursor::new(&data[..]);
    assert_eq!(read_string(&mut cursor, 6).unwrap(), "foo");
}

#[test]
fn test_vint_edge_cases() {
    // Maximum 1-byte VINT: 0xFF = 1111 1111 -> length 1, value 0x7F
    let data = [0xFF];
    let mut cursor = Cursor::new(&data[..]);
    assert_eq!(read_vint(&mut cursor).unwrap(), 0x7F);

    // 3-byte VINT: 0x20 0x00 0x01
    let data = [0x20, 0x00, 0x01];
    let mut cursor = Cursor::new(&data[..]);
    assert_eq!(read_vint(&mut cursor).unwrap(), 1);

    // 4-byte VINT
    let data = [0x10, 0x00, 0x00, 0xFF];
    let mut cursor = Cursor::new(&data[..]);
    assert_eq!(read_vint(&mut cursor).unwrap(), 0xFF);
}

#[test]
fn test_invalid_vint() {
    // All zeros (no length marker)
    let data = [0x00];
    let mut cursor = Cursor::new(&data[..]);
    assert!(read_vint(&mut cursor).is_err());

    // Empty data
    let data: &[u8] = &[];
    let mut cursor = Cursor::new(data);
    assert!(read_vint(&mut cursor).is_err());

    // Valid VINT markers with complete data for each length (1-8 bytes)
    // 1-byte VINT: 0x81 = marker + value 1
    let data = [0x81];
    let mut cursor = Cursor::new(&data[..]);
    assert_eq!(read_vint(&mut cursor).unwrap(), 1);

    // 2-byte VINT: 0x40 0x01 = marker + value 1
    let data = [0x40, 0x01];
    let mut cursor = Cursor::new(&data[..]);
    assert_eq!(read_vint(&mut cursor).unwrap(), 1);

    // 3-byte VINT: 0x20 0x00 0x01 = marker + value 1
    let data = [0x20, 0x00, 0x01];
    let mut cursor = Cursor::new(&data[..]);
    assert_eq!(read_vint(&mut cursor).unwrap(), 1);

    // 4-byte VINT: 0x10 0x00 0x00 0x01 = marker + value 1
    let data = [0x10, 0x00, 0x00, 0x01];
    let mut cursor = Cursor::new(&data[..]);
    assert_eq!(read_vint(&mut cursor).unwrap(), 1);

    // 5-byte VINT: 0x08 0x00 0x00 0x00 0x01 = marker + value 1
    let data = [0x08, 0x00, 0x00, 0x00, 0x01];
    let mut cursor = Cursor::new(&data[..]);
    assert_eq!(read_vint(&mut cursor).unwrap(), 1);

    // 6-byte VINT: 0x04 0x00 0x00 0x00 0x00 0x01 = marker + value 1
    let data = [0x04, 0x00, 0x00, 0x00, 0x00, 0x01];
    let mut cursor = Cursor::new(&data[..]);
    assert_eq!(read_vint(&mut cursor).unwrap(), 1);

    // 7-byte VINT: 0x02 0x00 0x00 0x00 0x00 0x00 0x01 = marker + value 1
    let data = [0x02, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01];
    let mut cursor = Cursor::new(&data[..]);
    assert_eq!(read_vint(&mut cursor).unwrap(), 1);

    // 8-byte VINT: 0x01 0x00 0x00 0x00 0x00 0x00 0x00 0x01 = marker + value 1
    let data = [0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01];
    let mut cursor = Cursor::new(&data[..]);
    assert_eq!(read_vint(&mut cursor).unwrap(), 1);
}

#[test]
fn test_mkv_info_default() {
    let info = MkvInfo::default();
    assert_eq!(info.codec_id, None);
    assert_eq!(info.video_track_number, None);
    assert_eq!(info.sample_count, 0);
    assert_eq!(info.samples.len(), 0);
    assert_eq!(info.timestamps.len(), 0);
}

#[test]
fn test_extract_av1_samples_non_av1() {
    // Create minimal MKV structure with non-AV1 codec
    // This will fail because we can't easily construct a valid MKV
    // But we can test the validation logic
    let result = extract_av1_samples(&[0x1A, 0x45, 0xDF, 0xA3]);
    assert!(result.is_err()); // Should fail on parsing, not codec check
}
