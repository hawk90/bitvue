//! The H.266 Annex B adapter ([`crate::adapter::CodecAdapter::AnnexBVvc`]): one unit per coded
//! picture of layer 0, read with `bitvue_vvc`'s parameter set, picture header and slice header
//! parsing.
//!
//! | step | rule |
//! |---|---|
//! | NAL units | every NAL unit of the byte stream (B.2); a unit whose header does not parse (forbidden_zero_bit set, nuh_temporal_id_plus1 0, shorter than its 2-byte header) is reported and not read |
//! | layers | only nuh_layer_id 0 is indexed: units of layers above 0 stay inside the access unit bytes, are reported, and never make a frame |
//! | pictures | a layer-0 VCL NAL unit starts a picture when it is the first one, when it carries its own picture header (sh_picture_header_in_slice_header_flag, the first bit of the slice header, readable without parameter sets), or when an access unit delimiter or a picture header NAL unit of layer 0 came after the previous VCL NAL unit (7.4.2.4.4: one picture header per picture). A slice of a subpicture and address already in the picture (the picture header between them missing) also starts one, and is reported. Reserved VCL NAL unit types (4..=6, 11) are ignored, as a decoder does, and reported |
//! | access unit bytes | 7.4.2.4.3 / 7.4.2.4.4: an access unit starts at the first AUD, OPI, DCI, VPS, SPS, PPS, prefix APS, picture header, prefix SEI, RSV_NVCL_26 or UNSPEC_28 / 29 NAL unit (layer 0) after the last VCL NAL unit of the picture before, else at its first VCL NAL unit; it ends where the next starts (end of sequence / bitstream, suffix APS, suffix SEI and filler data stay with the picture before), so the units cover the stream from the first NAL unit on |
//! | frame type | `IDR` / `CRA` for an IRAP picture whose slices are all I slices; `GDR` for a GDR picture with ph_recovery_poc_cnt 0 (the picture is its own recovery point); else `B` when any slice is a B slice, `P` when any is a P slice, else `I` (a GDR picture with a later recovery point included: its picture type says GDR_NUT, and it is not a key frame); `?` when no slice header of the picture parsed |
//! | picture type | the nal_unit_type of the picture's first VCL NAL unit (`TRAIL_NUT`, `STSA_NUT`, `RADL_NUT`, `RASL_NUT`, `IDR_W_RADL`, `IDR_N_LP`, `CRA_NUT`, `GDR_NUT`) |
//! | references | `ref_frames` is empty for a picture of I slices only; unknown (`None`) for any other: reference picture lists are not built |
//! | POC | PicOrderCntVal (8.3.1) from the picture header: PicOrderCntMsb from ph_poc_msb_cycle_val, else 0 for an IRAP / GDR picture with NoOutputBeforeRecoveryFlag 1, else from prevTid0Pic (the last picture with TemporalId 0 and ph_non_ref_pic_flag 0 that is not RASL / RADL) |
//! | display order | POC order within each run from an IRAP / GDR picture with NoOutputBeforeRecoveryFlag 1 (an IDR, the first picture, an IRAP / GDR picture after an end of sequence NAL unit) to the next (C.5.2.2: such a picture outputs every earlier picture first); left out for every frame when one picture has no POC. Pictures a decoder does not output (RASL pictures of a CRA with NoOutputBeforeRecoveryFlag 1, the pictures of a GDR picture with NoOutputBeforeRecoveryFlag 1 before its recovery point, ph_pic_output_flag 0) keep their place by POC and are reported |
//! | frame rate | time_scale / num_units_in_tick of the SPS general_timing_hrd_parameters, times elemental_duration_in_tc_minus1 + 1 of the highest sub-layer when its picture rate is fixed within a CVS |
//! | temporal_id | TemporalId (nuh_temporal_id_plus1 - 1) of the picture's first VCL NAL unit |
//!
//! Nothing is dropped silently: slice headers that do not parse, pictures with none that does,
//! picture headers and parameter sets that do not parse, damaged NAL unit headers, units of
//! layers above 0, reserved / unspecified NAL unit types and bytes before the first start code
//! are reported as diagnostics.

