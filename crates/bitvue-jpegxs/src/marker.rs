//! JPEG XS markers (ISO/IEC 21122-1, Annex A).
//!
//! Every marker is two bytes 0xFF??. SOC and EOC stand alone; every other marker is followed by a
//! 16-bit length that counts itself but not the marker. The codes below are the ones FFmpeg
//! (`libavcodec/jpegxs.h`) and SVT-JPEG-XS (`Source/Lib/Common/Codec/Codestream.h`) use; both
//! parse SVT-JPEG-XS codestreams with them (#853).
//!
//! A codestream is SOC, CAP, PIH, the other header segments, then slices: SLH followed by
//! entropy-coded precincts. Slice data is not marker-delimited and may contain any byte pair, so
//! the scanner never looks for markers inside it (see [`scan_markers`]).

/// JPEG XS marker constants.
pub mod markers {
    /// Start of codestream.
    pub const SOC: u16 = 0xFF10;
    /// End of codestream.
    pub const EOC: u16 = 0xFF11;
    /// Picture header.
    pub const PIH: u16 = 0xFF12;
    /// Component table.
    pub const CDT: u16 = 0xFF13;
    /// Weights table.
    pub const WGT: u16 = 0xFF14;
    /// Extension (comment) marker.
    pub const COM: u16 = 0xFF15;
    /// Nonlinearity marker.
    pub const NLT: u16 = 0xFF16;
    /// Component-dependent wavelet decomposition marker.
    pub const CWD: u16 = 0xFF17;
    /// Colour transformation specification marker (Cpih = 3).
    pub const CTS: u16 = 0xFF18;
    /// Component registration marker.
    pub const CRG: u16 = 0xFF19;
    /// Slice header.
    pub const SLH: u16 = 0xFF20;
    /// Capabilities marker.
    pub const CAP: u16 = 0xFF50;
}

/// A raw JPEG XS marker segment extracted from the codestream.
#[derive(Debug, Clone)]
pub struct MarkerSegment<'a> {
    pub marker: u16,
    /// Marker payload bytes (does not include the 2-byte marker or length).
    pub data: &'a [u8],
    /// Byte offset of the 0xFF prefix in the codestream.
    pub offset: usize,
}

impl<'a> MarkerSegment<'a> {
    /// Human-readable name for this marker.
    pub fn name(&self) -> &'static str {
        match self.marker {
            markers::SOC => "SOC",
            markers::EOC => "EOC",
            markers::PIH => "PIH",
            markers::CDT => "CDT",
            markers::WGT => "WGT",
            markers::COM => "COM",
            markers::NLT => "NLT",
            markers::CWD => "CWD",
            markers::CTS => "CTS",
            markers::CRG => "CRG",
            markers::SLH => "SLH",
            markers::CAP => "CAP",
            _ => "UNK",
        }
    }
}

fn be16(data: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes([*data.get(at)?, *data.get(at + 1)?]))
}

/// End (exclusive) of the codestream that starts at `soc` and whose slice data starts at `from`.
///
/// Lcod (PIH) is the codestream size from SOC to EOC inclusive for constant bit rate, 0 for
/// variable. When it is 0 or does not land on an EOC, the end is the first EOC that is followed by
/// a SOC or by the end of the data (the rule FFmpeg's `jpegxs_parser.c` uses).
fn codestream_end(data: &[u8], soc: usize, from: usize, lcod: Option<u32>) -> Option<usize> {
    if let Some(lcod) = lcod {
        // An Lcod that ends inside the header (0 included) is not the end.
        let end = soc.checked_add(lcod as usize)?;
        if end >= from + 2 && be16(data, end - 2) == Some(markers::EOC) {
            return Some(end);
        }
    }
    (from..data.len().saturating_sub(1))
        .find(|&j| {
            be16(data, j) == Some(markers::EOC)
                && (j + 2 == data.len() || be16(data, j + 2) == Some(markers::SOC))
        })
        .map(|j| j + 2)
}

