use super::*;

fn cur(d: &[u8]) -> Cursor<&[u8]> {
    Cursor::new(d)
}

fn vint(d: &[u8]) -> Result<u64, BitvueError> {
    read_vint(&mut cur(d))
}

fn invalid(r: Result<impl std::fmt::Debug, BitvueError>, needle: &str) {
    let e = r.unwrap_err().to_string();
    assert!(e.contains(needle), "{e}");
}

// ---- read_vint ----

#[test]
fn vint_widths_one_to_four_bytes() {
    assert_eq!(vint(&[0x80]).unwrap(), 0);
    assert_eq!(vint(&[0xFF]).unwrap(), 0x7F);
    assert_eq!(vint(&[0x40, 0x00]).unwrap(), 0);
    assert_eq!(vint(&[0x7F, 0xFF]).unwrap(), 0x3FFF);
    assert_eq!(vint(&[0x20, 0x00, 0x00]).unwrap(), 0);
    assert_eq!(vint(&[0x3F, 0xFF, 0xFF]).unwrap(), 0x1F_FFFF);
    assert_eq!(vint(&[0x10, 0x00, 0x00, 0x00]).unwrap(), 0);
    assert_eq!(vint(&[0x1F, 0xFF, 0xFF, 0xFF]).unwrap(), 0x0FFF_FFFF);
    // the marker is the first 1 bit; lower data bits of the first byte are value bits
    assert_eq!(vint(&[0x5A, 0xBC]).unwrap(), 0x1ABC);
    assert_eq!(vint(&[0x12, 0x34, 0x56, 0x78]).unwrap(), 0x0234_5678);
}

#[test]
fn vint_reads_only_its_own_bytes() {
    let d = [0x82, 0xAA, 0xBB];
    let mut c = cur(&d);
    assert_eq!(read_vint(&mut c).unwrap(), 2);
    assert_eq!(c.position(), 1);
    let d = [0x41, 0x02, 0xAA];
    let mut c = cur(&d);
    assert_eq!(read_vint(&mut c).unwrap(), 0x102);
    assert_eq!(c.position(), 2);
    assert_eq!(read_element_size(&mut cur(&[0x85])).unwrap(), 5);
}

#[test]
fn vint_rejects_zero_first_byte_and_truncation() {
    invalid(vint(&[0x00, 0x01]), "no marker bit");
    for d in [&[][..], &[0x40], &[0x20, 0x00], &[0x10, 0x00, 0x00]] {
        assert!(
            matches!(vint(d), Err(BitvueError::UnexpectedEof(_))),
            "{d:02x?}"
        );
    }
}

#[test]
fn vint_seven_byte_form_keeps_its_data_bit() {
    // marker at bit 1 of the first byte, bit 0 is the top data bit
    assert_eq!(
        vint(&[0x03, 0, 0, 0, 0, 0, 0x2A]).unwrap(),
        (1 << 48) | 0x2A
    );
    assert_eq!(vint(&[0x02, 0, 0, 0, 0, 0, 0x2A]).unwrap(), 0x2A);
}

#[test]
fn vint_eight_byte_sizes_are_valid() {
    assert_eq!(vint(&[0x01, 0, 0, 0, 0, 0, 0, 0x2A]).unwrap(), 0x2A);
    assert_eq!(vint(&[0x08, 0, 0, 0, 0x2A]).unwrap(), 0x2A);
    // an unknown size is all ones in the data bits
    assert_eq!(
        vint(&[0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]).unwrap(),
        (1 << 56) - 1
    );
}

// ---- read_uint / read_string ----

#[test]
fn uint_sizes() {
    assert_eq!(read_uint(&mut cur(&[]), 0).unwrap(), 0);
    assert_eq!(read_uint(&mut cur(&[0xFF; 16]), 16).unwrap(), u64::MAX); // high bytes shift out
    invalid(read_uint(&mut cur(&[0; 17]), 17), "Uint size 17");
    assert!(matches!(
        read_uint(&mut cur(&[1, 2]), 3),
        Err(BitvueError::UnexpectedEof(_))
    ));
    let d = [0, 0, 0, 0, 0, 0, 0, 0x2A, 0xEE];
    let mut c = cur(&d);
    assert_eq!(read_uint(&mut c, 8).unwrap(), 0x2A);
    assert_eq!(c.position(), 8);
}

