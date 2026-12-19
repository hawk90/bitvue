//! JPEG XS nonlinearity marker (NLT, 0xFF16).
//!
//! Layout as SVT-JPEG-XS `ParseHeader.c` `get_nonlinearity` reads it (#853; FFmpeg does not parse
//! NLT): Tnlt u8, then
//!
//! | Tnlt | parameters                                   |
//! |------|----------------------------------------------|
//! | 1    | quadratic: sigma u1, alpha u15               |
//! | 2    | extended: T1 u32, T2 u32, E u8               |
//!
//! One NLT applies to every component.

use crate::error::{JpegXsError, Result};
use serde::{Deserialize, Serialize};

/// Nonlinearity type and parameters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum NltType {
    /// Tnlt = 1.
    Quadratic { sigma: bool, alpha: u16 },
    /// Tnlt = 2.
    Extended { t1: u32, t2: u32, e: u8 },
    /// Any other Tnlt.
    Unknown(u8),
}

/// Parsed NLT marker payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NltParams {
    pub nlt_type: NltType,
}

/// Parse an NLT marker payload (the bytes after Lnlt).
pub fn parse_nlt(data: &[u8]) -> Result<NltParams> {
    let (&tnlt, rest) = data.split_first().ok_or(JpegXsError::UnexpectedEof(0))?;
    let nlt_type = match tnlt {
        1 => {
            let [a, b, ..] = *rest else {
                return Err(JpegXsError::UnexpectedEof(data.len()));
            };
            let v = u16::from_be_bytes([a, b]);
            NltType::Quadratic {
                sigma: v >> 15 != 0,
                alpha: v & 0x7FFF,
            }
        }
        2 => {
            if rest.len() < 9 {
                return Err(JpegXsError::UnexpectedEof(data.len()));
            }
            NltType::Extended {
                t1: u32::from_be_bytes([rest[0], rest[1], rest[2], rest[3]]),
                t2: u32::from_be_bytes([rest[4], rest[5], rest[6], rest[7]]),
                e: rest[8],
            }
        }
        other => NltType::Unknown(other),
    };
    Ok(NltParams { nlt_type })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quadratic() {
        let p = parse_nlt(&[1, 0x80, 0x05]).unwrap();
        assert_eq!(
            p.nlt_type,
            NltType::Quadratic {
                sigma: true,
                alpha: 5
            }
        );
        let p = parse_nlt(&[1, 0x7F, 0xFF]).unwrap();
        assert_eq!(
            p.nlt_type,
            NltType::Quadratic {
                sigma: false,
                alpha: 0x7FFF
            }
        );
        assert!(parse_nlt(&[1, 0x80]).is_err());
    }

    #[test]
    fn extended() {
        let p = parse_nlt(&[2, 0, 0, 1, 0, 0x12, 0x34, 0x56, 0x78, 9]).unwrap();
        assert_eq!(
            p.nlt_type,
            NltType::Extended {
                t1: 256,
                t2: 0x1234_5678,
                e: 9
            }
        );
        assert!(parse_nlt(&[2, 0, 0, 1, 0, 0x12, 0x34, 0x56, 0x78]).is_err());
    }

    #[test]
    fn unknown_and_empty() {
        assert_eq!(parse_nlt(&[0]).unwrap().nlt_type, NltType::Unknown(0));
        assert_eq!(parse_nlt(&[3, 1]).unwrap().nlt_type, NltType::Unknown(3));
        assert!(parse_nlt(&[]).is_err());
    }
}
