//! The IVF/VP9 adapter: frames, display order and timestamps against FFmpeg (`ffprobe
//! -show_frames`) for every VP9 clip of test_data, every frame's uncompressed header in the
//! syntax tree against FFmpeg `trace_headers` (the `bitvue-vp9` fixtures), the superframe split
//! against FFmpeg's `vp9_superframe_split`, hidden and show_existing_frame frames, references,
//! the adapter choice by fourcc and the diagnostics for damaged input.

use crate::adapter::CodecAdapter;
use crate::ivf_vp9::{frame_type_label, index, read_stream, superframe_split};
use bitvue_engine::event::Severity;
use bitvue_engine::{Event, StreamId, SyntaxModel, UnitNode};
use std::collections::HashMap;
use std::sync::atomic::AtomicBool;

fn root() -> String {
    format!("{}/../..", env!("CARGO_MANIFEST_DIR"))
}

fn clip(name: &str) -> Vec<u8> {
    std::fs::read(format!("{}/test_data/{name}", root())).unwrap()
}

/// A synthetic stream of `bitvue-vp9`'s FFmpeg trace oracle (`tests/fixtures/<name>.ivf`).
fn synthetic(name: &str) -> Vec<u8> {
    std::fs::read(format!(
        "{}/crates/bitvue-vp9/tests/fixtures/{name}.ivf",
        root()
    ))
    .unwrap()
}

fn indexed(data: &[u8]) -> crate::adapter::IndexedStream {
    index(data, StreamId::A, &AtomicBool::new(false))
        .unwrap()
        .unwrap()
}

fn messages(events: &[Event]) -> Vec<(Severity, Option<usize>, String)> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::DiagnosticAdded { diagnostic: d } => {
                Some((d.severity, d.frame_index, d.message.clone()))
            }
            _ => None,
        })
        .collect()
}

/// `ffprobe -v error -show_entries frame=pts,pkt_pos -of csv=p=0 <clip>` (FFmpeg 9.1) for every
/// VP9 IVF clip of test_data: one `(pts, pkt_pos)` per frame FFmpeg outputs, in output order;
/// `pkt_pos` is the offset of the packet's IVF frame header.
const FFPROBE_FRAMES: [(&str, &[(u64, u64)]); 4] = [
    (
        "sample_vp9.ivf",
        &[
            (0, 32),
            (1, 7019),
            (2, 10060),
            (3, 10768),
            (4, 11531),
            (5, 12484),
            (6, 13591),
            (7, 14465),
            (8, 15574),
            (9, 16587),
            (10, 17693),
            (11, 21258),
            (12, 22477),
            (13, 23465),
            (14, 24538),
            (15, 25670),
            (16, 26958),
            (17, 27995),
            (18, 29089),
            (19, 30272),
            (20, 31284),
            (21, 34680),
            (22, 35813),
            (23, 37159),
            (24, 38242),
            (25, 39396),
            (26, 40441),
            (27, 41661),
            (28, 42638),
            (29, 43841),
            (30, 44919),
            (31, 48387),
            (32, 49606),
            (33, 50681),
            (34, 51841),
            (35, 52853),
            (36, 54084),
            (37, 55108),
            (38, 56273),
            (39, 57252),
            (40, 58498),
            (41, 61264),
            (42, 62803),
            (43, 63951),
            (44, 65169),
            (45, 66447),
            (46, 67901),
            (47, 69243),
            (48, 70467),
            (49, 71900),
            (50, 73096),
            (51, 76366),
            (52, 77459),
            (53, 78706),
            (54, 79692),
            (55, 80872),
            (56, 81963),
            (57, 83248),
            (58, 84210),
            (59, 85508),
        ],
    ),
    ("vp9_libvpx_4160x16_tiles.ivf", &[(0, 32), (1, 1648)]),
    (
        "vp9_libvpx_576x32_resize.ivf",
        &[
            (0, 32),
            (1, 1576),
            (2, 2001),
            (3, 2231),
            (4, 3270),
            (5, 3473),
        ],
    ),
    (
        "vp9_test.ivf",
        &[
            (0, 32),
            (1, 5470),
            (2, 5620),
            (3, 5841),
            (4, 6015),
            (5, 6288),
            (6, 6438),
            (7, 6664),
            (8, 6811),
            (9, 7128),
            (10, 7276),
            (11, 7545),
            (12, 7703),
            (13, 7946),
            (14, 8117),
            (15, 8352),
            (16, 8563),
            (17, 8947),
            (18, 9119),
            (19, 9348),
            (20, 9548),
            (21, 9855),
            (22, 10007),
            (23, 10220),
            (24, 10385),
            (25, 10720),
            (26, 10890),
            (27, 11102),
            (28, 11276),
            (29, 11560),
        ],
    ),
];

