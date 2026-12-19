//! JPEG XS frame extraction from a raw codestream.

use crate::error::Result;
use crate::marker::{markers, scan_markers};
use crate::mct::{parse_cts, MctType};
use crate::nlt::{parse_nlt, NltParams, NltType};
use crate::picture_header::{
    parse_cdt, parse_pih, precinct_geometry, ComponentInfo, PictureHeader,
};
use serde::{Deserialize, Serialize};

/// Extracted JPEG XS frame metadata.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JpegXsFrame {
    /// Frame index (0-based).
    pub frame_index: usize,
    /// Frame width in pixels.
    pub width: u32,
    /// Frame height in pixels.
    pub height: u32,
    /// Number of colour components (Nc).
    pub num_comps: u8,
    /// Bit depth of the first component (CDT Bc), 0 without a CDT.
    pub bit_depth: u8,
    /// Number of horizontal wavelet decomposition levels.
    pub decomp_h: u8,
    /// Number of vertical wavelet decomposition levels.
    pub decomp_v: u8,
    /// Number of precinct columns.
    pub precinct_cols: u32,
    /// Number of precinct rows.
    pub precinct_rows: u32,
    /// Precinct width in pixels.
    pub precinct_width: u32,
    /// Precinct height in pixels.
    pub precinct_height: u32,
    /// Coded bits per pixel × 1000: codestream bytes × 8000 / (width × height).
    pub bpp_x1000: u32,
    /// Profile (PIH Ppih).
    pub profile: u16,
    /// Level and sublevel (PIH Plev).
    pub level: u16,
    /// Colour transform from PIH Cpih: "None", "Rct", "StarTetrix" or "Unknown(n)".
    pub mct_type: String,
    /// Whether NLT is present.
    pub nlt_present: bool,
    /// Tnlt and its parameters, from the NLT segment; `None` without one (or with one that does
    /// not parse).
    pub nlt: Option<NltType>,
    /// Byte offset of the SOC marker in the input buffer.
    pub offset: usize,
    /// Total byte size of this frame (SOC to EOC inclusive).
    pub size: usize,
    /// Number of slices, ceil(height / (Hsl × 2^Nly)).
    pub num_slices: usize,
}

/// Result of extracting JPEG XS frames from a buffer.
pub struct ExtractResult {
    pub frames: Vec<JpegXsFrame>,
    pub parse_errors: usize,
}

/// Header of the codestream being walked.
#[derive(Default)]
struct Pending {
    soc: usize,
    pih: Option<PictureHeader>,
    components: Vec<ComponentInfo>,
    nlt: Option<NltParams>,
}

fn frame_of(p: &Pending, frame_index: usize, end: usize) -> Option<JpegXsFrame> {
    let pih = p.pih.as_ref()?;
    let max_sx = p.components.iter().map(|c| c.sx).max().unwrap_or(1);
    let geom = precinct_geometry(pih, max_sx);
    let size = end - p.soc;
    let pixels = u64::from(pih.width) * u64::from(pih.height);
    let bpp_x1000 = (size as u64 * 8000)
        .checked_div(pixels)
        .map_or(0, |v| u32::try_from(v).unwrap_or(u32::MAX));
    let mct_type = MctType::from(pih.colour_transform);
    Some(JpegXsFrame {
        frame_index,
        width: pih.width,
        height: pih.height,
        num_comps: pih.num_comps,
        bit_depth: p.components.first().map_or(0, |c| c.bit_depth),
        decomp_h: pih.decomp.horizontal,
        decomp_v: pih.decomp.vertical,
        precinct_cols: geom.map_or(0, |g| g.cols),
        precinct_rows: geom.map_or(0, |g| g.rows),
        precinct_width: geom.map_or(0, |g| g.precinct_width),
        precinct_height: geom.map_or(0, |g| g.precinct_height),
        bpp_x1000,
        profile: pih.profile,
        level: pih.level,
        mct_type: format!("{mct_type:?}"),
        nlt_present: p.nlt.is_some(),
        nlt: p.nlt.map(|n| n.nlt_type),
        offset: p.soc,
        size,
        num_slices: geom.map_or(0, |g| g.num_slices as usize),
    })
}

