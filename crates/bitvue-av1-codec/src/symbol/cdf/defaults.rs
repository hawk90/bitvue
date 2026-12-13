//! Default CDF tables: the spec's `Default_*_Cdf` values `CdfContext` starts a frame from
//! (`tests/cdf_defaults_oracle.rs` checks every one against the spec). The tables themselves are
//! in `modes` (the qindex-independent ones) and `coef_luma` / `coef_chroma` (the coefficient
//! tables, one set per qindex bucket); this file holds the row builders and assembles a context.

use super::*;

mod coef_chroma;
mod coef_luma;
mod modes;

/// Build a 2-symbol CDF from a raw rav1d default probability (`0..=CDF_SCALE`, already the real
/// spec value). Same descending-threshold +
/// adaptation-count-slot shape as `skip_cdf`'s per-context entries (see that field's doc).
pub(super) fn binary_ctx_cdf(raw_prob: u16) -> Vec<u16> {
    vec![CDF_SCALE - raw_prob, 0, 0]
}

/// Build an N-symbol CDF from `N-1` raw rav1d default probabilities (already the real spec
/// values). Same shape as `binary_ctx_cdf` generalized to more than 2 symbols -- per-element
/// `32768-p`, then the last symbol's implicit-0 boundary and the adaptation-count slot appended.
pub(super) fn multi_ctx_cdf(raw_probs: &[u16]) -> Vec<u16> {
    let mut out: Vec<u16> = raw_probs.iter().map(|&p| CDF_SCALE - p).collect();
    out.push(0); // last symbol's implicit boundary
    out.push(0); // adaptation count starts at 0
    out
}

/// Convert an ascending CDF (`cdf[0] = 0 .. cdf[n] = CDF_SCALE`, the spec's layout without its
/// count) into the descending form `ArithmeticDecoder::read_symbol`/`update_cdf` use:
/// `d[i] = CDF_SCALE - ascending[i+1]` for `i in 0..n_symbols`, then the adaptation count (0).
pub(super) fn to_descending(ascending: &[u16]) -> Vec<u16> {
    let n_symbols = ascending.len() - 1;
    let mut out: Vec<u16> = (0..n_symbols)
        .map(|i| CDF_SCALE - ascending[i + 1])
        .collect();
    out.push(0); // adaptation count starts at 0
    out
}

impl CdfContext {
    /// Create a new CDF context with default values for dav1d's qindex bucket 0
    /// (`qcat = 0`, `base_q_idx <= 20`). Thin back-compat wrapper -- every pre-existing caller
    /// that doesn't care about qindex-bucket selection keeps working unchanged. See
    /// `new_with_qcat`'s doc for the real 4-bucket behavior.
    pub fn new() -> Self {
        Self::new_with_qcat(0)
    }

