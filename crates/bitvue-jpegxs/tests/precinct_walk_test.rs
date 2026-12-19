bitvue_test_alloc::install!();

// The slice and precinct walk on real codestreams and on damaged ones (#1133, lesson L3).
//
// Every SVT-JPEG-XS codestream in `test_data` is read to its last precinct and ends exactly at
// its EOC, so every frame is Verified. Damage never leaves a frame Verified with a precinct
// size that differs from the undamaged one, and never adds a value where the walk stopped.

use bitvue_jpegxs::{
    decode_outcome, extract_jpegxs_frames, extract_precinct_map, frame_provenance, walk_precincts,
    PrecinctWalk, Provenance,
};
use proptest::prelude::*;

const CLIPS: [(&str, &[u8]); 6] = [
    (
        "422_10bit",
        include_bytes!("../../../test_data/jpegxs_svt_64x32_422_10bit.jxs"),
    ),
    (
        "rgb_rct",
        include_bytes!("../../../test_data/jpegxs_svt_70x38_rgb_rct.jxs"),
    ),
    (
        "nlt_quadratic",
        include_bytes!("../../../test_data/jpegxs_svt_64x32_nlt_quadratic.jxs"),
    ),
    (
        "nlt_extended",
        include_bytes!("../../../test_data/jpegxs_svt_64x32_nlt_extended.jxs"),
    ),
    (
        "420",
        include_bytes!("../../../test_data/jpegxs_svt_64x24_420.jxs"),
    ),
    (
        "444_lossless",
        include_bytes!("../../../test_data/jpegxs_svt_40x18_444_lossless.jxs"),
    ),
];

fn rank(p: Provenance) -> u8 {
    match p {
        Provenance::Scaffold => 0,
        Provenance::Unverified => 1,
        Provenance::Verified => 2,
    }
}

fn provenance(w: &PrecinctWalk) -> Provenance {
    let read = w.precincts_read();
    if read == w.precincts.len() && read > 0 {
        Provenance::Verified
    } else if read == 0 {
        Provenance::Scaffold
    } else {
        Provenance::Unverified
    }
}

/// The codestreams of every clip: (clip name, codestream bytes).
fn codestreams() -> Vec<(&'static str, Vec<u8>)> {
    let mut out = Vec::new();
    for (name, clip) in CLIPS {
        for f in extract_jpegxs_frames(clip, 0).unwrap().frames {
            out.push((name, clip[f.offset..f.offset + f.size].to_vec()));
        }
    }
    out
}

/// Every precinct `damaged` read holds the size `clean` holds at the same place.
fn no_new_size(clean: &PrecinctWalk, damaged: &PrecinctWalk) -> bool {
    damaged.precincts.len() == clean.precincts.len()
        && damaged
            .precincts
            .iter()
            .zip(&clean.precincts)
            .all(|(d, c)| d.is_none() || d.map(|d| d.coded_bytes()) == c.map(|c| c.coded_bytes()))
}

#[test]
fn real_clips_are_verified_to_the_last_precinct() {
    // (clip, frames, precincts per frame, header bytes per precinct)
    let want = [
        ("422_10bit", 2, 8, 13),
        ("rgb_rct", 1, 19, 10),
        ("nlt_quadratic", 1, 8, 13),
        ("nlt_extended", 1, 8, 13),
        ("420", 1, 6, 10),
        ("444_lossless", 1, 9, 9),
    ];
    for ((name, clip), (want_name, frames, precincts, header)) in CLIPS.into_iter().zip(want) {
        assert_eq!(name, want_name);
        let r = extract_jpegxs_frames(clip, 0).unwrap();
        assert_eq!(r.frames.len(), frames, "{name}");
        for f in &r.frames {
            let o = decode_outcome(clip, f).unwrap();
            assert_eq!(
                (o.units_total, o.units_decoded, o.end_conformant),
                (precincts, precincts, true),
                "{name}"
            );
            assert_eq!(frame_provenance(clip, f), Provenance::Verified, "{name}");
            let m = extract_precinct_map(clip, f).unwrap();
            assert!(m.bits.iter().all(Option::is_some), "{name}");
            let w = walk_precincts(&clip[f.offset..f.offset + f.size]).unwrap();
            assert!(w
                .precincts
                .iter()
                .all(|p| p.unwrap().header_bytes == header));
        }
    }
}

#[test]
fn q_and_r_of_the_first_rct_precincts() {
    // Read off the codestream by hand: Lprc, Q, R of the first three precincts of slice 0.
    let (_, clip) = CLIPS[1];
    let f = &extract_jpegxs_frames(clip, 0).unwrap().frames[0];
    let m = extract_precinct_map(clip, f).unwrap();
    assert_eq!(
        &m.bits[..3],
        [
            Some((10 + 55) * 8),
            Some((10 + 57) * 8),
            Some((10 + 47) * 8)
        ]
    );
    assert_eq!(&m.quantization[..3], [Some(12), Some(11), Some(11)]);
    assert_eq!(&m.refinement[..3], [Some(1), Some(13), Some(1)]);
}

#[test]
fn a_truncated_codestream_is_not_verified_and_keeps_only_whole_slices() {
    let mut cuts = 0;
    for (name, cs) in codestreams() {
        let clean = walk_precincts(&cs).unwrap();
        for k in 2..cs.len() - 2 {
            let mut d = cs[..k].to_vec();
            d.extend([0xFF, 0x11]);
            let Some(w) = walk_precincts(&d) else {
                continue; // the cut is inside the header
            };
            assert_ne!(provenance(&w), Provenance::Verified, "{name} cut {k}");
            assert!(no_new_size(&clean, &w), "{name} cut {k}");
            cuts += 1;
        }
    }
    eprintln!("cuts: {cuts}");
    assert!(cuts > 5000, "{cuts}");
}

