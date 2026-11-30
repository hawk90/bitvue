//! Pixel-decode bridge backing the `get_decoded_frame_yuv` and `get_thumbnails` commands.
//!
//! Lives in `bitvue-sidecar`, not `bitvue-indexer` -- `bitvue-indexer`'s crate doc explicitly
//! scopes it to "no pixel decode" (metadata-indexing only). The sidecar is the orchestration
//! layer that's allowed to depend on both `bitvue-av1-codec` (IVF framing) and `bitvue-decode`
//! (dav1d) directly, the same way it already depends on `bitvue-indexer` for metadata.
//!
//! Correctness-first, not perf-first: re-decodes from the start of the stream up to the target
//! frame on every call (same approach `bitvue-cli`'s `decode_av1_yuv` already uses for its
//! `--yuv-dump`). No decoder-session caching, so repeatedly scrubbing a long stream is O(n) in
//! frame index per request -- acceptable for a first working version (the main preview pane
//! and filmstrip previously rendered nothing at all), flagged here for a later perf pass rather
//! than solved preemptively. `get_thumbnails` does at least batch this: one decode pass captures
//! every requested index up to the batch's max, rather than one pass per index.

use bitvue_av1_codec::ivf::parse_ivf_frames;
use bitvue_decode::decoder::ChromaFormat;
use bitvue_decode::{Av1Decoder, DecodedFrame};
use bitvue_engine::{CachedFrame, Thumbnail, ThumbnailCache};
use bitvue_protocol::{FrameKind, Response};
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};

/// [`get_thumbnails`]'s error type -- distinguishes a genuine failure (bad data, out-of-range
/// index) from a cooperative mid-decode cancellation, so `bitvue-sidecar`'s handler can report
/// `WireErrorCode::Cancelled` instead of a generic failure. See the module doc on `main.rs`'s
/// "Concurrency model" section for why this handler is cancellable in the first place (it can
/// decode an arbitrarily large batch of frames from the start of the stream).
#[derive(Debug)]
pub enum GetThumbnailsError {
    Cancelled,
    /// The request's own parameters are unusable (`target_width` out of range) -- reported as
    /// `INVALID_DATA`, not as a missing frame.
    InvalidArgument(String),
    Other(String),
}

/// Longest side a thumbnail may have. The frontend asks for 120px; this only exists so a bad
/// `target_width` cannot make the sidecar allocate gigabytes (a huge one used to abort the whole
/// process, taking every open stream with it) or spend a minute encoding one PNG (#569).
pub const MAX_THUMBNAIL_EDGE: u32 = 4096;

/// `target_width` must be `1..=MAX_THUMBNAIL_EDGE`.
fn check_thumbnail_width(target_width: u32) -> Result<(), GetThumbnailsError> {
    if (1..=MAX_THUMBNAIL_EDGE).contains(&target_width) {
        Ok(())
    } else {
        Err(GetThumbnailsError::InvalidArgument(format!(
            "target_width {target_width} is out of range (1..={MAX_THUMBNAIL_EDGE})"
        )))
    }
}

/// The thumbnail height `generate_thumbnail` will give a `src_width` x `src_height` frame at
/// `target_width`, must stay within `MAX_THUMBNAIL_EDGE` too: a very tall, narrow source would
/// otherwise turn a valid width into a huge image.
fn check_thumbnail_height(
    src_width: u32,
    src_height: u32,
    target_width: u32,
) -> Result<(), GetThumbnailsError> {
    let height = u64::from(target_width) * u64::from(src_height) / u64::from(src_width.max(1));
    if height <= u64::from(MAX_THUMBNAIL_EDGE) {
        Ok(())
    } else {
        Err(GetThumbnailsError::InvalidArgument(format!(
            "a {src_width}x{src_height} frame at target_width {target_width} would be {height} \
             pixels tall (limit {MAX_THUMBNAIL_EDGE})"
        )))
    }
}

