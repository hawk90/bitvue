//! `--psnr`: decode reference and distorted AV1 streams to luma and report per-frame PSNR.

use super::extract::FrameRecord;
use anyhow::Result;

// ─── PSNR ─────────────────────────────────────────────────────────────────────

/// The rows of `quality --metrics psnr` for the frames `decode` listed: the same decode,
/// timestamp alignment and skipped-packet rows (#929), so a packet the decoder refuses on
/// either side is a skipped row, left out of Avg/Min, instead of the end of the comparison.
/// (This used to pair frames by index, took the low byte of a high-bit-depth sample, and
/// counted a dimension-mismatch row in the average's divisor.)
pub(super) fn compute_psnr(
    distorted_path: &std::path::Path,
    reference_path: &std::path::Path,
    dist_records: &[FrameRecord],
) -> Result<()> {
    crate::commands::quality::print_psnr_rows(distorted_path, reference_path, dist_records.len())
}
