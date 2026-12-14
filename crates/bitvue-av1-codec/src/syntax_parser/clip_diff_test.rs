//! The syntax tree of every AV1 clip in `test_data` against the oracle-checked parsers
//! (`parse_sequence_header`, `parse_frame_header_full_for_layer`): the same values, and every
//! field at the bit range the spec puts it.

use super::*;
use crate::frame_header_full::{parse_frame_header_full_for_layer, RefFrameState};
use crate::{parse_sequence_header, FrameType, ObuType, SequenceHeader};
use bitvue_engine::types::BitRange;

/// One frame header OBU of a clip, with what the full parser read and the syntax tree of it.
struct HeaderCase {
    clip: String,
    packet: usize,
    seq: SequenceHeader,
    full: crate::FrameHeader,
    model: SyntaxModel,
    /// Absolute bit where the OBU's payload (the frame header) starts
    payload_start: u64,
}

fn clip_paths() -> Vec<std::path::PathBuf> {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test_data");
    let mut paths: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| {
            p.extension().is_some_and(|e| e == "ivf")
                && p.file_name()
                    .is_some_and(|n| !n.to_string_lossy().contains("vp9"))
        })
        .collect();
    paths.sort();
    paths
}

/// Every frame header OBU of every AV1 clip, in decoding order per clip.
fn header_cases() -> Vec<HeaderCase> {
    let mut cases = Vec::new();
    for path in clip_paths() {
        let clip = path.file_name().unwrap().to_string_lossy().to_string();
        let data = std::fs::read(&path).unwrap();
        let (_, packets) = crate::ivf::parse_ivf_frames(&data).unwrap();
        let mut seq: Option<SequenceHeader> = None;
        let mut ref_state = RefFrameState::new();
        for (packet, frame) in packets.iter().enumerate() {
            let bytes: &[u8] = &frame.data;
            let mut obus = crate::ObuIterator::new(bytes);
            let mut index = 0;
            while let Some(Ok(found)) = obus.next_obu_with_offset() {
                let obu = &found.obu;
                let model = parse_obu_syntax(
                    &bytes[found.offset..found.offset + found.consumed],
                    index,
                    (found.offset * 8) as u64,
                )
                .unwrap_or_else(|e| panic!("{clip} packet {packet} OBU {index}: {e}"));
                index += 1;
                match obu.header.obu_type {
                    ObuType::SequenceHeader => {
                        seq = Some(parse_sequence_header(&obu.payload).unwrap())
                    }
                    ObuType::Frame | ObuType::FrameHeader => {
                        let s = seq.clone().unwrap();
                        let full = parse_frame_header_full_for_layer(
                            &obu.payload,
                            &s,
                            &mut ref_state,
                            obu.header.temporal_id,
                            obu.header.spatial_id,
                        )
                        .unwrap();
                        let payload_start = ((found.offset + found.consumed) * 8) as u64
                            - obu.payload.len() as u64 * 8;
                        cases.push(HeaderCase {
                            clip: clip.clone(),
                            packet,
                            seq: s,
                            full,
                            model,
                            payload_start,
                        });
                    }
                    _ => {}
                }
            }
        }
    }
    cases
}

fn field<'m>(model: &'m SyntaxModel, name: &str) -> Option<&'m bitvue_engine::types::SyntaxNode> {
    model
        .nodes
        .values()
        .find(|n| n.field_name == name && n.value.is_some())
}

fn flag(model: &SyntaxModel, name: &str) -> Option<bool> {
    field(model, name).map(|n| n.value.as_deref().unwrap().starts_with('1'))
}

/// The spec's uncompressed_header() (5.9.2) up to `error_resilient_mode`: the value and bit range
/// of each field this parser shows, `None` for a field the header does not code.
fn spec_fields(case: &HeaderCase) -> Vec<(&'static str, Option<(bool, BitRange)>)> {
    let at = |offset: u64, len: u64| {
        BitRange::new(
            case.payload_start + offset,
            case.payload_start + offset + len,
        )
    };
    let full = &case.full;
    if case.seq.reduced_still_picture_header {
        return vec![
            ("show_existing_frame", None),
            ("show_frame", None),
            ("error_resilient_mode", None),
        ];
    }
    if full.show_existing_frame {
        return vec![("show_existing_frame", Some((true, at(0, 1))))];
    }
    let temporal_point_bits = match (&case.seq.decoder_model_info, &case.seq.timing_info) {
        (Some(info), Some(timing)) if full.show_frame && !timing.equal_picture_interval => {
            u64::from(info.frame_presentation_time_length_minus_1) + 1
        }
        _ => 0,
    };
    let mut fields = vec![
        ("show_existing_frame", Some((false, at(0, 1)))),
        ("show_frame", Some((full.show_frame, at(3, 1)))),
    ];
    let mut next = 4 + temporal_point_bits + u64::from(!full.show_frame);
    let implicit = full.frame_type == FrameType::Switch
        || (full.frame_type == FrameType::Key && full.show_frame);
    if implicit {
        fields.push(("error_resilient_mode", Some((true, at(next, 0)))));
    } else {
        fields.push((
            "error_resilient_mode",
            Some((full.error_resilient_mode, at(next, 1))),
        ));
        next += 1;
    }
    let _ = next;
    fields
}

