//! VP9 Frame Header parsing.
//!
//! VP9 frame header consists of:
//! - Uncompressed header (parsed directly)
//! - Compressed header (arithmetic coded)
//!
//! This module parses the uncompressed header.

use crate::bitreader::MsbBitReader as BitReader;
use crate::error::{Result, Vp9Error};
// Re-export FrameType for other modules in this crate
pub use bitvue_engine::FrameType;
use serde::{Deserialize, Serialize};

/// VP9 color space.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ColorSpace {
    Unknown = 0,
    Bt601 = 1,
    Bt709 = 2,
    Smpte170 = 3,
    Smpte240 = 4,
    Bt2020 = 5,
    Reserved = 6,
    Srgb = 7,
}

impl From<u8> for ColorSpace {
    fn from(value: u8) -> Self {
        match value {
            0 => Self::Unknown,
            1 => Self::Bt601,
            2 => Self::Bt709,
            3 => Self::Smpte170,
            4 => Self::Smpte240,
            5 => Self::Bt2020,
            6 => Self::Reserved,
            7 => Self::Srgb,
            _ => Self::Unknown,
        }
    }
}

/// VP9 interpolation filter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum InterpolationFilter {
    EightTap = 0,
    EightTapSmooth = 1,
    EightTapSharp = 2,
    Bilinear = 3,
    Switchable = 4,
}

/// literal_to_type (VP9 spec v0.6, read_interpolation_filter(); libvpx `literal_to_filter` in
/// vp9_decodeframe.c): the coded 2-bit literal is not the filter type, literal 0 is the smooth
/// filter and 1 the regular one (#921).
const LITERAL_TO_TYPE: [InterpolationFilter; 4] = [
    InterpolationFilter::EightTapSmooth,
    InterpolationFilter::EightTap,
    InterpolationFilter::EightTapSharp,
    InterpolationFilter::Bilinear,
];

/// From the filter type value (the enum discriminant), not the coded literal.
impl From<u8> for InterpolationFilter {
    fn from(value: u8) -> Self {
        match value {
            0 => Self::EightTap,
            1 => Self::EightTapSmooth,
            2 => Self::EightTapSharp,
            3 => Self::Bilinear,
            _ => Self::Switchable,
        }
    }
}

/// Reference frame types.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RefFrame {
    None = 0,
    Last = 1,
    Golden = 2,
    AltRef = 3,
}

/// VP9 segmentation feature.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SegmentFeature {
    AltQ = 0,
    AltLf = 1,
    RefFrame = 2,
    Skip = 3,
}

/// Segmentation parameters.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Segmentation {
    /// Segmentation enabled.
    pub enabled: bool,
    /// Update segmentation map.
    pub update_map: bool,
    /// Segmentation map temporal update.
    pub temporal_update: bool,
    /// Update segmentation data.
    pub update_data: bool,
    /// Absolute or delta values.
    pub abs_or_delta_update: bool,
    /// FeatureEnabled for each segment (8 segments x 4 features): coded with `update_data`, else
    /// inherited (see [`Vp9HeaderState`]); so is `abs_or_delta_update`.
    pub feature_enabled: [[bool; 4]; 8],
    /// FeatureData for each segment (8 segments x 4 features), like `feature_enabled`.
    pub feature_data: [[i16; 4]; 8],
    /// segmentation_tree_probs[i]: the coded probability, 255 when not coded (`prob_coded` 0) or
    /// when the map is not updated.
    pub tree_probs: [u8; 7],
    /// segmentation_pred_prob[i]: the coded probability, 255 when not coded or without
    /// `temporal_update`.
    pub pred_probs: [u8; 3],
}

impl Default for Segmentation {
    fn default() -> Self {
        Self {
            enabled: false,
            update_map: false,
            temporal_update: false,
            update_data: false,
            abs_or_delta_update: false,
            feature_enabled: [[false; 4]; 8],
            feature_data: [[0; 4]; 8],
            tree_probs: [255; 7],
            pred_probs: [255; 3],
        }
    }
}

/// Loop filter parameters.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LoopFilter {
    /// Loop filter level.
    pub level: u8,
    /// Loop filter sharpness.
    pub sharpness: u8,
    /// Mode reference delta enabled.
    pub mode_ref_delta_enabled: bool,
    /// Mode reference delta update.
    pub mode_ref_delta_update: bool,
    /// Reference deltas in effect (INTRA, LAST, GOLDEN, ALTREF): coded where `update_ref_delta`
    /// is set, else inherited (see [`Vp9HeaderState`]).
    pub ref_deltas: [i8; 4],
    /// Mode deltas in effect (ZEROMV, other): coded where `update_mode_delta` is set, else
    /// inherited.
    pub mode_deltas: [i8; 2],
    /// update_ref_delta[i]: `ref_deltas[i]` was coded in this frame.
    pub update_ref_delta: [bool; 4],
    /// update_mode_delta[i]: `mode_deltas[i]` was coded in this frame.
    pub update_mode_delta: [bool; 2],
}

