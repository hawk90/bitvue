//! The H.265 Annex B adapter ([`crate::adapter::CodecAdapter::AnnexBHevc`]): one unit per coded
//! picture of layer 0, read with `bitvue_hevc`'s parameter set, slice segment header and POC
//! parsing.
//!
//! | step | rule |
//! |---|---|
//! | NAL units | every NAL unit of the byte stream (B.2); a unit whose header has forbidden_zero_bit set, or that is shorter than its 2-byte header, is reported and not read |
//! | layers | only nuh_layer_id 0 is indexed: units of layers above 0 stay inside the access unit bytes, are reported, and never make a frame |
//! | pictures | a layer-0 VCL NAL unit with first_slice_segment_in_pic_flag 1 (the first bit after the NAL unit header, readable without parameter sets) starts a picture (7.4.7.1); the first VCL NAL unit of the stream starts one whatever its flag. Reserved VCL NAL unit types (10..=15, 22..=31) are ignored, as a decoder does, and reported |
//! | access unit bytes | 7.4.2.4.4: an access unit starts at the first access unit delimiter, VPS, SPS, PPS, prefix SEI or NAL unit type 41..=44 / 48..=55 (layer 0) after the last VCL NAL unit of the picture before, else at its first VCL NAL unit; it ends where the next starts (end of sequence / bitstream, suffix SEI and filler data stay with the picture before), so the units cover the stream from the first NAL unit on |
//! | frame type | `IDR` / `CRA` / `BLA` for an IRAP picture whose slices are all I slices; else `B` when any slice is a B slice, `P` when any is a P slice, else `I`; `?` when no slice segment header of the picture parsed |
//! | picture type | the nal_unit_type of the picture's first VCL NAL unit (`TRAIL_R`, `RASL_N`, `CRA_NUT`, ...) |
//! | references | `ref_frames` is empty for a picture of I slices only; unknown (`None`) for any other: reference picture lists are not built |
//! | POC | PicOrderCntVal (8.3.1) of the picture's first parsed slice segment |
//! | display order | POC order within each run from an IRAP picture with NoRaslOutputFlag 1 (IDR, BLA, the first picture, a CRA after an end of sequence NAL unit) to the next (C.5.2.2: such a picture outputs every earlier picture first); left out for every frame when one picture has no POC. RASL pictures of a CRA with NoRaslOutputFlag 1 are not output by a decoder (8.1.3): they keep their place by POC and are reported |
//! | frame rate | time_scale / num_units_in_tick of the VPS timing, else of the SPS VUI |
//! | temporal_id | TemporalId (nuh_temporal_id_plus1 - 1) of the picture's first VCL NAL unit |
//!
//! Nothing is dropped silently: slice segment headers that do not parse, pictures with none that
//! does, damaged NAL unit headers, units of layers above 0, reserved / unspecified NAL unit types
//! and bytes before the first start code are reported as diagnostics.

use crate::adapter::IndexedStream;
use crate::diagnostics::{container_warning, frame_parse_diagnostic_at};
use bitvue_engine::annex_b::{find_nal_ranges, NalRange};
use bitvue_engine::{ContainerFormat, ContainerModel, Core, StreamId, UnitNode};
use bitvue_hevc::{HevcStream, NalUnit, NalUnitType, ParsedSlice, SliceType, Sps};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

/// The NAL units of a byte stream, as the index reads them.
struct StreamUnits {
    /// The layer-0 units of a type that is read, in order, offsets in the file (start code
    /// left out, as `bitvue_hevc` has them).
    base: Vec<NalUnit>,
    /// The start code offset of each unit of `base`.
    start_codes: Vec<usize>,
    /// The nal_unit_type of each unit of `base` as coded (`NalUnitType` folds the reserved and
    /// unspecified values together).
    raw_types: Vec<u8>,
    /// Units that are set aside, with the reason: (first byte, unit type or `None` for a
    /// damaged header, reason).
    set_aside: Vec<(usize, Option<u8>, SetAside)>,
}