#[test]
fn string_sizes_and_encodings() {
    assert_eq!(read_string(&mut cur(&[]), 0).unwrap(), "");
    assert_eq!(read_string(&mut cur(b"\0\0"), 2).unwrap(), "");
    // trailing NULs are trimmed, inner ones are kept
    assert_eq!(read_string(&mut cur(b"a\0b\0"), 4).unwrap(), "a\0b");
    // invalid UTF-8 falls back to lossy conversion and still trims NULs
    assert_eq!(
        read_string(&mut cur(&[b'V', 0xFF, b'1', 0]), 4).unwrap(),
        "V\u{FFFD}1"
    );
    assert_eq!(
        read_string(&mut cur("V_AV1".as_bytes()), 5).unwrap(),
        "V_AV1"
    );
    assert!(matches!(
        read_string(&mut cur(b"ab"), 3),
        Err(BitvueError::UnexpectedEof(_))
    ));
    invalid(read_string(&mut cur(&[]), 1_000_001), "exceeds maximum");
    // exactly the limit passes the size check (then runs out of data)
    assert!(matches!(
        read_string(&mut cur(&[]), 1_000_000),
        Err(BitvueError::UnexpectedEof(_))
    ));
}

// ---- parse_simple_block ----

fn video_info() -> MkvInfo {
    MkvInfo {
        video_track_number: Some(1),
        ..Default::default()
    }
}

/// SimpleBlock payload: track (1-byte vint), signed 16-bit relative timecode, flags, frame
fn block(track: u8, rel: i16, flags: u8, frame: &[u8]) -> Vec<u8> {
    let mut v = vec![0x80 | track];
    v.extend(rel.to_be_bytes());
    v.push(flags);
    v.extend_from_slice(frame);
    v
}

#[test]
fn simple_block_stores_frame_timestamp_and_keyframe_flag() {
    let mut info = video_info();
    let b1 = block(1, 10, 0x80, &[1, 2, 3]);
    let b2 = block(1, -4, 0x00, &[4]);
    let mut d = b1.clone();
    d.extend(&b2);
    let mut c = cur(&d);
    parse_simple_block(&mut c, b1.len(), 1000, &mut info).unwrap();
    assert_eq!(c.position(), b1.len() as u64);
    parse_simple_block(&mut c, b2.len(), 1000, &mut info).unwrap();
    assert_eq!(info.samples, vec![vec![1, 2, 3], vec![4]]);
    assert_eq!(info.timestamps, vec![Some(1010), Some(996)]);
    assert_eq!(info.key_frames, vec![1]); // 1-based index of the key frame
    assert_eq!(info.sample_count, 2);
}

#[test]
fn simple_block_key_frame_numbers_follow_the_sample_count() {
    let mut info = video_info();
    for (i, flags) in [0x80u8, 0x00, 0x00, 0x80].into_iter().enumerate() {
        let b = block(1, i as i16, flags, &[i as u8]);
        parse_simple_block(&mut cur(&b), b.len(), 0, &mut info).unwrap();
    }
    assert_eq!(info.key_frames, vec![1, 4]);
    // any other flag bit (reserved, invisible, discardable) is not a key frame
    let b = block(1, 0, 0x79, &[9]);
    parse_simple_block(&mut cur(&b), b.len(), 0, &mut info).unwrap();
    assert_eq!(info.key_frames, vec![1, 4]);
}

#[test]
fn simple_block_skips_other_tracks_and_leaves_the_cursor_after_them() {
    let mut info = video_info();
    let other = block(2, 0, 0x80, &[7, 7, 7, 7]);
    let mut d = other.clone();
    d.push(0xEE);
    let mut c = cur(&d);
    parse_simple_block(&mut c, other.len(), 0, &mut info).unwrap();
    assert_eq!(c.position(), other.len() as u64);
    assert!(info.samples.is_empty() && info.key_frames.is_empty());
    // no video track known at all: nothing is stored
    let mut none = MkvInfo::default();
    let b = block(1, 0, 0x80, &[1]);
    parse_simple_block(&mut cur(&b), b.len(), 0, &mut none).unwrap();
    assert!(none.samples.is_empty());
}

#[test]
fn simple_block_with_a_multi_byte_track_number() {
    let mut info = MkvInfo {
        video_track_number: Some(300),
        ..Default::default()
    };
    let mut b = vec![0x41, 0x2C]; // 2-byte vint = 300
    b.extend([0, 5, 0x80, 0xAA]);
    parse_simple_block(&mut cur(&b), b.len(), 100, &mut info).unwrap();
    assert_eq!(info.timestamps, vec![Some(105)]);
    assert_eq!(info.samples, vec![vec![0xAA]]);
}

#[test]
fn simple_block_with_no_frame_data_is_an_empty_sample() {
    let mut info = video_info();
    let b = block(1, 0, 0x00, &[]);
    parse_simple_block(&mut cur(&b), b.len(), 0, &mut info).unwrap();
    assert_eq!(info.samples, vec![Vec::<u8>::new()]);
}

