//! The H.264 Annex B adapter ([`crate::adapter::CodecAdapter::AnnexBAvc`]): one unit per frame,
//! read with `bitvue_avc`'s picture grouping.
//!
//! | step | rule |
//! |---|---|
//! | primary coded pictures | `bitvue_avc::pictures` (7.4.1.2.4 first-slice detection, arbitrary slice order, redundant slices, partitions; the crate's one picture rule) |
//! | access unit bytes | 7.4.1.2.3: an access unit starts at the first access unit delimiter, SPS, PPS, SEI or NAL unit type 14..=18 after the last VCL NAL unit of the picture before, else at its first VCL NAL unit; it ends where the next starts, so the units cover the stream from the first NAL unit on |
//! | frames | a frame picture is a frame; two field pictures in consecutive access units of opposite parity with the same frame_num, the second not IDR and without memory_management_control_operation 5 (3.29, 3.30), are one frame with both fields as child units (`TOP_FIELD` / `BOTTOM_FIELD`); any other field is a frame of one field |
//! | references | `ref_frames` is empty for a frame whose pictures are all I / IDR / SI; for any other frame it is unknown (`None`): reference lists are not built |
//! | frame type | of the first picture (field); a picture is `B` when any of its slices is a B slice, else `P` / `SP` when any is P / SP, else `I` / `SI`, `IDR` for an IDR picture; `?` when no slice header of it parsed |
//! | POC | 8.2.1 per picture (`ParsedSlice::poc`), the smaller of the two fields for a field pair |
//! | display order | POC order within each run from an IDR picture or memory_management_control_operation 5 to the next (C.4.5: those output every earlier picture first); left out for every frame when one frame has no POC |
//!
//! Nothing is dropped silently: slices whose header does not parse, partitions B / C without their
//! partition A, NAL unit types the analysis does not read (auxiliary and extension slices, reserved
//! types) and bytes before the first start code are reported as diagnostics.

use crate::adapter::IndexedStream;
use crate::diagnostics::{container_warning, frame_parse_diagnostic_at};
use bitvue_avc::{AvcStream, NalUnit, NalUnitType, SliceType, Sps};
use bitvue_engine::{ContainerFormat, ContainerModel, Core, StreamId, UnitNode};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

/// One primary coded picture (a frame or a field) of the stream, as the index lists it.
#[derive(Debug, Clone)]
struct CodedPicture {
    /// Its VCL NAL units (indices in `AvcStream::nal_units`).
    vcl: Vec<usize>,
    /// Byte span of its access unit.
    start: usize,
    end: usize,
    /// The first slice whose header parsed.
    first_slice: Option<usize>,
    label: &'static str,
    poc: Option<i32>,
    /// `Some(bottom_field_flag)` for a field picture.
    field: Option<bool>,
    frame_num: Option<u32>,
    idr: bool,
    mmco5: bool,
}

pub(crate) fn index(
    data: &[u8],
    stream: StreamId,
    cancel_flag: &std::sync::atomic::AtomicBool,
) -> Result<Option<IndexedStream>, String> {
    let parsed = bitvue_avc::parse_avc(data)
        .map_err(|e| format!("Failed to parse the H.264 byte stream: {e}"))?;
    if cancel_flag.load(std::sync::atomic::Ordering::SeqCst) {
        return Ok(None);
    }
    if parsed.nal_units.is_empty() {
        return Err("No NAL unit found in the H.264 byte stream".to_string());
    }

    let pictures = coded_pictures(&parsed, data.len());
    let frames = pair_fields(&pictures);
    let display = display_order(&pictures, &frames);

    let mut diagnostics = Vec::new();
    stream_diagnostics(data, &parsed, stream, &mut diagnostics);
    picture_diagnostics(&parsed, &pictures, &frames, stream, &mut diagnostics);

    let units = frames
        .iter()
        .enumerate()
        .map(|(frame_index, members)| {
            frame_unit(
                stream,
                frame_index,
                members,
                &pictures,
                display[frame_index],
            )
        })
        .collect();

    Ok(Some(IndexedStream {
        container: container_model(&parsed, &pictures),
        units,
        diagnostics,
    }))
}