/// Quantization parameters.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Quantization {
    /// Base Q index.
    pub base_q_idx: u8,
    /// Y DC delta Q.
    pub delta_q_y_dc: i8,
    /// UV DC delta Q.
    pub delta_q_uv_dc: i8,
    /// UV AC delta Q.
    pub delta_q_uv_ac: i8,
    /// Lossless mode.
    pub lossless: bool,
}

/// VP9 frame header.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FrameHeader {
    /// Profile (`profile_high_bit` << 1 | `profile_low_bit`).
    pub profile: u8,
    /// show_existing_frame: the frame only shows reference slot `frame_to_show_map_idx` (the
    /// header ends there; it reports that slot's size and color config, `frame_type` Inter).
    pub show_existing_frame: bool,
    /// frame_to_show_map_idx (with `show_existing_frame`).
    pub frame_to_show_map_idx: u8,
    /// Frame type (key or inter).
    pub frame_type: FrameType,
    /// Show frame flag.
    pub show_frame: bool,
    /// Error resilient mode.
    pub error_resilient_mode: bool,
    /// Frame width.
    pub width: u32,
    /// Frame height.
    pub height: u32,
    /// Render width (for display).
    pub render_width: u32,
    /// Render height (for display).
    pub render_height: u32,
    /// render_and_frame_size_different: the render size was coded.
    pub render_and_frame_size_different: bool,
    /// The `i` of the `found_ref[i]` = 1 of `frame_size_with_refs()` (the size came from slot
    /// `ref_frame_idx[i]`); `None` when the frame coded its size.
    pub found_ref: Option<u8>,
    /// Intra-only flag (for inter frames that don't reference other frames).
    pub intra_only: bool,
    /// Reset frame context.
    pub reset_frame_context: u8,
    /// Refresh frame flags (8 reference slots).
    pub refresh_frame_flags: u8,
    /// Reference frame indices for LAST, GOLDEN, ALTREF.
    pub ref_frame_idx: [u8; 3],
    /// Reference frame sign bias.
    pub ref_frame_sign_bias: [bool; 4],
    /// Allow high precision motion vectors.
    pub allow_high_precision_mv: bool,
    /// Interpolation filter.
    pub interpolation_filter: InterpolationFilter,
    /// Refresh frame context.
    pub refresh_frame_context: bool,
    /// Frame parallel decoding mode.
    pub frame_parallel_decoding_mode: bool,
    /// Frame context index.
    pub frame_context_idx: u8,
    /// Loop filter parameters.
    pub loop_filter: LoopFilter,
    /// Quantization parameters.
    pub quantization: Quantization,
    /// Segmentation parameters.
    pub segmentation: Segmentation,
    /// Tile columns log2.
    pub tile_cols_log2: u8,
    /// Tile rows log2.
    pub tile_rows_log2: u8,
    /// Header size in bytes (compressed header size).
    pub header_size_in_bytes: u16,
    /// Uncompressed header size in bytes (byte-aligned).
    /// This is the byte offset where the compressed header begins.
    pub uncompressed_header_bytes: u32,
    /// Bit depth (8, 10, or 12).
    pub bit_depth: u8,
    /// Color space.
    pub color_space: ColorSpace,
    /// Subsampling X.
    pub subsampling_x: bool,
    /// Subsampling Y.
    pub subsampling_y: bool,
    /// Color range (0 = studio, 1 = full).
    pub color_range: bool,
}

impl Default for FrameHeader {
    fn default() -> Self {
        Self {
            profile: 0,
            show_existing_frame: false,
            frame_to_show_map_idx: 0,
            frame_type: FrameType::Key,
            show_frame: true,
            error_resilient_mode: false,
            width: 0,
            height: 0,
            render_width: 0,
            render_height: 0,
            render_and_frame_size_different: false,
            found_ref: None,
            intra_only: false,
            reset_frame_context: 0,
            refresh_frame_flags: 0,
            ref_frame_idx: [0; 3],
            ref_frame_sign_bias: [false; 4],
            allow_high_precision_mv: false,
            interpolation_filter: InterpolationFilter::EightTap,
            refresh_frame_context: true,
            frame_parallel_decoding_mode: false,
            frame_context_idx: 0,
            loop_filter: LoopFilter::default(),
            quantization: Quantization::default(),
            segmentation: Segmentation::default(),
            tile_cols_log2: 0,
            tile_rows_log2: 0,
            header_size_in_bytes: 0,
            uncompressed_header_bytes: 0,
            bit_depth: 8,
            color_space: ColorSpace::Unknown,
            subsampling_x: true,
            subsampling_y: true,
            color_range: false,
        }
    }
}

