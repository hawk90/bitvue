//! Hand-written RBSPs for the unit tests: a bit writer, a minimal SPS and PPS, and a NAL unit
//! around a payload, for the syntax no clip in test_data reaches.

use crate::nal::{NalUnit, NalUnitHeader, NalUnitType};

/// Bits of a hand-written RBSP.
#[derive(Default, Clone)]
pub(crate) struct Bits(pub(crate) Vec<bool>);

impl Bits {
    /// `n` bits of `v`, MSB first: u(n).
    pub(crate) fn u(&mut self, n: u32, v: u64) -> &mut Self {
        self.0.extend((0..n).rev().map(|i| (v >> i) & 1 == 1));
        self
    }

    /// ue(v) (9.1).
    pub(crate) fn ue(&mut self, v: u64) -> &mut Self {
        let len = 64 - (v + 1).leading_zeros();
        self.u(len - 1, 0).u(len, v + 1)
    }

    /// se(v) (9.1.1).
    pub(crate) fn se(&mut self, v: i64) -> &mut Self {
        self.ue(if v > 0 {
            2 * v as u64 - 1
        } else {
            (-2 * v) as u64
        })
    }

    /// A bit string written as '0'/'1' characters (VLC code words).
    pub(crate) fn code(&mut self, word: &str) -> &mut Self {
        self.0.extend(word.chars().map(|c| c == '1'));
        self
    }

    /// The bytes with rbsp_trailing_bits (a 1, then 0s to the byte boundary).
    pub(crate) fn finish(&mut self) -> Vec<u8> {
        self.0.push(true);
        self.bytes()
    }

    /// The bytes as written, the last one padded with 0s.
    pub(crate) fn bytes(&self) -> Vec<u8> {
        let mut bits = self.0.clone();
        while !bits.len().is_multiple_of(8) {
            bits.push(false);
        }
        bits.chunks(8)
            .map(|c| c.iter().fold(0, |acc, &b| (acc << 1) | u8::from(b)))
            .collect()
    }
}

/// Baseline SPS 0 of `width_mbs` x `height_mbs` frame macroblocks: log2_max_frame_num 4, POC
/// type 2, one reference frame, no cropping, no VUI.
pub(crate) fn baseline_sps(width_mbs: u64, height_mbs: u64) -> Vec<u8> {
    let mut b = Bits::default();
    b.u(8, 66).u(8, 0).u(8, 30).ue(0);
    b.ue(0).ue(2).ue(1).u(1, 0);
    b.ue(width_mbs - 1)
        .ue(height_mbs - 1)
        .u(1, 1)
        .u(1, 1)
        .u(1, 0)
        .u(1, 0);
    b.finish()
}

/// The PPS fields the tests vary; the rest are 0 (one slice group, pic_init_qp 26, no
/// deblocking control, no redundant_pic_cnt, no 8x8 transform).
#[derive(Default, Clone, Copy)]
pub(crate) struct PpsFields {
    pub(crate) cabac: bool,
    pub(crate) num_ref_idx_l0_minus1: u64,
    pub(crate) num_ref_idx_l1_minus1: u64,
    pub(crate) weighted_pred: bool,
    pub(crate) weighted_bipred_idc: u64,
    pub(crate) deblocking_filter_control: bool,
}

/// PPS 0 of SPS 0 with `f`.
pub(crate) fn pps(f: PpsFields) -> Vec<u8> {
    let mut b = Bits::default();
    b.ue(0).ue(0).u(1, u64::from(f.cabac)).u(1, 0).ue(0);
    b.ue(f.num_ref_idx_l0_minus1).ue(f.num_ref_idx_l1_minus1);
    b.u(1, u64::from(f.weighted_pred))
        .u(2, f.weighted_bipred_idc);
    b.se(0).se(0).se(0);
    b.u(1, u64::from(f.deblocking_filter_control))
        .u(1, 0)
        .u(1, 0);
    b.finish()
}

/// A NAL unit of `nal_unit_type` and `nal_ref_idc` holding `payload` (already an RBSP).
pub(crate) fn nal(nal_unit_type: NalUnitType, nal_ref_idc: u8, payload: Vec<u8>) -> NalUnit {
    NalUnit {
        header: NalUnitHeader {
            forbidden_zero_bit: false,
            nal_ref_idc,
            nal_unit_type,
        },
        offset: 0,
        size: payload.len() + 1,
        payload,
        raw_payload: Vec::new(),
    }
}