#[test]
fn simple_block_truncation_is_an_error() {
    for cut in 0..4 {
        let full = block(1, 5, 0x80, &[1, 2, 3]);
        let b = &full[..cut];
        assert!(
            parse_simple_block(&mut cur(b), full.len(), 0, &mut video_info()).is_err(),
            "cut {cut}"
        );
    }
    // frame data shorter than the declared size
    let full = block(1, 5, 0x80, &[1, 2, 3]);
    let r = parse_simple_block(
        &mut cur(&full[..full.len() - 1]),
        full.len(),
        0,
        &mut video_info(),
    );
    assert!(matches!(r, Err(BitvueError::UnexpectedEof(_))));
}

#[test]
fn simple_block_timestamp_below_zero_saturates_at_zero() {
    // cluster timecode 0 with a negative relative timecode: 0, not (0 + -4) as u64 (#887)
    let mut info = video_info();
    let b = block(1, -4, 0x00, &[1]);
    parse_simple_block(&mut cur(&b), b.len(), 0, &mut info).unwrap();
    assert_eq!(info.timestamps, vec![Some(0)]);
}

#[test]
fn simple_block_with_a_declared_size_below_its_header_is_an_error_not_a_panic() {
    // #269: size 2 for a 4-byte header (track vint + 2 timecode bytes + flags) underflowed
    let b = block(1, 0, 0x80, &[1, 2, 3]);
    for size in [0, 1, 2, 3] {
        let mut info = video_info();
        let e = parse_simple_block(&mut cur(&b), size, 0, &mut info)
            .unwrap_err()
            .to_string();
        assert!(e.contains("less than its"), "{size}: {e}");
        assert_eq!(info.sample_count, 0);
    }
    // exactly the header: an empty frame, not an error
    let mut info = video_info();
    parse_simple_block(&mut cur(&b), 4, 0, &mut info).unwrap();
    assert_eq!(info.samples, vec![Vec::<u8>::new()]);
}

#[test]
fn simple_block_declaring_more_than_the_file_holds_fails_before_allocating() {
    // 2^28 - 1 is the largest size a 4-byte vint can declare
    let b = block(1, 0, 0x80, &[1, 2, 3]);
    let e = parse_simple_block(&mut cur(&b), (1 << 28) - 1, 0, &mut video_info());
    assert!(matches!(e, Err(BitvueError::UnexpectedEof(_))), "{e:?}");
}

// ---- top-level errors that hold regardless of ID decoding ----

#[test]
fn parse_mkv_rejects_short_and_foreign_data() {
    invalid(parse_mkv(&[0x1A, 0x45, 0xDF]), "too small");
    // exactly 4 bytes is long enough to look at, just not valid
    let e = parse_mkv(&[0x1A, 0x45, 0xDF, 0xA3])
        .unwrap_err()
        .to_string();
    assert!(!e.contains("too small"), "{e}");
    assert!(parse_mkv(&[0x1A, 0x45, 0xDF, 0xA3]).is_err()); // header id only
    assert!(parse_mkv(b"RIFF....AVI ").is_err());
    assert!(parse_mkv(&[0u8; 64]).is_err());
    assert!(extract_av1_samples(b"not matroska").is_err());
    assert!(extract_avc_samples(b"not matroska").is_err());
    assert!(extract_hevc_samples(b"not matroska").is_err());
}

// ---- spec-correct whole files: fail until #248 is fixed ----

fn size(n: usize) -> Vec<u8> {
    if n < 0x7F {
        vec![0x80 | n as u8]
    } else if n < 0x3FFF {
        vec![0x40 | (n >> 8) as u8, n as u8]
    } else {
        vec![0x20 | (n >> 16) as u8, (n >> 8) as u8, n as u8]
    }
}

fn el(id: &[u8], payload: &[u8]) -> Vec<u8> {
    let mut v = id.to_vec();
    v.extend(size(payload.len()));
    v.extend_from_slice(payload);
    v
}

fn uint_el(id: &[u8], v: u8) -> Vec<u8> {
    el(id, &[v])
}

fn track(number: u8, kind: u8, codec: &str) -> Vec<u8> {
    let mut e = uint_el(&[0xD7], number);
    e.extend(uint_el(&[0x83], kind));
    e.extend(el(&[0x86], codec.as_bytes()));
    el(&[0xAE], &e)
}

fn mkv_file(codec: &str, clusters: &[Vec<u8>]) -> Vec<u8> {
    let mut f = el(&[0x1A, 0x45, 0xDF, 0xA3], &el(&[0x42, 0x82], b"matroska"));
    let mut seg = el(&[0xEC], &[0; 3]); // Void
    let mut tracks = track(2, 2, "A_OPUS");
    tracks.extend(track(1, 1, codec));
    seg.extend(el(&[0x16, 0x54, 0xAE, 0x6B], &tracks));
    for c in clusters {
        seg.extend(c);
    }
    f.extend(el(&[0x18, 0x53, 0x80, 0x67], &seg));
    f
}