/// The pictures of `bitvue_avc::pictures` with their access unit spans and what the index says
/// about each.
fn coded_pictures(parsed: &AvcStream, data_len: usize) -> Vec<CodedPicture> {
    let groups = bitvue_avc::pictures(parsed);
    let nals = &parsed.nal_units;
    let mut slices_of_unit: HashMap<usize, usize> = HashMap::new();
    for (index, slice) in parsed.slices.iter().enumerate() {
        slices_of_unit.insert(slice.nal_index, index);
    }

    // Access unit starts (7.4.1.2.3); the first one takes everything from the first NAL unit.
    let starts_au = |t: NalUnitType| {
        matches!(
            t,
            NalUnitType::Aud
                | NalUnitType::Sps
                | NalUnitType::Pps
                | NalUnitType::Sei
                | NalUnitType::PrefixNal
                | NalUnitType::SubsetSps
                | NalUnitType::Dps
                | NalUnitType::Reserved17
                | NalUnitType::Reserved18
        )
    };
    let mut starts = Vec::with_capacity(groups.len());
    for (k, group) in groups.iter().enumerate() {
        let first_vcl = group.nal_units[0];
        let start = if k == 0 {
            nals[0].offset
        } else {
            let after_previous = *groups[k - 1].nal_units.last().expect("never empty") + 1;
            (after_previous..first_vcl)
                .find(|&i| starts_au(nals[i].nal_type()))
                .map_or(nals[first_vcl].offset, |i| nals[i].offset)
        };
        starts.push(start);
    }

    groups
        .iter()
        .enumerate()
        .map(|(k, group)| {
            let slices: Vec<&bitvue_avc::ParsedSlice> = group
                .nal_units
                .iter()
                .filter_map(|i| slices_of_unit.get(i).map(|&s| &parsed.slices[s]))
                .filter(|s| s.header.redundant_pic_cnt == 0)
                .collect();
            let first = group.first_slice(parsed);
            CodedPicture {
                vcl: group.nal_units.clone(),
                start: starts[k],
                end: starts.get(k + 1).copied().unwrap_or(data_len),
                first_slice: group.first_slice,
                label: picture_label(group.is_idr, &slices),
                poc: first.map(|s| s.poc),
                field: first
                    .filter(|s| s.header.field_pic_flag)
                    .map(|s| s.header.bottom_field_flag),
                frame_num: first.map(|s| s.header.frame_num),
                idr: group.is_idr,
                mmco5: first.is_some_and(|s| bitvue_avc::poc::has_mmco5(&s.header)),
            }
        })
        .collect()
}

/// The type shown for a picture from its (primary) slices: see the module table.
fn picture_label(idr: bool, slices: &[&bitvue_avc::ParsedSlice]) -> &'static str {
    if slices.is_empty() {
        return "?";
    }
    let has = |t: SliceType| slices.iter().any(|s| s.header.slice_type == t);
    if has(SliceType::B) {
        "B"
    } else if has(SliceType::P) {
        "P"
    } else if has(SliceType::Sp) {
        "SP"
    } else if idr {
        "IDR"
    } else if has(SliceType::Si) && !has(SliceType::I) {
        "SI"
    } else {
        "I"
    }
}

/// Pictures grouped into frames (indices in `pictures`): see the module table.
fn pair_fields(pictures: &[CodedPicture]) -> Vec<Vec<usize>> {
    let mut frames: Vec<Vec<usize>> = Vec::with_capacity(pictures.len());
    let mut k = 0;
    while k < pictures.len() {
        let first = &pictures[k];
        let pairs_with_next = pictures.get(k + 1).is_some_and(|second| {
            matches!((first.field, second.field), (Some(a), Some(b)) if a != b)
                && first.frame_num.is_some()
                && first.frame_num == second.frame_num
                && !second.idr
                && !second.mmco5
        });
        if pairs_with_next {
            frames.push(vec![k, k + 1]);
            k += 2;
        } else {
            frames.push(vec![k]);
            k += 1;
        }
    }
    frames
}

/// The POC of a frame: the smaller of its pictures'; `None` when one of them has none.
fn frame_poc(pictures: &[CodedPicture], members: &[usize]) -> Option<i32> {
    members
        .iter()
        .map(|&k| pictures[k].poc)
        .collect::<Option<Vec<i32>>>()
        .and_then(|pocs| pocs.into_iter().min())
}

