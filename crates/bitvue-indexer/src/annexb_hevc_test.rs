//! The H.265 Annex B adapter over the test_data clips: frame counts and display order against
//! FFmpeg, access-unit coverage of the file, picture types and POCs, layers above 0, and the
//! diagnostics for damaged input and missing parameter sets.

use crate::annexb_hevc::index;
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

/// The NAL units of `data` (start code offset, first byte, end), keeping those `keep` accepts,
/// joined back into a byte stream.
fn filtered(data: &[u8], keep: impl Fn(u8, &[u8]) -> bool) -> Vec<u8> {
    let mut out = Vec::new();
    for r in bitvue_engine::annex_b::find_nal_ranges(data) {
        let unit = &data[r.start..r.end];
        if keep((unit[0] >> 1) & 0x3F, unit) {
            out.extend_from_slice(&[0, 0, 0, 1]);
            out.extend_from_slice(unit);
        }
    }
    out
}

/// Pictures of every H.265 clip of test_data: `ffprobe -count_frames -show_entries
/// stream=nb_read_frames`, except the two synthetic header clips, whose third picture FFmpeg
/// does not decode (SCC not implemented, duplicate POC), and the two 16-bit
/// `hevc_hm_444_16bit_*` clips, which FFmpeg does not decode at all: there it is the number of
/// first_slice_segment_in_pic_flag 1 segments (FFmpeg's parser makes as many packets,
/// `-show_entries packet=size`). The same counts as `bitvue-cli`'s `decode_cli_regressions.rs`.
const FRAMES: [(&str, usize); 31] = [
    ("hevc_hm_422_10bit_pcm_64x32.hevc", 2),
    ("hevc_hm_444_16bit_extprec_64x32.hevc", 2),
    ("hevc_hm_444_16bit_tiles_wpp_512x64.hevc", 1),
    ("hevc_hm_444_lossless_rdpcm_64x64.hevc", 3),
    ("hevc_hm_444_rext_64x64.hevc", 3),
    ("hevc_hm_444_rext_p_ctu64_64x64.hevc", 4),
    ("hevc_hm_dep_slices_wpp_128x64.hevc", 4),
    ("hevc_hm_tiles_pcm_512x128.hevc", 3),
    ("hevc_synthetic_pps_multilayer.hevc", 3),
    ("hevc_synthetic_scc_headers.hevc", 3),
    ("hevc_test.hevc", 30),
    ("hevc_x265_12bit_qp1_48x32.hevc", 3),
    ("hevc_x265_400_64x64.hevc", 4),
    ("hevc_x265_444_cu32_tu4_64x64.hevc", 3),
    ("hevc_x265_amp_tskip_dqp_96x64.hevc", 8),
    ("hevc_x265_cra_poc100_64x32.hevc", 104),
    ("hevc_x265_cra_rasl_64x32.hevc", 9),
    ("hevc_x265_hrd_vui_64x64.hevc", 3),
    ("hevc_x265_main10_wpp_cu_lossless_64x64.hevc", 4),
    ("hevc_x265_radl_64x32.hevc", 7),
    ("hevc_x265_scaling_list_64x64.hevc", 3),
    ("hevc_x265_skip_corner_lossless_64x64.hevc", 8),
    ("hevc_x265_skip_wpp_sao_64x64.hevc", 8),
    ("hevc_x265_slices_64x64.hevc", 8),
    ("hevc_x265_sps_ext_64x64.hevc", 3),
    ("hevc_x265_sps_rps_64x64.hevc", 8),
    ("hevc_x265_sps_rps_interpred_64x64.hevc", 8),
    ("hevc_x265_vps_hrd_64x64.hevc", 3),
    ("hevc_x265_weighted_pred_400_64x64.hevc", 12),
    ("hevc_x265_weighted_pred_64x64.hevc", 12),
    ("sample_hevc.265", 60),
];

