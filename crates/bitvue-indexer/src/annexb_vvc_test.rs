//! The H.266 Annex B adapter over the test_data clips: frame counts and display order against
//! FFmpeg, access-unit coverage of the file, picture types and POCs, the picture split (picture
//! header NAL units, picture headers in slice headers, access unit delimiters), layers above 0,
//! GDR pictures, and the diagnostics for damaged input and missing parameter sets.

use crate::annexb_vvc::{index, picture_label, picture_order_count};
use bitvue_engine::event::Severity;
use bitvue_engine::{Event, StreamId, UnitNode};
use bitvue_vvc::{NalUnitType, PictureHeader, SliceType};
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

/// nal_unit_type of an H.266 NAL unit (the second header byte).
fn nal_type(unit: &[u8]) -> u8 {
    unit[1] >> 3
}

/// The NAL units of `data` that `keep` accepts (by nal_unit_type and bytes), joined back into a
/// byte stream with 4-byte start codes.
fn filtered(data: &[u8], keep: impl Fn(u8, &[u8]) -> bool) -> Vec<u8> {
    let mut out = Vec::new();
    for r in bitvue_engine::annex_b::find_nal_ranges(data) {
        let unit = &data[r.start..r.end];
        if keep(nal_type(unit), unit) {
            out.extend_from_slice(&[0, 0, 0, 1]);
            out.extend_from_slice(unit);
        }
    }
    out
}

/// Frame offsets in display order for every H.266 clip of test_data: `ffprobe -show_entries
/// frame=pkt_pos` (FFmpeg decodes every clip; frames come out in output order and `pkt_pos` is
/// where FFmpeg's packet, the access unit, starts). The length is FFmpeg's picture count
/// (`-count_frames`, the same as vvdec's on every clip vvdec decodes).
const FFMPEG_OUTPUT_ORDER: [(&str, &[u64]); 21] = [
    ("vvc_vtm_128x128_ra.266", &[0, 678, 652, 700, 544]),
    ("vvc_vtm_128x64_alf_b.266", &[0, 1218, 1325, 1434]),
    ("vvc_vtm_128x64_alf_p.266", &[0, 1176, 1312, 1402]),
    ("vvc_vtm_128x64_mts_zero_out.266", &[0, 338, 421]),
    ("vvc_vtm_128x64_subpics_wpp.266", &[0, 1409, 1279]),
    ("vvc_vtm_64x64_422_12bit_rext.266", &[0, 4808]),
    ("vvc_vtm_64x64_444_scc.266", &[0, 1279, 1426]),
    ("vvc_vtm_64x64_gbr_act.266", &[0, 1314, 1613]),
    (
        "vvc_vtm_64x64_lowdelay_p.266",
        &[0, 852, 987, 1121, 1238, 1446],
    ),
    ("vvc_vtm_64x64_tb64_b.266", &[0, 2004]),
    ("vvc_vtm_64x64_tb64_p.266", &[0, 1961]),
    (
        "vvc_vvenc_128x64_pan_wpp_sao.266",
        &[
            546, 521, 568, 500, 611, 591, 632, 476, 694, 674, 715, 652, 755, 735, 775, 0, 795,
        ],
    ),
    ("vvc_vvenc_128x64_tiles_wpp.266", &[1015, 914, 1068, 0]),
    (
        "vvc_vvenc_64x48_static_ra.266",
        &[683, 666, 700, 650, 733, 716, 749, 0, 765],
    ),
    (
        "vvc_vvenc_64x64_cra_rasl.266",
        &[
            1232, 1148, 1339, 1005, 1515, 1422, 1602, 825, 1923, 1837, 2005, 1686, 2167, 2087,
            2247, 0, 3662, 3578, 3766, 3436, 3937, 3849, 4021, 3220, 4346, 4248, 4428, 4104, 4606,
            4508, 4686, 2328, 4848, 4767,
        ],
    ),
    (
        "vvc_vvenc_64x64_inter_tools.266",
        &[1566, 1420, 1742, 1213, 1912, 1819, 1975, 0, 2048],
    ),
    (
        "vvc_vvenc_64x64_lowdelay.266",
        &[0, 514, 528, 561, 575, 613, 627, 682, 696, 804],
    ),
    ("vvc_vvenc_64x64_mono8_ctu32_lmcs.266", &[0, 378, 392, 411]),
    (
        "vvc_vvenc_64x64_pan_slow.266",
        &[498, 481, 515, 465, 549, 532, 565, 0, 581],
    ),
    (
        "vvc_vvenc_70x38_confwin_hrd_vui_ctu128.266",
        &[566, 551, 582, 0, 620, 598],
    ),
    (
        "vvc_vvenc_96x64_tiles_wpp_noep.266",
        &[799, 778, 820, 0, 841],
    ),
];

fn by_display(stream: &crate::adapter::IndexedStream) -> Vec<&UnitNode> {
    let mut units: Vec<&UnitNode> = stream.units.iter().collect();
    units.sort_by_key(|u| u.display_order.unwrap());
    units
}

