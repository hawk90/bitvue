bitvue_test_alloc::install!();

// Lint for #1130 (lesson L3): an overlay grid cell that was not decoded is missing (None,
// QP_MISSING, MotionVector::MISSING, BlockMode::None, no partition block), never a constant,
// a zero, the base / slice QP or a pattern that reads as data.
//
// Scope: the production code of the overlay extraction of the codecs converted to report
// provenance (FILES below; add a codec's files when it is converted). Code from the first
// `#[cfg(test)]` on is not scanned, nor are `//` comments. It is a text match on patterns that
// produced filler before #1130:
//
// - `.resize(n, v)` where `v` is not a MISSING / None marker
// - `unwrap_or(<number>)`, `unwrap_or_default()`
// - `vec![<number>; n]`, `vec![<…qp…>; n]`, `vec![BlockMode::Inter|Intra|Skip; n]`,
//   `vec![<string literal>; n]`
// - the identifier `base_qp`
// - `MotionVector::ZERO`, `CoreMV::ZERO`, `MotionVector::zero()`
//
// A line that must use one of them for a value the spec infers (not a fill) carries the
// comment `fill-lint: allow (<spec clause>)`. False negatives are expected (a fill can be
// written in other ways); the provenance tests of each codec check the output itself.

use std::path::Path;

const FILES: &[&str] = &[
    // MVGrid::new pads short vectors for every codec.
    "crates/bitvue-engine/src/mv_overlay.rs",
    "crates/bitvue-avc/src/overlay_extraction/mod.rs",
    "crates/bitvue-avc/src/overlay_extraction/grids.rs",
    "crates/bitvue-avc/src/overlay_extraction/slice_mbs.rs",
    "crates/bitvue-avc/src/overlay_extraction/cabac.rs",
    "crates/bitvue-avc/src/overlay_extraction/cavlc.rs",
    "crates/bitvue-avc/src/overlay_extraction/types.rs",
    "crates/bitvue-hevc/src/overlay_extraction.rs",
    "crates/bitvue-hevc/src/ctu_scan/mod.rs",
    "crates/bitvue-hevc/src/ctu_scan/walk.rs",
    "crates/bitvue-hevc/src/ctu_scan/residual.rs",
    "crates/bitvue-hevc/src/ctu_scan/engine.rs",
    "crates/bitvue-hevc/src/ctu_scan/contexts.rs",
    "crates/bitvue-vvc/src/overlay_extraction.rs",
    "crates/bitvue-vvc/src/ctu/mod.rs",
    "crates/bitvue-vvc/src/ctu/intra.rs",
    "crates/bitvue-vvc/src/ctu/transform.rs",
    "crates/bitvue-vvc/src/ctu/residual.rs",
    "crates/bitvue-vvc/src/cabac.rs",
    "crates/bitvue-vvc/src/cabac_tables.rs",
    "crates/bitvue-vp9/src/overlay_extraction.rs",
    "crates/bitvue-jpegxs/src/overlay_extraction.rs",
    "crates/bitvue-jpegxs/src/precinct.rs",
    "crates/bitvue-vc3/src/overlay_extraction.rs",
    "crates/bitvue-avs3/src/overlay_extraction.rs",
];

/// The filler patterns a line of production code is checked against: (name, test).
fn findings(line: &str) -> Vec<&'static str> {
    let mut out = Vec::new();
    let code = line.split("//").next().unwrap_or("");
    let squashed: String = code.chars().filter(|c| !c.is_whitespace()).collect();

    // `.resize(n, v)`: the fill value is the text after the last top-level comma.
    let mut rest = squashed.as_str();
    while let Some(at) = rest.find(".resize(") {
        let args = &rest[at + ".resize(".len()..];
        let mut depth = 0;
        let mut end = args.len();
        let mut comma = None;
        for (i, c) in args.char_indices() {
            match c {
                '(' | '[' | '{' => depth += 1,
                ')' | ']' | '}' if depth == 0 => {
                    end = i;
                    break;
                }
                ')' | ']' | '}' => depth -= 1,
                ',' if depth == 0 => comma = Some(i),
                _ => {}
            }
        }
        let fill = comma.map_or("", |c| &args[c + 1..end]);
        if !(fill.contains("MISSING") || fill.contains("None")) {
            out.push("resize with a fill value that is not a missing marker");
        }
        rest = &args[end.min(args.len())..];
    }
    let number = |s: &str| {
        let s = s.strip_prefix('-').unwrap_or(s);
        // A literal may carry a type suffix (`0.0f32`, `1u8`).
        let s = [
            "u8", "u16", "u32", "u64", "u128", "usize", "i8", "i16", "i32", "i64", "i128", "isize",
            "f32", "f64",
        ]
        .iter()
        .find_map(|t| s.strip_suffix(t))
        .unwrap_or(s);
        s.starts_with(|c: char| c.is_ascii_digit())
            && s.chars()
                .all(|c| c.is_ascii_digit() || c == '.' || c == '_')
    };
    for (pat, name) in [
        ("unwrap_or(", "unwrap_or(<number>)"),
        ("vec![", "vec![<number>; n]"),
    ] {
        let mut rest = squashed.as_str();
        while let Some(at) = rest.find(pat) {
            let arg = &rest[at + pat.len()..];
            let stop = if pat == "vec![" { ';' } else { ')' };
            let value = arg.split(stop).next().unwrap_or("");
            if number(value) {
                out.push(name);
            }
            if pat == "vec![" && arg.contains(';') {
                let lower = value.to_ascii_lowercase();
                if lower.contains("qp") && !value.contains("MISSING") {
                    out.push("vec![<QP>; n]");
                }
                if ["BlockMode::Inter", "BlockMode::Intra", "BlockMode::Skip"].contains(&value) {
                    out.push("vec![BlockMode::<mode>; n]");
                }
                if value.contains('"') {
                    out.push("vec![<string literal>; n]");
                }
            }
            rest = arg;
        }
    }
    if squashed.contains("unwrap_or_default()") {
        out.push("unwrap_or_default()");
    }
    let words: Vec<&str> = code
        .split(|c: char| !(c.is_alphanumeric() || c == '_' || c == ':'))
        .collect();
    let idents: Vec<&str> = code
        .split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .collect();
    if idents.contains(&"base_qp") {
        out.push("base_qp");
    }
    if words
        .iter()
        .any(|w| w.ends_with("MotionVector::ZERO") || w.ends_with("CoreMV::ZERO"))
        || squashed.contains("MotionVector::zero()")
    {
        out.push("zero motion vector");
    }
    out
}

