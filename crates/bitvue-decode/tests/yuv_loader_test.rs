//! `YuvLoader` on real raw-YUV and Y4M files written to a temporary directory. (This file used to
//! hold ten tests that defined their own structs and asserted on literals they had just written,
//! so they could not fail whatever the loader did, #386.)

use bitvue_decode::decoder::ChromaFormat;
use bitvue_decode::{BitDepth, ChromaSubsampling, YuvFileParams, YuvLoader, YuvLoaderError};
use std::path::PathBuf;
use tempfile::TempDir;

fn params(width: u32, height: u32, chroma: ChromaSubsampling, depth: BitDepth) -> YuvFileParams {
    YuvFileParams {
        width,
        height,
        chroma_subsampling: chroma,
        bit_depth: depth,
        frame_rate: (30, 1),
    }
}

/// A frame of 4x2 4:2:0, 8 bit: Y = 8 samples, U = V = 2 samples, every byte `base + position`.
fn frame_420(base: u8) -> Vec<u8> {
    (0..12).map(|i| base.wrapping_add(i)).collect()
}

fn write(dir: &TempDir, name: &str, bytes: &[u8]) -> PathBuf {
    let path = dir.path().join(name);
    std::fs::write(&path, bytes).unwrap();
    path
}

fn y4m(header: &str, frames: &[Vec<u8>]) -> Vec<u8> {
    let mut out = format!("{header}\n").into_bytes();
    for f in frames {
        out.extend_from_slice(b"FRAME\n");
        out.extend_from_slice(f);
    }
    out
}

#[test]
fn a_raw_yuv_file_needs_its_parameters() {
    let dir = TempDir::new().unwrap();
    let path = write(&dir, "clip.yuv", &frame_420(0));
    assert!(matches!(
        YuvLoader::open(&path, None),
        Err(YuvLoaderError::InvalidFormat)
    ));
    let p = params(4, 2, ChromaSubsampling::Yuv420, BitDepth::Bit8);
    let loader = YuvLoader::open(&path, Some(p)).unwrap();
    assert_eq!((loader.params().width, loader.params().height), (4, 2));
    assert_eq!(loader.current_frame_index(), 0);
}

#[test]
fn raw_frames_come_back_plane_by_plane_then_end_of_file() {
    let dir = TempDir::new().unwrap();
    let mut bytes = frame_420(0);
    bytes.extend(frame_420(100));
    let path = write(&dir, "clip.yuv", &bytes);
    let mut loader = YuvLoader::open(
        &path,
        Some(params(4, 2, ChromaSubsampling::Yuv420, BitDepth::Bit8)),
    )
    .unwrap();

    for (index, base) in [0u8, 100].into_iter().enumerate() {
        let f = loader.read_frame().unwrap().expect("a frame");
        assert_eq!((f.width, f.height, f.bit_depth), (4, 2, 8));
        assert_eq!(f.timestamp, index as i64);
        assert_eq!(&*f.y_plane, &frame_420(base)[..8]);
        assert_eq!(f.u_plane.as_deref(), Some(&frame_420(base)[8..10]));
        assert_eq!(f.v_plane.as_deref(), Some(&frame_420(base)[10..12]));
        assert_eq!((f.y_stride, f.u_stride, f.v_stride), (4, 2, 2));
        assert_eq!(f.chroma_format, ChromaFormat::Yuv420);
        assert_eq!(loader.current_frame_index(), index + 1);
    }
    assert!(loader.read_frame().unwrap().is_none(), "end of file");
}

