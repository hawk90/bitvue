//! Golden digests of every public MP4 / Matroska / TS parser's full `Debug` output on every
//! container clip in `test_data/` (plus a synthesized fragmented MP4 and an AV1 MP4), whole, cut
//! at several lengths and with single bytes flipped — so errors are pinned as well as samples,
//! offsets, sizes, timestamps and key frames. Every parser runs on every input, which also pins
//! how each one rejects the other containers.
//!
//! One line per (input, function) in `tests/golden/container_outputs.txt`: FNV-1a 64 digest and
//! length of the result's `Debug` text over all variants of the input. Regenerate after an intended output change
//! with `BITVUE_BLESS_GOLDEN=1 cargo test -p bitvue-formats --test container_golden_test`.

mod common;

use bitvue_formats::{mkv, mp4, ts};
use common::*;
use std::fmt::{self, Write as _};
use std::io::Cursor;

const GOLDEN: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/golden/container_outputs.txt"
);

/// Every committed container clip in `test_data/`.
const CLIPS: &[&str] = &[
    "sample_h264.mp4",
    "sample_hevc.mp4",
    "sample_vp9.mkv",
    "sample_vp9.webm",
    "mkv_h264_laced.mkv",
    "mkv_h264_laced_no_default_duration.mkv",
    "mkv_h264_laced_30000_1001.mkv",
    "av1_svtav1_64x64.ts",
    "ts_h264_hevc_two_programs.ts",
];

/// FNV-1a 64 over whatever is written, plus the length, without holding the string.
struct Digest {
    hash: u64,
    len: usize,
}

impl fmt::Write for Digest {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for &b in s.as_bytes() {
            self.hash ^= b as u64;
            self.hash = self.hash.wrapping_mul(0x0000_0100_0000_01B3);
        }
        self.len += s.len();
        Ok(())
    }
}

impl Digest {
    fn new() -> Self {
        Digest {
            hash: 0xCBF2_9CE4_8422_2325,
            len: 0,
        }
    }
}

/// Top-level boxes as `BoxHeader::parse` walks them (stops at the first error).
fn box_walk(data: &[u8]) -> Vec<String> {
    let mut cursor = Cursor::new(data);
    let mut out = Vec::new();
    while (cursor.position() as usize) < data.len() && out.len() < 64 {
        match mp4::BoxHeader::parse(&mut cursor) {
            Ok(h) => {
                out.push(format!("{h:?} {} {}", h.box_type_str(), h.data_size()));
                let Some(next) = (h.data_offset - h.header_size).checked_add(h.size) else {
                    break;
                };
                cursor.set_position(next);
            }
            Err(e) => {
                out.push(format!("Err({e:?})"));
                break;
            }
        }
    }
    out
}

