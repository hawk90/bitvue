use super::*;

fn bx(t: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let mut v = ((payload.len() + 8) as u32).to_be_bytes().to_vec();
    v.extend_from_slice(t);
    v.extend_from_slice(payload);
    v
}

fn full(t: &[u8; 4], version: u8, payload: &[u8]) -> Vec<u8> {
    let mut p = vec![version, 0, 0, 0];
    p.extend_from_slice(payload);
    bx(t, &p)
}

fn be(vals: &[u32]) -> Vec<u8> {
    vals.iter().flat_map(|v| v.to_be_bytes()).collect()
}

fn be64(vals: &[u64]) -> Vec<u8> {
    vals.iter().flat_map(|v| v.to_be_bytes()).collect()
}

fn stsd(codec: &[u8; 4]) -> Vec<u8> {
    let mut p = be(&[1]);
    p.extend(bx(codec, &[0u8; 78]));
    full(b"stsd", 0, &p)
}

fn stts(entries: &[(u32, u32)]) -> Vec<u8> {
    let mut p = be(&[entries.len() as u32]);
    for &(c, d) in entries {
        p.extend(be(&[c, d]));
    }
    full(b"stts", 0, &p)
}

fn stsz(sizes: &[u32]) -> Vec<u8> {
    let mut p = be(&[0, sizes.len() as u32]);
    p.extend(be(sizes));
    full(b"stsz", 0, &p)
}

fn stco(offsets: &[u32]) -> Vec<u8> {
    let mut p = be(&[offsets.len() as u32]);
    p.extend(be(offsets));
    full(b"stco", 0, &p)
}

fn mdhd_v0(timescale: u32) -> Vec<u8> {
    let mut p = be(&[0, 0, timescale, 0]);
    p.extend_from_slice(&[0x55, 0xC4, 0, 0]);
    full(b"mdhd", 0, &p)
}

fn ftyp() -> Vec<u8> {
    let mut p = b"isom".to_vec();
    p.extend(be(&[512]));
    p.extend_from_slice(b"isomav01");
    bx(b"ftyp", &p)
}

/// A one-track file. `per_chunk_one` puts every sample in its own chunk, otherwise all in one chunk.
fn file(
    codec: &[u8; 4],
    samples: &[&[u8]],
    per_chunk_one: bool,
    extra_stbl: &[Vec<u8>],
) -> Vec<u8> {
    let sizes: Vec<u32> = samples.iter().map(|s| s.len() as u32).collect();
    let moov_with = |offsets: &[u32]| {
        let mut stbl = stsd(codec);
        stbl.extend(stts(&[(samples.len() as u32, 1000)]));
        stbl.extend(stsz(&sizes));
        stbl.extend(stco(offsets));
        for e in extra_stbl {
            stbl.extend(e);
        }
        let mut minf = bx(b"stbl", &stbl);
        minf = bx(b"minf", &minf);
        let mut mdia = mdhd_v0(90000);
        mdia.extend(minf);
        bx(b"moov", &bx(b"trak", &bx(b"mdia", &mdia)))
    };
    let n = if per_chunk_one { samples.len() } else { 1 };
    let moov_len = moov_with(&vec![0; n]).len();
    let mdat_start = (ftyp().len() + moov_len + 8) as u32;
    let offsets: Vec<u32> = if per_chunk_one {
        let mut acc = mdat_start;
        sizes
            .iter()
            .map(|s| {
                let o = acc;
                acc += s;
                o
            })
            .collect()
    } else {
        vec![mdat_start]
    };
    let mut f = ftyp();
    f.extend(moov_with(&offsets));
    f.extend(bx(b"mdat", &samples.concat()));
    f
}

/// Run a leaf parser on a box and return its result and the filled-in info.
fn run<F>(boxed: &[u8], f: F) -> (Result<(), BitvueError>, Mp4Info)
where
    F: FnOnce(&mut Cursor<&[u8]>, &BoxHeader, &mut Mp4Info) -> Result<(), BitvueError>,
{
    let mut c = Cursor::new(boxed);
    let h = BoxHeader::parse(&mut c).unwrap();
    let mut info = Mp4Info::default();
    let r = f(&mut c, &h, &mut info);
    (r, info)
}

fn invalid(r: Result<(), BitvueError>, needle: &str) {
    let e = r.unwrap_err().to_string();
    assert!(e.contains(needle), "{e}");
}

// ---- BoxHeader ----

#[test]
fn box_header_forms() {
    let b = bx(b"free", &[1, 2, 3]);
    let h = BoxHeader::parse(&mut Cursor::new(&b[..])).unwrap();
    assert_eq!((h.size, h.data_offset, h.data_size()), (11, 8, 3));
    assert_eq!(h.box_type_str(), "free");

    // 64-bit size: header is 16 bytes
    let mut big = vec![0, 0, 0, 1];
    big.extend_from_slice(b"mdat");
    big.extend(be64(&[(u32::MAX as u64) + 100]));
    let h = BoxHeader::parse(&mut Cursor::new(&big[..])).unwrap();
    assert_eq!((h.size, h.data_offset), ((u32::MAX as u64) + 100, 16));
    assert_eq!(h.data_size(), (u32::MAX as u64) + 100 - 16);

    // size 0: extends to the end of the data, counted from the box start
    let mut z = vec![9u8; 5];
    z.extend(be(&[0]));
    z.extend_from_slice(b"mdat");
    z.extend_from_slice(&[7; 10]);
    let mut c = Cursor::new(&z[..]);
    c.set_position(5);
    let h = BoxHeader::parse(&mut c).unwrap();
    assert_eq!((h.size, h.data_offset, h.data_size()), (18, 13, 10));
}

#[test]
fn box_header_rejects_bad_sizes_and_truncation() {
    let mut small = be(&[7]);
    small.extend_from_slice(b"free");
    let e = BoxHeader::parse(&mut Cursor::new(&small[..])).unwrap_err();
    assert!(matches!(e, BitvueError::Parse { offset: 0, .. }), "{e}");
    // 64-bit form announced, size field cut off
    let mut cut = be(&[1]);
    cut.extend_from_slice(b"free");
    cut.extend_from_slice(&[0, 0, 0]);
    assert!(matches!(
        BoxHeader::parse(&mut Cursor::new(&cut[..])),
        Err(BitvueError::UnexpectedEof(_))
    ));
    assert!(BoxHeader::parse(&mut Cursor::new(&[0u8, 0, 0][..])).is_err());
    assert!(BoxHeader::parse(&mut Cursor::new(&[0u8, 0, 0, 8, b'a', b'b'][..])).is_err());
    // 64-bit size smaller than its own header
    let mut tiny = be(&[1]);
    tiny.extend_from_slice(b"free");
    tiny.extend(be64(&[12]));
    assert!(BoxHeader::parse(&mut Cursor::new(&tiny[..])).is_err());
}

#[test]
fn box_type_str_handles_non_ascii() {
    let h = BoxHeader {
        box_type: [b'a', 0xA9, b'c', b'd'],
        size: 8,
        data_offset: 8,
        header_size: 8,
    };
    assert_eq!(h.box_type_str(), "a\u{FFFD}cd");
    let h = BoxHeader {
        box_type: *b"moov",
        size: 8,
        data_offset: 8,
        header_size: 8,
    };
    assert_eq!(h.box_type_str(), "moov");
}

