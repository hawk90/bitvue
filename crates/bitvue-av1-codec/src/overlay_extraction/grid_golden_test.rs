//! Characterization of the six grid extractors (QP, MV, energy, bit, prediction mode, transform):
//! the complete `Debug` text of every result (grid, or the error message) is folded into one
//! pinned FNV-1a digest + length per extractor, over (a) every frame of several real clips and
//! (b) synthetic frames covering the failure paths (no tile bytes, zero/huge/overflowing sizes,
//! unparseable tile bytes, empty / out-of-frame / zero-sized / frame-straddling coding units).
//!
//! The digests were recorded BEFORE the extractors' shared prologue/fill code was refactored (#557)
//! and did not change with it. The behaviour decisions of #557 that followed changed only what the
//! comments at each constant say (energy/bit errors, the synthetic prediction mode/transform
//! fill). To print the current values run with `GOLDEN_PRINT=1`.

use super::*;
use crate::frame_header_full::RefFrameState;
use crate::obu::{ObuIterator, ObuType};
use crate::symbol::ResidualBlockStats;
use crate::tile::{CodingUnit, MotionVector, PredictionMode, RefFrame, TxSize};

const KINDS: [&str; 6] = ["qp", "mv", "energy", "bit", "pred", "tx"];

const CLIPS: [(&str, &[u8]); 10] = [
    (
        "av1_test",
        include_bytes!("../../../../test_data/av1_test.ivf"),
    ),
    (
        "tiles5",
        include_bytes!("../../../../test_data/av1_aomenc_tiles5.ivf"),
    ),
    (
        "testsrc2",
        include_bytes!("../../../../test_data/av1_aomenc_testsrc2.ivf"),
    ),
    (
        "globalmotion",
        include_bytes!("../../../../test_data/av1_aomenc_globalmotion.ivf"),
    ),
    (
        "lossless_tiled",
        include_bytes!("../../../../test_data/av1_aomenc_lossless_tiled.ivf"),
    ),
    (
        "intrabc_glyphs",
        include_bytes!("../../../../test_data/av1_aomenc_intrabc_glyphs.ivf"),
    ),
    (
        "odd_194x72",
        include_bytes!("../../../../test_data/av1_aomenc_194x72.ivf"),
    ),
    (
        "palette_114x136",
        include_bytes!("../../../../test_data/av1_aomenc_114x136_palette.ivf"),
    ),
    (
        "superres",
        include_bytes!("../../../../test_data/av1_aomenc_superres.ivf"),
    ),
    (
        "svtav1_testsrc2",
        include_bytes!("../../../../test_data/av1_svtav1_testsrc2.ivf"),
    ),
];

const MAX_FRAMES_PER_CLIP: usize = 12;

struct Fnv {
    hash: u64,
    len: usize,
}