impl FrameHeader {
    /// Check if this is a key frame.
    pub fn is_key_frame(&self) -> bool {
        self.frame_type.is_key()
    }

    /// Check if this is an intra-only frame (key frame or intra-only inter frame).
    pub fn is_intra_only(&self) -> bool {
        self.frame_type.is_key() || self.intra_only
    }

    /// Get number of tile columns.
    pub fn num_tile_cols(&self) -> u32 {
        1 << self.tile_cols_log2
    }

    /// Get number of tile rows.
    pub fn num_tile_rows(&self) -> u32 {
        1 << self.tile_rows_log2
    }

    /// Get total number of tiles.
    pub fn num_tiles(&self) -> u32 {
        self.num_tile_cols() * self.num_tile_rows()
    }
}

/// NUM_REF_FRAMES (spec 3): reference slots.
const NUM_REF_FRAMES: usize = 8;

/// color_config() values, which persist until the next key or intra-only frame (spec 7.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct ColorConfig {
    bit_depth: u8,
    color_space: ColorSpace,
    color_range: bool,
    subsampling_x: bool,
    subsampling_y: bool,
}

impl ColorConfig {
    fn of(header: &FrameHeader) -> Self {
        Self {
            bit_depth: header.bit_depth,
            color_space: header.color_space,
            color_range: header.color_range,
            subsampling_x: header.subsampling_x,
            subsampling_y: header.subsampling_y,
        }
    }

    fn apply(&self, header: &mut FrameHeader) {
        header.bit_depth = self.bit_depth;
        header.color_space = self.color_space;
        header.color_range = self.color_range;
        header.subsampling_x = self.subsampling_x;
        header.subsampling_y = self.subsampling_y;
    }
}

/// Decoder state the uncompressed header reads across frames.
///
/// - `RefFrameWidth[i]` / `RefFrameHeight[i]` (spec 8.10 reference frame update process): written
///   for every slot set in `refresh_frame_flags` (all eight on a key frame), read by
///   `frame_size_with_refs()` when `found_ref` is 1 (spec 6.2.6, 7.2).
/// - The last `color_config()`: inter frames carry none and keep it (spec 7.2).
/// - The loop filter deltas and segmentation feature data ([`PastState`]), which persist until a
///   frame codes them again or resets them.
///
/// Thread one state through the frames of a stream in decode order. A header that fails to parse
/// leaves it unchanged.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Vp9HeaderState {
    ref_width: [u32; NUM_REF_FRAMES],
    ref_height: [u32; NUM_REF_FRAMES],
    /// RefBitDepth / RefSubsamplingX / RefSubsamplingY (spec 8.10), plus color space and range.
    ref_color: [Option<ColorConfig>; NUM_REF_FRAMES],
    color: Option<ColorConfig>,
    past: PastState,
}

/// The header values a frame inherits from the one before it unless it codes them (spec 7.2):
/// `loop_filter_ref_deltas[]` / `loop_filter_mode_deltas[]` (each kept until its
/// `update_*_delta` flag is set), `segmentation_abs_or_delta_update`, `FeatureEnabled` and
/// `FeatureData` (kept until `segmentation_update_data`, which clears them before reading).
/// `Default` is what setup_past_independence() leaves (spec 7.2, frame_context_idx semantics):
/// deltas 1, 0, -1, -1 and 0, 0, features cleared; key, intra-only and error resilient frames
/// start from it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct PastState {
    ref_deltas: [i8; 4],
    mode_deltas: [i8; 2],
    abs_or_delta_update: bool,
    feature_enabled: [[bool; 4]; 8],
    feature_data: [[i16; 4]; 8],
}

impl Default for PastState {
    fn default() -> Self {
        Self {
            ref_deltas: [1, 0, -1, -1],
            mode_deltas: [0, 0],
            abs_or_delta_update: false,
            feature_enabled: [[false; 4]; 8],
            feature_data: [[0; 4]; 8],
        }
    }
}

impl PastState {
    fn of(header: &FrameHeader) -> Self {
        Self {
            ref_deltas: header.loop_filter.ref_deltas,
            mode_deltas: header.loop_filter.mode_deltas,
            abs_or_delta_update: header.segmentation.abs_or_delta_update,
            feature_enabled: header.segmentation.feature_enabled,
            feature_data: header.segmentation.feature_data,
        }
    }

    fn apply(&self, header: &mut FrameHeader) {
        header.loop_filter.ref_deltas = self.ref_deltas;
        header.loop_filter.mode_deltas = self.mode_deltas;
        header.segmentation.abs_or_delta_update = self.abs_or_delta_update;
        header.segmentation.feature_enabled = self.feature_enabled;
        header.segmentation.feature_data = self.feature_data;
    }
}