/// The VP9 IVF clips of test_data (fourcc `VP90`).
fn vp9_clips() -> Vec<String> {
    let mut out: Vec<String> = std::fs::read_dir(format!("{}/test_data", root()))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".ivf"))
        .filter(|n| clip(n).get(8..12) == Some(b"VP90"))
        .collect();
    out.sort();
    out
}

/// The shown frames of `units` in display order: `(pts, offset of the packet's IVF frame
/// header)`, the packet found from the unit's own offset.
fn shown(data: &[u8], units: &[UnitNode]) -> Vec<(u64, u64)> {
    let walk = read_stream(data, &AtomicBool::new(false)).unwrap().unwrap();
    let mut out: Vec<(usize, u64, u64)> = units
        .iter()
        .zip(&walk.frames)
        .filter_map(|(u, f)| {
            Some((
                u.display_order?,
                u.pts.unwrap(),
                walk.packets[f.packet].offset as u64,
            ))
        })
        .collect();
    out.sort();
    assert!(out.iter().enumerate().all(|(i, s)| s.0 == i), "{out:?}");
    out.into_iter().map(|(_, pts, pos)| (pts, pos)).collect()
}

/// Every VP9 clip of test_data: the frames FFmpeg outputs are the shown frames, with the same
/// timestamps and packets, in the same order; no hidden frame has a display position or a
/// timestamp.
#[test]
fn shown_frames_match_ffprobe_for_every_vp9_clip() {
    let names: Vec<&str> = FFPROBE_FRAMES.iter().map(|c| c.0).collect();
    assert_eq!(vp9_clips(), names, "every VP9 clip has its ffprobe row");
    for (name, frames) in FFPROBE_FRAMES {
        let data = clip(name);
        let got = indexed(&data);
        assert_eq!(got.container.codec, "vp9", "{name}");
        assert_eq!(shown(&data, &got.units), frames, "{name}");
        for u in &got.units {
            assert_eq!(u.display_order.is_some(), u.pts.is_some(), "{name}");
        }
        assert!(messages(&got.diagnostics).is_empty(), "{name}");
    }
}

/// A trace fixture block: `(packet, frame in packet or None for a superframe index)` and its
/// lines `(bit position, element, value)`.
type Blocks = HashMap<(usize, Option<usize>), Vec<(u64, String, i64)>>;

/// The blocks of a `bitvue-vp9` trace fixture (`scripts/vp9_trace_fixture.py`), of `label` only
/// when given.
fn trace_blocks(fixture: &str, label: Option<&str>) -> Blocks {
    let text = std::fs::read_to_string(format!(
        "{}/crates/bitvue-vp9/tests/fixtures/{fixture}.trace",
        root()
    ))
    .unwrap();
    let mut out = Blocks::new();
    let mut current: Option<(usize, Option<usize>)> = None;
    for line in text.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts[0] == "@" {
            let key = (parts[1].parse().unwrap(), parts[2].parse().ok());
            let mine = label.is_none_or(|l| parts.get(4) == Some(&l));
            current = mine.then_some(key);
            if mine {
                out.insert(key, Vec::new());
            }
        } else if let Some(key) = current {
            out.get_mut(&key).unwrap().push((
                parts[0].parse().unwrap(),
                parts[1].to_string(),
                parts[2].parse().unwrap(),
            ));
        }
    }
    out
}

/// The children of the node named `name` under the root of `model`: `(bit offset from
/// `base_bit`, name, value)`.
fn tree_fields(model: &SyntaxModel, name: &str, base_bit: u64) -> Vec<(u64, String, i64)> {
    let root = &model.nodes[&model.root_id];
    let node = root
        .children
        .iter()
        .map(|id| &model.nodes[id])
        .find(|n| n.field_name == name)
        .unwrap_or_else(|| panic!("no {name}"));
    node.children
        .iter()
        .map(|id| &model.nodes[id])
        .map(|n| {
            (
                n.bit_range.start_bit - base_bit,
                n.field_name.clone(),
                n.value.as_deref().unwrap().parse().unwrap(),
            )
        })
        .collect()
}

