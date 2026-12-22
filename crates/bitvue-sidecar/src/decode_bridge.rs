//! Pixel-decode bridge backing the `get_decoded_frame_yuv` and `get_thumbnails` commands.
//!
//! Lives in `bitvue-sidecar`, not `bitvue-indexer` -- `bitvue-indexer`'s crate doc explicitly
//! scopes it to "no pixel decode" (metadata-indexing only). The sidecar is the orchestration
//! layer that's allowed to depend on both `bitvue-av1-codec` (IVF framing) and `bitvue-decode`
//! (dav1d) directly, the same way it already depends on `bitvue-indexer` for metadata.
//!
//! The commands decode through forward cursors (`decode_session`): the data plane's per-stream
//! sessions, and a cursor of their own for the compare/debug-YUV paths (#832), so walking a
//! stream decodes each packet once. [`get_decoded_frame_yuv`] here is the from-scratch decode
//! (stream start up to the target, same approach `bitvue-cli`'s `--yuv-dump` uses) those must
//! equal, kept for the tests. `get_thumbnails` batches: one decode pass captures every requested
//! index up to the batch's max.

use crate::decode_feed::{FeedError, FrameFeed};
use bitvue_decode::decoder::ChromaFormat;
use bitvue_decode::DecodedFrame;
use bitvue_engine::{CachedFrame, Thumbnail, ThumbnailCache};
use bitvue_protocol::{FrameKind, Response};
use std::collections::HashSet;
use std::sync::atomic::AtomicBool;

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

