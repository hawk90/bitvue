//! The decoded frame every decoder of this crate hands out, and its validation.

use super::{DecodeError, Result};
use std::sync::Arc;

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

    /// Bytes of each chroma plane of a `width` x `height` picture at `bytes_per_sample`;
    /// `None` if that overflows `usize`.
    fn plane_bytes(self, width: usize, height: usize, bytes_per_sample: usize) -> Option<usize> {
        let (w, h) = self.plane_dims(width, height);
        w.checked_mul(h)?.checked_mul(bytes_per_sample)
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
                    let expected_422 = Self::Yuv422.plane_bytes(width, height, bytes_per_sample);
                    let expected_420 = Self::Yuv420.plane_bytes(width, height, bytes_per_sample);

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
        validate_chroma_planes(frame, u_plane, v_plane, bytes_per_sample)?;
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

/// The chroma half of [`validate_frame`]: each of U and V holds the samples of a 4:2:0, 4:2:2
/// or 4:4:4 plane of the frame's size, and both the same number.
#[inline]
fn validate_chroma_planes(
    frame: &DecodedFrame,
    u_plane: &[u8],
    v_plane: &[u8],
    bytes_per_sample: usize,
) -> Result<()> {
    // Check common chroma subsampling formats with overflow protection
    let chroma_size = |format: ChromaFormat, name: &str| {
        format
            .plane_bytes(
                frame.width as usize,
                frame.height as usize,
                bytes_per_sample,
            )
            .ok_or_else(|| DecodeError::Decode(format!("YUV {name} size calculation overflow")))
    };
    let size_420 = chroma_size(ChromaFormat::Yuv420, "4:2:0")?;
    let size_422 = chroma_size(ChromaFormat::Yuv422, "4:2:2")?;
    let size_444 = chroma_size(ChromaFormat::Yuv444, "4:4:4")?;

    let valid_sizes = [size_420, size_422, size_444];

    // Each plane must match one of the valid chroma formats
    check_chroma_plane_size("U", u_plane.len(), valid_sizes)?;
    check_chroma_plane_size("V", v_plane.len(), valid_sizes)?;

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
    Ok(())
}

/// Chroma plane `name` ("U" or "V") of `len` bytes is one of `valid_sizes` (the 4:2:0, 4:2:2
/// and 4:4:4 sizes, in that order).
#[inline]
fn check_chroma_plane_size(name: &str, len: usize, valid_sizes: [usize; 3]) -> Result<()> {
    if valid_sizes.contains(&len) {
        return Ok(());
    }
    let [size_420, size_422, size_444] = valid_sizes;
    abseil::LOG!(
        ERROR,
        "{} plane size invalid: got {}, expected {} (4:2:0), {} (4:2:2), or {} (4:4:4)",
        name,
        len,
        size_420,
        size_422,
        size_444
    );
    Err(DecodeError::Decode(format!(
        "Invalid {name} plane size: {len} (expected 4:2:0, 4:2:2, or 4:4:4)"
    )))
}
