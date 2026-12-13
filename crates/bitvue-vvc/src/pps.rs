//! VVC Picture Parameter Set (H.266 7.3.2.5, semantics 7.4.3.5) with the tile and
//! rectangular-slice layout it defines (6.5.1).
//!
//! The PPS syntax does not depend on the SPS (it carries its own `pps_log2_ctu_size_minus5`
//! whenever it partitions the picture), so [`parse_pps`] reads it alone; the checks and
//! derivations that need the SPS (7.4.3.5 constraints against SPS values, subpicture slices,
//! `NumSlicesInSubpic`) are in [`Pps::check_with_sps`] and [`Pps::slices`].

use crate::bitreader::{check_range, BitReader};
use crate::error::{Result, VvcError};
use crate::sps::{sub_width_height_c, Sps};
use serde::{Deserialize, Serialize};

/// Level 6.3 limits (H.266 Table A.1): `MaxTileCols`, `MaxTilesPerAu`, `MaxSlicesPerAu`.
pub const MAX_TILE_COLUMNS: u32 = 30;
pub const MAX_TILES_PER_AU: u32 = 990;
pub const MAX_SLICES_PER_AU: u32 = 1000;

fn invalid(msg: String) -> VvcError {
    VvcError::InvalidData(msg)
}

/// A rectangle of CTBs, `x0..x1` by `y0..y1` in CTB units: one `AddCtbsToSlice()` call (6.5.1).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CtbRect {
    pub x0: u32,
    pub x1: u32,
    pub y0: u32,
    pub y1: u32,
}

impl CtbRect {
    fn len(&self) -> u32 {
        (self.x1 - self.x0) * (self.y1 - self.y0)
    }
}

/// Tile columns and rows of a picture (6.5.1 `ColWidthVal`, `RowHeightVal`, `tileColBd`,
/// `tileRowBd`), in CTBs.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TileLayout {
    pub pic_width_in_ctbs: u32,
    pub pic_height_in_ctbs: u32,
    pub col_width_val: Vec<u32>,
    pub row_height_val: Vec<u32>,
    pub col_bd: Vec<u32>,
    pub row_bd: Vec<u32>,
}

impl TileLayout {
    fn new(
        pic_width_in_ctbs: u32,
        pic_height_in_ctbs: u32,
        cols: Vec<u32>,
        rows: Vec<u32>,
    ) -> Self {
        let bd = |v: &[u32]| {
            let mut out = vec![0];
            for w in v {
                out.push(out.last().unwrap() + w);
            }
            out
        };
        Self {
            pic_width_in_ctbs,
            pic_height_in_ctbs,
            col_bd: bd(&cols),
            row_bd: bd(&rows),
            col_width_val: cols,
            row_height_val: rows,
        }
    }

    pub fn num_tile_columns(&self) -> u32 {
        self.col_width_val.len() as u32
    }

    pub fn num_tile_rows(&self) -> u32 {
        self.row_height_val.len() as u32
    }

    pub fn num_tiles_in_pic(&self) -> u32 {
        self.num_tile_columns() * self.num_tile_rows()
    }

    /// The CTBs of tile `tile_idx` (tile raster order).
    pub fn tile_rect(&self, tile_idx: u32) -> CtbRect {
        let (x, y) = (
            (tile_idx % self.num_tile_columns()) as usize,
            (tile_idx / self.num_tile_columns()) as usize,
        );
        CtbRect {
            x0: self.col_bd[x],
            x1: self.col_bd[x + 1],
            y0: self.row_bd[y],
            y1: self.row_bd[y + 1],
        }
    }

    /// Index of the tile column (row) containing CTB column `x` (row `y`).
    pub fn tile_col_of(&self, x: u32) -> usize {
        self.col_bd.partition_point(|b| *b <= x) - 1
    }

    pub fn tile_row_of(&self, y: u32) -> usize {
        self.row_bd.partition_point(|b| *b <= y) - 1
    }
}

/// Explicit (6.5.1, eq. 14/15) column widths or row heights: the signalled sizes, then the
/// last one repeated, then the remainder.
fn tile_sizes(name: &str, minus1: &[u32], total: u32, max_count: u32) -> Result<Vec<u32>> {
    let mut out = Vec::new();
    let mut remaining = total;
    for (i, w) in minus1.iter().enumerate() {
        let w = w + 1;
        if w > remaining {
            return Err(invalid(format!(
                "{name}[{i}] makes the tiles larger than the picture ({total} CTBs)"
            )));
        }
        out.push(w);
        remaining -= w;
    }
    let uniform = minus1.last().map_or(total, |w| w + 1);
    while remaining >= uniform {
        out.push(uniform);
        remaining -= uniform;
    }
    if remaining > 0 {
        out.push(remaining);
    }
    if out.len() as u32 > max_count {
        return Err(invalid(format!(
            "{} {name} tiles, more than {max_count}",
            out.len()
        )));
    }
    Ok(out)
}

/// One rectangular slice of the PPS (6.5.1): its CTBs as rectangles in decoding order.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RectSlice {
    /// `SliceTopLeftTileIdx`.
    pub top_left_tile_idx: u32,
    pub rects: Vec<CtbRect>,
}

impl RectSlice {
    /// First CTB (x, y).
    pub fn top_left(&self) -> (u32, u32) {
        self.rects.first().map_or((0, 0), |r| (r.x0, r.y0))
    }
}

/// A slice of a picture with the SPS applied: its CTBs and subpicture (7.4.3.5
/// `SubpicIdxForSlice`, `SubpicLevelSliceIdx`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SliceLayout {
    pub rects: Vec<CtbRect>,
    pub subpic_idx: usize,
    pub subpic_level_slice_idx: u32,
}