impl Vp9HeaderState {
    /// Frame size held by reference slot `slot` (0..8), `None` while no frame has written it.
    pub fn ref_frame_size(&self, slot: usize) -> Option<(u32, u32)> {
        let (w, h) = (*self.ref_width.get(slot)?, self.ref_height[slot]);
        (w != 0).then_some((w, h))
    }

    /// Reference frame update process (spec 8.10), size and color parts.
    fn update(&mut self, header: &FrameHeader, coded_color: Option<ColorConfig>) {
        if coded_color.is_some() {
            self.color = coded_color;
        }
        self.past = PastState::of(header);
        for slot in 0..NUM_REF_FRAMES {
            if header.refresh_frame_flags & (1 << slot) != 0 {
                self.ref_width[slot] = header.width;
                self.ref_height[slot] = header.height;
                self.ref_color[slot] = self.color;
            }
        }
    }
}

/// Parse one VP9 frame header without stream state.
///
/// An inter frame whose size comes from a reference (`found_ref` = 1) reports 0x0, and its
/// `tile_info()` is read for that width; use [`parse_frame_header_with_state`] to parse a stream.
pub fn parse_frame_header(data: &[u8]) -> Result<FrameHeader> {
    parse_frame_header_with_state(data, &mut Vp9HeaderState::default())
}

/// Parse one VP9 frame header, reading and updating `state` (see [`Vp9HeaderState`]).
pub fn parse_frame_header_with_state(
    data: &[u8],
    state: &mut Vp9HeaderState,
) -> Result<FrameHeader> {
    let mut reader = BitReader::new(data);
    let mut header = FrameHeader::default();

    let profile = parse_frame_marker_and_profile(&mut reader)?;
    header.profile = profile;

    // show_existing_frame (1 bit)
    header.show_existing_frame = reader.read_literal(1)? != 0;

    if header.show_existing_frame {
        // frame_to_show_map_idx (3 bits): the frame shows that slot's picture and refreshes none.
        header.frame_to_show_map_idx = reader.read_literal(3)? as u8;
        show_existing(&mut header, state);
        header.uncompressed_header_bytes = reader.position().div_ceil(8) as u32;
        return Ok(header);
    }

    // frame_type (1 bit)
    header.frame_type = if reader.read_literal(1)? == 0 {
        FrameType::Key
    } else {
        FrameType::Inter
    };

    // show_frame (1 bit)
    header.show_frame = reader.read_literal(1)? != 0;

    // error_resilient_mode (1 bit)
    header.error_resilient_mode = reader.read_literal(1)? != 0;

    // color_config() coded by (or implied for) this frame.
    let coded_color = if header.frame_type == FrameType::Key {
        Some(parse_key_frame(&mut reader, &mut header, profile)?)
    } else {
        // Inter frame
        if !header.show_frame {
            // intra_only (1 bit)
            header.intra_only = reader.read_literal(1)? != 0;
        }

        if !header.error_resilient_mode {
            // reset_frame_context (2 bits)
            header.reset_frame_context = reader.read_literal(2)? as u8;
        }

        if header.intra_only {
            Some(parse_intra_only_frame(&mut reader, &mut header, profile)?)
        } else {
            parse_inter_frame(&mut reader, &mut header, state)?;
            None
        }
    };

    if !header.error_resilient_mode {
        // refresh_frame_context (1 bit)
        header.refresh_frame_context = reader.read_literal(1)? != 0;

        // frame_parallel_decoding_mode (1 bit)
        header.frame_parallel_decoding_mode = reader.read_literal(1)? != 0;
    } else {
        header.refresh_frame_context = false;
        header.frame_parallel_decoding_mode = true;
    }

    // frame_context_idx (2 bits)
    header.frame_context_idx = reader.read_literal(2)? as u8;

    // setup_past_independence() for intra and error resilient frames, else the values the last
    // frame left; loop_filter_params() and segmentation_params() overwrite what they code.
    if header.is_intra_only() || header.error_resilient_mode {
        PastState::default().apply(&mut header);
    } else {
        state.past.apply(&mut header);
    }

    // Parse loop filter
    parse_loop_filter(&mut reader, &mut header)?;

    // Parse quantization
    parse_quantization(&mut reader, &mut header)?;

    // Parse segmentation
    parse_segmentation(&mut reader, &mut header)?;

    // Parse tile info
    parse_tile_info(&mut reader, &mut header)?;

    // header_size_in_bytes (16 bits)
    header.header_size_in_bytes = reader.read_literal(16)? as u16;

    // Record how many bytes of the input were consumed by the uncompressed header.
    // reader.position() gives bits consumed; round up to the next byte boundary.
    header.uncompressed_header_bytes = reader.position().div_ceil(8) as u32;

    state.update(&header, coded_color);
    Ok(header)
}

