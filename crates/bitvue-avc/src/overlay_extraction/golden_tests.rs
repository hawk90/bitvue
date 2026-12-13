//! Golden hashes of the whole parse output of every H.264 clip in test_data (#648): the
//! refactor of the long parser functions must leave every byte of it unchanged.
//!
//! Per clip, the Debug text of: `parse_avc` (SPS/PPS maps sorted by id, slice headers, SEI,
//! partitions), `parse_slice_macroblocks` of every slice NAL unit (mb_type, skip, QP, MVs,
//! ref_idx of every macroblock, or the error), the six `extract_*_grid` overlays, and the
//! error paths: every SPS/PPS/slice NAL unit cut to 1/8..7/8 of its payload, every slice
//! with one byte of its data flipped, and every slice without parameter sets. The hash is
//! FNV-1a 64 over that text; the counts beside it say what changed when a hash does.
//! To re-pin after an intended change: `GOLDEN_PRINT=1 cargo test -p bitvue-avc --lib golden -- --nocapture`.

use super::grids::*;
use super::slice_mbs::parse_slice_macroblocks;
use crate::nal::{NalUnit, NalUnitType};
use crate::{parse_avc, parse_pps, parse_slice_header, parse_sps};
use std::collections::{BTreeMap, HashMap};
use std::fmt::Write;

/// FNV-1a 64 as a `fmt::Write` sink, so the Debug text is hashed without being kept.
struct Fnv(u64);

impl Write for Fnv {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        for b in s.bytes() {
            self.0 = (self.0 ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3);
        }
        Ok(())
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Golden {
    hash: u64,
    /// Macroblocks of the unmodified slices: total, skipped, with an L0 MV, with an L0 ref_idx.
    mbs: (usize, usize, usize, usize),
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

fn golden(data: &[u8]) -> Golden {
    let mut h = Fnv(0xcbf2_9ce4_8422_2325);
    let stream = parse_avc(data).unwrap();
    let sps_sorted: BTreeMap<_, _> = stream.sps_map.iter().collect();
    let pps_sorted: BTreeMap<_, _> = stream.pps_map.iter().collect();
    write!(
        h,
        "{sps_sorted:?}{pps_sorted:?}{:?}{:?}{:?}",
        stream.slices, stream.sei_messages, stream.partitions
    )
    .unwrap();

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
                    let mbs = parse_slice_macroblocks(&cut, sps_map, pps_map, sps, 26);
                    write!(h, "{header:?}{mbs:?}").unwrap();
                }
                _ => {}
            }
        }
        if !t.has_slice_header() {
            continue;
        }
        match parse_slice_macroblocks(nal, sps_map, pps_map, sps, 26) {
            Ok(mbs) => {
                mbs_count.0 += mbs.len();
                mbs_count.1 += mbs.iter().filter(|m| m.skip).count();
                mbs_count.2 += mbs.iter().filter(|m| m.mv_l0.is_some()).count();
                mbs_count.3 += mbs.iter().filter(|m| m.ref_idx_l0.is_some()).count();
                write!(h, "{mbs:?}").unwrap();
            }
            Err(e) => {
                mb_errors += 1;
                write!(h, "{e:?}").unwrap();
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
            "{:?}",
            parse_slice_macroblocks(&flipped, sps_map, pps_map, sps, 26)
        )
        .unwrap();
        // Without parameter sets: the header does not parse.
        let empty = (HashMap::new(), HashMap::new());
        write!(
            h,
            "{:?}",
            parse_slice_macroblocks(nal, &empty.0, &empty.1, sps, 26)
        )
        .unwrap();
    }

    write!(
        h,
        "{:?}{:?}{:?}{:?}{:?}{:?}",
        extract_qp_grid(nals, sps, 26),
        extract_mv_grid(nals, sps),
        extract_prediction_mode_grid(nals, sps),
        extract_partition_grid(nals, sps),
        extract_mb_type_grid(nals, sps),
        extract_ref_idx_grid(nals, sps),
    )
    .unwrap();

    Golden {
        hash: h.0,
        mbs: mbs_count,
        mb_errors,
    }
}

/// (clip, golden): measured on main a7a9d279, before the #648 refactor.
const GOLDENS: [(&str, Golden); 10] = [
    (
        "avc_test.h264",
        Golden {
            hash: 0x52a836b26b874dd0,
            mbs: (9000, 15, 0, 0),
            mb_errors: 0,
        },
    ),
    (
        "avc_x264_33x17_444.h264",
        Golden {
            hash: 0x9338d342591c256d,
            mbs: (18, 1, 0, 0),
            mb_errors: 0,
        },
    ),
    (
        "avc_x264_34x18_420_10bit.h264",
        Golden {
            hash: 0x30b3f8cb726ef640,
            mbs: (18, 1, 2, 0),
            mb_errors: 0,
        },
    ),
    (
        "avc_x264_34x18_422.h264",
        Golden {
            hash: 0x3d266c430997a101,
            mbs: (18, 1, 0, 0),
            mb_errors: 0,
        },
    ),
    (
        "avc_x264_baseline_aso_64x64.h264",
        Golden {
            hash: 0x7d7d1f073287cfb8,
            mbs: (320, 31, 28, 28),
            mb_errors: 0,
        },
    ),
    (
        "avc_x264_baseline_slices4_64x64.h264",
        Golden {
            hash: 0x250c2f75035dcbdc,
            mbs: (320, 31, 28, 28),
            mb_errors: 0,
        },
    ),
    (
        "avc_x264_mmco5_poc0_64x32.h264",
        Golden {
            hash: 0x4ead8258ec01603c,
            mbs: (360, 161, 11, 11),
            mb_errors: 0,
        },
    ),
    (
        "avc_x264_mmco5_poc2_64x32.h264",
        Golden {
            hash: 0xde713cbff562eb57,
            mbs: (180, 98, 8, 8),
            mb_errors: 0,
        },
    ),
    (
        "avc_x264_slices4_mbaff_64x128.h264",
        Golden {
            hash: 0x4f353fad9361a82b,
            mbs: (480, 64, 72, 0),
            mb_errors: 0,
        },
    ),
    (
        "sample_h264.264",
        Golden {
            hash: 0xce763db289b27f0e,
            mbs: (23760, 191, 94, 0),
            mb_errors: 0,
        },
    ),
];

#[test]
fn golden_parse_output_of_every_h264_clip() {
    let print = std::env::var_os("GOLDEN_PRINT").is_some();
    let mut failures = Vec::new();
    for (name, want) in &GOLDENS {
        let got = golden(&clip(name));
        if print {
            println!("    (\n        {name:?},\n        Golden {{\n            hash: {:#018x},\n            mbs: {:?},\n            mb_errors: {},\n        }},\n    ),", got.hash, got.mbs, got.mb_errors);
        }
        if &got != want {
            failures.push(format!("{name}: got {got:?}, want {want:?}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
