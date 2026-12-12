//! JPEG XS picture header (PIH, 0xFF12) and component table (CDT, 0xFF13).
//!
//! ISO/IEC 21122-1 Annex A. Field layout as FFmpeg `jpegxs_parser.c` (Lcod..Nc) and SVT-JPEG-XS
//! `ParseHeader.c` `get_picture_header` / `get_component_table` read it (#853):
//!
//! | bytes | PIH fields (after Lpih = 26)                 |
//! |-------|----------------------------------------------|
//! | 0-3   | Lcod u32 (codestream bytes, 0 = variable)    |
//! | 4-5   | Ppih u16 (profile)                           |
//! | 6-7   | Plev u16 (level, sublevel)                   |
//! | 8-9   | Wf u16 (width)                               |
//! | 10-11 | Hf u16 (height)                              |
//! | 12-13 | Cw u16 (precinct width, 0 = picture width)   |
//! | 14-15 | Hsl u16 (slice height in precincts)          |
//! | 16    | Nc u8 (components)                           |
//! | 17    | Ng u8 (coefficient group size)               |
//! | 18    | Ss u8 (significance group size)              |
//! | 19    | Bw u8 (nominal bit precision of wavelet)     |
//! | 20    | Fq u4, Br u4                                 |
//! | 21    | Fslc u1, Ppoc u3, Cpih u4                    |
//! | 22    | Nlx u4, Nly u4 (decomposition levels)        |
//! | 23    | Lh u1, Rl u1, Qpih u2, Fs u2, Rm u2          |
//!
//! CDT: per component Bc u8 (bit depth), Sx u4, Sy u4 (sampling factors).

use crate::error::{JpegXsError, Result};

/// PIH payload length (Lpih 26 minus the 2-byte length field).
pub const PIH_PAYLOAD_LEN: usize = 24;

/// JPEG XS decomposition (wavelet) levels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DecompLevels {
    /// Horizontal decomposition levels (Nlx).
    pub horizontal: u8,
    /// Vertical decomposition levels (Nly).
    pub vertical: u8,
}

/// JPEG XS picture header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PictureHeader {
    /// Codestream size in bytes from SOC to EOC (Lcod), 0 for variable bit rate.
    pub lcod: u32,
    /// Profile (Ppih).
    pub profile: u16,
    /// Level and sublevel (Plev).
    pub level: u16,
    /// Picture width in pixels (Wf).
    pub width: u32,
    /// Picture height in pixels (Hf).
    pub height: u32,
    /// Precinct width in units of 8 * 2^Nlx * max Sx (Cw); 0 = one precinct across the picture.
    pub precinct_width_units: u16,
    /// Slice height in precincts (Hsl).
    pub slice_height_precincts: u16,
    /// Number of components (Nc).
    pub num_comps: u8,
    /// Coefficient group size (Ng).
    pub coeff_group_size: u8,
    /// Significance group size (Ss).
    pub significance_group_size: u8,
    /// Nominal bit precision of the wavelet coefficients (Bw).
    pub wavelet_bits: u8,
    /// Fractional bits of the wavelet coefficients (Fq); 0 = lossless.
    pub fractional_bits: u8,
    /// Bits per raw-coded coefficient code (Br).
    pub raw_bits: u8,
    /// Slice coding mode (Fslc).
    pub slice_coding_mode: u8,
    /// Progression order (Ppoc).
    pub progression_order: u8,
    /// Colour transformation (Cpih): 0 none, 1 RCT, 3 star-tetrix (CTS marker).
    pub colour_transform: u8,
    /// Decomposition levels (Nlx, Nly).
    pub decomp: DecompLevels,
    /// Long precinct header enforcement (Lh).
    pub long_header: bool,
    /// Raw-mode selection per packet (Rl).
    pub raw_per_packet: bool,
    /// Inverse quantizer type (Qpih).
    pub quantizer: u8,
    /// Sign handling strategy (Fs).
    pub sign_handling: u8,
    /// Run mode (Rm).
    pub run_mode: u8,
}

/// Parse a PIH payload (the bytes after Lpih).
pub fn parse_pih(data: &[u8]) -> Result<PictureHeader> {
    if data.len() < PIH_PAYLOAD_LEN {
        return Err(JpegXsError::UnexpectedEof(data.len()));
    }
    let u16_at = |i: usize| u16::from_be_bytes([data[i], data[i + 1]]);
    Ok(PictureHeader {
        lcod: u32::from_be_bytes([data[0], data[1], data[2], data[3]]),
        profile: u16_at(4),
        level: u16_at(6),
        width: u32::from(u16_at(8)),
        height: u32::from(u16_at(10)),
        precinct_width_units: u16_at(12),
        slice_height_precincts: u16_at(14),
        num_comps: data[16],
        coeff_group_size: data[17],
        significance_group_size: data[18],
        wavelet_bits: data[19],
        fractional_bits: data[20] >> 4,
        raw_bits: data[20] & 0x0F,
        slice_coding_mode: data[21] >> 7,
        progression_order: (data[21] >> 4) & 0x07,
        colour_transform: data[21] & 0x0F,
        decomp: DecompLevels {
            horizontal: data[22] >> 4,
            vertical: data[22] & 0x0F,
        },
        long_header: data[23] & 0x80 != 0,
        raw_per_packet: data[23] & 0x40 != 0,
        quantizer: (data[23] >> 4) & 0x03,
        sign_handling: (data[23] >> 2) & 0x03,
        run_mode: data[23] & 0x03,
    })
}

