//! The IVF/VP9 adapter ([`crate::adapter::CodecAdapter::IvfVp9`]): one unit per frame of the
//! stream, read with `bitvue_vp9`'s uncompressed header parser. Nothing below the uncompressed
//! header is read (the compressed header and the tile data are not decoded).
//!
//! | step | rule |
//! |---|---|
//! | packets | every whole IVF packet; a packet cut short or a garbage packet size ends the list and is reported |
//! | frames | a packet is one frame, or the frames of a superframe (Annex B) split as FFmpeg's `vp9_superframe_split` does: the last byte is a marker `110xxxxx`, the byte `2 + frames * bytes_per_framesize` from the end is the same marker, and the frame sizes (little endian) are each above 0 and together fit before the index; otherwise (a size of 0, sizes past the index) the packet is not split and is reported, listed as one frame that is not read |
//! | unit bytes | the frames of a packet cover it: the first from its IVF frame header, the last up to the packet's end (superframe index and any bytes before it included) |
//! | frame type | `I` key frame, `IO` intra-only frame, `P` other inter frame, `SE` a `show_existing_frame` frame (it codes nothing: it shows the frame in reference slot `frame_to_show_map_idx` again), `?` when the header does not parse |
//! | picture type | `KEY_FRAME`, `INTER_FRAME`, `INTRA_ONLY_FRAME` with `, hidden` for a frame with show_frame 0; `SHOW_EXISTING_FRAME, slot <frame_to_show_map_idx>` |
//! | references | the frames that last refreshed the slots ref_frame_idx[0..3] (LAST, GOLDEN, ALTREF) name, each once, in that order; for a show_existing_frame frame the frame it shows; empty for key and intra-only frames; unknown (`None`) when a slot was not refreshed by a frame that was read. `ref_slots` holds the slot numbers as coded |
//! | QP | base_q_idx of a coded frame |
//! | timestamps, display order | a shown frame (show_frame 1, or show_existing_frame) has its packet's IVF timestamp and the next display position (VP9 shows frames in decode order); a hidden frame has neither, as FFmpeg gives it no timestamp and outputs no picture. Left out for every frame when the header of one does not parse (whether it is shown is not known) |
//! | container | IVF frame rate; size and bit depth of the first key frame (the IVF header's size when there is none) |
//!
//! Reference slots are followed across the stream (8.10: a key frame refreshes all eight, other
//! frames the bits of refresh_frame_flags, a show_existing_frame frame none). After a frame
//! whose header does not parse, which slots it refreshed is not known: every slot is unknown
//! until a frame refreshes it again.
//!
//! Nothing is dropped silently: packets that are not split, headers that do not parse, bytes
//! between the last frame of a superframe and its index and references to slots no frame read
//! has refreshed are reported as diagnostics.

use crate::adapter::IndexedStream;
use crate::diagnostics::{container_warning, frame_parse_diagnostic_at};
use bitvue_av1_codec::ivf::{parse_ivf_packets, IvfHeader};
use bitvue_engine::{ContainerFormat, ContainerModel, Core, StreamId, UnitNode};
use bitvue_vp9::{parse_frame_header_with_state, FrameHeader, FrameType, Vp9HeaderState};
use std::sync::Arc;

/// IVF frame header size (packet size, timestamp).
pub(crate) const IVF_FRAME_HEADER: usize = 12;

/// NUM_REF_FRAMES.
const SLOTS: usize = 8;

/// One IVF packet as the walk read it.
#[derive(Debug, Clone)]
pub struct Vp9Packet {
    /// File offset of its IVF frame header; the payload starts [`IVF_FRAME_HEADER`] bytes later.
    pub offset: usize,
    /// Payload size.
    pub size: usize,
    pub timestamp: u64,
    /// The superframe index: its offset in the payload (`None` for a packet of one frame).
    pub index_offset: Option<usize>,
    /// Why the packet was not split (see the module table).
    pub split_error: Option<String>,
}

/// One frame of the stream, in decode order.
#[derive(Debug, Clone)]
pub struct Vp9CodedFrame {
    /// The packet it is in (index in [`Vp9Stream::packets`]) and its index there.
    pub packet: usize,
    pub index_in_packet: usize,
    /// File offset and size of the frame's own bytes.
    pub offset: usize,
    pub size: usize,
    /// The bytes its unit covers (see the module table).
    pub unit_offset: usize,
    pub unit_size: usize,
    /// The uncompressed header, read with the state of the frames before it; the reason when it
    /// does not parse (or the packet was not split).
    pub header: Result<FrameHeader, String>,
    /// See the module table.
    pub ref_frames: Option<Vec<usize>>,
    pub display_order: Option<usize>,
    pub pts: Option<u64>,
    /// A slot the frame needs that no frame read has refreshed.
    pub unknown_slot: Option<u8>,
}

