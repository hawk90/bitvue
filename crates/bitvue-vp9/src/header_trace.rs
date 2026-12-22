//! Where each syntax element of a parsed frame header sits in the frame: the elements of
//! uncompressed_header() and trailing_bits() (VP9 Bitstream Specification v0.6, 6.2), of a
//! superframe_index() (Annex B) and the tile sizes of the frame's tile data (6.4).
//!
//! The parser keeps values, not positions. The positions follow from the values: every element
//! of uncompressed_header() is a fixed-width f(n) / su(n) or an increment, and which elements
//! are coded depends only on values the header holds. Element names are FFmpeg `trace_headers`'
//! (`cbs_vp9_syntax_template.c`), so a trace of these elements can be compared with FFmpeg's
//! line for line (bit position, name, value); `tests/ffmpeg_trace_oracle_test.rs` does that for
//! every frame of every VP9 clip in test_data and the synthetic streams.

use crate::frame_header::{
    calc_max_log2_tile_cols, calc_min_log2_tile_cols, sb64_cols, ColorSpace, FrameHeader,
    FrameType, InterpolationFilter,
};

/// One coded syntax element.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeaderElement {
    /// Bit position from the first bit of the frame (of the superframe index for its elements).
    pub bit: u64,
    /// Coded length in bits (0 for an increment read with no bits).
    pub bits: u32,
    /// FFmpeg `trace_headers` name (`frame_width_minus_1`, `ref_frame_idx[1]`, ...).
    pub name: String,
    /// The value as coded (`frame_width_minus_1` is the width minus 1, a sign-coded delta is
    /// signed).
    pub value: i64,
}

/// Collects elements and the position.
#[derive(Default)]
struct Trace {
    bit: u64,
    out: Vec<HeaderElement>,
}

impl Trace {
    fn push(&mut self, name: impl Into<String>, bits: u32, value: i64) {
        self.out.push(HeaderElement {
            bit: self.bit,
            bits,
            name: name.into(),
            value,
        });
        self.bit += u64::from(bits);
    }

    /// f(n).
    fn f(&mut self, name: impl Into<String>, bits: u32, value: impl Into<i64>) {
        self.push(name, bits, value.into());
    }

    /// f(1) of a flag.
    fn flag(&mut self, name: impl Into<String>, value: bool) {
        self.push(name, 1, i64::from(value));
    }

    /// su(n): n magnitude bits and a sign bit, one element.
    fn su(&mut self, name: impl Into<String>, bits: u32, value: impl Into<i64>) {
        self.push(name, bits + 1, value.into());
    }

    /// An increment from `min` to `value`, a terminating 0 when below `max`.
    fn increment(&mut self, name: &str, min: u32, max: u32, value: u32) {
        let ones = value.saturating_sub(min);
        let bits = ones + u32::from(value < max);
        self.push(name, bits, i64::from(value));
    }
}

