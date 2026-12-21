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

// #965 ─────────────────────────────────────────────────────────────────────────

/// The `Codec:` line and the `Total: N frame(s)` count of a decode.
fn codec_and_total(out: &Output) -> (String, usize) {
    let stdout = String::from_utf8_lossy(&out.stdout);
    let codec = stdout
        .lines()
        .find_map(|l| l.strip_prefix("Codec:"))
        .map(|c| c.trim().to_string())
        .unwrap_or_default();
    let total = stdout
        .lines()
        .find_map(|l| l.trim().strip_prefix("Total: "))
        .and_then(|t| t.split_whitespace().next()?.parse().ok())
        .unwrap_or(0);
    (codec, total)
}

/// Every raw Annex B clip of test_data, opened without a codec flag, decodes as the codec
/// `ffprobe -show_entries stream=codec_name` names (h264 / hevc), not always HEVC.
#[test]
fn every_annex_b_clip_decodes_as_its_own_codec_without_a_flag() {
    let dir = test_data("");
    let mut seen = 0;
    for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
        let want = match ext {
            "h264" | "264" => "AVC/H.264",
            "hevc" | "265" => "HEVC/H.265",
            _ => continue,
        };
        let out = decode(&path, &[]);
        assert!(out.status.success(), "{path:?}: {out:?}");
        let (codec, total) = codec_and_total(&out);
        assert_eq!(codec, want, "{path:?}");
        let name = path.file_name().unwrap().to_str().unwrap();
        let pictures = AVC_PICTURES
            .iter()
            .chain(&HEVC_PICTURES)
            .find(|(clip, _)| *clip == name)
            .unwrap_or_else(|| panic!("{name}: no picture count recorded"))
            .1;
        assert_eq!(total, pictures, "{name}");
        seen += 1;
    }
    assert!(seen >= 28, "{seen}");
}

// #966 ─────────────────────────────────────────────────────────────────────────

/// Pictures of the H.264 clips: `ffprobe -count_frames -show_entries stream=nb_read_frames`,
/// except the ASO clip, which FFmpeg splits at each first_mb_in_slice 0 slice into 16; it holds
/// the 8 pictures of the ordered clip (test_data/README.md). The three `*_field_*` clips are
/// coded as field pictures: a row per field, twice FFmpeg's frame count.
const AVC_PICTURES: [(&str, usize); 44] = [
    ("avc_jm_cabac_444_8x8_qp6_48x32.h264", 2),
    ("avc_jm_cabac_444_field_qp10_48x32.h264", 6),
    ("avc_jm_cabac_i16_444_field_qp18_48x32.h264", 6),
    ("avc_jm_cabac_i16_444_qp18_48x32.h264", 3),
    ("avc_jm_cabac_idc1_field_48x32.h264", 12),
    ("avc_jm_cabac_idc2_ipcm_48x32.h264", 3),
    ("avc_test.h264", 30),
    ("avc_x264_33x17_444.h264", 3),
    ("avc_x264_34x18_420_10bit.h264", 3),
    ("avc_x264_34x18_422.h264", 3),
    ("avc_x264_baseline_aso_64x64.h264", 8),
    ("avc_x264_baseline_slices4_64x64.h264", 8),
    ("avc_x264_cabac_400_48x32.h264", 6),
    ("avc_x264_cabac_422_48x32.h264", 6),
    ("avc_x264_cabac_444_48x32.h264", 6),
    ("avc_x264_cabac_8x8dct_96x64.h264", 12),
    ("avc_x264_cabac_intra_64x48.h264", 3),
    ("avc_x264_cabac_lossless_10bit_48x32.h264", 3),
    ("avc_x264_cabac_mvjump_48x32.h264", 4),
    ("avc_x264_cabac_pb_refs3_96x64.h264", 12),
    ("avc_x264_cabac_qp1_10bit_48x32.h264", 3),
    ("avc_x264_cabac_qp1_48x32.h264", 4),
    ("avc_x264_cabac_slices3_cip_qp44_96x64.h264", 12),
    ("avc_x264_cavlc_400_48x32.h264", 6),
    ("avc_x264_cavlc_400_noise_intra_qp32_96x64.h264", 4),
    ("avc_x264_cavlc_400_noise_p_qp24_96x64.h264", 4),
    ("avc_x264_cavlc_422_48x32.h264", 6),
    ("avc_x264_cavlc_422_noise_qp26_64x48.h264", 4),
    ("avc_x264_cavlc_422_noise_qp36_64x48.h264", 4),
    ("avc_x264_cavlc_444_48x32.h264", 6),
    ("avc_x264_cavlc_8x8dct_96x64.h264", 12),
    ("avc_x264_cavlc_desat_intra_qp44_96x64.h264", 4),
    ("avc_x264_cavlc_gray_intra_qp36_96x64.h264", 4),
    ("avc_x264_cavlc_gray_pb_qp44_96x64.h264", 4),
    ("avc_x264_cavlc_intra_64x48.h264", 3),
    ("avc_x264_cavlc_lossless_10bit_48x32.h264", 3),
    ("avc_x264_cavlc_pb_refs3_96x64.h264", 12),
    ("avc_x264_cavlc_qp1_10bit_48x32.h264", 3),
    ("avc_x264_cavlc_qp1_48x32.h264", 4),
    ("avc_x264_cavlc_slices3_cip_qp44_96x64.h264", 12),
    ("avc_x264_mmco5_poc0_64x32.h264", 30),
    ("avc_x264_mmco5_poc2_64x32.h264", 15),
    ("avc_x264_slices4_mbaff_64x128.h264", 12),
    ("sample_h264.264", 60),
];

