//! FFmpeg-based decoder for H.264/HEVC

#[cfg(feature = "ffmpeg")]
use ffmpeg_next as ffmpeg;

use crate::decoder::{validate_frame, DecodeError, DecodedFrame, FrameType, Result};
use crate::plane_utils;
use crate::traits::{Codec, Decoder, DecoderCapabilities};
use std::collections::VecDeque;
use tracing::{debug, error, warn};

/// Maximum number of frames to buffer
///
/// Prevents unbounded memory growth from malicious video files.
/// A typical decoder needs 2-4 frames for reordering, so 16 provides
/// a safe margin while preventing DoS via buffer exhaustion.
const MAX_FRAME_BUFFER_SIZE: usize = 16;

#[cfg(feature = "ffmpeg")]
use ffmpeg::codec::{decoder, Context};
#[cfg(feature = "ffmpeg")]
use ffmpeg::format::Pixel;
#[cfg(feature = "ffmpeg")]
use ffmpeg::software::scaling::{context::Context as SwsContext, flag::Flags};

/// Thread-safe wrapper for FFmpeg scaler context.
///
/// `SwsContext` contains raw pointers and does not implement `Send`.
/// This is safe because:
/// - We hold exclusive access via `&mut self` on `FfmpegDecoder`
/// - FFmpeg's software scaler has no internal thread state; all state
///   is in the context struct itself, accessed only through our `&mut self`
#[cfg(feature = "ffmpeg")]
struct SafeScaler {
    ctx: SwsContext,
    /// Source pixel format this scaler was built for
    src_format: Pixel,
    /// Source dimensions this scaler was built for
    width: u32,
    height: u32,
}

#[cfg(feature = "ffmpeg")]
unsafe impl Send for SafeScaler {}
#[cfg(feature = "ffmpeg")]
use ffmpeg::util::frame::video::Video;
#[cfg(feature = "ffmpeg")]
use ffmpeg::{codec, packet};

/// FFmpeg-based decoder for H.264 and HEVC
#[cfg(feature = "ffmpeg")]
pub struct FfmpegDecoder {
    /// Codec type (H264 or H265)
    codec_type: Codec,
    /// FFmpeg decoder context
    decoder: decoder::Video,
    /// Scaler context for converting to YUV420P
    scaler: Option<SafeScaler>,
    /// Frame buffer for receiving decoded frames
    /// Pictures in output order, and in their place each picture that did not convert or
    /// validate (#873): `get_frame` hands the failure out where the picture would have been.
    frame_buffer: VecDeque<Result<DecodedFrame>>,
    /// Current timestamp
    timestamp: i64,
    /// True once any `send_data` carried a caller timestamp: frames then keep the value libavcodec
    /// hands back with them (it follows the packet through the reordering).
    caller_stamped: bool,
    /// Without caller timestamps (a bare Annex B stream has none) frames are numbered in output
    /// order, which is display order. The packet numbers are decode order, so after B-frame
    /// reordering they would come out shuffled, repeated or missing (#415).
    next_output_timestamp: i64,
}

#[cfg(feature = "ffmpeg")]
impl FfmpegDecoder {
    /// Create a new FFmpeg decoder for the specified codec
    pub fn new(codec_type: Codec) -> Result<Self> {
        // Initialize FFmpeg (only needs to be called once, but safe to call multiple times)
        ffmpeg::init().map_err(|e| DecodeError::Init(format!("FFmpeg init failed: {}", e)))?;

        // Get codec ID
        let codec_id = match codec_type {
            Codec::Avc => codec::Id::H264,
            Codec::Hevc => codec::Id::HEVC,
            Codec::Vp9 => codec::Id::VP9,
            _ => {
                return Err(DecodeError::Init(format!(
                    "Unsupported codec type for FFmpeg decoder: {}",
                    codec_type
                )))
            }
        };

        // Find decoder
        let codec = ffmpeg::decoder::find(codec_id).ok_or_else(|| {
            DecodeError::Init(format!(
                "FFmpeg decoder not found for codec: {}",
                codec_type
            ))
        })?;

        // Create decoder context and open with the found codec
        let context = Context::new();
        let decoder = context
            .decoder()
            .open_as(codec)
            .map_err(|e| DecodeError::Init(format!("Failed to open decoder: {}", e)))?
            .video()
            .map_err(|e| DecodeError::Init(format!("Failed to create video decoder: {}", e)))?;

        debug!("Created FFmpeg decoder for {}", codec_type);

        Ok(Self {
            codec_type,
            decoder,
            scaler: None,
            frame_buffer: VecDeque::with_capacity(MAX_FRAME_BUFFER_SIZE),
            timestamp: 0,
            caller_stamped: false,
            next_output_timestamp: 0,
        })
    }

    /// Decode a packet and add frames to buffer
    fn decode_packet(&mut self, packet: &packet::Packet) -> Result<()> {
        // Send packet to decoder
        self.decoder
            .send_packet(packet)
            .map_err(|e| DecodeError::Decode(format!("Failed to send packet: {}", e)))?;

        // Receive all available frames
        self.receive_frames(|decoder, frame| decoder.receive_frame(frame));
        Ok(())
    }