/// One CDT entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ComponentInfo {
    /// Bit depth (Bc).
    pub bit_depth: u8,
    /// Horizontal sampling factor (Sx).
    pub sx: u8,
    /// Vertical sampling factor (Sy).
    pub sy: u8,
}

/// Parse a CDT payload for `num_comps` components.
pub fn parse_cdt(data: &[u8], num_comps: usize) -> Result<Vec<ComponentInfo>> {
    if data.len() < 2 * num_comps {
        return Err(JpegXsError::UnexpectedEof(data.len()));
    }
    Ok(data
        .as_chunks::<2>()
        .0
        .iter()
        .take(num_comps)
        .map(|&[bc, s]| ComponentInfo {
            bit_depth: bc,
            sx: s >> 4,
            sy: s & 0x0F,
        })
        .collect())
}

/// Precinct and slice layout of a picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PrecinctGeometry {
    /// Precinct width in pixels (the last column may be narrower).
    pub precinct_width: u32,
    /// Precinct height in lines, 2^Nly (the last row may be shorter).
    pub precinct_height: u32,
    /// Precinct columns.
    pub cols: u32,
    /// Precinct rows.
    pub rows: u32,
    /// Slices, each Hsl precinct rows.
    pub num_slices: u32,
}

/// Precinct layout (SVT-JPEG-XS `pi_compute` / `calc_precinct_dimension`):
/// precinct height 2^Nly lines, rows ceil(Hf / 2^Nly); with Cw > 0 precinct width
/// Cs = 8 * Cw * max(Sx) * 2^Nlx and columns ceil(Wf / Cs), with Cw = 0 one column of Wf;
/// slices ceil(Hf / (Hsl * 2^Nly)).
///
/// `None` for an empty picture, a zero Hsl, or decomposition levels past 15.
pub fn precinct_geometry(pih: &PictureHeader, max_sx: u8) -> Option<PrecinctGeometry> {
    let (w, h) = (u64::from(pih.width), u64::from(pih.height));
    if w == 0 || h == 0 || pih.slice_height_precincts == 0 {
        return None;
    }
    // Nlx and Nly are 4-bit fields, so the shifts stay below 2^15.
    let precinct_height = 1u64 << pih.decomp.vertical.min(15);
    let precinct_width = match pih.precinct_width_units {
        0 => w,
        cw => (8 * u64::from(cw) * u64::from(max_sx.max(1))) << pih.decomp.horizontal.min(15),
    };
    let slice_lines = u64::from(pih.slice_height_precincts) * precinct_height;
    let to_u32 = |v: u64| u32::try_from(v).ok();
    Some(PrecinctGeometry {
        precinct_width: to_u32(precinct_width.min(w))?,
        precinct_height: to_u32(precinct_height.min(h))?,
        cols: to_u32(w.div_ceil(precinct_width))?,
        rows: to_u32(h.div_ceil(precinct_height))?,
        num_slices: to_u32(h.div_ceil(slice_lines))?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The PIH of `test_data/jpegxs_svt_64x32_422_10bit.jxs`.
    const SVT_PIH: [u8; 24] = [
        0x00, 0x00, 0x03, 0x00, 0x4A, 0x44, 0x00, 0x04, 0x00, 0x40, 0x00, 0x20, 0x00, 0x00, 0x00,
        0x04, 0x03, 0x04, 0x08, 0x14, 0x84, 0x00, 0x52, 0x40,
    ];

    #[test]
    fn svt_picture_header() {
        let p = parse_pih(&SVT_PIH).unwrap();
        assert_eq!((p.lcod, p.profile, p.level), (768, 0x4A44, 4));
        assert_eq!((p.width, p.height), (64, 32));
        assert_eq!((p.precinct_width_units, p.slice_height_precincts), (0, 4));
        assert_eq!(
            (p.num_comps, p.coeff_group_size, p.significance_group_size),
            (3, 4, 8)
        );
        assert_eq!((p.wavelet_bits, p.fractional_bits, p.raw_bits), (20, 8, 4));
        assert_eq!(
            (p.slice_coding_mode, p.progression_order, p.colour_transform),
            (0, 0, 0)
        );
        assert_eq!(
            p.decomp,
            DecompLevels {
                horizontal: 5,
                vertical: 2
            }
        );
        assert!(!p.long_header && p.raw_per_packet);
        assert_eq!((p.quantizer, p.sign_handling, p.run_mode), (0, 0, 0));
    }

    #[test]
    fn every_bit_field_is_read_from_its_own_bits() {
        let mut d = [0u8; 24];
        d[20] = 0x6A; // Fq 6, Br 10
        d[21] = 0xB3; // Fslc 1, Ppoc 3, Cpih 3
        d[22] = 0x9C; // Nlx 9, Nly 12
        d[23] = 0b1001_1110; // Lh 1, Rl 0, Qpih 1, Fs 3, Rm 2
        let p = parse_pih(&d).unwrap();
        assert_eq!((p.fractional_bits, p.raw_bits), (6, 10));
        assert_eq!(
            (p.slice_coding_mode, p.progression_order, p.colour_transform),
            (1, 3, 3)
        );
        assert_eq!((p.decomp.horizontal, p.decomp.vertical), (9, 12));
        assert!(p.long_header && !p.raw_per_packet);
        assert_eq!((p.quantizer, p.sign_handling, p.run_mode), (1, 3, 2));
        d[23] = 0b0110_0001; // Lh 0, Rl 1, Qpih 2, Fs 0, Rm 1
        let p = parse_pih(&d).unwrap();
        assert!(!p.long_header && p.raw_per_packet);
        assert_eq!((p.quantizer, p.sign_handling, p.run_mode), (2, 0, 1));
    }

    #[test]
    fn short_pih_is_an_error() {
        assert!(parse_pih(&SVT_PIH[..23]).is_err());
        assert!(parse_pih(&[]).is_err());
    }

    #[test]
    fn component_table() {
        let c = parse_cdt(&[0x0A, 0x11, 0x0A, 0x21, 0x0C, 0x22], 3).unwrap();
        assert_eq!(
            c,
            [
                ComponentInfo {
                    bit_depth: 10,
                    sx: 1,
                    sy: 1
                },
                ComponentInfo {
                    bit_depth: 10,
                    sx: 2,
                    sy: 1
                },
                ComponentInfo {
                    bit_depth: 12,
                    sx: 2,
                    sy: 2
                },
            ]
        );
        assert!(parse_cdt(&[0x08, 0x11], 2).is_err());
        assert!(parse_cdt(&[], 0).unwrap().is_empty());
    }

    fn pih(w: u32, h: u32, cw: u16, hsl: u16, nlx: u8, nly: u8) -> PictureHeader {
        let mut p = parse_pih(&SVT_PIH).unwrap();
        (
            p.width,
            p.height,
            p.precinct_width_units,
            p.slice_height_precincts,
        ) = (w, h, cw, hsl);
        p.decomp = DecompLevels {
            horizontal: nlx,
            vertical: nly,
        };
        p
    }

    #[test]
    fn precinct_geometry_full_width() {
        let g = precinct_geometry(&pih(70, 38, 0, 4, 3, 1), 1).unwrap();
        assert_eq!(
            g,
            PrecinctGeometry {
                precinct_width: 70,
                precinct_height: 2,
                cols: 1,
                rows: 19,
                num_slices: 5,
            }
        );
    }

    #[test]
    fn precinct_geometry_with_precinct_width() {
        // Cs = 8 * 2 * 2 * 2^3 = 256: 1920 / 256 -> 8 columns (last 128 wide).
        let g = precinct_geometry(&pih(1920, 1080, 2, 8, 3, 2), 2).unwrap();
        assert_eq!((g.precinct_width, g.cols), (256, 8));
        assert_eq!((g.precinct_height, g.rows, g.num_slices), (4, 270, 34));
        // max Sx 0 (no CDT) counts as 1.
        let g = precinct_geometry(&pih(1920, 1080, 2, 8, 3, 2), 0).unwrap();
        assert_eq!((g.precinct_width, g.cols), (128, 15));
        // Precinct wider than the picture: one column, width clamped.
        let g = precinct_geometry(&pih(100, 8, 1, 1, 5, 0), 1).unwrap();
        assert_eq!((g.precinct_width, g.cols), (100, 1));
        assert_eq!((g.precinct_height, g.rows, g.num_slices), (1, 8, 8));
        // Precinct taller than the picture: one row, height clamped.
        let g = precinct_geometry(&pih(100, 3, 0, 1, 2, 2), 1).unwrap();
        assert_eq!((g.precinct_height, g.rows, g.num_slices), (3, 1, 1));
    }

    #[test]
    fn precinct_geometry_extremes() {
        assert!(precinct_geometry(&pih(0, 8, 0, 1, 0, 0), 1).is_none());
        assert!(precinct_geometry(&pih(8, 0, 0, 1, 0, 0), 1).is_none());
        assert!(precinct_geometry(&pih(8, 8, 0, 0, 0, 0), 1).is_none());
        // Largest fields: no overflow.
        let g = precinct_geometry(&pih(65535, 65535, 65535, 65535, 15, 15), 15).unwrap();
        assert_eq!((g.cols, g.rows, g.num_slices), (1, 2, 1));
        assert_eq!((g.precinct_width, g.precinct_height), (65535, 32768));
        let g = precinct_geometry(&pih(65535, 65535, 1, 1, 0, 0), 1).unwrap();
        assert_eq!((g.cols, g.rows, g.num_slices), (8192, 65535, 65535));
    }
}