/// Each frame's position in display order (see the module table), or `None` for all of them.
fn display_order(pictures: &[CodedPicture], frames: &[Vec<usize>]) -> Vec<Option<usize>> {
    let mut keys = Vec::with_capacity(frames.len());
    let mut period = 0usize;
    for (frame_index, members) in frames.iter().enumerate() {
        let first = &pictures[members[0]];
        if frame_index > 0 && (first.idr || first.mmco5) {
            period += 1;
        }
        let Some(poc) = frame_poc(pictures, members) else {
            return vec![None; frames.len()];
        };
        keys.push((period, poc, frame_index));
    }
    keys.sort_unstable();
    let mut order = vec![None; frames.len()];
    for (rank, &(_, _, frame_index)) in keys.iter().enumerate() {
        order[frame_index] = Some(rank);
    }
    order
}

/// "Top field" / "Bottom field" / "Frame" for a picture.
fn structure_name(field: Option<bool>) -> &'static str {
    match field {
        Some(false) => "Top field",
        Some(true) => "Bottom field",
        None => "Frame",
    }
}

fn frame_unit(
    stream: StreamId,
    frame_index: usize,
    members: &[usize],
    pictures: &[CodedPicture],
    display_order: Option<usize>,
) -> UnitNode {
    let first = &pictures[members[0]];
    let last = &pictures[*members.last().expect("never empty")];
    let size = last.end - first.start;
    let mut unit = UnitNode::new(stream, "FRAME".to_string(), first.start as u64, size);
    unit.frame_index = Some(frame_index);
    unit.frame_type = Some(Arc::from(first.label));
    unit.poc = frame_poc(pictures, members);
    unit.display_order = display_order;
    // A frame of intra pictures only references nothing; which pictures an inter frame
    // references is not worked out (reference list construction), so it stays unknown.
    if members
        .iter()
        .all(|&k| matches!(pictures[k].label, "I" | "IDR" | "SI"))
    {
        unit.ref_frames = Some(Vec::new());
    }
    let structure = match members {
        [_, _] => ", field pair",
        [k] if pictures[*k].field.is_some() => ", single field",
        _ => "",
    };
    unit.display_name = Arc::from(format!(
        "Frame {frame_index} @ 0x{:08X} ({size} bytes{structure})",
        first.start
    ));
    // A frame of fields lists them, so both fields' types, POCs and bytes stay visible.
    if first.field.is_some() {
        unit.children = members
            .iter()
            .map(|&k| {
                let p = &pictures[k];
                let unit_type = if p.field == Some(true) {
                    "BOTTOM_FIELD"
                } else {
                    "TOP_FIELD"
                };
                let mut child = UnitNode::new(
                    stream,
                    unit_type.to_string(),
                    p.start as u64,
                    p.end - p.start,
                );
                child.frame_type = Some(Arc::from(p.label));
                child.poc = p.poc;
                child.display_name = Arc::from(format!(
                    "{} ({}) @ 0x{:08X} ({} bytes)",
                    structure_name(p.field),
                    p.label,
                    p.start,
                    p.end - p.start
                ));
                child
            })
            .collect();
    }
    unit
}

/// The SPS the stream's first parsed slice uses, else the first SPS.
fn active_sps<'a>(parsed: &'a AvcStream, pictures: &[CodedPicture]) -> Option<&'a Sps> {
    pictures
        .iter()
        .find_map(|p| p.first_slice)
        .and_then(|s| parsed.get_pps(parsed.slices[s].header.pic_parameter_set_id))
        .and_then(|pps| parsed.get_sps(pps.seq_parameter_set_id))
        .or_else(|| {
            parsed
                .sps_map
                .keys()
                .min()
                .and_then(|id| parsed.get_sps(*id))
        })
}

fn container_model(parsed: &AvcStream, pictures: &[CodedPicture]) -> ContainerModel {
    let sps = active_sps(parsed, pictures);
    // VUI timing (E.2.1): a frame lasts two ticks, so frames per second = time_scale / (2 *
    // num_units_in_tick).
    let rate = sps
        .and_then(|s| s.vui_parameters.as_ref())
        .filter(|v| v.timing_info_present_flag && v.time_scale > 0 && v.num_units_in_tick > 0)
        .and_then(|v| Some((v.time_scale, v.num_units_in_tick.checked_mul(2)?)));
    ContainerModel {
        format: ContainerFormat::Raw,
        codec: "avc".to_string(),
        track_count: 1,
        duration_ms: None,
        bitrate_bps: None,
        width: sps.map(|s| s.display_width()),
        height: sps.map(|s| s.display_height()),
        bit_depth: sps.map(|s| s.bit_depth_luma()),
        frame_rate_num: rate.map(|(num, _)| num),
        frame_rate_den: rate.map(|(_, den)| den),
    }
}

