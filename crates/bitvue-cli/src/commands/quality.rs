//! Calculate quality metrics between two files
//!
//! Compares reference and distorted video files frame-by-frame using
//! PSNR and SSIM on decoded luma (Y) planes.

use anyhow::{Context, Result};
use bitvue_decode::Av1Decoder;
use bitvue_engine::alignment::{AlignmentEngine, AlignmentMethod};
use bitvue_engine::frame_identity::{FrameIndexMap, FrameMetadata};
use bitvue_formats::container::{detect_container_format, ContainerFormat};
use bitvue_metrics::{psnr, ssim};
use std::path::PathBuf;

/// One row of the comparison: the metrics of a reference/distorted frame pair, or why the
/// row has none.
#[derive(Debug, Clone, PartialEq)]
pub struct FrameMetrics {
    /// Position of the row in the aligned timeline. A frame missing on one side, or whose
    /// packet the decoder refused, keeps its row (as a skipped one), so the rows around it
    /// keep their numbers (#929).
    pub frame: usize,
    pub psnr_db: Option<f64>,
    pub ssim: Option<f64>,
    /// Why the row was not compared: a packet the decoder refused on either side, a frame
    /// with no counterpart, or a dimension mismatch. Such a row has no metric and is left out
    /// of every average.
    pub skipped: Option<String>,
}

/// Decodes `reference`/`distorted` (AV1 IVF only) and computes per-frame PSNR/SSIM for the
/// rows selected by `frames` ("0", "0,1,2", or "all"). Shared by `quality`'s CLI output,
/// `decode --psnr` and `bd-rate`'s per-file average-quality extraction -- all need the same
/// decode+compare, just a different summary of the result.
///
/// A packet the decoder refuses does not end the comparison (#929): it takes its place in its
/// stream as a skipped slot with the packet's timestamp, the streams are aligned by timestamp,
/// and the row it lands in is returned with `skipped` set. Its counterpart on the other side
/// is not paired with a neighbour, so no other row moves or changes.
pub fn compute_frame_metrics(
    reference: &std::path::Path,
    distorted: &std::path::Path,
    frames: &str,
    want_psnr: bool,
    want_ssim: bool,
) -> Result<Vec<FrameMetrics>> {
    if !reference.exists() {
        anyhow::bail!("Reference file not found: {}", reference.display());
    }
    if !distorted.exists() {
        anyhow::bail!("Distorted file not found: {}", distorted.display());
    }
    if !want_psnr && !want_ssim {
        anyhow::bail!("At least one of psnr/ssim must be requested");
    }

    let ref_data = std::fs::read(reference)
        .with_context(|| format!("Failed to read reference: {}", reference.display()))?;
    let dist_data = std::fs::read(distorted)
        .with_context(|| format!("Failed to read distorted: {}", distorted.display()))?;

    // Only IVF (AV1) is currently supported for frame-level decode
    let ref_fmt = detect_container_format(reference).unwrap_or(ContainerFormat::Unknown);
    let dist_fmt = detect_container_format(distorted).unwrap_or(ContainerFormat::Unknown);

    if !matches!(ref_fmt, ContainerFormat::IVF) || !matches!(dist_fmt, ContainerFormat::IVF) {
        anyhow::bail!(
            "Quality metrics currently require AV1 IVF files. \
             Reference format: {:?}, Distorted format: {:?}",
            ref_fmt,
            dist_fmt
        );
    }

    let ref_slots = decode_ivf_luma(&ref_data).context("Failed to decode reference frames")?;
    let dist_slots = decode_ivf_luma(&dist_data).context("Failed to decode distorted frames")?;
    report_refused_packets("reference", &ref_slots);
    report_refused_packets("distorted", &dist_slots);

    if !ref_slots.iter().any(|s| s.picture.is_ok()) {
        anyhow::bail!("No frames decoded from reference file");
    }
    if !dist_slots.iter().any(|s| s.picture.is_ok()) {
        anyhow::bail!("No frames decoded from distorted file");
    }

    let rows = align_frame_pairs(&ref_slots, &dist_slots);
    let frame_indices: Vec<usize> = parse_frame_spec(frames, rows.len())?;

    let mut results: Vec<FrameMetrics> = Vec::new();
    for &idx in &frame_indices {
        let Some(&row) = rows.get(idx) else {
            eprintln!("Warning: frame {} out of range, skipping", idx);
            continue;
        };
        results.push(compare_row(
            idx,
            row,
            &ref_slots,
            &dist_slots,
            want_psnr,
            want_ssim,
        ));
    }

    let skipped = results.iter().filter(|r| r.skipped.is_some()).count();
    if skipped > 0 {
        eprintln!(
            "Warning: {skipped} of {} frame(s) not compared (refused packet or no frame to \
             pair with); they are left out of every average",
            results.len()
        );
    }
    Ok(results)
}

