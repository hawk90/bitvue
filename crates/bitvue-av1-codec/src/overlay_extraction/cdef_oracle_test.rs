//! Per-8x8 CDEF data of every decoded frame against dav1d (#983).
//!
//! Ground truth: a dav1d 1.5.5 build (`.refs/dav1d`) whose `dav1d_decode_frame_main` prints, after
//! the frame's last superblock row, each 8x8 block's `cdef_idx` (`lf_mask->cdef_idx`, what
//! `cdef_apply` filters with) and whether its `noskip_mask` bits are clear, in the same text form
//! as [`dump`] (`dav1d -i clip.ivf --muxer null --threads 1`). The digests below are FNV-1a over
//! that text for every frame that codes `cdef_params`; each one was checked equal to the dav1d
//! print before it was pinned. Frames without `cdef_params` are left out: dav1d still reads a
//! 0-bit `cdef_idx` there and records `0`, where the spec (5.11.56) and this crate keep `-1`.

use super::stream_state::{frame_units, StreamDecodeState};
use crate::advanced_features::cdef_blocks;
use crate::obu::{ObuIterator, ObuType};

fn sequence_of(packets: &[crate::ivf::IvfFrame]) -> (crate::SequenceHeader, Vec<u8>) {
    for packet in packets {
        let mut iter = ObuIterator::new(&packet.data);
        while let Some(Ok(found)) = iter.next_obu_with_offset() {
            if found.obu.header.obu_type == ObuType::SequenceHeader {
                let raw = packet.data[found.offset..found.offset + found.consumed].to_vec();
                return (
                    crate::parse_sequence_header(&found.obu.payload).unwrap(),
                    raw,
                );
            }
        }
    }
    panic!("stream has no sequence header");
}

/// Every decoded frame, decode order: `CDEFFRAME poc=.. w=.. h=.. bits=..` then one `R` line per
/// row of 8x8 blocks, each block `idx` with an `s` suffix when skipped. Frames without
/// `cdef_params` print `CDEFOFF poc=..` only, with whether every coding unit kept `cdef_idx = -1`.
pub(super) fn dump(ivf: &[u8]) -> String {
    use std::fmt::Write;
    let (_hdr, packets) = crate::ivf::parse_ivf_frames(ivf).unwrap();
    let (seq, seq_bytes) = sequence_of(&packets);
    let mut state = StreamDecodeState::new();
    let mut out = String::new();
    for packet in &packets {
        let units = frame_units(&packet.data, seq.reduced_still_picture_header);
        for unit in &units {
            let obu_data = [seq_bytes.as_slice(), unit.as_slice()].concat();
            let frame = state.decode_next(&obu_data, &seq).unwrap();
            if !frame.cdef_enabled {
                writeln!(
                    out,
                    "CDEFOFF poc={} intrabc={} lossless={} units_unset={}",
                    frame.order_hint,
                    frame.allow_intrabc,
                    frame.coded_lossless,
                    frame
                        .decoded
                        .as_ref()
                        .is_some_and(|d| d.units.iter().all(|u| u.cdef_idx == -1))
                )
                .unwrap();
                continue;
            }
            let decoded = frame.decoded.as_ref().expect("a frame unit is decoded");
            assert!(decoded.outcome.is_verified(), "poc {}", frame.order_hint);
            let (w, h) = (frame.dimensions.width, frame.dimensions.height);
            writeln!(
                out,
                "CDEFFRAME poc={} w={w} h={h} bits={}",
                frame.order_hint, frame.cdef_bits
            )
            .unwrap();
            let blocks = cdef_blocks(w, h, &decoded.units);
            let cols = w.div_ceil(8) as usize;
            assert_eq!(blocks.len(), cols * h.div_ceil(8) as usize);
            for row in blocks.chunks(cols) {
                out.push('R');
                for b in row {
                    write!(out, " {}{}", b.cdef_idx, if b.skip { "s" } else { "" }).unwrap();
                }
                out.push('\n');
            }
        }
        if units.is_empty() {
            let obu_data = [seq_bytes.as_slice(), packet.data.as_slice()].concat();
            state.skip_unit(&obu_data).unwrap();
        }
    }
    out
}