impl Fnv {
    fn new() -> Self {
        Fnv {
            hash: 0xcbf2_9ce4_8422_2325,
            len: 0,
        }
    }
    fn feed(&mut self, text: &str) {
        for b in text.bytes() {
            self.hash ^= u64::from(b);
            self.hash = self.hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        self.len += text.len();
    }
}

fn err_text<T: std::fmt::Debug>(r: Result<T, bitvue_engine::BitvueError>) -> String {
    match r {
        Ok(v) => rounded_floats(&format!("Ok({v:?})")),
        Err(e) => format!("Err({e})"),
    }
}

/// `text` with every non-integer number rounded to 10 significant digits. The bit grid's costs
/// come from `f64::log2`, whose last bits differ between the macOS and the Linux libm, so the
/// digest of the full-precision text was not the same on every CI runner.
fn rounded_floats(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut token = String::new();
    let flush = |token: &mut String, out: &mut String| {
        match token.parse::<f64>() {
            Ok(v) if token.contains('.') => {
                let r: f64 = format!("{v:.9e}").parse().unwrap();
                out.push_str(&format!("{r:?}"));
            }
            _ => out.push_str(token),
        }
        token.clear();
    };
    for c in text.chars() {
        let continues = c.is_ascii_digit()
            || c == '.'
            || (!token.is_empty() && (c == 'e' || c == 'E'))
            || ((c == '-' || c == '+') && (token.is_empty() || token.ends_with(['e', 'E'])));
        if continues {
            token.push(c);
        } else {
            flush(&mut token, &mut out);
            out.push(c);
        }
    }
    flush(&mut token, &mut out);
    out
}

#[test]
fn rounded_floats_keeps_integers_and_rounds_only_the_fraction_digits() {
    assert_eq!(
        rounded_floats("Ok(G { bits: [0.30000000000000004, 12, -1.5e-7, 2.0], w: 4 })"),
        "Ok(G { bits: [0.3, 12, -1.5e-7, 2.0], w: 4 })"
    );
    assert_eq!(rounded_floats("x1-2 e9"), "x1-2 e9");
    assert_eq!(
        rounded_floats("1.0000000001234"),
        rounded_floats("1.0000000001235")
    );
}

/// The Debug text of what each extractor returns for `parsed`, in `KINDS` order.
fn all_grids(parsed: &ParsedFrame) -> [String; 6] {
    [
        err_text(extract_qp_grid_from_parsed(parsed, 0, 32)),
        err_text(extract_mv_grid_from_parsed(parsed)),
        err_text(extract_energy_grid_from_parsed(parsed)),
        err_text(extract_bit_grid_from_parsed(parsed)),
        err_text(extract_prediction_mode_grid_from_parsed(parsed)),
        err_text(extract_transform_grid_from_parsed(parsed)),
    ]
}

fn fold(acc: &mut [Fnv; 6], label: &str, texts: &[String; 6]) {
    for (a, t) in acc.iter_mut().zip(texts) {
        a.feed(label);
        a.feed(t);
    }
}

fn count_errs(counts: &mut [usize; 6], texts: &[String; 6]) {
    for (c, t) in counts.iter_mut().zip(texts) {
        if t.starts_with("Err(") {
            *c += 1;
        }
    }
}

fn printing() -> bool {
    std::env::var_os("GOLDEN_PRINT").is_some()
}

fn clip_frames(ivf: &[u8]) -> Vec<ParsedFrame> {
    let (_h, packets) = crate::parse_ivf_frames(ivf).unwrap();
    let seq = packets
        .iter()
        .find_map(|p| {
            let mut obus = ObuIterator::new(&p.data);
            while let Some(Ok(f)) = obus.next_obu_with_offset() {
                if f.obu.header.obu_type == ObuType::SequenceHeader {
                    return Some(p.data[f.offset..f.offset + f.consumed].to_vec());
                }
            }
            None
        })
        .unwrap();
    let mut state = RefFrameState::new();
    packets
        .iter()
        .take(MAX_FRAMES_PER_CLIP)
        .map(|p| {
            let bytes = [seq.as_slice(), p.data.as_slice()].concat();
            ParsedFrame::parse_with_ref_state(&bytes, &mut state).unwrap()
        })
        .collect()
}

fn check(name: &str, acc: &[Fnv; 6], golden: [(u64, usize); 6]) {
    if printing() {
        for (k, a) in KINDS.iter().zip(acc) {
            println!("GOLDEN {name} {k} ({}, {})", a.hash, a.len);
        }
        return;
    }
    for ((k, a), g) in KINDS.iter().zip(acc).zip(golden) {
        assert_eq!((a.hash, a.len), g, "{name}: {k} grid changed");
    }
}

#[test]
fn real_clips_give_the_same_grids() {
    let mut acc: [Fnv; 6] = std::array::from_fn(|_| Fnv::new());
    let mut err_counts = [0usize; 6];
    let mut total = 0usize;
    for (name, ivf) in CLIPS {
        for (i, parsed) in clip_frames(ivf).iter().enumerate() {
            let texts = all_grids(parsed);
            total += 1;
            count_errs(&mut err_counts, &texts);
            fold(&mut acc, &format!("{name}#{i}:"), &texts);
        }
    }
    if printing() {
        println!("GOLDEN real total {total} err_counts {err_counts:?}");
    } else {
        assert_eq!(total, REAL_TOTAL);
        assert_eq!(err_counts, REAL_ERR, "frames that produce an error");
    }
    check("real", &acc, REAL_GOLDEN);
}

/// A frame of `width` x `height` with `tile_len` tile bytes; `units` is its cached decode (none:
/// the extractor parses the tile bytes itself).
fn frame_with(
    width: u32,
    height: u32,
    tile_len: usize,
    units: Option<Vec<CodingUnit>>,
) -> ParsedFrame {
    let mut parsed = ParsedFrame::parse(&[]).unwrap();
    parsed.dimensions.width = width;
    parsed.dimensions.height = height;
    parsed.tile_data = std::sync::Arc::from(vec![0u8; tile_len]);
    parsed.decoded = units.map(|units| ParsedCodingUnits {
        units: std::sync::Arc::new(units),
        outcome: Default::default(),
    });
    parsed
}

/// Deterministic, varied coding units: sizes 0..=128, some straddling the frame edge, some wholly
/// outside it, with every field a grid extractor reads varied.
fn synthetic_units(width: u32, height: u32, count: usize) -> Vec<CodingUnit> {
    let mut s = 0x9e37_79b9_7f4a_7c15u64 ^ (u64::from(width) << 20) ^ u64::from(height);
    let mut next = move || {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        s
    };
    let modes = [
        PredictionMode::DcPred,
        PredictionMode::VPred,
        PredictionMode::HPred,
        PredictionMode::D45Pred,
        PredictionMode::D135Pred,
    ];
    let txs = [
        TxSize::Tx4x4,
        TxSize::Tx8x8,
        TxSize::Tx16x16,
        TxSize::Tx32x32,
        TxSize::Tx64x64,
    ];
    let refs = [
        RefFrame::Intra,
        RefFrame::Last,
        RefFrame::Golden,
        RefFrame::BwdRef,
    ];
    (0..count)
        .map(|_| {
            let r = next();
            let size = [0u32, 4, 8, 16, 32, 64, 128][(r % 7) as usize];
            let x = ((next() % u64::from(width + 80)) as u32) & !3;
            let y = ((next() % u64::from(height + 80)) as u32) & !3;
            let r = next();
            let mut cu = CodingUnit::new(x, y, size, [size, size / 2, size][(r % 3) as usize]);
            cu.mode = modes[(r >> 3) as usize % modes.len()];
            cu.tx_size = txs[(r >> 6) as usize % txs.len()];
            cu.skip = (r >> 9) & 1 == 1;
            cu.use_intrabc = (r >> 10) % 11 == 0;
            cu.ref_frames = [refs[(r >> 12) as usize % 4], refs[(r >> 14) as usize % 4]];
            cu.mv = [
                MotionVector::new((r >> 16) as i32 % 777 - 300, (r >> 26) as i32 % 91 - 40),
                MotionVector::new(
                    i32::MAX - (r >> 40) as i32 % 3,
                    i32::MIN + (r >> 44) as i32 % 3,
                ),
            ];
            cu.qp = ((r >> 20) % 3 == 0).then_some((r >> 22) as i16 % 255);
            cu.residual = ((r >> 30) % 4 != 0).then_some(ResidualBlockStats {
                all_zero: false,
                nonzero_count: 1,
                sum_abs_level: (r >> 32) % 100_000,
                max_level: 1,
                dc_sign_value: None,
            });
            cu.bits = ((r >> 8) % 5000) as f64 * 0.37;
            cu.symbols = ((r >> 18) % 900) as u32;
            cu.partition_bits = ((r >> 28) % 40) as f64 * 0.5;
            cu.partition_symbols = ((r >> 38) % 20) as f64;
            cu
        })
        .collect()
}

#[test]
fn synthetic_frames_give_the_same_grids_and_errors() {
    let dims = [
        (0, 0),
        (0, 40),
        (40, 0),
        (1, 1),
        (15, 17),
        (16, 16),
        (63, 63),
        (64, 64),
        (65, 65),
        (130, 65),
        (200, 100),
        (1920, 1080),
        (8192, 4320),
        (16000, 16000),
        (32768, 32768),
        (3_000_000, 1),
        (1, 3_000_000),
        (u32::MAX, u32::MAX),
    ];
    let mut acc: [Fnv; 6] = std::array::from_fn(|_| Fnv::new());
    let mut err_counts = [0usize; 6];
    let mut total = 0usize;
    for (w, h) in dims {
        // Units only where the frame is small enough to hold them (the extractors allocate grids).
        let small = u64::from(w) * u64::from(h) <= 2_000_000;
        for tile_len in [0usize, 1, 64] {
            for variant in 0..3 {
                let units = match variant {
                    0 => Some(Vec::new()),
                    1 if small => Some(synthetic_units(w, h, 40)),
                    2 if small => Some(synthetic_units(w ^ 1, h, 3)),
                    _ => continue,
                };
                let texts = all_grids(&frame_with(w, h, tile_len, units));
                total += 1;
                count_errs(&mut err_counts, &texts);
                fold(
                    &mut acc,
                    &format!("{w}x{h}/t{tile_len}/v{variant}:"),
                    &texts,
                );
            }
        }
    }
    // Tile bytes the extractor has to parse itself (no cached units), garbage included.
    // (7000, 6000) is over the decode limit: the tile is present but its parse fails.
    for (w, h) in [
        (16, 16),
        (64, 64),
        (130, 65),
        (1920, 1080),
        (33, 7),
        (7000, 6000),
    ] {
        for fill in [0x00u8, 0xFF, 0x5A] {
            for tile_len in [1usize, 5, 40, 400] {
                let mut parsed = frame_with(w, h, 0, None);
                parsed.tile_data = std::sync::Arc::from(vec![fill; tile_len]);
                let texts = all_grids(&parsed);
                total += 1;
                count_errs(&mut err_counts, &texts);
                fold(
                    &mut acc,
                    &format!("raw{w}x{h}/f{fill}/t{tile_len}:"),
                    &texts,
                );
            }
        }
    }
    // Out-of-range base QP is rejected before anything else, whatever the frame.
    let parsed = frame_with(64, 64, 8, Some(Vec::new()));
    for qp in [-1i16, 256, i16::MAX, i16::MIN] {
        assert!(extract_qp_grid_from_parsed(&parsed, 0, qp).is_err());
    }
    if printing() {
        println!("GOLDEN synthetic total {total} err_counts {err_counts:?}");
    } else {
        assert_eq!(total, SYNTH_TOTAL);
        assert_eq!(err_counts, SYNTH_ERR, "scenarios that produce an error");
    }
    check("synthetic", &acc, SYNTH_GOLDEN);
}

// Recorded with `GOLDEN_PRINT=1` on the code before the #557 refactor.
// Order: qp, mv, energy, bit, prediction mode, transform.
const REAL_GOLDEN: [(u64, usize); 6] = [
    // energy/bit: the digests of the text with floats rounded to 10 digits (`rounded_floats`).
    // #1008: the QP grid has a cell per 4x4 pixels (it was 64x64); only the qp digests changed.
    (3900436016417185197, 1451224),
    (9462468701204883848, 184123),
    // #557 decision 2: the 15 frames without decodable tile data are an error, not a zero grid.
    (3736700600281023213, 17895),
    // #866: frames 1-2 of `av1_aomenc_lossless_tiled.ivf` read `use_obmc` (integer MVs), not
    // `motion_mode`, and now spend dav1d's bits.
    (16908529961809853910, 36724),
    (555716188603119127, 240749),
    (13465840930249902657, 228365),
];
const REAL_TOTAL: usize = 89;
// Frames of the clips without decodable tile data: every grid errors (energy/bit gave zero grids
// until #557 decision 2).
const REAL_ERR: [usize; 6] = [15, 15, 15, 15, 15, 15];
const SYNTH_GOLDEN: [(u64, usize); 6] = [
    // #998: a cell holds the block's `get_qindex(0, segment_id)` (spec 7.12.2). These frames have
    // no delta-Q and no base_q_idx, so it is the caller's base 32, not the unit's own `qp` (random,
    // negative ones included), which only counts with delta-Q. #1008: a cell per 4x4 pixels.
    (3193110817148303927, 15585536),
    (17170702697539259885, 106847907),
    // #557 decision 2: energy/bit error where qp/mv do (no tile bytes, unparseable tile).
    (13066803588001447385, 4337350),
    (15276131056863597173, 8670773),
    // #557 decision 3: prediction mode/transform fill with `map_cells`; only the synthetic units
    // a partition never produces (starting past the frame, crossing superblocks) changed.
    (3899660089519397888, 7104455),
    (17138442713816678329, 7132217),
];
const SYNTH_TOTAL: usize = 192;
// Every grid errors on cell-count overflow, missing tile bytes and an unparseable tile (energy/bit
// only on the first until #557 decision 2); prediction mode/transform also on more than
// MAX_GRID_BLOCKS cells.
const SYNTH_ERR: [usize; 6] = [54, 54, 54, 54, 58, 58];

// ---- Whole corpus: every frame of every AV1 clip, the partition grid included -----------------

/// The seven grid extractors (the six above plus the partition grid), in this order.
const ALL_KINDS: usize = 7;

fn all_seven_grids(parsed: &ParsedFrame) -> [String; ALL_KINDS] {
    let [qp, mv, energy, bit, pred, tx] = all_grids(parsed);
    [
        qp,
        mv,
        energy,
        bit,
        pred,
        tx,
        err_text(extract_partition_grid_from_parsed(parsed)),
    ]
}

/// Every AV1 IVF clip in `test_data/` (the same set `grid_fill_equivalence_test` sweeps).
fn corpus_paths() -> Vec<std::path::PathBuf> {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test_data");
    let mut paths: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| {
            let name = p.file_name().unwrap().to_string_lossy();
            name.ends_with(".ivf") && (name.starts_with("av1_") || name == "sample_av1.ivf")
        })
        .collect();
    paths.sort();
    paths
}

