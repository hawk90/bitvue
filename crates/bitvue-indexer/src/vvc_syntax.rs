//! The syntax tree of one H.266 picture: its access unit's NAL units, their headers and RBSPs,
//! and the coding tree units the CTU walk read.
//!
//! | node | bit range (from the start of the file) |
//! |---|---|
//! | frame (access unit), NAL unit | the bytes they cover; a NAL unit from its header (start code left out) |
//! | `nal_unit_header` and its five fields | exact |
//! | the fields of an access unit delimiter, `aps_params_type`, `aps_adaptation_parameter_set_id`, `aps_chroma_present_flag` | exact |
//! | an RBSP (`seq_parameter_set_rbsp`, `pic_parameter_set_rbsp`, `picture_header_rbsp`, ...) | from the byte after the NAL unit header to the end of the NAL unit |
//! | `sei_message` | from its first payloadType byte to the end of its payload |
//! | `slice_header` | from the byte after the NAL unit header to where slice_data() starts, as the parser read it (emulation prevention bytes accounted for) |
//! | `slice_data` | from there to the end of the NAL unit |
//! | a field of a parameter set / picture header / slice header, an SEI payloadType / payloadSize, a CTU, a coding unit and its fields | empty, at the start of its parent: the parsers do not record where each field is, and a range made up for it would select the wrong field from the hex view |
//!
//! Field values are what `bitvue_vvc` parsed: SPS, PPS, picture header, slice header (with the
//! picture header it carries), the ALF APS filter counts. OPI, DCI and VPS RBSPs, LMCS and
//! scaling list APS data and SEI payloads are not parsed (SEI messages are listed by type and
//! size). CTUs are listed where the walk read coding units in them (a slice it did not walk
//! says why), with the reason the walk stopped where it did; the picture carries the walk's
//! provenance (`decode_provenance`: verified / unverified / scaffold), the same value the
//! overlays report. Both trees of a dual tree are listed (each coding unit names its
//! treeType). Motion vectors are not derived: a coding unit lists what was coded (MVDs,
//! reference indices).

use crate::annexb_vvc::{vvc_frame_picture, VvcCodedPicture};
use crate::avc_syntax::{add_parsed, add_value_children, at, raw_byte, Builder};
use crate::hevc_syntax::add_sei_messages;
use bitvue_engine::{BitRange, Core, StreamId, SyntaxModel};
use bitvue_vvc::{
    CodingTreeUnit, CodingUnit, NalUnit, NalUnitType, ParameterSets, PictureHeader, PredMode,
    Provenance, SliceHeader, SplitMode,
};
use std::collections::HashMap;

/// The syntax tree of frame `frame_index` of an indexed H.266 stream.
pub(crate) fn frame_syntax(
    core: &Core,
    stream: StreamId,
    frame_index: usize,
) -> Result<SyntaxModel, String> {
    let picture = vvc_frame_picture(core, stream, frame_index)?;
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

/// What the walk read of one slice: its header and its CTUs.
type WalkedSlice<'a> = (&'a SliceHeader, Vec<CodingTreeUnit>);

/// The picture's provenance, then its NAL units.
fn add_picture(b: &mut Builder, parent: &str, depth: usize, picture: &VvcCodedPicture) {
    let units = picture.walk_units();
    let pic = bitvue_vvc::picture_slices(&units, &ParameterSets::default());
    // One walk: the CTUs of each slice, by the slice's file offset.
    let mut walked: HashMap<u64, WalkedSlice<'_>> = HashMap::new();
    let mut all_ctus = Vec::new();
    if let Some(pic) = &pic {
        for (nal, sh) in &pic.slices {
            let ctus = pic.ctus(nal, sh);
            all_ctus.extend(ctus.iter().cloned());
            walked.insert(nal.offset, (sh, ctus));
        }
    }
    let provenance = pic
        .as_ref()
        .and_then(|p| p.outcome(&all_ctus).ok())
        .map_or(Provenance::Scaffold, |o| {
            picture.access_unit_outcome(o).provenance()
        });
    b.add(
        Some(parent),
        depth,
        "decode_provenance",
        Some(provenance.as_str().to_string()),
        at(picture.offset * 8),
    );

    // The parameter sets and picture header in effect as each unit is read, to parse the
    // picture header and to say why a slice header did not parse.
    let mut state = ReadState::default();
    for nal in &picture.parameter_sets {
        state.read(nal);
    }
    for (i, nal) in picture.access_unit.iter().enumerate() {
        let reserved = picture.reserved_zero_bits.get(i).copied().unwrap_or(false);
        add_nal(b, parent, depth, i, (nal, reserved), &mut state, &walked);
    }
}

