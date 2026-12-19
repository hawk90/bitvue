bitvue_test_alloc::install!();

// Macroblock row sizes from the scan index table, and the frame provenance, on real clips and
// on damaged ones (#1133, lesson L3).
//
// Oracle: `scripts/vc3_row_fixture.py` checked every frame of the clips with FFmpeg 9.1's
// decoder (the rows relocated in reverse order decode to the same pictures, rows with every
// boundary moved 4 bytes do not) and wrote the row sizes to `tests/fixtures/*.rows`. CI needs no
// FFmpeg.

use bitvue_engine::limits::MAX_GRID_BLOCKS;
use bitvue_vc3::{
    decode_outcome, extract_mb_grid, extract_vc3_frames, frame_provenance, MbGrid, Provenance,
    Vc3Frame, FRAME_TRAILER,
};
use proptest::prelude::*;

const CLIPS: [(&str, &[u8], &str); 5] = [
    (
        "vc3_dnxhr_444_256x120",
        include_bytes!("../../../test_data/vc3_dnxhr_444_256x120.dnxhd"),
        include_str!("fixtures/vc3_dnxhr_444_256x120.rows"),
    ),
    (
        "vc3_dnxhr_hqx_264x136_10bit",
        include_bytes!("../../../test_data/vc3_dnxhr_hqx_264x136_10bit.dnxhd"),
        include_str!("fixtures/vc3_dnxhr_hqx_264x136_10bit.rows"),
    ),
    (
        "vc3_dnxhr_lb_256x1104",
        include_bytes!("../../../test_data/vc3_dnxhr_lb_256x1104.dnxhd"),
        include_str!("fixtures/vc3_dnxhr_lb_256x1104.rows"),
    ),
    (
        "vc3_dnxhr_lb_256x120",
        include_bytes!("../../../test_data/vc3_dnxhr_lb_256x120.dnxhd"),
        include_str!("fixtures/vc3_dnxhr_lb_256x120.rows"),
    ),
    (
        "vc3_dnxhr_sq_384x208",
        include_bytes!("../../../test_data/vc3_dnxhr_sq_384x208.dnxhd"),
        include_str!("fixtures/vc3_dnxhr_sq_384x208.rows"),
    ),
];

fn rank(p: Provenance) -> u8 {
    match p {
        Provenance::Scaffold => 0,
        Provenance::Unverified => 1,
        Provenance::Verified => 2,
    }
}

fn frames(data: &[u8]) -> Vec<Vc3Frame> {
    extract_vc3_frames(data, 0).unwrap().frames
}

/// Every row size `damaged` holds is the one `clean` holds.
fn no_new_size(clean: &MbGrid, damaged: &MbGrid) -> bool {
    damaged.row_bits.len() == clean.row_bits.len()
        && damaged
            .row_bits
            .iter()
            .zip(&clean.row_bits)
            .all(|(d, c)| d.is_none() || d == c)
        && damaged.bits.iter().all(Option::is_none)
}

fn be32_at(d: &[u8], at: usize) -> u32 {
    u32::from_be_bytes(d[at..at + 4].try_into().unwrap())
}

#[test]
fn row_sizes_are_the_ones_ffmpeg_confirms() {
    let mut checked = 0;
    for (name, data, fixture) in CLIPS {
        let fs = frames(data);
        let lines: Vec<&str> = fixture.lines().collect();
        assert_eq!(lines.len(), fs.len(), "{name}");
        for (f, line) in fs.iter().zip(lines) {
            let mut fields = line.split_whitespace();
            assert_eq!(fields.next(), Some("frame"));
            let offset: usize = fields.next().unwrap().parse().unwrap();
            assert_eq!(f.offset, offset, "{name}");
            let want: Vec<Option<u64>> = fields
                .map(|v| Some(v.parse::<u64>().unwrap() * 8))
                .collect();
            let g = extract_mb_grid(data, f).unwrap();
            assert_eq!(g.row_bits, want, "{name} frame {offset}");
            assert_eq!((g.cols, g.rows), (f.mb_cols, f.mb_rows));
            assert!(g.bits.iter().all(Option::is_none));
            assert_eq!(g.bits.len(), (f.mb_cols * f.mb_rows) as usize);
            // The rows account for the frame: header + rows + trailer.
            let header = if f.mb_rows > 68 {
                0x170 + 4 * f.mb_rows
            } else {
                0x280
            };
            let rows: u64 = want.iter().map(|b| b.unwrap() / 8).sum();
            assert_eq!(u64::from(header) + rows + 4, u64::from(f.frame_size));
            let o = decode_outcome(data, f).unwrap();
            assert_eq!(
                (o.units_total, o.units_decoded, o.end_conformant),
                (f.mb_rows, f.mb_rows, true)
            );
            assert_eq!(frame_provenance(data, f), Provenance::Verified, "{name}");
            checked += 1;
        }
    }
    assert_eq!(checked, 7);
}

