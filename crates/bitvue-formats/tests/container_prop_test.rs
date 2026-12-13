//! Property, metamorphic and differential tests for the container parsers (#577).
//!
//! - no panic on arbitrary bytes, on real clips with 1..=8 bytes changed, on truncated clips, and
//!   on arbitrary box/element size fields;
//! - metamorphic: appending junk after the media (a trailing MP4 box, bytes after a known-size
//!   Matroska Segment, TS packets of another PID or null packets) changes no sample, and neither
//!   does writing Matroska element sizes in any VINT width from 1 to 8 bytes;
//! - structured: MP4 samples in random chunk layouts (`stsc` runs, gaps) come back in order;
//! - differential: the same encode in MKV, WebM and IVF has the same frames; H.264/HEVC NAL units
//!   from MP4 equal those of the Annex B elementary stream, and so do those of a TS built from it.
//!
//! `failure_persistence: None`: no `proptest-regressions` files are written (project rule).

mod common;

use bitvue_formats::{container, mkv, mp4, ts, IvfWriter};
use common::*;
use proptest::prelude::*;
use std::sync::OnceLock;

fn config(cases: u32) -> ProptestConfig {
    ProptestConfig {
        cases,
        failure_persistence: None,
        ..ProptestConfig::default()
    }
}

struct Clips {
    h264_mp4: Vec<u8>,
    hevc_mp4: Vec<u8>,
    vp9_mkv: Vec<u8>,
    vp9_webm: Vec<u8>,
    vp9_ivf: Vec<u8>,
    h264_ts: Vec<u8>,
}

fn clips() -> &'static Clips {
    static CLIPS: OnceLock<Clips> = OnceLock::new();
    CLIPS.get_or_init(|| Clips {
        h264_mp4: fixture("sample_h264.mp4"),
        hevc_mp4: fixture("sample_hevc.mp4"),
        vp9_mkv: fixture("sample_vp9.mkv"),
        vp9_webm: fixture("sample_vp9.webm"),
        vp9_ivf: fixture("sample_vp9.ivf"),
        h264_ts: h264_ts(),
    })
}

/// Every parser entry point on `data`. Results are checked for internal consistency where the
/// parser promises it; panics are what the properties catch.
fn run_all_parsers(data: &[u8]) {
    if let Ok(info) = mp4::parse_mp4(data) {
        assert_eq!(info.timestamps.len(), info.presentation_timestamps.len());
    }
    for samples in [
        mp4::extract_av1_samples(data),
        mp4::extract_avc_samples(data),
        mp4::extract_hevc_samples(data),
    ]
    .into_iter()
    .flatten()
    {
        // borrowed slices of the input
        assert!(samples.iter().all(|s| s.len() <= data.len()));
    }
    if let Ok(info) = mkv::parse_mkv(data) {
        assert_eq!(info.samples.len(), info.sample_count);
        assert_eq!(info.timestamps.len(), info.sample_count);
        assert!(info
            .key_frames
            .iter()
            .all(|&k| k >= 1 && k as usize <= info.sample_count));
    }
    let _ = mkv::extract_av1_samples(data);
    let _ = mkv::extract_avc_samples(data);
    let _ = mkv::extract_hevc_samples(data);
    let _ = ts::is_ts(data);
    if let Ok(info) = ts::parse_ts(data) {
        assert_eq!(info.samples.len(), info.sample_count);
        assert_eq!(info.timestamps.len(), info.sample_count);
    }
    for nals in [
        ts::extract_avc_samples(data),
        ts::extract_hevc_samples(data),
    ]
    .into_iter()
    .flatten()
    {
        assert!(nals.iter().all(|n| !n.is_empty()), "empty NAL");
    }
    for aus in [
        ts::extract_avc_video_samples(data),
        ts::extract_hevc_video_samples(data),
    ]
    .into_iter()
    .flatten()
    {
        let mut offset = 0;
        for au in &aus {
            assert_eq!(au.offset, offset);
            assert_eq!(au.size, au.data.len());
            assert_eq!(au.data[..4], [0, 0, 0, 1]);
            offset += au.size;
        }
    }
}

