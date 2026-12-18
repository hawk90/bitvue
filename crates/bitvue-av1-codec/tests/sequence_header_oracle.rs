//! OBU headers and sequence headers of every AV1 IVF clip of `test_data/` (the fuzz-corrupted
//! ones aside) against FFmpeg 9.1 `trace_headers`, element by element (#1126).
//!
//! `sequence_header_oracle.txt` is `scripts/av1_seq_header_trace_fixture.py` output: per packet
//! the header of every OBU FFmpeg's cbs_av1 read, and per Sequence Header OBU its trace lines (bit
//! position in the OBU, element, value) from `obu_forbidden_bit` through the trailing bits. Here
//! every packet goes through `parse_all_obus` and every sequence header through
//! `parse_sequence_header`, the path `PacketHeaders` and `find_sequence_header` (the sidecar's)
//! take. A test-side writer, after the syntax of spec 5.3 / 5.5 as FFmpeg's cbs_av1 names it,
//! writes the parsed structures back, deriving every syntax condition itself: its trace must equal
//! FFmpeg's line for line and its bytes must equal the OBU's. A field read from the wrong bits
//! shows as a different value; one read with the wrong width or under the wrong condition moves
//! every later bit position.
//!
//! `sequence_header_synthetic.txt` does the same for sequence headers written here, the syntax no
//! clip has (see `synthetic`).

bitvue_test_alloc::install!();

use bitvue_av1_codec::overlay_extraction::find_sequence_header;
use bitvue_av1_codec::sequence::{
    ChromaSamplePosition, ColorConfig, ColorPrimaries, DecoderModelInfo, MatrixCoefficients,
    OperatingParameters, OperatingPoint, TimingInfo, TransferCharacteristics,
};
use bitvue_av1_codec::{
    parse_all_obus, parse_ivf_frames, parse_sequence_header, Av1Profile, ObuHeader, ObuType,
    SequenceHeader,
};
use std::collections::{BTreeSet, HashMap};

// ---------------------------------------------------------------------------------------------
// Writer
// ---------------------------------------------------------------------------------------------

/// One traced syntax element: bit position in the OBU, name, value.
type TraceLine = (u64, String, i64);

/// MSB-first bit writer with an FFmpeg-style trace.
#[derive(Default)]
struct W {
    bits: Vec<bool>,
    log: Vec<TraceLine>,
}

impl W {
    fn pos(&self) -> u64 {
        self.bits.len() as u64
    }

    fn raw(&mut self, n: u32, v: u64) {
        for i in (0..n).rev() {
            self.bits.push((v >> i) & 1 == 1);
        }
    }

    fn u(&mut self, name: impl Into<String>, n: u32, v: u64) {
        let name = name.into();
        assert!(v < (1u64 << n), "{name} = {v} does not fit f({n})");
        let pos = self.pos();
        self.raw(n, v);
        self.log.push((pos, name, v as i64));
    }

    fn f(&mut self, name: impl Into<String>, b: bool) {
        self.u(name, 1, u64::from(b));
    }

    /// uvlc() (spec 4.10.3).
    fn uvlc(&mut self, name: &str, v: u32) {
        let pos = self.pos();
        let x = u64::from(v) + 1;
        let len = 64 - x.leading_zeros();
        self.raw(len - 1, 0);
        self.raw(len, x);
        self.log.push((pos, name.to_string(), i64::from(v)));
    }

    /// leb128() (spec 4.10.5) in `bytes` bytes, padded with continuation bytes as an encoder may.
    fn leb128(&mut self, name: &str, v: u64, bytes: usize) {
        let pos = self.pos();
        for i in 0..bytes {
            let more = if i + 1 < bytes { 0x80 } else { 0 };
            self.raw(8, ((v >> (7 * i)) & 0x7f) | more);
        }
        assert_eq!(
            v >> (7 * bytes),
            0,
            "{name} = {v} does not fit {bytes} bytes"
        );
        self.log.push((pos, name.to_string(), v as i64));
    }

    /// trailing_bits() (spec 5.3.4) up to the next byte.
    fn trailing_bits(&mut self) {
        self.f("trailing_one_bit", true);
        while !self.bits.len().is_multiple_of(8) {
            self.f("trailing_zero_bit", false);
        }
    }

    fn bytes(&self) -> Vec<u8> {
        self.bits
            .chunks(8)
            .map(|c| {
                c.iter()
                    .enumerate()
                    .fold(0u8, |acc, (i, b)| acc | (u8::from(*b) << (7 - i)))
            })
            .collect()
    }

    /// `other` after these bits, its trace positions moved along.
    fn append(&mut self, other: W) {
        let at = self.pos();
        self.bits.extend(other.bits);
        self.log
            .extend(other.log.into_iter().map(|(p, n, v)| (p + at, n, v)));
    }
}