/// Parameter sets of layer 0 and the picture header, as received.
#[derive(Default)]
struct ReadState {
    ps: ParameterSets,
    ph: Option<PictureHeader>,
}

impl ReadState {
    fn read(&mut self, nal: &NalUnit) {
        if nal.header.nuh_layer_id != 0 {
            return;
        }
        match nal.nal_type() {
            NalUnitType::SpsNut => {
                if let Ok(s) = bitvue_vvc::parse_sps(&nal.payload) {
                    self.ps.sps.insert(s.sps_seq_parameter_set_id, s);
                }
            }
            NalUnitType::PpsNut => {
                if let Ok(p) = bitvue_vvc::parse_pps(&nal.payload) {
                    self.ps.pps.insert(p.pps_pic_parameter_set_id, p);
                }
            }
            NalUnitType::PrefixApsNut | NalUnitType::SuffixApsNut => {
                if let Ok(Some(a)) = bitvue_vvc::aps::parse_alf_aps(&nal.payload) {
                    self.ps.alf_aps.insert(a.aps_adaptation_parameter_set_id, a);
                }
            }
            NalUnitType::PhNut => {
                self.ph = bitvue_vvc::parse_picture_header(&nal.payload, &self.ps).ok();
            }
            _ => {}
        }
    }
}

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

/// Fixed-position fields at the start of an RBSP: (name, value, first bit, length).
fn add_fields(
    b: &mut Builder,
    parent: &str,
    depth: usize,
    nal: &NalUnit,
    fields: &[(&str, u32, u64, u64)],
) {
    let s = payload_start(nal) * 8;
    for &(name, value, start, len) in fields {
        b.add(
            Some(parent),
            depth,
            name,
            Some(value.to_string()),
            BitRange::new(s + start, s + start + len),
        );
    }
}