/// `(packet bytes with the clip's sequence header prepended, parse with the carried reference
/// state)` for every packet of `ivf`.
fn corpus_frames(ivf: &[u8]) -> Vec<(Vec<u8>, Result<ParsedFrame, String>)> {
    let Ok((_h, packets)) = crate::parse_ivf_frames(ivf) else {
        return Vec::new();
    };
    let Some(seq) = packets.iter().find_map(|p| {
        let mut obus = ObuIterator::new(&p.data);
        while let Some(Ok(f)) = obus.next_obu_with_offset() {
            if f.obu.header.obu_type == ObuType::SequenceHeader {
                return Some(p.data[f.offset..f.offset + f.consumed].to_vec());
            }
        }
        None
    }) else {
        return Vec::new();
    };
    let mut state = RefFrameState::new();
    packets
        .iter()
        .map(|p| {
            let bytes = [seq.as_slice(), p.data.as_slice()].concat();
            let parsed =
                ParsedFrame::parse_with_ref_state(&bytes, &mut state).map_err(|e| e.to_string());
            (bytes, parsed)
        })
        .collect()
}

struct Corpus {
    acc: [Fnv; ALL_KINDS],
    errs: [usize; ALL_KINDS],
    total: usize,
}

impl Corpus {
    fn new() -> Self {
        Corpus {
            acc: std::array::from_fn(|_| Fnv::new()),
            errs: [0; ALL_KINDS],
            total: 0,
        }
    }
    fn add(&mut self, label: &str, parsed: &ParsedFrame) {
        let texts = all_seven_grids(parsed);
        self.total += 1;
        for ((a, c), t) in self.acc.iter_mut().zip(&mut self.errs).zip(&texts) {
            a.feed(label);
            a.feed(t);
            if t.starts_with("Err(") {
                *c += 1;
            }
        }
    }
    fn summary(&self) -> ([(u64, usize); ALL_KINDS], usize, [usize; ALL_KINDS]) {
        (
            std::array::from_fn(|i| (self.acc[i].hash, self.acc[i].len)),
            self.total,
            self.errs,
        )
    }
}

