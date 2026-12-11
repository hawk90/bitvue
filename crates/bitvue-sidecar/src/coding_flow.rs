//! `get_coding_flow_analysis` command backing -- encoder/decoder pipeline stage completion and
//! real sequence-header codec features for one frame of stream A, feeding
//! `frontend/components/Player/views/CodingFlowView.tsx`. AV1/IVF only.
//!
//! No new bitstream parsing here -- this reuses `frame_analysis`'s grid extraction (prediction
//! mode / transform / QP grids already tell us how far the analysis pipeline reaches for a given
//! frame) and `av1_features`'s sequence-header lookup (its boolean flags ARE the real codec
//! features, more accurate than the frontend's static per-codec-name table). "Entropy" and
//! "reconstruction" are always reported incomplete: this codebase has no residual/coefficient
//! entropy decode stage (see `bitvue-av1-codec::tile` module doc, `⏳ pending`) and no pixel
//! reconstruction step in the analysis path (the debug-YUV / `get_decoded_frame_yuv` commands
//! decode real pixels via `dav1d`, a separate code path this command doesn't touch).

use bitvue_av1_codec::overlay_extraction::{
    extract_prediction_mode_grid_from_parsed, extract_qp_grid_from_parsed,
    extract_transform_grid_from_parsed, frame_provenance, Provenance,
};
use bitvue_av1_codec::sequence::SequenceHeader;
use serde_json::{json, Value};

/// Ordered to match the frontend's `ENCODER_STAGES`/`CODING_STAGES` (`CodingFlowView.tsx`) --
/// `current_stage` is the last entry in this list whose `completed` came back true.
const STAGE_ORDER: &[(&str, &str)] = &[
    ("input", "Input"),
    ("prediction", "Prediction"),
    ("transform", "Transform"),
    ("quantization", "Quantization"),
    ("entropy", "Entropy Coding"),
    ("reconstruction", "Reconstruction"),
];

/// Human-readable names for whichever `SequenceHeader` tool flags are actually enabled in this
/// stream -- real per-stream data, not the frontend's static per-codec-name guess.
fn codec_features(seq: &SequenceHeader) -> Vec<&'static str> {
    let mut features = Vec::new();
    if seq.enable_cdef {
        features.push("CDEF");
    }
    if seq.enable_restoration {
        features.push("Loop Restoration");
    }
    if seq.film_grain_params_present {
        features.push("Film Grain");
    }
    if seq.enable_superres {
        features.push("Super Resolution");
    }
    if seq.enable_warped_motion {
        features.push("Warped Motion");
    }
    if seq.enable_dual_filter {
        features.push("Dual Filter");
    }
    if seq.enable_jnt_comp {
        features.push("Distance-Weighted Compound");
    }
    if seq.enable_masked_compound {
        features.push("Masked Compound");
    }
    if seq.enable_interintra_compound {
        features.push("Inter-Intra Compound");
    }
    if seq.enable_ref_frame_mvs {
        features.push("Reference Frame MVs");
    }
    if seq.enable_filter_intra {
        features.push("Filter Intra");
    }
    if seq.enable_intra_edge_filter {
        features.push("Intra Edge Filter");
    }
    if seq.use_128x128_superblock {
        features.push("128x128 Superblocks");
    }
    if seq.seq_choose_screen_content_tools || seq.seq_force_screen_content_tools != 0 {
        features.push("Screen Content Tools");
    }
    if seq.enable_order_hint {
        features.push("Order Hint");
    }
    features
}

