# Bitvue VQA Parity Checklist

Phase 12 tracking for VQ Analyzer feature parity (V14 spec §7.3): validation strategy, test sources, and
regression gating. **Feature/status items no longer live here.** Every former checklist row is now an item in
`docs/specs/features.yaml`, which is the only status source of truth. Legacy IDs (L1-*, IA-*, OV-*, CMP-*, CTX-*,
PERF-*, EVB-*, DIV-*, INT-*, EDGE-*, PNL-*) are kept in each item's `legacy_ids`.

See also: `docs/specs/features.yaml` (status source of truth) · `VQA_PARITY_SPEC_V3.md` (backend/codec spec) ·
`COMPETITOR_FEATURE_MATRIX.md` (per-product matrix) · `UX_PARITY_MATRIX.md` (UI/UX contracts, overlay colour
scale, shortcuts) · `DEVELOPMENT_PHASES.md` (roadmap).

## Status summary (features.yaml, 2026-10-05)

Computed with PyYAML over `items[]` in `docs/specs/features.yaml`: total by `status`, then by `priority` × `status`.

377 items — done 110 · partial 158 · todo 103 · dropped 6. By priority: P0 33 (24 done / 8 partial / 1 todo) ·
P1 117 (50/61/6) · P2 146 (29/69/48) · P3 81 (7/20/48, 6 dropped). The single biggest blocker is `INFRA-001`
(desktop sidecar/indexer only wired for AV1/IVF).
Dated fix/verification notes from the old Layer tables: `docs/history/parity-checklist-log.md`.

## Ground rules

- Code wins over docs. Before you mark anything done, grep for the sidecar command
  (`crates/bitvue-sidecar/src/request_dispatch.rs`), the mounted UI (`frontend/App.tsx`) or the CLI subcommand.
- `src-tauri` was deleted on 2026-08-08 (Tauri→Electron). A status that rests only on Tauri-era code
  (`src-tauri/src/commands/*.rs`, frontend `@tauri-apps/api` `invoke()` calls) shows that the design was done, not
  that the feature ships.
- Codec scope (`INFRA-001`; true on 2026-10-05): the desktop indexing and overlay pipeline (`index_stream`, `get_frame_analysis`) handles
  IVF/AV1 only. HEVC/AVC/VP9 parsing and overlay extraction exist in their crates and are exercised through the
  CLI, but they are not wired into the desktop app.

## Parity validation strategy & test sources

### Reference test-bitstream sources

| Codec | Source | URL / note |
|---|---|---|
| HEVC | JCT-VC HM official test set | MPEG/ITU-T FTP |
| VVC | VTM official test set | https://vcgit.hhi.fraunhofer.de/jvet/VVCSoftware_VTM |
| AV1 | AOM test vectors | https://storage.googleapis.com/aom-test-data/ |
| VP9 | Chrome/WebM test vectors | https://chromium.googlesource.com/webm/vp9-test-vectors |
| AVC | JM/x264 test set | self-generate recommended |
| MPEG-2 | MPEG official | self-generate recommended |
| AVS3 | AVS official | http://www.avs.org.cn/ |

Self-generated sequences (ffmpeg), for codecs with no public vector:
```bash
ffmpeg -i input.mp4 -c:v libx265 -x265-params "ctu=64:qp=28" output_hevc.mkv   # HEVC
ffmpeg -i input.mp4 -c:v libaom-av1 -cpu-used 4 output_av1.mkv                  # AV1
ffmpeg -i input.mp4 -c:v libvpx-vp9 -b:v 2M output_vp9.webm                     # VP9
ffmpeg -i input.mp4 -c:v libx264 -profile:v high output_avc.mp4                 # AVC
```

### Verification tiers

| Tier | Goal | Method | Tolerance |
|---|---|---|---|
| 1. Parsing accuracy | Syntax values match the reference 100% | Parse the same file with HM/VTM/dav1d, dump QP/MV/partitions to JSON, diff against Bitvue | exact |
| 2. Overlay visual accuracy | Overlay colour/position matches VQ Analyzer | Screenshot the same frame in both tools, pixel-compare | ±2 RGB, ±1px |
| 3. Value accuracy | PSNR/SSIM/QP match the reference | Compute in Debug YUV mode, compare against the ffmpeg `psnr`/`ssim` filters | ±0.01 dB PSNR, ±0.0001 SSIM |
| 4. UX behaviour | Click/keyboard/zoom match the original | Checklist-based manual test | — |

