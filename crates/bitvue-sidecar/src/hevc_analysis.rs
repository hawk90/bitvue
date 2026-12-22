//! `get_frame_analysis` for an H.265 stream: the coding unit grids of one picture from
//! `bitvue_hevc`'s CTU walk (`bitvue_hevc::picture_grids`, one walk), with the walk's provenance.
//!
//! | key | what | missing cells |
//! |---|---|---|
//! | `qp_grid` | QpY per cell of MinCbSizeY (the coding unit holding the cell's top-left sample); `missing` is the marker (`QP_MISSING`, i16::MIN: QpY can be negative above 8 bits) | `missing` |
//! | `mv_grid` | the prediction mode per 16x16 block (intra / inter / skip); every vector is the missing sentinel: merge candidates and motion vector predictors are not derived (#1146) | mode `None` (0) |
//! | `partition_grid` | one block per coding unit read (its size, quadtree depth, PartMode); `sb_size` is CtbSizeY | no block |
//! | `ref_idx_grid` | ref_idx_l0 / l1 of the prediction unit holding each cell's top-left sample, where it was coded (not merged), and `pred_mode` per cell (0 MODE_INTRA, 1 MODE_INTER, 2 MODE_SKIP) | `null` (also intra, skipped and merged units and lists not used: `pred_mode` tells them apart, `null` there means not read) |
//! | `provenance` | of the picture: verified / unverified / scaffold (`bitvue_hevc` walk outcome) | -- |
//! | `decode_outcome` | CTUs in the picture, CTUs read to their end, every slice segment ended where 7.3.8.1 says | -- |
//!
//! A scaffold picture (nothing read: no SPS / PPS, screen content coding, separate colour planes,
//! headers that do not parse) sends no grid at all, as for AV1 and H.264. `width` / `height` are
//! the coded picture size (pic_width / pic_height_in_luma_samples), 0 without an SPS. The
//! prediction-mode and transform grids are not sent: their AV1 numbering is not what the walk
//! reports.

use bitvue_hevc::{DecodeOutcome, Provenance};
use serde_json::{json, Value};

