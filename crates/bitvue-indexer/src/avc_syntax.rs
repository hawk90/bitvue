//! The syntax tree of one H.264 frame: its access units' NAL units, their headers and RBSPs, and
//! the macroblocks the slice-data walk read.
//!
//! | node | bit range (from the start of the file) |
//! |---|---|
//! | frame, picture (access unit), NAL unit | the bytes they cover; a NAL unit from its header byte (start code left out) |
//! | `nal_unit_header` and its three fields | exact |
//! | `primary_pic_type` of an access unit delimiter | exact |
//! | an RBSP (`seq_parameter_set_rbsp`, `pic_parameter_set_rbsp`, `sei_rbsp`, ...) | from the byte after the NAL unit header to the end of the NAL unit |
//! | `slice_header` | from the byte after the NAL unit header to where slice_data() starts, as the walk read it (emulation prevention bytes accounted for) |
//! | `slice_data` | from there to the end of the NAL unit |
//! | a field of an SPS / PPS / SEI / slice header, a macroblock and its fields | empty, at the start of its parent: the parsers do not record where each field is, and a range made up for it would select the wrong field from the hex view |
//!
//! Field values are what `bitvue_avc` parsed. Macroblocks are listed only where the slice-data
//! walk read them (a slice it did not walk says why and lists none), and each picture carries the
//! walk's provenance (`decode_provenance`: verified / unverified / scaffold), the same value the
//! overlays report.

use crate::annexb_avc::{avc_frame_pictures, AvcCodedPicture};
use bitvue_avc::{MbType, NalUnit, NalUnitType, SliceMacroblocks};
use bitvue_engine::{BitRange, Core, StreamId, SyntaxModel, SyntaxNode};
use serde_json::Value;

/// Builds the model, assigning node ids in order.
pub(crate) struct Builder {
    pub(crate) model: SyntaxModel,
    pub(crate) next: usize,
}

impl Builder {
    pub(crate) fn add(
        &mut self,
        parent: Option<&str>,
        depth: usize,
        name: impl Into<String>,
        value: Option<String>,
        range: BitRange,
    ) -> String {
        let id = format!("n{}", self.next);
        self.next += 1;
        self.model.add_node(SyntaxNode::new(
            id.clone(),
            range,
            name.into(),
            value,
            parent.map(str::to_string),
            depth,
        ));
        id
    }
}

/// An empty range at `bit`: a node whose own position is not recorded.
pub(crate) fn at(bit: u64) -> BitRange {
    BitRange::new(bit, bit)
}

/// The syntax tree of frame `frame_index` of an indexed H.264 stream.
pub(crate) fn frame_syntax(
    core: &Core,
    stream: StreamId,
    frame_index: usize,
) -> Result<SyntaxModel, String> {
    let input = avc_frame_pictures(core, stream, frame_index)?;
    let first = input.pictures.first().ok_or("The frame has no picture")?;
    let last = input.pictures.last().ok_or("The frame has no picture")?;
    let frame_range = BitRange::new(first.offset * 8, (last.offset + last.size as u64) * 8);

    let root_id = "n0".to_string();
    let mut b = Builder {
        model: SyntaxModel::new(root_id.clone(), format!("frame_{frame_index}")),
        next: 0,
    };
    b.add(None, 0, format!("Frame {frame_index}"), None, frame_range);
    let pair = input.pictures.len() > 1;
    for picture in &input.pictures {
        let parent = if pair || picture.field.is_some() {
            let name = match picture.field {
                Some(false) => "top_field",
                Some(true) => "bottom_field",
                None => "picture",
            };
            b.add(
                Some(&root_id),
                1,
                name,
                None,
                BitRange::new(
                    picture.offset * 8,
                    (picture.offset + picture.size as u64) * 8,
                ),
            )
        } else {
            root_id.clone()
        };
        let depth = if parent == root_id { 1 } else { 2 };
        add_picture(&mut b, &parent, depth, picture);
    }
    Ok(b.model)
}

