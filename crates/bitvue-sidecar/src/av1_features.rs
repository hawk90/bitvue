//! `get_av1_features` command backing -- CDEF/loop-restoration/film-grain/super-resolution data
//! for one frame of stream A, feeding `frontend/components/Player/views/AV1FeaturesView.tsx`
//! (full dashboard, `currentMode === "av1-features"`) and `frontend/hooks/useAv1Features.ts`
//! (single-feature overlay modes on `VideoCanvas`). AV1/IVF only.
//!
//! The extraction functions this calls (`bitvue_av1_codec::advanced_features::extract_cdef_data`
//! etc.) already existed and worked -- the real gap was that nothing in the codebase ever
//! produced a `FrameHeader` with `cdef_damping`/`loop_restoration`/`film_grain`/
//! `super_resolution` populated. That gap is `bitvue_av1_codec::frame_header_full`'s
//! `parse_frame_header_full` -- see its module doc for why this needs a *sequential* scan from
//! frame 0 (not a single isolated frame, unlike `frame_analysis::get_frame_analysis`) and for the
//! documented unsupported case (short reference-frame signaling).
//!
//! **CDEF per block (#983).** The frame header gives the strength sets; which one each 64x64 unit
//! uses (`cdef_idx`) and which 8x8 blocks are skipped come from the frame's decoded coding units,
//! from the shared analysis session (the same decode `get_frame_analysis` uses). The per-8x8
//! filter direction and variance are not reported: spec 7.15.2 computes them from the
//! reconstructed pixels before CDEF, which nothing in bitvue exposes.

use bitvue_av1_codec::advanced_features::{
    extract_cdef_data, extract_film_grain_data, extract_loop_restoration_data,
    extract_super_resolution_data, CdefBlock, CdefData, FilmGrainData, LoopRestorationData,
    RestorationUnit, SuperResolutionData,
};
use bitvue_av1_codec::frame_header::FrameHeader;
use bitvue_av1_codec::overlay_extraction::{frame_provenance, ParsedFrame};
use serde_json::{json, Value};

/// Fixed AV1 CDEF operating block size -- always 8x8 per spec, not a per-stream/per-frame value,
/// so `extract_cdef_data` doesn't return it on `CdefData`; injected here at the wire boundary
/// since the frontend's `Av1CdefData`/`AV1FeaturesView` inline type both expect it.
const CDEF_BLOCK_SIZE: u32 = 8;

/// `frame_index` is the display index (decode order, same convention as every other stream-A
/// command). Scans every frame from 0 up to and including `frame_index` to build the reference
/// order-hint state `parse_frame_header_full` needs -- see module doc.
pub fn get_av1_features(data: &[u8], frame_index: usize) -> Result<Value, String> {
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

    // The frame the packet displays (its last header, or for a `show_existing_frame` the frame in
    // the slot it shows: #773, #830).
    let header = crate::av1_displayed::displayed_header(&frames, &seq, frame_index)?;

    // Only a decode threaded through the earlier frames (`decoded`) counts: a frame without one
    // would be decoded on its own from the default CDFs, which is wrong for an inter frame.
    let decoded = header
        .cdef_damping
        .enabled
        .then(|| decoded_frame_of(data, frame_index, &header))
        .flatten()
        .filter(|frame| frame.decoded.is_some());
    let units = decoded
        .as_ref()
        .and_then(|frame| frame.decoded.as_ref())
        .map(|d| std::sync::Arc::clone(&d.units));
    let cdef = extract_cdef_data(&header, units.as_ref().map(|u| u.as_slice()));
    let provenance = decoded.as_deref().map(|f| frame_provenance(f).as_str());
    let loop_restoration = extract_loop_restoration_data(&header);
    let film_grain = extract_film_grain_data(&header);
    let super_resolution = extract_super_resolution_data(&header);

    Ok(json!({
        "frame_index": frame_index,
        "cdef": cdef.as_ref().map(|d| cdef_to_json(d, provenance)),
        "loop_restoration": loop_restoration.as_ref().map(loop_restoration_to_json),
        "film_grain": film_grain.as_ref().map(film_grain_to_json),
        "super_resolution": super_resolution.as_ref().map(super_resolution_to_json),
    }))
}

/// The decoded frame packet `frame_index` shows, when it is the frame `header` describes: the
/// analysis session answers a packet with its last frame that has tile data (or, for a
/// `show_existing_frame` packet, the frame it shows), which is `header`'s frame unless the packet
/// mixes a decoded frame with a `show_existing_frame` header. `None` when it is not the same frame
/// or the stream could not be analyzed: the blocks are then unknown, not guessed.
fn decoded_frame_of(
    data: &[u8],
    frame_index: usize,
    header: &FrameHeader,
) -> Option<std::sync::Arc<ParsedFrame>> {
    let frame = crate::analysis_session::analyzed_frame(data, frame_index).ok()?;
    let same = frame.order_hint == header.order_hint
        && frame.dimensions.width == header.width
        && frame.dimensions.height == header.height
        && frame.cdef_enabled
        && frame.cdef_bits == header.cdef_damping.bits;
    same.then_some(frame)
}
fn cdef_block_to_json(b: &CdefBlock) -> Value {
    json!({ "x": b.x, "y": b.y, "size": b.size, "cdef_idx": b.cdef_idx, "skip": b.skip })
}

/// How much of the frame `blocks` covers: every 8x8 block (`complete`), some (`partial`: the
/// decode stopped part-way), or none (`unavailable`: not decoded).
fn block_status(d: &CdefData) -> &'static str {
    let all =
        d.width.div_ceil(CDEF_BLOCK_SIZE) as usize * d.height.div_ceil(CDEF_BLOCK_SIZE) as usize;
    match d.blocks.len() {
        0 => "unavailable",
        n if n == all => "complete",
        _ => "partial",
    }
}

fn cdef_to_json(d: &CdefData, provenance: Option<&str>) -> Value {
    json!({
        "width": d.width,
        "height": d.height,
        "block_size": CDEF_BLOCK_SIZE,
        "damping": d.damping,
        "cdef_bits": d.cdef_bits,
        "strengths": d.strengths.iter().map(|s| json!({
            "y_primary": s.y_primary,
            "y_secondary": s.y_secondary,
            "uv_primary": s.uv_primary,
            "uv_secondary": s.uv_secondary,
        })).collect::<Vec<_>>(),
        "blocks": d.blocks.iter().map(cdef_block_to_json).collect::<Vec<_>>(),
        "block_status": block_status(d),
        "provenance": provenance,
    })
}

fn restoration_unit_to_json(u: &RestorationUnit) -> Value {
    json!({ "x": u.x, "y": u.y, "size": u.size, "restoration_type": u.restoration_type as u8 })
}

fn loop_restoration_to_json(d: &LoopRestorationData) -> Value {
    json!({
        "width": d.width,
        "height": d.height,
        "unit_size": d.unit_size,
        "y_type": d.y_restoration_type as u8,
        "units": d.units.iter().map(restoration_unit_to_json).collect::<Vec<_>>(),
    })
}

fn film_grain_to_json(d: &FilmGrainData) -> Value {
    json!({
        "enabled": d.enabled,
        "seed": d.seed,
        "scaling_shift": d.scaling_shift,
        "ar_coeff_lag": d.ar_coeff_lag,
        "chroma_scaling_from_luma": d.chroma_scaling_from_luma,
        "overlap": d.overlap,
    })
}

fn super_resolution_to_json(d: &SuperResolutionData) -> Value {
    json!({
        "enabled": d.enabled,
        "scale_denominator": d.scale_denominator,
        "upscaled_width": d.upscaled_width,
        "upscaled_height": d.upscaled_height,
    })
}

#[derive(serde::Deserialize)]
struct GetAv1FeaturesParams {
    frame_index: usize,
}

