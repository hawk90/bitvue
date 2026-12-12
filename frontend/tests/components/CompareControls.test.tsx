/**
 * CompareControls sync button icon (#978): each sync mode shows a real codicon glyph, not its icon
 * name as text (`unlink Sync: Off`).
 */
import { describe, it, expect, vi } from "vitest";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { render, screen, fireEvent } from "@testing-library/react";
import CompareControls from "../../components/CompareWorkspace/CompareControls";
import {
  SyncMode,
  AlignmentMethod,
  AlignmentConfidence,
} from "../../types/video";

const codiconCss = readFileSync(
  resolve(__dirname, "../../node_modules/@vscode/codicons/dist/codicon.css"),
  "utf8",
);

function renderControls(
  syncMode: SyncMode,
  onSyncModeChange = vi.fn(),
): ReturnType<typeof render> {
  return render(
    <CompareControls
      syncMode={syncMode}
      manualOffset={0}
      onSyncModeChange={onSyncModeChange}
      onOffsetChange={vi.fn()}
      alignmentInfo={{
        method: AlignmentMethod.PtsExact,
        confidence: AlignmentConfidence.High,
        gapPercentage: 0,
      }}
    />,
  );
}

describe("CompareControls sync icon (#978)", () => {
  it.each([SyncMode.Off, SyncMode.Playhead, SyncMode.Full])(
    "%s: the button text is only the label, the icon is a codicon glyph that exists",
    (mode) => {
      const { container } = renderControls(mode);
      const button = screen.getByRole("button", { name: `Sync: ${mode}` });
      expect(button.textContent).toBe(`Sync: ${mode}`);
      const icon = container.querySelector(".sync-icon")!;
      expect(icon.textContent).toBe("");
      expect(icon.getAttribute("aria-hidden")).toBe("true");
      const glyphs = [...icon.classList].filter(
        (c) => c.startsWith("codicon-") && c !== "codicon",
      );
      expect(icon.classList.contains("codicon")).toBe(true);
      expect(glyphs).toHaveLength(1);
      // The class must map to a glyph in the installed codicon font, or it renders as nothing.
      expect(codiconCss).toContain(`.${glyphs[0]}:before`);
    },
  );

  it("each mode has its own glyph", () => {
    const glyph = (mode: SyncMode) => {
      const { container, unmount } = renderControls(mode);
      const cls = [...container.querySelector(".sync-icon")!.classList].find(
        (c) => c.startsWith("codicon-"),
      );
      unmount();
      return cls;
    };
    const all = [SyncMode.Off, SyncMode.Playhead, SyncMode.Full].map(glyph);
    expect(new Set(all).size).toBe(3);
  });

  it("clicking cycles Off -> Playhead -> Full -> Off", () => {
    const onChange = vi.fn();
    const { rerender } = renderControls(SyncMode.Off, onChange);
    fireEvent.click(screen.getByRole("button", { name: "Sync: Off" }));
    expect(onChange).toHaveBeenLastCalledWith(SyncMode.Playhead);
    rerender(
      <CompareControls
        syncMode={SyncMode.Full}
        manualOffset={0}
        onSyncModeChange={onChange}
        onOffsetChange={vi.fn()}
        alignmentInfo={{
          method: AlignmentMethod.PtsExact,
          confidence: AlignmentConfidence.High,
          gapPercentage: 0,
        }}
      />,
    );
    fireEvent.click(screen.getByRole("button", { name: "Sync: Full" }));
    expect(onChange).toHaveBeenLastCalledWith(SyncMode.Off);
  });
});
