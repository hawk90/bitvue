//! VC-3 / DNxHD / DNxHR frame headers against FFmpeg 9.1 (#905).
//!
//! Real clips: FFmpeg `dnxhd` (DNxHR LB 8-bit 4:2:2, HQX 10-bit 4:2:2 at an odd 264x136, 444
//! 10-bit 4:4:4; commands in `test_data/README.md`). FFmpeg's encoder refuses anything below
//! 256x120 and DNxHD (fixed-size CIDs) frames are 188 KB and up, so DNxHD and DNxHR headers longer
//! than 0x280 are hand-built from the layout FFmpeg's `dnxhddec.c` reads (SMPTE ST 2019-1):
//!
//! | bytes | field |
//! |---|---|
//! | 0-4 | header prefix: 00 00 02 80 01 (DNxHD), 00 00 02 80 02 (DNxHD 4:4:4), 00 00 hh hh 03 (DNxHR, hhhh = header size 0x280..=0x2170, multiple of 4) |
//! | 5 | bit 1 interlaced, bit 0 field |
//! | 0x18-0x19 | ALPF, lines per field (height) |
//! | 0x1a-0x1b | SPL, samples per line (width) |
//! | 0x21 | bits 7-5: bit depth 1 = 8, 2 = 10, 3 = 12 |
//! | 0x28-0x2b | compression ID (CID) |
//! | 0x2c | bit 6: 4:4:4, bits 2-1: CLV, bit 0: RGB |
//! | 0x16c-0x16d | MB rows (mb_height) |
//!
//! The per-clip oracle is `ffprobe -show_entries stream=width,height,pix_fmt,profile,
//! bits_per_raw_sample:packet=pos,size`. The parser reads none of these fields where FFmpeg does
//! (#1004); those tests are ignored. What does hold today is pinned below: bounds, magic,
//! truncation, the property that arbitrary input never panics.

bitvue_test_alloc::install!();

use bitvue_vc3::{
    extract_mb_grid, extract_vc3_frames, parse_frame_header, scan_segments, CompId, Vc3Error,
    Vc3Frame, DNXHD_MAGIC,
};
use proptest::prelude::*;

struct Clip {
    name: &'static str,
    data: &'static [u8],
    /// ffprobe packet (pos, size).
    packets: &'static [(usize, u32)],
    width: u32,
    height: u32,
    bits: u8,
    chroma: u16,
    cid: u32,
    profile: &'static str,
    mb_rows: u32,
}

const CLIPS: [Clip; 3] = [
    Clip {
        name: "vc3_dnxhr_lb_256x120",
        data: include_bytes!("../../../test_data/vc3_dnxhr_lb_256x120.dnxhd"),
        packets: &[(0, 8192), (8192, 8192)],
        width: 256,
        height: 120,
        bits: 8,
        chroma: 422,
        cid: 1274,
        profile: "DNxHR LB",
        mb_rows: 8,
    },
    Clip {
        name: "vc3_dnxhr_hqx_264x136_10bit",
        data: include_bytes!("../../../test_data/vc3_dnxhr_hqx_264x136_10bit.dnxhd"),
        packets: &[(0, 16384), (16384, 16384)],
        width: 264,
        height: 136,
        bits: 10,
        chroma: 422,
        cid: 1271,
        profile: "DNxHR HQX",
        mb_rows: 9,
    },
    Clip {
        name: "vc3_dnxhr_444_256x120",
        data: include_bytes!("../../../test_data/vc3_dnxhr_444_256x120.dnxhd"),
        packets: &[(0, 28672)],
        width: 256,
        height: 120,
        bits: 10,
        chroma: 444,
        cid: 1270,
        profile: "DNxHR 444",
        mb_rows: 8,
    },
];

