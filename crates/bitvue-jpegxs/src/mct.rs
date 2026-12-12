//! JPEG XS colour transform: Cpih in the picture header and the CTS marker (0xFF18).
//!
//! JPEG XS has no separate MCT marker. The transform is Cpih (PIH): 0 none, 1 reversible colour
//! transform (RCT), 3 star-tetrix, whose parameters are in CTS. CTS layout as SVT-JPEG-XS
//! `ParseHeader.c` `get_cts` reads it (#853): reserved u4, Cf u4, e1 u4, e2 u4.

use crate::error::{JpegXsError, Result};

/// Colour transform (Cpih).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MctType {
    /// Cpih = 0.
    None,
    /// Cpih = 1: reversible colour transform.
    Rct,
    /// Cpih = 3: star-tetrix transform (parameters in CTS).
    StarTetrix,
    /// Any other Cpih.
    Unknown(u8),
}

impl From<u8> for MctType {
    fn from(cpih: u8) -> Self {
        match cpih {
            0 => MctType::None,
            1 => MctType::Rct,
            3 => MctType::StarTetrix,
            other => MctType::Unknown(other),
        }
    }
}

/// Star-tetrix parameters (CTS).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CtsParams {
    /// Colour transformation type (Cf).
    pub cf: u8,
    /// Exponent of the first chroma component (e1).
    pub e1: u8,
    /// Exponent of the second chroma component (e2).
    pub e2: u8,
}

/// Colour transform of a picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MctParams {
    pub mct_type: MctType,
    /// CTS, present with Cpih = 3.
    pub cts: Option<CtsParams>,
}

/// Parse a CTS marker payload (the bytes after Lcts).
pub fn parse_cts(data: &[u8]) -> Result<CtsParams> {
    let [a, b, ..] = *data else {
        return Err(JpegXsError::UnexpectedEof(data.len()));
    };
    Ok(CtsParams {
        cf: a & 0x0F,
        e1: b >> 4,
        e2: b & 0x0F,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpih_values() {
        assert_eq!(MctType::from(0), MctType::None);
        assert_eq!(MctType::from(1), MctType::Rct);
        assert_eq!(MctType::from(2), MctType::Unknown(2));
        assert_eq!(MctType::from(3), MctType::StarTetrix);
        assert_eq!(MctType::from(15), MctType::Unknown(15));
    }

    #[test]
    fn cts() {
        assert_eq!(
            parse_cts(&[0xF3, 0x5A]).unwrap(),
            CtsParams {
                cf: 3,
                e1: 5,
                e2: 10
            }
        );
        assert!(parse_cts(&[0x03]).is_err());
    }
}
