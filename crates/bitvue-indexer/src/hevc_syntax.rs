//! The syntax tree of one H.265 picture: its access unit's NAL units, their headers and RBSPs,
//! and the coding tree units the CTU walk read.
//!
//! | node | bit range (from the start of the file) |
//! |---|---|
//! | frame (access unit), NAL unit | the bytes they cover; a NAL unit from its header (start code left out) |
//! | `nal_unit_header` and its four fields | exact |
//! | `pic_type` of an access unit delimiter | exact |
//! | an RBSP (`video_parameter_set_rbsp`, `seq_parameter_set_rbsp`, `pic_parameter_set_rbsp`, ...) | from the byte after the NAL unit header to the end of the NAL unit |
//! | `sei_message` | from its first payloadType byte to the end of its payload |
//! | `slice_segment_header` | from the byte after the NAL unit header to where slice_segment_data() starts, as the walk read it (emulation prevention bytes accounted for) |
//! | `slice_segment_data` | from there to the end of the NAL unit |
//! | a field of a parameter set / slice segment header, an SEI payloadType / payloadSize, a CTU, a coding unit and its fields | empty, at the start of its parent: the parsers do not record where each field is, and a range made up for it would select the wrong field from the hex view |
//!
//! Field values are what `bitvue_hevc` parsed. SEI payloads are listed by type and size, not
//! parsed. CTUs are listed only where the walk read them to their end (a segment it did not walk
//! says why and lists none), and the picture carries the walk's provenance (`decode_provenance`:
//! verified / unverified / scaffold), the same value the overlays report. Motion vectors are not
//! derived: a prediction unit lists what was coded (merge_idx, or inter_pred_idc, ref_idx, mvd
//! and mvp flags).

use crate::annexb_hevc::{hevc_frame_picture, HevcCodedPicture};
use crate::avc_syntax::{add_parsed, add_value_children, at, raw_byte, Builder};
use bitvue_engine::{BitRange, Core, StreamId, SyntaxModel};
use bitvue_hevc::ctu_scan::{CuPred, PictureWalk, WalkedCu};
use bitvue_hevc::{NalUnit, NalUnitType, Sps, VclUnitWalk};

/// The syntax tree of frame `frame_index` of an indexed H.265 stream.
pub(crate) fn frame_syntax(
    core: &Core,
    stream: StreamId,
    frame_index: usize,
) -> Result<SyntaxModel, String> {
    let picture = hevc_frame_picture(core, stream, frame_index)?;
    let range = BitRange::new(
        picture.offset * 8,
        (picture.offset + picture.size as u64) * 8,
    );
    let root_id = "n0".to_string();
    let mut b = Builder {
        model: SyntaxModel::new(root_id.clone(), format!("frame_{frame_index}")),
        next: 0,
    };
    b.add(None, 0, format!("Frame {frame_index}"), None, range);
    add_picture(&mut b, &root_id, 1, &picture);
    Ok(b.model)
}

/// The picture's provenance, then its NAL units.
fn add_picture(b: &mut Builder, parent: &str, depth: usize, picture: &HevcCodedPicture) {
    let units = picture.walk_units();
    let sps = picture.sps();
    let provenance = sps
        .as_ref()
        .map_or(bitvue_hevc::Provenance::Scaffold, |sps| {
            bitvue_hevc::frame_provenance(&units, sps)
        });
    b.add(
        Some(parent),
        depth,
        "decode_provenance",
        Some(provenance.as_str().to_string()),
        at(picture.offset * 8),
    );
    let walk = sps
        .as_ref()
        .map(|sps| (sps, bitvue_hevc::walk_vcl_units(&units, sps, false)));
    let skip = picture.parameter_sets.len();
    for (i, nal) in picture.access_unit.iter().enumerate() {
        let vcl = walk.as_ref().map(|(sps, w)| {
            let unit = w
                .units
                .iter()
                .find(|(index, _)| *index == skip + i)
                .map(|(_, u)| u);
            (*sps, &w.walk, unit)
        });
        let raw_type = picture
            .raw_types
            .get(i)
            .copied()
            .unwrap_or(nal.nal_type() as u8);
        add_nal(b, parent, depth, i, (nal, raw_type), vcl);
    }
}

/// What the walk did with a VCL NAL unit: the SPS, the picture's walk, the unit's entry.
type VclContext<'a> = (&'a Sps, &'a PictureWalk, Option<&'a VclUnitWalk>);

