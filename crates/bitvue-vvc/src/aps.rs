//! `adaptation_parameter_set_rbsp()` (H.266 7.3.2.6) with `alf_data()` (7.3.2.18): the ALF
//! APS fields `coding_tree_unit()` depends on.

use crate::bitreader::BitReader;
use crate::error::{Result, VvcError};
use serde::{Deserialize, Serialize};

/// `aps_params_type` ALF_APS (Table 6).
pub const ALF_APS: u8 = 0;

/// An ALF APS: its id and the filter counts `coding_tree_unit()` reads with (7.3.11.2).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AlfAps {
    pub aps_adaptation_parameter_set_id: u8,
    pub aps_chroma_present_flag: bool,
    pub alf_luma_filter_signal_flag: bool,
    pub alf_chroma_filter_signal_flag: bool,
    pub alf_cc_cb_filter_signal_flag: bool,
    pub alf_cc_cr_filter_signal_flag: bool,
    pub alf_luma_num_filters_signalled_minus1: u32,
    /// 0 when not signalled (7.4.3.18).
    pub alf_chroma_num_alt_filters_minus1: u32,
    pub alf_cc_cb_filters_signalled_minus1: u32,
    pub alf_cc_cr_filters_signalled_minus1: u32,
}

fn coeffs(r: &mut BitReader, filters: u32, taps: u32, name: &str) -> Result<()> {
    for _ in 0..filters {
        for _ in 0..taps {
            if r.read_ue_in(name, 0, 128)? > 0 {
                r.read_bit()?;
            }
        }
    }
    Ok(())
}

fn cc_coeffs(r: &mut BitReader, filters: u32) -> Result<()> {
    for _ in 0..filters {
        for _ in 0..7 {
            if r.read_bits(3)? > 0 {
                r.read_bit()?;
            }
        }
    }
    Ok(())
}

/// The ALF APS in an APS RBSP; `Ok(None)` for the LMCS and scaling list types.
pub fn parse_alf_aps(rbsp: &[u8]) -> Result<Option<AlfAps>> {
    read_alf_aps(&mut BitReader::new(rbsp))
}

