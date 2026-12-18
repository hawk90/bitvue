//! scaling_list_data() (ITU-T H.265 7.3.4, semantics 7.4.5).

use crate::bitreader::BitReader;
use crate::error::{HevcError, Result};
use serde::{Deserialize, Serialize};

/// Scaling lists as coded: `lists[sizeId][matrixId]` (sizeId 3 has matrixId 0 and 3 only; the
/// others stay empty) and the DC values for 16x16 and 32x32.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScalingListData {
    /// ScalingList[sizeId][matrixId][i] in coding (up-right diagonal) order: 16 coefficients for
    /// sizeId 0, 64 otherwise.
    pub lists: [[Vec<u8>; 6]; 4],
    /// scaling_list_dc_coef_minus8 + 8 for sizeId 2 and 3 (16 where not coded).
    pub dc: [[u8; 6]; 2],
    /// scaling_list_pred_mode_flag[sizeId][matrixId] (false where not coded).
    #[serde(default)]
    pub pred_mode_flag: [[bool; 6]; 4],
    /// scaling_list_pred_matrix_id_delta[sizeId][matrixId] (coded when pred_mode_flag is 0).
    #[serde(default)]
    pub pred_matrix_id_delta: [[u8; 6]; 4],
}

/// Default lists of Table 7-5 / 7-6 in coding order.
fn default_list(size_id: usize, matrix_id: usize) -> Vec<u8> {
    const INTRA: [u8; 64] = [
        16, 16, 16, 16, 16, 16, 16, 16, 16, 16, 17, 16, 17, 16, 17, 18, 17, 18, 18, 17, 18, 21, 19,
        20, 21, 20, 19, 21, 24, 22, 22, 24, 24, 22, 22, 24, 25, 25, 27, 30, 27, 25, 25, 29, 31, 35,
        35, 31, 29, 36, 41, 44, 41, 36, 47, 54, 54, 47, 65, 70, 65, 88, 88, 115,
    ];
    const INTER: [u8; 64] = [
        16, 16, 16, 16, 16, 16, 16, 16, 16, 16, 17, 17, 17, 17, 17, 18, 18, 18, 18, 18, 18, 20, 20,
        20, 20, 20, 20, 20, 24, 24, 24, 24, 24, 24, 24, 24, 25, 25, 25, 25, 25, 25, 25, 28, 28, 28,
        28, 28, 28, 33, 33, 33, 33, 33, 41, 41, 41, 41, 54, 54, 54, 71, 71, 91,
    ];
    match (size_id, matrix_id) {
        (0, _) => vec![16; 16],
        (_, 0..=2) => INTRA.to_vec(),
        _ => INTER.to_vec(),
    }
}

/// Parse scaling_list_data().
pub fn parse_scaling_list_data(reader: &mut BitReader) -> Result<ScalingListData> {
    let mut data = ScalingListData {
        dc: [[16; 6]; 2],
        ..ScalingListData::default()
    };
    for size_id in 0..4 {
        let step = if size_id == 3 { 3 } else { 1 };
        for matrix_id in (0..6).step_by(step) {
            let pred_mode = reader.read_bit()?;
            data.pred_mode_flag[size_id][matrix_id] = pred_mode;
            if !pred_mode {
                // scaling_list_pred_matrix_id_delta: 0..=matrixId (0..=matrixId / 3 for sizeId 3).
                // 0 means the default list, otherwise a copy of refMatrixId (7-42).
                let delta = reader.read_ue()? as usize;
                let max = matrix_id / step;
                if delta > max {
                    return Err(HevcError::InvalidData(format!(
                        "scaling_list_pred_matrix_id_delta[{}][{}] {} exceeds maximum {}",
                        size_id, matrix_id, delta, max
                    )));
                }
                data.pred_matrix_id_delta[size_id][matrix_id] = delta as u8;
                if delta == 0 {
                    data.lists[size_id][matrix_id] = default_list(size_id, matrix_id);
                } else {
                    let ref_id = matrix_id - delta * step;
                    data.lists[size_id][matrix_id] = data.lists[size_id][ref_id].clone();
                    if size_id > 1 {
                        data.dc[size_id - 2][matrix_id] = data.dc[size_id - 2][ref_id];
                    }
                }
            } else {
                let coef_num = if size_id == 0 { 16 } else { 64 };
                let mut next = 8i32;
                if size_id > 1 {
                    let dc_minus8 = reader.read_se()?;
                    if !(-7..=247).contains(&dc_minus8) {
                        return Err(HevcError::InvalidData(format!(
                            "scaling_list_dc_coef_minus8[{}][{}] {} outside -7..=247",
                            size_id - 2,
                            matrix_id,
                            dc_minus8
                        )));
                    }
                    next = dc_minus8 + 8;
                    data.dc[size_id - 2][matrix_id] = next as u8;
                }
                let mut list = Vec::with_capacity(coef_num);
                for _ in 0..coef_num {
                    let delta = reader.read_se()?;
                    if !(-128..=127).contains(&delta) {
                        return Err(HevcError::InvalidData(format!(
                            "scaling_list_delta_coef {} outside -128..=127",
                            delta
                        )));
                    }
                    next = (next + delta + 256).rem_euclid(256);
                    if next == 0 {
                        return Err(HevcError::InvalidData(
                            "scaling list coefficient 0 (ScalingList shall be greater than 0)"
                                .to_string(),
                        ));
                    }
                    list.push(next as u8);
                }
                data.lists[size_id][matrix_id] = list;
            }
        }
    }
    Ok(data)
}