/// File offset of the first byte after the 2-byte NAL unit header.
fn payload_start(nal: &NalUnit) -> u64 {
    nal.offset + 2
}

/// File bit position of RBSP bit `rbsp_bit` of `nal` (emulation prevention bytes counted back
/// in).
fn file_bit(nal: &NalUnit, rbsp_bit: usize) -> u64 {
    (payload_start(nal) + raw_byte(&nal.raw_payload, rbsp_bit / 8) as u64) * 8
        + (rbsp_bit % 8) as u64
}

/// One NAL unit; `raw_type` is its nal_unit_type as coded.
fn add_nal(
    b: &mut Builder,
    parent: &str,
    depth: usize,
    index: usize,
    (nal, raw_type): (&NalUnit, u8),
    vcl: Option<VclContext<'_>>,
) {
    let head = nal.offset;
    let end = nal.offset + nal.size;
    let t = nal.nal_type();
    let type_name = match raw_type {
        0..=9 | 16..=21 | 32..=40 => t.name().to_string(),
        41..=47 => format!("RSV_NVCL{raw_type}"),
        48..=63 => format!("UNSPEC{raw_type}"),
        _ => format!("RSV_VCL{raw_type}"),
    };
    let layer = if nal.header.nuh_layer_id != 0 {
        format!(", layer {}", nal.header.nuh_layer_id)
    } else {
        String::new()
    };
    let id = b.add(
        Some(parent),
        depth,
        format!("nal_unit[{index}]"),
        Some(format!("{type_name} ({} bytes{layer})", nal.size)),
        BitRange::new(head * 8, end * 8),
    );
    let header = b.add(
        Some(&id),
        depth + 1,
        "nal_unit_header",
        None,
        BitRange::new(head * 8, head * 8 + 16),
    );
    for (name, value, start, len) in [
        ("forbidden_zero_bit", 0u32, 0, 1),
        ("nal_unit_type", u32::from(raw_type), 1, 6),
        ("nuh_layer_id", u32::from(nal.header.nuh_layer_id), 7, 6),
        (
            "nuh_temporal_id_plus1",
            u32::from(nal.header.nuh_temporal_id_plus1),
            13,
            3,
        ),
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
    match raw_type {
        32 => add_parsed(
            b,
            &id,
            depth + 1,
            "video_parameter_set_rbsp",
            rbsp,
            bitvue_hevc::vps::parse_vps(&nal.payload).map(|v| serde_json::to_value(v).ok()),
        ),
        33 => add_parsed(
            b,
            &id,
            depth + 1,
            "seq_parameter_set_rbsp",
            rbsp,
            bitvue_hevc::parse_sps(&nal.payload).map(|s| serde_json::to_value(s).ok()),
        ),
        34 => add_parsed(
            b,
            &id,
            depth + 1,
            "pic_parameter_set_rbsp",
            rbsp,
            bitvue_hevc::parse_pps(&nal.payload).map(|p| serde_json::to_value(p).ok()),
        ),
        35 => {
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
                    "pic_type",
                    Some((byte >> 5).to_string()),
                    BitRange::new(s, s + 3),
                );
            }
        }
        36 | 37 => {
            // end_of_seq_rbsp() / end_of_bitstream_rbsp(): empty
        }
        39 | 40 => add_sei(b, &id, depth + 1, nal, rbsp),
        0..=31 => add_segment(b, &id, depth + 1, nal, vcl),
        _ => {
            b.add(
                Some(&id),
                depth + 1,
                "rbsp",
                Some(if nal.raw_payload.is_empty() {
                    "empty".to_string()
                } else {
                    "not parsed".to_string()
                }),
                rbsp,
            );
        }
    }
}

/// The SEI messages of an SEI RBSP (7.3.5): payloadType and payloadSize of each, payloads not
/// parsed.
fn add_sei(b: &mut Builder, parent: &str, depth: usize, nal: &NalUnit, rbsp: BitRange) {
    let name = if nal.nal_type() == NalUnitType::PrefixSeiNut {
        "sei_rbsp (prefix)"
    } else {
        "sei_rbsp (suffix)"
    };
    let id = b.add(Some(parent), depth, name, None, rbsp);
    add_sei_messages(
        b,
        &id,
        depth + 1,
        &nal.payload,
        &|byte| file_bit(nal, byte * 8),
        rbsp.end_bit,
        sei_name,
    );
}

