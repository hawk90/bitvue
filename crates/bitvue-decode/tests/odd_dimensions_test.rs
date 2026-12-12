//! Odd widths and heights (#757): a subsampled chroma plane covers the last luma column and row,
//! so it is `ceil(width / 2)` wide (4:2:0, 4:2:2) and `ceil(height / 2)` tall (4:2:0), as AV1
//! (`(w + ss_x) >> ss_x`), dav1d, FFmpeg and Y4M lay it out. The planes used to be cut to
//! `floor`, dropping the last chroma column and row, and the RGB conversion then read past the
//! plane (NEON panicked) or took the next row's chroma for the last column.

use bitvue_decode::decoder::{validate_frame, ChromaFormat};
use bitvue_decode::plane_utils::extract_uv_plane_420;
use bitvue_decode::strategy::ScalarStrategy;
use bitvue_decode::strategy::YuvConversionStrategy;
use bitvue_decode::{
    Av1Decoder, BitDepth, ChromaSubsampling, DecodedFrame, YuvFileParams, YuvLoader,
};
use proptest::prelude::*;
use std::sync::Arc;

bitvue_test_alloc::install!();

const FORMATS: [ChromaFormat; 4] = [
    ChromaFormat::Yuv420,
    ChromaFormat::Yuv422,
    ChromaFormat::Yuv444,
    ChromaFormat::Monochrome,
];

/// The model: how many luma samples one chroma sample covers, per axis.
fn subsampling(format: ChromaFormat) -> Option<(usize, usize)> {
    match format {
        ChromaFormat::Yuv420 => Some((2, 2)),
        ChromaFormat::Yuv422 => Some((2, 1)),
        ChromaFormat::Yuv444 => Some((1, 1)),
        ChromaFormat::Monochrome => None,
    }
}

/// Model chroma plane size: the luma sample at the last index `n - 1` takes chroma sample
/// `(n - 1) / s`, so there are one more than that (`n >= 1`).
fn model_dims(format: ChromaFormat, w: usize, h: usize) -> (usize, usize) {
    match subsampling(format) {
        Some((sx, sy)) => ((w - 1) / sx + 1, (h - 1) / sy + 1),
        None => (0, 0),
    }
}

// ---------------------------------------------------------------------------------------------
// ChromaFormat::plane_dims
// ---------------------------------------------------------------------------------------------

/// Boundary values: 1x1, 1x2, 2x1, 3x3 and every odd/even pairing up to 66, exhaustively.
#[test]
fn plane_dims_round_up_for_every_small_size() {
    for format in FORMATS {
        for w in 1..=66 {
            for h in 1..=66 {
                assert_eq!(
                    format.plane_dims(w, h),
                    model_dims(format, w, h),
                    "{format:?} {w}x{h}"
                );
            }
        }
    }
    assert_eq!(ChromaFormat::Yuv420.plane_dims(1, 1), (1, 1));
    assert_eq!(ChromaFormat::Yuv420.plane_dims(1, 2), (1, 1));
    assert_eq!(ChromaFormat::Yuv420.plane_dims(2, 1), (1, 1));
    assert_eq!(ChromaFormat::Yuv420.plane_dims(3, 3), (2, 2));
    assert_eq!(ChromaFormat::Yuv422.plane_dims(3, 3), (2, 3));
    assert_eq!(ChromaFormat::Yuv444.plane_dims(3, 3), (3, 3));
    assert_eq!(ChromaFormat::Monochrome.plane_dims(3, 3), (0, 0));
}

/// Near the top of `usize`: `(n + 1) / 2` would overflow, the rounding must not.
#[test]
fn plane_dims_do_not_overflow_at_the_largest_size() {
    let max = usize::MAX;
    let half_up = max / 2 + 1;
    assert_eq!(
        ChromaFormat::Yuv420.plane_dims(max, max),
        (half_up, half_up)
    );
    assert_eq!(ChromaFormat::Yuv422.plane_dims(max, max), (half_up, max));
    assert_eq!(ChromaFormat::Yuv444.plane_dims(max, max), (max, max));
    assert_eq!(ChromaFormat::Yuv420.plane_dims(0, 0), (0, 0));
}

