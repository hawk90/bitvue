//! `bitvue decode` run as a subprocess on clips edited from the checked-in fixtures, for bugs
//! whose symptom is the printed table or the exit status.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn test_data(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .unwrap()
        .join("test_data")
        .join(name)
}

fn decode(file: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_bitvue"))
        .arg("decode")
        .arg(file)
        .args(args)
        .output()
        .unwrap()
}

/// (Type, PTS) of each row of the frame table.
fn table_rows(stdout: &[u8]) -> Vec<(String, i64)> {
    String::from_utf8_lossy(stdout)
        .lines()
        .skip_while(|l| !l.starts_with("---"))
        .skip(1)
        .map_while(|l| {
            let cols: Vec<_> = l.split_whitespace().collect();
            let pts = cols.get(3)?.parse().ok()?;
            cols[0].parse::<usize>().ok()?;
            Some((cols[1].to_string(), pts))
        })
        .collect()
}

// #925 ─────────────────────────────────────────────────────────────────────────

/// `hevc_x265_cra_poc100_64x32.hevc` with an end of sequence NAL unit before its CRA: the CRA
/// has NoRaslOutputFlag 1, so its POC restarts at 36 and `--display-order` lists it and its
/// three pictures after all 100 of the first period, not between POC 36 and 37.
#[test]
fn hevc_display_order_puts_a_cra_after_eos_in_a_new_period() {
    let data = std::fs::read(test_data("hevc_x265_cra_poc100_64x32.hevc")).unwrap();
    let cra = data
        .windows(4)
        .position(|w| w == [0, 0, 1, 21 << 1])
        .unwrap();
    let mut edited = data[..cra].to_vec();
    edited.extend_from_slice(&[0, 0, 1, 36 << 1, 1]);
    edited.extend_from_slice(&data[cra..]);
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("eos_cra.hevc");
    std::fs::write(&file, edited).unwrap();

    let out = decode(&file, &["--hevc", "--display-order"]);
    assert!(out.status.success(), "{out:?}");
    let rows = table_rows(&out.stdout);
    assert_eq!(rows.len(), 104);
    let pts: Vec<_> = rows.iter().map(|(_, p)| *p).collect();
    let mut want: Vec<i64> = (0..100).collect();
    want.extend(36..=39);
    assert_eq!(pts, want);
    assert_eq!(rows[100].0, "CRA");

    // Decode order is untouched: the CRA is the 101st row, POC 36.
    let out = decode(&file, &["--hevc"]);
    assert!(out.status.success(), "{out:?}");
    assert_eq!(table_rows(&out.stdout)[100], ("CRA".to_string(), 36));
}

bitvue_test_alloc::install!();
