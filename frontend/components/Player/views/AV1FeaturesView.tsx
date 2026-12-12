/**
 * AV1 Features View Component
 *
 * Visualizes AV1-specific advanced features:
 * - CDEF (Constrained Directional Enhancement Filter)
 * - Loop Restoration (Wiener/SgrProj)
 * - Film Grain synthesis
 * - Super Resolution
 */

import { memo, useMemo, useEffect, useState, type RefObject } from "react";
import type { FrameInfo } from "../../../types/video";
import { getAv1Features } from "../../../services/electronBridgeService";
import {
  cdefBlockFromWire,
  cdefSetFromWire,
} from "../../../hooks/useAv1Features";
import {
  CDEF_SET_COLORS,
  CDEF_SKIP_COLOR,
  CDEF_UNSET_COLOR,
  cdefBlockFill,
  cdefBlockState,
  cdefBlockStatusNote,
  cdefBlockTitle,
  countCdefStates,
  formatCdefSet,
  type CdefBlockInfo,
  type CdefStrengthSet,
} from "../../../utils/av1Cdef";
import "./AV1FeaturesView.css";

interface AV1FeaturesViewProps {
  frame: FrameInfo | null;
  width: number;
  height: number;
  showCdef?: boolean;
  showLoopRestoration?: boolean;
  showFilmGrain?: boolean;
  showSuperRes?: boolean;
  /** The player's zoom (fit-to-area by default, #952/#962): each map is drawn at
   *  `width * zoom` x `height * zoom`, like VideoCanvas and DeblockingView. Defaults to 1. */
  zoom?: number;
  /** The player's fit-zoom measures this box (the first map's area; both maps are the same size). */
  containerRef?: RefObject<HTMLDivElement | null>;
}

/** Mean of `values`, or null for an empty set (0 / 0 printed `NaN`, #980). */
export function averageOrNull(values: readonly number[]): number | null {
  if (values.length === 0) return null;
  return values.reduce((s, v) => s + v, 0) / values.length;
}

/** `averageOrNull` to two decimals, `—` for an empty set. */
export function formatAverage(values: readonly number[]): string {
  const avg = averageOrNull(values);
  return avg === null ? "—" : avg.toFixed(2);
}

/** Frame-level CDEF values besides the blocks. */
interface CdefFrame {
  damping: number;
  strengths: CdefStrengthSet[];
  blockStatus: "complete" | "partial" | "unavailable";
}

interface RestorationUnit {
  x: number;
  y: number;
  size: number;
  restorationType: number; // 0=None, 1=Wiener, 2=SgrProj, 3=Dual
  filterData?: number[];
}

interface FilmGrainParams {
  enabled: boolean;
  updateOffset: number;
  seed: number;
  scalingShift: number;
  arCoeffLag: number;
  arCoeffsY: number[];
  arCoeffsUV: number[];
  arCoeffShift: number;
  grainScaleShift: number;
  chromaScalingFromLuma: boolean;
  overlap: boolean;
  clipToRestrictedRange: boolean;
}

interface SuperResParams {
  enabled: boolean;
  scaleDenominator: number;
  upscaledWidth: number;
  upscaledHeight: number;
}

