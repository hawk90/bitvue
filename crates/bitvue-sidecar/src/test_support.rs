//! Shared test fixtures used across multiple command modules' `#[cfg(test)] mod tests` blocks
//! (`compare.rs`, and every `commands/*.rs` module split out of `main.rs`'s former 4200-line
//! test module, 2026-08-19). Declared `#[cfg(test)] mod test_support;` in `main.rs`, so nothing
//! here is compiled into a real build.

use bitvue_engine::Core;
use bitvue_protocol::{FrameKind, Request};
use std::io::Write;

/// Encode a list of (kind, payload) frames the same way the real writer does, for tests
/// that assert on the exact byte stream `compute_frames`'s output would produce.
pub(crate) fn encode_frames(correlation_id: u32, frames: &[(FrameKind, Vec<u8>)]) -> Vec<u8> {
    let mut out = Vec::new();
    for (kind, payload) in frames {
        crate::write_frame(&mut out, *kind, correlation_id, payload).unwrap();
    }
    out
}

pub(crate) const AV1_IVF_FIXTURE: &[u8] = include_bytes!("../../../test_data/av1_test.ivf");

/// Real fixture, not a fake file -- these commands need actual IVF/AV1 bytes to produce
/// anything, unlike a bare "does a file exist" open test.
///
/// Returns the temp file's path guard: hold it for the test (ByteCache reopens the path);
/// dropping it deletes the file.
#[must_use = "the fixture file is deleted when this guard drops"]
pub(crate) fn open_real_fixture(core: &Core, stream: &str) -> tempfile::TempPath {
    open_fixture_bytes(core, stream, AV1_IVF_FIXTURE)
}

#[must_use = "the fixture file is deleted when this guard drops"]
pub(crate) fn open_fixture_bytes(core: &Core, stream: &str, bytes: &[u8]) -> tempfile::TempPath {
    let mut file = tempfile::NamedTempFile::new().unwrap();
    file.write_all(bytes).unwrap();
    let request = Request {
        id: 100,
        method: "open_stream".to_string(),
        params: serde_json::json!({"stream": stream, "path": file.path().to_str().unwrap()}),
    };
    let response = crate::dispatch(core, &request);
    assert!(response.ok, "expected real fixture to open: {response:?}");
    file.into_temp_path()
}

pub(crate) fn fresh_debug_yuv_state() -> crate::DebugYuvSlot {
    std::sync::Arc::new(std::sync::Mutex::new(None))
}

pub(crate) fn fresh_compare_state() -> crate::compare::CompareSlot {
    std::sync::Arc::new(std::sync::Mutex::new(None))
}

/// Writes `frames.len()` consecutive I420 frames at `width`x`height`, each filled with the
/// corresponding byte in `frames` -- a cheap way to build a multi-frame debug-YUV reference file
/// without caring about real pixel content, just distinguishable per-frame fill values.
pub(crate) fn write_i420_fixture(
    width: u32,
    height: u32,
    frames: &[u8],
) -> tempfile::NamedTempFile {
    let mut file = tempfile::NamedTempFile::new().unwrap();
    let frame_size =
        crate::debug_yuv::frame_byte_size(width, height, crate::debug_yuv::YuvFormat::I420, 8)
            .unwrap();
    for &fill in frames {
        file.write_all(&vec![fill; frame_size]).unwrap();
    }
    file
}

/// Writes a single I420 frame from explicit Y/U/V plane bytes -- for debug-YUV tests that need
/// real, distinguishable per-plane content rather than a uniform fill.
pub(crate) fn write_i420_frame(
    width: u32,
    height: u32,
    y: &[u8],
    u: &[u8],
    v: &[u8],
) -> tempfile::NamedTempFile {
    let mut file = tempfile::NamedTempFile::new().unwrap();
    assert_eq!(y.len(), (width * height) as usize);
    file.write_all(y).unwrap();
    file.write_all(u).unwrap();
    file.write_all(v).unwrap();
    file
}

/// Opens the same real fixture as BOTH stream A and stream B, and indexes both -- gives a
/// deterministic "identical streams" baseline (frame N of A aligns exactly to frame N of B,
/// same PTS, same decoded content) that's genuinely useful for alignment/diff tests, not just a
/// smoke test: an all-zero diff or a non-1:1 alignment on identical content would be a real bug,
/// not a fixture artifact. Returns both fixture files' path guards: hold them for the test.
#[must_use = "the fixture files are deleted when these guards drop"]
pub(crate) fn open_and_index_real_fixture_as_both_streams(core: &Core) -> [tempfile::TempPath; 2] {
    let fixtures = [open_real_fixture(core, "A"), open_real_fixture(core, "B")];
    for stream in ["A", "B"] {
        let response = crate::dispatch(
            core,
            &Request {
                id: 500,
                method: "index_stream".to_string(),
                params: serde_json::json!({"stream": stream}),
            },
        );
        assert!(
            response.ok,
            "expected index_stream({stream}) to succeed: {response:?}"
        );
    }
    fixtures
}