// #971 ─────────────────────────────────────────────────────────────────────────

/// Pictures of the HEVC clips: `ffprobe -count_frames -show_entries stream=nb_read_frames`,
/// except the two synthetic header clips, whose third picture FFmpeg does not decode (SCC not
/// implemented, duplicate POC), and the two 16-bit `hevc_hm_444_16bit_*` clips, which FFmpeg
/// does not decode at all: there it is the number of first_slice_segment_in_pic_flag 1
/// segments (FFmpeg's parser makes as many packets, `-show_entries packet=size`).
const HEVC_PICTURES: [(&str, usize); 31] = [
    ("hevc_hm_422_10bit_pcm_64x32.hevc", 2),
    ("hevc_hm_444_16bit_extprec_64x32.hevc", 2),
    ("hevc_hm_444_16bit_tiles_wpp_512x64.hevc", 1),
    ("hevc_hm_444_lossless_rdpcm_64x64.hevc", 3),
    ("hevc_hm_444_rext_64x64.hevc", 3),
    ("hevc_hm_444_rext_p_ctu64_64x64.hevc", 4),
    ("hevc_hm_dep_slices_wpp_128x64.hevc", 4),
    ("hevc_hm_tiles_pcm_512x128.hevc", 3),
    ("hevc_synthetic_pps_multilayer.hevc", 3),
    ("hevc_synthetic_scc_headers.hevc", 3),
    ("hevc_test.hevc", 30),
    ("hevc_x265_12bit_qp1_48x32.hevc", 3),
    ("hevc_x265_400_64x64.hevc", 4),
    ("hevc_x265_444_cu32_tu4_64x64.hevc", 3),
    ("hevc_x265_amp_tskip_dqp_96x64.hevc", 8),
    ("hevc_x265_cra_poc100_64x32.hevc", 104),
    ("hevc_x265_cra_rasl_64x32.hevc", 9),
    ("hevc_x265_hrd_vui_64x64.hevc", 3),
    ("hevc_x265_main10_wpp_cu_lossless_64x64.hevc", 4),
    ("hevc_x265_radl_64x32.hevc", 7),
    ("hevc_x265_scaling_list_64x64.hevc", 3),
    ("hevc_x265_skip_corner_lossless_64x64.hevc", 8),
    ("hevc_x265_skip_wpp_sao_64x64.hevc", 8),
    ("hevc_x265_slices_64x64.hevc", 8),
    ("hevc_x265_sps_ext_64x64.hevc", 3),
    ("hevc_x265_sps_rps_64x64.hevc", 8),
    ("hevc_x265_sps_rps_interpred_64x64.hevc", 8),
    ("hevc_x265_vps_hrd_64x64.hevc", 3),
    ("hevc_x265_weighted_pred_400_64x64.hevc", 12),
    ("hevc_x265_weighted_pred_64x64.hevc", 12),
    ("sample_hevc.265", 60),
];

