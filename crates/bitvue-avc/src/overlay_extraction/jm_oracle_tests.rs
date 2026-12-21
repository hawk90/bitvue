//! The CAVLC slice-data walk against the H.264 reference decoder's (JM) syntax-element trace
//! (#1105): every macroblock of every slice of the CAVLC clips in test_data, element by element.
//!
//! `tests/fixtures/<clip>.jm` is `scripts/avc_jm_trace_fixture.py <ldecod> <clip>` output (JM
//! 19.1 ldecod built with tracing; JM is not in the repository and CI needs none). The walk's
//! [`MbSyntax`] of each macroblock is written in the same form and compared line by line: the
//! first difference of each clip names the slice, macroblock and element (for residual blocks,
//! the block of its kind), which is where the walk left the reference decoder's parse.
//!
//! Residual blocks carry their coeff_token, levelVal, total_zeros and runVal values (JM's
//! values, from a trace patch documented in the script). The bit offsets pin the elements the
//! lines leave out (mvd, intra prediction modes): a length that differs from JM's moves the next
//! macroblock.

use super::slice_mbs::{parse_slice_macroblocks_traced, MbSyntax};
use crate::parse_avc;

/// The CAVLC clips with a JM trace fixture (`tests/fixtures/<stem>.jm`).
const CLIPS: [&str; 19] = [
    "avc_x264_baseline_aso_64x64",
    "avc_x264_baseline_slices4_64x64",
    "avc_x264_cavlc_400_48x32",
    "avc_x264_cavlc_400_noise_intra_qp32_96x64",
    "avc_x264_cavlc_400_noise_p_qp24_96x64",
    "avc_x264_cavlc_422_48x32",
    "avc_x264_cavlc_422_noise_qp26_64x48",
    "avc_x264_cavlc_422_noise_qp36_64x48",
    "avc_x264_cavlc_444_48x32",
    "avc_x264_cavlc_8x8dct_96x64",
    "avc_x264_cavlc_desat_intra_qp44_96x64",
    "avc_x264_cavlc_gray_intra_qp36_96x64",
    "avc_x264_cavlc_gray_pb_qp44_96x64",
    "avc_x264_cavlc_intra_64x48",
    "avc_x264_cavlc_lossless_10bit_48x32",
    "avc_x264_cavlc_pb_refs3_96x64",
    "avc_x264_cavlc_qp1_10bit_48x32",
    "avc_x264_cavlc_qp1_48x32",
    "avc_x264_cavlc_slices3_cip_qp44_96x64",
];

fn read(path: &str) -> Vec<u8> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    std::fs::read(root.join(path)).unwrap_or_else(|e| panic!("{path}: {e}"))
}

/// One fixture line of a macroblock.
fn line(slice: usize, mb: &MbSyntax) -> String {
    let offset = mb.offset.map_or("-".to_string(), |o| o.to_string());
    let mut out = format!("{slice} {} {offset}", mb.mb_addr);
    for e in &mb.elements {
        out.push(' ');
        out.push_str(e);
    }
    out
}

/// The walk of every slice NAL unit of `stem` in stream order: fixture lines, and whether each
/// slice was read to its trailing bits.
fn walk(stem: &str) -> (Vec<String>, Vec<bool>) {
    let stream = parse_avc(&read(&format!("../../test_data/{stem}.h264"))).unwrap();
    let mut lines = Vec::new();
    let mut complete = Vec::new();
    let slices = stream
        .nal_units
        .iter()
        .filter(|n| n.header.nal_unit_type.has_slice_header());
    for (k, nal) in slices.enumerate() {
        let walk = parse_slice_macroblocks_traced(nal, &stream.sps_map, &stream.pps_map)
            .unwrap_or_else(|e| panic!("{stem} slice {k}: {e}"));
        lines.extend(walk.syntax.iter().map(|mb| line(k, mb)));
        complete.push(walk.complete);
    }
    (lines, complete)
}

/// The residual blocks of one `<kind>:` element: three characters each, and `(...)` after a
/// block with coefficients.
fn blocks(body: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = body;
    while !rest.is_empty() {
        let mut n = rest.len().min(3);
        if rest[n..].starts_with('(') {
            n = rest.find(')').map_or(rest.len(), |k| k + 1);
        }
        out.push(&rest[..n]);
        rest = &rest[n..];
    }
    out
}

