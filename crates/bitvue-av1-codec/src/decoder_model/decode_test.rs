//! `decode_process()` (spec E.5.2) on hand-made frame lists.

use super::*;

fn frame(frame_type: FrameType, show_frame: bool, refresh: u8) -> FrameRecord {
    FrameRecord {
        packet: 0,
        show_existing_frame: false,
        show_frame,
        frame_type,
        frame_to_show_map_idx: 0,
        refresh_frame_flags: refresh,
        luma_samples: 100,
        buffer_removal_time: None,
        frame_presentation_time: None,
        coded_bits: 0,
    }
}

fn show_existing(slot: u8) -> FrameRecord {
    FrameRecord {
        show_existing_frame: true,
        show_frame: true,
        frame_to_show_map_idx: slot,
        luma_samples: 0,
        ..frame(FrameType::Key, true, 0)
    }
}

/// Decoding takes 100 luma samples / 10 000 per second = 10 ms a frame.
fn config(presentation: Option<&[f64]>) -> DecodeConfig<'_> {
    DecodeConfig {
        max_decode_rate: 10_000.0,
        initial_display_delay: 1,
        presentation,
    }
}

fn kinds(outcome: &DecodeOutcome) -> Vec<ViolationKind> {
    outcome.violations.iter().map(|v| v.0).collect()
}

/// Resource availability mode: the first DFG goes at `decoder_buffer_delay ÷ 90 000`, each next one
/// as soon as the decoder is done with the one before.
#[test]
fn resource_availability_removals_follow_the_decoder_back_to_back() {
    let frames = [
        frame(FrameType::Key, true, 0xFF),
        frame(FrameType::Inter, true, 0x01),
        frame(FrameType::Inter, true, 0x02),
    ];
    let presentation = [0.0, 1.0, 2.0];
    let outcome = decode_process(
        &frames,
        &config(Some(&presentation)),
        &Removal::Resource { first_removal: 0.5 },
    );
    assert_eq!(outcome.removal.len(), 3);
    for (got, want) in outcome.removal.iter().zip([0.5, 0.51, 0.52]) {
        assert!((got - want).abs() < 1e-9, "{:?}", outcome.removal);
    }
    assert!(outcome.violations.is_empty());
}

/// Decoding schedule mode takes the removal times as given and reports a frame removed after its
/// presentation time (`DECODE_BUFFER_AVAILABLE_LATE`) and one whose decode ends after it
/// (`DISPLAY_FRAME_LATE`).
#[test]
fn a_frame_removed_or_decoded_after_its_presentation_time_is_late() {
    let frames = [
        frame(FrameType::Key, true, 0xFF),
        frame(FrameType::Inter, true, 0x01),
        frame(FrameType::Inter, true, 0x02),
    ];
    // the first frame is decoded 0.5..0.51, which is the initial presentation delay: the others
    // are due at 0.51 + 5 ms and 0.51 + 20 ms
    let removal = [0.5, 0.52, 0.7];
    let presentation = [0.0, 0.005, 0.02];
    let outcome = decode_process(
        &frames,
        &config(Some(&presentation)),
        &Removal::Schedule(&removal),
    );
    // frame 1: removed at 0.52, after 0.515; decoded by 0.53. Frame 2: removed at 0.7, after 0.53
    assert_eq!(
        kinds(&outcome),
        vec![
            ViolationKind::DecodeBufferAvailableLate,
            ViolationKind::DisplayFrameLate,
            ViolationKind::DecodeBufferAvailableLate,
            ViolationKind::DisplayFrameLate
        ]
    );
    assert_eq!(
        outcome.violations.iter().map(|v| v.1).collect::<Vec<_>>(),
        vec![1, 1, 2, 2]
    );

    // a frame removed in time but too slow to decode is only a late display: 20 ms of work, due
    // 5 ms after the first
    let slow = [FrameRecord {
        luma_samples: 200,
        ..frame(FrameType::Inter, true, 0x01)
    }];
    let frames = [frame(FrameType::Key, true, 0xFF), slow[0].clone()];
    let outcome = decode_process(
        &frames,
        &config(Some(&[0.0, 0.015])),
        &Removal::Schedule(&[0.5, 0.51]),
    );
    assert_eq!(kinds(&outcome), vec![ViolationKind::DisplayFrameLate]);

    // no presentation times known: nothing to be late for
    let outcome = decode_process(&frames, &config(None), &Removal::Schedule(&removal));
    assert!(outcome.violations.is_empty());
}

