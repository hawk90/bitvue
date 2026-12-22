//! Per-frame output of every decodable clip in `test_data/`, pinned (#648 safety net).
//!
//! Each line of `tests/fixtures/decode_golden/<decoder>.txt` is one decoded picture: its size,
//! bit depth, chroma format, timestamp, frame type, QP, the MD5 of its Y, U and V planes, the MD5
//! of the three planes back to back (`frame`) and the MD5 of `yuv_to_rgb` of it (`rgb`, the
//! strategy this CPU picks). A `FAIL` line is a packet failure or the call's error, with the
//! error's `Debug` form. Every clip is also decoded truncated (`#cut`: the first 3/5 of the file)
//! and with 64 bytes in its middle flipped (`#flip`), so the error paths are pinned as well.
//!
//! Oracle: the `frame` MD5 is what `ffmpeg -f framemd5` prints for a picture (planar, tightly
//! packed, 16-bit little-endian above 8 bits). Checked when the files were written (FFmpeg 9.1):
//!
//! | file | clips equal to FFmpeg, every picture | the rest |
//! |---|---|---|
//! | `av1.txt` | 58 of 63 (`-c:v libdav1d`) | the 5 with a failed packet: every picture FFmpeg gives is equal, FFmpeg stops sooner (`lossless_segq_mixed` and both `oversized` give none in either) |
//! | `ffmpeg.txt` | 18 of 32 | 4:4:4 / 4:2:2 / 10-bit / gray / GBR / full-range sources (this crate converts them to 8-bit 4:2:0 with its own swscale settings); `vp9_libvpx_576x32_resize` (FFmpeg rescales after the size change, 3 of 6 equal); `avc_x264_baseline_aso` (FFmpeg gives 16 pictures for 8: no arbitrary slice order); `hevc_x265_slices` (FFmpeg's own pictures 5 and 6 change with `-threads`); `hevc_synthetic_scc_headers` (refused) |
//! | `vvdec.txt` | 21 of 22 (FFmpeg's native VVC decoder) | `vvc_vtm_64x64_422_12bit_rext` (vvdec 3.3.0 refuses the 4:2:2 12-bit range extension stream, error -4; FFmpeg decodes its 2 pictures) |
//!
//! The rest is pinned to this crate's own output.
//!
//! `BITVUE_BLESS_GOLDEN=1 cargo test -p bitvue-decode --test decode_golden_test` rewrites the
//! files (with `--features ffmpeg,vvdec` for all three).

use bitvue_decode::decoder::{DecodeError, DecodedFrame};
use bitvue_decode::{yuv_to_rgb, Av1Decoder};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

bitvue_test_alloc::install!();

fn test_data() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test_data")
}

fn golden_path(decoder: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/decode_golden")
        .join(format!("{decoder}.txt"))
}

/// The clips in `test_data/` whose name matches `keep`, sorted.
fn clips(keep: impl Fn(&str) -> bool) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(test_data())
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|n| keep(n))
        .collect();
    names.sort();
    names
}

fn md5_hex(data: &[u8]) -> String {
    format!("{:x}", md5::compute(data))
}

/// The first 16 hex digits of the MD5: enough to tell a plane changed, half the file size.
fn md5_short(data: &[u8]) -> String {
    md5_hex(data)[..16].to_string()
}

