//! AV1 decoder wrapper using dav1d

use crate::plane_utils;
use bitvue_av1_codec::{shown_header, PacketHeaders};
use bitvue_av1_codec::{HeaderEvent, RefSlotTypes};
use bitvue_engine::limits::{MAX_FILE_SIZE, MAX_FRAMES_PER_FILE, MAX_FRAME_SIZE};
use dav1d::{Decoder, PlanarImageComponent};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use thiserror::Error;

/// Decoder errors
#[derive(Error, Debug)]
pub enum DecodeError {
    #[error("Decoder initialization failed: {0}")]
    Init(String),

    #[error("Decode failed: {0}")]
    Decode(String),

    #[error("No frame available")]
    NoFrame,

    #[error("Unsupported pixel format")]
    UnsupportedFormat,
}

pub type Result<T> = std::result::Result<T, DecodeError>;

/// A decoded video frame
///
/// Plane data is wrapped in Arc for efficient cloning.
/// Multiple frames can share the same data without copying.
#[derive(Debug, Clone)]
pub struct DecodedFrame {
    /// Frame width in pixels
    pub width: u32,
    /// Frame height in pixels
    pub height: u32,
    /// Bit depth (8, 10, or 12)
    pub bit_depth: u8,
    /// Y plane data (Arc-wrapped slice for zero-copy cloning)
    pub y_plane: Arc<[u8]>,
    /// Y plane stride
    pub y_stride: usize,
    /// U plane data (None for monochrome, Arc-wrapped slice for cheap cloning)
    pub u_plane: Option<Arc<[u8]>>,
    /// U plane stride
    pub u_stride: usize,
    /// V plane data (None for monochrome, Arc-wrapped slice for cheap cloning)
    pub v_plane: Option<Arc<[u8]>>,
    /// V plane stride
    pub v_stride: usize,
    /// Frame timestamp
    pub timestamp: i64,
    /// Frame type (key, inter, etc.). `None` when the decoder cannot tell: a raw YUV file has
    /// none, and an AV1 packet that does not name exactly one shown frame leaves it open.
    pub frame_type: Option<FrameType>,
    /// Average QP for the frame (0-255 for AV1, 0-51 for H.264/HEVC)
    /// None if QP information is not available
    pub qp_avg: Option<u8>,
    /// Chroma subsampling format (cached at frame creation)
    pub chroma_format: ChromaFormat,
}

/// Frame type
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameType {
    Key,
    Inter,
    Intra,
}

/// Chroma subsampling format
///
/// Cached at frame creation to avoid repeated detection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChromaFormat {
    /// 4:2:0 - U and V are 1/2 resolution in both dimensions
    Yuv420,
    /// 4:2:2 - U and V are 1/2 resolution horizontally only
    Yuv422,
    /// 4:4:4 - U and V are full resolution
    Yuv444,
    /// Monochrome - Y only
    Monochrome,
}

impl ChromaFormat {
    /// Width and height of each chroma plane of a `width` x `height` picture; `(0, 0)` for
    /// monochrome. A subsampled axis rounds up, so the last chroma column and row cover an odd
    /// last luma column and row: AV1's `(w + ss_x) >> ss_x`, dav1d's, FFmpeg's and Y4M's
    /// layout (#757).
    pub fn plane_dims(self, width: usize, height: usize) -> (usize, usize) {
        match self {
            Self::Yuv420 => (width.div_ceil(2), height.div_ceil(2)),
            Self::Yuv422 => (width.div_ceil(2), height),
            Self::Yuv444 => (width, height),
            Self::Monochrome => (0, 0),
        }
    }

    /// Guesses the chroma format from the chroma plane size, for a caller that does not know
    /// it. A decoder or file that says its format must pass that instead (#842): the sizes
    /// coincide on a picture one pixel wide (4:2:2 is 4:4:4's size) or tall (4:2:0 is 4:2:2's),
    /// and the guess there is the larger format.
    pub fn from_frame_data(
        width: u32,
        height: u32,
        bit_depth: u8,
        u_plane: Option<&[u8]>,
        v_plane: Option<&[u8]>,
    ) -> Self {
        match (u_plane, v_plane) {
            (Some(u_plane), Some(_)) => {
                let width = width as usize;
                let height = height as usize;
                let bytes_per_sample = if bit_depth > 8 { 2 } else { 1 };

                let y_size = width * height * bytes_per_sample;
                let uv_size = u_plane.len();

                if uv_size == y_size {
                    Self::Yuv444
                } else {
                    // Checked arithmetic: no overflow on large dimensions.
                    let expected = |format: Self| {
                        let (w, h) = format.plane_dims(width, height);
                        w.checked_mul(h)
                            .and_then(|v| v.checked_mul(bytes_per_sample))
                    };
                    let expected_422 = expected(Self::Yuv422);
                    let expected_420 = expected(Self::Yuv420);

                    if let Some(expected) = expected_422 {
                        if uv_size == expected {
                            return Self::Yuv422;
                        }
                    }

                    if let Some(expected) = expected_420 {
                        if uv_size == expected {
                            return Self::Yuv420;
                        }
                    }

                    // Unknown chroma format - log and default to 4:2:0
                    abseil::vlog!(
                        2,
                        "Unknown chroma format: Y={}, UV={}, {}bit, assuming 4:2:0",
                        y_size,
                        uv_size,
                        bit_depth
                    );
                    Self::Yuv420
                }
            }
            _ => Self::Monochrome,
        }
    }
}

/// Video container format detected from file magic number
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoFormat {
    /// IVF container (VP9, AV1)
    Ivf,
    /// MP4 container (ISO BMFF)
    Mp4,
    /// MKV container (Matroska)
    Mkv,
    /// MPEG-TS container
    Ts,
    /// Raw Annex B bitstream (H.264, HEVC, VVC)
    AnnexB,
    /// Unknown format
    Unknown,
}

/// Detect video format from file header using magic number validation
///
/// This function validates the file format by checking the magic number
/// (file signature) at the beginning of the data. This prevents processing
/// malicious files with incorrect format headers.
///
/// # Arguments
///
/// * `data` - First bytes of the file (at least 12 bytes recommended)
///
/// # Returns
///
/// `VideoFormat` enum indicating the detected format
pub fn detect_format(data: &[u8]) -> VideoFormat {
    if data.len() < 4 {
        return VideoFormat::Unknown;
    }

    // Check for IVF magic number "DKIF"
    if &data[0..4] == b"DKIF" {
        return VideoFormat::Ivf;
    }

    // Check for MP4 ftyp box (ISO BMFF)
    // MP4 files start with a 4-byte size followed by "ftyp"
    if data.len() >= 8 && &data[4..8] == b"ftyp" {
        return VideoFormat::Mp4;
    }

    // Check for MKV/EBML header
    // EBML starts with: 0x1A 0x45 0xDF 0xA3
    if &data[0..4] == b"\x1a\x45\xdf\xa3" {
        return VideoFormat::Mkv;
    }

    // Check for MPEG-TS sync byte
    // TS packets start with 0x47 (sync byte)
    if data[0] == 0x47 {
        // Verify it's not a false positive by checking TS packet structure
        // TS packets are 188 bytes, check if second sync byte aligns
        if data.len() >= 189 && data[188] == 0x47 {
            return VideoFormat::Ts;
        }
    }

    // Check for Annex B start codes (H.264, HEVC, VVC)
    // Annex B starts with 0x00 0x00 0x00 0x01 or 0x00 0x00 0x01
    if data.len() >= 4 && (&data[0..4] == b"\x00\x00\x00\x01" || &data[0..3] == b"\x00\x00\x01") {
        return VideoFormat::AnnexB;
    }

    VideoFormat::Unknown
}

/// AV1 decoder using dav1d
pub struct Av1Decoder {
    decoder: Decoder,
    /// The frame headers of the packets sent so far, read with the full parser (see
    /// `av1_headers`): dav1d's Rust bindings expose neither the frame type nor the quantiser of
    /// a picture.
    headers: PacketHeaders,
    /// The frame type each reference slot holds, so that a repeated frame can be typed.
    ref_slots: RefSlotTypes,
    /// Type and `base_q_idx` of the picture the most recent packet shows; `None` where the
    /// packet does not say.
    shown_type: Option<FrameType>,
    shown_qp: Option<u8>,
}

// Implement the universal Decoder trait for Av1Decoder
impl crate::traits::Decoder for Av1Decoder {
    fn codec_type(&self) -> crate::traits::Codec {
        crate::traits::Codec::Av1
    }

    fn capabilities(&self) -> crate::traits::DecoderCapabilities {
        crate::traits::DecoderCapabilities {
            codec: crate::traits::Codec::Av1,
            max_width: 8192,
            max_height: 8192,
            supported_bit_depths: vec![8, 10, 12],
            hw_accel: false, // dav1d doesn't expose HW accel through Rust bindings
        }
    }

    fn send_data(&mut self, data: &[u8], timestamp: Option<i64>) -> Result<()> {
        self.send_data(data, timestamp.unwrap_or(0))
    }

    fn get_frame(&mut self) -> Result<DecodedFrame> {
        self.get_frame()
    }

    fn decode_all(&mut self, data: &[u8]) -> Result<Vec<DecodedFrame>> {
        self.decode_all(data)
    }

