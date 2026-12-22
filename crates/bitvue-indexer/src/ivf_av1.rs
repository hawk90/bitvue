//! The IVF/AV1 walk behind [`crate::index_stream`]: one unit per IVF packet, typed by the frame
//! the packet shows, with the frames it references.

use crate::diagnostics::{container_warning, diagnostic_event, frame_parse_diagnostic};
use bitvue_av1_codec::frame_header::parse_frame_header_basic;
use bitvue_av1_codec::ivf::parse_ivf_packets;
use bitvue_av1_codec::sequence::SequenceHeader;
use bitvue_av1_codec::{
    shown_header, HeaderEvent, PacketHeaders, PictureId, PictureTracker, RefSlotTypes,
};
use bitvue_engine::{StreamId, UnitNode};
use std::sync::Arc;

/// Finds the Frame/FrameHeader OBU within one IVF chunk's OBU-container bytes. An IVF chunk is
/// NOT one OBU -- it's typically a Temporal Delimiter (a tiny, mostly-empty OBU) followed by the
/// actual Frame/FrameHeader OBU. A real bug (found via a visual screenshot check, not caught by
/// any unit test until one was added afterward) came from an earlier version of this crate
/// treating the first OBU in each chunk as the frame header directly -- every single frame in a
/// 250-frame fixture silently came back as frame_type "I", because `parse_frame_header_basic` was
/// parsing the Temporal Delimiter's leftover bytes as if they were frame-header syntax. Returns
/// `None` if no Frame/FrameHeader OBU is found (malformed chunk, or every OBU fails to parse).
pub(crate) fn find_frame_obu(chunk_data: &[u8]) -> Option<bitvue_av1_codec::obu::ObuWithOffset> {
    let mut iter = bitvue_av1_codec::obu::ObuIterator::new(chunk_data);
    while let Some(result) = iter.next_obu_with_offset() {
        let Ok(found) = result else { continue };
        match found.obu.header.obu_type {
            bitvue_av1_codec::obu::ObuType::Frame | bitvue_av1_codec::obu::ObuType::FrameHeader => {
                return Some(found)
            }
            _ => continue,
        }
    }
    None
}

/// The IVF/AV1 adapter's indexing ([`crate::adapter::CodecAdapter::IvfAv1`]): the walk below
/// and the container model of the IVF header.
pub(crate) fn index(
    data: &[u8],
    stream: StreamId,
    cancel_flag: &std::sync::atomic::AtomicBool,
) -> Result<Option<crate::adapter::IndexedStream>, String> {
    let (ivf_header, units, diagnostics) = match index_ivf_av1(data, stream, cancel_flag) {
        Ok(Some(result)) => result,
        Ok(None) => return Ok(None),
        Err(e) => return Err(format!("Failed to parse IVF stream: {e}")),
    };
    Ok(Some(crate::adapter::IndexedStream {
        container: container_model(&ivf_header),
        units,
        diagnostics,
    }))
}

/// The container model of an IVF file.
fn container_model(ivf_header: &bitvue_av1_codec::ivf::IvfHeader) -> bitvue_engine::ContainerModel {
    let rate_known = ivf_header.framerate_den > 0 && ivf_header.framerate_num > 0;
    bitvue_engine::ContainerModel {
        format: bitvue_engine::ContainerFormat::Ivf,
        codec: "av1".to_string(),
        track_count: 1,
        duration_ms: None,
        bitrate_bps: None,
        width: Some(ivf_header.width as u32),
        height: Some(ivf_header.height as u32),
        bit_depth: None,
        // `IvfHeader`'s two fields are named after the IVF timebase (`framerate_den` = the "rate"
        // at byte 16, `framerate_num` = the "scale" at byte 20), so fps = framerate_den /
        // framerate_num -- same reading as `bitvue-cli`'s `info`/`bd_rate`.
        frame_rate_num: rate_known.then_some(ivf_header.framerate_den),
        frame_rate_den: rate_known.then_some(ivf_header.framerate_num),
    }
}

/// Real IVF/AV1 parsing: walks IVF chunks via `bitvue_av1_codec::ivf::parse_ivf_packets`, then
/// parses each frame's real Frame/FrameHeader OBU (found via [`find_frame_obu`], not assumed to
/// be the first OBU in the chunk) for frame-type/QP/ref-frame metadata. Modeled on
/// `bitvue-mcp`'s `parse_ivf_file` (proven working there) for the container-level walk, adapted
/// to operate on an in-memory slice (via `ByteCache`) instead of re-reading the file, and to
/// compute byte offsets manually since `parse_ivf_packets` doesn't expose them.
/// Returns `Ok(None)` if `cancel_flag` was set before the per-frame loop finished -- checked once
/// per frame, which is coarse enough to not matter perf-wise on the common case (a stream that
/// finishes) while still bailing out promptly on a long stream that gets cancelled.
/// `(header, units, per-frame diagnostics)`.
pub(crate) type IndexIvfAv1Result = (
    bitvue_av1_codec::ivf::IvfHeader,
    Vec<UnitNode>,
    Vec<bitvue_engine::Event>,
);

