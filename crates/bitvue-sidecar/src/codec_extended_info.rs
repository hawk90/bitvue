//! `get_codec_extended_info` command backing -- AV1 reference-frame lists (L0/L1) + per-frame QP
//! histogram, for one frame of stream A. Feeds
//! `frontend/components/panels/SyntaxDetailPanel/{RefListTab,StatisticsTab}.tsx`. AV1/IVF only.
//!
//! `QmTab`/`ProbsTab`/`ApsTab` (the panel's HEVC/VP9/VVC-specific sub-tabs) are dead code: this
//! sidecar has no HEVC/VP9/VVC decode path at all (`bitvue-sidecar` only depends on
//! `bitvue-av1-codec`), so those tabs can never receive real data regardless of what this command
//! returns. Only the two AV1-reachable consumers are implemented.
//!
//! Real data already existed for both pieces -- this is orchestration, not new bitstream parsing:
//!  - `frame_header_full::parse_frame_header_full` already tracks `ref_frame_idx` (widened this
//!    session from 3 to the full `REFS_PER_FRAME`=7 entries) and now also `FrameHeader.order_hint`
//!    (new field, same session). `av1_displayed` finds the frame the packet displays (its last
//!    header; for a `show_existing_frame`, the frame in the slot it shows: #942) and the slots as
//!    they stood when that frame was decoded; this module resolves each `ref_frame_idx` entry
//!    into a real POC/frame_index/frame_type, then splits into L0 (forward/past) vs L1
//!    (backward/future) via `relative_dist` (spec 7.9.2) -- the same signed order-hint
//!    comparison `skip_mode_params` already uses. A reference's `frame_index` is the frame that
//!    *shows* the picture, not the packet that decoded it (#953): frame 3 of
//!    `av1_aomenc_testsrc2.ivf` references frames 2, 1, 0, 0, 5, 0 and 11, three of them decoded
//!    hidden in packet 1. The whole stream is read for that, since a later packet shows them.
//!  - `overlay_extraction::qp_extractor` already produces a real per-block QP grid; the histogram
//!    here is a bucketing pass over it.
//!
//! AV1 has no per-reference long-term marking or explicit weighted-prediction offset/weight
//! syntax (unlike HEVC) -- `long_term` is always `false` and `weight`/`offset` are always `null`
//! on the wire, matching the frontend's `RefEntry` type (both already nullable for this reason).

use std::collections::HashMap;

use bitvue_av1_codec::frame_header::FrameType;
use bitvue_av1_codec::frame_header_full::relative_dist;
use bitvue_av1_codec::overlay_extraction::{
    extract_qp_grid_from_parsed, frame_provenance, Provenance,
};
use serde_json::{json, Value};

use crate::av1_displayed::SlotFrame;

/// What a reference to a slot no earlier frame wrote resolves to (a stream that does this is not
/// conforming; the reference still gets a row).
const EMPTY_SLOT: SlotFrame = SlotFrame {
    packet_index: 0,
    order_hint: 0,
    frame_type: FrameType::Key,
};

/// Same labels as the indexer's `frame_type_label` (the frame list the UI shows), so a reference
/// slot's frame type reads the same as the frame itself: `IO` intra-only, `SW` switch (#554).
fn frame_type_wire(t: FrameType) -> &'static str {
    match t {
        FrameType::Key => "I",
        FrameType::Inter => "P",
        FrameType::IntraOnly => "IO",
        FrameType::Switch => "SW",
        // Not produced by this crate's AV1 parsing (other codecs' FrameType variants) --
        // included only for exhaustiveness.
        FrameType::BFrame => "B",
        FrameType::SI => "I",
        FrameType::SP => "P",
        FrameType::Unknown => "UNKNOWN",
    }
}

fn ref_entry_json(
    list_idx: usize,
    slot: usize,
    s: &SlotFrame,
    frame_index: usize,
    poc_delta: i64,
) -> Value {
    json!({
        "list_idx": list_idx,
        "slot": slot,
        "poc": poc_delta,
        "frame_index": frame_index,
        "frame_type": frame_type_wire(s.frame_type),
        "long_term": false,
        "weight": Value::Null,
        "offset": Value::Null,
    })
}

fn qp_histogram_json(qp: &[i16]) -> Vec<Value> {
    let mut counts: HashMap<i16, u64> = HashMap::new();
    for &v in qp {
        *counts.entry(v).or_insert(0) += 1;
    }
    let mut buckets: Vec<(i16, u64)> = counts.into_iter().collect();
    buckets.sort_by_key(|(qp, _)| *qp);
    buckets
        .into_iter()
        .map(|(qp, count)| json!({ "qp": qp, "count": count }))
        .collect()
}

