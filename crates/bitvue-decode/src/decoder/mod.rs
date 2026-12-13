//! AV1 decoder wrapper using dav1d, and the decoded frame every decoder of this crate hands out.
//!
//! - `frame`: [`DecodedFrame`], its frame and chroma types and [`validate_frame`].
//! - `format`: the container a file's magic number names.
//! - `av1`: [`Av1Decoder`], dav1d's pictures as frames, and reading a file below the working
//!   directory.
//! - `packets`: the packet loops and drains every AV1 entry point shares, and their report.

mod av1;
mod format;
mod frame;
mod packets;
#[cfg(test)]
mod tests;

pub use av1::Av1Decoder;
pub use format::{detect_format, VideoFormat};
pub use frame::{validate_frame, ChromaFormat, DecodedFrame, FrameType};
#[cfg(feature = "ffmpeg")]
pub(crate) use packets::drain_frames;
pub use packets::{DecodeReport, PacketFailure};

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
