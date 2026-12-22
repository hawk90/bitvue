import { frameKind, frameKindClass, frameTypeColor } from "../utils/frameType";
/**
 * Video Type Definitions
 *
 * Centralized type definitions for video stream analysis.
 * These types are used across the application for consistency.
 */

/**
 * File information returned by the open_file command
 */
export interface FileInfo {
  success: boolean;
  path?: string;
  codec?: string;
  error?: string;
  frameCount?: number;
  width?: number;
  height?: number;
  bitrate?: number;
  duration?: number;
  fps?: number;
  profile?: string;
  level?: string;
  bitDepth?: number;
  chromaFormat?: string;
  fileSize?: number;
}

/**
 * Theme change event from the native menu
 */
export interface ThemeChangeEvent extends Event {
  detail: "dark" | "light"; // Theme name
}

/**
 * File opened event from the main process
 */
export interface FileOpenedEvent {
  success: boolean;
  path?: string;
  error?: string;
  [key: string]: unknown;
}

/**
 * Stream information returned by get_stream_info command
 */
export interface StreamInfo {
  frameCount: number;
  fileSize: number;
  codec?: string;
  width?: number;
  height?: number;
  fps?: number;
  duration?: number;
}

/**
 * Thumbnail result returned by get_thumbnails command
 */
export interface ThumbnailResult {
  success: boolean;
  frame_index: number;
  thumbnail_data?: string;
  error?: string;
}

/**
 * Unit tree node for export
 * Represents a single unit in the bitstream syntax tree
 */
export interface UnitTreeNode {
  key: string;
  unit_type: string;
  offset: number;
  size: number;
  children: UnitTreeNode[];
}

/**
 * Syntax tree node for export
 * Represents a node in the syntax tree hierarchy
 */
export interface SyntaxNode {
  type: string;
  name?: string;
  children?: SyntaxNode[];
  [key: string]: unknown;
}

/**
 * Frame type enumeration
 * Standard frame types used in video compression
 */
export enum FrameType {
  I = "I", // Intra-coded frame (keyframe)
  P = "P", // Predicted frame
  B = "B", // Bidirectionally predicted frame
  KEY = "KEY", // Generic keyframe (used in some codecs)
  INTER = "INTER", // Inter frame (VP9, AV1)
  INTRA = "INTRA", // Intra frame (VP9, AV1)
  SWITCH = "SWITCH", // Switch frame (AV1)
  UNKNOWN = "UNKNOWN",
}

/**
 * Reference slot information
 * Used in AV1 and other codecs with explicit reference frame slots
 */
export interface ReferenceSlot {
  index: number; // Slot index (0-7 for AV1)
  name: string; // Slot name (LAST, LAST2, LAST3, GOLDEN, ALTREF, etc.)
  frameIndex?: number; // Which frame is stored in this slot
}

/**
 * Frame information
 * Core data structure for a single frame in a video stream
 */
/** One field picture of an H.264 frame (`FrameInfo.fields`). */
export interface FieldInfo {
  parity: "top" | "bottom";
  frame_type: string;
  poc?: number;
  offset: number;
  size: number;
}

export interface FrameInfo {
  frame_index: number; // Sequential frame index in the stream
  frame_type: string; // Frame type (I, P, B, KEY, etc.)
  size: number; // Frame size in bytes
  offset?: number; // Byte offset of this frame's unit within the file

  // Display and coding order
  poc?: number; // Picture Order Count
  pts?: number; // Presentation Timestamp
  display_order?: number; // Display order index
  coding_order?: number; // Coding/decode order index

  // Frame properties
  key_frame?: boolean; // Whether this is a keyframe
  /** H.265 / H.266: the nal_unit_type name of the picture's slices (TRAIL_R, RASL_N, CRA_NUT,
   *  ...); VP9: KEY_FRAME / INTER_FRAME / INTRA_ONLY_FRAME, with ", hidden" for a frame that is
   *  not shown, or "SHOW_EXISTING_FRAME, slot <n>". From the indexer; absent for other codecs. */
  picture_type?: string;
  temporal_id?: number; // Temporal layer ID
  /** AV1 `base_q_idx` (0-255) of the frame the unit shows, from the indexer; absent when the unit
   *  shows an earlier frame again (`show_existing_frame`) or its header could not be read. */
  qp_avg?: number;
  spatial_id?: number; // Spatial layer ID (for scalable codecs)

