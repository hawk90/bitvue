//! HEVC hrd_parameters() (H.265 E.2.2) and sub_layer_hrd_parameters() (E.2.3).

use crate::bitreader::BitReader;
use crate::error::{HevcError, Result};
use serde::{Deserialize, Serialize};

/// One CPB specification of sub_layer_hrd_parameters() (E.2.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct CpbSpec {
    pub bit_rate_value_minus1: u32,
    pub cpb_size_value_minus1: u32,
    /// Present when sub_pic_hrd_params_present_flag is 1.
    pub cpb_size_du_value_minus1: Option<u32>,
    /// Present when sub_pic_hrd_params_present_flag is 1.
    pub bit_rate_du_value_minus1: Option<u32>,
    pub cbr_flag: bool,
}

/// The per-sub-layer part of hrd_parameters() (E.2.2, index i).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct SubLayerHrd {
    pub fixed_pic_rate_general_flag: bool,
    /// Inferred 1 when fixed_pic_rate_general_flag is 1 (E.3.2).
    pub fixed_pic_rate_within_cvs_flag: bool,
    /// Present when fixed_pic_rate_within_cvs_flag is 1.
    pub elemental_duration_in_tc_minus1: Option<u32>,
    /// Inferred 0 when not present (E.3.2).
    pub low_delay_hrd_flag: bool,
    /// Inferred 0 when not present (E.3.2).
    pub cpb_cnt_minus1: u32,
    /// sub_layer_hrd_parameters() for the NAL HRD (empty unless nal_hrd_parameters_present_flag).
    pub nal: Vec<CpbSpec>,
    /// sub_layer_hrd_parameters() for the VCL HRD (empty unless vcl_hrd_parameters_present_flag).
    pub vcl: Vec<CpbSpec>,
}

/// hrd_parameters( commonInfPresentFlag, maxNumSubLayersMinus1 ) (E.2.2).
///
/// Without the common information the fields of it keep the values E.3.2 infers: flags 0, the
/// three length fields 23.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HrdParameters {
    pub nal_hrd_parameters_present_flag: bool,
    pub vcl_hrd_parameters_present_flag: bool,
    pub sub_pic_hrd_params_present_flag: bool,
    pub tick_divisor_minus2: u8,
    pub du_cpb_removal_delay_increment_length_minus1: u8,
    pub sub_pic_cpb_params_in_pic_timing_sei_flag: bool,
    pub dpb_output_delay_du_length_minus1: u8,
    pub bit_rate_scale: u8,
    pub cpb_size_scale: u8,
    pub cpb_size_du_scale: u8,
    pub initial_cpb_removal_delay_length_minus1: u8,
    pub au_cpb_removal_delay_length_minus1: u8,
    pub dpb_output_delay_length_minus1: u8,
    /// One entry per sub-layer 0..=maxNumSubLayersMinus1.
    pub sub_layers: Vec<SubLayerHrd>,
}

impl Default for HrdParameters {
    fn default() -> Self {
        Self {
            nal_hrd_parameters_present_flag: false,
            vcl_hrd_parameters_present_flag: false,
            sub_pic_hrd_params_present_flag: false,
            tick_divisor_minus2: 0,
            du_cpb_removal_delay_increment_length_minus1: 0,
            sub_pic_cpb_params_in_pic_timing_sei_flag: false,
            dpb_output_delay_du_length_minus1: 0,
            bit_rate_scale: 0,
            cpb_size_scale: 0,
            cpb_size_du_scale: 0,
            initial_cpb_removal_delay_length_minus1: 23,
            au_cpb_removal_delay_length_minus1: 23,
            dpb_output_delay_length_minus1: 23,
            sub_layers: Vec::new(),
        }
    }
}

/// cpb_cnt_minus1[i]: 0..=31 (E.3.2).
const MAX_CPB_CNT_MINUS1: u32 = 31;
/// elemental_duration_in_tc_minus1[i]: 0..=2047 (E.3.2).
const MAX_ELEMENTAL_DURATION_IN_TC_MINUS1: u32 = 2047;

/// Parse hrd_parameters( commonInfPresentFlag, maxNumSubLayersMinus1 ) (E.2.2).
pub fn parse_hrd_parameters(
    reader: &mut BitReader,
    common_inf_present_flag: bool,
    max_num_sub_layers_minus1: u8,
) -> Result<HrdParameters> {
    parse_hrd(
        reader,
        common_inf_present_flag,
        HrdParameters::default(),
        max_num_sub_layers_minus1,
    )
}

/// Parse the i-th hrd_parameters( cprms_present_flag[ i ], vps_max_sub_layers_minus1 ) of a VPS
/// (7.3.2.1). With cprms_present_flag[ i ] 0 the parameters common to all sub-layers are those of
/// the ( i - 1 )-th hrd_parameters( ) (7.4.3.1), `previous`; they decide which
/// sub_layer_hrd_parameters( ) follow.
pub fn parse_vps_hrd_parameters(
    reader: &mut BitReader,
    cprms_present_flag: bool,
    previous: Option<&HrdParameters>,
    max_num_sub_layers_minus1: u8,
) -> Result<HrdParameters> {
    let start = match (cprms_present_flag, previous) {
        (false, Some(prev)) => HrdParameters {
            sub_layers: Vec::new(),
            ..prev.clone()
        },
        _ => HrdParameters::default(),
    };
    parse_hrd(reader, cprms_present_flag, start, max_num_sub_layers_minus1)
}

