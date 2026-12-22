//! The H.264 Annex B adapter over the test_data clips: frame counts and display order against
//! FFmpeg, access-unit coverage of the file, field pairs, and the diagnostics for damaged input.

use crate::annexb_avc::index;
use bitvue_engine::event::Severity;
use bitvue_engine::{Event, StreamId, UnitNode};
use std::sync::atomic::AtomicBool;

fn clip(name: &str) -> Vec<u8> {
    std::fs::read(format!(
        "{}/../../test_data/{name}",
        env!("CARGO_MANIFEST_DIR")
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

/// Frames of every H.264 clip of test_data: `ffprobe -count_frames -show_entries
/// stream=nb_read_frames` (FFmpeg pairs the fields of the three `*_field_*` clips into frames, as
/// the index does), except the arbitrary-slice-order clip, which FFmpeg splits at every
/// first_mb_in_slice 0 slice into 16; it holds the 8 pictures of the ordered clip
/// (test_data/README.md). `bitvue-cli`'s `decode_cli_regressions.rs` lists pictures instead
/// (fields counted one by one, #1140).
const FRAMES: [(&str, usize); 44] = [
    ("avc_jm_cabac_444_8x8_qp6_48x32.h264", 2),
    ("avc_jm_cabac_444_field_qp10_48x32.h264", 3),
    ("avc_jm_cabac_i16_444_field_qp18_48x32.h264", 3),
    ("avc_jm_cabac_i16_444_qp18_48x32.h264", 3),
    ("avc_jm_cabac_idc1_field_48x32.h264", 6),
    ("avc_jm_cabac_idc2_ipcm_48x32.h264", 3),
    ("avc_test.h264", 30),
    ("avc_x264_33x17_444.h264", 3),
    ("avc_x264_34x18_420_10bit.h264", 3),
    ("avc_x264_34x18_422.h264", 3),
    ("avc_x264_baseline_aso_64x64.h264", 8),
    ("avc_x264_baseline_slices4_64x64.h264", 8),
    ("avc_x264_cabac_400_48x32.h264", 6),
    ("avc_x264_cabac_422_48x32.h264", 6),
    ("avc_x264_cabac_444_48x32.h264", 6),
    ("avc_x264_cabac_8x8dct_96x64.h264", 12),
    ("avc_x264_cabac_intra_64x48.h264", 3),
    ("avc_x264_cabac_lossless_10bit_48x32.h264", 3),
    ("avc_x264_cabac_mvjump_48x32.h264", 4),
    ("avc_x264_cabac_pb_refs3_96x64.h264", 12),
    ("avc_x264_cabac_qp1_10bit_48x32.h264", 3),
    ("avc_x264_cabac_qp1_48x32.h264", 4),
    ("avc_x264_cabac_slices3_cip_qp44_96x64.h264", 12),
    ("avc_x264_cavlc_400_48x32.h264", 6),
    ("avc_x264_cavlc_400_noise_intra_qp32_96x64.h264", 4),
    ("avc_x264_cavlc_400_noise_p_qp24_96x64.h264", 4),
    ("avc_x264_cavlc_422_48x32.h264", 6),
    ("avc_x264_cavlc_422_noise_qp26_64x48.h264", 4),
    ("avc_x264_cavlc_422_noise_qp36_64x48.h264", 4),
    ("avc_x264_cavlc_444_48x32.h264", 6),
    ("avc_x264_cavlc_8x8dct_96x64.h264", 12),
    ("avc_x264_cavlc_desat_intra_qp44_96x64.h264", 4),
    ("avc_x264_cavlc_gray_intra_qp36_96x64.h264", 4),
    ("avc_x264_cavlc_gray_pb_qp44_96x64.h264", 4),
    ("avc_x264_cavlc_intra_64x48.h264", 3),
    ("avc_x264_cavlc_lossless_10bit_48x32.h264", 3),
    ("avc_x264_cavlc_pb_refs3_96x64.h264", 12),
    ("avc_x264_cavlc_qp1_10bit_48x32.h264", 3),
    ("avc_x264_cavlc_qp1_48x32.h264", 4),
    ("avc_x264_cavlc_slices3_cip_qp44_96x64.h264", 12),
    ("avc_x264_mmco5_poc0_64x32.h264", 30),
    ("avc_x264_mmco5_poc2_64x32.h264", 15),
    ("avc_x264_slices4_mbaff_64x128.h264", 12),
    ("sample_h264.264", 60),
];

/// Every H.264 clip lists FFmpeg's frame count, its frames cover the file from the first NAL unit
/// to the end without a gap or an overlap, and its display order is a permutation.
#[test]
fn every_clip_lists_ffmpegs_frames_covering_the_file() {
    let dir = format!("{}/../../test_data", env!("CARGO_MANIFEST_DIR"));
    let mut seen = 0;
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
        if !matches!(ext, "h264" | "264") {
            continue;
        }
        let name = path.file_name().unwrap().to_str().unwrap().to_string();
        let want = FRAMES
            .iter()
            .find(|(clip, _)| *clip == name)
            .unwrap_or_else(|| panic!("{name}: no frame count recorded"))
            .1;
        let data = std::fs::read(&path).unwrap();
        let stream = indexed(&data);
        assert_eq!(stream.units.len(), want, "{name}");
        assert_eq!(stream.container.codec, "avc");

        let mut end = stream.units[0].offset;
        let mut order: Vec<usize> = Vec::new();
        for (i, unit) in stream.units.iter().enumerate() {
            assert_eq!(unit.frame_index, Some(i), "{name}");
            assert_eq!(unit.offset, end, "{name} frame {i}");
            end = unit.offset + unit.size as u64;
            order.push(unit.display_order.expect("every clip has POCs"));
            // a frame of fields covers exactly its fields
            if !unit.children.is_empty() {
                assert_eq!(unit.children[0].offset, unit.offset);
                let last = unit.children.last().unwrap();
                assert_eq!(last.offset + last.size as u64, end);
            }
        }
        assert_eq!(end, data.len() as u64, "{name}");
        order.sort_unstable();
        assert_eq!(order, (0..want).collect::<Vec<_>>(), "{name}");
        // No diagnostics on any of these clean clips.
        assert_eq!(messages(&stream.diagnostics), vec![], "{name}");
        seen += 1;
    }
    assert_eq!(seen, FRAMES.len());
}

/// Frame offsets in display order: `ffprobe -show_entries frame=pkt_pos` (frames come out in
/// output order, `pkt_pos` is where FFmpeg's packet, the access unit, starts).
#[test]
fn display_order_matches_ffmpegs_output_order() {
    let cases: [(&str, &[u64]); 8] = [
        (
            "avc_test.h264",
            &[
                0, 4286, 4182, 4332, 3573, 4843, 4750, 4905, 4371, 5431, 5358, 5449, 4964, 5931,
                5856, 5975, 5467, 6517, 6440, 6553, 6031, 7014, 6936, 7046, 6579, 7399, 7345, 7434,
                7077, 7461,
            ],
        ),
        (
            "avc_x264_cavlc_pb_refs3_96x64.h264",
            &[
                0, 3081, 3494, 2178, 4524, 4914, 3774, 5864, 6425, 5332, 7161, 6800,
            ],
        ),
        (
            "avc_x264_cabac_8x8dct_96x64.h264",
            &[
                0, 3127, 3613, 2166, 4706, 5244, 4055, 6235, 6898, 5709, 7749, 7329,
            ],
        ),
        (
            "avc_jm_cabac_idc1_field_48x32.h264",
            &[0, 1066, 740, 1331, 1092, 1357],
        ),
        ("avc_jm_cabac_444_field_qp10_48x32.h264", &[0, 6483, 3417]),
        (
            "avc_jm_cabac_i16_444_field_qp18_48x32.h264",
            &[0, 5362, 2549],
        ),
        (
            "avc_x264_slices4_mbaff_64x128.h264",
            &[
                0, 2474, 3523, 3311, 3679, 2811, 4504, 4282, 4670, 3841, 5086, 4831,
            ],
        ),
        (
            "avc_x264_mmco5_poc2_64x32.h264",
            &[
                0, 1481, 1501, 1528, 1558, 1622, 1692, 1721, 1750, 1794, 1825, 1854, 1883, 1921,
                1965,
            ],
        ),
    ];
    for (name, want) in cases {
        let stream = indexed(&clip(name));
        let mut by_display: Vec<&UnitNode> = stream.units.iter().collect();
        by_display.sort_by_key(|u| u.display_order.unwrap());
        let got: Vec<u64> = by_display.iter().map(|u| u.offset).collect();
        assert_eq!(got, want, "{name}");
    }
}

/// A field pair is one frame whose two FIELD children have opposite parity and the frame's POC is
/// the smaller of theirs; the frame type is the first field's.
#[test]
fn field_pairs_are_one_frame_with_both_fields() {
    let stream = indexed(&clip("avc_jm_cabac_idc1_field_48x32.h264"));
    for unit in &stream.units {
        assert_eq!(unit.children.len(), 2, "{}", unit.display_name);
        let [top, bottom] = [&unit.children[0], &unit.children[1]];
        assert_eq!(&*top.unit_type, "TOP_FIELD");
        assert_eq!(&*bottom.unit_type, "BOTTOM_FIELD");
        assert!(
            top.display_name.starts_with("Top field"),
            "{}",
            top.display_name
        );
        assert!(
            bottom.display_name.starts_with("Bottom field"),
            "{}",
            bottom.display_name
        );
        assert_eq!(top.offset + top.size as u64, bottom.offset);
        assert_eq!(unit.poc, top.poc.min(bottom.poc));
        assert_eq!(unit.frame_type, top.frame_type);
        assert!(unit.display_name.ends_with("bytes, field pair)"));
        assert_eq!(top.frame_index, None);
    }
    // The first frame: an IDR top field and a P bottom field.
    let first = &stream.units[0];
    assert_eq!(first.frame_type.as_deref(), Some("IDR"));
    assert_eq!(first.children[1].frame_type.as_deref(), Some("P"));

    // MBAFF and progressive frames have no field children.
    for name in ["avc_x264_slices4_mbaff_64x128.h264", "avc_test.h264"] {
        assert!(indexed(&clip(name))
            .units
            .iter()
            .all(|u| u.children.is_empty()));
    }
}

/// Frame types and POCs of the CAVLC B-frame clip: an IDR picture, then P and B pictures with
/// the POCs x264 coded (2 per frame).
#[test]
fn frame_types_and_pocs_come_from_the_slice_headers() {
    let stream = indexed(&clip("avc_x264_cavlc_pb_refs3_96x64.h264"));
    let types: Vec<&str> = stream
        .units
        .iter()
        .map(|u| u.frame_type.as_deref().unwrap())
        .collect();
    assert_eq!(
        types,
        ["IDR", "P", "B", "B", "P", "B", "B", "P", "B", "B", "P", "B"]
    );
    let pocs: Vec<i32> = stream.units.iter().map(|u| u.poc.unwrap()).collect();
    assert_eq!(pocs, [0, 6, 2, 4, 12, 8, 10, 18, 14, 16, 22, 20]);
    // An intra frame references nothing; an inter frame's references are not worked out.
    assert_eq!(stream.units[0].ref_frames, Some(Vec::new()));
    assert!(stream.units[1..].iter().all(|u| u.ref_frames.is_none()));
    assert_eq!(stream.container.width, Some(96));
    assert_eq!(stream.container.height, Some(64));
    assert_eq!(stream.container.bit_depth, Some(8));
    assert!(stream
        .units
        .iter()
        .all(|u| u.pts.is_none() && u.qp_avg.is_none()));
}

/// The arbitrary-slice-order clip: the picture's slices stay one frame wherever slice 0 is.
#[test]
fn arbitrary_slice_order_keeps_each_picture_one_frame() {
    let ordered = indexed(&clip("avc_x264_baseline_slices4_64x64.h264"));
    let aso = indexed(&clip("avc_x264_baseline_aso_64x64.h264"));
    let shape = |s: &crate::adapter::IndexedStream| -> Vec<(u64, usize, Option<i32>)> {
        s.units.iter().map(|u| (u.offset, u.size, u.poc)).collect()
    };
    assert_eq!(shape(&ordered), shape(&aso));
}

/// Damaged input is reported, not dropped: a slice header that does not parse, a picture with
/// none that parses, junk before the first start code and NAL unit types that are not read.
#[test]
fn damaged_units_are_reported_and_still_listed() {
    let data = clip("avc_x264_cavlc_pb_refs3_96x64.h264");
    let clean = indexed(&data);

    // Junk before the first start code, and a reserved NAL unit type (17) appended.
    let mut junk = b"junk".to_vec();
    junk.extend_from_slice(&data);
    junk.extend_from_slice(&[0, 0, 1, 0x11, 0x80]);
    let stream = indexed(&junk);
    assert_eq!(stream.units.len(), clean.units.len());
    let found = messages(&stream.diagnostics);
    assert!(found.iter().any(|(s, f, m)| *s == Severity::Warn
        && f.is_none()
        && m.starts_with("4 bytes before the first start code")));
    assert!(found
        .iter()
        .any(|(_, _, m)| m.starts_with("1 NAL unit(s) of type 17 (reserved")));
    // The trailing unit belongs to the last access unit: still covered.
    let last = stream.units.last().unwrap();
    assert_eq!(last.offset + last.size as u64, junk.len() as u64);

    // Every PPS removed: no slice header parses; each picture is still a frame, typed "?", with
    // its diagnostic, and no display order is made up.
    let nals = bitvue_avc::parse_nal_units(&data).unwrap();
    let mut no_pps = Vec::new();
    for nal in &nals {
        if nal.nal_type() != bitvue_avc::NalUnitType::Pps {
            no_pps.extend_from_slice(&data[nal.offset..nal.offset + nal.size]);
        }
    }
    let stream = indexed(&no_pps);
    assert!(!stream.units.is_empty());
    assert!(stream
        .units
        .iter()
        .all(|u| u.frame_type.as_deref() == Some("?")
            && u.poc.is_none()
            && u.display_order.is_none()));
    let found = messages(&stream.diagnostics);
    assert!(found.iter().all(|(s, f, m)| *s == Severity::Warn
        && f.is_some()
        && m.starts_with("No slice header of this picture parsed")));
    assert_eq!(found.len(), stream.units.len());
}

/// An input without a NAL unit, and one whose NAL unit header has forbidden_zero_bit set, are
/// errors, not an empty index.
#[test]
fn unreadable_byte_streams_are_errors() {
    let message = index(b"\0\0\0", StreamId::A, &AtomicBool::new(false))
        .err()
        .unwrap();
    assert_eq!(message, "No NAL unit found in the H.264 byte stream");
    let message = index(&[0, 0, 1, 0xE7, 0], StreamId::A, &AtomicBool::new(false))
        .err()
        .unwrap();
    assert!(
        message.starts_with("Failed to parse the H.264 byte stream"),
        "{message}"
    );
}

/// A cancelled run returns nothing.
#[test]
fn cancelled_indexing_returns_nothing() {
    let flag = AtomicBool::new(true);
    assert!(index(&clip("avc_test.h264"), StreamId::A, &flag)
        .unwrap()
        .is_none());
}

// ── Through `Core`: the frame list, the per-frame input and the syntax tree ──────────────────

fn open_clip(name: &str) -> bitvue_engine::Core {
    let core = bitvue_engine::Core::new();
    core.handle_command(bitvue_engine::Command::OpenFile {
        stream: StreamId::A,
        path: format!("{}/../../test_data/{name}", env!("CARGO_MANIFEST_DIR")).into(),
    });
    crate::index_stream(&core, StreamId::A);
    core
}

/// Children of `id` with their names.
fn children<'m>(
    model: &'m bitvue_engine::SyntaxModel,
    id: &str,
) -> Vec<&'m bitvue_engine::SyntaxNode> {
    model.nodes[id]
        .children
        .iter()
        .map(|c| &model.nodes[c])
        .collect()
}