/// Every H.266 clip lists FFmpeg's picture count, its frames cover the file from the first NAL
/// unit to the end without a gap or an overlap, its display order is FFmpeg's output order, and
/// it has no diagnostic.
#[test]
fn every_clip_lists_ffmpegs_pictures_in_its_output_order() {
    let dir = format!("{}/../../test_data", env!("CARGO_MANIFEST_DIR"));
    let mut seen = 0;
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
        if !matches!(ext, "266" | "vvc" | "h266") {
            continue;
        }
        let name = path.file_name().unwrap().to_str().unwrap().to_string();
        let want = FFMPEG_OUTPUT_ORDER
            .iter()
            .find(|(clip, _)| *clip == name)
            .unwrap_or_else(|| panic!("{name}: no FFmpeg output order recorded"))
            .1;
        let data = std::fs::read(&path).unwrap();
        let stream = indexed(&data);
        assert_eq!(stream.units.len(), want.len(), "{name}");
        assert_eq!(stream.container.codec, "vvc");

        let mut end = 0;
        for (i, unit) in stream.units.iter().enumerate() {
            assert_eq!(unit.frame_index, Some(i), "{name}");
            assert_eq!(unit.offset, end, "{name} frame {i}");
            end = unit.offset + unit.size as u64;
            assert!(unit.picture_type.is_some(), "{name} frame {i}");
            assert!(unit.temporal_id.is_some(), "{name} frame {i}");
            assert!(unit.poc.is_some(), "{name} frame {i}");
            assert!(unit.children.is_empty());
        }
        assert_eq!(end, data.len() as u64, "{name}");
        let got: Vec<u64> = by_display(&stream).iter().map(|u| u.offset).collect();
        assert_eq!(got, want, "{name}");
        assert_eq!(messages(&stream.diagnostics), vec![], "{name}");
        seen += 1;
    }
    assert_eq!(seen, FFMPEG_OUTPUT_ORDER.len());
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

fn pocs(stream: &crate::adapter::IndexedStream) -> Vec<i32> {
    stream.units.iter().map(|u| u.poc.unwrap()).collect()
}

/// Frame types (in display order they are FFmpeg's `pict_type`), picture types, POCs and
/// temporal ids from the picture and slice headers: an IDR with RADL pictures (its POC is not 0:
/// an H.266 IDR codes its POC LSB), a CRA with RASL pictures, STSA pictures, a low-delay P
/// stream.
#[test]
fn types_pocs_and_temporal_ids_come_from_the_headers() {
    let stream = indexed(&clip("vvc_vvenc_64x64_cra_rasl.266"));
    let t = types(&stream);
    assert_eq!((t[0], t[16]), ("IDR", "CRA"));
    assert!(t
        .iter()
        .enumerate()
        .all(|(i, t)| i == 0 || i == 16 || *t == "B"));
    let p = picture_types(&stream);
    assert_eq!(
        (p[0], p[1], p[16], p[17], p[32]),
        ("IDR_W_RADL", "RADL_NUT", "CRA_NUT", "RASL_NUT", "STSA_NUT")
    );
    let poc = pocs(&stream);
    assert_eq!(poc[..5], [15, 7, 3, 1, 0]);
    assert_eq!(poc[16..18], [31, 23]);
    assert_eq!(poc[32..], [33, 32]);
    let tids: Vec<u8> = stream
        .units
        .iter()
        .map(|u| u.temporal_id.unwrap())
        .collect();
    assert_eq!(tids[..5], [0, 2, 3, 4, 5]);
    assert_eq!(tids[16], 0);
    // In display order the types are FFmpeg's pict_type: 15 B, the IDR, 15 B, the CRA, 2 B.
    let kinds: String = by_display(&stream)
        .iter()
        .map(|u| match u.frame_type.as_deref().unwrap() {
            "IDR" | "CRA" | "GDR" | "I" => 'I',
            t => t.chars().next().unwrap(),
        })
        .collect();
    assert_eq!(
        kinds,
        format!("{}I{}I{}", "B".repeat(15), "B".repeat(15), "BB")
    );
    // An intra picture references nothing; an inter picture's references are not worked out.
    assert_eq!(stream.units[0].ref_frames, Some(Vec::new()));
    assert_eq!(stream.units[16].ref_frames, Some(Vec::new()));
    assert!(stream.units[1].ref_frames.is_none());
    assert!(stream.units[0].display_name.ends_with("bytes, IDR_W_RADL)"));

    let stream = indexed(&clip("vvc_vtm_64x64_lowdelay_p.266"));
    assert_eq!(types(&stream), ["IDR", "P", "P", "P", "P", "P"]);
    assert_eq!(pocs(&stream), [0, 1, 2, 3, 4, 5]);
    assert_eq!(picture_types(&stream)[..2], ["IDR_N_LP", "TRAIL_NUT"]);

    // STSA pictures in temporal sub-layers above 0.
    let stream = indexed(&clip("vvc_vtm_128x128_ra.266"));
    assert_eq!(picture_types(&stream)[1..4], ["STSA_NUT"; 3]);
    let tids: Vec<u8> = stream
        .units
        .iter()
        .map(|u| u.temporal_id.unwrap())
        .collect();
    assert_eq!(tids, [0, 1, 2, 3, 3]);
    assert_eq!(pocs(&stream), [0, 4, 2, 1, 3]);
}