/// Frame `frame_index` decoded from the stream start: the reference every cursor-continued
/// decode (`decode_session`) must equal. The commands decode through cursors (#832), so only the
/// tests call this.
#[cfg(test)]
pub fn get_decoded_frame_yuv(data: &[u8], frame_index: usize) -> Result<DecodedYuvFrame, String> {
    let mut feed = FrameFeed::open(data)?;
    if frame_index >= feed.packet_count() {
        return Err(format!(
            "frame_index {frame_index} out of range (stream has {} frames)",
            feed.packet_count()
        ));
    }
    while let Some((index, frame)) = feed.next_frame(None).map_err(|e| e.to_string())? {
        if index == frame_index {
            return Ok(to_wire(&frame));
        }
    }
    Err(format!(
        "decoder produced only {} frame(s), needed index {frame_index}",
        feed.decoded()
    ))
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
    // a badly garbled image (each row read from the wrong offset). The width is the one
    // `bitvue-decode` extracts chroma with, rounded up for an odd picture (#757).
    let (chroma_width, _) = frame
        .chroma_format
        .plane_dims(frame.width as usize, frame.height as usize);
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

/// A requested index the batch has no thumbnail for, and why: the decoder failed at or before
/// its picture (#756), or the stream ended with fewer pictures than packets (#755).
#[derive(Debug, Clone, PartialEq)]
pub struct ThumbnailFailure {
    pub frame_index: usize,
    pub error: String,
}

/// One batch's answer: every requested index exactly once, either in `thumbnails` or in
/// `failures`, each list in ascending index order. Every thumbnail comes before the first
/// failure (decoding stops at the first failure), so the two together are in index order too.
#[derive(Default)]
pub struct ThumbnailBatch {
    pub thumbnails: Vec<ThumbnailResult>,
    pub failures: Vec<ThumbnailFailure>,
}

#[cfg(test)]
impl ThumbnailBatch {
    /// The thumbnails of a batch expected to answer every index.
    fn all_ok(self) -> Vec<ThumbnailResult> {
        assert_eq!(self.failures, [], "expected no failed index");
        self.thumbnails
    }
}

/// Decodes once, capturing a thumbnail at every requested index along the way, rather than one
/// full decode pass per index (`frame_indices` is typically a batch of up to
/// `THUMBNAIL_BATCH_SIZE` -- see `frontend/constants/ui.ts`). `target_width` matches
/// `ThumbnailCache::default()`'s 120px (`THUMBNAIL_SIZE.WIDTH` on the frontend) unless overridden.
///
/// A decode failure part-way does not fail the batch: the thumbnails made before it are kept
/// and every index not reached yet is a [`ThumbnailFailure`] with the decode error (#756). An
/// index within the packet count that no picture ever answers (packets that show nothing, such
/// as a lone temporal delimiter) is a failure with `get_decoded_frame_yuv`'s message for the
/// same index (#755). Only problems with the request itself -- its width, the container, an
/// index past the packet count, a frame too tall at that width -- and a cancel fail the batch.
pub fn get_thumbnails(
    data: &[u8],
    frame_indices: &[usize],
    target_width: u32,
    cancel_flag: &AtomicBool,
) -> Result<ThumbnailBatch, GetThumbnailsError> {
    check_thumbnail_width(target_width)?;
    let mut feed = FrameFeed::open(data).map_err(GetThumbnailsError::Other)?;
    let wanted: HashSet<usize> = frame_indices.iter().copied().collect();
    let max_wanted = match wanted.iter().max() {
        Some(&m) => m,
        None => return Ok(ThumbnailBatch::default()),
    };
    if max_wanted >= feed.packet_count() {
        return Err(GetThumbnailsError::Other(format!(
            "frame_index {max_wanted} out of range (stream has {} frames)",
            feed.packet_count()
        )));
    }

    let mut results = Vec::with_capacity(wanted.len());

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

    // The feed checks `cancel_flag` before each packet and before the end-of-stream drain:
    // each is a real AV1 decode, and a batch can be a whole filmstrip re-decoded from the start
    // of the stream (see module doc), so it is worth being cancellable mid-batch.
    /// Why the decode loop ended before `max_wanted`; `None` when it reached it.
    enum Stop {
        EndOfStream,
        Failed(String),
    }
    let stopped = loop {
        match feed.next_frame(Some(cancel_flag)) {
            Ok(Some((index, frame))) => {
                capture(&frame, index, &mut results)?;
                if index == max_wanted {
                    break None;
                }
            }
            Ok(None) => break Some(Stop::EndOfStream),
            Err(FeedError::Cancelled) => return Err(GetThumbnailsError::Cancelled),
            Err(e) => break Some(Stop::Failed(e.to_string())),
        }
    };

    // Every wanted index from the first picture not handed out on: each one below it got its
    // thumbnail along the way.
    let produced = feed.decoded();
    let mut missing: Vec<usize> = match stopped {
        None => Vec::new(),
        Some(_) => wanted.into_iter().filter(|&i| i >= produced).collect(),
    };
    missing.sort_unstable();
    let failures = missing
        .into_iter()
        .map(|frame_index| ThumbnailFailure {
            frame_index,
            error: match &stopped {
                Some(Stop::Failed(message)) => message.clone(),
                _ => {
                    format!("decoder produced only {produced} frame(s), needed index {frame_index}")
                }
            },
        })
        .collect();

    Ok(ThumbnailBatch {
        thumbnails: results,
        failures,
    })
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
    use bitvue_protocol::{Response, WireErrorCode};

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

    // Thumbnails are decoded pictures: none for a codec this build has no decoder for.
    if let Some(codec) = crate::command_support::indexed_codec(core, stream) {
        if !crate::command_support::decoder_available(&codec) {
            return crate::command_support::wire_failure(
                request.id,
                WireErrorCode::UnsupportedCodec,
                format!("No decoder for {codec} in this build"),
            );
        }
    }

    let data = crate::command_support::read_all(&byte_cache);

    let target_width = params.target_width.unwrap_or(DEFAULT_THUMBNAIL_WIDTH);
    match get_thumbnails(data, &params.frame_indices, target_width, cancel_flag) {
        Ok(batch) => {
            // A failed index keeps the success shape (empty data, zero size) plus `error`, so a
            // reader that only checks `success` needs nothing new.
            let json_results: Vec<serde_json::Value> = batch
                .thumbnails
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
                .chain(batch.failures.into_iter().map(|f| {
                    serde_json::json!({
                        "frame_index": f.frame_index,
                        "thumbnail_data": "",
                        "width": 0,
                        "height": 0,
                        "success": false,
                        "error": f.error,
                    })
                }))
                .collect();
            Response::success(request.id, serde_json::json!(json_results))
        }
        Err(GetThumbnailsError::Cancelled) => {
            crate::command_support::wire_failure(request.id, WireErrorCode::Cancelled, "cancelled")
        }
        Err(GetThumbnailsError::InvalidArgument(message)) => {
            crate::command_support::wire_failure(request.id, WireErrorCode::InvalidData, message)
        }
        Err(GetThumbnailsError::Other(message)) => {
            crate::command_support::wire_failure(request.id, WireErrorCode::FrameNotFound, message)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{open_fixture_bytes, open_real_fixture};
    use bitvue_av1_codec::ivf::parse_ivf_frames;
    use bitvue_decode::Av1Decoder;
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
        let results = get_thumbnails(AV1_IVF_FIXTURE, &[0, 5, 10], 120, &AtomicBool::new(false))
            .unwrap()
            .all_ok();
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
        let results = get_thumbnails(AV1_IVF_FIXTURE, &[], 120, &AtomicBool::new(false))
            .unwrap()
            .all_ok();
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
        let _fixture = open_real_fixture(&core, "A");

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
        let _fixture = open_real_fixture(&core, "A");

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
        let _fixture = open_real_fixture(&core, "A");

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
        let _fixture = open_real_fixture(&core, "A");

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

    // -- #572: layout, differential, boundaries, error injection ---------------------------

    use bitvue_decode::FrameType;
    use std::sync::Arc;

    const TESTSRC2: &[u8] = include_bytes!("../../../test_data/av1_aomenc_testsrc2.ivf");

    /// Every picture of `data` from one uninterrupted decode -- the oracle the per-request
    /// replay must match.
    fn decode_all(data: &[u8]) -> Vec<DecodedFrame> {
        let (_hdr, frames) = parse_ivf_frames(data).unwrap();
        let mut dec = Av1Decoder::new().unwrap();
        let mut out = Vec::new();
        for f in &frames {
            dec.send_data_owned(f.data.clone(), f.timestamp as i64)
                .unwrap();
            while let Ok(frame) = dec.get_frame() {
                out.push(frame);
            }
        }
        dec.drain_decoder_frames(&mut out).unwrap();
        out
    }

    fn planes_of(frame: &DecodedFrame) -> Vec<u8> {
        let mut bytes = frame.y_plane.to_vec();
        bytes.extend_from_slice(frame.u_plane.as_deref().unwrap_or(&[]));
        bytes.extend_from_slice(frame.v_plane.as_deref().unwrap_or(&[]));
        bytes
    }

    fn png_pixels(data_url: &str) -> image::RgbImage {
        use base64::{engine::general_purpose::STANDARD, Engine as _};
        let b64 = data_url
            .strip_prefix("data:image/png;base64,")
            .expect("a PNG data URL");
        let png = STANDARD.decode(b64).unwrap();
        assert_eq!(
            image::guess_format(&png).unwrap(),
            image::ImageFormat::Png,
            "the bytes are a PNG"
        );
        image::load_from_memory(&png).unwrap().to_rgb8()
    }

    fn no_cancel() -> AtomicBool {
        AtomicBool::new(false)
    }

    fn other_message<T>(result: Result<T, GetThumbnailsError>) -> String {
        match result {
            Err(GetThumbnailsError::Other(message)) => message,
            Err(e) => panic!("expected Other, got {e:?}"),
            Ok(_) => panic!("expected Other, got Ok"),
        }
    }

    /// `[f0, temporal delimiter, f1]`: three packets, two pictures.
    fn stream_with_a_packet_that_shows_nothing() -> Vec<u8> {
        let (_hdr, frames) = parse_ivf_frames(AV1_IVF_FIXTURE).unwrap();
        crate::test_support::ivf_of_chunks(&[&frames[0].data, &[0x12, 0x00], &frames[1].data])
    }

    /// Exhaustive over the chroma formats, at even, odd and 1px widths: the descriptor names
    /// the format, the strides are the tightly packed plane widths (never dav1d's source
    /// strides), the lengths are the planes' and the bytes are Y, then U, then V.
    #[test]
    fn to_wire_lays_out_every_chroma_format() {
        let cases = [
            (ChromaFormat::Yuv420, "420", 2usize, 2usize),
            (ChromaFormat::Yuv422, "422", 2, 1),
            (ChromaFormat::Yuv444, "444", 1, 1),
            (ChromaFormat::Monochrome, "420", 0, 0),
        ];
        for (format, name, x_div, y_div) in cases {
            for (width, height) in [(1u32, 1u32), (2, 2), (3, 5), (194, 72), (320, 240)] {
                let (w, h) = (width as usize, height as usize);
                // rounded up: an odd last column/row has its own chroma sample (#757)
                let (cw, ch) = match x_div {
                    0 => (0, 0),
                    _ => (w.div_ceil(x_div), h.div_ceil(y_div)),
                };
                let y: Arc<[u8]> = (0..w * h).map(|i| (i % 251) as u8).collect();
                let chroma = |base: u8| -> Option<Arc<[u8]>> {
                    (x_div != 0).then(|| vec![base; cw * ch].into())
                };
                let frame = DecodedFrame {
                    width,
                    height,
                    bit_depth: 8,
                    y_plane: y.clone(),
                    y_stride: 999,
                    u_plane: chroma(0xA0),
                    u_stride: 998,
                    v_plane: chroma(0xB0),
                    v_stride: 997,
                    timestamp: 0,
                    frame_type: Some(FrameType::Key),
                    qp_avg: None,
                    chroma_format: format,
                };
                let wire = to_wire(&frame);
                let d = wire.descriptor;
                let case = format!("{format:?} {width}x{height}");
                assert_eq!(
                    (d.width, d.height, d.bit_depth),
                    (width, height, 8),
                    "{case}"
                );
                assert_eq!(d.chroma_subsampling, name, "{case}");
                assert_eq!((d.y_stride, d.u_stride, d.v_stride), (w, cw, cw), "{case}");
                assert_eq!(
                    (d.y_len, d.u_len, d.v_len),
                    (w * h, cw * ch, cw * ch),
                    "{case}"
                );
                let mut expected = y.to_vec();
                expected.extend(std::iter::repeat_n(0xA0, cw * ch));
                expected.extend(std::iter::repeat_n(0xB0, cw * ch));
                assert_eq!(wire.bytes, expected, "{case}");
            }
        }
    }

    /// Differential: replaying from the first packet for every index gives the same planes as
    /// one uninterrupted decode, frame by frame, up to and including the last one.
    #[test]
    fn every_frame_matches_one_uninterrupted_decode() {
        let oracle = decode_all(TESTSRC2);
        assert_eq!(oracle.len(), 12);
        for (index, expected) in oracle.iter().enumerate() {
            let frame = get_decoded_frame_yuv(TESTSRC2, index).unwrap();
            assert_eq!(frame.bytes, planes_of(expected), "frame {index}");
            assert_eq!(
                (frame.descriptor.width, frame.descriptor.height),
                (expected.width, expected.height)
            );
        }
    }

    /// Fixtures of other sizes (widths that are not multiples of 8, an odd width and height,
    /// superres, palette, lossless, film grain): the descriptor's planes add up to exactly the
    /// bytes sent, each plane is its stride times its height, and both chroma planes share one
    /// shape.
    #[test]
    fn the_descriptor_describes_the_bytes_for_every_fixture_shape() {
        let fixtures: [(&str, &[u8], u32, u32); 6] = [
            (
                "33x17",
                include_bytes!("../../../test_data/av1_aomenc_33x17_420.ivf"),
                33,
                17,
            ),
            (
                "194x72",
                include_bytes!("../../../test_data/av1_aomenc_194x72.ivf"),
                194,
                72,
            ),
            (
                "114x136",
                include_bytes!("../../../test_data/av1_aomenc_114x136_palette.ivf"),
                114,
                136,
            ),
            (
                "superres",
                include_bytes!("../../../test_data/av1_aomenc_superres12.ivf"),
                352,
                288,
            ),
            (
                "lossless",
                include_bytes!("../../../test_data/av1_aomenc_lossless_testsrc2.ivf"),
                128,
                128,
            ),
            (
                "filmgrain",
                include_bytes!("../../../test_data/av1_aomenc_filmgrain.ivf"),
                352,
                288,
            ),
        ];
        for (name, data, width, height) in fixtures {
            let (_hdr, packets) = parse_ivf_frames(data).unwrap();
            let last = packets.len() - 1;
            for index in [0, last] {
                let d = get_decoded_frame_yuv(data, index).unwrap();
                let desc = d.descriptor;
                let (w, h) = (width as usize, height as usize);
                assert_eq!(
                    (desc.width, desc.height),
                    (width, height),
                    "{name}[{index}]"
                );
                assert_eq!((desc.chroma_subsampling, desc.bit_depth), ("420", 8));
                assert_eq!((desc.y_stride, desc.y_len), (w, w * h), "{name}[{index}]");
                let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
                assert_eq!(
                    (desc.u_stride, desc.u_len, desc.v_stride, desc.v_len),
                    (cw, cw * ch, cw, cw * ch),
                    "{name}[{index}]"
                );
                assert_eq!(d.bytes.len(), desc.y_len + desc.u_len + desc.v_len);
            }
        }
    }

    /// Every way `get_decoded_frame_yuv` refuses says why: an unreadable container, an index
    /// past the packets (at the boundary and at `usize::MAX`), packets that show no picture
    /// (the end-of-stream drain finds none either) and a packet the decoder rejects. The frames
    /// before a rejected packet still decode.
    #[test]
    fn decoded_frame_errors_name_their_cause() {
        let err = |data: &[u8], index| get_decoded_frame_yuv(data, index).unwrap_err();
        assert_eq!(
            err(b"nope", 0),
            "IVF parse error: Insufficient data: needed 32 bytes, available 4"
        );
        assert_eq!(
            err(b"", 0),
            "IVF parse error: Insufficient data: needed 32 bytes, available 0"
        );
        assert_eq!(
            err(&TESTSRC2[..32], 0),
            "frame_index 0 out of range (stream has 0 frames)"
        );
        assert!(get_decoded_frame_yuv(TESTSRC2, 11).is_ok());
        for index in [12, 13, usize::MAX] {
            assert_eq!(
                err(TESTSRC2, index),
                format!("frame_index {index} out of range (stream has 12 frames)")
            );
        }

        let shows_nothing = stream_with_a_packet_that_shows_nothing();
        assert!(get_decoded_frame_yuv(&shows_nothing, 1).is_ok());
        assert_eq!(
            err(&shows_nothing, 2),
            "decoder produced only 2 frame(s), needed index 2"
        );
        let delimiters = crate::test_support::ivf_of_chunks(&[&[0x12, 0x00], &[0x12, 0x00]]);
        assert_eq!(
            err(&delimiters, 1),
            "decoder produced only 0 frame(s), needed index 1"
        );

        let undecodable = crate::test_support::stream_with_an_undecodable_frame();
        assert_eq!(
            get_decoded_frame_yuv(&undecodable, 0).unwrap().bytes,
            planes_of(&decode_all(AV1_IVF_FIXTURE)[..1][0])
        );
        let message = err(&undecodable, 1);
        assert!(message.starts_with("decode send: "), "{message}");
    }

    /// A `show_existing_frame` packet is a picture of its own: index 1 is the key frame again.
    #[test]
    fn a_show_existing_frame_packet_is_its_own_index() {
        let (_hdr, frames) = parse_ivf_frames(AV1_IVF_FIXTURE).unwrap();
        let stream = crate::test_support::ivf_of_chunks(&[
            &frames[0].data,
            crate::test_support::SHOW_EXISTING_SLOT_0,
        ]);
        let key = get_decoded_frame_yuv(&stream, 0).unwrap();
        let shown_again = get_decoded_frame_yuv(&stream, 1).unwrap();
        assert_eq!(shown_again.bytes, key.bytes);
        let thumbs = get_thumbnails(&stream, &[1, 0], 40, &no_cancel())
            .unwrap()
            .all_ok();
        assert_eq!(
            thumbs.iter().map(|t| t.frame_index).collect::<Vec<_>>(),
            [0, 1]
        );
        assert_eq!(thumbs[0].data_url, thumbs[1].data_url);
    }

    /// Metamorphic: a batch answers each distinct index once, in decode order, whatever the
    /// order and repeats of the request, and each answer is the one asking alone would give.
    #[test]
    fn a_batch_answers_each_index_once_in_decode_order_as_if_asked_alone() {
        let batch = get_thumbnails(TESTSRC2, &[10, 0, 5, 5, 0, 11], 48, &no_cancel())
            .unwrap()
            .all_ok();
        assert_eq!(
            batch.iter().map(|t| t.frame_index).collect::<Vec<_>>(),
            [0, 5, 10, 11]
        );
        for thumb in &batch {
            let alone = get_thumbnails(TESTSRC2, &[thumb.frame_index], 48, &no_cancel())
                .unwrap()
                .all_ok();
            assert_eq!(alone.len(), 1);
            assert_eq!(
                alone[0].data_url, thumb.data_url,
                "frame {}",
                thumb.frame_index
            );
            assert_eq!((alone[0].width, alone[0].height), (48, 36));
        }
        assert_ne!(
            batch[0].data_url, batch[1].data_url,
            "different frames differ"
        );
    }

    /// Identity: at the source's own width the thumbnail is the decoded frame's RGB, pixel for
    /// pixel (the downscale is 1:1), for the first frame and an inter frame.
    #[test]
    fn a_thumbnail_at_the_source_width_is_the_decoded_frame() {
        let oracle = decode_all(TESTSRC2);
        let thumbs = get_thumbnails(TESTSRC2, &[0, 7], 320, &no_cancel())
            .unwrap()
            .all_ok();
        for thumb in &thumbs {
            assert_eq!((thumb.width, thumb.height), (320, 240));
            let pixels = png_pixels(&thumb.data_url);
            assert_eq!(pixels.dimensions(), (320, 240));
            assert_eq!(
                pixels.into_raw(),
                bitvue_decode::yuv_to_rgb(&oracle[thumb.frame_index]),
                "frame {}",
                thumb.frame_index
            );
        }
    }

    /// Boundary values of `target_width` on a 4:3 source: the PNG is exactly
    /// `target_width x max(1, target_width * 3 / 4)`, from 1px up to the limit.
    #[test]
    fn the_thumbnail_size_follows_the_aspect_ratio_at_every_width_boundary() {
        for width in [
            1u32,
            2,
            3,
            4,
            5,
            119,
            120,
            121,
            319,
            320,
            321,
            4095,
            MAX_THUMBNAIL_EDGE,
        ] {
            let thumbs = get_thumbnails(TESTSRC2, &[0], width, &no_cancel())
                .unwrap()
                .all_ok();
            let expected = (width, (width * 3 / 4).max(1));
            assert_eq!(
                (thumbs[0].width, thumbs[0].height),
                expected,
                "width {width}"
            );
            assert_eq!(png_pixels(&thumbs[0].data_url).dimensions(), expected);
        }
    }

    /// The checks run in a fixed order -- width, container, empty request, range, then the
    /// cancel flag -- and each failure says which.
    #[test]
    fn thumbnail_refusals_come_in_order_with_their_messages() {
        let cancelled = AtomicBool::new(true);
        for width in [0, MAX_THUMBNAIL_EDGE + 1] {
            match get_thumbnails(b"nope", &[999], width, &cancelled) {
                Err(GetThumbnailsError::InvalidArgument(message)) => assert_eq!(
                    message,
                    format!("target_width {width} is out of range (1..=4096)")
                ),
                other => panic!("width {width}: {:?}", other.err()),
            }
        }
        assert_eq!(
            other_message(get_thumbnails(b"nope", &[999], 120, &cancelled)),
            "IVF parse error: Insufficient data: needed 32 bytes, available 4"
        );
        assert!(get_thumbnails(TESTSRC2, &[], 120, &cancelled)
            .unwrap()
            .all_ok()
            .is_empty());
        assert_eq!(
            other_message(get_thumbnails(TESTSRC2, &[3, 12, 3], 120, &cancelled)),
            "frame_index 12 out of range (stream has 12 frames)"
        );
        assert_eq!(
            other_message(get_thumbnails(TESTSRC2, &[usize::MAX], 120, &no_cancel())),
            format!(
                "frame_index {} out of range (stream has 12 frames)",
                usize::MAX
            )
        );
        assert!(matches!(
            get_thumbnails(TESTSRC2, &[11], 120, &cancelled),
            Err(GetThumbnailsError::Cancelled)
        ));
    }

    /// A batch as `(thumbnail indices, (failed index, error) pairs)`, after checking every
    /// thumbnail against the clean fixture's thumbnail at the same index (differential oracle:
    /// the streams below are prefixes of the fixture's frames, with packets that show nothing
    /// or fail in between).
    fn outcome(batch: ThumbnailBatch) -> (Vec<usize>, Vec<(usize, String)>) {
        for thumb in &batch.thumbnails {
            let clean = get_thumbnails(AV1_IVF_FIXTURE, &[thumb.frame_index], 40, &no_cancel())
                .unwrap()
                .all_ok();
            assert_eq!(thumb.data_url, clean[0].data_url, "#{}", thumb.frame_index);
        }
        (
            batch.thumbnails.iter().map(|t| t.frame_index).collect(),
            batch
                .failures
                .into_iter()
                .map(|f| (f.frame_index, f.error))
                .collect(),
        )
    }

    /// The fixture's packets `0..n` and `stream_with_an_undecodable_frame`'s rejected packet.
    fn fixture_packets_and_a_rejected_one(n: usize) -> (Vec<Vec<u8>>, Vec<u8>) {
        let (_hdr, frames) = parse_ivf_frames(AV1_IVF_FIXTURE).unwrap();
        let undecodable = crate::test_support::stream_with_an_undecodable_frame();
        let (_hdr, bad) = parse_ivf_frames(&undecodable).unwrap();
        (
            frames[..n].iter().map(|f| f.data.clone()).collect(),
            bad[1].data.clone(),
        )
    }

    const TD: &[u8] = &[0x12, 0x00];

    /// #756, error injection: a packet the decoder rejects no longer fails the batch. The
    /// thumbnails before it are kept and every requested index from it on is a failure with
    /// the send error -- the rejected index first, last or in the middle of the batch, a batch
    /// of one, and indices behind it that the decoder never got to.
    #[test]
    fn a_rejected_packet_keeps_the_thumbnails_before_it() {
        let (good, bad) = fixture_packets_and_a_rejected_one(2);
        let stream = crate::test_support::ivf_of_chunks(&[&good[0], &bad, &good[1]]);
        let send_error = get_decoded_frame_yuv(&stream, 1).err().unwrap();
        assert!(send_error.starts_with("decode send: "), "{send_error}");
        let failed = |indices: &[usize]| -> Vec<(usize, String)> {
            indices.iter().map(|&i| (i, send_error.clone())).collect()
        };
        let cases: [(&[usize], &[usize], &[usize]); 6] = [
            (&[0, 1], &[0], &[1]),       // the rejected index last
            (&[1, 0, 2], &[0], &[1, 2]), // in the middle
            (&[1], &[], &[1]),           // a batch of one, failing
            (&[2, 1], &[], &[1, 2]),     // the rejected index first
            (&[2], &[], &[2]),           // only an index behind it
            (&[0, 0], &[0], &[]),        // ends before it: never reaches it
        ];
        for (request, thumbs, fails) in cases {
            let batch = get_thumbnails(&stream, request, 40, &no_cancel()).unwrap();
            assert_eq!(
                outcome(batch),
                (thumbs.to_vec(), failed(fails)),
                "{request:?}"
            );
        }
    }

    /// #755: a packet holding only a temporal delimiter shows nothing, so the stream has fewer
    /// pictures than packets. An index past the last picture is a failure with
    /// `get_decoded_frame_yuv`'s message for that index, instead of being left out -- with the
    /// delimiter at the start, in the middle and at the end, and with only delimiters. Index ==
    /// picture count is the first such index; index == packet count is still out of range.
    #[test]
    fn an_index_no_picture_answers_is_a_failure_not_left_out() {
        let (good, _) = fixture_packets_and_a_rejected_one(2);
        let (f0, f1) = (&good[0][..], &good[1][..]);
        let streams: [(&str, Vec<&[u8]>); 4] = [
            ("[TD, f0, f1]", vec![TD, f0, f1]),
            ("[f0, TD, f1]", vec![f0, TD, f1]),
            ("[f0, f1, TD]", vec![f0, f1, TD]),
            ("[TD, TD]", vec![TD, TD]),
        ];
        for (name, chunks) in streams {
            let stream = crate::test_support::ivf_of_chunks(&chunks);
            let pictures = chunks.iter().filter(|c| c.len() > TD.len()).count();
            let packets = chunks.len();
            let request: Vec<usize> = (0..packets).rev().collect();
            let (thumbs, fails) =
                outcome(get_thumbnails(&stream, &request, 40, &no_cancel()).unwrap());
            assert_eq!(thumbs, (0..pictures).collect::<Vec<_>>(), "{name}");
            let want: Vec<(usize, String)> = (pictures..packets)
                .map(|i| {
                    (
                        i,
                        format!("decoder produced only {pictures} frame(s), needed index {i}"),
                    )
                })
                .collect();
            assert_eq!(fails, want, "{name}");
            for (index, message) in &fails {
                assert_eq!(
                    &get_decoded_frame_yuv(&stream, *index).err().unwrap(),
                    message
                );
            }
            // A batch of one at index == picture count.
            let (thumbs, fails) =
                outcome(get_thumbnails(&stream, &[pictures], 40, &no_cancel()).unwrap());
            assert!(thumbs.is_empty(), "{name}");
            assert_eq!(fails.len(), usize::from(pictures < packets), "{name}");
            assert_eq!(
                other_message(get_thumbnails(&stream, &[0, packets], 40, &no_cancel())),
                format!("frame_index {packets} out of range (stream has {packets} frames)"),
                "{name}"
            );
        }
    }

    proptest::proptest! {
        #![proptest_config(proptest::prelude::ProptestConfig::with_cases(24))]

        /// Property over streams made of the fixture's first `pictures` frames with temporal
        /// delimiter packets inserted anywhere, optionally a packet the decoder rejects, and
        /// any request within the packet count: every requested index is answered exactly once,
        /// in index order; a thumbnail is the clean fixture's frame; a failure carries exactly
        /// the error `get_decoded_frame_yuv` gives for that index; and the thumbnails are
        /// exactly the requested indices below the first one without a picture.
        #[test]
        fn proptest_every_index_is_a_true_thumbnail_or_the_single_frame_error(
            pictures in 1usize..=3,
            delimiters in proptest::collection::vec(0usize..=3, 0..=3),
            rejected_at in proptest::option::of(0usize..=3),
            picks in proptest::collection::vec(0usize..64, 0..=5),
        ) {
            let (good, bad) = fixture_packets_and_a_rejected_one(pictures);
            let mut chunks: Vec<&[u8]> = good.iter().map(|g| &g[..]).collect();
            for &at in &delimiters {
                chunks.insert(at.min(chunks.len()), TD);
            }
            if let Some(at) = rejected_at {
                chunks.insert(at.min(chunks.len()), &bad);
            }
            let stream = crate::test_support::ivf_of_chunks(&chunks);
            let request: Vec<usize> = picks.iter().map(|p| p % chunks.len()).collect();

            let (thumbs, fails) =
                outcome(get_thumbnails(&stream, &request, 40, &no_cancel()).unwrap());
            let mut wanted = request.clone();
            wanted.sort_unstable();
            wanted.dedup();
            let answered: Vec<usize> =
                thumbs.iter().copied().chain(fails.iter().map(|f| f.0)).collect();
            proptest::prop_assert_eq!(&answered, &wanted);
            for (index, message) in &fails {
                proptest::prop_assert_eq!(
                    &get_decoded_frame_yuv(&stream, *index).err().unwrap(),
                    message
                );
            }
            for &index in &thumbs {
                proptest::prop_assert!(get_decoded_frame_yuv(&stream, index).is_ok());
            }
        }
    }

    /// The height limit's message names the frame, the width and the height it would have
    /// been; a zero source width counts as one pixel instead of dividing by zero.
    #[test]
    fn the_height_limit_names_the_frame_and_treats_a_zero_width_as_one() {
        match check_thumbnail_height(1, 65_536, 120) {
            Err(GetThumbnailsError::InvalidArgument(message)) => assert_eq!(
                message,
                "a 1x65536 frame at target_width 120 would be 7864320 pixels tall (limit 4096)"
            ),
            other => panic!("{other:?}"),
        }
        assert!(check_thumbnail_height(0, MAX_THUMBNAIL_EDGE, 1).is_ok());
        match check_thumbnail_height(0, MAX_THUMBNAIL_EDGE + 1, 1) {
            Err(GetThumbnailsError::InvalidArgument(message)) => assert_eq!(
                message,
                "a 0x4097 frame at target_width 1 would be 4097 pixels tall (limit 4096)"
            ),
            other => panic!("{other:?}"),
        }
        // u32::MAX on every side stays exact in u64 instead of wrapping into range.
        assert!(check_thumbnail_height(1, u32::MAX, u32::MAX).is_err());
        assert!(check_thumbnail_height(u32::MAX, u32::MAX, MAX_THUMBNAIL_EDGE).is_ok());
    }

    /// A valid width can still be refused once the frame is decoded: the 114x136 clip is taller
    /// than wide, so 3435px wide would be 4097px tall. 3434 is the widest it takes.
    #[test]
    fn a_tall_source_refuses_a_width_that_would_make_it_too_tall() {
        let tall: &[u8] = include_bytes!("../../../test_data/av1_aomenc_114x136_palette.ivf");
        match get_thumbnails(tall, &[1], 3435, &no_cancel()) {
            Err(GetThumbnailsError::InvalidArgument(message)) => assert_eq!(
                message,
                "a 114x136 frame at target_width 3435 would be 4097 pixels tall (limit 4096)"
            ),
            other => panic!("{:?}", other.err()),
        }
        assert!(check_thumbnail_height(114, 136, 3434).is_ok());
        let thumbs = get_thumbnails(tall, &[0, 1], 57, &no_cancel())
            .unwrap()
            .all_ok();
        assert_eq!(
            thumbs
                .iter()
                .map(|t| (t.frame_index, t.width, t.height))
                .collect::<Vec<_>>(),
            [(0, 57, 68), (1, 57, 68)]
        );
    }

    proptest::proptest! {
        #![proptest_config(proptest::prelude::ProptestConfig::with_cases(512))]

        /// Against exact u128 arithmetic: the width check accepts exactly `1..=4096`, the
        /// height check exactly the sizes whose scaled height (floored) is at most 4096.
        #[test]
        fn the_size_checks_match_exact_arithmetic(
            src_width in proptest::prop_oneof![0u32..8, proptest::prelude::any::<u32>()],
            src_height in proptest::prelude::any::<u32>(),
            target_width in proptest::prop_oneof![0u32..4100, proptest::prelude::any::<u32>()],
        ) {
            proptest::prop_assert_eq!(
                check_thumbnail_width(target_width).is_ok(),
                (1..=4096).contains(&target_width)
            );
            let height = u128::from(target_width) * u128::from(src_height)
                / u128::from(src_width.max(1));
            proptest::prop_assert_eq!(
                check_thumbnail_height(src_width, src_height, target_width).is_ok(),
                height <= 4096
            );
        }
    }

    /// The command's reply for each kind of failure: the code, the message and the id. A
    /// cancelled run is `CANCELLED`, params that do not fit are `INVALID_DATA`, a stream that
    /// only `B` has open is `NOT_FOUND` for `A`, and an empty container is `FRAME_NOT_FOUND`.
    #[test]
    fn the_command_answers_each_failure_with_its_wire_code() {
        let core = Core::new();
        let _fixture = open_real_fixture(&core, "B");
        let call = |params: serde_json::Value, cancel: bool| {
            get_thumbnails_command(
                &core,
                &Request {
                    id: 41,
                    method: "get_thumbnails".to_string(),
                    params,
                },
                &AtomicBool::new(cancel),
            )
        };
        let failure = |response: bitvue_protocol::Response| {
            assert_eq!(response.id, 41);
            assert!(!response.ok);
            let error = response.error.unwrap();
            (error.code, error.message)
        };

        assert_eq!(
            failure(call(
                serde_json::json!({"stream": "B", "frame_indices": [0]}),
                true
            )),
            (WireErrorCode::Cancelled, "cancelled".to_string())
        );
        assert_eq!(
            failure(call(
                serde_json::json!({"stream": "A", "frame_indices": [0]}),
                false
            )),
            (WireErrorCode::NotFound, "stream not open".to_string())
        );
        assert_eq!(
            failure(call(
                serde_json::json!({"stream": "C", "frame_indices": [0]}),
                false
            )),
            (
                WireErrorCode::InvalidData,
                "unknown stream id: C (expected \"A\" or \"B\")".to_string()
            )
        );
        for params in [
            serde_json::json!({"stream": "B"}),
            serde_json::json!({"stream": "B", "frame_indices": [-1]}),
            serde_json::json!({"stream": "B", "frame_indices": [0], "target_width": -5}),
            serde_json::json!({"frame_indices": [0]}),
        ] {
            let (code, _) = failure(call(params.clone(), false));
            assert_eq!(code, WireErrorCode::InvalidData, "{params}");
        }

        let _fixture = open_fixture_bytes(&core, "A", &AV1_IVF_FIXTURE[..32]);
        assert_eq!(
            failure(call(
                serde_json::json!({"stream": "A", "frame_indices": [0]}),
                false
            )),
            (
                WireErrorCode::FrameNotFound,
                "frame_index 0 out of range (stream has 0 frames)".to_string()
            )
        );
    }

    /// A success is an array with one object per thumbnail carrying exactly the fields the
    /// frontend's `BridgeThumbnailResult` reads; a null `target_width` means the default 120,
    /// and an empty request is an empty array.
    #[test]
    fn the_command_reply_has_exactly_the_frontends_fields() {
        let core = Core::new();
        let _fixture = open_real_fixture(&core, "B");
        let call = |params: serde_json::Value| {
            let response = get_thumbnails_command(
                &core,
                &Request {
                    id: 42,
                    method: "get_thumbnails".to_string(),
                    params,
                },
                &no_cancel(),
            );
            assert_eq!(response.id, 42);
            assert!(response.ok, "{response:?}");
            response.result.unwrap()
        };
        let reply =
            call(serde_json::json!({"stream": "B", "frame_indices": [4, 2], "target_width": null}));
        let items = reply.as_array().unwrap();
        assert_eq!(items.len(), 2);
        for (item, index) in items.iter().zip([2, 4]) {
            let mut keys: Vec<&str> = item
                .as_object()
                .unwrap()
                .keys()
                .map(|k| k.as_str())
                .collect();
            keys.sort_unstable();
            assert_eq!(
                keys,
                [
                    "frame_index",
                    "height",
                    "success",
                    "thumbnail_data",
                    "width"
                ]
            );
            assert_eq!(item["frame_index"], index);
            assert_eq!(
                (item["width"].as_u64(), item["height"].as_u64()),
                (Some(120), Some(90))
            );
            assert_eq!(item["success"], true);
            let direct = get_thumbnails(AV1_IVF_FIXTURE, &[index], 120, &no_cancel())
                .unwrap()
                .all_ok();
            assert_eq!(item["thumbnail_data"], direct[0].data_url.as_str());
        }
        assert_eq!(
            call(serde_json::json!({"stream": "B", "frame_indices": []})),
            serde_json::json!([])
        );
    }

    // -- #822: a decode error is reported with its cause, not as a short stream ---------------

    /// The #822 streams: a first packet holding the key frame and a broken frame, then 0-2
    /// temporal-delimiter packets (so frame index 1 and 2 are in range).
    fn broken_streams() -> Vec<Vec<u8>> {
        use crate::test_support::stream_with_a_broken_second_frame_in_the_first_packet as broken;
        let td: &[u8] = &[0x12, 0x00];
        vec![broken(&[]), broken(&[td]), broken(&[td, td])]
    }

    /// Single frame: frame 0, decoded before the broken frame, is the clean fixture's frame 0;
    /// any later index reports the decode error itself (it used to say "decoder produced only
    /// 1 frame(s)"). Differential: the clean fixture serves those indices.
    #[test]
    fn get_decoded_frame_yuv_reports_a_decode_error_with_its_cause() {
        use crate::test_support::BROKEN_FRAME_ERROR;
        let clean0 = get_decoded_frame_yuv(AV1_IVF_FIXTURE, 0).unwrap();
        for (packets, stream) in broken_streams().iter().enumerate() {
            let frame0 = get_decoded_frame_yuv(stream, 0).unwrap();
            assert_eq!(frame0.bytes, clean0.bytes, "{} packets", packets + 1);
            for index in 1..=packets {
                assert_eq!(
                    get_decoded_frame_yuv(stream, index).unwrap_err(),
                    BROKEN_FRAME_ERROR,
                    "index {index} of {} packets",
                    packets + 1
                );
                assert!(get_decoded_frame_yuv(AV1_IVF_FIXTURE, index).is_ok());
            }
        }
    }

    /// Thumbnails: an index behind the broken frame is a failure with the decode error instead
    /// of being left out (the #755 symptom for this stream), and frame 0, decoded before it,
    /// keeps its thumbnail (#756); a batch that ends at frame 0 never reads the error. The
    /// command answers with one item per index: frame 0's thumbnail, then a `success: false`
    /// item with the cause.
    #[test]
    fn get_thumbnails_reports_a_decode_error_instead_of_dropping_the_index() {
        use crate::test_support::BROKEN_FRAME_ERROR;
        for stream in broken_streams().iter().skip(1) {
            for (batch, thumbs, fails) in [
                (&[0, 1][..], &[0][..], &[1][..]),
                (&[1], &[], &[1]),
                (&[1, 0, 1], &[0], &[1]),
                (&[0, 0], &[0], &[]),
            ] {
                let got = outcome(get_thumbnails(stream, batch, 40, &no_cancel()).unwrap());
                let want: Vec<(usize, String)> = fails
                    .iter()
                    .map(|&i| (i, BROKEN_FRAME_ERROR.to_string()))
                    .collect();
                assert_eq!(got, (thumbs.to_vec(), want), "{batch:?}");
            }
        }

        let core = Core::new();
        let _fixture = open_fixture_bytes(&core, "A", &broken_streams()[1]);
        let response = crate::dispatch(
            &core,
            &Request {
                id: 822,
                method: "get_thumbnails".to_string(),
                params: serde_json::json!({"stream": "A", "frame_indices": [1, 0]}),
            },
        );
        assert!(response.ok, "{response:?}");
        let items = response.result.unwrap();
        let items = items.as_array().unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0]["frame_index"], 0);
        assert_eq!(items[0]["success"], true);
        assert_eq!(
            items[1],
            serde_json::json!({
                "frame_index": 1,
                "thumbnail_data": "",
                "width": 0,
                "height": 0,
                "success": false,
                "error": BROKEN_FRAME_ERROR,
            })
        );
    }

    /// The fields of `BridgeThumbnailResult` in `frontend/services/bridge/stream.ts`, each with
    /// whether it is optional.
    fn bridge_thumbnail_fields() -> Vec<(String, bool)> {
        let source = include_str!("../../../frontend/services/bridge/stream.ts");
        let start = source
            .find("export interface BridgeThumbnailResult ")
            .expect("BridgeThumbnailResult in stream.ts");
        let body = &source[start..];
        let body = &body[body.find('{').unwrap() + 1..body.find("\n}").unwrap()];
        let mut fields: Vec<(String, bool)> = body
            .lines()
            .map(str::trim)
            .filter(|l| !(l.starts_with("/*") || l.starts_with('*') || l.starts_with("//")))
            .filter_map(|l| l.split_once(':'))
            .map(|(name, _)| match name.strip_suffix('?') {
                Some(name) => (name.to_string(), true),
                None => (name.to_string(), false),
            })
            .collect();
        fields.sort();
        fields
    }

    /// Contract with the frontend: a thumbnail item has exactly the interface's required
    /// fields, and a failed item has those plus every optional one (`error`) -- a field added
    /// or renamed on one side only fails here.
    #[test]
    fn thumbnail_items_match_the_frontends_bridge_thumbnail_result() {
        let fields = bridge_thumbnail_fields();
        let required: Vec<&str> = fields
            .iter()
            .filter(|(_, optional)| !optional)
            .map(|(name, _)| name.as_str())
            .collect();
        let all: Vec<&str> = fields.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(
            all,
            [
                "error",
                "frame_index",
                "height",
                "success",
                "thumbnail_data",
                "width"
            ]
        );

        let core = Core::new();
        let _fixture = open_fixture_bytes(&core, "A", &broken_streams()[1]);
        let response = crate::dispatch(
            &core,
            &Request {
                id: 756,
                method: "get_thumbnails".to_string(),
                params: serde_json::json!({"stream": "A", "frame_indices": [0, 1]}),
            },
        );
        let items = response.result.unwrap();
        let keys = |item: &serde_json::Value| -> Vec<String> {
            let mut keys: Vec<String> = item.as_object().unwrap().keys().cloned().collect();
            keys.sort();
            keys
        };
        assert_eq!(keys(&items[0]), required);
        assert_eq!(keys(&items[1]), all);
    }
}