proptest! {
    /// Model comparison over the whole AV1 size range and beyond: chroma == ceil(luma / 2) on
    /// a subsampled axis, == luma otherwise, and one chroma sample never covers more than two
    /// luma samples or leaves one uncovered.
    #[test]
    fn plane_dims_match_ceil_of_half(w in 1usize..=1 << 20, h in 1usize..=1 << 20, f in 0usize..4) {
        let format = FORMATS[f];
        let (cw, ch) = format.plane_dims(w, h);
        prop_assert_eq!((cw, ch), model_dims(format, w, h));
        if let Some((sx, sy)) = subsampling(format) {
            prop_assert!(cw * sx >= w && (cw - 1) * sx < w);
            prop_assert!(ch * sy >= h && (ch - 1) * sy < h);
        }
    }
}

// ---------------------------------------------------------------------------------------------
// ChromaFormat::from_frame_data and validate_frame
// ---------------------------------------------------------------------------------------------

fn frame(format: ChromaFormat, w: usize, h: usize, depth: u8, chroma_len: usize) -> DecodedFrame {
    let bytes = if depth > 8 { 2 } else { 1 };
    let chroma = |fill: u8| -> Option<Arc<[u8]>> {
        (format != ChromaFormat::Monochrome).then(|| vec![fill; chroma_len * bytes].into())
    };
    DecodedFrame {
        width: w as u32,
        height: h as u32,
        bit_depth: depth,
        y_plane: vec![0x40; w * h * bytes].into(),
        y_stride: w,
        u_plane: chroma(0x50),
        u_stride: 0,
        v_plane: chroma(0x60),
        v_stride: 0,
        timestamp: 0,
        frame_type: None,
        qp_avg: None,
        chroma_format: format,
    }
}

/// The format a chroma plane size names. Sizes coincide only on a 1-wide picture (4:2:2 is
/// 4:4:4's size) and a 1-tall one (4:2:0 is 4:2:2's size); both read the chroma alike there,
/// so the detection keeps its 4:4:4 > 4:2:2 > 4:2:0 order for them.
#[test]
fn from_frame_data_names_the_format_of_rounded_up_planes() {
    for depth in [8u8, 10] {
        for w in 1..=20 {
            for h in 1..=20 {
                for format in FORMATS {
                    let (cw, ch) = format.plane_dims(w, h);
                    let f = frame(format, w, h, depth, cw * ch);
                    let detected = ChromaFormat::from_frame_data(
                        w as u32,
                        h as u32,
                        depth,
                        f.u_plane.as_deref(),
                        f.v_plane.as_deref(),
                    );
                    let expected = match format {
                        ChromaFormat::Yuv422 if w == 1 => ChromaFormat::Yuv444,
                        ChromaFormat::Yuv420 if w == 1 && h == 1 => ChromaFormat::Yuv444,
                        ChromaFormat::Yuv420 if h == 1 => ChromaFormat::Yuv422,
                        ChromaFormat::Yuv420 if w == 1 => ChromaFormat::Yuv420,
                        other => other,
                    };
                    assert_eq!(detected, expected, "{format:?} {w}x{h} {depth}-bit");
                }
            }
        }
    }
}