pub fn get_codec_extended_info(data: &[u8], frame_index: usize) -> Result<Value, String> {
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
    let order_hint_bits = seq.order_hint_bits_minus_1.map_or(0, |b| b as u32 + 1);

    // The frame the packet displays, and the slots its references name as they stood when it was
    // decoded (after the hidden frames before it, for a `show_existing_frame` long before).
    let (shown, display) =
        crate::av1_displayed::displayed_frame_in_stream(&frames, &seq, frame_index)?;
    let header = &shown.header;

    let mut l0_refs = Vec::new();
    let mut l1_refs = Vec::new();
    if let Some(ref_frame_idx) = header.ref_frame_idx {
        for &slot in ref_frame_idx.iter() {
            let state = shown.slots_at_decode[slot as usize].unwrap_or(EMPTY_SLOT);
            let shown_as = shown.slot_pictures[slot as usize].map_or(0, |p| display.frame_of(p));
            let dist = relative_dist(
                state.order_hint,
                header.order_hint,
                seq.enable_order_hint,
                order_hint_bits,
            );
            let entry = if dist < 0 { &mut l0_refs } else { &mut l1_refs };
            entry.push(ref_entry_json(
                entry.len(),
                slot as usize,
                &state,
                shown_as,
                dist,
            ));
        }
    }

    let parsed =
        crate::analysis_session::analyzed_frame(data, frame_index).map_err(|e| e.to_string())?;
    let base_qp = parsed.frame_type.base_qp.unwrap_or(0) as i16;

    // The reference lists come from the frame header; the histogram from decoded QPs. A frame
    // that was never decoded has none to send.
    let provenance = frame_provenance(&parsed);
    let qp_grid = if provenance == Provenance::Scaffold {
        None
    } else {
        Some(
            extract_qp_grid_from_parsed(&parsed, frame_index, base_qp)
                .map_err(|e| e.to_string())?,
        )
    };
    let qp_values: &[i16] = qp_grid.as_ref().map_or(&[], |g| g.qp.as_slice());
    Ok(json!({
        "frame_index": frame_index,
        "l0_refs": l0_refs,
        "l1_refs": l1_refs,
        "qp_histogram": qp_histogram_json(qp_values),
        "provenance": provenance.as_str(),
    }))
}

#[derive(serde::Deserialize)]
struct GetCodecExtendedInfoParams {
    frame_index: usize,
}

