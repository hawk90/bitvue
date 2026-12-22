//! `get_frame_analysis` command backing -- QP/MV/partition/prediction-mode/transform-size grids
//! for one frame of stream A, feeding the main viewer's overlay renderers
//! (`frontend/components/panels/OverlayRenderer/renderers/*.tsx` -- QPMapRenderer,
//! MVFieldRenderer, CodingFlowRenderer, PredictionRenderer, TransformRenderer). AV1/IVF only.
//!
//! All the real extraction logic already existed in `bitvue-av1-codec::overlay_extraction`
//! (`extract_qp_grid_from_parsed`/`extract_mv_grid_from_parsed`/
//! `extract_partition_grid_from_parsed`/`extract_prediction_mode_grid_from_parsed`/
//! `extract_transform_grid_from_parsed`) -- fully implemented and unit-tested, just never called
//! from anywhere in the app (not `bitvue-cli`, not `bitvue-sidecar`) until now. This module is
//! orchestration (locating each frame's OBU bytes + a sequence header for real dimensions) and
//! wire mapping, not new bitstream-parsing work.
//!
//! **Wire mapping note**: `QPGrid`/`MVGrid`/`PartitionGrid` derive `Serialize` in
//! `bitvue-engine`, but their enum fields (`PartitionType`, `BlockMode`) would serialize as
//! variant *name strings* under the default derive ("Split", "Inter") -- the frontend's
//! `PartitionType`/`BlockMode` are numeric TS enums expecting the `#[repr(u8)]` discriminant
//! instead. Same issue for `PredictionMode`/`TxSize` (`bitvue-av1-codec`, no `Serialize` derive
//! at all). Every grid here is hand-mapped to JSON explicitly for this reason -- same reasoning
//! `main.rs`'s module doc gives for hand-mapping `bitvue-engine` types generally.

use bitvue_av1_codec::overlay_extraction::{
    extract_bit_grid_from_parsed, extract_energy_grid_from_parsed, extract_mv_grid_from_parsed,
    extract_partition_grid_from_parsed, extract_prediction_mode_grid_from_parsed,
    extract_qp_grid_from_parsed, extract_transform_grid_from_parsed, frame_provenance, BitGrid,
    EnergyGrid, ParsedFrame, PredictionModeGrid, Provenance, TransformGrid,
};
use bitvue_av1_codec::tile::PredictionMode;
use bitvue_engine::mv_overlay::{MVGrid, MotionVector};
use bitvue_engine::partition_grid::{PartitionBlock, PartitionGrid};
use bitvue_engine::qp_heatmap::QPGrid;
use serde_json::{json, Value};

pub fn get_frame_analysis(data: &[u8], frame_index: usize) -> Result<Value, String> {
    let (_hdr, frames) = bitvue_av1_codec::ivf::parse_ivf_frames(data)
        .map_err(|e| format!("IVF parse error: {e}"))?;
    if frame_index >= frames.len() {
        return Err(format!(
            "frame_index {frame_index} out of range (stream has {} frames)",
            frames.len()
        ));
    }

    // Decoded with the state of the frames before it (see `analysis_session`). Only a stream
    // without any sequence header degrades to the scaffold dimensions, as before.
    let parsed = match crate::analysis_session::analyzed_frame(data, frame_index) {
        Ok(frame) => frame,
        Err(crate::analysis_session::AnalysisError::NoSequenceHeader) => std::sync::Arc::new(
            ParsedFrame::parse(&frames[frame_index].data).map_err(|e| e.to_string())?,
        ),
        Err(e) => return Err(e.to_string()),
    };
    let base_qp = parsed.frame_type.base_qp.unwrap_or(0) as i16;

    // Nothing was decoded for this frame: the extractors would hand back invented "scaffold"
    // grids, which are not an approximation of the frame. Send none -- the caller gets the
    // frame's size and the reason, and its overlays stay empty.
    let provenance = frame_provenance(&parsed);
    if provenance == Provenance::Scaffold {
        return Ok(json!({
            "frame_index": frame_index,
            "width": parsed.dimensions.width,
            "height": parsed.dimensions.height,
            "provenance": provenance.as_str(),
        }));
    }

    let qp_grid =
        extract_qp_grid_from_parsed(&parsed, frame_index, base_qp).map_err(|e| e.to_string())?;
    let mv_grid = extract_mv_grid_from_parsed(&parsed).map_err(|e| e.to_string())?;
    let partition_grid = extract_partition_grid_from_parsed(&parsed).map_err(|e| e.to_string())?;
    let prediction_mode_grid =
        extract_prediction_mode_grid_from_parsed(&parsed).map_err(|e| e.to_string())?;
    let transform_grid = extract_transform_grid_from_parsed(&parsed).map_err(|e| e.to_string())?;
    let energy_grid = extract_energy_grid_from_parsed(&parsed).map_err(|e| e.to_string())?;
    let bit_grid = extract_bit_grid_from_parsed(&parsed).map_err(|e| e.to_string())?;

    Ok(json!({
        "frame_index": frame_index,
        "width": parsed.dimensions.width,
        "height": parsed.dimensions.height,
        "qp_grid": qp_grid_to_json(&qp_grid),
        "mv_grid": mv_grid_to_json(&mv_grid),
        "partition_grid": partition_grid_to_json(&partition_grid),
        "prediction_mode_grid": prediction_mode_grid_to_json(&prediction_mode_grid),
        "transform_grid": transform_grid_to_json(&transform_grid),
        "energy_grid": energy_grid_to_json(&energy_grid),
        "bit_grid": bit_grid_to_json(&bit_grid),
        "provenance": provenance.as_str(),
    }))
}

/// The fields every per-block grid shares on the wire. `coded` is `Some((width, height))` for
/// the grids that also report the coded frame size (MV/prediction-mode/transform); QP/energy/bit
/// grids don't, and must not gain the keys.
struct GridShape {
    grid_w: u32,
    grid_h: u32,
    block_w: u32,
    block_h: u32,
    coded: Option<(u32, u32)>,
}

/// `GridShape` of any grid struct with the shared field names (the structs come from different
/// crates and have no common trait); `coded` also reads its `coded_width`/`coded_height`.
macro_rules! grid_shape {
    ($g:expr) => {
        GridShape {
            grid_w: $g.grid_w,
            grid_h: $g.grid_h,
            block_w: $g.block_w,
            block_h: $g.block_h,
            coded: None,
        }
    };
    ($g:expr, coded) => {
        GridShape {
            coded: Some(($g.coded_width, $g.coded_height)),
            ..grid_shape!($g)
        }
    };
}

/// The shared shape fields merged with a grid's own fields (a `json!` object).
fn grid_json(shape: GridShape, own: Value) -> Value {
    let mut fields = json!({
        "grid_w": shape.grid_w,
        "grid_h": shape.grid_h,
        "block_w": shape.block_w,
        "block_h": shape.block_h,
    });
    if let Some((coded_width, coded_height)) = shape.coded {
        fields["coded_width"] = coded_width.into();
        fields["coded_height"] = coded_height.into();
    }
    if let (Value::Object(target), Value::Object(own)) = (&mut fields, own) {
        target.extend(own);
    }
    fields
}

pub(crate) fn qp_grid_to_json(g: &QPGrid) -> Value {
    let shape = grid_shape!(g);
    grid_json(
        shape,
        json!({ "qp": g.qp, "qp_min": g.qp_min, "qp_max": g.qp_max }),
    )
}

fn energy_grid_to_json(g: &EnergyGrid) -> Value {
    let shape = grid_shape!(g);
    grid_json(shape, json!({ "energy_bpp": g.energy_bpp }))
}

fn bit_grid_to_json(g: &BitGrid) -> Value {
    let shape = grid_shape!(g);
    grid_json(
        shape,
        json!({ "bits_per_pixel": g.bits_per_pixel, "symbols_per_bit": g.symbols_per_bit }),
    )
}

fn motion_vector_to_json(mv: &MotionVector) -> Value {
    json!({ "dx_qpel": mv.dx_qpel, "dy_qpel": mv.dy_qpel })
}

pub(crate) fn mv_grid_to_json(g: &MVGrid) -> Value {
    let shape = grid_shape!(g, coded);
    grid_json(
        shape,
        json!({
            "mv_l0": g.mv_l0.iter().map(motion_vector_to_json).collect::<Vec<_>>(),
            "mv_l1": g.mv_l1.iter().map(motion_vector_to_json).collect::<Vec<_>>(),
            "mode": g.mode.as_ref().map(|modes| modes.iter().map(|m| *m as u8).collect::<Vec<u8>>()),
        }),
    )
}

fn partition_block_to_json(b: &PartitionBlock) -> Value {
    json!({
        "x": b.x,
        "y": b.y,
        "width": b.width,
        "height": b.height,
        "partition": b.partition as u8,
        "depth": b.depth,
        "tree_type": b.tree_type,
    })
}

pub(crate) fn partition_grid_to_json(g: &PartitionGrid) -> Value {
    json!({
        "coded_width": g.coded_width,
        "coded_height": g.coded_height,
        "sb_size": g.sb_size,
        "blocks": g.blocks.iter().map(partition_block_to_json).collect::<Vec<_>>(),
    })
}

