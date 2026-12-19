//! Slice and precinct walk of a JPEG XS codestream (ISO/IEC 21122-1 Annex C).
//!
//! There is no local copy of ISO/IEC 21122-1. The structure below is the one the reference
//! decoder SVT-JPEG-XS (`ee54e70`) reads, and every SVT-JPEG-XS codestream in `test_data` (4:2:2,
//! 4:2:0, RGB with RCT, lossless 4:4:4) ends exactly where it says:
//!
//! - After the header segments come `num_slices` slices (`picture_header::precinct_geometry`).
//!   Slice `s` is an SLH segment (`FF20`, Lslh, Yslh) whose Yslh is `s`, then the precincts of
//!   its Hsl precinct rows (fewer in the last slice), each row `cols` precincts, in raster order
//!   (`DecThreadInit.c` `get_slice_size`, `Decoder.c` slice index check).
//! - A precinct is its header, Lprc u24, Q\[p\] u8, R\[p\] u8, then a 2-bit D\[p,b\] for every
//!   band of the picture padded to a byte boundary, followed by Lprc bytes of packets
//!   (`Packing.c` `unpack_precinct`). The band count is the same for every precinct:
//!   per component with decomposition `2 * Ny + Nx + 1` with `Nx = Nlx` and
//!   `Ny = Nly - (Sy - 1)`, plus one band for each of the Sd components the CWD segment
//!   excludes from the decomposition (`Pi.c` `pi_compute`, `ParseHeader.c`
//!   `static_get_single_frame_size`). The reference decoder rejects Sx outside 1..=2, Sy
//!   outside 1..=Sx, Ny outside 0..=Nx and Sd >= Nc, and so does this walk.
//! - The last precinct of the last slice is followed by the EOC marker that ends the codestream.
//!
//! A slice is kept only when it ends exactly where the next slice's SLH (with the next Yslh)
//! starts, or, for the last slice, exactly at the EOC with Lcod 0 or equal to the codestream
//! size. A slice that does not stops the walk: its precincts and the later ones are not
//! reported, because a wrong Lprc anywhere in it moves every later precinct header. So a walk
//! that reaches every precinct also ends where the codestream ends.
//!
//! The walk reads the size, Q and R of every precinct; it does not decode packets. A changed
//! bit inside packet data leaves the walk unchanged (and leaves every value it reports right):
//! what [`Provenance::Verified`](bitvue_engine::decode_provenance::Provenance) means here is
//! that every precinct's size was read and the sizes account for the codestream exactly.

use crate::marker::markers;
use crate::picture_header::{parse_cdt, parse_pih, precinct_geometry, ComponentInfo};
use bitvue_engine::limits::MAX_GRID_BLOCKS;
use serde::{Deserialize, Serialize};

/// The header of one precinct.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrecinctHeader {
    /// Byte offset of the precinct header from the SOC.
    pub offset: usize,
    /// Lprc: bytes of the precinct after its header.
    pub lprc: u32,
    /// Q\[p\]: quantization of the precinct.
    pub quantization: u8,
    /// R\[p\]: refinement of the precinct.
    pub refinement: u8,
    /// Bytes of the precinct header: Lprc, Q, R and the D\[p,b\] of every band, byte-aligned.
    pub header_bytes: u32,
}

impl PrecinctHeader {
    /// Bytes of the precinct, header included.
    pub fn coded_bytes(&self) -> u64 {
        u64::from(self.header_bytes) + u64::from(self.lprc)
    }
}

/// What the walk found in a codestream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrecinctWalk {
    /// Precinct columns.
    pub cols: u32,
    /// Precinct rows.
    pub rows: u32,
    /// Precinct width in pixels (the last column may be narrower).
    pub precinct_width: u32,
    /// Precinct height in lines (the last row may be shorter).
    pub precinct_height: u32,
    /// `cols * rows` entries, row-major: the header of each precinct of a kept slice, `None` for
    /// the precincts of the slices the walk did not keep (see the module documentation).
    pub precincts: Vec<Option<PrecinctHeader>>,
}

impl PrecinctWalk {
    /// Precincts whose header the walk kept.
    pub fn precincts_read(&self) -> usize {
        self.precincts.iter().filter(|p| p.is_some()).count()
    }
}

fn be16(d: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes([
        *d.get(at)?,
        *d.get(at.checked_add(1)?)?,
    ]))
}