  // References
  ref_frames?: number[]; // List of frame indices this frame references
  ref_slots?: number[]; // Reference slot indices used
  ref_slot_info?: ReferenceSlot[]; // Detailed slot information with names

  /** H.264 frames coded as field pictures: each field (decoding order), from the indexer's FIELD
   *  child units. Absent for frame pictures and other codecs. */
  fields?: FieldInfo[];

  // Thumbnail
  thumbnail?: string; // Data URL or blob URL for thumbnail image

  // Timing
  duration?: number; // Frame duration in time units

  // Analysis data (QP heatmap, MV field, partition grid, prediction mode, transform)
  qp_grid?: QPGrid; // QP grid data for heatmap visualization
  energy_grid?: EnergyGrid; // Real per-block residual energy for the Efficiency Map overlay
  bit_grid?: BitGrid; // Measured per-cell coded bits for the Heat Map / Efficiency Map overlays
  mv_grid?: MVGrid; // MV grid data for motion vector field
  partition_grid?: PartitionGrid; // Partition grid for coding flow
  prediction_mode_grid?: PredictionModeGrid; // Prediction mode grid for prediction visualization
  transform_grid?: TransformGrid; // Transform grid for transform visualization
  mb_type_grid?: MbTypeGrid; // AVC macroblock type grid for MB Type overlay
  ref_idx_grid?: RefIdxGrid; // AVC reference frame index grid

  // Codec-specific overlay data (only frames of that codec carry it; renderers guard on absence)
  esao_map?: Avs3EsaoMap; // AVS3 ESAO per-CTU type map
  ccsao_map?: Avs3CcsaoMap; // AVS3 CCSAO per-CTU map
  precinct_map?: JpegXsPrecinctMap; // JPEG XS per-precinct coded bits
  dequant_map?: JpegXsDequantMap; // JPEG XS per-sub-band energy
  transform_map?: JpegXsTransformMap; // JPEG XS wavelet decomposition layout
  mct_info?: JpegXsMctInfo; // JPEG XS multi-component transform
  nlt_info?: JpegXsNltInfo; // JPEG XS non-linear transform
  mb_grid?: Vc3MbGrid; // VC-3 per-macroblock bit estimate
  comp_id?: string; // VC-3 compression ID name
  chroma_sampling?: number; // VC-3 chroma sampling (422, 444)
  bits_per_component?: number; // VC-3 bit depth
  is_dnxhr?: boolean; // VC-3: DNxHR (true) or DNxHD

  // Frame dimensions
  width?: number; // Frame width in pixels
  height?: number; // Frame height in pixels
}

/**
 * Stream statistics
 * Aggregated statistics for a video stream
 */
export interface StreamStats {
  totalFrames: number; // Total number of frames
  keyFrames: number; // Number of keyframes
  totalSize: number; // Total size in bytes
  avgSize: number; // Average frame size in bytes
  frameTypes: Record<string, number>; // Count by frame type
}

/**
 * Video stream metadata
 * High-level information about a video stream
 */
export interface VideoMetadata {
  codec: string; // Codec name (VVC, HEVC, AV1, VP9, AVC, etc.)
  width: number; // Frame width in pixels
  height: number; // Frame height in pixels
  frameRate: number; // Frame rate (fps)
  bitDepth: number; // Bit depth (8, 10, etc.)
  profile?: string; // Codec profile
  level?: string; // Codec level
  chromaFormat: string; // Chroma subsampling (YUV420, YUV422, etc.)
}

/**
 * QP (Quantization Parameter) data
 * Used for QP map visualization
 */
export interface QPData {
  qp: number; // QP value
  x: number; // X position in frame
  y: number; // Y position in frame
  width: number; // Block width
  height: number; // Block height
}

/**
 * Motion Vector data
 * Used for MV field visualization
 */
export interface MotionVector {
  x: number; // X position in frame
  y: number; // Y position in frame
  mvX: number; // Motion vector X component
  mvY: number; // Motion vector Y component
  refIndex: number; // Reference frame index
  blockSize: number; // Block size
}

