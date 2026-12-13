//! Splits an Annex B H.264 / HEVC byte stream into access units (one coded picture each).
//!
//! libavcodec's H.264 and HEVC decoders (used without a parser) take one packet to be one access
//! unit, so a whole file sent as a single packet decodes one picture (#402). This module finds the
//! boundaries the way a stream parser does, from the NAL unit headers alone:
//!
//! - a NAL unit that can only open an access unit (parameter sets, SEI, delimiter) after the
//!   picture's slices starts the next one;
//! - a slice whose "first slice of the picture" marker is set (`first_mb_in_slice == 0` for H.264,
//!   `first_slice_segment_in_pic_flag` for HEVC) starts the next one.

/// Which NAL unit header layout to read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnnexBCodec {
    H264,
    Hevc,
}

/// What a NAL unit means for access unit boundaries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NalRole {
    /// A slice that is the first of its picture.
    FirstSlice,
    /// A slice that continues the picture.
    LaterSlice,
    /// A NAL unit that precedes the slices of its access unit.
    LeadingNonVcl,
    /// Anything else (suffix SEI, end of sequence, ...): stays with the current access unit.
    Other,
}

fn classify(codec: AnnexBCodec, nal: &[u8]) -> NalRole {
    let Some(&b0) = nal.first() else {
        return NalRole::Other;
    };
    match codec {
        AnnexBCodec::H264 => match b0 & 0x1F {
            // VCL units (Table 7-1, Annex A class: 1..=5). Those starting with slice_header()
            // (1, 5 and partition A, 2) open a picture at first_mb_in_slice 0: ue(v) = 1, the
            // top bit of the byte after the header. Partitions B and C (3, 4) start with
            // slice_id and follow the partition A of their slice (7.3.2.9.2, 7.4.1.2.5).
            1 | 2 | 5 if nal.get(1).is_some_and(|b| b & 0x80 != 0) => NalRole::FirstSlice,
            1..=5 => NalRole::LaterSlice,
            // SEI, SPS, PPS, access unit delimiter, prefix NAL, subset SPS.
            6..=9 | 14 | 15 => NalRole::LeadingNonVcl,
            _ => NalRole::Other,
        },
        AnnexBCodec::Hevc => match (b0 >> 1) & 0x3F {
            // first_slice_segment_in_pic_flag is the top bit of the byte after the 2-byte header.
            0..=31 if nal.get(2).is_some_and(|b| b & 0x80 != 0) => NalRole::FirstSlice,
            0..=31 => NalRole::LaterSlice,
            // VPS, SPS, PPS, access unit delimiter, prefix SEI, reserved 41..=44.
            32..=35 | 39 | 41..=44 => NalRole::LeadingNonVcl,
            _ => NalRole::Other,
        },
    }
}

/// Splits `data` into access units. The pieces are consecutive, cover all of `data`, and each
/// begins at a start code (bytes before the first start code stay with the first piece). Data
/// with no start code, or with a single access unit, comes back whole.
pub fn split_access_units(codec: AnnexBCodec, data: &[u8]) -> Vec<&[u8]> {
    let mut units = Vec::new();
    let mut unit_start = 0;
    let mut has_slice = false;

    for nal in bitvue_engine::annex_b::find_nal_ranges(data) {
        let start_code = nal.start_code;
        let role = classify(codec, &data[nal.start..nal.end]);
        let opens_unit = has_slice && matches!(role, NalRole::FirstSlice | NalRole::LeadingNonVcl);
        if opens_unit {
            units.push(&data[unit_start..start_code]);
            unit_start = start_code;
            has_slice = false;
        }
        if matches!(role, NalRole::FirstSlice | NalRole::LaterSlice) {
            has_slice = true;
        }
    }
    units.push(&data[unit_start..]);
    units
}

#[cfg(test)]
mod tests {
    use super::*;

    const SC4: [u8; 4] = [0, 0, 0, 1];
    const SC3: [u8; 3] = [0, 0, 1];

    fn cat(parts: &[&[u8]]) -> Vec<u8> {
        parts.concat()
    }

