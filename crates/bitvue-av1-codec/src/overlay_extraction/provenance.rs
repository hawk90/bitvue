//! How far a frame's decoded data can be trusted.
//!
//! The overlay extractors used to hand back a grid whether or not the tile had actually been
//! decoded: a parse that failed (or stopped part-way) still produced a grid, padded with invented
//! "scaffold" cells, and nothing told the caller which cells were real. [`Provenance`] says what
//! a frame's data is, and [`DecodeOutcome`] is the evidence it is derived from.
//!
//! The evidence is the bitstream's own: whether the decode got through every superblock and
//! whether each tile ends as spec 8.2.4 requires. Nothing here compares the decode with a
//! reference decoder, so [`Provenance::Verified`] is "spec-conformant end of tile", not "decoded
//! like dav1d" (#871). The symbol-for-symbol dav1d comparisons are tests
//! (`cu_parser/oracle_test.rs`), not something the app runs.

use super::cu_parser::parse_coding_units_checked;
use super::parser::ParsedFrame;

/// What the symbol decoder got through for one frame's tile.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DecodeOutcome {
    /// Superblocks the tile holds.
    pub superblocks_total: u32,
    /// Superblocks decoded before the first error (decoding stops there: after an error the
    /// decoder's position is meaningless, so later superblocks would only be noise).
    pub superblocks_decoded: u32,
    /// Whether every tile's data ends where its decoded symbols say it should
    /// ([`crate::symbol::ArithmeticDecoder::padding_is_conformant`], the spec 8.2.4 padding and
    /// trailing-bit rule), judged wherever decoding stopped. Only means something together with a
    /// complete decode.
    pub padding_conformant: bool,
}

impl DecodeOutcome {
    /// Every superblock decoded and every tile ends where spec 8.2.4 says it must. That is all
    /// the spec offers to check a decode against without a reference decoder; see
    /// [`Provenance::Verified`] for what it does not catch.
    pub fn is_verified(&self) -> bool {
        self.superblocks_total > 0
            && self.superblocks_decoded == self.superblocks_total
            && self.padding_conformant
    }
}

/// What a frame's analysis data is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Provenance {
    /// Every superblock decoded, and every tile ends where spec 8.2.4 says it must: after the
    /// last symbol, a single `1` bit at the position the decoded symbols put it, then only `0`
    /// bits. That is what this guarantees, and all it guarantees. It is not a comparison with a
    /// reference decoder, and it cannot catch every desync:
    ///
    /// - A decode that reads one wrong symbol usually reads different bits from there on, so it
    ///   ends in the wrong place and is caught; the more symbols follow the fault, the surer.
    /// - On a small tile (a few bytes, tens of symbols: the all-skip inter frames of a static
    ///   clip) it often is not. A symbol read with the wrong alphabet or CDF that decodes to the
    ///   same value with the same renormalisation consumes the same bits, and the tile still ends
    ///   in the right place. The #866 bug (`motion_mode` read where dav1d reads `use_obmc`) did
    ///   exactly that on 2-3 byte tiles and stayed `Verified`
    ///   (`cu_parser::oracle_test::verified_does_not_see_the_866_desync`).
    /// - A wrong value that does not change which bits are read (a mis-ordered MV candidate, say)
    ///   is never caught, whatever the tile size, and neither is a fault in the last few symbols.
    Verified,
    /// Decoded, but the decode stopped early or a tile does not end where spec 8.2.4 says it must.
    /// Unlike [`Provenance::Verified`] this is definite: the decode went wrong somewhere (or the
    /// stream is damaged), and nothing says where.
    Unverified,
    /// Nothing was decoded (no tile data, or the tile could not be parsed at all). Whatever
    /// grid exists for such a frame is invented, not an approximation of the frame.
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

/// The error every extractor returns for a frame whose tile data cannot be decoded. There is no
/// substitute grid: the caller is told the frame has no analysis data instead.
pub(crate) fn no_decodable_tile() -> bitvue_engine::BitvueError {
    bitvue_engine::BitvueError::Decode("frame has no decodable tile data".into())
}

