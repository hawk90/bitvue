//! Golden hashes of the whole parse output of every H.264 clip in test_data (#648): the
//! refactor of the long parser functions must leave every byte of it unchanged.
//!
//! Per clip, the Debug text of: `parse_avc` (SPS/PPS maps sorted by id, slice headers, SEI,
//! partitions), `parse_slice_macroblocks` of every slice NAL unit (the macroblocks it read with
//! mb_type, skip, QP, MVDs and ref_idx, whether it read the slice to its end, or the error), per
//! picture the `decode_outcome` and the six `extract_*_grid` overlays, and the error paths:
//! every SPS/PPS/slice NAL unit cut to 1/8..7/8 of its payload, every slice with one byte of its
//! data flipped, and every slice without parameter sets. The hash is FNV-1a 64 over that text;
//! the counts beside it say what changed when a hash does.
//! To re-pin after an intended change: `GOLDEN_PRINT=1 cargo test -p bitvue-avc --lib golden -- --nocapture`
//! (`GOLDEN_DUMP=<dir>` writes the text of each clip, to compare two revisions).
//!
//! Re-pinned for #1130: the walk no longer pads undecoded macroblocks (base QP, Inter, zero
//! MV, a type guessed from the slice type), so every cell it did not read is now missing; the
//! cells it did read were checked against FFmpeg's `-debug mb_type+qp` per picture.
//!
//! Re-pinned for #1105: the CAVLC walk reads every macroblock_layer() to its end. Compared with
//! the text before (`GOLDEN_DUMP`), record by record: every SliceWalk has the new (empty)
//! `syntax` field; 477 macroblocks are read that were not, 147 macroblocks the walk stopped at
//! now have their QP, 88 slice walks and 31 pictures (all of the CAVLC clips) are now complete;
//! 225 macroblocks of cut or byte-flipped slices are no longer reported, each the macroblock the
//! old walk stopped at, whose mb_pred or residual is in the damaged data; no macroblock read
//! before changed type, MVD or ref_idx, and no grid cell changed from one value to another.
//!
//! Re-pinned for #1022: the CABAC walk reads every macroblock of frame and field pictures
//! without MBAFF. Compared with the text before (`GOLDEN_DUMP`), the 22 CAVLC clips and the MBAFF
//! clip are unchanged byte for byte; in the five CABAC clips (avc_test, sample_h264 and the three
//! 33x17 / 34x18 ones), record by record: 28459 macroblocks of the unmodified slices are read
//! that were not, and 96 slice walks and 96 pictures are now complete; 131941 macroblocks of the
//! cut slices and 24835 of the byte-flipped ones are read that were not; in the 96 changed
//! pictures 28459 cells of the mb_type, prediction mode, MV mode and QP grids, 9519 ref_idx_l0
//! and 2855 ref_idx_l1 cells went from missing to a value and 28459 partition blocks were added.
//! No macroblock read before changed or is no longer reported, no walk changed between Ok and
//! Err, no grid cell changed from one value to another or to missing, and no MV is derived.

use super::grids::*;
use super::slice_mbs::parse_slice_macroblocks;

/// The Debug text of slice walks as the hashes were recorded: `SliceWalk::data_start_bit` came
/// after them, so every `, data_start_bit: N` is left out.
fn recorded(text: String) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text.as_str();
    while let Some(at) = rest.find(", data_start_bit: ") {
        out.push_str(&rest[..at]);
        let after = &rest[at + 2..];
        rest = &after[after.find(", ").unwrap_or(after.len())..];
    }
    out.push_str(rest);
    out
}
use super::Provenance;
use crate::nal::{NalUnit, NalUnitType};
use crate::{parse_avc, parse_pps, parse_slice_header, parse_sps};
use std::collections::{BTreeMap, HashMap};
use std::fmt::Write;

/// FNV-1a 64 as a `fmt::Write` sink, so the Debug text is hashed without being kept; with
/// `GOLDEN_DUMP=<dir>` the text is also kept (one record per line, the line breaks are not
/// hashed) and written to `<dir>/<clip>.txt`, to compare the text of two revisions.
struct Fnv(u64, Option<String>);

impl Write for Fnv {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        for b in s.bytes() {
            self.0 = (self.0 ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3);
        }
        if let Some(text) = &mut self.1 {
            text.push_str(s);
        }
        Ok(())
    }
}