export const AV1FeaturesView = memo(function AV1FeaturesView({
  frame,
  width,
  height,
  showCdef = true,
  showLoopRestoration = true,
  showFilmGrain = true,
  showSuperRes = true,
  zoom = 1,
  containerRef,
}: AV1FeaturesViewProps) {
  const [cdefBlocks, setCdefBlocks] = useState<CdefBlockInfo[]>([]);
  const [cdefFrame, setCdefFrame] = useState<CdefFrame | null>(null);
  // False when the frame has no CDEF data at all (CDEF off, e.g. an intra-block-copy frame): the
  // same "disabled" the F6 overlay shows, distinct from CDEF on with zero blocks. Null until loaded.
  const [cdefEnabled, setCdefEnabled] = useState<boolean | null>(null);
  const [restorationUnits, setRestorationUnits] = useState<RestorationUnit[]>(
    [],
  );
  const [filmGrain, setFilmGrain] = useState<FilmGrainParams | null>(null);
  const [superRes, setSuperRes] = useState<SuperResParams | null>(null);

  useEffect(() => {
    if (!frame) {
      setCdefBlocks([]);
      setCdefFrame(null);
      setCdefEnabled(null);
      setRestorationUnits([]);
      setFilmGrain(null);
      setSuperRes(null);
      return;
    }

    // A section absent from this frame's data is cleared, not kept: keeping it showed the previous
    // frame's CDEF blocks / units / grain on a frame that has none (#980).
    getAv1Features(frame.frame_index)
      .then((data) => {
        setCdefEnabled(data.cdef != null);
        if (!data.cdef) {
          setCdefBlocks([]);
          setCdefFrame(null);
        }
        if (!data.loop_restoration) setRestorationUnits([]);
        if (!data.film_grain) setFilmGrain(null);
        if (!data.super_resolution) setSuperRes(null);
        if (data.cdef) {
          setCdefBlocks(data.cdef.blocks.map(cdefBlockFromWire));
          setCdefFrame({
            damping: data.cdef.damping,
            strengths: data.cdef.strengths.map(cdefSetFromWire),
            blockStatus: data.cdef.block_status,
          });
        }
        if (data.loop_restoration) {
          setRestorationUnits(
            data.loop_restoration.units.map((u) => ({
              x: u.x,
              y: u.y,
              size: u.size,
              restorationType: u.restoration_type,
              filterData: undefined,
            })),
          );
        }
        if (data.film_grain) {
          setFilmGrain({
            enabled: data.film_grain.enabled,
            updateOffset: 0,
            seed: data.film_grain.seed,
            scalingShift: data.film_grain.scaling_shift,
            arCoeffLag: data.film_grain.ar_coeff_lag,
            arCoeffsY: [],
            arCoeffsUV: [],
            arCoeffShift: 6,
            grainScaleShift: 0,
            chromaScalingFromLuma: data.film_grain.chroma_scaling_from_luma,
            overlap: data.film_grain.overlap,
            clipToRestrictedRange: true,
          });
        }
        if (data.super_resolution) {
          setSuperRes({
            enabled: data.super_resolution.enabled,
            scaleDenominator: data.super_resolution.scale_denominator,
            upscaledWidth: data.super_resolution.upscaled_width,
            upscaledHeight: data.super_resolution.upscaled_height,
          });
        }
      })
      .catch(() => {
        setCdefBlocks([]);
        setCdefFrame(null);
        setCdefEnabled(null);
        setRestorationUnits([]);
      });
  }, [frame]);

  const cdefColors = useMemo(() => cdefBlocks.map(cdefBlockFill), [cdefBlocks]);
  const cdefStrengths = useMemo(() => cdefFrame?.strengths ?? [], [cdefFrame]);
  const cdefCounts = useMemo(() => countCdefStates(cdefBlocks), [cdefBlocks]);
  // Luma primary strength of the set each filtered block uses: what the header signals, before
  // the decoder's per-block variance adjustment (spec 7.15.1), which needs pixels.
  const filteredPrimaries = useMemo(
    () =>
      cdefBlocks
        .filter((b) => cdefBlockState(b) === "filtered")
        .map((b) => cdefStrengths[b.cdefIdx]?.yPrimary ?? 0),
    [cdefBlocks, cdefStrengths],
  );
  const cdefNote = cdefFrame
    ? cdefBlockStatusNote(cdefFrame.blockStatus)
    : null;

  const restorationColors = useMemo(() => {
    return restorationUnits.map((unit) => {
      switch (unit.restorationType) {
        case 1:
          return "rgba(255, 100, 100, 0.6)"; // Wiener - red
        case 2:
          return "rgba(100, 255, 100, 0.6)"; // SgrProj - green
        case 3:
          return "rgba(100, 100, 255, 0.6)"; // Dual - blue
        default:
          return "rgba(128, 128, 128, 0.3)"; // None - gray
      }
    });
  }, [restorationUnits]);

  if (!frame) {
    return (
      <div className="av1-features-view av1-features-view-empty">
        <p>No frame selected</p>
      </div>
    );
  }

  return (
    <div className="av1-features-view">
      <div className="av1-features-header">
        <h3>AV1 Advanced Features</h3>
        <div className="av1-features-frame-info">
          <span>Frame {frame.frame_index}</span>
          <span className={frame.frame_type.toLowerCase()}>
            {frame.frame_type}
          </span>
        </div>
      </div>

      {/* CDEF Section */}
      {showCdef && (
        <div className="av1-features-section">
          <h4>CDEF (Constrained Directional Enhancement Filter)</h4>
          <div className="av1-features-stats">
            <div className="av1-features-stat">
              <span className="av1-features-stat-label">Blocks:</span>
              <span className="av1-features-stat-value">
                {cdefBlocks.length.toLocaleString()}
              </span>
            </div>
            <div className="av1-features-stat">
              <span className="av1-features-stat-label">Filtered:</span>
              <span className="av1-features-stat-value">
                {cdefCounts.filtered.toLocaleString()}
              </span>
            </div>
            <div className="av1-features-stat">
              <span className="av1-features-stat-label">Skipped:</span>
              <span className="av1-features-stat-value">
                {(cdefCounts.skip + cdefCounts.unset).toLocaleString()}
              </span>
            </div>
            <div className="av1-features-stat">
              <span className="av1-features-stat-label">
                Avg Y Pri (filtered):
              </span>
              <span className="av1-features-stat-value">
                {formatAverage(filteredPrimaries)}
              </span>
            </div>
            {cdefEnabled === false && (
              <div className="av1-features-stat">
                <span className="av1-features-stat-label">CDEF:</span>
                <span className="av1-features-stat-value">disabled</span>
              </div>
            )}
          </div>
          <div className="av1-features-visualization" ref={containerRef}>
            {/* The box stays (the player's fit-zoom measures it); a frame without CDEF gets a
                notice in it instead of an empty map. */}
            {cdefEnabled === false ? (
              <p className="av1-features-map-notice">
                CDEF disabled for this frame
              </p>
            ) : cdefFrame?.blockStatus === "unavailable" ? (
              <p className="av1-features-map-notice">{cdefNote}</p>
            ) : (
              <svg
                width={width * zoom}
                height={height * zoom}
                viewBox={`0 0 ${width} ${height}`}
              >
                {cdefBlocks.map((block, index) => (
                  <rect
                    key={`cdef-${index}`}
                    x={block.x}
                    y={block.y}
                    width={block.size}
                    height={block.size}
                    fill={cdefColors[index]}
                    stroke="rgba(255,255,255,0.1)"
                    strokeWidth="0.5"
                  >
                    <title>{cdefBlockTitle(block, cdefStrengths)}</title>
                  </rect>
                ))}
              </svg>
            )}
          </div>
        </div>
      )}

      {showCdef && cdefEnabled !== false && (
        <p className="av1-features-note">
          {cdefFrame?.blockStatus === "partial" && <>{cdefNote}. </>}
          Direction and variance are not shown: the decoder derives them from
          the pixels before CDEF, which are not available here.
        </p>
      )}

      {/* Loop Restoration Section */}
      {showLoopRestoration && (
        <div className="av1-features-section">
          <h4>Loop Restoration</h4>
          <div className="av1-features-stats">
            <div className="av1-features-stat">
              <span className="av1-features-stat-label">Wiener:</span>
              <span className="av1-features-stat-value">
                {restorationUnits.filter((u) => u.restorationType === 1).length}
              </span>
            </div>
            <div className="av1-features-stat">
              <span className="av1-features-stat-label">SgrProj:</span>
              <span className="av1-features-stat-value">
                {restorationUnits.filter((u) => u.restorationType === 2).length}
              </span>
            </div>
            <div className="av1-features-stat">
              <span className="av1-features-stat-label">None:</span>
              <span className="av1-features-stat-value">
                {restorationUnits.filter((u) => u.restorationType === 0).length}
              </span>
            </div>
          </div>
          <div
            className="av1-features-visualization"
            ref={showCdef ? undefined : containerRef}
          >
            <svg
              width={width * zoom}
              height={height * zoom}
              viewBox={`0 0 ${width} ${height}`}
            >
              {restorationUnits.map((unit, index) => (
                <rect
                  key={`lr-${index}`}
                  x={unit.x}
                  y={unit.y}
                  width={unit.size}
                  height={unit.size}
                  fill={restorationColors[index]}
                  stroke="rgba(255,255,255,0.1)"
                  strokeWidth="0.5"
                >
                  <title>
                    Unit ({unit.x}, {unit.y}){`\n`}
                    Type:{" "}
                    {
                      ["None", "Wiener", "SgrProj", "Dual"][
                        unit.restorationType
                      ]
                    }
                  </title>
                </rect>
              ))}
            </svg>
          </div>
        </div>
      )}

      {/* Film Grain Section -- unlike CDEF/LoopRestoration above, this stays entirely absent
          (not just zeroed) when the stream doesn't carry film_grain_params, so a real "not used
          here" message is needed instead of silently rendering nothing. */}
      {showFilmGrain && !filmGrain && (
        <div className="av1-features-section">
          <h4>Film Grain Synthesis</h4>
          <p className="av1-features-empty">
            This stream does not use film grain synthesis (no film_grain_params
            in the bitstream).
          </p>
        </div>
      )}
      {showFilmGrain && filmGrain && (
        <div className="av1-features-section">
          <h4>Film Grain Synthesis</h4>
          <div className="av1-features-grid">
            <div className="av1-features-grid-item">
              <span className="av1-features-grid-label">Enabled:</span>
              <span>{filmGrain.enabled ? "Yes" : "No"}</span>
            </div>
            <div className="av1-features-grid-item">
              <span className="av1-features-grid-label">Seed:</span>
              <span>{filmGrain.seed}</span>
            </div>
            <div className="av1-features-grid-item">
              <span className="av1-features-grid-label">AR Coeff Lag:</span>
              <span>{filmGrain.arCoeffLag}</span>
            </div>
            <div className="av1-features-grid-item">
              <span className="av1-features-grid-label">Scaling Shift:</span>
              <span>{filmGrain.scalingShift}</span>
            </div>
            <div className="av1-features-grid-item">
              <span className="av1-features-grid-label">Overlap:</span>
              <span>{filmGrain.overlap ? "Yes" : "No"}</span>
            </div>
            <div className="av1-features-grid-item">
              <span className="av1-features-grid-label">Chroma Scaling:</span>
              <span>
                {filmGrain.chromaScalingFromLuma ? "From Luma" : "Independent"}
              </span>
            </div>
          </div>
        </div>
      )}

      {/* Super Resolution Section -- same "absent, not zeroed" gap as Film Grain above. */}
      {showSuperRes && !superRes && (
        <div className="av1-features-section">
          <h4>Super Resolution</h4>
          <p className="av1-features-empty">
            This stream does not use super-resolution (use_superres is false for
            this frame).
          </p>
        </div>
      )}
      {showSuperRes && superRes && (
        <div className="av1-features-section">
          <h4>Super Resolution</h4>
          <div className="av1-features-grid">
            <div className="av1-features-grid-item">
              <span className="av1-features-grid-label">Enabled:</span>
              <span>{superRes.enabled ? "Yes" : "No"}</span>
            </div>
            <div className="av1-features-grid-item">
              <span className="av1-features-grid-label">Scale:</span>
              <span>1/{superRes.scaleDenominator}</span>
            </div>
            {superRes.enabled && (
              <>
                <div className="av1-features-grid-item">
                  <span className="av1-features-grid-label">
                    Upscaled Width:
                  </span>
                  <span>{superRes.upscaledWidth}px</span>
                </div>
                <div className="av1-features-grid-item">
                  <span className="av1-features-grid-label">
                    Upscaled Height:
                  </span>
                  <span>{superRes.upscaledHeight}px</span>
                </div>
              </>
            )}
          </div>
        </div>
      )}

      {/* Legend -- scoped to the sections actually visible. Used to render unconditionally
          (CDEF + Loop Restoration swatches even in Film-Grain-only or SuperRes-only mode, where
          neither of those sections is shown at all), found while wiring the individual AV1
          per-feature F-keys (cdef-filter/loop-restoration/film-grain/super-res) to this component
          for the first time -- previously only reachable via the "av1-features" catch-all, where
          showing every swatch happened to always be correct. */}
      {(showCdef || showLoopRestoration) && (
        <div className="av1-features-legend">
          {showCdef && (
            <>
              {/* One solid swatch per strength set of this frame, as drawn on the map. */}
              {cdefStrengths.map((set, i) => (
                <div key={`cdef-set-${i}`} className="av1-features-legend-item">
                  <div
                    className="av1-features-legend-box"
                    style={{ background: CDEF_SET_COLORS[i & 7] }}
                  ></div>
                  <span>
                    CDEF set {i}: {formatCdefSet(set)}
                  </span>
                </div>
              ))}
              <div className="av1-features-legend-item">
                <div
                  className="av1-features-legend-box"
                  style={{ background: CDEF_SKIP_COLOR }}
                ></div>
                <span>CDEF skipped (not filtered)</span>
              </div>
              <div className="av1-features-legend-item">
                <div
                  className="av1-features-legend-box"
                  style={{ background: CDEF_UNSET_COLOR }}
                ></div>
                <span>No CDEF set in 64x64 (not filtered)</span>
              </div>
            </>
          )}
          {showLoopRestoration && (
            <>
              <div className="av1-features-legend-item">
                <div
                  className="av1-features-legend-box"
                  style={{ background: "rgba(255, 100, 100, 0.6)" }}
                ></div>
                <span>Wiener Filter</span>
              </div>
              <div className="av1-features-legend-item">
                <div
                  className="av1-features-legend-box"
                  style={{ background: "rgba(100, 255, 100, 0.6)" }}
                ></div>
                <span>SgrProj Filter</span>
              </div>
              <div className="av1-features-legend-item">
                <div
                  className="av1-features-legend-box"
                  style={{ background: "rgba(128, 128, 128, 0.3)" }}
                ></div>
                <span>No Filter</span>
              </div>
            </>
          )}
        </div>
      )}
    </div>
  );
});
