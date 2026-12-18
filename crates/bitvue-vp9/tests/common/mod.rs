//! Test-side VP9 bit writer and uncompressed header writer (#1125).
//!
//! The writer follows FFmpeg's `cbs_vp9_syntax_template.c` (VP9 Bitstream Specification v0.6,
//! 6.2 uncompressed_header(), 6.2.14 tile_info(), Annex B superframe_index()), not
//! `bitvue_vp9`'s parser, and logs every element as FFmpeg's `trace_headers` names it
//! (`bit position`, `name`, `value`), so one writer gives two checks: the log against FFmpeg's
//! trace of a real clip, and the written bytes against the frame's first bytes.
//!
//! The writer takes the parsed [`FrameHeader`] as the values to write but derives every syntax
//! condition itself: the profile's color_config() fields, which elements an intra-only, inter,
//! error resilient or show-existing frame codes, the frame width `frame_size_with_refs()` takes
//! from the reference slots it tracks ([`RefSlots`], like FFmpeg's `vp9->ref[]`) and the
//! tile_info() bounds of that width. A wrong derivation in the parser shows up as a different
//! trace or different bits.
#![allow(dead_code)]
// The writer indexes syntax arrays the way the syntax tables do.
#![allow(clippy::needless_range_loop)]

use bitvue_vp9::{ColorSpace, FrameHeader, FrameType, InterpolationFilter};

/// One traced syntax element: bit position in the frame (or superframe index), name, value.
pub type TraceLine = (u64, String, i64);

/// MSB-first bit writer with an FFmpeg-style trace.
#[derive(Default, Clone)]
pub struct W {
    pub bits: Vec<bool>,
    pub log: Vec<TraceLine>,
}

impl W {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn pos(&self) -> u64 {
        self.bits.len() as u64
    }

    fn raw(&mut self, n: u32, v: u64) {
        for i in (0..n).rev() {
            self.bits.push((v >> i) & 1 == 1);
        }
    }

    /// f(n), traced as unsigned.
    pub fn u(&mut self, name: impl Into<String>, n: u32, v: u64) {
        let name = name.into();
        assert!(v < (1u64 << n), "{name} = {v} does not fit f({n})");
        let pos = self.pos();
        self.raw(n, v);
        self.log.push((pos, name, v as i64));
    }

    pub fn f(&mut self, name: impl Into<String>, b: bool) {
        self.u(name, 1, u64::from(b));
    }

    /// su(n): n-bit magnitude then a sign bit, one traced element (FFmpeg's `ss()`).
    pub fn su(&mut self, name: impl Into<String>, n: u32, v: i64) {
        let name = name.into();
        assert!(
            v.unsigned_abs() < (1u64 << n),
            "{name} = {v} does not fit su({n})"
        );
        let pos = self.pos();
        self.raw(n, v.unsigned_abs());
        self.raw(1, u64::from(v < 0));
        self.log.push((pos, name, v));
    }

    /// FFmpeg's `increment(name, min, max)`: a 1 per step above `min`, a closing 0 below `max`,
    /// one traced element holding the value (no bits when `min` == `max`).
    pub fn increment(&mut self, name: &str, min: u32, max: u32, v: u32) {
        assert!(
            (min..=max).contains(&v),
            "{name} = {v} outside {min}..={max}"
        );
        let pos = self.pos();
        for _ in min..v {
            self.raw(1, 1);
        }
        if v < max {
            self.raw(1, 0);
        }
        self.log.push((pos, name.to_string(), v.into()));
    }

    /// trailing_bits(): zero_bit up to the byte boundary.
    pub fn trailing_bits(&mut self) {
        while !self.bits.len().is_multiple_of(8) {
            self.f("zero_bit", false);
        }
    }

    /// The bits as bytes, the last byte padded with zero bits.
    pub fn bytes(&self) -> Vec<u8> {
        self.bits
            .chunks(8)
            .map(|c| {
                c.iter()
                    .enumerate()
                    .fold(0u8, |acc, (i, b)| acc | (u8::from(*b) << (7 - i)))
            })
            .collect()
    }
}