    fn flush(&mut self) {
        self.flush()
    }

    fn reset(&mut self) -> Result<()> {
        // Create a new decoder to reset state
        let new_decoder = Self::new()?;
        *self = new_decoder;
        Ok(())
    }
}

/// The chroma format of a dav1d picture layout (#842).
fn chroma_format_of(layout: dav1d::PixelLayout) -> ChromaFormat {
    match layout {
        dav1d::PixelLayout::I420 => ChromaFormat::Yuv420,
        dav1d::PixelLayout::I422 => ChromaFormat::Yuv422,
        dav1d::PixelLayout::I444 => ChromaFormat::Yuv444,
        dav1d::PixelLayout::I400 => ChromaFormat::Monochrome,
    }
}

/// Extract `base_q_idx` from raw AV1 OBU data.
///
/// This crate's frame type for an AV1 one; `None` for the types AV1 does not have.
fn from_av1_frame_type(frame_type: bitvue_engine::FrameType) -> Option<FrameType> {
    match frame_type {
        bitvue_engine::FrameType::Key => Some(FrameType::Key),
        bitvue_engine::FrameType::IntraOnly => Some(FrameType::Intra),
        // A switch frame is predicted from references like an inter frame.
        bitvue_engine::FrameType::Inter | bitvue_engine::FrameType::Switch => {
            Some(FrameType::Inter)
        }
        _ => None,
    }
}

/// The reference-slot events of a packet's headers; `None` when a header has no usable type or
/// slot, in which case the slots can no longer be followed.
fn header_events(headers: &[bitvue_av1_codec::FrameHeader]) -> Option<Vec<HeaderEvent>> {
    headers
        .iter()
        .map(|fh| {
            if fh.show_existing_frame {
                Some(HeaderEvent::ShowExisting {
                    slot: fh.frame_to_show_map_idx?,
                })
            } else {
                // A frame type AV1 does not have means the header was not read right: give up
                // on following the slots, as before.
                from_av1_frame_type(fh.frame_type)?;
                Some(HeaderEvent::Coded {
                    frame_type: fh.frame_type,
                    shown: fh.show_frame,
                    refresh: fh.refresh_frame_flags,
                })
            }
        })
        .collect()
}

/// IVF frame header with data offset for frame extraction
#[derive(Debug, Clone)]
struct IvfFrameHeaderWithOffset {
    timestamp: i64,
    offset: usize,
}

impl Av1Decoder {
    /// Creates a new AV1 decoder
    pub fn new() -> Result<Self> {
        Self::with_settings(Self::base_settings())
    }

    /// dav1d's defaults, except for two limits found by the `av1_decode` fuzz target:
    ///
    /// - A frame larger than AV1 level 6.3 allows is refused. Without it a 5 KB file declaring
    ///   65536x65536 made dav1d allocate over 10 GB for the picture.
    /// - Frame threading is off (`max_frame_delay = 1`; tile threads still run). With it on,
    ///   repeated decodes of a corrupt clip hung in `dav1d_get_picture` with every worker asleep.
    ///   It also makes `get_frame` return a frame right after the `send_data` that completes it,
    ///   instead of a pipeline-depth later.
    fn base_settings() -> dav1d::Settings {
        let mut settings = dav1d::Settings::new();
        settings.set_frame_size_limit(bitvue_av1_codec::MAX_FRAME_LUMA_SAMPLES as u32);
        settings.set_max_frame_delay(1);
        settings
    }

    fn with_settings(settings: dav1d::Settings) -> Result<Self> {
        let decoder =
            Decoder::with_settings(&settings).map_err(|e| DecodeError::Init(e.to_string()))?;
        Ok(Self {
            decoder,
            headers: PacketHeaders::new(),
            ref_slots: RefSlotTypes::default(),
            shown_type: None,
            shown_qp: None,
        })
    }

    /// Creates a new AV1 decoder with explicit film grain control.
    ///
    /// When `apply_grain` is `false`, dav1d outputs pre-grain frames (the raw
    /// decoded signal before film grain synthesis is applied).  Set to `true`
    /// for the default post-grain output.
    pub fn new_with_apply_grain(apply_grain: bool) -> Result<Self> {
        let mut settings = Self::base_settings();
        settings.set_apply_grain(apply_grain);
        Self::with_settings(settings)
    }

    /// Sends data to the decoder (clones the slice into an owned Vec)
    pub fn send_data(&mut self, data: &[u8], timestamp: i64) -> Result<()> {
        self.send_data_owned(data.to_vec(), timestamp)
    }

    /// Sends owned data to the decoder (zero-copy, moves the Vec)
    ///
    /// This is more efficient than `send_data` when you already have owned data,
    /// as it avoids cloning. Use this for IVF frame extraction.
    pub fn send_data_owned(&mut self, data: Vec<u8>, timestamp: i64) -> Result<()> {
        // After an EAGAIN dav1d holds the unconsumed input, and the wrapped decoder panics if
        // more is sent before it has taken that. Corrupt input reaches this state: a picture
        // error leaves the earlier EAGAIN unresolved.
        if let Err(e) = self.decoder.send_pending_data() {
            if e.is_again() {
                return Err(DecodeError::Decode(
                    "decoder has unconsumed input; its frames must be drained first".to_string(),
                ));
            }
            // Any other error means dav1d dropped that data; this frame can still be tried.
        }
        // Read the headers before the data goes to dav1d, which takes ownership of it.
        let headers = self.headers.read(&data);
        let sent = self
            .decoder
            .send_data(data, None, Some(timestamp), None)
            .map_err(|e| DecodeError::Decode(e.to_string()));
        if sent.is_err() {
            // dav1d dropped this data, so the reference state no longer matches its own.
            self.headers.lose();
        }
        let headers = headers.filter(|_| sent.is_ok());
        let events = headers.as_deref().and_then(header_events);
        // The slots follow only packets dav1d took and whose headers were all read.
        self.shown_type = match events {
            Some(events) => self.ref_slots.apply(&events).and_then(from_av1_frame_type),
            None => {
                self.ref_slots.forget();
                None
            }
        };
        self.shown_qp = headers
            .as_deref()
            .and_then(shown_header)
            .and_then(|h| h.base_q_idx);
        sent
    }

    /// Gets the next decoded frame
    pub fn get_frame(&mut self) -> Result<DecodedFrame> {
        let picture = self.decoder.get_picture().map_err(|e| {
            let err_str = e.to_string();
            // EAGAIN/"Try again" is expected when no frame is ready yet - not an error
            if err_str.contains("EAGAIN") || err_str.contains("Try again") {
                abseil::vlog!(
                    2,
                    "No frame available yet (EAGAIN) - this is normal during decoding"
                );
                DecodeError::NoFrame
            } else {
                abseil::LOG!(ERROR, "Failed to get picture from decoder: {}", e);
                DecodeError::Decode(err_str)
            }
        })?;

        let frame = self.picture_to_frame(&picture)?;

        // Validate frame before returning
        validate_frame(&frame)?;

        abseil::vlog!(
            2,
            "Decoded frame: {}x{} {}bit {:?}",
            frame.width,
            frame.height,
            frame.bit_depth,
            frame.frame_type
        );

        Ok(frame)
    }

    /// Convert a dav1d Picture to DecodedFrame
    fn picture_to_frame(&mut self, picture: &dav1d::Picture) -> Result<DecodedFrame> {
        let width = picture.width();
        let height = picture.height();
        let bit_depth = picture.bit_depth() as u8;

        // Validate dimensions first
        if width == 0 || height == 0 {
            return Err(DecodeError::Decode(format!(
                "Invalid picture dimensions: {}x{}",
                width, height
            )));
        }

        // Extract Y plane
        let y_plane_ref = picture.plane(PlanarImageComponent::Y);

        // Validate that Y plane has data (catches malloc failures in dav1d C layer)
        if y_plane_ref.is_empty() {
            return Err(DecodeError::Decode(
                "Y plane is empty - possible memory allocation failure".to_string(),
            ));
        }

        let y_stride = picture.stride(PlanarImageComponent::Y) as usize;
        let y_plane = plane_utils::extract_y_plane(
            &y_plane_ref,
            width as usize,
            height as usize,
            y_stride,
            bit_depth,
        )?;

        // dav1d says the format: the label and the chroma plane sizes both follow it (#842).
        let chroma_format = chroma_format_of(picture.pixel_layout());

        // Extract U and V planes (if not monochrome)
        let (u_plane, u_stride, v_plane, v_stride): (
            Option<Vec<u8>>,
            usize,
            Option<Vec<u8>>,
            usize,
        ) = if chroma_format != ChromaFormat::Monochrome {
            let (chroma_width, chroma_height) =
                chroma_format.plane_dims(width as usize, height as usize);

            // Extract U plane references
            let u_plane_ref = picture.plane(PlanarImageComponent::U);
            let v_plane_ref = picture.plane(PlanarImageComponent::V);

            // Validate U plane has data (catches malloc failures)
            if u_plane_ref.is_empty() {
                return Err(DecodeError::Decode(
                    "U plane is empty - possible memory allocation failure".to_string(),
                ));
            }

            // Validate V plane has data (catches malloc failures)
            if v_plane_ref.is_empty() {
                return Err(DecodeError::Decode(
                    "V plane is empty - possible memory allocation failure".to_string(),
                ));
            }

            // Extract chroma strides
            let u_stride = picture.stride(PlanarImageComponent::U) as usize;
            let v_stride = picture.stride(PlanarImageComponent::V) as usize;

            // Parallel extraction of U and V planes using rayon
            // This is safe because U and V planes are independent
            let (u_result, v_result) = rayon::join(
                || {
                    let u_config = plane_utils::PlaneConfig::new(
                        chroma_width,
                        chroma_height,
                        u_stride,
                        bit_depth,
                    )?;
                    plane_utils::extract_plane(&u_plane_ref, u_config)
                },
                || {
                    let v_config = plane_utils::PlaneConfig::new(
                        chroma_width,
                        chroma_height,
                        v_stride,
                        bit_depth,
                    )?;
                    plane_utils::extract_plane(&v_plane_ref, v_config)
                },
            );

            let u_plane = u_result?;
            let v_plane = v_result?;

            (Some(u_plane), u_stride, Some(v_plane), v_stride)
        } else {
            (None, 0, None, 0)
        };

        // dav1d's Rust binding does not expose the frame type of a picture; it comes from the
        // packet that was sent (see `av1_headers`), `None` when that does not say.
        let frame_type = self.shown_type;

        // Nor the quantiser: `base_q_idx` of the shown frame, from the same packet.
        let qp_avg = self.shown_qp;

        Ok(DecodedFrame {
            width,
            height,
            bit_depth,
            y_plane: y_plane.into_boxed_slice().into(),
            y_stride,
            u_plane: u_plane.map(|v| v.into_boxed_slice().into()),
            u_stride,
            v_plane: v_plane.map(|v| v.into_boxed_slice().into()),
            v_stride,
            timestamp: picture.timestamp().unwrap_or(0),
            frame_type,
            qp_avg,
            chroma_format,
        })
    }