#[test]
fn primitive_readers_fail_with_unexpected_eof() {
    let d = [1u8, 2, 3];
    let mut c = Cursor::new(&d[..]);
    assert_eq!(read_u8(&mut c).unwrap(), 1);
    assert!(matches!(
        read_u32(&mut c),
        Err(BitvueError::UnexpectedEof(_))
    ));
    let mut c = Cursor::new(&d[..]);
    assert!(matches!(
        read_u64(&mut c),
        Err(BitvueError::UnexpectedEof(_))
    ));
    assert!(matches!(
        read_box_type(&mut c),
        Err(BitvueError::UnexpectedEof(_))
    ));
    let mut c = Cursor::new(&[][..]);
    assert!(matches!(
        read_u8(&mut c),
        Err(BitvueError::UnexpectedEof(_))
    ));
    let mut c = Cursor::new(&[0u8, 0, 1, 2, 3, 4, 5, 6][..]);
    assert_eq!(read_u64(&mut c).unwrap(), 0x0000_0102_0304_0506);
}

// ---- parse_mp4 on a whole file ----

#[test]
fn parse_mp4_reads_the_whole_sample_table() {
    let s: [&[u8]; 3] = [&[1, 2, 3], &[4, 5], &[6]];
    let ctts = full(
        b"ctts",
        0,
        &[be(&[2]), be(&[2, 2000]), be(&[1, 0])].concat(),
    );
    let stss = full(b"stss", 0, &[be(&[2]), be(&[1, 3])].concat());
    let f = file(b"avc1", &s, true, &[ctts, stss]);
    let i = parse_mp4(&f).unwrap();
    assert_eq!(i.brand.as_deref(), Some("isom"));
    assert_eq!(i.compatible_brands, vec!["isom", "av01"]);
    assert_eq!(i.codec.as_deref(), Some("avc1"));
    assert_eq!(i.timescale, 90000);
    assert_eq!(i.sample_count, 3);
    assert_eq!(i.sample_sizes, vec![3, 2, 1]);
    assert_eq!(i.sample_durations, vec![1000, 1000, 1000]);
    assert_eq!(i.timestamps, vec![0, 1000, 2000]);
    assert_eq!(i.composition_offsets, vec![2000, 2000, 0]);
    assert_eq!(i.presentation_timestamps, vec![2000, 3000, 2000]);
    assert_eq!(i.key_frames, vec![1, 3]);
    assert_eq!(i.sample_offsets.len(), 3);
    assert_eq!(i.sample_offsets[1] - i.sample_offsets[0], 3);
    assert_eq!(&f[i.sample_offsets[0] as usize..][..3], &[1, 2, 3]);
}

#[test]
fn parse_mp4_skips_unknown_boxes_and_stops_at_a_size_zero_box() {
    let mut f = bx(b"free", &[0; 5]);
    f.extend(ftyp());
    f.extend(bx(b"skip", &[]));
    // size 0 box: runs to the end of the data
    f.extend(be(&[0]));
    f.extend_from_slice(b"mdat");
    f.extend_from_slice(&[1, 2, 3]);
    let i = parse_mp4(&f).unwrap();
    assert_eq!(i.brand.as_deref(), Some("isom"));
    assert!(i.codec.is_none());
}

#[test]
fn parse_mp4_rejects_boxes_that_run_past_the_file() {
    let mut f = ftyp();
    let mut tail = bx(b"free", &[0; 8]);
    tail.truncate(tail.len() - 4);
    f.extend(tail);
    let e = parse_mp4(&f).unwrap_err().to_string();
    assert!(e.contains("extends beyond file"), "{e}");
    assert!(parse_mp4(&[]).is_err());
    assert!(parse_mp4(&[0, 0]).is_err());
}

#[test]
fn truncated_tables_are_errors() {
    let f = file(b"avc1", &[&[1u8, 2][..]], true, &[]);
    // chop the file inside moov: the declared box no longer fits
    assert!(parse_mp4(&f[..ftyp().len() + 20]).is_err());
}

#[test]
fn child_box_end_beyond_data_is_an_error_not_a_panic() {
    // a trak whose child declares more bytes than exist: seek/parse fails cleanly
    let inner = {
        let mut v = be(&[1000]);
        v.extend_from_slice(b"mdia");
        v
    };
    let moov = bx(b"moov", &bx(b"trak", &inner));
    assert!(parse_mp4(&moov).is_err());
}

// ---- sample extraction ----

#[test]
fn extractors_return_borrowed_slices_for_chunk_per_sample_layout() {
    let s: [&[u8]; 3] = [&[1, 2, 3], &[4, 5], &[6]];
    let f = file(b"av01", &s, true, &[]);
    let got = extract_av1_samples(&f).unwrap();
    assert_eq!(got.len(), 3);
    for (g, e) in got.iter().zip(s) {
        assert_eq!(&g[..], e);
        assert!(matches!(g, Cow::Borrowed(_)));
    }
    assert!(extract_avc_samples(&f).is_err());
    assert!(extract_hevc_samples(&f).is_err());
}

#[test]
fn extractors_derive_offsets_when_samples_share_one_chunk() {
    let s: [&[u8]; 3] = [&[1, 2, 3], &[4, 5], &[6]];
    for (codec, which) in [(b"avc1", 0), (b"avc3", 0), (b"hev1", 1), (b"hvc1", 1)] {
        let f = file(codec, &s, false, &[]);
        let got = if which == 0 {
            extract_avc_samples(&f)
        } else {
            extract_hevc_samples(&f)
        }
        .unwrap();
        let bytes: Vec<&[u8]> = got.iter().map(|c| &c[..]).collect();
        assert_eq!(bytes, s.to_vec(), "{}", String::from_utf8_lossy(codec));
    }
}

#[test]
fn extractor_error_messages_name_the_codec() {
    let f = file(b"vp09", &[&[1u8][..]], true, &[]);
    let e = extract_av1_samples(&f).unwrap_err().to_string();
    assert!(e.contains("Not an AV1 file") && e.contains("vp09"), "{e}");
    let e = extract_avc_samples(&f).unwrap_err().to_string();
    assert!(e.contains("H.264/AVC"), "{e}");
    let e = extract_hevc_samples(&f).unwrap_err().to_string();
    assert!(e.contains("H.265/HEVC"), "{e}");
    // no stsd at all
    let e = extract_av1_samples(&ftyp()).unwrap_err().to_string();
    assert!(e.contains("No codec information"), "{e}");
}

#[test]
fn extraction_validates_offsets_sizes_and_overlap() {
    let sample_file = |sizes: &[u32], offsets: &[u32], mdat_len: usize| {
        let mut stbl = stsd(b"av01");
        stbl.extend(stts(&[(sizes.len() as u32, 1)]));
        stbl.extend(stsz(sizes));
        stbl.extend(stco(offsets));
        let moov = bx(
            b"moov",
            &bx(b"trak", &bx(b"mdia", &bx(b"minf", &bx(b"stbl", &stbl)))),
        );
        let mut f = moov;
        f.extend(vec![0u8; mdat_len]);
        f
    };
    // sample runs past the end of the file
    let f = sample_file(&[100_000], &[0], 10);
    let e = extract_av1_samples(&f).unwrap_err().to_string();
    assert!(e.contains("exceeds file size"), "{e}");
    // overlapping samples (one sample per chunk, sorted by offset)
    let f = sample_file(&[10, 10], &[0, 5], 40);
    let e = extract_av1_samples(&f).unwrap_err().to_string();
    assert!(e.contains("overlap"), "{e}");
    // adjacent (touching) samples are fine
    let f = sample_file(&[10, 10], &[0, 10], 40);
    assert_eq!(extract_av1_samples(&f).unwrap().len(), 2);
    // no chunk offsets at all
    let mut stbl = stsd(b"av01");
    stbl.extend(stsz(&[4]));
    let f = bx(
        b"moov",
        &bx(b"trak", &bx(b"mdia", &bx(b"minf", &bx(b"stbl", &stbl)))),
    );
    let e = extract_av1_samples(&f).unwrap_err().to_string();
    assert!(e.contains("No chunk offsets"), "{e}");
}

