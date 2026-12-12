//! Core types, application errors and VideoFrame (#775 U01): conversions, fallbacks,
//! round trips and the syntax-tree lookup rules.

use crate::app_error::{
    codes, format_error_for_ui, AppError, ErrorBuilder, ErrorCategory, IntoAppError, ToAppResult,
};
use crate::frame::{CodecMetadata, VideoFrame};
use crate::types::{BitRange, ChromaFormat, FrameType, SyntaxModel, SyntaxNode};
use crate::StreamId;
use proptest::prelude::*;
use std::io;

// ---------------------------------------------------------------------------
// ChromaFormat
// ---------------------------------------------------------------------------

#[test]
fn chroma_format_table_and_fallback() {
    let table = [
        (0u8, ChromaFormat::Monochrome, "Monochrome", 0, 0),
        (1, ChromaFormat::Chroma420, "4:2:0", 2, 2),
        (2, ChromaFormat::Chroma422, "4:2:2", 2, 1),
        (3, ChromaFormat::Chroma444, "4:4:4", 1, 1),
    ];
    for (idc, cf, name, h, v) in table {
        assert_eq!(ChromaFormat::from_idc(idc), cf);
        assert_eq!(ChromaFormat::from(idc), cf);
        assert_eq!(cf.idc(), idc);
        assert_eq!(cf.as_str(), name);
        assert_eq!(cf.to_string(), name);
        assert_eq!((cf.h_subsampling(), cf.v_subsampling()), (h, v));
    }
    // Out-of-range idc falls back to 4:2:0.
    for idc in [4u8, 7, 255] {
        assert_eq!(ChromaFormat::from_idc(idc), ChromaFormat::Chroma420);
    }
}

// ---------------------------------------------------------------------------
// FrameType
// ---------------------------------------------------------------------------

#[test]
fn frame_type_predicates() {
    // (type, intra, reference, short)
    let table = [
        (FrameType::Key, true, true, "I"),
        (FrameType::Inter, false, true, "P"),
        (FrameType::BFrame, false, false, "B"),
        (FrameType::IntraOnly, true, true, "I"),
        (FrameType::Switch, false, true, "S"),
        (FrameType::SI, true, true, "I"),
        (FrameType::SP, true, true, "P"),
        (FrameType::Unknown, false, false, "?"),
    ];
    assert_eq!(FrameType::all().len(), table.len());
    for (t, intra, reference, short) in table {
        assert!(FrameType::all().contains(&t));
        assert_eq!(t.is_intra(), intra, "{t:?}");
        assert_eq!(t.is_reference(), reference, "{t:?}");
        assert_eq!(t.short_name(), short);
        assert_eq!(t.as_str(), short);
        assert_eq!(t.is_key(), t == FrameType::Key);
        assert_eq!(t.is_inter(), t == FrameType::Inter);
        assert_eq!(t.is_b_frame(), t == FrameType::BFrame);
        assert_eq!(t.is_intra_only(), t == FrameType::IntraOnly);
        assert_eq!(t.is_switch(), t == FrameType::Switch);
        assert_eq!(t.is_si(), t == FrameType::SI);
        assert_eq!(t.is_sp(), t == FrameType::SP);
        assert!(!t.description().is_empty());
    }
    let mut descriptions: Vec<_> = FrameType::all().iter().map(|t| t.description()).collect();
    descriptions.sort_unstable();
    descriptions.dedup();
    assert_eq!(descriptions.len(), 8);
}