/// Every H.265 clip lists FFmpeg's picture count, its frames cover the file from the first NAL
/// unit to the end without a gap or an overlap, its display order is a permutation, and it has
/// no diagnostic.
#[test]
fn every_clip_lists_ffmpegs_pictures_covering_the_file() {
    let dir = format!("{}/../../test_data", env!("CARGO_MANIFEST_DIR"));
    let mut seen = 0;
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
        if !matches!(ext, "hevc" | "265") {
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
        assert_eq!(stream.container.codec, "hevc");

        let mut end = 0;
        let mut order: Vec<usize> = Vec::new();
        for (i, unit) in stream.units.iter().enumerate() {
            assert_eq!(unit.frame_index, Some(i), "{name}");
            assert_eq!(unit.offset, end, "{name} frame {i}");
            end = unit.offset + unit.size as u64;
            order.push(unit.display_order.expect("every clip has POCs"));
            assert!(unit.picture_type.is_some(), "{name} frame {i}");
            assert!(unit.temporal_id.is_some(), "{name} frame {i}");
            assert!(unit.children.is_empty());
        }
        assert_eq!(end, data.len() as u64, "{name}");
        order.sort_unstable();
        assert_eq!(order, (0..want).collect::<Vec<_>>(), "{name}");
        assert_eq!(messages(&stream.diagnostics), vec![], "{name}");
        seen += 1;
    }
    assert_eq!(seen, FRAMES.len());
}