#[test]
fn showing_an_empty_slot_is_reported() {
    let frames = [frame(FrameType::Key, true, 0xFF), show_existing(0)];
    let outcome = decode_process(&frames, &config(None), &Removal::Schedule(&[0.5]));
    assert!(outcome.violations.is_empty(), "slot 0 holds the key frame");

    let frames = [frame(FrameType::Key, true, 0x01), show_existing(3)];
    let outcome = decode_process(&frames, &config(None), &Removal::Schedule(&[0.5]));
    assert_eq!(
        kinds(&outcome),
        vec![ViolationKind::DecodeExistingFrameBufEmpty]
    );
    assert_eq!(outcome.violations[0].1, 1);
}

/// Every buffer in the pool held by a slot or a frame waiting for presentation: no frame can be
/// decoded. Eight slots hold eight buffers; shown frames presented far in the future keep two more.
#[test]
fn a_full_pool_leaves_no_buffer_for_the_next_frame() {
    // ten frames, each refreshing its own slot (8 slots: the last two displace the first two, but
    // their buffers stay with the player until presented)
    let mut frames = vec![frame(FrameType::Key, true, 0xFF)];
    for slot in 0..9u8 {
        frames.push(frame(FrameType::Inter, true, 1 << (slot % 8)));
    }
    frames.push(frame(FrameType::Inter, true, 0x01));
    let presentation: Vec<f64> = (0..frames.len()).map(|j| 100.0 + j as f64).collect();
    let removal: Vec<f64> = (0..frames.len()).map(|i| 0.5 + 0.02 * i as f64).collect();
    let outcome = decode_process(
        &frames,
        &config(Some(&presentation)),
        &Removal::Schedule(&removal),
    );
    assert!(
        kinds(&outcome).contains(&ViolationKind::DecodeFrameBufUnavailable),
        "{:?}",
        outcome.violations
    );
}

/// Resource availability: when the pool is full of frames waiting for presentation, the next
/// decode waits for the first of them to be presented.
#[test]
fn resource_availability_waits_for_a_buffer_held_only_for_presentation() {
    // a key frame fills every slot with one buffer; ten more shown frames each refresh nothing, so
    // each is held only until presented
    let mut frames = vec![frame(FrameType::Key, true, 0xFF)];
    for _ in 0..10 {
        frames.push(frame(FrameType::Inter, true, 0));
    }
    // frame j is presented at 1 + j seconds; the pool holds the key frame buffer and nine frames
    let presentation: Vec<f64> = (0..frames.len()).map(|j| j as f64).collect();
    let outcome = decode_process(
        &frames,
        &config(Some(&presentation)),
        &Removal::Resource { first_removal: 0.5 },
    );
    // frame 10 finds buffer 0 (key frame, referenced by the slots) and 1..=9 (presented at
    // 0.51 + 1..9): the earliest presentation frees one at 0.51 + 1
    let last = *outcome.removal.last().unwrap();
    assert!(
        last > 1.4,
        "the 11th frame waits for a presented buffer: {last}"
    );
    assert!(outcome.removal.windows(2).all(|w| w[0] <= w[1]));
}

/// Only a repeated key frame refreshes every slot with its buffer (spec 7.21 for
/// `show_existing_frame` of a `KEY_FRAME`); repeating any other frame leaves the slots alone.
#[test]
fn only_a_repeated_key_frame_refreshes_every_slot() {
    for (frame_type, empty_after) in [(FrameType::Key, false), (FrameType::Inter, true)] {
        // a hidden frame in slot 0 only, then repeated, then slot 3 shown
        let frames = [
            frame(frame_type, false, 0x01),
            show_existing(0),
            show_existing(3),
        ];
        let outcome = decode_process(&frames, &config(None), &Removal::Schedule(&[0.5]));
        let empty = kinds(&outcome).contains(&ViolationKind::DecodeExistingFrameBufEmpty);
        assert_eq!(
            empty, empty_after,
            "{frame_type:?}: {:?}",
            outcome.violations
        );
    }
}

