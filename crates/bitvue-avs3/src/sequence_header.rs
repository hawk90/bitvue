//! AVS3 sequence_header() parsing.
//!
//! The syntax is the one the uavs3d reference decoder reads (`source/decoder/parser.c`
//! `dec_parse_sqh`) for the Main (0x20) and Main10 (0x22) profiles; FFmpeg's `avs3_parser.c`
//! skips the same bits to reach sample_precision, frame_rate_code and low_delay. The High profiles
//! (0x30 / 0x32) add tools after max_dpb_minus1 whose syntax is not in either: for them, and for
//! unknown profiles, only the fields up to max_dpb_minus1 are read and [`SequenceHeader::tools`]
//! is `None` (unknown, not "off").

use crate::bitreader::BitReader;
use crate::error::{Avs3Error, Result};
use serde::{Deserialize, Serialize};

/// AVS3 profile identifiers (profile_id field).
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Avs3Profile {
    /// Main 8-bit profile (0x20)
    Main8 = 0x20,
    /// Main 10-bit profile (0x22)
    Main10 = 0x22,
    /// High 8-bit profile (0x30)
    High8 = 0x30,
    /// High 10-bit profile (0x32)
    High10 = 0x32,
    /// Unknown
    Unknown(u8),
}

impl From<u8> for Avs3Profile {
    fn from(v: u8) -> Self {
        match v {
            0x20 => Self::Main8,
            0x22 => Self::Main10,
            0x30 => Self::High8,
            0x32 => Self::High10,
            other => Self::Unknown(other),
        }
    }
}

impl Avs3Profile {
    pub fn bit_depth(&self) -> u8 {
        match self {
            Self::Main10 | Self::High10 => 10,
            _ => 8,
        }
    }

    /// The profiles whose whole sequence and picture header syntax is known (uavs3d).
    pub fn is_main(&self) -> bool {
        matches!(self, Self::Main8 | Self::Main10)
    }

    /// The 10-bit profiles carry encoding_precision.
    fn has_encoding_precision(&self) -> bool {
        matches!(self, Self::Main10 | Self::High10)
    }
}

/// Chroma format (chroma_format field, 2 bits).
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChromaFormat {
    Monochrome = 0,
    Yuv420 = 1,
    Yuv422 = 2,
    Yuv444 = 3,
}

impl From<u8> for ChromaFormat {
    fn from(v: u8) -> Self {
        match v {
            0 => Self::Monochrome,
            1 => Self::Yuv420,
            2 => Self::Yuv422,
            3 => Self::Yuv444,
            _ => Self::Yuv420, // fallback
        }
    }
}

/// A reference picture list set: delta decode-order indices (uavs3d `dec_parse_rlp`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RefPicList {
    /// Reference picture deltas, cumulative from the first.
    pub delta_doi: Vec<i64>,
}

/// Number of reference pictures a list may hold (max_dpb_minus1 is 4 bits).
const MAX_RPL_SIZE: u32 = 16;
/// Sets of reference picture lists a sequence header may hold (uavs3d range).
const MAX_RPL_SETS: u32 = 64;

/// Read ref_pic_list_set(): num_of_ref_pic ue, then abs_delta_doi ue and a sign bit for each
/// (the sign of a later zero delta is not coded).
pub(crate) fn read_ref_pic_list(r: &mut BitReader<'_>, max_dpb_size: u32) -> Result<RefPicList> {
    let num = r.read_ue()?;
    if num > max_dpb_size.min(MAX_RPL_SIZE) {
        return Err(Avs3Error::InvalidSequenceHeader(format!(
            "num_of_ref_pic {num} > max_dpb_size {max_dpb_size}"
        )));
    }
    let mut delta_doi: Vec<i64> = Vec::with_capacity(num as usize);
    let mut prev = 0i64;
    for i in 0..num {
        let abs = i64::from(r.read_ue()?);
        let negative = (i == 0 || abs != 0) && r.read_flag()?;
        let d = if negative { -abs } else { abs };
        prev = if i == 0 { d } else { prev + d };
        delta_doi.push(prev);
    }
    Ok(RefPicList { delta_doi })
}

