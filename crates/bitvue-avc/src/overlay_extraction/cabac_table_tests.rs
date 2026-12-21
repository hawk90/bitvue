//! The CABAC tables of [`super::cabac`] and [`super::cabac_init`] against the reference
//! decoder's (JM 19.1: ctx_tables.h, biaridecod.h, cabac.c), entry by entry (#1022).
//! `tests/fixtures/avc_cabac_tables.txt` is `scripts/avc_cabac_table_fixture.py` output: JM's
//! numbers in the standard's ctxIdx layout (the script holds the map from JM's per-element
//! context arrays to ctxIdx, Table 9-34).
//!
//! `cabac_init` was generated from the same fixture, so for the (m, n) values this is a check
//! that nothing was edited since and that every ctxIdx a slice type uses has a value; that the
//! layout is right is what the clips check (`jm_oracle_tests` decodes every syntax element of
//! the CABAC clips like JM, and lists the ctxIdx no clip decodes). The first entries of Table 9-12
//! are also typed in below from the standard, independently of JM.

use std::collections::BTreeMap;

use super::cabac::{RANGE_LPS, TRANS_LPS, TRANS_MPS};
use super::cabac_init::{CABAC_INIT_MN, LAST8X8, SIG8X8_FIELD, SIG8X8_FRAME};

/// (table, row, entry) -> value(s) as text.
type Tables = BTreeMap<(String, usize, usize), String>;

/// The fixture's entries. `init` lines are keyed ("init", ctxIdx, column) with column 0 for I
/// and SI slices and 1 + cabac_init_idc.
fn reference() -> Tables {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/avc_cabac_tables.txt"
    );
    let text = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{path}: {e}"));
    let mut out = Tables::new();
    for line in text.lines().filter(|l| !l.starts_with('#')) {
        let f: Vec<&str> = line.split_whitespace().collect();
        let n = |k: usize| {
            f[k].parse::<usize>()
                .unwrap_or_else(|e| panic!("{line}: {e}"))
        };
        let (key, value) = match f[0] {
            "init" => {
                let column = match f[2] {
                    "I" => 0,
                    idc => 1 + idc.parse::<usize>().unwrap(),
                };
                (("init".into(), n(1), column), f[3..].join(" "))
            }
            "range_lps" => ((f[0].into(), n(1), n(2)), f[3].into()),
            _ => ((f[0].into(), n(1), 0), f[2].into()),
        };
        assert!(out.insert(key, value).is_none(), "{line}: listed twice");
    }
    out
}

/// Our tables in the fixture's form; (m, n) only for the ctxIdx the fixture lists (the others
/// are (0, 0) and checked to be).
fn ours(listed: &Tables) -> Tables {
    let mut out = Tables::new();
    for (k, row) in CABAC_INIT_MN.iter().enumerate() {
        for (c, &(m, n)) in row.iter().enumerate() {
            let key = ("init".to_string(), k, c);
            if listed.contains_key(&key) {
                out.insert(key, format!("{m} {n}"));
            } else {
                assert_eq!(
                    (m, n),
                    (0, 0),
                    "ctxIdx {k} column {c}: unused, should be (0, 0)"
                );
            }
        }
    }
    for (s, row) in RANGE_LPS.iter().enumerate() {
        for (q, v) in row.iter().enumerate() {
            out.insert(("range_lps".into(), s, q), v.to_string());
        }
    }
    let rows: [(&str, &[u8]); 5] = [
        ("trans_lps", &TRANS_LPS),
        ("trans_mps", &TRANS_MPS),
        ("sig8x8_frame", &SIG8X8_FRAME),
        ("sig8x8_field", &SIG8X8_FIELD),
        ("last8x8", &LAST8X8),
    ];
    for (name, table) in rows {
        for (i, v) in table.iter().enumerate() {
            out.insert((name.into(), i, 0), v.to_string());
        }
    }
    out
}

#[test]
fn every_cabac_table_entry_matches_the_reference_decoder() {
    let jm = reference();
    let ours = ours(&jm);
    let mut wrong = Vec::new();
    for key in jm
        .keys()
        .chain(ours.keys().filter(|k| !jm.contains_key(*k)))
    {
        let (a, b) = (ours.get(key), jm.get(key));
        if a != b {
            let (name, row, entry) = key;
            let what = match name.as_str() {
                "init" => format!(
                    "init ctxIdx {row} {}",
                    [
                        "I/SI",
                        "cabac_init_idc 0",
                        "cabac_init_idc 1",
                        "cabac_init_idc 2"
                    ][*entry]
                ),
                "range_lps" => format!("rangeTabLPS pStateIdx {row} qCodIRangeIdx {entry}"),
                _ => format!("{name} {row}"),
            };
            wrong.push(format!("{what}: ours {a:?}, JM {b:?}"));
        }
    }
    assert!(
        wrong.is_empty(),
        "{} entries differ:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
    // (m, n): 11 + 963 ctxIdx for I / SI, 49 + 963 for each cabac_init_idc; 256 rangeTabLPS,
    // 2 x 64 transIdx, 3 x 63 map entries.
    let inits = jm.keys().filter(|k| k.0 == "init").count();
    assert_eq!(inits, 974 + 3 * 1012);
    assert_eq!(jm.len(), inits + 256 + 128 + 189);
}

/// Table 9-12 (ctxIdx 0..10, every slice type) as printed in the standard, not from JM.
#[test]
fn table_9_12_from_the_standard() {
    let want = [
        (20, -15),
        (2, 54),
        (3, 74),
        (20, -15),
        (2, 54),
        (3, 74),
        (-28, 127),
        (-23, 104),
        (-6, 53),
        (-1, 54),
        (7, 51),
    ];
    for (k, &mn) in want.iter().enumerate() {
        assert_eq!(CABAC_INIT_MN[k][0], mn, "ctxIdx {k}");
    }
    // Table 9-13, mb_skip_flag of P slices (ctxIdx 11) and Table 9-14, of B slices (24), by
    // cabac_init_idc: the values the skip-run walk used before #1022.
    let p: Vec<_> = (1..4).map(|c| CABAC_INIT_MN[11][c]).collect();
    assert_eq!(p, [(23, 33), (22, 25), (29, 16)]);
    let b: Vec<_> = (1..4).map(|c| CABAC_INIT_MN[24][c]).collect();
    assert_eq!(b, [(18, 64), (26, 34), (20, 40)]);
}
