//! Mutable accessors for the coefficient CDFs (`txb_skip`, `eob_bin`, `eob_hi_bit`,
//! `coeff_base_eob`, `coeff_base`, `coeff_br`, `dc_sign`, luma and chroma) and the transform
//! type and size CDFs read with them.

use super::*;

impl CdfContext {
    /// Get mutable `txb_skip` (all_zero) CDF for one transform block. `tx_size_class`: 0..=4 (see
    /// `tx_size_class`). `ctx`: 0..=6 -- see `SymbolDecoder::read_residual_block`'s doc for when
    /// callers pass a real neighbor-derived value vs. the `0` fallback.
    pub fn get_txb_skip_cdf_mut(&mut self, tx_size_class: usize, ctx: u8) -> &mut [u16] {
        &mut self.txb_skip_cdf[tx_size_class.min(4)][(ctx as usize).min(6)]
    }

    /// Get mutable `eob_bin` CDF for a transform block of `tx_size_px` pixels per side
    /// (4/8/16/32/64) and `is_1d` (`SymbolDecoder::read_transform_type_is_1d`'s result). 64x64
    /// shares the 1024-coefficient class with 32x32 (real AV1 caps the coefficient scan at the
    /// top-left 32x32 sub-area for larger transforms) -- matches `tx_size_class`'s doc. The
    /// 1024-coefficient class has no real `is_1d` axis in rav1d (see `eob_bin_1024_cdf`'s doc),
    /// so `is_1d` is ignored there.
    /// `width_dim`/`height_dim`: transform dims in samples (already 32-capped by the caller, see
    /// `scan::scan_table`'s doc) -- selection is by *total area* (`width_dim*height_dim`), not
    /// either dim alone: real spec/dav1d select `eob_bin`'s default CDF row by total coefficient
    /// count (`16/32/64/128/256/512/1024`), which is symmetric in width/height (a 4x8 and an 8x4
    /// transform share the same row) -- verified against dav1d's `default_coef_cdf`'s
    /// `eob_bin_16/32/64/128/256/512/1024` field names directly, not assumed. `eob_bin_512`/
    /// `_1024` have no real `is_1d` axis (see their field docs).
    pub fn get_eob_bin_cdf_mut(
        &mut self,
        width_dim: u32,
        height_dim: u32,
        is_1d: bool,
    ) -> &mut [u16] {
        eob_bin_by_area(
            width_dim * height_dim,
            is_1d,
            [
                &mut self.eob_bin_16_cdf,
                &mut self.eob_bin_32_cdf,
                &mut self.eob_bin_64_cdf,
                &mut self.eob_bin_128_cdf,
                &mut self.eob_bin_256_cdf,
            ],
            &mut self.eob_bin_512_cdf,
            &mut self.eob_bin_1024_cdf,
        )
    }

    /// Get mutable `eob_hi_bit` CDF -- the single context-coded first bit of `eob`'s extra-bits
    /// suffix (see `eob_hi_bit_cdf`'s doc). `tx_size_class`: 0..=4 (4x4..64x64, see
    /// `tx_size_class`). `eob_bin`: the symbol just read from `get_eob_bin_cdf_mut`'s CDF (0..=10).
    pub fn get_eob_hi_bit_cdf_mut(&mut self, tx_size_class: usize, eob_bin: u8) -> &mut [u16] {
        &mut self.eob_hi_bit_cdf[tx_size_class.min(4)][(eob_bin as usize).min(10)]
    }

    /// Get mutable `coeff_base_eob` CDF (level 1..=3 for the highest-scan-order nonzero
    /// coefficient), real context (`tx_size_class` 0..=4, `ctx` 0..=3 -- see
    /// `SymbolDecoder::coeff_base_eob_context`'s doc).
    pub fn get_coeff_base_eob_cdf_mut(&mut self, tx_size_class: usize, ctx: u8) -> &mut [u16] {
        &mut self.coeff_base_eob_cdf[tx_size_class.min(4)][(ctx as usize).min(3)]
    }

    /// Get mutable chroma `txb_skip` CDF -- see `txb_skip_cdf_chroma`'s doc for scope
    /// (`tx_size_class` 0..=3, `ctx` 0..=5 -- see `TileContext::txb_skip_context_chroma`'s doc).
    pub fn get_txb_skip_cdf_chroma_mut(&mut self, tx_size_class: usize, ctx: u8) -> &mut [u16] {
        &mut self.txb_skip_cdf_chroma[tx_size_class.min(3)][(ctx as usize).min(5)]
    }