fn named<'m>(
    model: &'m bitvue_engine::SyntaxModel,
    id: &str,
    name: &str,
) -> Vec<&'m bitvue_engine::SyntaxNode> {
    children(model, id)
        .into_iter()
        .filter(|n| n.field_name == name)
        .collect()
}

/// An all-CABAC IDR frame: NAL units with exact header fields, the slice header ending where
/// slice_data starts, every macroblock of the picture listed, verified.
#[test]
fn syntax_tree_of_a_verified_frame_lists_every_macroblock() {
    let core = open_clip("avc_test.h264");
    let model = crate::get_frame_syntax(&core, StreamId::A, 0).unwrap();
    let root = &model.nodes[&model.root_id];
    assert_eq!(root.field_name, "Frame 0");
    assert_eq!(
        named(&model, &model.root_id, "decode_provenance")[0]
            .value
            .as_deref(),
        Some("verified")
    );
    let nals = children(&model, &model.root_id)
        .into_iter()
        .filter(|n| n.field_name.starts_with("nal_unit["))
        .collect::<Vec<_>>();
    // SPS, PPS, SEI, then the IDR slice(s)
    let types: Vec<&str> = nals.iter().map(|n| n.value.as_deref().unwrap()).collect();
    assert!(types[0].starts_with("SPS"), "{types:?}");
    let mut macroblocks = 0;
    for nal in &nals {
        let header = &named(&model, &nal.node_id, "nal_unit_header")[0];
        assert_eq!(header.bit_range.size_bits(), 8);
        let fields = children(&model, &header.node_id);
        let sizes: Vec<u64> = fields.iter().map(|f| f.bit_range.size_bits()).collect();
        assert_eq!(sizes, [1, 2, 5]);
        if let Some(slice_header) = named(&model, &nal.node_id, "slice_header").first() {
            let data = &named(&model, &nal.node_id, "slice_data")[0];
            assert_eq!(slice_header.bit_range.end_bit, data.bit_range.start_bit);
            assert!(slice_header.bit_range.size_bits() > 8);
            assert_eq!(data.bit_range.end_bit, nal.bit_range.end_bit);
            // header fields carry values but no range of their own
            let first_mb = &named(&model, &slice_header.node_id, "first_mb_in_slice")[0];
            assert_eq!(first_mb.bit_range.size_bits(), 0);
            let mbs = children(&model, &data.node_id);
            assert!(mbs.iter().all(|m| m.field_name.starts_with("macroblock[")));
            macroblocks += mbs.len();
        }
    }
    assert_eq!(macroblocks, 300, "320x240: 20x15 macroblocks");
    // the tree is reachable: every node but the root has its parent
    assert!(model
        .nodes
        .values()
        .all(|n| n.node_id == model.root_id || n.parent.is_some()));
}

