//! VVC NAL unit parsing.
//!
//! VVC NAL unit structure (ITU-T H.266 7.3.1.1):
//! - forbidden_zero_bit: 1 bit (must be 0)
//! - nuh_reserved_zero_bit: 1 bit
//! - nuh_layer_id: 6 bits
//! - nal_unit_type: 5 bits
//! - nuh_temporal_id_plus1: 3 bits

use crate::bitreader::{remove_emulation_prevention_bytes, BitReader};
use crate::error::{Result, VvcError};
use serde::{Deserialize, Serialize};

/// VVC NAL unit types (ITU-T H.266 Table 5; the same values as FFmpeg's `enum VVCNALUnitType`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[repr(u8)]
pub enum NalUnitType {
    /// Coded slice of a trailing picture or subpicture
    TrailNut = 0,
    /// Coded slice of an STSA picture or subpicture
    StsaNut = 1,
    /// Coded slice of a RADL picture or subpicture
    RadlNut = 2,
    /// Coded slice of a RASL picture or subpicture
    RaslNut = 3,
    /// Reserved non-IRAP VCL NAL unit types (4-6)
    RsvVcl4 = 4,
    RsvVcl5 = 5,
    RsvVcl6 = 6,
    /// Coded slice of an IDR picture or subpicture (may have RADL pictures)
    IdrWRadl = 7,
    /// Coded slice of an IDR picture or subpicture (no leading pictures)
    IdrNLp = 8,
    /// Coded slice of a CRA picture or subpicture
    CraNut = 9,
    /// Coded slice of a GDR picture or subpicture
    GdrNut = 10,
    /// Reserved IRAP VCL NAL unit type (11)
    RsvIrap11 = 11,
    /// Operating point information
    OpiNut = 12,
    /// Decoding capability information
    DciNut = 13,
    /// Video parameter set
    VpsNut = 14,
    /// Sequence parameter set
    SpsNut = 15,
    /// Picture parameter set
    PpsNut = 16,
    /// Prefix adaptation parameter set
    PrefixApsNut = 17,
    /// Suffix adaptation parameter set
    SuffixApsNut = 18,
    /// Picture header
    PhNut = 19,
    /// Access unit delimiter
    AudNut = 20,
    /// End of sequence
    EosNut = 21,
    /// End of bitstream
    EobNut = 22,
    /// Prefix SEI
    PrefixSeiNut = 23,
    /// Suffix SEI
    SuffixSeiNut = 24,
    /// Filler data
    FdNut = 25,
    /// Reserved non-VCL NAL unit types (26-27)
    RsvNvcl26 = 26,
    RsvNvcl27 = 27,
    /// Unspecified non-VCL NAL unit types (28-31)
    Unspec28 = 28,
    Unspec29 = 29,
    Unspec30 = 30,
    Unspec31 = 31,
}

impl NalUnitType {
    /// Create from the 5-bit `nal_unit_type`. Values above 31 do not fit the field and map to
    /// `Unspec31`.
    pub fn from_u8(value: u8) -> Self {
        match value {
            0 => Self::TrailNut,
            1 => Self::StsaNut,
            2 => Self::RadlNut,
            3 => Self::RaslNut,
            4 => Self::RsvVcl4,
            5 => Self::RsvVcl5,
            6 => Self::RsvVcl6,
            7 => Self::IdrWRadl,
            8 => Self::IdrNLp,
            9 => Self::CraNut,
            10 => Self::GdrNut,
            11 => Self::RsvIrap11,
            12 => Self::OpiNut,
            13 => Self::DciNut,
            14 => Self::VpsNut,
            15 => Self::SpsNut,
            16 => Self::PpsNut,
            17 => Self::PrefixApsNut,
            18 => Self::SuffixApsNut,
            19 => Self::PhNut,
            20 => Self::AudNut,
            21 => Self::EosNut,
            22 => Self::EobNut,
            23 => Self::PrefixSeiNut,
            24 => Self::SuffixSeiNut,
            25 => Self::FdNut,
            26 => Self::RsvNvcl26,
            27 => Self::RsvNvcl27,
            28 => Self::Unspec28,
            29 => Self::Unspec29,
            30 => Self::Unspec30,
            _ => Self::Unspec31,
        }
    }