/// A 640-byte header with the given prefix, height, width, bit-depth code, CID, byte 0x2c and
/// MB rows, laid out as in the module table.
fn header(prefix: [u8; 5], h: u16, w: u16, depth: u8, cid: u32, b2c: u8, rows: u16) -> Vec<u8> {
    let mut d = vec![0u8; 640];
    d[..5].copy_from_slice(&prefix);
    d[0x18..0x1a].copy_from_slice(&h.to_be_bytes());
    d[0x1a..0x1c].copy_from_slice(&w.to_be_bytes());
    d[0x21] = depth << 5;
    d[0x28..0x2c].copy_from_slice(&cid.to_be_bytes());
    d[0x2c] = b2c;
    d[0x16c..0x16e].copy_from_slice(&rows.to_be_bytes());
    d
}

const DNXHD: [u8; 5] = [0, 0, 2, 0x80, 1];
const DNXHD_444: [u8; 5] = [0, 0, 2, 0x80, 2];
/// DNxHR with an 0x310-byte header (mb_height > 68).
const DNXHR_310: [u8; 5] = [0, 0, 3, 0x10, 3];

// ── FFmpeg oracle (fails today: #1004) ────────────────────────────────────────

#[test]
#[ignore = "#1004"]
fn real_clip_headers_match_ffprobe() {
    for c in &CLIPS {
        let h = parse_frame_header(c.data, 0).unwrap();
        assert_eq!((h.width, h.height), (c.width, c.height), "{}", c.name);
        assert_eq!(
            (h.bits_per_component, h.chroma_sampling),
            (c.bits, c.chroma),
            "{}",
            c.name
        );
        assert_eq!(h.comp_id, CompId::from_u32(c.cid), "{}", c.name);
        assert_eq!(h.comp_id.name(), c.profile, "{}", c.name);
        assert!(h.comp_id.is_dnxhr(), "{}", c.name);
        assert_eq!(h.mb_rows, c.mb_rows, "{}", c.name);
        assert_eq!(h.mb_cols, c.width.div_ceil(16), "{}", c.name);
    }
}

#[test]
#[ignore = "#1004"]
fn real_clip_frames_are_ffprobe_packets() {
    for c in &CLIPS {
        let got: Vec<(usize, u32)> = scan_segments(c.data)
            .iter()
            .map(|h| (h.offset, h.frame_size))
            .collect();
        assert_eq!(got, c.packets, "{}", c.name);
    }
}

#[test]
#[ignore = "#1004"]
fn hand_built_dnxhd_and_long_dnxhr_headers() {
    // DNxHD 1080p CID 1253 (36 Mbit/s class, 8-bit), DNxHD 4:4:4 CID 1256 (10-bit RGB), and a
    // DNxHR HQ header of 0x310 bytes (mb_height 69 > 68).
    let cases = [
        (
            header(DNXHD, 1080, 1920, 1, 1253, 0, 68),
            1920,
            1080,
            8,
            422,
            false,
        ),
        (
            header(DNXHD_444, 1080, 1920, 2, 1256, 0x41, 68),
            1920,
            1080,
            10,
            444,
            false,
        ),
        (
            header(DNXHR_310, 1104, 256, 1, 1272, 0, 69),
            256,
            1104,
            8,
            422,
            true,
        ),
    ];
    for (d, w, h, bits, chroma, hr) in cases {
        let got = parse_frame_header(&d, 0).unwrap();
        assert_eq!((got.width, got.height), (w, h));
        assert_eq!(
            (got.bits_per_component, got.chroma_sampling),
            (bits, chroma)
        );
        assert_eq!(got.comp_id.is_dnxhr(), hr);
    }
}