/// The frame-shape contract, independent of where its bytes live -- Phase 1 of an eventual
/// FrameDescriptor/FrameStorage split for the GPU-native rendering pipeline (see
/// docs/DEVELOPMENT_PHASES.md). Deliberately just metadata: bytes stay a plain `Vec<u8>` on
/// `DecodedYuvFrame` below rather than behind a `FrameStorage` abstraction, since only a second
/// real storage backend (e.g. shared memory, not yet built) would justify one -- an enum with a
/// single variant is exactly the premature-abstraction case this project's conventions warn
/// against.
#[derive(Debug, Clone, Copy)]
pub struct FrameDescriptor {
    pub width: u32,
    pub height: u32,
    pub bit_depth: u8,
    pub chroma_subsampling: &'static str,
    pub y_stride: usize,
    pub u_stride: usize,
    pub v_stride: usize,
    pub y_len: usize,
    pub u_len: usize,
    pub v_len: usize,
}

/// Wire-ready decoded frame: [`FrameDescriptor`] plus the concatenated Y+U+V byte buffer sent as
/// the `Data` frame that follows this command's `Control` response (see `get_hex_range` for the
/// established no-base64 two-frame pattern this mirrors). The TS side slices `bytes` back into
/// three planes using `descriptor.y_len`/`u_len`/`v_len`.
#[derive(Debug)]
pub struct DecodedYuvFrame {
    pub descriptor: FrameDescriptor,
    pub bytes: Vec<u8>,
}

impl DecodedYuvFrame {
    /// The data-plane reply: a `Control` frame with the descriptor, then a `Data` frame with the
    /// planes.
    pub fn into_reply(self, request_id: u32) -> Vec<(FrameKind, Vec<u8>)> {
        let meta = Response::success(
            request_id,
            serde_json::json!({
                "width": self.descriptor.width,
                "height": self.descriptor.height,
                "bit_depth": self.descriptor.bit_depth,
                "chroma_subsampling": self.descriptor.chroma_subsampling,
                "y_stride": self.descriptor.y_stride,
                "u_stride": self.descriptor.u_stride,
                "v_stride": self.descriptor.v_stride,
                "y_len": self.descriptor.y_len,
                "u_len": self.descriptor.u_len,
                "v_len": self.descriptor.v_len,
            }),
        );
        vec![
            (
                FrameKind::Control,
                serde_json::to_vec(&meta).expect("Response always serializes"),
            ),
            (FrameKind::Data, self.bytes),
        ]
    }
}

pub fn get_decoded_frame_yuv(data: &[u8], frame_index: usize) -> Result<DecodedYuvFrame, String> {
    let (_hdr, frames) = parse_ivf_frames(data).map_err(|e| format!("IVF parse error: {e}"))?;
    if frame_index >= frames.len() {
        return Err(format!(
            "frame_index {frame_index} out of range (stream has {} frames)",
            frames.len()
        ));
    }

    let mut dec = Av1Decoder::new().map_err(|e| format!("decoder init: {e}"))?;
    let mut decoded: Vec<DecodedFrame> = Vec::new();

    for f in &frames {
        dec.send_data_owned(f.data.clone(), f.timestamp as i64)
            .map_err(|e| format!("decode send: {e}"))?;
        drain(&mut dec, &mut decoded);
        if decoded.len() > frame_index {
            break;
        }
    }
    if decoded.len() <= frame_index {
        // Deliberately not dec.flush() -- see Av1Decoder::drain_decoder_frames' doc: flush()
        // clears dav1d's internal state (for seeking) rather than draining it, which discarded
        // every still-buffered frame on streams shorter than dav1d's thread-pipeline depth (e.g.
        // real AOM conformance vectors as short as 2 frames -- confirmed via reproduction).
        dec.drain_decoder_frames(&mut decoded)
            .map_err(|e| format!("decode drain: {e}"))?;
    }

    let frame = decoded.get(frame_index).ok_or_else(|| {
        format!(
            "decoder produced only {} frame(s), needed index {frame_index}",
            decoded.len()
        )
    })?;

    Ok(to_wire(frame))
}

/// Matches `bitvue-cli`'s `drain_frames_yuv`: any `get_frame()` error just means "no frame ready
/// yet", not a fatal condition -- stop draining, the caller will feed more data or flush.
fn drain(dec: &mut Av1Decoder, out: &mut Vec<DecodedFrame>) {
    while let Ok(f) = dec.get_frame() {
        out.push(f);
    }
}