    /// VCL NAL unit (Table 5 class "VCL"): types 0-11 (TRAIL_NUT .. RSV_IRAP_11).
    pub fn is_vcl(&self) -> bool {
        (*self as u8) <= Self::RsvIrap11 as u8
    }

    /// IRAP picture (H.266 3.1 "IRAP picture": `nal_unit_type` IDR_W_RADL .. CRA_NUT). A GDR
    /// picture is not an IRAP picture.
    pub fn is_irap(&self) -> bool {
        matches!(self, Self::IdrWRadl | Self::IdrNLp | Self::CraNut)
    }

    /// Check if this is an IDR picture.
    pub fn is_idr(&self) -> bool {
        matches!(self, Self::IdrWRadl | Self::IdrNLp)
    }

    /// Check if this is a CRA picture.
    pub fn is_cra(&self) -> bool {
        matches!(self, Self::CraNut)
    }

    /// Check if this is a GDR picture.
    pub fn is_gdr(&self) -> bool {
        matches!(self, Self::GdrNut)
    }

    /// Check if this is a RASL picture.
    pub fn is_rasl(&self) -> bool {
        matches!(self, Self::RaslNut)
    }

    /// Check if this is a RADL picture.
    pub fn is_radl(&self) -> bool {
        matches!(self, Self::RadlNut)
    }

    /// Check if this is a leading picture.
    pub fn is_leading(&self) -> bool {
        self.is_rasl() || self.is_radl()
    }

    /// Check if this is a trailing picture.
    pub fn is_trailing(&self) -> bool {
        matches!(self, Self::TrailNut)
    }

    /// The H.266 Table 5 name.
    pub fn name(&self) -> &'static str {
        match self {
            Self::TrailNut => "TRAIL_NUT",
            Self::StsaNut => "STSA_NUT",
            Self::RadlNut => "RADL_NUT",
            Self::RaslNut => "RASL_NUT",
            Self::RsvVcl4 => "RSV_VCL_4",
            Self::RsvVcl5 => "RSV_VCL_5",
            Self::RsvVcl6 => "RSV_VCL_6",
            Self::IdrWRadl => "IDR_W_RADL",
            Self::IdrNLp => "IDR_N_LP",
            Self::CraNut => "CRA_NUT",
            Self::GdrNut => "GDR_NUT",
            Self::RsvIrap11 => "RSV_IRAP_11",
            Self::OpiNut => "OPI_NUT",
            Self::DciNut => "DCI_NUT",
            Self::VpsNut => "VPS_NUT",
            Self::SpsNut => "SPS_NUT",
            Self::PpsNut => "PPS_NUT",
            Self::PrefixApsNut => "PREFIX_APS_NUT",
            Self::SuffixApsNut => "SUFFIX_APS_NUT",
            Self::PhNut => "PH_NUT",
            Self::AudNut => "AUD_NUT",
            Self::EosNut => "EOS_NUT",
            Self::EobNut => "EOB_NUT",
            Self::PrefixSeiNut => "PREFIX_SEI_NUT",
            Self::SuffixSeiNut => "SUFFIX_SEI_NUT",
            Self::FdNut => "FD_NUT",
            Self::RsvNvcl26 => "RSV_NVCL_26",
            Self::RsvNvcl27 => "RSV_NVCL_27",
            Self::Unspec28 => "UNSPEC_28",
            Self::Unspec29 => "UNSPEC_29",
            Self::Unspec30 => "UNSPEC_30",
            Self::Unspec31 => "UNSPEC_31",
        }
    }
}

/// VVC NAL unit header.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NalUnitHeader {
    /// NAL unit type (5 bits).
    pub nal_unit_type: NalUnitType,
    /// Layer ID (6 bits).
    pub nuh_layer_id: u8,
    /// Temporal ID + 1 (3 bits).
    pub nuh_temporal_id_plus1: u8,
}

impl NalUnitHeader {
    /// Get the actual temporal ID.
    pub fn temporal_id(&self) -> u8 {
        self.nuh_temporal_id_plus1.saturating_sub(1)
    }
}

/// Complete NAL unit with header and payload.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NalUnit {
    /// NAL unit header.
    pub header: NalUnitHeader,
    /// Byte offset in the original stream.
    pub offset: u64,
    /// Total size including header.
    pub size: u64,
    /// Raw payload bytes (after removing emulation prevention bytes).
    pub payload: Vec<u8>,
    /// Original payload with emulation prevention bytes.
    pub raw_payload: Vec<u8>,
}