/**
 * Transform block information
 * Used for transform visualization
 */
export interface TransformBlock {
  x: number; // X position in frame
  y: number; // Y position in frame
  width: number; // Block width
  height: number; // Block height
  type: string; // Transform type (DCT, DST, etc.)
}

/**
 * Prediction mode information
 * Used for prediction visualization
 */
export interface PredictionInfo {
  x: number; // X position in frame
  y: number; // Y position in frame
  width: number; // Block width
  height: number; // Block height
  mode: string; // Prediction mode (intra/inter)
  modeIndex: number; // Specific mode index
}

/**
 * GOP (Group of Pictures) structure
 */
export interface GOPStructure {
  gopSize: number; // GOP size in frames
  gopCount: number; // Number of GOPs in stream
  iframeDistance: number; // Distance between I-frames
}

/**
 * Codec type enumeration
 * Supported video codecs
 */
export enum CodecType {
  VVC = "VVC", // H.266/Versatile Video Coding
  HEVC = "HEVC", // H.265/High Efficiency Video Coding
  AV1 = "AV1", // AOMedia Video 1
  VP9 = "VP9", // VP9 codec
  AVC = "AVC", // H.264/Advanced Video Coding
  MPEG2 = "MPEG2", // MPEG-2
  UNKNOWN = "UNKNOWN",
}

/**
 * Visualization mode
 * Different overlay visualization modes
 */
export type VisualizationMode =
  | "overview" // No overlay, just the frame
  | "coding-flow" // CTU/block structure
  | "prediction" // Prediction mode visualization
  | "transform" // Transform block sizes
  | "qp-map" // QP heatmap
  | "mv-field" // Motion vector field
  | "reference" // Reference frame relationships
  | "deblocking" // Deblocking filter boundary visualization
  | "residuals" // Residual energy heatmap
  | "av1-features"; // AV1 CDEF/Loop Restoration/Film Grain

/**
 * Filmstrip display view
 * Different ways to display frames in the filmstrip
 */
export type FilmstripView =
  | "thumbnails" // Thumbnail images
  | "sizes" // Frame size bar chart
  | "bpyramid" // B-Pyramid GOP visualization
  | "hrdbuffer" // HRD buffer visualization
  | "enhanced" // Enhanced view with additional info
  | "minimap"; // Minimap view

/**
 * Color space types
 */
export enum ColorSpace {
  BT601 = "BT601", // ITU-R BT.601
  BT709 = "BT709", // ITU-R BT.709
  BT2020 = "BT2020", // ITU-R BT.2020
  SMPTE170M = "SMPTE170M", // SMPTE 170M
}

/**
 * YUV format types
 */
export enum YUVFormat {
  YUV420 = "YUV420", // 4:2:0 chroma subsampling
  YUV422 = "YUV422", // 4:2:2 chroma subsampling
  YUV444 = "YUV444", // 4:4:4 no chroma subsampling
  NV12 = "NV12", // Semi-planar YUV420
  P010 = "P010", // 10-bit YUV420
}

/**
 * Helper function to get frame type color class
 * Returns the CSS class name for styling frame types
 */
export function getFrameTypeColorClass(frameType: string): string {
  return frameKindClass("frame", frameType);
}

/**
 * Helper function to get frame type CSS color variable
 * Returns the theme's `--frame-<kind>` variable (see `frameTypeColor`, #707)
 */
export function getFrameTypeColor(frameType: string): string {
  return frameTypeColor(frameType);
}

/**
 * Helper function to check if a frame type is intra-coded
 */
export function isIntraFrame(frameType: string): boolean {
  return frameKind(frameType) === "i";
}

/**
 * Helper function to check if a frame type is inter-coded
 */
export function isInterFrame(frameType: string): boolean {
  const kind = frameKind(frameType);
  return kind === "p" || kind === "b" || kind === "switch";
}

/**
 * Helper function to check if a frame is a keyframe
 */
