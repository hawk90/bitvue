//! `index_ivf_av1` pinned over whole fixture clips and over seeded corruptions of them: every
//! unit it builds (type, offsets, frame type, timestamps, reference frames, QP) and every
//! diagnostic (severity, frame, message), plus its cancellation behaviour.

use super::index_ivf_av1;
use bitvue_engine::event::Severity;
use bitvue_engine::StreamId;
use std::sync::atomic::{AtomicBool, Ordering};

const IVF_HEADER_SIZE: usize = 32;

fn fnv(hash: &mut u64, bytes: &[u8]) {
    for b in bytes {
        *hash ^= u64::from(*b);
        *hash = hash.wrapping_mul(0x100000001b3);
    }
}

fn noise(seed: u64, len: usize) -> Vec<u8> {
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 24) as u8
        })
        .collect()
}

/// Folds what indexing `data` yields into `hash`; returns the unit and diagnostic counts, or
/// `None` for a cancelled run.
fn fold(hash: &mut u64, data: &[u8], cancel: &AtomicBool) -> Option<(usize, usize)> {
    match index_ivf_av1(data, StreamId::A, cancel) {
        Err(e) => {
            fnv(hash, format!("E{e:?}").as_bytes());
            Some((0, 0))
        }
        Ok(None) => {
            fnv(hash, b"cancelled");
            None
        }
        Ok(Some((header, units, diagnostics))) => {
            fnv(
                hash,
                format!("{}x{}", header.width, header.height).as_bytes(),
            );
            for unit in &units {
                // `poc` / `display_order` / `picture_type` came after these hashes were recorded;
                // AV1 units never set them, so the folded text is the one the hashes were
                // recorded from.
                assert_eq!((unit.poc, unit.display_order), (None, None));
                assert!(unit.picture_type.is_none());
                let text = format!("{unit:?}")
                    .replace(", poc: None, display_order: None, picture_type: None", "");
                fnv(hash, text.as_bytes());
            }
            for event in &diagnostics {
                if let bitvue_engine::Event::DiagnosticAdded { diagnostic: d } = event {
                    let severity = match d.severity {
                        Severity::Warn => "warn",
                        _ => "other",
                    };
                    fnv(
                        hash,
                        format!("{severity} {:?} {}", d.frame_index, d.message).as_bytes(),
                    );
                }
            }
            Some((units.len(), diagnostics.len()))
        }
    }
}

fn clip_hash(ivf: &[u8]) -> (u64, usize, usize) {
    let mut hash = 0xcbf29ce484222325u64;
    let (units, diagnostics) = fold(&mut hash, ivf, &AtomicBool::new(false)).unwrap();
    (hash, units, diagnostics)
}

macro_rules! clip_case {
    ($name:ident, $file:literal, $hash:expr) => {
        #[test]
        fn $name() {
            let ivf = include_bytes!(concat!("../../../test_data/", $file));
            let (hash, units, _) = clip_hash(ivf);
            assert!(units > 0);
            assert_eq!(hash, $hash);
        }
    };
}

// Re-recorded for #953 (aomenc, rav1e, svtav1): `ref_frames` name the frame that shows a hidden
// picture instead of the packet that decoded it. Folding units with `ref_frames` cleared gives the
// same hash on main and after the change for all three clips and the corruption sweep.
clip_case!(fixture_clip, "av1_test.ivf", 2838956800918720484);
clip_case!(aomenc_clip, "av1_aomenc_testsrc2.ivf", 10660705902426305226);
clip_case!(rav1e_clip, "av1_rav1e_testsrc2.ivf", 8246762263775025015);
clip_case!(svtav1_clip, "av1_svtav1_testsrc2.ivf", 4835450629132164319);
clip_case!(tiles5_clip, "av1_aomenc_tiles5.ivf", 16582806326677311973);
clip_case!(
    tile_groups_clip,
    "av1_aomenc_tilegroups.ivf",
    819574246088524650
);