/// `(position, byte)` pairs to overwrite: 1..=8 of them.
fn mutations() -> impl Strategy<Value = Vec<(prop::sample::Index, u8)>> {
    prop::collection::vec((any::<prop::sample::Index>(), any::<u8>()), 1..=8)
}

fn mutate(clip: &[u8], edits: &[(prop::sample::Index, u8)]) -> Vec<u8> {
    let mut data = clip.to_vec();
    for (at, byte) in edits {
        let i = at.index(data.len());
        data[i] = *byte;
    }
    data
}

/// Index into the list of clips the mutation properties run on.
fn clip_by_index(i: usize) -> &'static [u8] {
    let c = clips();
    [
        &c.h264_mp4[..],
        &c.hevc_mp4,
        &c.vp9_mkv,
        &c.vp9_webm,
        &c.h264_ts,
        &c.vp9_ivf,
    ][i]
}

proptest! {
    #![proptest_config(config(256))]

    /// Arbitrary bytes, and arbitrary bytes behind each container's magic so the parsers get past
    /// their first check.
    #[test]
    fn arbitrary_bytes_never_panic(
        tail in prop::collection::vec(any::<u8>(), 0..4096),
        prefix in 0usize..4,
    ) {
        let magic: &[u8] = match prefix {
            0 => &[],
            1 => b"\0\0\0\x18ftypisom\0\0\0\0isomav01",
            2 => &[0x1A, 0x45, 0xDF, 0xA3, 0x80, 0x18, 0x53, 0x80, 0x67],
            _ => &[0x47, 0x40, 0x00, 0x10, 0x00],
        };
        run_all_parsers(&[magic, &tail].concat());
    }

    /// Random TS packets: right sync byte and length, the PID one of PAT / PMT / the listed video
    /// PIDs / anything, random flags, adaptation field of random length, and a payload that half
    /// the time starts like a video PES (random PTS/DTS flags, header length, and cut anywhere by
    /// the adaptation field), so PSI and PES parsing see random input too.
    #[test]
    fn random_ts_packets_never_panic(
        packets in prop::collection::vec(
            (
                prop_oneof![
                    1 => Just(0u16),
                    1 => Just(PMT_PID),
                    3 => Just(VIDEO_PID),
                    3 => Just(0x0101),
                    1 => 0u16..0x2000,
                ],
                any::<u8>(),
                0u8..4,
                // long adaptation fields leave short payloads: PES headers cut anywhere
                prop_oneof![0usize..=183, 165usize..=183],
                any::<bool>(),
                prop::collection::vec(any::<u8>(), 188),
            ),
            1..24,
        ),
    ) {
        let mut data = [pat_packet(), pmt_packet(&[(0x1B, VIDEO_PID), (0x06, 0x0101)])].concat();
        for (pid, b1, afc, af_len, pes_like, random) in packets {
            let mut p = vec![0x47, (b1 & 0xE0) | (pid >> 8) as u8, pid as u8, (afc << 4) | (b1 & 0x0F)];
            if afc & 0x02 != 0 {
                p.push(af_len as u8);
                p.extend_from_slice(&random[..af_len]);
            }
            if pes_like {
                p.extend_from_slice(&[0, 0, 1, 0xE0]);
            }
            p.extend_from_slice(&random);
            p.truncate(TS);
            data.extend_from_slice(&p);
        }
        run_all_parsers(&data);
        // and without the tables
        run_all_parsers(&data[2 * TS..]);
    }
}