impl Fnv {
    /// The end of a record of the kept text.
    fn end(&mut self) {
        if let Some(text) = &mut self.1 {
            text.push('\n');
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Golden {
    hash: u64,
    /// Macroblocks read from the unmodified slices: total, skipped, with an L0 MVD, with an L0
    /// ref_idx.
    mbs: (usize, usize, usize, usize),
    /// Pictures: Verified, Unverified, Scaffold.
    provenance: (usize, usize, usize),
    /// Slice NAL units whose macroblock parse returned an error.
    mb_errors: usize,
}

fn clip(name: &str) -> Vec<u8> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test_data");
    std::fs::read(root.join(name)).unwrap_or_else(|e| panic!("{name}: {e}"))
}

fn truncated(nal: &NalUnit, eighths: usize) -> NalUnit {
    let mut cut = nal.clone();
    cut.payload.truncate(nal.payload.len() * eighths / 8);
    cut
}

fn golden(data: &[u8], dump: Option<std::path::PathBuf>) -> Golden {
    let mut h = Fnv(0xcbf2_9ce4_8422_2325, dump.as_ref().map(|_| String::new()));
    let stream = parse_avc(data).unwrap();
    let sps_sorted: BTreeMap<_, _> = stream.sps_map.iter().collect();
    let pps_sorted: BTreeMap<_, _> = stream.pps_map.iter().collect();
    write!(
        h,
        "{sps_sorted:?}{pps_sorted:?}{:?}{:?}{:?}",
        stream.slices, stream.sei_messages, stream.partitions
    )
    .unwrap();
    h.end();

    let nals = &stream.nal_units;
    let sps = *sps_sorted.values().next().unwrap();
    let (sps_map, pps_map) = (&stream.sps_map, &stream.pps_map);
    let mut mbs_count = (0, 0, 0, 0);
    let mut mb_errors = 0;
    for nal in nals {
        let t = nal.header.nal_unit_type;
        for k in 1..8 {
            let cut = truncated(nal, k);
            match t {
                NalUnitType::Sps => write!(h, "{:?}", parse_sps(&cut.payload)).unwrap(),
                NalUnitType::Pps => write!(h, "{:?}", parse_pps(&cut.payload)).unwrap(),
                _ if t.has_slice_header() => {
                    let header = parse_slice_header(
                        &cut.payload,
                        sps_map,
                        pps_map,
                        t,
                        nal.header.nal_ref_idc,
                    );
                    let mbs = parse_slice_macroblocks(&cut, sps_map, pps_map);
                    write!(h, "{header:?}{}", recorded(format!("{mbs:?}"))).unwrap();
                    h.end();
                }
                _ => {}
            }
        }
        if !t.has_slice_header() {
            continue;
        }
        match parse_slice_macroblocks(nal, sps_map, pps_map) {
            Ok(walk) => {
                let mbs = &walk.mbs;
                mbs_count.0 += mbs.len();
                mbs_count.1 += mbs.iter().filter(|m| m.skip).count();
                mbs_count.2 += mbs.iter().filter(|m| m.mvd_l0.is_some()).count();
                mbs_count.3 += mbs.iter().filter(|m| m.ref_idx_l0.is_some()).count();
                write!(h, "{}", recorded(format!("{walk:?}"))).unwrap();
                h.end();
            }
            Err(e) => {
                mb_errors += 1;
                write!(h, "{e:?}").unwrap();
                h.end();
            }
        }
        // One byte of the slice data flipped, at 3/4 of the payload.
        let mut flipped = nal.clone();
        let at = flipped.payload.len() * 3 / 4;
        if let Some(b) = flipped.payload.get_mut(at) {
            *b ^= 0x55;
        }
        write!(
            h,
            "{}",
            recorded(format!(
                "{:?}",
                parse_slice_macroblocks(&flipped, sps_map, pps_map)
            ))
        )
        .unwrap();
        h.end();
        // Without parameter sets: the header does not parse.
        let empty = (HashMap::new(), HashMap::new());
        write!(
            h,
            "{}",
            recorded(format!(
                "{:?}",
                parse_slice_macroblocks(nal, &empty.0, &empty.1)
            ))
        )
        .unwrap();
        h.end();
    }

    let params: Vec<NalUnit> = nals
        .iter()
        .filter(|n| matches!(n.header.nal_unit_type, NalUnitType::Sps | NalUnitType::Pps))
        .cloned()
        .collect();
    let mut provenance = (0, 0, 0);
    for picture in crate::frames::pictures(&stream) {
        let mut pic = params.clone();
        pic.extend(picture.nal_units.iter().map(|&k| nals[k].clone()));
        let pic = &pic;
        match frame_provenance(pic, sps) {
            Provenance::Verified => provenance.0 += 1,
            Provenance::Unverified => provenance.1 += 1,
            Provenance::Scaffold => provenance.2 += 1,
        }
        write!(
            h,
            "{:?}{:?}{:?}{:?}{:?}{:?}{:?}",
            decode_outcome(pic, sps),
            extract_qp_grid(pic, sps),
            extract_mv_grid(pic, sps),
            extract_prediction_mode_grid(pic, sps),
            extract_partition_grid(pic, sps),
            extract_mb_type_grid(pic, sps),
            extract_ref_idx_grid(pic, sps),
        )
        .unwrap();
        h.end();
    }

    if let (Some(path), Some(text)) = (dump, &h.1) {
        std::fs::write(path, text).unwrap();
    }
    Golden {
        hash: h.0,
        mbs: mbs_count,
        provenance,
        mb_errors,
    }
}

/// (clip, golden): re-pinned for #1130, #1105 and #1022 (see the module docs); the
/// `avc_x264_cavlc_*` clips added with #1105 (the `_noise_`, `gray_` and `desat_` ones for CAVLC
/// table coverage), the `avc_x264_cabac_*` and `avc_jm_cabac_*` ones with #1022.
const GOLDENS: [(&str, Golden); 44] = [
    (
        "avc_test.h264",
        Golden {
            hash: 0x9d81869d1a339477,
            mbs: (9000, 8038, 422, 2406),
            provenance: (30, 0, 0),
            mb_errors: 0,
        },
    ),
    (
        "avc_x264_33x17_444.h264",
        Golden {
            hash: 0x4097e829df16f3ba,
            mbs: (18, 11, 1, 6),
            provenance: (3, 0, 0),
            mb_errors: 0,
        },
    ),
    (
        "avc_x264_34x18_420_10bit.h264",
        Golden {
            hash: 0x4368367f1d0538c9,
            mbs: (18, 12, 0, 6),
            provenance: (3, 0, 0),
            mb_errors: 0,
        },
    ),
    (
        "avc_x264_34x18_422.h264",
        Golden {
            hash: 0x802bb10554cfd589,
            mbs: (18, 9, 1, 6),
            provenance: (3, 0, 0),
            mb_errors: 0,
        },
    ),
    (
        "avc_x264_baseline_aso_64x64.h264",
        Golden {
            hash: 0x6a74cd0d9ee413b2,
            mbs: (128, 41, 55, 96),
            provenance: (8, 0, 0),
            mb_errors: 0,
        },
    ),
    (
        "avc_x264_baseline_slices4_64x64.h264",
        Golden {
            hash: 0x292d45f1a739334e,
            mbs: (128, 41, 55, 96),
            provenance: (8, 0, 0),
            mb_errors: 0,
        },
    ),
    (
        "avc_x264_mmco5_poc0_64x32.h264",
        Golden {
            hash: 0xd4ec3538e2b7125d,
            mbs: (240, 213, 12, 84),
            provenance: (30, 0, 0),
            mb_errors: 0,
        },
    ),
    (
        "avc_x264_mmco5_poc2_64x32.h264",
        Golden {
            hash: 0x32ad5e45b03d0404,
            mbs: (120, 107, 5, 112),
            provenance: (15, 0, 0),
            mb_errors: 0,
        },
    ),
    (
        "avc_x264_slices4_mbaff_64x128.h264",
        Golden {
            hash: 0x09b601c7b3b218f3,
            mbs: (0, 0, 0, 0),
            provenance: (0, 0, 12),
            mb_errors: 48,
        },
    ),
    (
        "sample_h264.264",
        Golden {
            hash: 0xaba49e83a2e03bad,
            mbs: (23760, 16353, 4341, 8501),
            provenance: (60, 0, 0),
            mb_errors: 0,
        },
    ),
    (
        "avc_x264_cavlc_400_48x32.h264",
        Golden {
            hash: 0xf16edc0240bb87e5,
            mbs: (36, 13, 13, 16),
            provenance: (6, 0, 0),
            mb_errors: 0,
        },
    ),
    (
        "avc_x264_cavlc_422_48x32.h264",
        Golden {
            hash: 0x9fac39cba65b1085,
            mbs: (36, 10, 17, 17),
            provenance: (6, 0, 0),
            mb_errors: 0,
        },
    ),
    (
        "avc_x264_cavlc_444_48x32.h264",
        Golden {
            hash: 0x9d1f0812d5cb3e5d,
            mbs: (36, 10, 17, 17),
            provenance: (6, 0, 0),
            mb_errors: 0,
        },
    ),
    (
        "avc_x264_cavlc_8x8dct_96x64.h264",
        Golden {
            hash: 0xbf17c7445986eaa0,
            mbs: (288, 5, 188, 189),
            provenance: (12, 0, 0),
            mb_errors: 0,
        },
    ),
    (
        "avc_x264_cavlc_intra_64x48.h264",
        Golden {
            hash: 0x44674fff56c92c38,
            mbs: (36, 0, 0, 0),
            provenance: (3, 0, 0),
            mb_errors: 0,
        },
    ),
    (
        "avc_x264_cavlc_lossless_10bit_48x32.h264",
        Golden {
            hash: 0xd78df9631bb70adb,
            mbs: (18, 6, 0, 6),
            provenance: (3, 0, 0),
            mb_errors: 0,
        },
    ),
    (
        "avc_x264_cavlc_pb_refs3_96x64.h264",
        Golden {
            hash: 0xe5307d56a892e56d,
            mbs: (288, 16, 168, 169),
            provenance: (12, 0, 0),
            mb_errors: 0,
        },
    ),
    (
        "avc_x264_cavlc_qp1_10bit_48x32.h264",
        Golden {
            hash: 0xfaa0fbd7c8fea8c9,
            mbs: (18, 6, 0, 6),
            provenance: (3, 0, 0),
            mb_errors: 0,
        },
    ),
    (
        "avc_x264_cavlc_qp1_48x32.h264",
        Golden {
            hash: 0x306e818b3ace6f31,
            mbs: (24, 11, 6, 12),
            provenance: (4, 0, 0),
            mb_errors: 0,
        },
    ),
    (
        "avc_x264_cavlc_slices3_cip_qp44_96x64.h264",
        Golden {
            hash: 0x495737bf613822fc,
            mbs: (288, 45, 156, 162),
            provenance: (12, 0, 0),
            mb_errors: 0,
        },
    ),
    (
        "avc_x264_cavlc_400_noise_intra_qp32_96x64.h264",
        Golden {
            hash: 0x7c0dc499cfd9fdb8,
            mbs: (96, 0, 0, 0),
            provenance: (4, 0, 0),
            mb_errors: 0,
        },
    ),
    (
        "avc_x264_cavlc_400_noise_p_qp24_96x64.h264",
        Golden {
            hash: 0x46323ca2a7f16ff2,
            mbs: (96, 13, 53, 66),
            provenance: (4, 0, 0),
            mb_errors: 0,
        },
    ),
    (
        "avc_x264_cavlc_422_noise_qp26_64x48.h264",
        Golden {
            hash: 0x0a276a2eb8fbf953,
            mbs: (48, 0, 20, 20),
            provenance: (4, 0, 0),
            mb_errors: 0,
        },
    ),
    (
        "avc_x264_cavlc_422_noise_qp36_64x48.h264",
        Golden {
            hash: 0x195bfa9ab1be0676,
            mbs: (48, 9, 15, 24),
            provenance: (4, 0, 0),
            mb_errors: 0,
        },
    ),
    (
        "avc_x264_cavlc_desat_intra_qp44_96x64.h264",
        Golden {
            hash: 0x20c72d5454b25bf3,
            mbs: (96, 0, 0, 0),
            provenance: (4, 0, 0),
            mb_errors: 0,
        },
    ),
    (
        "avc_x264_cavlc_gray_intra_qp36_96x64.h264",
        Golden {
            hash: 0xc6681334344cbce7,
            mbs: (96, 0, 0, 0),
            provenance: (4, 0, 0),
            mb_errors: 0,
        },
    ),
    (
        "avc_x264_cavlc_gray_pb_qp44_96x64.h264",
        Golden {
            hash: 0x5bfa43f6ca26fa9e,
            mbs: (96, 42, 26, 48),
            provenance: (4, 0, 0),
            mb_errors: 0,
        },
    ),
    (
        "avc_jm_cabac_444_8x8_qp6_48x32.h264",
        Golden {
            hash: 0xe219bedf55b642ac,
            mbs: (12, 0, 3, 3),
            provenance: (2, 0, 0),
            mb_errors: 0,
        },
    ),
    (
        "avc_jm_cabac_444_field_qp10_48x32.h264",
        Golden {
            hash: 0x29ba4675126496c5,
            mbs: (18, 0, 14, 14),
            provenance: (6, 0, 0),
            mb_errors: 0,
        },
    ),
    (
        "avc_jm_cabac_i16_444_field_qp18_48x32.h264",
        Golden {
            hash: 0xfc42c1d8b72872ef,
            mbs: (18, 0, 2, 2),
            provenance: (6, 0, 0),
            mb_errors: 0,
        },
    ),
    (
        "avc_jm_cabac_i16_444_qp18_48x32.h264",
        Golden {
            hash: 0x67c7b5d3d6b5e0ef,
            mbs: (18, 0, 5, 5),
            provenance: (3, 0, 0),
            mb_errors: 0,
        },
    ),
    (
        "avc_jm_cabac_idc1_field_48x32.h264",
        Golden {
            hash: 0x5b348f75627aab38,
            mbs: (36, 8, 24, 24),
            provenance: (12, 0, 0),
            mb_errors: 0,
        },
    ),
    (
        "avc_jm_cabac_idc2_ipcm_48x32.h264",
        Golden {
            hash: 0x532d4c0c8e6d1609,
            mbs: (18, 0, 0, 0),
            provenance: (3, 0, 0),
            mb_errors: 0,
        },
    ),
    (
        "avc_x264_cabac_400_48x32.h264",
        Golden {
            hash: 0x7e931836298259c2,
            mbs: (36, 13, 13, 16),
            provenance: (6, 0, 0),
            mb_errors: 0,
        },
    ),
    (
        "avc_x264_cabac_422_48x32.h264",
        Golden {
            hash: 0xbdecd91dcba0d697,
            mbs: (36, 10, 18, 18),
            provenance: (6, 0, 0),
            mb_errors: 0,
        },
    ),
    (
        "avc_x264_cabac_444_48x32.h264",
        Golden {
            hash: 0x7e89d27d89a60bbf,
            mbs: (36, 10, 17, 17),
            provenance: (6, 0, 0),
            mb_errors: 0,
        },
    ),
    (
        "avc_x264_cabac_8x8dct_96x64.h264",
        Golden {
            hash: 0x378b9594b1201c57,
            mbs: (288, 9, 199, 199),
            provenance: (12, 0, 0),
            mb_errors: 0,
        },
    ),
    (
        "avc_x264_cabac_intra_64x48.h264",
        Golden {
            hash: 0x28bb36e8d4b0a8f5,
            mbs: (36, 0, 0, 0),
            provenance: (3, 0, 0),
            mb_errors: 0,
        },
    ),
    (
        "avc_x264_cabac_lossless_10bit_48x32.h264",
        Golden {
            hash: 0x99cc4018056cc160,
            mbs: (18, 6, 0, 6),
            provenance: (3, 0, 0),
            mb_errors: 0,
        },
    ),
    (
        "avc_x264_cabac_mvjump_48x32.h264",
        Golden {
            hash: 0x8dd4841ccbad9759,
            mbs: (24, 0, 13, 13),
            provenance: (4, 0, 0),
            mb_errors: 0,
        },
    ),
    (
        "avc_x264_cabac_pb_refs3_96x64.h264",
        Golden {
            hash: 0x22733c946ec8f809,
            mbs: (288, 12, 200, 200),
            provenance: (12, 0, 0),
            mb_errors: 0,
        },
    ),
    (
        "avc_x264_cabac_qp1_10bit_48x32.h264",
        Golden {
            hash: 0xcc85c1e49443190f,
            mbs: (18, 6, 0, 6),
            provenance: (3, 0, 0),
            mb_errors: 0,
        },
    ),
    (
        "avc_x264_cabac_qp1_48x32.h264",
        Golden {
            hash: 0x6c65a03be79feafc,
            mbs: (24, 11, 6, 12),
            provenance: (4, 0, 0),
            mb_errors: 0,
        },
    ),
    (
        "avc_x264_cabac_slices3_cip_qp44_96x64.h264",
        Golden {
            hash: 0xe2288a5913fe343d,
            mbs: (288, 45, 165, 170),
            provenance: (12, 0, 0),
            mb_errors: 0,
        },
    ),
];

#[test]
fn golden_parse_output_of_every_h264_clip() {
    let print = std::env::var_os("GOLDEN_PRINT").is_some();
    let mut failures = Vec::new();
    for (name, want) in &GOLDENS {
        let dump = std::env::var_os("GOLDEN_DUMP")
            .map(|d| std::path::Path::new(&d).join(format!("{name}.txt")));
        let got = golden(&clip(name), dump);
        if print {
            println!("    (\n        {name:?},\n        Golden {{\n            hash: {:#018x},\n            mbs: {:?},\n            provenance: {:?},\n            mb_errors: {},\n        }},\n    ),", got.hash, got.mbs, got.provenance, got.mb_errors);
        }
        if &got != want {
            failures.push(format!("{name}: got {got:?}, want {want:?}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
