//! `CodedLossless` / `LosslessArray` (spec 5.9.2) with per-segment `SEG_LVL_ALT_Q` (#988): the
//! derivation against a direct transcription of the spec text, at the clipping boundaries, and
//! through whole key frame headers whose loop filter, CDEF, loop restoration and transform mode
//! sections are present or not depending on it -- including segmentation loaded from the primary
//! reference frame (`segmentation_update_data = 0`).

use super::super::tests::base_seq;
use super::*;
use proptest::prelude::*;

/// spec 5.9.2 / 7.12.2, written out from the text: for each segment `get_qindex(1, segmentId)`
/// (with `seg_feature_active_idx` spelled as `segmentation_enabled && FeatureEnabled`), then
/// `LosslessArray` and `CodedLossless`. `Clip3` is spelled out rather than `clamp`, which is what
/// the code under test uses.
#[allow(clippy::manual_clamp)]
fn spec_lossless(
    base_q_idx: i32,
    deltas: [i32; 5],
    segmentation_enabled: bool,
    alt_q: [Option<i32>; 8],
) -> ([i32; 8], [bool; 8], bool) {
    let mut qindex = [0; 8];
    let mut lossless_array = [false; 8];
    let mut coded_lossless = true;
    for segment_id in 0..8 {
        qindex[segment_id] = match alt_q[segment_id] {
            Some(data) if segmentation_enabled => {
                let q = base_q_idx + data;
                if q < 0 {
                    0
                } else if q > 255 {
                    255
                } else {
                    q
                }
            }
            _ => base_q_idx,
        };
        lossless_array[segment_id] = qindex[segment_id] == 0
            && deltas[0] == 0
            && deltas[2] == 0
            && deltas[1] == 0
            && deltas[4] == 0
            && deltas[3] == 0;
        if !lossless_array[segment_id] {
            coded_lossless = false;
        }
    }
    (qindex, lossless_array, coded_lossless)
}

fn segmentation(enabled: bool, alt_q: [Option<i32>; 8]) -> SegmentationInfo {
    let mut info = SegmentationInfo {
        enabled,
        ..Default::default()
    };
    for (segment, q) in alt_q.iter().enumerate() {
        if let Some(q) = *q {
            info.feature_enabled[segment][SEG_LVL_ALT_Q] = true;
            info.feature_data[segment][SEG_LVL_ALT_Q] = q as i16;
        }
    }
    info
}

fn derive(base: u8, deltas_zero: bool, enabled: bool, alt_q: [Option<i32>; 8]) -> SegmentLossless {
    SegmentLossless::derive(base, deltas_zero, &segmentation(enabled, alt_q))
}

const OFF: [Option<i32>; 8] = [None; 8];

#[test]
fn without_segmentation_every_segment_has_the_base_index() {
    for (base, lossless) in [(0, true), (1, false), (255, false)] {
        let s = derive(base, true, false, OFF);
        assert_eq!(s.qindex, [base; 8]);
        assert_eq!(s.lossless, [lossless; 8]);
        assert_eq!(s.coded_lossless(), lossless, "base {base}");
    }
}

/// Feature data of a frame with segmentation off is not applied (`seg_feature_active_idx` is 0).
#[test]
fn alt_q_data_is_ignored_when_segmentation_is_off() {
    let s = derive(5, true, false, [Some(-5); 8]);
    assert_eq!(s.qindex, [5; 8]);
    assert!(!s.coded_lossless());
    let s = derive(0, true, false, [Some(9); 8]);
    assert!(s.coded_lossless());
}

/// #988, first direction: base_q_idx 0 with one segment's ALT_Q above 0 is not CodedLossless, even
/// when no block uses that segment. Only that segment loses its lossless entry.
#[test]
fn one_lossy_segment_on_a_zero_base_index_makes_the_frame_not_lossless() {
    for segment in 0..8 {
        let mut alt_q = [Some(0); 8];
        alt_q[segment] = Some(1);
        let s = derive(0, true, true, alt_q);
        assert!(!s.coded_lossless(), "segment {segment}");
        for (other, &lossless) in s.lossless.iter().enumerate() {
            assert_eq!(lossless, other != segment, "{segment} {other}");
        }
        assert_eq!(s.qindex[segment], 1);
    }
}