/// A frame's chroma planes must be one of the rounded-up sizes: the cut-down (floor) size of an
/// odd picture and one sample more are refused (unless that happens to be another format's
/// size: validate_frame accepts any of the three), at both bit depths.
#[test]
fn validate_frame_wants_rounded_up_chroma_planes() {
    for depth in [8u8, 10] {
        for (w, h) in [
            (1, 1),
            (1, 2),
            (2, 1),
            (3, 3),
            (5, 2),
            (33, 17),
            (194, 71),
            (7679, 4319),
        ] {
            let sizes: Vec<usize> = FORMATS[..3]
                .iter()
                .map(|f| f.plane_dims(w, h).0 * f.plane_dims(w, h).1)
                .collect();
            for format in [ChromaFormat::Yuv420, ChromaFormat::Yuv422] {
                let (cw, ch) = format.plane_dims(w, h);
                let case = format!("{format:?} {w}x{h} {depth}-bit");
                assert!(
                    validate_frame(&frame(format, w, h, depth, cw * ch)).is_ok(),
                    "{case}"
                );
                let floor = match format {
                    ChromaFormat::Yuv420 => (w / 2) * (h / 2),
                    _ => (w / 2) * h,
                };
                for wrong in [floor, cw * ch + 1] {
                    if !sizes.contains(&wrong) {
                        let f = frame(format, w, h, depth, wrong);
                        assert!(validate_frame(&f).is_err(), "{case}: {wrong} samples");
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// plane_utils::extract_uv_plane_420
// ---------------------------------------------------------------------------------------------

/// The 4:2:0 chroma extraction (FFmpeg's path) keeps the last column and row of an odd
/// picture: each output row is the first `ceil(w / 2)` samples of a padded source row.
#[test]
fn extract_uv_plane_420_keeps_the_last_column_and_row() {
    for depth in [8u8, 10] {
        let bytes = if depth > 8 { 2 } else { 1 };
        for (w, h) in [(1, 1), (1, 2), (2, 1), (3, 3), (5, 4), (4, 5), (33, 17)] {
            let (cw, ch) = ChromaFormat::Yuv420.plane_dims(w, h);
            let stride = cw * bytes + 7; // padded rows, as a decoder hands them out
            let source: Vec<u8> = (0..stride * ch).map(|i| (i % 251) as u8).collect();
            let plane = extract_uv_plane_420(&source, w, h, stride, depth).unwrap();
            let expected: Vec<u8> = (0..ch)
                .flat_map(|row| source[row * stride..row * stride + cw * bytes].to_vec())
                .collect();
            assert_eq!(plane, expected, "{w}x{h} {depth}-bit");
        }
    }
}

// ---------------------------------------------------------------------------------------------
// YuvLoader (raw .yuv and .y4m)
// ---------------------------------------------------------------------------------------------

fn subsampling_of(format: ChromaFormat) -> ChromaSubsampling {
    match format {
        ChromaFormat::Yuv420 => ChromaSubsampling::Yuv420,
        ChromaFormat::Yuv422 => ChromaSubsampling::Yuv422,
        ChromaFormat::Yuv444 => ChromaSubsampling::Yuv444,
        ChromaFormat::Monochrome => ChromaSubsampling::Mono,
    }
}

/// A raw file of two odd-sized frames laid out like FFmpeg writes them (rounded-up chroma):
/// the sizes, the planes and the strides come back exactly, and the second frame starts where
/// the first ends (a cut-down frame size shifts every later frame).
#[test]
fn raw_yuv_files_of_odd_size_read_back_plane_by_plane() {
    let dir = tempfile::TempDir::new().unwrap();
    for (depth, bits) in [(BitDepth::Bit8, 8u8), (BitDepth::Bit10, 10)] {
        let bytes = if bits > 8 { 2 } else { 1 };
        for (w, h) in [
            (1usize, 1usize),
            (1, 2),
            (2, 1),
            (1, 5),
            (6, 1),
            (3, 3),
            (5, 2),
            (33, 1),
            (1, 17),
            (33, 17),
        ] {
            for format in FORMATS {
                let (cw, ch) = format.plane_dims(w, h);
                let params = YuvFileParams {
                    width: w as u32,
                    height: h as u32,
                    chroma_subsampling: subsampling_of(format),
                    bit_depth: depth,
                    frame_rate: (30, 1),
                };
                let case = format!("{format:?} {w}x{h} {bits}-bit");
                assert_eq!(params.uv_plane_size(), cw * ch * bytes, "{case}");
                assert_eq!(
                    params.frame_size_bytes(),
                    (w * h + 2 * cw * ch) * bytes,
                    "{case}"
                );

                let plane = |seed: u8, len: usize| -> Vec<u8> {
                    (0..len * bytes)
                        .map(|i| seed.wrapping_add(i as u8))
                        .collect()
                };
                let frames: Vec<[Vec<u8>; 3]> = [10u8, 100]
                    .iter()
                    .map(|&s| {
                        [
                            plane(s, w * h),
                            plane(s + 1, cw * ch),
                            plane(s + 2, cw * ch),
                        ]
                    })
                    .collect();
                let file: Vec<u8> = frames.iter().flatten().flatten().copied().collect();
                let path = dir.path().join("clip.yuv");
                std::fs::write(&path, &file).unwrap();

                let mut loader = YuvLoader::open(&path, Some(params)).unwrap();
                for [y, u, v] in &frames {
                    let f = loader.read_frame().unwrap().expect(&case);
                    assert_eq!(&f.y_plane[..], &y[..], "{case}");
                    assert_eq!(f.u_plane.as_deref().unwrap_or(&[]), &u[..], "{case}");
                    assert_eq!(f.v_plane.as_deref().unwrap_or(&[]), &v[..], "{case}");
                    assert_eq!((f.u_stride, f.v_stride), (cw, cw), "{case}");
                    // the file's own format, not one guessed from the plane sizes, which
                    // coincide at one pixel wide or tall (#842)
                    assert_eq!(f.chroma_format, format, "{case}");
                    assert!(validate_frame(&f).is_ok(), "{case}");
                }
                assert!(loader.read_frame().unwrap().is_none(), "{case}");
            }
        }
    }
}

/// A Y4M file's label is its `C` tag at one pixel tall or wide too, where the chroma plane of
/// 4:2:0 is the size of 4:2:2's (33x1) and 4:2:2's the size of 4:4:4's (1x5) (#842).
#[test]
fn a_one_pixel_y4m_file_is_labelled_by_its_header() {
    let dir = tempfile::TempDir::new().unwrap();
    for (w, h, tag, format) in [
        (33usize, 1usize, "C420jpeg", ChromaFormat::Yuv420),
        (1, 1, "C420jpeg", ChromaFormat::Yuv420),
        (1, 5, "C422", ChromaFormat::Yuv422),
        (1, 1, "C422", ChromaFormat::Yuv422),
        (1, 5, "C444", ChromaFormat::Yuv444),
        (33, 1, "Cmono", ChromaFormat::Monochrome),
    ] {
        let (cw, ch) = format.plane_dims(w, h);
        let mut file = format!("YUV4MPEG2 W{w} H{h} F30:1 Ip A1:1 {tag}\nFRAME\n").into_bytes();
        file.extend(std::iter::repeat_n(7u8, w * h + 2 * cw * ch));
        let path = dir.path().join("clip.y4m");
        std::fs::write(&path, &file).unwrap();
        let f = YuvLoader::open(&path, None)
            .unwrap()
            .read_frame()
            .unwrap()
            .unwrap();
        assert_eq!(f.chroma_format, format, "{w}x{h} {tag}");
    }
}

/// A 5x3 Y4M (rounded-up 3x2 chroma, the layout of the Y4M format and of FFmpeg's writer).
#[test]
fn an_odd_sized_y4m_file_reads_its_rounded_up_chroma() {
    let dir = tempfile::TempDir::new().unwrap();
    let y: Vec<u8> = (0..15).collect();
    let u: Vec<u8> = (100..106).collect();
    let v: Vec<u8> = (200..206).collect();
    let mut file = b"YUV4MPEG2 W5 H3 F30:1 Ip A1:1 C420jpeg\nFRAME\n".to_vec();
    for _ in 0..2 {
        file.extend(&y);
        file.extend(&u);
        file.extend(&v);
    }
    let path = dir.path().join("clip.y4m");
    std::fs::write(&path, &file).unwrap();
    let mut loader = YuvLoader::open(&path, None).unwrap();
    let f = loader.read_frame().unwrap().unwrap();
    assert_eq!(&f.y_plane[..], &y[..]);
    assert_eq!(f.u_plane.as_deref().unwrap(), &u[..]);
    assert_eq!(f.v_plane.as_deref().unwrap(), &v[..]);
    assert_eq!(f.chroma_format, ChromaFormat::Yuv420);
}

// ---------------------------------------------------------------------------------------------
// YUV -> RGB conversion
// ---------------------------------------------------------------------------------------------

/// Every conversion strategy this CPU runs.
fn strategies() -> Vec<Box<dyn YuvConversionStrategy>> {
    let mut all: Vec<Box<dyn YuvConversionStrategy>> = vec![Box::new(ScalarStrategy::new())];
    #[cfg(target_arch = "aarch64")]
    {
        let neon = bitvue_decode::strategy::NeonStrategy::new();
        if neon.is_available() {
            all.push(Box::new(neon));
        }
    }
    #[cfg(target_arch = "x86_64")]
    {
        let avx2 = bitvue_decode::strategy::Avx2Strategy::new();
        if avx2.is_available() {
            all.push(Box::new(avx2));
        }
    }
    all
}

/// Chroma upsampled to one sample per luma sample: luma pixel (x, y) takes chroma sample
/// (x / sx, y / sy) of a `cw`-wide plane.
fn upsample(
    plane: &[u8],
    cw: usize,
    w: usize,
    h: usize,
    sx: usize,
    sy: usize,
    bytes: usize,
) -> Vec<u8> {
    let mut out = Vec::with_capacity(w * h * bytes);
    for y in 0..h {
        for x in 0..w {
            let at = ((y / sy) * cw + x / sx) * bytes;
            out.extend_from_slice(&plane[at..at + bytes]);
        }
    }
    out
}

fn noise(seed: &mut u64, len: usize) -> Vec<u8> {
    (0..len)
        .map(|_| {
            *seed ^= *seed << 13;
            *seed ^= *seed >> 7;
            *seed ^= *seed << 17;
            (*seed >> 24) as u8
        })
        .collect()
}

/// Metamorphic: converting subsampled planes gives the same picture as converting 4:4:4 planes
/// made by repeating each chroma sample over the luma samples it covers, with the same strategy
/// (NEON's vector rounding differs from the scalar code's by one). Every strategy, every
/// size up to 19x6 (odd and even, around NEON/AVX2's 8-pixel step), 4:2:0 and 4:2:2, 8/10/12 bit.
#[test]
fn subsampled_conversion_equals_444_of_the_upsampled_chroma() {
    let mut seed = 0x2545_F491_4F6C_DD1Du64;
    for strategy in strategies() {
        for depth in [8u8, 10, 12] {
            let bytes = if depth > 8 { 2 } else { 1 };
            for w in 1..=19usize {
                for h in 1..=6usize {
                    for format in [ChromaFormat::Yuv420, ChromaFormat::Yuv422] {
                        let (sx, sy) = subsampling(format).unwrap();
                        let (cw, ch) = format.plane_dims(w, h);
                        // in-range samples, so the 10/12-bit cut to 8 bits is the same either way
                        let sample = |s: &mut u64, n: usize| -> Vec<u8> {
                            let raw = noise(s, n * bytes);
                            if bytes == 1 {
                                raw
                            } else {
                                raw.chunks(2)
                                    .flat_map(|c| {
                                        (u16::from_le_bytes([c[0], c[1]]) & ((1 << depth) - 1))
                                            .to_le_bytes()
                                    })
                                    .collect()
                            }
                        };
                        let y = sample(&mut seed, w * h);
                        let u = sample(&mut seed, cw * ch);
                        let v = sample(&mut seed, cw * ch);
                        let mut want = vec![0u8; w * h * 3];
                        strategy
                            .convert_yuv444_to_rgb(
                                &y,
                                &upsample(&u, cw, w, h, sx, sy, bytes),
                                &upsample(&v, cw, w, h, sx, sy, bytes),
                                w,
                                h,
                                &mut want,
                                depth,
                            )
                            .unwrap();
                        let mut got = vec![0u8; w * h * 3];
                        let run = match format {
                            ChromaFormat::Yuv420 => {
                                strategy.convert_yuv420_to_rgb(&y, &u, &v, w, h, &mut got, depth)
                            }
                            _ => strategy.convert_yuv422_to_rgb(&y, &u, &v, w, h, &mut got, depth),
                        };
                        let case = format!("{} {format:?} {w}x{h} {depth}-bit", strategy.name());
                        run.expect(&case);
                        assert_eq!(got, want, "{case}");
                    }
                }
            }
        }
    }
}

/// Planes one chroma row or column short of the rounded-up size (the old cut-down size) are
/// refused instead of read past.
#[test]
fn cut_down_chroma_planes_are_refused_by_every_strategy() {
    for strategy in strategies() {
        for (w, h) in [(3usize, 3usize), (33, 17), (17, 2), (2, 17)] {
            for format in [ChromaFormat::Yuv420, ChromaFormat::Yuv422] {
                let floor = match format {
                    ChromaFormat::Yuv420 => (w / 2) * (h / 2),
                    _ => (w / 2) * h,
                };
                let (cw, ch) = format.plane_dims(w, h);
                if floor == cw * ch {
                    continue;
                }
                let y = vec![0u8; w * h];
                let c = vec![0u8; floor];
                let mut rgb = vec![0u8; w * h * 3];
                let run = match format {
                    ChromaFormat::Yuv420 => {
                        strategy.convert_yuv420_to_rgb(&y, &c, &c, w, h, &mut rgb, 8)
                    }
                    _ => strategy.convert_yuv422_to_rgb(&y, &c, &c, w, h, &mut rgb, 8),
                };
                assert!(run.is_err(), "{} {format:?} {w}x{h}", strategy.name());
            }
        }
    }
}

/// `yuv_to_rgb` on a whole odd-sized frame (the strategy the registry picks, NEON on Apple
/// silicon, which used to panic past the last chroma row) equals it on the 4:4:4 upsampling.
#[test]
fn yuv_to_rgb_converts_odd_sized_frames() {
    let mut seed = 7u64;
    for (w, h) in [(1usize, 1usize), (3, 3), (33, 17), (17, 33)] {
        for format in [
            ChromaFormat::Yuv420,
            ChromaFormat::Yuv422,
            ChromaFormat::Yuv444,
        ] {
            let (sx, sy) = subsampling(format).unwrap();
            let (cw, ch) = format.plane_dims(w, h);
            let mut f = frame(format, w, h, 8, cw * ch);
            f.y_plane = noise(&mut seed, w * h).into();
            let u = noise(&mut seed, cw * ch);
            let v = noise(&mut seed, cw * ch);
            let mut full = frame(ChromaFormat::Yuv444, w, h, 8, w * h);
            full.y_plane = f.y_plane.clone();
            full.u_plane = Some(upsample(&u, cw, w, h, sx, sy, 1).into());
            full.v_plane = Some(upsample(&v, cw, w, h, sx, sy, 1).into());
            let want = bitvue_decode::yuv_to_rgb(&full);
            f.u_plane = Some(u.into());
            f.v_plane = Some(v.into());
            assert_eq!(bitvue_decode::yuv_to_rgb(&f), want, "{format:?} {w}x{h}");
        }
    }
}

// ---------------------------------------------------------------------------------------------
// The real decoder: dav1d on self-encoded 33x17 clips
// ---------------------------------------------------------------------------------------------

/// FNV-1a 64 of a byte stream.
fn fnv1a(bytes: impl IntoIterator<Item = u8>) -> u64 {
    bytes.into_iter().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// Differential against the `dav1d` command line: every frame's planes, concatenated, hash to
/// what `dav1d -i <clip> -o out.yuv` writes (its rounded-up planes; the hashes and the command
/// are in test_data/README.md). Each frame's planes are the rounded-up size, the frame
/// validates, its format is the clip's, and it converts to RGB like its 4:4:4 upsampling.
#[test]
fn dav1d_odd_sized_clips_decode_to_dav1d_s_own_planes() {
    let clips: [(&str, &[u8], ChromaFormat, u8, u64); 4] = [
        (
            "420",
            include_bytes!("../../../test_data/av1_aomenc_33x17_420.ivf"),
            ChromaFormat::Yuv420,
            8,
            0xe4a0_4bfb_2e16_678f,
        ),
        (
            "422",
            include_bytes!("../../../test_data/av1_aomenc_33x17_422.ivf"),
            ChromaFormat::Yuv422,
            8,
            0x87fd_a2e7_3949_7663,
        ),
        (
            "444",
            include_bytes!("../../../test_data/av1_aomenc_33x17_444.ivf"),
            ChromaFormat::Yuv444,
            8,
            0x2920_548b_fafa_2781,
        ),
        (
            "420 10-bit",
            include_bytes!("../../../test_data/av1_aomenc_33x17_420_10bit.ivf"),
            ChromaFormat::Yuv420,
            10,
            0x36b2_60b7_942e_84e2,
        ),
    ];
    for (name, data, format, depth, dav1d_hash) in clips {
        let frames = Av1Decoder::new().unwrap().decode_all(data).unwrap();
        assert_eq!(frames.len(), 3, "{name}");
        let bytes = if depth > 8 { 2 } else { 1 };
        let (cw, ch) = format.plane_dims(33, 17);
        for f in &frames {
            assert_eq!((f.width, f.height, f.bit_depth), (33, 17, depth), "{name}");
            assert_eq!(f.chroma_format, format, "{name}");
            assert_eq!(f.y_plane.len(), 33 * 17 * bytes, "{name}");
            assert_eq!(f.u_plane.as_ref().unwrap().len(), cw * ch * bytes, "{name}");
            assert_eq!(f.v_plane.as_ref().unwrap().len(), cw * ch * bytes, "{name}");
            assert!(validate_frame(f).is_ok(), "{name}");
            let rgb = bitvue_decode::yuv_to_rgb(f);
            assert_eq!(rgb.len(), 33 * 17 * 3, "{name}");
        }
        let all = frames.iter().flat_map(|f| {
            let u = f.u_plane.as_deref().unwrap_or(&[]);
            let v = f.v_plane.as_deref().unwrap_or(&[]);
            f.y_plane
                .iter()
                .chain(u)
                .chain(v)
                .copied()
                .collect::<Vec<u8>>()
        });
        assert_eq!(fnv1a(all), dav1d_hash, "{name}");
    }
}

/// dav1d on self-encoded clips one pixel tall, one wide and both (#842): the label is dav1d's
/// `pixel_layout` (the `C` tag of `dav1d -o out.y4m`), where the plane sizes alone name another
/// format (33x1 4:2:0 is 4:2:2's size, 1x17 4:2:2 and 1x1 4:2:0 / 4:2:2 are 4:4:4's); the
/// planes are dav1d's own (FNV-1a 64 of `dav1d -o out.yuv`, dav1d 1.5.5).
#[test]
fn dav1d_one_pixel_clips_are_labelled_by_their_pixel_layout() {
    let clips = [
        (
            "33x1_420",
            33,
            1,
            ChromaFormat::Yuv420,
            0x6688_80f4_962a_16d0u64,
        ),
        (
            "33x1_422",
            33,
            1,
            ChromaFormat::Yuv422,
            0x89d1_0f7b_ab26_7572,
        ),
        (
            "33x1_444",
            33,
            1,
            ChromaFormat::Yuv444,
            0x986c_4e6a_034d_a6e2,
        ),
        (
            "1x17_420",
            1,
            17,
            ChromaFormat::Yuv420,
            0x209e_41cb_cff3_9560,
        ),
        (
            "1x17_422",
            1,
            17,
            ChromaFormat::Yuv422,
            0xd1a7_4f2a_b790_9850,
        ),
        (
            "1x17_444",
            1,
            17,
            ChromaFormat::Yuv444,
            0x6984_5854_e1b4_e7fc,
        ),
        ("1x1_420", 1, 1, ChromaFormat::Yuv420, 0x66ff_5318_2ad6_8608),
        ("1x1_422", 1, 1, ChromaFormat::Yuv422, 0x66ff_5318_2ad6_8608),
        ("1x1_444", 1, 1, ChromaFormat::Yuv444, 0x6889_8f18_2c25_7b68),
    ];
    for (name, w, h, format, dav1d_hash) in clips {
        let path = format!(
            "{}/../../test_data/av1_aomenc_{name}.ivf",
            env!("CARGO_MANIFEST_DIR")
        );
        let data = std::fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
        let frames = Av1Decoder::new().unwrap().decode_all(&data).unwrap();
        assert_eq!(frames.len(), 1, "{name}");
        let f = &frames[0];
        let (cw, ch) = format.plane_dims(w, h);
        assert_eq!((f.width, f.height), (w as u32, h as u32), "{name}");
        assert_eq!(f.chroma_format, format, "{name}");
        assert_eq!(f.u_plane.as_ref().unwrap().len(), cw * ch, "{name}");
        assert_eq!(f.v_plane.as_ref().unwrap().len(), cw * ch, "{name}");
        assert!(validate_frame(f).is_ok(), "{name}");
        let u = f.u_plane.as_deref().unwrap();
        let v = f.v_plane.as_deref().unwrap();
        let all = f.y_plane.iter().chain(u).chain(v).copied();
        assert_eq!(fnv1a(all), dav1d_hash, "{name}");
    }
}