/// obu_header() (spec 5.3.2, 5.3.3) and `obu_size` in `size_bytes` bytes when the OBU has one.
fn write_obu_header(w: &mut W, h: &ObuHeader, payload_size: u64, size_bytes: usize) {
    w.f("obu_forbidden_bit", false);
    w.u("obu_type", 4, h.obu_type as u64);
    w.f("obu_extension_flag", h.has_extension);
    w.f("obu_has_size_field", h.has_size);
    w.f("obu_reserved_1bit", false);
    if h.has_extension {
        w.u("temporal_id", 3, u64::from(h.temporal_id));
        w.u("spatial_id", 2, u64::from(h.spatial_id));
        w.u("extension_header_reserved_3bits", 3, 0);
    }
    if h.has_size {
        w.leb128("obu_size", payload_size, size_bytes);
    }
}

fn profile_code(p: Av1Profile) -> u64 {
    match p {
        Av1Profile::Main => 0,
        Av1Profile::High => 1,
        Av1Profile::Professional => 2,
        Av1Profile::Reserved(v) => u64::from(v),
    }
}

fn primaries_code(c: ColorPrimaries) -> u64 {
    use ColorPrimaries::*;
    match c {
        Bt709 => 1,
        Unspecified => 2,
        Bt470M => 4,
        Bt470Bg => 5,
        Bt601 => 6,
        Smpte240 => 7,
        GenericFilm => 8,
        Bt2020 => 9,
        Xyz => 10,
        Smpte431 => 11,
        Smpte432 => 12,
        Ebu3213 => 22,
        Reserved(v) => u64::from(v),
    }
}

fn transfer_code(c: TransferCharacteristics) -> u64 {
    use TransferCharacteristics::*;
    match c {
        Bt709 => 1,
        Unspecified => 2,
        Bt470M => 4,
        Bt470Bg => 5,
        Bt601 => 6,
        Smpte240 => 7,
        Linear => 8,
        Log100 => 9,
        Log100Sqrt10 => 10,
        Iec61966 => 11,
        Bt1361 => 12,
        Srgb => 13,
        Bt202010Bit => 14,
        Bt202012Bit => 15,
        Smpte2084 => 16,
        Smpte428 => 17,
        Hlg => 18,
        Reserved(v) => u64::from(v),
    }
}

fn matrix_code(c: MatrixCoefficients) -> u64 {
    use MatrixCoefficients::*;
    match c {
        Identity => 0,
        Bt709 => 1,
        Unspecified => 2,
        Fcc => 4,
        Bt470Bg => 5,
        Bt601 => 6,
        Smpte240 => 7,
        YCgCo => 8,
        Bt2020Ncl => 9,
        Bt2020Cl => 10,
        Smpte2085 => 11,
        ChromaDerivedNcl => 12,
        ChromaDerivedCl => 13,
        ICtCp => 14,
        Reserved(v) => u64::from(v),
    }
}

/// color_config() (spec 5.5.2).
fn write_color_config(w: &mut W, c: &ColorConfig, profile: u64) {
    w.f("high_bitdepth", c.bit_depth > 8);
    if profile == 2 && c.bit_depth > 8 {
        w.f("twelve_bit", c.bit_depth == 12);
    }
    if profile != 1 {
        w.f("mono_chrome", c.mono_chrome);
    }
    w.f(
        "color_description_present_flag",
        c.color_description_present,
    );
    let (cp, tc, mc) = (
        primaries_code(c.color_primaries),
        transfer_code(c.transfer_characteristics),
        matrix_code(c.matrix_coefficients),
    );
    if c.color_description_present {
        w.u("color_primaries", 8, cp);
        w.u("transfer_characteristics", 8, tc);
        w.u("matrix_coefficients", 8, mc);
    }
    if c.mono_chrome {
        w.f("color_range", c.color_range);
        return;
    }
    if (cp, tc, mc) != (1, 13, 0) {
        w.f("color_range", c.color_range);
        if profile == 2 && c.bit_depth == 12 {
            w.f("subsampling_x", c.subsampling_x);
            if c.subsampling_x {
                w.f("subsampling_y", c.subsampling_y);
            }
        }
        if c.subsampling_x && c.subsampling_y {
            w.u("chroma_sample_position", 2, c.chroma_sample_position as u64);
        }
    }
    w.f("separate_uv_delta_q", c.separate_uv_delta_q);
}

