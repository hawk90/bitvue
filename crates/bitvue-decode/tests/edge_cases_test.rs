//! Edge cases and boundaries of the AV1 decoder's entry points: empty and malformed input, the
//! IVF size, count and timestamp limits, `decode_from_file`'s path and file checks, and
//! `validate_frame`'s limits.
//!
//! Each test drives the crate's own code to the check its name names and asserts on that
//! check's answer. (This file used to compare limit constants with themselves -- `MAX + 1 > MAX`
//! -- and its file tests used temporary directories outside the working directory, so every one
//! of them was refused by the path check before reaching the check it was named after, #780.)

use bitvue_av1_codec::ivf::IVF_MAX_FRAME_SIZE;
use bitvue_av1_codec::MAX_FRAME_LUMA_SAMPLES;
use bitvue_decode::decoder::{
    detect_format, validate_frame, Av1Decoder, ChromaFormat, DecodeError, DecodedFrame, FrameType,
    VideoFormat,
};
use bitvue_engine::limits::MAX_BUFFER_SIZE;
use std::fs;
use std::path::Path;
use std::sync::Arc;
use tempfile::TempDir;

const CLIP: &str = "av1_aomenc_testsrc2.ivf";

fn test_data(name: &str) -> Vec<u8> {
    fs::read(format!(
        "{}/../../test_data/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap_or_else(|e| panic!("test_data/{name}: {e}"))
}

/// A temporary directory below the working directory (the crate directory under `cargo test`),
/// so `decode_from_file`'s path check lets its files through.
fn local_dir() -> TempDir {
    TempDir::new_in(".").unwrap()
}

/// The error message of `decode_from_file(path)`; panics if it decoded.
fn file_error(path: impl AsRef<Path>) -> String {
    match Av1Decoder::new().unwrap().decode_from_file(path) {
        Err(DecodeError::Decode(m)) => m,
        other => panic!("{:?}", other.map(|f| f.len())),
    }
}

/// The error message of `decode_all(data)`; panics if it decoded.
fn decode_error(data: &[u8]) -> String {
    match Av1Decoder::new().unwrap().decode_all(data) {
        Err(DecodeError::Decode(m)) => m,
        other => panic!("{:?}", other.map(|f| f.len())),
    }
}

/// A 32-byte IVF file header for AV1, packets after it.
fn ivf_header() -> Vec<u8> {
    let mut header = Vec::new();
    header.extend_from_slice(b"DKIF");
    header.extend_from_slice(&0u16.to_le_bytes()); // version
    header.extend_from_slice(&32u16.to_le_bytes()); // header size
    header.extend_from_slice(b"AV01");
    header.extend_from_slice(&64u16.to_le_bytes());
    header.extend_from_slice(&64u16.to_le_bytes());
    header.extend_from_slice(&30u32.to_le_bytes()); // timebase
    header.extend_from_slice(&1u32.to_le_bytes());
    header.extend_from_slice(&1u32.to_le_bytes()); // frame count
    header.extend_from_slice(&0u32.to_le_bytes()); // reserved
    header
}

/// An IVF file of the clip's key frame packet stamped `timestamp`.
fn key_frame_ivf(timestamp: u64) -> Vec<u8> {
    let clip = test_data(CLIP);
    let size = u32::from_le_bytes(clip[32..36].try_into().unwrap()) as usize;
    let mut data = ivf_header();
    data.extend_from_slice(&(size as u32).to_le_bytes());
    data.extend_from_slice(&timestamp.to_le_bytes());
    data.extend_from_slice(&clip[44..44 + size]);
    data
}

/// A frame `validate_frame` accepts: 4:2:0 planes of `bit_depth`'s sample size.
fn frame(width: u32, height: u32, bit_depth: u8) -> DecodedFrame {
    let bytes = if bit_depth > 8 { 2 } else { 1 };
    let (cw, ch) = ChromaFormat::Yuv420.plane_dims(width as usize, height as usize);
    let plane = |n: usize| -> Arc<[u8]> { vec![128u8; n * bytes].into() };
    DecodedFrame {
        width,
        height,
        bit_depth,
        y_plane: plane(width as usize * height as usize),
        y_stride: width as usize,
        u_plane: Some(plane(cw * ch)),
        u_stride: cw,
        v_plane: Some(plane(cw * ch)),
        v_stride: cw,
        timestamp: 0,
        frame_type: Some(FrameType::Key),
        qp_avg: Some(25),
        chroma_format: ChromaFormat::Yuv420,
    }
}

// ---- empty and malformed input -------------------------------------------------------------

/// No bytes is a raw OBU stream of one empty packet: dav1d refuses it, and that is the error.
#[test]
fn empty_input_is_the_refusal_of_its_one_packet() {
    let m = decode_error(&[]);
    assert!(m.starts_with("packet 0 (ts=0): "), "{m}");
    assert!(m.ends_with("(0 frame(s) decoded, 1 failure(s))"), "{m}");
}

/// An IVF magic with less than the 32-byte file header is the IVF header parser's error, before
/// any packet (not a raw OBU stream).
#[test]
fn an_ivf_header_shorter_than_32_bytes_is_refused() {
    for len in [4, 6, 31] {
        let data = &ivf_header()[..len];
        let parser = bitvue_av1_codec::parse_ivf_header(data).unwrap_err();
        assert_eq!(decode_error(data), parser.to_string(), "{len}");
    }
    // the whole header and no packet: nothing to decode
    assert_eq!(decode_error(&ivf_header()), "Failed to decode any frames");
}

/// A zero-size IVF packet is sent as empty data, which dav1d refuses: the failure of that
/// packet, not a silent skip.
#[test]
fn a_zero_size_ivf_packet_is_the_failure_of_that_packet() {
    let mut data = ivf_header();
    data.extend_from_slice(&0u32.to_le_bytes());
    data.extend_from_slice(&7u64.to_le_bytes());
    let m = decode_error(&data);
    assert!(m.starts_with("packet 0 (ts=7): "), "{m}");
}

/// Four bytes that are no AV1 stream (an H.264 delimiter, read as a reserved OBU): dav1d takes
/// them and shows nothing, and the decoder still decodes a real packet afterwards.
#[test]
fn a_non_av1_packet_gives_no_picture_and_the_decoder_keeps_working() {
    let mut decoder = Av1Decoder::new().unwrap();
    decoder.send_data(&[0x00, 0x00, 0x01, 0x09], 0).unwrap();
    assert!(matches!(decoder.get_frame(), Err(DecodeError::NoFrame)));
    let frames = decoder.decode_all(&key_frame_ivf(3)).unwrap();
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0].timestamp, 3);
}