fn fnv(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

/// The dump with `CDEFOFF` frames left out, as compared with dav1d.
fn filtered_frames(dump: &str) -> String {
    dump.lines()
        .filter(|l| !l.starts_with("CDEFOFF"))
        .map(|l| format!("{l}\n"))
        .collect()
}

/// `BITVUE_CDEF_DUMP=dir` writes each clip's dump there, for comparison with dav1d.
fn check(name: &str, ivf: &[u8], expected: u64) {
    let dump = dump(ivf);
    if let Some(dir) = std::env::var_os("BITVUE_CDEF_DUMP") {
        std::fs::write(
            std::path::Path::new(&dir).join(format!("{name}.txt")),
            &dump,
        )
        .unwrap();
    }
    assert_eq!(fnv(&filtered_frames(&dump)), expected, "{name}");
}

macro_rules! cdef_case {
    ($name:ident, $file:literal, $hash:expr) => {
        #[test]
        fn $name() {
            check(
                $file,
                include_bytes!(concat!("../../../../test_data/", $file)),
                $hash,
            );
        }
    };
}

// Each digest equals the dav1d print's: 54 of the 62 committed IVF clips matched block for block
// (the other 8 are VP9 or fuzz clips that do not decode). These cover 64 and 128 superblocks, 4:2:0
// / 4:2:2 / 4:4:4 / monochrome, 10-bit, `cdef_bits` 0..=3, sizes that are not multiples of 8 or
// 64 (1x1, 33x17, 194x72), super-resolution, tiles and tile groups, and three encoders.
cdef_case!(
    aomenc_testsrc2,
    "av1_aomenc_testsrc2.ivf",
    2076897573382532636
);
cdef_case!(test, "av1_test.ivf", 843460740097703997);
cdef_case!(
    aomenc_globalmotion,
    "av1_aomenc_globalmotion.ivf",
    1102613326914463701
);
cdef_case!(
    aomenc_128x128_422_sb128,
    "av1_aomenc_128x128_422_sb128.ivf",
    17380759438093468334
);
cdef_case!(
    aomenc_128x128_444_sb128,
    "av1_aomenc_128x128_444_sb128.ivf",
    17380759438093468334
);
cdef_case!(
    aomenc_256x144_mono,
    "av1_aomenc_256x144_mono.ivf",
    8516940510372859246
);
cdef_case!(
    aomenc_33x17_420_10bit,
    "av1_aomenc_33x17_420_10bit.ivf",
    8441897133112430988
);
cdef_case!(
    aomenc_superres_random,
    "av1_aomenc_superres_random.ivf",
    5284886265844998352
);
cdef_case!(
    aomenc_superres,
    "av1_aomenc_superres.ivf",
    2595419211844391945
);
cdef_case!(aomenc_tiles5, "av1_aomenc_tiles5.ivf", 119026483769234008);
cdef_case!(
    aomenc_tilegroups,
    "av1_aomenc_tilegroups.ivf",
    12276574474538488677
);
cdef_case!(
    rav1e_testsrc2,
    "av1_rav1e_testsrc2.ivf",
    15458637045568729076
);
cdef_case!(
    svtav1_testsrc2,
    "av1_svtav1_testsrc2.ivf",
    11730011820675230052
);
cdef_case!(
    aomenc_1x1_420,
    "av1_aomenc_1x1_420.ivf",
    1669805603903832381
);
cdef_case!(aomenc_194x72, "av1_aomenc_194x72.ivf", 7078891921520333867);
cdef_case!(
    aomenc_segmentation_palette,
    "av1_aomenc_segmentation_palette.ivf",
    14428151161243690186
);
cdef_case!(
    aomenc_delta_lf,
    "av1_aomenc_delta_lf.ivf",
    519746908700113222
);
cdef_case!(
    aomenc_skipmode_palette,
    "av1_aomenc_skipmode_palette.ivf",
    8807623333836409821
);
cdef_case!(
    aomenc_352x288_mono_lr,
    "av1_aomenc_352x288_mono_lr.ivf",
    17070830896599228290
);
cdef_case!(
    svtav1_intrabc_allowed,
    "av1_svtav1_intrabc_allowed.ivf",
    4714235002907633628
);
cdef_case!(sample_av1, "sample_av1.ivf", 14131770440553754009);

/// Lossless and intra-block-copy frames code no `cdef_params` (spec 5.9.19): nothing filtered.
#[test]
fn lossless_and_intrabc_clips_have_no_cdef_frame() {
    for (name, data) in [
        (
            "lossless",
            &include_bytes!("../../../../test_data/av1_aomenc_lossless_testsrc2.ivf")[..],
        ),
        (
            "lossless tiled",
            include_bytes!("../../../../test_data/av1_aomenc_lossless_tiled.ivf"),
        ),
        (
            "lossless 444",
            include_bytes!("../../../../test_data/av1_aomenc_24x24_444_lossless.ivf"),
        ),
        (
            "intrabc",
            include_bytes!("../../../../test_data/av1_aomenc_intrabc_glyphs.ivf"),
        ),
    ] {
        let dump = dump(data);
        assert!(dump.lines().count() >= 2, "{name}");
        assert!(
            dump.lines().all(|l| l.starts_with("CDEFOFF")),
            "{name}: {dump}"
        );
        assert!(
            dump.lines()
                .all(|l| l.contains("intrabc=true") || l.contains("lossless=true")),
            "{name}: {dump}"
        );
    }
}

/// The key frame of the aomenc clip uses intra block copy, so CDEF is off there; every later
/// frame codes it, and the hidden frames use two strength sets.
#[test]
fn aomenc_testsrc2_cdef_frames() {
    let dump = dump(include_bytes!(
        "../../../../test_data/av1_aomenc_testsrc2.ivf"
    ));
    let headers: Vec<&str> = dump.lines().filter(|l| !l.starts_with('R')).collect();
    assert_eq!(
        headers[0],
        "CDEFOFF poc=0 intrabc=true lossless=false units_unset=true"
    );
    assert_eq!(headers[1], "CDEFFRAME poc=11 w=320 h=240 bits=1");
    assert_eq!(headers[4], "CDEFFRAME poc=1 w=320 h=240 bits=0");
    assert_eq!(headers.len(), 13);
}

/// Scratch: `BITVUE_CDEF_DUMP=dir cargo test -p bitvue-av1-codec --lib dump_every_clip -- --ignored`
#[test]
#[ignore]
fn dump_every_clip() {
    let dir = std::env::var_os("BITVUE_CDEF_DUMP").unwrap();
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../test_data");
    for entry in std::fs::read_dir(root).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|e| e == "ivf") {
            let data = std::fs::read(&path).unwrap();
            let name = path.file_name().unwrap().to_string_lossy().to_string();
            match std::panic::catch_unwind(|| dump(&data)) {
                Ok(d) => std::fs::write(std::path::Path::new(&dir).join(format!("{name}.txt")), d)
                    .unwrap(),
                Err(_) => eprintln!("FAILED {name}"),
            }
        }
    }
}
