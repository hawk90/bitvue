//! The syntax tree of one VP9 frame of an IVF file.
//!
//! | node | bit range (from the start of the file) |
//! |---|---|
//! | frame | the bytes its unit covers |
//! | `ivf_frame_header` of its packet, `frame_size`, `timestamp` | exact |
//! | `superframe_index` of its packet and its fields (marker, `frame_sizes[i]`) | exact |
//! | `uncompressed_header` and every field of it and of trailing_bits() | exact: `bitvue_vp9::uncompressed_header_elements`, whose positions are FFmpeg `trace_headers`' for every VP9 clip in test_data |
//! | `compressed_header` | its header_size_in_bytes bytes; not parsed |
//! | `tile_data`, each tile and its `tile_size` | exact (6.4: every tile but the last starts with its f(32) size); the tiles are not decoded |
//! | `derived` and its values (the frame size taken from a reference slot, the color config an inter frame keeps, refresh_frame_flags of a key frame, ...) | empty, at the start of the frame: not coded in this frame |
//! | `decode_provenance` | empty, at the start of the frame |
//!
//! Every frame's `decode_provenance` is `scaffold`: no block of a VP9 frame is decoded (the
//! compressed header, partitions, modes and coefficients are not read), the value the overlays
//! report as well.

use crate::avc_syntax::{at, Builder};
use crate::ivf_vp9::{vp9_stream_frame, Vp9CodedFrame, Vp9Stream, IVF_FRAME_HEADER};
use bitvue_engine::{BitRange, Core, StreamId, SyntaxModel};
use bitvue_vp9::{
    superframe_index_elements, tile_spans, uncompressed_header_elements, FrameHeader, FrameType,
    HeaderElement, Provenance,
};

/// The syntax tree of frame `frame_index` of an indexed VP9 stream.
pub(crate) fn frame_syntax(
    core: &Core,
    stream: StreamId,
    frame_index: usize,
) -> Result<SyntaxModel, String> {
    let (walk, i) = vp9_stream_frame(core, stream, frame_index)?;
    let data = {
        let state = core.get_stream(stream);
        let state = state.read();
        let cache = state
            .byte_cache
            .clone()
            .ok_or_else(|| "No file open for this stream".to_string())?;
        cache
            .read_range(0, cache.len() as usize)
            .map_err(|e| format!("Failed to read file: {e}"))?
            .to_vec()
    };
    Ok(frame_tree(&data, &walk, i))
}

/// Bit range of `len` bytes at byte `offset`.
fn bytes(offset: usize, len: usize) -> BitRange {
    BitRange::new(offset as u64 * 8, (offset + len) as u64 * 8)
}

pub(crate) fn frame_tree(data: &[u8], walk: &Vp9Stream, i: usize) -> SyntaxModel {
    let f = &walk.frames[i];
    let root_id = "n0".to_string();
    let mut b = Builder {
        model: SyntaxModel::new(root_id.clone(), format!("frame_{i}")),
        next: 0,
    };
    b.add(
        None,
        0,
        format!("Frame {i}"),
        None,
        bytes(f.unit_offset, f.unit_size),
    );
    let start = at(f.offset as u64 * 8);
    b.add(
        Some(&root_id),
        1,
        "decode_provenance",
        Some(Provenance::Scaffold.as_str().to_string()),
        start,
    );
    add_packet(&mut b, &root_id, data, walk, f);
    match &f.header {
        Ok(h) => add_frame(&mut b, &root_id, data, walk, f, h),
        Err(why) => {
            b.add(
                Some(&root_id),
                1,
                "uncompressed_header",
                Some(format!("does not parse: {why}")),
                bytes(f.offset, f.size),
            );
        }
    }
    b.model
}

/// The IVF frame header of the frame's packet and its superframe index.
fn add_packet(b: &mut Builder, parent: &str, data: &[u8], walk: &Vp9Stream, f: &Vp9CodedFrame) {
    let packet = &walk.packets[f.packet];
    let frames_in_packet = walk.frames.iter().filter(|g| g.packet == f.packet).count();
    let id = b.add(
        Some(parent),
        1,
        "ivf_frame_header",
        Some(format!(
            "packet {}, frame {} of {frames_in_packet}",
            f.packet,
            f.index_in_packet + 1
        )),
        bytes(packet.offset, IVF_FRAME_HEADER),
    );
    let o = packet.offset as u64 * 8;
    b.add(
        Some(&id),
        2,
        "frame_size",
        Some(packet.size.to_string()),
        BitRange::new(o, o + 32),
    );
    b.add(
        Some(&id),
        2,
        "timestamp",
        Some(packet.timestamp.to_string()),
        BitRange::new(o + 32, o + 96),
    );
    let payload_offset = packet.offset + IVF_FRAME_HEADER;
    let payload = &data[payload_offset..payload_offset + packet.size];
    if let Some((index, elements)) = superframe_index_elements(payload) {
        let id = b.add(
            Some(parent),
            1,
            "superframe_index",
            packet.split_error.clone(),
            bytes(payload_offset + index, payload.len() - index),
        );
        add_elements(b, &id, 2, (payload_offset + index) as u64 * 8, &elements);
    }
}

/// The fields of `elements`, positions from `base` (a bit offset in the file).
fn add_elements(
    b: &mut Builder,
    parent: &str,
    depth: usize,
    base: u64,
    elements: &[HeaderElement],
) {
    for e in elements {
        let s = base + e.bit;
        b.add(
            Some(parent),
            depth,
            e.name.clone(),
            Some(e.value.to_string()),
            BitRange::new(s, s + u64::from(e.bits)),
        );
    }
}

