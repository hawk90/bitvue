//! Shared helpers of the MPEG-2 integration tests: an MSB-first bit writer that builds headers
//! from the ISO/IEC 13818-2 §6.2 syntax tables, and the FFmpeg `trace_headers` fixture reader.
#![allow(dead_code)]

use bitvue_mpeg2_codec::{
    GopHeader, PictureCodingExtension, PictureHeader, PictureType, SequenceExtension,
    SequenceHeader,
};

/// MSB-first bit writer.
#[derive(Default)]
pub struct W {
    bytes: Vec<u8>,
    bits: usize,
}

impl W {
    pub fn new() -> Self {
        Self::default()
    }

    /// Append the low `n` bits of `v`, MSB first.
    pub fn u(&mut self, n: u32, v: u64) -> &mut Self {
        for i in (0..n).rev() {
            if self.bits.is_multiple_of(8) {
                self.bytes.push(0);
            }
            if (v >> i) & 1 == 1 {
                *self.bytes.last_mut().unwrap() |= 0x80 >> (self.bits % 8);
            }
            self.bits += 1;
        }
        self
    }

    pub fn flag(&mut self, b: bool) -> &mut Self {
        self.u(1, b as u64)
    }

    pub fn bit_len(&self) -> usize {
        self.bits
    }

    /// The bytes written, the last one zero-padded.
    pub fn bytes(&self) -> Vec<u8> {
        self.bytes.clone()
    }
}

/// sequence_header() after the start code (§6.2.2.1).
pub fn write_sequence_header(w: &mut W, s: &SequenceHeader) {
    w.u(12, s.horizontal_size_value.into())
        .u(12, s.vertical_size_value.into())
        .u(4, s.aspect_ratio_information.into())
        .u(4, s.frame_rate_code.into())
        .u(18, s.bit_rate_value.into())
        .u(1, 1) // marker_bit
        .u(10, s.vbv_buffer_size_value.into())
        .flag(s.constrained_parameters_flag)
        .flag(s.load_intra_quantiser_matrix);
    if let Some(m) = &s.intra_quantiser_matrix {
        for &v in m {
            w.u(8, v.into());
        }
    }
    w.flag(s.load_non_intra_quantiser_matrix);
    if let Some(m) = &s.non_intra_quantiser_matrix {
        for &v in m {
            w.u(8, v.into());
        }
    }
}

/// sequence_extension() after the start code (§6.2.2.3).
pub fn write_sequence_extension(w: &mut W, e: &SequenceExtension) {
    w.u(4, 1)
        .u(8, e.profile_and_level_indication.into())
        .flag(e.progressive_sequence)
        .u(2, e.chroma_format as u64)
        .u(2, e.horizontal_size_extension.into())
        .u(2, e.vertical_size_extension.into())
        .u(12, e.bit_rate_extension.into())
        .u(1, 1)
        .u(8, e.vbv_buffer_size_extension.into())
        .flag(e.low_delay)
        .u(2, e.frame_rate_extension_n.into())
        .u(5, e.frame_rate_extension_d.into());
}

/// group_of_pictures_header() after the start code (§6.2.2.6).
pub fn write_gop(w: &mut W, g: &GopHeader) {
    w.flag(g.drop_frame_flag)
        .u(5, g.time_code_hours.into())
        .u(6, g.time_code_minutes.into())
        .flag(g.marker_bit)
        .u(6, g.time_code_seconds.into())
        .u(6, g.time_code_pictures.into())
        .flag(g.closed_gop)
        .flag(g.broken_link);
}

/// picture_header() after the start code (§6.2.3), `extra` extra_information_picture bytes.
pub fn write_picture_header(w: &mut W, p: &PictureHeader, extra: &[u8]) {
    w.u(10, p.temporal_reference.into())
        .u(3, p.picture_coding_type as u64)
        .u(16, p.vbv_delay.into());
    if matches!(p.picture_coding_type, PictureType::P | PictureType::B) {
        w.flag(p.full_pel_forward_vector.unwrap())
            .u(3, p.forward_f_code.unwrap().into());
    }
    if p.picture_coding_type == PictureType::B {
        w.flag(p.full_pel_backward_vector.unwrap())
            .u(3, p.backward_f_code.unwrap().into());
    }
    for &b in extra {
        w.u(1, 1).u(8, b.into());
    }
    w.u(1, 0);
}

/// picture_coding_extension() after the start code (§6.2.3.1).
pub fn write_pce(w: &mut W, e: &PictureCodingExtension) {
    w.u(4, 8)
        .u(4, e.f_code_00.into())
        .u(4, e.f_code_01.into())
        .u(4, e.f_code_10.into())
        .u(4, e.f_code_11.into())
        .u(2, e.intra_dc_precision.into())
        .u(2, e.picture_structure as u64)
        .flag(e.top_field_first)
        .flag(e.frame_pred_frame_dct)
        .flag(e.concealment_motion_vectors)
        .flag(e.q_scale_type)
        .flag(e.intra_vlc_format)
        .flag(e.alternate_scan)
        .flag(e.repeat_first_field)
        .flag(e.chroma_420_type)
        .flag(e.progressive_frame)
        .flag(e.composite_display_flag);
    if e.composite_display_flag {
        w.flag(e.v_axis.unwrap())
            .u(3, e.field_sequence.unwrap().into())
            .flag(e.sub_carrier.unwrap())
            .u(7, e.burst_amplitude.unwrap().into())
            .u(8, e.sub_carrier_phase.unwrap().into());
    }
}

/// One header of a trace fixture: its kind (`SEQ`, `PIC`, ...) and (element, value) lines.
pub struct Block {
    pub kind: String,
    pub lines: Vec<(String, i64)>,
}

/// Read a `scripts/mpeg2_trace_fixture.py` fixture.
pub fn read_trace(text: &str) -> Vec<Block> {
    let mut blocks: Vec<Block> = Vec::new();
    for line in text.lines() {
        if let Some(kind) = line.strip_prefix("@ ") {
            blocks.push(Block {
                kind: kind.to_string(),
                lines: Vec::new(),
            });
            continue;
        }
        let mut it = line.split_whitespace();
        let (_pos, name, value) = (it.next(), it.next().unwrap(), it.next().unwrap());
        blocks
            .last_mut()
            .unwrap()
            .lines
            .push((name.to_string(), value.parse().unwrap()));
    }
    blocks
}