/// What differs between two blocks: coeff_token, a level, total_zeros or a run (decoding order).
fn block_difference(ours: &str, jm: &str) -> String {
    let split = |b: &str| -> (String, Vec<String>, String, Vec<char>) {
        let (token, rest) = b.split_at(b.len().min(3));
        let mut parts = rest.trim_matches(|c| c == '(' || c == ')').split('/');
        let levels = parts.next().unwrap_or("").split(',').map(String::from);
        let zeros = parts.next().unwrap_or("").to_string();
        let runs = parts.next().unwrap_or("").chars().collect();
        (
            token.to_string(),
            levels.filter(|l| !l.is_empty()).collect(),
            zeros,
            runs,
        )
    };
    let (a, b) = (split(ours), split(jm));
    if a.0 != b.0 {
        return format!(
            "coeff_token (TotalCoeff/TrailingOnes/table) ours {:?}, JM {:?}",
            a.0, b.0
        );
    }
    if let Some(j) = (0..a.1.len().max(b.1.len())).find(|&j| a.1.get(j) != b.1.get(j)) {
        return format!("level {j} ours {:?}, JM {:?}", a.1.get(j), b.1.get(j));
    }
    if a.2 != b.2 {
        return format!("total_zeros ours {:?}, JM {:?}", a.2, b.2);
    }
    if let Some(j) = (0..a.3.len().max(b.3.len())).find(|&j| a.3.get(j) != b.3.get(j)) {
        return format!("run {j} ours {:?}, JM {:?}", a.3.get(j), b.3.get(j));
    }
    format!("ours {ours:?}, JM {jm:?}")
}

/// Where two fixture lines first differ: the element, and inside a residual-block element the
/// block of its kind and the field of the block.
fn first_difference(ours: &str, jm: &str) -> String {
    let (a, b): (Vec<&str>, Vec<&str>) = (
        ours.split_whitespace().collect(),
        jm.split_whitespace().collect(),
    );
    let names = ["slice", "address", "bit offset"];
    for k in 0..a.len().max(b.len()) {
        let (x, y) = (a.get(k).copied(), b.get(k).copied());
        if x == y {
            continue;
        }
        let what = names
            .get(k)
            .map_or(format!("element {}", k - 2), |n| n.to_string());
        if let (Some(x), Some(y)) = (x, y) {
            if let (Some((kx, bx)), Some((ky, by))) = (x.split_once(':'), y.split_once(':')) {
                if kx == ky {
                    let (bx, by) = (blocks(bx), blocks(by));
                    let n = (0..bx.len().max(by.len()))
                        .find(|&n| bx.get(n) != by.get(n))
                        .unwrap_or(0);
                    let (p, q) = (
                        bx.get(n).copied().unwrap_or(""),
                        by.get(n).copied().unwrap_or(""),
                    );
                    return format!("{what} ({kx} block {n}: {})", block_difference(p, q));
                }
            }
        }
        return format!("{what}: ours {x:?}, JM {y:?}");
    }
    "equal".into()
}

#[test]
fn first_difference_names_the_block_and_its_field() {
    let line = |l: &str| format!("0 0 0 t0 c15 q0 L:100(1/0/0){l}");
    let cases = [
        ("200(3,-1/1/01)", "200(3,-2/1/01)", "L block 1: level 1"),
        ("200(3,-1/1/01)", "200(3,-1/2/02)", "L block 1: total_zeros"),
        ("200(3,-1/1/01)", "200(3,-1/1/10)", "L block 1: run 0"),
        ("200(3,-1/1/01)", "210(3,-1/1/01)", "L block 1: coeff_token"),
        ("000", "100(1/0/0)", "L block 1: coeff_token"),
    ];
    for (ours, jm, want) in cases {
        let got = first_difference(&line(ours), &line(jm));
        assert!(got.contains(want), "{got}");
    }
    assert_eq!(blocks("000100(1/0/0)000"), ["000", "100(1/0/0)", "000"]);
}

