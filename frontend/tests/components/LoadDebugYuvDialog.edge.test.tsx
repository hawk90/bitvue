/**
 * LoadDebugYuvDialog edge cases: autoDetect's fallbacks and token classes (no resolution, 2-digit
 * sizes, "_" separator, Windows paths, format precedence), and the dialog's inputs (width/height
 * clamped to >= 1, format and bit depth selects changing the size hint, Load sending the
 * chosen values, Cancel / backdrop / inside-dialog clicks).
 */
import { describe, it, expect, vi } from "vitest";
import { render, screen, fireEvent } from "@/test/test-utils";
import {
  LoadDebugYuvDialog,
  MAX_YUV_DIMENSION,
  autoDetect,
} from "@/components/panels/LoadDebugYuvDialog";
import { rawYuvFrameBytes } from "@/utils/yuv/planeDims";

describe("autoDetect — fallbacks and token classes", () => {
  it.each([
    ["clip_16384x8640.yuv", 16384, 8640],
    ["clip_10240_4320.yuv", 10240, 4320],
    ["clip_7680x4320.yuv", 7680, 4320],
  ])("%s -> %ix%i, 5-digit sizes not cut (#896)", (path, w, h) => {
    expect(autoDetect(path)).toMatchObject({ width: w, height: h });
  });

  it.each([
    ["a 6-digit run is not a size", "id_123456x1080.yuv"],
    ["digits glued after the height are not a size", "clip_1920x1080000.yuv"],
  ])("%s (#896)", (_n, path) => {
    expect(autoDetect(path)).toMatchObject({ width: 1920, height: 1080 });
  });

  it.each([
    ["width over the input limit", "clip_99999x1080.yuv"],
    ["height over the input limit", "clip_1920x16385.yuv"],
    ["both over, '_' separator", "clip_20000_20000.yuv"],
  ])("%s is not a size (#899)", (_n, path) => {
    expect(autoDetect(path)).toMatchObject({ width: 1920, height: 1080 });
  });

  it("a size past an out-of-range one is still found (#899)", () => {
    expect(autoDetect("take_99999x99999_1280x720_10bit.yuv")).toMatchObject({
      width: 1280,
      height: 720,
      bitdepth: 10,
    });
  });

  it("the limit itself is a size (#899)", () => {
    expect(MAX_YUV_DIMENSION).toBe(16384);
    expect(autoDetect("c_16384x16384.yuv")).toMatchObject({
      width: MAX_YUV_DIMENSION,
      height: MAX_YUV_DIMENSION,
    });
  });

  it("a size after a longer digit run is still found", () => {
    expect(autoDetect("take123456_1280x720.yuv")).toMatchObject({
      width: 1280,
      height: 720,
    });
  });

  it("no hints at all: 1920x1080 I420 8-bit", () => {
    expect(autoDetect("/data/reference.yuv")).toEqual({
      width: 1920,
      height: 1080,
      format: "i420",
      bitdepth: 8,
    });
  });

  it.each([
    ["empty path", ""],
    ["a directory path", "/data/clips/"],
    ["2-digit size", "tiny_64x64.yuv"],
  ])("%s falls back to 1920x1080", (_n, path) => {
    expect(autoDetect(path)).toMatchObject({ width: 1920, height: 1080 });
  });

  it.each([
    ["clip_352_288.yuv", 352, 288],
    ["CLIP_3840X2160.YUV", 3840, 2160],
    ["C:\\caps\\ref_720x480.yuv", 720, 480],
    ["/a_1280x720/ref_640x360.yuv", 640, 360],
  ])("%s -> %ix%i", (path, w, h) => {
    expect(autoDetect(path)).toMatchObject({ width: w, height: h });
  });

  it.each([
    ["ref_nv21.yuv", "nv21"],
    ["ref_NV12.yuv", "nv12"],
    ["ref_444.yuv", "i444"],
    ["ref_422.yuv", "i422"],
    ["ref_420.yuv", "i420"],
    // precedence: nv21 > nv12 > 444 > 422 > 420
    ["ref_nv12_nv21.yuv", "nv21"],
    ["ref_422_nv12.yuv", "nv12"],
    ["ref_420_444.yuv", "i444"],
    ["ref_420_422.yuv", "i422"],
  ])("%s -> %s", (path, format) => {
    expect(autoDetect(path).format).toBe(format);
  });

  it("only the file name is read, not the directories", () => {
    expect(autoDetect("/nv12_10bit/ref.yuv")).toMatchObject({
      format: "i420",
      bitdepth: 8,
    });
  });
});

function mount(path = "/clips/ref_16x8_nv12.yuv") {
  const onConfirm = vi.fn();
  const onCancel = vi.fn();
  const utils = render(
    <LoadDebugYuvDialog
      filePath={path}
      onConfirm={onConfirm}
      onCancel={onCancel}
    />,
  );
  return { ...utils, onConfirm, onCancel };
}