/// The subpicture clip codes each picture as a picture header NAL unit and three slices (one per
/// subpicture): one frame per picture header, not per slice.
#[test]
fn picture_header_nal_units_group_the_slices_of_a_picture() {
    let data = clip("vvc_vtm_128x64_subpics_wpp.266");
    let stream = indexed(&data);
    assert_eq!(stream.units.len(), 3);
    assert_eq!(types(&stream), ["IDR", "B", "B"]);
    assert_eq!(
        picture_types(&stream),
        ["IDR_N_LP", "STSA_NUT", "TRAIL_NUT"]
    );
    // Each access unit starts at its picture header (the first one at the first NAL unit).
    let ranges = bitvue_engine::annex_b::find_nal_ranges(&data);
    let ph_starts: Vec<u64> = ranges
        .iter()
        .filter(|r| nal_type(&data[r.start..r.end]) == 19)
        .map(|r| r.start_code as u64)
        .collect();
    assert_eq!(ph_starts.len(), 3);
    let offsets: Vec<u64> = stream.units.iter().map(|u| u.offset).collect();
    assert_eq!(offsets[1..], ph_starts[1..]);
}

/// Access unit delimiters and suffix SEI messages: each access unit starts at its AUD, and the
/// suffix SEI (decoded picture hash) after a picture's slice stays in its access unit.
#[test]
fn access_units_start_at_their_delimiter_and_keep_their_suffix_units() {
    let data = clip("vvc_vvenc_64x64_cra_rasl.266");
    let ranges = bitvue_engine::annex_b::find_nal_ranges(&data);
    let auds: Vec<u64> = ranges
        .iter()
        .filter(|r| nal_type(&data[r.start..r.end]) == 20)
        .map(|r| r.start_code as u64)
        .collect();
    let stream = indexed(&data);
    let offsets: Vec<u64> = stream.units.iter().map(|u| u.offset).collect();
    assert_eq!(offsets, auds);
    // The last NAL unit of every access unit is a suffix SEI.
    for unit in &stream.units {
        let end = unit.offset as usize + unit.size;
        let last = ranges.iter().rev().find(|r| r.end <= end).unwrap();
        assert_eq!(nal_type(&data[last.start..last.end]), 24, "{unit:?}");
    }
}

/// The container model: the conformance-window size, bit depth and the SPS HRD frame rate
/// (`ffprobe -show_entries stream=r_frame_rate`: 30/1 for the vvenc clips; the VTM clips have
/// no timing, where nothing is made up).
#[test]
fn the_container_model_has_the_sps_size_and_the_timing() {
    let stream = indexed(&clip("vvc_vvenc_70x38_confwin_hrd_vui_ctu128.266"));
    let c = &stream.container;
    assert_eq!(
        (c.width, c.height, c.bit_depth),
        (Some(70), Some(38), Some(8))
    );
    assert_eq!((c.frame_rate_num, c.frame_rate_den), (Some(30), Some(1)));
    let stream = indexed(&clip("vvc_vtm_64x64_422_12bit_rext.266"));
    let c = &stream.container;
    assert_eq!(c.bit_depth, Some(12));
    assert_eq!((c.frame_rate_num, c.frame_rate_den), (None, None));
    assert!(stream
        .units
        .iter()
        .all(|u| u.pts.is_none() && u.qp_avg.is_none()));
}

/// An end of sequence NAL unit before the CRA: the CRA has NoOutputBeforeRecoveryFlag 1, its
/// POC MSB restarts at 0, its RASL pictures are reported as not output, and display order puts
/// the new period after every picture of the first.
#[test]
fn a_cra_after_end_of_sequence_starts_a_new_display_period() {
    let data = clip("vvc_vvenc_64x64_cra_rasl.266");
    let clean = indexed(&data);
    let cra_au = clean.units[16].offset as usize;
    let mut edited = data[..cra_au].to_vec();
    edited.extend_from_slice(&[0, 0, 1, 0, (21 << 3) | 1]);
    edited.extend_from_slice(&data[cra_au..]);
    let stream = indexed(&edited);
    assert_eq!(stream.units.len(), 34);
    assert_eq!(stream.units[16].frame_type.as_deref(), Some("CRA"));
    // The end of sequence stays at the end of the access unit before the CRA.
    assert_eq!(stream.units[16].offset as usize, cra_au + 5);
    // The CRA's POC LSB is all its POC now; the first period keeps its POCs.
    assert_eq!(pocs(&stream)[..16], pocs(&clean)[..16]);
    let lsb_bits = stream.units[16].poc.unwrap();
    assert!(lsb_bits <= pocs(&clean)[16]);
    let order: Vec<usize> = stream
        .units
        .iter()
        .map(|u| u.display_order.unwrap())
        .collect();
    assert!(order[16..].iter().all(|&o| o >= 16), "{order:?}");
    assert!(order[..16].iter().all(|&o| o < 16), "{order:?}");
    let found = messages(&stream.diagnostics);
    let rasl: Vec<_> = found
        .iter()
        .filter(|(_, _, m)| m.starts_with("RASL picture of a CRA picture"))
        .collect();
    assert_eq!(rasl.len(), 15, "{found:?}");
    assert_eq!(found.len(), 15, "{found:?}");
}

