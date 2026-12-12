#![allow(hidden_glob_reexports)]
#![allow(unreachable_code)]
#![allow(non_camel_case_types)]
#![allow(unused_assignments)]
#![allow(unused_parens)]
#![allow(unused_imports)]
#![allow(dead_code)]
#![allow(unused_variables)]
#![allow(unused_mut)]
#![allow(unused_comparisons)]
#![allow(unused_doc_comments)]
//! Property-based tests for IVF parsing
//!
//! These tests use proptest to verify that IVF parsing handles all possible
//! input combinations without panicking, returning errors for invalid inputs.

use bitvue_av1_codec::ivf::IVF_MAX_FRAME_SIZE;
use bitvue_av1_codec::{parse_ivf_frames, parse_ivf_header};
use proptest::prelude::*;

/// Property: IVF header validation should never panic
///
/// Generates random byte sequences and verifies header parsing doesn't panic.
/// Invalid headers should return errors, not panic.
proptest! {
    #[test]
    fn prop_ivf_header_validation_never_panics(data in prop::collection::vec(any::<u8>(), 0..100)) {
        // Try to parse IVF header from any data
        // Should never panic, only return Ok or Err
        let _ = parse_ivf_header(&data);

        // Test passing means no panic occurred
    }
}

/// Property: any 32-bit frame size is either refused (past `IVF_MAX_FRAME_SIZE`) or read as
/// given, and a size the data cannot back ends the frame list instead of reading past the end.
/// (Replaces a test that only called `checked_add` on its own numbers and never parsed.)
proptest! {
    #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::default() })]
    #[test]
    fn prop_ivf_frame_size_is_refused_or_bounded_by_the_data(
        frame_size in prop_oneof![any::<u32>(), 0u32..64, Just(IVF_MAX_FRAME_SIZE as u32 + 1)],
        available in 0usize..64,
    ) {
        let mut data = ivf_header(0);
        data.extend(frame_size.to_le_bytes());
        data.extend(0u64.to_le_bytes());
        data.extend(vec![0u8; available]);
        match parse_ivf_frames(&data) {
            Err(_) => prop_assert!(frame_size as usize > IVF_MAX_FRAME_SIZE),
            Ok((_, frames)) => {
                prop_assert!(frame_size as usize <= IVF_MAX_FRAME_SIZE);
                // (zero bytes left after the frame read as further empty frames)
                let fits = frame_size as usize <= available;
                prop_assert_eq!(frames.first().map(|f| f.data.len()), fits.then_some(frame_size as usize));
            }
        }
    }
}

/// Property: the header's frame count is only a label. Whatever it says, the frames read are the
/// ones the data holds. (Replaces a test that only asserted `x >= 0` on a non-negative range.)
proptest! {
    #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::default() })]
    #[test]
    fn prop_header_frame_count_does_not_change_the_frames_read(
        claimed in any::<u32>(),
        sizes in prop::collection::vec(0u32..16, 0..6),
    ) {
        let mut data = ivf_header(claimed);
        for &size in &sizes {
            data.extend(size.to_le_bytes());
            data.extend(1u64.to_le_bytes());
            data.extend(vec![0xAB; size as usize]);
        }
        let (header, frames) = parse_ivf_frames(&data).unwrap();
        prop_assert_eq!(header.frame_count, claimed);
        let got: Vec<u32> = frames.iter().map(|f| f.size).collect();
        prop_assert_eq!(got, sizes);
    }
}

/// A 32-byte AV1 IVF header claiming `frame_count` frames.
fn ivf_header(frame_count: u32) -> Vec<u8> {
    let mut h = b"DKIF\x00\x00\x20\x00AV01".to_vec();
    h.extend([0u8; 12]); // width, height, rate, scale
    h.extend(frame_count.to_le_bytes());
    h.extend([0u8; 4]);
    h
}

bitvue_test_alloc::install!();
