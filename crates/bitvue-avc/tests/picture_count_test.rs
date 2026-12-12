//! Every H.264 frame count is a picture count (#966): `frames::pictures`, `parse_avc_quick` and
//! the byte-level rule of the index scans (`bitvue_engine::annex_b::AvcPictureBoundary`) on the
//! test clips against FFmpeg, against each other, and under edits that keep the pictures (cut at
//! a NAL unit, delimiters added, SEI removed, slices reordered).

use bitvue_avc::{frames::pictures, parse_avc, parse_avc_quick};
use bitvue_engine::annex_b::{count_avc_pictures, find_nal_ranges, AvcPictureBoundary};
use proptest::prelude::*;

fn clip(name: &str) -> Vec<u8> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test_data");
    std::fs::read(root.join(name)).unwrap_or_else(|e| panic!("{name}: {e}"))
}

/// (clip, pictures, IDR pictures): `ffprobe -count_frames -show_entries stream=nb_read_frames`
/// and the frames ffprobe flags key_frame. The ASO clip FFmpeg splits at each first_mb_in_slice
/// 0 slice (16 frames, 3 key); it holds the 8 pictures (2 IDR) of the ordered clip
/// (test_data/README.md).
const CLIPS: [(&str, usize, usize); 10] = [
    ("avc_test.h264", 30, 1),
    ("avc_x264_33x17_444.h264", 3, 1),
    ("avc_x264_34x18_420_10bit.h264", 3, 1),
    ("avc_x264_34x18_422.h264", 3, 1),
    ("avc_x264_baseline_aso_64x64.h264", 8, 2),
    ("avc_x264_baseline_slices4_64x64.h264", 8, 2),
    ("avc_x264_mmco5_poc0_64x32.h264", 30, 1),
    ("avc_x264_mmco5_poc2_64x32.h264", 15, 1),
    ("avc_x264_slices4_mbaff_64x128.h264", 12, 1),
    ("sample_h264.264", 60, 1),
];

#[test]
fn every_clip_has_ffprobe_s_pictures() {
    for (name, want, idr) in CLIPS {
        let data = clip(name);
        let stream = parse_avc(&data).unwrap();
        assert_eq!(pictures(&stream).len(), want, "{name}");
        let quick = parse_avc_quick(&data).unwrap();
        assert_eq!((quick.frame_count, quick.idr_count), (want, idr), "{name}");
        assert_eq!(stream.frame_count(), want, "{name}");
        assert_eq!(count_avc_pictures(&data), want, "{name}");
    }
}

/// The NAL unit indices where each picture starts, by the full rule and by the byte-level one.
fn starts(data: &[u8]) -> (Vec<usize>, Vec<usize>) {
    let stream = parse_avc(data).unwrap();
    let full = pictures(&stream).iter().map(|p| p.nal_units[0]).collect();
    let mut boundary = AvcPictureBoundary::default();
    let raw = find_nal_ranges(data)
        .iter()
        .enumerate()
        .filter(|(_, u)| boundary.push(&data[u.start..u.end]) == Some(true))
        .map(|(i, _)| i)
        .collect();
    (full, raw)
}

/// The byte-level rule starts pictures where the full one does, except in arbitrary slice
/// order, where it starts them at their slice at macroblock 0 (and counts them right).
#[test]
fn the_byte_level_rule_starts_pictures_where_the_full_rule_does() {
    for (name, ..) in CLIPS {
        let (full, raw) = starts(&clip(name));
        if name.contains("aso") {
            assert_eq!(raw.len(), full.len(), "{name}");
            assert_ne!(raw, full, "{name}: the reordered pictures start elsewhere");
        } else {
            assert_eq!(raw, full, "{name}");
        }
    }
}

/// A picture with 4 slices is one picture of 4 VCL NAL units, offset at its first slice.
#[test]
fn a_picture_of_four_slices() {
    let data = clip("avc_x264_baseline_slices4_64x64.h264");
    let stream = parse_avc(&data).unwrap();
    let pics = pictures(&stream);
    assert!(pics.iter().all(|p| p.nal_units.len() == 4));
    assert_eq!(pics[0].offset(&stream), 668);
    assert_eq!(pics[1].size(&stream), 260);
    assert_eq!(
        pics.iter().map(|p| p.is_idr).collect::<Vec<_>>(),
        [true, false, false, false, true, false, false, false]
    );
    assert!(pics.iter().all(|p| p.is_ref && p.first_slice.is_some()));
}

