//! Fragmented MP4: `mvex`/`trex` defaults and the `moof`/`traf`/`tfhd`/`tfdt`/`trun` samples.

use super::box_header::{read_u32, read_u64, read_u8, BoxHeader};
use super::sample_table::pts_from_dts;
use super::{Mp4Info, MAX_TOTAL_SAMPLES};
use bitvue_engine::BitvueError;
use std::io::{Cursor, Seek, SeekFrom};

/// `trex` defaults of one track (`mvex`), used by fragments that do not carry their own
#[derive(Debug, Clone, Copy)]
pub(super) struct Trex {
    track_id: u32,
    duration: u32,
    size: u32,
    flags: u32,
}

/// Parse mvex (Movie Extends): collect the `trex` boxes
pub(super) fn parse_mvex(
    cursor: &mut Cursor<&[u8]>,
    header: &BoxHeader,
    trex: &mut Vec<Trex>,
) -> Result<(), BitvueError> {
    let box_end = header
        .data_offset
        .checked_add(header.data_size())
        .ok_or_else(|| BitvueError::InvalidData("MP4 child box end offset overflow".to_string()))?;
    while cursor.position() < box_end {
        let child = BoxHeader::parse(cursor)?;
        let child_end = child
            .data_offset
            .checked_add(child.data_size())
            .ok_or_else(|| {
                BitvueError::InvalidData("MP4 child box end offset overflow".to_string())
            })?;
        if &child.box_type == b"trex" {
            cursor.seek(SeekFrom::Current(4))?; // version + flags
            let track_id = read_u32(cursor)?;
            let _sample_description_index = read_u32(cursor)?;
            trex.push(Trex {
                track_id,
                duration: read_u32(cursor)?,
                size: read_u32(cursor)?,
                flags: read_u32(cursor)?,
            });
        }
        cursor.seek(SeekFrom::Start(child_end))?;
    }
    Ok(())
}

/// `tfhd` fields a following `trun` needs
pub(super) struct Tfhd {
    track_id: u32,
    base_data_offset: Option<u64>,
    duration: Option<u32>,
    size: Option<u32>,
    flags: Option<u32>,
}

/// Sample flags: bit 16 is `sample_is_non_sync_sample`
pub(super) const SAMPLE_IS_NON_SYNC: u32 = 0x0001_0000;

/// Parse moof (Movie Fragment): append the samples of the chosen track to `info`
pub(super) fn parse_moof(
    cursor: &mut Cursor<&[u8]>,
    header: &BoxHeader,
    info: &mut Mp4Info,
    trex: &[Trex],
) -> Result<(), BitvueError> {
    let moof_start = header.data_offset - header.header_size;
    let box_end = header
        .data_offset
        .checked_add(header.data_size())
        .ok_or_else(|| BitvueError::InvalidData("MP4 child box end offset overflow".to_string()))?;
    while cursor.position() < box_end {
        let child = BoxHeader::parse(cursor)?;
        let child_end = child
            .data_offset
            .checked_add(child.data_size())
            .ok_or_else(|| {
                BitvueError::InvalidData("MP4 child box end offset overflow".to_string())
            })?;
        if &child.box_type == b"traf" {
            parse_traf(cursor, &child, info, trex, moof_start)?;
        }
        cursor.seek(SeekFrom::Start(child_end))?;
    }
    Ok(())
}

