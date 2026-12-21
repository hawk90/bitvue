//! CAVLC entropy decoding of the macroblock layer: coded_block_pattern me(v) (9.1.2, Table 9-4)
//! and residual_block_cavlc() (7.3.5.3.3, 9.2).
//!
//! The VLC tables were transcribed into the layout of the standard (TotalCoeff, TrailingOnes;
//! tzVlcIndex, total_zeros; zerosLeft, run_before); `cavlc_table_tests` checks every entry
//! against the reference decoder's tables (JM 19.1 ldecod vlc.c / vlc.h, as numbers in
//! `tests/fixtures/avc_cavlc_tables.txt`). The walk used to skip residual
//! blocks with a coeff_token table for nC 0..1 only, a simplified total_zeros and no level
//! decoding, and then stopped at the first residual (#1105); `tests/fixtures/*.jm` now pin every
//! residual block of the CAVLC clips in test_data against JM's syntax-element trace.

use crate::bitreader::BitReader;

/// CBP of an intra (I_NxN, SI) macroblock by codeNum, ChromaArrayType 1 or 2 (Table 9-4):
/// value = CodedBlockPatternLuma | (CodedBlockPatternChroma << 4).
pub(super) static CBP_INTRA: [u8; 48] = [
    47, 31, 15, 0, 23, 27, 29, 30, 7, 11, 13, 14, 39, 43, 45, 46, 16, 3, 5, 10, 12, 19, 21, 26, 28,
    35, 37, 42, 44, 1, 2, 4, 8, 17, 18, 20, 24, 6, 9, 22, 25, 32, 33, 34, 36, 40, 38, 41,
];

/// CBP of an intra macroblock by codeNum, ChromaArrayType 0 or 3 (Table 9-4).
pub(super) static CBP_INTRA_NO_CHROMA_CBP: [u8; 16] =
    [15, 0, 7, 11, 13, 14, 3, 5, 10, 12, 1, 2, 4, 8, 6, 9];

/// CBP of an inter macroblock by codeNum, ChromaArrayType 1 or 2 (Table 9-4, inter column).
/// codeNum 28..=47 used to be out of order (17, 18, 20, 24, ... from 28 instead of 39, 43, 45,
/// 46, 17, ...).
pub(super) static CBP_INTER: [u8; 48] = [
    0, 16, 1, 2, 4, 8, 32, 3, 5, 10, 12, 15, 47, 7, 11, 13, 14, 6, 9, 31, 35, 37, 42, 44, 33, 34,
    36, 40, 39, 43, 45, 46, 17, 18, 20, 24, 19, 21, 26, 28, 23, 27, 29, 30, 22, 25, 38, 41,
];

/// CBP of an inter macroblock by codeNum, ChromaArrayType 0 or 3 (Table 9-4, inter column):
/// CodedBlockPatternLuma only.
pub(super) static CBP_INTER_NO_CHROMA_CBP: [u8; 16] =
    [0, 1, 2, 4, 8, 3, 5, 10, 12, 15, 7, 11, 13, 14, 6, 9];

/// (CodedBlockPatternLuma, CodedBlockPatternChroma) of a coded_block_pattern codeNum of an
/// intra (`intra`: Intra_4x4, Intra_8x8) or inter macroblock, or `None` for a codeNum outside
/// the table.
pub(super) fn cbp(code_num: u32, chroma_array_type: u8, intra: bool) -> Option<(u8, u8)> {
    let table: &[u8] = match (matches!(chroma_array_type, 1 | 2), intra) {
        (true, true) => &CBP_INTRA,
        (true, false) => &CBP_INTER,
        (false, true) => &CBP_INTRA_NO_CHROMA_CBP,
        (false, false) => &CBP_INTER_NO_CHROMA_CBP,
    };
    let v = *table.get(code_num as usize)?;
    #[cfg(test)]
    coverage::hit(
        match (matches!(chroma_array_type, 1 | 2), intra) {
            (true, true) => "cbp_intra_12",
            (true, false) => "cbp_inter_12",
            (false, true) => "cbp_intra_03",
            (false, false) => "cbp_inter_03",
        },
        code_num as usize,
        0,
    );
    Some((v & 0x0F, v >> 4))
}

