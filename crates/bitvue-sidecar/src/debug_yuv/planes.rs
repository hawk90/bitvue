//! Raw YUV file I/O and 8-bit plane normalization -- reads a reference file's frames off disk and
//! converts both reference and decoded-bitstream frames into the common [`Planes8`] shape
//! [`super::compare`]'s diff/metrics algorithms operate on.

use super::{Crop, Session, YuvFormat};
use crate::decode_bridge::DecodedYuvFrame;

pub(crate) fn bytes_per_sample(bitdepth: u8) -> usize {
    if bitdepth > 8 {
        2
    } else {
        1
    }
}

/// Per-frame byte size for `format`/`bitdepth` at `width`x`height` -- the same total regardless of
/// planar (I420/I422/I444) vs semi-planar (NV12/NV21) layout, since both store the same sample
/// count, just arranged differently in memory.
/// `None` when the size does not fit in a `usize` (#744): a width and height near `u32::MAX` would
/// otherwise panic on overflow in a debug build and wrap to a wrong size in a release one.
pub(crate) fn frame_byte_size(
    width: u32,
    height: u32,
    format: YuvFormat,
    bitdepth: u8,
) -> Option<usize> {
    let bps = bytes_per_sample(bitdepth);
    let (h_ratio, v_ratio) = format.chroma_ratio();
    let w = width as usize;
    let h = height as usize;
    let cw = width.div_ceil(h_ratio) as usize;
    let ch = height.div_ceil(v_ratio) as usize;
    let luma = w.checked_mul(h)?;
    let chroma = cw.checked_mul(ch)?.checked_mul(2)?;
    luma.checked_add(chroma)?.checked_mul(bps)
}

/// One frame's planes, post-crop -- the common representation both the reference file and a real
/// decoded bitstream frame get converted into before diffing. `T` is the sample type: [`Planes8`]
/// (8-bit, what the diff visualization works on) or [`Planes16`] (native bit depth, what the
/// metrics need so 10/12-bit sources are not truncated).
/// `pub(super)`: an implementation detail of the `debug_yuv` subsystem, never exposed on the wire
/// (always converted to a [`DecodedYuvFrame`] first via `planes_to_wire`), but shared across the
/// `planes`/`compare` submodule split, hence not fully private to this file.
pub(super) struct Planes<T> {
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) chroma_width: u32,
    pub(super) chroma_height: u32,
    /// Bits per sample of the values in `y`/`u`/`v` (8 for [`Planes8`]).
    pub(super) bit_depth: u8,
    pub(super) y: Vec<T>,
    pub(super) u: Vec<T>,
    pub(super) v: Vec<T>,
}

pub(super) type Planes8 = Planes<u8>;
pub(super) type Planes16 = Planes<u16>;

impl Planes16 {
    /// Drops the low `bit_depth - 8` bits of every sample.
    pub(super) fn to_8bit(&self) -> Planes8 {
        let shift = self.bit_depth.saturating_sub(8);
        let down = |p: &[u16]| p.iter().map(|&s| (s >> shift) as u8).collect();
        Planes8 {
            width: self.width,
            height: self.height,
            chroma_width: self.chroma_width,
            chroma_height: self.chroma_height,
            bit_depth: 8,
            y: down(&self.y),
            u: down(&self.u),
            v: down(&self.v),
        }
    }

    /// Scales every sample up to `bit_depth` (a no-op when already there), so two frames of
    /// different depths can be compared on one scale.
    pub(super) fn scaled_to(mut self, bit_depth: u8) -> Planes16 {
        if bit_depth > self.bit_depth {
            let shift = bit_depth - self.bit_depth;
            for p in [&mut self.y, &mut self.u, &mut self.v] {
                p.iter_mut().for_each(|s| *s <<= shift);
            }
            self.bit_depth = bit_depth;
        }
        self
    }
}

/// Cuts `left`/`right` columns and `top`/`bottom` rows off a `src_w`x`src_h` plane. The crop
/// must leave at least one sample each way: anything else is an error, not an empty or padded
/// plane.
fn crop_plane<T: Copy>(
    src: &[T],
    src_w: usize,
    src_h: usize,
    left: usize,
    right: usize,
    top: usize,
    bottom: usize,
) -> Result<(Vec<T>, usize, usize), String> {
    let new_w = src_w.checked_sub(left + right).filter(|&w| w > 0);
    let new_h = src_h.checked_sub(top + bottom).filter(|&h| h > 0);
    let (Some(new_w), Some(new_h)) = (new_w, new_h) else {
        return Err(format!(
            "crop L{left} R{right} T{top} B{bottom} leaves nothing of a {src_w}x{src_h} plane"
        ));
    };
    let mut out = Vec::with_capacity(new_w * new_h);
    for row in top..top + new_h {
        let start = row * src_w + left;
        out.extend_from_slice(&src[start..start + new_w]);
    }
    Ok((out, new_w, new_h))
}

