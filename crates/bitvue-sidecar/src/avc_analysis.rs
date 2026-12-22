//! `get_frame_analysis` for an H.264 stream: the macroblock grids of one frame from
//! `bitvue_avc`'s slice-data walk, with the walk's provenance.
//!
//! | key | what | missing cells |
//! |---|---|---|
//! | `qp_grid` | QP_Y per macroblock; `missing` is the marker (`QP_MISSING`, i16::MIN: H.264 QP_Y can be negative, so -1 cannot mark a gap) | `missing` |
//! | `mv_grid` | the block mode per macroblock (intra / inter / skip); every vector is the missing sentinel (the walk reads mvd, not the predicted motion vector) | mode `None` (0) |
//! | `partition_grid` | one 16x16 block per macroblock read | no block |
//! | `mb_type_grid` | mb_type index per macroblock (`bitvue_avc::extract_mb_type_grid`) | `null` |
//! | `ref_idx_grid` | ref_idx_l0 / l1 of the first partition | `null` (also intra, direct, list unused: the MB type grid tells them apart) |
//! | `provenance` | of the picture shown: verified / unverified / scaffold (`bitvue_avc::frame_provenance`) | -- |
//! | `decode_outcome` | macroblocks in the picture, macroblocks read, every slice ended where 7.3.4 says | -- |
//! | `fields` | a frame of field pictures: each field's parity, provenance and outcome | -- |
//! | `field` | which field the grids are of (request param `field`, default 0, the first in decoding order) | -- |
//!
//! A scaffold picture (nothing read: MBAFF, slice groups, SI, no SPS / PPS) sends no grid at all,
//! as for AV1. The prediction-mode grid is not sent: its AV1 numbering (intra modes 0-12, inter
//! 64+) is not what the H.264 walk reports. A field's grids are put in frame coordinates: a field
//! macroblock covers 16 columns and 32 frame rows (every other row), so `block_h` (and the
//! partition blocks' `y` / `height`) are doubled; the other field's rows are interleaved with it.

use bitvue_avc::{DecodeOutcome, Provenance};
use bitvue_engine::partition_grid::PartitionGrid;
use serde_json::{json, Value};

/// The analysis of frame `frame_index` of stream A, an indexed H.264 stream.
pub fn get_avc_frame_analysis(
    core: &bitvue_engine::Core,
    frame_index: usize,
    field: Option<usize>,
) -> Result<Value, String> {
    let input = bitvue_indexer::avc_frame_pictures(core, bitvue_engine::StreamId::A, frame_index)?;
    let shown = field.unwrap_or(0);
    let picture = input.pictures.get(shown).ok_or_else(|| {
        format!(
            "field {shown} out of range (frame {frame_index} has {} picture(s))",
            input.pictures.len()
        )
    })?;

    let analyses: Vec<PictureAnalysis> = input.pictures.iter().map(analyse).collect();
    let current = &analyses[shown];
    let field_scale = if picture.field.is_some() { 2 } else { 1 };

    let mut value = json!({
        "frame_index": frame_index,
        "width": current.width_mbs * 16,
        "height": current.height_mbs * 16 * field_scale,
        "provenance": current.provenance.as_str(),
        "decode_outcome": outcome_json(&current.outcome),
    });
    if picture.field.is_some() {
        value["field"] = shown.into();
        value["fields"] = input
            .pictures
            .iter()
            .zip(&analyses)
            .map(|(p, a)| {
                json!({
                    "parity": if p.field == Some(true) { "bottom" } else { "top" },
                    "provenance": a.provenance.as_str(),
                    "decode_outcome": outcome_json(&a.outcome),
                })
            })
            .collect::<Vec<_>>()
            .into();
    }
    if current.provenance == Provenance::Scaffold {
        return Ok(value);
    }

    let (units, sps) = (
        picture.walk_units(),
        current.sps.as_ref().expect("not scaffold"),
    );
    let err = |e: bitvue_engine::BitvueError| e.to_string();
    let mut qp = bitvue_avc::extract_qp_grid(&units, sps).map_err(err)?;
    let mut mv = bitvue_avc::extract_mv_grid(&units, sps).map_err(err)?;
    let partition = bitvue_avc::extract_partition_grid(&units, sps).map_err(err)?;
    let (gw, gh, bw, bh, mb_types) = bitvue_avc::extract_mb_type_grid(&units, sps).map_err(err)?;
    let (_, _, _, _, l0, l1) = bitvue_avc::extract_ref_idx_grid(&units, sps).map_err(err)?;

    qp.block_h *= field_scale;
    mv.block_h *= field_scale;
    mv.coded_height *= field_scale;
    let partition = to_frame_rows(partition, field_scale);
    let coded = json!({
        "coded_width": gw,
        "coded_height": gh * field_scale,
        "block_w": bw,
        "block_h": bh * field_scale,
        "grid_w": gw / bw,
        "grid_h": gh / bh,
    });
    let with = |extra: Value| {
        let mut grid = coded.clone();
        if let (Value::Object(g), Value::Object(e)) = (&mut grid, extra) {
            g.extend(e);
        }
        grid
    };

    let mut qp_json = crate::frame_analysis::qp_grid_to_json(&qp);
    qp_json["missing"] = qp.missing.into();
    value["qp_grid"] = qp_json;
    value["mv_grid"] = crate::frame_analysis::mv_grid_to_json(&mv);
    value["partition_grid"] = crate::frame_analysis::partition_grid_to_json(&partition);
    value["mb_type_grid"] = with(json!({ "mb_types": mb_types }));
    value["ref_idx_grid"] = with(json!({ "ref_idx_l0": l0, "ref_idx_l1": l1 }));
    Ok(value)
}

