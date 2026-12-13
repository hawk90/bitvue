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
//! bits_per_raw_sample:packet=pos,size`; the frame size comes from the CID table
//! (`dnxhddata.c`, `dnxhd_parser.c`), not the header (#1004). Also: bounds, prefixes,
//! truncation, and properties against an independent model of the header checks.

bitvue_test_alloc::install!();

use bitvue_vc3::{
    cid_entry, extract_mb_grid, extract_vc3_frames, parse_frame_header, parse_header_prefix,
    scan_segments, CompId, HeaderPrefix, Vc3Error, Vc3Frame, CID_TABLE,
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

const CLIPS: [Clip; 5] = [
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
    Clip {
        name: "vc3_dnxhr_sq_384x208",
        data: include_bytes!("../../../test_data/vc3_dnxhr_sq_384x208.dnxhd"),
        packets: &[(0, 24576)],
        width: 384,
        height: 208,
        bits: 8,
        chroma: 422,
        cid: 1273,
        profile: "DNxHR SQ",
        mb_rows: 13,
    },
    Clip {
        // 69 MB rows: header 0x170 + 69 * 4 = 0x284 bytes, prefix 00 00 02 84 03.
        name: "vc3_dnxhr_lb_256x1104",
        data: include_bytes!("../../../test_data/vc3_dnxhr_lb_256x1104.dnxhd"),
        packets: &[(0, 24576)],
        width: 256,
        height: 1104,
        bits: 8,
        chroma: 422,
        cid: 1274,
        profile: "DNxHR LB",
        mb_rows: 69,
    },
];

/// A header with the given prefix, height, width, bit-depth code, CID, byte 0x2c and MB rows,
/// laid out as in the module table: 640 bytes, or the size a DNxHR prefix gives.
fn header(prefix: [u8; 5], h: u16, w: u16, depth: u8, cid: u32, b2c: u8, rows: u16) -> Vec<u8> {
    let hr_size = if prefix[4] == 3 {
        u16::from_be_bytes([prefix[2], prefix[3]]) as usize
    } else {
        0
    };
    let mut d = vec![0u8; hr_size.max(640)];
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

// ── FFmpeg oracle (#1004) ─────────────────────────────────────────────────────

#[test]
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
        assert!(!h.interlaced, "{}", c.name);
        let header_size = if c.mb_rows > 68 {
            0x170 + 4 * c.mb_rows
        } else {
            0x280
        };
        assert_eq!(h.header_size, header_size, "{}", c.name);
        assert_eq!(
            h.prefix,
            HeaderPrefix::Dnxhr {
                header_size: header_size as u16
            },
            "{}",
            c.name
        );
        // 0x2c bit 0: FFmpeg's DNxHR 444 encoder marks RGB (it decodes as GBR when ACF is 0).
        assert_eq!(h.rgb, c.cid == 1270, "{}", c.name);
    }
}

#[test]
fn real_clip_frames_are_ffprobe_packets() {
    for c in &CLIPS {
        let got: Vec<(usize, u32)> = scan_segments(c.data)
            .iter()
            .map(|h| (h.offset, h.frame_size))
            .collect();
        assert_eq!(got, c.packets, "{}", c.name);
        let f = extract_vc3_frames(c.data, 0).unwrap().frames;
        let got: Vec<(usize, u32)> = f.iter().map(|f| (f.offset, f.frame_size)).collect();
        assert_eq!(got, c.packets, "{}", c.name);
    }
}

