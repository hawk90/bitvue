//! The whole model on the committed clips (spec numbers worked out by hand) and on hand-made frame
//! lists for the violations a clip would have to be rebuilt to show.

use super::*;

const WITH_MODEL: &[u8] = include_bytes!("../../../../test_data/av1_aomenc_decoder_model.ivf");
const UNDERFLOW: &[u8] =
    include_bytes!("../../../../test_data/av1_aomenc_decoder_model_underflow.ivf");
const CONSTANT_TIMING: &[u8] =
    include_bytes!("../../../../test_data/av1_aomenc_timing_constant.ivf");
const WITHOUT_TIMING: &[u8] = include_bytes!("../../../../test_data/av1_test.ivf");
const SHOW_EXISTING: &[u8] = include_bytes!("../../../../test_data/av1_aomenc_testsrc2.ivf");

fn packets_of(clip: &[u8]) -> Vec<Vec<u8>> {
    let (_hdr, frames) = crate::ivf::parse_ivf_frames(clip).unwrap();
    frames.iter().map(|f| f.data.to_vec()).collect()
}

fn run(clip: &[u8]) -> Result<DecoderModel, Unavailable> {
    let packets = packets_of(clip);
    analyze(packets.iter().map(Vec::as_slice))
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

/// aomenc `--timing-info=model`: 30 fps, DecCT 1/30 s, decoder and encoder buffer delay 45 000
/// (0.5 s), level 2.0 (1.5 Mbit/s, 1.5 Mbit buffer). Frame removal times are `0.5 s` plus
/// `buffer_removal_time[ i ]` ticks from the first.
#[test]
fn the_decoder_model_clip_runs_in_decoding_schedule_mode() {
    let model = run(WITH_MODEL).unwrap();
    assert_eq!(model.mode, Mode::DecodingSchedule);
    assert_eq!((model.bit_rate, model.buffer_size), (1_500_000, 1_500_000));
    assert_eq!(
        (model.decoder_buffer_delay, model.encoder_buffer_delay),
        (45_000, 45_000)
    );
    assert!(!model.low_delay_mode);
    assert!(close(model.dec_ct.unwrap(), 1.0 / 30.0));
    assert_eq!(model.frames.len(), 3);

    // ScheduledRemoval[ 0 ] = 45 000 / 90 000; the clip's counters are 1, 3, 5 and the others
    // count from the first removal
    let scheduled: Vec<f64> = model.frames.iter().map(|f| f.scheduled_removal).collect();
    for (got, want) in scheduled
        .iter()
        .zip([0.5, 0.5 + 3.0 / 30.0, 0.5 + 5.0 / 30.0])
    {
        assert!(close(*got, want), "{scheduled:?}");
    }
    let counters: Vec<_> = model.frames.iter().map(|f| f.buffer_removal_time).collect();
    assert_eq!(counters, vec![Some(1), Some(3), Some(5)]);

    // the frames are far smaller than the buffer and arrive back to back from time 0
    let packets = packets_of(WITH_MODEL);
    let mut elapsed = 0.0;
    for (frame, packet) in model.frames.iter().zip(&packets) {
        assert_eq!(
            frame.coded_bits,
            packet.len() as u64 * 8,
            "one frame per packet"
        );
        assert!(close(frame.first_bit_arrival, elapsed));
        elapsed += frame.coded_bits as f64 / 1_500_000.0;
        assert!(close(frame.last_bit_arrival, elapsed));
        assert!(close(frame.removal, frame.scheduled_removal));
    }
    // nothing is removed before 0.5 s, so the peak is every bit of the clip
    assert!(close(
        model.peak_bits,
        packets.iter().map(|p| p.len() as f64 * 8.0).sum()
    ));
    assert!(model.violations.is_empty(), "{:?}", model.violations);
}

/// The same clip with `decoder_buffer_delay` and `encoder_buffer_delay` cut to 600 (6.7 ms): the
/// key frame is removed at 6.7 ms but its 14 240 bits take 9.5 ms to arrive.
#[test]
fn a_frame_not_complete_at_its_removal_time_is_an_underflow() {
    let model = run(UNDERFLOW).unwrap();
    assert!(close(model.frames[0].scheduled_removal, 600.0 / 90_000.0));
    assert!(model.frames[0].scheduled_removal < model.frames[0].last_bit_arrival);
    // the later frames wait for LatestArrivalTime and are on time
    for frame in &model.frames[1..] {
        assert!(frame.scheduled_removal > frame.last_bit_arrival);
    }
    assert_eq!(
        model.violations,
        vec![Violation {
            kind: ViolationKind::SmoothingBufferUnderflow,
            dfg: Some(0),
            packet: Some(0)
        }]
    );
    // the occupancy at the early removal is what has arrived minus the whole frame
    let removal = model
        .curve
        .iter()
        .rfind(|p| close(p.time, 600.0 / 90_000.0))
        .unwrap();
    assert!(removal.bits < 0.0, "{removal:?}");
}

/// `--timing-info=constant`: timing_info with an equal picture interval and no decoder model is
/// resource availability mode, with the default delays 70 000 and 20 000 and `low_delay_mode` 0.
#[test]
fn constant_timing_without_a_decoder_model_runs_in_resource_availability_mode() {
    let model = run(CONSTANT_TIMING).unwrap();
    assert_eq!(model.mode, Mode::ResourceAvailability);
    assert_eq!(
        (model.decoder_buffer_delay, model.encoder_buffer_delay),
        (70_000, 20_000)
    );
    assert!(!model.low_delay_mode);
    assert_eq!(model.dec_ct, None);
    assert_eq!(model.frames.len(), 12);
    // the first DFG is removed at decoder_buffer_delay ÷ 90 000, each next as soon as the decoder is
    // done: 128x128 luma samples at the level 2.0 MaxDecodeRate of 5 529 600 per second
    let decode_time = 128.0 * 128.0 / 5_529_600.0;
    assert!(close(model.frames[0].removal, 70_000.0 / 90_000.0));
    for pair in model.frames.windows(2) {
        assert!(
            close(pair[1].removal - pair[0].removal, decode_time),
            "{} -> {}",
            pair[0].removal,
            pair[1].removal
        );
    }
    for frame in &model.frames {
        assert!(close(frame.scheduled_removal, frame.removal));
        assert_eq!(frame.buffer_removal_time, None);
    }
    assert!(model.violations.is_empty(), "{:?}", model.violations);
}

#[test]
fn a_stream_with_no_timing_has_no_model() {
    assert_eq!(run(WITHOUT_TIMING).unwrap_err(), Unavailable::NoTimingModel);
    assert!(Unavailable::NoTimingModel
        .reason()
        .contains("no decoder model"));
}

/// Hidden frames and `show_existing_frame` headers: a header that repeats a frame is no DFG of its
/// own, and its bytes count towards the next decoded frame; every byte up to the last frame is in
/// some DFG.
#[test]
fn show_existing_frames_add_no_dfg_and_their_bits_go_to_the_next_one() {
    let packets = packets_of(SHOW_EXISTING);
    let (seq, records) = stream::read_frames(packets.iter().map(Vec::as_slice)).unwrap();
    assert_eq!(seq.operating_points.len(), 1);
    let existing = records.iter().filter(|r| r.show_existing_frame).count();
    assert_eq!((records.len(), existing), (16, 3));
    assert!(records
        .iter()
        .filter(|r| r.show_existing_frame)
        .all(|r| r.coded_bits == 0));
    let decoded: u64 = records.iter().map(|r| r.coded_bits).sum();
    let total: u64 = packets.iter().map(|p| p.len() as u64 * 8).sum();
    // the stream ends with a frame: nothing is left over
    assert_eq!(decoded, total);
    // a packet that has a hidden frame and a shown one gives two DFGs from one packet
    let per_packet = |p: usize| records.iter().filter(|r| r.packet == p).count();
    assert!((0..packets.len()).any(|p| per_packet(p) > 1));
}

fn operating_point_of(clip: &[u8]) -> (SequenceHeader, Vec<FrameRecord>) {
    let packets = packets_of(clip);
    stream::read_frames(packets.iter().map(Vec::as_slice)).unwrap()
}

#[test]
fn the_mode_follows_what_the_sequence_header_signals() {
    let (seq, _) = operating_point_of(WITH_MODEL);
    assert!(setup_of(&seq).is_ok());

    let mut no_level = seq.clone();
    no_level.operating_points[0].seq_level_idx = 31;
    assert_eq!(setup_of(&no_level).err(), Some(Unavailable::NoLevelLimits));

    let mut no_timing = seq.clone();
    no_timing.timing_info = None;
    assert_eq!(setup_of(&no_timing).err(), Some(Unavailable::NoTimingModel));

    // decoder_model_info present but this operating point has no decoder model
    let mut op_without_model = seq.clone();
    op_without_model.operating_points[0].operating_parameters = None;
    assert_eq!(
        setup_of(&op_without_model).err(),
        Some(Unavailable::NoTimingModel)
    );

    // no decoder model and no equal interval: nothing to run
    let mut unequal = seq.clone();
    unequal.decoder_model_info = None;
    unequal.timing_info.as_mut().unwrap().equal_picture_interval = false;
    assert_eq!(setup_of(&unequal).err(), Some(Unavailable::NoTimingModel));

    let mut zero_tick = seq.clone();
    zero_tick.timing_info.as_mut().unwrap().time_scale = 0;
    assert_eq!(setup_of(&zero_tick).err(), Some(Unavailable::BadTicks));
    let mut zero_decoding_tick = seq;
    zero_decoding_tick
        .decoder_model_info
        .as_mut()
        .unwrap()
        .num_units_in_decoding_tick = 0;
    assert_eq!(
        setup_of(&zero_decoding_tick).err(),
        Some(Unavailable::BadTicks)
    );
}

fn record(frame_type: FrameType, removal_time: u64, coded_bits: u64) -> FrameRecord {
    FrameRecord {
        packet: 0,
        show_existing_frame: false,
        show_frame: true,
        frame_type,
        frame_to_show_map_idx: 0,
        refresh_frame_flags: 0xFF,
        luma_samples: 128 * 128,
        buffer_removal_time: Some(removal_time),
        frame_presentation_time: Some(removal_time),
        coded_bits,
    }
}

fn kinds(model: &DecoderModel) -> Vec<ViolationKind> {
    model.violations.iter().map(|v| v.kind).collect()
}

/// A delay of 10 s lets 15 Mbit arrive before the first removal: more than the 1.5 Mbit buffer
/// holds, and far over the `BufferSize ÷ BitRate` = 1 s the level allows `decoder_buffer_delay`.
#[test]
fn a_buffer_filled_ahead_of_removal_overflows_and_breaks_the_delay_limit() {
    let (mut seq, _) = operating_point_of(WITH_MODEL);
    let params = seq.operating_points[0]
        .operating_parameters
        .as_mut()
        .unwrap();
    params.decoder_buffer_delay = 900_000;
    params.encoder_buffer_delay = 900_000;
    let mut records = vec![record(FrameType::Key, 0, 400_000)];
    records.extend((1..10).map(|i| record(FrameType::Inter, i, 400_000)));
    let model = model_of(&seq, &records).unwrap();
    assert!(model.peak_bits > model.buffer_size as f64);
    let kinds = kinds(&model);
    assert!(
        kinds.contains(&ViolationKind::SmoothingBufferOverflow),
        "{kinds:?}"
    );
    assert!(
        kinds.contains(&ViolationKind::DecoderBufferDelayLevel),
        "{kinds:?}"
    );
    // arrival is bounded by the rate: 4 Mbit take 2.67 s, all before the 10 s removal
    assert!(!kinds.contains(&ViolationKind::SmoothingBufferUnderflow));
}

/// A key frame after the first must not be removed so soon after the previous frame's last bit
/// that `decoder_buffer_delay` would exceed the time delta between them (E.6.2).
#[test]
fn decoder_buffer_delay_may_not_exceed_the_gap_before_a_key_frame() {
    let (seq, _) = operating_point_of(WITH_MODEL);
    // frame 1 (600 kbit) is complete at 0.41 s; the key frame is removed at 0.7 s, 0.29 s later:
    // 26 160 ticks of 90 kHz, less than the delay of 45 000
    let records = vec![
        record(FrameType::Key, 0, 14_000),
        record(FrameType::Inter, 3, 600_000),
        record(FrameType::Key, 6, 1000),
    ];
    let model = model_of(&seq, &records).unwrap();
    let delta = (model.frames[2].scheduled_removal - model.frames[1].last_bit_arrival) * 90_000.0;
    assert!(delta < 45_000.0, "{delta}");
    assert_eq!(
        kinds(&model),
        vec![ViolationKind::DecoderBufferDelayConsistency]
    );
    assert_eq!(model.violations[0].dfg, Some(2));

    // the same gap before a frame that is not a key frame is fine
    let records = vec![
        record(FrameType::Key, 0, 14_000),
        record(FrameType::Inter, 3, 600_000),
        record(FrameType::Inter, 6, 1000),
    ];
    assert!(model_of(&seq, &records).unwrap().violations.is_empty());
}

/// In low-delay mode a late DFG is not an underflow: it is removed late instead.
#[test]
fn low_delay_mode_defers_instead_of_underflowing() {
    let (mut seq, _) = operating_point_of(UNDERFLOW);
    let mut records = operating_point_of(UNDERFLOW).1;
    assert_eq!(
        kinds(&model_of(&seq, &records).unwrap()),
        vec![ViolationKind::SmoothingBufferUnderflow]
    );
    seq.operating_points[0]
        .operating_parameters
        .as_mut()
        .unwrap()
        .low_delay_mode = true;
    let model = model_of(&seq, &records).unwrap();
    assert!(model.violations.is_empty(), "{:?}", model.violations);
    // the first frame is removed at the first decoding tick after its last bit: 1/30 s
    assert!(close(model.frames[0].removal, 1.0 / 30.0));
    assert!(model.frames[0].removal >= model.frames[0].last_bit_arrival);

    // a frame without buffer_removal_time cannot be placed on the schedule
    records[1].buffer_removal_time = None;
    assert_eq!(
        model_of(&seq, &records).err(),
        Some(Unavailable::MissingBufferRemovalTime { dfg: 1 })
    );
}

#[test]
fn presentation_follows_the_interval_the_stream_signals() {
    let (mut seq, mut records) = operating_point_of(WITH_MODEL);
    // fpt 0, 1, 2 ticks of 1/30 s
    let offsets = presentation_offsets(&seq, &records).unwrap();
    for (got, want) in offsets.iter().zip([0.0, 1.0 / 30.0, 2.0 / 30.0]) {
        assert!(close(*got, want), "{offsets:?}");
    }

    // an equal interval of 2 ticks of 1/30 s ignores frame_presentation_time
    seq.timing_info.as_mut().unwrap().equal_picture_interval = true;
    seq.timing_info.as_mut().unwrap().num_ticks_per_picture = Some(2);
    let offsets = presentation_offsets(&seq, &records).unwrap();
    for (got, want) in offsets.iter().zip([0.0, 2.0 / 30.0, 4.0 / 30.0]) {
        assert!(close(*got, want), "{offsets:?}");
    }

    // 10-bit counter: 1020, 1023, 1 (=1025) after the key frame at 0, then a second key frame
    // counts from the first
    seq.timing_info.as_mut().unwrap().equal_picture_interval = false;
    let length = seq
        .decoder_model_info
        .as_ref()
        .unwrap()
        .frame_presentation_time_length_minus_1;
    assert_eq!(length, 9, "a 10-bit counter in this clip");
    records = vec![
        record(FrameType::Key, 0, 1),
        record(FrameType::Inter, 0, 1),
        record(FrameType::Inter, 0, 1),
        record(FrameType::Key, 0, 1),
    ];
    for (record, fpt) in records.iter_mut().zip([0, 1020, 1023, 1]) {
        record.frame_presentation_time = Some(fpt);
    }
    let offsets = presentation_offsets(&seq, &records).unwrap();
    let ticks: Vec<f64> = offsets.iter().map(|o| (o * 30.0).round()).collect();
    assert_eq!(ticks, vec![0.0, 1020.0, 1023.0, 1025.0]);

    // a shown frame with no frame_presentation_time leaves the times unknown
    records[2].frame_presentation_time = None;
    assert_eq!(presentation_offsets(&seq, &records), None);
}

/// A key frame removed long enough after the previous frame's last bit keeps the delay
/// consistent (E.6.2 is only broken by a gap shorter than `decoder_buffer_delay`).
#[test]
fn a_key_frame_after_a_long_enough_gap_is_consistent() {
    let (seq, _) = operating_point_of(WITH_MODEL);
    let records = vec![
        record(FrameType::Key, 0, 14_000),
        record(FrameType::Inter, 3, 1000),
        // 60 ticks of 1/30 s: 2 s after the first removal, the previous frame long complete
        record(FrameType::Key, 60, 1000),
    ];
    let model = model_of(&seq, &records).unwrap();
    let delta = (model.frames[2].scheduled_removal - model.frames[1].last_bit_arrival) * 90_000.0;
    assert!(delta > 45_000.0, "{delta}");
    assert!(model.violations.is_empty(), "{:?}", model.violations);
}

/// E.6.8: a `decoder_buffer_delay` of 0 breaks the level requirement as much as a too long one.
#[test]
fn a_zero_decoder_buffer_delay_breaks_the_level_requirement() {
    let (mut seq, records) = operating_point_of(WITH_MODEL);
    seq.operating_points[0]
        .operating_parameters
        .as_mut()
        .unwrap()
        .decoder_buffer_delay = 0;
    let model = model_of(&seq, &records).unwrap();
    let level: Vec<&Violation> = model
        .violations
        .iter()
        .filter(|v| v.kind == ViolationKind::DecoderBufferDelayLevel)
        .collect();
    assert_eq!(
        level,
        vec![&Violation {
            kind: ViolationKind::DecoderBufferDelayLevel,
            dfg: None,
            packet: None,
        }]
    );
    // the boundary: exactly BufferSize ÷ BitRate (1 s, 90 000 ticks) is allowed, one tick more is not
    for (delay, broken) in [(90_000, false), (90_001, true), (1, false)] {
        seq.operating_points[0]
            .operating_parameters
            .as_mut()
            .unwrap()
            .decoder_buffer_delay = delay;
        let kinds = kinds(&model_of(&seq, &records).unwrap());
        assert_eq!(
            kinds.contains(&ViolationKind::DecoderBufferDelayLevel),
            broken,
            "{delay}: {kinds:?}"
        );
    }
}

/// A stream with nothing but `show_existing_frame` headers (or nothing) has no DFG to model.
#[test]
fn a_stream_without_a_decoded_frame_has_no_model() {
    let (seq, records) = operating_point_of(WITH_MODEL);
    assert_eq!(model_of(&seq, &[]).err(), Some(Unavailable::NoFrames));
    let repeats: Vec<FrameRecord> = records
        .iter()
        .map(|r| FrameRecord {
            show_existing_frame: true,
            ..r.clone()
        })
        .collect();
    assert_eq!(model_of(&seq, &repeats).err(), Some(Unavailable::NoFrames));
    // a zero display tick is checked before anything else of the stream
    let mut zero_display_tick = seq;
    zero_display_tick
        .timing_info
        .as_mut()
        .unwrap()
        .num_units_in_display_tick = 0;
    assert_eq!(
        model_of(&zero_display_tick, &records).err(),
        Some(Unavailable::BadTicks)
    );
}

/// A failure the decode process finds is reported at the frame's DFG (its position among the
/// decoded frames, not among all headers) and packet; one at a `show_existing_frame` header has
/// a packet and no DFG.
#[test]
fn decode_process_failures_carry_the_dfg_and_packet_they_are_found_at() {
    let (mut seq, _) = operating_point_of(WITH_MODEL);
    // presentation starts as soon as one frame is in the pool
    seq.operating_points[0].initial_display_delay = Some(1);
    let at = |packet: usize, r: FrameRecord| FrameRecord { packet, ..r };
    let records = vec![
        at(
            4,
            FrameRecord {
                refresh_frame_flags: 0x01,
                ..record(FrameType::Key, 0, 1000)
            },
        ),
        // shows slot 5, which no frame has filled
        at(
            5,
            FrameRecord {
                show_existing_frame: true,
                frame_to_show_map_idx: 5,
                coded_bits: 0,
                ..record(FrameType::Key, 0, 0)
            },
        ),
        // removed 100 ticks late for its presentation one tick after the first frame
        at(
            6,
            FrameRecord {
                frame_presentation_time: Some(2),
                refresh_frame_flags: 0x02,
                ..record(FrameType::Inter, 100, 1000)
            },
        ),
    ];
    let model = model_of(&seq, &records).unwrap();
    let decode: Vec<&Violation> = model
        .violations
        .iter()
        .filter(|v| {
            !matches!(
                v.kind,
                ViolationKind::SmoothingBufferUnderflow
                    | ViolationKind::SmoothingBufferOverflow
                    | ViolationKind::DecoderBufferDelayConsistency
                    | ViolationKind::DecoderBufferDelayLevel
            )
        })
        .collect();
    assert_eq!(
        decode,
        vec![
            &Violation {
                kind: ViolationKind::DecodeExistingFrameBufEmpty,
                dfg: None,
                packet: Some(5),
            },
            &Violation {
                kind: ViolationKind::DecodeBufferAvailableLate,
                dfg: Some(1),
                packet: Some(6),
            },
            &Violation {
                kind: ViolationKind::DisplayFrameLate,
                dfg: Some(1),
                packet: Some(6),
            },
        ]
    );
    // the model frames are the DFGs only, with their packets
    let packets: Vec<usize> = model.frames.iter().map(|f| f.packet).collect();
    assert_eq!(packets, vec![4, 6]);
    assert_eq!(model.frames[1].dfg, 1);
}

/// A hidden key frame is no random access point: the frames after it count their removal ticks
/// from the random access point before it.
#[test]
fn a_hidden_key_frame_is_not_a_random_access_point() {
    let (seq, _) = operating_point_of(WITH_MODEL);
    let shown = vec![
        record(FrameType::Key, 0, 1000),
        record(FrameType::Key, 3, 1000),
        record(FrameType::Inter, 5, 1000),
    ];
    let mut hidden = shown.clone();
    hidden[1].show_frame = false;
    let schedule = |records: &[FrameRecord]| -> Vec<f64> {
        model_of(&seq, records)
            .unwrap()
            .frames
            .iter()
            .map(|f| f.scheduled_removal)
            .collect()
    };
    // the shown key frame at 0.5 + 3/30 s is the latest random access point of frame 2
    let restarted = schedule(&shown);
    assert!(close(restarted[2], 0.5 + 8.0 / 30.0), "{restarted:?}");
    // hidden, it is not: frame 2 counts from the first frame
    let counted = schedule(&hidden);
    assert!(close(counted[1], 0.5 + 3.0 / 30.0), "{counted:?}");
    assert!(close(counted[2], 0.5 + 5.0 / 30.0), "{counted:?}");
}

/// Hidden frames get no presentation time, `show_existing_frame` headers do, and only a decoded
/// shown key frame restarts the presentation counter.
#[test]
fn presentation_skips_hidden_frames_and_restarts_at_decoded_key_frames() {
    let (seq, _) = operating_point_of(WITH_MODEL);
    let fpt = |r: FrameRecord, t: u64| FrameRecord {
        frame_presentation_time: Some(t),
        ..r
    };
    let records = vec![
        fpt(record(FrameType::Key, 0, 1), 0),
        // hidden: no time of its own
        FrameRecord {
            show_frame: false,
            frame_presentation_time: None,
            ..record(FrameType::Inter, 0, 1)
        },
        fpt(record(FrameType::Inter, 0, 1), 5),
        // repeats a key frame: shown at 7 ticks, but it does not restart the counter
        fpt(
            FrameRecord {
                show_existing_frame: true,
                ..record(FrameType::Key, 0, 0)
            },
            7,
        ),
        fpt(record(FrameType::Inter, 0, 1), 9),
    ];
    let offsets = presentation_offsets(&seq, &records).unwrap();
    let ticks: Vec<f64> = offsets.iter().map(|o| (o * 30.0).round()).collect();
    assert_eq!(ticks, vec![0.0, 5.0, 7.0, 9.0]);
}

/// The wire names: one per kind, each the kind's name in snake case.
#[test]
fn violation_codes_are_the_snake_case_names_of_the_kinds() {
    use ViolationKind::*;
    let all = [
        SmoothingBufferUnderflow,
        SmoothingBufferOverflow,
        DecoderBufferDelayConsistency,
        DecoderBufferDelayLevel,
        DecodeBufferAvailableLate,
        DecodeFrameBufUnavailable,
        DecodeExistingFrameBufEmpty,
        DisplayFrameLate,
    ];
    for kind in all {
        let mut snake = String::new();
        for (i, c) in format!("{kind:?}").chars().enumerate() {
            if c.is_ascii_uppercase() && i > 0 {
                snake.push('_');
            }
            snake.push(c.to_ascii_lowercase());
        }
        assert_eq!(kind.code(), snake);
    }
}

/// Every reason names its own cause, and the ones with data carry it.
#[test]
fn every_unavailable_reason_says_why() {
    let reasons = [
        (
            Unavailable::Unreadable("packet 3: boom".into()),
            "packet 3: boom",
        ),
        (Unavailable::NoFrames, "no frames"),
        (Unavailable::NoTimingModel, "no decoder model"),
        (Unavailable::NoLevelLimits, "no bit rate"),
        (Unavailable::BadTicks, "zero tick"),
        (
            Unavailable::MissingBufferRemovalTime { dfg: 7 },
            "frame 7 has no buffer_removal_time",
        ),
    ];
    let mut seen = std::collections::HashSet::new();
    for (why, needle) in reasons {
        let reason = why.reason();
        assert!(reason.contains(needle), "{why:?}: {reason}");
        assert!(seen.insert(reason), "{why:?} repeats a reason");
    }
}

/// `buffer_removal_time` is a counter of `buffer_removal_time_length_minus_1 + 1` bits: a value
/// below the previous one has wrapped once, and is lifted by exactly the counter's modulus (half
/// past it, so a lift by a smaller power of two lands somewhere else).
#[test]
fn a_wrapped_removal_counter_is_lifted_by_the_streams_modulus() {
    let (seq, _) = operating_point_of(WITH_MODEL);
    let length = seq
        .decoder_model_info
        .as_ref()
        .unwrap()
        .buffer_removal_time_length_minus_1;
    let modulus = 1u64 << (length + 1);
    assert!(modulus >= 8);
    let records = vec![
        record(FrameType::Key, 0, 1000),
        record(FrameType::Inter, modulus - 2, 1000),
        record(FrameType::Inter, modulus / 2, 1000),
    ];
    let model = model_of(&seq, &records).unwrap();
    let ticks: Vec<f64> = model
        .frames
        .iter()
        .map(|f| ((f.scheduled_removal - 0.5) * 30.0).round())
        .collect();
    assert_eq!(
        ticks,
        vec![0.0, (modulus - 2) as f64, (modulus + modulus / 2) as f64]
    );
}

/// A decoded frame's DFG counts the decoded frames before it, not the `show_existing_frame`
/// packets: two of those ahead of the one decoded frame leave the late frame at DFG 1.
#[test]
fn a_dfg_number_skips_the_show_existing_packets_before_it() {
    let (mut seq, _) = operating_point_of(WITH_MODEL);
    seq.operating_points[0].initial_display_delay = Some(1);
    let show_empty = |packet: usize| FrameRecord {
        packet,
        show_existing_frame: true,
        frame_to_show_map_idx: 5,
        coded_bits: 0,
        ..record(FrameType::Key, 0, 0)
    };
    let records = vec![
        FrameRecord {
            packet: 0,
            refresh_frame_flags: 0x01,
            ..record(FrameType::Key, 0, 1000)
        },
        show_empty(1),
        show_empty(2),
        FrameRecord {
            packet: 3,
            frame_presentation_time: Some(2),
            refresh_frame_flags: 0x02,
            ..record(FrameType::Inter, 100, 1000)
        },
    ];
    let model = model_of(&seq, &records).unwrap();
    let late: Vec<(Option<usize>, Option<usize>)> = model
        .violations
        .iter()
        .filter(|v| v.kind == ViolationKind::DecodeBufferAvailableLate)
        .map(|v| (v.dfg, v.packet))
        .collect();
    assert_eq!(late, vec![(Some(1), Some(3))]);
}

/// E.6 underflow is `ScheduledRemoval < LastBitArrival`: a DFG whose last bit arrives exactly at
/// its removal is on time; one bit more is an underflow.
#[test]
fn a_dfg_whose_last_bit_arrives_at_its_removal_is_on_time() {
    let (seq, _) = operating_point_of(WITH_MODEL);
    let underflows = |bits: u64| {
        let model = model_of(&seq, &[record(FrameType::Key, 0, bits)]).unwrap();
        let frame = &model.frames[0];
        let underflow = model
            .violations
            .iter()
            .any(|v| v.kind == ViolationKind::SmoothingBufferUnderflow);
        (frame.last_bit_arrival - frame.scheduled_removal, underflow)
    };
    // the largest DFG still on time arrives exactly at its removal
    let (mut lo, mut hi) = (1u64, 1u64 << 40);
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        if underflows(mid).0 >= 0.0 {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    let exact = lo;
    assert_eq!(underflows(exact), (0.0, false));
    assert!(underflows(exact - 1).0 < 0.0 && !underflows(exact - 1).1);
    assert!(underflows(exact + 1).1);
}

/// E.6 overflow is more bits in the smoothing buffer than `BufferSize`: a lone DFG of exactly
/// `BufferSize` bits fits, one bit more overflows.
#[test]
fn a_dfg_of_exactly_the_buffer_size_does_not_overflow() {
    let (mut seq, _) = operating_point_of(WITH_MODEL);
    let setup = setup::setup_of(&seq).unwrap();
    // removed late enough for a full buffer to arrive first
    seq.operating_points[0]
        .operating_parameters
        .as_mut()
        .unwrap()
        .decoder_buffer_delay = (2 * 90_000 * setup.buffer_size / setup.bit_rate) as u32;
    let overflows = |bits: u64| {
        model_of(&seq, &[record(FrameType::Key, 0, bits)])
            .unwrap()
            .violations
            .iter()
            .any(|v| v.kind == ViolationKind::SmoothingBufferOverflow)
    };
    let (mut lo, mut hi) = (1u64, 1u64 << 40);
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        if overflows(mid) {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    let largest = lo - 1;
    assert_eq!(largest, setup.buffer_size);
}

/// E.6.2's `TimeDelta` runs from the *previous* DFG's last bit to the key frame's removal: a
/// large key frame whose own bits arrive late is still consistent when the frame before it
/// finished long enough ago.
#[test]
fn the_key_frame_gap_is_measured_from_the_previous_frames_last_bit() {
    let (seq, _) = operating_point_of(WITH_MODEL);
    let records = vec![
        record(FrameType::Key, 0, 14_000),
        record(FrameType::Inter, 3, 1000),
        record(FrameType::Key, 30, 1_000_000),
    ];
    let model = model_of(&seq, &records).unwrap();
    let delay = f64::from(
        seq.operating_points[0]
            .operating_parameters
            .as_ref()
            .unwrap()
            .decoder_buffer_delay,
    );
    let ticks = |from: f64| (model.frames[2].scheduled_removal - from) * 90_000.0;
    assert!(ticks(model.frames[1].last_bit_arrival) >= delay);
    assert!(ticks(model.frames[2].last_bit_arrival) < delay);
    assert!(!kinds(&model).contains(&ViolationKind::DecoderBufferDelayConsistency));
}

/// E.6.2 is `decoder_buffer_delay <= Ceil(TimeDelta)`: a key frame whose gap rounds up to exactly
/// the delay is consistent; the smallest growth of the previous frame past that breaks it.
#[test]
fn a_key_frame_gap_rounding_up_to_the_delay_is_consistent() {
    let (seq, _) = operating_point_of(WITH_MODEL);
    let delay = f64::from(
        seq.operating_points[0]
            .operating_parameters
            .as_ref()
            .unwrap()
            .decoder_buffer_delay,
    );
    let run = |bits: u64| {
        let records = vec![
            record(FrameType::Key, 0, 14_000),
            record(FrameType::Inter, 3, bits),
            record(FrameType::Key, 30, 1000),
        ];
        let model = model_of(&seq, &records).unwrap();
        let gap = (model.frames[2].scheduled_removal - model.frames[1].last_bit_arrival) * 90_000.0;
        let broken = kinds(&model).contains(&ViolationKind::DecoderBufferDelayConsistency);
        (gap, broken)
    };
    // more bits in frame 1 arrive later and shrink the gap
    let (mut lo, mut hi) = (1u64, 1u64 << 32);
    assert!(!run(lo).1 && run(hi).1);
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        if run(mid).1 {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    let (gap, broken) = run(lo - 1);
    assert!(!broken);
    assert_eq!((gap - 1e-6).ceil(), delay);
}

/// `frame_presentation_time` wraps at `1 << (frame_presentation_time_length_minus_1 + 1)`: a value
/// half the counter below the previous one is lifted by the whole counter (a smaller power of two
/// would land it elsewhere).
#[test]
fn a_wrapped_presentation_counter_is_lifted_by_the_streams_modulus() {
    let (seq, _) = operating_point_of(WITH_MODEL);
    let length = seq
        .decoder_model_info
        .as_ref()
        .unwrap()
        .frame_presentation_time_length_minus_1;
    let modulus = 1u64 << (length + 1);
    let mut records = vec![
        record(FrameType::Key, 0, 1),
        record(FrameType::Inter, 0, 1),
        record(FrameType::Inter, 0, 1),
    ];
    for (record, fpt) in records.iter_mut().zip([0, modulus - 4, modulus / 2]) {
        record.frame_presentation_time = Some(fpt);
    }
    let offsets = presentation_offsets(&seq, &records).unwrap();
    let ticks: Vec<f64> = offsets.iter().map(|o| (o * 30.0).round()).collect();
    assert_eq!(
        ticks,
        vec![0.0, (modulus - 4) as f64, (modulus + modulus / 2) as f64]
    );
    // a counter back at exactly 0 is the next wrap
    records[2].frame_presentation_time = Some(0);
    let offsets = presentation_offsets(&seq, &records).unwrap();
    assert_eq!((offsets[2] * 30.0).round(), modulus as f64);
}

/// After a later key frame, `frame_presentation_time` counts from that key frame, and only a
/// value below the time already reached *since it* has wrapped.
#[test]
fn presentation_after_a_later_key_frame_counts_from_it() {
    let (seq, _) = operating_point_of(WITH_MODEL);
    let mut records = vec![
        record(FrameType::Key, 0, 1),
        record(FrameType::Inter, 0, 1),
        record(FrameType::Key, 0, 1),
        record(FrameType::Inter, 0, 1),
    ];
    for (record, fpt) in records.iter_mut().zip([0, 10, 20, 5]) {
        record.frame_presentation_time = Some(fpt);
    }
    let offsets = presentation_offsets(&seq, &records).unwrap();
    let ticks: Vec<f64> = offsets.iter().map(|o| (o * 30.0).round()).collect();
    assert_eq!(ticks, vec![0.0, 10.0, 20.0, 25.0]);
}
