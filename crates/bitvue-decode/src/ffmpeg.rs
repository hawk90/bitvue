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
        loop {
            let mut decoded = Video::empty();
            match self.decoder.receive_frame(&mut decoded) {
                Ok(_) => self.take_frame(&decoded),
                Err(e) => {
                    // EAGAIN means we need more data, other errors are fatal
                    let err_str = format!("{:?}", e);
                    if !err_str.contains("EAGAIN") && !err_str.contains("EOF") {
                        error!("Decoder error: {}", e);
                    }
                    break;
                }
            }
        }

        Ok(())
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

        // Determine which frame to extract data from (avoid clone when already YUV420P)
        if pixel_format != Pixel::YUV420P {
            // Create or recreate scaler if format/dimensions changed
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

            // Scale to YUV420P - need to clone the scaled frame since it's owned
            return self.extract_converted_frame(frame);
        }

        // Already YUV420P - extract data directly without cloning
        // Validate dimensions first
        plane_utils::validate_dimensions(width as usize, height as usize)?;

        // Extract Y plane using shared utility
        let y_stride = frame.stride(0) as usize;
        let y_plane = plane_utils::extract_y_plane(
            frame.data(0),
            width as usize,
            height as usize,
            y_stride,
            8, // FFmpeg always uses 8-bit for YUV420P
        )?;

        // Extract U plane using shared utility (420 chroma subsampling)
        let u_stride = frame.stride(1) as usize;
        let u_plane = plane_utils::extract_uv_plane_420(
            frame.data(1),
            width as usize,
            height as usize,
            u_stride,
            8,
        )?;

        // Extract V plane using shared utility (420 chroma subsampling)
        let v_stride = frame.stride(2) as usize;
        let v_plane = plane_utils::extract_uv_plane_420(
            frame.data(2),
            width as usize,
            height as usize,
            v_stride,
            8,
        )?;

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

        // Drain remaining frames
        loop {
            let mut frame = Video::empty();
            match self.decoder.receive_frame(&mut frame) {
                Ok(_) => self.take_frame(&frame),
                Err(_) => break,
            }
        }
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
}
