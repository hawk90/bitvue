//! The frame bytes the MCP tools point at for VP9 superframes: every offset / size a tool
//! returns must cover exactly the frame the superframe index gives (the 2nd and later frames of
//! a superframe start inside the IVF packet, the last one ends before the index). Uses the
//! synthetic streams of `bitvue-vp9`'s FFmpeg trace oracle, which have superframes with hidden
//! and show_existing_frame frames.

use serde_json::{json, Value};
use std::io::Write;
use std::process::{Command, Stdio};

const FIXTURES: [&str; 4] = [
    "synth_p0_features",
    "synth_p1_444",
    "synth_p2_high_bitdepth",
    "synth_p3_rgb_422",
];

fn root() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .unwrap()
        .to_path_buf()
}

fn call(requests: &[Value]) -> Vec<Value> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_bitvue-mcp-server"))
        .current_dir(root())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    for r in requests {
        writeln!(stdin, "{r}").unwrap();
    }
    drop(stdin);
    let out = child.wait_with_output().unwrap();
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(|l| {
            let r: Value = serde_json::from_str(l).unwrap();
            serde_json::from_str(r["result"]["content"][0]["text"].as_str().unwrap()).unwrap()
        })
        .collect()
}

fn tool(id: usize, name: &str, arguments: Value) -> Value {
    json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":name,"arguments":arguments}})
}

/// `(offset, size)` in the file of every frame: each IVF packet split by its superframe index
/// (VP9 Annex B), read here on its own, not with the indexer's code.
fn frames_of(file: &[u8]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut pos = u16::from_le_bytes([file[6], file[7]]) as usize;
    while pos + 12 <= file.len() {
        let size = u32::from_le_bytes(file[pos..pos + 4].try_into().unwrap()) as usize;
        let start = pos + 12;
        let packet = &file[start..start + size];
        let marker = *packet.last().unwrap();
        let count = usize::from(marker & 7) + 1;
        let mag = usize::from((marker >> 3) & 3) + 1;
        let index = 2 + mag * count;
        if marker & 0xe0 == 0xc0 && size >= index && packet[size - index] == marker {
            let mut at = start;
            for k in 0..count {
                let field = &packet[size - index + 1 + k * mag..][..mag];
                let len = field
                    .iter()
                    .rev()
                    .fold(0usize, |v, &b| (v << 8) | usize::from(b));
                out.push((at, len));
                at += len;
            }
        } else {
            out.push((start, size));
        }
        pos = start + size;
    }
    out
}

fn span(v: &Value) -> (usize, usize) {
    (
        v["offset"].as_u64().unwrap() as usize,
        v["size"].as_u64().unwrap() as usize,
    )
}

#[test]
fn every_offset_and_size_a_tool_returns_is_the_frame_of_the_superframe_index() {
    let mut superframe_frames = 0;
    for name in FIXTURES {
        let path = format!("crates/bitvue-vp9/tests/fixtures/{name}.ivf");
        let file = std::fs::read(root().join(&path)).unwrap();
        let frames = frames_of(&file);
        if name == "synth_p0_features" {
            // FFmpeg's vp9_superframe_split of this stream (recorded with -f framemd5).
            let sizes: Vec<usize> = frames.iter().map(|f| f.1).collect();
            assert_eq!(sizes, [51, 23, 32, 23, 1, 18, 1, 17, 1, 1]);
        }
        let n = frames.len();
        let mut requests = vec![
            tool(0, "load_file", json!({"path": path, "stream": "A"})),
            tool(1, "load_file", json!({"path": path, "stream": "B"})),
            tool(2, "search_syntax", json!({"limit": 1000})),
            tool(3, "get_gop_structure", json!({"max_frames": 1000})),
        ];
        for i in 0..n {
            requests.push(tool(4 + 2 * i, "analyze_frame", json!({"frame_index": i})));
            requests.push(tool(
                5 + 2 * i,
                "compare_streams",
                json!({"frame_index": i}),
            ));
        }
        let r = call(&requests);
        assert_eq!(r[0]["frame_count"], n, "{name}");
        let check = |what: &str, i: usize, got: (usize, usize)| {
            assert_eq!(got, frames[i], "{name} {what} frame {i}");
            assert_eq!(
                &file[got.0..got.0 + got.1],
                &file[frames[i].0..frames[i].0 + frames[i].1],
                "{name} {what} frame {i} bytes"
            );
        };
        let found = r[2]["results"].as_array().unwrap();
        assert_eq!(found.len(), n, "{name}");
        for f in found {
            check(
                "search_syntax",
                f["frame_index"].as_u64().unwrap() as usize,
                span(f),
            );
        }
        for (i, f) in r[3]["frames"].as_array().unwrap().iter().enumerate() {
            assert_eq!(
                f["size"].as_u64().unwrap() as usize,
                frames[i].1,
                "{name} gop {i}"
            );
        }
        for i in 0..n {
            check("analyze_frame", i, span(&r[4 + 2 * i]));
            check("compare_streams A", i, span(&r[5 + 2 * i]["stream_a"]));
            check("compare_streams B", i, span(&r[5 + 2 * i]["stream_b"]));
        }
        superframe_frames += frames
            .windows(2)
            .filter(|w| w[0].0 + w[0].1 == w[1].0)
            .count();
    }
    // The 2nd and later frames of superframes were among them.
    assert!(superframe_frames >= 3, "{superframe_frames}");
}

bitvue_test_alloc::install!();
