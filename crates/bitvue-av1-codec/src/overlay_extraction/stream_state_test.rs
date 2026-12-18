//! `StreamDecodeState::decode_next` over whole fixture streams: after every frame the state it
//! leaves behind (slot contents, order hints, saved CDFs, motion fields, symbol trace and decoded
//! units) is folded into one pinned FNV-1a hash per stream.
//! Re-pinned for #1130: the hashes changed only by the DecodeOutcome field renames
//! (superblocks_* -> units_*, padding_conformant -> end_conformant); with the old names put
//! back in the Debug text every stream gives the previous hash.

use super::*;
use crate::obu::{ObuIterator, ObuType};

fn fnv(hash: &mut u64, bytes: &[u8]) {
    for b in bytes {
        *hash ^= u64::from(*b);
        *hash = hash.wrapping_mul(0x100000001b3);
    }
}

/// The first sequence header OBU of the stream, parsed, and its raw bytes.
fn sequence_of(packets: &[crate::ivf::IvfFrame]) -> (SequenceHeader, Vec<u8>) {
    for packet in packets {
        let mut iter = ObuIterator::new(&packet.data);
        while let Some(Ok(found)) = iter.next_obu_with_offset() {
            if found.obu.header.obu_type == ObuType::SequenceHeader {
                let raw = packet.data[found.offset..found.offset + found.consumed].to_vec();
                return (
                    crate::parse_sequence_header(&found.obu.payload).unwrap(),
                    raw,
                );
            }
        }
    }
    panic!("stream has no sequence header");
}

/// Folds what `state` holds into `hash`: per slot the identity group of its frame, its order
/// hint, whether it has a motion field and its saved CDFs.
fn fold_state(hash: &mut u64, state: &StreamDecodeState) {
    let mut seen: Vec<*const ParsedFrame> = Vec::new();
    for slot in 0..8u8 {
        let group = match &state.slots[usize::from(slot)] {
            Some(frame) => {
                let ptr = Arc::as_ptr(frame);
                let at = seen.iter().position(|p| *p == ptr).unwrap_or_else(|| {
                    seen.push(ptr);
                    seen.len() - 1
                });
                at as i64
            }
            None => -1,
        };
        fnv(hash, &group.to_le_bytes());
        fnv(
            hash,
            &state.motion.ref_state.ref_order_hint()[usize::from(slot)].to_le_bytes(),
        );
        fnv(hash, &[state.motion.has_motion_field(slot) as u8]);
        fnv(
            hash,
            format!("{:?}", state.motion.saved_cdf(slot)).as_bytes(),
        );
    }
}

fn run(ivf: &[u8], max_frames: usize) -> (u64, usize) {
    let (_hdr, packets) = crate::ivf::parse_ivf_frames(ivf).unwrap();
    let (seq, seq_bytes) = sequence_of(&packets);
    let mut state = StreamDecodeState::new();
    let mut hash = 0xcbf29ce484222325u64;
    let mut decoded = 0;
    'stream: for packet in &packets {
        let units = frame_units(&packet.data, seq.reduced_still_picture_header);
        for unit in &units {
            if decoded == max_frames {
                break 'stream;
            }
            let obu_data = [seq_bytes.as_slice(), unit.as_slice()].concat();
            let frame = state.decode_next(&obu_data, &seq).unwrap();
            decoded += 1;
            fnv(&mut hash, &[frame.refresh_frame_flags]);
            fnv(&mut hash, &frame.order_hint.to_le_bytes());
            fnv(
                &mut hash,
                crate::debug_without_cost_fields(&frame.decoded).as_bytes(),
            );
            fnv(&mut hash, format!("{:?}", state.last_trace).as_bytes());
            fold_state(&mut hash, &state);
        }
        if units.is_empty() {
            let obu_data = [seq_bytes.as_slice(), packet.data.as_slice()].concat();
            state.skip_unit(&obu_data).unwrap();
            fold_state(&mut hash, &state);
        }
    }
    (hash, decoded)
}

macro_rules! stream_case {
    ($name:ident, $file:literal, $frames:expr, $hash:expr) => {
        #[test]
        fn $name() {
            let data = include_bytes!(concat!("../../../../test_data/", $file));
            let (hash, decoded) = run(data, $frames);
            assert_eq!(decoded, $frames, "fixture has enough frames");
            assert_eq!(hash, $hash);
        }
    };
}

