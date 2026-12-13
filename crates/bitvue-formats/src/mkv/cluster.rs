//! Clusters: `SimpleBlock`/`BlockGroup`, block headers and Xiph/EBML/fixed lacing.

use super::ebml::{
    element_id, is_segment_child, read_element_header, read_element_id, read_element_size,
    read_uint, read_vint, read_vint_with_len, ChildCount,
};
use super::{MkvInfo, MKV_VIDEO};
use crate::push_sample;
use bitvue_engine::BitvueError;
use std::io::{Cursor, Read, Seek, SeekFrom};

/// Parse Cluster element. With `unknown_size` the cluster has no end offset: it stops (leaving the
/// cursor on it) at the next Segment child such as the following Cluster or the Cues.
pub(super) fn parse_cluster(
    cursor: &mut Cursor<&[u8]>,
    cluster_end: u64,
    unknown_size: bool,
    info: &mut MkvInfo,
) -> Result<(), BitvueError> {
    let mut cluster_timecode = 0u64;

    let mut children = ChildCount::new("Cluster");

    while cursor.position() < cluster_end {
        children.next()?;
        let id_start = cursor.position();
        let id = read_element_id(cursor)?;
        if unknown_size && is_segment_child(id) {
            cursor.seek(SeekFrom::Start(id_start))?;
            return Ok(());
        }
        let size = read_element_size(cursor)?;
        let element_end = cursor.position() + size;

        match id {
            element_id::TIMECODE => {
                cluster_timecode = read_uint(cursor, size as usize)?;
            }
            element_id::SIMPLE_BLOCK => {
                parse_simple_block(cursor, size as usize, cluster_timecode, info)?;
            }
            element_id::BLOCK_GROUP => {
                parse_block_group(cursor, element_end, cluster_timecode, info)?;
            }
            _ => {
                cursor.seek(SeekFrom::Start(element_end))?;
            }
        }
    }

    Ok(())
}

/// Parse SimpleBlock element: its key flag (bit 7 of the flags) says whether it is a key frame.
pub(super) fn parse_simple_block(
    cursor: &mut Cursor<&[u8]>,
    size: usize,
    cluster_timecode: u64,
    info: &mut MkvInfo,
) -> Result<(), BitvueError> {
    parse_block(cursor, size, cluster_timecode, BlockKind::Simple, info)
}

/// What says whether a block is a key frame, and how long it lasts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum BlockKind {
    /// A SimpleBlock: the key flag in its flags byte.
    Simple,
    /// A Block in a BlockGroup: a key frame when the group has no ReferenceBlock; the group's
    /// BlockDuration, in ticks, if it has one.
    Grouped {
        key_frame: bool,
        duration: Option<u64>,
    },
}

/// Lacing modes of the flags byte, bits 1-2 (RFC 9559 10.3); 0b11 is EBML lacing.
pub(super) const LACING_XIPH: u8 = 0b01;
pub(super) const LACING_FIXED: u8 = 0b10;