/// The HEVC VCL NAL units (type < 32) of an Annex B stream, without start codes or the zero
/// bytes in front of the next one.
fn hevc_vcl_units(data: &[u8]) -> Vec<&[u8]> {
    let starts: Vec<usize> = (0..data.len().saturating_sub(2))
        .filter(|&k| data[k..k + 3] == [0, 0, 1])
        .map(|k| k + 3)
        .collect();
    let mut units = Vec::new();
    for (n, &start) in starts.iter().enumerate() {
        let mut end = starts.get(n + 1).map_or(data.len(), |&next| next - 3);
        while end > start && data[end - 1] == 0 {
            end -= 1;
        }
        if (data[start] >> 1) & 0x3F < 32 {
            units.push(&data[start..end]);
        }
    }
    units
}

/// The two x265 clips of two slice segments per picture: one row per picture (16 rows before),
/// whose size is FFmpeg's packet (`ffprobe -show_entries packet=size`) less the two start codes
/// (4 + 3 bytes; HEVC rows count NAL units without them); the first packet also holds the VPS,
/// SPS and PPS. Each row is the picture's two NAL units: their MD5 is the MD5 of those bytes.
#[test]
fn an_hevc_picture_of_two_slice_segments_is_one_row() {
    for (clip, ffprobe_sizes, params) in [
        (
            "hevc_x265_slices_64x64.hevc",
            [961, 139, 37, 51, 936, 138, 72, 53],
            86,
        ),
        (
            "hevc_x265_skip_wpp_sao_64x64.hevc",
            [1110, 38, 33, 34, 41, 36, 35, 41],
            87,
        ),
    ] {
        let out = decode(&test_data(clip), &["--md5"]);
        assert!(out.status.success(), "{out:?}");
        let rows = size_md5_rows(&out.stdout);
        let sizes: Vec<usize> = rows.iter().map(|r| r.0).collect();
        let want: Vec<usize> = ffprobe_sizes
            .iter()
            .enumerate()
            .map(|(i, s)| if i == 0 { s - params } else { s - 7 })
            .collect();
        assert_eq!(sizes, want, "{clip}");
        // the MD5 of a row is over its two NAL units, header bytes first
        let data = std::fs::read(test_data(clip)).unwrap();
        let units = hevc_vcl_units(&data);
        assert_eq!(units.len(), 16, "{clip}");
        for (row, pair) in rows.iter().zip(units.chunks(2)) {
            let md5 = format!("{:x}", md5::compute(pair.concat()));
            assert_eq!(row.1, md5, "{clip}");
        }
    }
}

/// (Size, MD5) of each row of a `--md5` frame table.
fn size_md5_rows(stdout: &[u8]) -> Vec<(usize, String)> {
    String::from_utf8_lossy(stdout)
        .lines()
        .skip_while(|l| !l.starts_with("---"))
        .skip(1)
        .map_while(|l| {
            let cols: Vec<_> = l.split_whitespace().collect();
            cols.first()?.parse::<usize>().ok()?;
            Some((cols.get(2)?.parse().ok()?, cols.last()?.to_string()))
        })
        .collect()
}