/// The unit of a packet describes the picture the packet *shows*, not its first frame (#454,
/// #455). Packet 1 of this clip has three hidden frames before the shown one, and packets 2, 5 and
/// 8 only repeat an earlier frame (`show_existing_frame`). The expected values are what FFmpeg's
/// `trace_headers` bitstream filter (the shown frame's `base_q_idx`) and dav1d (the picture type)
/// report for the clip; both are AV1 readers written independently of this repository.
#[test]
fn every_unit_reports_the_picture_its_packet_shows() {
    let (_, units, diagnostics) = index_ivf_av1(CLIP, StreamId::A, &AtomicBool::new(false))
        .unwrap()
        .unwrap();
    assert!(diagnostics.is_empty());

    let types: Vec<_> = units
        .iter()
        .map(|u| u.frame_type.as_deref().unwrap())
        .collect();
    assert_eq!(
        types,
        ["I", "P", "P", "P", "P", "P", "P", "P", "P", "P", "P", "P"]
    );

    let qps: Vec<_> = units.iter().map(|u| u.qp_avg).collect();
    assert_eq!(
        qps,
        [
            Some(14),
            Some(85), // after hidden frames of 52, 69 and 77
            None,     // repeats a frame: the header carries no quantiser
            Some(85),
            Some(86),
            None,
            Some(88),
            Some(89),
            None,
            Some(90),
            Some(91),
            Some(92),
        ]
    );

    // A repeated frame references nothing. Packet 1's shown frame references the hidden frames
    // decoded before it in the same packet as the frames that show them: order hint 2 is shown
    // by packet 2, 5 by packet 5, and 11 is overlaid in packet 11 (#953).
    for repeated in [2, 5, 8] {
        assert_eq!(units[repeated].ref_frames, None, "unit {repeated}");
    }
    assert_eq!(units[1].ref_frames, Some(vec![0, 0, 0, 0, 2, 5, 11]));
    assert_eq!(units[3].ref_frames, Some(vec![2, 1, 0, 0, 5, 0, 11]));
}

/// Start of every frame payload of an IVF file (each frame has a 12-byte header whose first four
/// bytes are the payload size).
fn payload_starts(ivf: &[u8]) -> Vec<usize> {
    let mut starts = Vec::new();
    let mut at = IVF_HEADER_SIZE;
    while at + 12 <= ivf.len() {
        starts.push(at + 12);
        let size = u32::from_le_bytes(ivf[at..at + 4].try_into().unwrap()) as usize;
        at += 12 + size;
    }
    starts
}

/// Inverts a few bytes in the first 20 bytes (OBU headers and the start of the frame header) of
/// some of the first frames, so some frame headers stop parsing: the sweep reaches the
/// basic-parser fallback, the "stop tracking references" path and the "no frame OBU" diagnostics.
fn corrupted(ivf: &[u8], seed: u64) -> Vec<u8> {
    let mut data = ivf.to_vec();
    let starts = payload_starts(ivf);
    let rolls = noise(seed, 4 * 8);
    for chunk in rolls.chunks(8) {
        let r = u64::from_le_bytes(chunk.try_into().unwrap());
        let frame = (r % 12) as usize % starts.len();
        let at = starts[frame] + (r >> 8) as usize % 20;
        if at < data.len() {
            data[at] = !data[at];
        }
    }
    data
}

fn corruption_sweep(ivf: &[u8], seeds: std::ops::RangeInclusive<u64>) -> (u64, usize, usize) {
    let mut hash = 0xcbf29ce484222325u64;
    let (mut with_diagnostics, mut errors) = (0, 0);
    for seed in seeds {
        let data = corrupted(ivf, seed);
        match fold(&mut hash, &data, &AtomicBool::new(false)) {
            Some((0, 0)) => errors += 1,
            Some((_, diagnostics)) => with_diagnostics += usize::from(diagnostics > 0),
            None => unreachable!("the flag is never set"),
        }
    }
    (hash, with_diagnostics, errors)
}

const CLIP: &[u8] = include_bytes!("../../../test_data/av1_aomenc_testsrc2.ivf");

#[test]
fn the_corruption_sweep_reaches_diagnostics() {
    let (_, with_diagnostics, _) = corruption_sweep(CLIP, 1..=60);
    assert!(with_diagnostics > 20, "{with_diagnostics}");
}

