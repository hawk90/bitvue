//! How far a frame's decoded analysis data can be trusted, shared by every codec's overlay
//! extraction (#1130, lesson L3/L4).
//!
//! An overlay extractor that could not decode part of a picture must not hand back a grid in
//! which that part looks decoded: a cell it did not decode is `None` / missing, and the frame
//! carries a [`Provenance`] that says what its data is. [`DecodeOutcome`] is the evidence the
//! provenance is derived from, in the codec's own unit of decoding:
//!
//! | Codec | Unit | End-of-data check |
//! |---|---|---|
//! | AV1 | superblock | tile padding / trailing bits (spec 8.2.4) |
//! | H.264 | macroblock | `rbsp_slice_trailing_bits()` after the last macroblock (CAVLC: `more_rbsp_data()` false exactly at the `rbsp_stop_one_bit`; CABAC: `end_of_slice_flag` 1 and the last bit read is the stop bit, 9.3.4.5) |
//! | H.265 | CTU | `end_of_slice_segment_flag` 1 and the last bit read is the stop bit (9.3.4.3.5) |
//! | H.266 | CTU | each substream's `end_of_slice_one_bit` / `end_of_tile_one_bit` / `end_of_subset_one_bit` 1, the flush's last bit 1 and zero bits to the byte boundary, ending exactly at the next entry point or before only `cabac_zero_words` (7.3.11.1, 9.3.5.6) |
//! | VP9 | superblock | none: no tile data is decoded, every frame is Scaffold (the check would be `exit_bool()`'s zero padding at the tile end, 9.2.3) |
//! | JPEG XS | precinct | no packet is decoded: each slice's precinct sizes (Lprc and the precinct header) end exactly at the next slice's SLH (Yslh one more), the last at the EOC with Lcod 0 or the codestream size |
//! | VC-3 | macroblock row | no macroblock is decoded: the scan index table's rows start on 4-byte boundaries, each after the one before, the first right after the header, and the last ends at the `60 0D C0 DE` trailer at the CID frame size |
//! | AVS3 | CTU | nothing: only the sequence and picture headers are read, so every frame is Scaffold; a CTU QP is shown only when `fixed_picture_qp_flag` fixes it for the picture |
//!
//! None of these compares the decode with a reference decoder. [`Provenance::Verified`] means
//! "every unit decoded and the data ends where the spec says it must", nothing more.

/// What the decoder got through for one frame.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DecodeOutcome {
    /// Decoding units the frame holds (superblocks, macroblocks, CTUs).
    pub units_total: u32,
    /// Units decoded. Decoding of a tile / slice stops at the first error: after it the decoder's
    /// position is meaningless, so later units would only be noise.
    pub units_decoded: u32,
    /// Whether every tile / slice ends where the spec says it must, judged wherever decoding
    /// stopped. Only means something together with a complete decode.
    pub end_conformant: bool,
}

impl DecodeOutcome {
    /// Every unit decoded and every tile / slice ends where the spec says it must.
    pub fn is_verified(&self) -> bool {
        self.units_total > 0 && self.units_decoded == self.units_total && self.end_conformant
    }

    /// The provenance of a frame whose decode was attempted: [`Provenance::Verified`] per
    /// [`Self::is_verified`], [`Provenance::Scaffold`] when no unit was decoded,
    /// [`Provenance::Unverified`] otherwise.
    ///
    /// AV1 keeps its own mapping (`bitvue_av1_codec::overlay_extraction::frame_provenance`): a tile
    /// that is present but fails at its first superblock is `Unverified` there, as the sidecar
    /// has always reported it.
    pub fn provenance(&self) -> Provenance {
        if self.is_verified() {
            Provenance::Verified
        } else if self.units_decoded == 0 {
            Provenance::Scaffold
        } else {
            Provenance::Unverified
        }
    }
}

