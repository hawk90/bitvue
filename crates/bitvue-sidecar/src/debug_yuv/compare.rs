//! Comparison algorithms: produce a display frame in one of four modes (`get_frame`), compute
//! PSNR/SSIM metrics (`compute_frame_metrics`), or scan for the first pixel mismatch
//! (`find_first_diff`) against a loaded reference session.

use super::planes::{
    decoded_to_planes16, decoded_to_planes8, planes_to_wire, read_reference_frame,
    read_reference_frame16, Planes16,
};
use super::Session;
use crate::decode_bridge::{self, DecodedYuvFrame};
use crate::decode_feed::{FeedError, FrameFeed};
use crate::decode_session::{decode_frame, DecodeSessionError};
use bitvue_engine::{Core, StreamId};
use std::sync::atomic::{AtomicBool, Ordering};

/// [`find_first_diff`]'s error type -- distinguishes a genuine failure from a cooperative
/// mid-decode cancellation, so the caller can report `WireErrorCode::Cancelled` instead of a
/// generic internal error. See `main.rs`'s "Concurrency model" doc: this scans the stream frame
/// by frame from the start until it finds a mismatch (or runs out of frames), so it can take real
/// time on a long stream.
#[derive(Debug)]
pub enum FindFirstDiffError {
    Cancelled,
    Other(String),
}

impl From<FeedError> for FindFirstDiffError {
    fn from(e: FeedError) -> Self {
        match e {
            FeedError::Cancelled => FindFirstDiffError::Cancelled,
            other => FindFirstDiffError::Other(other.to_string()),
        }
    }
}

/// Stream A's decoded frame `frame_index`, the pixels `get_decoded_frame_yuv` gives the main
/// preview pane -- shared here so "decoded"/"diff"/"amplified" modes and the single-frame metrics
/// see exactly those. Continues the session's stream-A cursor (`Session::stream_a`), so stepping
/// forward through frames decodes each packet once instead of from the stream start per request
/// (#832); a backward step, a reopened stream A or an earlier failure starts it over.
fn decode_stream_a_frame(
    core: &Core,
    session: &Session,
    frame_index: usize,
) -> Result<DecodedYuvFrame, String> {
    let stream_state = core.get_stream(StreamId::A);
    let state = stream_state.read();
    let byte_cache = state
        .byte_cache
        .as_ref()
        .ok_or_else(|| "stream A not open".to_string())?
        .clone();
    drop(state);
    let identity = std::sync::Arc::as_ptr(&byte_cache) as usize;
    let data = crate::command_support::read_all(&byte_cache);
    let mut cursor = session.stream_a.0.lock().unwrap();
    // These commands take no cancel flag, as before.
    decode_frame(
        &mut cursor,
        identity,
        data,
        frame_index,
        &AtomicBool::new(false),
    )
    .map(|frame| decode_bridge::to_wire(&frame))
    .map_err(|e| match e {
        DecodeSessionError::Other(message) => message,
        DecodeSessionError::Cancelled => "cancelled".to_string(),
    })
}

/// Where decoded frame `frame_index` meets the reference file: reference frame
/// `frame_index + session.picture_offset`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReferenceSlot {
    /// Before the reference file's first frame (a negative offset).
    BeforeStart,
    At(usize),
    /// At or past the reference file's end; holds the index it would be.
    PastEnd(i128),
}

/// The sum is taken in i128, which holds every `usize + i64` exactly: `frame_index as i64` wraps
/// an index above `i64::MAX` to a negative one, and the i64 add itself can overflow (#761).
fn reference_slot(session: &Session, frame_index: usize) -> ReferenceSlot {
    let index = frame_index as i128 + i128::from(session.picture_offset);
    if index < 0 {
        ReferenceSlot::BeforeStart
    } else if index < session.frame_count as i128 {
        ReferenceSlot::At(index as usize)
    } else {
        ReferenceSlot::PastEnd(index)
    }
}

fn before_start_error(session: &Session, frame_index: usize) -> String {
    format!(
        "frame {frame_index} + offset {} is negative -- no reference frame there",
        session.picture_offset
    )
}

impl ReferenceSlot {
    /// The reference frame index, or the single-frame paths' error for no reference frame there.
    fn index(self, session: &Session, frame_index: usize) -> Result<usize, String> {
        match self {
            ReferenceSlot::At(index) => Ok(index),
            ReferenceSlot::BeforeStart => Err(before_start_error(session, frame_index)),
            ReferenceSlot::PastEnd(index) => Err(format!(
                "reference frame {index} out of range (file has {} frames)",
                session.frame_count
            )),
        }
    }
}

/// Amplification factors at or above this one already push a one-code difference from 128 to 0
/// or 255, so clamping to it leaves every output sample unchanged while keeping `delta * amp`
/// inside i32 (|delta| <= 255 for 8-bit planes). The wire carries a `u32`, which an `as i32` would
/// wrap to a negative factor or overflow the multiply (#768).
const AMPLIFY_SATURATION: u32 = 255;

fn amplify_factor(amplify: Option<u32>) -> i32 {
    amplify.unwrap_or(1).clamp(1, AMPLIFY_SATURATION) as i32
}

/// One "amplified" luma sample: the signed difference scaled by `amp`, centered at 128.
fn amplified_sample(delta: i32, amp: i32) -> u8 {
    (128 + delta * amp).clamp(0, 255) as u8
}

/// `frame_index` is the *display* index (stream A's decode order); the reference file is read at
/// `frame_index + session.picture_offset`.
pub fn get_frame(
    core: &Core,
    session: &Session,
    frame_index: usize,
    mode: &str,
    amplify: Option<u32>,
) -> Result<DecodedYuvFrame, String> {
    // Before the reference's start is rejected in every mode, before stream A is touched; past
    // its end only where the reference is read.
    let slot = reference_slot(session, frame_index);
    if slot == ReferenceSlot::BeforeStart {
        return Err(before_start_error(session, frame_index));
    }

    if mode == "reference" {
        let planes = read_reference_frame(session, slot.index(session, frame_index)?)?;
        return Ok(planes_to_wire(
            &planes,
            session.format.chroma_subsampling_str(),
        ));
    }

    let decoded_wire = decode_stream_a_frame(core, session, frame_index)?;
    if mode == "decoded" {
        return Ok(decoded_wire);
    }
    if mode != "diff" && mode != "amplified" {
        return Err(format!("unknown debug YUV display mode: {mode}"));
    }

    let decoded_planes = decoded_to_planes8(&decoded_wire, session.crop)?;
    let ref_planes = read_reference_frame(session, slot.index(session, frame_index)?)?;
    if decoded_planes.width != ref_planes.width || decoded_planes.height != ref_planes.height {
        return Err(format!(
            "decoded frame is {}x{} but reference frame (after crop) is {}x{} -- \
             load a matching-resolution reference or adjust crop",
            decoded_planes.width, decoded_planes.height, ref_planes.width, ref_planes.height
        ));
    }

    // Luma-only diff visualization (neutral mid-gray chroma) -- a standard debug-diff convention,
    // not an attempt at a full color diff. "diff" shows |decoded - reference|; "amplified" centers
    // the signed difference at 128 so both directions stay visible, scaled by `amplify`.
    let amp = amplify_factor(amplify);
    let y: Vec<u8> = decoded_planes
        .y
        .iter()
        .zip(ref_planes.y.iter())
        .map(|(d, r)| {
            let delta = *d as i32 - *r as i32;
            if mode == "amplified" {
                amplified_sample(delta, amp)
            } else {
                delta.unsigned_abs().min(255) as u8
            }
        })
        .collect();
    let chroma_len = decoded_planes.u.len();
    let u = vec![128u8; chroma_len];
    let v = vec![128u8; chroma_len];

    Ok(DecodedYuvFrame {
        descriptor: crate::decode_bridge::FrameDescriptor {
            width: decoded_planes.width,
            height: decoded_planes.height,
            bit_depth: 8,
            chroma_subsampling: session.format.chroma_subsampling_str(),
            y_stride: decoded_planes.width as usize,
            u_stride: decoded_planes.chroma_width as usize,
            v_stride: decoded_planes.chroma_width as usize,
            y_len: y.len(),
            u_len: u.len(),
            v_len: v.len(),
        },
        bytes: [y.as_slice(), u.as_slice(), v.as_slice()].concat(),
    })
}

pub struct DiffMetrics {
    pub frame_index: usize,
    pub psnr_y: f64,
    pub psnr_u: f64,
    pub psnr_v: f64,
    pub psnr_avg: f64,
    pub ssim_y: f64,
    /// Largest luma sample difference, in codes of the (common) bit depth the frames were compared at.
    pub max_diff_y: u16,
    pub has_mismatch: bool,
}

/// PSNR/SSIM for `frame_index` (display order) against the reference file at
/// `frame_index + session.picture_offset`, via `bitvue-metrics` (already-tested, real PSNR/SSIM --
/// not reimplemented here).
pub fn compute_frame_metrics(
    core: &Core,
    session: &Session,
    frame_index: usize,
) -> Result<DiffMetrics, String> {
    let slot = reference_slot(session, frame_index);
    if slot == ReferenceSlot::BeforeStart {
        return Err(before_start_error(session, frame_index));
    }
    let decoded_wire = decode_stream_a_frame(core, session, frame_index)?;
    let decoded_planes = decoded_to_planes16(&decoded_wire, session.crop)?;
    let ref_planes = read_reference_frame16(session, slot.index(session, frame_index)?)?;

    if decoded_planes.width != ref_planes.width || decoded_planes.height != ref_planes.height {
        return Err(format!(
            "decoded frame is {}x{} but reference frame (after crop) is {}x{} -- \
             load a matching-resolution reference or adjust crop",
            decoded_planes.width, decoded_planes.height, ref_planes.width, ref_planes.height
        ));
    }

    metrics_for_planes(frame_index, ref_planes, decoded_planes)
}

/// Puts both frames on the higher of their two bit depths (a lower-depth one is scaled up by
/// left shift), so samples are compared at full precision instead of being truncated to 8 bits.
fn align_bit_depth(a: Planes16, b: Planes16) -> (Planes16, Planes16) {
    let depth = a.bit_depth.max(b.bit_depth);
    (a.scaled_to(depth), b.scaled_to(depth))
}