/// A picture of four slices is one row whose size and MD5 are its four NAL units': FFmpeg's
/// packets (`ffmpeg -i <clip> -c copy -f framemd5 -`) of the P pictures hold exactly those
/// bytes (the I pictures' packets also hold the SPS, PPS and SEI before them). It used to be
/// four rows, 32 for the clip.
#[test]
fn a_picture_of_four_slices_is_one_row_with_ffmpeg_s_packet_size_and_md5() {
    let out = decode(
        &test_data("avc_x264_baseline_slices4_64x64.h264"),
        &["--avc", "--md5"],
    );
    assert!(out.status.success(), "{out:?}");
    let rows = size_md5_rows(&out.stdout);
    assert_eq!(rows.len(), 8);
    let ffmpeg = [
        (1, 260, "f50003ab34785f79d7c06d9994508aa5"),
        (2, 241, "3faee790f6c8b8866d349ce5c1261f49"),
        (3, 180, "024614d6e41a049aa89b9d6b6661c042"),
        (5, 272, "3d760435c5eb6eec1f2ea0a1a12a46d5"),
        (6, 247, "2fb9afcd1f4db1ae592c4b7651eb4ede"),
        (7, 168, "85f0ae72b6bc241cea8bd122b9327bbc"),
    ];
    for (row, size, md5) in ffmpeg {
        assert_eq!(rows[row], (size, md5.to_string()), "row {row}");
    }
    // the I pictures: FFmpeg's packet less the SPS, PPS and SEI in front (1843 - 668, 1342 - 36)
    assert_eq!((rows[0].0, rows[4].0), (1175, 1306));
}

/// The same pictures with their slices in arbitrary order: 8 rows of the same sizes, POC
/// 0 2 4 6 0 2 4 6 (FFmpeg `-debug pict` on the ordered clip).
#[test]
fn arbitrary_slice_order_gives_the_same_pictures() {
    let ordered = decode(&test_data("avc_x264_baseline_slices4_64x64.h264"), &[]);
    let aso = decode(&test_data("avc_x264_baseline_aso_64x64.h264"), &[]);
    let (o, a) = (table_rows(&ordered.stdout), table_rows(&aso.stdout));
    assert_eq!(a, o);
    let pts: Vec<_> = a.iter().map(|(_, p)| *p).collect();
    assert_eq!(pts, [0, 2, 4, 6, 0, 2, 4, 6]);
    let sizes =
        |out: &Output| -> Vec<usize> { size_md5_rows(&out.stdout).iter().map(|r| r.0).collect() };
    let with_md5 = |name| decode(&test_data(name), &["--md5"]);
    assert_eq!(
        sizes(&with_md5("avc_x264_baseline_aso_64x64.h264")),
        sizes(&with_md5("avc_x264_baseline_slices4_64x64.h264"))
    );
}

/// MBAFF, four slices per picture, B pyramid: in display order the picture types are FFmpeg's
/// (`ffprobe -show_entries frame=pict_type`), one per picture.
#[test]
fn mbaff_pictures_in_display_order_have_ffprobe_s_types() {
    let out = decode(
        &test_data("avc_x264_slices4_mbaff_64x128.h264"),
        &["--display-order"],
    );
    assert!(out.status.success(), "{out:?}");
    let types: Vec<_> = table_rows(&out.stdout)
        .into_iter()
        .map(|(t, _)| t)
        .collect();
    assert_eq!(
        types,
        ["I", "P", "B", "B", "B", "P", "B", "B", "B", "P", "B", "P"]
    );
}

/// `bitvue export` lists the same 8 pictures (it listed 32 slices), the IDR ones as key frames.
#[test]
fn export_lists_pictures() {
    let tmp = tempfile::tempdir().unwrap();
    let csv = tmp.path().join("frames.csv");
    for clip in [
        "avc_x264_baseline_slices4_64x64.h264",
        "avc_x264_baseline_aso_64x64.h264",
    ] {
        let out = bitvue(&[
            "export",
            "--file",
            test_data(clip).to_str().unwrap(),
            "--output",
            csv.to_str().unwrap(),
            "--format",
            "csv",
        ]);
        assert!(out.status.success(), "{out:?}");
        assert!(String::from_utf8_lossy(&out.stdout).starts_with("Exported 8 frames"));
        let text = std::fs::read_to_string(&csv).unwrap();
        let keys: Vec<_> = text
            .lines()
            .skip(1)
            .map(|l| l.split(',').nth(5).unwrap() == "true")
            .collect();
        assert_eq!(
            keys,
            [true, false, false, false, true, false, false, false],
            "{clip}"
        );
    }
}

