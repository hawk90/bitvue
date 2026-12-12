/**
 * utils/errorHandling.ts: BitvueError, message-based classification in parseError (equivalence
 * classes of messages, first-match order), error injection through withErrorHandling (Error,
 * string, undefined, circular object, nested cause), user-friendly text and recovery strategy for
 * every error type.
 */
import { describe, it, expect, vi } from "vitest";
import {
  BitvueError,
  BitvueErrorType,
  RecoveryStrategy,
  createErrorContext,
  getRecoveryStrategy,
  logError,
  parseError,
  withErrorHandling,
  type ErrorContext,
} from "@/utils/errorHandling";

const ctx: ErrorContext = { operation: "openFile", filePath: "/a.ivf" };

describe("BitvueError", () => {
  it("is an Error with its name, type and context; recoverable by default", () => {
    const e = new BitvueError(BitvueErrorType.CacheError, "m", ctx);
    expect(e).toBeInstanceOf(Error);
    expect(e.name).toBe("BitvueError");
    expect(e.message).toBe("m");
    expect(e.isRecoverable).toBe(true);
    expect(e.originalError).toBeUndefined();
    expect(e.getErrorCode()).toBe("CACHE_ERROR_openFile");
  });
});

describe("toUserFriendly", () => {
  const TYPES = Object.values(BitvueErrorType);

  it.each(TYPES)(
    "%s has a title, message, suggestion and its error code",
    (t) => {
      const e = new BitvueError(t, "raw", ctx);
      const u = e.toUserFriendly();
      expect(u.title).toMatch(/\S/);
      expect(u.message).toMatch(/\S/);
      expect(u.suggestion).toMatch(/\S/);
      expect(u.errorCode).toBe(`${t}_openFile`);
    },
  );

  it("titles are distinct across types", () => {
    const titles = TYPES.map(
      (t) => new BitvueError(t, "", ctx).toUserFriendly().title,
    );
    expect(new Set(titles).size).toBe(TYPES.length);
  });

  it("puts the file path / frame index / total frames in, or 'unknown' when absent", () => {
    const op = { operation: "op" };
    const msg = (t: BitvueErrorType, c: ErrorContext) =>
      new BitvueError(t, "", c).toUserFriendly();
    expect(msg(BitvueErrorType.FileNotFound, ctx).message).toContain(
      '"/a.ivf"',
    );
    expect(msg(BitvueErrorType.FileNotFound, op).message).toContain(
      '"unknown"',
    );
    expect(
      msg(BitvueErrorType.FrameDecodeError, { ...op, frameIndex: 0 }).message,
    ).toBe("Failed to decode frame 0.");
    expect(msg(BitvueErrorType.FrameDecodeError, op).message).toBe(
      "Failed to decode frame unknown.",
    );
    expect(
      msg(BitvueErrorType.FrameCorrupted, { ...op, frameIndex: 7 }).message,
    ).toContain("Frame 7");
    expect(
      msg(BitvueErrorType.FrameIndexError, {
        ...op,
        additionalInfo: { totalFrames: 0 },
      }).suggestion,
    ).toContain("has 0 frames");
    expect(msg(BitvueErrorType.FrameIndexError, op).suggestion).toContain(
      "has unknown frames",
    );
  });

  it("Unknown shows the raw message, or a fallback for an empty one", () => {
    const op = { operation: "op" };
    expect(
      new BitvueError(BitvueErrorType.Unknown, "raw", op).toUserFriendly()
        .message,
    ).toBe("raw");
    expect(
      new BitvueError(BitvueErrorType.Unknown, "", op).toUserFriendly().message,
    ).toBe("An unexpected error occurred.");
  });

  it("format and codec errors are the unrecoverable ones", () => {
    const unrecoverable = TYPES.filter(
      (t) => !new BitvueError(t, "", ctx).toUserFriendly().isRecoverable,
    );
    expect(unrecoverable.sort()).toEqual(
      [BitvueErrorType.InvalidFormat, BitvueErrorType.UnsupportedCodec].sort(),
    );
  });
});

describe("parseError — message classes", () => {
  it.each([
    ["File not found", BitvueErrorType.FileNotFound, true],
    ["ENOENT: no such file or directory", BitvueErrorType.FileNotFound, true],
    ["Permission denied", BitvueErrorType.FileReadError, false],
    ["ACCESS DENIED by policy", BitvueErrorType.FileReadError, false],
    ["out of memory", BitvueErrorType.OutOfMemory, true],
    ["Allocation failed", BitvueErrorType.OutOfMemory, true],
    ["failed to decode frame", BitvueErrorType.FrameDecodeError, true],
    ["Corrupt OBU", BitvueErrorType.FrameDecodeError, true],
    ["something else", BitvueErrorType.Unknown, true],
    ["", BitvueErrorType.Unknown, true],
  ])("%j -> %s (recoverable %s)", (message, type, recoverable) => {
    const original = new Error(message);
    const e = parseError(original, ctx);
    expect(e.type).toBe(type);
    expect(e.isRecoverable).toBe(recoverable);
    expect(e.originalError).toBe(original);
    expect(e.context).toBe(ctx);
  });

  it("permission errors get a fixed message instead of the raw one", () => {
    expect(parseError(new Error("permission: /etc/x"), ctx).message).toBe(
      "Permission denied accessing the file.",
    );
  });

  it("the first matching class wins (not found before memory before decode)", () => {
    expect(parseError(new Error("decoder memory not found"), ctx).type).toBe(
      BitvueErrorType.FileNotFound,
    );
    expect(parseError(new Error("decode: memory"), ctx).type).toBe(
      BitvueErrorType.OutOfMemory,
    );
  });

  it("returns a BitvueError unchanged", () => {
    const e = new BitvueError(BitvueErrorType.RenderError, "r", ctx);
    expect(parseError(e, { operation: "other" })).toBe(e);
  });

  it.each([
    ["a string", "not found", "not found"],
    ["undefined", undefined, "undefined"],
    ["null", null, "null"],
    ["a number", 404, "404"],
  ])(
    "%s is Unknown with String(value) as message, never classified",
    (_n, v, m) => {
      const e = parseError(v, ctx);
      expect(e.type).toBe(BitvueErrorType.Unknown);
      expect(e.message).toBe(m);
      expect(e.originalError).toBeUndefined();
    },
  );

  it("a circular plain object does not throw", () => {
    const circ: Record<string, unknown> = {};
    circ.self = circ;
    expect(parseError(circ, ctx).message).toBe("[object Object]");
  });

  it("an Error with a nested cause is classified by its own message only", () => {
    const e = Object.assign(new Error("wrapper"), {
      cause: new Error("not found"),
    });
    expect(parseError(e, ctx).type).toBe(BitvueErrorType.Unknown);
  });
});