/// An MBAFF frame is not walked: scaffold, its slices say why, and no macroblock is listed.
#[test]
fn syntax_tree_of_an_mbaff_frame_lists_no_macroblocks() {
    let core = open_clip("avc_x264_slices4_mbaff_64x128.h264");
    let model = crate::get_frame_syntax(&core, StreamId::A, 0).unwrap();
    assert_eq!(
        named(&model, &model.root_id, "decode_provenance")[0]
            .value
            .as_deref(),
        Some("scaffold")
    );
    assert!(model
        .nodes
        .values()
        .all(|n| !n.field_name.starts_with("macroblock") && n.field_name != "slice_data"));
    let refused: Vec<_> = model
        .nodes
        .values()
        .filter(|n| n.field_name == "slice_layer_rbsp")
        .collect();
    assert_eq!(refused.len(), 4, "four slices");
    assert!(refused
        .iter()
        .all(|n| n.value.as_deref().unwrap().contains("MBAFF")));
}

/// A field pair's tree has both fields, each with its own provenance and access unit.
#[test]
fn syntax_tree_of_a_field_pair_has_both_fields() {
    let core = open_clip("avc_jm_cabac_idc1_field_48x32.h264");
    let input = crate::avc_frame_pictures(&core, StreamId::A, 1).unwrap();
    assert_eq!(input.pictures.len(), 2);
    assert_eq!(input.pictures[0].field, Some(false));
    assert_eq!(input.pictures[1].field, Some(true));
    // The SPS / PPS of frame 0 are in effect for frame 1
    assert!(!input.pictures[0].parameter_sets.is_empty());

    let model = crate::get_frame_syntax(&core, StreamId::A, 1).unwrap();
    let fields: Vec<&str> = children(&model, &model.root_id)
        .iter()
        .map(|n| n.field_name.as_str())
        .collect();
    assert_eq!(fields, ["top_field", "bottom_field"]);
    for field in children(&model, &model.root_id) {
        assert_eq!(
            named(&model, &field.node_id, "decode_provenance")[0]
                .value
                .as_deref(),
            Some("verified")
        );
    }
}

