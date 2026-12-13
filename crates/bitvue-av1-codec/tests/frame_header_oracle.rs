//! Differential test for #783: every frame header of the AV1 IVF clips of `test_data/` (the
//! fuzz-corrupted ones aside), read by this crate and by FFmpeg.
//!
//! `frame_header_oracle.txt` is the output of `scripts/av1_frame_header_oracle.py`, which reads
//! the clips' frame headers with FFmpeg's `trace_headers` filter (an AV1 reader written
//! independently of this repository): per header, its length in bits and every coded syntax
//! element `FrameHeader` keeps. Here the same clips go through `PacketHeaders`, the path the
//! sidecar takes (the full parser with the reference-slot state threaded from the first packet),
//! and each element is read back out of the `FrameHeader`. The length catches a parser that reads
//! one bit too many or too few anywhere; the elements catch one that reads the right number of
//! bits into the wrong field.

use bitvue_av1_codec::frame_header::{LoopRestorationType, TxfmMode};
use bitvue_av1_codec::ivf::parse_ivf_frames;
use bitvue_av1_codec::{FrameHeader, FrameType, PacketHeaders};
use std::collections::HashMap;

/// One header of the oracle: `(clip, packet, bits, [(element, value)])`.
type OracleHeader = (String, usize, u64, Vec<(String, i64)>);

/// The headers of `frame_header_oracle.txt`, shapes expanded (see the script's doc).
fn expected() -> Vec<OracleHeader> {
    let mut shapes: HashMap<&str, Vec<String>> = HashMap::new();
    let mut headers = Vec::new();
    for line in include_str!("frame_header_oracle.txt").lines() {
        let cols: Vec<&str> = line.split('\t').collect();
        if cols[0] == "shape" {
            shapes.insert(cols[1], cols[2].split(' ').flat_map(expand).collect());
            continue;
        }
        let names = &shapes[cols[3]];
        let values: Vec<i64> = cols[4].split(' ').map(|v| v.parse().unwrap()).collect();
        assert_eq!(names.len(), values.len(), "{line}");
        headers.push((
            cols[0].to_string(),
            cols[1].parse().unwrap(),
            cols[2].parse().unwrap(),
            names.iter().cloned().zip(values).collect(),
        ));
    }
    headers
}

/// `name[i]*c` -> `name[i]`, `name[i+1]`, ... `name[i+c-1]`; anything else as it is.
fn expand(token: &str) -> Vec<String> {
    let Some((name, count)) = token.split_once('*') else {
        return vec![token.to_string()];
    };
    let open = name.rfind('[').unwrap();
    let first: usize = name[open + 1..name.len() - 1].parse().unwrap();
    (first..first + count.parse::<usize>().unwrap())
        .map(|i| format!("{}[{i}]", &name[..open]))
        .collect()
}

/// `name[a][b]` -> `("name", [a, b])`.
fn split_indices(element: &str) -> (&str, Vec<usize>) {
    let base = element.find('[').map_or(element, |i| &element[..i]);
    let indices = element[base.len()..]
        .split(['[', ']'])
        .filter(|s| !s.is_empty())
        .map(|s| s.parse().unwrap())
        .collect();
    (base, indices)
}

fn frame_type_code(t: FrameType) -> i64 {
    match t {
        FrameType::Key => 0,
        FrameType::Inter => 1,
        FrameType::IntraOnly => 2,
        FrameType::Switch => 3,
        other => panic!("not an AV1 frame type: {other:?}"),
    }
}

/// `lr_type` as coded: the inverse of the spec's `Remap_Lr_Type`.
fn lr_type_code(t: LoopRestorationType) -> i64 {
    match t {
        LoopRestorationType::None => 0,
        LoopRestorationType::Switchable => 1,
        LoopRestorationType::Wiener => 2,
        LoopRestorationType::SgrProj => 3,
    }
}

/// A coded secondary CDEF strength: `FrameHeader` keeps the meaning, where a coded 3 is 4.
fn cdef_sec_code(strength: u8) -> i64 {
    i64::from(if strength == 4 { 3 } else { strength })
}

fn log2(v: u32) -> i64 {
    i64::from(v.trailing_zeros())
}