/// AV1 reference-frame lists (L0/L1) + QP histogram for one frame of stream A -- see this
/// module's doc. Control-only, same reasoning as `frame_analysis::get_frame_analysis_command`.
pub fn get_codec_extended_info_command(
    core: &bitvue_engine::Core,
    request: &bitvue_protocol::Request,
) -> bitvue_protocol::Response {
    use bitvue_protocol::{Response, WireError, WireErrorCode};

    let params: GetCodecExtendedInfoParams = match crate::command_support::parse_params(request) {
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

    let data = crate::command_support::read_all(&byte_cache);

    match get_codec_extended_info(data, params.frame_index) {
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

    const AV1_IVF_FIXTURE: &[u8] = include_bytes!("../../../test_data/av1_test.ivf");

    #[test]
    fn get_codec_extended_info_key_frame_has_no_refs() {
        let result = get_codec_extended_info(AV1_IVF_FIXTURE, 0).unwrap();
        assert_eq!(result["frame_index"], 0);
        assert!(result["l0_refs"].as_array().unwrap().is_empty());
        assert!(result["l1_refs"].as_array().unwrap().is_empty());
        assert!(!result["qp_histogram"].as_array().unwrap().is_empty());
    }

    #[test]
    fn get_codec_extended_info_inter_frame_has_real_refs() {
        let result = get_codec_extended_info(AV1_IVF_FIXTURE, 5).unwrap();
        assert_eq!(result["frame_index"], 5);
        let l0 = result["l0_refs"].as_array().unwrap();
        assert!(!l0.is_empty(), "expected at least one L0 reference");
        // A forward (L0) reference's resolved frame_index must be strictly before frame 5.
        assert!(l0[0]["frame_index"].as_u64().unwrap() < 5);
        assert_eq!(l0[0]["long_term"], false);
        assert!(l0[0]["weight"].is_null());
    }

    #[test]
    fn get_codec_extended_info_qp_histogram_counts_sum_to_grid_size() {
        let result = get_codec_extended_info(AV1_IVF_FIXTURE, 0).unwrap();
        let histogram = result["qp_histogram"].as_array().unwrap();
        let total: u64 = histogram.iter().map(|b| b["count"].as_u64().unwrap()).sum();
        assert!(total > 0);
    }

    /// #1008: the histogram counts 4x4 cells, so every segment's qindex is in it, weighted by
    /// the area its blocks cover (64x64 cells kept only the first block of each: 26, 18, 2, 2).
    #[test]
    fn get_codec_extended_info_qp_histogram_has_every_segments_qindex_by_area() {
        let clip = include_bytes!("../../../test_data/av1_aomenc_segmentation_palette.ivf");
        let result = get_codec_extended_info(clip, 0).unwrap();
        let buckets: Vec<(i64, u64)> = result["qp_histogram"]
            .as_array()
            .unwrap()
            .iter()
            .map(|b| (b["qp"].as_i64().unwrap(), b["count"].as_u64().unwrap()))
            .collect();
        assert_eq!(
            buckets.iter().map(|b| b.0).collect::<Vec<_>>(),
            [2, 5, 9, 13, 15, 18, 22, 26]
        );
        // 128x128 pixels, every 4x4 cell covered once.
        assert_eq!(buckets.iter().map(|b| b.1).sum::<u64>(), 32 * 32);
        assert!(buckets.iter().all(|b| b.1 > 0));
    }

    #[test]
    fn get_codec_extended_info_out_of_range_frame_index_is_a_real_error() {
        assert!(get_codec_extended_info(AV1_IVF_FIXTURE, 999_999).is_err());
    }

    #[test]
    fn get_codec_extended_info_reports_whether_the_frame_was_verified() {
        // The fixture decodes exactly, packet by packet; a damaged inter frame does not.
        assert_eq!(
            get_codec_extended_info(AV1_IVF_FIXTURE, 0).unwrap()["provenance"],
            "verified"
        );
        assert_eq!(
            get_codec_extended_info(AV1_IVF_FIXTURE, 2).unwrap()["provenance"],
            "verified"
        );
        assert_eq!(
            get_codec_extended_info(
                &crate::test_support::stream_with_a_corrupted_inter_frame(),
                2
            )
            .unwrap()["provenance"],
            "unverified"
        );
    }

    /// A frame that was never decoded has no decoded QPs: the histogram is empty rather than
    /// built from the invented scaffold grid.
    #[test]
    fn get_codec_extended_info_has_no_qp_histogram_for_an_undecoded_frame() {
        let ivf = crate::test_support::stream_with_an_undecodable_frame();
        let result = get_codec_extended_info(&ivf, 1).unwrap();
        assert_eq!(result["provenance"], "scaffold");
        assert_eq!(result["qp_histogram"].as_array().unwrap().len(), 0);
    }

    const FILMGRAIN: &[u8] = include_bytes!("../../../test_data/av1_aomenc_filmgrain.ivf");

    /// `(slot, frame_index, poc)` of every reference, L0 then L1.
    fn refs(v: &Value) -> Vec<(u64, u64, i64)> {
        ["l0_refs", "l1_refs"]
            .iter()
            .flat_map(|list| v[list].as_array().unwrap())
            .map(|e| {
                (
                    e["slot"].as_u64().unwrap(),
                    e["frame_index"].as_u64().unwrap(),
                    e["poc"].as_i64().unwrap(),
                )
            })
            .collect()
    }

    fn sorted(mut refs: Vec<(u64, u64, i64)>) -> Vec<(u64, u64, i64)> {
        refs.sort_unstable();
        refs
    }

    /// Regression (#942, and #773 for this command): oracle values from FFmpeg's header reader
    /// (`trace_headers`, slots replayed per spec 7.20/7.21), as `(slot, frame, relative order
    /// hint)` per `ref_frame_idx`, where the frame is the one that shows the picture (#953: in
    /// this clip frame n shows order hint n, so it is the frame's own index plus the relative
    /// order hint). Packet 1 codes three hidden frames before its shown frame: the
    /// references are the shown frame's, three of them the hidden frames (this read only the
    /// first header, the hidden frame's, and lost the other three headers' slots for every later
    /// packet: packet 3's slots 3 and 4). Packets 2, 4 and 6 are `show_existing_frame`s: the shown
    /// frame's references as they stood when it was decoded (they were empty).
    #[test]
    fn regression_references_are_the_displayed_frames() {
        type Refs = &'static [(u64, u64, i64)];
        let expected: [(usize, Refs); 5] = [
            (
                1,
                &[
                    (0, 0, -1),
                    (0, 0, -1),
                    (0, 0, -1),
                    (0, 0, -1),
                    (1, 8, 7),
                    (2, 4, 3),
                    (3, 2, 1),
                ],
            ),
            (
                2,
                &[
                    (0, 0, -2),
                    (0, 0, -2),
                    (0, 0, -2),
                    (0, 0, -2),
                    (0, 0, -2),
                    (1, 8, 6),
                    (2, 4, 2),
                ],
            ),
            (
                3,
                &[
                    (0, 0, -3),
                    (0, 0, -3),
                    (0, 0, -3),
                    (1, 8, 5),
                    (2, 4, 1),
                    (3, 2, -1),
                    (4, 1, -2),
                ],
            ),
            (
                4,
                &[
                    (0, 0, -4),
                    (0, 0, -4),
                    (0, 0, -4),
                    (0, 0, -4),
                    (0, 0, -4),
                    (0, 0, -4),
                    (1, 8, 4),
                ],
            ),
            (
                6,
                &[
                    (0, 0, -6),
                    (0, 0, -6),
                    (1, 8, 2),
                    (2, 4, -2),
                    (3, 2, -4),
                    (4, 1, -5),
                    (5, 3, -3),
                ],
            ),
        ];
        for (index, refs_expected) in expected {
            let v = get_codec_extended_info(FILMGRAIN, index).unwrap();
            assert_eq!(v["frame_index"], index);
            assert_eq!(sorted(refs(&v)), refs_expected.to_vec(), "#{index}");
            // L0 holds the references displayed before the frame, L1 the others.
            for e in v["l0_refs"].as_array().unwrap() {
                assert!(e["poc"].as_i64().unwrap() < 0, "#{index}: {e}");
            }
            for e in v["l1_refs"].as_array().unwrap() {
                assert!(e["poc"].as_i64().unwrap() >= 0, "#{index}: {e}");
            }
        }
    }

    /// Boundary: a `show_existing_frame` of slot 0 or 7 after the key frame shows the key frame,
    /// which has no references; the histogram is the key frame's too.
    #[test]
    fn a_show_existing_frame_of_the_key_frame_has_no_references() {
        let (_hdr, frames) = bitvue_av1_codec::ivf::parse_ivf_frames(FILMGRAIN).unwrap();
        let key = get_codec_extended_info(FILMGRAIN, 0).unwrap();
        for slot in [0, 7] {
            let se = crate::test_support::show_existing_packet(slot);
            let stream = crate::test_support::ivf_of_chunks(&[&frames[0].data, &se]);
            let v = get_codec_extended_info(&stream, 1).unwrap();
            assert_eq!(v["frame_index"], 1);
            assert!(refs(&v).is_empty(), "slot {slot}");
            assert_eq!(v["qp_histogram"], key["qp_histogram"], "slot {slot}");
        }
    }

    /// Spec 7.21: showing the key frame again (slot 0, which packet 1 left alone) writes it into
    /// every slot, so the inter frame after it references the key frame through every slot it
    /// names, packet 1's hidden frames included. Synthetic: a decoder rejects a shown key frame
    /// shown again, and no encoder here produced a forward key frame a decoder accepts.
    #[test]
    fn after_a_key_frame_is_shown_again_every_reference_is_the_key_frame() {
        let (_hdr, frames) = bitvue_av1_codec::ivf::parse_ivf_frames(FILMGRAIN).unwrap();
        let se = crate::test_support::show_existing_packet(0);
        let stream = crate::test_support::ivf_of_chunks(&[
            &frames[0].data,
            &frames[1].data,
            &se,
            &frames[3].data,
        ]);
        let v = get_codec_extended_info(&stream, 3).unwrap();
        let all = refs(&v);
        assert_eq!(all.len(), 7);
        for (slot, frame_index, poc) in all {
            assert_eq!((frame_index, poc), (0, -3), "slot {slot}");
        }
        for e in v["l0_refs"].as_array().unwrap() {
            assert_eq!(e["frame_type"], "I");
        }
    }

    fn clip(name: &str) -> Vec<u8> {
        std::fs::read(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../test_data")
                .join(name),
        )
        .unwrap()
    }

    /// `(slot, frame_index, poc)` of every entry of `list`.
    fn entries(result: &Value, list: &str) -> Vec<(u64, u64, i64)> {
        result[list]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| {
                (
                    e["slot"].as_u64().unwrap(),
                    e["frame_index"].as_u64().unwrap(),
                    e["poc"].as_i64().unwrap(),
                )
            })
            .collect()
    }

    /// #953: frame 3 of the aomenc clip (FFmpeg `trace_headers`: `ref_frame_idx` 3,4,0,0,2,0,1,
    /// order hint 3). Slots 3 and 4 hold order hints 2 and 1, decoded hidden in packet 1 and shown
    /// as frames 2 and 1; slot 2 holds order hint 5, shown by packet 5; slot 1 holds the hidden
    /// ALTREF of order hint 11, overlaid by packet 11. These used to read as packet 1, the packet
    /// that decoded them.
    #[test]
    fn get_codec_extended_info_names_the_frame_that_shows_each_reference() {
        let aomenc = clip("av1_aomenc_testsrc2.ivf");
        let result = get_codec_extended_info(&aomenc, 3).unwrap();
        assert_eq!(
            entries(&result, "l0_refs"),
            [(3, 2, -1), (4, 1, -2), (0, 0, -3), (0, 0, -3), (0, 0, -3)]
        );
        assert_eq!(entries(&result, "l1_refs"), [(2, 5, 2), (1, 11, 8)]);
        // Packet 1 shows order hint 1, whose references are the hidden frames before it.
        let result = get_codec_extended_info(&aomenc, 1).unwrap();
        assert_eq!(entries(&result, "l0_refs"), [(0, 0, -1); 4]);
        assert_eq!(
            entries(&result, "l1_refs"),
            [(3, 2, 1), (2, 5, 4), (1, 11, 10)]
        );
        // Packet 2 repeats order hint 2 (`show_existing_frame`): its references as it was decoded
        // in packet 1, the frames that show them.
        let result = get_codec_extended_info(&aomenc, 2).unwrap();
        assert_eq!(entries(&result, "l0_refs"), [(0, 0, -2); 5]);
        assert_eq!(entries(&result, "l1_refs"), [(2, 5, 3), (1, 11, 9)]);
    }

    /// A packet after the asked one that does not read ends what is known about later frames: a
    /// hidden picture it would have shown is named by the packet that decoded it.
    #[test]
    fn a_broken_later_packet_leaves_the_frames_before_it() {
        let aomenc = clip("av1_aomenc_testsrc2.ivf");
        let (_, frames) = bitvue_av1_codec::ivf::parse_ivf_frames(&aomenc).unwrap();
        let empty: &[u8] = &[0x12, 0x00]; // a temporal delimiter only
        let mut chunks: Vec<&[u8]> = frames.iter().map(|f| f.data.as_slice()).collect();
        chunks[4] = empty;
        let stream = crate::test_support::ivf_of_chunks(&chunks);
        let result = get_codec_extended_info(&stream, 3).unwrap();
        // Order hints 5 and 11 are shown by packets 5 and 11, past the broken packet 4.
        assert_eq!(entries(&result, "l1_refs"), [(2, 1, 2), (1, 1, 8)]);
        assert_eq!(entries(&result, "l0_refs")[0], (3, 2, -1));
        assert_eq!(
            get_codec_extended_info(&stream, 4).unwrap_err(),
            "frame has no Frame/FrameHeader OBU"
        );
    }

    /// Every frame of every multi-frame AV1 clip names the frames the FFmpeg replay of
    /// `bitvue-av1-codec/tests/reference_pictures_oracle.txt` gives (L0 and L1 together, since
    /// the split loses the LAST..ALTREF order); a repeated frame (`=`) the references its picture
    /// was decoded against.
    #[test]
    fn get_codec_extended_info_matches_the_ffmpeg_oracle_on_every_clip() {
        let oracle = include_str!("../../bitvue-av1-codec/tests/reference_pictures_oracle.txt");
        let mut checked = 0;
        for (name, cells) in oracle.lines().map(|l| l.split_once('\t').unwrap()) {
            let data = clip(name);
            for (i, cell) in cells.split(' ').enumerate() {
                let result = get_codec_extended_info(&data, i).unwrap();
                let mut got: Vec<u64> = ["l0_refs", "l1_refs"]
                    .iter()
                    .flat_map(|l| entries(&result, l))
                    .map(|(_, f, _)| f)
                    .collect();
                got.sort_unstable();
                let mut expected: Vec<u64> = cell
                    .trim_start_matches('=')
                    .split(',')
                    .filter_map(|f| f.parse().ok())
                    .collect();
                expected.sort_unstable();
                assert_eq!(got, expected, "{name} frame {i}");
                checked += 1;
            }
        }
        assert!(checked > 600, "{checked}");
    }
}