/// A version and header size of all ones in 10 bytes: the IVF header parser's own error,
/// before any packet.
#[test]
fn a_garbage_ivf_header_is_refused() {
    let mut data = b"DKIF".to_vec();
    data.extend_from_slice(&[0xFF; 4]);
    data.extend_from_slice(&[0xFF; 2]);
    let parser = bitvue_av1_codec::parse_ivf_header(&data).unwrap_err();
    assert_eq!(decode_error(&data), parser.to_string());
}

// ---- IVF packet limits ---------------------------------------------------------------------

/// A packet declaring `IVF_MAX_FRAME_SIZE` bytes is read as a packet (here cut short); one
/// byte more is a garbage size that ends the stream without reading or allocating it.
#[test]
fn a_packet_size_above_the_limit_ends_the_stream_and_at_the_limit_is_read() {
    for (declared, expected) in [
        (IVF_MAX_FRAME_SIZE as u32, "of 104857600 payload bytes"),
        (IVF_MAX_FRAME_SIZE as u32 + 1, "exceeds the maximum"),
        (u32::MAX, "exceeds the maximum"),
    ] {
        let mut data = ivf_header();
        data.extend_from_slice(&declared.to_le_bytes());
        data.extend_from_slice(&0u64.to_le_bytes());
        data.extend_from_slice(&[0u8; 500]);
        let m = decode_error(&data);
        assert!(m.starts_with("packet 0: "), "{declared}: {m}");
        assert!(m.contains(expected), "{declared}: {m}");
    }
}

/// A packet timestamp up to `i64::MAX` is the frame's timestamp; one past it is the error of
/// the whole call, before the packet is sent.
#[test]
fn an_ivf_timestamp_past_i64_max_is_refused_and_i64_max_is_kept() {
    let frames = Av1Decoder::new()
        .unwrap()
        .decode_all(&key_frame_ivf(i64::MAX as u64))
        .unwrap();
    assert_eq!(frames[0].timestamp, i64::MAX);
    for ts in [i64::MAX as u64 + 1, u64::MAX] {
        assert_eq!(
            decode_error(&key_frame_ivf(ts)),
            "IVF frame timestamp is out of valid range",
            "{ts}"
        );
    }
}