#[test]
fn corrupted_clips_are_pinned() {
    // Re-recorded for #554: frames whose corrupted header reads as intra-only or switch are now
    // labelled "IO"/"SW" instead of "I". Mapping those two labels back to "I" reproduces the
    // previous value 3740497106734397439, so nothing else about the indexing changed.
    // Re-recorded for #928: 8 of the 60 seeds flip a packet size field. Seeds 1, 47 and 50 make it
    // exceed the IVF limit, which failed the whole index and now keeps the packets before it;
    // seeds 7, 33, 38, 39 and 51 cut the packet short, now reported as a Container warning.
    // Folding those three as the old error and leaving out the Container warning reproduces the
    // previous value 5729142033021658462.
    // Re-recorded for #953: only `ref_frames` changed (see the clip cases above).
    assert_eq!(corruption_sweep(CLIP, 1..=60).0, 10658138549125094626);
}

/// #928: a clip cut inside its last payload, and one with a garbage packet size after its last
/// packet, index every whole packet (the same units as the whole clip's) and report the cut
/// once, as a Container warning at the byte where it starts.
#[test]
fn a_cut_or_garbage_packet_size_keeps_the_earlier_units_and_warns_once() {
    let (_, whole, _) = index_ivf_av1(CLIP, StreamId::A, &AtomicBool::new(false))
        .unwrap()
        .unwrap();
    let last_start = *payload_starts(CLIP).last().unwrap() - 12;
    let mut garbage = CLIP.to_vec();
    garbage.extend(u32::MAX.to_le_bytes());
    garbage.extend([0; 8]);
    for (what, data, kept, at) in [
        ("cut", &CLIP[..CLIP.len() - 1], whole.len() - 1, last_start),
        ("garbage", &garbage[..], whole.len(), CLIP.len()),
    ] {
        let (_, units, diagnostics) = index_ivf_av1(data, StreamId::A, &AtomicBool::new(false))
            .unwrap()
            .unwrap();
        assert_eq!(units.len(), kept, "{what}");
        for (i, (a, b)) in units.iter().zip(&whole).enumerate() {
            let without_refs = |u: &bitvue_engine::UnitNode| {
                let mut u = u.clone();
                u.ref_frames = None;
                format!("{u:?}")
            };
            assert_eq!(without_refs(a), without_refs(b), "{what}");
            // The cut loses packet 11, the overlay that shows the hidden ALTREF of order hint 11
            // decoded in packet 1: with nothing showing it, that picture is the packet that
            // decoded it (#953), so a reference to it reads 1 (and frame 1 does not list itself).
            let expected = b.ref_frames.as_ref().map(|refs| {
                refs.iter()
                    .map(|&r| if what == "cut" && r == 11 { 1 } else { r })
                    .filter(|&r| r != i)
                    .collect::<Vec<_>>()
            });
            assert_eq!(a.ref_frames, expected, "{what} unit {i}");
        }
        let [bitvue_engine::Event::DiagnosticAdded { diagnostic: d }] = &diagnostics[..] else {
            panic!("{what}: {diagnostics:?}");
        };
        assert_eq!(d.severity, Severity::Warn, "{what}");
        assert_eq!(
            d.category,
            bitvue_engine::event::Category::Container,
            "{what}"
        );
        assert_eq!(d.offset_bytes, at as u64, "{what}");
        assert_eq!(d.frame_index, None, "{what}");
        assert!(
            d.message
                .starts_with(&format!("IVF packet {kept} at byte {at}: ")),
            "{what}: {}",
            d.message
        );
    }
}

#[test]
fn a_set_cancel_flag_stops_before_the_first_frame() {
    let mut hash = 0;
    assert!(fold(&mut hash, CLIP, &AtomicBool::new(true)).is_none());
}