/// One NAL unit, with its nuh_reserved_zero_bit.
fn add_nal(
    b: &mut Builder,
    parent: &str,
    depth: usize,
    index: usize,
    (nal, reserved): (&NalUnit, bool),
    state: &mut ReadState,
    walked: &HashMap<u64, WalkedSlice<'_>>,
) {
    let head = nal.offset;
    let end = nal.offset + nal.size;
    let t = nal.nal_type();
    let layer = if nal.header.nuh_layer_id != 0 {
        format!(", layer {}", nal.header.nuh_layer_id)
    } else {
        String::new()
    };
    let id = b.add(
        Some(parent),
        depth,
        format!("nal_unit[{index}]"),
        Some(format!("{} ({} bytes{layer})", t.name(), nal.size)),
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
        ("nuh_reserved_zero_bit", u32::from(reserved), 1, 1),
        ("nuh_layer_id", u32::from(nal.header.nuh_layer_id), 2, 6),
        ("nal_unit_type", t as u32, 8, 5),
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
    let base = nal.header.nuh_layer_id == 0;
    match t {
        NalUnitType::SpsNut => add_parsed(
            b,
            &id,
            depth + 1,
            "seq_parameter_set_rbsp",
            rbsp,
            bitvue_vvc::parse_sps(&nal.payload).map(|s| serde_json::to_value(s).ok()),
        ),
        NalUnitType::PpsNut => add_parsed(
            b,
            &id,
            depth + 1,
            "pic_parameter_set_rbsp",
            rbsp,
            bitvue_vvc::parse_pps(&nal.payload).map(|p| serde_json::to_value(p).ok()),
        ),
        NalUnitType::PrefixApsNut | NalUnitType::SuffixApsNut => {
            add_aps(b, &id, depth + 1, nal, rbsp)
        }
        NalUnitType::PhNut if base => add_parsed(
            b,
            &id,
            depth + 1,
            "picture_header_rbsp",
            rbsp,
            bitvue_vvc::parse_picture_header(&nal.payload, &state.ps)
                .map(|h| serde_json::to_value(h).ok()),
        ),
        NalUnitType::AudNut => {
            let aud = b.add(
                Some(&id),
                depth + 1,
                "access_unit_delimiter_rbsp",
                None,
                rbsp,
            );
            if let Some(&byte) = nal.payload.first() {
                add_fields(
                    b,
                    &aud,
                    depth + 2,
                    nal,
                    &[
                        ("aud_irap_or_gdr_flag", u32::from(byte >> 7), 0, 1),
                        ("aud_pic_type", u32::from((byte >> 4) & 7), 1, 3),
                    ],
                );
            }
        }
        NalUnitType::EosNut | NalUnitType::EobNut => {
            // end_of_seq_rbsp() / end_of_bitstream_rbsp(): empty
        }
        NalUnitType::PrefixSeiNut | NalUnitType::SuffixSeiNut => {
            let name = if t == NalUnitType::PrefixSeiNut {
                "sei_rbsp (prefix)"
            } else {
                "sei_rbsp (suffix)"
            };
            let sei = b.add(Some(&id), depth + 1, name, None, rbsp);
            add_sei_messages(
                b,
                &sei,
                depth + 2,
                &nal.payload,
                &|byte| file_bit(nal, byte * 8),
                rbsp.end_bit,
                sei_name,
            );
        }
        _ if t.is_vcl() => add_slice(b, &id, depth + 1, nal, state, walked),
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
    state.read(nal);
}

/// An APS (7.3.2.6): its fixed header fields, then the ALF filter counts the parser reads (the
/// LMCS and scaling list data are not parsed).
fn add_aps(b: &mut Builder, parent: &str, depth: usize, nal: &NalUnit, rbsp: BitRange) {
    let (Some(&b0), Some(&b1)) = (nal.payload.first(), nal.payload.get(1)) else {
        b.add(
            Some(parent),
            depth,
            "adaptation_parameter_set_rbsp",
            Some("cut short".to_string()),
            rbsp,
        );
        return;
    };
    let params_type = b0 >> 5;
    let type_name = match params_type {
        0 => "ALF_APS",
        1 => "LMCS_APS",
        2 => "SCALING_APS",
        _ => "reserved",
    };
    let id = b.add(
        Some(parent),
        depth,
        "adaptation_parameter_set_rbsp",
        Some(format!("{type_name}, id {}", b0 & 0x1F)),
        rbsp,
    );
    add_fields(
        b,
        &id,
        depth + 1,
        nal,
        &[
            ("aps_params_type", u32::from(params_type), 0, 3),
            (
                "aps_adaptation_parameter_set_id",
                u32::from(b0 & 0x1F),
                3,
                5,
            ),
            ("aps_chroma_present_flag", u32::from(b1 >> 7), 8, 1),
        ],
    );
    match params_type {
        0 => add_parsed(
            b,
            &id,
            depth + 1,
            "alf_data",
            BitRange::new(rbsp.start_bit + 9, rbsp.end_bit),
            bitvue_vvc::aps::parse_alf_aps(&nal.payload)
                .map(|a| a.and_then(|a| serde_json::to_value(a).ok())),
        ),
        1 | 2 if rbsp.end_bit > rbsp.start_bit + 9 => {
            b.add(
                Some(&id),
                depth + 1,
                if params_type == 1 {
                    "lmcs_data"
                } else {
                    "scaling_list_data"
                },
                Some("not parsed".to_string()),
                BitRange::new(rbsp.start_bit + 9, rbsp.end_bit),
            );
        }
        _ => {}
    }
}

/// The name of an SEI payloadType (H.266 Annex D, H.274).
fn sei_name(payload_type: usize) -> &'static str {
    match payload_type {
        0 => "buffering_period",
        1 => "pic_timing",
        3 => "filler_payload",
        4 => "user_data_registered_itu_t_t35",
        5 => "user_data_unregistered",
        19 => "film_grain_characteristics",
        45 => "frame_packing_arrangement",
        129 => "parameter_sets_inclusion_indication",
        130 => "decoding_unit_info",
        132 => "decoded_picture_hash",
        133 => "scalable_nesting",
        134 => "region_refresh_info",
        137 => "mastering_display_colour_volume",
        144 => "content_light_level_info",
        145 => "dependent_rap_indication",
        147 => "alternative_transfer_characteristics",
        148 => "ambient_viewing_environment",
        149 => "content_colour_volume",
        150 => "equirectangular_projection",
        154 => "sphere_rotation",
        155 => "regionwise_packing",
        156 => "omni_viewport",
        168 => "frame_field_info",
        203 => "subpic_level_info",
        204 => "sample_aspect_ratio_info",
        _ => "sei_payload",
    }
}

/// A coded slice NAL unit: its header fields and the CTUs the walk read from its data.
fn add_slice(
    b: &mut Builder,
    parent: &str,
    depth: usize,
    nal: &NalUnit,
    state: &ReadState,
    walked: &HashMap<u64, WalkedSlice<'_>>,
) {
    let start = payload_start(nal) * 8;
    let end = (nal.offset + nal.size) * 8;
    let refused = |b: &mut Builder, reason: String| {
        b.add(
            Some(parent),
            depth,
            "slice_layer_rbsp",
            Some(reason),
            BitRange::new(start, end),
        );
    };
    if nal.header.nuh_layer_id != 0 {
        return refused(
            b,
            "not decoded: layer above 0 (only the base layer is analysed)".to_string(),
        );
    }
    if matches!(nal.nal_type() as u8, 4..=6 | 11) {
        return refused(
            b,
            "not decoded: reserved NAL unit type (ignored by a decoder)".to_string(),
        );
    }
    let Some((sh, ctus)) = walked.get(&nal.offset) else {
        let in_slice = crate::annexb_vvc::picture_header_in_slice(nal);
        let why = match bitvue_vvc::parse_slice_header(
            &nal.payload,
            nal.nal_type(),
            if in_slice { None } else { state.ph.as_ref() },
            &state.ps,
        ) {
            Err(e) => format!("not decoded: the slice header did not parse: {e}"),
            Ok(_) => "not decoded: not a slice of this picture's walk".to_string(),
        };
        return refused(b, why);
    };
    let data_start = file_bit(nal, sh.slice_data_byte_offset * 8).clamp(start, end);
    let header_id = b.add(
        Some(parent),
        depth,
        "slice_header",
        None,
        BitRange::new(start, data_start),
    );
    if let Ok(value) = serde_json::to_value(sh) {
        add_value_children(b, &header_id, depth + 1, &value, start);
    }
    let complete = ctus.iter().filter(|c| c.complete).count();
    let status = match ctus.iter().find_map(|c| c.stop.as_deref()) {
        None if complete == ctus.len() => {
            ", every substream ends with its terminating bit where its data ends".to_string()
        }
        None => ", not every CTU read to its end".to_string(),
        Some(reason) => format!(", walk stopped: {reason}"),
    };
    let data_id = b.add(
        Some(parent),
        depth,
        "slice_data",
        Some(format!(
            "{complete} of {} CTUs read to their end{status}",
            ctus.len()
        )),
        BitRange::new(data_start, end),
    );
    let ctb = ctus.first().map_or(1, |c| c.size.max(1));
    let cols = sh.pic_width_in_ctbs.max(1);
    for ctu in ctus
        .iter()
        .filter(|c| !c.coding_units.is_empty() || c.stop.is_some())
    {
        let count = ctu.coding_units.len();
        let mut value = format!(
            "({}, {}), {count} coding unit{}",
            ctu.x,
            ctu.y,
            if count == 1 { "" } else { "s" }
        );
        if !ctu.complete {
            value.push_str(", not read to its end");
        }
        if let Some(reason) = &ctu.stop {
            value.push_str(&format!(": {reason}"));
        }
        let addr = (ctu.y / ctb) * cols + ctu.x / ctb;
        let ctu_id = b.add(
            Some(&data_id),
            depth + 1,
            format!("coding_tree_unit[{addr}]"),
            Some(value),
            at(data_start),
        );
        for (k, cu) in ctu.coding_units.iter().enumerate() {
            add_cu(b, &ctu_id, depth + 2, k, cu, data_start);
        }
    }
}

fn pred_name(mode: PredMode) -> &'static str {
    match mode {
        PredMode::Intra => "MODE_INTRA",
        PredMode::Inter => "MODE_INTER",
        PredMode::Skip => "MODE_INTER (skip)",
        PredMode::Ibc => "MODE_IBC",
        PredMode::Palette => "MODE_PLT",
    }
}