/// A picture's provenance, then its NAL units.
fn add_picture(b: &mut Builder, parent: &str, depth: usize, picture: &AvcCodedPicture) {
    let units = picture.walk_units();
    let sps = picture.sps();
    let provenance = sps
        .as_ref()
        .map_or(bitvue_avc::Provenance::Scaffold, |sps| {
            bitvue_avc::frame_provenance(&units, sps)
        });
    b.add(
        Some(parent),
        depth,
        "decode_provenance",
        Some(provenance.as_str().to_string()),
        at(picture.offset * 8),
    );
    // Walk results by NAL unit index in `units` (the access unit's units come after the
    // parameter sets).
    let walks: Vec<(usize, Result<SliceMacroblocks, bitvue_engine::BitvueError>)> = sps
        .as_ref()
        .map(|sps| bitvue_avc::picture_slices(&units, sps))
        .unwrap_or_default();
    let skip = picture.parameter_sets.len();
    for (i, nal) in picture.access_unit.iter().enumerate() {
        let walk = walks
            .iter()
            .find(|(index, _)| *index == skip + i)
            .map(|(_, w)| w);
        add_nal(b, parent, depth, i, nal, walk);
    }
}

/// File bit position of RBSP bit `rbsp_bit` of `nal`: emulation prevention bytes (the `03` of
/// `00 00 03`, removed from the RBSP exactly as `remove_emulation_prevention_bytes` does) are
/// counted back in.
fn file_bit(nal: &NalUnit, rbsp_bit: usize) -> u64 {
    (payload_start(nal) + raw_byte(&nal.raw_payload, rbsp_bit / 8) as u64) * 8
        + (rbsp_bit % 8) as u64
}

/// The byte of `raw` (a NAL unit payload with its emulation prevention bytes) that RBSP byte
/// `rbsp_byte` comes from; `raw.len()` past the end.
pub(crate) fn raw_byte(raw: &[u8], rbsp_byte: usize) -> usize {
    let target = rbsp_byte;
    let (mut i, mut out) = (0usize, 0usize);
    while i < raw.len() && out < target {
        let epb = i + 2 < raw.len() && raw[i] == 0 && raw[i + 1] == 0 && raw[i + 2] == 3;
        if epb {
            // RBSP bytes `out` and `out + 1` are raw bytes `i` and `i + 1`; `i + 2` is dropped
            if target == out + 1 {
                i += 1;
                break;
            }
            i += 3;
            out += 2;
        } else {
            i += 1;
            out += 1;
        }
    }
    i
}

/// File offset of the NAL unit header byte.
fn header_byte(nal: &NalUnit) -> u64 {
    (nal.offset + nal.size - nal.raw_payload.len() - 1) as u64
}

/// File offset of the first byte after the NAL unit header.
fn payload_start(nal: &NalUnit) -> u64 {
    header_byte(nal) + 1
}

fn nal_end(nal: &NalUnit) -> u64 {
    (nal.offset + nal.size) as u64
}

fn add_nal(
    b: &mut Builder,
    parent: &str,
    depth: usize,
    index: usize,
    nal: &NalUnit,
    walk: Option<&Result<SliceMacroblocks, bitvue_engine::BitvueError>>,
) {
    let t = nal.nal_type();
    let head = header_byte(nal);
    let end = nal_end(nal);
    let id = b.add(
        Some(parent),
        depth,
        format!("nal_unit[{index}]"),
        Some(format!("{} ({} bytes)", t.name(), nal.size)),
        BitRange::new(head * 8, end * 8),
    );
    let header = b.add(
        Some(&id),
        depth + 1,
        "nal_unit_header",
        None,
        BitRange::new(head * 8, head * 8 + 8),
    );
    for (name, value, start, len) in [
        (
            "forbidden_zero_bit",
            u32::from(nal.header.forbidden_zero_bit),
            0,
            1,
        ),
        ("nal_ref_idc", u32::from(nal.header.nal_ref_idc), 1, 2),
        ("nal_unit_type", t as u32, 3, 5),
    ] {
        b.add(
            Some(&header),
            depth + 2,
            name,
            Some(value.to_string()),
            BitRange::new(head * 8 + start, head * 8 + start + len),
        );
    }

    let rbsp = BitRange::new(payload_start(nal) * 8, end * 8);
    match t {
        NalUnitType::Sps => add_parsed(
            b,
            &id,
            depth + 1,
            "seq_parameter_set_rbsp",
            rbsp,
            bitvue_avc::parse_sps(&nal.payload).map(|s| serde_json::to_value(s).ok()),
        ),
        NalUnitType::Pps => add_parsed(
            b,
            &id,
            depth + 1,
            "pic_parameter_set_rbsp",
            rbsp,
            bitvue_avc::parse_pps(&nal.payload).map(|p| serde_json::to_value(p).ok()),
        ),
        NalUnitType::Sei => add_parsed(
            b,
            &id,
            depth + 1,
            "sei_rbsp",
            rbsp,
            bitvue_avc::parse_sei(&nal.payload).map(|m| serde_json::to_value(m).ok()),
        ),
        NalUnitType::Aud => {
            let aud = b.add(
                Some(&id),
                depth + 1,
                "access_unit_delimiter_rbsp",
                None,
                rbsp,
            );
            if let Some(&byte) = nal.payload.first() {
                let s = payload_start(nal) * 8;
                b.add(
                    Some(&aud),
                    depth + 2,
                    "primary_pic_type",
                    Some((byte >> 5).to_string()),
                    BitRange::new(s, s + 3),
                );
            }
        }
        _ if t.has_slice_header() => add_slice(b, &id, depth + 1, nal, walk),
        _ => {
            b.add(
                Some(&id),
                depth + 1,
                "rbsp",
                Some("not parsed".to_string()),
                rbsp,
            );
        }
    }
}