export function isKeyframe(frameType: string, keyFrame?: boolean): boolean {
  if (keyFrame !== undefined) return keyFrame;
  // An AV1 intra-only frame is intra coded but not a key frame (no random access, #554).
  const type = frameType.trim().toUpperCase();
  return isIntraFrame(frameType) && type !== "IO" && type !== "INTRA_ONLY";
}

/**
 * QP Grid data for heatmap visualization
 * Per-block quantization parameter values from the bitstream parser
 */
export interface QPGrid {
  grid_w: number; // Grid width (number of blocks horizontally)
  grid_h: number; // Grid height (number of blocks vertically)
  block_w: number; // Block width in pixels (e.g., 8 for AV1, 16 for H.264)
  block_h: number; // Block height in pixels
  qp: number[]; // QP values (row-major: grid_w * grid_h); `missing` (default -1) marks no data
  /** The value that marks a cell with no QP. Absent means -1 (AV1); H.264 sends i16::MIN
   *  (-32768), because its QP_Y can be -1. */
  missing?: number;
  qp_min: number; // Minimum QP value in the data
  qp_max: number; // Maximum QP value in the data
}

/**
 * Per-block residual "energy" grid -- real, data-driven Efficiency Map input.
 * Same grid_w/grid_h/block_w/block_h layout as QPGrid. Backed by real decoded per-CU residual
 * magnitude (sum_abs_level / block area), not a QP-derived heuristic -- see
 * `bitvue_av1_codec::overlay_extraction::EnergyGrid`'s doc for what this does and doesn't
 * capture (still not literal entropy-coded bit count).
 */
export interface EnergyGrid {
  grid_w: number;
  grid_h: number;
  block_w: number;
  block_h: number;
  energy_bpp: number[]; // Bits-per-pixel-like value per cell (row-major), 0 = no residual/skip
}

/**
 * Per-cell entropy-coded bit cost, measured from the arithmetic decoder (not a QP or residual
 * proxy). Same cell layout as QPGrid. Partition-symbol cost is attributed to the coding units
 * it covers. `symbols_per_bit` counts decoder symbol reads (a multi-symbol read is one), so it is
 * comparable within this app only, not with libaom's binarized-bool counts.
 */
export interface BitGrid {
  grid_w: number;
  grid_h: number;
  block_w: number;
  block_h: number;
  bits_per_pixel: number[]; // Coded bits per visible pixel of the cell (row-major), 0 = nothing coded
  symbols_per_bit: number[]; // Decoder symbols per coded bit, 0 for a cell with no bits
}

/**
 * Motion Vector data for a single block
 */
export interface MotionVectorBlock {
  dx_qpel: number; // Horizontal displacement in quarter-pel units
  dy_qpel: number; // Vertical displacement in quarter-pel units
}

/**
 * Block mode enumeration
 * Matches bitvue_core::mv_overlay::BlockMode
 */
export enum BlockMode {
  None = 0,
  Inter = 1,
  Intra = 2,
  Skip = 3,
  /** Intra block copy (spec 5.11.6) -- always a subset of Intra blocks. */
  IntraBc = 4,
  /** Compound (2-reference) inter prediction. */
  Compound = 5,
}

/**
 * MV Grid data for motion vector field visualization
 * Per-block motion vectors from the bitstream parser
 */
export interface MVGrid {
  coded_width: number; // Coded frame width in pixels
  coded_height: number; // Coded frame height in pixels
  block_w: number; // Block width in pixels
  block_h: number; // Block height in pixels
  grid_w: number; // Grid width in blocks
  grid_h: number; // Grid height in blocks
  mv_l0: MotionVectorBlock[]; // L0 motion vectors (forward prediction)
  mv_l1: MotionVectorBlock[]; // L1 motion vectors (backward prediction)
  mode?: BlockMode[]; // Optional block modes
}

/**
 * Partition type for visualization
 * Matches bitvue_core::partition_grid::PartitionType
 */
export enum PartitionType {
  None = 0, // No partition (leaf block)
  Horz = 1, // Horizontal split
  Vert = 2, // Vertical split
  Split = 3, // 4-way split
  HorzA = 4, // Horizontal A (top split)
  HorzB = 5, // Horizontal B (bottom split)
  VertA = 6, // Vertical A (left split)
  VertB = 7, // Vertical B (right split)
  Horz4 = 8, // 4-way horizontal
  Vert4 = 9, // 4-way vertical
}