/// The input variants every clip is decoded in: as is, cut, and with bytes flipped.
fn variants(data: &[u8]) -> [(&'static str, Vec<u8>); 3] {
    let cut = data[..data.len() * 3 / 5].to_vec();
    let mut flip = data.to_vec();
    let mid = flip.len() / 2;
    let end = (mid + 64).min(flip.len());
    for b in &mut flip[mid..end] {
        *b ^= 0x5A;
    }
    [("", data.to_vec()), ("#cut", cut), ("#flip", flip)]
}

fn frame_line(out: &mut String, clip: &str, index: usize, f: &DecodedFrame) {
    let u = f.u_plane.as_deref().unwrap_or(&[]);
    let v = f.v_plane.as_deref().unwrap_or(&[]);
    let mut all = Vec::with_capacity(f.y_plane.len() + u.len() + v.len());
    all.extend_from_slice(&f.y_plane);
    all.extend_from_slice(u);
    all.extend_from_slice(v);
    writeln!(
        out,
        "{clip} {index} {}x{} {}bit {:?} ts={} type={:?} qp={:?} strides={}/{}/{} y={} u={} v={} frame={} rgb={}",
        f.width,
        f.height,
        f.bit_depth,
        f.chroma_format,
        f.timestamp,
        f.frame_type,
        f.qp_avg,
        f.y_stride,
        f.u_stride,
        f.v_stride,
        md5_short(&f.y_plane),
        f.u_plane.as_deref().map_or("-".to_string(), md5_short),
        f.v_plane.as_deref().map_or("-".to_string(), md5_short),
        md5_hex(&all),
        md5_short(&yuv_to_rgb(f)),
    )
    .unwrap();
}

fn fail_line(out: &mut String, clip: &str, at: &str, error: &DecodeError) {
    writeln!(out, "{clip} FAIL {at} {error:?}").unwrap();
}

fn frames_lines(out: &mut String, clip: &str, result: Result<Vec<DecodedFrame>, DecodeError>) {
    match result {
        Ok(frames) => {
            for (i, f) in frames.iter().enumerate() {
                frame_line(out, clip, i, f);
            }
        }
        Err(e) => fail_line(out, clip, "call", &e),
    }
}

/// Compares `got` with the golden file of `decoder`, or writes it under `BITVUE_BLESS_GOLDEN`.
///
/// The file's first line names the library build that wrote it. Built against another one (CI
/// installs the distro's), only the pictures of the intact clips are compared when
/// `intact_portable` (a conforming decoder gives the same bytes for a valid stream whatever its
/// version; error messages and what a corrupt stream decodes to may change), else nothing.
///
/// `corrupt_deterministic` is false for a decoder whose output on a corrupt stream changes
/// between machines with the same library version (vvdec 3.3.0: a cut or bit-flipped clip gave
/// `vvdec error -4` on one macOS runner and nothing on another), so only its intact clips are
/// compared even with the same build.
fn check(
    decoder: &str,
    library: &str,
    intact_portable: bool,
    corrupt_deterministic: bool,
    got: &str,
) {
    let path = golden_path(decoder);
    let header = format!("# {library}");
    if std::env::var_os("BITVUE_BLESS_GOLDEN").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, format!("{header}\n{got}")).unwrap();
        return;
    }
    let want = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let same_build = want.lines().next() == Some(header.as_str());
    if !same_build && !intact_portable {
        eprintln!("{decoder}: golden written with another build than `{library}`, not compared");
        return;
    }
    let keep = |l: &&str| {
        let clip = l.split(' ').next().unwrap_or("");
        (same_build && corrupt_deterministic) || !(clip.contains('#') || l.contains(" FAIL "))
    };
    let want: Vec<&str> = want
        .lines()
        .filter(|l| !l.starts_with("# "))
        .filter(keep)
        .collect();
    let got: Vec<&str> = got.lines().filter(keep).collect();
    for (i, (g, w)) in got.iter().zip(&want).enumerate() {
        assert_eq!(g, w, "{decoder}: line {} differs", i + 1);
    }
    assert_eq!(got.len(), want.len(), "{decoder}: line count");
}

extern "C" {
    /// libdav1d's version string (linked through `bitvue-decode`'s `dav1d`).
    fn dav1d_version() -> *const std::ffi::c_char;
}

fn dav1d_build() -> String {
    // SAFETY: dav1d returns a static NUL-terminated string.
    let v = unsafe { std::ffi::CStr::from_ptr(dav1d_version()) };
    format!("dav1d {}", v.to_string_lossy())
}

/// The payloads of an IVF file's packets, concatenated.
fn ivf_payloads(data: &[u8]) -> Vec<u8> {
    let (mut pos, mut out) = (32usize, Vec::new());
    while pos + 12 <= data.len() {
        let size = u32::from_le_bytes(data[pos..pos + 4].try_into().unwrap()) as usize;
        out.extend_from_slice(&data[pos + 12..(pos + 12 + size).min(data.len())]);
        pos += 12 + size;
    }
    out
}

