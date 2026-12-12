//! Oracle test for #953: the frame each reference of every frame points to, over every
//! multi-frame AV1 IVF clip of `test_data/` (the fuzz-corrupted ones aside).
//!
//! `reference_pictures_oracle.txt` is the output of `scripts/av1_reference_oracle.py`, which reads the clips' frame
//! headers with FFmpeg's `trace_headers` filter (an AV1 reader written independently of this
//! repository) and replays the DPB slots in Python. Here the same clips go through this crate's
//! `PacketHeaders` and `PictureTracker`. One cell per packet: `-` when the packet shows no inter
//! frame, else the frame of LAST..ALTREF (`_` for an empty slot), prefixed `=` for a repeated
//! picture (`show_existing_frame`): the references it was decoded against.

use bitvue_av1_codec::ivf::parse_ivf_frames;
use bitvue_av1_codec::overlay_extraction::find_sequence_header;
use bitvue_av1_codec::{PacketHeaders, PictureTracker, ShownReferences};

/// `(clip, cells)` from `reference_pictures_oracle.txt`.
fn expected() -> Vec<(&'static str, &'static str)> {
    include_str!("reference_pictures_oracle.txt")
        .lines()
        .map(|line| line.split_once('\t').unwrap())
        .collect()
}

/// The cells `PictureTracker` gives for `clip`, as the oracle file spells them.
fn cells(clip: &str) -> String {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../test_data")
        .join(clip);
    let data = std::fs::read(path).unwrap();
    let (_, frames) = parse_ivf_frames(&data).unwrap();
    let seq = find_sequence_header(&frames).unwrap().1;
    let mut packets = PacketHeaders::new();
    let mut tracker = PictureTracker::new(seq.enable_order_hint);
    let refs: Vec<_> = frames
        .iter()
        .map(|frame| {
            let headers = packets.read(&frame.data).expect("every packet reads");
            let repeats = headers.iter().any(|h| h.show_existing_frame);
            (repeats, tracker.packet(&headers))
        })
        .collect();
    let display = tracker.display_frames();
    let spell = |refs: &ShownReferences| {
        refs.pictures
            .iter()
            .map(|p| p.map_or("_".to_string(), |p| display.frame_of(p).to_string()))
            .collect::<Vec<_>>()
            .join(",")
    };
    refs.iter()
        .enumerate()
        .map(|(i, (repeats, refs))| match refs {
            Some(refs) => spell(refs),
            // A repeat: the references its picture was decoded against.
            None => match tracker.last()[i].and_then(|p| tracker.pictures()[p].references()) {
                Some(refs) if *repeats => format!("={}", spell(&refs)),
                _ => "-".to_string(),
            },
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[test]
fn every_reference_points_to_the_frame_ffmpeg_replays() {
    let mut failures = Vec::new();
    for (clip, expected) in expected() {
        let got = cells(clip);
        if got != expected {
            failures.push(format!("{clip}\n  ffmpeg: {expected}\n  bitvue: {got}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// The table covers every multi-frame AV1 IVF clip, so a new clip is not silently left out.
#[test]
fn the_table_covers_every_multi_frame_av1_clip() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test_data");
    let mut clips: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.ends_with(".ivf") && !name.contains("fuzz"))
        .filter(|name| {
            let data = std::fs::read(
                std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../../test_data")
                    .join(name),
            )
            .unwrap();
            data.get(8..12) == Some(b"AV01".as_slice())
                && parse_ivf_frames(&data).is_ok_and(|(_, f)| f.len() > 1)
        })
        .collect();
    clips.sort();
    let mut listed: Vec<String> = expected().iter().map(|(c, _)| c.to_string()).collect();
    listed.sort();
    assert_eq!(clips, listed);
}

/// The case #953 was filed for, spelled out: frame 3 of `av1_aomenc_testsrc2.ivf`.
#[test]
fn aomenc_frame_3_references_frames_2_1_0_0_5_0_11() {
    let row = cells("av1_aomenc_testsrc2.ivf");
    assert_eq!(row.split(' ').nth(3), Some("2,1,0,0,5,0,11"));
}

bitvue_test_alloc::install!();
