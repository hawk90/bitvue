//! decode — batch decode with analysis flags
//!
//! Usage:
//!   bitvue decode <file> [-hevc|-av1|-vp9|-avc] [-frames N] [--md5] [--stats]
//!                        [-o out.yuv] [--y4m] [--psnr --reference ref.ivf]
//!                        [--regress] [--dump-bitdepth N] [--fast N]

use anyhow::{Context, Result};
use bitvue_formats::container::{detect_container_format, ContainerFormat};
use memmap2::MmapOptions;
use rayon::prelude::*;
use std::fs::File;
use std::io::Write as IoWrite;
use std::path::PathBuf;

mod extract;
mod psnr;
mod report;
mod yuv_dump;

use extract::{extract_frames, md5_hex};
use psnr::compute_psnr;
use report::{print_frame_table, print_hevc_nal_stats, print_stream_stats};
use yuv_dump::do_yuv_dump;

// ─── Public types ─────────────────────────────────────────────────────────────

/// The codec identifier shared by every crate (`bitvue_engine::Codec`); the user can force one
/// with `--codec-*` to override auto-detect.
pub use bitvue_engine::Codec;

/// Full configuration for the `decode` subcommand.
#[derive(Debug, Default)]
pub struct DecodeConfig {
    pub file: PathBuf,
    pub force_codec: Option<Codec>,
    pub max_frames: usize,
    pub md5: bool,
    pub stats: bool,
    pub stream_stats: bool,
    pub output: Option<PathBuf>,
    pub y4m: bool,
    pub dump: bool,
    pub dump_bitdepth: Option<u8>,
    pub regress: bool,
    pub display_order: bool,
    pub no_crop: bool,
    pub fast: u8,
    pub film_grain: bool,
    pub errors_file: Option<PathBuf>,
    pub psnr: bool,
    pub reference: Option<PathBuf>,
    /// Limit CPU instruction-set extensions used during decoding.
    /// Recognised tokens: "none", "sse2", "sse4", "avx2", "avx512".
    /// Passed through to the underlying decoder where supported.
    pub cpu_max_feature: Option<String>,
}

// ─── Entry point ─────────────────────────────────────────────────────────────

pub fn run(cfg: DecodeConfig) -> Result<()> {
    if !cfg.file.exists() {
        anyhow::bail!("File not found: {}", cfg.file.display());
    }

    // Memory-map the file — the OS pages in data on demand rather than
    // copying the entire file into the process heap upfront.  For multi-GB
    // files this avoids both the initial read latency and the peak RSS spike.
    //
    // SAFETY: The file is opened read-only.  We hold `_fh` alive alongside
    // `file_data` so that the mmap remains valid for the duration of `run`.
    let _fh =
        File::open(&cfg.file).with_context(|| format!("Cannot open: {}", cfg.file.display()))?;
    let file_data = unsafe { MmapOptions::new().map(&_fh) }
        .with_context(|| format!("Cannot mmap: {}", cfg.file.display()))?;

    let effective_codec = resolve_codec(&cfg, &file_data)?;
    if !cfg.regress {
        print_header(&cfg, file_data.len(), effective_codec);
    }

    // Pass want_md5=false; we compute MD5 in parallel below after extraction.
    let (mut records, parse_errors) = extract_frames(
        effective_codec,
        &file_data,
        frame_limit(cfg.max_frames),
        false,
    )?;

    // When --display-order is set, reorder frames by their PTS/POC so that
    // the frame table and statistics reflect presentation order rather than
    // the bitstream decode order (relevant for B-frame reordering in HEVC/AVC).
    if cfg.display_order {
        sort_display_order(&mut records);
    }
    if cfg.md5 {
        fill_md5(&mut records, &file_data);
    }

    if cfg.regress {
        report_regress(&cfg, records.len(), parse_errors);
        return Ok(());
    }

    print_frame_table(&records, cfg.md5);
    if cfg.stats || cfg.stream_stats {
        println!();
        print_stream_stats(&records, cfg.stream_stats);
        // HEVC-specific NAL unit type breakdown (--stream-stats only)
        if cfg.stream_stats && matches!(effective_codec, Codec::Hevc) {
            print_hevc_nal_stats(&file_data);
        }
    }

    if cfg.psnr {
        if let Some(ref ref_path) = cfg.reference {
            println!();
            compute_psnr(&cfg.file, ref_path, &records)?;
        } else {
            eprintln!("Warning: --psnr requires --reference <file>");
        }
    }

    if cfg.dump || cfg.output.is_some() || cfg.film_grain {
        println!();
        do_yuv_dump(&cfg, &file_data, &records, effective_codec)?;
    }

    write_error_log(&cfg, parse_errors)?;
    if parse_errors > 0 {
        eprintln!("\nWarning: {} parse error(s) encountered", parse_errors);
    }

    Ok(())
}

