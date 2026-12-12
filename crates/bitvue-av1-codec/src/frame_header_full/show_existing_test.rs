//! `show_existing_frame` headers (#943): the type of the frame in the slot they name (spec 5.9.2,
//! `frame_type = RefFrameType[frame_to_show_map_idx]`) and, for a key frame, the refresh of every
//! slot (`refresh_frame_flags = allFrames`, spec 7.20/7.21) in the reference state.

use super::super::tests::{base_seq, find_seq_header_in};
use super::*;
use crate::ivf::{parse_ivf_frames, IvfFrame};
use crate::ref_slot_types::{HeaderEvent, RefSlotTypes};
use crate::sequence::parse_sequence_header;

const FILMGRAIN: &[u8] = include_bytes!("../../../../test_data/av1_aomenc_filmgrain.ivf");

/// The payload of a `show_existing_frame` header of `slot` for [`base_seq`] (no decoder model,
/// no timing info, no frame ids): the flag and `frame_to_show_map_idx`.
fn show_existing(slot: u8) -> [u8; 1] {
    [0x80 | slot << 4]
}

fn grain(seed: u64) -> FilmGrainInfo {
    FilmGrainInfo {
        enabled: true,
        seed,
        y_points: vec![(0, 40)],
        ..Default::default()
    }
}

/// `ref_state` with slot `slot` refreshed by a 64x32 frame of type `frame_type`, order hint 9 and
/// grain seed 77.
fn state_with(slot: u8, frame_type: FrameType) -> RefFrameState {
    let mut state = RefFrameState::new();
    refresh_ref_slots(
        &mut state,
        1 << slot,
        &SavedFrame {
            frame_type,
            order_hint: 9,
            segmentation: &Default::default(),
            gm_params: &[GM_IDENTITY_PARAMS; 8],
            size: (64, 32),
            film_grain: &grain(77),
        },
    );
    state
}

const AV1_TYPES: [FrameType; 4] = [
    FrameType::Key,
    FrameType::Inter,
    FrameType::IntraOnly,
    FrameType::Switch,
];

/// Equivalence classes x boundaries: each of the four AV1 frame types in slot 0 and in slot 7 (the
/// ends of `frame_to_show_map_idx`). The header has the slot's type, order hint and grain; only
/// a key frame changes the state, and then every slot holds what the shown slot held.
#[test]
fn a_show_existing_frame_has_the_type_of_the_frame_in_its_slot() {
    for slot in [0u8, 7] {
        for frame_type in AV1_TYPES {
            let mut state = state_with(slot, frame_type);
            let before = format!("{state:?}");
            let h = parse_frame_header_full(&show_existing(slot), &base_seq(), &mut state).unwrap();
            let case = format!("{frame_type:?} in slot {slot}");
            assert!(h.show_existing_frame && h.show_frame, "{case}");
            assert_eq!(h.frame_to_show_map_idx, Some(slot), "{case}");
            assert_eq!(h.frame_type, frame_type, "{case}");
            assert_eq!(h.order_hint, 9, "{case}");
            assert_eq!(h.film_grain, grain(77), "{case}");
            assert_eq!(h.refresh_frame_flags, None, "{case}");
            if frame_type == FrameType::Key {
                assert_eq!(state.ref_frame_type(), &[Some(FrameType::Key); 8], "{case}");
                assert_eq!(state.ref_order_hint(), &[9; 8], "{case}");
                assert_eq!(state.size, [(64, 32); 8], "{case}");
                assert!(state.film_grain.iter().all(|g| *g == grain(77)), "{case}");
            } else {
                assert_eq!(format!("{state:?}"), before, "{case}: nothing refreshed");
            }
        }
    }
}

/// Boundary: a slot no frame refreshed (the other end of the range, and every slot of a fresh
/// state) has no type to give -- `Unknown`, order hint 0, default grain -- and the state stays
/// as it was, even when another slot holds a key frame.
#[test]
fn a_show_existing_frame_of_an_empty_slot_is_unknown_and_refreshes_nothing() {
    for (filled, shown) in [(0u8, 7u8), (7, 0)] {
        let mut state = state_with(filled, FrameType::Key);
        let before = format!("{state:?}");
        let h = parse_frame_header_full(&show_existing(shown), &base_seq(), &mut state).unwrap();
        assert_eq!(h.frame_type, FrameType::Unknown, "slot {shown}");
        assert_eq!(h.order_hint, 0);
        assert_eq!(h.film_grain, FilmGrainInfo::default());
        assert_eq!(format!("{state:?}"), before);
    }
    let mut fresh = RefFrameState::new();
    for slot in 0..8 {
        let h = parse_frame_header_full(&show_existing(slot), &base_seq(), &mut fresh).unwrap();
        assert_eq!(h.frame_type, FrameType::Unknown);
    }
    assert_eq!(fresh.ref_frame_type(), &[None; 8]);
}

