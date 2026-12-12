//! `-o`: decode AV1 to raw YUV/Y4M and write it to disk.

use super::extract::FrameRecord;
use super::{codec_name, Codec, DecodeConfig};
use anyhow::{Context, Result};
use bitvue_av1_codec::sequence::ChromaSamplePosition;
use bitvue_av1_codec::{parse_all_obus, parse_ivf_frames, parse_sequence_header, ObuType};
use bitvue_decode::decoder::ChromaFormat;
use std::fs::File;
use std::io::Write as IoWrite;

// ─── YUV / Y4M dump ───────────────────────────────────────────────────────────

pub(super) fn do_yuv_dump(
    cfg: &DecodeConfig,
    file_data: &[u8],
    records: &[FrameRecord],
    codec: Codec,
) -> Result<()> {
    if !matches!(codec, Codec::Av1) {
        println!(
            "Note: YUV dump is only available for AV1 (decoded via dav1d). \
             Got {}.",
            codec_name(codec)
        );
        return Ok(());
    }

    // --film-grain: output both pre-grain and post-grain YUV streams.
    if cfg.film_grain {
        let base = cfg
            .output
            .clone()
            .unwrap_or_else(|| cfg.file.with_extension(""));
        let stem = base.file_stem().unwrap_or_default().to_string_lossy();
        let parent = base.parent().unwrap_or_else(|| std::path::Path::new("."));

        let pre_path = parent.join(format!("{}.pre_grain.yuv", stem));
        let post_path = parent.join(format!("{}.post_grain.yuv", stem));

        println!("Film grain — decoding pre-grain frames…");
        let pre_decoded = decode_av1_yuv_with_grain(file_data, records.len(), false)?;
        write_yuv_frames(&pre_decoded, &pre_path, cfg, file_data)?;
        println!(
            "Wrote {} pre-grain frame(s) to {}",
            pre_decoded.len(),
            pre_path.display()
        );

        println!("Film grain — decoding post-grain frames…");
        let post_decoded = decode_av1_yuv_with_grain(file_data, records.len(), true)?;
        write_yuv_frames(&post_decoded, &post_path, cfg, file_data)?;
        println!(
            "Wrote {} post-grain frame(s) to {}",
            post_decoded.len(),
            post_path.display()
        );
        return Ok(());
    }

    let decoded = decode_av1_yuv(file_data, records.len())?;
    if decoded.is_empty() {
        anyhow::bail!("No frames decoded");
    }

    let output_path = cfg
        .output
        .clone()
        .unwrap_or_else(|| cfg.file.with_extension(if cfg.y4m { "y4m" } else { "yuv" }));

    write_yuv_frames(&decoded, &output_path, cfg, file_data)?;

    println!(
        "Wrote {} frame(s) to {}",
        decoded.len(),
        output_path.display()
    );
    Ok(())
}

// ─── AV1 decode helpers ───────────────────────────────────────────────────────

/// One decoded picture: its planes back to back (Y, then U and V unless monochrome), each
/// `width` samples wide with no stride padding, 2 bytes per sample above 8 bits.
struct YuvFrame {
    data: Vec<u8>,
    width: usize,
    height: usize,
    bit_depth: u8,
    chroma: ChromaFormat,
}

type YuvFrames = Vec<YuvFrame>;

/// Decode AV1 IVF → one [`YuvFrame`] per shown frame.
fn decode_av1_yuv(data: &[u8], limit: usize) -> Result<YuvFrames> {
    use bitvue_decode::Av1Decoder;
    let (_hdr, frames) = parse_ivf_frames(data).map_err(|e| anyhow::anyhow!("IVF error: {}", e))?;
    let mut dec = Av1Decoder::new().map_err(|e| anyhow::anyhow!("Decoder init: {}", e))?;
    let mut out: YuvFrames = Vec::new();

    for f in &frames {
        dec.send_data_owned(f.data.clone(), f.timestamp as i64)
            .map_err(|e| anyhow::anyhow!("Decode send: {}", e))?;
        drain_frames_yuv(&mut dec, &mut out);
        if out.len() >= limit {
            break;
        }
    }
    if out.len() < limit {
        drain_frames_yuv_at_eos(&mut dec, &mut out)?;
    }
    // Each send drains every frame the decoder has ready, so `out` can overshoot `limit`.
    out.truncate(limit);
    Ok(out)
}