/// The `File:`/`Codec:`/`CPU:` lines above the frame table.
fn print_header(cfg: &DecodeConfig, file_len: usize, codec: Codec) {
    println!(
        "File:   {}  ({:.2} MB)",
        cfg.file.display(),
        file_len as f64 / 1_048_576.0
    );
    println!("Codec:  {}", codec_name(codec));
    if let Some(ref feat) = cfg.cpu_max_feature {
        println!("CPU:    max feature = {}", feat);
    }
}

/// `--frames N` as an extraction limit: 0 means all.
fn frame_limit(max_frames: usize) -> usize {
    if max_frames == 0 {
        usize::MAX
    } else {
        max_frames
    }
}

/// Each record's MD5, over its byte ranges in the file (`parts`, or the whole `offset..+size`).
///
/// rayon splits the slice across available CPU cores.  Each record already
/// carries (offset, size) so no synchronisation on the mmap'd file_data
/// is needed — reads are purely read-only and Mmap is Sync.
fn fill_md5(records: &mut [extract::FrameRecord], file_data: &[u8]) {
    records.par_iter_mut().for_each(|r| {
        let start = r.offset as usize;
        let whole = [(start, (start + r.size).min(file_data.len()))];
        let parts = if r.parts.is_empty() {
            &whole[..]
        } else {
            &r.parts
        };
        r.md5_hex = Some(md5_hex(parts.iter().map(|&(s, e)| &file_data[s..e])));
    });
}

/// `--regress`: one line, and exit code 1 (ending the process) on any parse error.
fn report_regress(cfg: &DecodeConfig, frames: usize, parse_errors: usize) {
    if parse_errors > 0 {
        eprintln!(
            "REGRESS: {} parse error(s) in {}",
            parse_errors,
            cfg.file.display()
        );
        std::process::exit(1);
    }
    println!("REGRESS OK: {} frames, 0 errors", frames);
}

/// `--errors <file>`: the parse error count, written only when there was one.
fn write_error_log(cfg: &DecodeConfig, parse_errors: usize) -> Result<()> {
    let Some(ref err_path) = cfg.errors_file else {
        return Ok(());
    };
    if parse_errors > 0 {
        let mut f = File::create(err_path)
            .with_context(|| format!("Cannot create error log: {}", err_path.display()))?;
        writeln!(
            f,
            "{} parse error(s) in {}",
            parse_errors,
            cfg.file.display()
        )?;
    }
    Ok(())
}

// ─── Codec resolution ─────────────────────────────────────────────────────────