/// Weight quantisation matrices: 16 4x4 then 64 8x8 ue(v) values (uavs3d `read_wq_matrix`).
pub(crate) fn read_wq_matrix(r: &mut BitReader<'_>) -> Result<Vec<u32>> {
    (0..16 + 64).map(|_| r.read_ue()).collect()
}

/// The sequence header after max_dpb_minus1 (Main / Main10).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SequenceTools {
    pub rpl1_index_exist_flag: bool,
    pub rpl1_same_as_rpl0_flag: bool,
    /// Reference picture list sets of list 0 and list 1 (list 1 is list 0 when
    /// rpl1_same_as_rpl0_flag).
    pub rpls: [Vec<RefPicList>; 2],
    pub num_ref_default_active_minus1: [u32; 2],
    /// log2 of the largest CU (the CTU): the 3-bit field + 2.
    pub log2_max_cu_size: u8,
    /// log2 of the smallest CU: the 2-bit field + 2.
    pub log2_min_cu_size: u8,
    /// log2_max_part_ratio: the 2-bit field + 2.
    pub log2_max_part_ratio: u8,
    /// max_split_times: the 3-bit field + 6.
    pub max_split_times: u8,
    /// log2 sizes of the smallest QT, largest BT (3-bit fields + 2) and largest EQT (2-bit + 3).
    pub log2_min_qt_size: u8,
    pub log2_max_bt_size: u8,
    pub log2_max_eqt_size: u8,
    pub weight_quant_enable_flag: bool,
    /// The 80 matrix values (4x4 then 8x8) when load_seq_weight_quant_data_flag.
    pub seq_wq_matrix: Option<Vec<u32>>,
    pub load_seq_weight_quant_data_flag: bool,
    pub secondary_transform_enable_flag: bool,
    /// sample_adaptive_offset_enable_flag (SAO).
    pub sample_adaptive_offset_enabled: bool,
    /// adaptive_leveling_filter_enable_flag: the ALF of AVS3.
    pub adaptive_loop_filter_enabled: bool,
    pub affine_enable_flag: bool,
    pub smvd_enable_flag: bool,
    pub ipcm_enable_flag: bool,
    pub amvr_enable_flag: bool,
    pub num_of_hmvp_cand: u8,
    pub umve_enable_flag: bool,
    /// emvr_enable_flag: only coded with AMVR and HMVP candidates.
    pub emvr_enable_flag: bool,
    pub ipf_enable_flag: bool,
    pub tscpm_enable_flag: bool,
    pub dt_intra_enable_flag: bool,
    /// log2_max_dt_size_minus4 + 4, when DT intra is on.
    pub log2_max_dt_size: Option<u8>,
    pub position_based_transform_enable_flag: bool,
    /// output_reorder_delay: only coded when low_delay is 0.
    pub output_reorder_delay: u8,
    pub cross_patch_loop_filter_enable_flag: bool,
    pub patch_ref_colocated_flag: bool,
    pub stable_patch_flag: bool,
    pub uniform_patch_flag: bool,
    /// patch_width_minus1 / patch_height_minus1 of a stable, uniform patch layout.
    pub patch_size_minus1: Option<(u32, u32)>,
    /// Bit position (from the first bit after the start code) of
    /// secondary_transform_enable_flag; SAO and ALF follow it.
    pub filter_flags_bit: usize,
}