proptest! {
    #![proptest_config(config(48))]

    /// A real clip with 1..=8 bytes changed: no panic; Err or a (partial) result.
    #[test]
    fn mutated_real_clips_never_panic(clip in 0usize..6, edits in mutations()) {
        run_all_parsers(&mutate(clip_by_index(clip), &edits));
    }

    /// A real clip cut at an arbitrary length: no panic, and whatever comes back is a prefix of
    /// what the whole clip gives (MKV, TS) or all of it (MP4, whose sample table is in `moov`).
    #[test]
    fn truncated_real_clips_give_err_or_a_prefix(cut in any::<prop::sample::Index>()) {
        let c = clips();

        let n = cut.index(c.h264_mp4.len());
        let whole = mp4::extract_avc_samples(&c.h264_mp4).unwrap();
        if let Ok(part) = mp4::extract_avc_samples(&c.h264_mp4[..n]) {
            prop_assert_eq!(part, whole);
        }

        let n = cut.index(c.vp9_mkv.len());
        let whole = mkv::parse_mkv(&c.vp9_mkv).unwrap().samples;
        if let Ok(part) = mkv::parse_mkv(&c.vp9_mkv[..n]) {
            prop_assert_eq!(&whole[..part.samples.len()], &part.samples[..]);
        }

        // a cut TS loses at most the end of its last NAL
        let n = cut.index(c.h264_ts.len());
        let whole = ts::extract_avc_samples(&c.h264_ts).unwrap();
        let part = ts::extract_avc_samples(&c.h264_ts[..n]).unwrap();
        prop_assert!(part.len() <= whole.len());
        if let Some((last, complete)) = part.split_last() {
            prop_assert_eq!(complete, &whole[..complete.len()]);
            prop_assert!(whole[complete.len()].starts_with(last));
        }
        run_all_parsers(&c.hevc_mp4[..cut.index(c.hevc_mp4.len())]);
    }

    /// Any value in the size field of each box of a real MP4 in turn (32-bit form), and as a 64-bit
    /// `largesize`: no panic. Small sizes are weighted up: they are where headers and payloads
    /// overlap.
    #[test]
    fn arbitrary_mp4_box_size_fields_never_panic(
        size32 in prop_oneof![
            3 => 0u32..=24,
            1 => 24u32..512,
            1 => Just(u32::MAX),
            1 => any::<u32>(),
        ],
        size64 in prop_oneof![2 => 0u64..=32, 1 => Just(u64::MAX), 1 => any::<u64>()],
    ) {
        let clip = &clips().h264_mp4;
        let boxes: Vec<usize> = [
            b"ftyp", b"moov", b"mdat", b"trak", b"mdia", b"minf", b"stbl", b"stsd", b"stts",
            b"stsz", b"stco", b"stsc", b"ctts", b"stss", b"tkhd", b"mdhd", b"hdlr",
        ]
        .iter()
        .flat_map(|t| box_offsets(clip, t))
        .collect();
        prop_assert!(boxes.len() >= 17);

        for at in boxes {
            let mut data = clip.clone();
            data[at..at + 4].copy_from_slice(&size32.to_be_bytes());
            let _ = mp4::parse_mp4(&data);
            let _ = mp4::extract_avc_samples(&data);

            // the 64-bit form: size 1 and a largesize inserted after the type
            let mut data = clip.clone();
            data[at..at + 4].copy_from_slice(&1u32.to_be_bytes());
            data.splice(at + 8..at + 8, size64.to_be_bytes());
            let _ = mp4::parse_mp4(&data);
            let _ = mp4::extract_avc_samples(&data);
        }
    }

    /// Any 1..=8-byte size VINT on a Matroska element of a synthesized file: no panic.
    #[test]
    fn arbitrary_mkv_element_sizes_never_panic(
        which in 0usize..6,
        len in 1usize..=8,
        value in prop_oneof![any::<u64>(), 0u64..64],
    ) {
        let parts = [
            el(&EBML, &[]),
            mkv_video_tracks("V_AV1"),
            el(&[0xEC], &[0; 3]), // Void
            cluster(0, &[simple_block(0, b"frame-a"), simple_block(1, b"frame-b")]),
        ];
        let segment_body = parts[1..].concat();
        // the element whose size gets replaced: 0 EBML, 1 Segment, 2 Tracks, 3 Void, 4 Cluster,
        // 5 first SimpleBlock
        let id_len = [4usize, 4, 4, 1, 4, 1][which];
        let at = match which {
            0 => 0,
            1 => parts[0].len(),
            2 => parts[0].len() + 12,
            3 => parts[0].len() + 12 + parts[1].len(),
            4 => parts[0].len() + 12 + parts[1].len() + parts[2].len(),
            _ => parts[0].len() + 12 + parts[1].len() + parts[2].len() + 12 + 10,
        };
        let mut data = [parts[0].clone(), el(&SEGMENT, &segment_body)].concat();
        // marker bit then `len` bytes holding `value`'s low bits
        let mut vint = (value & (u64::MAX >> (64 - 7 * len as u32).min(63))).to_be_bytes()[8 - len..].to_vec();
        vint[0] |= 0x80 >> (len - 1);
        data.splice(at + id_len..at + id_len + 8, vint);
        run_all_parsers(&data);
    }
}