fn cluster(timecode: u8, blocks: &[Vec<u8>]) -> Vec<u8> {
    let mut c = uint_el(&[0xE7], timecode);
    for b in blocks {
        c.extend(b);
    }
    el(&[0x1F, 0x43, 0xB6, 0x75], &c)
}

fn simple(track: u8, rel: i16, flags: u8, frame: &[u8]) -> Vec<u8> {
    el(&[0xA3], &block(track, rel, flags, frame))
}

fn group(track: u8, rel: i16, frame: &[u8]) -> Vec<u8> {
    let mut g = el(&[0xA1], &block(track, rel, 0x00, frame));
    g.extend(uint_el(&[0x9B], 1)); // BlockDuration, skipped
    el(&[0xA0], &g)
}

/// #248: ffmpeg/libwebm write the Segment size as an 8-byte VINT (`01 00 00 00 ..`), which the
/// parser used to refuse; a muxer-style file must parse the same as the small-size form.
#[test]
fn segment_size_written_as_an_eight_byte_vint_parses() {
    let small = mkv_file("V_AV1", &[cluster(0, &[simple(1, 0, 0x80, &[7, 7])])]);
    // Re-encode the Segment size field (id at `pos`, 1-byte size) as 8 bytes.
    let pos = small
        .windows(4)
        .position(|w| w == [0x18, 0x53, 0x80, 0x67])
        .unwrap();
    assert!(small[pos + 4] & 0x80 != 0, "fixture uses a 1-byte size");
    let len = (small[pos + 4] & 0x7F) as u64;
    let mut wide = small[..pos + 4].to_vec();
    wide.push(0x01);
    wide.extend_from_slice(&len.to_be_bytes()[1..]);
    wide.extend_from_slice(&small[pos + 5..]);

    let info = parse_mkv(&wide).unwrap();
    assert_eq!(info.samples, vec![vec![7, 7]]);
    assert_eq!(info.codec_id.as_deref(), Some("V_AV1"));
}

/// A Cluster written with the reserved "unknown size" (live muxers): `1F43B675 FF <children>`.
fn unknown_size_cluster(timecode: u8, blocks: &[Vec<u8>]) -> Vec<u8> {
    let mut c = vec![0x1F, 0x43, 0xB6, 0x75, 0xFF];
    c.extend(uint_el(&[0xE7], timecode));
    for b in blocks {
        c.extend(b);
    }
    c
}

/// #352: an unknown-size Cluster ends at the next Segment child; before, it swallowed the rest
/// of the file and every following Cluster's blocks were silently dropped.
#[test]
fn unknown_size_clusters_end_at_the_next_segment_child() {
    let f = mkv_file(
        "V_AV1",
        &[
            unknown_size_cluster(10, &[simple(1, 0, 0x80, &[1]), simple(1, 1, 0x00, &[2])]),
            unknown_size_cluster(20, &[simple(1, 0, 0x00, &[3])]),
            // known-size cluster after them, then a Cues element
            cluster(30, &[simple(1, 0, 0x00, &[4])]),
            el(&[0x1C, 0x53, 0xBB, 0x6B], &[0xEC, 0x80]),
        ],
    );
    let i = parse_mkv(&f).unwrap();
    assert_eq!(i.samples, vec![vec![1], vec![2], vec![3], vec![4]]);
    assert_eq!(i.timestamps, vec![Some(10), Some(11), Some(20), Some(30)]);
    assert_eq!(i.key_frames, vec![1]); // 1-based, like the other tests
}

#[test]
fn unknown_size_cluster_followed_by_cues_stops_at_the_cues() {
    let cues = el(&[0x1C, 0x53, 0xBB, 0x6B], &[0xEC, 0x80]);
    let f = mkv_file(
        "V_AV1",
        &[unknown_size_cluster(5, &[simple(1, 0, 0x80, &[9])]), cues],
    );
    assert_eq!(parse_mkv(&f).unwrap().samples, vec![vec![9]]);
}

#[test]
fn unknown_size_on_any_other_element_is_an_error_not_a_guess() {
    // A Tracks element with an unknown size.
    let mut f = el(&[0x1A, 0x45, 0xDF, 0xA3], &el(&[0x42, 0x82], b"matroska"));
    let mut seg = vec![0x16, 0x54, 0xAE, 0x6B, 0xFF];
    seg.extend(track(1, 1, "V_AV1"));
    f.extend(el(&[0x18, 0x53, 0x80, 0x67], &seg));
    invalid(parse_mkv(&f), "unknown size");
}

