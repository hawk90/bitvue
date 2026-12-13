/**
 * `BITVUE_ELECTRON_SELFTEST=1`: the end-to-end renderer <-> preload <-> main <-> sidecar check
 * CI runs (`.github/workflows/ci.yml`). Split out of `main.ts` (#647); started from
 * `bootstrap.ts`'s `main()` on the window's first `did-finish-load`.
 */

import { app, type BrowserWindow } from "electron";
import {
  existsSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";

import { repoRoot } from "./paths.js";

/**
 * Gated end-to-end proof (`BITVUE_ELECTRON_SELFTEST=1`): drives the renderer's `window.bitvue`
 * bridge via `executeJavaScript` — i.e. through the *real* contextBridge/ipcRenderer/ipcMain
 * path, not by calling `SidecarClient` directly from the main process — then prints the result
 * and quits. This is what actually proves the last unproven link (renderer ↔ preload ↔ main),
 * on top of the independently-verified `bitvue-protocol`/`bitvue-sidecar`/`SidecarClient` pieces.
 */
export async function runSelfTestAndExit(
  win: BrowserWindow,
  consoleErrors: readonly string[],
): Promise<void> {
  const tempDir = mkdtempSync(path.join(tmpdir(), "bitvue-desktop-selftest-"));
  // The evidence-bundle folder comes from a main-process dialog (#640); this answers it. The
  // request below also carries an `outputDir` of its own, which must be ignored.
  const smuggledEvidenceDir = path.join(tempDir, "smuggled_evidence_dir");
  process.env.BITVUE_ELECTRON_SELFTEST_EVIDENCE_DIR = tempDir;
  const tempFile = path.join(tempDir, "fixture.bin");
  const knownBytes = Buffer.from(Array.from({ length: 64 }, (_, i) => i));
  writeFileSync(tempFile, knownBytes);
  // Real AV1/IVF fixture, opened on stream "B" so it doesn't disturb stream "A"'s synthetic
  // byte-exact hex-range proof above -- indexStream/getFramesChunk need real IVF bytes to
  // produce anything (bitvue-indexer's diagnostic-only path for non-IVF input is already
  // covered by its own unit tests, not re-proven here).
  const realFixturePath = path.join(repoRoot, "test_data", "av1_test.ivf");

  try {
    await win.webContents.executeJavaScript(
      "new Promise((r) => setTimeout(r, 50))",
    ); // let preload settle
    // Poll for the React app to actually mount, rather than racing a fixed delay -- the app's
    // JS bundle has to load/parse/execute and do its initial render, which isn't bounded by the
    // preload-settle wait above (that's just for window.bitvue to exist, not for the page's own
    // script to have run). Times out at 5s so a real mount failure still fails loudly instead of
    // hanging.
    await win.webContents.executeJavaScript(`
      (async () => {
        const deadline = Date.now() + 5000;
        while ((document.getElementById("root")?.childElementCount ?? 0) === 0 && Date.now() < deadline) {
          await new Promise((r) => setTimeout(r, 50));
        }
      })()
    `);
    const result = await win.webContents.executeJavaScript(`
      (async () => {
        const hello = await window.bitvue.hello("selftest/0.0.1");
        const openResult = await window.bitvue.openStream("A", ${JSON.stringify(tempFile)});
        const selectResult = await window.bitvue.selectFrame("A", 3);
        const hexResult = await window.bitvue.getHexRange("A", 10, 16);
        const closeResult = await window.bitvue.closeStream("A");

        await window.bitvue.openStream("B", ${JSON.stringify(realFixturePath)});
        const indexResult = await window.bitvue.indexStream("B");
        const streamInfo = await window.bitvue.getStreamInfo("B");
        const framesChunk = await window.bitvue.getFramesChunk("B", 0, 5);
        const frameSyntax = await window.bitvue.getFrameSyntax("B", 0);
        const timeline = await window.bitvue.getTimeline("B");
        await window.bitvue.closeStream("B");

        // Debug YUV (reference-YUV comparison) always compares against stream "A" (the
        // primary analyzer file) -- reopen the real fixture there (stream "A" was already freed
        // by closeStream("A") above) to prove that path through the real renderer/preload/main
        // path too, not just bitvue-sidecar's own unit tests.
        await window.bitvue.openStream("A", ${JSON.stringify(realFixturePath)});
        const decoded = await window.bitvue.getDecodedFrameYuv("A", 0);
        const decodedBytesHex = Array.from(new Uint8Array(Object.values(decoded.bytes)))
          .map(b => b.toString(16).padStart(2, "0")).join("");
        const frameAnalysis = await window.bitvue.getFrameAnalysis(0);
        const av1Features = await window.bitvue.getAv1Features(0);
        const codingFlow = await window.bitvue.getCodingFlowAnalysis(0);
        const deblocking = await window.bitvue.getDeblockingAnalysis(0);
        const codecExtendedInfo = await window.bitvue.getCodecExtendedInfo(5);
        // Frame 0 (the key frame): its entropy decode is bit-exact against dav1d and needs no
        // state from earlier frames. An inter frame parsed on its own starts from default CDFs
        // and has no motion field, so it cannot be decoded correctly yet and may come back
        // empty -- that is a known gap, not something this check should depend on.
        const residualAnalysis = await window.bitvue.getResidualAnalysis(0);
        const contextMenuItems = await window.bitvue.getContextMenuItems("Player", false, false);
        const screenshotDataUrl = await window.bitvue.captureScreenshot();
        const evidenceBundle = await window.bitvue.exportEvidenceBundle({
          outputDir: ${JSON.stringify(smuggledEvidenceDir)},
          workspace: "player",
          mode: "normal",
          orderType: "display",
          screenshotDataUrl: screenshotDataUrl ?? undefined,
        });

        return {
          documentTitle: document.title,
          // document.title alone doesn't prove the React bundle actually executed -- it's a
          // static <title> tag that loads even if the app's JS 404s (found the hard way: a
          // Vite base-path bug meant the bundle silently failed to load under file://, leaving
          // a blank page, while this exact selftest was still reporting the right title). Check
          // real rendered DOM content too.
          rootChildCount: document.getElementById("root")?.childElementCount ?? -1,
          hello,
          openEvents: openResult.events,
          selectEvents: selectResult.events,
          closeEvents: closeResult.events,
          hexOffset: hexResult.offset,
          hexLen: hexResult.len,
          hexBytesHex: Array.from(new Uint8Array(Object.values(hexResult.bytes))).map(b => b.toString(16).padStart(2,"0")).join(""),
          indexEvents: indexResult.events,
          streamInfo,
          framesChunk,
          frameSyntax,
          timeline,
          decodedWidth: decoded.width,
          decodedHeight: decoded.height,
          decodedBytesHex,
          frameAnalysis,
          av1Features,
          codingFlow,
          deblocking,
          codecExtendedInfo,
          residualAnalysis,
          contextMenuItems,
          evidenceBundle,
        };
      })()
    `);

    // Debug YUV verification, part 2: write the exact bytes stream A just decoded out to a raw
    // I420 file (real Node fs, main process side -- the renderer can't touch the filesystem
    // directly) and use it as the reference, so "identical to what's already open" is a real,
    // independently reproducible fact instead of a fabricated fixture (same approach
    // bitvue-sidecar's own debug_yuv tests use, just proven here through the full IPC path).
    const debugYuvRefPath = path.join(tempDir, "debug_ref.i420");
    writeFileSync(debugYuvRefPath, Buffer.from(result.decodedBytesHex, "hex"));
    const debugYuvResult = await win.webContents.executeJavaScript(`
      (async () => {
        const load = await window.bitvue.loadDebugYuv({
          path: ${JSON.stringify(debugYuvRefPath)},
          width: ${result.decodedWidth},
          height: ${result.decodedHeight},
          format: "i420",
          bitdepth: 8,
        });
        const referenceFrame = await window.bitvue.getDebugYuvFrame(0, "reference");
        const referenceBytesHex = Array.from(new Uint8Array(Object.values(referenceFrame.bytes)))
          .map(b => b.toString(16).padStart(2, "0")).join("");
        const metrics = await window.bitvue.getYuvDiffMetrics(0);
        const diffFrame = await window.bitvue.getDebugYuvFrame(0, "diff");
        // "diff" mode is luma-only (see debug_yuv::get_frame's doc) -- U/V are intentionally
        // neutral 128, not 0, so only the Y portion should be all-zero here.
        const diffYBytes = Array.from(new Uint8Array(Object.values(diffFrame.bytes))).slice(0, diffFrame.yLen);
        const firstDiff = await window.bitvue.findFirstDiffFrame();
        const metricsAll = await window.bitvue.getYuvDiffMetricsAll();
        await window.bitvue.setDebugYuvOffset(0);
        await window.bitvue.setDebugYuvCrop({ left: 0, right: 0, top: 0, bottom: 0 });
        await window.bitvue.unloadDebugYuv();
        await window.bitvue.closeStream("A");
        return { load, referenceBytesHex, metrics, diffYAllZero: diffYBytes.every((b) => b === 0), firstDiff, metricsAll };
      })()
    `);
    // Save dialog IPC (#605): the main process writes to the path the dialog returns (answered
    // here through the test-only env var) and never to a path in the request; a malformed request
    // is rejected without writing.
    const savedPath = path.join(tempDir, "saved_frames.csv");
    const smuggledPath = path.join(tempDir, "smuggled_should_not_exist.csv");
    process.env.BITVUE_ELECTRON_SELFTEST_SAVE_PATH = savedPath;
    const saveResult = await win.webContents.executeJavaScript(`
      (async () => {
        const saved = await window.bitvue.saveTextFile({
          defaultName: "frames.csv", filterName: "CSV", extensions: ["csv"],
          content: "Frame,Type\\n0,I", outputPath: ${JSON.stringify(smuggledPath)},
        });
        const rejected = await window.bitvue
          .saveTextFile({ defaultName: "x", filterName: "CSV", extensions: ["../x"], content: "a" })
          .then(() => false, () => true);
        return { saved, rejected };
      })()
    `);
    delete process.env.BITVUE_ELECTRON_SELFTEST_SAVE_PATH;
    const saveTextFileOk =
      saveResult.saved === savedPath &&
      readFileSync(savedPath, "utf8") === "Frame,Type\n0,I" &&
      !existsSync(smuggledPath) &&
      saveResult.rejected === true;
    const expectedHex = knownBytes.subarray(10, 26).toString("hex");
    const selectOk = result.selectEvents?.[0]?.type === "SelectionUpdated";
    const closeOk = result.closeEvents?.[0]?.type === "ModelUpdated";
    const indexOk =
      result.indexEvents?.length === 2 &&
      result.indexEvents[0]?.kind === "Container" &&
      result.indexEvents[1]?.kind === "Units";
    const streamInfoOk =
      result.streamInfo?.indexed === true &&
      result.streamInfo?.container?.codec === "av1";
    const framesChunkOk =
      result.framesChunk?.indexed === true &&
      result.framesChunk?.units?.length === 5 &&
      result.framesChunk?.units?.[0]?.frame_type === "I";
    // Recursively find a node by name to prove real nested tree data came back -- and check its
    // bit_range against the known real file layout. Frame 0's chunk is TemporalDelimiter(2B) +
    // SequenceHeader(13B) + the real Frame OBU starting 15 bytes in (byte 44+15=59, bit 472) --
    // see bitvue-indexer's find_frame_obu doc for the real-OBU-parsing bug this pins against
    // (an earlier, wrong value here, 352, was byte 44*8 -- the Temporal Delimiter's position,
    // not the real Frame OBU's).
    interface SyntaxNodeResult {
      name: string;
      bit_range: { start_bit: number; end_bit: number };
      children?: SyntaxNodeResult[];
    }
    function findSyntaxNode(
      node: SyntaxNodeResult | undefined,
      name: string,
    ): SyntaxNodeResult | undefined {
      if (!node) return undefined;
      if (node.name === name) return node;
      for (const child of node.children ?? []) {
        const found = findSyntaxNode(child, name);
        if (found) return found;
      }
      return undefined;
    }
    const forbiddenBitNode = findSyntaxNode(
      result.frameSyntax,
      "obu_forbidden_bit",
    );
    const frameSyntaxOk = forbiddenBitNode?.bit_range?.start_bit === 472;
    const timelineOk =
      result.timeline?.stream_id === "B" &&
      result.timeline?.frames?.length > 0 &&
      result.timeline?.frames?.[0]?.marker === "Key";
    const rootMountedOk = (result.rootChildCount ?? 0) > 0;
    // Debug YUV: reference file was built from stream A's own exact decoded bytes, so reference
    // mode must round-trip those bytes unchanged, and diff/metrics must report "no difference at
    // all" -- not just "small" -- since this isn't lossy re-encoding, it's the same bytes twice.
    const debugYuvLoadOk =
      debugYuvResult.load?.success === true &&
      debugYuvResult.load?.frame_count === 1;
    const debugYuvReferenceOk =
      debugYuvResult.referenceBytesHex === result.decodedBytesHex;
    const debugYuvMetricsOk =
      debugYuvResult.metrics?.has_mismatch === false &&
      debugYuvResult.metrics?.max_diff_y === 0;
    const debugYuvDiffOk = debugYuvResult.diffYAllZero === true;
    const debugYuvFindFirstDiffOk =
      debugYuvResult.firstDiff?.frame_index === null &&
      debugYuvResult.firstDiff?.total_checked === 1;
    // Whole-stream metrics through the same IPC path: one frame, byte-identical to its reference
    // (#606), so the single compared frame has no mismatch and the SSIM mean is exactly 1.
    const debugYuvMetricsAllOk =
      debugYuvResult.metricsAll?.frame_count === 1 &&
      debugYuvResult.metricsAll?.frames?.[0]?.has_mismatch === false &&
      debugYuvResult.metricsAll?.average_ssim === 1;
    // qp_grid.qp moved to a separate qp_bytes buffer (little-endian i16 per value, see
    // frame_analysis.rs's get_frame_analysis_command doc) -- this checks the raw window.bitvue
    // wire shape directly (bypassing the compiled app bundle's frontend/services/bridge/
    // frameAnalysis.ts, which is what reconstructs qp_grid.qp for real UI consumers), so it has
    // to know about qp_bytes rather than qp_grid.qp.
    const qpGrid = result.frameAnalysis?.qp_grid as
      { grid_w?: number; grid_h?: number } | undefined;
    const qpBytesLength = result.frameAnalysis?.qp_bytes?.length ?? 0;
    const frameAnalysisOk =
      result.frameAnalysis?.width === 320 &&
      result.frameAnalysis?.height === 240 &&
      qpBytesLength > 0 &&
      qpBytesLength === (qpGrid?.grid_w ?? 0) * (qpGrid?.grid_h ?? 0) * 2 &&
      (result.frameAnalysis?.partition_grid?.blocks?.length ?? 0) > 0;
    console.log("[selftest] get_frame_analysis OK:", frameAnalysisOk);
    const av1FeaturesOk =
      result.av1Features?.frame_index === 0 &&
      result.av1Features?.cdef?.width === 320 &&
      result.av1Features?.cdef?.height === 240 &&
      (result.av1Features?.cdef?.blocks?.length ?? 0) > 0;
    console.log("[selftest] get_av1_features OK:", av1FeaturesOk);
    const codingFlowOk =
      result.codingFlow?.frame_index === 0 &&
      result.codingFlow?.current_stage === "quantization" &&
      (result.codingFlow?.stages?.length ?? 0) === 6 &&
      (result.codingFlow?.codec_features?.length ?? 0) > 0;
    console.log("[selftest] get_coding_flow_analysis OK:", codingFlowOk);
    const deblockingOk =
      result.deblocking?.frame_index === 0 &&
      result.deblocking?.width === 320 &&
      result.deblocking?.height === 240 &&
      (result.deblocking?.edges?.length ?? 0) > 0 &&
      (result.deblocking?.stats?.edge_segments ?? 0) > 0 &&
      (result.deblocking?.stats?.filtered_segments ?? -1) +
        (result.deblocking?.stats?.unfiltered_segments ?? -1) ===
        result.deblocking?.stats?.edge_segments;
    console.log("[selftest] get_deblocking_analysis OK:", deblockingOk);
    const codecExtendedInfoOk =
      result.codecExtendedInfo?.frame_index === 5 &&
      (result.codecExtendedInfo?.l0_refs?.length ?? 0) > 0 &&
      result.codecExtendedInfo?.l0_refs?.[0]?.frame_index < 5 &&
      result.codecExtendedInfo?.l0_refs?.[0]?.long_term === false &&
      (result.codecExtendedInfo?.qp_histogram?.length ?? 0) > 0;
    console.log("[selftest] get_codec_extended_info OK:", codecExtendedInfoOk);
    const residualAnalysisOk =
      result.residualAnalysis?.frame_index === 0 &&
      (result.residualAnalysis?.block_residuals?.length ?? 0) > 0 &&
      result.residualAnalysis?.coefficient_stats?.energy >= 0;
    console.log("[selftest] get_residual_analysis OK:", residualAnalysisOk);
    const contextMenuItemsOk =
      (result.contextMenuItems?.items?.length ?? 0) === 3 &&
      result.contextMenuItems?.items?.find(
        (i: { id: string; enabled: boolean }) => i.id === "export_bundle",
      )?.enabled === true;
    console.log("[selftest] get_context_menu_items OK:", contextMenuItemsOk);
    const evidenceBundleOk =
      result.evidenceBundle?.success === true &&
      (result.evidenceBundle?.files_created?.length ?? 0) > 0 &&
      // written under the dialog's folder, not under the renderer-supplied `outputDir`
      String(result.evidenceBundle?.bundle_path).startsWith(tempDir) &&
      !existsSync(smuggledEvidenceDir);
    // Real end-to-end proof of the 2026-08-11 screenshot-capture addition: not just that the
    // export succeeded, but that a real captured screenshot (via the actual
    // bitvue:captureScreenshot -> capturePage() path, not a mock) made it into the bundle as an
    // actual file on disk.
    const evidenceBundleScreenshotOk =
      result.evidenceBundle?.files_created?.some(
        (f: string) => f === "screenshots/screenshot_0000.png",
      ) === true &&
      existsSync(
        path.join(
          result.evidenceBundle.bundle_path,
          "screenshots/screenshot_0000.png",
        ),
      );
    console.log(
      "[selftest] export_evidence_bundle OK:",
      evidenceBundleOk,
      " screenshot included:",
      evidenceBundleScreenshotOk,
    );
    console.log(
      "[selftest] debug YUV: load OK:",
      debugYuvLoadOk,
      " reference bytes match decoded OK:",
      debugYuvReferenceOk,
      " metrics (no mismatch) OK:",
      debugYuvMetricsOk,
      " diff (all-zero) OK:",
      debugYuvDiffOk,
      " find_first_diff (none found) OK:",
      debugYuvFindFirstDiffOk,
      " whole-stream metrics OK:",
      debugYuvMetricsAllOk,
      " save dialog IPC OK:",
      saveTextFileOk,
    );
    console.log("[selftest] result:", JSON.stringify(result, null, 2));
    console.log(
      "[selftest] document title (real frontend's <title>, not the placeholder's):",
      result.documentTitle,
    );
    console.log(
      "[selftest] #root child count (proves the React bundle actually executed, not just that the HTML shell loaded):",
      result.rootChildCount,
    );
    console.log("[selftest] expected hex bytes:", expectedHex);
    console.log("[selftest] actual   hex bytes:", result.hexBytesHex);
    console.log(
      "[selftest] BYTE_EXACT_MATCH:",
      expectedHex === result.hexBytesHex,
    );
    console.log(
      "[selftest] select_frame OK:",
      selectOk,
      " close_stream OK:",
      closeOk,
    );
    console.log(
      "[selftest] index_stream OK:",
      indexOk,
      " get_stream_info OK:",
      streamInfoOk,
      " get_frames_chunk OK:",
      framesChunkOk,
      " get_frame_syntax OK:",
      frameSyntaxOk,
      " get_timeline OK:",
      timelineOk,
    );
    console.log("[selftest] #root mounted OK:", rootMountedOk);
    const noConsoleErrorsOk = consoleErrors.length === 0;
    if (!noConsoleErrorsOk) {
      console.log("[selftest] renderer console errors (FAIL):", consoleErrors);
    }
    console.log("[selftest] no renderer console errors OK:", noConsoleErrorsOk);
    process.exitCode =
      expectedHex === result.hexBytesHex &&
      selectOk &&
      closeOk &&
      indexOk &&
      streamInfoOk &&
      framesChunkOk &&
      frameSyntaxOk &&
      timelineOk &&
      rootMountedOk &&
      debugYuvLoadOk &&
      debugYuvReferenceOk &&
      debugYuvMetricsOk &&
      debugYuvDiffOk &&
      debugYuvFindFirstDiffOk &&
      debugYuvMetricsAllOk &&
      saveTextFileOk &&
      frameAnalysisOk &&
      av1FeaturesOk &&
      codingFlowOk &&
      deblockingOk &&
      codecExtendedInfoOk &&
      residualAnalysisOk &&
      contextMenuItemsOk &&
      evidenceBundleOk &&
      evidenceBundleScreenshotOk &&
      noConsoleErrorsOk
        ? 0
        : 1;
  } catch (err) {
    console.error("[selftest] FAILED:", err);
    process.exitCode = 1;
  } finally {
    rmSync(tempDir, { recursive: true, force: true });
    // app.quit() is a graceful, cancelable *request* to quit and does not take an exit code --
    // it does not reliably propagate a previously-set process.exitCode to the actual OS exit
    // code. app.exit(code) is the immediate, forceful API that actually honors it.
    app.exit(process.exitCode === undefined ? 0 : Number(process.exitCode));
  }
}
