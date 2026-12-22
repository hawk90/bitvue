//! Edges of the public entry points (short and odd files, cancellation, state another stream or
//! an older run left behind), the per-packet fallbacks of `FrameHeaders::parse`, and indexing
//! checked against an independent walk of every AV1 IVF clip in `test_data`.

use crate::{
    build_frame_index_map, get_frame_syntax, get_timeline, index_ivf_av1, index_stream,
    index_stream_with_cancel,
};
use bitvue_engine::event::{Category, Severity};
use bitvue_engine::{Command, ContainerFormat, ContainerModel, Core, Event, StreamId, UnitModel};
use std::io::Write;
use std::sync::atomic::AtomicBool;

const FIXTURE: &[u8] = include_bytes!("../../../test_data/av1_test.ivf");

/// Opens `bytes` as a file on stream A of a new `Core`, with the temp file's path guard:
/// hold it for the test, dropping it deletes the file.
fn open_bytes(bytes: &[u8]) -> (Core, tempfile::TempPath) {
    let core = Core::new();
    let mut file = tempfile::NamedTempFile::new().unwrap();
    file.write_all(bytes).unwrap();
    core.handle_command(Command::OpenFile {
        stream: StreamId::A,
        path: file.path().to_path_buf(),
    });
    // The byte cache reopens the path: the caller holds the guard.
    (core, file.into_temp_path())
}

/// An IVF file: 32-byte header with `fourcc`, then one chunk per packet (pts = its index).
fn ivf(fourcc: &[u8; 4], packets: &[&[u8]]) -> Vec<u8> {
    let mut out = vec![0u8; 32];
    out[0..4].copy_from_slice(b"DKIF");
    out[6..8].copy_from_slice(&32u16.to_le_bytes());
    out[8..12].copy_from_slice(fourcc);
    out[12..14].copy_from_slice(&64u16.to_le_bytes());
    out[14..16].copy_from_slice(&48u16.to_le_bytes());
    out[16..20].copy_from_slice(&30u32.to_le_bytes());
    out[20..24].copy_from_slice(&1u32.to_le_bytes());
    out[24..28].copy_from_slice(&(packets.len() as u32).to_le_bytes());
    for (i, p) in packets.iter().enumerate() {
        out.extend_from_slice(&(p.len() as u32).to_le_bytes());
        out.extend_from_slice(&(i as u64).to_le_bytes());
        out.extend_from_slice(p);
    }
    out
}

/// The fixture's packets, in order.
fn fixture_packets() -> Vec<Vec<u8>> {
    bitvue_av1_codec::ivf::parse_ivf_packets(FIXTURE)
        .unwrap()
        .frames
        .into_iter()
        .map(|f| f.data)
        .collect()
}

/// `(severity, category, frame_index, message)` of every diagnostic among `events`.
fn diagnostics(events: &[Event]) -> Vec<(Severity, Category, Option<usize>, String)> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::DiagnosticAdded { diagnostic: d } => {
                Some((d.severity, d.category, d.frame_index, d.message.clone()))
            }
            _ => None,
        })
        .collect()
}

fn only_error(events: &[Event]) -> String {
    let d = diagnostics(events);
    assert_eq!(events.len(), 1, "{events:?}");
    assert_eq!(
        (d[0].0, d[0].1, d[0].2),
        (Severity::Error, Category::Container, None)
    );
    d[0].3.clone()
}

fn assert_unindexed(core: &Core) {
    let stream = core.get_stream(StreamId::A);
    let state = stream.read();
    assert!(state.container.is_none() && state.units.is_none());
}

#[test]
fn files_too_short_or_not_ivf_get_one_error_and_no_model() {
    for bytes in [
        &b"DKI"[..],
        b"\0",
        b"RIFF....",
        b"dkif",
        b"DKIG",
        b"DKIG\x00\x00\x20\x00AV01",
    ] {
        let (core, _file) = open_bytes(bytes);
        let message = only_error(&index_stream(&core, StreamId::A));
        assert!(
            message.starts_with("Unrecognised input: "),
            "{bytes:?}: {message}"
        );
        assert_unindexed(&core);
    }
    // The signature alone: an IVF whose header is cut
    let (core, _file) = open_bytes(b"DKIF");
    let message = only_error(&index_stream(&core, StreamId::A));
    assert!(
        message.starts_with("Failed to parse IVF stream: "),
        "{message}"
    );
    assert_unindexed(&core);
}

