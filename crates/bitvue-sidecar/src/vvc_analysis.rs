//! `get_frame_analysis` for an H.266 stream: the coding unit grids of one picture from
//! `bitvue_vvc`'s CTU walk (`bitvue_vvc::picture_grids`, one walk), with the walk's provenance.
//!
//! | key | what | missing cells |
//! |---|---|---|
//! | `qp_grid` | QpY (8.7.1) per cell of MinCbSizeY (the luma coding unit holding the cell's top-left sample); `missing` is the marker (`QP_MISSING`, i16::MIN: QpY is negative down to -QpBdOffset) | `missing` |
//! | `mv_grid` | the prediction mode per 16x16 block (intra / inter / skip / IBC; palette is intra); every vector is the missing sentinel: merge candidates, motion vector predictors and block vectors are not derived (#995) | mode `None` (0) |
//! | `partition_grid` | one block per luma coding unit read (its size, cqtDepth + mttDepth, split, `tree_type` 0 single / 1 dual-tree luma); `sb_size` is CtbSizeY. Of a dual tree only the luma tree is sent: the chroma tree's coding units are in the syntax tree | no block |
//! | `ref_idx_grid` | ref_idx_l0 / l1 of the inter AMVP coding unit holding each cell's top-left sample, and `pred_mode` per cell (0 MODE_INTRA, 1 MODE_INTER, 2 MODE_INTER with cu_skip_flag, 3 MODE_IBC, 4 MODE_PLT) | `null` (also intra, IBC, palette, skipped and merged units and lists not used: `pred_mode` tells them apart, `null` there means not read) |
//! | `provenance` | of the picture: verified / unverified / scaffold (`bitvue_vvc` walk outcome; unverified also when the access unit holds VCL NAL units of layers above 0 or of reserved types, which are not read) | -- |
//! | `decode_outcome` | CTUs in the picture, CTUs with a coding unit read, every substream ended where 7.3.11.1 says | -- |
//!
//! A scaffold picture (nothing read: no SPS / PPS / picture header in effect, headers that do
//! not parse) sends no grid at all, as for the other codecs, and `width` / `height` 0. Otherwise
//! they are the coded picture size of its PPS (pps_pic_width / pps_pic_height_in_luma_samples).
//! A palette coding unit (#993) stops its substream: the cells after it are missing and the
//! picture is unverified. The prediction-mode and transform grids are not sent: their AV1
//! numbering is not what the walk reports.

use bitvue_vvc::{DecodeOutcome, ParameterSets, Provenance};
use serde_json::{json, Value};

