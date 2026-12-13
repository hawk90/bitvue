//! Characterization tests for every `bitvue` subcommand's observable behaviour.
//!
//! Each case runs the real binary from the workspace root and hashes a transcript of the exit
//! code, stdout, stderr and any file the command writes, against the value recorded before the
//! long functions of `main.rs`, `commands/analyze.rs` and `commands/decode/mod.rs` were split
//! (#648). `decode_golden.rs` hashes decode's stdout only; these add stderr, exit codes, error
//! inputs (missing, truncated, garbage, bad flags) and the other subcommands.
//!
//! Temp paths are masked as `<tmp>`. To re-record after an intentional output change, run with
//! `GOLDEN_PRINT=1`; to see a transcript, `GOLDEN_SHOW=<case name>`.

use std::path::{Path, PathBuf};
use std::process::Command;

fn fnv1a(bytes: &[u8], mut h: u64) -> u64 {
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .unwrap()
        .to_path_buf()
}

fn clip(name: &str) -> Vec<u8> {
    std::fs::read(workspace_root().join("test_data").join(name)).unwrap()
}

/// A scratch directory whose path is masked out of the transcript.
struct Scratch(tempfile::TempDir);

impl Scratch {
    fn new() -> Self {
        Scratch(tempfile::tempdir().unwrap())
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.path().join(name)
    }

    fn arg(&self, name: &str) -> String {
        self.path(name).to_str().unwrap().to_owned()
    }

    fn write(&self, name: &str, bytes: &[u8]) -> String {
        std::fs::write(self.path(name), bytes).unwrap();
        self.arg(name)
    }

    fn mask(&self, text: &str) -> String {
        let raw = self.0.path().to_str().unwrap().to_owned();
        let canon = std::fs::canonicalize(self.0.path())
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned();
        let mut text = text.to_owned();
        for path in [&canon, &raw] {
            // A JSON output escapes Windows backslashes, so mask that spelling too.
            text = text
                .replace(&path.replace('\\', "\\\\"), "<tmp>")
                .replace(path.as_str(), "<tmp>");
        }
        portable(&text)
    }
}

/// Makes a transcript the same on every OS: CRLF line ends, the `.exe` suffix clap puts in
/// usage lines, and Windows path separators.
fn portable(text: &str) -> String {
    text.replace("\r\n", "\n")
        .replace("bitvue.exe", "bitvue")
        // A JSON-escaped separator (`\\`) first, so it becomes one `/` like on Unix.
        .replace("\\\\", "/")
        .replace('\\', "/")
}

/// Runs `bitvue <args>` and renders what it did: exit code, stdout, stderr, then each of
/// `outputs` (a scratch file name: its size and hash, with scratch paths masked in a text
/// file, or `absent`).
fn transcript(scratch: &Scratch, args: &[&str], outputs: &[&str]) -> String {
    let o = Command::new(env!("CARGO_BIN_EXE_bitvue"))
        .current_dir(workspace_root())
        // CI sets RUST_BACKTRACE=1, which makes anyhow append a backtrace to every error.
        .env("RUST_BACKTRACE", "0")
        .env("RUST_LIB_BACKTRACE", "0")
        .env_remove("RUST_LOG")
        .args(args)
        .output()
        .unwrap();
    let mut t = format!(
        "exit: {:?}\n--- stdout\n{}--- stderr\n{}",
        o.status.code(),
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    );
    for name in outputs {
        match std::fs::read(scratch.path(name)) {
            Ok(bytes) => {
                // A text output (log, JSON, CSV) can echo a scratch path too.
                let bytes = match String::from_utf8(bytes) {
                    Ok(text) => scratch.mask(&text).into_bytes(),
                    Err(e) => e.into_bytes(),
                };
                t.push_str(&format!(
                    "--- {name}: {} bytes, fnv {:016x}\n",
                    bytes.len(),
                    fnv1a(&bytes, 0xcbf2_9ce4_8422_2325)
                ))
            }
            Err(_) => t.push_str(&format!("--- {name}: absent\n")),
        }
    }
    scratch.mask(&t)
}

fn check_with(name: &str, scratch: &Scratch, args: &[&str], outputs: &[&str], expected: u64) {
    let t = transcript(scratch, args, outputs);
    let got = fnv1a(t.as_bytes(), 0xcbf2_9ce4_8422_2325);
    if std::env::var("GOLDEN_SHOW").ok().as_deref() == Some(name) {
        println!("{t}");
    }
    if std::env::var_os("GOLDEN_PRINT").is_some() {
        println!("GOLDEN {name} 0x{got:016x}");
        return;
    }
    assert_eq!(got, expected, "{name}: output changed; transcript:\n{t}");
}