/// sequence_header_obu() (spec 5.5) and trailing_bits().
fn write_sequence_header(s: &SequenceHeader) -> W {
    let mut w = W::default();
    let profile = profile_code(s.profile);
    w.u("seq_profile", 3, profile);
    w.f("still_picture", s.still_picture);
    w.f(
        "reduced_still_picture_header",
        s.reduced_still_picture_header,
    );
    if s.reduced_still_picture_header {
        w.u(
            "seq_level_idx[0]",
            5,
            u64::from(s.operating_points[0].seq_level_idx),
        );
    } else {
        w.f("timing_info_present_flag", s.timing_info.is_some());
        if let Some(t) = &s.timing_info {
            w.u(
                "num_units_in_display_tick",
                32,
                t.num_units_in_display_tick.into(),
            );
            w.u("time_scale", 32, t.time_scale.into());
            w.f("equal_picture_interval", t.equal_picture_interval);
            if t.equal_picture_interval {
                w.uvlc(
                    "num_ticks_per_picture_minus_1",
                    t.num_ticks_per_picture.unwrap() - 1,
                );
            }
            w.f(
                "decoder_model_info_present_flag",
                s.decoder_model_info.is_some(),
            );
            if let Some(d) = &s.decoder_model_info {
                w.u(
                    "buffer_delay_length_minus_1",
                    5,
                    d.buffer_delay_length_minus_1.into(),
                );
                w.u(
                    "num_units_in_decoding_tick",
                    32,
                    d.num_units_in_decoding_tick.into(),
                );
                w.u(
                    "buffer_removal_time_length_minus_1",
                    5,
                    d.buffer_removal_time_length_minus_1.into(),
                );
                w.u(
                    "frame_presentation_time_length_minus_1",
                    5,
                    d.frame_presentation_time_length_minus_1.into(),
                );
            }
        }
        w.f(
            "initial_display_delay_present_flag",
            s.initial_display_delay_present,
        );
        w.u(
            "operating_points_cnt_minus_1",
            5,
            s.operating_points.len() as u64 - 1,
        );
        for (i, op) in s.operating_points.iter().enumerate() {
            w.u(format!("operating_point_idc[{i}]"), 12, op.idc.into());
            w.u(format!("seq_level_idx[{i}]"), 5, op.seq_level_idx.into());
            if op.seq_level_idx > 7 {
                w.f(format!("seq_tier[{i}]"), op.seq_tier);
            }
            if let Some(d) = &s.decoder_model_info {
                w.f(
                    format!("decoder_model_present_for_this_op[{i}]"),
                    op.decoder_model_present,
                );
                if op.decoder_model_present {
                    let p = op.operating_parameters.unwrap();
                    let n = u32::from(d.buffer_delay_length_minus_1) + 1;
                    w.u(
                        format!("decoder_buffer_delay[{i}]"),
                        n,
                        p.decoder_buffer_delay.into(),
                    );
                    w.u(
                        format!("encoder_buffer_delay[{i}]"),
                        n,
                        p.encoder_buffer_delay.into(),
                    );
                    w.f(format!("low_delay_mode_flag[{i}]"), p.low_delay_mode);
                }
            }
            if s.initial_display_delay_present {
                w.f(
                    format!("initial_display_delay_present_for_this_op[{i}]"),
                    op.initial_display_delay.is_some(),
                );
                if let Some(d) = op.initial_display_delay {
                    w.u(
                        format!("initial_display_delay_minus_1[{i}]"),
                        4,
                        u64::from(d) - 1,
                    );
                }
            }
        }
    }
    let (wb, hb) = (
        u32::from(s.frame_width_bits_minus_1) + 1,
        u32::from(s.frame_height_bits_minus_1) + 1,
    );
    w.u("frame_width_bits_minus_1", 4, u64::from(wb - 1));
    w.u("frame_height_bits_minus_1", 4, u64::from(hb - 1));
    w.u(
        "max_frame_width_minus_1",
        wb,
        u64::from(s.max_frame_width) - 1,
    );
    w.u(
        "max_frame_height_minus_1",
        hb,
        u64::from(s.max_frame_height) - 1,
    );
    if !s.reduced_still_picture_header {
        w.f("frame_id_numbers_present_flag", s.frame_id_numbers_present);
    }
    if s.frame_id_numbers_present {
        w.u(
            "delta_frame_id_length_minus_2",
            4,
            s.delta_frame_id_length_minus_2.unwrap().into(),
        );
        w.u(
            "additional_frame_id_length_minus_1",
            3,
            s.additional_frame_id_length_minus_1.unwrap().into(),
        );
    }
    w.f("use_128x128_superblock", s.use_128x128_superblock);
    w.f("enable_filter_intra", s.enable_filter_intra);
    w.f("enable_intra_edge_filter", s.enable_intra_edge_filter);
    if !s.reduced_still_picture_header {
        w.f("enable_interintra_compound", s.enable_interintra_compound);
        w.f("enable_masked_compound", s.enable_masked_compound);
        w.f("enable_warped_motion", s.enable_warped_motion);
        w.f("enable_dual_filter", s.enable_dual_filter);
        w.f("enable_order_hint", s.enable_order_hint);
        if s.enable_order_hint {
            w.f("enable_jnt_comp", s.enable_jnt_comp);
            w.f("enable_ref_frame_mvs", s.enable_ref_frame_mvs);
        }
        w.f(
            "seq_choose_screen_content_tools",
            s.seq_choose_screen_content_tools,
        );
        // SELECT_SCREEN_CONTENT_TOOLS / SELECT_INTEGER_MV are 2.
        let force_screen = if s.seq_choose_screen_content_tools {
            2
        } else {
            w.u(
                "seq_force_screen_content_tools",
                1,
                s.seq_force_screen_content_tools.into(),
            );
            s.seq_force_screen_content_tools
        };
        if force_screen > 0 {
            w.f("seq_choose_integer_mv", s.seq_choose_integer_mv);
            if !s.seq_choose_integer_mv {
                w.u("seq_force_integer_mv", 1, s.seq_force_integer_mv.into());
            }
        }
        if s.enable_order_hint {
            w.u(
                "order_hint_bits_minus_1",
                3,
                s.order_hint_bits_minus_1.unwrap().into(),
            );
        }
    }
    w.f("enable_superres", s.enable_superres);
    w.f("enable_cdef", s.enable_cdef);
    w.f("enable_restoration", s.enable_restoration);
    write_color_config(&mut w, &s.color_config, profile);
    w.f("film_grain_params_present", s.film_grain_params_present);
    w.trailing_bits();
    w
}