/// The value `h` holds for the FFmpeg syntax element `element`; `None` for an element this test
/// does not know, which fails the test (the script and this mapping must list the same ones).
fn value_of(h: &FrameHeader, element: &str) -> Option<i64> {
    let (name, idx) = split_indices(element);
    let i = idx.first().copied().unwrap_or(0);
    let b = |v: bool| i64::from(v);
    let tiles = h.tiles.as_ref();
    let lr = &h.loop_restoration;
    let fg = &h.film_grain;
    let points = |p: &[(u8, u8)], scaling: bool| {
        p.get(i)
            .map_or(-1, |&(v, s)| i64::from(if scaling { s } else { v }))
    };
    let coeff = |c: &[i8]| c.get(i).map_or(-1, |&v| i64::from(v) + 128);
    let strength = |n: usize| {
        h.cdef_damping
            .strengths
            .get(i)
            .map(|s| [s.y_primary, s.y_secondary, s.uv_primary, s.uv_secondary][n])
    };
    Some(match name {
        "show_existing_frame" => b(h.show_existing_frame),
        "frame_to_show_map_idx" => i64::from(h.frame_to_show_map_idx?),
        "frame_type" => frame_type_code(h.frame_type),
        "show_frame" => b(h.show_frame),
        "error_resilient_mode" => b(h.error_resilient_mode),
        "allow_screen_content_tools" => b(h.allow_screen_content_tools),
        "force_integer_mv" => b(h.force_integer_mv),
        "order_hint" => i64::from(h.order_hint),
        "primary_ref_frame" => i64::from(h.primary_ref_frame),
        "refresh_frame_flags" => i64::from(h.refresh_frame_flags?),
        "ref_frame_idx" => i64::from(h.ref_frame_idx?[i]),
        "frame_width_minus_1" => i64::from(h.upscaled_width) - 1,
        "frame_height_minus_1" => i64::from(h.height) - 1,
        "use_superres" => b(h.super_resolution.enabled),
        "coded_denom" => i64::from(h.super_resolution.scale_denominator) - 9,
        "render_width_minus_1" => i64::from(h.render_width) - 1,
        "render_height_minus_1" => i64::from(h.render_height) - 1,
        "allow_intrabc" => b(h.allow_intrabc),
        "allow_high_precision_mv" => b(h.allow_high_precision_mv),
        "is_filter_switchable" => b(h.subpel_filter_switchable),
        "is_motion_mode_switchable" => b(h.switchable_motion_mode),
        "use_ref_frame_mvs" => b(h.use_ref_frame_mvs),
        "disable_frame_end_update_cdf" => b(h.disable_frame_end_update_cdf),
        "tile_cols_log2" => i64::from(tiles?.tile_cols_log2),
        "tile_rows_log2" => i64::from(tiles?.tile_rows_log2),
        "width_in_sbs_minus_1" => {
            let s = &tiles?.col_starts_sb;
            i64::from(s[i + 1] - s[i]) - 1
        }
        "height_in_sbs_minus_1" => {
            let s = &tiles?.row_starts_sb;
            i64::from(s[i + 1] - s[i]) - 1
        }
        "context_update_tile_id" => i64::from(tiles?.context_update_tile_id),
        "tile_size_bytes_minus1" => i64::from(tiles?.tile_size_bytes) - 1,
        "base_q_idx" => i64::from(h.base_q_idx?),
        "delta_q_y_dc" => i64::from(h.y_dc_delta_q?),
        "delta_q_u_dc" => i64::from(h.uv_dc_delta_q?),
        "delta_q_u_ac" => i64::from(h.uv_ac_delta_q?),
        "delta_q_v_dc" => i64::from(h.v_dc_delta_q?),
        "delta_q_v_ac" => i64::from(h.v_ac_delta_q?),
        "segmentation_enabled" => b(h.segmentation.enabled),
        "segmentation_update_map" => b(h.segmentation.update_map),
        "segmentation_temporal_update" => b(h.segmentation.temporal_update),
        "feature_enabled" => b(h.segmentation.feature_enabled[i][idx[1]]),
        "feature_value" => i64::from(h.segmentation.feature_data[i][idx[1]]),
        "delta_q_present" => b(h.delta_q_present),
        "delta_q_res" => i64::from(h.delta_q_res),
        "delta_lf_present" => b(h.delta_lf_present),
        "delta_lf_res" => i64::from(h.delta_lf_res),
        "delta_lf_multi" => b(h.delta_lf_multi),
        "loop_filter_level" => i64::from(h.loop_filter.level[i]),
        "loop_filter_sharpness" => i64::from(h.loop_filter.sharpness),
        "loop_filter_delta_enabled" => b(h.loop_filter.delta_enabled),
        "loop_filter_ref_deltas" => i64::from(h.loop_filter.ref_deltas[i]),
        "loop_filter_mode_deltas" => i64::from(h.loop_filter.mode_deltas[i]),
        "cdef_damping_minus_3" => i64::from(h.cdef_damping.damping) - 3,
        "cdef_bits" => i64::from(h.cdef_damping.bits),
        "cdef_y_pri_strength" => i64::from(strength(0)?),
        "cdef_y_sec_strength" => cdef_sec_code(strength(1)?),
        "cdef_uv_pri_strength" => i64::from(strength(2)?),
        "cdef_uv_sec_strength" => cdef_sec_code(strength(3)?),
        "lr_type" => lr_type_code([lr.y_type, lr.u_type, lr.v_type][i]),
        "lr_unit_shift" => log2(lr.unit_size) - 6,
        "lr_uv_shift" => log2(lr.unit_size) - log2(lr.uv_unit_size),
        // `tx_mode` as FFmpeg derives it: TX_MODE_LARGEST 1, TX_MODE_SELECT 2.
        "tx_mode" => match h.txfm_mode {
            TxfmMode::Only4x4 => 0,
            TxfmMode::Largest => 1,
            TxfmMode::Switchable => 2,
        },
        "reference_select" => b(h.reference_select),
        "skip_mode_present" => b(h.skip_mode_present),
        "allow_warped_motion" => b(h.allow_warped_motion),
        "reduced_tx_set" => b(h.reduced_tx_set),
        "is_global" => b(h.gm_type[i] != 0),
        "is_rot_zoom" => b(h.gm_type[i] == 2),
        "is_translation" => b(h.gm_type[i] == 1),
        "gm_params" => i64::from(h.gm_params[i][idx[1]]),
        "apply_grain" => b(fg.enabled),
        "grain_seed" => fg.seed as i64,
        "num_y_points" => fg.y_points.len() as i64,
        "point_y_value" => points(&fg.y_points, false),
        "point_y_scaling" => points(&fg.y_points, true),
        "chroma_scaling_from_luma" => b(fg.chroma_scaling_from_luma),
        "num_cb_points" => fg.cb_points.len() as i64,
        "point_cb_value" => points(&fg.cb_points, false),
        "point_cb_scaling" => points(&fg.cb_points, true),
        "num_cr_points" => fg.cr_points.len() as i64,
        "point_cr_value" => points(&fg.cr_points, false),
        "point_cr_scaling" => points(&fg.cr_points, true),
        "grain_scaling_minus_8" => i64::from(fg.scaling_shift) - 8,
        "ar_coeff_lag" => i64::from(fg.ar_coeff_lag),
        "ar_coeffs_y_plus_128" => coeff(&fg.ar_coeffs_y),
        "ar_coeffs_cb_plus_128" => coeff(&fg.ar_coeffs_uv),
        "ar_coeffs_cr_plus_128" => coeff(&fg.ar_coeffs_cr),
        "ar_coeff_shift_minus_6" => i64::from(fg.ar_coeff_shift) - 6,
        "grain_scale_shift" => i64::from(fg.grain_scale_shift),
        "cb_mult" => i64::from(fg.uv_mult[0]) + 128,
        "cb_luma_mult" => i64::from(fg.uv_luma_mult[0]) + 128,
        "cb_offset" => i64::from(fg.uv_offset[0]) + 256,
        "cr_mult" => i64::from(fg.uv_mult[1]) + 128,
        "cr_luma_mult" => i64::from(fg.uv_luma_mult[1]) + 128,
        "cr_offset" => i64::from(fg.uv_offset[1]) + 256,
        "overlap_flag" => b(fg.overlap),
        "clip_to_restricted_range" => b(fg.clip_to_restricted_range),
        "frame_presentation_time" => h.frame_presentation_time? as i64,
        "buffer_removal_time" => h.buffer_removal_time.get(i).copied()?? as i64,
        _ => return None,
    })
}