stream_case!(
    av1_test_stream_state,
    "av1_test.ivf",
    10,
    2851967866402586379
);
stream_case!(
    aomenc_stream_state,
    "av1_aomenc_testsrc2.ivf",
    8,
    8103223991807914437
);
stream_case!(
    rav1e_stream_state,
    "av1_rav1e_testsrc2.ivf",
    8,
    16371909556977644315
);
stream_case!(
    svtav1_stream_state,
    "av1_svtav1_testsrc2.ivf",
    8,
    15650772399263750120
);
stream_case!(
    aomenc_tiles_stream_state,
    "av1_aomenc_tiles5.ivf",
    4,
    1444461304695643114
);

#[test]
fn quantizer_category_steps_up_just_above_20_60_and_120() {
    let cats: Vec<u8> = [i16::MIN, 0, 20, 21, 60, 61, 120, 121, 255]
        .into_iter()
        .map(quantizer_category)
        .collect();
    assert_eq!(cats, [0, 0, 0, 1, 1, 2, 2, 3, 3]);
}

/// `test_data/av1_fuzz_oversized_frame.ivf` (5.6 KB, minimized from a `stream_analysis` fuzz
/// input that was itself a mutation of our own clips): one key frame whose sequence header allows
/// 65536 x 65536 and whose frame is 65536 x 65536. It is past the decode limit, so it is not
/// decoded; its saved motion field used to be sized by the declared extent anyway (3 GB, 455 ms).
/// The test binaries run under a 1 GiB live-heap cap that aborts the process, so going back to
/// the old sizing fails this test.
#[test]
fn frames_past_the_decode_limit_are_not_decoded_and_save_no_motion_field() {
    const CLIP: &[u8] = include_bytes!("../../../../test_data/av1_fuzz_oversized_frame.ivf");
    let mut analyzer = crate::overlay_extraction::StreamAnalyzer::with_limits(CLIP, 2, 2).unwrap();
    let mut oversized = 0;
    for index in 0..analyzer.frame_count() {
        let frame = analyzer.analyze(index).unwrap();
        let dims = frame.dimensions;
        if !frame_within_decode_limit(&dims) {
            oversized += 1;
            let decoded = frame.decoded.as_ref().expect("the frame has tile data");
            assert!(decoded.units.is_empty(), "frame {index} was decoded");
        }
    }
    assert_eq!(oversized, 1, "the clip no longer has its oversized frame");
}

#[test]
fn the_decode_limit_is_level_6_3s_max_pic_size() {
    use crate::overlay_extraction::parser::FrameDimensions;
    let dims = |width, height| FrameDimensions {
        width,
        height,
        ..Default::default()
    };
    assert!(frame_within_decode_limit(&dims(16384, 2176))); // exactly 35,651,584
    assert!(!frame_within_decode_limit(&dims(16384, 2177)));
    assert!(!frame_within_decode_limit(&dims(65536, 65536)));
    assert!(frame_within_decode_limit(&dims(0, 0)));
}

const MODEL_CLIP: &[u8] = include_bytes!("../../../../test_data/av1_aomenc_decoder_model.ivf");

/// An OBU with a size field and no extension.
fn obu(obu_type: u8, payload: &[u8]) -> Vec<u8> {
    let mut out = vec![(obu_type << 3) | 0b10];
    out.extend(crate::encode_uleb128(payload.len() as u64));
    out.extend_from_slice(payload);
    out
}

/// A frame without tile data (here: only a sequence header) is returned as parsed and leaves the
/// state as it was: no slot is filled, nothing is decoded.
#[test]
fn a_unit_without_tile_data_is_returned_undecoded() {
    let (_, packets) = crate::ivf::parse_ivf_frames(MODEL_CLIP).unwrap();
    let (seq, seq_obu) = sequence_of(&packets);
    let mut state = StreamDecodeState::new();
    let frame = state.decode_next(&seq_obu, &seq).unwrap();
    assert!(!frame.has_tile_data());
    assert!(frame.decoded.is_none());
    assert!(state.slots.iter().all(Option::is_none));
    // the first real frame still decodes from the untouched state
    let frame = state.decode_next(&packets[0].data, &seq).unwrap();
    assert!(frame.decoded.as_ref().is_some_and(|d| !d.units.is_empty()));
}

/// `show_existing_frame` of a slot no frame has filled yet: there is nothing to show, so the
/// header's own (tile-less) frame is the answer; showing a filled slot gives that slot's frame.
#[test]
fn showing_an_empty_slot_gives_the_header_itself() {
    let (_, packets) = crate::ivf::parse_ivf_frames(MODEL_CLIP).unwrap();
    let (seq, seq_obu) = sequence_of(&packets);
    // show_existing_frame = 1, frame_to_show_map_idx = 3; the clip's decoder model makes the
    // header carry a frame_presentation_time (10 bits) after it
    let mut unit = seq_obu.clone();
    unit.extend(obu(3, &[0b1011_0000, 0, 0]));
    let mut state = StreamDecodeState::new();
    let shown = state.skip_unit(&unit).unwrap();
    assert_eq!(shown.show_existing_slot, Some(3));
    assert!(!shown.has_tile_data());

    // once frame 0 (a key frame refreshing every slot) is in, slot 3 shows it
    let key = state.decode_next(&packets[0].data, &seq).unwrap();
    assert!(key.key_frame && key.refresh_frame_flags == 0xFF);
    let shown = state.skip_unit(&unit).unwrap();
    assert!(Arc::ptr_eq(&shown, &key));
}