/// VVC Picture Parameter Set.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Pps {
    pub pps_pic_parameter_set_id: u8,
    pub pps_seq_parameter_set_id: u8,
    pub pps_mixed_nalu_types_in_pic_flag: bool,
    pub pps_pic_width_in_luma_samples: u32,
    pub pps_pic_height_in_luma_samples: u32,
    pub pps_conformance_window_flag: bool,
    pub pps_conf_win_left_offset: u32,
    pub pps_conf_win_right_offset: u32,
    pub pps_conf_win_top_offset: u32,
    pub pps_conf_win_bottom_offset: u32,
    pub pps_scaling_window_explicit_signalling_flag: bool,
    pub pps_scaling_win_left_offset: i32,
    pub pps_scaling_win_right_offset: i32,
    pub pps_scaling_win_top_offset: i32,
    pub pps_scaling_win_bottom_offset: i32,
    pub pps_output_flag_present_flag: bool,
    pub pps_no_pic_partition_flag: bool,
    pub pps_subpic_id_mapping_present_flag: bool,
    pub pps_num_subpics_minus1: u16,
    pub pps_subpic_id_len_minus1: u8,
    pub pps_subpic_id: Vec<u32>,
    /// Signalled when the picture is partitioned; else inferred from the SPS (`None` here).
    pub pps_log2_ctu_size_minus5: Option<u8>,
    pub pps_num_exp_tile_columns_minus1: u32,
    pub pps_num_exp_tile_rows_minus1: u32,
    pub pps_tile_column_width_minus1: Vec<u32>,
    pub pps_tile_row_height_minus1: Vec<u32>,
    pub pps_loop_filter_across_tiles_enabled_flag: bool,
    pub pps_rect_slice_flag: bool,
    pub pps_single_slice_per_subpic_flag: bool,
    pub pps_num_slices_in_pic_minus1: u32,
    pub pps_tile_idx_delta_present_flag: bool,
    /// Per slice index (0 for the slices of a tile split into several slices).
    pub pps_slice_width_in_tiles_minus1: Vec<u32>,
    pub pps_slice_height_in_tiles_minus1: Vec<u32>,
    pub pps_num_exp_slices_in_tile: Vec<u32>,
    pub pps_exp_slice_height_in_ctus_minus1: Vec<Vec<u32>>,
    pub pps_tile_idx_delta_val: Vec<i32>,
    pub pps_loop_filter_across_slices_enabled_flag: bool,
    pub pps_cabac_init_present_flag: bool,
    pub pps_num_ref_idx_default_active_minus1: [u8; 2],
    pub pps_rpl1_idx_present_flag: bool,
    pub pps_weighted_pred_flag: bool,
    pub pps_weighted_bipred_flag: bool,
    pub pps_ref_wraparound_enabled_flag: bool,
    pub pps_pic_width_minus_wraparound_offset: u32,
    pub pps_init_qp_minus26: i8,
    pub pps_cu_qp_delta_enabled_flag: bool,
    pub pps_chroma_tool_offsets_present_flag: bool,
    pub pps_cb_qp_offset: i8,
    pub pps_cr_qp_offset: i8,
    pub pps_joint_cbcr_qp_offset_present_flag: bool,
    pub pps_joint_cbcr_qp_offset_value: i8,
    pub pps_slice_chroma_qp_offsets_present_flag: bool,
    pub pps_cu_chroma_qp_offset_list_enabled_flag: bool,
    pub pps_chroma_qp_offset_list_len_minus1: u8,
    pub pps_cb_qp_offset_list: Vec<i8>,
    pub pps_cr_qp_offset_list: Vec<i8>,
    pub pps_joint_cbcr_qp_offset_list: Vec<i8>,
    pub pps_deblocking_filter_control_present_flag: bool,
    pub pps_deblocking_filter_override_enabled_flag: bool,
    pub pps_deblocking_filter_disabled_flag: bool,
    pub pps_dbf_info_in_ph_flag: bool,
    pub pps_luma_beta_offset_div2: i8,
    pub pps_luma_tc_offset_div2: i8,
    pub pps_cb_beta_offset_div2: i8,
    pub pps_cb_tc_offset_div2: i8,
    pub pps_cr_beta_offset_div2: i8,
    pub pps_cr_tc_offset_div2: i8,
    pub pps_rpl_info_in_ph_flag: bool,
    pub pps_sao_info_in_ph_flag: bool,
    pub pps_alf_info_in_ph_flag: bool,
    pub pps_wp_info_in_ph_flag: bool,
    pub pps_qp_delta_info_in_ph_flag: bool,
    pub pps_picture_header_extension_present_flag: bool,
    pub pps_slice_header_extension_present_flag: bool,
    pub pps_extension_flag: bool,
    /// Tiles of a partitioned picture (`None` with `pps_no_pic_partition_flag`: one tile,
    /// whose size needs the SPS CTB size, see [`Pps::tile_layout`]).
    pub tiles: Option<TileLayout>,
    /// Rectangular slices when `pps_rect_slice_flag` and not one slice per subpicture.
    pub rect_slices: Vec<RectSlice>,
}