#[test]
fn extraction_rejects_huge_samples_and_sample_counts() {
    let mut stbl = stsd(b"av01");
    stbl.extend(stsz(&[(MAX_SAMPLE_SIZE as u32) + 1]));
    stbl.extend(stco(&[0]));
    let f = bx(
        b"moov",
        &bx(b"trak", &bx(b"mdia", &bx(b"minf", &bx(b"stbl", &stbl)))),
    );
    let e = extract_av1_samples(&f).unwrap_err().to_string();
    assert!(e.contains("exceeds maximum allowed"), "{e}");

    let mut stbl = stsd(b"av01");
    let mut p = be(&[1, (MAX_TOTAL_SAMPLES as u32) + 1]); // fixed size 1, too many samples
    p.truncate(8);
    stbl.extend(full(b"stsz", 0, &p));
    stbl.extend(stco(&[0]));
    let f = bx(
        b"moov",
        &bx(b"trak", &bx(b"mdia", &bx(b"minf", &bx(b"stbl", &stbl)))),
    );
    let e = extract_av1_samples(&f).unwrap_err().to_string();
    assert!(e.contains("Sample count"), "{e}");
}

// ---- leaf parsers ----

#[test]
fn stsd_reads_the_first_codec_and_limits_entries() {
    let (r, i) = run(&stsd(b"hev1"), |c, h, i| parse_stsd(c, h, i, 0));
    r.unwrap();
    assert_eq!(i.codec.as_deref(), Some("hev1"));
    let (r, i) = run(&full(b"stsd", 0, &be(&[0])), |c, h, i| {
        parse_stsd(c, h, i, 0)
    });
    r.unwrap();
    assert!(i.codec.is_none());
    let (r, _) = run(&full(b"stsd", 0, &be(&[MAX_ENTRY_COUNT + 1])), |c, h, i| {
        parse_stsd(c, h, i, 0)
    });
    invalid(r, "Entry count");
    let (r, _) = run(&full(b"stsd", 0, &be(&[MAX_ENTRY_COUNT])), |c, h, i| {
        parse_stsd(c, h, i, 0)
    });
    assert!(r.is_err()); // exactly at the limit is accepted by the check; the entry itself is missing
    let (r, _) = run(&full(b"stsd", 0, &be(&[1, 20])), |c, h, i| {
        parse_stsd(c, h, i, 0)
    });
    assert!(r.is_err());
}

#[test]
fn stco_and_co64_read_offsets() {
    let (r, i) = run(&stco(&[10, 0xFFFF_FFFF]), parse_stco);
    r.unwrap();
    assert_eq!(i.chunk_offsets, vec![10, 0xFFFF_FFFF]);
    let mut p = be(&[2]);
    p.extend(be64(&[5, 1 << 40]));
    let (r, i) = run(&full(b"co64", 0, &p), parse_co64);
    r.unwrap();
    assert_eq!(i.chunk_offsets, vec![5, 1 << 40]);
    for (name, parse) in [
        (
            "stco",
            parse_stco
                as fn(&mut Cursor<&[u8]>, &BoxHeader, &mut Mp4Info) -> Result<(), BitvueError>,
        ),
        ("co64", parse_co64),
    ] {
        let (r, _) = run(
            &full(
                name.as_bytes().try_into().unwrap(),
                0,
                &be(&[MAX_ENTRY_COUNT + 1]),
            ),
            parse,
        );
        invalid(r, "Entry count");
        let (r, _) = run(
            &full(name.as_bytes().try_into().unwrap(), 0, &be(&[2, 1])),
            parse,
        );
        assert!(r.is_err(), "{name} truncated");
    }
}

#[test]
fn stsz_fixed_and_variable_sizes() {
    let (r, i) = run(&stsz(&[5, 6, 7]), parse_stsz);
    r.unwrap();
    assert_eq!((i.sample_count, i.sample_sizes.clone()), (3, vec![5, 6, 7]));
    let (r, i) = run(&full(b"stsz", 0, &be(&[9, 4])), parse_stsz);
    r.unwrap();
    assert_eq!((i.sample_count, i.sample_sizes), (4, vec![9, 9, 9, 9]));
    let (r, _) = run(
        &full(b"stsz", 0, &be(&[0, MAX_ENTRY_COUNT + 1])),
        parse_stsz,
    );
    invalid(r, "Sample count");
    let (r, _) = run(&full(b"stsz", 0, &be(&[0, 3, 1])), parse_stsz);
    assert!(r.is_err());
}

#[test]
fn mdhd_reads_the_timescale_for_both_versions() {
    let (r, i) = run(&mdhd_v0(24000), parse_mdhd);
    r.unwrap();
    assert_eq!(i.timescale, 24000);
    let mut p = be64(&[0, 0]);
    p.extend(be(&[48000]));
    p.extend(be64(&[0]));
    let (r, i) = run(&full(b"mdhd", 1, &p), parse_mdhd);
    r.unwrap();
    assert_eq!(i.timescale, 48000);
    let (r, _) = run(&full(b"mdhd", 0, &be(&[0, 0])), parse_mdhd);
    assert!(r.is_err());
}

#[test]
fn the_sample_limit_is_the_crate_wide_one_million() {
    assert_eq!(MAX_TOTAL_SAMPLES, 1_000_000);
    assert_eq!(MAX_TOTAL_SAMPLES, crate::MAX_SAMPLES_PER_TRACK);
}

#[test]
fn stts_expands_durations_and_enforces_limits() {
    let (r, i) = run(&stts(&[(2, 100), (3, 50)]), parse_stts);
    r.unwrap();
    assert_eq!(i.sample_durations, vec![100, 100, 50, 50, 50]);
    // one entry may cover the whole track (#888): no cap per entry, only on the total
    let (r, i) = run(&stts(&[(MAX_TOTAL_SAMPLES as u32, 1)]), parse_stts);
    r.unwrap();
    assert_eq!(i.sample_durations.len(), MAX_TOTAL_SAMPLES);
    let (r, _) = run(&stts(&[(MAX_TOTAL_SAMPLES as u32 + 1, 1)]), parse_stts);
    invalid(r, "Total sample count");
    // entries add up to the limit: one tenth of it per entry
    let tenth = (MAX_TOTAL_SAMPLES / 10) as u32;
    let (r, _) = run(&stts(&[(tenth, 1); 11]), parse_stts);
    invalid(r, "Total sample count");
    let (r, _) = run(&stts(&[(tenth, 1); 10]), parse_stts);
    r.unwrap();
    let (r, _) = run(&full(b"stts", 0, &be(&[MAX_ENTRY_COUNT + 1])), parse_stts);
    invalid(r, "Entry count");
    let (r, _) = run(&full(b"stts", 0, &be(&[1, 5])), parse_stts);
    assert!(r.is_err());
}