use crate::adapter::IndexedStream;
use crate::diagnostics::{container_warning, frame_parse_diagnostic_at};
use bitvue_engine::annex_b::{find_nal_ranges, NalRange};
use bitvue_engine::{ContainerFormat, ContainerModel, Core, StreamId, UnitNode};
use bitvue_vvc::{
    DecodeOutcome, NalUnit, NalUnitType, ParameterSets, PictureHeader, SliceType, Sps,
};
use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

/// The NAL units of a byte stream, as the index reads them.
struct StreamUnits {
    /// The layer-0 units of a type that is read, in order, offsets in the file (start code
    /// left out, as `bitvue_vvc` has them).
    base: Vec<NalUnit>,
    /// The start code offset of each unit of `base`.
    start_codes: Vec<usize>,
    /// Units that are set aside, with the reason: (first byte, unit type or `None` for a
    /// damaged header, reason).
    set_aside: Vec<(usize, Option<u8>, SetAside)>,
}

/// Why a NAL unit is not read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum SetAside {
    /// forbidden_zero_bit is 1, nuh_temporal_id_plus1 is 0, or the unit is shorter than its
    /// header.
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
    /// The slice types of the slice headers that parsed.
    slice_types: Vec<SliceType>,
    /// The picture header in effect (its PH NAL unit's, or the first parsed slice's own).
    ph: Option<PictureHeader>,
    /// MaxPicOrderCntLsb of the SPS of the picture header's PPS.
    max_poc_lsb: Option<u32>,
    label: &'static str,
    nal_type: NalUnitType,
    temporal_id: u8,
    poc: Option<i32>,
    /// NoOutputBeforeRecoveryFlag of an IRAP / GDR picture (8.1.1).
    no_output_before_recovery: bool,
    /// Started because its slice repeats a subpicture / address of the picture before (its
    /// picture header is missing).
    repeated_slice: bool,
}

pub(crate) fn index(
    data: &[u8],
    stream: StreamId,
    cancel_flag: &std::sync::atomic::AtomicBool,
) -> Result<Option<IndexedStream>, String> {
    let ranges = find_nal_ranges(data);
    if ranges.is_empty() {
        return Err("No NAL unit found in the H.266 byte stream".to_string());
    }
    let units = read_units(data, &ranges);
    let mut diagnostics = Vec::new();
    stream_diagnostics(data, &ranges, &units, stream, &mut diagnostics);
    let walk = coded_pictures(&units, ranges[0].start_code, data.len(), cancel_flag);
    let Some(Walk {
        mut pictures,
        failed,
        sps_seen,
    }) = walk
    else {
        return Ok(None);
    };
    if pictures.is_empty() {
        return Err(
            "No coded picture of layer 0 in the H.266 byte stream (no VCL NAL unit that is read)"
                .to_string(),
        );
    }
    assign_pocs(&mut pictures);
    let display = display_order(&pictures);
    picture_diagnostics(&units, &pictures, &failed, stream, &mut diagnostics);

    let frames = pictures
        .iter()
        .enumerate()
        .map(|(frame_index, picture)| {
            frame_unit(stream, frame_index, picture, display[frame_index])
        })
        .collect();

    Ok(Some(IndexedStream {
        container: container_model(sps_seen.as_ref()),
        units: frames,
        diagnostics,
    }))
}

/// The NAL unit `bytes` (starting at `offset` in the file), `None` when its header does not
/// parse.
fn nal_unit(bytes: &[u8], offset: usize) -> Option<NalUnit> {
    let header = bitvue_vvc::parse_nal_header(bytes).ok()?;
    let raw_payload = bytes[2..].to_vec();
    Some(NalUnit {
        header,
        offset: offset as u64,
        size: bytes.len() as u64,
        payload: bitvue_vvc::remove_emulation_prevention_bytes(&raw_payload),
        raw_payload,
    })
}

