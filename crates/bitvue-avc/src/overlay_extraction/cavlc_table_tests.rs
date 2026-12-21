//! The CAVLC tables of [`super::cavlc`] against the reference decoder's (JM 19.1 ldecod vlc.c /
//! vlc.h), entry by entry (#1105). `tests/fixtures/avc_cavlc_tables.txt` is
//! `scripts/avc_cavlc_table_fixture.py` output: the numbers of JM's tables in the standard's
//! indexing, one codeword (or coded_block_pattern codeNum) per line.
//!
//! The clips do not decode every entry (`jm_oracle_tests` lists the ones they leave out), so this
//! is the check of the entries no clip reaches.

use std::collections::BTreeMap;

use super::cavlc::{
    Vlc, CBP_INTER, CBP_INTER_NO_CHROMA_CBP, CBP_INTRA, CBP_INTRA_NO_CHROMA_CBP, COEFF_TOKEN,
    COEFF_TOKEN_CHROMA_DC, RUN_BEFORE, TOTAL_ZEROS_4X4, TOTAL_ZEROS_CHROMA_DC_420,
    TOTAL_ZEROS_CHROMA_DC_422,
};

/// (table, row, entry) -> codeword "<length> <bits>" or coded_block_pattern value.
pub(super) type Tables = BTreeMap<(String, usize, usize), String>;

/// The fixture's entries.
pub(super) fn reference() -> Tables {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/avc_cavlc_tables.txt"
    );
    let text = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{path}: {e}"));
    let mut out = Tables::new();
    for line in text.lines().filter(|l| !l.starts_with('#')) {
        let f: Vec<&str> = line.split_whitespace().collect();
        let n = |k: usize| {
            f[k].parse::<usize>()
                .unwrap_or_else(|e| panic!("{line}: {e}"))
        };
        let key = if f[0].starts_with("cbp_") {
            (f[0].to_string(), n(1), 0)
        } else {
            (f[0].to_string(), n(1), n(2))
        };
        let value = if f[0].starts_with("cbp_") {
            f[2..].join(" ")
        } else {
            f[3..].join(" ")
        };
        assert!(out.insert(key, value).is_none(), "{line}: listed twice");
    }
    out
}

/// Our tables in the fixture's form.
fn ours() -> Tables {
    let mut out = Tables::new();
    let mut vlc = |name: &str, row: usize, entry: usize, (len, code): Vlc| {
        if len > 0 {
            let bits = format!("{code:0width$b}", width = usize::from(len));
            out.insert((name.to_string(), row, entry), format!("{len} {bits}"));
        }
    };
    for (c, table) in COEFF_TOKEN.iter().enumerate() {
        for (tc, row) in table.iter().enumerate() {
            for (t1, &v) in row.iter().enumerate() {
                vlc(&format!("coeff_token_{c}"), tc, t1, v);
            }
        }
    }
    for (name, table) in ["420", "422"].iter().zip(&COEFF_TOKEN_CHROMA_DC) {
        for (tc, row) in table.iter().enumerate() {
            for (t1, &v) in row.iter().enumerate() {
                vlc(&format!("coeff_token_chroma_dc_{name}"), tc, t1, v);
            }
        }
    }
    let rows: [(&str, Vec<&[Vlc]>); 4] = [
        (
            "total_zeros_4x4",
            TOTAL_ZEROS_4X4.iter().map(|r| &r[..]).collect(),
        ),
        (
            "total_zeros_chroma_dc_420",
            TOTAL_ZEROS_CHROMA_DC_420.iter().map(|r| &r[..]).collect(),
        ),
        (
            "total_zeros_chroma_dc_422",
            TOTAL_ZEROS_CHROMA_DC_422.iter().map(|r| &r[..]).collect(),
        ),
        ("run_before", RUN_BEFORE.iter().map(|r| &r[..]).collect()),
    ];
    for (name, table) in rows {
        for (i, row) in table.iter().enumerate() {
            for (k, &v) in row.iter().enumerate() {
                vlc(name, i + 1, k, v);
            }
        }
    }
    let cbp: [(&str, &[u8]); 4] = [
        ("cbp_intra_12", &CBP_INTRA),
        ("cbp_inter_12", &CBP_INTER),
        ("cbp_intra_03", &CBP_INTRA_NO_CHROMA_CBP),
        ("cbp_inter_03", &CBP_INTER_NO_CHROMA_CBP),
    ];
    for (name, table) in cbp {
        for (k, v) in table.iter().enumerate() {
            out.insert((name.to_string(), k, 0), v.to_string());
        }
    }
    out
}

#[test]
fn every_cavlc_table_entry_matches_the_reference_decoder() {
    let (jm, ours) = (reference(), ours());
    let mut wrong = Vec::new();
    for key in jm
        .keys()
        .chain(ours.keys().filter(|k| !jm.contains_key(*k)))
    {
        let (a, b) = (ours.get(key), jm.get(key));
        if a != b {
            let (name, row, entry) = key;
            wrong.push(format!(
                "{name} row {row} entry {entry}: ours {a:?}, JM {b:?}"
            ));
        }
    }
    assert!(
        wrong.is_empty(),
        "{} entries differ:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
    assert_eq!(jm.len(), 451 + 128);
}
