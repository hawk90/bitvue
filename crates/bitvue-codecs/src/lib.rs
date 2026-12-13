//! Bitvue Codecs - Unified codec parser interface
//!
//! This crate provides a unified interface to all video codec parsers.

// AV1 (AOMedia Video 1)
pub use bitvue_av1_codec as av1;

// AVC/H.264
pub use bitvue_avc as avc;

// HEVC/H.265
pub use bitvue_hevc as hevc;

// VP9
pub use bitvue_vp9 as vp9;

// VVC/H.266
pub use bitvue_vvc as vvc;

// MPEG-2
pub use bitvue_mpeg2_codec as mpeg2;

#[cfg(test)]
mod tests {
    /// Every alias reaches its codec crate (a wrong path does not compile); the AV1 one reads a
    /// real IVF header.
    #[test]
    fn every_codec_alias_reaches_its_crate() {
        let fixture = include_bytes!("../../../test_data/av1_test.ivf");
        let header = super::av1::ivf::parse_ivf_header(fixture).unwrap();
        assert_eq!(&header.fourcc, b"AV01");
        assert_eq!(header.header_size, 32);
        let _ = (
            super::avc::remove_emulation_prevention_bytes,
            super::hevc::parse_hevc,
            super::vp9::parse_vp9,
            super::vvc::parse_vvc,
            super::mpeg2::parse_mpeg2,
        );
    }
}

#[cfg(test)]
bitvue_test_alloc::install!();