/// Reads every NAL unit header; sets aside damaged units, units of layers above 0 and reserved
/// types (see the module table).
fn read_units(data: &[u8], ranges: &[NalRange]) -> StreamUnits {
    let mut units = StreamUnits {
        base: Vec::with_capacity(ranges.len()),
        start_codes: Vec::with_capacity(ranges.len()),
        set_aside: Vec::new(),
    };
    for range in ranges {
        let Some(nal) = nal_unit(&data[range.start..range.end], range.start) else {
            units.set_aside.push((range.start, None, SetAside::Damaged));
            continue;
        };
        let raw_type = nal.nal_type() as u8;
        let reason = if nal.header.nuh_layer_id != 0 {
            Some(SetAside::LayerAboveZero)
        } else if is_reserved_vcl(raw_type) {
            Some(SetAside::ReservedVcl)
        } else {
            None
        };
        if let Some(reason) = reason {
            units.set_aside.push((range.start, Some(raw_type), reason));
            continue;
        }
        if raw_type >= 26 {
            units
                .set_aside
                .push((range.start, Some(raw_type), SetAside::ReservedNonVcl));
        }
        units.base.push(nal);
        units.start_codes.push(range.start_code);
    }
    units
}

/// RSV_VCL_4..6, RSV_IRAP_11 (Table 5).
fn is_reserved_vcl(raw_type: u8) -> bool {
    matches!(raw_type, 4..=6 | 11)
}

/// sh_picture_header_in_slice_header_flag: the first bit of the slice header (7.3.7.1).
pub(crate) fn picture_header_in_slice(nal: &NalUnit) -> bool {
    nal.payload.first().is_some_and(|b| b & 0x80 != 0)
}

/// A nal_unit_type that starts an access unit / picture unit (7.4.2.4.3, 7.4.2.4.4) when it
/// comes after the last VCL NAL unit of a picture: OPI, DCI, VPS, SPS, PPS, prefix APS, PH,
/// AUD, prefix SEI, RSV_NVCL_26, UNSPEC_28..29.
fn starts_access_unit(t: NalUnitType) -> bool {
    matches!(t as u8, 12..=17 | 19 | 20 | 23 | 26 | 28 | 29)
}

/// What [`coded_pictures`] found.
struct Walk {
    pictures: Vec<CodedPicture>,
    /// Units of `base` that did not parse, with the error: slice headers, picture headers,
    /// parameter sets.
    failed: BTreeMap<usize, String>,
    /// The SPS of the first picture whose slices parsed, else the first SPS that parsed.
    sps_seen: Option<Sps>,
}