/// #988, second direction: a positive base_q_idx whose segments all reach 0 through a negative
/// ALT_Q is CodedLossless -- exactly at `-base_q_idx` and further below (clipped to 0).
#[test]
fn every_segment_reaching_zero_makes_a_positive_base_index_frame_lossless() {
    for base in [1u8, 2, 40, 254, 255] {
        let b = i32::from(base);
        for data in [-b, -b - 1, -255] {
            let s = derive(base, true, true, [Some(data); 8]);
            assert_eq!(s.qindex, [0; 8], "base {base} data {data}");
            assert!(s.coded_lossless(), "base {base} data {data}");
        }
        // one step short of 0 in a single segment
        let mut alt_q = [Some(-b); 8];
        alt_q[7] = Some(1 - b);
        let s = derive(base, true, true, alt_q);
        assert_eq!(s.qindex[7], 1);
        assert!(!s.coded_lossless(), "base {base}");
        // a segment without the feature keeps base_q_idx
        let mut alt_q = [Some(-b); 8];
        alt_q[3] = None;
        let s = derive(base, true, true, alt_q);
        assert_eq!(s.qindex[3], base);
        assert_eq!(
            s.lossless,
            [true, true, true, false, true, true, true, true]
        );
        assert!(!s.coded_lossless());
    }
}

#[test]
fn the_segment_index_is_clipped_at_255() {
    let s = derive(
        200,
        true,
        true,
        [Some(55), Some(56), Some(255), None, None, None, None, None],
    );
    assert_eq!(s.qindex[..3], [255, 255, 255]);
    let s = derive(255, true, true, [Some(255); 8]);
    assert_eq!(s.qindex, [255; 8]);
}

/// A non-zero delta-Q keeps every segment lossy, even at qindex 0.
#[test]
fn a_delta_q_keeps_every_segment_lossy() {
    let s = derive(0, false, true, [Some(-3); 8]);
    assert_eq!(s.qindex, [0; 8]);
    assert_eq!(s.lossless, [false; 8]);
    assert!(!s.coded_lossless());
}

fn alt_q_strategy() -> impl Strategy<Value = [Option<i32>; 8]> {
    let one = prop_oneof![
        Just(None),
        (-255i32..=255).prop_map(Some),
        prop::sample::select(vec![-255, -1, 0, 1, 255]).prop_map(Some),
    ];
    prop::array::uniform8(one)
}

proptest! {
    #![proptest_config(ProptestConfig {
        cases: 2048,
        failure_persistence: None,
        ..ProptestConfig::default()
    })]

    /// `SegmentLossless::derive` against the transcription of the spec text, including bases at
    /// and next to 0 and 255 and every delta-Q term.
    #[test]
    fn derive_matches_the_spec_text(
        base in prop_oneof![0u8..=255, prop::sample::select(vec![0u8, 1, 254, 255])],
        delta in prop::array::uniform5(prop_oneof![Just(0i32), -64i32..=63]),
        enabled in any::<bool>(),
        alt_q in alt_q_strategy(),
    ) {
        let (qindex, lossless, coded) = spec_lossless(i32::from(base), delta, enabled, alt_q);
        let s = derive(base, delta.iter().all(|&d| d == 0), enabled, alt_q);
        prop_assert_eq!(s.qindex.map(i32::from), qindex);
        prop_assert_eq!(s.lossless, lossless);
        prop_assert_eq!(s.coded_lossless(), coded);
    }
}

// ---- get_qindex (spec 7.12.2) for a block, #998 -------------------------------------------------

/// spec 7.12.2 `get_qindex( ignoreDeltaQ, segmentId )`, step by step from the text, with
/// `seg_feature_active_idx` spelled as `segmentation_enabled && FeatureEnabled` and `Clip3` written
/// out. `segment_id` past the 8 segments has no feature (the code under test looks it up with
/// `get`; the spec never has one).
#[allow(
    clippy::manual_clamp,
    clippy::too_many_arguments,
    clippy::unnecessary_unwrap
)]
fn spec_get_qindex(
    ignore_delta_q: bool,
    segment_id: usize,
    base_q_idx: i32,
    delta_q_present: bool,
    current_q_index: i32,
    segmentation_enabled: bool,
    alt_q: [Option<i32>; 8],
) -> i32 {
    let feature = alt_q.get(segment_id).copied().flatten();
    if segmentation_enabled && feature.is_some() {
        let data = feature.unwrap();
        let mut qindex = base_q_idx + data;
        if !ignore_delta_q && delta_q_present {
            qindex = current_q_index + data;
        }
        if qindex < 0 {
            0
        } else if qindex > 255 {
            255
        } else {
            qindex
        }
    } else if !ignore_delta_q && delta_q_present {
        current_q_index
    } else {
        base_q_idx
    }
}