/// The elements of uncompressed_header() and trailing_bits() of a header as
/// `parse_frame_header_with_state` returned it, in coded order.
pub fn uncompressed_header_elements(h: &FrameHeader) -> Vec<HeaderElement> {
    let mut t = Trace::default();
    t.f("frame_marker", 2, 2);
    t.f("profile_low_bit", 1, h.profile & 1);
    t.f("profile_high_bit", 1, h.profile >> 1);
    if h.profile == 3 {
        t.f("reserved_zero", 1, 0);
    }
    t.flag("show_existing_frame", h.show_existing_frame);
    if h.show_existing_frame {
        t.f("frame_to_show_map_idx", 3, h.frame_to_show_map_idx);
        trailing_bits(&mut t);
        return t.out;
    }
    let key = h.frame_type == FrameType::Key;
    t.flag("frame_type", !key);
    t.flag("show_frame", h.show_frame);
    t.flag("error_resilient_mode", h.error_resilient_mode);
    if key {
        frame_sync_code(&mut t);
        color_config(&mut t, h);
        frame_size(&mut t, h);
        render_size(&mut t, h);
    } else {
        if !h.show_frame {
            t.flag("intra_only", h.intra_only);
        }
        if !h.error_resilient_mode {
            t.f("reset_frame_context", 2, h.reset_frame_context);
        }
        if h.intra_only {
            frame_sync_code(&mut t);
            if h.profile > 0 {
                color_config(&mut t, h);
            }
            t.f("refresh_frame_flags", 8, h.refresh_frame_flags);
            frame_size(&mut t, h);
            render_size(&mut t, h);
        } else {
            t.f("refresh_frame_flags", 8, h.refresh_frame_flags);
            for i in 0..3 {
                t.f(format!("ref_frame_idx[{i}]"), 3, h.ref_frame_idx[i]);
                t.flag(
                    format!("ref_frame_sign_bias[{}]", i + 1),
                    h.ref_frame_sign_bias[i + 1],
                );
            }
            // frame_size_with_refs(): found_ref[i] until one is 1.
            let mut found = false;
            for i in 0..3u8 {
                let hit = h.found_ref == Some(i);
                t.flag(format!("found_ref[{i}]"), hit);
                if hit {
                    found = true;
                    break;
                }
            }
            if !found {
                frame_size(&mut t, h);
            }
            render_size(&mut t, h);
            t.flag("allow_high_precision_mv", h.allow_high_precision_mv);
            let switchable = h.interpolation_filter == InterpolationFilter::Switchable;
            t.flag("is_filter_switchable", switchable);
            if !switchable {
                t.f(
                    "raw_interpolation_filter_type",
                    2,
                    filter_literal(h.interpolation_filter),
                );
            }
        }
    }
    if !h.error_resilient_mode {
        t.flag("refresh_frame_context", h.refresh_frame_context);
        t.flag(
            "frame_parallel_decoding_mode",
            h.frame_parallel_decoding_mode,
        );
    }
    t.f("frame_context_idx", 2, h.frame_context_idx);
    loop_filter_params(&mut t, h);
    quantization_params(&mut t, h);
    segmentation_params(&mut t, h);
    let sb64 = sb64_cols(h.width);
    t.increment(
        "tile_cols_log2",
        calc_min_log2_tile_cols(sb64).into(),
        calc_max_log2_tile_cols(sb64).into(),
        h.tile_cols_log2.into(),
    );
    t.increment("tile_rows_log2", 0, 2, h.tile_rows_log2.into());
    t.f("header_size_in_bytes", 16, h.header_size_in_bytes);
    trailing_bits(&mut t);
    t.out
}

fn trailing_bits(t: &mut Trace) {
    while !t.bit.is_multiple_of(8) {
        t.f("zero_bit", 1, 0);
    }
}

fn frame_sync_code(t: &mut Trace) {
    t.f("frame_sync_byte_0", 8, 0x49);
    t.f("frame_sync_byte_1", 8, 0x83);
    t.f("frame_sync_byte_2", 8, 0x42);
}

fn color_config(t: &mut Trace, h: &FrameHeader) {
    if h.profile >= 2 {
        t.flag("ten_or_twelve_bit", h.bit_depth == 12);
    }
    t.f("color_space", 3, h.color_space as u8);
    let four_four_four_capable = h.profile == 1 || h.profile == 3;
    if h.color_space != ColorSpace::Srgb {
        t.flag("color_range", h.color_range);
        if four_four_four_capable {
            t.flag("subsampling_x", h.subsampling_x);
            t.flag("subsampling_y", h.subsampling_y);
            t.f("reserved_zero", 1, 0);
        }
    } else if four_four_four_capable {
        t.f("reserved_zero", 1, 0);
    }
}

fn frame_size(t: &mut Trace, h: &FrameHeader) {
    t.f("frame_width_minus_1", 16, i64::from(h.width) - 1);
    t.f("frame_height_minus_1", 16, i64::from(h.height) - 1);
}

fn render_size(t: &mut Trace, h: &FrameHeader) {
    t.flag(
        "render_and_frame_size_different",
        h.render_and_frame_size_different,
    );
    if h.render_and_frame_size_different {
        t.f("render_width_minus_1", 16, i64::from(h.render_width) - 1);
        t.f("render_height_minus_1", 16, i64::from(h.render_height) - 1);
    }
}