    /// Decodes all frames from data (supports IVF container or raw OBU)
    ///
    /// All or nothing: a packet the decoder refuses or whose picture fails is the error, naming
    /// the packet and its cause (#843); a raw OBU stream is one packet, `packet 0 (ts=0)` (#847).
    /// No picture at all is an error too. [`Self::decode_ivf_report`] keeps every
    /// picture that did decode along with each failure.
    pub fn decode_all(&mut self, data: &[u8]) -> Result<Vec<DecodedFrame>> {
        // Check if it's IVF format and extract frame data
        if data.len() >= 4 && &data[0..4] == b"DKIF" {
            // IVF container - extract frames and decode each separately
            self.decode_ivf_report(data)?.into_frames()
        } else {
            // Raw OBU data: one packet, by the same rules as an IVF packet (#847)
            decode_raw(self, data.to_vec())
        }
    }

    /// Decodes all frames from a file path with streaming I/O
    ///
    /// This is more memory-efficient than `decode_all` for large files because:
    /// - Uses buffered I/O (4MB buffer) to avoid loading entire file into memory
    /// - Streams data in chunks instead of allocating everything upfront
    /// - Better cache efficiency with sequential reads
    ///
    /// # Performance
    ///
    /// - Startup: ~5x faster (no need to load entire file first)
    /// - Memory: 25x less memory usage for large files
    /// - Same decode performance once data is loaded
    ///
    /// # Arguments
    ///
    /// * `path` - Path to the video file to decode
    ///
    /// # Returns
    ///
    /// Vector of decoded frames
    pub fn decode_from_file<P: AsRef<Path>>(&mut self, path: P) -> Result<Vec<DecodedFrame>> {
        use std::fs::File;
        use std::io::{BufReader, Read};

        let path_buf = path.as_ref();

        // Security: Validate path doesn't escape working directory
        let canonical = path_buf
            .canonicalize()
            .map_err(|e| DecodeError::Decode(format!("Invalid path: {}", e)))?;

        // Canonicalised the same way as the path: on Windows `canonicalize` returns `\\?\C:\...`
        // while `current_dir` is `C:\...`, so every path below the working directory was refused.
        let current_dir = std::env::current_dir()
            .and_then(|dir| dir.canonicalize())
            .unwrap_or_else(|_| PathBuf::from("."));

        if !canonical.starts_with(&current_dir) {
            return Err(DecodeError::Decode(
                "Path outside working directory not allowed".to_string(),
            ));
        }

        // Open file and wrap in BufReader for buffered I/O
        let file = File::open(&canonical)
            .map_err(|e| DecodeError::Decode(format!("Failed to open file: {}", e)))?;

        // Security: Validate file size before reading to prevent DoS via memory exhaustion
        let metadata = file
            .metadata()
            .map_err(|e| DecodeError::Decode(format!("Failed to get file metadata: {}", e)))?;
        let file_size = metadata.len();

        if file_size > MAX_FILE_SIZE {
            return Err(DecodeError::Decode(format!(
                "File size {} bytes exceeds maximum {} bytes",
                file_size, MAX_FILE_SIZE
            )));
        }

        // Use smaller buffer for streaming reads (16KB instead of loading entire file)
        // This reduces memory usage and allows faster startup
        let mut reader = BufReader::with_capacity(16 * 1024, file);

        // Read just enough for format detection (first 32 bytes)
        let mut header = [0u8; 32];
        reader
            .read_exact(&mut header)
            .map_err(|e| DecodeError::Decode(format!("Failed to read file header: {}", e)))?;

        // Security: Validate file format using magic number detection
        let format = detect_format(&header);
        match format {
            VideoFormat::Ivf | VideoFormat::AnnexB => {
                // Supported formats - proceed
            }
            VideoFormat::Unknown => {
                return Err(DecodeError::Decode(
                    "Unknown video format - could not detect from magic number".to_string(),
                ));
            }
            _ => {
                return Err(DecodeError::Decode(format!(
                    "Unsupported video format: {:?}. This decoder only supports IVF and raw Annex B bitstreams.",
                    format
                )));
            }
        }

        // Decode frames in streaming fashion - read and process frame by frame
        match format {
            VideoFormat::Ivf => self
                .decode_ivf_streaming(&mut reader, file_size as usize)?
                .into_frames(),
            VideoFormat::AnnexB => {
                // For Annex B, we need to load all data (no frame boundaries)
                // Fall back to original behavior for now
                let mut data = Vec::with_capacity(file_size as usize);
                data.extend_from_slice(&header);
                reader
                    .read_to_end(&mut data)
                    .map_err(|e| DecodeError::Decode(format!("Failed to read file: {}", e)))?;
                self.decode_all(&data)
            }
            _ => unreachable!(), // Already handled above
        }
    }

    /// Read IVF frame header (12 bytes)
    ///
    /// Returns (frame_size, timestamp) or None if EOF/incomplete
    fn read_ivf_frame_header<R: std::io::Read>(reader: &mut R) -> Result<Option<(usize, i64)>> {
        let mut frame_header_buf = [0u8; 12];
        let bytes_read = reader
            .read(&mut frame_header_buf)
            .map_err(|e| DecodeError::Decode(format!("Failed to read frame header: {}", e)))?;

        if bytes_read < 12 {
            // End of file or incomplete frame header
            return Ok(None);
        }

        let frame_size = u32::from_le_bytes([
            frame_header_buf[0],
            frame_header_buf[1],
            frame_header_buf[2],
            frame_header_buf[3],
        ]) as usize;

        if frame_size == 0 || frame_size > MAX_FRAME_SIZE {
            return Ok(None);
        }

        let timestamp = i64::from_le_bytes([
            frame_header_buf[4],
            frame_header_buf[5],
            frame_header_buf[6],
            frame_header_buf[7],
            frame_header_buf[8],
            frame_header_buf[9],
            frame_header_buf[10],
            frame_header_buf[11],
        ]);

        Ok(Some((frame_size, timestamp)))
    }

    /// Read exact frame data with retry logic
    fn read_exact_frame_data<R: std::io::Read>(
        reader: &mut R,
        frame_size: usize,
        frame_idx: i64,
    ) -> Result<Vec<u8>> {
        let mut frame_data = vec![0u8; frame_size];
        let mut bytes_read_total = 0;

        while bytes_read_total < frame_size {
            let n = reader
                .read(&mut frame_data[bytes_read_total..])
                .map_err(|e| DecodeError::Decode(format!("Failed to read frame data: {}", e)))?;
            if n == 0 {
                break;
            }
            bytes_read_total += n;
        }

        if bytes_read_total < frame_size {
            abseil::LOG!(
                WARNING,
                "Incomplete frame data at frame {}: expected {} bytes, got {}",
                frame_idx,
                frame_size,
                bytes_read_total
            );
            return Err(DecodeError::Decode("Incomplete frame data".to_string()));
        }

        Ok(frame_data)
    }

