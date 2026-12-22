//! `get_frame_analysis` for a VP9 stream: no grid. Only the uncompressed header of a VP9 frame
//! is read (`bitvue_vp9`), not the compressed header, partitions, modes or coefficients, so no
//! block of any frame is known: every frame is `scaffold`, as `bitvue_vp9::frame_provenance`
//! says, and no QP / MV / partition / prediction / transform grid is sent (a grid filled from
//! the frame header would draw values no block was read for).
//!
//! | key | what |
//! |---|---|
//! | `width`, `height` | the frame size from its uncompressed header (a size taken from a reference slot included; a show_existing_frame frame: its slot's size); 0 when the header does not parse or the size is not known |
//! | `provenance` | `scaffold` |
//! | `decode_outcome` | superblocks (64x64) in the frame, 0 decoded, not end conformant; all 0 when the header does not parse |
//!
//! The header values (frame type, show_frame, refresh_frame_flags, ref_frame_idx, base_q_idx,
//! loop filter level, ...) are in the frame list (`get_frames_chunk`) and the syntax tree
//! (`get_frame_syntax`).

use bitvue_vp9::{decode_outcome, DecodeOutcome, Provenance};
use serde_json::{json, Value};

/// The analysis of frame `frame_index` of stream A, an indexed VP9 stream.
pub fn get_vp9_frame_analysis(
    core: &bitvue_engine::Core,
    frame_index: usize,
) -> Result<Value, String> {
    let (walk, i) =
        bitvue_indexer::vp9_stream_frame(core, bitvue_engine::StreamId::A, frame_index)?;
    let header = walk.frames[i].header.as_ref().ok();
    let outcome = header
        .and_then(|h| decode_outcome(h).ok())
        .unwrap_or(DecodeOutcome {
            units_total: 0,
            units_decoded: 0,
            end_conformant: false,
        });
    let (width, height) = header.map_or((0, 0), |h| (h.width, h.height));
    Ok(json!({
        "frame_index": frame_index,
        "width": width,
        "height": height,
        "provenance": Provenance::Scaffold.as_str(),
        "decode_outcome": {
            "units_total": outcome.units_total,
            "units_decoded": outcome.units_decoded,
            "end_conformant": outcome.end_conformant,
        },
    }))
}

#[cfg(test)]
mod tests {
    use crate::test_support::open_fixture_bytes;
    use bitvue_engine::Core;
    use bitvue_protocol::{FrameKind, Request, Response, WireErrorCode};
    use serde_json::{json, Value};

