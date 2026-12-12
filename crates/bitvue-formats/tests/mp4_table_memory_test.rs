//! Memory held by `parse_mp4` for a small adversarial file (#888): every sample table at its
//! per-track limit, repeated table and `stbl` boxes. A single test in its own binary so the
//! allocator's live-byte count is not shared with other tests running at the same time.

mod common;

use bitvue_formats::mp4;
use common::*;

/// The per-track sample limit.
const N: u32 = bitvue_formats::MAX_SAMPLES_PER_TRACK as u32;

/// What one track may hold: `N` samples, each with a size, duration, DTS, PTS, composition
/// offset and file offset, at most 8 bytes apiece, plus `Vec` growth slack (x2).
const BOUND: usize = N as usize * (4 + 4 + 8 + 8 + 4 + 8) * 2;

#[test]
fn parse_mp4_holds_at_most_one_track_of_tables() {
    let fixed_stsz = full(b"stsz", 0, &be32(&[1, N]));
    let stts = full(b"stts", 0, &be32(&[1, N, 1]));
    let ctts = full(b"ctts", 0, &be32(&[1, N, 1]));
    let mut stbl_children = vec![stsd(b"av01"), stts, ctts, fixed_stsz.clone()];
    stbl_children.extend(std::iter::repeat_n(fixed_stsz, 50));
    let mut minf = bx(b"stbl", &stbl_children.concat());
    for _ in 0..500 {
        minf.extend_from_slice(&bx(b"stbl", &[]));
    }
    let file = bx(b"moov", &bx(b"trak", &bx(b"mdia", &bx(b"minf", &minf))));
    assert!(file.len() < 64 * 1024);

    let before = TEST_ALLOC.live_bytes();
    let result = mp4::parse_mp4(&file);
    let held = TEST_ALLOC.live_bytes().saturating_sub(before);
    assert!(
        held <= BOUND,
        "{held} bytes held for a {}-byte file",
        file.len()
    );
    // the 50 extra stsz boxes push the track past its sample limit
    assert!(result.unwrap_err().to_string().contains("exceeds maximum"));

    // the same without the extra stsz boxes is accepted, and stays within the bound
    let stbl = bx(
        b"stbl",
        &[
            stsd(b"av01"),
            full(b"stts", 0, &be32(&[1, N, 1])),
            full(b"ctts", 0, &be32(&[1, N, 1])),
            full(b"stsz", 0, &be32(&[1, N])),
        ]
        .concat(),
    );
    let mut minf = stbl;
    for _ in 0..500 {
        minf.extend_from_slice(&bx(b"stbl", &[]));
    }
    let file = bx(b"moov", &bx(b"trak", &bx(b"mdia", &bx(b"minf", &minf))));
    let before = TEST_ALLOC.live_bytes();
    let info = mp4::parse_mp4(&file).unwrap();
    let held = TEST_ALLOC.live_bytes().saturating_sub(before);
    assert_eq!(info.sample_count, N as usize);
    assert!(held <= BOUND, "{held} bytes held");
}

bitvue_test_alloc::install!();
