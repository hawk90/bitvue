/**
 * Plane sizes of a raw YUV frame.
 *
 * A chroma plane is ceil(luma / subsampling ratio) in each direction, so an odd-sized 4:2:0
 * picture still gets a chroma sample for its last column and row. This is the rule of
 * `bitvue-decode`'s `ChromaFormat::plane_dims` and the sidecar's debug-YUV `frame_byte_size`
 * (#757, #845); `test/fixtures/chromaPlaneDims.json` is checked against both sides.
 */

import type { ChromaSubsampling } from "../../types/yuv";

/** Width and height of one chroma (U or V) plane, in samples. */
export function chromaPlaneDims(
  width: number,
  height: number,
  subsampling: ChromaSubsampling,
): { width: number; height: number } {
  switch (subsampling) {
    case "420":
      return { width: Math.ceil(width / 2), height: Math.ceil(height / 2) };
    case "422":
      return { width: Math.ceil(width / 2), height };
    case "444":
      return { width, height };
  }
}

/** Bytes of one planar or semi-planar frame: Y plus two chroma planes, 2 bytes per sample above
 *  8 bits. */
export function rawYuvFrameBytes(
  width: number,
  height: number,
  subsampling: ChromaSubsampling,
  bitDepth: number,
): number {
  const c = chromaPlaneDims(width, height, subsampling);
  const bytesPerSample = bitDepth > 8 ? 2 : 1;
  return (width * height + 2 * c.width * c.height) * bytesPerSample;
}