/// A whole Sequence Header OBU: its header (`obu_size` in `size_bytes` bytes, `payload_size` or
/// else the size of what is written) and `s`. The clips pass the size the parser found, so a
/// header written longer or shorter shows at its first differing element, not at `obu_size`.
fn write_sequence_header_obu(
    h: &ObuHeader,
    payload_size: Option<u64>,
    size_bytes: usize,
    s: &SequenceHeader,
) -> W {
    let payload = write_sequence_header(s);
    let size = payload_size.unwrap_or(payload.bits.len() as u64 / 8);
    let mut w = W::default();
    write_obu_header(&mut w, h, size, size_bytes);
    w.append(payload);
    w
}

// ---------------------------------------------------------------------------------------------
// Fixture
// ---------------------------------------------------------------------------------------------

/// An OBU header as FFmpeg read it: type, extension flag, size-field flag, temporal and spatial
/// id (`None` without an extension), `obu_size` (`None` without a size field).
type ObuLine = [Option<u64>; 6];

#[derive(Default)]
struct ClipTrace {
    /// Per packet, its OBU headers.
    packets: Vec<Vec<ObuLine>>,
    /// `(packet, OBU index, trace lines)` per Sequence Header OBU.
    blocks: Vec<(usize, usize, Vec<TraceLine>)>,
}

/// The fixture by clip, in the order the clips appear.
fn read_fixture(text: &str) -> Vec<(String, ClipTrace)> {
    let mut clips: Vec<(String, ClipTrace)> = Vec::new();
    let clip_of = |clips: &mut Vec<(String, ClipTrace)>, name: &str| -> usize {
        if clips.last().is_none_or(|(c, _)| c != name) {
            clips.push((name.to_string(), ClipTrace::default()));
        }
        clips.len() - 1
    };
    for line in text.lines() {
        let cols: Vec<&str> = line.split(' ').collect();
        match cols[0] {
            "obus" => {
                let c = clip_of(&mut clips, cols[1]);
                let packet: usize = cols[2].parse().unwrap();
                assert_eq!(clips[c].1.packets.len(), packet, "{line}");
                let obus = cols[3..]
                    .iter()
                    .map(|spec| {
                        let v: Vec<Option<u64>> = spec.split(',').map(|x| x.parse().ok()).collect();
                        v.try_into().unwrap()
                    })
                    .collect();
                clips[c].1.packets.push(obus);
            }
            "@" => {
                let c = clip_of(&mut clips, cols[1]);
                let block = (
                    cols[2].parse().unwrap(),
                    cols[3].parse().unwrap(),
                    Vec::new(),
                );
                clips[c].1.blocks.push(block);
            }
            _ => {
                let lines = &mut clips.last_mut().unwrap().1.blocks.last_mut().unwrap().2;
                lines.push((
                    cols[0].parse().unwrap(),
                    cols[1].to_string(),
                    cols[2].parse().unwrap(),
                ));
            }
        }
    }
    clips
}

/// The first line where the writer's trace and FFmpeg's differ, with the lines before it.
fn first_trace_difference(ours: &[TraceLine], ffmpeg: &[TraceLine]) -> Option<String> {
    let at = (0..ours.len().max(ffmpeg.len())).find(|&i| ours.get(i) != ffmpeg.get(i))?;
    let context: Vec<String> = ffmpeg[at.saturating_sub(3)..at.min(ffmpeg.len())]
        .iter()
        .map(|l| format!("  {l:?}"))
        .collect();
    Some(format!(
        "line {at}: bitvue {:?}, ffmpeg {:?}\n{}",
        ours.get(at),
        ffmpeg.get(at),
        context.join("\n")
    ))
}

// ---------------------------------------------------------------------------------------------
// The check
// ---------------------------------------------------------------------------------------------