/// `--regress` counts pictures too.
#[test]
fn regress_counts_pictures() {
    let out = decode(
        &test_data("avc_x264_baseline_slices4_64x64.h264"),
        &["--regress"],
    );
    assert!(out.status.success(), "{out:?}");
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "REGRESS OK: 8 frames, 0 errors"
    );
}

/// The bytes decide over the name: an H.264 clip saved as `.hevc` or with no known extension.
#[test]
fn a_misnamed_h264_clip_still_decodes_as_h264() {
    let data = std::fs::read(test_data("avc_x264_baseline_slices4_64x64.h264")).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    for name in ["clip.hevc", "clip.bin", "clip"] {
        let file = tmp.path().join(name);
        std::fs::write(&file, &data).unwrap();
        let out = decode(&file, &[]);
        assert!(out.status.success(), "{name}: {out:?}");
        let (codec, total) = codec_and_total(&out);
        assert_eq!(codec, "AVC/H.264", "{name}");
        assert!(total > 0, "{name}");
    }
    // a forced codec is still obeyed
    let out = decode(&tmp.path().join("clip.bin"), &["--hevc"]);
    assert_eq!(codec_and_total(&out).0, "HEVC/H.265");
}

/// Bytes that tell no codec and an extension that tells none: an error naming the flags.
#[test]
fn an_annex_b_stream_of_no_telling_codec_is_an_error() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("clip.bin");
    std::fs::write(&file, [0, 0, 0, 1, 0x00, 0x01, 0x80].repeat(8)).unwrap();
    let out = decode(&file, &[]);
    assert!(!out.status.success(), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("--avc"),
        "{out:?}"
    );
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

// #929 ─────────────────────────────────────────────────────────────────────────

use bitvue_cli::commands::quality::{compute_frame_metrics, FrameMetrics};

fn bitvue(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_bitvue"))
        .args(args)
        .output()
        .unwrap()
}

/// `av1_aomenc_33x17_420.ivf` with one bit of packet 0's tile data flipped (file byte 420):
/// dav1d still decodes all three frames, each far from the clean ones, so a comparison
/// against the clean clip has finite PSNRs. `garbage` packets are then overwritten with 0xFF,
/// which dav1d refuses.
fn distorted_clip(dir: &Path, garbage: &[usize]) -> PathBuf {
    let mut ivf = std::fs::read(test_data("av1_aomenc_33x17_420.ivf")).unwrap();
    ivf[420] ^= 1;
    let packets = ivf_packets(&ivf);
    for &k in garbage {
        let (at, size) = packets[k];
        ivf[at..at + size].fill(0xff);
    }
    let file = dir.join(format!("flip420_garbage{garbage:?}.ivf"));
    std::fs::write(&file, ivf).unwrap();
    file
}

fn metrics(reference: &Path, distorted: &Path) -> Vec<FrameMetrics> {
    compute_frame_metrics(reference, distorted, "all", true, true).unwrap()
}

/// PSNR of the clean clip against the bit-flipped one, frame by frame: 10 log10(255² / MSE)
/// with the luma MSE of each pair computed outside bitvue from the two Y4M dumps
/// (633.2317290552585, 632.9001782531194, 633.2317290552585), and matching ffmpeg 8.0
/// `-lavfi "[0][1]psnr=stats_file=-"` on the same dumps: mse_y 633.23 / 632.90 / 633.23,
/// psnr_y 20.12 for each.
const ORACLE_MSE: [f64; 3] = [633.2317290552585, 632.9001782531194, 633.2317290552585];