    /// Get mutable chroma `dc_sign` CDF -- real 3-context chroma default (see
    /// `dc_sign_cdf_chroma`'s doc), `ctx` 0..=2 (`TileContext::dc_sign_context_chroma`'s doc).
    pub fn get_dc_sign_cdf_chroma_mut(&mut self, ctx: u8) -> &mut [u16] {
        &mut self.dc_sign_cdf_chroma[(ctx as usize).min(2)]
    }

    /// Get mutable chroma `eob_bin` CDF for a `width_px`x`height_px` chroma transform tile (each
    /// independently `<=32`, `txb_skip_cdf_chroma`'s doc) -- selection by *total area*, same
    /// symmetric-in-width/height reasoning as `get_eob_bin_cdf_mut`'s doc. `is_1d` is always
    /// `false` for chroma in this crate's scope, so there's no axis for it (unlike
    /// `get_eob_bin_cdf_mut`).
    pub fn get_eob_bin_cdf_chroma_mut(
        &mut self,
        width_px: u32,
        height_px: u32,
        is_1d: bool,
    ) -> &mut [u16] {
        eob_bin_by_area(
            width_px * height_px,
            is_1d,
            [
                &mut self.eob_bin_16_cdf_chroma,
                &mut self.eob_bin_32_cdf_chroma,
                &mut self.eob_bin_64_cdf_chroma,
                &mut self.eob_bin_128_cdf_chroma,
                &mut self.eob_bin_256_cdf_chroma,
            ],
            &mut self.eob_bin_512_cdf_chroma,
            &mut self.eob_bin_1024_cdf_chroma,
        )
    }

    /// Get mutable chroma `eob_hi_bit` CDF. `tx_size_class`: 0..=3. `eob_bin`: same real,
    /// dynamic indexing as luma's `get_eob_hi_bit_cdf_mut`.
    pub fn get_eob_hi_bit_cdf_chroma_mut(
        &mut self,
        tx_size_class: usize,
        eob_bin: u8,
    ) -> &mut [u16] {
        &mut self.eob_hi_bit_cdf_chroma[tx_size_class.min(3)][(eob_bin as usize).min(10)]
    }

    /// Get mutable chroma `coeff_base_eob` CDF. `tx_size_class`: 0..=3. `ctx`: same real formula
    /// as luma's (`SymbolDecoder::coeff_base_eob_context`, plane-agnostic).
    pub fn get_coeff_base_eob_cdf_chroma_mut(
        &mut self,
        tx_size_class: usize,
        ctx: u8,
    ) -> &mut [u16] {
        &mut self.coeff_base_eob_cdf_chroma[tx_size_class.min(3)][(ctx as usize).min(3)]
    }

    /// Get mutable chroma `coeff_base` CDF. `tx_size_class`: 0..=3. `ctx`: 0..=40, from
    /// `symbol::scan::lo_ctx` (same real formula as luma's, plane-agnostic -- only the default
    /// CDF values differ).
    pub fn get_coeff_base_cdf_chroma_mut(&mut self, tx_size_class: usize, ctx: u8) -> &mut [u16] {
        &mut self.coeff_base_cdf_chroma[tx_size_class.min(3)][(ctx as usize).min(40)]
    }

    /// Get mutable chroma `coeff_br` CDF. `tx_size_class`: 0..=3 (matches `coeff_base_cdf_chroma`
    /// exactly here, unlike luma's `min(tx_size_class,3)` cap against a 5-bucket table -- this
    /// crate's chroma table only ever has 4 buckets, 0..=3 is already the whole range). `ctx`:
    /// 0..=20.
    pub fn get_coeff_br_cdf_chroma_mut(&mut self, tx_size_class: usize, ctx: u8) -> &mut [u16] {
        &mut self.coeff_br_cdf_chroma[tx_size_class.min(3)][(ctx as usize).min(20)]
    }

    /// Get mutable `txtp_intra2` CDF (spec 5.11.47's reduced intra `transform_type()` alphabet).
    /// `tx_size_class`: only 0..=2 (4x4/8x8/16x16) are ever reached -- see
    /// `SymbolDecoder::read_transform_type_is_1d`'s doc.
    pub fn get_txtp_intra2_cdf_mut(&mut self, tx_size_class: usize, y_mode: u8) -> &mut [u16] {
        &mut self.txtp_intra2_cdf[tx_size_class.min(2)][(y_mode as usize).min(12)]
    }

