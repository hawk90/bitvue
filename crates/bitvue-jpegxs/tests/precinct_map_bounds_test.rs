//! Precinct / dequant map sizes are computed with checked arithmetic and capped (#815).
//!
//! `extract_precinct_map` multiplied `precinct_cols * precinct_rows` in u32 and allocated one u32
//! per precinct; the PIH carries 32-bit width/height and 16-bit slice sizes, so the count can
//! overflow or ask for gigabytes. Oversized maps now return None.

use bitvue_jpegxs::{
    extract_dequant_map, extract_jpegxs_frames, extract_precinct_map, overlay_extraction,
    JpegXsFrame,
};
use proptest::prelude::*;

const MAX: u64 = overlay_extraction::MAX_PRECINCTS;

fn frame(cols: u32, rows: u32) -> JpegXsFrame {
    JpegXsFrame {
        frame_index: 0,
        width: 1920,
        height: 1080,
        num_comps: 3,
        bit_depth: 10,
        decomp_h: 5,
        decomp_v: 2,
        precinct_cols: cols,
        precinct_rows: rows,
        precinct_width: 16,
        precinct_height: 16,
        bpp_x1000: 3000,
        profile: 0,
        mct_type: "None".into(),
        nlt_present: false,
        offset: 0,
        size: 0,
        num_slices: 0,
    }
}

/// SOC, a 26-byte PIH payload in this crate's layout, EOC.
fn codestream(width: u32, height: u32, slice_w: u16, slice_h: u16, bpp_x1000: u32) -> Vec<u8> {
    let mut pih = vec![0u8; 26];
    pih[0..4].copy_from_slice(&width.to_be_bytes());
    pih[4..8].copy_from_slice(&height.to_be_bytes());
    pih[8] = 2 << 4; // 3 components
    pih[9..11].copy_from_slice(&slice_h.to_be_bytes());
    pih[11..13].copy_from_slice(&slice_w.to_be_bytes());
    pih[13] = 2 << 4; // 10-bit
    pih[17] = (5 << 5) | (2 << 2);
    pih[19..23].copy_from_slice(&bpp_x1000.to_be_bytes());
    let mut out = vec![0xFF, 0x10, 0xFF, 0x51];
    out.extend_from_slice(&((pih.len() + 2) as u16).to_be_bytes());
    out.extend(pih);
    out.extend([0xFF, 0x11]);
    out
}

#[test]
fn product_overflowing_u32_is_rejected() {
    // 65536 x 65536 = 2^32 wrapped to 0 in u32 (debug: multiply overflow panic).
    assert!(extract_precinct_map(&frame(65536, 65536)).is_none());
    assert!(extract_precinct_map(&frame(u32::MAX, u32::MAX)).is_none());
    assert!(extract_precinct_map(&frame(u32::MAX, 2)).is_none());
}

#[test]
fn count_at_cap_is_accepted_and_one_past_is_rejected() {
    let m = extract_precinct_map(&frame(MAX as u32, 1)).unwrap();
    assert_eq!(m.bits.len() as u64, MAX);
    let m = extract_precinct_map(&frame(1024, (MAX / 1024) as u32)).unwrap();
    assert_eq!(m.bits.len() as u64, MAX);
    assert!(extract_precinct_map(&frame(MAX as u32 + 1, 1)).is_none());
    assert!(extract_precinct_map(&frame(1025, (MAX / 1024) as u32)).is_none());
}

#[test]
fn zero_dimension_still_returns_none() {
    assert!(extract_precinct_map(&frame(0, 10)).is_none());
    assert!(extract_precinct_map(&frame(10, 0)).is_none());
}

#[test]
fn bits_per_precinct_uses_full_width_arithmetic() {
    // bpp * width * height overflowed u64 for 32-bit extremes.
    let mut f = frame(1, 1);
    f.bpp_x1000 = u32::MAX;
    f.width = u32::MAX;
    f.height = u32::MAX;
    let m = extract_precinct_map(&f).unwrap();
    assert_eq!(m.bits, vec![u32::MAX]); // saturated, not truncated

    let mut f = frame(4, 2);
    f.bpp_x1000 = 2000;
    f.width = 1000;
    f.height = 800;
    // 2 bpp * 800000 px = 1,600,000 bits over 8 precincts.
    let m = extract_precinct_map(&f).unwrap();
    assert_eq!(m.bits, vec![200_000; 8]);
    assert_eq!((m.cols, m.rows, m.precinct_w, m.precinct_h), (4, 2, 16, 16));
}