/// Why a NAL unit is not read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum SetAside {
    /// forbidden_zero_bit is 1, or the unit is shorter than its header.
    Damaged,
    /// nuh_layer_id above 0.
    LayerAboveZero,
    /// A reserved VCL NAL unit type: ignored by a decoder.
    ReservedVcl,
    /// A reserved or unspecified non-VCL NAL unit type: kept (it can start an access unit) but
    /// not analysed.
    ReservedNonVcl,
}

/// One coded picture of layer 0, as the index lists it.
#[derive(Debug, Clone)]
struct CodedPicture {
    /// Its VCL NAL units (indices in `StreamUnits::base`).
    vcl: Vec<usize>,
    /// Byte span of its access unit.
    start: usize,
    end: usize,
    /// Its parsed slice segments (indices in `HevcStream::slices`).
    slices: Vec<usize>,
    label: &'static str,
    nal_type: NalUnitType,
    temporal_id: u8,
    poc: Option<i32>,
    /// NoRaslOutputFlag of an IRAP picture.
    no_rasl_output: bool,
}

pub(crate) fn index(
    data: &[u8],
    stream: StreamId,
    cancel_flag: &std::sync::atomic::AtomicBool,
) -> Result<Option<IndexedStream>, String> {
    let ranges = find_nal_ranges(data);
    if ranges.is_empty() {
        return Err("No NAL unit found in the H.265 byte stream".to_string());
    }
    let units = read_units(data, &ranges);
    let parsed = bitvue_hevc::parse_hevc_nal_units(units.base.clone());
    if cancel_flag.load(std::sync::atomic::Ordering::SeqCst) {
        return Ok(None);
    }

    let mut diagnostics = Vec::new();
    stream_diagnostics(data, &ranges, &units, stream, &mut diagnostics);
    let pictures = coded_pictures(&parsed, &units, ranges[0].start_code, data.len());
    if pictures.is_empty() {
        return Err(
            "No coded picture of layer 0 in the H.265 byte stream (no VCL NAL unit that is read)"
                .to_string(),
        );
    }
    let display = display_order(&pictures);
    picture_diagnostics(&parsed, &units, &pictures, stream, &mut diagnostics);

    let frames = pictures
        .iter()
        .enumerate()
        .map(|(frame_index, picture)| {
            frame_unit(stream, frame_index, picture, display[frame_index])
        })
        .collect();

    Ok(Some(IndexedStream {
        container: container_model(&parsed, &pictures),
        units: frames,
        diagnostics,
    }))
}

/// Reads every NAL unit header; sets aside damaged units, units of layers above 0 and reserved
/// types (see the module table).
fn read_units(data: &[u8], ranges: &[NalRange]) -> StreamUnits {
    let mut units = StreamUnits {
        base: Vec::with_capacity(ranges.len()),
        start_codes: Vec::with_capacity(ranges.len()),
        raw_types: Vec::with_capacity(ranges.len()),
        set_aside: Vec::new(),
    };
    for range in ranges {
        let bytes = &data[range.start..range.end];
        let header = match bitvue_hevc::parse_nal_header(bytes) {
            Ok(header) => header,
            Err(_) => {
                units.set_aside.push((range.start, None, SetAside::Damaged));
                continue;
            }
        };
        let raw_type = (bytes[0] >> 1) & 0x3F;
        let reason = if header.nuh_layer_id != 0 {
            Some(SetAside::LayerAboveZero)
        } else if matches!(raw_type, 10..=15 | 22..=31) {
            Some(SetAside::ReservedVcl)
        } else {
            None
        };
        if let Some(reason) = reason {
            units.set_aside.push((range.start, Some(raw_type), reason));
            continue;
        }
        if raw_type >= 41 {
            units
                .set_aside
                .push((range.start, Some(raw_type), SetAside::ReservedNonVcl));
        }
        let raw_payload = bytes[2..].to_vec();
        units.base.push(NalUnit {
            header,
            offset: range.start as u64,
            size: (range.end - range.start) as u64,
            payload: bitvue_hevc::remove_emulation_prevention_bytes(&raw_payload),
            raw_payload,
        });
        units.start_codes.push(range.start_code);
        units.raw_types.push(raw_type);
    }
    units
}