    /// Reads pictures with `receive` until libavcodec has no more for now (EAGAIN) or at all
    /// (EOF), queueing each for `get_frame` (#880). Any other error is a decode error of one
    /// picture: it is queued in that picture's place and reading goes on, because libavcodec
    /// can still hand out the pictures after it (measured: with frame threading a corrupt
    /// access unit fails one `receive_frame` of the end-of-stream drain and the next calls
    /// return the two pictures after it). It used to be logged and the loop broke, dropping the
    /// error and every picture behind it. `MAX_FRAME_BUFFER_SIZE` errors in a row end the read,
    /// so a decoder that keeps failing cannot hold the call.
    fn receive_frames(
        &mut self,
        mut receive: impl FnMut(
            &mut decoder::Video,
            &mut Video,
        ) -> std::result::Result<(), ffmpeg::Error>,
    ) {
        let mut errors_in_a_row = 0;
        loop {
            let mut decoded = Video::empty();
            match receive(&mut self.decoder, &mut decoded) {
                Ok(()) => {
                    errors_in_a_row = 0;
                    self.take_frame(&decoded);
                }
                Err(ffmpeg::Error::Eof) => break,
                Err(ffmpeg::Error::Other { errno }) if errno == ffmpeg::util::error::EAGAIN => {
                    break
                }
                Err(e) => {
                    error!("Decoder error: {}", e);
                    self.buffer(Err(DecodeError::Decode(format!(
                        "Failed to receive frame: {e}"
                    ))));
                    errors_in_a_row += 1;
                    if errors_in_a_row >= MAX_FRAME_BUFFER_SIZE {
                        break;
                    }
                }
            }
        }
    }

    /// Converts a picture libavcodec handed out and queues it for `get_frame`.
    fn take_frame(&mut self, decoded: &Video) {
        let converted = self.ffmpeg_frame_to_decoded(decoded);
        self.buffer(converted);
    }

    /// Queues a converted picture, validated like every other decoder's (#873), or its failure:
    /// a picture that did not convert or validate is reported by `get_frame` in its place
    /// rather than dropped without a word (it used to be `if let Ok(..)`).
    fn buffer(&mut self, converted: Result<DecodedFrame>) {
        let checked = converted.and_then(|frame| validate_frame(&frame).map(|()| frame));
        if let Err(e) = &checked {
            warn!("{} picture not converted: {}", self.codec_type, e);
        }
        // Check buffer size to prevent unbounded growth
        if self.frame_buffer.len() >= MAX_FRAME_BUFFER_SIZE {
            warn!(
                "Frame buffer at capacity ({}), dropping oldest frame",
                MAX_FRAME_BUFFER_SIZE
            );
            self.frame_buffer.pop_front(); // O(1) instead of O(n)
        }
        self.frame_buffer.push_back(checked);
    }

    /// The timestamp for the next frame out of the decoder; `from_frame` is what libavcodec
    /// returned with it.
    fn output_timestamp(&mut self, from_frame: Option<i64>) -> i64 {
        if self.caller_stamped {
            return from_frame.unwrap_or(self.timestamp);
        }
        let t = self.next_output_timestamp;
        self.next_output_timestamp += 1;
        t
    }

    /// Convert FFmpeg video frame to DecodedFrame
    fn ffmpeg_frame_to_decoded(&mut self, frame: &Video) -> Result<DecodedFrame> {
        let width = frame.width();
        let height = frame.height();
        let pixel_format = frame.format();

        check_frame_dimensions(width, height)?;

        // Determine which frame to extract data from (avoid clone when already YUV420P)
        if pixel_format != Pixel::YUV420P {
            self.ensure_scaler(pixel_format, width, height)?;

            // Scale to YUV420P - need to clone the scaled frame since it's owned
            return self.extract_converted_frame(frame);
        }

        // Already YUV420P - extract data directly without cloning
        // Validate dimensions first
        plane_utils::validate_dimensions(width as usize, height as usize)?;

        let (y_plane, y_stride, u_plane, u_stride, v_plane, v_stride) =
            copy_yuv420p_planes(frame, width as usize, height as usize)?;

        // Detect frame type
        let frame_type = if frame.is_key() {
            Some(FrameType::Key)
        } else {
            Some(FrameType::Inter)
        };

        // Get timestamp
        let timestamp = self.output_timestamp(frame.timestamp());

        debug!(
            "Decoded {} frame: {}x{} {:?}",
            self.codec_type, width, height, frame_type
        );

        // For YUV420P frames, chroma format is known (no calculation needed)
        // This avoids recalculating for every frame in the video
        Ok(DecodedFrame {
            width,
            height,
            bit_depth: 8, // FFmpeg typically outputs 8-bit
            y_plane: y_plane.into(),
            y_stride: y_stride as usize,
            u_plane: Some(u_plane.into()),
            u_stride: u_stride as usize,
            v_plane: Some(v_plane.into()),
            v_stride: v_stride as usize,
            timestamp,
            frame_type,
            qp_avg: None, // FFmpeg doesn't provide QP info easily
            chroma_format: crate::decoder::ChromaFormat::Yuv420,
        })
    }

