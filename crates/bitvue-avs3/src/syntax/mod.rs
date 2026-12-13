//! AVS3 syntax tree construction for the Syntax Detail Panel.
//!
//! Returns plain `(key, value)` pairs rather than bitvue-engine `UnitNode`,
//! keeping this crate free of the stream-state dependency. Each entry's `byte_offset` is the
//! byte holding the first bit of the syntax element, counted like [`Avs3Frame::offset`] from the
//! start of the input (the `00 00 01` of a unit's start code is at the unit offset, the SCI 3
//! bytes later, the header's first bit 4 bytes later).

use crate::frames::Avs3Frame;
use crate::picture_header::{parse_i_picture_header, parse_pb_picture_header, PictureType};
use crate::sequence_header::SequenceHeader;
use serde::{Deserialize, Serialize};

/// A key-value syntax entry used by the Syntax Detail Panel.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyntaxEntry {
    pub key: String,
    pub value: String,
    pub byte_offset: usize,
}

impl SyntaxEntry {
    fn new(key: impl Into<String>, value: impl Into<String>, offset: usize) -> Self {
        Self {
            key: key.into(),
            value: value.into(),
            byte_offset: offset,
        }
    }
}

/// Byte offset of header bit `bit` of the unit whose start code is at `unit`.
fn at(unit: usize, bit: usize) -> usize {
    unit + 4 + bit / 8
}

/// Build syntax entries for a `SequenceHeader` whose start code is at `offset`.
pub fn sequence_header_syntax(sh: &SequenceHeader, offset: usize) -> Vec<SyntaxEntry> {
    let b = |v: bool| u8::from(v).to_string();
    let mut e = vec![
        SyntaxEntry::new("profile_id", format!("{:?}", sh.profile), at(offset, 0)),
        SyntaxEntry::new("level_id", sh.level.to_string(), at(offset, 8)),
        SyntaxEntry::new(
            "progressive_sequence",
            b(sh.progressive_sequence),
            at(offset, 16),
        ),
        SyntaxEntry::new(
            "field_coded_sequence",
            b(sh.field_coded_sequence),
            at(offset, 17),
        ),
        SyntaxEntry::new("horizontal_size", sh.width.to_string(), at(offset, 21)),
        SyntaxEntry::new("vertical_size", sh.height.to_string(), at(offset, 36)),
        SyntaxEntry::new(
            "chroma_format",
            format!("{:?}", sh.chroma_format),
            at(offset, 50),
        ),
        SyntaxEntry::new(
            "sample_precision",
            format!("{} ({}-bit)", sh.sample_precision, sh.bit_depth_luma),
            at(offset, 52),
        ),
    ];
    // encoding_precision is coded for the 10-bit profiles only: 3 bits more after it.
    let coded_precision = sh.profile.bit_depth() == 10;
    if coded_precision {
        e.push(SyntaxEntry::new(
            "encoding_precision",
            sh.encoding_precision.to_string(),
            at(offset, 55),
        ));
    }
    let p = if coded_precision { 58 } else { 55 };
    e.extend([
        SyntaxEntry::new(
            "aspect_ratio",
            sh.aspect_ratio.to_string(),
            at(offset, p + 1),
        ),
        SyntaxEntry::new(
            "frame_rate_code",
            sh.frame_rate_code.to_string(),
            at(offset, p + 5),
        ),
        SyntaxEntry::new("bit_rate", sh.bit_rate.to_string(), at(offset, p + 10)),
        SyntaxEntry::new("low_delay", b(sh.low_delay), at(offset, p + 41)),
        SyntaxEntry::new(
            "temporal_id_enable_flag",
            b(sh.temporal_id_enable_flag),
            at(offset, p + 42),
        ),
        SyntaxEntry::new(
            "bbv_buffer_size",
            sh.bbv_buffer_size.to_string(),
            at(offset, p + 44),
        ),
        SyntaxEntry::new(
            "max_dpb_minus1",
            sh.max_dpb_minus1.to_string(),
            at(offset, p + 63),
        ),
    ]);
    if let Some(t) = &sh.tools {
        let f = t.filter_flags_bit;
        e.extend([
            SyntaxEntry::new(
                "secondary_transform_enable_flag",
                b(t.secondary_transform_enable_flag),
                at(offset, f),
            ),
            SyntaxEntry::new(
                "sample_adaptive_offset_enable_flag",
                b(t.sample_adaptive_offset_enabled),
                at(offset, f + 1),
            ),
            SyntaxEntry::new(
                "adaptive_leveling_filter_enable_flag (ALF)",
                b(t.adaptive_loop_filter_enabled),
                at(offset, f + 2),
            ),
        ]);
    }
    e
}

/// Build syntax entries for a picture header, read again from the frame's bytes with the
/// sequence header in force (`None`: the fields that need it are left out).
pub fn picture_header_syntax(frame: &Avs3Frame, seq: Option<&SequenceHeader>) -> Vec<SyntaxEntry> {
    let o = frame.offset;
    let inter = frame.picture_type != PictureType::I;
    let mut e = Vec::new();
    if inter {
        e.push(SyntaxEntry::new(
            "picture_coding_type",
            format!("{:?}", frame.picture_type),
            at(o, 33),
        ));
    } else {
        e.push(SyntaxEntry::new("picture_type", "I", o + 3));
    }
    let header = seq.and_then(|s| {
        if inter {
            parse_pb_picture_header(&frame.data, s).ok()
        } else {
            parse_i_picture_header(&frame.data, s).ok()
        }
    });
    let Some(h) = header else {
        return e;
    };
    let bbv_bit = usize::from(inter);
    e.push(SyntaxEntry::new(
        "bbv_delay",
        h.bbv_delay.to_string(),
        at(o, bbv_bit),
    ));
    // I: bbv_delay, time_code_flag (+ 24-bit time_code); P/B: flag, bbv_delay, type.
    let doi_bit = if inter {
        35
    } else {
        33 + if h.time_code.is_some() { 24 } else { 0 }
    };
    e.push(SyntaxEntry::new(
        "decode_order_index",
        h.decode_order_index.to_string(),
        at(o, doi_bit),
    ));
    if let Some(c) = &h.coding {
        e.push(SyntaxEntry::new(
            "picture_qp",
            c.picture_qp.to_string(),
            at(o, c.picture_qp_bit + 1),
        ));
    }
    e
}