#[test]
fn codestream_with_one_pixel_slices_does_not_allocate_gigabytes() {
    // 65536 x 65536 picture of 1x1 slices: 2^32 precincts from bytes alone.
    let data = codestream(65536, 65536, 1, 1, 3000);
    let frames = extract_jpegxs_frames(&data, 0).unwrap().frames;
    assert_eq!(frames.len(), 1);
    assert_eq!(
        (frames[0].precinct_cols, frames[0].precinct_rows),
        (65536, 65536)
    );
    assert!(extract_precinct_map(&frames[0]).is_none());
    // 65535 x 65535 does not overflow u32 but is ~16 GiB of u32 entries.
    let data = codestream(65535, 65535, 1, 1, 3000);
    let f = &extract_jpegxs_frames(&data, 0).unwrap().frames[0];
    assert!(extract_precinct_map(f).is_none());
}

#[test]
fn codestream_with_real_geometry_builds_the_map() {
    // 1920x1080, 16x16 slices -> 120 x 68.
    let data = codestream(1920, 1080, 16, 16, 3000);
    let f = &extract_jpegxs_frames(&data, 0).unwrap().frames[0];
    let m = extract_precinct_map(f).unwrap();
    assert_eq!((m.cols, m.rows), (120, 68));
    assert_eq!(m.bits.len(), 120 * 68);
    assert_eq!(m.bits[0], (3 * 1920 * 1080 / (120 * 68)) as u32);
}

#[test]
fn dequant_map_rejects_oversized_decomposition() {
    // Parser yields 0..=7 (3-bit fields); hand-built frames can carry any u8.
    for nd in 0..=overlay_extraction::MAX_DECOMP_LEVELS {
        let mut f = frame(1, 1);
        f.decomp_h = nd;
        f.decomp_v = 0;
        let m = extract_dequant_map(&f).unwrap();
        let side = 1u32 << nd.max(1);
        assert_eq!((m.grid_w, m.grid_h), (side, side));
        assert_eq!(m.energy.len() as u32, side * side);
    }
    for nd in [overlay_extraction::MAX_DECOMP_LEVELS + 1, 16, 31, 32, 255] {
        let mut f = frame(1, 1);
        f.decomp_v = nd;
        assert!(extract_dequant_map(&f).is_none(), "nd {nd}");
    }
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 512, failure_persistence: None, ..ProptestConfig::default() })]

    /// Model: Some iff both non-zero and the 64-bit product is within the cap.
    #[test]
    fn precinct_map_matches_model(
        cols in prop_oneof![0u32..2048, any::<u32>()],
        rows in prop_oneof![0u32..2048, any::<u32>()],
        bpp in any::<u32>(), w in any::<u32>(), h in any::<u32>(),
    ) {
        let mut f = frame(cols, rows);
        f.bpp_x1000 = bpp;
        f.width = w;
        f.height = h;
        let n = cols as u64 * rows as u64;
        let m = extract_precinct_map(&f);
        prop_assert_eq!(m.is_some(), n > 0 && n <= MAX);
        if let Some(m) = m {
            prop_assert_eq!(m.bits.len() as u64, n);
            let per = (bpp as u128 * w as u128 * h as u128 / 1000) / n as u128;
            prop_assert_eq!(m.bits[0] as u128, per.min(u32::MAX as u128));
        }
    }

    /// Arbitrary PIH fields never panic through the extractor and overlay builders.
    #[test]
    fn arbitrary_pih_never_panics(
        w in any::<u32>(), h in any::<u32>(), sw in any::<u16>(), sh in any::<u16>(),
        bpp in any::<u32>(), b17 in any::<u8>(),
    ) {
        let mut data = codestream(w, h, sw, sh, bpp);
        data[4 + 2 + 17] = b17;
        if let Ok(r) = extract_jpegxs_frames(&data, 0) {
            for f in &r.frames {
                if let Some(m) = extract_precinct_map(f) {
                    prop_assert!(m.bits.len() as u64 <= MAX);
                }
                let _ = extract_dequant_map(f);
            }
        }
    }

    /// Arbitrary bytes never panic.
    #[test]
    fn arbitrary_bytes_never_panic(data in proptest::collection::vec(any::<u8>(), 0..96)) {
        if let Ok(r) = extract_jpegxs_frames(&data, 0) {
            for f in &r.frames {
                let _ = extract_precinct_map(f);
                let _ = extract_dequant_map(f);
            }
        }
    }
}

bitvue_test_alloc::install!();
