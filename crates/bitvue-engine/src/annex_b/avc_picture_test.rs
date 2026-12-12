use super::*;

const IDR: u8 = 0x65;
const P: u8 = 0x41; // nal_ref_idc 2
const P3: u8 = 0x61; // nal_ref_idc 3
const B: u8 = 0x01; // nal_ref_idc 0
const MB0: u8 = 0x88; // first_mb_in_slice 0
const MB_N: u8 = 0x28; // first_mb_in_slice != 0 (first bit 0)

fn feed(units: &[&[u8]]) -> Vec<Option<bool>> {
    let mut boundary = AvcPictureBoundary::default();
    units.iter().map(|u| boundary.push(u)).collect()
}

/// H.264 clips of test_data and their pictures: `ffprobe -count_frames -show_entries
/// stream=nb_read_frames`, except the ASO clip, which FFmpeg splits at every first_mb_in_slice 0
/// slice into 16 frames; it holds the 8 pictures of the ordered clip (test_data/README.md).
pub(crate) const AVC_CLIPS: [(&str, usize); 10] = [
    ("avc_test.h264", 30),
    ("avc_x264_33x17_444.h264", 3),
    ("avc_x264_34x18_420_10bit.h264", 3),
    ("avc_x264_34x18_422.h264", 3),
    ("avc_x264_baseline_aso_64x64.h264", 8),
    ("avc_x264_baseline_slices4_64x64.h264", 8),
    ("avc_x264_mmco5_poc0_64x32.h264", 30),
    ("avc_x264_mmco5_poc2_64x32.h264", 15),
    ("avc_x264_slices4_mbaff_64x128.h264", 12),
    ("sample_h264.264", 60),
];

#[test]
fn every_h264_clip_has_the_pictures_ffprobe_counts() {
    for (name, pictures) in AVC_CLIPS {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../test_data")
            .join(name);
        let data = std::fs::read(path).unwrap();
        assert_eq!(count_avc_pictures(&data), pictures, "{name}");
    }
}

#[test]
fn slices_of_a_picture_after_its_first_join_it() {
    let got = feed(&[
        &[IDR, MB0],
        &[IDR, MB_N],
        &[IDR, MB_N],
        &[IDR, MB_N],
        &[P, MB0],
        &[P, MB_N],
    ]);
    assert_eq!(
        got,
        [true, false, false, false, true, false].map(Some).to_vec()
    );
}

#[test]
fn a_second_slice_at_macroblock_0_starts_a_picture() {
    // same type, same nal_ref_idc: only the slice at 0 tells the pictures apart
    let got = feed(&[&[B, MB0], &[B, MB_N], &[B, MB0], &[B, MB0]]);
    assert_eq!(got, [true, false, true, true].map(Some).to_vec());
}

#[test]
fn idr_pic_flag_or_reference_changes_start_a_picture_anywhere() {
    // IDR -> non-IDR, non-IDR -> IDR, at a slice that is not at 0
    let got = feed(&[&[IDR, MB0], &[P, MB_N], &[IDR, MB_N]]);
    assert_eq!(got, [true, true, true].map(Some).to_vec());
    // nal_ref_idc 2 -> 3 is the same picture, 2 -> 0 and 0 -> 3 are not
    let got = feed(&[&[P, MB0], &[P3, MB_N], &[B, MB_N], &[P3, MB_N]]);
    assert_eq!(got, [true, false, true, true].map(Some).to_vec());
    // nal_ref_idc 1 is a reference too
    let got = feed(&[&[0x21, MB0], &[P, MB_N], &[B, MB_N], &[0x21, MB_N]]);
    assert_eq!(got, [true, false, true, true].map(Some).to_vec());
}

/// Arbitrary slice order: the picture counts once, whichever slice is first.
#[test]
fn slices_in_arbitrary_order_count_one_picture() {
    let got = feed(&[
        &[P, MB_N],
        &[P, MB0],
        &[P, MB_N],
        // next picture, slice at 0 in the middle
        &[P, MB_N],
        &[P, MB0],
        &[P, MB_N],
    ]);
    // the first slice of the stream starts a picture; the next picture starts at its slice at 0
    assert_eq!(
        got,
        [true, false, false, false, true, false].map(Some).to_vec()
    );
}

