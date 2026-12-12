//! Which codec an Annex B byte stream carries: H.264, H.265 or H.266.
//!
//! The three share the byte stream format (start codes) but not the NAL unit header:
//!
//! | codec | header | fields |
//! |---|---|---|
//! | H.264 (7.3.1) | 1 byte | forbidden_zero_bit(1) nal_ref_idc(2) nal_unit_type(5) |
//! | H.265 (7.3.1.2) | 2 bytes | forbidden_zero_bit(1) nal_unit_type(6) nuh_layer_id(6) nuh_temporal_id_plus1(3) |
//! | H.266 (7.3.1.2) | 2 bytes | forbidden_zero_bit(1) nuh_reserved_zero_bit(1) nuh_layer_id(6) nal_unit_type(5) nuh_temporal_id_plus1(3) |
//!
//! Every NAL unit of the first [`MAX_UNITS`] is read as each of the three headers and rated by
//! how well it fits that codec's semantics ([`Fit`]): reserved types and violated constraints
//! (an H.264 SPS with nal_ref_idc 0, an H.265 IRAP picture with TemporalId > 0, an H.266 header
//! with the reserved bit set) count against the codec, a parameter set whose first payload bytes
//! hold values only that codec's parameter set has (an H.264 profile_idc, the H.265 VPS
//! `vps_reserved_0xffff_16bits`) counts strongly for it. One NAL unit can read plausibly as two
//! codecs (H.265 `00 01`, TRAIL_N of layer 0, is also H.266 TRAIL of layer 0), so the decision
//! is on the sum over many units, and only a clear lead names a codec.

use super::find_nal_ranges;
use crate::Codec;

/// The NAL units looked at: parameter sets come first in a stream, and a few dozen slices after
/// them settle a stream without them (one cut out of the middle).
pub const MAX_UNITS: usize = 64;

/// Bytes looked at, so that a multi-GB file costs no more than a small one.
pub const MAX_BYTES: usize = 1 << 20;

/// Points a codec must have, and must lead the next one by, to be named: one parameter set that
/// only it can have ([`Fit::Defines`]), or three units that fit it and not the other.
pub const MIN_LEAD: i32 = 3;

/// How well one NAL unit fits one codec's NAL unit header semantics.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fit {
    /// A forbidden bit, a reserved type, or a constraint on the header the unit breaks.
    Contradicts,
    /// Allowed but says nothing: unspecified types, and rare ones that collide with common
    /// units of another codec (H.264 data partitions and SVC/MVC units read as H.265 slices).
    Unknown,
    /// A common unit type that obeys the header constraints.
    Fits,
    /// A parameter set whose first payload bytes hold values only this codec's has.
    Defines,
}

impl Fit {
    fn points(self) -> i32 {
        match self {
            Fit::Contradicts => -3,
            Fit::Unknown => 0,
            Fit::Fits => 1,
            Fit::Defines => 3,
        }
    }
}

/// The codecs [`detect_codec`] tells apart, in the order of [`Scores`].
pub const CANDIDATES: [Codec; 3] = [Codec::Avc, Codec::Hevc, Codec::Vvc];

/// Points per codec of [`CANDIDATES`].
pub type Scores = [i32; 3];

/// The codec of an Annex B byte stream, `None` when the NAL unit headers do not single one out
/// (no NAL units, too few, garbage, or as good a fit for two codecs).
pub fn detect_codec(data: &[u8]) -> Option<Codec> {
    decide(score(data))
}

/// The points [`detect_codec`] decides on.
pub fn score(data: &[u8]) -> Scores {
    let window = &data[..data.len().min(MAX_BYTES)];
    let cut = window.len() < data.len();
    let mut scores = [0; 3];
    for unit in find_nal_ranges(window)
        .into_iter()
        // a unit cut by the window is not looked at: its end is not its end
        .filter(|unit| !(cut && unit.end == window.len()))
        .take(MAX_UNITS)
    {
        let nal = &window[unit.start..unit.end];
        for (points, fit) in scores
            .iter_mut()
            .zip([avc_fit(nal), hevc_fit(nal), vvc_fit(nal)])
        {
            *points += fit.points();
        }
    }
    scores
}

/// The codec with the most points, if it has at least [`MIN_LEAD`] and leads every other one by
/// at least as many.
pub fn decide(scores: Scores) -> Option<Codec> {
    let (best, &top) = scores
        .iter()
        .enumerate()
        .max_by_key(|&(_, points)| points)?;
    let clear = top >= MIN_LEAD
        && scores
            .iter()
            .enumerate()
            .all(|(i, &points)| i == best || top - points >= MIN_LEAD);
    clear.then_some(CANDIDATES[best])
}

/// profile_idc values of H.264 Annex A, G, H, I, J.
const AVC_PROFILES: [u8; 17] = [
    44, 66, 77, 83, 86, 88, 100, 110, 118, 122, 128, 134, 135, 138, 139, 144, 244,
];