fn check(name: &str, args: &[&str], expected: u64) {
    check_with(name, &Scratch::new(), args, &[], expected);
}

/// The first `len` bytes of a clip, written to scratch as `name`.
fn truncated(scratch: &Scratch, clip_name: &str, name: &str, len: usize) -> String {
    let data = clip(clip_name);
    scratch.write(name, &data[..len])
}

fn garbage() -> Vec<u8> {
    (0u32..4096)
        .map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8)
        .collect()
}

// ─── top level ───────────────────────────────────────────────────────────────

#[test]
fn top_level() {
    check("help", &["--help"], 0x88ccdc8376a8e7be);
    check("decode_help", &["decode", "--help"], 0x9420f618bf9df985);
    check("analyze_help", &["analyze", "--help"], 0xdba492a6ddfcdb25);
    check("no_subcommand", &[], 0x438ec2af4e4a603a);
    check("unknown_subcommand", &["frobnicate"], 0x78a38fd7bafe18ad);
    check(
        "verbose_info",
        &["-v", "info", "-f", "test_data/av1_test.ivf"],
        0xe918d2a450164807,
    );
}

// ─── analyze ─────────────────────────────────────────────────────────────────

#[test]
fn analyze_av1_ivf() {
    let f = "test_data/av1_test.ivf";
    check(
        "analyze_frame0",
        &["analyze", "-f", f, "-n", "0"],
        0x980b9bbf8f13971d,
    );
    check(
        "analyze_frame1_all_flags",
        &[
            "analyze",
            "-f",
            f,
            "-n",
            "1",
            "--syntax",
            "--residual",
            "--coding-flow",
        ],
        0x3ff598872df84dbd,
    );
    check(
        "analyze_last_frame_syntax",
        &["analyze", "-f", f, "-n", "249", "--syntax"],
        0x2e2e6eb8b9658d33,
    );
    check(
        "analyze_residual_only",
        &["analyze", "-f", f, "--frame", "2", "--residual"],
        0x36979b08f4da8d4f,
    );
    check(
        "analyze_coding_flow_only",
        &["analyze", "-f", f, "-n", "2", "--coding-flow"],
        0x68891ddf584b8278,
    );
    check(
        "analyze_out_of_range",
        &["analyze", "-f", f, "-n", "250"],
        0xf07812f4595d873e,
    );
    check(
        "analyze_svt_syntax",
        &[
            "analyze",
            "-f",
            "test_data/av1_svtav1_testsrc2.ivf",
            "-n",
            "0",
            "--syntax",
        ],
        0x9d1cd6528c3d2984,
    );
}

#[test]
fn analyze_other_inputs() {
    check(
        "analyze_vp9_ivf",
        &[
            "analyze",
            "-f",
            "test_data/vp9_test.ivf",
            "-n",
            "0",
            "--syntax",
        ],
        0x9d897f723e5df04b,
    );
    check(
        "analyze_mp4_avc",
        &["analyze", "-f", "test_data/sample_h264.mp4", "-n", "0"],
        0xf88776f9a32744dd,
    );
    check(
        "analyze_mkv",
        &["analyze", "-f", "test_data/sample_vp9.mkv", "-n", "0"],
        0xfb6310f46ae80d5d,
    );
    check(
        "analyze_ts",
        &["analyze", "-f", "test_data/av1_svtav1_64x64.ts", "-n", "0"],
        0xcee77e56f437094f,
    );
    check(
        "analyze_annex_b",
        &["analyze", "-f", "test_data/hevc_test.hevc", "-n", "0"],
        0xc5acb161fd089338,
    );
    check(
        "analyze_missing_file",
        &["analyze", "-f", "test_data/no_such.ivf", "-n", "0"],
        0x2dcfe461330d4069,
    );
    check(
        "analyze_no_frame_flag",
        &["analyze", "-f", "test_data/av1_test.ivf"],
        0xe24a43909d9764ef,
    );
    check(
        "analyze_bad_frame",
        &["analyze", "-f", "test_data/av1_test.ivf", "-n", "x"],
        0x27d74f22113cb81c,
    );

    let s = Scratch::new();
    let cut = truncated(&s, "av1_test.ivf", "cut.ivf", 20_000);
    check_with(
        "analyze_truncated_frame1",
        &s,
        &["analyze", "-f", &cut, "-n", "1"],
        &[],
        0x52fe0b0fa2f10aa3,
    );
    check_with(
        "analyze_truncated_past_cut",
        &s,
        &["analyze", "-f", &cut, "-n", "5"],
        &[],
        0xa40290cc4cab3637,
    );
    let short = truncated(&s, "av1_test.ivf", "short.ivf", 20);
    check_with(
        "analyze_header_only",
        &s,
        &["analyze", "-f", &short, "-n", "0"],
        &[],
        0x6f1af44d3b8df919,
    );
    let junk = s.write("junk.ivf", &garbage());
    check_with(
        "analyze_garbage_ivf",
        &s,
        &["analyze", "-f", &junk, "-n", "0"],
        &[],
        0x0458d49a677ed428,
    );
    // An IVF whose single packet is garbage: OBU parse errors, not a file error.
    let mut ivf = clip("av1_test.ivf")[..32].to_vec();
    ivf.extend_from_slice(&64u32.to_le_bytes());
    ivf.extend_from_slice(&0u64.to_le_bytes());
    ivf.extend_from_slice(&garbage()[..64]);
    let bad_packet = s.write("bad_packet.ivf", &ivf);
    check_with(
        "analyze_garbage_packet",
        &s,
        &["analyze", "-f", &bad_packet, "-n", "0", "--syntax"],
        &[],
        0xc393e97d216cdc2e,
    );
}