describe("withErrorHandling — injected failures", () => {
  it("passes the arguments and the result through", async () => {
    const fn = vi.fn(async (...args: unknown[]) => args.length);
    const wrapped = withErrorHandling(fn, ctx);
    await expect(wrapped(1, 2, 3)).resolves.toBe(3);
    expect(fn).toHaveBeenCalledWith(1, 2, 3);
  });

  it("rethrows a BitvueError as is", async () => {
    const inner = new BitvueError(BitvueErrorType.CacheError, "c", ctx);
    const wrapped = withErrorHandling(async () => {
      throw inner;
    }, ctx);
    await expect(wrapped()).rejects.toBe(inner);
  });

  it("wraps an Error as Unknown, keeping it as originalError (no classification)", async () => {
    const original = new Error("file not found");
    const wrapped = withErrorHandling(() => Promise.reject(original), ctx);
    const e = await wrapped().catch((x: unknown) => x);
    expect(e).toBeInstanceOf(BitvueError);
    expect((e as BitvueError).type).toBe(BitvueErrorType.Unknown);
    expect((e as BitvueError).originalError).toBe(original);
    expect((e as BitvueError).message).toBe("file not found");
  });

  it.each([
    ["a string", "sidecar exited", "sidecar exited"],
    ["undefined", undefined, "undefined"],
    ["an error-like object", { code: "E", message: "m" }, "[object Object]"],
  ])("wraps %s with String(value) as message", async (_n, thrown, message) => {
    const wrapped = withErrorHandling(() => Promise.reject(thrown), ctx);
    const e = (await wrapped().catch((x: unknown) => x)) as BitvueError;
    expect(e).toBeInstanceOf(BitvueError);
    expect(e.message).toBe(message);
    expect(e.originalError).toBeUndefined();
    expect(e.context).toBe(ctx);
  });
});

describe("getRecoveryStrategy", () => {
  it.each([
    [BitvueErrorType.FileNotFound, RecoveryStrategy.CloseFile],
    [BitvueErrorType.InvalidFormat, RecoveryStrategy.CloseFile],
    [BitvueErrorType.UnsupportedCodec, RecoveryStrategy.CloseFile],
    [BitvueErrorType.FileReadError, RecoveryStrategy.Retry],
    [BitvueErrorType.FrameDecodeError, RecoveryStrategy.Skip],
    [BitvueErrorType.FrameCorrupted, RecoveryStrategy.Skip],
    [BitvueErrorType.OutOfMemory, RecoveryStrategy.ClearCache],
    [BitvueErrorType.CacheError, RecoveryStrategy.ClearCache],
    [BitvueErrorType.RenderError, RecoveryStrategy.Reload],
    [BitvueErrorType.StateError, RecoveryStrategy.Reload],
    [BitvueErrorType.FrameIndexError, RecoveryStrategy.Nothing],
    [BitvueErrorType.AnalysisError, RecoveryStrategy.Nothing],
    [BitvueErrorType.ParseError, RecoveryStrategy.Nothing],
    [BitvueErrorType.Unknown, RecoveryStrategy.Nothing],
  ])("%s -> %s", (type, strategy) => {
    expect(getRecoveryStrategy(new BitvueError(type, "", ctx))).toBe(strategy);
  });
});

describe("createErrorContext / logError", () => {
  it("builds a context with optional info", () => {
    expect(createErrorContext("seek")).toEqual({
      operation: "seek",
      additionalInfo: undefined,
    });
    expect(createErrorContext("seek", { frame: 3 }).additionalInfo).toEqual({
      frame: 3,
    });
  });

  it("logs a BitvueError with its type and operation, anything else as is", () => {
    const spy = vi.spyOn(console, "error").mockImplementation(() => {});
    const e = new BitvueError(BitvueErrorType.ParseError, "p", ctx, false);
    logError(e);
    logError("plain");
    logError(undefined);
    expect(spy.mock.calls[0][0]).toBe("[PARSE_ERROR] openFile:");
    expect(spy.mock.calls[0][1]).toMatchObject({
      message: "p",
      recoverable: false,
    });
    expect(spy.mock.calls[1]).toEqual(["Error:", "plain"]);
    expect(spy.mock.calls[2]).toEqual(["Error:", undefined]);
    spy.mockRestore();
  });
});