#[test]
fn ctts_reads_signed_offsets_in_both_versions() {
    let body = [be(&[2]), be(&[1, 7]), be(&[2, 0xFFFF_FFFE])].concat(); // 7, then -2 twice
    for version in [0u8, 1] {
        let (r, i) = run(&full(b"ctts", version, &body), parse_ctts);
        r.unwrap();
        assert_eq!(i.composition_offsets, vec![7, -2, -2], "version {version}");
    }
    let (r, _) = run(&full(b"ctts", 0, &be(&[MAX_ENTRY_COUNT + 1])), parse_ctts);
    invalid(r, "Entry count");
    let (r, _) = run(&full(b"ctts", 0, &be(&[1, 1])), parse_ctts);
    assert!(r.is_err());
}

#[test]
fn ctts_bounds_the_running_total_not_the_single_entry() {
    let max = MAX_TOTAL_SAMPLES as u32;
    // One entry as long as the whole track is legitimate (the samples share one offset).
    let (r, i) = run(
        &full(b"ctts", 0, &[be(&[1]), be(&[max, 5])].concat()),
        parse_ctts,
    );
    r.unwrap();
    assert_eq!(i.composition_offsets.len(), MAX_TOTAL_SAMPLES);
    assert!(i.composition_offsets.iter().all(|&o| o == 5));

    // One sample more, in a single entry or spread over several, is rejected -- and a
    // 4-billion-sample entry is rejected before anything is allocated for it.
    for body in [
        [be(&[1]), be(&[max + 1, 0])].concat(),
        [be(&[2]), be(&[max, 0]), be(&[1, 0])].concat(),
        [be(&[1]), be(&[u32::MAX, 0])].concat(),
    ] {
        let (r, i) = run(&full(b"ctts", 0, &body), parse_ctts);
        invalid(r, "exceeds maximum");
        assert!(i.composition_offsets.len() <= MAX_TOTAL_SAMPLES);
    }
}

#[test]
fn stss_reads_sync_samples() {
    let (r, i) = run(
        &full(b"stss", 0, &[be(&[3]), be(&[1, 30, 60])].concat()),
        parse_stss,
    );
    r.unwrap();
    assert_eq!(i.key_frames, vec![1, 30, 60]);
    let (r, _) = run(&full(b"stss", 0, &be(&[MAX_ENTRY_COUNT + 1])), parse_stss);
    invalid(r, "Entry count");
    let (r, _) = run(&full(b"stss", 0, &be(&[2, 1])), parse_stss);
    assert!(r.is_err());
}

#[test]
fn ftyp_without_compatible_brands() {
    let mut p = b"mp42".to_vec();
    p.extend(be(&[0]));
    let (r, i) = run(&bx(b"ftyp", &p), parse_ftyp);
    r.unwrap();
    assert_eq!(i.brand.as_deref(), Some("mp42"));
    assert!(i.compatible_brands.is_empty());
    // trailing bytes that do not make a whole brand are ignored
    p.extend_from_slice(b"isomXX");
    let (_, i) = run(&bx(b"ftyp", &p), parse_ftyp);
    assert_eq!(i.compatible_brands, vec!["isom"]);
}

// ---- timestamps ----

#[test]
fn presentation_timestamps_follow_composition_offsets() {
    let mut i = Mp4Info {
        sample_durations: vec![10, 10, 10, 10],
        ..Default::default()
    };
    calculate_timestamps(&mut i);
    assert_eq!(i.timestamps, vec![0, 10, 20, 30]);
    calculate_presentation_timestamps(&mut i);
    assert_eq!(i.presentation_timestamps, i.timestamps);

    let mut i = Mp4Info {
        sample_durations: vec![10; 4],
        ..Default::default()
    };
    calculate_timestamps(&mut i);
    // negative offset larger than the DTS saturates at 0; fewer offsets than samples default to 0
    i.composition_offsets = vec![-5, 3, -100];
    calculate_presentation_timestamps(&mut i);
    assert_eq!(i.presentation_timestamps, vec![0, 13, 0, 30]);
}

// ---- nesting limit (the parsers recurse at most 5 deep on real files; the guard is reachable only directly) ----

#[test]
fn nesting_depth_limit_is_enforced_by_every_container_parser() {
    let boxed = bx(b"moov", &[]);
    let mut c = Cursor::new(&boxed[..]);
    let h = BoxHeader::parse(&mut c).unwrap();
    let mut info = Mp4Info::default();
    let data = &boxed[..];
    for depth in [MAX_BOX_DEPTH, MAX_BOX_DEPTH + 1] {
        invalid(
            parse_moov(&mut c, &h, &mut info, &mut Vec::new(), data, depth),
            "depth",
        );
        invalid(parse_trak(&mut c, &h, &mut info, data, depth), "depth");
        invalid(parse_mdia(&mut c, &h, &mut info, data, depth), "depth");
        invalid(parse_minf(&mut c, &h, &mut info, data, depth), "depth");
        invalid(parse_stbl(&mut c, &h, &mut info, depth), "depth");
    }
    // one below the limit is fine for an empty box
    parse_moov(
        &mut c,
        &h,
        &mut info,
        &mut Vec::new(),
        data,
        MAX_BOX_DEPTH - 1,
    )
    .unwrap();
    parse_trak(&mut c, &h, &mut info, data, MAX_BOX_DEPTH - 1).unwrap();
    parse_mdia(&mut c, &h, &mut info, data, MAX_BOX_DEPTH - 1).unwrap();
    parse_minf(&mut c, &h, &mut info, data, MAX_BOX_DEPTH - 1).unwrap();
    parse_stbl(&mut c, &h, &mut info, MAX_BOX_DEPTH - 1).unwrap();
}

#[test]
fn limits_are_inclusive() {
    // exactly at the limit passes the limit check: the error (if any) is the missing data, not the limit
    let at = be(&[MAX_ENTRY_COUNT]);
    type Leaf = fn(&mut Cursor<&[u8]>, &BoxHeader, &mut Mp4Info) -> Result<(), BitvueError>;
    let leaves: [(&[u8; 4], Leaf); 6] = [
        (b"stco", parse_stco),
        (b"co64", parse_co64),
        (b"stts", parse_stts),
        (b"ctts", parse_ctts),
        (b"stss", parse_stss),
        (b"stsd", |c, h, i| parse_stsd(c, h, i, 0)),
    ];
    for (name, parse) in leaves {
        let (r, _) = run(&full(name, 0, &at), parse);
        let e = r.unwrap_err().to_string();
        assert!(
            !e.contains("exceeds maximum"),
            "{}: {e}",
            String::from_utf8_lossy(name)
        );
    }
    // stsz is bounded by the per-track sample limit (#888)
    let at = MAX_TOTAL_SAMPLES as u32;
    let (r, _) = run(&full(b"stsz", 0, &be(&[0, at])), parse_stsz);
    assert!(!r.unwrap_err().to_string().contains("exceeds maximum"));
    let (r, _) = run(&full(b"stsz", 0, &be(&[0, at + 1])), parse_stsz);
    assert!(r.unwrap_err().to_string().contains("exceeds maximum"));

    // sample table limits in the extractor: exactly MAX_TOTAL_SAMPLES samples / MAX_SAMPLE_SIZE bytes pass the check
    let wrap = |stbl: Vec<u8>| {
        bx(
            b"moov",
            &bx(b"trak", &bx(b"mdia", &bx(b"minf", &bx(b"stbl", &stbl)))),
        )
    };
    let mut stbl = stsd(b"av01");
    stbl.extend(full(b"stsz", 0, &be(&[1, MAX_TOTAL_SAMPLES as u32])));
    stbl.extend(stco(&[0]));
    let e = extract_av1_samples(&wrap(stbl)).unwrap_err().to_string();
    assert!(e.contains("exceeds file size"), "{e}");
    let mut stbl = stsd(b"av01");
    stbl.extend(stsz(&[MAX_SAMPLE_SIZE as u32]));
    stbl.extend(stco(&[0]));
    let e = extract_av1_samples(&wrap(stbl)).unwrap_err().to_string();
    assert!(e.contains("exceeds file size"), "{e}");
}

