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

/// Runs `bitvue decode <clip> --av1 <extra> -o <tmp>/o.<ext>` and returns the written file.
fn dump(clip: &str, extra: &[&str], ext: &str) -> Vec<u8> {
    let tmp = tempfile::tempdir().unwrap();
    let out = tmp.path().join(format!("o.{ext}"));
    let o = Command::new(env!("CARGO_BIN_EXE_bitvue"))
        .current_dir(workspace_root())
        .args(["decode", clip, "--av1"])
        .args(extra)
        .arg("-o")
        .arg(&out)
        .output()
        .unwrap();
    assert!(o.status.success(), "decode {clip} {extra:?}: {o:?}");
    std::fs::read(&out).unwrap()
}

/// The 33x17 clips of every chroma layout: (clip, extra args, dav1d's `.yuv` length and FNV-1a
/// from test_data/README.md, dav1d's Y4M `C` tag).
const ODD_CLIPS: [(&str, &[&str], usize, u64, &str); 5] = [
    (
        "test_data/av1_aomenc_33x17_420.ivf",
        &[],
        2601,
        0xe4a0_4bfb_2e16_678f,
        "420jpeg",
    ),
    (
        "test_data/av1_aomenc_33x17_422.ivf",
        &[],
        3417,
        0x87fd_a2e7_3949_7663,
        "422",
    ),
    (
        "test_data/av1_aomenc_33x17_444.ivf",
        &[],
        5049,
        0x2920_548b_fafa_2781,
        "444",
    ),
    // No --dump-bitdepth: 10-bit samples as decoded (#855).
    (
        "test_data/av1_aomenc_33x17_420_10bit.ivf",
        &[],
        5202,
        0x36b2_60b7_942e_84e2,
        "420p10",
    ),
    (
        "test_data/av1_aomenc_33x17_mono.ivf",
        &[],
        1683,
        0x2993_de5f_33c8_f08d,
        "mono",
    ),
];

/// Every chroma layout dumps the bytes of `dav1d -i <clip> -o out.yuv`: 4:2:2 and 4:4:4 used to
/// be cut as 4:2:0 (2601 bytes) and monochrome panicked on the missing U plane (#814).
#[test]
fn every_chroma_layout_dumps_dav1d_s_yuv() {
    for (clip, extra, len, hash, _) in ODD_CLIPS {
        let bytes = dump(clip, extra, "yuv");
        assert_eq!(bytes.len(), len, "{clip}");
        assert_eq!(fnv1a(&bytes, 0xcbf2_9ce4_8422_2325), hash, "{clip}");
    }
}

/// `--y4m` names the layout and bit depth the way dav1d's Y4M writer does, and each frame is the
/// raw dump behind a `FRAME` line (#814: the tag was `C420mpeg2` for every stream).
#[test]
fn every_chroma_layout_writes_its_y4m_tag() {
    for (clip, extra, len, hash, tag) in ODD_CLIPS {
        let bytes = dump(clip, &[extra, &["--y4m"][..]].concat(), "y4m");
        let header_end = bytes.iter().position(|&b| b == b'\n').unwrap();
        let header = std::str::from_utf8(&bytes[..header_end]).unwrap();
        assert_eq!(
            header,
            format!("YUV4MPEG2 W33 H17 F30:1 Ip A1:1 C{tag}"),
            "{clip}"
        );
        let frame = len / 3;
        let mut body = Vec::new();
        let mut rest = &bytes[header_end + 1..];
        for _ in 0..3 {
            assert!(rest.starts_with(b"FRAME\n"), "{clip}");
            body.extend_from_slice(&rest[6..6 + frame]);
            rest = &rest[6 + frame..];
        }
        assert!(rest.is_empty(), "{clip}: {} trailing bytes", rest.len());
        assert_eq!(fnv1a(&body, 0xcbf2_9ce4_8422_2325), hash, "{clip}");
    }
}