#[test]
fn quality_values_match_an_outside_psnr_oracle() {
    let tmp = tempfile::tempdir().unwrap();
    let clean = test_data("av1_aomenc_33x17_420.ivf");
    let rows = metrics(&clean, &distorted_clip(tmp.path(), &[]));
    assert_eq!(rows.len(), 3);
    for (row, mse) in rows.iter().zip(ORACLE_MSE) {
        let want = 10.0 * (65025.0 / mse).log10();
        let got = row.psnr_db.unwrap();
        assert!(
            (got - want).abs() < 1e-9,
            "frame {}: {got} vs {want}",
            row.frame
        );
        assert!(row.skipped.is_none());
    }
}

/// Error injection, metamorphic: refusing packet k on one side, or on both, leaves row k
/// skipped and every other row exactly as it was. The refused packet used to end the whole
/// comparison ("Decode send error").
#[test]
fn a_refused_packet_is_a_skipped_row_and_moves_nothing_else() {
    let tmp = tempfile::tempdir().unwrap();
    let clean = test_data("av1_aomenc_33x17_420.ivf");
    let base = metrics(&clean, &distorted_clip(tmp.path(), &[]));
    for k in [1usize, 2] {
        let dist_only = metrics(&clean, &distorted_clip(tmp.path(), &[k]));
        let garbled_ref = with_garbage_packet(tmp.path(), k);
        let both_sides = metrics(&garbled_ref, &distorted_clip(tmp.path(), &[k]));
        let ref_only = metrics(&garbled_ref, &distorted_clip(tmp.path(), &[]));
        for (case, rows, refused) in [
            ("distorted", &dist_only, &["distorted"][..]),
            ("both", &both_sides, &["reference", "distorted"]),
            ("reference", &ref_only, &["reference"]),
        ] {
            assert_eq!(rows.len(), 3, "{case} {k}");
            for (row, before) in rows.iter().zip(&base) {
                assert_eq!(row.frame, before.frame);
                if row.frame == k {
                    let reason = row.skipped.as_deref().unwrap();
                    for side in refused {
                        assert!(
                            reason.contains(&format!("{side} packet {k} (ts={k}) refused")),
                            "{case}: {reason}"
                        );
                    }
                    assert_eq!(reason.matches("refused").count(), refused.len());
                    assert_eq!((row.psnr_db, row.ssim), (None, None));
                } else {
                    assert_eq!(row, before, "{case} packet {k}");
                }
            }
        }
    }
}

/// PSNR and SSIM are symmetric: swapping reference and distorted changes no row, skipped
/// rows included (only the side named in the reason swaps).
#[test]
fn swapping_reference_and_distorted_changes_no_value() {
    let tmp = tempfile::tempdir().unwrap();
    let a = test_data("av1_aomenc_33x17_420.ivf");
    let b = distorted_clip(tmp.path(), &[1]);
    let ab = metrics(&a, &b);
    let ba = metrics(&b, &a);
    for (x, y) in ab.iter().zip(&ba) {
        assert_eq!((x.frame, x.psnr_db), (y.frame, y.psnr_db));
        match (x.ssim, y.ssim) {
            (Some(p), Some(q)) => assert!((p - q).abs() < 1e-12, "{p} {q}"),
            (p, q) => assert_eq!(p, q),
        }
        assert_eq!(
            x.skipped
                .as_deref()
                .map(|r| r.replace("distorted", "reference")),
            y.skipped.as_deref().map(str::to_string),
        );
    }
}