// ─── decode ──────────────────────────────────────────────────────────────────

#[test]
fn decode_each_codec() {
    check(
        "decode_av1",
        &["decode", "test_data/av1_test.ivf", "--frames", "5"],
        0x9a99f96e4f6ca632,
    );
    check(
        "decode_avc",
        &["decode", "test_data/avc_test.h264"],
        0x24d42dd4b57ac7d0,
    );
    check(
        "decode_hevc",
        &["decode", "test_data/hevc_test.hevc"],
        0xa34cacc713718408,
    );
    check(
        "decode_vvc",
        &["decode", "test_data/vvc_vvenc_64x64_lowdelay.266"],
        0x2e2eeb420b52c6e5,
    );
    check(
        "decode_vp9",
        &["decode", "test_data/vp9_test.ivf", "--frames", "5"],
        0x69bd45caa31f4887,
    );
    check(
        "decode_mpeg2_auto",
        &["decode", "test_data/mpeg2_ffmpeg_64x32_ibp.m2v"],
        0xc681ddd9b755b6aa,
    );
    check(
        "decode_mpeg2",
        &["decode", "test_data/mpeg2_ffmpeg_64x32_ibp.m2v", "--mpeg2"],
        0x02cd7e41242981be,
    );
    check(
        "decode_avs3",
        &[
            "decode",
            "test_data/avs3_synthetic_main10_352x288.avs3",
            "--avs3",
        ],
        0xc01f5346f1baf6c6,
    );
}

#[test]
fn decode_containers() {
    check(
        "decode_mp4_auto",
        &["decode", "test_data/sample_hevc.mp4"],
        0x8e7860ee386af850,
    );
    check(
        "decode_mp4_hevc",
        &["decode", "test_data/sample_hevc.mp4", "--hevc"],
        0xabe4e5382418b47b,
    );
    check(
        "decode_mkv_vp9",
        &["decode", "test_data/sample_vp9.mkv", "--vp9"],
        0x2335786ebf73e23d,
    );
    check(
        "decode_webm_vp9",
        &["decode", "test_data/sample_vp9.webm", "--vp9"],
        0xf81c1933e340958c,
    );
    check(
        "decode_ts_av1",
        &["decode", "test_data/av1_svtav1_64x64.ts", "--av1"],
        0x67c205f28db51d4a,
    );
}

#[test]
fn decode_flags() {
    check(
        "decode_hevc_display_order_md5_stream_stats",
        &[
            "decode",
            "test_data/hevc_x265_radl_64x32.hevc",
            "--display-order",
            "--md5",
            "--stream-stats",
        ],
        0x26aa859a0267afe5,
    );
    check(
        "decode_avc_stats_cpu",
        &[
            "decode",
            "test_data/avc_test.h264",
            "--stats",
            "--cpu-max-feature",
            "avx2",
        ],
        0xadf751524f85c915,
    );
    check(
        "decode_psnr_no_reference",
        &[
            "decode",
            "test_data/av1_test.ivf",
            "--psnr",
            "--frames",
            "2",
        ],
        0x107fa627b9909711,
    );
    check(
        "decode_psnr_reference",
        &[
            "decode",
            "test_data/av1_aomenc_33x17_420.ivf",
            "--psnr",
            "--reference",
            "test_data/av1_aomenc_33x17_420.ivf",
        ],
        0xee5b41b3ccb925b1,
    );
    check(
        "decode_regress_ok",
        &["decode", "test_data/av1_test.ivf", "--regress"],
        0xe27ca364df57b17c,
    );
    check(
        "decode_regress_md5",
        &[
            "decode",
            "test_data/hevc_test.hevc",
            "--regress",
            "--md5",
            "--stats",
        ],
        0x6c35f87bef642cd2,
    );
    check(
        "decode_hevc_dump_note",
        &[
            "decode",
            "test_data/hevc_test.hevc",
            "--dump",
            "--frames",
            "1",
        ],
        0xc76bcf95d3bfc76e,
    );
}