#[test]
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
    // Every row: the CID maps back to itself, DNxHR rows have a packet scale and no fixed size,
    // DNxHD rows the reverse; the five DNxHR names are the FFmpeg profile names.
    for e in &CID_TABLE {
        let c = CompId::from_u32(e.cid);
        assert_eq!(c.cid(), e.cid);
        assert_eq!(c.entry(), Some(e));
        assert_eq!(cid_entry(e.cid), Some(e));
        assert_eq!(c.is_dnxhr(), e.packet_scale.is_some(), "{}", e.cid);
        assert_eq!(c.is_dnxhr(), e.frame_size == 0 && e.width == 0, "{}", e.cid);
        assert!(e.frame_size >= e.coding_unit_size);
        if !c.is_dnxhr() {
            assert_eq!(
                e.frame_size == 2 * e.coding_unit_size,
                e.interlaced,
                "{}",
                e.cid
            );
        }
    }
    let names: Vec<&str> = (1270..=1274).map(|c| CompId::from_u32(c).name()).collect();
    assert_eq!(
        names,
        ["DNxHR 444", "DNxHR HQX", "DNxHR HQ", "DNxHR SQ", "DNxHR LB"]
    );
    assert_eq!(CompId::from_u32(1253), CompId::Dnxhd(1253));
    assert_eq!(CompId::from_u32(1253).name(), "DNxHD");
    for raw in [
        0, 1, 1234, 1236, 1239, 1240, 1245, 1249, 1254, 1255, 1257, 1261, 1269, 1275,
    ] {
        assert_eq!(CompId::from_u32(raw), CompId::Other(raw), "{raw}");
        assert_eq!(CompId::Other(raw).cid(), raw);
        assert!(CompId::Other(raw).entry().is_none());
        assert!(!CompId::Other(raw).is_dnxhr());
        assert_eq!(CompId::Other(raw).name(), "DNxHD/HR (other)");
    }
    assert_eq!(CID_TABLE.len(), 20);
    // DNXHD_444 rows: 1256 (DNxHD 4:4:4) and 1270 (DNxHR 444).
    let rows_444: Vec<u32> = CID_TABLE
        .iter()
        .filter(|e| e.is_444)
        .map(|e| e.cid)
        .collect();
    assert_eq!(rows_444, [1256, 1270]);
}

#[test]
fn offset_near_usize_max_is_an_error_not_an_overflow() {
    for off in [usize::MAX - 10, usize::MAX, 641, 640] {
        assert!(
            matches!(
                parse_frame_header(&[0; 640], off),
                Err(Vc3Error::UnexpectedEof(o)) if o == off
            ),
            "{off}"
        );
    }
}

/// A header followed by zeros up to `size` bytes.
fn frame_of(
    prefix: [u8; 5],
    h: u16,
    w: u16,
    depth: u8,
    cid: u32,
    rows: u16,
    size: usize,
) -> Vec<u8> {
    let mut d = header(prefix, h, w, depth, cid, 0, rows);
    d.resize(size.max(d.len()), 0);
    d
}

#[test]
fn dnxhr_frame_size_for_every_dnxhr_cid() {
    // ff_dnxhd_get_hr_frame_size: MBs * packet_scale.num / 255, rounded to the nearest 4096
    // (half up), at least 8192. Checked against the clips' ffprobe packet sizes above; here
    // every DNxHR CID at sizes on both sides of the floor and of a 4096 rounding step.
    // (cid, scale): 1270 57344, 1271/1272 28672, 1273 18944, 1274 5888.
    for (cid, w, h, want) in [
        (1274u32, 16u16, 16u16, 8192u32), // 1 MB: the floor
        (1274, 256, 120, 8192),
        (1274, 256, 1104, 24576),
        (1274, 1920, 1080, 188416), // 8160 MBs * 5888 / 255 = 188416, already a multiple
        (1274, 256, 1104, 24576),   // 25491 rounds down
        (1273, 384, 208, 24576),    // 23178 rounds up
        (1273, 1920, 1080, 606208),
        (1272, 264, 136, 16384),
        (1272, 1920, 1080, 917504),
        (1271, 264, 136, 16384),
        (1270, 256, 120, 28672),
        (1270, 1920, 1080, 1835008),
    ] {
        let mbs = u64::from(w.div_ceil(16)) * u64::from(h.div_ceil(16));
        let scale = u64::from(cid_entry(cid).unwrap().packet_scale.unwrap().0);
        let model = ((mbs * scale / 255 + 2048) / 4096 * 4096).max(8192);
        assert_eq!(u64::from(want), model, "{cid} {w}x{h}");
        let rows = h.div_ceil(16);
        let prefix = if rows > 68 {
            let size = 0x170 + 4 * rows;
            [0, 0, (size >> 8) as u8, size as u8, 3]
        } else {
            [0, 0, 2, 0x80, 3]
        };
        let d = frame_of(prefix, h, w, 1, cid, rows, want as usize);
        let got = parse_frame_header(&d, 0).unwrap();
        assert_eq!(got.frame_size, want, "{cid} {w}x{h}");
        // Two frames back to back are two frames.
        let mut two = d.clone();
        two.extend(&d);
        let segs = scan_segments(&two);
        assert_eq!(
            segs.iter()
                .map(|s| (s.offset, s.frame_size))
                .collect::<Vec<_>>(),
            [(0, want), (want as usize, want)],
            "{cid} {w}x{h}"
        );
    }
}