/// Every packet of the IVF stream `data` against `trace`: the OBUs `parse_all_obus` finds and
/// their headers, written back byte for byte; every sequence header read by
/// `parse_sequence_header`, written back and traced. Returns the sequence headers checked.
fn check_stream(name: &str, data: &[u8], trace: &ClipTrace) -> Vec<SequenceHeader> {
    let (_, frames) = parse_ivf_frames(data).unwrap();
    assert_eq!(frames.len(), trace.packets.len(), "{name}: packets");
    let mut seqs = Vec::new();
    let mut first_obu = None;
    for (p, frame) in frames.iter().enumerate() {
        let obus = parse_all_obus(&frame.data).unwrap_or_else(|e| panic!("{name} {p}: {e}"));
        let want = &trace.packets[p];
        assert_eq!(obus.len(), want.len(), "{name} packet {p}: OBUs");
        for (i, (obu, want)) in obus.iter().zip(want).enumerate() {
            let ctx = format!("{name} packet {p} OBU {i}");
            let h = &obu.header;
            let ext = |v: u8| h.has_extension.then_some(u64::from(v));
            let got: ObuLine = [
                Some(h.obu_type as u64),
                Some(u64::from(h.has_extension)),
                Some(u64::from(h.has_size)),
                ext(h.temporal_id),
                ext(h.spatial_id),
                h.has_size.then_some(obu.payload_size),
            ];
            assert_eq!(&got, want, "{ctx}: OBU header");
            let offset = obu.offset as usize;
            let size_bytes = obu.total_size as usize - h.header_size - obu.payload_size as usize;
            let mut w = W::default();
            write_obu_header(&mut w, h, obu.payload_size, size_bytes);
            assert_eq!(
                w.bytes(),
                frame.data[offset..offset + h.header_size + size_bytes],
                "{ctx}: OBU header bytes"
            );
            if h.obu_type != ObuType::SequenceHeader {
                continue;
            }
            let seq = parse_sequence_header(&obu.payload).unwrap_or_else(|e| panic!("{ctx}: {e}"));
            let w = write_sequence_header_obu(h, Some(obu.payload_size), size_bytes, &seq);
            let (_, _, lines) = trace
                .blocks
                .iter()
                .find(|b| (b.0, b.1) == (p, i))
                .unwrap_or_else(|| panic!("{ctx}: no FFmpeg block"));
            if let Some(d) = first_trace_difference(&w.log, lines) {
                panic!("{ctx}: {d}");
            }
            let end = offset + obu.total_size as usize;
            assert_eq!(w.bytes(), frame.data[offset..end], "{ctx}: bytes");
            first_obu.get_or_insert_with(|| frame.data[offset..end].to_vec());
            seqs.push(seq);
        }
    }
    assert_eq!(seqs.len(), trace.blocks.len(), "{name}: every FFmpeg block");
    // The sidecar's entry point finds the first of them.
    if let Some((bytes, seq)) = find_sequence_header(&frames) {
        assert_eq!(Some(bytes), first_obu, "{name}: find_sequence_header bytes");
        assert_eq!(format!("{seq:?}"), format!("{:?}", seqs[0]), "{name}");
    } else {
        assert!(seqs.is_empty(), "{name}: find_sequence_header found none");
    }
    seqs
}

fn panic_text(e: Box<dyn std::any::Any + Send>) -> String {
    e.downcast_ref::<String>()
        .cloned()
        .or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string()))
        .unwrap_or_default()
}

fn test_data() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test_data")
}

const CLIP_TRACE: &str = include_str!("sequence_header_oracle.txt");