/// `bitvue_av1_codec::tile::PredictionMode`'s declaration order already matches the real AV1
/// spec's `y_mode` numbering for the 13 intra modes (`DcPred`=0 .. `PaethPred`=12) -- but the
/// frontend's `PREDICTION_MODE_COLORS`/`getPredictionModeName` (`utils/colors.ts`) puts inter
/// modes at 64+ to keep them visually/logically separate from the intra range, which our enum's
/// natural sequential discriminants (13..16) don't provide. Remapped explicitly rather than cast,
/// unlike `PartitionType`/`TxSize` where the raw discriminant already lines up with the frontend.
///
/// The 8 compound modes (`is_compound()`) all collapse to wire value 69 ("Compound modes"), the
/// single bucket the frontend already reserves -- it doesn't yet distinguish NEAREST_NEARESTMV
/// from NEW_NEWMV etc. visually. If per-compound-mode color/label detail is ever wanted, extend
/// `PREDICTION_MODE_COLORS`/`getPredictionModeName` with 8 new slots (70..=77) first.
fn prediction_mode_to_wire(mode: PredictionMode) -> u8 {
    match mode {
        PredictionMode::DcPred => 0,
        PredictionMode::VPred => 1,
        PredictionMode::HPred => 2,
        PredictionMode::D45Pred => 3,
        PredictionMode::D135Pred => 4,
        PredictionMode::D113Pred => 5,
        PredictionMode::D157Pred => 6,
        PredictionMode::D203Pred => 7,
        PredictionMode::D67Pred => 8,
        PredictionMode::SmoothPred => 9,
        PredictionMode::SmoothVPred => 10,
        PredictionMode::SmoothHPred => 11,
        PredictionMode::PaethPred => 12,
        PredictionMode::NewMv => 64,
        PredictionMode::NearestMv => 65,
        PredictionMode::NearMv => 66,
        PredictionMode::GlobalMv => 68,
        PredictionMode::NearestNearestMv
        | PredictionMode::NearNearMv
        | PredictionMode::NearestNewMv
        | PredictionMode::NewNearestMv
        | PredictionMode::NearNewMv
        | PredictionMode::NewNearMv
        | PredictionMode::GlobalGlobalMv
        | PredictionMode::NewNewMv => 69,
    }
}

fn prediction_mode_grid_to_json(g: &PredictionModeGrid) -> Value {
    let shape = grid_shape!(g, coded);
    grid_json(
        shape,
        json!({ "modes": g.modes.iter().map(|m| m.map(prediction_mode_to_wire)).collect::<Vec<_>>() }),
    )
}

fn transform_grid_to_json(g: &TransformGrid) -> Value {
    let shape = grid_shape!(g, coded);
    // TxSize's declaration order (Tx4x4=0..Tx64x64=4) already matches the frontend's
    // expected numbering exactly -- direct cast, no remap table needed (unlike PredictionMode).
    let tx_sizes = g
        .tx_sizes
        .iter()
        .map(|t| t.map(|tx| tx as u8))
        .collect::<Vec<_>>();
    grid_json(shape, json!({ "tx_sizes": tx_sizes }))
}

#[derive(serde::Deserialize)]
struct GetFrameAnalysisParams {
    frame_index: usize,
    /// Which field of a frame of two field pictures (H.264) the grids are of; 0, the first in
    /// decoding order, when absent. Ignored for AV1 and H.265.
    #[serde(default)]
    field: Option<usize>,
}