impl NalUnit {
    /// Get NAL unit type.
    pub fn nal_type(&self) -> NalUnitType {
        self.header.nal_unit_type
    }

    /// Check if this is a VCL NAL unit.
    pub fn is_vcl(&self) -> bool {
        self.header.nal_unit_type.is_vcl()
    }

    /// Get RBSP data.
    pub fn rbsp(&self) -> &[u8] {
        &self.payload
    }
}

/// Parse NAL unit header from 2 bytes.
pub fn parse_nal_header(data: &[u8]) -> Result<NalUnitHeader> {
    if data.len() < 2 {
        return Err(VvcError::InsufficientData {
            expected: 2,
            actual: data.len(),
        });
    }

    let mut reader = BitReader::new(data);

    // forbidden_zero_bit (1 bit)
    let forbidden = reader.read_bit()?;
    if forbidden {
        return Err(VvcError::InvalidData(
            "forbidden_zero_bit is not zero".to_string(),
        ));
    }

    // nuh_reserved_zero_bit (1 bit): decoders ignore its value (7.4.2.2)
    let _reserved = reader.read_bit()?;

    // nuh_layer_id (6 bits): 56..=63 are reserved, kept as read so the analyzer can show them
    let nuh_layer_id = reader.read_bits(6)? as u8;

    // nal_unit_type (5 bits)
    let nal_type_raw = reader.read_bits(5)? as u8;
    let nal_unit_type = NalUnitType::from_u8(nal_type_raw);

    // nuh_temporal_id_plus1 (3 bits); 7.4.2.2: "shall not be equal to 0"
    let nuh_temporal_id_plus1 = reader.read_bits(3)? as u8;
    if nuh_temporal_id_plus1 == 0 {
        return Err(VvcError::InvalidData(
            "nuh_temporal_id_plus1 is zero".to_string(),
        ));
    }

    Ok(NalUnitHeader {
        nal_unit_type,
        nuh_layer_id,
        nuh_temporal_id_plus1,
    })
}

/// Find the NAL units of an Annex B byte stream: `(start, end)` byte ranges, `start` just past the
/// start code, `end` before the zero bytes that precede the next one (see
/// [`bitvue_engine::annex_b`] for the exact rule).
pub fn find_nal_units(data: &[u8]) -> Vec<(usize, usize)> {
    bitvue_engine::annex_b::find_nal_ranges(data)
        .into_iter()
        .map(|unit| (unit.start, unit.end))
        .collect()
}