/// The coded literal of an interpolation filter (literal_to_type inverted).
fn filter_literal(f: InterpolationFilter) -> i64 {
    match f {
        InterpolationFilter::EightTapSmooth => 0,
        InterpolationFilter::EightTap => 1,
        InterpolationFilter::EightTapSharp => 2,
        InterpolationFilter::Bilinear | InterpolationFilter::Switchable => 3,
    }
}

fn loop_filter_params(t: &mut Trace, h: &FrameHeader) {
    let lf = &h.loop_filter;
    t.f("loop_filter_level", 6, lf.level);
    t.f("loop_filter_sharpness", 3, lf.sharpness);
    t.flag("loop_filter_delta_enabled", lf.mode_ref_delta_enabled);
    if !lf.mode_ref_delta_enabled {
        return;
    }
    t.flag("loop_filter_delta_update", lf.mode_ref_delta_update);
    if !lf.mode_ref_delta_update {
        return;
    }
    for i in 0..4 {
        t.flag(format!("update_ref_delta[{i}]"), lf.update_ref_delta[i]);
        if lf.update_ref_delta[i] {
            t.su(format!("loop_filter_ref_deltas[{i}]"), 6, lf.ref_deltas[i]);
        }
    }
    for i in 0..2 {
        t.flag(format!("update_mode_delta[{i}]"), lf.update_mode_delta[i]);
        if lf.update_mode_delta[i] {
            t.su(
                format!("loop_filter_mode_deltas[{i}]"),
                6,
                lf.mode_deltas[i],
            );
        }
    }
}

/// delta_q(): delta_coded, then su(4) when the delta is not 0.
fn delta_q(t: &mut Trace, name: &str, v: i8) {
    t.flag(format!("{name}.delta_coded"), v != 0);
    if v != 0 {
        t.su(format!("{name}.delta_q"), 4, v);
    }
}

fn quantization_params(t: &mut Trace, h: &FrameHeader) {
    let q = &h.quantization;
    t.f("base_q_idx", 8, q.base_q_idx);
    delta_q(t, "delta_q_y_dc", q.delta_q_y_dc);
    delta_q(t, "delta_q_uv_dc", q.delta_q_uv_dc);
    delta_q(t, "delta_q_uv_ac", q.delta_q_uv_ac);
}

/// read_prob(): prob_coded, then f(8) when the probability is not 255.
fn prob(t: &mut Trace, name: &str, p: u8) {
    t.flag(format!("{name}.prob_coded"), p != 255);
    if p != 255 {
        t.f(format!("{name}.prob"), 8, p);
    }
}

/// segmentation_feature_bits[] / segmentation_feature_signed[].
const FEATURE_BITS: [u32; 4] = [8, 6, 2, 0];
const FEATURE_SIGNED: [bool; 4] = [true, true, false, false];

fn segmentation_params(t: &mut Trace, h: &FrameHeader) {
    let s = &h.segmentation;
    t.flag("segmentation_enabled", s.enabled);
    if !s.enabled {
        return;
    }
    t.flag("segmentation_update_map", s.update_map);
    if s.update_map {
        for (i, &p) in s.tree_probs.iter().enumerate() {
            prob(t, &format!("segmentation_tree_probs[{i}]"), p);
        }
        t.flag("segmentation_temporal_update", s.temporal_update);
        if s.temporal_update {
            for (i, &p) in s.pred_probs.iter().enumerate() {
                prob(t, &format!("segmentation_pred_prob[{i}]"), p);
            }
        }
    }
    t.flag("segmentation_update_data", s.update_data);
    if !s.update_data {
        return;
    }
    t.flag("segmentation_abs_or_delta_update", s.abs_or_delta_update);
    for i in 0..8 {
        for j in 0..4 {
            let on = s.feature_enabled[i][j];
            t.flag(format!("feature_enabled[{i}][{j}]"), on);
            if on && FEATURE_BITS[j] > 0 {
                let v = s.feature_data[i][j];
                t.f(
                    format!("feature_value[{i}][{j}]"),
                    FEATURE_BITS[j],
                    i64::from(v.unsigned_abs()),
                );
                if FEATURE_SIGNED[j] {
                    t.flag(format!("feature_sign[{i}][{j}]"), v < 0);
                }
            }
        }
    }
}