#[test]
fn every_sequence_header_of_every_clip_matches_ffmpeg_trace() {
    let mut failures = Vec::new();
    let mut checked = 0;
    for (clip, trace) in read_fixture(CLIP_TRACE) {
        let data = std::fs::read(test_data().join(&clip)).unwrap();
        match std::panic::catch_unwind(|| check_stream(&clip, &data, &trace)) {
            Ok(seqs) => checked += seqs.len(),
            Err(e) => failures.push(format!("{clip}: {}", panic_text(e))),
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert_eq!(checked, 60, "sequence headers checked");
}

/// The fixture covers every AV1 IVF clip, so a new clip is not silently left out.
#[test]
fn the_fixture_covers_every_av1_clip() {
    let dir = test_data();
    let mut clips: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.ends_with(".ivf") && !name.contains("fuzz"))
        .filter(|name| std::fs::read(dir.join(name)).unwrap().get(8..12) == Some(b"AV01"))
        .collect();
    clips.sort();
    let mut listed: Vec<String> = read_fixture(CLIP_TRACE).into_iter().map(|c| c.0).collect();
    listed.sort();
    assert_eq!(clips, listed);
}

// ---------------------------------------------------------------------------------------------
// Synthetic sequence headers: the syntax no clip in test_data has
// ---------------------------------------------------------------------------------------------
//
// `sequence_header_synthetic.txt` is the fixture script's output for the streams below, one IVF
// file per case, each one packet of a temporal delimiter and the sequence header:
//
//     AV1_SYNTH_DIR=dir cargo test -p bitvue-av1-codec --test sequence_header_oracle -- \
//         --ignored dump
//     scripts/av1_seq_header_trace_fixture.py dir/*.ivf \
//         > crates/bitvue-av1-codec/tests/sequence_header_synthetic.txt

const SYNTHETIC_TRACE: &str = include_str!("sequence_header_synthetic.txt");

/// One synthetic case: the file name, the sequence header OBU's header, the bytes of its
/// `obu_size` (unused without a size field) and the header.
struct Synthetic {
    name: &'static str,
    obu: ObuHeader,
    size_bytes: usize,
    seq: SequenceHeader,
}

fn obu_header(extension: Option<(u8, u8)>, has_size: bool) -> ObuHeader {
    ObuHeader {
        obu_type: ObuType::SequenceHeader,
        has_extension: extension.is_some(),
        has_size,
        temporal_id: extension.map_or(0, |e| e.0),
        spatial_id: extension.map_or(0, |e| e.1),
        header_size: if extension.is_some() { 2 } else { 1 },
    }
}

/// 64x64 8-bit 4:2:0 Main profile, one operating point, every optional part off.
fn base() -> SequenceHeader {
    SequenceHeader {
        profile: Av1Profile::Main,
        still_picture: false,
        reduced_still_picture_header: false,
        timing_info: None,
        decoder_model_info: None,
        initial_display_delay_present: false,
        operating_points: vec![OperatingPoint {
            idc: 0,
            seq_level_idx: 0,
            seq_tier: false,
            decoder_model_present: false,
            operating_parameters: None,
            initial_display_delay: None,
        }],
        frame_width_bits_minus_1: 5,
        frame_height_bits_minus_1: 5,
        max_frame_width: 64,
        max_frame_height: 64,
        frame_id_numbers_present: false,
        delta_frame_id_length_minus_2: None,
        additional_frame_id_length_minus_1: None,
        use_128x128_superblock: false,
        enable_filter_intra: false,
        enable_intra_edge_filter: false,
        enable_interintra_compound: false,
        enable_masked_compound: false,
        enable_warped_motion: false,
        enable_dual_filter: false,
        enable_order_hint: false,
        enable_jnt_comp: false,
        enable_ref_frame_mvs: false,
        seq_choose_screen_content_tools: true,
        seq_force_screen_content_tools: 2,
        seq_choose_integer_mv: true,
        seq_force_integer_mv: 2,
        order_hint_bits_minus_1: None,
        enable_superres: false,
        enable_cdef: false,
        enable_restoration: false,
        color_config: ColorConfig {
            bit_depth: 8,
            mono_chrome: false,
            num_planes: 3,
            color_description_present: false,
            color_primaries: ColorPrimaries::Unspecified,
            transfer_characteristics: TransferCharacteristics::Unspecified,
            matrix_coefficients: MatrixCoefficients::Unspecified,
            color_range: false,
            subsampling_x: true,
            subsampling_y: true,
            chroma_sample_position: ChromaSamplePosition::Unknown,
            separate_uv_delta_q: false,
        },
        film_grain_params_present: false,
    }
}

fn color(
    bit_depth: u8,
    (subsampling_x, subsampling_y): (bool, bool),
    description: Option<(ColorPrimaries, TransferCharacteristics, MatrixCoefficients)>,
) -> ColorConfig {
    let (color_primaries, transfer_characteristics, matrix_coefficients) = description.unwrap_or((
        ColorPrimaries::Unspecified,
        TransferCharacteristics::Unspecified,
        MatrixCoefficients::Unspecified,
    ));
    ColorConfig {
        bit_depth,
        color_description_present: description.is_some(),
        color_primaries,
        transfer_characteristics,
        matrix_coefficients,
        subsampling_x,
        subsampling_y,
        ..base().color_config
    }
}

fn mono(bit_depth: u8, color_range: bool) -> ColorConfig {
    ColorConfig {
        mono_chrome: true,
        num_planes: 1,
        color_range,
        ..color(bit_depth, (true, true), None)
    }
}

fn op(idc: u16, seq_level_idx: u8, seq_tier: bool) -> OperatingPoint {
    OperatingPoint {
        idc,
        seq_level_idx,
        seq_tier,
        ..base().operating_points[0]
    }
}

fn synthetic() -> Vec<Synthetic> {
    let b = base;
    let params = |d, e, low| {
        Some(OperatingParameters {
            decoder_buffer_delay: d,
            encoder_buffer_delay: e,
            low_delay_mode: low,
        })
    };
    vec![
        // Everything at once: an OBU extension, timing with a uvlc tick count, a decoder model,
        // three operating points (tier, per-op decoder model and display delay on and off), 16-bit
        // frame size, frame ids, forced screen content / integer MV, 12-bit 4:2:0 with its
        // subsampling coded, a colour description, full range, a chroma position, separate UV
        // delta Q.
        Synthetic {
            name: "p2_12bit_420_everything",
            obu: obu_header(Some((2, 1)), true),
            size_bytes: 1,
            seq: SequenceHeader {
                profile: Av1Profile::Professional,
                timing_info: Some(TimingInfo {
                    num_units_in_display_tick: 1001,
                    time_scale: 60000,
                    equal_picture_interval: true,
                    num_ticks_per_picture: Some(1000),
                }),
                decoder_model_info: Some(DecoderModelInfo {
                    buffer_delay_length_minus_1: 20,
                    num_units_in_decoding_tick: 90000,
                    buffer_removal_time_length_minus_1: 23,
                    frame_presentation_time_length_minus_1: 15,
                }),
                initial_display_delay_present: true,
                operating_points: vec![
                    OperatingPoint {
                        decoder_model_present: true,
                        operating_parameters: params(123_456, 654_321, true),
                        initial_display_delay: Some(10),
                        ..op(0x307, 12, true)
                    },
                    op(0x103, 4, false),
                    OperatingPoint {
                        decoder_model_present: true,
                        operating_parameters: params(1, 2_097_151, false),
                        initial_display_delay: Some(16),
                        ..op(0x101, 31, false)
                    },
                ],
                frame_width_bits_minus_1: 15,
                frame_height_bits_minus_1: 10,
                max_frame_width: 65536,
                max_frame_height: 2048,
                frame_id_numbers_present: true,
                delta_frame_id_length_minus_2: Some(5),
                additional_frame_id_length_minus_1: Some(2),
                use_128x128_superblock: true,
                enable_interintra_compound: true,
                enable_warped_motion: true,
                enable_dual_filter: true,
                enable_order_hint: true,
                enable_jnt_comp: true,
                order_hint_bits_minus_1: Some(3),
                seq_choose_screen_content_tools: false,
                seq_force_screen_content_tools: 1,
                seq_choose_integer_mv: false,
                seq_force_integer_mv: 0,
                enable_superres: true,
                color_config: ColorConfig {
                    color_range: true,
                    chroma_sample_position: ChromaSamplePosition::Vertical,
                    separate_uv_delta_q: true,
                    ..color(
                        12,
                        (true, true),
                        Some((
                            ColorPrimaries::Bt2020,
                            TransferCharacteristics::Smpte2084,
                            MatrixCoefficients::Bt2020Ncl,
                        )),
                    )
                },
                film_grain_params_present: true,
                ..b()
            },
        },
        // 12-bit 4:2:2: subsampling_y coded 0, no chroma position. Screen content forced off:
        // no integer-MV bits.
        Synthetic {
            name: "p2_12bit_422",
            obu: obu_header(None, true),
            size_bytes: 1,
            seq: SequenceHeader {
                profile: Av1Profile::Professional,
                operating_points: vec![op(0, 5, false)],
                seq_choose_screen_content_tools: false,
                seq_force_screen_content_tools: 0,
                enable_ref_frame_mvs: false,
                enable_cdef: true,
                color_config: color(12, (true, false), None),
                ..b()
            },
        },
        // 12-bit 4:4:4: subsampling_x coded 0, subsampling_y not coded. Reserved colour codes.
        Synthetic {
            name: "p2_12bit_444_reserved_colour",
            obu: obu_header(None, true),
            size_bytes: 1,
            seq: SequenceHeader {
                profile: Av1Profile::Professional,
                enable_restoration: true,
                color_config: color(
                    12,
                    (false, false),
                    Some((
                        ColorPrimaries::Reserved(3),
                        TransferCharacteristics::Reserved(0),
                        MatrixCoefficients::Reserved(3),
                    )),
                ),
                ..b()
            },
        },
        // Professional 8-bit (high_bitdepth 0, no twelve_bit): 4:2:2 without coded subsampling.
        Synthetic {
            name: "p2_8bit_422",
            obu: obu_header(None, true),
            size_bytes: 1,
            seq: SequenceHeader {
                profile: Av1Profile::Professional,
                color_config: color(8, (true, false), None),
                ..b()
            },
        },
        // Professional 10-bit (twelve_bit 0) monochrome, full range.
        Synthetic {
            name: "p2_10bit_mono",
            obu: obu_header(None, true),
            size_bytes: 1,
            seq: SequenceHeader {
                profile: Av1Profile::Professional,
                color_config: mono(10, true),
                ..b()
            },
        },
        // High profile sRGB (BT.709 / sRGB / identity): no color_range or subsampling coded.
        // still_picture without the reduced header; timing without a decoder model; display
        // delays announced, the operating point opting out.
        Synthetic {
            name: "p1_srgb_still",
            obu: obu_header(None, true),
            size_bytes: 1,
            seq: SequenceHeader {
                profile: Av1Profile::High,
                still_picture: true,
                timing_info: Some(TimingInfo {
                    num_units_in_display_tick: 0xffff_ffff,
                    time_scale: 0x8000_0000,
                    equal_picture_interval: false,
                    num_ticks_per_picture: None,
                }),
                initial_display_delay_present: true,
                color_config: ColorConfig {
                    color_range: true,
                    separate_uv_delta_q: true,
                    ..color(
                        10,
                        (false, false),
                        Some((
                            ColorPrimaries::Bt709,
                            TransferCharacteristics::Srgb,
                            MatrixCoefficients::Identity,
                        )),
                    )
                },
                ..b()
            },
        },
        // Main monochrome with an explicitly coded "unspecified" description; the last OBU of
        // the packet without a size field.
        Synthetic {
            name: "p0_mono_explicit_unspecified_no_size",
            obu: obu_header(None, false),
            size_bytes: 0,
            seq: SequenceHeader {
                color_config: ColorConfig {
                    color_description_present: true,
                    ..mono(8, true)
                },
                ..b()
            },
        },
        // Main 10-bit 4:2:0 with chroma position 2 (FFmpeg refuses the reserved 3, which dav1d
        // and this crate read); order hints with screen content chosen per frame and integer MV
        // forced on; an `obu_size` padded to two bytes.
        Synthetic {
            name: "p0_10bit_colocated_padded_size",
            obu: obu_header(None, true),
            size_bytes: 2,
            seq: SequenceHeader {
                enable_order_hint: true,
                enable_ref_frame_mvs: true,
                order_hint_bits_minus_1: Some(7),
                seq_choose_integer_mv: false,
                seq_force_integer_mv: 1,
                enable_filter_intra: true,
                enable_intra_edge_filter: true,
                enable_masked_compound: true,
                color_config: ColorConfig {
                    chroma_sample_position: ChromaSamplePosition::Colocated,
                    ..color(10, (true, true), None)
                },
                ..b()
            },
        },
        // The reduced still picture header with a level above 7: no tier coded there.
        Synthetic {
            name: "p0_reduced_level9",
            obu: obu_header(None, true),
            size_bytes: 1,
            seq: SequenceHeader {
                still_picture: true,
                reduced_still_picture_header: true,
                operating_points: vec![op(0, 9, false)],
                ..b()
            },
        },
    ]
}

/// A temporal delimiter OBU, then the case's sequence header OBU.
fn synthetic_packet(case: &Synthetic) -> Vec<u8> {
    let mut packet = vec![0x12, 0x00];
    packet.extend(write_sequence_header_obu(&case.obu, None, case.size_bytes, &case.seq).bytes());
    packet
}

/// A one-packet IVF file around `packet`.
fn ivf(packet: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"DKIF");
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    out.extend_from_slice(b"AV01");
    out.extend_from_slice(&64u16.to_le_bytes());
    out.extend_from_slice(&64u16.to_le_bytes());
    out.extend_from_slice(&30u32.to_le_bytes());
    out.extend_from_slice(&1u32.to_le_bytes());
    out.extend_from_slice(&1u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&(packet.len() as u32).to_le_bytes());
    out.extend_from_slice(&0u64.to_le_bytes());
    out.extend_from_slice(packet);
    out
}