/// `frame_marker`, `profile_low_bit`, `profile_high_bit` and, for profile 3, `reserved_zero`
/// (spec 6.2); returns `Profile`.
fn parse_frame_marker_and_profile(reader: &mut BitReader) -> Result<u8> {
    // frame_marker (2 bits, must be 0b10)
    let frame_marker = reader.read_literal(2)?;
    if frame_marker != 2 {
        return Err(Vp9Error::InvalidData(format!(
            "Invalid frame marker: {}, expected 2",
            frame_marker
        )));
    }

    // profile_low_bit (1 bit)
    let profile_low = reader.read_literal(1)? as u8;

    // profile_high_bit (1 bit)
    let profile_high = reader.read_literal(1)? as u8;

    let profile = (profile_high << 1) | profile_low;

    // For profile 3, there's a reserved bit
    if profile == 3 {
        let _reserved = reader.read_literal(1)?;
    }
    Ok(profile)
}

/// `show_existing_frame` = 1: the size and color config of slot `frame_to_show_map_idx`, shown.
/// Nothing is coded, so it is no key frame: `frame_type` is Inter.
fn show_existing(header: &mut FrameHeader, state: &Vp9HeaderState) {
    let slot = usize::from(header.frame_to_show_map_idx);
    header.frame_type = FrameType::Inter;
    header.show_frame = true;
    if let Some((w, h)) = state.ref_frame_size(slot) {
        (header.width, header.height) = (w, h);
        (header.render_width, header.render_height) = (w, h);
    }
    if let Some(color) = state.ref_color[slot] {
        color.apply(header);
    }
}

/// The key frame part of `uncompressed_header()` (spec 6.2): `frame_sync_code()`,
/// `color_config()`, `frame_size()`, `render_size()`; returns the coded color config.
fn parse_key_frame(
    reader: &mut BitReader,
    header: &mut FrameHeader,
    profile: u8,
) -> Result<ColorConfig> {
    // frame_sync_code (24 bits, must be 0x498342)
    let sync_code = reader.read_literal(24)?;
    if sync_code != 0x498342 {
        return Err(Vp9Error::InvalidData(format!(
            "Invalid sync code: {:#x}, expected 0x498342",
            sync_code
        )));
    }

    // Parse color config
    parse_color_config(reader, header, profile)?;

    // Parse frame size
    parse_frame_size(reader, header)?;

    // Parse render size
    parse_render_size(reader, header)?;

    // Key frames refresh all reference frames
    header.refresh_frame_flags = 0xFF;
    Ok(ColorConfig::of(header))
}

/// The `intra_only` = 1 part of `uncompressed_header()` (spec 6.2): `frame_sync_code()`, the
/// color config (coded from profile 1, else 8-bit 4:2:0 BT.601), `refresh_frame_flags`,
/// `frame_size()`, `render_size()`; returns the color config.
fn parse_intra_only_frame(
    reader: &mut BitReader,
    header: &mut FrameHeader,
    profile: u8,
) -> Result<ColorConfig> {
    // frame_sync_code (24 bits)
    let sync_code = reader.read_literal(24)?;
    if sync_code != 0x498342 {
        return Err(Vp9Error::InvalidData(format!(
            "Invalid sync code: {:#x}",
            sync_code
        )));
    }

    // Profile 0: only 8-bit
    if profile > 0 {
        parse_color_config(reader, header, profile)?;
    } else {
        header.color_space = ColorSpace::Bt601;
        header.subsampling_x = true;
        header.subsampling_y = true;
        header.bit_depth = 8;
    }

    let color = ColorConfig::of(header);

    // refresh_frame_flags (8 bits)
    header.refresh_frame_flags = reader.read_literal(8)? as u8;

    parse_frame_size(reader, header)?;
    parse_render_size(reader, header)?;
    Ok(color)
}

/// The inter frame part of `uncompressed_header()` (spec 6.2): `refresh_frame_flags`, the
/// reference indices and sign biases, `frame_size_with_refs()`, `allow_high_precision_mv`,
/// `read_interpolation_filter()`. The color config is the last one coded (spec 7.2).
fn parse_inter_frame(
    reader: &mut BitReader,
    header: &mut FrameHeader,
    state: &Vp9HeaderState,
) -> Result<()> {
    // refresh_frame_flags (8 bits)
    header.refresh_frame_flags = reader.read_literal(8)? as u8;

    // Reference frame indices
    for i in 0..3 {
        header.ref_frame_idx[i] = reader.read_literal(3)? as u8;
        header.ref_frame_sign_bias[i + 1] = reader.read_literal(1)? != 0;
    }

    // No color_config(): keep the last one (spec 7.2).
    if let Some(color) = state.color {
        color.apply(header);
    }

    parse_frame_size_with_refs(reader, header, state)?;

    // allow_high_precision_mv (1 bit)
    header.allow_high_precision_mv = reader.read_literal(1)? != 0;

    // read_interpolation_filter(): is_filter_switchable f(1), else
    // raw_interpolation_filter f(2) mapped through literal_to_type.
    let is_filter_switchable = reader.read_literal(1)? != 0;
    header.interpolation_filter = if is_filter_switchable {
        InterpolationFilter::Switchable
    } else {
        LITERAL_TO_TYPE[reader.read_literal(2)? as usize]
    };
    Ok(())
}

