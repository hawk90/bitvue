/**
 * Panels that must follow the light/dark theme paint with theme tokens, not literal colours (#947,
 * DeblockingView's stat cards):
 * a literal `rgb(37 37 38 / 95%)` header or `#2d2d2d` card stays dark in the light theme. Literals
 * are allowed only as a `var(--token, fallback)` fallback.
 */
import { describe, it, expect } from "vitest";
import { readSources, stripCssComments } from "../../test/cssSources";

/** File -> literal colours it may keep (`selector -> prop`): the player picture area is black
 *  in both themes. */
const THEMED_FILES: Record<string, string[]> = {
  "components/panels/DockableLayout.css": [],
  "components/panels/BitrateGraphPanel.css": [],
  "components/Player/views/DeblockingView.css": [
    ".deblocking-canvas-container -> background: #000",
  ],
};

const COLOR_PROPS =
  /^(color|background|background-color|border|border-(top|right|bottom|left)|border-color|box-shadow|fill|stroke)$/;

/** `selector -> prop: value` for each colour declaration whose value has a literal colour. */
function literalColours(css: string): string[] {
  const out: string[] = [];
  for (const rule of stripCssComments(css).matchAll(/([^{}]+)\{([^{}]*)\}/g)) {
    const selector = rule[1].trim();
    for (const decl of rule[2].matchAll(/([\w-]+)\s*:\s*([^;]+);/g)) {
      if (!COLOR_PROPS.test(decl[1])) continue;
      // Drop `var(--x, fallback)` fallbacks, then look for a literal colour.
      let value = decl[2];
      let prev;
      do {
        prev = value;
        value = value.replace(
          /var\(\s*--[\w-]+\s*(,[^()]*(\([^()]*\))?[^()]*)?\)/g,
          "",
        );
      } while (value !== prev);
      if (/#[0-9a-f]{3,8}\b|rgba?\(|hsla?\(|\b(white|black)\b/i.test(value)) {
        out.push(`${selector} -> ${decl[1]}: ${decl[2].trim()}`);
      }
    }
  }
  return out;
}

const sources = readSources([".css"]);

describe("literalColours (the lint itself)", () => {
  it("flags literals and ignores var() fallbacks and tokens", () => {
    expect(
      literalColours(`
        .a { background: rgb(37 37 38 / 95%); color: var(--text-primary); }
        .b { border: 1px solid var(--border, #3c3c3c); color: #fff; }
        .c { box-shadow: 0 0 0 1px var(--x, rgb(0 0 0 / 10%)); fill: white; }
        /* .d { color: #000; } */
        .e { padding: 4px; color: transparent; }
      `),
    ).toEqual([
      ".a -> background: rgb(37 37 38 / 95%)",
      ".b -> color: #fff",
      ".c -> fill: white",
    ]);
  });
});

describe("themed panel CSS uses tokens (#947)", () => {
  it.each(Object.entries(THEMED_FILES))(
    "%s has no literal colour",
    (path, allowed) => {
      const file = sources.find((f) => f.path === path);
      expect(file, path).toBeDefined();
      expect(literalColours(file!.text)).toEqual(allowed);
    },
  );
});

/** Rules inside a file that still has intentional literals (the black picture area, the red
 *  error overlay): the player toolbar controls, status bar and hover tooltip follow the theme
 *  (#960 -- they stayed dark in the light theme). */
const THEMED_RULES: Record<string, string[]> = {
  "components/panels/YuvViewerPanel/YuvViewerPanel.css": [
    ".yuv-toolbar button:hover:not(:disabled)",
    ".yuv-frame-input",
    ".yuv-frame-input:hover",
    ".yuv-frame-input:focus",
    ".yuv-speed-select",
    ".yuv-speed-select:hover",
    ".yuv-speed-select option",
    ".yuv-mode-select",
    ".yuv-mode-select:hover",
    ".yuv-mode-select option",
    ".yuv-loading-overlay",
    ".yuv-status-bar,\n.yuv-status",
    ".yuv-mode-indicator",
    ".player-pixel-tooltip",
    ".player-pixel-tooltip-overlays",
  ],
};

describe("themed player rules use tokens (#960)", () => {
  for (const [path, selectors] of Object.entries(THEMED_RULES)) {
    const file = sources.find((f) => f.path === path);
    it(`${path} exists and has every listed rule`, () => {
      expect(file, path).toBeDefined();
      const present = Array.from(
        stripCssComments(file!.text).matchAll(/([^{}]+)\{/g),
        (m) => m[1].trim(),
      );
      for (const selector of selectors) expect(present).toContain(selector);
    });
    it.each(selectors)(`${path}: %s has no literal colour`, (selector) => {
      const hits = literalColours(file!.text).filter(
        (hit) => hit.split(" -> ")[0] === selector,
      );
      // Focus rings keep the accent-blue literal shadow; that is not a surface colour.
      expect(hits.filter((h) => !/box-shadow: 0 0 0 3px/.test(h))).toEqual([]);
    });
  }
});

describe("native controls follow the theme (#960)", () => {
  it("index.css switches color-scheme to light for the light theme", () => {
    const css = stripCssComments(
      sources.find((f) => f.path === "index.css")!.text,
    );
    expect(css).toMatch(
      /:root\[data-theme="light"\]\s*\{[^}]*color-scheme:\s*light;/,
    );
  });
});

describe("compare player frame badge is readable in both themes (#977)", () => {
  const css = stripCssComments(
    sources.find(
      (f) => f.path === "components/CompareWorkspace/StreamPlayer.css",
    )!.text,
  );
  const body = (selector: string) => {
    const escaped = selector.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
    const m = new RegExp(`(^|\\})\\s*${escaped}\\s*\\{([^}]*)\\}`).exec(css);
    expect(m, selector).not.toBeNull();
    return m![2];
  };

  it("the badge is a tooltip-coloured chip, not the theme's translucent overlay with page text", () => {
    const badge = body(".frame-overlay");
    expect(badge).toMatch(/background:\s*var\(--bg-tooltip\);/);
    expect(badge).toMatch(/color:\s*var\(--text-tooltip\);/);
    expect(badge).not.toMatch(/--bg-overlay/);
  });

  it("the size text uses the tooltip text colour, not the page's secondary text", () => {
    const size = body(".frame-overlay .frame-size");
    expect(size).toMatch(/color:\s*var\(--text-tooltip\);/);
    expect(size).not.toMatch(/--text-secondary/);
  });

  it("--bg-tooltip stays dark in the light theme (what the badge relies on)", () => {
    const colors = sources.find((f) => f.path === "theme/colors.css")!.text;
    const light = /\[data-theme="light"\][^{]*\{([\s\S]*?)\n\}/.exec(
      stripCssComments(colors),
    );
    expect(light).not.toBeNull();
    const m = /--bg-tooltip:\s*rgb\((\d+) (\d+) (\d+)/.exec(light![1]);
    expect(m).not.toBeNull();
    expect(Math.max(+m![1], +m![2], +m![3])).toBeLessThan(64);
  });
});