/// dav1d refuses a picture larger than AV1 level 6.3 allows (`base_settings`): the fuzz clip
/// declaring one is an error, not a multi-gigabyte allocation.
#[test]
fn a_picture_above_the_level_limit_is_refused() {
    const { assert!(MAX_FRAME_LUMA_SAMPLES < 65536 * 65536) };
    let m = decode_error(&test_data("av1_fuzz_dav1d_oversized_picture.ivf"));
    assert!(m.starts_with("packet 0 (ts="), "{m}");
}

// ---- decode_from_file ----------------------------------------------------------------------

/// `MAX_FILE_SIZE` bytes pass the size check (and then fail on the format: zeros are no known
/// signature); one byte more is refused by the size check, before anything is read. Sparse
/// files, so nothing is written.
#[cfg(unix)]
#[test]
fn a_file_above_max_file_size_is_refused_before_it_is_read() {
    use bitvue_engine::limits::MAX_FILE_SIZE;

    let dir = local_dir();
    let path = dir.path().join("big.ivf");
    let file = fs::File::create(&path).unwrap();
    file.set_len(MAX_FILE_SIZE).unwrap();
    assert_eq!(
        file_error(&path),
        "Unknown video format - could not detect from magic number"
    );
    file.set_len(MAX_FILE_SIZE + 1).unwrap();
    assert_eq!(
        file_error(&path),
        format!(
            "File size {} bytes exceeds maximum {MAX_FILE_SIZE} bytes",
            MAX_FILE_SIZE + 1
        )
    );
}

/// The 32-byte signature read: a file of 31 bytes cannot be read, 32 bytes of IVF header is
/// read and decodes nothing, a known container that is neither IVF nor Annex B is refused by
/// name.
#[test]
fn decode_from_file_needs_a_32_byte_header_of_a_supported_format() {
    let dir = local_dir();
    let write = |name: &str, bytes: &[u8]| {
        let path = dir.path().join(name);
        fs::write(&path, bytes).unwrap();
        path
    };
    let short = write("short.ivf", &ivf_header()[..31]);
    assert!(file_error(&short).starts_with("Failed to read file header: "));
    let header_only = write("header.ivf", &ivf_header());
    assert_eq!(file_error(&header_only), "Failed to decode any frames");
    let mut mp4 = vec![0, 0, 0, 0x20];
    mp4.extend_from_slice(b"ftyp");
    mp4.resize(64, 0);
    let mp4 = write("clip.mp4", &mp4);
    assert!(
        file_error(&mp4).starts_with("Unsupported video format: Mp4."),
        "{}",
        file_error(&mp4)
    );
}

/// An Annex B-looking file is read whole and decoded as a raw OBU stream: dav1d finds no AV1
/// picture in H.264, which is the "nothing decoded" error, not a refusal.
#[test]
fn an_annex_b_file_is_read_whole_and_given_to_dav1d() {
    let dir = local_dir();
    let path = dir.path().join("stream.h264");
    fs::write(&path, test_data("avc_test.h264")).unwrap();
    assert_eq!(file_error(&path), "Failed to decode any frames");
}

/// A `..` path that leads out of the working directory is refused by the path check (the file
/// exists, so it is not refused for being missing).
#[test]
fn a_parent_directory_path_out_of_the_working_directory_is_refused() {
    let outside = Path::new("..").join("..").join("test_data").join(CLIP);
    assert!(outside.exists());
    assert_eq!(
        file_error(&outside),
        "Path outside working directory not allowed"
    );
    // ... and one that comes back in is fine
    let dir = local_dir();
    let name = dir.path().file_name().unwrap();
    fs::write(dir.path().join(CLIP), test_data(CLIP)).unwrap();
    let back_in = dir.path().join("..").join(name).join(CLIP);
    let frames = Av1Decoder::new()
        .unwrap()
        .decode_from_file(&back_in)
        .unwrap();
    assert_eq!(frames.len(), 12);
}

#[test]
fn an_absolute_path_outside_the_working_directory_is_refused() {
    let outside = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../test_data")
        .join(CLIP);
    assert_eq!(
        file_error(outside),
        "Path outside working directory not allowed"
    );
}

/// A symlink below the working directory to a file outside it is refused: the check is on the
/// resolved path.
#[cfg(unix)]
#[test]
fn a_symlink_out_of_the_working_directory_is_refused() {
    let dir = local_dir();
    let link = dir.path().join("link.ivf");
    let target = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../test_data")
        .join(CLIP);
    std::os::unix::fs::symlink(&target, &link).unwrap();
    assert_eq!(
        file_error(&link),
        "Path outside working directory not allowed"
    );
}