/// QP/MV/partition/prediction-mode/transform-size grids for one frame of stream A -- see this
/// module's doc. Two-frame response (Control metadata + a Data frame of raw `qp_grid.qp` bytes),
/// unlike the rest of this module's grids: `qp_grid.qp` is a flat `Vec<i16>`, one value per block
/// -- structurally the same "big flat numeric array" shape as `get_decoded_frame_yuv`'s pixel
/// planes, not a tree/struct like `mv_grid`/`partition_grid`/`get_frame_syntax`/`get_timeline`
/// (those stay single-JSON; carve-outs are per-grid, not "make this whole command binary"). At
/// 4K with 8px blocks that's 480x270 = 129,600 values -- JSON-encoding each as ASCII digits+comma
/// costs both more CPU (serialize/parse) and more wire bytes than 2 raw bytes/value. Split out
/// 2026-08-20 (axis-3 cleanup); `qp_grid`'s other fields (grid_w/h, block_w/h, qp_min/max) stay
/// small ints in the Control JSON, same shape as before -- only the `qp` array itself moves.
/// `qp_bytes` is little-endian `i16` per value, row-major (matches `qp`'s existing layout); the
/// TS side (`frontend/services/bridge/frameAnalysis.ts`) reconstructs `qp: number[]` from it so
/// every consumer above the bridge layer sees the exact same `FrameAnalysisData` shape as before.
pub fn get_frame_analysis_command(
    core: &bitvue_engine::Core,
    request: &bitvue_protocol::Request,
) -> Vec<(bitvue_protocol::FrameKind, Vec<u8>)> {
    use crate::command_support::single_control_frame;
    use bitvue_protocol::{FrameKind, Response, WireErrorCode};

    let params: GetFrameAnalysisParams = match crate::command_support::parse_params(request) {
        Ok(p) => p,
        Err(response) => return single_control_frame(response),
    };

    let byte_cache = match crate::command_support::stream_byte_cache(
        core,
        bitvue_engine::StreamId::A,
        request.id,
    ) {
        Ok(cache) => cache,
        Err(response) => return single_control_frame(response),
    };

    let data = crate::command_support::read_all(&byte_cache);

    // An indexed H.264 / H.265 / H.266 stream: the macroblock grids of `avc_analysis`, the
    // coding unit grids of `hevc_analysis` / `vvc_analysis`; a VP9 stream: no grid
    // (`vp9_analysis`, scaffold). Everything else keeps the AV1 path (which also answers for a
    // stream not indexed yet, as before).
    let analysis =
        match crate::command_support::indexed_codec(core, bitvue_engine::StreamId::A).as_deref() {
            Some("avc") => {
                crate::avc_analysis::get_avc_frame_analysis(core, params.frame_index, params.field)
            }
            Some("hevc") => crate::hevc_analysis::get_hevc_frame_analysis(core, params.frame_index),
            Some("vvc") => crate::vvc_analysis::get_vvc_frame_analysis(core, params.frame_index),
            Some("vp9") => crate::vp9_analysis::get_vp9_frame_analysis(core, params.frame_index),
            _ => get_frame_analysis(data, params.frame_index),
        };
    let mut value = match analysis {
        Ok(value) => value,
        Err(message) => {
            return single_control_frame(crate::command_support::wire_failure(
                request.id,
                WireErrorCode::FrameNotFound,
                message,
            ))
        }
    };

    // Pull qp_grid.qp out of the JSON before serializing the Control frame -- see this fn's doc.
    // Falls back to an empty Data frame (rather than failing the whole response) if qp_grid or
    // qp is somehow absent -- extraction always populates it in practice (extract_qp_grid_from_
    // parsed has its own scaffold-fallback, never omits the field), so this is defensive, not a
    // real expected path.
    let qp_values: Vec<i16> = value
        .get_mut("qp_grid")
        .and_then(|g| g.get_mut("qp"))
        .map(|qp| std::mem::replace(qp, Value::Null))
        .and_then(|qp| qp.as_array().cloned())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_i64())
                .map(|v| v as i16)
                .collect()
        })
        .unwrap_or_default();
    let mut qp_bytes = Vec::with_capacity(qp_values.len() * 2);
    for v in &qp_values {
        qp_bytes.extend_from_slice(&v.to_le_bytes());
    }

    let meta = Response::success(request.id, value);
    vec![
        (
            FrameKind::Control,
            serde_json::to_vec(&meta).expect("Response always serializes"),
        ),
        (FrameKind::Data, qp_bytes),
    ]
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::test_support::open_real_fixture;
    use bitvue_engine::Core;
    use bitvue_protocol::{Request, Response, WireErrorCode};

    const AV1_IVF_FIXTURE: &[u8] = include_bytes!("../../../test_data/av1_test.ivf");

    #[test]
    fn get_frame_analysis_marks_the_key_frame_verified() {
        let result = get_frame_analysis(AV1_IVF_FIXTURE, 0).unwrap();
        assert_eq!(result["provenance"], "verified");
        assert!(result["mv_grid"].is_object());
    }

    /// Inter frames decode with the state of the frames before them and are verified; a damaged
    /// inter frame's grids are still sent, flagged.
    #[test]
    fn get_frame_analysis_verifies_inter_frames_and_flags_a_damaged_one() {
        let early = get_frame_analysis(AV1_IVF_FIXTURE, 2).unwrap();
        assert_eq!(early["provenance"], "verified");
        assert!(early["qp_grid"].is_object());

        let late = get_frame_analysis(AV1_IVF_FIXTURE, 65).unwrap();
        assert_eq!(late["provenance"], "verified");

        let later = get_frame_analysis(
            &crate::test_support::stream_with_a_corrupted_inter_frame(),
            2,
        )
        .unwrap();
        assert_eq!(later["provenance"], "unverified");
        assert!(later["partition_grid"].is_object());
    }

    /// A `show_existing_frame` packet displays a frame decoded earlier: it carries that frame's
    /// analysis.
    #[test]
    fn get_frame_analysis_of_a_show_existing_frame_is_the_shown_frames_analysis() {
        let ivf = crate::test_support::ivf_of_chunks(&[
            &bitvue_av1_codec::ivf::parse_ivf_frames(AV1_IVF_FIXTURE)
                .unwrap()
                .1[0]
                .data,
            crate::test_support::SHOW_EXISTING_SLOT_0,
        ]);
        let key = get_frame_analysis(&ivf, 0).unwrap();
        let shown = get_frame_analysis(&ivf, 1).unwrap();
        assert_eq!(shown["provenance"], "verified");
        assert_eq!(shown["qp_grid"], key["qp_grid"]);
    }

    /// A frame with no tile (here a `show_existing_frame` header) was never decoded: no grids
    /// at all, rather than the invented scaffold ones the extractors would build.
    #[test]
    fn get_frame_analysis_sends_no_grids_for_a_frame_that_was_not_decoded() {
        let ivf = crate::test_support::stream_with_an_undecodable_frame();
        let result = get_frame_analysis(&ivf, 1).unwrap();
        assert_eq!(result["provenance"], "scaffold");
        assert_eq!(result["width"], 320);
        for grid in [
            "qp_grid",
            "mv_grid",
            "partition_grid",
            "prediction_mode_grid",
            "transform_grid",
            "energy_grid",
            "bit_grid",
        ] {
            assert!(result.get(grid).is_none(), "{grid} must not be sent");
        }
    }

    /// End to end through the shared analysis sessions: every packet of a typical encoder's clip
    /// (hidden frames and `show_existing_frame` packets included) comes back verified, in any
    /// order, with real grids.
    #[test]
    fn every_packet_of_the_rav1e_clip_is_verified_through_the_command_functions() {
        let clip = include_bytes!("../../../test_data/av1_rav1e_testsrc2.ivf");
        for index in [7, 2, 11, 0, 1, 3, 4, 5, 6, 8, 9, 10] {
            let result = get_frame_analysis(clip, index).unwrap();
            assert_eq!(result["provenance"], "verified", "packet {index}");
            assert!(result["partition_grid"].is_object(), "packet {index}");
            for check in [
                crate::residual_analysis::get_residual_analysis(clip, index),
                crate::coding_flow::get_coding_flow_analysis(clip, index),
                crate::codec_extended_info::get_codec_extended_info(clip, index),
                crate::deblocking::get_deblocking_analysis(clip, index),
            ] {
                assert_eq!(check.unwrap()["provenance"], "verified", "packet {index}");
            }
        }
    }

    const GRID_KEYS: [&str; 7] = [
        "qp_grid",
        "mv_grid",
        "partition_grid",
        "prediction_mode_grid",
        "transform_grid",
        "energy_grid",
        "bit_grid",
    ];

    /// (name, ivf bytes, frame indices) the golden digests below were taken from.
    fn golden_inputs() -> Vec<(&'static str, &'static [u8], Vec<usize>)> {
        vec![
            ("av1_test", AV1_IVF_FIXTURE, vec![0, 2, 5, 65]),
            (
                "tiles5",
                include_bytes!("../../../test_data/av1_aomenc_tiles5.ivf"),
                vec![0, 1],
            ),
            (
                "testsrc2",
                include_bytes!("../../../test_data/av1_aomenc_testsrc2.ivf"),
                vec![0, 1],
            ),
            (
                "globalmotion",
                include_bytes!("../../../test_data/av1_aomenc_globalmotion.ivf"),
                vec![0, 1, 2],
            ),
        ]
    }

    /// FNV-1a 64 of the serialized grid text: stable across runs and platforms.
    fn fnv1a64(text: &str) -> u64 {
        text.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| {
            (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
        })
    }

    /// `name/frame/grid -> digest` lines for every golden input. With `GRID_DUMP_DIR` set, the
    /// full serialized grids are also written there (for a byte-for-byte diff across a refactor).
    fn golden_lines() -> Vec<String> {
        let dump_dir = std::env::var_os("GRID_DUMP_DIR");
        let mut lines = Vec::new();
        for (name, data, frames) in golden_inputs() {
            for frame in frames {
                let result = get_frame_analysis(data, frame).unwrap();
                for key in GRID_KEYS {
                    let text = result[key].to_string();
                    if let Some(dir) = &dump_dir {
                        let path =
                            std::path::Path::new(dir).join(format!("{name}_{frame}_{key}.json"));
                        std::fs::write(path, &text).unwrap();
                    }
                    lines.push(format!(
                        "{name}/{frame}/{key} {:016x} {}",
                        fnv1a64(&text),
                        text.len()
                    ));
                }
            }
        }
        lines
    }

    /// The grid JSON the frontend consumes, pinned byte for byte (serialized text digest + length)
    /// so refactors of the `*_grid_to_json` mapping cannot change a key, a value or a null.
    #[test]
    fn grid_json_matches_the_golden_digests() {
        let actual = golden_lines();
        if std::env::var_os("GRID_GOLDEN_PRINT").is_some() {
            for line in &actual {
                println!("GOLDEN {line}");
            }
        }
        assert_eq!(actual.join("\n"), GOLDEN_GRID_DIGESTS.trim());
    }

    // #1008: the AV1 qp_grid lines were re-recorded for 4x4 cells (64x64 before); no other
    // line changed.
    const GOLDEN_GRID_DIGESTS: &str = "\
av1_test/0/qp_grid 1914fb3a33e724fa 14480
av1_test/0/mv_grid 3bea8643d6bdfb28 1915
av1_test/0/partition_grid b267b656243031ec 82207
av1_test/0/prediction_mode_grid fb545073114b7802 721
av1_test/0/transform_grid eef6ee7e1e9b4312 701
av1_test/0/energy_grid d2d0190d87cc3b0a 196
av1_test/0/bit_grid 8858286e27d7be0d 840
av1_test/2/qp_grid aed735fee045eedc 19282
av1_test/2/mv_grid 834b11cabedb87e0 1555
av1_test/2/partition_grid 0a5ec56aa224b30e 4224
av1_test/2/prediction_mode_grid 60ba79d7fed1b488 985
av1_test/2/transform_grid 518d688b481b19c7 701
av1_test/2/energy_grid 5fd438ed094c0f1b 144
av1_test/2/bit_grid f2b70227892ec605 892
av1_test/5/qp_grid 8e23b1323032439c 19282
av1_test/5/mv_grid 834b11cabedb87e0 1555
av1_test/5/partition_grid 856e884941212b87 8176
av1_test/5/prediction_mode_grid 26d588b4d66e7f31 997
av1_test/5/transform_grid 4a148be7caa37491 701
av1_test/5/energy_grid 5fd438ed094c0f1b 144
av1_test/5/bit_grid 58b9154fc7e3c2fe 890
av1_test/65/qp_grid f869c0c37708809e 14480
av1_test/65/mv_grid 038f4eadfca3c0c2 1555
av1_test/65/partition_grid 6e8dedde7d50c9d9 12104
av1_test/65/prediction_mode_grid e0f1f9e13ef73628 996
av1_test/65/transform_grid 6235adc7bbc9502f 701
av1_test/65/energy_grid 1100701bf1713092 149
av1_test/65/bit_grid 195ff0416c1935d6 885
tiles5/0/qp_grid 1e54f4c2b793be79 17425
tiles5/0/mv_grid 3bea8643d6bdfb28 1915
tiles5/0/partition_grid 37f922fbec5f24b4 14667
tiles5/0/prediction_mode_grid 73c3f1b32184339c 737
tiles5/0/transform_grid dc5ef83c031fe0ef 701
tiles5/0/energy_grid 92db6f305c3fe023 236
tiles5/0/bit_grid 19fe79e0d0b7fd1d 851
tiles5/1/qp_grid bfe626706e23b298 19282
tiles5/1/mv_grid 47ab41f77c437fb0 1564
tiles5/1/partition_grid b1d8bf0495012c8d 16945
tiles5/1/prediction_mode_grid 4851bfded57f2618 995
tiles5/1/transform_grid cf621fe8a356ab97 701
tiles5/1/energy_grid bce3a8d094229aa3 149
tiles5/1/bit_grid 00b7b0afd3d2057a 883
testsrc2/0/qp_grid 5eb46c9430cb85b5 14480
testsrc2/0/mv_grid cf84f9c0ddc83a66 1915
testsrc2/0/partition_grid a41690d1adda1524 24940
testsrc2/0/prediction_mode_grid b30971900b13fed0 819
testsrc2/0/transform_grid bb6e94c5297ec48a 701
testsrc2/0/energy_grid aaff38166157be33 166
testsrc2/0/bit_grid 0f025f47769db746 865
testsrc2/1/qp_grid 0f55fd91f34f931a 14480
testsrc2/1/mv_grid 8b808d8e4c099d26 1548
testsrc2/1/partition_grid 8de544f30426c523 18250
testsrc2/1/prediction_mode_grid e12063efa542ce67 993
testsrc2/1/transform_grid 9318a8f440854197 701
testsrc2/1/energy_grid 2c3591cf2c621b7b 147
testsrc2/1/bit_grid adbeccc81e349ef5 876
globalmotion/0/qp_grid 189bed8c26c6c751 19088
globalmotion/0/mv_grid 65270ff315cb1061 2815
globalmotion/0/partition_grid b680968e6da32ea7 37040
globalmotion/0/prediction_mode_grid a973688a60bff05b 906
globalmotion/0/transform_grid 8ce84ac38cca22bd 893
globalmotion/0/energy_grid 56f44fb6e8863061 208
globalmotion/0/bit_grid add4d302e750b5ad 1260
globalmotion/1/qp_grid 7c55caa957d62a7b 25426
globalmotion/1/mv_grid 0ff9d2719157564b 2461
globalmotion/1/partition_grid ca2bd7e1237b836d 31550
globalmotion/1/prediction_mode_grid 1b255b74a9c4e378 1277
globalmotion/1/transform_grid db9249ddb22a7836 893
globalmotion/1/energy_grid bb65f601e950ab90 189
globalmotion/1/bit_grid 56874dbb3774fecb 1265
globalmotion/2/qp_grid 7c55caa957d62a7b 25426
globalmotion/2/mv_grid 11210f35e9b1c177 2316
globalmotion/2/partition_grid 7418c9af77993b48 26607
globalmotion/2/prediction_mode_grid 07ed680672cb16e0 1284
globalmotion/2/transform_grid c58cf523195a63f5 893
globalmotion/2/energy_grid 5a7bad9a6f6ac129 195
globalmotion/2/bit_grid d5915201b123675a 1265";

    #[test]
    fn get_frame_analysis_returns_real_dimensions_not_the_1920x1080_scaffold() {
        let result = get_frame_analysis(AV1_IVF_FIXTURE, 0).unwrap();
        // Ground truth: the same fixture's real resolution, independently pinned in
        // decode_bridge's own test (frame_zero_matches_cli_ground_truth...).
        assert_eq!(result["width"], 320);
        assert_eq!(result["height"], 240);
    }

    #[test]
    fn get_frame_analysis_non_first_frame_still_gets_real_dimensions() {
        // Proves the sequence-header-prepend logic actually works -- frame 5's own IVF chunk
        // almost certainly does NOT repeat the sequence header, so if this came back as the
        // 1920x1080 default scaffold instead of the fixture's real 320x240, the prepend is broken.
        let result = get_frame_analysis(AV1_IVF_FIXTURE, 5).unwrap();
        assert_eq!(result["width"], 320);
        assert_eq!(result["height"], 240);
    }

    #[test]
    fn get_frame_analysis_qp_grid_has_real_block_dimensions() {
        let result = get_frame_analysis(AV1_IVF_FIXTURE, 0).unwrap();
        let qp_grid = &result["qp_grid"];
        assert!(qp_grid["grid_w"].as_u64().unwrap() > 0);
        assert!(qp_grid["grid_h"].as_u64().unwrap() > 0);
        let qp = qp_grid["qp"].as_array().unwrap();
        assert_eq!(
            qp.len() as u64,
            qp_grid["grid_w"].as_u64().unwrap() * qp_grid["grid_h"].as_u64().unwrap()
        );
    }

    /// #998: the QP map carries each block's `get_qindex(0, segment_id)` (spec 7.12.2), not the
    /// frame's `base_q_idx` (15 on this key frame). #1008: a cell per 4x4 pixels, so every
    /// segment's qindex shows (dav1d: 2, 5, 9, 13, 15, 18, 22, 26 for segments 0..7), not only
    /// the first block of each 64x64 cell (26, 18, 2, 2).
    #[test]
    fn get_frame_analysis_qp_grid_carries_the_segment_qindex_of_the_blocks() {
        let clip = include_bytes!("../../../test_data/av1_aomenc_segmentation_palette.ivf");
        let result = get_frame_analysis(clip, 0).unwrap();
        let qp_grid = &result["qp_grid"];
        assert_eq!(
            [
                &qp_grid["grid_w"],
                &qp_grid["grid_h"],
                &qp_grid["block_w"],
                &qp_grid["block_h"]
            ],
            [&json!(32), &json!(32), &json!(4), &json!(4)]
        );
        let mut seen: Vec<i64> = qp_grid["qp"]
            .as_array()
            .unwrap()
            .iter()
            .map(|q| q.as_i64().unwrap())
            .collect();
        assert_eq!(
            (seen[0], seen[16]),
            (26, 18),
            "dav1d's (0, 0) and (64, 0) blocks"
        );
        seen.sort_unstable();
        seen.dedup();
        assert_eq!(seen, [2, 5, 9, 13, 15, 18, 22, 26]);
        assert_eq!(
            (qp_grid["qp_min"].as_i64(), qp_grid["qp_max"].as_i64()),
            (Some(2), Some(26))
        );
    }

    #[test]
    fn get_frame_analysis_partition_grid_has_real_leaf_blocks() {
        let result = get_frame_analysis(AV1_IVF_FIXTURE, 0).unwrap();
        let blocks = result["partition_grid"]["blocks"].as_array().unwrap();
        assert!(!blocks.is_empty(), "expected real partition leaf blocks");
        // partition must be a small numeric code (0-9 per PartitionType), never a string --
        // pins the enum-as-u8 mapping, not the default Serialize-as-name-string behavior.
        let first_partition = blocks[0]["partition"].as_u64().unwrap();
        assert!(first_partition <= 9);
    }

    /// #762: `partition`/`depth` are the parsed partition tree, not the prediction mode and 0.
    /// Ground truth from dav1d's `decode_b(bl, bs, bp)` on this frame (see the av1-codec
    /// `partition_grid_test`'s `DAV1D_LEAVES`): its first block is the 8x16 left half of a
    /// `VERT_B` 16x16 node (`bl = 3` on a 128x128 superblock), and the frame has 1035 blocks,
    /// 360 of them the 4x4 quadrants of an 8x8 split.
    #[test]
    fn get_frame_analysis_partition_grid_carries_the_parsed_partition_tree() {
        let result = get_frame_analysis(AV1_IVF_FIXTURE, 0).unwrap();
        let blocks = result["partition_grid"]["blocks"].as_array().unwrap();
        let first = &blocks[0];
        assert_eq!(
            [&first["x"], &first["y"], &first["width"], &first["height"]],
            [0, 0, 8, 16]
        );
        assert_eq!(first["partition"], 7, "VERT_B");
        assert_eq!(first["depth"], 3);

        let mut per_partition = [0usize; 10];
        let mut depths = std::collections::BTreeSet::new();
        for b in blocks {
            per_partition[b["partition"].as_u64().unwrap() as usize] += 1;
            depths.insert(b["depth"].as_u64().unwrap());
        }
        assert_eq!(blocks.len(), 1035);
        assert_eq!(per_partition[3], 360, "4x4 blocks of 8x8 splits");
        assert_eq!(depths.into_iter().collect::<Vec<_>>(), vec![1, 2, 3, 4]);
    }

    #[test]
    fn get_frame_analysis_prediction_modes_are_numeric_not_strings() {
        let result = get_frame_analysis(AV1_IVF_FIXTURE, 0).unwrap();
        let modes = result["prediction_mode_grid"]["modes"].as_array().unwrap();
        assert!(!modes.is_empty());
        // At least one real (non-null) mode should exist and be a number in the documented
        // 0-12 (intra) or 64-68 (inter) ranges.
        let real_mode = modes.iter().find_map(|m| m.as_u64());
        assert!(
            real_mode.is_some_and(|m| m <= 12 || (64..=68).contains(&m)),
            "expected a real prediction mode value, got {modes:?}"
        );
    }

    #[test]
    fn prediction_mode_to_wire_maps_all_8_compound_modes_to_the_shared_bucket() {
        use bitvue_av1_codec::tile::PredictionMode;
        let compound_modes = [
            PredictionMode::NearestNearestMv,
            PredictionMode::NearNearMv,
            PredictionMode::NearestNewMv,
            PredictionMode::NewNearestMv,
            PredictionMode::NearNewMv,
            PredictionMode::NewNearMv,
            PredictionMode::GlobalGlobalMv,
            PredictionMode::NewNewMv,
        ];
        for mode in compound_modes {
            assert_eq!(
                prediction_mode_to_wire(mode),
                69,
                "{mode:?} should map to the frontend's shared 'Compound modes' wire value"
            );
        }
    }

    #[test]
    fn get_frame_analysis_out_of_range_frame_index_is_a_real_error() {
        let result = get_frame_analysis(AV1_IVF_FIXTURE, 999_999);
        assert!(result.is_err());
    }

    /// Decodes a `get_frame_analysis_command` two-frame response into (Control `Response`, raw
    /// qp_grid.qp bytes), asserting the frame kinds/count along the way -- shared by every test
    /// below instead of repeating the FrameKind/index bookkeeping in each one.
    fn decode_frame_analysis_response(
        frames: Vec<(bitvue_protocol::FrameKind, Vec<u8>)>,
    ) -> (Response, Vec<u8>) {
        assert_eq!(
            frames.len(),
            2,
            "expected Control metadata + Data qp bytes, got {frames:?}"
        );
        assert_eq!(frames[0].0, bitvue_protocol::FrameKind::Control);
        assert_eq!(frames[1].0, bitvue_protocol::FrameKind::Data);
        let response: Response = serde_json::from_slice(&frames[0].1).unwrap();
        (response, frames[1].1.clone())
    }

    #[test]
    fn get_frame_analysis_end_to_end_returns_real_grids() {
        let core = Core::new();
        let _fixture = open_real_fixture(&core, "A");

        let frames = get_frame_analysis_command(
            &core,
            &Request {
                id: 220,
                method: "get_frame_analysis".to_string(),
                params: serde_json::json!({"frame_index": 0}),
            },
        );
        let (response, qp_bytes) = decode_frame_analysis_response(frames);
        assert!(response.ok, "expected ok response, got {response:?}");
        let result = response.result.unwrap();
        assert_eq!(result["frame_index"], 0);
        assert_eq!(result["width"], 320);
        assert_eq!(result["height"], 240);
        // qp_grid.qp itself moved to the Data frame (see this command's doc) -- Control still
        // carries the grid dimensions.
        assert!(result["qp_grid"]["grid_w"].as_u64().unwrap() > 0);
        assert!(result["qp_grid"]["grid_h"].as_u64().unwrap() > 0);
        assert!(!qp_bytes.is_empty());
        assert_eq!(qp_bytes.len() % 2, 0, "qp values are 2 bytes (i16) each");
        assert!(!result["partition_grid"]["blocks"]
            .as_array()
            .unwrap()
            .is_empty());
        let energy = result["energy_grid"]["energy_bpp"].as_array().unwrap();
        assert!(!energy.is_empty());
        // One i16 per QP cell; the QP grid has 4x4 cells (#1008), the energy grid 64x64 ones.
        let qp_grid = &result["qp_grid"];
        assert_eq!(
            (qp_grid["block_w"].as_u64(), qp_grid["block_h"].as_u64()),
            (Some(4), Some(4))
        );
        assert_eq!(
            qp_bytes.len() / 2,
            (qp_grid["grid_w"].as_u64().unwrap() * qp_grid["grid_h"].as_u64().unwrap()) as usize
        );
        assert_eq!((qp_bytes.len() / 2) as u64, (320 / 4) * (240 / 4));
        assert_eq!(
            energy.len() as u64,
            320_u64.div_ceil(64) * 240_u64.div_ceil(64)
        );
    }

    #[test]
    fn get_frame_analysis_qp_bytes_exactly_match_the_pre_wire_qp_array() {
        // Independent-oracle check for the wire encoding step specifically: get_frame_analysis
        // (the pure function, unchanged by the qp_bytes split) still returns the full `qp` array
        // in its JSON `Value` -- decode qp_bytes back to i16 and assert every value matches it
        // exactly, not just that the byte count is plausible (the other end-to-end test above
        // only checks length/parity). Catches encode-order bugs (e.g. column-major vs row-major)
        // and truncation/overflow that a length-only check would miss.
        let core = Core::new();
        let _fixture = open_real_fixture(&core, "A");

        let ground_truth = get_frame_analysis(crate::test_support::AV1_IVF_FIXTURE, 0)
            .expect("pure function should succeed for a real fixture frame");
        let expected_qp: Vec<i64> = ground_truth["qp_grid"]["qp"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_i64().unwrap())
            .collect();
        assert!(!expected_qp.is_empty());

        let frames = get_frame_analysis_command(
            &core,
            &Request {
                id: 223,
                method: "get_frame_analysis".to_string(),
                params: serde_json::json!({"frame_index": 0}),
            },
        );
        let (_response, qp_bytes) = decode_frame_analysis_response(frames);
        let decoded_qp: Vec<i64> = qp_bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| i16::from_le_bytes(*c) as i64)
            .collect();

        assert_eq!(
            decoded_qp, expected_qp,
            "qp_bytes should decode to exactly the same values get_frame_analysis's own JSON \
             qp array has, in the same order"
        );
    }

    #[test]
    fn get_frame_analysis_energy_grid_reflects_real_residual_data() {
        // Not the QP-only proxy this replaced: an all-zero energy grid would mean the fallback
        // (no-tile-data/parse-failure) path was hit instead of real per-CU residual magnitude.
        let core = Core::new();
        let _fixture = open_real_fixture(&core, "A");

        let frames = get_frame_analysis_command(
            &core,
            &Request {
                id: 222,
                method: "get_frame_analysis".to_string(),
                params: serde_json::json!({"frame_index": 0}),
            },
        );
        let (response, _qp_bytes) = decode_frame_analysis_response(frames);
        assert!(response.ok, "expected ok response, got {response:?}");
        let result = response.result.unwrap();
        let energy = result["energy_grid"]["energy_bpp"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_f64().unwrap())
            .collect::<Vec<_>>();
        assert!(
            energy.iter().any(|&v| v > 0.0),
            "expected at least one block with real residual energy on a real I-frame, got all zeros: {energy:?}"
        );
    }

    #[test]
    fn get_frame_analysis_bit_grid_carries_measured_bits_per_pixel() {
        let core = Core::new();
        let _fixture = open_real_fixture(&core, "A");
        let frames = get_frame_analysis_command(
            &core,
            &Request {
                id: 223,
                method: "get_frame_analysis".to_string(),
                params: serde_json::json!({"frame_index": 0}),
            },
        );
        let (response, _qp_bytes) = decode_frame_analysis_response(frames);
        let result = response.result.unwrap();
        let grid = &result["bit_grid"];
        let cells = (grid["grid_w"].as_u64().unwrap() * grid["grid_h"].as_u64().unwrap()) as usize;
        let bpp: Vec<f64> = grid["bits_per_pixel"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_f64().unwrap())
            .collect();
        let spb = grid["symbols_per_bit"].as_array().unwrap();
        assert_eq!(bpp.len(), cells);
        assert_eq!(spb.len(), cells);
        assert!(
            bpp.iter().any(|&v| v > 0.0),
            "a real key frame spends bits somewhere"
        );
    }

    #[test]
    fn get_frame_analysis_out_of_range_frame_index_is_a_wire_error() {
        let core = Core::new();
        let _fixture = open_real_fixture(&core, "A");

        let frames = get_frame_analysis_command(
            &core,
            &Request {
                id: 221,
                method: "get_frame_analysis".to_string(),
                params: serde_json::json!({"frame_index": 999_999}),
            },
        );
        assert_eq!(
            frames.len(),
            1,
            "error path is Control-only, got {frames:?}"
        );
        let response: Response = serde_json::from_slice(&frames[0].1).unwrap();
        assert!(!response.ok);
        assert_eq!(response.error.unwrap().code, WireErrorCode::FrameNotFound);
    }

    #[test]
    fn get_frame_analysis_stream_not_open_returns_not_found() {
        let core = Core::new();
        let frames = get_frame_analysis_command(
            &core,
            &Request {
                id: 222,
                method: "get_frame_analysis".to_string(),
                params: serde_json::json!({"frame_index": 0}),
            },
        );
        assert_eq!(
            frames.len(),
            1,
            "error path is Control-only, got {frames:?}"
        );
        let response: Response = serde_json::from_slice(&frames[0].1).unwrap();
        assert!(!response.ok);
        assert_eq!(response.error.unwrap().code, WireErrorCode::NotFound);
    }

    /// Clips with a shape the golden set lacks: sizes that are not a multiple of 64, superres,
    /// palette + intra block copy, lossless, and two other encoders.
    fn invariant_inputs() -> Vec<(&'static str, &'static [u8])> {
        vec![
            ("av1_test", AV1_IVF_FIXTURE),
            (
                "194x72",
                include_bytes!("../../../test_data/av1_aomenc_194x72.ivf"),
            ),
            (
                "114x136",
                include_bytes!("../../../test_data/av1_aomenc_114x136_palette.ivf"),
            ),
            (
                "superres",
                include_bytes!("../../../test_data/av1_aomenc_superres.ivf"),
            ),
            (
                "intrabc",
                include_bytes!("../../../test_data/av1_aomenc_intrabc_glyphs.ivf"),
            ),
            (
                "lossless",
                include_bytes!("../../../test_data/av1_aomenc_lossless_testsrc2.ivf"),
            ),
            (
                "rav1e",
                include_bytes!("../../../test_data/av1_rav1e_testsrc2.ivf"),
            ),
            (
                "svt",
                include_bytes!("../../../test_data/av1_svtav1_testsrc2.ivf"),
            ),
        ]
    }

    fn u(v: &Value) -> u64 {
        v.as_u64().unwrap_or_else(|| panic!("not a u64: {v}"))
    }

    /// The values `prediction_mode_to_wire` can produce (an exhaustive match: a new
    /// `PredictionMode` variant does not compile until it is placed here).
    fn wire_values() -> Vec<u8> {
        let mut values: Vec<u8> = ALL_PREDICTION_MODES
            .iter()
            .map(|&m| prediction_mode_to_wire(m))
            .collect();
        values.sort_unstable();
        values.dedup();
        values
    }

    /// Every `PredictionMode` with the AV1 spec's `y_mode` number for the intra ones (spec
    /// 6.10.22 "intra_frame_y_mode": DC_PRED 0 .. PAETH_PRED 12), and the wire value the frontend
    /// reserves for the inter ones (`colors.ts`: 64 NEWMV, 65 NEARESTMV, 66 NEARMV, 68 GLOBALMV,
    /// 69 every compound mode).
    fn expected_wire(mode: PredictionMode) -> u8 {
        use PredictionMode::*;
        match mode {
            DcPred => 0,
            VPred => 1,
            HPred => 2,
            D45Pred => 3,
            D135Pred => 4,
            D113Pred => 5,
            D157Pred => 6,
            D203Pred => 7,
            D67Pred => 8,
            SmoothPred => 9,
            SmoothVPred => 10,
            SmoothHPred => 11,
            PaethPred => 12,
            NewMv => 64,
            NearestMv => 65,
            NearMv => 66,
            GlobalMv => 68,
            NearestNearestMv | NearNearMv | NearestNewMv | NewNearestMv | NearNewMv | NewNearMv
            | GlobalGlobalMv | NewNewMv => 69,
        }
    }

    const ALL_PREDICTION_MODES: [PredictionMode; 25] = {
        use PredictionMode::*;
        [
            DcPred,
            VPred,
            HPred,
            D45Pred,
            D135Pred,
            D113Pred,
            D157Pred,
            D203Pred,
            D67Pred,
            SmoothPred,
            SmoothVPred,
            SmoothHPred,
            PaethPred,
            NewMv,
            NearestMv,
            NearMv,
            GlobalMv,
            NearestNearestMv,
            NearNearMv,
            NearestNewMv,
            NewNearestMv,
            NearNewMv,
            NewNearMv,
            GlobalGlobalMv,
            NewNewMv,
        ]
    };

    /// Exhaustive over `PredictionMode` against an independent table: intra modes carry the
    /// spec's own number, single-reference inter modes their own 64+ code, compound modes share
    /// 69, and no two non-compound modes share a code.
    #[test]
    fn prediction_mode_to_wire_matches_the_spec_numbering_for_every_mode() {
        for mode in ALL_PREDICTION_MODES {
            assert_eq!(
                prediction_mode_to_wire(mode),
                expected_wire(mode),
                "{mode:?}"
            );
        }
        assert_eq!(
            wire_values(),
            (0..=12).chain([64, 65, 66, 68, 69]).collect::<Vec<u8>>()
        );
    }

    /// The numeric keys of `export const {name}: Record<number, string> = { ... };` in a TS file.
    fn ts_record_keys(source: &str, name: &str) -> Vec<u64> {
        let start = source
            .find(&format!("export const {name}: Record<number, string> = {{"))
            .unwrap_or_else(|| panic!("{name} not found"));
        let body = &source[start..];
        let body = &body[body.find('{').unwrap() + 1..body.find("};").unwrap()];
        body.lines()
            .filter_map(|line| line.trim().split_once(':'))
            .filter_map(|(key, _)| key.trim().parse().ok())
            .collect()
    }

    /// `key: "value"` entries of `export const {name}: Record<number, string> = { ... };`.
    fn ts_record(source: &str, name: &str) -> Vec<(u64, String)> {
        let start = source
            .find(&format!("export const {name}: Record<number, string> = {{"))
            .unwrap_or_else(|| panic!("{name} not found"));
        let body = &source[start..];
        let body = &body[body.find('{').unwrap() + 1..body.find("};").unwrap()];
        body.lines()
            .map(|line| line.split("//").next().unwrap().trim())
            .filter_map(|line| line.trim_end_matches(',').split_once(':'))
            .map(|(k, v)| {
                (
                    k.trim().parse().unwrap(),
                    v.trim().trim_matches('"').to_string(),
                )
            })
            .collect()
    }

    /// The AV1 spec name of an intra `PredictionMode` without `_PRED`, built from its Rust name:
    /// `SmoothVPred` -> `SMOOTH_V`, `D67Pred` -> `D67`, `DcPred` -> `DC`.
    fn spec_intra_name(mode: PredictionMode) -> String {
        let debug = format!("{mode:?}");
        let stem = debug.strip_suffix("Pred").unwrap();
        let mut out = String::new();
        for (i, c) in stem.chars().enumerate() {
            if i > 0 && c.is_ascii_uppercase() {
                out.push('_');
            }
            out.push(c.to_ascii_uppercase());
        }
        out
    }

    /// `AV1_PREDICTION_MODE_NAMES` (colors.ts) names each wire code after the `PredictionMode`
    /// that produces it, with exactly the codes the sidecar can send plus 13 (UV_CFL_PRED, the
    /// spec's chroma-only mode). Regression for #763: the frontend table had no D67, so every
    /// intra name from 8 on was one mode off.
    #[test]
    fn prediction_mode_names_match_the_rust_enum() {
        let names = ts_record(COLORS_TS, "AV1_PREDICTION_MODE_NAMES");
        let name_of = |code: u8| {
            names
                .iter()
                .find(|(k, _)| *k == u64::from(code))
                .map(|(_, v)| v.as_str())
                .unwrap_or_else(|| panic!("no name for wire code {code}"))
        };
        for mode in ALL_PREDICTION_MODES {
            let code = prediction_mode_to_wire(mode);
            let expected = if code <= 12 {
                spec_intra_name(mode)
            } else if mode.is_compound() {
                "Compound".to_string()
            } else {
                format!("{mode:?}").to_ascii_uppercase()
            };
            assert_eq!(name_of(code), expected, "{mode:?} (wire {code})");
        }
        assert_eq!(name_of(13), "UV_CFL");
        let mut expected_codes: Vec<u64> = wire_values().into_iter().map(u64::from).collect();
        expected_codes.push(13);
        expected_codes.sort_unstable();
        let mut codes: Vec<u64> = names.iter().map(|(k, _)| *k).collect();
        codes.sort_unstable();
        assert_eq!(codes, expected_codes);
        // Spot checks independent of `spec_intra_name`.
        assert_eq!(name_of(7), "D203");
        assert_eq!(name_of(8), "D67");
        assert_eq!(name_of(9), "SMOOTH");
        assert_eq!(name_of(10), "SMOOTH_V");
        assert_eq!(name_of(12), "PAETH");
    }

    /// `Name = N` members of `export enum {name} { ... }` in a TS file.
    fn ts_enum(source: &str, name: &str) -> Vec<(String, u64)> {
        let start = source
            .find(&format!("export enum {name} {{"))
            .unwrap_or_else(|| panic!("enum {name} not found"));
        let body = &source[start..];
        let body = &body[body.find('{').unwrap() + 1..body.find('}').unwrap()];
        body.lines()
            .map(|line| line.split("//").next().unwrap().trim())
            .filter_map(|line| line.trim_end_matches(',').split_once('='))
            .map(|(k, v)| (k.trim().to_string(), v.trim().parse().unwrap()))
            .collect()
    }

    /// Field names of `export interface {name} { ... }` (optional ones marked with `?`).
    fn ts_fields(source: &str, name: &str) -> Vec<String> {
        let start = source
            .find(&format!("export interface {name} {{"))
            .unwrap_or_else(|| panic!("interface {name} not found"));
        let body = &source[start..];
        let body = &body[body.find('{').unwrap() + 1..body.find("\n}").unwrap()];
        body.lines()
            .map(|line| line.split("//").next().unwrap().trim())
            .filter(|line| !line.starts_with('*') && !line.starts_with("/*"))
            .filter_map(|line| line.split_once(':').map(|(k, _)| k.trim().to_string()))
            .filter(|k| !k.is_empty())
            .collect()
    }

    const VIDEO_TS: &str = include_str!("../../../frontend/types/video.ts");
    const COLORS_TS: &str =
        include_str!("../../../frontend/components/panels/OverlayRenderer/utils/colors.ts");

    /// Every wire code the sidecar can send has a colour in the frontend's palette, and every
    /// transform size has a colour too.
    #[test]
    fn every_wire_code_has_a_frontend_colour() {
        let colours = ts_record_keys(COLORS_TS, "PREDICTION_MODE_COLORS");
        for value in wire_values() {
            assert!(colours.contains(&u64::from(value)), "no colour for {value}");
        }
        let tx_colours = ts_record_keys(COLORS_TS, "TX_SIZE_COLORS");
        use bitvue_av1_codec::tile::TxSize;
        for tx in [
            TxSize::Tx4x4,
            TxSize::Tx8x8,
            TxSize::Tx16x16,
            TxSize::Tx32x32,
            TxSize::Tx64x64,
        ] {
            assert!(tx_colours.contains(&u64::from(tx as u8)), "{tx:?}");
        }
    }

    /// The numeric enums the frontend decodes (`PartitionType`, `BlockMode`) have the same
    /// name -> number table as the Rust enums whose discriminants go on the wire.
    #[test]
    fn partition_and_block_mode_numbers_match_the_frontend_enums() {
        use bitvue_engine::mv_overlay::BlockMode;
        use bitvue_engine::partition_grid::PartitionType;
        let rust_partitions: Vec<(String, u64)> = [
            PartitionType::None,
            PartitionType::Horz,
            PartitionType::Vert,
            PartitionType::Split,
            PartitionType::HorzA,
            PartitionType::HorzB,
            PartitionType::VertA,
            PartitionType::VertB,
            PartitionType::Horz4,
            PartitionType::Vert4,
        ]
        .iter()
        .map(|p| (format!("{p:?}"), *p as u64))
        .collect();
        assert_eq!(ts_enum(VIDEO_TS, "PartitionType"), rust_partitions);
        let rust_modes: Vec<(String, u64)> = [
            BlockMode::None,
            BlockMode::Inter,
            BlockMode::Intra,
            BlockMode::Skip,
            BlockMode::IntraBc,
            BlockMode::Compound,
        ]
        .iter()
        .map(|m| (format!("{m:?}"), *m as u64))
        .collect();
        assert_eq!(ts_enum(VIDEO_TS, "BlockMode"), rust_modes);
    }

    pub(crate) fn keys(v: &Value) -> Vec<String> {
        let mut keys: Vec<String> = v.as_object().unwrap().keys().cloned().collect();
        keys.sort();
        keys
    }

    pub(crate) fn sorted_fields(name: &str) -> Vec<String> {
        let mut fields: Vec<String> = ts_fields(VIDEO_TS, name)
            .into_iter()
            .map(|f| f.trim_end_matches('?').to_string())
            .collect();
        fields.sort();
        fields
    }

    /// Each grid object has exactly the fields of the frontend interface it is decoded as, and
    /// the top-level keys are all `FrameAnalysisData` fields (the H.264-only keys stay absent).
    #[test]
    fn every_grid_has_exactly_the_frontends_fields() {
        let result = get_frame_analysis(AV1_IVF_FIXTURE, 2).unwrap();
        for (key, interface) in [
            ("qp_grid", "QPGrid"),
            ("energy_grid", "EnergyGrid"),
            ("bit_grid", "BitGrid"),
            ("mv_grid", "MVGrid"),
            ("partition_grid", "PartitionGrid"),
            ("prediction_mode_grid", "PredictionModeGrid"),
            ("transform_grid", "TransformGrid"),
        ] {
            let mut expected = sorted_fields(interface);
            // `QPGrid.missing` is sent by H.264 only (its marker is not AV1's -1); see
            // `avc_analysis`'s tests.
            expected.retain(|f| !(key == "qp_grid" && f == "missing"));
            assert_eq!(keys(&result[key]), expected, "{key}");
        }
        assert_eq!(
            keys(&result["mv_grid"]["mv_l0"][0]),
            sorted_fields("MotionVectorBlock")
        );
        assert_eq!(
            keys(&result["partition_grid"]["blocks"][0]),
            sorted_fields("PartitionBlock")
        );
        let mut top = sorted_fields("FrameAnalysisData");
        // The H.264-only keys stay absent for AV1.
        top.retain(|f| {
            ![
                "mb_type_grid",
                "ref_idx_grid",
                "decode_outcome",
                "fields",
                "field",
            ]
            .contains(&f.as_str())
        });
        assert_eq!(keys(&result), top);
    }

    /// Structural invariants of every grid on every packet of clips of many shapes: per-cell
    /// arrays have `grid_w * grid_h` entries, the grid covers the coded frame with no spare
    /// row/column, enum codes are in their wire ranges, QP lies in `[qp_min, qp_max]`, and the
    /// partition leaves tile the coded frame exactly once.
    #[test]
    fn grids_hold_their_invariants_on_every_packet_of_varied_clips() {
        let modes: Vec<u64> = wire_values().into_iter().map(u64::from).collect();
        for (name, data) in invariant_inputs() {
            let (_hdr, frames) = bitvue_av1_codec::ivf::parse_ivf_frames(data).unwrap();
            let count = frames.len().min(24);
            for index in 0..count {
                let at = format!("{name}/{index}");
                let r = get_frame_analysis(data, index).unwrap();
                assert_eq!(u(&r["frame_index"]), index as u64, "{at}");
                if r["provenance"] == "scaffold" {
                    continue;
                }
                let (fw, fh) = (u(&r["width"]), u(&r["height"]));
                for (key, arrays) in [
                    ("qp_grid", &["qp"][..]),
                    ("energy_grid", &["energy_bpp"][..]),
                    ("bit_grid", &["bits_per_pixel", "symbols_per_bit"][..]),
                    ("mv_grid", &["mv_l0", "mv_l1", "mode"][..]),
                    ("prediction_mode_grid", &["modes"][..]),
                    ("transform_grid", &["tx_sizes"][..]),
                ] {
                    let g = &r[key];
                    let (gw, gh, bw, bh) = (
                        u(&g["grid_w"]),
                        u(&g["grid_h"]),
                        u(&g["block_w"]),
                        u(&g["block_h"]),
                    );
                    let (cw, ch) = match g.get("coded_width") {
                        Some(w) => (u(w), u(&g["coded_height"])),
                        None => (fw, fh),
                    };
                    assert!(bw > 0 && bh > 0, "{at} {key}");
                    assert_eq!((gw, gh), (cw.div_ceil(bw), ch.div_ceil(bh)), "{at} {key}");
                    for array in arrays {
                        assert_eq!(
                            g[*array].as_array().unwrap().len() as u64,
                            gw * gh,
                            "{at} {key}.{array}"
                        );
                    }
                }
                let qp = &r["qp_grid"];
                let (lo, hi) = (
                    qp["qp_min"].as_i64().unwrap(),
                    qp["qp_max"].as_i64().unwrap(),
                );
                for v in qp["qp"].as_array().unwrap() {
                    let v = v.as_i64().unwrap();
                    assert!(
                        v == -1 || (lo..=hi).contains(&v),
                        "{at} qp {v} not in {lo}..={hi}"
                    );
                }
                for m in r["prediction_mode_grid"]["modes"].as_array().unwrap() {
                    assert!(m.is_null() || modes.contains(&u(m)), "{at} mode {m}");
                }
                for t in r["transform_grid"]["tx_sizes"].as_array().unwrap() {
                    assert!(t.is_null() || u(t) <= 4, "{at} tx {t}");
                }
                for m in r["mv_grid"]["mode"].as_array().unwrap() {
                    assert!(u(m) <= 5, "{at} block mode {m}");
                }
                let p = &r["partition_grid"];
                // Blocks exist wherever the mode-info grid does: `MiCols = 2 * ((width + 7) >> 3)`
                // 4x4 units (spec 7.3.1), so up to the width rounded up to 8.
                let (cw, ch) = (
                    u(&p["coded_width"]).div_ceil(8) * 8,
                    u(&p["coded_height"]).div_ceil(8) * 8,
                );
                assert!([64, 128].contains(&u(&p["sb_size"])), "{at}");
                let (cols, rows) = (cw.div_ceil(4) as usize, ch.div_ceil(4) as usize);
                let mut cover = vec![0u8; cols * rows];
                for b in p["blocks"].as_array().unwrap() {
                    assert!(u(&b["partition"]) <= 9, "{at}");
                    let (x, y, w, h) = (u(&b["x"]), u(&b["y"]), u(&b["width"]), u(&b["height"]));
                    assert!(x < cw && y < ch && w > 0 && h > 0, "{at} block {b}");
                    for row in (y / 4)..((y + h).min(ch).div_ceil(4)) {
                        for col in (x / 4)..((x + w).min(cw).div_ceil(4)) {
                            cover[row as usize * cols + col as usize] += 1;
                        }
                    }
                }
                assert!(
                    cover.iter().all(|&c| c == 1),
                    "{at}: partition leaves cover some 4x4 cells {:?} times",
                    cover
                        .iter()
                        .filter(|&&c| c != 1)
                        .collect::<std::collections::BTreeSet<_>>()
                );
            }
        }
    }

    fn analysis_request(id: u32, params: Value) -> Request {
        Request {
            id,
            method: "get_frame_analysis".to_string(),
            params,
        }
    }

    /// The single Control frame of a refused request: (code, message), with the id checked.
    fn refusal(
        frames: Vec<(bitvue_protocol::FrameKind, Vec<u8>)>,
        id: u32,
    ) -> (WireErrorCode, String) {
        assert_eq!(frames.len(), 1, "a refusal is Control-only: {frames:?}");
        assert_eq!(frames[0].0, bitvue_protocol::FrameKind::Control);
        let response: Response = serde_json::from_slice(&frames[0].1).unwrap();
        assert!(!response.ok);
        assert_eq!(response.id, id);
        let error = response.error.unwrap();
        (error.code, error.message)
    }

    /// Boundary values and error classes of the pure function, with their exact messages.
    #[test]
    fn get_frame_analysis_refusals_name_their_cause() {
        let garbage: &[u8] = b"not an ivf";
        let parse_error = bitvue_av1_codec::ivf::parse_ivf_frames(garbage).unwrap_err();
        assert_eq!(
            get_frame_analysis(garbage, 0).unwrap_err(),
            format!("IVF parse error: {parse_error}")
        );
        let header_only = crate::test_support::ivf_of_chunks(&[]);
        assert_eq!(
            get_frame_analysis(&header_only, 0).unwrap_err(),
            "frame_index 0 out of range (stream has 0 frames)"
        );
        let (_hdr, frames) = bitvue_av1_codec::ivf::parse_ivf_frames(AV1_IVF_FIXTURE).unwrap();
        let last = frames.len() - 1;
        assert_eq!(
            get_frame_analysis(AV1_IVF_FIXTURE, last).unwrap()["frame_index"],
            last
        );
        for index in [frames.len(), frames.len() + 1, usize::MAX] {
            assert_eq!(
                get_frame_analysis(AV1_IVF_FIXTURE, index).unwrap_err(),
                format!(
                    "frame_index {index} out of range (stream has {} frames)",
                    frames.len()
                )
            );
        }
    }

    /// A packet that cannot be decoded is answered with its size and `scaffold` and nothing
    /// else: a key frame cut short (real dimensions from its sequence header), and in a stream
    /// with no sequence header at all a temporal delimiter, an empty packet and junk bytes (the
    /// documented 1920x1080 fallback size).
    #[test]
    fn an_undecodable_packet_gets_only_its_size_and_scaffold() {
        let (_hdr, frames) = bitvue_av1_codec::ivf::parse_ivf_frames(AV1_IVF_FIXTURE).unwrap();
        let key = &frames[0].data;
        for (cut, chunk) in [
            ("20 bytes", &key[..20]),
            ("half", &key[..key.len() / 2]),
            ("all but one", &key[..key.len() - 1]),
        ] {
            let ivf = crate::test_support::ivf_of_chunks(&[chunk]);
            assert_eq!(
                get_frame_analysis(&ivf, 0).unwrap(),
                json!({"frame_index": 0, "width": 320, "height": 240, "provenance": "scaffold"}),
                "key frame cut to {cut}"
            );
        }
        for (what, chunk) in [
            ("temporal delimiter", &[0x12u8, 0x00][..]),
            ("empty packet", &[][..]),
            ("junk", &[0xff, 0xff, 0xff][..]),
        ] {
            let ivf = crate::test_support::ivf_of_chunks(&[&[0x12, 0x00], chunk]);
            assert_eq!(
                get_frame_analysis(&ivf, 1).unwrap(),
                json!({"frame_index": 1, "width": 1920, "height": 1080, "provenance": "scaffold"}),
                "{what}"
            );
        }
    }

    /// Through the command, a frame with no grids is still a success: the Control frame carries
    /// the size and provenance only, and the QP Data frame is empty.
    #[test]
    fn the_command_answers_an_undecoded_frame_with_an_empty_qp_frame() {
        let core = Core::new();
        let _fixture = crate::test_support::open_fixture_bytes(
            &core,
            "A",
            &crate::test_support::stream_with_an_undecodable_frame(),
        );
        let (response, qp_bytes) = decode_frame_analysis_response(get_frame_analysis_command(
            &core,
            &analysis_request(31, json!({"frame_index": 1})),
        ));
        assert!(response.ok);
        assert_eq!(response.id, 31);
        assert_eq!(
            response.result.unwrap(),
            json!({"frame_index": 1, "width": 320, "height": 240, "provenance": "scaffold"})
        );
        assert!(qp_bytes.is_empty());
    }

    /// Each failure of the command with its wire code and exact message: params of the wrong
    /// shape (serde's message), stream A not open while B is, an index past the end, and a file
    /// that is not IVF.
    #[test]
    fn the_command_answers_each_failure_with_its_wire_code() {
        let core = Core::new();
        let _fixture = crate::test_support::open_real_fixture(&core, "B");
        for params in [
            json!({}),
            json!(null),
            json!({"frame_index": -1}),
            json!({"frame_index": "0"}),
            json!({"frame_index": 1.5}),
            json!({"frame_index": null}),
        ] {
            let expected = serde_json::from_value::<GetFrameAnalysisParams>(params.clone())
                .err()
                .unwrap()
                .to_string();
            assert_eq!(
                refusal(
                    get_frame_analysis_command(&core, &analysis_request(40, params.clone())),
                    40
                ),
                (WireErrorCode::InvalidData, expected),
                "{params}"
            );
        }
        assert_eq!(
            refusal(
                get_frame_analysis_command(&core, &analysis_request(41, json!({"frame_index": 0}))),
                41
            ),
            (WireErrorCode::NotFound, "stream not open".to_string())
        );

        let _fixture = crate::test_support::open_real_fixture(&core, "A");
        let count = bitvue_av1_codec::ivf::parse_ivf_frames(AV1_IVF_FIXTURE)
            .unwrap()
            .1
            .len();
        assert_eq!(
            refusal(
                get_frame_analysis_command(
                    &core,
                    &analysis_request(42, json!({"frame_index": count}))
                ),
                42
            ),
            (
                WireErrorCode::FrameNotFound,
                format!("frame_index {count} out of range (stream has {count} frames)")
            )
        );

        let not_ivf = Core::new();
        let text =
            b"plain text, long enough to be a file but not an IVF container at all".repeat(4);
        let _fixture = crate::test_support::open_fixture_bytes(&not_ivf, "A", &text);
        let parse_error = bitvue_av1_codec::ivf::parse_ivf_frames(&text).unwrap_err();
        assert_eq!(
            refusal(
                get_frame_analysis_command(
                    &not_ivf,
                    &analysis_request(43, json!({"frame_index": 0}))
                ),
                43
            ),
            (
                WireErrorCode::FrameNotFound,
                format!("IVF parse error: {parse_error}")
            )
        );
    }

    /// Differential across frames: the command's Control result is the pure function's result
    /// with `qp_grid.qp` moved out, and the Data frame is exactly that array as little-endian
    /// `i16`s.
    #[test]
    fn the_command_reply_is_the_pure_result_with_qp_moved_to_the_data_frame() {
        let core = Core::new();
        let _fixture = crate::test_support::open_real_fixture(&core, "A");
        for index in [0usize, 1, 2, 5, 65, 249] {
            let mut expected = get_frame_analysis(AV1_IVF_FIXTURE, index).unwrap();
            let qp: Vec<i16> = expected["qp_grid"]["qp"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| i16::try_from(v.as_i64().unwrap()).unwrap())
                .collect();
            expected["qp_grid"].as_object_mut().unwrap().remove("qp");
            // Through the same text round trip as the reply: serde_json's default float parsing
            // can land one ULP off, which is the test's parser, not the wire.
            let expected: Value =
                serde_json::from_slice(&serde_json::to_vec(&expected).unwrap()).unwrap();

            let (response, qp_bytes) = decode_frame_analysis_response(get_frame_analysis_command(
                &core,
                &analysis_request(50, json!({"frame_index": index})),
            ));
            assert!(response.ok, "{index}");
            let mut result = response.result.unwrap();
            let sent_qp = result["qp_grid"].as_object_mut().unwrap().remove("qp");
            assert!(
                !sent_qp.as_ref().is_some_and(Value::is_array),
                "frame {index}: qp must not also be in the Control frame"
            );
            assert_eq!(result, expected, "frame {index}");
            let expected_bytes: Vec<u8> = qp.iter().flat_map(|v| v.to_le_bytes()).collect();
            assert_eq!(qp_bytes, expected_bytes, "frame {index}");
        }
    }

    /// `grid_json` by equivalence class: without a coded size it adds exactly the four shape
    /// keys, with one it adds the coded width and height too, and the grid's own fields are
    /// merged in unchanged.
    #[test]
    fn grid_json_adds_the_shape_and_only_the_coded_size_it_is_given() {
        let shape = |coded| GridShape {
            grid_w: 3,
            grid_h: 2,
            block_w: 16,
            block_h: 8,
            coded,
        };
        assert_eq!(
            grid_json(shape(None), json!({"cells": [1, 2]})),
            json!({"grid_w": 3, "grid_h": 2, "block_w": 16, "block_h": 8, "cells": [1, 2]})
        );
        assert_eq!(
            grid_json(shape(Some((40, 13))), json!({"cells": []})),
            json!({
                "grid_w": 3, "grid_h": 2, "block_w": 16, "block_h": 8,
                "coded_width": 40, "coded_height": 13, "cells": []
            })
        );
        assert_eq!(
            grid_json(shape(Some((0, u32::MAX))), json!({})),
            json!({
                "grid_w": 3, "grid_h": 2, "block_w": 16, "block_h": 8,
                "coded_width": 0, "coded_height": u32::MAX
            })
        );
    }

    /// The partition mappers carry every block field as is, by hand-built blocks (the AV1
    /// extractor itself only produces depth 0 and no tree type, so the clips cannot pin these).
    #[test]
    fn partition_mapping_carries_every_field_of_a_block() {
        use bitvue_engine::partition_grid::PartitionType;
        let mut grid = PartitionGrid::new(200, 100, 64);
        grid.add_block(PartitionBlock::new(8, 16, 32, 4, PartitionType::Vert4, 3));
        grid.add_block(PartitionBlock::new_vvc(
            0,
            0,
            64,
            64,
            PartitionType::HorzB,
            u8::MAX,
            2,
        ));
        assert_eq!(
            partition_grid_to_json(&grid),
            json!({
                "coded_width": 200,
                "coded_height": 100,
                "sb_size": 64,
                "blocks": [
                    {"x": 8, "y": 16, "width": 32, "height": 4, "partition": 9, "depth": 3,
                     "tree_type": null},
                    {"x": 0, "y": 0, "width": 64, "height": 64, "partition": 5, "depth": 255,
                     "tree_type": 2},
                ],
            })
        );
    }

    proptest::proptest! {
        #![proptest_config(proptest::prelude::ProptestConfig::with_cases(128))]

        /// Random MV and prediction-mode grids map element for element: every vector keeps its
        /// components and position, a missing mode list is `null`, each block mode is its
        /// discriminant, and each prediction mode is `expected_wire` of it (or `null`).
        #[test]
        fn grids_map_element_for_element(
            shape in (0u32..64, 0u32..64, 1u32..129, 1u32..129, 0u32..9000, 0u32..9000),
            mvs in proptest::collection::vec((proptest::num::i32::ANY, proptest::num::i32::ANY), 0..40),
            block_modes in proptest::option::of(proptest::collection::vec(0usize..6, 0..40)),
            modes in proptest::collection::vec(proptest::option::of(0usize..25), 0..40),
        ) {
            use bitvue_engine::mv_overlay::BlockMode;
            let (grid_w, grid_h, block_w, block_h, coded_width, coded_height) = shape;
            const BLOCK_MODES: [BlockMode; 6] = [
                BlockMode::None,
                BlockMode::Inter,
                BlockMode::Intra,
                BlockMode::Skip,
                BlockMode::IntraBc,
                BlockMode::Compound,
            ];
            let vectors: Vec<MotionVector> = mvs
                .iter()
                .map(|&(dx_qpel, dy_qpel)| MotionVector { dx_qpel, dy_qpel })
                .collect();
            let l1: Vec<MotionVector> = vectors.iter().rev().copied().collect();
            let mv = MVGrid {
                coded_width,
                coded_height,
                block_w,
                block_h,
                grid_w,
                grid_h,
                mv_l0: vectors.clone(),
                mv_l1: l1.clone(),
                mode: block_modes.as_ref().map(|m| m.iter().map(|&i| BLOCK_MODES[i]).collect()),
            };
            let json = mv_grid_to_json(&mv);
            let expected_shape = json!({
                "grid_w": grid_w, "grid_h": grid_h, "block_w": block_w, "block_h": block_h,
                "coded_width": coded_width, "coded_height": coded_height,
            });
            for (key, value) in expected_shape.as_object().unwrap() {
                proptest::prop_assert_eq!(&json[key], value);
            }
            for (key, list) in [("mv_l0", &vectors), ("mv_l1", &l1)] {
                let sent: Vec<(i64, i64)> = json[key]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|v| (v["dx_qpel"].as_i64().unwrap(), v["dy_qpel"].as_i64().unwrap()))
                    .collect();
                let want: Vec<(i64, i64)> = list
                    .iter()
                    .map(|v| (i64::from(v.dx_qpel), i64::from(v.dy_qpel)))
                    .collect();
                proptest::prop_assert_eq!(sent, want);
            }
            match &block_modes {
                None => proptest::prop_assert!(json["mode"].is_null()),
                Some(m) => proptest::prop_assert_eq!(&json["mode"], &json!(m)),
            }

            let grid = PredictionModeGrid {
                coded_width,
                coded_height,
                block_w,
                block_h,
                grid_w,
                grid_h,
                modes: modes.iter().map(|m| m.map(|i| ALL_PREDICTION_MODES[i])).collect(),
            };
            let json = prediction_mode_grid_to_json(&grid);
            let want: Vec<Option<u8>> = modes
                .iter()
                .map(|m| m.map(|i| expected_wire(ALL_PREDICTION_MODES[i])))
                .collect();
            proptest::prop_assert_eq!(&json["modes"], &json!(want));
            for (key, value) in expected_shape.as_object().unwrap() {
                proptest::prop_assert_eq!(&json[key], value);
            }
        }
    }
}