#[test]
fn frame_type_display_parses_back() {
    for &t in FrameType::all() {
        assert_eq!(FrameType::from_str(&t.to_string()), Some(t), "{t}");
        assert_eq!(
            FrameType::from_str(&t.to_string().to_lowercase()),
            Some(t),
            "{t}"
        );
    }
    for (s, t) in [
        ("i", FrameType::Key),
        ("I-Frame", FrameType::Key),
        ("p-frame", FrameType::Inter),
        ("b-frame", FrameType::BFrame),
        ("IntraOnly", FrameType::IntraOnly),
        ("s", FrameType::Switch),
    ] {
        assert_eq!(FrameType::from_str(s), Some(t), "{s}");
    }
    for s in ["", "X", "keyframe", " KEY", "IDR"] {
        assert_eq!(FrameType::from_str(s), None, "{s:?}");
    }
}

#[test]
fn frame_type_codec_conversions() {
    let av1: Vec<_> = (0..6).map(FrameType::from_av1_bits).collect();
    assert_eq!(
        av1,
        [
            FrameType::Key,
            FrameType::Inter,
            FrameType::IntraOnly,
            FrameType::Switch,
            FrameType::Unknown,
            FrameType::Unknown
        ]
    );
    let vp9: Vec<_> = [0, 1, 2, 3, u32::MAX]
        .into_iter()
        .map(FrameType::from_vp9_mode)
        .collect();
    assert_eq!(
        vp9,
        [
            FrameType::Key,
            FrameType::Inter,
            FrameType::Switch,
            FrameType::Unknown,
            FrameType::Unknown
        ]
    );
    for (s, avc, hevc) in [
        ("I", FrameType::Key, FrameType::Key),
        ("IDR", FrameType::Key, FrameType::Key),
        ("IRAP", FrameType::Unknown, FrameType::Key),
        ("SI", FrameType::SI, FrameType::Unknown),
        ("SP", FrameType::SP, FrameType::Unknown),
        ("P", FrameType::Inter, FrameType::Inter),
        ("P_FRAME", FrameType::Inter, FrameType::Inter),
        ("B", FrameType::BFrame, FrameType::BFrame),
        ("B_FRAME", FrameType::BFrame, FrameType::BFrame),
        // Case-sensitive, unlike from_str.
        ("i", FrameType::Unknown, FrameType::Unknown),
        ("", FrameType::Unknown, FrameType::Unknown),
    ] {
        assert_eq!(FrameType::from_avc_slice_type(s), avc, "avc {s}");
        assert_eq!(FrameType::from_hevc_slice_type(s), hevc, "hevc {s}");
    }
}

// ---------------------------------------------------------------------------
// SyntaxModel lookup
// ---------------------------------------------------------------------------

fn node(id: &str, start: u64, end: u64, parent: Option<&str>, depth: usize) -> SyntaxNode {
    SyntaxNode::new(
        id.to_string(),
        BitRange::new(start, end),
        id.to_string(),
        None,
        parent.map(str::to_string),
        depth,
    )
}

fn model(nodes: Vec<SyntaxNode>) -> SyntaxModel {
    let mut m = SyntaxModel::new("root".into(), "unit".into());
    for n in nodes {
        m.add_node(n);
    }
    m
}

#[test]
fn nearest_node_falls_back_to_distance_outside_every_range() {
    let m = model(vec![node("a", 0, 10, None, 0), node("b", 40, 50, None, 0)]);
    // Gap 10..40: 12..13 is 2 bits after `a` and 27 bits before `b`.
    assert_eq!(
        m.find_nearest_node(&BitRange::new(12, 13)).unwrap().node_id,
        "a"
    );
    // 36..38 is 26 bits after `a` and 2 bits before `b`.
    assert_eq!(
        m.find_nearest_node(&BitRange::new(36, 38)).unwrap().node_id,
        "b"
    );
    // Past the end.
    assert_eq!(
        m.find_nearest_node(&BitRange::new(90, 91)).unwrap().node_id,
        "b"
    );
    // A range that only overlaps `b` (no node contains it) has distance 0 to `b`.
    assert_eq!(
        m.find_nearest_node(&BitRange::new(45, 60)).unwrap().node_id,
        "b"
    );
    // An empty model has nothing.
    let empty = SyntaxModel::new("root".into(), "u".into());
    assert!(empty.find_nearest_node(&BitRange::new(0, 1)).is_none());
    assert!(empty.root_node().is_none());
}