/// A stream starting at the CRA (its SPS / PPS repeated before it): the RASL pictures are
/// listed, with a diagnostic saying a decoder does not output them.
#[test]
fn rasl_pictures_of_a_starting_cra_are_listed_and_reported() {
    let data = clip("vvc_vvenc_64x64_cra_rasl.266");
    let clean = indexed(&data);
    let cut = &data[clean.units[16].offset as usize..];
    let stream = indexed(cut);
    assert_eq!(stream.units.len(), 18);
    assert_eq!(types(&stream)[0], "CRA");
    assert_eq!(picture_types(&stream)[1], "RASL_NUT");
    let found = messages(&stream.diagnostics);
    let rasl: Vec<_> = found
        .iter()
        .filter(|(_, _, m)| m.starts_with("RASL picture of a CRA picture"))
        .collect();
    assert_eq!(rasl.len(), 15, "{found:?}");
    assert_eq!(rasl[0].1, Some(1));
    // display order is still by POC: the RASL pictures before the CRA
    let first = by_display(&stream)[0];
    assert_eq!(first.picture_type.as_deref(), Some("RASL_NUT"));
}

/// Copies every NAL unit of the types `copy` accepts onto layer 1, right after it.
fn with_layer_one(data: &[u8], copy: impl Fn(u8) -> bool) -> Vec<u8> {
    let mut layered = Vec::new();
    for r in bitvue_engine::annex_b::find_nal_ranges(data) {
        let unit = &data[r.start..r.end];
        layered.extend_from_slice(&[0, 0, 0, 1]);
        layered.extend_from_slice(unit);
        if copy(nal_type(unit)) {
            let mut c = unit.to_vec();
            c[0] |= 1; // nuh_layer_id 1
            layered.extend_from_slice(&[0, 0, 0, 1]);
            layered.extend_from_slice(&c);
        }
    }
    layered
}

/// Units of a layer above 0 stay inside the access units but never make a frame, and are
/// reported; the base layer's frames, types and POCs are unchanged, also where a layer-1
/// picture header sits between two base-layer slices of one picture.
#[test]
fn layers_above_zero_are_reported_not_indexed() {
    for name in [
        "vvc_vvenc_64x64_cra_rasl.266",
        "vvc_vtm_128x64_subpics_wpp.266",
    ] {
        let data = clip(name);
        let clean = indexed(&data);
        let layered = with_layer_one(&data, |t| t <= 11 || matches!(t, 15 | 16 | 19 | 20));
        let stream = indexed(&layered);
        assert_eq!(stream.units.len(), clean.units.len(), "{name}");
        let shape = |s: &crate::adapter::IndexedStream| -> Vec<(Option<i32>, Option<String>)> {
            s.units
                .iter()
                .map(|u| (u.poc, u.frame_type.as_deref().map(str::to_string)))
                .collect()
        };
        assert_eq!(shape(&stream), shape(&clean), "{name}");
        let last = stream.units.last().unwrap();
        assert_eq!(last.offset + last.size as u64, layered.len() as u64);
        let found = messages(&stream.diagnostics);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(
            found[0].2.contains("NAL unit(s) of layers above 0"),
            "{found:?}"
        );
        assert_eq!(found[0].0, Severity::Warn);
    }
}

/// Damaged input is reported, not dropped: junk before the first start code, a NAL unit header
/// with forbidden_zero_bit set, one with nuh_temporal_id_plus1 0, a reserved VCL type and an
/// unspecified type.
#[test]
fn damaged_units_are_reported_and_the_rest_still_listed() {
    let data = clip("vvc_vvenc_64x64_lowdelay.266");
    let clean = indexed(&data);
    let mut junk = b"junk".to_vec();
    junk.extend_from_slice(&data);
    junk.extend_from_slice(&[0, 0, 1, 0x80, 0x01, 0xAA]); // forbidden_zero_bit
    junk.extend_from_slice(&[0, 0, 1, 0x00, 0x00, 0xAA]); // nuh_temporal_id_plus1 0
    junk.extend_from_slice(&[0, 0, 1, 0x00, (4 << 3) | 1, 0xAA]); // RSV_VCL_4
    junk.extend_from_slice(&[0, 0, 1, 0x00, (28 << 3) | 1, 0xAA]); // UNSPEC_28
    let stream = indexed(&junk);
    assert_eq!(stream.units.len(), clean.units.len());
    let found = messages(&stream.diagnostics);
    let has = |prefix: &str| found.iter().any(|(_, _, m)| m.starts_with(prefix));
    assert!(has("4 bytes before the first start code"), "{found:?}");
    assert!(
        has("2 NAL unit(s) whose header does not parse"),
        "{found:?}"
    );
    assert!(has("1 NAL unit(s) of reserved VCL type 4"), "{found:?}");
    assert!(
        has("1 NAL unit(s) of reserved / unspecified type 28"),
        "{found:?}"
    );
    assert_eq!(found.len(), 4, "{found:?}");
    let last = stream.units.last().unwrap();
    assert_eq!(last.offset + last.size as u64, junk.len() as u64);

    // A slice cut to its NAL unit header and first byte (the picture header in it): no header,
    // reported, the picture still listed (from its picture header bit), with no type.
    let ranges = bitvue_engine::annex_b::find_nal_ranges(&data);
    let second = ranges
        .iter()
        .filter(|r| nal_type(&data[r.start..r.end]) <= 11)
        .nth(1)
        .unwrap();
    let mut broken = data[..second.start + 3].to_vec();
    broken.extend_from_slice(&data[second.end..]);
    let stream = indexed(&broken);
    assert_eq!(stream.units.len(), clean.units.len());
    assert_eq!(stream.units[1].frame_type.as_deref(), Some("?"));
    // without that POC, no display order is made up for any frame
    assert!(stream.units.iter().all(|u| u.display_order.is_none()));
    let found = messages(&stream.diagnostics);
    assert!(
        found
            .iter()
            .any(|(_, f, m)| *f == Some(1)
                && m.starts_with("No slice header of this picture parsed")),
        "{found:?}"
    );
}