pub fn get_coding_flow_analysis(data: &[u8], frame_index: usize) -> Result<Value, String> {
    let (_hdr, frames) = bitvue_av1_codec::ivf::parse_ivf_frames(data)
        .map_err(|e| format!("IVF parse error: {e}"))?;
    if frame_index >= frames.len() {
        return Err(format!(
            "frame_index {frame_index} out of range (stream has {} frames)",
            frames.len()
        ));
    }
    let seq = bitvue_av1_codec::overlay_extraction::find_sequence_header(&frames)
        .map(|(_, seq)| seq)
        .ok_or_else(|| "no sequence header found in the first few frames".to_string())?;

    let parsed =
        crate::analysis_session::analyzed_frame(data, frame_index).map_err(|e| e.to_string())?;
    let base_qp = parsed.frame_type.base_qp.unwrap_or(0) as i16;

    // A frame that was never decoded has no grids: none of the decode stages happened.
    let provenance = frame_provenance(&parsed);
    let (prediction_count, transform_count, qp_count) = if provenance == Provenance::Scaffold {
        (0, 0, 0)
    } else {
        let prediction_mode_grid =
            extract_prediction_mode_grid_from_parsed(&parsed).map_err(|e| e.to_string())?;
        let transform_grid =
            extract_transform_grid_from_parsed(&parsed).map_err(|e| e.to_string())?;
        let qp_grid = extract_qp_grid_from_parsed(&parsed, frame_index, base_qp)
            .map_err(|e| e.to_string())?;
        (
            prediction_mode_grid
                .modes
                .iter()
                .filter(|m| m.is_some())
                .count(),
            transform_grid
                .tx_sizes
                .iter()
                .filter(|t| t.is_some())
                .count(),
            qp_grid.qp.len(),
        )
    };

    // (completed, data_size) per stage, same order as STAGE_ORDER.
    let stage_data: [(bool, Option<u64>); 6] = [
        (true, Some(frames[frame_index].data.len() as u64)),
        (prediction_count > 0, Some(prediction_count as u64)),
        (transform_count > 0, Some(transform_count as u64)),
        (qp_count > 0, Some(qp_count as u64)),
        (false, None), // entropy: no coefficient decode stage in this codebase yet
        (false, None), // reconstruction: pixel decode is a separate code path (dav1d), not this one
    ];

    let stages: Vec<Value> = STAGE_ORDER
        .iter()
        .zip(stage_data.iter())
        .map(|((id, label), (completed, data_size))| {
            json!({
                "id": id,
                "label": label,
                "completed": completed,
                "data_size": data_size,
            })
        })
        .collect();

    let current_stage = STAGE_ORDER
        .iter()
        .zip(stage_data.iter())
        .rfind(|(_, (completed, _))| *completed)
        .map(|((id, _), _)| *id)
        .unwrap_or("input");

    Ok(json!({
        "frame_index": frame_index,
        "stages": stages,
        "current_stage": current_stage,
        "codec_features": codec_features(&seq),
        "provenance": provenance.as_str(),
    }))
}

#[derive(serde::Deserialize)]
struct GetCodingFlowAnalysisParams {
    frame_index: usize,
}