#[test]
fn nearest_node_tie_breaks_size_then_depth_then_id() {
    let m = model(vec![
        node("root", 0, 100, None, 0),
        node("wide", 0, 50, Some("root"), 1),
        node("z_same", 10, 20, Some("wide"), 2),
        node("y_same", 10, 20, Some("wide"), 2),
        node("deep", 10, 20, Some("z_same"), 3),
    ]);
    // Smallest containing range is 10..20; of those the deepest wins.
    assert_eq!(
        m.find_nearest_node(&BitRange::new(12, 14)).unwrap().node_id,
        "deep"
    );
    let m2 = model(vec![
        node("root", 0, 100, None, 0),
        node("z_same", 10, 20, Some("root"), 2),
        node("y_same", 10, 20, Some("root"), 2),
    ]);
    // Same size and depth: smallest id.
    assert_eq!(
        m2.find_nearest_node(&BitRange::new(10, 20))
            .unwrap()
            .node_id,
        "y_same"
    );
    assert_eq!(
        m2.find_nearest_node(&BitRange::new(5, 30)).unwrap().node_id,
        "root"
    );
}

#[test]
fn nearest_node_by_distance_breaks_ties_like_the_containing_case() {
    // #879: equal distances went to whichever node the HashMap yielded first. Ties now use the
    // containing-node order: smaller range, then deeper, then smaller id.
    let query = BitRange::new(15, 15); // 5 bits after 0..10 and 5 bits before 20..
    for _ in 0..50 {
        let same = model(vec![node("z", 0, 10, None, 1), node("a", 20, 30, None, 1)]);
        assert_eq!(same.find_nearest_node(&query).unwrap().node_id, "a");
        let size = model(vec![node("a", 0, 10, None, 1), node("z", 20, 22, None, 1)]);
        assert_eq!(size.find_nearest_node(&query).unwrap().node_id, "z");
        let depth = model(vec![node("a", 0, 10, None, 1), node("z", 20, 30, None, 4)]);
        assert_eq!(depth.find_nearest_node(&query).unwrap().node_id, "z");
        // A strictly closer node still wins over every tie-break.
        let closer = model(vec![node("a", 0, 2, None, 9), node("z", 18, 40, None, 0)]);
        assert_eq!(closer.find_nearest_node(&query).unwrap().node_id, "z");
    }
}

#[test]
fn add_node_keeps_a_child_whose_parent_never_comes() {
    let m = model(vec![
        node("root", 0, 64, None, 0),
        node("a", 0, 8, Some("root"), 1),
        node("orphan", 8, 16, Some("not_there"), 1),
    ]);
    assert_eq!(m.get_node("root").unwrap().children, vec!["a".to_string()]);
    assert!(m.get_node("orphan").is_some());
    let mut leaves: Vec<_> = m.leaf_nodes().iter().map(|n| n.node_id.clone()).collect();
    leaves.sort();
    assert_eq!(leaves, ["a", "orphan"]);
    assert_eq!(m.root_node().unwrap().node_id, "root");
}

fn children(m: &SyntaxModel, id: &str) -> Vec<String> {
    m.get_node(id).unwrap().children.clone()
}

/// #884: a child added before its parent used to be left out of the tree.
#[test]
fn add_node_links_a_child_that_comes_before_its_parent() {
    let m = model(vec![
        node("leaf", 0, 4, Some("mid"), 2),
        node("a", 0, 8, Some("root"), 1),
        node("mid", 0, 8, Some("root"), 1),
        node("root", 0, 64, None, 0),
        node("b", 8, 16, Some("root"), 1),
    ]);
    // Children in the order they were added, whether before or after the parent.
    assert_eq!(children(&m, "root"), ["a", "mid", "b"]);
    assert_eq!(children(&m, "mid"), ["leaf"]);
    let mut leaves: Vec<_> = m.leaf_nodes().iter().map(|n| n.node_id.clone()).collect();
    leaves.sort();
    assert_eq!(leaves, ["a", "b", "leaf"]);
}