/// An RBSP node with the fields of what its parser returned, or why it did not parse.
pub(crate) fn add_parsed<E: std::fmt::Display>(
    b: &mut Builder,
    parent: &str,
    depth: usize,
    name: &str,
    range: BitRange,
    parsed: Result<Option<Value>, E>,
) {
    match parsed {
        Ok(Some(value)) => {
            let id = b.add(Some(parent), depth, name, None, range);
            add_value_children(b, &id, depth + 1, &value, range.start_bit);
        }
        Ok(None) => {
            b.add(Some(parent), depth, name, None, range);
        }
        Err(e) => {
            b.add(
                Some(parent),
                depth,
                name,
                Some(format!("did not parse: {e}")),
                range,
            );
        }
    }
}

/// The fields of a parsed structure (its serde form) as children at `bit` with no range of
/// their own; nested structures and lists become subtrees.
pub(crate) fn add_value_children(
    b: &mut Builder,
    parent: &str,
    depth: usize,
    value: &Value,
    bit: u64,
) {
    let children: Vec<(String, &Value)> = match value {
        Value::Object(map) => map.iter().map(|(k, v)| (k.clone(), v)).collect(),
        Value::Array(items) => items
            .iter()
            .enumerate()
            .map(|(i, v)| (format!("[{i}]"), v))
            .collect(),
        _ => return,
    };
    for (name, v) in children {
        match v {
            Value::Object(_) | Value::Array(_) => {
                let summary = match v {
                    Value::Array(items) => Some(format!("{} entries", items.len())),
                    _ => None,
                };
                let id = b.add(Some(parent), depth, name, summary, at(bit));
                add_value_children(b, &id, depth + 1, v, bit);
            }
            Value::Null => {
                b.add(
                    Some(parent),
                    depth,
                    name,
                    Some("absent".to_string()),
                    at(bit),
                );
            }
            Value::String(s) => {
                b.add(Some(parent), depth, name, Some(s.clone()), at(bit));
            }
            other => {
                b.add(Some(parent), depth, name, Some(other.to_string()), at(bit));
            }
        }
    }
}

