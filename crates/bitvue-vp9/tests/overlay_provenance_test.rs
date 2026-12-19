bitvue_test_alloc::install!();

// Frame provenance of the VP9 overlay grids on the clips in test_data (#1133). The crate decodes
// no tile data, so every frame is Scaffold and the grids hold only what the uncompressed header
// determines: the qindex when every segment shares it (8.6.1), Intra in FrameIsIntra frames, no
// motion vector, no partition block. Damaged frames give the same or an error, never a value.

use bitvue_engine::mv_overlay::BlockMode;
use bitvue_engine::qp_heatmap::QP_MISSING;
use bitvue_vp9::*;
use proptest::prelude::*;

/// The frames of every packet of an IVF clip.
fn frames(name: &str) -> Vec<Vec<u8>> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test_data");
    let data = std::fs::read(root.join(name)).unwrap_or_else(|e| panic!("{name}: {e}"));
    let mut pos = 32;
    let mut out = Vec::new();
    while pos + 12 <= data.len() {
        let size = u32::from_le_bytes(data[pos..pos + 4].try_into().unwrap()) as usize;
        let packet = &data[pos + 12..pos + 12 + size];
        out.extend(
            extract_frames(packet)
                .unwrap()
                .into_iter()
                .map(|f| f.to_vec()),
        );
        pos += 12 + size;
    }
    out
}

const CLIPS: [&str; 4] = [
    "sample_vp9.ivf",
    "vp9_libvpx_4160x16_tiles.ivf",
    "vp9_libvpx_576x32_resize.ivf",
    "vp9_test.ivf",
];

fn rank(p: Provenance) -> u8 {
    match p {
        Provenance::Scaffold => 0,
        Provenance::Unverified => 1,
        Provenance::Verified => 2,
    }
}

/// The grids of `h` hold only header-inferred values (see the module docs of
/// `overlay_extraction`).
fn assert_no_filler(h: &FrameHeader, what: &str) {
    assert_eq!(frame_provenance(h), Provenance::Scaffold, "{what}");
    let Ok(qp) = extract_qp_grid(h) else {
        return;
    };
    let seg = &h.segmentation;
    let alt_q = seg.enabled && seg.feature_enabled.iter().any(|f| f[0]);
    for &q in &qp.qp {
        if h.show_existing_frame {
            assert_eq!(q, QP_MISSING, "{what}: QP of show_existing_frame");
        } else if !alt_q {
            assert_eq!(q, i16::from(h.quantization.base_q_idx), "{what}: QP");
        } else {
            assert!(q == QP_MISSING || (0..=255).contains(&q), "{what}: QP");
        }
    }
    let mv = extract_mv_grid(h).unwrap();
    assert!(
        mv.mv_l0.iter().chain(&mv.mv_l1).all(|v| v.is_missing()),
        "{what}: MV"
    );
    let intra = !h.show_existing_frame && h.is_intra_only();
    let want = if intra {
        BlockMode::Intra
    } else {
        BlockMode::None
    };
    assert!(mv.mode.unwrap().iter().all(|&m| m == want), "{what}: modes");
    assert!(
        extract_partition_grid(h).unwrap().blocks.is_empty(),
        "{what}: blocks"
    );
}

#[test]
fn real_clips_give_the_expected_provenance() {
    let mut counted = 0;
    for name in CLIPS {
        let mut state = Vp9HeaderState::default();
        let mut intra = 0;
        for (i, f) in frames(name).iter().enumerate() {
            let h = parse_frame_header_with_state(f, &mut state).unwrap();
            let o = decode_outcome(&h).unwrap();
            assert_eq!(o.units_decoded, 0, "{name} frame {i}");
            assert_eq!(
                o.units_total,
                h.width.div_ceil(64) * h.height.div_ceil(64),
                "{name} frame {i}"
            );
            assert_no_filler(&h, &format!("{name} frame {i}"));
            intra += usize::from(h.is_intra_only() && !h.show_existing_frame);
            counted += 1;
        }
        assert!(intra >= 1, "{name}: no intra frame");
    }
    assert!(counted >= 90, "{counted} frames");
}

/// Error injection: each frame cut short, its back half flipped, and an empty frame. The header
/// either fails to parse or gives grids with no filled-in value; never anything but Scaffold.
#[test]
fn damaged_frames_carry_no_filler() {
    for name in CLIPS {
        let fs = frames(name);
        for (i, f) in fs.iter().enumerate() {
            let what = format!("{name} frame {i}");
            for len in [0, 1, f.len() / 4, f.len() / 2, f.len() - 1] {
                if let Ok(h) = parse_frame_header(&f[..len]) {
                    assert_no_filler(&h, &format!("{what} cut to {len}"));
                }
            }
            let mut bad = f.clone();
            let half = bad.len() / 2;
            for b in &mut bad[half..] {
                *b = !*b;
            }
            if let Ok(h) = parse_frame_header(&bad) {
                assert_no_filler(&h, &format!("{what} flipped"));
            }
        }
    }
    assert!(parse_frame_header(&[]).is_err());
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(128))]

    /// Monotonicity: cutting a frame shorter never raises its provenance.
    #[test]
    fn damaging_more_never_raises_provenance(
        clip in any::<prop::sample::Index>(),
        frame in any::<prop::sample::Index>(),
        a in 0.0f64..1.0,
        b in 0.0f64..1.0,
    ) {
        let fs = frames(CLIPS[clip.index(CLIPS.len())]);
        let f = &fs[frame.index(fs.len())];
        let (short, long) = if a < b { (a, b) } else { (b, a) };
        let p = |frac: f64| {
            parse_frame_header(&f[..(f.len() as f64 * frac) as usize])
                .map_or(0, |h| rank(frame_provenance(&h)))
        };
        let full = parse_frame_header(f).map_or(0, |h| rank(frame_provenance(&h)));
        prop_assert!(p(short) <= p(long) && p(long) <= full);
    }
}