impl Default for Pps {
    fn default() -> Self {
        Self {
            pps_pic_parameter_set_id: 0,
            pps_seq_parameter_set_id: 0,
            pps_mixed_nalu_types_in_pic_flag: false,
            pps_pic_width_in_luma_samples: 0,
            pps_pic_height_in_luma_samples: 0,
            pps_conformance_window_flag: false,
            pps_conf_win_left_offset: 0,
            pps_conf_win_right_offset: 0,
            pps_conf_win_top_offset: 0,
            pps_conf_win_bottom_offset: 0,
            pps_scaling_window_explicit_signalling_flag: false,
            pps_scaling_win_left_offset: 0,
            pps_scaling_win_right_offset: 0,
            pps_scaling_win_top_offset: 0,
            pps_scaling_win_bottom_offset: 0,
            pps_output_flag_present_flag: false,
            pps_no_pic_partition_flag: true,
            pps_subpic_id_mapping_present_flag: false,
            pps_num_subpics_minus1: 0,
            pps_subpic_id_len_minus1: 0,
            pps_subpic_id: Vec::new(),
            pps_log2_ctu_size_minus5: None,
            pps_num_exp_tile_columns_minus1: 0,
            pps_num_exp_tile_rows_minus1: 0,
            pps_tile_column_width_minus1: Vec::new(),
            pps_tile_row_height_minus1: Vec::new(),
            pps_loop_filter_across_tiles_enabled_flag: false,
            pps_rect_slice_flag: true,
            pps_single_slice_per_subpic_flag: true,
            pps_num_slices_in_pic_minus1: 0,
            pps_tile_idx_delta_present_flag: false,
            pps_slice_width_in_tiles_minus1: Vec::new(),
            pps_slice_height_in_tiles_minus1: Vec::new(),
            pps_num_exp_slices_in_tile: Vec::new(),
            pps_exp_slice_height_in_ctus_minus1: Vec::new(),
            pps_tile_idx_delta_val: Vec::new(),
            pps_loop_filter_across_slices_enabled_flag: false,
            pps_cabac_init_present_flag: false,
            pps_num_ref_idx_default_active_minus1: [0, 0],
            pps_rpl1_idx_present_flag: false,
            pps_weighted_pred_flag: false,
            pps_weighted_bipred_flag: false,
            pps_ref_wraparound_enabled_flag: false,
            pps_pic_width_minus_wraparound_offset: 0,
            pps_init_qp_minus26: 0,
            pps_cu_qp_delta_enabled_flag: false,
            pps_chroma_tool_offsets_present_flag: false,
            pps_cb_qp_offset: 0,
            pps_cr_qp_offset: 0,
            pps_joint_cbcr_qp_offset_present_flag: false,
            pps_joint_cbcr_qp_offset_value: 0,
            pps_slice_chroma_qp_offsets_present_flag: false,
            pps_cu_chroma_qp_offset_list_enabled_flag: false,
            pps_chroma_qp_offset_list_len_minus1: 0,
            pps_cb_qp_offset_list: Vec::new(),
            pps_cr_qp_offset_list: Vec::new(),
            pps_joint_cbcr_qp_offset_list: Vec::new(),
            pps_deblocking_filter_control_present_flag: false,
            pps_deblocking_filter_override_enabled_flag: false,
            pps_deblocking_filter_disabled_flag: false,
            pps_dbf_info_in_ph_flag: false,
            pps_luma_beta_offset_div2: 0,
            pps_luma_tc_offset_div2: 0,
            pps_cb_beta_offset_div2: 0,
            pps_cb_tc_offset_div2: 0,
            pps_cr_beta_offset_div2: 0,
            pps_cr_tc_offset_div2: 0,
            pps_rpl_info_in_ph_flag: false,
            pps_sao_info_in_ph_flag: false,
            pps_alf_info_in_ph_flag: false,
            pps_wp_info_in_ph_flag: false,
            pps_qp_delta_info_in_ph_flag: false,
            pps_picture_header_extension_present_flag: false,
            pps_slice_header_extension_present_flag: false,
            pps_extension_flag: false,
            tiles: None,
            rect_slices: Vec::new(),
        }
    }
}

impl Pps {
    /// `26 + pps_init_qp_minus26`.
    pub fn init_qp(&self) -> i8 {
        26 + self.pps_init_qp_minus26
    }

    /// The tile layout; a PPS without partitioning is one tile of the SPS CTB size.
    pub fn tile_layout(&self, sps: &Sps) -> TileLayout {
        if let Some(t) = &self.tiles {
            return t.clone();
        }
        let ctb = sps.ctu_size();
        let (w, h) = (
            self.pps_pic_width_in_luma_samples.div_ceil(ctb),
            self.pps_pic_height_in_luma_samples.div_ceil(ctb),
        );
        TileLayout::new(w, h, vec![w], vec![h])
    }

    /// 7.4.3.5 requirements between this PPS and the SPS it refers to.
    pub fn check_with_sps(&self, sps: &Sps) -> Result<()> {
        if sps.sps_seq_parameter_set_id != self.pps_seq_parameter_set_id {
            return Err(invalid(format!(
                "PPS {} refers to SPS {}, given SPS {}",
                self.pps_pic_parameter_set_id,
                self.pps_seq_parameter_set_id,
                sps.sps_seq_parameter_set_id
            )));
        }
        self.check_pic_size_with_sps(sps)?;
        self.check_scaling_window_with_sps(sps)?;
        if let Some(l) = self.pps_log2_ctu_size_minus5 {
            if l != sps.sps_log2_ctu_size_minus5 {
                return Err(invalid(format!(
                    "pps_log2_ctu_size_minus5 {l} differs from sps_log2_ctu_size_minus5 {}",
                    sps.sps_log2_ctu_size_minus5
                )));
            }
        }
        self.check_subpics_with_sps(sps)?;
        if self.pps_ref_wraparound_enabled_flag {
            let w = self.pps_pic_width_in_luma_samples;
            let min_cb = sps.min_cb_size();
            // 7.4.3.5: CtbSizeY / MinCbSizeY + 1 <= pps_pic_width / MinCbSizeY - 1.
            if !sps.sps_ref_wraparound_enabled_flag || sps.ctu_size() / min_cb + 1 > w / min_cb - 1
            {
                return Err(invalid(
                    "pps_ref_wraparound_enabled_flag is 1 where wraparound is not allowed"
                        .to_string(),
                ));
            }
            check_range(
                "pps_pic_width_minus_wraparound_offset",
                self.pps_pic_width_minus_wraparound_offset.into(),
                0,
                i64::from(w / min_cb) - i64::from(sps.ctu_size() / min_cb) - 2,
            )?;
        }
        check_range(
            "pps_init_qp_minus26",
            self.pps_init_qp_minus26.into(),
            -26 - i64::from(sps.qp_bd_offset()),
            37,
        )?;
        self.slices(sps).map(|_| ())
    }