#[test]
fn each_chroma_format_reads_its_own_plane_sizes_strides_and_seeks() {
    // 4x2: 4:2:0 -> 2 chroma samples per plane (stride 2), 4:2:2 -> 4 (stride 2), 4:4:4 -> 8
    // (stride 4), mono -> none
    for (chroma, uv, uv_stride, expected) in [
        (
            ChromaSubsampling::Yuv420,
            2usize,
            2usize,
            ChromaFormat::Yuv420,
        ),
        (ChromaSubsampling::Yuv422, 4, 2, ChromaFormat::Yuv422),
        (ChromaSubsampling::Yuv444, 8, 4, ChromaFormat::Yuv444),
        (ChromaSubsampling::Mono, 0, 0, ChromaFormat::Monochrome),
    ] {
        let dir = TempDir::new().unwrap();
        let frame_len = 8 + 2 * uv;
        // two frames of distinct, position-dependent bytes
        let bytes: Vec<u8> = (0..2 * frame_len).map(|i| (i * 3 + 1) as u8).collect();
        let path = write(&dir, "clip.yuv", &bytes);
        let mut loader =
            YuvLoader::open(&path, Some(params(4, 2, chroma, BitDepth::Bit8))).unwrap();
        let f = loader.read_frame().unwrap().unwrap();
        assert_eq!(f.chroma_format, expected, "{chroma:?}");
        assert_eq!(
            (f.u_stride, f.v_stride),
            (uv_stride, uv_stride),
            "{chroma:?}"
        );
        assert_eq!(&*f.y_plane, &bytes[..8], "{chroma:?}");
        assert_eq!(
            f.u_plane.as_deref(),
            (uv > 0).then(|| &bytes[8..8 + uv]),
            "{chroma:?}"
        );
        assert_eq!(
            f.v_plane.as_deref(),
            (uv > 0).then(|| &bytes[8 + uv..8 + 2 * uv]),
            "{chroma:?}"
        );
        // the second frame starts exactly one frame later, reached by reading or by seeking
        let second = loader.read_frame().unwrap().unwrap();
        assert_eq!(
            &*second.y_plane,
            &bytes[frame_len..frame_len + 8],
            "{chroma:?}"
        );
        assert!(loader.read_frame().unwrap().is_none(), "{chroma:?}");
        loader.seek_to_frame(1).unwrap();
        let seeked = loader.read_frame().unwrap().unwrap();
        assert_eq!(&*seeked.y_plane, &*second.y_plane, "{chroma:?}");
        assert_eq!(seeked.u_plane, second.u_plane, "{chroma:?}");
    }
}

#[test]
fn ten_bit_samples_are_two_bytes_each() {
    let dir = TempDir::new().unwrap();
    let bytes: Vec<u8> = (0..24).collect(); // 4x2 4:2:0 at 2 bytes: 16 + 4 + 4
    let path = write(&dir, "clip.yuv", &bytes);
    let mut loader = YuvLoader::open(
        &path,
        Some(params(4, 2, ChromaSubsampling::Yuv420, BitDepth::Bit10)),
    )
    .unwrap();
    let f = loader.read_frame().unwrap().unwrap();
    assert_eq!(f.bit_depth, 10);
    assert_eq!(&*f.y_plane, &bytes[..16]);
    assert_eq!(f.u_plane.as_deref(), Some(&bytes[16..20]));
    assert_eq!(f.v_plane.as_deref(), Some(&bytes[20..24]));
}

#[test]
fn a_frame_cut_short_is_a_size_mismatch_not_a_short_frame() {
    let dir = TempDir::new().unwrap();
    // 5 bytes: the Y plane (8) is not complete
    let path = write(&dir, "clip.yuv", &[1, 2, 3, 4, 5]);
    let mut loader = YuvLoader::open(
        &path,
        Some(params(4, 2, ChromaSubsampling::Yuv420, BitDepth::Bit8)),
    )
    .unwrap();
    assert!(matches!(
        loader.read_frame(),
        Err(YuvLoaderError::FrameSizeMismatch {
            expected: 8,
            actual: 5
        })
    ));
    // Y complete but the chroma planes missing
    let path = write(&dir, "clip2.yuv", &[0; 8]);
    let mut loader = YuvLoader::open(
        &path,
        Some(params(4, 2, ChromaSubsampling::Yuv420, BitDepth::Bit8)),
    )
    .unwrap();
    assert!(loader.read_frame().is_err());
}