fn block_q(
    delta_q_present: bool,
    base: u8,
    current: u8,
    segment_id: u8,
    enabled: bool,
    alt_q: [Option<i32>; 8],
) -> u8 {
    get_qindex(
        QIndexInputs {
            ignore_delta_q: false,
            base_q_idx: base,
            delta_q_present,
            current_q_index: current,
        },
        segment_id,
        &segmentation(enabled, alt_q),
    )
}

fn alt_q_at(segment: usize, data: i32) -> [Option<i32>; 8] {
    let mut alt_q = OFF;
    alt_q[segment] = Some(data);
    alt_q
}

/// With delta-Q the segment's data is added to `CurrentQIndex`, not to `base_q_idx`; without it
/// `CurrentQIndex` is not read at all (it always equals `base_q_idx` then, so a different value here
/// only shows which one is used).
#[test]
fn alt_q_is_added_to_the_current_index_with_delta_q_and_to_the_base_without() {
    for segment in 0..8 {
        let alt_q = alt_q_at(segment, 7);
        assert_eq!(block_q(true, 100, 60, segment as u8, true, alt_q), 67);
        assert_eq!(block_q(false, 100, 60, segment as u8, true, alt_q), 107);
        // the other segments: no feature
        let other = ((segment + 1) % 8) as u8;
        assert_eq!(block_q(true, 100, 60, other, true, alt_q), 60);
        assert_eq!(block_q(false, 100, 60, other, true, alt_q), 100);
    }
}

/// `Clip3(0, 255, ...)` on `CurrentQIndex + data`: below 0, exactly 0, 1, 254, exactly 255 and
/// above, at both ends of `CurrentQIndex`'s range (1..=255, spec 5.11.39).
#[test]
fn the_block_index_is_clipped_to_0_and_255_around_the_current_index() {
    let cases: [(u8, i32, u8); 12] = [
        (1, -1, 0),
        (1, -2, 0),
        (1, -255, 0),
        (2, -1, 1),
        (255, -255, 0),
        (255, -256 + 2, 1),
        (254, 1, 255),
        (253, 1, 254),
        (255, 1, 255),
        (200, 100, 255),
        (1, 255, 255),
        (128, 0, 128),
    ];
    for (current, data, expected) in cases {
        assert_eq!(
            block_q(true, 64, current, 3, true, alt_q_at(3, data)),
            expected,
            "CurrentQIndex {current} data {data}"
        );
        // the same arithmetic on base_q_idx without delta-Q
        assert_eq!(
            block_q(false, current, 77, 3, true, alt_q_at(3, data)),
            expected,
            "base_q_idx {current} data {data}"
        );
    }
}

/// The note under spec 7.12.2: a lossless segment in a delta-Q frame needs ALT_Q -255 so that
/// `get_qindex(0)` is 0 whatever `CurrentQIndex` is; `get_qindex(1)` (the header's
/// `LosslessArray`) does not look at `CurrentQIndex` at all.
#[test]
fn a_lossless_segment_with_delta_q_needs_minus_255_to_stay_at_zero() {
    let alt_q = alt_q_at(2, -255);
    let base = 40u8;
    for current in [1u8, 40, 254, 255] {
        assert_eq!(block_q(true, base, current, 2, true, alt_q), 0);
    }
    let alt_q = alt_q_at(2, -40);
    assert_eq!(block_q(true, base, 40, 2, true, alt_q), 0);
    assert_eq!(block_q(true, base, 41, 2, true, alt_q), 1);
    let header = |current| {
        get_qindex(
            QIndexInputs {
                ignore_delta_q: true,
                base_q_idx: base,
                delta_q_present: true,
                current_q_index: current,
            },
            2,
            &segmentation(true, alt_q),
        )
    };
    assert_eq!((header(41), header(255)), (0, 0));
}