/// Every diagnostic is stamped with the wall clock at the time it is made and gets an id no
/// other diagnostic has.
#[test]
fn diagnostics_carry_the_current_time_and_distinct_ids() {
    let ms = || {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64
    };
    let core = Core::new();
    let before = ms();
    let mut events = index_stream(&core, StreamId::A);
    events.extend(index_stream(&core, StreamId::A));
    let after = ms();
    let mut ids = Vec::new();
    for event in &events {
        let Event::DiagnosticAdded { diagnostic: d } = event else {
            panic!("{event:?}")
        };
        assert!(
            (before..=after).contains(&d.timestamp_ms),
            "{} not in {before}..={after}",
            d.timestamp_ms
        );
        assert_eq!((d.count, d.impact_score, d.offset_bytes), (1, 60, 0));
        ids.push(d.id);
    }
    assert_eq!(ids.len(), 2);
    assert_ne!(ids[0], ids[1]);
}

#[test]
fn no_file_open_is_one_error_for_every_entry_point() {
    let core = Core::new();
    let (events, cancelled) = index_stream_with_cancel(&core, StreamId::B, &AtomicBool::new(false));
    assert!(!cancelled);
    assert_eq!(
        diagnostics(&events)[0].3,
        "No file open for this stream",
        "{events:?}"
    );
    assert!(get_timeline(&core, StreamId::B).is_err());
    assert!(build_frame_index_map(&core, StreamId::B).is_err());
    // Units from somewhere, but no file to read their bytes from
    {
        let stream = core.get_stream(StreamId::B);
        let mut state = stream.write();
        let mut unit = bitvue_engine::UnitNode::new(StreamId::B, "FRAME".into(), 32, 100);
        unit.frame_index = Some(0);
        state.units = Some(UnitModel {
            units: vec![unit],
            unit_count: 1,
            frame_count: 1,
        });
    }
    assert_eq!(
        get_frame_syntax(&core, StreamId::B, 0).unwrap_err(),
        "No file open for this stream"
    );
}

/// Was the body of `a_cancel_flag_raised_later_is_noticed_per_frame` in its first form: a
/// cancelled run returns no events and writes no state, neither over an unindexed stream nor over
/// an earlier run's model.
#[test]
fn a_cancelled_run_writes_no_state() {
    let (core, _file) = open_bytes(FIXTURE);
    let (events, cancelled) = index_stream_with_cancel(&core, StreamId::A, &AtomicBool::new(true));
    assert!(cancelled && events.is_empty());
    assert_unindexed(&core);

    let events = index_stream(&core, StreamId::A);
    assert_eq!(
        events.len(),
        2,
        "two ModelUpdated, no diagnostic: {events:?}"
    );
    let units_before = format!(
        "{:?}",
        core.get_stream(StreamId::A)
            .read()
            .units
            .as_ref()
            .unwrap()
            .units
    );
    let (events, cancelled) = index_stream_with_cancel(&core, StreamId::A, &AtomicBool::new(true));
    assert!(cancelled && events.is_empty());
    let stream = core.get_stream(StreamId::A);
    let state = stream.read();
    assert_eq!(
        format!("{:?}", state.units.as_ref().unwrap().units),
        units_before
    );
    assert_eq!(state.container.as_ref().unwrap().codec, "av1");
}