#[test]
fn a_y4m_header_gives_size_rate_chroma_and_depth() {
    for (header, chroma, depth) in [
        (
            "YUV4MPEG2 W4 H2 F30000:1001 C420jpeg",
            ChromaSubsampling::Yuv420,
            BitDepth::Bit8,
        ),
        (
            "YUV4MPEG2 W4 H2 F30000:1001 C422",
            ChromaSubsampling::Yuv422,
            BitDepth::Bit8,
        ),
        (
            "YUV4MPEG2 W4 H2 F30000:1001 C444",
            ChromaSubsampling::Yuv444,
            BitDepth::Bit8,
        ),
        (
            "YUV4MPEG2 W4 H2 F30000:1001 Cmono",
            ChromaSubsampling::Mono,
            BitDepth::Bit8,
        ),
        (
            "YUV4MPEG2 W4 H2 F30000:1001 C420p10",
            ChromaSubsampling::Yuv420,
            BitDepth::Bit10,
        ),
        (
            "YUV4MPEG2 W4 H2 F30000:1001 C420p12",
            ChromaSubsampling::Yuv420,
            BitDepth::Bit12,
        ),
    ] {
        let dir = TempDir::new().unwrap();
        let path = write(&dir, "clip.y4m", &y4m(header, &[]));
        let loader = YuvLoader::open(&path, None).unwrap();
        let p = loader.params();
        assert_eq!(
            (p.width, p.height, p.frame_rate),
            (4, 2, (30000, 1001)),
            "{header}"
        );
        assert_eq!(p.chroma_subsampling, chroma, "{header}");
        assert_eq!(p.bit_depth, depth, "{header}");
    }
    // no chroma tag: 4:2:0, 8 bit, 25 fps
    let dir = TempDir::new().unwrap();
    let path = write(&dir, "plain.y4m", &y4m("YUV4MPEG2 W6 H4", &[]));
    let p = YuvLoader::open(&path, None).unwrap().params().clone();
    assert_eq!((p.width, p.height, p.frame_rate), (6, 4, (25, 1)));
    assert_eq!(p.chroma_subsampling, ChromaSubsampling::Yuv420);
}

#[test]
fn a_bad_y4m_header_is_named_in_the_error() {
    let dir = TempDir::new().unwrap();
    let open = |name: &str, header: &str| {
        let path = write(&dir, name, &y4m(header, &[]));
        YuvLoader::open(&path, None).err().expect("an error")
    };
    assert!(matches!(
        open("a.y4m", "NOTY4M W4 H2"),
        YuvLoaderError::InvalidY4mHeader(m) if m.contains("YUV4MPEG2")
    ));
    assert!(matches!(
        open("b.y4m", "YUV4MPEG2 H2"),
        YuvLoaderError::InvalidY4mHeader(m) if m.contains("width or height")
    ));
    assert!(matches!(
        open("c.y4m", "YUV4MPEG2 Wx H2"),
        YuvLoaderError::InvalidY4mHeader(m) if m.contains("width")
    ));
    assert!(matches!(
        open("d.y4m", "YUV4MPEG2 W4 H2 C411"),
        YuvLoaderError::UnsupportedChromaSubsampling(c) if c == "411"
    ));
}

#[test]
fn y4m_frames_are_read_past_their_frame_headers() {
    let dir = TempDir::new().unwrap();
    let path = write(
        &dir,
        "clip.y4m",
        &y4m("YUV4MPEG2 W4 H2 F30:1 C420", &[frame_420(0), frame_420(50)]),
    );
    let mut loader = YuvLoader::open(&path, None).unwrap();
    let first = loader.read_frame().unwrap().unwrap();
    assert_eq!(&*first.y_plane, &frame_420(0)[..8]);
    let second = loader.read_frame().unwrap().unwrap();
    assert_eq!(&*second.y_plane, &frame_420(50)[..8]);
    assert_eq!(second.v_plane.as_deref(), Some(&frame_420(50)[10..12]));
    assert!(loader.read_frame().unwrap().is_none());

    // a frame header that is not "FRAME"
    let mut bad = y4m("YUV4MPEG2 W4 H2 C420", &[]);
    bad.extend_from_slice(b"XXXXX\n");
    bad.extend(frame_420(0));
    let path = write(&dir, "bad.y4m", &bad);
    let mut loader = YuvLoader::open(&path, None).unwrap();
    assert!(matches!(
        loader.read_frame(),
        Err(YuvLoaderError::InvalidFormat)
    ));
}