/// The sei_message()s of an SEI RBSP `data` (H.265 7.3.5, H.266 7.3.6, the same syntax):
/// payloadType and payloadSize of each, named by `name`, payloads not parsed. `bit_of` is the
/// file bit position of an RBSP byte, `end_bit` the end of the RBSP.
pub(crate) fn add_sei_messages(
    b: &mut Builder,
    id: &str,
    depth: usize,
    data: &[u8],
    bit_of: &dyn Fn(usize) -> u64,
    end_bit: u64,
    name: fn(usize) -> &'static str,
) {
    let mut pos = 0usize;
    let mut k = 0;
    // more_rbsp_data(): stop at the rbsp_trailing_bits byte (0x80) at the end.
    while pos < data.len() && !(pos + 1 == data.len() && data[pos] == 0x80) {
        let start = pos;
        let read_value = |pos: &mut usize| -> Option<usize> {
            let mut value = 0usize;
            loop {
                let byte = *data.get(*pos)?;
                *pos += 1;
                value = value.checked_add(usize::from(byte))?;
                if byte != 0xFF {
                    return Some(value);
                }
            }
        };
        let (Some(payload_type), Some(payload_size)) = (read_value(&mut pos), read_value(&mut pos))
        else {
            b.add(
                Some(id),
                depth,
                format!("sei_message[{k}]"),
                Some("cut short: payloadType / payloadSize past the end".to_string()),
                BitRange::new(bit_of(start), end_bit),
            );
            return;
        };
        let payload_end = pos.saturating_add(payload_size);
        let cut = payload_end > data.len();
        let message_end = if cut { end_bit } else { bit_of(payload_end) };
        let message = b.add(
            Some(id),
            depth,
            format!("sei_message[{k}]"),
            Some(format!(
                "{} ({payload_type}), {payload_size} bytes{}",
                name(payload_type),
                if cut { ", cut short" } else { "" }
            )),
            BitRange::new(bit_of(start), message_end),
        );
        let bit = bit_of(start);
        b.add(
            Some(&message),
            depth + 1,
            "payloadType",
            Some(payload_type.to_string()),
            at(bit),
        );
        b.add(
            Some(&message),
            depth + 1,
            "payloadSize",
            Some(payload_size.to_string()),
            at(bit),
        );
        b.add(
            Some(&message),
            depth + 1,
            "sei_payload",
            Some("not parsed".to_string()),
            at(bit),
        );
        if cut {
            return;
        }
        pos = payload_end;
        k += 1;
    }
}

/// The name of an SEI payloadType (Annex D, F).
fn sei_name(payload_type: usize) -> &'static str {
    match payload_type {
        0 => "buffering_period",
        1 => "pic_timing",
        2 => "pan_scan_rect",
        3 => "filler_payload",
        4 => "user_data_registered_itu_t_t35",
        5 => "user_data_unregistered",
        6 => "recovery_point",
        9 => "scene_info",
        15 => "picture_snapshot",
        16 => "progressive_refinement_segment_start",
        17 => "progressive_refinement_segment_end",
        19 => "film_grain_characteristics",
        22 => "post_filter_hint",
        23 => "tone_mapping_info",
        45 => "frame_packing_arrangement",
        47 => "display_orientation",
        56 => "green_metadata",
        128 => "structure_of_pictures_info",
        129 => "active_parameter_sets",
        130 => "decoding_unit_info",
        131 => "temporal_sub_layer_zero_idx",
        132 => "decoded_picture_hash",
        133 => "scalable_nesting",
        134 => "region_refresh_info",
        135 => "no_display",
        136 => "time_code",
        137 => "mastering_display_colour_volume",
        138 => "segmented_rect_frame_packing_arrangement",
        139 => "temporal_motion_constrained_tile_sets",
        140 => "chroma_resampling_filter_hint",
        141 => "knee_function_info",
        142 => "colour_remapping_info",
        143 => "deinterlaced_field_identification",
        144 => "content_light_level_info",
        145 => "dependent_rap_indication",
        146 => "coded_region_completion",
        147 => "alternative_transfer_characteristics",
        148 => "ambient_viewing_environment",
        149 => "content_colour_volume",
        150 => "equirectangular_projection",
        151 => "cubemap_projection",
        154 => "sphere_rotation",
        155 => "regionwise_packing",
        156 => "omni_viewport",
        _ => "sei_payload",
    }
}

