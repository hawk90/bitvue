//! AVS3 intra_picture_header() / inter_picture_header() parsing.
//!
//! The syntax is the one the uavs3d reference decoder reads (`source/decoder/parser.c`
//! `dec_parse_pic_header`, `dec_parse_deblock_param`, `dec_parse_alf_pic_param`). Most of it
//! depends on the active sequence header, so the parsers take it:
//!   - I-picture header (SCI = 0xB3)
//!   - P/B-picture header (SCI = 0xB6)
//!
//! The fields from the reference picture lists on need [`SequenceTools`]: for a sequence whose
//! tools part is unknown (High profiles) [`PictureHeader::coding`] is `None`.

use crate::bitreader::BitReader;
use crate::error::{Avs3Error, Result};
use crate::sequence_header::{
    read_ref_pic_list, read_wq_matrix, RefPicList, SequenceHeader, SequenceTools,
};
use serde::{Deserialize, Serialize};

/// AVS3 picture type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PictureType {
    /// Intra picture (I-frame)
    I,
    /// Predictive picture (P-frame)
    P,
    /// Bi-directional picture (B-frame)
    B,
}

/// ALF luma / chroma coefficients per filter (ALF_MAX_NUM_COEF in uavs3d).
const ALF_NUM_COEF: usize = 9;

/// Picture-level ALF parameters (uavs3d `dec_parse_alf_pic_param`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AlfPictureParams {
    /// picture_alf_enable_flag for Y, Cb, Cr.
    pub enable: [bool; 3],
    /// Luma filters (alf_filter_num_minus1 + 1), each ALF_NUM_COEF - 1 coefficients and the
    /// coded last-coefficient offset; empty when luma ALF is off.
    pub luma_filters: Vec<Vec<i64>>,
    /// Cb / Cr filter, when enabled.
    pub chroma_filters: [Option<Vec<i64>>; 2],
}

/// The fields of a picture header from the reference picture lists on (needs the sequence
/// header's tools part).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PictureCoding {
    /// ref_pic_list_sps_flag[0..2]
    pub ref_pic_list_sps_flag: [bool; 2],
    /// ref_pic_list_set_idx[0..2] when a sequence-level set is taken.
    pub rpl_idx: [Option<u32>; 2],
    /// Reference picture lists coded in the picture header (when not from the sequence).
    pub rpl: [Option<RefPicList>; 2],
    /// num_ref_idx_active_override_flag (inter pictures).
    pub num_ref_idx_active_override_flag: Option<bool>,
    /// num_ref_idx_active_minus1[0..2] when overridden (list 1 for B only).
    pub num_ref_idx_active_minus1: [Option<u32>; 2],
    pub fixed_picture_qp_flag: bool,
    pub picture_qp: u8,
    /// Bit position (from the first bit after the start code) of fixed_picture_qp_flag.
    pub picture_qp_bit: usize,
    pub loop_filter_disable_flag: bool,
    /// loop_filter_parameter_flag, when the filter is on.
    pub loop_filter_parameter_flag: Option<bool>,
    /// alpha_c_offset / beta_offset, when loop_filter_parameter_flag.
    pub deblock_offsets: Option<(i64, i64)>,
    pub chroma_quant_param_disable_flag: bool,
    /// chroma_quant_param_delta_cb / _cr, when not disabled.
    pub chroma_quant_param_delta: Option<(i64, i64)>,
    /// pic_weight_quant_enable_flag, when the sequence enables weight quantisation.
    pub pic_weight_quant_enable_flag: Option<bool>,
    /// pic_weight_quant_data_index, when enabled.
    pub pic_weight_quant_data_index: Option<u8>,
    /// ALF parameters, when the sequence enables ALF.
    pub alf: Option<AlfPictureParams>,
    /// affine_subblock_size_idx (inter pictures, affine on).
    pub affine_subblock_size_idx: Option<bool>,
}

/// AVS3 picture header.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PictureHeader {
    /// Picture type.
    pub picture_type: PictureType,
    /// random_access_decodable_flag (inter pictures; false for I pictures, which lack it).
    pub random_access_decodable: bool,
    /// bbv_delay (32 bits).
    pub bbv_delay: u32,
    /// time_code, when the I picture's time_code_flag is set.
    pub time_code: Option<u32>,
    pub decode_order_index: u8,
    /// temporal_id, when the sequence enables it.
    pub temporal_id: Option<u8>,
    /// picture_output_delay (low_delay 0) or bbv_check_times (low_delay 1).
    pub output_delay: Option<u32>,
    pub bbv_check_times: Option<u32>,
    pub progressive_frame: bool,
    /// picture_structure: coded when not progressive_frame, else 1 (frame).
    pub picture_structure: bool,
    pub top_field_first: bool,
    pub repeat_first_field: bool,
    /// top_field_picture_flag, in a field-coded sequence.
    pub top_field_picture_flag: Option<bool>,
    /// The rest; `None` when the sequence's tools part is unknown.
    pub coding: Option<PictureCoding>,
}