#[test]
fn unknown_size_segment_runs_to_the_end_of_the_file() {
    let mut f = mkv_file("V_AV1", &[cluster(0, &[simple(1, 0, 0x80, &[7])])]);
    let pos = f
        .windows(4)
        .position(|w| w == [0x18, 0x53, 0x80, 0x67])
        .unwrap();
    f[pos + 4] = 0xFF; // 1-byte size field -> unknown
    assert_eq!(parse_mkv(&f).unwrap().samples, vec![vec![7]]);
}

#[test]
fn whole_file_tracks_clusters_and_blocks() {
    let f = mkv_file(
        "V_AV1",
        &[
            cluster(
                100,
                &[
                    simple(1, 0, 0x80, &[1, 1]),
                    simple(2, 0, 0x80, &[9]),
                    simple(1, 33, 0x00, &[2]),
                ],
            ),
            cluster(200, &[group(1, 5, &[3, 3, 3]), group(2, 5, &[8])]),
        ],
    );
    let i = parse_mkv(&f).unwrap();
    assert_eq!(i.codec_id.as_deref(), Some("V_AV1"));
    assert_eq!(i.video_track_number, Some(1));
    assert_eq!(i.samples, vec![vec![1, 1], vec![2], vec![3, 3, 3]]);
    assert_eq!(i.timestamps, vec![Some(100), Some(133), Some(205)]);
    // the BlockGroup has no ReferenceBlock: a key frame (it used to be never one)
    assert_eq!(i.key_frames, vec![1, 3]);
    assert_eq!(i.sample_count, 3);
    assert_eq!(extract_av1_samples(&f).unwrap().len(), 3);
    assert!(extract_avc_samples(&f)
        .unwrap_err()
        .to_string()
        .contains("Not an H.264/AVC file"));
    assert!(extract_hevc_samples(&f)
        .unwrap_err()
        .to_string()
        .contains("Not an H.265/HEVC file"));
}

#[test]
fn whole_file_codec_ids_select_the_extractor() {
    let c = cluster(0, &[simple(1, 0, 0x80, &[5])]);
    let avc = mkv_file("V_MPEG4/ISO/AVC", std::slice::from_ref(&c));
    assert_eq!(extract_avc_samples(&avc).unwrap(), vec![vec![5]]);
    assert!(extract_av1_samples(&avc)
        .unwrap_err()
        .to_string()
        .contains("V_MPEG4/ISO/AVC"));
    let hevc = mkv_file("V_MPEGH/ISO/HEVC", std::slice::from_ref(&c));
    assert_eq!(extract_hevc_samples(&hevc).unwrap(), vec![vec![5]]);
}

#[test]
fn whole_file_without_a_video_track_has_no_codec() {
    let mut f = el(&[0x1A, 0x45, 0xDF, 0xA3], &[]);
    let tracks = el(&[0x16, 0x54, 0xAE, 0x6B], &track(1, 2, "A_OPUS"));
    f.extend(el(&[0x18, 0x53, 0x80, 0x67], &tracks));
    assert!(parse_mkv(&f).unwrap().codec_id.is_none());
    assert!(extract_av1_samples(&f)
        .unwrap_err()
        .to_string()
        .contains("No codec information"));
}

fn file_with(segment_children: &[u8]) -> Vec<u8> {
    let mut f = el(&[0x1A, 0x45, 0xDF, 0xA3], &[]);
    f.extend(el(&[0x18, 0x53, 0x80, 0x67], segment_children));
    f
}

#[test]
fn whole_file_bytes_after_the_segment_are_not_parsed() {
    let mut f = mkv_file("V_AV1", &[cluster(0, &[simple(1, 0, 0x80, &[1])])]);
    let ok = parse_mkv(&f).unwrap();
    f.extend([0x00, 0x00, 0x00]); // not a valid element: would be an error if read as one
    let with_tail = parse_mkv(&f).unwrap();
    assert_eq!(with_tail.samples, ok.samples);
}

#[test]
fn whole_file_element_count_limit_is_10000_per_level() {
    let voids = |n: usize| [0xECu8, 0x80].repeat(n);
    type Wrap = fn(&[u8]) -> Vec<u8>;
    let levels: [(&str, Wrap); 5] = [
        ("Segment", |v| v.to_vec()),
        ("Tracks", |v| el(&[0x16, 0x54, 0xAE, 0x6B], v)),
        ("TrackEntry", |v| {
            el(&[0x16, 0x54, 0xAE, 0x6B], &el(&[0xAE], v))
        }),
        ("Cluster", |v| el(&[0x1F, 0x43, 0xB6, 0x75], v)),
        ("BlockGroup", |v| {
            el(&[0x1F, 0x43, 0xB6, 0x75], &el(&[0xA0], v))
        }),
    ];
    for (name, wrap) in levels {
        assert!(
            parse_mkv(&file_with(&wrap(&voids(10_000)))).is_ok(),
            "{name}: 10000 elements"
        );
        let e = parse_mkv(&file_with(&wrap(&voids(10_001))))
            .unwrap_err()
            .to_string();
        assert!(
            e.contains(&format!("{name} element count exceeded")),
            "{name}: {e}"
        );
    }
}