/// The superframe_index() at the end of `packet`, if it has one (see
/// [`crate::has_superframe_index`]): the byte offset of the index in the packet and its
/// elements, positions from the index's first bit.
pub fn superframe_index_elements(packet: &[u8]) -> Option<(usize, Vec<HeaderElement>)> {
    if !crate::has_superframe_index(packet) {
        return None;
    }
    let marker = *packet.last()?;
    let bytes_per_framesize = u32::from((marker >> 3) & 3) + 1;
    let frames = usize::from(marker & 7) + 1;
    let size = 2 + frames * bytes_per_framesize as usize;
    let start = packet.len() - size;
    let mut t = Trace::default();
    let marker_fields = |t: &mut Trace| {
        t.f("superframe_marker", 3, marker >> 5);
        t.f("bytes_per_framesize_minus_1", 2, (marker >> 3) & 3);
        t.f("frames_in_superframe_minus_1", 3, marker & 7);
    };
    marker_fields(&mut t);
    for i in 0..frames {
        let at = start + 1 + i * bytes_per_framesize as usize;
        let value = packet[at..at + bytes_per_framesize as usize]
            .iter()
            .rev()
            .fold(0i64, |acc, &b| (acc << 8) | i64::from(b));
        t.push(format!("frame_sizes[{i}]"), 8 * bytes_per_framesize, value);
    }
    marker_fields(&mut t);
    Some((start, t.out))
}

/// One tile of a frame's tile data (6.4): its row and column, the byte offset of its
/// `tile_size` (`None` for the last tile, which has none) and of its data, and its size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TileSpan {
    pub row: u32,
    pub col: u32,
    pub tile_size_offset: Option<usize>,
    pub offset: usize,
    pub size: usize,
}