fn apply_crop<T: Copy>(
    planes: Planes<T>,
    h_ratio: u32,
    v_ratio: u32,
    crop: Crop,
) -> Result<Planes<T>, String> {
    if crop.left == 0 && crop.right == 0 && crop.top == 0 && crop.bottom == 0 {
        return Ok(planes);
    }
    let (y, yw, yh) = crop_plane(
        &planes.y,
        planes.width as usize,
        planes.height as usize,
        crop.left as usize,
        crop.right as usize,
        crop.top as usize,
        crop.bottom as usize,
    )?;
    let subsampling = match (h_ratio, v_ratio) {
        (1, 1) => "444",
        (2, 1) => "422",
        _ => "420",
    };
    crop.check_start(h_ratio, v_ratio, subsampling)?;
    // Keep every chroma sample that covers a kept luma sample (#740): from the one at the (aligned)
    // start to the one covering the last kept column/row.
    let cl = (crop.left / h_ratio) as usize;
    let ct = (crop.top / v_ratio) as usize;
    let kept_cols = (yw as u32 + crop.left).div_ceil(h_ratio) as usize;
    let kept_rows = (yh as u32 + crop.top).div_ceil(v_ratio) as usize;
    let cr = (planes.chroma_width as usize).saturating_sub(kept_cols);
    let cb = (planes.chroma_height as usize).saturating_sub(kept_rows);
    let (u, cw, ch) = crop_plane(
        &planes.u,
        planes.chroma_width as usize,
        planes.chroma_height as usize,
        cl,
        cr,
        ct,
        cb,
    )?;
    let (v, _, _) = crop_plane(
        &planes.v,
        planes.chroma_width as usize,
        planes.chroma_height as usize,
        cl,
        cr,
        ct,
        cb,
    )?;
    Ok(Planes {
        width: yw as u32,
        height: yh as u32,
        chroma_width: cw as u32,
        chroma_height: ch as u32,
        bit_depth: planes.bit_depth,
        y,
        u,
        v,
    })
}

/// 8-bit view of [`read_reference_frame16`] (low bits dropped for a higher-bit-depth file).
pub(super) fn read_reference_frame(session: &Session, index: usize) -> Result<Planes8, String> {
    read_reference_frame16(session, index).map(|p| p.to_8bit())
}

/// Reads reference frame `index` (already offset-adjusted by the caller) at the file's native
/// bit depth (no truncation), de-interleaves NV12/NV21, and applies `session.crop`. Reopens the
/// file on every call rather than keeping a handle in `Session` -- simplest thing that works, same
/// "correctness first, not perf first" tradeoff `decode_bridge` already makes for stream decode.
pub(super) fn read_reference_frame16(session: &Session, index: usize) -> Result<Planes16, String> {
    use std::fs::File;
    use std::io::{Read, Seek, SeekFrom};

    if index >= session.frame_count {
        return Err(format!(
            "reference frame {index} out of range (file has {} frames)",
            session.frame_count
        ));
    }
    let mut file =
        File::open(&session.path).map_err(|e| format!("reopen {}: {e}", session.path))?;
    file.seek(SeekFrom::Start((index * session.frame_size) as u64))
        .map_err(|e| format!("seek: {e}"))?;
    let mut raw = vec![0u8; session.frame_size];
    file.read_exact(&mut raw)
        .map_err(|e| format!("read reference frame {index}: {e}"))?;

    let bps = bytes_per_sample(session.bitdepth);
    let w = session.width as usize;
    let h = session.height as usize;
    let (h_ratio, v_ratio) = session.format.chroma_ratio();
    let cw = session.width.div_ceil(h_ratio) as usize;
    let ch = session.height.div_ceil(v_ratio) as usize;

    let unpack = |bytes: &[u8], count: usize| -> Vec<u16> {
        if bps == 1 {
            bytes[..count].iter().map(|&b| b as u16).collect()
        } else {
            (0..count)
                .map(|i| (bytes[i * 2] as u16) | ((bytes[i * 2 + 1] as u16) << 8))
                .collect()
        }
    };

    let y_len = w * h;
    let c_len = cw * ch;
    let (y, u, v) = match session.format {
        YuvFormat::I420 | YuvFormat::I422 | YuvFormat::I444 => {
            let y_bytes = &raw[0..y_len * bps];
            let u_bytes = &raw[y_len * bps..(y_len + c_len) * bps];
            let v_bytes = &raw[(y_len + c_len) * bps..(y_len + 2 * c_len) * bps];
            (
                unpack(y_bytes, y_len),
                unpack(u_bytes, c_len),
                unpack(v_bytes, c_len),
            )
        }
        YuvFormat::Nv12 | YuvFormat::Nv21 => {
            let y_bytes = &raw[0..y_len * bps];
            let uv_bytes = &raw[y_len * bps..(y_len + 2 * c_len) * bps];
            let uv = unpack(uv_bytes, 2 * c_len);
            let mut u = Vec::with_capacity(c_len);
            let mut v = Vec::with_capacity(c_len);
            for i in 0..c_len {
                let (a, b) = (uv[i * 2], uv[i * 2 + 1]);
                if session.format == YuvFormat::Nv12 {
                    u.push(a);
                    v.push(b);
                } else {
                    v.push(a);
                    u.push(b);
                }
            }
            (unpack(y_bytes, y_len), u, v)
        }
    };

    let planes = Planes {
        width: session.width,
        height: session.height,
        chroma_width: cw as u32,
        chroma_height: ch as u32,
        bit_depth: session.bitdepth,
        y,
        u,
        v,
    };
    apply_crop(planes, h_ratio, v_ratio, session.crop)
}