fn push_yuv_frame(f: &bitvue_decode::DecodedFrame, out: &mut YuvFrames) {
    let mut combined = f.y_plane.to_vec();
    if let Some(ref u) = f.u_plane {
        combined.extend_from_slice(u);
    }
    if let Some(ref v) = f.v_plane {
        combined.extend_from_slice(v);
    }
    out.push(YuvFrame {
        data: combined,
        width: f.width as usize,
        height: f.height as usize,
        bit_depth: f.bit_depth,
        chroma: f.chroma_format,
    });
}

fn drain_frames_yuv(dec: &mut bitvue_decode::Av1Decoder, out: &mut YuvFrames) {
    while let Ok(f) = dec.get_frame() {
        push_yuv_frame(&f, out);
    }
}

/// Not dec.flush() -- see bitvue_decode::Av1Decoder::drain_decoder_frames' doc: flush() clears
/// dav1d's internal state (for seeking) instead of draining buffered frames, which silently
/// dropped every frame on streams shorter than dav1d's thread-pipeline depth.
fn drain_frames_yuv_at_eos(dec: &mut bitvue_decode::Av1Decoder, out: &mut YuvFrames) -> Result<()> {
    let mut remaining = Vec::new();
    dec.drain_decoder_frames(&mut remaining)
        .map_err(|e| anyhow::anyhow!("Decode drain: {}", e))?;
    for f in &remaining {
        push_yuv_frame(f, out);
    }
    Ok(())
}

// ─── Film-grain helpers ───────────────────────────────────────────────────────

/// Decode AV1 IVF with explicit film-grain control.
fn decode_av1_yuv_with_grain(data: &[u8], limit: usize, apply_grain: bool) -> Result<YuvFrames> {
    use bitvue_decode::Av1Decoder;
    let (_hdr, frames) = parse_ivf_frames(data).map_err(|e| anyhow::anyhow!("IVF error: {}", e))?;
    let mut dec = Av1Decoder::new_with_apply_grain(apply_grain)
        .map_err(|e| anyhow::anyhow!("Decoder init: {}", e))?;
    let mut out: YuvFrames = Vec::new();

    for f in &frames {
        dec.send_data_owned(f.data.clone(), f.timestamp as i64)
            .map_err(|e| anyhow::anyhow!("Decode send: {}", e))?;
        drain_frames_yuv(&mut dec, &mut out);
        if out.len() >= limit {
            break;
        }
    }
    if out.len() < limit {
        drain_frames_yuv_at_eos(&mut dec, &mut out)?;
    }
    // Each send drains every frame the decoder has ready, so `out` can overshoot `limit`.
    out.truncate(limit);
    Ok(out)
}

/// Write a decoded YUV frame list to `path`, honouring the y4m and
/// dump_bitdepth settings from `cfg`.
fn write_yuv_frames(
    decoded: &[YuvFrame],
    path: &std::path::Path,
    cfg: &DecodeConfig,
    file_data: &[u8],
) -> Result<()> {
    let Some(first) = decoded.first() else {
        return Ok(());
    };
    let mut out =
        File::create(path).with_context(|| format!("Cannot create output: {}", path.display()))?;

    // No --dump-bitdepth: the decoded bit depth (#855; it used to default to 8).
    let target_bd = cfg.dump_bitdepth;
    if let Some(bd) = target_bd {
        if !matches!(bd, 8 | 10 | 12) {
            anyhow::bail!("--dump-bitdepth must be 8, 10 or 12, got {bd}");
        }
    }
    if cfg.y4m {
        writeln!(
            out,
            "{}",
            y4m_header(first, target_bd, chroma_sample_position(file_data))
        )?;
    }

    for (i, frame) in decoded.iter().enumerate() {
        if cfg.y4m {
            out.write_all(b"FRAME\n")?;
        }
        write_frame(&mut out, frame, target_bd).with_context(|| format!("frame {i}"))?;
        if (i + 1) % 100 == 0 {
            eprintln!("  Dumped {} frames…", i + 1);
        }
    }
    Ok(())
}