/// A hidden frame takes no presentation slot: it is never late for display, and the shown frames
/// after it take the presentation times in order.
#[test]
fn a_hidden_frame_takes_no_presentation_time() {
    // shown frame 0 at 0.0 s and shown frame 1 at 10.0 s (a third time, 3.0 s, is never used);
    // the hidden frame in between is decoded late (its removal 5 s is past 0.0 s) but is not
    // shown, so nothing is late
    let frames = [
        frame(FrameType::Key, true, 0x01),
        frame(FrameType::Inter, false, 0x02),
        frame(FrameType::Inter, true, 0x04),
    ];
    let presentation = [0.0, 10.0, 3.0];
    let removal = [0.0, 5.0, 6.0];
    let outcome = decode_process(
        &frames,
        &config(Some(&presentation)),
        &Removal::Schedule(&removal),
    );
    assert!(outcome.violations.is_empty(), "{:?}", outcome.violations);
    // shown, frame 1 takes 10.0 s and frame 2 (removed at 6 s) the 3.0 s it is late for
    let mut shown = frames;
    shown[1].show_frame = true;
    let outcome = decode_process(
        &shown,
        &config(Some(&presentation)),
        &Removal::Schedule(&removal),
    );
    assert_eq!(
        outcome.violations,
        vec![
            (ViolationKind::DecodeBufferAvailableLate, 2),
            (ViolationKind::DisplayFrameLate, 2)
        ]
    );
}

/// A hidden frame is not held for the player: once no slot refers to it, its buffer is free for
/// the next frame at once (resource availability mode would otherwise wait for a presentation).
#[test]
fn hidden_frames_hold_no_buffer_for_the_player() {
    // a key frame in every slot, nine hidden frames that refresh no slot, then a shown frame
    let mut frames = vec![frame(FrameType::Key, true, 0xFF)];
    frames.extend((0..9).map(|_| frame(FrameType::Inter, false, 0)));
    frames.push(frame(FrameType::Inter, true, 0));
    let presentation = [0.0, 100.0];
    let outcome = decode_process(
        &frames,
        &config(Some(&presentation)),
        &Removal::Resource { first_removal: 0.5 },
    );
    // back to back, 10 ms each: nothing waits for the shown frame's presentation at 100 s
    let last = *outcome.removal.last().unwrap();
    assert!((last - 0.6).abs() < 1e-9, "{:?}", outcome.removal);
    assert!(outcome.violations.is_empty(), "{:?}", outcome.violations);
}

/// `start_decode_at_removal_time`: a buffer held only for the player goes back to the pool once its
/// frame has been presented, so a long run of shown frames that refresh nothing never runs out.
#[test]
fn presented_frames_give_their_buffers_back() {
    let mut frames = vec![frame(FrameType::Key, true, 0xFF)];
    for _ in 0..20 {
        frames.push(frame(FrameType::Inter, true, 0));
    }
    // removal every 100 ms; each frame is presented 50 ms after its decode ends, before the next
    // removal
    let removal: Vec<f64> = (0..frames.len()).map(|i| 0.5 + 0.1 * i as f64).collect();
    let presentation: Vec<f64> = (0..frames.len()).map(|j| 0.05 + 0.1 * j as f64).collect();
    let outcome = decode_process(
        &frames,
        &config(Some(&presentation)),
        &Removal::Schedule(&removal),
    );
    assert!(outcome.violations.is_empty(), "{:?}", outcome.violations);

    // presented only after every removal: the player holds them all, and the eleventh has no buffer
    let late: Vec<f64> = (0..frames.len()).map(|j| 100.0 + j as f64).collect();
    let outcome = decode_process(&frames, &config(Some(&late)), &Removal::Schedule(&removal));
    assert_eq!(
        kinds(&outcome)
            .iter()
            .filter(|&&k| k == ViolationKind::DecodeFrameBufUnavailable)
            .count(),
        frames.len() - BUFFER_POOL_MAX_SIZE
    );
}

/// A frame presented exactly at a removal has been presented by then: its buffer is free for the
/// frame removed (times here are exact in binary: 100 samples at 400 a second is 0.25 s). With
/// nine frames waiting for the player and the key frame referenced, that is the only free buffer.
#[test]
fn a_frame_presented_at_a_removal_frees_its_buffer_for_it() {
    let mut frames = vec![frame(FrameType::Key, true, 0xFF)];
    for _ in 0..20 {
        frames.push(frame(FrameType::Inter, true, 0));
    }
    let config = DecodeConfig {
        max_decode_rate: 400.0,
        ..config(None)
    };
    // removal at 0.5 + i; presentation starts at 0.75 and frame j is shown at 0.75 + 8.75 + j,
    // the removal of frame j + 9
    let removal: Vec<f64> = (0..frames.len()).map(|i| 0.5 + i as f64).collect();
    let presentation: Vec<f64> = (0..frames.len()).map(|j| 8.75 + j as f64).collect();
    let config = DecodeConfig {
        presentation: Some(&presentation),
        ..config
    };
    let outcome = decode_process(&frames, &config, &Removal::Schedule(&removal));
    assert!(outcome.violations.is_empty(), "{:?}", outcome.violations);
}