/// Every frame of every AV1 clip as decoded (`intact`), and two broken copies of each frame for
/// the failure/fallback paths (`broken`): the tile bytes re-decoded from the default state with
/// one byte flipped in the middle, and the packet cut to 3/4 of its length and parsed on its own.
#[test]
fn every_frame_of_every_clip_gives_the_same_grids() {
    let mut intact = Corpus::new();
    let mut broken = Corpus::new();
    let mut clips = 0;
    let mut unparsed = 0;
    for path in corpus_paths() {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let ivf = std::fs::read(&path).unwrap();
        clips += 1;
        for (i, (bytes, parsed)) in corpus_frames(&ivf).into_iter().enumerate() {
            let Ok(parsed) = parsed else {
                unparsed += 1;
                continue;
            };
            intact.add(&format!("{name}#{i}:"), &parsed);

            let mut flipped = parsed.clone();
            flipped.decoded = None;
            let mut tile = flipped.tile_data.to_vec();
            if let Some(mid) = tile.len().checked_sub(1).map(|last| last / 2) {
                tile[mid] ^= 0xA5;
            }
            flipped.tile_data = std::sync::Arc::from(tile);
            broken.add(&format!("{name}#{i}/flip:"), &flipped);

            match ParsedFrame::parse(&bytes[..bytes.len() * 3 / 4]) {
                Ok(cut) => broken.add(&format!("{name}#{i}/cut:"), &cut),
                Err(e) => {
                    for a in &mut broken.acc {
                        a.feed(&format!("{name}#{i}/cut:Err({e})"));
                    }
                }
            }
        }
    }
    let (intact_digest, intact_total, intact_errs) = intact.summary();
    let (broken_digest, broken_total, broken_errs) = broken.summary();
    if printing() {
        println!("GOLDEN corpus clips {clips} unparsed {unparsed}");
        println!("GOLDEN intact {intact_total} {intact_errs:?} {intact_digest:?}");
        println!("GOLDEN broken {broken_total} {broken_errs:?} {broken_digest:?}");
        return;
    }
    assert_eq!((clips, unparsed), CORPUS_CLIPS_UNPARSED);
    assert_eq!(
        (intact_total, intact_errs),
        CORPUS_INTACT_COUNTS,
        "frames / errors"
    );
    assert_eq!(
        (broken_total, broken_errs),
        CORPUS_BROKEN_COUNTS,
        "broken frames / errors"
    );
    for (k, (got, want)) in intact_digest.iter().zip(CORPUS_INTACT).enumerate() {
        assert_eq!(*got, want, "intact corpus: grid {k} changed");
    }
    for (k, (got, want)) in broken_digest.iter().zip(CORPUS_BROKEN).enumerate() {
        assert_eq!(*got, want, "broken corpus: grid {k} changed");
    }
}