#[test]
fn decode_outputs() {
    let s = Scratch::new();
    let copy = s.write("clip.ivf", &clip("av1_aomenc_33x17_420.ivf"));
    check_with(
        "decode_dump_next_to_input",
        &s,
        &["decode", &copy, "--dump", "--frames", "2"],
        &["clip.yuv"],
        0x9c51a4dcffddb4c5,
    );
    check_with(
        "decode_film_grain",
        &s,
        &["decode", &copy, "--film-grain", "--frames", "1"],
        &["clip.pre_grain.yuv", "clip.post_grain.yuv"],
        0x3414bac186459184,
    );

    let s = Scratch::new();
    let cut = truncated(&s, "av1_test.ivf", "cut.ivf", 20_000);
    let log = s.arg("errors.log");
    check_with(
        "decode_truncated_errors_log",
        &s,
        &["decode", &cut, "--errors", &log],
        &["errors.log"],
        0xd8c2d35f2bdca47e,
    );
    check_with(
        "decode_truncated_regress",
        &s,
        &["decode", &cut, "--regress"],
        &[],
        0xc475f3e5f755583e,
    );
    let clean_log = s.arg("clean.log");
    check_with(
        "decode_clean_errors_log",
        &s,
        &[
            "decode",
            "test_data/av1_test.ivf",
            "--frames",
            "2",
            "--errors",
            &clean_log,
        ],
        &["clean.log"],
        0x27cabd2fc89cb420,
    );
    let junk = s.write("junk.h264", &garbage());
    let junk_log = s.arg("junk.log");
    check_with(
        "decode_garbage_avc",
        &s,
        &["decode", &junk, "--avc", "--errors", &junk_log],
        &["junk.log"],
        0xb56ca8073c86eb67,
    );
    check_with(
        "decode_garbage_avc_regress",
        &s,
        &["decode", &junk, "--avc", "--regress"],
        &[],
        0xe8aed916f3cebc05,
    );
    let empty = s.write("empty.ivf", &[]);
    check_with(
        "decode_empty_ivf",
        &s,
        &["decode", &empty, "--av1"],
        &[],
        0xe76f2ceefbcb15db,
    );
    let short = truncated(&s, "av1_test.ivf", "short.ivf", 20);
    check_with(
        "decode_header_only",
        &s,
        &["decode", &short],
        &[],
        0x5b6fc277c8d09130,
    );
}

#[test]
fn decode_errors() {
    check(
        "decode_missing_file",
        &["decode", "test_data/no_such.ivf"],
        0x2dcfe461330d4069,
    );
    check("decode_no_file", &["decode"], 0x468d7754c802af7b);
    check(
        "decode_fast_out_of_range",
        &["decode", "test_data/av1_test.ivf", "--fast", "3"],
        0x4a94efe49e317d6f,
    );
    check(
        "decode_two_codecs",
        &["decode", "test_data/av1_test.ivf", "--av1", "--hevc"],
        0x08d2b6b985d450ea,
    );
    check(
        "decode_bad_frames",
        &["decode", "test_data/av1_test.ivf", "--frames", "-1"],
        0xd42040e2862bdf4d,
    );
    check(
        "decode_unknown_flag",
        &["decode", "test_data/av1_test.ivf", "--nope"],
        0xa2407b6e132e79f1,
    );
    check(
        "decode_wrong_forced_codec",
        &[
            "decode",
            "test_data/av1_test.ivf",
            "--hevc",
            "--frames",
            "3",
        ],
        0x65f6b8fc5322b6a4,
    );
}

// ─── other subcommands (dispatch from main) ──────────────────────────────────

