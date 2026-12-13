/**
 * Pins the Electron main process's start-up and its automation modes (#647) by importing the real
 * entry point (`electron/main.ts`) against a mocked Electron, so the tests hold however main.ts is
 * split into modules: test-mode userData isolation, the single-instance lock, window options
 * (`BITVUE_ELECTRON_WINDOW_SIZE`, `_OFFSCREEN`), the external-link handler, which test mode starts,
 * and the screenshot hooks (`BITVUE_ELECTRON_SCREENSHOT_*`): env parsing, the order they run in,
 * log lines and exit codes. `.claude/skills/run-desktop/SKILL.md` and agents depend on these.
 */
import { existsSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import {
  afterEach,
  beforeEach,
  describe,
  expect,
  it,
  vi,
  type MockInstance,
} from "vitest";

type Listener = (...args: unknown[]) => unknown;

const h = vi.hoisted(() => {
  const state = {
    windows: [] as FakeWindow[],
    // Answers each `executeJavaScript(script)` call; default: frames appear, everything else is void.
    respond: (_script: string): unknown =>
      _script.includes("[data-frame-index]") ? true : undefined,
    lock: true,
    appListeners: new Map<string, Listener>(),
    sidecars: [] as FakeSidecar[],
  };

  class FakeWebContents {
    listeners = new Map<string, Listener[]>();
    onceListeners = new Map<string, Listener[]>();
    scripts: string[] = [];
    openHandler: ((details: { url: string }) => unknown) | undefined;
    on = vi.fn((event: string, cb: Listener) => {
      this.listeners.set(event, [...(this.listeners.get(event) ?? []), cb]);
    });
    once = vi.fn((event: string, cb: Listener) => {
      this.onceListeners.set(event, [
        ...(this.onceListeners.get(event) ?? []),
        cb,
      ]);
    });
    executeJavaScript = vi.fn(async (script: string) => {
      this.scripts.push(script);
      const answer = state.respond(script);
      if (answer instanceof Error) throw answer;
      return answer;
    });
    capturePage = vi.fn(async () => ({
      toPNG: () => Buffer.from("fake-png"),
    }));
    setWindowOpenHandler = vi.fn(
      (fn: (details: { url: string }) => unknown) => {
        this.openHandler = fn;
      },
    );
    send = vi.fn();
  }

  class FakeWindow {
    static getAllWindows = vi.fn(() => state.windows);
    webContents = new FakeWebContents();
    listeners = new Map<string, Listener>();
    on = vi.fn((event: string, cb: Listener) => {
      this.listeners.set(event, cb);
    });
    loadFile = vi.fn();
    loadURL = vi.fn();
    isMinimized = vi.fn(() => true);
    restore = vi.fn();
    focus = vi.fn();
    constructor(public options: Record<string, unknown>) {
      state.windows.push(this);
    }
  }

  class FakeSidecar {
    pid = 4242;
    listeners = new Map<string, Listener>();
    on = vi.fn((event: string, cb: Listener) => {
      this.listeners.set(event, cb);
    });
    hello = vi.fn(async () => ({ protocol_version: 1 }));
    close = vi.fn();
    constructor(
      public binaryPath: string,
      public options: unknown,
    ) {
      state.sidecars.push(this);
    }
  }

  const app = {
    isPackaged: false,
    setName: vi.fn(),
    setPath: vi.fn(),
    requestSingleInstanceLock: vi.fn(() => state.lock),
    quit: vi.fn(),
    exit: vi.fn(),
    on: vi.fn((event: string, cb: Listener) => {
      state.appListeners.set(event, cb);
    }),
    whenReady: vi.fn(() => Promise.resolve()),
    dock: { setIcon: vi.fn() },
  };
  const session = {
    defaultSession: { webRequest: { onHeadersReceived: vi.fn() } },
  };
  const shell = { openExternal: vi.fn(async () => undefined) };
  return { state, app, session, shell, FakeWindow, FakeSidecar };
});
type FakeWindow = InstanceType<typeof h.FakeWindow>;

vi.mock("electron", () => ({
  app: h.app,
  BrowserWindow: h.FakeWindow,
  session: h.session,
  shell: h.shell,
}));
vi.mock("../src/sidecarClient.js", () => ({ SidecarClient: h.FakeSidecar }));
vi.mock("../electron/quitGuard.js", () => ({
  isQuitConfirmed: vi.fn(() => false),
  requestQuit: vi.fn(async () => undefined),
  setMainWindow: vi.fn(),
}));
vi.mock("../electron/nativeMenu.js", () => ({ installNativeMacMenu: vi.fn() }));
vi.mock("../electron/ipc/stream.js", () => ({
  registerStreamIpcHandlers: vi.fn(),
}));
vi.mock("../electron/ipc/frameDecode.js", () => ({
  registerFrameDecodeIpcHandlers: vi.fn(),
}));
vi.mock("../electron/ipc/frameAnalysis.js", () => ({
  registerFrameAnalysisIpcHandlers: vi.fn(),
}));
vi.mock("../electron/ipc/syntaxHex.js", () => ({
  registerSyntaxHexIpcHandlers: vi.fn(),
}));
vi.mock("../electron/ipc/compareDiff.js", () => ({
  registerCompareDiffIpcHandlers: vi.fn(),
}));
vi.mock("../electron/ipc/evidenceExport.js", () => ({
  registerEvidenceExportIpcHandlers: vi.fn(),
}));
vi.mock("../electron/ipc/fileExport.js", () => ({
  registerFileExportIpcHandlers: vi.fn(),
}));
vi.mock("../electron/ipc/windowLifecycle.js", () => ({
  registerWindowLifecycleIpcHandlers: vi.fn(),
}));

let outDir: string;
let logSpy: MockInstance<typeof console.log>;
let errorSpy: MockInstance<typeof console.error>;

function clearEnv(): void {
  for (const key of Object.keys(process.env)) {
    if (key.startsWith("BITVUE_ELECTRON_")) delete process.env[key];
  }
  delete process.env.BITVUE_FRONTEND_URL;
  delete process.env.BITVUE_SIDECAR_BIN;
}

/** Imports main.ts fresh with `env` set, and waits for `main()` to create the window. */
async function boot(env: Record<string, string>): Promise<FakeWindow> {
  Object.assign(process.env, env);
  // Any existing file: main() only checks that the sidecar binary exists before spawning it.
  process.env.BITVUE_SIDECAR_BIN = process.execPath;
  vi.resetModules();
  await import("../electron/main.js");
  await vi.waitFor(() => expect(h.state.windows).toHaveLength(1));
  return h.state.windows[0];
}

/** Fires `did-finish-load` (the test-mode trigger) and waits for the run to call `app.exit`. */
async function finishLoadAndWaitForExit(win: FakeWindow): Promise<number> {
  for (const cb of win.webContents.onceListeners.get("did-finish-load") ?? []) {
    cb();
  }
  await vi.waitFor(() => expect(h.app.exit).toHaveBeenCalledTimes(1));
  return h.app.exit.mock.calls[0][0] as number;
}

async function screenshot(env: Record<string, string> = {}): Promise<{
  win: FakeWindow;
  code: number;
  out: string;
}> {
  const out = path.join(outDir, "shot.png");
  const win = await boot({ BITVUE_ELECTRON_SCREENSHOT: out, ...env });
  const code = await finishLoadAndWaitForExit(win);
  return { win, code, out };
}

/** Names each renderer script the screenshot run sent, in order. */
function tag(script: string): string {
  if (script === "new Promise((r) => setTimeout(r, 50))") return "preload-wait";
  if (script === "new Promise((r) => setTimeout(r, 1000))") return "wait-1s";
  if (script.includes("window.alert =")) return "alert-stub";
  if (script.includes("MutationObserver")) return "settle";
  if (script.includes("[data-frame-index]") && script.includes("30000"))
    return "wait-frames";
  if (script.includes('"menu-open-bitstream"')) return "open";
  if (script.includes('"menu-open-dependent"')) return "open-dependent";
  if (script.includes('"menu-open-debug-yuv"')) return "debug-yuv";
  if (script.includes(".yuv-diff-dialog-btn-load")) return "debug-yuv-confirm";
  const theme = /"menu-theme-change", \{ detail: (.*) \}/.exec(script);
  if (theme) return `theme:${theme[1]}`;
  const tab = /tab not found: ([^"]*)"/.exec(script);
  if (tab) return `click-tab:${tab[1]}`;
  if (script.includes('"mouseup"')) return "click-selector";
  if (script.includes("KeyboardEvent")) return "key";
  if (script.includes('"contextmenu"')) return "context-menu";
  if (script.includes('"mousemove"')) return "mousemove";
  if (script.includes("WheelEvent")) return "ctrl-wheel";
  const custom = /new CustomEvent\(("[^"]*")/.exec(script);
  if (custom) return `dispatch:${custom[1]}`;
  if (script.includes("window.bitvue.hello")) return "selftest";
  return `unknown:${script.slice(0, 60)}`;
}

function tags(win: FakeWindow): string[] {
  return win.webContents.scripts.map(tag);
}

function scriptsTagged(win: FakeWindow, prefix: string): string[] {
  return win.webContents.scripts.filter((s) => tag(s).startsWith(prefix));
}

beforeEach(() => {
  clearEnv();
  h.state.windows.length = 0;
  h.state.sidecars.length = 0;
  h.state.appListeners.clear();
  h.state.lock = true;
  h.state.respond = (script) =>
    script.includes("[data-frame-index]") ? true : undefined;
  vi.clearAllMocks();
  outDir = mkdtempSync(path.join(tmpdir(), "bitvue-main-test-"));
  logSpy = vi.spyOn(console, "log").mockImplementation(() => undefined);
  errorSpy = vi.spyOn(console, "error").mockImplementation(() => undefined);
  vi.spyOn(console, "warn").mockImplementation(() => undefined);
});

afterEach(() => {
  clearEnv();
  // The runs set process.exitCode; leaving it would fail the vitest worker itself.
  process.exitCode = undefined;
  rmSync(outDir, { recursive: true, force: true });
  vi.restoreAllMocks();
});

describe("app bootstrap", () => {
  it("names the app, isolates userData in test modes, then takes the single-instance lock", async () => {
    await boot({ BITVUE_ELECTRON_SCREENSHOT: path.join(outDir, "x.png") });
    expect(h.app.setName).toHaveBeenCalledWith("Bitvue");
    expect(h.app.setPath).toHaveBeenCalledTimes(1);
    const [which, dir] = h.app.setPath.mock.calls[0] as [string, string];
    expect(which).toBe("userData");
    expect(path.basename(dir)).toMatch(/^bitvue-electron-test-/);
    expect(path.dirname(dir)).toBe(tmpdir());
    expect(existsSync(dir)).toBe(true);
    rmSync(dir, { recursive: true, force: true });
    const order = [
      h.app.setName.mock.invocationCallOrder[0],
      h.app.setPath.mock.invocationCallOrder[0],
      h.app.requestSingleInstanceLock.mock.invocationCallOrder[0],
      h.app.whenReady.mock.invocationCallOrder[0],
    ];
    expect([...order].sort((a, b) => a - b)).toEqual(order);
  });

  it.each([
    [{ BITVUE_ELECTRON_SELFTEST: "1" }, true],
    [{ BITVUE_ELECTRON_SELFTEST: "true" }, false],
    [{ BITVUE_ELECTRON_SELFTEST: "0" }, false],
    [{}, false],
  ])("userData isolation for %o: %s", async (env, isolated) => {
    await boot(env);
    expect(h.app.setPath).toHaveBeenCalledTimes(isolated ? 1 : 0);
    for (const [, dir] of h.app.setPath.mock.calls as [string, string][]) {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("quits without starting when another instance holds the lock", async () => {
    h.state.lock = false;
    process.env.BITVUE_SIDECAR_BIN = process.execPath;
    vi.resetModules();
    await import("../electron/main.js");
    await new Promise((r) => setTimeout(r, 20));
    expect(h.app.quit).toHaveBeenCalledTimes(1);
    expect(h.app.whenReady).not.toHaveBeenCalled();
    expect(h.state.appListeners.has("second-instance")).toBe(false);
    expect(h.state.windows).toHaveLength(0);
    // Registered either way.
    expect(h.state.appListeners.has("window-all-closed")).toBe(true);
    expect(h.state.appListeners.has("before-quit")).toBe(true);
  });

  it("a second launch restores and focuses the existing window", async () => {
    const win = await boot({});
    h.state.appListeners.get("second-instance")?.();
    expect(win.restore).toHaveBeenCalledTimes(1);
    expect(win.focus).toHaveBeenCalledTimes(1);
  });

  it("exits 1 when the sidecar binary is missing", async () => {
    Object.assign(process.env, {});
    vi.resetModules();
    process.env.BITVUE_SIDECAR_BIN = path.join(outDir, "no-such-sidecar");
    await import("../electron/main.js");
    await vi.waitFor(() => expect(h.app.exit).toHaveBeenCalledWith(1));
    expect(errorSpy.mock.calls[0][0]).toBe(
      "[bitvue-desktop] fatal startup error:",
    );
    expect(h.state.windows).toHaveLength(0);
  });

  it("starts the sidecar with restarts, sets a CSP, and closes the sidecar when all windows close", async () => {
    await boot({});
    const sidecar = h.state.sidecars[0];
    expect(sidecar.binaryPath).toBe(process.execPath);
    expect(sidecar.options).toEqual({
      restart: { maxAttempts: 3, backoffMs: 500 },
    });
    expect(sidecar.hello).toHaveBeenCalledWith("bitvue-desktop/0.0.1");
    const onHeaders = h.session.defaultSession.webRequest.onHeadersReceived;
    expect(onHeaders).toHaveBeenCalledTimes(1);
    const callback = vi.fn();
    (onHeaders.mock.calls[0][0] as Listener)(
      { responseHeaders: { A: ["b"] } },
      callback,
    );
    const headers = callback.mock.calls[0][0].responseHeaders;
    expect(headers.A).toEqual(["b"]);
    expect(headers["Content-Security-Policy"][0]).toContain(
      "script-src 'self';",
    );
    // An unexpected sidecar exit is logged; after window-all-closed it is expected and silent.
    sidecar.listeners.get("exit")?.(1, null);
    expect(errorSpy).toHaveBeenCalledTimes(1);
    h.state.appListeners.get("window-all-closed")?.();
    expect(sidecar.close).toHaveBeenCalledTimes(1);
    sidecar.listeners.get("exit")?.(0, null);
    expect(errorSpy).toHaveBeenCalledTimes(1);
  });

  it("forwards a sidecar restart to the renderer", async () => {
    const win = await boot({});
    h.state.sidecars[0].listeners.get("restarted")?.(2);
    expect(win.webContents.send).toHaveBeenCalledWith(
      "bitvue:sidecar-restarted",
    );
  });
});

describe("window", () => {
  it("defaults to a visible, sandboxed 1280x800 window", async () => {
    const win = await boot({});
    expect(win.options).toMatchObject({
      width: 1280,
      height: 800,
      minWidth: 900,
      minHeight: 600,
      show: true,
      title: "Bitvue",
      webPreferences: {
        contextIsolation: true,
        nodeIntegration: false,
        sandbox: true,
        offscreen: false,
      },
    });
  });

  it.each([
    ["900x600", 900, 600],
    ["1600x1000", 1600, 1000],
    ["900", 900, 800],
    ["x600", 1280, 600],
    ["bad", 1280, 800],
    ["0x0", 1280, 800],
    ["", 1280, 800],
  ])(
    "BITVUE_ELECTRON_WINDOW_SIZE=%j opens %ix%i",
    async (size, width, height) => {
      const win = await boot({ BITVUE_ELECTRON_WINDOW_SIZE: size });
      expect(win.options.width).toBe(width);
      expect(win.options.height).toBe(height);
    },
  );

  it.each([
    ["1", false, true],
    ["true", true, false],
  ])(
    "BITVUE_ELECTRON_OFFSCREEN=%s: show=%s offscreen=%s",
    async (value, show, offscreen) => {
      const win = await boot({ BITVUE_ELECTRON_OFFSCREEN: value });
      expect(win.options.show).toBe(show);
      expect(
        (win.options.webPreferences as { offscreen: boolean }).offscreen,
      ).toBe(offscreen);
    },
  );

  it("opens window.open/target=_blank links in the OS browser and denies the in-app window", async () => {
    const win = await boot({});
    const result = win.webContents.openHandler?.({
      url: "https://example.com/",
    });
    expect(result).toEqual({ action: "deny" });
    expect(h.shell.openExternal).toHaveBeenCalledWith("https://example.com/");
  });

  it("loads BITVUE_FRONTEND_URL when set", async () => {
    const win = await boot({ BITVUE_FRONTEND_URL: "http://localhost:5173" });
    expect(win.loadURL).toHaveBeenCalledWith("http://localhost:5173");
    expect(win.loadFile).not.toHaveBeenCalled();
  });
});

describe("test-mode selection", () => {
  it.each([
    [{}, 0],
    [{ BITVUE_ELECTRON_SELFTEST: "1" }, 1],
    [{ BITVUE_ELECTRON_SELFTEST: "yes" }, 0],
    [{ BITVUE_ELECTRON_SCREENSHOT: "/tmp/never-written.png" }, 1],
  ])("%o registers %i did-finish-load run(s)", async (env, count) => {
    const win = await boot(env);
    expect(
      win.webContents.onceListeners.get("did-finish-load") ?? [],
    ).toHaveLength(count);
    for (const [, dir] of h.app.setPath.mock.calls as [string, string][]) {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("the selftest drives window.bitvue and exits 1 when the renderer returns nothing", async () => {
    const win = await boot({ BITVUE_ELECTRON_SELFTEST: "1" });
    const code = await finishLoadAndWaitForExit(win);
    expect(code).toBe(1);
    expect(tags(win)).toContain("selftest");
    expect(win.webContents.capturePage).not.toHaveBeenCalled();
    expect(errorSpy.mock.calls.some((c) => c[0] === "[selftest] FAILED:")).toBe(
      true,
    );
    for (const [, dir] of h.app.setPath.mock.calls as [string, string][]) {
      rmSync(dir, { recursive: true, force: true });
    }
  });
});

describe("screenshot mode", () => {
  afterEach(() => {
    for (const [, dir] of h.app.setPath.mock.calls as [string, string][]) {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("opens the file, waits for frames, captures, logs and exits 0", async () => {
    const { win, code, out } = await screenshot();
    expect(code).toBe(0);
    expect(tags(win)).toEqual([
      "preload-wait",
      "alert-stub",
      "open",
      "wait-frames",
      "settle",
      "settle",
    ]);
    expect(readFileSync(out, "utf8")).toBe("fake-png");
    expect(logSpy).toHaveBeenCalledWith(`[screenshot] saved to ${out}`);
    expect(process.exitCode).toBe(0);
  });

  it("the settle script waits 400 ms of quiet, at most 8 s", async () => {
    const { win } = await screenshot();
    const settle = scriptsTagged(win, "settle")[0];
    expect(settle).toContain(">= 400");
    expect(settle).toContain(">= 8000");
  });

  it("SKIP_OPEN skips the open and the frame wait", async () => {
    const { win, code } = await screenshot({
      BITVUE_ELECTRON_SCREENSHOT_SKIP_OPEN: "1",
    });
    expect(code).toBe(0);
    expect(tags(win)).toEqual([
      "preload-wait",
      "alert-stub",
      "settle",
      "settle",
    ]);
  });

  it("runs every hook in the documented order", async () => {
    const yuv = path.join(outDir, "ref-352x288.yuv");
    const { win, code } = await screenshot({
      BITVUE_ELECTRON_SCREENSHOT_CTRL_WHEEL: ".wheel",
      BITVUE_ELECTRON_SCREENSHOT_MOUSEMOVE: ".hover",
      BITVUE_ELECTRON_SCREENSHOT_CONTEXT_MENU: ".ctx",
      BITVUE_ELECTRON_SCREENSHOT_DISPATCH: "my-event:x",
      BITVUE_ELECTRON_SCREENSHOT_KEY: "F5",
      BITVUE_ELECTRON_SCREENSHOT_CLICK_SELECTOR: ".sel",
      BITVUE_ELECTRON_SCREENSHOT_CLICK_TAB: "Syntax,Refs",
      BITVUE_ELECTRON_SCREENSHOT_THEME: "light",
      BITVUE_ELECTRON_SCREENSHOT_DEBUG_YUV: yuv,
      BITVUE_ELECTRON_SCREENSHOT_OPEN_DEPENDENT: "1",
    });
    expect(code).toBe(0);
    expect(tags(win)).toEqual([
      "preload-wait",
      "alert-stub",
      "open",
      "wait-frames",
      "settle",
      "open-dependent",
      "wait-1s",
      "settle",
      "debug-yuv",
      "debug-yuv-confirm",
      "settle",
      'theme:"light"',
      "settle",
      "click-tab:Syntax",
      "settle",
      "click-tab:Refs",
      "settle",
      "click-selector",
      "settle",
      "key",
      "settle",
      'dispatch:"my-event"',
      "settle",
      "context-menu",
      "settle",
      "mousemove",
      "settle",
      "ctrl-wheel",
      "settle",
      "settle",
    ]);
    // DEBUG_YUV answers the picker through the selftest path variable.
    expect(process.env.BITVUE_ELECTRON_SELFTEST_DEBUG_YUV_PATH).toBe(yuv);
  });

  it("CLICK_TAB trims entries and drops empty ones", async () => {
    const { win } = await screenshot({
      BITVUE_ELECTRON_SCREENSHOT_CLICK_TAB: " Syntax , ,Unit HEX,,Hex ",
    });
    expect(tags(win).filter((t) => t.startsWith("click-tab"))).toEqual([
      "click-tab:Syntax",
      "click-tab:Unit HEX",
      "click-tab:Hex",
    ]);
    const script = scriptsTagged(win, "click-tab")[1];
    expect(script).toContain('el.textContent?.trim() === "Unit HEX"');
    expect(script).toContain('new MouseEvent("mousedown"');
    expect(script).toContain("button.click()");
  });

  it("an empty CLICK_TAB clicks nothing", async () => {
    const { win, code } = await screenshot({
      BITVUE_ELECTRON_SCREENSHOT_CLICK_TAB: " , ",
    });
    expect(code).toBe(0);
    expect(tags(win).some((t) => t.startsWith("click-tab"))).toBe(false);
  });

  it("a tab that is not found aborts: no capture, [screenshot] FAILED, exit 1, later hooks skipped", async () => {
    h.state.respond = (script) => {
      if (script.includes("tab not found: Nope"))
        return new Error("Script failed to execute");
      return script.includes("[data-frame-index]") ? true : undefined;
    };
    const { win, code, out } = await screenshot({
      BITVUE_ELECTRON_SCREENSHOT_CLICK_TAB: "Syntax,Nope,Refs",
      BITVUE_ELECTRON_SCREENSHOT_KEY: "F5",
    });
    expect(code).toBe(1);
    expect(process.exitCode).toBe(1);
    expect(tags(win).slice(-1)).toEqual(["click-tab:Nope"]);
    expect(win.webContents.capturePage).not.toHaveBeenCalled();
    expect(existsSync(out)).toBe(false);
    expect(errorSpy.mock.calls[0][0]).toBe("[screenshot] FAILED:");
    expect(
      logSpy.mock.calls.some((c) =>
        String(c[0]).startsWith("[screenshot] saved"),
      ),
    ).toBe(false);
  });

  it("the click-tab script throws 'tab not found: <label>'", async () => {
    const { win } = await screenshot({
      BITVUE_ELECTRON_SCREENSHOT_CLICK_TAB: "Refs",
    });
    expect(scriptsTagged(win, "click-tab")[0]).toContain(
      'throw new Error("tab not found: Refs")',
    );
  });

  it("frames that never appear abort with exit 1", async () => {
    h.state.respond = () => false;
    const { win, code } = await screenshot();
    expect(code).toBe(1);
    expect(tags(win)).toEqual([
      "preload-wait",
      "alert-stub",
      "open",
      "wait-frames",
    ]);
    expect(String(errorSpy.mock.calls[0][1])).toContain(
      "the opened stream's frames never appeared (30s)",
    );
  });

  it.each([
    ["light", '"light"'],
    [" dark ", '"dark"'],
  ])("THEME=%j dispatches the theme event with %s", async (value, detail) => {
    const { win, code } = await screenshot({
      BITVUE_ELECTRON_SCREENSHOT_THEME: value,
    });
    expect(code).toBe(0);
    expect(tags(win)).toContain(`theme:${detail}`);
  });

  it.each(["", "   "])("THEME=%j is ignored", async (value) => {
    const { win, code } = await screenshot({
      BITVUE_ELECTRON_SCREENSHOT_THEME: value,
    });
    expect(code).toBe(0);
    expect(tags(win).some((t) => t.startsWith("theme"))).toBe(false);
  });

  it("an invalid THEME aborts with exit 1 before any click", async () => {
    const { win, code } = await screenshot({
      BITVUE_ELECTRON_SCREENSHOT_THEME: "Light",
      BITVUE_ELECTRON_SCREENSHOT_CLICK_TAB: "Syntax",
    });
    expect(code).toBe(1);
    expect(tags(win).some((t) => t.startsWith("click-tab"))).toBe(false);
    expect(String(errorSpy.mock.calls[0][1])).toContain(
      "BITVUE_ELECTRON_SCREENSHOT_THEME must be light or dark: Light",
    );
  });

  it("CLICK_SELECTOR clicks the centre, or selector@x:y from the top-left", async () => {
    const { win } = await screenshot({
      BITVUE_ELECTRON_SCREENSHOT_CLICK_SELECTOR:
        '.filmstrip-frame[data-frame-index="5"], canvas.player@12.5:30',
    });
    const [plain, offset] = scriptsTagged(win, "click-selector");
    expect(plain).toContain(
      'document.querySelector(".filmstrip-frame[data-frame-index=\\"5\\"]")',
    );
    expect(plain).toContain("const offset = null;");
    expect(offset).toContain('document.querySelector("canvas.player")');
    expect(offset).toContain("const offset = { x: 12.5, y: 30 };");
    for (const s of [plain, offset]) {
      expect(s.indexOf('"mousedown"')).toBeLessThan(s.indexOf('"mouseup"'));
      expect(s.indexOf('"mouseup"')).toBeLessThan(s.indexOf('"click"'));
    }
  });

  it("KEY parses modifiers case-insensitively and sends one keydown per key", async () => {
    const { win } = await screenshot({
      BITVUE_ELECTRON_SCREENSHOT_KEY: "F5, CTRL+shift+F1,alt+Meta+x,ArrowRight",
    });
    const scripts = scriptsTagged(win, "key");
    expect(scripts).toHaveLength(4);
    const flags = (s: string) =>
      ["key", "ctrlKey", "shiftKey", "altKey", "metaKey"].map(
        (k) => new RegExp(`${k}: ([^,]*),`).exec(s)?.[1],
      );
    expect(scripts.map(flags)).toEqual([
      ['"F5"', "false", "false", "false", "false"],
      ['"F1"', "true", "true", "false", "false"],
      ['"x"', "false", "false", "true", "true"],
      ['"ArrowRight"', "false", "false", "false", "false"],
    ]);
    expect(scripts[0]).toContain(
      '(document.activeElement || document.body).dispatchEvent(new KeyboardEvent("keydown"',
    );
  });

  it("DISPATCH splits event and detail at the first colon; no colon means no detail", async () => {
    const { win } = await screenshot({
      BITVUE_ELECTRON_SCREENSHOT_DISPATCH:
        "menu-toggle-overlay:qp-map, menu-clear-overlays,a:b:c",
    });
    expect(scriptsTagged(win, "dispatch")).toEqual([
      'window.dispatchEvent(new CustomEvent("menu-toggle-overlay", { detail: "qp-map" }));',
      'window.dispatchEvent(new CustomEvent("menu-clear-overlays", { detail: undefined }));',
      'window.dispatchEvent(new CustomEvent("a", { detail: "b:c" }));',
    ]);
  });

  it("CONTEXT_MENU / MOUSEMOVE / CTRL_WHEEL each hit their selectors' centres in order", async () => {
    const { win } = await screenshot({
      BITVUE_ELECTRON_SCREENSHOT_CONTEXT_MENU: ".a,.b",
      BITVUE_ELECTRON_SCREENSHOT_MOUSEMOVE: ".c",
      BITVUE_ELECTRON_SCREENSHOT_CTRL_WHEEL: ".d",
    });
    const pointer = win.webContents.scripts.filter((s) =>
      ["context-menu", "mousemove", "ctrl-wheel"].includes(tag(s)),
    );
    expect(
      pointer.map((s) => /querySelector\(("[^"]*")\)/.exec(s)?.[1]),
    ).toEqual(['".a"', '".b"', '".c"', '".d"']);
    expect(pointer[3]).toContain("deltaY: -300");
    expect(pointer[3]).toContain("ctrlKey: true");
    for (const s of pointer) {
      expect(s).toContain("clientX: rect.left + rect.width / 2");
      expect(s).toContain("selector not found: ");
    }
  });

  it("a missing selector aborts with exit 1", async () => {
    h.state.respond = (script) => {
      if (script.includes("selector not found: .gone"))
        return new Error("Script failed to execute");
      return script.includes("[data-frame-index]") ? true : undefined;
    };
    const { code } = await screenshot({
      BITVUE_ELECTRON_SCREENSHOT_MOUSEMOVE: ".gone",
    });
    expect(code).toBe(1);
  });

  it("a debug YUV confirm dialog that never appears aborts with exit 1", async () => {
    h.state.respond = (script) => {
      if (script.includes(".yuv-diff-dialog-btn-load"))
        return new Error("debug YUV confirm dialog did not appear");
      return script.includes("[data-frame-index]") ? true : undefined;
    };
    const { code } = await screenshot({
      BITVUE_ELECTRON_SCREENSHOT_DEBUG_YUV: "/tmp/ref-1x1.yuv",
    });
    expect(code).toBe(1);
  });

  it("a renderer console error still saves the PNG but exits 1", async () => {
    const out = path.join(outDir, "shot.png");
    const win = await boot({ BITVUE_ELECTRON_SCREENSHOT: out });
    for (const cb of win.webContents.listeners.get("console-message") ?? []) {
      cb({}, 2, "just a warning", 1, "app.js");
      cb({}, 3, "boom", 7, "app.js");
    }
    const code = await finishLoadAndWaitForExit(win);
    expect(code).toBe(1);
    expect(existsSync(out)).toBe(true);
    expect(logSpy).toHaveBeenCalledWith(`[screenshot] saved to ${out}`);
    expect(errorSpy).toHaveBeenCalledWith(
      "[screenshot] renderer console errors (FAIL):",
      ["app.js:7 boom"],
    );
  });

  it("a renderer warning alone does not fail the run", async () => {
    const out = path.join(outDir, "shot.png");
    const win = await boot({ BITVUE_ELECTRON_SCREENSHOT: out });
    for (const cb of win.webContents.listeners.get("console-message") ?? []) {
      cb({}, 2, "just a warning", 1, "app.js");
    }
    expect(await finishLoadAndWaitForExit(win)).toBe(0);
  });
});