fn value(lines: &[(u64, String, i64)], name: &str) -> Option<i64> {
    lines.iter().find(|l| l.1 == name).map(|l| l.2)
}

/// Checks a stream against FFmpeg's trace of it: the frames are FFmpeg's (one per traced frame
/// header, the packet's superframe index where FFmpeg traced one), each frame's
/// `uncompressed_header` / `superframe_index` in the syntax tree is FFmpeg's element for element
/// (bit position, name, value), and the unit's type, QP, reference slots, references (slots
/// followed through FFmpeg's refresh_frame_flags) and visibility follow from FFmpeg's values.
/// Returns the number of shown frames (what FFmpeg outputs).
fn check_against_trace(name: &str, data: &[u8], blocks: &Blocks) -> usize {
    let got = indexed(data);
    let walk = read_stream(data, &AtomicBool::new(false)).unwrap().unwrap();
    let frame_blocks = blocks.keys().filter(|k| k.1.is_some()).count();
    assert_eq!(walk.frames.len(), frame_blocks, "{name}: frames");
    // The trace's references: the frame that last refreshed each slot.
    let mut slots: [Option<usize>; 8] = [None; 8];
    let mut shown = 0;
    for (i, (unit, f)) in got.units.iter().zip(&walk.frames).enumerate() {
        let ctx = format!(
            "{name} frame {i} (packet {}, {})",
            f.packet, f.index_in_packet
        );
        let lines = &blocks[&(f.packet, Some(f.index_in_packet))];
        let model = crate::vp9_syntax::frame_tree(data, &walk, i);
        assert_eq!(
            &tree_fields(&model, "uncompressed_header", f.offset as u64 * 8),
            lines,
            "{ctx}"
        );
        let packet = &walk.packets[f.packet];
        match blocks.get(&(f.packet, None)) {
            Some(index) => {
                let at = (packet.offset + 12 + packet.index_offset.unwrap()) as u64 * 8;
                assert_eq!(&tree_fields(&model, "superframe_index", at), index, "{ctx}");
            }
            None => assert_eq!(packet.index_offset, None, "{ctx}"),
        }

        let v = |n: &str| value(lines, n);
        let show_existing = v("show_existing_frame") == Some(1);
        let key = !show_existing && v("frame_type") == Some(0);
        let intra_only = v("intra_only") == Some(1);
        let want_label = if show_existing {
            "SE"
        } else if key {
            "I"
        } else if intra_only {
            "IO"
        } else {
            "P"
        };
        assert_eq!(unit.frame_type.as_deref(), Some(want_label), "{ctx}");
        let visible = show_existing || v("show_frame") == Some(1);
        assert_eq!(unit.display_order.is_some(), visible, "{ctx}");
        assert_eq!(unit.pts.is_some(), visible, "{ctx}");
        assert_eq!(
            unit.picture_type.as_deref().unwrap().ends_with(", hidden"),
            !visible,
            "{ctx}"
        );
        shown += usize::from(visible);
        assert_eq!(unit.qp_avg.map(i64::from), v("base_q_idx"), "{ctx}");
        let ref_idx: Vec<u8> = (0..3)
            .filter_map(|k| v(&format!("ref_frame_idx[{k}]")).map(|s| s as u8))
            .collect();
        let want_refs: Vec<u8> = if show_existing {
            vec![v("frame_to_show_map_idx").unwrap() as u8]
        } else {
            ref_idx
        };
        let want_frames: Option<Vec<usize>> =
            want_refs.iter().try_fold(Vec::new(), |mut acc, s| {
                let frame = slots[usize::from(*s)]?;
                if !acc.contains(&frame) {
                    acc.push(frame);
                }
                Some(acc)
            });
        if want_refs.is_empty() {
            assert_eq!(unit.ref_slots, None, "{ctx}");
            assert_eq!(unit.ref_frames, Some(Vec::new()), "{ctx}");
        } else {
            assert_eq!(unit.ref_slots.as_ref(), Some(&want_refs), "{ctx}");
            assert_eq!(unit.ref_frames, want_frames, "{ctx}");
        }
        let refresh = if key {
            0xFF
        } else {
            v("refresh_frame_flags").unwrap_or(0)
        };
        for (s, slot) in slots.iter_mut().enumerate() {
            if refresh & (1 << s) != 0 {
                *slot = Some(i);
            }
        }
    }
    shown
}