/// Without the PPS (or the SPS) no picture or slice header parses: every picture is still a
/// frame, typed "?", with its diagnostic, and no POC or display order is made up.
#[test]
fn missing_parameter_sets_leave_types_and_pocs_unknown() {
    for name in [
        "vvc_vvenc_64x64_lowdelay.266",
        "vvc_vtm_128x64_subpics_wpp.266",
    ] {
        let data = clip(name);
        let frames = indexed(&data).units.len();
        for missing in [15u8, 16] {
            let stream = indexed(&filtered(&data, |t, _| t != missing));
            assert_eq!(stream.units.len(), frames, "{name} without type {missing}");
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
            let per_picture = found
                .iter()
                .filter(|(s, f, m)| {
                    *s == Severity::Warn
                        && f.is_some()
                        && m.starts_with("No slice header of this picture parsed")
                })
                .count();
            assert_eq!(per_picture, frames, "{found:?}");
        }
    }
}

/// The picture split: a picture header in a slice header starts a picture (the vvenc clips
/// code every picture so), a picture header NAL unit starts one, and a slice that repeats a
/// subpicture / address of the picture (its picture header lost) starts one, reported.
#[test]
fn a_lost_picture_header_does_not_merge_two_pictures() {
    let data = clip("vvc_vtm_128x64_subpics_wpp.266");
    let ranges = bitvue_engine::annex_b::find_nal_ranges(&data);
    let second_ph = ranges
        .iter()
        .filter(|r| nal_type(&data[r.start..r.end]) == 19)
        .nth(1)
        .unwrap()
        .start;
    let lost = filtered(&data, |t, unit| {
        !(t == 19 && std::ptr::eq(unit.as_ptr(), data[second_ph..].as_ptr()))
    });
    let stream = indexed(&lost);
    assert_eq!(stream.units.len(), 3);
    let found = messages(&stream.diagnostics);
    assert!(
        found
            .iter()
            .any(|(_, f, m)| *f == Some(1) && m.contains("picture header is missing")),
        "{found:?}"
    );
}

/// An access unit delimiter alone starts a picture: the subpicture clip with an AUD before each
/// picture header and the second picture header lost still lists three pictures, the second
/// starting at its AUD, and its slices are not reported as repeating the previous picture's.
#[test]
fn an_access_unit_delimiter_starts_a_picture_without_its_picture_header() {
    let data = clip("vvc_vtm_128x64_subpics_wpp.266");
    let mut edited = Vec::new();
    let mut aud_offsets = Vec::new();
    let mut ph_seen = 0;
    for r in bitvue_engine::annex_b::find_nal_ranges(&data) {
        let unit = &data[r.start..r.end];
        if nal_type(unit) == 19 {
            ph_seen += 1;
            aud_offsets.push(edited.len() as u64);
            // AUD: aud_irap_or_gdr_flag 1 for the IDR, aud_pic_type 2 (I, P, B slices)
            let payload = if ph_seen == 1 { 0xA8 } else { 0x28 };
            edited.extend_from_slice(&[0, 0, 0, 1, 0x00, (20 << 3) | 1, payload]);
            if ph_seen == 2 {
                continue; // the picture header lost
            }
        }
        edited.extend_from_slice(&[0, 0, 0, 1]);
        edited.extend_from_slice(unit);
    }
    let stream = indexed(&edited);
    let offsets: Vec<u64> = stream.units.iter().map(|u| u.offset).collect();
    assert_eq!(offsets, [0, aud_offsets[1], aud_offsets[2]]);
    let found = messages(&stream.diagnostics);
    assert!(
        !found
            .iter()
            .any(|(_, _, m)| m.contains("picture header is missing")),
        "{found:?}"
    );
}

/// Inputs without a NAL unit, or without a picture of layer 0, are errors, not an empty index.
#[test]
fn unreadable_byte_streams_are_errors() {
    let message = index(b"\0\0\0", StreamId::A, &AtomicBool::new(false))
        .err()
        .unwrap();
    assert_eq!(message, "No NAL unit found in the H.266 byte stream");
    let data = clip("vvc_vvenc_64x64_lowdelay.266");
    let headers_only = filtered(&data, |t, _| t > 11);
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
    assert!(
        index(&clip("vvc_vvenc_64x64_lowdelay.266"), StreamId::A, &flag)
            .unwrap()
            .is_none()
    );
}