/// The container model of an indexed IVF: one AV1 track, the header's size, no duration,
/// bitrate or bit depth (not read), the unit counts equal.
#[test]
fn the_container_model_comes_from_the_ivf_header() {
    let (core, _file) = open_bytes(&ivf(b"AV01", &[]));
    let events = index_stream(&core, StreamId::A);
    assert_eq!(events.len(), 2, "{events:?}");
    let stream = core.get_stream(StreamId::A);
    let state = stream.read();
    let c: &ContainerModel = state.container.as_ref().unwrap();
    assert_eq!(c.format, ContainerFormat::Ivf);
    assert_eq!((c.codec.as_str(), c.track_count), ("av1", 1));
    assert_eq!((c.width, c.height), (Some(64), Some(48)));
    assert_eq!(
        (c.duration_ms, c.bitrate_bps, c.bit_depth),
        (None, None, None)
    );
    let u = state.units.as_ref().unwrap();
    assert_eq!((u.units.len(), u.unit_count, u.frame_count), (0, 0, 0));
}

/// A packet with no frame OBU while the full parser is in use: a warning for that frame, the
/// unit is untyped, and the frames around it keep their types.
#[test]
fn a_packet_without_a_frame_obu_is_reported_and_left_untyped() {
    let packets = fixture_packets();
    let td: &[u8] = &[0x12, 0x00];
    let data = ivf(b"AV01", &[&packets[0], td, &packets[1]]);
    let (_, units, diags) = index_ivf_av1(&data, StreamId::A, &AtomicBool::new(false))
        .unwrap()
        .unwrap();
    let types: Vec<_> = units.iter().map(|u| u.frame_type.as_deref()).collect();
    assert_eq!(types, [Some("I"), Some("?"), Some("P")]);
    assert_eq!(units[1].qp_avg, None);
    assert_eq!(units[1].ref_frames, None);
    assert!(
        units[2].qp_avg.is_some(),
        "the full parser still reads frame 2"
    );
    let d = diagnostics(&diags);
    assert_eq!(
        d,
        [(
            Severity::Warn,
            Category::Bitstream,
            Some(1),
            "No frame OBU found in this IVF chunk".to_string()
        )]
    );
}

/// Without a sequence header the approximate parser types frames; a frame header OBU it cannot
/// read gets its own warning (and no "real parse failed" one: the real parser never ran).
#[test]
fn an_unreadable_frame_header_without_a_sequence_header_is_reported() {
    let empty_frame_header: &[u8] = &[0x12, 0x00, 0x1A, 0x00];
    let td_only: &[u8] = &[0x12, 0x00];
    let data = ivf(b"AV01", &[empty_frame_header, td_only]);
    let (_, units, diags) = index_ivf_av1(&data, StreamId::A, &AtomicBool::new(false))
        .unwrap()
        .unwrap();
    assert_eq!(units.len(), 2);
    assert!(units.iter().all(|u| u.frame_type.as_deref() == Some("?")));
    let messages: Vec<_> = diagnostics(&diags)
        .into_iter()
        .map(|(s, _, f, m)| (s, f, m))
        .collect();
    assert_eq!(
        messages,
        [
            (
                Severity::Warn,
                Some(0),
                "Failed to parse this frame's AV1 frame header".to_string()
            ),
            (
                Severity::Warn,
                Some(1),
                "No frame OBU found in this IVF chunk".to_string()
            ),
        ]
    );
}

/// Once the full parser fails mid-stream, references stop for the rest of the stream (one
/// warning saying so) while frame types keep coming from the approximate parser.
#[test]
fn a_full_parse_failure_drops_references_for_the_rest_of_the_stream() {
    let packets = fixture_packets();
    // Packet 2: a temporal delimiter and a Frame OBU with no payload, which neither parser reads
    let broken = vec![0x12, 0x00, 0x32, 0x00];
    let (_, units, diags) = index_ivf_av1(
        &ivf(
            b"AV01",
            &[&packets[0], &packets[1], &broken, &packets[3], &packets[4]],
        ),
        StreamId::A,
        &AtomicBool::new(false),
    )
    .unwrap()
    .unwrap();
    assert!(units[1].ref_frames.is_some() && units[1].qp_avg.is_some());
    for unit in &units[2..] {
        assert_eq!((&unit.ref_frames, unit.qp_avg), (&None, None), "{unit:?}");
    }
    assert!(units[3].frame_type.is_some());
    let d = diagnostics(&diags);
    let at_2: Vec<_> = d
        .iter()
        .filter(|(s, c, f, _)| (*s, *c, *f) == (Severity::Warn, Category::Bitstream, Some(2)))
        .map(|(.., m)| m.as_str())
        .collect();
    assert_eq!(at_2.len(), 2, "{d:?}");
    assert_eq!(at_2[0], "Failed to parse this frame's AV1 frame header");
    assert!(at_2[1].starts_with("Real AV1 frame-header parse failed"));
    assert_eq!(
        d.iter()
            .filter(|(.., m)| m.starts_with("Real AV1 frame-header parse failed"))
            .count(),
        1,
        "{d:?}"
    );
}