/// Extract JPEG XS frames (codestreams, SOC to EOC) from a buffer.
///
/// Returns at most `limit` frames (0 = unlimited). A codestream without a PIH, or a header segment
/// that does not parse, counts as a parse error.
pub fn extract_jpegxs_frames(data: &[u8], limit: usize) -> Result<ExtractResult> {
    let max = if limit == 0 { usize::MAX } else { limit };
    let segments = scan_markers(data);
    if segments.is_empty() {
        return Ok(ExtractResult {
            frames: Vec::new(),
            parse_errors: 0,
        });
    }

    let mut frames = Vec::new();
    let mut parse_errors = 0usize;
    let mut pending: Option<Pending> = None;

    for seg in &segments {
        if frames.len() >= max {
            break;
        }
        if seg.marker == markers::SOC {
            if pending.is_some() {
                parse_errors += 1; // the previous codestream had no EOC
            }
            pending = Some(Pending {
                soc: seg.offset,
                ..Pending::default()
            });
            continue;
        }
        let Some(p) = pending.as_mut() else {
            continue;
        };
        let ok = match seg.marker {
            markers::PIH => parse_pih(seg.data).map(|v| p.pih = Some(v)).is_ok(),
            markers::CDT => {
                let nc = p.pih.as_ref().map_or(0, |h| usize::from(h.num_comps));
                parse_cdt(seg.data, nc).map(|v| p.components = v).is_ok()
            }
            markers::CTS => parse_cts(seg.data).is_ok(),
            markers::NLT => parse_nlt(seg.data).map(|v| p.nlt = Some(v)).is_ok(),
            markers::EOC => {
                match frame_of(p, frames.len(), seg.offset + 2) {
                    Some(f) => frames.push(f),
                    None => parse_errors += 1,
                }
                pending = None;
                true
            }
            _ => true,
        };
        if !ok {
            parse_errors += 1;
        }
    }
    if pending.is_some() && frames.len() < max {
        parse_errors += 1;
    }

    Ok(ExtractResult {
        frames,
        parse_errors,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One codestream: SOC, `segments` (marker, payload), SLH, EOC; Lcod set when a PIH is given.
    fn codestream(segments: &[(u16, Vec<u8>)]) -> Vec<u8> {
        let mut d = vec![0xFF, 0x10];
        let mut lcod_at = None;
        for (m, payload) in segments {
            d.extend(m.to_be_bytes());
            d.extend(((payload.len() + 2) as u16).to_be_bytes());
            if *m == markers::PIH {
                lcod_at = Some(d.len());
            }
            d.extend(payload);
        }
        d.extend([0xFF, 0x20, 0x00, 0x04, 0x00, 0x00, 0xFF, 0x11]);
        if let Some(at) = lcod_at {
            let n = d.len() as u32;
            d[at..at + 4].copy_from_slice(&n.to_be_bytes());
        }
        d
    }

    /// 16x8, 2 components, Cpih `cpih`.
    fn pih(cpih: u8) -> Vec<u8> {
        let mut p = vec![0u8; 24];
        p[9] = 16;
        p[11] = 8;
        p[15] = 1; // Hsl
        p[16] = 2; // Nc
        p[21] = cpih;
        p[22] = 0x11; // Nlx 1, Nly 1
        p
    }

    #[test]
    fn header_segments_feed_the_frame() {
        let d = codestream(&[
            (markers::PIH, {
                let mut p = pih(3);
                p[9] = 64; // 64 wide
                p[13] = 1; // Cw 1
                p
            }),
            (markers::CDT, vec![12, 0x11, 10, 0x21]),
            (markers::CTS, vec![0x03, 0x12]),
            (markers::NLT, vec![1, 0x00, 0x10]),
        ]);
        let r = extract_jpegxs_frames(&d, 0).unwrap();
        assert_eq!(r.parse_errors, 0);
        let f = &r.frames[0];
        assert_eq!(
            (f.width, f.height, f.num_comps, f.bit_depth),
            (64, 8, 2, 12)
        );
        // Cs = 8 * Cw 1 * max Sx 2 * 2^Nlx 1 = 32: two precinct columns.
        assert_eq!((f.precinct_cols, f.precinct_width), (2, 32));
        assert_eq!(f.mct_type, "StarTetrix");
        assert!(f.nlt_present);
        assert_eq!((f.offset, f.size), (0, d.len()));
        // 2 lines per precinct, one precinct per slice.
        assert_eq!(
            (f.precinct_rows, f.precinct_height, f.num_slices),
            (4, 2, 4)
        );
        assert_eq!(f.bpp_x1000, (d.len() as u64 * 8000 / 512) as u32);
    }

    #[test]
    fn bits_per_pixel_saturates() {
        // 1x1 picture, 600 kB codestream: 4.8e9 > u32::MAX.
        let mut p = pih(0);
        (p[9], p[11]) = (1, 1);
        let mut d = codestream(&[(markers::PIH, p)]);
        let eoc = d.split_off(d.len() - 2);
        d.resize(600_000, 0);
        d.extend(eoc);
        d[6..10].copy_from_slice(&600_002u32.to_be_bytes());
        let f = &extract_jpegxs_frames(&d, 0).unwrap().frames[0];
        assert_eq!((f.size, f.bpp_x1000), (600_002, u32::MAX));
    }

    #[test]
    fn bad_segments_count_as_parse_errors() {
        // Short CDT, short CTS, short NLT: three errors, the frame is still listed.
        let d = codestream(&[
            (markers::PIH, pih(1)),
            (markers::CDT, vec![12]),
            (markers::CTS, vec![0x03]),
            (markers::NLT, vec![2, 0]),
        ]);
        let r = extract_jpegxs_frames(&d, 0).unwrap();
        assert_eq!(r.parse_errors, 3);
        let f = &r.frames[0];
        assert_eq!(
            (f.bit_depth, f.mct_type.as_str(), f.nlt_present),
            (0, "Rct", false)
        );
        // No CDT: max Sx counts as 1, geometry still computed.
        assert_eq!(f.precinct_rows, 4);
    }

    #[test]
    fn codestream_without_pih_or_eoc_is_an_error() {
        // No PIH: no frame.
        let d = codestream(&[(markers::CAP, vec![])]);
        let r = extract_jpegxs_frames(&d, 0).unwrap();
        assert_eq!((r.frames.len(), r.parse_errors), (0, 1));
        // A short PIH.
        let d = codestream(&[(markers::PIH, vec![0; 23])]);
        let r = extract_jpegxs_frames(&d, 0).unwrap();
        assert_eq!((r.frames.len(), r.parse_errors), (0, 2));
        // A second SOC before the first codestream's EOC, then a header cut short.
        let mut d = vec![0xFF, 0x10];
        d.extend(codestream(&[(markers::PIH, pih(0))]));
        d.extend([0xFF, 0x10]);
        let r = extract_jpegxs_frames(&d, 0).unwrap();
        assert_eq!((r.frames.len(), r.parse_errors), (1, 2));
        assert_eq!(r.frames[0].offset, 2);
    }

    #[test]
    fn empty_picture_has_no_geometry() {
        let mut p = pih(2);
        p[9] = 0; // width 0
        let r = extract_jpegxs_frames(&codestream(&[(markers::PIH, p)]), 0).unwrap();
        let f = &r.frames[0];
        assert_eq!(
            (f.width, f.bpp_x1000, f.mct_type.as_str()),
            (0, 0, "Unknown(2)")
        );
        assert_eq!((f.precinct_cols, f.precinct_rows, f.num_slices), (0, 0, 0));
        assert!(extract_jpegxs_frames(&[], 0).unwrap().frames.is_empty());
    }
}
