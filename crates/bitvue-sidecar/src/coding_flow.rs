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

    /// Every `.ivf` under `test_data/`, read at run time: (file name, bytes).
    fn every_ivf_fixture() -> Vec<(String, Vec<u8>)> {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../test_data");
        let mut clips: Vec<(String, Vec<u8>)> = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.extension().and_then(|e| e.to_str()) == Some("ivf"))
            .map(|path| {
                let name = path.file_name().unwrap().to_string_lossy().into_owned();
                (name, std::fs::read(&path).unwrap())
            })
            .collect();
        clips.sort();
        assert!(clips.len() >= 20, "{} clips", clips.len());
        clips
    }

    /// The AV1 clips the command answers for (decodable, with a sequence header).
    fn answerable_clips() -> Vec<(String, Vec<u8>)> {
        every_ivf_fixture()
            .into_iter()
            .filter(|(_, data)| get_coding_flow_analysis(data, 0).is_ok())
            .collect()
    }

    /// Differential against `get_frame_analysis`, the command that sends the same frame's grids
    /// to the overlays: each stage's `data_size` is exactly how many grid cells that stage filled
    /// (prediction modes and transform sizes that are set, every QP cell), the QP count is the
    /// grid's own `grid_w * grid_h`, the input size is the packet's length, a stage is complete
    /// exactly when its count is non-zero, and both commands agree on the provenance.
    #[test]
    fn stage_sizes_are_the_frame_analysis_grid_counts_on_every_clip() {
        let clips = answerable_clips();
        assert!(clips.len() >= 20, "{} answerable clips", clips.len());
        let mut checked = 0;
        for (name, data) in &clips {
            let (_hdr, frames) = bitvue_av1_codec::ivf::parse_ivf_frames(data).unwrap();
            let last = frames.len() - 1;
            let mut indices = vec![0, 1.min(last), last / 2, last];
            indices.dedup();
            for index in indices {
                let what = format!("{name} frame {index}");
                let flow = get_coding_flow_analysis(data, index).unwrap();
                let grids = crate::frame_analysis::get_frame_analysis(data, index).unwrap();
                assert_eq!(flow["frame_index"], index, "{what}");
                assert_eq!(flow["provenance"], grids["provenance"], "{what}");

                let set = |grid: &str, key: &str| -> u64 {
                    grids[grid][key].as_array().map_or(0, |cells| {
                        cells.iter().filter(|c| !c.is_null()).count() as u64
                    })
                };
                let qp_cells = grids["qp_grid"]["qp"]
                    .as_array()
                    .map_or(0, |q| q.len() as u64);
                if grids["qp_grid"].is_object() {
                    let shape = &grids["qp_grid"];
                    assert_eq!(
                        qp_cells,
                        shape["grid_w"].as_u64().unwrap() * shape["grid_h"].as_u64().unwrap(),
                        "{what}"
                    );
                }
                let want = [
                    frames[index].data.len() as u64,
                    set("prediction_mode_grid", "modes"),
                    set("transform_grid", "tx_sizes"),
                    qp_cells,
                ];
                let stages = flow["stages"].as_array().unwrap();
                for (stage, size) in stages.iter().zip(want) {
                    assert_eq!(stage["data_size"], size, "{what} {}", stage["id"]);
                    assert_eq!(stage["completed"], size > 0, "{what} {}", stage["id"]);
                }
                assert_stage_invariants(&flow, &what);
                checked += 1;
            }
        }
        assert!(checked >= 60, "{checked} frames checked");
    }

    /// The same differential on the two damaged streams: the undecodable frame reports every
    /// decode stage as filled with nothing (`0`, not `null`) and stays at `input`, and the
    /// corrupted inter frame still reports what it filled, flagged `unverified`.
    #[test]
    fn damaged_frames_report_what_they_filled() {
        let undecodable = crate::test_support::stream_with_an_undecodable_frame();
        let (_hdr, frames) = bitvue_av1_codec::ivf::parse_ivf_frames(&undecodable).unwrap();
        let flow = get_coding_flow_analysis(&undecodable, 1).unwrap();
        let sizes: Vec<Value> = flow["stages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["data_size"].clone())
            .collect();
        assert_eq!(
            sizes,
            vec![
                json!(frames[1].data.len()),
                json!(0),
                json!(0),
                json!(0),
                Value::Null,
                Value::Null
            ]
        );
        assert_eq!(flow["current_stage"], "input");
        assert_eq!(flow["frame_index"], 1);
        // The key frame before it is untouched by the damage after it.
        assert_eq!(
            get_coding_flow_analysis(&undecodable, 0).unwrap(),
            get_coding_flow_analysis(&crate::test_support::ivf_of_chunks(&[&frames[0].data]), 0)
                .unwrap()
        );

        let corrupted = crate::test_support::stream_with_a_corrupted_inter_frame();
        let flow = get_coding_flow_analysis(&corrupted, 2).unwrap();
        let grids = crate::frame_analysis::get_frame_analysis(&corrupted, 2).unwrap();
        assert_eq!(flow["provenance"], "unverified");
        // The decode stopped part-way, so part of each grid is empty: the stages count only the
        // cells that were filled (140 of the 300 are empty here), not the grid's size.
        for (stage, grid, key) in [
            (1, "prediction_mode_grid", "modes"),
            (2, "transform_grid", "tx_sizes"),
        ] {
            let cells = grids[grid][key].as_array().unwrap();
            let filled = cells.iter().filter(|c| !c.is_null()).count();
            assert_eq!((filled, cells.len()), (160, 300), "{grid}");
            assert_eq!(flow["stages"][stage]["data_size"], filled, "{grid}");
            assert_eq!(flow["stages"][stage]["completed"], true, "{grid}");
        }
        assert_eq!(
            flow["stages"][3]["data_size"],
            grids["qp_grid"]["qp"].as_array().unwrap().len()
        );
        assert_stage_invariants(&flow, "corrupted inter frame");
    }

    /// Boundary values for the index, and the inputs that cannot be analysed, each refused with
    /// its exact reason: the last frame is answered, one past it and `usize::MAX` name the frame
    /// count, a VP9 IVF has no AV1 sequence header, and a frame whose grid would be too large to
    /// allocate reports the decode error instead of a partial answer.
    #[test]
    fn refusals_name_their_cause() {
        let last = get_coding_flow_analysis(AV1_IVF_FIXTURE, 249).unwrap();
        assert_eq!(last["frame_index"], 249);
        for index in [250, 251, usize::MAX] {
            assert_eq!(
                get_coding_flow_analysis(AV1_IVF_FIXTURE, index).unwrap_err(),
                format!("frame_index {index} out of range (stream has 250 frames)")
            );
        }
        let vp9 = include_bytes!("../../../test_data/vp9_test.ivf");
        assert_eq!(
            get_coding_flow_analysis(vp9, 0).unwrap_err(),
            "no sequence header found in the first few frames"
        );
        let oversized = include_bytes!("../../../test_data/av1_fuzz_oversized_frame.ivf");
        assert_eq!(
            get_coding_flow_analysis(oversized, 0).unwrap_err(),
            "Decode error: Grid exceeds maximum size: 4096x4096 = 16777216 blocks"
        );
        assert_eq!(
            get_coding_flow_analysis(oversized, 1).unwrap_err(),
            "frame_index 1 out of range (stream has 1 frames)"
        );
    }

    /// Oracle from how each clip was encoded: super-resolution is listed exactly for the
    /// `superres` clips and film grain exactly for the `filmgrain` clips. Metamorphic: the list
    /// is a sequence-level property, so every frame of a clip reports the same one, and it is
    /// always a subsequence of the fixed table order with no repeats.
    #[test]
    fn features_follow_how_each_clip_was_encoded_and_not_the_frame() {
        const ORDER: [&str; 15] = [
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
        let (mut superres, mut grain) = (0, 0);
        for (name, data) in answerable_clips() {
            let (_hdr, frames) = bitvue_av1_codec::ivf::parse_ivf_frames(&data).unwrap();
            let first = get_coding_flow_analysis(&data, 0).unwrap()["codec_features"].clone();
            let last = get_coding_flow_analysis(&data, frames.len() - 1).unwrap();
            assert_eq!(last["codec_features"], first, "{name}");

            let listed: Vec<&str> = first
                .as_array()
                .unwrap()
                .iter()
                .map(|f| f.as_str().unwrap())
                .collect();
            let positions: Vec<usize> = listed
                .iter()
                .map(|f| {
                    ORDER
                        .iter()
                        .position(|o| o == f)
                        .unwrap_or_else(|| panic!("{f}"))
                })
                .collect();
            assert!(
                positions.windows(2).all(|w| w[0] < w[1]),
                "{name}: {listed:?}"
            );

            let is_superres = name.contains("superres");
            let is_grain = name.contains("filmgrain");
            assert_eq!(listed.contains(&"Super Resolution"), is_superres, "{name}");
            assert_eq!(listed.contains(&"Film Grain"), is_grain, "{name}");
            superres += is_superres as usize;
            grain += is_grain as usize;
        }
        assert_eq!((superres, grain), (3, 3));
    }

    /// Contract with `CodingFlowView.tsx`, which highlights the stage whose id equals
    /// `current_stage`: the ids and labels are the view's `ENCODER_STAGES` in the same order, and
    /// every id is one of its `CodingStage` literals.
    #[test]
    fn stages_are_the_coding_flow_views_stages_in_order() {
        let view = include_str!("../../../frontend/components/Player/views/CodingFlowView.tsx");
        let table = &view[view.find("const ENCODER_STAGES").unwrap()..];
        let table = &table[..table.find("];").unwrap()];
        let quoted = |line: &str, key: &str| -> Option<String> {
            let rest = line.trim().strip_prefix(key)?;
            Some(
                rest.trim()
                    .trim_end_matches(',')
                    .trim_matches('"')
                    .to_string(),
            )
        };
        let ids: Vec<String> = table.lines().filter_map(|l| quoted(l, "id:")).collect();
        let labels: Vec<String> = table.lines().filter_map(|l| quoted(l, "label:")).collect();
        let ours: Vec<(String, String)> = STAGE_ORDER
            .iter()
            .map(|(id, label)| (id.to_string(), label.to_string()))
            .collect();
        assert_eq!(ids.into_iter().zip(labels).collect::<Vec<_>>(), ours);

        let union = &view[view.find("type CodingStage =").unwrap()..];
        let union = &union[..union.find(';').unwrap()];
        let literals: Vec<&str> = union.split('"').skip(1).step_by(2).collect();
        let result = get_coding_flow_analysis(AV1_IVF_FIXTURE, 0).unwrap();
        for stage in result["stages"].as_array().unwrap() {
            assert!(literals.contains(&stage["id"].as_str().unwrap()), "{stage}");
        }
        assert!(literals.contains(&result["current_stage"].as_str().unwrap()));
    }

    /// Contract with `CodingFlowAnalysisWireResult` / `CodingFlowStageWire` in
    /// `frontend/services/bridge/frameAnalysis.ts`: each stage has exactly the interface's
    /// fields, and the result carries every field the interface declares.
    #[test]
    fn the_result_carries_the_frontends_wire_fields() {
        let source = include_str!("../../../frontend/services/bridge/frameAnalysis.ts");
        let fields = |name: &str| -> std::collections::BTreeSet<String> {
            let start = source
                .find(&format!("export interface {name} "))
                .unwrap_or_else(|| panic!("{name}"));
            let body = &source[start..];
            let body = &body[body.find('{').unwrap() + 1..body.find("\n}").unwrap()];
            body.lines()
                .filter_map(|l| l.trim().split_once(':'))
                .map(|(f, _)| f.trim_end_matches('?').to_string())
                .collect()
        };
        let keys = |v: &Value| -> std::collections::BTreeSet<String> {
            v.as_object().unwrap().keys().cloned().collect()
        };
        let result = get_coding_flow_analysis(AV1_IVF_FIXTURE, 0).unwrap();
        for stage in result["stages"].as_array().unwrap() {
            assert_eq!(keys(stage), fields("CodingFlowStageWire"), "{stage}");
        }
        let ours = keys(&result);
        for field in fields("CodingFlowAnalysisWireResult") {
            assert!(ours.contains(&field), "{field} missing from {ours:?}");
        }
    }

    fn request(id: u32, params: Value) -> Request {
        Request {
            id,
            method: "get_coding_flow_analysis".to_string(),
            params,
        }
    }

    /// The command over stream A answers with exactly the pure function's result, and each
    /// failure with its wire code and message: params of the wrong shape are `INVALID_DATA`
    /// before the stream is looked at, a stream B alone is `NOT_FOUND`, and a frame the analysis
    /// refuses is `FRAME_NOT_FOUND` with the analysis's own message.
    #[test]
    fn the_command_answers_with_the_pure_result_or_its_wire_code() {
        use bitvue_protocol::WireErrorCode::{FrameNotFound, InvalidData, NotFound};

        let only_b = Core::new();
        open_real_fixture(&only_b, "B");
        for (params, code) in [
            (json!({}), InvalidData),
            (json!({"frame_index": -1}), InvalidData),
            (json!({"frame_index": 1.5}), InvalidData),
            (json!({"frame_index": "0"}), InvalidData),
            (json!({"frame_index": null}), InvalidData),
            (json!(null), InvalidData),
            (json!({"frame_index": 0}), NotFound),
        ] {
            let response = crate::dispatch(&only_b, &request(31, params.clone()));
            assert!(!response.ok, "{params}");
            assert_eq!(response.id, 31);
            let error = response.error.unwrap();
            assert_eq!(error.code, code, "{params}: {}", error.message);
            if code == NotFound {
                assert_eq!(error.message, "stream not open");
            }
        }

        let core = Core::new();
        open_real_fixture(&core, "A");
        for index in [0usize, 1, 5, 249] {
            let response = crate::dispatch(&core, &request(32, json!({"frame_index": index})));
            assert_eq!(response.id, 32);
            assert_eq!(
                response.result.unwrap(),
                get_coding_flow_analysis(AV1_IVF_FIXTURE, index).unwrap(),
                "frame {index}"
            );
        }
        let response = crate::dispatch(&core, &request(33, json!({"frame_index": 250})));
        assert!(!response.ok);
        let error = response.error.unwrap();
        assert_eq!(error.code, FrameNotFound);
        assert_eq!(
            error.message,
            "frame_index 250 out of range (stream has 250 frames)"
        );

        let vp9 = Core::new();
        crate::test_support::open_fixture_bytes(
            &vp9,
            "A",
            include_bytes!("../../../test_data/vp9_test.ivf"),
        );
        let error = crate::dispatch(&vp9, &request(34, json!({"frame_index": 0})))
            .error
            .unwrap();
        assert_eq!(error.code, FrameNotFound);
        assert_eq!(
            error.message,
            "no sequence header found in the first few frames"
        );
    }
}