pub(crate) fn index_ivf_av1(
    data: &[u8],
    stream: StreamId,
    cancel_flag: &std::sync::atomic::AtomicBool,
) -> Result<Option<IndexIvfAv1Result>, bitvue_engine::error::BitvueError> {
    let bitvue_av1_codec::ivf::IvfPackets {
        header,
        frames,
        truncation,
    } = parse_ivf_packets(data)?;

    let mut diagnostics = Vec::new();
    // A packet cut short or a garbage packet size: the packets before it are indexed, the cut is
    // reported where it is (#928).
    if let Some(cut) = truncation {
        diagnostics.push(container_warning(
            stream,
            cut.offset() as u64,
            cut.to_string(),
        ));
    }
    // Real, previously-silent gap: the fourcc is parsed but was never checked against what this
    // function actually parses (AV1 OBUs) -- an IVF file with any other fourcc (VP9, etc.) would
    // silently mis-parse every frame as AV1 with no indication why. Doesn't abort (this function
    // still attempts the parse, same as before -- adding real non-AV1 codec support here is a
    // separate, much larger scope), just makes the resulting garbage/partial data explicable.
    if bitvue_engine::Codec::from_ivf_fourcc(&header.fourcc) != Some(bitvue_engine::Codec::Av1) {
        let fourcc_str = String::from_utf8_lossy(&header.fourcc);
        diagnostics.push(diagnostic_event(
            stream,
            format!(
                "IVF fourcc is \"{fourcc_str}\", not \"AV01\" -- only AV1 is currently \
                 supported, frame parsing below is likely to fail or produce incorrect results"
            ),
        ));
    }

    let mut units = Vec::with_capacity(frames.len());
    let mut offset = header.header_size as u64;
    let mut headers = FrameHeaders::new(
        bitvue_av1_codec::overlay_extraction::find_sequence_header(&frames).map(|(_, seq)| seq),
    );
    // The pictures each unit's shown frame references; translated into frames once every packet
    // is read (a picture is the frame that *shows* it, which can come later, #953).
    let mut ref_pictures = Vec::with_capacity(frames.len());

    for (frame_index, frame) in frames.iter().enumerate() {
        if cancel_flag.load(std::sync::atomic::Ordering::SeqCst) {
            return Ok(None);
        }
        let chunk_size = 12u64 + frame.size as u64;
        let frame_start = offset;

        // `parse` advances the DPB slots past every frame the packet codes, taking the shown
        // frame's `ref_frame_idx` from the slots as they stood BEFORE that frame was decoded (spec
        // 7.20's reference frame update process happens only after the current frame is done).
        let parsed = headers.parse(stream, frame_index, &frame.data, &mut diagnostics);
        let unit = frame_unit(stream, frame_index, frame, frame_start, chunk_size, &parsed);

        units.push(unit);
        ref_pictures.push(parsed.ref_pictures);
        offset += chunk_size;
    }

    // Only the full parser's slot translation is reported (a specific-looking wrong frame index
    // is worse than none). A reference to a picture shown as this same frame (an overlay frame's
    // hidden ALTREF, a hidden frame re-coded at its own order hint) is not another frame.
    let display = headers.pictures.display_frames();
    for (frame_index, (unit, pictures)) in units.iter_mut().zip(ref_pictures).enumerate() {
        unit.ref_frames = pictures.map(|pictures| {
            pictures
                .into_iter()
                .map(|p| display.frame_of(p))
                .filter(|&f| f != frame_index)
                .collect()
        });
    }

    Ok(Some((header, units, diagnostics)))
}

/// What one packet's header parse produced: what the unit reports about the picture the packet
/// shows.
struct ParsedFrame {
    /// The picture's frame type; `None` when no header could be read.
    frame_type: Option<bitvue_engine::FrameType>,
    /// `base_q_idx` of the shown frame; only the full parser's value is trusted (#444).
    qp_avg: Option<u8>,
    /// The pictures the shown frame references, LAST..ALTREF, leaving out empty slots; only from
    /// the full parser's slot numbers.
    ref_pictures: Option<Vec<PictureId>>,
}