    /// 7.4.3.5: the picture size against the SPS maximum and `MinCbSizeY`, and the
    /// conformance window.
    fn check_pic_size_with_sps(&self, sps: &Sps) -> Result<()> {
        let (w, h) = (
            self.pps_pic_width_in_luma_samples,
            self.pps_pic_height_in_luma_samples,
        );
        let (max_w, max_h) = (
            sps.sps_pic_width_max_in_luma_samples,
            sps.sps_pic_height_max_in_luma_samples,
        );
        check_range("pps_pic_width_in_luma_samples", w.into(), 1, max_w.into())?;
        check_range("pps_pic_height_in_luma_samples", h.into(), 1, max_h.into())?;
        let unit = 8u32.max(sps.min_cb_size());
        if w % unit != 0 || h % unit != 0 {
            return Err(invalid(format!(
                "pps_pic_width/height_in_luma_samples {w}x{h} not a multiple of {unit}"
            )));
        }
        let full = w == max_w && h == max_h;
        if !sps.sps_res_change_in_clvs_allowed_flag && !full {
            return Err(invalid(format!(
                "pps_pic_width/height_in_luma_samples {w}x{h} differs from the SPS {max_w}x{max_h} \
                 without sps_res_change_in_clvs_allowed_flag"
            )));
        }
        if sps.sps_subpic_info_present_flag && !full {
            return Err(invalid(
                "pps_pic_width/height_in_luma_samples below the SPS maximum with subpictures"
                    .to_string(),
            ));
        }
        if full && self.pps_conformance_window_flag {
            return Err(invalid(
                "pps_conformance_window_flag is 1 with the SPS maximum picture size".to_string(),
            ));
        }
        let (sw, sh) = sub_width_height_c(sps.sps_chroma_format_idc);
        let (sw, sh) = (u64::from(sw), u64::from(sh));
        if sw
            * (u64::from(self.pps_conf_win_left_offset) + u64::from(self.pps_conf_win_right_offset))
            >= u64::from(w)
            || sh
                * (u64::from(self.pps_conf_win_top_offset)
                    + u64::from(self.pps_conf_win_bottom_offset))
                >= u64::from(h)
        {
            return Err(invalid(format!(
                "PPS conformance window ({}, {}, {}, {}) leaves no picture",
                self.pps_conf_win_left_offset,
                self.pps_conf_win_right_offset,
                self.pps_conf_win_top_offset,
                self.pps_conf_win_bottom_offset
            )));
        }
        Ok(())
    }

    /// 7.4.3.5: an explicit scaling window needs `sps_ref_pic_resampling_enabled_flag` and
    /// offsets within the picture.
    fn check_scaling_window_with_sps(&self, sps: &Sps) -> Result<()> {
        if self.pps_scaling_window_explicit_signalling_flag {
            if !sps.sps_ref_pic_resampling_enabled_flag {
                return Err(invalid(
                    "pps_scaling_window_explicit_signalling_flag is 1 without \
                     sps_ref_pic_resampling_enabled_flag"
                        .to_string(),
                ));
            }
            let (sw, sh) = sub_width_height_c(sps.sps_chroma_format_idc);
            let (sw, sh) = (i64::from(sw), i64::from(sh));
            let (w, h) = (
                i64::from(self.pps_pic_width_in_luma_samples),
                i64::from(self.pps_pic_height_in_luma_samples),
            );
            let horiz = i64::from(self.pps_scaling_win_left_offset)
                + i64::from(self.pps_scaling_win_right_offset);
            let vert = i64::from(self.pps_scaling_win_top_offset)
                + i64::from(self.pps_scaling_win_bottom_offset);
            // 7.4.3.5: -15 * size < SubWidthC * (left + right) < size.
            if sw * horiz >= w || sw * horiz <= -15 * w || sh * vert >= h || sh * vert <= -15 * h {
                return Err(invalid(format!(
                    "pps_scaling_win offsets ({}, {}, {}, {}) out of range",
                    self.pps_scaling_win_left_offset,
                    self.pps_scaling_win_right_offset,
                    self.pps_scaling_win_top_offset,
                    self.pps_scaling_win_bottom_offset
                )));
            }
        }
        Ok(())
    }

    /// 7.4.3.5: the subpicture id mapping signalled in the PPS where the SPS leaves it to the
    /// PPS, unique `SubpicIdVal`, and one subpicture without picture partitioning.
    fn check_subpics_with_sps(&self, sps: &Sps) -> Result<()> {
        if self.pps_subpic_id_mapping_present_flag {
            if !sps.sps_subpic_id_mapping_explicitly_signalled_flag
                || sps.sps_subpic_id_mapping_present_flag
            {
                return Err(invalid(
                    "pps_subpic_id_mapping_present_flag is 1 but the SPS does not leave the \
                     mapping to the PPS"
                        .to_string(),
                ));
            }
            if self.pps_num_subpics_minus1 != sps.sps_num_subpics_minus1 {
                return Err(invalid(format!(
                    "pps_num_subpics_minus1 {} differs from sps_num_subpics_minus1 {}",
                    self.pps_num_subpics_minus1, sps.sps_num_subpics_minus1
                )));
            }
            if self.pps_subpic_id_len_minus1 != sps.sps_subpic_id_len_minus1 {
                return Err(invalid(format!(
                    "pps_subpic_id_len_minus1 {} differs from sps_subpic_id_len_minus1 {}",
                    self.pps_subpic_id_len_minus1, sps.sps_subpic_id_len_minus1
                )));
            }
        } else if sps.sps_subpic_id_mapping_explicitly_signalled_flag
            && !sps.sps_subpic_id_mapping_present_flag
        {
            return Err(invalid(
                "the SPS leaves the subpicture id mapping to the PPS but \
                 pps_subpic_id_mapping_present_flag is 0"
                    .to_string(),
            ));
        }
        let ids = self.subpic_id_val(sps);
        for (i, id) in ids.iter().enumerate() {
            if ids[..i].contains(id) {
                return Err(invalid(format!("SubpicIdVal {id} is not unique")));
            }
        }
        if self.pps_no_pic_partition_flag && sps.sps_num_subpics_minus1 > 0 {
            return Err(invalid(
                "pps_no_pic_partition_flag is 1 with more than one subpicture".to_string(),
            ));
        }
        Ok(())
    }

    /// `SubpicIdVal[i]` (7.4.3.5).
    pub fn subpic_id_val(&self, sps: &Sps) -> Vec<u32> {
        (0..=usize::from(sps.sps_num_subpics_minus1))
            .map(|i| {
                if !sps.sps_subpic_id_mapping_explicitly_signalled_flag {
                    i as u32
                } else if self.pps_subpic_id_mapping_present_flag {
                    self.pps_subpic_id.get(i).copied().unwrap_or(i as u32)
                } else {
                    sps.sps_subpic_id.get(i).copied().unwrap_or(i as u32)
                }
            })
            .collect()
    }

