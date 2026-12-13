//! # Bitvue - Video Bitstream Analyzer
//!
//! Bitvue is a professional video bitstream analyzer supporting multiple codecs and formats.
//!
//! ## Overview
//!
//! This library provides a unified interface to all Bitvue functionality:
//!
//! - **Core**: Selection state, command/event bus, worker runtime, caches
//! - **Formats**: Container parsers (IVF, MP4, MKV, TS)
//! - **Codecs**: Video codec parsers (AV1, AVC, HEVC, VP9, VVC, AV3, MPEG-2)
//! - **Decode**: Frame decoders (dav1d for AV1, etc.)
//! - **Metrics**: Quality metrics (PSNR, SSIM, VMAF)
//!
//! ## Module Organization
//!
//! - [`core`] - Core functionality and state management
//! - [`formats`] - Container format parsers
//! - [`codecs`] - Video codec parsers
//! - [`decode`] - Frame decoders
//! - [`metrics`] - Quality metrics
//!
//! ## Quick Start
//!
//! ```rust,no_run
//! use bitvue::core;
//! use bitvue::formats;
//! use std::fs;
//!
//! // Access core functionality
//! let state = core::SelectionState::new(core::StreamId::A);
//!
//! // Parse a video file
//! let data = fs::read("video.mp4").unwrap();
//! let samples = formats::mp4::extract_av1_samples(&data).unwrap();
//! ```

// Re-export core functionality
pub use bitvue_engine as core;

// Re-export format parsers
pub use bitvue_formats as formats;

// Re-export unified codec interface
pub use bitvue_codecs as codecs;

// Re-export decoders
pub use bitvue_decode as decode;

// Re-export metrics
pub use bitvue_metrics as metrics;

// Re-export integration layer
pub use bitvue_codecs_parser as integration;

/// Prelude module with common imports
///
/// This module re-exports the primary modules for convenient access.
/// For specific types, import directly from the submodules.
pub mod prelude {
    pub use super::codecs;
    pub use super::core;
    pub use super::decode;
    pub use super::formats;
    pub use super::integration;
    pub use super::metrics;
}

/// Library version
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[cfg(test)]
mod tests {
    /// The facade's paths name the same items as the crates behind them: a type mismatch here is
    /// a compile error, so the asserts only check the values.
    #[test]
    fn facade_paths_are_the_underlying_items() {
        assert_eq!(super::VERSION, env!("CARGO_PKG_VERSION"));
        assert!(!super::VERSION.is_empty());
        // `integration` speaks the engine's `Codec`, not a copy of it
        let codec: super::core::Codec = super::core::Codec::Av1;
        assert!(super::integration::parser_strategy::ParserFactory::is_supported(codec));
        // `integration` re-exports the AV1 crate, the same one `codecs::av1` names
        let parse: fn(&[u8]) -> Result<super::codecs::av1::ivf::IvfHeader, _> =
            super::integration::ivf::parse_ivf_header;
        let fixture = include_bytes!("../../../test_data/av1_test.ivf");
        assert_eq!(&parse(fixture).unwrap().fourcc, b"AV01");
        // The prelude's modules are the top-level ones
        use super::prelude::*;
        assert_eq!(
            core::Codec::Vp9.to_string(),
            integration::parser_strategy::Codec::Vp9.to_string()
        );
        let _ = (
            formats::detect_container_format,
            decode::yuv_to_rgb,
            metrics::psnr,
            codecs::avc::remove_emulation_prevention_bytes,
        );
    }
}

#[cfg(test)]
bitvue_test_alloc::install!();
