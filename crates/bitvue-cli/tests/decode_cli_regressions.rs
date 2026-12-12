//! `bitvue decode` run as a subprocess on clips edited from the checked-in fixtures, for bugs
//! whose symptom is the printed table or the exit status.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn test_data(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .unwrap()
        .join("test_data")
        .join(name)
}

fn decode(file: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_bitvue"))
        .arg("decode")
        .arg(file)
        .args(args)
        .output()
        .unwrap()
}

/// (Type, PTS) of each row of the frame table.
fn table_rows(stdout: &[u8]) -> Vec<(String, i64)> {
    String::from_utf8_lossy(stdout)
        .lines()
        .skip_while(|l| !l.starts_with("---"))
        .skip(1)
        .map_while(|l| {
            let cols: Vec<_> = l.split_whitespace().collect();
            let pts = cols.get(3)?.parse().ok()?;
            cols[0].parse::<usize>().ok()?;
            Some((cols[1].to_string(), pts))
        })
        .collect()
}

// #925 ─────────────────────────────────────────────────────────────────────────

/// `hevc_x265_cra_poc100_64x32.hevc` with an end of sequence NAL unit before its CRA: the CRA
/// has NoRaslOutputFlag 1, so its POC restarts at 36 and `--display-order` lists it and its
/// three pictures after all 100 of the first period, not between POC 36 and 37.
#[test]
fn hevc_display_order_puts_a_cra_after_eos_in_a_new_period() {
    let data = std::fs::read(test_data("hevc_x265_cra_poc100_64x32.hevc")).unwrap();
    let cra = data
        .windows(4)
        .position(|w| w == [0, 0, 1, 21 << 1])
        .unwrap();
    let mut edited = data[..cra].to_vec();
    edited.extend_from_slice(&[0, 0, 1, 36 << 1, 1]);
    edited.extend_from_slice(&data[cra..]);
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("eos_cra.hevc");
    std::fs::write(&file, edited).unwrap();

    let out = decode(&file, &["--hevc", "--display-order"]);
    assert!(out.status.success(), "{out:?}");
    let rows = table_rows(&out.stdout);
    assert_eq!(rows.len(), 104);
    let pts: Vec<_> = rows.iter().map(|(_, p)| *p).collect();
    let mut want: Vec<i64> = (0..100).collect();
    want.extend(36..=39);
    assert_eq!(pts, want);
    assert_eq!(rows[100].0, "CRA");

    // Decode order is untouched: the CRA is the 101st row, POC 36.
    let out = decode(&file, &["--hevc"]);
    assert!(out.status.success(), "{out:?}");
    assert_eq!(table_rows(&out.stdout)[100], ("CRA".to_string(), 36));
}

// #862 ─────────────────────────────────────────────────────────────────────────

const HANG_CLIP: &str = "av1_fuzz_dav1d_frame_thread_hang.ivf";
/// Y4M header and one 320x240 4:2:0 frame ("FRAME\n" + planes) of `HANG_CLIP`.
const HANG_HEADER: usize = "YUV4MPEG2 W320 H240 F30:1 Ip A1:1 C420jpeg\n".len();
const HANG_FRAME: usize = 6 + 320 * 240 * 3 / 2;

fn md5_of(path: &Path) -> String {
    format!("{:x}", md5::compute(std::fs::read(path).unwrap()))
}

/// The packets of an IVF file: (payload offset, payload size).
fn ivf_packets(ivf: &[u8]) -> Vec<(usize, usize)> {
    let mut at = usize::from(u16::from_le_bytes([ivf[6], ivf[7]]));
    let mut packets = Vec::new();
    while at < ivf.len() {
        let size = u32::from_le_bytes(ivf[at..at + 4].try_into().unwrap()) as usize;
        packets.push((at + 12, size));
        at += 12 + size;
    }
    packets
}

/// `av1_aomenc_33x17_420.ivf` (3 packets, one frame each) with packet `k`'s payload
/// overwritten by 0xFF (obu_forbidden_bit 1: dav1d refuses it with EINVAL).
fn with_garbage_packet(dir: &Path, k: usize) -> PathBuf {
    let mut ivf = std::fs::read(test_data("av1_aomenc_33x17_420.ivf")).unwrap();
    let (at, size) = ivf_packets(&ivf)[k];
    ivf[at..at + size].fill(0xff);
    let file = dir.join(format!("garbage{k}.ivf"));
    std::fs::write(&file, ivf).unwrap();
    file
}