    /// The rectangular slices of a picture (6.5.1 `CtbAddrInSlice`, 7.4.3.5
    /// `SubpicIdxForSlice`/`SubpicLevelSliceIdx`), checked to cover every CTB once and to keep
    /// each slice inside one subpicture. Empty for raster-scan slices, which the slice header
    /// defines.
    pub fn slices(&self, sps: &Sps) -> Result<Vec<SliceLayout>> {
        if !self.pps_rect_slice_flag {
            return Ok(Vec::new());
        }
        let tiles = self.tile_layout(sps);
        let rects: Vec<Vec<CtbRect>> = if self.pps_single_slice_per_subpic_flag {
            (0..=usize::from(sps.sps_num_subpics_minus1))
                .map(|i| subpic_slice_rects(&tiles, sps, i))
                .collect()
        } else {
            self.rect_slices.iter().map(|s| s.rects.clone()).collect()
        };
        let (w, h) = (tiles.pic_width_in_ctbs, tiles.pic_height_in_ctbs);
        let mut seen = vec![false; (w * h) as usize];
        let mut num_in_subpic = vec![0u32; usize::from(sps.sps_num_subpics_minus1) + 1];
        let mut out = Vec::with_capacity(rects.len());
        for (j, rs) in rects.into_iter().enumerate() {
            for r in &rs {
                if r.x1 > w || r.y1 > h {
                    return Err(invalid(format!("slice {j} reaches outside the picture")));
                }
                for y in r.y0..r.y1 {
                    for x in r.x0..r.x1 {
                        let k = (y * w + x) as usize;
                        if seen[k] {
                            return Err(invalid(format!(
                                "slice {j} overlaps an earlier slice at CTB ({x}, {y})"
                            )));
                        }
                        seen[k] = true;
                    }
                }
            }
            let (x, y) = rs.first().map_or((0, 0), |r| (r.x0, r.y0));
            let Some(subpic_idx) = (0..num_in_subpic.len()).find(|&i| {
                let s = sps.subpic(i);
                x >= s.ctu_top_left_x
                    && x <= s.ctu_top_left_x + s.width_minus1
                    && y >= s.ctu_top_left_y
                    && y <= s.ctu_top_left_y + s.height_minus1
            }) else {
                return Err(invalid(format!("slice {j} starts in no subpicture")));
            };
            let s = sps.subpic(subpic_idx);
            if rs.iter().any(|r| {
                r.x0 < s.ctu_top_left_x
                    || r.x1 > s.ctu_top_left_x + s.width_minus1 + 1
                    || r.y0 < s.ctu_top_left_y
                    || r.y1 > s.ctu_top_left_y + s.height_minus1 + 1
            }) {
                return Err(invalid(format!(
                    "slice {j} is not inside subpicture {subpic_idx}"
                )));
            }
            out.push(SliceLayout {
                rects: rs,
                subpic_idx,
                subpic_level_slice_idx: num_in_subpic[subpic_idx],
            });
            num_in_subpic[subpic_idx] += 1;
        }
        if let Some(k) = seen.iter().position(|s| !s) {
            return Err(invalid(format!(
                "CTB ({}, {}) is in no slice",
                k as u32 % w,
                k as u32 / w
            )));
        }
        Ok(out)
    }
}

/// The CTBs of subpicture `i` as one slice (6.5.1, `pps_single_slice_per_subpic_flag`): the
/// whole tiles whose top-left CTB is in it, or its CTB rows when it is shorter than its tile.
fn subpic_slice_rects(tiles: &TileLayout, sps: &Sps, i: usize) -> Vec<CtbRect> {
    let s = sps.subpic(i);
    let (x0, y0) = (s.ctu_top_left_x, s.ctu_top_left_y);
    let (x1, y1) = (x0 + s.width_minus1 + 1, y0 + s.height_minus1 + 1);
    let row = tiles.tile_row_of(y0.min(tiles.pic_height_in_ctbs.saturating_sub(1)));
    if s.height_minus1 + 1 < tiles.row_height_val[row] {
        return vec![CtbRect { x0, x1, y0, y1 }];
    }
    let mut out = Vec::new();
    for j in 0..tiles.num_tile_rows() as usize {
        for k in 0..tiles.num_tile_columns() as usize {
            let (tx, ty) = (tiles.col_bd[k], tiles.row_bd[j]);
            if tx >= x0 && tx < x1 && ty >= y0 && ty < y1 {
                out.push(CtbRect {
                    x0: tx,
                    x1: tiles.col_bd[k + 1],
                    y0: ty,
                    y1: tiles.row_bd[j + 1],
                });
            }
        }
    }
    out
}