/// Test-only record of the table entries decoded on this thread between [`coverage::start`]
/// and [`coverage::finish`]: (table, row, entry) in the naming of
/// `tests/fixtures/avc_cavlc_tables.txt` (entry 0 for the coded_block_pattern tables).
#[cfg(test)]
pub(super) mod coverage {
    use std::cell::RefCell;
    use std::collections::BTreeSet;

    pub(in crate::overlay_extraction) type Entry = (&'static str, usize, usize);

    thread_local! {
        static HITS: RefCell<Option<BTreeSet<Entry>>> = const { RefCell::new(None) };
    }

    pub(in crate::overlay_extraction) fn start() {
        HITS.with(|h| *h.borrow_mut() = Some(BTreeSet::new()));
    }

    pub(in crate::overlay_extraction) fn finish() -> BTreeSet<Entry> {
        HITS.with(|h| h.borrow_mut().take().unwrap_or_default())
    }

    pub(super) fn hit(table: &'static str, row: usize, entry: usize) {
        HITS.with(|h| {
            if let Some(hits) = h.borrow_mut().as_mut() {
                hits.insert((table, row, entry));
            }
        });
    }
}

/// A codeword: (length in bits, code). Length 0: no codeword for this entry.
pub(super) type Vlc = (u8, u16);

/// What residual_block_cavlc() read of one block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Block {
    pub(super) total_coeff: u8,
    pub(super) trailing_ones: u8,
    /// levelVal[0..TotalCoeff] (9.2.2), in decoding order (highest frequency first).
    pub(super) levels: [i32; 16],
    /// total_zeros (9.2.3); 0 when TotalCoeff is maxNumCoeff and it is not coded.
    pub(super) total_zeros: u8,
    /// runVal[0..TotalCoeff] (9.2.4): the zeros before each coefficient, in decoding order.
    pub(super) runs: [u8; 16],
}

/// The coeff_token table nC selects: 0..=3 for 0 <= nC < 2, 2 <= nC < 4, 4 <= nC < 8,
/// 8 <= nC (9.2.1).
pub(super) fn coeff_token_table(nc: i32) -> u8 {
    match nc {
        ..=1 => 0,
        2..=3 => 1,
        4..=7 => 2,
        _ => 3,
    }
}

/// The index of the codeword of `table` the reader stands at, which is consumed; `None` when no
/// codeword matches (the tables are prefix-free, so at most one does).
fn read_vlc(reader: &mut BitReader, table: &[Vlc]) -> Option<usize> {
    let avail = reader.remaining_bits().min(16);
    if avail == 0 {
        return None;
    }
    let bits = reader.inner().peek_bits(avail as u8).ok()? << (16 - avail);
    let k = table.iter().position(|&(len, code)| {
        len > 0 && usize::from(len) <= avail && bits >> (16 - u32::from(len)) == u32::from(code)
    })?;
    reader.skip_bits(usize::from(table[k].0)).ok()?;
    Some(k)
}

/// coeff_token (9.2.1) with `nc` (-1, -2 for chroma DC): (TotalCoeff, TrailingOnes).
fn read_coeff_token(reader: &mut BitReader, nc: i32) -> Option<(u8, u8)> {
    let table: &[[Vlc; 4]] = match nc {
        -1 => &COEFF_TOKEN_CHROMA_DC[0],
        -2 => &COEFF_TOKEN_CHROMA_DC[1],
        _ if nc < 0 => return None,
        _ => match coeff_token_table(nc) {
            3 => {
                // 6-bit FLC: TotalCoeff - 1 in the 4 MSBs, TrailingOnes in the 2 LSBs; 000011
                // is TotalCoeff 0.
                let code = reader.read_bits(6).ok()?;
                if code == 3 {
                    return Some((0, 0));
                }
                let (total, ones) = ((code >> 2) as u8 + 1, (code & 3) as u8);
                return (ones <= total).then_some((total, ones));
            }
            t => &COEFF_TOKEN[usize::from(t)],
        },
    };
    let k = read_vlc(reader, table.as_flattened())?;
    #[cfg(test)]
    coverage::hit(
        match nc {
            -1 => "coeff_token_chroma_dc_420",
            -2 => "coeff_token_chroma_dc_422",
            _ => ["coeff_token_0", "coeff_token_1", "coeff_token_2"]
                [usize::from(coeff_token_table(nc))],
        },
        k / 4,
        k % 4,
    );
    Some(((k / 4) as u8, (k % 4) as u8))
}