#[test]
fn dnxhd_frame_size_is_the_cid_frame_size() {
    // dnxhd_parser.c ff_dnxhd_get_frame_size: the table frame_size, both fields of an
    // interlaced CID (1241: 917504 = 2 coding units of 458752).
    for e in CID_TABLE.iter().filter(|e| e.packet_scale.is_none()) {
        let fields = 1 + u16::from(e.interlaced);
        let rows = (e.height as u16).div_ceil(16) / fields;
        let mut d = header(
            DNXHD,
            e.height as u16 / fields,
            e.width as u16,
            1,
            e.cid,
            0,
            rows,
        );
        if e.interlaced {
            d[5] = 2;
        }
        let got = parse_frame_header(&d, 0).unwrap();
        assert_eq!(got.frame_size, e.frame_size, "{}", e.cid);
        assert_eq!(got.interlaced, e.interlaced, "{}", e.cid);
        assert_eq!((got.width, got.height), (e.width, e.height), "{}", e.cid);
        assert_eq!(got.mb_rows, u32::from(rows * fields), "{}", e.cid);
        assert_eq!(
            u64::from(got.bits_per_mb),
            u64::from(e.frame_size) * 8 / (u64::from(got.mb_cols) * u64::from(got.mb_rows)),
            "{}",
            e.cid
        );
    }
}

#[test]
fn interlaced_height_and_mb_rows() {
    // dnxhd_decode_header: byte 5 bit 1 interlaced; ALPF is per field and doubled when its MB
    // rows equal mb_height; (mb_height << 1) may not pass the picture's MB rows.
    let mut d = header(DNXHD, 540, 1920, 1, 1243, 0, 34);
    d[5] = 0x03; // interlaced, second field
    let h = parse_frame_header(&d, 0).unwrap();
    assert_eq!((h.interlaced, h.height, h.mb_rows), (true, 1080, 68));
    // ALPF already the frame height: not doubled, rows 2 * 34 = 68 fit.
    d[0x18..0x1a].copy_from_slice(&1080u16.to_be_bytes());
    let h = parse_frame_header(&d, 0).unwrap();
    assert_eq!((h.height, h.mb_rows), (1080, 68));
    // Progressive with the same header: 34 rows, 1080 lines.
    d[5] = 0;
    let h = parse_frame_header(&d, 0).unwrap();
    assert_eq!((h.interlaced, h.height, h.mb_rows), (false, 1080, 34));
    // Too many rows for the picture: 1080 lines are 68 rows, 69 is an error.
    let d = header(DNXHR_310, 1080, 256, 1, 1274, 0, 69);
    assert!(matches!(parse_frame_header(&d, 0), Err(Vc3Error::Data(_))));
    let mut d = header(DNXHD, 540, 1920, 1, 1243, 0, 35);
    d[5] = 2; // 35 rows per field, 70 > 68
    assert!(matches!(parse_frame_header(&d, 0), Err(Vc3Error::Data(_))));
}

#[test]
fn header_prefixes() {
    // dnxhddata.h: DNxHD 00 00 02 80 01 / 02; DNxHR 00 00 hhhh 03 with 0x280 <= hhhh <= 0x2170
    // and hhhh % 4 == 0.
    assert_eq!(parse_header_prefix(&DNXHD), Some(HeaderPrefix::Dnxhd));
    assert_eq!(
        parse_header_prefix(&DNXHD_444),
        Some(HeaderPrefix::Dnxhd444)
    );
    for size in [
        0x27Cu16, 0x27F, 0x280, 0x281, 0x282, 0x284, 0x310, 0x216C, 0x2170, 0x2171, 0x2174, 0xFFFC,
    ] {
        let p = [0, 0, (size >> 8) as u8, size as u8, 3];
        let ok = (0x280..=0x2170).contains(&size) && size % 4 == 0;
        assert_eq!(
            parse_header_prefix(&p),
            ok.then_some(HeaderPrefix::Dnxhr { header_size: size }),
            "{size:#x}"
        );
    }
    for p in [
        [0, 0, 2, 0x80, 0],
        [0, 0, 2, 0x80, 4],
        [0, 0, 2, 0x81, 1],
        [1, 0, 2, 0x80, 3],
        [0, 1, 2, 0x80, 3],
        [0, 0, 2, 0x80, 0x83],
    ] {
        assert_eq!(parse_header_prefix(&p), None, "{p:?}");
    }
    assert_eq!(parse_header_prefix(&DNXHD[..4]), None);
    assert_eq!(parse_header_prefix(&[]), None);
}