/// Every frame header of `clip` in decode order, with the packet it came in.
fn bitvue_headers(clip: &str) -> Vec<(usize, FrameHeader)> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../test_data")
        .join(clip);
    let data = std::fs::read(path).unwrap();
    let (_, frames) = parse_ivf_frames(&data).unwrap();
    let mut packets = PacketHeaders::new();
    frames
        .iter()
        .enumerate()
        .flat_map(|(i, frame)| {
            let headers = packets
                .read(&frame.data)
                .unwrap_or_else(|| panic!("{clip}: packet {i} does not read"));
            headers.into_iter().map(move |h| (i, h))
        })
        .collect()
}

/// The differences between FFmpeg's reading of `clip`'s headers and this crate's.
fn differences(clip: &str, oracle: &[&OracleHeader]) -> Vec<String> {
    let ours = bitvue_headers(clip);
    let mut out = Vec::new();
    for (n, (&(_, packet, bits, ref elements), (our_packet, h))) in
        oracle.iter().zip(&ours).enumerate()
    {
        let at = format!("{clip} header {n} (packet {packet})");
        if *our_packet != *packet {
            out.push(format!("{at}: bitvue has it in packet {our_packet}"));
            continue;
        }
        if h.header_size_bits != *bits {
            out.push(format!("{at}: {} bits, ffmpeg {bits}", h.header_size_bits));
        }
        for (element, want) in elements {
            match value_of(h, element) {
                Some(got) if got == *want => {}
                got => out.push(format!("{at}: {element} = {got:?}, ffmpeg {want}")),
            }
        }
    }
    if ours.len() < oracle.len() {
        out.push(format!(
            "{clip}: {} headers, ffmpeg {}",
            ours.len(),
            oracle.len()
        ));
    }
    out
}

