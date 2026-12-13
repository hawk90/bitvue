//! Sample table (`stbl`): `stsd`, `stsc`, `stco`/`co64`, `stsz`, `stts`, `ctts`, `stss`, and the
//! per-sample offsets and timestamps derived from them.

use super::box_header::{read_box_type, read_u32, read_u64, read_u8, BoxHeader};
use super::{Mp4Info, MAX_BOX_DEPTH, MAX_ENTRY_COUNT, MAX_TOTAL_SAMPLES};
use bitvue_engine::BitvueError;
use std::io::{Cursor, Seek, SeekFrom};

/// Parse stbl (Sample Table) box
pub(super) fn parse_stbl(
    cursor: &mut Cursor<&[u8]>,
    header: &BoxHeader,
    info: &mut Mp4Info,
    depth: u8,
) -> Result<(), BitvueError> {
    // SECURITY: Check box nesting depth to prevent stack overflow
    if depth >= MAX_BOX_DEPTH {
        return Err(BitvueError::InvalidData(format!(
            "MP4 box depth {} exceeds maximum {}",
            depth, MAX_BOX_DEPTH
        )));
    }
    let child_depth = depth + 1;
    let box_end = header
        .data_offset
        .checked_add(header.data_size())
        .ok_or_else(|| BitvueError::InvalidData("MP4 child box end offset overflow".to_string()))?;

    while cursor.position() < box_end {
        let child_header = BoxHeader::parse(cursor)?;
        let child_end = child_header
            .data_offset
            .checked_add(child_header.data_size())
            .ok_or_else(|| {
                BitvueError::InvalidData("MP4 child box end offset overflow".to_string())
            })?;

        match &child_header.box_type {
            b"stsd" => {
                // Sample description (codec information) - may have nested boxes
                parse_stsd(cursor, &child_header, info, child_depth)?;
            }
            b"stts" => {
                // Sample time to sample (durations) - leaf parser
                parse_stts(cursor, &child_header, info)?;
            }
            b"stco" => {
                // Sample chunk offsets (32-bit) - leaf parser
                parse_stco(cursor, &child_header, info)?;
            }
            b"co64" => {
                // Sample chunk offsets (64-bit) - leaf parser
                parse_co64(cursor, &child_header, info)?;
            }
            b"stsz" => {
                // Sample sizes - leaf parser
                parse_stsz(cursor, &child_header, info)?;
            }
            b"ctts" => {
                // Composition time to sample (for PTS) - leaf parser
                parse_ctts(cursor, &child_header, info)?;
            }
            b"stss" => {
                // Sync sample table (key frames) - leaf parser
                parse_stss(cursor, &child_header, info)?;
            }
            b"stsc" => {
                // Sample-to-chunk runs - leaf parser
                parse_stsc(cursor, &child_header, info)?;
            }
            _ => {}
        }

        cursor.seek(SeekFrom::Start(child_end))?;
    }

    // The per-sample offsets and timestamps derived from these tables are computed once for the
    // whole track, in `parse_trak`: a track may hold several `stbl` boxes (#888).
    Ok(())
}

/// Per-sample file offsets, DTS and PTS from the track's sample tables.
pub(super) fn derive_sample_tables(info: &mut Mp4Info) -> Result<(), BitvueError> {
    // Per-sample file offsets from chunk offsets + stsc + sizes
    resolve_sample_offsets(info)?;

    // Calculate timestamps from durations
    calculate_timestamps(info);

    // Calculate presentation timestamps (PTS = DTS + composition_offset)
    calculate_presentation_timestamps(info);
    Ok(())
}