/// A key frame shown again makes every slot a key frame: a second `show_existing_frame`, of a
/// slot that held an inter frame before, now shows a key frame too (and refreshes again, which
/// changes nothing).
#[test]
fn after_a_key_frame_is_shown_again_every_slot_shows_a_key_frame() {
    let mut state = state_with(2, FrameType::Key);
    refresh_ref_slots(
        &mut state,
        1 << 5,
        &SavedFrame {
            frame_type: FrameType::Inter,
            order_hint: 4,
            segmentation: &Default::default(),
            gm_params: &[GM_IDENTITY_PARAMS; 8],
            size: (16, 16),
            film_grain: &grain(5),
        },
    );
    let seq = base_seq();
    let inter = parse_frame_header_full(&show_existing(5), &seq, &mut state.clone()).unwrap();
    assert_eq!((inter.frame_type, inter.order_hint), (FrameType::Inter, 4));
    parse_frame_header_full(&show_existing(2), &seq, &mut state).unwrap();
    let after = format!("{state:?}");
    let again = parse_frame_header_full(&show_existing(5), &seq, &mut state).unwrap();
    assert_eq!((again.frame_type, again.order_hint), (FrameType::Key, 9));
    assert_eq!(again.film_grain, grain(77));
    assert_eq!(format!("{state:?}"), after);
}

/// Error injection: a `show_existing_frame` header cut before its `display_frame_id` (frame ids
/// on) is an error, and the key frame in its slot refreshes nothing -- the state changes only
/// once the whole header has been read.
#[test]
fn error_injection_a_cut_header_refreshes_nothing() {
    let mut seq = base_seq();
    seq.frame_id_numbers_present = true;
    seq.additional_frame_id_length_minus_1 = Some(3);
    seq.delta_frame_id_length_minus_2 = Some(2);
    let mut state = state_with(3, FrameType::Key);
    let before = format!("{state:?}");
    assert!(parse_frame_header_full(&show_existing(3), &seq, &mut state).is_err());
    assert_eq!(format!("{state:?}"), before);
    // The whole header (8 id bits after the slot) does refresh.
    let whole = [0x80 | 3 << 4 | 0x0A, 0x50];
    let h = parse_frame_header_full(&whole, &seq, &mut state).unwrap();
    assert_eq!(h.frame_type, FrameType::Key);
    assert_eq!(state.ref_frame_type(), &[Some(FrameType::Key); 8]);
}

// ---- real streams ------------------------------------------------------------------------------

fn packets(data: &[u8]) -> (Vec<IvfFrame>, SequenceHeader) {
    let (_hdr, frames) = parse_ivf_frames(data).unwrap();
    let seq = parse_sequence_header(&find_seq_header_in(&frames).unwrap()).unwrap();
    (frames, seq)
}

/// An IVF of `chunks`, with `FILMGRAIN`'s file header.
fn ivf(chunks: &[&[u8]]) -> Vec<u8> {
    let mut out = FILMGRAIN[..32].to_vec();
    out[24..28].copy_from_slice(&(chunks.len() as u32).to_le_bytes());
    for (pts, data) in chunks.iter().enumerate() {
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&(pts as u64).to_le_bytes());
        out.extend_from_slice(data);
    }
    out
}

/// A temporal delimiter and a FrameHeader OBU holding [`show_existing`]`(slot)` (valid for
/// `FILMGRAIN`'s sequence header, which has no decoder model, timing info or frame ids).
fn show_existing_packet(slot: u8) -> [u8; 5] {
    [0x12, 0x00, 0x1A, 0x01, show_existing(slot)[0]]
}