/// Segmentation off: feature data that is still set is not applied (`seg_feature_active_idx` is
/// 0), with or without delta-Q. A segment id past the 8 segments has no feature either.
#[test]
fn without_segmentation_or_a_feature_the_block_index_is_the_current_or_base_index() {
    let all = [Some(-50); 8];
    assert_eq!(block_q(true, 90, 30, 5, false, all), 30);
    assert_eq!(block_q(false, 90, 30, 5, false, all), 90);
    assert_eq!(block_q(true, 90, 30, 8, true, all), 30);
    assert_eq!(block_q(false, 90, 30, 255, true, all), 90);
    assert_eq!(block_q(true, 90, 30, 5, true, all), 0);
}

/// `ignoreDeltaQ = 1` reads `base_q_idx` even when delta-Q is present.
#[test]
fn ignoring_delta_q_reads_the_base_index_even_when_delta_q_is_present() {
    let q = |ignore_delta_q, alt_q| {
        get_qindex(
            QIndexInputs {
                ignore_delta_q,
                base_q_idx: 50,
                delta_q_present: true,
                current_q_index: 200,
            },
            1,
            &segmentation(true, alt_q),
        )
    };
    assert_eq!(q(true, alt_q_at(1, 5)), 55);
    assert_eq!(q(false, alt_q_at(1, 5)), 205);
    assert_eq!(q(true, OFF), 50);
    assert_eq!(q(false, OFF), 200);
}

proptest! {
    #![proptest_config(ProptestConfig {
        cases: 4096,
        failure_persistence: None,
        ..ProptestConfig::default()
    })]

    /// `get_qindex` against the transcription of the spec text over every input, including
    /// `CurrentQIndex` 0 (not reachable in a stream: delta-Q needs `base_q_idx` > 0 and clips to
    /// 1..=255) and segment ids past 7.
    #[test]
    fn get_qindex_matches_the_spec_text(
        ignore_delta_q in any::<bool>(),
        delta_q_present in any::<bool>(),
        base in prop_oneof![0u8..=255, prop::sample::select(vec![0u8, 1, 254, 255])],
        current in prop_oneof![0u8..=255, prop::sample::select(vec![0u8, 1, 254, 255])],
        segment_id in prop_oneof![0u8..8, 8u8..=255],
        enabled in any::<bool>(),
        alt_q in alt_q_strategy(),
    ) {
        let expected = spec_get_qindex(
            ignore_delta_q,
            usize::from(segment_id),
            i32::from(base),
            delta_q_present,
            i32::from(current),
            enabled,
            alt_q,
        );
        let got = get_qindex(
            QIndexInputs {
                ignore_delta_q,
                base_q_idx: base,
                delta_q_present,
                current_q_index: current,
            },
            segment_id,
            &segmentation(enabled, alt_q),
        );
        prop_assert_eq!(i32::from(got), expected);
    }
}

// ---- whole headers -----------------------------------------------------------------------------

#[derive(Default)]
struct Bits(Vec<u8>);

impl Bits {
    fn put(&mut self, value: u32, width: u8) -> &mut Self {
        for i in (0..width).rev() {
            self.0.push(((value >> i) & 1) as u8);
        }
        self
    }

    fn su(&mut self, value: i32, width: u8) -> &mut Self {
        self.put((value as u32) & ((1 << width) - 1), width)
    }

    fn bytes(&self) -> Vec<u8> {
        let mut out = vec![0u8; self.0.len().div_ceil(8)];
        for (i, bit) in self.0.iter().enumerate() {
            out[i / 8] |= bit << (7 - i % 8);
        }
        out
    }
}

/// What a test key frame codes.
#[derive(Clone, Copy)]
struct Key {
    base_q_idx: u8,
    /// DeltaQYDc, DeltaQUDc, DeltaQUAc (V follows U: `separate_uv_delta_q` = 0).
    deltas: [i32; 3],
    segmentation: Option<[Option<i32>; 8]>,
    /// `coded_denom` of `superres_params()` (the sequence must enable superres).
    superres: Option<u32>,
}