/// Parse a Block or SimpleBlock of `size` bytes: one sample per frame, a laced block giving one
/// per frame of its lace (Xiph, EBML or fixed-size lacing; it used to be one sample holding the
/// lace header and every frame, #892). Blocks of other tracks are skipped.
pub(super) fn parse_block(
    cursor: &mut Cursor<&[u8]>,
    size: usize,
    cluster_timecode: u64,
    kind: BlockKind,
    info: &mut MkvInfo,
) -> Result<(), BitvueError> {
    let start_pos = cursor.position();

    // Read track number (VINT)
    let track_number = read_vint(cursor)?;

    // Check if this is the video track
    if Some(track_number) != info.video_track_number {
        cursor.seek(SeekFrom::Start(start_pos + size as u64))?;
        return Ok(());
    }

    // Read timecode (16-bit signed integer)
    let mut timecode_bytes = [0u8; 2];
    cursor
        .read_exact(&mut timecode_bytes)
        .map_err(|_| BitvueError::UnexpectedEof(cursor.position()))?;
    let relative_timecode = i16::from_be_bytes(timecode_bytes) as i64;

    // Read flags (1 byte)
    let mut flags = [0u8; 1];
    cursor
        .read_exact(&mut flags)
        .map_err(|_| BitvueError::UnexpectedEof(cursor.position()))?;

    let (is_keyframe, block_duration) = match kind {
        BlockKind::Simple => ((flags[0] & 0x80) != 0, None),
        BlockKind::Grouped {
            key_frame,
            duration,
        } => (key_frame, duration),
    };

    // Calculate the size of what follows the header (lace header and frames)
    let header_size = cursor.position() - start_pos;
    let data_size = (size as u64).checked_sub(header_size).ok_or_else(|| {
        BitvueError::InvalidData(format!(
            "MKV block declares {size} bytes, less than its {header_size}-byte header"
        ))
    })?;
    // Do not allocate what the file cannot hold: `size` can be up to 2^28 - 1 (#269)
    let remaining = (cursor.get_ref().len() as u64).saturating_sub(cursor.position());
    if data_size > remaining {
        return Err(BitvueError::UnexpectedEof(cursor.position()));
    }

    let frame_sizes = lace_frame_sizes(cursor, (flags[0] >> 1) & 0b11, data_size)?;

    // Absolute timestamp: the cluster timecode is unsigned, the block's is a signed offset. Saturate
    // (a block before 0 is 0) instead of going through `i64`, which overflowed and wrapped timecodes
    // of 2^63 and up (#887).
    let timestamp = cluster_timecode.saturating_add_signed(relative_timecode);
    push_frames(
        cursor,
        &frame_sizes,
        timestamp,
        block_duration,
        is_keyframe,
        info,
    )
}

/// Read the frames of one block (`frame_sizes` from its lace header) into `info`: one sample per
/// frame, with its timestamp and key-frame state.
///
/// The frames of a lace share the block's duration (ffmpeg's matroskadec): frame i starts
/// `duration * i / laces` ticks after the block at `timestamp`; without a duration only the first
/// frame has a timestamp. The duration is `block_duration` (the BlockDuration), else the track's
/// DefaultDuration times the frame count.
pub(super) fn push_frames(
    cursor: &mut Cursor<&[u8]>,
    frame_sizes: &[u64],
    timestamp: u64,
    block_duration: Option<u64>,
    is_keyframe: bool,
    info: &mut MkvInfo,
) -> Result<(), BitvueError> {
    let laces = frame_sizes.len() as u128;
    let duration = block_duration.filter(|&d| d > 0).map_or_else(
        || {
            info.default_duration.map_or(0, |ns| {
                ns as u128 * laces / u128::from(info.timestamp_scale)
            })
        },
        u128::from,
    );

    for (i, &frame_size) in frame_sizes.iter().enumerate() {
        let mut frame_data = vec![0u8; frame_size as usize];
        cursor
            .read_exact(&mut frame_data)
            .map_err(|_| BitvueError::UnexpectedEof(cursor.position()))?;
        let frame_timestamp = if i == 0 {
            Some(timestamp)
        } else if duration > 0 {
            let offset = duration * i as u128 / laces;
            Some(timestamp.saturating_add(u64::try_from(offset).unwrap_or(u64::MAX)))
        } else {
            None
        };

        push_sample(&mut info.samples, frame_data, MKV_VIDEO)?;
        // Store frame number (1-indexed) as key frame if keyframe flag is set
        if is_keyframe {
            info.key_frames.push(info.sample_count as u32 + 1);
        }
        info.timestamps.push(frame_timestamp);
        info.sample_count += 1;
    }

    Ok(())
}

