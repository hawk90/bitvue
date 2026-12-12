//! Debug YUV (reference-YUV comparison) -- raw planar/semi-planar YUV file reading and
//! frame-level PSNR/SSIM/diff comparison against stream A's decoded output. Distinct from
//! `decode_bridge`: that module decodes *compressed* bitstream frames; this reads *uncompressed*
//! samples straight off disk, no decode -- the "ground truth" reference a user loads via
//! Debug -> Open debug YUV... to check a decoder/encoder against (see
//! `frontend/contexts/YuvDiffContext.tsx`'s module doc for the workflow this backs).
//!
//! Session state (path/dimensions/format/bitdepth/offset/crop) lives in a `Mutex<Option<Session>>`
//! held by `main.rs` (`DebugYuvSlot`), not `bitvue_engine::Core` -- it isn't per-`StreamId` (A/B)
//! state, and `Core` is a leaf crate that can't depend on filesystem/decode concerns anyway (same
//! reasoning as `decode_bridge` living here rather than in `bitvue-indexer`).
//!
//! **Scoping decision**: diff/amplified/metrics all operate at 8-bit precision regardless of the
//! reference file's declared bit depth -- samples above 8 bits are right-shifted down before
//! comparison. This matches `decode_bridge`'s existing wire format (always 8-bit-packed bytes) and
//! the frontend's `VideoCanvas`/`yuv_to_rgb` rendering pipeline, neither of which has a 10/12/16-bit
//! path today. Real high-bit-depth comparison would need a second wire format and renderer path --
//! out of scope here, flagged for later if a real 10-bit+ test asset needs it. "reference" mode
//! (no decoded-frame comparison) still reads the file at its declared bit depth, just downshifts
//! for the wire the same way, so what's displayed is consistent across all four modes.
//!
//! Split by concern: this file owns the session/format model (`Session`/`LoadParams`/`YuvFormat`);
//! [`planes`] owns raw file I/O and 8-bit plane normalization (`Planes8`, `read_reference_frame`);
//! [`compare`] owns the comparison algorithms (`get_frame`, `compute_frame_metrics`,
//! `find_first_diff`); [`commands`] owns the wire-protocol command handlers.

mod commands;
mod compare;
mod planes;

pub use commands::{
    find_first_diff_frame, get_debug_yuv_frame, get_yuv_diff_metrics, get_yuv_diff_metrics_all,
    load_debug_yuv, set_debug_yuv_crop, set_debug_yuv_offset, unload_debug_yuv,
};
pub(crate) use planes::frame_byte_size;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum YuvFormat {
    I420,
    Nv12,
    Nv21,
    I422,
    I444,
}

impl YuvFormat {
    /// (horizontal, vertical) chroma subsampling ratio -- how much smaller each chroma plane's
    /// dimension is than luma's. Same ratio for planar (I420/I422/I444) and semi-planar
    /// (NV12/NV21) layouts; only the byte arrangement in the file differs, not the sample grid.
    fn chroma_ratio(self) -> (u32, u32) {
        match self {
            YuvFormat::I420 | YuvFormat::Nv12 | YuvFormat::Nv21 => (2, 2),
            YuvFormat::I422 => (2, 1),
            YuvFormat::I444 => (1, 1),
        }
    }

    fn chroma_subsampling_str(self) -> &'static str {
        match self {
            YuvFormat::I420 | YuvFormat::Nv12 | YuvFormat::Nv21 => "420",
            YuvFormat::I422 => "422",
            YuvFormat::I444 => "444",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, serde::Deserialize)]
pub struct Crop {
    pub left: u32,
    pub right: u32,
    pub top: u32,
    pub bottom: u32,
}

impl Crop {
    /// A crop must leave at least one column and one row of a `width`x`height` frame. One that
    /// does not would otherwise compare two empty frames and report them identical (#735).
    ///
    /// It must also start on a chroma sample of `format` (#740): a cropped plane is drawn with
    /// chroma column `x / h_ratio`, which only lines up with the source when `left` (and `top`)
    /// is a multiple of the subsampling ratio. Where it ends needs no rule: the last chroma
    /// sample may cover luma that was cut, as at the edge of any odd-sized picture.
    pub fn check(&self, width: u32, height: u32, format: YuvFormat) -> Result<(), String> {
        let across = u64::from(self.left) + u64::from(self.right);
        let down = u64::from(self.top) + u64::from(self.bottom);
        if across >= u64::from(width) || down >= u64::from(height) {
            return Err(format!(
                "crop L{} R{} T{} B{} leaves nothing of a {width}x{height} frame",
                self.left, self.right, self.top, self.bottom
            ));
        }
        let (h_ratio, v_ratio) = format.chroma_ratio();
        self.check_start(h_ratio, v_ratio, format.chroma_subsampling_str())
    }