// ── GDR pictures and POC (no GDR clip in test_data: vvenc does not code GDR) ────────────────

fn ph(lsb: u32, recovery: u32) -> PictureHeader {
    PictureHeader {
        ph_pic_order_cnt_lsb: lsb,
        ph_recovery_poc_cnt: recovery,
        ph_pic_output_flag: true,
        ..PictureHeader::default()
    }
}

/// A GDR picture is a key frame ("GDR") only when it is its own recovery point; one with a
/// later recovery point is typed by its slices (its picture type says GDR_NUT). IRAP pictures
/// of I slices are IDR / CRA, anything else by its slices.
#[test]
fn gdr_pictures_are_key_frames_only_at_recovery_poc_cnt_0() {
    use SliceType::{B, I, P};
    let gdr = NalUnitType::GdrNut;
    assert_eq!(picture_label(gdr, Some(&ph(0, 0)), &[I]), "GDR");
    assert_eq!(picture_label(gdr, Some(&ph(0, 0)), &[P, I]), "GDR");
    assert_eq!(picture_label(gdr, Some(&ph(0, 4)), &[I]), "I");
    assert_eq!(picture_label(gdr, Some(&ph(0, 4)), &[P, I]), "P");
    assert_eq!(picture_label(gdr, None, &[B]), "B");
    assert_eq!(picture_label(gdr, Some(&ph(0, 0)), &[]), "?");
    assert_eq!(picture_label(NalUnitType::IdrNLp, None, &[I, I]), "IDR");
    assert_eq!(picture_label(NalUnitType::CraNut, None, &[I]), "CRA");
    assert_eq!(picture_label(NalUnitType::CraNut, None, &[I, P]), "P");
    assert_eq!(picture_label(NalUnitType::TrailNut, None, &[I]), "I");
}

/// PicOrderCntVal (8.3.1): MSB 0 at a CLVSS picture (IRAP / GDR with NoOutputBeforeRecoveryFlag
/// 1), ph_poc_msb_cycle_val when present, else from prevTid0Pic with the LSB wrapping either
/// way.
#[test]
fn picture_order_count_follows_8_3_1() {
    // MaxPicOrderCntLsb 16
    assert_eq!(picture_order_count(&ph(9, 0), 16, true, Some(100)), 9);
    let cycle = PictureHeader {
        ph_poc_msb_cycle_present_flag: true,
        ph_poc_msb_cycle_val: 3,
        ..ph(5, 0)
    };
    assert_eq!(picture_order_count(&cycle, 16, true, None), 53);
    assert_eq!(picture_order_count(&cycle, 16, false, Some(2)), 53);
    // wrap forward: prev 14, LSB 1 -> 17; backward: prev 17, LSB 15 -> 15
    assert_eq!(picture_order_count(&ph(1, 0), 16, false, Some(14)), 17);
    assert_eq!(picture_order_count(&ph(15, 0), 16, false, Some(17)), 15);
    assert_eq!(picture_order_count(&ph(6, 0), 16, false, Some(17)), 22);
    // negative POCs
    assert_eq!(picture_order_count(&ph(15, 0), 16, false, Some(0)), -1);
    assert_eq!(picture_order_count(&ph(14, 0), 16, false, Some(-1)), -2);
}