impl ParsedFrame {
    fn unknown() -> Self {
        Self {
            frame_type: None,
            qp_avg: None,
            ref_pictures: None,
        }
    }
}

/// Parses frame headers across a stream: the full parser while its cross-frame reference state
/// can be trusted, the approximate one otherwise.
///
/// A packet is not one frame (see [`PacketHeaders`]): it can hold hidden frames before the shown
/// one, or only repeat an earlier frame (`show_existing_frame`). Every frame header of a packet is
/// read in order so the reference state and the slot trackers stay right, and the unit reports the
/// frame the packet *shows*.
///
/// `ref_frame_idx` (spec 5.9.2, `u(3)`) is a DPB *slot* number (0-7), NOT a frame index. Getting a
/// correct slot number in the first place needs the real spec-accurate `parse_frame_header_full`
/// (already used by 5 sidecar command modules for exactly this reason) -- `parse_frame_header_basic`
/// reads the same `u(3)` bits, but at a bit position that's only reliable when every field before
/// it in the header was read exactly right; that parser's own module doc documents several fields
/// it deliberately skips/approximates upstream of `ref_frame_idx`, so its raw slot values aren't
/// safe to translate.
struct FrameHeaders {
    packets: PacketHeaders,
    /// The picture each DPB slot holds and the picture each packet shows (#953).
    pictures: PictureTracker,
    /// The frame type each reference slot holds, so a `show_existing_frame` packet can say what
    /// type of picture it shows.
    slot_types: RefSlotTypes,
    /// Once a full-header parse fails mid-stream, the reference state (and the slot trackers
    /// beside it) can't be trusted for any later frame either (we'd be guessing at a refresh that
    /// may not really have happened) -- rather than silently keep emitting increasingly-suspect
    /// translations, stop for the rest of the stream. frame_type keeps working either way (from
    /// the approximate parser).
    reliable: bool,
}

impl FrameHeaders {
    fn new(seq_header: Option<SequenceHeader>) -> Self {
        Self {
            packets: PacketHeaders::new(),
            pictures: PictureTracker::new(seq_header.as_ref().is_some_and(|s| s.enable_order_hint)),
            slot_types: RefSlotTypes::default(),
            // The full parser needs the sequence header.
            reliable: seq_header.is_some(),
        }
    }

    /// Parses the frame headers found in `chunk` and pushes a diagnostic for every way that went
    /// wrong (no frame OBU, no parser could read it, the full parser failed so references are
    /// dropped from here on). The DPB slots are advanced past every frame the packet codes.
    fn parse(
        &mut self,
        stream: StreamId,
        frame_index: usize,
        chunk: &[u8],
        diagnostics: &mut Vec<bitvue_engine::Event>,
    ) -> ParsedFrame {
        let read = if self.reliable {
            self.packets.read(chunk)
        } else {
            None
        };
        if let Some(headers) = &read {
            if headers.is_empty() {
                diagnostics.push(frame_parse_diagnostic(
                    stream,
                    frame_index,
                    "No frame OBU found in this IVF chunk".to_string(),
                ));
            }
            return self.report(headers);
        }

        // The full parser could not be used for this packet: the approximate one still types the
        // frame (but its slot numbers, QP and so on are not trusted).
        self.pictures.lose_packet();
        self.slot_types.forget();
        let found_obu = find_frame_obu(chunk);
        let header = found_obu
            .as_ref()
            .and_then(|found| parse_frame_header_basic(&found.obu.payload).ok());

        // Real, previously-silent per-frame signal: both steps already fail gracefully (frame
        // just gets frame_type "?", no ref_frames/qp_avg below) -- this makes that visible
        // instead of thrown away, without changing the existing fallback behavior at all.
        if found_obu.is_none() {
            diagnostics.push(frame_parse_diagnostic(
                stream,
                frame_index,
                "No frame OBU found in this IVF chunk".to_string(),
            ));
        } else if header.is_none() {
            diagnostics.push(frame_parse_diagnostic(
                stream,
                frame_index,
                "Failed to parse this frame's AV1 frame header".to_string(),
            ));
        }
        if self.reliable && found_obu.is_some() {
            // The real parser was attempted (a sequence header exists and no earlier frame broke
            // tracking yet) but failed on *this* packet -- the trackers can no longer be trusted
            // for anything after it.
            diagnostics.push(frame_parse_diagnostic(
                stream,
                frame_index,
                "Real AV1 frame-header parse failed; reference-frame indices for this and all \
                 later frames in this stream will be omitted rather than guessed"
                    .to_string(),
            ));
        }
        self.reliable = false;

        ParsedFrame {
            frame_type: header.map(|fh| fh.frame_type),
            qp_avg: None,
            ref_pictures: None,
        }
    }