/// RefFrameWidth / RefFrameHeight of the eight slots (spec 8.10), as the writer tracks them.
#[derive(Default, Clone)]
pub struct RefSlots(pub [(u32, u32); 8]);

/// Sb64Cols of a frame width (spec 7.2).
fn sb64_cols(width: u32) -> u32 {
    (width.div_ceil(8) + 7) >> 3
}

/// calc_min_log2_tile_cols / calc_max_log2_tile_cols (spec 9.3).
pub fn tile_cols_bounds(width: u32) -> (u32, u32) {
    let sb64 = sb64_cols(width);
    let mut min = 0;
    while (64u32 << min) < sb64 {
        min += 1;
    }
    let mut max = 1;
    while (sb64 >> max) >= 4 {
        max += 1;
    }
    (min, max - 1)
}

/// The coded literal of an interpolation filter (literal_to_type inverted).
fn filter_literal(f: InterpolationFilter) -> u64 {
    match f {
        InterpolationFilter::EightTapSmooth => 0,
        InterpolationFilter::EightTap => 1,
        InterpolationFilter::EightTapSharp => 2,
        InterpolationFilter::Bilinear => 3,
        InterpolationFilter::Switchable => unreachable!(),
    }
}

/// frame_sync_code().
fn write_frame_sync_code(w: &mut W) {
    w.u("frame_sync_byte_0", 8, 0x49);
    w.u("frame_sync_byte_1", 8, 0x83);
    w.u("frame_sync_byte_2", 8, 0x42);
}

/// color_config() for `profile`.
fn write_color_config(w: &mut W, h: &FrameHeader, profile: u8) {
    if profile >= 2 {
        assert!(matches!(h.bit_depth, 10 | 12), "bit_depth {}", h.bit_depth);
        w.f("ten_or_twelve_bit", h.bit_depth == 12);
    } else {
        assert_eq!(h.bit_depth, 8);
    }
    w.u("color_space", 3, h.color_space as u64);
    if h.color_space != ColorSpace::Srgb {
        w.f("color_range", h.color_range);
        if profile == 1 || profile == 3 {
            w.f("subsampling_x", h.subsampling_x);
            w.f("subsampling_y", h.subsampling_y);
            w.u("reserved_zero", 1, 0);
        } else {
            assert!(
                h.subsampling_x && h.subsampling_y,
                "profile {profile} is 4:2:0"
            );
        }
    } else {
        assert!(h.color_range, "sRGB is full range");
        if profile == 1 || profile == 3 {
            assert!(!h.subsampling_x && !h.subsampling_y, "sRGB is 4:4:4");
            w.u("reserved_zero", 1, 0);
        }
    }
}

/// frame_size(); returns the size.
fn write_frame_size(w: &mut W, h: &FrameHeader) -> (u32, u32) {
    w.u("frame_width_minus_1", 16, u64::from(h.width - 1));
    w.u("frame_height_minus_1", 16, u64::from(h.height - 1));
    (h.width, h.height)
}

/// render_size().
fn write_render_size(w: &mut W, h: &FrameHeader) {
    w.f(
        "render_and_frame_size_different",
        h.render_and_frame_size_different,
    );
    if h.render_and_frame_size_different {
        w.u("render_width_minus_1", 16, u64::from(h.render_width - 1));
        w.u("render_height_minus_1", 16, u64::from(h.render_height - 1));
    } else {
        assert_eq!((h.render_width, h.render_height), (h.width, h.height));
    }
}