/// Every AV1 IVF clip through `Av1Decoder::decode_ivf_report` (frames and per-packet failures)
/// and the raw-OBU entry point `decode_all` on the cut and flipped inputs.
#[test]
fn av1_clips_decode_to_the_pinned_frames() {
    let mut out = String::new();
    for name in clips(|n| n.ends_with(".ivf") && (n.starts_with("av1_") || n == "sample_av1.ivf")) {
        let data = std::fs::read(test_data().join(&name)).unwrap();
        for (suffix, input) in variants(&data) {
            let clip = format!("{name}{suffix}");
            let mut decoder = Av1Decoder::new().unwrap();
            match decoder.decode_ivf_report(&input) {
                Ok(report) => {
                    for (i, f) in report.frames.iter().enumerate() {
                        frame_line(&mut out, &clip, i, f);
                    }
                    for failure in &report.failures {
                        let at = format!("packet={:?} ts={:?}", failure.packet, failure.timestamp);
                        fail_line(&mut out, &clip, &at, &failure.error);
                    }
                }
                Err(e) => fail_line(&mut out, &clip, "report", &e),
            }
        }
        // The packets' payloads back to back, without the IVF container: one raw OBU packet
        // (#847).
        let raw = format!("{name}#raw");
        let result = Av1Decoder::new().unwrap().decode_all(&ivf_payloads(&data));
        frames_lines(&mut out, &raw, result);
    }
    check("av1", &dav1d_build(), true, true, &out);
}

#[cfg(feature = "ffmpeg")]
mod ffmpeg {
    use super::*;
    use bitvue_decode::traits::Decoder;
    use bitvue_decode::{H264Decoder, HevcDecoder, Vp9Decoder};

    extern "C" {
        fn avcodec_version() -> u32;
        fn swscale_version() -> u32;
    }

    /// IVF packets sent one by one, the end of the stream flushed: what `decode_all` does not
    /// do for VP9 (a VP9 IVF is not an Annex B stream).
    fn decode_ivf(
        decoder: &mut dyn Decoder,
        data: &[u8],
    ) -> Result<Vec<DecodedFrame>, DecodeError> {
        let (mut pos, mut frames) = (32usize, Vec::new());
        while pos + 12 <= data.len() {
            let size = u32::from_le_bytes(data[pos..pos + 4].try_into().unwrap()) as usize;
            let end = (pos + 12 + size).min(data.len());
            decoder.send_data(&data[pos + 12..end], None)?;
            while let Ok(f) = decoder.get_frame() {
                frames.push(f);
            }
            pos += 12 + size;
        }
        decoder.flush();
        loop {
            match decoder.get_frame() {
                Ok(f) => frames.push(f),
                Err(DecodeError::NoFrame) => break,
                Err(e) => return Err(e),
            }
        }
        Ok(frames)
    }

    /// `decode_all` leaves the pictures libavcodec still holds for reordering; the end of the
    /// stream is flushed as `ffmpeg_test.rs` does.
    fn decode_all_and_flush(
        decoder: &mut dyn Decoder,
        data: &[u8],
    ) -> Result<Vec<DecodedFrame>, DecodeError> {
        let mut frames = decoder.decode_all(data)?;
        decoder.flush();
        frames.extend(decoder.collect_frames()?);
        Ok(frames)
    }

    #[test]
    fn ffmpeg_clips_decode_to_the_pinned_frames() {
        let mut out = String::new();
        let h264 = |n: &str| n.ends_with(".h264") || n == "sample_h264.264";
        let hevc = |n: &str| n.ends_with(".hevc") || n == "sample_hevc.265";
        let vp9 = |n: &str| n.starts_with("vp9_") && n.ends_with(".ivf") || n == "sample_vp9.ivf";
        for name in clips(|n| h264(n) || hevc(n) || vp9(n)) {
            let data = std::fs::read(test_data().join(&name)).unwrap();
            for (suffix, input) in variants(&data) {
                let clip = format!("{name}{suffix}");
                let result = if h264(&name) {
                    decode_all_and_flush(&mut H264Decoder::new().unwrap(), &input)
                } else if hevc(&name) {
                    decode_all_and_flush(&mut HevcDecoder::new().unwrap(), &input)
                } else {
                    decode_ivf(&mut Vp9Decoder::new().unwrap(), &input)
                };
                frames_lines(&mut out, &clip, result);
            }
        }
        let dotted = |v: u32| format!("{}.{}.{}", v >> 16, (v >> 8) & 0xFF, v & 0xFF);
        // SAFETY: plain version getters of the linked libraries.
        let (codec, scale) = unsafe { (avcodec_version(), swscale_version()) };
        let build = format!("libavcodec {} libswscale {}", dotted(codec), dotted(scale));
        check("ffmpeg", &build, false, true, &out);
    }
}