impl Key {
    fn lossless(base_q_idx: u8, alt_q: [Option<i32>; 8]) -> Self {
        Self {
            base_q_idx,
            deltas: [0; 3],
            segmentation: Some(alt_q),
            superres: None,
        }
    }
}

/// The values the writer codes in each section that a lossless frame leaves out.
const LF_LEVEL: [u8; 4] = [7, 9, 3, 4];
const LF_SHARPNESS: u8 = 2;
const CDEF_Y_PRIMARY: u8 = 5;

/// Writes the key frame per spec 5.9.2 for `base_seq()` (320x240, 4:2:0, CDEF and loop
/// restoration on, 64x64 superblocks), deciding `CodedLossless` / `AllLossless` with
/// `spec_lossless`. Returns the payload, its length in bits and those two flags.
fn key_frame(seq: &SequenceHeader, k: &Key) -> (Vec<u8>, u64, bool, bool) {
    let mut b = Bits::default();
    b.put(0, 1).put(0, 2).put(1, 1); // show_existing_frame, KEY_FRAME, show_frame
    b.put(0, 1).put(0, 1); // disable_cdf_update, allow_screen_content_tools
    b.put(0, 1).put(0, 7); // frame_size_override_flag, order_hint
    let mut frame_width = seq.max_frame_width;
    if seq.enable_superres {
        match k.superres {
            Some(coded_denom) => {
                b.put(1, 1).put(coded_denom, 3);
                let denom = coded_denom + 9;
                frame_width = (frame_width * 8 + denom / 2) / denom;
            }
            None => {
                b.put(0, 1);
            }
        }
    }
    b.put(0, 1); // render_and_frame_size_different
    b.put(1, 1); // disable_frame_end_update_cdf
    b.put(1, 1).put(0, 1).put(0, 1); // uniform tiles, one column and one row
    b.put(u32::from(k.base_q_idx), 8);
    for &delta in &k.deltas {
        if delta == 0 {
            b.put(0, 1);
        } else {
            b.put(1, 1).su(delta, 7);
        }
    }
    b.put(0, 1); // using_qmatrix
    let alt_q = match k.segmentation {
        None => {
            b.put(0, 1);
            OFF
        }
        Some(alt_q) => {
            // segmentation_enabled; a key frame implies update_map and update_data
            b.put(1, 1);
            for q in alt_q {
                for feature in 0..8 {
                    match (feature, q) {
                        (0, Some(q)) => {
                            b.put(1, 1).su(q, 9);
                        }
                        _ => {
                            b.put(0, 1);
                        }
                    }
                }
            }
            alt_q
        }
    };
    if k.base_q_idx > 0 {
        b.put(0, 1); // delta_q_present
    }
    let deltas = [
        k.deltas[0],
        k.deltas[1],
        k.deltas[2],
        k.deltas[1],
        k.deltas[2],
    ];
    let (_, _, coded_lossless) = spec_lossless(
        i32::from(k.base_q_idx),
        deltas,
        k.segmentation.is_some(),
        alt_q,
    );
    let all_lossless = coded_lossless && frame_width == seq.max_frame_width;
    if !coded_lossless {
        for level in LF_LEVEL {
            b.put(u32::from(level), 6);
        }
        b.put(u32::from(LF_SHARPNESS), 3).put(0, 1); // loop_filter_delta_enabled
        b.put(0, 2).put(0, 2); // cdef_damping_minus_3, cdef_bits
        b.put(u32::from(CDEF_Y_PRIMARY), 4)
            .put(1, 2)
            .put(3, 4)
            .put(0, 2);
    }
    if !all_lossless {
        b.put(2, 2).put(0, 2).put(0, 2); // lr_type: WIENER for Y only
        b.put(0, 1); // lr_unit_shift
    }
    if !coded_lossless {
        b.put(1, 1); // tx_mode_select
    }
    b.put(0, 1); // reduced_tx_set
    let bits = b.0.len() as u64;
    (b.bytes(), bits, coded_lossless, all_lossless)
}