/// The codec to decode as: `--codec-*` if given, else what the container says. A raw Annex B
/// stream says it in its NAL unit headers (H.264, H.265 and H.266 share the byte stream format,
/// #965), or failing that in its file extension ([`crate::commands::annex_b_codec`]); a file of
/// unknown container is read as one when it starts with a start code (an H.266 stream: the
/// container check knows only H.264 and H.265 NAL unit types).
///
/// A codec that cannot be told is an error, not a guess: decoding with the wrong one only
/// produces misleading parse errors further on.
fn resolve_codec(cfg: &DecodeConfig, data: &[u8]) -> Result<Codec> {
    if let Some(forced) = cfg.force_codec {
        return Ok(forced);
    }
    let container = detect_container_format(&cfg.file).unwrap_or(ContainerFormat::Unknown);
    let detected = match container {
        ContainerFormat::IVF => data
            .get(8..12)
            .and_then(|fourcc| <&[u8; 4]>::try_from(fourcc).ok())
            .and_then(Codec::from_ivf_fourcc),
        ContainerFormat::AnnexB => crate::commands::annex_b_codec(&cfg.file, data),
        ContainerFormat::Unknown if crate::commands::starts_with_start_code(data) => {
            crate::commands::annex_b_codec(&cfg.file, data)
        }
        _ => None,
    };
    detected.ok_or_else(|| {
        anyhow::anyhow!(
            "Cannot tell the codec of {}; pass it with --av1, --hevc, --avc, --vp9, --vvc, --mpeg2 or --avs3",
            cfg.file.display()
        )
    })
}

pub(super) fn codec_name(c: Codec) -> &'static str {
    match c {
        Codec::Av1 => "AV1",
        Codec::Hevc => "HEVC/H.265",
        Codec::Avc => "AVC/H.264",
        Codec::Vp9 => "VP9",
        Codec::Vvc => "VVC/H.266",
        Codec::Mpeg2 => "MPEG-2 Video",
        Codec::Avs3 => "AVS3",
        Codec::JpegXs => "JPEG XS",
        Codec::Vc3 => "VC-3/DNxHD",
        Codec::Unknown => "Unknown",
    }
}