#[test]
fn whole_file_wrong_top_level_elements() {
    // EBML header ok, but the next element is not a Segment
    let mut f = el(&[0x1A, 0x45, 0xDF, 0xA3], &[]);
    f.extend(el(&[0xEC], &[0; 4]));
    assert!(parse_mkv(&f)
        .unwrap_err()
        .to_string()
        .contains("Expected Segment"));
    // truncated mid-element
    let ok = mkv_file("V_AV1", &[cluster(0, &[simple(1, 0, 0x80, &[1, 2, 3])])]);
    assert!(parse_mkv(&ok[..ok.len() - 2]).is_err());
}

// ---- lacing, BlockGroup and track selection (#892) ----

/// A block of track 1 (relative timecode 0) whose flags byte carries `lacing` (bits 1-2) and
/// the key bit, then `rest` (lace header and frames).
fn laced_block(flags: u8, rest: &[u8]) -> Vec<u8> {
    block(1, 0, flags, rest)
}

fn parse_laced(flags: u8, rest: &[u8]) -> Result<MkvInfo, BitvueError> {
    let b = laced_block(flags, rest);
    let mut info = video_info();
    parse_simple_block(&mut cur(&b), b.len(), 100, &mut info)?;
    Ok(info)
}

#[test]
fn xiph_lace_sizes_are_255_runs_and_the_last_frame_is_the_rest() {
    // 3 frames: 255 (255, 0), 300 (255, 45), and the rest (2)
    let mut rest = vec![2, 255, 0, 255, 45];
    rest.extend(vec![1u8; 255]);
    rest.extend(vec![2u8; 300]);
    rest.extend([3, 3]);
    let info = parse_laced(0x82, &rest).unwrap();
    let sizes: Vec<usize> = info.samples.iter().map(Vec::len).collect();
    assert_eq!(sizes, [255, 300, 2]);
    assert_eq!(info.samples[2], [3, 3]);
    // every frame of a key SimpleBlock is a key frame (RFC 9559: the Block holds only them)
    assert_eq!(info.key_frames, [1, 2, 3]);
    // no duration: only the first frame has a timestamp
    assert_eq!(info.timestamps, [Some(100), None, None]);
    assert_eq!(info.sample_count, 3);
}

#[test]
fn ebml_lace_sizes_are_a_vint_then_signed_differences() {
    // 4 frames: 5; +130 (2-byte diff: 130 + 8191) -> 135; -3 (1-byte: -3 + 63) -> 132; rest
    let d2 = 130u16 + 8191;
    let mut rest = vec![3, 0x85, 0x40 | (d2 >> 8) as u8, d2 as u8, 0x80 | 60];
    for (n, len) in [(1u8, 5usize), (2, 135), (3, 132), (4, 7)] {
        rest.extend(vec![n; len]);
    }
    let info = parse_laced(0x06, &rest).unwrap();
    let sizes: Vec<usize> = info.samples.iter().map(Vec::len).collect();
    assert_eq!(sizes, [5, 135, 132, 7]);
    assert!(info.key_frames.is_empty());
}

#[test]
fn fixed_size_lace_splits_the_rest_evenly() {
    let info = parse_laced(0x04, &[2, 1, 1, 2, 2, 3, 3]).unwrap();
    assert_eq!(info.samples, [vec![1, 1], vec![2, 2], vec![3, 3]]);
    // 7 bytes for 3 frames does not split
    invalid(
        parse_laced(0x04, &[2, 1, 1, 2, 2, 3, 3, 4]),
        "fixed-size lace",
    );
    // frames of 0 bytes are frames
    let info = parse_laced(0x04, &[1]).unwrap();
    assert_eq!(info.samples, [Vec::<u8>::new(), Vec::new()]);
}

#[test]
fn a_lace_of_one_frame_is_that_frame() {
    assert_eq!(parse_laced(0x02, &[0, 7, 7]).unwrap().samples, [vec![7, 7]]);
    assert_eq!(parse_laced(0x04, &[0, 7, 7]).unwrap().samples, [vec![7, 7]]);
    // EBML: the first size is still written; the one frame is what is left
    let info = parse_laced(0x06, &[0, 0x81, 7, 7]).unwrap();
    assert_eq!(info.samples, [vec![7, 7]]);
}