fn mismatches(case: &HeaderCase) -> Vec<String> {
    let mut out = Vec::new();
    for (name, want) in spec_fields(case) {
        let got = field(&case.model, name).map(|n| (flag(&case.model, name).unwrap(), n.bit_range));
        if got != want {
            out.push(format!(
                "{} packet {}: {name} is {got:?}, the spec has {want:?}",
                case.clip, case.packet
            ));
        }
    }
    out
}

/// The clips this parser reads right: neither a reduced still picture header nor a
/// `temporal_point_info()` in the frame header (#1099 has those).
#[test]
fn frame_header_fields_sit_where_the_spec_puts_them() {
    let cases = header_cases();
    let plain: Vec<&HeaderCase> = cases
        .iter()
        .filter(|c| !c.seq.reduced_still_picture_header && c.seq.decoder_model_info.is_none())
        .collect();
    assert!(plain.len() > 800, "{} headers", plain.len());
    // the clips cover every branch the parser has: repeated frames, hidden frames (showable_frame),
    // implicit and coded error_resilient_mode
    assert!(plain.iter().any(|c| c.full.show_existing_frame));
    assert!(plain
        .iter()
        .any(|c| !c.full.show_existing_frame && !c.full.show_frame));
    assert!(plain
        .iter()
        .any(|c| c.full.frame_type == FrameType::Inter && c.full.show_frame));
    let wrong: Vec<String> = plain.iter().flat_map(|c| mismatches(c)).collect();
    assert!(wrong.is_empty(), "{wrong:#?}");
    // frame_type: the coded value
    for case in plain.iter().filter(|c| !c.full.show_existing_frame) {
        let node = field(&case.model, "frame_type").unwrap();
        assert_eq!(
            node.bit_range,
            BitRange::new(case.payload_start + 1, case.payload_start + 3)
        );
        let bits: u32 = node.value.as_deref().unwrap()[..1].parse().unwrap();
        assert_eq!(
            FrameType::from_av1_bits(bits),
            case.full.frame_type,
            "{}",
            case.clip
        );
    }
}

/// #1099: the frame header tree is read without the sequence header. A reduced still picture
/// header codes none of these fields, and `temporal_point_info()` comes between `show_frame` and
/// `error_resilient_mode`; the tree shows the following bits under the wrong names.
#[test]
#[ignore = "#1099: the frame header syntax tree ignores reduced_still_picture_header and temporal_point_info"]
fn frame_header_fields_of_every_clip_sit_where_the_spec_puts_them() {
    let wrong: Vec<String> = header_cases().iter().flat_map(mismatches).collect();
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The sequence header tree of every clip shows the values the oracle-checked parser reads.
#[test]
fn sequence_header_fields_match_the_parser_on_every_clip() {
    let mut seen = 0;
    for path in clip_paths() {
        let data = std::fs::read(&path).unwrap();
        let (_, packets) = crate::ivf::parse_ivf_frames(&data).unwrap();
        let bytes: &[u8] = &packets[0].data;
        let models = parse_bitstream_syntax(bytes).unwrap();
        let obus = crate::parse_all_obus(bytes).unwrap();
        for (model, obu) in models.iter().zip(&obus) {
            if obu.header.obu_type != ObuType::SequenceHeader {
                continue;
            }
            seen += 1;
            let seq = parse_sequence_header(&obu.payload).unwrap();
            let value = |name: &str| field(model, name).and_then(|n| n.value.clone());
            let number = |name: &str| -> u32 { value(name).unwrap().parse().unwrap() };
            let clip = path.display();
            assert_eq!(
                number("max_frame_width_minus_1") + 1,
                seq.max_frame_width,
                "{clip}"
            );
            assert_eq!(
                number("max_frame_height_minus_1") + 1,
                seq.max_frame_height,
                "{clip}"
            );
            assert_eq!(
                flag(model, "reduced_still_picture_header"),
                Some(seq.reduced_still_picture_header)
            );
            assert_eq!(
                flag(model, "use_128x128_superblock"),
                Some(seq.use_128x128_superblock),
                "{clip}"
            );
            assert_eq!(flag(model, "enable_cdef"), Some(seq.enable_cdef), "{clip}");
            assert_eq!(
                flag(model, "enable_restoration"),
                Some(seq.enable_restoration),
                "{clip}"
            );
            assert_eq!(
                flag(model, "mono_chrome").unwrap_or(false),
                seq.color_config.mono_chrome,
                "{clip}"
            );
            assert_eq!(
                flag(model, "film_grain_params_present"),
                Some(seq.film_grain_params_present),
                "{clip}"
            );
            // the last field ends where the payload's trailing bits start
            let root = model.get_node(&model.root_id).unwrap();
            let last = field(model, "film_grain_params_present").unwrap();
            assert_eq!(root.bit_range.end_bit, last.bit_range.end_bit, "{clip}");
        }
    }
    assert!(seen >= 60, "{seen} sequence headers");
}
