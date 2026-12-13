//! The container format a file's magic number names.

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