fn by_clip(headers: &[OracleHeader]) -> Vec<(&str, Vec<&OracleHeader>)> {
    let mut clips: Vec<(&str, Vec<&OracleHeader>)> = Vec::new();
    for h in headers {
        match clips.last_mut() {
            Some((clip, list)) if *clip == h.0 => list.push(h),
            _ => clips.push((&h.0, vec![h])),
        }
    }
    clips
}

#[test]
fn every_frame_header_reads_like_ffmpeg() {
    let headers = expected();
    let failures: Vec<String> = by_clip(&headers)
        .into_iter()
        .flat_map(|(clip, oracle)| differences(clip, &oracle))
        .collect();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// The table covers every AV1 IVF clip, so a new clip is not silently left out.
#[test]
fn the_table_covers_every_av1_clip() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test_data");
    let mut clips: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.ends_with(".ivf") && !name.contains("fuzz"))
        .filter(|name| std::fs::read(dir.join(name)).unwrap().get(8..12) == Some(b"AV01"))
        .collect();
    clips.sort();
    let headers = expected();
    let mut listed: Vec<&str> = by_clip(&headers).iter().map(|(c, _)| *c).collect();
    listed.sort();
    assert_eq!(clips, listed);
}

/// The table is not vacuous: it holds the elements the comparison is meant to reach.
#[test]
fn the_table_reaches_every_header_section() {
    let headers = expected();
    let seen: std::collections::HashSet<&str> = headers
        .iter()
        .flat_map(|h| h.3.iter().map(|(e, _)| split_indices(e).0))
        .collect();
    for section in [
        "frame_to_show_map_idx",
        "ref_frame_idx",
        "coded_denom",
        "render_width_minus_1",
        "context_update_tile_id",
        "delta_q_v_ac",
        "feature_value",
        "delta_lf_multi",
        "cdef_uv_sec_strength",
        "lr_uv_shift",
        "skip_mode_present",
        "gm_params",
        "ar_coeffs_cr_plus_128",
        "cr_offset",
        "buffer_removal_time",
    ] {
        assert!(seen.contains(section), "{section}");
    }
    assert!(headers.len() > 500, "{}", headers.len());
}

bitvue_test_alloc::install!();