/// Presentation starts once the pool holds `initial_display_delay` frames: with a delay of 2 it
/// starts after the second frame, and the third, removed long after, is late; with 4 it has not
/// started and nothing can be late.
#[test]
fn presentation_starts_when_the_pool_holds_the_initial_display_delay() {
    let frames = [
        frame(FrameType::Key, true, 0x01),
        frame(FrameType::Inter, true, 0x02),
        frame(FrameType::Inter, true, 0x04),
    ];
    let presentation = [0.0, 0.0, 0.0];
    let removal = [0.5, 0.6, 5.0];
    let run = |initial_display_delay| {
        let config = DecodeConfig {
            initial_display_delay,
            ..config(Some(&presentation))
        };
        kinds(&decode_process(
            &frames,
            &config,
            &Removal::Schedule(&removal),
        ))
    };
    assert_eq!(
        run(2),
        vec![
            ViolationKind::DecodeBufferAvailableLate,
            ViolationKind::DisplayFrameLate
        ]
    );
    assert!(run(4).is_empty());
}

/// `time_next_buffer_is_free`: of the buffers held only for presentation, the one presented
/// *first* frees up first, wherever it sits in the pool.
#[test]
fn resource_availability_waits_for_the_earliest_presentation_not_the_first_buffer() {
    let mut frames = vec![frame(FrameType::Key, true, 0xFF)];
    for _ in 0..10 {
        frames.push(frame(FrameType::Inter, true, 0));
    }
    // frames 1..=9 take buffers 1..=9 and are presented in reverse: frame 9 first, at 0.51 + 1
    let mut presentation = vec![0.0];
    presentation.extend((1..=9).map(|j| 10.0 - j as f64));
    presentation.push(20.0);
    let outcome = decode_process(
        &frames,
        &config(Some(&presentation)),
        &Removal::Resource { first_removal: 0.5 },
    );
    let last = *outcome.removal.last().unwrap();
    assert!((last - 1.51).abs() < 1e-9, "{:?}", outcome.removal);
}

/// A frame removed exactly at its presentation time is not removed late (it is still displayed
/// late, its decode taking 0.25 s); removed any later, it is both. Times are exact in binary.
#[test]
fn a_frame_removed_exactly_at_its_presentation_is_not_removed_late() {
    let frames = [
        frame(FrameType::Key, true, 0x01),
        frame(FrameType::Inter, true, 0x02),
    ];
    // presentation starts at 0.75 (first removal 0.5 + 0.25 decode); frame 1 is shown at 1.0
    let presentation = [0.0, 0.25];
    let config = DecodeConfig {
        max_decode_rate: 400.0,
        ..config(Some(&presentation))
    };
    let run = |removal: f64| {
        kinds(&decode_process(
            &frames,
            &config,
            &Removal::Schedule(&[0.5, removal]),
        ))
    };
    assert_eq!(run(1.0), vec![ViolationKind::DisplayFrameLate]);
    assert_eq!(
        run(1.0 + 1e-6),
        vec![
            ViolationKind::DecodeBufferAvailableLate,
            ViolationKind::DisplayFrameLate
        ]
    );
}

/// A frame whose decode ends exactly at its presentation time is on time.
#[test]
fn a_frame_decoded_exactly_by_its_presentation_is_on_time() {
    let frames = [
        frame(FrameType::Key, true, 0x01),
        frame(FrameType::Inter, true, 0x02),
    ];
    // frame 1 removed at 1.0, decoded by 1.25 = 0.75 + 0.5
    let presentation = [0.0, 0.5];
    let config = DecodeConfig {
        max_decode_rate: 400.0,
        ..config(Some(&presentation))
    };
    let outcome = decode_process(&frames, &config, &Removal::Schedule(&[0.5, 1.0]));
    assert!(outcome.violations.is_empty(), "{:?}", outcome.violations);
}