/// Parse stsd (Sample Description) box
pub(super) fn parse_stsd(
    cursor: &mut Cursor<&[u8]>,
    _header: &BoxHeader,
    info: &mut Mp4Info,
    _depth: u8, // Depth parameter for future nesting support
) -> Result<(), BitvueError> {
    cursor.seek(SeekFrom::Current(4))?; // version + flags

    let entry_count = read_u32(cursor)?;

    // Validate entry count to prevent DoS via massive allocations
    if entry_count > MAX_ENTRY_COUNT {
        return Err(BitvueError::InvalidData(format!(
            "Entry count {} exceeds maximum allowed {}",
            entry_count, MAX_ENTRY_COUNT
        )));
    }

    if entry_count > 0 {
        // Parse first sample entry
        let _entry_size = read_u32(cursor)?; // Size of sample entry
        let codec = read_box_type(cursor)?; // Codec fourcc (e.g. 'av01', 'avc1', 'hev1')

        info.codec = Some(String::from_utf8_lossy(&codec).to_string());

        // We don't need to parse the rest of the sample entry for now
        // Just need to know the codec type
    }

    Ok(())
}

/// Parse stsc (Sample To Chunk) box
pub(super) fn parse_stsc(
    cursor: &mut Cursor<&[u8]>,
    _header: &BoxHeader,
    info: &mut Mp4Info,
) -> Result<(), BitvueError> {
    cursor.seek(SeekFrom::Current(4))?; // version + flags

    let entry_count = read_u32(cursor)?;
    if entry_count > MAX_ENTRY_COUNT {
        return Err(BitvueError::InvalidData(format!(
            "Entry count {} exceeds maximum allowed {}",
            entry_count, MAX_ENTRY_COUNT
        )));
    }

    for _ in 0..entry_count {
        let first_chunk = read_u32(cursor)?;
        let samples_per_chunk = read_u32(cursor)?;
        let _sample_description_index = read_u32(cursor)?;
        info.sample_to_chunk.push((first_chunk, samples_per_chunk));
    }

    Ok(())
}

/// Fill `sample_offsets` (one file offset per sample, sample order) from the chunk offsets, the
/// `stsc` runs and the sample sizes. Samples of one chunk follow each other from the chunk offset;
/// a track interleaved with others (audio + video) has many chunks.
///
/// Without an `stsc` box (not valid in a real file) the older reading is kept: one sample per chunk
/// when the counts match, otherwise all samples back to back from the first chunk.
pub(super) fn resolve_sample_offsets(info: &mut Mp4Info) -> Result<(), BitvueError> {
    info.sample_offsets.clear();
    if info.chunk_offsets.is_empty() || info.sample_sizes.is_empty() {
        return Ok(());
    }
    let overflow = || BitvueError::InvalidData("Sample offset overflows".to_string());

    if info.sample_to_chunk.is_empty() {
        if info.chunk_offsets.len() == info.sample_sizes.len() {
            info.sample_offsets = info.chunk_offsets.clone();
        } else {
            let mut at = info.chunk_offsets[0];
            for &size in &info.sample_sizes {
                info.sample_offsets.push(at);
                at = at.checked_add(size as u64).ok_or_else(overflow)?;
            }
        }
        return Ok(());
    }

    let runs = &info.sample_to_chunk;
    if runs[0].0 != 1 || runs.windows(2).any(|w| w[1].0 <= w[0].0) {
        return Err(BitvueError::InvalidData(
            "stsc first_chunk values must start at 1 and increase".to_string(),
        ));
    }

    let total = info.sample_sizes.len();
    let mut sample = 0usize;
    for (chunk_index, &chunk_offset) in info.chunk_offsets.iter().enumerate() {
        if sample == total {
            break;
        }
        let chunk_number = chunk_index as u64 + 1;
        // The run in force for this chunk is the last one starting at or before it.
        let run = runs.partition_point(|&(first, _)| first as u64 <= chunk_number) - 1;
        let mut at = chunk_offset;
        for _ in 0..runs[run].1 {
            if sample == total {
                break;
            }
            info.sample_offsets.push(at);
            at = at
                .checked_add(info.sample_sizes[sample] as u64)
                .ok_or_else(overflow)?;
            sample += 1;
        }
    }

    if sample != total {
        return Err(BitvueError::InvalidData(format!(
            "stsc and the chunk offsets describe {} samples but stsz has {}",
            sample, total
        )));
    }
    Ok(())
}