#[test]
#[ignore = "#1004"]
fn compression_ids_follow_ffmpeg_cid_table() {
    // dnxhddata.c: 1235/1237/1238/1241/1242/1243/1253 are 1920x1080 DNxHD, 1250-1252 1280x720,
    // 1244/1259/1260 1440x1080, 1256 1920x1080 4:4:4, 1258 960x720; 1270-1274 are DNxHR
    // 444/HQX/HQ/SQ/LB (dnxhddec.c dnxhd_get_profile).
    for cid in [1270, 1271, 1272, 1273, 1274] {
        assert!(CompId::from_u32(cid).is_dnxhr(), "{cid}");
    }
    for cid in [
        1235, 1237, 1238, 1241, 1242, 1243, 1244, 1250, 1251, 1252, 1253, 1256, 1258, 1259, 1260,
    ] {
        assert!(!CompId::from_u32(cid).is_dnxhr(), "{cid}");
    }
    assert_eq!(CompId::from_u32(1274).name(), "DNxHR LB");
    assert_eq!(CompId::from_u32(1270).name(), "DNxHR 444");
}

#[test]
#[ignore = "#1004"]
fn offset_near_usize_max_is_an_error_not_an_overflow() {
    assert!(matches!(
        parse_frame_header(&[0; 640], usize::MAX - 10),
        Err(Vc3Error::UnexpectedEof(_))
    ));
}

// ── What holds today ─────────────────────────────────────────────────────────

#[test]
fn real_clips_start_with_a_header() {
    for c in &CLIPS {
        let h = parse_frame_header(c.data, 0).unwrap();
        assert_eq!(h.offset, 0, "{}", c.name);
        assert_eq!(c.data[..4], DNXHD_MAGIC, "{}", c.name);
        // The first frame is found; mb_cols / mb_rows / bits_per_mb are consistent with the
        // fields the parser did read.
        let first = &scan_segments(c.data)[0];
        assert_eq!(first.offset, 0);
        assert_eq!(first.mb_cols, first.width.div_ceil(16));
        assert_eq!(first.mb_rows, first.height.div_ceil(16));
        let n = u64::from((first.mb_cols * first.mb_rows).max(1));
        assert_eq!(
            u64::from(first.bits_per_mb),
            u64::from(first.frame_size) * 8 / n
        );
    }
}

#[test]
fn header_bounds_and_magic() {
    let d = header(DNXHD, 16, 16, 1, 1253, 0, 1);
    // 640 bytes are needed from the offset on.
    assert!(matches!(
        parse_frame_header(&d[..639], 0),
        Err(Vc3Error::UnexpectedEof(0))
    ));
    assert!(parse_frame_header(&d, 0).is_ok());
    assert!(matches!(
        parse_frame_header(&d, 1),
        Err(Vc3Error::UnexpectedEof(1))
    ));
    let mut shifted = vec![0xAA; 7];
    shifted.extend(&d);
    assert_eq!(parse_frame_header(&shifted, 7).unwrap().offset, 7);
    assert!(matches!(
        parse_frame_header(&shifted, 6),
        Err(Vc3Error::InvalidMagic(6))
    ));
    // Every single-byte change of the 4-byte magic is rejected.
    for i in 0..4 {
        for v in [0x00u8, 0x01, 0x03, 0x7F, 0x81, 0xFF] {
            let mut m = d.clone();
            if m[i] == v {
                continue;
            }
            m[i] = v;
            assert!(
                matches!(parse_frame_header(&m, 0), Err(Vc3Error::InvalidMagic(0))),
                "byte {i} = {v:#x}"
            );
        }
    }
    // Error messages carry the offset.
    assert_eq!(
        Vc3Error::InvalidMagic(0x10).to_string(),
        "invalid DNxHD header magic at offset 0x10"
    );
    assert_eq!(
        Vc3Error::UnexpectedEof(3).to_string(),
        "unexpected end of data at offset 3"
    );
    assert_eq!(
        Vc3Error::UnsupportedCompId(9).to_string(),
        "unsupported compression ID 9"
    );
    assert_eq!(Vc3Error::Data("x").to_string(), "data error: x");
}