const kb = (bytes: number) => `~${(bytes / 1024).toFixed(0)} KB / frame`;

describe("LoadDebugYuvDialog", () => {
  it("shows only the file name, the full path in its title", () => {
    mount("C:\\clips\\ref_1280x720.yuv");
    const name = screen.getByText("ref_1280x720.yuv");
    expect(name).toHaveAttribute("title", "C:\\clips\\ref_1280x720.yuv");
  });

  it("Load sends the detected values when nothing is changed", () => {
    const { onConfirm } = mount("/c/ref_1280x720_422_10bit.yuv");
    fireEvent.click(screen.getByRole("button", { name: "Load" }));
    expect(onConfirm).toHaveBeenCalledWith({
      width: 1280,
      height: 720,
      format: "i422",
      bitdepth: 10,
    });
  });

  it.each([
    ["0", 1],
    ["-20", 1],
    ["", 1],
    ["1", 1],
    ["16384", 16384],
  ])("width %j is sent as %i", (raw, expected) => {
    const { onConfirm } = mount("/c/ref_1280x720.yuv");
    fireEvent.change(screen.getByLabelText("Width"), {
      target: { value: raw },
    });
    fireEvent.click(screen.getByRole("button", { name: "Load" }));
    expect(onConfirm.mock.calls[0][0].width).toBe(expected);
  });

  it.each([
    ["16385", MAX_YUV_DIMENSION],
    ["99999", MAX_YUV_DIMENSION],
    ["1e9", 1],
  ])("width %j over the input max is sent as %i (#899)", (raw, expected) => {
    const { onConfirm } = mount("/c/ref_1280x720.yuv");
    fireEvent.change(screen.getByLabelText("Width"), {
      target: { value: raw },
    });
    fireEvent.click(screen.getByRole("button", { name: "Load" }));
    expect(onConfirm.mock.calls[0][0].width).toBe(expected);
  });

  it("height is capped at the input max too, and both inputs show that max (#899)", () => {
    const { onConfirm } = mount("/c/ref_1280x720.yuv");
    for (const label of ["Width", "Height"]) {
      expect(screen.getByLabelText(label)).toHaveAttribute(
        "max",
        String(MAX_YUV_DIMENSION),
      );
    }
    fireEvent.change(screen.getByLabelText("Height"), {
      target: { value: "20000" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Load" }));
    expect(onConfirm.mock.calls[0][0].height).toBe(MAX_YUV_DIMENSION);
  });

  it("height is clamped the same way", () => {
    const { onConfirm } = mount("/c/ref_1280x720.yuv");
    fireEvent.change(screen.getByLabelText("Height"), {
      target: { value: "-1" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Load" }));
    expect(onConfirm.mock.calls[0][0].height).toBe(1);
  });

  it("the size hint follows the size, format and bit depth", () => {
    mount("/c/ref_1280x720.yuv");
    expect(
      screen.getByText(kb(rawYuvFrameBytes(1280, 720, "420", 8))),
    ).toBeInTheDocument();
    const [formatSelect, depthSelect] = screen.getAllByRole("combobox");
    fireEvent.change(formatSelect, { target: { value: "i444" } });
    expect(
      screen.getByText(kb(rawYuvFrameBytes(1280, 720, "444", 8))),
    ).toBeInTheDocument();
    fireEvent.change(depthSelect, { target: { value: "16" } });
    expect(
      screen.getByText(kb(rawYuvFrameBytes(1280, 720, "444", 16))),
    ).toBeInTheDocument();
    fireEvent.change(screen.getByLabelText("Width"), {
      target: { value: "1" },
    });
    fireEvent.change(screen.getByLabelText("Height"), {
      target: { value: "1" },
    });
    // 1x1 4:4:4 16-bit = 6 bytes, rounds to 0 KB but is still shown
    expect(screen.getByText("~0 KB / frame")).toBeInTheDocument();
  });

  it("Load sends the changed format and bit depth", () => {
    const { onConfirm } = mount("/c/ref_1280x720.yuv");
    const [formatSelect, depthSelect] = screen.getAllByRole("combobox");
    fireEvent.change(formatSelect, { target: { value: "nv21" } });
    fireEvent.change(depthSelect, { target: { value: "12" } });
    fireEvent.click(screen.getByRole("button", { name: "Load" }));
    expect(onConfirm).toHaveBeenCalledWith({
      width: 1280,
      height: 720,
      format: "nv21",
      bitdepth: 12,
    });
  });

  it("Cancel and the backdrop cancel; clicks inside the dialog do not", () => {
    const { onCancel, onConfirm, container } = mount();
    fireEvent.click(screen.getByRole("dialog"));
    expect(onCancel).not.toHaveBeenCalled();
    fireEvent.click(container.querySelector(".yuv-diff-dialog-overlay")!);
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(onCancel).toHaveBeenCalledTimes(2);
    expect(onConfirm).not.toHaveBeenCalled();
  });
});
