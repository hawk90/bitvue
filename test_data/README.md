# Test data

Small clips used by tests, the regression suite, fuzz seeding and the Electron self-test. Flat on purpose:
tests reach them as `../../test_data/<file>` (`include_bytes!`) or `test_data/<file>` (CWD = repo root).

Only synthetic or self-generated material belongs here. Do not add third-party clips (licence unclear
for a repo that ships under AGPL-3.0 and a commercial licence, and `sample_*` is bundled into the app).

## `sample_*` -- app demo clips (bundled)

`bitvue-desktop/package.json` `extraResources` ships exactly `sample_*` as `samples/` in the packaged
app (Welcome screen "Samples", `frontend/components/welcome/sampleCatalog.ts`).

Source: FFmpeg `testsrc2`, 352x288, 30 fps, 2 s (60 frames), yuv420p -- a synthetic test pattern, no
third-party content. FFmpeg 8, run in this directory:

```bash
enc() { ffmpeg -y -f lavfi -i "testsrc2=size=352x288:rate=30:duration=2" -pix_fmt yuv420p "$@"; }
enc -c:v libx264 -preset medium -crf 23 sample_h264.mp4
enc -c:v libx264 -preset medium -crf 23 -f h264 sample_h264.264
enc -c:v libx265 -preset medium -crf 28 -tag:v hvc1 sample_hevc.mp4
enc -c:v libx265 -preset medium -crf 28 -f hevc sample_hevc.265
enc -c:v libvpx-vp9 -b:v 500k -deadline good sample_vp9.mkv     # and .webm, and -f ivf for .ivf
enc -c:v libsvtav1 -crf 35 -f ivf sample_av1.ivf
```

| file | container | codec |
|---|---|---|
| `sample_av1.ivf` | IVF | AV1 (SVT-AV1) |
| `sample_h264.mp4`, `sample_h264.264` | MP4, Annex B | H.264 |
| `sample_hevc.mp4`, `sample_hevc.265` | MP4, Annex B | HEVC |
| `sample_vp9.ivf`, `.mkv`, `.webm` | IVF, MKV, WebM | VP9 |

