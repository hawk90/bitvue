//! The codec adapter boundary: which container a file is, which codec it carries, and the one
//! adapter that indexes it, builds a unit's syntax tree and says what the timeline can show.
//!
//! | input | detected by | adapter |
//! |---|---|---|
//! | IVF (`DKIF`) | the file signature | [`CodecAdapter::IvfAv1`] (any fourcc; a non-AV1 fourcc is reported, as before) |
//! | Annex B byte stream, H.264 | start codes + `bitvue_engine::annex_b::detect_codec` | [`CodecAdapter::AnnexBAvc`] |
//! | Annex B byte stream, H.265 / H.266 | same | none yet: a diagnostic names the codec |
//! | MP4 / Matroska / MPEG-TS | the file signature | none yet: `bitvue-formats` returns samples without file offsets, which the unit list and hex view need |
//!
//! Every step after indexing (syntax tree, timeline) goes through [`CodecAdapter::of_indexed`],
//! which reads back the container format and codec [`crate::index_stream`] stored, so a codec
//! is detected once per file. A new codec adds a variant here and its module; nothing else in
//! the crate dispatches on the codec.

use bitvue_engine::{Codec, ContainerFormat, ContainerModel, StreamId, UnitNode};

/// What an adapter produced from a whole file: the models [`crate::index_stream`] writes into
/// `StreamState`, and the diagnostics for the problems found on the way.
pub(crate) struct IndexedStream {
    pub(crate) container: ContainerModel,
    pub(crate) units: Vec<UnitNode>,
    pub(crate) diagnostics: Vec<bitvue_engine::Event>,
}

/// The codecs, in the containers, that have an adapter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CodecAdapter {
    /// AV1 in IVF (`ivf_av1`).
    IvfAv1,
    /// H.264 in an Annex B byte stream (`annexb_avc`).
    AnnexBAvc,
}

/// The container a file's first bytes say it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Container {
    Ivf,
    Mp4,
    Matroska,
    MpegTs,
    /// No other signature, and a start code (`00 00 01`) in the first bytes.
    AnnexB,
    Unknown,
}

/// Bytes looked at for a start code when no container signature matches.
const ANNEX_B_PROBE_BYTES: usize = 64 * 1024;

/// MPEG-TS packet size and sync byte.
const TS_PACKET: usize = 188;
const TS_SYNC: u8 = 0x47;

impl Container {
    pub(crate) fn detect(data: &[u8]) -> Self {
        if data.starts_with(b"DKIF") {
            return Container::Ivf;
        }
        // ISO BMFF: a box size then a box type; files start with `ftyp` (or, rarely, a `moov`,
        // `mdat`, `free` or `skip` box before it).
        if data.len() >= 8 && matches!(&data[4..8], b"ftyp" | b"moov" | b"mdat" | b"free" | b"skip")
        {
            return Container::Mp4;
        }
        // EBML header element id.
        if data.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) {
            return Container::Matroska;
        }
        // Three sync bytes one packet apart.
        if data.len() > 2 * TS_PACKET && (0..3).all(|i| data[i * TS_PACKET] == TS_SYNC) {
            return Container::MpegTs;
        }
        let probe = &data[..data.len().min(ANNEX_B_PROBE_BYTES)];
        if probe.windows(3).any(|w| w == [0, 0, 1]) {
            return Container::AnnexB;
        }
        Container::Unknown
    }

    fn name(self) -> &'static str {
        match self {
            Container::Ivf => "IVF",
            Container::Mp4 => "MP4",
            Container::Matroska => "Matroska",
            Container::MpegTs => "MPEG-TS",
            Container::AnnexB => "Annex B byte stream",
            Container::Unknown => "unknown",
        }
    }
}