/// The fuzz clip against itself: packet 3 is refused on both sides, so row 3 is skipped and
/// every other row is a frame against itself, PSNR inf and SSIM 1. Both `quality` and
/// `decode --psnr` list the 12 rows and say what the averages leave out.
#[test]
fn the_fuzz_clip_against_itself() {
    let clip = test_data(HANG_CLIP);
    let rows = metrics(&clip, &clip);
    assert_eq!(rows.len(), 12);
    for r in &rows {
        if r.frame == 3 {
            assert_eq!(
                r.skipped.as_deref(),
                Some(
                    "reference packet 3 (ts=3) refused: Decode failed: Invalid argument; \
                     distorted packet 3 (ts=3) refused: Decode failed: Invalid argument"
                )
            );
        } else {
            assert_eq!(
                (r.psnr_db, r.ssim),
                (Some(f64::INFINITY), Some(1.0)),
                "{r:?}"
            );
        }
    }

    let clip = clip.to_str().unwrap();
    let out = bitvue(&[
        "quality",
        "--reference",
        clip,
        "--distorted",
        clip,
        "-f",
        "all",
    ]);
    assert!(out.status.success(), "{out:?}");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("\n3        skipped: reference packet 3 (ts=3) refused"),
        "{stdout}"
    );
    assert!(stdout.contains("PSNR  avg=inf dB  min=inf dB"), "{stdout}");
    assert!(stdout.contains("SSIM  avg=1.0000  min=1.0000"), "{stdout}");
    assert!(
        stdout.contains("Skipped 1 of 12 frame(s); avg/min are over the other 11"),
        "{stdout}"
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    for side in ["reference", "distorted"] {
        assert!(
            stderr.contains(&format!("Warning: {side} packet 3 (ts=3) skipped")),
            "{stderr}"
        );
    }

    let out = decode(
        &test_data(HANG_CLIP),
        &["--av1", "--psnr", "--reference", clip],
    );
    assert!(out.status.success(), "{out:?}");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let psnr = &stdout[stdout.find("── PSNR").unwrap()..];
    assert_eq!(psnr.matches(" inf\n").count(), 11, "{psnr}");
    assert!(psnr.contains("\n3        skipped: "), "{psnr}");
    assert!(psnr.contains("Skipped 1 of 12 frame(s)"), "{psnr}");
}

/// Boundary: selecting only the skipped row gives no average at all, just the skip count.
/// All packets refused (packet 0, the sequence header, garbled): nothing to compare, an error.
#[test]
fn only_skipped_rows_and_nothing_decoded() {
    let tmp = tempfile::tempdir().unwrap();
    let clean = test_data("av1_aomenc_33x17_420.ivf");
    let dist = distorted_clip(tmp.path(), &[1]);
    let out = bitvue(&[
        "quality",
        "--reference",
        clean.to_str().unwrap(),
        "--distorted",
        dist.to_str().unwrap(),
        "-f",
        "1",
        "-m",
        "psnr",
    ]);
    assert!(out.status.success(), "{out:?}");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("1        skipped: distorted packet 1"),
        "{stdout}"
    );
    assert!(!stdout.contains("avg="), "{stdout}");
    assert!(stdout.contains("Skipped 1 of 1 frame(s); avg/min are over the other 0"));

    let dead = with_garbage_packet(tmp.path(), 0);
    let err = compute_frame_metrics(&clean, &dead, "all", true, false).unwrap_err();
    assert_eq!(err.to_string(), "No frames decoded from distorted file");
    let err = compute_frame_metrics(&dead, &clean, "all", true, false).unwrap_err();
    assert_eq!(err.to_string(), "No frames decoded from reference file");
}

/// `decode --psnr` is `quality --metrics psnr` (differential): same rows for a 10-bit
/// reference. It used to take the low byte of each 10-bit sample, 7.35 dB on this pair
/// instead of about 50.
#[test]
fn decode_psnr_matches_quality_on_a_10_bit_reference() {
    let dist = test_data("av1_aomenc_33x17_420.ivf");
    let reference = test_data("av1_aomenc_33x17_420_10bit.ivf");
    let rows = compute_frame_metrics(&reference, &dist, "all", true, false).unwrap();
    assert_eq!(rows.len(), 3);
    let out = decode(
        &dist,
        &[
            "--av1",
            "--psnr",
            "--reference",
            reference.to_str().unwrap(),
        ],
    );
    assert!(out.status.success(), "{out:?}");
    let stdout = String::from_utf8_lossy(&out.stdout);
    for r in &rows {
        let v = r.psnr_db.unwrap();
        assert!(v > 45.0, "{v}");
        assert!(
            stdout.contains(&format!("\n{:<8} {:.2}\n", r.frame, v)),
            "{stdout}"
        );
    }
}

