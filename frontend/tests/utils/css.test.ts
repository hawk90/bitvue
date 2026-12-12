/**
 * CSS Utility Tests
 * Tests CSS variable helpers and utility functions
 */

import { describe, it, expect, beforeEach, afterEach } from "vitest";
import {
  getCssVar,
  setCssVar,
  getCssVars,
  parseCssPixels,
  hasCssVar,
} from "@/utils/css";

describe("getCssVar", () => {
  beforeEach(() => {
    // Set up test DOM with CSS variables
    const style = document.createElement("style");
    style.textContent = `
      :root {
        --test-color: #ff0000;
        --test-size: 16px;
        --test-number: 42;
        --empty-var: ;
      }
    `;
    document.head.appendChild(style);
  });

  afterEach(() => {
    // Clean up
    const styles = document.head.querySelectorAll("style");
    styles.forEach((s) => s.remove());
  });

  it("should retrieve CSS variable value", () => {
    const value = getCssVar("--test-color");
    expect(value).toBe("#ff0000");
  });

  // #949: an unset variable must be falsy so `getCssVar(x) || fallback` falls back; it used to
  // return the name itself ("--non-existent"), which canvases then took as a colour.
  it("returns an empty string when the variable is not defined", () => {
    expect(getCssVar("--non-existent")).toBe("");
    expect(getCssVar("--non-existent") || "#fff").toBe("#fff");
  });

  it("returns an empty string when the variable is defined but empty", () => {
    expect(getCssVar("--empty-var")).toBe("");
  });

  it("returns an empty string for a whitespace-only value", () => {
    document.documentElement.style.setProperty("--blank-var", "   ");
    try {
      expect(getCssVar("--blank-var")).toBe("");
      expect(getCssVar("--blank-var", "red")).toBe("red");
    } finally {
      document.documentElement.style.removeProperty("--blank-var");
    }
  });

  it("returns the explicit fallback only when the variable is unset", () => {
    expect(getCssVar("--non-existent", "#123456")).toBe("#123456");
    expect(getCssVar("--test-color", "#123456")).toBe("#ff0000");
  });

  it("trims surrounding whitespace of a set value", () => {
    document.documentElement.style.setProperty("--padded-var", "  blue  ");
    try {
      expect(getCssVar("--padded-var")).toBe("blue");
    } finally {
      document.documentElement.style.removeProperty("--padded-var");
    }
  });

  it("does not resolve a name that is not a custom property", () => {
    expect(getCssVar("")).toBe("");
    expect(getCssVar("", "x")).toBe("x");
  });

  it("returns the fallback without a document (SSR / worker)", () => {
    const saved = globalThis.document;
    // @ts-expect-error -- simulate a context without a DOM
    delete globalThis.document;
    try {
      expect(getCssVar("--test-color")).toBe("");
      expect(getCssVar("--test-color", "#abc")).toBe("#abc");
      expect(getCssVars(["--test-color"])).toEqual({ "--test-color": "" });
    } finally {
      globalThis.document = saved;
    }
  });

  it("should parse numeric CSS variables", () => {
    const value = getCssVar("--test-number");
    expect(value).toBe("42");
  });

  it("should handle CSS variables with units", () => {
    const value = getCssVar("--test-size");
    expect(value).toBe("16px");
  });
});

describe("setCssVar", () => {
  it("should set CSS variable value", () => {
    setCssVar("--test-set", "blue");
    expect(getCssVar("--test-set")).toBe("blue");
  });

  it("should update existing CSS variable", () => {
    setCssVar("--test-update", "red");
    setCssVar("--test-update", "green");
    expect(getCssVar("--test-update")).toBe("green");
  });

  it("should handle empty values", () => {
    setCssVar("--test-empty", "");
    expect(hasCssVar("--test-empty")).toBe(false);
  });
});

describe("getCssVars", () => {
  beforeEach(() => {
    const style = document.createElement("style");
    style.textContent = `
      :root {
        --var1: value1;
        --var2: value2;
        --var3: 123px;
      }
    `;
    document.head.appendChild(style);
  });

  afterEach(() => {
    const styles = document.head.querySelectorAll("style");
    styles.forEach((s) => s.remove());
  });

  it("should get multiple CSS variables", () => {
    const result = getCssVars(["--var1", "--var2", "--var3"]);
    expect(result).toEqual({
      "--var1": "value1",
      "--var2": "value2",
      "--var3": "123px",
    });
  });

  it("maps non-existent variables to an empty string (#949)", () => {
    const result = getCssVars(["--var1", "--non-existent"]);
    expect(result["--var1"]).toBe("value1");
    expect(result["--non-existent"]).toBe("");
  });

  it("should handle empty array", () => {
    const result = getCssVars([]);
    expect(result).toEqual({});
  });
});

describe("parseCssPixels", () => {
  // Note: jsdom doesn't actually render, so offsetHeight returns 0
  // These tests verify the function runs without error and returns a number
  it("should parse px values", () => {
    const result1 = parseCssPixels("16px");
    const result2 = parseCssPixels("1px");
    expect(typeof result1).toBe("number");
    expect(typeof result2).toBe("number");
  });

  it("should parse rem values", () => {
    const result = parseCssPixels("1rem");
    expect(typeof result).toBe("number");
  });

  it("should parse em values", () => {
    const result = parseCssPixels("1em");
    expect(typeof result).toBe("number");
  });

  it("should return 0 for invalid values (jsdom returns 0 for offsetHeight)", () => {
    const result = parseCssPixels("invalid");
    expect(result).toBe(0);
  });

  it("should handle percentage values", () => {
    const result = parseCssPixels("50%");
    expect(typeof result).toBe("number");
  });
});

describe("hasCssVar", () => {
  beforeEach(() => {
    const style = document.createElement("style");
    style.textContent = `
      :root {
        --existing-var: some-value;
      }
    `;
    document.head.appendChild(style);
  });

  afterEach(() => {
    const styles = document.head.querySelectorAll("style");
    styles.forEach((s) => s.remove());
  });

  it("should return true for existing CSS variable", () => {
    expect(hasCssVar("--existing-var")).toBe(true);
  });

  it("should return false for non-existent CSS variable", () => {
    expect(hasCssVar("--non-existent")).toBe(false);
  });

  it("should return false after setting variable to empty", () => {
    setCssVar("--temp-var", "");
    expect(hasCssVar("--temp-var")).toBe(false);
  });
});