    /// Decode IVF file using streaming I/O (reads frame-by-frame)
    ///
    /// This significantly reduces memory usage by keeping only one frame
    /// in memory at a time instead of loading the entire file.
    fn decode_ivf_streaming<R: std::io::Read + std::io::Seek>(
        &mut self,
        reader: &mut std::io::BufReader<R>,
        file_size: usize,
    ) -> Result<DecodeReport> {
        use std::io::{Read, Seek, SeekFrom};

        // Parse IVF header first (32 bytes)
        let mut header_buf = [0u8; 32];

        // Seek back to start to read header. Through the BufReader itself: seeking the inner file
        // behind its back left the buffered bytes and the file position out of step, so after the
        // first 16 KB it re-read the file from byte 32 and lost or corrupted the later frames.
        reader
            .seek(SeekFrom::Start(0))
            .map_err(|e| DecodeError::Decode(format!("Failed to seek: {}", e)))?;
        reader
            .read_exact(&mut header_buf)
            .map_err(|e| DecodeError::Decode(format!("Failed to read IVF header: {}", e)))?;

        let (header_size, _frame_count) = self.parse_ivf_header(&header_buf)?;
        let mut frame_idx = 0i64;
        let mut remaining = file_size.saturating_sub(header_size);

        // Read the packets one at a time, as they are decoded.
        let packets = std::iter::from_fn(|| {
            if remaining == 0 || frame_idx >= MAX_FRAMES_PER_FILE as i64 {
                return None;
            }
            let (frame_size, timestamp) = match Self::read_ivf_frame_header(reader) {
                Ok(Some(header)) => header,
                Ok(None) => return None,
                Err(e) => return Some(Err(e)),
            };
            // A frame cut short is an error, as in `decode_ivf`: stopping quietly here made
            // `Ok` with the frames before the cut look like a complete decode.
            let packet = Self::read_exact_frame_data(reader, frame_size, frame_idx)
                .map(|data| (data, timestamp));
            remaining = remaining.saturating_sub(12 + frame_size);
            frame_idx += 1;
            Some(packet)
        });
        decode_packets(self, packets)
    }

    /// Decodes an IVF stream packet by packet, keeping every picture that decodes and each
    /// packet that fails (#843): a packet the decoder refuses, a picture error after a packet,
    /// an error of the end-of-stream drain. A failure does not stop the decode, so the pictures
    /// before and after a corrupt packet are all kept. A broken container (header, packet
    /// sizes) is still the error of the whole call.
    pub fn decode_ivf_report(&mut self, data: &[u8]) -> Result<DecodeReport> {
        let (header_size, _frame_count) = self.parse_ivf_header(data)?;
        let mut packets = Vec::new();
        let mut offset = header_size;
        while let Some((frame_header, frame_end)) =
            Self::parse_next_ivf_frame(data, offset, packets.len() as i64)?
        {
            packets.push((frame_header.offset..frame_end, frame_header.timestamp));
            offset = frame_end;
        }
        let packets = packets
            .into_iter()
            .map(|(range, timestamp)| Ok((data[range].to_vec(), timestamp)));
        decode_packets(self, packets)
    }

    /// Parse IVF header from data, returning (header_size, frame_count)
    fn parse_ivf_header(&self, data: &[u8]) -> Result<(usize, usize)> {
        if data.len() < 32 {
            return Err(DecodeError::Decode("IVF data too short".to_string()));
        }

        // Safe header bytes access using get()
        let header_bytes = data
            .get(0..32)
            .ok_or_else(|| DecodeError::Decode("IVF header data incomplete".to_string()))?;

        let header_size_bytes: [u8; 2] = header_bytes
            .get(6..8)
            .ok_or_else(|| DecodeError::Decode("IVF header too short for header_size".to_string()))?
            .try_into()
            .map_err(|_| DecodeError::Decode("IVF header_size bytes invalid".to_string()))?;
        let header_size = u16::from_le_bytes(header_size_bytes) as usize;

        let frame_count_bytes: [u8; 4] = header_bytes
            .get(24..28)
            .ok_or_else(|| DecodeError::Decode("IVF header too short for frame_count".to_string()))?
            .try_into()
            .map_err(|_| DecodeError::Decode("IVF frame_count bytes invalid".to_string()))?;
        let frame_count = u32::from_le_bytes(frame_count_bytes) as usize;

        Ok((header_size, frame_count))
    }

    /// Parse next IVF frame header from data at offset
    ///
    /// Returns None when end of data is reached, Some(Ok(...)) on success,
    /// Some(Err(...)) on parse error.
    fn parse_next_ivf_frame(
        data: &[u8],
        offset: usize,
        frame_idx: i64,
    ) -> Result<Option<(IvfFrameHeaderWithOffset, usize)>> {
        if frame_idx >= MAX_FRAMES_PER_FILE as i64 {
            return Err(DecodeError::Decode(
                "IVF file contains too many frames".to_string(),
            ));
        }

        // Check if we have at least 12 bytes for frame header
        let frame_header_bytes = data.get(offset..offset + 12);
        let frame_header_bytes = match frame_header_bytes {
            Some(bytes) => bytes,
            None => return Ok(None), // End of data
        };

        let size_bytes: [u8; 4] = frame_header_bytes
            .get(0..4)
            .ok_or_else(|| DecodeError::Decode("IVF frame size bytes incomplete".to_string()))?
            .try_into()
            .map_err(|_| DecodeError::Decode("IVF frame size bytes invalid".to_string()))?;
        let frame_size = u32::from_le_bytes(size_bytes);

        if frame_size > MAX_FRAME_SIZE as u32 {
            return Err(DecodeError::Decode(
                "IVF frame size exceeds maximum allowed".to_string(),
            ));
        }

        let ts_bytes: [u8; 8] = frame_header_bytes
            .get(4..12)
            .ok_or_else(|| DecodeError::Decode("IVF timestamp bytes incomplete".to_string()))?
            .try_into()
            .map_err(|_| DecodeError::Decode("IVF timestamp bytes invalid".to_string()))?;
        let timestamp_u64 = u64::from_le_bytes(ts_bytes);

        if timestamp_u64 > i64::MAX as u64 {
            return Err(DecodeError::Decode(
                "IVF frame timestamp is out of valid range".to_string(),
            ));
        }

        let data_offset = offset
            .checked_add(12)
            .ok_or_else(|| DecodeError::Decode("IVF frame offset overflow".to_string()))?;

        let frame_size_usize = frame_size as usize;
        let frame_end = data_offset
            .checked_add(frame_size_usize)
            .ok_or_else(|| DecodeError::Decode("IVF frame size overflow".to_string()))?;

        if frame_end > data.len() {
            return Err(DecodeError::Decode(
                "IVF frame data is incomplete or corrupt".to_string(),
            ));
        }

        Ok(Some((
            IvfFrameHeaderWithOffset {
                timestamp: timestamp_u64 as i64,
                offset: data_offset,
            },
            frame_end,
        )))
    }

    /// Drain remaining buffered frames from the decoder at end-of-stream, once all input data has
    /// been sent. Deliberately does NOT call `flush()` first -- `flush()` wraps `dav1d_flush()`,
    /// which is documented (dav1d.h) as clearing internal decoder state for *seeking*, not as an
    /// EOS-drain primitive. Calling it before this loop discards any frames still buffered in
    /// dav1d's internal (auto-detected multi-threaded by default) pipeline instead of returning
    /// them -- on a stream shorter than the thread-pipeline depth, that silently drops every
    /// frame. The correct EOS pattern, per dav1d.h's own example, is to just call `get_picture()`
    /// until it returns EAGAIN, with no flush involved.
    ///
    /// Each picture is read through [`Self::get_frame`], so it is converted and validated like
    /// any other. EAGAIN (`NoFrame`) ends the drain with `Ok`. Any other error (a dav1d decode
    /// error, a picture that does not convert or validate) is returned with its cause, and the
    /// pictures drained before it stay in `decoded_frames` (#823; it used to be logged and the
    /// drain went on, so the result was always `Ok`). With `max_frame_delay = 1` dav1d reports a
    /// corrupt packet from `send_data` rather than here (measured on 1872 corrupted packets).
    pub fn drain_decoder_frames(&mut self, decoded_frames: &mut Vec<DecodedFrame>) -> Result<()> {
        drain_frames(|| self.get_frame(), decoded_frames)
    }

    /// Flushes the decoder
    pub fn flush(&mut self) {
        self.decoder.flush();
        // dav1d drops its references on a flush; the next frame to trust is a key frame.
        self.headers.lose();
        self.ref_slots.forget();
        self.shown_type = None;
        self.shown_qp = None;
    }
}

/// A packet whose decode failed (#843).
#[derive(Debug)]
pub struct PacketFailure {
    /// Index of the packet in the stream; `None` for the end-of-stream drain.
    pub packet: Option<usize>,
    /// The packet's container timestamp; `None` for the end-of-stream drain.
    pub timestamp: Option<i64>,
    /// Why: the decoder refused the packet, or reading its pictures failed.
    pub error: DecodeError,
}

/// What decoding a stream packet by packet gave: every picture that decoded, in output order,
/// and every packet that failed, in stream order.
#[derive(Debug, Default)]
pub struct DecodeReport {
    pub frames: Vec<DecodedFrame>,
    pub failures: Vec<PacketFailure>,
}

impl DecodeReport {
    /// The pictures if no packet failed. Otherwise the first failure is the error, with its
    /// packet, its cause and how much did decode; no picture at all is an error too.
    pub fn into_frames(self) -> Result<Vec<DecodedFrame>> {
        if let Some(first) = self.failures.first() {
            let at = match (first.packet, first.timestamp) {
                (Some(packet), Some(ts)) => format!("packet {packet} (ts={ts})"),
                _ => "end-of-stream drain".to_string(),
            };
            return Err(DecodeError::Decode(format!(
                "{at}: {} ({} frame(s) decoded, {} failure(s))",
                first.error,
                self.frames.len(),
                self.failures.len()
            )));
        }
        if self.frames.is_empty() {
            return Err(DecodeError::Decode(
                "Failed to decode any frames".to_string(),
            ));
        }
        Ok(self.frames)
    }
}