    /// Keeps a scaler from `pixel_format` at `width` x `height` to YUV420P, created or
    /// recreated when the format or the dimensions changed.
    fn ensure_scaler(&mut self, pixel_format: Pixel, width: u32, height: u32) -> Result<()> {
        let needs_new_scaler = self.scaler.as_ref().map_or(true, |s| {
            s.src_format != pixel_format || s.width != width || s.height != height
        });
        if needs_new_scaler {
            let ctx = SwsContext::get(
                pixel_format,
                width,
                height,
                Pixel::YUV420P,
                width,
                height,
                Flags::BILINEAR,
            )
            .map_err(|e| DecodeError::Decode(format!("Failed to create scaler: {}", e)))?;
            self.scaler = Some(SafeScaler {
                ctx,
                src_format: pixel_format,
                width,
                height,
            });
        }
        Ok(())
    }

    /// Helper: Extract frame data after colorspace conversion (requires owning the frame)
    fn extract_converted_frame(&mut self, frame: &Video) -> Result<DecodedFrame> {
        let mut yuv = Video::empty();
        if let Some(scaler) = &mut self.scaler {
            scaler
                .ctx
                .run(frame, &mut yuv)
                .map_err(|e| DecodeError::Decode(format!("Failed to scale frame: {}", e)))?;
        }

        let width = yuv.width();
        let height = yuv.height();

        // The converter's rows are padded (linesize > width): copy each plane row by row into
        // a packed `plane_dims` plane, as the 4:2:0 path does. `data(n).to_vec()` kept the
        // padding, so every row after the first was read from the wrong place (#844).
        let (luma, chroma) = {
            let (w, h) = (width as usize, height as usize);
            (
                (w, h),
                crate::decoder::ChromaFormat::Yuv420.plane_dims(w, h),
            )
        };
        let packed = |plane: usize, (w, h): (usize, usize)| -> Result<Vec<u8>> {
            let config = plane_utils::PlaneConfig::new(w, h, yuv.stride(plane), 8)?;
            plane_utils::extract_plane(yuv.data(plane), config)
        };
        let y_plane = packed(0, luma)?;
        let y_stride = yuv.stride(0);
        let u_plane = packed(1, chroma)?;
        let u_stride = yuv.stride(1);
        let v_plane = packed(2, chroma)?;
        let v_stride = yuv.stride(2);

        // Type and time from the source picture: the converter's output carries neither, so
        // every converted picture was `Inter` and lost its time (#873).
        let frame_type = if frame.is_key() {
            Some(FrameType::Key)
        } else {
            Some(FrameType::Inter)
        };

        // Get timestamp
        let timestamp = self.output_timestamp(frame.timestamp());

        debug!(
            "Decoded {} frame (converted): {}x{} {:?}",
            self.codec_type, width, height, frame_type
        );

        Ok(DecodedFrame {
            width,
            height,
            bit_depth: 8,
            y_plane: y_plane.into(),
            y_stride: y_stride as usize,
            u_plane: Some(u_plane.into()),
            u_stride: u_stride as usize,
            v_plane: Some(v_plane.into()),
            v_stride: v_stride as usize,
            timestamp,
            frame_type,
            qp_avg: None,
            chroma_format: crate::decoder::ChromaFormat::Yuv420,
        })
    }
}

/// A picture larger than 8K (7680) on either axis, or empty, is refused before any plane is
/// read (a DoS guard on the copy loops).
#[cfg(feature = "ffmpeg")]
fn check_frame_dimensions(width: u32, height: u32) -> Result<()> {
    // Validate dimensions to prevent DoS via unbounded loops
    // Limit to 8K resolution (7680x4320) per axis
    const MAX_DIMENSION: u32 = 7680;
    if width > MAX_DIMENSION || height > MAX_DIMENSION {
        return Err(DecodeError::Decode(format!(
            "Frame dimensions {}x{} exceed maximum {}x{}",
            width, height, MAX_DIMENSION, MAX_DIMENSION
        )));
    }
    if width == 0 || height == 0 {
        return Err(DecodeError::Decode(format!(
            "Invalid frame dimensions: {}x{}",
            width, height
        )));
    }
    Ok(())
}

/// The Y, U and V planes of an 8-bit YUV420P picture, each packed to its size, with
/// libavcodec's strides: (Y, Y stride, U, U stride, V, V stride).
#[cfg(feature = "ffmpeg")]
fn copy_yuv420p_planes(
    frame: &Video,
    width: usize,
    height: usize,
) -> Result<(Vec<u8>, usize, Vec<u8>, usize, Vec<u8>, usize)> {
    // Extract Y plane using shared utility
    let y_stride = frame.stride(0) as usize;
    let y_plane = plane_utils::extract_y_plane(
        frame.data(0),
        width,
        height,
        y_stride,
        8, // FFmpeg always uses 8-bit for YUV420P
    )?;

    // Extract U plane using shared utility (420 chroma subsampling)
    let u_stride = frame.stride(1) as usize;
    let u_plane = plane_utils::extract_uv_plane_420(frame.data(1), width, height, u_stride, 8)?;

    // Extract V plane using shared utility (420 chroma subsampling)
    let v_stride = frame.stride(2) as usize;
    let v_plane = plane_utils::extract_uv_plane_420(frame.data(2), width, height, v_stride, 8)?;

    Ok((y_plane, y_stride, u_plane, u_stride, v_plane, v_stride))
}

#[cfg(feature = "ffmpeg")]
impl Decoder for FfmpegDecoder {
    fn codec_type(&self) -> Codec {
        self.codec_type
    }

