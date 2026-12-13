//! `moov` and the track boxes down to the sample table: `trak`, `tkhd`, `mdia`, `mdhd`, `minf`.

use super::box_header::{check_depth, for_each_child, read_box_type, read_u32, read_u8, BoxHeader};
use super::fragment::{parse_mvex, Trex};
use super::sample_table::{derive_sample_tables, parse_stbl};
use super::Mp4Info;
use bitvue_engine::BitvueError;
use std::io::{Cursor, Seek, SeekFrom};

/// Parse moov (Movie) box
pub(super) fn parse_moov(
    cursor: &mut Cursor<&[u8]>,
    header: &BoxHeader,
    info: &mut Mp4Info,
    trex: &mut Vec<Trex>,
    data: &[u8],
    depth: u8,
) -> Result<(), BitvueError> {
    // SECURITY: Check box nesting depth to prevent stack overflow
    let child_depth = check_depth(depth)?;
    let box_end = header.end()?;

    // Keep one track: the first video track; failing that a track without a handler box (minimal
    // files), then the first track of any kind so that the codec check can name what was found.
    // Only the best track so far is held: each track may expand to the per-track sample limit, so
    // keeping every track multiplied that limit by the track count (#888).
    let rank = |t: &Mp4Info| match t.handler_type.as_deref() {
        Some("vide") => 0,
        None => 1,
        Some(_) => 2,
    };
    let mut chosen: Option<Mp4Info> = None;

    // Parse child boxes
    for_each_child(cursor, box_end, |cursor, child_header| {
        match &child_header.box_type {
            b"trak" => {
                // Track box: parsed on its own so that one track's tables never mix with another's
                let mut track = Mp4Info::default();
                parse_trak(cursor, child_header, &mut track, data, child_depth)?;
                if chosen.as_ref().is_none_or(|c| rank(&track) < rank(c)) {
                    chosen = Some(track);
                }
            }
            b"mvex" => {
                // Movie extends: per-track defaults for the fragments that follow
                parse_mvex(cursor, child_header, trex)?;
            }
            _ => {
                // Skip other boxes
            }
        }
        Ok(())
    })?;

    if let Some(track) = chosen {
        let (brand, compatible_brands) = (
            info.brand.take(),
            std::mem::take(&mut info.compatible_brands),
        );
        *info = track;
        info.brand = brand;
        info.compatible_brands = compatible_brands;
    }

    Ok(())
}

/// Parse trak (Track) box
pub(super) fn parse_trak(
    cursor: &mut Cursor<&[u8]>,
    header: &BoxHeader,
    info: &mut Mp4Info,
    data: &[u8],
    depth: u8,
) -> Result<(), BitvueError> {
    // SECURITY: Check box nesting depth to prevent stack overflow
    let child_depth = check_depth(depth)?;
    let box_end = header.end()?;

    for_each_child(cursor, box_end, |cursor, child_header| {
        if &child_header.box_type == b"mdia" {
            // Media box
            parse_mdia(cursor, child_header, info, data, child_depth)?;
        } else if &child_header.box_type == b"tkhd" {
            // Track header: version/flags (4), then creation + modification time (8 or 16)
            let version = read_u8(cursor)?;
            cursor.seek(SeekFrom::Current(if version == 1 { 19 } else { 11 }))?;
            info.track_id = Some(read_u32(cursor)?);
        }
        Ok(())
    })?;

    derive_sample_tables(info)
}

/// Parse mdia (Media) box
pub(super) fn parse_mdia(
    cursor: &mut Cursor<&[u8]>,
    header: &BoxHeader,
    info: &mut Mp4Info,
    data: &[u8],
    depth: u8,
) -> Result<(), BitvueError> {
    // SECURITY: Check box nesting depth to prevent stack overflow
    let child_depth = check_depth(depth)?;
    let box_end = header.end()?;

    for_each_child(cursor, box_end, |cursor, child_header| {
        match &child_header.box_type {
            b"mdhd" => {
                // Media header - contains timescale
                parse_mdhd(cursor, child_header, info)?;
            }
            b"hdlr" => {
                // Handler: version/flags (4), pre_defined (4), handler_type (4)
                cursor.seek(SeekFrom::Current(8))?;
                let handler = read_box_type(cursor)?;
                info.handler_type = Some(String::from_utf8_lossy(&handler).into_owned());
            }
            b"minf" => {
                // Media information box
                parse_minf(cursor, child_header, info, data, child_depth)?;
            }
            _ => {}
        }
        Ok(())
    })?;

    Ok(())
}

/// Parse minf (Media Information) box
pub(super) fn parse_minf(
    cursor: &mut Cursor<&[u8]>,
    header: &BoxHeader,
    info: &mut Mp4Info,
    _data: &[u8],
    depth: u8,
) -> Result<(), BitvueError> {
    // SECURITY: Check box nesting depth to prevent stack overflow
    let child_depth = check_depth(depth)?;
    let box_end = header.end()?;

    for_each_child(cursor, box_end, |cursor, child_header| {
        if &child_header.box_type == b"stbl" {
            // Sample table box
            parse_stbl(cursor, child_header, info, child_depth)?;
        }
        Ok(())
    })?;

    Ok(())
}

/// Parse mdhd (Media Header) box
pub(super) fn parse_mdhd(
    cursor: &mut Cursor<&[u8]>,
    _header: &BoxHeader,
    info: &mut Mp4Info,
) -> Result<(), BitvueError> {
    let version = read_u8(cursor)?;
    cursor.seek(SeekFrom::Current(3))?; // flags

    if version == 1 {
        // Version 1: 64-bit values
        cursor.seek(SeekFrom::Current(16))?; // creation_time + modification_time
        info.timescale = read_u32(cursor)?;
    } else {
        // Version 0: 32-bit values
        cursor.seek(SeekFrom::Current(8))?; // creation_time + modification_time
        info.timescale = read_u32(cursor)?;
    }

    Ok(())
}