/// The pictures of layer 0 with their access unit spans and what the index says about each;
/// `None` when cancelled.
fn coded_pictures(
    units: &StreamUnits,
    first_byte: usize,
    data_len: usize,
    cancel_flag: &std::sync::atomic::AtomicBool,
) -> Option<Walk> {
    let nals = &units.base;
    let mut ps = ParameterSets::default();
    let mut ph: Option<PictureHeader> = None;
    let mut failed = BTreeMap::new();
    let mut first_sps: Option<Sps> = None;
    let mut picture_sps: Option<Sps> = None;
    // A PH NAL unit or an AUD since the last VCL NAL unit.
    let mut boundary = false;
    // (curr_subpic_idx, sh_slice_address) of the slices of the current picture.
    let mut addresses: HashSet<(usize, u32)> = HashSet::new();
    let mut pictures: Vec<CodedPicture> = Vec::new();
    for (i, nal) in nals.iter().enumerate() {
        if i % 256 == 0 && cancel_flag.load(std::sync::atomic::Ordering::SeqCst) {
            return None;
        }
        let t = nal.nal_type();
        match t {
            NalUnitType::SpsNut => match bitvue_vvc::parse_sps(&nal.payload) {
                Ok(sps) => {
                    first_sps.get_or_insert_with(|| sps.clone());
                    ps.sps.insert(sps.sps_seq_parameter_set_id, sps);
                }
                Err(e) => {
                    failed.insert(i, e.to_string());
                }
            },
            NalUnitType::PpsNut => match bitvue_vvc::parse_pps(&nal.payload) {
                Ok(pps) => {
                    ps.pps.insert(pps.pps_pic_parameter_set_id, pps);
                }
                Err(e) => {
                    failed.insert(i, e.to_string());
                }
            },
            NalUnitType::PrefixApsNut | NalUnitType::SuffixApsNut => {
                match bitvue_vvc::aps::parse_alf_aps(&nal.payload) {
                    Ok(Some(aps)) => {
                        ps.alf_aps.insert(aps.aps_adaptation_parameter_set_id, aps);
                    }
                    Ok(None) => {}
                    Err(e) => {
                        failed.insert(i, e.to_string());
                    }
                }
            }
            NalUnitType::PhNut => {
                boundary = true;
                ph = match bitvue_vvc::parse_picture_header(&nal.payload, &ps) {
                    Ok(h) => Some(h),
                    Err(e) => {
                        failed.insert(i, e.to_string());
                        None
                    }
                };
            }
            NalUnitType::AudNut => boundary = true,
            _ => {}
        }
        if !t.is_vcl() {
            continue;
        }
        let in_slice = picture_header_in_slice(nal);
        let parsed = bitvue_vvc::parse_slice_header(
            &nal.payload,
            t,
            if in_slice { None } else { ph.as_ref() },
            &ps,
        );
        let address = parsed
            .as_ref()
            .ok()
            .map(|h| (h.curr_subpic_idx, h.sh_slice_address));
        let repeated = !boundary && !in_slice && address.is_some_and(|a| addresses.contains(&a));
        if pictures.is_empty() || in_slice || boundary || repeated {
            addresses.clear();
            pictures.push(CodedPicture {
                vcl: Vec::new(),
                start: 0,
                end: data_len,
                slice_types: Vec::new(),
                ph: if in_slice { None } else { ph.clone() },
                max_poc_lsb: None,
                label: "?",
                nal_type: t,
                temporal_id: nal.header.temporal_id(),
                poc: None,
                no_output_before_recovery: false,
                repeated_slice: repeated,
            });
        }
        boundary = false;
        let picture = pictures.last_mut().expect("pushed above");
        picture.vcl.push(i);
        match parsed {
            Ok(header) => {
                if let Some(a) = address {
                    addresses.insert(a);
                }
                picture.slice_types.push(header.sh_slice_type);
                let effective = header.picture_header(ph.as_ref());
                if picture.ph.is_none() {
                    picture.ph = effective.cloned();
                }
                if picture.max_poc_lsb.is_none() {
                    if let Some(sps) = effective
                        .and_then(|h| ps.active(h.ph_pic_parameter_set_id).ok())
                        .map(|(sps, _)| sps)
                    {
                        picture.max_poc_lsb = Some(sps.max_poc_lsb());
                        picture_sps.get_or_insert_with(|| sps.clone());
                    }
                }
            }
            Err(e) => {
                failed.insert(i, e.to_string());
            }
        }
    }

    // Access unit starts: see the module table.
    let mut starts = Vec::with_capacity(pictures.len());
    for (k, picture) in pictures.iter().enumerate() {
        let first_vcl = picture.vcl[0];
        let start = if k == 0 {
            first_byte
        } else {
            let after_previous = *pictures[k - 1].vcl.last().expect("never empty") + 1;
            (after_previous..first_vcl)
                .find(|&i| starts_access_unit(nals[i].nal_type()))
                .map_or(units.start_codes[first_vcl], |i| units.start_codes[i])
        };
        starts.push(start);
    }
    for (k, picture) in pictures.iter_mut().enumerate() {
        picture.start = starts[k];
        picture.end = starts.get(k + 1).copied().unwrap_or(data_len);
        picture.label = picture_label(picture.nal_type, picture.ph.as_ref(), &picture.slice_types);
    }
    // NoOutputBeforeRecoveryFlag (8.1.1): an IDR, the first picture, a picture after an end of
    // sequence NAL unit (of an IRAP or GDR picture).
    let mut after_eos = false;
    let mut k = 0;
    for (i, nal) in nals.iter().enumerate() {
        if nal.nal_type() == NalUnitType::EosNut {
            after_eos = true;
        }
        if pictures.get(k).is_some_and(|p| p.vcl[0] == i) {
            let p = &mut pictures[k];
            let recovery_start = p.nal_type.is_irap() || p.nal_type.is_gdr();
            p.no_output_before_recovery =
                recovery_start && (p.nal_type.is_idr() || k == 0 || after_eos);
            after_eos = false;
            k += 1;
        }
    }
    Some(Walk {
        pictures,
        failed,
        sps_seen: picture_sps.or(first_sps),
    })
}