/// Bit depth of the written samples: a `--dump-bitdepth` below the decoded depth reduces to it,
/// anything else (none, equal, or above: no upshift) writes the samples as decoded.
fn output_bit_depth(src_bd: u8, target_bd: Option<u8>) -> u8 {
    match target_bd {
        Some(t) if t < src_bd => t,
        _ => src_bd,
    }
}

/// Reduces LE 16-bit samples of `src_bd` bits to `out_bd` bits by truncation, `v >> (src_bd -
/// out_bd)`, one byte per sample at 8 bits and LE 16-bit above (#855: it used to keep the high
/// byte, `v >> 8`). Truncation is what `aomdec --output-bit-depth` does (10->8, 12->8 and 12->10
/// all match it byte for byte); dav1d has no such option, and FFmpeg's swscale dithers.
fn reduce_plane(plane: &[u8], src_bd: u8, out_bd: u8) -> Vec<u8> {
    let shift = src_bd - out_bd;
    let samples = plane
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&c| u16::from_le_bytes(c) >> shift);
    if out_bd == 8 {
        samples.map(|v| v as u8).collect()
    } else {
        samples.flat_map(u16::to_le_bytes).collect()
    }
}

/// Sample counts of the Y, U and V planes, from the frame's own chroma layout (#814): 4:2:2 and
/// 4:4:4 used to be cut as 4:2:0, and monochrome has no chroma planes at all.
fn plane_samples(chroma: ChromaFormat, width: usize, height: usize) -> [usize; 3] {
    let (cw, ch) = chroma.plane_dims(width, height);
    [width * height, cw * ch, cw * ch]
}

/// Writes one frame's planes; a buffer that does not match its layout is an error, not a panic.
fn write_frame(out: &mut impl IoWrite, f: &YuvFrame, target_bd: Option<u8>) -> Result<()> {
    let bytes_per_sample = if f.bit_depth > 8 { 2 } else { 1 };
    let sizes = plane_samples(f.chroma, f.width, f.height).map(|n| n * bytes_per_sample);
    let expected: usize = sizes.iter().sum();
    if f.data.len() != expected {
        anyhow::bail!(
            "{}x{} {:?} {}-bit picture has {} bytes, expected {}",
            f.width,
            f.height,
            f.chroma,
            f.bit_depth,
            f.data.len(),
            expected
        );
    }
    let out_bd = output_bit_depth(f.bit_depth, target_bd);
    let mut offset = 0;
    for size in sizes {
        let plane = &f.data[offset..offset + size];
        if out_bd != f.bit_depth {
            out.write_all(&reduce_plane(plane, f.bit_depth, out_bd))?;
        } else {
            out.write_all(plane)?;
        }
        offset += size;
    }
    Ok(())
}

/// The Y4M `C` tag of a layout at the written bit depth, as dav1d's Y4M writer names it
/// (`tools/output/y4m2.c`): 8-bit 4:2:0 by chroma sample position (unknown and reserved are
/// `420jpeg`, vertical `420mpeg2`, colocated `420`), otherwise the layout plus `p10`/`p12`, and
/// `mono`/`mono10`/`mono12`.
fn y4m_colorspace(chroma: ChromaFormat, bit_depth: u8, csp: ChromaSamplePosition) -> String {
    let layout = match chroma {
        ChromaFormat::Yuv420 if bit_depth <= 8 => {
            return match csp {
                ChromaSamplePosition::Vertical => "420mpeg2",
                ChromaSamplePosition::Colocated => "420",
                ChromaSamplePosition::Unknown | ChromaSamplePosition::Reserved => "420jpeg",
            }
            .to_string();
        }
        ChromaFormat::Yuv420 => "420",
        ChromaFormat::Yuv422 => "422",
        ChromaFormat::Yuv444 => "444",
        ChromaFormat::Monochrome => "mono",
    };
    match (chroma, bit_depth) {
        (_, 0..=8) => layout.to_string(),
        (ChromaFormat::Monochrome, bd) => format!("mono{bd}"),
        (_, bd) => format!("{layout}p{bd}"),
    }
}