/// PSNR/SSIM/max-diff of one decoded frame against one reference frame, both native-bit-depth
/// planes of the same size (the callers check that). PSNR/SSIM use the full sample range
/// (`2^bit_depth - 1`), not an 8-bit-truncated copy. Shared by the single-frame and whole-stream
/// paths.
fn metrics_for_planes(
    frame_index: usize,
    ref_planes: Planes16,
    decoded_planes: Planes16,
) -> Result<DiffMetrics, String> {
    let (ref_planes, decoded_planes) = align_bit_depth(ref_planes, decoded_planes);
    let bit_depth = ref_planes.bit_depth;
    let reference = bitvue_metrics::YuvFrame16 {
        y: &ref_planes.y,
        u: &ref_planes.u,
        v: &ref_planes.v,
        width: ref_planes.width as usize,
        height: ref_planes.height as usize,
        chroma_width: ref_planes.chroma_width as usize,
        chroma_height: ref_planes.chroma_height as usize,
        bit_depth,
    };
    let distorted = bitvue_metrics::YuvFrame16 {
        y: &decoded_planes.y,
        u: &decoded_planes.u,
        v: &decoded_planes.v,
        width: decoded_planes.width as usize,
        height: decoded_planes.height as usize,
        chroma_width: decoded_planes.chroma_width as usize,
        chroma_height: decoded_planes.chroma_height as usize,
        bit_depth,
    };
    let (psnr_y, psnr_u, psnr_v) =
        bitvue_metrics::psnr_yuv16(&reference, &distorted).map_err(|e| e.to_string())?;
    let (ssim_y, _ssim_u, _ssim_v) =
        bitvue_metrics::ssim_yuv16(&reference, &distorted).map_err(|e| e.to_string())?;
    // `psnr()` returns `f64::INFINITY` for byte-identical planes -- JSON has no representation for
    // that (serde_json silently turns it into `null`), so clamp to a finite sentinel. 100 dB is
    // comfortably above any real lossy-codec PSNR and matches the frontend's own `fmt()` helper,
    // which already treats any value >= 99.99 dB as "∞" for display.
    const PSNR_INFINITY_SENTINEL: f64 = 100.0;
    let clamp_psnr = |v: f64| {
        if v.is_finite() {
            v
        } else {
            PSNR_INFINITY_SENTINEL
        }
    };
    let (psnr_y, psnr_u, psnr_v) = (clamp_psnr(psnr_y), clamp_psnr(psnr_u), clamp_psnr(psnr_v));
    // 6:1:1 weighted average PSNR -- standard video-quality convention (luma weighted 6x each
    // chroma plane, matching how the eye perceives luma vs chroma error).
    let psnr_avg = (6.0 * psnr_y + psnr_u + psnr_v) / 8.0;
    let max_diff_y = ref_planes
        .y
        .iter()
        .zip(decoded_planes.y.iter())
        .map(|(a, b)| a.abs_diff(*b))
        .max()
        .unwrap_or(0);

    Ok(DiffMetrics {
        frame_index,
        psnr_y,
        psnr_u,
        psnr_v,
        psnr_avg,
        ssim_y,
        max_diff_y,
        has_mismatch: max_diff_y > 0,
    })
}

/// Decodes stream A once, in decode order, calling `visit(index, frame)` for every decoded frame
/// until it returns `true` (stop) or the stream runs out. One streaming pass, unlike
/// `get_frame`/`compute_frame_metrics` (one `get_decoded_frame_yuv`-style redecode-from-scratch
/// per call) -- same reasoning as `decode_bridge::get_thumbnails` batching one decode pass across
/// many requested indices. `cancel_flag` is checked once per encoded packet and once per decoded
/// frame: each is a real decode/compare, so per-frame is the right granularity for a loop that
/// can walk the whole stream.
fn for_each_decoded_frame(
    core: &Core,
    cancel_flag: &AtomicBool,
    mut visit: impl FnMut(usize, &bitvue_decode::DecodedFrame) -> bool,
) -> Result<(), FindFirstDiffError> {
    let stream_state = core.get_stream(StreamId::A);
    let state = stream_state.read();
    let byte_cache = state
        .byte_cache
        .as_ref()
        .ok_or_else(|| FindFirstDiffError::Other("stream A not open".to_string()))?
        .clone();
    drop(state);
    // The whole mapped file: a range of exactly its length cannot be out of bounds, and the
    // mapping's length never changes after it is made.
    let data = byte_cache
        .read_range(0, byte_cache.len() as usize)
        .expect("reading a whole mapped file cannot fail");

    let mut feed = FrameFeed::open(data).map_err(FindFirstDiffError::Other)?;
    while let Some((index, decoded)) = feed.next_frame(Some(cancel_flag))? {
        if cancel_flag.load(Ordering::SeqCst) {
            return Err(FindFirstDiffError::Cancelled);
        }
        if visit(index, &decoded) {
            break;
        }
    }
    Ok(())
}

/// What the whole-stream scans do with one decoded frame.
enum Pairing {
    /// The reference starts later (negative offset): skip this frame, later ones may pair (#760).
    BeforeReference,
    /// The reference has run out: stop, no later frame pairs either.
    PastReference,
    /// The reference frame and the decoded frame, both cropped.
    Frames(Planes16, Planes16),
}

/// The reference frame for decoded frame `index` (`index + session.picture_offset`) and the
/// decoded frame, or where `index` falls outside the reference file; an error when either frame
/// cannot be read or cropped. An error is not the end of the reference: treating it as one would
/// report "no difference" for frames never compared (#735).
fn planes_to_compare(
    session: &Session,
    index: usize,
    decoded: &bitvue_decode::DecodedFrame,
) -> Result<Pairing, String> {
    let ref_index = match reference_slot(session, index) {
        ReferenceSlot::At(ref_index) => ref_index,
        ReferenceSlot::BeforeStart => return Ok(Pairing::BeforeReference),
        ReferenceSlot::PastEnd(_) => return Ok(Pairing::PastReference),
    };
    let reference = read_reference_frame16(session, ref_index)?;
    let decoded = decoded_to_planes16(&decode_bridge::to_wire(decoded), session.crop)?;
    Ok(Pairing::Frames(reference, decoded))
}

/// Scans stream A in decode order, comparing each decoded frame's Y plane against the
/// corresponding reference frame (`decoded_index + picture_offset`), stopping at the first pixel
/// mismatch. Returns `(first_mismatched_frame_index, frames_actually_compared)` -- decoded frames
/// before the reference's start (negative offset) are skipped, not compared, and comparison stops
/// early (without an error) once the reference file runs out of frames to compare against.
pub fn find_first_diff(
    core: &Core,
    session: &Session,
    cancel_flag: &AtomicBool,
) -> Result<(Option<usize>, usize), FindFirstDiffError> {
    let mut checked = 0usize;
    let mut found: Option<usize> = None;
    let mut failure: Option<String> = None;
    for_each_decoded_frame(core, cancel_flag, |index, decoded| {
        let (ref_planes, decoded_planes) = match planes_to_compare(session, index, decoded) {
            Ok(Pairing::Frames(reference, decoded)) => (reference, decoded),
            Ok(Pairing::BeforeReference) => return false, // reference not started yet -- skip
            Ok(Pairing::PastReference) => return true,    // out of reference frames -- stop
            Err(message) => {
                failure = Some(message);
                return true;
            }
        };
        // Full-precision compare: a difference only in the low bits of a 10-bit stream is still
        // a mismatch.
        let (ref_planes, decoded_planes) = align_bit_depth(ref_planes, decoded_planes);
        if decoded_planes.width != ref_planes.width || decoded_planes.height != ref_planes.height {
            failure = Some(format!(
                "decoded frame {index} is {}x{} but reference frame (after crop) is {}x{} -- \
                 load a matching-resolution reference or adjust crop",
                decoded_planes.width, decoded_planes.height, ref_planes.width, ref_planes.height
            ));
            return true;
        }
        checked += 1;
        if decoded_planes
            .y
            .iter()
            .zip(ref_planes.y.iter())
            .any(|(a, b)| a != b)
        {
            found = Some(index);
            return true;
        }
        false
    })?;
    match failure {
        Some(message) => Err(FindFirstDiffError::Other(message)),
        None => Ok((found, checked)),
    }
}