impl PictureHeader {
    /// picture_qp, when known.
    pub fn picture_qp(&self) -> Option<u8> {
        self.coding.as_ref().map(|c| c.picture_qp)
    }
}

fn check_len(data: &[u8]) -> Result<()> {
    if data.len() < 4 {
        return Err(Avs3Error::TooShort {
            need: 4,
            have: data.len(),
        });
    }
    Ok(())
}

/// Parse I-picture header from NAL unit data starting at SCI byte (0xB3).
pub fn parse_i_picture_header(data: &[u8], seq: &SequenceHeader) -> Result<PictureHeader> {
    check_len(data)?;
    let mut r = BitReader::new(&data[1..]);
    let bbv_delay = r.read_bits(32)?;
    let time_code = if r.read_flag()? {
        Some(r.read_bits(24)?)
    } else {
        None
    };
    parse_rest(&mut r, seq, PictureType::I, false, bbv_delay, time_code)
}

/// Parse P/B-picture header from NAL unit data starting at SCI byte (0xB6).
pub fn parse_pb_picture_header(data: &[u8], seq: &SequenceHeader) -> Result<PictureHeader> {
    check_len(data)?;
    let mut r = BitReader::new(&data[1..]);
    let random_access_decodable = r.read_flag()?;
    let bbv_delay = r.read_bits(32)?;
    // picture_coding_type: 1 = P, 2 = B; 0 and 3 are not allowed.
    let picture_type = match r.read_bits(2)? {
        1 => PictureType::P,
        2 => PictureType::B,
        t => {
            return Err(Avs3Error::InvalidPictureHeader(format!(
                "picture_coding_type {t}"
            )))
        }
    };
    parse_rest(
        &mut r,
        seq,
        picture_type,
        random_access_decodable,
        bbv_delay,
        None,
    )
}

fn parse_rest(
    r: &mut BitReader<'_>,
    seq: &SequenceHeader,
    picture_type: PictureType,
    random_access_decodable: bool,
    bbv_delay: u32,
    time_code: Option<u32>,
) -> Result<PictureHeader> {
    let decode_order_index = r.read_bits(8)? as u8;
    let temporal_id = if seq.temporal_id_enable_flag {
        Some(r.read_bits(3)? as u8)
    } else {
        None
    };
    let (output_delay, bbv_check_times) = if seq.low_delay {
        (None, Some(r.read_ue()?))
    } else {
        (Some(r.read_ue()?), None)
    };
    let progressive_frame = r.read_flag()?;
    let picture_structure = if progressive_frame {
        true
    } else {
        r.read_flag()?
    };
    let top_field_first = r.read_flag()?;
    let repeat_first_field = r.read_flag()?;
    let top_field_picture_flag = if seq.field_coded_sequence {
        let f = r.read_flag()?;
        r.read_bits(1)?; // reserved_bits
        Some(f)
    } else {
        None
    };
    let coding = match &seq.tools {
        Some(tools) => Some(parse_coding(
            r,
            seq,
            tools,
            picture_type,
            picture_structure,
        )?),
        None => None,
    };
    Ok(PictureHeader {
        picture_type,
        random_access_decodable,
        bbv_delay,
        time_code,
        decode_order_index,
        temporal_id,
        output_delay,
        bbv_check_times,
        progressive_frame,
        picture_structure,
        top_field_first,
        repeat_first_field,
        top_field_picture_flag,
        coding,
    })
}