#[test]
fn every_frame_header_of_every_vp9_clip_is_ffmpegs_in_the_syntax_tree() {
    for (name, frames) in FFPROBE_FRAMES {
        let stem = name.trim_end_matches(".ivf");
        let shown = check_against_trace(name, &clip(name), &trace_blocks(stem, None));
        assert_eq!(shown, frames.len(), "{name}");
    }
}

/// FFmpeg 9.1's `vp9_superframe_split` of the synthetic streams: the size of each packet it
/// outputs (`ffmpeg -i <stream> -c copy -bsf:v vp9_superframe_split -f framemd5 -`), grouped by
/// input packet.
const FFMPEG_SPLIT: [(&str, &[&[usize]]); 4] = [
    (
        "synth_p0_features",
        &[&[51], &[23], &[32], &[23], &[1], &[18, 1], &[17, 1, 1]],
    ),
    ("synth_p1_444", &[&[22], &[23], &[17], &[21]]),
    ("synth_p2_high_bitdepth", &[&[22], &[23], &[17]]),
    ("synth_p3_rgb_422", &[&[22], &[22], &[2]]),
];

/// The synthetic streams of `bitvue-vp9`'s FFmpeg oracle (superframes with 2- and 4-byte sizes,
/// hidden frames, show_existing_frame frames alone and in superframes, intra-only frames, every
/// profile): split as FFmpeg splits them, and every frame as FFmpeg traces it.
#[test]
fn synthetic_streams_split_and_read_as_ffmpeg_does() {
    for (name, split) in FFMPEG_SPLIT {
        let data = synthetic(name);
        let walk = read_stream(&data, &AtomicBool::new(false))
            .unwrap()
            .unwrap();
        let mut got: Vec<Vec<usize>> = vec![Vec::new(); walk.packets.len()];
        for f in &walk.frames {
            got[f.packet].push(f.size);
        }
        let want: Vec<Vec<usize>> = split.iter().map(|p| p.to_vec()).collect();
        assert_eq!(got, want, "{name}");
        check_against_trace(name, &data, &trace_blocks("synthetic", Some(name)));
        assert!(messages(&indexed(&data).diagnostics).is_empty(), "{name}");
    }
}

/// synth_p0_features, frame by frame: hidden frames have no display position or timestamp,
/// show_existing_frame frames show the frame that refreshed their slot, at their packet's
/// timestamp, and are no key frames.
#[test]
fn hidden_and_show_existing_frames_of_a_superframe() {
    let data = synthetic("synth_p0_features");
    let got = indexed(&data);
    let row = |u: &UnitNode| {
        (
            u.frame_type.as_deref().unwrap().to_string(),
            u.picture_type.as_deref().unwrap().to_string(),
            u.display_order,
            u.pts,
            u.ref_frames.clone(),
            u.ref_slots.clone(),
        )
    };
    let rows: Vec<_> = got.units.iter().map(row).collect();
    let s = |x: &str| x.to_string();
    assert_eq!(
        rows,
        vec![
            (s("I"), s("KEY_FRAME"), Some(0), Some(0), Some(vec![]), None),
            // Hidden intra-only frame refreshing slots 2 and 5.
            (
                s("IO"),
                s("INTRA_ONLY_FRAME, hidden"),
                None,
                None,
                Some(vec![]),
                None
            ),
            // LAST slot 2 and GOLDEN slot 5: frame 1; ALTREF slot 0: frame 0.
            (
                s("P"),
                s("INTER_FRAME"),
                Some(1),
                Some(2),
                Some(vec![1, 0]),
                Some(vec![2, 5, 0])
            ),
            (
                s("P"),
                s("INTER_FRAME"),
                Some(2),
                Some(3),
                Some(vec![2, 0]),
                Some(vec![0, 7, 3])
            ),
            // Slot 5: the hidden intra-only frame, shown now.
            (
                s("SE"),
                s("SHOW_EXISTING_FRAME, slot 5"),
                Some(3),
                Some(4),
                Some(vec![1]),
                Some(vec![5])
            ),
            // Packet 5: a hidden inter frame refreshing slot 6, then shown by show_existing.
            // Slots 1, 2, 3: frame 3 (its refresh 0b10), frame 1, frame 0.
            (
                s("P"),
                s("INTER_FRAME, hidden"),
                None,
                None,
                Some(vec![3, 1, 0]),
                Some(vec![1, 2, 3])
            ),
            (
                s("SE"),
                s("SHOW_EXISTING_FRAME, slot 6"),
                Some(4),
                Some(5),
                Some(vec![5]),
                Some(vec![6])
            ),
            // Packet 6: one coded frame and two show_existing_frame frames, all at timestamp 6.
            (
                s("P"),
                s("INTER_FRAME"),
                Some(5),
                Some(6),
                Some(vec![5, 3, 1]),
                Some(vec![6, 1, 2])
            ),
            (
                s("SE"),
                s("SHOW_EXISTING_FRAME, slot 1"),
                Some(6),
                Some(6),
                Some(vec![3]),
                Some(vec![1])
            ),
            (
                s("SE"),
                s("SHOW_EXISTING_FRAME, slot 7"),
                Some(7),
                Some(6),
                Some(vec![2]),
                Some(vec![7])
            ),
        ]
    );
    // The units of a packet cover it: the first from its IVF frame header, the last to its end.
    let walk = read_stream(&data, &AtomicBool::new(false))
        .unwrap()
        .unwrap();
    let mut at = 32;
    for u in &got.units {
        assert_eq!(u.offset, at);
        at += u.size as u64;
    }
    assert_eq!(at, data.len() as u64);
    let p6 = &walk.packets[6];
    assert_eq!(got.units[7].offset, p6.offset as u64);
    assert_eq!(walk.frames[8].offset, p6.offset + 12 + 17);
    // Not key frames: the labels the frontend reads as key frames are only "I".
    assert!(
        got.units
            .iter()
            .filter(|u| u.frame_type.as_deref() == Some("I"))
            .count()
            == 1
    );
}

