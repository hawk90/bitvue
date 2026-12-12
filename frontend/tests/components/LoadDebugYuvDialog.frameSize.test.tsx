/**
 * LoadDebugYuvDialog frame size estimate (#845): chroma planes are rounded up, as the sidecar's
 * `frame_byte_size` reads the file, so an odd-sized clip shows the same per-frame size.
 */

import { describe, it, expect, vi } from "vitest";
import { render, screen } from "@testing-library/react";
import { LoadDebugYuvDialog } from "../../components/panels/LoadDebugYuvDialog";

function shownKb(path: string): string | undefined {
  render(
    <LoadDebugYuvDialog
      filePath={path}
      onConfirm={vi.fn()}
      onCancel={vi.fn()}
    />,
  );
  return screen.getByText(/KB \/ frame/).textContent?.trim();
}

describe("LoadDebugYuvDialog per-frame size", () => {
  it.each([
    // (1921*1081 + 2*961*541) bytes = 3116403 -> 3043 KB (width/2 rounding gave 3042)
    ["ref-1921x1081.yuv", "~3043 KB / frame"],
    // I422: 1921*1081 + 2*961*1081 = 4154283 -> 4057 KB (4056)
    ["ref-1921x1081-422.yuv", "~4057 KB / frame"],
    // I420 10-bit: 2 * 3116403 = 6232806 -> 6087 KB (6084)
    ["ref-1921x1081-10bit.yuv", "~6087 KB / frame"],
    // I444: 3 * 1921*1081 = 6229803 -> 6084 KB
    ["ref-1921x1081-444.yuv", "~6084 KB / frame"],
    // Even size is unchanged: 1920*1080*1.5 = 3110400 -> 3038 KB
    ["ref-1920x1080.yuv", "~3038 KB / frame"],
  ])("%s -> %s", (path, text) => {
    expect(shownKb(path)).toBe(text);
  });
});
