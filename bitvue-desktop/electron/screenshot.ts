/**
 * `BITVUE_ELECTRON_SCREENSHOT=<png>` and its `BITVUE_ELECTRON_SCREENSHOT_*` hooks (documented on
 * `runScreenshotAndExit` below and in `.claude/skills/run-desktop/SKILL.md`). Split out of
 * `main.ts` (#647); started from `bootstrap.ts`'s `main()` on the window's first `did-finish-load`.
 */

import { app, type BrowserWindow } from "electron";
import { writeFileSync } from "node:fs";

import { MENU_EVENTS } from "./menuEvents.js";

/**
 * Waits until the page has stopped changing: two animation frames, then no DOM mutation for
 * `quietMs`, at most `maxMs` overall. Replaces fixed sleeps between screenshot steps -- a key sent
 * while the previous step was still rendering was dropped (the capture showed the state before the
 * key) or hit a half-built tree (#447).
 */
function settleScript(quietMs: number, maxMs: number): string {
  return `new Promise((resolve) => {
    const start = Date.now();
    let last = Date.now();
    const observer = new MutationObserver(() => { last = Date.now(); });
    observer.observe(document.documentElement, { subtree: true, childList: true, attributes: true, characterData: true });
    requestAnimationFrame(() => requestAnimationFrame(() => {
      const tick = () => {
        const now = Date.now();
        if (now - last >= ${quietMs} || now - start >= ${maxMs}) {
          observer.disconnect();
          resolve(undefined);
        } else {
          setTimeout(tick, 50);
        }
      };
      tick();
    }));
  })`;
}

async function settle(win: BrowserWindow): Promise<void> {
  await win.webContents.executeJavaScript(settleScript(400, 8000));
}

/** Waits for the opened stream's frames to be on screen; throws (-> exit 1) if they never are. */
async function waitForFrames(win: BrowserWindow): Promise<void> {
  const ready = await win.webContents
    .executeJavaScript(`new Promise((resolve) => {
    const deadline = Date.now() + 30000;
    const poll = () => {
      if (document.querySelector("[data-frame-index]")) resolve(true);
      else if (Date.now() > deadline) resolve(false);
      else setTimeout(poll, 100);
    };
    poll();
  })`);
  if (!ready) {
    throw new Error("the opened stream's frames never appeared (30s)");
  }
}

