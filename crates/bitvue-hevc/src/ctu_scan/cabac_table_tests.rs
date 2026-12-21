//! The CABAC tables of the walk against the reference decoder's (HM 20.0) tables, entry by
//! entry: initValue of every context variable of every syntax element for each initType
//! (Tables 9-5 - 9-37), rangeTabLps (Table 9-52) and transIdxLps / transIdxMps (Table 9-53).
//!
//! `tests/fixtures/hevc_cabac_tables.txt` is `scripts/hevc_cabac_table_fixture.py <HM source>`
//! output: numbers only, read from HM's ContextTables.h, TComCABACTables.cpp and
//! ContextModel.cpp (HM is not in the repository and CI needs none).

use super::contexts::{ELEMENTS, INIT_VALUE, NUM_CTX};
use super::engine::{RANGE_TAB_LPS, TRANS_IDX_LPS, TRANS_IDX_MPS};
use std::collections::BTreeSet;

fn fixture() -> Vec<Vec<String>> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let text = std::fs::read_to_string(root.join("tests/fixtures/hevc_cabac_tables.txt")).unwrap();
    text.lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
        .map(|l| l.split(' ').map(String::from).collect())
        .collect()
}

fn num(s: &str) -> usize {
    s.parse().unwrap_or_else(|e| panic!("{s}: {e}"))
}

/// Every initValue of the fixture is the walk's, and the walk has no initValue the fixture does
/// not have (initType 0 uses no inter or explicit rdpcm contexts).
#[test]
fn context_init_values_match_the_reference_decoder() {
    let mut mismatches = Vec::new();
    let mut seen = BTreeSet::new();
    let mut count = 0;
    for f in fixture().iter().filter(|f| f[0] == "init") {
        let (name, inc, init_type, value) = (&f[1], num(&f[2]), num(&f[3]), num(&f[4]));
        count += 1;
        let Some(&(_, first, n)) = ELEMENTS.iter().find(|(e, _, _)| e == name) else {
            mismatches.push(format!("{name}: no such element in the walk"));
            continue;
        };
        if inc >= n {
            mismatches.push(format!("{name} ctxInc {inc}: the walk has {n} contexts"));
            continue;
        }
        let ours = usize::from(INIT_VALUE[first + inc][init_type]);
        if ours != value {
            mismatches.push(format!(
                "{name} ctxInc {inc} initType {init_type}: ours {ours}, HM {value}"
            ));
        }
        seen.insert((first + inc, init_type));
    }
    for (idx, row) in INIT_VALUE.iter().enumerate() {
        for (t, &v) in row.iter().enumerate() {
            if v != 0 && !seen.contains(&(idx, t)) {
                let (name, inc) = super::contexts::element_of(idx);
                mismatches.push(format!(
                    "{name} ctxInc {inc} initType {t}: ours {v}, not in HM's tables"
                ));
            }
        }
    }
    assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
    assert_eq!(count, 495);
    assert_eq!(ELEMENTS.iter().map(|e| e.2).sum::<usize>(), NUM_CTX);
}

#[test]
fn range_and_transition_tables_match_the_reference_decoder() {
    let mut mismatches = Vec::new();
    let mut counts = (0, 0, 0);
    for f in fixture() {
        match f[0].as_str() {
            "range_lps" => {
                let (s, q, v) = (num(&f[1]), num(&f[2]), num(&f[3]));
                counts.0 += 1;
                if usize::from(RANGE_TAB_LPS[s][q]) != v {
                    mismatches.push(format!(
                        "rangeTabLps[{s}][{q}]: ours {}, HM {v}",
                        RANGE_TAB_LPS[s][q]
                    ));
                }
            }
            "trans_lps" | "trans_mps" => {
                let (s, v) = (num(&f[1]), num(&f[2]));
                let (table, name) = if f[0] == "trans_lps" {
                    counts.1 += 1;
                    (&TRANS_IDX_LPS, "transIdxLps")
                } else {
                    counts.2 += 1;
                    (&TRANS_IDX_MPS, "transIdxMps")
                };
                if usize::from(table[s]) != v {
                    mismatches.push(format!("{name}[{s}]: ours {}, HM {v}", table[s]));
                }
            }
            _ => {}
        }
    }
    assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
    assert_eq!(counts, (256, 64, 64));
}