/// first_slice_segment_in_pic_flag: the first bit after the NAL unit header (7.3.6.1).
fn first_slice_segment_in_pic(nal: &NalUnit) -> bool {
    nal.payload.first().is_some_and(|b| b & 0x80 != 0)
}

/// A nal_unit_type that starts an access unit (7.4.2.4.4) when it comes after the last VCL NAL
/// unit of a picture: VPS, SPS, PPS, AUD, prefix SEI, RSV_NVCL41..44, UNSPEC48..55.
fn starts_access_unit(raw_type: u8) -> bool {
    matches!(raw_type, 32..=35 | 39 | 41..=44 | 48..=55)
}

/// The pictures of layer 0 with their access unit spans and what the index says about each.
fn coded_pictures(
    parsed: &HevcStream,
    units: &StreamUnits,
    first_byte: usize,
    data_len: usize,
) -> Vec<CodedPicture> {
    let nals = &parsed.nal_units;
    let mut slice_of_unit: HashMap<usize, usize> = HashMap::new();
    for (index, slice) in parsed.slices.iter().enumerate() {
        slice_of_unit.insert(slice.nal_index, index);
    }

    // VCL NAL units grouped into pictures.
    let mut groups: Vec<Vec<usize>> = Vec::new();
    for (i, nal) in nals.iter().enumerate() {
        if !nal.is_vcl() {
            continue;
        }
        match groups.last_mut() {
            Some(group) if !first_slice_segment_in_pic(nal) => group.push(i),
            _ => groups.push(vec![i]),
        }
    }

    let mut starts = Vec::with_capacity(groups.len());
    for (k, group) in groups.iter().enumerate() {
        let first_vcl = group[0];
        let start = if k == 0 {
            first_byte
        } else {
            let after_previous = *groups[k - 1].last().expect("never empty") + 1;
            (after_previous..first_vcl)
                .find(|&i| starts_access_unit(units.raw_types[i]))
                .map_or(units.start_codes[first_vcl], |i| units.start_codes[i])
        };
        starts.push(start);
    }

    groups
        .iter()
        .enumerate()
        .map(|(k, group)| {
            let slices: Vec<usize> = group
                .iter()
                .filter_map(|i| slice_of_unit.get(i).copied())
                .collect();
            let first = slices.first().map(|&s| &parsed.slices[s]);
            let nal_type = nals[group[0]].nal_type();
            let headers: Vec<&ParsedSlice> = slices.iter().map(|&s| &parsed.slices[s]).collect();
            CodedPicture {
                vcl: group.clone(),
                start: starts[k],
                end: starts.get(k + 1).copied().unwrap_or(data_len),
                label: picture_label(nal_type, &headers),
                nal_type,
                temporal_id: nals[group[0]].header.temporal_id(),
                poc: first.map(|s| s.poc),
                no_rasl_output: first.is_some_and(|s| s.no_rasl_output_flag),
                slices,
            }
        })
        .collect()
}

/// The type shown for a picture from its slice segments: see the module table.
fn picture_label(nal_type: NalUnitType, slices: &[&ParsedSlice]) -> &'static str {
    if slices.is_empty() {
        return "?";
    }
    let has = |t: SliceType| slices.iter().any(|s| s.header.slice_type == t);
    if nal_type.is_irap() && !has(SliceType::B) && !has(SliceType::P) {
        if nal_type.is_idr() {
            "IDR"
        } else if nal_type.is_bla() {
            "BLA"
        } else {
            "CRA"
        }
    } else if has(SliceType::B) {
        "B"
    } else if has(SliceType::P) {
        "P"
    } else {
        "I"
    }
}

