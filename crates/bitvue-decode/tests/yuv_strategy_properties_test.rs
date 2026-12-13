//! Metamorphic and differential properties of every YUV -> RGB strategy built for this machine
//! (scalar everywhere, NEON on aarch64, AVX2 on x86_64 when the CPU has it), through the public
//! strategy API: relations between two conversions that must hold whatever the exact formula is,
//! and agreement with the scalar code on errors as well as on pixels.

use bitvue_decode::decoder::{ChromaFormat, DecodedFrame};
use bitvue_decode::strategy::{ScalarStrategy, YuvConversionStrategy};
use bitvue_decode::yuv::yuv_to_rgb;
use proptest::prelude::*;

/// Every strategy this build has whose CPU feature is present; scalar first.
fn strategies() -> Vec<Box<dyn YuvConversionStrategy>> {
    let mut all: Vec<Box<dyn YuvConversionStrategy>> = vec![Box::new(ScalarStrategy::new())];
    #[cfg(target_arch = "x86_64")]
    all.push(Box::new(bitvue_decode::strategy::Avx2Strategy::new()));
    #[cfg(target_arch = "aarch64")]
    all.push(Box::new(bitvue_decode::strategy::NeonStrategy::new()));
    all.retain(|s| s.is_available());
    all
}

#[derive(Debug, Clone, Copy)]
enum Layout {
    Yuv420,
    Yuv422,
    Yuv444,
}

impl Layout {
    const ALL: [Layout; 3] = [Layout::Yuv420, Layout::Yuv422, Layout::Yuv444];

    fn chroma_len(self, width: usize, height: usize) -> usize {
        match self {
            Layout::Yuv420 => width.div_ceil(2) * height.div_ceil(2),
            Layout::Yuv422 => width.div_ceil(2) * height,
            Layout::Yuv444 => width * height,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn convert(
        self,
        s: &dyn YuvConversionStrategy,
        planes: (&[u8], &[u8], &[u8]),
        width: usize,
        height: usize,
        rgb: &mut [u8],
        depth: u8,
    ) -> Result<(), String> {
        let (y, u, v) = planes;
        match self {
            Layout::Yuv420 => s.convert_yuv420_to_rgb(y, u, v, width, height, rgb, depth),
            Layout::Yuv422 => s.convert_yuv422_to_rgb(y, u, v, width, height, rgb, depth),
            Layout::Yuv444 => s.convert_yuv444_to_rgb(y, u, v, width, height, rgb, depth),
        }
        .map_err(|e| format!("{e:?}"))
    }
}

/// Samples as plane bytes: one byte each at 8 bits, little-endian 16-bit above.
fn plane(samples: &[u16], depth: u8) -> Vec<u8> {
    if depth > 8 {
        samples.iter().flat_map(|s| s.to_le_bytes()).collect()
    } else {
        samples.iter().map(|&s| s as u8).collect()
    }
}

/// `n` deterministic pseudo-random values below `limit`.
fn samples(seed: u64, n: usize, limit: u32) -> Vec<u16> {
    let mut state = seed | 1;
    (0..n)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            ((state >> 24) as u32 % limit) as u16
        })
        .collect()
}

fn convert_all(
    layout: Layout,
    (y, u, v): (&[u16], &[u16], &[u16]),
    width: usize,
    height: usize,
    depth: u8,
) -> Vec<(&'static str, Vec<u8>)> {
    let (y, u, v) = (plane(y, depth), plane(u, depth), plane(v, depth));
    strategies()
        .iter()
        .map(|s| {
            let mut rgb = vec![0u8; width * height * 3];
            layout
                .convert(s.as_ref(), (&y, &u, &v), width, height, &mut rgb, depth)
                .unwrap_or_else(|e| panic!("{} {layout:?} {width}x{height}: {e}", s.name()));
            (s.name(), rgb)
        })
        .collect()
}

