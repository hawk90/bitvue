//! Segment `Info` (`TimestampScale`) and `Tracks`/`TrackEntry`: the video track's number, codec
//! and default duration.

use super::ebml::{element_id, read_element_id, read_element_size, read_string, read_uint};
use super::MkvInfo;
use bitvue_engine::BitvueError;
use std::io::{Cursor, Seek, SeekFrom};

/// Parse the Segment Info element: only `TimestampScale` is read (0 is invalid and ignored).
pub(super) fn parse_info(
    cursor: &mut Cursor<&[u8]>,
    info_end: u64,
    info: &mut MkvInfo,
) -> Result<(), BitvueError> {
    while cursor.position() < info_end {
        let id = read_element_id(cursor)?;
        let size = read_element_size(cursor)?;
        let element_end = cursor.position() + size;
        if id == element_id::TIMESTAMP_SCALE {
            let scale = read_uint(cursor, size as usize)?;
            if scale > 0 {
                info.timestamp_scale = scale;
            }
        }
        cursor.seek(SeekFrom::Start(element_end))?;
    }
    Ok(())
}

/// Parse Tracks element
pub(super) fn parse_tracks(
    cursor: &mut Cursor<&[u8]>,
    tracks_end: u64,
    info: &mut MkvInfo,
) -> Result<(), BitvueError> {
    const MAX_ELEMENTS_PER_LEVEL: usize = 10_000;
    let mut element_count = 0;

    while cursor.position() < tracks_end {
        if element_count >= MAX_ELEMENTS_PER_LEVEL {
            return Err(BitvueError::InvalidData(
                "Tracks element count exceeded maximum".to_string(),
            ));
        }
        element_count += 1;
        let id = read_element_id(cursor)?;
        let size = read_element_size(cursor)?;
        let element_end = cursor.position() + size;

        if id == element_id::TRACK_ENTRY {
            parse_track_entry(cursor, element_end, info)?;
        } else {
            cursor.seek(SeekFrom::Start(element_end))?;
        }
    }

    Ok(())
}

/// Parse TrackEntry element
pub(super) fn parse_track_entry(
    cursor: &mut Cursor<&[u8]>,
    entry_end: u64,
    info: &mut MkvInfo,
) -> Result<(), BitvueError> {
    let mut track_number = None;
    let mut track_type = None;
    let mut codec_id = None;
    let mut default_duration = None;

    const MAX_ELEMENTS_PER_LEVEL: usize = 10_000;
    let mut element_count = 0;

    while cursor.position() < entry_end {
        if element_count >= MAX_ELEMENTS_PER_LEVEL {
            return Err(BitvueError::InvalidData(
                "TrackEntry element count exceeded maximum".to_string(),
            ));
        }
        element_count += 1;
        let id = read_element_id(cursor)?;
        let size = read_element_size(cursor)?;
        let element_end = cursor.position() + size;

        match id {
            element_id::TRACK_NUMBER => {
                track_number = Some(read_uint(cursor, size as usize)?);
            }
            element_id::TRACK_TYPE => {
                track_type = Some(read_uint(cursor, size as usize)?);
            }
            element_id::CODEC_ID => {
                codec_id = Some(read_string(cursor, size as usize)?);
            }
            element_id::DEFAULT_DURATION => {
                default_duration = Some(read_uint(cursor, size as usize)?);
            }
            _ => {
                cursor.seek(SeekFrom::Start(element_end))?;
            }
        }
    }

    // Track type 1 = video; the first one with a number is the video track.
    if track_type == Some(1) && track_number.is_some() && info.video_track_number.is_none() {
        info.video_track_number = track_number;
        info.codec_id = codec_id;
        info.default_duration = default_duration.filter(|&d| d > 0);
    }

    Ok(())
}
