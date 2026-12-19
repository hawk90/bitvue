//! Precinct map sizes are computed with checked arithmetic and capped at the grid limit every
//! overlay grid uses (#815, #1133).
//!
//! A PIH alone (Wf/Hf 65535, Cw 1, no decomposition) asks for 8192 x 65535 precincts. The map
//! is built from the codestream's own header, so a frame whose fields were changed after
//! extraction cannot ask for more.

bitvue_test_alloc::install!();

use bitvue_engine::limits::MAX_GRID_BLOCKS;
use bitvue_jpegxs::{
    decode_outcome, extract_jpegxs_frames, extract_precinct_map, frame_provenance, Provenance,
};
use proptest::prelude::*;

/// SOC, PIH (3 components), CDT (4:4:4), SLH, `slice` bytes, EOC; Lcod is the real size.
fn codestream(pih: [u8; 24], slice: &[u8]) -> Vec<u8> {
    let mut out = vec![0xFF, 0x10, 0xFF, 0x12, 0x00, 26];
    out.extend(pih);
    out.extend([0xFF, 0x13, 0x00, 0x08, 8, 0x11, 8, 0x11, 8, 0x11]);
    out.extend([0xFF, 0x20, 0x00, 0x04, 0x00, 0x00]);
    out.extend(slice);
    out.extend([0xFF, 0x11]);
    let lcod = out.len() as u32;
    out[6..10].copy_from_slice(&lcod.to_be_bytes());
    out
}

/// PIH payload: Wf, Hf, Cw, Hsl, Nlx, Nly (Nc 3, Lcod filled in by `codestream`).
fn pih(width: u16, height: u16, cw: u16, hsl: u16, nlx: u8, nly: u8) -> [u8; 24] {
    let mut p = [0u8; 24];
    p[8..10].copy_from_slice(&width.to_be_bytes());
    p[10..12].copy_from_slice(&height.to_be_bytes());
    p[12..14].copy_from_slice(&cw.to_be_bytes());
    p[14..16].copy_from_slice(&hsl.to_be_bytes());
    p[16] = 3;
    p[22] = (nlx << 4) | nly;
    p
}

#[test]
fn codestream_with_smallest_precincts_has_no_map() {
    // 65535 x 65535, Cw 1, no decomposition: 8-pixel x 1-line precincts, 8192 x 65535 of them.
    let data = codestream(pih(65535, 65535, 1, 1, 0, 0), &[]);
    let frames = extract_jpegxs_frames(&data, 0).unwrap().frames;
    assert_eq!(frames.len(), 1);
    assert_eq!(
        (frames[0].precinct_cols, frames[0].precinct_rows),
        (8192, 65535)
    );
    assert!(extract_precinct_map(&data, &frames[0]).is_none());
    assert!(decode_outcome(&data, &frames[0]).is_none());
    assert_eq!(frame_provenance(&data, &frames[0]), Provenance::Scaffold);
}

#[test]
fn precinct_count_at_the_grid_limit_is_mapped_and_one_row_more_is_not() {
    // Cw 1, no decomposition: 8-pixel precincts; 4096 wide is 512 columns.
    let data = codestream(pih(4096, 512, 1, 1, 0, 0), &[]);
    let f = &extract_jpegxs_frames(&data, 0).unwrap().frames[0];
    let m = extract_precinct_map(&data, f).unwrap();
    assert_eq!(m.bits.len(), MAX_GRID_BLOCKS);
    let data = codestream(pih(4096, 513, 1, 1, 0, 0), &[]);
    let f = &extract_jpegxs_frames(&data, 0).unwrap().frames[0];
    assert!(extract_precinct_map(&data, f).is_none());
}

#[test]
fn codestream_whose_slices_do_not_match_has_no_precinct_value() {
    // 1920x1080, Cw 2 (Cs = 8 * 2 * 2^3 = 128), Nly 2: 15 x 270 precincts, but 100 zero bytes
    // of slice data: the first precinct's Lprc 0 is followed by more zero precincts and no SLH.
    let data = codestream(pih(1920, 1080, 2, 8, 3, 2), &[0; 100]);
    let f = &extract_jpegxs_frames(&data, 0).unwrap().frames[0];
    let m = extract_precinct_map(&data, f).unwrap();
    assert_eq!(
        (m.cols, m.rows, m.precinct_w, m.precinct_h),
        (15, 270, 128, 4)
    );
    assert_eq!(m.bits.len(), 15 * 270);
    assert!(m.bits.iter().all(Option::is_none));
    assert!(m.quantization.iter().all(Option::is_none));
    assert!(m.refinement.iter().all(Option::is_none));
    assert_eq!(frame_provenance(&data, f), Provenance::Scaffold);
}

#[test]
fn frame_outside_the_data_has_no_map() {
    let data = codestream(pih(16, 4, 0, 1, 1, 1), &[]);
    let mut f = extract_jpegxs_frames(&data, 0).unwrap().frames.remove(0);
    assert!(extract_precinct_map(&data, &f).is_some());
    f.size += 1;
    assert!(extract_precinct_map(&data, &f).is_none());
    f.offset = usize::MAX;
    assert!(extract_precinct_map(&data, &f).is_none());
    assert_eq!(frame_provenance(&data, &f), Provenance::Scaffold);
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 512, failure_persistence: None, ..ProptestConfig::default() })]

    /// Arbitrary PIH fields never panic through the extractor and the map, and the map stays
    /// within the grid limit.
    #[test]
    fn arbitrary_pih_never_panics(pih in any::<[u8; 24]>(), slice in proptest::collection::vec(any::<u8>(), 0..32)) {
        let data = codestream(pih, &slice);
        if let Ok(r) = extract_jpegxs_frames(&data, 0) {
            for f in &r.frames {
                if let Some(m) = extract_precinct_map(&data, f) {
                    prop_assert!(m.bits.len() <= MAX_GRID_BLOCKS);
                }
                let _ = frame_provenance(&data, f);
            }
        }
    }

    /// Arbitrary bytes never panic.
    #[test]
    fn arbitrary_bytes_never_panic(data in proptest::collection::vec(any::<u8>(), 0..96)) {
        if let Ok(r) = extract_jpegxs_frames(&data, 0) {
            for f in &r.frames {
                let _ = extract_precinct_map(&data, f);
                let _ = frame_provenance(&data, f);
            }
        }
    }
}