pub(crate) fn to_wire(frame: &DecodedFrame) -> DecodedYuvFrame {
    let chroma_subsampling = match frame.chroma_format {
        ChromaFormat::Yuv420 | ChromaFormat::Monochrome => "420",
        ChromaFormat::Yuv422 => "422",
        ChromaFormat::Yuv444 => "444",
    };
    // NOT frame.y_stride/u_stride/v_stride -- those are dav1d's *source* picture strides
    // (before extraction), left on `DecodedFrame` as leftover/informational fields.
    // `bitvue_decode::plane_utils::extract_plane` always copies planes out tightly packed
    // (row length == plane width, no padding), so the *real* stride of `y_plane`/`u_plane`/
    // `v_plane`'s bytes is just the plane width -- using the stale source stride here produced
    // a badly garbled image (each row read from the wrong offset). Matches the same
    // width-halving `bitvue-decode::decoder::get_frame` itself uses when extracting chroma.
    let chroma_width = match frame.chroma_format {
        ChromaFormat::Yuv420 | ChromaFormat::Yuv422 => frame.width as usize / 2,
        ChromaFormat::Yuv444 => frame.width as usize,
        ChromaFormat::Monochrome => 0,
    };
    let u_bytes: &[u8] = frame.u_plane.as_deref().unwrap_or(&[]);
    let v_bytes: &[u8] = frame.v_plane.as_deref().unwrap_or(&[]);

    let mut bytes = Vec::with_capacity(frame.y_plane.len() + u_bytes.len() + v_bytes.len());
    bytes.extend_from_slice(&frame.y_plane);
    bytes.extend_from_slice(u_bytes);
    bytes.extend_from_slice(v_bytes);

    DecodedYuvFrame {
        descriptor: FrameDescriptor {
            width: frame.width,
            height: frame.height,
            bit_depth: frame.bit_depth,
            chroma_subsampling,
            y_stride: frame.width as usize,
            u_stride: chroma_width,
            v_stride: chroma_width,
            y_len: frame.y_plane.len(),
            u_len: u_bytes.len(),
            v_len: v_bytes.len(),
        },
        bytes,
    }
}

/// One filmstrip thumbnail: a small PNG, base64-encoded as a `data:` URL -- the exact shape
/// `frontend/components/Filmstrip/views/*ThumbnailsView.tsx` already feeds straight into an
/// `<img src=...>`, so no frontend-side format translation is needed (unlike the raw-bytes
/// approach used for full-resolution `get_decoded_frame_yuv` -- thumbnails are small enough that
/// base64 JSON is a reasonable, not wasteful, choice here).
pub struct ThumbnailResult {
    pub frame_index: usize,
    pub data_url: String,
    pub width: u32,
    pub height: u32,
}