#[test]
fn get_frame_syntax_refuses_units_it_cannot_read() {
    let (core, _file) = open_bytes(FIXTURE);
    index_stream(&core, StreamId::A);
    let set = |f: &dyn Fn(&mut bitvue_engine::StreamState)| {
        let stream = core.get_stream(StreamId::A);
        let mut state = stream.write();
        f(&mut state);
    };
    let first = |state: &mut bitvue_engine::StreamState| -> bitvue_engine::UnitNode {
        state.units.as_ref().unwrap().units[0].clone()
    };
    let original = {
        let stream = core.get_stream(StreamId::A);
        let mut state = stream.write();
        first(&mut state)
    };
    let with_unit = |offset: u64, size: usize| {
        set(&|state| {
            let unit = &mut state.units.as_mut().unwrap().units[0];
            unit.offset = offset;
            unit.size = size;
        });
        get_frame_syntax(&core, StreamId::A, 0)
    };

    // A chunk header and nothing else (or less)
    for size in [0, 1, 12] {
        let err = with_unit(original.offset, size).unwrap_err();
        assert_eq!(
            err,
            format!(
                "Unit at offset {} is too small to contain OBU data",
                original.offset
            )
        );
    }
    // One byte of OBU data: no frame OBU in it
    assert_eq!(
        with_unit(original.offset, 13).unwrap_err(),
        "No Frame/FrameHeader OBU found in this unit's chunk"
    );
    // Past the end of the file
    let err = with_unit(FIXTURE.len() as u64, 100).unwrap_err();
    assert!(err.starts_with("Failed to read OBU bytes: "), "{err}");
    // Back to the real unit: a tree, and `.syntax` holds it
    let model = with_unit(original.offset, original.size).unwrap();
    assert!(!model.nodes.is_empty());

    // A container of another codec
    set(&|state| state.container.as_mut().unwrap().codec = "mpeg2".into());
    assert_eq!(
        get_frame_syntax(&core, StreamId::A, 0).unwrap_err(),
        "Syntax parsing is not available for this stream's codec (\"mpeg2\")"
    );
    assert_eq!(
        get_timeline(&core, StreamId::A).unwrap_err(),
        "Timeline building is not available for this stream's codec (\"mpeg2\"); an H.264 \
         / H.265 / H.266 / VP9 stream's frames carry their display order in the frame list"
    );
    // No container at all reads as codec ""
    set(&|state| state.container = None);
    assert!(get_frame_syntax(&core, StreamId::A, 0)
        .unwrap_err()
        .contains("codec (\"\")"));
    assert!(build_frame_index_map(&core, StreamId::A)
        .unwrap_err()
        .contains("codec (\"\")"));
}

/// A frame OBU that `parse_obu_syntax` cannot read is an error naming that step.
#[test]
fn get_frame_syntax_reports_an_unparsable_frame_obu() {
    // Temporal delimiter, then a Frame OBU with no payload
    let data = ivf(b"AV01", &[&[0x12, 0x00, 0x32, 0x00]]);
    let (core, _file) = open_bytes(&data);
    index_stream(&core, StreamId::A);
    let err = get_frame_syntax(&core, StreamId::A, 0).unwrap_err();
    assert!(err.starts_with("Failed to parse OBU syntax: "), "{err}");
    assert!(core.get_stream(StreamId::A).read().syntax.is_none());
}