/// Parse traf (Track Fragment): `tfhd`, optional `tfdt`, then one or more `trun`
pub(super) fn parse_traf(
    cursor: &mut Cursor<&[u8]>,
    header: &BoxHeader,
    info: &mut Mp4Info,
    trex: &[Trex],
    moof_start: u64,
) -> Result<(), BitvueError> {
    let box_end = header
        .data_offset
        .checked_add(header.data_size())
        .ok_or_else(|| BitvueError::InvalidData("MP4 child box end offset overflow".to_string()))?;

    let mut tfhd: Option<Tfhd> = None;
    // Decode time continues from the previous sample unless a tfdt says otherwise.
    let mut dts = match (info.timestamps.last(), info.sample_durations.last()) {
        (Some(&t), Some(&d)) => t.saturating_add(d as u64),
        _ => 0,
    };
    // Where the next trun without a data_offset starts: right after the previous trun's data.
    let mut running: Option<u64> = None;

    while cursor.position() < box_end {
        let child = BoxHeader::parse(cursor)?;
        let child_end = child
            .data_offset
            .checked_add(child.data_size())
            .ok_or_else(|| {
                BitvueError::InvalidData("MP4 child box end offset overflow".to_string())
            })?;
        match &child.box_type {
            b"tfhd" => {
                let v = read_u32(cursor)?;
                let flags = v & 0x00FF_FFFF;
                let track_id = read_u32(cursor)?;
                // Fragments of other tracks (audio) are not ours.
                if info.track_id.is_some_and(|id| id != track_id) {
                    return Ok(());
                }
                let base_data_offset = if flags & 0x01 != 0 {
                    Some(read_u64(cursor)?)
                } else {
                    None
                };
                if flags & 0x02 != 0 {
                    let _sample_description_index = read_u32(cursor)?;
                }
                let defaults = trex.iter().find(|t| t.track_id == track_id);
                let mut field =
                    |bit: u32, fallback: Option<u32>| -> Result<Option<u32>, BitvueError> {
                        if flags & bit != 0 {
                            Ok(Some(read_u32(cursor)?))
                        } else {
                            Ok(fallback)
                        }
                    };
                let duration = field(0x08, defaults.map(|t| t.duration))?;
                let size = field(0x10, defaults.map(|t| t.size))?;
                let sample_flags = field(0x20, defaults.map(|t| t.flags))?;
                tfhd = Some(Tfhd {
                    track_id,
                    base_data_offset,
                    duration,
                    size,
                    flags: sample_flags,
                });
            }
            b"tfdt" => {
                let version = read_u8(cursor)?;
                cursor.seek(SeekFrom::Current(3))?;
                dts = if version == 1 {
                    read_u64(cursor)?
                } else {
                    read_u32(cursor)? as u64
                };
            }
            b"trun" => {
                let tfhd = tfhd.as_ref().ok_or_else(|| {
                    BitvueError::InvalidData("trun before tfhd in traf".to_string())
                })?;
                // Without default-base-is-moof or a base_data_offset the base is the start of
                // the moof (the first traf's rule; also what ffmpeg assumes for later ones).
                let base = tfhd.base_data_offset.unwrap_or(moof_start);
                parse_trun(cursor, info, tfhd, base, &mut running, &mut dts)?;
            }
            _ => {}
        }
        cursor.seek(SeekFrom::Start(child_end))?;
    }
    if info.track_id.is_none() {
        if let Some(t) = &tfhd {
            info.track_id = Some(t.track_id);
        }
    }
    Ok(())
}

/// Parse trun (Track Run): append its samples to `info`
pub(super) fn parse_trun(
    cursor: &mut Cursor<&[u8]>,
    info: &mut Mp4Info,
    tfhd: &Tfhd,
    base: u64,
    running: &mut Option<u64>,
    dts: &mut u64,
) -> Result<(), BitvueError> {
    let v = read_u32(cursor)?;
    let flags = v & 0x00FF_FFFF;
    let count = read_u32(cursor)? as usize;
    if info.sample_sizes.len().saturating_add(count) > MAX_TOTAL_SAMPLES {
        return Err(BitvueError::InvalidData(format!(
            "Sample count exceeds maximum allowed {}",
            MAX_TOTAL_SAMPLES
        )));
    }
    let data_offset = if flags & 0x001 != 0 {
        Some(read_u32(cursor)? as i32)
    } else {
        None
    };
    let first_sample_flags = if flags & 0x004 != 0 {
        Some(read_u32(cursor)?)
    } else {
        None
    };

    let overflow = || BitvueError::InvalidData("trun sample offset overflows".to_string());
    let mut at = match data_offset {
        Some(d) => u64::try_from(base as i128 + d as i128).map_err(|_| overflow())?,
        None => running.unwrap_or(base),
    };

    // Earlier samples may have no composition offsets recorded; keep the vectors aligned.
    info.composition_offsets.resize(info.sample_sizes.len(), 0);

    for i in 0..count {
        let duration = if flags & 0x100 != 0 {
            read_u32(cursor)?
        } else {
            tfhd.duration.unwrap_or(0)
        };
        let size = if flags & 0x200 != 0 {
            read_u32(cursor)?
        } else {
            tfhd.size.ok_or_else(|| {
                BitvueError::InvalidData("trun sample has no size (no tfhd/trex default)".into())
            })?
        };
        let sample_flags = if flags & 0x400 != 0 {
            // (the spec forbids combining this with first_sample_flags; per-sample wins)
            read_u32(cursor)?
        } else if i == 0 && first_sample_flags.is_some() {
            first_sample_flags.unwrap_or(0)
        } else {
            tfhd.flags.unwrap_or(0)
        };
        let composition = if flags & 0x800 != 0 {
            read_u32(cursor)? as i32
        } else {
            0
        };

        info.sample_offsets.push(at);
        info.sample_sizes.push(size);
        info.sample_durations.push(duration);
        info.timestamps.push(*dts);
        info.composition_offsets.push(composition);
        info.presentation_timestamps
            .push(pts_from_dts(*dts, composition));
        if sample_flags & SAMPLE_IS_NON_SYNC == 0 {
            info.key_frames.push(info.sample_sizes.len() as u32); // 1-based
        }
        at = at.checked_add(size as u64).ok_or_else(overflow)?;
        *dts = dts.saturating_add(duration as u64);
    }
    *running = Some(at);
    info.sample_count = info.sample_sizes.len();
    Ok(())
}