    // H.264 NAL units (header byte then payload).
    const AUD: [u8; 2] = [0x09, 0xF0];
    const SPS: [u8; 3] = [0x67, 0x42, 0x00];
    const PPS: [u8; 2] = [0x68, 0xCE];
    const SEI: [u8; 2] = [0x06, 0x05];
    const IDR_FIRST: [u8; 3] = [0x65, 0x88, 0x84]; // first_mb_in_slice = 0
    const P_FIRST: [u8; 3] = [0x41, 0x9A, 0x10];
    const P_SECOND_SLICE: [u8; 3] = [0x41, 0x40, 0x10]; // first_mb_in_slice != 0

    #[test]
    fn h264_parameter_sets_open_the_next_unit_and_a_first_slice_closes_the_previous_one() {
        let data = cat(&[
            &SC4, &SPS, &SC4, &PPS, &SC4, &IDR_FIRST, // unit 0
            &SC4, &P_FIRST, // unit 1
            &SC3, &P_FIRST, // unit 2
        ]);
        let units = split_access_units(AnnexBCodec::H264, &data);
        assert_eq!(units.len(), 3);
        assert_eq!(units.concat(), data);
        assert_eq!(units[0], cat(&[&SC4, &SPS, &SC4, &PPS, &SC4, &IDR_FIRST]));
        assert_eq!(units[1], cat(&[&SC4, &P_FIRST]));
        assert_eq!(units[2], cat(&[&SC3, &P_FIRST]));
    }

    #[test]
    fn h264_delimiter_and_sei_start_a_unit_and_later_slices_stay_in_theirs() {
        let data = cat(&[
            &SC4,
            &AUD,
            &SC4,
            &IDR_FIRST,
            &SC4,
            &P_SECOND_SLICE, // unit 0, two slices
            &SC4,
            &AUD,
            &SC4,
            &SEI,
            &SC4,
            &P_FIRST, // unit 1
        ]);
        let units = split_access_units(AnnexBCodec::H264, &data);
        assert_eq!(units.len(), 2);
        assert_eq!(units.concat(), data);
        assert_eq!(
            units[0],
            cat(&[&SC4, &AUD, &SC4, &IDR_FIRST, &SC4, &P_SECOND_SLICE])
        );
        assert_eq!(units[1], cat(&[&SC4, &AUD, &SC4, &SEI, &SC4, &P_FIRST]));
    }

    /// Slice data partitions (#958): a partition A at first_mb_in_slice 0 opens a unit like a
    /// slice; partitions B and C with slice_id 0 (the same top bit) stay in theirs (before, each
    /// opened a unit of its own). Auxiliary slices (19) and slice extensions (20) stay too.
    #[test]
    fn h264_partitions_b_and_c_never_open_a_unit() {
        let a_first: [u8; 3] = [0x42, 0x88, 0x80]; // partition A, first_mb_in_slice 0
        let a_second: [u8; 3] = [0x42, 0x40, 0x80]; // first_mb_in_slice 1
        let b0: [u8; 2] = [0x43, 0x80]; // partition B, slice_id 0
        let c0: [u8; 2] = [0x44, 0x80]; // partition C, slice_id 0
        let c1: [u8; 2] = [0x44, 0x40]; // slice_id 1
        let aux: [u8; 3] = [0x53, 0x88, 0x80]; // nal_unit_type 19 at MB 0
        let ext: [u8; 3] = [0x54, 0x80, 0x80]; // nal_unit_type 20
        let data = cat(&[
            &SC4, &IDR_FIRST, &SC4, &aux, // unit 0
            &SC4, &a_first, &SC4, &b0, &SC4, &c0, &SC4, &a_second, &SC4, &c1, &SC4,
            &ext, // unit 1
            &SC4, &a_first, &SC4, &c0, // unit 2
        ]);
        let units = split_access_units(AnnexBCodec::H264, &data);
        assert_eq!(units.concat(), data);
        assert_eq!(
            units,
            [
                &cat(&[&SC4, &IDR_FIRST, &SC4, &aux])[..],
                &cat(&[
                    &SC4, &a_first, &SC4, &b0, &SC4, &c0, &SC4, &a_second, &SC4, &c1, &SC4, &ext
                ])[..],
                &cat(&[&SC4, &a_first, &SC4, &c0])[..],
            ]
        );
        // partitions B / C at the start: the first unit, which the next partition A closes
        let lead = cat(&[&SC4, &b0, &SC4, &c0, &SC4, &a_first]);
        let units = split_access_units(AnnexBCodec::H264, &lead);
        assert_eq!(units.len(), 2);
        assert_eq!(units[1], cat(&[&SC4, &a_first]));
    }