/// An IVF made of `chunks` (one packet each), with the fixture's file header.
pub(crate) fn ivf_of_chunks(chunks: &[&[u8]]) -> Vec<u8> {
    let mut out = AV1_IVF_FIXTURE[..32].to_vec();
    out[24..28].copy_from_slice(&(chunks.len() as u32).to_le_bytes());
    for (pts, data) in chunks.iter().enumerate() {
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&(pts as u64).to_le_bytes());
        out.extend_from_slice(data);
    }
    out
}

/// The fixture's first `n` packets as an IVF of their own, pts 0..n.
pub(crate) fn fixture_first_packets(n: usize) -> Vec<u8> {
    let (_hdr, frames) = bitvue_av1_codec::ivf::parse_ivf_frames(AV1_IVF_FIXTURE).unwrap();
    let chunks: Vec<&[u8]> = frames[..n].iter().map(|f| f.data.as_slice()).collect();
    ivf_of_chunks(&chunks)
}

/// A temporal delimiter and a `show_existing_frame` header showing reference slot 0.
pub(crate) const SHOW_EXISTING_SLOT_0: &[u8] = &[0x12, 0x00, 0x1A, 0x01, 0x80];

/// A temporal delimiter and a `show_existing_frame` header showing reference `slot` (0..=7): one
/// payload byte, the flag and `frame_to_show_map_idx` (valid for a sequence header without a
/// decoder model, timing info or frame ids, as `av1_aomenc_filmgrain.ivf`'s).
pub(crate) fn show_existing_packet(slot: u8) -> [u8; 5] {
    [0x12, 0x00, 0x1A, 0x01, 0x80 | slot << 4]
}

/// A stream whose second packet is the fixture's key frame with its tile removed: a frame with
/// no tile bytes, so nothing of it can be decoded.
pub(crate) fn stream_with_an_undecodable_frame() -> Vec<u8> {
    use bitvue_av1_codec::obu::{ObuIterator, ObuType};
    let (_hdr, frames) = bitvue_av1_codec::ivf::parse_ivf_frames(AV1_IVF_FIXTURE).unwrap();
    let key = &frames[0].data;
    let tile_len = bitvue_av1_codec::overlay_extraction::ParsedFrame::parse(key)
        .unwrap()
        .tile_data
        .len();

    let mut iter = ObuIterator::new(key);
    while let Some(Ok(found)) = iter.next_obu_with_offset() {
        if found.obu.header.obu_type != ObuType::Frame {
            continue;
        }
        // The OBU header byte (has_size_field set), the payload length as leb128, the payload.
        let payload = &found.obu.payload;
        let cut = &payload[..payload.len() - tile_len];
        let mut chunk = vec![0x12, 0x00, key[found.offset]];
        let mut size = cut.len();
        loop {
            let byte = (size & 0x7f) as u8;
            size >>= 7;
            if size == 0 {
                chunk.push(byte);
                break;
            }
            chunk.push(byte | 0x80);
        }
        chunk.extend_from_slice(cut);
        return ivf_of_chunks(&[key, &chunk]);
    }
    panic!("the fixture's first packet has a Frame OBU");
}

/// The fixture's first three packets with the end of the third one's tile data flipped: an inter
/// frame the decoder starts on but does not read to the end the way an encoder wrote it, so its
/// decode is not trustworthy (provenance `unverified`).
pub(crate) fn stream_with_a_corrupted_inter_frame() -> Vec<u8> {
    let (_hdr, frames) = bitvue_av1_codec::ivf::parse_ivf_frames(AV1_IVF_FIXTURE).unwrap();
    let mut corrupted = frames[2].data.clone();
    let end = corrupted.len();
    for byte in &mut corrupted[end - 24..] {
        *byte ^= 0xA5;
    }
    ivf_of_chunks(&[&frames[0].data, &frames[1].data, &corrupted])
}

/// The fixture's key frame with `stream_with_an_undecodable_frame`'s tile-less frame appended in
/// the same IVF packet, then `rest` as packets of their own. dav1d takes the packet and hands
/// out the key frame; the next `get_picture` parses the broken frame and fails with a real
/// decode error ("Invalid argument"), not "no frame yet" (#822).
pub(crate) fn stream_with_a_broken_second_frame_in_the_first_packet(rest: &[&[u8]]) -> Vec<u8> {
    let (_hdr, frames) = bitvue_av1_codec::ivf::parse_ivf_frames(AV1_IVF_FIXTURE).unwrap();
    let undecodable = stream_with_an_undecodable_frame();
    let (_hdr, broken) = bitvue_av1_codec::ivf::parse_ivf_frames(&undecodable).unwrap();
    let first = [frames[0].data.as_slice(), broken[1].data.as_slice()].concat();
    let mut chunks: Vec<&[u8]> = vec![&first];
    chunks.extend_from_slice(rest);
    ivf_of_chunks(&chunks)
}

/// What `get_frame` reports on `stream_with_a_broken_second_frame_in_the_first_packet`'s
/// broken frame, with the decode loop's prefix.
pub(crate) const BROKEN_FRAME_ERROR: &str = "decode: Decode failed: Invalid argument";
