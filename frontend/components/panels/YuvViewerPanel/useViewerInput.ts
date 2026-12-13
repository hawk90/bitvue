/**
 * The player's window input: Options > Color Space / channel / loop menu events (which also
 * own the colour-space and channel display state) and the player keyboard shortcuts.
 */

import { useState } from "react";
import { MENU_EVENTS } from "../../../../bitvue-desktop/electron/menuEvents";
import {
  useWindowEvent,
  useWindowEventMap,
} from "../../../hooks/useWindowEvent";
import { Colorspace, type ChannelMode } from "../../../utils/yuvRenderer";

/** Colour space and channel display, switched from the menus / keyboard. */
export function useViewerMenuEvents(onToggleLoop: () => void) {
  const [colorspace, setColorspace] = useState<Colorspace>(Colorspace.BT709);
  const [channelMode, setChannelMode] = useState<ChannelMode>("all");

  // Color space, channel mode, and loop events from menus/keyboard
  useWindowEventMap({
    [MENU_EVENTS.colorBt601]: () => setColorspace(Colorspace.BT601),
    [MENU_EVENTS.colorBt709]: () => setColorspace(Colorspace.BT709),
    [MENU_EVENTS.colorBt2020]: () => setColorspace(Colorspace.BT2020),
    [MENU_EVENTS.colorYuvAsRgb]: () => setColorspace(Colorspace.BT709), // YUV-as-RGB: same matrix but skip offset
    [MENU_EVENTS.colorYuvAsGbr]: () => setColorspace(Colorspace.BT709), // placeholder
    "viewer-channel-y": () => setChannelMode((m) => (m === "Y" ? "all" : "Y")),
    "viewer-channel-u": () => setChannelMode((m) => (m === "U" ? "all" : "U")),
    "viewer-channel-v": () => setChannelMode((m) => (m === "V" ? "all" : "V")),
    "viewer-channel-all": () => setChannelMode("all"),
    "menu-loop-playback": onToggleLoop,
  });

  return { colorspace, channelMode };
}

export interface ViewerKeyActions {
  togglePlay: () => void;
  goToPrevFrame: () => void;
  goToNextFrame: () => void;
  goToFirstFrame: () => void;
  goToLastFrame: () => void;
  zoomIn: () => void;
  zoomOut: () => void;
  resetZoom: () => void;
  zoomToFit: () => void;
  zoomTo100: () => void;
  zoomTo200: () => void;
  /** Mode switch by F-key number; true when the codec maps that key. */
  handleFKey: (fKey: number) => boolean;
}

/** Player keyboard shortcuts (not while typing in a form field). */
export function useViewerKeyboard(a: ViewerKeyActions) {
  useWindowEvent("keydown", (e) => {
    const target = e.target as HTMLElement;
    if (["INPUT", "SELECT", "TEXTAREA"].includes(target.tagName)) return;
    switch (e.key) {
      case " ":
        if (!e.ctrlKey && !e.metaKey && !e.shiftKey) {
          e.preventDefault();
          a.togglePlay();
        }
        break;
      case "ArrowLeft":
        e.preventDefault();
        a.goToPrevFrame();
        break;
      case "ArrowRight":
        e.preventDefault();
        a.goToNextFrame();
        break;
      case "Home":
        e.preventDefault();
        a.goToFirstFrame();
        break;
      case "End":
        e.preventDefault();
        a.goToLastFrame();
        break;
      case "+":
      case "=":
        e.preventDefault();
        a.zoomIn();
        break;
      case "-":
        e.preventDefault();
        a.zoomOut();
        break;
      case "0":
        if (e.ctrlKey || e.metaKey) {
          e.preventDefault();
          a.resetZoom();
        }
        break;
      case "1":
        if (!e.ctrlKey && !e.metaKey && !e.altKey) {
          e.preventDefault();
          a.zoomToFit();
        }
        break;
      case "2":
        if (!e.ctrlKey && !e.metaKey && !e.altKey) {
          e.preventDefault();
          a.zoomTo100();
        }
        break;
      case "3":
        if (!e.ctrlKey && !e.metaKey && !e.altKey) {
          e.preventDefault();
          a.zoomTo200();
        }
        break;
      case "F1":
      case "F2":
      case "F3":
      case "F4":
      case "F5":
      case "F6":
      case "F7":
      case "F8":
      case "F9":
      case "F10":
      case "F11":
      case "F12": {
        const fNum = parseInt(e.key.slice(1), 10);
        if (a.handleFKey(fNum)) e.preventDefault();
        break;
      }
    }
  });
}