/// A frame past the decode limit is not decoded, so there is no motion field to project into:
/// no temporal candidates, whatever the frame asks for.
#[test]
fn a_frame_past_the_decode_limit_gets_no_temporal_candidates() {
    let state = StreamDecodeState::new();
    let mut parsed = ParsedFrame::parse(&[]).unwrap();
    parsed.use_ref_frame_mvs = true;
    parsed.ref_frame_idx = Some([0; 7]);
    let hints = OrderHints {
        enabled: true,
        bits: 7,
        slots: [0; 8],
    };
    parsed.dimensions.width = 64;
    parsed.dimensions.height = 64;
    assert!(state.temporal_candidates(&parsed, &hints).is_some());
    parsed.dimensions.width = 16384;
    parsed.dimensions.height = 2177;
    assert!(state.temporal_candidates(&parsed, &hints).is_none());
    // nor without use_ref_frame_mvs or reference indices
    parsed.dimensions.width = 64;
    parsed.dimensions.height = 64;
    parsed.use_ref_frame_mvs = false;
    assert!(state.temporal_candidates(&parsed, &hints).is_none());
    parsed.use_ref_frame_mvs = true;
    parsed.ref_frame_idx = None;
    assert!(state.temporal_candidates(&parsed, &hints).is_none());
}

/// Tile data that the decoder refuses (a frame past the decode limit) is no analysis data: the
/// provenance is scaffold, as for a frame without tile data.
#[test]
fn a_frame_whose_tile_is_refused_is_a_scaffold() {
    use crate::overlay_extraction::{frame_provenance, Provenance};
    let mut parsed = ParsedFrame::parse(&[]).unwrap();
    assert_eq!(
        frame_provenance(&parsed),
        Provenance::Scaffold,
        "no tile data"
    );
    parsed.tile_data = Arc::from([0x55u8; 32]);
    parsed.dimensions.width = 16384;
    parsed.dimensions.height = 2177;
    parsed.dimensions.sb_cols = 256;
    parsed.dimensions.sb_rows = 35;
    assert!(super::super::cu_parser::parse_coding_units_checked(&parsed).is_err());
    assert_eq!(frame_provenance(&parsed), Provenance::Scaffold);
}

/// The analyzer's sequence header is the stream's, and a frame's superblock size follows it.
#[test]
fn the_analyzer_reports_the_streams_sequence_header() {
    const SB128: &[u8] = include_bytes!("../../../../test_data/av1_aomenc_128x128_444_sb128.ivf");
    for (clip, sb) in [(SB128, 128), (MODEL_CLIP, 64)] {
        let (_, packets) = crate::ivf::parse_ivf_frames(clip).unwrap();
        let (seq, _) = sequence_of(&packets);
        let mut analyzer = crate::overlay_extraction::StreamAnalyzer::new(clip).unwrap();
        assert_eq!(
            format!("{:?}", analyzer.sequence_header()),
            format!("{seq:?}")
        );
        assert_eq!(analyzer.analyze(0).unwrap().sb_size(), sb);
    }
}

/// #1100: a frame the stream decode refuses (here past the decode limit) has nothing decoded, so
/// its provenance is scaffold, as on the stateless path; the stream path reports unverified.
#[test]
#[ignore = "#1100: a frame the stream decode refuses is reported unverified, not scaffold"]
fn a_frame_the_stream_decode_refuses_is_a_scaffold() {
    use crate::overlay_extraction::{frame_provenance, Provenance};
    const CLIP: &[u8] = include_bytes!("../../../../test_data/av1_fuzz_oversized_frame.ivf");
    let mut analyzer = crate::overlay_extraction::StreamAnalyzer::with_limits(CLIP, 2, 2).unwrap();
    let frame = analyzer.analyze(0).unwrap();
    assert!(!frame_within_decode_limit(&frame.dimensions));
    let fresh = ParsedFrame::parse(&frame.obu_data).unwrap();
    assert_eq!(frame_provenance(&fresh), Provenance::Scaffold);
    assert_eq!(frame_provenance(&frame), Provenance::Scaffold);
}