/// The two decoder calls [`decode_packets`] makes: the seam its tests script.
trait PacketDecoder {
    fn send_packet(&mut self, data: Vec<u8>, timestamp: i64) -> Result<()>;
    fn next_frame(&mut self) -> Result<DecodedFrame>;
}

impl PacketDecoder for Av1Decoder {
    fn send_packet(&mut self, data: Vec<u8>, timestamp: i64) -> Result<()> {
        self.send_data_owned(data, timestamp)
    }

    fn next_frame(&mut self) -> Result<DecodedFrame> {
        self.get_frame()
    }
}

/// Feeds `packets` to `decoder` in order and reads each packet's pictures up to `NoFrame`, then
/// drains the end of the stream (#843). A refused packet and any picture error other than
/// `NoFrame` are recorded against their packet and decoding goes on with the next one; a
/// packet the iterator cannot produce (a broken container) ends the call with that error.
fn decode_packets<D: PacketDecoder>(
    decoder: &mut D,
    packets: impl Iterator<Item = Result<(Vec<u8>, i64)>>,
) -> Result<DecodeReport> {
    let mut report = DecodeReport::default();
    for (index, packet) in packets.enumerate() {
        let (data, timestamp) = packet?;
        let failure = |error| PacketFailure {
            packet: Some(index),
            timestamp: Some(timestamp),
            error,
        };
        if let Err(e) = decoder.send_packet(data, timestamp) {
            report.failures.push(failure(e));
        }
        // Also after a failed send: EAGAIN means "take the frames out first".
        if let Err(e) = drain_frames(|| decoder.next_frame(), &mut report.frames) {
            report.failures.push(failure(e));
        }
    }
    if let Err(error) = drain_frames(|| decoder.next_frame(), &mut report.frames) {
        report.failures.push(PacketFailure {
            packet: None,
            timestamp: None,
            error,
        });
    }
    Ok(report)
}

/// A raw OBU stream (#847): the whole buffer is one packet, decoded by [`decode_packets`] with
/// timestamp 0, so `NoFrame` alone means "no more" and any other error is the result, naming its
/// cause and how much did decode (it used to stop quietly at a decode error and return the
/// pictures before it).
fn decode_raw<D: PacketDecoder>(decoder: &mut D, data: Vec<u8>) -> Result<Vec<DecodedFrame>> {
    decode_packets(decoder, std::iter::once(Ok((data, 0))))?.into_frames()
}

/// The end-of-stream drain over `next_frame` (#823): every picture up to the first
/// `NoFrame`, which is the end, and nothing past it. Any other error ends the drain as its
/// result, with its cause; the pictures before it stay in `decoded_frames`. The same rule as the
/// sidecar's `FrameFeed` (#822).
pub(crate) fn drain_frames(
    mut next_frame: impl FnMut() -> Result<DecodedFrame>,
    decoded_frames: &mut Vec<DecodedFrame>,
) -> Result<()> {
    loop {
        match next_frame() {
            Ok(frame) => decoded_frames.push(frame),
            Err(DecodeError::NoFrame) => return Ok(()),
            Err(e) => return Err(e),
        }
    }
}