impl CodecAdapter {
    /// The adapter for a file, or the diagnostic message saying why there is none.
    pub(crate) fn detect(data: &[u8]) -> Result<Self, String> {
        match Container::detect(data) {
            Container::Ivf => Ok(CodecAdapter::IvfAv1),
            Container::AnnexB => match bitvue_engine::annex_b::detect_codec(data) {
                Some(Codec::Avc) => Ok(CodecAdapter::AnnexBAvc),
                Some(codec) => Err(format!(
                    "{codec} Annex B byte stream: indexing {codec} is not available in this \
                     build yet (H.264 and AV1 are)"
                )),
                None => Err(
                    "Annex B byte stream whose NAL unit headers fit no codec this build reads \
                     (H.264, H.265, H.266) clearly enough to name one"
                        .to_string(),
                ),
            },
            container @ (Container::Mp4 | Container::Matroska | Container::MpegTs) => Err(format!(
                "{} file: indexing streams inside {} is not available in this build yet (IVF \
                 and raw Annex B byte streams are)",
                container.name(),
                container.name()
            )),
            Container::Unknown => Err(
                "Unrecognised input: not an IVF file, no MP4 / Matroska / MPEG-TS signature, and \
                 no Annex B start code in the first 64 KiB"
                    .to_string(),
            ),
        }
    }

    /// The adapter of a stream [`crate::index_stream`] already indexed, from the container
    /// format and codec it stored.
    pub(crate) fn of_indexed(container: &ContainerModel) -> Option<Self> {
        match (container.format, container.codec.as_str()) {
            (ContainerFormat::Ivf, "av1") => Some(CodecAdapter::IvfAv1),
            (ContainerFormat::Raw, "avc") => Some(CodecAdapter::AnnexBAvc),
            _ => None,
        }
    }

    /// Index the whole file. `Ok(None)`: cancelled. `Err`: the file could not be indexed at
    /// all (the message of the one diagnostic reported).
    pub(crate) fn index(
        self,
        data: &[u8],
        stream: StreamId,
        cancel_flag: &std::sync::atomic::AtomicBool,
    ) -> Result<Option<IndexedStream>, String> {
        match self {
            CodecAdapter::IvfAv1 => crate::ivf_av1::index(data, stream, cancel_flag),
            CodecAdapter::AnnexBAvc => crate::annexb_avc::index(data, stream, cancel_flag),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn containers_are_told_apart_by_their_signatures() {
        assert_eq!(Container::detect(b"DKIF\0\0\0\0"), Container::Ivf);
        assert_eq!(Container::detect(b"\0\0\0\x18ftypisom"), Container::Mp4);
        assert_eq!(
            Container::detect(&[0x1A, 0x45, 0xDF, 0xA3, 0x9F]),
            Container::Matroska
        );
        let mut ts = vec![0u8; 3 * TS_PACKET];
        for i in 0..3 {
            ts[i * TS_PACKET] = TS_SYNC;
        }
        assert_eq!(Container::detect(&ts), Container::MpegTs);
        assert_eq!(
            Container::detect(&[0, 0, 0, 1, 0x67, 0x42]),
            Container::AnnexB
        );
        assert_eq!(Container::detect(b"plain text"), Container::Unknown);
        assert_eq!(Container::detect(b""), Container::Unknown);
    }

    #[test]
    fn only_ivf_and_h264_annex_b_have_an_adapter() {
        assert_eq!(CodecAdapter::detect(b"DKIF"), Ok(CodecAdapter::IvfAv1));
        let avc = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../test_data/avc_test.h264"
        ))
        .unwrap();
        assert_eq!(CodecAdapter::detect(&avc), Ok(CodecAdapter::AnnexBAvc));
        let hevc = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../test_data/hevc_test.hevc"
        ))
        .unwrap();
        let message = CodecAdapter::detect(&hevc).unwrap_err();
        assert!(
            message.starts_with("H.265/HEVC Annex B byte stream"),
            "{message}"
        );
        let message = CodecAdapter::detect(b"\0\0\0\x18ftypisom").unwrap_err();
        assert!(message.starts_with("MP4 file"), "{message}");
        assert!(CodecAdapter::detect(b"plain text")
            .unwrap_err()
            .starts_with("Unrecognised input"));
    }
}