/// Decodes once, capturing a thumbnail at every requested index along the way, rather than one
/// full decode pass per index (`frame_indices` is typically a batch of up to
/// `THUMBNAIL_BATCH_SIZE` -- see `frontend/constants/ui.ts`). `target_width` matches
/// `ThumbnailCache::default()`'s 120px (`THUMBNAIL_SIZE.WIDTH` on the frontend) unless overridden.
pub fn get_thumbnails(
    data: &[u8],
    frame_indices: &[usize],
    target_width: u32,
    cancel_flag: &AtomicBool,
) -> Result<Vec<ThumbnailResult>, GetThumbnailsError> {
    check_thumbnail_width(target_width)?;
    let (_hdr, frames) = parse_ivf_frames(data)
        .map_err(|e| GetThumbnailsError::Other(format!("IVF parse error: {e}")))?;
    let wanted: HashSet<usize> = frame_indices.iter().copied().collect();
    let max_wanted = match wanted.iter().max() {
        Some(&m) => m,
        None => return Ok(Vec::new()),
    };
    if max_wanted >= frames.len() {
        return Err(GetThumbnailsError::Other(format!(
            "frame_index {max_wanted} out of range (stream has {} frames)",
            frames.len()
        )));
    }

    let mut dec =
        Av1Decoder::new().map_err(|e| GetThumbnailsError::Other(format!("decoder init: {e}")))?;
    let mut results = Vec::with_capacity(wanted.len());
    let mut decoded_count = 0usize;

    let capture = |decoded: &DecodedFrame,
                   index: usize,
                   out: &mut Vec<ThumbnailResult>|
     -> Result<(), GetThumbnailsError> {
        if !wanted.contains(&index) {
            return Ok(());
        }
        check_thumbnail_height(decoded.width, decoded.height, target_width)?;
        let rgb_data = bitvue_decode::yuv_to_rgb(decoded);
        let cached = CachedFrame {
            index,
            rgb_data,
            width: decoded.width,
            height: decoded.height,
            decoded: true,
            error: None,
            y_plane: None,
            u_plane: None,
            v_plane: None,
            chroma_width: None,
            chroma_height: None,
        };
        let thumb = ThumbnailCache::generate_thumbnail(&cached, target_width);
        out.push(ThumbnailResult {
            frame_index: index,
            data_url: thumbnail_to_png_data_url(&thumb),
            width: thumb.width,
            height: thumb.height,
        });
        Ok(())
    };

    for f in &frames {
        // Checked once per encoded packet -- each iteration does a real AV1 decode, so this is a
        // per-frame checkpoint, not a per-instruction one. `frame_indices` batches can be large
        // (a full filmstrip), and this loop re-decodes from the start of the stream every call
        // (see module doc), so it's worth being cancellable mid-batch.
        if cancel_flag.load(Ordering::SeqCst) {
            return Err(GetThumbnailsError::Cancelled);
        }
        dec.send_data_owned(f.data.clone(), f.timestamp as i64)
            .map_err(|e| GetThumbnailsError::Other(format!("decode send: {e}")))?;
        while let Ok(frame) = dec.get_frame() {
            capture(&frame, decoded_count, &mut results)?;
            decoded_count += 1;
        }
        if decoded_count > max_wanted {
            break;
        }
    }
    if decoded_count <= max_wanted {
        if cancel_flag.load(Ordering::SeqCst) {
            return Err(GetThumbnailsError::Cancelled);
        }
        // See get_decoded_frame_yuv's comment -- flush() would discard buffered frames instead
        // of draining them.
        let mut remaining = Vec::new();
        dec.drain_decoder_frames(&mut remaining)
            .map_err(|e| GetThumbnailsError::Other(format!("decode drain: {e}")))?;
        for frame in &remaining {
            capture(frame, decoded_count, &mut results)?;
            decoded_count += 1;
        }
    }

    Ok(results)
}

fn thumbnail_to_png_data_url(thumb: &Thumbnail) -> String {
    use base64::{engine::general_purpose::STANDARD, Engine as _};
    use image::{DynamicImage, ImageFormat, RgbImage};
    use std::io::Cursor;

    let img = RgbImage::from_raw(thumb.width, thumb.height, thumb.rgb_data.clone())
        .expect("Thumbnail's rgb_data is always width*height*3 bytes, see generate_thumbnail");
    let mut png_bytes = Cursor::new(Vec::new());
    DynamicImage::ImageRgb8(img)
        .write_to(&mut png_bytes, ImageFormat::Png)
        .expect("in-memory PNG encode does not fail");
    format!(
        "data:image/png;base64,{}",
        STANDARD.encode(png_bytes.into_inner())
    )
}

#[derive(serde::Deserialize)]
struct GetThumbnailsParams {
    stream: String,
    frame_indices: Vec<usize>,
    /// Defaults to `ThumbnailCache::default()`'s 120px (matches the frontend's
    /// `THUMBNAIL_SIZE.WIDTH`) when omitted.
    #[serde(default)]
    target_width: Option<u32>,
}

const DEFAULT_THUMBNAIL_WIDTH: u32 = 120;