/// Parse a PPS RBSP (the NAL unit payload after the 2-byte header) to its
/// `rbsp_trailing_bits()`.
pub fn parse_pps(data: &[u8]) -> Result<Pps> {
    let mut r = BitReader::new(data);
    let mut p = Pps {
        pps_pic_parameter_set_id: r.read_bits(6)? as u8,
        pps_seq_parameter_set_id: r.read_bits(4)? as u8,
        pps_mixed_nalu_types_in_pic_flag: r.read_bit()?,
        ..Pps::default()
    };
    // 7.4.3.5: at most the level 6.3 bound of the SPS maximum (checked against the SPS later).
    let w = r.read_ue_in(
        "pps_pic_width_in_luma_samples",
        1,
        crate::sps::MAX_PIC_DIMENSION,
    )?;
    let h = r.read_ue_in(
        "pps_pic_height_in_luma_samples",
        1,
        crate::sps::MAX_PIC_DIMENSION,
    )?;
    p.pps_pic_width_in_luma_samples = w;
    p.pps_pic_height_in_luma_samples = h;
    p.pps_conformance_window_flag = r.read_bit()?;
    if p.pps_conformance_window_flag {
        p.pps_conf_win_left_offset = r.read_ue_in("pps_conf_win_left_offset", 0, w)?;
        p.pps_conf_win_right_offset = r.read_ue_in("pps_conf_win_right_offset", 0, w)?;
        p.pps_conf_win_top_offset = r.read_ue_in("pps_conf_win_top_offset", 0, h)?;
        p.pps_conf_win_bottom_offset = r.read_ue_in("pps_conf_win_bottom_offset", 0, h)?;
    }
    p.pps_scaling_window_explicit_signalling_flag = r.read_bit()?;
    if p.pps_scaling_window_explicit_signalling_flag {
        // Bounds with SubWidthC = SubHeightC = 1, the loosest; check_with_sps applies the SPS.
        let (wi, hi) = (w as i32, h as i32);
        p.pps_scaling_win_left_offset =
            r.read_se_in("pps_scaling_win_left_offset", -15 * wi, wi)?;
        p.pps_scaling_win_right_offset =
            r.read_se_in("pps_scaling_win_right_offset", -15 * wi, wi)?;
        p.pps_scaling_win_top_offset = r.read_se_in("pps_scaling_win_top_offset", -15 * hi, hi)?;
        p.pps_scaling_win_bottom_offset =
            r.read_se_in("pps_scaling_win_bottom_offset", -15 * hi, hi)?;
    } else {
        // 7.4.3.5: inferred equal to the conformance window offsets.
        p.pps_scaling_win_left_offset = p.pps_conf_win_left_offset as i32;
        p.pps_scaling_win_right_offset = p.pps_conf_win_right_offset as i32;
        p.pps_scaling_win_top_offset = p.pps_conf_win_top_offset as i32;
        p.pps_scaling_win_bottom_offset = p.pps_conf_win_bottom_offset as i32;
    }
    p.pps_output_flag_present_flag = r.read_bit()?;
    p.pps_no_pic_partition_flag = r.read_bit()?;
    p.pps_subpic_id_mapping_present_flag = r.read_bit()?;
    if p.pps_subpic_id_mapping_present_flag {
        if !p.pps_no_pic_partition_flag {
            // 7.4.3.5: equal to sps_num_subpics_minus1, bounded like it (MaxSlicesPerAu).
            p.pps_num_subpics_minus1 =
                r.read_ue_in("pps_num_subpics_minus1", 0, MAX_SLICES_PER_AU - 1)? as u16;
        }
        p.pps_subpic_id_len_minus1 = r.read_ue_in("pps_subpic_id_len_minus1", 0, 15)? as u8;
        if (1u64 << (p.pps_subpic_id_len_minus1 + 1)) < u64::from(p.pps_num_subpics_minus1) + 1 {
            return Err(invalid(format!(
                "pps_subpic_id_len_minus1 {} too short for {} subpictures",
                p.pps_subpic_id_len_minus1,
                p.pps_num_subpics_minus1 + 1
            )));
        }
        for _ in 0..=p.pps_num_subpics_minus1 {
            p.pps_subpic_id
                .push(r.read_bits(p.pps_subpic_id_len_minus1 + 1)?);
        }
    }
    if !p.pps_no_pic_partition_flag {
        parse_partitioning(&mut r, &mut p)?;
    }
    p.pps_cabac_init_present_flag = r.read_bit()?;
    for v in &mut p.pps_num_ref_idx_default_active_minus1 {
        *v = r.read_ue_in("pps_num_ref_idx_default_active_minus1", 0, 14)? as u8;
    }
    p.pps_rpl1_idx_present_flag = r.read_bit()?;
    p.pps_weighted_pred_flag = r.read_bit()?;
    p.pps_weighted_bipred_flag = r.read_bit()?;
    p.pps_ref_wraparound_enabled_flag = r.read_bit()?;
    if p.pps_ref_wraparound_enabled_flag {
        // Upper bound needs MinCbSizeY and CtbSizeY: check_with_sps.
        p.pps_pic_width_minus_wraparound_offset = r.read_ue()?;
    }
    // -(26 + QpBdOffset) with the largest QpBdOffset (16-bit: 48); check_with_sps narrows it.
    p.pps_init_qp_minus26 = r.read_se_in("pps_init_qp_minus26", -(26 + 48), 37)? as i8;
    p.pps_cu_qp_delta_enabled_flag = r.read_bit()?;
    p.pps_chroma_tool_offsets_present_flag = r.read_bit()?;
    if p.pps_chroma_tool_offsets_present_flag {
        p.pps_cb_qp_offset = r.read_se_in("pps_cb_qp_offset", -12, 12)? as i8;
        p.pps_cr_qp_offset = r.read_se_in("pps_cr_qp_offset", -12, 12)? as i8;
        p.pps_joint_cbcr_qp_offset_present_flag = r.read_bit()?;
        if p.pps_joint_cbcr_qp_offset_present_flag {
            p.pps_joint_cbcr_qp_offset_value =
                r.read_se_in("pps_joint_cbcr_qp_offset_value", -12, 12)? as i8;
        }
        p.pps_slice_chroma_qp_offsets_present_flag = r.read_bit()?;
        p.pps_cu_chroma_qp_offset_list_enabled_flag = r.read_bit()?;
        if p.pps_cu_chroma_qp_offset_list_enabled_flag {
            p.pps_chroma_qp_offset_list_len_minus1 =
                r.read_ue_in("pps_chroma_qp_offset_list_len_minus1", 0, 5)? as u8;
            for _ in 0..=p.pps_chroma_qp_offset_list_len_minus1 {
                p.pps_cb_qp_offset_list
                    .push(r.read_se_in("pps_cb_qp_offset_list", -12, 12)? as i8);
                p.pps_cr_qp_offset_list
                    .push(r.read_se_in("pps_cr_qp_offset_list", -12, 12)? as i8);
                p.pps_joint_cbcr_qp_offset_list
                    .push(if p.pps_joint_cbcr_qp_offset_present_flag {
                        r.read_se_in("pps_joint_cbcr_qp_offset_list", -12, 12)? as i8
                    } else {
                        0
                    });
            }
        }
    }
    p.pps_deblocking_filter_control_present_flag = r.read_bit()?;
    if p.pps_deblocking_filter_control_present_flag {
        p.pps_deblocking_filter_override_enabled_flag = r.read_bit()?;
        p.pps_deblocking_filter_disabled_flag = r.read_bit()?;
        if !p.pps_no_pic_partition_flag && p.pps_deblocking_filter_override_enabled_flag {
            p.pps_dbf_info_in_ph_flag = r.read_bit()?;
        }
        if !p.pps_deblocking_filter_disabled_flag {
            p.pps_luma_beta_offset_div2 = r.read_se_in("pps_luma_beta_offset_div2", -12, 12)? as i8;
            p.pps_luma_tc_offset_div2 = r.read_se_in("pps_luma_tc_offset_div2", -12, 12)? as i8;
            if p.pps_chroma_tool_offsets_present_flag {
                p.pps_cb_beta_offset_div2 = r.read_se_in("pps_cb_beta_offset_div2", -12, 12)? as i8;
                p.pps_cb_tc_offset_div2 = r.read_se_in("pps_cb_tc_offset_div2", -12, 12)? as i8;
                p.pps_cr_beta_offset_div2 = r.read_se_in("pps_cr_beta_offset_div2", -12, 12)? as i8;
                p.pps_cr_tc_offset_div2 = r.read_se_in("pps_cr_tc_offset_div2", -12, 12)? as i8;
            } else {
                p.pps_cb_beta_offset_div2 = p.pps_luma_beta_offset_div2;
                p.pps_cb_tc_offset_div2 = p.pps_luma_tc_offset_div2;
                p.pps_cr_beta_offset_div2 = p.pps_luma_beta_offset_div2;
                p.pps_cr_tc_offset_div2 = p.pps_luma_tc_offset_div2;
            }
        }
    }
    if !p.pps_no_pic_partition_flag {
        p.pps_rpl_info_in_ph_flag = r.read_bit()?;
        p.pps_sao_info_in_ph_flag = r.read_bit()?;
        p.pps_alf_info_in_ph_flag = r.read_bit()?;
        if (p.pps_weighted_pred_flag || p.pps_weighted_bipred_flag) && p.pps_rpl_info_in_ph_flag {
            p.pps_wp_info_in_ph_flag = r.read_bit()?;
        }
        p.pps_qp_delta_info_in_ph_flag = r.read_bit()?;
    }
    p.pps_picture_header_extension_present_flag = r.read_bit()?;
    p.pps_slice_header_extension_present_flag = r.read_bit()?;
    p.pps_extension_flag = r.read_bit()?;
    if p.pps_extension_flag {
        // pps_extension_data_flag: reserved, skipped up to the rbsp_trailing_bits().
        while r.more_rbsp_data_in(data) {
            r.read_bit()?;
        }
    }
    r.expect_rbsp_trailing_bits(data, "PPS")?;
    Ok(p)
}