/// Was `a_cancel_flag_raised_later_is_noticed_per_frame`, whose body set the flag before the
/// run (the same case as the test above). The flag is read before each frame, so a file with no
/// frame finishes even with the flag set, and one with a frame does not.
#[test]
fn the_cancel_flag_is_read_before_each_frame_not_once_per_run() {
    let flag = AtomicBool::new(false);
    flag.store(true, Ordering::SeqCst);
    let header_only = &CLIP[..IVF_HEADER_SIZE];
    assert!(index_ivf_av1(header_only, StreamId::A, &flag)
        .unwrap()
        .is_some());
    let first_packet = IVF_HEADER_SIZE
        + 12
        + u32::from_le_bytes(
            CLIP[IVF_HEADER_SIZE..IVF_HEADER_SIZE + 4]
                .try_into()
                .unwrap(),
        ) as usize;
    assert!(index_ivf_av1(&CLIP[..first_packet], StreamId::A, &flag)
        .unwrap()
        .is_none());
}

/// Without a sequence header the full parser never runs, every frame falls back to
/// `parse_frame_header_basic`, and that parser's `base_q_idx` is wrong on nearly every frame (the
/// key frame reads 128 where the real value is 14, #444): no `qp_avg` is better than a wrong one.
#[test]
fn a_frame_read_by_the_basic_parser_reports_no_qp() {
    let (td, seq) = (IVF_HEADER_SIZE + 12, IVF_HEADER_SIZE + 12 + 2);
    assert_eq!(&CLIP[td..td + 2], [0x12, 0x00], "temporal delimiter");
    assert_eq!(
        &CLIP[seq..seq + 2],
        [0x0a, 0x0b],
        "an 11-byte sequence header"
    );
    let mut stripped = CLIP.to_vec();
    stripped.drain(seq..seq + 13);
    let size = u32::from_le_bytes(
        stripped[IVF_HEADER_SIZE..IVF_HEADER_SIZE + 4]
            .try_into()
            .unwrap(),
    );
    stripped[IVF_HEADER_SIZE..IVF_HEADER_SIZE + 4].copy_from_slice(&(size - 13).to_le_bytes());

    let (_, units, _) = index_ivf_av1(&stripped, StreamId::A, &AtomicBool::new(false))
        .unwrap()
        .unwrap();
    assert!(units.len() > 10);
    let frames: Vec<_> = units.iter().filter(|u| u.frame_type.is_some()).collect();
    assert!(
        !frames.is_empty(),
        "the basic parser still types the frames"
    );
    assert!(
        frames.iter().all(|u| u.qp_avg.is_none()),
        "{:?}",
        frames.iter().map(|u| u.qp_avg).collect::<Vec<_>>()
    );
}

/// #953: every unit's `ref_frames` over every multi-frame AV1 clip is the FFmpeg replay of
/// `bitvue-av1-codec/tests/reference_pictures_oracle.txt` (see `scripts/av1_reference_oracle.py`),
/// less empty slots and the unit itself; a repeated frame (`=`) lists none.
#[test]
fn ref_frames_match_the_ffmpeg_oracle_on_every_clip() {
    let oracle = include_str!("../../bitvue-av1-codec/tests/reference_pictures_oracle.txt");
    let mut failures = Vec::new();
    for (clip, cells) in oracle.lines().map(|l| l.split_once('\t').unwrap()) {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../test_data")
            .join(clip);
        let data = std::fs::read(path).unwrap();
        let (_, units, diagnostics) = index_ivf_av1(&data, StreamId::A, &AtomicBool::new(false))
            .unwrap()
            .unwrap();
        assert!(diagnostics.is_empty(), "{clip}: {diagnostics:?}");
        let expected: Vec<Option<Vec<usize>>> = cells
            .split(' ')
            .enumerate()
            .map(|(i, cell)| {
                (cell != "-" && !cell.starts_with('=')).then(|| {
                    cell.split(',')
                        .filter_map(|f| f.parse().ok())
                        .filter(|&f| f != i)
                        .collect()
                })
            })
            .collect();
        let got: Vec<_> = units.iter().map(|u| u.ref_frames.clone()).collect();
        if got != expected {
            failures.push(format!("{clip}\n  ffmpeg: {expected:?}\n  bitvue: {got:?}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