/// Scan a buffer of JPEG XS codestreams and return their marker segments in order.
///
/// Per codestream: SOC, every header segment up to and including the first SLH, then EOC. The
/// slices after the first SLH are entropy-coded and their length is only known from the precinct
/// headers, so they are skipped to the codestream end (see `codestream_end`) and later SLH
/// segments are not listed. Bytes outside a codestream are skipped until the next SOC; a
/// codestream whose header does not parse is abandoned the same way.
pub fn scan_markers(data: &[u8]) -> Vec<MarkerSegment<'_>> {
    let mut segments = Vec::new();
    let mut i = 0usize;
    // (SOC offset, Lcod) of the codestream whose header is being walked.
    let mut current: Option<(usize, Option<u32>)> = None;

    while let Some(marker) = be16(data, i) {
        let Some((soc, lcod)) = current else {
            if marker == markers::SOC {
                segments.push(MarkerSegment {
                    marker,
                    data: &[],
                    offset: i,
                });
                current = Some((i, None));
                i += 2;
            } else {
                i += 1;
            }
            continue;
        };
        match marker {
            markers::SOC => {
                // A new codestream before this one's slices: the previous header was truncated.
                current = None;
            }
            markers::EOC => {
                segments.push(MarkerSegment {
                    marker,
                    data: &[],
                    offset: i,
                });
                current = None;
                i += 2;
            }
            m if m >> 8 == 0xFF => {
                let Some(lm) = be16(data, i + 2).map(usize::from).filter(|&l| l >= 2) else {
                    current = None;
                    i += 1;
                    continue;
                };
                let start = i + 4;
                let end = i + 2 + lm;
                if end > data.len() {
                    current = None;
                    i += 1;
                    continue;
                }
                let payload = &data[start..end];
                segments.push(MarkerSegment {
                    marker,
                    data: payload,
                    offset: i,
                });
                if m == markers::PIH && payload.len() >= 4 {
                    let lcod = u32::from_be_bytes([payload[0], payload[1], payload[2], payload[3]]);
                    current = Some((soc, Some(lcod)));
                }
                i = end;
                if m == markers::SLH {
                    match codestream_end(data, soc, i, lcod) {
                        Some(cs_end) => i = cs_end - 2, // at the EOC
                        None => current = None,
                    }
                }
            }
            _ => {
                current = None;
                i += 1;
            }
        }
    }

    segments
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(data: &[u8]) -> Vec<(&'static str, usize)> {
        scan_markers(data)
            .iter()
            .map(|s| (s.name(), s.offset))
            .collect()
    }

    /// SOC, PIH carrying `lcod`, SLH, `slice` bytes, EOC.
    fn codestream(lcod: u32, slice: &[u8]) -> Vec<u8> {
        let mut d = vec![0xFF, 0x10, 0xFF, 0x12, 0x00, 0x06];
        d.extend(lcod.to_be_bytes());
        d.extend([0xFF, 0x20, 0x00, 0x04, 0x00, 0x00]);
        d.extend(slice);
        d.extend([0xFF, 0x11]);
        d
    }

    #[test]
    fn scan_soc_eoc() {
        let data = [0xFF, 0x10, 0xFF, 0x11];
        assert_eq!(names(&data), [("SOC", 0), ("EOC", 2)]);
    }

    #[test]
    fn scan_empty() {
        assert!(scan_markers(&[]).is_empty());
        assert!(scan_markers(&[0xFF]).is_empty());
    }

    #[test]
    fn slice_data_is_skipped_by_lcod() {
        // Slice data holding an EOC+SOC pair and a would-be PIH: Lcod jumps over all of it.
        let slice = [0xFF, 0x11, 0xFF, 0x10, 0xFF, 0x12, 0x00, 0x02, 0x00];
        let d = codestream(16 + slice.len() as u32 + 2, &slice);
        assert_eq!(
            names(&d),
            [
                ("SOC", 0),
                ("PIH", 2),
                ("SLH", 10),
                ("EOC", 16 + slice.len())
            ]
        );
    }

    #[test]
    fn variable_bit_rate_ends_at_eoc_before_soc_or_end() {
        // Lcod 0: the first EOC followed by SOC or the end of the data ends the codestream. An EOC
        // followed by anything else is slice data.
        let slice = [0xFF, 0x11, 0x12, 0x34];
        let one = codestream(0, &slice);
        let mut two = one.clone();
        two.extend(&one);
        let n = one.len();
        assert_eq!(
            names(&two),
            [
                ("SOC", 0),
                ("PIH", 2),
                ("SLH", 10),
                ("EOC", n - 2),
                ("SOC", n),
                ("PIH", n + 2),
                ("SLH", n + 10),
                ("EOC", 2 * n - 2),
            ]
        );
    }

    #[test]
    fn wrong_lcod_falls_back_to_eoc_search() {
        let d = codestream(1000, &[1, 2, 3]);
        assert_eq!(names(&d).last(), Some(&("EOC", d.len() - 2)));
        let d = codestream(5, &[1, 2, 3]); // ends inside the header
        assert_eq!(names(&d).last(), Some(&("EOC", d.len() - 2)));
        // Lcod landing on an EOC-valued pair inside the header (a COM payload) is not the end:
        // jumping back there would walk the header again.
        let mut d = vec![0xFF, 0x10, 0xFF, 0x15, 0x00, 0x04, 0xFF, 0x11];
        d.extend(&codestream(8, &[1, 2, 3])[2..]);
        let got = names(&d);
        assert_eq!(got[..2], [("SOC", 0), ("COM", 2)]);
        assert_eq!(got.last(), Some(&("EOC", d.len() - 2)));
        assert_eq!(got.len(), 5);
    }

    #[test]
    fn missing_eoc_abandons_the_codestream() {
        let mut d = codestream(0, &[1, 2, 3]);
        d.truncate(d.len() - 2);
        assert_eq!(names(&d), [("SOC", 0), ("PIH", 2), ("SLH", 10)]);
    }

    #[test]
    fn garbage_between_codestreams_is_skipped() {
        let mut d = vec![0x00, 0xFF, 0x00];
        d.extend(codestream(0, &[]));
        assert_eq!(names(&d)[0], ("SOC", 3));
        assert_eq!(names(&d).last(), Some(&("EOC", d.len() - 2)));
    }

    #[test]
    fn bad_segment_length_resyncs_at_next_soc() {
        // Lm < 2, then Lm past the end: both abandon the header.
        let mut d = vec![0xFF, 0x10, 0xFF, 0x12, 0x00, 0x01];
        d.extend(codestream(0, &[]));
        assert_eq!(names(&d)[..2], [("SOC", 0), ("SOC", 6)]);
        let d = [0xFF, 0x10, 0xFF, 0x12, 0x00, 0x08, 0x00];
        assert_eq!(names(&d), [("SOC", 0)]);
        // One byte short of the segment.
        let d = [0xFF, 0x10, 0xFF, 0x15, 0x00, 0x05, 0x00, 0x00];
        assert_eq!(names(&d), [("SOC", 0)]);
        let d = [0xFF, 0x10, 0xFF, 0x15, 0x00, 0x04, 0x00, 0x00];
        assert_eq!(names(&d), [("SOC", 0), ("COM", 2)]);
        // A non-marker byte pair inside the header.
        let d = [0xFF, 0x10, 0x12, 0x34, 0xFF, 0x10];
        assert_eq!(names(&d), [("SOC", 0), ("SOC", 4)]);
    }
}
