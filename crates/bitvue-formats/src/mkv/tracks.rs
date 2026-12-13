//! Segment `Info` (`TimestampScale`) and `Tracks`/`TrackEntry`: the video track's number, codec
//! and default duration.

use super::ebml::{element_id, read_element_header, read_string, read_uint, ChildCount};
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
        let (id, size, element_end) = read_element_header(cursor)?;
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
    let mut children = ChildCount::new("Tracks");

    while cursor.position() < tracks_end {
        children.next()?;
        let (id, _, element_end) = read_element_header(cursor)?;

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

    let mut children = ChildCount::new("TrackEntry");

    while cursor.position() < entry_end {
        children.next()?;
        let (id, size, element_end) = read_element_header(cursor)?;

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
