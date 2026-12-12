/**
 * utils/yuv/parsing.ts edge cases beyond planeDims.test.ts's odd sizes: empty and truncated
 * buffers, trailing bytes, unsupported formats, and seeded property / metamorphic checks
 * (I420 vs YV12 plane swap, NV12 de-interleave vs I420, plane sizes adding up to the frame).
 *
 * The packed 4:2:2 path (YUY2/UYVY) is left out on purpose: its sample layout is tracked as
 * wrong in #867, so a test here would pin the bug.
 */
import { describe, it, expect } from "vitest";
import { parseYUVFromBuffer, createBlackYUVFrame } from "@/utils/yuv/parsing";
import { chromaPlaneDims, rawYuvFrameBytes } from "@/utils/yuv/planeDims";
import type { YUVFormat } from "@/types/yuv";
import { seededRandom, randInt } from "@/test/seededRandom";

function ramp(n: number): ArrayBuffer {
  const d = new Uint8Array(n);
  for (let i = 0; i < n; i++) d[i] = i % 251;
  return d.buffer;
}

describe("parseYUVFromBuffer — buffer length", () => {
  it("defaults to I420", () => {
    const f = parseYUVFromBuffer(ramp(rawYuvFrameBytes(4, 2, "420", 8)), 4, 2);
    expect(f.chromaSubsampling).toBe("420");
    expect(f.u[0]).toBe(8);
    expect(f.v[0]).toBe(10);
  });

  it.each(["I420", "YV12", "NV12"] as YUVFormat[])(
    "%s: an empty buffer gives empty planes, no throw",
    (format) => {
      const f = parseYUVFromBuffer(new ArrayBuffer(0), 16, 16, format);
      expect(f.y.length).toBe(0);
      expect(f.width).toBe(16);
      expect(f.height).toBe(16);
      // never longer than a full chroma plane, whatever the format does with missing bytes
      expect(f.u.length).toBeLessThanOrEqual(64);
      expect(f.v.length).toBeLessThanOrEqual(64);
    },
  );

  it("I420: a buffer cut inside the U plane gives a short U and an empty V", () => {
    const full = rawYuvFrameBytes(8, 8, "420", 8); // 64 + 16 + 16
    const f = parseYUVFromBuffer(ramp(full - 20), 8, 8, "I420");
    expect(f.y.length).toBe(64);
    expect(f.u.length).toBe(12);
    expect(f.v.length).toBe(0);
  });

  it("a 0x0 frame has empty planes", () => {
    const f = parseYUVFromBuffer(ramp(10), 0, 0, "I420");
    expect(f.y.length).toBe(0);
    expect(f.u.length).toBe(0);
    expect(f.v.length).toBe(0);
  });

  it("bytes past one frame are ignored (a multi-frame buffer reads frame 0)", () => {
    const one = rawYuvFrameBytes(6, 4, "420", 8);
    const a = parseYUVFromBuffer(ramp(one), 6, 4, "I420");
    const b = parseYUVFromBuffer(ramp(one * 3 + 1), 6, 4, "I420");
    expect(Array.from(b.y)).toEqual(Array.from(a.y));
    expect(Array.from(b.u)).toEqual(Array.from(a.u));
    expect(Array.from(b.v)).toEqual(Array.from(a.v));
  });

  it("I420/YV12 planes are views on the input buffer (no copy)", () => {
    const buf = ramp(rawYuvFrameBytes(4, 4, "420", 8));
    const f = parseYUVFromBuffer(buf, 4, 4, "YV12");
    expect(f.y.buffer).toBe(buf);
    expect(f.u.buffer).toBe(buf);
    expect(f.v.buffer).toBe(buf);
  });

  it("rejects an unknown format by name", () => {
    expect(() =>
      parseYUVFromBuffer(ramp(24), 4, 4, "P010" as unknown as YUVFormat),
    ).toThrow("Unsupported YUV format: P010");
  });
});