/// Writes the synthetic streams to `$AV1_SYNTH_DIR/<name>.ivf` for FFmpeg.
#[test]
#[ignore = "fixture generator: AV1_SYNTH_DIR=dir"]
fn dump() {
    let dir = std::path::PathBuf::from(std::env::var("AV1_SYNTH_DIR").expect("AV1_SYNTH_DIR"));
    for case in synthetic() {
        let path = dir.join(format!("{}.ivf", case.name));
        std::fs::write(path, ivf(&synthetic_packet(&case))).unwrap();
    }
}

/// The synthetic streams through the same check as the clips, and each parsed header is the one
/// written.
#[test]
fn synthetic_sequence_headers_match_ffmpeg_trace() {
    let traces: HashMap<String, ClipTrace> = read_fixture(SYNTHETIC_TRACE).into_iter().collect();
    let cases = synthetic();
    assert_eq!(traces.len(), cases.len());
    for case in &cases {
        let file = format!("{}.ivf", case.name);
        let seqs = check_stream(&file, &ivf(&synthetic_packet(case)), &traces[&file]);
        assert_eq!(seqs.len(), 1, "{file}");
        assert_eq!(
            format!("{:?}", seqs[0]),
            format!("{:?}", case.seq),
            "{file}"
        );
    }
}