fn layout_strategy() -> impl Strategy<Value = Layout> {
    prop::sample::select(Layout::ALL.to_vec())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    /// Raising every luma sample by one 8-bit step raises each channel by exactly one, except
    /// where it is clamped: (Y + 128c) >> 7 moves with Y, so 1..=254 -> +1, 255 stays, 0 goes
    /// to 0 or 1. Every strategy, layout, bit depth and odd size.
    #[test]
    fn one_step_more_luma_is_one_level_more_of_every_unclamped_channel(
        width in 1usize..=19,
        height in 1usize..=5,
        depth in prop::sample::select(vec![8u8, 10, 12]),
        layout in layout_strategy(),
        seed in any::<u64>(),
    ) {
        let step = 1u16 << (depth - 8);
        let max = 1u32 << depth;
        let n = width * height;
        let chroma = layout.chroma_len(width, height);
        let y = samples(seed, n, max - u32::from(step));
        let u = samples(seed ^ 0xA5, chroma, max);
        let v = samples(seed ^ 0x5A, chroma, max);
        let brighter: Vec<u16> = y.iter().map(|s| s + step).collect();
        let before = convert_all(layout, (&y, &u, &v), width, height, depth);
        let after = convert_all(layout, (&brighter, &u, &v), width, height, depth);
        for ((name, a), (_, b)) in before.iter().zip(&after) {
            for (i, (&a, &b)) in a.iter().zip(b).enumerate() {
                let ok = match a {
                    0 => b <= 1,
                    255 => b == 255,
                    _ => b == a + 1,
                };
                prop_assert!(ok, "{} {:?} byte {}: {} -> {}", name, layout, i, a, b);
            }
        }
    }

    /// A 10- or 12-bit picture whose samples are an 8-bit picture shifted up, with any low bits,
    /// converts to the same RGB as the 8-bit picture (the low bits are dropped first).
    #[test]
    fn high_bit_depth_with_any_low_bits_converts_like_its_top_eight_bits(
        width in 1usize..=19,
        height in 1usize..=5,
        depth in prop::sample::select(vec![10u8, 12]),
        layout in layout_strategy(),
        seed in any::<u64>(),
    ) {
        let shift = depth - 8;
        let n = width * height;
        let chroma = layout.chroma_len(width, height);
        let (y8, u8_, v8) = (
            samples(seed, n, 256),
            samples(seed ^ 1, chroma, 256),
            samples(seed ^ 2, chroma, 256),
        );
        let widen = |eight: &[u16], salt: u64| -> Vec<u16> {
            let low = samples(seed ^ salt, eight.len(), 1 << shift);
            eight.iter().zip(low).map(|(&s, l)| (s << shift) | l).collect()
        };
        let (yh, uh, vh) = (widen(&y8, 3), widen(&u8_, 4), widen(&v8, 5));
        let narrow = convert_all(layout, (&y8, &u8_, &v8), width, height, 8);
        let wide = convert_all(layout, (&yh, &uh, &vh), width, height, depth);
        for ((name, a), (_, b)) in narrow.iter().zip(&wide) {
            prop_assert_eq!(a, b, "{} {:?} {}-bit", name, layout, depth);
        }
    }

    /// Neutral chroma (the middle code of the bit depth) carries no colour: R = G = B = the
    /// luma's top 8 bits, in every layout and strategy.
    #[test]
    fn neutral_chroma_is_grey(
        width in 1usize..=19,
        height in 1usize..=5,
        depth in prop::sample::select(vec![8u8, 10, 12]),
        layout in layout_strategy(),
        seed in any::<u64>(),
    ) {
        let n = width * height;
        let chroma = layout.chroma_len(width, height);
        let y = samples(seed, n, 1 << depth);
        let mid = vec![1u16 << (depth - 1); chroma];
        for (name, rgb) in convert_all(layout, (&y, &mid, &mid), width, height, depth) {
            for (i, px) in rgb.chunks(3).enumerate() {
                let grey = (y[i] >> (depth - 8)) as u8;
                prop_assert_eq!(px, &[grey; 3][..], "{} {:?} pixel {}", name, layout, i);
            }
        }
    }

    /// Differential on errors as well as pixels: any small size and any plane lengths (short
    /// ones included), any bit depth byte; every strategy answers what the scalar code answers,
    /// and on success writes the same bytes and nothing past `width * height * 3`.
    #[test]
    fn every_strategy_answers_like_scalar_for_any_plane_lengths(
        width in 0usize..=20,
        height in 0usize..=4,
        depth in prop::sample::select(vec![0u8, 8, 9, 10, 12, 16]),
        layout in layout_strategy(),
        trims in (0usize..3, 0usize..3, 0usize..3, 0usize..4),
        seed in any::<u64>(),
    ) {
        let bytes = if depth > 8 { 2 } else { 1 };
        let n = width * height;
        let chroma = layout.chroma_len(width, height);
        let raw = |len: usize, salt: u64| -> Vec<u8> {
            samples(seed ^ salt, len, 256).into_iter().map(|s| s as u8).collect()
        };
        let y = raw((n * bytes).saturating_sub(trims.0), 1);
        let u = raw((chroma * bytes).saturating_sub(trims.1), 2);
        let v = raw((chroma * bytes).saturating_sub(trims.2), 3);
        let rgb_len = (n * 3).saturating_sub(trims.3) + 6;
        let mut results = strategies().into_iter().map(|s| {
            let mut rgb = vec![0xA5u8; rgb_len];
            let r = layout.convert(s.as_ref(), (&y, &u, &v), width, height, &mut rgb, depth);
            (s.name(), r, rgb)
        });
        let (_, want, want_rgb) = results.next().unwrap();
        if want.is_ok() {
            prop_assert!(want_rgb[n * 3..].iter().all(|&b| b == 0xA5));
        }
        for (name, got, rgb) in results {
            prop_assert_eq!(&got, &want, "{} {:?} {}x{} {}-bit", name, layout, width, height, depth);
            prop_assert_eq!(&rgb, &want_rgb, "{} {:?} {}x{} {}-bit", name, layout, width, height, depth);
        }
    }
}