#[test]
fn co64_offsets_are_used_when_parsing_a_file() {
    let mut co = be(&[1]);
    co.extend(be64(&[0x1_0000_0010]));
    let mut stbl = stsd(b"av01");
    stbl.extend(stsz(&[4]));
    stbl.extend(full(b"co64", 0, &co));
    let f = bx(
        b"moov",
        &bx(b"trak", &bx(b"mdia", &bx(b"minf", &bx(b"stbl", &stbl)))),
    );
    assert_eq!(parse_mp4(&f).unwrap().sample_offsets, vec![0x1_0000_0010]);
    // the extractor reports an offset that does not fit the file
    let e = extract_av1_samples(&f).unwrap_err().to_string();
    assert!(
        e.contains("exceeds file size") || e.contains("address space"),
        "{e}"
    );
}

// ---- multi-track files, stsc and sample order (#263, #265) ----

fn stsc(runs: &[(u32, u32)]) -> Vec<u8> {
    let mut p = be(&[runs.len() as u32]);
    for &(first_chunk, per_chunk) in runs {
        p.extend(be(&[first_chunk, per_chunk, 1]));
    }
    full(b"stsc", 0, &p)
}

fn hdlr(kind: &[u8; 4]) -> Vec<u8> {
    let mut p = be(&[0]); // pre_defined
    p.extend_from_slice(kind);
    p.extend_from_slice(&[0; 12]); // reserved
    p.push(0); // empty name
    full(b"hdlr", 0, &p)
}

/// `trak` with a handler, a codec, sizes, stsc runs and chunk offsets.
fn trak(
    kind: &[u8; 4],
    codec: &[u8; 4],
    sizes: &[u32],
    runs: &[(u32, u32)],
    chunks: &[u32],
) -> Vec<u8> {
    let mut stbl = stsd(codec);
    stbl.extend(stsz(sizes));
    stbl.extend(stsc(runs));
    stbl.extend(stco(chunks));
    let mut mdia = mdhd_v0(90000);
    mdia.extend(hdlr(kind));
    mdia.extend(bx(b"minf", &bx(b"stbl", &stbl)));
    bx(b"trak", &bx(b"mdia", &mdia))
}

/// ftyp + moov, then zero padding to 4000 bytes; media data lives at offsets from 2000 on
/// (past any moov these tests build).
fn mp4_with(traks: &[Vec<u8>]) -> Vec<u8> {
    let mut f = ftyp();
    f.extend(bx(b"moov", &traks.concat()));
    assert!(f.len() < 2000);
    f.resize(4000, 0);
    f
}

#[test]
fn interleaved_audio_and_video_give_the_video_samples() {
    // audio track listed first; video: 3 samples in 2 chunks (2 + 1), audio chunks in between
    let mut f = mp4_with(&[
        trak(b"soun", b"mp4a", &[4, 4, 4], &[(1, 1)], &[2300, 2400, 2500]),
        trak(
            b"vide",
            b"avc1",
            &[2, 3, 1],
            &[(1, 2), (2, 1)],
            &[2200, 2350],
        ),
    ]);
    f[2200..2202].copy_from_slice(&[1, 1]);
    f[2202..2205].copy_from_slice(&[2, 2, 2]);
    f[2350] = 3;
    // audio bytes at 300.. must not be picked up
    f[2300..2304].copy_from_slice(&[9, 9, 9, 9]);
    let info = parse_mp4(&f).unwrap();
    assert_eq!(info.codec.as_deref(), Some("avc1"));
    assert_eq!(info.handler_type.as_deref(), Some("vide"));
    assert_eq!(info.sample_sizes, vec![2, 3, 1]);
    assert_eq!(info.sample_offsets, vec![2200, 2202, 2350]);
    assert_eq!(info.brand.as_deref(), Some("isom"));
    let samples = extract_avc_samples(&f).unwrap();
    assert_eq!(
        samples.iter().map(|s| s.to_vec()).collect::<Vec<_>>(),
        vec![vec![1, 1], vec![2, 2, 2], vec![3]]
    );
}

#[test]
fn video_track_is_chosen_whichever_position_it_has() {
    for video_first in [true, false] {
        let v = trak(b"vide", b"av01", &[1], &[(1, 1)], &[100]);
        let a = trak(b"soun", b"mp4a", &[1], &[(1, 1)], &[200]);
        let f = mp4_with(&if video_first { [v, a] } else { [a, v] });
        assert_eq!(parse_mp4(&f).unwrap().codec.as_deref(), Some("av01"));
    }
}

#[test]
fn a_file_with_only_an_audio_track_names_it_in_the_error() {
    let f = mp4_with(&[trak(b"soun", b"mp4a", &[1], &[(1, 1)], &[100])]);
    let e = extract_avc_samples(&f).unwrap_err().to_string();
    assert!(e.contains("mp4a"), "{e}");
}

#[test]
fn stsc_runs_place_samples_in_each_chunk() {
    // chunks: #1 holds 2 samples, #2..#3 hold 3 each (run starting at chunk 2)
    let f = mp4_with(&[trak(
        b"vide",
        b"av01",
        &[1, 2, 3, 1, 1, 1, 2, 2],
        &[(1, 2), (2, 3)],
        &[100, 200, 300],
    )]);
    assert_eq!(
        parse_mp4(&f).unwrap().sample_offsets,
        vec![100, 101, 200, 203, 204, 300, 301, 303]
    );
}

#[test]
fn stsc_that_does_not_cover_every_sample_is_an_error() {
    // 5 samples declared, the chunks only hold 2 + 2
    let f = mp4_with(&[trak(b"vide", b"av01", &[1; 5], &[(1, 2)], &[100, 200])]);
    invalid_parse(&f, "describe 4 samples but stsz has 5");
}

#[test]
fn stsc_with_unordered_or_zero_based_runs_is_an_error() {
    for runs in [
        vec![(2, 1)],
        vec![(1, 1), (1, 2)],
        vec![(1, 1), (3, 1), (2, 1)],
    ] {
        let f = mp4_with(&[trak(b"vide", b"av01", &[1], &runs, &[100])]);
        invalid_parse(&f, "first_chunk");
    }
}

fn invalid_parse(f: &[u8], needle: &str) {
    let e = parse_mp4(f).unwrap_err().to_string();
    assert!(e.contains(needle), "{e}");
}