proptest! {
    #![proptest_config(config(32))]

    /// Metamorphic: a junk box after the media (any type, any payload) leaves every sample as it was.
    #[test]
    fn trailing_junk_box_keeps_mp4_samples(
        box_type in prop::array::uniform4(any::<u8>()),
        payload in prop::collection::vec(any::<u8>(), 0..256),
    ) {
        // `ftyp`, `moov` and `moof` are read: they are not junk
        prop_assume!(![b"ftyp", b"moov", b"moof"].contains(&&box_type));
        for clip in [&clips().h264_mp4, &clips().hevc_mp4] {
            let whole = mp4::parse_mp4(clip).unwrap();
            let mut data = clip.clone();
            data.extend_from_slice(&bx(&box_type, &payload));
            let after = mp4::parse_mp4(&data).unwrap();
            prop_assert_eq!(&after.sample_sizes, &whole.sample_sizes);
            prop_assert_eq!(&after.sample_offsets, &whole.sample_offsets);
            prop_assert_eq!(&after.codec, &whole.codec);
        }
        let synthetic = av1_mp4(&[b"obu-one", b"obu-two"]);
        let mut data = synthetic.clone();
        data.extend_from_slice(&bx(&box_type, &payload));
        prop_assert_eq!(
            mp4::extract_av1_samples(&data).unwrap(),
            mp4::extract_av1_samples(&synthetic).unwrap()
        );
    }

    /// Metamorphic: bytes after a Segment of known size are not part of it.
    #[test]
    fn bytes_after_a_known_size_segment_keep_mkv_samples(
        junk in prop::collection::vec(any::<u8>(), 0..512),
    ) {
        let file = mkv_file(&[
            mkv_video_tracks("V_AV1"),
            cluster(0, &[simple_block(0, b"a"), simple_block(40, b"bc")]),
        ]);
        let mut data = file.clone();
        data.extend_from_slice(&junk);
        prop_assert_eq!(mkv::parse_mkv(&data).unwrap().samples, vec![b"a".to_vec(), b"bc".to_vec()]);
        prop_assert_eq!(mkv::extract_av1_samples(&data).unwrap(), mkv::extract_av1_samples(&file).unwrap());
    }

    /// Metamorphic: TS packets of other PIDs (null packets, an unlisted PID) inserted anywhere,
    /// with any payload, leave the video NAL units as they were.
    #[test]
    fn foreign_ts_packets_keep_the_video(
        inserts in prop::collection::vec(
            (any::<prop::sample::Index>(), prop_oneof![Just(0x1FFFu16), Just(0x0777)],
             prop::collection::vec(any::<u8>(), 184)),
            1..16,
        ),
    ) {
        // a short TS (the first 40 NAL units) keeps the case cheap
        let raw = fixture("sample_h264.264");
        let nals: Vec<Vec<u8>> = annex_b_nals(&raw).into_iter().take(40).collect();
        let aus: Vec<Vec<u8>> = nals.iter().map(|n| [&[0, 0, 0, 1][..], n].concat()).collect();
        let base = ts_stream(0x1B, &aus);
        let mut packets: Vec<Vec<u8>> = base.chunks(TS).map(<[u8]>::to_vec).collect();
        for (at, pid, payload) in &inserts {
            // after the PAT and PMT
            let i = 2 + at.index(packets.len() - 1);
            packets.insert(i, ts_packet(*pid, at.index(2) == 1, payload));
        }
        let data = packets.concat();
        prop_assert_eq!(ts::extract_avc_samples(&data).unwrap(), nals);
        let aus_before = ts::extract_avc_video_samples(&base).unwrap();
        let aus_after = ts::extract_avc_video_samples(&data).unwrap();
        prop_assert_eq!(aus_before.len(), aus_after.len());
        for (a, b) in aus_before.iter().zip(&aus_after) {
            prop_assert_eq!(&a.data, &b.data);
            prop_assert_eq!(a.pts, b.pts);
        }
    }

    /// IVF round trip: frames written by `IvfWriter` read back the same, and the header says so.
    #[test]
    fn ivf_writer_round_trips(
        frames in prop::collection::vec(
            (prop::collection::vec(any::<u8>(), 1..64), any::<u64>()), 0..16),
        width in any::<u16>(),
        height in any::<u16>(),
    ) {
        let mut writer = IvfWriter::new(width, height, 30, 1);
        prop_assert!(writer.write_frame(&[], 0).is_err());
        for (data, ts) in &frames {
            writer.write_frame(data, *ts).unwrap();
        }
        prop_assert_eq!(writer.frame_count() as usize, frames.len());
        let size = writer.output_size();
        let out = writer.finalize();
        prop_assert_eq!(out.len(), size);
        prop_assert_eq!(&out[..4], b"DKIF");
        prop_assert_eq!(u16::from_le_bytes([out[12], out[13]]), width);
        prop_assert_eq!(u16::from_le_bytes([out[14], out[15]]), height);
        prop_assert_eq!(u32::from_le_bytes(out[24..28].try_into().unwrap()) as usize, frames.len());
        let back: Vec<(u64, Vec<u8>)> = ivf_frames(&out);
        let expected: Vec<(u64, Vec<u8>)> = frames.iter().map(|(d, t)| (*t, d.clone())).collect();
        prop_assert_eq!(back, expected);
    }

    /// Matroska lacing round trip (#892): frames laced by an independent encoder of RFC 9559
    /// 10.3 (Xiph, EBML, fixed-size; any sizes, empty frames, 255 runs, EBML differences of
    /// either sign and 1-3 bytes) come back as the same frames, each with the block's timestamp
    /// spread by the BlockDuration as ffmpeg does, and the block's key flag.
    #[test]
    fn laced_blocks_give_back_their_frames(
        mode in 1u8..=3,
        sizes in prop::collection::vec(0usize..2000, 1..=12),
        duration in 0u8..=255,
        key in any::<bool>(),
    ) {
        let sizes = if mode == 0b10 { vec![sizes[0]; sizes.len()] } else { sizes };
        let frames: Vec<Vec<u8>> = sizes
            .iter()
            .enumerate()
            .map(|(i, &n)| vec![i as u8; n])
            .collect();
        let block = [
            vec![0x81, 0, 7, (u8::from(key) << 7) | (mode << 1), (frames.len() - 1) as u8],
            lace_header(mode, &sizes),
            frames.concat(),
        ]
        .concat();
        let group = el(&[0xA0], &[
            el(&[0xA1], &block),
            el(&[0x9B], &[duration]),
            if key { vec![] } else { el(&[0xFB], &[0xFF]) },
        ].concat());
        let file = mkv_file(&[mkv_video_tracks("V_AV1"), cluster(9, &[group])]);
        let info = mkv::parse_mkv(&file).unwrap();
        prop_assert_eq!(&info.samples, &frames);
        let laces = frames.len() as u64;
        let expected: Vec<Option<u64>> = (0..laces)
            .map(|i| (i == 0 || duration > 0).then(|| 16 + u64::from(duration) * i / laces))
            .collect();
        prop_assert_eq!(info.timestamps, expected);
        let keys: Vec<u32> = if key { (1..=laces as u32).collect() } else { vec![] };
        prop_assert_eq!(info.key_frames, keys);
    }
}

