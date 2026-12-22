//! The walk's CABAC context tables against the reference decoder's (VTM 24.0), entry by entry:
//! `initValue` of every context of every syntax element for each `initType` (Tables 51-127)
//! and its `shiftIdx`.
//!
//! `tests/fixtures/vvc_cabac_tables.txt` is `scripts/vvc_cabac_table_fixture.py <VTM source>`
//! output: numbers only, read from VTM's Contexts.cpp (VTM is not in the repository and CI
//! needs none). Lines: `init <element> <ctxInc> <initType> <initValue>` and
//! `shift <element> <ctxInc> <shiftIdx>`.

use crate::cabac_tables::{ELEMENTS, INIT_VALUE, NUM_CTX, SHIFT_IDX};
use std::collections::{BTreeMap, BTreeSet};

fn fixture() -> Vec<Vec<String>> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let text = std::fs::read_to_string(root.join("tests/fixtures/vvc_cabac_tables.txt")).unwrap();
    text.lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
        .map(|l| l.split(' ').map(String::from).collect())
        .collect()
}

fn num(s: &str) -> usize {
    s.parse().unwrap_or_else(|e| panic!("{s}: {e}"))
}

/// Element name → (first context, count).
fn elements() -> BTreeMap<&'static str, (usize, usize)> {
    ELEMENTS.iter().map(|&(n, o, c)| (n, (o, c))).collect()
}

/// The elements tile the context array without gaps or overlaps.
#[test]
fn elements_cover_every_context_once() {
    let mut next = 0;
    for &(name, off, n) in ELEMENTS {
        assert_eq!(off, next, "{name} starts at {off}, expected {next}");
        assert!(n > 0, "{name}");
        next += n;
    }
    assert_eq!(next, NUM_CTX);
}

/// Every initValue and shiftIdx of the fixture is the walk's, and the fixture names every
/// context of the walk for every initType.
#[test]
fn context_tables_match_the_reference_decoder() {
    let el = elements();
    let mut mismatches = Vec::new();
    let mut seen_init = BTreeSet::new();
    let mut seen_shift = BTreeSet::new();
    let mut lines = 0;
    for f in fixture() {
        lines += 1;
        let name = f[1].as_str();
        let &(off, n) = el
            .get(name)
            .unwrap_or_else(|| panic!("fixture element {name} unknown to the walk"));
        let inc = num(&f[2]);
        assert!(inc < n, "{name} ctxInc {inc} >= {n}");
        let ctx = off + inc;
        match f[0].as_str() {
            "init" => {
                let (t, want) = (num(&f[3]), num(&f[4]));
                let got = usize::from(INIT_VALUE[t][ctx]);
                if got != want {
                    mismatches.push(format!(
                        "initValue {name} ctxInc {inc} initType {t}: VTM {want}, walk {got}"
                    ));
                }
                assert!(seen_init.insert((ctx, t)), "{name} {inc} {t} twice");
            }
            "shift" => {
                let want = num(&f[3]);
                let got = usize::from(SHIFT_IDX[ctx]);
                if got != want {
                    mismatches.push(format!(
                        "shiftIdx {name} ctxInc {inc}: VTM {want}, walk {got}"
                    ));
                }
                assert!(seen_shift.insert(ctx), "{name} {inc} shift twice");
            }
            k => panic!("fixture line kind {k}"),
        }
    }
    assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
    assert_eq!(seen_init.len(), 3 * NUM_CTX, "initValues in the fixture");
    assert_eq!(seen_shift.len(), NUM_CTX, "shiftIdx values in the fixture");
    assert_eq!(lines, 4 * NUM_CTX);
}
