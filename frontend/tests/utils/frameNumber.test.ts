/**
 * Frame numbers shown and typed in the UI are 0-based frame indices (#706).
 */
import { describe, it, expect } from "vitest";
import {
  formatFrameNumber,
  formatFramePosition,
  lastFrameNumber,
  parseFrameNumber,
} from "@/utils/frameNumber";

describe("formatFrameNumber", () => {
  it.each([
    [0, "0"],
    [6, "6"],
    [9999, "9999"],
  ])("index %i reads %j (no +1)", (index, text) => {
    expect(formatFrameNumber(index)).toBe(text);
  });
});

describe("formatFramePosition", () => {
  it.each([
    [0, 12, "0 / 12"],
    [6, 12, "6 / 12"],
    [11, 12, "11 / 12"],
    [0, 1, "0 / 1"],
    [0, 0, "0 / 0"],
  ])("index %i of %i frames reads %j", (index, total, text) => {
    expect(formatFramePosition(index, total)).toBe(text);
  });
});

describe("lastFrameNumber", () => {
  it.each([
    [12, 11],
    [1, 0],
    [0, 0],
  ])("%i frames -> last number %i", (total, last) => {
    expect(lastFrameNumber(total)).toBe(last);
  });
});

describe("parseFrameNumber", () => {
  it("accepts the first and the last frame (boundaries)", () => {
    expect(parseFrameNumber("0", 12)).toBe(0);
    expect(parseFrameNumber("11", 12)).toBe(11);
  });

  it("rejects one past the last frame (the old 1-based last number)", () => {
    expect(parseFrameNumber("12", 12)).toBeNull();
  });

  it("accepts surrounding whitespace and leading zeros", () => {
    expect(parseFrameNumber("  6 ", 12)).toBe(6);
    expect(parseFrameNumber("007", 12)).toBe(7);
  });

  it.each([
    "",
    " ",
    "-1",
    "-0",
    "+3",
    "2.5",
    "1e1",
    "0x3",
    "abc",
    "6a",
    "Infinity",
    "NaN",
  ])("rejects %j", (text) => {
    expect(parseFrameNumber(text, 12)).toBeNull();
  });

  it("rejects every number for an empty stream", () => {
    expect(parseFrameNumber("0", 0)).toBeNull();
  });

  it("only frame 0 exists in a one-frame stream", () => {
    expect(parseFrameNumber("0", 1)).toBe(0);
    expect(parseFrameNumber("1", 1)).toBeNull();
  });

  it("rejects a number too large for a double without wrapping into range", () => {
    expect(parseFrameNumber("9".repeat(400), 12)).toBeNull();
  });

  it("round-trips: every shown number parses back to the same index", () => {
    for (const total of [1, 2, 12, 257]) {
      for (let index = 0; index < total; index++) {
        expect(parseFrameNumber(formatFrameNumber(index), total)).toBe(index);
      }
      expect(
        parseFrameNumber(formatFrameNumber(lastFrameNumber(total) + 1), total),
      ).toBeNull();
    }
  });
});