/**
 * Partition block in the grid
 */
export interface PartitionBlock {
  x: number; // Block X position in pixels
  y: number; // Block Y position in pixels
  width: number; // Block width in pixels
  height: number; // Block height in pixels
  partition: PartitionType; // How this block was created
  depth: number; // Nesting depth (0 = superblock)
  /** VVC dual-tree type: 0=single/luma, 1=dual-tree luma, 2=dual-tree chroma. Absent for non-VVC. */
  tree_type?: number;
}

/**
 * Partition Grid data for coding flow visualization
 * Hierarchical block structure from the bitstream parser
 */
export interface PartitionGrid {
  coded_width: number; // Coded frame width in pixels
  coded_height: number; // Coded frame height in pixels
  sb_size: number; // Superblock size (typically 64 or 128)
  blocks: PartitionBlock[]; // All leaf blocks (coding units)
}

/**
 * Prediction Mode Grid data for prediction visualization
 * Per-block prediction mode data (INTRA/INTER modes)
 */
export interface PredictionModeGrid {
  coded_width: number; // Coded frame width in pixels
  coded_height: number; // Coded frame height in pixels
  block_w: number; // Block width in pixels (typically 16)
  block_h: number; // Block height in pixels (typically 16)
  grid_w: number; // Grid width in blocks
  grid_h: number; // Grid height in blocks
  modes: (number | null)[]; // Prediction mode for each block (u8 value or null)
}

/**
 * Transform Grid data for transform visualization
 * Per-block transform size data (4x4, 8x8, 16x16, 32x32, 64x64)
 */
export interface TransformGrid {
  coded_width: number; // Coded frame width in pixels
  coded_height: number; // Coded frame height in pixels
  block_w: number; // Block width in pixels (typically 32)
  block_h: number; // Block height in pixels (typically 32)
  grid_w: number; // Grid width in blocks
  grid_h: number; // Grid height in blocks
  tx_sizes: (number | null)[]; // Transform size for each block (u8 value or null, 0=4x4, 1=8x8, 2=16x16, 3=32x32, 4=64x64)
}

/**
 * AVC Macroblock Type Grid data
 * Per-macroblock type data for MB Type overlay visualization.
 * Type index: I4x4=0, I16x16=1, IPCM=2, PLuma=3, P8x8=4,
 *             BDirect=5, B16x16=6, B16x8=7, B8x16=8, B8x8=9,
 *             PSkip=10, BSkip=11
 */
export interface MbTypeGrid {
  coded_width: number;
  coded_height: number;
  block_w: number;
  block_h: number;
  grid_w: number;
  grid_h: number;
  mb_types: (number | null)[]; // MbType index for each macroblock, or null
}

/**
 * AVC Reference Frame Index Grid data
 * Per-macroblock reference frame indices (L0 and L1 lists).
 * null means intra or list not used.
 */
export interface RefIdxGrid {
  coded_width: number;
  coded_height: number;
  block_w: number;
  block_h: number;
  grid_w: number;
  grid_h: number;
  ref_idx_l0: (number | null)[]; // L0 reference index per macroblock
  ref_idx_l1: (number | null)[]; // L1 reference index per macroblock
  /** H.265 / H.266: CuPredMode per cell (0 MODE_INTRA, 1 MODE_INTER, 2 MODE_SKIP; H.266 also 3 MODE_IBC, 4 MODE_PLT), null where no coding
   *  unit was read -- tells "no L0 index" from "not read" as `mb_type_grid` does for H.264. */
  pred_mode?: (number | null)[];
}

/** AVS3 ESAO map (`bitvue_avs3::overlay_extraction::EsaoMap`). */
export interface Avs3EsaoMap {
  grid_w: number;
  grid_h: number;
  ctu_size: number;
  esao_type: number[]; // 0 = OFF, 1-4 = EO classes, 5 = BO (row-major)
  esao_class: number[];
}