impl Vp9CodedFrame {
    /// show_frame 1 or show_existing_frame: the frame outputs a picture. `None` when the header
    /// did not parse.
    pub fn shown(&self) -> Option<bool> {
        self.header
            .as_ref()
            .ok()
            .map(|h| h.show_existing_frame || h.show_frame)
    }
}

/// Every packet and frame of an IVF/VP9 file.
#[derive(Debug, Clone)]
pub struct Vp9Stream {
    pub header: IvfHeader,
    pub packets: Vec<Vp9Packet>,
    pub frames: Vec<Vp9CodedFrame>,
    /// Where and why the packet list ended early.
    pub truncation: Option<(u64, String)>,
}

/// The frames of a packet as `(start, size)` in the payload, and the superframe index's offset.
pub(crate) type Split = (Vec<(usize, usize)>, Option<usize>);

/// The frames of a packet, split as FFmpeg's `vp9_superframe_split` does: `(start, size)` in the
/// payload, and the superframe index's offset; an error when the packet has an index whose
/// sizes FFmpeg rejects.
pub(crate) fn superframe_split(payload: &[u8]) -> Result<Split, String> {
    let Some(&marker) = payload.last() else {
        return Err("Empty packet: no frame".to_string());
    };
    if marker & 0xE0 != 0xC0 {
        return Ok((vec![(0, payload.len())], None));
    }
    let length_size = usize::from((marker >> 3) & 3) + 1;
    let frames = usize::from(marker & 7) + 1;
    let index_size = 2 + frames * length_size;
    if payload.len() < index_size || payload[payload.len() - index_size] != marker {
        // Not an index: the last byte is frame data.
        return Ok((vec![(0, payload.len())], None));
    }
    let index = payload.len() - index_size;
    let mut out = Vec::with_capacity(frames);
    let mut total = 0usize;
    for i in 0..frames {
        let at = index + 1 + i * length_size;
        let size = payload[at..at + length_size]
            .iter()
            .rev()
            .fold(0usize, |acc, &b| (acc << 8) | usize::from(b));
        if size == 0 || total + size > index {
            return Err(format!(
                "Superframe index: frame_sizes[{i}] = {size} {} (the index starts at byte {index} \
                 of the {}-byte packet); the packet is not split",
                if size == 0 {
                    "is 0".to_string()
                } else {
                    format!("ends at byte {}", total + size)
                },
                payload.len()
            ));
        }
        out.push((total, size));
        total += size;
    }
    Ok((out, Some(index)))
}

/// The labels of a frame (see the module table).
pub(crate) fn frame_type_label(header: Option<&FrameHeader>) -> &'static str {
    match header {
        None => "?",
        Some(h) if h.show_existing_frame => "SE",
        Some(h) if h.frame_type == FrameType::Key => "I",
        Some(h) if h.intra_only => "IO",
        Some(_) => "P",
    }
}

pub(crate) fn picture_type(h: &FrameHeader) -> String {
    if h.show_existing_frame {
        return format!("SHOW_EXISTING_FRAME, slot {}", h.frame_to_show_map_idx);
    }
    let kind = if h.frame_type == FrameType::Key {
        "KEY_FRAME"
    } else if h.intra_only {
        "INTRA_ONLY_FRAME"
    } else {
        "INTER_FRAME"
    };
    if h.show_frame {
        kind.to_string()
    } else {
        format!("{kind}, hidden")
    }
}