/// The lace header after the frame-count byte: frame sizes but the last, in `mode`'s coding.
fn lace_header(mode: u8, sizes: &[usize]) -> Vec<u8> {
    let listed = &sizes[..sizes.len() - 1];
    match mode {
        0b01 => listed
            .iter()
            .flat_map(|&n| std::iter::repeat_n(255u8, n / 255).chain([(n % 255) as u8]))
            .collect(),
        0b11 => {
            let mut out = Vec::new();
            for (i, &n) in listed.iter().enumerate() {
                if i == 0 {
                    out.extend(ebml_vint(n as u64, 2));
                } else {
                    let diff = n as i64 - listed[i - 1] as i64;
                    // the shortest signed form: 2^(7k-1) - 1 is added
                    let k = (1..=3)
                        .find(|&k| diff.abs() < (1 << (7 * k - 1)) - 1)
                        .unwrap();
                    out.extend(ebml_vint((diff + (1 << (7 * k - 1)) - 1) as u64, k));
                }
            }
            if sizes.len() == 1 {
                out.extend(ebml_vint(sizes[0] as u64, 2));
            }
            out
        }
        _ => Vec::new(),
    }
}

/// A `len`-byte VINT holding `v`.
fn ebml_vint(v: u64, len: usize) -> Vec<u8> {
    let marked = v | (1 << (7 * len));
    marked.to_be_bytes()[8 - len..].to_vec()
}