/** AVS3 CCSAO map (`bitvue_avs3::overlay_extraction::CcsaoMap`). */
export interface Avs3CcsaoMap {
  grid_w: number;
  grid_h: number;
  ctu_size: number;
  ccsao_applied: boolean[];
  luma_code: number[]; // 0-4
}

/** JPEG XS precinct map (`bitvue_jpegxs::overlay_extraction::PrecinctMap`). */
export interface JpegXsPrecinctMap {
  cols: number;
  rows: number;
  precinct_w: number;
  precinct_h: number;
  bits: number[];
}

/** JPEG XS dequantisation map (`bitvue_jpegxs::overlay_extraction::DequantMap`). */
export interface JpegXsDequantMap {
  grid_w: number;
  grid_h: number;
  energy: number[]; // normalised [0,1]
  labels: string[];
}

/** One JPEG XS wavelet sub-band; position and size are fractions of the picture ([0,1]). */
export interface JpegXsSubbandNode {
  name: string;
  x: number;
  y: number;
  w: number;
  h: number;
  level: number;
}

/** JPEG XS wavelet decomposition (`bitvue_jpegxs::overlay_extraction::TransformMap`). */
export interface JpegXsTransformMap {
  decomp_h: number;
  decomp_v: number;
  nodes: JpegXsSubbandNode[];
}

/** JPEG XS multi-component transform (`bitvue_jpegxs::overlay_extraction::MctInfo`). */
export interface JpegXsMctInfo {
  mct_type: string;
  num_comps: number;
  comp_labels: string[];
  reversible: boolean;
}

/** JPEG XS non-linear transform (`bitvue_jpegxs::overlay_extraction::NltInfo`). */
export interface JpegXsNltInfo {
  present: boolean;
  num_comps: number;
  comp_types: string[];
}

/** VC-3 per-macroblock bit estimate grid. */
export interface Vc3MbGrid {
  cols: number;
  rows: number;
  bits: number[];
}

/**
 * Decoded frame data
 * Full-resolution frame for video player display
 */
export interface DecodedFrameData {
  frame_index: number;
  width: number;
  height: number;
  frame_data: string; // Base64 encoded PNG (full resolution)
  success: boolean;
  error?: string;
}

/**
 * YUV frame data for direct rendering
 * More efficient than RGB conversion - decoder outputs YUV natively
 */
export interface YUVFrameData {
  frame_index: number;
  width: number;
  height: number;
  bit_depth: number;
  y_plane: string; // Base64 encoded Y plane
  u_plane: string | null; // Base64 encoded U plane (null for monochrome)
  v_plane: string | null; // Base64 encoded V plane (null for monochrome)
  y_stride: number;
  u_stride: number;
  v_stride: number;
  success: boolean;
  error?: string;
}

/**
 * Frame analysis data
 * QP heatmap and MV field data for overlay visualization
 */
/**
 * What a frame's analysis data is (from the sidecar, `get_frame_analysis`):
 * - `verified`: every superblock decoded, and every tile ends where AV1 spec 8.2.4 says it must
 *   (padding/trailing bits). Not a comparison with a reference decoder: a desynchronised decode can
 *   still end there, mostly on tiles of a few bytes (#871). The status bar shows nothing for it.
 * - `unverified`: decoded, but the decode stopped early or a tile does not end where the spec says
 *   it must; the data is wrong or incomplete somewhere
 * - `scaffold`: nothing was decoded; the sidecar sends no grids at all
 */
export type AnalysisProvenance = "verified" | "unverified" | "scaffold";

/** How much of a picture the analysis read (`get_frame_analysis`, H.264). */
export interface DecodeOutcome {
  units_total: number;
  units_decoded: number;
  end_conformant: boolean;
}

/** One field of an H.264 frame coded as two field pictures (`FrameAnalysisData.fields`). */
export interface FieldAnalysis {
  parity: "top" | "bottom";
  provenance: AnalysisProvenance;
  decode_outcome: DecodeOutcome;
}

