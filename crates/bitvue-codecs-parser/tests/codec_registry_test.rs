//! `ParserFactory` (the codec registry) and the `ParserStrategy` objects it hands out, through
//! the crate's public API only.
//!
//! Every test in this file used to define its own enum, struct or function and assert on that
//! (none of them touched this crate); each now checks the real counterpart its name pointed at.

use bitvue_codecs_parser::parser_strategy::{Codec, ParseError, ParserFactory};

const SUPPORTED: [Codec; 5] = [Codec::Av1, Codec::Avc, Codec::Hevc, Codec::Vvc, Codec::Vp9];

fn every_codec() -> impl Iterator<Item = Codec> {
    Codec::KNOWN.into_iter().chain([Codec::Unknown])
}

/// Was `test_codec_types` (a local enum of six variants).
#[test]
fn the_factory_creates_a_parser_of_each_supported_codec() {
    assert_eq!(ParserFactory::supported_codecs(), SUPPORTED);
    for codec in SUPPORTED {
        let parser = ParserFactory::create(codec).unwrap();
        assert_eq!(parser.codec_type(), codec);
        assert_eq!(parser.capabilities().codec_type, codec);
    }
}

/// Was `test_codec_identification` (a local start-code matcher).
#[test]
fn the_factory_refuses_every_other_codec_by_name() {
    for codec in every_codec().filter(|c| !SUPPORTED.contains(c)) {
        match ParserFactory::create(codec) {
            Err(ParseError::UnsupportedFeature { feature }) => {
                assert_eq!(feature, format!("{codec} parser not yet implemented"))
            }
            Err(other) => panic!("{codec}: {other}"),
            Ok(_) => panic!("{codec}: a parser"),
        }
    }
}

/// Was `test_codec_capabilities` (a local struct with literal flags).
#[test]
fn every_parser_reports_its_capabilities() {
    // (codec, temporal, spatial, quality)
    for (codec, t, s, q) in [
        (Codec::Av1, true, true, true),
        (Codec::Avc, false, false, false),
        (Codec::Hevc, false, false, false),
        (Codec::Vvc, true, true, false),
        (Codec::Vp9, true, true, true),
    ] {
        let c = ParserFactory::create(codec).unwrap().capabilities();
        assert!(c.incremental_parsing, "{codec}");
        assert!(!c.seeking, "{codec}");
        assert_eq!(c.max_frame_size, 0, "{codec}");
        assert_eq!(
            (c.temporal_layers, c.spatial_layers, c.quality_layers),
            (t, s, q),
            "{codec}"
        );
    }
}

/// Was `test_codec_profiles` (a local enum's discriminants). `parse_frames` over a buffer gives
/// the same results as calling `parse_frame` on what is left, call after call.
#[test]
fn parse_frames_matches_parse_frame_called_by_hand() {
    let data: Vec<u8> = (0..=255u8).cycle().take(1234).collect();
    for codec in [Codec::Hevc, Codec::Vvc, Codec::Vp9] {
        let mut all = ParserFactory::create(codec).unwrap();
        let batch = all.parse_frames(&data).unwrap();

        let mut one = ParserFactory::create(codec).unwrap();
        let mut by_hand = Vec::new();
        let mut at = 0;
        while at < data.len() {
            let r = one.parse_frame(&data[at..]).unwrap();
            at += r.bytes_consumed;
            by_hand.push((r.bytes_consumed, r.frame_index));
        }
        let batch: Vec<_> = batch
            .iter()
            .map(|r| (r.bytes_consumed, r.frame_index))
            .collect();
        assert_eq!(batch, by_hand, "{codec}");
        assert_eq!(all.frame_count(), one.frame_count());
        assert_eq!(all.state().offset, data.len() as u64);
    }
}

/// Was `test_codec_levels` (a local struct's field). No parser of the factory seeks, and a
/// refused seek leaves the offset where it was.
#[test]
fn no_factory_parser_seeks() {
    for codec in SUPPORTED {
        let mut parser = ParserFactory::create(codec).unwrap();
        parser.parse_frame(&[0, 0, 1, 0x65, 0x88, 0x12, 0]).unwrap();
        let before = parser.state().offset;
        assert!(
            matches!(parser.seek(1), Err(ParseError::UnsupportedFeature { .. })),
            "{codec}"
        );
        assert_eq!(parser.state().offset, before, "{codec}");
    }
}