#[test]
fn add_node_degenerate_links() {
    // A node that names itself as parent is nobody's child, not even its own.
    let m = model(vec![node("self", 0, 8, Some("self"), 0)]);
    assert!(children(&m, "self").is_empty());
    // Children the caller already listed are kept first and not repeated.
    let mut parent = node("p", 0, 8, None, 0);
    parent.children = vec!["x".into(), "y".into()];
    let m = model(vec![
        node("y", 0, 1, Some("p"), 1),
        node("z", 1, 2, Some("p"), 1),
        parent,
    ]);
    assert_eq!(children(&m, "p"), ["x", "y", "z"]);
    // The pending list is not part of the wire format, and a model read back keeps its links.
    let json = serde_json::to_value(&m).unwrap();
    assert_eq!(
        json.as_object().unwrap().keys().collect::<Vec<_>>(),
        ["nodes", "root_id", "unit_key"]
    );
    let back: SyntaxModel = serde_json::from_value(json).unwrap();
    assert_eq!(children(&back, "p"), ["x", "y", "z"]);
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 128, failure_persistence: None, ..ProptestConfig::default() })]

    /// Any insertion order of a random tree gives each node the children whose parent it is,
    /// in insertion order, the same tree that parent-first insertion builds.
    #[test]
    fn prop_add_node_is_order_independent(
        parents in proptest::collection::vec(any::<prop::sample::Index>(), 1..24),
        order in any::<u64>(),
    ) {
        // Node i > 0 has parent parents[i - 1] mod i, so the ids form a tree rooted at n0.
        let n = parents.len() + 1;
        let parent_of = |i: usize| (i > 0).then(|| parents[i - 1].index(i));
        let mut ids: Vec<usize> = (0..n).collect();
        // Fisher-Yates shuffle driven by an xorshift seeded from `order`.
        let mut state = order | 1;
        for i in (1..n).rev() {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            ids.swap(i, (state % (i as u64 + 1)) as usize);
        }
        let mut m = SyntaxModel::new("n0".into(), "u".into());
        for &i in &ids {
            let p = parent_of(i).map(|p| format!("n{p}"));
            m.add_node(node(&format!("n{i}"), 0, 1, p.as_deref(), 0));
        }
        for p in 0..n {
            let want: Vec<String> = ids
                .iter()
                .filter(|&&i| parent_of(i) == Some(p))
                .map(|i| format!("n{i}"))
                .collect();
            prop_assert_eq!(children(&m, &format!("n{p}")), want);
        }
    }
}

#[test]
fn bit_range_edges() {
    let r = BitRange::new(8, 16);
    assert!(r.contains(8) && r.contains(15) && !r.contains(16) && !r.contains(7));
    assert!(r.contains_range(&r));
    assert!(r.contains_range(&BitRange::new(10, 10)));
    assert!(!r.contains_range(&BitRange::new(7, 9)));
    assert!(!r.contains_range(&BitRange::new(15, 17)));
    assert_eq!(r.size_bits(), 8);
    assert_eq!(r.byte_offset(), 1);
    // An inverted range has size 0, not an underflow.
    assert_eq!(BitRange::new(9, 3).size_bits(), 0);
}

// ---------------------------------------------------------------------------
// AppError
// ---------------------------------------------------------------------------

const CATEGORIES: [ErrorCategory; 9] = [
    ErrorCategory::Validation,
    ErrorCategory::NotFound,
    ErrorCategory::Permission,
    ErrorCategory::Parse,
    ErrorCategory::Io,
    ErrorCategory::Network,
    ErrorCategory::Codec,
    ErrorCategory::Internal,
    ErrorCategory::NotImplemented,
];

