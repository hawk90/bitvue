/**
 * Layout guards for the desktop window (#718 list). jsdom does no layout, so these pin the CSS
 * declarations each fix depends on; the fixes themselves were checked with real screenshots at
 * 1280x800 and 900x600 (see docs/USER_MANUAL.md).
 */
import { describe, it, expect } from "vitest";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { FRONTEND_ROOT, stripCssComments } from "../../test/cssSources";

function css(path: string): string {
  return stripCssComments(readFileSync(join(FRONTEND_ROOT, path), "utf8"));
}

/** Declarations of the rule whose selector list is exactly `selector` (first match). */
function rule(path: string, selector: string): Record<string, string> {
  const text = css(path);
  const re = /([^{}]+)\{([^{}]*)\}/g;
  for (let m = re.exec(text); m; m = re.exec(text)) {
    const sel = m[1].trim().replace(/\s+/g, " ");
    if (sel !== selector) continue;
    const decls: Record<string, string> = {};
    for (const d of m[2].split(";")) {
      const i = d.indexOf(":");
      if (i > 0) decls[d.slice(0, i).trim()] = d.slice(i + 1).trim();
    }
    return decls;
  }
  throw new Error(`${selector} not found in ${path}`);
}

describe("F5 Loop Filter view sits like the other modes (#711)", () => {
  const VIEW = "components/Player/views/DeblockingView.css";
  const PANEL = "components/panels/YuvViewerPanel/YuvViewerPanel.css";

  it("the picture box is the player area's height, black, picture centered", () => {
    expect(rule(PANEL, ".yuv-analysis-view-container")["container-type"]).toBe(
      "size",
    );
    const box = rule(VIEW, ".deblocking-canvas-container");
    expect(box["min-height"]).toBe("100cqh");
    expect(box["place-items"]).toBe("center");
    expect(box.background).toBe(
      rule(PANEL, ".yuv-canvas-container").background,
    );
  });

  it("no card: the view has no padding above the picture and no header rule", () => {
    const view = rule(VIEW, ".deblocking-view");
    expect(view.padding).toBeUndefined();
    expect(view["padding-top"]).toBeUndefined();
    expect(view["border-radius"]).toBeUndefined();
    expect(css(VIEW)).not.toContain(".deblocking-header");
  });
});