/// uncompressed_header() and trailing_bits() of `h`, reading and updating `refs` (FFmpeg's
/// reference state: a key frame writes every slot, other frames the bits of
/// refresh_frame_flags, show_existing_frame none).
pub fn write_frame(w: &mut W, h: &FrameHeader, refs: &mut RefSlots) {
    let profile = h.profile;
    w.u("frame_marker", 2, 2);
    w.u("profile_low_bit", 1, u64::from(profile & 1));
    w.u("profile_high_bit", 1, u64::from(profile >> 1));
    if profile == 3 {
        w.u("reserved_zero", 1, 0);
    }
    w.f("show_existing_frame", h.show_existing_frame);
    if h.show_existing_frame {
        w.u("frame_to_show_map_idx", 3, h.frame_to_show_map_idx.into());
        w.trailing_bits();
        return;
    }
    let key = h.frame_type == FrameType::Key;
    w.f("frame_type", !key);
    w.f("show_frame", h.show_frame);
    w.f("error_resilient_mode", h.error_resilient_mode);

    let size;
    let refresh;
    if key {
        write_frame_sync_code(w);
        write_color_config(w, h, profile);
        size = write_frame_size(w, h);
        write_render_size(w, h);
        refresh = 0xff;
    } else {
        if !h.show_frame {
            w.f("intra_only", h.intra_only);
        } else {
            assert!(!h.intra_only);
        }
        if !h.error_resilient_mode {
            w.u("reset_frame_context", 2, h.reset_frame_context.into());
        } else {
            assert_eq!(h.reset_frame_context, 0);
        }
        refresh = h.refresh_frame_flags;
        if h.intra_only {
            write_frame_sync_code(w);
            if profile > 0 {
                write_color_config(w, h, profile);
            } else {
                assert_eq!(
                    (h.bit_depth, h.color_space, h.subsampling_x, h.subsampling_y),
                    (8, ColorSpace::Bt601, true, true)
                );
            }
            w.u("refresh_frame_flags", 8, refresh.into());
            size = write_frame_size(w, h);
            write_render_size(w, h);
        } else {
            w.u("refresh_frame_flags", 8, refresh.into());
            for i in 0..3 {
                w.u(format!("ref_frame_idx[{i}]"), 3, h.ref_frame_idx[i].into());
                w.f(
                    format!("ref_frame_sign_bias[{}]", i + 1),
                    h.ref_frame_sign_bias[i + 1],
                );
            }
            // frame_size_with_refs()
            let mut found = None;
            for i in 0..3u8 {
                let hit = h.found_ref == Some(i);
                w.f(format!("found_ref[{i}]"), hit);
                if hit {
                    found = Some(refs.0[usize::from(h.ref_frame_idx[usize::from(i)])]);
                    break;
                }
            }
            size = match found {
                Some(s) => s,
                None => write_frame_size(w, h),
            };
            assert_eq!((h.width, h.height), size, "frame size");
            write_render_size(w, h);
            w.f("allow_high_precision_mv", h.allow_high_precision_mv);
            let switchable = h.interpolation_filter == InterpolationFilter::Switchable;
            w.f("is_filter_switchable", switchable);
            if !switchable {
                w.u(
                    "raw_interpolation_filter_type",
                    2,
                    filter_literal(h.interpolation_filter),
                );
            }
        }
    }
    assert_eq!(h.refresh_frame_flags, refresh, "refresh_frame_flags");

    if !h.error_resilient_mode {
        w.f("refresh_frame_context", h.refresh_frame_context);
        w.f(
            "frame_parallel_decoding_mode",
            h.frame_parallel_decoding_mode,
        );
    } else {
        assert!(!h.refresh_frame_context && h.frame_parallel_decoding_mode);
    }
    w.u("frame_context_idx", 2, h.frame_context_idx.into());

    write_loop_filter_params(w, h);
    write_quantization_params(w, h);
    write_segmentation_params(w, h);

    let (min, max) = tile_cols_bounds(size.0);
    w.increment("tile_cols_log2", min, max, h.tile_cols_log2.into());
    w.increment("tile_rows_log2", 0, 2, h.tile_rows_log2.into());
    w.u("header_size_in_bytes", 16, h.header_size_in_bytes.into());
    w.trailing_bits();

    for slot in 0..8 {
        if refresh & (1 << slot) != 0 {
            refs.0[slot] = size;
        }
    }
}

