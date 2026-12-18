//! Golden digests of the frame header parser and the syntax tree on every VP9 clip, recorded
//! before `parse_frame_header_with_state` and `build_frame_tree` were split (#648): each frame
//! header (`Result` and the stream state after it, as `Debug` text), each packet's
//! `parse_vp9_with_state` stream and its `build_syntax_tree`. The same walk runs on damaged
//! copies (each packet truncated, or with a bit of its first 12 bytes flipped, parsed with the packet
//! after it), so the error
//! paths are pinned too.
//!
//! `sample_vp9.mkv` / `.webm` carry the same 60 packets as `sample_vp9.ivf` byte for byte, so
//! the IVF clips cover them. To re-record after an intentional output change, run with
//! `GOLDEN_PRINT=1`.

bitvue_test_alloc::install!();

use bitvue_vp9::syntax::build_syntax_tree;
use bitvue_vp9::{
    extract_frames, parse_frame_header_with_state, parse_vp9_with_state, Vp9HeaderState,
};
use std::fmt::Write;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;

fn fnv1a(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// The packets of every VP9 IVF clip in `test_data/`.
fn clips() -> Vec<(String, Vec<Vec<u8>>)> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../test_data");
    let mut paths: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| {
            let n = p.file_name().unwrap().to_string_lossy();
            n.contains("vp9") && n.ends_with(".ivf")
        })
        .collect();
    paths.sort();
    paths
        .into_iter()
        .map(|p| {
            let data = std::fs::read(&p).unwrap();
            let mut pos = 32;
            let mut packets = Vec::new();
            while pos + 12 <= data.len() {
                let size = u32::from_le_bytes(data[pos..pos + 4].try_into().unwrap()) as usize;
                packets.push(data[pos + 12..pos + 12 + size].to_vec());
                pos += 12 + size;
            }
            (
                p.file_name().unwrap().to_string_lossy().into_owned(),
                packets,
            )
        })
        .collect()
}

/// The frame header state and the `parse_vp9_with_state` state.
type States = (Vp9HeaderState, Vp9HeaderState);

/// The output text for packets parsed from `states` (left as after the last packet); a panic
/// is recorded, not propagated.
fn walk(packets: &[Vec<u8>], states: &mut States) -> String {
    let mut out = String::new();
    let r = catch_unwind(AssertUnwindSafe(|| {
        let (state, stream_state) = states;
        for (i, p) in packets.iter().enumerate() {
            match extract_frames(p) {
                Ok(frames) => {
                    for f in frames {
                        let h = parse_frame_header_with_state(f, state);
                        writeln!(out, "{i} header {h:?} {state:?}").unwrap();
                    }
                }
                Err(e) => writeln!(out, "{i} frames {e:?}").unwrap(),
            }
            match parse_vp9_with_state(p, stream_state) {
                Ok(s) => writeln!(
                    out,
                    "{i} stream {s:?}\n{i} tree {:?}",
                    build_syntax_tree(&s)
                )
                .unwrap(),
                Err(e) => writeln!(out, "{i} stream {e:?}").unwrap(),
            }
        }
    }));
    if r.is_err() {
        writeln!(out, "PANIC").unwrap();
    }
    out
}

/// Each packet cut to 0, 1, 1/4, 1/2 and 3/4 of its length, or with one of the first 96 bits
/// (the uncompressed header) flipped; each parsed with the next packet from the state the clean
/// stream has before it.
fn damaged(packets: &[Vec<u8>]) -> String {
    let mut out = String::new();
    let mut before = States::default();
    for (j, p) in packets.iter().enumerate() {
        let mut variants: Vec<Vec<u8>> = vec![Vec::new(), p[..1.min(p.len())].to_vec()];
        variants.extend((1..4).map(|k| p[..p.len() * k / 4].to_vec()));
        for bit in 0..(p.len() * 8).min(96) {
            let mut v = p.clone();
            v[bit / 8] ^= 0x80 >> (bit % 8);
            variants.push(v);
        }
        for (k, v) in variants.into_iter().enumerate() {
            let mut copy = packets[j..(j + 2).min(packets.len())].to_vec();
            copy[0] = v;
            let text = walk(&copy, &mut before.clone());
            if text.contains("PANIC") {
                eprintln!("packet {j} variant {k}: panic");
            }
            writeln!(out, "{j} {k} {:016x}", fnv1a(text.as_bytes())).unwrap();
        }
        walk(&packets[j..=j], &mut before);
    }
    out
}

/// `(clip, digest of the walk, digest of the damaged copies' walks)`.
const GOLDEN: &[(&str, u64, u64)] = &[
    ("sample_vp9.ivf", 0xde51b884f803c554, 0x3e75ece7e13275f4),
    (
        "vp9_libvpx_4160x16_tiles.ivf",
        0x51691394ac5c8d2a,
        0x5b6925d58152554d,
    ),
    (
        "vp9_libvpx_576x32_resize.ivf",
        0xdc2d44ba01eccccc,
        0x9d071502b3e4b1f0,
    ),
    ("vp9_test.ivf", 0x66a3df720e7490c5, 0x999b4ac7e86451b8),
];

#[test]
fn every_clip_parses_to_the_recorded_output() {
    let mut got = Vec::new();
    for (name, packets) in clips() {
        let full = walk(&packets, &mut States::default());
        assert!(!full.contains("PANIC"), "{name}");
        got.push((
            name,
            fnv1a(full.as_bytes()),
            fnv1a(damaged(&packets).as_bytes()),
        ));
    }
    if std::env::var_os("GOLDEN_PRINT").is_some() {
        for (n, a, b) in &got {
            println!("    (\"{n}\", 0x{a:016x}, 0x{b:016x}),");
        }
        return;
    }
    let want: Vec<(String, u64, u64)> = GOLDEN
        .iter()
        .map(|(n, a, b)| (n.to_string(), *a, *b))
        .collect();
    assert_eq!(got, want);
}
