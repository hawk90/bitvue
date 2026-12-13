/**
 * Codec Mode Registry
 *
 * Maps each supported codec to its available analysis modes and F-key assignments.
 * This is the single source of truth for:
 *   - Which modes exist per codec
 *   - Which F-key triggers each mode
 *   - Labels and descriptions shown in UI
 *
 * Adding a new codec: add its table under `codecModes/` and an entry to CODEC_MODE_REGISTRY.
 */

import type { CodecModeEntry, VisualizationMode } from "./codecModes/types";
import { HEVC_MODES } from "./codecModes/hevc";
import { VVC_MODES } from "./codecModes/vvc";
import { AV1_MODES } from "./codecModes/av1";
import { VP9_MODES } from "./codecModes/vp9";
import { AVC_MODES } from "./codecModes/avc";
import { MPEG2_MODES } from "./codecModes/mpeg2";
import { AVS3_MODES } from "./codecModes/avs3";
import { JPEGXS_MODES } from "./codecModes/jpegxs";
import { VC3_MODES } from "./codecModes/vc3";

export type { CodecModeEntry, VisualizationMode } from "./codecModes/types";

// ─── Default modes (no file / unknown codec) ─────────────────────────────────

const DEFAULT_MODES: CodecModeEntry[] = [
  {
    fKey: 1,
    mode: "overview",
    label: "Overview",
    description: "No file loaded",
  },
];

// ─── Master registry ──────────────────────────────────────────────────────────

/**
 * Maps codec identifier strings (as returned by the backend) to their mode list.
 *
 * Codec strings are matched case-insensitively via `getModesForCodec()`.
 */
export const CODEC_MODE_REGISTRY: Record<string, CodecModeEntry[]> = {
  HEVC: HEVC_MODES,
  H265: HEVC_MODES,
  "H.265": HEVC_MODES,
  VVC: VVC_MODES,
  H266: VVC_MODES,
  "H.266": VVC_MODES,
  AV1: AV1_MODES,
  VP9: VP9_MODES,
  AVC: AVC_MODES,
  H264: AVC_MODES,
  "H.264": AVC_MODES,
  MPEG2: MPEG2_MODES,
  "MPEG-2": MPEG2_MODES,
  AVS3: AVS3_MODES,
  JPEGXS: JPEGXS_MODES,
  "JPEG XS": JPEGXS_MODES,
  "JPEG-XS": JPEGXS_MODES,
  VC3: VC3_MODES,
  "VC-3": VC3_MODES,
  DNXHD: VC3_MODES,
  DNXHR: VC3_MODES,
};

// ─── Public API ───────────────────────────────────────────────────────────────

/**
 * Returns the mode list for the given codec string.
 * Falls back to DEFAULT_MODES when the codec is unknown or null.
 */
export function getModesForCodec(codec: string | null): CodecModeEntry[] {
  if (!codec) return DEFAULT_MODES;
  const upper = codec.toUpperCase().trim();
  return CODEC_MODE_REGISTRY[upper] ?? DEFAULT_MODES;
}

/**
 * Returns only the main (non-overlay) modes for a codec — the ones shown in
 * the Mode Selector dropdown and triggered by F-keys.
 */
export function getMainModesForCodec(codec: string | null): CodecModeEntry[] {
  return getModesForCodec(codec).filter((m) => !m.isInfoOverlay);
}

/**
 * Returns only the info-overlay modes for a codec (toggle overlays).
 */
export function getInfoOverlaysForCodec(
  codec: string | null,
): CodecModeEntry[] {
  return getModesForCodec(codec).filter((m) => m.isInfoOverlay);
}

/**
 * Given a codec and an F-key number, returns the corresponding mode (or null).
 */
export function getModeByFKey(
  codec: string | null,
  fKey: number,
): VisualizationMode | null {
  const entry = getModesForCodec(codec).find((m) => m.fKey === fKey);
  return entry?.mode ?? null;
}

/**
 * Given a codec and a mode, returns the F-key number (or null if it's an overlay).
 */
export function getFKeyForMode(
  codec: string | null,
  mode: VisualizationMode,
): number | null {
  const entry = getModesForCodec(codec).find((m) => m.mode === mode);
  return entry?.fKey ?? null;
}

/**
 * Returns the default (first main) mode for a codec — used when switching
 * codecs to reset to a sensible starting mode.
 */
export function getDefaultModeForCodec(
  codec: string | null,
): VisualizationMode {
  const main = getMainModesForCodec(codec);
  return main[0]?.mode ?? "overview";
}

/**
 * Modes that are not in any codec's list but that `ModeContext.setMode` still accepts: the Mode
 * menu's legacy entries (Residuals, AV1 Features have views of their own; Deblocking is the old name
 * of Loop Filter; Overview is the no-file default). They have no F-key.
 */
export const LEGACY_MODE_ENTRIES: readonly CodecModeEntry[] = [
  {
    fKey: null,
    mode: "overview",
    label: "Overview",
    description: "Decoded picture, no file loaded",
  },
  {
    fKey: null,
    mode: "deblocking",
    label: "Deblocking",
    description: "Deblocking filter boundary strength",
  },
  {
    fKey: null,
    mode: "residuals",
    label: "Residuals",
    description: "Residual energy heatmap (QP-based)",
  },
  {
    fKey: null,
    mode: "av1-features",
    label: "AV1 Features",
    description: "CDEF, Loop Restoration, Film Grain, Super Resolution",
  },
];

/**
 * The entry describing `mode`: the codec's own entry, else the legacy one, else null. The Mode
 * dropdown and the status bar both name the current mode with this, so a legacy mode entered from
 * the Mode menu is shown by its own name instead of the codec's first mode / `overview ()` (#979).
 */
export function resolveModeEntry(
  mode: VisualizationMode,
  availableModes: readonly CodecModeEntry[],
): CodecModeEntry | null {
  return (
    availableModes.find((m) => m.mode === mode) ??
    LEGACY_MODE_ENTRIES.find((m) => m.mode === mode) ??
    null
  );
}