/// Differential: one VP9 encode muxed three ways (MKV, WebM, IVF) has the same frames.
#[test]
fn vp9_frames_are_the_same_in_mkv_webm_and_ivf() {
    let c = clips();
    let mkv_info = mkv::parse_mkv(&c.vp9_mkv).unwrap();
    let webm_info = mkv::parse_mkv(&c.vp9_webm).unwrap();
    let ivf: Vec<Vec<u8>> = ivf_frames(&c.vp9_ivf).into_iter().map(|(_, f)| f).collect();
    assert_eq!(mkv_info.codec_id.as_deref(), Some("V_VP9"));
    assert!(mkv_info.samples.len() > 10);
    assert_eq!(mkv_info.samples, webm_info.samples);
    assert_eq!(mkv_info.samples, ivf);
    assert_eq!(mkv_info.timestamps, webm_info.timestamps);
    assert_eq!(mkv_info.key_frames, webm_info.key_frames);
    assert_eq!(mkv_info.key_frames.first(), Some(&1));
    // VP9 is not one of the codecs the extractors accept
    assert!(mkv::extract_av1_samples(&c.vp9_mkv)
        .unwrap_err()
        .to_string()
        .contains("V_VP9"));
}

/// Differential: `IvfWriter` given the frames and timestamps of `sample_vp9.ivf` writes the same
/// frame records (the header differs only in the fourcc it always writes).
#[test]
fn ivf_writer_reproduces_a_real_ivf_body() {
    let original = &clips().vp9_ivf;
    let width = u16::from_le_bytes([original[12], original[13]]);
    let height = u16::from_le_bytes([original[14], original[15]]);
    let den = u32::from_le_bytes(original[16..20].try_into().unwrap());
    let num = u32::from_le_bytes(original[20..24].try_into().unwrap());
    let mut writer = IvfWriter::new(width, height, num, den);
    for (ts, frame) in ivf_frames(original) {
        writer.write_frame(&frame, ts).unwrap();
    }
    let out = writer.finalize();
    assert_eq!(out[32..], original[32..]);
    assert_eq!(out[..8], original[..8]);
    assert_eq!(&out[8..12], b"AV01");
    assert_eq!(out[12..28], original[12..28]);
}

