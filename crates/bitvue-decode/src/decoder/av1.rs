//! [`Av1Decoder`]: dav1d behind this crate's frame type.

use super::packets::{decode_ivf_packets, decode_raw, drain_frames};
use super::{detect_format, validate_frame, ChromaFormat, DecodeError, DecodeReport};
use super::{DecodedFrame, FrameType, Result, VideoFormat};
use crate::plane_utils;
use bitvue_av1_codec::IvfPacketReader;
use bitvue_av1_codec::{shown_header, PacketHeaders};
use bitvue_av1_codec::{HeaderEvent, RefSlotTypes};
use bitvue_engine::limits::MAX_FILE_SIZE;
use dav1d::{Decoder, PlanarImageComponent};
use std::path::{Path, PathBuf};

/// AV1 decoder using dav1d
pub struct Av1Decoder {
    pub(super) decoder: Decoder,
    /// The frame headers of the packets sent so far, read with the full parser (see
    /// `av1_headers`): dav1d's Rust bindings expose neither the frame type nor the quantiser of
    /// a picture.
    headers: PacketHeaders,
    /// The frame type each reference slot holds, so that a repeated frame can be typed.
    ref_slots: RefSlotTypes,
    /// Type and `base_q_idx` of the picture the most recent packet shows; `None` where the
    /// packet does not say.
    pub(super) shown_type: Option<FrameType>,
    pub(super) shown_qp: Option<u8>,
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
pub(super) fn chroma_format_of(layout: dav1d::PixelLayout) -> ChromaFormat {
    match layout {
        dav1d::PixelLayout::I420 => ChromaFormat::Yuv420,
        dav1d::PixelLayout::I422 => ChromaFormat::Yuv422,
        dav1d::PixelLayout::I444 => ChromaFormat::Yuv444,
        dav1d::PixelLayout::I400 => ChromaFormat::Monochrome,
    }
}

/// This crate's frame type for an AV1 one; `None` for the types AV1 does not have.
pub(super) fn from_av1_frame_type(frame_type: bitvue_engine::FrameType) -> Option<FrameType> {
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
        let (u_plane, u_stride, v_plane, v_stride) =
            extract_chroma_planes(picture, chroma_format, width, height, bit_depth)?;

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
        use std::io::{BufReader, Read};

        let (file, file_size) = open_below_working_dir(path.as_ref())?;

        // Use smaller buffer for streaming reads (16KB instead of loading entire file)
        // This reduces memory usage and allows faster startup
        let mut reader = BufReader::with_capacity(16 * 1024, file);
        let (header, format) = read_signature(&mut reader)?;

        // Decode frames in streaming fashion - read and process frame by frame
        match format {
            VideoFormat::Ivf => self
                .decode_ivf_streaming(&mut reader, &header)?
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
            _ => unreachable!(), // `read_signature` lets only these two through
        }
    }

    /// Decodes an IVF file packet by packet as it is read (#939): only one packet is held at a
    /// time. `reader` has read the 32-byte `header`; the packets start at its `header_size`.
    /// Gives the same report as [`Self::decode_ivf_report`] on the file's bytes: both read the
    /// packets with [`IvfPacketReader`], so a short read (a `BufReader` at the end of its
    /// buffer) is not mistaken for the end of the file.
    pub(super) fn decode_ivf_streaming<R: std::io::Read + std::io::Seek>(
        &mut self,
        reader: &mut std::io::BufReader<R>,
        header: &[u8; 32],
    ) -> Result<DecodeReport> {
        use std::io::{Seek, SeekFrom};

        let header_size = bitvue_av1_codec::parse_ivf_header(header)
            .map_err(|e| DecodeError::Decode(e.to_string()))?
            .header_size;
        // Through the BufReader itself: seeking the inner file behind its back left the
        // buffered bytes and the file position out of step.
        reader
            .seek(SeekFrom::Start(u64::from(header_size)))
            .map_err(|e| DecodeError::Decode(format!("Failed to seek: {}", e)))?;
        decode_ivf_packets(self, IvfPacketReader::new(reader, usize::from(header_size)))
    }