/// Production code of `text`: everything before the first `#[cfg(test)]` followed by an
/// inline `mod … {` (a test module at the end of the file); `#[cfg(test)] mod x;` lines that
/// only declare a test file are skipped.
fn production_lines(text: &str) -> Vec<(usize, &str)> {
    let lines: Vec<&str> = text.lines().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        if lines[i].trim() == "#[cfg(test)]" {
            let mut j = i + 1;
            while j < lines.len() && lines[j].trim_start().starts_with("#[") {
                j += 1;
            }
            if lines.get(j).is_some_and(|l| l.trim_end().ends_with('{')) {
                break;
            }
            i = j + 1;
            continue;
        }
        out.push((i + 1, lines[i]));
        i += 1;
    }
    out
}

fn lint(path: &str, text: &str) -> Vec<String> {
    production_lines(text)
        .into_iter()
        .filter(|(_, l)| !l.contains("fill-lint: allow"))
        .flat_map(|(n, l)| {
            findings(l)
                .into_iter()
                .map(move |f| format!("{path}:{n}: {f}: {}", l.trim()))
        })
        .collect()
}

#[test]
fn converted_overlay_code_has_no_filler_patterns() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut hits = Vec::new();
    for file in FILES {
        let text = std::fs::read_to_string(root.join(file))
            .unwrap_or_else(|e| panic!("{file}: {e} (update FILES when a file moves)"));
        hits.extend(lint(file, &text));
    }
    assert!(
        hits.is_empty(),
        "filler patterns (#1130):\n{}",
        hits.join("\n")
    );
}

#[test]
fn the_lint_flags_the_fills_it_is_for_and_not_their_missing_forms() {
    let flagged = [
        "values.resize(total, 26);",
        "modes.resize(n, BlockMode::Inter);",
        "mv.resize(n, CoreMV::ZERO);",
        "let qp = pps.map_or(26, |p| p.init_qp()).unwrap_or(26);",
        "let q = x.unwrap_or(0);",
        "let v = x.unwrap_or_default();",
        "let qp = vec![base_qp; total];",
        "let qp = vec![slice_qp as i16; total];",
        "let g = vec![0; n];",
        "let m = vec![BlockMode::Intra; n];",
        "fn f(base_qp: i16) {}",
        "mv_l0: Some(MotionVector::zero()),",
        "let v = CoreMV::ZERO;",
        "let mut energy = vec![0.0f32; n];",
        "let b = vec![7u32; n];",
        "let mut labels = vec![String::from(\"HH\"); n];",
    ];
    for line in flagged {
        assert!(!findings(line).is_empty(), "not flagged: {line}");
    }
    let clean = [
        "values.resize(total, QP_MISSING);",
        "modes.resize(n, BlockMode::None);",
        "mv.resize(n, CoreMV::MISSING);",
        "let qp = vec![QP_MISSING; total];",
        "let m = vec![BlockMode::None; total];",
        "let v = x.unwrap_or(QP_MISSING);",
        "let n = list.len(); // was vec![base_qp; n]",
        "let s = slice_qp(header, pps);",
        "let mvs = vec![CoreMV::MISSING; total];",
        "let bits = vec![None; total];",
        "let v = vec![x_f32; n];",
    ];
    for line in clean {
        assert_eq!(findings(line), Vec::<&str>::new(), "flagged: {line}");
    }
    // Test modules at the end of a file are not scanned; test file declarations are skipped.
    let text = "#[cfg(test)]\nmod golden;\nlet a = vec![0; 3];\n#[cfg(test)]\nmod tests {\nlet b = vec![0; 3];\n}\n";
    assert_eq!(lint("x.rs", text).len(), 1);
    assert!(lint("x.rs", "let a = vec![0; 3]; // fill-lint: allow (7.4.5)").is_empty());
}