/// PSNR/SSIM of every decoded frame of stream A against the reference, in one decode pass.
/// Decoded frames before the reference's start (negative offset) have no entry, and the scan
/// stops without an error when the reference runs out of frames (either way the result holds
/// fewer entries than the stream has frames). A frame whose size differs from the reference's is an
/// error, same as the single-frame path -- it would otherwise silently produce no number.
pub fn compute_all_metrics(
    core: &Core,
    session: &Session,
    cancel_flag: &AtomicBool,
) -> Result<Vec<DiffMetrics>, FindFirstDiffError> {
    let mut all = Vec::new();
    let mut failure: Option<String> = None;
    for_each_decoded_frame(core, cancel_flag, |index, decoded| {
        let (ref_planes, decoded_planes) = match planes_to_compare(session, index, decoded) {
            Ok(Pairing::Frames(reference, decoded)) => (reference, decoded),
            Ok(Pairing::BeforeReference) => return false, // reference not started yet -- skip
            Ok(Pairing::PastReference) => return true,    // out of reference frames -- stop
            Err(message) => {
                failure = Some(message);
                return true;
            }
        };
        if decoded_planes.width != ref_planes.width || decoded_planes.height != ref_planes.height {
            failure = Some(format!(
                "decoded frame {index} is {}x{} but reference frame (after crop) is {}x{} -- \
                 load a matching-resolution reference or adjust crop",
                decoded_planes.width, decoded_planes.height, ref_planes.width, ref_planes.height
            ));
            return true;
        }
        match metrics_for_planes(index, ref_planes, decoded_planes) {
            Ok(m) => {
                all.push(m);
                false
            }
            Err(message) => {
                failure = Some(message);
                true
            }
        }
    })?;
    match failure {
        Some(message) => Err(FindFirstDiffError::Other(message)),
        None => Ok(all),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::debug_yuv::{LoadParams, YuvFormat};
    use crate::test_support::write_i420_fixture;

    #[test]
    fn get_frame_reference_mode_does_not_need_stream_a_open() {
        let file = write_i420_fixture(4, 4, &[42]);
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
        let core = Core::new(); // no stream opened at all
        let frame = get_frame(&core, &session, 0, "reference", None).unwrap();
        assert_eq!(frame.descriptor.width, 4);
        assert_eq!(frame.descriptor.height, 4);
        assert!(frame.bytes[..frame.descriptor.y_len]
            .iter()
            .all(|&b| b == 42));
    }

    #[test]
    fn get_frame_decoded_mode_without_open_stream_is_a_real_error() {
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
        let core = Core::new();
        assert!(get_frame(&core, &session, 0, "decoded", None).is_err());
    }

    #[test]
    fn get_frame_unknown_mode_is_a_real_error() {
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
        let core = Core::new();
        assert!(get_frame(&core, &session, 0, "not-a-real-mode", None).is_err());
    }

    fn flat_planes16(w: u32, h: u32, bit_depth: u8, y: u16) -> Planes16 {
        let cw = w.div_ceil(2);
        let ch = h.div_ceil(2);
        Planes16 {
            width: w,
            height: h,
            chroma_width: cw,
            chroma_height: ch,
            bit_depth,
            y: vec![y; (w * h) as usize],
            u: vec![512; (cw * ch) as usize],
            v: vec![512; (cw * ch) as usize],
        }
    }

    /// 10-bit samples that differ only in their low bits: truncating to 8 bits hides the error
    /// entirely (the #636 bug); full-bit metrics must see it and use MAX = 1023.
    #[test]
    fn metrics_use_the_full_10bit_range_not_an_8bit_truncation() {
        let reference = flat_planes16(8, 8, 10, 500);
        let decoded = flat_planes16(8, 8, 10, 503);
        // What the old 8-bit path saw: 500>>2 == 503>>2 == 125 -> identical.
        assert_eq!(reference.to_8bit().y, decoded.to_8bit().y);

        let m = metrics_for_planes(0, reference, decoded).unwrap();
        let want = 10.0 * (1023.0f64 * 1023.0 / 9.0).log10(); // MSE 9 on luma
        assert!((m.psnr_y - want).abs() < 1e-9, "{} vs {want}", m.psnr_y);
        assert_eq!(m.max_diff_y, 3);
        assert!(m.has_mismatch);
    }

    #[test]
    fn identical_10bit_frames_have_no_mismatch() {
        let m = metrics_for_planes(
            0,
            flat_planes16(8, 8, 10, 700),
            flat_planes16(8, 8, 10, 700),
        )
        .unwrap();
        assert_eq!(m.max_diff_y, 0);
        assert!(!m.has_mismatch);
        assert_eq!(m.psnr_y, 100.0);
    }

    /// 8-bit reference vs 10-bit decode compares on the 10-bit scale (8-bit scaled up by 4).
    #[test]
    fn mixed_bit_depths_compare_on_the_higher_scale() {
        let m = metrics_for_planes(0, flat_planes16(8, 8, 8, 100), flat_planes16(8, 8, 10, 402))
            .unwrap();
        assert_eq!(m.max_diff_y, 2); // 100 << 2 == 400 vs 402
    }

    /// End to end through the real file/decoded-frame readers: a 10-bit reference file and a
    /// 10-bit "decoded" frame keep every bit.
    #[test]
    fn readers_keep_all_10bit_bits() {
        use crate::decode_bridge::{DecodedYuvFrame, FrameDescriptor};
        use std::io::Write;
        let (w, h) = (4u32, 4u32);
        let samples: Vec<u16> = (0..24).map(|i| 1000 + i as u16).collect(); // 16 Y + 4 U + 4 V
        let mut file = tempfile::NamedTempFile::new().unwrap();
        for s in &samples {
            file.write_all(&s.to_le_bytes()).unwrap();
        }
        let session = super::super::load(LoadParams {
            path: file.path().to_str().unwrap().to_string(),
            width: w,
            height: h,
            format: YuvFormat::I420,
            bitdepth: 10,
            picture_offset: 0,
            crop: None,
        })
        .unwrap();
        let reference = read_reference_frame16(&session, 0).unwrap();
        assert_eq!(reference.bit_depth, 10);
        assert_eq!(reference.y, samples[..16]);

        let bytes: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        let frame = DecodedYuvFrame {
            descriptor: FrameDescriptor {
                width: w,
                height: h,
                bit_depth: 10,
                chroma_subsampling: "420",
                y_stride: 4,
                u_stride: 2,
                v_stride: 2,
                y_len: 32,
                u_len: 8,
                v_len: 8,
            },
            bytes,
        };
        let decoded = decoded_to_planes16(&frame, session.crop).unwrap();
        assert_eq!(decoded.y, reference.y);
        assert_eq!(decoded.u, reference.u);
        let m = metrics_for_planes(0, reference, decoded).unwrap();
        assert!(!m.has_mismatch);
    }

    // ---- #572: edge cases for the comparison paths, driven by a real 194x72 AV1 clip ----

    const CLIP_194X72: &[u8] = include_bytes!("../../../../test_data/av1_aomenc_194x72.ivf");
    const CLIP_FRAMES: usize = 10;

    fn clip_core() -> Core {
        let core = Core::new();
        crate::test_support::open_fixture_bytes(&core, "A", CLIP_194X72);
        core
    }

    fn session_for(
        file: &tempfile::NamedTempFile,
        width: u32,
        height: u32,
        picture_offset: i64,
    ) -> Session {
        super::super::load(LoadParams {
            path: file.path().to_str().unwrap().to_string(),
            width,
            height,
            format: YuvFormat::I420,
            bitdepth: 8,
            picture_offset,
            crop: None,
        })
        .unwrap()
    }

    /// Decoded frames of the clip as tightly packed I420 bytes (what a matching reference file
    /// holds).
    fn clip_frames_i420(core: &Core, count: usize) -> Vec<Vec<u8>> {
        let probe = write_i420_fixture(194, 72, &[0]);
        let session = session_for(&probe, 194, 72, 0);
        (0..count)
            .map(|i| {
                let f = get_frame(core, &session, i, "decoded", None).unwrap();
                let d = &f.descriptor;
                assert_eq!((d.width, d.height, d.bit_depth), (194, 72, 8));
                assert_eq!((d.y_stride, d.u_stride, d.v_stride), (194, 97, 97));
                f.bytes
            })
            .collect()
    }

    fn reference_file(frames: &[Vec<u8>]) -> tempfile::NamedTempFile {
        use std::io::Write;
        let mut file = tempfile::NamedTempFile::new().unwrap();
        for f in frames {
            file.write_all(f).unwrap();
        }
        file
    }

    #[test]
    fn get_frame_negative_reference_index_is_rejected_in_every_mode() {
        let file = write_i420_fixture(194, 72, &[0, 0]);
        let session = session_for(&file, 194, 72, -3);
        let core = Core::new(); // rejected before stream A is touched
        for mode in ["reference", "decoded", "diff", "amplified", "bogus"] {
            let err = get_frame(&core, &session, 2, mode, None).err().unwrap();
            assert!(
                err.contains("frame 2 + offset -3 is negative"),
                "{mode}: {err}"
            );
        }
        // frame 3 + -3 == 0 is the first valid reference frame: the guard is "< 0", not "<= 0".
        assert!(get_frame(&core, &session, 3, "reference", None).is_ok());
    }

    #[test]
    fn compute_frame_metrics_negative_reference_index_is_rejected() {
        let file = write_i420_fixture(194, 72, &[0]);
        let session = session_for(&file, 194, 72, -1);
        let err = compute_frame_metrics(&clip_core(), &session, 0)
            .err()
            .unwrap();
        assert!(err.contains("frame 0 + offset -1 is negative"), "{err}");
        // Rejected before stream A is decoded: with no stream open the answer is the same.
        let err = compute_frame_metrics(&Core::new(), &session, 0)
            .err()
            .unwrap();
        assert!(err.contains("frame 0 + offset -1 is negative"), "{err}");
    }

    #[test]
    fn get_frame_reference_index_past_the_end_is_an_out_of_range_error() {
        let file = write_i420_fixture(194, 72, &[1, 2]);
        let core = clip_core();
        let session = session_for(&file, 194, 72, 0);
        let want = "reference frame 2 out of range (file has 2 frames)";
        assert_eq!(
            get_frame(&core, &session, 2, "reference", None)
                .err()
                .unwrap(),
            want
        );
        // diff/amplified decode stream A first (frame 2 exists there), then hit the same limit.
        for mode in ["diff", "amplified"] {
            assert_eq!(
                get_frame(&core, &session, 2, mode, None).err().unwrap(),
                want
            );
        }
        // A positive offset pushes an in-range display index past the end as well.
        let shifted = session_for(&file, 194, 72, 1);
        assert_eq!(
            get_frame(&core, &shifted, 1, "diff", None).err().unwrap(),
            want
        );
        // ...and compute_frame_metrics reports the same.
        assert_eq!(
            compute_frame_metrics(&core, &session, 5).err().unwrap(),
            "reference frame 5 out of range (file has 2 frames)"
        );
    }

    #[test]
    fn get_frame_unknown_and_empty_modes_name_the_mode() {
        let file = write_i420_fixture(194, 72, &[0]);
        let session = session_for(&file, 194, 72, 0);
        let core = clip_core();
        for mode in ["foo", "", "Diff", "DECODED"] {
            let err = get_frame(&core, &session, 0, mode, None).err().unwrap();
            assert_eq!(err, format!("unknown debug YUV display mode: {mode}"));
        }
    }

    #[test]
    fn get_frame_decoded_mode_returns_stream_a_pixels_not_the_reference() {
        let file = write_i420_fixture(194, 72, &[200]);
        let session = session_for(&file, 194, 72, 0);
        let core = clip_core();
        let frame = get_frame(&core, &session, 0, "decoded", None).unwrap();
        assert_eq!(frame.descriptor.width, 194);
        assert_eq!(frame.descriptor.height, 72);
        assert_eq!(frame.descriptor.y_len, 194 * 72);
        assert_eq!(frame.bytes.len(), 194 * 72 + 2 * 97 * 36);
        assert!(frame.bytes[..frame.descriptor.y_len]
            .iter()
            .any(|&b| b != 200));
    }

    #[test]
    fn diff_and_amplified_against_an_identical_reference_are_flat() {
        let core = clip_core();
        let frames = clip_frames_i420(&core, 2);
        let file = reference_file(&frames);
        let session = session_for(&file, 194, 72, 0);
        let diff = get_frame(&core, &session, 1, "diff", None).unwrap();
        let y_len = 194 * 72;
        assert_eq!(diff.descriptor.y_len, y_len);
        assert!(diff.bytes[..y_len].iter().all(|&b| b == 0));
        assert!(diff.bytes[y_len..].iter().all(|&b| b == 128));
        let amp = get_frame(&core, &session, 1, "amplified", Some(7)).unwrap();
        assert!(amp.bytes[..y_len].iter().all(|&b| b == 128));
        assert!(amp.bytes[y_len..].iter().all(|&b| b == 128));
    }

    #[test]
    fn amplified_mode_centers_at_128_scales_and_clamps() {
        let core = clip_core();
        let decoded = clip_frames_i420(&core, 1).remove(0);
        let y_len = 194 * 72;
        let file = write_i420_fixture(194, 72, &[100]);
        let session = session_for(&file, 194, 72, 0);
        for (amplify, factor) in [(None, 1), (Some(0), 1), (Some(1), 1), (Some(3), 3)] {
            let frame = get_frame(&core, &session, 0, "amplified", amplify).unwrap();
            let want: Vec<u8> = decoded[..y_len]
                .iter()
                .map(|&d| (128 + (d as i32 - 100) * factor).clamp(0, 255) as u8)
                .collect();
            assert_eq!(&frame.bytes[..y_len], &want[..], "amplify {amplify:?}");
            assert!(frame.bytes[y_len..].iter().all(|&b| b == 128));
        }
        // A huge factor saturates at both ends (the clip has pixels on both sides of 100).
        let frame = get_frame(&core, &session, 0, "amplified", Some(100)).unwrap();
        assert!(frame.bytes[..y_len].contains(&0));
        assert!(frame.bytes[..y_len].contains(&255));
        // "diff" is the absolute value, not centered.
        let diff = get_frame(&core, &session, 0, "diff", None).unwrap();
        let want: Vec<u8> = decoded[..y_len]
            .iter()
            .map(|&d| (d as i32 - 100).unsigned_abs() as u8)
            .collect();
        assert_eq!(&diff.bytes[..y_len], &want[..]);
    }

    #[test]
    fn diff_amplified_and_metrics_reject_a_reference_of_a_different_size() {
        let core = clip_core(); // 194x72
        let file = write_i420_fixture(320, 240, &[128]);
        let session = session_for(&file, 320, 240, 0);
        let want = "decoded frame is 194x72 but reference frame (after crop) is 320x240 -- \
                    load a matching-resolution reference or adjust crop";
        for mode in ["diff", "amplified"] {
            assert_eq!(
                get_frame(&core, &session, 0, mode, None).err().unwrap(),
                want
            );
        }
        assert_eq!(
            compute_frame_metrics(&core, &session, 0).err().unwrap(),
            want
        );
        // Same width, different height is a mismatch too (the check is an `||`).
        let tall = write_i420_fixture(194, 80, &[128]);
        let session = session_for(&tall, 194, 80, 0);
        let err = get_frame(&core, &session, 0, "diff", None).err().unwrap();
        assert!(
            err.contains("194x72 but reference frame (after crop) is 194x80"),
            "{err}"
        );
        // "decoded" and "reference" modes do not compare, so they still work.
        assert!(get_frame(&core, &session, 0, "decoded", None).is_ok());
        assert!(get_frame(&core, &session, 0, "reference", None).is_ok());
    }

    #[test]
    fn compute_all_metrics_rejects_a_reference_of_a_different_size() {
        let core = clip_core();
        let file = write_i420_fixture(320, 240, &[128, 128]);
        let session = session_for(&file, 320, 240, 0);
        let err = compute_all_metrics(&core, &session, &AtomicBool::new(false))
            .err()
            .unwrap();
        match err {
            FindFirstDiffError::Other(m) => assert!(
                m.starts_with(
                    "decoded frame 0 is 194x72 but reference frame (after crop) is 320x240"
                ),
                "{m}"
            ),
            FindFirstDiffError::Cancelled => panic!("not cancelled"),
        }
    }

    #[test]
    fn find_first_diff_rejects_a_reference_of_a_different_size() {
        let core = clip_core();
        let file = write_i420_fixture(320, 240, &[128; 10]);
        let session = session_for(&file, 320, 240, 0);
        let err = find_first_diff(&core, &session, &AtomicBool::new(false))
            .err()
            .unwrap();
        match err {
            FindFirstDiffError::Other(m) => assert!(
                m.starts_with(
                    "decoded frame 0 is 194x72 but reference frame (after crop) is 320x240"
                ),
                "{m}"
            ),
            FindFirstDiffError::Cancelled => panic!("not cancelled"),
        }
    }

    #[test]
    fn find_first_diff_not_found_checks_every_frame() {
        let core = clip_core();
        let frames = clip_frames_i420(&core, CLIP_FRAMES);
        let file = reference_file(&frames);
        let session = session_for(&file, 194, 72, 0);
        let result = find_first_diff(&core, &session, &AtomicBool::new(false)).unwrap();
        assert_eq!(result, (None, CLIP_FRAMES));
    }

    #[test]
    fn find_first_diff_reports_the_first_mismatched_frame_and_stops() {
        let core = clip_core();
        let mut frames = clip_frames_i420(&core, CLIP_FRAMES);
        for bad in [6, 8] {
            frames[bad][0] ^= 0x10; // first luma sample
        }
        let file = reference_file(&frames);
        let session = session_for(&file, 194, 72, 0);
        let result = find_first_diff(&core, &session, &AtomicBool::new(false)).unwrap();
        assert_eq!(result, (Some(6), 7));
        // A chroma-only difference is outside the Y-plane comparison.
        let mut frames = clip_frames_i420(&core, 3);
        frames[1][194 * 72] ^= 0x10;
        let file = reference_file(&frames);
        let session = session_for(&file, 194, 72, 0);
        let result = find_first_diff(&core, &session, &AtomicBool::new(false)).unwrap();
        assert_eq!(result, (None, 3));
    }

    #[test]
    fn find_first_diff_stops_without_error_when_the_reference_runs_out() {
        let core = clip_core();
        let frames = clip_frames_i420(&core, 4);
        let file = reference_file(&frames);
        let session = session_for(&file, 194, 72, 0);
        let result = find_first_diff(&core, &session, &AtomicBool::new(false)).unwrap();
        assert_eq!(result, (None, 4));
        // A positive offset shifts which reference frame each decoded frame meets: decoded 0
        // meets reference 1 (a different frame), so frame 0 mismatches immediately.
        let shifted = session_for(&file, 194, 72, 1);
        let result = find_first_diff(&core, &shifted, &AtomicBool::new(false)).unwrap();
        assert_eq!(result, (Some(0), 1));
        // A negative offset has no reference for decoded frame 0: it is skipped, and decoded 1
        // meets reference 0 (a different frame), so frame 1 is the first mismatch (#760).
        let negative = session_for(&file, 194, 72, -1);
        let result = find_first_diff(&core, &negative, &AtomicBool::new(false)).unwrap();
        assert_eq!(result, (Some(1), 1));
    }

    #[test]
    fn find_first_diff_without_an_open_stream_is_an_error_not_a_cancel() {
        let file = write_i420_fixture(194, 72, &[0]);
        let session = session_for(&file, 194, 72, 0);
        let err = find_first_diff(&Core::new(), &session, &AtomicBool::new(false))
            .err()
            .unwrap();
        assert!(
            matches!(&err, FindFirstDiffError::Other(m) if m == "stream A not open"),
            "{err:?}"
        );
    }

    #[test]
    fn find_first_diff_with_the_cancel_flag_already_set_is_cancelled_immediately() {
        let core = clip_core();
        let file = write_i420_fixture(194, 72, &[0]);
        let session = session_for(&file, 194, 72, 0);
        let err = find_first_diff(&core, &session, &AtomicBool::new(true))
            .err()
            .unwrap();
        assert!(matches!(err, FindFirstDiffError::Cancelled), "{err:?}");
        let err = compute_all_metrics(&core, &session, &AtomicBool::new(true))
            .err()
            .unwrap();
        assert!(matches!(err, FindFirstDiffError::Cancelled), "{err:?}");
    }

    #[test]
    fn cancelling_between_decoded_frames_stops_the_scan() {
        let core = clip_core();
        let flag = AtomicBool::new(false);
        let mut visited = Vec::new();
        let result = for_each_decoded_frame(&core, &flag, |index, _| {
            visited.push(index);
            if index == 2 {
                flag.store(true, Ordering::SeqCst);
            }
            false
        });
        assert!(
            matches!(result, Err(FindFirstDiffError::Cancelled)),
            "{result:?}"
        );
        assert_eq!(visited, vec![0, 1, 2], "no frame is visited after the flag");
    }

    #[test]
    fn cancelling_on_the_last_frame_is_still_reported_as_cancelled() {
        let core = clip_core();
        let flag = AtomicBool::new(false);
        let mut count = 0usize;
        let result = for_each_decoded_frame(&core, &flag, |index, _| {
            count = index + 1;
            if index == CLIP_FRAMES - 1 {
                flag.store(true, Ordering::SeqCst); // set after the final frame was produced
            }
            false
        });
        assert_eq!(count, CLIP_FRAMES);
        assert!(
            matches!(result, Err(FindFirstDiffError::Cancelled)),
            "{result:?}"
        );
    }

    #[test]
    fn visit_returning_true_ends_the_scan_without_visiting_more_frames() {
        let core = clip_core();
        let mut visited = 0usize;
        for_each_decoded_frame(&core, &AtomicBool::new(false), |index, _| {
            visited += 1;
            index == 3
        })
        .unwrap();
        assert_eq!(visited, 4);
    }

    #[test]
    fn same_width_different_height_is_rejected_by_every_metrics_path() {
        // The size checks are `width != || height !=`: only a height difference reaches the
        // second operand.
        let core = clip_core(); // 194x72
        let tall = write_i420_fixture(194, 80, &[128, 128]);
        let session = session_for(&tall, 194, 80, 0);
        let err = compute_frame_metrics(&core, &session, 0).err().unwrap();
        assert!(
            err.contains("194x72 but reference frame (after crop) is 194x80"),
            "{err}"
        );
        let flag = AtomicBool::new(false);
        for err in [
            find_first_diff(&core, &session, &flag).err().unwrap(),
            compute_all_metrics(&core, &session, &flag).err().unwrap(),
        ] {
            match err {
                FindFirstDiffError::Other(m) => assert!(
                    m.starts_with(
                        "decoded frame 0 is 194x72 but reference frame (after crop) is 194x80"
                    ),
                    "{m}"
                ),
                FindFirstDiffError::Cancelled => panic!("not cancelled"),
            }
        }
    }

    /// The first three frames of the fixture with frames 0 and 1 in one IVF packet: the decoder
    /// returns both from that one packet.
    fn core_with_two_frames_in_the_first_packet() -> Core {
        use crate::test_support::{ivf_of_chunks, open_fixture_bytes, AV1_IVF_FIXTURE};
        let (_hdr, frames) = bitvue_av1_codec::ivf::parse_ivf_frames(AV1_IVF_FIXTURE).unwrap();
        let first = [frames[0].data.as_slice(), frames[1].data.as_slice()].concat();
        let core = Core::new();
        open_fixture_bytes(&core, "A", &ivf_of_chunks(&[&first, &frames[2].data]));
        core
    }

    #[test]
    fn a_packet_holding_two_frames_visits_both() {
        let core = core_with_two_frames_in_the_first_packet();
        let mut visited = Vec::new();
        for_each_decoded_frame(&core, &AtomicBool::new(false), |index, _| {
            visited.push(index);
            false
        })
        .unwrap();
        assert_eq!(visited, vec![0, 1, 2]);
    }

    #[test]
    fn cancelling_on_the_first_of_two_frames_in_one_packet_stops_before_the_second() {
        let core = core_with_two_frames_in_the_first_packet();
        let flag = AtomicBool::new(false);
        let mut visited = Vec::new();
        let result = for_each_decoded_frame(&core, &flag, |index, _| {
            visited.push(index);
            flag.store(true, Ordering::SeqCst);
            false
        });
        assert!(
            matches!(result, Err(FindFirstDiffError::Cancelled)),
            "{result:?}"
        );
        assert_eq!(
            visited,
            vec![0],
            "the second frame of the packet is not visited"
        );
    }

    #[test]
    fn a_packet_the_decoder_rejects_is_an_error_not_the_end_of_the_stream() {
        let core = Core::new();
        crate::test_support::open_fixture_bytes(
            &core,
            "A",
            &crate::test_support::stream_with_an_undecodable_frame(),
        );
        let mut visited = Vec::new();
        let result = for_each_decoded_frame(&core, &AtomicBool::new(false), |index, _| {
            visited.push(index);
            false
        });
        match result {
            Err(FindFirstDiffError::Other(m)) => assert!(m.starts_with("decode send:"), "{m}"),
            other => panic!("expected a decode error, got {other:?}"),
        }
        assert_eq!(
            visited,
            vec![0],
            "the frame before the rejected packet was visited"
        );
    }

    /// #822 through the scan: frame 0 of a first packet that also holds a broken frame is
    /// visited (and compared) before the decode error, which every caller then reports with
    /// its cause -- not "no difference" / frame 0's metrics alone, though the reference
    /// matches frame 0 and has a frame 1. A mismatch in frame 0 is still found first: the
    /// error behind it is never read. `get_frame`'s decoded mode reports it for index 1.
    #[test]
    fn a_decode_error_after_a_picture_of_the_same_packet_is_reported_by_every_scan() {
        use crate::test_support::{
            stream_with_a_broken_second_frame_in_the_first_packet, AV1_IVF_FIXTURE,
            BROKEN_FRAME_ERROR,
        };
        let frame0 = decode_bridge::get_decoded_frame_yuv(AV1_IVF_FIXTURE, 0).unwrap();
        let (w, h) = (frame0.descriptor.width, frame0.descriptor.height);
        let matching = reference_file(&[frame0.bytes.clone(), frame0.bytes.clone()]);
        let mut changed = frame0.bytes.clone();
        changed[0] ^= 0xFF;
        let differing = reference_file(&[changed, frame0.bytes]);
        let td: &[u8] = &[0x12, 0x00];
        for rest in [&[][..], &[td][..]] {
            let core = Core::new();
            let stream = stream_with_a_broken_second_frame_in_the_first_packet(rest);
            crate::test_support::open_fixture_bytes(&core, "A", &stream);
            let mut visited = Vec::new();
            let result = for_each_decoded_frame(&core, &AtomicBool::new(false), |index, _| {
                visited.push(index);
                false
            });
            match result {
                Err(FindFirstDiffError::Other(m)) => assert_eq!(m, BROKEN_FRAME_ERROR),
                other => panic!("expected a decode error, got {other:?}"),
            }
            assert_eq!(visited, [0], "{} trailing packet(s)", rest.len());

            let session = session_for(&matching, w, h, 0);
            let flag = AtomicBool::new(false);
            for err in [
                find_first_diff(&core, &session, &flag).err().unwrap(),
                compute_all_metrics(&core, &session, &flag).err().unwrap(),
            ] {
                assert!(
                    matches!(&err, FindFirstDiffError::Other(m) if m == BROKEN_FRAME_ERROR),
                    "{err:?}"
                );
            }
            let session = session_for(&differing, w, h, 0);
            assert_eq!(
                find_first_diff(&core, &session, &flag).unwrap(),
                (Some(0), 1)
            );
            if !rest.is_empty() {
                assert_eq!(
                    get_frame(&core, &session, 1, "decoded", None)
                        .err()
                        .unwrap(),
                    BROKEN_FRAME_ERROR
                );
            }
        }
    }

    #[test]
    fn a_stream_that_is_not_ivf_is_a_parse_error() {
        let core = Core::new();
        crate::test_support::open_fixture_bytes(&core, "A", b"definitely not an IVF file");
        let result = for_each_decoded_frame(&core, &AtomicBool::new(false), |_, _| {
            panic!("nothing can be decoded")
        });
        match result {
            Err(FindFirstDiffError::Other(m)) => assert!(m.starts_with("IVF parse error:"), "{m}"),
            other => panic!("expected an IVF parse error, got {other:?}"),
        }
    }

    #[test]
    fn a_crop_that_fits_the_reference_but_not_the_decoded_frame_is_an_error_in_every_path() {
        let core = clip_core(); // 194x72
        let file = write_i420_fixture(320, 240, &[128, 128]);
        let mut session = session_for(&file, 320, 240, 0);
        session.crop = crate::debug_yuv::Crop {
            left: 0,
            right: 0,
            top: 100,
            bottom: 0,
        };
        session.crop.check(320, 240, session.format).unwrap(); // the reference keeps 140 rows
        let want = "crop L0 R0 T100 B0 leaves nothing of a 194x72 plane";
        for mode in ["diff", "amplified"] {
            assert_eq!(
                get_frame(&core, &session, 0, mode, None).err().unwrap(),
                want
            );
        }
        assert_eq!(
            compute_frame_metrics(&core, &session, 0).err().unwrap(),
            want
        );
        let flag = AtomicBool::new(false);
        for err in [
            find_first_diff(&core, &session, &flag).err().unwrap(),
            compute_all_metrics(&core, &session, &flag).err().unwrap(),
        ] {
            assert!(
                matches!(&err, FindFirstDiffError::Other(m) if m == want),
                "{err:?}"
            );
        }
    }

    #[test]
    fn a_reference_frame_that_can_no_longer_be_read_is_an_error_not_the_end_of_the_reference() {
        let core = clip_core();
        let frames = clip_frames_i420(&core, 4);
        let file = reference_file(&frames);
        let session = session_for(&file, 194, 72, 0); // 4 frames at load time
                                                      // The file is rewritten shorter while loaded: frame 1 is gone.
        file.as_file().set_len(frames[0].len() as u64).unwrap();
        let flag = AtomicBool::new(false);
        for err in [
            find_first_diff(&core, &session, &flag).err().unwrap(),
            compute_all_metrics(&core, &session, &flag).err().unwrap(),
        ] {
            assert!(
                matches!(&err, FindFirstDiffError::Other(m) if m.starts_with("read reference frame 1:")),
                "{err:?}"
            );
        }
    }

    // ---- #572: metric arithmetic against an independent oracle, offsets, crops, batch vs single ----

    /// Independent PSNR: SSE over the plane on the common (higher) bit depth, `MAX = 2^bd - 1`,
    /// 100 dB for identical planes (the wire sentinel).
    fn oracle_psnr(a: &[u16], b: &[u16], bd: u8) -> f64 {
        let max = f64::from((1u32 << bd) - 1);
        let sse: u64 = a
            .iter()
            .zip(b)
            .map(|(&x, &y)| {
                let d = i64::from(x) - i64::from(y);
                (d * d) as u64
            })
            .sum();
        if sse == 0 {
            100.0
        } else {
            10.0 * (max * max / (sse as f64 / a.len() as f64)).log10()
        }
    }

    fn planes16(w: u32, h: u32, bd: u8, y: Vec<u16>, u: Vec<u16>, v: Vec<u16>) -> Planes16 {
        Planes16 {
            width: w,
            height: h,
            chroma_width: w.div_ceil(2),
            chroma_height: h.div_ceil(2),
            bit_depth: bd,
            y,
            u,
            v,
        }
    }

    /// Each plane's PSNR comes from that plane alone, the average weighs luma 6:1:1, an
    /// identical plane is the 100 dB sentinel, and SSIM is luma's (a chroma-only difference
    /// leaves it at 1).
    #[test]
    fn metrics_keep_each_plane_apart_and_weigh_luma_six_to_one() {
        let (w, h) = (8u32, 8u32);
        let c = 16usize;
        let reference = planes16(w, h, 8, vec![100; 64], vec![50; c], vec![60; c]);
        let decoded = planes16(w, h, 8, vec![110; 64], vec![52; c], vec![60; c]);
        let m = metrics_for_planes(7, reference, decoded).unwrap();
        let want_y = 10.0 * (255.0f64 * 255.0 / 100.0).log10();
        let want_u = 10.0 * (255.0f64 * 255.0 / 4.0).log10();
        assert!((m.psnr_y - want_y).abs() < 1e-9, "{}", m.psnr_y);
        assert!((m.psnr_u - want_u).abs() < 1e-9, "{}", m.psnr_u);
        assert_eq!(m.psnr_v, 100.0);
        let want_avg = (6.0 * want_y + want_u + 100.0) / 8.0;
        assert!((m.psnr_avg - want_avg).abs() < 1e-9, "{}", m.psnr_avg);
        assert_eq!(m.frame_index, 7);
        assert_eq!(m.max_diff_y, 10);
        assert!(m.has_mismatch);
        assert!(m.ssim_y < 1.0, "{}", m.ssim_y);

        // Luma identical, chroma different: SSIM stays luma's.
        let reference = planes16(w, h, 8, vec![100; 64], vec![50; c], vec![60; c]);
        let decoded = planes16(w, h, 8, vec![100; 64], vec![90; c], vec![10; c]);
        let m = metrics_for_planes(0, reference, decoded).unwrap();
        assert_eq!((m.psnr_y, m.ssim_y, m.max_diff_y), (100.0, 1.0, 0));
        assert!(m.psnr_u < 100.0 && m.psnr_v < 100.0);
        assert!(m.psnr_u != m.psnr_v, "U and V are measured separately");
    }

    /// The smallest luma difference -- one code in one sample -- is a mismatch.
    #[test]
    fn a_one_code_luma_difference_is_a_mismatch() {
        for bd in [8u8, 10] {
            let mut y = vec![100u16; 64];
            let reference = planes16(8, 8, bd, y.clone(), vec![50; 16], vec![50; 16]);
            y[63] = 101;
            let decoded = planes16(8, 8, bd, y, vec![50; 16], vec![50; 16]);
            let m = metrics_for_planes(0, reference, decoded).unwrap();
            assert_eq!((m.max_diff_y, m.has_mismatch), (1, true), "{bd}-bit");
            assert!(m.psnr_y < 100.0);
        }
    }

    /// A plane past the metrics library's size limit is an error carrying its message, not a
    /// number.
    #[test]
    fn metrics_past_the_size_limit_are_an_error() {
        let w = 15361u32;
        let c = w.div_ceil(2) as usize;
        let make = || planes16(w, 1, 8, vec![0; w as usize], vec![0; c], vec![0; c]);
        let err = metrics_for_planes(0, make(), make()).err().unwrap();
        assert_eq!(
            err,
            "Invalid data: Dimensions exceed maximum: 15361x1 (max 15360x15360)"
        );
    }

    /// Raw samples for two same-size frames of (possibly different) bit depths:
    /// `(w, h, depth_a, depth_b, [ya, ua, va, yb, ub, vb])`.
    #[allow(clippy::type_complexity)]
    fn arb_pair() -> impl proptest::strategy::Strategy<Value = (u32, u32, u8, u8, Vec<Vec<u16>>)> {
        use proptest::prelude::*;
        let depths =
            proptest::sample::select(vec![(8u8, 8u8), (8, 10), (10, 8), (10, 10), (12, 8)]);
        (1u32..20, 1u32..20, depths).prop_flat_map(|(w, h, (da, db))| {
            let n = (w * h) as usize;
            let cn = (w.div_ceil(2) * h.div_ceil(2)) as usize;
            let plane = |bd: u8, len: usize| proptest::collection::vec(0..=(1u16 << bd) - 1, len);
            (
                Just(w),
                Just(h),
                Just(da),
                Just(db),
                (
                    plane(da, n),
                    plane(da, cn),
                    plane(da, cn),
                    plane(db, n),
                    plane(db, cn),
                    plane(db, cn),
                )
                    .prop_map(|(a, b, c, d, e, f)| vec![a, b, c, d, e, f]),
            )
        })
    }

    proptest::proptest! {
        #![proptest_config(proptest::prelude::ProptestConfig::with_cases(128))]

        /// Against the oracle on the common bit depth, and symmetric: swapping reference and
        /// decoded gives the same PSNR, max difference and (to rounding) SSIM.
        #[test]
        fn metrics_match_the_oracle_and_are_symmetric((w, h, da, db, p) in arb_pair()) {
            use proptest::prelude::*;
            let a = || planes16(w, h, da, p[0].clone(), p[1].clone(), p[2].clone());
            let b = || planes16(w, h, db, p[3].clone(), p[4].clone(), p[5].clone());
            let bd = da.max(db);
            let (sa, sb) = (a().scaled_to(bd), b().scaled_to(bd));
            let m = metrics_for_planes(0, a(), b()).unwrap();
            let want_y = oracle_psnr(&sa.y, &sb.y, bd);
            let want_u = oracle_psnr(&sa.u, &sb.u, bd);
            let want_v = oracle_psnr(&sa.v, &sb.v, bd);
            prop_assert!((m.psnr_y - want_y).abs() < 1e-9, "{} vs {}", m.psnr_y, want_y);
            prop_assert!((m.psnr_u - want_u).abs() < 1e-9);
            prop_assert!((m.psnr_v - want_v).abs() < 1e-9);
            let max_diff = sa.y.iter().zip(&sb.y).map(|(x, y)| x.abs_diff(*y)).max().unwrap();
            prop_assert_eq!(m.max_diff_y, max_diff);
            prop_assert_eq!(m.has_mismatch, max_diff > 0);
            let swapped = metrics_for_planes(0, b(), a()).unwrap();
            prop_assert_eq!(swapped.psnr_y, m.psnr_y);
            prop_assert_eq!(swapped.psnr_avg, m.psnr_avg);
            prop_assert_eq!(swapped.max_diff_y, m.max_diff_y);
            prop_assert!((swapped.ssim_y - m.ssim_y).abs() < 1e-12);
        }
    }

    /// Display frame `i` meets reference frame `i + offset`, for a negative and a positive
    /// offset: a reference file shifted by one frame either way lines up again, in every
    /// single-frame path.
    #[test]
    fn the_offset_pairs_display_frame_i_with_reference_frame_i_plus_offset() {
        let core = clip_core();
        let frames = clip_frames_i420(&core, 4);
        let y_len = 194 * 72;
        // The reference starts one frame late (no frame 0): offset -1.
        let late = reference_file(&frames[1..]);
        // The reference has one extra frame in front: offset +1.
        let mut early_frames = vec![vec![7u8; frames[0].len()]];
        early_frames.extend_from_slice(&frames[..3]);
        let early = reference_file(&early_frames);
        // Display frames 1..4 meet late[0..3]; display frames 0..3 meet early[1..4].
        for (file, offset, shown) in [(&late, -1i64, 1..4usize), (&early, 1, 0..3)] {
            let session = session_for(file, 194, 72, offset);
            for i in shown {
                let reference = get_frame(&core, &session, i, "reference", None).unwrap();
                assert_eq!(reference.bytes, frames[i], "offset {offset} frame {i}");
                let diff = get_frame(&core, &session, i, "diff", None).unwrap();
                assert!(
                    diff.bytes[..y_len].iter().all(|&b| b == 0),
                    "offset {offset} frame {i}"
                );
                let m = compute_frame_metrics(&core, &session, i).unwrap();
                assert_eq!((m.frame_index, m.max_diff_y, m.has_mismatch), (i, 0, false));
                assert_eq!(
                    (m.psnr_y, m.psnr_u, m.psnr_v, m.psnr_avg),
                    (100.0, 100.0, 100.0, 100.0)
                );
            }
        }
        // The frames just outside each pairing: -1 has nothing before the file, +1 runs off
        // its end.
        let session = session_for(&late, 194, 72, -1);
        assert_eq!(
            get_frame(&core, &session, 0, "reference", None)
                .err()
                .unwrap(),
            "frame 0 + offset -1 is negative -- no reference frame there"
        );
        let session = session_for(&early, 194, 72, 1);
        assert_eq!(
            get_frame(&core, &session, 3, "diff", None).err().unwrap(),
            "reference frame 4 out of range (file has 4 frames)"
        );
    }

    /// Cropping commutes with diffing: the diff of the cropped frames is the crop of the full
    /// diff, and its descriptor describes the cropped luma with neutral half-size chroma.
    #[test]
    fn a_cropped_diff_is_the_crop_of_the_full_diff() {
        let core = clip_core();
        let file = write_i420_fixture(194, 72, &[100]);
        let full = session_for(&file, 194, 72, 0);
        let full_diff = get_frame(&core, &full, 0, "diff", None).unwrap();
        let mut cropped = session_for(&file, 194, 72, 0);
        cropped.crop = crate::debug_yuv::Crop {
            left: 2,
            right: 3,
            top: 4,
            bottom: 1,
        };
        cropped.crop.check(194, 72, cropped.format).unwrap();
        let (cw, ch): (u32, u32) = (194 - 5, 72 - 5); // 189x67
        let diff = get_frame(&core, &cropped, 0, "diff", None).unwrap();
        let d = &diff.descriptor;
        let (ccw, cch) = (cw.div_ceil(2), ch.div_ceil(2));
        assert_eq!(
            (d.width, d.height, d.bit_depth, d.chroma_subsampling),
            (cw, ch, 8, "420")
        );
        assert_eq!(
            (d.y_stride, d.u_stride, d.v_stride),
            (cw as usize, ccw as usize, ccw as usize)
        );
        let (y_len, c_len) = ((cw * ch) as usize, (ccw * cch) as usize);
        assert_eq!((d.y_len, d.u_len, d.v_len), (y_len, c_len, c_len));
        assert_eq!(diff.bytes.len(), y_len + 2 * c_len);
        let want: Vec<u8> = (4..4 + ch as usize)
            .flat_map(|row| {
                let start = row * 194 + 2;
                full_diff.bytes[start..start + cw as usize].to_vec()
            })
            .collect();
        assert_eq!(&diff.bytes[..y_len], &want[..]);
        assert!(diff.bytes[y_len..].iter().all(|&b| b == 128));
    }

    /// In the compare modes the decode comes first: a display index past the end of stream A
    /// is the decoder's out-of-range error even when the reference is also too short, and the
    /// last frame is still served.
    #[test]
    fn a_display_index_past_stream_a_is_the_decoders_error() {
        let core = clip_core();
        let frames = clip_frames_i420(&core, CLIP_FRAMES);
        let file = reference_file(&frames[..2]);
        let session = session_for(&file, 194, 72, 0);
        let want =
            format!("frame_index {CLIP_FRAMES} out of range (stream has {CLIP_FRAMES} frames)");
        for mode in ["decoded", "diff", "amplified"] {
            assert_eq!(
                get_frame(&core, &session, CLIP_FRAMES, mode, None)
                    .err()
                    .unwrap(),
                want,
                "{mode}"
            );
        }
        assert_eq!(
            compute_frame_metrics(&core, &session, CLIP_FRAMES)
                .err()
                .unwrap(),
            want
        );
        let last = get_frame(&core, &session, CLIP_FRAMES - 1, "decoded", None).unwrap();
        assert_eq!(last.bytes, frames[CLIP_FRAMES - 1]);
    }

    /// Packets the real decoder was handed on this thread while `run` ran.
    fn packets_sent<T>(run: impl FnOnce() -> T) -> (T, usize) {
        let before = crate::decode_feed::packets_sent_on_this_thread();
        let out = run();
        (
            out,
            crate::decode_feed::packets_sent_on_this_thread() - before,
        )
    }

    fn from_scratch(stream: &[u8], index: usize) -> Vec<u8> {
        crate::decode_bridge::get_decoded_frame_yuv(stream, index)
            .unwrap()
            .bytes
    }

    /// #832: single-frame requests continue the session's stream-A decoder. Stepping forward
    /// through the clip (hidden frames and `show_existing_frame` packets included) hands the
    /// decoder each packet once, every frame equal to the from-scratch decode; asking for the
    /// same frame again decodes nothing; a step back restarts from the stream start, still exact;
    /// a clone of the session (what `set_debug_yuv_offset`/`_crop` leave) shares the position.
    #[test]
    fn single_frame_requests_continue_one_decoder() {
        let core = clip_core();
        let probe = write_i420_fixture(194, 72, &[0]);
        let session = session_for(&probe, 194, 72, 0);
        let decoded = |s: &Session, i: usize| get_frame(&core, s, i, "decoded", None).unwrap();
        let (frames, sent) = packets_sent(|| {
            (0..CLIP_FRAMES)
                .map(|i| decoded(&session, i).bytes)
                .collect::<Vec<_>>()
        });
        assert_eq!(sent, CLIP_FRAMES);
        for (i, frame) in frames.iter().enumerate() {
            assert_eq!(*frame, from_scratch(CLIP_194X72, i), "frame {i}");
        }
        let (again, sent) = packets_sent(|| decoded(&session, CLIP_FRAMES - 1));
        assert_eq!((again.bytes, sent), (frames[CLIP_FRAMES - 1].clone(), 0));
        let (back, sent) = packets_sent(|| decoded(&session, 2));
        assert_eq!((back.bytes, sent), (frames[2].clone(), 3));
        let clone = session.clone();
        let (next, sent) = packets_sent(|| decoded(&clone, 3));
        assert_eq!((next.bytes, sent), (frames[3].clone(), 1));
        // The metrics path shares the same decoder.
        let (failed, sent) = packets_sent(|| compute_frame_metrics(&core, &session, 4).is_err());
        assert!(failed, "the probe reference has no frame 4");
        assert_eq!(sent, 1);
    }

    /// Stream A reopened with other bytes is decoded afresh: the next frame is the new stream's
    /// (its own size), not a continuation of the old decoder.
    #[test]
    fn a_reopened_stream_a_restarts_the_decoder() {
        let core = clip_core();
        let probe = write_i420_fixture(194, 72, &[0]);
        let session = session_for(&probe, 194, 72, 0);
        get_frame(&core, &session, 5, "decoded", None).unwrap();
        crate::test_support::open_fixture_bytes(&core, "A", crate::test_support::AV1_IVF_FIXTURE);
        let (frame, sent) =
            packets_sent(|| get_frame(&core, &session, 6, "decoded", None).unwrap());
        assert_eq!(
            (frame.descriptor.width, frame.descriptor.height),
            (320, 240)
        );
        assert_eq!(
            frame.bytes,
            from_scratch(crate::test_support::AV1_IVF_FIXTURE, 6)
        );
        assert_eq!(sent, 7);
    }

    /// Error injection: after a frame fails to decode, asking again restarts and reports the same
    /// error (not "decoder produced only N frame(s)"), and the frame before it still decodes.
    #[test]
    fn a_decode_failure_is_reported_again_and_earlier_frames_still_decode() {
        let core = Core::new();
        let stream = crate::test_support::stream_with_an_undecodable_frame();
        crate::test_support::open_fixture_bytes(&core, "A", &stream);
        let probe = write_i420_fixture(320, 240, &[0]);
        let session = session_for(&probe, 320, 240, 0);
        let error = "decode send: Decode failed: Invalid argument";
        for _ in 0..2 {
            assert_eq!(
                get_frame(&core, &session, 1, "decoded", None)
                    .err()
                    .unwrap(),
                error
            );
        }
        assert_eq!(
            get_frame(&core, &session, 0, "decoded", None)
                .unwrap()
                .bytes,
            from_scratch(&stream, 0)
        );
    }

    /// The whole-stream pass gives, frame by frame, exactly what the single-frame path gives,
    /// and stops where the reference runs out (a positive offset runs out sooner).
    #[test]
    fn all_metrics_equal_the_single_frame_metrics_and_stop_with_the_reference() {
        let core = clip_core();
        let mut frames = clip_frames_i420(&core, 5);
        frames[2][100] ^= 0x10;
        frames[3][194 * 72 + 5] ^= 0x01; // chroma only
        let file = reference_file(&frames);
        let flag = AtomicBool::new(false);
        for (offset, count) in [(0i64, 5usize), (1, 4), (4, 1)] {
            let session = session_for(&file, 194, 72, offset);
            let all = compute_all_metrics(&core, &session, &flag).unwrap();
            assert_eq!(all.len(), count, "offset {offset}");
            for (i, m) in all.iter().enumerate() {
                let single = compute_frame_metrics(&core, &session, i).unwrap();
                assert_eq!(m.frame_index, i);
                assert_eq!(
                    (
                        m.psnr_y,
                        m.psnr_u,
                        m.psnr_v,
                        m.psnr_avg,
                        m.ssim_y,
                        m.max_diff_y,
                        m.has_mismatch
                    ),
                    (
                        single.psnr_y,
                        single.psnr_u,
                        single.psnr_v,
                        single.psnr_avg,
                        single.ssim_y,
                        single.max_diff_y,
                        single.has_mismatch
                    ),
                    "offset {offset} frame {i}"
                );
            }
        }
        let session = session_for(&file, 194, 72, 0);
        let all = compute_all_metrics(&core, &session, &flag).unwrap();
        let flags: Vec<(u16, bool)> = all.iter().map(|m| (m.max_diff_y, m.has_mismatch)).collect();
        let d = (frames[2][100] ^ 0x10).abs_diff(frames[2][100]);
        assert_eq!(
            flags,
            vec![
                (0, false),
                (0, false),
                (u16::from(d), true),
                (0, false),
                (0, false)
            ]
        );
        assert!(all[3].psnr_u < 100.0 && all[3].psnr_y == 100.0);
        assert_eq!(all[0].psnr_avg, 100.0);
    }

    // ---- #760 / #761 / #768: offsets and amplify at the edges of their integer types ----

    fn three_frame_session(offset: i64) -> (tempfile::NamedTempFile, Session) {
        let file = write_i420_fixture(4, 4, &[10, 20, 30]);
        let mut session = session_for(&file, 4, 4, 0);
        session.picture_offset = offset;
        (file, session)
    }

    /// Unsigned-only model of `frame_index + offset` against a 3-frame file: no cast and no
    /// signed add, so it cannot share the i128 code's mistakes.
    fn slot_model(frame_index: usize, offset: i64, frame_count: usize) -> ReferenceSlot {
        let magnitude = offset.unsigned_abs();
        let index = if offset >= 0 {
            match (frame_index as u64).checked_add(magnitude) {
                Some(i) => i,
                None => return ReferenceSlot::PastEnd(frame_index as i128 + i128::from(magnitude)),
            }
        } else {
            match (frame_index as u64).checked_sub(magnitude) {
                Some(i) => i,
                None => return ReferenceSlot::BeforeStart,
            }
        };
        if index < frame_count as u64 {
            ReferenceSlot::At(index as usize)
        } else {
            ReferenceSlot::PastEnd(i128::from(index))
        }
    }

    /// Every boundary of the `usize + i64` sum, including the ones the old i64 arithmetic wrapped
    /// (an index above `i64::MAX` read as negative) or overflowed (#761).
    #[test]
    fn the_reference_slot_is_exact_at_every_integer_boundary() {
        use ReferenceSlot::{At, BeforeStart, PastEnd};
        let half = 1usize << 63; // i64::MAX + 1: the first index `as i64` turns negative
        let max = i128::from(u64::MAX);
        for (frame, offset, want) in [
            (0, 0, At(0)),
            (0, 1, At(1)),
            (0, -1, BeforeStart),
            (1, -1, At(0)),
            (2, 0, At(2)),
            (3, -1, At(2)),
            (3, 0, PastEnd(3)),
            (0, 3, PastEnd(3)),
            (0, 2, At(2)),
            (0, i64::MIN, BeforeStart),
            (0, i64::MAX, PastEnd(i64::MAX.into())),
            (1, i64::MAX, PastEnd(1 << 63)),
            (usize::MAX, 0, PastEnd(max)),
            (usize::MAX, 1, PastEnd(max + 1)),
            (usize::MAX, -1, PastEnd(max - 1)),
            (usize::MAX, i64::MAX, PastEnd(max + i128::from(i64::MAX))),
            (usize::MAX, i64::MIN, PastEnd(i64::MAX.into())),
            (half, i64::MIN, At(0)),
            (half + 2, i64::MIN, At(2)),
            (half + 3, i64::MIN, PastEnd(3)),
            (half - 1, i64::MIN, BeforeStart),
        ] {
            let (_file, session) = three_frame_session(offset);
            assert_eq!(
                reference_slot(&session, frame),
                want,
                "frame {frame} offset {offset}"
            );
            assert_eq!(
                slot_model(frame, offset, 3),
                want,
                "model: {frame} {offset}"
            );
        }
    }

    proptest::proptest! {
        /// Any `usize` index and `i64` offset land where the unsigned model puts them, and moving
        /// one from the index to the offset changes nothing.
        #[test]
        fn the_reference_slot_matches_the_unsigned_model(
            frame in proptest::prop_oneof![
                0usize..8,
                (usize::MAX - 8)..=usize::MAX,
                ((1usize << 63) - 8)..((1usize << 63) + 8),
                proptest::prelude::any::<usize>(),
            ],
            offset in proptest::prop_oneof![
                -8i64..8,
                (i64::MAX - 8)..=i64::MAX,
                i64::MIN..(i64::MIN + 8),
                proptest::prelude::any::<i64>(),
            ],
        ) {
            let (_file, session) = three_frame_session(offset);
            let slot = reference_slot(&session, frame);
            proptest::prop_assert_eq!(slot, slot_model(frame, offset, 3));
            if frame < usize::MAX && offset > i64::MIN {
                let (_f, shifted) = three_frame_session(offset - 1);
                proptest::prop_assert_eq!(reference_slot(&shifted, frame + 1), slot);
            }
        }
    }

    /// The wire's `frame_index` is a `usize`: one above `i64::MAX` is an out-of-range reference
    /// frame, not reference frame 0 (offset 1 wrapped to it) and not "negative" (#761).
    #[test]
    fn a_huge_display_index_is_out_of_range_not_wrapped() {
        let (_file, session) = three_frame_session(1);
        let core = Core::new();
        assert_eq!(
            get_frame(&core, &session, usize::MAX, "reference", None)
                .err()
                .unwrap(),
            "reference frame 18446744073709551616 out of range (file has 3 frames)"
        );
        let (_file, session) = three_frame_session(0);
        assert_eq!(
            get_frame(&core, &session, usize::MAX, "reference", None)
                .err()
                .unwrap(),
            "reference frame 18446744073709551615 out of range (file has 3 frames)"
        );
        // An index above i64::MAX with a negative offset can land inside the file.
        let (_file, session) = three_frame_session(i64::MIN);
        for (frame, want) in [(1usize << 63, 10u8), ((1 << 63) + 2, 30)] {
            let got = get_frame(&core, &session, frame, "reference", None).unwrap();
            assert!(got.bytes[..16].iter().all(|&b| b == want), "frame {frame}");
        }
        assert_eq!(
            get_frame(&core, &session, (1 << 63) - 1, "reference", None)
                .err()
                .unwrap(),
            "frame 9223372036854775807 + offset -9223372036854775808 is negative -- no reference \
             frame there"
        );
    }

    /// `set_debug_yuv_offset` stores any i64: the extreme offsets are errors in every
    /// single-frame path, not an overflow panic (#761).
    #[test]
    fn extreme_offsets_are_errors_in_every_single_frame_path() {
        let core = clip_core();
        let frames = clip_frames_i420(&core, 2);
        let file = reference_file(&frames);
        let past = session_for(&file, 194, 72, i64::MAX);
        let want = "reference frame 9223372036854775808 out of range (file has 2 frames)";
        for mode in ["reference", "diff", "amplified"] {
            assert_eq!(get_frame(&core, &past, 1, mode, None).err().unwrap(), want);
        }
        assert_eq!(compute_frame_metrics(&core, &past, 1).err().unwrap(), want);
        // "decoded" does not read the reference at all.
        assert_eq!(
            get_frame(&core, &past, 1, "decoded", None).unwrap().bytes,
            frames[1]
        );
        let before = session_for(&file, 194, 72, i64::MIN);
        let want = "frame 1 + offset -9223372036854775808 is negative -- no reference frame there";
        assert_eq!(
            get_frame(&core, &before, 1, "diff", None).err().unwrap(),
            want
        );
        assert_eq!(
            compute_frame_metrics(&core, &before, 1).err().unwrap(),
            want
        );
        // The whole-stream scans compare nothing at either extreme, and finish.
        let flag = AtomicBool::new(false);
        for session in [&past, &before] {
            assert_eq!(find_first_diff(&core, session, &flag).unwrap(), (None, 0));
            assert!(compute_all_metrics(&core, session, &flag)
                .unwrap()
                .is_empty());
        }
    }

    /// Whole-stream scans against a reference that starts `-offset` frames into stream A: the
    /// frames before it are skipped and the rest are compared (#760). Every offset from "nothing
    /// pairs" on one side to "nothing pairs" on the other, against a model computed from the
    /// decoded and reference bytes directly.
    #[test]
    fn whole_stream_scans_skip_frames_before_the_reference_and_stop_at_its_end() {
        let core = clip_core();
        let frames = clip_frames_i420(&core, CLIP_FRAMES);
        let file = reference_file(&frames);
        let y_len = 194 * 72;
        let flag = AtomicBool::new(false);
        let n = CLIP_FRAMES as i64;
        for offset in -(n + 1)..=(n + 1) {
            let session = session_for(&file, 194, 72, offset);
            let paired: Vec<(usize, usize)> = (0..CLIP_FRAMES)
                .filter_map(|i| {
                    let r = i as i64 + offset;
                    (0..n).contains(&r).then_some((i, r as usize))
                })
                .collect();
            let differs = |&(i, r): &(usize, usize)| frames[i][..y_len] != frames[r][..y_len];
            let want_first = paired.iter().position(differs);
            let want = match want_first {
                Some(k) => (Some(paired[k].0), k + 1),
                None => (None, paired.len()),
            };
            assert_eq!(
                find_first_diff(&core, &session, &flag).unwrap(),
                want,
                "offset {offset}"
            );
            let all = compute_all_metrics(&core, &session, &flag).unwrap();
            let got: Vec<(usize, bool)> = all
                .iter()
                .map(|m| (m.frame_index, m.has_mismatch))
                .collect();
            let want: Vec<(usize, bool)> = paired.iter().map(|p| (p.0, differs(p))).collect();
            assert_eq!(got, want, "offset {offset}");
        }
    }

    /// A reference missing stream A's first frames, paired back with a negative offset, is
    /// compared from the frame it starts at -- identical frames, then a mismatch found at its
    /// decode index; the whole-stream metrics match the single-frame ones (#760).
    #[test]
    fn a_late_reference_with_a_negative_offset_is_compared_from_where_it_starts() {
        let core = clip_core();
        let frames = clip_frames_i420(&core, CLIP_FRAMES);
        let flag = AtomicBool::new(false);
        // Reference = decoded frames 1..5: offset -1 pairs decoded 1..5 with all of it.
        let late = reference_file(&frames[1..5]);
        let session = session_for(&late, 194, 72, -1);
        assert_eq!(find_first_diff(&core, &session, &flag).unwrap(), (None, 4));
        let all = compute_all_metrics(&core, &session, &flag).unwrap();
        assert_eq!(
            all.iter().map(|m| m.frame_index).collect::<Vec<_>>(),
            [1, 2, 3, 4]
        );
        for m in &all {
            let single = compute_frame_metrics(&core, &session, m.frame_index).unwrap();
            assert_eq!(
                (m.psnr_avg, m.ssim_y, m.max_diff_y, m.has_mismatch),
                (single.psnr_avg, single.ssim_y, single.max_diff_y, false)
            );
            assert_eq!(m.psnr_avg, 100.0);
        }
        // A corrupted reference frame 2 is decoded frame 3.
        let mut corrupted = frames[1..5].to_vec();
        corrupted[2][0] ^= 0x10;
        let file = reference_file(&corrupted);
        let session = session_for(&file, 194, 72, -1);
        assert_eq!(
            find_first_diff(&core, &session, &flag).unwrap(),
            (Some(3), 3)
        );
        // Only the last decoded frame pairs: offset -(CLIP_FRAMES - 1) with a one-frame reference.
        let last = reference_file(&frames[CLIP_FRAMES - 1..]);
        let session = session_for(&last, 194, 72, -(CLIP_FRAMES as i64 - 1));
        assert_eq!(find_first_diff(&core, &session, &flag).unwrap(), (None, 1));
        let all = compute_all_metrics(&core, &session, &flag).unwrap();
        assert_eq!(
            all.iter().map(|m| m.frame_index).collect::<Vec<_>>(),
            [CLIP_FRAMES - 1]
        );
    }

    /// Model of one amplified sample, in i64 with the amplify value as given (no clamp, no wrap).
    fn amplified_model(delta: i32, amplify: Option<u32>) -> u8 {
        let amp = i64::from(amplify.unwrap_or(1).max(1));
        (128 + i64::from(delta) * amp).clamp(0, 255) as u8
    }

    /// The equivalence classes of `amplify` -- absent/0 (factor 1), 1..255 (linear), 255 and up
    /// (saturated) -- at their edges and at the ends of `u32`, where the old `as i32` turned the
    /// factor negative or overflowed the multiply (#768).
    #[test]
    fn amplify_factors_at_every_boundary_match_the_exact_model() {
        for amplify in [
            None,
            Some(0),
            Some(1),
            Some(2),
            Some(127),
            Some(128),
            Some(254),
            Some(255),
            Some(256),
            Some(1 << 28),
            Some(i32::MAX as u32),
            Some(1 << 31),
            Some(u32::MAX - 1),
            Some(u32::MAX),
        ] {
            for delta in -255..=255 {
                assert_eq!(
                    amplified_sample(delta, amplify_factor(amplify)),
                    amplified_model(delta, amplify),
                    "delta {delta} amplify {amplify:?}"
                );
            }
        }
        assert_eq!(amplify_factor(Some(u32::MAX)), 255);
        assert_eq!(amplify_factor(Some(0)), 1);
    }

    proptest::proptest! {
        #[test]
        fn any_amplify_matches_the_exact_model(
            delta in -255i32..=255,
            amplify in proptest::option::of(proptest::prelude::any::<u32>()),
        ) {
            proptest::prop_assert_eq!(
                amplified_sample(delta, amplify_factor(amplify)),
                amplified_model(delta, amplify)
            );
        }
    }

    /// Through `get_frame` on a real clip: a factor that the old code wrapped (`u32::MAX` -> -1,
    /// direction flipped) or overflowed (2^31, 2^28 with a negative delta) gives the same picture
    /// as the exact model, i.e. the same as amplify 255.
    #[test]
    fn huge_amplify_values_keep_the_direction_of_every_difference() {
        let core = clip_core();
        let decoded = clip_frames_i420(&core, 1).remove(0);
        let y_len = 194 * 72;
        let file = write_i420_fixture(194, 72, &[100]);
        let session = session_for(&file, 194, 72, 0);
        let saturated = get_frame(&core, &session, 0, "amplified", Some(255)).unwrap();
        for amplify in [256, 1 << 28, 1 << 31, u32::MAX] {
            let frame = get_frame(&core, &session, 0, "amplified", Some(amplify)).unwrap();
            let want: Vec<u8> = decoded[..y_len]
                .iter()
                .map(|&d| amplified_model(i32::from(d) - 100, Some(amplify)))
                .collect();
            assert_eq!(&frame.bytes[..y_len], &want[..], "amplify {amplify}");
            assert_eq!(frame.bytes, saturated.bytes, "amplify {amplify}");
        }
        // The clip has samples above and below 100, so both saturation ends are exercised.
        assert!(saturated.bytes[..y_len].contains(&0));
        assert!(saturated.bytes[..y_len].contains(&255));
    }
}