/// One position of a decoded AV1 stream: a picture, or the packet the decoder refused.
#[derive(Debug, Clone)]
struct LumaSlot {
    /// IVF packet the picture came from (0-based).
    packet: usize,
    /// That packet's IVF timestamp.
    pts: i64,
    /// The 8-bit luma plane, or why the packet gave none.
    picture: std::result::Result<LumaPicture, String>,
}

#[derive(Debug, Clone)]
struct LumaPicture {
    y: Vec<u8>,
    width: usize,
    height: usize,
}

/// A row of the aligned timeline: indices into the reference and distorted slots.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Row {
    Both(usize, usize),
    RefOnly(usize),
    DistOnly(usize),
}

/// Timestamp-align two slot sequences (refused packets included, with their packet's
/// timestamp) into timeline rows, in ascending-timestamp order.
///
/// A slot that `AlignmentEngine` cannot match within its gap threshold gets a row of its own
/// instead of being paired with a neighbour: silently pairing a dropped frame with the wrong
/// neighbour is the bug PTS alignment replaced. With unusable timestamps the engine falls back
/// to position, which still lines up because a refused packet keeps its slot.
fn align_frame_pairs(ref_slots: &[LumaSlot], dist_slots: &[LumaSlot]) -> Vec<Row> {
    let to_frame_meta = |slots: &[LumaSlot]| -> Vec<FrameMetadata> {
        slots
            .iter()
            .map(|s| FrameMetadata {
                pts: u64::try_from(s.pts).ok(),
                dts: None,
            })
            .collect()
    };

    let ref_map = FrameIndexMap::new(&to_frame_meta(ref_slots));
    let dist_map = FrameIndexMap::new(&to_frame_meta(dist_slots));
    let alignment = AlignmentEngine::new(&ref_map, &dist_map);

    let mut rows: Vec<Row> = alignment
        .frame_pairs
        .iter()
        .filter_map(|pair| {
            let a = pair
                .stream_a_idx
                .and_then(|i| ref_map.display_to_decode_idx(i));
            let b = pair
                .stream_b_idx
                .and_then(|i| dist_map.display_to_decode_idx(i));
            match (a, b) {
                (Some(a), Some(b)) if !pair.has_gap => Some(Row::Both(a, b)),
                (Some(a), _) => Some(Row::RefOnly(a)),
                (None, b) => b.map(Row::DistOnly),
            }
        })
        .collect();

    if alignment.method != AlignmentMethod::DisplayIdx {
        // The engine lists the reference frames first and the unmatched distorted ones last;
        // the timeline is in timestamp order. The sort is stable, so equal timestamps keep
        // the engine's order.
        rows.sort_by_key(|row| match *row {
            Row::Both(a, _) | Row::RefOnly(a) => ref_slots[a].pts,
            Row::DistOnly(b) => dist_slots[b].pts,
        });
    }
    rows
}

/// The metrics of one timeline row, or the reason it has none.
fn compare_row(
    frame: usize,
    row: Row,
    ref_slots: &[LumaSlot],
    dist_slots: &[LumaSlot],
    want_psnr: bool,
    want_ssim: bool,
) -> FrameMetrics {
    let skip = |reason: String| FrameMetrics {
        frame,
        psnr_db: None,
        ssim: None,
        skipped: Some(reason),
    };
    let (r, d) = match row {
        Row::Both(a, b) => (&ref_slots[a], &dist_slots[b]),
        Row::RefOnly(a) => {
            return skip(format!("no distorted frame at ts={}", ref_slots[a].pts));
        }
        Row::DistOnly(b) => {
            return skip(format!("no reference frame at ts={}", dist_slots[b].pts));
        }
    };
    let (rp, dp) = match (&r.picture, &d.picture) {
        (Ok(rp), Ok(dp)) => (rp, dp),
        _ => {
            let refused: Vec<String> = [("reference", r), ("distorted", d)]
                .iter()
                .filter_map(|(side, s)| {
                    s.picture
                        .as_ref()
                        .err()
                        .map(|e| format!("{side} packet {} (ts={}) refused: {e}", s.packet, s.pts))
                })
                .collect();
            return skip(refused.join("; "));
        }
    };
    if (rp.width, rp.height) != (dp.width, dp.height) {
        return skip(format!(
            "dimension mismatch ({}x{} vs {}x{})",
            rp.width, rp.height, dp.width, dp.height
        ));
    }
    FrameMetrics {
        frame,
        psnr_db: want_psnr
            .then(|| psnr(&rp.y, &dp.y, rp.width, rp.height).ok())
            .flatten(),
        ssim: want_ssim
            .then(|| ssim(&rp.y, &dp.y, rp.width, rp.height).ok())
            .flatten(),
        skipped: None,
    }
}