    fn clip(name: &str) -> Vec<u8> {
        std::fs::read(format!(
            "{}/../../test_data/{name}",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap()
    }

    fn synthetic(name: &str) -> Vec<u8> {
        std::fs::read(format!(
            "{}/../bitvue-vp9/tests/fixtures/{name}.ivf",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap()
    }

    fn request(id: u32, method: &str, params: Value) -> Request {
        Request {
            id,
            method: method.to_string(),
            params,
        }
    }

    /// Opens and indexes `bytes` as stream A.
    fn open(bytes: &[u8]) -> (Core, tempfile::TempPath) {
        let core = Core::new();
        let guard = open_fixture_bytes(&core, "A", bytes);
        let response = crate::dispatch(&core, &request(1, "index_stream", json!({"stream": "A"})));
        assert!(response.ok, "{response:?}");
        (core, guard)
    }

    /// The control JSON of `get_frame_analysis` and its data frames.
    fn analysis(core: &Core, frame_index: usize) -> (Response, Vec<(FrameKind, Vec<u8>)>) {
        let frames = crate::frame_analysis::get_frame_analysis_command(
            core,
            &request(
                2,
                "get_frame_analysis",
                json!({ "frame_index": frame_index }),
            ),
        );
        let response: Response = serde_json::from_slice(&frames[0].1).unwrap();
        (response, frames[1..].to_vec())
    }

    const GRIDS: [&str; 7] = [
        "qp_grid",
        "mv_grid",
        "partition_grid",
        "prediction_mode_grid",
        "transform_grid",
        "energy_grid",
        "bit_grid",
    ];

    /// Every frame of every VP9 clip: scaffold, the header's size, nothing decoded, no grid and
    /// no QP values.
    #[test]
    fn every_vp9_frame_is_scaffold_with_no_grid() {
        for (name, frames, size) in [
            ("vp9_test.ivf", 30, (320, 240)),
            ("sample_vp9.ivf", 60, (352, 288)),
            ("vp9_libvpx_4160x16_tiles.ivf", 2, (4160, 16)),
        ] {
            let (core, _guard) = open(&clip(name));
            for frame_index in 0..frames {
                let (response, data) = analysis(&core, frame_index);
                assert!(response.ok, "{name} {frame_index}: {response:?}");
                let r = response.result.unwrap();
                assert_eq!(r["provenance"], "scaffold", "{name} {frame_index}");
                assert_eq!(
                    (r["width"].as_u64(), r["height"].as_u64()),
                    (Some(size.0), Some(size.1))
                );
                let o = &r["decode_outcome"];
                assert_eq!(o["units_decoded"], 0);
                assert_eq!(o["end_conformant"], false);
                let sbs = size.0.div_ceil(64) * size.1.div_ceil(64);
                assert_eq!(o["units_total"].as_u64(), Some(sbs));
                for key in GRIDS.iter().chain(&["ref_idx_grid", "mb_type_grid"]) {
                    assert!(r.get(key).is_none(), "{name} {frame_index}: {key}");
                }
                assert!(data.iter().all(|(_, bytes)| bytes.is_empty()));
            }
        }
        // The resized frames: each its own size.
        let (core, _guard) = open(&clip("vp9_libvpx_576x32_resize.ivf"));
        let sizes: Vec<(u64, u64)> = (0..6)
            .map(|i| {
                let r = analysis(&core, i).0.result.unwrap();
                (r["width"].as_u64().unwrap(), r["height"].as_u64().unwrap())
            })
            .collect();
        assert_eq!(
            sizes,
            [
                (576, 32),
                (576, 32),
                (576, 32),
                (288, 16),
                (288, 16),
                (288, 16)
            ]
        );
    }

    /// A show_existing_frame frame and a hidden frame of a superframe: scaffold like the others;
    /// a frame past the end: an error, not an empty analysis.
    #[test]
    fn hidden_and_show_existing_frames_and_the_end() {
        let (core, _guard) = open(&synthetic("synth_p0_features"));
        // Frame 4 shows slot 5 (the hidden 352x288 intra-only frame 1).
        let r = analysis(&core, 4).0.result.unwrap();
        assert_eq!(r["provenance"], "scaffold");
        assert_eq!(
            (r["width"].as_u64(), r["height"].as_u64()),
            (Some(352), Some(288))
        );
        let r = analysis(&core, 1).0.result.unwrap();
        assert_eq!(r["provenance"], "scaffold");
        let (response, _) = analysis(&core, 10);
        assert_eq!(response.error.unwrap().code, WireErrorCode::FrameNotFound);
    }

    /// A frame whose header does not parse: scaffold, no size, nothing decoded.
    #[test]
    fn a_frame_whose_header_does_not_parse_has_no_size() {
        let mut data = clip("vp9_test.ivf");
        // The second packet's first payload byte: frame_marker 0.
        let first = u32::from_le_bytes(data[32..36].try_into().unwrap()) as usize;
        data[32 + 12 + first + 12] = 0;
        let (core, _guard) = open(&data);
        let r = analysis(&core, 1).0.result.unwrap();
        assert_eq!(r["provenance"], "scaffold");
        assert_eq!(
            (r["width"].as_u64(), r["height"].as_u64()),
            (Some(0), Some(0))
        );
        assert_eq!(r["decode_outcome"]["units_total"], 0);
    }

    /// The stream info says there is no decoder, the decoded picture is refused, the frames
    /// carry the header values; AV1-only commands do not answer with AV1 values for VP9 data.
    #[test]
    fn stream_info_frames_and_av1_only_commands() {
        let (core, _guard) = open(&clip("vp9_test.ivf"));
        let info = crate::dispatch(
            &core,
            &request(3, "get_stream_info", json!({"stream": "A"})),
        )
        .result
        .unwrap();
        assert_eq!(info["container"]["codec"], "vp9");
        assert_eq!(info["decode_available"], false);
        let chunk = crate::dispatch(
            &core,
            &request(
                4,
                "get_frames_chunk",
                json!({"stream": "A", "offset": 0, "limit": 5}),
            ),
        )
        .result
        .unwrap();
        let units = chunk["units"].as_array().unwrap();
        assert_eq!(units[0]["frame_type"], "I");
        assert_eq!(units[0]["picture_type"], "KEY_FRAME");
        assert_eq!(units[1]["frame_type"], "P");
        assert_eq!(units[1]["ref_slots"], json!([0, 1, 2]));
        assert_eq!(units[1]["ref_frames"], json!([0]));
        assert_eq!(units[1]["qp_avg"], 128);
        assert_eq!(units[1]["display_order"], 1);
        assert_eq!(units[1]["pts"], 1);

        for method in [
            "get_codec_extended_info",
            "get_coding_flow_analysis",
            "get_deblocking_analysis",
            "get_residual_analysis",
            "get_hrd_info",
        ] {
            let response = crate::dispatch(
                &core,
                &request(5, method, json!({"stream": "A", "frame_index": 1})),
            );
            assert!(!response.ok, "{method}: {response:?}");
        }
    }
}