#[test]
fn every_category_has_a_distinct_name_icon_and_ui_text() {
    let mut names: Vec<_> = CATEGORIES.iter().map(|c| c.display_name()).collect();
    let mut icons: Vec<_> = CATEGORIES.iter().map(|c| c.icon()).collect();
    names.sort_unstable();
    names.dedup();
    icons.sort_unstable();
    icons.dedup();
    assert_eq!((names.len(), icons.len()), (9, 9));
    let mut texts = Vec::new();
    for c in CATEGORIES {
        let e = AppError::new(c, "C_1", "the message");
        let ui = format_error_for_ui(&e);
        assert!(ui.contains("the message"), "{c:?}");
        assert!(ui.starts_with(c.icon()), "{c:?}: {ui}");
        assert!(ui.contains("💡"), "{c:?}");
        texts.push(ui);
    }
    texts.sort();
    texts.dedup();
    assert_eq!(texts.len(), 9);
}

#[test]
fn display_json_and_details() {
    let e = AppError::parse(codes::parse::TRUNCATED_DATA, "cut short");
    assert_eq!(e.to_string(), "[Parse Error:PARSE_003] cut short");
    assert_eq!(e.display(), "📄 cut short");
    assert_eq!(e.short_message(), "cut short");
    let e = e.with_details("at byte 7").with_source("reader");
    assert_eq!(e.display(), "📄 cut short\n\nDetails: at byte 7");
    let j = e.to_json();
    assert_eq!(j["category"], "Parse");
    assert_eq!(j["code"], "PARSE_003");
    assert_eq!(j["details"], "at byte 7");
    assert_eq!(j["source"], "reader");
    let j = AppError::internal("X", "m").to_json();
    assert!(j["details"].is_null() && j["source"].is_null());
    let _: &dyn std::error::Error = &e;
}

#[test]
fn constructors_set_category_and_code() {
    let cases = [
        (
            AppError::validation("V", "m"),
            ErrorCategory::Validation,
            "V",
        ),
        (AppError::not_found("N", "m"), ErrorCategory::NotFound, "N"),
        (
            AppError::permission("P", "m"),
            ErrorCategory::Permission,
            "P",
        ),
        (AppError::parse("A", "m"), ErrorCategory::Parse, "A"),
        (AppError::io("I", "m"), ErrorCategory::Io, "I"),
        (AppError::codec("C", "m"), ErrorCategory::Codec, "C"),
        (AppError::internal("X", "m"), ErrorCategory::Internal, "X"),
        (
            ErrorBuilder::validation("BV").build("m"),
            ErrorCategory::Validation,
            "BV",
        ),
        (
            ErrorBuilder::not_found("BN").build("m"),
            ErrorCategory::NotFound,
            "BN",
        ),
        (
            ErrorBuilder::parse("BP").build("m"),
            ErrorCategory::Parse,
            "BP",
        ),
    ];
    for (e, cat, code) in cases {
        assert_eq!((e.category, e.code), (cat, code));
        assert!(e.details.is_none() && e.source.is_none());
    }
    let e = ErrorBuilder::parse("BP").build_with_details("m", "d");
    assert_eq!(e.details.as_deref(), Some("d"));
}