#[cfg(feature = "vvdec")]
mod vvdec {
    use super::*;
    use bitvue_decode::traits::Decoder;
    use bitvue_decode::VvcDecoder;

    #[test]
    fn vvc_clips_decode_to_the_pinned_frames() {
        let mut out = String::new();
        let mut inputs: Vec<(String, PathBuf)> = clips(|n| n.ends_with(".266"))
            .into_iter()
            .map(|n| (n.clone(), test_data().join(n)))
            .collect();
        let fixture = "sample_176x144_9f_10bit.266";
        inputs.push((
            fixture.to_string(),
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures/vvc")
                .join(fixture),
        ));
        for (name, path) in inputs {
            let data = std::fs::read(path).unwrap();
            for (suffix, input) in variants(&data) {
                let clip = format!("{name}{suffix}");
                let result = VvcDecoder::new().unwrap().decode_all(&input);
                frames_lines(&mut out, &clip, result);
            }
        }
        let build = format!("vvdec {}", bitvue_decode::vvdec::vvdec_version());
        check("vvdec", &build, true, false, &out);
    }
}

/// `validate_frame`'s answer, error variant and message included, for each way a frame can be
/// wrong (the tests elsewhere only ask `is_err`).
#[test]
fn validate_frame_answers_are_pinned() {
    use bitvue_decode::decoder::{validate_frame, ChromaFormat};
    let frame =
        |w: u32, h: u32, depth: u8, y: usize, u: Option<usize>, v: Option<usize>| DecodedFrame {
            width: w,
            height: h,
            bit_depth: depth,
            y_plane: vec![0u8; y].into(),
            y_stride: w as usize,
            u_plane: u.map(|n| vec![0u8; n].into()),
            u_stride: 0,
            v_plane: v.map(|n| vec![0u8; n].into()),
            v_stride: 0,
            timestamp: 0,
            frame_type: None,
            qp_avg: None,
            chroma_format: ChromaFormat::Yuv420,
        };
    let cases = [
        (frame(0, 4, 8, 0, None, None), "Err(UnsupportedFormat)"),
        (frame(4, 0, 8, 0, None, None), "Err(UnsupportedFormat)"),
        (frame(4, 4, 8, 15, None, None), "Err(UnsupportedFormat)"),
        (frame(4, 4, 10, 16, None, None), "Err(UnsupportedFormat)"),
        (frame(4, 4, 8, 16, None, None), "Ok(())"),
        (frame(4, 4, 9, 32, None, None), "Ok(())"),
        (frame(5, 3, 8, 15, Some(6), Some(6)), "Ok(())"),
        (frame(5, 3, 8, 15, Some(9), Some(9)), "Ok(())"),
        (frame(5, 3, 8, 15, Some(15), Some(15)), "Ok(())"),
        (frame(5, 3, 10, 30, Some(12), Some(12)), "Ok(())"),
        (
            frame(5, 3, 10, 30, Some(6), Some(6)),
            "Err(Decode(\"Invalid U plane size: 6 (expected 4:2:0, 4:2:2, or 4:4:4)\"))",
        ),
        (
            frame(5, 3, 8, 15, Some(6), Some(7)),
            "Err(Decode(\"Invalid V plane size: 7 (expected 4:2:0, 4:2:2, or 4:4:4)\"))",
        ),
        (
            frame(5, 3, 8, 15, Some(6), Some(9)),
            "Err(Decode(\"U/V plane size mismatch: U=6, V=9\"))",
        ),
        (frame(5, 3, 8, 15, Some(1), None), "Ok(())"),
        (frame(5, 3, 8, 15, None, Some(1)), "Ok(())"),
    ];
    for (i, (f, want)) in cases.iter().enumerate() {
        assert_eq!(&format!("{:?}", validate_frame(f)), want, "case {i}");
    }
}