/// Every public parser on `data`, each result handed to `line` with the function's name.
fn run_all(data: &[u8], line: &mut dyn FnMut(&'static str, &dyn fmt::Debug)) {
    line("mp4::parse_mp4", &mp4::parse_mp4(data));
    line("mp4::extract_av1", &mp4::extract_av1_samples(data));
    line("mp4::extract_avc", &mp4::extract_avc_samples(data));
    line("mp4::extract_hevc", &mp4::extract_hevc_samples(data));
    line("mp4::box_walk", &box_walk(data));
    line("mkv::parse_mkv", &mkv::parse_mkv(data));
    line("mkv::extract_av1", &mkv::extract_av1_samples(data));
    line("mkv::extract_avc", &mkv::extract_avc_samples(data));
    line("mkv::extract_hevc", &mkv::extract_hevc_samples(data));
    line("ts::is_ts", &ts::is_ts(data));
    line("ts::parse_ts", &ts::parse_ts(data));
    line("ts::extract_av1", &ts::extract_av1_samples(data));
    line("ts::extract_avc", &ts::extract_avc_samples(data));
    line("ts::extract_hevc", &ts::extract_hevc_samples(data));
    line("ts::extract_avc_vs", &ts::extract_avc_video_samples(data));
    line("ts::extract_hevc_vs", &ts::extract_hevc_video_samples(data));
}

/// Cut lengths and flipped-byte offsets: inside the first headers, then spread over the file.
fn variants(data: &[u8]) -> Vec<(String, Vec<u8>)> {
    let n = data.len();
    let mut out = vec![("full".to_string(), data.to_vec())];
    let mut cuts = vec![
        1,
        7,
        8,
        16,
        40,
        100,
        189,
        376,
        n / 4,
        n / 2,
        3 * n / 4,
        n - 1,
    ];
    cuts.sort_unstable();
    cuts.dedup();
    for k in cuts.into_iter().filter(|&k| k > 0 && k < n) {
        out.push((format!("cut@{k}"), data[..k].to_vec()));
    }
    let mut flips = vec![
        0,
        3,
        4,
        11,
        24,
        37,
        60,
        150,
        200,
        300,
        500,
        1000,
        n / 3,
        n / 2,
    ];
    flips.sort_unstable();
    flips.dedup();
    for k in flips.into_iter().filter(|&k| k < n) {
        let mut d = data.to_vec();
        d[k] ^= 0xFF;
        out.push((format!("flip@{k}"), d));
    }
    out
}

/// A fragmented MP4: `moov` with an empty sample table and `mvex/trex` defaults, then two
/// fragments — one leaning on the `trex` defaults, one with every `tfhd`/`trun` field present —
/// and an audio-track fragment that must be skipped.
fn fragmented_mp4() -> Vec<u8> {
    let ftyp = bx(b"ftyp", b"iso6\0\0\0\0iso6cmfc");
    let tkhd = full(
        b"tkhd",
        0,
        &[0u8; 8]
            .iter()
            .chain(&be32(&[1, 0]))
            .copied()
            .collect::<Vec<_>>(),
    );
    let mdhd = full(b"mdhd", 0, &be32(&[0, 0, 90_000, 0, 0]));
    let hdlr = full(
        b"hdlr",
        0,
        &[be32(&[0]), b"vide".to_vec(), be32(&[0, 0, 0]), vec![0]].concat(),
    );
    let stbl = bx(
        b"stbl",
        &[
            stsd(b"avc1"),
            full(b"stts", 0, &be32(&[0])),
            full(b"stsc", 0, &be32(&[0])),
            stsz(&[]),
            stco(&[]),
        ]
        .concat(),
    );
    let mdia = bx(b"mdia", &[mdhd, hdlr, bx(b"minf", &stbl)].concat());
    let trak = bx(b"trak", &[tkhd, mdia].concat());
    let trex = full(b"trex", 0, &be32(&[1, 1, 3000, 5, 0x0001_0000]));
    let moov = bx(b"moov", &[trak, bx(b"mvex", &trex)].concat());

    // Fragment 1: tfhd with no optional fields (trex defaults), trun with data_offset only.
    let frag1 = |mdat_payload_at: u32| {
        let tfhd = bx(b"tfhd", &be32(&[0x0002_0000, 1]));
        let tfdt = full(b"tfdt", 0, &be32(&[0]));
        let trun = bx(b"trun", &be32(&[0x0000_0001, 3, mdat_payload_at]));
        bx(
            b"moof",
            &[
                full(b"mfhd", 0, &be32(&[1])),
                bx(b"traf", &[tfhd, tfdt, trun].concat()),
            ]
            .concat(),
        )
    };
    let probe = frag1(0);
    let moof1 = frag1(probe.len() as u32 + 8);
    let mdat1 = bx(b"mdat", &[1u8; 15]);

    // Fragment 2: audio traf first (skipped), then tfhd with base offset + every default,
    // tfdt v1, trun with first_sample_flags and per-sample duration/size/flags/cto.
    let audio = bx(b"traf", &bx(b"tfhd", &be32(&[0, 2])));
    let frag2 = |base: u64| {
        let mut tfhd = be32(&[0x0000_003B, 1]);
        tfhd.extend_from_slice(&base.to_be_bytes());
        tfhd.extend_from_slice(&be32(&[1, 2000, 7, 0x0001_0000]));
        let tfdt = bx(
            b"tfdt",
            &[vec![1, 0, 0, 0], 20_000u64.to_be_bytes().to_vec()].concat(),
        );
        let mut trun = be32(&[0x0000_0F05, 2, 0, 0]);
        trun.extend_from_slice(&be32(&[1500, 4, 0, (-3000i32) as u32]));
        trun.extend_from_slice(&be32(&[2500, 6, 0x0001_0000, 6000]));
        let trun2 = bx(b"trun", &be32(&[0, 1]));
        let traf = bx(
            b"traf",
            &[bx(b"tfhd", &tfhd), tfdt, bx(b"trun", &trun), trun2].concat(),
        );
        bx(
            b"moof",
            &[full(b"mfhd", 0, &be32(&[2])), audio.clone(), traf].concat(),
        )
    };
    let before = [&ftyp[..], &moov, &moof1, &mdat1].concat();
    let moof2 = frag2(0);
    let base = (before.len() + moof2.len() + 8) as u64;
    let moof2 = frag2(base);
    let mdat2 = bx(b"mdat", &[2u8; 17]);
    [before, moof2, mdat2].concat()
}

/// A non-fragmented MP4 whose six samples sit in three chunks with gaps between them: `stsc` with
/// three runs (2, 1, 3 samples per chunk), `co64`, two `stts` entries, a version-1 `ctts` with a
/// negative offset, and `stss`.
fn multichunk_mp4(frames: &[&[u8]]) -> Vec<u8> {
    let ftyp = bx(b"ftyp", b"isom\0\0\0\0isomav01");
    let mut payload = Vec::new();
    let mut chunk_offsets = Vec::new();
    let mdat_data_at = (ftyp.len() + 8) as u64;
    for (gap, chunk) in [(3, &frames[0..2]), (5, &frames[2..3]), (2, &frames[3..6])] {
        payload.extend(std::iter::repeat_n(0xEE, gap));
        chunk_offsets.push(mdat_data_at + payload.len() as u64);
        payload.extend_from_slice(&chunk.concat());
    }
    let mdat = bx(b"mdat", &payload);
    let sizes: Vec<u32> = frames[..6].iter().map(|f| f.len() as u32).collect();
    let mut co64 = be32(&[chunk_offsets.len() as u32]);
    for o in &chunk_offsets {
        co64.extend_from_slice(&o.to_be_bytes());
    }
    let moov = movie_with_stbl(&[
        stsd(b"av01"),
        stsz(&sizes),
        full(b"co64", 0, &co64),
        stsc(&[(1, 2), (2, 1), (3, 3)]),
        full(b"stts", 0, &be32(&[2, 2, 1000, 4, 2000])),
        full(b"ctts", 1, &be32(&[2, 3, 500, 3, (-100i32) as u32])),
        full(b"stss", 0, &be32(&[2, 1, 4])),
    ]);
    [ftyp, mdat, moov].concat()
}

fn inputs() -> Vec<(String, Vec<u8>)> {
    let mut out: Vec<(String, Vec<u8>)> =
        CLIPS.iter().map(|&c| (c.to_string(), fixture(c))).collect();
    out.push(("synthetic_fmp4".into(), fragmented_mp4()));
    let frames = ivf_frames(&fixture("av1_test.ivf"));
    let frames: Vec<&[u8]> = frames.iter().map(|(_, f)| f.as_slice()).collect();
    out.push(("synthetic_av1_test.mp4".into(), av1_mp4(&frames)));
    out.push(("synthetic_multichunk.mp4".into(), multichunk_mp4(&frames)));
    out
}

/// One line per (input, function): the digest of `"<variant> <Debug of the result>\n"` over all
/// variants of the input in order.
fn actual_lines() -> Vec<String> {
    let mut lines = Vec::new();
    for (name, data) in inputs() {
        let mut digests: Vec<(&'static str, Digest)> = Vec::new();
        for (variant, bytes) in variants(&data) {
            run_all(&bytes, &mut |f, value| {
                let at = match digests.iter().position(|(g, _)| *g == f) {
                    Some(at) => at,
                    None => {
                        digests.push((f, Digest::new()));
                        digests.len() - 1
                    }
                };
                writeln!(digests[at].1, "{variant} {value:?}").unwrap();
            });
        }
        for (f, d) in digests {
            lines.push(format!("{name} {f} {:016x} {}", d.hash, d.len));
        }
    }
    lines
}

#[test]
fn every_parser_output_on_every_container_clip_matches_the_golden_digests() {
    let actual = actual_lines();
    if std::env::var_os("BITVUE_BLESS_GOLDEN").is_some() {
        std::fs::create_dir_all(std::path::Path::new(GOLDEN).parent().unwrap()).unwrap();
        std::fs::write(GOLDEN, actual.join("\n") + "\n").unwrap();
        return;
    }
    let expected = std::fs::read_to_string(GOLDEN).expect("golden file (bless it first)");
    let expected: Vec<&str> = expected.lines().collect();
    let diffs: Vec<String> = actual
        .iter()
        .zip(&expected)
        .filter(|(a, e)| a.as_str() != **e)
        .map(|(a, e)| format!("  expected {e}\n  actual   {a}"))
        .collect();
    assert!(
        diffs.is_empty() && actual.len() == expected.len(),
        "{} of {} golden lines differ ({} actual, {} expected):\n{}",
        diffs.len(),
        expected.len(),
        actual.len(),
        expected.len(),
        diffs
            .iter()
            .take(40)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}

#[test]
fn the_synthetic_fragmented_mp4_reads_both_fragments() {
    let file = fragmented_mp4();
    let info = mp4::parse_mp4(&file).unwrap();
    assert_eq!(info.codec.as_deref(), Some("avc1"));
    assert_eq!(info.sample_sizes, [5, 5, 5, 4, 6, 7]);
    assert_eq!(info.timestamps, [0, 3000, 6000, 20_000, 21_500, 24_000]);
    assert_eq!(
        info.presentation_timestamps,
        [0, 3000, 6000, 17_000, 27_500, 24_000]
    );
    assert_eq!(info.key_frames, [4]);
    let samples = mp4::extract_avc_samples(&file).unwrap();
    assert_eq!(samples.len(), 6);
    assert!(samples[..3].iter().all(|s| s.iter().all(|&b| b == 1)));
    assert!(samples[3..].iter().all(|s| s.iter().all(|&b| b == 2)));
}

#[test]
fn the_synthetic_multichunk_mp4_reads_every_chunk() {
    let frames = ivf_frames(&fixture("av1_test.ivf"));
    let frames: Vec<&[u8]> = frames.iter().map(|(_, f)| f.as_slice()).collect();
    let file = multichunk_mp4(&frames);
    let info = mp4::parse_mp4(&file).unwrap();
    assert_eq!(info.timestamps, [0, 1000, 2000, 4000, 6000, 8000]);
    assert_eq!(
        info.presentation_timestamps,
        [500, 1500, 2500, 3900, 5900, 7900]
    );
    assert_eq!(info.key_frames, [1, 4]);
    let samples = mp4::extract_av1_samples(&file).unwrap();
    assert_eq!(samples.len(), 6);
    for (sample, frame) in samples.iter().zip(&frames) {
        assert_eq!(&sample[..], *frame);
    }
}

bitvue_test_alloc::install!();