#[test]
fn long_dnxhr_header_bounds() {
    // mb_height > 68: the scan-index table runs to 0x170 + 4 * mb_height, which must be there.
    // A DNxHD prefix cannot have more than 68 rows.
    let mut d = header(DNXHR_310, 1104, 256, 1, 1274, 0, 69);
    assert_eq!(parse_frame_header(&d, 0).unwrap().header_size, 0x284);
    let mut tall = header([0, 0, 0x03, 0x10, 3], 0x3000, 256, 1, 1274, 0, 0x2A0);
    tall.resize(0x170 + 4 * 0x2A0 - 1, 0);
    assert!(matches!(
        parse_frame_header(&tall, 0),
        Err(Vc3Error::UnexpectedEof(0))
    ));
    tall.push(0);
    assert_eq!(
        parse_frame_header(&tall, 0).unwrap().header_size,
        0x170 + 4 * 0x2A0
    );
    d[..5].copy_from_slice(&DNXHD);
    assert!(matches!(parse_frame_header(&d, 0), Err(Vc3Error::Data(_))));
    // 68 rows fit the short header with any prefix.
    let d = header(DNXHD, 1088, 256, 1, 1274, 0, 68);
    assert_eq!(parse_frame_header(&d, 0).unwrap().header_size, 0x280);
}

#[test]
fn bit_depth_chroma_and_rgb_bits() {
    // 0x21 bits 7-5: 1/2/3 = 8/10/12, anything else an error; the low 5 bits are not read.
    // 0x2c bit 6 = 4:4:4 (else 4:2:2), bit 0 = RGB only with 4:4:4; CLV bits 2-1 do not matter.
    for code in 0u8..8 {
        for low in [0u8, 0x1F] {
            let mut d = header(DNXHD, 16, 16, code, 1253, 0, 1);
            d[0x21] |= low;
            let want = match code {
                1 => Some(8),
                2 => Some(10),
                3 => Some(12),
                _ => None,
            };
            let got = parse_frame_header(&d, 0);
            assert_eq!(
                got.as_ref().ok().map(|h| h.bits_per_component),
                want,
                "{code}"
            );
            if want.is_none() {
                assert!(matches!(got, Err(Vc3Error::Data(_))));
            }
        }
    }
    for (b2c, chroma, rgb) in [
        (0x00u8, 422u16, false),
        (0x01, 422, false),
        (0x06, 422, false),
        (0x40, 444, false),
        (0x41, 444, true),
        (0x47, 444, true),
        (0xBF, 422, false),
    ] {
        let d = header(DNXHD_444, 16, 16, 2, 1256, b2c, 1);
        let h = parse_frame_header(&d, 0).unwrap();
        assert_eq!((h.chroma_sampling, h.rgb), (chroma, rgb), "{b2c:#x}");
    }
}

#[test]
fn dnx100_width_is_the_cids_coded_width() {
    // dnxhd_decode_header: a fixed-size CID codes its own width (1440 / 960 SPL of 1920 / 1280
    // CIDs); DNxHR takes SPL as is.
    let h = parse_frame_header(&header(DNXHD, 1080, 1440, 1, 1238, 0, 68), 0).unwrap();
    assert_eq!((h.width, h.mb_cols), (1920, 120));
    let h = parse_frame_header(&header(DNXHD, 720, 960, 1, 1251, 0, 45), 0).unwrap();
    assert_eq!(h.width, 1280);
    let h = parse_frame_header(&header(DNXHD, 120, 1440, 1, 1274, 0, 8), 0).unwrap();
    assert_eq!(h.width, 1440);
    // Unknown CID: SPL, frame size unknown until the scan finds the next header.
    let h = parse_frame_header(&header(DNXHD, 120, 1440, 1, 7, 0, 8), 0).unwrap();
    assert_eq!((h.width, h.frame_size, h.bits_per_mb), (1440, 0, 0));
}

// ── Bounds, prefixes, scanning ───────────────────────────────────────────────