#[test]
fn lace_sizes_that_do_not_fit_the_block_are_errors() {
    // Xiph sizes past the block
    invalid(parse_laced(0x02, &[1, 9, 1, 2]), "run past the block");
    // EBML first size past the block
    invalid(parse_laced(0x06, &[1, 0x89, 1, 2]), "run past the block");
    // EBML difference below zero
    invalid(
        parse_laced(0x06, &[2, 0x82, 0x80 | 50, 1, 2]),
        "EBML lace frame size -",
    );
    // the listed sizes exactly fill the block: the last frame is empty, not an error
    let info = parse_laced(0x02, &[1, 2, 5, 5]).unwrap();
    assert_eq!(info.samples, [vec![5, 5], vec![]]);
    // lace header cut short: no count byte, a Xiph run without its end, no EBML size
    for (flags, rest) in [
        (0x02, &[][..]),
        (0x04, &[]),
        (0x06, &[]),
        (0x02, &[1, 255]),
        (0x06, &[1]),
    ] {
        assert!(parse_laced(flags, rest).is_err(), "{flags:#x} {rest:?}");
    }
}

#[test]
fn lace_timestamps_share_the_block_duration() {
    // 3 frames, BlockDuration 10 ticks: 0, 3, 6 after the block (floor(10 * i / 3))
    let b = laced_block(0x04, &[2, 1, 2, 3]);
    let mut info = video_info();
    let kind = BlockKind::Grouped {
        key_frame: false,
        duration: Some(10),
    };
    parse_block(&mut cur(&b), b.len(), 50, kind, &mut info).unwrap();
    assert_eq!(info.timestamps, [Some(50), Some(53), Some(56)]);
    assert!(info.key_frames.is_empty());

    // DefaultDuration 40 ms per frame, 1 ms ticks: 40 ticks apart
    let mut info = MkvInfo {
        default_duration: Some(40_000_000),
        ..video_info()
    };
    parse_simple_block(&mut cur(&b), b.len(), 0, &mut info).unwrap();
    assert_eq!(info.timestamps, [Some(0), Some(40), Some(80)]);
    // the same with 10 ms ticks (TimestampScale 10 000 000): 4 ticks apart
    let mut info = MkvInfo {
        default_duration: Some(40_000_000),
        timestamp_scale: 10_000_000,
        ..video_info()
    };
    parse_simple_block(&mut cur(&b), b.len(), 0, &mut info).unwrap();
    assert_eq!(info.timestamps, [Some(0), Some(4), Some(8)]);
    // BlockDuration 0 is no duration: the DefaultDuration is used
    let mut info = MkvInfo {
        default_duration: Some(40_000_000),
        ..video_info()
    };
    let kind = BlockKind::Grouped {
        key_frame: true,
        duration: Some(0),
    };
    parse_block(&mut cur(&b), b.len(), 0, kind, &mut info).unwrap();
    assert_eq!(info.timestamps, [Some(0), Some(40), Some(80)]);
    assert_eq!(info.key_frames, [1, 2, 3]);
    // a duration past u64 after scaling saturates instead of wrapping
    let mut info = MkvInfo {
        default_duration: Some(u64::MAX),
        timestamp_scale: 1,
        ..video_info()
    };
    parse_simple_block(&mut cur(&b), b.len(), u64::MAX - 1, &mut info).unwrap();
    assert_eq!(
        info.timestamps,
        [Some(u64::MAX - 1), Some(u64::MAX), Some(u64::MAX)]
    );
}

fn group_of(children: &[Vec<u8>]) -> Vec<u8> {
    el(&[0xA0], &children.concat())
}

fn group_block(frame: &[u8]) -> Vec<u8> {
    el(&[0xA1], &block(1, 0, 0x00, frame))
}

#[test]
fn block_group_key_frame_is_the_absence_of_a_reference_block() {
    let reference = el(&[0xFB], &[0xFF]); // ReferenceBlock -1
    let f = mkv_file(
        "V_AV1",
        &[cluster(
            0,
            &[
                group_of(&[group_block(&[1])]),
                group_of(&[group_block(&[2]), reference.clone()]),
                // children in any order: ReferenceBlock and BlockDuration before the Block
                group_of(&[reference, el(&[0x9B], &[30]), group_block(&[3])]),
                // a BlockGroup without a Block gives nothing
                group_of(&[el(&[0x9B], &[5])]),
                group_of(&[group_block(&[4])]),
            ],
        )],
    );
    let i = parse_mkv(&f).unwrap();
    assert_eq!(i.samples, [vec![1], vec![2], vec![3], vec![4]]);
    assert_eq!(i.key_frames, [1, 4]);
}

#[test]
fn block_group_reads_its_first_block_and_skips_the_rest() {
    let f = mkv_file(
        "V_AV1",
        &[cluster(
            0,
            &[
                group_of(&[group_block(&[1]), group_block(&[9])]),
                simple(1, 1, 0x80, &[2]),
            ],
        )],
    );
    assert_eq!(parse_mkv(&f).unwrap().samples, [vec![1], vec![2]]);
}

