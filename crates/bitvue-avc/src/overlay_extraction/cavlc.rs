//! coded_block_pattern me(v) mapping (9.1.2, Table 9-4) for inter macroblocks.
//!
//! The walk used to try to skip CAVLC residual blocks with a coeff_token table for nC 0..1 only,
//! a simplified total_zeros and no level decoding (#1105): past the first coded residual it read
//! misaligned bits and reported them as macroblocks. It now stops at the first macroblock whose
//! residual is in the NAL unit, so only the CBP mapping is needed.

/// CBP of an inter macroblock by codeNum, ChromaArrayType 1 or 2 (Table 9-4, inter column):
/// value = CodedBlockPatternLuma | (CodedBlockPatternChroma << 4).
pub(super) static CBP_INTER: [u8; 48] = [
    0, 16, 1, 2, 4, 8, 32, 3, 5, 10, 12, 15, 47, 7, 11, 13, 14, 6, 9, 31, 35, 37, 42, 44, 33, 34,
    36, 40, 17, 18, 20, 24, 19, 21, 26, 28, 23, 27, 29, 30, 22, 25, 38, 39, 41, 43, 45, 46,
];

/// CBP of an inter macroblock by codeNum, ChromaArrayType 0 or 3 (Table 9-4, inter column):
/// CodedBlockPatternLuma only.
pub(super) static CBP_INTER_NO_CHROMA_CBP: [u8; 16] =
    [0, 1, 2, 4, 8, 3, 5, 10, 12, 15, 7, 11, 13, 14, 6, 9];

/// (CodedBlockPatternLuma, CodedBlockPatternChroma) of an inter macroblock's coded_block_pattern
/// codeNum, or `None` for a codeNum outside the table.
pub(super) fn inter_cbp(code_num: u32, chroma_array_type: u8) -> Option<(u8, u8)> {
    if matches!(chroma_array_type, 1 | 2) {
        let cbp = *CBP_INTER.get(code_num as usize)?;
        Some((cbp & 0x0F, cbp >> 4))
    } else {
        Some((*CBP_INTER_NO_CHROMA_CBP.get(code_num as usize)?, 0))
    }
}