#[test]
fn convenience_errors() {
    let e = AppError::invalid_byte_range(10, 5, 100);
    assert_eq!(e.code, codes::validation::INVALID_RANGE);
    assert_eq!(e.message, "Invalid byte range: 10-5 (file size: 100)");
    let e = AppError::parse_failure("HEVC", "slice 3");
    assert_eq!(
        (e.category, e.code),
        (ErrorCategory::Parse, codes::parse::INVALID_SYNTAX)
    );
    assert_eq!(e.message, "Failed to parse HEVC bitstream");
    assert_eq!(e.details.as_deref(), Some("slice 3"));
    let e = AppError::unsupported_codec("XYZ");
    assert_eq!(
        (e.category, e.code),
        (ErrorCategory::Codec, codes::codec::UNSUPPORTED_CODEC)
    );
    let e = AppError::decode_failure(42, "missing ref");
    assert_eq!(e.code, codes::codec::DECODE_FAILED);
    assert_eq!(e.message, "Failed to decode frame 42");
    assert_eq!(e.details.as_deref(), Some("missing ref"));
    let e = AppError::invalid_path("/x", "bad");
    assert_eq!(e.details.as_deref(), Some("Path: /x"));
}

#[test]
fn io_errors_map_by_kind() {
    // #884: the category follows the kind, and the code is of that category's family.
    let table = [
        (
            io::ErrorKind::NotFound,
            ErrorCategory::NotFound,
            "NF_001",
            "File not found: ",
        ),
        (
            io::ErrorKind::PermissionDenied,
            ErrorCategory::Permission,
            "PERM_001",
            "Permission denied: ",
        ),
        (
            io::ErrorKind::InvalidInput,
            ErrorCategory::Validation,
            "VAL_004",
            "Invalid input: ",
        ),
        (
            io::ErrorKind::UnexpectedEof,
            ErrorCategory::Io,
            "IO_001",
            "I/O error: ",
        ),
        (
            io::ErrorKind::Other,
            ErrorCategory::Io,
            "IO_001",
            "I/O error: ",
        ),
    ];
    for (kind, category, code, prefix) in table {
        let e = io::Error::new(kind, "boom").into_app_error();
        assert_eq!((e.category, e.code), (category, code), "{kind:?}");
        assert!(e.code.starts_with(e.category.code_prefix()), "{kind:?}");
        assert_eq!(e.message, format!("{prefix}boom"));
        assert_eq!(e.details.as_deref(), Some("boom"));
    }
}

/// Wire values of the code constants (#884): pinned so a renumbering is a visible change.
#[test]
fn code_constants_are_stable_and_of_their_category_family() {
    let table: [(ErrorCategory, &[&str], &[&str]); 6] = [
        (
            ErrorCategory::Validation,
            &[
                codes::validation::INVALID_PATH,
                codes::validation::INVALID_RANGE,
                codes::validation::MISSING_FIELD,
                codes::validation::INVALID_TYPE,
            ],
            &["VAL_001", "VAL_002", "VAL_003", "VAL_004"],
        ),
        (
            ErrorCategory::NotFound,
            &[
                codes::not_found::FILE_NOT_FOUND,
                codes::not_found::STREAM_NOT_FOUND,
                codes::not_found::FRAME_NOT_FOUND,
                codes::not_found::CODEC_NOT_FOUND,
            ],
            &["NF_001", "NF_002", "NF_003", "NF_004"],
        ),
        (
            ErrorCategory::Permission,
            &[codes::permission::ACCESS_DENIED],
            &["PERM_001"],
        ),
        (
            ErrorCategory::Parse,
            &[
                codes::parse::INVALID_HEADER,
                codes::parse::INVALID_SYNTAX,
                codes::parse::TRUNCATED_DATA,
                codes::parse::UNKNOWN_CODEC,
            ],
            &["PARSE_001", "PARSE_002", "PARSE_003", "PARSE_004"],
        ),
        (
            ErrorCategory::Io,
            &[
                codes::io::READ_FAILED,
                codes::io::WRITE_FAILED,
                codes::io::OPEN_FAILED,
                codes::io::CREATE_FAILED,
            ],
            &["IO_001", "IO_002", "IO_003", "IO_004"],
        ),
        (
            ErrorCategory::Codec,
            &[
                codes::codec::UNSUPPORTED_CODEC,
                codes::codec::INVALID_BITSTREAM,
                codes::codec::DECODE_FAILED,
                codes::codec::MISSING_REFERENCE,
            ],
            &["CODEC_001", "CODEC_002", "CODEC_003", "CODEC_004"],
        ),
    ];
    for (category, got, want) in table {
        assert_eq!(got, want, "{category:?}");
        for code in got {
            // Exactly one category claims each code.
            let owners: Vec<_> = CATEGORIES
                .iter()
                .filter(|c| code.starts_with(c.code_prefix()))
                .collect();
            assert_eq!(owners, [&category], "{code}");
        }
    }
    let mut prefixes: Vec<_> = CATEGORIES.iter().map(|c| c.code_prefix()).collect();
    prefixes.sort_unstable();
    prefixes.dedup();
    assert_eq!(prefixes.len(), 9);
    for p in &prefixes {
        assert!(p.ends_with('_'), "{p}");
    }
}

