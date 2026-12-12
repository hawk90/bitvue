/**
 * errors/appError.ts: the AppError type guard, factories, UI/log formatting, and conversion of
 * whatever was thrown (Error, string, undefined, null, a circular object, a sidecar-style error
 * object) into an AppError. safe/safeAsync are checked with injected throws and rejections.
 */
import { describe, it, expect, vi } from "vitest";
import appErrorDefault, {
  ErrorCategory,
  getCategoryDisplayName,
  getCategoryIcon,
  isAppError,
  createError,
  validationError,
  notFoundError,
  permissionError,
  parseError,
  ioError,
  codecError,
  internalError,
  invalidPathError,
  fileNotFoundError,
  invalidFrameIndexError,
  invalidByteRangeError,
  parseFailureError,
  unsupportedCodecError,
  decodeFailureError,
  formatErrorForUI,
  formatErrorForNotification,
  formatErrorForLogging,
  jsErrorToAppError,
  fetchErrorToAppError,
  unknownToAppError,
  ok,
  err,
  safe,
  safeAsync,
  getErrorInfo,
  logError,
  handleAndDisplayError,
  ValidationCodes,
  NotFoundCodes,
  ParseCodes,
  CodecCodes,
  type AppError,
} from "@/errors/appError";

const ALL_CATEGORIES = Object.values(ErrorCategory);

describe("category tables", () => {
  it("every category has a display name, an icon and its own help line", () => {
    const helps = new Set<string>();
    for (const c of ALL_CATEGORIES) {
      expect(getCategoryDisplayName(c)).toMatch(/\S/);
      expect(getCategoryIcon(c)).toMatch(/\S/);
      const ui = formatErrorForUI(createError(c, "X", "msg"));
      const help = ui.split("\n\n💡 ")[1];
      expect(help).toBeTruthy();
      helps.add(help);
    }
    expect(helps.size).toBe(ALL_CATEGORIES.length);
  });

  it("display names are distinct", () => {
    const names = ALL_CATEGORIES.map(getCategoryDisplayName);
    expect(new Set(names).size).toBe(names.length);
  });
});

describe("isAppError", () => {
  it.each([
    ["null", null],
    ["undefined", undefined],
    ["string", "boom"],
    ["number", 42],
    ["Error", new Error("x")],
    ["missing code", { category: "IO", message: "m" }],
    ["numeric code", { category: "IO", code: 1, message: "m" }],
    ["missing message", { category: "IO", code: "c" }],
    ["array", []],
  ])("rejects %s", (_n, v) => {
    expect(isAppError(v)).toBe(false);
  });

  it("accepts the three string fields, extra fields allowed", () => {
    expect(
      isAppError({ category: "IO", code: "c", message: "m", extra: 1 }),
    ).toBe(true);
    expect(isAppError(createError(ErrorCategory.Io, "c", "m"))).toBe(true);
  });
});