describe("parseYUVFromBuffer — seeded properties", () => {
  const SEEDS = [1, 7, 99, 2024];

  it.each(SEEDS)(
    "seed %i: I420 plane sizes add up to the frame size",
    (seed) => {
      const rand = seededRandom(seed);
      for (let i = 0; i < 40; i++) {
        const w = randInt(rand, 1, 65);
        const h = randInt(rand, 1, 65);
        const size = rawYuvFrameBytes(w, h, "420", 8);
        const f = parseYUVFromBuffer(ramp(size), w, h, "I420");
        const c = chromaPlaneDims(w, h, "420");
        expect(f.y.length + f.u.length + f.v.length).toBe(size);
        expect(f.uStride).toBe(c.width);
        expect(f.u.length).toBe(c.width * c.height);
        // last byte of the frame is the last V sample
        expect(f.v[f.v.length - 1]).toBe((size - 1) % 251);
      }
    },
  );

  it.each(SEEDS)(
    "seed %i: YV12 of a buffer equals I420 with U and V swapped",
    (seed) => {
      const rand = seededRandom(seed);
      for (let i = 0; i < 40; i++) {
        const w = randInt(rand, 1, 48);
        const h = randInt(rand, 1, 48);
        const buf = ramp(rawYuvFrameBytes(w, h, "420", 8));
        const i420 = parseYUVFromBuffer(buf, w, h, "I420");
        const yv12 = parseYUVFromBuffer(buf, w, h, "YV12");
        expect(Array.from(yv12.y)).toEqual(Array.from(i420.y));
        expect(Array.from(yv12.u)).toEqual(Array.from(i420.v));
        expect(Array.from(yv12.v)).toEqual(Array.from(i420.u));
      }
    },
  );

  it.each(SEEDS)(
    "seed %i: NV12 built by interleaving an I420 frame's U/V parses back to the same planes",
    (seed) => {
      const rand = seededRandom(seed);
      for (let i = 0; i < 40; i++) {
        const w = randInt(rand, 1, 48);
        const h = randInt(rand, 1, 48);
        const size = rawYuvFrameBytes(w, h, "420", 8);
        const src = new Uint8Array(size);
        for (let j = 0; j < size; j++) src[j] = randInt(rand, 0, 255);
        const i420 = parseYUVFromBuffer(src.buffer, w, h, "I420");

        const nv12 = new Uint8Array(size);
        nv12.set(i420.y, 0);
        for (let j = 0; j < i420.u.length; j++) {
          nv12[w * h + 2 * j] = i420.u[j];
          nv12[w * h + 2 * j + 1] = i420.v[j];
        }
        const back = parseYUVFromBuffer(nv12.buffer, w, h, "NV12");
        expect(Array.from(back.y)).toEqual(Array.from(i420.y));
        expect(Array.from(back.u)).toEqual(Array.from(i420.u));
        expect(Array.from(back.v)).toEqual(Array.from(i420.v));
        expect(back.uStride).toBe(i420.uStride);
      }
    },
  );
});

describe("createBlackYUVFrame", () => {
  it("0x0 has empty planes", () => {
    const f = createBlackYUVFrame(0, 0);
    expect(f.y.length).toBe(0);
    expect(f.u.length).toBe(0);
  });

  it.each([1, 5, 1234])(
    "seed %i: luma all 0, chroma all 128, sizes match planeDims",
    (seed) => {
      const rand = seededRandom(seed);
      for (let i = 0; i < 20; i++) {
        const w = randInt(rand, 1, 40);
        const h = randInt(rand, 1, 40);
        const f = createBlackYUVFrame(w, h);
        expect(f.y.length).toBe(w * h);
        expect(f.y.every((x) => x === 0)).toBe(true);
        expect(f.u.every((x) => x === 128)).toBe(true);
        expect(f.y.length + f.u.length + f.v.length).toBe(
          rawYuvFrameBytes(w, h, "420", 8),
        );
        expect(f.yStride).toBe(w);
      }
    },
  );
});