#[test]
fn samples_come_back_in_sample_order_not_file_order() {
    // sample 0 sits later in the file than sample 1 (#265)
    let mut f = mp4_with(&[trak(b"vide", b"av01", &[2, 3], &[(1, 1)], &[2500, 2100])]);
    f[2500..2502].copy_from_slice(&[7, 7]);
    f[2100..2103].copy_from_slice(&[8, 8, 8]);
    let got: Vec<Vec<u8>> = extract_av1_samples(&f)
        .unwrap()
        .iter()
        .map(|s| s.to_vec())
        .collect();
    assert_eq!(got, vec![vec![7, 7], vec![8, 8, 8]]);
}

#[test]
fn overlap_is_detected_between_file_neighbours_whatever_their_sample_order() {
    // sample 0 at 100..110, sample 1 at 50..60, sample 2 at 105..110 overlaps sample 0
    let f = mp4_with(&[trak(
        b"vide",
        b"av01",
        &[10, 10, 5],
        &[(1, 1)],
        &[100, 50, 105],
    )]);
    let e = extract_av1_samples(&f).unwrap_err().to_string();
    assert!(e.contains("overlap"), "{e}");
}

// ---- box header forms and short ftyp (#264) ----

#[test]
fn chunk_offsets_out_of_file_order_are_not_an_overlap() {
    let mut stbl = stsd(b"av01");
    stbl.extend(stsz(&[2, 3]));
    stbl.extend(stco(&[20, 0]));
    let mut f = bx(
        b"moov",
        &bx(b"trak", &bx(b"mdia", &bx(b"minf", &bx(b"stbl", &stbl)))),
    );
    f.extend(vec![0u8; 40]);
    assert_eq!(extract_av1_samples(&f).unwrap().len(), 2);
}

#[test]
fn header_size_is_what_was_written_not_guessed_from_the_size() {
    let parse = |bytes: &[u8]| BoxHeader::parse(&mut Cursor::new(bytes)).unwrap();
    // 8-byte form
    let h = parse(&bx(b"free", &[1, 2, 3]));
    assert_eq!((h.header_size, h.size, h.data_size()), (8, 11, 3));
    // 16-byte form with a size that would fit the 8-byte one
    let mut large = be(&[1]);
    large.extend_from_slice(b"free");
    large.extend(be64(&[19]));
    large.extend_from_slice(&[1, 2, 3]);
    let h = parse(&large);
    assert_eq!((h.header_size, h.data_offset, h.data_size()), (16, 16, 3));
    // size 0: to the end of the file, 8-byte header
    let mut to_end = be(&[0]);
    to_end.extend_from_slice(b"mdat");
    to_end.extend_from_slice(&[7; 5]);
    let h = parse(&to_end);
    assert_eq!((h.header_size, h.size, h.data_size()), (8, 13, 5));
}

#[test]
fn large_size_box_below_4gib_is_skipped_correctly() {
    let mut f = be(&[1]);
    f.extend_from_slice(b"free");
    f.extend(be64(&[20]));
    f.extend_from_slice(&[9, 9, 9, 9]);
    f.extend(ftyp());
    assert_eq!(parse_mp4(&f).unwrap().brand.as_deref(), Some("isom"));
}

#[test]
fn short_ftyp_followed_by_more_boxes_is_an_error_not_a_panic() {
    let mut f = be(&[12]);
    f.extend_from_slice(b"ftypisom");
    f.extend(bx(b"free", &[]));
    let e = parse_mp4(&f).unwrap_err().to_string();
    assert!(e.contains("ftyp"), "{e}");
}

// ---- fragmented MP4 (moof/traf/trun) ----

fn tkhd(track_id: u32) -> Vec<u8> {
    let mut p = be(&[0, 0, track_id]); // creation, modification, track_ID
    p.extend_from_slice(&[0; 68]);
    full(b"tkhd", 0, &p)
}

fn trex(track_id: u32, duration: u32, size: u32, flags: u32) -> Vec<u8> {
    full(b"trex", 0, &be(&[track_id, 1, duration, size, flags]))
}

/// Track with empty sample tables and a `tkhd` track id, as in an `empty_moov` file.
fn empty_trak(track_id: u32, kind: &[u8; 4], codec: &[u8; 4]) -> Vec<u8> {
    let mut stbl = stsd(codec);
    stbl.extend(stsz(&[]));
    stbl.extend(stsc(&[]));
    stbl.extend(stco(&[]));
    let mut mdia = mdhd_v0(1000);
    mdia.extend(hdlr(kind));
    mdia.extend(bx(b"minf", &bx(b"stbl", &stbl)));
    let mut trak = tkhd(track_id);
    trak.extend(bx(b"mdia", &mdia));
    bx(b"trak", &trak)
}

fn fmoov(traks: &[Vec<u8>], trexes: &[Vec<u8>]) -> Vec<u8> {
    let mut m = traks.concat();
    m.extend(bx(b"mvex", &trexes.concat()));
    bx(b"moov", &m)
}

/// `tfhd`: `flags` selects which of `extra` (in spec order) are present.
fn tfhd(track_id: u32, flags: u32, extra: &[u32]) -> Vec<u8> {
    let mut body = vec![0];
    body.extend_from_slice(&flags.to_be_bytes()[1..]);
    body.extend(be(&[track_id]));
    body.extend(be(extra));
    bx(b"tfhd", &body)
}

fn tfdt(version: u8, time: u64) -> Vec<u8> {
    let mut body = vec![version, 0, 0, 0];
    if version == 1 {
        body.extend(be64(&[time]));
    } else {
        body.extend(be(&[time as u32]));
    }
    bx(b"tfdt", &body)
}

fn trun(version: u8, flags: u32, count: u32, fields: &[u32]) -> Vec<u8> {
    let mut body = vec![version];
    body.extend_from_slice(&flags.to_be_bytes()[1..]);
    body.extend(be(&[count]));
    body.extend(be(fields));
    bx(b"trun", &body)
}

fn traf(children: &[Vec<u8>]) -> Vec<u8> {
    bx(b"traf", &children.concat())
}

fn moof(trafs: &[Vec<u8>]) -> Vec<u8> {
    bx(b"moof", &trafs.concat())
}

/// A `moof` whose single `trun` data offset points at the `mdat` payload right after it.
/// `make` receives that offset (relative to the moof start) and builds the traf children.
fn moof_then_mdat(make: impl Fn(u32) -> Vec<Vec<u8>>, payload: &[u8]) -> Vec<u8> {
    let size = moof(&[traf(&make(0))]).len() as u32;
    let mut out = moof(&[traf(&make(size + 8))]);
    out.extend(bx(b"mdat", payload));
    out
}

const DEFAULT_BASE_IS_MOOF: u32 = 0x20000;
const NON_SYNC: u32 = SAMPLE_IS_NON_SYNC;

fn video_moov() -> Vec<u8> {
    fmoov(
        &[empty_trak(1, b"vide", b"avc1")],
        &[trex(1, 100, 5, NON_SYNC)],
    )
}