#[test]
fn seeking_lands_on_the_requested_frame_in_raw_and_y4m_files() {
    let frames: Vec<Vec<u8>> = (0..4).map(|i| frame_420(i * 20)).collect();
    let dir = TempDir::new().unwrap();
    let raw = write(&dir, "clip.yuv", &frames.concat());
    let y4m_path = write(
        &dir,
        "clip.y4m",
        &y4m("YUV4MPEG2 W4 H2 F30:1 C420", &frames),
    );
    for (path, p) in [
        (
            raw,
            Some(params(4, 2, ChromaSubsampling::Yuv420, BitDepth::Bit8)),
        ),
        (y4m_path, None),
    ] {
        let mut loader = YuvLoader::open(&path, p).unwrap();
        let y_of = |l: &mut YuvLoader| l.read_frame().unwrap().unwrap().y_plane.to_vec();
        loader.seek_to_frame(2).unwrap(); // forward
        assert_eq!(loader.current_frame_index(), 2);
        assert_eq!(y_of(&mut loader), frames[2][..8], "{path:?}");
        loader.seek_to_frame(0).unwrap(); // backward
        assert_eq!(y_of(&mut loader), frames[0][..8], "{path:?}");
        loader.seek_to_frame(3).unwrap();
        assert_eq!(y_of(&mut loader), frames[3][..8], "{path:?}");
        loader.seek_to_frame(1).unwrap(); // backward again, not from the start
        assert_eq!(y_of(&mut loader), frames[1][..8], "{path:?}");
        // seeking to where it already is changes nothing
        let at = loader.current_frame_index();
        loader.seek_to_frame(at).unwrap();
        assert_eq!(loader.current_frame_index(), at);
    }
}

#[test]
fn seeking_past_the_end_of_a_y4m_file_is_an_error() {
    let dir = TempDir::new().unwrap();
    let path = write(
        &dir,
        "clip.y4m",
        &y4m("YUV4MPEG2 W4 H2 C420", &[frame_420(0), frame_420(1)]),
    );
    let mut loader = YuvLoader::open(&path, None).unwrap();
    assert!(loader.seek_to_frame(5).is_err());
}

#[test]
fn paths_are_checked_before_anything_is_read() {
    let dir = TempDir::new().unwrap();
    let p = params(4, 2, ChromaSubsampling::Yuv420, BitDepth::Bit8);
    // extension
    let path = write(&dir, "clip.mp4", &frame_420(0));
    assert!(matches!(
        YuvLoader::open(&path, Some(p.clone())),
        Err(YuvLoaderError::InvalidExtension(ext, _)) if ext == "mp4"
    ));
    // missing file
    assert!(matches!(
        YuvLoader::open(dir.path().join("missing.yuv"), Some(p.clone())),
        Err(YuvLoaderError::PathNotFound(_))
    ));
    // parent-directory components
    let traversal = dir.path().join("sub").join("..").join("clip.yuv");
    assert!(matches!(
        YuvLoader::open(&traversal, Some(p)),
        Err(YuvLoaderError::PathTraversal(_))
    ));
}

/// Frames of `width` x `height` 4:2:0, 8 bit, every byte `frame index * 31 + position` (mod 256).
fn frames_420(width: usize, height: usize, count: usize) -> Vec<Vec<u8>> {
    let len = width * height + 2 * width.div_ceil(2) * height.div_ceil(2);
    (0..count)
        .map(|f| (0..len).map(|i| (f * 31 + i) as u8).collect())
        .collect()
}

/// Frames bigger than the reader's 8 KiB buffer: every frame comes back whole, in raw and Y4M
/// files alike. `read_frame` reads the Y plane with one `read`, which a `BufReader` answers with
/// what is left in its buffer, so from the second frame on a frame of more than a few KiB comes
/// back short (`FrameSizeMismatch`).
#[test]
#[ignore = "#1056"]
fn frames_bigger_than_the_read_buffer_come_back_whole() {
    let dir = TempDir::new().unwrap();
    let frames = frames_420(64, 64, 3); // 6144 bytes a frame
    let raw = write(&dir, "big.yuv", &frames.concat());
    let y4m_path = write(&dir, "big.y4m", &y4m("YUV4MPEG2 W64 H64 C420", &frames));
    for (path, p) in [
        (
            raw,
            Some(params(64, 64, ChromaSubsampling::Yuv420, BitDepth::Bit8)),
        ),
        (y4m_path, None),
    ] {
        let mut loader = YuvLoader::open(&path, p).unwrap();
        for (i, f) in frames.iter().enumerate() {
            let got = loader
                .read_frame()
                .unwrap_or_else(|e| panic!("{path:?} frame {i}: {e}"));
            assert_eq!(&*got.unwrap().y_plane, &f[..64 * 64], "{path:?} frame {i}");
        }
        assert!(loader.read_frame().unwrap().is_none());
    }
}