/// The whole `--y4m` file, header included, is the bytes of `dav1d -i <clip> -o out.y4m`
/// (dav1d 1.5.5; FNV-1a in test_data/README.md): `F` from the IVF header and `A` from the render
/// size, which used to be fixed at `F30:1 A0:0` (#857). `av1_aomenc_33x17_render.ivf` codes a
/// 66x17 render size on its 33x17 key frame, so its pixels are 2:1.
#[test]
fn a_y4m_dump_is_dav1d_s_y4m() {
    for (clip, hash) in [
        ("420", 0xa2f5_298a_701e_2da3u64),
        ("422", 0x7462_6634_b369_36cb),
        ("444", 0x6966_46f3_93f9_c0e9),
        ("420_10bit", 0x5ccd_c099_aeda_4e91),
        ("mono", 0x3e81_7be6_7b61_c21e),
        ("render", 0x0169_e464_6e3e_c268),
    ] {
        let bytes = dump(
            &format!("test_data/av1_aomenc_33x17_{clip}.ivf"),
            &["--y4m"],
            "y4m",
        );
        assert_eq!(fnv1a(&bytes, 0xcbf2_9ce4_8422_2325), hash, "{clip}");
    }
    let render = dump("test_data/av1_aomenc_33x17_render.ivf", &["--y4m"], "y4m");
    assert!(render.starts_with(b"YUV4MPEG2 W33 H17 F30:1 Ip A2:1 C420jpeg\n"));
}

/// `--dump-bitdepth 8` on the 10-bit clip is the bytes of `aomdec --rawvideo --output-bit-depth=8`
/// (aomdec 3.15.3, truncation `v >> 2`; README); it used to keep the high byte, 0..=3 (#855).
#[test]
fn a_10_bit_dump_at_8_bits_is_aomdec_s_output() {
    let bytes = dump(
        "test_data/av1_aomenc_33x17_420_10bit.ivf",
        &["--dump-bitdepth", "8"],
        "yuv",
    );
    assert_eq!(bytes.len(), 2601);
    assert_eq!(fnv1a(&bytes, 0xcbf2_9ce4_8422_2325), 0x468b_b4fb_ea75_49f1);
    let header = dump(
        "test_data/av1_aomenc_33x17_420_10bit.ivf",
        &["--dump-bitdepth", "8", "--y4m"],
        "y4m",
    );
    assert!(header.starts_with(b"YUV4MPEG2 W33 H17 F30:1 Ip A1:1 C420jpeg\n"));
}

/// `--film-grain` writes its pre- and post-grain dumps through the same layout-aware writer:
/// the monochrome clip (no grain) gives dav1d's Y-only bytes twice instead of panicking (#814).
#[test]
fn film_grain_dumps_follow_the_layout() {
    let tmp = tempfile::tempdir().unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_bitvue"))
        .current_dir(workspace_root())
        .args([
            "decode",
            "test_data/av1_aomenc_33x17_mono.ivf",
            "--av1",
            "--film-grain",
            "-o",
        ])
        .arg(tmp.path().join("m.yuv"))
        .output()
        .unwrap();
    assert!(o.status.success(), "{o:?}");
    for name in ["m.pre_grain.yuv", "m.post_grain.yuv"] {
        let bytes = std::fs::read(tmp.path().join(name)).unwrap();
        assert_eq!(bytes.len(), 1683, "{name}");
        assert_eq!(
            fnv1a(&bytes, 0xcbf2_9ce4_8422_2325),
            0x2993_de5f_33c8_f08d,
            "{name}"
        );
    }
}

/// The PTS column of `bitvue decode <clip> --hevc <extra>`, row by row.
fn pts_column(extra: &[&str]) -> Vec<String> {
    let o = Command::new(env!("CARGO_BIN_EXE_bitvue"))
        .current_dir(workspace_root())
        .args(["decode", "test_data/hevc_x265_radl_64x32.hevc", "--hevc"])
        .args(extra)
        .output()
        .unwrap();
    assert!(o.status.success(), "{o:?}");
    String::from_utf8(o.stdout)
        .unwrap()
        .lines()
        .skip_while(|l| !l.starts_with("---"))
        .skip(1)
        .take_while(|l| !l.is_empty())
        .map(|l| l.split_whitespace().nth(3).unwrap().to_string())
        .collect()
}

/// RADL pictures print their negative POC, not 2^64 - n (#840), and `--display-order` puts them
/// after the first GOP and before their own IDR, not ahead of every picture (#856).
#[test]
fn a_negative_poc_prints_and_sorts_as_negative() {
    assert_eq!(pts_column(&[]), ["0", "1", "0", "-1", "-2", "1", "2"]);
    assert_eq!(
        pts_column(&["--display-order"]),
        ["0", "1", "-2", "-1", "0", "1", "2"]
    );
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