/// The fuzz clip's packet 3 is refused by dav1d (EINVAL). The dump used to stop there with
/// "Decode send: Invalid argument"; now it reports the packet and goes on, like the dav1d CLI,
/// whose 11-frame Y4M it matches byte for byte (dav1d 1.5.5:
/// `dav1d -i av1_fuzz_dav1d_frame_thread_hang.ivf -o out.y4m`, MD5 below).
#[test]
fn av1_dump_skips_a_refused_packet_like_dav1d() {
    let tmp = tempfile::tempdir().unwrap();
    let out_file = tmp.path().join("o.y4m");
    let out = decode(
        &test_data(HANG_CLIP),
        &["--av1", "--y4m", "-o", out_file.to_str().unwrap()],
    );
    assert!(out.status.success(), "{out:?}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("packet 3 (ts=3) skipped"), "{stderr}");
    assert_eq!(stderr.matches(" skipped: ").count(), 1, "{stderr}");
    assert!(String::from_utf8_lossy(&out.stdout).contains("Wrote 11 frame(s)"));
    assert_eq!(
        std::fs::metadata(&out_file).unwrap().len() as usize,
        HANG_HEADER + 11 * HANG_FRAME
    );
    assert_eq!(md5_of(&out_file), "a625510277e1f7073608963b98bd1c49");
}

/// `--frames` around the refused packet: 3 stops before it (no warning); 4 reaches it, skips
/// it and takes packet 4's frame instead, as `dav1d --limit 4` does. Either way the output is
/// a prefix of the full dump. 1 is the smallest limit.
#[test]
fn av1_dump_frame_limit_around_a_refused_packet() {
    let tmp = tempfile::tempdir().unwrap();
    let full_file = tmp.path().join("full.y4m");
    let full = decode(
        &test_data(HANG_CLIP),
        &["--av1", "--y4m", "-o", full_file.to_str().unwrap()],
    );
    assert!(full.status.success(), "{full:?}");
    let full = std::fs::read(&full_file).unwrap();
    for (frames, warned) in [(1, false), (3, false), (4, true)] {
        let file = tmp.path().join(format!("{frames}.y4m"));
        let n = frames.to_string();
        let out = decode(
            &test_data(HANG_CLIP),
            &[
                "--av1",
                "--y4m",
                "--frames",
                &n,
                "-o",
                file.to_str().unwrap(),
            ],
        );
        assert!(out.status.success(), "{out:?}");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(
            stderr.contains("packet 3 (ts=3) skipped"),
            warned,
            "{stderr}"
        );
        let got = std::fs::read(&file).unwrap();
        assert_eq!(
            got.len(),
            HANG_HEADER + frames * HANG_FRAME,
            "--frames {frames}"
        );
        assert_eq!(got, full[..got.len()], "--frames {frames}");
    }
}

/// `--film-grain` decodes the clip twice; both passes skip the refused packet and write 11
/// frames.
#[test]
fn av1_film_grain_dump_skips_a_refused_packet() {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().join("fg.yuv");
    let out = decode(
        &test_data(HANG_CLIP),
        &["--av1", "--film-grain", "-o", base.to_str().unwrap()],
    );
    assert!(out.status.success(), "{out:?}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(
        stderr.matches("packet 3 (ts=3) skipped").count(),
        2,
        "{stderr}"
    );
    for name in ["fg.pre_grain.yuv", "fg.post_grain.yuv"] {
        let len = std::fs::metadata(tmp.path().join(name)).unwrap().len() as usize;
        assert_eq!(len, 11 * 320 * 240 * 3 / 2, "{name}");
    }
}

/// Error injection on a clean clip, one garbage packet at a time. Packet 1 or 2: the other two
/// frames are written, identical to the dav1d 1.5.5 CLI's Y4M of the same file (MD5s below);
/// for the last packet that is the clean dump without its last frame. Packet 0 (the sequence
/// header): every packet fails, no frame, exit status 1.
#[test]
fn av1_dump_of_a_clip_with_a_garbage_packet() {
    let tmp = tempfile::tempdir().unwrap();
    let clean_file = tmp.path().join("clean.y4m");
    let out = decode(
        &test_data("av1_aomenc_33x17_420.ivf"),
        &["--av1", "--y4m", "-o", clean_file.to_str().unwrap()],
    );
    assert!(out.status.success(), "{out:?}");
    assert!(out.stderr.is_empty(), "a clean clip warns about nothing");
    let clean = std::fs::read(&clean_file).unwrap();
    let frame = 6 + 33 * 17 + 2 * 17 * 9;

    for (k, dav1d_md5) in [
        (1, "a5ab26f6a968f03fa0701bd15d638128"),
        (2, "fb3292f6138081e1274c129c77bc3965"),
    ] {
        let file = with_garbage_packet(tmp.path(), k);
        let out_file = tmp.path().join(format!("garbage{k}.y4m"));
        let out = decode(&file, &["--av1", "--y4m", "-o", out_file.to_str().unwrap()]);
        assert!(out.status.success(), "{out:?}");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains(&format!("packet {k} (ts={k}) skipped")),
            "{stderr}"
        );
        assert!(String::from_utf8_lossy(&out.stdout).contains("Wrote 2 frame(s)"));
        assert_eq!(md5_of(&out_file), dav1d_md5, "garbage packet {k}");
        if k == 2 {
            assert_eq!(
                std::fs::read(&out_file).unwrap(),
                clean[..clean.len() - frame]
            );
        }
    }

    let file = with_garbage_packet(tmp.path(), 0);
    let out_file = tmp.path().join("garbage0.y4m");
    let out = decode(&file, &["--av1", "--y4m", "-o", out_file.to_str().unwrap()]);
    assert!(!out.status.success(), "{out:?}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(stderr.matches(" skipped: ").count(), 3, "{stderr}");
    assert!(stderr.contains("No frames decoded"), "{stderr}");
    assert!(!out_file.exists());
}

/// The fuzz clip cut inside packet 3's 12-byte header, or one byte into its payload: the
/// partial packet is dropped and packets 0..=2 are listed and dumped, a prefix of the full
/// dump's frames, as the dav1d 1.5.5 CLI does with both cut files (byte-identical Y4M).
#[test]
fn av1_dump_of_a_truncated_ivf_keeps_the_whole_packets() {
    let ivf = std::fs::read(test_data(HANG_CLIP)).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let (at, _) = ivf_packets(&ivf)[3];
    let full_file = tmp.path().join("full.y4m");
    assert!(decode(
        &test_data(HANG_CLIP),
        &["--av1", "--y4m", "-o", full_file.to_str().unwrap()],
    )
    .status
    .success());
    let full = std::fs::read(&full_file).unwrap();
    for cut in [at - 6, at + 1] {
        let file = tmp.path().join(format!("cut{cut}.ivf"));
        std::fs::write(&file, &ivf[..cut]).unwrap();
        let out_file = tmp.path().join(format!("cut{cut}.y4m"));
        let out = decode(&file, &["--av1", "--y4m", "-o", out_file.to_str().unwrap()]);
        assert!(out.status.success(), "cut at {cut}: {out:?}");
        assert!(String::from_utf8_lossy(&out.stdout).contains("Total: 3 frame(s)"));
        // The dropped packet is reported once (#928), as dav1d reports a cut payload.
        let stderr = String::from_utf8_lossy(&out.stderr);
        let what = if cut < at {
            "6 of the 12 header bytes"
        } else {
            "1 of "
        };
        assert_eq!(
            stderr
                .matches(&format!("Warning: IVF packet 3 at byte {}: ", at - 12))
                .count(),
            1,
            "{stderr}"
        );
        assert!(stderr.contains(what), "{stderr}");
        // Only the Y4M rate differs (F15:2, as dav1d writes too: 30 fps scaled by the 3 packets
        // present over the IVF header's frame count, still 12); the frames do not.
        let got = std::fs::read(&out_file).unwrap();
        let header = got.iter().position(|&b| b == b'\n').unwrap() + 1;
        assert_eq!(
            got[header..],
            full[HANG_HEADER..HANG_HEADER + 3 * HANG_FRAME],
            "cut at {cut}"
        );
    }
}

/// #928: a garbage packet size after the last packet of a clean clip (a 4 GB size field and a
/// few bytes). The table and the dump keep the clip's 3 frames, and the garbage is one warning
/// and one parse error instead of "IVF parse error" and exit 1. The Y4M is byte for byte the
/// dav1d 1.5.5 CLI's of the same file (`dav1d -i garbage_size.ivf -o out.y4m`, MD5 below: the
/// clean frames, and F40:1 because dav1d's rate counts the garbage as a 4th packet).
/// `--regress` counts the garbage as the stream's error.
#[test]
fn av1_dump_of_a_clip_with_a_garbage_packet_size_keeps_the_packets_before_it() {
    let tmp = tempfile::tempdir().unwrap();
    let clean_file = tmp.path().join("clean.y4m");
    let clean = test_data("av1_aomenc_33x17_420.ivf");
    assert!(decode(
        &clean,
        &["--av1", "--y4m", "-o", clean_file.to_str().unwrap()]
    )
    .status
    .success());
    let mut ivf = std::fs::read(&clean).unwrap();
    let at = ivf.len();
    ivf.extend(0xFFFF_FF00u32.to_le_bytes());
    ivf.extend([0x77; 9]);
    let file = tmp.path().join("garbage_size.ivf");
    std::fs::write(&file, &ivf).unwrap();

    let out_file = tmp.path().join("garbage_size.y4m");
    let out = decode(&file, &["--av1", "--y4m", "-o", out_file.to_str().unwrap()]);
    assert!(out.status.success(), "{out:?}");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("Total: 3 frame(s)"), "{stdout}");
    assert!(stdout.contains("Wrote 3 frame(s)"), "{stdout}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(
        stderr
            .matches(&format!(
                "Warning: IVF packet 3 at byte {at}: size 4294967040 exceeds the maximum"
            ))
            .count(),
        1,
        "{stderr}"
    );
    assert!(stderr.contains("1 parse error(s)"), "{stderr}");
    assert_eq!(md5_of(&out_file), "d12cd183f10298b1b230c49774390f2f");
    let (got, want) = (
        std::fs::read(&out_file).unwrap(),
        std::fs::read(&clean_file).unwrap(),
    );
    let body = |y4m: &[u8]| y4m[y4m.iter().position(|&b| b == b'\n').unwrap()..].to_vec();
    assert_eq!(body(&got), body(&want));

    let regress = decode(&file, &["--av1", "--regress"]);
    assert!(!regress.status.success(), "{regress:?}");
    assert!(decode(&clean, &["--av1", "--regress"]).status.success());
}

bitvue_test_alloc::install!();