/// 4:2:2 and 4:4:4 at the same picture agree when the 4:2:2 chroma is the 4:4:4 chroma's
/// even columns repeated: horizontal chroma sharing is the only difference between them.
#[test]
fn yuv422_is_444_with_each_chroma_sample_repeated_across_its_pair() {
    for (width, height) in [(1usize, 1usize), (7, 3), (16, 2), (17, 4), (33, 1)] {
        for depth in [8u8, 10, 12] {
            let max = 1u32 << depth;
            let half = width.div_ceil(2);
            let y = samples(width as u64, width * height, max);
            let u422 = samples(7, half * height, max);
            let v422 = samples(9, half * height, max);
            let up = |c: &[u16]| -> Vec<u16> {
                (0..height)
                    .flat_map(|r| (0..width).map(move |x| (r, x)))
                    .map(|(r, x)| c[r * half + x / 2])
                    .collect()
            };
            let (u444, v444) = (up(&u422), up(&v422));
            let a = convert_all(Layout::Yuv422, (&y, &u422, &v422), width, height, depth);
            let b = convert_all(Layout::Yuv444, (&y, &u444, &v444), width, height, depth);
            for ((name, a), (_, b)) in a.iter().zip(&b) {
                assert_eq!(a, b, "{name} {width}x{height} {depth}-bit");
            }
        }
    }
}

/// The largest and smallest codes of each bit depth, in every combination: no strategy wraps
/// (a channel that should clamp to 255 never comes out small, and the reverse).
#[test]
fn extreme_codes_clamp_instead_of_wrapping() {
    for depth in [8u8, 10, 12] {
        let top = (1u16 << depth) - 1;
        let codes = [0u16, top];
        let mut triples = Vec::new();
        for &y in &codes {
            for &u in &codes {
                for &v in &codes {
                    triples.push((y, u, v));
                }
            }
        }
        // repeat to 16 pixels so the vector steps see them too
        let pick = |f: fn(&(u16, u16, u16)) -> u16| -> Vec<u16> {
            triples.iter().cycle().take(16).map(f).collect()
        };
        let (y, u, v) = (pick(|t| t.0), pick(|t| t.1), pick(|t| t.2));
        for (name, rgb) in convert_all(Layout::Yuv444, (&y, &u, &v), 16, 1, depth) {
            for (i, px) in rgb.chunks(3).enumerate() {
                let (ty, tu, tv) = triples[i % 8];
                let (ey, eu, ev) = (ty == top, tu == top, tv == top);
                // R = Y + 1.41(V - mid), B = Y + 1.77(U - mid)
                let want_r = match (ey, ev) {
                    (true, true) => 255,
                    (false, false) => 0,
                    _ => px[0],
                };
                let want_b = match (ey, eu) {
                    (true, true) => 255,
                    (false, false) => 0,
                    _ => px[2],
                };
                assert_eq!(
                    (px[0], px[2]),
                    (want_r, want_b),
                    "{name} {depth}-bit {:?}",
                    triples[i % 8]
                );
                // white luma with neutral-ish extremes cancels in G only partly, but never wraps:
                // full luma with both chroma at 0 makes G brighter than luma alone, so 255
                if ey && !eu && !ev {
                    assert_eq!(px[1], 255, "{name} {depth}-bit G");
                }
                if !ey && eu && ev {
                    assert_eq!(px[1], 0, "{name} {depth}-bit G");
                }
            }
        }
    }
}

fn frame_444(y: u8, u: u8, v: u8) -> DecodedFrame {
    let one = |s: u8| Some(vec![s].into_boxed_slice().into());
    DecodedFrame {
        width: 1,
        height: 1,
        bit_depth: 8,
        y_plane: vec![y].into_boxed_slice().into(),
        y_stride: 1,
        u_plane: one(u),
        u_stride: 1,
        v_plane: one(v),
        v_stride: 1,
        timestamp: 0,
        frame_type: None,
        qp_avg: None,
        chroma_format: ChromaFormat::Yuv444,
    }
}

/// `yuv_to_rgb` knows one matrix and one range: BT.601 full range, whatever the content was
/// coded with (#1061). Limited-range black and white and a BT.709 limited-range red come out as
/// below today; with matrix and range honoured they would be (0,0,0), (255,255,255) and about
/// (255,0,0).
#[test]
fn only_bt601_full_range_is_known_today() {
    assert_eq!(yuv_to_rgb(&frame_444(16, 128, 128)), [16, 16, 16]);
    assert_eq!(yuv_to_rgb(&frame_444(235, 128, 128)), [235, 235, 235]);
    assert_eq!(yuv_to_rgb(&frame_444(63, 102, 240)), [221, 0, 16]);
    // BT.601 full-range red is red
    assert_eq!(yuv_to_rgb(&frame_444(76, 85, 255)), [255, 0, 0]);
}

bitvue_test_alloc::install!();