/// Parse stco (Chunk Offset) box
pub(super) fn parse_stco(
    cursor: &mut Cursor<&[u8]>,
    _header: &BoxHeader,
    info: &mut Mp4Info,
) -> Result<(), BitvueError> {
    let _version = read_u8(cursor)?;
    cursor.seek(SeekFrom::Current(3))?; // flags

    let entry_count = read_u32(cursor)?;

    // Validate entry count to prevent DoS via massive allocations
    if entry_count > MAX_ENTRY_COUNT {
        return Err(BitvueError::InvalidData(format!(
            "Entry count {} exceeds maximum allowed {}",
            entry_count, MAX_ENTRY_COUNT
        )));
    }

    for _ in 0..entry_count {
        let offset = read_u32(cursor)? as u64;
        info.chunk_offsets.push(offset);
    }

    Ok(())
}

/// Parse co64 (Chunk Offset 64) box
pub(super) fn parse_co64(
    cursor: &mut Cursor<&[u8]>,
    _header: &BoxHeader,
    info: &mut Mp4Info,
) -> Result<(), BitvueError> {
    cursor.seek(SeekFrom::Current(4))?; // version + flags

    let entry_count = read_u32(cursor)?;

    // Validate entry count to prevent DoS via massive allocations
    if entry_count > MAX_ENTRY_COUNT {
        return Err(BitvueError::InvalidData(format!(
            "Entry count {} exceeds maximum allowed {}",
            entry_count, MAX_ENTRY_COUNT
        )));
    }

    for _ in 0..entry_count {
        let offset = read_u64(cursor)?;
        info.chunk_offsets.push(offset);
    }

    Ok(())
}

/// Parse stsz (Sample Size) box
pub(super) fn parse_stsz(
    cursor: &mut Cursor<&[u8]>,
    _header: &BoxHeader,
    info: &mut Mp4Info,
) -> Result<(), BitvueError> {
    cursor.seek(SeekFrom::Current(4))?; // version + flags

    let sample_size = read_u32(cursor)?;
    let sample_count = read_u32(cursor)?;

    // In fixed-size mode 20 bytes ask for `sample_count` entries, so the count is bounded by the
    // per-track sample limit, across every `stsz` box of the track (#888).
    let total = info
        .sample_sizes
        .len()
        .saturating_add(sample_count as usize);
    if total > MAX_TOTAL_SAMPLES {
        return Err(BitvueError::InvalidData(format!(
            "Sample count {} exceeds maximum {}",
            total, MAX_TOTAL_SAMPLES
        )));
    }

    info.sample_sizes.reserve(sample_count as usize);
    if sample_size == 0 {
        // Variable sample sizes
        for _ in 0..sample_count {
            let size = read_u32(cursor)?;
            info.sample_sizes.push(size);
        }
    } else {
        // Fixed sample size - still need to fill the vector
        info.sample_sizes.resize(total, sample_size);
    }
    info.sample_count = info.sample_sizes.len();

    Ok(())
}

/// Parse stts (Sample Time to Sample) box
pub(super) fn parse_stts(
    cursor: &mut Cursor<&[u8]>,
    _header: &BoxHeader,
    info: &mut Mp4Info,
) -> Result<(), BitvueError> {
    cursor.seek(SeekFrom::Current(4))?; // version + flags

    let entry_count = read_u32(cursor)?;

    // Validate entry count to prevent DoS via massive allocations
    if entry_count > MAX_ENTRY_COUNT {
        return Err(BitvueError::InvalidData(format!(
            "Entry count {} exceeds maximum allowed {}",
            entry_count, MAX_ENTRY_COUNT
        )));
    }

    for _ in 0..entry_count {
        let sample_count = read_u32(cursor)?;
        let sample_delta = read_u32(cursor)?;

        // An entry is a run length: one entry may rightly cover the whole track (a constant frame
        // rate), so there is no cap per entry, but the running total across every `stts` box of
        // the track is bounded by the per-track sample limit (#888).
        let total = info
            .sample_durations
            .len()
            .saturating_add(sample_count as usize);
        if total > MAX_TOTAL_SAMPLES {
            return Err(BitvueError::InvalidData(format!(
                "Total sample count {} exceeds maximum allowed {}",
                total, MAX_TOTAL_SAMPLES
            )));
        }
        info.sample_durations.resize(total, sample_delta);
    }

    Ok(())
}