/// Every refused packet of one stream on stderr, worded like the YUV dump's (#862).
fn report_refused_packets(side: &str, slots: &[LumaSlot]) {
    for s in slots {
        if let Err(e) = &s.picture {
            eprintln!(
                "Warning: {side} packet {} (ts={}) skipped: {e}",
                s.packet, s.pts
            );
        }
    }
}

/// Write the rows `compute_frame_metrics` gave, one per line, then the averages over the
/// compared rows and how many were skipped. Used by `quality` and `decode --psnr`.
fn print_summary(results: &[FrameMetrics], want_psnr: bool, want_ssim: bool) {
    let psnr_vals: Vec<f64> = results.iter().filter_map(|r| r.psnr_db).collect();
    let ssim_vals: Vec<f64> = results.iter().filter_map(|r| r.ssim).collect();
    let stats = |v: &[f64]| {
        (
            v.iter().sum::<f64>() / v.len() as f64,
            v.iter().copied().fold(f64::INFINITY, f64::min),
        )
    };
    if want_psnr && !psnr_vals.is_empty() {
        let (avg, min) = stats(&psnr_vals);
        println!("PSNR  avg={:.2} dB  min={:.2} dB", avg, min);
    }
    if want_ssim && !ssim_vals.is_empty() {
        let (avg, min) = stats(&ssim_vals);
        println!("SSIM  avg={:.4}  min={:.4}", avg, min);
    }
    let skipped = results.iter().filter(|r| r.skipped.is_some()).count();
    if skipped > 0 {
        println!(
            "Skipped {skipped} of {} frame(s); avg/min are over the other {}",
            results.len(),
            results.len() - skipped
        );
    }
}

pub fn run(reference: PathBuf, distorted: PathBuf, frames: &str, metrics: &str) -> Result<()> {
    let want_psnr = metrics.contains("psnr");
    let want_ssim = metrics.contains("ssim");
    if !want_psnr && !want_ssim {
        anyhow::bail!("Unknown metrics '{}'. Supported: psnr, ssim", metrics);
    }

    println!(
        "Comparing {} vs {}",
        reference.display(),
        distorted.display()
    );
    println!("Metrics: {}", metrics);
    println!();

    let results = compute_frame_metrics(&reference, &distorted, frames, want_psnr, want_ssim)?;

    let na =
        |v: Option<f64>, digits: usize| v.map_or("N/A".to_string(), |v| format!("{v:.digits$}"));
    let (header, rule) = match (want_psnr, want_ssim) {
        (true, true) => (
            format!("{:<8} {:<12} {:<12}", "Frame", "PSNR (dB)", "SSIM"),
            34,
        ),
        (true, false) => (format!("{:<8} PSNR (dB)", "Frame"), 20),
        _ => (format!("{:<8} SSIM", "Frame"), 16),
    };
    println!("{header}");
    println!("{}", "-".repeat(rule));
    for r in &results {
        if let Some(reason) = &r.skipped {
            println!("{:<8} skipped: {}", r.frame, reason);
            continue;
        }
        match (want_psnr, want_ssim) {
            (true, true) => println!(
                "{:<8} {:<12} {:<12}",
                r.frame,
                na(r.psnr_db, 2),
                na(r.ssim, 4)
            ),
            (true, false) => println!("{:<8} {}", r.frame, na(r.psnr_db, 2)),
            _ => println!("{:<8} {}", r.frame, na(r.ssim, 4)),
        }
    }

    println!();
    print_summary(&results, want_psnr, want_ssim);
    Ok(())
}