#[test]
fn a_dnxhd_frame_of_a_fixed_size_cid_is_read_the_same_way() {
    // CID 1253 (1920x1080, 188416 bytes), 68 rows, 0x280-byte header, as FFmpeg's encoder lays
    // it out (an FFmpeg-encoded CID 1253 frame passes `scripts/vc3_row_fixture.py`; at 188 KB it
    // is not in test_data). Rows of 2048 bytes, the rest is padding before the trailer.
    let mut d = vec![0u8; 188_416];
    d[..6].copy_from_slice(&[0, 0, 2, 0x80, 1, 1]);
    d[0x18..0x1a].copy_from_slice(&1080u16.to_be_bytes());
    d[0x1a..0x1c].copy_from_slice(&1920u16.to_be_bytes());
    d[0x21] = 1 << 5;
    d[0x28..0x2c].copy_from_slice(&1253u32.to_be_bytes());
    d[0x16c..0x16e].copy_from_slice(&68u16.to_be_bytes());
    for r in 0..68u32 {
        let at = 0x170 + 4 * r as usize;
        d[at..at + 4].copy_from_slice(&(r * 2048).to_be_bytes());
    }
    let n = d.len();
    d[n - 4..].copy_from_slice(&FRAME_TRAILER);
    let f = &frames(&d)[0];
    assert_eq!((f.mb_cols, f.mb_rows, f.frame_size), (120, 68, 188_416));
    let g = extract_mb_grid(&d, f).unwrap();
    assert!(g.row_bits[..67].iter().all(|&b| b == Some(2048 * 8)));
    assert_eq!(g.row_bits[67], Some((188_416 - 4 - 0x280 - 67 * 2048) * 8));
    assert_eq!(frame_provenance(&d, f), Provenance::Verified);
}

#[test]
fn a_damaged_table_or_frame_end_is_not_verified() {
    let (_, data, _) = CLIPS[3];
    let data = &data[..8192];
    let f = &frames(data)[0];
    let clean = extract_mb_grid(data, f).unwrap();
    let edit = |at: usize, v: u32| {
        let mut d = data.to_vec();
        d[at..at + 4].copy_from_slice(&v.to_be_bytes());
        d
    };
    let idx = |r: usize| be32_at(data, 0x170 + 4 * r);
    // First row not right after the header: rows still sized, frame not Verified.
    let d = edit(0x170, 4);
    let g = extract_mb_grid(&d, f).unwrap();
    assert_eq!(g.row_bits[0], Some(clean.row_bits[0].unwrap() - 32));
    assert!(g.row_bits[1..]
        .iter()
        .zip(&clean.row_bits[1..])
        .all(|(a, b)| a == b));
    assert_eq!(frame_provenance(&d, f), Provenance::Unverified);
    // Row 3 not on a 4-byte boundary: rows 2 and 3 lose their size.
    let d = edit(0x170 + 12, idx(3) + 2);
    let g = extract_mb_grid(&d, f).unwrap();
    let missing: Vec<usize> = (0..8).filter(|&r| g.row_bits[r].is_none()).collect();
    assert_eq!(missing, [2, 3]);
    assert_eq!(frame_provenance(&d, f), Provenance::Unverified);
    assert!(no_new_size(&clean, &g));
    // Row 4 starting before row 3: rows 3 and 4 lose their size.
    let d = edit(0x170 + 16, idx(3) - 4);
    let g = extract_mb_grid(&d, f).unwrap();
    let missing: Vec<usize> = (0..8).filter(|&r| g.row_bits[r].is_none()).collect();
    assert_eq!(missing, [3, 4]);
    assert!(no_new_size(&clean, &g));
    // Equal starts: the row between is empty.
    let d = edit(0x170 + 16, idx(3));
    let g = extract_mb_grid(&d, f).unwrap();
    assert!(g.row_bits[3].is_none());
    assert_eq!(frame_provenance(&d, f), Provenance::Unverified);
    // The last row starting past the trailer.
    let d = edit(0x170 + 28, 8192);
    let g = extract_mb_grid(&d, f).unwrap();
    assert!(g.row_bits[6].is_none() && g.row_bits[7].is_none());
    // No trailer: the last row's end is unknown.
    let mut d = data.to_vec();
    d[8191] ^= 1;
    let g = extract_mb_grid(&d, f).unwrap();
    assert!(g.row_bits[7].is_none());
    assert_eq!(&g.row_bits[..7], &clean.row_bits[..7]);
    assert_eq!(frame_provenance(&d, f), Provenance::Unverified);
}