#[test]
fn a_missing_file_is_an_invalid_path() {
    let dir = local_dir();
    assert!(file_error(dir.path().join("missing.ivf")).starts_with("Invalid path: "));
    assert!(file_error("/this/path/does/not/exist.ivf").starts_with("Invalid path: "));
}

/// An unreadable file below the working directory fails to open.
#[cfg(unix)]
#[test]
fn an_unreadable_file_fails_to_open() {
    use std::os::unix::fs::PermissionsExt;
    let dir = local_dir();
    let path = dir.path().join("locked.ivf");
    fs::write(&path, test_data(CLIP)).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
    let readable_anyway = fs::File::open(&path).is_ok(); // root ignores the mode
    let result = Av1Decoder::new().unwrap().decode_from_file(&path);
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    if !readable_anyway {
        match result {
            Err(DecodeError::Decode(m)) => assert!(m.starts_with("Failed to open file: "), "{m}"),
            other => panic!("{:?}", other.map(|f| f.len())),
        }
    }
}

/// A directory below the working directory is no file: it fails to open (Windows) or to read
/// (Unix opens it and fails the first read).
#[test]
fn a_directory_is_not_decoded() {
    let dir = local_dir();
    let m = file_error(dir.path());
    assert!(
        m.starts_with("Failed to open file: ") || m.starts_with("Failed to read file header: "),
        "{m}"
    );
}

/// A file name that is not UTF-8 is opened like any other (here: an empty file, whose header
/// cannot be read).
#[cfg(unix)]
#[test]
fn a_non_utf8_file_name_is_opened() {
    use std::os::unix::ffi::OsStringExt;
    let dir = local_dir();
    let path = dir
        .path()
        .join(std::ffi::OsString::from_vec(vec![0xFF, 0xFE, 0xFD, 0xFC]));
    // APFS (macOS) refuses a name that is not UTF-8; ext4 takes it
    let created = fs::File::create(&path).is_ok();
    assert!(
        created || cfg!(target_os = "macos"),
        "could not create the file"
    );
    if created {
        assert!(file_error(&path).starts_with("Failed to read file header: "));
    }
}

/// Non-ASCII and backslash file names decode like any other.
#[test]
fn unicode_and_backslash_file_names_decode() {
    let dir = local_dir();
    let mut names = vec!["test_视频_ivf文件.ivf"];
    if cfg!(unix) {
        names.push("sub\\clip.ivf"); // a backslash is a file name character on Unix
    }
    for name in names {
        let path = dir.path().join(name);
        fs::write(&path, test_data(CLIP)).unwrap();
        let frames = Av1Decoder::new().unwrap().decode_from_file(&path).unwrap();
        assert_eq!(frames.len(), 12, "{name}");
    }
}

/// A Windows absolute path on Unix is a relative file name that does not exist.
#[cfg(unix)]
#[test]
fn a_windows_path_on_unix_is_a_missing_relative_file() {
    assert!(file_error("C:\\Users\\test\\video.ivf").starts_with("Invalid path: "));
}

// ---- detect_format -------------------------------------------------------------------------

/// Each signature at the shortest length that holds it, and one byte short of it.
#[test]
fn detect_format_reads_each_signature_at_its_shortest_length() {
    assert_eq!(detect_format(b"DKIF"), VideoFormat::Ivf);
    assert_eq!(detect_format(b"DKI"), VideoFormat::Unknown);
    assert_eq!(detect_format(b"\0\0\0\x20ftyp"), VideoFormat::Mp4);
    assert_eq!(detect_format(b"\0\0\0\x20fty"), VideoFormat::Unknown);
    assert_eq!(detect_format(b"\x1a\x45\xdf\xa3"), VideoFormat::Mkv);
    assert_eq!(detect_format(b"\0\0\0\x01"), VideoFormat::AnnexB);
    assert_eq!(detect_format(b"\0\0\x01\x67"), VideoFormat::AnnexB);
    // a three-byte start code alone is too short to look at
    assert_eq!(detect_format(b"\0\0\x01"), VideoFormat::Unknown);
    assert_eq!(detect_format(b"\0\0\0\0"), VideoFormat::Unknown);
    // TS: a sync byte at 0 and at 188
    let mut ts = vec![0u8; 189];
    ts[0] = 0x47;
    ts[188] = 0x47;
    assert_eq!(detect_format(&ts), VideoFormat::Ts);
    assert_eq!(detect_format(&ts[..188]), VideoFormat::Unknown);
    ts[188] = 0x46;
    assert_eq!(detect_format(&ts), VideoFormat::Unknown);
}