/// `decode --psnr`: the PSNR rows of `distorted` against `reference`, the first `limit` of
/// them (the frames `decode` listed), in the same format.
pub(crate) fn print_psnr_rows(
    distorted: &std::path::Path,
    reference: &std::path::Path,
    limit: usize,
) -> Result<()> {
    let mut results = compute_frame_metrics(reference, distorted, "all", true, false)?;
    results.truncate(limit);
    println!("── PSNR (luma, AV1) ───────────────────────────────");
    println!("{:<8} PSNR (dB)", "Frame");
    println!("{}", "-".repeat(18));
    for r in &results {
        match (&r.skipped, r.psnr_db) {
            (Some(reason), _) => println!("{:<8} skipped: {}", r.frame, reason),
            (None, Some(v)) => println!("{:<8} {:.2}", r.frame, v),
            (None, None) => println!("{:<8} N/A", r.frame),
        }
    }
    println!();
    print_summary(&results, true, false);
    Ok(())
}

/// Decode an AV1 IVF file into one slot per picture, in output order, plus one per packet the
/// decoder refused (#929), in its place.
///
/// Each packet goes to dav1d with its packet index as the timestamp, so a picture names the
/// packet it came from whatever the IVF timestamps are (duplicates included); the slot gets
/// that packet's IVF timestamp back. A packet that is refused, or whose picture fails, and
/// gives no picture becomes a skipped slot carrying the error, and decoding goes on with the
/// next packet, as the YUV dump does (#862). A broken container is still an error.
///
/// Only 8-bit luma planes are returned; 10/12-bit frames are downsampled by
/// taking the top 8 bits of each 16-bit sample (see `downconvert_high_bitdepth_luma`).
fn decode_ivf_luma(data: &[u8]) -> Result<Vec<LumaSlot>> {
    // A truncated or garbage tail is one warning; the whole packets before it still count.
    let (_header, packets, _) = super::read_ivf_packets(data, "IVF")?;
    let mut decoder =
        Av1Decoder::new().map_err(|e| anyhow::anyhow!("Decoder init error: {}", e))?;
    let pts_of = |p: usize| packets.get(p).map_or(0, |f| f.timestamp as i64);
    let mut slots: Vec<LumaSlot> = Vec::with_capacity(packets.len());

    // Pictures out of the decoder as slots; whether one came from packet `k`.
    let take = |frames: Vec<bitvue_decode::DecodedFrame>, k: usize, slots: &mut Vec<_>| {
        let mut from_k = false;
        for f in frames {
            let packet = usize::try_from(f.timestamp)
                .ok()
                .filter(|&p| p < packets.len())
                .unwrap_or(k);
            from_k |= packet == k;
            slots.push(LumaSlot {
                packet,
                pts: pts_of(packet),
                picture: Ok(decoded_frame_to_luma(f)),
            });
        }
        from_k
    };

    for (k, packet) in packets.iter().enumerate() {
        let sent = decoder.send_data_owned(packet.data.clone(), k as i64);
        // Not decoder.flush() -- see bitvue_decode::Av1Decoder::drain_decoder_frames' doc:
        // flush() clears dav1d's internal state (for seeking) instead of draining buffered
        // frames.
        let mut frames = Vec::new();
        let drained = decoder.drain_decoder_frames(&mut frames);
        let produced = take(frames, k, &mut slots);
        let error = sent.err().or(drained.err());
        match error {
            Some(e) if !produced => slots.push(LumaSlot {
                packet: k,
                pts: pts_of(k),
                picture: Err(e.to_string()),
            }),
            Some(e) => eprintln!("Warning: packet {k} (ts={}): {e}", pts_of(k)),
            None => {}
        }
    }

    let mut frames = Vec::new();
    let drained = decoder.drain_decoder_frames(&mut frames);
    take(frames, packets.len().saturating_sub(1), &mut slots);
    if let Err(e) = drained {
        eprintln!("Warning: end-of-stream drain: {e}");
    }
    Ok(slots)
}

/// Convert a DecodedFrame to a densely-packed 8-bit luma plane with its dimensions.
fn decoded_frame_to_luma(f: bitvue_decode::DecodedFrame) -> LumaPicture {
    let y = if f.bit_depth == 8 {
        f.y_plane.iter().copied().collect()
    } else {
        downconvert_high_bitdepth_luma(&f.y_plane, f.bit_depth)
    };
    LumaPicture {
        y,
        width: f.width as usize,
        height: f.height as usize,
    }
}