/// [`parse_alf_aps`] from `r`, which is left after the last ALF syntax element read.
fn read_alf_aps(r: &mut BitReader) -> Result<Option<AlfAps>> {
    let aps_params_type = r.read_bits(3)? as u8;
    let id = r.read_bits(5)? as u8;
    let chroma = r.read_bit()?;
    if aps_params_type != ALF_APS {
        return Ok(None);
    }
    if id > 7 {
        return Err(VvcError::InvalidData(format!(
            "ALF aps_adaptation_parameter_set_id {id} is not in 0..=7"
        )));
    }
    let mut a = AlfAps {
        aps_adaptation_parameter_set_id: id,
        aps_chroma_present_flag: chroma,
        alf_luma_filter_signal_flag: r.read_bit()?,
        ..AlfAps::default()
    };
    if chroma {
        a.alf_chroma_filter_signal_flag = r.read_bit()?;
        a.alf_cc_cb_filter_signal_flag = r.read_bit()?;
        a.alf_cc_cr_filter_signal_flag = r.read_bit()?;
    }
    if !a.alf_luma_filter_signal_flag
        && !a.alf_chroma_filter_signal_flag
        && !a.alf_cc_cb_filter_signal_flag
        && !a.alf_cc_cr_filter_signal_flag
    {
        return Err(VvcError::InvalidData(
            "ALF APS signals no filter (7.4.3.18)".to_string(),
        ));
    }
    if a.alf_luma_filter_signal_flag {
        let clip = r.read_bit()?;
        a.alf_luma_num_filters_signalled_minus1 =
            r.read_ue_in("alf_luma_num_filters_signalled_minus1", 0, 24)?;
        let n = a.alf_luma_num_filters_signalled_minus1;
        if n > 0 {
            let bits = (n + 1).next_power_of_two().trailing_zeros() as u8;
            for _ in 0..25 {
                r.read_u_in("alf_luma_coeff_delta_idx", bits, 0, n)?;
            }
        }
        coeffs(r, n + 1, 12, "alf_luma_coeff_abs")?;
        if clip {
            for _ in 0..(n + 1) * 12 {
                r.read_bits(2)?;
            }
        }
    }
    if a.alf_chroma_filter_signal_flag {
        let clip = r.read_bit()?;
        a.alf_chroma_num_alt_filters_minus1 =
            r.read_ue_in("alf_chroma_num_alt_filters_minus1", 0, 7)?;
        for _ in 0..=a.alf_chroma_num_alt_filters_minus1 {
            coeffs(r, 1, 6, "alf_chroma_coeff_abs")?;
            if clip {
                r.read_bits(12)?;
            }
        }
    }
    if a.alf_cc_cb_filter_signal_flag {
        a.alf_cc_cb_filters_signalled_minus1 =
            r.read_ue_in("alf_cc_cb_filters_signalled_minus1", 0, 3)?;
        cc_coeffs(r, a.alf_cc_cb_filters_signalled_minus1 + 1)?;
    }
    if a.alf_cc_cr_filter_signal_flag {
        a.alf_cc_cr_filters_signalled_minus1 =
            r.read_ue_in("alf_cc_cr_filters_signalled_minus1", 0, 3)?;
        cc_coeffs(r, a.alf_cc_cr_filters_signalled_minus1 + 1)?;
    }
    Ok(Some(a))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// MSB-first bit writer for hand-built APSs.
    #[derive(Default)]
    struct W(Vec<bool>);
    impl W {
        fn u(&mut self, v: u32, n: u32) -> &mut Self {
            for i in (0..n).rev() {
                self.0.push(i < 32 && v >> i & 1 == 1);
            }
            self
        }
        fn ue(&mut self, v: u32) -> &mut Self {
            let len = 32 - (v + 1).leading_zeros();
            self.u(0, len - 1).u(v + 1, len)
        }
        fn bytes(&mut self) -> Vec<u8> {
            self.0.push(true);
            while !self.0.len().is_multiple_of(8) {
                self.0.push(false);
            }
            self.0
                .chunks(8)
                .map(|c| c.iter().fold(0, |a, &b| a << 1 | u8::from(b)))
                .collect()
        }
    }

    /// A chroma + CC-ALF APS: luma with 2 filters and clipping, 3 alternative chroma filters
    /// with clipping, 2 Cb and 4 Cr CC filters (non-zero coefficients with their sign); the
    /// counts come back and exactly the written bits are read (a wrong count or a sign read
    /// for the wrong coefficients ends the read elsewhere).
    #[test]
    fn alf_aps_counts() {
        let mut w = W::default();
        w.u(ALF_APS.into(), 3).u(5, 5).u(1, 1);
        w.u(1, 1).u(1, 1).u(1, 1).u(1, 1);
        // luma: clip, 2 filters, 25 one-bit delta idx, 2x12 coefficients (abs 1 + sign).
        w.u(1, 1).ue(1);
        for i in 0..25 {
            w.u(i % 2, 1);
        }
        for _ in 0..24 {
            w.ue(1).u(1, 1);
        }
        w.u(0, 2 * 12 * 2);
        // chroma: clip, 3 alternatives, each 6 zero coefficients + 6 clip idx.
        w.u(1, 1).ue(2);
        for _ in 0..3 {
            for _ in 0..6 {
                w.ue(0);
            }
            w.u(0, 12);
        }
        // CC Cb: 2 filters, CC Cr: 4 filters; coefficients abs 0 (no sign) two times in three,
        // otherwise abs 3 with a sign bit.
        for filters in [2, 4] {
            w.ue(filters - 1);
            for k in 0..filters * 7 {
                if k % 3 != 0 {
                    w.u(0, 3);
                } else {
                    w.u(3, 3).u(k % 4 / 2, 1);
                }
            }
        }
        let bits = w.0.len() as u64;
        let data = w.bytes();
        let mut r = BitReader::new(&data);
        let a = read_alf_aps(&mut r).unwrap().unwrap();
        assert_eq!(r.position(), bits);
        assert_eq!(a, parse_alf_aps(&data).unwrap().unwrap());
        assert!(a.aps_chroma_present_flag);
        assert_eq!(a.aps_adaptation_parameter_set_id, 5);
        assert_eq!(a.alf_luma_num_filters_signalled_minus1, 1);
        assert_eq!(a.alf_chroma_num_alt_filters_minus1, 2);
        assert_eq!(a.alf_cc_cb_filters_signalled_minus1, 1);
        assert_eq!(a.alf_cc_cr_filters_signalled_minus1, 3);
    }

    #[test]
    fn other_types_and_bad_aps() {
        // LMCS (1) and scaling list (2) APSs carry no ALF data.
        assert_eq!(parse_alf_aps(&[0b0010_0000, 0x80]).unwrap(), None);
        assert_eq!(parse_alf_aps(&[0b0100_0000, 0x80]).unwrap(), None);
        // An ALF APS id above 7, an ALF APS without any filter, and truncation.
        assert!(parse_alf_aps(&[0b0000_1000, 0x80]).is_err());
        assert!(parse_alf_aps(&[0b0000_0000, 0b0000_0000]).is_err());
        assert!(parse_alf_aps(&[0b0000_0000]).is_err());
        // Luma only, no chroma: chroma counts stay 0.
        let mut w = W::default();
        w.u(0, 3).u(1, 5).u(0, 1).u(1, 1).u(0, 1).ue(0);
        for _ in 0..12 {
            w.ue(0);
        }
        let full = w.bytes();
        let a = parse_alf_aps(&full).unwrap().unwrap();
        assert!(!a.aps_chroma_present_flag && a.alf_luma_filter_signal_flag);
        assert_eq!(a.alf_chroma_num_alt_filters_minus1, 0);
        // The same APS cut anywhere before its last byte fails, never panics.
        for n in 0..full.len() - 1 {
            assert!(parse_alf_aps(&full[..n]).is_err(), "length {n}");
        }
    }
}