    #[test]
    fn hevc_units_split_on_parameter_sets_and_first_slice_segments() {
        let vps = [0x40, 0x01, 0x0C];
        let sps = [0x42, 0x01, 0x01];
        let idr_first = [0x26, 0x01, 0xAF]; // IDR_W_RADL, first_slice_segment_in_pic_flag = 1
        let trail_first = [0x02, 0x01, 0xBF];
        let trail_second = [0x02, 0x01, 0x3F]; // flag = 0
        let suffix_sei = [0x50, 0x01, 0x00];
        let data = cat(&[
            &SC4,
            &vps,
            &SC4,
            &sps,
            &SC4,
            &idr_first,
            &SC4,
            &trail_second,
            &SC4,
            &suffix_sei, // 0
            &SC4,
            &trail_first, // 1
            &SC4,
            &trail_first, // 2
        ]);
        let units = split_access_units(AnnexBCodec::Hevc, &data);
        assert_eq!(units.len(), 3);
        assert_eq!(units.concat(), data);
        assert_eq!(
            units[0],
            cat(&[
                &SC4,
                &vps,
                &SC4,
                &sps,
                &SC4,
                &idr_first,
                &SC4,
                &trail_second,
                &SC4,
                &suffix_sei
            ])
        );
        assert_eq!(units[1], cat(&[&SC4, &trail_first]));
    }

    #[test]
    fn zero_bytes_between_start_codes_are_not_a_nal_unit() {
        // HEVC: header `00 00` would read as a TRAIL_N slice; it is just padding, no unit at all
        let data = cat(&[
            &SC4,
            &[0x40, 0x01, 0x0C],
            &SC3,
            &[0, 0, 0],
            &SC4,
            &[0x26, 0x01, 0x80],
        ]);
        let units = split_access_units(AnnexBCodec::Hevc, &data);
        assert_eq!(units.concat(), data);
        assert_eq!(units.len(), 1);
        // a unit is never opened by trailing zero bytes of the one before it
        let data = cat(&[
            &SC4,
            &[0x26, 0x01, 0x80],
            &[0, 0],
            &SC4,
            &[0x40, 0x01, 0x0C],
        ]);
        let units = split_access_units(AnnexBCodec::Hevc, &data);
        assert_eq!(units.len(), 2);
        assert_eq!(units[1], cat(&[&SC4, &[0x40, 0x01, 0x0C]]));
    }

    #[test]
    fn data_without_a_start_code_or_with_one_unit_comes_back_whole() {
        for data in [&[][..], &[1, 2, 3][..], &[0, 0, 1][..]] {
            for codec in [AnnexBCodec::H264, AnnexBCodec::Hevc] {
                assert_eq!(split_access_units(codec, data), vec![data]);
            }
        }
        let one = cat(&[&SC4, &SPS, &SC4, &PPS, &SC4, &IDR_FIRST]);
        assert_eq!(split_access_units(AnnexBCodec::H264, &one), vec![&one[..]]);
    }

    #[test]
    fn bytes_before_the_first_start_code_stay_with_the_first_unit() {
        let data = cat(&[&[0xAA, 0xBB], &SC4, &IDR_FIRST, &SC4, &P_FIRST]);
        let units = split_access_units(AnnexBCodec::H264, &data);
        assert_eq!(units.len(), 2);
        assert_eq!(units[0], cat(&[&[0xAA, 0xBB], &SC4, &IDR_FIRST]));
    }

    #[test]
    fn the_real_clips_split_into_one_unit_per_picture() {
        for (codec, file, pictures) in [
            (AnnexBCodec::H264, "avc_test.h264", 30),
            (AnnexBCodec::Hevc, "hevc_test.hevc", 30),
            (AnnexBCodec::H264, "sample_h264.264", 60),
        ] {
            let path = format!("{}/../../test_data/{file}", env!("CARGO_MANIFEST_DIR"));
            let data = std::fs::read(&path).unwrap();
            let units = split_access_units(codec, &data);
            assert_eq!(units.len(), pictures, "{file}");
            assert_eq!(
                units.concat(),
                data,
                "{file}: the pieces cover the file exactly"
            );
        }
    }