    /// The chroma-alignment half of [`Crop::check`], for a plane set with this subsampling.
    pub(crate) fn check_start(
        &self,
        h_ratio: u32,
        v_ratio: u32,
        subsampling: &str,
    ) -> Result<(), String> {
        if !self.left.is_multiple_of(h_ratio) || !self.top.is_multiple_of(v_ratio) {
            return Err(format!(
                "crop L{} R{} T{} B{} starts inside a {subsampling} chroma sample: left must be a multiple of {h_ratio} and top of {v_ratio}",
                self.left, self.right, self.top, self.bottom
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, serde::Deserialize)]
pub struct LoadParams {
    pub path: String,
    pub width: u32,
    pub height: u32,
    pub format: YuvFormat,
    pub bitdepth: u8,
    #[serde(default)]
    pub picture_offset: i64,
    #[serde(default)]
    pub crop: Option<Crop>,
}

/// A loaded reference-YUV session. `picture_offset`/`crop` are mutated in place by
/// `set_debug_yuv_offset`/`set_debug_yuv_crop` (see `main.rs`) rather than replaced wholesale --
/// re-`load`ing would re-stat the file and re-validate frame_size for no reason.
#[derive(Debug, Clone)]
pub struct Session {
    pub path: String,
    pub width: u32,
    pub height: u32,
    pub format: YuvFormat,
    pub bitdepth: u8,
    pub picture_offset: i64,
    pub crop: Crop,
    pub frame_size: usize,
    pub frame_count: usize,
    /// Stream A's decode position for the single-frame commands (`get_debug_yuv_frame`,
    /// `get_yuv_diff_metrics`): stepping through frames continues one decoder instead of
    /// decoding from the stream start per request (#832). Shared by clones of the session.
    pub stream_a: StreamACursor,
}

/// The [`crate::decode_session::DecodeCursor`] a debug-YUV session keeps on stream A, behind a
/// lock of its own (the debug-YUV slot's lock already serializes the commands that use it).
#[derive(Clone, Default)]
pub struct StreamACursor(
    pub(crate) std::sync::Arc<std::sync::Mutex<Option<crate::decode_session::DecodeCursor>>>,
);

impl std::fmt::Debug for StreamACursor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("StreamACursor")
    }
}

pub fn load(params: LoadParams) -> Result<Session, String> {
    if params.width == 0 || params.height == 0 {
        return Err("width/height must be non-zero".to_string());
    }
    if !matches!(params.bitdepth, 8 | 10 | 12 | 16) {
        return Err(format!("unsupported bit depth: {}", params.bitdepth));
    }
    if let Some(crop) = &params.crop {
        crop.check(params.width, params.height, params.format)?;
    }
    let meta =
        std::fs::metadata(&params.path).map_err(|e| format!("cannot open {}: {e}", params.path))?;
    let frame_size = frame_byte_size(params.width, params.height, params.format, params.bitdepth)
        .ok_or_else(|| {
        format!(
            "a {}x{} {} {}-bit frame is too large to address",
            params.width,
            params.height,
            params.format.chroma_subsampling_str(),
            params.bitdepth
        )
    })?;
    let frame_count = (meta.len() as usize) / frame_size;
    if frame_count == 0 {
        return Err(format!(
            "file is smaller than one frame ({} bytes < {frame_size} bytes/frame -- check resolution/format/bit depth)",
            meta.len()
        ));
    }
    Ok(Session {
        path: params.path,
        width: params.width,
        height: params.height,
        format: params.format,
        bitdepth: params.bitdepth,
        picture_offset: params.picture_offset,
        crop: params.crop.unwrap_or_default(),
        frame_size,
        frame_count,
        stream_a: StreamACursor::default(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::write_i420_fixture;

    #[test]
    fn load_computes_real_frame_count_from_file_size() {
        let file = write_i420_fixture(4, 4, &[0, 1, 2]); // 3 frames of 24 bytes each
        let session = load(LoadParams {
            path: file.path().to_str().unwrap().to_string(),
            width: 4,
            height: 4,
            format: YuvFormat::I420,
            bitdepth: 8,
            picture_offset: 0,
            crop: None,
        })
        .unwrap();
        assert_eq!(session.frame_count, 3);
        assert_eq!(session.frame_size, 24);
    }

    #[test]
    fn load_file_smaller_than_one_frame_is_a_real_error() {
        let mut file = tempfile::NamedTempFile::new().unwrap();
        std::io::Write::write_all(&mut file, &[0u8; 5]).unwrap();
        let result = load(LoadParams {
            path: file.path().to_str().unwrap().to_string(),
            width: 4,
            height: 4,
            format: YuvFormat::I420,
            bitdepth: 8,
            picture_offset: 0,
            crop: None,
        });
        assert!(result.is_err());
    }

    #[test]
    fn crop_check_needs_one_column_and_one_row_left() {
        let crop = |left, right, top, bottom| Crop {
            left,
            right,
            top,
            bottom,
        };
        assert!(crop(3, 4, 0, 7).check(8, 8, YuvFormat::I444).is_ok());
        assert!(crop(0, 0, 0, 0).check(1, 1, YuvFormat::I444).is_ok());
        for c in [
            crop(4, 4, 0, 0),
            crop(8, 0, 0, 0),
            crop(0, 0, 0, 8),
            crop(0, 0, 5, 3),
            crop(u32::MAX, 1, 0, 0), // would wrap to 0 in u32
            crop(0, 0, 1, u32::MAX),
        ] {
            let err = c.check(8, 8, YuvFormat::I444).err().unwrap();
            assert!(
                err.ends_with("leaves nothing of a 8x8 frame"),
                "{c:?}: {err}"
            );
        }
    }

    #[test]
    fn load_rejects_a_crop_that_leaves_nothing() {
        let file = write_i420_fixture(4, 4, &[0]);
        let params = |top| LoadParams {
            path: file.path().to_str().unwrap().to_string(),
            width: 4,
            height: 4,
            format: YuvFormat::I420,
            bitdepth: 8,
            picture_offset: 0,
            crop: Some(Crop {
                left: 0,
                right: 0,
                top,
                bottom: 0,
            }),
        };
        assert_eq!(
            load(params(4)).err().unwrap(),
            "crop L0 R0 T4 B0 leaves nothing of a 4x4 frame"
        );
        assert_eq!(load(params(2)).unwrap().crop.top, 2);
        // #740: an odd top starts inside a 4:2:0 chroma row.
        assert_eq!(
            load(params(3)).err().unwrap(),
            "crop L0 R0 T3 B0 starts inside a 420 chroma sample: left must be a multiple of 2 and top of 2"
        );
    }

    fn params(path: &str, width: u32, height: u32, bitdepth: u8, crop: Option<Crop>) -> LoadParams {
        LoadParams {
            path: path.to_string(),
            width,
            height,
            format: YuvFormat::I420,
            bitdepth,
            picture_offset: 0,
            crop,
        }
    }

    fn file_of(len: usize) -> tempfile::NamedTempFile {
        let mut file = tempfile::NamedTempFile::new().unwrap();
        std::io::Write::write_all(&mut file, &vec![0x5A; len]).unwrap();
        file
    }

    /// Each check names its own reason, and they run in a fixed order: size, bit depth, crop, then
    /// the file. A request that is wrong in several ways gets the first reason, and a bad size or
    /// bit depth is reported without the file having to exist.
    #[test]
    fn load_checks_its_inputs_in_order_before_opening_the_file() {
        let missing = std::env::temp_dir().join("bitvue-no-such-reference.yuv");
        let missing = missing.to_str().unwrap();
        let nothing_left = Some(Crop {
            left: 4,
            right: 0,
            top: 0,
            bottom: 0,
        });
        let odd_left = Some(Crop {
            left: 1,
            right: 0,
            top: 0,
            bottom: 0,
        });
        let cases: [(LoadParams, &str); 9] = [
            (
                params(missing, 0, 4, 8, None),
                "width/height must be non-zero",
            ),
            (
                params(missing, 4, 0, 8, None),
                "width/height must be non-zero",
            ),
            (
                params(missing, 0, 0, 9, nothing_left),
                "width/height must be non-zero",
            ),
            (params(missing, 4, 4, 9, None), "unsupported bit depth: 9"),
            (
                params(missing, 4, 4, 0, nothing_left),
                "unsupported bit depth: 0",
            ),
            (
                params(missing, 4, 4, 8, nothing_left),
                "crop L4 R0 T0 B0 leaves nothing of a 4x4 frame",
            ),
            (
                params(missing, 4, 4, 8, odd_left),
                "crop L1 R0 T0 B0 starts inside a 420 chroma sample",
            ),
            (params(missing, 4, 4, 8, None), "cannot open "),
            (params(missing, 1, 1, 16, None), "cannot open "),
        ];
        for (p, want) in cases {
            let label = format!("{}x{} {}-bit {:?}", p.width, p.height, p.bitdepth, p.crop);
            let err = load(p).err().unwrap();
            assert!(err.starts_with(want), "{label}: {err}");
        }
        // The open error names the path the user gave, so they can see which file it was.
        let err = load(params(missing, 4, 4, 8, None)).err().unwrap();
        assert!(
            err.starts_with(&format!("cannot open {missing}: ")),
            "{err}"
        );
    }

    /// Every u8 value: only 8, 10, 12 and 16 are taken, and a depth above 8 reads two bytes a
    /// sample. A 2x2 I420 frame is 6 samples, so a 12-byte file holds two 8-bit frames or one
    /// 10/12/16-bit frame.
    #[test]
    fn load_takes_exactly_four_bit_depths_and_sizes_frames_by_them() {
        let file = file_of(12);
        let path = file.path().to_str().unwrap();
        let mut taken = Vec::new();
        for bitdepth in 0..=u8::MAX {
            match load(params(path, 2, 2, bitdepth, None)) {
                Ok(session) => {
                    let (size, count) = if bitdepth == 8 { (6, 2) } else { (12, 1) };
                    assert_eq!((session.frame_size, session.frame_count), (size, count));
                    assert_eq!(session.bitdepth, bitdepth);
                    taken.push(bitdepth);
                }
                Err(err) => assert_eq!(err, format!("unsupported bit depth: {bitdepth}")),
            }
        }
        assert_eq!(taken, [8, 10, 12, 16]);
    }

    /// Boundary values around whole frames, for every format and bit depth: a file one byte short
    /// of a frame is refused with both sizes in the reason, and any tail shorter than a frame is
    /// not counted. Adding one whole frame adds one to the count and nothing else.
    #[test]
    fn load_counts_only_whole_frames() {
        let formats = [
            YuvFormat::I420,
            YuvFormat::Nv12,
            YuvFormat::Nv21,
            YuvFormat::I422,
            YuvFormat::I444,
        ];
        for format in formats {
            for bitdepth in [8u8, 10, 12, 16] {
                for (width, height) in [(1, 1), (2, 2), (3, 5), (5, 3), (7, 1)] {
                    let fs = frame_byte_size(width, height, format, bitdepth).unwrap();
                    let open = |len: usize| {
                        let file = file_of(len);
                        load(LoadParams {
                            format,
                            ..params(file.path().to_str().unwrap(), width, height, bitdepth, None)
                        })
                    };
                    let label = format!("{format:?} {bitdepth}-bit {width}x{height}");
                    for len in [0, 1, fs - 1] {
                        assert_eq!(
                            open(len).err().unwrap(),
                            format!(
                                "file is smaller than one frame ({len} bytes < {fs} bytes/frame -- check resolution/format/bit depth)"
                            ),
                            "{label} len {len}"
                        );
                    }
                    for (len, count) in [
                        (fs, 1),
                        (fs + 1, 1),
                        (2 * fs - 1, 1),
                        (2 * fs, 2),
                        (3 * fs - 1, 2),
                        (3 * fs, 3),
                    ] {
                        let session = open(len).unwrap();
                        assert_eq!(
                            (session.frame_size, session.frame_count),
                            (fs, count),
                            "{label} len {len}"
                        );
                    }
                }
            }
        }
    }

    /// What the request asked for is what the session holds; no crop means an all-zero crop.
    #[test]
    fn load_keeps_the_request_in_the_session() {
        let file = file_of(48);
        let path = file.path().to_str().unwrap();
        let session = load(LoadParams {
            format: YuvFormat::Nv21,
            picture_offset: -3,
            ..params(
                path,
                4,
                2,
                10,
                Some(Crop {
                    left: 2,
                    right: 1,
                    top: 0,
                    bottom: 1,
                }),
            )
        })
        .unwrap();
        assert_eq!(session.path, path);
        assert_eq!((session.width, session.height), (4, 2));
        assert_eq!(session.format, YuvFormat::Nv21);
        assert_eq!(session.bitdepth, 10);
        assert_eq!(session.picture_offset, -3);
        let c = session.crop;
        assert_eq!((c.left, c.right, c.top, c.bottom), (2, 1, 0, 1));
        assert_eq!((session.frame_size, session.frame_count), (24, 2));

        let c = load(params(path, 4, 2, 8, None)).unwrap().crop;
        assert_eq!((c.left, c.right, c.top, c.bottom), (0, 0, 0, 0));
    }

    /// The wire shape: formats are lowercase names only, offset and crop may be left out, and a
    /// value outside its type (negative size, bit depth over 255) fails to parse rather than wrap.
    #[test]
    fn load_params_parse_the_wire_shape() {
        let parse = |v: serde_json::Value| serde_json::from_value::<LoadParams>(v);
        let base = serde_json::json!({"path": "a.yuv", "width": 4, "height": 2, "bitdepth": 8});
        for (name, format) in [
            ("i420", YuvFormat::I420),
            ("nv12", YuvFormat::Nv12),
            ("nv21", YuvFormat::Nv21),
            ("i422", YuvFormat::I422),
            ("i444", YuvFormat::I444),
        ] {
            let mut v = base.clone();
            v["format"] = name.into();
            let p = parse(v).unwrap();
            assert_eq!(p.format, format);
            assert_eq!(p.picture_offset, 0);
            assert!(p.crop.is_none());
        }
        for bad in ["I420", "yuv420p", "i400", ""] {
            let mut v = base.clone();
            v["format"] = bad.into();
            assert!(parse(v).is_err(), "{bad}");
        }
        let mut v = base.clone();
        v["format"] = "i420".into();
        v["picture_offset"] = (-7).into();
        v["crop"] = serde_json::json!({"left": 2, "right": 0, "top": 0, "bottom": 2});
        let p = parse(v.clone()).unwrap();
        assert_eq!(p.picture_offset, -7);
        assert_eq!(p.crop.unwrap().bottom, 2);
        for (key, bad) in [
            ("width", serde_json::json!(-1)),
            ("height", serde_json::json!(4294967296u64)),
            ("bitdepth", serde_json::json!(264)),
            ("bitdepth", serde_json::json!(-8)),
        ] {
            let mut w = v.clone();
            w[key] = bad.clone();
            assert!(parse(w).is_err(), "{key} = {bad}");
        }
        let mut w = v.clone();
        w["crop"] = serde_json::json!({"left": 2});
        assert!(parse(w).is_err(), "a crop needs all four edges");
    }

    /// #744: a size whose frame does not fit in memory addresses is refused with the size in the
    /// reason, for any file; one that fits but is larger than the file is the ordinary
    /// "smaller than one frame" error with the exact size.
    #[test]
    fn load_refuses_a_frame_too_large_to_address() {
        let file = file_of(64);
        let path = file.path().to_str().unwrap();
        for (format, name) in [(YuvFormat::I444, "444"), (YuvFormat::I420, "420")] {
            let err = load(LoadParams {
                format,
                ..params(path, u32::MAX, u32::MAX, 16, None)
            })
            .err()
            .unwrap();
            assert_eq!(
                err,
                format!("a 4294967295x4294967295 {name} 16-bit frame is too large to address")
            );
        }
        let err = load(params(path, u32::MAX, 1, 8, None)).err().unwrap();
        let fs = u32::MAX as usize + 2 * (u32::MAX as usize).div_ceil(2);
        assert_eq!(
            err,
            format!(
                "file is smaller than one frame (64 bytes < {fs} bytes/frame -- check resolution/format/bit depth)"
            )
        );
    }
}