describe("factories", () => {
  it.each([
    [validationError, ErrorCategory.Validation],
    [notFoundError, ErrorCategory.NotFound],
    [permissionError, ErrorCategory.Permission],
    [parseError, ErrorCategory.Parse],
    [ioError, ErrorCategory.Io],
    [codecError, ErrorCategory.Codec],
    [internalError, ErrorCategory.Internal],
  ] as const)("%o sets its category", (factory, category) => {
    const e = factory("C1", "message", "details");
    expect(e).toEqual({
      category,
      code: "C1",
      message: "message",
      details: "details",
    });
  });

  it("leaves details out when absent or empty", () => {
    expect("details" in createError(ErrorCategory.Io, "c", "m")).toBe(false);
    expect("details" in createError(ErrorCategory.Io, "c", "m", "")).toBe(
      false,
    );
  });

  it("convenience creators carry the codes and the values in the message", () => {
    expect(invalidPathError("/a b", "has a space")).toEqual({
      category: ErrorCategory.Validation,
      code: ValidationCodes.INVALID_PATH,
      message: "Invalid file path: has a space",
      details: "Path: /a b",
    });
    expect(fileNotFoundError("/x.ivf")).toMatchObject({
      code: NotFoundCodes.FILE_NOT_FOUND,
      message: "File not found: /x.ivf",
    });
    expect(invalidFrameIndexError(-1, 0).message).toBe(
      "Frame index -1 is out of range (max: 0)",
    );
    expect(invalidByteRangeError(10, 5, 0)).toMatchObject({
      code: ValidationCodes.INVALID_RANGE,
      message: "Invalid byte range: 10-5 (file size: 0)",
    });
    expect(parseFailureError("AV1", "obu 3")).toMatchObject({
      category: ErrorCategory.Parse,
      code: ParseCodes.INVALID_SYNTAX,
      details: "obu 3",
    });
    expect(unsupportedCodecError("")).toMatchObject({
      code: CodecCodes.UNSUPPORTED_CODEC,
      message: "Unsupported codec: ",
    });
    expect(decodeFailureError(0, "ref missing")).toMatchObject({
      code: CodecCodes.DECODE_FAILED,
      message: "Failed to decode frame 0",
      details: "ref missing",
    });
  });
});

describe("formatting", () => {
  const e: AppError = {
    category: ErrorCategory.Codec,
    code: "CODEC_003",
    message: "bad",
    details: "d",
    stack: "s",
  };

  it("UI text: icon + name, blank line, message, help", () => {
    const ui = formatErrorForUI(e);
    expect(ui.startsWith("🎬 Codec Error\n\nbad\n\n💡 ")).toBe(true);
  });

  it("notification is icon + message only", () => {
    expect(formatErrorForNotification(e)).toBe("🎬 bad");
  });

  it("log line includes details and stack only when present", () => {
    expect(formatErrorForLogging(e)).toBe(
      "[CODEC:CODEC_003] | bad | Details: d | Stack: s",
    );
    expect(
      formatErrorForLogging({
        category: ErrorCategory.Io,
        code: "c",
        message: "m",
      }),
    ).toBe("[IO:c] | m");
  });

  it("logError prefixes the context; handleAndDisplayError logs the same line", () => {
    const spy = vi.spyOn(console, "error").mockImplementation(() => {});
    const io = ioError("IO_001", "read failed");
    logError(io, "open");
    logError(io);
    handleAndDisplayError(io, "ctx");
    expect(spy.mock.calls.map((c) => c[0])).toEqual([
      "[open] [IO:IO_001] | read failed",
      "[IO:IO_001] | read failed",
      "[ctx] [IO:IO_001] | read failed",
    ]);
    spy.mockRestore();
  });
});

describe("unknownToAppError — whatever was thrown", () => {
  it("passes an AppError through unchanged (same object)", () => {
    const e = ioError("IO_002", "w");
    expect(unknownToAppError(e)).toBe(e);
  });

  it("passes a sidecar-shaped error object through as an AppError", () => {
    const sidecar = { category: "IO", code: "IO_001", message: "EOF at 12" };
    expect(unknownToAppError(sidecar)).toBe(sidecar);
  });

  it("an Error keeps its message and puts the stack in details", () => {
    const jsErr = new TypeError("bad type");
    const e = unknownToAppError(jsErr);
    expect(e).toMatchObject({
      category: ErrorCategory.Internal,
      code: "UNKNOWN_ERROR",
      message: "bad type",
    });
    expect(e.details).toBe(jsErr.stack);
  });

  it("an Error with an empty message becomes 'Unknown error'", () => {
    expect(unknownToAppError(new Error("")).message).toBe("Unknown error");
  });

  it("a string becomes the message, including the empty string", () => {
    expect(unknownToAppError("sidecar died").message).toBe("sidecar died");
    expect(unknownToAppError("").message).toBe("");
  });

  it.each([
    ["undefined", undefined],
    ["null", null],
    ["number", 7],
    ["plain object", { reason: "x" }],
    ["symbol", Symbol("s")],
  ])("%s becomes the generic message", (_n, v) => {
    expect(unknownToAppError(v)).toEqual({
      category: ErrorCategory.Internal,
      code: "UNKNOWN_ERROR",
      message: "An unknown error occurred",
    });
  });

  it("a circular object does not throw", () => {
    const circ: Record<string, unknown> = { name: "loop" };
    circ.self = circ;
    expect(unknownToAppError(circ).message).toBe("An unknown error occurred");
    expect(getErrorInfo(circ).code).toBe("UNKNOWN_ERROR");
  });

  it("an Error with a nested cause keeps the outer message", () => {
    const inner = new Error("inner");
    // tsconfig lib is ES2020 (no ErrorOptions), so set `cause` the way ES2022 would
    const outer = Object.assign(new Error("outer"), { cause: inner });
    expect(unknownToAppError(outer).message).toBe("outer");
  });

  it("jsErrorToAppError uses the given category and code", () => {
    expect(
      jsErrorToAppError(new Error("m"), ErrorCategory.Parse, "P"),
    ).toMatchObject({ category: ErrorCategory.Parse, code: "P", message: "m" });
  });
});