/// Every unit of every VP9 clip covers the file from the end of the IVF file header to its end,
/// in order.
#[test]
fn units_cover_the_file() {
    for name in vp9_clips() {
        let data = clip(&name);
        let got = indexed(&data);
        let mut at = 32u64;
        for u in &got.units {
            assert_eq!(u.offset, at, "{name}");
            at += u.size as u64;
        }
        assert_eq!(at, data.len() as u64, "{name}");
    }
}

#[test]
fn container_model_of_a_vp9_clip() {
    let c = indexed(&clip("vp9_test.ivf")).container;
    assert_eq!(c.format, bitvue_engine::ContainerFormat::Ivf);
    assert_eq!(c.codec, "vp9");
    assert_eq!(
        (c.width, c.height, c.bit_depth),
        (Some(320), Some(240), Some(8))
    );
    assert_eq!((c.frame_rate_num, c.frame_rate_den), (Some(30), Some(1)));
    // The 576x32 clip changes size; the container has the first key frame's.
    let c = indexed(&clip("vp9_libvpx_576x32_resize.ivf")).container;
    assert_eq!((c.width, c.height), (Some(576), Some(32)));
}

#[test]
fn superframe_split_follows_ffmpeg() {
    let frames = superframe_split;
    // No marker: one frame.
    assert_eq!(frames(&[0x82, 0x49, 0x83]), Ok((vec![(0, 3)], None)));
    // A marker-like last byte without the matching first marker: one frame.
    assert_eq!(frames(&[1, 2, 3, 0xC1]), Ok((vec![(0, 4)], None)));
    // Two frames of 2 and 1 bytes, 1-byte sizes.
    let p = [9, 9, 8, 0xC1, 2, 1, 0xC1];
    assert_eq!(frames(&p), Ok((vec![(0, 2), (2, 1)], Some(3))));
    // A gap before the index: FFmpeg ignores it.
    let p = [9, 9, 8, 7, 0xC1, 2, 1, 0xC1];
    assert_eq!(frames(&p), Ok((vec![(0, 2), (2, 1)], Some(4))));
    // One frame in a superframe: split (the index is not frame data).
    let p = [9, 9, 0xC0, 2, 0xC0];
    assert_eq!(frames(&p), Ok((vec![(0, 2)], Some(2))));
    // A size of 0, sizes into the index, an empty packet: not split.
    assert!(frames(&[9, 9, 8, 0xC1, 0, 3, 0xC1])
        .unwrap_err()
        .contains("is 0"));
    assert!(frames(&[9, 9, 8, 0xC1, 2, 2, 0xC1])
        .unwrap_err()
        .contains("ends at byte 4"));
    assert!(frames(&[]).is_err());
    // Exactly up to the index: allowed.
    let p = [9, 9, 8, 0xC1, 2, 1, 0xC1];
    assert!(frames(&p).is_ok());
}