/// #928 and #929 together: a garbage tail on the distorted clip is one truncation warning,
/// and the packets before it are compared as usual; a refused packet inside it is still a
/// skipped row.
#[test]
fn quality_of_a_clip_with_a_garbage_tail_and_a_refused_packet() {
    let tmp = tempfile::tempdir().unwrap();
    let clean = test_data("av1_aomenc_33x17_420.ivf");
    let base = metrics(&clean, &distorted_clip(tmp.path(), &[]));
    for garbage in [&[][..], &[1]] {
        let mut ivf = std::fs::read(distorted_clip(tmp.path(), garbage)).unwrap();
        ivf.extend(0xFFFF_FF00u32.to_le_bytes());
        ivf.extend([0x77; 9]);
        let file = tmp.path().join(format!("tail{garbage:?}.ivf"));
        std::fs::write(&file, &ivf).unwrap();
        let rows = metrics(&clean, &file);
        assert_eq!(rows.len(), 3, "{garbage:?}");
        for (row, before) in rows.iter().zip(&base) {
            if garbage.contains(&row.frame) {
                assert!(row.skipped.is_some(), "{row:?}");
            } else {
                assert_eq!(row, before);
            }
        }
        let out = bitvue(&[
            "quality",
            "--reference",
            clean.to_str().unwrap(),
            "--distorted",
            file.to_str().unwrap(),
            "-f",
            "all",
        ]);
        assert!(out.status.success(), "{out:?}");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(
            stderr.matches("Warning: IVF packet 3 at byte").count(),
            1,
            "{stderr}"
        );
    }
}

/// The inputs `compute_frame_metrics` refuses before decoding anything.
#[test]
fn quality_input_errors() {
    let tmp = tempfile::tempdir().unwrap();
    let ivf = test_data("av1_aomenc_33x17_420.ivf");
    let missing = tmp.path().join("missing.ivf");
    let err = |r: &Path, d: &Path, p, s| {
        compute_frame_metrics(r, d, "all", p, s)
            .unwrap_err()
            .to_string()
    };
    assert!(err(&missing, &ivf, true, false).starts_with("Reference file not found"));
    assert!(err(&ivf, &missing, true, false).starts_with("Distorted file not found"));
    assert_eq!(
        err(&ivf, &ivf, false, false),
        "At least one of psnr/ssim must be requested"
    );
    let hevc = test_data("hevc_x265_cra_poc100_64x32.hevc");
    assert!(err(&ivf, &hevc, true, false).starts_with("Quality metrics currently require AV1 IVF"));
    assert!(err(&hevc, &ivf, true, false).starts_with("Quality metrics currently require AV1 IVF"));
    // A frame spec past the rows is a warning, not a row; a bad spec is an error.
    assert!(compute_frame_metrics(&ivf, &ivf, "9", true, false)
        .unwrap()
        .is_empty());
    assert!(compute_frame_metrics(&ivf, &ivf, "x", true, false).is_err());
    let out = bitvue(&[
        "quality",
        "--reference",
        ivf.to_str().unwrap(),
        "--distorted",
        ivf.to_str().unwrap(),
        "-m",
        "vmaf",
    ]);
    assert!(!out.status.success());
    let out = bitvue(&[
        "quality",
        "--reference",
        ivf.to_str().unwrap(),
        "--distorted",
        ivf.to_str().unwrap(),
        "-m",
        "ssim",
    ]);
    assert!(out.status.success(), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stdout).contains("SSIM  avg=1.0000"));
}

bitvue_test_alloc::install!();