#[test]
fn every_cavlc_macroblock_matches_the_reference_decoder_trace() {
    let mut wrong = Vec::new();
    let mut checked = (0, 0);
    for stem in CLIPS {
        let fixture = String::from_utf8(read(&format!("tests/fixtures/{stem}.jm"))).unwrap();
        let jm: Vec<&str> = fixture.lines().filter(|l| !l.starts_with('#')).collect();
        let (ours, complete) = walk(stem);
        if let Some(k) = complete.iter().position(|&c| !c) {
            wrong.push(format!("{stem}: slice {k} not read to its trailing bits"));
        }
        let first = (0..ours.len().max(jm.len()))
            .find(|&k| ours.get(k).map(String::as_str) != jm.get(k).copied());
        if let Some(k) = first {
            match (ours.get(k), jm.get(k)) {
                (Some(o), Some(j)) => wrong.push(format!(
                    "{stem} line {k}: {}\n  ours {o}\n  JM   {j}",
                    first_difference(o, j)
                )),
                (Some(o), None) => wrong.push(format!("{stem}: the walk reads more: {o}")),
                (None, Some(j)) => wrong.push(format!("{stem}: the walk stops before: {j}")),
                (None, None) => {}
            }
        }
        checked.0 += 1;
        checked.1 += jm.len();
    }
    assert!(
        wrong.is_empty(),
        "{} clips differ:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
    assert_eq!(checked.0, CLIPS.len());
    assert!(checked.1 >= 1300, "{checked:?}");
}

/// The table entries (`tests/fixtures/avc_cavlc_tables.txt`) no clip of [`CLIPS`] decodes, as
/// "<table> <row> <entry>" (entry 0 for coded_block_pattern). Only the table oracle
/// (`cavlc_table_tests`) checks these. x264 does not code an I_NxN macroblock with these luma /
/// chroma patterns in clips of this size, and TotalCoeff 16 with 1-2 trailing ones at nC 2..7
/// or total_zeros 0 at TotalCoeff 8 are rare; a clip that decodes one of them shortens the
/// list.
const UNEXERCISED: &[&str] = &[
    "cbp_inter_12 7 0",
    "cbp_inter_12 13 0",
    "cbp_inter_12 14 0",
    "cbp_inter_12 15 0",
    "cbp_inter_12 37 0",
    "cbp_inter_12 38 0",
    "cbp_inter_12 40 0",
    "cbp_inter_12 42 0",
    "cbp_inter_12 43 0",
    "cbp_intra_03 10 0",
    "cbp_intra_12 6 0",
    "cbp_intra_12 10 0",
    "cbp_intra_12 16 0",
    "cbp_intra_12 19 0",
    "cbp_intra_12 20 0",
    "cbp_intra_12 24 0",
    "cbp_intra_12 31 0",
    "cbp_intra_12 33 0",
    "cbp_intra_12 35 0",
    "cbp_intra_12 36 0",
    "cbp_intra_12 39 0",
    "cbp_intra_12 40 0",
    "cbp_intra_12 44 0",
    "coeff_token_1 14 1",
    "coeff_token_1 16 1",
    "coeff_token_1 16 2",
    "coeff_token_2 16 1",
    "coeff_token_2 16 2",
    "total_zeros_4x4 8 0",
    "total_zeros_chroma_dc_422 1 6",
    "total_zeros_chroma_dc_422 2 6",
];

#[test]
fn the_clips_decode_every_cavlc_table_entry_but_the_listed_ones() {
    super::cavlc::coverage::start();
    for stem in CLIPS {
        walk(stem);
    }
    let hits = super::cavlc::coverage::finish();
    let reference = super::cavlc_table_tests::reference();
    let missing: Vec<String> = reference
        .keys()
        .filter(|(name, row, entry)| !hits.contains(&(name.as_str(), *row, *entry)))
        .map(|(name, row, entry)| format!("{name} {row} {entry}"))
        .collect();
    println!(
        "{} of {} entries decoded; not decoded:\n{}",
        reference.len() - missing.len(),
        reference.len(),
        missing.join("\n")
    );
    assert_eq!(missing, UNEXERCISED);
}