// Recorded with `GOLDEN_PRINT=1` before the second #557 refactor (fallback policy, shared
// superblock cell fill). Order: qp, mv, energy, bit, prediction mode, transform, partition.
const CORPUS_CLIPS_UNPARSED: (usize, usize) = (63, 0);
// Frames without decodable tile data: every grid errors (energy/bit gave zero grids until #557
// decision 2; only their digests changed then -- qp/mv/pred/tx/partition, the `map_cells` switch
// of decision 3 included, are the same on every real and corrupted frame).
const CORPUS_INTACT_COUNTS: (usize, [usize; ALL_KINDS]) =
    (725, [113, 113, 113, 113, 113, 113, 113]);
const CORPUS_BROKEN_COUNTS: (usize, [usize; ALL_KINDS]) =
    (1450, [744, 744, 744, 744, 744, 744, 744]);
const CORPUS_INTACT: [(u64, usize); ALL_KINDS] = [
    (8621261861760306135, 10520686),
    (16214013084838628161, 1343476),
    (8709464048224921403, 146445),
    (8134360028241837673, 280373),
    (13354146097101453821, 1783078),
    (8038507493685932925, 1656196),
    (541430346038777768, 3625601),
];
// Corrupted 4:2:2 frames that code a vertical partition stop there since the fuzzer-found 4x32
// chroma panic (dav1d stops at the same symbol); the intact digests and every error count above
// stayed the same.
const CORPUS_BROKEN: [(u64, usize); ALL_KINDS] = [
    (15839167823515223769, 12457505),
    (7253351081260674370, 1620791),
    (10103027412529937153, 228700),
    (8172179204417634690, 383535),
    (8459451953607070250, 2172371),
    (17847207652930494696, 2015694),
    (4193557760206887910, 4367929),
];
