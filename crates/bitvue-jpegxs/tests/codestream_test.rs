//! JPEG XS codestream syntax (ISO/IEC 21122-1) on real SVT-JPEG-XS codestreams (#853).
//!
//! Marker codes and the picture header layout follow two public implementations, which agree:
//! FFmpeg `libavcodec/jpegxs.h` + `jpegxs_parser.c` and SVT-JPEG-XS
//! `Source/Lib/Common/Codec/Codestream.h` + `Source/Lib/Decoder/Codec/ParseHeader.c`.
//!
//! | marker | code   |
//! |--------|--------|
//! | SOC    | 0xFF10 |
//! | EOC    | 0xFF11 |
//! | PIH    | 0xFF12 |
//! | CDT    | 0xFF13 |
//! | WGT    | 0xFF14 |
//! | COM    | 0xFF15 |
//! | NLT    | 0xFF16 |
//! | CWD    | 0xFF17 |
//! | CTS    | 0xFF18 |
//! | CRG    | 0xFF19 |
//! | SLH    | 0xFF20 |
//! | CAP    | 0xFF50 |
//!
//! PIH payload (Lpih = 26): Lcod u32, Ppih u16, Plev u16, Wf u16, Hf u16, Cw u16, Hsl u16, Nc u8,
//! Ng u8, Ss u8, Bw u8, Fq u4 Br u4, Fslc u1 Ppoc u3 Cpih u4, Nlx u4 Nly u4,
//! Lh u1 Rl u1 Qpih u2 Fs u2 Rm u2. CDT: per component Bc u8, Sx u4, Sy u4.
//!
//! Expected values: `SvtJpegxsDecApp -v 3` (resolution, bit depth, format, Cpih, Ppih/Plev),
//! `ffprobe -show_entries stream=width,height` and `packet=pos,size` (FFmpeg 9.1 `jpegxs_pipe`).

use bitvue_jpegxs::{
    extract_jpegxs_frames, extract_mct_info, extract_precinct_map, markers, scan_markers,
};

fn clip(name: &str) -> Vec<u8> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../test_data")
        .join(name);
    std::fs::read(path).unwrap()
}

#[test]
fn marker_codes_match_iso_21122_1() {
    use markers::*;
    let table = [
        (SOC, 0xFF10),
        (EOC, 0xFF11),
        (PIH, 0xFF12),
        (CDT, 0xFF13),
        (WGT, 0xFF14),
        (COM, 0xFF15),
        (NLT, 0xFF16),
        (CWD, 0xFF17),
        (CTS, 0xFF18),
        (CRG, 0xFF19),
        (SLH, 0xFF20),
        (CAP, 0xFF50),
    ];
    for (got, want) in table {
        assert_eq!(got, want);
    }
}

/// Header segments in codestream order; slice data is skipped by Lcod to the EOC.
#[test]
fn scan_walks_header_segments_and_skips_slice_data() {
    use markers::*;
    let data = clip("jpegxs_svt_64x32_422_10bit.jxs");
    let got: Vec<(u16, usize, usize)> = scan_markers(&data)
        .iter()
        .map(|s| (s.marker, s.offset, s.data.len()))
        .collect();
    let one = |base: usize| {
        [
            (SOC, base, 0),
            (CAP, base + 2, 2),
            (PIH, base + 8, 24),
            (CDT, base + 36, 6),
            (WGT, base + 46, 60),
            (SLH, base + 110, 2),
            (EOC, base + 766, 0),
        ]
    };
    let want: Vec<_> = one(0).into_iter().chain(one(768)).collect();
    assert_eq!(got, want);
}

#[test]
fn svt_422_10bit_two_frames() {
    let data = clip("jpegxs_svt_64x32_422_10bit.jxs");
    let r = extract_jpegxs_frames(&data, 0).unwrap();
    assert_eq!(r.parse_errors, 0);
    assert_eq!(r.frames.len(), 2);
    for (i, f) in r.frames.iter().enumerate() {
        assert_eq!((f.frame_index, f.offset, f.size), (i, 768 * i, 768));
        assert_eq!(
            (f.width, f.height, f.num_comps, f.bit_depth),
            (64, 32, 3, 10)
        );
        assert_eq!((f.profile, f.level), (0x4A44, 0x0004));
        assert_eq!((f.decomp_h, f.decomp_v), (5, 2));
        assert_eq!(f.mct_type, "None");
        assert!(!f.nlt_present);
        // Cw = 0: one precinct column as wide as the picture; precincts 2^Nly = 4 lines.
        assert_eq!(
            (
                f.precinct_cols,
                f.precinct_rows,
                f.precinct_width,
                f.precinct_height
            ),
            (1, 8, 64, 4)
        );
        // Hsl = 4 precincts = 16 lines -> 2 slices.
        assert_eq!(f.num_slices, 2);
        // 768 bytes * 8 / (64 * 32) = 3 bpp (the --bpp 3 the clip was encoded with).
        assert_eq!(f.bpp_x1000, 3000);
    }
}

#[test]
fn svt_rgb_rct_odd_size() {
    let data = clip("jpegxs_svt_70x38_rgb_rct.jxs");
    let r = extract_jpegxs_frames(&data, 0).unwrap();
    assert_eq!(r.parse_errors, 0);
    assert_eq!(r.frames.len(), 1);
    let f = &r.frames[0];
    assert_eq!((f.offset, f.size), (0, 1330));
    assert_eq!(
        (f.width, f.height, f.num_comps, f.bit_depth),
        (70, 38, 3, 8)
    );
    assert_eq!((f.profile, f.level), (0x0000, 0x0006));
    assert_eq!((f.decomp_h, f.decomp_v), (3, 1));
    // Cpih = 1: reversible colour transform.
    assert_eq!(f.mct_type, "Rct");
    assert_eq!(extract_mct_info(f).reversible, Some(true));
    // 38 lines in 2-line precincts -> 19 rows; Hsl 4 -> 8-line slices -> 5 slices.
    assert_eq!(
        (
            f.precinct_cols,
            f.precinct_rows,
            f.precinct_width,
            f.precinct_height
        ),
        (1, 19, 70, 2)
    );
    assert_eq!(f.num_slices, 5);
    assert_eq!(f.bpp_x1000, 4000);
    let m = extract_precinct_map(&data, f).unwrap();
    assert_eq!((m.cols, m.rows), (1, 19));
}

#[test]
fn frame_limit_stops_early() {
    let data = clip("jpegxs_svt_64x32_422_10bit.jxs");
    let r = extract_jpegxs_frames(&data, 1).unwrap();
    assert_eq!(r.frames.len(), 1);
}

bitvue_test_alloc::install!();
