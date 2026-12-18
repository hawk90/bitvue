//! Short-term reference picture set, st_ref_pic_set() (ITU-T H.265 7.3.7, semantics 7.4.8).

use crate::bitreader::BitReader;
use crate::error::{HevcError, Result};
use serde::{Deserialize, Serialize};

/// A short-term RPS after the derivation of 7.4.8: the POC deltas of the pictures before
/// (`delta_poc_s0`, decreasing) and after (`delta_poc_s1`, increasing) the current picture.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShortTermRefPicSet {
    /// inter_ref_pic_set_prediction_flag: the set was predicted from another one.
    pub inter_ref_pic_set_prediction_flag: bool,
    /// DeltaPocS0.
    pub delta_poc_s0: Vec<i32>,
    /// UsedByCurrPicS0.
    pub used_by_curr_pic_s0: Vec<bool>,
    /// DeltaPocS1.
    pub delta_poc_s1: Vec<i32>,
    /// UsedByCurrPicS1.
    pub used_by_curr_pic_s1: Vec<bool>,
    /// The syntax a predicted set is coded with (inter_ref_pic_set_prediction_flag 1).
    #[serde(default)]
    pub prediction: Option<InterRpsPrediction>,
}

/// The syntax elements of a short-term RPS predicted from another one (7.3.7,
/// inter_ref_pic_set_prediction_flag 1).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct InterRpsPrediction {
    /// Coded in a slice header only; 0 in the SPS.
    pub delta_idx_minus1: u32,
    pub delta_rps_sign: bool,
    pub abs_delta_rps_minus1: u32,
    /// used_by_curr_pic_flag[j], j in 0..=NumDeltaPocs[RefRpsIdx].
    pub used_by_curr_pic_flag: Vec<bool>,
    /// use_delta_flag[j]: coded when used_by_curr_pic_flag[j] is 0, else inferred 1.
    pub use_delta_flag: Vec<bool>,
}

impl ShortTermRefPicSet {
    /// NumNegativePics.
    pub fn num_negative_pics(&self) -> usize {
        self.delta_poc_s0.len()
    }

    /// NumPositivePics.
    pub fn num_positive_pics(&self) -> usize {
        self.delta_poc_s1.len()
    }

    /// NumDeltaPocs.
    pub fn num_delta_pocs(&self) -> usize {
        self.num_negative_pics() + self.num_positive_pics()
    }

    /// Pictures of the set used by the current picture (its share of NumPicTotalCurr, 7-55).
    pub fn num_used_by_curr(&self) -> usize {
        self.used_by_curr_pic_s0
            .iter()
            .chain(&self.used_by_curr_pic_s1)
            .filter(|&&u| u)
            .count()
    }
}

/// Parse st_ref_pic_set(`idx`).
///
/// `sets` holds the SPS sets parsed so far (0..`idx`; all `num_short_term_ref_pic_sets` of them
/// for the set in a slice header, where `idx == num_short_term_ref_pic_sets`).
/// `max_dec_pic_buffering_minus1` is sps_max_dec_pic_buffering_minus1[sps_max_sub_layers_minus1],
/// the bound on the set size (7.4.8).
pub fn parse_st_ref_pic_set(
    reader: &mut BitReader,
    idx: usize,
    num_short_term_ref_pic_sets: usize,
    sets: &[ShortTermRefPicSet],
    max_dec_pic_buffering_minus1: u32,
) -> Result<ShortTermRefPicSet> {
    let inter = idx != 0 && reader.read_bit()?;
    if inter {
        let in_slice_header = idx == num_short_term_ref_pic_sets;
        parse_predicted(
            reader,
            idx,
            in_slice_header,
            sets,
            max_dec_pic_buffering_minus1,
        )
    } else {
        parse_explicit(reader, max_dec_pic_buffering_minus1)
    }
}

fn parse_explicit(reader: &mut BitReader, max_dpb_minus1: u32) -> Result<ShortTermRefPicSet> {
    let num_negative_pics = reader.read_ue()?;
    if num_negative_pics > max_dpb_minus1 {
        return Err(HevcError::InvalidData(format!(
            "num_negative_pics {} exceeds sps_max_dec_pic_buffering_minus1 {}",
            num_negative_pics, max_dpb_minus1
        )));
    }
    let num_positive_pics = reader.read_ue()?;
    if num_positive_pics > max_dpb_minus1 - num_negative_pics {
        return Err(HevcError::InvalidData(format!(
            "num_positive_pics {} exceeds sps_max_dec_pic_buffering_minus1 {} - num_negative_pics {}",
            num_positive_pics, max_dpb_minus1, num_negative_pics
        )));
    }
    let mut set = ShortTermRefPicSet::default();
    let mut poc = 0i32;
    for _ in 0..num_negative_pics {
        poc -= (reader.read_ue_at_most("delta_poc_s0_minus1", MAX_DELTA_POC_MINUS1)? as i32) + 1;
        set.delta_poc_s0.push(poc);
        set.used_by_curr_pic_s0.push(reader.read_bit()?);
    }
    poc = 0;
    for _ in 0..num_positive_pics {
        poc += (reader.read_ue_at_most("delta_poc_s1_minus1", MAX_DELTA_POC_MINUS1)? as i32) + 1;
        set.delta_poc_s1.push(poc);
        set.used_by_curr_pic_s1.push(reader.read_bit()?);
    }
    Ok(set)
}

