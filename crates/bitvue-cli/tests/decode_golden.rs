//! Characterization tests for `bitvue decode`.
//!
//! Each case runs the real binary on a checked-in fixture and compares a hash
//! of stdout (plus the `-o` file, when written) against the value
//! recorded before `commands/decode.rs` was split by responsibility. A change
//! in any printed table, md5 or dumped YUV byte fails the matching case.
//!
//! Paths are relative to the workspace root because the output echoes them.
//! To re-record after an intentional output change, run with `GOLDEN_PRINT=1`.

use std::path::PathBuf;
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

/// Runs `bitvue decode <args>`; when `dump` is set, appends `-o <tmp>` and
/// folds the written file into the hash.
fn digest(args: &[&str], dump: bool) -> u64 {
    let tmp = tempfile::tempdir().unwrap();
    let out = tmp.path().join("o.yuv");
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_bitvue"));
    cmd.current_dir(workspace_root()).arg("decode").args(args);
    if dump {
        cmd.arg("-o").arg(&out);
    }
    let o = cmd.output().unwrap();
    assert!(o.status.success(), "decode {args:?} failed: {o:?}");
    // The "Wrote N frame(s) to <path>" line echoes the temp path; mask it.
    let stdout = String::from_utf8_lossy(&o.stdout).replace(out.to_str().unwrap(), "<out>");
    let mut h = fnv1a(stdout.as_bytes(), 0xcbf2_9ce4_8422_2325);
    if dump {
        h = fnv1a(&std::fs::read(&out).unwrap(), h);
    }
    h
}

fn check(name: &str, args: &[&str], dump: bool, expected: u64) {
    let got = digest(args, dump);
    if std::env::var_os("GOLDEN_PRINT").is_some() {
        println!("GOLDEN {name} 0x{got:016x}");
        return;
    }
    assert_eq!(got, expected, "{name}: decode output changed");
}

#[test]
fn av1_md5_first_8_frames() {
    check(
        "av1_md5",
        &["test_data/av1_test.ivf", "--av1", "--md5", "--frames", "8"],
        false,
        0x851385797456b310,
    );
}

#[test]
fn av1_stats() {
    check(
        "av1_stats",
        &["test_data/av1_test.ivf", "--av1", "--stats"],
        false,
        0x12ff1196633e2155,
    );
}

#[test]
fn av1_stream_stats() {
    check(
        "av1_stream",
        &["test_data/av1_test.ivf", "--av1", "--stream-stats"],
        false,
        0xe0ba14cef7eeabb2,
    );
}

#[test]
fn avc_md5() {
    check(
        "avc_md5",
        &["test_data/avc_test.h264", "--avc", "--md5"],
        false,
        0xc3294095a7b532d3,
    );
}

#[test]
fn hevc_md5() {
    check(
        "hevc_md5",
        &["test_data/hevc_test.hevc", "--hevc", "--md5"],
        false,
        0x2403084c05fe3f9f,
    );
}

#[test]
fn vp9_md5() {
    check(
        "vp9_md5",
        &["test_data/vp9_test.ivf", "--vp9", "--md5"],
        false,
        0xd59c097042346406,
    );
}

#[test]
fn av1_yuv_dump() {
    check(
        "av1_yuv",
        &["test_data/av1_test.ivf", "--av1", "--frames", "3"],
        true,
        0x151f87514f3fb7e7,
    );
}

/// An odd-sized clip (33x17, 4:2:0) dumps the same bytes as `dav1d -i <clip> -o out.yuv`:
/// rounded-up 17x9 chroma planes, split at the right offsets (#757; the FNV-1a of dav1d's
/// output is in test_data/README.md).
#[test]
fn an_odd_sized_yuv_dump_is_dav1d_s_output() {
    let tmp = tempfile::tempdir().unwrap();
    let out = tmp.path().join("o.yuv");
    let o = Command::new(env!("CARGO_BIN_EXE_bitvue"))
        .current_dir(workspace_root())
        .args([
            "decode",
            "test_data/av1_aomenc_33x17_420.ivf",
            "--av1",
            "-o",
        ])
        .arg(&out)
        .output()
        .unwrap();
    assert!(o.status.success(), "{o:?}");
    let bytes = std::fs::read(&out).unwrap();
    assert_eq!(bytes.len(), 3 * (33 * 17 + 2 * 17 * 9));
    assert_eq!(fnv1a(&bytes, 0xcbf2_9ce4_8422_2325), 0xe4a0_4bfb_2e16_678f);
}

/// `--frames N` with `-o` must write exactly N frames (320x240 4:2:0 = 115_200 bytes each).
#[test]
fn yuv_dump_honours_frames_limit() {
    for n in [1usize, 2, 3, 4, 5] {
        let tmp = tempfile::tempdir().unwrap();
        let out = tmp.path().join("o.yuv");
        let o = Command::new(env!("CARGO_BIN_EXE_bitvue"))
            .current_dir(workspace_root())
            .args(["decode", "test_data/av1_test.ivf", "--av1", "--frames"])
            .arg(n.to_string())
            .arg("-o")
            .arg(&out)
            .output()
            .unwrap();
        assert!(o.status.success());
        assert_eq!(
            std::fs::metadata(&out).unwrap().len(),
            (n * 115_200) as u64,
            "--frames {n}"
        );
    }
}

bitvue_test_alloc::install!();