    fn capabilities(&self) -> DecoderCapabilities {
        DecoderCapabilities {
            codec: self.codec_type,
            max_width: 8192,
            max_height: 8192,
            supported_bit_depths: vec![8, 10, 12],
            hw_accel: false, // Software decoding for now
        }
    }

    fn send_data(&mut self, data: &[u8], timestamp: Option<i64>) -> Result<()> {
        self.caller_stamped |= timestamp.is_some();
        self.timestamp = timestamp.unwrap_or(self.timestamp + 1);

        // Create packet from data
        let mut packet = packet::Packet::copy(data);
        packet.set_pts(Some(self.timestamp));

        self.decode_packet(&packet)?;
        Ok(())
    }

    fn get_frame(&mut self) -> Result<DecodedFrame> {
        self.frame_buffer
            .pop_front()
            .unwrap_or(Err(DecodeError::NoFrame))
    }

    fn flush(&mut self) {
        // Send flush packet
        let _ = self.decoder.send_eof();

        // Drain remaining frames: the same rules as after a packet (#880)
        self.receive_frames(|decoder, frame| decoder.receive_frame(frame));
    }

    fn reset(&mut self) -> Result<()> {
        // Create a new decoder to reset state
        *self = Self::new(self.codec_type)?;
        Ok(())
    }
}

/// libavcodec's H.264 / HEVC decoders take one packet to be one access unit, so a stream holding
/// several (a whole Annex B file, say) is sent one access unit at a time (#402). The first goes
/// out with `timestamp`, the rest with the decoder's running timestamp.
#[cfg(feature = "ffmpeg")]
fn send_access_units(
    inner: &mut FfmpegDecoder,
    codec: crate::annex_b::AnnexBCodec,
    data: &[u8],
    timestamp: Option<i64>,
) -> Result<()> {
    for (i, unit) in crate::annex_b::split_access_units(codec, data)
        .into_iter()
        .enumerate()
    {
        inner.send_data(unit, if i == 0 { timestamp } else { None })?;
    }
    Ok(())
}

/// `Decoder::decode_all` for the access-unit codecs. The frame buffer holds at most
/// `MAX_FRAME_BUFFER_SIZE` pictures and drops the oldest beyond that, so the default
/// send-everything-then-collect would lose all but the last few of a long stream: the decoded
/// pictures are taken out after every access unit instead. All or nothing, as `Av1Decoder`'s
/// (#843, #847): a picture that did not convert or validate is the error (#873); the trait's
/// `collect_frames` stopped at it quietly and the next access unit went on.
#[cfg(feature = "ffmpeg")]
fn decode_all_access_units(
    inner: &mut FfmpegDecoder,
    codec: crate::annex_b::AnnexBCodec,
    data: &[u8],
) -> Result<Vec<DecodedFrame>> {
    let mut frames = Vec::new();
    for unit in crate::annex_b::split_access_units(codec, data) {
        inner.send_data(unit, None)?;
        crate::decoder::drain_frames(|| inner.get_frame(), &mut frames)?;
    }
    Ok(frames)
}

/// H.264/AVC decoder
#[cfg(feature = "ffmpeg")]
pub struct H264Decoder {
    inner: FfmpegDecoder,
}

#[cfg(feature = "ffmpeg")]
impl H264Decoder {
    pub fn new() -> Result<Self> {
        Ok(Self {
            inner: FfmpegDecoder::new(Codec::Avc)?,
        })
    }
}

#[cfg(feature = "ffmpeg")]
impl Decoder for H264Decoder {
    fn codec_type(&self) -> Codec {
        self.inner.codec_type()
    }

    fn capabilities(&self) -> DecoderCapabilities {
        self.inner.capabilities()
    }

    fn send_data(&mut self, data: &[u8], timestamp: Option<i64>) -> Result<()> {
        send_access_units(
            &mut self.inner,
            crate::annex_b::AnnexBCodec::H264,
            data,
            timestamp,
        )
    }

    fn decode_all(&mut self, data: &[u8]) -> Result<Vec<DecodedFrame>> {
        decode_all_access_units(&mut self.inner, crate::annex_b::AnnexBCodec::H264, data)
    }

    fn get_frame(&mut self) -> Result<DecodedFrame> {
        self.inner.get_frame()
    }

    fn flush(&mut self) {
        self.inner.flush()
    }

    fn reset(&mut self) -> Result<()> {
        self.inner.reset()
    }
}

/// H.265/HEVC decoder
#[cfg(feature = "ffmpeg")]
pub struct HevcDecoder {
    inner: FfmpegDecoder,
}

#[cfg(feature = "ffmpeg")]
impl HevcDecoder {
    pub fn new() -> Result<Self> {
        Ok(Self {
            inner: FfmpegDecoder::new(Codec::Hevc)?,
        })
    }
}

#[cfg(feature = "ffmpeg")]
impl Decoder for HevcDecoder {
    fn codec_type(&self) -> Codec {
        self.inner.codec_type()
    }

    fn capabilities(&self) -> DecoderCapabilities {
        self.inner.capabilities()
    }

    fn send_data(&mut self, data: &[u8], timestamp: Option<i64>) -> Result<()> {
        send_access_units(
            &mut self.inner,
            crate::annex_b::AnnexBCodec::Hevc,
            data,
            timestamp,
        )
    }