/// What the walk got through for one picture.
struct PictureAnalysis {
    sps: Option<bitvue_avc::Sps>,
    provenance: Provenance,
    outcome: DecodeOutcome,
    width_mbs: u32,
    height_mbs: u32,
}

fn analyse(picture: &bitvue_indexer::AvcCodedPicture) -> PictureAnalysis {
    let sps = picture.sps();
    let units = picture.walk_units();
    let outcome = sps
        .as_ref()
        .and_then(|sps| bitvue_avc::decode_outcome(&units, sps).ok())
        .unwrap_or(DecodeOutcome {
            units_total: 0,
            units_decoded: 0,
            end_conformant: false,
        });
    // The picture's size in macroblocks: from the SPS (7-13, 7-17/7-18 for a field), whatever
    // the walk read.
    let (width_mbs, height_mbs) = sps.as_ref().map_or((0, 0), |sps| {
        let width = sps.pic_width_in_mbs_minus1 + 1;
        let map_units = sps.pic_height_in_map_units_minus1 + 1;
        let frame_height = if sps.frame_mbs_only_flag {
            map_units
        } else {
            map_units * 2
        };
        let height = if picture.field.is_some() {
            frame_height / 2
        } else {
            frame_height
        };
        (width, height)
    });
    PictureAnalysis {
        provenance: if sps.is_some() {
            outcome.provenance()
        } else {
            Provenance::Scaffold
        },
        sps,
        outcome,
        width_mbs,
        height_mbs,
    }
}

fn outcome_json(outcome: &DecodeOutcome) -> Value {
    json!({
        "units_total": outcome.units_total,
        "units_decoded": outcome.units_decoded,
        "end_conformant": outcome.end_conformant,
    })
}

/// A field's partition grid in frame rows (`scale` 2), or the grid itself (`scale` 1).
fn to_frame_rows(mut grid: PartitionGrid, scale: u32) -> PartitionGrid {
    if scale != 1 {
        grid.coded_height *= scale;
        for block in &mut grid.blocks {
            block.y *= scale;
            block.height *= scale;
        }
    }
    grid
}