/// A slice segment NAL unit: its header fields and the CTUs the walk read from its data.
fn add_segment(
    b: &mut Builder,
    parent: &str,
    depth: usize,
    nal: &NalUnit,
    vcl: Option<VclContext<'_>>,
) {
    let start = payload_start(nal) * 8;
    let end = (nal.offset + nal.size) * 8;
    let refused = |reason: String| (reason, BitRange::new(start, end));
    let walked = match vcl {
        None => Err(refused(
            "not decoded: no SPS for this picture (its PPS or SPS is missing)".to_string(),
        )),
        Some((_, _, None)) => Err(refused("not decoded".to_string())),
        Some((sps, walk, Some(unit))) => match unit {
            VclUnitWalk::LayerAboveZero => Err(refused(
                "not decoded: layer above 0 (only the base layer is analysed)".to_string(),
            )),
            VclUnitWalk::Reserved => Err(refused(
                "not decoded: reserved NAL unit type (ignored by a decoder)".to_string(),
            )),
            VclUnitWalk::HeaderError(e) => Err(refused(format!(
                "not decoded: the slice segment header did not parse: {e}"
            ))),
            VclUnitWalk::Walked {
                header,
                data_offset,
                segment,
            } => Ok((sps, walk, header, *data_offset, *segment)),
        },
    };
    let (sps, walk, header, data_offset, segment) = match walked {
        Ok(w) => w,
        Err((reason, range)) => {
            b.add(
                Some(parent),
                depth,
                "slice_segment_layer_rbsp",
                Some(reason),
                range,
            );
            return;
        }
    };
    let data_start = file_bit(nal, data_offset * 8).clamp(start, end);
    let header_id = b.add(
        Some(parent),
        depth,
        "slice_segment_header",
        None,
        BitRange::new(start, data_start),
    );
    if let Ok(value) = serde_json::to_value(header) {
        add_value_children(b, &header_id, depth + 1, &value, start);
    }
    let seg = walk.segments.get(segment);
    let status = match seg.map(|s| &s.result) {
        Some(Ok(())) => {
            ", ends at end_of_slice_segment_flag 1 and rbsp_slice_segment_trailing_bits()"
                .to_string()
        }
        Some(Err(bitvue_hevc::ctu_scan::ScanError::Unsupported(what))) => {
            format!(", not walked past it: {what} is not supported")
        }
        Some(Err(bitvue_hevc::ctu_scan::ScanError::Desync(what))) => {
            format!(", walk stopped before the end of the segment: {what}")
        }
        None => ", not walked".to_string(),
    };
    let data_id = b.add(
        Some(parent),
        depth,
        "slice_segment_data",
        Some(format!("{} CTUs read{status}", seg.map_or(0, |s| s.ctus))),
        BitRange::new(data_start, end),
    );
    // The coding units of this segment, grouped by CTU (CtbAddrInRs), in decoding order.
    let ctb_log2 = u32::from(sps.log2_min_luma_coding_block_size_minus3)
        + 3
        + u32::from(sps.log2_diff_max_min_luma_coding_block_size);
    let ctb = 1u32 << ctb_log2.clamp(4, 6);
    let cols = sps.pic_width_in_luma_samples.div_ceil(ctb);
    let mut current: Option<(u32, String)> = None;
    let mut k = 0usize;
    for cu in walk.cus.iter().filter(|c| c.segment == segment) {
        let addr = (cu.y / ctb) * cols + cu.x / ctb;
        if current.as_ref().map(|(a, _)| *a) != Some(addr) {
            let count = walk
                .cus
                .iter()
                .filter(|c| c.segment == segment && (c.y / ctb) * cols + c.x / ctb == addr)
                .count();
            let id = b.add(
                Some(&data_id),
                depth + 1,
                format!("coding_tree_unit[{addr}]"),
                Some(format!(
                    "({}, {}), {count} coding unit{}",
                    (cu.x / ctb) * ctb,
                    (cu.y / ctb) * ctb,
                    if count == 1 { "" } else { "s" }
                )),
                at(data_start),
            );
            current = Some((addr, id));
            k = 0;
        }
        let ctu_id = current
            .as_ref()
            .map(|(_, id)| id.clone())
            .expect("set above");
        add_cu(b, &ctu_id, depth + 2, k, cu, data_start);
        k += 1;
    }
}