/// Metamorphic (spec 7.21): once the key frame is shown again, the frames coded between it and
/// the repeat leave nothing behind, so [`thread_ref_state_before`] -- the state every consumer
/// starts a packet from -- is the same after `[key, packet 1, repeat of slot 0]` as after the key
/// frame alone (which refreshed every slot). `filmgrain` packet 1 codes four frames into slots
/// 1-4 with their own hints, sizes and grain. Synthetic: a decoder rejects a shown key frame shown
/// again, and aomenc's forward key frames gave streams that aomdec and dav1d both reject.
#[test]
fn metamorphic_a_key_frame_shown_again_erases_the_slots_written_since() {
    let (frames, seq) = packets(FILMGRAIN);
    let se0 = show_existing_packet(0);
    let stream = ivf(&[&frames[0].data, &frames[1].data, &se0]);
    let (repeated, _) = packets(&stream);
    let after_key = thread_ref_state_before(&frames, &seq, 1).unwrap();
    let after_repeat = thread_ref_state_before(&repeated, &seq, 3).unwrap();
    assert_eq!(format!("{after_repeat:?}"), format!("{after_key:?}"));
    // Without the repeat, packet 1's frames are there.
    let plain = thread_ref_state_before(&frames, &seq, 2).unwrap();
    assert_ne!(format!("{plain:?}"), format!("{after_key:?}"));
    assert_eq!(plain.ref_frame_type()[1..5], [Some(FrameType::Inter); 4]);
    // A repeat of a non-key frame (slot 4, packet 1's shown frame) leaves the state alone.
    let se4 = show_existing_packet(4);
    let stream = ivf(&[&frames[0].data, &frames[1].data, &se4]);
    let (repeated, _) = packets(&stream);
    let after_inter = thread_ref_state_before(&repeated, &seq, 3).unwrap();
    assert_eq!(format!("{after_inter:?}"), format!("{plain:?}"));
}

/// Differential: on every `show_existing_frame` header of eight clips from four encoders, the
/// parser's type agrees with two independent answers: the crate's own `RefSlotTypes` tracker
/// (fed only the headers' types and refresh flags) and a backward scan for the last header that
/// wrote the slot. FFmpeg's header reader (`trace_headers`, slots replayed) gives `INTER_FRAME`
/// for each of these 39 headers, as for all 77 such headers of the AV1 clips of test_data/.
#[test]
fn differential_every_show_existing_type_matches_two_independent_scans() {
    let clips: [&[u8]; 8] = [
        FILMGRAIN,
        include_bytes!("../../../../test_data/av1_aomenc_superres_random.ivf"),
        include_bytes!("../../../../test_data/av1_aomenc_194x72.ivf"),
        include_bytes!("../../../../test_data/av1_aomenc_76x44_screen.ivf"),
        include_bytes!("../../../../test_data/av1_aomenc_testsrc2.ivf"),
        include_bytes!("../../../../test_data/av1_rav1e_testsrc2.ivf"),
        include_bytes!("../../../../test_data/av1_svtav1_testsrc2.ivf"),
        include_bytes!("../../../../test_data/av1_fuzz_dav1d_frame_thread_hang.ivf"),
    ];
    let mut seen = 0;
    for (c, clip) in clips.iter().enumerate() {
        let (frames, seq) = packets(clip);
        let mut state = RefFrameState::new();
        let mut tracker = RefSlotTypes::default();
        let mut headers: Vec<FrameHeader> = Vec::new();
        for frame in &frames {
            for payload in find_frame_header_payloads(&frame.data) {
                let h = parse_frame_header_full(&payload, &seq, &mut state).unwrap();
                let event = if h.show_existing_frame {
                    HeaderEvent::ShowExisting {
                        slot: h.frame_to_show_map_idx.unwrap(),
                    }
                } else {
                    HeaderEvent::Coded {
                        frame_type: h.frame_type,
                        shown: h.show_frame,
                        refresh: h.refresh_frame_flags,
                    }
                };
                let tracked = tracker.apply(&[event]);
                if h.show_existing_frame {
                    seen += 1;
                    let slot = h.frame_to_show_map_idx.unwrap();
                    let scanned = headers
                        .iter()
                        .rev()
                        .find(|e| {
                            !e.show_existing_frame
                                && e.refresh_frame_flags.unwrap() >> slot & 1 == 1
                        })
                        .map(|e| e.frame_type);
                    assert_eq!(Some(h.frame_type), tracked, "clip {c}");
                    assert_eq!(Some(h.frame_type), scanned, "clip {c}");
                    assert_eq!(h.frame_type, FrameType::Inter, "clip {c}");
                }
                headers.push(h);
            }
        }
    }
    assert_eq!(seen, 39);
}