#[test]
fn scan_steps_past_small_or_zero_frame_sizes() {
    // A header whose frame-size bytes (4..8) read 0 or <= 640 advances by 640, so two headers
    // 640 bytes apart are both found; magic one byte after a header start is found by the
    // byte-wise scan.
    let mut d = header([0, 0, 2, 0x80, 0], 16, 16, 1, 1253, 0, 1);
    d.extend(header([0, 0, 2, 0x80, 0], 32, 32, 1, 1253, 0, 2));
    let got = scan_segments(&d);
    assert_eq!(got.iter().map(|h| h.offset).collect::<Vec<_>>(), [0, 640]);
    assert!(got.iter().all(|h| h.frame_size == 0 && h.bits_per_mb == 0));
    let mut d2 = vec![0u8; 3];
    d2.extend(header([0, 0, 2, 0x80, 0], 16, 16, 1, 1253, 0, 1));
    assert_eq!(scan_segments(&d2)[0].offset, 3);
    // 639 bytes after the magic: not a header.
    assert!(scan_segments(&d2[..642]).is_empty());
}

#[test]
fn comp_id_variants_round_trip_and_name_themselves() {
    // Which raw CID maps to which variant is #1004; here: every variant survives from_u32 of its
    // own raw value, names are distinct, and is_dnxhr agrees with the name.
    let variants = [
        CompId::Dnxhd1080p220,
        CompId::Dnxhd1080p145,
        CompId::Dnxhd1080p36,
        CompId::DnxhrLb,
        CompId::DnxhrSq,
        CompId::DnxhrHq,
        CompId::DnxhrHqx,
        CompId::Dnxhr444,
    ];
    let mut names = std::collections::HashSet::new();
    for v in variants {
        let raw = (0..2000)
            .find(|&r| CompId::from_u32(r) == v)
            .expect("raw value");
        assert!((1235..=1274).contains(&raw), "{v:?} {raw}");
        assert!(names.insert(v.name()), "{v:?}");
        assert_eq!(v.is_dnxhr(), v.name().starts_with("DNxHR"), "{v:?}");
    }
    for raw in [0, 1234, 1236, 1239, 1261, u32::MAX] {
        assert_eq!(CompId::from_u32(raw), CompId::Other(raw));
        assert_eq!(CompId::from_u32(raw).name(), "DNxHD/HR (other)");
        assert!(!CompId::from_u32(raw).is_dnxhr());
    }
}

#[test]
fn extract_frames_limit_and_records() {
    let c = &CLIPS[0];
    let all = extract_vc3_frames(c.data, 0).unwrap();
    assert_eq!(all.parse_errors, 0);
    assert!(!all.frames.is_empty());
    let f = &all.frames[0];
    let h = parse_frame_header(c.data, 0).unwrap();
    assert_eq!(f.frame_index, 0);
    assert_eq!((f.width, f.height, f.offset), (h.width, h.height, 0));
    assert_eq!(f.comp_id, h.comp_id.name());
    assert_eq!(f.is_dnxhr, h.comp_id.is_dnxhr());
    assert_eq!(
        f.frame_type_str(),
        if f.is_dnxhr { "DNxHR" } else { "DNxHD" }
    );
    let mut g = f.clone();
    g.is_dnxhr = !f.is_dnxhr;
    assert_ne!(g.frame_type_str(), f.frame_type_str());
    // limit 1 keeps one frame; limit 0 is unlimited.
    let mut two = header([0, 0, 2, 0x80, 0], 16, 16, 1, 1253, 0, 1);
    two.extend(header([0, 0, 2, 0x80, 0], 16, 16, 1, 1253, 0, 1));
    assert_eq!(extract_vc3_frames(&two, 0).unwrap().frames.len(), 2);
    let one = extract_vc3_frames(&two, 1).unwrap().frames;
    assert_eq!(one.len(), 1);
    assert_eq!(extract_vc3_frames(&two, 5).unwrap().frames.len(), 2);
    assert_eq!(
        extract_vc3_frames(&two, 0).unwrap().frames[1].frame_index,
        1
    );
    assert!(extract_vc3_frames(&[], 0).unwrap().frames.is_empty());
}