/// 8-bit view of [`decoded_to_planes16`].
pub(super) fn decoded_to_planes8(frame: &DecodedYuvFrame, crop: Crop) -> Result<Planes8, String> {
    decoded_to_planes16(frame, crop).map(|p| p.to_8bit())
}

/// Converts a `decode_bridge::DecodedYuvFrame` (native bit depth, tightly packed) into the same
/// native-depth `Planes16` representation used for the reference file, applying the session's crop and
/// chroma ratio (from the *decoded* frame's own `chroma_subsampling`, not the reference file's
/// declared format -- they're expected to match for a meaningful diff, but crop math should use
/// whichever frame it's actually cropping).
pub(super) fn decoded_to_planes16(frame: &DecodedYuvFrame, crop: Crop) -> Result<Planes16, String> {
    let d = &frame.descriptor;
    let bps = bytes_per_sample(d.bit_depth);
    let unpack = |bytes: &[u8]| -> Vec<u16> {
        if bps == 1 {
            bytes.iter().map(|&b| b as u16).collect()
        } else {
            bytes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| (c[0] as u16) | ((c[1] as u16) << 8))
                .collect()
        }
    };
    let y = unpack(&frame.bytes[..d.y_len]);
    let u = unpack(&frame.bytes[d.y_len..d.y_len + d.u_len]);
    let v = unpack(&frame.bytes[d.y_len + d.u_len..d.y_len + d.u_len + d.v_len]);
    let (h_ratio, v_ratio) = match d.chroma_subsampling {
        "422" => (2, 1),
        "444" => (1, 1),
        _ => (2, 2), // "420" and any unrecognized value
    };
    let chroma_height = d.u_len.checked_div(d.u_stride).unwrap_or(0) as u32;
    let planes = Planes {
        width: d.width,
        height: d.height,
        chroma_width: d.u_stride as u32,
        chroma_height,
        bit_depth: d.bit_depth,
        y,
        u,
        v,
    };
    apply_crop(planes, h_ratio, v_ratio, crop)
}

