/**
 * Load Debug YUV Dialog
 *
 * Shown when the user selects Debug → Open debug YUV…
 * Lets the user confirm or override the auto-detected width/height and choose
 * the YUV format / bit depth.
 *
 * Auto-detection heuristic:
 *   - Tries to parse WxH from filename (e.g. "1920x1080" or "1920_1080")
 *   - Tries to infer format / bitdepth from filename tokens
 *     ("420", "422", "444", "nv12", "10bit", "8bit", etc.)
 *   - Falls back to 1920×1080 / I420 / 8-bit
 */

import { memo, useState, useCallback } from "react";
import type { YuvFormat } from "../../contexts/YuvDiffContext";
import type { ChromaSubsampling } from "../../types/yuv";
import { rawYuvFrameBytes } from "../../utils/yuv/planeDims";
import "./YuvDiffPanel.css";

interface LoadDebugYuvDialogProps {
  filePath: string;
  onConfirm: (params: {
    width: number;
    height: number;
    format: YuvFormat;
    bitdepth: number;
  }) => void;
  onCancel: () => void;
}

const FORMAT_OPTIONS: { value: YuvFormat; label: string }[] = [
  { value: "i420", label: "I420  (4:2:0 planar)" },
  { value: "nv12", label: "NV12  (4:2:0 semi-planar)" },
  { value: "nv21", label: "NV21  (4:2:0 semi-planar, UV swapped)" },
  { value: "i422", label: "I422  (4:2:2 planar)" },
  { value: "i444", label: "I444  (4:4:4 planar)" },
];

const YUV_FORMAT_SUBSAMPLING: Record<YuvFormat, ChromaSubsampling> = {
  i420: "420",
  nv12: "420",
  nv21: "420",
  i422: "422",
  i444: "444",
};

const BITDEPTH_OPTIONS = [8, 10, 12, 16];

/** Largest width/height the dialog takes, typed or detected from the file name (#899). */
export const MAX_YUV_DIMENSION = 16384;

const clampDimension = (raw: string) =>
  Math.min(MAX_YUV_DIMENSION, Math.max(1, parseInt(raw, 10) || 1));

/** Try to extract WxH, format and bitdepth from a filename. */
export function autoDetect(path: string): {
  width: number;
  height: number;
  format: YuvFormat;
  bitdepth: number;
} {
  const name = path.split(/[\\/]/).pop() ?? "";

  // Resolution: 1920x1080 or 1920_1080, 3 to 5 digits each. Digit boundaries on both sides, so
  // "16384x8640" is not read as "6384x8640" (#896); a pair over MAX_YUV_DIMENSION is skipped
  // for the next one, as the inputs could not hold it (#899).
  const resMatch =
    [...name.matchAll(/(?<!\d)(\d{3,5})[x_](\d{3,5})(?!\d)/gi)].find(
      (m) =>
        parseInt(m[1], 10) <= MAX_YUV_DIMENSION &&
        parseInt(m[2], 10) <= MAX_YUV_DIMENSION,
    ) ?? null;
  const width = resMatch ? parseInt(resMatch[1], 10) : 1920;
  const height = resMatch ? parseInt(resMatch[2], 10) : 1080;

  // Format tokens
  const lower = name.toLowerCase();
  let format: YuvFormat = "i420";
  if (lower.includes("nv21")) format = "nv21";
  else if (lower.includes("nv12")) format = "nv12";
  else if (lower.includes("444")) format = "i444";
  else if (lower.includes("422")) format = "i422";
  else if (lower.includes("420")) format = "i420";

  // Bitdepth: strip the WxH token first (otherwise "_1280x720" reads as "_12"),
  // then accept only "10bit"/"12b"/"16bit" with a non-alphanumeric boundary.
  const withoutRes = lower
    .replace(resMatch ? resMatch[0].toLowerCase() : "", " ")
    .replace(/\d+x\d+/g, " ");
  let bitdepth = 8;
  const bitMatch = withoutRes.match(/(?<![a-z0-9])(10|12|16)b(?:it)?(?![a-z])/);
  if (bitMatch) bitdepth = parseInt(bitMatch[1], 10);

  return { width, height, format, bitdepth };
}

export const LoadDebugYuvDialog = memo(function LoadDebugYuvDialog({
  filePath,
  onConfirm,
  onCancel,
}: LoadDebugYuvDialogProps) {
  const detected = autoDetect(filePath);
  const [width, setWidth] = useState(detected.width);
  const [height, setHeight] = useState(detected.height);
  const [format, setFormat] = useState<YuvFormat>(detected.format);
  const [bitdepth, setBitdepth] = useState(detected.bitdepth);

  const filename = filePath.split(/[\\/]/).pop() ?? filePath;

  // Per-frame size (display only), chroma rounded up as the sidecar reads the file (#845).
  const frameSize = rawYuvFrameBytes(
    width,
    height,
    YUV_FORMAT_SUBSAMPLING[format],
    bitdepth,
  );

  const handleConfirm = useCallback(() => {
    onConfirm({ width, height, format, bitdepth });
  }, [onConfirm, width, height, format, bitdepth]);

  return (
    <div
      className="yuv-diff-dialog-overlay"
      onClick={(e) => e.target === e.currentTarget && onCancel()}
    >
      <div className="yuv-diff-dialog" role="dialog" aria-modal>
        <h3>Load Reference YUV</h3>

        <div className="yuv-diff-dialog-path" title={filePath}>
          {filename}
        </div>

        {/* Width / Height */}
        <div className="yuv-diff-dialog-row">
          <span className="yuv-diff-dialog-label">Resolution</span>
          <input
            type="number"
            min={1}
            max={MAX_YUV_DIMENSION}
            value={width}
            onChange={(e) => setWidth(clampDimension(e.target.value))}
            aria-label="Width"
          />
          <span style={{ color: "#666" }}>×</span>
          <input
            type="number"
            min={1}
            max={MAX_YUV_DIMENSION}
            value={height}
            onChange={(e) => setHeight(clampDimension(e.target.value))}
            aria-label="Height"
          />
        </div>

        {/* Format */}
        <div className="yuv-diff-dialog-row">
          <span className="yuv-diff-dialog-label">Format</span>
          <select
            value={format}
            onChange={(e) => setFormat(e.target.value as YuvFormat)}
          >
            {FORMAT_OPTIONS.map((o) => (
              <option key={o.value} value={o.value}>
                {o.label}
              </option>
            ))}
          </select>
        </div>

        {/* Bit depth */}
        <div className="yuv-diff-dialog-row">
          <span className="yuv-diff-dialog-label">Bit depth</span>
          <select
            value={bitdepth}
            onChange={(e) => setBitdepth(parseInt(e.target.value, 10))}
          >
            {BITDEPTH_OPTIONS.map((bd) => (
              <option key={bd} value={bd}>
                {bd}-bit
              </option>
            ))}
          </select>
        </div>

        {/* Frame size hint */}
        <div className="yuv-diff-dialog-hint">
          {frameSize > 0 ? `~${(frameSize / 1024).toFixed(0)} KB / frame` : ""}
        </div>

        <div className="yuv-diff-dialog-buttons">
          <button className="yuv-diff-dialog-btn-cancel" onClick={onCancel}>
            Cancel
          </button>
          <button className="yuv-diff-dialog-btn-load" onClick={handleConfirm}>
            Load
          </button>
        </div>
      </div>
    </div>
  );
});

export default LoadDebugYuvDialog;