fn frame(cols: u32, rows: u32, bits: u32) -> Vc3Frame {
    Vc3Frame {
        frame_index: 0,
        comp_id: String::new(),
        is_dnxhr: true,
        width: cols * 16,
        height: rows * 16,
        bits_per_component: 8,
        chroma_sampling: 422,
        frame_size: 0,
        mb_cols: cols,
        mb_rows: rows,
        bits_per_mb: bits,
        offset: 0,
    }
}

#[test]
fn mb_grid_shape() {
    assert!(extract_mb_grid(&frame(0, 4, 1)).is_none());
    assert!(extract_mb_grid(&frame(4, 0, 1)).is_none());
    let g = extract_mb_grid(&frame(1, 1, 7)).unwrap();
    assert_eq!((g.cols, g.rows, g.bits), (1, 1, vec![7]));
    let g = extract_mb_grid(&frame(17, 9, 123)).unwrap();
    assert_eq!((g.cols, g.rows, g.bits.len()), (17, 9, 153));
    assert!(g.bits.iter().all(|&b| b == 123));
    // The largest grid a 16-bit width / height gives: 4096 x 4096 macroblocks.
    let g = extract_mb_grid(&frame(4096, 4096, 1)).unwrap();
    assert_eq!(g.bits.len(), 1 << 24);
}

#[test]
fn every_prefix_of_every_clip_parses_a_prefix() {
    for c in &CLIPS {
        let full = scan_segments(c.data);
        // Prefixes of the first 2 KB byte by byte (the header is 640 bytes), then every 64 bytes.
        let lens = (0..2048).chain((2048..=c.data.len()).step_by(64));
        for k in lens {
            let got = scan_segments(&c.data[..k]);
            assert!(got.len() <= full.len(), "{} prefix {k}", c.name);
            for (a, b) in got.iter().zip(&full) {
                assert_eq!(a.offset, b.offset, "{} prefix {k}", c.name);
            }
            assert_eq!(got.is_empty(), k < 640, "{} prefix {k}", c.name);
            let r = extract_vc3_frames(&c.data[..k], 0).unwrap();
            assert_eq!(r.frames.len(), got.len());
        }
    }
}

proptest! {
    #[test]
    fn arbitrary_bytes_never_panic(data in proptest::collection::vec(any::<u8>(), 0..2048), off in 0usize..2048) {
        let _ = parse_frame_header(&data, off);
        for h in scan_segments(&data) {
            prop_assert!(h.offset + 640 <= data.len());
            prop_assert_eq!(&data[h.offset..h.offset + 4], &DNXHD_MAGIC);
        }
        let _ = extract_vc3_frames(&data, 0);
    }

    #[test]
    fn any_header_after_the_magic_parses_consistently(body in proptest::collection::vec(any::<u8>(), 636)) {
        let mut d = DNXHD_MAGIC.to_vec();
        d.extend(&body);
        let h = parse_frame_header(&d, 0).unwrap();
        prop_assert_eq!(h.mb_cols, h.width.div_ceil(16));
        prop_assert_eq!(h.mb_rows, h.height.div_ceil(16));
        prop_assert!([8, 10, 12].contains(&h.bits_per_component));
        prop_assert!([420, 422, 444].contains(&h.chroma_sampling));
        let f = &extract_vc3_frames(&d, 0).unwrap().frames[0];
        prop_assert_eq!((f.mb_cols, f.mb_rows), (h.mb_cols, h.mb_rows));
        // Grids up to 2^16 cells (a 16-bit width and height can ask for 2^24).
        let cells = u64::from(h.mb_cols) * u64::from(h.mb_rows);
        if cells <= 1 << 16 {
            let g = extract_mb_grid(f);
            prop_assert_eq!(g.as_ref().map(|g| g.bits.len() as u64), (cells > 0).then_some(cells));
        }
    }
}