/// `nal` read as an H.264 NAL unit (7.3.1, 7.4.1, Table 7-1).
pub fn avc_fit(nal: &[u8]) -> Fit {
    let Some(&b0) = nal.first() else {
        return Fit::Contradicts;
    };
    if b0 & 0x80 != 0 {
        return Fit::Contradicts;
    }
    let ref_idc = (b0 >> 5) & 3;
    match b0 & 0x1F {
        // nal_ref_idc shall not be 0 for an SPS, a PPS or an IDR slice (7.4.1)
        7 | 8 | 5 if ref_idc == 0 => Fit::Contradicts,
        // SPS: profile_idc, then constraint_set0..5_flag and reserved_zero_2bits (7.3.2.1.1)
        7 if nal.len() >= 3 && AVC_PROFILES.contains(&nal[1]) && nal[2] & 3 == 0 => Fit::Defines,
        // AUD: primary_pic_type(3) and the stop bit, nothing else (7.3.2.4)
        9 if ref_idc == 0 && nal.len() == 2 && nal[1] & 0x1F == 0x10 => Fit::Defines,
        1 | 5 | 7 | 8 => Fit::Fits,
        // nal_ref_idc shall be 0 for SEI, AUD, end of sequence / stream, filler data (7.4.1)
        6 | 9..=12 if ref_idc != 0 => Fit::Contradicts,
        6 | 9..=12 => Fit::Fits,
        17 | 18 | 22 | 23 => Fit::Contradicts,
        // 2..=4 data partitions, 13..=16, 19..=21 extensions; 0, 24..=31 unspecified
        _ => Fit::Unknown,
    }
}

/// `nal` read as an H.265 NAL unit (7.3.1.2, 7.4.2.2, Table 7-1).
pub fn hevc_fit(nal: &[u8]) -> Fit {
    let [b0, b1, ..] = *nal else {
        return Fit::Contradicts;
    };
    let tid_plus1 = b1 & 7;
    if b0 & 0x80 != 0 || tid_plus1 == 0 {
        return Fit::Contradicts;
    }
    let base_layer = b0 & 1 == 0 && b1 >> 3 == 0;
    let tid0 = tid_plus1 == 1;
    let on_base_layer = if base_layer { Fit::Fits } else { Fit::Unknown };
    match (b0 >> 1) & 0x3F {
        10..=15 | 22..=31 | 41..=47 => Fit::Contradicts,
        // IRAP pictures, VPS, SPS, end of sequence / bitstream have TemporalId 0; the VPS is
        // on layer 0
        16..=21 | 32 | 33 | 36 | 37 if !tid0 => Fit::Contradicts,
        32 if !base_layer => Fit::Contradicts,
        // VPS: vps_reserved_0xffff_16bits after the first 16 bits (7.3.2.1)
        32 if nal.len() >= 6 && nal[4] == 0xFF && nal[5] == 0xFF => Fit::Defines,
        // SPS of layer 0: general_profile_space 0 and a general_profile_idc of Annex A
        // (1..=11) after sps_video_parameter_set_id, sps_max_sub_layers_minus1 (< 7) and
        // sps_temporal_id_nesting_flag (7.3.2.2.1, 7.3.3)
        33 if base_layer
            && nal.len() >= 4
            && (nal[2] >> 1) & 7 != 7
            && nal[3] >> 6 == 0
            && (1..=11).contains(&(nal[3] & 0x1F)) =>
        {
            Fit::Defines
        }
        32 => Fit::Fits,
        48..=63 => Fit::Unknown,
        _ => on_base_layer,
    }
}

/// `nal` read as an H.266 NAL unit (7.3.1.2, 7.4.2.2, Table 5).
pub fn vvc_fit(nal: &[u8]) -> Fit {
    let [b0, b1, ..] = *nal else {
        return Fit::Contradicts;
    };
    let tid_plus1 = b1 & 7;
    if b0 & 0xC0 != 0 || tid_plus1 == 0 {
        return Fit::Contradicts;
    }
    let base_layer = b0 & 0x3F == 0;
    let tid0 = tid_plus1 == 1;
    match b1 >> 3 {
        // RSV_VCL_4..6, RSV_IRAP_11, RSV_NVCL_26, 27
        4..=6 | 11 | 26 | 27 => Fit::Contradicts,
        // IRAP pictures, OPI, DCI, VPS, SPS, end of sequence / bitstream have TemporalId 0
        7..=9 | 12..=15 | 21 | 22 if !tid0 => Fit::Contradicts,
        // VPS: vps_video_parameter_set_id is greater than 0 (7.4.3.3)
        14 if nal.len() >= 3 && nal[2] >> 4 != 0 => Fit::Defines,
        // SPS of layer 0: sps_max_sublayers_minus1 < 7 and sps_log2_ctu_size_minus5 <= 2 after
        // sps_seq_parameter_set_id and sps_video_parameter_set_id (7.3.2.4)
        15 if base_layer && nal.len() >= 4 && nal[3] >> 5 != 7 && (nal[3] >> 1) & 3 != 3 => {
            Fit::Defines
        }
        28..=31 => Fit::Unknown,
        _ if base_layer => Fit::Fits,
        _ => Fit::Unknown,
    }
}

#[cfg(test)]
#[path = "detect_test.rs"]
mod tests;