Tests that read them: `bitvue-formats/tests/container_formats_test.rs` (MP4/Annex B extraction; the
expected sample sizes are ffprobe's packet sizes of `sample_h264.mp4`), and the derived fixtures below.

## Other clips

| file | what | provenance |
|---|---|---|
| `av1_aomenc_testsrc2.ivf`, `av1_rav1e_testsrc2.ivf`, `av1_svtav1_testsrc2.ivf` | same `testsrc2` pattern, 320x240, 12 frames, one per encoder (cross-encoder oracle tests vs dav1d) | `testsrc2` per the file names (command not recorded) |
| `av1_aomenc_tilegroups.ivf`, `av1_aomenc_tiles5.ivf` | aomenc, 320x240, 12 frames, several tiles / tile groups (#129) | presumably synthetic, command not recorded |
| `av1_aomenc_globalmotion.ivf` | aomenc 3.15.2, 352x288, 30 frames, synthetic zoom: `gm_type = ROTZOOM` on frames 4, 8, ... (the only clip with global motion; `oracle_test.rs`) | commands below |
| `av1_aomenc_superres.ivf` | aomenc 3.15.2, 352x288, 31 frames (30 shown + 1 hidden ALTREF) of `testsrc2`, every frame coded 313 wide (`SuperresDenom` 9) and upscaled to 352 (the only clip with superres; `oracle_test.rs`) | commands below |
| `av1_aomenc_superres12.ivf` | the superres clip with denominator 12 (coded 235 wide; 128x128 inter blocks with a residual, read per 64x64 chunk; `oracle_test.rs`) | commands below |
| `av1_aomenc_superres_random.ivf` | superres with a denominator chosen per frame (coded 176-352 wide), so most references have another size; no temporal vectors from them (`oracle_test.rs`) | commands below |
| `av1_aomenc_filmgrain.ivf` | aomenc 3.15.2, 352x288, 11 frames (10 shown + 1 hidden) of `testsrc2` with film grain test vector 5: scaling points for all planes, `update_grain = 0` on 9 frames (`oracle_test.rs`) | commands below |
| `av1_aomenc_filmgrain_cfl.ivf` | same source, film grain test vector 15: `chroma_scaling_from_luma` (`oracle_test.rs`) | commands below |
| `av1_aomenc_filmgrain_luma.ivf` | same source, film grain test vector 6: 14 luma points, no chroma points (`oracle_test.rs`) | commands below |
| `av1_fuzz_oversized_frame.ivf` | 5.6 KB, one key frame declaring 65536x65536 (no real picture data): minimized from a `stream_analysis` fuzz input that was itself a mutation of the clips above. Regression for the stateful decode allocating per declared frame size (`stream_state_test.rs`) | produced by the fuzzer: `cargo +nightly fuzz tmin -s none stream_analysis <artifact>` |
| `av1_fuzz_dav1d_pending_data.ivf` | 15 KB IVF of corrupt frames, minimized from an `av1_decode` fuzz input that was itself a mutation of the clips above. Regression for `Av1Decoder::send_data_owned` sending while dav1d still held unconsumed input, which panics inside the `dav1d` crate (`crates/bitvue-decode/tests/fuzz_regression_test.rs`). Its 10th packet size is garbage (129639883, past the 100 MB packet limit): the IVF reader keeps the 9 packets before it and reports the cut (#928; `bitvue-av1-codec` `ivf.rs`) | produced by the fuzzer: `cargo +nightly fuzz tmin -s none av1_decode <artifact>` |
| `av1_fuzz_dav1d_oversized_picture.ivf` | 5.6 KB, one frame declaring 65536x65536 (the same shape as `av1_fuzz_oversized_frame.ivf`, found independently by the `av1_decode` target). Regression for dav1d allocating the picture of a declared size, over 10 GB, when `Av1Decoder` gave it no frame size limit (`crates/bitvue-decode/tests/fuzz_regression_test.rs`). Its 2nd packet size is garbage (3829068607): the IVF reader keeps packet 0 and reports the cut (#928; `bitvue-av1-codec` `ivf.rs`) | produced by the fuzzer: `cargo +nightly fuzz run -s none av1_decode` (oom artifact, not minimized) |
| `av1_fuzz_dav1d_frame_thread_hang.ivf` | 16 KB IVF of corrupt frames from an `av1_decode` fuzz timeout (unminimized). With dav1d frame threading on, repeated decodes of it hang in `dav1d_get_picture`; `Av1Decoder` sets `max_frame_delay = 1` (`crates/bitvue-decode/tests/fuzz_regression_test.rs`). dav1d refuses its packet 3 (EINVAL); `bitvue decode -o` skips it and writes the dav1d 1.5.5 CLI's 11 frames byte for byte (#862; `bitvue-cli` `decode_cli_regressions.rs`) | produced by the fuzzer: `cargo +nightly fuzz run -s none av1_decode` (timeout artifact) |
| `av1_aomenc_194x72.ivf` | aomenc 3.15.2, 194x72, 11 frames (10 shown + 1 hidden) of `testsrc2`: a width that is not a multiple of 8 (`oracle_test.rs`) | commands below |
| `av1_aomenc_114x136_palette.ivf` | aomenc 3.15.2, 114x136, 2 frames of `testsrc2`, palette on and most other tools off: blocks reaching past the right edge (`oracle_test.rs`) | commands below |
| `av1_aomenc_72x40_420_palette.ivf`, `av1_aomenc_76x44_screen.ivf`, `av1_aomenc_136x72_obmc_warp.ivf` | aomenc 3.15.3, 4:2:0 `testsrc2`: a screen-content key frame and an inter frame with `force_integer_mv` and `allow_warped_motion` both set (72x40, 2 frames), 10 screen-content frames (76x44), 8 frames with OBMC and warped motion and blocks cut by the right and bottom edges (136x72). Each decodes symbol for symbol like dav1d (#866; `bitvue-av1-codec` `oracle_test.rs`) | commands below |
| `av1_aomenc_33x17_420.ivf`, `_422.ivf`, `_444.ivf`, `_420_10bit.ivf`, `_mono.ivf` | aomenc, 33x17 (odd width and height), 3 frames of `testsrc2` scaled down, one per chroma layout (profile 0, 2, 1), a 10-bit 4:2:0 and a monochrome (profile 0, `--monochrome`, no chroma planes): chroma planes rounded up to 17x9 / 17x17 (#757, #814; `bitvue-decode/tests/odd_dimensions_test.rs`, sidecar `decode_bridge`, CLI `decode_golden.rs`) | commands below |
| `av1_aomenc_256x144_mono.ivf`, `av1_aomenc_352x288_mono_lr.ivf` | aomenc 3.15.3, monochrome (profile 0, `--monochrome`) `testsrc2`: 5 frame headers with a hidden frame, `delta_lf_present` on the key frame and `cdef_bits = 1` on the hidden one (256x144, 2.5 KB); `SgrProj` loop restoration on both inter frames (352x288, 2.3 KB). With `av1_aomenc_33x17_mono.ivf`, each decodes symbol for symbol like dav1d (#886: `cdef_params()` read chroma strengths for one plane; `bitvue-av1-codec` `oracle_test.rs`, `packet_headers.rs`) | commands below |
| `av1_aomenc_33x17_render.ivf` | `av1_aomenc_33x17_420.ivf` with a 66x17 render size coded on its key frame (`render_and_frame_size_different` = 1; same pixels as the source): 2:1 pixels, dav1d writes `A2:1` (#857; CLI `yuv_dump.rs`, `decode_golden.rs`) | `scripts/patch_av1_render_size.py`, below |
| `av1_aomenc_72x40_422_palette.ivf`, `av1_aomenc_98x50_422.ivf`, `av1_aomenc_128x128_422_sb128.ivf`, `av1_aomenc_24x24_422_lossless.ivf` and the same four with `444` | aomenc 3.15.3, 4:2:2 (profile 2) and 4:4:4 (profile 1) `testsrc2`: a screen-content key frame with palette and CfL (72x40), 8 frames with inter frames (98x50, not a multiple of 8), 128x128 superblocks with 128x128 / 128x64 coded blocks (64x64 chunks), lossless (24x24). Each decodes symbol for symbol like dav1d (#864; `bitvue-av1-codec` `oracle_test.rs`) | commands below |
| `av1_aomenc_segmentation_palette.ivf` | aomenc, 128x128, 8 frames of `testsrc2`, `--aq-mode=1`: segmentation on every frame (78 key-frame blocks outside segment 0) and 63 palette blocks on the key frame (`tests/tool_fixtures.rs`) | commands below |
| `av1_aomenc_skipmode_palette.ivf` | aomenc, 128x128, 8 frames of a 4x4 tiling of a 32x32 `testsrc2` crop, `--tune-content=screen`: 8 palette blocks on the key frame, `skip_mode_present` on frame 4 with 4 skip-mode blocks (`tests/tool_fixtures.rs`) | commands below |
| `av1_svtav1_intrabc_allowed.ivf` | SVT-AV1 4.2.0, 128x128, 3 frames of the same tiling, `--scm 1 --enable-intrabc 1`: the key frame sets `allow_intrabc` (no block uses it; the copy itself is covered by `av1_aomenc_intrabc_glyphs.ivf`) (`tests/tool_fixtures.rs`) | commands below |
| `av1_aomenc_intrabc_glyphs.ivf` | aomenc 3.15.3, 320x192, 2 key frames of a synthetic text page (12 random 8x8 two-level glyphs repeated on a flat background), `--tune-content=screen`: 231 of 243 blocks per frame use intra block copy, both frames `Verified` (the only clip with blocks that use it; `tests/tool_fixtures.rs`) | commands below |
| `av1_aomenc_lossless_tiled.ivf`, `av1_aomenc_lossless_testsrc2.ivf` | aomenc, 128x128, 3 frames, `--lossless=1` (CodedLossless): the tiled pattern (504 bytes) and `testsrc2` (11 KB), 64x64 superblocks. Regression for #388 (chroma cut into 4x4 transform blocks); every frame decodes as `Verified` (`tests/tool_fixtures.rs`) | commands below |
| `av1_aomenc_lossless_segq_all_zero.ivf`, `av1_aomenc_lossless_segq_lossy_segment.ivf` | aomenc 3.15.3, 64x64, 8 frames of `testsrc2`, `--lossless=1`; then `scripts/patch_av1_segment_lossless.py` gives inter frames 4-6 (OBU_FRAME order) segmentation without a map update (every block stays in segment 0) and `SEG_LVL_ALT_Q` data no encoder writes: base_q_idx 1 / 255 / 40 with every segment at qindex 0 (`CodedLossless`), or base_q_idx 0 with unused segments above 0 (not `CodedLossless`: loop filter, CDEF, restoration and transform mode coded). dav1d 1.5.5 decodes both to the unpatched clip's MD5 `d32b962c9e1865b80e0bac1007760f6c` and symbols (#988; `oracle_test.rs`, `tests/tool_fixtures.rs`) | commands below |
| `av1_aomenc_lossless_segq_mixed.ivf` | aomenc 3.15.3, 128x128, 1 key frame of `testsrc2`, lossless through `--min-q=0 --max-q=0 --aq-mode=1` (segmentation, blocks in several segments, every ALT_Q 0); the script then gives segments 1 and 3 ALT_Q 4 and 60, so their blocks are lossy and the rest lossless. Not written by the encoder for that: syntax oracle only, dav1d 1.5.5 rejects the frame after 21,669 symbols and the first 19,331 match the parser's (#988; `oracle_test.rs`) | commands below |
| `av1_aomenc_decoder_model.ivf` | aomenc, 128x128, 3 frames of `testsrc2`, CBR, `--timing-info=model`: the sequence header signals a decoder model (`decoder_model_info`, `decoder_model_present_for_this_op`), so every frame header carries `temporal_point_info()` and `buffer_removal_time` (spec 5.9.2). dav1d decodes 3/3; every frame is `Verified` (`tests/tool_fixtures.rs`, #538) | commands below |
| `av1_aomenc_delta_lf.ivf` | aomenc, 192x128, 6 frames of `testsrc2`, `--deltaq-mode=1 --delta-lf-mode=1`: the key frame signals `delta_lf_present` (`delta_lf_res = 1`, not multi) and is `Verified`; 67 of its 93 blocks carry a non-zero `DeltaLF` (`tests/tool_fixtures.rs`, #591) | commands below |
| `av1_aomenc_deltaq_segmentation.ivf` | aomenc 3.15.3, 192x128, 6 frames (7 frame OBUs, one hidden) of `testsrc2`, `--deltaq-mode=1 --enable-tpl-model=1 --aq-mode=1`: the only clip with `delta_q_present` and `SEG_LVL_ALT_Q` on the same frames (OBUs 0-2; every key-frame block's qindex is `CurrentQIndex` plus its segment's ALT_Q, 15 to 117), segmentation without delta-Q on OBUs 3-6, `segmentation_update_map = 0` on OBUs 4-6. Per-block qindex and segment id compared with dav1d on every OBU (#998, #1007; `qp_extractor` oracle test): OBUs 4-6 take their ids from the previous frame's segment map | commands below |
| `av1_libaom_activemap_cyclic_refresh.ivf` | libaom 3.15.3 through `scripts/av1_activemap_enc.c`, 192x128, 14 frames of `testsrc2`, real-time mode, CBR 60 kbit/s, `AV1E_SET_AQ_MODE` 3 (cyclic refresh) and an active map whose inactive 48x64 window at (0, 32) is coded in segment 7 with `SEG_LVL_SKIP`: the only clip with a skip segment (`SegIdPreSkip`, 41 segment-7 blocks) and with `segmentation_temporal_update = 1` (frame 12, predicted ids taken from the previous frame's map). Per-block qindex and segment id compared with dav1d on every frame (#1011, #1007; `qp_extractor` oracle test) | commands below |
| `av1_aomenc_decoder_model_underflow.ivf` | `av1_aomenc_decoder_model.ivf` with `decoder_buffer_delay` and `encoder_buffer_delay` cut from 45000 to 600 (6.7 ms) in the sequence header: the key frame (14 240 bits, 9.5 ms at the level's 1.5 Mbit/s) is not complete at its removal time, so the decoder model reports a smoothing buffer underflow at frame 0 (spec E.6.4, #587). Same slice data, dav1d decodes 3/3 | commands below |
| `av1_aomenc_timing_constant.ivf` | aomenc, 128x128, 12 frames of `testsrc2`, CBR, `--timing-info=constant`: `timing_info` with an equal picture interval and no `decoder_model_info`, the stream the decoder model's resource availability mode runs on (spec E.3.1, #587) | commands below |
| `hevc_x265_cra_rasl_64x32.hevc` | x265 4.3, 64x32, 9 frames of `testsrc2`, `--open-gop --keyint 6`: a CRA (POC 6) mid-stream followed by RASL pictures POC 5 and 4; POC runs on through the CRA (#856; CLI `decode/extract.rs`) | commands below |
| `hevc_x265_radl_64x32.hevc` | x265 4.3, 64x32, 7 frames of `testsrc2`, `--radl 2`: the second IDR (`IDR_W_RADL`) is followed by two RADL pictures with POC -1 and -2, the only clip with a negative POC (#840; CLI `decode/extract.rs`, `decode_golden.rs`) | commands below |
| `hevc_x265_slices_64x64.hevc` | x265 4.3, 64x64, 8 frames of `testsrc2`, 32x32 CTBs, `--slices 2 --open-gop --keyint 4 --bframes 2`: every picture is two slice segments, the second at `slice_segment_address` 2 (2 bits); I, P (weighted prediction table) and B slices with the RPS in the slice header, a CRA at POC 4 (#859; `x265_clip_oracle_test.rs`) | commands below |
| `hevc_x265_cra_poc100_64x32.hevc` | x265 4.3, 64x32, 104 frames of `testsrc2`, `--log2-max-poc-lsb 4` (x265 signals MaxPicOrderCntLsb 64), `--temporal-layers 2` (TSA_N pictures with TemporalId 1), `--open-gop --keyint 100`: a CRA at POC 100 with lsb 36 and PicOrderCntMsb 64. Tests rewrite it to a BLA, cut the stream at the CRA and put an end of sequence NAL unit before it (#861; `x265_clip_oracle_test.rs`), and the CLI checks the POC period such a CRA opens (#925; `decode/extract.rs`, `decode_cli_regressions.rs`) | commands below |
| `hevc_x265_scaling_list_64x64.hevc` | x265 4.3, 64x64, 3 frames of `testsrc2`, `--scaling-list` with the custom list file below: `sps_scaling_list_data_present_flag` 1, lists predicted from another matrix (`scaling_list_pred_matrix_id_delta` 1) and from the default (0), coded 16x16 / 32x32 DC values (#851; `bitvue-hevc` `x265_clip_oracle_test.rs`) | commands below |
| `hevc_x265_sps_rps_64x64.hevc` | x265 4.3, 64x64, 8 frames of `testsrc2`, two-pass `--multi-pass-opt-rps`: 7 short-term RPS sets in the SPS, every slice picks one by `short_term_ref_pic_set_idx` (#851; `x265_clip_oracle_test.rs`) | commands below |
| `hevc_x265_sps_rps_interpred_64x64.hevc` | `hevc_x265_sps_rps_64x64.hevc` with SPS sets 1..=6 rewritten as inter RPS predictions (`inter_ref_pic_set_prediction_flag` 1, deltaRps +1, +1, -5, +1, +1, -3, some `use_delta_flag` 0) by `scripts/hevc_sps_inter_rps.py`. FFmpeg decodes both clips to the same MD5 `ed2e72ea3ef05b6402487e1f79cde365` (#851; `x265_clip_oracle_test.rs`) | commands below |
| `hevc_x265_hrd_vui_64x64.hevc` | x265 4.3, 64x64, 3 frames of `testsrc2`, `--hrd` with VBV, `--temporal-layers 2` and every VUI part x265 writes (SAR, overscan, full range, BT.709, chroma location, default display window), then FFmpeg `hevc_metadata` for vui_poc_proportional_to_timing_flag: hrd_parameters() with NAL HRD for two sub-layers (#924; `x265_clip_oracle_test.rs`) | commands below |
| `hevc_x265_sps_ext_64x64.hevc` | `hevc_x265_hrd_vui_64x64.hevc` with every SPS tail rewritten by `scripts/hevc_sps_vui_tail.py`: bitstream_restriction(), sps_range_extension(), sps_multilayer_extension(), sps_scc_extension() with palette predictor initializers, sps_extension_4bits 0b1010 and extension data. Header-syntax oracle only: the range / SCC flags change how the slice data would decode (#924; `x265_clip_oracle_test.rs`) | commands below |
| `hevc_x265_vps_hrd_64x64.hevc` | `hevc_x265_hrd_vui_64x64.hevc` with the VPS tail rewritten by `scripts/hevc_vps_hrd.py`: 4 layer sets, timing info and 4 hrd_parameters() (sub-picture NAL + VCL HRD with 2 CPBs, NAL only with 32 CPBs, neither, cprms_present_flag 0), then vps_extension_flag. Header-syntax oracle against FFmpeg `trace_headers` (#932; `bitvue-hevc` `vps_hrd_test.rs`) | commands below |
| `hevc_x265_weighted_pred_64x64.hevc`, `hevc_x265_weighted_pred_400_64x64.hevc` | x265 4.3, 64x64, 12 frames of `testsrc2` with a fade in and out, `--weightp --weightb --ref 3 --bframes 3`, 4:2:0 and 4:0:0: P and B slices with up to 3 / 2 active references and non-default luma / chroma weights and offsets (`delta_chroma_log2_weight_denom` up to 6). Every pred_weight_table() against FFmpeg `trace_headers` (#935; `bitvue-hevc` `pred_weight_table_test.rs`) | commands below |
| `hevc_synthetic_scc_headers.hevc` | Not encoded: VPS, SPS, PPS and three slice NAL units (I, P, B) written bit by bit by `bitvue-hevc` `scc_slice_header_test.rs` (64x64 4:4:4, SCC profile): sps_scc_extension() with sps_curr_pic_ref_enabled_flag and motion_vector_resolution_control_idc 2, pps_scc_extension() with ACT offsets and palette predictor initializers after a pps_range_extension(), slice headers with use_integer_mv_flag, slice_act_*_qp_offset at the PpsActQpOffset + offset limits, list_entry_l0 with the current picture in NumPicTotalCurr. 4 bytes of filler as slice data: header-syntax oracle against FFmpeg `trace_headers` only (#933) | commands below |
| `hevc_synthetic_pps_multilayer.hevc` | Not encoded: VPS (vps_max_layers_minus1 3), SPS and three PPSs, each with an IDR slice, written bit by bit by `bitvue-hevc` `pps_multilayer_3d_extension_test.rs`: pps_multilayer_extension() with an inferred scaling list, three reference location offsets (each part present / absent, values at their limits), a split colour mapping table (cm_octant_depth 1, CMResLSBits 8) and an unsplit one (CMResLSBits 0), each followed by a pps_scc_extension(). 4 bytes of filler as slice data: header-syntax oracle against FFmpeg `trace_headers` only; FFmpeg does not parse pps_3d_extension(), which is tested by hand (#936) | commands below |
| `hevc_x265_skip_wpp_sao_64x64.hevc` | 8 identical frames, CTU 16, 2 slices, WPP, SAO, P/B. Every P/B CTU is skip (x265 CSV 100 % skip); slice data offsets checked against FFmpeg trace_headers (#923; `ctu_scan_test.rs`) | commands below |
| `hevc_x265_skip_corner_lossless_64x64.hevc` | Static picture with a 6x6 box moving only inside the last 16x16 CTU, lossless (cu_transquant_bypass), no WPP. CTUs 0..14 of each P frame are skip by construction (#923; `ctu_scan_test.rs`) | commands below |
| `hevc_x265_*` CTU walk clips (5) | x265 4.4, `testsrc2` with `scroll` and noise, 1.6-14 KB: AMP, rect partitions, transform skip, cu_qp_delta at 8x8 QGs, chroma QP offsets, B pyramid, merge (96x64 4:2:0); Main 10 WPP CTU 16 with cu-lossless; 4:0:0; 12-bit QP 1 without sign hiding (48x32); 4:4:4 CU 32 with inter transform trees down to 4x4. Every syntax element, residual coefficient and arithmetic decoder state of every CTU and coding unit against the reference decoder's trace (HM 20.0 `TAppDecoder`, `scripts/hevc_hm_trace_fixture.py`, `tests/fixtures/*.hm`, `bitvue-hevc` `ctu_scan::hm_oracle_tests`) (#1137, #1134) | commands below |
| `hevc_hm_*` CTU walk clips (8) | HM 20.0 `TAppEncoder`, `testsrc2`, 1.1-24 KB: 4:4:4 RExt (cross-component prediction, implicit / explicit RDPCM, transform skip up to 16x16, persistent Rice adaptation, chroma QP adjustment, cu_qp_delta) in B and P slices; lossless 4:4:4; 4:2:0 random access with 2x2 tiles, PCM, AMP and transquant bypass (512x128); slices in dependent slice segments with WPP; 4:2:2 10-bit with PCM and transform skip; 4:4:4 16-bit with extended precision and CABAC bypass alignment; 4:4:4 16-bit with tiles and WPP. For what x265 does not write. Same oracle; with the x265 clips the walk decodes a bin with every context / initType pair but the 11 `hm_oracle_tests` pins (#1137) | commands below |
| `av1_aomenc_33x1_420.ivf`, `_422.ivf`, `_444.ivf` and the same three for `1x17` and `1x1` | aomenc 3.15.3, one frame of `testsrc2` scaled to one pixel tall, wide or both, per chroma layout (profile 0, 2, 1): chroma plane sizes that coincide with another layout's (33x1 4:2:0 is 4:2:2's size, 1x17 4:2:2 is 4:4:4's), so the label must be dav1d's `pixel_layout` (#842; `bitvue-decode/tests/odd_dimensions_test.rs`) | commands below |
| `avc_x264_34x18_422.h264`, `avc_x264_33x17_444.h264`, `avc_x264_34x18_420_10bit.h264` | FFmpeg 9.1 libx264 (x264 0.165), 3 frames of `testsrc2` scaled down, 4:2:2, odd-sized 4:4:4 and 10-bit 4:2:0: pictures the FFmpeg decoder converts to 4:2:0 8-bit, whose rows are padded (#844; `bitvue-decode/tests/ffmpeg_test.rs`) | commands below |
| `avc_x264_mmco5_poc0_64x32.h264`, `avc_x264_mmco5_poc2_64x32.h264` | FFmpeg 9.1 libx264 (x264 0.165), 64x32 `testsrc2`, CAVLC, two slices per picture; `scripts/avc_insert_mmco5.py` adds memory_management_control_operation 5 to P pictures (type 0: picture 10 of I P B B ..., 30 frames; type 2: pictures 3 and 9 of 15 P-only frames) and renumbers frame_num / pic_order_cnt_lsb after them. POC oracle only: later slices still reference pictures the mmco 5 removed (#860; `bitvue-avc` `poc_test.rs`) | commands below |
| `avc_x264_slices4_mbaff_64x128.h264` | FFmpeg 9.1 libx264 (x264 0.165), 12 frames of `testsrc2` 64x128, 4 slices per picture, MBAFF (`interlaced`, `tff`, delta_pic_order_cnt_bottom -1), 3 B frames with B pyramid: pictures that share frame_num, frame POC oracle from FFmpeg `-debug pict` (#931; `bitvue-avc` `frames_poc_test.rs`) | commands below |
| `avc_x264_baseline_slices4_64x64.h264`, `avc_x264_baseline_aso_64x64.h264` | x264 0.165, Baseline, 8 frames of `testsrc2` 64x64 (16 MBs), 4 slices per picture, IDR every 4, `--no-deblock`; then the same stream with the slice NAL units of each picture reordered by `scripts/avc_reorder_slices.py` (arbitrary slice order: the first_mb_in_slice 0 slice first, last, in the middle). The frames of both hold the same NAL units and POC (#937; `bitvue-avc` `frames_aso_test.rs`). FFmpeg 9.1 splits the reordered Annex B stream into 16 frames (first_mb_in_slice 0 starts a picture for it); in an MP4 with whole-picture samples it decodes pictures that keep the MB-0 slice first to the same frame MD5s | commands below |
| `avc_x264_cavlc_*.h264` (10 clips) | x264 0.165, CAVLC (`--no-cabac`), `testsrc2` with `scroll` (motion), 1.3-8.6 KB each: I only (Baseline, I_NxN and I_16x16); P and B with 3 references, weighted prediction and every partition; High with 8x8 transform, B pyramid and temporal direct; 3 slices with constrained intra prediction at QP 44; QP 1 (level escapes with level_prefix 15); 10-bit QP 1 (level_prefix 16); 10-bit lossless (transform bypass, I_PCM); 4:2:2, 4:4:4 (Cb / Cr coded like luma) and 4:0:0. Every macroblock of every picture against FFmpeg `-debug mb_type+qp` (`ffmpeg_mb_oracle_test.rs`) and every macroblock's syntax elements (CBP, mb_qp_delta, bit position; per residual block coeff_token, levelVal, total_zeros and run_before values) against the reference decoder's trace (JM 19.1 `ldecod` with tracing; `scripts/avc_jm_trace_fixture.py`, `tests/fixtures/*.jm`, the crate's `jm_oracle_tests`). JM and FFmpeg decode every clip to the same output (#1105) | commands below |
| `avc_x264_cavlc_*_noise_*`, `*_gray_*`, `*_desat_*` (7 clips) | x264 0.165, CAVLC, 4 frames each, 1.2-5.9 KB, `--no-psy --deadzone-inter 0 --deadzone-intra 0 --trellis 0`: 4:2:2 with noise at QP 26 and 36, 4:0:0 with noise (intra QP 32, P QP 24), desaturated `testsrc2` (intra QP 36 / 44, P and B QP 44). For the CAVLC table entries the other clips do not decode (4:2:2 chroma DC, coded_block_pattern codeNums); same oracles as the clips above (#1105) | commands below |
| `avc_x264_cabac_*.h264` (11 clips) | x264 0.165, CABAC, the commands of the `avc_x264_cavlc_*` clips without `--no-cabac` (1.3-8.2 KB): I only; P and B with 3 references, weighted prediction and every partition; High with 8x8 transform, B pyramid and temporal direct; 3 slices with constrained intra prediction at QP 44; QP 1 and 10-bit QP 1 (coeff_abs_level_minus1 escapes); 10-bit lossless; 4:2:2, 4:4:4 and 4:0:0; and `mvjump` (P, 4 frames cropped at jumping offsets, for mvd bin 0 with an absMvdComp sum above 32). Every macroblock of every picture against FFmpeg `-debug mb_type+qp` and every syntax element, coded_block_flag and coefficient of every macroblock, with the arithmetic decoder's codIRange / codIOffset / bit position, against the reference decoder's trace (JM 19.1 `ldecod`, `scripts/avc_jm_trace_fixture.py`, the crate's `jm_oracle_tests`) (#1022) | commands below |
| `avc_jm_cabac_*.h264` (6 clips) | JM 19.1 `lencod` (encoder_main.cfg), CABAC, 48x32, 1.8-8.8 KB: cabac_init_idc 1 with field pictures and 8x8 transform; cabac_init_idc 2 at QP 0 on noise (every macroblock I_PCM) with explicit B weighting; 4:4:4 field pictures; 4:4:4 Intra16x16 (frame and field, for the Cb / Cr DC and AC contexts); 4:4:4 8x8 transform at QP 6. For what x264 does not write (cabac_init_idc 1 / 2, field pictures, I_PCM under CABAC); with the x264 clips the walk decodes a bin with 1014 of the 1024 ctxIdx (`jm_oracle_tests` pins the rest). Same oracles (#1022) | commands below |
| `vp9_libvpx_4160x16_tiles.ivf` | FFmpeg 9.1 libvpx-vp9 (libvpx 1.17.0), 4160x16, 2 frames of `testsrc2`, `-tile-columns 6`: `Sb64Cols` 65 gives `minLog2TileCols` 1 and `maxLog2TileCols` 4, so `tile_cols_log2` 4 is three increment bits and no terminating 0 (#848; `bitvue-vp9` `header_oracle_test.rs`) | commands below |
| `vp9_libvpx_576x32_resize.ivf` | libvpx 1.17.0 through `scripts/vp9_resize_enc.c`, 6 frames of `testsrc2`, no hidden frames: 3 at 576x32 (`tile_cols_log2` 1), then `vpx_codec_enc_config_set` to 288x16, which the 4th frame (inter) codes with `found_ref` 0 0 0 and the 5th and 6th take from slot 0 (`found_ref[0]` 1) (#849; `bitvue-vp9` `header_oracle_test.rs`) | commands below |
| `jpegxs_svt_64x32_422_10bit.jxs` | SVT-JPEG-XS 0.11 (`ee54e70`), 2 codestreams of `testsrc2`, 64x32 4:2:2 10-bit, 3 bpp: Ppih 0x4A44, Nlx 5, Nly 2, Hsl 4, Lcod 768 (#853; `bitvue-jpegxs` `codestream_test.rs`) | commands below |
| `jpegxs_svt_70x38_rgb_rct.jxs` | SVT-JPEG-XS 0.11, 1 codestream of `testsrc2`, 70x38 RGB 8-bit, 4 bpp, `--color-transform 1` (Cpih 1, RCT), Nlx 3, Nly 1, odd size (#853) | commands below |
| `jpegxs_svt_64x32_nlt_quadratic.jxs`, `jpegxs_svt_64x32_nlt_extended.jxs` | The first codestream of `jpegxs_svt_64x32_422_10bit.jxs` with an NLT segment inserted in front of its SLH and Lcod updated (SVT-JPEG-XS cannot encode NLT): Tnlt 1 (sigma 1, alpha 5) and Tnlt 2 (T1 256, T2 0x1234, E 3). `SvtJpegxsDecApp` decodes both to output that differs from the source's, so it read and applied the segment (#909; `bitvue-jpegxs` `overlay_nlt_test.rs`) | commands below |
| `jpegxs_svt_64x24_420.jxs` | SVT-JPEG-XS 0.11, 1 codestream of `testsrc2`, 64x24 4:2:0 8-bit, 3 bpp, Nlx 3, Nly 2, Hsl 2 (3 slices): chroma with Sy 2 has one vertical level less, so 20 bands, not 24 (#1133; `bitvue-jpegxs` `precinct_walk_test.rs`) | commands below |
| `jpegxs_svt_40x18_444_lossless.jxs` | SVT-JPEG-XS 0.11, 1 codestream of `testsrc2`, 40x18 4:4:4 8-bit, `--lossless 1` (Fq 0), Nlx 2, Nly 1, Hsl 2: 9 precinct rows in 5 slices, the last slice one row (#1133; `precinct_walk_test.rs`) | commands below |
| `mpeg2_ffmpeg_64x32_ibp.m2v`, `mpeg2_ffmpeg_64x48_422_interlaced.m2v`, `mpeg2_ffmpeg_4112x16.m2v`, `mpeg2_ffmpeg_16x2832.m2v` | FFmpeg 9.1 `mpeg2video`, `testsrc2` / flat gray: 8 frames I/P/B in two closed GOPs; 5 frames 4:2:2 interlaced (TFF) at 120 Mbit/s max (bit_rate_extension 1, profile_and_level_indication 0x85) with loaded intra / non-intra matrices, non-linear q_scale_type, alternate scan, intra_dc_precision 2, a sequence display extension and drop-frame time code 01:02:03;04; one I frame 4112 wide (horizontal_size_extension 1); one I frame 2832 tall (slice_vertical_position_extension). Header oracle: FFmpeg `trace_headers` as `scripts/mpeg2_trace_fixture.py` fixtures (#906; `bitvue-mpeg2-codec` `ffmpeg_trace_oracle_test.rs`) | commands below |
| `mpeg1_ffmpeg_48x32.m1v` | FFmpeg 9.1 `mpeg1video`, 4 frames of `testsrc2`, I P B P in decode order. FFmpeg's `trace_headers` does not read MPEG-1: oracle is ffprobe (size, packet positions, picture types) (#906) | commands below |
| `vc3_dnxhr_lb_256x120.dnxhd`, `vc3_dnxhr_hqx_264x136_10bit.dnxhd`, `vc3_dnxhr_444_256x120.dnxhd` | FFmpeg 9.1 `dnxhd`, `testsrc2`: 2 frames DNxHR LB 8-bit 4:2:2 (CID 1274), 2 frames DNxHR HQX 10-bit 4:2:2 at 264x136 (CID 1271, width not a multiple of 16), 1 frame DNxHR 444 10-bit (CID 1270). 256x120 is the encoder's minimum; DNxHD CIDs are fixed 1080/720 sizes (188 KB+ a frame) and are hand-built instead. Oracle: ffprobe `stream=width,height,pix_fmt,profile,bits_per_raw_sample:packet=pos,size` (#905; `bitvue-vc3` `dnxhd_header_test.rs`) | commands below |
| `vc3_dnxhr_sq_384x208.dnxhd`, `vc3_dnxhr_lb_256x1104.dnxhd` | FFmpeg 9.1 `dnxhd`, `testsrc2`, 1 frame each: DNxHR SQ (CID 1273) at 384x208, frame size 24576 (312 MBs × 18944/255 rounded to 4096, above the 8192 floor); DNxHR LB 256x1104, 69 macroblock rows > 68, so the header is 0x284 bytes and the prefix `00 00 02 84 03`. Same ffprobe oracle (#1004) | commands below |
| `avs3_synthetic_main10_352x288.avs3` | Not encoded: sequence header (Main10 0x22, level 0x20, 352x288 4:2:0, sample/encoding precision 2, frame_rate_code 3, low_delay, SAO and ALF on), user data, I / P / B picture headers (picture_qp 32 / 40 / 45) each followed by a one-byte patch unit, sequence end, written bit by bit by `bitvue-avs3` `spec_header_test.rs` from the uavs3d reference decoder's syntax (`dec_parse_sqh`, `dec_parse_pic_header`). No AVS3 encoder or decoder here; FFmpeg's `avs3` parser is the only oracle: profile 34, `yuv420p10le`, 25/1, packets at 0 (key), 51, 69 (#907) | the test writes the same bytes |
| `vvc_vvenc_64x64_cra_rasl.266`, `vvc_vvenc_64x64_lowdelay.266` | vvenc 1.14, 64x64 `testsrc2`, 10-bit Main 10: 34 frames random access with an access unit delimiter and an MD5 suffix SEI per picture, IDR_W_RADL + RADL, then a CRA (SPS/PPS repeated) + RASL, STSA (types 20 15 16 7 24 2 9 3 1); 10 frames low delay, IDR_N_LP + TRAIL (15 16 8 0). (#968; `bitvue-vvc` `ffmpeg_nal_oracle_test.rs`) | commands below |
| `vvc_vvenc_64x64_mono8_ctu32_lmcs.266`, `vvc_vvenc_128x64_tiles_wpp.266`, `vvc_vvenc_70x38_confwin_hrd_vui_ctu128.266` | vvenc 1.14, `testsrc2`, 4-6 frames each: 4:0:0 8-bit CTU 32 with LMCS and SAO, no ALF; 4:2:0 10-bit CTU 32 with 2 tile columns and WPP (3 entry points per slice); 70x38 4:2:0 8-bit CTU 128 with a conformance window, reference picture resampling, HRD and VUI (colour description, chroma location). With the two clips above and the decoder's `sample_176x144_9f_10bit.266`, the FFmpeg `trace_headers` oracle of the SPS/PPS/PH/slice header parsers (#974, #975; `sps_ffmpeg_oracle_test.rs`) | commands below |
| `vvc_vvenc_64x48_static_ra.266`, `vvc_vvenc_96x64_tiles_wpp_noep.266`, `vvc_vvenc_64x64_pan_slow.266`, `vvc_vvenc_128x64_pan_wpp_sao.266` | vvenc 1.14, `testsrc2` 4:2:0 10-bit, CU syntax oracle against VTM 24.0 block statistics: one frame repeated 9 times, 64x48 (bottom CTU row cut by the picture edge, CTU 64), all-skip B pictures; one frame repeated 5 times, 96x64 CTU 32, 2x2 tiles with WPP and no entry points (substreams follow each other's `byte_alignment()`); 9 moving frames 64x64, `--preset slow`, single-tree I slices; a 320x64 frame panned 1 pixel per frame through a 128x64 window, 17 frames, CTU 32, WPP and SAO, merge/AMVP CUs and skipped CTUs with SAO merge flags. (#986; `bitvue-vvc` `cu_vtm_oracle_test.rs`) | commands below |
| `vvc_vvenc_64x64_inter_tools.266`, `vvc_vtm_64x64_lowdelay_p.266`, `vvc_vtm_64x64_444_scc.266`, `vvc_vtm_64x64_gbr_act.266`, `vvc_vtm_64x64_422_12bit_rext.266`, `vvc_vtm_128x64_subpics_wpp.266`, `vvc_vtm_64x64_tb64_p.266`, `vvc_vtm_64x64_tb64_b.266`, `vvc_vtm_128x128_ra.266`, `vvc_vtm_128x64_alf_p.266`, `vvc_vtm_128x64_alf_b.266`, `vvc_vtm_128x64_mts_zero_out.266` | vvenc 1.14 / VTM 24.0 `EncoderApp`, `testsrc2` (rotated, panned, blurred or with `noise`), CTU walk oracle against the VTM 24.0 element trace (`.vtm` fixtures): 9 frames 8-bit random access with affine, SBT, CIIP, BCW, MMVD, SMVD, GPM, AMVR, explicit MTS, sign hiding without dependent quantization, `cabac_init_flag`, QPA cu_qp_delta; 6 frames low delay P (dependent quantization, cu_qp_delta, cu_chroma_qp_offset lists, LFNST, MTS, ISP, MIP, SBT, affine AMVR, max TB 32); 3 frames 4:4:4 YUV and 3 frames GBR screen content (IBC, BDPCM, ACT, transform skip incl. chroma, joint Cb-Cr; B and P slices); 2 frames 4:2:2 12-bit (extended precision, RRC Rice extension, persistent Rice adaptation, reverse last position, TSRC Rice in the slice header, chroma QP offsets); 3 frames 128x64 CTU 32 with 2 subpictures, 2 tiles, 3 rectangular slices and WPP; 2+2 frames of 64x64 CUs only (64x64 transform blocks, P and B); 5 frames 128x128 random access with 128-wide CUs; 4+4 frames CTU 32 with ALF in P and B slices; 3 frames (464 B) of 32x32 CUs only with explicit MTS and no LFNST over a cosine at horizontal frequency 17/64, so 32x32 luma TBs whose coded subblocks reach column 4 but not 5 (MtsZeroOutSigCoeffFlag 0 at its boundary: no mts_idx). The 12-bit clip needs VTM built with `-DENABLE_HIGH_BITDEPTH=ON`; vvdec 3.3.0 refuses it. VTM 24.0's encoder fails with palette enabled (`CodingStructure::addCU`), so no clip has palette (#1137; `bitvue-vvc` `ctu::vtm_oracle_tests`) | commands below |
| `av1_test.ivf` | AV1, 320x240, 25 fps, 250 frames | command not recorded |
| `avc_test.h264`, `hevc_test.hevc`, `vp9_test.ivf` | 320x240 | x264 / x265 / libvpx; content and command not recorded |

The six rows marked "not recorded" predate this README (added in unrelated commits); they are
almost certainly synthetic (320x240 is not the size of any standard test sequence), but nothing in the
repository proves it and the exact commands were not kept.
Re-encode them from `testsrc2` if a file ever needs to be reproducible.

`av1_aomenc_globalmotion.ivf` (FFmpeg 8, aomenc; the zoom makes aomenc pick a ROTZOOM model on some frames):

```bash
ffmpeg -y -f lavfi -i "testsrc2=s=704x576:r=30:d=2,zoompan=z='1+0.004*on':x='iw/2-(iw/zoom/2)':y='ih/2-(ih/zoom/2)':d=1:s=352x288:fps=30" -pix_fmt yuv420p -f yuv4mpegpipe zoom.y4m
aomenc --cpu-used=1 --limit=30 --enable-global-motion=1 --lag-in-frames=0 --end-usage=q --cq-level=30 --ivf -o av1_aomenc_globalmotion.ivf zoom.y4m
```

`av1_aomenc_superres.ivf` (FFmpeg 8, aomenc):

```bash
ffmpeg -y -f lavfi -i "testsrc2=size=352x288:rate=30:duration=1" -pix_fmt yuv420p -f yuv4mpegpipe src.y4m
aomenc src.y4m --ivf -o av1_aomenc_superres.ivf --limit=30 --cpu-used=6 --end-usage=q --cq-level=30 --superres-mode=1 --superres-denominator=9 --superres-kf-denominator=9
```

`av1_aomenc_superres12.ivf` (same source as above):

```bash
aomenc src.y4m --ivf -o av1_aomenc_superres12.ivf --limit=30 --cpu-used=6 --end-usage=q --cq-level=30 --superres-mode=1 --superres-denominator=12 --superres-kf-denominator=12
```

`av1_aomenc_superres_random.ivf` (same source as above):

```bash
aomenc src.y4m --ivf -o av1_aomenc_superres_random.ivf --limit=30 --cpu-used=6 --end-usage=q --cq-level=30 --superres-mode=2
```

`av1_aomenc_filmgrain.ivf`, `av1_aomenc_filmgrain_cfl.ivf`, `av1_aomenc_filmgrain_luma.ivf` (same source as above; the number is aomenc's `--film-grain-test`):

```bash
aomenc src.y4m --ivf -o av1_aomenc_filmgrain.ivf --limit=10 --cpu-used=6 --end-usage=q --cq-level=30 --film-grain-test=5
aomenc src.y4m --ivf -o av1_aomenc_filmgrain_cfl.ivf --limit=10 --cpu-used=6 --end-usage=q --cq-level=30 --film-grain-test=15
aomenc src.y4m --ivf -o av1_aomenc_filmgrain_luma.ivf --limit=10 --cpu-used=6 --end-usage=q --cq-level=30 --film-grain-test=6
```

`av1_aomenc_194x72.ivf`:

```bash
ffmpeg -y -f lavfi -i "testsrc2=size=194x72:rate=30:duration=1" -pix_fmt yuv420p -f yuv4mpegpipe src.y4m
aomenc src.y4m --ivf -o av1_aomenc_194x72.ivf --limit=10 --cpu-used=6 --end-usage=q --cq-level=30
```

`av1_aomenc_33x17_*.ivf` (FFmpeg 9.1, aomenc 3.15.3; `testsrc2` only renders even sizes, hence the `scale`). The tests
compare the decoded planes with the FNV-1a 64 of `dav1d -i <clip> -o out.yuv` (dav1d 1.5.5):
`420` `0xe4a04bfb2e16678f`, `422` `0x87fda2e739497663`, `444` `0x2920548bfafa2781`, `420_10bit` `0x36b260b7942e84e2`,
`mono` `0x2993de5f33c8f08d` (Y only, 1683 bytes).
`dav1d -i <clip> -o out.y4m` (whole file, header included): `420` `0xa2f5298a701e2da3`, `422` `0x74626634b36936cb`,
`444` `0x696646f393f9c0e9`, `420_10bit` `0x5ccdc099aeda4e91`, `mono` `0x3e817be67b61c21e`, `render` `0x0169e4646e3ec268`.
`420_10bit` reduced to 8 bits by `aomdec --rawvideo --output-bit-depth=8 -o out.yuv <clip>` (aomdec 3.15.3,
truncation `v >> 2`): `0x468bb4fbea7549f1` (2601 bytes).

```bash
enc() { # <pix_fmt> <profile> <bit depth> <suffix>
  ffmpeg -y -f lavfi -i "testsrc2=s=64x32:r=30:d=0.1,scale=33:17" -pix_fmt "$1" -strict -1 -f yuv4mpegpipe src.y4m
  aomenc -q --cpu-used=8 --profile=$2 --bit-depth=$3 --input-bit-depth=$3 --limit=3 --lag-in-frames=0 \
    --end-usage=q --cq-level=30 --ivf -o "av1_aomenc_33x17_$4.ivf" src.y4m
}
enc yuv420p 0 8 420; enc yuv422p 2 8 422; enc yuv444p 1 8 444; enc yuv420p10le 0 10 420_10bit
# render size (#857): bit 14 of the key frame's header is render_and_frame_size_different
python3 scripts/patch_av1_render_size.py av1_aomenc_33x17_420.ivf av1_aomenc_33x17_render.ivf 14 66 17
# monochrome (#814): the 4:2:0 source, chroma dropped by the encoder
ffmpeg -y -f lavfi -i "testsrc2=s=64x32:r=30:d=0.1,scale=33:17" -pix_fmt yuv420p -strict -1 -f yuv4mpegpipe src.y4m
aomenc -q --cpu-used=8 --profile=0 --bit-depth=8 --monochrome --limit=3 --lag-in-frames=0 \
  --end-usage=q --cq-level=30 --ivf -o av1_aomenc_33x17_mono.ivf src.y4m
```

`av1_aomenc_256x144_mono.ivf`, `av1_aomenc_352x288_mono_lr.ivf` (FFmpeg 9.1, aomenc 3.15.3; #886). SHA-256:
`256x144_mono` `6a4d9bccd368947377af7deb84d39b0534f9e99da01576b41c8015bce5ac2304`, `352x288_mono_lr`
`dec4dd3ff0e3c4dc9bed2a20d0c662338f100a05be1357f7542444377dc9d10c` (the commands below reproduce both byte for
byte). FNV-1a 64 of `dav1d -i <clip> -o out.yuv` (dav1d 1.5.5, Y only): `256x144_mono` `0x55fde669604adf96`
(147456 bytes), `352x288_mono_lr` `0xf26fd37c1b32494b` (304128 bytes).

```bash
enc() { # <size> <frames> <name> <aomenc options...>
  local s=$1 fr=$2 n=$3; shift 3
  ffmpeg -y -f lavfi -i "testsrc2=s=$s:r=30:d=0.3" -pix_fmt yuv420p -strict -1 -f yuv4mpegpipe src.y4m
  aomenc -q --profile=0 --bit-depth=8 --monochrome --limit="$fr" --end-usage=q --enable-restoration=1 \
    --deltaq-mode=1 --enable-tpl-model=1 --delta-lf-mode=1 --cpu-used=0 --ivf -o "av1_aomenc_$n.ivf" "$@" src.y4m
}
enc 256x144 4 256x144_mono --cq-level=28
enc 352x288 3 352x288_mono_lr --cq-level=40
```

`av1_aomenc_{72x40,98x50,128x128,24x24}_{422,444}*.ivf` (FFmpeg 9.1, aomenc 3.15.3; #864). FNV-1a 64 of
`dav1d -i <clip> -o out.yuv` (dav1d 1.5.5): `72x40_422_palette` `0xdd621cd1a6368a14`,
`72x40_444_palette` `0xd8a943474addd0ed`, `98x50_422` `0x29eb3c7942177b84`, `98x50_444` `0xc5a1a216edd59c71`,
`128x128_422_sb128` `0xb6a615737177e515`, `128x128_444_sb128` `0x7e42a89bdfece3ec`, `24x24_422_lossless`
`0xf1136d1322da827d`, `24x24_444_lossless` `0x357b38eba0f93311`.

```bash
enc() { # <name> <pix_fmt> <profile> <filter> <frames> <aomenc options...>
  local n=$1 pf=$2 pr=$3 vf=$4 fr=$5; shift 5
  ffmpeg -y -f lavfi -i "$vf" -pix_fmt "$pf" -f yuv4mpegpipe src.y4m
  aomenc -q --profile="$pr" --limit="$fr" --end-usage=q --cpu-used=6 --ivf -o "av1_aomenc_$n.ivf" "$@" src.y4m
}
for l in 422:yuv422p:2 444:yuv444p:1; do IFS=: read s pf pr <<< "$l"
  enc 72x40_${s}_palette "$pf" "$pr" "testsrc2=size=72x40:rate=30:duration=1" 1 \
    --cq-level=30 --tune-content=screen --enable-palette=1 --enable-intrabc=0
  enc 98x50_${s} "$pf" "$pr" "testsrc2=size=98x50:rate=30:duration=1" 8 --cq-level=40
  enc 128x128_${s}_sb128 "$pf" "$pr" "testsrc2=size=16x16:rate=30:duration=1,scale=128x128:flags=bilinear" 3 \
    --cq-level=25 --sb-size=128
  enc 24x24_${s}_lossless "$pf" "$pr" "testsrc2=size=24x24:rate=30:duration=1" 2 --lossless=1
done
```

`av1_aomenc_72x40_420_palette.ivf`, `av1_aomenc_76x44_screen.ivf`, `av1_aomenc_136x72_obmc_warp.ivf` (FFmpeg 9.1,
aomenc 3.15.3; #866). FNV-1a 64 of `dav1d -i <clip> -o out.yuv` (dav1d 1.5.5): `72x40_420_palette`
`0x5602183fe7dcbc91`, `76x44_screen` `0x56b73de947983218`, `136x72_obmc_warp` `0x549a3b603baad0fe`.

```bash
enc() { # <name> <size> <frames> <aomenc options...>
  local n=$1 s=$2 fr=$3; shift 3
  ffmpeg -y -f lavfi -i "testsrc2=size=$s:rate=30:duration=1" -pix_fmt yuv420p -f yuv4mpegpipe src.y4m
  aomenc -q --profile=0 --limit="$fr" --end-usage=q --ivf -o "av1_aomenc_$n.ivf" "$@" src.y4m
}
enc 72x40_420_palette 72x40 2 --cpu-used=6 --cq-level=30 --tune-content=screen --enable-palette=1 --enable-intrabc=0
enc 76x44_screen 76x44 10 --cpu-used=4 --cq-level=30 --tune-content=screen
enc 136x72_obmc_warp 136x72 8 --cpu-used=1 --cq-level=45 --enable-obmc=1 --enable-warped-motion=1
```

`av1_aomenc_114x136_palette.ivf`:

```bash
ffmpeg -y -f lavfi -i "testsrc2=size=114x136:rate=30:duration=1" -pix_fmt yuv420p -f yuv4mpegpipe src.y4m
aomenc src.y4m --ivf -o av1_aomenc_114x136_palette.ivf --limit=2 --cpu-used=6 --end-usage=q --cq-level=30 --tune-content=screen --enable-restoration=0 --enable-cdef=0 --enable-cfl-intra=0 --enable-filter-intra=0 --enable-intrabc=0 --enable-tx64=0 --enable-angle-delta=0 --enable-smooth-intra=0 --enable-paeth-intra=0 --enable-intra-edge-filter=0 --enable-rect-tx=0 --enable-rect-partitions=0 --enable-ab-partitions=0 --enable-1to4-partitions=0 --enable-palette=1
```

`av1_aomenc_segmentation_palette.ivf`, `av1_aomenc_skipmode_palette.ivf`, `av1_svtav1_intrabc_allowed.ivf` (aomenc 3.15.2 / SVT-AV1 4.2.0; the frames that `tests/tool_fixtures.rs` expects to decode as `Verified` are listed there):

```bash
ffmpeg -y -f lavfi -i "testsrc2=size=128x128:rate=10:duration=1.2" -pix_fmt yuv420p -f yuv4mpegpipe src.y4m
aomenc src.y4m --ivf -o av1_aomenc_segmentation_palette.ivf --limit=8 --cpu-used=2 --sb-size=64 --threads=1 --end-usage=q --cq-level=30 --min-q=0 --max-q=63 --aq-mode=1 --lag-in-frames=0

ffmpeg -y -f lavfi -i "testsrc2=size=32x32:rate=10:duration=1.2" -vf "tile=4x4:nb_frames=1,fps=10,loop=loop=11:size=1" -frames:v 8 -pix_fmt yuv420p -f yuv4mpegpipe tiled8.y4m
aomenc tiled8.y4m --ivf -o av1_aomenc_skipmode_palette.ivf --limit=8 --cpu-used=1 --sb-size=64 --threads=1 --end-usage=q --cq-level=20 --min-q=0 --max-q=63 --tune-content=screen --enable-intrabc=1 --enable-palette=1 --lag-in-frames=0
SvtAv1EncApp -i tiled8.y4m -b av1_svtav1_intrabc_allowed.ivf --scm 1 --enable-intrabc 1 --preset 4 --lp 1 --keyint 0 -n 3
```

```bash
aomenc tiled8.y4m --ivf -o av1_aomenc_lossless_tiled.ivf --limit=3 --cpu-used=1 --sb-size=64 --threads=1 --lag-in-frames=0 --lossless=1 --tune-content=screen
aomenc src.y4m --ivf -o av1_aomenc_lossless_testsrc2.ivf --limit=3 --cpu-used=1 --sb-size=64 --threads=1 --lag-in-frames=0 --lossless=1
ffmpeg -f lavfi -i testsrc2=size=128x128:rate=30:duration=1 -pix_fmt yuv420p -f yuv4mpegpipe s128.y4m
aomenc s128.y4m --ivf -o av1_aomenc_decoder_model.ivf --end-usage=cbr --target-bitrate=200 --lag-in-frames=0 --timing-info=model --limit=3 --cpu-used=8
ffmpeg -f lavfi -i testsrc2=size=192x128:rate=10 -frames:v 6 -pix_fmt yuv420p -f yuv4mpegpipe s192.y4m
aomenc s192.y4m --ivf -o av1_aomenc_delta_lf.ivf --limit=6 --cpu-used=6 --end-usage=q --cq-level=30 --deltaq-mode=1 --delta-lf-mode=1 --enable-tpl-model=1
python3 scripts/patch_av1_buffer_delay.py av1_aomenc_decoder_model.ivf av1_aomenc_decoder_model_underflow.ivf 600
ffmpeg -f lavfi -i testsrc2=size=128x128:rate=30:duration=2 -pix_fmt yuv420p -f yuv4mpegpipe s60.y4m
aomenc s60.y4m --ivf -o av1_aomenc_timing_constant.ivf --end-usage=cbr --target-bitrate=200 --lag-in-frames=0 --timing-info=constant --limit=12 --cpu-used=8 --threads=1
```

(`src.y4m` here is the 128x128 `testsrc2` source of the commands above.)

`av1_aomenc_lossless_segq_all_zero.ivf`, `av1_aomenc_lossless_segq_lossy_segment.ivf`,
`av1_aomenc_lossless_segq_mixed.ivf` (FFmpeg 9.1, aomenc 3.15.3; #988). SHA-256: `segq_all_zero`
`a06a21a9bba085a47954a94fd740044e13e465674771048affe9c8226f4907b5`, `segq_lossy_segment`
`e972a4ebd0d5f191ef633f30630f03bf98619897247231e17cdc50ad0396f57f`, `segq_mixed`
`4e9d2ccfaea3b405d783e13ce59656b00ad957f19263f88fe3bf5b1a1768750f`; the unpatched encodes `ll.ivf`
`c5e1783f0f403b6f6eb3c6dad45d523e8feca9f4f1506c2023ac8af5a76f2acd`, `aq.ivf`
`b95c90b2634275631543a6c0e1261122d9e8c8bb74869a3f319e7e386193d5e6`. The positions are each frame's
`base_q_idx` bit in FFmpeg's `trace_headers` minus its OBU header and `obu_size` bits.

```bash
ffmpeg -y -f lavfi -i testsrc2=size=64x64:rate=30 -frames:v 8 -pix_fmt yuv420p -f yuv4mpegpipe s64.y4m
aomenc s64.y4m --ivf -o ll.ivf --limit=8 --cpu-used=6 --sb-size=64 --threads=1 --lossless=1
python3 scripts/patch_av1_segment_lossless.py ll.ivf av1_aomenc_lossless_segq_all_zero.ivf \
  4:58:1:-1/-2/-255/-1/-128/-1/-1/-3:-63/x/x/5/x/x/20/x \
  5:59:255:-255/-255/-255/-255/-255/-255/-255/-255:x/x/x/x/x/-1/-2/-3 \
  6:58:40:-40/-41/-200/-40/-255/-40/-99/-40:1/1/1/x/x/x/x/x
python3 scripts/patch_av1_segment_lossless.py ll.ivf av1_aomenc_lossless_segq_lossy_segment.ivf \
  4:58:0:0/1/-255/-5/255/0/0/x 5:59:0:x/0/0/0/0/0/0/1 6:58:0:-1/2/x/3/4/5/6/7
ffmpeg -y -f lavfi -i "testsrc2=size=128x128:rate=10:duration=1.2" -pix_fmt yuv420p -f yuv4mpegpipe s128.y4m
aomenc s128.y4m --ivf -o aq.ivf --limit=1 --cpu-used=2 --sb-size=64 --threads=1 --end-usage=q --cq-level=0 \
  --min-q=0 --max-q=0 --aq-mode=1 --lag-in-frames=0
python3 scripts/patch_av1_segment_lossless.py aq.ivf av1_aomenc_lossless_segq_mixed.ivf \
  0:8:0:x/4/x/60/x/x/x/x:-63/-63/-63/-63/-63/-63/-63/x
```

`av1_aomenc_deltaq_segmentation.ivf` (FFmpeg 9.1, aomenc 3.15.3; #998). SHA-256
`8aa2fdc54779c1c52d307ee060d980f817076b9cf02312d207763d64d8ae4795`, source `s192.y4m`
`b0d98708ecc5f4fcd03a6f92614685dc31650f58c90282ba789b6dbe8c315ef5`:

```bash
ffmpeg -y -f lavfi -i "testsrc2=size=192x128:rate=10:duration=1.2" -pix_fmt yuv420p -f yuv4mpegpipe s192.y4m
aomenc s192.y4m --ivf -o av1_aomenc_deltaq_segmentation.ivf --limit=6 --cpu-used=6 --threads=1 --end-usage=q \
  --cq-level=30 --deltaq-mode=1 --enable-tpl-model=1 --aq-mode=1
```

`av1_libaom_activemap_cyclic_refresh.ivf` (FFmpeg 9.1, libaom 3.15.3; #1011, #1007; aomenc has no option for an
active map). SHA-256 `dd8fd25e5f73698f02914d0b0564c153637605ec69250f031bf4a5276452506e`, source `s14.y4m`
`c3c051c8622aedf7a9f2109a57194a113d67c039bfd2b0f547231f9bd2625caa`:

```bash
ffmpeg -y -f lavfi -i "testsrc2=size=192x128:rate=30" -frames:v 14 -pix_fmt yuv420p s14.y4m
cc -O2 -o av1_activemap_enc ../scripts/av1_activemap_enc.c $(pkg-config --cflags --libs aom)
./av1_activemap_enc s14.y4m av1_libaom_activemap_cyclic_refresh.ivf 14 60 10   # frames, kbit/s, cpu-used
```

`av1_aomenc_intrabc_glyphs.ivf` (the sources above never made an encoder pick intra block copy; a text-like page of repeated glyphs does):

```bash
python3 - <<'PY'
import random
random.seed(1)
W, H = 320, 192
glyphs = [[[random.choice([40, 215]) for _ in range(8)] for _ in range(8)] for _ in range(12)]
Y = [[235] * W for _ in range(H)]
for r in range(0, H, 16):
    for c in range(0, W, 8):
        if random.random() < 0.8:
            g = random.choice(glyphs)
            for y in range(8):
                for x in range(8):
                    Y[r + 4 + y][c + x] = g[y][x]
with open('doc.y4m', 'wb') as f:
    f.write(f"YUV4MPEG2 W{W} H{H} F30:1 Ip A1:1 C420jpeg\n".encode())
    for _ in range(2):
        f.write(b"FRAME\n")
        f.write(bytes(v for row in Y for v in row))
        f.write(bytes([128]) * (W * H // 2))
PY
aomenc doc.y4m --ivf -o av1_aomenc_intrabc_glyphs.ivf --limit=2 --cpu-used=2 --tune-content=screen --enable-intrabc=1 --end-usage=q --cq-level=20 --lag-in-frames=0 --kf-max-dist=0
```

`hevc_x265_radl_64x32.hevc`, `hevc_x265_cra_rasl_64x32.hevc` (FFmpeg 9.1, x265 4.3; `--no-info` drops x265's settings SEI):

```bash
ffmpeg -y -f lavfi -i "testsrc2=s=64x32:r=30:d=0.3" -pix_fmt yuv420p -f rawvideo src.yuv
x265 --input src.yuv --input-res 64x32 --fps 30 --output hevc_x265_radl_64x32.hevc --preset ultrafast \
  --bframes 2 --radl 2 --keyint 4 --min-keyint 4 --no-open-gop --no-info --frames 7
# hevc_x265_cra_rasl_64x32.hevc, same src.yuv (0.3 s = 9 frames)
x265 --input src.yuv --input-res 64x32 --fps 30 --output hevc_x265_cra_rasl_64x32.hevc --preset ultrafast \
  --bframes 2 --b-adapt 0 --keyint 6 --min-keyint 6 --open-gop --no-info --frames 9
```

`hevc_x265_cra_poc100_64x32.hevc` (FFmpeg 9.1, x265 4.3; #861). SHA-256
`26edb1f3a7e05c6bc9514611113879fce74b8378800f411c3913e9cdfac35fce`. FFmpeg's decoder zeroes PicOrderCntMsb at BLA
pictures only, so for the cut stream (first picture a CRA) and the CRA after an end of sequence NAL unit its POCs
(-28.., 100..) differ from H.265 8.1.3 / 8.3.1 (36..); the tests use the spec values.

```bash
ffmpeg -y -f lavfi -i "testsrc2=s=64x32:r=30:d=3.5" -pix_fmt yuv420p -f rawvideo src.yuv
x265 --input src.yuv --input-res 64x32 --fps 30 --output hevc_x265_cra_poc100_64x32.hevc --preset ultrafast \
  --log2-max-poc-lsb 4 --open-gop --keyint 100 --min-keyint 100 --bframes 2 --b-adapt 0 --temporal-layers 2 \
  --no-info --frames 104
```

`hevc_x265_slices_64x64.hevc` (FFmpeg 9.1, x265 4.3; #859, the issue's command). SHA-256
`e65090af74f9353c4f2b7a49dcd9d415cf2b107a2fabb8936093fbee95f51a19`.

```bash
ffmpeg -y -f lavfi -i "testsrc2=s=64x64:r=30:d=0.3" -pix_fmt yuv420p -f rawvideo src.yuv
x265 --input src.yuv --input-res 64x64 --fps 30 --output hevc_x265_slices_64x64.hevc --ctu 32 --slices 2 \
  --open-gop --keyint 4 --bframes 2 --b-adapt 0 --no-info --frames 8
```

`hevc_x265_scaling_list_64x64.hevc`, `hevc_x265_sps_rps_64x64.hevc`, `hevc_x265_sps_rps_interpred_64x64.hevc` (FFmpeg 9.1,
x265 4.3; #851). SHA-256: `scaling_list` `956c94c6abba3a08a987d884452511e419dbecf52191e600fd983707be119b76`, `sps_rps`
`6a081a98910eb937d59720da92c2b66a72d13073b8d390ec13c18ac9b5aecdcd`, `sps_rps_interpred`
`06ad33ee512b9068250ea722b31142b22a69af0c6eb4f560754028bce9a042fd`. The bit positions 197 / 301 passed to the script are those of the
first `st_ref_pic_set()` and of `long_term_ref_pics_present_flag` in `ffmpeg -bsf:v trace_headers`.

```bash
ffmpeg -y -f lavfi -i "testsrc2=s=64x64:r=30:d=0.3" -pix_fmt yuv420p -f rawvideo src.yuv
python3 - <<'PY' # HM-style scaling list file: ramps, matrices 1 and 2 equal, 4x4 inter Cb flat 16 (= default)
out = []
for si, (s, n) in enumerate([("4X4", 16), ("8X8", 64), ("16X16", 64), ("32X32", 64)]):
    for li, nm in enumerate(["INTRA%s_LUMA", "INTRA%s_CHROMAU", "INTRA%s_CHROMAV",
                             "INTER%s_LUMA", "INTER%s_CHROMAU", "INTER%s_CHROMAV"]):
        base = 20 if li in (1, 2) else 16 if li == 4 else 12 + li + si
        vals = [16 if li == 4 else min(255, base + i % 8 + (i // 8) * 2) for i in range(n)]
        w = 4 if n == 16 else 8
        out.append(nm % s + " =")
        out += [",".join(map(str, vals[r:r + w])) + "," for r in range(0, n, w)]
        if si >= 2:
            out += [nm % s + "_DC =", str(base + si * 3) + ","]
open("sl.txt", "w").write("\n".join(out) + "\n")
PY
x265 --input src.yuv --input-res 64x64 --fps 30 --output hevc_x265_scaling_list_64x64.hevc --preset ultrafast \
  --frames 3 --no-info --scaling-list sl.txt
O="--input src.yuv --input-res 64x64 --fps 30 --bframes 2 --b-adapt 0 --keyint 8 --no-info --frames 8 \
  --multi-pass-opt-rps --stats rps.stats --bitrate 100"
x265 $O --pass 1 --output /dev/null
x265 $O --pass 2 --output hevc_x265_sps_rps_64x64.hevc
python3 scripts/hevc_sps_inter_rps.py hevc_x265_sps_rps_64x64.hevc hevc_x265_sps_rps_interpred_64x64.hevc 197 301
```

`hevc_x265_hrd_vui_64x64.hevc`, `hevc_x265_sps_ext_64x64.hevc` (FFmpeg 9.1, x265 4.3; #924). SHA-256: `hrd_vui`
`4ae2f399669a8056cbb85dda238d3736ec35d7f27173ffacbbce3f80e0932250`, `sps_ext`
`3c2be9b725402da163436c0cf04f2f5038f05b490d13499bd27e34cb2946db34`. `tick_rate=30000/1000` is written reduced (1 / 30).
500 is the bit position of bitstream_restriction_flag in `ffmpeg -bsf:v trace_headers`.

```bash
ffmpeg -y -f lavfi -i "testsrc2=s=64x64:r=30:d=0.1" -pix_fmt yuv420p -f rawvideo src.yuv
x265 --input src.yuv --input-res 64x64 --fps 30 --output hrd0.hevc --preset ultrafast --frames 3 --no-info \
  --bframes 2 --temporal-layers 2 --hrd --vbv-bufsize 500 --vbv-maxrate 400 --bitrate 300 \
  --sar 1 --overscan show --range full --colorprim bt709 --transfer bt709 --colormatrix bt709 --chromaloc 1 \
  --display-window 2,4,6,8
ffmpeg -y -i hrd0.hevc -c copy -bsf:v "hevc_metadata=tick_rate=30000/1000:num_ticks_poc_diff_one=2" -f hevc \
  hevc_x265_hrd_vui_64x64.hevc
python3 scripts/hevc_sps_vui_tail.py hevc_x265_hrd_vui_64x64.hevc hevc_x265_sps_ext_64x64.hevc 500
```

`hevc_x265_vps_hrd_64x64.hevc` (#932). SHA-256 `dee4abcabce67ba6d402bdc558e13189b05d28297324c37105b7481c1ff29144`.
193 is the bit position of vps_num_layer_sets_minus1 in `ffmpeg -bsf:v trace_headers`. FFmpeg 9.1 infers the
common information of a cprms_present_flag 0 HRD as absent instead of taking the previous HRD's (7.4.3.1); the
clip's HRD 3 follows one with neither NAL nor VCL HRD so both readings agree.

```bash
python3 scripts/hevc_vps_hrd.py hevc_x265_hrd_vui_64x64.hevc hevc_x265_vps_hrd_64x64.hevc 193
```

`hevc_x265_weighted_pred_64x64.hevc`, `hevc_x265_weighted_pred_400_64x64.hevc` (FFmpeg 9.1, x265 4.3+1; #935).
SHA-256: 4:2:0 `c1a19e5bf4ee5d71046df9154834286d0983bc01cd4891482edf4ee3a2cad218`, 4:0:0
`65fb436cbc5bb08b629906f272044de3f07a8aaa18ceaa4e5031ffb49fe205d5`. The expected tables in the test are
`scripts/hevc_pwt_from_trace.py` output (weights derived as in H.265 7.4.7.3).

```bash
for fmt in yuv420p:i420:weighted_pred gray:i400:weighted_pred_400; do IFS=: read pix csp name <<< "$fmt"
  ffmpeg -y -f lavfi -i "testsrc2=s=64x64:r=30:d=0.4,fade=t=in:st=0:d=0.2,fade=t=out:st=0.2:d=0.2" \
    -pix_fmt $pix -f rawvideo src.yuv
  x265 --input src.yuv --input-csp $csp --input-res 64x64 --fps 30 --output hevc_x265_${name}_64x64.hevc \
    --preset medium --weightp --weightb --ref 3 --bframes 3 --b-adapt 0 --no-info --frames 12
done
ffmpeg -i hevc_x265_weighted_pred_64x64.hevc -c copy -bsf:v trace_headers -f null - 2>&1 | \
  python3 scripts/hevc_pwt_from_trace.py
ffmpeg -i hevc_x265_weighted_pred_400_64x64.hevc -c copy -bsf:v trace_headers -f null - 2>&1 | \
  python3 scripts/hevc_pwt_from_trace.py --mono
```

`hevc_synthetic_scc_headers.hevc` (#933). SHA-256 `4fcbcf881f0b13053e592e53f0bf8237d05bb3015beef2266598278f7601bbf4`.
x265 4.3 has no SCC encoder, so the stream comes from the test's own bit writer; the test asserts the file equals
what the builder writes. Expected values are `ffmpeg -i hevc_synthetic_scc_headers.hevc -c copy -bsf:v trace_headers
-f null -` output.

```bash
BITVUE_WRITE_SCC_HEADERS=$PWD/test_data/hevc_synthetic_scc_headers.hevc \
  cargo test -p bitvue-hevc --test scc_slice_header_test synthetic_scc_stream_matches_ffmpeg
```

`hevc_synthetic_pps_multilayer.hevc` (#936). SHA-256 `f445525120d4736c7511a0131ecd28c0a0ceeeb6f8dd86a2c01cf4fc8b235b63`.
Written by the test's bit writer like `hevc_synthetic_scc_headers.hevc`; FFmpeg 9.1 `trace_headers` reads every
PPS through rbsp_trailing_bits() without an error and prints the values the test asserts.

```bash
BITVUE_WRITE_PPS_MULTILAYER=$PWD/test_data/hevc_synthetic_pps_multilayer.hevc \
  cargo test -p bitvue-hevc --test pps_multilayer_3d_extension_test synthetic_multilayer_pps_stream_matches_ffmpeg
ffmpeg -i test_data/hevc_synthetic_pps_multilayer.hevc -c copy -bsf:v trace_headers -f null -
```

`hevc_x265_skip_wpp_sao_64x64.hevc`, `hevc_x265_skip_corner_lossless_64x64.hevc` (FFmpeg 9.1, x265 4.3; #923). SHA-256:
`skip_wpp_sao` `bc6b06f2176605402d65b6d5c7f23f986d541156ed3a58d009a70bedbb992303`, `skip_corner_lossless`
`17e1331f8f0a64f1546581f0ed44e4772c0d56b1db908bc94b129282a6997722`.

```bash
ffmpeg -y -f lavfi -i "testsrc2=s=64x64:r=30:d=0.04,loop=loop=7:size=1" -pix_fmt yuv420p -f rawvideo static.yuv
x265 --input static.yuv --input-res 64x64 --fps 30 --output hevc_x265_skip_wpp_sao_64x64.hevc --preset medium \
  --ctu 16 --min-cu-size 8 --slices 2 --bframes 2 --b-adapt 0 --no-info --frames 8
ffmpeg -y -f lavfi -i "testsrc2=s=64x64:r=30:d=0.04,loop=loop=7:size=1,setpts=N/30/TB" \
  -f lavfi -i "color=c=red:s=6x6:r=30:d=0.27" \
  -filter_complex "[0][1]overlay=x=50+n:y=50+mod(n\,3):shortest=1,format=yuv420p" -frames:v 8 -f rawvideo corner.yuv
x265 --input corner.yuv --input-res 64x64 --fps 30 --output hevc_x265_skip_corner_lossless_64x64.hevc \
  --preset medium --ctu 16 --min-cu-size 8 --no-wpp --lossless --bframes 0 --no-info --frames 8
```

`hevc_x265_*` and `hevc_hm_*` CTU walk clips (FFmpeg 9.1, x265 4.4, HM 20.0 from https://vcgit.hhi.fraunhofer.de/jvet/HM
built with CMake and `-DHIGH_BITDEPTH=ON`, which the 16-bit clips need; #1137). The commands reproduce the files byte for byte.
The `.hm` fixtures are `python3 -I scripts/hevc_hm_trace_fixture.py trace <TAppDecoder> test_data/<clip>
[--pictures <list>]` with `TAppDecoder` built from a tree `scripts/hevc_hm_trace_fixture.py patch` edited; the
`--pictures` subset (decoding order) each fixture keeps is in its `# pictures` line (`hevc_test` 0, `sample_hevc` 52,
the picture whose CTU 4 had stopped the old walk). `tests/fixtures/hevc_cabac_tables.txt` is
`python3 -I scripts/hevc_cabac_table_fixture.py <HM>/source` (`cabac_table_tests` checks every entry against it).

```bash
# hevc_hm_422_10bit_pcm_64x32.hevc             sha256 8ed9e436af6007c2ac369f8b4fd70124c69a75406431db487ff5869993a8f0e7
# hevc_hm_444_16bit_extprec_64x32.hevc         sha256 eeb5cd56e1824163b9d9fb53eaca3aac918bb5297fd21fe69b05c2037787750e
# hevc_hm_444_16bit_tiles_wpp_512x64.hevc      sha256 9d1544510302e44db679b43c0323c2ce5848da3fd54270727f5b7812a0601628
# hevc_hm_444_lossless_rdpcm_64x64.hevc        sha256 5582d2e3d3404f12733f08ad93574ed8eca7f6994ed74d64f11ed92e44a63747
# hevc_hm_444_rext_64x64.hevc                  sha256 f0615d4b4bb417b560a4df58e37e40b2cb1627a183427a04798d56f8443063cc
# hevc_hm_444_rext_p_ctu64_64x64.hevc          sha256 f77b9e138cc8bfb79bf574c623a432df8cd9730eb27ca669d6ef3caa3ccea928
# hevc_hm_dep_slices_wpp_128x64.hevc           sha256 85d4bf4b5f3229e38d9f76038b7e5a120504849c675044257fc3b7e34bdb632a
# hevc_hm_tiles_pcm_512x128.hevc               sha256 d13664b1a6a9873a5b8cd9424fecf3f71dff0bed517b9c8a08eb94c2ff72b01b
# hevc_x265_12bit_qp1_48x32.hevc               sha256 7f0478ea269ab62f7a7648547e7e9045842278b3d92d4007b146d4d79b1dc0a0
# hevc_x265_400_64x64.hevc                     sha256 4bef72f2616bdf8081baa1d929cb4753cb5b233b98c0066f2b811d4f9121cde4
# hevc_x265_444_cu32_tu4_64x64.hevc            sha256 73a104eca35abfa0e0b291ba07df8885f8ab6d78ca7f6b4dc511cedca5cee591
# hevc_x265_amp_tskip_dqp_96x64.hevc           sha256 fd4e658bbf6209bd3be3daa538fa872d2005a0bc2cd194311ccff8e70df71595
# hevc_x265_main10_wpp_cu_lossless_64x64.hevc  sha256 4126b43e90cb0e867de0496224e1ade698e932480efaae414761918dd582d5a1
# x265
src() { # <WxH> <pix_fmt> <frames> <out> <extra filters>
  ffmpeg -v error -y -f lavfi -i "testsrc2=s=$1:r=30,scroll=horizontal=0.013:vertical=0.007$5" \
    -frames:v "$3" -pix_fmt "$2" -strict -1 "$4"
}
src 96x64 yuv420p 8 a.y4m ",noise=alls=10:allf=t+u:all_seed=1"
src 64x64 yuv420p10le 4 b.y4m ",noise=alls=16:allf=t+u:all_seed=2"
ffmpeg -v error -y -f lavfi -i "testsrc2=s=64x64:r=30,scroll=horizontal=0.05:vertical=0.03,noise=alls=10:allf=t+u:all_seed=7" \
  -frames:v 3 -pix_fmt yuv444p -strict -1 g.y4m
src 64x64 gray 4 e.y4m ",noise=alls=12:allf=t+u:all_seed=5"
ffmpeg -v error -y -f lavfi -i "testsrc2=s=48x32:r=30,noise=alls=40:allf=t+u:all_seed=6" -frames:v 3 \
  -pix_fmt yuv420p12le -f rawvideo f.yuv
X="x265 --log-level error --no-info --no-scenecut --frame-threads 1 --no-wpp --pools none --no-progress"
$X --input a.y4m --ctu 32 --min-cu-size 8 --amp --rect --tskip --tu-intra-depth 3 --tu-inter-depth 3 \
  --max-tu-size 32 --rdoq-level 2 --ref 3 --bframes 3 --b-adapt 0 --aq-mode 2 --qg-size 8 \
  --cbqpoffs -2 --crqpoffs 3 --keyint 8 --crf 28 --rd 6 --merange 32 --max-merge 5 \
  -o hevc_x265_amp_tskip_dqp_96x64.hevc
$X --input b.y4m --output-depth 10 --profile main10 --wpp --ctu 16 --min-cu-size 8 --cu-lossless --tskip \
  --bframes 1 --b-adapt 0 --keyint 4 --crf 20 --rd 6 -o hevc_x265_main10_wpp_cu_lossless_64x64.hevc
$X --input e.y4m --ctu 32 --bframes 0 --keyint 4 --crf 22 -o hevc_x265_400_64x64.hevc
$X --input f.yuv --input-res 48x32 --input-depth 12 --input-csp i420 --fps 30 --output-depth 12 --profile main12 --ctu 16 --bframes 0 --keyint 3 --qp 1 --no-signhide \
  -o hevc_x265_12bit_qp1_48x32.hevc
$X --input g.y4m --profile main444-8 --ctu 32 --min-cu-size 32 --max-tu-size 32 --tu-intra-depth 1 \
  --tu-inter-depth 4 --limit-tu 0 --bframes 1 --b-adapt 0 --keyint 3 --qp 26 --rd 6 -o hevc_x265_444_cu32_tu4_64x64.hevc
rm -f *.y4m *.yuv
# HM TAppEncoder
HM=<HM>; E=$HM/bin/umake/<compiler>/<arch>/release/TAppEncoder
raw() { # <WxH> <pix_fmt> <frames> <out> <extra filters>
  ffmpeg -v error -y -f lavfi -i "testsrc2=s=$1:r=30,scroll=horizontal=0.013:vertical=0.007$5" \
    -frames:v "$3" -pix_fmt "$2" -f rawvideo "$4"
}
enc() { # <cfg> <in> <WxH> <frames> <out> <options...>
  local cfg=$1 in=$2 wh=$3 n=$4 out=$5; shift 5
  "$E" -c "$HM/cfg/$cfg" --InputFile="$in" --SourceWidth="${wh%x*}" --SourceHeight="${wh#*x}" --FrameRate=30 \
    --FramesToBeEncoded="$n" --BitstreamFile="$out" --ReconFile= --Level=4.1 "$@" > /dev/null
}
R444="--InputChromaFormat=444 --ChromaFormatIDC=444 --Profile=main-RExt --CrossComponentPrediction=1 \
  --ImplicitResidualDPCM=1 --ExplicitResidualDPCM=1 --TransformSkip=1 --TransformSkipFast=0 \
  --TransformSkipLog2MaxSize=4 --SingleSignificanceMapContext=1 --GolombRiceParameterAdaptation=1 \
  --MaxCUChromaQpAdjustmentDepth=1 --TransquantBypassEnable=1"
raw 64x64 yuv444p 3 h444.yuv ",noise=alls=12:allf=t+u:all_seed=7"
raw 64x64 yuv444p 4 p444.yuv ",noise=alls=20:allf=t+u:all_seed=8"
raw 128x64 yuv420p 4 t420.yuv ",noise=alls=8:allf=t+u:all_seed=9"
raw 512x128 yuv420p 3 w420.yuv ""
raw 512x64 yuv444p16le 1 w16.yuv ""
# 4:2:2 10-bit, noise on the left half (coded as PCM), testsrc2 on the right
ffmpeg -v error -y -f lavfi -i "testsrc2=s=32x32:r=30,noise=alls=100:allf=t+u:all_seed=12" \
  -f lavfi -i "testsrc2=s=32x32:r=30,scroll=horizontal=0.013" -filter_complex "[0][1]hstack" -frames:v 2 \
  -pix_fmt yuv422p10le -f rawvideo c422.yuv
raw 64x32 yuv444p16le 2 x16.yuv ",noise=alls=20:allf=t+u:all_seed=11"
# 4:4:4 RExt tools, B (low delay) and P slices
enc encoder_lowdelay_main_rext.cfg h444.yuv 64x64 3 hevc_hm_444_rext_64x64.hevc $R444 --InputBitDepth=8 \
  --InternalBitDepth=8 --MaxCUSize=64 --MaxPartitionDepth=3 --QuadtreeTUMaxDepthInter=4 \
  --QuadtreeTUMaxDepthIntra=4 --QP=30 --MaxCuDQPDepth=1 --MaxDeltaQP=3 --AdaptiveQP=1
enc encoder_lowdelay_P_main.cfg p444.yuv 64x64 4 hevc_hm_444_rext_p_ctu64_64x64.hevc $R444 --InputBitDepth=8 \
  --InternalBitDepth=8 --MaxCUSize=64 --MaxPartitionDepth=3 --QuadtreeTUMaxDepthInter=4 \
  --QuadtreeTUMaxDepthIntra=4 --QP=24
# lossless 4:4:4: every coding unit transquant bypass, implicit / explicit RDPCM
enc encoder_lowdelay_P_main.cfg p444.yuv 64x64 3 hevc_hm_444_lossless_rdpcm_64x64.hevc $R444 --InputBitDepth=8 \
  --InternalBitDepth=8 --MaxCUSize=32 --MaxPartitionDepth=2 --CUTransquantBypassFlagForce=1 --QP=22
# 4:2:0 random access: tiles 2x2, PCM, AMP, cu_qp_delta
# (a tile is at least 256 luma samples wide and 64 high)
enc encoder_randomaccess_main.cfg w420.yuv 512x128 3 hevc_hm_tiles_pcm_512x128.hevc --MaxCUSize=64 \
  --MaxPartitionDepth=3 --TileUniformSpacing=1 --NumTileColumnsMinus1=1 \
  --NumTileRowsMinus1=1 --PCMEnabledFlag=1 --PCMLog2MinSize=3 --PCMLog2MaxSize=4 --PCMInputBitDepthFlag=0 --AMP=1 \
  --MaxCuDQPDepth=2 --AdaptiveQP=1 --QP=37 --TransquantBypassEnable=1 --IntraPeriod=-1
# 4:2:0 low delay: slices of 10 CTUs in dependent slice segments of 3, with wavefronts
enc encoder_lowdelay_main.cfg t420.yuv 128x64 4 hevc_hm_dep_slices_wpp_128x64.hevc --MaxCUSize=16 \
  --MaxPartitionDepth=1 --QuadtreeTULog2MaxSize=4 --SliceMode=1 --SliceArgument=10 --SliceSegmentMode=1 --SliceSegmentArgument=3 \
  --WaveFrontSynchro=1 --QP=30
# 4:2:2 10-bit: PCM, transform skip, chroma QP adjustment
enc encoder_lowdelay_main_rext.cfg c422.yuv 64x32 2 hevc_hm_422_10bit_pcm_64x32.hevc --InputChromaFormat=422 \
  --ChromaFormatIDC=422 --Profile=main-RExt --InputBitDepth=10 --InternalBitDepth=10 --MaxCUSize=32 \
  --MaxPartitionDepth=2 --PCMEnabledFlag=1 --PCMLog2MinSize=3 --PCMLog2MaxSize=5 --TransformSkip=1 \
  --TransformSkipFast=0 --MaxCUChromaQpAdjustmentDepth=0 --QP=-4
# 4:4:4 16-bit intra: extended precision, CABAC bypass alignment; and tiles with wavefronts
enc encoder_intra_main_rext.cfg x16.yuv 64x32 2 hevc_hm_444_16bit_extprec_64x32.hevc --InputChromaFormat=444 \
  --ChromaFormatIDC=444 --Profile=high_throughput_444_16_intra --InputBitDepth=16 --InternalBitDepth=16 \
  --ExtendedPrecision=1 --AlignCABACBeforeBypass=1 --GolombRiceParameterAdaptation=1 --MaxCUSize=16 \
  --MaxPartitionDepth=1 --QuadtreeTULog2MaxSize=4 --QP=-40 --CostMode=lossless
enc encoder_intra_main_rext.cfg w16.yuv 512x64 1 hevc_hm_444_16bit_tiles_wpp_512x64.hevc --InputChromaFormat=444 \
  --ChromaFormatIDC=444 --Profile=high_throughput_444_16_intra --InputBitDepth=16 --InternalBitDepth=16 \
  --AlignCABACBeforeBypass=1 --MaxCUSize=64 --MaxPartitionDepth=3 --TileUniformSpacing=1 --NumTileColumnsMinus1=1 \
  --WaveFrontSynchro=1 --QP=40
rm -f *.yuv
```

`av1_aomenc_{33x1,1x17,1x1}_{420,422,444}.ivf` (FFmpeg 9.1, aomenc 3.15.3; #842). dav1d 1.5.5 writes `C420jpeg`, `C422`,
`C444` for them; FNV-1a 64 of `dav1d -i <clip> -o out.yuv` in `odd_dimensions_test.rs`:

```bash
enc() { # <WxH> <pix_fmt> <profile> <suffix>
  ffmpeg -y -f lavfi -i "testsrc2=s=64x32:r=30:d=0.1,scale=${1/x/:}" -pix_fmt "$2" -strict -1 -f yuv4mpegpipe src.y4m
  aomenc -q --cpu-used=8 --profile=$3 --bit-depth=8 --limit=1 --lag-in-frames=0 \
    --end-usage=q --cq-level=30 --ivf -o "av1_aomenc_$1_$4.ivf" src.y4m
}
for s in 33x1 1x17 1x1; do enc $s yuv420p 0 420; enc $s yuv422p 2 422; enc $s yuv444p 1 444; done
```

`avc_x264_*.h264` (FFmpeg 9.1, libx264 0.165; #844; the 8-bit luma digests in `ffmpeg_test.rs` are of
`ffmpeg -i <clip> -f rawvideo -pix_fmt <yuv422p|yuv444p>`):

```bash
enc() { # <WxH> <pix_fmt> <output>
  ffmpeg -y -f lavfi -i "testsrc2=s=64x32:r=30:d=0.1,scale=${1/x/:}" -pix_fmt "$2" -c:v libx264 -f h264 "$3"
}
enc 34x18 yuv422p avc_x264_34x18_422.h264; enc 33x17 yuv444p avc_x264_33x17_444.h264
enc 34x18 yuv420p10le avc_x264_34x18_420_10bit.h264
```

`avc_x264_mmco5_poc0_64x32.h264`, `avc_x264_mmco5_poc2_64x32.h264` (FFmpeg 9.1, libx264 0.165; #860). SHA-256: `poc0`
`374879996b1d112f6e7ade9ae90a2f6fbfbcd1fb1a3b14c9981eb12d3e26d9c2`, `poc2`
`7d37b66240e1a6f94aa2ba71c5fdb0114f471d40f31a2f247733aba73904b064`. The script reads bit positions from
`ffmpeg -bsf:v trace_headers`. FFmpeg's `-debug pict` slice POCs agree with H.264 8.2.1 except on the mmco 5 pictures
(it prints the counts they are decoded with, not the 0 they keep) and, for POC type 0, after them: FFmpeg does not
apply the 8.2.1.1 reset of prevPicOrderCntMsb / prevPicOrderCntLsb; the tests use the spec values.

```bash
x264enc() { # <duration> <x264 params> <output>
  ffmpeg -y -f lavfi -i "testsrc2=s=64x32:r=30:d=$1" -pix_fmt yuv420p -c:v libx264 \
    -x264-params "${2}:cabac=0:slices=2:keyint=100:scenecut=0" -f h264 "$3"
}
x264enc 1 bframes=2:b-pyramid=none src_t0.h264
python3 scripts/avc_insert_mmco5.py src_t0.h264 avc_x264_mmco5_poc0_64x32.h264 10
x264enc 0.5 bframes=0 src_t2.h264
python3 scripts/avc_insert_mmco5.py src_t2.h264 avc_x264_mmco5_poc2_64x32.h264 3 9
```

`avc_x264_slices4_mbaff_64x128.h264` (FFmpeg 9.1, libx264 0.165; #931). SHA-256
`7f5f9f32b6000bccebc497888bf3808e3ca6a8ab538667f893574c90468457fa`. Expected frame POCs are FFmpeg
`-debug pict -threads 1` slice "poc:" values (top/bottom, less FFmpeg's 65536 offset), the smaller of the two.

```bash
ffmpeg -y -f lavfi -i "testsrc2=s=64x128:r=30:d=0.4" -pix_fmt yuv420p -c:v libx264 \
  -x264-params "slices=4:bframes=3:b-pyramid=normal:keyint=100:scenecut=0:interlaced=1:tff=1" \
  -f h264 avc_x264_slices4_mbaff_64x128.h264
```

`avc_x264_baseline_slices4_64x64.h264`, `avc_x264_baseline_aso_64x64.h264` (FFmpeg 9.1, x264 0.165; #937). SHA-256:
ordered `ed818c3625b97fea3316467bb594090154f6beb5c073d3d68eff57b1bcf12d59`, reordered
`51107b0a939dbc98615f718076e8f2068fed9e0c3c48ae5966cfb5ee338fdc8c`. FFmpeg's decoder deblocks a slice as it decodes
it, so slices out of order only decode to the same pictures without the deblocking filter; FFmpeg does not decode a
picture whose first_mb_in_slice 0 slice is not first (both its parser and decoder start a picture there), so the MP4
check uses orders that keep it first. Frame POCs are 0 2 4 6 0 2 4 6 (FFmpeg `-debug pict`).

```bash
ffmpeg -y -f lavfi -i "testsrc2=s=64x64:r=30:d=0.27" -pix_fmt yuv420p -f yuv4mpegpipe src.y4m
x264 --profile baseline --slices 4 --keyint 4 --no-scenecut --no-deblock --frames 8 --quiet \
  -o avc_x264_baseline_slices4_64x64.h264 src.y4m
python3 scripts/avc_reorder_slices.py avc_x264_baseline_slices4_64x64.h264 avc_x264_baseline_aso_64x64.h264 \
  0123 0321 1230 3210 0312 2013 0132 3012
# FFmpeg check: the ordered clip in an MP4, slices reordered inside each sample, same frame MD5s
ffmpeg -y -i avc_x264_baseline_slices4_64x64.h264 -c copy ordered.mp4
python3 scripts/avc_reorder_slices.py ordered.mp4 aso.mp4 0123 0321 0213 0132 0312 0231 0132 0321
ffmpeg -i ordered.mp4 -f framemd5 a.md5; ffmpeg -i aso.mp4 -f framemd5 b.md5; diff a.md5 b.md5
```

`avc_x264_cavlc_*.h264` (FFmpeg 9.1, x264 0.165 `b35605a`; #1105). The commands reproduce the files byte for byte.
The `.jm` fixtures are `python3 scripts/avc_jm_trace_fixture.py <ldecod> test_data/<clip>.h264` with JM 19.1
(vcgit.hhi.fraunhofer.de/jvet/JM, built with CMake `-DENABLE_TRACING=ON` and the coefficient trace patch at the top of
the script; not in the repository); the `.mb` fixtures are
`python3 scripts/avc_mb_fixture.py test_data/<clip>.h264`.

```bash
# avc_x264_cavlc_400_48x32.h264               sha256 fe4e4bac728d1201dea685f68abef1df9e9add0900d684b8a983311d7366ed6e
# avc_x264_cavlc_422_48x32.h264               sha256 29ddb4a5ab2dfe18ebb5317d03e80b984f1f10fc696b220074353cbf94ea319e
# avc_x264_cavlc_444_48x32.h264               sha256 ba08efd7d74c7021378a78d07a6cb145b48bcf7b8a5f4109768f6847c80c97bf
# avc_x264_cavlc_8x8dct_96x64.h264            sha256 c20037fd2d6f512afc1d0cd5269fb59eb3fba55da7a5091c4665e58824ebde22
# avc_x264_cavlc_intra_64x48.h264             sha256 ba4ff146d45e61e730037efdcf0f5037414323bb61457f1332f7eba911a63591
# avc_x264_cavlc_lossless_10bit_48x32.h264    sha256 f2b2802bed07cbca0f047d162c13d48329d56881c0fe94c7c156c79d2a9970b6
# avc_x264_cavlc_pb_refs3_96x64.h264          sha256 b355178a8278ed478dca0b0e03e6e5d0c2007d30fdeb6e7447ae44ee87566be1
# avc_x264_cavlc_qp1_10bit_48x32.h264         sha256 bc1ca45cfabaf7f73ac44a3bcfadbcf6a70f44959f4079690f7bae12ade01692
# avc_x264_cavlc_qp1_48x32.h264               sha256 a68b7ca6f10e06b8ee1eda61aa1600ac4660192d646493b7a2725b603dcb15ab
# avc_x264_cavlc_slices3_cip_qp44_96x64.h264  sha256 8801c1020b3a32eddeef4d0267043a04c4ed3f3a7b57843b40a2b27d2fd5fad8
src() { # <WxH> <pix_fmt> <frames> <out>
  ffmpeg -v error -y -f lavfi -i "testsrc2=s=$1:r=30,scroll=horizontal=0.013:vertical=0.007" \
    -frames:v "$3" -pix_fmt "$2" -strict -1 "$4"
}
src 64x48 yuv420p 3 a.y4m; src 96x64 yuv420p 12 b.y4m; src 48x32 yuv420p 4 c.y4m
src 48x32 yuv420p10le 3 d.y4m; src 48x32 yuv422p 6 e.y4m; src 48x32 yuv444p 6 f.y4m; src 48x32 gray 6 g.y4m
X="x264 --quiet --no-cabac --no-scenecut"
$X --keyint 1 --qp 30 --no-8x8dct -o avc_x264_cavlc_intra_64x48.h264 a.y4m
$X --bframes 2 --b-adapt 0 --b-pyramid none --ref 3 --weightp 2 --no-8x8dct --partitions all \
  --direct spatial --keyint 12 --crf 24 -o avc_x264_cavlc_pb_refs3_96x64.h264 b.y4m
$X --profile high --8x8dct --bframes 2 --b-adapt 0 --b-pyramid normal --ref 2 --partitions all \
  --direct temporal --keyint 12 --crf 22 -o avc_x264_cavlc_8x8dct_96x64.h264 b.y4m
$X --slices 3 --constrained-intra --qp 44 --bframes 1 --b-adapt 0 --keyint 12 \
  -o avc_x264_cavlc_slices3_cip_qp44_96x64.h264 b.y4m
$X --profile high --8x8dct --bframes 1 --b-adapt 0 --qp 1 --keyint 4 -o avc_x264_cavlc_qp1_48x32.h264 c.y4m
$X --output-depth 10 --8x8dct --bframes 0 --qp 1 --keyint 2 -o avc_x264_cavlc_qp1_10bit_48x32.h264 d.y4m
$X --output-depth 10 --bframes 0 --qp 0 --keyint 2 -o avc_x264_cavlc_lossless_10bit_48x32.h264 d.y4m
$X --output-csp i422 --8x8dct --bframes 1 --b-adapt 0 --crf 20 --keyint 6 -o avc_x264_cavlc_422_48x32.h264 e.y4m
$X --output-csp i444 --8x8dct --bframes 1 --b-adapt 0 --crf 20 --keyint 6 -o avc_x264_cavlc_444_48x32.h264 f.y4m
$X --output-csp i400 --8x8dct --bframes 1 --b-adapt 0 --crf 18 --keyint 6 -o avc_x264_cavlc_400_48x32.h264 g.y4m
```

The 7 `avc_x264_cavlc_*_noise_*`, `*_gray_*` and `*_desat_*` clips decode CAVLC table entries the clips above do not
(4:2:2 chroma DC coeff_token / total_zeros, coded_block_pattern codeNums, coeff_token at high TotalCoeff): `jm_oracle_tests`
pins the entries no clip decodes, and `cavlc_table_tests` checks every entry against
`tests/fixtures/avc_cavlc_tables.txt` (`python3 -I scripts/avc_cavlc_table_fixture.py <JM>/source/app/ldecod`). x264 with
no psychovisual tuning, no dead zone and no trellis, so small levels are kept; `noise` adds texture, `hue=s=0` leaves no
chroma residual. Same tool versions; the commands reproduce the files byte for byte.

```bash
# avc_x264_cavlc_400_noise_intra_qp32_96x64.h264   sha256 a9c47aba8d5aba8ab6df972b75e5b57400d51e963d68354d07d07a61fd9f92fe
# avc_x264_cavlc_400_noise_p_qp24_96x64.h264       sha256 115b5e9f20c96dcf319e7a85750516de6d12b04684773eef826bc4a4837fa467
# avc_x264_cavlc_422_noise_qp26_64x48.h264         sha256 3284bf45320bc290afad25dbe57c9913aa24444698f7dd9d90af579cddbd71bd
# avc_x264_cavlc_422_noise_qp36_64x48.h264         sha256 350b724c45e25c4e9d963ed8eed3198c3c0710409f2fbbac833ef709fcdd6a04
# avc_x264_cavlc_desat_intra_qp44_96x64.h264       sha256 2166725c68404961b95c054d7d3d1d577ecdcea314bea5aa1f457b9900968334
# avc_x264_cavlc_gray_intra_qp36_96x64.h264        sha256 67c5743038c153748fe70e9c19009c7b83760ac80ed5d073f1e744e945ba9e82
# avc_x264_cavlc_gray_pb_qp44_96x64.h264           sha256 db0e9d2bb26445222193c07a4c2b3c1e797b7007ae870989e9a07bddb812b295
src() { # <WxH> <pix_fmt> <extra filters> <out>
  ffmpeg -v error -y -f lavfi -i "testsrc2=s=$1:r=30,scroll=horizontal=0.013:vertical=0.007$3" \
    -frames:v 4 -pix_fmt "$2" -strict -1 "$4"
}
src 64x48 yuv422p ",noise=alls=12:allf=t+u" n422.y4m; src 96x64 gray ",noise=alls=3:allf=t+u" m400.y4m
src 96x64 yuv420p ",hue=s=0" s0.y4m; src 96x64 yuv420p ",hue=s=0.25" s025.y4m
X="x264 --quiet --no-cabac --no-scenecut --no-psy --deadzone-inter 0 --deadzone-intra 0 --trellis 0"
for q in 26 36; do
  $X --output-csp i422 --8x8dct --bframes 1 --b-adapt 0 --keyint 2 --qp $q -o avc_x264_cavlc_422_noise_qp${q}_64x48.h264 n422.y4m
done
$X --output-csp i400 --keyint 1 --qp 32 --no-8x8dct --analyse i4x4 -o avc_x264_cavlc_400_noise_intra_qp32_96x64.h264 m400.y4m
$X --output-csp i400 --bframes 0 --keyint 4 --qp 24 --no-8x8dct -o avc_x264_cavlc_400_noise_p_qp24_96x64.h264 m400.y4m
$X --keyint 1 --qp 36 --no-8x8dct --analyse i4x4 -o avc_x264_cavlc_gray_intra_qp36_96x64.h264 s0.y4m
$X --keyint 4 --bframes 1 --b-adapt 0 --qp 44 --no-8x8dct -o avc_x264_cavlc_gray_pb_qp44_96x64.h264 s0.y4m
$X --keyint 1 --qp 44 --no-8x8dct --analyse i4x4 -o avc_x264_cavlc_desat_intra_qp44_96x64.h264 s025.y4m
```

`avc_x264_cabac_*.h264` and `avc_jm_cabac_*.h264` (FFmpeg 9.1, x264 0.165 `b35605a`, JM 19.1 `lencod` from the same
JM tree as `ldecod`, built with CMake; #1022). The commands reproduce the files byte for byte. The `.jm` fixtures need
`ldecod` with the second trace patch at the top of `scripts/avc_jm_trace_fixture.py` (arithmetic decoder state per
macroblock, coded_block_flag and coefficients per residual block); `tests/fixtures/avc_cabac_tables.txt` is
`python3 -I scripts/avc_cabac_table_fixture.py <JM>/source` (`cabac_table_tests` checks every entry against it). For
the field clips, FFmpeg prints a frame of two fields: `scripts/avc_mb_fixture.py` takes each field's macroblock rows
from it.

```bash
# avc_x264_cabac_400_48x32.h264                sha256 99103120d3033be5463d8255153501f00b8861f7f45b0a21e467dab3ee89714f
# avc_x264_cabac_422_48x32.h264                sha256 3add571f2e237669fc4cb03d4c0cca901fa72ae9f320df4b9565187b03392a80
# avc_x264_cabac_444_48x32.h264                sha256 10a0146fe4357740c028c30388a72509fcb2b492f9d8267c26b4658743fbc0fc
# avc_x264_cabac_8x8dct_96x64.h264             sha256 2841e3bd3a7d041664a35b535c8996da4a33f10754bc120423b787031caaab47
# avc_x264_cabac_intra_64x48.h264              sha256 1795726bd837cdc85477ffc3173f6557dcc7c359c7af3ed197a22acc2e127ea9
# avc_x264_cabac_lossless_10bit_48x32.h264     sha256 1d0a842b9bafa0c7f356b04c1e33a8ddd988274cc1ac93fc1c405fa18760d612
# avc_x264_cabac_mvjump_48x32.h264             sha256 c0c9d84ccefdd347de5ecc6e1bcd53ed1c63504661e06e3cc457920a2f88779c
# avc_x264_cabac_pb_refs3_96x64.h264           sha256 69fa45f38862e5fa4abf13b4b8a11d8f8061516126e5fbf9c8cb4925eb1ecd2e
# avc_x264_cabac_qp1_10bit_48x32.h264          sha256 ec68392c81ad1fd5b3ad850aa5e55afb462cebf6e1b3b43615cfc983df7c4f77
# avc_x264_cabac_qp1_48x32.h264                sha256 1d7965f78ccc71b71144fabee6a2210510667ae9bc455dde12de9e06edf4e651
# avc_x264_cabac_slices3_cip_qp44_96x64.h264   sha256 2ad1cd49cbcf15cc81bd42968e2d7e30add77f9fc67580e99b1357a8a866ecbd
# avc_jm_cabac_444_8x8_qp6_48x32.h264          sha256 681e86a2c3d517a217f5540e988e73bf14b3c6331b460810ed616a705e6e9833
# avc_jm_cabac_444_field_qp10_48x32.h264       sha256 35f4dbd6b095cfa965f627275682b729cb4d980fde18f835977e920040a40825
# avc_jm_cabac_i16_444_field_qp18_48x32.h264   sha256 092c3f75ba9d08d4815e9487c0c8e58fa98c6152ec3b4ae626472cdfccb21528
# avc_jm_cabac_i16_444_qp18_48x32.h264         sha256 30d91cd47fa03aa71da59b7e7c040ee2b4ad7985080d529421057bb9b0dcd4cb
# avc_jm_cabac_idc1_field_48x32.h264           sha256 5f1ebcc4e115f4d4ff1c940f29f9a6cf3d14f14d9eb17bbfef0998326cf284b4
# avc_jm_cabac_idc2_ipcm_48x32.h264            sha256 d152a10856536d5bec64df9bf0ed2b612a9c31048914406078db0018669e221c
L=<JM>/bin/umake/<compiler>/<arch>/release/lencod; CFG=<JM>/cfg/encoder_main.cfg
src() { ffmpeg -v error -y -f lavfi -i "testsrc2=s=$1:r=30,scroll=horizontal=0.013:vertical=0.007$5" -frames:v "$3" -pix_fmt "$2" -strict -1 "$4"; }
raw() { ffmpeg -v error -y -f lavfi -i "testsrc2=s=48x32:r=30,scroll=horizontal=0.013:vertical=$4" -frames:v "$2" -pix_fmt "$1" -f rawvideo "$3"; }
# x264
src 64x48 yuv420p 3 a.y4m; src 96x64 yuv420p 12 b.y4m; src 48x32 yuv420p 4 c.y4m
src 48x32 yuv420p10le 3 d.y4m; src 48x32 yuv422p 6 e.y4m; src 48x32 yuv444p 6 f.y4m; src 48x32 gray 6 g.y4m
X="x264 --quiet --no-scenecut"
$X --keyint 1 --qp 30 --no-8x8dct -o avc_x264_cabac_intra_64x48.h264 a.y4m
$X --bframes 2 --b-adapt 0 --b-pyramid none --ref 3 --weightp 2 --no-8x8dct --partitions all --direct spatial --keyint 12 --crf 24 -o avc_x264_cabac_pb_refs3_96x64.h264 b.y4m
$X --profile high --8x8dct --bframes 2 --b-adapt 0 --b-pyramid normal --ref 2 --partitions all --direct temporal --keyint 12 --crf 22 -o avc_x264_cabac_8x8dct_96x64.h264 b.y4m
$X --slices 3 --constrained-intra --qp 44 --bframes 1 --b-adapt 0 --keyint 12 -o avc_x264_cabac_slices3_cip_qp44_96x64.h264 b.y4m
$X --profile high --8x8dct --bframes 1 --b-adapt 0 --qp 1 --keyint 4 -o avc_x264_cabac_qp1_48x32.h264 c.y4m
$X --output-depth 10 --8x8dct --bframes 0 --qp 1 --keyint 2 -o avc_x264_cabac_qp1_10bit_48x32.h264 d.y4m
$X --output-depth 10 --bframes 0 --qp 0 --keyint 2 -o avc_x264_cabac_lossless_10bit_48x32.h264 d.y4m
$X --output-csp i422 --8x8dct --bframes 1 --b-adapt 0 --crf 20 --keyint 6 -o avc_x264_cabac_422_48x32.h264 e.y4m
$X --output-csp i444 --8x8dct --bframes 1 --b-adapt 0 --crf 20 --keyint 6 -o avc_x264_cabac_444_48x32.h264 f.y4m
$X --output-csp i400 --8x8dct --bframes 1 --b-adapt 0 --crf 18 --keyint 6 -o avc_x264_cabac_400_48x32.h264 g.y4m
ffmpeg -v error -y -f lavfi -i "testsrc2=s=64x128:r=30" -vf "crop=48:32:mod(n*5\,16):mod(n*23\,96)" -frames:v 4 -pix_fmt yuv420p -f rawvideo jump.yuv
$X --input-res 48x32 --input-csp i420 --fps 30 --bframes 0 --ref 1 --merange 64 --me esa --qp 30 -o avc_x264_cabac_mvjump_48x32.h264 jump.yuv
# JM lencod: cabac_init_idc 1 / 2 (ContextInitMethod 0), field pictures, I_PCM, 4:4:4 Intra16x16 and 8x8
raw yuv420p 6 s420.yuv 0.007
ffmpeg -v error -y -f lavfi -i "testsrc2=s=48x32:r=30,noise=alls=100:allf=t+u:all_seed=7" -frames:v 3 -pix_fmt yuv420p -f rawvideo noise.yuv
raw yuv444p 4 n444.yuv "0.007,noise=alls=24:allf=t:all_seed=3"
raw yuv444p 3 i444.yuv "0.007,noise=alls=40:allf=t:all_seed=5"
raw yuv444p 3 t444.yuv "0.11,noise=alls=24:allf=t:all_seed=3"
J="$L -d $CFG -p SourceWidth=48 -p SourceHeight=32 -p ReconFile=rec.yuv -p SymbolMode=1 -p IntraPeriod=0"
H="-p YUVFormat=3 -p ProfileIDC=244"
$J -p InputFile=s420.yuv -p FramesToBeEncoded=6 -p ContextInitMethod=0 -p FixedModelNumber=1 -p PicInterlace=1 -p NumberBFrames=1 -p ProfileIDC=100 -p Transform8x8Mode=2 -p QPISlice=22 -p QPPSlice=24 -p QPBSlice=26 -p OutputFile=avc_jm_cabac_idc1_field_48x32.h264 > /dev/null
$J -p InputFile=noise.yuv -p FramesToBeEncoded=3 -p ContextInitMethod=0 -p FixedModelNumber=2 -p NumberBFrames=1 -p WeightedBiprediction=1 -p EnableIPCM=1 -p QPISlice=0 -p QPPSlice=0 -p QPBSlice=0 -p OutputFile=avc_jm_cabac_idc2_ipcm_48x32.h264 > /dev/null
$J $H -p InputFile=n444.yuv -p FramesToBeEncoded=3 -p NumberBFrames=1 -p PicInterlace=1 -p Transform8x8Mode=1 -p QPISlice=10 -p QPPSlice=12 -p QPBSlice=14 -p OutputFile=avc_jm_cabac_444_field_qp10_48x32.h264 > /dev/null
for f in 0: 1:_field; do
  $J $H -p InputFile=i444.yuv -p FramesToBeEncoded=3 -p NumberBFrames=1 -p PicInterlace=${f%%:*} -p Transform8x8Mode=0 -p DisableIntra4x4=1 -p RandomIntraMBRefresh=2 -p QPISlice=18 -p QPPSlice=18 -p QPBSlice=18 -p OutputFile=avc_jm_cabac_i16_444${f#*:}_qp18_48x32.h264 > /dev/null
done
$J $H -p InputFile=t444.yuv -p FramesToBeEncoded=2 -p NumberBFrames=0 -p Transform8x8Mode=2 -p QPISlice=6 -p QPPSlice=6 -p OutputFile=avc_jm_cabac_444_8x8_qp6_48x32.h264 > /dev/null
rm -f *.y4m *.yuv stats.dat log.dat data.txt leakybucketparam.cfg trace_enc.txt
```

`vp9_libvpx_*.ivf` (FFmpeg 9.1, libvpx 1.17.0). Expected header fields in `header_oracle_test.rs` are
`ffmpeg -i <clip> -c copy -bsf:v trace_headers -f null -` output.

```bash
# vp9_libvpx_4160x16_tiles.ivf  sha256 e256f6106530d689489e73db1b3ea534612dd1c154b44875bc1da6f35471d536
ffmpeg -f lavfi -i "testsrc2=size=4160x16:rate=30" -frames:v 2 -pix_fmt yuv420p -c:v libvpx-vp9 -b:v 200k \
  -tile-columns 6 -threads 1 -lag-in-frames 0 -cpu-used 8 -deadline good -f ivf vp9_libvpx_4160x16_tiles.ivf

# vp9_libvpx_576x32_resize.ivf  sha256 3dcf686e9a1fd17861e7d51ac0a79cba9132569dca9bbd19bbc8a14a18e7950a
cc -O2 -o vp9_resize_enc ../scripts/vp9_resize_enc.c $(pkg-config --cflags --libs vpx)
ffmpeg -f lavfi -i "testsrc2=size=576x32:rate=30" -frames:v 3 -pix_fmt yuv420p a.yuv
ffmpeg -f lavfi -i "testsrc2=size=288x16:rate=30" -frames:v 3 -pix_fmt yuv420p b.yuv
./vp9_resize_enc 576 32 a.yuv 3 288 16 b.yuv 3 vp9_libvpx_576x32_resize.ivf 1   # last arg: VP9E_SET_TILE_COLUMNS
```

`jpegxs_svt_*.jxs` (FFmpeg 9.1, SVT-JPEG-XS built from github.com/OpenVisualCloud/SVT-JPEG-XS `ee54e70`,
`cmake -S . -B build -DCMAKE_BUILD_TYPE=Release && cmake --build build`). Expected values in `codestream_test.rs`
are `SvtJpegxsDecApp -i <clip> -o /dev/null -v 3` and `ffprobe -show_entries stream=width,height:packet=pos,size`.

```bash
# jpegxs_svt_64x32_422_10bit.jxs  sha256 d857e48eb9bca86eef5be67645869b1c973f5627b41999f2118586439c6a4768
ffmpeg -f lavfi -i "testsrc2=size=64x32:rate=30" -frames:v 2 -pix_fmt yuv422p10le -f rawvideo a.yuv
SvtJpegxsEncApp -i a.yuv -w 64 -h 32 --colour-format yuv422 --input-depth 10 --bpp 3 -n 2 \
  -b jpegxs_svt_64x32_422_10bit.jxs

# jpegxs_svt_70x38_rgb_rct.jxs  sha256 375c471bce0d4aa34e9ff9fceaaf858101ac302520f8c3081548b801d8d5ab02
# FFmpeg gbrp planes are G, B, R; --colour-format rgb wants R, G, B.
ffmpeg -f lavfi -i "testsrc2=size=70x38:rate=30" -frames:v 1 -pix_fmt gbrp -f rawvideo g.rgb
python3 -c "d=open('g.rgb','rb').read(); n=70*38; open('c.rgb','wb').write(d[2*n:]+d[:2*n])"
SvtJpegxsEncApp -i c.rgb -w 70 -h 38 --colour-format rgb --input-depth 8 --bpp 4 -n 1 --color-transform 1 \
  --decomp_v 1 --decomp_h 3 --slice-height 8 -b jpegxs_svt_70x38_rgb_rct.jxs

# jpegxs_svt_64x32_nlt_quadratic.jxs  sha256 b9f21463abb4e53f617c2aabdbf1b0f34364c904bd6e38637d2bbf49fd9132b8
# jpegxs_svt_64x32_nlt_extended.jxs   sha256 726c29902e5f3f32856b69c876be55ec5dd3fc42cdca4da19bfe4d05363a5d84
# The NLT segment goes where the SLH was (offset 110); Lcod is bytes 12..16.
python3 - <<'PY'
import struct
src = open("jpegxs_svt_64x32_422_10bit.jxs", "rb").read()[:768]
for name, seg in [("quadratic", bytes([0xFF, 0x16, 0, 5, 1, 0x80, 0x05])),
                  ("extended", bytes([0xFF, 0x16, 0, 12, 2]) + struct.pack(">IIB", 256, 0x1234, 3))]:
    d = bytearray(src[:110] + seg + src[110:])
    struct.pack_into(">I", d, 12, len(d))
    open(f"jpegxs_svt_64x32_nlt_{name}.jxs", "wb").write(d)
PY
SvtJpegxsDecApp -i jpegxs_svt_64x32_nlt_quadratic.jxs -o q.yuv   # md5 0829f71740aab1ab98b33eae21dee122
SvtJpegxsDecApp -i jpegxs_svt_64x32_nlt_extended.jxs -o e.yuv    # md5 0542ef9b819fee472d4e0ecafc1408dc
# the source's first codestream decodes to md5 00f5df7c8c6aa24728b82c8294d81903

# jpegxs_svt_64x24_420.jxs            sha256 36430752771c39d16bb7ead1a563b0c0e40dedc3f451b9198e68f6064a45b3b1
ffmpeg -f lavfi -i "testsrc2=s=64x24:r=25" -frames:v 1 -pix_fmt yuv420p c.yuv
SvtJpegxsEncApp -i c.yuv -w 64 -h 24 --colour-format yuv420 --input-depth 8 --bpp 3 -n 1 --slice-height 8 \
  --decomp_h 3 -b jpegxs_svt_64x24_420.jxs
# jpegxs_svt_40x18_444_lossless.jxs  sha256 7bcbe02f4b18b460f38dde7b0d9b08efaf54fb4368180f7bfb97064de8fbe487
ffmpeg -f lavfi -i "testsrc2=s=40x18:r=25" -frames:v 1 -pix_fmt yuv444p b.yuv
SvtJpegxsEncApp -i b.yuv -w 40 -h 18 --colour-format yuv444 --input-depth 8 --lossless 1 -n 1 --slice-height 4 \
  --decomp_v 1 --decomp_h 2 -b jpegxs_svt_40x18_444_lossless.jxs
```

`vvc_vvenc_*.266` (FFmpeg 9.1, vvenc 1.14; #968). No vvenc mode emits OPI, DCI, VPS, GDR, PH, EOS or
EOB NAL units: `nal.rs` covers all 32 types with hand-built headers checked against FFmpeg's names.

```bash
# vvc_vvenc_64x64_cra_rasl.266  sha256 fbded95ace1813df00403486a702d893fb74ae45d19a72f631678ad4d06985d7
# vvc_vvenc_64x64_lowdelay.266  sha256 a5ef9408373b2459a51ec694360e5aca0023eab8d6d084aa40f31a555e1dbb88
ffmpeg -f lavfi -i "testsrc2=s=64x64:r=30:d=2.2" -pix_fmt yuv420p -f rawvideo src.yuv
vvencapp -i src.yuv -s 64x64 -r 30 -f 34 --preset faster -q 37 -ip 16 -rt cra -aud 1 -dph 1 \
  -o vvc_vvenc_64x64_cra_rasl.266
vvencFFapp -i src.yuv --SourceWidth 64 --SourceHeight 64 -fr 30 -f 10 --preset faster --QP 37 --GOPSize 8 \
  --PicReordering 0 --IntraPeriod 0 --POC0IDR 1 -dr none -b vvc_vvenc_64x64_lowdelay.266

# vvc_vvenc_64x64_mono8_ctu32_lmcs.266         sha256 bc1e5f60f3beaa316271dc169a91bccfdc1bd9a998deb15e61346277a296b3d6
# vvc_vvenc_128x64_tiles_wpp.266               sha256 e5a0575ca27865ff08f3217a99b838295e0308f372a24547ade807f716092033
# vvc_vvenc_70x38_confwin_hrd_vui_ctu128.266   sha256 091fc0dd783b45c05dfe7f6eca4a19f940964c37c6b42919466a7ed13b0cba49
ffmpeg -f lavfi -i "testsrc2=s=64x64:r=30:d=0.2" -pix_fmt gray -f rawvideo src400.yuv
vvencFFapp -fr 30 -f 4 --preset faster --QP 37 -i src400.yuv -s 64x64 --InputChromaFormat 400 \
  --ChromaFormatIDC 400 --InternalBitDepth 8 --CTUSize 32 --ALF 0 --CCALF 0 --SAO 1 --LMCSEnable 1 --GOPSize 8 \
  --PicReordering 0 --IntraPeriod 0 --POC0IDR 1 -dr none -b vvc_vvenc_64x64_mono8_ctu32_lmcs.266
ffmpeg -f lavfi -i "testsrc2=s=128x64:r=30:d=0.2" -pix_fmt yuv420p -f rawvideo w128.yuv
vvencFFapp -fr 30 -f 4 --preset faster --QP 37 -i w128.yuv -s 128x64 --CTUSize 32 --Level 6.2 \
  --EnablePicPartitioning 1 --TileColumnWidthArray 2 --TileRowHeightArray 1 --WaveFrontSynchro 1 \
  -b vvc_vvenc_128x64_tiles_wpp.266
ffmpeg -f lavfi -i "testsrc2=s=70x38:r=30:d=0.2" -pix_fmt yuv420p -f rawvideo s70.yuv
vvencFFapp -i s70.yuv -s 70x38 -fr 30 -f 6 --preset faster --QP 37 --CTUSize 128 --InternalBitDepth 8 --RPR 1 \
  --HrdParametersPresent 1 --VuiParametersPresent 1 --ColourDescriptionPresent 1 --ColourPrimaries bt709 \
  --TransferCharacteristics bt709 --MatrixCoefficients bt709 --ChromaLocInfoPresent 1 --ChromaSampleLocType 2 \
  -b vvc_vvenc_70x38_confwin_hrd_vui_ctu128.266

# vvc_vvenc_64x48_static_ra.266        sha256 08148993cee1212d2a4465854e24684c0ac758a67f487a0c9cbbdba9c0efe38f
# vvc_vvenc_96x64_tiles_wpp_noep.266   sha256 4edc6090bcdc108604b4e217980b35f49604541de34a05ebe44b51d4c045fcf4
# vvc_vvenc_64x64_pan_slow.266         sha256 3eb90ad4ac71df5f6d15f8fe04c62bb00a3ad8d592ac59cf52e805c10e817cf4
# vvc_vvenc_128x64_pan_wpp_sao.266     sha256 3db49f78ca27497d5741f73ce3101a12d7d31f8c00a486cfdc893ae7f11c084b
ffmpeg -f lavfi -i "testsrc2=s=64x48:r=30:d=0.04" -vf "loop=loop=8:size=1:start=0" -pix_fmt yuv420p \
  -f rawvideo static.yuv
vvencFFapp -i static.yuv -s 64x48 -fr 30 -f 9 --preset medium --QP 32 --CTUSize 64 --ALF 1 --CCALF 1 --SAO 1 \
  -b vvc_vvenc_64x48_static_ra.266
ffmpeg -f lavfi -i "testsrc2=s=96x64:r=30:d=0.04" -vf "loop=loop=4:size=1:start=0" -pix_fmt yuv420p \
  -f rawvideo static96.yuv
vvencFFapp -i static96.yuv -s 96x64 -fr 30 -f 5 --preset faster --QP 37 --CTUSize 32 --Level 6.2 \
  --EnablePicPartitioning 1 --TileColumnWidthArray 2 --TileRowHeightArray 1 --WaveFrontSynchro 1 \
  --EntryPointsPresent 0 --ALF 0 --CCALF 0 --SAO 0 -b vvc_vvenc_96x64_tiles_wpp_noep.266
ffmpeg -f lavfi -i "testsrc2=s=64x64:r=30:d=0.3" -pix_fmt yuv420p -f rawvideo pan.yuv
vvencFFapp -i pan.yuv -s 64x64 -fr 30 -f 9 --preset slow --QP 47 --CTUSize 64 --DualITree 0 \
  -b vvc_vvenc_64x64_pan_slow.266
ffmpeg -f lavfi -i "testsrc2=s=320x64:r=30:d=0.04" \
  -vf "loop=loop=16:size=1:start=0,crop=128:64:x='n':y=0,gblur=sigma=1" -pix_fmt yuv420p -f rawvideo p1.yuv
vvencFFapp -i p1.yuv -s 128x64 -fr 30 -f 17 --preset medium --QP 42 --CTUSize 32 --SAO 1 --WaveFrontSynchro 1 \
  -b vvc_vvenc_128x64_pan_wpp_sao.266

# CTU walk clips (#1137): vvenc 1.14, VTM 24.0 (https://vcgit.hhi.fraunhofer.de/jvet/VVCSoftware_VTM, $VTM is its
# source tree; EncoderApp a Release build, EncoderAppHBD one with -DENABLE_HIGH_BITDEPTH=ON), FFmpeg 9.1.
# vvc_vtm_128x128_ra.266               sha256 555bc388bb3dcfe73a8755635b1700bdf1c349be36dda7cd150224085543b7e7
# vvc_vtm_128x64_alf_b.266             sha256 4665c5e076c8aa7e93752482b29370d3b2548ae51d6ba8bae5fd5fdcc03d28ac
# vvc_vtm_128x64_alf_p.266             sha256 45a2a65cbfbb3e7f3516424bb6f49acddf2d339e4975f13959a2134fe175cba9
# vvc_vtm_128x64_mts_zero_out.266       sha256 a82814367a0919093bff0308d903cfa5d1d7dd470d0fcc513e1b0ea7982c3cf4
# vvc_vtm_128x64_subpics_wpp.266       sha256 35fb9e832403597b20f3dc8e80d72a504d851c1b9945f8346ba9dd358c21c6fe
# vvc_vtm_64x64_422_12bit_rext.266     sha256 5b838db823e37b0153373acf46ebae94f2f97b98270a4897acba3b8953bf1b41
# vvc_vtm_64x64_444_scc.266            sha256 212d0ae5e44484589eb28a75f31ecfceb19bf9f52fe57c63f1d1a24d48dd3f0e
# vvc_vtm_64x64_gbr_act.266            sha256 b8304ced46b49e48c6d6ff6e1c1d9d36fdcdbc1113d84662466a166509cbd6cf
# vvc_vtm_64x64_lowdelay_p.266         sha256 d6dc6d9a6f4691e891196a3f114768d9ab290453592f23a35ad79aee7d48f4c1
# vvc_vtm_64x64_tb64_b.266             sha256 e39735592bb51c2d8a3457f0e0ab9ec4897f17f57294335246c98c194e1f3ab2
# vvc_vtm_64x64_tb64_p.266             sha256 523d041ac07bd3b4166577e3d1af6217b71ec45f34ee55fe3280282a0c76c025
# vvc_vvenc_64x64_inter_tools.266      sha256 9ff601de5a0b7871287f5ded8de46e28cfe0f520fedf3e2b9d550a13f67593e0
# vvenc
ffmpeg -loglevel error -y -f lavfi -i "testsrc2=s=64x64:r=30:d=0.3" -vf "rotate=a='0.04*n':c=black,noise=alls=10:allf=t" -pix_fmt yuv420p -f rawvideo rot.yuv
vvencFFapp -i rot.yuv -s 64x64 -fr 30 -f 9 --preset medium --QP 32 --InternalBitDepth 8 --Affine 1 --AffineType 1 --SBT 1 --CIIP 1 --BCW 1 --MMVD 1 --SMVD 1 --Geo 1 --AMVR 1 --MTS 1 --DepQuant 0 --SignHideFlag 1 --CabacInitPresent 1 --MaxCuDQPSubdiv 2 --PerceptQPA 1 -b vvc_vvenc_64x64_inter_tools.266
# VTM, P slices
ffmpeg -loglevel error -y -f lavfi -i "testsrc2=s=64x64:r=30:d=0.2" -vf "rotate=a='0.05*n':c=black,noise=alls=8:allf=t" -pix_fmt yuv420p -f rawvideo p6.yuv
EncoderApp -c $VTM/cfg/encoder_lowdelay_P_vtm.cfg -i p6.yuv -wdt 64 -hgt 64 -fr 30 -f 6 -q 30 --InputBitDepth=8 --InternalBitDepth=10 --Log2MaxTbSize=5 --MaxCuDQPSubdiv=2 --MaxDeltaQP=3 --SliceCuChromaQpOffsetEnabled=1 --MaxCuChromaQpOffsetSubdiv=4 "--CbQpOffsetList=-2 3 1" "--CrQpOffsetList=1 -1 2" "--CbCrQpOffsetList=0 1 -1" --LFNST=1 --MTS=3 --ISP=1 --MIP=1 --SBT=1 --Affine=1 --AffineType=1 --AffineAmvr=1 --IMV=1 --MMVD=1 --JointCbCr=1 --DepQuant=1 -b vvc_vtm_64x64_lowdelay_p.266 -o /dev/null
# VTM, 4:4:4 screen content
ffmpeg -loglevel error -y -f lavfi -i "testsrc2=s=64x64:r=30:d=0.1" -vf "crop=64:64:x='2*n':y=0" -pix_fmt yuv444p -f rawvideo s444.yuv
EncoderApp -c $VTM/cfg/encoder_lowdelay_vtm.cfg -c $VTM/cfg/per-class/classSCC.cfg -c $VTM/cfg/444/yuv444.cfg -i s444.yuv -wdt 64 -hgt 64 -fr 30 -f 3 -q 27 --InputBitDepth=8 --InternalBitDepth=8 --InputChromaFormat=444 --ChromaFormatIDC=444 --PLT=0 --ColorTransform=1 --Log2MaxTbSize=5 --TransformSkip=1 --TransformSkipFast=0 --ChromaTS=1 --TransformSkipLog2MaxSize=4 --MaxCuDQPSubdiv=1 --MaxDeltaQP=2 -b vvc_vtm_64x64_444_scc.266 -o /dev/null
ffmpeg -loglevel error -y -f lavfi -i "testsrc2=s=64x64:r=30:d=0.1" -vf "crop=64:64:x='2*n':y=0" -pix_fmt gbrp -f rawvideo s_gbr.yuv
EncoderApp -c $VTM/cfg/encoder_lowdelay_P_vtm.cfg -c $VTM/cfg/per-class/classSCC.cfg -c $VTM/cfg/444/yuv444.cfg -c $VTM/cfg/per-class/formatGBR.cfg -i s_gbr.yuv -wdt 64 -hgt 64 -fr 30 -f 3 -q 27 --InputBitDepth=8 --InternalBitDepth=8 --InputChromaFormat=444 --ChromaFormatIDC=444 --PLT=0 --ColorTransform=1 --Log2MaxTbSize=5 --TransformSkip=1 --TransformSkipFast=0 --ChromaTS=1 --MaxCuDQPSubdiv=1 --MaxDeltaQP=2 -b vvc_vtm_64x64_gbr_act.266 -o /dev/null
# VTM (ENABLE_HIGH_BITDEPTH), 4:2:2 12-bit range extension
ffmpeg -loglevel error -y -f lavfi -i "testsrc2=s=64x64:r=30:d=0.1" -vf "noise=alls=20:allf=t" -pix_fmt yuv422p -f rawvideo s422.yuv
EncoderAppHBD -c $VTM/cfg/encoder_lowdelay_vtm.cfg -c $VTM/cfg/hbd/hbd.cfg -c $VTM/cfg/hbd/12-bit.cfg -i s422.yuv -wdt 64 -hgt 64 -fr 30 -f 2 -q 12 --InputBitDepth=8 --InputChromaFormat=422 --ChromaFormatIDC=422 --LFNST=1 --MTS=3 --MaxCuDQPSubdiv=2 --MaxDeltaQP=2 --SliceCuChromaQpOffsetEnabled=1 --MaxCuChromaQpOffsetSubdiv=6 "--CbQpOffsetList=-2 3" "--CrQpOffsetList=1 -1" "--CbCrQpOffsetList=0 1" --TransformSkip=1 --TransformSkipFast=0 -b vvc_vtm_64x64_422_12bit_rext.266 -o /dev/null
# VTM, subpictures + rectangular slices + tiles + WPP
ffmpeg -loglevel error -y -f lavfi -i "testsrc2=s=128x64:r=30:d=0.1" -vf "noise=alls=6:allf=t" -pix_fmt yuv420p -f rawvideo w128n.yuv
EncoderApp -c $VTM/cfg/encoder_randomaccess_vtm.cfg -i w128n.yuv -wdt 128 -hgt 64 -fr 30 -f 3 -q 34 --InputBitDepth=8 --InternalBitDepth=10 --CTUSize=32 --Log2MaxTbSize=5 --MaxBTLumaISlice=32 --MaxBTChromaISlice=32 --MaxBTNonISlice=32 --MaxTTLumaISlice=32 --MaxTTChromaISlice=32 --MaxTTNonISlice=32 --SubPicInfoPresentFlag=1 --NumSubPics=2 "--SubPicCtuTopLeftX=0 2" "--SubPicCtuTopLeftY=0 0" "--SubPicWidth=2 2" "--SubPicHeight=2 2" "--SubPicTreatedAsPicFlag=1 1" "--LoopFilterAcrossSubpicEnabledFlag=0 0" --EnablePicPartitioning=1 --TileColumnWidthArray=2 --TileRowHeightArray=2 --RasterScanSlices=0 --RectSliceFixedWidth=0 --RectSliceFixedHeight=0 "--RectSlicePositions=0 1 4 5 2 7" --WaveFrontSynchro=1 --IntraPeriod=32 -b vvc_vtm_128x64_subpics_wpp.266 -o /dev/null
# VTM, 64x64 CUs only (64x64 transform blocks)
ffmpeg -loglevel error -y -f lavfi -i "testsrc2=s=64x64:r=30:d=0.07" -vf "noise=alls=30:allf=t" -pix_fmt yuv420p -f rawvideo big.yuv
for c in lowdelay_P:p lowdelay:b; do
EncoderApp -c $VTM/cfg/encoder_${c%%:*}_vtm.cfg -i big.yuv -wdt 64 -hgt 64 -fr 30 -f 2 -q 22 --InputBitDepth=8 --InternalBitDepth=10 --CTUSize=64 --MinQTLumaISlice=64 --MinQTChromaISliceInChromaSamples=32 --MinQTNonISlice=64 --MaxMTTHierarchyDepth=0 --MaxMTTHierarchyDepthI=0 --MaxMTTHierarchyDepthISliceL=0 --MaxMTTHierarchyDepthISliceC=0 --MaxBTLumaISlice=64 --MaxBTChromaISlice=64 --MaxBTNonISlice=64 --MaxTTLumaISlice=64 --MaxTTChromaISlice=64 --MaxTTNonISlice=64 --ISP=0 -b vvc_vtm_64x64_tb64_${c##*:}.266 -o /dev/null
done
# VTM, random access 128x128 (CTU-wide CUs, BCW, SMVD, CIIP, GPM)
ffmpeg -loglevel error -y -f lavfi -i "testsrc2=s=192x128:r=30:d=0.2" -vf "crop=128:128:x='n':y=0,gblur=sigma=2" -pix_fmt yuv420p -f rawvideo ra128.yuv
EncoderApp -c $VTM/cfg/encoder_randomaccess_vtm_gop8.cfg -i ra128.yuv -wdt 128 -hgt 128 -fr 30 -f 5 -q 37 --InputBitDepth=8 --InternalBitDepth=10 --BCW=1 --SMVD=1 --AffineAmvr=1 --CIIP=1 --Geo=1 --MMVD=1 --IntraPeriod=32 -b vvc_vtm_128x128_ra.266 -o /dev/null
# VTM, ALF in P and B slices with CTU 32
ffmpeg -loglevel error -y -f lavfi -i "testsrc2=s=128x64:r=30:d=0.14" -vf "noise=alls=25:allf=t,gblur=sigma=0.7" -pix_fmt yuv420p -f rawvideo alf.yuv
for c in lowdelay_P:p lowdelay:b; do
EncoderApp -c $VTM/cfg/encoder_${c%%:*}_vtm.cfg -i alf.yuv -wdt 128 -hgt 64 -fr 30 -f 4 -q 32 --InputBitDepth=8 --InternalBitDepth=10 --CTUSize=32 --Log2MaxTbSize=5 --MaxBTLumaISlice=32 --MaxBTChromaISlice=32 --MaxBTNonISlice=32 --MaxTTLumaISlice=32 --MaxTTChromaISlice=32 --MaxTTNonISlice=32 --ALF=1 --CCALF=1 --MaxNumAlfAlternativesChroma=4 -b vvc_vtm_128x64_alf_${c##*:}.266 -o /dev/null
done
# VTM, 32x32 CUs only, explicit MTS, coefficients at the MTS zero-out boundary
ffmpeg -loglevel error -y -f lavfi -i "nullsrc=s=128x64:r=30:d=0.1" -vf "geq=lum=128+50*cos(2*PI*(X*17+Y*0)/64+N)+30*cos(2*PI*Y*3/64):cb=128:cr=128,noise=alls=4:allf=t" -pix_fmt yuv420p -f rawvideo mts.yuv
EncoderApp -c $VTM/cfg/encoder_lowdelay_P_vtm.cfg -i mts.yuv -wdt 128 -hgt 64 -fr 30 -f 3 -q 27 --InputBitDepth=8 --InternalBitDepth=10 --CTUSize=32 --MinQTLumaISlice=32 --MinQTChromaISliceInChromaSamples=16 --MinQTNonISlice=32 --MaxMTTHierarchyDepth=0 --MaxMTTHierarchyDepthI=0 --MaxMTTHierarchyDepthISliceL=0 --MaxMTTHierarchyDepthISliceC=0 --MaxBTLumaISlice=32 --MaxBTChromaISlice=32 --MaxBTNonISlice=32 --MaxTTLumaISlice=32 --MaxTTChromaISlice=32 --MaxTTNonISlice=32 --Log2MaxTbSize=5 --MTS=3 --LFNST=0 --ISP=0 --SBT=0 -b vvc_vtm_128x64_mts_zero_out.266 -o /dev/null

# crates/bitvue-vvc/tests/fixtures/<clip stem>.vtm: the VTM 24.0 element trace (`ctu::vtm_oracle_tests`), from a
# DecoderApp patched and built by scripts/vvc_vtm_trace_fixture.py (its docstring); the HBD build for the 12-bit
# clip. --pictures (decoding order) keeps a subset: sample_176x144_9f_10bit 0,1,2; vvc_vvenc_64x64_cra_rasl
# 0..8; vvc_vtm_64x64_tb64_b 1.
scripts/vvc_vtm_trace_fixture.py patch $VTM   # then: cmake -DCMAKE_BUILD_TYPE=Release -DENABLE_TRACING=ON, ninja DecoderApp
scripts/vvc_vtm_trace_fixture.py trace DecoderApp <clip>.266 [--pictures 0,1,2] \
  > crates/bitvue-vvc/tests/fixtures/<clip stem>.vtm
# crates/bitvue-vvc/tests/fixtures/vvc_cabac_tables.txt: VTM 24.0 Contexts.cpp init values and shifts
scripts/vvc_cabac_table_fixture.py $VTM/source > crates/bitvue-vvc/tests/fixtures/vvc_cabac_tables.txt

# crates/bitvue-vvc/tests/fixtures/<clip stem>.cus: luma CUs from VTM 24.0 (commit 010584cf, built with
# -DENABLE_TRACING=ON; its dtrace_blockstatistics.cpp throws on IBC CUs, replace that THROW with nothing)
DecoderApp -b <clip>.266 --TraceFile=t.txt --TraceRule="D_BLOCK_STATISTICS_ALL:poc>=0"
scripts/vvc_cu_fixture.py t.txt > crates/bitvue-vvc/tests/fixtures/<clip stem>.cus

# crates/bitvue-vvc/tests/fixtures/<clip stem>.trace: FFmpeg 9.1 trace_headers per SPS/PPS/PH/slice header
scripts/vvc_trace_fixture.py test_data/<clip>.266 > crates/bitvue-vvc/tests/fixtures/<clip stem>.trace
# fixtures/sps_synthetic.trace: the hand-built SPSs of sps_synthetic_test.rs, each in a one-picture stream
VVC_SYNTH_DIR=$PWD/synth cargo test -p bitvue-vvc --test sps_synthetic_test -- --ignored dump
for f in synth/*.266; do scripts/vvc_trace_fixture.py --sps-only "$f"; done \
  > crates/bitvue-vvc/tests/fixtures/sps_synthetic.trace
# fixtures/slice_synthetic.trace: the hand-built pictures of slice_synthetic_test.rs, in scenario order
VVC_SYNTH_DIR=$PWD/synth cargo test -p bitvue-vvc --test slice_synthetic_test -- --ignored dump
for n in tiles_rect_ph raster_slices_pb subpics_info_in_ph gdr_ph_in_sh wpp_tiles; do
  scripts/vvc_trace_fixture.py --label "synth/$n.266"; done \
  > crates/bitvue-vvc/tests/fixtures/slice_synthetic.trace
```

The dav1d digests in `oracle_test.rs` come from a dav1d build whose `ctx_norm` in `src/msac.c` prints
`rng cnt dif` after every symbol (C path, `-Denable_asm=false`), reduced per frame to the symbol count
and the FNV-1a digest of the `"{rng} {cnt} {dif}\n"` lines. The film grain digests come from the same build
with a second print at the end of `film_grain_params()` in `src/obu.c`: every field of `hdr->film_grain.data`
(after `load_grain_params`), one `key=value` line per frame that applies grain.

## Container clips (#892)

Self-encoded with FFmpeg 9.1 (libx264 0.165, libx265, SVT-AV1 4.3.0), `testsrc2` / `color` / `sine`. Expected values in
`crates/bitvue-formats/tests/container_formats_test.rs` are ffprobe 9.1's
`ffprobe -show_packets -show_entries packet=stream_index,pts,size,flags -of csv <clip>` (MKV PTS are
in ms, TimestampScale 1 000 000).

| file | what |
|---|---|
| `ts_h264_hevc_two_programs.ts` | 18.6 KB, two programs: program 1 = MP2 audio (PID 0x100) then H.264 (0x101), program 2 = HEVC (0x102); 4 video frames each. Program 2's PMT is always the last PSI packet (track selection: the first program's first video stream) |
| `av1_svtav1_64x64.ts` | 4.7 KB, 4 AV1 temporal units in TS as FFmpeg writes them (stream type 0x06, no descriptor) |
| `mkv_h264_laced.mkv` | 10.7 KB: PCM audio (track 1), H.264 32x32 (track 2, 12 frames, noise from frame 5 so frames 5+ are 465-883 bytes), H.264 16x16 gray (track 3). Track 2's SimpleBlocks relaced by `scripts/relace_mkv.py`: frame 0 alone, 1-3 fixed-size, 4-5 EBML, 6 alone, 7-8 Xiph, 9-11 EBML. Key frames (0, 6) are never in a lace with delta frames |
| `mkv_h264_laced_no_default_duration.mkv` | the same without track 2's DefaultDuration: the PTS of laced frames after the first are unset |
| `mkv_h264_laced_30000_1001.mkv` | 1.2 KB, H.264 16x16 gray at 30000/1001 fps, frames 1-14 in one Xiph lace (lace timestamps from a non-integer frame duration) |

```bash
# mkv_h264_laced.mkv                       sha256 2dab2a746722dbb3ddc93b3e4bb4c6db933b5bed37d93709f58243db5410f301
# mkv_h264_laced_no_default_duration.mkv  sha256 6b109ae4aa11d3c52772f3cbd8ab9fa650530a19f3e3b1bb53e8ca1c756f95bd
ffmpeg -f lavfi -i "sine=frequency=440:sample_rate=8000" \
  -f lavfi -i "testsrc2=s=32x32:r=25,noise=alls=40:allf=t:enable='gte(n\,5)'" \
  -f lavfi -i "color=c=gray:s=16x16:r=25" -map 0:a -map 1:v -map 2:v -t 0.48 -c:a pcm_u8 \
  -c:v libx264 -preset ultrafast -g 6 -bf 0 -pix_fmt yuv420p src.mkv
python3 scripts/relace_mkv.py src.mkv mkv_h264_laced.mkv 2 n1,f3,e2,n1,x2,e3
python3 scripts/relace_mkv.py src.mkv mkv_h264_laced_no_default_duration.mkv 2 n1,f3,e2,n1,x2,e3 \
  --no-default-duration

# mkv_h264_laced_30000_1001.mkv  sha256 f0d3bd936fc30f563c1a5c72bdfcee8ffddece0c7394d7484e28aefc3ffe6441
ffmpeg -f lavfi -i "color=c=gray:s=16x16:r=30000/1001" -t 0.5 -c:v libx264 -preset ultrafast -g 100 \
  -bf 0 g.mkv
python3 scripts/relace_mkv.py g.mkv mkv_h264_laced_30000_1001.mkv 1 n1,x14
```

The relaced files carry the same frame bytes as their source (`ffmpeg -i <f> -map 0:v:0 -c copy -f framemd5 -`
agrees).

```bash
# ts_h264_hevc_two_programs.ts  sha256 2307e0e41c72a793c4aef2d4742a0e4b7805770868b9a613305f3b05da7a4429
ffmpeg -f lavfi -i testsrc2=size=64x64:rate=25 -f lavfi -i sine=frequency=440:sample_rate=48000 \
  -f lavfi -i testsrc2=size=64x64:rate=25 -map 1:a -map 0:v -map 2:v -t 0.16 \
  -c:a mp2 -b:a 64k -c:v:0 libx264 -preset ultrafast -g 2 -bf 0 \
  -c:v:1 libx265 -x265-params log-level=error:keyint=2 -preset ultrafast \
  -program program_num=1:title=one:st=0:st=1 -program program_num=2:title=two:st=2 \
  -mpegts_flags +resend_headers -muxrate 0 -f mpegts ts_h264_hevc_two_programs.ts

# av1_svtav1_64x64.ts  sha256 e650dc006aa9a8af8fe10969bf69d97a38cbffa46f5d79ad088b112d6a1e3c8c
ffmpeg -f lavfi -i testsrc2=size=64x64:rate=25 -frames:v 4 -c:v libsvtav1 -preset 10 -g 2 \
  -svtav1-params lookahead=0 av1.mkv
ffmpeg -i av1.mkv -c copy -muxrate 0 -f mpegts av1_svtav1_64x64.ts
```

`mpeg2_ffmpeg_*.m2v`, `mpeg1_ffmpeg_48x32.m1v` (FFmpeg 9.1; #906). The fixtures are
`scripts/mpeg2_trace_fixture.py test_data/<clip>.m2v > crates/bitvue-mpeg2-codec/tests/fixtures/<clip>.trace`.

```bash
# mpeg2_ffmpeg_64x32_ibp.m2v  sha256 d8bcd6e1182a5117b4283abf713e54f63047e0eb41a1ebf111881486cb95aeaa
ffmpeg -f lavfi -i "testsrc2=size=64x32:rate=25" -frames:v 8 -pix_fmt yuv420p -c:v mpeg2video -g 6 -bf 2 \
  -b:v 300k -f mpeg2video mpeg2_ffmpeg_64x32_ibp.m2v

# mpeg2_ffmpeg_64x48_422_interlaced.m2v  sha256 9d039cdca3f8739f71d8cfa79476833f8b922fffc95b36db9b1f2390d21747fe
# -intra_matrix / -inter_matrix: any 64 values other than the defaults (the ones used are in the trace fixture).
ffmpeg -f lavfi -i "testsrc2=size=64x48:rate=30000/1001" -vf setfield=tff -frames:v 5 -pix_fmt yuv422p \
  -c:v mpeg2video -g 5 -bf 1 -b:v 2M -maxrate 120M -bufsize 2M -qmax 28 -flags +ilme+ildct -intra_vlc 1 \
  -non_linear_quant 1 -alternate_scan 1 -dc 10 -seq_disp_ext always -timecode "01:02:03;04" \
  -intra_matrix "8,16,19,22,26,27,29,34,16,16,22,24,27,29,34,37,19,22,26,27,29,34,34,38,22,22,26,27,29,34,37,40,22,26,27,29,32,35,40,48,26,27,29,32,35,40,48,58,26,27,29,34,38,46,56,69,27,29,35,38,46,56,69,83" \
  -inter_matrix "16,17,18,19,20,21,22,23,17,18,19,20,21,22,23,24,18,19,20,21,22,23,24,25,19,20,21,22,23,24,26,27,20,21,22,23,25,26,27,28,21,22,23,24,26,27,28,30,22,23,24,26,27,28,30,31,23,24,25,27,28,30,31,33" \
  -f mpeg2video mpeg2_ffmpeg_64x48_422_interlaced.m2v

# mpeg2_ffmpeg_4112x16.m2v  sha256 6c0c07bdd0ba2d1179ea18b4e6d5996c80af5135189c99eff65adfd40f5d6b11
ffmpeg -f lavfi -i "color=c=gray:size=4112x16:rate=25" -frames:v 1 -pix_fmt yuv420p -c:v mpeg2video -g 1 \
  -f mpeg2video mpeg2_ffmpeg_4112x16.m2v

# mpeg2_ffmpeg_16x2832.m2v  sha256 795a18d6d5488c2fcb5aac3ce8f803fc427330678e400a4a6d347ba5f3b252d3
ffmpeg -f lavfi -i "color=c=gray:size=16x2832:rate=25" -frames:v 1 -pix_fmt yuv420p -c:v mpeg2video -g 1 \
  -f mpeg2video mpeg2_ffmpeg_16x2832.m2v

# mpeg1_ffmpeg_48x32.m1v  sha256 c66338a3bad407b3074fe48ae696f46a531ee0c989fae24d56aabdd012f937b0
ffmpeg -f lavfi -i "testsrc2=size=48x32:rate=24" -frames:v 4 -pix_fmt yuv420p -c:v mpeg1video -g 4 -bf 1 \
  -b:v 200k -f mpeg1video mpeg1_ffmpeg_48x32.m1v
ffprobe -show_frames -show_entries frame=pkt_pos,pict_type -of compact mpeg1_ffmpeg_48x32.m1v
```

`vc3_dnxhr_*.dnxhd` (FFmpeg 9.1; #905). Expected values: `ffprobe -v error -show_entries
stream=width,height,pix_fmt,profile,bits_per_raw_sample:packet=pos,size -of compact <clip>`.

```bash
# vc3_dnxhr_lb_256x120.dnxhd  sha256 f05750d3775e12d826d0a9a3bed5c294b24016626df362e967283ce20c9feed1
ffmpeg -f lavfi -i "testsrc2=size=256x120:rate=25" -frames:v 2 -pix_fmt yuv422p -c:v dnxhd -profile:v dnxhr_lb \
  -f dnxhd vc3_dnxhr_lb_256x120.dnxhd

# vc3_dnxhr_hqx_264x136_10bit.dnxhd  sha256 be7bec8d1763cfa48d1b3d0a9344d2cff4d547117cf3428b30924cf3f443eee8
ffmpeg -f lavfi -i "testsrc2=size=264x136:rate=25" -frames:v 2 -pix_fmt yuv422p10le -c:v dnxhd \
  -profile:v dnxhr_hqx -f dnxhd vc3_dnxhr_hqx_264x136_10bit.dnxhd

# vc3_dnxhr_444_256x120.dnxhd  sha256 83ab156e4daef30409f1c4e0e68e3d377613740e73778b141ff4836758252703
ffmpeg -f lavfi -i "testsrc2=size=256x120:rate=25" -frames:v 1 -pix_fmt yuv444p10le -c:v dnxhd \
  -profile:v dnxhr_444 -f dnxhd vc3_dnxhr_444_256x120.dnxhd

# vc3_dnxhr_sq_384x208.dnxhd  sha256 3142256ecadebc69817861490987b71312d991d44726f34851d61e5ca865faf0 (#1004)
ffmpeg -f lavfi -i "testsrc2=size=384x208:rate=25" -frames:v 1 -pix_fmt yuv422p -c:v dnxhd -profile:v dnxhr_sq \
  -f dnxhd vc3_dnxhr_sq_384x208.dnxhd

# vc3_dnxhr_lb_256x1104.dnxhd  sha256 324903fb59e9c5c67e54d1fba2443d38226b77f5ea92162a3055f616b6a1c2e4 (#1004)
ffmpeg -f lavfi -i "testsrc2=size=256x1104:rate=25" -frames:v 1 -pix_fmt yuv422p -c:v dnxhd -profile:v dnxhr_lb \
  -f dnxhd vc3_dnxhr_lb_256x1104.dnxhd
```

`avs3_synthetic_main10_352x288.avs3` (#907; sha256
`6c8b22ba18ada41f7aa5dce29155deff962b28cf0824dce9d8587034753c1422`) is `synthetic_stream()` in
`crates/bitvue-avs3/tests/spec_header_test.rs`, which checks the file against it. FFmpeg 9.1 oracle:

```bash
ffprobe -v debug -f avs3 -show_entries stream=codec_name,pix_fmt,r_frame_rate:packet=pos,size,flags \
  -of compact avs3_synthetic_main10_352x288.avs3
```

`FFPROBE_VARIANTS` in the same test (#1005) are sequence-header variants (sample_precision,
frame_rate_code, low_delay) the test writes rather than files kept here; to re-check them:

```bash
AVS3_VARIANT_DIR=/tmp/avs3var cargo test -p bitvue-avs3 --test spec_header_test -- --ignored dump_ffprobe_variants
for f in /tmp/avs3var/*.avs3; do
  ffprobe -v error -f avs3 -show_entries stream=pix_fmt,r_frame_rate,has_b_frames -of compact=nk=1 "$f"
done
```

## Derived fixtures elsewhere

| fixture | derived from | how |
|---|---|---|
| `crates/bitvue-metrics/tests/fixtures/vmaf/*.yuv` | `sample_h264.mp4` | see that directory's README |
| `crates/bitvue-decode/tests/fixtures/vvc/sample_176x144_9f_10bit.266` | `sample_h264.mp4`, first 9 frames | `ffmpeg -i sample_h264.mp4 -frames:v 9 -vf scale=176:144:flags=bicubic -pix_fmt yuv420p10le -f rawvideo in.yuv`, then `vvencapp -i in.yuv -s 176x144 -r 30 --format yuv420_10 --internal-bitdepth 10 --preset faster -q 32 -f 9 -o out.266` (vvenc 1.14); expected SHA-256s from `vvdecapp` 3.2.1, equal to FFmpeg's native VVC decoder (md5 of the whole output) |