/// `frame_size_with_refs()` (spec 6.2.6): the first `found_ref[i]` = 1 takes the size of slot
/// `ref_frame_idx[i]`; with none set, `frame_size()` follows. Then `render_size()`.
fn parse_frame_size_with_refs(
    reader: &mut BitReader,
    header: &mut FrameHeader,
    state: &Vp9HeaderState,
) -> Result<()> {
    for (i, &slot) in header.ref_frame_idx.iter().enumerate() {
        if reader.read_literal(1)? != 0 {
            let slot = usize::from(slot);
            (header.width, header.height) = (state.ref_width[slot], state.ref_height[slot]);
            (header.render_width, header.render_height) = (header.width, header.height);
            header.found_ref = Some(i as u8);
            break;
        }
    }
    if header.found_ref.is_none() {
        parse_frame_size(reader, header)?;
    }

    parse_render_size(reader, header)
}

fn parse_color_config(reader: &mut BitReader, header: &mut FrameHeader, profile: u8) -> Result<()> {
    if profile >= 2 {
        // ten_or_twelve_bit (1 bit)
        let ten_or_twelve_bit = reader.read_literal(1)? != 0;
        header.bit_depth = if ten_or_twelve_bit { 12 } else { 10 };
    } else {
        header.bit_depth = 8;
    }

    // color_space (3 bits)
    header.color_space = ColorSpace::from(reader.read_literal(3)? as u8);

    if header.color_space != ColorSpace::Srgb {
        // color_range (1 bit)
        header.color_range = reader.read_literal(1)? != 0;

        if profile == 1 || profile == 3 {
            // subsampling_x (1 bit)
            header.subsampling_x = reader.read_literal(1)? != 0;
            // subsampling_y (1 bit)
            header.subsampling_y = reader.read_literal(1)? != 0;

            // reserved (1 bit)
            let _reserved = reader.read_literal(1)?;
        } else {
            header.subsampling_x = true;
            header.subsampling_y = true;
        }
    } else {
        header.color_range = true;
        if profile == 1 || profile == 3 {
            header.subsampling_x = false;
            header.subsampling_y = false;
            let _reserved = reader.read_literal(1)?;
        }
    }

    Ok(())
}

fn parse_frame_size(reader: &mut BitReader, header: &mut FrameHeader) -> Result<()> {
    // SECURITY: Validate frame dimensions to prevent memory exhaustion
    // VP9 spec allows up to 16K resolution, but we limit to prevent DoS
    const MAX_FRAME_WIDTH: u32 = 16384; // 16K
    const MAX_FRAME_HEIGHT: u32 = 16384;

    // frame_width_minus_1 (16 bits)
    header.width = reader.read_literal(16)? + 1;
    // frame_height_minus_1 (16 bits)
    header.height = reader.read_literal(16)? + 1;

    if header.width > MAX_FRAME_WIDTH {
        return Err(Vp9Error::InvalidData(format!(
            "Frame width {} exceeds maximum {}",
            header.width, MAX_FRAME_WIDTH
        )));
    }
    if header.height > MAX_FRAME_HEIGHT {
        return Err(Vp9Error::InvalidData(format!(
            "Frame height {} exceeds maximum {}",
            header.height, MAX_FRAME_HEIGHT
        )));
    }

    // Default render size to frame size
    header.render_width = header.width;
    header.render_height = header.height;

    Ok(())
}

fn parse_render_size(reader: &mut BitReader, header: &mut FrameHeader) -> Result<()> {
    // SECURITY: Validate render dimensions to prevent memory exhaustion
    const MAX_FRAME_WIDTH: u32 = 16384; // 16K
    const MAX_FRAME_HEIGHT: u32 = 16384;

    // render_and_frame_size_different (1 bit)
    let different = reader.read_literal(1)? != 0;
    header.render_and_frame_size_different = different;

    if different {
        header.render_width = reader.read_literal(16)? + 1;
        header.render_height = reader.read_literal(16)? + 1;

        if header.render_width > MAX_FRAME_WIDTH {
            return Err(Vp9Error::InvalidData(format!(
                "Render width {} exceeds maximum {}",
                header.render_width, MAX_FRAME_WIDTH
            )));
        }
        if header.render_height > MAX_FRAME_HEIGHT {
            return Err(Vp9Error::InvalidData(format!(
                "Render height {} exceeds maximum {}",
                header.render_height, MAX_FRAME_HEIGHT
            )));
        }
    }

    Ok(())
}