    /// Get mutable `txtp_intra1` CDF (spec 5.11.47's full intra `transform_type()` alphabet).
    /// `tx_size_class`: only 0..=1 (4x4/8x8) are ever reached.
    pub fn get_txtp_intra1_cdf_mut(&mut self, tx_size_class: usize, y_mode: u8) -> &mut [u16] {
        &mut self.txtp_intra1_cdf[tx_size_class.min(1)][(y_mode as usize).min(12)]
    }

    /// Get mutable `txtp_inter3` CDF (spec 5.11.47's reduced/32x32 inter `transform_type()`
    /// alphabet). `tx_size_class`: only 0..=3 (4x4/8x8/16x16/32x32) are ever reached.
    pub fn get_txtp_inter3_cdf_mut(&mut self, tx_size_class: usize) -> &mut [u16] {
        &mut self.txtp_inter3_cdf[tx_size_class.min(3)]
    }

    /// Get mutable `txtp_inter2` CDF (spec 5.11.47's 16x16 inter `transform_type()` alphabet --
    /// only ever reached at that one tx size, so no context axis).
    pub fn get_txtp_inter2_cdf_mut(&mut self) -> &mut [u16] {
        &mut self.txtp_inter2_cdf
    }

    /// Get mutable `txtp_inter1` CDF (spec 5.11.47's full inter `transform_type()` alphabet).
    /// `tx_size_class`: only 0..=1 (4x4/8x8) are ever reached.
    pub fn get_txtp_inter1_cdf_mut(&mut self, tx_size_class: usize) -> &mut [u16] {
        &mut self.txtp_inter1_cdf[tx_size_class.min(1)]
    }

    /// Get mutable `tx_size()` depth CDF. `max_tx_class`: 1..=4 (4x4/class 0 never reaches this,
    /// see `SymbolDecoder::read_tx_size`'s doc). `ctx`: 0..=2, see
    /// `crate::tile::TileContext::tx_size_context`.
    pub fn get_txsz_cdf_mut(&mut self, max_tx_class: usize, ctx: u8) -> &mut [u16] {
        &mut self.txsz_cdf[max_tx_class.clamp(1, 4) - 1][(ctx as usize).min(2)]
    }

    /// Get mutable `coeff_base` CDF (level 0..=3 for every other coefficient position).
    /// `tx_size_class`: 0..=4 (see `tx_size_class`). `ctx`: 0..=40, from `symbol::scan::lo_ctx`.
    pub fn get_coeff_base_cdf_mut(&mut self, tx_size_class: usize, ctx: u8) -> &mut [u16] {
        &mut self.coeff_base_cdf[tx_size_class.min(4)][(ctx as usize).min(40)]
    }

    /// Get mutable `coeff_br` CDF (range-extension increment 0..=3). `capped_tx_size_class`:
    /// 0..=3 (`tx_size_class(..).min(3)`, one fewer bucket than `coeff_base_cdf` -- see this
    /// field's doc). `ctx`: 0..=20.
    pub fn get_coeff_br_cdf_mut(&mut self, capped_tx_size_class: usize, ctx: u8) -> &mut [u16] {
        &mut self.coeff_br_cdf[capped_tx_size_class.min(3)][(ctx as usize).min(20)]
    }

    /// Get mutable `dc_sign` CDF (sign of the DC coefficient). `ctx`: 0..=2 -- see
    /// `SymbolDecoder::read_residual_block`'s doc for when callers pass a real neighbor-derived
    /// value vs. the `0` fallback.
    pub fn get_dc_sign_cdf_mut(&mut self, ctx: u8) -> &mut [u16] {
        &mut self.dc_sign_cdf[(ctx as usize).min(2)]
    }
}

/// The `eob_bin` CDF of a transform with `area` coefficients: the 16/32/64/128/256 tables (each
/// with a 1-D axis) up to 256, then 512, then 1024 for anything larger.
fn eob_bin_by_area<'a>(
    area: u32,
    is_1d: bool,
    up_to_256: [&'a mut [Vec<u16>; 2]; 5],
    eob_bin_512: &'a mut Vec<u16>,
    eob_bin_1024: &'a mut Vec<u16>,
) -> &'a mut [u16] {
    let [b16, b32, b64, b128, b256] = up_to_256;
    let table = match area {
        0..=16 => b16,
        17..=32 => b32,
        33..=64 => b64,
        65..=128 => b128,
        129..=256 => b256,
        257..=512 => return eob_bin_512,
        _ => return eob_bin_1024,
    };
    &mut table[usize::from(is_1d)]
}