/// CDEF/loop-restoration/film-grain/super-resolution data for one frame of stream A -- see this
/// module's doc. Control-only, same reasoning as `frame_analysis::get_frame_analysis_command`.
pub fn get_av1_features_command(
    core: &bitvue_engine::Core,
    request: &bitvue_protocol::Request,
) -> bitvue_protocol::Response {
    use bitvue_protocol::{Response, WireError, WireErrorCode};

    let params: GetAv1FeaturesParams = match crate::command_support::parse_params(request) {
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

    match get_av1_features(data, params.frame_index) {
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
    use bitvue_av1_codec::frame_header_full::{
        find_frame_header_payloads, parse_frame_header_full,
    };
    use bitvue_engine::Core;
    use bitvue_engine::FrameType;
    use bitvue_protocol::{Request, WireErrorCode};

    const AV1_IVF_FIXTURE: &[u8] = include_bytes!("../../../test_data/av1_test.ivf");

    #[test]
    fn get_av1_features_end_to_end_returns_real_cdef_data() {
        let result = get_av1_features(AV1_IVF_FIXTURE, 0).unwrap();
        assert_eq!(result["frame_index"], 0);
        let cdef = &result["cdef"];
        assert!(
            !cdef.is_null(),
            "fixture's sequence header has enable_cdef=true"
        );
        assert_eq!(cdef["width"], 320);
        assert_eq!(cdef["height"], 240);
        assert_eq!(cdef["block_size"], 8);
        assert!(!cdef["blocks"].as_array().unwrap().is_empty());
        // Numeric, not a variant-name string -- pins the enum-as-u8 wire mapping.
        assert!(
            result["loop_restoration"].is_null()
                || result["loop_restoration"]["y_type"].is_number()
        );
    }

    #[test]
    fn get_av1_features_non_first_frame_uses_sequential_ref_state() {
        // Proves the sequential-scan + RefFrameState threading actually runs across many real
        // inter frames without erroring (skip_mode_params/global_motion/tile_info all touch
        // per-frame bits that must stay correctly aligned frame after frame).
        let result = get_av1_features(AV1_IVF_FIXTURE, 100).unwrap();
        assert_eq!(result["frame_index"], 100);
    }

    #[test]
    fn get_av1_features_out_of_range_frame_index_is_a_real_error() {
        assert!(get_av1_features(AV1_IVF_FIXTURE, 999_999).is_err());
    }

    #[test]
    fn get_av1_features_last_frame_of_the_real_fixture_parses() {
        let (_hdr, frames) = bitvue_av1_codec::ivf::parse_ivf_frames(AV1_IVF_FIXTURE).unwrap();
        let result = get_av1_features(AV1_IVF_FIXTURE, frames.len() - 1).unwrap();
        assert_eq!(result["frame_index"], frames.len() - 1);
    }

    #[test]
    fn get_av1_features_command_end_to_end_returns_real_cdef_data() {
        let core = Core::new();
        open_real_fixture(&core, "A");

        let response = crate::dispatch(
            &core,
            &Request {
                id: 223,
                method: "get_av1_features".to_string(),
                params: serde_json::json!({"frame_index": 0}),
            },
        );
        assert!(response.ok, "expected ok response, got {response:?}");
        let result = response.result.unwrap();
        assert_eq!(result["frame_index"], 0);
        assert!(!result["cdef"].is_null());
        assert_eq!(result["cdef"]["width"], 320);
        assert_eq!(result["cdef"]["height"], 240);
    }

    #[test]
    fn get_av1_features_command_stream_not_open_returns_not_found() {
        let core = Core::new();
        let response = crate::dispatch(
            &core,
            &Request {
                id: 224,
                method: "get_av1_features".to_string(),
                params: serde_json::json!({"frame_index": 0}),
            },
        );
        assert!(!response.ok);
        assert_eq!(response.error.unwrap().code, WireErrorCode::NotFound);
    }

    // ---- #572: fixtures, oracles and helpers ------------------------------------------------

    const FILMGRAIN: &[u8] = include_bytes!("../../../test_data/av1_aomenc_filmgrain.ivf");
    const FILMGRAIN_CFL: &[u8] = include_bytes!("../../../test_data/av1_aomenc_filmgrain_cfl.ivf");
    const FILMGRAIN_LUMA: &[u8] =
        include_bytes!("../../../test_data/av1_aomenc_filmgrain_luma.ivf");
    const SUPERRES: &[u8] = include_bytes!("../../../test_data/av1_aomenc_superres.ivf");
    const SUPERRES12: &[u8] = include_bytes!("../../../test_data/av1_aomenc_superres12.ivf");
    const SUPERRES_RANDOM: &[u8] =
        include_bytes!("../../../test_data/av1_aomenc_superres_random.ivf");
    const GLOBALMOTION: &[u8] = include_bytes!("../../../test_data/av1_aomenc_globalmotion.ivf");
    const PALETTE_114X136: &[u8] =
        include_bytes!("../../../test_data/av1_aomenc_114x136_palette.ivf");
    const LOSSLESS_TILED: &[u8] =
        include_bytes!("../../../test_data/av1_aomenc_lossless_tiled.ivf");
    const W194X72: &[u8] = include_bytes!("../../../test_data/av1_aomenc_194x72.ivf");
    const AOMENC: &[u8] = include_bytes!("../../../test_data/av1_aomenc_testsrc2.ivf");
    const RAV1E: &[u8] = include_bytes!("../../../test_data/av1_rav1e_testsrc2.ivf");
    const SVTAV1: &[u8] = include_bytes!("../../../test_data/av1_svtav1_testsrc2.ivf");
    const VP9_IVF: &[u8] = include_bytes!("../../../test_data/vp9_test.ivf");
    const H264_ANNEX_B: &[u8] = include_bytes!("../../../test_data/avc_test.h264");

    const AV1_FIXTURES: [(&str, &[u8]); 14] = [
        ("av1_test", AV1_IVF_FIXTURE),
        ("filmgrain", FILMGRAIN),
        ("filmgrain_cfl", FILMGRAIN_CFL),
        ("filmgrain_luma", FILMGRAIN_LUMA),
        ("superres", SUPERRES),
        ("superres12", SUPERRES12),
        ("superres_random", SUPERRES_RANDOM),
        ("globalmotion", GLOBALMOTION),
        ("palette_114x136", PALETTE_114X136),
        ("lossless_tiled", LOSSLESS_TILED),
        ("194x72", W194X72),
        ("aomenc", AOMENC),
        ("rav1e", RAV1E),
        ("svtav1", SVTAV1),
    ];

    fn packets(data: &[u8]) -> Vec<bitvue_av1_codec::ivf::IvfFrame> {
        bitvue_av1_codec::ivf::parse_ivf_frames(data).unwrap().1
    }

    /// Number of Frame/FrameHeader OBUs per IVF packet.
    fn headers_per_packet(data: &[u8]) -> Vec<usize> {
        packets(data)
            .iter()
            .map(|p| bitvue_av1_codec::frame_header_full::find_frame_header_payloads(&p.data).len())
            .collect()
    }

    /// Independent oracle: the header of the frame packet `index` displays -- its last header,
    /// with the reference state threaded through every frame header of every earlier packet (the
    /// `deblocking` module's recipe, built from the parser crate directly) -- and for a
    /// `show_existing_frame` the header of the frame held in `frame_to_show_map_idx`, found by
    /// scanning back for the last header that wrote that slot (spec 7.20/7.21; a key frame shown
    /// again writes every slot), with the grain the parser loaded for the shown frame.
    fn shown_frame_header(
        data: &[u8],
        index: usize,
    ) -> bitvue_av1_codec::frame_header::FrameHeader {
        use bitvue_av1_codec::frame_header_full::RefFrameState;
        let frames = packets(data);
        let (_, seq) = bitvue_av1_codec::overlay_extraction::find_sequence_header(&frames).unwrap();
        let mut state = RefFrameState::new();
        let headers: Vec<_> = frames[..=index]
            .iter()
            .flat_map(|f| find_frame_header_payloads(&f.data))
            .map(|p| parse_frame_header_full(&p, &seq, &mut state).unwrap())
            .collect();
        resolve_shown(&headers, headers.len() - 1)
    }

    fn resolve_shown(
        headers: &[bitvue_av1_codec::frame_header::FrameHeader],
        at: usize,
    ) -> bitvue_av1_codec::frame_header::FrameHeader {
        let header = &headers[at];
        if !header.show_existing_frame {
            return header.clone();
        }
        let slot = header.frame_to_show_map_idx.unwrap();
        let mut shown = (0..at)
            .rev()
            .find_map(|j| {
                let h = &headers[j];
                if !h.show_existing_frame {
                    return (h.refresh_frame_flags.unwrap() >> slot & 1 == 1).then(|| h.clone());
                }
                let earlier = resolve_shown(headers, j);
                (earlier.frame_type == FrameType::Key).then_some(earlier)
            })
            .expect("an earlier frame wrote the slot");
        shown.film_grain = header.film_grain.clone();
        shown
    }

    /// Field by field against the parsed `FrameHeader` (not through the `extract_*` functions
    /// or this module's converters).
    fn assert_matches_header(
        name: &str,
        v: &Value,
        h: &bitvue_av1_codec::frame_header::FrameHeader,
    ) {
        let cdef = &v["cdef"];
        if h.cdef_damping.enabled {
            assert_eq!(cdef["width"], h.width, "{name}");
            assert_eq!(cdef["height"], h.height, "{name}");
            assert_eq!(cdef["block_size"], 8, "{name}");
            assert_eq!(cdef["damping"], h.cdef_damping.damping, "{name}");
            assert_eq!(cdef["cdef_bits"], h.cdef_damping.bits, "{name}");
            let sets = cdef["strengths"].as_array().unwrap();
            assert_eq!(sets.len(), 1 << h.cdef_damping.bits, "{name}");
            for (set, s) in sets.iter().zip(&h.cdef_damping.strengths) {
                assert_eq!(set["y_primary"], s.y_primary, "{name}");
                assert_eq!(set["y_secondary"], s.y_secondary, "{name}");
                assert_eq!(set["uv_primary"], s.uv_primary, "{name}");
                assert_eq!(set["uv_secondary"], s.uv_secondary, "{name}");
            }
            assert_eq!(sets[0]["y_primary"], h.cdef_y_primary_strength, "{name}");
            let all = (h.width.div_ceil(8) * h.height.div_ceil(8)) as usize;
            let blocks = cdef["blocks"].as_array().unwrap();
            match cdef["block_status"].as_str().unwrap() {
                "complete" => assert_eq!(blocks.len(), all, "{name}"),
                "partial" => assert!(!blocks.is_empty() && blocks.len() < all, "{name}"),
                "unavailable" => assert!(blocks.is_empty(), "{name}"),
                other => panic!("{name}: block_status {other}"),
            }
            for b in blocks {
                let idx = b["cdef_idx"].as_i64().unwrap();
                assert!((-1..1 << h.cdef_damping.bits).contains(&idx), "{name}: {b}");
                // A unit without a strength set holds only skipped blocks (spec 5.11.56).
                assert!(idx >= 0 || b["skip"] == true, "{name}: {b}");
            }
        } else {
            assert!(cdef.is_null(), "{name}: {cdef}");
        }
        let lr = &v["loop_restoration"];
        let lr_info = &h.loop_restoration;
        if lr_info.enabled && lr_info.unit_size > 0 {
            assert_eq!(lr["width"], h.width, "{name}");
            assert_eq!(lr["height"], h.height, "{name}");
            assert_eq!(lr["unit_size"], lr_info.unit_size, "{name}");
            assert_eq!(lr["y_type"], lr_info.y_type as u8, "{name}");
            let units = h.width.div_ceil(lr_info.unit_size) * h.height.div_ceil(lr_info.unit_size);
            assert_eq!(
                lr["units"].as_array().unwrap().len(),
                units as usize,
                "{name}"
            );
        } else {
            assert!(lr.is_null(), "{name}: {lr}");
        }
        let fg = &v["film_grain"];
        if h.film_grain.enabled {
            assert_eq!(fg["enabled"], true, "{name}");
            assert_eq!(fg["seed"], h.film_grain.seed, "{name}");
            assert_eq!(fg["scaling_shift"], h.film_grain.scaling_shift, "{name}");
            assert_eq!(fg["ar_coeff_lag"], h.film_grain.ar_coeff_lag, "{name}");
            assert_eq!(
                fg["chroma_scaling_from_luma"], h.film_grain.chroma_scaling_from_luma,
                "{name}"
            );
            assert_eq!(fg["overlap"], h.film_grain.overlap, "{name}");
        } else {
            assert!(fg.is_null(), "{name}: {fg}");
        }
        let sr = &v["super_resolution"];
        if h.super_resolution.enabled {
            assert_eq!(sr["enabled"], true, "{name}");
            assert_eq!(
                sr["scale_denominator"], h.super_resolution.scale_denominator,
                "{name}"
            );
            assert_eq!(sr["upscaled_width"], h.upscaled_width, "{name}");
            assert_eq!(sr["upscaled_height"], h.upscaled_height, "{name}");
        } else {
            assert!(sr.is_null(), "{name}: {sr}");
        }
    }

    fn features(data: &[u8], index: usize) -> Value {
        get_av1_features(data, index).unwrap_or_else(|e| panic!("frame {index}: {e}"))
    }

    fn request(id: u32, params: Value) -> Request {
        Request {
            id,
            method: "get_av1_features".to_string(),
            params,
        }
    }

    // ---- differential ----------------------------------------------------------------------

    /// Differential vs the parser crate: on every packet of every AV1 fixture -- packets with one
    /// frame header, with several (a hidden ARF then the shown frame) and `show_existing_frame`
    /// packets alike -- each of the four sections equals the packet's shown (last) frame header,
    /// parsed with every earlier header's state (#773).
    #[test]
    fn differential_every_section_matches_the_parsed_frame_header() {
        let mut compared = 0;
        let mut multi_header = 0;
        for (name, data) in AV1_FIXTURES {
            for (index, &headers) in headers_per_packet(data).iter().enumerate() {
                let v = features(data, index);
                assert_eq!(v["frame_index"], index, "{name}");
                assert_matches_header(
                    &format!("{name} #{index}"),
                    &v,
                    &shown_frame_header(data, index),
                );
                compared += 1;
                multi_header += usize::from(headers > 1);
            }
        }
        // Every packet of the 14 fixtures; the run covers the several-headers class too.
        assert_eq!(
            compared,
            AV1_FIXTURES
                .iter()
                .map(|(_, d)| packets(d).len())
                .sum::<usize>()
        );
        assert!(multi_header > 0);
    }

    /// Differential vs the parser crate over a long run of inter frames: every packet of
    /// `globalmotion` (30 packets, one frame each, ROTZOOM global motion on frames 4, 8, ...)
    /// so a desync anywhere in the sequential ref-state scan would show up as a mismatch.
    #[test]
    fn differential_globalmotion_has_one_header_per_packet_and_inter_frames_match() {
        assert!(headers_per_packet(GLOBALMOTION).iter().all(|&n| n == 1));
        let v = features(GLOBALMOTION, 29);
        assert_matches_header(
            "globalmotion #29",
            &v,
            &shown_frame_header(GLOBALMOTION, 29),
        );
        assert!(!v["cdef"].is_null() && !v["loop_restoration"].is_null());
    }

    /// Regression (#773), values from the issue's dav1d comparison: packet 1 of `filmgrain`
    /// carries a hidden ARF before its shown frame, and the shown frame has grain (seed 11206);
    /// packets 2 and 4 hold one header each, and their seeds depend on the reference state the
    /// whole of packet 1 left. `superres_random` packet 1 is denominator 10 at coded width 282.
    #[test]
    fn regression_a_packet_shows_its_last_frame_and_later_packets_see_every_earlier_header() {
        let counts = headers_per_packet(FILMGRAIN);
        assert!(counts[1] > 1, "{counts:?}");
        assert_eq!((counts[2], counts[4]), (1, 1), "{counts:?}");
        for (index, seed) in [(1, 11206), (2, 7825), (4, 4444)] {
            let fg = &features(FILMGRAIN, index)["film_grain"];
            assert_eq!(fg["enabled"], true, "#{index}: {fg}");
            assert_eq!(fg["seed"], seed, "#{index}");
        }
        assert!(headers_per_packet(SUPERRES_RANDOM)[1] > 1);
        let v = features(SUPERRES_RANDOM, 1);
        assert_eq!(v["super_resolution"]["scale_denominator"], 10);
        assert_eq!(v["cdef"]["width"], 282);
    }

    /// The byte offset of the last Frame/FrameHeader OBU of `packet`.
    fn last_header_offset(packet: &[u8]) -> usize {
        use bitvue_av1_codec::obu::{ObuIterator, ObuType};
        let mut iter = ObuIterator::new(packet);
        let mut last = None;
        while let Some(Ok(found)) = iter.next_obu_with_offset() {
            if matches!(
                found.obu.header.obu_type,
                ObuType::Frame | ObuType::FrameHeader
            ) {
                last = Some(found.offset);
            }
        }
        last.expect("a packet with a frame header")
    }

    /// Metamorphic (#773): splitting every packet that carries several frame headers into
    /// "everything before its last header" and "its last header" leaves the decode order of
    /// the headers unchanged, so each shown frame keeps its values at its new index, and the
    /// hidden part answers with the hidden frame's own header (the first-header reading the
    /// bug used to show for the whole packet).
    #[test]
    fn metamorphic_splitting_off_the_hidden_frames_keeps_every_shown_frame() {
        for (name, data) in [
            ("filmgrain", FILMGRAIN),
            ("superres_random", SUPERRES_RANDOM),
            ("av1_test", AV1_IVF_FIXTURE),
        ] {
            let all = packets(data);
            let mut chunks: Vec<&[u8]> = Vec::new();
            let mut moved = Vec::new(); // (original index, index after the split)
            let mut hidden = Vec::new(); // index of a hidden-only packet after the split
            for (index, packet) in all.iter().enumerate().take(24) {
                let payloads =
                    bitvue_av1_codec::frame_header_full::find_frame_header_payloads(&packet.data);
                if payloads.len() > 1 {
                    let cut = last_header_offset(&packet.data);
                    hidden.push(chunks.len());
                    chunks.push(&packet.data[..cut]);
                    chunks.push(&packet.data[cut..]);
                } else {
                    chunks.push(&packet.data);
                }
                moved.push((index, chunks.len() - 1));
            }
            assert!(!hidden.is_empty(), "{name}: has a several-header packet");
            let split = crate::test_support::ivf_of_chunks(&chunks);
            for (before, after) in moved {
                let mut original = features(data, before);
                original["frame_index"] = json!(after);
                assert_eq!(features(&split, after), original, "{name} #{before}");
            }
            for index in hidden {
                assert_matches_header(
                    &format!("{name} hidden #{index}"),
                    &features(&split, index),
                    &shown_frame_header(&split, index),
                );
            }
        }
    }

    fn without_index(mut v: Value) -> Value {
        v.as_object_mut().unwrap().remove("frame_index");
        v
    }

    /// Indexes of the `show_existing_frame` packets of a clip.
    fn show_existing_packets(data: &[u8]) -> Vec<usize> {
        (0..packets(data).len())
            .filter(|&i| {
                find_frame_header_payloads(&packets(data)[i].data)
                    .last()
                    .is_some_and(|p| p[0] & 0x80 != 0)
            })
            .collect()
    }

    /// Regression (#830): a `show_existing_frame` packet answers with the frame it shows, not
    /// with the parser's placeholder header (a shown key frame with every tool at its default,
    /// which made every section null). All 58 such packets of the 14 fixtures show a frame with
    /// CDEF on.
    #[test]
    fn regression_a_show_existing_frame_packet_answers_with_the_frame_it_shows() {
        let mut seen = 0;
        for (name, data) in AV1_FIXTURES {
            for index in show_existing_packets(data) {
                let v = features(data, index);
                assert!(!v["cdef"].is_null(), "{name} #{index}: {v}");
                assert!(shown_frame_header(data, index).cdef_damping.enabled);
                seen += 1;
            }
        }
        assert_eq!(seen, 58);
    }

    /// Oracle (#830): FFmpeg's own AV1 header reader. `ffmpeg -i <clip> -c copy -bsf:v
    /// trace_headers -f null -` prints every coded header's syntax elements; replaying the slots
    /// (each `refresh_frame_flags`, spec 7.20) and taking slot `frame_to_show_map_idx` for every
    /// `show_existing_frame` (spec 7.21) gives these values for the 11 such packets of
    /// `superres_random`, whose shown frames each have their own superres denominator: (packet,
    /// coded width, `SuperresDenom`, CDEF damping, Y primary / secondary strength, luma
    /// restoration type). The same replay matched this module on all 62 packets of
    /// `superres_random`, `filmgrain`, `194x72` and `aomenc`.
    #[test]
    fn oracle_show_existing_frames_match_ffmpegs_header_reader() {
        let expected = [
            (3, 313, 9, 4, 0, 2, 2),
            (5, 282, 10, 4, 0, 2, 1),
            (7, 313, 9, 4, 11, 0, 2),
            (10, 313, 9, 4, 0, 2, 2),
            (12, 313, 9, 4, 0, 2, 2),
            (14, 188, 15, 4, 0, 2, 2),
            (17, 235, 12, 4, 0, 2, 2),
            (19, 217, 13, 4, 0, 2, 2),
            (21, 282, 10, 4, 0, 2, 1),
            (24, 176, 16, 4, 0, 2, 2),
            (26, 217, 13, 4, 0, 2, 2),
        ];
        assert_eq!(
            show_existing_packets(SUPERRES_RANDOM),
            expected.iter().map(|e| e.0).collect::<Vec<_>>()
        );
        for (index, width, denom, damping, pri, sec, lr) in expected {
            let v = features(SUPERRES_RANDOM, index);
            assert_eq!(v["cdef"]["width"], width, "#{index}");
            assert_eq!(
                v["super_resolution"]["scale_denominator"], denom,
                "#{index}"
            );
            assert_eq!(v["super_resolution"]["upscaled_width"], 352, "#{index}");
            assert_eq!(v["cdef"]["damping"], damping, "#{index}");
            assert_eq!(v["cdef"]["strengths"][0]["y_primary"], pri, "#{index}");
            assert_eq!(v["cdef"]["strengths"][0]["y_secondary"], sec, "#{index}");
            assert_eq!(v["loop_restoration"]["y_type"], lr, "#{index}");
            assert_eq!(v["loop_restoration"]["width"], width, "#{index}");
        }
        // Spot checks from the same replay on two more clips (194x72 #4: the only shown frame
        // of that clip with a primary strength; aomenc #2: luma restoration NONE, chroma not).
        assert_eq!(
            features(W194X72, 4)["cdef"]["strengths"][0]["y_primary"],
            11
        );
        assert_eq!(features(AOMENC, 2)["loop_restoration"]["y_type"], 0);
        assert_eq!(features(AOMENC, 8)["cdef"]["strengths"][0]["y_primary"], 1);
    }

    /// Equivalence class: a `show_existing_frame` of slot 0 or 7 (the index's range ends)
    /// appended after a key frame, which wrote every slot, is its own index and answers with the
    /// key frame's values (CDEF, loop restoration and grain on: `filmgrain`); the key frame is
    /// unchanged.
    #[test]
    fn a_show_existing_frame_of_a_key_frame_answers_with_the_key_frame() {
        let all = packets(FILMGRAIN);
        let key = without_index(features(FILMGRAIN, 0));
        for section in ["cdef", "loop_restoration", "film_grain"] {
            assert!(!key[section].is_null(), "{section}");
        }
        for slot in [0, 7] {
            let se = crate::test_support::show_existing_packet(slot);
            let stream = crate::test_support::ivf_of_chunks(&[&all[0].data, &se]);
            assert_eq!(features(&stream, 0), features(FILMGRAIN, 0));
            let v = features(&stream, 1);
            assert_eq!(v["frame_index"], 1);
            assert_eq!(without_index(v.clone()), key);
            assert_matches_header("show_existing", &v, &shown_frame_header(&stream, 1));
        }
    }

    /// Spec 7.21: showing a key frame again writes it into every slot -- its header values and
    /// the parser's reference state (`load_grain_params` of a slot reads the grain saved there).
    /// `filmgrain` packet 1 (a hidden frame and a shown one, each with its own grain seed) writes
    /// some slots, not all; after a `show_existing_frame` of a slot still holding the key frame, a
    /// `show_existing_frame` of a slot packet 1 wrote shows the key frame and its grain, not
    /// packet 1's. Synthetic (a decoder rejects it: a shown key frame is not showable again),
    /// since aomenc's forward key frames (`--enable-fwd-kf=1 --fwd-kf-dist=6`) gave streams that
    /// aomdec and dav1d both reject.
    #[test]
    fn showing_a_key_frame_again_writes_it_into_every_slot() {
        use bitvue_av1_codec::frame_header_full::RefFrameState;
        let all = packets(FILMGRAIN);
        let (_, seq) = bitvue_av1_codec::overlay_extraction::find_sequence_header(&all).unwrap();
        let mut state = RefFrameState::new();
        let refresh = all[..2]
            .iter()
            .flat_map(|f| find_frame_header_payloads(&f.data))
            .map(|p| parse_frame_header_full(&p, &seq, &mut state).unwrap())
            .skip(1)
            .fold(0u8, |acc, h| acc | h.refresh_frame_flags.unwrap());
        assert!(refresh != 0 && refresh != 0xFF, "{refresh:#x}");
        let written = refresh.trailing_zeros() as u8;
        let kept = (!refresh).trailing_zeros() as u8;
        let key = without_index(features(FILMGRAIN, 0));

        let (se_written, se_kept) = (
            crate::test_support::show_existing_packet(written),
            crate::test_support::show_existing_packet(kept),
        );
        // Without the key frame shown again, the written slot holds a frame of packet 1, with
        // other values and another grain seed.
        let plain = crate::test_support::ivf_of_chunks(&[&all[0].data, &all[1].data, &se_written]);
        let packet_1 = without_index(features(&plain, 2));
        assert_ne!(packet_1["film_grain"]["seed"], key["film_grain"]["seed"]);
        // With it, every slot holds the key frame again.
        let stream = crate::test_support::ivf_of_chunks(&[
            &all[0].data,
            &all[1].data,
            &se_kept,
            &se_written,
        ]);
        assert_eq!(without_index(features(&stream, 2)), key);
        assert_eq!(without_index(features(&stream, 3)), key);
    }

    /// Error injection: a `show_existing_frame` of a slot no earlier frame wrote (here the
    /// stream's first packet) is an error for that packet only; the key frame after it, which
    /// carries the sequence header, still answers.
    #[test]
    fn error_injection_showing_an_empty_slot_fails_only_that_packet() {
        let all = packets(FILMGRAIN);
        let se = crate::test_support::show_existing_packet(3);
        let stream = crate::test_support::ivf_of_chunks(&[&se, &all[0].data, &se]);
        assert_eq!(
            get_av1_features(&stream, 0).unwrap_err(),
            "show_existing_frame shows reference slot 3, which no earlier frame filled"
        );
        let key = without_index(features(FILMGRAIN, 0));
        assert_eq!(without_index(features(&stream, 1)), key);
        assert_eq!(without_index(features(&stream, 2)), key);
    }

    // ---- oracle from the encoder settings (test_data/README.md) ------------------------------

    /// Oracle: aomenc `--superres-denominator=9` / `=12` on 352x288 `testsrc2`; the coded width is
    /// the spec's `(UpscaledWidth * 8 + SuperresDenom / 2) / SuperresDenom` (5.9.8): 313 and 235.
    #[test]
    fn oracle_superres_denominators_and_widths_follow_the_encoder_settings() {
        for (data, denom, coded) in [(SUPERRES, 9, 313), (SUPERRES12, 12, 235)] {
            let v = features(data, 0);
            let sr = &v["super_resolution"];
            assert_eq!(sr["enabled"], true);
            assert_eq!(sr["scale_denominator"], denom);
            assert_eq!(sr["upscaled_width"], 352);
            assert_eq!(sr["upscaled_height"], 288);
            assert_eq!(v["cdef"]["width"], coded);
            assert_eq!(v["cdef"]["height"], 288);
            assert_eq!(v["loop_restoration"]["width"], coded);
        }
    }

    /// Oracle: aomenc `--film-grain-test=5/15/6`. Test vector 15 is the only one with
    /// `chroma_scaling_from_luma`; every grain clip has grain on its key frame, and a clip
    /// encoded without grain has `film_grain = null`.
    #[test]
    fn oracle_film_grain_follows_the_encoder_test_vectors() {
        for (data, cfl) in [
            (FILMGRAIN, false),
            (FILMGRAIN_CFL, true),
            (FILMGRAIN_LUMA, false),
        ] {
            let fg = &features(data, 0)["film_grain"];
            assert_eq!(fg["enabled"], true);
            assert_eq!(fg["chroma_scaling_from_luma"], cfl);
            // scaling_shift is coded as `grain_scaling_minus_8` (2 bits): 8..=11.
            assert!((8..=11).contains(&fg["scaling_shift"].as_u64().unwrap()));
            assert!(fg["ar_coeff_lag"].as_u64().unwrap() <= 3);
            assert!(fg["seed"].as_u64().unwrap() <= u64::from(u16::MAX));
        }
        for data in [AV1_IVF_FIXTURE, AOMENC, SUPERRES, GLOBALMOTION] {
            assert!(features(data, 0)["film_grain"].is_null());
        }
    }

    /// Oracle: `palette_114x136` was encoded with `--enable-cdef=0 --enable-restoration=0`, and
    /// no non-superres clip signals superres -- every section is null, not an empty object.
    #[test]
    fn oracle_tools_disabled_at_the_encoder_are_null() {
        for index in 0..2 {
            let v = features(PALETTE_114X136, index);
            for key in ["cdef", "loop_restoration", "film_grain", "super_resolution"] {
                assert!(v[key].is_null(), "#{index} {key}: {}", v[key]);
            }
        }
        for data in [AV1_IVF_FIXTURE, FILMGRAIN, GLOBALMOTION, W194X72] {
            assert!(features(data, 0)["super_resolution"].is_null());
        }
    }

    // ---- metamorphic ---------------------------------------------------------------------

    /// Metamorphic: the spec's superres width relation holds on every clip that signals superres,
    /// including `superres_random` (denominator chosen by the encoder).
    #[test]
    fn metamorphic_coded_width_follows_the_superres_relation() {
        for data in [SUPERRES, SUPERRES12, SUPERRES_RANDOM] {
            let v = features(data, 0);
            let sr = &v["super_resolution"];
            let denom = sr["scale_denominator"].as_u64().unwrap();
            assert!(
                (9..=16).contains(&denom),
                "SUPERRES_DENOM_MIN 9, 3 coded bits"
            );
            let upscaled = sr["upscaled_width"].as_u64().unwrap();
            assert_eq!(
                v["cdef"]["width"].as_u64().unwrap(),
                (upscaled * 8 + denom / 2) / denom
            );
        }
    }

    /// Metamorphic + boundary: the CDEF blocks tile the frame exactly in 8x8 steps, row-major,
    /// on 194x72 (width not a multiple of 8, so the last column starts at 192), 320x240 and
    /// 352x288; each block carries only its position, `cdef_idx` and `skip` -- no direction or
    /// per-block strength, which were placeholders (#983).
    #[test]
    fn metamorphic_cdef_blocks_tile_the_frame_row_major() {
        for data in [W194X72, AV1_IVF_FIXTURE, GLOBALMOTION] {
            let cdef = features(data, 0)["cdef"].clone();
            assert_eq!(cdef["block_status"], "complete");
            assert_eq!(cdef["provenance"], "verified");
            let (w, h) = (
                cdef["width"].as_u64().unwrap(),
                cdef["height"].as_u64().unwrap(),
            );
            let (cols, rows) = (w.div_ceil(8), h.div_ceil(8));
            let blocks = cdef["blocks"].as_array().unwrap();
            assert_eq!(blocks.len() as u64, cols * rows);
            for (i, b) in blocks.iter().enumerate() {
                let i = i as u64;
                assert_eq!(b["x"], (i % cols) * 8);
                assert_eq!(b["y"], (i / cols) * 8);
                assert_eq!(b["size"], 8);
                let keys: Vec<&String> = b.as_object().unwrap().keys().collect();
                assert_eq!(keys, ["cdef_idx", "size", "skip", "x", "y"]);
            }
            assert_eq!(blocks.last().unwrap()["x"], (cols - 1) * 8);
        }
        assert_eq!(
            features(W194X72, 0)["cdef"]["blocks"]
                .as_array()
                .unwrap()
                .last()
                .unwrap()["x"],
            192
        );
    }

    /// The blocks as the `cdef_oracle_test` print: one `R` line per row, each block its
    /// `cdef_idx` with an `s` suffix when skipped.
    fn cdef_rows(cdef: &Value) -> String {
        let cols = cdef["width"].as_u64().unwrap().div_ceil(8) as usize;
        let blocks = cdef["blocks"].as_array().unwrap();
        blocks
            .chunks(cols)
            .map(|row| {
                let cells: String = row
                    .iter()
                    .map(|b| {
                        let skip = if b["skip"] == true { "s" } else { "" };
                        format!(" {}{skip}", b["cdef_idx"])
                    })
                    .collect();
                format!("R{cells}\n")
            })
            .collect()
    }

    fn fnv(text: &str) -> u64 {
        text.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
            (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)
        })
    }

    /// Oracle (#983): packet 1 of the aomenc clip shows order hint 1, decoded fourth (after three
    /// hidden frames). An instrumented dav1d 1.5.5 (`bitvue-av1-codec`'s `cdef_oracle_test`
    /// module doc) printed that frame's 1,200 blocks: 57 filtered, 1,143 skipped, 848 of those in
    /// 64x64 units without a strength set. The FNV-1a digest of its rows is pinned; the counts
    /// are checked from the payload.
    #[test]
    fn oracle_aomenc_packet_1_blocks_match_dav1d() {
        let cdef = features(AOMENC, 1)["cdef"].clone();
        assert_eq!(cdef["block_status"], "complete");
        assert_eq!(cdef["provenance"], "verified");
        assert_eq!(cdef["cdef_bits"], 0);
        assert_eq!(cdef["strengths"].as_array().unwrap().len(), 1);
        assert_eq!(fnv(&cdef_rows(&cdef)), 716084959424671298);
        let blocks = cdef["blocks"].as_array().unwrap();
        let count = |f: &dyn Fn(&Value) -> bool| blocks.iter().filter(|b| f(b)).count();
        assert_eq!(count(&|b| b["skip"] == false && b["cdef_idx"] != -1), 57);
        assert_eq!(count(&|b| b["skip"] == true), 1143);
        assert_eq!(count(&|b| b["cdef_idx"] == -1), 848);
    }

    /// Oracle: `globalmotion` packet 16 is a `cdef_bits = 2` frame whose blocks use all four
    /// strength sets. The dav1d print of that frame: filtered blocks per set 82 / 116 / 161 / 51,
    /// skipped 710 more in units with a set, 464 in units without.
    #[test]
    fn a_two_bit_frame_uses_its_four_sets_like_dav1d() {
        let cdef = features(GLOBALMOTION, 16)["cdef"].clone();
        assert_eq!(cdef["cdef_bits"], 2);
        assert_eq!(cdef["strengths"].as_array().unwrap().len(), 4);
        assert_eq!(cdef["block_status"], "complete");
        let blocks = cdef["blocks"].as_array().unwrap();
        let filtered = |idx: i64| {
            blocks
                .iter()
                .filter(|b| b["cdef_idx"] == idx && b["skip"] == false)
                .count()
        };
        assert_eq!(
            [filtered(0), filtered(1), filtered(2), filtered(3)],
            [82, 116, 161, 51]
        );
        let skipped_with_set = blocks
            .iter()
            .filter(|b| b["cdef_idx"] != -1 && b["skip"] == true)
            .count();
        assert_eq!(skipped_with_set, 174 + 76 + 319 + 141);
        assert_eq!(blocks.iter().filter(|b| b["cdef_idx"] == -1).count(), 464);
    }

    /// Error injection: a damaged inter frame decodes part-way. The blocks the decode reached
    /// are sent and match the undamaged clip's where both stop at the same superblock; the rest
    /// are missing, not reported unfiltered.
    #[test]
    fn a_partly_decoded_frame_sends_only_the_blocks_it_reached() {
        let corrupted = crate::test_support::stream_with_a_corrupted_inter_frame();
        let cdef = features(&corrupted, 2)["cdef"].clone();
        assert_eq!(cdef["provenance"], "unverified");
        assert_eq!(cdef["block_status"], "partial");
        let all = (cdef["width"].as_u64().unwrap().div_ceil(8)
            * cdef["height"].as_u64().unwrap().div_ceil(8)) as usize;
        let n = cdef["blocks"].as_array().unwrap().len();
        assert!(n > 0 && n < all, "{n} of {all}");
        // Frame-level values come from the header, which the damage did not touch.
        let clean = features(AV1_IVF_FIXTURE, 2)["cdef"].clone();
        for key in ["damping", "cdef_bits", "strengths", "width", "height"] {
            assert_eq!(cdef[key], clean[key], "{key}");
        }
    }

    /// Boundary: CDEF off (intra block copy key frame, lossless clip) gives no CDEF section at
    /// all, so no blocks either way.
    #[test]
    fn frames_without_cdef_params_have_no_cdef_section() {
        assert!(features(AOMENC, 0)["cdef"].is_null());
        assert!(features(LOSSLESS_TILED, 0)["cdef"].is_null());
        assert!(!features(AOMENC, 1)["cdef"].is_null());
    }

    /// A packet whose decoded frame is not the one it shows (a frame followed by a
    /// `show_existing_frame` of the key frame): the header is the shown key frame's, the analysis
    /// session's frame is the decoded one, so the blocks are unknown -- sent as unavailable,
    /// never another frame's.
    #[test]
    fn blocks_of_a_frame_other_than_the_shown_one_are_not_sent() {
        let all = packets(FILMGRAIN);
        let mut mixed = all[1].data.clone();
        mixed.extend_from_slice(&crate::test_support::show_existing_packet(0)[2..]);
        let stream = crate::test_support::ivf_of_chunks(&[&all[0].data, &mixed]);
        let v = features(&stream, 1);
        let key = features(FILMGRAIN, 0);
        assert_eq!(v["cdef"]["strengths"], key["cdef"]["strengths"]);
        assert_eq!(v["cdef"]["block_status"], "unavailable");
        assert!(v["cdef"]["blocks"].as_array().unwrap().is_empty());
        assert!(v["cdef"]["provenance"].is_null());
        // The same packet without the trailing header shows its own frame, with its blocks.
        let plain = crate::test_support::ivf_of_chunks(&[&all[0].data, &all[1].data]);
        assert_eq!(features(&plain, 1)["cdef"]["block_status"], "complete");
    }

    /// Metamorphic: the restoration units tile the frame in `unit_size` steps and each carries
    /// the frame's luma type; rav1e's key frame uses SWITCHABLE (3) at 64, the film-grain clip
    /// SGRPROJ (2) at 128, superres SWITCHABLE on a 313-wide coded frame.
    #[test]
    fn metamorphic_restoration_units_tile_the_frame_with_the_luma_type() {
        for (data, y_type, unit) in [(RAV1E, 3, 64), (FILMGRAIN, 2, 128), (SUPERRES, 3, 128)] {
            let lr = features(data, 0)["loop_restoration"].clone();
            assert_eq!(lr["y_type"], y_type);
            assert_eq!(lr["unit_size"], unit);
            let (w, h) = (
                lr["width"].as_u64().unwrap(),
                lr["height"].as_u64().unwrap(),
            );
            let cols = w.div_ceil(unit);
            let units = lr["units"].as_array().unwrap();
            assert_eq!(units.len() as u64, cols * h.div_ceil(unit));
            for (i, u) in units.iter().enumerate() {
                let i = i as u64;
                assert_eq!(u["x"], (i % cols) * unit);
                assert_eq!(u["y"], (i / cols) * unit);
                assert_eq!(u["size"], unit);
                assert_eq!(u["restoration_type"], y_type);
            }
        }
    }

    /// Metamorphic: cutting the stream after packet `k` (rebuilt IVF of the first `k` packets)
    /// leaves every frame before `k` unchanged -- the scan reads nothing past `frame_index` --
    /// and moves the out-of-range boundary to `k`.
    #[test]
    fn metamorphic_a_stream_prefix_gives_the_same_frames() {
        let all = packets(AV1_IVF_FIXTURE);
        let k = 12;
        let chunks: Vec<&[u8]> = all[..k].iter().map(|p| &p.data[..]).collect();
        let prefix = crate::test_support::ivf_of_chunks(&chunks);
        for index in 0..k {
            assert_eq!(
                features(&prefix, index),
                features(AV1_IVF_FIXTURE, index),
                "#{index}"
            );
        }
        assert!(get_av1_features(&prefix, k)
            .unwrap_err()
            .contains("stream has 12 frames"));
    }

    /// Metamorphic: a junk packet appended after the last frame does not change any earlier
    /// frame (it is only parsed when it is the target or before it).
    #[test]
    fn metamorphic_a_trailing_undecodable_packet_only_breaks_itself() {
        let all = packets(LOSSLESS_TILED);
        let mut chunks: Vec<&[u8]> = all.iter().map(|p| &p.data[..]).collect();
        chunks.push(&[0x12, 0x00]);
        let stream = crate::test_support::ivf_of_chunks(&chunks);
        for index in 0..all.len() {
            assert_eq!(features(&stream, index), features(LOSSLESS_TILED, index));
        }
        assert_eq!(
            get_av1_features(&stream, all.len()).unwrap_err(),
            "frame has no Frame/FrameHeader OBU"
        );
    }

    // ---- boundary values -----------------------------------------------------------------

    /// Boundary: last index Ok, `len` and `usize::MAX` rejected with the frame count (the range
    /// check runs before `take(frame_index + 1)`, which would overflow at `usize::MAX`).
    #[test]
    fn boundary_index_len_and_usize_max_are_out_of_range() {
        let len = packets(LOSSLESS_TILED).len();
        assert_eq!(len, 3);
        assert_eq!(features(LOSSLESS_TILED, len - 1)["frame_index"], len - 1);
        for index in [len, len + 1, usize::MAX] {
            assert_eq!(
                get_av1_features(LOSSLESS_TILED, index).unwrap_err(),
                format!("frame_index {index} out of range (stream has 3 frames)")
            );
        }
    }

    /// Boundary: an IVF with a valid file header and no packets has no frame 0.
    #[test]
    fn boundary_an_ivf_with_no_packets_has_no_frame_zero() {
        let empty = crate::test_support::ivf_of_chunks(&[]);
        assert_eq!(
            get_av1_features(&empty, 0).unwrap_err(),
            "frame_index 0 out of range (stream has 0 frames)"
        );
    }

    // ---- error injection -----------------------------------------------------------------

    /// Error injection: bytes that are not an IVF file (empty, a cut file header, an H.264
    /// Annex B stream) fail as an IVF parse error, before the range check.
    #[test]
    fn error_injection_non_ivf_bytes_are_an_ivf_parse_error() {
        for (what, data) in [
            ("empty", &[][..]),
            ("16-byte header", &AV1_IVF_FIXTURE[..16]),
            ("h264", H264_ANNEX_B),
        ] {
            let err = get_av1_features(data, 0).unwrap_err();
            assert!(err.starts_with("IVF parse error: "), "{what}: {err}");
        }
    }

    /// Error injection (wrong codec): a VP9 IVF parses as IVF but has no AV1 sequence header.
    #[test]
    fn error_injection_vp9_ivf_has_no_sequence_header() {
        assert_eq!(
            get_av1_features(VP9_IVF, 0).unwrap_err(),
            "no sequence header found in the first few frames"
        );
        // Still range-checked first.
        assert!(get_av1_features(VP9_IVF, usize::MAX)
            .unwrap_err()
            .contains("out of range"));
    }

    /// Error injection: a packet with no frame header (temporal delimiter only) fails its own
    /// index and every later one (the scan passes through it, and says so as the shared
    /// `thread_ref_state_before`'s invalid-data error), while earlier frames stay Ok.
    #[test]
    fn error_injection_a_packet_without_a_frame_header_breaks_the_scan_from_there() {
        let all = packets(GLOBALMOTION);
        let stream =
            crate::test_support::ivf_of_chunks(&[&all[0].data, &[0x12, 0x00], &all[1].data]);
        assert_eq!(features(&stream, 0), features(GLOBALMOTION, 0));
        assert_eq!(
            get_av1_features(&stream, 1).unwrap_err(),
            "frame has no Frame/FrameHeader OBU"
        );
        assert_eq!(
            get_av1_features(&stream, 2).unwrap_err(),
            "Invalid data: frame has no Frame/FrameHeader OBU"
        );
    }

    /// Error injection: a sequence header followed by a one-byte frame header (a key frame cut
    /// after its first bits) is a parse error from the header parser, not a panic.
    #[test]
    fn error_injection_a_truncated_frame_header_is_a_parse_error() {
        let all = packets(GLOBALMOTION);
        let (seq_obu, _) =
            bitvue_av1_codec::overlay_extraction::find_sequence_header(&all).unwrap();
        let mut packet = vec![0x12, 0x00];
        packet.extend_from_slice(&seq_obu);
        packet.extend_from_slice(&[0x1A, 0x01, 0x00]); // FrameHeader OBU, 1-byte payload
        let stream = crate::test_support::ivf_of_chunks(&[&packet]);
        let err = get_av1_features(&stream, 0).unwrap_err();
        assert!(!err.is_empty());
        for other in [
            "IVF parse error",
            "out of range",
            "no sequence header",
            "no Frame/FrameHeader",
        ] {
            assert!(!err.contains(other), "{err}");
        }
    }

    proptest::proptest! {
        #![proptest_config(proptest::prelude::ProptestConfig::with_cases(64))]

        /// Property (equivalence partitioning over the index): Ok exactly for `index < len`,
        /// echoing the index; otherwise the out-of-range message.
        #[test]
        fn proptest_index_is_accepted_exactly_below_the_frame_count(index in 0usize..8) {
            let result = get_av1_features(LOSSLESS_TILED, index);
            proptest::prop_assert_eq!(result.is_ok(), index < 3);
            match result {
                Ok(v) => proptest::prop_assert_eq!(&v["frame_index"], &json!(index)),
                Err(e) => proptest::prop_assert!(e.contains("out of range"), "{}", e),
            }
        }

        /// Property (error injection): any truncation or single-byte corruption of a real clip
        /// returns Ok or Err, never panics; an Ok answer keeps the CDEF blocks consistent with
        /// its own width and height: inside the frame, on the 8x8 grid, all of it exactly when
        /// `block_status` says `complete`, none when `unavailable`.
        #[test]
        fn proptest_truncated_or_corrupted_clips_never_panic(
            cut in 0usize..=PALETTE_114X136.len(),
            at in 32usize..PALETTE_114X136.len(),
            xor in 1u8..=255,
            index in 0usize..2,
        ) {
            let truncated = &PALETTE_114X136[..cut];
            let _ = get_av1_features(truncated, index);
            let mut corrupted = W194X72.to_vec();
            let at = at % corrupted.len();
            corrupted[at] ^= xor;
            if let Ok(v) = get_av1_features(&corrupted, index) {
                let cdef = &v["cdef"];
                if !cdef.is_null() {
                    let w = cdef["width"].as_u64().unwrap();
                    let h = cdef["height"].as_u64().unwrap();
                    let blocks = cdef["blocks"].as_array().unwrap();
                    let all = w.div_ceil(8) * h.div_ceil(8);
                    let n = blocks.len() as u64;
                    match cdef["block_status"].as_str().unwrap() {
                        "complete" => proptest::prop_assert_eq!(n, all),
                        "partial" => proptest::prop_assert!(n > 0 && n < all),
                        status => {
                            proptest::prop_assert_eq!(status, "unavailable");
                            proptest::prop_assert_eq!(n, 0);
                        }
                    }
                    for b in blocks {
                        let (x, y) = (b["x"].as_u64().unwrap(), b["y"].as_u64().unwrap());
                        proptest::prop_assert!(x < w && y < h && x % 8 == 0 && y % 8 == 0);
                    }
                }
            }
        }
    }

    // ---- contract with the frontend wire types -------------------------------------------

    const FRAME_ANALYSIS_TS: &str =
        include_str!("../../../frontend/services/bridge/frameAnalysis.ts");

    /// `field: type` pairs of `export interface <name> { ... }` in a TS source.
    fn ts_fields(name: &str) -> Vec<(String, String)> {
        let start = FRAME_ANALYSIS_TS
            .find(&format!("export interface {name} {{"))
            .unwrap_or_else(|| panic!("{name} not in frameAnalysis.ts"));
        let body = &FRAME_ANALYSIS_TS[start..];
        let body = &body[body.find('{').unwrap() + 1..body.find("\n}").unwrap()];
        body.lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with("/") && !l.starts_with('*'))
            .map(|l| {
                let (field, ty) = l.trim_end_matches(';').split_once(": ").unwrap();
                (field.to_string(), ty.to_string())
            })
            .collect()
    }

    /// Checks `value` against a TS type written in `frameAnalysis.ts`.
    fn conforms(value: &Value, ty: &str, path: &str) {
        if let Some(inner) = ty.strip_suffix(" | null") {
            if !value.is_null() {
                conforms(value, inner, path);
            }
            return;
        }
        if let Some(elem) = ty.strip_suffix("[]") {
            let items = value
                .as_array()
                .unwrap_or_else(|| panic!("{path}: not an array"));
            for (i, item) in items.iter().enumerate() {
                conforms(item, elem, &format!("{path}[{i}]"));
            }
            return;
        }
        if ty.starts_with('"') {
            let allowed: Vec<&str> = ty.split(" | ").map(|v| v.trim_matches('"')).collect();
            let text = value
                .as_str()
                .unwrap_or_else(|| panic!("{path}: not a string"));
            assert!(allowed.contains(&text), "{path}: {text} not in {ty}");
            return;
        }
        match ty {
            "number" => assert!(
                value.is_u64() || value.is_i64(),
                "{path}: {value} is not a number"
            ),
            "string" => assert!(value.is_string(), "{path}: {value} is not a string"),
            "boolean" => assert!(value.is_boolean(), "{path}: {value} is not a boolean"),
            interface => {
                let object = value
                    .as_object()
                    .unwrap_or_else(|| panic!("{path}: not an object"));
                let fields = ts_fields(interface);
                let mut ts_keys: Vec<&str> = fields.iter().map(|(f, _)| f.as_str()).collect();
                let mut keys: Vec<&str> = object.keys().map(String::as_str).collect();
                ts_keys.sort_unstable();
                keys.sort_unstable();
                assert_eq!(keys, ts_keys, "{path}: fields differ from {interface}");
                for (field, ty) in &fields {
                    conforms(&object[field.as_str()], ty, &format!("{path}.{field}"));
                }
            }
        }
    }

    /// Contract: the result has exactly the fields of `Av1FeaturesWireResult` and its nested
    /// `*Wire` interfaces, with the declared JSON types -- on a frame with CDEF + LR + grain,
    /// one with CDEF + LR + superres, and one where every section is null.
    #[test]
    fn contract_result_matches_av1_features_wire_result() {
        let samples = [
            features(FILMGRAIN, 0),
            features(SUPERRES, 0),
            features(PALETTE_114X136, 0),
        ];
        assert!(!samples[0]["film_grain"].is_null() && !samples[1]["super_resolution"].is_null());
        for (i, v) in samples.iter().enumerate() {
            conforms(v, "Av1FeaturesWireResult", &format!("sample{i}"));
        }
        // The non-null sections of the first two samples cover every *Wire interface.
        for section in ["cdef", "loop_restoration", "film_grain"] {
            assert!(!samples[0][section].is_null(), "{section}");
        }
    }

    // ---- command -------------------------------------------------------------------------

    /// Differential: the command's result is exactly `get_av1_features` on the open stream's
    /// bytes, with the request id echoed.
    #[test]
    fn command_result_equals_the_direct_call() {
        let core = Core::new();
        crate::test_support::open_fixture_bytes(&core, "A", SUPERRES);
        let response = crate::dispatch(&core, &request(77, json!({"frame_index": 0})));
        assert_eq!(response.id, 77);
        assert_eq!(response.result.unwrap(), features(SUPERRES, 0));
    }

    /// Equivalence partitioning of bad params: missing, negative, string -> InvalidData.
    #[test]
    fn command_bad_params_are_invalid_data() {
        let core = Core::new();
        open_real_fixture(&core, "A");
        for params in [
            json!({}),
            json!({"frame_index": -1}),
            json!({"frame_index": "0"}),
        ] {
            let response = crate::dispatch(&core, &request(5, params.clone()));
            assert!(!response.ok, "{params}");
            assert_eq!(
                response.error.unwrap().code,
                WireErrorCode::InvalidData,
                "{params}"
            );
        }
    }

    /// Boundary + error injection through the wire: out-of-range (len, u64::MAX) and a VP9
    /// stream are FrameNotFound carrying the function's message, no offset.
    #[test]
    fn command_failures_are_frame_not_found_with_the_message() {
        let core = Core::new();
        open_real_fixture(&core, "A");
        let len = packets(AV1_IVF_FIXTURE).len();
        for index in [len as u64, u64::MAX] {
            let response = crate::dispatch(&core, &request(9, json!({"frame_index": index})));
            assert!(!response.ok);
            assert_eq!(response.id, 9);
            let error = response.error.unwrap();
            assert_eq!(error.code, WireErrorCode::FrameNotFound);
            assert_eq!(
                error.message,
                format!("frame_index {index} out of range (stream has {len} frames)")
            );
            assert_eq!(error.offset, None);
        }
        let vp9 = Core::new();
        crate::test_support::open_fixture_bytes(&vp9, "A", VP9_IVF);
        let error = crate::dispatch(&vp9, &request(10, json!({"frame_index": 0})))
            .error
            .unwrap();
        assert_eq!(error.code, WireErrorCode::FrameNotFound);
        assert_eq!(
            error.message,
            "no sequence header found in the first few frames"
        );
    }

    /// The command reads stream A only: B open, A closed is NotFound.
    #[test]
    fn command_reads_stream_a_only() {
        let core = Core::new();
        open_real_fixture(&core, "B");
        let response = crate::dispatch(&core, &request(11, json!({"frame_index": 0})));
        assert_eq!(response.error.unwrap().code, WireErrorCode::NotFound);
    }
}