#[test]
fn corrupt_size_fields_are_not_verified() {
    for (name, cs) in codestreams() {
        let clean = walk_precincts(&cs).unwrap();
        for (i, p) in clean.precincts.iter().enumerate() {
            let p = p.unwrap();
            // Lprc one more, one less, and its top byte set.
            for delta in [1i64, -1, 0x10000] {
                let lprc = i64::from(p.lprc) + delta;
                if lprc < 0 {
                    continue;
                }
                let mut d = cs.clone();
                d[p.offset..p.offset + 3].copy_from_slice(&(lprc as u32).to_be_bytes()[1..]);
                let w = walk_precincts(&d).unwrap();
                assert_ne!(provenance(&w), Provenance::Verified, "{name} {i} {delta}");
                assert!(no_new_size(&clean, &w), "{name} {i} {delta}");
                // Every precinct of the slice holding the bad one, and after it, is missing.
                assert!(w.precincts[i].is_none(), "{name} {i} {delta}");
                assert!(w.precincts[i..].iter().all(Option::is_none));
            }
        }
        // Every SLH: Yslh and Lslh.
        let slhs: Vec<usize> = (0..cs.len() - 6)
            .filter(|&j| {
                cs[j..j + 4] == [0xFF, 0x20, 0x00, 0x04]
                    && clean.precincts.iter().any(|p| p.unwrap().offset == j + 6)
            })
            .collect();
        assert!(!slhs.is_empty());
        for &j in &slhs {
            for (at, v) in [(j + 5, cs[j + 5] ^ 1), (j + 3, 6)] {
                let mut d = cs.clone();
                d[at] = v;
                let w = walk_precincts(&d).unwrap();
                assert_ne!(provenance(&w), Provenance::Verified, "{name} slh {j}");
                assert!(no_new_size(&clean, &w));
            }
        }
        // Lcod (PIH payload bytes 0..4, after SOC, the PIH marker and Lpih; CAP may come first).
        let pih = (0..cs.len() - 1)
            .find(|&j| cs[j..j + 2] == [0xFF, 0x12])
            .unwrap();
        let mut d = cs.clone();
        d[pih + 7] ^= 1;
        assert_ne!(
            provenance(&walk_precincts(&d).unwrap()),
            Provenance::Verified,
            "{name} lcod"
        );
    }
}

#[test]
fn bit_flips_in_the_back_half_never_leave_a_wrong_size_verified() {
    // A flipped bit inside packet data changes nothing the walk reads (it does not decode
    // packets) and the frame stays Verified with every size right. A flipped bit in a size
    // field, an SLH or the EOC is not Verified. A flipped bit in Q or R is read as it is.
    let (mut verified, mut not_verified) = (0, 0);
    for (name, cs) in codestreams() {
        let clean = walk_precincts(&cs).unwrap();
        for at in cs.len() / 2..cs.len() {
            for bit in [0u8, 3, 7] {
                let mut d = cs.clone();
                d[at] ^= 1 << bit;
                let Some(w) = walk_precincts(&d) else {
                    continue;
                };
                assert!(no_new_size(&clean, &w), "{name} {at}:{bit}");
                if provenance(&w) == Provenance::Verified {
                    verified += 1;
                } else {
                    not_verified += 1;
                }
            }
        }
    }
    // Most flips land in packet data; some hit a size field, an SLH or the EOC.
    eprintln!("back-half flips: {verified} Verified, {not_verified} not");
    assert!(
        verified > 0 && not_verified > 0,
        "{verified} {not_verified}"
    );
}

#[test]
fn no_slice_data_is_scaffold() {
    for (name, cs) in codestreams() {
        // Cut right after the first SLH, EOC re-appended.
        let clean = walk_precincts(&cs).unwrap();
        let first = clean.precincts[0].unwrap().offset;
        let mut d = cs[..first].to_vec();
        d.extend([0xFF, 0x11]);
        let w = walk_precincts(&d).unwrap();
        assert_eq!(provenance(&w), Provenance::Scaffold, "{name}");
        assert!(w.precincts.iter().all(Option::is_none));
    }
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 256, failure_persistence: None, ..ProptestConfig::default() })]

    /// Cutting a codestream shorter never raises its provenance, and the precincts a shorter cut
    /// reads are the ones a longer cut reads, with the same values.
    #[test]
    fn cutting_more_never_ranks_higher(clip in 0usize..7, a in any::<prop::sample::Index>(), b in any::<prop::sample::Index>()) {
        let all = codestreams();
        let (_, cs) = &all[clip % all.len()];
        let (k1, k2) = {
            let (x, y) = (a.index(cs.len() + 1), b.index(cs.len() + 1));
            (x.min(y), x.max(y))
        };
        let cut = |k: usize| {
            let mut d = cs[..k].to_vec();
            if k < cs.len() {
                d.extend([0xFF, 0x11]);
            }
            walk_precincts(&d)
        };
        let (w1, w2) = (cut(k1), cut(k2));
        match (&w1, &w2) {
            (Some(w1), Some(w2)) => {
                prop_assert!(rank(provenance(w1)) <= rank(provenance(w2)));
                for (p1, p2) in w1.precincts.iter().zip(&w2.precincts) {
                    if p1.is_some() {
                        prop_assert_eq!(p1, p2);
                    }
                }
            }
            // A cut inside the header has no layout; a longer cut may have one.
            (None, _) => {}
            (Some(_), None) => prop_assert!(false, "longer cut lost the layout"),
        }
    }
}