/// Tiles and slices (7.3.2.5 from `pps_log2_ctu_size_minus5` to
/// `pps_loop_filter_across_slices_enabled_flag`), with the 6.5.1 layout.
fn parse_partitioning(r: &mut BitReader, p: &mut Pps) -> Result<()> {
    let log2_ctu = r.read_u_in("pps_log2_ctu_size_minus5", 2, 0, 2)? as u8;
    p.pps_log2_ctu_size_minus5 = Some(log2_ctu);
    let ctb_log2 = u32::from(log2_ctu) + 5;
    let pw = p.pps_pic_width_in_luma_samples.div_ceil(1 << ctb_log2);
    let ph = p.pps_pic_height_in_luma_samples.div_ceil(1 << ctb_log2);
    p.pps_num_exp_tile_columns_minus1 =
        r.read_ue_in("pps_num_exp_tile_columns_minus1", 0, pw - 1)?;
    p.pps_num_exp_tile_rows_minus1 = r.read_ue_in("pps_num_exp_tile_rows_minus1", 0, ph - 1)?;
    for _ in 0..=p.pps_num_exp_tile_columns_minus1 {
        p.pps_tile_column_width_minus1.push(r.read_ue_in(
            "pps_tile_column_width_minus1",
            0,
            pw - 1,
        )?);
    }
    for _ in 0..=p.pps_num_exp_tile_rows_minus1 {
        p.pps_tile_row_height_minus1
            .push(r.read_ue_in("pps_tile_row_height_minus1", 0, ph - 1)?);
    }
    let cols = tile_sizes(
        "pps_tile_column_width_minus1",
        &p.pps_tile_column_width_minus1,
        pw,
        MAX_TILE_COLUMNS,
    )?;
    let rows = tile_sizes(
        "pps_tile_row_height_minus1",
        &p.pps_tile_row_height_minus1,
        ph,
        MAX_TILES_PER_AU,
    )?;
    let tiles = TileLayout::new(pw, ph, cols, rows);
    let num_tiles = tiles.num_tiles_in_pic();
    if num_tiles > MAX_TILES_PER_AU {
        return Err(invalid(format!(
            "NumTilesInPic {num_tiles} exceeds {MAX_TILES_PER_AU}"
        )));
    }
    if num_tiles > 1 {
        p.pps_loop_filter_across_tiles_enabled_flag = r.read_bit()?;
        p.pps_rect_slice_flag = r.read_bit()?;
    } else {
        p.pps_rect_slice_flag = true;
    }
    // Present only with rectangular slices; raster-scan slices are not one per subpicture.
    p.pps_single_slice_per_subpic_flag = p.pps_rect_slice_flag && r.read_bit()?;
    if p.pps_rect_slice_flag && !p.pps_single_slice_per_subpic_flag {
        parse_rect_slices(r, p, &tiles)?;
    }
    if !p.pps_rect_slice_flag
        || p.pps_single_slice_per_subpic_flag
        || p.pps_num_slices_in_pic_minus1 > 0
    {
        p.pps_loop_filter_across_slices_enabled_flag = r.read_bit()?;
    }
    p.tiles = Some(tiles);
    Ok(())
}