/// Each picture's position in display order (see the module table), or `None` for all of them.
fn display_order(pictures: &[CodedPicture]) -> Vec<Option<usize>> {
    let mut keys = Vec::with_capacity(pictures.len());
    let mut period = 0usize;
    for (index, picture) in pictures.iter().enumerate() {
        if index > 0 && picture.no_rasl_output {
            period += 1;
        }
        let Some(poc) = picture.poc else {
            return vec![None; pictures.len()];
        };
        keys.push((period, poc, index));
    }
    keys.sort_unstable();
    let mut order = vec![None; pictures.len()];
    for (rank, &(_, _, index)) in keys.iter().enumerate() {
        order[index] = Some(rank);
    }
    order
}

fn frame_unit(
    stream: StreamId,
    frame_index: usize,
    picture: &CodedPicture,
    display_order: Option<usize>,
) -> UnitNode {
    let size = picture.end - picture.start;
    let mut unit = UnitNode::new(stream, "FRAME".to_string(), picture.start as u64, size);
    unit.frame_index = Some(frame_index);
    unit.frame_type = Some(Arc::from(picture.label));
    unit.picture_type = Some(Arc::from(picture.nal_type.name()));
    unit.temporal_id = Some(picture.temporal_id);
    unit.poc = picture.poc;
    unit.display_order = display_order;
    // A picture of I slices only references nothing; which pictures an inter picture
    // references is not worked out (reference picture list construction), so it stays unknown.
    if matches!(picture.label, "I" | "IDR" | "CRA" | "BLA") {
        unit.ref_frames = Some(Vec::new());
    }
    unit.display_name = Arc::from(format!(
        "Frame {frame_index} @ 0x{:08X} ({size} bytes, {})",
        picture.start,
        picture.nal_type.name()
    ));
    unit
}

/// The SPS of the stream's first parsed slice segment, else the SPS with the smallest id.
fn active_sps<'a>(parsed: &'a HevcStream, pictures: &[CodedPicture]) -> Option<&'a Sps> {
    pictures
        .iter()
        .find_map(|p| p.slices.first())
        .and_then(|&s| parsed.get_pps(parsed.slices[s].header.slice_pic_parameter_set_id))
        .and_then(|pps| parsed.get_sps(pps.pps_seq_parameter_set_id))
        .or_else(|| {
            parsed
                .sps_map
                .keys()
                .min()
                .and_then(|id| parsed.get_sps(*id))
        })
}