/// PartMode names (Table 7-10).
const PART_MODES: [&str; 8] = [
    "PART_2Nx2N",
    "PART_2NxN",
    "PART_Nx2N",
    "PART_NxN",
    "PART_2NxnU",
    "PART_2NxnD",
    "PART_nLx2N",
    "PART_nRx2N",
];

fn pred_name(pred: CuPred) -> &'static str {
    match pred {
        CuPred::Skip => "MODE_SKIP",
        CuPred::Inter => "MODE_INTER",
        CuPred::Intra => "MODE_INTRA",
    }
}

fn add_cu(b: &mut Builder, parent: &str, depth: usize, k: usize, cu: &WalkedCu, bit: u64) {
    let size = 1u32 << cu.log2_size.min(6);
    let part = PART_MODES
        .get(usize::from(cu.part_mode))
        .copied()
        .unwrap_or("?");
    let id = b.add(
        Some(parent),
        depth,
        format!("coding_unit[{k}]"),
        Some(format!(
            "{} {size}x{size} {part}, QpY {}",
            pred_name(cu.pred),
            cu.qp_y
        )),
        at(bit),
    );
    let list = |v: &[u8]| v.iter().map(u8::to_string).collect::<Vec<_>>().join(", ");
    let mut fields: Vec<(&str, String)> = vec![
        ("position", format!("{}, {}", cu.x, cu.y)),
        ("log2CbSize", cu.log2_size.to_string()),
        ("cqtDepth", cu.depth.to_string()),
        ("CuPredMode", pred_name(cu.pred).to_string()),
        ("PartMode", part.to_string()),
        ("QpY", cu.qp_y.to_string()),
    ];
    if cu.transquant_bypass {
        fields.push(("cu_transquant_bypass_flag", "1".to_string()));
    }
    if cu.pcm {
        fields.push(("pcm_flag", "1".to_string()));
    }
    if !cu.intra_luma.is_empty() {
        fields.push(("IntraPredModeY", list(&cu.intra_luma)));
    }
    if !cu.intra_chroma.is_empty() {
        fields.push(("IntraPredModeC", list(&cu.intra_chroma)));
    }
    if let Some((min, max)) = cu.tu_log2 {
        let text = if min == max {
            format!("{0}x{0}", 1u32 << min)
        } else {
            format!("{0}x{0} .. {1}x{1}", 1u32 << min, 1u32 << max)
        };
        fields.push(("transform_units", text));
    }
    for (name, value) in fields {
        b.add(Some(&id), depth + 1, name, Some(value), at(bit));
    }
    for (j, pu) in cu.pus.iter().enumerate() {
        let what = match (pu.merge_idx, pu.inter_dir) {
            (Some(m), _) => format!("merge_idx {m}"),
            (None, Some(1)) => "PRED_L0".to_string(),
            (None, Some(2)) => "PRED_L1".to_string(),
            (None, Some(3)) => "PRED_BI".to_string(),
            _ => "?".to_string(),
        };
        let pu_id = b.add(
            Some(&id),
            depth + 1,
            format!("prediction_unit[{j}]"),
            Some(format!("{}x{} at ({}, {}), {what}", pu.w, pu.h, pu.x, pu.y)),
            at(bit),
        );
        let mut pu_fields: Vec<(String, String)> = Vec::new();
        if let Some(m) = pu.merge_idx {
            pu_fields.push(("merge_idx".to_string(), m.to_string()));
        }
        if let Some(d) = pu.inter_dir {
            pu_fields.push(("inter_pred_idc".to_string(), (d - 1).to_string()));
        }
        for list in 0..2 {
            if let Some(r) = pu.ref_idx[list] {
                pu_fields.push((format!("ref_idx_l{list}"), r.to_string()));
            }
            if let Some((x, y)) = pu.mvd[list] {
                pu_fields.push((format!("MvdL{list}"), format!("{x}, {y}")));
            }
            if let Some(f) = pu.mvp[list] {
                pu_fields.push((format!("mvp_l{list}_flag"), f.to_string()));
            }
        }
        for (name, value) in pu_fields {
            b.add(Some(&pu_id), depth + 2, name, Some(value), at(bit));
        }
    }
}