#[test]
fn a_timeline_needs_units_with_a_frame_index() {
    let (core, _file) = open_bytes(FIXTURE);
    index_stream(&core, StreamId::A);
    {
        let stream = core.get_stream(StreamId::A);
        let mut state = stream.write();
        for unit in &mut state.units.as_mut().unwrap().units {
            unit.frame_index = None;
        }
    }
    let err = get_timeline(&core, StreamId::A).unwrap_err();
    assert_eq!(
        err,
        "No frame units found -- has index_stream run for this stream?"
    );
    assert!(build_frame_index_map(&core, StreamId::A).is_err());
}

/// `build_frame_index_map` and `get_timeline` read the same units: one entry per frame, the
/// fixture is low-delay (display order is decode order) and every pts is the IVF timestamp.
#[test]
fn the_frame_index_map_agrees_with_the_timeline() {
    let (core, _file) = open_bytes(FIXTURE);
    index_stream(&core, StreamId::A);
    let map = build_frame_index_map(&core, StreamId::A).unwrap();
    let timeline = get_timeline(&core, StreamId::A).unwrap();
    let stream = core.get_stream(StreamId::A);
    let state = stream.read();
    let units = &state.units.as_ref().unwrap().units;
    assert_eq!(map.frame_count(), units.len());
    assert_eq!(timeline.frame_count(), units.len());
    assert!(!map.has_reordering());
    for (i, unit) in units.iter().enumerate() {
        assert_eq!(map.display_to_decode_idx(i), Some(i));
        assert_eq!(map.get_pts(i), unit.pts);
    }
}

/// Every AV1 IVF clip in `test_data`, indexed through `Core`, against an independent walk of the
/// IVF chunks: one unit per chunk at its offset, covering the chunk header and payload, with the
/// chunk's timestamp; the container size is the header's. Then metamorphic: the file cut after
/// any packet indexes to a prefix of the same units (`ref_frames` aside: a picture shown later
/// maps to a frame the cut file does not have), and a cut inside the next chunk header adds one
/// container warning at the cut and nothing else.
#[test]
fn every_av1_clip_indexes_to_its_ivf_chunks() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test_data");
    let mut clips = 0;
    let mut names: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "ivf"))
        .collect();
    names.sort();
    for path in names {
        let data = std::fs::read(&path).unwrap();
        if &data[8..12] != b"AV01" {
            continue;
        }
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        clips += 1;

        // The independent walk
        let header_size = u16::from_le_bytes([data[6], data[7]]) as usize;
        let mut chunks = Vec::new();
        let mut at = header_size;
        while at + 12 <= data.len() {
            let size = u32::from_le_bytes(data[at..at + 4].try_into().unwrap()) as usize;
            if at + 12 + size > data.len() {
                break;
            }
            let pts = u64::from_le_bytes(data[at + 4..at + 12].try_into().unwrap());
            chunks.push((at as u64, 12 + size, pts));
            at += 12 + size;
        }
        let whole = at == data.len();

        let (core, _file) = open_bytes(&data);
        let events = index_stream(&core, StreamId::A);
        let stream = core.get_stream(StreamId::A);
        let state = stream.read();
        let container = state.container.as_ref().unwrap();
        assert_eq!(
            (container.width, container.height),
            (
                Some(u16::from_le_bytes([data[12], data[13]]) as u32),
                Some(u16::from_le_bytes([data[14], data[15]]) as u32)
            ),
            "{name}"
        );
        let units = &state.units.as_ref().unwrap().units;
        let got: Vec<_> = units
            .iter()
            .map(|u| (u.offset, u.size, u.pts.unwrap()))
            .collect();
        assert_eq!(got, chunks, "{name}");
        for (i, u) in units.iter().enumerate() {
            assert_eq!(u.frame_index, Some(i), "{name}");
            assert_eq!(&*u.unit_type, "FRAME");
        }
        let warnings = diagnostics(&events)
            .into_iter()
            .filter(|d| d.1 == Category::Container)
            .count();
        assert_eq!(warnings, usize::from(!whole), "{name}: {events:?}");

        if !whole || chunks.len() < 2 {
            continue;
        }
        let strip = |u: &bitvue_engine::UnitNode| {
            let mut u = u.clone();
            u.ref_frames = None;
            format!("{u:?}")
        };
        let full: Vec<String> = units.iter().map(strip).collect();
        for k in [1, chunks.len() / 2, chunks.len() - 1] {
            let end = (chunks[k].0) as usize;
            let (_, cut_units, cut_diags) =
                index_ivf_av1(&data[..end], StreamId::A, &AtomicBool::new(false))
                    .unwrap()
                    .unwrap();
            let cut: Vec<String> = cut_units.iter().map(strip).collect();
            assert_eq!(cut, full[..k], "{name}: cut after packet {k}");

            let (_, torn_units, torn_diags) =
                index_ivf_av1(&data[..end + 5], StreamId::A, &AtomicBool::new(false))
                    .unwrap()
                    .unwrap();
            assert_eq!(torn_units.len(), k, "{name}");
            assert_eq!(torn_diags.len(), cut_diags.len() + 1, "{name}");
            match &torn_diags[0] {
                Event::DiagnosticAdded { diagnostic: d } => {
                    assert_eq!(
                        (d.severity, d.category, d.offset_bytes),
                        (Severity::Warn, Category::Container, end as u64),
                        "{name}"
                    );
                }
                other => panic!("{other:?}"),
            }
        }
    }
    assert!(clips >= 50, "{clips} AV1 clips");
}