#[test]
fn quick_info_of_nothing() {
    let quick = parse_avc_quick(&[]).unwrap();
    assert_eq!(
        (quick.nal_count, quick.frame_count, quick.idr_count),
        (0, 0, 0)
    );
    assert_eq!((quick.width, quick.profile), (None, None));
    // parameter sets only
    let data = clip("avc_x264_baseline_slices4_64x64.h264");
    let first_slice = find_nal_ranges(&data)[3].start_code;
    let quick = parse_avc_quick(&data[..first_slice]).unwrap();
    assert_eq!(
        (quick.sps_count, quick.pps_count, quick.frame_count),
        (1, 1, 0)
    );
    assert_eq!((quick.width, quick.height), (Some(64), Some(64)));
    assert_eq!((quick.profile, quick.level), (Some(66), Some(10)));
}

/// The clip's NAL units, start codes included.
fn units(data: &[u8]) -> Vec<Vec<u8>> {
    find_nal_ranges(data)
        .iter()
        .map(|u| data[u.start_code..u.end].to_vec())
        .collect()
}

/// Cut after any NAL unit, the stream has the pictures that started before the cut.
#[test]
fn a_stream_cut_after_a_nal_unit_has_the_pictures_begun_before_it() {
    for (name, ..) in CLIPS {
        let data = clip(name);
        let (full, raw) = starts(&data);
        let all = units(&data);
        for k in 0..=all.len() {
            let prefix = all[..k].concat();
            let begun = |s: &[usize]| s.iter().filter(|&&i| i < k).count();
            let quick = parse_avc_quick(&prefix).unwrap().frame_count;
            assert_eq!(quick, begun(&full), "{name}[..{k}]");
            assert_eq!(count_avc_pictures(&prefix), begun(&raw), "{name}[..{k}]");
        }
    }
}

/// NAL units, start codes included.
type Units = Vec<Vec<u8>>;

/// Each picture of the 4-slice clip: the NAL units before it, and its 4 slice NAL units.
fn picture_groups() -> Vec<(Units, Units)> {
    let data = clip("avc_x264_baseline_slices4_64x64.h264");
    let stream = parse_avc(&data).unwrap();
    let all = units(&data);
    let mut groups = Vec::new();
    let mut next = 0;
    for p in pictures(&stream) {
        let first = p.nal_units[0];
        let last = *p.nal_units.last().unwrap();
        groups.push((all[next..first].to_vec(), all[first..=last].to_vec()));
        next = last + 1;
    }
    groups
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 256, failure_persistence: None, ..Default::default() })]

    /// Reorder the slices of every picture, add an access unit delimiter before any picture,
    /// drop the SEI: still 8 pictures, each the same 4 NAL units, by the full rule and the
    /// quick count; the byte-level rule counts 8 too.
    #[test]
    fn edits_that_keep_the_pictures_keep_the_count(
        orders in prop::collection::vec(Just([0usize, 1, 2, 3]).prop_shuffle(), 8),
        auds in prop::collection::vec(any::<bool>(), 8),
        drop_sei in any::<bool>(),
    ) {
        let mut data = Vec::new();
        let mut want = Vec::new();
        for (((before, slices), order), aud) in picture_groups().iter().zip(&orders).zip(&auds) {
            for unit in before {
                let header = unit[unit.iter().position(|&b| b == 1).unwrap() + 1];
                if !(drop_sei && header & 0x1F == 6) {
                    data.extend(unit);
                }
            }
            if *aud {
                data.extend([0, 0, 0, 1, 0x09, 0xF0]);
            }
            let mut set: Vec<Vec<u8>> = Vec::new();
            for &i in order {
                data.extend(&slices[i]);
                set.push(slices[i].clone());
            }
            set.sort();
            want.push(set);
        }
        let stream = parse_avc(&data).unwrap();
        let got: Vec<Vec<Vec<u8>>> = pictures(&stream)
            .iter()
            .map(|p| {
                let mut set: Vec<Vec<u8>> = p
                    .nal_units
                    .iter()
                    .map(|&i| {
                        let n = &stream.nal_units[i];
                        data[n.offset..n.offset + n.size].to_vec()
                    })
                    .collect();
                set.sort();
                set
            })
            .collect();
        prop_assert_eq!(got, want);
        prop_assert_eq!(parse_avc_quick(&data).unwrap().frame_count, 8);
        prop_assert_eq!(count_avc_pictures(&data), 8);
    }
}

bitvue_test_alloc::install!();