#[test]
fn real_clips_start_with_a_header() {
    for c in &CLIPS {
        let h = parse_frame_header(c.data, 0).unwrap();
        assert_eq!(h.offset, 0, "{}", c.name);
        assert!(parse_header_prefix(c.data).is_some(), "{}", c.name);
        let first = &scan_segments(c.data)[0];
        assert_eq!(first.offset, 0);
        assert_eq!(first.mb_cols, first.width.div_ceil(16));
        assert_eq!(first.mb_rows, first.height.div_ceil(16));
        let n = u64::from(first.mb_cols * first.mb_rows);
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
    // Every single-byte change of the 5-byte prefix is rejected, except byte 4 = 2 (DNxHD
    // 4:4:4) and 3 (DNxHR with header size 0x280).
    for i in 0..5 {
        for v in [0x00u8, 0x01, 0x02, 0x03, 0x7F, 0x81, 0xFF] {
            let mut m = d.clone();
            if m[i] == v {
                continue;
            }
            m[i] = v;
            let r = parse_frame_header(&m, 0);
            if i == 4 && (v == 2 || v == 3) {
                assert!(r.is_ok(), "byte {i} = {v:#x}");
            } else {
                assert!(
                    matches!(r, Err(Vc3Error::InvalidMagic(0))),
                    "byte {i} = {v:#x}"
                );
            }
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
fn unknown_cid_frames_run_to_the_next_header() {
    // No table size: the frame ends where the next header starts, the last at the end of the
    // data; bits_per_mb follows the size found. A header one byte in is found by the
    // byte-wise scan.
    let mut d = header(DNXHD, 16, 16, 1, 7, 0, 1);
    d.extend(vec![0xEE; 100]);
    d.extend(header(DNXHD, 32, 32, 1, 8, 0, 2));
    d.extend(vec![0xEE; 10]);
    let got = scan_segments(&d);
    let sizes: Vec<_> = got.iter().map(|h| (h.offset, h.frame_size)).collect();
    assert_eq!(sizes, [(0, 740), (740, 650)]);
    assert_eq!(got[0].bits_per_mb, 740 * 8);
    assert_eq!(got[1].bits_per_mb, 650 * 8 / 4);
    let mut d2 = vec![0u8; 3];
    d2.extend(header(DNXHD, 16, 16, 1, 1253, 0, 1));
    assert_eq!(scan_segments(&d2)[0].offset, 3);
    // 639 bytes after the prefix: not a header.
    assert!(scan_segments(&d2[..642]).is_empty());
    // An unknown-CID frame followed by a known one, then by data that is no header.
    let mut d3 = header(DNXHD, 16, 16, 1, 7, 0, 1);
    d3.extend(frame_of(DNXHD, 16, 16, 1, 1274, 1, 8192));
    d3.extend(vec![0; 700]);
    let got: Vec<_> = scan_segments(&d3)
        .iter()
        .map(|h| (h.offset, h.frame_size))
        .collect();
    assert_eq!(got, [(0, 640), (640, 8192)]);
}

#[test]
fn a_frame_size_past_the_data_ends_the_scan() {
    // The second frame's table size runs past the data: it is still reported (truncated file),
    // and the scan stops instead of looking for headers inside it.
    let mut d = frame_of(DNXHD, 16, 16, 1, 1274, 1, 8192);
    d.extend(header(DNXHD, 16, 16, 1, 1274, 0, 1));
    d.extend(header(DNXHD, 16, 16, 1, 1274, 0, 1));
    let got: Vec<_> = scan_segments(&d)
        .iter()
        .map(|h| (h.offset, h.frame_size))
        .collect();
    assert_eq!(got, [(0, 8192), (8192, 8192)]);
}

#[test]
fn extract_frames_limit_and_records() {
    let c = &CLIPS[0];
    let all = extract_vc3_frames(c.data, 0).unwrap();
    assert_eq!(all.parse_errors, 0);
    assert_eq!(all.frames.len(), 2);
    let f = &all.frames[1];
    let h = parse_frame_header(c.data, 8192).unwrap();
    assert_eq!(f.frame_index, 1);
    assert_eq!((f.width, f.height, f.offset), (h.width, h.height, 8192));
    assert_eq!(f.comp_id, h.comp_id.name());
    assert_eq!(f.is_dnxhr, h.comp_id.is_dnxhr());
    assert_eq!(
        (f.bits_per_component, f.chroma_sampling, f.frame_size),
        (8, 422, 8192)
    );
    assert_eq!(
        (f.mb_cols, f.mb_rows, f.bits_per_mb),
        (16, 8, 8192 * 8 / 128)
    );
    assert_eq!(f.frame_type_str(), "DNxHR");
    let mut g = f.clone();
    g.is_dnxhr = !f.is_dnxhr;
    assert_eq!(g.frame_type_str(), "DNxHD");
    // limit 1 keeps one frame; limit 0 is unlimited.
    let mut two = header(DNXHD, 16, 16, 1, 7, 0, 1);
    two.extend(header(DNXHD, 16, 16, 1, 7, 0, 1));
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
            let header_size = full[0].header_size as usize;
            assert_eq!(got.is_empty(), k < header_size, "{} prefix {k}", c.name);
            let r = extract_vc3_frames(&c.data[..k], 0).unwrap();
            assert_eq!(r.frames.len(), got.len());
        }
    }
}

proptest! {
    #[test]
    fn arbitrary_bytes_never_panic(data in proptest::collection::vec(any::<u8>(), 0..2048), off in 0usize..2048) {
        let _ = parse_frame_header(&data, off);
        let segs = scan_segments(&data);
        for (k, h) in segs.iter().enumerate() {
            prop_assert!(h.offset + h.header_size as usize <= data.len());
            prop_assert!(parse_header_prefix(&data[h.offset..]).is_some());
            prop_assert!(h.frame_size > 0);
            // Frames do not overlap.
            if let Some(next) = segs.get(k + 1) {
                prop_assert!(h.offset + h.frame_size as usize <= next.offset);
            }
        }
        let _ = extract_vc3_frames(&data, 0);
    }

    #[test]
    fn any_header_body_parses_per_the_model(
        body in proptest::collection::vec(any::<u8>(), 635),
        prefix in prop_oneof![Just(DNXHD), Just(DNXHD_444), Just([0u8, 0, 2, 0x80, 3])],
        depth in 0u8..8, cid in prop_oneof![Just(1253u32), Just(1243), Just(1274), Just(1270), any::<u32>()],
        rows in 0u16..80, alpf in 0u16..1200,
    ) {
        // Accepted iff the bit depth indicator is 1..=3 and the MB rows (doubled for interlaced)
        // fit the picture and, past 68, have a DNxHR prefix (dnxhd_decode_header).
        let mut d = prefix.to_vec();
        d.extend(&body);
        d[0x21] = depth << 5 | (d[0x21] & 0x1F);
        d[0x28..0x2c].copy_from_slice(&cid.to_be_bytes());
        d[0x16c..0x16e].copy_from_slice(&rows.to_be_bytes());
        d[0x18..0x1a].copy_from_slice(&alpf.to_be_bytes());
        d.resize(0x170 + 4 * 80, 0);
        let interlaced = d[5] & 2 != 0;
        let rows = u32::from(rows);
        let mut height = u32::from(alpf);
        if interlaced && height.div_ceil(16) == rows {
            height *= 2;
        }
        let fields = 1 + u32::from(interlaced);
        let ok = (1..=3).contains(&depth)
            && rows * fields <= height.div_ceil(16)
            && (rows <= 68 || prefix[4] == 3);
        let r = parse_frame_header(&d, 0);
        prop_assert_eq!(r.is_ok(), ok, "{:?}", r);
        let Ok(h) = r else { return Ok(()); };
        prop_assert_eq!(h.height, height);
        prop_assert_eq!(h.mb_rows, rows * fields);
        prop_assert_eq!(h.mb_cols, h.width.div_ceil(16));
        prop_assert_eq!(h.bits_per_component, [0, 8, 10, 12][depth as usize]);
        prop_assert_eq!(h.chroma_sampling, if d[0x2c] & 0x40 != 0 { 444 } else { 422 });
        prop_assert_eq!(h.comp_id.cid(), cid);
        let entry = cid_entry(cid);
        if let Some(e) = entry.filter(|e| e.packet_scale.is_none()) {
            prop_assert_eq!((h.width, h.frame_size), (e.width, e.frame_size));
        }
        if entry.is_none() {
            prop_assert_eq!(h.frame_size, 0);
        }
        if entry.is_some_and(|e| e.packet_scale.is_some()) {
            prop_assert!(h.frame_size >= 8192 && h.frame_size % 4096 == 0);
        }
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