/// A slice NAL unit: its header fields and the macroblocks the walk read from its data.
fn add_slice(
    b: &mut Builder,
    parent: &str,
    depth: usize,
    nal: &NalUnit,
    walk: Option<&Result<SliceMacroblocks, bitvue_engine::BitvueError>>,
) {
    let start = payload_start(nal) * 8;
    let end = nal_end(nal) * 8;
    let Some(Ok(walk)) = walk else {
        let reason = match walk {
            Some(Err(e)) => format!("not decoded: {e}"),
            _ => "not decoded: no SPS for this picture".to_string(),
        };
        // The header may still parse on its own (the walk also refuses MBAFF / slice groups /
        // SI after reading it); without the walk its end is not known, so it is not split off.
        b.add(
            Some(parent),
            depth,
            "slice_layer_rbsp",
            Some(reason),
            BitRange::new(start, end),
        );
        return;
    };
    let data_start = file_bit(nal, walk.data_start_bit).clamp(start, end);
    let header = b.add(
        Some(parent),
        depth,
        "slice_header",
        None,
        BitRange::new(start, data_start),
    );
    if let Ok(value) = serde_json::to_value(&walk.header) {
        add_value_children(b, &header, depth + 1, &value, start);
    }
    let data = b.add(
        Some(parent),
        depth,
        "slice_data",
        Some(format!(
            "{} macroblocks read{}",
            walk.macroblocks.len(),
            if walk.complete {
                ", ends at rbsp_slice_trailing_bits()"
            } else {
                ", walk stopped before the end of the slice"
            }
        )),
        BitRange::new(data_start, end),
    );
    for mb in &walk.macroblocks {
        let qp = mb.qp.map_or(String::new(), |qp| format!(", QP_Y {qp}"));
        let id = b.add(
            Some(&data),
            depth + 1,
            format!("macroblock[{}]", mb.mb_addr),
            Some(format!("{}{qp}", mb_type_name(mb.mb_type))),
            at(data_start),
        );
        let mut fields: Vec<(&str, String)> = vec![
            ("mb_addr", mb.mb_addr.to_string()),
            ("mb_type", mb_type_name(mb.mb_type).to_string()),
            ("position", format!("{}, {}", mb.x, mb.y)),
            ("skipped", mb.skip.to_string()),
        ];
        if let Some(qp) = mb.qp {
            fields.push(("QP_Y", qp.to_string()));
        }
        if let Some(r) = mb.ref_idx_l0 {
            fields.push(("ref_idx_l0", r.to_string()));
        }
        if let Some(r) = mb.ref_idx_l1 {
            fields.push(("ref_idx_l1", r.to_string()));
        }
        if let Some(m) = mb.mvd_l0 {
            fields.push(("mvd_l0", format!("{}, {}", m.x, m.y)));
        }
        if let Some(m) = mb.mvd_l1 {
            fields.push(("mvd_l1", format!("{}, {}", m.x, m.y)));
        }
        for (name, value) in fields {
            b.add(Some(&id), depth + 2, name, Some(value), at(data_start));
        }
    }
}

/// A macroblock type as the standard names it (Tables 7-11, 7-13, 7-14); the walk groups
/// P_L0_16x16 / P_L0_L0_16x8 / P_L0_L0_8x16 together.
pub(crate) fn mb_type_name(t: MbType) -> &'static str {
    match t {
        MbType::I4x4 => "I_NxN",
        MbType::I16x16 => "I_16x16",
        MbType::IPCM => "I_PCM",
        MbType::PLuma => "P_L0 (16x16 / 16x8 / 8x16)",
        MbType::P8x8 => "P_8x8",
        MbType::BDirect => "B_Direct_16x16",
        MbType::B16x16 => "B_16x16",
        MbType::B16x8 => "B_16x8",
        MbType::B8x16 => "B_8x16",
        MbType::B8x8 => "B_8x8",
        MbType::PSkip => "P_Skip",
        MbType::BSkip => "B_Skip",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nal_with_raw(raw: &[u8]) -> NalUnit {
        NalUnit {
            header: bitvue_avc::parse_nal_header(0x65).unwrap(),
            offset: 100,
            size: 4 + raw.len(),
            payload: bitvue_avc::remove_emulation_prevention_bytes(raw),
            raw_payload: raw.to_vec(),
        }
    }

    /// RBSP bit positions map back to the file past every emulation prevention byte.
    #[test]
    fn rbsp_bits_map_past_emulation_prevention_bytes() {
        // 4-byte start code at 100, header byte at 103, payload from 104
        let nal = nal_with_raw(&[0xAA, 0x00, 0x00, 0x03, 0x01, 0xBB, 0x00, 0x00, 0x03, 0x00]);
        assert_eq!(nal.payload, [0xAA, 0, 0, 0x01, 0xBB, 0, 0, 0]);
        assert_eq!(header_byte(&nal), 103);
        assert_eq!(file_bit(&nal, 0), 104 * 8);
        assert_eq!(file_bit(&nal, 8 + 3), 105 * 8 + 3);
        assert_eq!(file_bit(&nal, 2 * 8), 106 * 8);
        // RBSP byte 3 (0x01) is raw byte 4: the 03 before it is skipped
        assert_eq!(file_bit(&nal, 3 * 8 + 1), 108 * 8 + 1);
        assert_eq!(file_bit(&nal, 4 * 8), 109 * 8);
        assert_eq!(file_bit(&nal, 7 * 8), 113 * 8);
    }
}