#[test]
fn an_access_unit_delimiter_starts_the_next_picture_at_its_first_slice() {
    let aud: &[u8] = &[0x09, 0xF0];
    let got = feed(&[
        aud,
        &[P, MB_N],
        &[P, MB0], // same picture: the delimiter opened it
        aud,
        &[P, MB_N],
        &[P, MB0],
        &[P, MB0], // a second slice at 0 without a delimiter
    ]);
    assert_eq!(
        got,
        [
            None,
            Some(true),
            Some(false),
            None,
            Some(true),
            Some(false),
            Some(true)
        ]
    );
}

#[test]
fn data_partitions() {
    let a: &[u8] = &[0x42, MB0];
    let a_n: &[u8] = &[0x42, MB_N];
    let b: &[u8] = &[0x43, 0x80];
    let c: &[u8] = &[0x44, 0x80];
    // A starts the picture; B and C join it; a second A at 0 starts the next
    let got = feed(&[a, b, c, a_n, b, a, c]);
    assert_eq!(
        got,
        [true, false, false, false, false, true, false]
            .map(Some)
            .to_vec()
    );
    // B or C with nothing before (A lost, or the stream cut): a picture of their own
    assert_eq!(feed(&[b, c, a_n]), [true, false, false].map(Some).to_vec());
    // ... also right after a delimiter
    assert_eq!(feed(&[a, &[0x09, 0xF0], c]), [Some(true), None, Some(true)]);
    // a partition A of a non-reference slice after a reference one
    assert_eq!(feed(&[a, &[0x02, MB_N]]), [true, true].map(Some).to_vec());
}

#[test]
fn units_that_are_not_slices_are_skipped() {
    for t in (0..=31u8).filter(|t| !matches!(t, 1..=5 | 9)) {
        let mut boundary = AvcPictureBoundary::default();
        assert_eq!(boundary.push(&[0x60 | t, MB0]), None, "{t}");
        // and change nothing: the slice after is the first of the stream
        assert_eq!(boundary.push(&[P, MB_N]), Some(true), "{t}");
        assert_eq!(boundary.push(&[0x60 | t, MB0]), None, "{t}");
        assert_eq!(boundary.push(&[P, MB_N]), Some(false), "{t}");
    }
    assert_eq!(AvcPictureBoundary::default().push(&[]), None);
}

/// A slice NAL unit with no byte after its header has no first_mb_in_slice to read: not at 0.
#[test]
fn a_slice_of_one_byte_is_not_at_macroblock_0() {
    let got = feed(&[&[P, MB0], &[P], &[P], &[P, MB0]]);
    assert_eq!(got, [true, false, false, true].map(Some).to_vec());
    assert_eq!(feed(&[&[P], &[P, MB0]]), [true, false].map(Some).to_vec());
}

/// first_mb_in_slice is ue(v): 0 is the single bit 1, any other value starts with a 0 bit.
#[test]
fn first_mb_in_slice_0_is_the_first_bit() {
    for byte in 0..=255u8 {
        let got = feed(&[&[P, byte], &[P, byte]]);
        assert_eq!(got[1], Some(byte >= 0x80), "{byte:02x}");
    }
}

#[test]
fn count_avc_pictures_reads_byte_streams() {
    assert_eq!(count_avc_pictures(&[]), 0);
    assert_eq!(count_avc_pictures(&[0, 0, 1, 0x67, 0x42]), 0);
    let data = [
        0, 0, 0, 1, IDR, MB0, 0xAA, //
        0, 0, 1, IDR, MB_N, 0xAA, //
        0, 0, 1, P, MB0, 0, 0, // trailing zero bytes
        0, 0, 0, 1, P, MB_N,
    ];
    assert_eq!(count_avc_pictures(&data), 2);
}