#[cfg(test)]
mod tests {
    use crate::test_support::open_fixture_bytes;
    use bitvue_engine::qp_heatmap::QP_MISSING;
    use bitvue_engine::Core;
    use bitvue_protocol::{FrameKind, Request, Response, WireErrorCode};
    use serde_json::Value;

    fn clip(name: &str) -> Vec<u8> {
        std::fs::read(format!(
            "{}/../../test_data/{name}",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap()
    }

    /// Opens and indexes `bytes` as stream A.
    fn open(bytes: &[u8]) -> (Core, tempfile::TempPath) {
        let core = Core::new();
        let guard = open_fixture_bytes(&core, "A", bytes);
        let response = crate::dispatch(
            &core,
            &Request {
                id: 1,
                method: "index_stream".to_string(),
                params: serde_json::json!({"stream": "A"}),
            },
        );
        assert!(response.ok, "{response:?}");
        (core, guard)
    }

    /// The control JSON and the QP values of `get_frame_analysis`.
    fn analysis(core: &Core, params: Value) -> (Value, Vec<i16>) {
        let frames = crate::frame_analysis::get_frame_analysis_command(
            core,
            &Request {
                id: 2,
                method: "get_frame_analysis".to_string(),
                params,
            },
        );
        let response: Response = serde_json::from_slice(&frames[0].1).unwrap();
        assert!(response.ok, "{response:?}");
        let qp = frames
            .get(1)
            .map(|(kind, bytes)| {
                assert_eq!(*kind, FrameKind::Data);
                let (pairs, rest) = bytes.as_chunks::<2>();
                assert!(rest.is_empty());
                pairs.iter().map(|&c| i16::from_le_bytes(c)).collect()
            })
            .unwrap_or_default();
        (response.result.unwrap(), qp)
    }

    fn frame(core: &Core, frame_index: usize) -> (Value, Vec<i16>) {
        analysis(core, serde_json::json!({ "frame_index": frame_index }))
    }

    /// Every frame of the CABAC clip (320x240: 20x15 macroblocks) is verified with every cell
    /// filled; the grids line up with the picture.
    #[test]
    fn a_verified_cabac_frame_has_every_macroblock() {
        let (core, _guard) = open(&clip("avc_test.h264"));
        for frame_index in [0, 1, 29] {
            let (result, qp) = frame(&core, frame_index);
            assert_eq!(result["provenance"], "verified", "frame {frame_index}");
            assert_eq!(
                (result["width"].as_u64(), result["height"].as_u64()),
                (Some(320), Some(240))
            );
            let grid = &result["qp_grid"];
            assert_eq!(
                (grid["grid_w"].as_u64(), grid["grid_h"].as_u64()),
                (Some(20), Some(15))
            );
            assert_eq!(grid["missing"], i64::from(QP_MISSING));
            assert_eq!(qp.len(), 300);
            assert!(qp.iter().all(|&v| v != QP_MISSING && (0..=51).contains(&v)));
            let mb_types = result["mb_type_grid"]["mb_types"].as_array().unwrap();
            assert_eq!(mb_types.len(), 300);
            assert!(mb_types.iter().all(|t| t.is_u64()));
            assert_eq!(
                result["partition_grid"]["blocks"].as_array().unwrap().len(),
                300
            );
            assert_eq!(result["decode_outcome"]["units_decoded"], 300);
            assert!(result.get("fields").is_none());
            assert!(result.get("prediction_mode_grid").is_none());
        }
    }

    /// A CAVLC P/B clip: verified, and the MV grid says intra / inter / skip per macroblock but
    /// carries no vector (the walk reads mvd, not the motion vector).
    #[test]
    fn a_verified_cavlc_frame_has_modes_but_no_motion_vectors() {
        let (core, _guard) = open(&clip("avc_x264_cavlc_pb_refs3_96x64.h264"));
        let (result, qp) = frame(&core, 1);
        assert_eq!(result["provenance"], "verified");
        assert_eq!(qp.len(), 24);
        let mv = &result["mv_grid"];
        let modes = mv["mode"].as_array().unwrap();
        assert!(
            modes.iter().all(|m| m.as_u64() != Some(0)),
            "every MB has a mode"
        );
        for vectors in [&mv["mv_l0"], &mv["mv_l1"]] {
            assert!(vectors
                .as_array()
                .unwrap()
                .iter()
                .all(|v| v["dx_qpel"] == i64::from(i32::MAX)));
        }
    }

    /// A picture whose slice is cut short: unverified, the macroblocks before the cut have their
    /// values, every one after it is missing in every grid (never a default value).
    #[test]
    fn an_unverified_frame_marks_unread_macroblocks_missing() {
        let mut data = clip("avc_x264_cavlc_pb_refs3_96x64.h264");
        let nals = bitvue_avc::parse_nal_units(&data).unwrap();
        let last = nals.last().unwrap();
        data.truncate(last.offset + last.size / 2);
        let (core, _guard) = open(&data);
        let last_frame = 11;
        let (result, qp) = frame(&core, last_frame);
        assert_eq!(result["provenance"], "unverified");
        let decoded = result["decode_outcome"]["units_decoded"].as_u64().unwrap() as usize;
        assert!(decoded > 0 && decoded < 24, "{decoded}");
        let missing = qp.iter().filter(|&&v| v == QP_MISSING).count();
        assert_eq!(missing, 24 - decoded);
        let mb_types = result["mb_type_grid"]["mb_types"].as_array().unwrap();
        assert_eq!(
            mb_types.iter().filter(|t| t.is_null()).count(),
            24 - decoded
        );
        let modes = result["mv_grid"]["mode"].as_array().unwrap();
        assert_eq!(
            modes.iter().filter(|m| m.as_u64() == Some(0)).count(),
            24 - decoded
        );
        assert_eq!(
            result["partition_grid"]["blocks"].as_array().unwrap().len(),
            decoded
        );
        // a cell is missing in the QP grid exactly where the MB type grid has none
        for (v, t) in qp.iter().zip(mb_types) {
            assert_eq!(*v == QP_MISSING, t.is_null());
        }
    }

    /// A picture with no SPS in effect (every SPS NAL unit removed): scaffold, nothing decoded,
    /// no size and no grid -- never `verified` or a grid of defaults.
    #[test]
    fn a_picture_without_an_sps_is_scaffold_with_no_grids() {
        let data = clip("avc_test.h264");
        let mut no_sps = Vec::new();
        for nal in bitvue_avc::parse_nal_units(&data).unwrap() {
            if nal.nal_type() != bitvue_avc::NalUnitType::Sps {
                no_sps.extend_from_slice(&data[nal.offset..nal.offset + nal.size]);
            }
        }
        let (core, _guard) = open(&no_sps);
        for frame_index in [0, 1] {
            let (result, qp) = frame(&core, frame_index);
            assert_eq!(result["provenance"], "scaffold", "frame {frame_index}");
            assert_eq!(result["decode_outcome"]["units_decoded"], 0);
            assert_eq!(
                (result["width"].as_u64(), result["height"].as_u64()),
                (Some(0), Some(0))
            );
            for grid in [
                "qp_grid",
                "mv_grid",
                "partition_grid",
                "mb_type_grid",
                "ref_idx_grid",
            ] {
                assert!(result.get(grid).is_none(), "{grid}");
            }
            assert!(qp.is_empty());
        }
    }

    /// MBAFF frames are not walked: scaffold, the frame size, and no grid at all.
    #[test]
    fn an_mbaff_frame_is_scaffold_with_no_grids() {
        let (core, _guard) = open(&clip("avc_x264_slices4_mbaff_64x128.h264"));
        let (result, qp) = frame(&core, 0);
        assert_eq!(result["provenance"], "scaffold");
        assert_eq!(
            (result["width"].as_u64(), result["height"].as_u64()),
            (Some(64), Some(128))
        );
        for grid in [
            "qp_grid",
            "mv_grid",
            "partition_grid",
            "mb_type_grid",
            "ref_idx_grid",
        ] {
            assert!(result.get(grid).is_none(), "{grid}");
        }
        assert!(qp.is_empty());
    }

    /// A field pair: both fields are reported; the grids are of the requested field, in frame
    /// rows (a field macroblock covers 32 frame rows).
    #[test]
    fn a_field_pair_reports_both_fields_and_draws_one_in_frame_rows() {
        let (core, _guard) = open(&clip("avc_jm_cabac_idc1_field_48x32.h264"));
        let (result, qp) = frame(&core, 0);
        let fields = result["fields"].as_array().unwrap();
        assert_eq!(fields.len(), 2);
        assert_eq!(fields[0]["parity"], "top");
        assert_eq!(fields[1]["parity"], "bottom");
        assert_eq!(result["field"], 0);
        assert_eq!(
            (result["width"].as_u64(), result["height"].as_u64()),
            (Some(48), Some(32))
        );
        let grid = &result["qp_grid"];
        assert_eq!(grid["block_h"], 32);
        assert_eq!(
            (grid["grid_w"].as_u64(), grid["grid_h"].as_u64()),
            (Some(3), Some(1))
        );
        assert_eq!(qp.len(), 3);
        assert_eq!(result["mb_type_grid"]["block_h"], 32);
        assert_eq!(result["mv_grid"]["coded_height"], 32);
        for block in result["partition_grid"]["blocks"].as_array().unwrap() {
            assert_eq!(block["height"], 32);
        }

        let (second, _) = analysis(&core, serde_json::json!({ "frame_index": 0, "field": 1 }));
        assert_eq!(second["field"], 1);
        assert_eq!(second["provenance"], fields[1]["provenance"]);
        let frames = crate::frame_analysis::get_frame_analysis_command(
            &core,
            &Request {
                id: 3,
                method: "get_frame_analysis".to_string(),
                params: serde_json::json!({ "frame_index": 0, "field": 2 }),
            },
        );
        let response: Response = serde_json::from_slice(&frames[0].1).unwrap();
        assert_eq!(response.error.unwrap().code, WireErrorCode::FrameNotFound);
    }

    /// No decoder for H.264: the decoded-picture and thumbnail commands say so with
    /// `UnsupportedCodec`, and the stream info says decoding is not available.
    #[test]
    fn decoding_an_avc_stream_reports_no_decoder() {
        let (core, _guard) = open(&clip("avc_test.h264"));
        let request = |method: &str, params: Value| Request {
            id: 4,
            method: method.to_string(),
            params,
        };
        let frames = crate::commands::data_plane::get_decoded_frame_yuv(
            &core,
            &crate::decode_session::DecodeSessions::new(),
            &request(
                "get_decoded_frame_yuv",
                serde_json::json!({"stream": "A", "frame_index": 0}),
            ),
            &std::sync::atomic::AtomicBool::new(false),
        );
        assert_eq!(frames.len(), 1);
        let response: Response = serde_json::from_slice(&frames[0].1).unwrap();
        let error = response.error.unwrap();
        assert_eq!(error.code, WireErrorCode::UnsupportedCodec);
        assert_eq!(error.message, "No decoder for avc in this build");

        let response = crate::decode_bridge::get_thumbnails_command(
            &core,
            &request(
                "get_thumbnails",
                serde_json::json!({"stream": "A", "frame_indices": [0]}),
            ),
            &std::sync::atomic::AtomicBool::new(false),
        );
        assert_eq!(
            response.error.unwrap().code,
            WireErrorCode::UnsupportedCodec
        );

        let info = crate::dispatch(
            &core,
            &request("get_stream_info", serde_json::json!({"stream": "A"})),
        );
        let info = info.result.unwrap();
        assert_eq!(info["decode_available"], false);
        assert_eq!(info["container"]["codec"], "avc");
        assert_eq!(info["container"]["format"], "Raw");
    }
}