/// The rectangular slice syntax of 7.3.2.5 and the matching part of the 6.5.1 derivation.
fn parse_rect_slices(r: &mut BitReader, p: &mut Pps, tiles: &TileLayout) -> Result<()> {
    let n = r.read_ue_in("pps_num_slices_in_pic_minus1", 0, MAX_SLICES_PER_AU - 1)?;
    p.pps_num_slices_in_pic_minus1 = n;
    if n > 1 {
        p.pps_tile_idx_delta_present_flag = r.read_bit()?;
    }
    let (cols, rows) = (tiles.num_tile_columns(), tiles.num_tile_rows());
    let num_tiles = cols * rows;
    let len = n as usize + 1;
    p.pps_slice_width_in_tiles_minus1 = vec![0; len];
    p.pps_slice_height_in_tiles_minus1 = vec![0; len];
    p.pps_num_exp_slices_in_tile = vec![0; len];
    p.pps_exp_slice_height_in_ctus_minus1 = vec![Vec::new(); len];
    p.pps_tile_idx_delta_val = vec![0; len];
    let mut slices: Vec<RectSlice> = Vec::with_capacity(len);
    let mut tile_idx = 0u32;
    let mut i = 0usize;
    while i < len {
        let (tile_x, tile_y) = (tile_idx % cols, tile_idx / cols);
        let last = i == n as usize;
        let (width, height);
        if !last {
            if tile_x != cols - 1 {
                p.pps_slice_width_in_tiles_minus1[i] =
                    r.read_ue_in("pps_slice_width_in_tiles_minus1", 0, cols - 1 - tile_x)?;
            }
            if tile_y != rows - 1 && (p.pps_tile_idx_delta_present_flag || tile_x == 0) {
                p.pps_slice_height_in_tiles_minus1[i] =
                    r.read_ue_in("pps_slice_height_in_tiles_minus1", 0, rows - 1 - tile_y)?;
            } else if tile_y != rows - 1 && i > 0 {
                // 7.4.3.5: inferred equal to the previous slice's.
                p.pps_slice_height_in_tiles_minus1[i] = p.pps_slice_height_in_tiles_minus1[i - 1];
                if p.pps_slice_height_in_tiles_minus1[i] > rows - 1 - tile_y {
                    return Err(invalid(format!(
                        "inferred pps_slice_height_in_tiles_minus1[{i}] reaches below the picture"
                    )));
                }
            }
            width = p.pps_slice_width_in_tiles_minus1[i] + 1;
            height = p.pps_slice_height_in_tiles_minus1[i] + 1;
        } else {
            width = cols - tile_x;
            height = rows - tile_y;
            p.pps_slice_width_in_tiles_minus1[i] = width - 1;
            p.pps_slice_height_in_tiles_minus1[i] = height - 1;
        }
        let row_height = tiles.row_height_val[tile_y as usize];
        let tile = tiles.tile_rect(tile_idx);
        if width == 1 && height == 1 {
            let mut heights = Vec::new();
            if !last && row_height > 1 {
                let num_exp = r.read_ue_in("pps_num_exp_slices_in_tile", 0, row_height - 1)?;
                p.pps_num_exp_slices_in_tile[i] = num_exp;
                let mut remaining = row_height;
                for j in 0..num_exp {
                    let e =
                        r.read_ue_in("pps_exp_slice_height_in_ctus_minus1", 0, row_height - 1)?;
                    p.pps_exp_slice_height_in_ctus_minus1[i].push(e);
                    if e + 1 > remaining {
                        return Err(invalid(format!(
                            "pps_exp_slice_height_in_ctus_minus1[{i}][{j}] makes the slices \
                             taller than their tile ({row_height} CTB rows)"
                        )));
                    }
                    heights.push(e + 1);
                    remaining -= e + 1;
                }
                if num_exp > 0 {
                    let uniform = *heights.last().unwrap();
                    while remaining >= uniform {
                        heights.push(uniform);
                        remaining -= uniform;
                    }
                    if remaining > 0 {
                        heights.push(remaining);
                    }
                }
            }
            if heights.is_empty() {
                heights.push(row_height);
            }
            if i + heights.len() > len {
                return Err(invalid(format!(
                    "the {} slices of tile {tile_idx} exceed pps_num_slices_in_pic_minus1 {n}",
                    heights.len()
                )));
            }
            let mut y = tile.y0;
            for hgt in &heights {
                slices.push(RectSlice {
                    top_left_tile_idx: tile_idx,
                    rects: vec![CtbRect {
                        x0: tile.x0,
                        x1: tile.x1,
                        y0: y,
                        y1: y + hgt,
                    }],
                });
                y += hgt;
            }
            i += heights.len() - 1;
        } else {
            let mut rects = Vec::new();
            for j in 0..height {
                for k in 0..width {
                    rects.push(tiles.tile_rect((tile_y + j) * cols + tile_x + k));
                }
            }
            slices.push(RectSlice {
                top_left_tile_idx: tile_idx,
                rects,
            });
        }
        if i < n as usize {
            if p.pps_tile_idx_delta_present_flag {
                let max = num_tiles as i32 - 1;
                let d = r.read_se_in("pps_tile_idx_delta_val", -max, max)?;
                if d == 0 {
                    return Err(invalid(format!("pps_tile_idx_delta_val[{i}] is 0")));
                }
                p.pps_tile_idx_delta_val[i] = d;
                let next = i64::from(tile_idx) + i64::from(d);
                if next < 0 || next >= i64::from(num_tiles) {
                    return Err(invalid(format!(
                        "pps_tile_idx_delta_val[{i}] {d} moves outside the {num_tiles} tiles"
                    )));
                }
                tile_idx = next as u32;
            } else {
                tile_idx += width;
                if tile_idx.is_multiple_of(cols) {
                    tile_idx += (height - 1) * cols;
                }
                if tile_idx >= num_tiles {
                    return Err(invalid(format!(
                        "slice {} starts after the last tile",
                        i + 1
                    )));
                }
            }
        }
        i += 1;
    }
    p.rect_slices = slices;
    Ok(())
}

impl SliceLayout {
    /// `CtbAddrInCurrSlice` (6.5.1): CTB raster addresses in decoding order.
    pub fn ctb_addrs(&self, pic_width_in_ctbs: u32) -> Vec<u32> {
        rect_ctb_addrs(&self.rects, pic_width_in_ctbs)
    }

    pub fn num_ctus(&self) -> u32 {
        self.rects.iter().map(CtbRect::len).sum()
    }
}

/// CTB raster addresses of `rects`, each in raster order inside it.
pub fn rect_ctb_addrs(rects: &[CtbRect], pic_width_in_ctbs: u32) -> Vec<u32> {
    let mut out = Vec::with_capacity(rects.iter().map(|r| r.len() as usize).sum());
    for r in rects {
        for y in r.y0..r.y1 {
            for x in r.x0..r.x1 {
                out.push(y * pic_width_in_ctbs + x);
            }
        }
    }
    out
}