/// Control-only (unlike `get_decoded_frame_yuv`/`get_hex_range`) -- thumbnails are small enough
/// that base64-in-JSON is a reasonable choice, and the frontend already expects a `data:` URL
/// string per thumbnail (feeds straight into an `<img src>`), not raw bytes. Business logic in
/// `get_thumbnails` decodes once per batch, not once per requested index.
pub fn get_thumbnails_command(
    core: &bitvue_engine::Core,
    request: &bitvue_protocol::Request,
    cancel_flag: &std::sync::atomic::AtomicBool,
) -> bitvue_protocol::Response {
    use bitvue_protocol::{Response, WireError, WireErrorCode};

    let params: GetThumbnailsParams = match crate::command_support::parse_params(request) {
        Ok(p) => p,
        Err(response) => return response,
    };
    let stream = match crate::command_support::parse_stream_id(request.id, &params.stream) {
        Ok(s) => s,
        Err(response) => return response,
    };

    let byte_cache = match crate::command_support::stream_byte_cache(core, stream, request.id) {
        Ok(cache) => cache,
        Err(response) => return response,
    };

    let data = match crate::command_support::read_all(&byte_cache, request.id) {
        Ok(bytes) => bytes,
        Err(response) => return response,
    };

    let target_width = params.target_width.unwrap_or(DEFAULT_THUMBNAIL_WIDTH);
    match get_thumbnails(data, &params.frame_indices, target_width, cancel_flag) {
        Ok(results) => {
            let json_results: Vec<serde_json::Value> = results
                .into_iter()
                .map(|t| {
                    serde_json::json!({
                        "frame_index": t.frame_index,
                        "thumbnail_data": t.data_url,
                        "width": t.width,
                        "height": t.height,
                        "success": true,
                    })
                })
                .collect();
            Response::success(request.id, serde_json::json!(json_results))
        }
        Err(GetThumbnailsError::Cancelled) => Response::failure(
            request.id,
            WireError {
                code: WireErrorCode::Cancelled,
                message: "cancelled".to_string(),
                offset: None,
            },
        ),
        Err(GetThumbnailsError::InvalidArgument(message)) => {
            crate::command_support::wire_failure(request.id, WireErrorCode::InvalidData, message)
        }
        Err(GetThumbnailsError::Other(message)) => Response::failure(
            request.id,
            WireError {
                code: WireErrorCode::FrameNotFound,
                message,
                offset: None,
            },
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::open_real_fixture;
    use bitvue_engine::Core;
    use bitvue_protocol::{Request, WireErrorCode};

    const AV1_IVF_FIXTURE: &[u8] = include_bytes!("../../../test_data/av1_test.ivf");

    #[test]
    fn into_reply_is_a_control_frame_with_every_descriptor_field_then_the_data_frame() {
        let frame = DecodedYuvFrame {
            descriptor: FrameDescriptor {
                width: 1,
                height: 2,
                bit_depth: 3,
                chroma_subsampling: "4:2:0",
                y_stride: 4,
                u_stride: 5,
                v_stride: 6,
                y_len: 7,
                u_len: 8,
                v_len: 9,
            },
            bytes: vec![0xAB, 0xCD],
        };
        let reply = frame.into_reply(77);
        assert_eq!(reply.len(), 2);
        assert_eq!(reply[0].0, FrameKind::Control);
        assert_eq!(reply[1], (FrameKind::Data, vec![0xAB, 0xCD]));
        let resp: Response = serde_json::from_slice(&reply[0].1).unwrap();
        assert_eq!(resp.id, 77);
        assert!(resp.ok);
        let r = resp.result.unwrap();
        assert_eq!(
            r,
            serde_json::json!({"width": 1, "height": 2, "bit_depth": 3, "chroma_subsampling": "4:2:0",
                "y_stride": 4, "u_stride": 5, "v_stride": 6, "y_len": 7, "u_len": 8, "v_len": 9})
        );
    }

    /// Ground-truth pin: byte values independently verified against `bitvue-cli`'s
    /// `decode --dump` output for the same frame (`0f 10 10 10 d5 d5 d6 d6 ...`). Also pins the
    /// real bug this test would have caught: reporting dav1d's *source* stride (384, with
    /// padding) instead of the tightly-packed extraction stride (320 == width) made every row
    /// after the first read from the wrong offset, producing a badly garbled image even though
    /// the underlying decoded bytes were already correct.
    #[test]
    fn frame_zero_matches_cli_ground_truth_and_uses_a_tightly_packed_stride() {
        let frame = get_decoded_frame_yuv(AV1_IVF_FIXTURE, 0).unwrap();

        assert_eq!(frame.descriptor.width, 320);
        assert_eq!(frame.descriptor.height, 240);
        assert_eq!(
            frame.descriptor.y_stride, frame.descriptor.width as usize,
            "y_plane is tightly packed (no dav1d row padding survives extraction) -- \
             y_stride must equal width, not dav1d's source picture stride"
        );
        assert_eq!(
            frame.descriptor.y_len,
            frame.descriptor.width as usize * frame.descriptor.height as usize
        );

        let y = &frame.bytes[..frame.descriptor.y_len];
        assert_eq!(
            &y[..16],
            &[15, 16, 16, 16, 213, 213, 214, 214, 17, 17, 17, 17, 212, 212, 212, 212],
        );
    }

    #[test]
    fn out_of_range_frame_index_is_a_real_error() {
        let result = get_decoded_frame_yuv(AV1_IVF_FIXTURE, 999_999);
        assert!(result.is_err());
    }

    // -- get_thumbnails ----------------------------------------------------------------------

    #[test]
    fn get_thumbnails_returns_one_real_decodable_png_per_requested_index() {
        let results =
            get_thumbnails(AV1_IVF_FIXTURE, &[0, 5, 10], 120, &AtomicBool::new(false)).unwrap();
        assert_eq!(results.len(), 3);

        let mut by_index: Vec<&ThumbnailResult> = results.iter().collect();
        by_index.sort_by_key(|t| t.frame_index);
        assert_eq!(
            by_index.iter().map(|t| t.frame_index).collect::<Vec<_>>(),
            vec![0, 5, 10]
        );

        for thumb in &results {
            assert_eq!(thumb.width, 120, "target_width should be honored exactly");
            assert!(thumb.height > 0);
            let prefix = "data:image/png;base64,";
            assert!(
                thumb.data_url.starts_with(prefix),
                "expected a PNG data URL, got: {}...",
                &thumb.data_url[..prefix.len().min(thumb.data_url.len())]
            );

            // Round-trip through a real PNG decoder to prove this isn't just a string that
            // happens to start with the right prefix -- it must actually decode.
            use base64::{engine::general_purpose::STANDARD, Engine as _};
            let png_bytes = STANDARD.decode(&thumb.data_url[prefix.len()..]).unwrap();
            let decoded = image::load_from_memory(&png_bytes).unwrap();
            assert_eq!(decoded.width(), thumb.width);
            assert_eq!(decoded.height(), thumb.height);
        }
    }

    #[test]
    fn get_thumbnails_empty_request_returns_empty_not_an_error() {
        let results = get_thumbnails(AV1_IVF_FIXTURE, &[], 120, &AtomicBool::new(false)).unwrap();
        assert!(results.is_empty());
    }

    #[test]
    fn get_thumbnails_out_of_range_index_is_a_real_error() {
        let result = get_thumbnails(AV1_IVF_FIXTURE, &[0, 999_999], 120, &AtomicBool::new(false));
        assert!(matches!(result, Err(GetThumbnailsError::Other(_))));
    }

    #[test]
    fn get_thumbnails_stops_early_when_already_cancelled() {
        // Real cancellation-checkpoint test (UIX-ASYNC-006 regression guard): a flag that's
        // already set before the call starts must make the very first per-packet checkpoint bail
        // out instead of decoding the whole batch, and it must be reported as `Cancelled`, not a
        // generic failure.
        let cancelled = AtomicBool::new(true);
        let result = get_thumbnails(AV1_IVF_FIXTURE, &[0, 5, 10], 120, &cancelled);
        assert!(matches!(result, Err(GetThumbnailsError::Cancelled)));
    }

    #[test]
    fn get_thumbnails_command_end_to_end_returns_real_png_data_urls() {
        let core = Core::new();
        open_real_fixture(&core, "A");

        let response = crate::dispatch(
            &core,
            &Request {
                id: 210,
                method: "get_thumbnails".to_string(),
                params: serde_json::json!({"stream": "A", "frame_indices": [0, 3, 7]}),
            },
        );
        assert!(response.ok, "expected ok response, got {response:?}");
        let results = response.result.unwrap();
        let results = results.as_array().unwrap();
        assert_eq!(results.len(), 3);
        for thumb in results {
            assert_eq!(thumb["success"], true);
            assert_eq!(thumb["width"], 120, "default target_width should be 120");
            assert!(thumb["height"].as_u64().unwrap() > 0);
            let data_url = thumb["thumbnail_data"].as_str().unwrap();
            assert!(data_url.starts_with("data:image/png;base64,"));
        }
    }

    #[test]
    fn get_thumbnails_command_honors_a_custom_target_width() {
        let core = Core::new();
        open_real_fixture(&core, "A");

        let response = crate::dispatch(
            &core,
            &Request {
                id: 211,
                method: "get_thumbnails".to_string(),
                params: serde_json::json!({"stream": "A", "frame_indices": [0], "target_width": 60}),
            },
        );
        assert!(response.ok);
        let results = response.result.unwrap();
        assert_eq!(results[0]["width"], 60);
    }

    /// #569: 0 and 1 used to panic (a 0px-tall PNG), and a huge width killed the whole sidecar
    /// with an allocation abort. The sidecar must answer, and keep answering afterwards.
    #[test]
    fn get_thumbnails_command_rejects_an_unusable_target_width_and_keeps_serving() {
        let core = Core::new();
        open_real_fixture(&core, "A");

        for width in [0u64, 4097, 100_000, 10_000_000, u32::MAX as u64] {
            let response = crate::dispatch(
                &core,
                &Request {
                    id: 213,
                    method: "get_thumbnails".to_string(),
                    params: serde_json::json!({"stream": "A", "frame_indices": [0], "target_width": width}),
                },
            );
            assert!(!response.ok, "target_width {width} was accepted");
            let error = response.error.unwrap();
            assert_eq!(
                error.code,
                WireErrorCode::InvalidData,
                "target_width {width}"
            );
            assert!(error.message.contains("target_width"), "{}", error.message);
        }

        // 1px wide is legal; the height is kept at one pixel instead of rounding down to zero.
        let response = crate::dispatch(
            &core,
            &Request {
                id: 214,
                method: "get_thumbnails".to_string(),
                params: serde_json::json!({"stream": "A", "frame_indices": [0], "target_width": 1}),
            },
        );
        assert!(response.ok, "{response:?}");
        let thumb = &response.result.unwrap()[0];
        assert_eq!(
            (thumb["width"].as_u64(), thumb["height"].as_u64()),
            (Some(1), Some(1))
        );
    }

    #[test]
    fn the_thumbnail_width_limit_is_inclusive_and_a_tall_narrow_source_is_checked_too() {
        assert!(check_thumbnail_width(1).is_ok());
        assert!(check_thumbnail_width(MAX_THUMBNAIL_EDGE).is_ok());
        assert!(check_thumbnail_width(0).is_err());
        assert!(check_thumbnail_width(MAX_THUMBNAIL_EDGE + 1).is_err());
        // The same width is fine for a wide frame and not for a 1px-wide, very tall one.
        assert!(check_thumbnail_height(1920, 1080, 120).is_ok());
        assert!(check_thumbnail_height(1, 65_536, 120).is_err());
        // Exactly at the limit passes, one pixel over does not.
        assert!(check_thumbnail_height(1, MAX_THUMBNAIL_EDGE, 1).is_ok());
        assert!(check_thumbnail_height(1, MAX_THUMBNAIL_EDGE + 1, 1).is_err());
    }

    #[test]
    fn get_thumbnails_command_out_of_range_index_is_a_wire_error() {
        let core = Core::new();
        open_real_fixture(&core, "A");

        let response = crate::dispatch(
            &core,
            &Request {
                id: 212,
                method: "get_thumbnails".to_string(),
                params: serde_json::json!({"stream": "A", "frame_indices": [999_999]}),
            },
        );
        assert!(!response.ok);
        assert_eq!(response.error.unwrap().code, WireErrorCode::FrameNotFound);
    }

    #[test]
    fn get_thumbnails_command_stream_not_open_returns_not_found() {
        let core = Core::new();
        let response = crate::dispatch(
            &core,
            &Request {
                id: 213,
                method: "get_thumbnails".to_string(),
                params: serde_json::json!({"stream": "A", "frame_indices": [0]}),
            },
        );
        assert!(!response.ok);
        assert_eq!(response.error.unwrap().code, WireErrorCode::NotFound);
    }
}