pub(super) fn planes_to_wire(
    planes: &Planes8,
    chroma_subsampling: &'static str,
) -> DecodedYuvFrame {
    DecodedYuvFrame {
        descriptor: crate::decode_bridge::FrameDescriptor {
            width: planes.width,
            height: planes.height,
            bit_depth: 8,
            chroma_subsampling,
            y_stride: planes.width as usize,
            u_stride: planes.chroma_width as usize,
            v_stride: planes.chroma_width as usize,
            y_len: planes.y.len(),
            u_len: planes.u.len(),
            v_len: planes.v.len(),
        },
        bytes: [
            planes.y.as_slice(),
            planes.u.as_slice(),
            planes.v.as_slice(),
        ]
        .concat(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::debug_yuv::LoadParams;
    use crate::test_support::write_i420_fixture;
    use std::io::Write;

    #[test]
    fn frame_byte_size_i420_matches_the_standard_1_5x_formula() {
        // 4x4 I420: 16 luma + 2*(2*2) chroma = 24 bytes.
        assert_eq!(frame_byte_size(4, 4, YuvFormat::I420, 8), Some(24));
    }

    #[test]
    fn frame_byte_size_i444_has_full_res_chroma() {
        // 4x4 I444: 16 luma + 2*16 chroma = 48 bytes.
        assert_eq!(frame_byte_size(4, 4, YuvFormat::I444, 8), Some(48));
    }

    #[test]
    fn frame_byte_size_odd_dimensions_round_up_chroma() {
        // 3x3 I420: chroma dims ceil(3/2)=2 each way -> 9 + 2*4 = 17 bytes.
        assert_eq!(frame_byte_size(3, 3, YuvFormat::I420, 8), Some(17));
    }

    #[test]
    fn frame_byte_size_10bit_doubles_bytes() {
        assert_eq!(frame_byte_size(4, 4, YuvFormat::I420, 10), Some(48));
    }

    /// #845: the frontend's raw-YUV plane sizes (`frontend/utils/yuv/planeDims.ts`) are checked
    /// against this same table by `frontend/tests/utils/yuv/planeDims.test.ts`; here it is checked
    /// against `ChromaFormat::plane_dims` and `frame_byte_size`, so all three agree.
    #[test]
    fn chroma_plane_dims_table_matches_the_frontend() {
        use bitvue_decode::decoder::ChromaFormat;
        let table: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../frontend/test/fixtures/chromaPlaneDims.json"
        ))
        .unwrap();
        let cases = table["cases"].as_array().unwrap();
        assert_eq!(cases.len(), 54);
        let mut odd = 0;
        for c in cases {
            let n = |k: &str| c[k].as_u64().unwrap_or_else(|| panic!("{k} in {c}"));
            let (w, h, bd) = (n("width"), n("height"), n("bitDepth"));
            let (chroma, format) = match c["subsampling"].as_str().unwrap() {
                "420" => (ChromaFormat::Yuv420, YuvFormat::I420),
                "422" => (ChromaFormat::Yuv422, YuvFormat::I422),
                "444" => (ChromaFormat::Yuv444, YuvFormat::I444),
                s => panic!("subsampling {s}"),
            };
            assert_eq!(
                chroma.plane_dims(w as usize, h as usize),
                (n("chromaWidth") as usize, n("chromaHeight") as usize),
                "{c}"
            );
            assert_eq!(
                frame_byte_size(w as u32, h as u32, format, bd as u8),
                Some(n("frameBytes") as usize),
                "{c}"
            );
            if w % 2 == 1 || h % 2 == 1 {
                odd += 1;
            }
        }
        assert!(odd >= 30, "the table must keep its odd sizes, got {odd}");
    }

    /// The size in exact (u128) arithmetic, with the chroma ratios written out here rather than
    /// taken from the code under test.
    fn true_frame_size(width: u32, height: u32, format: YuvFormat, bitdepth: u8) -> u128 {
        let (hr, vr) = match format {
            YuvFormat::I420 | YuvFormat::Nv12 | YuvFormat::Nv21 => (2, 2),
            YuvFormat::I422 => (2, 1),
            YuvFormat::I444 => (1, 1),
        };
        let (w, h) = (width as u128, height as u128);
        let chroma = 2 * w.div_ceil(hr) * h.div_ceil(vr);
        (w * h + chroma) * if bitdepth > 8 { 2 } else { 1 }
    }

    fn check_against_true_size(width: u32, height: u32, format: YuvFormat, bitdepth: u8) {
        let truth = true_frame_size(width, height, format, bitdepth);
        let want = usize::try_from(truth).ok();
        assert_eq!(
            frame_byte_size(width, height, format, bitdepth),
            want,
            "{width}x{height} {format:?} {bitdepth}-bit (true size {truth})"
        );
    }

    /// #744: every pair of boundary sizes, every format and both sample widths. The size is the
    /// exact one when it fits in a usize and `None` when it does not -- never a wrapped value and
    /// never a panic.
    #[test]
    fn frame_byte_size_is_exact_or_none_at_every_boundary() {
        let edges = [
            0,
            1,
            2,
            3,
            65_535,
            65_536,
            (1 << 31) - 1,
            1 << 31,
            (1 << 31) + 1,
            u32::MAX - 1,
            u32::MAX,
        ];
        let mut none = 0;
        for format in FORMATS {
            for bitdepth in [8, 16] {
                for &width in &edges {
                    for &height in &edges {
                        check_against_true_size(width, height, format, bitdepth);
                        none +=
                            usize::from(frame_byte_size(width, height, format, bitdepth).is_none());
                    }
                }
            }
        }
        assert!(none > 0, "no boundary case overflowed");
    }

    proptest::proptest! {
        /// Random sizes, weighted to the region where the frame size crosses usize::MAX
        /// (width x height around 2^61..2^63).
        #[test]
        fn frame_byte_size_matches_exact_arithmetic(
            width in proptest::prop_oneof![proptest::num::u32::ANY, (1u32 << 30)..=u32::MAX],
            height in proptest::prop_oneof![proptest::num::u32::ANY, (1u32 << 30)..=u32::MAX],
            format in proptest::sample::select(FORMATS.to_vec()),
            bitdepth in proptest::sample::select(vec![8u8, 10, 12, 16]),
        ) {
            check_against_true_size(width, height, format, bitdepth);
        }
    }

    #[test]
    fn read_reference_frame_returns_the_right_frame_at_the_right_offset() {
        // 3 frames filled with 10, 20, 30 respectively -- reading index 1 should see all-20s.
        let file = write_i420_fixture(4, 4, &[10, 20, 30]);
        let session = super::super::load(LoadParams {
            path: file.path().to_str().unwrap().to_string(),
            width: 4,
            height: 4,
            format: YuvFormat::I420,
            bitdepth: 8,
            picture_offset: 0,
            crop: None,
        })
        .unwrap();
        let planes = read_reference_frame(&session, 1).unwrap();
        assert!(planes.y.iter().all(|&b| b == 20));
        assert!(planes.u.iter().all(|&b| b == 20));
        assert_eq!(planes.width, 4);
        assert_eq!(planes.height, 4);
    }

    #[test]
    fn read_reference_frame_out_of_range_is_a_real_error() {
        let file = write_i420_fixture(4, 4, &[0]);
        let session = super::super::load(LoadParams {
            path: file.path().to_str().unwrap().to_string(),
            width: 4,
            height: 4,
            format: YuvFormat::I420,
            bitdepth: 8,
            picture_offset: 0,
            crop: None,
        })
        .unwrap();
        assert!(read_reference_frame(&session, 5).is_err());
    }

    #[test]
    fn crop_trims_luma_and_chroma_by_the_declared_ratio() {
        let file = write_i420_fixture(8, 8, &[0]);
        let mut session = super::super::load(LoadParams {
            path: file.path().to_str().unwrap().to_string(),
            width: 8,
            height: 8,
            format: YuvFormat::I420,
            bitdepth: 8,
            picture_offset: 0,
            crop: None,
        })
        .unwrap();
        session.crop = Crop {
            left: 2,
            right: 2,
            top: 0,
            bottom: 0,
        };
        let planes = read_reference_frame(&session, 0).unwrap();
        assert_eq!(planes.width, 4, "8 - 2 - 2 luma cols");
        assert_eq!(planes.height, 8);
        assert_eq!(planes.chroma_width, 2, "chroma crop halved: 1 + 1");
        assert_eq!(planes.chroma_height, 4);
    }

    #[test]
    fn nv12_and_i420_produce_identical_planes_for_the_same_logical_content() {
        // Build one I420 frame and one NV12 frame with the same logical Y/U/V values, confirm
        // read_reference_frame de-interleaves NV12 back to the same result.
        let (w, h) = (4u32, 4u32);
        let y = vec![100u8; 16];
        let u = vec![50u8; 4];
        let v = vec![150u8; 4];

        let mut i420_bytes = Vec::new();
        i420_bytes.extend_from_slice(&y);
        i420_bytes.extend_from_slice(&u);
        i420_bytes.extend_from_slice(&v);
        let mut i420_file = tempfile::NamedTempFile::new().unwrap();
        i420_file.write_all(&i420_bytes).unwrap();

        let mut nv12_bytes = Vec::new();
        nv12_bytes.extend_from_slice(&y);
        for i in 0..4 {
            nv12_bytes.push(u[i]);
            nv12_bytes.push(v[i]);
        }
        let mut nv12_file = tempfile::NamedTempFile::new().unwrap();
        nv12_file.write_all(&nv12_bytes).unwrap();

        let i420_session = super::super::load(LoadParams {
            path: i420_file.path().to_str().unwrap().to_string(),
            width: w,
            height: h,
            format: YuvFormat::I420,
            bitdepth: 8,
            picture_offset: 0,
            crop: None,
        })
        .unwrap();
        let nv12_session = super::super::load(LoadParams {
            path: nv12_file.path().to_str().unwrap().to_string(),
            width: w,
            height: h,
            format: YuvFormat::Nv12,
            bitdepth: 8,
            picture_offset: 0,
            crop: None,
        })
        .unwrap();

        let i420_planes = read_reference_frame(&i420_session, 0).unwrap();
        let nv12_planes = read_reference_frame(&nv12_session, 0).unwrap();
        assert_eq!(i420_planes.y, nv12_planes.y);
        assert_eq!(i420_planes.u, nv12_planes.u);
        assert_eq!(i420_planes.v, nv12_planes.v);
    }

    /// A 6x4 I420 frame whose every sample is distinct: Y 0..24, U 100..106, V 200..206.
    fn numbered_6x4_session() -> (tempfile::NamedTempFile, Session) {
        let y: Vec<u8> = (0..24).collect();
        let u: Vec<u8> = (100..106).collect();
        let v: Vec<u8> = (200..206).collect();
        let file = crate::test_support::write_i420_frame(6, 4, &y, &u, &v);
        let session = super::super::load(LoadParams {
            path: file.path().to_str().unwrap().to_string(),
            width: 6,
            height: 4,
            format: YuvFormat::I420,
            bitdepth: 8,
            picture_offset: 0,
            crop: None,
        })
        .unwrap();
        (file, session)
    }

    fn crop(left: u32, right: u32, top: u32, bottom: u32) -> Crop {
        Crop {
            left,
            right,
            top,
            bottom,
        }
    }

    #[test]
    fn crop_keeps_exactly_the_samples_inside_it() {
        let (_file, mut session) = numbered_6x4_session();
        session.crop = crop(2, 1, 2, 0);
        let p = read_reference_frame(&session, 0).unwrap();
        assert_eq!((p.width, p.height), (3, 2));
        assert_eq!(p.y, vec![14, 15, 16, 20, 21, 22]);
        // Luma columns 2..=4 are covered by chroma columns 1..=2, luma rows 2..=3 by chroma row 1.
        assert_eq!((p.chroma_width, p.chroma_height), (2, 1));
        assert_eq!(p.u, vec![104, 105]);
        assert_eq!(p.v, vec![204, 205]);
    }

    #[test]
    fn an_odd_crop_keeps_chroma_lined_up_with_luma_or_is_refused() {
        // #740. 5x3 I420 (chroma 3x2): cutting the last column and row leaves 4x2 luma, covered by
        // chroma 2x1 -- not 3x2, which kept a chroma column and row for luma that was cut.
        let y: Vec<u8> = (0..15).collect();
        let u: Vec<u8> = (100..106).collect();
        let v: Vec<u8> = (200..206).collect();
        let file = crate::test_support::write_i420_frame(5, 3, &y, &u, &v);
        let mut session = super::super::load(LoadParams {
            path: file.path().to_str().unwrap().to_string(),
            width: 5,
            height: 3,
            format: YuvFormat::I420,
            bitdepth: 8,
            picture_offset: 0,
            crop: None,
        })
        .unwrap();
        session.crop = crop(0, 1, 0, 1);
        let p = read_reference_frame(&session, 0).unwrap();
        assert_eq!(
            (p.width, p.height, p.chroma_width, p.chroma_height),
            (4, 2, 2, 1)
        );
        assert_eq!((p.u, p.v), (vec![100, 101], vec![200, 201]));

        // Starting at an odd column or row would draw luma x with chroma x / 2 of the wrong pair.
        for c in [crop(1, 0, 0, 0), crop(0, 0, 1, 0)] {
            session.crop = c;
            let err = read_reference_frame(&session, 0).err().unwrap();
            assert!(err.contains("starts inside a 420 chroma sample"), "{err}");
        }
    }

    #[test]
    fn a_crop_on_one_side_only_takes_effect() {
        let (_file, mut session) = numbered_6x4_session();
        for (c, width, height, first_row) in [
            (crop(0, 1, 0, 0), 5, 4, vec![0, 1, 2, 3, 4]),
            (crop(0, 0, 2, 0), 6, 2, vec![12, 13, 14, 15, 16, 17]),
            (crop(0, 0, 0, 1), 6, 3, vec![0, 1, 2, 3, 4, 5]),
        ] {
            session.crop = c;
            let p = read_reference_frame(&session, 0).unwrap();
            assert_eq!((p.width, p.height), (width, height), "{c:?}");
            assert_eq!(&p.y[..width as usize], &first_row[..], "{c:?}");
            assert_eq!(p.y.len(), (width * height) as usize, "{c:?}");
        }
        // The last row of a bottom crop is row 2, not the cropped row 3.
        assert_eq!(
            read_reference_frame(&session, 0).unwrap().y[12..],
            [12, 13, 14, 15, 16, 17]
        );
    }

    #[test]
    fn a_crop_that_leaves_nothing_is_an_error_not_an_empty_or_padded_frame() {
        let (_file, mut session) = numbered_6x4_session();
        let frame = planes_to_wire(&read_reference_frame(&session, 0).unwrap(), "420");
        for (c, want) in [
            (
                crop(3, 3, 0, 0),
                "crop L3 R3 T0 B0 leaves nothing of a 6x4 plane",
            ),
            (
                crop(7, 0, 0, 0),
                "crop L7 R0 T0 B0 leaves nothing of a 6x4 plane",
            ),
            (
                crop(0, 0, 2, 2),
                "crop L0 R0 T2 B2 leaves nothing of a 6x4 plane",
            ),
            (
                crop(0, 0, 0, 9),
                "crop L0 R0 T0 B9 leaves nothing of a 6x4 plane",
            ),
        ] {
            session.crop = c;
            assert_eq!(read_reference_frame(&session, 0).err().unwrap(), want);
            assert_eq!(decoded_to_planes16(&frame, c).err().unwrap(), want);
            assert_eq!(decoded_to_planes8(&frame, c).err().unwrap(), want);
        }
        // One column and one row left is still a frame.
        session.crop = crop(2, 3, 2, 1);
        let p = read_reference_frame(&session, 0).unwrap();
        assert_eq!((p.width, p.height, p.y.clone()), (1, 1, vec![14]));
    }

    /// Writes one semi-planar frame: Y, then one interleaved chroma plane with U first (NV12) or V
    /// first (NV21). Samples are little-endian 16-bit when `bitdepth > 8`.
    fn semi_planar_session(
        (width, height): (u32, u32),
        format: YuvFormat,
        bitdepth: u8,
        (y, u, v): (&[u16], &[u16], &[u16]),
    ) -> (tempfile::NamedTempFile, Session) {
        let mut samples = y.to_vec();
        for (&cb, &cr) in u.iter().zip(v) {
            match format {
                YuvFormat::Nv12 => samples.extend([cb, cr]),
                _ => samples.extend([cr, cb]),
            }
        }
        let bytes: Vec<u8> = if bitdepth > 8 {
            samples.iter().flat_map(|s| s.to_le_bytes()).collect()
        } else {
            samples.iter().map(|&s| s as u8).collect()
        };
        let mut file = tempfile::NamedTempFile::new().unwrap();
        file.write_all(&bytes).unwrap();
        let session = super::super::load(LoadParams {
            path: file.path().to_str().unwrap().to_string(),
            width,
            height,
            format,
            bitdepth,
            picture_offset: 0,
            crop: None,
        })
        .unwrap();
        assert_eq!(
            session.frame_size,
            bytes.len(),
            "fixture is exactly one frame"
        );
        (file, session)
    }

    #[test]
    fn nv21_takes_v_from_the_first_sample_of_each_pair() {
        // Every chroma sample distinct, so a swapped pair or a shifted index lands on a wrong value.
        let y: Vec<u16> = (0..24).collect();
        let u: Vec<u16> = (100..106).collect();
        let v: Vec<u16> = (200..206).collect();
        for format in [YuvFormat::Nv12, YuvFormat::Nv21] {
            let (_file, session) = semi_planar_session((6, 4), format, 8, (&y, &u, &v));
            let p = read_reference_frame(&session, 0).unwrap();
            assert_eq!(p.y, (0..24).collect::<Vec<u8>>(), "{format:?}");
            assert_eq!(p.u, (100..106).collect::<Vec<u8>>(), "{format:?}");
            assert_eq!(p.v, (200..206).collect::<Vec<u8>>(), "{format:?}");
        }
    }

    #[test]
    fn semi_planar_10bit_odd_size_pairs_samples_not_bytes() {
        // 5x3 4:2:0 has 3x2 chroma (rounded up). 10-bit values above 255 put a non-zero high byte in
        // every sample, so pairing bytes instead of 16-bit samples, or dropping the high byte, shows.
        let y: Vec<u16> = (0..15).map(|i| 1000 + i).collect();
        let u: Vec<u16> = (0..6).map(|i| 300 + i).collect();
        let v: Vec<u16> = (0..6).map(|i| 700 + i).collect();
        for format in [YuvFormat::Nv12, YuvFormat::Nv21] {
            let (_file, session) = semi_planar_session((5, 3), format, 10, (&y, &u, &v));
            let p = read_reference_frame16(&session, 0).unwrap();
            assert_eq!((p.chroma_width, p.chroma_height), (3, 2), "{format:?}");
            assert_eq!(
                (p.y.as_slice(), p.u.as_slice(), p.v.as_slice()),
                (&y[..], &u[..], &v[..]),
                "{format:?}"
            );
        }
    }

    /// Model of one raw frame: Y, then U and V either as two planes or interleaved (NV12 U-first,
    /// NV21 V-first); little-endian 16-bit samples above 8 bits. Written independently of the reader.
    fn encode_frame(format: YuvFormat, bitdepth: u8, y: &[u16], u: &[u16], v: &[u16]) -> Vec<u8> {
        let mut samples = y.to_vec();
        match format {
            YuvFormat::Nv12 => u.iter().zip(v).for_each(|(&a, &b)| samples.extend([a, b])),
            YuvFormat::Nv21 => u.iter().zip(v).for_each(|(&a, &b)| samples.extend([b, a])),
            _ => samples.extend(u.iter().chain(v)),
        }
        if bitdepth > 8 {
            samples.iter().flat_map(|s| s.to_le_bytes()).collect()
        } else {
            samples.iter().map(|&s| s as u8).collect()
        }
    }

    /// `w`x`h` window of a `stride`-wide plane starting at (`x`, `y`).
    fn window(p: &[u16], stride: usize, x: usize, y: usize, w: usize, h: usize) -> Vec<u16> {
        (y..y + h)
            .flat_map(|r| p[r * stride + x..r * stride + x + w].to_vec())
            .collect()
    }

    const FORMATS: [YuvFormat; 5] = [
        YuvFormat::I420,
        YuvFormat::Nv12,
        YuvFormat::Nv21,
        YuvFormat::I422,
        YuvFormat::I444,
    ];

    proptest::proptest! {
        #![proptest_config(proptest::prelude::ProptestConfig::with_cases(256))]

        /// Round trip: any format, bit depth, size (odd included) and frame of a multi-frame file
        /// with a trailing partial frame reads back as exactly the samples written, at native depth
        /// and as the top 8 bits; any crop is refused or keeps exactly its window of every plane.
        #[test]
        fn reference_frames_read_back_what_was_written(
            format_i in 0usize..5,
            depth_i in 0usize..4,
            (w, h) in (1u32..=9, 1u32..=9),
            frames in 1usize..=3,
            pick in 0usize..3,
            // 0..=8 minus 4, floored at 0: over half the edges uncropped, so one- and two-sided crops
            // come up often.
            crop_steps in proptest::array::uniform4(0u32..=8),
            seed in proptest::prelude::any::<u64>(),
        ) {
            let format = FORMATS[format_i];
            let bitdepth = [8u8, 10, 12, 16][depth_i];
            let index = pick % frames;
            // Written out here, not taken from `chroma_ratio`, so the model does not share its bugs.
            let (hr, vr) = match format {
                YuvFormat::I444 => (1, 1),
                YuvFormat::I422 => (2, 1),
                _ => (2, 2),
            };
            let (cw, ch) = (w.div_ceil(hr) as usize, h.div_ceil(vr) as usize);
            let (wu, hu) = (w as usize, h as usize);

            let mut state = seed | 1;
            let mut sample = || {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                (state >> 11) as u16 & ((1u32 << bitdepth) - 1) as u16
            };
            let mut planes = Vec::new();
            let mut bytes = Vec::new();
            for _ in 0..frames {
                let y: Vec<u16> = (0..wu * hu).map(|_| sample()).collect();
                let u: Vec<u16> = (0..cw * ch).map(|_| sample()).collect();
                let v: Vec<u16> = (0..cw * ch).map(|_| sample()).collect();
                bytes.extend(encode_frame(format, bitdepth, &y, &u, &v));
                planes.push((y, u, v));
            }
            let frame_size = bytes.len() / frames;
            bytes.extend(std::iter::repeat_n(0xAB, frame_size - 1));
            let mut file = tempfile::NamedTempFile::new().unwrap();
            file.write_all(&bytes).unwrap();
            let mut session = super::super::load(LoadParams {
                path: file.path().to_str().unwrap().to_string(),
                width: w,
                height: h,
                format,
                bitdepth,
                picture_offset: 0,
                crop: None,
            })
            .unwrap();
            proptest::prop_assert_eq!(session.frame_size, frame_size);
            proptest::prop_assert_eq!(session.frame_count, frames);

            let (y, u, v) = &planes[index];
            let p = read_reference_frame16(&session, index).unwrap();
            proptest::prop_assert_eq!((p.width, p.height, p.bit_depth), (w, h, bitdepth));
            proptest::prop_assert_eq!((p.chroma_width as usize, p.chroma_height as usize), (cw, ch));
            proptest::prop_assert_eq!((&p.y, &p.u, &p.v), (y, u, v));
            let p8 = read_reference_frame(&session, index).unwrap();
            let top8 = |s: &[u16]| s.iter().map(|&x| (x >> (bitdepth - 8)) as u8).collect::<Vec<u8>>();
            proptest::prop_assert_eq!((p8.y, p8.u, p8.v), (top8(y), top8(u), top8(v)));
            let past_end = read_reference_frame16(&session, frames).err().unwrap();
            proptest::prop_assert!(past_end.contains("out of range"), "{}", past_end);

            // Any crop of 0..=4 per edge (over half of them 0): one that leaves nothing is refused,
            // then one starting inside a chroma sample (#740); any other keeps exactly the luma
            // window and the chroma samples covering it, first `l / hr` to last `(w - r - 1) / hr`.
            // The decoded-frame path cuts the same frame to the same planes.
            let [l, r, t, b] = crop_steps.map(|s| s.saturating_sub(4));
            session.crop = crop(l, r, t, b);
            let got = read_reference_frame16(&session, index);
            let wire = planes_to_wire(
                &read_reference_frame(&Session { crop: Crop::default(), ..session.clone() }, index)
                    .unwrap(),
                format.chroma_subsampling_str(),
            );
            let via_decoded = decoded_to_planes8(&wire, session.crop);
            let named = format!("crop L{l} R{r} T{t} B{b} ");
            if l + r >= w || t + b >= h {
                let err = got.err().unwrap();
                proptest::prop_assert!(err.starts_with(&(named.clone() + "leaves nothing")), "{}", err);
                proptest::prop_assert_eq!(via_decoded.err(), Some(err));
            } else if l % hr != 0 || t % vr != 0 {
                let err = got.err().unwrap();
                proptest::prop_assert!(err.starts_with(&(named.clone() + "starts inside")), "{}", err);
                proptest::prop_assert_eq!(via_decoded.err(), Some(err));
            } else {
                let c = got.unwrap();
                let (lw, lh) = ((w - l - r) as usize, (h - t - b) as usize);
                let (cx, cy) = ((l / hr) as usize, (t / vr) as usize);
                let ccw = ((w - r - 1) / hr) as usize - cx + 1;
                let cch = ((h - b - 1) / vr) as usize - cy + 1;
                proptest::prop_assert_eq!((c.width as usize, c.height as usize), (lw, lh));
                proptest::prop_assert_eq!((c.chroma_width as usize, c.chroma_height as usize), (ccw, cch));
                proptest::prop_assert_eq!(&c.y, &window(y, wu, l as usize, t as usize, lw, lh));
                proptest::prop_assert_eq!(&c.u, &window(u, cw, cx, cy, ccw, cch));
                proptest::prop_assert_eq!(&c.v, &window(v, cw, cx, cy, ccw, cch));
                let d = via_decoded.unwrap();
                let c8 = c.to_8bit();
                proptest::prop_assert_eq!((d.width, d.height, d.chroma_width, d.chroma_height),
                    (c8.width, c8.height, c8.chroma_width, c8.chroma_height));
                proptest::prop_assert_eq!((d.y, d.u, d.v), (c8.y, c8.u, c8.v));
            }
        }
    }
}