/// AVS3 Sequence Header.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SequenceHeader {
    /// Profile identifier (0x20 = Main8, 0x22 = Main10, …)
    pub profile: Avs3Profile,
    /// Level identifier
    pub level: u8,
    pub progressive_sequence: bool,
    pub field_coded_sequence: bool,
    pub library_stream_flag: bool,
    pub library_picture_enable_flag: bool,
    /// horizontal_size, luma samples
    pub width: u32,
    /// vertical_size, luma samples
    pub height: u32,
    pub chroma_format: ChromaFormat,
    /// sample_precision (1 = 8-bit, 2 = 10-bit output samples).
    pub sample_precision: u8,
    /// encoding_precision (1 = 8-bit, 2 = 10-bit coding); coded for the 10-bit profiles only,
    /// 1 otherwise.
    pub encoding_precision: u8,
    /// Output bit depth from sample_precision (what FFmpeg's pix_fmt follows).
    pub bit_depth_luma: u8,
    pub bit_depth_chroma: u8,
    /// aspect_ratio code (1 = 1:1 samples, 2 = 4:3, 3 = 16:9, 4 = 2.21:1 display).
    pub aspect_ratio: u8,
    /// The aspect_ratio code as a ratio (0:0 for reserved codes).
    pub sar_width: u16,
    pub sar_height: u16,
    /// Frame rate code (see [`frame_rate_from_code`])
    pub frame_rate_code: u8,
    pub bit_rate_lower: u32,
    pub bit_rate_upper: u32,
    /// bit_rate_upper << 18 | bit_rate_lower, in units of 400 bit/s.
    pub bit_rate: u32,
    pub low_delay: bool,
    pub temporal_id_enable_flag: bool,
    pub bbv_buffer_size: u32,
    pub max_dpb_minus1: u8,
    /// The rest of the header; `None` when the profile is not Main / Main10 (syntax unknown).
    pub tools: Option<SequenceTools>,
}

impl SequenceHeader {
    /// max_dpb_minus1 + 1.
    pub fn max_dpb_size(&self) -> u32 {
        u32::from(self.max_dpb_minus1) + 1
    }

    /// The CTU size in luma samples, when the tools part was read.
    pub fn ctu_size(&self) -> Option<u32> {
        self.tools.as_ref().map(|t| 1u32 << t.log2_max_cu_size)
    }

    /// SAO enabled; `None` when unknown.
    pub fn sample_adaptive_offset_enabled(&self) -> Option<bool> {
        self.tools
            .as_ref()
            .map(|t| t.sample_adaptive_offset_enabled)
    }

    /// ALF (adaptive_leveling_filter_enable_flag) enabled; `None` when unknown.
    pub fn adaptive_loop_filter_enabled(&self) -> Option<bool> {
        self.tools.as_ref().map(|t| t.adaptive_loop_filter_enabled)
    }
}

/// Parse AVS3 Sequence Header from the NAL unit payload.
///
/// `data` should start at the SCI byte (0xB0) and contain all bytes up to
/// the next start code.
pub fn parse_sequence_header(data: &[u8]) -> Result<SequenceHeader> {
    if data.len() < 5 {
        return Err(Avs3Error::TooShort {
            need: 5,
            have: data.len(),
        });
    }

    // Skip SCI byte (data[0] = 0xB0)
    let mut r = BitReader::new(&data[1..]);

    let profile = Avs3Profile::from(r.read_bits(8)? as u8);
    let level = r.read_bits(8)? as u8;
    let progressive_sequence = r.read_flag()?;
    let field_coded_sequence = r.read_flag()?;
    let library_stream_flag = r.read_flag()?;
    let library_picture_enable_flag = r.read_flag()?;
    r.read_bits(1)?; // marker_bit
    let width = r.read_bits(14)?;
    r.read_bits(1)?; // marker_bit
    let height = r.read_bits(14)?;
    let chroma_format = ChromaFormat::from(r.read_bits(2)? as u8);
    let sample_precision = r.read_bits(3)? as u8;
    let encoding_precision = if profile.has_encoding_precision() {
        r.read_bits(3)? as u8
    } else {
        1
    };
    let bit_depth_luma = if sample_precision == 2 { 10 } else { 8 };
    r.read_bits(1)?; // marker_bit
    let aspect_ratio = r.read_bits(4)? as u8;
    let (sar_width, sar_height) = sar_from_code(aspect_ratio);
    let frame_rate_code = r.read_bits(4)? as u8;
    r.read_bits(1)?; // marker_bit
    let bit_rate_lower = r.read_bits(18)?;
    r.read_bits(1)?; // marker_bit
    let bit_rate_upper = r.read_bits(12)?;
    let low_delay = r.read_flag()?;
    let temporal_id_enable_flag = r.read_flag()?;
    r.read_bits(1)?; // marker_bit
    let bbv_buffer_size = r.read_bits(18)?;
    r.read_bits(1)?; // marker_bit
    let max_dpb_minus1 = r.read_bits(4)? as u8;

    let tools = if profile.is_main() {
        Some(parse_tools(
            &mut r,
            u32::from(max_dpb_minus1) + 1,
            low_delay,
        )?)
    } else {
        None
    };

    Ok(SequenceHeader {
        profile,
        level,
        progressive_sequence,
        field_coded_sequence,
        library_stream_flag,
        library_picture_enable_flag,
        width,
        height,
        chroma_format,
        sample_precision,
        encoding_precision,
        bit_depth_luma,
        bit_depth_chroma: bit_depth_luma,
        aspect_ratio,
        sar_width,
        sar_height,
        frame_rate_code,
        bit_rate_lower,
        bit_rate_upper,
        bit_rate: (bit_rate_upper << 18) | bit_rate_lower,
        low_delay,
        temporal_id_enable_flag,
        bbv_buffer_size,
        max_dpb_minus1,
        tools,
    })
}

