import { Av1CdefRenderer } from "bitvue";
import type { CSSProperties } from "react";
import { useLayoutEffect, useRef } from "react";

// Av1CdefRenderer is an imperative canvas draw function, not a React component (see
// frontend/components/panels/OverlayRenderer/renderers/Av1CdefRenderer.tsx). CanvasStage hosts a
// <canvas>, grabs its 2D context in a layout effect (runs before paint), and invokes the
// imported function directly with synthetic props.
const previewBg: CSSProperties = { background: "#1e1e1e", padding: 24 };

function CanvasStage({
  width,
  height,
  draw,
}: {
  width: number;
  height: number;
  draw: (ctx: CanvasRenderingContext2D) => void;
}) {
  const ref = useRef<HTMLCanvasElement | null>(null);
  useLayoutEffect(() => {
    const ctx = ref.current?.getContext("2d");
    if (!ctx) return;
    ctx.clearRect(0, 0, width, height);
    draw(ctx);
  });
  return (
    <canvas
      ref={ref}
      width={width}
      height={height}
      style={{ display: "block", background: "#0a0a0a", borderRadius: 4 }}
    />
  );
}

const WIDTH = 480;
const HEIGHT = 270;
const BLOCK_SIZE = 60;

// Each block: its 64x64 unit's strength set (`cdefIdx`, -1 = none) and whether it is skipped.
function buildCdef(stateAt: (r: number, c: number) => { cdefIdx: number; skip: boolean }) {
  const cols = Math.ceil(WIDTH / BLOCK_SIZE);
  const rows = Math.ceil(HEIGHT / BLOCK_SIZE);
  const blocks = [];
  for (let r = 0; r < rows; r++) {
    for (let c = 0; c < cols; c++) {
      blocks.push({ x: c * BLOCK_SIZE, y: r * BLOCK_SIZE, size: BLOCK_SIZE, ...stateAt(r, c) });
    }
  }
  return {
    width: WIDTH,
    height: HEIGHT,
    blockSize: BLOCK_SIZE,
    damping: 4,
    cdefBits: 2,
    strengths: [
      { yPrimary: 6, ySecondary: 2, uvPrimary: 3, uvSecondary: 1 },
      { yPrimary: 2, ySecondary: 0, uvPrimary: 0, uvSecondary: 0 },
      { yPrimary: 12, ySecondary: 4, uvPrimary: 8, uvSecondary: 2 },
      { yPrimary: 0, ySecondary: 1, uvPrimary: 0, uvSecondary: 1 },
    ],
    blocks,
    blockStatus: "complete",
    provenance: "verified",
  };
}

const frame: any = { frame_index: 30, frame_type: "P", size: 61204 };

export const StrongFiltering = () => {
  const cdef = buildCdef((r, c) => ({ cdefIdx: (r * 37 + c * 53) % 4, skip: false }));
  return (
    <div style={previewBg}>
      <CanvasStage
        width={WIDTH}
        height={HEIGHT}
        draw={(ctx) => Av1CdefRenderer({ ctx, width: WIDTH, height: HEIGHT, frame, cdef } as any)}
      />
    </div>
  );
};

export const MostlyUnfiltered = () => {
  const cdef = buildCdef((r, c) => ({
    cdefIdx: (r + c) % 5 === 0 ? 1 : -1,
    skip: (r + c) % 5 !== 0,
  }));
  return (
    <div style={previewBg}>
      <CanvasStage
        width={WIDTH}
        height={HEIGHT}
        draw={(ctx) => Av1CdefRenderer({ ctx, width: WIDTH, height: HEIGHT, frame, cdef } as any)}
      />
    </div>
  );
};