AV1 `Provenance::Verified` (sidecar `provenance: "verified"`, no status-bar notice) is not Tier 1: it is the spec 8.2.4
end-of-tile check the app runs on its own, and small-tile desyncs pass it (#871). Tier 1 for AV1 tile syntax is the
dav1d symbol-trace comparison in `crates/bitvue-av1-codec/src/overlay_extraction/cu_parser/oracle_test.rs`.

Planned automation per tier (names from the original plan): Tier 1 `cargo test --test syntax_parity -- --test-threads=1`,
Tier 2 `scripts/parity_screenshot_compare.py`, Tier 3 manual/scripted, Tier 4 Playwright E2E. Status: `QA-009`
(on 2026-10-05 none of these existed and Playwright was not a dependency). UX
behaviour is verified today with vitest component tests, plus real-Electron screenshot runs driven by the
`BITVUE_ELECTRON_SCREENSHOT*` env hooks in `bitvue-desktop/electron/screenshot.ts` (CLICK_TAB, CLICK_SELECTOR, KEY,
MOUSEMOVE, CTRL_WHEEL, CONTEXT_MENU, WINDOW_SIZE, OPEN_DEPENDENT). Known harness limit: CLICK_SELECTOR sends
`mousedown` + `.click()` but no real `mouseup`/`mouseenter` sequence, so you can't screenshot-verify drag
interactions. Cover those with component tests instead.

### Pre-release per-codec checks and release gates

> Feature/status items for this section live in `docs/specs/features.yaml` (area: qa/perf/infra/decode; source
> "PARITY_CHECKLIST.md §Pre-release parity checklist" / "§Release-gate checklist").

Checks that already have a feature ID point to that item: NAL/OBU/frame-header match → the L1 codec items;
partition/QP/MV/CDEF/LR/film grain → the OV overlay items. The checks with no ID are separate QA items: HEVC
SPS/PPS/slice header, SAO, deblocking, Stats tab; VVC dual-tree/LMCS/ALF/CCLM (blocked on vvdec); VP9 segment map
and probability tables. The release gates are also items: no unwrap in data paths, typed errors + never-blank
panels, decoder-failure degradation, stable IDs, deterministic Hex→Syntax, overlay toggle under 50 ms, release-notes
template, lockcheck in CI.

`VERSIONING_POLICY.md` from the `_import_v14` pack was skipped as low-value: it is generic semver and doesn't
map to Bitvue's 0.x versioning.

## Feature layers (index only)

> Feature/status items for this section live in `docs/specs/features.yaml`.

| Former layer | Scope | Legacy IDs |
|---|---|---|
| 1 Codec parsing & frame extraction | CLI-level AV1/HEVC/AVC/VP9 extraction, stats, MD5, resilience | L1-* |
| 2 Visualization modes (IA) | coding flow, timeline, syntax tree, selection info, hex, status | IA-01..06 |
| 3 Overlay modes | QP/MV/partition/CBF/transform/prediction/CDEF/LR/film grain/super-res | OV-01..10 |
| 4 Keyboard shortcuts | navigation, file, fullscreen, selection, channel, F-key modes, zoom | — (grouped items) |
| 5 Export & CLI | YUV/Y4M dump, MD5, PSNR, batch, JSON/CSV/MD export | — |
| 6 Dual-stream compare & metrics | A/B sync, split, diff, first-diff, BD-rate, VMAF, APV, AV3, CABAC | CMP-01..10 |
| 7 UX interaction contracts | context menus, display/decode order, perf budget, evidence bundle | CTX-01/02, PERF-01, EVB-01 |
| 8 Data/viz completeness | timestamps, diagnostics, SEI/HDR, complexity, ref depth, HRD, concealment, PSNR series | DIV-01..08 |
| 9 Per-panel interaction contracts | Player/Timeline/Hex/Metrics/RefGraph/Trees + deferred Tier 3 candidates | INT-01..06 |
| 10 Robustness & edge cases | panel error isolation, request cap, PTS badge, coverage legend, index gating, selection z-order | EDGE-01..06 |
| 11 Panel visual parity (Timeline/Filmstrip vs VQ Analyzer) | resizable filmstrip, reference arrows, Frame Sizes/HRD/Enhanced/B-Pyramid fixes | PNL-01..13 |

Out of scope, by design: broadcast QC (live TS conformance TR 101290, SCTE-35, CableLabs), captions
(EIA-608/708, DVB), and audio codec/loudness analysis. See `VQA_PARITY_SPEC_V3.md` §1.5.

## Recurring patterns (read before diagnosing a gap)

- **Engine built but never wired.** A real backend module exists, sometimes a large and well-tested one, but it is
  constructed only in tests. Examples: `MetadataInspector`, reorder detection in `insight_feed.rs`, `HrdModel`,
  `qp_heatmap` coverage, `IndexReadyGate`, `overlay_stack.rs`, `PerfBudgets`, `lockcheck.rs`, and the
  HEVC/AVC/VP9 overlay extractors. Before you assume any engine-crate module is live, check for a production
  caller (sidecar command → bridge → mounted component).
- **Live engine, broken joints.** This is different from dead code. DIV-02's event pipeline (`event::Diagnostic`)
  was real but broke at three joints: Debug-string wire serialization, per-frame parse failures that were silently
  swallowed, and the frontend discarding the `indexStream` return value. Tell "genuinely dead" apart from "wire or
  frontend joint broken" before you scope the work.
- **Designed affordance ring around a working core.** In the per-panel contracts (Layer 9), click-select works,
  but most of the documented hover tooltips, drag-range, semantic zoom and rich context menus were never built.
  Here the frontend interaction code is what's missing, not the engine.
- **Dead Tauri-era UI.** Examples true on 2026-10-05 (see `UI-009`, `UX-006`, `EXP-002` for current status). Some components still call `@tauri-apps/api` `invoke()` and are unmounted:
  `ReferenceGraphPanel`. Some keyboard handlers dispatch CustomEvents that nothing listens
  to (Ctrl+S, Ctrl+Z, Ctrl+C, Escape clear-selection). If a file or a key binding exists, that doesn't mean the
  feature works.
- **Static screenshots miss interaction bugs.** The PNL-02..05 reference-arrow bugs and the passive-wheel
  `preventDefault` error only showed up through live interaction or the real Electron console. jsdom
  `fireEvent.wheel` doesn't reproduce passive listeners. Screenshots at default state can't catch selection-dependent
  rendering either.
- **Unit-conversion traps in codec data.** AV1 `ref_frame_idx` holds DPB slot numbers, not frame indices (PNL-03).
  `IvfHeader::framerate_num`/`framerate_den` are swapped relative to their on-disk meaning (fixed at the use sites,
  field names left as they are). Validate against a real fixture: frame N and frame N+40 must not show identical
  references.

## Regression suite

- CI-enforced since 2026-07-31: the `.github/workflows/ci.yml` job `parity-regression` runs
  `scripts/parity_check.sh --local` on PRs that touch Rust. The CI run is the ground truth.
- Local runs: `./scripts/run_regression_suite.sh` (does `cargo test --workspace --exclude abseil --lib --tests`)
  and `./scripts/parity_check.sh --local`. Never use `cargo test -p <crate> --lib` alone, because it skips the
  `tests/` integration binaries.
- `parity_check.sh` sections: 1 AV1 local fixture, 2 auto-detect, 3 error handling, 4 HEVC, 5 AVC, 6 VP9,
  7 optional AOM public vectors (download, full run only).
- CLI parity tests: `crates/bitvue-cli/tests/parity_test.rs` (AV1 decode/stats/md5/max-frames/autodetect, plus
  empty/garbage/wrong-codec resilience for HEVC/AVC/VP9).

## Fixture files

`test_data/` is generated with ffmpeg testsrc (synthetic, 320×240):

| File | Codec | Notes |
|---|---|---|
| `test_data/av1_test.ivf` | AV1 IVF | 250 frames, IPPP (no reordering), PTS 0..249 sequential, no HDR/timing info |
| `test_data/av1_rav1e_testsrc2.ivf` | AV1 IVF | 12 frames, 22 KB, rav1e 0.8.1 (default settings) from `ffmpeg -f lavfi -i testsrc2=size=320x240:rate=30 -frames:v 12 -pix_fmt yuv420p` (generated pattern, regenerates byte-identically); typical encoder output: every frame updates CDFs at frame end (`refresh_context=1`), `primary_ref_frame` chain, key frame with loop restoration. dav1d 1.5.1 per-frame symbol digests pinned in `cu_parser.rs` (`rav1e_clip_*`); encoder flags not recorded |
| `test_data/av1_aomenc_testsrc2.ivf` | AV1 IVF | 13 frames (one hidden), 17 KB, aomenc (libaom, version not recorded) from the same generated `testsrc2` pattern as the rav1e clip; IntraBC and delta-q on the key frame, compound + jnt_comp + masked compound, `enable_dual_filter=0`. Per-frame dav1d 1.5.1 symbol digests pinned in `cu_parser.rs` (`aomenc_clip_*`); encoder flags not recorded |
| `test_data/av1_svtav1_testsrc2.ivf` | AV1 IVF | 12 frames, 16 KB, SVT-AV1 4.2.0 from the same generated pattern; IntraBC on the key frame, hierarchical references, interintra, `enable_dual_filter=0`. Per-frame dav1d 1.5.1 symbol digests pinned (`svt_av1_clip_*`); encoder flags not recorded |
| `test_data/av1_aomenc_tiles5.ivf` | AV1 IVF | 12 frames, 10 KB, aomenc 3.15.1 `--cpu-used=8 --tile-columns=3 --tile-rows=2 --lag-in-frames=8 --end-usage=q --cq-level=40` from the first 12 frames of the generated `testsrc2` pattern (320x240): 5 tile columns x 2 tile rows (`TileColsLog2` 3), one-byte tiles, `context_update_tile_id` CDF save. Per-frame dav1d 1.5.1 symbol digests pinned (`aomenc_five_tile_columns_clip_*`) |
| `test_data/av1_aomenc_tilegroups.ivf` | AV1 IVF | 12 frames, 9 KB, aomenc 3.15.1 `--cpu-used=8 --tile-columns=1 --tile-rows=1 --num-tile-groups=2 --lag-in-frames=8 --end-usage=q --cq-level=40`, same pattern: 2x2 tiles; each frame is a FrameHeader OBU and two TileGroup OBUs (`tile_start_and_end_present_flag`). Per-frame dav1d 1.5.1 symbol digests pinned (`aomenc_two_tile_groups_clip_*`) |
| `test_data/av1_aomenc_globalmotion.ivf` | AV1 IVF | 30 frames, 35 KB, aomenc 3.15.2 `--cpu-used=1 --enable-global-motion=1 --lag-in-frames=0 --end-usage=q --cq-level=30` from a generated `testsrc2` zoom (352x288): ROTZOOM global motion on frames 4, 8, 16, 24, 28, the only clip with `gm_type != IDENTITY`. All 30 frames verified (`the_global_motion_clip_decodes_verified_on_every_frame`; #324 fixed) and identical to dav1d symbol for symbol (`the_global_motion_clip_decodes_symbol_for_symbol_like_dav1d`) |
| `test_data/av1_aomenc_superres.ivf` | AV1 IVF | 31 frames, 66 KB, aomenc 3.15.2 `--cpu-used=6 --end-usage=q --cq-level=30 --superres-mode=1 --superres-denominator=9 --superres-kf-denominator=9` from a generated `testsrc2` (352x288): every frame coded 313 wide and upscaled, every inter reference scaled, loop restoration on. The only clip with `use_superres`. Checked by tile-padding conformance; all 31 frames verified (`the_superres_clip_decodes_verified_on_every_frame`) and identical to dav1d symbol for symbol (`the_superres_clip_decodes_symbol_for_symbol_like_dav1d`) |
| `test_data/av1_aomenc_superres12.ivf` | AV1 IVF | 31 frames, 50 KB, the superres clip's command with denominator 12 (coded 235 wide): inter blocks of 128x128 with a residual, read one 64x64 chunk at a time (luma, U, V per chunk; spec 5.11.34). Identical to dav1d symbol for symbol (`the_superres_denominator_12_clip_decodes_symbol_for_symbol_like_dav1d`; #327) |
| `test_data/av1_aomenc_superres_random.ivf` | AV1 IVF | 31 frames, 54 KB, `--superres-mode=2` from the same `testsrc2` (352x288): a denominator per frame, coded 176-352 wide, so almost every inter frame has references of another `MiCols`/`MiRows`, which offer no temporal motion vectors (spec 7.9.2). Identical to dav1d symbol for symbol (`the_per_frame_superres_clip_decodes_symbol_for_symbol_like_dav1d`; #328) |
| `test_data/av1_aomenc_filmgrain.ivf` | AV1 IVF | 11 frames, 16 KB, `--film-grain-test=5` from the same `testsrc2`: grain on every shown frame, scaling points for Y/Cb/Cr, `update_grain = 0` on 9 frames (parameters loaded from the slot the key frame refreshed, spec `load_grain_params`). Tile decode identical to dav1d symbol for symbol, and every `film_grain_params()` field equal to dav1d's own print of `hdr->film_grain.data` (`the_film_grain_clip_*`; #149) |
| `test_data/av1_aomenc_filmgrain_cfl.ivf`, `test_data/av1_aomenc_filmgrain_luma.ivf` | AV1 IVF | 11 frames each, 17 KB, `--film-grain-test=15` (`chroma_scaling_from_luma`) and `=6` (14 luma points, no chroma points). Same two checks (`the_chroma_scaling_from_luma_film_grain_clip_*`, `the_luma_only_film_grain_clip_*`). The other 13 test vectors (1-16) were compared once against dav1d and match; film grain pixel synthesis is not implemented (the decoder gets pre/post-grain frames from dav1d's `apply_grain`) |
| `test_data/av1_aomenc_194x72.ivf` | AV1 IVF | 11 frames (one hidden), 4.5 KB, aomenc 3.15.2 `--cpu-used=6 --end-usage=q --cq-level=30 --limit=10` from a generated `testsrc2` at 194x72: `MiCols` (50) is one 4x4 column more than `ceil(194 / 4)`, which the saved motion field must follow. Identical to dav1d symbol for symbol (`the_194x72_clip_decodes_symbol_for_symbol_like_dav1d`; #327) |
| `test_data/av1_aomenc_114x136_palette.ivf` | AV1 IVF | 2 frames, 1.6 KB, aomenc 3.15.2 with palette on and most other tools off (command in `test_data/README.md`) from a generated `testsrc2` at 114x136: 32x32 blocks reach past the right edge, whose coefficient contexts are neither stored nor read (spec 5.11.39). Identical to dav1d symbol for symbol (`the_114x136_palette_clip_decodes_symbol_for_symbol_like_dav1d`; #327) |
| `test_data/av1_aomenc_segmentation_palette.ivf` | AV1 IVF | 8 frames, 128x128, aomenc `--aq-mode=1`: segmentation on every frame (78 key-frame blocks outside segment 0), 63 palette blocks. All 8 frames `Verified` on the sidecar path (`tests/tool_fixtures.rs`; #62) and identical to dav1d symbol for symbol (`the_tool_fixture_clips_decode_symbol_for_symbol_like_dav1d`; #871) |
| `test_data/av1_aomenc_skipmode_palette.ivf` | AV1 IVF | 8 frames, 128x128, aomenc `--tune-content=screen` on a tiled `testsrc2` crop: 8 key-frame palette blocks, `skip_mode_present` on frame 4 with 4 skip-mode blocks; inter frames set `force_integer_mv` with 2-3 byte tiles. All 8 frames `Verified` (`tests/tool_fixtures.rs`; #62) and identical to dav1d symbol for symbol (#866). With #866 put back, frames 1-3 and 5-7 desync from dav1d yet stay `Verified` (`verified_does_not_see_the_866_desync`; #871) |
| `test_data/av1_svtav1_intrabc_allowed.ivf` | AV1 IVF | 3 frames, 128x128, SVT-AV1 `--scm 1 --enable-intrabc 1`: key frame sets `allow_intrabc` but no block copies. All 3 frames `Verified` (`tests/tool_fixtures.rs`; #62) and identical to dav1d symbol for symbol (`the_tool_fixture_clips_decode_symbol_for_symbol_like_dav1d`; #871) |
| `test_data/av1_aomenc_intrabc_glyphs.ivf` | AV1 IVF | 2 key frames, 320x192, aomenc 3.15.3 `--tune-content=screen` on a generated text page (repeated 8x8 glyphs): 231 of 243 blocks per frame use intra block copy, the only clip where they do. Both frames `Verified`; vectors whole-sample, in-frame, above or left of the block (`blocks_that_copy_from_the_decoded_area_are_read_in_step`; #62); identical to dav1d symbol for symbol (`the_tool_fixture_clips_decode_symbol_for_symbol_like_dav1d`; #871) |
| `test_data/av1_aomenc_lossless_tiled.ivf`, `test_data/av1_aomenc_lossless_testsrc2.ivf` | AV1 IVF | 3 frames each, 128x128, aomenc `--lossless=1` (CodedLossless, 4x4 WHT in every plane). Every frame `Verified` (`tests/tool_fixtures.rs`; regression for #388) and identical to dav1d symbol for symbol (`lossless_tiled`: #866; `lossless_testsrc2`: #871). `lossless_tiled` frames 1-2 stay `Verified` with #866 put back (`verified_does_not_see_the_866_desync`) |
| `test_data/hevc_test.hevc` | HEVC Annex B | 7.5 KB |
| `test_data/avc_test.h264` | AVC Annex B | 7.4 KB, VUI `nal_hrd_parameters_present_flag=0` |
| `test_data/vp9_test.ivf` | VP9 IVF | 11.4 KB |

These fixtures have known coverage gaps: no B-frame/reordered stream, no non-Ok PTS, no HDR metadata, no HRD
params, and no second distinct AV1 encode for A/B diff (CMP-04 used a `manual_offset` misalignment instead). Features that depend on
these (forward-ref arrows, PTS badge Warn/Bad, SEI/HRD panels, A/B diff on different encodes) are verified by
unit tests only.