/// Differential: the NAL units in the MP4 samples are those of the Annex B stream of the same
/// encode, without the NAL units MP4 keeps in its sample entry (parameter sets; for HEVC also the
/// one prefix SEI).
#[test]
fn mp4_nal_units_match_the_annex_b_stream() {
    let c = clips();
    let avc = mp4::extract_avc_samples(&c.h264_mp4).unwrap();
    let raw = fixture("sample_h264.264");
    let expected: Vec<Vec<u8>> = annex_b_nals(&raw)
        .into_iter()
        .filter(|n| !matches!(n[0] & 0x1F, 7 | 8))
        .collect();
    assert_eq!(length_prefixed_nals(&avc), expected);

    let hevc = mp4::extract_hevc_samples(&c.hevc_mp4).unwrap();
    let raw = fixture("sample_hevc.265");
    let expected: Vec<Vec<u8>> = annex_b_nals(&raw)
        .into_iter()
        // VPS/SPS/PPS and the encoder's prefix SEI live in the hvcC arrays, not in the samples
        .filter(|n| !matches!((n[0] >> 1) & 0x3F, 32..=34 | 39))
        .collect();
    assert_eq!(length_prefixed_nals(&hevc), expected);
}

/// Differential: the Annex B stream muxed into TS comes back NAL for NAL, with each PES's PTS,
/// and grouped into access units it has the same bytes.
#[test]
fn ts_nal_units_match_the_annex_b_stream() {
    let raw = fixture("sample_h264.264");
    let nals = annex_b_nals(&raw);
    let data = &clips().h264_ts;
    assert!(ts::is_ts(data));
    assert_eq!(ts::extract_avc_samples(data).unwrap(), nals);
    assert!(ts::extract_hevc_samples(data).unwrap().is_empty());
    // one PES per NAL here, so one access unit per NAL
    let aus = ts::extract_avc_video_samples(data).unwrap();
    assert_eq!(aus.len(), nals.len());
    for (i, (au, nal)) in aus.iter().zip(&nals).enumerate() {
        assert_eq!(au.data, [&[0, 0, 0, 1][..], nal].concat());
        assert_eq!(au.pts, Some(i as u64 * 3000));
        assert_eq!(au.key_frame, nal[0] & 0x1F == 5);
    }
}

/// Contract: magic-byte detection names every real clip's container.
#[test]
fn real_clips_are_detected_by_their_magic_bytes() {
    use container::ContainerFormat::*;
    for (name, format) in [
        ("sample_h264.mp4", MP4),
        ("sample_hevc.mp4", MP4),
        ("sample_vp9.mkv", Matroska),
        ("sample_vp9.webm", Matroska),
        ("sample_vp9.ivf", IVF),
        ("sample_h264.264", AnnexB),
        ("sample_hevc.265", AnnexB),
    ] {
        let path = format!("{}/../../test_data/{name}", env!("CARGO_MANIFEST_DIR"));
        let path = std::path::Path::new(&path);
        assert_eq!(
            container::detect_from_magic_bytes(path).unwrap(),
            format,
            "{name}"
        );
        assert!(container::is_supported_format(path).unwrap(), "{name}");
    }
}

bitvue_test_alloc::install!();

/// An EBML element whose size is written as a `width`-byte VINT (`width` at least what the size
/// needs).
fn el_width(id: &[u8], payload: &[u8], width: usize) -> Vec<u8> {
    let mut v = id.to_vec();
    v.extend(ebml_vint(payload.len() as u64, width));
    v.extend_from_slice(payload);
    v
}

/// A one-track MKV whose every element size is written `widths[i]` bytes wide (cycled), with the
/// given frames as SimpleBlocks of one Cluster; widths of 0 mean "as narrow as possible".
fn mkv_with_size_widths(frames: &[Vec<u8>], widths: &[usize]) -> Vec<u8> {
    let mut next = 0usize;
    let mut el = |id: &[u8], payload: &[u8]| {
        let need = (1..=8)
            .find(|&w| (payload.len() as u64) < (1u64 << (7 * w)) - 1)
            .unwrap();
        let w = widths[next % widths.len()].max(need);
        next += 1;
        el_width(id, payload, w)
    };
    let entry = [el(&[0xD7], &[1]), el(&[0x83], &[1]), el(&[0x86], b"V_AV1")].concat();
    let entry = el(&[0xAE], &entry);
    let tracks = el(&TRACKS, &entry);
    let mut cluster_body = el(&[0xE7], &[0]);
    for (i, frame) in frames.iter().enumerate() {
        let mut block = vec![0x81];
        block.extend_from_slice(&(i as i16).to_be_bytes());
        block.push(if i == 0 { 0x80 } else { 0x00 });
        block.extend_from_slice(frame);
        cluster_body.extend(el(&[0xA3], &block));
    }
    let cluster = el(&CLUSTER, &cluster_body);
    let header = el(&EBML, &[]);
    let segment = el(&SEGMENT, &[tracks, cluster].concat());
    [header, segment].concat()
}