/// Encoder/decoder pipeline stage completion + real codec features for one frame of stream A --
/// see this module's doc. Control-only, same reasoning as
/// `frame_analysis::get_frame_analysis_command`.
pub fn get_coding_flow_analysis_command(
    core: &bitvue_engine::Core,
    request: &bitvue_protocol::Request,
) -> bitvue_protocol::Response {
    use bitvue_protocol::{Response, WireError, WireErrorCode};

    let params: GetCodingFlowAnalysisParams = match crate::command_support::parse_params(request) {
        Ok(p) => p,
        Err(response) => return response,
    };

    let byte_cache = match crate::command_support::stream_byte_cache(
        core,
        bitvue_engine::StreamId::A,
        request.id,
    ) {
        Ok(cache) => cache,
        Err(response) => return response,
    };

    let data = match crate::command_support::read_all(&byte_cache, request.id) {
        Ok(bytes) => bytes,
        Err(response) => return response,
    };

    match get_coding_flow_analysis(data, params.frame_index) {
        Ok(value) => Response::success(request.id, value),
        Err(message) => Response::failure(
            request.id,
            WireError {
                code: WireErrorCode::FrameNotFound,
                message,
                offset: None,
            },
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::open_real_fixture;
    use bitvue_engine::Core;
    use bitvue_protocol::{Request, WireErrorCode};

    const AV1_IVF_FIXTURE: &[u8] = include_bytes!("../../../test_data/av1_test.ivf");

    #[test]
    fn get_coding_flow_analysis_reaches_quantization_for_a_real_frame() {
        let result = get_coding_flow_analysis(AV1_IVF_FIXTURE, 0).unwrap();
        assert_eq!(result["frame_index"], 0);
        assert_eq!(result["current_stage"], "quantization");

        let stages = result["stages"].as_array().unwrap();
        assert_eq!(stages.len(), 6);
        let by_id = |id: &str| stages.iter().find(|s| s["id"] == id).unwrap();
        assert_eq!(by_id("input")["completed"], true);
        assert_eq!(by_id("prediction")["completed"], true);
        assert_eq!(by_id("transform")["completed"], true);
        assert_eq!(by_id("quantization")["completed"], true);
        assert_eq!(by_id("entropy")["completed"], false);
        assert!(by_id("entropy")["data_size"].is_null());
        assert_eq!(by_id("reconstruction")["completed"], false);
        assert!(by_id("reconstruction")["data_size"].is_null());
    }

    #[test]
    fn get_coding_flow_analysis_reports_real_sequence_header_features() {
        let result = get_coding_flow_analysis(AV1_IVF_FIXTURE, 0).unwrap();
        let features = result["codec_features"].as_array().unwrap();
        assert!(
            features.iter().any(|f| f == "CDEF"),
            "fixture's sequence header has enable_cdef=true, expected CDEF in {features:?}"
        );
    }

    /// The fixture's real sequence header with every tool flag that `codec_features` reads turned off.
    fn header_with_no_tools() -> SequenceHeader {
        let (_hdr, frames) = bitvue_av1_codec::ivf::parse_ivf_frames(AV1_IVF_FIXTURE).unwrap();
        let (_, mut seq) =
            bitvue_av1_codec::overlay_extraction::find_sequence_header(&frames).unwrap();
        seq.enable_cdef = false;
        seq.enable_restoration = false;
        seq.film_grain_params_present = false;
        seq.enable_superres = false;
        seq.enable_warped_motion = false;
        seq.enable_dual_filter = false;
        seq.enable_jnt_comp = false;
        seq.enable_masked_compound = false;
        seq.enable_interintra_compound = false;
        seq.enable_ref_frame_mvs = false;
        seq.enable_filter_intra = false;
        seq.enable_intra_edge_filter = false;
        seq.use_128x128_superblock = false;
        seq.seq_choose_screen_content_tools = false;
        seq.seq_force_screen_content_tools = 0;
        seq.enable_order_hint = false;
        seq
    }

    #[test]
    fn codec_features_names_each_enabled_tool_and_nothing_else() {
        assert_eq!(codec_features(&header_with_no_tools()), Vec::<&str>::new());

        type Enable = fn(&mut SequenceHeader);
        let one_at_a_time: [(Enable, &str); 17] = [
            (|s| s.enable_cdef = true, "CDEF"),
            (|s| s.enable_restoration = true, "Loop Restoration"),
            (|s| s.film_grain_params_present = true, "Film Grain"),
            (|s| s.enable_superres = true, "Super Resolution"),
            (|s| s.enable_warped_motion = true, "Warped Motion"),
            (|s| s.enable_dual_filter = true, "Dual Filter"),
            (|s| s.enable_jnt_comp = true, "Distance-Weighted Compound"),
            (|s| s.enable_masked_compound = true, "Masked Compound"),
            (
                |s| s.enable_interintra_compound = true,
                "Inter-Intra Compound",
            ),
            (|s| s.enable_ref_frame_mvs = true, "Reference Frame MVs"),
            (|s| s.enable_filter_intra = true, "Filter Intra"),
            (|s| s.enable_intra_edge_filter = true, "Intra Edge Filter"),
            (|s| s.use_128x128_superblock = true, "128x128 Superblocks"),
            // Screen content tools are on when the sequence forces them on (1) or leaves the choice
            // to each frame (choose flag, which the parser records as SELECT = 2).
            (
                |s| s.seq_choose_screen_content_tools = true,
                "Screen Content Tools",
            ),
            (
                |s| s.seq_force_screen_content_tools = 1,
                "Screen Content Tools",
            ),
            (
                |s| s.seq_force_screen_content_tools = 2,
                "Screen Content Tools",
            ),
            (|s| s.enable_order_hint = true, "Order Hint"),
        ];
        for (enable, name) in one_at_a_time {
            let mut seq = header_with_no_tools();
            enable(&mut seq);
            assert_eq!(codec_features(&seq), vec![name]);
        }
    }

    #[test]
    fn codec_features_lists_every_combination_in_table_order() {
        // Exhaustive over the 14 plain flags x choose-screen-content x force-screen-content 0/1/2:
        // the list is exactly the enabled tools, each once, in this fixed order.
        const NAMES: [&str; 15] = [
            "CDEF",
            "Loop Restoration",
            "Film Grain",
            "Super Resolution",
            "Warped Motion",
            "Dual Filter",
            "Distance-Weighted Compound",
            "Masked Compound",
            "Inter-Intra Compound",
            "Reference Frame MVs",
            "Filter Intra",
            "Intra Edge Filter",
            "128x128 Superblocks",
            "Screen Content Tools",
            "Order Hint",
        ];
        let base = header_with_no_tools();
        for bits in 0u32..1 << 15 {
            for force in 0u8..=2 {
                let on = |i: u32| bits >> i & 1 == 1;
                let mut seq = base.clone();
                seq.enable_cdef = on(0);
                seq.enable_restoration = on(1);
                seq.film_grain_params_present = on(2);
                seq.enable_superres = on(3);
                seq.enable_warped_motion = on(4);
                seq.enable_dual_filter = on(5);
                seq.enable_jnt_comp = on(6);
                seq.enable_masked_compound = on(7);
                seq.enable_interintra_compound = on(8);
                seq.enable_ref_frame_mvs = on(9);
                seq.enable_filter_intra = on(10);
                seq.enable_intra_edge_filter = on(11);
                seq.use_128x128_superblock = on(12);
                seq.seq_choose_screen_content_tools = on(13);
                seq.seq_force_screen_content_tools = force;
                seq.enable_order_hint = on(14);
                let want: Vec<&str> = NAMES
                    .iter()
                    .enumerate()
                    .filter(|&(i, _)| match i {
                        13 => on(13) || force != 0,
                        _ => on(i as u32),
                    })
                    .map(|(_, &n)| n)
                    .collect();
                assert_eq!(codec_features(&seq), want, "bits {bits:015b} force {force}");
            }
        }
    }

    #[test]
    fn get_coding_flow_analysis_rejects_input_it_cannot_use() {
        let not_ivf = get_coding_flow_analysis(b"definitely not an IVF file", 0).unwrap_err();
        assert!(not_ivf.starts_with("IVF parse error"), "{not_ivf}");

        let no_frames = get_coding_flow_analysis(&crate::test_support::ivf_of_chunks(&[]), 0);
        assert_eq!(
            no_frames.unwrap_err(),
            "frame_index 0 out of range (stream has 0 frames)"
        );

        let no_header =
            crate::test_support::ivf_of_chunks(&[crate::test_support::SHOW_EXISTING_SLOT_0]);
        assert_eq!(
            get_coding_flow_analysis(&no_header, 0).unwrap_err(),
            "no sequence header found in the first few frames"
        );
    }

    /// Six stages in order, input done, no entropy or reconstruction, current_stage = last done.
    fn assert_stage_invariants(result: &Value, what: &str) {
        let stages = result["stages"].as_array().unwrap();
        let ids: Vec<&str> = stages.iter().map(|s| s["id"].as_str().unwrap()).collect();
        let order: Vec<&str> = STAGE_ORDER.iter().map(|(id, _)| *id).collect();
        assert_eq!(ids, order, "{what}");
        assert_eq!(stages[0]["completed"], true, "{what}");
        assert_eq!(stages[4]["completed"], false, "{what}");
        assert_eq!(stages[5]["completed"], false, "{what}");
        let last_done = stages
            .iter()
            .rev()
            .find(|s| s["completed"] == true)
            .map(|s| s["id"].clone());
        assert_eq!(Some(result["current_stage"].clone()), last_done, "{what}");
    }

    #[test]
    fn get_coding_flow_analysis_on_a_cut_short_file_errors_without_a_partial_frame() {
        // The IVF reader drops a packet cut short, so a file cut inside frame 0 has no frames.
        let (_hdr, frames) = bitvue_av1_codec::ivf::parse_ivf_frames(AV1_IVF_FIXTURE).unwrap();
        let frame0_end = 32 + 12 + frames[0].data.len();
        for cut in [0, 31] {
            let err = get_coding_flow_analysis(&AV1_IVF_FIXTURE[..cut], 0).unwrap_err();
            assert!(err.starts_with("IVF parse error"), "cut {cut}: {err}");
        }
        for cut in [32, 43, 44, frame0_end - 1] {
            assert_eq!(
                get_coding_flow_analysis(&AV1_IVF_FIXTURE[..cut], 0).unwrap_err(),
                "frame_index 0 out of range (stream has 0 frames)",
                "cut {cut}"
            );
        }
        let whole_first = get_coding_flow_analysis(&AV1_IVF_FIXTURE[..frame0_end], 0).unwrap();
        assert_eq!(whole_first["current_stage"], "quantization");
        assert_stage_invariants(&whole_first, "frame 0 alone");
    }

    #[test]
    fn get_coding_flow_analysis_on_a_frame_cut_short_errors_or_keeps_its_invariants() {
        // Frame 0's packet cut at many lengths but framed as a whole packet, so the truncated OBUs
        // reach the parser: no panic, and every answer keeps the stage invariants.
        let (_hdr, frames) = bitvue_av1_codec::ivf::parse_ivf_frames(AV1_IVF_FIXTURE).unwrap();
        let frame0 = &frames[0].data;
        let (mut answered, mut refused) = (0, 0);
        for cut in (1..frame0.len()).step_by(frame0.len() / 29).chain(1..40) {
            let ivf = crate::test_support::ivf_of_chunks(&[&frame0[..cut]]);
            match get_coding_flow_analysis(&ivf, 0) {
                Ok(result) => {
                    let what = format!("frame 0 cut to {cut} bytes");
                    assert_stage_invariants(&result, &what);
                    // A frame missing its tail was not decoded: no decode stage may claim it.
                    assert_eq!(result["current_stage"], "input", "{what}");
                    assert_eq!(result["provenance"], "scaffold", "{what}");
                    answered += 1;
                }
                Err(e) => {
                    assert_eq!(
                        e, "no sequence header found in the first few frames",
                        "cut {cut}"
                    );
                    refused += 1;
                }
            }
        }
        // Cuts before the end of the sequence header are refused, later ones answered: both seen.
        assert!(
            answered > 0 && refused > 0,
            "answered {answered}, refused {refused}"
        );
    }

    #[test]
    fn get_coding_flow_analysis_non_first_frame_still_works() {
        let result = get_coding_flow_analysis(AV1_IVF_FIXTURE, 5).unwrap();
        assert_eq!(result["frame_index"], 5);
        assert_eq!(result["current_stage"], "quantization");
    }

    #[test]
    fn get_coding_flow_analysis_out_of_range_frame_index_is_a_real_error() {
        assert!(get_coding_flow_analysis(AV1_IVF_FIXTURE, 999_999).is_err());
    }

    #[test]
    fn get_coding_flow_analysis_command_end_to_end_reaches_quantization() {
        let core = Core::new();
        open_real_fixture(&core, "A");

        let response = crate::dispatch(
            &core,
            &Request {
                id: 225,
                method: "get_coding_flow_analysis".to_string(),
                params: serde_json::json!({"frame_index": 0}),
            },
        );
        assert!(response.ok, "expected ok response, got {response:?}");
        let result = response.result.unwrap();
        assert_eq!(result["frame_index"], 0);
        assert_eq!(result["current_stage"], "quantization");
        assert_eq!(result["stages"].as_array().unwrap().len(), 6);
        assert!(!result["codec_features"].as_array().unwrap().is_empty());
    }

    #[test]
    fn get_coding_flow_analysis_command_stream_not_open_returns_not_found() {
        let core = Core::new();
        let response = crate::dispatch(
            &core,
            &Request {
                id: 226,
                method: "get_coding_flow_analysis".to_string(),
                params: serde_json::json!({"frame_index": 0}),
            },
        );
        assert!(!response.ok);
        assert_eq!(response.error.unwrap().code, WireErrorCode::NotFound);
    }

    #[test]
    fn get_coding_flow_analysis_reports_whether_the_frame_was_verified() {
        // The fixture decodes exactly, packet by packet; a damaged inter frame does not.
        assert_eq!(
            get_coding_flow_analysis(AV1_IVF_FIXTURE, 0).unwrap()["provenance"],
            "verified"
        );
        assert_eq!(
            get_coding_flow_analysis(AV1_IVF_FIXTURE, 2).unwrap()["provenance"],
            "verified"
        );
        assert_eq!(
            get_coding_flow_analysis(
                &crate::test_support::stream_with_a_corrupted_inter_frame(),
                2
            )
            .unwrap()["provenance"],
            "unverified"
        );
    }

    /// A frame that was never decoded has no prediction, transform or quantization stage to show.
    #[test]
    fn get_coding_flow_analysis_completes_no_decode_stage_for_an_undecoded_frame() {
        let ivf = crate::test_support::stream_with_an_undecodable_frame();
        let result = get_coding_flow_analysis(&ivf, 1).unwrap();
        assert_eq!(result["provenance"], "scaffold");
        for stage in result["stages"].as_array().unwrap() {
            let id = stage["id"].as_str().unwrap();
            if ["prediction", "transform", "quantization"].contains(&id) {
                assert_eq!(stage["completed"], false, "{id}");
            }
        }
    }
}