/// Reads every packet and frame of `data` (an IVF file). `None` when cancelled.
pub fn read_stream(
    data: &[u8],
    cancel_flag: &std::sync::atomic::AtomicBool,
) -> Result<Option<Vp9Stream>, String> {
    let ivf = parse_ivf_packets(data).map_err(|e| format!("Failed to parse IVF stream: {e}"))?;
    let truncation = ivf.truncation.map(|t| (t.offset() as u64, t.to_string()));
    let mut packets = Vec::with_capacity(ivf.frames.len());
    let mut frames = Vec::with_capacity(ivf.frames.len());
    let mut state = Vp9HeaderState::default();
    // The frame that last refreshed each slot; `None` while not known.
    let mut slots: [Option<usize>; SLOTS] = [None; SLOTS];
    let mut offset = usize::from(ivf.header.header_size);

    for (p, packet) in ivf.frames.iter().enumerate() {
        if p % 256 == 0 && cancel_flag.load(std::sync::atomic::Ordering::SeqCst) {
            return Ok(None);
        }
        let payload = &packet.data;
        let payload_offset = offset + IVF_FRAME_HEADER;
        let packet_end = payload_offset + payload.len();
        let split = superframe_split(payload);
        let (spans, index_offset, split_error) = match split {
            Ok((spans, index)) => (spans, index, None),
            Err(e) => (vec![(0, payload.len())], None, Some(e)),
        };
        let count = spans.len();
        for (k, &(start, size)) in spans.iter().enumerate() {
            let frame_index = frames.len();
            let bytes = &payload[start..start + size];
            let header = match &split_error {
                Some(e) => Err(e.clone()),
                None => parse_frame_header_with_state(bytes, &mut state).map_err(|e| e.to_string()),
            };
            let unit_offset = if k == 0 {
                offset
            } else {
                payload_offset + start
            };
            let unit_end = if k + 1 == count {
                packet_end
            } else {
                payload_offset + spans[k + 1].0
            };
            let (ref_frames, unknown_slot) = match &header {
                Ok(h) => references(h, &slots),
                Err(_) => (None, None),
            };
            match &header {
                Ok(h) if !h.show_existing_frame => {
                    for (slot, holder) in slots.iter_mut().enumerate() {
                        if h.refresh_frame_flags & (1 << slot) != 0 {
                            *holder = Some(frame_index);
                        }
                    }
                }
                Ok(_) => {}
                // Which slots it refreshed is not known.
                Err(_) => slots = [None; SLOTS],
            }
            frames.push(Vp9CodedFrame {
                packet: p,
                index_in_packet: k,
                offset: payload_offset + start,
                size,
                unit_offset,
                unit_size: unit_end - unit_offset,
                header,
                ref_frames,
                display_order: None,
                pts: None,
                unknown_slot,
            });
        }
        packets.push(Vp9Packet {
            offset,
            size: payload.len(),
            timestamp: packet.timestamp,
            index_offset,
            split_error,
        });
        offset = packet_end;
    }

    // Display order and timestamps, when it is known for every frame whether it is shown.
    if frames.iter().all(|f| f.shown().is_some()) {
        let mut next = 0;
        for f in &mut frames {
            if f.shown() == Some(true) {
                f.display_order = Some(next);
                f.pts = Some(packets[f.packet].timestamp);
                next += 1;
            }
        }
    }
    Ok(Some(Vp9Stream {
        header: ivf.header,
        packets,
        frames,
        truncation,
    }))
}

/// The references of a frame from the slots before it is decoded (see the module table), and a
/// slot it needs that is not known.
fn references(h: &FrameHeader, slots: &[Option<usize>; SLOTS]) -> (Option<Vec<usize>>, Option<u8>) {
    let needed: Vec<u8> = if h.show_existing_frame {
        vec![h.frame_to_show_map_idx]
    } else if h.frame_type == FrameType::Key || h.intra_only {
        Vec::new()
    } else {
        h.ref_frame_idx.to_vec()
    };
    let mut out = Vec::with_capacity(needed.len());
    for slot in needed {
        let Some(frame) = slots.get(usize::from(slot)).copied().flatten() else {
            return (None, Some(slot));
        };
        if !out.contains(&frame) {
            out.push(frame);
        }
    }
    (Some(out), None)
}

pub(crate) fn index(
    data: &[u8],
    stream: StreamId,
    cancel_flag: &std::sync::atomic::AtomicBool,
) -> Result<Option<IndexedStream>, String> {
    let Some(walk) = read_stream(data, cancel_flag)? else {
        return Ok(None);
    };
    if walk.frames.is_empty() {
        return Err(match &walk.truncation {
            Some((_, why)) => format!("No VP9 frame in the IVF file: {why}"),
            None => "No VP9 frame in the IVF file (it has no packet)".to_string(),
        });
    }
    let mut diagnostics = Vec::new();
    if let Some((at, why)) = &walk.truncation {
        diagnostics.push(container_warning(stream, *at, why.clone()));
    }
    let mut reported_display = false;
    for (i, f) in walk.frames.iter().enumerate() {
        let packet = &walk.packets[f.packet];
        if f.index_in_packet == 0 {
            if let Some(why) = &packet.split_error {
                diagnostics.push(frame_parse_diagnostic_at(
                    stream,
                    i,
                    packet.offset as u64,
                    why.clone(),
                ));
            }
        }
        if let (Err(why), None) = (&f.header, &packet.split_error) {
            diagnostics.push(frame_parse_diagnostic_at(
                stream,
                i,
                f.offset as u64,
                format!("VP9 uncompressed header does not parse: {why}"),
            ));
        }
        if f.header.is_err() && !reported_display {
            reported_display = true;
            diagnostics.push(frame_parse_diagnostic_at(
                stream,
                i,
                f.offset as u64,
                "Whether this frame is shown is not known: no frame of the stream has a display \
                 order or timestamp"
                    .to_string(),
            ));
        }
        if let Some(slot) = f.unknown_slot {
            diagnostics.push(frame_parse_diagnostic_at(
                stream,
                i,
                f.offset as u64,
                format!(
                    "Reference slot {slot} was not refreshed by any frame read before this one: \
                     the frame's references are not known"
                ),
            ));
        }
        let last_in_packet = walk
            .frames
            .get(i + 1)
            .is_none_or(|next| next.packet != f.packet);
        if let (true, Some(index)) = (last_in_packet, packet.index_offset) {
            let payload_offset = packet.offset + IVF_FRAME_HEADER;
            let gap = payload_offset + index - (f.offset + f.size);
            if gap > 0 {
                diagnostics.push(frame_parse_diagnostic_at(
                    stream,
                    i,
                    (f.offset + f.size) as u64,
                    format!(
                        "{gap} bytes between the last frame of the superframe and its index are \
                         not part of any frame"
                    ),
                ));
            }
        }
    }

    let units = walk
        .frames
        .iter()
        .enumerate()
        .map(|(i, f)| frame_unit(stream, i, f))
        .collect();
    Ok(Some(IndexedStream {
        container: container_model(&walk),
        units,
        diagnostics,
    }))
}