/// A signature counts only at the start: a BOM or line ending before or after it is not
/// skipped over.
#[test]
fn detect_format_looks_only_at_the_start() {
    assert_eq!(detect_format(b"\xEF\xBB\xBFDKIF"), VideoFormat::Unknown);
    assert_eq!(detect_format(b"\r\nDKIF"), VideoFormat::Unknown);
    assert_eq!(detect_format(b"DKIF\r\n"), VideoFormat::Ivf);
}

// ---- validate_frame ------------------------------------------------------------------------

#[test]
fn validate_frame_refuses_a_zero_dimension_and_takes_one_by_one() {
    assert!(matches!(
        validate_frame(&frame(0, 16, 8)),
        Err(DecodeError::UnsupportedFormat)
    ));
    assert!(matches!(
        validate_frame(&frame(16, 0, 8)),
        Err(DecodeError::UnsupportedFormat)
    ));
    validate_frame(&frame(1, 1, 8)).unwrap();
}

/// An unusual bit depth is only logged: planes of its sample size validate.
#[test]
fn validate_frame_takes_an_unusual_bit_depth_with_planes_of_its_size() {
    for depth in [1, 7, 9, 11, 15, 16] {
        validate_frame(&frame(6, 4, depth)).unwrap_or_else(|e| panic!("{depth}: {e}"));
    }
}

/// `validate_frame` has no dimension limit of its own (the decoders bound their pictures):
/// 8192x8192 and one column more both validate.
#[test]
fn validate_frame_has_no_dimension_limit() {
    validate_frame(&frame(8192, 8192, 8)).unwrap();
    validate_frame(&frame(8193, 8192, 8)).unwrap();
}

#[test]
fn validate_frame_refuses_chroma_planes_of_no_format_or_of_two_sizes() {
    let mut odd = frame(1920, 1080, 8);
    odd.u_plane = Some(vec![0u8; 100].into());
    odd.v_plane = Some(vec![0u8; 100].into());
    let m = validate_frame(&odd).unwrap_err().to_string();
    assert_eq!(
        m,
        "Decode failed: Invalid U plane size: 100 (expected 4:2:0, 4:2:2, or 4:4:4)"
    );

    let mut mixed = frame(1920, 1080, 8);
    mixed.v_plane = Some(vec![0u8; 1920 * 1080 / 2].into()); // 4:2:2 next to a 4:2:0 U
    let m = validate_frame(&mixed).unwrap_err().to_string();
    assert_eq!(
        m,
        "Decode failed: U/V plane size mismatch: U=518400, V=1036800"
    );
}

// ---- concurrency and sharing ---------------------------------------------------------------

/// Decoders on several threads at once each give the pictures one decoder gives alone.
#[test]
fn decoders_on_several_threads_decode_independently() {
    let clip = Arc::new(test_data(CLIP));
    let alone = Av1Decoder::new().unwrap().decode_all(&clip).unwrap();
    let handles: Vec<_> = (0..3)
        .map(|_| {
            let clip = Arc::clone(&clip);
            std::thread::spawn(move || Av1Decoder::new().unwrap().decode_all(&clip).unwrap())
        })
        .collect();
    for handle in handles {
        let frames = handle.join().unwrap();
        assert_eq!(frames.len(), alone.len());
        for (a, b) in frames.iter().zip(&alone) {
            assert_eq!(a.y_plane, b.y_plane);
            assert_eq!(a.u_plane, b.u_plane);
            assert_eq!(a.v_plane, b.v_plane);
        }
    }
}

#[test]
fn cloned_frames_share_their_planes() {
    let frame = frame(64, 32, 8);
    let clone = frame.clone();
    assert!(Arc::ptr_eq(&frame.y_plane, &clone.y_plane));
    assert!(Arc::ptr_eq(
        frame.u_plane.as_ref().unwrap(),
        clone.u_plane.as_ref().unwrap()
    ));
}

/// The buffer limit of `bitvue_engine` the decoder's callers use, at and past it.
#[test]
fn buffer_size_validation_is_inclusive_at_the_limit() {
    assert!(bitvue_engine::limits::validate_buffer_size(MAX_BUFFER_SIZE).is_ok());
    assert!(bitvue_engine::limits::validate_buffer_size(MAX_BUFFER_SIZE + 1).is_err());
}

bitvue_test_alloc::install!();