fn split_name(split: SplitMode) -> &'static str {
    match split {
        SplitMode::None => "none (CTU)",
        SplitMode::QuadTree => "SPLIT_QT",
        SplitMode::HorzB => "SPLIT_BT_HOR",
        SplitMode::VertB => "SPLIT_BT_VER",
        SplitMode::HorzT => "SPLIT_TT_HOR",
        SplitMode::VertT => "SPLIT_TT_VER",
    }
}

fn tree_name(tree_type: u8) -> &'static str {
    match tree_type {
        1 => "DUAL_TREE_LUMA",
        2 => "DUAL_TREE_CHROMA",
        _ => "SINGLE_TREE",
    }
}

fn add_cu(b: &mut Builder, parent: &str, depth: usize, k: usize, cu: &CodingUnit, bit: u64) {
    let qp = cu
        .qp_y
        .map_or("QpY not read".to_string(), |q| format!("QpY {q}"));
    let tree = if cu.tree_type == 0 {
        String::new()
    } else {
        format!(", {}", tree_name(cu.tree_type))
    };
    let id = b.add(
        Some(parent),
        depth,
        format!("coding_unit[{k}]"),
        Some(format!(
            "{} {}x{}, {qp}{tree}",
            pred_name(cu.pred_mode),
            cu.width,
            cu.height
        )),
        at(bit),
    );
    let mut fields: Vec<(&str, String)> = vec![
        ("position", format!("{}, {}", cu.x, cu.y)),
        ("size", format!("{}x{}", cu.width, cu.height)),
        ("split", split_name(cu.split_mode).to_string()),
        ("cqtDepth", cu.cqt_depth.to_string()),
        ("mttDepth", cu.mtt_depth.to_string()),
        ("treeType", tree_name(cu.tree_type).to_string()),
        ("CuPredMode", pred_name(cu.pred_mode).to_string()),
    ];
    if matches!(
        cu.pred_mode,
        PredMode::Inter | PredMode::Skip | PredMode::Ibc
    ) {
        fields.push(("cu_skip_flag", u8::from(cu.skip_flag).to_string()));
        fields.push(("general_merge_flag", u8::from(cu.merge_flag).to_string()));
    }
    for (name, mvd) in [("MvdL0", cu.mvd_l0), ("MvdL1", cu.mvd_l1)] {
        if let Some(m) = mvd {
            fields.push((name, format!("{}, {} (1/16 sample)", m.x, m.y)));
        }
    }
    for (name, r) in [("ref_idx_l0", cu.ref_idx_l0), ("ref_idx_l1", cu.ref_idx_l1)] {
        if let Some(r) = r {
            fields.push((name, r.to_string()));
        }
    }
    fields.push((
        "QpY",
        cu.qp_y.map_or(
            "not read (the walk stopped in this coding unit)".to_string(),
            |q| q.to_string(),
        ),
    ));
    for (name, value) in fields {
        b.add(Some(&id), depth + 1, name, Some(value), at(bit));
    }
}