fn parse_coding(
    r: &mut BitReader<'_>,
    seq: &SequenceHeader,
    tools: &SequenceTools,
    picture_type: PictureType,
    picture_structure: bool,
) -> Result<PictureCoding> {
    let max_dpb = seq.max_dpb_size();
    let mut sps_flag = [false; 2];
    let mut rpl_idx = [None; 2];
    let mut rpl = [None, None];

    sps_flag[0] = r.read_flag()?;
    if sps_flag[0] {
        rpl_idx[0] = match tools.rpls[0].len() {
            0 => None,
            1 => Some(0),
            _ => Some(r.read_ue()?),
        };
    } else {
        rpl[0] = Some(read_ref_pic_list(r, max_dpb)?);
    }
    sps_flag[1] = if tools.rpl1_index_exist_flag {
        r.read_flag()?
    } else {
        sps_flag[0]
    };
    if sps_flag[1] {
        rpl_idx[1] = if !tools.rpl1_index_exist_flag {
            rpl_idx[0]
        } else if tools.rpls[1].len() > 1 {
            Some(r.read_ue()?)
        } else {
            Some(0)
        };
    } else {
        rpl[1] = Some(read_ref_pic_list(r, max_dpb)?);
    }

    let mut num_ref_idx_active_override_flag = None;
    let mut num_ref_idx_active_minus1 = [None; 2];
    if picture_type != PictureType::I {
        let o = r.read_flag()?;
        num_ref_idx_active_override_flag = Some(o);
        if o {
            num_ref_idx_active_minus1[0] = Some(r.read_ue()?);
            if picture_type == PictureType::B {
                num_ref_idx_active_minus1[1] = Some(r.read_ue()?);
            }
        }
    }

    let picture_qp_bit = r.bit_position();
    let fixed_picture_qp_flag = r.read_flag()?;
    let picture_qp = r.read_bits(7)? as u8;
    if picture_type != PictureType::I && !(picture_type == PictureType::B && picture_structure) {
        r.read_bits(1)?; // reserved_bits
    }

    let loop_filter_disable_flag = r.read_flag()?;
    let mut loop_filter_parameter_flag = None;
    let mut deblock_offsets = None;
    if !loop_filter_disable_flag {
        let p = r.read_flag()?;
        loop_filter_parameter_flag = Some(p);
        if p {
            deblock_offsets = Some((r.read_se()?, r.read_se()?));
        }
    }

    let chroma_quant_param_disable_flag = r.read_flag()?;
    let chroma_quant_param_delta = if chroma_quant_param_disable_flag {
        None
    } else {
        Some((r.read_se()?, r.read_se()?))
    };

    let mut pic_weight_quant_enable_flag = None;
    let mut pic_weight_quant_data_index = None;
    if tools.weight_quant_enable_flag {
        let e = r.read_flag()?;
        pic_weight_quant_enable_flag = Some(e);
        if e {
            let idx = r.read_bits(2)? as u8;
            pic_weight_quant_data_index = Some(idx);
            match idx {
                0 => {}
                1 => {
                    r.read_bits(1)?; // reserved_bits
                    let wq_param = r.read_bits(2)?;
                    r.read_bits(2)?; // weight_quant_model
                    if wq_param != 0 {
                        for _ in 0..6 {
                            r.read_se()?; // weight_quant_param_delta
                        }
                    }
                }
                _ => {
                    read_wq_matrix(r)?;
                }
            }
        }
    }

    let alf = if tools.adaptive_loop_filter_enabled {
        Some(parse_alf(r)?)
    } else {
        None
    };

    let affine_subblock_size_idx = if picture_type != PictureType::I && tools.affine_enable_flag {
        Some(r.read_flag()?)
    } else {
        None
    };
    r.read_bits(1)?; // marker_bit

    Ok(PictureCoding {
        ref_pic_list_sps_flag: sps_flag,
        rpl_idx,
        rpl,
        num_ref_idx_active_override_flag,
        num_ref_idx_active_minus1,
        fixed_picture_qp_flag,
        picture_qp,
        picture_qp_bit,
        loop_filter_disable_flag,
        loop_filter_parameter_flag,
        deblock_offsets,
        chroma_quant_param_disable_flag,
        chroma_quant_param_delta,
        pic_weight_quant_enable_flag,
        pic_weight_quant_data_index,
        alf,
        affine_subblock_size_idx,
    })
}

/// One filter: ALF_NUM_COEF - 1 se(v) coefficients and the se(v) offset of the last one.
fn read_alf_filter(r: &mut BitReader<'_>) -> Result<Vec<i64>> {
    (0..ALF_NUM_COEF).map(|_| r.read_se()).collect()
}

fn parse_alf(r: &mut BitReader<'_>) -> Result<AlfPictureParams> {
    let enable = [r.read_flag()?, r.read_flag()?, r.read_flag()?];
    let mut luma_filters = Vec::new();
    if enable[0] {
        let groups = r.read_ue()?;
        if groups > 15 {
            return Err(Avs3Error::InvalidPictureHeader(format!(
                "alf_filter_num_minus1 {groups} > 15"
            )));
        }
        let groups = groups + 1;
        for g in 0..groups {
            if g > 0 && groups != 16 {
                r.read_ue()?; // alf_region_distance
            }
            luma_filters.push(read_alf_filter(r)?);
        }
    }
    let mut chroma_filters = [None, None];
    for (c, f) in chroma_filters.iter_mut().enumerate() {
        if enable[c + 1] {
            *f = Some(read_alf_filter(r)?);
        }
    }
    Ok(AlfPictureParams {
        enable,
        luma_filters,
        chroma_filters,
    })
}