/// delta_poc_s0_minus1 / delta_poc_s1_minus1 / abs_delta_rps_minus1: 0..=2^15 - 1.
const MAX_DELTA_POC_MINUS1: u32 = 0x7FFF;

/// inter_ref_pic_set_prediction_flag = 1: the set is derived from RefRpsIdx by 7-61 / 7-62.
fn parse_predicted(
    reader: &mut BitReader,
    idx: usize,
    in_slice_header: bool,
    sets: &[ShortTermRefPicSet],
    max_dpb_minus1: u32,
) -> Result<ShortTermRefPicSet> {
    // RefRpsIdx = stRpsIdx - (delta_idx_minus1 + 1); delta_idx_minus1 is only coded in a slice
    // header and is 0 otherwise (7.4.8).
    let mut syntax = InterRpsPrediction::default();
    let delta_idx = if in_slice_header {
        let delta_idx_minus1 = reader.read_ue()?;
        syntax.delta_idx_minus1 = delta_idx_minus1;
        if delta_idx_minus1 as usize >= idx {
            return Err(HevcError::InvalidData(format!(
                "delta_idx_minus1 {} exceeds maximum {}",
                delta_idx_minus1,
                idx - 1
            )));
        }
        delta_idx_minus1 as usize + 1
    } else {
        1
    };
    let reference = &sets[idx - delta_idx];
    let negative = reader.read_bit()?;
    let abs_delta_rps_minus1 =
        reader.read_ue_at_most("abs_delta_rps_minus1", MAX_DELTA_POC_MINUS1)?;
    syntax.delta_rps_sign = negative;
    syntax.abs_delta_rps_minus1 = abs_delta_rps_minus1;
    let abs_delta_rps = abs_delta_rps_minus1 as i32 + 1;
    let delta_rps = if negative {
        -abs_delta_rps
    } else {
        abs_delta_rps
    };

    // used_by_curr_pic_flag[j], use_delta_flag[j] for j in 0..=NumDeltaPocs[RefRpsIdx]: entries
    // 0..NumNegativePics are S0, then S1, and the last one is the reference picture itself.
    let n = reference.num_delta_pocs();
    let mut used = Vec::with_capacity(n + 1);
    let mut use_delta = Vec::with_capacity(n + 1);
    for _ in 0..=n {
        let u = reader.read_bit()?;
        used.push(u);
        use_delta.push(u || reader.read_bit()?);
    }

    let neg = reference.num_negative_pics();
    syntax.used_by_curr_pic_flag = used.clone();
    syntax.use_delta_flag = use_delta.clone();
    let mut set = ShortTermRefPicSet {
        inter_ref_pic_set_prediction_flag: true,
        prediction: Some(syntax),
        ..ShortTermRefPicSet::default()
    };
    // 7-61
    for j in (0..reference.num_positive_pics()).rev() {
        let d = reference.delta_poc_s1[j] + delta_rps;
        if d < 0 && use_delta[neg + j] {
            set.delta_poc_s0.push(d);
            set.used_by_curr_pic_s0.push(used[neg + j]);
        }
    }
    if delta_rps < 0 && use_delta[n] {
        set.delta_poc_s0.push(delta_rps);
        set.used_by_curr_pic_s0.push(used[n]);
    }
    for j in 0..neg {
        let d = reference.delta_poc_s0[j] + delta_rps;
        if d < 0 && use_delta[j] {
            set.delta_poc_s0.push(d);
            set.used_by_curr_pic_s0.push(used[j]);
        }
    }
    // 7-62
    for j in (0..neg).rev() {
        let d = reference.delta_poc_s0[j] + delta_rps;
        if d > 0 && use_delta[j] {
            set.delta_poc_s1.push(d);
            set.used_by_curr_pic_s1.push(used[j]);
        }
    }
    if delta_rps > 0 && use_delta[n] {
        set.delta_poc_s1.push(delta_rps);
        set.used_by_curr_pic_s1.push(used[n]);
    }
    for j in 0..reference.num_positive_pics() {
        let d = reference.delta_poc_s1[j] + delta_rps;
        if d > 0 && use_delta[neg + j] {
            set.delta_poc_s1.push(d);
            set.used_by_curr_pic_s1.push(used[neg + j]);
        }
    }

    if set.num_delta_pocs() > max_dpb_minus1 as usize {
        return Err(HevcError::InvalidData(format!(
            "predicted RPS has {} pictures, more than sps_max_dec_pic_buffering_minus1 {}",
            set.num_delta_pocs(),
            max_dpb_minus1
        )));
    }
    Ok(set)
}
