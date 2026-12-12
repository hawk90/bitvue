import { describe, it, expect } from "vitest";
import {
  chromaPlaneDims,
  rawYuvFrameBytes,
} from "../../../utils/yuv/planeDims";
import {
  parseYUVFromBuffer,
  createBlackYUVFrame,
} from "../../../utils/yuv/parsing";
import { ChromaStrategyFactory } from "../../../utils/yuv/chroma";
import type { ChromaSubsampling } from "../../../types/yuv";
import table from "../../../test/fixtures/chromaPlaneDims.json";

// The same table is checked against Rust's `ChromaFormat::plane_dims` and the sidecar's
// `frame_byte_size` in bitvue-sidecar (debug_yuv/planes.rs), so both sides agree on it (#845).
describe("chromaPlaneDims / rawYuvFrameBytes — shared table with Rust", () => {
  it.each(
    table.cases.map((c) => [
      `${c.width}x${c.height} ${c.subsampling} ${c.bitDepth}-bit`,
      c,
    ]),
  )("%s", (_, c) => {
    const s = c.subsampling as ChromaSubsampling;
    expect(chromaPlaneDims(c.width, c.height, s)).toEqual({
      width: c.chromaWidth,
      height: c.chromaHeight,
    });
    expect(rawYuvFrameBytes(c.width, c.height, s, c.bitDepth)).toBe(
      c.frameBytes,
    );
  });

  it("covers odd and even sizes, 1x1, 1xN and Nx1 for every subsampling and bit depth", () => {
    const keys = new Set(
      table.cases.map(
        (c) => `${c.width}x${c.height}/${c.subsampling}/${c.bitDepth}`,
      ),
    );
    for (const size of ["1x1", "1x7", "7x1", "33x17", "34x18"]) {
      for (const s of ["420", "422", "444"]) {
        for (const bd of [8, 10]) {
          expect(keys).toContain(`${size}/${s}/${bd}`);
        }
      }
    }
  });
});

/** One 8-bit frame whose every byte is its own offset (mod 251), so a plane slice shows where it
 *  started. */
function frameBytes(width: number, height: number, frames = 1): ArrayBuffer {
  const n = rawYuvFrameBytes(width, height, "420", 8) * frames;
  const data = new Uint8Array(n);
  for (let i = 0; i < n; i++) data[i] = i % 251;
  return data.buffer;
}

describe("parseYUVFromBuffer — odd sizes (#845)", () => {
  it("I420 33x17: chroma planes are 17x9 and end exactly at the frame end", () => {
    const f = parseYUVFromBuffer(frameBytes(33, 17), 33, 17, "I420");
    expect(f.uStride).toBe(17);
    expect(f.vStride).toBe(17);
    expect(f.y.length).toBe(561);
    expect(f.u.length).toBe(153);
    expect(f.v.length).toBe(153);
    expect(f.u[0]).toBe(561 % 251);
    expect(f.v[0]).toBe((561 + 153) % 251);
    expect(f.v[152]).toBe((561 + 306 - 1) % 251);
  });

  it("YV12 33x17: V plane first, then U", () => {
    const f = parseYUVFromBuffer(frameBytes(33, 17), 33, 17, "YV12");
    expect(f.v[0]).toBe(561 % 251);
    expect(f.u[0]).toBe((561 + 153) % 251);
    expect(f.uStride).toBe(17);
  });

  it("NV12 33x17: de-interleaves 17x9 U and V with a 17-sample stride", () => {
    const f = parseYUVFromBuffer(frameBytes(33, 17), 33, 17, "NV12");
    expect(f.u.length).toBe(153);
    expect(f.v.length).toBe(153);
    expect(f.uStride).toBe(17);
    expect(f.vStride).toBe(17);
    expect(f.u[0]).toBe(561 % 251);
    expect(f.v[0]).toBe(562 % 251);
    expect(f.v[152]).toBe((561 + 305) % 251);
  });

  it("NV12 even size: chroma stride is the chroma width, not the luma width", () => {
    const f = parseYUVFromBuffer(frameBytes(8, 4), 8, 4, "NV12");
    expect(f.uStride).toBe(4);
    expect(f.u.length).toBe(8);
  });

  it("the bottom-right luma sample maps to the last chroma sample", () => {
    const f = parseYUVFromBuffer(frameBytes(33, 17), 33, 17, "I420");
    const idx = ChromaStrategyFactory.getStrategy("420").getIndex(
      32,
      16,
      f.uStride,
    );
    expect(idx).toBe(f.u.length - 1);
  });

  it.each([
    [1, 1, 1, 1],
    [1, 7, 1, 4],
    [7, 1, 4, 1],
  ])("I420 %ix%i: chroma %ix%i, integer strides", (w, h, cw, ch) => {
    const f = parseYUVFromBuffer(frameBytes(w, h), w, h, "I420");
    expect(f.uStride).toBe(cw);
    expect(f.u.length).toBe(cw * ch);
    expect(f.v.length).toBe(cw * ch);
    expect(f.v[cw * ch - 1]).toBe((w * h + 2 * cw * ch - 1) % 251);
  });

  it("two-frame buffer: frame 2 starts right after frame 1's V plane", () => {
    const size = rawYuvFrameBytes(33, 17, "420", 8);
    expect(size).toBe(867);
    const buf = frameBytes(33, 17, 2);
    const first = parseYUVFromBuffer(buf.slice(0, size), 33, 17, "I420");
    const second = parseYUVFromBuffer(buf.slice(size), 33, 17, "I420");
    expect(first.v[152]).toBe((size - 1) % 251);
    expect(second.y[0]).toBe(size % 251);
    expect(second.v[152]).toBe((2 * size - 1) % 251);
  });
});

describe("createBlackYUVFrame — odd sizes (#845)", () => {
  it.each([
    [33, 17, 17, 9],
    [1, 1, 1, 1],
    [1, 7, 1, 4],
    [7, 1, 4, 1],
    [34, 18, 17, 9],
  ])("%ix%i: neutral %ix%i chroma", (w, h, cw, ch) => {
    const f = createBlackYUVFrame(w, h);
    expect(f.uStride).toBe(cw);
    expect(f.vStride).toBe(cw);
    expect(f.u.length).toBe(cw * ch);
    expect(f.v.every((x) => x === 128)).toBe(true);
  });
});