proptest! {
    #![proptest_config(config(64))]

    /// Metamorphic: an element size may be written in any VINT width from 1 to 8 bytes; how wide
    /// each one is changes no frame, timestamp or key frame.
    #[test]
    fn mkv_element_size_widths_do_not_change_the_frames(
        frames in prop::collection::vec(prop::collection::vec(any::<u8>(), 1..40), 1..6),
        widths in prop::collection::vec(1usize..=8, 1..12),
    ) {
        let narrow = mkv::parse_mkv(&mkv_with_size_widths(&frames, &[0])).unwrap();
        prop_assert_eq!(&narrow.samples, &frames);
        let wide = mkv::parse_mkv(&mkv_with_size_widths(&frames, &widths)).unwrap();
        prop_assert_eq!(&wide.samples, &narrow.samples);
        prop_assert_eq!(&wide.timestamps, &narrow.timestamps);
        prop_assert_eq!(&wide.key_frames, &narrow.key_frames);
        prop_assert_eq!(wide.codec_id.as_deref(), Some("V_AV1"));
    }

    /// Structured generator: samples grouped into chunks of random sizes, chunks placed in the file
    /// with random gaps and described by `stsc` runs; extraction gives back every sample in order.
    #[test]
    fn mp4_chunk_layouts_give_back_every_sample(
        samples in prop::collection::vec(prop::collection::vec(any::<u8>(), 1..30), 1..24),
        chunk_sizes in prop::collection::vec(1usize..5, 1..24),
        gaps in prop::collection::vec(0usize..20, 1..24),
    ) {
        // split the samples into chunks
        let mut chunks: Vec<&[Vec<u8>]> = Vec::new();
        let mut rest = &samples[..];
        let mut k = 0;
        while !rest.is_empty() {
            let n = chunk_sizes[k % chunk_sizes.len()].min(rest.len());
            chunks.push(&rest[..n]);
            rest = &rest[n..];
            k += 1;
        }
        // mdat: each chunk after a gap of filler bytes
        let ftyp = bx(b"ftyp", b"isom\0\0\0\0isomav01");
        let mut payload = Vec::new();
        let mut offsets = Vec::new();
        for (i, chunk) in chunks.iter().enumerate() {
            payload.extend(vec![0xEE; gaps[i % gaps.len()]]);
            offsets.push((ftyp.len() + 8 + payload.len()) as u32);
            payload.extend(chunk.concat());
        }
        // stsc: a run starts wherever the samples-per-chunk count changes
        let mut runs: Vec<(u32, u32)> = Vec::new();
        for (i, chunk) in chunks.iter().enumerate() {
            if runs.last().is_none_or(|&(_, per)| per != chunk.len() as u32) {
                runs.push((i as u32 + 1, chunk.len() as u32));
            }
        }
        let sizes: Vec<u32> = samples.iter().map(|s| s.len() as u32).collect();
        let moov = movie_with_stbl(&[stsd(b"av01"), stsz(&sizes), stco(&offsets), stsc(&runs)]);
        let file = [ftyp, bx(b"mdat", &payload), moov].concat();
        let got: Vec<Vec<u8>> = mp4::extract_av1_samples(&file)
            .unwrap()
            .into_iter()
            .map(|s| s.into_owned())
            .collect();
        prop_assert_eq!(got, samples);
    }
}