/// hrd_parameters( ) with `hrd` holding the common information to use when it is not present.
fn parse_hrd(
    reader: &mut BitReader,
    common_inf_present_flag: bool,
    mut hrd: HrdParameters,
    max_num_sub_layers_minus1: u8,
) -> Result<HrdParameters> {
    if common_inf_present_flag {
        hrd.nal_hrd_parameters_present_flag = reader.read_bit()?;
        hrd.vcl_hrd_parameters_present_flag = reader.read_bit()?;
        if hrd.nal_hrd_parameters_present_flag || hrd.vcl_hrd_parameters_present_flag {
            hrd.sub_pic_hrd_params_present_flag = reader.read_bit()?;
            if hrd.sub_pic_hrd_params_present_flag {
                hrd.tick_divisor_minus2 = reader.read_bits(8)? as u8;
                hrd.du_cpb_removal_delay_increment_length_minus1 = reader.read_bits(5)? as u8;
                hrd.sub_pic_cpb_params_in_pic_timing_sei_flag = reader.read_bit()?;
                hrd.dpb_output_delay_du_length_minus1 = reader.read_bits(5)? as u8;
            }
            hrd.bit_rate_scale = reader.read_bits(4)? as u8;
            hrd.cpb_size_scale = reader.read_bits(4)? as u8;
            if hrd.sub_pic_hrd_params_present_flag {
                hrd.cpb_size_du_scale = reader.read_bits(4)? as u8;
            }
            hrd.initial_cpb_removal_delay_length_minus1 = reader.read_bits(5)? as u8;
            hrd.au_cpb_removal_delay_length_minus1 = reader.read_bits(5)? as u8;
            hrd.dpb_output_delay_length_minus1 = reader.read_bits(5)? as u8;
        }
    }

    for _ in 0..=max_num_sub_layers_minus1 {
        let mut sub = SubLayerHrd {
            fixed_pic_rate_general_flag: reader.read_bit()?,
            ..SubLayerHrd::default()
        };
        sub.fixed_pic_rate_within_cvs_flag = if sub.fixed_pic_rate_general_flag {
            true
        } else {
            reader.read_bit()?
        };
        if sub.fixed_pic_rate_within_cvs_flag {
            let v = reader.read_ue()?;
            if v > MAX_ELEMENTAL_DURATION_IN_TC_MINUS1 {
                return Err(HevcError::InvalidData(format!(
                    "elemental_duration_in_tc_minus1 {} exceeds maximum {}",
                    v, MAX_ELEMENTAL_DURATION_IN_TC_MINUS1
                )));
            }
            sub.elemental_duration_in_tc_minus1 = Some(v);
        } else {
            sub.low_delay_hrd_flag = reader.read_bit()?;
        }
        if !sub.low_delay_hrd_flag {
            sub.cpb_cnt_minus1 = reader.read_ue()?;
            if sub.cpb_cnt_minus1 > MAX_CPB_CNT_MINUS1 {
                return Err(HevcError::InvalidData(format!(
                    "cpb_cnt_minus1 {} exceeds maximum {}",
                    sub.cpb_cnt_minus1, MAX_CPB_CNT_MINUS1
                )));
            }
        }
        if hrd.nal_hrd_parameters_present_flag {
            sub.nal = parse_sub_layer_hrd_parameters(
                reader,
                sub.cpb_cnt_minus1,
                hrd.sub_pic_hrd_params_present_flag,
            )?;
        }
        if hrd.vcl_hrd_parameters_present_flag {
            sub.vcl = parse_sub_layer_hrd_parameters(
                reader,
                sub.cpb_cnt_minus1,
                hrd.sub_pic_hrd_params_present_flag,
            )?;
        }
        hrd.sub_layers.push(sub);
    }

    Ok(hrd)
}

/// sub_layer_hrd_parameters( subLayerId ) (E.2.3): CpbCnt = cpb_cnt_minus1 + 1 entries.
fn parse_sub_layer_hrd_parameters(
    reader: &mut BitReader,
    cpb_cnt_minus1: u32,
    sub_pic_hrd_params_present_flag: bool,
) -> Result<Vec<CpbSpec>> {
    let mut specs = Vec::with_capacity(cpb_cnt_minus1 as usize + 1);
    for _ in 0..=cpb_cnt_minus1 {
        let mut spec = CpbSpec {
            bit_rate_value_minus1: reader.read_ue()?,
            cpb_size_value_minus1: reader.read_ue()?,
            ..CpbSpec::default()
        };
        if sub_pic_hrd_params_present_flag {
            spec.cpb_size_du_value_minus1 = Some(reader.read_ue()?);
            spec.bit_rate_du_value_minus1 = Some(reader.read_ue()?);
        }
        spec.cbr_flag = reader.read_bit()?;
        specs.push(spec);
    }
    Ok(specs)
}