    /// Create a new CDF context with default values selected from dav1d's real per-frame qindex
    /// bucket (`qcat`, real formula `(base_q_idx>20) + (base_q_idx>60) + (base_q_idx>120)`,
    /// see `SymbolDecoder::new_with_qcat`'s callers). Only the residual-coefficient CDF family
    /// (`txb_skip`/`eob_bin_*`/`eob_hi_bit`/`coeff_base_eob`/`coeff_base`/`coeff_br`, 12 luma +
    /// 12 chroma fields; `dc_sign` has the same values in every bucket) is qindex-bucketed in
    /// real AV1/dav1d -- every other field (partition/skip/intra-mode/ref-frame/MV/delta_q CDFs,
    /// etc.) is qcat-independent. `qcat` is clamped to `0..=3` (dav1d's real bucket count) rather
    /// than asserted, so a future caller passing something
    /// derived from an unclamped formula degrades to the highest real bucket instead of
    /// panicking.
    pub fn new_with_qcat(qcat: u8) -> Self {
        let qcat = qcat.min(3);
        Self {
            partition_cdfs: modes::partition_cdfs(),
            skip_cdf: modes::skip_cdf(),
            skip_mode_cdf: modes::skip_mode_cdf(),
            intra_cdf: modes::intra_cdf(),
            y_mode_cdf: modes::y_mode_cdf(),
            motion_mode_cdf: modes::motion_mode_cdf(),
            obmc_cdf: modes::obmc_cdf(),
            interintra_cdf: modes::interintra_cdf(),
            interintra_mode_cdf: modes::interintra_mode_cdf(),
            interintra_wedge_cdf: modes::interintra_wedge_cdf(),
            wedge_comp_cdf: modes::wedge_comp_cdf(),
            wedge_idx_cdf: modes::wedge_idx_cdf(),
            mask_comp_cdf: modes::mask_comp_cdf(),
            jnt_comp_cdf: modes::jnt_comp_cdf(),
            filter_cdf: modes::filter_cdf(),
            drl_bit_cdf: modes::drl_bit_cdf(),
            seg_pred_cdf: modes::seg_pred_cdf(),
            seg_id_cdf: modes::seg_id_cdf(),
            pal_y_cdf: modes::pal_y_cdf(),
            pal_uv_cdf: modes::pal_uv_cdf(),
            pal_sz_cdf: modes::pal_sz_cdf(),
            color_map_cdf: modes::color_map_cdf(),
            angle_delta_cdf: modes::angle_delta_cdf(),
            uv_mode_cdf: modes::uv_mode_cdf(),
            cfl_sign_cdf: modes::cfl_sign_cdf(),
            cfl_alpha_cdf: modes::cfl_alpha_cdf(),
            use_filter_intra_cdf: modes::use_filter_intra_cdf(),
            filter_intra_mode_cdf: modes::filter_intra_mode_cdf(),
            txpart_cdf: modes::txpart_cdf(),
            kfym: modes::kfym(),
            newmv_mode_cdf: modes::newmv_mode_cdf(),
            globalmv_mode_cdf: modes::globalmv_mode_cdf(),
            refmv_mode_cdf: modes::refmv_mode_cdf(),
            compound_mode_cdf: modes::compound_mode_cdf(),
            mv_joint_cdf: modes::mv_joint_cdf(),
            mv_comp: modes::mv_comp(),
            delta_q_cdf: modes::delta_q_cdf(),
            delta_lf_cdf: modes::delta_lf_cdf(),
            txb_skip_cdf: coef_luma::txb_skip_cdf(qcat),
            coeff_base_cdf: coef_luma::coeff_base_cdf(qcat),
            coeff_br_cdf: coef_luma::coeff_br_cdf(qcat),
            dc_sign_cdf: coef_luma::dc_sign_cdf(),
            eob_bin_16_cdf: coef_luma::eob_bin_16_cdf(qcat),
            eob_bin_32_cdf: coef_luma::eob_bin_32_cdf(qcat),
            eob_bin_64_cdf: coef_luma::eob_bin_64_cdf(qcat),
            eob_bin_128_cdf: coef_luma::eob_bin_128_cdf(qcat),
            eob_bin_256_cdf: coef_luma::eob_bin_256_cdf(qcat),
            eob_bin_512_cdf: coef_luma::eob_bin_512_cdf(qcat),
            eob_bin_1024_cdf: coef_luma::eob_bin_1024_cdf(qcat),
            eob_hi_bit_cdf: coef_luma::eob_hi_bit_cdf(qcat),
            coeff_base_eob_cdf: coef_luma::coeff_base_eob_cdf(qcat),
            txb_skip_cdf_chroma: coef_chroma::txb_skip_cdf_chroma(qcat),
            dc_sign_cdf_chroma: coef_chroma::dc_sign_cdf_chroma(),
            eob_bin_16_cdf_chroma: coef_chroma::eob_bin_16_cdf_chroma(qcat),
            eob_bin_32_cdf_chroma: coef_chroma::eob_bin_32_cdf_chroma(qcat),
            eob_bin_64_cdf_chroma: coef_chroma::eob_bin_64_cdf_chroma(qcat),
            eob_bin_128_cdf_chroma: coef_chroma::eob_bin_128_cdf_chroma(qcat),
            eob_bin_256_cdf_chroma: coef_chroma::eob_bin_256_cdf_chroma(qcat),
            eob_bin_512_cdf_chroma: coef_chroma::eob_bin_512_cdf_chroma(qcat),
            eob_bin_1024_cdf_chroma: coef_chroma::eob_bin_1024_cdf_chroma(qcat),
            eob_hi_bit_cdf_chroma: coef_chroma::eob_hi_bit_cdf_chroma(qcat),
            coeff_base_eob_cdf_chroma: coef_chroma::coeff_base_eob_cdf_chroma(qcat),
            coeff_base_cdf_chroma: coef_chroma::coeff_base_cdf_chroma(qcat),
            coeff_br_cdf_chroma: coef_chroma::coeff_br_cdf_chroma(qcat),
            txtp_intra1_cdf: modes::txtp_intra1_cdf(),
            txtp_intra2_cdf: modes::txtp_intra2_cdf(),
            txtp_inter1_cdf: modes::txtp_inter1_cdf(),
            txtp_inter2_cdf: modes::txtp_inter2_cdf(),
            txtp_inter3_cdf: modes::txtp_inter3_cdf(),
            txsz_cdf: modes::txsz_cdf(),
            comp_mode_cdf: modes::comp_mode_cdf(),
            single_ref_p1_cdf: modes::single_ref_p1_cdf(),
            single_ref_p2_cdf: modes::single_ref_p2_cdf(),
            single_ref_p3_cdf: modes::single_ref_p3_cdf(),
            single_ref_p4_cdf: modes::single_ref_p4_cdf(),
            single_ref_p5_cdf: modes::single_ref_p5_cdf(),
            single_ref_p6_cdf: modes::single_ref_p6_cdf(),
            comp_ref_type_cdf: modes::comp_ref_type_cdf(),
            uni_comp_ref_cdf: modes::uni_comp_ref_cdf(),
            uni_comp_ref_p1_cdf: modes::uni_comp_ref_p1_cdf(),
            uni_comp_ref_p2_cdf: modes::uni_comp_ref_p2_cdf(),
            comp_ref_cdf: modes::comp_ref_cdf(),
            comp_ref_p1_cdf: modes::comp_ref_p1_cdf(),
            comp_ref_p2_cdf: modes::comp_ref_p2_cdf(),
            comp_bwdref_cdf: modes::comp_bwdref_cdf(),
            comp_bwdref_p1_cdf: modes::comp_bwdref_p1_cdf(),
            use_intrabc_cdf: modes::use_intrabc_cdf(),
            restore_switchable_cdf: modes::restore_switchable_cdf(),
            restore_wiener_cdf: modes::restore_wiener_cdf(),
            restore_sgrproj_cdf: modes::restore_sgrproj_cdf(),
        }
    }
}