/// loop_filter_params().
fn write_loop_filter_params(w: &mut W, h: &FrameHeader) {
    let lf = &h.loop_filter;
    w.u("loop_filter_level", 6, lf.level.into());
    w.u("loop_filter_sharpness", 3, lf.sharpness.into());
    w.f("loop_filter_delta_enabled", lf.mode_ref_delta_enabled);
    if !lf.mode_ref_delta_enabled {
        return;
    }
    w.f("loop_filter_delta_update", lf.mode_ref_delta_update);
    if !lf.mode_ref_delta_update {
        return;
    }
    for i in 0..4 {
        w.f(format!("update_ref_delta[{i}]"), lf.update_ref_delta[i]);
        if lf.update_ref_delta[i] {
            w.su(
                format!("loop_filter_ref_deltas[{i}]"),
                6,
                lf.ref_deltas[i].into(),
            );
        }
    }
    for i in 0..2 {
        w.f(format!("update_mode_delta[{i}]"), lf.update_mode_delta[i]);
        if lf.update_mode_delta[i] {
            w.su(
                format!("loop_filter_mode_deltas[{i}]"),
                6,
                lf.mode_deltas[i].into(),
            );
        }
    }
}

/// FFmpeg's `delta_q(name)`: delta_coded when the value is not 0, then su(4).
fn write_delta_q(w: &mut W, name: &str, v: i8) {
    w.f(format!("{name}.delta_coded"), v != 0);
    if v != 0 {
        w.su(format!("{name}.delta_q"), 4, v.into());
    }
}

/// quantization_params().
fn write_quantization_params(w: &mut W, h: &FrameHeader) {
    let q = &h.quantization;
    w.u("base_q_idx", 8, q.base_q_idx.into());
    write_delta_q(w, "delta_q_y_dc", q.delta_q_y_dc);
    write_delta_q(w, "delta_q_uv_dc", q.delta_q_uv_dc);
    write_delta_q(w, "delta_q_uv_ac", q.delta_q_uv_ac);
    assert_eq!(
        q.lossless,
        q.base_q_idx == 0 && q.delta_q_y_dc == 0 && q.delta_q_uv_dc == 0 && q.delta_q_uv_ac == 0
    );
}

/// FFmpeg's `prob(name)`: prob_coded when the probability is not 255, then f(8).
fn write_prob(w: &mut W, name: &str, p: u8) {
    w.f(format!("{name}.prob_coded"), p != 255);
    if p != 255 {
        w.u(format!("{name}.prob"), 8, p.into());
    }
}

/// segmentation_feature_bits[] / segmentation_feature_signed[].
const FEATURE_BITS: [u32; 4] = [8, 6, 2, 0];
const FEATURE_SIGNED: [bool; 4] = [true, true, false, false];

/// segmentation_params().
fn write_segmentation_params(w: &mut W, h: &FrameHeader) {
    let s = &h.segmentation;
    w.f("segmentation_enabled", s.enabled);
    if !s.enabled {
        return;
    }
    w.f("segmentation_update_map", s.update_map);
    if s.update_map {
        for i in 0..7 {
            write_prob(w, &format!("segmentation_tree_probs[{i}]"), s.tree_probs[i]);
        }
        w.f("segmentation_temporal_update", s.temporal_update);
        if s.temporal_update {
            for i in 0..3 {
                write_prob(w, &format!("segmentation_pred_prob[{i}]"), s.pred_probs[i]);
            }
        } else {
            assert_eq!(s.pred_probs, [255; 3]);
        }
    } else {
        assert_eq!((s.tree_probs, s.pred_probs), ([255; 7], [255; 3]));
    }
    w.f("segmentation_update_data", s.update_data);
    if !s.update_data {
        return;
    }
    w.f("segmentation_abs_or_delta_update", s.abs_or_delta_update);
    for i in 0..8 {
        for j in 0..4 {
            let on = s.feature_enabled[i][j];
            w.f(format!("feature_enabled[{i}][{j}]"), on);
            let v = s.feature_data[i][j];
            if on && FEATURE_BITS[j] > 0 {
                w.u(
                    format!("feature_value[{i}][{j}]"),
                    FEATURE_BITS[j],
                    v.unsigned_abs().into(),
                );
                if FEATURE_SIGNED[j] {
                    w.f(format!("feature_sign[{i}][{j}]"), v < 0);
                } else {
                    assert!(v >= 0);
                }
            } else {
                assert_eq!(v, 0, "feature_data[{i}][{j}]");
            }
        }
    }
}