/// level_prefix (9.2.2.1): leading zero bits before a 1. Longer than 31 zero bits is rejected
/// (levelCode would not fit; a conformant level_prefix is far below, 7.4.5.3.3).
fn read_level_prefix(reader: &mut BitReader) -> Option<u32> {
    for zeros in 0..32 {
        if reader.read_bit().ok()? {
            return Some(zeros);
        }
    }
    None
}

/// residual_block_cavlc(coeffLevel, 0, maxNumCoeff - 1, maxNumCoeff) (7.3.5.3.3) whose
/// coeff_token is decoded with `nc` (9.2.1; -1 / -2 for chroma DC of ChromaArrayType 1 / 2).
/// The levels and runs are read to their end and not kept. `None` when a codeword does not
/// match or a value is out of its range (TotalCoeff above maxNumCoeff, total_zeros or a
/// run_before past the zeros left).
pub(super) fn read_residual_block(
    reader: &mut BitReader,
    nc: i32,
    max_num_coeff: u8,
) -> Option<Block> {
    let (total_coeff, trailing_ones) = read_coeff_token(reader, nc)?;
    if total_coeff > max_num_coeff {
        return None;
    }
    let mut block = Block {
        total_coeff,
        trailing_ones,
        levels: [0; 16],
        total_zeros: 0,
        runs: [0; 16],
    };
    if total_coeff == 0 {
        return Some(block);
    }
    let (total, ones) = (u32::from(total_coeff), u32::from(trailing_ones));
    // Levels (9.2.2).
    let mut suffix_length: u32 = if total > 10 && ones < 3 { 1 } else { 0 };
    for i in 0..total {
        if i < ones {
            // trailing_ones_sign_flag
            block.levels[i as usize] = if reader.read_bit().ok()? { -1 } else { 1 };
            continue;
        }
        let prefix = read_level_prefix(reader)?;
        let suffix_size = if prefix == 14 && suffix_length == 0 {
            4
        } else if prefix >= 15 {
            prefix - 3
        } else {
            suffix_length
        };
        let suffix = if suffix_size > 0 {
            i64::from(reader.read_bits(suffix_size as u8).ok()?)
        } else {
            0
        };
        let mut level_code = (i64::from(prefix.min(15)) << suffix_length) + suffix;
        if prefix >= 15 && suffix_length == 0 {
            level_code += 15;
        }
        if prefix >= 16 {
            level_code += (1i64 << (prefix - 3)) - 4096;
        }
        if i == ones && ones < 3 {
            level_code += 2;
        }
        let level = if level_code % 2 == 0 {
            (level_code + 2) >> 1
        } else {
            (-level_code - 1) >> 1
        };
        // Clamped only for storage: a conformant level fits far inside i32.
        block.levels[i as usize] = level.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
        let level_abs = level.abs();
        if suffix_length == 0 {
            suffix_length = 1;
        }
        if level_abs > (3i64 << (suffix_length - 1)) && suffix_length < 6 {
            suffix_length += 1;
        }
    }
    // total_zeros (9.2.3) and run_before (9.2.4).
    let mut zeros_left = 0;
    if total < u32::from(max_num_coeff) {
        let row = total as usize - 1;
        let table: &[Vlc] = match max_num_coeff {
            4 => TOTAL_ZEROS_CHROMA_DC_420.get(row)?,
            8 => TOTAL_ZEROS_CHROMA_DC_422.get(row)?,
            _ => TOTAL_ZEROS_4X4.get(row)?,
        };
        zeros_left = read_vlc(reader, table)? as u32;
        #[cfg(test)]
        coverage::hit(
            match max_num_coeff {
                4 => "total_zeros_chroma_dc_420",
                8 => "total_zeros_chroma_dc_422",
                _ => "total_zeros_4x4",
            },
            row + 1,
            zeros_left as usize,
        );
        if total + zeros_left > u32::from(max_num_coeff) {
            return None;
        }
        block.total_zeros = zeros_left as u8;
    }
    for run_val in &mut block.runs[..total as usize - 1] {
        if zeros_left == 0 {
            break;
        }
        let run = read_vlc(reader, &RUN_BEFORE[zeros_left.min(7) as usize - 1])? as u32;
        #[cfg(test)]
        coverage::hit("run_before", zeros_left.min(7) as usize, run as usize);
        if run > zeros_left {
            return None;
        }
        *run_val = run as u8;
        zeros_left -= run;
    }
    block.runs[total as usize - 1] = zeros_left as u8;
    Some(block)
}