/// Every error this module builds has a code of its category's family.
#[test]
fn built_in_errors_keep_category_and_code_family_together() {
    let json: Result<u8, _> = serde_json::from_str("{nope");
    let built = [
        AppError::invalid_path("/x", "bad"),
        AppError::file_not_found("/x"),
        AppError::invalid_frame_index(9, 3),
        AppError::invalid_byte_range(1, 0, 2),
        AppError::parse_failure("AV1", "x"),
        AppError::unsupported_codec("X"),
        AppError::decode_failure(0, "x"),
        json.to_app_result().unwrap_err(),
        io::Error::from(io::ErrorKind::NotFound).into_app_error(),
        io::Error::from(io::ErrorKind::PermissionDenied).into_app_error(),
        io::Error::from(io::ErrorKind::InvalidInput).into_app_error(),
        io::Error::from(io::ErrorKind::WriteZero).into_app_error(),
    ];
    for e in built {
        assert!(
            e.code.starts_with(e.category.code_prefix()),
            "{:?} {}",
            e.category,
            e.code
        );
        // The JSON carries both, as the category's Debug name.
        let j = e.to_json();
        assert_eq!(j["category"], format!("{:?}", e.category));
        assert_eq!(j["code"], e.code);
    }
}

#[test]
fn result_conversion() {
    let ok: Result<u8, io::Error> = Ok(3);
    assert_eq!(ok.to_app_result().unwrap(), 3);
    let err: Result<u8, io::Error> = Err(io::Error::new(io::ErrorKind::NotFound, "f"));
    assert_eq!(
        err.to_app_result().unwrap_err().code,
        codes::not_found::FILE_NOT_FOUND
    );
    let json: Result<serde_json::Value, _> = serde_json::from_str("{nope");
    let e = json.to_app_result().unwrap_err();
    assert_eq!(
        (e.category, e.code),
        (ErrorCategory::Parse, codes::parse::INVALID_SYNTAX)
    );
    assert!(e.details.is_some());
}

// ---------------------------------------------------------------------------
// VideoFrame
// ---------------------------------------------------------------------------

#[test]
fn video_frame_to_unit_node_copies_the_frame_fields() {
    let f = VideoFrame::builder()
        .frame_index(7)
        .frame_type(FrameType::BFrame)
        .offset(4096)
        .size(321)
        .pts(90)
        .dts(60)
        .temporal_id(2)
        .build();
    assert!(!f.is_idr());
    let n = f.to_unit_node(StreamId::B);
    assert_eq!(n.key.stream, StreamId::B);
    assert_eq!(n.key.unit_type, "FRAME");
    assert_eq!((n.key.offset, n.key.size), (4096, 321));
    assert_eq!(&*n.unit_type, "FRAME");
    assert_eq!((n.offset, n.size), (4096, 321));
    assert_eq!(n.frame_index, Some(7));
    assert_eq!(n.frame_type.as_deref(), Some("B"));
    assert_eq!((n.pts, n.dts, n.temporal_id), (Some(90), Some(60), Some(2)));
    assert_eq!(&*n.display_name, "Frame 7 (B)");
    assert!(n.children.is_empty() && n.qp_avg.is_none() && n.mv_grid.is_none());
    assert!(n.ref_frames.is_none() && n.ref_slots.is_none());

    let key = VideoFrame::builder()
        .frame_index(0)
        .frame_type(FrameType::Key)
        .offset(0)
        .size(1)
        .is_key_frame(true)
        .build();
    assert!(key.is_idr());
    let n = key.to_unit_node(StreamId::A);
    assert_eq!((n.pts, n.dts, n.temporal_id), (None, None, None));
}