#[test]
fn info_frames_validate() {
    check(
        "info_ivf",
        &["info", "-f", "test_data/av1_test.ivf"],
        0xe918d2a450164807,
    );
    check(
        "info_mp4",
        &["info", "-f", "test_data/sample_hevc.mp4"],
        0x74bf08ff46b12568,
    );
    check(
        "info_mkv",
        &["info", "-f", "test_data/sample_vp9.mkv"],
        0x35293a290188311b,
    );
    check(
        "info_missing",
        &["info", "-f", "test_data/no_such.ivf"],
        0x04d49ad786e33ac6,
    );
    let f = "test_data/av1_test.ivf";
    check(
        "frames_text",
        &["frames", "-f", f, "-n", "3"],
        0x4effa118a0c9dae8,
    );
    check(
        "frames_json",
        &["frames", "-f", f, "-n", "3", "-F", "json"],
        0xdda372e86300fddd,
    );
    check(
        "frames_csv",
        &["frames", "-f", f, "-n", "3", "-F", "csv"],
        0x4135714730c93257,
    );
    check(
        "frames_bad_format",
        &["frames", "-f", f, "-F", "xml"],
        0x40728de72a76982d,
    );
    check(
        "frames_webm",
        &["frames", "-f", "test_data/sample_vp9.webm"],
        0x5cd5d6d69fe94e3b,
    );
    check("validate_ok", &["validate", "-f", f], 0xc064ae6a80189924);
    let s = Scratch::new();
    let junk = s.write("junk.ivf", &garbage());
    check_with(
        "validate_garbage_strict",
        &s,
        &["validate", "-f", &junk, "--strict"],
        &[],
        0x4088fd27757159d4,
    );
}

#[test]
fn quality_export_batch() {
    let q = "test_data/av1_aomenc_33x17_420.ivf";
    check(
        "quality_all",
        &["quality", "--reference", q, "--distorted", q, "-f", "all"],
        0xba94685066ee24c5,
    );
    check(
        "quality_missing",
        &[
            "quality",
            "--reference",
            q,
            "--distorted",
            "test_data/no_such.ivf",
        ],
        0x1bdd3605a88ff37b,
    );

    let s = Scratch::new();
    for (fmt, name, expected) in [
        ("json", "e.json", 0x834eb0513b9ef901),
        ("csv", "e.csv", 0xcaca93dbbca12a04),
        ("markdown", "e.md", 0x1488fa0f72796bf5),
    ] {
        let out = s.arg(name);
        check_with(
            &format!("export_{fmt}"),
            &s,
            &[
                "export",
                "-f",
                "test_data/av1_test.ivf",
                "-o",
                &out,
                "--format",
                fmt,
            ],
            &[name],
            expected,
        );
    }

    let s = Scratch::new();
    std::fs::create_dir(s.path("in")).unwrap();
    std::fs::write(s.path("in/a.ivf"), clip("av1_aomenc_33x17_420.ivf")).unwrap();
    std::fs::write(s.path("in/b.ivf"), garbage()).unwrap();
    let (input, output) = (s.arg("in"), s.arg("out"));
    check_with(
        "batch",
        &s,
        &["batch", "-d", &input, "-p", "*.ivf", "-o", &output],
        &["out/a.json", "out/b.json", "out/batch_summary.json"],
        0x3151e1f40f5ebbc0,
    );
    check(
        "batch_missing_dir",
        &["batch", "-d", "no_such_dir", "-p", "*", "-o", "x"],
        0x0eb36e28f31d8e61,
    );
}

#[test]
fn bd_rate_evidence_diff() {
    let f = "test_data/av1_test.ivf";
    check(
        "bd_rate_too_few_points",
        &["bd-rate", "--reference", f, "--anchor", f, "--test", f],
        0x6acf4508b914ffc5,
    );
    check(
        "bd_rate_no_anchor",
        &["bd-rate", "--reference", f, "--test", f],
        0x305ecaf0196c166e,
    );
    check(
        "evidence_diff_not_bundle",
        &["evidence-diff", "test_data", "test_data"],
        0xc44fa8058de108b0,
    );
}

/// The transcripts would be machine-specific if the masking missed a temp path.
#[test]
fn scratch_paths_are_masked() {
    let s = Scratch::new();
    let missing = s.arg("gone.ivf");
    let t = transcript(&s, &["decode", &missing], &[]);
    assert!(t.contains("<tmp>/gone.ivf"), "{t}");
    assert!(!t.contains(Path::new(&missing).parent().unwrap().to_str().unwrap()));
}

#[cfg(test)]
bitvue_test_alloc::install!();