#[test]
fn every_flip_of_the_table_is_caught_unless_the_table_stays_consistent() {
    // A scan index changed by a multiple of 4 that stays between its neighbours still describes a
    // consistent frame: without decoding the rows' macroblocks that cannot be told apart from the
    // real table, and the sizes shown are the ones the changed table gives. Every other change is
    // not Verified and loses the sizes it touches.
    let (mut caught, mut consistent) = (0, 0);
    for (name, data, _) in CLIPS {
        for f in frames(data) {
            let clean = extract_mb_grid(data, &f).unwrap();
            let rows = f.mb_rows as usize;
            let header = if rows > 68 { 0x170 + 4 * rows } else { 0x280 };
            for r in 0..rows {
                let at = f.offset + 0x170 + 4 * r;
                for bit in 0..32 {
                    let mut d = data.to_vec();
                    d[at + 3 - bit / 8] ^= 1 << (bit % 8);
                    let starts: Vec<u64> = (0..rows)
                        .map(|k| u64::from(be32_at(&d, f.offset + 0x170 + 4 * k)) + header as u64)
                        .chain([u64::from(f.frame_size) - 4])
                        .collect();
                    let model = starts[0] == header as u64
                        && starts.iter().all(|s| s % 4 == 0)
                        && starts.windows(2).all(|w| w[0] < w[1]);
                    let p = frame_provenance(&d, &f);
                    assert_eq!(p == Provenance::Verified, model, "{name} row {r} bit {bit}");
                    if model {
                        consistent += 1;
                    } else {
                        caught += 1;
                        // No row runs past the frame; rows away from the changed boundary keep
                        // their sizes.
                        let g = extract_mb_grid(&d, &f).unwrap();
                        let room = (u64::from(f.frame_size) - header as u64 - 4) * 8;
                        assert!(g.row_bits.iter().flatten().all(|&b| b <= room));
                        for k in 0..rows {
                            if k + 1 != r && k != r && k != r + 1 {
                                assert_eq!(g.row_bits[k], clean.row_bits[k], "{name} {r} {bit}");
                            }
                        }
                    }
                }
            }
        }
    }
    eprintln!("table flips: {caught} not Verified, {consistent} consistent");
    assert!(caught > consistent);
}

#[test]
fn bit_flips_in_the_back_half_change_no_size() {
    // Row data is not decoded: a flip in it changes nothing read. A flip in the trailer is not
    // Verified.
    let (mut verified, mut not) = (0, 0);
    for (name, data, _) in CLIPS {
        for f in frames(data) {
            let clean = extract_mb_grid(data, &f).unwrap();
            let size = f.frame_size as usize;
            for at in (f.offset + size / 2..f.offset + size).step_by(7) {
                let mut d = data.to_vec();
                d[at] ^= 0x10;
                let g = extract_mb_grid(&d, &f).unwrap();
                assert!(no_new_size(&clean, &g), "{name} {at}");
                if frame_provenance(&d, &f) == Provenance::Verified {
                    verified += 1;
                } else {
                    not += 1;
                }
            }
            // Every trailer byte.
            for at in f.offset + size - 4..f.offset + size {
                let mut d = data.to_vec();
                d[at] ^= 0x10;
                assert_ne!(
                    frame_provenance(&d, &f),
                    Provenance::Verified,
                    "{name} {at}"
                );
            }
        }
    }
    eprintln!("back-half flips: {verified} Verified, {not} not");
    assert!(verified > 0);
}