/// Parses the frame and checks that every section that depends on `CodedLossless` /
/// `AllLossless` was read exactly when the spec codes it, ending on the writer's last bit.
fn check_key_frame(seq: &SequenceHeader, k: &Key, state: &mut RefFrameState) -> bool {
    let (payload, bits, coded_lossless, all_lossless) = key_frame(seq, k);
    let header = parse_frame_header_full(&payload, seq, state).unwrap();
    assert_eq!(
        header.header_size_bits, bits,
        "header ends where it was written"
    );
    let lf = if coded_lossless { [0; 4] } else { LF_LEVEL };
    assert_eq!(header.loop_filter.level, lf);
    assert_eq!(
        header.loop_filter.sharpness,
        if coded_lossless { 0 } else { LF_SHARPNESS }
    );
    assert_eq!(header.cdef_damping.enabled, !coded_lossless);
    let y_primary = if coded_lossless { 0 } else { CDEF_Y_PRIMARY };
    assert_eq!(header.cdef_y_primary_strength, y_primary);
    let lr = if all_lossless {
        LoopRestorationType::None
    } else {
        LoopRestorationType::Wiener
    };
    assert_eq!(header.loop_restoration.y_type, lr);
    let tx = if coded_lossless {
        TxfmMode::Only4x4
    } else {
        TxfmMode::Switchable
    };
    assert_eq!(header.txfm_mode, tx);
    coded_lossless
}

/// Both directions of #988 through whole headers, plus the plain cases on either side.
#[test]
fn lossless_sections_follow_the_segment_indices() {
    let seq = base_seq();
    let cases: [(Key, bool); 9] = [
        (Key::lossless(0, OFF), true),
        (Key::lossless(0, [Some(0); 8]), true),
        (Key::lossless(0, [Some(-1); 8]), true),
        // base 0, segment 5 above 0
        (
            Key::lossless(0, [Some(0), None, None, None, None, Some(3), None, None]),
            false,
        ),
        (
            Key::lossless(0, [None, None, None, None, None, None, None, Some(255)]),
            false,
        ),
        // base above 0, every segment brought to 0
        (Key::lossless(40, [Some(-40); 8]), true),
        (Key::lossless(255, [Some(-255); 8]), true),
        (
            Key::lossless(
                1,
                [
                    Some(-1),
                    Some(-2),
                    Some(-255),
                    Some(-1),
                    Some(-128),
                    Some(-1),
                    Some(-1),
                    Some(-3),
                ],
            ),
            true,
        ),
        // one segment one step short
        (
            Key::lossless(
                40,
                [
                    Some(-40),
                    Some(-40),
                    Some(-39),
                    Some(-40),
                    Some(-40),
                    Some(-40),
                    Some(-40),
                    Some(-40),
                ],
            ),
            false,
        ),
    ];
    for (i, (key, lossless)) in cases.iter().enumerate() {
        let got = check_key_frame(&seq, key, &mut RefFrameState::new());
        assert_eq!(got, *lossless, "case {i}");
    }
}

/// A non-zero delta-Q term makes segments that reach qindex 0 lossy.
#[test]
fn a_delta_q_term_overrides_segments_at_index_zero() {
    let seq = base_seq();
    for deltas in [[1, 0, 0], [0, -1, 0], [0, 0, 63], [0, 0, -64]] {
        let key = Key {
            deltas,
            ..Key::lossless(40, [Some(-40); 8])
        };
        assert!(
            !check_key_frame(&seq, &key, &mut RefFrameState::new()),
            "{deltas:?}"
        );
    }
}

/// `AllLossless` also needs `FrameWidth == UpscaledWidth`: a lossless frame coded with superres
/// still codes `lr_params()` (but no loop filter / CDEF). Lossless through segments as well.
#[test]
fn a_superres_frame_is_coded_lossless_but_not_all_lossless() {
    let mut seq = base_seq();
    seq.enable_superres = true;
    // (frame, superres coded_denom, CodedLossless, AllLossless)
    for (key, superres, coded, all) in [
        (Key::lossless(0, OFF), Some(7), true, false),
        (Key::lossless(9, [Some(-9); 8]), Some(0), true, false),
        (Key::lossless(9, [Some(-9); 8]), None, true, true),
        (Key::lossless(0, [Some(1); 8]), Some(7), false, false),
    ] {
        let key = Key { superres, ..key };
        let (_, _, writer_coded, writer_all) = key_frame(&seq, &key);
        assert_eq!((writer_coded, writer_all), (coded, all));
        // The parser: loop filter / CDEF / tx mode against CodedLossless, loop restoration
        // against AllLossless (inside `check_key_frame`).
        check_key_frame(&seq, &key, &mut RefFrameState::new());
        let (payload, ..) = key_frame(&seq, &key);
        let h = parse_frame_header_full(&payload, &seq, &mut RefFrameState::new()).unwrap();
        assert_eq!(h.txfm_mode == TxfmMode::Only4x4, coded);
        assert_eq!(h.loop_restoration.enabled, !all);
    }
}

