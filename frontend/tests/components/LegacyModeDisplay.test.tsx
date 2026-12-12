/**
 * Legacy modes entered from the Mode menu (Residuals, AV1 Features) are named by the Mode dropdown
 * and the status bar (#979): the dropdown showed `F1 — Coding Flow` and the status bar
 * `overview ()` while the Residuals / AV1 Features view was on screen.
 */
import { describe, it, expect, vi } from "vitest";
import { renderHook, act } from "@testing-library/react";
import { render, screen } from "@/test/test-utils";
import { ModeSelector } from "../YuvViewerPanel/ModeSelector";
import { StatusBar } from "../YuvViewerPanel/StatusBar";
import { ModeProvider, useMode } from "@/contexts/ModeContext";
import {
  type VisualizationMode,
  getMainModesForCodec,
  resolveModeEntry,
  LEGACY_MODE_ENTRIES,
} from "../../utils/codecModeRegistry";

const av1Modes = getMainModesForCodec("AV1");

function statusModeText(mode: VisualizationMode): string {
  const { container } = render(
    <StatusBar
      currentFrameIndex={0}
      totalFrames={12}
      currentMode={mode}
      zoom={1}
      isPlaying={false}
      playbackSpeed={1}
      availableModes={av1Modes}
    />,
  );
  return container.querySelector(".yuv-mode-indicator")!.textContent!.trim();
}

describe("resolveModeEntry", () => {
  it("prefers the codec's own entry", () => {
    expect(resolveModeEntry("coding-flow", av1Modes)).toMatchObject({
      fKey: 1,
      label: "Coding Flow",
    });
  });

  it.each([
    ["residuals", "Residuals"],
    ["av1-features", "AV1 Features"],
    ["deblocking", "Deblocking"],
    ["overview", "Overview"],
  ] as const)("names legacy mode %s as %s, with no F-key", (mode, label) => {
    expect(resolveModeEntry(mode, av1Modes)).toMatchObject({
      fKey: null,
      label,
    });
  });

  it("returns null for a mode neither the codec nor the legacy list has", () => {
    // SAO is HEVC/VVC only.
    expect(resolveModeEntry("sao", av1Modes)).toBeNull();
    expect(resolveModeEntry("residuals", [])).toMatchObject({
      label: "Residuals",
    });
  });

  it("no legacy entry shadows an AV1 mode", () => {
    for (const legacy of LEGACY_MODE_ENTRIES) {
      expect(av1Modes.map((m) => m.mode)).not.toContain(legacy.mode);
    }
  });
});

describe("ModeSelector names the legacy mode (#979)", () => {
  it.each([
    ["residuals", "Residuals"],
    ["av1-features", "AV1 Features"],
  ] as const)("%s: selected option is %s, not F1", (mode, label) => {
    render(
      <ModeSelector
        currentMode={mode}
        onModeChange={vi.fn()}
        availableModes={av1Modes}
      />,
    );
    const select = screen.getByRole("combobox") as HTMLSelectElement;
    expect(select.value).toBe(mode);
    expect(select.selectedOptions[0]!.textContent).toBe(label);
    // The codec's own modes are all still offered, plus exactly one extra option.
    expect(select.options).toHaveLength(av1Modes.length + 1);
  });

  it("a codec mode adds no extra option", () => {
    render(
      <ModeSelector
        currentMode="prediction"
        onModeChange={vi.fn()}
        availableModes={av1Modes}
      />,
    );
    const select = screen.getByRole("combobox") as HTMLSelectElement;
    expect(select.value).toBe("prediction");
    expect(select.options).toHaveLength(av1Modes.length);
  });

  it("a mode outside both lists still falls back to the first codec mode", () => {
    render(
      <ModeSelector
        currentMode="sao"
        onModeChange={vi.fn()}
        availableModes={av1Modes}
      />,
    );
    const select = screen.getByRole("combobox") as HTMLSelectElement;
    expect(select.value).toBe(av1Modes[0]!.mode);
    expect(select.options).toHaveLength(av1Modes.length);
  });
});

describe("StatusBar names the legacy mode (#979)", () => {
  it.each([
    ["residuals", "residuals"],
    ["av1-features", "av1 features"],
    ["coding-flow", "coding flow (F1)"],
    ["cdef-filter", "cdef filter (F6)"],
    // Neither list: the generic name, without the empty `()` it used to print.
    ["sao", "overview"],
  ] as const)("%s -> %s", (mode, text) => {
    expect(statusModeText(mode)).toBe(text);
  });
});

describe("mode state through the legacy modes", () => {
  const wrapper = ({ children }: { children: React.ReactNode }) => (
    <ModeProvider>{children}</ModeProvider>
  );

  it("AV1: F1 -> Residuals -> AV1 Features -> F2, and an unknown mode is ignored", () => {
    const { result } = renderHook(() => useMode(), { wrapper });
    act(() => result.current.setActiveCodec("AV1"));
    act(() => result.current.setMode("coding-flow"));
    expect(result.current.currentMode).toBe("coding-flow");
    act(() => result.current.setMode("residuals"));
    expect(result.current.currentMode).toBe("residuals");
    act(() => result.current.setMode("av1-features"));
    expect(result.current.currentMode).toBe("av1-features");
    act(() => result.current.setMode("sao"));
    expect(result.current.currentMode).toBe("av1-features");
    act(() => result.current.setMode("prediction"));
    expect(result.current.currentMode).toBe("prediction");
  });

  it("switching codec from a legacy mode resets to the new codec's first mode", () => {
    const { result } = renderHook(() => useMode(), { wrapper });
    act(() => result.current.setActiveCodec("AV1"));
    act(() => result.current.setMode("residuals"));
    act(() => result.current.setActiveCodec("HEVC"));
    expect(result.current.currentMode).toBe(
      getMainModesForCodec("HEVC")[0]!.mode,
    );
  });
});