/// Parse all NAL units from Annex B byte stream.
pub fn parse_nal_units(data: &[u8]) -> Result<Vec<NalUnit>> {
    let positions = find_nal_units(data);
    let mut units = Vec::with_capacity(positions.len());

    for (start, end) in positions {
        // Shorter than the 2-byte header (a stray byte between start codes, or a header cut off
        // by the end of the data): nothing to parse, skip it. (`find_nal_ranges` never gives an
        // empty range.)
        if end.saturating_sub(start) < 2 {
            continue;
        }

        let nal_data = &data[start..end];
        let header = parse_nal_header(nal_data)?;

        let raw_payload = nal_data[2..].to_vec();
        let payload = remove_emulation_prevention_bytes(&raw_payload);

        units.push(NalUnit {
            header,
            offset: start as u64,
            size: (end - start) as u64,
            payload,
            raw_payload,
        });
    }

    Ok(units)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Streams built from NAL units of 1..=9 bytes (no zero bytes inside) behind 3- and 4-byte
    /// start codes: every one of them comes back with its exact range (#421).
    #[test]
    fn built_streams_give_back_every_nal_unit_range() {
        let mut seed = 0x2545_F491_4F6C_DD1Du64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for _ in 0..2000 {
            let (mut data, mut want) = (Vec::new(), Vec::new());
            for _ in 0..1 + next() % 8 {
                data.extend_from_slice(if next() % 2 == 0 {
                    &[0, 0, 1][..]
                } else {
                    &[0, 0, 0, 1][..]
                });
                let start = data.len();
                for _ in 0..1 + next() % 9 {
                    data.push(1 + (next() % 255) as u8);
                }
                want.push((start, data.len()));
            }
            assert_eq!(find_nal_units(&data), want, "{data:?}");
        }
    }

    /// A NAL unit shorter than its start code (end of sequence: 2 bytes, access unit delimiter: 3)
    /// must not hide the NAL unit after it (#421).
    #[test]
    fn a_short_nal_unit_does_not_swallow_the_next_start_code() {
        // 4-byte start code, 2-byte end-of-sequence NAL, 4-byte start code, 3-byte slice
        let eos_then_idr = [0u8, 0, 0, 1, 0x48, 0x01, 0, 0, 0, 1, 0x26, 0x01, 0xAF];
        assert_eq!(find_nal_units(&eos_then_idr), vec![(4, 6), (10, 13)]);
        // 3-byte access unit delimiter followed by a 3-byte start code
        let aud_then_idr = [0u8, 0, 0, 1, 0x46, 0x01, 0x50, 0, 0, 1, 0x26, 0x01, 0xAF];
        assert_eq!(find_nal_units(&aud_then_idr), vec![(4, 7), (10, 13)]);
        // a chain of them: every NAL unit is found
        let chain = [
            0u8, 0, 0, 1, 0x48, 0x01, 0, 0, 1, 0x46, 0x01, 0x50, 0, 0, 0, 1, 0x26, 0x01, 0xAF,
        ];
        assert_eq!(find_nal_units(&chain), vec![(4, 6), (9, 12), (16, 19)]);
    }

    /// Every one of the 32 `nal_unit_type` values: the variant, its H.266 Table 5 name, the name
    /// FFmpeg 9.1 prints for it, and every predicate. FFmpeg names come from a stream of 32 NAL
    /// units, one per type (`00 00 00 01 | 00 | type << 3 | 1 | 80`), run through
    /// `ffmpeg -v trace -f vvc -i all32.266 -c copy -f null -` (`nal_unit_type: N(NAME)` lines);
    /// the predicates follow Table 5 (VCL = 0..=11) and H.266 3.1 (IRAP = IDR_W_RADL..=CRA_NUT,
    /// GDR is not IRAP). Flags: vcl irap idr cra gdr rasl radl leading trailing (#968).
    #[test]
    fn every_nal_unit_type_matches_table_5_and_ffmpeg() {
        #[rustfmt::skip]
        let table: [(u8, NalUnitType, &str, &str, &str); 32] = [
            ( 0, NalUnitType::TrailNut, "TRAIL_NUT", "TRAIL_NUT", "100000001"),
            ( 1, NalUnitType::StsaNut, "STSA_NUT", "STSA_NUT", "100000000"),
            ( 2, NalUnitType::RadlNut, "RADL_NUT", "RADL_NUT", "100000110"),
            ( 3, NalUnitType::RaslNut, "RASL_NUT", "RASL_NUT", "100001010"),
            ( 4, NalUnitType::RsvVcl4, "RSV_VCL_4", "RSV_VCL4", "100000000"),
            ( 5, NalUnitType::RsvVcl5, "RSV_VCL_5", "RSV_VCL5", "100000000"),
            ( 6, NalUnitType::RsvVcl6, "RSV_VCL_6", "RSV_VCL6", "100000000"),
            ( 7, NalUnitType::IdrWRadl, "IDR_W_RADL", "IDR_W_RADL", "111000000"),
            ( 8, NalUnitType::IdrNLp, "IDR_N_LP", "IDR_N_LP", "111000000"),
            ( 9, NalUnitType::CraNut, "CRA_NUT", "CRA_NUT", "110100000"),
            (10, NalUnitType::GdrNut, "GDR_NUT", "GDR_NUT", "100010000"),
            (11, NalUnitType::RsvIrap11, "RSV_IRAP_11", "RSV_IRAP_11", "100000000"),
            (12, NalUnitType::OpiNut, "OPI_NUT", "OPI_NUT", "000000000"),
            (13, NalUnitType::DciNut, "DCI_NUT", "DCI_NUT", "000000000"),
            (14, NalUnitType::VpsNut, "VPS_NUT", "VPS_NUT", "000000000"),
            (15, NalUnitType::SpsNut, "SPS_NUT", "SPS_NUT", "000000000"),
            (16, NalUnitType::PpsNut, "PPS_NUT", "PPS_NUT", "000000000"),
            (17, NalUnitType::PrefixApsNut, "PREFIX_APS_NUT", "APS_PREFIX", "000000000"),
            (18, NalUnitType::SuffixApsNut, "SUFFIX_APS_NUT", "APS_SUFFIX", "000000000"),
            (19, NalUnitType::PhNut, "PH_NUT", "PH_NUT", "000000000"),
            (20, NalUnitType::AudNut, "AUD_NUT", "AUD_NUT", "000000000"),
            (21, NalUnitType::EosNut, "EOS_NUT", "EOS_NUT", "000000000"),
            (22, NalUnitType::EobNut, "EOB_NUT", "EOB_NUT", "000000000"),
            (23, NalUnitType::PrefixSeiNut, "PREFIX_SEI_NUT", "SEI_PREFIX", "000000000"),
            (24, NalUnitType::SuffixSeiNut, "SUFFIX_SEI_NUT", "SEI_SUFFIX", "000000000"),
            (25, NalUnitType::FdNut, "FD_NUT", "FD_NUT", "000000000"),
            (26, NalUnitType::RsvNvcl26, "RSV_NVCL_26", "RSV_NVCL26", "000000000"),
            (27, NalUnitType::RsvNvcl27, "RSV_NVCL_27", "RSV_NVCL27", "000000000"),
            (28, NalUnitType::Unspec28, "UNSPEC_28", "UNSPEC28", "000000000"),
            (29, NalUnitType::Unspec29, "UNSPEC_29", "UNSPEC29", "000000000"),
            (30, NalUnitType::Unspec30, "UNSPEC_30", "UNSPEC30", "000000000"),
            (31, NalUnitType::Unspec31, "UNSPEC_31", "UNSPEC31", "000000000"),
        ];
        for (value, ty, spec_name, ffmpeg_name, flags) in table {
            assert_eq!(NalUnitType::from_u8(value), ty, "{value}");
            assert_eq!(ty as u8, value, "{ty:?}");
            assert_eq!(ty.name(), spec_name, "{value}");
            // FFmpeg's names differ from Table 5 only in spelling (APS_PREFIX, RSV_VCL4, ...)
            let squash = |n: &str| {
                let mut chars: Vec<char> = n.replace("NUT", "").replace('_', "").chars().collect();
                chars.sort_unstable();
                chars
            };
            assert_eq!(squash(spec_name), squash(ffmpeg_name), "{value}");
            let got: String = [
                ty.is_vcl(),
                ty.is_irap(),
                ty.is_idr(),
                ty.is_cra(),
                ty.is_gdr(),
                ty.is_rasl(),
                ty.is_radl(),
                ty.is_leading(),
                ty.is_trailing(),
            ]
            .iter()
            .map(|&b| if b { '1' } else { '0' })
            .collect();
            assert_eq!(got, flags, "{value} {spec_name}");
            // the header parser gives the same type for every layer and temporal id
            for (layer, tid_plus1) in [(0u8, 1u8), (1, 7), (55, 2), (63, 1)] {
                let header = parse_nal_header(&[layer, (value << 3) | tid_plus1]).unwrap();
                assert_eq!(header.nal_unit_type, ty);
                assert_eq!(header.nuh_layer_id, layer);
                assert_eq!(header.nuh_temporal_id_plus1, tid_plus1);
                assert_eq!(header.temporal_id(), tid_plus1 - 1);
            }
        }
        // values that do not fit the 5-bit field
        for value in [32u8, 33, 0x7F, 0xFF] {
            assert_eq!(NalUnitType::from_u8(value), NalUnitType::Unspec31);
        }
    }

    /// The parameter set values of the issue's reproduction: `00 79` is SPS_NUT and `00 71` is
    /// VPS_NUT (FFmpeg trace_headers: `nal_unit_type: 15(SPS_NUT)`, `14(VPS_NUT)`), and the
    /// neighbours a one-off shift would land on (#968).
    #[test]
    fn parameter_set_headers_from_the_issue() {
        let ty = |b: [u8; 2]| parse_nal_header(&b).unwrap().nal_unit_type;
        assert_eq!(ty([0x00, 0x71]), NalUnitType::VpsNut);
        assert_eq!(ty([0x00, 0x79]), NalUnitType::SpsNut);
        assert_eq!(ty([0x00, 0x81]), NalUnitType::PpsNut);
        assert_eq!(ty([0x00, 0x89]), NalUnitType::PrefixApsNut);
        assert_eq!(ty([0x00, 0x61]), NalUnitType::OpiNut);
        assert_eq!(ty([0x00, 0x69]), NalUnitType::DciNut);
        assert_eq!(ty([0x00, 0x99]), NalUnitType::PhNut);
        assert_eq!(ty([0x00, 0xA1]), NalUnitType::AudNut);
    }

    /// Header bit layout: forbidden_zero_bit(1) nuh_reserved_zero_bit(1) nuh_layer_id(6)
    /// nal_unit_type(5) nuh_temporal_id_plus1(3). Every bit position is moved alone.
    #[test]
    fn header_fields_sit_at_their_bit_positions() {
        // each bit of the 16 alone, except the forbidden bit (rejected below)
        for bit in 0..15 {
            let word = 1u16 << bit;
            let bytes = word.to_be_bytes();
            let result = parse_nal_header(&bytes);
            if bit < 3 {
                // only temporal id bits set: tid_plus1 = 1, 2 or 4
                let h = result.unwrap();
                assert_eq!(h.nuh_temporal_id_plus1, 1 << bit);
                assert_eq!(h.nal_unit_type, NalUnitType::TrailNut);
                assert_eq!(h.nuh_layer_id, 0);
            } else {
                // temporal id plus 1 is 0: rejected whatever the other bits are
                assert!(result.is_err(), "bit {bit}");
                let h = parse_nal_header(&(word | 1).to_be_bytes()).unwrap();
                match bit {
                    3..=7 => assert_eq!(h.nal_unit_type as u8, 1 << (bit - 3), "bit {bit}"),
                    8..=13 => assert_eq!(h.nuh_layer_id, 1 << (bit - 8), "bit {bit}"),
                    // nuh_reserved_zero_bit: ignored (7.4.2.2), FFmpeg ignores it too
                    _ => {
                        assert_eq!(h.nuh_layer_id, 0);
                        assert_eq!(h.nal_unit_type, NalUnitType::TrailNut);
                    }
                }
            }
        }
    }

    /// Boundary values of the header: forbidden bit, temporal id 0 (both rejected, as FFmpeg
    /// skips such NAL units), reserved layer ids 56..=63 (kept as read), too-short input.
    #[test]
    fn header_boundary_values() {
        assert!(matches!(
            parse_nal_header(&[0x80, 0x01]),
            Err(VvcError::InvalidData(m)) if m.contains("forbidden_zero_bit")
        ));
        for ty in 0..32u8 {
            assert!(matches!(
                parse_nal_header(&[0x00, ty << 3]),
                Err(VvcError::InvalidData(m)) if m.contains("nuh_temporal_id_plus1")
            ));
        }
        for layer in 55..=63u8 {
            assert_eq!(
                parse_nal_header(&[layer, 0xA1]).unwrap().nuh_layer_id,
                layer
            );
        }
        let all_ones = parse_nal_header(&[0x7F, 0xFF]).unwrap();
        assert_eq!(all_ones.nuh_layer_id, 63);
        assert_eq!(all_ones.nal_unit_type, NalUnitType::Unspec31);
        assert_eq!(all_ones.temporal_id(), 6);
        for short in [&[][..], &[0x00][..]] {
            assert!(matches!(
                parse_nal_header(short),
                Err(VvcError::InsufficientData { expected: 2, actual }) if actual == short.len()
            ));
        }
        // a stream with a temporal id 0 NAL unit is rejected as a whole, like a forbidden bit
        assert!(parse_nal_units(&[0, 0, 1, 0x00, 0x79, 0x80, 0, 0, 1, 0x00, 0xA0, 0x08]).is_err());
    }

    #[test]
    fn test_find_nal_units() {
        let data = [
            0x00, 0x00, 0x00, 0x01, 0x00, 0x01, // VPS header
            0xAA, 0xBB, 0x00, 0x00, 0x01, 0x00, 0x81, // SPS header
            0xCC, 0xDD,
        ];

        let units = find_nal_units(&data);
        assert_eq!(units.len(), 2);
    }
}