    fn decode_all(&mut self, data: &[u8]) -> Result<Vec<DecodedFrame>> {
        decode_all_access_units(&mut self.inner, crate::annex_b::AnnexBCodec::Hevc, data)
    }

    fn get_frame(&mut self) -> Result<DecodedFrame> {
        self.inner.get_frame()
    }

    fn flush(&mut self) {
        self.inner.flush()
    }

    fn reset(&mut self) -> Result<()> {
        self.inner.reset()
    }
}

/// VP9 decoder
#[cfg(feature = "ffmpeg")]
pub struct Vp9Decoder {
    inner: FfmpegDecoder,
}

#[cfg(feature = "ffmpeg")]
impl Vp9Decoder {
    pub fn new() -> Result<Self> {
        Ok(Self {
            inner: FfmpegDecoder::new(Codec::Vp9)?,
        })
    }
}

#[cfg(feature = "ffmpeg")]
impl Decoder for Vp9Decoder {
    fn codec_type(&self) -> Codec {
        self.inner.codec_type()
    }

    fn capabilities(&self) -> DecoderCapabilities {
        self.inner.capabilities()
    }

    fn send_data(&mut self, data: &[u8], timestamp: Option<i64>) -> Result<()> {
        self.inner.send_data(data, timestamp)
    }

    fn get_frame(&mut self) -> Result<DecodedFrame> {
        self.inner.get_frame()
    }

    fn flush(&mut self) {
        self.inner.flush()
    }

    fn reset(&mut self) -> Result<()> {
        self.inner.reset()
    }
}

// Stub implementations when ffmpeg feature is disabled
#[cfg(not(feature = "ffmpeg"))]
pub struct H264Decoder;

#[cfg(not(feature = "ffmpeg"))]
impl H264Decoder {
    pub fn new() -> Result<Self> {
        Err(DecodeError::Init(
            "H.264 decoder requires ffmpeg feature".to_string(),
        ))
    }
}

#[cfg(not(feature = "ffmpeg"))]
pub struct HevcDecoder;

#[cfg(not(feature = "ffmpeg"))]
impl HevcDecoder {
    pub fn new() -> Result<Self> {
        Err(DecodeError::Init(
            "HEVC decoder requires ffmpeg feature".to_string(),
        ))
    }
}

#[cfg(not(feature = "ffmpeg"))]
pub struct Vp9Decoder;

#[cfg(not(feature = "ffmpeg"))]
impl Vp9Decoder {
    pub fn new() -> Result<Self> {
        Err(DecodeError::Init(
            "VP9 decoder requires ffmpeg feature".to_string(),
        ))
    }
}

#[cfg(all(test, feature = "ffmpeg"))]
mod tests {
    use super::*;
    use crate::decoder::ChromaFormat;

    /// A blank 4:2:0 picture as libavcodec would hand it out.
    fn video(format: Pixel, width: u32, height: u32) -> Video {
        let mut v = Video::new(format, width, height);
        for plane in 0..v.planes() {
            v.data_mut(plane).fill(0x80);
        }
        v
    }

    fn picture(width: u32, height: u32, u_len: usize) -> DecodedFrame {
        let plane = |n: usize| -> Option<std::sync::Arc<[u8]>> { Some(vec![0u8; n].into()) };
        DecodedFrame {
            width,
            height,
            bit_depth: 8,
            y_plane: vec![0u8; (width * height) as usize].into(),
            y_stride: width as usize,
            u_plane: plane(u_len),
            u_stride: 0,
            v_plane: plane(u_len),
            v_stride: 0,
            timestamp: 0,
            frame_type: None,
            qp_avg: None,
            chroma_format: ChromaFormat::Yuv420,
        }
    }

    fn outcomes(decoder: &mut FfmpegDecoder) -> Vec<std::result::Result<(u32, u32), String>> {
        let mut out = Vec::new();
        loop {
            match decoder.get_frame() {
                Err(DecodeError::NoFrame) => return out,
                r => out.push(r.map(|f| (f.width, f.height)).map_err(|e| e.to_string())),
            }
        }
    }

    /// A picture that does not convert (too wide, native 4:2:0 and through the converter) is
    /// handed out by `get_frame` in its place, between the pictures around it; it used to be
    /// dropped without a word (#873).
    #[test]
    fn a_picture_that_does_not_convert_is_reported_in_its_place() {
        for format in [Pixel::YUV420P, Pixel::YUV422P] {
            let mut decoder = FfmpegDecoder::new(Codec::Avc).unwrap();
            decoder.take_frame(&video(format, 4, 2));
            decoder.take_frame(&video(format, 8000, 2));
            decoder.take_frame(&video(format, 6, 4));
            let got = outcomes(&mut decoder);
            assert_eq!(got.len(), 3, "{format:?}");
            assert_eq!(got[0], Ok((4, 2)), "{format:?}");
            assert!(
                got[1].as_ref().unwrap_err().contains("8000x2"),
                "{format:?}: {:?}",
                got[1]
            );
            assert_eq!(got[2], Ok((6, 4)), "{format:?}");
        }
    }