/// The per-frame input is only for an indexed H.264 stream.
#[test]
fn frame_pictures_refuse_other_streams_and_frames() {
    let core = open_clip("av1_test.ivf");
    assert_eq!(
        crate::avc_frame_pictures(&core, StreamId::A, 0).unwrap_err(),
        "Not an indexed H.264 stream"
    );
    let core = open_clip("avc_test.h264");
    assert!(crate::avc_frame_pictures(&core, StreamId::A, 30)
        .unwrap_err()
        .starts_with("No unit found"));
}

/// A picture with no SPS in effect (every SPS NAL unit removed): nothing of it can be read, so
/// its tree says `scaffold` and lists no slice data or macroblock -- never `verified` by default.
#[test]
fn syntax_tree_of_a_picture_without_an_sps_is_scaffold() {
    let data = clip("avc_test.h264");
    let nals = bitvue_avc::parse_nal_units(&data).unwrap();
    let mut no_sps = Vec::new();
    for nal in &nals {
        if nal.nal_type() != bitvue_avc::NalUnitType::Sps {
            no_sps.extend_from_slice(&data[nal.offset..nal.offset + nal.size]);
        }
    }
    let file = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(file.path(), &no_sps).unwrap();
    let core = bitvue_engine::Core::new();
    core.handle_command(bitvue_engine::Command::OpenFile {
        stream: StreamId::A,
        path: file.path().to_path_buf(),
    });
    crate::index_stream(&core, StreamId::A);

    for frame_index in [0, 1] {
        let input = crate::avc_frame_pictures(&core, StreamId::A, frame_index).unwrap();
        assert!(input.pictures.iter().all(|p| p.sps().is_none()));
        let model = crate::get_frame_syntax(&core, StreamId::A, frame_index).unwrap();
        let provenances: Vec<&str> = model
            .nodes
            .values()
            .filter(|n| n.field_name == "decode_provenance")
            .map(|n| n.value.as_deref().unwrap())
            .collect();
        assert_eq!(provenances, ["scaffold"], "frame {frame_index}");
        assert!(model
            .nodes
            .values()
            .all(|n| !n.field_name.starts_with("macroblock") && n.field_name != "slice_data"));
    }
}