/**
 * Visual proof mode (`BITVUE_ELECTRON_SCREENSHOT=<output.png>`): drives the REAL production
 * "open file" code path -- App.tsx's `handleOpenFile`, triggered the same way a native menu
 * click would (dispatching the `"menu-open-bitstream"` DOM event it already listens for) -- with
 * the native OS dialog answered via `BITVUE_ELECTRON_SELFTEST_FIXTURE_PATH` (see
 * `ipc/windowLifecycle.ts`'s `showOpenDialog` handler) instead of a human, since a real dialog can't
 * be scripted. Captures a real screenshot after the open/index/refresh chain settles, so an
 * actual human (or an agent with vision, via the Read tool) can inspect what's on screen --
 * closes a real gap none of `BITVUE_ELECTRON_SELFTEST`'s checks cover: proving *data* comes back
 * correctly says nothing about whether it actually renders visibly.
 *
 * `BITVUE_ELECTRON_SCREENSHOT_CLICK_TAB=<label>[,<label>...]` (optional): after the file
 * settles, click one or more tabs by their visible label (e.g. `"Syntax"`, or
 * `"Syntax,Unit HEX,Hex"` to open a left-panel tab then a nested sub-tab within it) before capturing,
 * in order, waiting for each to render before the next -- the left dock's tabs (`App.tsx`'s
 * `LEFT_PANELS`) default to whichever was active last, so this is the only way to reliably
 * screenshot a non-default (or nested) tab instead of guessing at prior state.
 *
 * `BITVUE_ELECTRON_SCREENSHOT_CLICK_SELECTOR=<css selector>[,<css selector>...]` (optional):
 * same idea as CLICK_TAB but for elements that aren't `<button>`s with matchable text (e.g. a
 * specific filmstrip thumbnail, which is a `<div data-frame-index="N">`) -- runs after all
 * CLICK_TAB clicks, in order, one `document.querySelector(selector)` + mousedown/click per
 * entry, waiting for each to render before the next. The events carry coordinates: the element's
 * center, or `selector@x:y` for a spot x,y CSS pixels from its top-left (a block inside a canvas).
 * Narrow `data-frame-index` selectors by class (`.filmstrip-frame[data-frame-index="N"]`): the
 * timeline components carry the attribute too and `querySelector` returns the first match.
 *
 * `BITVUE_ELECTRON_SCREENSHOT_OPEN_DEPENDENT=1` (optional, Phase 7.5 compare workspace): after
 * stream A settles, also dispatches `"menu-open-dependent"` (same real code path as the "Open
 * dependent bitstream..." menu item) -- `BITVUE_ELECTRON_SELFTEST_FIXTURE_PATH` answers this
 * second dialog too, so the resulting compare workspace is the same fixture opened as both A
 * and B (a real, useful state: exact resolution match, `diff_enabled: true`).
 *
 * `BITVUE_ELECTRON_SCREENSHOT_THEME=light|dark` (optional): runs after the file (and stream B /
 * debug YUV) open, before CLICK_TAB -- switches the theme first so every later hook, including
 * F-key canvas modes, is captured in it (#960).
 *
 * `BITVUE_ELECTRON_SCREENSHOT_KEY=<key>[,<key>...]` (optional): runs after CLICK_SELECTOR --
 * dispatches a real `keydown` (bubbling, on `window`) for each key, e.g. `"F5"` to switch the
 * player mode or `"F1"` with a `Ctrl` prefix written as `"ctrl+F1"` for an overlay toggle. This
 * is the only way to reach most `ModeContext`/`useKeyboardNavigation` states -- the F-key mode
 * switcher and Ctrl+F-key overlay toggles have no clickable button, only a real keyboard event.
 *
 * `BITVUE_ELECTRON_SCREENSHOT_DISPATCH=<event>[:<detail>][,<event>[:<detail>]...]` (optional):
 * runs after KEY -- dispatches `window.dispatchEvent(new CustomEvent(event, {detail}))` for each
 * entry (detail omitted if no `:` present). This is how every native-menu-only state is reached
 * (menu items don't exist as DOM elements to click -- see `installNativeMacMenu`'s `dispatch`
 * helper, which does exactly this from the real menu), e.g.
 * `"menu-toggle-overlay:qp-map,menu-clear-overlays"`.
 *
 * `BITVUE_ELECTRON_SCREENSHOT_CONTEXT_MENU=<css selector>[,<css selector>...]` (optional): runs
 * after DISPATCH -- dispatches a real `contextmenu` `MouseEvent` (bubbling, cancelable) at the
 * matched element's center, for right-click-only UI (context menus on
 * HexView/StreamView/Timeline/DiagnosticsPanel/Player) that a plain `click()` can't reach.
 *
 * `BITVUE_ELECTRON_SCREENSHOT_MOUSEMOVE=<css selector>[,<css selector>...]` (optional): runs
 * after CONTEXT_MENU -- dispatches a real `mousemove` `MouseEvent` (bubbling, cancelable) at the
 * matched element's center, for hover-only UI (e.g. INT-01's Player pixel/block tooltip) that
 * neither CLICK_SELECTOR (mousedown+click only) nor a keyboard event can reach.
 *
 * `BITVUE_ELECTRON_SCREENSHOT_CTRL_WHEEL=<css selector>[,<css selector>...]` (optional): runs
 * last, right before capture -- dispatches a real Ctrl+wheel `WheelEvent` (bubbling, cancelable,
 * `deltaY: -300`, `ctrlKey: true`, i.e. zoom-in) at the matched element's center, for
 * modifier-gated-wheel UI (e.g. INT-02's Timeline zoom) no other hook can reach.
 *
 * `BITVUE_ELECTRON_SCREENSHOT_SKIP_OPEN=1` (optional): skips the automatic
 * `"menu-open-bitstream"` dispatch (and its settle wait) entirely, capturing whatever the app
 * renders on first load instead -- the Welcome screen, since nothing has been opened. All the
 * CLICK_TAB/CLICK_SELECTOR/KEY/DISPATCH/CONTEXT_MENU hooks below still run afterward against
 * that state, so this also reaches Welcome-screen-only UI (e.g. its own dialogs).
 *
 * `BITVUE_ELECTRON_WINDOW_SIZE=<width>x<height>` (optional, read once at window creation, not a
 * per-hook step): launches at this size instead of the 1280x800 default -- e.g.
 * `900x600` to verify real layout at the app's own documented hard floor
 * (mainWindow.ts's `createWindow` `minWidth`/`minHeight`), not just the roomy default.
 */