fn parse_loop_filter(reader: &mut BitReader, header: &mut FrameHeader) -> Result<()> {
    // loop_filter_level (6 bits)
    header.loop_filter.level = reader.read_literal(6)? as u8;

    // loop_filter_sharpness (3 bits)
    header.loop_filter.sharpness = reader.read_literal(3)? as u8;

    // loop_filter_delta_enabled (1 bit)
    header.loop_filter.mode_ref_delta_enabled = reader.read_literal(1)? != 0;

    if header.loop_filter.mode_ref_delta_enabled {
        // loop_filter_delta_update (1 bit)
        header.loop_filter.mode_ref_delta_update = reader.read_literal(1)? != 0;

        if header.loop_filter.mode_ref_delta_update {
            // Reference deltas (6-bit signed: range [-64, +63])
            // The 6-bit signed read already ensures valid range per VP9 spec
            let lf = &mut header.loop_filter;
            for (slot, updated) in lf.ref_deltas.iter_mut().zip(&mut lf.update_ref_delta) {
                let update = reader.read_literal(1)? != 0;
                *updated = update;
                if update {
                    // su(6): |delta| <= 63, so the i8 cast is exact.
                    let delta = read_signed_literal(reader, 6)? as i8;
                    *slot = delta;
                }
            }

            // Mode deltas (6-bit signed: range [-64, +63])
            // The 6-bit signed read already ensures valid range per VP9 spec
            for (slot, updated) in lf.mode_deltas.iter_mut().zip(&mut lf.update_mode_delta) {
                let update = reader.read_literal(1)? != 0;
                *updated = update;
                if update {
                    // su(6): |delta| <= 63, so the i8 cast is exact.
                    let delta = read_signed_literal(reader, 6)? as i8;
                    *slot = delta;
                }
            }
        }
    }

    Ok(())
}

fn parse_quantization(reader: &mut BitReader, header: &mut FrameHeader) -> Result<()> {
    // base_q_idx (8 bits)
    header.quantization.base_q_idx = reader.read_literal(8)? as u8;

    // delta_q_y_dc
    header.quantization.delta_q_y_dc = read_delta_q(reader)?;

    // delta_q_uv_dc
    header.quantization.delta_q_uv_dc = read_delta_q(reader)?;

    // delta_q_uv_ac
    header.quantization.delta_q_uv_ac = read_delta_q(reader)?;

    // Check for lossless
    header.quantization.lossless = header.quantization.base_q_idx == 0
        && header.quantization.delta_q_y_dc == 0
        && header.quantization.delta_q_uv_dc == 0
        && header.quantization.delta_q_uv_ac == 0;

    Ok(())
}

fn read_delta_q(reader: &mut BitReader) -> Result<i8> {
    let delta_coded = reader.read_literal(1)? != 0;
    if delta_coded {
        // su(4): magnitude <= 15 fits i8.
        Ok(read_signed_literal(reader, 4)? as i8)
    } else {
        Ok(0)
    }
}

/// Read su(n): an n-bit magnitude followed by a sign bit (n <= 8, so i16 holds ±255).
///
/// The magnitude is read unsigned and negated in i16: as i8 an 8-bit magnitude of 128..=255
/// turned negative and 128 with the sign bit overflowed `-(-128i8)` (#813).
fn read_signed_literal(reader: &mut BitReader, bits: u8) -> Result<i16> {
    debug_assert!(bits <= 8);
    let value = reader.read_literal(bits)? as i16;
    let sign = reader.read_literal(1)? != 0;
    Ok(if sign { -value } else { value })
}

/// read_prob() (spec 6.2.12): `prob_coded` f(1), then the probability f(8), else 255.
fn read_prob(reader: &mut BitReader) -> Result<u8> {
    Ok(if reader.read_literal(1)? != 0 {
        reader.read_literal(8)? as u8
    } else {
        255
    })
}

/// segmentation_feature_bits[] (VP9 spec, segmentation_params()): AltQ, AltLF, RefFrame, Skip.
const SEGMENTATION_FEATURE_BITS: [u8; 4] = [8, 6, 2, 0];
/// segmentation_feature_signed[]: only AltQ and AltLF carry a sign bit.
const SEGMENTATION_FEATURE_SIGNED: [bool; 4] = [true, true, false, false];