#[test]
fn a_truncated_frame_is_not_verified_and_adds_no_size() {
    for (name, data, _) in CLIPS {
        for f in frames(data) {
            let clean = extract_mb_grid(data, &f).unwrap();
            let end = f.offset + f.frame_size as usize;
            for k in (f.offset..end).step_by(61) {
                let d = &data[..k];
                match extract_mb_grid(d, &f) {
                    None => assert!(k < f.offset + 0x280, "{name} cut {k}"),
                    Some(g) => {
                        assert!(no_new_size(&clean, &g), "{name} cut {k}");
                        assert_ne!(frame_provenance(d, &f), Provenance::Verified);
                    }
                }
            }
        }
    }
}

#[test]
fn interlaced_and_unknown_cid_frames_have_no_row_size() {
    // Interlaced (1104 lines per field, 69 rows each): the table holds one field's rows; the
    // other field's header is not read.
    let (_, data, _) = CLIPS[2];
    let mut d = data.to_vec();
    d[5] |= 2;
    let f = &frames(&d)[0];
    assert_eq!(f.mb_rows, 138);
    let g = extract_mb_grid(&d, f).unwrap();
    assert!(g.row_bits.iter().all(Option::is_none));
    assert_eq!(frame_provenance(&d, f), Provenance::Scaffold);
    // A CID outside the table: no frame size to place the trailer.
    let mut d = data.to_vec();
    d[0x28..0x2c].copy_from_slice(&9999u32.to_be_bytes());
    let f = &frames(&d)[0];
    let g = extract_mb_grid(&d, f).unwrap();
    assert!(g.row_bits.iter().all(Option::is_none));
    assert_eq!(frame_provenance(&d, f), Provenance::Scaffold);
}

#[test]
fn grids_are_capped_at_max_grid_blocks() {
    // A DNxHR LB header with 4096 x 64 macroblocks (= MAX_GRID_BLOCKS) has a grid; one row more
    // does not.
    let build = |rows: u16| {
        let mut d = vec![0u8; 0x280 + 16];
        d[..5].copy_from_slice(&[0, 0, 2, 0x80, 3]);
        d[0x18..0x1a].copy_from_slice(&(rows * 16).to_be_bytes());
        d[0x1a..0x1c].copy_from_slice(&65535u16.to_be_bytes());
        d[0x21] = 1 << 5;
        d[0x28..0x2c].copy_from_slice(&1274u32.to_be_bytes());
        d[0x16c..0x16e].copy_from_slice(&rows.to_be_bytes());
        d
    };
    let d = build(64);
    let f = &frames(&d)[0];
    assert_eq!(
        u64::from(f.mb_cols) * u64::from(f.mb_rows),
        MAX_GRID_BLOCKS as u64
    );
    assert_eq!(extract_mb_grid(&d, f).unwrap().bits.len(), MAX_GRID_BLOCKS);
    let d = build(65);
    let f = &frames(&d)[0];
    assert!(extract_mb_grid(&d, f).is_none());
    assert!(decode_outcome(&d, f).is_none());
    assert_eq!(frame_provenance(&d, f), Provenance::Scaffold);
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 256, failure_persistence: None, ..ProptestConfig::default() })]

    /// Cutting the data shorter never raises a frame's provenance, and the row sizes of a shorter
    /// cut are ones the longer cut has.
    #[test]
    fn cutting_more_never_ranks_higher(clip in 0usize..5, a in any::<prop::sample::Index>(), b in any::<prop::sample::Index>()) {
        let (_, data, _) = CLIPS[clip];
        let (k1, k2) = {
            let (x, y) = (a.index(data.len() + 1), b.index(data.len() + 1));
            (x.min(y), x.max(y))
        };
        for f in frames(data) {
            let (d1, d2) = (&data[..k1], &data[..k2]);
            prop_assert!(rank(frame_provenance(d1, &f)) <= rank(frame_provenance(d2, &f)));
            if let (Some(g1), Some(g2)) = (extract_mb_grid(d1, &f), extract_mb_grid(d2, &f)) {
                for (r1, r2) in g1.row_bits.iter().zip(&g2.row_bits) {
                    if r1.is_some() {
                        prop_assert_eq!(r1, r2);
                    }
                }
            }
        }
    }
}