/// The header segments of a codestream, up to the first SLH.
struct Header {
    pih: crate::picture_header::PictureHeader,
    components: Option<Vec<ComponentInfo>>,
    /// Sd of the CWD segment, 0 without one.
    sd: u8,
    /// Offset of the first SLH.
    first_slh: usize,
}

fn read_header(cs: &[u8]) -> Option<Header> {
    if be16(cs, 0)? != markers::SOC {
        return None;
    }
    let mut pos = 2usize;
    let mut pih = None;
    let mut cdt: Option<&[u8]> = None;
    let mut sd = 0u8;
    loop {
        let m = be16(cs, pos)?;
        if m == markers::SLH {
            break;
        }
        // Lm counts itself; under 2 the range below is reversed and `get` gives None.
        let len = usize::from(be16(cs, pos + 2)?);
        let payload = cs.get(pos + 4..pos + 2 + len)?;
        match m {
            markers::PIH => pih = Some(parse_pih(payload).ok()?),
            markers::CDT => cdt = Some(payload),
            markers::CWD => sd = *payload.first()?,
            _ => {}
        }
        pos += 2 + len;
    }
    let pih = pih?;
    let components = cdt.and_then(|d| parse_cdt(d, usize::from(pih.num_comps)).ok());
    Some(Header {
        pih,
        components,
        sd,
        first_slh: pos,
    })
}

/// Bands of the picture, as the reference decoder counts them; `None` for a component table
/// it rejects (see the module documentation).
fn band_count(h: &Header) -> Option<u32> {
    let comps = h.components.as_ref()?;
    let nc = comps.len();
    let sd = usize::from(h.sd);
    if sd >= nc {
        return None;
    }
    let nx = u32::from(h.pih.decomp.horizontal);
    let mut bands = sd as u32;
    for c in &comps[..nc - sd] {
        if !(1..=2).contains(&c.sx) || c.sy < 1 || c.sy > c.sx {
            return None;
        }
        let ny = u32::from(h.pih.decomp.vertical).checked_sub(u32::from(c.sy) - 1)?;
        if ny > nx {
            return None;
        }
        bands += 2 * ny + nx + 1;
    }
    Some(bands)
}

/// SLH of slice `slice` at `pos`: Lslh 4 and Yslh `slice`.
fn slice_header_at(cs: &[u8], pos: usize, slice: u32) -> bool {
    be16(cs, pos) == Some(markers::SLH)
        && be16(cs, pos + 2) == Some(4)
        && be16(cs, pos + 4).map(u32::from) == Some(slice)
}