    /// What a packet whose frame headers all read shows, advancing the DPB slots and the type
    /// tracker past it.
    fn report(&mut self, headers: &[bitvue_av1_codec::FrameHeader]) -> ParsedFrame {
        // The references of the shown frame come from the slots as they stood when *it* was
        // decoded, i.e. after the hidden frames before it in this packet refreshed theirs.
        let ref_pictures = self
            .pictures
            .packet(headers)
            .map(|refs| refs.pictures.into_iter().flatten().collect());
        if headers.is_empty() {
            return ParsedFrame::unknown();
        }
        let shown = shown_header(headers);

        // The picture's type: for a repeated frame (`show_existing_frame`) the header carries
        // none, it is what the named slot holds.
        let picture_type = match &header_events(headers) {
            Some(events) => self.slot_types.apply(events),
            None => {
                self.slot_types.forget();
                None
            }
        };
        let repeats_a_frame = headers.iter().any(|h| h.show_existing_frame);
        let frame_type = if repeats_a_frame {
            picture_type
        } else {
            // A packet that shows no frame or several: the first header, as ever.
            picture_type.or_else(|| headers.first().map(|h| h.frame_type))
        };
        ParsedFrame {
            frame_type,
            qp_avg: shown.and_then(|h| h.base_q_idx),
            ref_pictures,
        }
    }
}

/// What each frame header of a packet does to the reference slots' frame types; `None` when a
/// `show_existing_frame` header names no slot.
fn header_events(headers: &[bitvue_av1_codec::FrameHeader]) -> Option<Vec<HeaderEvent>> {
    headers
        .iter()
        .map(|fh| {
            if fh.show_existing_frame {
                Some(HeaderEvent::ShowExisting {
                    slot: fh.frame_to_show_map_idx?,
                })
            } else {
                Some(HeaderEvent::Coded {
                    frame_type: fh.frame_type,
                    shown: fh.show_frame,
                    refresh: fh.refresh_frame_flags,
                })
            }
        })
        .collect()
}

/// The short frame type shown for a frame ("?" when its header did not parse).
///
/// `I` is only a real key frame. An AV1 intra-only frame (`IO`) is intra coded but is not a random
/// access point and does not refresh every reference slot, and a switch frame (`SW`) is inter
/// coded: both used to be reported as `I`, so the UI drew them as key frames (and `key_frame`
/// came out true for them). `SI` stays `I` and `SP` stays `P` (H.264 switching slices, not AV1).
pub(crate) fn frame_type_label(frame_type: Option<bitvue_engine::FrameType>) -> &'static str {
    match frame_type {
        Some(bitvue_engine::FrameType::Key) => "I",
        Some(bitvue_engine::FrameType::Inter) => "P",
        Some(bitvue_engine::FrameType::BFrame) => "B",
        Some(bitvue_engine::FrameType::IntraOnly) => "IO",
        Some(bitvue_engine::FrameType::Switch) => "SW",
        Some(bitvue_engine::FrameType::SI) => "I",
        Some(bitvue_engine::FrameType::SP) => "P",
        Some(bitvue_engine::FrameType::Unknown) | None => "?",
    }
}

/// The `UnitNode` for one IVF chunk.
fn frame_unit(
    stream: StreamId,
    frame_index: usize,
    frame: &bitvue_av1_codec::ivf::IvfFrame,
    frame_start: u64,
    chunk_size: u64,
    parsed: &ParsedFrame,
) -> UnitNode {
    let mut unit = UnitNode::new(
        stream,
        "FRAME".to_string(),
        frame_start,
        chunk_size as usize,
    );
    unit.frame_index = Some(frame_index);
    unit.frame_type = Some(Arc::from(frame_type_label(parsed.frame_type)));
    unit.pts = Some(frame.timestamp);
    unit.temporal_id = Some(frame.temporal_id);
    unit.display_name = Arc::from(format!(
        "Frame {frame_index} @ 0x{frame_start:08X} ({} bytes)",
        frame.size
    ));
    // Only the full parser's quantiser is reported (a specific-looking wrong QP is worse than
    // none; `parse_frame_header_basic` reads `base_q_idx` wrongly on nearly every frame, #444).
    // `ref_frames` is filled in once the whole stream is read (`index_ivf_av1`).
    unit.qp_avg = parsed.qp_avg;
    unit
}