/// The stream header line, from the first frame's size, layout and written bit depth.
fn y4m_header(first: &YuvFrame, target_bd: Option<u8>, csp: ChromaSamplePosition) -> String {
    format!(
        "YUV4MPEG2 W{} H{} F30:1 Ip A0:0 C{}",
        first.width,
        first.height,
        y4m_colorspace(
            first.chroma,
            output_bit_depth(first.bit_depth, target_bd),
            csp
        )
    )
}

/// `chroma_sample_position` of the first sequence header in the IVF stream; `Unknown` when
/// there is none or it does not parse (only the 8-bit 4:2:0 Y4M tag depends on it).
fn chroma_sample_position(data: &[u8]) -> ChromaSamplePosition {
    let Ok((_, packets)) = parse_ivf_frames(data) else {
        return ChromaSamplePosition::Unknown;
    };
    packets
        .iter()
        .filter_map(|p| parse_all_obus(&p.data).ok())
        .flatten()
        .find(|obu| obu.header.obu_type == ObuType::SequenceHeader)
        .and_then(|obu| parse_sequence_header(&obu.payload).ok())
        .map_or(ChromaSamplePosition::Unknown, |sh| {
            sh.color_config.chroma_sample_position
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    const LAYOUTS: [ChromaFormat; 4] = [
        ChromaFormat::Monochrome,
        ChromaFormat::Yuv420,
        ChromaFormat::Yuv422,
        ChromaFormat::Yuv444,
    ];

    /// A frame whose Y, U and V samples are 1, 2 and 3 (low byte; high byte 0x80 + plane above
    /// 8 bits), so a plane split at the wrong offset shows in the output.
    fn frame(chroma: ChromaFormat, width: usize, height: usize, bit_depth: u8) -> YuvFrame {
        let mut data = Vec::new();
        for (i, n) in plane_samples(chroma, width, height).into_iter().enumerate() {
            let sample: &[u8] = if bit_depth > 8 {
                &[i as u8 + 1, 0x80 + i as u8]
            } else {
                &[i as u8 + 1]
            };
            data.extend(sample.repeat(n));
        }
        YuvFrame {
            data,
            width,
            height,
            bit_depth,
            chroma,
        }
    }

    fn written(f: &YuvFrame, target_bd: Option<u8>) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        write_frame(&mut out, f, target_bd)?;
        Ok(out)
    }

    #[test]
    fn plane_samples_round_chroma_up_and_drop_it_for_monochrome() {
        assert_eq!(plane_samples(ChromaFormat::Monochrome, 33, 17), [561, 0, 0]);
        assert_eq!(plane_samples(ChromaFormat::Yuv420, 33, 17), [561, 153, 153]);
        assert_eq!(plane_samples(ChromaFormat::Yuv422, 33, 17), [561, 289, 289]);
        assert_eq!(plane_samples(ChromaFormat::Yuv444, 33, 17), [561, 561, 561]);
        assert_eq!(plane_samples(ChromaFormat::Yuv420, 1, 1), [1, 1, 1]);
    }

    /// Every layout and size up to 9x9 (odd and even, 1-pixel edges) at 8 and 10 bits writes its
    /// buffer unchanged: the planes are split exactly where they were joined.
    #[test]
    fn every_layout_and_small_size_round_trips() {
        for chroma in LAYOUTS {
            for bd in [8, 10] {
                for w in 1..=9 {
                    for h in 1..=9 {
                        let f = frame(chroma, w, h, bd);
                        for target in [None, Some(bd)] {
                            assert_eq!(
                                written(&f, target).unwrap(),
                                f.data,
                                "{chroma:?} {w}x{h} {bd} {target:?}"
                            );
                        }
                    }
                }
            }
        }
    }

    /// A one-row monochrome frame of the given high-bit-depth samples.
    fn row(samples: &[u16], bit_depth: u8) -> YuvFrame {
        YuvFrame {
            data: samples.iter().flat_map(|v| v.to_le_bytes()).collect(),
            width: samples.len(),
            height: 1,
            bit_depth,
            chroma: ChromaFormat::Monochrome,
        }
    }

    fn le16(samples: &[u16]) -> Vec<u8> {
        samples.iter().flat_map(|v| v.to_le_bytes()).collect()
    }

    /// Reduction truncates, `v >> (src - out)`, at the edges of each range: 10->8 maps 0..=3 to 0
    /// and 1020..=1023 to 255, 12->8 and 12->10 likewise (aomdec `--output-bit-depth`). It used to
    /// keep the high byte, `v >> 8`, so 10-bit 1023 became 3 (#855).
    #[test]
    fn a_reduced_dump_truncates_each_sample() {
        let ten = [0, 1, 3, 4, 511, 512, 1019, 1020, 1023];
        assert_eq!(
            written(&row(&ten, 10), Some(8)).unwrap(),
            [0, 0, 0, 1, 127, 128, 254, 255, 255]
        );
        let twelve = [0, 3, 4, 15, 16, 2047, 2048, 4092, 4095];
        assert_eq!(
            written(&row(&twelve, 12), Some(8)).unwrap(),
            [0, 0, 0, 0, 1, 127, 128, 255, 255]
        );
        assert_eq!(
            written(&row(&twelve, 12), Some(10)).unwrap(),
            le16(&[0, 0, 1, 3, 4, 511, 512, 1023, 1023])
        );
    }

    /// Every plane is reduced, not just Y.
    #[test]
    fn a_reduced_dump_covers_every_plane() {
        let f = frame(ChromaFormat::Yuv422, 3, 1, 10);
        // Y, U, V samples are 0x8001, 0x8102, 0x8203: >> 2.
        assert_eq!(
            written(&f, Some(8)).unwrap(),
            [0x00, 0x00, 0x00, 0x40, 0x40, 0x80, 0x80]
        );
    }

    /// No `--dump-bitdepth`, or one at or above the decoded depth, writes the decoded samples:
    /// 10-bit by default (it used to default to 8, #855), and an 8-bit source is not upshifted.
    #[test]
    fn a_dump_without_a_lower_bit_depth_is_as_decoded() {
        let ten = row(&[0, 1, 1023], 10);
        assert_eq!(written(&ten, None).unwrap(), ten.data);
        assert_eq!(written(&ten, Some(12)).unwrap(), ten.data);
        let eight = frame(ChromaFormat::Yuv444, 2, 1, 8);
        assert_eq!(written(&eight, Some(10)).unwrap(), eight.data);
        assert_eq!(output_bit_depth(10, None), 10);
        assert_eq!(output_bit_depth(10, Some(10)), 10);
        assert_eq!(output_bit_depth(12, Some(10)), 10);
        assert_eq!(output_bit_depth(8, Some(10)), 8);
    }

    /// `--dump-bitdepth` other than 8, 10 or 12 is refused before anything is written.
    #[test]
    fn an_unsupported_dump_bit_depth_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let frames = [row(&[0, 1023], 10)];
        for (bd, ok) in [
            (0, false),
            (7, false),
            (8, true),
            (9, false),
            (10, true),
            (12, true),
            (16, false),
        ] {
            let cfg = DecodeConfig {
                dump_bitdepth: Some(bd),
                ..Default::default()
            };
            let path = dir.path().join(format!("{bd}.yuv"));
            assert_eq!(
                write_yuv_frames(&frames, &path, &cfg, &[]).is_ok(),
                ok,
                "{bd}"
            );
        }
    }

    /// A buffer one byte short or long of its layout is an error naming the layout (the
    /// monochrome case used to panic slicing a U plane that is not there, #814).
    #[test]
    fn a_buffer_that_does_not_match_its_layout_is_an_error() {
        for chroma in LAYOUTS {
            let mut f = frame(chroma, 33, 17, 8);
            f.data.push(0);
            let e = written(&f, Some(8)).unwrap_err().to_string();
            assert!(e.contains(&format!("{chroma:?}")), "{e}");
            f.data.truncate(f.data.len() - 2);
            assert!(written(&f, Some(8)).is_err(), "{chroma:?} short");
        }
        // A monochrome decode labelled 4:2:0: the old 4:2:0 assumption.
        let mut f = frame(ChromaFormat::Monochrome, 33, 17, 8);
        f.chroma = ChromaFormat::Yuv420;
        assert!(written(&f, None).is_err());
    }

    #[test]
    fn y4m_colorspace_follows_dav1d_s_names() {
        use ChromaFormat::*;
        use ChromaSamplePosition::*;
        let cases = [
            (Yuv420, 8, Unknown, "420jpeg"),
            (Yuv420, 8, Reserved, "420jpeg"),
            (Yuv420, 8, Vertical, "420mpeg2"),
            (Yuv420, 8, Colocated, "420"),
            (Yuv420, 10, Vertical, "420p10"),
            (Yuv420, 12, Unknown, "420p12"),
            (Yuv422, 8, Vertical, "422"),
            (Yuv422, 10, Unknown, "422p10"),
            (Yuv444, 8, Unknown, "444"),
            (Yuv444, 12, Unknown, "444p12"),
            (Monochrome, 8, Unknown, "mono"),
            (Monochrome, 10, Unknown, "mono10"),
            (Monochrome, 12, Unknown, "mono12"),
        ];
        for (chroma, bd, csp, tag) in cases {
            assert_eq!(
                y4m_colorspace(chroma, bd, csp),
                tag,
                "{chroma:?} {bd} {csp:?}"
            );
        }
    }

    /// The header names the written bit depth: a 10-bit source dumped at 8 bits is `420jpeg`.
    #[test]
    fn y4m_header_names_the_written_bit_depth() {
        let f = frame(ChromaFormat::Yuv420, 33, 17, 10);
        assert_eq!(
            y4m_header(&f, Some(8), ChromaSamplePosition::Unknown),
            "YUV4MPEG2 W33 H17 F30:1 Ip A0:0 C420jpeg"
        );
        assert_eq!(
            y4m_header(&f, None, ChromaSamplePosition::Unknown),
            "YUV4MPEG2 W33 H17 F30:1 Ip A0:0 C420p10"
        );
    }

    fn clip(name: &str) -> Vec<u8> {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test_data");
        std::fs::read(root.join(name)).unwrap()
    }

    /// An IVF whose one packet is a sequence header OBU.
    fn ivf_with(obu: &[u8]) -> Vec<u8> {
        let mut v = vec![0u8; 32];
        v[..4].copy_from_slice(b"DKIF");
        v[6] = 32;
        v[8..12].copy_from_slice(b"AV01");
        v.extend_from_slice(&(obu.len() as u32).to_le_bytes());
        v.extend_from_slice(&[0; 8]);
        v.extend_from_slice(obu);
        v
    }

    /// The sequence header OBUs of aomenc 3.15.3 `--chroma-sample-position=vertical` and
    /// `=colocated` on the 33x17 source (dav1d writes `C420mpeg2` and `C420` for them).
    #[test]
    fn a_signalled_chroma_sample_position_is_read() {
        let vertical = ivf_with(&[0x0a, 0x06, 0x18, 0x15, 0x20, 0x83, 0x60, 0x90]);
        let colocated = ivf_with(&[0x0a, 0x06, 0x18, 0x15, 0x20, 0x83, 0x61, 0x10]);
        assert_eq!(
            chroma_sample_position(&vertical),
            ChromaSamplePosition::Vertical
        );
        assert_eq!(
            chroma_sample_position(&colocated),
            ChromaSamplePosition::Colocated
        );
    }

    #[test]
    fn chroma_sample_position_comes_from_the_sequence_header() {
        // aomenc writes CSP_UNKNOWN (dav1d's header for these clips is C420jpeg).
        assert_eq!(
            chroma_sample_position(&clip("av1_aomenc_33x17_420.ivf")),
            ChromaSamplePosition::Unknown
        );
        // Not IVF, and an IVF with no packets: unknown, not an error.
        assert_eq!(
            chroma_sample_position(b"not an ivf"),
            ChromaSamplePosition::Unknown
        );
        let mut empty = ivf_with(&[]);
        empty.truncate(32);
        assert_eq!(
            chroma_sample_position(&empty),
            ChromaSamplePosition::Unknown
        );
        // A packet that is not a sequence header.
        assert_eq!(
            chroma_sample_position(&ivf_with(&[0x12, 0x00])),
            ChromaSamplePosition::Unknown
        );
    }
}