/// The two wrap conditions of 8.3.1 at their boundaries (MaxPicOrderCntLsb 16, half 8):
/// MSB + Max when `prevPicOrderCntLsb - lsb >= Max / 2`, MSB - Max when
/// `lsb - prevPicOrderCntLsb > Max / 2` -- a difference of exactly Max / 2 wraps forward but
/// not backward. A CLVSS picture and ph_poc_msb_cycle_val ignore prevTid0Pic at any difference.
#[test]
fn picture_order_count_wraps_at_exactly_half_forward_and_past_half_backward() {
    let poc = |lsb, prev| picture_order_count(&ph(lsb, 0), 16, false, Some(prev));
    // forward (lsb below prev LSB): 7 no wrap, 8 and 9 wrap
    assert_eq!(poc(2, 9), 2);
    assert_eq!(poc(2, 10), 18);
    assert_eq!(poc(2, 11), 18);
    assert_eq!(poc(2, 32 + 10), 32 + 18);
    // backward (lsb above prev LSB): 7 and 8 no wrap, 9 wraps
    assert_eq!(poc(9, 2), 9);
    assert_eq!(poc(10, 2), 10);
    assert_eq!(poc(11, 2), -5);
    assert_eq!(poc(10, 32 + 2), 32 + 10);
    assert_eq!(poc(11, 32 + 2), 16 + 11);
    // equal LSBs: same MSB
    assert_eq!(poc(2, 32 + 2), 32 + 2);
    // a CLVSS picture: MSB 0 whatever prevTid0Pic is
    for prev in [2, 10, 11, 32 + 2] {
        assert_eq!(picture_order_count(&ph(11, 0), 16, true, Some(prev)), 11);
        assert_eq!(picture_order_count(&ph(2, 0), 16, true, Some(prev)), 2);
    }
    // ph_poc_msb_cycle_val: MSB = cycle * Max whatever prevTid0Pic and CLVSS are
    for cycle in [0u32, 2] {
        let h = PictureHeader {
            ph_poc_msb_cycle_present_flag: true,
            ph_poc_msb_cycle_val: cycle,
            ..ph(11, 0)
        };
        for (clvss, prev) in [(false, Some(2)), (false, Some(32 + 10)), (true, None)] {
            assert_eq!(
                picture_order_count(&h, 16, clvss, prev),
                cycle as i32 * 16 + 11
            );
        }
    }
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

fn nal_units(model: &bitvue_engine::SyntaxModel) -> Vec<&bitvue_engine::SyntaxNode> {
    children(model, &model.root_id)
        .into_iter()
        .filter(|n| n.field_name.starts_with("nal_unit["))
        .collect()
}

/// The IDR of the subpicture clip (128x64, three subpictures, three slices): NAL units with exact
/// 16-bit headers, SPS / PPS / APS / picture header fields, each slice header ending where its
/// data starts, every CTU listed with its coding units (both trees of the dual tree), verified.
#[test]
fn syntax_tree_of_a_verified_picture_lists_every_ctu() {
    let (core, _file) = open_clip("vvc_vtm_128x64_subpics_wpp.266");
    let model = crate::get_frame_syntax(&core, StreamId::A, 0).unwrap();
    assert_eq!(model.nodes[&model.root_id].field_name, "Frame 0");
    assert_eq!(provenances(&model), ["verified"]);
    let nals = nal_units(&model);
    let types: Vec<&str> = nals
        .iter()
        .map(|n| n.value.as_deref().unwrap().split(' ').next().unwrap())
        .collect();
    assert_eq!(
        types,
        [
            "SPS_NUT",
            "PPS_NUT",
            "PREFIX_APS_NUT",
            "PREFIX_APS_NUT",
            "PH_NUT",
            "IDR_N_LP",
            "IDR_N_LP",
            "IDR_N_LP"
        ]
    );
    let mut ctus = 0;
    let mut trees = std::collections::BTreeSet::new();
    for nal in &nals {
        let header = &named(&model, &nal.node_id, "nal_unit_header")[0];
        assert_eq!(header.bit_range.size_bits(), 16);
        assert_eq!(header.bit_range.start_bit, nal.bit_range.start_bit);
        let sizes: Vec<u64> = children(&model, &header.node_id)
            .iter()
            .map(|f| f.bit_range.size_bits())
            .collect();
        assert_eq!(sizes, [1, 1, 6, 5, 3]);
        if let Some(header) = named(&model, &nal.node_id, "slice_header").first() {
            let data = &named(&model, &nal.node_id, "slice_data")[0];
            assert_eq!(header.bit_range.end_bit, data.bit_range.start_bit);
            assert!(header.bit_range.size_bits() > 8);
            assert_eq!(data.bit_range.end_bit, nal.bit_range.end_bit);
            let status = data.value.as_deref().unwrap();
            assert!(
                status
                    .ends_with("every substream ends with its terminating bit where its data ends"),
                "{status}"
            );
            for ctu in children(&model, &data.node_id) {
                assert!(ctu.field_name.starts_with("coding_tree_unit["));
                let cus = children(&model, &ctu.node_id);
                assert!(!cus.is_empty());
                for cu in cus {
                    assert!(cu.field_name.starts_with("coding_unit["));
                    let tree = &named(&model, &cu.node_id, "treeType")[0];
                    trees.insert(tree.value.clone().unwrap());
                    let qp = &named(&model, &cu.node_id, "QpY")[0];
                    assert!(qp.value.as_deref().unwrap().parse::<i32>().is_ok());
                }
                ctus += 1;
            }
        }
        if nal.value.as_deref().unwrap().starts_with("PH_NUT") {
            let ph = &named(&model, &nal.node_id, "picture_header_rbsp")[0];
            assert!(ph.value.is_none(), "{:?}", ph.value);
            assert_eq!(
                named(&model, &ph.node_id, "ph_gdr_or_irap_pic_flag")[0]
                    .value
                    .as_deref(),
                Some("true")
            );
        }
        if nal.value.as_deref().unwrap().starts_with("PREFIX_APS") {
            let aps = &named(&model, &nal.node_id, "adaptation_parameter_set_rbsp")[0];
            let fields = children(&model, &aps.node_id);
            assert_eq!(fields[0].field_name, "aps_params_type");
            assert_eq!(fields[0].bit_range.size_bits(), 3);
            assert_eq!(fields[1].bit_range.size_bits(), 5);
        }
        if nal.value.as_deref().unwrap().starts_with("SPS") {
            let sps = &named(&model, &nal.node_id, "seq_parameter_set_rbsp")[0];
            let width = &named(&model, &sps.node_id, "sps_pic_width_max_in_luma_samples")[0];
            assert_eq!(width.value.as_deref(), Some("128"));
        }
    }
    // every CTU of the 128x64 picture, in CtbSizeY units from the SPS
    let sps = model
        .nodes
        .values()
        .find(|n| n.field_name == "sps_log2_ctu_size_minus5")
        .and_then(|n| n.value.as_deref()?.parse::<u32>().ok())
        .unwrap();
    let ctb = 32u32 << sps;
    assert_eq!(ctus, 128u32.div_ceil(ctb) * 64u32.div_ceil(ctb));
    assert!(
        trees.contains("DUAL_TREE_LUMA") && trees.contains("DUAL_TREE_CHROMA"),
        "{trees:?}"
    );
    assert!(model
        .nodes
        .values()
        .all(|n| n.node_id == model.root_id || n.parent.is_some()));
}

/// An inter picture: coding units list what was coded (MVDs and reference indices of AMVP
/// coding units, the merge flag), never a motion vector.
#[test]
fn syntax_tree_of_an_inter_picture_lists_coded_motion_data() {
    let (core, _file) = open_clip("vvc_vvenc_64x64_cra_rasl.266");
    let model = crate::get_frame_syntax(&core, StreamId::A, 1).unwrap();
    assert_eq!(provenances(&model), ["verified"]);
    let names: std::collections::BTreeSet<&str> = model
        .nodes
        .values()
        .map(|n| n.field_name.as_str())
        .collect();
    assert!(names.contains("general_merge_flag"), "{names:?}");
    assert!(!names.iter().any(|n| n.starts_with("mv_l") || *n == "MvL0"));
    // the AUD and the suffix SEI (decoded picture hash) of the access unit
    let nals = nal_units(&model);
    let first = nals[0];
    assert!(first.value.as_deref().unwrap().starts_with("AUD_NUT"));
    let aud = &named(&model, &first.node_id, "access_unit_delimiter_rbsp")[0];
    let sizes: Vec<u64> = children(&model, &aud.node_id)
        .iter()
        .map(|f| f.bit_range.size_bits())
        .collect();
    assert_eq!(sizes, [1, 3]);
    let last = nals.last().unwrap();
    let sei = &named(&model, &last.node_id, "sei_rbsp (suffix)")[0];
    let message = children(&model, &sei.node_id)[0];
    assert!(message
        .value
        .as_deref()
        .unwrap()
        .starts_with("decoded_picture_hash (132)"));
}

/// A picture with no SPS (or no PPS) in effect: nothing of it can be read, so its tree says
/// `scaffold` and lists no slice data or CTU -- never `verified` by default.
#[test]
fn syntax_tree_of_a_picture_without_parameter_sets_is_scaffold() {
    // (a clip long enough to be told H.266 without its parameter sets)
    let data = clip("vvc_vvenc_64x64_cra_rasl.266");
    for missing in [15u8, 16] {
        let (core, _file) = open_bytes(&filtered(&data, |t, _| t != missing));
        for frame_index in [0, 1] {
            let model = crate::get_frame_syntax(&core, StreamId::A, frame_index).unwrap();
            assert_eq!(provenances(&model), ["scaffold"], "frame {frame_index}");
            assert!(model
                .nodes
                .values()
                .all(|n| !n.field_name.starts_with("coding_") && n.field_name != "slice_data"));
            let refused: Vec<_> = model
                .nodes
                .values()
                .filter(|n| n.field_name == "slice_layer_rbsp")
                .collect();
            assert!(!refused.is_empty());
            assert!(refused.iter().all(|n| n
                .value
                .as_deref()
                .unwrap()
                .starts_with("not decoded: the slice header did not parse")));
        }
    }
}

/// A unit of a layer above 0 in the access unit: listed with its layer, not decoded, and the
/// picture is not verified (only the base layer is walked).
#[test]
fn syntax_tree_lists_layer_units_as_not_decoded() {
    let data = clip("vvc_vvenc_64x64_lowdelay.266");
    let layered = with_layer_one(&data, |t| t == 8);
    let (core, _file) = open_bytes(&layered);
    let model = crate::get_frame_syntax(&core, StreamId::A, 0).unwrap();
    assert!(model.nodes.values().any(|n| n
        .value
        .as_deref()
        .is_some_and(|v| v.ends_with("bytes, layer 1)"))));
    assert!(model.nodes.values().any(|n| n.value.as_deref()
        == Some("not decoded: layer above 0 (only the base layer is analysed)")));
    assert_eq!(provenances(&model), ["unverified"]);
    // the base layer's picture of the next access unit is verified
    let model = crate::get_frame_syntax(&core, StreamId::A, 1).unwrap();
    assert_eq!(provenances(&model), ["verified"]);
}

/// The per-frame input is only for an indexed H.266 stream, and the parameter sets of the
/// first access unit are in effect for later ones.
#[test]
fn frame_picture_refuses_other_streams_and_frames() {
    let (core, _file) = open_clip("hevc_test.hevc");
    assert_eq!(
        crate::vvc_frame_picture(&core, StreamId::A, 0).unwrap_err(),
        "Not an indexed H.266 stream"
    );
    let (core, _file) = open_clip("vvc_vvenc_64x64_lowdelay.266");
    assert!(crate::vvc_frame_picture(&core, StreamId::A, 10)
        .unwrap_err()
        .starts_with("No unit found"));
    let second = crate::vvc_frame_picture(&core, StreamId::A, 1).unwrap();
    assert_eq!(second.parameter_sets.len(), 2, "SPS, PPS");
    assert_eq!(second.access_unit.len(), 1);
    assert_eq!(second.vcl_not_walked(), 0);
}