/// What a frame's analysis data is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Provenance {
    /// Every unit decoded, and every tile / slice ends where the spec says it must. That is what
    /// this guarantees, and all it guarantees. It is not a comparison with a reference decoder,
    /// and it cannot catch every desync:
    ///
    /// - A decode that reads one wrong symbol usually reads different bits from there on, so it
    ///   ends in the wrong place and is caught; the more symbols follow the fault, the surer.
    /// - On a small tile / slice (a few bytes, tens of symbols) it often is not. A symbol read
    ///   with the wrong alphabet or context that decodes to the same value with the same
    ///   renormalisation consumes the same bits, and the data still ends in the right place. The
    ///   AV1 #866 bug (`motion_mode` read where dav1d reads `use_obmc`) did exactly that on
    ///   2-3 byte tiles and stayed `Verified`.
    /// - A wrong value that does not change which bits are read (a mis-ordered MV candidate, say)
    ///   is never caught, whatever the size, and neither is a fault in the last few symbols.
    Verified,
    /// Decoded, but the decode stopped early or a tile / slice does not end where the spec says
    /// it must. Unlike [`Provenance::Verified`] this is definite: part of the frame was not
    /// decoded (or the decode went wrong somewhere, or the stream is damaged). The cells that
    /// were not decoded carry no value.
    Unverified,
    /// Nothing was decoded (no tile / slice data, or none of it could be parsed). Any value a grid
    /// holds for such a frame is inferred from headers by a rule of the spec cited where it is
    /// made, never a stand-in for decoded data.
    Scaffold,
}

impl Provenance {
    /// Wire name used by the sidecar protocol.
    pub fn as_str(self) -> &'static str {
        match self {
            Provenance::Verified => "verified",
            Provenance::Unverified => "unverified",
            Provenance::Scaffold => "scaffold",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn outcome(total: u32, decoded: u32, end: bool) -> DecodeOutcome {
        DecodeOutcome {
            units_total: total,
            units_decoded: decoded,
            end_conformant: end,
        }
    }

    #[test]
    fn a_decode_is_verified_only_if_complete_and_ending_where_it_should() {
        assert!(outcome(6, 6, true).is_verified());
        assert!(!outcome(6, 6, false).is_verified(), "end off");
        assert!(!outcome(6, 5, true).is_verified(), "stopped early");
        assert!(!outcome(0, 0, true).is_verified(), "nothing to decode");
        assert!(!DecodeOutcome::default().is_verified());
    }

    #[test]
    fn provenance_follows_the_outcome() {
        assert_eq!(outcome(6, 6, true).provenance(), Provenance::Verified);
        assert_eq!(outcome(6, 6, false).provenance(), Provenance::Unverified);
        assert_eq!(outcome(6, 1, true).provenance(), Provenance::Unverified);
        assert_eq!(outcome(6, 0, true).provenance(), Provenance::Scaffold);
        assert_eq!(outcome(0, 0, true).provenance(), Provenance::Scaffold);
    }

    /// Decoding fewer units, or losing the end check, never raises the provenance.
    #[test]
    fn less_decoded_never_ranks_higher() {
        fn rank(p: Provenance) -> u8 {
            match p {
                Provenance::Scaffold => 0,
                Provenance::Unverified => 1,
                Provenance::Verified => 2,
            }
        }
        for total in 0..6 {
            for decoded in 0..=total {
                for end in [false, true] {
                    let p = rank(outcome(total, decoded, end).provenance());
                    if decoded > 0 {
                        assert!(rank(outcome(total, decoded - 1, end).provenance()) <= p);
                    }
                    assert!(rank(outcome(total, decoded, false).provenance()) <= p);
                }
            }
        }
    }

    #[test]
    fn provenance_wire_names_are_stable() {
        assert_eq!(Provenance::Verified.as_str(), "verified");
        assert_eq!(Provenance::Unverified.as_str(), "unverified");
        assert_eq!(Provenance::Scaffold.as_str(), "scaffold");
    }
}