/// The analysis of frame `frame_index` of stream A, an indexed H.266 stream.
pub fn get_vvc_frame_analysis(
    core: &bitvue_engine::Core,
    frame_index: usize,
) -> Result<Value, String> {
    let picture = bitvue_indexer::vvc_frame_picture(core, bitvue_engine::StreamId::A, frame_index)?;
    let units = picture.walk_units();
    // An error here is "no slice of the picture parses with its parameter sets": scaffold.
    let grids = bitvue_vvc::picture_grids(&units, &ParameterSets::default()).ok();
    let outcome = grids.as_ref().map_or(
        DecodeOutcome {
            units_total: 0,
            units_decoded: 0,
            end_conformant: false,
        },
        |g| picture.access_unit_outcome(g.outcome),
    );
    let provenance = if grids.is_some() {
        outcome.provenance()
    } else {
        Provenance::Scaffold
    };
    let (width, height) = grids.as_ref().map_or((0, 0), |g| (g.width, g.height));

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
            if keep(data[r.start + 1] >> 3) {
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
        let info = crate::dispatch(
            &core,
            &Request {
                id: 1,
                method: "get_stream_info".to_string(),
                params: serde_json::json!({"stream": "A"}),
            },
        );
        assert_eq!(info.result.unwrap()["container"]["codec"], "vvc");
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

    fn modes(r: &Value) -> Vec<Option<u64>> {
        r["ref_idx_grid"]["pred_mode"]
            .as_array()
            .unwrap()
            .iter()
            .map(Value::as_u64)
            .collect()
    }

    fn area(r: &Value) -> u64 {
        r["partition_grid"]["blocks"]
            .as_array()
            .unwrap()
            .iter()
            .map(|b| b["width"].as_u64().unwrap() * b["height"].as_u64().unwrap())
            .sum()
    }

    const GRIDS: [&str; 4] = ["qp_grid", "mv_grid", "partition_grid", "ref_idx_grid"];

    /// Every picture of the vvenc clip (64x64, 4x4 minimum coding blocks) is verified with every
    /// cell filled; the grids line up with the picture, the luma coding units cover it.
    #[test]
    fn a_verified_picture_has_every_cell() {
        let (core, _guard) = open(&clip("vvc_vvenc_64x64_cra_rasl.266"));
        for frame_index in [0, 1, 16, 33] {
            let (result, qp) = frame(&core, frame_index);
            assert_eq!(result["provenance"], "verified", "frame {frame_index}");
            assert_eq!(
                (result["width"].as_u64(), result["height"].as_u64()),
                (Some(64), Some(64))
            );
            let outcome = &result["decode_outcome"];
            assert_eq!(outcome["units_decoded"], outcome["units_total"]);
            assert_eq!(outcome["end_conformant"], true);
            let grid = &result["qp_grid"];
            let (gw, gh) = (
                grid["grid_w"].as_u64().unwrap(),
                grid["grid_h"].as_u64().unwrap(),
            );
            let block = grid["block_w"].as_u64().unwrap();
            assert_eq!((gw * block, gh * block), (64, 64));
            assert_eq!(grid["missing"], i64::from(QP_MISSING));
            assert_eq!(qp.len() as u64, gw * gh);
            assert!(qp
                .iter()
                .all(|&v| v != QP_MISSING && (-12..=63).contains(&v)));
            let pred = modes(&result);
            assert_eq!(pred.len() as u64, gw * gh);
            // intra, inter, skip, and IBC (this clip's encoder turns IBC on): no palette
            assert!(pred.iter().all(|m| m.is_some_and(|m| m <= 3)));
            assert_eq!(area(&result), 64 * 64);
            for key in [
                "prediction_mode_grid",
                "transform_grid",
                "mb_type_grid",
                "fields",
            ] {
                assert!(result.get(key).is_none(), "{key}");
            }
        }
        // The IDR is intra and IBC only; an inter picture has inter and skip coding units and
        // reference indices only where an AMVP unit coded them.
        let (idr, _) = frame(&core, 0);
        assert!(modes(&idr).iter().all(|&m| m == Some(0) || m == Some(3)));
        let mut coded = 0;
        for frame_index in 1..34 {
            let (r, _) = frame(&core, frame_index);
            let m = modes(&r);
            for list in ["ref_idx_l0", "ref_idx_l1"] {
                for (v, mode) in r["ref_idx_grid"][list].as_array().unwrap().iter().zip(&m) {
                    if v.is_u64() {
                        assert_eq!(*mode, Some(1), "a coded index is in an inter AMVP CU");
                        coded += 1;
                    }
                }
            }
        }
        assert!(coded > 0);
    }

    /// The MV grid has the prediction modes but no vector (#995).
    #[test]
    fn motion_vectors_are_all_missing() {
        let (core, _guard) = open(&clip("vvc_vvenc_64x64_inter_tools.266"));
        for frame_index in 0..9 {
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
        }
    }

    /// The 4:4:4 screen content clip codes IBC coding units: mode 3 in the reference index grid
    /// (never a reference index there), IntraBc in the MV grid.
    #[test]
    fn ibc_coding_units_have_their_own_mode() {
        let (core, _guard) = open(&clip("vvc_vtm_64x64_444_scc.266"));
        let mut ibc = 0;
        for frame_index in 0..3 {
            let (result, _) = frame(&core, frame_index);
            assert_eq!(result["provenance"], "verified");
            let grid = &result["ref_idx_grid"];
            for ((m, l0), l1) in modes(&result)
                .iter()
                .zip(grid["ref_idx_l0"].as_array().unwrap())
                .zip(grid["ref_idx_l1"].as_array().unwrap())
            {
                if *m == Some(3) {
                    ibc += 1;
                    assert!(l0.is_null() && l1.is_null());
                }
            }
        }
        assert!(ibc > 0, "no IBC cell");
    }

    /// A dual tree: the partition grid holds the luma tree only (no tree_type 2 block), and its
    /// blocks cover the picture once.
    #[test]
    fn the_partition_grid_of_a_dual_tree_is_the_luma_tree() {
        let (core, _guard) = open(&clip("vvc_vtm_128x64_subpics_wpp.266"));
        let (result, _) = frame(&core, 0);
        assert_eq!(result["provenance"], "verified");
        let blocks = result["partition_grid"]["blocks"].as_array().unwrap();
        assert!(blocks.iter().any(|b| b["tree_type"] == 1));
        assert!(blocks.iter().all(|b| b["tree_type"] != 2));
        assert_eq!(area(&result), 128 * 64);
    }

    /// A picture whose slice is cut in half is unverified, and the cells the walk did not read
    /// are missing in every grid -- never a default value.
    #[test]
    fn an_unverified_picture_marks_unread_cells_missing() {
        let mut data = clip("vvc_vvenc_64x64_lowdelay.266");
        let ranges = bitvue_engine::annex_b::find_nal_ranges(&data);
        let idr = ranges.iter().find(|r| data[r.start + 1] >> 3 == 8).unwrap();
        let cut = idr.start + (idr.end - idr.start) / 2;
        data.drain(cut..idr.end);
        let (core, _guard) = open(&data);
        let (result, qp) = frame(&core, 0);
        assert_eq!(result["provenance"], "unverified");
        let decoded = result["decode_outcome"]["units_decoded"].as_u64().unwrap();
        let total = result["decode_outcome"]["units_total"].as_u64().unwrap();
        assert!(decoded < total || result["decode_outcome"]["end_conformant"] == false);
        let missing = qp.iter().filter(|&&v| v == QP_MISSING).count();
        assert!(missing > 0, "{qp:?}");
        let pred = modes(&result);
        // no coding unit read: no QP either (the unit the walk stopped in has a mode but no QP)
        for (v, m) in qp.iter().zip(&pred) {
            if m.is_none() {
                assert_eq!(*v, QP_MISSING);
            }
        }
        assert!(pred.iter().any(Option::is_none));
        assert!(area(&result) < 64 * 64);
    }

    /// A picture whose SPS or PPS is not in the stream: scaffold, nothing decoded, no size and
    /// no grid -- never `verified` or a grid of defaults.
    #[test]
    fn a_picture_without_parameter_sets_is_scaffold_with_no_grids() {
        let data = clip("vvc_vvenc_64x64_cra_rasl.266");
        for missing in [15u8, 16] {
            let (core, _guard) = open(&filtered(&data, |t| t != missing));
            for frame_index in [0, 1] {
                let (result, qp) = frame(&core, frame_index);
                assert_eq!(result["provenance"], "scaffold", "frame {frame_index}");
                assert_eq!(result["decode_outcome"]["units_decoded"], 0);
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

    /// A VCL NAL unit of a layer above 0 in the access unit: the base layer's grids are sent,
    /// but the picture is not verified.
    #[test]
    fn a_layer_above_zero_leaves_the_picture_unverified() {
        let data = clip("vvc_vvenc_64x64_lowdelay.266");
        let mut layered = Vec::new();
        for r in bitvue_engine::annex_b::find_nal_ranges(&data) {
            let unit = &data[r.start..r.end];
            layered.extend_from_slice(&[0, 0, 0, 1]);
            layered.extend_from_slice(unit);
            if unit[1] >> 3 == 8 {
                let mut copy = unit.to_vec();
                copy[0] |= 1;
                layered.extend_from_slice(&[0, 0, 0, 1]);
                layered.extend_from_slice(&copy);
            }
        }
        let (core, _guard) = open(&layered);
        let (result, _) = frame(&core, 0);
        assert_eq!(result["provenance"], "unverified");
        assert_eq!(result["decode_outcome"]["end_conformant"], false);
        assert!(result.get("qp_grid").is_some());
        let (result, _) = frame(&core, 1);
        assert_eq!(result["provenance"], "verified");
    }

    /// Each grid has exactly the fields of the frontend interface it is decoded as (the H.264
    /// grids, `fields` and the AV1-only grids stay absent).
    #[test]
    fn every_grid_has_exactly_the_frontends_fields() {
        use crate::frame_analysis::tests::{keys, sorted_fields};
        let (core, _guard) = open(&clip("vvc_vvenc_64x64_cra_rasl.266"));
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

    /// No decoder for H.266: the decoded-picture and thumbnail commands say so with
    /// `UnsupportedCodec`, and the stream info says decoding is not available.
    #[test]
    fn decoding_a_vvc_stream_reports_no_decoder() {
        let (core, _guard) = open(&clip("vvc_vvenc_64x64_lowdelay.266"));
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
        assert_eq!(error.message, "No decoder for vvc in this build");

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
        assert_eq!(info["container"]["codec"], "vvc");
        assert_eq!(info["container"]["format"], "Raw");
    }

    /// An out-of-range frame is FRAME_NOT_FOUND, as for the other codecs.
    #[test]
    fn an_out_of_range_frame_is_not_found() {
        let (core, _guard) = open(&clip("vvc_vvenc_64x64_lowdelay.266"));
        let frames = crate::frame_analysis::get_frame_analysis_command(
            &core,
            &Request {
                id: 3,
                method: "get_frame_analysis".to_string(),
                params: serde_json::json!({ "frame_index": 10 }),
            },
        );
        let response: Response = serde_json::from_slice(&frames[0].1).unwrap();
        assert_eq!(response.error.unwrap().code, WireErrorCode::FrameNotFound);
    }
}