/// `segmentation_update_data = 0`: the ALT_Q data comes from the primary reference frame (here a
/// key frame that refreshed every slot), and decides `CodedLossless` like coded data would.
#[test]
fn segments_loaded_from_the_primary_reference_frame_decide_lossless() {
    let seq = base_seq();
    for (alt_q, base, lossless) in [
        ([Some(-30); 8], 30u8, true),
        ([Some(-30); 8], 31, false),
        (
            [
                Some(0),
                Some(0),
                Some(0),
                Some(0),
                Some(0),
                Some(0),
                Some(0),
                Some(2),
            ],
            0,
            false,
        ),
        ([Some(0); 8], 0, true),
    ] {
        let mut state = RefFrameState::new();
        // the key frame's own base index is chosen so that it is lossy
        check_key_frame(&seq, &Key::lossless(200, alt_q), &mut state);
        let mut b = Bits::default();
        b.put(u32::from(base), 8).put(0, 4); // base_q_idx, no delta-Q, using_qmatrix = 0
        b.put(1, 1).put(0, 1).put(0, 1); // segmentation enabled, update_map = 0, update_data = 0
        if base > 0 {
            b.put(0, 1); // delta_q_present
        }
        let bits = b.0.len() as u64;
        let payload = b.bytes();
        let mut reader = BitReader::new(&payload);
        let section = read_quantizer_section(
            &mut reader,
            &seq,
            &state,
            &QuantizerInput {
                primary_ref_frame: 3,
                ref_frame_idx: &[6, 5, 4, 2, 1, 0, 3],
                allow_intrabc: false,
            },
        )
        .unwrap();
        assert_eq!(reader.position(), bits);
        assert_eq!(section.coded_lossless, lossless, "{alt_q:?} base {base}");
    }
}

/// The header's `CodedLossless` reaches `ParsedFrame` together with the per-segment entries the
/// tile decode uses for each block.
#[test]
fn parsed_frame_carries_the_segment_entries() {
    let seq_payload = super::super::tests::minimal_seq_header_bytes();
    let seq = base_seq();
    let alt_q = [
        Some(0),
        Some(1),
        Some(-255),
        Some(-5),
        Some(255),
        Some(0),
        Some(0),
        None,
    ];
    let at_zero = [true, false, true, true, false, true, true, true];
    // with a delta-Q term the segments at qindex 0 code no transform type but are not lossless
    for (deltas, lossless) in [([0, 0, 0], at_zero), ([0, 0, 5], [false; 8])] {
        let key = Key {
            deltas,
            ..Key::lossless(0, alt_q)
        };
        let (payload, ..) = key_frame(&seq, &key);
        let obu = |kind: u8, body: &[u8]| {
            let mut out = vec![(kind << 3) | 0x02, body.len() as u8];
            out.extend_from_slice(body);
            out
        };
        let mut unit = obu(1, &seq_payload);
        unit.extend(obu(6, &payload));
        let frame = crate::overlay_extraction::ParsedFrame::parse(&unit).unwrap();
        assert!(!frame.coded_lossless);
        assert_eq!(frame.segment_lossless, lossless);
        assert_eq!(frame.segment_qidx_is_zero, at_zero);
        let flags = frame.coding_params().tx_type_flags;
        for segment in 0..8u8 {
            let block = flags.for_segment(segment);
            assert_eq!(block.segment_id, segment);
            assert_eq!(block.lossless(), lossless[segment as usize]);
            assert_eq!(block.qidx_is_zero(), at_zero[segment as usize]);
        }
    }
}