/// Was `test_codec_parser_traits` (a local trait). The trait's provided methods read the state.
#[test]
fn the_provided_trait_methods_follow_the_state() {
    for codec in SUPPORTED {
        let mut parser = ParserFactory::create(codec).unwrap();
        assert_eq!(parser.frame_count(), parser.state().frame_index);
        assert!(!parser.is_complete());
        // One frame for every strategy: an IDR slice at macroblock 0 for AVC
        parser.parse_frame(&[0, 0, 0, 1, 0x65, 0x88]).unwrap();
        assert_eq!(parser.frame_count(), 1, "{codec}");
        assert_eq!(parser.state().frame_index, 1, "{codec}");
        parser.parse_frame(&[]).unwrap();
        assert!(parser.is_complete(), "{codec}");
        assert_eq!(parser.is_complete(), parser.state().flags.eos);
    }
}

/// Was `test_codec_registry` (a local Vec<String> registry).
#[test]
fn is_supported_lists_exactly_the_supported_codecs() {
    for codec in every_codec() {
        assert_eq!(
            ParserFactory::is_supported(codec),
            SUPPORTED.contains(&codec),
            "{codec}"
        );
    }
}

/// Was `test_codec_fourcc` (a local FourCC table). Every IVF clip in `test_data` names its codec
/// in the FourCC (`Codec` is this crate's re-export), and the AV1 strategy takes the 32-byte IVF
/// header of each AV1 one.
#[test]
fn every_ivf_clip_names_its_codec_and_av1_ones_have_an_ivf_header() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test_data");
    let mut seen = [0usize; 2];
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if !name.ends_with(".ivf") {
            continue;
        }
        let data = std::fs::read(&path).unwrap();
        let fourcc: [u8; 4] = data[8..12].try_into().unwrap();
        let expected = if name.contains("av1") {
            Codec::Av1
        } else if name.contains("vp9") {
            Codec::Vp9
        } else {
            panic!("{name}: neither AV1 nor VP9 by name")
        };
        assert_eq!(Codec::from_ivf_fourcc(&fourcc), Some(expected), "{name}");
        if expected == Codec::Av1 {
            let mut parser = ParserFactory::create(Codec::Av1).unwrap();
            assert_eq!(
                parser.parse_header(&data).unwrap().bytes_consumed,
                32,
                "{name}"
            );
            seen[0] += 1;
        } else {
            seen[1] += 1;
        }
    }
    assert!(seen[0] > 10 && seen[1] > 0, "{seen:?}");
}

/// Was `test_codec_mime_types` (a local MIME table). The names the parsers' errors and logs use.
#[test]
fn every_codec_has_a_display_name() {
    let names: Vec<String> = every_codec().map(|c| c.to_string()).collect();
    assert_eq!(
        names,
        [
            "H.264/AVC",
            "H.265/HEVC",
            "VP9",
            "H.266/VVC",
            "AV1",
            "MPEG-2",
            "AVS3",
            "JPEG XS",
            "VC-3",
            "Unknown"
        ]
    );
}

/// Was `test_codec_file_extensions` (a local extension table). Only the AV1 strategy reads a
/// header; the others consume nothing whatever they are given.
#[test]
fn only_the_av1_strategy_consumes_a_header() {
    let mut ivf = vec![0u8; 64];
    ivf[..4].copy_from_slice(b"DKIF");
    for codec in SUPPORTED {
        let mut parser = ParserFactory::create(codec).unwrap();
        let consumed = parser.parse_header(&ivf).unwrap().bytes_consumed;
        assert_eq!(
            consumed,
            if codec == Codec::Av1 { 32 } else { 0 },
            "{codec}"
        );
    }
}

/// Was `test_codec_feature_detection` (a local struct). `reset` returns every parser to a fresh
/// one's state.
#[test]
fn reset_returns_every_parser_to_its_initial_state() {
    for codec in SUPPORTED {
        let mut parser = ParserFactory::create(codec).unwrap();
        parser.parse_frame(&[0, 0, 1, 0x65, 0x88, 0x0A, 0]).unwrap();
        parser.parse_frame(&[]).unwrap();
        parser.reset();
        let s = parser.state();
        assert_eq!((s.offset, s.frame_index), (0, 0), "{codec}");
        assert!(s.accumulated_bytes.is_empty());
        assert!(!s.flags.eos && !s.flags.header_parsed && !s.flags.in_frame && !s.flags.error);
    }
}

/// Was `test_codec_performance_tier` (a local complexity table). Current behaviour, pinned
/// (#1048): every strategy consumes at most 100 bytes a call, whatever the stream holds.
#[test]
fn every_parse_frame_consumes_at_most_100_bytes() {
    let mut data = vec![0, 0, 0, 1, 0x65, 0x88];
    data.resize(1000, 0x0A);
    for codec in SUPPORTED {
        let mut parser = ParserFactory::create(codec).unwrap();
        assert_eq!(
            parser.parse_frame(&data).unwrap().bytes_consumed,
            100,
            "{codec}"
        );
        assert_eq!(
            parser.parse_frame(&data[..37]).unwrap().bytes_consumed,
            37,
            "{codec}"
        );
    }
}

bitvue_test_alloc::install!();