/// Validates a decoded frame for correctness
pub fn validate_frame(frame: &DecodedFrame) -> Result<()> {
    // Validate dimensions
    if frame.width == 0 || frame.height == 0 {
        abseil::LOG!(
            ERROR,
            "Invalid frame dimensions: {}x{}",
            frame.width,
            frame.height
        );
        return Err(DecodeError::UnsupportedFormat);
    }

    // Planes hold one byte per sample up to 8 bits, two (little-endian) above that.
    let bytes_per_sample: usize = if frame.bit_depth > 8 { 2 } else { 1 };

    // Validate Y plane size
    let expected_y_size = (frame.width as usize) * (frame.height as usize) * bytes_per_sample;
    if frame.y_plane.len() != expected_y_size {
        abseil::LOG!(
            ERROR,
            "Y plane size mismatch: expected {}, got {}",
            expected_y_size,
            frame.y_plane.len()
        );
        return Err(DecodeError::UnsupportedFormat);
    }

    // Validate U/V planes if present
    if let (Some(u_plane), Some(v_plane)) = (&frame.u_plane, &frame.v_plane) {
        // Check common chroma subsampling formats with overflow protection
        let chroma_size = |format: ChromaFormat, name: &str| {
            let (w, h) = format.plane_dims(frame.width as usize, frame.height as usize);
            w.checked_mul(h)
                .and_then(|v| v.checked_mul(bytes_per_sample))
                .ok_or_else(|| DecodeError::Decode(format!("YUV {name} size calculation overflow")))
        };
        let size_420 = chroma_size(ChromaFormat::Yuv420, "4:2:0")?;
        let size_422 = chroma_size(ChromaFormat::Yuv422, "4:2:2")?;
        let size_444 = (frame.width as usize)
            .checked_mul(frame.height as usize)
            .and_then(|v| v.checked_mul(bytes_per_sample))
            .ok_or_else(|| {
                DecodeError::Decode("YUV 4:4:4 size calculation overflow".to_string())
            })?;

        let valid_sizes = [size_420, size_422, size_444];

        // U plane must match one of the valid chroma formats
        if !valid_sizes.contains(&u_plane.len()) {
            abseil::LOG!(
                ERROR,
                "U plane size invalid: got {}, expected {} (4:2:0), {} (4:2:2), or {} (4:4:4)",
                u_plane.len(),
                size_420,
                size_422,
                size_444
            );
            return Err(DecodeError::Decode(format!(
                "Invalid U plane size: {} (expected 4:2:0, 4:2:2, or 4:4:4)",
                u_plane.len()
            )));
        }

        // V plane must match one of the valid chroma formats
        if !valid_sizes.contains(&v_plane.len()) {
            abseil::LOG!(
                ERROR,
                "V plane size invalid: got {}, expected {} (4:2:0), {} (4:2:2), or {} (4:4:4)",
                v_plane.len(),
                size_420,
                size_422,
                size_444
            );
            return Err(DecodeError::Decode(format!(
                "Invalid V plane size: {} (expected 4:2:0, 4:2:2, or 4:4:4)",
                v_plane.len()
            )));
        }

        // U and V must have the same size
        if u_plane.len() != v_plane.len() {
            abseil::LOG!(
                ERROR,
                "U/V plane size mismatch: U={}, V={}",
                u_plane.len(),
                v_plane.len()
            );
            return Err(DecodeError::Decode(format!(
                "U/V plane size mismatch: U={}, V={}",
                u_plane.len(),
                v_plane.len()
            )));
        }
    }

    // Validate bit depth
    if frame.bit_depth != 8 && frame.bit_depth != 10 && frame.bit_depth != 12 {
        abseil::LOG!(WARNING, "Unusual bit depth: {}", frame.bit_depth);
    }

    abseil::vlog!(
        2,
        "Frame validation passed: {}x{} {}bit",
        frame.width,
        frame.height,
        frame.bit_depth
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_decoder_creation() {
        let decoder = Av1Decoder::new();
        assert!(decoder.is_ok());
    }

    #[test]
    fn test_decode_ivf_file() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("test_data/av1_test.ivf");

        if !path.exists() {
            // Skip test if file doesn't exist
            return;
        }

        let data = std::fs::read(&path).unwrap();
        let mut decoder = Av1Decoder::new().unwrap();
        let frames = decoder.decode_all(&data);

        assert!(frames.is_ok(), "Decode failed: {:?}", frames.err());
        let frames = frames.unwrap();

        // Frame count depends on test data - accept any non-zero count
        // (test file may have 2, 250, or other frame count depending on version)
        assert!(!frames.is_empty(), "Expected at least 1 frame");

        // Check first frame has valid dimensions (320x288 and 352x288 are common test resolutions)
        let first = &frames[0];
        assert!(
            first.width > 0 && first.width <= 4096,
            "Width should be positive and reasonable"
        );
        assert!(
            first.height > 0 && first.height <= 4096,
            "Height should be positive and reasonable"
        );
        assert_eq!(first.bit_depth, 8, "Bit depth should be 8");
    }

    #[test]
    fn av1_frame_types_map_to_this_crates_three() {
        use bitvue_engine::FrameType as Av1;
        assert_eq!(from_av1_frame_type(Av1::Key), Some(FrameType::Key));
        assert_eq!(from_av1_frame_type(Av1::Inter), Some(FrameType::Inter));
        assert_eq!(from_av1_frame_type(Av1::IntraOnly), Some(FrameType::Intra));
        // a switch frame is predicted from references like an inter frame
        assert_eq!(from_av1_frame_type(Av1::Switch), Some(FrameType::Inter));
        // the rest are not AV1 frame types
        for other in [Av1::BFrame, Av1::SI, Av1::SP, Av1::Unknown] {
            assert_eq!(from_av1_frame_type(other), None, "{other:?}");
        }
    }

    /// The packets of a clip below `test_data`.
    fn clip_packets(name: &str) -> Vec<Vec<u8>> {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../test_data")
            .join(name);
        let data = std::fs::read(path).unwrap();
        let (mut pos, mut out) = (32usize, Vec::new());
        while pos + 12 <= data.len() {
            let size = u32::from_le_bytes(data[pos..pos + 4].try_into().unwrap()) as usize;
            out.push(data[pos + 12..pos + 12 + size].to_vec());
            pos += 12 + size;
        }
        out
    }

    /// `av1_fuzz_dav1d_frame_thread_hang.ivf` has a packet dav1d refuses (the fourth) among
    /// packets it decodes. Once the reference state has diverged from dav1d's, no frame type or
    /// quantiser is reported for what follows, although dav1d keeps returning pictures.
    #[test]
    fn after_a_packet_dav1d_refuses_no_type_or_quantiser_is_reported() {
        let mut decoder = Av1Decoder::new().unwrap();
        let mut refused = false;
        let mut after = 0;
        for (i, packet) in clip_packets("av1_fuzz_dav1d_frame_thread_hang.ivf")
            .into_iter()
            .enumerate()
        {
            let sent = decoder.send_data_owned(packet, i as i64);
            let mut pictures = 0;
            while decoder.get_frame().is_ok() {
                pictures += 1;
            }
            refused |= sent.is_err();
            if refused {
                assert_eq!(
                    (decoder.shown_type, decoder.shown_qp),
                    (None, None),
                    "packet {i}"
                );
                after += pictures;
            }
        }
        assert!(refused, "the clip should hold a refused packet");
        assert!(
            after > 0,
            "dav1d should have kept returning pictures after it"
        );
    }

    /// After a flush nothing is known about the slots either, whatever dav1d does next.
    #[test]
    fn a_flush_forgets_the_reference_state() {
        let packets = clip_packets("av1_aomenc_testsrc2.ivf");
        let mut decoder = Av1Decoder::new().unwrap();
        decoder.send_data_owned(packets[0].clone(), 0).unwrap();
        assert_eq!(decoder.shown_type, Some(FrameType::Key));
        decoder.flush();
        assert_eq!((decoder.shown_type, decoder.shown_qp), (None, None));
        // an inter packet right after the flush: its picture type is not trusted ...
        let _ = decoder.send_data_owned(packets[3].clone(), 1);
        assert_eq!(decoder.shown_type, None);
        // ... until a key frame starts the state afresh
        decoder.send_data_owned(packets[0].clone(), 2).unwrap();
        assert_eq!(decoder.shown_type, Some(FrameType::Key));
        assert_eq!(decoder.shown_qp, Some(14));
    }

    // ---- the end-of-stream drain (#823) ------------------------------------------------------

    /// A scripted decoder for `drain_frames`: hands out `script` in order, then panics, so a
    /// drain that asks once more after its stop is caught; counts the calls.
    struct Script {
        steps: std::collections::VecDeque<Result<DecodedFrame>>,
        calls: usize,
    }

    impl Script {
        fn new(steps: Vec<Result<DecodedFrame>>) -> Self {
            Self {
                steps: steps.into(),
                calls: 0,
            }
        }

        fn next(&mut self) -> Result<DecodedFrame> {
            self.calls += 1;
            self.steps
                .pop_front()
                .expect("the drain asked past the end of its script")
        }
    }

    /// A 1x1 monochrome picture told apart by its timestamp.
    fn picture(timestamp: i64) -> DecodedFrame {
        DecodedFrame {
            width: 1,
            height: 1,
            bit_depth: 8,
            y_plane: vec![0u8].into(),
            y_stride: 1,
            u_plane: None,
            u_stride: 0,
            v_plane: None,
            v_stride: 0,
            timestamp,
            frame_type: None,
            qp_avg: None,
            chroma_format: ChromaFormat::Monochrome,
        }
    }

    fn drain(script: &mut Script, out: &mut Vec<DecodedFrame>) -> Result<()> {
        drain_frames(|| script.next(), out)
    }

    fn timestamps(frames: &[DecodedFrame]) -> Vec<i64> {
        frames.iter().map(|f| f.timestamp).collect()
    }

    /// `NoFrame` is the end: the drain stops at the first one, keeps every picture before it
    /// and asks nothing more (dav1d's EAGAIN after the last picture; it used to keep asking,
    /// 100 times on every clean stream).
    #[test]
    fn the_drain_ends_at_the_first_no_frame() {
        for pictures in [0usize, 1, 2, 99, 100, 150] {
            let mut steps: Vec<_> = (0..pictures as i64).map(|t| Ok(picture(t))).collect();
            steps.push(Err(DecodeError::NoFrame));
            // a picture after the end must not be taken
            steps.push(Ok(picture(-1)));
            let mut script = Script::new(steps);
            let mut out = vec![picture(-7)]; // what the caller already holds stays first
            drain(&mut script, &mut out).unwrap();
            let mut expected = vec![-7];
            expected.extend(0..pictures as i64);
            assert_eq!(timestamps(&out), expected, "{pictures} pictures");
            assert_eq!(script.calls, pictures + 1, "{pictures} pictures");
        }
    }

    /// Any other error is the drain's result, with its cause: the pictures before it stay in
    /// the output, nothing after it is asked for. Every error kind, at the start, in the middle
    /// and after many pictures.
    #[test]
    fn any_other_error_ends_the_drain_with_its_cause() {
        let errors = || {
            [
                DecodeError::Decode("Invalid argument".to_string()),
                DecodeError::Init("gone".to_string()),
                DecodeError::UnsupportedFormat,
            ]
        };
        for before in [0usize, 1, 3, 120] {
            for error in errors() {
                let expected_message = error.to_string();
                let mut steps: Vec<_> = (0..before as i64).map(|t| Ok(picture(t))).collect();
                steps.push(Err(error));
                steps.push(Ok(picture(-1)));
                steps.push(Err(DecodeError::NoFrame));
                let mut script = Script::new(steps);
                let mut out = Vec::new();
                let result = drain(&mut script, &mut out);
                let case = format!("{expected_message} after {before}");
                assert_eq!(
                    result.map_err(|e| e.to_string()),
                    Err(expected_message.clone()),
                    "{case}"
                );
                assert_eq!(
                    timestamps(&out),
                    (0..before as i64).collect::<Vec<_>>(),
                    "{case}"
                );
                assert_eq!(script.calls, before + 1, "{case}");
            }
        }
    }

    proptest::proptest! {
        /// Model: a script of `n` pictures and then one stop (`NoFrame` or an error) drains to
        /// exactly those `n` pictures, in order, with `Ok` for `NoFrame` and the error
        /// otherwise, in `n + 1` calls.
        #[test]
        fn the_drain_follows_its_model(n in 0usize..300, stop in 0u8..4) {
            let stop_with = |k: u8| match k {
                0 => DecodeError::NoFrame,
                1 => DecodeError::Decode("bad tile".to_string()),
                2 => DecodeError::UnsupportedFormat,
                _ => DecodeError::Init("x".to_string()),
            };
            let mut steps: Vec<_> = (0..n as i64).map(|t| Ok(picture(t))).collect();
            steps.push(Err(stop_with(stop)));
            let mut script = Script::new(steps);
            let mut out = Vec::new();
            let result = drain(&mut script, &mut out);
            proptest::prop_assert_eq!(timestamps(&out), (0..n as i64).collect::<Vec<_>>());
            proptest::prop_assert_eq!(script.calls, n + 1);
            match stop {
                0 => proptest::prop_assert!(result.is_ok()),
                k => proptest::prop_assert_eq!(
                    result.map_err(|e| e.to_string()),
                    Err(stop_with(k).to_string())
                ),
            }
        }
    }

    /// The real decoder: a clean clip drains to `Ok` with every picture not read yet, and a
    /// second drain finds nothing more and is `Ok` too (EAGAIN only, nothing invented).
    #[test]
    fn dav1d_drains_a_clean_clip_to_ok_and_then_to_nothing() {
        let packets = clip_packets("av1_aomenc_testsrc2.ivf");
        for read_while_sending in [true, false] {
            let mut decoder = Av1Decoder::new().unwrap();
            let mut frames = Vec::new();
            let mut sent = 0;
            for (i, packet) in packets.iter().enumerate() {
                // without reading, dav1d holds the next packet back: stop sending there
                if decoder.send_data(packet, i as i64).is_err() {
                    break;
                }
                sent += 1;
                if read_while_sending {
                    while let Ok(frame) = decoder.get_frame() {
                        frames.push(frame);
                    }
                }
            }
            decoder.drain_decoder_frames(&mut frames).unwrap();
            if read_while_sending {
                assert_eq!(frames.len(), 12);
            } else {
                assert!(
                    !frames.is_empty() && frames.len() <= sent,
                    "{}",
                    frames.len()
                );
            }
            let held = frames.len();
            decoder.drain_decoder_frames(&mut frames).unwrap();
            assert_eq!(
                frames.len(),
                held,
                "read_while_sending {read_while_sending}"
            );
        }
    }

    // ---- the packet loop of a whole-stream decode (#843) -------------------------------------

    /// One step of what a scripted decoder hands out after a packet.
    #[derive(Debug, Clone, Copy)]
    enum Step {
        /// A picture (numbered across the stream).
        Picture,
        /// `NoFrame`: this packet's pictures are done.
        Done,
        /// An error (`error_of`).
        Fail(u8),
    }

    fn error_of(kind: u8) -> DecodeError {
        match kind % 3 {
            0 => DecodeError::Decode("Invalid argument".to_string()),
            1 => DecodeError::UnsupportedFormat,
            _ => DecodeError::Init("lost".to_string()),
        }
    }

    /// A scripted packet: whether `send_packet` refuses it, and the steps it queues. Steps
    /// queued after a `Done` are read later: by the next packet's loop, or by the end-of-stream
    /// drain after the last packet.
    #[derive(Debug, Clone)]
    struct Scripted {
        refused: bool,
        steps: Vec<Step>,
    }

    struct FakeDecoder {
        script: std::collections::VecDeque<Scripted>,
        queued: std::collections::VecDeque<Step>,
        pictures: i64,
        sent: Vec<(Vec<u8>, i64)>,
    }

    impl FakeDecoder {
        fn new(packets: &[Scripted]) -> Self {
            Self {
                script: packets.iter().cloned().collect(),
                queued: Default::default(),
                pictures: 0,
                sent: Vec::new(),
            }
        }
    }

    impl PacketDecoder for FakeDecoder {
        fn send_packet(&mut self, data: Vec<u8>, timestamp: i64) -> Result<()> {
            self.sent.push((data, timestamp));
            let packet = self.script.pop_front().expect("more packets than scripted");
            self.queued.extend(packet.steps);
            if packet.refused {
                Err(DecodeError::Decode("refused".to_string()))
            } else {
                Ok(())
            }
        }

        fn next_frame(&mut self) -> Result<DecodedFrame> {
            match self.queued.pop_front() {
                Some(Step::Picture) => {
                    self.pictures += 1;
                    Ok(picture(self.pictures - 1))
                }
                Some(Step::Fail(kind)) => Err(error_of(kind)),
                Some(Step::Done) | None => Err(DecodeError::NoFrame),
            }
        }
    }

    /// Packets `0..n` with data `[i]` and timestamp `100 + i`.
    fn stream(n: usize) -> impl Iterator<Item = Result<(Vec<u8>, i64)>> {
        (0..n).map(|i| Ok((vec![i as u8], 100 + i as i64)))
    }

    fn ok(pictures: usize) -> Scripted {
        let mut steps = vec![Step::Picture; pictures];
        steps.push(Step::Done);
        Scripted {
            refused: false,
            steps,
        }
    }

    /// (packet, timestamp, message) of each failure.
    fn failures(report: &DecodeReport) -> Vec<(Option<usize>, Option<i64>, String)> {
        report
            .failures
            .iter()
            .map(|f| (f.packet, f.timestamp, f.error.to_string()))
            .collect()
    }

    /// A refused packet at the start, in the middle and at the end: it is a failure of that
    /// packet, the pictures of every other packet (before and after) are kept, and decoding
    /// goes on. The packets reach the decoder in order with their timestamps.
    #[test]
    fn a_refused_packet_is_reported_and_the_others_still_decode() {
        for bad in [0usize, 2, 4] {
            let mut packets: Vec<_> = (0..5).map(|_| ok(1)).collect();
            packets[bad] = Scripted {
                refused: true,
                steps: vec![Step::Done],
            };
            let mut decoder = FakeDecoder::new(&packets);
            let report = decode_packets(&mut decoder, stream(5)).unwrap();
            assert_eq!(timestamps(&report.frames), vec![0, 1, 2, 3], "bad {bad}");
            assert_eq!(
                failures(&report),
                vec![(
                    Some(bad),
                    Some(100 + bad as i64),
                    "Decode failed: refused".to_string()
                )],
                "bad {bad}"
            );
            let sent: Vec<_> = stream(5).map(|p| p.unwrap()).collect();
            assert_eq!(decoder.sent, sent);
        }
    }

    /// A refused packet whose earlier pictures are still waiting (dav1d's EAGAIN): they are
    /// read out after the refusal, not lost.
    #[test]
    fn pictures_waiting_behind_a_refused_send_are_still_read() {
        let packets = [
            ok(1),
            Scripted {
                refused: true,
                steps: vec![Step::Picture, Step::Picture, Step::Done],
            },
            ok(1),
        ];
        let report = decode_packets(&mut FakeDecoder::new(&packets), stream(3)).unwrap();
        assert_eq!(timestamps(&report.frames), vec![0, 1, 2, 3]);
        assert_eq!(report.failures.len(), 1);
        assert_eq!(report.failures[0].packet, Some(1));
    }

    /// A picture error at the start, in the middle and at the end of the stream, of every kind:
    /// the pictures before it are kept, the error is that packet's with its cause, the packets
    /// after it still decode, and what the decoder hands out after the error is read by the
    /// next packet rather than lost.
    #[test]
    fn a_picture_error_is_reported_against_its_packet() {
        for bad in [0usize, 2, 4] {
            for kind in 0..3u8 {
                let mut packets: Vec<_> = (0..5).map(|_| ok(1)).collect();
                packets[bad] = Scripted {
                    refused: false,
                    steps: vec![Step::Picture, Step::Fail(kind), Step::Picture, Step::Done],
                };
                let report = decode_packets(&mut FakeDecoder::new(&packets), stream(5)).unwrap();
                let case = format!("bad {bad} kind {kind}");
                // the picture after the error comes out with the next read: 6 in all
                assert_eq!(
                    timestamps(&report.frames),
                    (0..6).collect::<Vec<_>>(),
                    "{case}"
                );
                assert_eq!(
                    failures(&report),
                    vec![(
                        Some(bad),
                        Some(100 + bad as i64),
                        error_of(kind).to_string()
                    )],
                    "{case}"
                );
            }
        }
    }

    /// The end-of-stream drain: its pictures are kept and its error is a failure with no packet.
    #[test]
    fn the_end_of_stream_drain_is_part_of_the_report() {
        let packets = [Scripted {
            refused: false,
            steps: vec![Step::Picture, Step::Done, Step::Picture, Step::Fail(0)],
        }];
        let report = decode_packets(&mut FakeDecoder::new(&packets), stream(1)).unwrap();
        assert_eq!(timestamps(&report.frames), vec![0, 1]);
        assert_eq!(
            failures(&report),
            vec![(None, None, error_of(0).to_string())]
        );
        // no packets at all: the drain alone
        let report = decode_packets(&mut FakeDecoder::new(&[]), stream(0)).unwrap();
        assert!(report.frames.is_empty() && report.failures.is_empty());
    }

    /// A packet the container cannot give (a cut file) is the error of the whole call, after
    /// the packets before it were sent; nothing after it is asked for.
    #[test]
    fn a_broken_container_ends_the_decode() {
        let packets = [ok(1), ok(1)];
        let mut decoder = FakeDecoder::new(&packets);
        let cut = stream(1).chain(std::iter::once(Err(DecodeError::Decode(
            "Incomplete frame data".to_string(),
        ))));
        let err = decode_packets(&mut decoder, cut).unwrap_err();
        assert_eq!(err.to_string(), "Decode failed: Incomplete frame data");
        assert_eq!(decoder.sent.len(), 1);
    }

    /// `into_frames`: all pictures when nothing failed; the first failure, named by packet and
    /// timestamp (or as the drain), with the counts, when something did; an error for no
    /// picture at all.
    #[test]
    fn into_frames_is_all_or_the_first_failure() {
        let frames = || vec![picture(0), picture(1)];
        let failure = |packet: Option<usize>, ts: Option<i64>, kind| PacketFailure {
            packet,
            timestamp: ts,
            error: error_of(kind),
        };
        let clean = DecodeReport {
            frames: frames(),
            failures: vec![],
        };
        assert_eq!(timestamps(&clean.into_frames().unwrap()), vec![0, 1]);
        let failed = DecodeReport {
            frames: frames(),
            failures: vec![failure(Some(3), Some(7), 0), failure(None, None, 1)],
        };
        assert_eq!(
            failed.into_frames().unwrap_err().to_string(),
            "Decode failed: packet 3 (ts=7): Decode failed: Invalid argument \
             (2 frame(s) decoded, 2 failure(s))"
        );
        let drain = DecodeReport {
            frames: vec![],
            failures: vec![failure(None, None, 1)],
        };
        assert_eq!(
            drain.into_frames().unwrap_err().to_string(),
            "Decode failed: end-of-stream drain: Unsupported pixel format \
             (0 frame(s) decoded, 1 failure(s))"
        );
        assert_eq!(
            DecodeReport::default()
                .into_frames()
                .unwrap_err()
                .to_string(),
            "Decode failed: Failed to decode any frames"
        );
    }

    proptest::proptest! {
        /// Model: for any script of packets (refused or not, 0-3 pictures, ended by `NoFrame` or
        /// an error), the report holds every scripted picture in order and one failure per
        /// refusal and per error, in packet order (a refusal before its packet's error).
        #[test]
        fn the_packet_loop_follows_its_model(
            script in proptest::collection::vec(
                (proptest::bool::weighted(0.2), 0usize..4, proptest::option::weighted(0.3, 0u8..3)),
                0..40,
            )
        ) {
            let packets: Vec<Scripted> = script
                .iter()
                .map(|&(refused, pictures, error)| {
                    let mut steps = vec![Step::Picture; pictures];
                    steps.push(error.map_or(Step::Done, Step::Fail));
                    Scripted { refused, steps }
                })
                .collect();
            let report =
                decode_packets(&mut FakeDecoder::new(&packets), stream(packets.len())).unwrap();
            let total: usize = script.iter().map(|s| s.1).sum();
            proptest::prop_assert_eq!(timestamps(&report.frames), (0..total as i64).collect::<Vec<_>>());
            let mut expected = Vec::new();
            for (i, &(refused, _, error)) in script.iter().enumerate() {
                let at = (Some(i), Some(100 + i as i64));
                if refused {
                    expected.push((at.0, at.1, "Decode failed: refused".to_string()));
                }
                if let Some(kind) = error {
                    expected.push((at.0, at.1, error_of(kind).to_string()));
                }
            }
            proptest::prop_assert_eq!(failures(&report), expected);
        }
    }

    /// Every dav1d layout to its own format (#842): the label is not guessed from plane sizes.
    #[test]
    fn each_dav1d_layout_is_its_own_chroma_format() {
        use dav1d::PixelLayout as L;
        let pairs = [
            (L::I400, ChromaFormat::Monochrome),
            (L::I420, ChromaFormat::Yuv420),
            (L::I422, ChromaFormat::Yuv422),
            (L::I444, ChromaFormat::Yuv444),
        ];
        for (layout, format) in pairs {
            assert_eq!(chroma_format_of(layout), format, "{layout:?}");
        }
    }

    // ---- the raw OBU path of `decode_all` (#847) ----------------------------------------------

    /// The raw stream is one packet: its pictures up to `NoFrame`, then the end-of-stream drain.
    /// A refusal or a picture error of any kind, at the start, in the middle or in the drain, is
    /// the error, naming the packet and its cause; it used to be `Ok` with the pictures before
    /// it (`Err(Decode) => break`). The data reaches the decoder once, with timestamp 0.
    #[test]
    fn a_raw_stream_reports_any_error_but_no_frame() {
        let raw = |steps: Vec<Step>, refused| {
            let mut decoder = FakeDecoder::new(&[Scripted { refused, steps }]);
            let result = decode_raw(&mut decoder, vec![7, 8]).map(|f| timestamps(&f));
            assert_eq!(decoder.sent, vec![(vec![7, 8], 0)]);
            result.map_err(|e| e.to_string())
        };
        use Step::{Done, Fail, Picture};
        assert_eq!(raw(vec![Picture, Picture, Done], false), Ok(vec![0, 1]));
        // pictures past the first `NoFrame` come out in the end-of-stream drain
        assert_eq!(
            raw(vec![Picture, Done, Picture, Done], false),
            Ok(vec![0, 1])
        );
        for kind in 0..3u8 {
            let cause = error_of(kind).to_string();
            for before in [0usize, 1, 3] {
                let mut steps = vec![Picture; before];
                steps.extend([Fail(kind), Picture, Done]);
                assert_eq!(
                    raw(steps, false),
                    Err(format!(
                        "Decode failed: packet 0 (ts=0): {cause} ({} frame(s) decoded, 1 failure(s))",
                        before + 1
                    )),
                    "kind {kind} before {before}"
                );
            }
            // in the end-of-stream drain
            assert_eq!(
                raw(vec![Picture, Done, Fail(kind)], false),
                Err(format!(
                    "Decode failed: end-of-stream drain: {cause} (1 frame(s) decoded, 1 failure(s))"
                ))
            );
        }
        assert_eq!(
            raw(vec![Picture, Done], true),
            Err("Decode failed: packet 0 (ts=0): Decode failed: refused \
                 (1 frame(s) decoded, 1 failure(s))"
                .to_string())
        );
        assert_eq!(
            raw(vec![Done], false),
            Err("Decode failed: Failed to decode any frames".to_string())
        );
    }

    proptest::proptest! {
        /// Model: a raw stream (refused or not) whose pictures are interleaved with `NoFrame`s
        /// and errors is `Ok` with every picture exactly when nothing was refused, no error
        /// came up before the second `NoFrame` (the end of the drain) and a picture came out;
        /// otherwise it is the first failure as the error.
        #[test]
        fn the_raw_path_follows_its_model(
            refused in proptest::bool::weighted(0.2),
            steps in proptest::collection::vec(0u8..6, 0..30),
        ) {
            let steps: Vec<Step> = steps
                .iter()
                .map(|&k| match k {
                    0..=2 => Step::Picture,
                    3 => Step::Done,
                    k => Step::Fail(k),
                })
                .collect();
            let mut decoder = FakeDecoder::new(&[Scripted { refused, steps: steps.clone() }]);
            let result = decode_raw(&mut decoder, vec![1]);
            // the model: the packet's drain, then the end-of-stream drain, each up to its stop
            let mut queue = steps.iter();
            let (mut pictures, mut errors) = (0usize, Vec::new());
            if refused {
                errors.push("Decode failed: refused".to_string());
            }
            for _drain in 0..2 {
                for step in queue.by_ref() {
                    match step {
                        Step::Picture => pictures += 1,
                        Step::Done => break,
                        Step::Fail(k) => {
                            errors.push(error_of(*k).to_string());
                            break;
                        }
                    }
                }
            }
            match result {
                Ok(frames) => {
                    proptest::prop_assert!(errors.is_empty() && pictures > 0);
                    proptest::prop_assert_eq!(timestamps(&frames), (0..pictures as i64).collect::<Vec<_>>());
                }
                Err(e) => {
                    let e = e.to_string();
                    match errors.first() {
                        Some(first) => proptest::prop_assert!(e.contains(first.as_str()), "{} vs {}", e, first),
                        None => proptest::prop_assert_eq!(pictures, 0),
                    }
                }
            }
        }
    }

    /// The real decoder (dav1d) on a raw OBU stream (the clip's packets back to back): clean, it
    /// is the same pictures as the IVF clip; with packet `k` garbled, it is an error naming the
    /// cause, not `Ok` with the `k` pictures before it as it used to be.
    #[test]
    fn dav1d_reports_a_corrupt_raw_obu_stream() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../test_data/av1_aomenc_testsrc2.ivf");
        let ivf_frames = Av1Decoder::new()
            .unwrap()
            .decode_all(&std::fs::read(path).unwrap())
            .unwrap();
        let packets = clip_packets("av1_aomenc_testsrc2.ivf");
        let raw_frames = Av1Decoder::new()
            .unwrap()
            .decode_all(&packets.concat())
            .unwrap();
        assert_eq!(raw_frames.len(), ivf_frames.len());
        for (raw, ivf) in raw_frames.iter().zip(&ivf_frames) {
            assert_eq!(raw.y_plane, ivf.y_plane);
        }
        for k in [0usize, 1, 3, 11] {
            let mut data = packets[..=k].concat();
            let start = data.len() - packets[k].len();
            for b in data[start..].iter_mut().skip(4).step_by(3) {
                *b ^= 0xA5;
            }
            let err = Av1Decoder::new().unwrap().decode_all(&data).unwrap_err();
            assert!(
                err.to_string()
                    .starts_with("Decode failed: packet 0 (ts=0): "),
                "packet {k}: {err}"
            );
        }
    }

    /// The real decoder (dav1d): packet 3 of a clean clip garbled so dav1d refuses it. The
    /// report names packet 3, keeps the three pictures before it byte for byte, and goes on
    /// with the packets after it; `decode_all` is that failure as its error (it used to be `Ok`
    /// with the pictures that happened to decode). The streaming file path does the same.
    #[test]
    fn dav1d_reports_a_corrupt_packet_and_keeps_the_pictures_before_it() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../test_data/av1_aomenc_testsrc2.ivf");
        let clean = std::fs::read(path).unwrap();
        let clean_frames = Av1Decoder::new().unwrap().decode_all(&clean).unwrap();
        assert_eq!(clean_frames.len(), 12);
        // packet 3's payload: after the 32-byte file header and three 12-byte packet headers
        let packets = clip_packets("av1_aomenc_testsrc2.ivf");
        let start = 32 + packets[..3].iter().map(|p| 12 + p.len()).sum::<usize>() + 12;
        let mut corrupt = clean.clone();
        for b in corrupt[start..start + packets[3].len()]
            .iter_mut()
            .skip(4)
            .step_by(3)
        {
            *b ^= 0xA5;
        }

        let from_memory = Av1Decoder::new()
            .unwrap()
            .decode_ivf_report(&corrupt)
            .unwrap();
        let from_reader = Av1Decoder::new()
            .unwrap()
            .decode_ivf_streaming(
                &mut std::io::BufReader::new(std::io::Cursor::new(corrupt.clone())),
                corrupt.len(),
            )
            .unwrap();
        for report in [&from_memory, &from_reader] {
            assert_eq!(report.failures[0].packet, Some(3), "{:?}", failures(report));
            assert!(report.frames.len() >= 3);
            for (got, want) in report.frames[..3].iter().zip(&clean_frames) {
                assert_eq!(got.y_plane, want.y_plane);
                assert_eq!(got.u_plane, want.u_plane);
            }
        }
        assert_eq!(failures(&from_memory), failures(&from_reader));
        assert_eq!(from_memory.frames.len(), from_reader.frames.len());

        let err = Av1Decoder::new().unwrap().decode_all(&corrupt).unwrap_err();
        assert!(err.to_string().contains("packet 3 (ts="), "{err}");
    }
}