/// Presentation order: by (POC period, PTS/POC), since POC restarts at each IDR (#856); records
/// without a PTS keep their index. The sort is stable, so records of equal key (the slice
/// segments of one HEVC picture) stay in decode order. Indices are renumbered to the new order.
fn sort_display_order(records: &mut [extract::FrameRecord]) {
    records.sort_by_key(|r| (r.poc_period, r.pts.unwrap_or(r.index as i64)));
    for (new_idx, r) in records.iter_mut().enumerate() {
        r.index = new_idx;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg_for(name: &str, bytes: &[u8]) -> (tempfile::TempDir, DecodeConfig) {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(name);
        std::fs::write(&file, bytes).unwrap();
        (
            dir,
            DecodeConfig {
                file,
                ..Default::default()
            },
        )
    }

    fn ivf(fourcc: &[u8; 4]) -> Vec<u8> {
        let mut h = vec![0u8; 32];
        h[..4].copy_from_slice(b"DKIF");
        h[8..12].copy_from_slice(fourcc);
        h
    }

    #[test]
    fn an_ivf_names_its_codec() {
        let data = ivf(b"VP90");
        let (_d, cfg) = cfg_for("a.ivf", &data);
        assert_eq!(resolve_codec(&cfg, &data).unwrap(), Codec::Vp9);
    }

    #[test]
    fn an_unknown_fourcc_is_an_error() {
        let data = ivf(b"XXXX");
        let (_d, cfg) = cfg_for("a.ivf", &data);
        let e = resolve_codec(&cfg, &data).unwrap_err().to_string();
        assert!(e.contains("--av1"), "{e}");
    }

    #[test]
    fn an_unrecognised_file_is_an_error_unless_a_codec_is_forced() {
        let data = vec![0xde, 0xad, 0xbe, 0xef];
        let (_d, mut cfg) = cfg_for("a.bin", &data);
        assert!(resolve_codec(&cfg, &data).is_err());
        cfg.force_codec = Some(Codec::Av1);
        assert_eq!(resolve_codec(&cfg, &data).unwrap(), Codec::Av1);
    }

    fn clip(name: &str) -> Vec<u8> {
        std::fs::read(format!(
            "{}/../../test_data/{name}",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap()
    }

    fn resolve(name: &str, data: &[u8]) -> Option<Codec> {
        let (_d, cfg) = cfg_for(name, data);
        resolve_codec(&cfg, data).ok()
    }

    /// #965: every Annex B file used to be HEVC.
    #[test]
    fn an_annex_b_file_is_the_codec_its_nal_units_say() {
        let avc = clip("avc_x264_baseline_slices4_64x64.h264");
        let hevc = clip("hevc_x265_slices_64x64.hevc");
        assert_eq!(resolve("a.h264", &avc), Some(Codec::Avc));
        assert_eq!(resolve("a.hevc", &hevc), Some(Codec::Hevc));
        // the bytes win over a wrong extension
        assert_eq!(resolve("a.hevc", &avc), Some(Codec::Avc));
        assert_eq!(resolve("a.264", &hevc), Some(Codec::Hevc));
        // no extension the container check knows: a start code first is enough
        assert_eq!(resolve("a.bin", &avc), Some(Codec::Avc));
        assert_eq!(resolve("a", &hevc), Some(Codec::Hevc));
    }

    /// H.266 `00 01` and H.265 `00 01` are the same bytes: the extension decides, and without one
    /// it is an error.
    #[test]
    fn units_that_read_as_two_codecs_go_by_the_extension() {
        let trails: Vec<u8> = [0, 0, 0, 1, 0x00, 0x01, 0x80].repeat(10);
        assert_eq!(resolve("a.vvc", &trails), Some(Codec::Vvc));
        assert_eq!(resolve("a.266", &trails), Some(Codec::Vvc));
        assert_eq!(resolve("a.h265", &trails), Some(Codec::Hevc));
        assert_eq!(resolve("a.264", &trails), Some(Codec::Avc));
        assert_eq!(resolve("a.bin", &trails), None);
    }

    /// An H.266 stream: the container check does not know it, the start code lets it through.
    #[test]
    fn a_vvc_stream_is_vvc() {
        let units: [&[u8]; 3] = [
            &[0x00, 0x79, 0x00, 0x0B, 0x00],
            &[0x00, 0x81, 0x00],
            &[0x00, 0x41, 0x80],
        ];
        let data: Vec<u8> = units
            .iter()
            .flat_map(|u| [&[0, 0, 0, 1], *u].concat())
            .collect();
        assert_eq!(resolve("a.bin", &data), Some(Codec::Vvc));
        assert_eq!(resolve("a.hevc", &data), Some(Codec::Vvc));
        // the start code may be preceded by zero bytes, not by anything else
        let mut led = vec![0, 0, 0];
        led.extend(&data);
        assert_eq!(resolve("a.bin", &led), Some(Codec::Vvc));
        let mut junk = vec![0xFF];
        junk.extend(&data);
        assert_eq!(resolve("a.bin", &junk), None);
    }

    #[test]
    fn an_annex_b_extension_on_garbage_names_the_extension_codec() {
        let garbage = [0x12u8; 64];
        assert_eq!(resolve("a.h264", &garbage), Some(Codec::Avc));
        assert_eq!(resolve("a.265", &garbage), Some(Codec::Hevc));
        assert_eq!(resolve("a.bin", &garbage), None);
    }

    #[test]
    fn starts_with_start_code_boundaries() {
        use crate::commands::starts_with_start_code as s;
        assert!(s(&[0, 0, 1]));
        assert!(s(&[0, 0, 0, 1, 0x67]));
        assert!(s(&[0, 0, 0, 0, 0, 1]));
        assert!(!s(&[0, 1]), "one zero");
        assert!(!s(&[0, 0, 2]));
        assert!(!s(&[0, 0, 0]));
        assert!(!s(&[]));
        assert!(!s(&[1, 0, 0, 1]));
    }

    #[test]
    fn every_codec_prints_a_distinct_name() {
        let mut names: Vec<_> = Codec::KNOWN.iter().map(|&c| codec_name(c)).collect();
        names.push(codec_name(Codec::Unknown));
        let count = names.len();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), count);
    }
}