fn container_model(parsed: &HevcStream, pictures: &[CodedPicture]) -> ContainerModel {
    let sps = active_sps(parsed, pictures);
    // Timing (7.4.3.1, E.3.1): a picture lasts one clock tick, so pictures per second =
    // time_scale / num_units_in_tick, from the VPS of the SPS, else the SPS VUI (FFmpeg's order
    // when both are there and disagree).
    let positive = |scale: u32, units: u32| (scale > 0 && units > 0).then_some((scale, units));
    let vps_rate = sps
        .and_then(|s| parsed.get_vps(s.sps_video_parameter_set_id))
        .and_then(|vps| vps.timing_info.as_ref())
        .and_then(|t| positive(t.time_scale, t.num_units_in_tick));
    let rate = vps_rate.or_else(|| {
        sps.and_then(|s| s.vui_parameters.as_ref())
            .filter(|v| v.timing_info_present_flag)
            .and_then(|v| positive(v.time_scale?, v.num_units_in_tick?))
    });
    ContainerModel {
        format: ContainerFormat::Raw,
        codec: "hevc".to_string(),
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

/// Diagnostics about the stream as a whole: bytes before the first start code and the NAL units
/// that are set aside.
fn stream_diagnostics(
    data: &[u8],
    ranges: &[NalRange],
    units: &StreamUnits,
    stream: StreamId,
    diagnostics: &mut Vec<bitvue_engine::Event>,
) {
    let first = ranges[0].start_code;
    // leading_zero_8bits are allowed (B.2.1); anything else is not part of the byte stream.
    if data[..first].iter().any(|&b| b != 0) {
        diagnostics.push(container_warning(
            stream,
            0,
            format!("{first} bytes before the first start code are not part of any NAL unit"),
        ));
    }

    // (reason, unit type) -> (first offset, count)
    let mut grouped: BTreeMap<(SetAside, Option<u8>), (usize, usize)> = BTreeMap::new();
    for &(offset, unit_type, reason) in &units.set_aside {
        let key = match reason {
            // one line for every layer above 0, whatever the unit types
            SetAside::LayerAboveZero => (reason, None),
            _ => (reason, unit_type),
        };
        grouped.entry(key).or_insert((offset, 0)).1 += 1;
    }
    for ((reason, unit_type), (offset, count)) in grouped {
        let what = match (reason, unit_type) {
            (SetAside::Damaged, _) => format!(
                "{count} NAL unit(s) whose header does not parse (forbidden_zero_bit set, or \
                 shorter than the 2-byte header) are inside the access units but are not read"
            ),
            (SetAside::LayerAboveZero, _) => format!(
                "{count} NAL unit(s) of layers above 0 (nuh_layer_id > 0) are inside the access \
                 units but are not indexed: only the base layer is listed as frames and analysed"
            ),
            (SetAside::ReservedVcl, Some(t)) => format!(
                "{count} NAL unit(s) of reserved VCL type {t} are inside the access units but \
                 are ignored, as a decoder ignores them"
            ),
            (_, t) => format!(
                "{count} NAL unit(s) of reserved / unspecified type {} are inside the access \
                 units but are not analysed",
                t.map_or("?".to_string(), |t| t.to_string())
            ),
        };
        diagnostics.push(container_warning(
            stream,
            offset as u64,
            format!("{what}; the first is at byte {offset}"),
        ));
    }
}

/// Diagnostics per picture: slice segments whose header does not parse, pictures with none that
/// parses, RASL pictures that a decoder does not output.
fn picture_diagnostics(
    parsed: &HevcStream,
    units: &StreamUnits,
    pictures: &[CodedPicture],
    stream: StreamId,
    diagnostics: &mut Vec<bitvue_engine::Event>,
) {
    let parsed_units: std::collections::HashSet<usize> =
        parsed.slices.iter().map(|s| s.nal_index).collect();
    // NoRaslOutputFlag of the last IRAP picture in decoding order.
    let mut irap_no_rasl_output = false;
    for (frame_index, picture) in pictures.iter().enumerate() {
        if picture.slices.is_empty() {
            diagnostics.push(frame_parse_diagnostic_at(
                stream,
                frame_index,
                picture.start as u64,
                "No slice segment header of this picture parsed (its SPS / PPS is missing or \
                 does not parse, or the headers are damaged): its type, POC and display order \
                 are unknown"
                    .to_string(),
            ));
        } else {
            for &i in &picture.vcl {
                if !parsed_units.contains(&i) {
                    let nal = &parsed.nal_units[i];
                    diagnostics.push(frame_parse_diagnostic_at(
                        stream,
                        frame_index,
                        units.start_codes[i] as u64,
                        format!(
                            "The slice segment header of the {} NAL unit at byte {} did not \
                             parse; the picture's type and POC come from its other segments",
                            nal.nal_type().name(),
                            nal.offset
                        ),
                    ));
                }
            }
        }
        if picture.nal_type.is_irap() {
            irap_no_rasl_output = picture.no_rasl_output;
        } else if picture.nal_type.is_rasl() && irap_no_rasl_output {
            diagnostics.push(frame_parse_diagnostic_at(
                stream,
                frame_index,
                picture.start as u64,
                "RASL picture of a CRA / BLA picture with NoRaslOutputFlag 1 (the stream starts \
                 at it, or it follows an end of sequence): a decoder does not output it (8.1.3), \
                 its references may be missing; it is listed for analysis"
                    .to_string(),
            ));
        }
    }
}

// ── Per-frame input for the syntax tree and the overlays ──────────────────────────────────────

/// One coded picture of layer 0, ready for `bitvue_hevc`'s CTU walk.
#[derive(Debug, Clone)]
pub struct HevcCodedPicture {
    /// The NAL units of the picture's access unit (every layer), offsets in the file (start
    /// codes left out); units whose header does not parse are not in it.
    pub access_unit: Vec<NalUnit>,
    /// nal_unit_type of each unit of `access_unit` as coded (`NalUnitType` folds the reserved
    /// and unspecified values together).
    pub raw_types: Vec<u8>,
    /// The VPS, SPS and PPS of layer 0 in effect before the access unit (the last of each id
    /// earlier in the stream), offsets in the file. Parameter sets inside the access unit are in
    /// `access_unit`.
    pub parameter_sets: Vec<NalUnit>,
    /// Byte span of the access unit in the file.
    pub offset: u64,
    pub size: usize,
}

impl HevcCodedPicture {
    /// `parameter_sets` then `access_unit`: what the walk reads (later parameter sets of an id
    /// replace earlier ones).
    pub fn walk_units(&self) -> Vec<NalUnit> {
        self.parameter_sets
            .iter()
            .chain(&self.access_unit)
            .cloned()
            .collect()
    }

    /// The SPS the picture's first layer-0 slice segment refers to (through its PPS), among the
    /// parameter sets the walk reads. `None` when the PPS or the SPS is not there: nothing is
    /// filled in with another SPS.
    pub fn sps(&self) -> Option<Sps> {
        let units = self.walk_units();
        let mut sps_map: HashMap<u8, Sps> = HashMap::new();
        let mut pps_sps: HashMap<u8, u8> = HashMap::new();
        for nal in units.iter().filter(|n| n.header.nuh_layer_id == 0) {
            match nal.nal_type() {
                NalUnitType::SpsNut => {
                    if let Ok(sps) = bitvue_hevc::parse_sps(&nal.payload) {
                        sps_map.insert(sps.sps_seq_parameter_set_id, sps);
                    }
                }
                NalUnitType::PpsNut => {
                    if let Ok(pps) = bitvue_hevc::parse_pps(&nal.payload) {
                        pps_sps.insert(pps.pps_pic_parameter_set_id, pps.pps_seq_parameter_set_id);
                    }
                }
                _ => {}
            }
        }
        let pps_id = self
            .access_unit
            .iter()
            .find(|n| n.header.nuh_layer_id == 0 && n.is_vcl())
            .and_then(slice_pps_id)?;
        let sps_id = pps_sps.get(&pps_id)?;
        sps_map.get(sps_id).cloned()
    }
}

/// slice_pic_parameter_set_id of a slice segment header: first_slice_segment_in_pic_flag,
/// no_output_of_prior_pics_flag of an IRAP picture, then it (ue(v), 7.3.6.1).
fn slice_pps_id(nal: &NalUnit) -> Option<u8> {
    let mut reader = bitvue_hevc::BitReader::new(&nal.payload);
    reader.read_bit().ok()?;
    if nal.nal_type().is_irap() {
        reader.read_bit().ok()?;
    }
    u8::try_from(reader.read_ue().ok()?).ok()
}

/// The coded picture of frame `frame_index` of an indexed H.265 stream, read back from the file
/// with the parameter sets in effect for it; an error for any other stream or frame.
pub fn hevc_frame_picture(
    core: &Core,
    stream: StreamId,
    frame_index: usize,
) -> Result<HevcCodedPicture, String> {
    let (byte_cache, offset, size) = {
        let stream_state = core.get_stream(stream);
        let state = stream_state.read();
        let is_hevc = state
            .container
            .as_ref()
            .and_then(crate::adapter::CodecAdapter::of_indexed)
            == Some(crate::adapter::CodecAdapter::AnnexBHevc);
        if !is_hevc {
            return Err("Not an indexed H.265 stream".to_string());
        }
        let unit = state
            .units
            .as_ref()
            .and_then(|m| m.units.iter().find(|u| u.frame_index == Some(frame_index)))
            .ok_or_else(|| format!("No unit found for frame_index {frame_index}"))?;
        let byte_cache = state
            .byte_cache
            .clone()
            .ok_or_else(|| "No file open for this stream".to_string())?;
        (byte_cache, unit.offset as usize, unit.size)
    };
    let data = byte_cache
        .read_range(0, byte_cache.len() as usize)
        .map_err(|e| format!("Failed to read file: {e}"))?;
    coded_picture_input(data, offset, size)
}

/// The NAL units of `data[start..end]` whose header parses, offsets in `data`, with their
/// nal_unit_type as coded.
fn nal_units_in(data: &[u8], start: usize, end: usize) -> (Vec<NalUnit>, Vec<u8>) {
    find_nal_ranges(&data[start..end])
        .into_iter()
        .filter_map(|r| {
            let unit = unit_at(data, start + r.start, start + r.end)?;
            Some((unit, (data[start + r.start] >> 1) & 0x3F))
        })
        .unzip()
}

/// The NAL unit `data[start..end]`, `None` when its header does not parse.
fn unit_at(data: &[u8], start: usize, end: usize) -> Option<NalUnit> {
    let bytes = &data[start..end];
    let header = bitvue_hevc::parse_nal_header(bytes).ok()?;
    let raw_payload = bytes[2..].to_vec();
    Some(NalUnit {
        header,
        offset: start as u64,
        size: (end - start) as u64,
        payload: bitvue_hevc::remove_emulation_prevention_bytes(&raw_payload),
        raw_payload,
    })
}

fn coded_picture_input(
    data: &[u8],
    offset: usize,
    size: usize,
) -> Result<HevcCodedPicture, String> {
    let end = offset
        .checked_add(size)
        .filter(|&e| e <= data.len())
        .ok_or_else(|| "The frame's bytes are past the end of the file".to_string())?;
    let (access_unit, raw_types) = nal_units_in(data, offset, end);

    // The last VPS / SPS / PPS of layer 0 of each id before the access unit.
    let mut sets: BTreeMap<(u8, u32), NalUnit> = BTreeMap::new();
    for range in find_nal_ranges(&data[..offset]) {
        let bytes = &data[range.start..range.end];
        let Ok(header) = bitvue_hevc::parse_nal_header(bytes) else {
            continue;
        };
        let t = header.nal_unit_type;
        if header.nuh_layer_id != 0
            || !matches!(
                t,
                NalUnitType::VpsNut | NalUnitType::SpsNut | NalUnitType::PpsNut
            )
        {
            continue;
        }
        let Some(unit) = unit_at(data, range.start, range.end) else {
            continue;
        };
        let id =
            match t {
                NalUnitType::VpsNut => bitvue_hevc::vps::parse_vps(&unit.payload)
                    .map(|v| u32::from(v.vps_video_parameter_set_id)),
                NalUnitType::SpsNut => bitvue_hevc::parse_sps(&unit.payload)
                    .map(|s| u32::from(s.sps_seq_parameter_set_id)),
                _ => bitvue_hevc::parse_pps(&unit.payload)
                    .map(|p| u32::from(p.pps_pic_parameter_set_id)),
            };
        let Ok(id) = id else { continue };
        sets.insert((t as u8, id), unit);
    }
    Ok(HevcCodedPicture {
        access_unit,
        raw_types,
        parameter_sets: sets.into_values().collect(),
        offset: offset as u64,
        size,
    })
}