describe("Residuals and AV1 Features maps follow the player's fit and zoom (#962)", () => {
  const PANEL = "components/panels/YuvViewerPanel/YuvViewerPanel.css";
  const RES = "components/Player/views/ResidualsView.css";
  const AV1 = "components/Player/views/AV1FeaturesView.css";

  it("each map box is the player area's height, black like the player, map centered", () => {
    for (const [path, sel] of [
      [RES, ".residuals-heatmap-container"],
      [AV1, ".av1-features-visualization"],
    ]) {
      const box = rule(path, sel);
      expect(box["min-height"], sel).toBe("100cqh");
      expect(box["place-items"], sel).toBe("center");
      expect(box.overflow, sel).toBe("hidden");
      expect(box.background, sel).toBe(
        rule(PANEL, ".yuv-canvas-container").background,
      );
    }
    // a dark-theme override used to paint the AV1 map box grey
    expect(css(AV1)).not.toMatch(/data-theme[^{]*\.av1-features-visualization/);
    expect(css(RES)).not.toMatch(
      /data-theme[^{]*\.residuals-heatmap-container/,
    );
  });

  it("the maps are sized by the zoom, not capped by max-width / height:auto", () => {
    for (const [path, sel] of [
      [RES, ".residuals-heatmap"],
      [AV1, ".av1-features-visualization svg"],
    ]) {
      const r = rule(path, sel);
      expect(r["max-width"], sel).toBeUndefined();
      expect(r.height, sel).toBeUndefined();
    }
  });

  it("Residuals: no card, the heatmap is flush (no padding above it)", () => {
    const view = rule(RES, ".residuals-view");
    expect(view.padding).toBeUndefined();
    expect(view["padding-top"]).toBeUndefined();
    expect(view["border-radius"]).toBeUndefined();
  });
});

describe("player toolbar never pushes controls off-screen (#708)", () => {
  const PANEL = "components/panels/YuvViewerPanel/YuvViewerPanel.css";

  it("wraps onto a second row instead of overflowing", () => {
    const bar = rule(PANEL, ".yuv-toolbar");
    expect(bar["flex-wrap"]).toBe("wrap");
    expect(bar.overflow ?? "visible").toBe("visible");
  });

  it("the zoom group is pushed right by its own margin, not by a flex:1 spacer", () => {
    expect(rule(PANEL, ".yuv-toolbar-group--end")["margin-left"]).toBe("auto");
    const tsx = readFileSync(
      join(FRONTEND_ROOT, "components/panels/YuvViewerPanel/index.tsx"),
      "utf8",
    );
    expect(tsx).not.toContain("yuv-toolbar-spacer");
  });
});

describe("A/B compare at the minimum window (#969)", () => {
  const WS = "components/CompareWorkspace/CompareWorkspace.css";
  const CTRL = "components/CompareWorkspace/CompareControls.css";
  const SP = "components/CompareWorkspace/StreamPlayer.css";

  it("the toolbar and each of its groups wrap instead of running off-screen", () => {
    for (const [path, sel] of [
      [WS, ".compare-header"],
      [WS, ".compare-actions"],
      [CTRL, ".compare-controls"],
      [SP, ".stream-player .player-controls"],
    ]) {
      const r = rule(path, sel);
      expect(r["flex-wrap"], sel).toBe("wrap");
      expect(r.overflow ?? "visible", sel).toBe("visible");
    }
    expect(rule(WS, ".compare-actions > button")["white-space"]).toBe("nowrap");
  });

  it("the canvas box fills the player area, so the fit zoom measures the whole area", () => {
    const vp = rule(SP, ".stream-player .player-viewport");
    expect(vp["align-items"]).toBe("stretch");
    expect(vp["min-height"]).toBe("0");
    expect(vp.overflow).toBe("hidden");
  });
});

describe("Syntax Detail tab row in a narrow sidebar (#709)", () => {
  const CSS = "components/panels/SyntaxDetailPanel.css";

  it("compact form hides only the inactive tabs' labels", () => {
    expect(
      rule(
        CSS,
        ".syntax-tabs--compact .syntax-tab:not(.active) .syntax-tab-label",
      ).display,
    ).toBe("none");
    expect(css(CSS)).not.toMatch(/\.syntax-tabs--compact[^{]*\.active[^)]/);
  });
});

/** Rules inside the first `@container (max-width: Npx)` block of a file. */
function containerBlock(path: string): { maxWidth: number; body: string } {
  const text = css(path);
  const m = /@container \(max-width: (\d+)px\) \{([\s\S]*?)\n\}/.exec(text);
  if (!m) throw new Error(`no @container block in ${path}`);
  return { maxWidth: Number(m[1]), body: m[2] };
}

describe("bottom panels at the default window (#716)", () => {
  const INFO = "components/panels/InfoPanel.css";
  const DETAILS = "components/panels/DetailsPanel.css";
  const DIAG = "components/panels/DiagnosticsPanel.css";

  it("INFO: the path is one line, ellipsis at the start, never wider than its column", () => {
    expect(rule(INFO, ".info-panel .info-grid")["grid-template-columns"]).toBe(
      "max-content minmax(0, 1fr)",
    );
    const path = rule(INFO, ".info-panel .info-path");
    expect(path).toMatchObject({
      overflow: "hidden",
      "white-space": "nowrap",
      "text-overflow": "ellipsis",
      direction: "rtl",
    });
    expect(rule(INFO, ".info-panel .info-label")["white-space"]).toBe("nowrap");
  });

  it("INFO and DETAILS: long values take the full width in a narrow panel (190px at 1280)", () => {
    expect(rule(INFO, ".info-panel")["container-type"]).toBe("inline-size");
    expect(rule(DETAILS, ".details-panel")["container-type"]).toBe(
      "inline-size",
    );
    for (const [path, cls] of [
      [INFO, ".info-path"],
      [DETAILS, ".details-refs"],
      [DETAILS, ".details-wrap"],
    ]) {
      const block = containerBlock(path);
      expect(block.maxWidth).toBeGreaterThanOrEqual(190);
      expect(block.body).toContain(cls);
      expect(block.body).toMatch(/grid-column: 1 \/ -1/);
    }
  });

  it("the dead `.info-value:first-child` truncation rule (it never matched) is gone", () => {
    expect(css("components/panels/DockableLayout.css")).not.toContain(
      ".info-value:first-child",
    );
  });

  it("DIAGNOSTICS: the filter buttons wrap instead of running past the edge", () => {
    expect(rule(DIAG, ".diagnostics-filters")["flex-wrap"]).toBe("wrap");
  });
});