#[test]
fn frame_type_labels() {
    use bitvue_vp9::{FrameHeader, FrameType};
    let h = |f: &dyn Fn(&mut FrameHeader)| {
        let mut h = FrameHeader::default();
        f(&mut h);
        h
    };
    assert_eq!(frame_type_label(None), "?");
    assert_eq!(frame_type_label(Some(&h(&|_| {}))), "I");
    let inter = h(&|h| h.frame_type = FrameType::Inter);
    assert_eq!(frame_type_label(Some(&inter)), "P");
    let io = h(&|h| {
        h.frame_type = FrameType::Inter;
        h.intra_only = true
    });
    assert_eq!(frame_type_label(Some(&io)), "IO");
    // show_existing_frame wins over whatever frame_type the header holds.
    let se = h(&|h| {
        h.show_existing_frame = true;
        h.frame_type = FrameType::Key
    });
    assert_eq!(frame_type_label(Some(&se)), "SE");
}

/// The adapter by fourcc: VP9 IVF clips to the VP9 adapter, AV1 ones to the AV1 adapter, VP8
/// refused with a message, any other fourcc read as AV1 as before.
#[test]
fn ivf_fourcc_picks_the_adapter() {
    let dir = format!("{}/test_data", root());
    let (mut av1, mut vp9) = (0, 0);
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().and_then(|e| e.to_str()) != Some("ivf") {
            continue;
        }
        let data = std::fs::read(&path).unwrap();
        let want = match &data[8..12] {
            b"AV01" => {
                av1 += 1;
                CodecAdapter::IvfAv1
            }
            b"VP90" => {
                vp9 += 1;
                CodecAdapter::IvfVp9
            }
            other => panic!("{}: fourcc {other:?}", path.display()),
        };
        assert_eq!(CodecAdapter::detect(&data), Ok(want), "{}", path.display());
    }
    assert!(av1 >= 50 && vp9 == 4, "{av1} AV1, {vp9} VP9 clips");

    let mut data = clip("vp9_test.ivf");
    data[8..12].copy_from_slice(b"VP9 ");
    assert_eq!(CodecAdapter::detect(&data), Ok(CodecAdapter::IvfVp9));
    data[8..12].copy_from_slice(b"VP80");
    let message = CodecAdapter::detect(&data).unwrap_err();
    assert!(message.starts_with("VP8 in IVF"), "{message}");
    data[8..12].copy_from_slice(b"XVID");
    assert_eq!(CodecAdapter::detect(&data), Ok(CodecAdapter::IvfAv1));
    // Too short for a fourcc: the AV1 path reports the short header, as before.
    assert_eq!(CodecAdapter::detect(b"DKIF"), Ok(CodecAdapter::IvfAv1));
}