/// Diagnostics about the stream as a whole: bytes before the first start code and NAL unit types
/// that are not analysed.
fn stream_diagnostics(
    data: &[u8],
    parsed: &AvcStream,
    stream: StreamId,
    diagnostics: &mut Vec<bitvue_engine::Event>,
) {
    let first = parsed.nal_units[0].offset;
    // leading_zero_8bits are allowed (B.1.1); anything else is not part of the byte stream.
    if data[..first].iter().any(|&b| b != 0) {
        diagnostics.push(container_warning(
            stream,
            0,
            format!("{first} bytes before the first start code are not part of any NAL unit"),
        ));
    }

    let mut skipped: BTreeMap<u8, (usize, usize)> = BTreeMap::new();
    for nal in &parsed.nal_units {
        let t = nal.nal_type() as u8;
        let unread = matches!(t, 0 | 17 | 18 | 19..=31);
        if unread {
            skipped.entry(t).or_insert((nal.offset, 0)).1 += 1;
        }
    }
    for (t, (offset, count)) in skipped {
        let what = match t {
            19 => "auxiliary coded picture slices (not part of the primary picture)".to_string(),
            20 | 21 => "coded slice extensions (other layers or views)".to_string(),
            0 => "unspecified NAL unit type 0".to_string(),
            _ => format!("reserved / unspecified NAL unit type {t}"),
        };
        diagnostics.push(container_warning(
            stream,
            offset as u64,
            format!(
                "{count} NAL unit(s) of type {t} ({what}) are inside the access units but are \
                 not analysed; the first is at byte {offset}"
            ),
        ));
    }
}

/// Diagnostics per picture: slices whose header does not parse and partitions B / C whose
/// partition A is not found.
fn picture_diagnostics(
    parsed: &AvcStream,
    pictures: &[CodedPicture],
    frames: &[Vec<usize>],
    stream: StreamId,
    diagnostics: &mut Vec<bitvue_engine::Event>,
) {
    let parsed_slices: std::collections::HashSet<usize> =
        parsed.slices.iter().map(|s| s.nal_index).collect();
    let matched_partitions: std::collections::HashSet<usize> = parsed
        .partitions
        .iter()
        .filter(|p| p.partition_a.is_some())
        .map(|p| p.nal_index)
        .collect();
    for (frame_index, members) in frames.iter().enumerate() {
        for &k in members {
            let picture = &pictures[k];
            if picture.first_slice.is_none() {
                diagnostics.push(frame_parse_diagnostic_at(
                    stream,
                    frame_index,
                    picture.start as u64,
                    "No slice header of this picture parsed (its SPS / PPS is missing or does \
                     not parse, or the headers are damaged): its type, POC and display order \
                     are unknown"
                        .to_string(),
                ));
            }
            for &i in &picture.vcl {
                let nal: &NalUnit = &parsed.nal_units[i];
                let t = nal.nal_type();
                if t.has_slice_header() && !parsed_slices.contains(&i) {
                    if picture.first_slice.is_some() {
                        diagnostics.push(frame_parse_diagnostic_at(
                            stream,
                            frame_index,
                            nal.offset as u64,
                            format!(
                                "The slice header of the {} at byte {} did not parse; the \
                                 picture's type and POC come from its other slices",
                                t.name(),
                                nal.offset
                            ),
                        ));
                    }
                } else if t.is_partition_b_or_c() && !matched_partitions.contains(&i) {
                    diagnostics.push(frame_parse_diagnostic_at(
                        stream,
                        frame_index,
                        nal.offset as u64,
                        format!(
                            "The {} at byte {} has no partition A in its access unit",
                            t.name(),
                            nal.offset
                        ),
                    ));
                }
            }
        }
    }
}

// ── Per-frame input for the syntax tree and the overlays ──────────────────────────────────────

