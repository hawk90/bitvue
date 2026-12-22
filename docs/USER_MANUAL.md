# Bitvue User Manual

Bitvue opens a video bitstream (a compressed video file) and shows **how each frame was compressed**. It does not just play
the picture: it shows the coding information behind it (block partitioning, prediction, transforms, filters, reference
structure, QP and more).

This manual explains how to use the application and what a screen looks like when everything works. Development status is
tracked in `docs/specs/features.yaml`. Where the application differs from what is described here, the difference is listed
in [Known issues](#known-issues) with its issue number.

- Screen layout and terminology follow the VQ Analyzer user guide (v7.10.0).
- Supported in the desktop app: **AV1 in IVF files**. Other codecs cannot be opened in the app yet (see [Features by codec](#features-by-codec)).
- The screens in this manual were checked with the sample clip `test_data/av1_aomenc_testsrc2.ivf` (320x240, 12 frames).

## 1. Getting started

1. Start the application and choose `File` > `Open bitstream...` to open an `.ivf` file.
2. When indexing (building the frame list) finishes, every part of the window is filled in.
3. To compare with a second stream of the same format, choose `File` > `Open dependent bitstream...`.

With the sample clip, a healthy screen looks like this:

| Where | Expected |
|---|---|
| Filmstrip title | `FILMSTRIP (12 FRAMES)` |
| Top right of the timeline | `0 / 12` |
| `INFO` panel | `Frames: 12`, `Current Frame: 0`, the file path |
| Status bar at the bottom | the file path and `12 frames` |

## 2. Window layout

```
┌──────────────────────────────────────────────┐
│ TIMELINE   one colored cell per frame        │  overview
│ FILMSTRIP  frame thumbnails (or other views) │  pick a frame
├───────────┬──────────────────────────────────┤
│ Stream    │ toolbar: move / play / Mode /    │
│ Tree      │          Overlay                 │
│ Syntax    │                                  │
│ Detail    │   player (screen of the Mode)    │
├───────────┴──────┬──────────┬────────┬───────┤
│ INFO             │ DETAILS  │ STATS  │ DIAGNOSTICS │  frame information
├──────────────────┴──────────┴────────┴───────┤
│ status bar: file path, frame count           │
└──────────────────────────────────────────────┘
```

| Area | Purpose |
|---|---|
| `TIMELINE` | One cell per frame. The current frame is highlighted and `current / total` is shown at the top right. Red is an I (key) frame, green is a P frame |
| `FILMSTRIP` | A row of frame thumbnails. The current frame has a white border. The drop-down at the top right changes the view ([chapter 4](#4-filmstrip-views)) |
| Toolbar | Frame navigation buttons, frame number box (`n / total`; frame numbers start at 0, see [chapter 3](#3-moving-between-frames)), play, speed (`1x`), codec badge (`AV1`), `Mode`, `Overlay`, then at the right end fit to window, zoom out, zoom level, zoom in, reset zoom. At 1280x800 the AV1 toolbar is one row; on a narrower window it wraps to a second row (900x600: `Overlay` buttons on the left and zoom on the right of row 2) instead of hiding controls past the window edge (#708) |
| Player | The picture for the selected `Mode`. The bottom line shows `Frame n / total`, `Zoom`, the mode name and `Paused`. The picture opens fitted to the player area and stays fitted when the window or a panel divider changes size: 320x240 opens at `97%` at 1280x800 and at `43%` at 900x600, whole and centered, in every mode including `F5 — Loop Filter` (#952) and the `Mode` menu's `Residuals` heatmap and `AV1 Features` CDEF / loop-restoration maps (each map in a box the player area's height; the numbers are below it, #962). These two `Mode` menu entries have no F-key: the `Mode` drop-down then reads `Residuals` / `AV1 Features` and the bottom line `residuals` / `av1 features` (#979). In `AV1 Features`, a frame without CDEF (sample clip frame 0, intra block copy) reads `Blocks: 0`, `CDEF: disabled`, with `CDEF disabled for this frame` in the map box (#980). On other frames the CDEF map colors each 8x8 block by the strength set its 64x64 area uses (`cdef_idx`), grey where the block is skipped (not filtered) and dark grey where the 64x64 area coded no set; hover a block for its position, set and strengths. Sample clip frame 1 reads `Blocks: 1,200`, `Filtered: 57`, `Skipped: 1,143`, `Avg Y Pri (filtered): 1.00`, legend `CDEF set 0: Y 1/1, UV 8/2`; `av1_aomenc_globalmotion.ivf` frame 16 uses four sets (`Filtered: 410`). The strengths are the ones the frame header signals; CDEF direction and variance are not shown, because they are computed from the picture before CDEF, which the app does not have (#983, #987). If the frame decodes only part-way, the map shows the blocks reached and says so. Zoom in/out, `2` (100%), `3` (200%), reset and Ctrl+wheel set a fixed zoom, which then stays until fit to window (`1` or the toolbar button) |
| Left side | `Stream Tree` (the frame list as a tree) and `Syntax Detail` (the syntax of one frame) |
| Four bottom panels | `INFO`, `DETAILS`, `STATS`, `DIAGNOSTICS` |

## 3. Moving between frames

| How | Result |
|---|---|
| Keyboard `Left` / `Right` | Previous / next frame |
| Navigation buttons in the toolbar | First, previous, next, last frame |
| Frame number box | Type a frame number. Every panel numbers frames from 0, so the last frame of a 12-frame stream is 11 and reads `11 / 12`. The number in the box, the timeline (`6 / 12`), the status line (`Frame 6 / 12`), `INFO` `Current Frame`, the filmstrip header (`Frame 6`), the thumbnail label and `D:`/`C:` badges, Syntax Detail `Frame:`, the Stream Tree (`Frame #6`) and `Go to Frame` (Ctrl+G, `0` to `11`) are the same number for the same frame (#706) |
| Click a thumbnail | Goes to that frame (the player, `INFO`, `DETAILS` and the reference arrows all update) |
| Play button and speed (`1x`) | Present in the toolbar (playback itself is listed in [Features not yet verified](#10-features-not-yet-verified)) |

When the current frame is a P frame, **reference arrows** are drawn in the filmstrip. Lines run from the current frame to
the frames it references, labelled `REF0` (LAST) to `REF6` (ALTREF). A reference points to the frame that *shows* the
referenced picture, which can be a later frame: the sample clip decodes the pictures of frames 11, 5 and 2 hidden in
packet 1, before frame 1 (sample clip, frame 3: `REF0` points to frame 2, `REF1` to frame 1, `REF2`, `REF3` and `REF5`
to frame 0, `REF4` to frame 5, `REF6` to frame 11, #953). References to the same frame share one line and one label
with the prefix once (`REF2,3,5`). Labels never cover each other: each sits on its own line, moved along it away from
the others; one that does not fit is cut with `…` or left out, and hovering a label shows the full slot list
(`Frame 3 → frame 0: REF2, REF3, REF5`). At 900x600 the lowest label can sit half below the filmstrip's lower edge (see
the next paragraph) (#981). The referenced thumbnails get a solid orange outline (no glow or blinking, #946). Hovering over a thumbnail shows a tooltip with the frame number, type, `Size`, `PTS`, `Temporal` and
`References`. The type is a small badge (text, tinted fill and outline in the frame-type colour of the current theme); the
same badge is used in Syntax Detail `Type:` and Selection Info (#611).
The filmstrip opens 210px tall, enough for the deepest AV1 reference stack (7 lines) at the default window size (1280x800)
and above. On a window shorter than 700px it opens at 30% of the window height so the player keeps its room, and the
deepest lines can sit below its lower edge (900x600, sample clip frame 6: five of its seven lines visible); scroll the
filmstrip down or drag its lower edge (#698).

## 4. Filmstrip views

Choose a view with the drop-down at the top right of the filmstrip (it shows `Thumbnails` by default).

| View | What it shows | How to read it |
|---|---|---|
| `Thumbnails` | Frame thumbnails | Red border = I, green border = P. The `D:` and `C:` numbers are display and coding order |
| `Frame Sizes` | A bar per frame | Taller bars cost more bits. The left axis is size (`BITRATE`), the right axis is QP. The `Series` button in the filmstrip header (left of `Frame n`) opens a draggable panel below it that switches `Bitrate Bar`, `Bitrate Curve`, `Avg Size`, `Min Size`, `Max Size`, `Moving Avg`, `Block Min QP` and `Block Max QP` on and off; press `Series` again to close it. The panel is closed when the view opens, so it covers nothing (#712) |
| `B-Pyramid` | Reference hierarchy | Frames are dots, one row per level (level 0 at the bottom). Red = I, green = P. Arrows run from the selected dot straight to the dots it references; a reference on the same row arcs over the row, higher for farther dots. Lines have no labels: hover a line for the reference name (`LAST`, `GOLDEN`, ...) and the two frame numbers. `Show All Refs` also draws every other frame's references, dimmed |
| `HRD Buffer` | Decoder smoothing buffer over time | Runs the AV1 decoder model (spec Annex E) for the first operating point and plots the bits in the smoothing buffer against time, the buffer size limit, and the selected frame's removal. AV1 signals no bit rate or buffer size: both are the limits of the stream's level, tier and profile (Annex A.3). Each frame's arrival and removal times come from the signaled `decoder_buffer_delay`, `encoder_buffer_delay`, `low_delay_mode_flag`, `num_units_in_decoding_tick` and every frame's `buffer_removal_time` (decoding schedule mode, aomenc `--timing-info=model`), or from when a frame buffer is free (resource availability mode: `timing_info` with an equal picture interval and no decoder model, aomenc `--timing-info=constant`). The header counts frames that break a requirement of Annex E.6 (underflow, overflow, `decoder_buffer_delay` limits, late decode or display); hover a frame for its times and violations. For a stream with no timing, and for AVC and HEVC, it shows `No HRD information in this stream.` ([Known issues](#known-issues)) |
| `Enhanced` | GOP and scene navigation | `GOP` previous/next buttons, `SCENE` previous/next buttons and scene-change markers. A GOP start is a solid yellow line down the left edge of its first card, in both themes (#970) |

## 5. Player modes (`Mode`)

Change the mode with the `Mode` drop-down or the keys `F1` to `F10`. Each mode draws a different part of the bitstream on top
of the picture. **If the stream does not use a tool, its mode simply shows `...: disabled` in the middle of the screen.** That
is not a fault.

| Key | Mode | What it shows | How to read it |
|---|---|---|---|
| `F1` | `Coding Flow` | Block partition (split) boundaries | Dense lines are heavily split (complex) areas. The top-left label gives the block count (`Blocks`) and the superblock size (`SB`) |
| `F2` | `Predictions` | The prediction mode of each block | Intra frames are colored by intra mode, named as in the AV1 spec without `_PRED` (`DC`, `V`, `H`, `D45` ... `D203`, `D67`, `SMOOTH`, `SMOOTH_V`, `SMOOTH_H`, `PAETH`). Inter frames are colored by inter mode (`NEWMV`, `NEARESTMV`, `NEARMV`, `GLOBALMV`, `Compound`). See the legend at the bottom right: one swatch per mode present, wrapping to more rows when the picture is narrower than the legend (sample clip frame 1: `DC`, `SMOOTH`, `NEWMV`, `NEARESTMV` / `NEARMV`, `Compound` on two rows, #710). The top-left label (`Blocks`, `Modes`) never covers the legend: on a small picture it is shrunk into the free space, and where the legend fills the picture (136x72) it is left out; the counts are in the Stats panel (#961) |
| `F3` | `Transform` | Transform block sizes | Colored grid per size with counts (for example `8x8 (78)`, `64x64 (88)`), legend at the bottom right laid out like `F2`'s. The top-left label gives `Blocks` and `Types` |
| `F4` | `Reconstruction` | The reconstructed picture before the loop filters | The picture as it was before any loop filter was applied |
| `F5` | `Loop Filter` | The deblocking filter | The picture with the luma transform edges drawn over it (one sample thick): green where the edge allows a filter up to 16 samples, yellow 8, orange 4, red for an edge that is considered but not filtered (level 0, or inside a skipped inter block). The picture sits where it does in every other mode (no header; frame, type and codec are in the toolbar, #711). Scroll the player down for the color legend, edge counts and the loop-filter parameters `Level`, `Sharpness`, `Ref/Mode Deltas`. The colors are the largest filter an edge allows; the filter applied to each sample line also depends on the picture content (see [Known issues](#known-issues)) |
| `F6` | `CDEF Filter` | The CDEF filter | The picture with an 8x8 block grid: filtered blocks tinted in the color of their strength set, skipped blocks left clear, blocks of a 64x64 area with no set dimmed. The legend gives `CDEF damping`, the number of sets, each set's `Y primary/secondary, UV primary/secondary` strengths and `Direction: not available` (sample clip frame 1: `CDEF damping 4, 1 set(s)`, `Set 0: Y 1/1, UV 8/2`, #983) |
| `F7` | `SuperRes Filter` | Super-resolution | Meaningful only for streams that use super-resolution |
| `F8` | `Loop Restoration` | The loop restoration filter | Filter type and block size. Shows `disabled` when not used |
| `F9` | `Film Grain Pixels` | Film grain synthesis | Meaningful only for streams with film grain. Otherwise `disabled` |
| `F10` | `YUV` | The decoded picture with no coding information | The picture itself |

In the sample clip, `F6`, `F7`, `F8` and `F9` show `disabled` on frame 0 (the key frame), and that is correct. The frame uses
intra block copy (blocks copied from earlier parts of the same frame), and in AV1 that removes the loop filters from the frame
header; super-resolution and film grain are switched off in the sequence. On frame 3 (P) you should see `Level` `1 / 2` (Y
vertical/horizontal) and `1 / 8` (U / V) and `Sharpness 0` in `F5`, and `Y-Primary 0`, `Y-Secondary 1`, `Damping 4` in `F6`.

## 6. Information overlays (`Overlay`)

An overlay is an information map drawn on top of a mode. Switch overlays on and off with the `Overlay` buttons. `Ctrl+F1` to
`Ctrl+F6` toggle them in list order. For AV1 the buttons are `QP`, `HM`, `BT`, `EFF`, `PSNR`, so `Ctrl+F1` is `QP` and `Ctrl+F5` is `PSNR`.

| Button | Name | What it shows |
|---|---|---|
| `QP` | `QP Map` | Quantizer per block. Blocks are filled from blue (lowest QP in the frame) through cyan and yellow to red (highest). The scale is relative to each frame, so the same color means different QP values on different frames. A legend at the top left gives the frame's range (`QP: 13-17` on the key frame of the sample clip, which matches `base_q_idx` 14 with per-block delta-Q in the stream headers). For AV1 the value is the block's quantizer index: the superblock's delta-Q index (or `base_q_idx`) plus the segment's `SEG_LVL_ALT_Q`, clipped to 0-255, the index the decoder dequantizes with (#998, checked block by block against dav1d). A block that reads no segment id (`segmentation_update_map=0`, or temporal prediction with `seg_id_predicted=1`) takes the smallest id of the previous frame's segment map under it, as the decoder does (#1007). On the key frame of `test_data/av1_aomenc_segmentation_palette.ivf` (`base_q_idx` 15, eight segments) the legend reads `QP: 2 - 26`, `Cells: 32x32`, `Cell: 4x4 px`, and all eight segment QPs (2, 5, 9, 13, 15, 18, 22, 26) show where their blocks are. Each AV1 cell is 4x4 pixels, the smallest block, so every block shows its own QP (#1008); frames with more than 2048x2048 pixels use 8x8 cells (4K) or 16x16 (8K), where a cell shows the first block in it. The legend's `Cells` and `Cell` lines give the grid and cell size for every codec. The `Stats` tab's QP histogram counts these cells, so each QP is weighted by the area its blocks cover. The label can overlap the mode label ([Known issues](#known-issues)) |
| `BT` | `Block Type` | Blocks colored by kind: `INTRA`, `INTER`, `SKIP`, `INTRA_BC`, `COMPOUND` (legend at the top left) |
| `HM` | `Heat Map` | Bits spent per block (brighter = more bits). The application currently draws motion-vector magnitude instead ([Known issues](#known-issues)) |
| `EFF` | `Efficiency` | Intended: coding efficiency per block (brighter = more efficient). The application currently draws bits per pixel instead, with a `low bpp` to `high bpp` legend ([Known issues](#known-issues)) |
| `PSNR` | `PSNR` | PSNR per block. Needs a reference YUV file |

### How far the block data can be trusted

The modes and overlays draw the blocks the application decoded from the frame's tile data. The bottom line of the player
says when that decode failed AV1's own checks:

| Bottom line of the player | Meaning |
|---|---|
| Nothing extra | Every superblock decoded, and each tile's data ends exactly where the AV1 spec says it must (spec 8.2.4: the padding after the last symbol). Overlays show the whole frame |
| `Analysis unverified` (warning icon) | Decoding stopped early, or a tile's data did not end where the spec says it must. The overlays and block data are wrong or missing somewhere, and nothing says where. Hover for the reason |
| `No analysis data` (warning icon) | The frame could not be decoded at all. The modes and overlays show no blocks |

No notice is not a guarantee that the block data is right. The check compares the decode with the bitstream's own end
marker, not with a reference decoder. A decode that goes wrong usually ends in the wrong place and is reported, but not
always: on a frame whose tile data is only a few bytes (an almost unchanged inter frame, for example), one symbol read the
wrong way can still end in the right place. A wrong value that does not change how many bits are read is never caught.

## 7. Left side panels

`Stream Tree` lists the frames, one line per frame, in the form `[F] Frame #0 - I @ 0x00000020 (3745 bytes)` (type, file offset and size; the size includes the 12-byte IVF frame header). It has a `Filter` checkbox. The lines use the theme's text colour, so the list reads the same in the dark and light themes (in the light theme it used to look empty: white text on a white panel, #960).

Below it a drop-down switches the lower panel between four views:

| View | What it shows |
|---|---|
| `Syntax` | `SYNTAX DETAIL` with the tabs `FRAME`, `REFS`, `STATS` and `SEARCH` (table below). At 1280x800 all four labels fit; when the sidebar is too narrow for them (900x600) the inactive tabs show only their icon (name in the tooltip) and the active tab keeps its label, so all tabs stay visible (#709) |
| `Selection` | `SELECTION INFO` for the current frame: `Frame Index`, `Frame Type`, `Size`, `PTS`, `Temporal ID`, `References` (sample clip, frame 3: `3`, `P`, `1.02 KB`, `3`, `0`, `7`) |
| `Unit HEX` | `UNIT HEX` with the tabs `Frame`, `Hex` and `DPB` (table below) |
| `YUV Diff` | Compare against a reference YUV file (Debug > Open debug YUV…). `⟳ Metrics` gives PSNR/SSIM for the current frame; `All Frames` decodes the stream once and shows the average PSNR/SSIM over every frame plus the lowest-PSNR frame (click to jump). PSNR/SSIM are computed at the stream's own bit depth, so 10-bit streams work too. The average PSNR weights Y:U:V as 6:1:1 and the average SSIM is the Y plane's (8x8 windows, edge windows included). Checked on a 60-frame 320x180 8-bit lossy clip (`testsrc2`, libaom `--cq-level=40`) against its source: avg PSNR 42.29 dB, SSIM 0.9915; per-plane PSNR matches ffmpeg `psnr` and per-frame SSIM matches an independent 8x8 calculation. `Crop…` removes pixels from each side of both frames before they are compared; a crop that leaves no column or no row, or whose left or top edge falls inside a chroma sample (an odd left for 4:2:0/4:2:2, an odd top for 4:2:0), is refused with the reason in the dialog, and the crop in effect stays (#740). The right and bottom edges can be any value; chroma is cut to the samples covering the luma that is kept. Opening another reference starts it with no crop, and the `Crop…`/`Crop✓` button shows that (#736). `Find First Diff` shows an error (an unreadable reference frame, a frame-size or crop mismatch) instead of finding nothing (#735) |

`Syntax` tabs:

| Tab | Content |
|---|---|
| `FRAME` | `Frame:` (number), `Type:` (I/P badge, same colours as the filmstrip) and the OBU tree (`obu_0`, ...). Expand the tree to see syntax elements |
| `REFS` | The references of the current frame as an `L0` list (earlier order hint) and an `L1` list (same or later), one row per reference: `[slot] #frame type POC delta`, where `#frame` is the frame that shows the referenced picture (#953) and the type letter has the filmstrip colour of that frame (#707). Sample clip, frame 3: `L0`, `5 references`, `[3] #2 P POC -1`, `[4] #1 P POC -2` and three `[0] #0 I POC -3`; `L1`: `[2] #5 P POC +2`, `[1] #11 P POC +8`. On frame 0 it shows only a "no data" icon |
| `STATS` | Statistics of the current frame, starting with `Current Frame`: `Index`, `Type`, `Size`, `Temporal ID`, then `Frame Type Distribution` and `Intra / Inter Ratio` pies and a `Frame Sizes` bar per frame (the current frame white, the light theme black). Types use the filmstrip colours (I red, P green, B blue, #707) |
| `SEARCH` | Find a frame by type, number or PTS. The box reads `Search frames…` (fits the 900x600 sidebar; the full hint is its tooltip) and the `Search Tips:` below list what to type |

`Unit HEX` tabs:

| Tab | Content |
|---|---|
| `Frame` | The frame's number, type and size (frame 0: `3.66 KB (3745 bytes)`) |
| `Hex` | A hex dump of the frame's first 2048 bytes (`Data: First 2048 bytes (of 3745 total)`), 16 bytes per row with an offset column. The first 12 bytes are the IVF frame header, so the AV1 data starts at byte 12 (sample clip, frame 0: `12 00 0A 0B` for a temporal delimiter followed by a sequence header) |
| `DPB` | The decoded picture buffer: `Current Frame` and a table with `Idx`, `Frame`, `Type`, `PTS`, `Status` |

> At the default window size the left panel is short and shows only a row or two. Enlarge the window to read it (see [Known issues](#known-issues)).

## 8. Bottom panels

| Panel | Content | Expected value (sample clip, frame 3) |
|---|---|---|
| `INFO` | File path, total frames, current frame, type, size | `Frames: 12`, `Current Frame: 3`, `Frame Type: P`. The path is one line; when it does not fit, its start is cut (`…1_aomenc_testsrc2.ivf`) and the full path is in the tooltip. In a narrow panel (1280x800: about 190 px) the path sits on its own line under `File:` (#716) |
| `DETAILS` | `Temporal Layer`, `Display Order`, `Coding Order`, `References` | `0`, `3`, `3`, and the seven references LAST to ALTREF, `2, 1, 0, 0, 5, 0, 11`: the frames that show the referenced pictures, matching the filmstrip arrows (#953). In a narrow panel the list sits on one line under `References:` (#716) |
| `STATS` | Count of each frame type (`Frame Types`), `Total`, `Keyframes`, `Avg Size` | Sample clip: 1 I frame and 11 P frames, `Total: 12`, `Keyframes: 1` (the application currently shows `I: 4`, see [Known issues](#known-issues)) |
| `BITRATE` | Size of every frame as a bar, along a time axis (see below) | Sample clip: 12 bars, the first two (3.7 KB, 6.0 KB) clearly taller than the rest |
| `DIAGNOSTICS` | Errors, warnings and notes found in the stream (`All`, errors, warnings, info) | No problems: all `0` and a check mark. The four filter buttons fit the 1280x800 panel; a narrower panel wraps them (#716) |

The tab is each panel's only title: the panels start with their content (`STATS` with `Frame Types`, `BITRATE` with its `Frame Size` / `Smoothed` / `QP` buttons, `DIAGNOSTICS` with its filter buttons), like `INFO` and `DETAILS` (#717). When the bottom row is narrower than 950 px (five panels of at least 190 px), it shows one panel at a time with a tab strip (900x600 window, #628).

### Bitrate panel

The `BITRATE` panel sits between `STATS` and `DIAGNOSTICS` in the bottom row. It is always visible once a file is open; drag the dividers in the bottom row, or enlarge the window, to give it more room. If the panel is cut off, scroll inside it.

- **Bars.** One bar per frame, coloured by frame type in the same colours as the timeline and filmstrip (I red, P green, B blue; the light theme uses its own shades of the same colours) (#707). `Frame Size` draws each frame's size; `Smoothed` draws the average size of the surrounding frames (10 before and after), which shows the bitrate trend. Hover a bar to read its frame number, type, size and PTS. Only the first 500 frames are drawn; a note says so for longer streams.
- **Counters** above the chart: number of frames, total and average size, and the I, P and B counts.
- **X axis.** Bars follow display order (sorted by PTS), so a stream with B-frames is drawn in time order, not decode order. If any frame has no PTS, or two frames share one, the bars stay in decode order and the caption under the axis says so (`Display order (by PTS)` otherwise). When the stream's frame rate is known the ticks are seconds (sample clip, 12 frames at 30 fps: `0.00s`, `0.20s`, `0.37s`); without a frame rate they are bar numbers (`#0`, `#15`, ...) (#615, #954).
- **QP.** The `QP` button appears when the frames carry a QP value (AV1: `base_q_idx`). It draws a line over the bars with its own axis on the right (`0`, `128`, `255`) and works with both `Frame Size` and `Smoothed`; a frame without a value leaves a gap in the line. Hovering a bar also shows `base_q_idx` (#614, #635, #954).

## 9. Comparing two streams (`A/B Compare`)

Open a second stream with `File` > `Open dependent bitstream...`. The window changes to the `A/B Compare` workspace, which shows stream A and stream B side by side.

| Part | Content |
|---|---|
| Toolbar | `Sync: Off` / `Sync: Playhead` / `Sync: Full` (click to cycle; follow the other stream; outlined red while sync is off; a codicon icon before the label: disconnected plug, link, lock, #978), `Offset` with `-`, `+` and `Reset`, a match badge (`PtsExact High`), the layout switch `Side-by-Side` / `Split`, the `Show Diff` checkbox, `Temperature`, `Find First Diff`, `Export Diff Bundle`. Buttons have outlines and a line separates the toolbar from the stream panels (these were missing while the stylesheet named undefined colour variables, #713); the toolbar wraps: at 900x600 it takes two rows (title and sync/offset/match badge, then the layout switch and diff controls), with every control visible (#969); at 1280x800 it fits on one row |
| Stream panels | `Stream A` and `Stream B`, each with its size and frame count (`320x240 • 12 frames`), the picture scaled to fit the panel and centred (the whole picture is visible at 1280x800 and at 900x600 with the diff panel open, #969), its own navigation buttons and frame box (they wrap onto two rows in a narrow panel), and a badge with the frame number, type and size (`A: 0 / 12`, `I`, `3.7 KB`; 0-based like every other panel), light text on a dark chip in both themes (#977). Stream B's top-right badge gives the match quality (`EXACT`) when B shows the frame matched to A's by timestamp; when B shows another frame (sync off, or B moved on its own) it reads `Aligned B: 7`, the frame that would match (#714) |
| Diff panel | `Temperature Map (real diff heatmap)` compares exactly the two frames on screen and names them (`A 7 vs B 0`), with `min`/`max` and a colour scale of five swatches from 0 to the maximum difference (`0 32 64 96 128`), drawn with the same colours as the map (dark green for no difference, through yellow and orange to red, #715). `Subtraction` colours the size of the difference, so its scale is labelled `|Δ|`. Identical frames give `min: 0.0  max: 0.0`; the same clip opened twice with sync off and A moved to frame 7 while B stays at 0 gives `max: 128.3` (it used to give 0.0 by comparing A with its own matched frame, #714). |
| Bottom line | `Gap: 0 frames`, `Offset: 0` and a confidence badge (`High`); an `EXACT` badge when the two streams match exactly |

## 10. Features not yet verified

These are described in the reference guide but have not yet been checked in this application. Each is tracked as an issue; once
verified, it moves into the chapters above.

| Feature | Issue |
|---|---|
| All menu items (`File`, `Mode`, `YUVDiff`, `Options`, `View`, `Help`) | #463 |
| Full-stream analysis button; Metric view (PSNR/SSIM) | #464, #465 |
| Thumbnail right-click and jump to a number; interaction in the frame-size graph and in B-Pyramid | #466, #467, #468 |
| Player buttons (`Pic`, `Info`, `Y/U/V`, ...) and mouse operations (select, zoom, pan) | #469, #470 |
| Detail view of each mode; decode-order numbers, tiles and segment colors in `Coding Flow` | #471, #472 |
| Motion vectors and residual picture on inter frames; the `EFF` and `PSNR` overlays | #473, #474, #475 |
| `Syntax Detail` tabs for OBU, header, block, references and statistics | #476, #477, #478, #479, #480 |
| Selection information for a selected block (the frame-level `Selection` view works); status and error panel | #481, #483 |
| Dual view operations (master/follower sync, `Delta`); Debug YUV; opening a raw YUV file | #484, #485, #486 |
| Mode screens for streams that use loop restoration, super-resolution or film grain | #487 |

## Features by codec

Codecs support different coding tools. A mode is only meaningful when the stream actually uses the corresponding tool. For each
tool the tables below give the encoder option that switches it on, how it shows up in the stream, where an analyzer displays it,
and Bitvue's status.

| Column | Source |
|---|---|
| Encoder option | Copied from the help output of the encoder installed on the test machine (`aomenc`, `x265`, `x264`) |
| In the stream | Header fields reported by `ffmpeg -v trace -i clip -c copy -bsf:v trace_headers -f null -` and, for AV1, the libdav1d log (`size ... upscaled ... bitdepth ... tiles ...`). A clip was generated for each entry unless the cell says "not tested" |
| Shown in the analyzer | Mode and tab names from the VQ Analyzer user guide. "Not covered" means the guide has no text for it |
| Bitvue status | Item id and status in `docs/specs/features.yaml`. This table does not decide status |

All test clips are generated (320x240, 12 frames, from `ffmpeg`'s `testsrc2` source) and are not stored in the repository.

### AV1

Modes in the reference guide: Coding Flow, Predictions, Transform, Reconstruction, Loop Filter, CDEF Filter, SuperRes Filter, Loop restoration Filter, Film Grain Pixels, YUV, Info Overlays (Heat Map, Efficiency Map, Block Type, PSNR), Simple Motion. The application adds a `QP Map` overlay for AV1 that the guide does not list.

| Tool | Encoder option (aomenc) | In the stream | Shown in the analyzer | Bitvue status |
|---|---|---|---|---|
| Superblock 64/128 | `--sb-size` | `use_128x128_superblock=0` with `--sb-size=64` | Coding Flow; selection info | CODEC-021 done |
| Partition types | `--enable-rect-partitions`, `--enable-ab-partitions`, `--enable-1to4-partitions` | Not tested | Coding Flow, Predictions | No item |
| Tiles | `--tile-columns`, `--tile-rows` (log2), `--num-tile-groups` | libdav1d `tiles 2x2` (default `1x1`) | Coding Flow (tile boundaries); selection info | CODEC-021 done |
| Segmentation | `--aq-mode` | `segmentation_enabled=1` with `--aq-mode=1` | Coding Flow (segment colors); selection info; `QP Map` (segment `ALT_Q` added to each block's QP) | CODEC-025 done |
| Per-block delta QP | `--deltaq-mode` | `delta_q_present=1` in the sample clip | QP axis of the frame-size graph, `QP Map` overlay | OVL-042 done |
| Quantizer matrices | `--enable-qm`, `--qm-min`, `--qm-max` | `using_qmatrix=1` | Frame header syntax | CODEC-025 done |
| Loop filter | `--loopfilter-control`, `--sharpness` | `loop_filter_level[0..3]`, `loop_filter_sharpness` | `F5` Loop Filter | OVL-017 done |
| CDEF | `--enable-cdef` | `enable_cdef=0` clip versus default clip (`cdef_*` fields) | `F6` CDEF Filter | OVL-007 partial |
| Loop restoration | `--enable-restoration` | Noisy source with `--cq-level=50`: `lr_type` is not 0 (it stays 0 on a synthetic source) | `F8` Loop Restoration | OVL-008 partial |
| Super-resolution | `--superres-mode`, `--superres-denominator`, `--superres-qthresh` | `use_superres=1`, `coded_denom=3` | `F7` SuperRes Filter | OVL-010 done |
| Film grain | `--film-grain-test`, `--film-grain-table`, `--denoise-noise-level` | `apply_grain=1`, `num_y_points=14` | `F9` Film Grain Pixels | OVL-009 done |
| Frame size change | `--resize-mode`, `--resize-denominator` | `frame_size_override_flag=1`, `frame_width_minus_1=212` | Not covered | No item |
| Screen content tools (palette, IntraBC) | `--tune-content=screen`, `--enable-palette`, `--enable-intrabc` | `allow_screen_content_tools=1`. The sample clip uses intra block copy (`INTRA_BC` in Block Type) | Predictions, Block Type | CODEC-021 done |
| Intra tools | `--enable-filter-intra`, `--enable-smooth-intra`, `--enable-paeth-intra`, `--enable-cfl-intra`, `--enable-angle-delta`, `--enable-intra-edge-filter` | The sample clip's `F2` legend (frame 0) shows `D45`, `SMOOTH`, `SMOOTH_H`, `PAETH` (per-option check not done) | `F2` Predictions | OVL-006 done |
| Inter tools | `--enable-obmc`, `--enable-warped-motion`, `--enable-global-motion`, `--enable-dual-filter`, `--enable-masked-comp`, `--enable-interintra-comp`, `--enable-dist-wtd-comp`, `--enable-onesided-comp` | Not tested | `F2` Predictions | OVL-041 done, CODEC-029 todo, QA-019 todo |
| Transforms | `--enable-tx64`, `--enable-rect-tx`, `--enable-flip-idtx`, `--reduced-tx-type-set` | Not tested | `F3` Transform | OVL-005 partial |
| Reference structure | `--lag-in-frames`, `--auto-alt-ref`, `--enable-fwd-kf`, `--min-gf-interval`, `--max-gf-interval`, `--max-reference-frames`, `--enable-order-hint`, `--enable-ref-frame-mvs` | Sample clip: three hidden frames and repeated frames (`show_existing_frame`) | Filmstrip reference arrows; `REFS` tab | CODEC-007 done, SYN-004 partial |
| Error resilience, parallelism | `--error-resilient`, `--frame-parallel` | `error_resilient_mode=1` | Not covered | No item |
| S-frames | `--sframe-dist`, `--sframe-mode` | Not tested | Not covered | No item |
| Bit depth, chroma | `--bit-depth`, `--input-bit-depth`, `--profile`, `--monochrome` | `high_bitdepth=1` (10-bit), `mono_chrome=1`, `seq_profile=1` with `yuv444p` (4:4:4) | Selection info | CODEC-008 done |
| Timing, decoder model | `--timing-info` | Default is `timing_info_present_flag=0` | `HRD Buffer` view | `No HRD information` message; with `--timing-info=model` (decoding schedule) or `--timing-info=constant` (resource availability) the view plots the smoothing buffer |
| Large-scale tile, Annex B | `--large-scale-tile`, `--annexb` | Not tested | (Guide: AV1 input is IVF/WebM only) | The app opens IVF only |

Decoder-side references used to check the analyzer's screens:

| Purpose | Command |
|---|---|
| Reconstructed picture before the loop filters | `dav1d --inloopfilters none` (`nodeblock`, `nocdef`, `norestoration` remove single stages) |
| Before and after film grain | `dav1d --filmgrain 0` / `--filmgrain 1` |
| Scalable streams | `dav1d --oppoint N --alllayers 0/1` |
| Per-frame header values | `ffmpeg -v trace -i clip.ivf -c copy -bsf:v trace_headers -f null -` |

Making a test clip per feature: generate the source with
`ffmpeg -f lavfi -i "testsrc2=size=320x240:rate=30,format=yuv420p" -frames:v 12 src.y4m`, then run
`aomenc --limit=12 --cpu-used=4 --threads=1 --end-usage=q --cq-level=30 -o out.ivf src.y4m` with the extra options below.

| Feature | Extra options | Observed result |
|---|---|---|
| Tiles 2x2 | `--sb-size=64 --tile-columns=1 --tile-rows=1` | libdav1d `tiles 2x2` |
| Super-resolution | `--superres-mode=1 --superres-denominator=12` | `use_superres=1` |
| Film grain | `--film-grain-test=1` | `apply_grain=1` |
| Segmentation | `--aq-mode=1` | `segmentation_enabled=1` |
| 10-bit | `--bit-depth=10 --input-bit-depth=8` | `high_bitdepth=1` |
| Monochrome | `--monochrome` | `mono_chrome=1` |
| Quantizer matrices | `--enable-qm=1` | `using_qmatrix=1` |
| Error resilience | `--error-resilient=1` | `error_resilient_mode=1` |
| Frame size change | `--resize-mode=1 --resize-denominator=12` | `frame_size_override_flag=1` |
| CDEF and restoration off | `--enable-restoration=0 --enable-cdef=0` | `enable_cdef=0`, `enable_restoration=0` |
| Loop restoration on | Add `noise=alls=25:allf=t` to the source; `--cpu-used=1 --cq-level=50 --enable-restoration=1 --lag-in-frames=0 --auto-alt-ref=0` | `lr_type` is not 0 |
| 4:4:4 | Source with `format=yuv444p`; `--profile=1` | `seq_profile=1` |

### HEVC (H.265)

Modes in the reference guide: Coding Flow, Predictions, Transform, Reconstruction, Loop Filter, SAO, YUV, Info overlays (Heat Map, MV Heat, QP Map, PSNR, SSIM, PU Type, PU Reference Indices), Simple Motion.
The guide describes HEVC per mode, not per coding tool, so "Not covered" is common below. Encoder: `x265` (invoked through `ffmpeg -x265-params ...`).

| Tool | Encoder option (x265) | In the stream | Shown in the analyzer | Bitvue status |
|---|---|---|---|---|
| CTU size, CU quadtree | `--ctu`, `--min-cu-size` | `ctu=16:min-cu-size=8` changes the SPS block-size fields | Predictions (quadtree splits in blue); Coding Flow (CTB order) | OVL-018 partial, OVL-015 done |
| TU size and depth | `--max-tu-size`, `--tu-intra-depth`, `--tu-inter-depth`, `--limit-tu` | Not tested | Transform; `TU` tab | OVL-018 partial |
| Rectangular and asymmetric PUs | `--rect`, `--amp` (AMP needs `rect`) | `amp_enabled_flag=1` (0 by default) | Predictions (PUs in each CU); PU Type overlay | OVL-018 partial, OVL-024 todo |
| Intra prediction, strong smoothing | `--strong-intra-smoothing`, `--fast-intra`, `--rdpenalty` | `strong_intra_smoothing_enabled_flag=0` when switched off (1 by default) | Predictions; prediction detail mode | OVL-018 partial, OVL-036 todo |
| Constrained intra | `--constrained-intra` | `constrained_intra_pred_flag=1` | Not covered | CODEC-009 partial |
| Merge, skip, temporal MV prediction | `--max-merge`, `--temporal-mvp`, `--early-skip` | `sps_temporal_mvp_enabled_flag=1` by default (switch-off clip not made) | Predictions; MV Heat overlay; Simple Motion | OVL-003 partial, OVL-026 todo |
| Weighted prediction | `--weightp`, `--weightb` | `weighted_pred_flag=1`, `weighted_bipred_flag=1`. Whether weight tables are used is not tested (`testsrc2` has no fades) | Not covered | CODEC-009 partial |
| Multiple references, RPS, DPB | `--ref`, `--limit-refs`, `--log2-max-poc-lsb` | `bframes=4:b-pyramid=1:ref=4` gives `sps_max_dec_pic_buffering_minus1[0]=4`, `sps_max_num_reorder_pics[0]=2`, explicit `short_term_ref_pic_set` | Stream View > Active/DPB refs; `Ref Lists` tab | SYN-006 partial (no DPB-specific item) |
| B-pyramid | `--b-pyramid`, `--bframes`, `--b-adapt`, `--temporal-layers` | Frame types `I B B B B P B P ...`. `--temporal-layers` did not produce sub-layers in the header (`sps_max_sub_layers_minus1=0`): unconfirmed | Frame types in Stream View | CODEC-002 done |
| IDR/CRA, open GOP | `--keyint`, `--min-keyint`, `--open-gop`, `--cra-nal`, `--radl`, `--scenecut` | NAL types `IDR_N_LP`, `TRAIL_R`, `TRAIL_N`. CRA/RASL clip not made | `NAL` tab (units in decode order) | CODEC-002 done |
| Transform skip | `--tskip`, `--tskip-fast` | `transform_skip_enabled_flag=1` (0 by default) | Transform mode (residual) | OVL-018 partial |
| Sign data hiding | `--signhide` | `sign_data_hiding_enabled_flag=1` by default | Not covered | CODEC-009 partial |
| Scaling lists (QM) | `--scaling-list` | `scaling_list_enabled_flag=1` with `default` | `QM` tab | SYN-012 partial |
| QP, cu_qp_delta, AQ | `--aq-mode`, `--qg-size`, `--cbqpoffs`, `--crqpoffs`, `--qp`, `--crf` | `aq-mode=2:qg-size=16:cbqpoffs=3:crqpoffs=-3` gives `cu_qp_delta_enabled_flag=1`, `diff_cu_qp_delta_depth=2`, `pps_cb_qp_offset=3`, `pps_cr_qp_offset=-3` | QP Map overlay; Transform | OVL-002 partial |
| RDOQ | `--rdoq-level`, `--rd`, `--psy-rd` | Encoder-only; no field in the stream | Not applicable | No item |
| Deblocking filter | `--deblock` (offsets only), `--no-deblock` to disable | `no-deblock=1` gives `pps_deblocking_filter_disabled_flag=1`. Note that `deblock=0` does **not** disable the filter (it sets zero offsets; `deblocking_filter_control_present_flag=0`) | Loop Filter (edges colored green/yellow/red); Reconstruction is before deblocking | OVL-020 partial, OVL-019 todo |
| SAO | `--sao`, `--limit-sao`, `--selective-sao`, `--sao-non-deblock` | `sample_adaptive_offset_enabled_flag=0` when off (1 by default) | SAO mode | OVL-021 todo |
| Entropy coding, WPP | CABAC only; `--wpp` | `entropy_coding_sync_enabled_flag=1` by default | `CU`/`TU` tabs | OVL-011 todo |
| Slices | `--slices` (requires `--wpp`) | `slices=4:wpp=1` gives `slice_segment_address = 5, 10, 15` | Main panel (slices as thick red lines) | CODEC-009 partial |
| Tiles | No option in `x265` | `tiles_enabled_flag=0`; another encoder is needed | Not covered | CODEC-018 partial |
| Lossless | `--lossless`, `--cu-lossless` | `transquant_bypass_enabled_flag=1` | Not covered | CODEC-009 partial |
| PCM | No option in `x265` | `pcm_enabled_flag=0` | Not covered | No item |
| Bit depth, chroma format, RExt | `--output-depth`, `--input-csp`, `--profile` | 10-bit: `bit_depth_luma_minus8=2`, `general_profile_idc=2`; 4:4:4: `chroma_format_idc=3`, `general_profile_idc=4` | Options > "HEVC: Enable HEVC extensions"; YUV mode | CODEC-018 partial, DEC-004 partial |
| Interlaced, field coding | `--interlace`, `--field` | `general_interlaced_source_flag=1`, `field_seq_flag=1`, `pic_struct=4` | Not covered | No item |
| SEI: decoded picture hash | `--hash` | `Decoded Picture Hash` SEI with `hash_type` | Header > `SEI` tab | CODEC-019 todo |
| SEI: HDR metadata | `--master-display`, `--max-cll`, `--hdr10` | `display_primaries_x[0]=13250`, `max_content_light_level=1000`, `colour_primaries=9`, `transfer_characteristics=16` | Header > `SEI` tab | CODEC-019 todo, SYN-003 partial |
| HRD, VUI, buffer | `--hrd`, `--vbv-maxrate`, `--vbv-bufsize`, `--vui-hrd-info`, `--vui-timing-info` | `hrd=1:vbv-maxrate=500:vbv-bufsize=1000` gives `nal_hrd_parameters_present_flag=1`, `bit_rate_value_minus1[0]=7811`, `cpb_size_value_minus1[0]=15624` | Buffer view `HRD` sub-mode (mentioned only) | UI-008 partial |
| SCC, SHVC, MCTS | No option in `x265` | Not testable here | Not covered | CODEC-018 partial |

What the desktop app shows for a raw H.265 (Annex B) file, checked on `hevc_test.hevc`, `hevc_hm_tiles_pcm_512x128.hevc`, `hevc_hm_dep_slices_wpp_128x64.hevc`, `hevc_hm_444_rext_64x64.hevc` and `hevc_x265_slices_64x64.hevc`:

| Area | Shows | Not shown (why) |
|---|---|---|
| Frame list, filmstrip, timeline | One entry per layer-0 access unit in decoding order: type (`IDR`, `CRA`, `BLA` for an IRAP picture of I slices, else `I`, `P`, `B` from its slices), POC, display order from POC (restarting at each IRAP picture with NoRaslOutputFlag), temporal layer, offset and size. Details shows the NAL unit type (`Picture Type: IDR_N_LP`, `TRAIL_N`, ...). Units of layers above 0, reserved NAL unit types and the RASL pictures of a starting CRA are listed in Diagnostics | Thumbnails (no decoder); references of P / B pictures (`not available`: reference picture sets are not applied; IRAP pictures show `None`) |
| Syntax detail | NAL unit headers, VPS / SPS / PPS / AUD fields, SEI messages (type and size), slice segment header, `slice_segment_data` with every CTU read (coding units with mode, size, partition, QP_Y; prediction units with merge_idx, ref_idx, mvd); `decode_provenance` per picture (`scaffold` when its parameter sets are missing) | SEI payloads; CTUs past the point a walk stopped; units of layers above 0 (`not decoded`) |
| `QP`, `PU`, `RI` overlays, `F1 Coding Flow` | Per minimum coding block, from the CTU walk; cells not read are drawn as no data, never a default value. `PU` colours each cell intra / inter / skip. The status bar names the provenance (`Analysis unverified` for a picture the walk did not verify) | Motion vectors (`MV`: no vectors are derived, #1146); prediction modes beyond intra / inter / skip, transform sizes; pictures without parameter sets (no overlay) |
| Decoded picture (`F6 YUV`, `F4`) | A line under the picture area: `No H.265/HEVC decoder in this build`; the overlays are drawn on a black frame of the coded size | The picture (#1150) |

### AVC (H.264)

Modes in the reference guide: Coding Flow, Predictions, Transform, Reconstruction, Loop Filter, YUV, Info Overlays (Heat Map, QP Map, MB Type, MB Reference Indices, PSNR), Simple Motion. Encoder: `x264` (invoked through `ffmpeg -x264-params ...`).

| Tool | Encoder option (x264) | In the stream | Shown in the analyzer | Bitvue status |
|---|---|---|---|---|
| Macroblock partitions | `--partitions` (`p8x8`, `p4x4`, `b8x8`, `i8x8`, `i4x4`) | Partition use is not in the headers (macroblock layer not checked) | Predictions (MB splits in blue) | OVL-018 partial, OVL-015 done |
| Intra prediction | `--partitions i4x4,i8x8`, `--constrained-intra` | `constrained_intra_pred_flag=1` (0 by default) | Predictions (intra modes in green) | OVL-018 partial |
| Inter prediction, MV, skip, direct | `--direct`, `--me`, `--merange`, `--subme`, `--no-fast-pskip` | `direct=temporal:bframes=3` gives `direct_spatial_mv_pred_flag=0` (1 by default) | Predictions (L0 vectors orange); Simple Motion | OVL-003 partial, OVL-025 partial |
| Multiple references | `--ref`, `--no-mixed-refs`, `--b-adapt` | `ref=8` gives `max_num_ref_frames=8` | MB Reference Indices overlay | OVL-025 partial, SYN-006 partial |
| B-pyramid | `--b-pyramid` (`none`, `strict`, `normal`) | `bframes=4:b-pyramid=normal:ref=4` gives `max_num_reorder_frames=2`, `max_dec_frame_buffering=4`; 2 reference B slices (5 non-IDR slices with `nal_ref_idc=2` against 3 P slices; indirect evidence) | Frame types in Stream View | CODEC-003 done |
| 8x8 transform | `--no-8x8dct` | By default `transform_8x8_mode_flag=1`, `profile_idc=100`; with `8x8dct=0` `profile_idc=77` | Transform (splits in yellow) | OVL-018 partial |
| Quantization, QP, AQ | `--crf`, `--qpmin`, `--qpmax`, `--aq-mode`, `--aq-strength`, `--chroma-qp-offset` | `chroma-qp-offset=4` gave `chroma_qp_index_offset=2` (x264 adjusts the value; cause unconfirmed) | Transform (QP shown per MB); QP Map overlay | OVL-002 partial |
| Trellis, deadzone | `--trellis`, `--deadzone-inter`, `--deadzone-intra`, `--nr` | Encoder-only; no field in the stream | Not applicable | No item |
| Quantizer matrices | `--cqm` (`flat`, `jvt`), `--cqmfile` | `cqm=jvt` gives `pic_scaling_matrix_present_flag=1` | `QM` tab | SYN-006 partial |
| Deblocking filter | `--deblock` (offsets only), `--no-deblock` | `no-deblock=1` gives `disable_deblocking_filter_idc=1` (0 by default). `deblock=0` sets offsets to zero and does not disable the filter | Loop Filter | OVL-020 partial, OVL-019 todo |
| CABAC / CAVLC | `--no-cabac` | `cabac=0` gives `entropy_coding_mode_flag=0` (1 by default) | Not covered | OVL-011 todo |
| Slices | `--slices`, `--slice-max-size`, `--slice-max-mbs` | `slices=4` gives `first_mb_in_slice = 0, 80, 160, 220` | Not covered | CODEC-010 partial |
| Weighted prediction | `--weightp`, `--no-weightb` | By default `weighted_pred_flag=1`, `weighted_bipred_idc=2`; with `weightp=0:weightb=0` both are 0. Weight-table use not tested | Not covered | CODEC-010 partial |
| Interlaced, MBAFF, field | `--tff`, `--bff`, `--fake-interlaced`, `--pulldown` | `tff=1` gives `frame_mbs_only_flag=0`, `mb_adaptive_frame_field_flag=1` (MBAFF on a progressive source) | Not covered | No item |
| Bit depth, chroma, High profiles | `--profile`, `--output-depth`, `--output-csp`, `--input-csp` | 10-bit: `bit_depth_luma_minus8=2`, `profile_idc=110`; 4:2:2: `chroma_format_idc=2`, `profile_idc=122` | YUV mode | CODEC-010 partial, DEC-004 partial |
| Lossless (transform bypass) | `--qp 0` with High 4:4:4 Predictive | `-qp 0` with `yuv444p` gives `profile_idc=244`, `qpprime_y_zero_transform_bypass_flag=1` | Loop Filter detail mode (`bypass_flag`, mentioned only) | CODEC-010 partial |
| PCM | No option in `x264` | Not testable here | Transform (PCM macroblocks marked `PCM` in white) | No item |
| FMO, ASO, data partitioning (Baseline) | No option | Not testable here | Not covered | CODEC-023 todo (data partitions) |
| Open GOP, intra refresh | `--open-gop`, `--intra-refresh`, `--scenecut`, `--keyint` | `intra-refresh=1:keyint=6` gives a recovery point SEI (`recovery_frame_cnt=8`). The open-GOP clip was made but its header values were not read | `NAL` tab | CODEC-003 done |
| SEI, HRD, VUI | `--nal-hrd`, `--vbv-maxrate`, `--vbv-bufsize`, `--aud`, `--pic-struct` | `nal-hrd=vbr:vbv-maxrate=500:vbv-bufsize=1000:aud=1:pic-struct=1` gives `nal_hrd_parameters_present_flag=1`, `bit_rate_value_minus1[0]=7811`, `cpb_size_value_minus1[0]=15624`, `pic_struct_present_flag=1` | `SEI` tab | SYN-003 partial, UI-008 partial |

What the desktop app shows for a raw H.264 (Annex B) file, checked on `avc_test.h264` (CABAC), `avc_x264_cavlc_pb_refs3_96x64.h264`, `avc_x264_slices4_mbaff_64x128.h264` and `avc_jm_cabac_idc1_field_48x32.h264`:

| Area | Shows | Not shown (why) |
|---|---|---|
| Frame list, filmstrip, timeline | One entry per frame in decoding order: type (`IDR`, `I`, `P`, `B`, `SP`, `SI`), POC, display order from POC, offset and size of the access unit. Two field pictures of one frame are one entry; its `TOP_FIELD` / `BOTTOM_FIELD` child units carry each field's type, POC, offset and size | Thumbnails (no decoder); temporal layer (`—`, no `-A` suffix); references of P / B frames (`not available`: reference lists are not built; I / IDR frames show `None`) |
| Syntax detail | NAL unit headers, SPS / PPS / SEI / AUD fields, slice header, `slice_data` with every macroblock read (type, position, skip, QP_Y); `decode_provenance` per picture; a field pair has a `top_field` and a `bottom_field` subtree | Macroblocks of a picture the walk did not finish past its last read macroblock; MBAFF pictures (`slice_layer_rbsp` says not decoded) |
| `QP`, `MB`, `RI` overlays, `F1 Coding Flow` | Per macroblock, from the bitstream walk; cells not read are drawn as no data, never a default value. Coding Flow draws the 16-pixel macroblock grid without per-block names (they only fit 32-pixel and larger units). The status bar names the provenance (unverified / no analysis data) and, for a field pair, which field the overlays show (`Field 1/2 (top)`) | MBAFF frames (no overlay is drawn; a line under the picture says `No analysis data for frame N`, the status bar `No analysis data`); motion vectors (the walk reads mvd, not the vector); prediction modes, transform sizes |
| Decoded picture (`F6 YUV`, `F4`) | A line under the picture area: `No H.264/AVC decoder in this build`; the overlays are drawn on a black frame of the coded size | The picture (#1150) |

Notes on tools shared by HEVC and AVC: the FFmpeg `hevc` and `h264` decoders decode every tool listed above and expose no per-tool
options; motion vectors can be exported with `-flags2 +export_mvs`.

### VP9

Modes in the reference guide: Coding Flow, Predictions, Transform, Reconstruction, Loop Filter, YUV, Info Overlays (Heat Map, Block Type, Efficiency Map, PSNR), Simple Motion. Syntax Info tabs: MKV, Frame, Probabilities, Counts, Refs, Block, TX, Stats.
Encoder: `libvpx-vp9` through `ffmpeg`. `trace_headers` shows only the uncompressed header, so block-level tools (partitions, transform sizes, interpolation filter) cannot be checked from the stream with it.

| Tool | Encoder option (libvpx-vp9) | In the stream | Shown in the analyzer | Bitvue status |
|---|---|---|---|---|
| Superblocks, block partitions | No option | Block level is not visible in the header trace | Coding Flow (superblock decode order, block partition) | OVL-018 partial, OVL-015 done |
| Intra prediction | No option | Key frames of every clip; mode values not checked | Predictions (intra luma and chroma modes) | OVL-018 partial |
| Inter prediction and motion vectors | No option | P frames in every clip (11 of 12); vector values not checked | Predictions (inter modes in cyan, MV1 orange, MV2 purple) | OVL-003 partial |
| Interpolation filter | No option | Compressed-header field; not visible | Predictions (filter type in yellow) | OVL-018 partial |
| Transform (size, type, skip) | No option | Not checked | Transform (`Skip` in yellow, splits in yellow) | OVL-018 partial, SYN-006 partial |
| Quantization | `-crf` (0 to 63), `-b:v` | `base_q_idx` varies from 13 to 40 within one clip | `Stats` tab (QP min/max/average) | OVL-002 partial |
| Segmentation | `-aq-mode` (0 none, 1 variance, 2 complexity, 3 cyclic, 4 equator360) | `segmentation_enabled` is set with `-aq-mode 1` | Coding Flow (segments in unique colors) | CODEC-022 partial |
| Lossless | `-lossless 1` | `base_q_idx=0` on all 12 frames | Not covered | No item |
| Loop filter | `-sharpness` (no direct level option) | `loop_filter_level` 6 to 16 | Loop Filter (green 16-tap, yellow 8-tap, ...) | OVL-020 partial |
| Probability adaptation | `-frame-parallel`, `-error-resilient` | `-frame-parallel 0` gives `frame_parallel_decoding_mode=0`. Without the option the value is **1**, although the help says the default is `auto` | `Probabilities`, `Counts` tabs | SYN-013 partial, CODEC-022 partial |
| Error resilience | `-error-resilient default` | Header field `error_resilient_mode` | Not covered | No item |
| Tiles | `-tile-columns`, `-tile-rows` (log2) | No effect at 320 pixels wide; at 640x144 `tile_cols_log2=1` | Coding Flow (tile boundaries in thick green) | No item beyond OVL-015 |
| Reference structure (8-slot pool) | `-auto-alt-ref`, `-lag-in-frames`, `-min-gf-interval`, `-enable-tpl` | `refresh_frame_flags`, `ref_frame_idx[0..2]` recorded per frame | `Refs` tab (Last, Golden, AltRef) | CODEC-022 partial |
| Hidden frames, superframes | `-auto-alt-ref 1 -lag-in-frames 12` (2-pass only per the help) | **Not produced**: no hidden frame appeared in 12 frames, even in 2-pass mode with a noisy source | Not covered | CODEC-011 partial |
| `show_existing_frame` | No option | Always 0 in the test clips (not verified) | Not covered | No item |
| Profile, bit depth, chroma | `-pix_fmt`, `-profile:v` | A profile 3 clip (`yuv444p10le`) was generated | Supported-format list in the guide | DEC-004 partial |
| Level, temporal scalability | `-level`, `-ts-parameters` | Not tested | Not covered | No item |
| Containers | `-f webm` (default), `-f ivf` | `matroska,webm` for `.webm` files | `MKV` tab (EBML tree) | CONT-003 partial, CONT-001 done (IVF) |

Decoder note: the `vp9` decoder exports QP data (`-export_side_data venc_params`) but no motion vectors.

What the desktop app shows for a VP9 IVF file (fourcc `VP90`), checked on `vp9_test.ivf` and a 2-pass libvpx-vp9 clip with alt-ref (hidden) frames in superframes. A `VP80` IVF file is refused with `VP8 in IVF ... not available in this build`:

| Area | Shows | Not shown (why) |
|---|---|---|
| Frame list, filmstrip, timeline | One entry per coded frame in decoding order, a superframe split into its frames as FFmpeg's `vp9_superframe_split` does: type (`I` key frame, `IO` intra-only, `P` inter, `SE` show_existing_frame), offset and size. A shown frame has its display order and the IVF timestamp; a hidden frame has neither (`N/A`). Details shows `Picture Type: KEY_FRAME` / `INTER_FRAME` / `INTRA_ONLY_FRAME` with `, hidden`, or `SHOW_EXISTING_FRAME, slot N`, and `References`: the frames held in the LAST / GOLDEN / ALTREF slots (`ref_frame_idx`, after each frame's `refresh_frame_flags`), for show_existing_frame the frame shown; key and intra-only frames `None`. QP in the Bitrate panel is `base_q_idx`. A damaged superframe index, a header that does not parse and a slot never refreshed are in Diagnostics | Thumbnails (no decoder); references while a slot holds an unknown frame (after a header that does not parse, or a stream that does not start with a key frame) |
| Syntax detail | `decode_provenance`, the IVF frame header (size, timestamp), the superframe index, every `uncompressed_header` element at its bit position (FFmpeg's names), `derived` (frame kind, slot → frame for LAST / GOLDEN / ALTREF, frame / render size, bit depth, colour), `compressed_header` size, `tile_data` (tile grid and each tile's size) | The compressed header (`not parsed`: probabilities, `tx_mode`, interpolation filter) and the tile data (`not decoded`) |
| Overlays (`QP`, `HM`, `BT`, `EFF`, `PSNR`), modes F1 to F5 | A line `No analysis data for frame N -- nothing of it was decoded, so no overlay is drawn`; the status bar reads `No analysis data` | Any block cell: partitions, modes, motion vectors and coefficients are not read, so the provenance is `scaffold` for every frame and no grid is sent (a grid filled from the header would draw values no block was read for) |
| Decoded picture (`F10 YUV`) | A line under the picture area: `No VP9 decoder in this build` | The picture (#1150) |

### MPEG-2 video

Modes in the reference guide: Predictions, Transform, YUV, QP Map, Simple Motion (no loop-filter mode, because MPEG-2 has no loop filter). Syntax Info tabs: Pictures, Sequence, GOP, Picture, User, Stats.
Encoder: `mpeg2video` through `ffmpeg`. `trace_headers` shows header fields only.

| Tool | Encoder option (mpeg2video) | In the stream | Shown in the analyzer | Bitvue status |
|---|---|---|---|---|
| Intra DC precision | `-intra_dc_precision` (-1 to 3) | Not checked | Predictions (intra modes in green) | OVL-034 todo |
| Inter prediction and motion vectors | `-motion_est`, `-mepc`, `-mepre`, `-mpv_flags mv0` | Vectors visible with `ffprobe -flags2 +export_mvs -show_frames` on B frames | Predictions (inter in cyan, up to two MV pairs; the left pair is the first field) | OVL-034 todo, OVL-026 todo |
| Concealment motion vectors | No option | `concealment_motion_vectors=0` in every clip | Predictions (noted when present) | No item |
| Alternate scan | `-alternate_scan` | `alternate_scan=1` (0 by default) | Transform (blue block boundaries, `Skip` label) | OVL-034 todo |
| Quantization | `-non_linear_quant` (needs `-qmax 28`), `-qmin`, `-qmax` | `q_scale_type=1` (0 by default) | `QP Map` mode | OVL-002 partial, OVL-034 todo |
| Intra VLC table | `-intra_vlc` | `intra_vlc_format=1` | Not covered | No item |
| Picture types I/P/B | `-bf`, `-g`, `-b_strategy`, `-b_sensitivity` | Frame types from `ffprobe -show_frames` | `Pictures` tab | CODEC-013 partial |
| GOP | `-g`, `-flags +cgop` (needs `-sc_threshold 1000000000`) | `closed_gop=1` | `GOP` tab | CODEC-013 partial |
| Interlaced coding | `-flags +ildct+ilme` and a source filter `-vf setfield=tff` or `bff` (`-top` is not an encoder option) | The encoder produces interlaced **frame** pictures only (`picture_structure=3`, `interlaced_frame=1`); field pictures cannot be produced | Predictions (left pair = first field) | UI-029 todo |
| `repeat_first_field` (3:2 pulldown) | No option | Always 0 in the test clips | Not covered | No item |
| Chroma format, profile | `-pix_fmt yuv422p`, `-profile:v 0` | `chroma_format=2` | Supported-format list in the guide | No item |
| Sequence and picture extensions | `-seq_disp_ext`, `-video_format` | Extension headers appear in the trace | `Sequence` tab | CODEC-013 partial |
| Rate control, skipping | `-skip_threshold`, `-lmin`, `-lmax`, `-rc_eq` | Not tested | `Stats` tab (guide text not read) | No item |
| Containers | `-f mpegts` (TS), `-f mpeg` / `-f vob` (PS) | Generated; the PS and VOB files report `mpeg` | Container list in the guide | CONT-004 partial (TS), CONT-005 todo (PS) |

Decoder note: the `mpeg2video` decoder exports both motion vectors and QP data.

### VC-3 (DNxHD / DNxHR)

The reference guide has no VC-3 mode, syntax or selection-info chapter. It lists VC-3 only as a supported elementary stream (File > `Open bitstream as...`) and in a note about extracting packed RGB(A). The table therefore has no "shown in the analyzer" column.
Encoder: `dnxhd` through `ffmpeg`.

| Tool | Encoder option (dnxhd) | In the stream | Bitvue status |
|---|---|---|---|
| Profile, compression ID (DNxHD or DNxHR) | `-profile:v` with `dnxhd`, `dnxhr_lb`, `dnxhr_sq`, `dnxhr_hq`, `dnxhr_hqx`, `dnxhr_444` | The decoder debug log (`ffmpeg -v debug -i clip -f null -`) shows the compression ID (`cid`) | CODEC-016 partial |
| Fixed DNxHD formats | `-b:v` must equal a value in the format table; otherwise `video parameters incompatible with DNxHD` and the valid list is printed | A 1080p 36M clip gave a valid compression ID | CODEC-016 partial |
| Bit depth 8 or 10 | `-pix_fmt` (`yuv422p`, `yuv422p10le`, `yuv444p10le`, `gbrp10le`) | A 10-bit 720p clip reports `4:2:2 10 bits` | DEC-007 todo |
| Chroma 4:2:2 / 4:4:4 | `-profile:v dnxhr_444 -pix_fmt yuv444p10le` | A 4:4:4 clip was generated (about 394 KB) | DEC-007 todo |
| Interlaced coding | `-flags +ildct` and `-vf setfield=tff` | The decoder debug log has an `interlaced` field | No item |
| Quantization bias | `-ibias` | File size and compression ID are identical to the default clip, so the effect is not confirmed | OVL-033 partial |
| Nitris compatibility | `-nitris_compat` | File size and compression ID are identical to the default clip, so the effect is not confirmed | No item |
| Containers | `-f mxf`, `-f mov` | `.mxf` and `.mov` files generated (`AVdn` for DNxHD, `AVdh` for DNxHR in MOV) | CONT-007 todo (MXF), CONT-002 partial (MOV) |

### VVC (H.266)

Modes in the reference guide: Dual Tree, Coding Flow, Predictions (with a detail mode), Transform (detail mode), Reconstruction (detail mode), Inverse Map (detail mode), Loop Filter (detail mode), SAO (detail mode), Adaptive Filter (detail mode), YUV, Info overlays (Heat Map, QP Map, Inter Memory Reads), Simple Motion. The guide's `Reconstruction`, `Inverse Map`, `Heat Map`, `QP Map` and `Simple Motion` chapters are headings without body text.
Encoder: `vvencapp` (vvenc 1.14). Two things differ from the other codecs:

- `vvencapp --fullhelp` lists no coding-tool options. All of them are passed as `--additional Name=Value:Name=Value`. The names below were taken from the encoder library and each one was confirmed by actually encoding (an unknown name is rejected, for example `GPM=1` is an error and the accepted name is `GEO=1`).
- Neither FFmpeg's `trace_headers` nor `vvdecapp` prints tool flags for VVC. The "In the stream" column therefore comes from an SPS/PPS parser written for this research, checked against the encoder (for example `ISP=1` versus `ISP=0` changes only the `isp` flag). It means **the SPS/PPS flag is set, not that a coding unit actually uses the tool**.

| Tool | Encoder option (`--additional`) | In the stream (SPS/PPS flag) | Shown in the analyzer | Bitvue status |
|---|---|---|---|---|
| Dual tree | `DualITree=0/1` | `dual_tree` 0 or 1 | `Dual Tree` mode (luma/chroma switch); selection info (CU tree type) | OVL-029 partial, CODEC-020 partial, QA-006 todo |
| CTU size | `CTUSize=128` / `32` | `ctb` 128 / 32 (default 64) | Coding Flow (CTB grid); selection info | CODEC-012 partial |
| Quadtree and multi-type tree splits | `MaxMTTDepthISliceL`, `MaxMTTDepth`, `MinQTLumaISlice` | Depth 3 gives `mtt_intra_l=3`, `mtt_inter=3` (0 when off) | Predictions (CU splits); selection info | OVL-018 partial, CODEC-024 partial |
| MIP | `MIP=1` | `mip=1` | Prediction detail mode (`mip_flag`) | No per-tool item |
| ISP | `ISP=1` | `isp=1` | Transform (ISP CUs labelled `ISP`) | No per-tool item |
| MRL | `MRL=1` | `mrl=1` | Prediction detail mode (reference lines) | CODEC-020 partial |
| CCLM | `LMChroma=0/1` | `cclm` 0 or 1 (default 1) | Prediction detail mode | CODEC-020 partial, QA-006 todo |
| IBC | `IBC=0/1/2` (2 = automatic) | `ibc` 1 / 0; automatic gave 1 on `testsrc2` | Prediction detail mode (block vectors) | CODEC-020 partial |
| Palette | No option found (`Palette`, `PLT` rejected) | `palette=0` only | Not covered | No per-tool item |
| Transform skip, BDPCM | `TransformSkip=1:BDPCM=2` (`BDPCM=1` alone is an error) | `transform_skip=1`, `bdpcm=1` | Transform (BDPCM CUs marked in white) | No per-tool item |
| Affine, PROF | `Affine=1:AffineType=1:PROF=1` | `affine=1`, `affine6=1`, `prof=1` | Predictions (affine motion vectors) | No per-tool item |
| SbTMVP | `SbTMVP=1` | `sbtmvp=1` | Predictions | No per-tool item |
| GPM (geometric merge) | `GEO=1` | `gpm=1` | Predictions (split line drawn dashed) | No per-tool item |
| MMVD, CIIP | `MMVD=1`, `CIIP=1` | `mmvd=1`, `ciip=1` | Predictions | No per-tool item |
| BCW | `BCW=1` | `bcw=1` | Prediction detail mode | No per-tool item |
| SMVD, AMVR, BDOF, SBT | `SMVD=1`, `AMVR=1`, `BDOF=1`, `SBT=1` | `smvd=1`, `amvr=1`, `bdof=1`, `sbt=1` | Not covered in the guide's VVC chapter | No per-tool item |
| DMVR | `DMVR=0/1` (default 1) | `dmvr=0` when off | Prediction detail mode (motion buffer) | No per-tool item |
| TMVP | `TMVPMode=0/1/2` | `tmvp=0` when off | Not covered | No per-tool item |
| MTS | `MTS=1` | `mts=1`; `MTS=1` to `4` all gave `mts_intra_explicit=1`, `mts_inter_explicit=0` in the `faster` preset | Transform and Transform detail (transform types) | No per-tool item |
| LFNST | `LFNST=1` | `lfnst=1` | Transform detail (LFNST ID) | No per-tool item |
| Joint Cb-Cr coding | `JointCbCr=1` | `jcbcr=1` | Transform detail | No per-tool item |
| Dependent quantization | `DepQuant=1:SignHideFlag=0` (cannot be combined with sign hiding) | `dep_quant=1` | Transform detail | No per-tool item |
| Sign data hiding | `DepQuant=0:SignHideFlag=1` | `sdh=1` | Not covered | No per-tool item |
| Deblocking | `LoopFilterDisable=1`, `LoopFilterBetaOffset_div2`, `LoopFilterTcOffset_div2` | PPS `dbf_disabled_in_pps=1` | Loop Filter (green large, yellow strong, orange weak, red no filter) | OVL-020 partial |
| SAO | `SAO=0/1` | `sao=0` when off (default 1) | `SAO` mode | OVL-021 todo |
| ALF | `ALF=0/1`, `ALFSpeed`, `ALFUnitSize` | `alf` | Adaptive Filter | OVL-029 partial, SYN-010 partial, QA-006 todo |
| CC-ALF | `CCALF=0/1` | `ccalf=0` when off | Adaptive Filter detail | OVL-029 partial |
| LMCS | `LMCS=1` | `lmcs=1` | `Inverse Map` (guide: heading only) | OVL-029 partial, CODEC-020 partial, QA-006 todo |
| Tiles | `--tiles 2x1 --level 4.0` (without the level it fails at 320x240) | PPS `no_pic_partition=0` | Coding Flow (tile boundaries in thick green) | No per-tool item |
| Wavefront (WPP) | `WaveFrontSynchro=1` | `wpp=1` | Coding Flow (substream) | No per-tool item |
| Slices | No option found (`Slices` rejected) | Not verified | Coding Flow (slice boundaries in thick red) | No per-tool item |
| Sub-pictures | Not supported by the encoder library | Not testable | Coding Flow (beige boundaries) | CODEC-020 partial |
| Weighted prediction | No option found (`WeightedPred` rejected) | Not verified | `Ref Lists` tab (`W Y`, `O Y`, ... columns) | SYN-006 partial |
| Scaling list | No option found (`ScalingList` rejected) | `scaling_list=0` only | Not covered | SYN-010 partial |
| Virtual boundaries | Option not found | Not verified | Coding Flow (thin light-blue lines) | No per-tool item |

Analyzer modes that are not coding tools: `Reconstruction` (OVL-019 todo) and `Inter Memory Reads` (OVL-030 todo). Whether `Reconstruction` and `SAO` are shown for VVC is a parity gap, because the guide documents both modes for VVC and AVS3 while Bitvue lists them as todo for every codec.

What the desktop app shows for a raw H.266 (Annex B) file, checked on `vvc_vvenc_64x64_cra_rasl.266`, `vvc_vtm_128x64_subpics_wpp.266`, `vvc_vtm_64x64_444_scc.266` and `vvc_vvenc_64x64_mono8_ctu32_lmcs.266`:

| Area | Shows | Not shown (why) |
|---|---|---|
| Frame list, filmstrip, timeline | One entry per layer-0 picture unit in decoding order (a picture header NAL unit, a picture header in the slice header, or an AUD starts one): type (`IDR`, `CRA` for an IRAP picture of I slices, `GDR` for a GDR picture that is its own recovery point, else `I`, `P`, `B` from its slices), POC, display order from POC (restarting at each IRAP / GDR picture with NoOutputBeforeRecoveryFlag), temporal layer, offset and size. Details shows the NAL unit type (`Picture Type: IDR_W_RADL`, `RASL_NUT`, `STSA_NUT`, ...). Units of layers above 0, reserved NAL unit types, the RASL pictures of a starting CRA, pictures before a GDR recovery point and pictures with `ph_pic_output_flag` 0 are listed in Diagnostics (they keep their place in display order) | Thumbnails (no decoder); references of P / B pictures (`not available`: reference picture lists are not applied; intra pictures show `None`); frame rate when the SPS has no timing (VPS timing is not read) |
| Syntax detail | NAL unit headers, SPS / PPS / picture header fields, APS header with ALF filter counts, AUD fields, SEI messages (type and size), slice header, `slice_data` with every CTU read (coding units of both trees of a dual tree with mode `MODE_INTRA` / `MODE_INTER` / `MODE_IBC` / `MODE_PLT`, size, split, treeType, QpY, MVDs and ref_idx as coded); `decode_provenance` per picture (`scaffold` when its parameter sets are missing) | OPI / DCI / VPS fields, LMCS and scaling list APS data, SEI payloads; CTUs past a palette coding unit (#993); units of layers above 0 (`not decoded`) |
| `QP`, `PU`, `Ref Indices` overlays, `F1 Dual Tree`, `F2 Coding Flow` | Per minimum coding block, from the CTU walk; cells not read are drawn as no data, never a default value. `PU` colours each cell intra / inter / skip / IBC / palette. Partitions are the luma tree; for a dual tree the legend reads `Luma tree only` (the chroma tree is in the syntax tree). The status bar names the provenance | Motion vectors and block vectors (`MV`: not derived, #995); pictures without parameter sets (no overlay) |
| `F6 Inverse Map`, `F9 Adaptive Filter` | A notice that the LMCS mapping / per-CTU ALF flags are not extracted | Any LMCS or ALF cell (no data is drawn rather than one estimated from QP) |
| Decoded picture (`F10 YUV`, `F5`) | A line under the picture area: `No H.266/VVC decoder in this build`; the overlays are drawn on a black frame of the coded size | The picture (#1150) |

### AVS3

Modes in the reference guide: Prediction (detail), Transform (detail), Reconstruction (detail), Loop Filter (detail), SAO (detail), ESAO (detail), CCSAO (detail), Adaptive Filter (detail), YUV, Info Overlays (Heat, QpY, CoeffsY, PSNR, SSIM, Statistics). In the guide, the `QpY`, `PSNR` and `SSIM` sections are marked as to-be-written.
**No AVS3 encoder or decoder is installed on the test machine** (FFmpeg has only the raw demuxer `avs3`), so no test clip could be made and there is no "encoder option" or "in the stream" column.

| Tool or screen | Shown in the analyzer | Bitvue status |
|---|---|---|
| Stream structure | Syntax Info tabs `NAL`, `Sequence`, `Picture`, `Ref Lists`, `Block`, `Stats` | CODEC-014 partial, SYN-011 todo |
| CU partition (LCU quadtree) | `Prediction` (LCU splits in blue) | CODEC-031 todo |
| Angular intra, SAWP | `Prediction` (labels) | No per-tool item |
| IPF, IIP | `Prediction` (dark-green labels) | No per-tool item |
| IBC, ISC | `Prediction` (cyan labels) | No per-tool item |
| Inter sub-types (Skip, Inter, Direct, affine) | `Prediction` (L0 vectors orange, L1 purple) | No per-tool item |
| Inter refinement and filters (BGC, IPF, IPC, DMVR, ASR) | `Prediction` (dark-cyan labels) | No per-tool item |
| AMVR | `Prediction` details (AMVR index) | No per-tool item |
| Transform, residual | `Transform` (CU blue, TU yellow, QP at the bottom left) | CODEC-031 todo |
| Reconstruction | `Reconstruction` (picture, tile and block grids) | OVL-019 todo |
| Deblocking | `Loop Filter` (red none, green large, yellow strong, orange weak) | OVL-020 partial |
| SAO | `SAO` and its detail mode | OVL-021 todo |
| ESAO, CCSAO | `ESAO`, `CCSAO` and their detail modes | OVL-031 partial |
| Adaptive filter (ALF) | `Adaptive Filter` | OVL-031 partial |
| Info overlays | `Heat`, `QpY`, `CoeffsY`, `PSNR`, `SSIM`, `Statistics` | OVL-031 partial (`QpY`, `CoeffsY`), OVL-022 partial (`Heat`) |
| Plain picture | `YUV` | OVL-035 partial |

### JPEG XS

Modes in the reference guide: Precinct, Dequant, Transform, MCT, NLT, YUV (each with a detail mode). The guide has no info overlays or heat map for JPEG XS. Syntax Info tabs: NAL, Picture, Markers, Slice, Precinct. Selection info: Profile, Level, Chroma format, Bitdepth, Slice and more.
**No JPEG XS encoder or decoder is installed on the test machine** (FFmpeg has only the pipe demuxer `jpegxs_pipe`), so no test clip could be made.

| Tool or screen | Shown in the analyzer | Bitvue status |
|---|---|---|
| Codestream structure | Syntax Info tabs (picture header, markers, slices, precincts); selection info | CODEC-015 partial |
| Precinct and slice | `Precinct` (blocks of 16x16 pixels, slice boundaries) | OVL-032 partial |
| Dequantization | `Dequant` and its detail mode (type of inverse quantization) | OVL-032 partial |
| Wavelet transform | `Transform` and its detail mode (inverse transform per band) | OVL-032 partial |
| Multiple-component transform (MCT) | `MCT` and its detail mode | OVL-032 partial |
| Non-linear transform (NLT) | `NLT` and its detail mode (output scaling and level shift) | OVL-032 partial |
| Plain picture | `YUV` | OVL-035 partial (whether it covers JPEG XS is not stated) |

## Known issues

Places where the application differs from the reference guide or shows something wrong. Fixes are handled in the issues.

| Screen | Problem | Issue |
|---|---|---|
| Player | In screenshots the decoded picture is missing (`F10 YUV` and `F4` are black, only the overlays show). It appears when WebGPU is turned off, so decoding and drawing work; the picture sits on a WebGPU canvas that screenshot capture does not include. Whether a person sees it on a real screen is not verified | #456 |
| Filmstrip, timeline, statistics | Frames that re-show an earlier frame (2, 5, 8) are labelled `I`; they are actually P | #454 |
| Frame information | For some frames `qp_avg` is the hidden frame's value, not the shown frame's (frames 1 and 6) | #455 |
| `F5 Loop Filter` | Only luma edges are drawn. Per-block `delta_lf` is added to the level (7.14.4). The filter actually applied per sample line is not shown | #457 |
| `HM` | Draws motion-vector magnitude instead of bit usage | #458 |
| `HRD Buffer` | Only AV1 reports HRD data (AVC and HEVC `hrd_parameters` are not read). The AV1 model covers the first sequence header's first operating point; the minimum decode time and minimum presentation interval requirements (E.6.5, E.6.6), delayed random access points and spatial layer sizes are not modelled | #588 |
| Overlays on a mode | The overlay label is drawn over the mode label and is hard to read | #451 |
| `EFF` overlay | Draws bits per pixel instead of coding efficiency | #488 |
| Window layout | At the default window size `Stream Tree` and `Syntax Detail` show only one or two rows | #489 |
| Statistics | The bottom `STATS` panel shows `Keyframes: 4` and `I: 4` for a clip with one key frame | #454 |