/// superframe_index() of `sizes`, each frame size in `bytes_per_framesize` little-endian bytes.
pub fn write_superframe_index(w: &mut W, sizes: &[u32], bytes_per_framesize: u32) {
    let n = sizes.len() as u64;
    let marker = |w: &mut W| {
        w.u("superframe_marker", 3, 6);
        w.u(
            "bytes_per_framesize_minus_1",
            2,
            u64::from(bytes_per_framesize - 1),
        );
        w.u("frames_in_superframe_minus_1", 3, n - 1);
    };
    marker(w);
    for (i, &s) in sizes.iter().enumerate() {
        let pos = w.pos();
        for b in 0..bytes_per_framesize {
            w.raw(8, u64::from((s >> (8 * b)) & 0xff));
        }
        w.log.push((pos, format!("frame_sizes[{i}]"), s.into()));
    }
    marker(w);
}

/// A fixture block: `@ <packet> <frame in packet | -> <F | SFI> [label]` and its lines.
pub struct TraceBlock {
    pub packet: usize,
    /// The frame index in the packet; `None` for a superframe index.
    pub frame: Option<usize>,
    pub kind: String,
    /// The clip file stem after the kind (`--label` blocks), else empty.
    pub label: String,
    pub lines: Vec<TraceLine>,
}

pub fn read_trace_fixture(text: &str) -> Vec<TraceBlock> {
    let mut out: Vec<TraceBlock> = Vec::new();
    for line in text.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.first() == Some(&"@") {
            out.push(TraceBlock {
                packet: parts[1].parse().unwrap(),
                frame: parts[2].parse().ok(),
                kind: parts[3].to_string(),
                label: parts.get(4).unwrap_or(&"").to_string(),
                lines: Vec::new(),
            });
        } else if parts.len() == 3 {
            out.last_mut().unwrap().lines.push((
                parts[0].parse().unwrap(),
                parts[1].to_string(),
                parts[2].parse().unwrap(),
            ));
        } else {
            panic!("fixture line {line:?}");
        }
    }
    out
}

/// First differing line of two traces, for a readable assertion message.
pub fn first_trace_difference(got: &[TraceLine], want: &[TraceLine]) -> Option<String> {
    for (i, (g, w)) in got.iter().zip(want).enumerate() {
        if g != w {
            return Some(format!("line {i}: got {g:?}, FFmpeg {w:?}"));
        }
    }
    if got.len() != want.len() {
        return Some(format!(
            "length: got {} lines, FFmpeg {} (next got {:?}, next FFmpeg {:?})",
            got.len(),
            want.len(),
            got.get(want.len()),
            want.get(got.len())
        ));
    }
    None
}

/// IVF packets (32-byte file header, 12-byte frame headers).
pub fn ivf_packets(data: &[u8]) -> Vec<&[u8]> {
    assert_eq!(&data[..4], b"DKIF");
    let mut pos = 32;
    let mut out = Vec::new();
    while pos + 12 <= data.len() {
        let size = u32::from_le_bytes(data[pos..pos + 4].try_into().unwrap()) as usize;
        out.push(&data[pos + 12..pos + 12 + size]);
        pos += 12 + size;
    }
    assert_eq!(pos, data.len(), "IVF ends with a whole packet");
    out
}

/// An IVF file of VP9 `packets` (`width` x `height` in the file header).
pub fn ivf(packets: &[Vec<u8>], width: u16, height: u16) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"DKIF");
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    out.extend_from_slice(b"VP90");
    out.extend_from_slice(&width.to_le_bytes());
    out.extend_from_slice(&height.to_le_bytes());
    out.extend_from_slice(&30u32.to_le_bytes());
    out.extend_from_slice(&1u32.to_le_bytes());
    out.extend_from_slice(&(packets.len() as u32).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    for (i, p) in packets.iter().enumerate() {
        out.extend_from_slice(&(p.len() as u32).to_le_bytes());
        out.extend_from_slice(&(i as u64).to_le_bytes());
        out.extend_from_slice(p);
    }
    out
}