#[test]
#[should_panic(expected = "offset is required")]
fn video_frame_builder_requires_offset() {
    VideoFrame::builder()
        .frame_index(0)
        .frame_type(FrameType::Key)
        .size(1)
        .build();
}

#[test]
#[should_panic(expected = "frame_type is required")]
fn video_frame_builder_requires_frame_type() {
    VideoFrame::builder()
        .frame_index(0)
        .offset(0)
        .size(1)
        .build();
}

#[test]
fn codec_metadata_serde_round_trip() {
    let all = [
        CodecMetadata::None,
        CodecMetadata::Avc {
            poc: -2,
            frame_num: 3,
            slice_header: None,
        },
        CodecMetadata::Hevc {
            poc: 4,
            frame_num: 1,
            is_irap: true,
            slice_header: None,
        },
        CodecMetadata::Vp9 {
            width: 1,
            height: 2,
            show_frame: false,
        },
        CodecMetadata::Av1 {
            width: 3,
            height: 4,
            show_frame: true,
        },
    ];
    for m in all {
        let json = serde_json::to_string(&m).unwrap();
        let back: CodecMetadata = serde_json::from_str(&json).unwrap();
        assert_eq!(serde_json::to_string(&back).unwrap(), json);
    }
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 256, failure_persistence: None, ..ProptestConfig::default() })]

    /// from_idc never panics and only values 0..=3 keep their idc.
    #[test]
    fn prop_chroma_idc(idc in any::<u8>()) {
        let cf = ChromaFormat::from_idc(idc);
        prop_assert_eq!(cf.idc() == idc, idc <= 3);
    }

    /// Differential: find_nearest_node agrees with a brute-force model of the documented rules
    /// (smallest containing range, then deepest, then smallest id; else nearest by distance).
    #[test]
    fn prop_find_nearest_matches_model(
        ranges in proptest::collection::vec((0u64..64, 1u64..32, 0usize..4), 1..10),
        q in (0u64..100, 0u64..8),
    ) {
        let nodes: Vec<SyntaxNode> = ranges
            .iter()
            .enumerate()
            .map(|(i, &(s, len, d))| node(&format!("n{i:02}"), s, s + len, None, d))
            .collect();
        let m = model(nodes.clone());
        let target = BitRange::new(q.0, q.0 + q.1);
        let got = m.find_nearest_node(&target).unwrap();
        let containing: Vec<&SyntaxNode> =
            nodes.iter().filter(|n| n.bit_range.contains_range(&target)).collect();
        if let Some(best) = containing.iter().min_by(|a, b| {
            a.bit_range.size_bits().cmp(&b.bit_range.size_bits())
                .then(b.depth.cmp(&a.depth))
                .then(a.node_id.cmp(&b.node_id))
        }) {
            prop_assert_eq!(&got.node_id, &best.node_id);
        } else {
            // Gap before plus gap after; at most one of the two is non-zero.
            let dist = |n: &SyntaxNode| {
                target.start_bit.saturating_sub(n.bit_range.end_bit)
                    + n.bit_range.start_bit.saturating_sub(target.end_bit)
            };
            // Ties may resolve to any of the closest nodes; the distance must be minimal.
            let best = nodes.iter().map(dist).min().unwrap();
            prop_assert_eq!(dist(got), best);
        }
    }
}
