//! YUV -> RGB conversion and plane extraction on a 1080p picture: every strategy built for this
//! machine (scalar, NEON on aarch64, AVX2 on x86_64), each chroma layout at 8 and 10 bits, the
//! public `yuv_to_rgb`, and the strided plane copy every decoded frame goes through.

use bitvue_decode::decoder::{ChromaFormat, DecodedFrame};
use bitvue_decode::plane_utils::{extract_plane, PlaneConfig};
use bitvue_decode::strategy::{ScalarStrategy, YuvConversionStrategy};
use bitvue_decode::yuv::yuv_to_rgb;
use criterion::{criterion_group, criterion_main, Criterion};
use std::hint::black_box;

const W: usize = 1920;
const H: usize = 1080;

fn noise(seed: u64, n: usize) -> Vec<u8> {
    let mut s = seed | 1;
    (0..n)
        .map(|_| {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            (s >> 24) as u8
        })
        .collect()
}

/// `n` samples of `depth` bits as plane bytes.
fn samples(seed: u64, n: usize, depth: u8) -> Vec<u8> {
    if depth == 8 {
        return noise(seed, n);
    }
    let mask = (1u16 << depth) - 1;
    noise(seed, n * 2)
        .chunks(2)
        .flat_map(|c| (u16::from_le_bytes([c[0], c[1]]) & mask).to_le_bytes())
        .collect()
}

fn strategies() -> Vec<Box<dyn YuvConversionStrategy>> {
    let mut all: Vec<Box<dyn YuvConversionStrategy>> = vec![Box::new(ScalarStrategy::new())];
    #[cfg(target_arch = "aarch64")]
    all.push(Box::new(bitvue_decode::strategy::NeonStrategy::new()));
    #[cfg(target_arch = "x86_64")]
    all.push(Box::new(bitvue_decode::strategy::Avx2Strategy::new()));
    all.retain(|s| s.is_available());
    all
}

fn bench_strategies(c: &mut Criterion) {
    let mut group = c.benchmark_group("yuv_to_rgb_1080p");
    let mut rgb = vec![0u8; W * H * 3];
    for depth in [8u8, 10] {
        let y = samples(1, W * H, depth);
        for (name, chroma) in [
            ("420", W.div_ceil(2) * H.div_ceil(2)),
            ("422", W.div_ceil(2) * H),
            ("444", W * H),
        ] {
            let u = samples(2, chroma, depth);
            let v = samples(3, chroma, depth);
            for s in strategies() {
                group.bench_function(format!("{}/{name}/{depth}bit", s.name()), |b| {
                    b.iter(|| {
                        let r = match name {
                            "420" => s.convert_yuv420_to_rgb(&y, &u, &v, W, H, &mut rgb, depth),
                            "422" => s.convert_yuv422_to_rgb(&y, &u, &v, W, H, &mut rgb, depth),
                            _ => s.convert_yuv444_to_rgb(&y, &u, &v, W, H, &mut rgb, depth),
                        };
                        black_box(r).unwrap();
                        black_box(&rgb);
                    })
                });
            }
        }
    }
    group.finish();
}

fn bench_frame(c: &mut Criterion) {
    let chroma = W.div_ceil(2) * H.div_ceil(2);
    let frame = DecodedFrame {
        width: W as u32,
        height: H as u32,
        bit_depth: 8,
        y_plane: noise(1, W * H).into_boxed_slice().into(),
        y_stride: W,
        u_plane: Some(noise(2, chroma).into_boxed_slice().into()),
        u_stride: W / 2,
        v_plane: Some(noise(3, chroma).into_boxed_slice().into()),
        v_stride: W / 2,
        timestamp: 0,
        frame_type: None,
        qp_avg: None,
        chroma_format: ChromaFormat::Yuv420,
    };
    c.bench_function("yuv_to_rgb_frame_1080p_420_8bit", |b| {
        b.iter(|| black_box(yuv_to_rgb(black_box(&frame))))
    });
}

fn bench_extract_plane(c: &mut Criterion) {
    let mut group = c.benchmark_group("extract_plane_1080p");
    for depth in [8u8, 10] {
        let bytes = if depth > 8 { 2 } else { 1 };
        // dav1d pads luma rows; 64 bytes of padding like its default alignment
        let stride = W * bytes + 64;
        let source = noise(4, stride * H);
        let strided = PlaneConfig::new(W, H, stride, depth).unwrap();
        group.bench_function(format!("strided/{depth}bit"), |b| {
            b.iter(|| black_box(extract_plane(black_box(&source), strided).unwrap()))
        });
        let packed = PlaneConfig::new(W, H, W * bytes, depth).unwrap();
        group.bench_function(format!("contiguous/{depth}bit"), |b| {
            b.iter(|| black_box(extract_plane(black_box(&source), packed).unwrap()))
        });
    }
    group.finish();
}

criterion_group!(benches, bench_strategies, bench_frame, bench_extract_plane);
criterion_main!(benches);