mod props {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #![proptest_config(ProptestConfig { cases: 96, failure_persistence: None, ..ProptestConfig::default() })]

        /// Any packet payloads after a valid header (the fixture's first packet, so the full
        /// parser runs, or none): one unit per packet, back to back, in order, and only
        /// per-frame warnings.
        #[test]
        fn arbitrary_packets_index_one_unit_each(
            with_sequence_header in any::<bool>(),
            packets in prop::collection::vec(prop::collection::vec(any::<u8>(), 0..48), 0..6),
        ) {
            let first = fixture_packets().swap_remove(0);
            let mut all: Vec<&[u8]> = Vec::new();
            if with_sequence_header {
                all.push(&first);
            }
            all.extend(packets.iter().map(Vec::as_slice));
            let data = ivf(b"AV01", &all);
            let (_, units, diags) = index_ivf_av1(&data, StreamId::A, &AtomicBool::new(false))
                .unwrap()
                .unwrap();
            prop_assert_eq!(units.len(), all.len());
            let mut at = 32u64;
            for (i, (unit, p)) in units.iter().zip(&all).enumerate() {
                prop_assert_eq!((unit.offset, unit.size), (at, 12 + p.len()));
                prop_assert_eq!(unit.frame_index, Some(i));
                prop_assert_eq!(unit.pts, Some(i as u64));
                at += 12 + p.len() as u64;
            }
            for (severity, category, frame, _) in diagnostics(&diags) {
                prop_assert_eq!((severity, category), (Severity::Warn, Category::Bitstream));
                prop_assert!(frame.is_some_and(|f| f < all.len()));
            }
        }

        /// The fixture cut anywhere past its header indexes the whole packets before the cut,
        /// and warns about the cut unless it falls on a packet boundary.
        #[test]
        fn the_fixture_cut_anywhere_indexes_the_packets_before_the_cut(
            cut in 32usize..FIXTURE.len()
        ) {
            let (_, units, diags) = index_ivf_av1(&FIXTURE[..cut], StreamId::A, &AtomicBool::new(false))
                .unwrap()
                .unwrap();
            let end = units.last().map_or(32, |u| u.offset as usize + u.size);
            prop_assert!(end <= cut);
            let warned = diagnostics(&diags).iter().any(|d| d.1 == Category::Container);
            prop_assert_eq!(warned, end != cut);
        }
    }
}