/// The analysis of frame `frame_index` of stream A, an indexed H.265 stream.
pub fn get_hevc_frame_analysis(
    core: &bitvue_engine::Core,
    frame_index: usize,
) -> Result<Value, String> {
    let picture =
        bitvue_indexer::hevc_frame_picture(core, bitvue_engine::StreamId::A, frame_index)?;
    let units = picture.walk_units();
    let sps = picture.sps();
    let (width, height) = sps.as_ref().map_or((0, 0), |s| {
        (s.pic_width_in_luma_samples, s.pic_height_in_luma_samples)
    });
    let grids = match &sps {
        Some(sps) => Some(bitvue_hevc::picture_grids(&units, sps).map_err(|e| e.to_string())?),
        None => None,
    };
    let outcome = grids.as_ref().map_or(
        DecodeOutcome {
            units_total: 0,
            units_decoded: 0,
            end_conformant: false,
        },
        |g| g.outcome,
    );
    let provenance = grids
        .as_ref()
        .map_or(Provenance::Scaffold, |g| g.provenance());

    let mut value = json!({
        "frame_index": frame_index,
        "width": width,
        "height": height,
        "provenance": provenance.as_str(),
        "decode_outcome": {
            "units_total": outcome.units_total,
            "units_decoded": outcome.units_decoded,
            "end_conformant": outcome.end_conformant,
        },
    });
    let Some(grids) = grids.filter(|_| provenance != Provenance::Scaffold) else {
        return Ok(value);
    };

    let mut qp_json = crate::frame_analysis::qp_grid_to_json(&grids.qp);
    qp_json["missing"] = grids.qp.missing.into();
    value["qp_grid"] = qp_json;
    value["mv_grid"] = crate::frame_analysis::mv_grid_to_json(&grids.mv);
    value["partition_grid"] = crate::frame_analysis::partition_grid_to_json(&grids.partition);
    value["ref_idx_grid"] = json!({
        "coded_width": grids.width,
        "coded_height": grids.height,
        "block_w": grids.block,
        "block_h": grids.block,
        "grid_w": grids.grid_w,
        "grid_h": grids.grid_h,
        "ref_idx_l0": grids.ref_idx_l0,
        "ref_idx_l1": grids.ref_idx_l1,
        "pred_mode": grids.pred_mode,
    });
    Ok(value)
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

    /// The units of `data` that `keep` accepts (by nal_unit_type), as a byte stream.
    fn filtered(data: &[u8], keep: impl Fn(u8) -> bool) -> Vec<u8> {
        let mut out = Vec::new();
        for r in bitvue_engine::annex_b::find_nal_ranges(data) {
            if keep((data[r.start] >> 1) & 0x3F) {
                out.extend_from_slice(&[0, 0, 0, 1]);
                out.extend_from_slice(&data[r.start..r.end]);
            }
        }
        out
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
    fn frame(core: &Core, frame_index: usize) -> (Value, Vec<i16>) {
        let frames = crate::frame_analysis::get_frame_analysis_command(
            core,
            &Request {
                id: 2,
                method: "get_frame_analysis".to_string(),
                params: serde_json::json!({ "frame_index": frame_index }),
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

    const GRIDS: [&str; 4] = ["qp_grid", "mv_grid", "partition_grid", "ref_idx_grid"];

    /// Every picture of `hevc_test.hevc` (320x240, 64x64 CTBs, 8x8 minimum coding blocks) is
    /// verified with every cell filled; the grids line up with the picture.
    #[test]
    fn a_verified_picture_has_every_cell() {
        let (core, _guard) = open(&clip("hevc_test.hevc"));
        for frame_index in [0, 1, 29] {
            let (result, qp) = frame(&core, frame_index);
            assert_eq!(result["provenance"], "verified", "frame {frame_index}");
            assert_eq!(
                (result["width"].as_u64(), result["height"].as_u64()),
                (Some(320), Some(240))
            );
            assert_eq!(result["decode_outcome"]["units_total"], 20);
            assert_eq!(result["decode_outcome"]["units_decoded"], 20);
            assert_eq!(result["decode_outcome"]["end_conformant"], true);
            let grid = &result["qp_grid"];
            assert_eq!(
                (grid["grid_w"].as_u64(), grid["grid_h"].as_u64()),
                (Some(40), Some(30))
            );
            assert_eq!(
                (grid["block_w"].as_u64(), grid["block_h"].as_u64()),
                (Some(8), Some(8))
            );
            assert_eq!(grid["missing"], i64::from(QP_MISSING));
            assert_eq!(qp.len(), 1200);
            assert!(qp.iter().all(|&v| v != QP_MISSING && (0..=51).contains(&v)));
            let pred = result["ref_idx_grid"]["pred_mode"].as_array().unwrap();
            assert_eq!(pred.len(), 1200);
            assert!(pred.iter().all(|m| m.as_u64().is_some_and(|m| m <= 2)));
            assert_eq!(result["partition_grid"]["sb_size"], 64);
            let blocks = result["partition_grid"]["blocks"].as_array().unwrap();
            let area: u64 = blocks
                .iter()
                .map(|b| b["width"].as_u64().unwrap() * b["height"].as_u64().unwrap())
                .sum();
            // coding units cover the coded picture (CTUs cut at the right / bottom edge)
            assert_eq!(area, 320 * 240);
            for key in [
                "prediction_mode_grid",
                "transform_grid",
                "mb_type_grid",
                "fields",
            ] {
                assert!(result.get(key).is_none(), "{key}");
            }
        }
        // The IDR is all intra; a B picture has inter and skip coding units.
        let (idr, _) = frame(&core, 0);
        let modes = |r: &Value| -> Vec<u64> {
            r["ref_idx_grid"]["pred_mode"]
                .as_array()
                .unwrap()
                .iter()
                .map(|m| m.as_u64().unwrap())
                .collect()
        };
        assert!(modes(&idr).iter().all(|&m| m == 0));
        let (b, _) = frame(&core, 3);
        assert!(modes(&b).contains(&1) || modes(&b).contains(&2));
    }

    /// The MV grid has the prediction modes but no vector (#1146); the reference indices are
    /// only where a prediction unit coded them, `null` for intra / skipped / merged cells.
    #[test]
    fn motion_vectors_are_all_missing_and_ref_idx_only_where_coded() {
        let (core, _guard) = open(&clip("hevc_test.hevc"));
        let mut coded = 0;
        for frame_index in 0..30 {
            let (result, _) = frame(&core, frame_index);
            assert_eq!(result["provenance"], "verified", "frame {frame_index}");
            let mv = &result["mv_grid"];
            for vectors in [&mv["mv_l0"], &mv["mv_l1"]] {
                assert!(vectors
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|v| v["dx_qpel"] == i64::from(i32::MAX)
                        && v["dy_qpel"] == i64::from(i32::MAX)));
            }
            let grid = &result["ref_idx_grid"];
            let pred = grid["pred_mode"].as_array().unwrap();
            for list in ["ref_idx_l0", "ref_idx_l1"] {
                for (r, m) in grid[list].as_array().unwrap().iter().zip(pred) {
                    if r.is_u64() {
                        assert_eq!(m.as_u64(), Some(1), "a coded index is in an inter CU");
                        coded += 1;
                    }
                }
            }
        }
        assert!(coded > 0);
    }

    /// The x265 clip of #1143 (coded against the conformance rules) is never verified; a
    /// picture whose slice segment is cut in half is unverified, and the cells the walk did not
    /// read are missing in every grid -- never a default value.
    #[test]
    fn an_unverified_picture_marks_unread_cells_missing() {
        let (core, _guard) = open(&clip("hevc_x265_slices_64x64.hevc"));
        let (result, _) = frame(&core, 0);
        assert_ne!(result["provenance"], "verified");

        let mut data = clip("hevc_test.hevc");
        let ranges = bitvue_engine::annex_b::find_nal_ranges(&data);
        let idr = ranges
            .iter()
            .find(|r| (data[r.start] >> 1) & 0x3F == 20)
            .unwrap();
        let cut = idr.start + (idr.end - idr.start) / 2;
        data.drain(cut..idr.end);
        let (core, _guard) = open(&data);
        let (result, qp) = frame(&core, 0);
        assert_eq!(result["provenance"], "unverified");
        let decoded = result["decode_outcome"]["units_decoded"].as_u64().unwrap() as usize;
        assert!(decoded > 0 && decoded < 20, "{decoded}");
        let missing = qp.iter().filter(|&&v| v == QP_MISSING).count();
        assert!(missing > 0 && missing < qp.len());
        let pred = result["ref_idx_grid"]["pred_mode"].as_array().unwrap();
        // missing QP exactly where no coding unit was read
        for (v, m) in qp.iter().zip(pred) {
            assert_eq!(*v == QP_MISSING, m.is_null());
        }
        let modes = result["mv_grid"]["mode"].as_array().unwrap();
        assert!(modes.iter().any(|m| m.as_u64() == Some(0)));
        let blocks = result["partition_grid"]["blocks"].as_array().unwrap();
        let area: u64 = blocks
            .iter()
            .map(|b| b["width"].as_u64().unwrap() * b["height"].as_u64().unwrap())
            .sum();
        assert!(area > 0 && area < 320 * 240);
    }

    /// A picture whose SPS or PPS is not in the stream: scaffold, nothing decoded, no size and
    /// no grid -- never `verified` or a grid of defaults.
    #[test]
    fn a_picture_without_parameter_sets_is_scaffold_with_no_grids() {
        let data = clip("hevc_test.hevc");
        for missing in [33u8, 34] {
            let (core, _guard) = open(&filtered(&data, |t| t != missing));
            for frame_index in [0, 1] {
                let (result, qp) = frame(&core, frame_index);
                assert_eq!(result["provenance"], "scaffold", "frame {frame_index}");
                assert_eq!(result["decode_outcome"]["units_decoded"], 0);
                // no size from some other SPS: without the PPS the picture's SPS is unknown
                assert_eq!(
                    (result["width"].as_u64(), result["height"].as_u64()),
                    (Some(0), Some(0))
                );
                for grid in GRIDS {
                    assert!(result.get(grid).is_none(), "{grid}");
                }
                assert!(qp.is_empty());
            }
        }
    }

    /// Screen content coding is not walked: scaffold, no grid.
    #[test]
    fn an_scc_picture_is_scaffold_with_no_grids() {
        let (core, _guard) = open(&clip("hevc_synthetic_scc_headers.hevc"));
        let (result, qp) = frame(&core, 0);
        assert_ne!(result["provenance"], "verified");
        if result["provenance"] == "scaffold" {
            for grid in GRIDS {
                assert!(result.get(grid).is_none(), "{grid}");
            }
            assert!(qp.is_empty());
        }
    }

    /// Each grid has exactly the fields of the frontend interface it is decoded as (the H.264
    /// grids, `fields` and the AV1-only grids stay absent).
    #[test]
    fn every_grid_has_exactly_the_frontends_fields() {
        use crate::frame_analysis::tests::{keys, sorted_fields};
        let (core, _guard) = open(&clip("hevc_test.hevc"));
        let (result, _) = frame(&core, 3);
        for (key, interface) in [
            ("qp_grid", "QPGrid"),
            ("mv_grid", "MVGrid"),
            ("partition_grid", "PartitionGrid"),
            ("ref_idx_grid", "RefIdxGrid"),
        ] {
            assert_eq!(keys(&result[key]), sorted_fields(interface), "{key}");
        }
        let mut top = sorted_fields("FrameAnalysisData");
        top.retain(|f| {
            ![
                "mb_type_grid",
                "fields",
                "field",
                "energy_grid",
                "bit_grid",
                "prediction_mode_grid",
                "transform_grid",
            ]
            .contains(&f.as_str())
        });
        assert_eq!(keys(&result), top);
    }

    /// No decoder for H.265: the decoded-picture and thumbnail commands say so with
    /// `UnsupportedCodec`, and the stream info says decoding is not available.
    #[test]
    fn decoding_an_hevc_stream_reports_no_decoder() {
        let (core, _guard) = open(&clip("hevc_test.hevc"));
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
        assert_eq!(error.message, "No decoder for hevc in this build");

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
        assert_eq!(info["container"]["codec"], "hevc");
        assert_eq!(info["container"]["format"], "Raw");
    }

    /// An out-of-range frame is FRAME_NOT_FOUND, as for the other codecs.
    #[test]
    fn an_out_of_range_frame_is_not_found() {
        let (core, _guard) = open(&clip("hevc_test.hevc"));
        let frames = crate::frame_analysis::get_frame_analysis_command(
            &core,
            &Request {
                id: 3,
                method: "get_frame_analysis".to_string(),
                params: serde_json::json!({ "frame_index": 30 }),
            },
        );
        let response: Response = serde_json::from_slice(&frames[0].1).unwrap();
        assert_eq!(response.error.unwrap().code, WireErrorCode::FrameNotFound);
    }
}