/// Downconvert a >8-bit luma plane (2 bytes per sample, little-endian, sample
/// right-justified in the low `bit_depth` bits -- dav1d/rav1d's high-bit-depth
/// plane packing, e.g. a 10-bit value occupies bits [0,10) of the u16 word) to
/// an approximate 8-bit plane by taking the top 8 bits of each sample.
///
/// This mirrors `bitvue_decode::strategy::scalar::read_sample`'s already-correct
/// convention (`u16::from_le_bytes(...) >> (bit_depth - 8)`) elsewhere in this
/// codebase for the same plane format. The previous implementation took the
/// *low* byte (`c[0]`) of each LE sample pair, which for a right-justified
/// 10/12-bit sample is mostly noise (e.g. only bits 8-9 of a 10-bit sample land
/// in the high byte, so the low byte alone carries none of the meaningful
/// high-order magnitude) -- comparing frames using that byte compared near-
/// random low bits instead of real luma.
fn downconvert_high_bitdepth_luma(plane: &[u8], bit_depth: u8) -> Vec<u8> {
    debug_assert!(bit_depth > 8, "8-bit planes should not be downconverted");
    let shift = bit_depth.saturating_sub(8);
    plane
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| {
            let sample16 = u16::from_le_bytes(*c);
            (sample16 >> shift) as u8
        })
        .collect()
}

/// Parse the frame specification string into a list of frame indices.
/// Supports: "0", "0,1,2", "all"
fn parse_frame_spec(spec: &str, total: usize) -> Result<Vec<usize>> {
    if spec.eq_ignore_ascii_case("all") {
        return Ok((0..total).collect());
    }
    let mut indices = Vec::new();
    for part in spec.split(',') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let idx: usize = part
            .parse()
            .with_context(|| format!("Invalid frame index '{}' in spec '{}'", part, spec))?;
        indices.push(idx);
    }
    if indices.is_empty() {
        anyhow::bail!("No frame indices specified in '{}'", spec);
    }
    Ok(indices)
}

#[cfg(test)]
mod tests {
    use super::*;

    // ------------------------------------------------------------------
    // Bug 1 (COLOR-005): high-bit-depth luma downconversion
    // ------------------------------------------------------------------

    /// 10-bit mid-gray (value 512 = 0x0200) stored as an LE u16 sample:
    /// low byte 0x00, high byte 0x02. The *correct* 8-bit approximation is
    /// `512 >> (10 - 8) == 128` (8-bit mid-gray). The old buggy
    /// implementation took `c[0]` (the low byte) directly, which for this
    /// value is 0 -- i.e. it would report pure black for mid-gray input.
    #[test]
    fn downconvert_10bit_mid_gray_takes_top_bits_not_low_byte() {
        let plane = vec![0x00, 0x02]; // one 10-bit sample: value 512
        let out = downconvert_high_bitdepth_luma(&plane, 10);
        assert_eq!(out, vec![128]);

        // Sanity: confirm this is NOT what the old (buggy) c[0]-only
        // extraction would have produced for the same input.
        let old_buggy_result = plane[0];
        assert_ne!(out[0], old_buggy_result);
    }

    /// 12-bit mid-gray (value 2048 = 0x0800): low byte 0x00, high byte 0x08.
    /// Correct extraction: `2048 >> (12 - 8) == 128`.
    #[test]
    fn downconvert_12bit_mid_gray() {
        let plane = vec![0x00, 0x08];
        let out = downconvert_high_bitdepth_luma(&plane, 12);
        assert_eq!(out, vec![128]);
    }

    /// A value whose low byte is non-trivial makes the old c[0]-only bug
    /// obvious: value 300 (10-bit) -> LE bytes [0x2C, 0x01]. Old buggy
    /// output would be 44 (0x2C, the low byte); correct output is
    /// `300 >> 2 == 75`.
    #[test]
    fn downconvert_10bit_arbitrary_value_matches_shift_not_low_byte() {
        let value: u16 = 300;
        let bytes = value.to_le_bytes();
        let plane = vec![bytes[0], bytes[1]];

        let out = downconvert_high_bitdepth_luma(&plane, 10);
        assert_eq!(out, vec![(value >> 2) as u8]);
        assert_eq!(out, vec![75]);

        let old_buggy_result = plane[0]; // what `c[0]` alone would give
        assert_eq!(old_buggy_result, 44);
        assert_ne!(out[0], old_buggy_result);
    }