/// coeff_token for 0 <= nC < 2, 2 <= nC < 4 and 4 <= nC < 8 (Table 9-5), by [table][TotalCoeff]
/// [TrailingOnes]. 8 <= nC is a 6-bit fixed-length code ([`read_coeff_token`]).
#[rustfmt::skip]
pub(super) static COEFF_TOKEN: [[[Vlc; 4]; 17]; 3] = [
    [
        [(1, 0b1), (0, 0), (0, 0), (0, 0)],
        [(6, 0b000101), (2, 0b01), (0, 0), (0, 0)],
        [(8, 0b00000111), (6, 0b000100), (3, 0b001), (0, 0)],
        [(9, 0b000000111), (8, 0b00000110), (7, 0b0000101), (5, 0b00011)],
        [(10, 0b0000000111), (9, 0b000000110), (8, 0b00000101), (6, 0b000011)],
        [(11, 0b00000000111), (10, 0b0000000110), (9, 0b000000101), (7, 0b0000100)],
        [(13, 0b0000000001111), (11, 0b00000000110), (10, 0b0000000101), (8, 0b00000100)],
        [(13, 0b0000000001011), (13, 0b0000000001110), (11, 0b00000000101), (9, 0b000000100)],
        [(13, 0b0000000001000), (13, 0b0000000001010), (13, 0b0000000001101), (10, 0b0000000100)],
        [(14, 0b00000000001111), (14, 0b00000000001110), (13, 0b0000000001001), (11, 0b00000000100)],
        [(14, 0b00000000001011), (14, 0b00000000001010), (14, 0b00000000001101), (13, 0b0000000001100)],
        [(15, 0b000000000001111), (15, 0b000000000001110), (14, 0b00000000001001), (14, 0b00000000001100)],
        [(15, 0b000000000001011), (15, 0b000000000001010), (15, 0b000000000001101), (14, 0b00000000001000)],
        [(16, 0b0000000000001111), (15, 0b000000000000001), (15, 0b000000000001001), (15, 0b000000000001100)],
        [(16, 0b0000000000001011), (16, 0b0000000000001110), (16, 0b0000000000001101), (15, 0b000000000001000)],
        [(16, 0b0000000000000111), (16, 0b0000000000001010), (16, 0b0000000000001001), (16, 0b0000000000001100)],
        [(16, 0b0000000000000100), (16, 0b0000000000000110), (16, 0b0000000000000101), (16, 0b0000000000001000)],
    ],
    [
        [(2, 0b11), (0, 0), (0, 0), (0, 0)],
        [(6, 0b001011), (2, 0b10), (0, 0), (0, 0)],
        [(6, 0b000111), (5, 0b00111), (3, 0b011), (0, 0)],
        [(7, 0b0000111), (6, 0b001010), (6, 0b001001), (4, 0b0101)],
        [(8, 0b00000111), (6, 0b000110), (6, 0b000101), (4, 0b0100)],
        [(8, 0b00000100), (7, 0b0000110), (7, 0b0000101), (5, 0b00110)],
        [(9, 0b000000111), (8, 0b00000110), (8, 0b00000101), (6, 0b001000)],
        [(11, 0b00000001111), (9, 0b000000110), (9, 0b000000101), (6, 0b000100)],
        [(11, 0b00000001011), (11, 0b00000001110), (11, 0b00000001101), (7, 0b0000100)],
        [(12, 0b000000001111), (11, 0b00000001010), (11, 0b00000001001), (9, 0b000000100)],
        [(12, 0b000000001011), (12, 0b000000001110), (12, 0b000000001101), (11, 0b00000001100)],
        [(12, 0b000000001000), (12, 0b000000001010), (12, 0b000000001001), (11, 0b00000001000)],
        [(13, 0b0000000001111), (13, 0b0000000001110), (13, 0b0000000001101), (12, 0b000000001100)],
        [(13, 0b0000000001011), (13, 0b0000000001010), (13, 0b0000000001001), (13, 0b0000000001100)],
        [(13, 0b0000000000111), (14, 0b00000000001011), (13, 0b0000000000110), (13, 0b0000000001000)],
        [(14, 0b00000000001001), (14, 0b00000000001000), (14, 0b00000000001010), (13, 0b0000000000001)],
        [(14, 0b00000000000111), (14, 0b00000000000110), (14, 0b00000000000101), (14, 0b00000000000100)],
    ],
    [
        [(4, 0b1111), (0, 0), (0, 0), (0, 0)],
        [(6, 0b001111), (4, 0b1110), (0, 0), (0, 0)],
        [(6, 0b001011), (5, 0b01111), (4, 0b1101), (0, 0)],
        [(6, 0b001000), (5, 0b01100), (5, 0b01110), (4, 0b1100)],
        [(7, 0b0001111), (5, 0b01010), (5, 0b01011), (4, 0b1011)],
        [(7, 0b0001011), (5, 0b01000), (5, 0b01001), (4, 0b1010)],
        [(7, 0b0001001), (6, 0b001110), (6, 0b001101), (4, 0b1001)],
        [(7, 0b0001000), (6, 0b001010), (6, 0b001001), (4, 0b1000)],
        [(8, 0b00001111), (7, 0b0001110), (7, 0b0001101), (5, 0b01101)],
        [(8, 0b00001011), (8, 0b00001110), (7, 0b0001010), (6, 0b001100)],
        [(9, 0b000001111), (8, 0b00001010), (8, 0b00001101), (7, 0b0001100)],
        [(9, 0b000001011), (9, 0b000001110), (8, 0b00001001), (8, 0b00001100)],
        [(9, 0b000001000), (9, 0b000001010), (9, 0b000001101), (8, 0b00001000)],
        [(10, 0b0000001101), (9, 0b000000111), (9, 0b000001001), (9, 0b000001100)],
        [(10, 0b0000001001), (10, 0b0000001100), (10, 0b0000001011), (10, 0b0000001010)],
        [(10, 0b0000000101), (10, 0b0000001000), (10, 0b0000000111), (10, 0b0000000110)],
        [(10, 0b0000000001), (10, 0b0000000100), (10, 0b0000000011), (10, 0b0000000010)],
    ],
];
/// coeff_token for nC == -1 (ChromaArrayType 1) and nC == -2 (ChromaArrayType 2) (Table 9-5),
/// by [table][TotalCoeff][TrailingOnes].
#[rustfmt::skip]
pub(super) static COEFF_TOKEN_CHROMA_DC: [[[Vlc; 4]; 9]; 2] = [
    [
        [(2, 0b01), (0, 0), (0, 0), (0, 0)],
        [(6, 0b000111), (1, 0b1), (0, 0), (0, 0)],
        [(6, 0b000100), (6, 0b000110), (3, 0b001), (0, 0)],
        [(6, 0b000011), (7, 0b0000011), (7, 0b0000010), (6, 0b000101)],
        [(6, 0b000010), (8, 0b00000011), (8, 0b00000010), (7, 0b0000000)],
        [(0, 0), (0, 0), (0, 0), (0, 0)],
        [(0, 0), (0, 0), (0, 0), (0, 0)],
        [(0, 0), (0, 0), (0, 0), (0, 0)],
        [(0, 0), (0, 0), (0, 0), (0, 0)],
    ],
    [
        [(1, 0b1), (0, 0), (0, 0), (0, 0)],
        [(7, 0b0001111), (2, 0b01), (0, 0), (0, 0)],
        [(7, 0b0001110), (7, 0b0001101), (3, 0b001), (0, 0)],
        [(9, 0b000000111), (7, 0b0001100), (7, 0b0001011), (5, 0b00001)],
        [(9, 0b000000110), (9, 0b000000101), (7, 0b0001010), (6, 0b000001)],
        [(10, 0b0000000111), (10, 0b0000000110), (9, 0b000000100), (7, 0b0001001)],
        [(11, 0b00000000111), (11, 0b00000000110), (10, 0b0000000101), (7, 0b0001000)],
        [(12, 0b000000000111), (12, 0b000000000110), (11, 0b00000000101), (10, 0b0000000100)],
        [(13, 0b0000000000111), (12, 0b000000000101), (12, 0b000000000100), (11, 0b00000000100)],
    ],
];
/// total_zeros of 4x4 blocks (Tables 9-7, 9-8) by [tzVlcIndex - 1][total_zeros].
#[rustfmt::skip]
pub(super) static TOTAL_ZEROS_4X4: [[Vlc; 16]; 15] = [
    [(1, 0b1), (3, 0b011), (3, 0b010), (4, 0b0011), (4, 0b0010), (5, 0b00011), (5, 0b00010), (6, 0b000011), (6, 0b000010), (7, 0b0000011), (7, 0b0000010), (8, 0b00000011), (8, 0b00000010), (9, 0b000000011), (9, 0b000000010), (9, 0b000000001)],
    [(3, 0b111), (3, 0b110), (3, 0b101), (3, 0b100), (3, 0b011), (4, 0b0101), (4, 0b0100), (4, 0b0011), (4, 0b0010), (5, 0b00011), (5, 0b00010), (6, 0b000011), (6, 0b000010), (6, 0b000001), (6, 0b000000), (0, 0)],
    [(4, 0b0101), (3, 0b111), (3, 0b110), (3, 0b101), (4, 0b0100), (4, 0b0011), (3, 0b100), (3, 0b011), (4, 0b0010), (5, 0b00011), (5, 0b00010), (6, 0b000001), (5, 0b00001), (6, 0b000000), (0, 0), (0, 0)],
    [(5, 0b00011), (3, 0b111), (4, 0b0101), (4, 0b0100), (3, 0b110), (3, 0b101), (3, 0b100), (4, 0b0011), (3, 0b011), (4, 0b0010), (5, 0b00010), (5, 0b00001), (5, 0b00000), (0, 0), (0, 0), (0, 0)],
    [(4, 0b0101), (4, 0b0100), (4, 0b0011), (3, 0b111), (3, 0b110), (3, 0b101), (3, 0b100), (3, 0b011), (4, 0b0010), (5, 0b00001), (4, 0b0001), (5, 0b00000), (0, 0), (0, 0), (0, 0), (0, 0)],
    [(6, 0b000001), (5, 0b00001), (3, 0b111), (3, 0b110), (3, 0b101), (3, 0b100), (3, 0b011), (3, 0b010), (4, 0b0001), (3, 0b001), (6, 0b000000), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0)],
    [(6, 0b000001), (5, 0b00001), (3, 0b101), (3, 0b100), (3, 0b011), (2, 0b11), (3, 0b010), (4, 0b0001), (3, 0b001), (6, 0b000000), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0)],
    [(6, 0b000001), (4, 0b0001), (5, 0b00001), (3, 0b011), (2, 0b11), (2, 0b10), (3, 0b010), (3, 0b001), (6, 0b000000), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0)],
    [(6, 0b000001), (6, 0b000000), (4, 0b0001), (2, 0b11), (2, 0b10), (3, 0b001), (2, 0b01), (5, 0b00001), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0)],
    [(5, 0b00001), (5, 0b00000), (3, 0b001), (2, 0b11), (2, 0b10), (2, 0b01), (4, 0b0001), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0)],
    [(4, 0b0000), (4, 0b0001), (3, 0b001), (3, 0b010), (1, 0b1), (3, 0b011), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0)],
    [(4, 0b0000), (4, 0b0001), (2, 0b01), (1, 0b1), (3, 0b001), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0)],
    [(3, 0b000), (3, 0b001), (1, 0b1), (2, 0b01), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0)],
    [(2, 0b00), (2, 0b01), (1, 0b1), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0)],
    [(1, 0b0), (1, 0b1), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0)],
];
/// total_zeros of a 2x2 chroma DC block (Table 9-9a) by [tzVlcIndex - 1][total_zeros].
#[rustfmt::skip]
pub(super) static TOTAL_ZEROS_CHROMA_DC_420: [[Vlc; 4]; 3] = [
    [(1, 0b1), (2, 0b01), (3, 0b001), (3, 0b000)],
    [(1, 0b1), (2, 0b01), (2, 0b00), (0, 0)],
    [(1, 0b1), (1, 0b0), (0, 0), (0, 0)],
];
/// total_zeros of a 2x4 chroma DC block (Table 9-9b) by [tzVlcIndex - 1][total_zeros].
#[rustfmt::skip]
pub(super) static TOTAL_ZEROS_CHROMA_DC_422: [[Vlc; 8]; 7] = [
    [(1, 0b1), (3, 0b010), (3, 0b011), (4, 0b0010), (4, 0b0011), (4, 0b0001), (5, 0b00001), (5, 0b00000)],
    [(3, 0b000), (2, 0b01), (3, 0b001), (3, 0b100), (3, 0b101), (3, 0b110), (3, 0b111), (0, 0)],
    [(3, 0b000), (3, 0b001), (2, 0b01), (2, 0b10), (3, 0b110), (3, 0b111), (0, 0), (0, 0)],
    [(3, 0b110), (2, 0b00), (2, 0b01), (2, 0b10), (3, 0b111), (0, 0), (0, 0), (0, 0)],
    [(2, 0b00), (2, 0b01), (2, 0b10), (2, 0b11), (0, 0), (0, 0), (0, 0), (0, 0)],
    [(2, 0b00), (2, 0b01), (1, 0b1), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0)],
    [(1, 0b0), (1, 0b1), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0)],
];
/// run_before (Table 9-10) by [Min(zerosLeft, 7) - 1][run_before].
#[rustfmt::skip]
pub(super) static RUN_BEFORE: [[Vlc; 15]; 7] = [
    [(1, 0b1), (1, 0b0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0)],
    [(1, 0b1), (2, 0b01), (2, 0b00), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0)],
    [(2, 0b11), (2, 0b10), (2, 0b01), (2, 0b00), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0)],
    [(2, 0b11), (2, 0b10), (2, 0b01), (3, 0b001), (3, 0b000), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0)],
    [(2, 0b11), (2, 0b10), (3, 0b011), (3, 0b010), (3, 0b001), (3, 0b000), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0)],
    [(2, 0b11), (3, 0b000), (3, 0b001), (3, 0b011), (3, 0b010), (3, 0b101), (3, 0b100), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0)],
    [(3, 0b111), (3, 0b110), (3, 0b101), (3, 0b100), (3, 0b011), (3, 0b010), (3, 0b001), (4, 0b0001), (5, 0b00001), (6, 0b000001), (7, 0b0000001), (8, 0b00000001), (9, 0b000000001), (10, 0b0000000001), (11, 0b00000000001)],
];