/// The tiles of `frame` (the frame's bytes, `h` its header): every tile but the last starts with
/// its f(32) `tile_size`, the last takes the rest (6.4). An error when a size runs past the end
/// of the frame or the frame ends before the tile data; the tiles before that are not returned.
pub fn tile_spans(frame: &[u8], h: &FrameHeader) -> Result<Vec<TileSpan>, String> {
    if h.show_existing_frame {
        return Ok(Vec::new());
    }
    let mut at = h.uncompressed_header_bytes as usize + usize::from(h.header_size_in_bytes);
    if at > frame.len() {
        return Err(format!(
            "The headers end at byte {at}, past the frame's {} bytes",
            frame.len()
        ));
    }
    let (rows, cols) = (h.num_tile_rows(), h.num_tile_cols());
    let mut out = Vec::with_capacity((rows * cols) as usize);
    for row in 0..rows {
        for col in 0..cols {
            let last = row == rows - 1 && col == cols - 1;
            if last {
                out.push(TileSpan {
                    row,
                    col,
                    tile_size_offset: None,
                    offset: at,
                    size: frame.len() - at,
                });
                continue;
            }
            let Some(field) = frame.get(at..at + 4) else {
                return Err(format!(
                    "tile_size of tile ({row}, {col}) at byte {at} is past the frame's {} bytes",
                    frame.len()
                ));
            };
            let size = u32::from_be_bytes([field[0], field[1], field[2], field[3]]) as usize;
            let data = at + 4;
            if size > frame.len() - data {
                return Err(format!(
                    "tile_size {size} of tile ({row}, {col}) at byte {at} runs past the frame's {} bytes",
                    frame.len()
                ));
            }
            out.push(TileSpan {
                row,
                col,
                tile_size_offset: Some(at),
                offset: data,
                size,
            });
            at = data + size;
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn show_existing_frame_is_its_marker_profile_and_slot() {
        let h = FrameHeader {
            profile: 3,
            show_existing_frame: true,
            frame_to_show_map_idx: 6,
            ..Default::default()
        };
        let elements = uncompressed_header_elements(&h);
        let names: Vec<(u64, u32, &str, i64)> = elements
            .iter()
            .map(|e| (e.bit, e.bits, e.name.as_str(), e.value))
            .collect();
        assert_eq!(
            names,
            vec![
                (0, 2, "frame_marker", 2),
                (2, 1, "profile_low_bit", 1),
                (3, 1, "profile_high_bit", 1),
                (4, 1, "reserved_zero", 0),
                (5, 1, "show_existing_frame", 1),
                (6, 3, "frame_to_show_map_idx", 6),
                (9, 1, "zero_bit", 0),
                (10, 1, "zero_bit", 0),
                (11, 1, "zero_bit", 0),
                (12, 1, "zero_bit", 0),
                (13, 1, "zero_bit", 0),
                (14, 1, "zero_bit", 0),
                (15, 1, "zero_bit", 0),
            ]
        );
    }

    #[test]
    fn superframe_index_elements_read_little_endian_sizes() {
        let mut packet = vec![0xAA; 0x0123];
        packet.extend_from_slice(&[0xC8 | 1, 0x23, 0x01, 0x05, 0x00, 0xC8 | 1]);
        // 0xC9: superframe marker 6, 2 bytes per size, 2 frames.
        let (start, e) = superframe_index_elements(&packet).unwrap();
        assert_eq!(start, 0x0123);
        let got: Vec<(u64, u32, &str, i64)> = e
            .iter()
            .map(|e| (e.bit, e.bits, e.name.as_str(), e.value))
            .collect();
        assert_eq!(
            got,
            vec![
                (0, 3, "superframe_marker", 6),
                (3, 2, "bytes_per_framesize_minus_1", 1),
                (5, 3, "frames_in_superframe_minus_1", 1),
                (8, 16, "frame_sizes[0]", 0x0123),
                (24, 16, "frame_sizes[1]", 5),
                (40, 3, "superframe_marker", 6),
                (43, 2, "bytes_per_framesize_minus_1", 1),
                (45, 3, "frames_in_superframe_minus_1", 1),
            ]
        );
        assert!(superframe_index_elements(&[0x82, 0x49]).is_none());
    }

    fn tiled(rows_log2: u8, cols_log2: u8, header_size: u16) -> FrameHeader {
        FrameHeader {
            tile_rows_log2: rows_log2,
            tile_cols_log2: cols_log2,
            uncompressed_header_bytes: 3,
            header_size_in_bytes: header_size,
            ..Default::default()
        }
    }

    #[test]
    fn tiles_carry_a_size_except_the_last() {
        // 3 header bytes, 2 compressed header bytes, then 2 tiles: (0,0) of 3 bytes, the rest.
        let frame = [9, 9, 9, 8, 8, 0, 0, 0, 3, 1, 2, 3, 4, 5];
        let tiles = tile_spans(&frame, &tiled(0, 1, 2)).unwrap();
        assert_eq!(
            tiles,
            vec![
                TileSpan {
                    row: 0,
                    col: 0,
                    tile_size_offset: Some(5),
                    offset: 9,
                    size: 3
                },
                TileSpan {
                    row: 0,
                    col: 1,
                    tile_size_offset: None,
                    offset: 12,
                    size: 2
                },
            ]
        );
        // One tile: all of the rest, no tile_size.
        let one = tile_spans(&frame, &tiled(0, 0, 2)).unwrap();
        assert_eq!((one.len(), one[0].offset, one[0].size), (1, 5, 9));
    }

    #[test]
    fn a_tile_size_past_the_frame_is_an_error() {
        let frame = [9, 9, 9, 8, 8, 0, 0, 0, 30, 1, 2, 3];
        let e = tile_spans(&frame, &tiled(1, 0, 2)).unwrap_err();
        assert!(e.contains("runs past"), "{e}");
        let e = tile_spans(&frame[..7], &tiled(1, 0, 2)).unwrap_err();
        assert!(e.contains("past the frame"), "{e}");
        let e = tile_spans(&frame[..4], &tiled(0, 0, 2)).unwrap_err();
        assert!(e.contains("The headers end"), "{e}");
    }
}