/// Reads the lace header of a block whose lace header and frames take `data_size` bytes, and
/// returns the size of each frame (one frame without lacing). The frame sizes add up to what
/// the lace header leaves of `data_size`; a lace header that does not fit, or sizes that do not
/// add up, are an error.
pub(super) fn lace_frame_sizes(
    cursor: &mut Cursor<&[u8]>,
    lacing: u8,
    data_size: u64,
) -> Result<Vec<u64>, BitvueError> {
    if lacing == 0 {
        return Ok(vec![data_size]);
    }
    let data_start = cursor.position();
    let mut count = [0u8; 1];
    cursor
        .read_exact(&mut count)
        .map_err(|_| BitvueError::UnexpectedEof(cursor.position()))?;
    let frames = usize::from(count[0]) + 1;

    let mut sizes = Vec::with_capacity(frames);
    match lacing {
        LACING_FIXED => {
            let left = data_size.checked_sub(1).ok_or_else(lace_overrun)?;
            if left % frames as u64 != 0 {
                return Err(BitvueError::InvalidData(format!(
                    "MKV fixed-size lace of {frames} frames over {left} bytes"
                )));
            }
            sizes.resize(frames, left / frames as u64);
            return Ok(sizes);
        }
        LACING_XIPH => read_xiph_lace_sizes(cursor, frames, &mut sizes)?,
        _ => read_ebml_lace_sizes(cursor, frames, &mut sizes)?,
    }
    let header = cursor.position() - data_start;
    let listed = sizes
        .iter()
        .try_fold(header, |sum, &s| sum.checked_add(s))
        .filter(|&sum| sum <= data_size)
        .ok_or_else(lace_overrun)?;
    sizes.push(data_size - listed);
    Ok(sizes)
}

/// Xiph lacing: the size of each frame but the last, each as a run of 255s plus a final byte
/// below 255 that are added up.
pub(super) fn read_xiph_lace_sizes(
    cursor: &mut Cursor<&[u8]>,
    frames: usize,
    sizes: &mut Vec<u64>,
) -> Result<(), BitvueError> {
    for _ in 1..frames {
        let mut size = 0u64;
        loop {
            let mut byte = [0u8; 1];
            cursor
                .read_exact(&mut byte)
                .map_err(|_| BitvueError::UnexpectedEof(cursor.position()))?;
            size += u64::from(byte[0]);
            if byte[0] != 255 {
                break;
            }
        }
        sizes.push(size);
    }
    Ok(())
}

/// EBML lacing: the first size as a VINT, each next one as a signed difference from the one
/// before (the VINT value minus 2^(7n-1) - 1 for an n-byte VINT). The first size is read even for
/// a lace of one frame, whose size is still what is left, as ffmpeg's matroskadec does.
pub(super) fn read_ebml_lace_sizes(
    cursor: &mut Cursor<&[u8]>,
    frames: usize,
    sizes: &mut Vec<u64>,
) -> Result<(), BitvueError> {
    let first = read_vint(cursor)?;
    if frames > 1 {
        sizes.push(first);
    }
    for _ in 2..frames {
        let (raw, length) = read_vint_with_len(cursor, 8)?;
        let bias = (1i128 << (7 * length - 1)) - 1;
        let previous = *sizes.last().expect("the first size was pushed") as i128;
        let size = previous + (i128::from(raw) - bias);
        sizes.push(
            u64::try_from(size).map_err(|_| {
                BitvueError::InvalidData(format!("MKV EBML lace frame size {size}"))
            })?,
        );
    }
    Ok(())
}

pub(super) fn lace_overrun() -> BitvueError {
    BitvueError::InvalidData("MKV lace frame sizes run past the block".to_string())
}

/// Parse BlockGroup element: its Block, with the key-frame state and duration the group gives
/// it (children may come in any order, so the Block is read after the rest).
pub(super) fn parse_block_group(
    cursor: &mut Cursor<&[u8]>,
    group_end: u64,
    cluster_timecode: u64,
    info: &mut MkvInfo,
) -> Result<(), BitvueError> {
    let mut children = ChildCount::new("BlockGroup");
    let mut block = None;
    let mut has_reference = false;
    let mut duration = None;

    while cursor.position() < group_end {
        children.next()?;
        let (id, size, element_end) = read_element_header(cursor)?;

        match id {
            element_id::BLOCK if block.is_none() => block = Some((cursor.position(), size)),
            element_id::REFERENCE_BLOCK => has_reference = true,
            element_id::BLOCK_DURATION => duration = Some(read_uint(cursor, size as usize)?),
            _ => {}
        }
        cursor.seek(SeekFrom::Start(element_end))?;
    }

    if let Some((at, size)) = block {
        cursor.seek(SeekFrom::Start(at))?;
        let kind = BlockKind::Grouped {
            key_frame: !has_reference,
            duration,
        };
        parse_block(cursor, size as usize, cluster_timecode, kind, info)?;
        cursor.seek(SeekFrom::Start(group_end))?;
    }

    Ok(())
}