fn frame_unit(stream: StreamId, frame_index: usize, f: &Vp9CodedFrame) -> UnitNode {
    let mut unit = UnitNode::new(
        stream,
        "FRAME".to_string(),
        f.unit_offset as u64,
        f.unit_size,
    );
    let header = f.header.as_ref().ok();
    unit.frame_index = Some(frame_index);
    unit.frame_type = Some(Arc::from(frame_type_label(header)));
    unit.pts = f.pts;
    unit.display_order = f.display_order;
    unit.ref_frames = f.ref_frames.clone();
    let summary = match header {
        Some(h) => {
            unit.picture_type = Some(Arc::from(picture_type(h)));
            if h.show_existing_frame {
                unit.ref_slots = Some(vec![h.frame_to_show_map_idx]);
                picture_type(h)
            } else {
                unit.qp_avg = Some(h.quantization.base_q_idx);
                if h.frame_type != FrameType::Key && !h.intra_only {
                    unit.ref_slots = Some(h.ref_frame_idx.to_vec());
                }
                format!(
                    "{}, {}x{}, base_q_idx {}",
                    picture_type(h),
                    h.width,
                    h.height,
                    h.quantization.base_q_idx
                )
            }
        }
        None => "header not read".to_string(),
    };
    unit.display_name = Arc::from(format!(
        "Frame {frame_index} @ 0x{:08X} ({} bytes, {summary})",
        f.offset, f.size
    ));
    unit
}

fn container_model(walk: &Vp9Stream) -> ContainerModel {
    let h = &walk.header;
    let rate_known = h.framerate_den > 0 && h.framerate_num > 0;
    let key = walk
        .frames
        .iter()
        .filter_map(|f| f.header.as_ref().ok())
        .find(|h| h.frame_type == FrameType::Key && !h.show_existing_frame);
    ContainerModel {
        format: ContainerFormat::Ivf,
        codec: "vp9".to_string(),
        track_count: 1,
        duration_ms: None,
        bitrate_bps: None,
        width: Some(key.map_or(u32::from(h.width), |k| k.width)),
        height: Some(key.map_or(u32::from(h.height), |k| k.height)),
        bit_depth: key.map(|k| k.bit_depth),
        // See `ivf_av1::container_model`: fps = framerate_den / framerate_num.
        frame_rate_num: rate_known.then_some(h.framerate_den),
        frame_rate_den: rate_known.then_some(h.framerate_num),
    }
}

/// The stream of an indexed IVF/VP9 stream read back from the file, and the index of the frame
/// `frame_index` in it; an error for any other stream or frame.
pub fn vp9_stream_frame(
    core: &Core,
    stream: StreamId,
    frame_index: usize,
) -> Result<(Vp9Stream, usize), String> {
    let byte_cache = {
        let stream_state = core.get_stream(stream);
        let state = stream_state.read();
        let is_vp9 = state
            .container
            .as_ref()
            .and_then(crate::adapter::CodecAdapter::of_indexed)
            == Some(crate::adapter::CodecAdapter::IvfVp9);
        if !is_vp9 {
            return Err("Not an indexed VP9 stream".to_string());
        }
        state
            .byte_cache
            .clone()
            .ok_or_else(|| "No file open for this stream".to_string())?
    };
    let data = byte_cache
        .read_range(0, byte_cache.len() as usize)
        .map_err(|e| format!("Failed to read file: {e}"))?;
    let walk = read_stream(data, &std::sync::atomic::AtomicBool::new(false))?
        .ok_or_else(|| "Cancelled".to_string())?;
    if frame_index >= walk.frames.len() {
        return Err(format!(
            "No unit found for frame_index {frame_index} (the stream has {} frames)",
            walk.frames.len()
        ));
    }
    Ok((walk, frame_index))
}