fn add_frame(
    b: &mut Builder,
    parent: &str,
    data: &[u8],
    walk: &Vp9Stream,
    f: &Vp9CodedFrame,
    h: &FrameHeader,
) {
    let elements = uncompressed_header_elements(h);
    let header_bytes = (h.uncompressed_header_bytes as usize).min(f.size);
    let id = b.add(
        Some(parent),
        1,
        "uncompressed_header",
        None,
        bytes(f.offset, header_bytes),
    );
    add_elements(b, &id, 2, f.offset as u64 * 8, &elements);
    add_derived(b, parent, walk, f, h);
    if h.show_existing_frame {
        return;
    }

    let compressed = f.offset + header_bytes;
    let compressed_len = usize::from(h.header_size_in_bytes).min(f.size - header_bytes);
    b.add(
        Some(parent),
        1,
        "compressed_header",
        Some(format!("{} bytes, not parsed", h.header_size_in_bytes)),
        bytes(compressed, compressed_len),
    );
    let frame = &data[f.offset..f.offset + f.size];
    let tiles_start = compressed + compressed_len;
    let tiles_end = f.offset + f.size;
    match tile_spans(frame, h) {
        Ok(tiles) => {
            let id = b.add(
                Some(parent),
                1,
                "tile_data",
                Some(format!(
                    "{} x {} tiles, not decoded",
                    h.num_tile_rows(),
                    h.num_tile_cols()
                )),
                bytes(tiles_start, tiles_end - tiles_start),
            );
            for t in tiles {
                let first = t.tile_size_offset.unwrap_or(t.offset);
                let tile = b.add(
                    Some(&id),
                    2,
                    format!("tile[{}][{}]", t.row, t.col),
                    Some(format!("{} bytes", t.size)),
                    bytes(f.offset + first, t.offset + t.size - first),
                );
                if let Some(size_at) = t.tile_size_offset {
                    b.add(
                        Some(&tile),
                        3,
                        "tile_size",
                        Some(t.size.to_string()),
                        bytes(f.offset + size_at, 4),
                    );
                }
            }
        }
        Err(why) => {
            b.add(
                Some(parent),
                1,
                "tile_data",
                Some(format!("tile sizes not read: {why}")),
                bytes(tiles_start, tiles_end.saturating_sub(tiles_start)),
            );
        }
    }
}

/// The values of the frame that it does not code (inherited, implied or from a slot).
fn add_derived(
    b: &mut Builder,
    parent: &str,
    walk: &Vp9Stream,
    f: &Vp9CodedFrame,
    h: &FrameHeader,
) {
    let start = at(f.offset as u64 * 8);
    let id = b.add(Some(parent), 1, "derived", None, start);
    let mut add = |name: &str, value: String| {
        b.add(Some(&id), 2, name, Some(value), start);
    };
    if h.show_existing_frame {
        let shown = f
            .ref_frames
            .as_ref()
            .and_then(|r| r.first())
            .map_or("not known".to_string(), |g| format!("frame {g}"));
        add(
            "shows",
            format!("{shown} (slot {})", h.frame_to_show_map_idx),
        );
        add("refresh_frame_flags", "0x00 (none)".to_string());
    } else {
        let kind = if h.frame_type == FrameType::Key {
            "KEY_FRAME"
        } else if h.intra_only {
            "INTRA_ONLY_FRAME"
        } else {
            "INTER_FRAME"
        };
        add("frame_kind", kind.to_string());
        if h.frame_type == FrameType::Key {
            add(
                "refresh_frame_flags",
                "0xFF (key frame: every slot)".to_string(),
            );
        }
        if let Some(i) = h.found_ref {
            add(
                "frame_size_from",
                format!(
                    "found_ref[{i}]: slot {} (ref_frame_idx[{i}])",
                    h.ref_frame_idx[usize::from(i)]
                ),
            );
        }
        if h.frame_type != FrameType::Key && !h.intra_only {
            let names = ["LAST", "GOLDEN", "ALTREF"];
            for (k, name) in names.iter().enumerate() {
                let slot = h.ref_frame_idx[k];
                let holder = slot_holder(walk, f, slot);
                add(
                    name,
                    format!(
                        "slot {slot}: {}",
                        holder.map_or("not known".to_string(), |g| format!("frame {g}"))
                    ),
                );
            }
        }
        add("lossless", h.quantization.lossless.to_string());
    }
    add("frame_width", h.width.to_string());
    add("frame_height", h.height.to_string());
    add("render_width", h.render_width.to_string());
    add("render_height", h.render_height.to_string());
    add("bit_depth", h.bit_depth.to_string());
    add("color_space", format!("{:?}", h.color_space));
    add(
        "color_range",
        if h.color_range { "full" } else { "studio" }.to_string(),
    );
    add("subsampling_x", u8::from(h.subsampling_x).to_string());
    add("subsampling_y", u8::from(h.subsampling_y).to_string());
}

/// The frame that last refreshed `slot` before frame `f`, when known (as the index tracks it).
fn slot_holder(walk: &Vp9Stream, f: &Vp9CodedFrame, slot: u8) -> Option<usize> {
    let me = walk
        .frames
        .iter()
        .position(|g| std::ptr::eq(g, f))
        .unwrap_or(walk.frames.len());
    for (j, g) in walk.frames[..me].iter().enumerate().rev() {
        match &g.header {
            Ok(h) if h.show_existing_frame => continue,
            Ok(h) if h.refresh_frame_flags & (1 << slot) != 0 => return Some(j),
            Ok(_) => continue,
            Err(_) => return None,
        }
    }
    None
}