/// Walk the slices and precinct headers of one codestream, `cs` running from its SOC to its EOC
/// inclusive.
///
/// `None` when the header has no picture header, no component table (the precinct width depends
/// on the largest Sx) or no precinct layout, or when the precinct count is over
/// [`MAX_GRID_BLOCKS`]. A walk that cannot start (a component table the reference decoder
/// rejects) has no precinct.
pub fn walk_precincts(cs: &[u8]) -> Option<PrecinctWalk> {
    let header = read_header(cs)?;
    let max_sx = header.components.as_ref()?.iter().map(|c| c.sx).max()?;
    let geom = precinct_geometry(&header.pih, max_sx)?;
    let total = u64::from(geom.cols) * u64::from(geom.rows);
    if total > MAX_GRID_BLOCKS as u64 {
        return None;
    }
    let mut walk = PrecinctWalk {
        cols: geom.cols,
        rows: geom.rows,
        precinct_width: geom.precinct_width,
        precinct_height: geom.precinct_height,
        precincts: vec![None; total as usize],
    };
    let Some(bands) = band_count(&header) else {
        return Some(walk);
    };
    // Lprc u24, Q u8, R u8, then 2 bits per band, padded to a byte.
    let header_bytes = (40 + 2 * bands).div_ceil(8);
    let hsl = u32::from(header.pih.slice_height_precincts);
    // The EOC that ends the codestream; a codestream without one has no last slice end.
    let eoc = cs
        .len()
        .checked_sub(2)
        .filter(|&at| be16(cs, at) == Some(markers::EOC));
    let lcod_ok = header.pih.lcod == 0 || header.pih.lcod as usize == cs.len();

    let mut pos = header.first_slh;
    for slice in 0..geom.num_slices {
        if !slice_header_at(cs, pos, slice) {
            return Some(walk);
        }
        pos += 6;
        let first_row = slice.saturating_mul(hsl);
        let last_row = first_row.saturating_add(hsl).min(geom.rows);
        let mut kept = Vec::new();
        for row in first_row..last_row {
            for col in 0..geom.cols {
                let Some(h) = cs.get(pos..pos + 5) else {
                    return Some(walk);
                };
                let (lprc, q, r) = (u32::from_be_bytes([0, h[0], h[1], h[2]]), h[3], h[4]);
                // A precinct running past the codestream leaves `pos` where no SLH or EOC can
                // be, so its slice is not kept; the next read past the end stops the walk.
                let end = pos as u64 + u64::from(header_bytes) + u64::from(lprc);
                kept.push((
                    (row * geom.cols + col) as usize,
                    PrecinctHeader {
                        offset: pos,
                        lprc,
                        quantization: q,
                        refinement: r,
                        header_bytes,
                    },
                ));
                let Ok(next) = usize::try_from(end) else {
                    return Some(walk);
                };
                pos = next;
            }
        }
        let ends_right = if slice + 1 < geom.num_slices {
            slice_header_at(cs, pos, slice + 1)
        } else {
            eoc == Some(pos) && lcod_ok
        };
        if !ends_right {
            return Some(walk);
        }
        for (at, p) in kept {
            walk.precincts[at] = Some(p);
        }
    }
    Some(walk)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One codestream: SOC, PIH, CDT (`comps` (Sx, Sy)), optional CWD, then `slices` of
    /// precincts given as Lprc values, EOC; Lcod is the size. `w` x `h`, Cw `cw`, Hsl `hsl`,
    /// Nlx `nlx`, Nly `nly`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn codestream(
        w: u16,
        h: u16,
        cw: u16,
        hsl: u16,
        nlx: u8,
        nly: u8,
        comps: &[(u8, u8)],
        sd: Option<u8>,
        bands: u32,
        slices: &[Vec<u32>],
    ) -> Vec<u8> {
        let mut d = vec![0xFF, 0x10, 0xFF, 0x12, 0x00, 26];
        let mut p = [0u8; 24];
        p[8..10].copy_from_slice(&w.to_be_bytes());
        p[10..12].copy_from_slice(&h.to_be_bytes());
        p[12..14].copy_from_slice(&cw.to_be_bytes());
        p[14..16].copy_from_slice(&hsl.to_be_bytes());
        p[16] = comps.len() as u8;
        p[22] = (nlx << 4) | nly;
        d.extend(p);
        d.extend([0xFF, 0x13]);
        d.extend(((2 + 2 * comps.len()) as u16).to_be_bytes());
        for &(sx, sy) in comps {
            d.extend([8, (sx << 4) | sy]);
        }
        if let Some(sd) = sd {
            d.extend([0xFF, 0x17, 0x00, 0x03, sd]);
        }
        let hb = (40 + 2 * bands).div_ceil(8) as usize;
        for (s, lprcs) in slices.iter().enumerate() {
            d.extend([0xFF, 0x20, 0x00, 0x04]);
            d.extend((s as u16).to_be_bytes());
            for (i, &l) in lprcs.iter().enumerate() {
                d.extend(&l.to_be_bytes()[1..]);
                d.extend([i as u8, s as u8]);
                d.extend(vec![0u8; hb - 5]);
                d.extend(vec![0xA5u8; l as usize]);
            }
        }
        d.extend([0xFF, 0x11]);
        let lcod = d.len() as u32;
        d[6..10].copy_from_slice(&lcod.to_be_bytes());
        d
    }

    #[test]
    fn band_count_follows_the_reference_decoder() {
        // 4:4:4, Nlx 3, Nly 1: 3 x (2 + 3 + 1) = 18 bands, 10-byte headers.
        let d = codestream(
            16,
            4,
            0,
            1,
            3,
            1,
            &[(1, 1); 3],
            None,
            18,
            &[vec![3], vec![4]],
        );
        let w = walk_precincts(&d).unwrap();
        assert_eq!(w.precincts_read(), 2);
        assert_eq!(w.precincts[0].unwrap().header_bytes, 10);
        // 4:2:0 chroma (Sy 2) has one vertical level less: 10 + 8 + 8 = 26 bands.
        let comps = [(1, 1), (2, 2), (2, 2)];
        let d = codestream(64, 8, 0, 1, 5, 2, &comps, None, 26, &[vec![7], vec![1]]);
        assert_eq!(walk_precincts(&d).unwrap().precincts_read(), 2);
        // The same codestream read with one band more or less does not end where it must.
        for wrong in [24, 30] {
            let d = codestream(64, 8, 0, 1, 5, 2, &comps, None, wrong, &[vec![7], vec![1]]);
            assert_eq!(walk_precincts(&d).unwrap().precincts_read(), 0, "{wrong}");
        }
        // CWD Sd 1: the last component is one band. 2 x 18/3 + 1 = 13 bands.
        let d = codestream(
            16,
            4,
            0,
            1,
            3,
            1,
            &[(1, 1); 3],
            Some(1),
            13,
            &[vec![3], vec![4]],
        );
        assert_eq!(walk_precincts(&d).unwrap().precincts_read(), 2);
    }

    #[test]
    fn component_tables_the_reference_decoder_rejects_are_not_walked() {
        // Each codestream is written with the band count the formula would give without the
        // check (and the right number of precincts), so it is the check that stops the walk.
        for (comps, sd, nly, bands, precincts) in [
            (vec![(3, 1)], None, 1, 6, 2),         // Sx 3
            (vec![(1, 2)], None, 1, 4, 2),         // Sy > Sx
            (vec![(1, 0)], None, 1, 6, 2),         // Sy 0
            (vec![(0, 0)], None, 1, 6, 2),         // Sx 0
            (vec![(1, 1)], Some(1), 1, 1, 2),      // Sd = Nc
            (vec![(1, 1)], None, 4, 12, 1),        // Nly > Nlx
            (vec![(2, 2), (2, 2)], None, 0, 8, 4), // Ny < 0
        ] {
            let slice = vec![3; precincts];
            let d = codestream(16, 4, 0, 4, 3, nly, &comps, sd, bands, &[slice]);
            let w = walk_precincts(&d).unwrap();
            assert_eq!(w.precincts.len(), precincts, "{comps:?} {sd:?} {nly}");
            assert_eq!(w.precincts_read(), 0, "{comps:?} {sd:?} {nly}");
        }
        // Without a CDT, or with no component, the precinct width is not known.
        let mut d = codestream(16, 4, 0, 4, 3, 1, &[(1, 1)], None, 6, &[vec![3]]);
        d.drain(30..36);
        assert!(walk_precincts(&d).is_none());
        let d = codestream(16, 4, 0, 4, 3, 1, &[], None, 0, &[vec![3, 3]]);
        assert!(walk_precincts(&d).is_none());
    }

    #[test]
    fn precincts_are_raster_ordered_within_a_slice() {
        // 64x8, Cw 1 (8 * 2^2 = 32 wide): 2 columns; Nly 1: 4 rows; Hsl 2: 2 slices.
        let slices = [vec![1, 2, 3, 4], vec![5, 6, 7, 8]];
        let d = codestream(64, 8, 1, 2, 2, 1, &[(1, 1)], None, 5, &slices);
        let w = walk_precincts(&d).unwrap();
        assert_eq!((w.cols, w.rows, w.precinct_width), (2, 4, 32));
        let lprc: Vec<u32> = w.precincts.iter().map(|p| p.unwrap().lprc).collect();
        assert_eq!(lprc, [1, 2, 3, 4, 5, 6, 7, 8]);
        let q: Vec<u8> = w
            .precincts
            .iter()
            .map(|p| p.unwrap().quantization)
            .collect();
        assert_eq!(q, [0, 1, 2, 3, 0, 1, 2, 3]);
    }

    #[test]
    fn a_slice_that_does_not_end_at_the_next_slice_is_dropped_with_the_rest() {
        let slices = [vec![3], vec![4], vec![5]];
        let good = codestream(16, 6, 0, 1, 3, 1, &[(1, 1)], None, 6, &slices);
        assert_eq!(walk_precincts(&good).unwrap().precincts_read(), 3);
        // Lprc of slice 1 one byte long: slice 0 is kept, 1 and 2 are not.
        let mut d = good.clone();
        let p1 = walk_precincts(&good).unwrap().precincts[1].unwrap().offset;
        d[p1 + 2] += 1;
        let w = walk_precincts(&d).unwrap();
        assert_eq!(
            w.precincts.iter().map(Option::is_some).collect::<Vec<_>>(),
            [true, false, false]
        );
        // Yslh of slice 2 wrong: slice 1 does not end at slice 2's SLH.
        let mut d = good.clone();
        let slh2 = walk_precincts(&good).unwrap().precincts[2].unwrap().offset - 6;
        d[slh2 + 5] = 7;
        assert_eq!(walk_precincts(&d).unwrap().precincts_read(), 1);
        // The SLH marker itself changed.
        let mut d = good.clone();
        d[slh2 + 1] = 0x21;
        assert_eq!(walk_precincts(&d).unwrap().precincts_read(), 1);
        // Lslh not 4.
        let mut d = good.clone();
        d[slh2 + 3] = 5;
        assert_eq!(walk_precincts(&d).unwrap().precincts_read(), 1);
        // The last slice not ending at the EOC: a byte inserted before it.
        let mut d = good.clone();
        d.insert(d.len() - 2, 0);
        let lcod = d.len() as u32;
        d[6..10].copy_from_slice(&lcod.to_be_bytes());
        assert_eq!(walk_precincts(&d).unwrap().precincts_read(), 2);
        // No EOC at the end.
        let mut d = good.clone();
        d.truncate(d.len() - 1);
        assert_eq!(walk_precincts(&d).unwrap().precincts_read(), 2);
        // Lcod not the codestream size; Lcod 0 is fine.
        let mut d = good.clone();
        d[9] ^= 1;
        assert_eq!(walk_precincts(&d).unwrap().precincts_read(), 2);
        d[6..10].copy_from_slice(&[0; 4]);
        assert_eq!(walk_precincts(&d).unwrap().precincts_read(), 3);
    }

    #[test]
    fn a_precinct_past_the_codestream_stops_the_walk() {
        let d = codestream(16, 4, 0, 1, 3, 1, &[(1, 1)], None, 6, &[vec![3], vec![4]]);
        let mut cut = d.clone();
        let p1 = walk_precincts(&d).unwrap().precincts[1].unwrap().offset;
        cut[p1] = 0xFF; // Lprc of the last precinct far past the end
        assert_eq!(walk_precincts(&cut).unwrap().precincts_read(), 1);
        // Codestream ending inside a precinct header.
        assert_eq!(walk_precincts(&d[..p1 + 3]).unwrap().precincts_read(), 1);
    }

    #[test]
    fn headers_without_a_layout_are_none() {
        assert!(walk_precincts(&[]).is_none());
        // Not starting with SOC: not a codestream, however well the rest reads.
        let mut d = codestream(16, 4, 0, 1, 3, 1, &[(1, 1)], None, 6, &[vec![3], vec![4]]);
        assert_eq!(walk_precincts(&d).unwrap().precincts_read(), 2);
        d[1] = 0x50;
        assert!(walk_precincts(&d).is_none());
        assert!(walk_precincts(&[0xFF, 0x10, 0xFF, 0x11]).is_none());
        // Height 0.
        let d = codestream(16, 0, 0, 1, 3, 1, &[(1, 1)], None, 6, &[]);
        assert!(walk_precincts(&d).is_none());
        // A segment length under 2.
        let mut d = codestream(16, 4, 0, 1, 3, 1, &[(1, 1)], None, 6, &[vec![3]]);
        d[5] = 1;
        assert!(walk_precincts(&d).is_none());
    }

    #[test]
    fn precinct_count_over_the_grid_limit_is_none() {
        // 65535 x 65535, Cw 1, no decomposition: 8192 x 65535 precincts.
        let d = codestream(65535, 65535, 1, 1, 0, 0, &[(1, 1)], None, 1, &[vec![]]);
        assert!(walk_precincts(&d).is_none());
        // 512 x 512 = MAX_GRID_BLOCKS precincts (4096 wide, 8-pixel precincts): walked.
        let d = codestream(4096, 512, 1, 1, 0, 0, &[(1, 1)], None, 1, &[vec![]]);
        let w = walk_precincts(&d).unwrap();
        assert_eq!(w.precincts.len(), MAX_GRID_BLOCKS);
        // One row more is over the limit.
        let d = codestream(4096, 513, 1, 1, 0, 0, &[(1, 1)], None, 1, &[vec![]]);
        assert!(walk_precincts(&d).is_none());
    }
}