/// Parse ctts (Composition Time to Sample) box
pub(super) fn parse_ctts(
    cursor: &mut Cursor<&[u8]>,
    _header: &BoxHeader,
    info: &mut Mp4Info,
) -> Result<(), BitvueError> {
    let version = read_u8(cursor)?;
    cursor.seek(SeekFrom::Current(3))?; // flags

    let entry_count = read_u32(cursor)?;

    // Validate entry count to prevent DoS via massive allocations
    if entry_count > MAX_ENTRY_COUNT {
        return Err(BitvueError::InvalidData(format!(
            "Entry count {} exceeds maximum allowed {}",
            entry_count, MAX_ENTRY_COUNT
        )));
    }

    for _ in 0..entry_count {
        let sample_count = read_u32(cursor)?;

        let sample_offset = if version == 1 {
            // Version 1: signed 32-bit offset
            let raw = read_u32(cursor)?;
            raw as i32
        } else {
            // Version 0: unsigned 32-bit offset (treated as signed)
            let raw = read_u32(cursor)?;
            raw as i32
        };

        // An entry is a run length: a `u32` here can ask for 4 billion offsets (16 GB) from a few
        // bytes of file. Bound the running total, across every `ctts` box, by the same limit the
        // sample tables use. A cap per entry would be wrong: a stream whose samples all share one
        // offset is a single legitimate entry as long as the whole track.
        let total = info
            .composition_offsets
            .len()
            .saturating_add(sample_count as usize);
        if total > MAX_TOTAL_SAMPLES {
            return Err(BitvueError::InvalidData(format!(
                "ctts sample count {} exceeds maximum allowed {}",
                total, MAX_TOTAL_SAMPLES
            )));
        }
        info.composition_offsets.resize(total, sample_offset);
    }

    Ok(())
}

/// Parse stss (Sync Sample) box
pub(super) fn parse_stss(
    cursor: &mut Cursor<&[u8]>,
    _header: &BoxHeader,
    info: &mut Mp4Info,
) -> Result<(), BitvueError> {
    cursor.seek(SeekFrom::Current(4))?; // version + flags

    let entry_count = read_u32(cursor)?;

    // Validate entry count to prevent DoS via massive allocations
    if entry_count > MAX_ENTRY_COUNT {
        return Err(BitvueError::InvalidData(format!(
            "Entry count {} exceeds maximum allowed {}",
            entry_count, MAX_ENTRY_COUNT
        )));
    }

    for _ in 0..entry_count {
        let sample_number = read_u32(cursor)?;
        info.key_frames.push(sample_number);
    }

    Ok(())
}

/// Calculate timestamps from durations
pub(super) fn calculate_timestamps(info: &mut Mp4Info) {
    let mut timestamp = 0u64;

    for duration in &info.sample_durations {
        info.timestamps.push(timestamp);
        timestamp += *duration as u64;
    }
}

/// PTS = DTS + composition offset, saturating at 0 and `u64::MAX` (`i32::MIN` included: it is a
/// plain negative offset, not a value to negate).
pub(super) fn pts_from_dts(dts: u64, composition_offset: i32) -> u64 {
    dts.saturating_add_signed(composition_offset as i64)
}

/// Calculate presentation timestamps (PTS = DTS + composition_offset)
pub(super) fn calculate_presentation_timestamps(info: &mut Mp4Info) {
    // If no composition offsets, PTS = DTS
    if info.composition_offsets.is_empty() {
        info.presentation_timestamps = info.timestamps.clone();
        return;
    }

    // Calculate PTS for each sample
    for (i, &dts) in info.timestamps.iter().enumerate() {
        let offset = info.composition_offsets.get(i).copied().unwrap_or(0);
        info.presentation_timestamps.push(pts_from_dts(dts, offset));
    }
}