    /// Every picture is validated before it is queued (#873): one whose chroma planes are of no
    /// format's size is reported, not handed out.
    #[test]
    fn a_picture_that_does_not_validate_is_reported() {
        let mut decoder = FfmpegDecoder::new(Codec::Avc).unwrap();
        decoder.buffer(Ok(picture(4, 2, 2)));
        decoder.buffer(Ok(picture(4, 2, 3)));
        let got = outcomes(&mut decoder);
        assert_eq!(got[0], Ok((4, 2)));
        assert!(
            got[1].as_ref().unwrap_err().contains("U plane size"),
            "{got:?}"
        );
    }

    /// A whole-stream decode is all or nothing: a picture that failed is its error, not a quiet
    /// stop before the next access unit (the trait's `collect_frames` stops and logs).
    #[test]
    fn a_failed_picture_is_the_error_of_a_whole_stream_decode() {
        let data = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../test_data/avc_x264_34x18_422.h264"
        ))
        .unwrap();
        let mut clean = H264Decoder::new().unwrap();
        // the I picture; B and P wait for the flush
        assert_eq!(clean.decode_all(&data).unwrap().len(), 1);
        let mut decoder = H264Decoder::new().unwrap();
        decoder
            .inner
            .buffer(Err(DecodeError::Decode("injected".to_string())));
        let err = decoder.decode_all(&data).unwrap_err();
        assert_eq!(err.to_string(), "Decode failed: injected");
    }

    // ---- receive_frame errors (#880) ----------------------------------------------------------

    fn x264_422() -> Vec<u8> {
        std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../test_data/avc_x264_34x18_422.h264"
        ))
        .unwrap()
    }

    /// An H.264 decoder reading with frame threads, where libavcodec reports a corrupt access
    /// unit from `receive_frame` rather than `send_packet` (one thread, the decoder's own
    /// setting, reports it from `send_packet`: `send_data`'s error).
    fn frame_threaded() -> FfmpegDecoder {
        let mut decoder = FfmpegDecoder::new(Codec::Avc).unwrap();
        let mut context = Context::new();
        context.set_threading(ffmpeg::threading::Config {
            kind: ffmpeg::threading::Type::Frame,
            count: 4,
        });
        decoder.decoder = context
            .decoder()
            .open_as(ffmpeg::decoder::find(codec::Id::H264).unwrap())
            .unwrap()
            .video()
            .unwrap();
        decoder
    }

    /// The real decoder: access unit 1 (the P picture) of the 4:2:2 clip garbled, sent unit by
    /// unit (garbled bytes can make a start code, so the stream is not split again). libavcodec
    /// fails one `receive_frame` of the end-of-stream drain and then hands out the two pictures
    /// it still has; the error is reported in its place and both pictures come after it. The
    /// drain used to stop at the error (`Err(_) => break`): no error, no pictures.
    #[test]
    fn a_receive_error_is_reported_and_the_pictures_after_it_kept() {
        let data = x264_422();
        let mut units: Vec<Vec<u8>> =
            crate::annex_b::split_access_units(crate::annex_b::AnnexBCodec::H264, &data)
                .into_iter()
                .map(<[u8]>::to_vec)
                .collect();
        assert_eq!(units.len(), 3);
        let len = units[1].len();
        for b in units[1][len / 4..].iter_mut().step_by(3) {
            *b ^= 0xA5;
        }
        let mut decoder = frame_threaded();
        for unit in &units {
            decoder.send_data(unit, None).unwrap();
        }
        decoder.flush();
        let got = outcomes(&mut decoder);
        assert_eq!(got.len(), 3, "{got:?}");
        assert!(
            got[0]
                .as_ref()
                .unwrap_err()
                .starts_with("Decode failed: Failed to receive frame: "),
            "{got:?}"
        );
        assert_eq!(got[1..], [Ok((34, 18)), Ok((34, 18))], "{got:?}");

        // the clean clip on the same setting: three pictures, no error
        let mut clean = frame_threaded();
        send_access_units(&mut clean, crate::annex_b::AnnexBCodec::H264, &data, None).unwrap();
        clean.flush();
        assert_eq!(outcomes(&mut clean), vec![Ok((34, 18)); 3]);
    }

    /// The read loop on a script: a picture, then each error kind libavcodec can give besides
    /// EAGAIN and EOF, then a picture, then the stop (EAGAIN or EOF). Every error is queued
    /// between the pictures around it and the read goes on; the stop ends it without a word.
    #[test]
    fn receive_errors_are_queued_in_place_and_eagain_or_eof_ends_the_read() {
        let errors = || {
            [
                ffmpeg::Error::InvalidData,
                ffmpeg::Error::Other {
                    errno: ffmpeg::util::error::EINVAL,
                },
                ffmpeg::Error::Bug,
            ]
        };
        let stops = [
            ffmpeg::Error::Eof,
            ffmpeg::Error::Other {
                errno: ffmpeg::util::error::EAGAIN,
            },
        ];
        for stop in stops {
            for error in errors() {
                let mut script: std::collections::VecDeque<_> =
                    [Ok(4u32), Err(error), Ok(6), Err(stop), Ok(8)].into();
                let mut decoder = FfmpegDecoder::new(Codec::Avc).unwrap();
                decoder.receive_frames(|_, frame| {
                    let step = script.pop_front().expect("read past the stop");
                    step.map(|w| *frame = video(Pixel::YUV420P, w, 2))
                });
                let got = outcomes(&mut decoder);
                let case = format!("{error:?} then {stop:?}");
                assert_eq!(got.len(), 3, "{case}: {got:?}");
                assert_eq!(got[0], Ok((4, 2)), "{case}");
                assert_eq!(
                    got[1],
                    Err(format!("Decode failed: Failed to receive frame: {error}")),
                    "{case}"
                );
                assert_eq!(got[2], Ok((6, 2)), "{case}");
                assert_eq!(script.len(), 1, "{case}: nothing is read past the stop");
            }
        }
    }

    /// A decoder that fails every read is given up on after `MAX_FRAME_BUFFER_SIZE` errors in a
    /// row, each of them reported; a picture between errors resets the count.
    #[test]
    fn a_decoder_that_keeps_failing_is_given_up_on() {
        let mut decoder = FfmpegDecoder::new(Codec::Avc).unwrap();
        let mut reads = 0;
        decoder.receive_frames(|_, frame| {
            reads += 1;
            if reads == 5 {
                *frame = video(Pixel::YUV420P, 4, 2);
                return Ok(());
            }
            Err(ffmpeg::Error::InvalidData)
        });
        assert_eq!(reads, 4 + 1 + MAX_FRAME_BUFFER_SIZE);
        let got = outcomes(&mut decoder);
        // the buffer keeps the last MAX_FRAME_BUFFER_SIZE: all errors after the picture
        assert_eq!(got.len(), MAX_FRAME_BUFFER_SIZE);
        assert!(got.iter().all(|r| r.is_err()));
    }

    // ---- construction, dimension guard, timestamps (#780) ---------------------------------------

    /// Only the three codecs libavcodec is used for here open; any other is refused by name.
    #[test]
    fn only_h264_hevc_and_vp9_open() {
        for codec in [Codec::Av1, Codec::Vvc, Codec::Mpeg2] {
            match FfmpegDecoder::new(codec) {
                Err(DecodeError::Init(m)) => assert_eq!(
                    m,
                    format!("Unsupported codec type for FFmpeg decoder: {codec}")
                ),
                other => panic!("{codec}: {:?}", other.map(|d| d.codec_type)),
            }
        }
        for codec in [Codec::Avc, Codec::Hevc, Codec::Vp9] {
            assert_eq!(FfmpegDecoder::new(codec).unwrap().codec_type(), codec);
        }
    }

    /// The scaler is rebuilt when the source format, the width or the height changes, each on
    /// its own, and kept while all three stay: a mid-stream size change in a non-4:2:0 stream
    /// must not be converted at the old size.
    #[test]
    fn the_scaler_follows_the_format_and_each_dimension() {
        let mut decoder = FfmpegDecoder::new(Codec::Avc).unwrap();
        let built = |d: &FfmpegDecoder| {
            let s = d.scaler.as_ref().unwrap();
            (s.src_format, s.width, s.height)
        };
        let steps = [
            (Pixel::YUV422P, 32, 16),
            (Pixel::YUV422P, 32, 16),
            (Pixel::YUV422P, 64, 16),
            (Pixel::YUV422P, 64, 8),
            (Pixel::YUV444P, 64, 8),
        ];
        for (format, w, h) in steps {
            decoder.ensure_scaler(format, w, h).unwrap();
            assert_eq!(built(&decoder), (format, w, h));
        }
    }

    /// 1..=7680 on each axis passes; 0 or 7681 on either is refused, naming the size.
    #[test]
    fn frame_dimensions_are_one_to_7680_per_axis() {
        for (w, h) in [(1, 1), (7680, 7680), (7680, 1), (1, 7680)] {
            check_frame_dimensions(w, h).unwrap();
        }
        for (w, h) in [(7681, 1), (1, 7681), (u32::MAX, 1)] {
            let m = check_frame_dimensions(w, h).unwrap_err().to_string();
            assert_eq!(
                m,
                format!("Decode failed: Frame dimensions {w}x{h} exceed maximum 7680x7680")
            );
        }
        for (w, h) in [(0, 1), (1, 0), (0, 0)] {
            let m = check_frame_dimensions(w, h).unwrap_err().to_string();
            assert_eq!(
                m,
                format!("Decode failed: Invalid frame dimensions: {w}x{h}")
            );
        }
    }

    /// Without a caller timestamp frames are numbered in output order from 0; once a caller
    /// timestamp was sent, a frame keeps libavcodec's value, or the last sent one if it has none.
    #[test]
    fn output_timestamps_count_until_a_caller_stamps_and_then_follow_the_frame() {
        let mut decoder = FfmpegDecoder::new(Codec::Avc).unwrap();
        assert_eq!(decoder.output_timestamp(Some(500)), 0);
        assert_eq!(decoder.output_timestamp(None), 1);
        decoder.caller_stamped = true;
        decoder.timestamp = 42;
        assert_eq!(decoder.output_timestamp(Some(500)), 500);
        assert_eq!(decoder.output_timestamp(None), 42);
        assert_eq!(decoder.next_output_timestamp, 2, "no longer counted");
    }

    /// `send_data` without a timestamp takes the previous one plus one, and a caller timestamp
    /// is kept from then on (`caller_stamped` never goes back).
    #[test]
    fn send_data_numbers_unstamped_packets_after_the_last_timestamp() {
        let units: Vec<Vec<u8>> =
            crate::annex_b::split_access_units(crate::annex_b::AnnexBCodec::H264, &x264_422())
                .into_iter()
                .map(<[u8]>::to_vec)
                .collect();
        let mut decoder = FfmpegDecoder::new(Codec::Avc).unwrap();
        decoder.send_data(&units[0], None).unwrap();
        assert_eq!((decoder.timestamp, decoder.caller_stamped), (1, false));
        decoder.send_data(&units[1], Some(-7)).unwrap();
        assert_eq!((decoder.timestamp, decoder.caller_stamped), (-7, true));
        decoder.send_data(&units[2], None).unwrap();
        assert_eq!((decoder.timestamp, decoder.caller_stamped), (-6, true));
    }

    /// A caller timestamp of `i64::MAX` on a packet of several access units: the units after the
    /// first are numbered `i64::MAX + 1`, which overflows (a panic in a debug build) (#1076).
    #[test]
    #[ignore = "#1076: the running timestamp overflows past i64::MAX"]
    fn a_timestamp_of_i64_max_does_not_overflow_on_the_next_access_unit() {
        let mut decoder = H264Decoder::new().unwrap();
        decoder.send_data(&x264_422(), Some(i64::MAX)).unwrap();
        decoder.flush();
        assert_eq!(outcomes(&mut decoder.inner).len(), 3);
    }

    /// The H.264 and HEVC wrappers split what they are sent into access units and pass the
    /// timestamp to the first; `reset` gives a decoder that starts over.
    #[test]
    fn the_wrappers_split_access_units_and_reset_to_a_fresh_decoder() {
        let read = |name: &str| {
            std::fs::read(format!(
                "{}/../../test_data/{name}",
                env!("CARGO_MANIFEST_DIR")
            ))
            .unwrap()
        };
        let cases: [(Box<dyn Decoder>, Vec<u8>, usize); 2] = [
            (Box::new(H264Decoder::new().unwrap()), x264_422(), 3),
            (
                Box::new(HevcDecoder::new().unwrap()),
                read("hevc_x265_scaling_list_64x64.hevc"),
                3,
            ),
        ];
        for (mut decoder, data, pictures) in cases {
            let codec = decoder.codec_type();
            // a first access unit left in the decoder: the reset must drop it
            let first = crate::annex_b::split_access_units(
                if codec == Codec::Avc {
                    crate::annex_b::AnnexBCodec::H264
                } else {
                    crate::annex_b::AnnexBCodec::Hevc
                },
                &data,
            )[0]
            .to_vec();
            decoder.send_data(&first, Some(7)).unwrap();
            decoder.reset().unwrap();
            for _ in 0..2 {
                decoder.send_data(&data, Some(100)).unwrap();
                decoder.flush();
                let mut stamps: Vec<i64> = std::iter::from_fn(|| decoder.get_frame().ok())
                    .map(|f| f.timestamp)
                    .collect();
                stamps.sort_unstable();
                let expected: Vec<i64> = (100..100 + pictures as i64).collect();
                assert_eq!(stamps, expected, "{codec}");
                decoder.reset().unwrap();
            }
        }
    }

    /// The VP9 wrapper passes flush and reset through: a flush ends the stream (libavcodec takes
    /// no packet after it) and a reset drops what was sent and starts a fresh decoder.
    #[test]
    fn the_vp9_wrapper_ends_the_stream_on_flush_and_starts_over_on_reset() {
        let data = std::fs::read(format!(
            "{}/../../test_data/vp9_test.ivf",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap();
        let (_, mut packets) = bitvue_av1_codec::parse_ivf_frames(&data).unwrap();
        // fewer pictures than the output queue holds, so none is dropped
        packets.truncate(MAX_FRAME_BUFFER_SIZE / 2);
        assert_eq!(packets.len(), MAX_FRAME_BUFFER_SIZE / 2);
        let mut decoder = Vp9Decoder::new().unwrap();
        // a key frame and its picture left in the decoder: the reset must drop them
        decoder.send_data(&packets[0].data, Some(7)).unwrap();
        decoder.reset().unwrap();
        for _ in 0..2 {
            for (i, packet) in packets.iter().enumerate() {
                decoder
                    .send_data(&packet.data, Some(100 + i as i64))
                    .unwrap();
            }
            decoder.flush();
            let stamps: Vec<i64> = std::iter::from_fn(|| decoder.get_frame().ok())
                .map(|f| f.timestamp)
                .collect();
            let expected: Vec<i64> = (100..100 + packets.len() as i64).collect();
            assert_eq!(stamps, expected);
            assert!(decoder.send_data(&packets[0].data, Some(0)).is_err());
            decoder.reset().unwrap();
        }
    }

    /// A receive error is the error of a whole-stream decode (all or nothing, #843).
    #[test]
    fn a_receive_error_is_the_error_of_a_whole_stream_decode() {
        let mut decoder = H264Decoder::new().unwrap();
        let mut once = Some(ffmpeg::Error::InvalidData);
        decoder
            .inner
            .receive_frames(|_, _| Err(once.take().unwrap_or(ffmpeg::Error::Eof)));
        let err = decoder.decode_all(&x264_422()).unwrap_err().to_string();
        assert!(
            err.starts_with("Decode failed: Failed to receive frame: "),
            "{err}"
        );
    }
}