#[test]
fn fragments_use_trex_defaults_and_trun_data_offsets() {
    let mut f = ftyp();
    f.extend(video_moov());
    // fragment 1: 3 samples from trex defaults; first_sample_flags makes sample 1 sync
    let frag1_at = f.len();
    f.extend(moof_then_mdat(
        |off| {
            vec![
                tfhd(1, DEFAULT_BASE_IS_MOOF, &[]),
                tfdt(1, 1000),
                trun(0, 0x001 | 0x004, 3, &[off, 0]),
            ]
        },
        &[1; 15],
    ));
    // fragment 2: no tfdt (continues from 1300), explicit per-sample duration and size
    let frag2_at = f.len();
    f.extend(moof_then_mdat(
        |off| {
            vec![
                tfhd(1, DEFAULT_BASE_IS_MOOF, &[]),
                trun(0, 0x001 | 0x100 | 0x200, 2, &[off, 7, 2, 9, 3]),
            ]
        },
        &[2; 5],
    ));

    let info = parse_mp4(&f).unwrap();
    assert_eq!(info.codec.as_deref(), Some("avc1"));
    assert_eq!(info.track_id, Some(1));
    assert_eq!(info.sample_count, 5);
    assert_eq!(info.sample_sizes, vec![5, 5, 5, 2, 3]);
    assert_eq!(info.sample_durations, vec![100, 100, 100, 7, 9]);
    assert_eq!(info.timestamps, vec![1000, 1100, 1200, 1300, 1307]);
    assert_eq!(info.presentation_timestamps, info.timestamps);
    assert_eq!(
        info.key_frames,
        vec![1],
        "only the first_sample_flags sample is sync"
    );
    // each fragment's data starts right after its moof + 8-byte mdat header
    let moof_len = moof(&[traf(&[
        tfhd(1, DEFAULT_BASE_IS_MOOF, &[]),
        tfdt(1, 1000),
        trun(0, 0x001 | 0x004, 3, &[0, 0]),
    ])])
    .len();
    let first = (frag1_at + moof_len + 8) as u64;
    let moof2_len = moof(&[traf(&[
        tfhd(1, DEFAULT_BASE_IS_MOOF, &[]),
        trun(0, 0x001 | 0x100 | 0x200, 2, &[0, 7, 2, 9, 3]),
    ])])
    .len();
    let second = (frag2_at + moof2_len + 8) as u64;
    assert_eq!(
        info.sample_offsets,
        vec![first, first + 5, first + 10, second, second + 2]
    );
    let samples = extract_avc_samples(&f).unwrap();
    assert_eq!(samples.len(), 5);
    assert_eq!(&*samples[0], &[1; 5]);
    assert_eq!(&*samples[3], &[2; 2]);
    assert_eq!(&*samples[4], &[2; 3]);
}

#[test]
fn fragments_of_other_tracks_are_ignored() {
    let mut f = ftyp();
    f.extend(fmoov(
        &[
            empty_trak(1, b"soun", b"mp4a"),
            empty_trak(2, b"vide", b"av01"),
        ],
        &[trex(1, 1, 1, 0), trex(2, 40, 4, 0)],
    ));
    let at = f.len();
    // one moof with an audio traf (track 1) and a video traf (track 2), data back to back
    let moof_len = moof(&[
        traf(&[tfhd(1, DEFAULT_BASE_IS_MOOF, &[]), trun(0, 1, 2, &[0])]),
        traf(&[tfhd(2, DEFAULT_BASE_IS_MOOF, &[]), trun(0, 1, 3, &[0])]),
    ])
    .len() as u32;
    f.extend(moof(&[
        traf(&[
            tfhd(1, DEFAULT_BASE_IS_MOOF, &[]),
            trun(0, 1, 2, &[moof_len + 8]),
        ]),
        traf(&[
            tfhd(2, DEFAULT_BASE_IS_MOOF, &[]),
            trun(0, 1, 3, &[moof_len + 8 + 2]),
        ]),
    ]));
    f.extend(bx(b"mdat", &[9, 9, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7]));
    let info = parse_mp4(&f).unwrap();
    assert_eq!(info.codec.as_deref(), Some("av01"));
    assert_eq!(info.track_id, Some(2));
    assert_eq!(info.sample_sizes, vec![4, 4, 4]);
    assert_eq!(info.sample_durations, vec![40, 40, 40]);
    let first = (at + moof_len as usize + 8 + 2) as u64;
    assert_eq!(info.sample_offsets, vec![first, first + 4, first + 8]);
    assert!(extract_av1_samples(&f)
        .unwrap()
        .iter()
        .all(|s| s.iter().all(|&b| b == 7)));
}

#[test]
fn trun_flags_composition_offsets_and_sync_bits() {
    // per-sample duration/size/flags/cts (version 1: signed cts); tfhd carries a base offset
    let mut f = ftyp();
    f.extend(video_moov());
    let base = f.len() as u32 + 200; // base_data_offset (absolute) = 200 bytes past the moof
    let flags = 0x001 | 0x100 | 0x200 | 0x400 | 0x800;
    f.extend(moof(&[traf(&[
        tfhd(1, 0x01, &[0, base]), // base_data_offset is a u64: high word 0, then low word
        tfdt(0, 500),
        trun(
            1,
            flags,
            3,
            &[
                0, // data_offset relative to base_data_offset
                10,
                6,
                0x0200_0000,
                20, // sample 1: sync (bit 16 clear)
                10,
                4,
                NON_SYNC,
                (-10i32) as u32, // sample 2: non-sync, cts -10
                10,
                2,
                0,
                0, // sample 3: sync
            ],
        ),
    ])]));
    f.resize(base as usize + 12, 0);
    let info = parse_mp4(&f).unwrap();
    assert_eq!(info.sample_sizes, vec![6, 4, 2]);
    assert_eq!(info.timestamps, vec![500, 510, 520]);
    assert_eq!(info.composition_offsets, vec![20, -10, 0]);
    assert_eq!(info.presentation_timestamps, vec![520, 500, 520]);
    assert_eq!(info.key_frames, vec![1, 3]);
    assert_eq!(
        info.sample_offsets,
        vec![base as u64, base as u64 + 6, base as u64 + 10]
    );
}

#[test]
fn two_truns_in_one_traf_continue_where_the_first_ended() {
    let mut f = ftyp();
    f.extend(video_moov());
    let moof_len = moof(&[traf(&[
        tfhd(1, DEFAULT_BASE_IS_MOOF, &[]),
        trun(0, 1, 2, &[0]),
        trun(0, 0, 1, &[]),
    ])])
    .len() as u32;
    let at = f.len();
    f.extend(moof(&[traf(&[
        tfhd(1, DEFAULT_BASE_IS_MOOF, &[]),
        trun(0, 1, 2, &[moof_len + 8]),
        trun(0, 0, 1, &[]), // no data_offset: right after the previous run
    ])]));
    f.extend(bx(b"mdat", &[0; 15]));
    let info = parse_mp4(&f).unwrap();
    let first = (at as u32 + moof_len + 8) as u64;
    assert_eq!(info.sample_offsets, vec![first, first + 5, first + 10]);
    assert_eq!(info.timestamps, vec![0, 100, 200]);
}