    /// Decodes an IVF stream packet by packet, keeping every picture that decodes and each
    /// packet that fails (#843): a packet the decoder refuses, a picture error after a packet,
    /// an error of the end-of-stream drain. A failure does not stop the decode, so the pictures
    /// before and after a corrupt packet are all kept. A packet cut short or a garbage packet
    /// size ends the stream there: the packets before it are decoded and the cut is one more
    /// failure, at its packet index, without a timestamp (#928). A broken file header, more
    /// than `MAX_FRAMES_PER_FILE` packets or a timestamp past `i64::MAX` is still the error of
    /// the whole call.
    pub fn decode_ivf_report(&mut self, data: &[u8]) -> Result<DecodeReport> {
        let header_size = bitvue_av1_codec::parse_ivf_header(data)
            .map_err(|e| DecodeError::Decode(e.to_string()))?
            .header_size as usize;
        let packets = data.get(header_size..).unwrap_or_default();
        decode_ivf_packets(self, IvfPacketReader::new(packets, header_size))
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

/// Opens `path` for [`Av1Decoder::decode_from_file`], with its size: the resolved path must lie
/// below the working directory and the file must not be larger than `MAX_FILE_SIZE`.
fn open_below_working_dir(path: &Path) -> Result<(std::fs::File, u64)> {
    // Security: Validate path doesn't escape working directory
    let canonical = path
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
    let file = std::fs::File::open(&canonical)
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
    Ok((file, file_size))
}

/// Reads the first 32 bytes of a file and the format their magic number names; only IVF and
/// Annex B are let through (security: the format is validated from the magic number).
fn read_signature(reader: &mut impl std::io::Read) -> Result<([u8; 32], VideoFormat)> {
    let mut header = [0u8; 32];
    reader
        .read_exact(&mut header)
        .map_err(|e| DecodeError::Decode(format!("Failed to read file header: {}", e)))?;

    let format = detect_format(&header);
    match format {
        VideoFormat::Ivf | VideoFormat::AnnexB => Ok((header, format)),
        VideoFormat::Unknown => Err(DecodeError::Decode(
            "Unknown video format - could not detect from magic number".to_string(),
        )),
        _ => Err(DecodeError::Decode(format!(
            "Unsupported video format: {:?}. This decoder only supports IVF and raw Annex B bitstreams.",
            format
        ))),
    }
}

/// The U and V planes of `picture` packed to their `plane_dims` size, with their strides; none
/// (and strides 0) for a monochrome picture. An empty plane (a failed allocation in dav1d) is an
/// error. The two planes are independent, so they are copied in parallel.
fn extract_chroma_planes(
    picture: &dav1d::Picture,
    chroma_format: ChromaFormat,
    width: u32,
    height: u32,
    bit_depth: u8,
) -> Result<(Option<Vec<u8>>, usize, Option<Vec<u8>>, usize)> {
    if chroma_format == ChromaFormat::Monochrome {
        return Ok((None, 0, None, 0));
    }
    let (chroma_width, chroma_height) = chroma_format.plane_dims(width as usize, height as usize);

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

    let packed = |plane: &[u8], stride: usize| {
        let config = plane_utils::PlaneConfig::new(chroma_width, chroma_height, stride, bit_depth)?;
        plane_utils::extract_plane(plane, config)
    };
    // Parallel extraction of U and V planes using rayon
    let (u_result, v_result) = rayon::join(
        || packed(&u_plane_ref, u_stride),
        || packed(&v_plane_ref, v_stride),
    );

    let u_plane = u_result?;
    let v_plane = v_result?;

    Ok((Some(u_plane), u_stride, Some(v_plane), v_stride))
}