fn read_rpl_sets(r: &mut BitReader<'_>, max_dpb_size: u32) -> Result<Vec<RefPicList>> {
    let n = r.read_ue()?;
    if n > MAX_RPL_SETS {
        return Err(Avs3Error::InvalidSequenceHeader(format!(
            "num_ref_pic_list_set {n} > {MAX_RPL_SETS}"
        )));
    }
    (0..n).map(|_| read_ref_pic_list(r, max_dpb_size)).collect()
}

fn parse_tools(r: &mut BitReader<'_>, max_dpb_size: u32, low_delay: bool) -> Result<SequenceTools> {
    let rpl1_index_exist_flag = r.read_flag()?;
    let rpl1_same_as_rpl0_flag = r.read_flag()?;
    r.read_bits(1)?; // marker_bit
    let rpls0 = read_rpl_sets(r, max_dpb_size)?;
    let rpls1 = if rpl1_same_as_rpl0_flag {
        rpls0.clone()
    } else {
        read_rpl_sets(r, max_dpb_size)?
    };
    let num_ref_default_active_minus1 = [r.read_ue()?, r.read_ue()?];
    let log2_max_cu_size = r.read_bits(3)? as u8 + 2;
    let log2_min_cu_size = r.read_bits(2)? as u8 + 2;
    let log2_max_part_ratio = r.read_bits(2)? as u8 + 2;
    let max_split_times = r.read_bits(3)? as u8 + 6;
    let log2_min_qt_size = r.read_bits(3)? as u8 + 2;
    let log2_max_bt_size = r.read_bits(3)? as u8 + 2;
    let log2_max_eqt_size = r.read_bits(2)? as u8 + 3;
    r.read_bits(1)?; // marker_bit
    let weight_quant_enable_flag = r.read_flag()?;
    let mut load_seq_weight_quant_data_flag = false;
    let mut seq_wq_matrix = None;
    if weight_quant_enable_flag {
        load_seq_weight_quant_data_flag = r.read_flag()?;
        if load_seq_weight_quant_data_flag {
            seq_wq_matrix = Some(read_wq_matrix(r)?);
        }
    }
    let filter_flags_bit = r.bit_position();
    let secondary_transform_enable_flag = r.read_flag()?;
    let sample_adaptive_offset_enabled = r.read_flag()?;
    let adaptive_loop_filter_enabled = r.read_flag()?;
    let affine_enable_flag = r.read_flag()?;
    let smvd_enable_flag = r.read_flag()?;
    let ipcm_enable_flag = r.read_flag()?;
    let amvr_enable_flag = r.read_flag()?;
    let num_of_hmvp_cand = r.read_bits(4)? as u8;
    let umve_enable_flag = r.read_flag()?;
    let emvr_enable_flag = if amvr_enable_flag && num_of_hmvp_cand != 0 {
        r.read_flag()?
    } else {
        false
    };
    let ipf_enable_flag = r.read_flag()?;
    let tscpm_enable_flag = r.read_flag()?;
    r.read_bits(1)?; // marker_bit
    let dt_intra_enable_flag = r.read_flag()?;
    let log2_max_dt_size = if dt_intra_enable_flag {
        Some(r.read_bits(2)? as u8 + 4)
    } else {
        None
    };
    let position_based_transform_enable_flag = r.read_flag()?;
    let output_reorder_delay = if low_delay { 0 } else { r.read_bits(5)? as u8 };
    let cross_patch_loop_filter_enable_flag = r.read_flag()?;
    let patch_ref_colocated_flag = r.read_flag()?;
    let stable_patch_flag = r.read_flag()?;
    let mut uniform_patch_flag = false;
    let mut patch_size_minus1 = None;
    if stable_patch_flag {
        uniform_patch_flag = r.read_flag()?;
        if uniform_patch_flag {
            r.read_bits(1)?; // marker_bit
            patch_size_minus1 = Some((r.read_ue()?, r.read_ue()?));
        }
    }
    r.read_bits(2)?; // reserved_bits
    r.read_bits(1)?; // marker_bit

    Ok(SequenceTools {
        rpl1_index_exist_flag,
        rpl1_same_as_rpl0_flag,
        rpls: [rpls0, rpls1],
        num_ref_default_active_minus1,
        log2_max_cu_size,
        log2_min_cu_size,
        log2_max_part_ratio,
        max_split_times,
        log2_min_qt_size,
        log2_max_bt_size,
        log2_max_eqt_size,
        weight_quant_enable_flag,
        seq_wq_matrix,
        load_seq_weight_quant_data_flag,
        secondary_transform_enable_flag,
        sample_adaptive_offset_enabled,
        adaptive_loop_filter_enabled,
        affine_enable_flag,
        smvd_enable_flag,
        ipcm_enable_flag,
        amvr_enable_flag,
        num_of_hmvp_cand,
        umve_enable_flag,
        emvr_enable_flag,
        ipf_enable_flag,
        tscpm_enable_flag,
        dt_intra_enable_flag,
        log2_max_dt_size,
        position_based_transform_enable_flag,
        output_reorder_delay,
        cross_patch_loop_filter_enable_flag,
        patch_ref_colocated_flag,
        stable_patch_flag,
        uniform_patch_flag,
        patch_size_minus1,
        filter_flags_bit,
    })
}

/// aspect_ratio code to a (width:height) pair: 1 is square samples, 2..=4 display ratios.
fn sar_from_code(code: u8) -> (u16, u16) {
    match code {
        1 => (1, 1),
        2 => (4, 3),
        3 => (16, 9),
        4 => (221, 100),
        _ => (0, 0), // reserved
    }
}

/// Nominal frame rate from frame_rate_code (FFmpeg `ff_avs3_frame_rate_tab`; uavs3d accepts
/// 1..=13). 0 is forbidden, 14 and 15 reserved.
pub fn frame_rate_from_code(code: u8) -> Option<f64> {
    match code {
        1 => Some(24000.0 / 1001.0),
        2 => Some(24.0),
        3 => Some(25.0),
        4 => Some(30000.0 / 1001.0),
        5 => Some(30.0),
        6 => Some(50.0),
        7 => Some(60000.0 / 1001.0),
        8 => Some(60.0),
        9 => Some(100.0),
        10 => Some(120.0),
        11 => Some(200.0),
        12 => Some(240.0),
        13 => Some(300.0),
        _ => None,
    }
}