/// The frame type shown for a picture: see the module table.
pub(crate) fn picture_label(
    nal_type: NalUnitType,
    ph: Option<&PictureHeader>,
    slices: &[SliceType],
) -> &'static str {
    if slices.is_empty() {
        return "?";
    }
    let has = |t: SliceType| slices.contains(&t);
    if nal_type.is_irap() && !has(SliceType::B) && !has(SliceType::P) {
        if nal_type.is_idr() {
            "IDR"
        } else {
            "CRA"
        }
    } else if nal_type.is_gdr() && ph.is_some_and(|h| h.ph_recovery_poc_cnt == 0) {
        "GDR"
    } else if has(SliceType::B) {
        "B"
    } else if has(SliceType::P) {
        "P"
    } else {
        "I"
    }
}

/// PicOrderCntVal of every picture (8.3.1), `None` for a picture without a picture header or
/// SPS.
fn assign_pocs(pictures: &mut [CodedPicture]) {
    // PicOrderCntVal of prevTid0Pic.
    let mut prev_tid0: Option<i32> = None;
    for p in pictures.iter_mut() {
        let (Some(ph), Some(max)) = (p.ph.as_ref(), p.max_poc_lsb) else {
            continue;
        };
        let poc = picture_order_count(
            ph,
            max,
            p.no_output_before_recovery && (p.nal_type.is_irap() || p.nal_type.is_gdr()),
            prev_tid0,
        );
        p.poc = Some(poc);
        if p.temporal_id == 0 && !ph.ph_non_ref_pic_flag && !p.nal_type.is_leading() {
            prev_tid0 = Some(poc);
        }
    }
}