/// Frame offsets in display order: `ffprobe -show_entries frame=pkt_pos` (frames come out in
/// output order, `pkt_pos` is where FFmpeg's packet, the access unit, starts).
#[test]
fn display_order_matches_ffmpegs_output_order() {
    let cases: [(&str, &[u64]); 9] = [
        (
            "hevc_test.hevc",
            &[
                0, 5564, 5596, 5525, 5646, 5215, 5979, 6015, 5926, 6068, 5673, 6098, 6189, 6577,
                6532, 6346, 6913, 6951, 6857, 7006, 6603, 7034, 7398, 7367, 7424, 7167, 7628, 7589,
                7655, 7454,
            ],
        ),
        (
            "hevc_x265_cra_rasl_64x32.hevc",
            &[0, 760, 746, 733, 1469, 1437, 775, 1516, 1503],
        ),
        (
            "hevc_x265_radl_64x32.hevc",
            &[0, 713, 1416, 1381, 726, 1430, 1476],
        ),
        (
            "hevc_x265_slices_64x64.hevc",
            &[0, 1137, 1100, 961, 1188, 2334, 2262, 2124],
        ),
        (
            "hevc_x265_amp_tskip_dqp_96x64.hevc",
            &[0, 1866, 1688, 2154, 1126, 3203, 2802, 2445],
        ),
        ("hevc_x265_hrd_vui_64x64.hevc", &[0, 2901, 2314]),
        (
            "hevc_x265_weighted_pred_64x64.hevc",
            &[
                0, 99, 1075, 985, 1106, 352, 1307, 1217, 1386, 1138, 1481, 1884,
            ],
        ),
        (
            "hevc_x265_skip_wpp_sao_64x64.hevc",
            &[0, 1181, 1148, 1110, 1292, 1256, 1215, 1327],
        ),
        (
            "sample_hevc.265",
            &[
                0, 9515, 8825, 6617, 12945, 12193, 13378, 10008, 16918, 16033, 17304, 13969, 20617,
                21162, 19855, 21738, 17834, 25191, 25809, 24313, 26382, 22389, 29624, 28785, 27013,
                30168, 34375, 33559, 31716, 37807, 37104, 34814, 41167, 41696, 40480, 42137, 38327,
                45549, 44571, 45943, 42672, 48880, 48122, 46353, 52293, 51342, 52780, 49276, 56389,
                55546, 53291, 60110, 58954, 60640, 56858, 63609, 64227, 62655, 64738, 61163,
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

fn types(stream: &crate::adapter::IndexedStream) -> Vec<&str> {
    stream
        .units
        .iter()
        .map(|u| u.frame_type.as_deref().unwrap())
        .collect()
}

fn picture_types(stream: &crate::adapter::IndexedStream) -> Vec<&str> {
    stream
        .units
        .iter()
        .map(|u| u.picture_type.as_deref().unwrap())
        .collect()
}

/// Frame types (in display order they are FFmpeg's `pict_type`), picture types, POCs and
/// temporal ids from the slice segment headers: a CRA with RASL pictures, an IDR with RADL
/// pictures.
#[test]
fn types_pocs_and_temporal_ids_come_from_the_headers() {
    let stream = indexed(&clip("hevc_x265_cra_rasl_64x32.hevc"));
    assert_eq!(
        types(&stream),
        ["IDR", "P", "B", "B", "CRA", "B", "B", "P", "B"]
    );
    assert_eq!(
        picture_types(&stream),
        [
            "IDR_N_LP", "TRAIL_R", "TRAIL_R", "TRAIL_N", "CRA_NUT", "RASL_R", "RASL_N", "TRAIL_R",
            "TRAIL_N"
        ]
    );
    let pocs: Vec<i32> = stream.units.iter().map(|u| u.poc.unwrap()).collect();
    assert_eq!(pocs, [0, 3, 2, 1, 6, 5, 4, 8, 7]);
    // In display order the types are FFmpeg's pict_type: IBBPBBIBP.
    let mut by_display: Vec<&UnitNode> = stream.units.iter().collect();
    by_display.sort_by_key(|u| u.display_order.unwrap());
    let kinds: String = by_display
        .iter()
        .map(|u| match u.frame_type.as_deref().unwrap() {
            "IDR" | "CRA" | "BLA" | "I" => 'I',
            t => t.chars().next().unwrap(),
        })
        .collect();
    assert_eq!(kinds, "IBBPBBIBP");
    // An intra picture references nothing; an inter picture's references are not worked out.
    assert_eq!(stream.units[0].ref_frames, Some(Vec::new()));
    assert_eq!(stream.units[4].ref_frames, Some(Vec::new()));
    assert!(stream.units[1].ref_frames.is_none());
    assert!(stream.units[0].display_name.ends_with("bytes, IDR_N_LP)"));

    let stream = indexed(&clip("hevc_x265_radl_64x32.hevc"));
    assert_eq!(
        picture_types(&stream),
        [
            "IDR_N_LP",
            "TRAIL_R",
            "IDR_W_RADL",
            "RADL_R",
            "RADL_N",
            "TRAIL_R",
            "TRAIL_R"
        ]
    );
    assert_eq!(types(&stream)[2], "IDR");

    // TemporalId of the sub-layer pictures (TSA_N at TemporalId 1).
    let stream = indexed(&clip("hevc_x265_hrd_vui_64x64.hevc"));
    let tids: Vec<u8> = stream
        .units
        .iter()
        .map(|u| u.temporal_id.unwrap())
        .collect();
    assert_eq!(tids, [0, 0, 1]);
    assert_eq!(picture_types(&stream)[2], "TSA_N");

    // An I picture that is not IRAP is "I"; FFmpeg: IIBBBPBBBPIP in display order.
    let stream = indexed(&clip("hevc_x265_weighted_pred_64x64.hevc"));
    assert_eq!(types(&stream)[..2], ["IDR", "I"]);
}

/// The container model: size, bit depth and the VPS / VUI frame rate (`ffprobe -show_entries
/// stream=r_frame_rate`: 30/1, and 30000/1001 for the clip whose VPS says 30000/1001 and SPS
/// VUI 30/1, where FFmpeg takes the VPS).
#[test]
fn the_container_model_has_the_sps_size_and_the_timing() {
    let stream = indexed(&clip("hevc_x265_hrd_vui_64x64.hevc"));
    let c = &stream.container;
    assert_eq!(
        (c.width, c.height, c.bit_depth),
        (Some(64), Some(64), Some(8))
    );
    let rate = |c: &bitvue_engine::ContainerModel| {
        f64::from(c.frame_rate_num.unwrap()) / f64::from(c.frame_rate_den.unwrap())
    };
    assert_eq!(rate(c), 30.0);
    let stream = indexed(&clip("hevc_x265_vps_hrd_64x64.hevc"));
    assert!((rate(&stream.container) - 30000.0 / 1001.0).abs() < 1e-9);
    let stream = indexed(&clip("hevc_x265_main10_wpp_cu_lossless_64x64.hevc"));
    assert_eq!(stream.container.bit_depth, Some(10));
    let stream = indexed(&clip("hevc_test.hevc"));
    assert_eq!(
        (stream.container.width, stream.container.height),
        (Some(320), Some(240))
    );
    assert!(stream
        .units
        .iter()
        .all(|u| u.pts.is_none() && u.qp_avg.is_none()));
}

/// An end of sequence NAL unit before the CRA of `hevc_x265_cra_poc100_64x32.hevc`: the CRA has
/// NoRaslOutputFlag 1, its POC restarts, and display order puts it and the pictures after it
/// after all 100 of the first period.
#[test]
fn a_cra_after_end_of_sequence_starts_a_new_display_period() {
    let data = clip("hevc_x265_cra_poc100_64x32.hevc");
    let cra = data
        .windows(4)
        .position(|w| w == [0, 0, 1, 21 << 1])
        .unwrap();
    let mut edited = data[..cra].to_vec();
    edited.extend_from_slice(&[0, 0, 1, 36 << 1, 1]);
    edited.extend_from_slice(&data[cra..]);
    let stream = indexed(&edited);
    assert_eq!(stream.units.len(), 104);
    assert_eq!(stream.units[100].frame_type.as_deref(), Some("CRA"));
    assert_eq!(stream.units[100].poc, Some(36));
    // The last four pictures (POC 36..=39 in some decoding order) come last, in POC order.
    let mut tail: Vec<(usize, i32)> = stream.units[100..]
        .iter()
        .map(|u| (u.display_order.unwrap(), u.poc.unwrap()))
        .collect();
    tail.sort_unstable();
    assert_eq!(tail, [(100, 36), (101, 37), (102, 38), (103, 39)]);
    // The end of sequence NAL unit (5 bytes put in at `cra`) stays at the end of the access
    // unit before the CRA, whose own start code comes right after it.
    assert_eq!(stream.units[100].offset as usize, cra + 5);
    let before = &stream.units[99];
    assert_eq!((before.offset + before.size as u64) as usize, cra + 5);
    assert_eq!(messages(&stream.diagnostics), vec![]);
}

/// A stream starting at a CRA with RASL pictures: the RASL pictures are listed, with a
/// diagnostic saying a decoder does not output them.
#[test]
fn rasl_pictures_of_a_starting_cra_are_listed_and_reported() {
    let data = clip("hevc_x265_cra_rasl_64x32.hevc");
    let ranges = bitvue_engine::annex_b::find_nal_ranges(&data);
    let cra = ranges
        .iter()
        .find(|r| (data[r.start] >> 1) & 0x3F == 21)
        .unwrap();
    // VPS / SPS / PPS, then from the CRA on.
    let mut cut = data[..ranges[3].start_code].to_vec();
    cut.extend_from_slice(&data[cra.start_code..]);
    let stream = indexed(&cut);
    assert_eq!(
        picture_types(&stream),
        ["CRA_NUT", "RASL_R", "RASL_N", "TRAIL_R", "TRAIL_N"]
    );
    let found = messages(&stream.diagnostics);
    let rasl: Vec<_> = found
        .iter()
        .filter(|(_, _, m)| m.starts_with("RASL picture of a CRA"))
        .collect();
    assert_eq!(rasl.len(), 2, "{found:?}");
    assert_eq!((rasl[0].1, rasl[1].1), (Some(1), Some(2)));
    // display order is still by POC: the RASL pictures before the CRA
    let order: Vec<usize> = stream
        .units
        .iter()
        .map(|u| u.display_order.unwrap())
        .collect();
    assert_eq!(order, [2, 1, 0, 4, 3]);
}

/// Units of a layer above 0 stay inside the access units but never make a frame, and are
/// reported; the base layer's frames, types and POCs are unchanged.
#[test]
fn layers_above_zero_are_reported_not_indexed() {
    let data = clip("hevc_x265_cra_rasl_64x32.hevc");
    let clean = indexed(&data);
    // After every VCL NAL unit, a copy of it on layer 1 (first_slice_segment_in_pic_flag 1),
    // and a layer-1 SPS / PPS after the base ones.
    let mut layered = Vec::new();
    for r in bitvue_engine::annex_b::find_nal_ranges(&data) {
        let unit = &data[r.start..r.end];
        layered.extend_from_slice(&[0, 0, 0, 1]);
        layered.extend_from_slice(unit);
        let t = (unit[0] >> 1) & 0x3F;
        if t < 32 || t == 33 || t == 34 {
            let mut copy = unit.to_vec();
            copy[1] |= 1 << 3; // nuh_layer_id 1
            layered.extend_from_slice(&[0, 0, 0, 1]);
            layered.extend_from_slice(&copy);
        }
    }
    let stream = indexed(&layered);
    assert_eq!(stream.units.len(), clean.units.len());
    let shape = |s: &crate::adapter::IndexedStream| -> Vec<(Option<i32>, Option<String>)> {
        s.units
            .iter()
            .map(|u| (u.poc, u.frame_type.as_deref().map(str::to_string)))
            .collect()
    };
    assert_eq!(shape(&stream), shape(&clean));
    let last = stream.units.last().unwrap();
    assert_eq!(last.offset + last.size as u64, layered.len() as u64);
    let found = messages(&stream.diagnostics);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(
        found[0].2.starts_with("11 NAL unit(s) of layers above 0"),
        "{found:?}"
    );
    assert_eq!(found[0].0, Severity::Warn);
}

/// Damaged input is reported, not dropped: junk before the first start code, a NAL unit header
/// with forbidden_zero_bit set, a reserved VCL type and an unspecified type.
#[test]
fn damaged_units_are_reported_and_the_rest_still_listed() {
    let data = clip("hevc_x265_sps_rps_64x64.hevc");
    let clean = indexed(&data);
    let mut junk = b"junk".to_vec();
    junk.extend_from_slice(&data);
    junk.extend_from_slice(&[0, 0, 1, 0x80 | (1 << 1), 0x01, 0xAA]); // forbidden_zero_bit
    junk.extend_from_slice(&[0, 0, 1, 12 << 1, 0x01, 0xAA]); // RSV_VCL_N12
    junk.extend_from_slice(&[0, 0, 1, 50 << 1, 0x01, 0xAA]); // UNSPEC50
    let stream = indexed(&junk);
    assert_eq!(stream.units.len(), clean.units.len());
    let found = messages(&stream.diagnostics);
    let has = |prefix: &str| found.iter().any(|(_, _, m)| m.starts_with(prefix));
    assert!(has("4 bytes before the first start code"), "{found:?}");
    assert!(
        has("1 NAL unit(s) whose header does not parse"),
        "{found:?}"
    );
    assert!(has("1 NAL unit(s) of reserved VCL type 12"), "{found:?}");
    assert!(
        has("1 NAL unit(s) of reserved / unspecified type 50"),
        "{found:?}"
    );
    let last = stream.units.last().unwrap();
    assert_eq!(last.offset + last.size as u64, junk.len() as u64);

    // A slice segment cut to its NAL unit header: no header, reported, the picture still listed
    // from its other segment.
    let two = clip("hevc_x265_slices_64x64.hevc");
    let ranges = bitvue_engine::annex_b::find_nal_ranges(&two);
    let second_segment = &ranges[4]; // the IDR's dependent... second segment (no first flag)
    assert_eq!((two[second_segment.start] >> 1) & 0x3F, 20);
    let mut broken = two[..second_segment.start + 3].to_vec();
    broken.extend_from_slice(&two[second_segment.end..]);
    let stream = indexed(&broken);
    assert_eq!(stream.units.len(), 8);
    assert_eq!(stream.units[0].frame_type.as_deref(), Some("IDR"));
    let found = messages(&stream.diagnostics);
    assert!(
        found.iter().any(|(_, f, m)| *f == Some(0)
            && m.starts_with("The slice segment header of the IDR_N_LP NAL unit")),
        "{found:?}"
    );
}

/// Without the PPS (or the SPS) no slice segment header parses: every picture is still a frame,
/// typed "?", with its diagnostic, and no POC or display order is made up.
#[test]
fn missing_parameter_sets_leave_types_and_pocs_unknown() {
    let data = clip("hevc_x265_sps_rps_64x64.hevc");
    for missing in [33u8, 34] {
        let stream = indexed(&filtered(&data, |t, _| t != missing));
        assert_eq!(stream.units.len(), 8, "without type {missing}");
        assert!(stream
            .units
            .iter()
            .all(|u| u.frame_type.as_deref() == Some("?")
                && u.poc.is_none()
                && u.display_order.is_none()
                && u.ref_frames.is_none()));
        // the NAL unit type is in the NAL unit header: still known
        assert_eq!(stream.units[0].picture_type.as_deref(), Some("IDR_N_LP"));
        let found = messages(&stream.diagnostics);
        assert!(found.iter().all(|(s, f, m)| *s == Severity::Warn
            && f.is_some()
            && m.starts_with("No slice segment header of this picture parsed")));
        assert_eq!(found.len(), 8);
    }
}

/// Inputs without a NAL unit, or without a picture of layer 0, are errors, not an empty index.
#[test]
fn unreadable_byte_streams_are_errors() {
    let message = index(b"\0\0\0", StreamId::A, &AtomicBool::new(false))
        .err()
        .unwrap();
    assert_eq!(message, "No NAL unit found in the H.265 byte stream");
    let data = clip("hevc_test.hevc");
    let headers_only = filtered(&data, |t, _| t >= 32);
    let message = index(&headers_only, StreamId::A, &AtomicBool::new(false))
        .err()
        .unwrap();
    assert!(
        message.starts_with("No coded picture of layer 0"),
        "{message}"
    );
}

/// A cancelled run returns nothing.
#[test]
fn cancelled_indexing_returns_nothing() {
    let flag = AtomicBool::new(true);
    assert!(index(&clip("hevc_test.hevc"), StreamId::A, &flag)
        .unwrap()
        .is_none());
}

// ── Through `Core`: the per-frame input and the syntax tree ─────────────────────────────────

fn open_bytes(data: &[u8]) -> (bitvue_engine::Core, tempfile::NamedTempFile) {
    let file = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(file.path(), data).unwrap();
    let core = bitvue_engine::Core::new();
    core.handle_command(bitvue_engine::Command::OpenFile {
        stream: StreamId::A,
        path: file.path().to_path_buf(),
    });
    crate::index_stream(&core, StreamId::A);
    (core, file)
}

fn open_clip(name: &str) -> (bitvue_engine::Core, tempfile::NamedTempFile) {
    open_bytes(&clip(name))
}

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

fn provenances(model: &bitvue_engine::SyntaxModel) -> Vec<&str> {
    model
        .nodes
        .values()
        .filter(|n| n.field_name == "decode_provenance")
        .map(|n| n.value.as_deref().unwrap())
        .collect()
}

/// The IDR of `hevc_test.hevc` (320x240, 64x64 CTBs: 5x4 CTUs): NAL units with exact 16-bit
/// headers, the VPS / SPS / PPS / SEI, the slice segment header ending where the data starts,
/// every CTU listed with its coding units, verified.
#[test]
fn syntax_tree_of_a_verified_picture_lists_every_ctu() {
    let (core, _file) = open_clip("hevc_test.hevc");
    let model = crate::get_frame_syntax(&core, StreamId::A, 0).unwrap();
    assert_eq!(model.nodes[&model.root_id].field_name, "Frame 0");
    assert_eq!(provenances(&model), ["verified"]);
    let nals: Vec<_> = children(&model, &model.root_id)
        .into_iter()
        .filter(|n| n.field_name.starts_with("nal_unit["))
        .collect();
    let types: Vec<&str> = nals
        .iter()
        .map(|n| n.value.as_deref().unwrap().split(' ').next().unwrap())
        .collect();
    assert_eq!(
        types,
        [
            "VPS_NUT",
            "SPS_NUT",
            "PPS_NUT",
            "PREFIX_SEI_NUT",
            "IDR_N_LP"
        ]
    );
    let mut ctus = 0;
    for nal in &nals {
        let header = &named(&model, &nal.node_id, "nal_unit_header")[0];
        assert_eq!(header.bit_range.size_bits(), 16);
        assert_eq!(header.bit_range.start_bit, nal.bit_range.start_bit);
        let sizes: Vec<u64> = children(&model, &header.node_id)
            .iter()
            .map(|f| f.bit_range.size_bits())
            .collect();
        assert_eq!(sizes, [1, 6, 6, 3]);
        if let Some(header) = named(&model, &nal.node_id, "slice_segment_header").first() {
            let data = &named(&model, &nal.node_id, "slice_segment_data")[0];
            assert_eq!(header.bit_range.end_bit, data.bit_range.start_bit);
            assert!(header.bit_range.size_bits() > 8);
            assert_eq!(data.bit_range.end_bit, nal.bit_range.end_bit);
            assert!(data
                .value
                .as_deref()
                .unwrap()
                .starts_with("20 CTUs read, ends at"));
            let first = &named(&model, &header.node_id, "first_slice_segment_in_pic_flag")[0];
            assert_eq!(first.value.as_deref(), Some("true"));
            for ctu in children(&model, &data.node_id) {
                assert!(ctu.field_name.starts_with("coding_tree_unit["));
                let cus = children(&model, &ctu.node_id);
                assert!(!cus.is_empty());
                assert!(cus.iter().all(|c| c.field_name.starts_with("coding_unit[")
                    && c.value.as_deref().unwrap().starts_with("MODE_INTRA")));
                ctus += 1;
            }
        }
        if nal.value.as_deref().unwrap().starts_with("PREFIX_SEI") {
            let sei = &named(&model, &nal.node_id, "sei_rbsp (prefix)")[0];
            let messages = children(&model, &sei.node_id);
            assert!(!messages.is_empty());
            // x265 writes its settings as user data unregistered
            assert!(messages[0]
                .value
                .as_deref()
                .unwrap()
                .starts_with("user_data_unregistered (5)"));
            assert!(messages[0].bit_range.size_bits() > 16 * 8);
        }
        if nal.value.as_deref().unwrap().starts_with("SPS") {
            let sps = &named(&model, &nal.node_id, "seq_parameter_set_rbsp")[0];
            let width = &named(&model, &sps.node_id, "pic_width_in_luma_samples")[0];
            assert_eq!(width.value.as_deref(), Some("320"));
        }
    }
    assert_eq!(ctus, 20);
    assert!(model
        .nodes
        .values()
        .all(|n| n.node_id == model.root_id || n.parent.is_some()));
}

/// An inter picture: prediction units list what was coded (merge_idx, or inter_pred_idc /
/// ref_idx / mvd), never a motion vector.
#[test]
fn syntax_tree_of_an_inter_picture_lists_coded_prediction_units() {
    let (core, _file) = open_clip("hevc_x265_cra_rasl_64x32.hevc");
    let model = crate::get_frame_syntax(&core, StreamId::A, 1).unwrap();
    assert_eq!(provenances(&model), ["verified"]);
    let pus: Vec<_> = model
        .nodes
        .values()
        .filter(|n| n.field_name.starts_with("prediction_unit["))
        .collect();
    assert!(!pus.is_empty());
    let names: std::collections::BTreeSet<&str> = model
        .nodes
        .values()
        .filter(|n| {
            n.parent
                .as_ref()
                .is_some_and(|p| pus.iter().any(|pu| &pu.node_id == p))
        })
        .map(|n| n.field_name.as_str())
        .collect();
    assert!(names.iter().all(|n| [
        "merge_idx",
        "inter_pred_idc",
        "ref_idx_l0",
        "ref_idx_l1",
        "MvdL0",
        "MvdL1",
        "mvp_l0_flag",
        "mvp_l1_flag"
    ]
    .contains(n)));
    assert!(model
        .nodes
        .values()
        .all(|n| !n.field_name.starts_with("mv_l")));
}

/// The x265 clip coded against the conformance rules (#1143): the walk reads its first CTUs but
/// not its slices to the end, so it is never verified.
#[test]
fn syntax_tree_of_a_nonconformant_picture_is_not_verified() {
    let (core, _file) = open_clip("hevc_x265_slices_64x64.hevc");
    let model = crate::get_frame_syntax(&core, StreamId::A, 0).unwrap();
    assert_ne!(provenances(&model), ["verified"]);
}

/// A picture with no SPS (or no PPS) in effect: nothing of it can be read, so its tree says
/// `scaffold` and lists no slice segment data or CTU -- never `verified` by default.
#[test]
fn syntax_tree_of_a_picture_without_parameter_sets_is_scaffold() {
    let data = clip("hevc_test.hevc");
    for missing in [33u8, 34] {
        let (core, _file) = open_bytes(&filtered(&data, |t, _| t != missing));
        for frame_index in [0, 1] {
            let picture = crate::hevc_frame_picture(&core, StreamId::A, frame_index).unwrap();
            assert!(picture.sps().is_none());
            let model = crate::get_frame_syntax(&core, StreamId::A, frame_index).unwrap();
            assert_eq!(provenances(&model), ["scaffold"], "frame {frame_index}");
            assert!(model
                .nodes
                .values()
                .all(|n| !n.field_name.starts_with("coding_")
                    && n.field_name != "slice_segment_data"));
            let refused: Vec<_> = model
                .nodes
                .values()
                .filter(|n| n.field_name == "slice_segment_layer_rbsp")
                .collect();
            assert!(!refused.is_empty());
            assert!(refused
                .iter()
                .all(|n| n.value.as_deref().unwrap().starts_with("not decoded")));
        }
    }
}

/// A unit of a layer above 0 in the access unit: listed with its layer, not decoded, and the
/// picture is not verified (only the base layer is walked).
#[test]
fn syntax_tree_lists_layer_units_as_not_decoded() {
    let data = clip("hevc_x265_cra_rasl_64x32.hevc");
    let mut layered = Vec::new();
    for r in bitvue_engine::annex_b::find_nal_ranges(&data) {
        let unit = &data[r.start..r.end];
        layered.extend_from_slice(&[0, 0, 0, 1]);
        layered.extend_from_slice(unit);
        if (unit[0] >> 1) & 0x3F == 20 {
            let mut copy = unit.to_vec();
            copy[1] |= 1 << 3;
            layered.extend_from_slice(&[0, 0, 0, 1]);
            layered.extend_from_slice(&copy);
        }
    }
    let (core, _file) = open_bytes(&layered);
    let model = crate::get_frame_syntax(&core, StreamId::A, 0).unwrap();
    assert!(model.nodes.values().any(|n| n
        .value
        .as_deref()
        .is_some_and(|v| v.ends_with("bytes, layer 1)"))));
    assert!(model.nodes.values().any(|n| n.value.as_deref()
        == Some("not decoded: layer above 0 (only the base layer is analysed)")));
    assert_eq!(provenances(&model), ["unverified"]);
}

/// The per-frame input is only for an indexed H.265 stream, and the parameter sets of the
/// first access unit are in effect for later ones.
#[test]
fn frame_picture_refuses_other_streams_and_frames() {
    let (core, _file) = open_clip("avc_test.h264");
    assert_eq!(
        crate::hevc_frame_picture(&core, StreamId::A, 0).unwrap_err(),
        "Not an indexed H.265 stream"
    );
    let (core, _file) = open_clip("hevc_test.hevc");
    assert!(crate::hevc_frame_picture(&core, StreamId::A, 30)
        .unwrap_err()
        .starts_with("No unit found"));
    let second = crate::hevc_frame_picture(&core, StreamId::A, 1).unwrap();
    assert_eq!(second.parameter_sets.len(), 3, "VPS, SPS, PPS");
    assert!(second.sps().is_some());
    assert_eq!(second.raw_types, [1]);
}