#[test]
fn malformed_fragments_are_errors() {
    let prefix = || {
        let mut f = ftyp();
        f.extend(video_moov());
        f
    };
    // trun before tfhd
    let mut f = prefix();
    f.extend(moof(&[traf(&[trun(0, 0, 1, &[])])]));
    invalid(parse_mp4(&f).map(|_| ()), "trun before tfhd");
    // no size anywhere (no trex default for track 7, none in the trun)
    let mut f = ftyp();
    f.extend(fmoov(&[empty_trak(7, b"vide", b"avc1")], &[]));
    f.extend(moof(&[traf(&[
        tfhd(7, DEFAULT_BASE_IS_MOOF, &[]),
        trun(0, 0, 1, &[]),
    ])]));
    invalid(parse_mp4(&f).map(|_| ()), "no size");
    // absurd sample count in a tiny box
    let mut f = prefix();
    f.extend(moof(&[traf(&[
        tfhd(1, DEFAULT_BASE_IS_MOOF, &[]),
        trun(0, 0, u32::MAX, &[]),
    ])]));
    invalid(parse_mp4(&f).map(|_| ()), "Sample count");
    // truncated per-sample fields
    let mut f = prefix();
    f.extend(moof(&[traf(&[
        tfhd(1, DEFAULT_BASE_IS_MOOF, &[]),
        trun(0, 0x200, 3, &[1]),
    ])]));
    assert!(parse_mp4(&f).is_err());
    // samples that point outside the file are caught when extracting
    let mut f = prefix();
    f.extend(moof(&[traf(&[
        tfhd(1, DEFAULT_BASE_IS_MOOF, &[]),
        trun(0, 0x001, 1, &[100_000]),
    ])]));
    assert!(parse_mp4(&f).is_ok());
    assert!(extract_avc_samples(&f).is_err());
    // negative data_offset below zero
    let mut f = prefix();
    f.extend(moof(&[traf(&[
        tfhd(1, 0x01, &[0, 0]),
        trun(0, 0x001, 1, &[(-5i32) as u32]),
    ])]));
    invalid(parse_mp4(&f).map(|_| ()), "overflow");
}

#[test]
fn fragment_parsing_survives_random_byte_flips() {
    let mut f = ftyp();
    f.extend(video_moov());
    f.extend(moof_then_mdat(
        |off| {
            vec![
                tfhd(1, DEFAULT_BASE_IS_MOOF, &[]),
                tfdt(1, 1000),
                trun(
                    0,
                    0x001 | 0x100 | 0x200 | 0x800,
                    4,
                    &[off, 3, 2, 0, 3, 2, 1, 3, 2, 2, 3, 2, 3],
                ),
            ]
        },
        &[1; 8],
    ));
    let mut seed = 0x1234_5678u32;
    for _ in 0..3000 {
        let mut g = f.clone();
        for _ in 0..3 {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let at = (seed >> 8) as usize % g.len();
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            g[at] = (seed >> 16) as u8;
        }
        let _ = parse_mp4(&g).and_then(|_| extract_avc_samples(&g).map(|_| ()));
    }
}

/// The per-sample size limit is 100 MiB, written out rather than through `MAX_SAMPLE_SIZE` so a
/// changed constant is noticed: a 2 MB sample is extracted whole, 100 MiB passes the size check
/// (and then does not fit the file), one byte more is refused by the limit.
#[test]
fn sample_size_limit_is_100_mib() {
    let sample = vec![0x5Au8; 2_000_000];
    let f = file(b"av01", &[&sample], false, &[]);
    let got = extract_av1_samples(&f).unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].len(), 2_000_000);

    let wrap = |stbl: Vec<u8>| {
        bx(
            b"moov",
            &bx(b"trak", &bx(b"mdia", &bx(b"minf", &bx(b"stbl", &stbl)))),
        )
    };
    for (size, needle) in [
        (104_857_600u32, "exceeds file size"),
        (104_857_601, "exceeds maximum allowed 104857600"),
    ] {
        let mut stbl = stsd(b"av01");
        stbl.extend(stsz(&[size]));
        stbl.extend(stco(&[0]));
        let e = extract_av1_samples(&wrap(stbl)).unwrap_err().to_string();
        assert!(e.contains(needle), "{size}: {e}");
    }
}

/// A container at depth `MAX_BOX_DEPTH - 1` is read, but the container inside it would be at the
/// limit: the depth passed down is one more than the parent's (moov → trak → mdia → minf → stbl).
#[test]
fn nesting_depth_grows_by_one_per_container_level() {
    let below = MAX_BOX_DEPTH - 1;
    let cases: [(&[u8; 4], &[u8; 4]); 4] = [
        (b"moov", b"trak"),
        (b"trak", b"mdia"),
        (b"mdia", b"minf"),
        (b"minf", b"stbl"),
    ];
    for (outer, inner) in cases {
        let boxed = bx(outer, &bx(inner, &[]));
        let data = &boxed[..];
        let mut c = Cursor::new(data);
        let h = BoxHeader::parse(&mut c).unwrap();
        let mut info = Mp4Info::default();
        let r = match outer {
            b"moov" => parse_moov(&mut c, &h, &mut info, &mut Vec::new(), data, below),
            b"trak" => parse_trak(&mut c, &h, &mut info, data, below),
            b"mdia" => parse_mdia(&mut c, &h, &mut info, data, below),
            _ => parse_minf(&mut c, &h, &mut info, data, below),
        };
        let e = r.unwrap_err().to_string();
        assert!(
            e.contains(&format!("depth {MAX_BOX_DEPTH} exceeds")),
            "{}: {e}",
            String::from_utf8_lossy(outer)
        );
        // the same box one level higher is fine
        let mut c = Cursor::new(data);
        let h = BoxHeader::parse(&mut c).unwrap();
        let r = match outer {
            b"moov" => parse_moov(&mut c, &h, &mut info, &mut Vec::new(), data, below - 1),
            b"trak" => parse_trak(&mut c, &h, &mut info, data, below - 1),
            b"mdia" => parse_mdia(&mut c, &h, &mut info, data, below - 1),
            _ => parse_minf(&mut c, &h, &mut info, data, below - 1),
        };
        r.unwrap();
    }
}

/// `mvex` as the last box of the file: its child loop stops at its end and does not try to read
/// one more box header there.
#[test]
fn mvex_at_the_end_of_the_file_is_read_without_a_further_header() {
    let mut f = ftyp();
    f.extend(fmoov(
        &[empty_trak(1, b"vide", b"avc1")],
        &[trex(1, 100, 5, NON_SYNC)],
    ));
    let info = parse_mp4(&f).unwrap();
    assert_eq!(info.track_id, Some(1));
}

/// The fragment sample limit admits exactly `MAX_TOTAL_SAMPLES` samples (one `trun` of a million
/// default-size samples) and refuses one more.
#[test]
fn trun_admits_exactly_the_sample_limit() {
    let file_with = |count: u32| {
        let mut f = ftyp();
        f.extend(video_moov());
        f.extend(moof(&[traf(&[
            tfhd(1, DEFAULT_BASE_IS_MOOF, &[]),
            trun(0, 0, count, &[]),
        ])]));
        f
    };
    let info = parse_mp4(&file_with(1_000_000)).unwrap();
    assert_eq!(info.sample_count, 1_000_000);
    invalid(
        parse_mp4(&file_with(1_000_001)).map(|_| ()),
        "Sample count exceeds maximum allowed 1000000",
    );
}

/// `stsc` has the same entry-count limit as the other tables: past it the count alone is the
/// error; at it the entries are read (and here run out).
#[test]
fn stsc_limits_its_entry_count() {
    let (r, _) = run(&full(b"stsc", 0, &be(&[10_000_001])), parse_stsc);
    invalid(r, "Entry count 10000001 exceeds maximum allowed 10000000");
    let (r, _) = run(&full(b"stsc", 0, &be(&[10_000_000])), parse_stsc);
    let e = r.unwrap_err().to_string();
    assert!(!e.contains("exceeds"), "{e}");
}
