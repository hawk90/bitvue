/**
 * LoadDebugYuvDialog autoDetect tests (#638)
 * Resolution prefixes like "_1280x720" must not be read as a bit depth.
 */

import { describe, it, expect } from "vitest";
import { autoDetect } from "../../components/panels/LoadDebugYuvDialog";

describe("autoDetect bit depth", () => {
  it.each([
    ["ref_1280x720.yuv", 1280, 720],
    ["a_1024x768.yuv", 1024, 768],
    ["x_1600x900.yuv", 1600, 900],
    ["ref_128x128.yuv", 128, 128],
    ["/tmp/dir_10/ref_1280x720.yuv", 1280, 720],
  ])("%s is 8-bit", (name, w, h) => {
    const d = autoDetect(name);
    expect(d.bitdepth).toBe(8);
    expect(d.width).toBe(w);
    expect(d.height).toBe(h);
  });

  it.each([
    ["clip_1920x1080_10bit.yuv", 10],
    ["clip_1920x1080_12b.yuv", 12],
    ["clip_16bit_1920x1080.yuv", 16],
    ["clip_1280x720_10bit.yuv", 10],
  ])("%s is %i-bit", (name, bd) => {
    expect(autoDetect(name).bitdepth).toBe(bd);
  });

  it("does not take a bit-depth-like suffix of a longer token", () => {
    expect(autoDetect("abc110bit_1920x1080.yuv").bitdepth).toBe(8);
  });

  it("keeps format detection", () => {
    expect(autoDetect("clip_1920x1080_nv12_10bit.yuv")).toMatchObject({
      format: "nv12",
      bitdepth: 10,
    });
  });
});