/// One coded picture (frame or field) of a frame, ready for `bitvue_avc`'s slice-data walk.
#[derive(Debug, Clone)]
pub struct AvcCodedPicture {
    /// The NAL units of the picture's access unit, offsets in the file.
    pub access_unit: Vec<NalUnit>,
    /// The SPS and PPS in effect before the access unit (the last of each id earlier in the
    /// stream), offsets in the file. Parameter sets inside the access unit are in `access_unit`.
    pub parameter_sets: Vec<NalUnit>,
    /// `Some(bottom_field_flag)` for a field picture, `None` for a frame picture.
    pub field: Option<bool>,
    /// Byte span of the access unit in the file.
    pub offset: u64,
    pub size: usize,
}

impl AvcCodedPicture {
    /// `parameter_sets` then `access_unit`: what the walk reads (later parameter sets of an id
    /// replace earlier ones).
    pub fn walk_units(&self) -> Vec<NalUnit> {
        self.parameter_sets
            .iter()
            .chain(&self.access_unit)
            .cloned()
            .collect()
    }

    /// The SPS of the picture's first slice, from the parameter sets the walk reads; else the
    /// last SPS among them. `None` when there is none.
    pub fn sps(&self) -> Option<Sps> {
        let units = self.walk_units();
        let mut sps_map: HashMap<u8, Sps> = HashMap::new();
        let mut pps_sps: HashMap<u8, u8> = HashMap::new();
        let mut last = None;
        for nal in &units {
            match nal.nal_type() {
                NalUnitType::Sps => {
                    if let Ok(sps) = bitvue_avc::parse_sps(&nal.payload) {
                        last = Some(sps.seq_parameter_set_id);
                        sps_map.insert(sps.seq_parameter_set_id, sps);
                    }
                }
                NalUnitType::Pps => {
                    if let Ok(pps) = bitvue_avc::parse_pps(&nal.payload) {
                        pps_sps.insert(pps.pic_parameter_set_id, pps.seq_parameter_set_id);
                    }
                }
                _ => {}
            }
        }
        let first_slice_sps = self
            .access_unit
            .iter()
            .find(|n| n.nal_type().has_slice_header())
            .and_then(|n| first_pps_id(&n.payload))
            .and_then(|pps_id| pps_sps.get(&pps_id).copied());
        first_slice_sps
            .or(last)
            .and_then(|id| sps_map.get(&id).cloned())
    }
}

/// pic_parameter_set_id of a slice header (first_mb_in_slice, slice_type, then it; all ue(v)).
fn first_pps_id(rbsp: &[u8]) -> Option<u8> {
    let mut reader = bitvue_avc::BitReader::new(rbsp);
    reader.read_ue().ok()?;
    reader.read_ue().ok()?;
    u8::try_from(reader.read_ue().ok()?).ok()
}

/// The coded pictures of one indexed frame: one for a frame picture or a single field, two for a
/// field pair (in decoding order).
#[derive(Debug, Clone)]
pub struct AvcFrameInput {
    pub pictures: Vec<AvcCodedPicture>,
}

/// The coded pictures of frame `frame_index` of an indexed H.264 stream, read back from the file
/// with the parameter sets in effect for them; an error for any other stream or frame.
pub fn avc_frame_pictures(
    core: &Core,
    stream: StreamId,
    frame_index: usize,
) -> Result<AvcFrameInput, String> {
    let (byte_cache, spans) = {
        let stream_state = core.get_stream(stream);
        let state = stream_state.read();
        let is_avc = state
            .container
            .as_ref()
            .and_then(crate::adapter::CodecAdapter::of_indexed)
            == Some(crate::adapter::CodecAdapter::AnnexBAvc);
        if !is_avc {
            return Err("Not an indexed H.264 stream".to_string());
        }
        let unit = state
            .units
            .as_ref()
            .and_then(|m| m.units.iter().find(|u| u.frame_index == Some(frame_index)))
            .ok_or_else(|| format!("No unit found for frame_index {frame_index}"))?;
        let spans: Vec<(u64, usize)> = if unit.children.is_empty() {
            vec![(unit.offset, unit.size)]
        } else {
            unit.children.iter().map(|c| (c.offset, c.size)).collect()
        };
        let byte_cache = state
            .byte_cache
            .clone()
            .ok_or_else(|| "No file open for this stream".to_string())?;
        (byte_cache, spans)
    };
    let data = byte_cache
        .read_range(0, byte_cache.len() as usize)
        .map_err(|e| format!("Failed to read file: {e}"))?;
    let pictures = spans
        .into_iter()
        .map(|(offset, size)| coded_picture_input(data, offset as usize, size))
        .collect::<Result<_, _>>()?;
    Ok(AvcFrameInput { pictures })
}