/// What `read_frame` does today with frames bigger than its buffer (see the ignored test above,
/// #1056): the second frame of a 64x64 Y4M file is a size mismatch.
#[test]
fn a_second_big_y4m_frame_is_read_short_today() {
    let dir = TempDir::new().unwrap();
    let frames = frames_420(64, 64, 2);
    let path = write(&dir, "big.y4m", &y4m("YUV4MPEG2 W64 H64 C420", &frames));
    let mut loader = YuvLoader::open(&path, None).unwrap();
    assert_eq!(
        &*loader.read_frame().unwrap().unwrap().y_plane,
        &frames[0][..4096]
    );
    assert!(matches!(
        loader.read_frame(),
        Err(YuvLoaderError::FrameSizeMismatch { expected: 4096, actual }) if actual < 4096
    ));
}

#[test]
fn y4m_header_fields_at_their_edges() {
    let dir = TempDir::new().unwrap();
    let open = |name: &str, header: &str| {
        let path = write(&dir, name, &y4m(header, &[]));
        YuvLoader::open(&path, None)
    };
    // a frame rate that does not parse falls back field by field; one with no ':' is ignored
    let p = open("f1.y4m", "YUV4MPEG2 W2 H2 Fx:y")
        .unwrap()
        .params()
        .clone();
    assert_eq!(p.frame_rate, (25, 1));
    let p = open("f2.y4m", "YUV4MPEG2 W2 H2 F50:z")
        .unwrap()
        .params()
        .clone();
    assert_eq!(p.frame_rate, (50, 1));
    let p = open("f3.y4m", "YUV4MPEG2 W2 H2 F60")
        .unwrap()
        .params()
        .clone();
    assert_eq!(p.frame_rate, (25, 1));
    // a zero denominator is taken as written
    let p = open("f4.y4m", "YUV4MPEG2 W2 H2 F30:0")
        .unwrap()
        .params()
        .clone();
    assert_eq!(p.frame_rate, (30, 0));
    // the other 4:2:0 siting tags, and unknown tags (interlace, aspect, comment) are skipped
    for (i, tag) in ["420", "420mpeg2", "420paldv"].iter().enumerate() {
        let header = format!("YUV4MPEG2 W2 H2 Ip A1:1 XCOMMENT C{tag}");
        let p = open(&format!("c{i}.y4m"), &header)
            .unwrap()
            .params()
            .clone();
        assert_eq!(p.chroma_subsampling, ChromaSubsampling::Yuv420, "{tag}");
        assert_eq!(p.bit_depth, BitDepth::Bit8, "{tag}");
    }
    // a bad height, a zero size and a signature without the space after it
    assert!(matches!(
        open("h.y4m", "YUV4MPEG2 W2 Hx"),
        Err(YuvLoaderError::InvalidY4mHeader(m)) if m.contains("height")
    ));
    assert!(matches!(
        open("z.y4m", "YUV4MPEG2 W0 H2"),
        Err(YuvLoaderError::InvalidY4mHeader(m)) if m.contains("width or height")
    ));
    assert!(matches!(
        open("s.y4m", "YUV4MPEG2"),
        Err(YuvLoaderError::InvalidY4mHeader(m)) if m.contains("YUV4MPEG2")
    ));
    // an empty file has no signature either
    let path = write(&dir, "empty.y4m", b"");
    assert!(matches!(
        YuvLoader::open(&path, None),
        Err(YuvLoaderError::InvalidY4mHeader(_))
    ));
    // high bit depth is only read for 4:2:0: 4:2:2 and 4:4:4 at 10 bits are refused (#1056)
    for tag in ["422p10", "444p10", "444p12", "mono10"] {
        let header = format!("YUV4MPEG2 W2 H2 C{tag}");
        assert!(
            matches!(
                open(&format!("{tag}.y4m"), &header),
                Err(YuvLoaderError::UnsupportedChromaSubsampling(c)) if c == tag
            ),
            "{tag}"
        );
    }
}

#[test]
fn a_y4m_frame_header_without_data_is_the_end_of_the_file() {
    let dir = TempDir::new().unwrap();
    let mut bytes = y4m("YUV4MPEG2 W4 H2 C420", &[frame_420(0)]);
    bytes.extend_from_slice(b"FRAME\n");
    let path = write(&dir, "clip.y4m", &bytes);
    let mut loader = YuvLoader::open(&path, None).unwrap();
    assert!(loader.read_frame().unwrap().is_some());
    assert!(loader.read_frame().unwrap().is_none());
    assert_eq!(loader.current_frame_index(), 1);
}

