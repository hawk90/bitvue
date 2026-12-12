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
