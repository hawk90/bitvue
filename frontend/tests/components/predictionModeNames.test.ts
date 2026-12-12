import { describe, it, expect } from "vitest";
import {
  PREDICTION_MODE_COLORS,
  getPredictionModeName,
} from "../../components/panels/OverlayRenderer/utils/colors";

// AV1 spec 6.10.22 `intra_frame_y_mode` / `uv_mode` table, in spec order (index = mode number).
// `_PRED` dropped, as the inter names drop nothing from NEWMV etc.
const AV1_SPEC_INTRA_MODES = [
  "DC",
  "V",
  "H",
  "D45",
  "D135",
  "D113",
  "D157",
  "D203",
  "D67",
  "SMOOTH",
  "SMOOTH_V",
  "SMOOTH_H",
  "PAETH",
  "UV_CFL",
];

describe("getPredictionModeName — AV1 intra modes (#763)", () => {
  it("names every intra mode 0..=13 in AV1 spec order", () => {
    expect(
      AV1_SPEC_INTRA_MODES.map((_, mode) => getPredictionModeName(mode)),
    ).toEqual(AV1_SPEC_INTRA_MODES);
  });

  it.each([
    [0, "DC"],
    [7, "D203"],
    [8, "D67"],
    [9, "SMOOTH"],
    [12, "PAETH"],
    [13, "UV_CFL"],
  ])("boundary code %i -> %s", (code, name) => {
    expect(getPredictionModeName(code)).toBe(name);
  });

  it("has a colour for every intra mode", () => {
    for (let mode = 0; mode <= 13; mode++) {
      expect(PREDICTION_MODE_COLORS[mode]).toBeDefined();
    }
  });
});

// Wire codes are produced by the sidecar's `prediction_mode_to_wire` (frame_analysis.rs).
describe("getPredictionModeName — AV1 inter modes", () => {
  it.each([
    [64, "NEWMV"],
    [65, "NEARESTMV"],
    [66, "NEARMV"],
    [68, "GLOBALMV"],
    [69, "Compound"],
  ])("code %i -> %s", (code, name) => {
    expect(getPredictionModeName(code)).toBe(name);
  });

  it("never yields a generic InterNN label for a code the sidecar emits", () => {
    for (const code of [64, 65, 66, 68, 69]) {
      expect(getPredictionModeName(code)).not.toMatch(/^Inter\d+$/);
      expect(PREDICTION_MODE_COLORS[code]).toBeDefined();
    }
  });
});

describe("getPredictionModeName — codes outside the table", () => {
  it.each([-1, 14, 63, 67, 70, 255, 8.5, NaN])(
    "code %s gets a generic label, never a real mode name",
    (code) => {
      const name = getPredictionModeName(code);
      expect(name).toBe(`Mode${code}`);
      expect(AV1_SPEC_INTRA_MODES).not.toContain(name);
    },
  );
});