/// PicOrderCntVal (8.3.1) of a picture with picture header `ph`, MaxPicOrderCntLsb `max`;
/// `clvss`: an IRAP or GDR picture with NoOutputBeforeRecoveryFlag 1; `prev_tid0`: the POC of
/// prevTid0Pic.
pub(crate) fn picture_order_count(
    ph: &PictureHeader,
    max: u32,
    clvss: bool,
    prev_tid0: Option<i32>,
) -> i32 {
    let max = i64::from(max.max(1));
    let lsb = i64::from(ph.ph_pic_order_cnt_lsb);
    let msb = if ph.ph_poc_msb_cycle_present_flag {
        i64::from(ph.ph_poc_msb_cycle_val) * max
    } else if clvss {
        0
    } else {
        let prev = i64::from(prev_tid0.unwrap_or(0));
        let prev_lsb = prev.rem_euclid(max);
        let prev_msb = prev - prev_lsb;
        if lsb < prev_lsb && prev_lsb - lsb >= max / 2 {
            prev_msb + max
        } else if lsb > prev_lsb && lsb - prev_lsb > max / 2 {
            prev_msb - max
        } else {
            prev_msb
        }
    };
    (msb + lsb).clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

/// Each picture's position in display order (see the module table), or `None` for all of them.
fn display_order(pictures: &[CodedPicture]) -> Vec<Option<usize>> {
    let mut keys = Vec::with_capacity(pictures.len());
    let mut period = 0usize;
    for (index, picture) in pictures.iter().enumerate() {
        if index > 0 && picture.no_output_before_recovery {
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
    if !picture.slice_types.is_empty() && picture.slice_types.iter().all(|t| *t == SliceType::I) {
        unit.ref_frames = Some(Vec::new());
    }
    let recovery = match (&picture.ph, picture.nal_type.is_gdr()) {
        (Some(ph), true) => format!(", recovery_poc_cnt {}", ph.ph_recovery_poc_cnt),
        _ => String::new(),
    };
    unit.display_name = Arc::from(format!(
        "Frame {frame_index} @ 0x{:08X} ({size} bytes, {}{recovery})",
        picture.start,
        picture.nal_type.name()
    ));
    unit
}

fn container_model(sps: Option<&Sps>) -> ContainerModel {
    // Timing (7.4.6.1, C.1): a picture lasts ClockTick = num_units_in_tick / time_scale, times
    // elemental_duration_in_tc_minus1 + 1 when the highest sub-layer's rate is fixed in a CVS
    // (FFmpeg's reading as well).
    let rate = sps
        .filter(|s| s.sps_timing_hrd_params_present_flag)
        .and_then(|s| {
            let t = s.general_timing_hrd_parameters.as_ref()?;
            let elemental = s
                .ols_timing_hrd_parameters
                .iter()
                .max_by_key(|l| l.sublayer)
                .filter(|l| l.fixed_pic_rate_within_cvs_flag)
                .map_or(1, |l| u64::from(l.elemental_duration_in_tc_minus1) + 1);
            let den = u64::from(t.num_units_in_tick).checked_mul(elemental)?;
            let den = u32::try_from(den).ok()?;
            (t.time_scale > 0 && den > 0).then_some((t.time_scale, den))
        });
    ContainerModel {
        format: ContainerFormat::Raw,
        codec: "vvc".to_string(),
        track_count: 1,
        duration_ms: None,
        bitrate_bps: None,
        width: sps.map(|s| s.display_width()),
        height: sps.map(|s| s.display_height()),
        bit_depth: sps.map(|s| s.bit_depth()),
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
                "{count} NAL unit(s) whose header does not parse (forbidden_zero_bit set, \
                 nuh_temporal_id_plus1 0, or shorter than the 2-byte header) are inside the \
                 access units but are not read"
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

/// Diagnostics per picture: units that did not parse, pictures with no slice header that
/// parses, pictures started by a repeated slice, pictures a decoder does not output.
fn picture_diagnostics(
    units: &StreamUnits,
    pictures: &[CodedPicture],
    failed: &BTreeMap<usize, String>,
    stream: StreamId,
    diagnostics: &mut Vec<bitvue_engine::Event>,
) {
    let nals = &units.base;
    // Parameter sets and picture headers that did not parse, attributed to the picture whose
    // access unit holds them (or none before the first picture).
    let frame_of = |offset: usize| pictures.iter().rposition(|p| p.start <= offset);
    for (&i, error) in failed {
        let nal = &nals[i];
        if nal.is_vcl() {
            continue;
        }
        let at = units.start_codes[i];
        let message = format!(
            "The {} NAL unit at byte {} did not parse: {error}",
            nal.nal_type().name(),
            nal.offset
        );
        diagnostics.push(match frame_of(at) {
            Some(frame) => frame_parse_diagnostic_at(stream, frame, at as u64, message),
            None => container_warning(stream, at as u64, message),
        });
    }

    // The IRAP / GDR picture the later pictures belong to: its NoOutputBeforeRecoveryFlag, and
    // for a GDR picture the POC of its recovery point.
    let mut recovery: Option<(bool, Option<i32>)> = None;
    for (frame_index, picture) in pictures.iter().enumerate() {
        let at = picture.start as u64;
        if picture.slice_types.is_empty() {
            diagnostics.push(frame_parse_diagnostic_at(
                stream,
                frame_index,
                at,
                "No slice header of this picture parsed (its picture header, PPS or SPS is \
                 missing or does not parse, or the headers are damaged): its type, POC and \
                 display order are unknown"
                    .to_string(),
            ));
        }
        for &i in &picture.vcl {
            if let (Some(error), false) = (failed.get(&i), picture.slice_types.is_empty()) {
                diagnostics.push(frame_parse_diagnostic_at(
                    stream,
                    frame_index,
                    units.start_codes[i] as u64,
                    format!(
                        "The slice header of the {} NAL unit at byte {} did not parse ({error}); \
                         the picture's type and POC come from its other slices",
                        nals[i].nal_type().name(),
                        nals[i].offset
                    ),
                ));
            }
        }
        if picture.repeated_slice {
            diagnostics.push(frame_parse_diagnostic_at(
                stream,
                frame_index,
                at,
                "This picture starts with a slice of a subpicture and address the picture \
                 before already has, with no picture header or access unit delimiter between \
                 them: it is listed as a new picture whose picture header is missing"
                    .to_string(),
            ));
        }

        if picture.nal_type.is_irap() || picture.nal_type.is_gdr() {
            let point = picture
                .nal_type
                .is_gdr()
                .then(|| {
                    let count = picture.ph.as_ref()?.ph_recovery_poc_cnt;
                    picture.poc?.checked_add(i32::try_from(count).ok()?)
                })
                .flatten();
            recovery = Some((picture.no_output_before_recovery, point));
        }
        // 8.1.2: PictureOutputFlag 0 for a RASL picture of an IRAP picture with
        // NoOutputBeforeRecoveryFlag 1, for a GDR picture with NoOutputBeforeRecoveryFlag 1 and
        // the pictures before its recovery point (the recovery point picture is output), else
        // ph_pic_output_flag.
        let before_recovery_point = |point: i32| match picture.poc {
            Some(poc) => poc < point || (picture.nal_type.is_gdr() && poc != point),
            None => false,
        };
        let not_output = match recovery {
            Some((true, None)) if picture.nal_type.is_rasl() => Some(
                "RASL picture of a CRA picture with NoOutputBeforeRecoveryFlag 1 (the stream \
                 starts at it, or it follows an end of sequence)",
            ),
            Some((true, Some(point))) if before_recovery_point(point) => Some(
                "picture of a GDR picture with NoOutputBeforeRecoveryFlag 1 before its \
                 recovery point",
            ),
            _ if picture.ph.as_ref().is_some_and(|h| !h.ph_pic_output_flag) => {
                Some("picture with ph_pic_output_flag 0")
            }
            _ => None,
        };
        if let Some(what) = not_output {
            diagnostics.push(frame_parse_diagnostic_at(
                stream,
                frame_index,
                at,
                format!(
                    "{what}: a decoder does not output it (8.1.2); it is listed for analysis \
                     and keeps its place in display order by POC"
                ),
            ));
        }
    }
}

// ── Per-frame input for the syntax tree and the overlays ──────────────────────────────────────

/// One coded picture of layer 0, ready for `bitvue_vvc`'s CTU walk.
#[derive(Debug, Clone)]
pub struct VvcCodedPicture {
    /// The NAL units of the picture's access unit (every layer), offsets in the file (start
    /// codes left out); units whose header does not parse are not in it.
    pub access_unit: Vec<NalUnit>,
    /// nuh_reserved_zero_bit of each unit of `access_unit` (the NAL unit header parser does
    /// not keep it).
    pub reserved_zero_bits: Vec<bool>,
    /// The SPS, PPS and APS of layer 0 in effect before the access unit (the last of each type
    /// and id earlier in the stream), offsets in the file. Parameter sets inside the access unit
    /// are in `access_unit`.
    pub parameter_sets: Vec<NalUnit>,
    /// Byte span of the access unit in the file.
    pub offset: u64,
    pub size: usize,
}

impl VvcCodedPicture {
    /// What the CTU walk reads: `parameter_sets`, then the layer-0 units of `access_unit` that
    /// are not of a reserved VCL type.
    pub fn walk_units(&self) -> Vec<NalUnit> {
        self.parameter_sets
            .iter()
            .chain(self.access_unit.iter().filter(|n| is_walked(n)))
            .cloned()
            .collect()
    }

    /// VCL NAL units of the access unit the walk does not read (layers above 0, reserved
    /// types).
    pub fn vcl_not_walked(&self) -> usize {
        self.access_unit
            .iter()
            .filter(|n| n.is_vcl() && !is_walked(n))
            .count()
    }

    /// The walk's outcome for the whole access unit: not verified when it holds VCL NAL units
    /// the walk does not read (only the base layer is analysed).
    pub fn access_unit_outcome(&self, walked: DecodeOutcome) -> DecodeOutcome {
        DecodeOutcome {
            end_conformant: walked.end_conformant && self.vcl_not_walked() == 0,
            ..walked
        }
    }
}

fn is_walked(nal: &NalUnit) -> bool {
    nal.header.nuh_layer_id == 0 && !is_reserved_vcl(nal.nal_type() as u8)
}

/// The coded picture of frame `frame_index` of an indexed H.266 stream, read back from the file
/// with the parameter sets in effect for it; an error for any other stream or frame.
pub fn vvc_frame_picture(
    core: &Core,
    stream: StreamId,
    frame_index: usize,
) -> Result<VvcCodedPicture, String> {
    let (byte_cache, offset, size) = {
        let stream_state = core.get_stream(stream);
        let state = stream_state.read();
        let is_vvc = state
            .container
            .as_ref()
            .and_then(crate::adapter::CodecAdapter::of_indexed)
            == Some(crate::adapter::CodecAdapter::AnnexBVvc);
        if !is_vvc {
            return Err("Not an indexed H.266 stream".to_string());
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

fn coded_picture_input(data: &[u8], offset: usize, size: usize) -> Result<VvcCodedPicture, String> {
    let end = offset
        .checked_add(size)
        .filter(|&e| e <= data.len())
        .ok_or_else(|| "The frame's bytes are past the end of the file".to_string())?;
    let (access_unit, reserved_zero_bits): (Vec<NalUnit>, Vec<bool>) =
        find_nal_ranges(&data[offset..end])
            .into_iter()
            .filter_map(|r| {
                let bytes = &data[offset + r.start..offset + r.end];
                Some((nal_unit(bytes, offset + r.start)?, bytes[0] & 0x40 != 0))
            })
            .unzip();

    // The last SPS / PPS / APS of layer 0 of each type and id before the access unit (an APS
    // id is per aps_params_type, 7.4.3.6).
    let mut sets: BTreeMap<(u8, u32), NalUnit> = BTreeMap::new();
    for range in find_nal_ranges(&data[..offset]) {
        let bytes = &data[range.start..range.end];
        let Ok(header) = bitvue_vvc::parse_nal_header(bytes) else {
            continue;
        };
        let t = header.nal_unit_type;
        if header.nuh_layer_id != 0
            || !matches!(
                t,
                NalUnitType::SpsNut
                    | NalUnitType::PpsNut
                    | NalUnitType::PrefixApsNut
                    | NalUnitType::SuffixApsNut
            )
        {
            continue;
        }
        let Some(unit) = nal_unit(bytes, range.start) else {
            continue;
        };
        let key = match t {
            NalUnitType::SpsNut => bitvue_vvc::parse_sps(&unit.payload)
                .map(|s| (15, u32::from(s.sps_seq_parameter_set_id)))
                .ok(),
            NalUnitType::PpsNut => bitvue_vvc::parse_pps(&unit.payload)
                .map(|p| (16, u32::from(p.pps_pic_parameter_set_id)))
                .ok(),
            // aps_params_type(3) aps_adaptation_parameter_set_id(5): the first byte
            _ => unit.payload.first().map(|&b| (17, u32::from(b))),
        };
        let Some(key) = key else { continue };
        sets.insert(key, unit);
    }
    // In stream order, so a later SPS / PPS of an id still replaces an earlier one when the
    // walk reads them.
    let mut parameter_sets: Vec<NalUnit> = sets.into_values().collect();
    parameter_sets.sort_by_key(|n| n.offset);
    Ok(VvcCodedPicture {
        access_unit,
        reserved_zero_bits,
        parameter_sets,
        offset: offset as u64,
        size,
    })
}