export interface FrameAnalysisData {
  frame_index: number;
  width: number;
  height: number;
  provenance?: AnalysisProvenance;
  /** H.264: macroblocks in the picture shown and how many were read. */
  decode_outcome?: DecodeOutcome;
  /** H.264 frame of two field pictures: both fields; the grids are of `fields[field]`, in frame
   *  rows (a field macroblock covers 32 frame rows). */
  fields?: FieldAnalysis[];
  field?: number;
  qp_grid?: QPGrid;
  energy_grid?: EnergyGrid; // Real per-block residual energy for the Efficiency Map overlay
  bit_grid?: BitGrid; // Measured per-cell coded bits for the Heat Map / Efficiency Map overlays
  mv_grid?: MVGrid;
  partition_grid?: PartitionGrid; // Partition grid for coding flow
  prediction_mode_grid?: PredictionModeGrid; // Prediction mode grid for prediction overlay
  transform_grid?: TransformGrid; // Transform grid for transform overlay
  mb_type_grid?: MbTypeGrid; // AVC macroblock type grid
  ref_idx_grid?: RefIdxGrid; // AVC reference frame index grid
}

/**
 * Frame index map for alignment
 * Maps display indices to PTS values
 */
export interface FrameIndexMap {
  frame_count: number; // Total number of frames
  pts_values: (number | null)[]; // PTS value for each frame (null if unavailable)
  display_indices: number[]; // Display order indices
  coding_indices: number[]; // Coding/decode order indices
}

/**
 * PTS quality level
 */
export enum PtsQuality {
  Good = "Good", // PTS values are reliable and monotonic
  Warn = "Warn", // PTS values have some issues but usable
  Bad = "Bad", // PTS values are unreliable
}

/**
 * Alignment method used
 */
export enum AlignmentMethod {
  PtsExact = "PtsExact", // PTS values match exactly (delta = 0)
  PtsNearest = "PtsNearest", // PTS-based nearest-neighbor matching
  DisplayIdx = "DisplayIdx", // Fallback to display_idx alignment
}

/**
 * Alignment confidence level
 */
export enum AlignmentConfidence {
  High = "High", // Perfect or near-perfect alignment (<5% gaps)
  Medium = "Medium", // Usable alignment with some gaps (5-20%)
  Low = "Low", // Many gaps or fallback alignment method (>20% gaps)
}

/**
 * Frame pair in alignment
 */
export interface FramePair {
  stream_a_idx: number | null; // Stream A frame index (null = gap in A)
  stream_b_idx: number | null; // Stream B frame index (null = gap in B)
  pts_delta: number | null; // PTS delta (A - B) in same units as PTS
  has_gap: boolean; // Gap indicator (one stream missing frame)
}

/**
 * Alignment engine result
 */
export interface AlignmentEngine {
  stream_a_count: number;
  stream_b_count: number;
  method: AlignmentMethod;
  confidence: AlignmentConfidence;
  frame_pairs: FramePair[];
  gap_count: number;
}

/**
 * Resolution information for both streams
 */
export interface ResolutionInfo {
  stream_a: [number, number]; // Stream A resolution (width, height)
  stream_b: [number, number]; // Stream B resolution (width, height)
  tolerance: number; // Compatibility threshold (default 0.05 = 5%)
  is_compatible: boolean;
  mismatch_percentage: number;
  is_exact_match: boolean;
  scale_indicator: string;
}

/**
 * Alignment quality for frame pair
 */
export enum AlignmentQuality {
  Exact = "Exact", // Exact PTS match (delta = 0)
  Nearest = "Nearest", // Nearest neighbor match (small delta)
  Gap = "Gap", // Gap in alignment
}

/**
 * Sync mode for compare view
 */
export enum SyncMode {
  Off = "Off", // No synchronization
  Playhead = "Playhead", // Sync playhead position only
  Full = "Full", // Full synchronization (playhead + playback)
}

/**
 * Sync controls UI state
 */
export interface SyncControls {
  mode: SyncMode;
  manual_offset_enabled: boolean;
  manual_offset: number;
  show_alignment_info: boolean;
}

/**
 * Compare workspace managing A/B streams
 */
export interface CompareWorkspace {
  stream_a: FrameIndexMap;
  stream_b: FrameIndexMap;
  alignment: AlignmentEngine;
  manual_offset: number;
  sync_mode: SyncMode;
  resolution_info: ResolutionInfo;
  diff_enabled: boolean;
  disable_reason: string | null;
}