#[test]
fn a_raw_seek_past_the_end_reads_nothing() {
    let dir = TempDir::new().unwrap();
    let path = write(&dir, "clip.yuv", &[frame_420(0), frame_420(9)].concat());
    let mut loader = YuvLoader::open(
        &path,
        Some(params(4, 2, ChromaSubsampling::Yuv420, BitDepth::Bit8)),
    )
    .unwrap();
    // raw seeks are computed, not read: past the end is not an error, the next read is EOF
    loader.seek_to_frame(7).unwrap();
    assert_eq!(loader.current_frame_index(), 7);
    assert!(loader.read_frame().unwrap().is_none());
    // and back to a real frame
    loader.seek_to_frame(1).unwrap();
    assert_eq!(
        &*loader.read_frame().unwrap().unwrap().y_plane,
        &frame_420(9)[..8]
    );
}

#[test]
fn file_parameters_size_every_layout_and_depth() {
    for (chroma, depth, w, h, y, uv) in [
        (
            ChromaSubsampling::Yuv420,
            BitDepth::Bit8,
            5u32,
            3u32,
            15usize,
            6usize,
        ),
        (ChromaSubsampling::Yuv420, BitDepth::Bit12, 5, 3, 30, 12),
        (ChromaSubsampling::Yuv422, BitDepth::Bit8, 5, 3, 15, 9),
        (ChromaSubsampling::Yuv422, BitDepth::Bit10, 5, 3, 30, 18),
        (ChromaSubsampling::Yuv444, BitDepth::Bit8, 5, 3, 15, 15),
        (ChromaSubsampling::Mono, BitDepth::Bit10, 5, 3, 30, 0),
    ] {
        let p = params(w, h, chroma, depth);
        assert_eq!(p.y_plane_size(), y, "{chroma:?} {depth:?}");
        assert_eq!(p.uv_plane_size(), uv, "{chroma:?} {depth:?}");
        assert_eq!(p.frame_size_bytes(), y + 2 * uv, "{chroma:?} {depth:?}");
    }
    assert_eq!(
        [BitDepth::Bit8, BitDepth::Bit10, BitDepth::Bit12]
            .map(|d| (d.bits(), d.bytes_per_sample())),
        [(8, 1), (10, 2), (12, 2)]
    );
    // the largest u32 size does not overflow on a 64-bit host
    let p = params(
        u32::MAX,
        u32::MAX,
        ChromaSubsampling::Yuv420,
        BitDepth::Bit8,
    );
    assert_eq!(p.y_plane_size(), (u32::MAX as usize) * (u32::MAX as usize));
}

#[test]
fn path_checks_at_their_edges() {
    let dir = TempDir::new().unwrap();
    let p = params(4, 2, ChromaSubsampling::Yuv420, BitDepth::Bit8);
    // extensions are matched without case, and a Y4M one picks the Y4M reader
    let path = write(&dir, "CLIP.YUV", &frame_420(0));
    assert!(YuvLoader::open(&path, Some(p.clone())).is_ok());
    let path = write(&dir, "CLIP.Y4M", &y4m("YUV4MPEG2 W4 H2", &[frame_420(3)]));
    let mut loader = YuvLoader::open(&path, None).unwrap();
    assert_eq!(
        &*loader.read_frame().unwrap().unwrap().y_plane,
        &frame_420(3)[..8]
    );
    // no extension at all
    let path = write(&dir, "clip", &frame_420(0));
    assert!(matches!(
        YuvLoader::open(&path, Some(p.clone())),
        Err(YuvLoaderError::InvalidExtension(ext, _)) if ext.is_empty()
    ));
    // a relative path is resolved against the working directory (which has no such file)
    assert!(matches!(
        YuvLoader::open("no_such_dir_u05/clip.yuv", Some(p.clone())),
        Err(YuvLoaderError::PathNotFound(_))
    ));
    // ".." anywhere in the path is refused, even inside a file name (#1056)
    let path = write(&dir, "clip..v2.yuv", &frame_420(0));
    assert!(matches!(
        YuvLoader::open(&path, Some(p)),
        Err(YuvLoaderError::PathTraversal(_))
    ));
}

bitvue_test_alloc::install!();