/// The arithmetic decoder cannot start on fewer bytes. A tile that is all skip blocks can be this
/// small, so no larger guess is used.
const MIN_TILE_BYTES: usize = 1;

/// Whether the extractors try to decode `parsed`'s tile at all. A frame without tile data (a
/// `show_existing_frame`, a tile too small to hold a symbol) is never decoded.
pub(crate) fn has_decodable_tile(parsed: &ParsedFrame) -> bool {
    parsed.tile_data.len() >= MIN_TILE_BYTES
}

/// The [`Provenance`] of `parsed`'s analysis data, from the same (cached) parse every extractor
/// uses, so it always agrees with the grids they return.
pub fn frame_provenance(parsed: &ParsedFrame) -> Provenance {
    if !has_decodable_tile(parsed) {
        return Provenance::Scaffold;
    }
    match parse_coding_units_checked(parsed) {
        Ok(result) if result.outcome.is_verified() => Provenance::Verified,
        Ok(_) => Provenance::Unverified,
        Err(_) => Provenance::Scaffold,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn outcome(total: u32, decoded: u32, padding: bool) -> DecodeOutcome {
        DecodeOutcome {
            superblocks_total: total,
            superblocks_decoded: decoded,
            padding_conformant: padding,
        }
    }

    #[test]
    fn a_decode_is_verified_only_if_complete_and_ending_where_it_should() {
        assert!(outcome(6, 6, true).is_verified());
        assert!(!outcome(6, 6, false).is_verified(), "padding off");
        assert!(!outcome(6, 5, true).is_verified(), "stopped early");
        assert!(!outcome(0, 0, true).is_verified(), "nothing to decode");
        assert!(!DecodeOutcome::default().is_verified());
    }

    #[test]
    fn provenance_wire_names_are_stable() {
        assert_eq!(Provenance::Verified.as_str(), "verified");
        assert_eq!(Provenance::Unverified.as_str(), "unverified");
        assert_eq!(Provenance::Scaffold.as_str(), "scaffold");
    }

    const FIXTURE: &[u8] = include_bytes!("../../../../test_data/av1_test.ivf");

    /// Parses IVF chunk `chunk` on its own, with the stream's sequence header prepended -- the
    /// stateless way the sidecar parses a frame.
    fn parse_chunk(chunk: usize) -> ParsedFrame {
        use crate::obu::{ObuIterator, ObuType};
        let (_hdr, frames) = crate::ivf::parse_ivf_frames(FIXTURE).unwrap();
        let mut seq = Vec::new();
        let mut it = ObuIterator::new(&frames[0].data);
        while let Some(Ok(found)) = it.next_obu_with_offset() {
            if found.obu.header.obu_type == ObuType::SequenceHeader {
                seq = frames[0].data[found.offset..found.offset + found.consumed].to_vec();
            }
        }
        let data = [seq.as_slice(), frames[chunk].data.as_slice()].concat();
        ParsedFrame::parse(&data).unwrap()
    }

    /// The key frame needs no earlier state and decodes exactly (see `cu_parser`'s dav1d
    /// comparison), so its tile ends where the symbols say it does.
    #[test]
    fn the_fixture_key_frame_is_verified() {
        assert_eq!(frame_provenance(&parse_chunk(0)), Provenance::Verified);
    }

    /// An inter frame parsed on its own starts from default CDFs and has no motion field, so it
    /// does not decode correctly -- and the check notices.
    #[test]
    fn an_inter_frame_parsed_without_its_references_is_unverified() {
        assert_eq!(frame_provenance(&parse_chunk(2)), Provenance::Unverified);
    }

    #[test]
    fn a_tile_that_is_cut_short_or_padded_wrongly_is_unverified() {
        let key = parse_chunk(0);
        let mut cut = key.clone();
        cut.tile_data = key.tile_data[..key.tile_data.len() - 3].into();
        assert_eq!(frame_provenance(&cut), Provenance::Unverified);

        let mut flipped = key.clone();
        let mut bytes = key.tile_data.to_vec();
        let at = bytes.len() / 3;
        bytes[at] ^= 0x10;
        flipped.tile_data = bytes.into();
        assert_eq!(frame_provenance(&flipped), Provenance::Unverified);
    }

    #[test]
    fn a_frame_without_a_tile_is_scaffold() {
        let mut none = parse_chunk(0);
        none.tile_data = Vec::new().into();
        assert_eq!(frame_provenance(&none), Provenance::Scaffold);
    }

    /// The partition grid is built from the same parse as the other grids, so a decode that
    /// stops early shows up as missing blocks, never as invented ones.
    #[test]
    fn the_partition_grid_has_exactly_the_decoded_blocks() {
        let key = parse_chunk(0);
        let units = crate::overlay_extraction::parse_all_coding_units(&key).unwrap();
        let grid = crate::overlay_extraction::extract_partition_grid_from_parsed(&key).unwrap();
        assert_eq!(grid.blocks.len(), units.len());

        let mut cut = key.clone();
        cut.tile_data = key.tile_data[..key.tile_data.len() / 2].into();
        let partial = crate::overlay_extraction::extract_partition_grid_from_parsed(&cut).unwrap();
        assert!(partial.blocks.len() < units.len());
    }

    /// After the first superblock that fails to decode nothing more is read: the decoder has lost
    /// its place, so later superblocks would be noise presented as coding units.
    #[test]
    fn decoding_stops_at_the_first_failed_superblock() {
        let key = parse_chunk(0);
        let mut cut = key.clone();
        cut.tile_data = key.tile_data[..key.tile_data.len() / 3].into();
        let result = parse_coding_units_checked(&cut).unwrap();
        let outcome = result.outcome;
        assert!(outcome.superblocks_decoded < outcome.superblocks_total);
        let sb = key.dimensions.sb_size;
        let sb_cols = key.dimensions.sb_cols;
        // The decoded superblocks are exactly a prefix: no hole where one failed, nothing after.
        let mut seen: Vec<u32> = result
            .units
            .iter()
            .map(|cu| (cu.y / sb) * sb_cols + cu.x / sb)
            .collect();
        seen.sort_unstable();
        seen.dedup();
        assert_eq!(
            seen,
            (0..outcome.superblocks_decoded).collect::<Vec<_>>(),
            "coding units must come from superblocks 0..{}",
            outcome.superblocks_decoded
        );
    }

    /// No tile bytes: not decoded, however the parser would cope. One byte is already a tile.
    #[test]
    fn a_frame_without_tile_bytes_is_scaffold_and_one_byte_is_decoded() {
        let mut tiny = parse_chunk(0);
        tiny.tile_data = Vec::new().into();
        assert_eq!(frame_provenance(&tiny), Provenance::Scaffold);
        tiny.tile_data = vec![0x80u8; 1].into();
        assert_eq!(frame_provenance(&tiny), Provenance::Unverified);
    }

    /// Same invariant when the failure is in the middle: flip one bit somewhere in the tile and
    /// the decode goes wrong and usually errors a few superblocks on -- and whatever happens
    /// after that error must not be reported.
    #[test]
    fn a_corrupted_tile_never_reports_superblocks_past_its_first_failure() {
        let key = parse_chunk(0);
        let sb = key.dimensions.sb_size;
        let sb_cols = key.dimensions.sb_cols;
        let len = key.tile_data.len();
        let mut stopped_early = 0;
        for trial in 0..120usize {
            let mut bytes = key.tile_data.to_vec();
            bytes[(trial * 7919) % (len * 3 / 4)] ^= 1 << (trial % 8);
            let mut bad = key.clone();
            bad.tile_data = bytes.into();
            let result = parse_coding_units_checked(&bad).unwrap();
            let decoded = result.outcome.superblocks_decoded;
            if decoded < result.outcome.superblocks_total {
                stopped_early += 1;
            }
            let mut seen: Vec<u32> = result
                .units
                .iter()
                .map(|cu| (cu.y / sb) * sb_cols + cu.x / sb)
                .collect();
            seen.sort_unstable();
            seen.dedup();
            assert_eq!(seen, (0..decoded).collect::<Vec<_>>(), "trial {trial}");
        }
        assert!(stopped_early > 0, "no trial reached a failing superblock");
    }
}