fn parse_segmentation(reader: &mut BitReader, header: &mut FrameHeader) -> Result<()> {
    // segmentation_enabled (1 bit)
    header.segmentation.enabled = reader.read_literal(1)? != 0;

    if !header.segmentation.enabled {
        return Ok(());
    }

    // segmentation_update_map (1 bit)
    header.segmentation.update_map = reader.read_literal(1)? != 0;

    if header.segmentation.update_map {
        for prob in &mut header.segmentation.tree_probs {
            *prob = read_prob(reader)?;
        }

        // segmentation_temporal_update (1 bit)
        header.segmentation.temporal_update = reader.read_literal(1)? != 0;

        if header.segmentation.temporal_update {
            for prob in &mut header.segmentation.pred_probs {
                *prob = read_prob(reader)?;
            }
        }
    }

    // segmentation_update_data (1 bit)
    header.segmentation.update_data = reader.read_literal(1)? != 0;

    if header.segmentation.update_data {
        // abs_or_delta_update (1 bit)
        header.segmentation.abs_or_delta_update = reader.read_literal(1)? != 0;
        // Every feature is coded again: the ones not enabled are cleared.
        header.segmentation.feature_data = [[0; 4]; 8];

        // Parse segment features
        for i in 0..8 {
            for j in 0..4 {
                let enabled = reader.read_literal(1)? != 0;
                header.segmentation.feature_enabled[i][j] = enabled;

                if enabled {
                    // feature_value f(bits), then feature_sign f(1) only for signed features.
                    // The bit width bounds the value: AltQ ±255, AltLF ±63, RefFrame 0..=3,
                    // Skip has no value.
                    let bits = SEGMENTATION_FEATURE_BITS[j];
                    header.segmentation.feature_data[i][j] = if SEGMENTATION_FEATURE_SIGNED[j] {
                        read_signed_literal(reader, bits)?
                    } else {
                        reader.read_literal(bits)? as i16
                    };
                }
            }
        }
    }

    Ok(())
}

/// MIN_TILE_WIDTH_B64 (spec 3): narrowest tile column, in 64x64 superblocks.
const MIN_TILE_WIDTH_B64: u32 = 4;
/// MAX_TILE_WIDTH_B64 (spec 3): widest tile column, in 64x64 superblocks.
const MAX_TILE_WIDTH_B64: u32 = 64;

/// Sb64Cols (spec 7.2 compute_image_size): `MiCols = (FrameWidth + 7) >> 3`,
/// `Sb64Cols = (MiCols + 7) >> 3`.
pub(crate) fn sb64_cols(frame_width: u32) -> u32 {
    (frame_width.div_ceil(8) + 7) >> 3
}

/// calc_min_log2_tile_cols (spec 9.3): smallest log2 tile count whose columns are at most
/// MAX_TILE_WIDTH_B64 wide.
pub(crate) fn calc_min_log2_tile_cols(sb64_cols: u32) -> u8 {
    let mut min_log2 = 0u8;
    // sb64_cols <= 2^29 for a u32 width, so the shift stays below 2^35 in u64.
    while (u64::from(MAX_TILE_WIDTH_B64) << min_log2) < u64::from(sb64_cols) {
        min_log2 += 1;
    }
    min_log2
}

/// calc_max_log2_tile_cols (spec 9.3): largest log2 tile count whose columns are at least
/// MIN_TILE_WIDTH_B64 wide.
pub(crate) fn calc_max_log2_tile_cols(sb64_cols: u32) -> u8 {
    let mut max_log2 = 1u8;
    while max_log2 < 32 && (sb64_cols >> max_log2) >= MIN_TILE_WIDTH_B64 {
        max_log2 += 1;
    }
    max_log2 - 1
}

/// tile_info() (spec 6.2.14): `tile_cols_log2` starts at minLog2TileCols and reads
/// `increment_tile_cols_log2` while below maxLog2TileCols; `tile_rows_log2` is f(1) plus an
/// optional `increment_tile_rows_log2` f(1).
fn parse_tile_info(reader: &mut BitReader, header: &mut FrameHeader) -> Result<()> {
    let sb64 = sb64_cols(header.width);
    let max_log2 = calc_max_log2_tile_cols(sb64);

    header.tile_cols_log2 = calc_min_log2_tile_cols(sb64);
    while header.tile_cols_log2 < max_log2 {
        if reader.read_literal(1)? == 0 {
            break;
        }
        header.tile_cols_log2 += 1;
    }

    header.tile_rows_log2 = reader.read_literal(1)? as u8;
    if header.tile_rows_log2 == 1 {
        header.tile_rows_log2 += reader.read_literal(1)? as u8;
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_frame_header_defaults() {
        let header = FrameHeader::default();
        assert!(header.is_key_frame());
        assert!(header.is_intra_only());
        assert_eq!(header.num_tiles(), 1);
    }

    #[test]
    fn test_frame_type() {
        assert!(FrameType::Key.is_key());
        assert!(!FrameType::Key.is_inter());
        assert!(!FrameType::Inter.is_key());
        assert!(FrameType::Inter.is_inter());
    }

    #[test]
    fn test_color_space() {
        assert_eq!(ColorSpace::from(0), ColorSpace::Unknown);
        assert_eq!(ColorSpace::from(2), ColorSpace::Bt709);
        assert_eq!(ColorSpace::from(7), ColorSpace::Srgb);
    }
}
