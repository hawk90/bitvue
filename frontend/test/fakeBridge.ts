/**
 * Installs a fake `window.bitvue` made of the given methods for the bridge domain tests, and
 * removes it again. Methods not given are absent, so a call to one fails loudly.
 */
import { afterEach } from "vitest";

type Bridge = NonNullable<Window["bitvue"]>;

export function installBridge(methods: Partial<Bridge>): Bridge {
  window.bitvue = methods as Bridge;
  return window.bitvue;
}

/** Call once at file top level: every test starts and ends without a bridge. */
export function resetBridgeAfterEach(): void {
  afterEach(() => {
    delete window.bitvue;
  });
}

/** The error the sidecar's IPC handler rejects with (see `bitvue-desktop/electron/sidecar.ts`). */
export function sidecarError(code: string, message: string): Error {
  return new Error(`bitvue-sidecar request failed [${code}]: ${message}`);
}