/// A Segment with `tracks_elements` (each a Tracks payload) before one Cluster holding a
/// block of tracks 1, 2 and 3 (frames [1], [2], [3]).
fn file_with_tracks(tracks_elements: &[Vec<u8>]) -> Vec<u8> {
    let mut f = el(&[0x1A, 0x45, 0xDF, 0xA3], &el(&[0x42, 0x82], b"matroska"));
    let mut seg = Vec::new();
    for t in tracks_elements {
        seg.extend(el(&[0x16, 0x54, 0xAE, 0x6B], t));
    }
    seg.extend(cluster(
        0,
        &[
            simple(1, 0, 0x80, &[1]),
            simple(2, 0, 0x80, &[2]),
            simple(3, 0, 0x80, &[3]),
        ],
    ));
    f.extend(el(&[0x18, 0x53, 0x80, 0x67], &seg));
    f
}

/// The crate's track rule: the first video TrackEntry with a number, in file order.
#[test]
fn the_first_video_track_is_the_video_track() {
    let two_video = [track(2, 1, "V_MPEG4/ISO/AVC"), track(3, 1, "V_AV1")].concat();
    let i = parse_mkv(&file_with_tracks(&[two_video])).unwrap();
    assert_eq!(
        (i.video_track_number, i.codec_id.as_deref()),
        (Some(2), Some("V_MPEG4/ISO/AVC"))
    );
    assert_eq!(i.samples, [vec![2]]);

    // audio first, then a video entry without a TrackNumber (skipped), then video 3
    let mut no_number = uint_el(&[0x83], 1);
    no_number.extend(el(&[0x86], b"V_VP9"));
    let tracks = [
        track(1, 2, "A_OPUS"),
        el(&[0xAE], &no_number),
        track(3, 1, "V_AV1"),
    ]
    .concat();
    let i = parse_mkv(&file_with_tracks(&[tracks])).unwrap();
    assert_eq!(
        (i.video_track_number, i.codec_id.as_deref()),
        (Some(3), Some("V_AV1"))
    );

    // a second Tracks element does not replace the video track found in the first
    let i = parse_mkv(&file_with_tracks(&[
        track(1, 1, "V_AV1"),
        track(2, 1, "V_VP9"),
    ]))
    .unwrap();
    assert_eq!(
        (i.video_track_number, i.codec_id.as_deref()),
        (Some(1), Some("V_AV1"))
    );
    assert_eq!(i.samples, [vec![1]]);
}

#[test]
fn track_default_duration_and_segment_timestamp_scale_are_read() {
    let mut entry = uint_el(&[0xD7], 1);
    entry.extend(uint_el(&[0x83], 1));
    entry.extend(el(&[0x86], b"V_AV1"));
    entry.extend(el(&[0x23, 0xE3, 0x83], &40_000_000u32.to_be_bytes()));
    let tracks = el(&[0xAE], &entry);
    let mut f = el(&[0x1A, 0x45, 0xDF, 0xA3], &el(&[0x42, 0x82], b"matroska"));
    let info = el(
        &[0x15, 0x49, 0xA9, 0x66],
        &[
            el(&[0x2A, 0xD7, 0xB1], &[0x98, 0x96, 0x80]),
            el(&[0x44, 0x89], &[0; 4]),
        ]
        .concat(),
    );
    let laced = el(&[0xA3], &laced_block(0x84, &[1, 5, 6]));
    let seg = [
        info,
        el(&[0x16, 0x54, 0xAE, 0x6B], &tracks),
        cluster(3, &[laced]),
    ]
    .concat();
    f.extend(el(&[0x18, 0x53, 0x80, 0x67], &seg));
    let i = parse_mkv(&f).unwrap();
    assert_eq!(
        (i.default_duration, i.timestamp_scale),
        (Some(40_000_000), 10_000_000)
    );
    assert_eq!(i.timestamps, [Some(3), Some(7)]);

    // TimestampScale 0 is invalid: the default (1 ms) stays; DefaultDuration 0 is none
    let g = f.clone();
    let at = g.windows(3).position(|w| w == [0x2A, 0xD7, 0xB1]).unwrap() + 4;
    let at_dd = g.windows(3).position(|w| w == [0x23, 0xE3, 0x83]).unwrap() + 4;
    let mut g = g;
    g[at..at + 3].fill(0);
    g[at_dd..at_dd + 4].fill(0);
    let i = parse_mkv(&g).unwrap();
    assert_eq!((i.default_duration, i.timestamp_scale), (None, 1_000_000));
    assert_eq!(i.timestamps, [Some(3), None]);
}