/// The NAL units of `data[start..end]`, offsets in `data`.
fn nal_units_in(data: &[u8], start: usize, end: usize) -> Result<Vec<NalUnit>, String> {
    let mut units = bitvue_avc::parse_nal_units(&data[start..end])
        .map_err(|e| format!("Failed to read the access unit's NAL units: {e}"))?;
    for unit in &mut units {
        unit.offset += start;
    }
    Ok(units)
}

fn coded_picture_input(data: &[u8], offset: usize, size: usize) -> Result<AvcCodedPicture, String> {
    let end = offset
        .checked_add(size)
        .filter(|&e| e <= data.len())
        .ok_or_else(|| "The frame's bytes are past the end of the file".to_string())?;
    let access_unit = nal_units_in(data, offset, end)?;

    // The last SPS / PPS of each id before the access unit.
    let mut sps: BTreeMap<u32, NalUnit> = BTreeMap::new();
    let mut pps: BTreeMap<u32, NalUnit> = BTreeMap::new();
    for range in bitvue_engine::annex_b::find_nal_ranges(&data[..offset]) {
        let Ok(header) = bitvue_avc::parse_nal_header(data[range.start]) else {
            continue;
        };
        let is_sps = header.nal_unit_type == NalUnitType::Sps;
        if !is_sps && header.nal_unit_type != NalUnitType::Pps {
            continue;
        }
        let raw = &data[range.start + 1..range.end];
        let payload = bitvue_avc::remove_emulation_prevention_bytes(raw);
        let id = if is_sps {
            bitvue_avc::parse_sps(&payload).map(|s| u32::from(s.seq_parameter_set_id))
        } else {
            bitvue_avc::parse_pps(&payload).map(|p| u32::from(p.pic_parameter_set_id))
        };
        let Ok(id) = id else { continue };
        let unit = NalUnit {
            header,
            offset: range.start_code,
            size: range.end - range.start_code,
            payload,
            raw_payload: raw.to_vec(),
        };
        if is_sps {
            sps.insert(id, unit);
        } else {
            pps.insert(id, unit);
        }
    }
    let field = first_field_flag(&access_unit, &sps, &pps);
    Ok(AvcCodedPicture {
        access_unit,
        parameter_sets: sps.into_values().chain(pps.into_values()).collect(),
        field,
        offset: offset as u64,
        size,
    })
}

/// `Some(bottom_field_flag)` when the access unit's first parsed slice is a field.
fn first_field_flag(
    access_unit: &[NalUnit],
    sps: &BTreeMap<u32, NalUnit>,
    pps: &BTreeMap<u32, NalUnit>,
) -> Option<bool> {
    let mut sps_map = HashMap::new();
    let mut pps_map = HashMap::new();
    for nal in sps.values().chain(pps.values()).chain(access_unit) {
        match nal.nal_type() {
            NalUnitType::Sps => {
                if let Ok(s) = bitvue_avc::parse_sps(&nal.payload) {
                    sps_map.insert(s.seq_parameter_set_id, s);
                }
            }
            NalUnitType::Pps => {
                if let Ok(p) = bitvue_avc::parse_pps(&nal.payload) {
                    pps_map.insert(p.pic_parameter_set_id, p);
                }
            }
            _ => {}
        }
    }
    access_unit
        .iter()
        .filter(|n| n.nal_type().has_slice_header())
        .find_map(|n| {
            let header = if n.nal_type() == NalUnitType::SliceDataA {
                bitvue_avc::parse_partition_a_header(
                    &n.payload,
                    &sps_map,
                    &pps_map,
                    n.header.nal_ref_idc,
                )
                .map(|(h, _)| h)
            } else {
                bitvue_avc::parse_slice_header(
                    &n.payload,
                    &sps_map,
                    &pps_map,
                    n.nal_type(),
                    n.header.nal_ref_idc,
                )
            };
            header.ok()
        })
        .and_then(|h| h.field_pic_flag.then_some(h.bottom_field_flag))
}