/// An IVF file of `packets` with fourcc VP90.
fn ivf(packets: &[Vec<u8>]) -> Vec<u8> {
    let mut out = b"DKIF".to_vec();
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    out.extend_from_slice(b"VP90");
    out.extend_from_slice(&64u16.to_le_bytes());
    out.extend_from_slice(&64u16.to_le_bytes());
    out.extend_from_slice(&30u32.to_le_bytes());
    out.extend_from_slice(&1u32.to_le_bytes());
    out.extend_from_slice(&(packets.len() as u32).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    for (i, p) in packets.iter().enumerate() {
        out.extend_from_slice(&(p.len() as u32).to_le_bytes());
        out.extend_from_slice(&(i as u64 * 10).to_le_bytes());
        out.extend_from_slice(p);
    }
    out
}

/// The payloads of the IVF packets of `data`.
fn packets(data: &[u8]) -> Vec<Vec<u8>> {
    let walk = read_stream(data, &AtomicBool::new(false)).unwrap().unwrap();
    walk.packets
        .iter()
        .map(|p| data[p.offset + 12..p.offset + 12 + p.size].to_vec())
        .collect()
}

/// A superframe index whose sizes FFmpeg rejects: the packet is one frame that is not read,
/// reported; the frames after it are still read but their references and the stream's display
/// order are not known.
#[test]
fn a_superframe_index_ffmpeg_rejects_is_one_unread_frame() {
    let mut p = packets(&clip("vp9_test.ivf"));
    p.truncate(4);
    // Packet 1 gets an index naming a 0-byte frame.
    p[1].extend_from_slice(&[0xC1, 0, 5, 0xC1]);
    let got = indexed(&ivf(&p));
    let types: Vec<_> = got
        .units
        .iter()
        .map(|u| u.frame_type.as_deref().unwrap())
        .collect();
    assert_eq!(types, ["I", "?", "P", "P"]);
    assert!(got
        .units
        .iter()
        .all(|u| u.display_order.is_none() && u.pts.is_none()));
    let m = messages(&got.diagnostics);
    assert!(
        m.iter()
            .any(|(s, f, t)| *s == Severity::Warn && *f == Some(1) && t.contains("is 0")),
        "{m:?}"
    );
    assert!(m
        .iter()
        .any(|(_, f, t)| *f == Some(1) && t.contains("Whether this frame is shown")));
    // Frame 2 references slot 0, which the unread frame 1 may have refreshed.
    assert_eq!(got.units[2].ref_frames, None);
    assert!(m
        .iter()
        .any(|(_, f, t)| *f == Some(2) && t.contains("Reference slot 0")));
}

/// A frame header that does not parse: the frame is listed with type "?", reported.
#[test]
fn a_damaged_frame_header_is_listed_and_reported() {
    let mut p = packets(&clip("vp9_test.ivf"));
    p.truncate(3);
    p[1][0] = 0x00; // frame_marker 0
    let got = indexed(&ivf(&p));
    assert_eq!(got.units.len(), 3);
    assert_eq!(got.units[1].frame_type.as_deref(), Some("?"));
    assert_eq!(got.units[1].picture_type, None);
    assert_eq!(got.units[1].qp_avg, None);
    let m = messages(&got.diagnostics);
    assert!(
        m.iter()
            .any(|(_, f, t)| *f == Some(1) && t.contains("does not parse") && t.contains("marker")),
        "{m:?}"
    );
}

/// Bytes between the last frame of a superframe and its index: reported, kept in the last
/// frame's unit.
#[test]
fn bytes_before_a_superframe_index_are_reported() {
    let mut p = packets(&clip("vp9_test.ivf"));
    p.truncate(2);
    let (a, b) = (p[0].clone(), p[1].clone());
    let mut sf = [a.clone(), b.clone(), vec![0xEE; 3]].concat();
    sf.push(0xD1); // 3-byte sizes, 2 frames
    for s in [a.len(), b.len()] {
        sf.extend_from_slice(&(s as u32).to_le_bytes()[..3]);
    }
    sf.push(0xD1);
    let data = ivf(&[sf]);
    let got = indexed(&data);
    assert_eq!(got.units.len(), 2);
    assert_eq!(
        got.units[1].offset + got.units[1].size as u64,
        data.len() as u64
    );
    let m = messages(&got.diagnostics);
    assert!(
        m.iter()
            .any(|(_, f, t)| *f == Some(1) && t.starts_with("3 bytes between")),
        "{m:?}"
    );
    // Both shown, one packet: one timestamp.
    assert_eq!(got.units[0].pts, Some(0));
    assert_eq!(got.units[1].pts, Some(0));
}

/// A stream that starts with an inter frame: its slots were never refreshed, so its references
/// are unknown and reported, not guessed.
#[test]
fn references_to_slots_no_frame_refreshed_are_unknown() {
    let p = packets(&clip("vp9_test.ivf"));
    let got = indexed(&ivf(&p[1..4]));
    assert_eq!(got.units[0].ref_frames, None);
    assert_eq!(got.units[0].frame_type.as_deref(), Some("P"));
    let m = messages(&got.diagnostics);
    assert!(
        m.iter()
            .any(|(_, f, t)| *f == Some(0) && t.contains("Reference slot")),
        "{m:?}"
    );
}

/// A packet cut short: the packets before it are indexed, the cut reported; nothing at all is
/// an error.
#[test]
fn a_cut_stream_and_an_empty_one() {
    let data = clip("vp9_test.ivf");
    let cut = &data[..6000];
    let got = indexed(cut);
    assert!(!got.units.is_empty());
    let m = messages(&got.diagnostics);
    assert!(
        m.iter()
            .any(|(s, f, _)| *s == Severity::Warn && f.is_none()),
        "{m:?}"
    );
    let message = index(&data[..32], StreamId::A, &AtomicBool::new(false))
        .err()
        .unwrap();
    assert!(message.starts_with("No VP9 frame"), "{message}");
    let message = index(&data[..40], StreamId::A, &AtomicBool::new(false))
        .err()
        .unwrap();
    assert!(message.starts_with("No VP9 frame"), "{message}");
    // An empty packet: one unread frame.
    let got = indexed(&ivf(&[Vec::new()]));
    assert_eq!(got.units[0].frame_type.as_deref(), Some("?"));
}

/// Through `Core`: indexing, the syntax tree of a frame (with its provenance), and no timeline.
#[test]
fn index_stream_and_syntax_through_core() {
    use std::io::Write;
    let core = bitvue_engine::Core::new();
    let mut file = tempfile::NamedTempFile::new().unwrap();
    file.write_all(&clip("vp9_test.ivf")).unwrap();
    core.handle_command(bitvue_engine::Command::OpenFile {
        stream: StreamId::A,
        path: file.path().to_path_buf(),
    });
    let events = crate::index_stream(&core, StreamId::A);
    assert!(messages(&events).is_empty());
    let model = crate::get_frame_syntax(&core, StreamId::A, 1).unwrap();
    let root = &model.nodes[&model.root_id];
    let names: Vec<&str> = root
        .children
        .iter()
        .map(|id| model.nodes[id].field_name.as_str())
        .collect();
    assert_eq!(
        names,
        [
            "decode_provenance",
            "ivf_frame_header",
            "uncompressed_header",
            "derived",
            "compressed_header",
            "tile_data"
        ]
    );
    let provenance = &model.nodes[&root.children[0]];
    assert_eq!(provenance.value.as_deref(), Some("scaffold"));
    let compressed = &model.nodes[&root.children[4]];
    assert!(compressed.value.as_deref().unwrap().ends_with("not parsed"));
    assert!(crate::get_timeline(&core, StreamId::A)
        .unwrap_err()
        .contains("VP9"));
    assert!(crate::get_frame_syntax(&core, StreamId::A, 30)
        .unwrap_err()
        .contains("No unit"));
}

/// `coded_frame_spans`: the frame's own bytes for VP9 (inside the packet for a superframe's
/// later frames), the packet after its IVF frame header for AV1, the unit for Annex B; an error
/// for a stream that is not indexed.
#[test]
fn coded_frame_spans_per_adapter() {
    use std::io::Write;
    let open = |bytes: &[u8]| {
        let core = bitvue_engine::Core::new();
        let mut file = tempfile::NamedTempFile::new().unwrap();
        file.write_all(bytes).unwrap();
        core.handle_command(bitvue_engine::Command::OpenFile {
            stream: StreamId::A,
            path: file.path().to_path_buf(),
        });
        (core, file)
    };
    let units = |core: &bitvue_engine::Core| -> Vec<(u64, usize)> {
        let s = core.get_stream(StreamId::A);
        let s = s.read();
        s.units
            .as_ref()
            .unwrap()
            .units
            .iter()
            .map(|u| (u.offset, u.size))
            .collect()
    };

    let (core, _f) = open(&synthetic("synth_p0_features"));
    assert!(crate::coded_frame_spans(&core, StreamId::A).is_err());
    crate::index_stream(&core, StreamId::A);
    let walk = read_stream(&synthetic("synth_p0_features"), &AtomicBool::new(false))
        .unwrap()
        .unwrap();
    let want: Vec<(u64, usize)> = walk
        .frames
        .iter()
        .map(|f| (f.offset as u64, f.size))
        .collect();
    let got = crate::coded_frame_spans(&core, StreamId::A).unwrap();
    assert_eq!(got, want);
    let sizes: Vec<usize> = got.iter().map(|s| s.1).collect();
    assert_eq!(sizes, [51, 23, 32, 23, 1, 18, 1, 17, 1, 1]);
    // The 2nd frame of the 6th packet starts where the 1st ends, inside the packet.
    assert_eq!(got[6].0, got[5].0 + 18);

    for name in ["av1_test.ivf", "vp9_test.ivf"] {
        let (core, _f) = open(&clip(name));
        crate::index_stream(&core, StreamId::A);
        let want: Vec<(u64, usize)> = units(&core)
            .iter()
            .map(|&(o, s)| (o + 12, s - 12))
            .collect();
        assert_eq!(
            crate::coded_frame_spans(&core, StreamId::A).unwrap(),
            want,
            "{name}"
        );
    }
    let (core, _f) = open(&clip("avc_jm_cabac_444_8x8_qp6_48x32.h264"));
    crate::index_stream(&core, StreamId::A);
    assert_eq!(
        crate::coded_frame_spans(&core, StreamId::A).unwrap(),
        units(&core)
    );
}