/// `yuv_to_rgb`'s fallbacks, pinned by length and MD5: a missing or short chroma plane or an
/// unsupported bit depth gives grey from luma, a frame too large gives a zeroed buffer (8K
/// itself still converts).
#[test]
fn yuv_to_rgb_fallbacks_are_pinned() {
    use bitvue_decode::decoder::ChromaFormat;
    let frame =
        |w: u32, h: u32, depth: u8, chroma, y: Vec<u8>, u: Option<Vec<u8>>, v: Option<Vec<u8>>| {
            DecodedFrame {
                width: w,
                height: h,
                bit_depth: depth,
                y_plane: y.into(),
                y_stride: w as usize,
                u_plane: u.map(Into::into),
                u_stride: 0,
                v_plane: v.map(Into::into),
                v_stride: 0,
                timestamp: 0,
                frame_type: None,
                qp_avg: None,
                chroma_format: chroma,
            }
        };
    let luma = vec![16u8, 80, 160, 235];
    let cases = [
        frame(
            2,
            2,
            8,
            ChromaFormat::Yuv420,
            luma.clone(),
            Some(vec![90]),
            None,
        ),
        frame(
            2,
            2,
            8,
            ChromaFormat::Yuv420,
            luma.clone(),
            None,
            Some(vec![90]),
        ),
        frame(
            2,
            2,
            8,
            ChromaFormat::Yuv422,
            luma.clone(),
            Some(vec![90]),
            Some(vec![200, 40]),
        ),
        frame(
            2,
            2,
            8,
            ChromaFormat::Yuv422,
            luma.clone(),
            None,
            Some(vec![200, 40]),
        ),
        frame(
            2,
            2,
            8,
            ChromaFormat::Yuv444,
            luma.clone(),
            Some(vec![90; 4]),
            None,
        ),
        frame(
            2,
            2,
            8,
            ChromaFormat::Yuv444,
            luma.clone(),
            Some(vec![90; 3]),
            Some(vec![9; 4]),
        ),
        frame(
            2,
            2,
            9,
            ChromaFormat::Yuv420,
            vec![0x34, 0x01, 0, 1, 7, 0, 0xFF, 1],
            Some(vec![0, 1]),
            Some(vec![0, 1]),
        ),
        frame(
            2,
            2,
            8,
            ChromaFormat::Yuv420,
            luma.clone(),
            Some(vec![90]),
            Some(vec![200]),
        ),
        frame(
            u32::MAX,
            u32::MAX,
            8,
            ChromaFormat::Monochrome,
            vec![],
            None,
            None,
        ),
        frame(7681, 4320, 8, ChromaFormat::Monochrome, vec![], None, None),
        // exactly the largest size converted (8K): luma 1 everywhere, not the zeroed buffer
        frame(
            7680,
            4320,
            8,
            ChromaFormat::Monochrome,
            vec![1; 7680 * 4320],
            None,
            None,
        ),
    ];
    let grey = "12 83df16bfc03859c7eada6d8be848a18e";
    let want = [
        grey,
        grey,
        grey,
        grey,
        grey,
        grey,
        "12 76d203d15b2f241d6ccf3a73ef5ddd8b",
        "12 8bc373899b19fb7a96ae9b758986f07d",
        "6220800 311265f5f5d99e2476a28ef28431a8ce",
        "99532800 a32578d35c74037f7a010f15d99f182b",
        "99532800 d80958edb7d1a0724059318695c7a5b1",
    ];
    for (i, (f, want)) in cases.iter().zip(want).enumerate() {
        let rgb = yuv_to_rgb(f);
        assert_eq!(format!("{} {}", rgb.len(), md5_hex(&rgb)), want, "case {i}");
    }
}