export async function runScreenshotAndExit(
  win: BrowserWindow,
  outputPath: string,
  consoleErrors: readonly string[],
): Promise<void> {
  try {
    await win.webContents.executeJavaScript(
      "new Promise((r) => setTimeout(r, 50))",
    ); // let preload settle
    // `window.alert(...)` (e.g. useExportEvidenceBundle's success/failure notice) is a real
    // synchronous, blocking native dialog -- it freezes the renderer's JS thread until dismissed,
    // which nothing in this harness can do, so any `BITVUE_ELECTRON_SCREENSHOT_CLICK_SELECTOR`
    // that lands on a button triggering one would hang the whole run forever. Stub it to a
    // console log instead, same idea as the dialog bypasses this function already relies on
    // (`BITVUE_ELECTRON_SELFTEST_FIXTURE_PATH` for open/save dialogs) -- screenshot mode is
    // automation, not a human who could click "OK".
    await win.webContents.executeJavaScript(
      // The trailing `void 0` matters: an assignment expression's completion value is the
      // function itself, and `executeJavaScript` tries to structured-clone whatever the script
      // evaluates to back across IPC to the main process -- a function isn't cloneable, so
      // without this the call rejects with "An object could not be cloned" before the stub is
      // even installed.
      'window.alert = (msg) => console.log("[screenshot] window.alert suppressed:", msg); void 0;',
    );
    if (process.env.BITVUE_ELECTRON_SCREENSHOT_SKIP_OPEN) {
      // Still give the initial React mount a moment to settle instead of racing it.
      await settle(win);
    } else {
      await win.webContents.executeJavaScript(
        'window.dispatchEvent(new CustomEvent("menu-open-bitstream"))',
      );
      // Wait for the open -> index -> refreshFrames chain to put the frames on screen (a fixed
      // 3 s wait let later steps run against a stream that was not loaded yet, #447).
      await waitForFrames(win);
      await settle(win);
    }
    // `BITVUE_ELECTRON_SCREENSHOT_OPEN_DEPENDENT=1` (optional, Phase 7.5 compare workspace):
    // dispatches "menu-open-dependent" the same way -- `showOpenDialog`'s
    // `BITVUE_ELECTRON_SELFTEST_FIXTURE_PATH` bypass answers this second dialog too (same path
    // as stream A, which is fine: opening a stream against itself as A/B is a real, useful
    // compare-workspace state -- exact resolution match, `diff_enabled: true`), so this needs no
    // separate env var for a second path.
    if (process.env.BITVUE_ELECTRON_SCREENSHOT_OPEN_DEPENDENT) {
      await win.webContents.executeJavaScript(
        'window.dispatchEvent(new CustomEvent("menu-open-dependent"))',
      );
      await win.webContents.executeJavaScript(
        "new Promise((r) => setTimeout(r, 1000))",
      );
      await settle(win);
    }
    // `BITVUE_ELECTRON_SCREENSHOT_DEBUG_YUV=<path to a raw I420/8-bit .yuv>` (optional): runs the
    // real Debug > Open debug YUV flow -- the menu event, the picker (answered with this path),
    // then the confirm dialog (its width/height are read from a `WxH` in the file name, e.g.
    // `ref_352x288.yuv`). Stream A has to be open first. Afterwards `CLICK_TAB=YUV Diff,All Frames`
    // reaches the YUV Diff panel's metrics.
    if (process.env.BITVUE_ELECTRON_SCREENSHOT_DEBUG_YUV) {
      process.env.BITVUE_ELECTRON_SELFTEST_DEBUG_YUV_PATH =
        process.env.BITVUE_ELECTRON_SCREENSHOT_DEBUG_YUV;
      await win.webContents.executeJavaScript(
        'window.dispatchEvent(new CustomEvent("menu-open-debug-yuv"))',
      );
      await win.webContents.executeJavaScript(`
        new Promise((resolve, reject) => {
          const deadline = Date.now() + 5000;
          const tick = () => {
            const load = document.querySelector(".yuv-diff-dialog-btn-load");
            if (load) {
              load.click();
              resolve(undefined);
            } else if (Date.now() > deadline) {
              reject(new Error("debug YUV confirm dialog did not appear"));
            } else {
              setTimeout(tick, 100);
            }
          };
          tick();
        })
      `);
      await settle(win);
    }
    // `BITVUE_ELECTRON_SCREENSHOT_THEME=light|dark` (optional): switches the theme (the same
    // CustomEvent the View > Theme menu sends) before every click/key hook, so a state reached by a
    // key (F-key modes, canvas views) is captured in that theme from the start. DISPATCH runs after
    // KEY, so `DISPATCH=menu-theme-change:light` repainted only what re-renders on a theme change
    // and canvas modes kept the colours they were drawn with (#960).
    const theme = process.env.BITVUE_ELECTRON_SCREENSHOT_THEME?.trim();
    if (theme) {
      if (theme !== "light" && theme !== "dark") {
        throw new Error(
          `BITVUE_ELECTRON_SCREENSHOT_THEME must be light or dark: ${theme}`,
        );
      }
      await win.webContents.executeJavaScript(
        `window.dispatchEvent(new CustomEvent(${JSON.stringify(MENU_EVENTS.themeChange)}, { detail: ${JSON.stringify(theme)} }));`,
      );
      await settle(win);
    }
    const clickTabs = process.env.BITVUE_ELECTRON_SCREENSHOT_CLICK_TAB?.split(
      ",",
    )
      .map((s) => s.trim())
      .filter(Boolean);
    for (const clickTab of clickTabs ?? []) {
      // Tab markup varies by dock (DockableLayout's TabbedPanelContainer renders a bare
      // `<button class="sidebar-tab"><span>{title}</span></button>` with no dedicated label
      // class), so match on any button's trimmed text rather than a specific class name.
      await win.webContents.executeJavaScript(`
        (() => {
          const button = Array.from(document.querySelectorAll("button"))
            .find((el) => el.textContent?.trim() === ${JSON.stringify(clickTab)});
          if (!button) throw new Error(${JSON.stringify(`tab not found: ${clickTab}`)});
          // Some buttons (e.g. FilmstripDropdown's trigger) open on mousedown, not click, to
          // match native menu-button feel -- element.click() only synthesizes a "click" event
          // per the DOM spec, never "mousedown"/"mouseup", so those handlers silently never fire
          // through this harness even though a real user's click works fine (found while
          // screenshot-sweeping the filmstrip's view-mode dropdown: the trigger appeared to do
          // nothing, then the next chained click failed with "tab not found" since the dropdown
          // never actually opened). Dispatching a real mousedown before click() covers both
          // conventions without needing to know which one a given button uses.
          button.dispatchEvent(new MouseEvent("mousedown", { bubbles: true, cancelable: true }));
          button.click();
        })()
      `);
      await settle(win);
    }
    const clickSelectors =
      process.env.BITVUE_ELECTRON_SCREENSHOT_CLICK_SELECTOR?.split(",")
        .map((s) => s.trim())
        .filter(Boolean);
    for (const entry of clickSelectors ?? []) {
      // `selector@x:y` clicks x,y CSS pixels from the element's top-left (for a spot inside a
      // canvas); without it the click lands on the element's center, like a real click on it.
      const at = /^(.*)@(\d+(?:\.\d+)?):(\d+(?:\.\d+)?)$/s.exec(entry);
      const selector = at ? at[1].trim() : entry;
      const offset = at
        ? `{ x: ${Number(at[2])}, y: ${Number(at[3])} }`
        : "null";
      await win.webContents.executeJavaScript(`
        (() => {
          const el = document.querySelector(${JSON.stringify(selector)});
          if (!el) throw new Error(${JSON.stringify(`selector not found: ${selector}`)});
          const rect = el.getBoundingClientRect();
          const offset = ${offset};
          const init = {
            bubbles: true,
            cancelable: true,
            clientX: rect.left + (offset ? offset.x : rect.width / 2),
            clientY: rect.top + (offset ? offset.y : rect.height / 2),
          };
          // The same sequence a real click produces, with coordinates on every event.
          el.dispatchEvent(new MouseEvent("mousedown", init));
          el.dispatchEvent(new MouseEvent("mouseup", init));
          el.dispatchEvent(new MouseEvent("click", init));
        })()
      `);
      await settle(win);
    }
    const keys = process.env.BITVUE_ELECTRON_SCREENSHOT_KEY?.split(",")
      .map((s) => s.trim())
      .filter(Boolean);
    for (const rawKey of keys ?? []) {
      const parts = rawKey.split("+");
      const key = parts.pop() as string;
      const ctrlKey = parts.some((p) => p.toLowerCase() === "ctrl");
      const shiftKey = parts.some((p) => p.toLowerCase() === "shift");
      const altKey = parts.some((p) => p.toLowerCase() === "alt");
      const metaKey = parts.some((p) => p.toLowerCase() === "meta");
      await win.webContents.executeJavaScript(`
        (document.activeElement || document.body).dispatchEvent(new KeyboardEvent("keydown", {
          key: ${JSON.stringify(key)},
          ctrlKey: ${ctrlKey},
          shiftKey: ${shiftKey},
          altKey: ${altKey},
          metaKey: ${metaKey},
          bubbles: true,
          cancelable: true,
        }));
      `);
      await settle(win);
    }
    const dispatches = process.env.BITVUE_ELECTRON_SCREENSHOT_DISPATCH?.split(
      ",",
    )
      .map((s) => s.trim())
      .filter(Boolean);
    for (const entry of dispatches ?? []) {
      const sepIndex = entry.indexOf(":");
      const eventName = sepIndex === -1 ? entry : entry.slice(0, sepIndex);
      const detail = sepIndex === -1 ? undefined : entry.slice(sepIndex + 1);
      await win.webContents.executeJavaScript(
        `window.dispatchEvent(new CustomEvent(${JSON.stringify(eventName)}, { detail: ${JSON.stringify(detail)} }));`,
      );
      await settle(win);
    }
    const contextMenuSelectors =
      process.env.BITVUE_ELECTRON_SCREENSHOT_CONTEXT_MENU?.split(",")
        .map((s) => s.trim())
        .filter(Boolean);
    for (const selector of contextMenuSelectors ?? []) {
      await win.webContents.executeJavaScript(`
        (() => {
          const el = document.querySelector(${JSON.stringify(selector)});
          if (!el) throw new Error(${JSON.stringify(`selector not found: ${selector}`)});
          const rect = el.getBoundingClientRect();
          el.dispatchEvent(new MouseEvent("contextmenu", {
            bubbles: true,
            cancelable: true,
            clientX: rect.left + rect.width / 2,
            clientY: rect.top + rect.height / 2,
          }));
        })()
      `);
      await settle(win);
    }
    // BITVUE_ELECTRON_SCREENSHOT_MOUSEMOVE=<css selector> (optional): same real-bubbling-event
    // pattern as CONTEXT_MENU above (getBoundingClientRect center -> clientX/clientY), for
    // hover-only interactions (e.g. INT-01's Player pixel/block tooltip) that CLICK_SELECTOR
    // can't exercise -- that one only synthesizes mousedown+click, never a bare mousemove.
    const mouseMoveSelectors =
      process.env.BITVUE_ELECTRON_SCREENSHOT_MOUSEMOVE?.split(",")
        .map((s) => s.trim())
        .filter(Boolean);
    for (const selector of mouseMoveSelectors ?? []) {
      await win.webContents.executeJavaScript(`
        (() => {
          const el = document.querySelector(${JSON.stringify(selector)});
          if (!el) throw new Error(${JSON.stringify(`selector not found: ${selector}`)});
          const rect = el.getBoundingClientRect();
          el.dispatchEvent(new MouseEvent("mousemove", {
            bubbles: true,
            cancelable: true,
            clientX: rect.left + rect.width / 2,
            clientY: rect.top + rect.height / 2,
          }));
        })()
      `);
      await settle(win);
    }
    // BITVUE_ELECTRON_SCREENSHOT_CTRL_WHEEL=<css selector>[,<css selector>...] (optional): runs
    // last, right before capture -- dispatches a real Ctrl+wheel `WheelEvent` (bubbling,
    // cancelable, deltaY=-300 i.e. zoom-in) at the matched element's center, for
    // modifier-gated-wheel UI (e.g. INT-02's Timeline zoom) that no other hook can reach.
    const ctrlWheelSelectors =
      process.env.BITVUE_ELECTRON_SCREENSHOT_CTRL_WHEEL?.split(",")
        .map((s) => s.trim())
        .filter(Boolean);
    for (const selector of ctrlWheelSelectors ?? []) {
      await win.webContents.executeJavaScript(`
        (() => {
          const el = document.querySelector(${JSON.stringify(selector)});
          if (!el) throw new Error(${JSON.stringify(`selector not found: ${selector}`)});
          const rect = el.getBoundingClientRect();
          el.dispatchEvent(new WheelEvent("wheel", {
            bubbles: true,
            cancelable: true,
            clientX: rect.left + rect.width / 2,
            clientY: rect.top + rect.height / 2,
            deltaY: -300,
            ctrlKey: true,
          }));
        })()
      `);
      await settle(win);
    }
    await settle(win);
    const image = await win.webContents.capturePage();
    writeFileSync(outputPath, image.toPNG());
    console.log(`[screenshot] saved to ${outputPath}`);
    // Same reasoning as selfTest.ts's runSelfTestAndExit noConsoleErrorsOk check -- a screenshot can look
    // completely fine while the renderer silently threw (that's exactly how macOS's broken menu
    // system went unnoticed all session: this mode is what a human/agent uses to visually
    // inspect the app, and a visual inspection alone won't reveal an off-screen unhandled
    // rejection).
    if (consoleErrors.length > 0) {
      console.error(
        "[screenshot] renderer console errors (FAIL):",
        consoleErrors,
      );
      process.exitCode = 1;
    } else {
      process.exitCode = 0;
    }
  } catch (err) {
    console.error("[screenshot] FAILED:", err);
    process.exitCode = 1;
  } finally {
    // See selfTest.ts's runSelfTestAndExit finally block: app.quit() does not reliably propagate
    // process.exitCode to the actual OS exit code, app.exit(code) does.
    app.exit(process.exitCode === undefined ? 0 : Number(process.exitCode));
  }
}