/// Between them the clips and the synthetic streams reach every element of obu_header() and
/// sequence_header_obu() FFmpeg traces.
#[test]
fn the_fixtures_reach_every_sequence_header_element() {
    let names: BTreeSet<String> = [CLIP_TRACE, SYNTHETIC_TRACE]
        .into_iter()
        .flat_map(read_fixture)
        .flat_map(|(_, t)| t.blocks)
        .flat_map(|(_, _, lines)| lines)
        .map(|(_, name, _)| name.split('[').next().unwrap().to_string())
        .collect();
    let all = "obu_forbidden_bit obu_type obu_extension_flag obu_has_size_field obu_reserved_1bit \
        temporal_id spatial_id extension_header_reserved_3bits obu_size \
        seq_profile still_picture reduced_still_picture_header timing_info_present_flag \
        num_units_in_display_tick time_scale equal_picture_interval num_ticks_per_picture_minus_1 \
        decoder_model_info_present_flag buffer_delay_length_minus_1 num_units_in_decoding_tick \
        buffer_removal_time_length_minus_1 frame_presentation_time_length_minus_1 \
        initial_display_delay_present_flag operating_points_cnt_minus_1 operating_point_idc \
        seq_level_idx seq_tier decoder_model_present_for_this_op decoder_buffer_delay \
        encoder_buffer_delay low_delay_mode_flag initial_display_delay_present_for_this_op \
        initial_display_delay_minus_1 frame_width_bits_minus_1 frame_height_bits_minus_1 \
        max_frame_width_minus_1 max_frame_height_minus_1 frame_id_numbers_present_flag \
        delta_frame_id_length_minus_2 additional_frame_id_length_minus_1 use_128x128_superblock \
        enable_filter_intra enable_intra_edge_filter enable_interintra_compound \
        enable_masked_compound enable_warped_motion enable_dual_filter enable_order_hint \
        enable_jnt_comp enable_ref_frame_mvs seq_choose_screen_content_tools \
        seq_force_screen_content_tools seq_choose_integer_mv seq_force_integer_mv \
        order_hint_bits_minus_1 enable_superres enable_cdef enable_restoration high_bitdepth \
        twelve_bit mono_chrome color_description_present_flag color_primaries \
        transfer_characteristics matrix_coefficients color_range subsampling_x subsampling_y \
        chroma_sample_position separate_uv_delta_q film_grain_params_present trailing_one_bit \
        trailing_zero_bit";
    let all: BTreeSet<String> = all.split_whitespace().map(String::from).collect();
    assert_eq!(names, all);
}