describe("fetchErrorToAppError", () => {
  it("status line as message, body (first 200 chars) as details", async () => {
    const body = "x".repeat(250);
    const e = await fetchErrorToAppError(
      new Response(body, { status: 503, statusText: "Unavailable" }),
    );
    expect(e).toMatchObject({
      category: ErrorCategory.Network,
      code: "HTTP_503",
      message: "HTTP 503: Unavailable",
    });
    expect(e.details).toHaveLength(200);
  });

  it("no details for an empty body", async () => {
    const e = await fetchErrorToAppError(new Response("", { status: 404 }));
    expect(e.details).toBeUndefined();
  });

  it("a body that fails to read is ignored", async () => {
    const response = {
      status: 500,
      statusText: "ISE",
      text: () => Promise.reject(new Error("stream locked")),
    } as unknown as Response;
    const e = await fetchErrorToAppError(response);
    expect(e.message).toBe("HTTP 500: ISE");
    expect(e.details).toBeUndefined();
  });
});

describe("Result helpers", () => {
  it("ok / err build the two shapes", () => {
    expect(ok(3)).toEqual({ ok: true, value: 3 });
    const e = ioError("c", "m");
    expect(err(e)).toEqual({ ok: false, error: e });
  });

  it("safe returns the value, or the converted throw", () => {
    expect(safe(() => 5)).toEqual({ ok: true, value: 5 });
    expect(safe(() => undefined)).toEqual({ ok: true, value: undefined });
    const thrown = safe(() => {
      throw "plain string";
    });
    expect(thrown).toEqual({
      ok: false,
      error: expect.objectContaining({ message: "plain string" }),
    });
    const thrownUndefined = safe(() => {
      throw undefined;
    });
    expect(thrownUndefined.ok).toBe(false);
  });

  it("safeAsync converts a rejection and a sync throw inside the async fn", async () => {
    expect(await safeAsync(async () => 1)).toEqual({ ok: true, value: 1 });
    const rejected = await safeAsync(() => Promise.reject(new Error("ipc")));
    expect(rejected.ok).toBe(false);
    if (!rejected.ok) expect(rejected.error.message).toBe("ipc");
    const sidecar = {
      category: "CODEC",
      code: "CODEC_002",
      message: "bad obu",
    };
    const fromSidecar = await safeAsync(() => Promise.reject(sidecar));
    expect(fromSidecar).toEqual({ ok: false, error: sidecar });
  });
});

describe("default export", () => {
  it("bundles the same functions as the named exports", () => {
    expect(appErrorDefault.unknownToAppError).toBe(unknownToAppError);
    expect(appErrorDefault.safe).toBe(safe);
    expect(appErrorDefault.ErrorCategory).toBe(ErrorCategory);
  });
});