    /// Multiple samples in a row decode independently and preserve order.
    #[test]
    fn downconvert_multiple_samples() {
        let samples: [u16; 3] = [0, 1023, 512]; // 10-bit: black, white, mid-gray
        let mut plane = Vec::new();
        for s in samples {
            plane.extend_from_slice(&s.to_le_bytes());
        }
        let out = downconvert_high_bitdepth_luma(&plane, 10);
        assert_eq!(out, vec![0, 255, 128]);
    }

    /// 8-bit content must be unaffected by any bit-depth-aware path (it never
    /// reaches `downconvert_high_bitdepth_luma`, but `decoded_frame_to_luma`'s
    /// bit_depth==8 branch should be a plain byte-for-byte copy).
    #[test]
    fn decoded_frame_to_luma_8bit_passthrough_unaffected() {
        let y_plane: std::sync::Arc<[u8]> = std::sync::Arc::from(vec![10u8, 20, 30, 255]);
        let frame = bitvue_decode::DecodedFrame {
            width: 2,
            height: 2,
            bit_depth: 8,
            y_plane,
            y_stride: 2,
            u_plane: None,
            u_stride: 0,
            v_plane: None,
            v_stride: 0,
            timestamp: 42,
            frame_type: Some(bitvue_decode::decoder::FrameType::Key),
            qp_avg: None,
            chroma_format: bitvue_decode::decoder::ChromaFormat::Yuv420,
        };
        let p = decoded_frame_to_luma(frame);
        assert_eq!(p.y, vec![10, 20, 30, 255]);
        assert_eq!((p.width, p.height), (2, 2));
    }

    // ------------------------------------------------------------------
    // Bug 2 (ALIGN-001/005, STAT-007): PTS-based frame alignment
    // ------------------------------------------------------------------

    /// Slots with only timestamps (one-pixel pictures; `refused` lists positions whose packet
    /// the decoder refused).
    fn fake_frames_refusing(timestamps: &[i64], refused: &[usize]) -> Vec<LumaSlot> {
        timestamps
            .iter()
            .enumerate()
            .map(|(i, &pts)| LumaSlot {
                packet: i,
                pts,
                picture: if refused.contains(&i) {
                    Err("Invalid argument".to_string())
                } else {
                    Ok(LumaPicture {
                        y: vec![i as u8],
                        width: 1,
                        height: 1,
                    })
                },
            })
            .collect()
    }

    fn fake_frames(timestamps: &[i64]) -> Vec<LumaSlot> {
        fake_frames_refusing(timestamps, &[])
    }

    fn both(rows: &[Row]) -> Vec<(usize, usize)> {
        rows.iter()
            .filter_map(|r| match *r {
                Row::Both(a, b) => Some((a, b)),
                _ => None,
            })
            .collect()
    }

    /// Reference has 5 evenly-spaced frames; distorted is missing the pts=2000 frame (a real
    /// dropped frame). Index-zip pairing compared every pair from position 2 on against the
    /// wrong frame; PTS alignment gives the dropped frame a row of its own and re-syncs.
    #[test]
    fn align_frame_pairs_skips_dropped_frame_and_resyncs_after_it() {
        let reference = fake_frames(&[0, 1000, 2000, 3000, 4000]);
        let distorted = fake_frames(&[0, 1000, 3000, 4000]); // pts=2000 dropped

        let rows = align_frame_pairs(&reference, &distorted);
        assert_eq!(
            rows,
            [
                Row::Both(0, 0),
                Row::Both(1, 1),
                Row::RefOnly(2),
                Row::Both(3, 2),
                Row::Both(4, 3)
            ]
        );
        for (r, d) in both(&rows) {
            assert_eq!(reference[r].pts, distorted[d].pts);
        }
    }

    /// When PTS sequences match exactly with no drops, alignment is the index-zip pairing.
    #[test]
    fn align_frame_pairs_identity_when_no_drops() {
        let reference = fake_frames(&[0, 1000, 2000, 3000]);
        let distorted = fake_frames(&[0, 1000, 2000, 3000]);
        let rows = align_frame_pairs(&reference, &distorted);
        assert_eq!(both(&rows), vec![(0, 0), (1, 1), (2, 2), (3, 3)]);
        assert_eq!(rows.len(), 4);
    }