    /// An empty NAL unit has no header to read: it opens nothing.
    #[test]
    fn an_empty_nal_unit_is_other() {
        assert_eq!(classify(AnnexBCodec::H264, &[]), NalRole::Other);
        assert_eq!(classify(AnnexBCodec::Hevc, &[]), NalRole::Other);
    }

    /// A slice header byte without the "first slice" bit is a later slice; with it, one byte
    /// short of the marker (the header alone) is a later slice too.
    #[test]
    fn the_first_slice_marker_needs_its_byte() {
        assert_eq!(classify(AnnexBCodec::H264, &[0x65]), NalRole::LaterSlice);
        assert_eq!(
            classify(AnnexBCodec::H264, &[0x65, 0x80]),
            NalRole::FirstSlice
        );
        assert_eq!(
            classify(AnnexBCodec::H264, &[0x65, 0x7F]),
            NalRole::LaterSlice
        );
        assert_eq!(
            classify(AnnexBCodec::Hevc, &[0x26, 0x01]),
            NalRole::LaterSlice
        );
        assert_eq!(
            classify(AnnexBCodec::Hevc, &[0x26, 0x01, 0x80]),
            NalRole::FirstSlice
        );
        // HEVC VCL ends at type 31, H.264 at 5
        assert_eq!(
            classify(AnnexBCodec::Hevc, &[31 << 1, 1, 0x80]),
            NalRole::FirstSlice
        );
        assert_eq!(
            classify(AnnexBCodec::Hevc, &[32 << 1, 1, 0x80]),
            NalRole::LeadingNonVcl
        );
        assert_eq!(
            classify(AnnexBCodec::Hevc, &[40 << 1, 1, 0x80]),
            NalRole::Other
        );
        assert_eq!(
            classify(AnnexBCodec::H264, &[0x06, 0x80]),
            NalRole::LeadingNonVcl
        );
        assert_eq!(classify(AnnexBCodec::H264, &[0x0A, 0x80]), NalRole::Other);
    }

    mod properties {
        use super::*;
        use proptest::prelude::*;

        /// A stream of NAL units (start code length, header bytes) from a small alphabet that
        /// reaches every role of both codecs.
        fn stream() -> impl Strategy<Value = Vec<u8>> {
            let nal = (
                prop::bool::ANY,
                prop::sample::select(vec![
                    vec![0x65, 0x88],
                    vec![0x41, 0x9A],
                    vec![0x41, 0x1A],
                    vec![0x67, 0x42],
                    vec![0x68, 0xCE],
                    vec![0x09, 0xF0],
                    vec![0x0C, 0xFF],
                    vec![0x26, 0x01, 0xAF],
                    vec![0x02, 0x01, 0x2F],
                    vec![0x40, 0x01, 0x0C],
                    vec![0x4E, 0x01, 0x05],
                    vec![0x50, 0x01, 0x80],
                ]),
            );
            (
                prop::collection::vec(any::<u8>(), 0..3),
                prop::collection::vec(nal, 0..12),
            )
                .prop_map(|(lead, nals)| {
                    let mut data = lead;
                    for (long, header) in nals {
                        data.extend_from_slice(if long { &SC4 } else { &SC3 });
                        data.extend(header);
                    }
                    data
                })
        }

        proptest! {
            /// The pieces cover the data exactly, every piece after the first starts at a start
            /// code, and a piece split again is itself (each holds one access unit).
            #[test]
            fn pieces_cover_the_data_and_do_not_split_again(
                data in stream(),
                hevc in prop::bool::ANY,
            ) {
                let codec = if hevc { AnnexBCodec::Hevc } else { AnnexBCodec::H264 };
                let units = split_access_units(codec, &data);
                prop_assert!(!units.is_empty());
                prop_assert_eq!(units.concat(), data.clone());
                for unit in &units[1..] {
                    prop_assert!(unit.starts_with(&SC3) || unit.starts_with(&SC4));
                }
                for unit in &units {
                    prop_assert_eq!(split_access_units(codec, unit), vec![*unit]);
                }
            }
        }
    }
}