    /// An unmatched distorted frame gets its row in timestamp order, not at the end.
    #[test]
    fn align_frame_pairs_orders_an_extra_distorted_frame_by_timestamp() {
        let reference = fake_frames(&[0, 1000, 3000]);
        let distorted = fake_frames(&[0, 1000, 2000, 3000]);
        let rows = align_frame_pairs(&reference, &distorted);
        assert_eq!(
            rows,
            [
                Row::Both(0, 0),
                Row::Both(1, 1),
                Row::DistOnly(2),
                Row::Both(2, 3)
            ]
        );
    }

    /// #929: a refused packet keeps its slot, so it lines up with the other stream's frame at
    /// its timestamp (or its refused slot) and no other row moves. With timestamps the engine
    /// cannot use (all equal), the position fallback lines up for the same reason.
    #[test]
    fn a_refused_packet_keeps_its_row() {
        for pts in [[0i64, 1, 2, 3, 4], [7; 5]] {
            for (ref_refused, dist_refused) in [(&[][..], &[2][..]), (&[2], &[]), (&[2], &[2])] {
                let reference = fake_frames_refusing(&pts, ref_refused);
                let distorted = fake_frames_refusing(&pts, dist_refused);
                let rows = align_frame_pairs(&reference, &distorted);
                assert_eq!(
                    both(&rows),
                    (0..5).map(|i| (i, i)).collect::<Vec<_>>(),
                    "{pts:?} {ref_refused:?} {dist_refused:?}"
                );
                let results: Vec<_> = rows
                    .iter()
                    .enumerate()
                    .map(|(i, &row)| compare_row(i, row, &reference, &distorted, true, true))
                    .collect();
                for r in &results {
                    assert_eq!(r.skipped.is_some(), r.frame == 2, "{r:?}");
                    assert_eq!(r.psnr_db.is_some(), r.frame != 2, "{r:?}");
                }
                let reason = results[2].skipped.as_deref().unwrap();
                assert_eq!(
                    reason.matches("refused: Invalid argument").count(),
                    ref_refused.len() + dist_refused.len(),
                    "{reason}"
                );
                assert_eq!(
                    reason.contains("reference packet 2"),
                    !ref_refused.is_empty()
                );
                assert_eq!(
                    reason.contains("distorted packet 2"),
                    !dist_refused.is_empty()
                );
            }
        }
    }

    /// The reasons a row is skipped, and the metrics a compared row carries.
    #[test]
    fn compare_row_reasons_and_metric_selection() {
        let reference = fake_frames(&[0, 1000]);
        let mut distorted = fake_frames(&[0, 1000]);
        distorted[1].picture = Ok(LumaPicture {
            y: vec![0; 2],
            width: 2,
            height: 1,
        });
        let row = |r| compare_row(4, r, &reference, &distorted, true, false);
        assert_eq!(
            row(Row::Both(1, 1)).skipped.as_deref(),
            Some("dimension mismatch (1x1 vs 2x1)")
        );
        assert_eq!(
            row(Row::RefOnly(1)).skipped.as_deref(),
            Some("no distorted frame at ts=1000")
        );
        assert_eq!(
            row(Row::DistOnly(0)).skipped.as_deref(),
            Some("no reference frame at ts=0")
        );
        // Identical one-pixel frames: PSNR is infinite (bitvue_metrics' identical-frame value).
        let same = row(Row::Both(0, 0));
        assert_eq!(
            same,
            FrameMetrics {
                frame: 4,
                psnr_db: Some(f64::INFINITY),
                ssim: None,
                skipped: None
            }
        );
        let only_ssim = compare_row(0, Row::Both(0, 0), &reference, &distorted, false, true);
        assert!(only_ssim.psnr_db.is_none() && only_ssim.ssim.is_some());
    }

    #[test]
    fn parse_frame_spec_edges() {
        assert_eq!(parse_frame_spec("all", 3).unwrap(), [0, 1, 2]);
        assert_eq!(parse_frame_spec("ALL", 0).unwrap(), Vec::<usize>::new());
        assert_eq!(parse_frame_spec(" 2 ,,0", 1).unwrap(), [2, 0]);
        assert!(parse_frame_spec(",", 3).is_err());
        assert!(parse_frame_spec("1,x", 3).is_err());
        assert!(parse_frame_spec("-1", 3).is_err());
    }
}
