//! Box header and the big-endian field readers every box parser uses.

use super::MAX_BOX_DEPTH;
use bitvue_engine::BitvueError;
use std::io::{Cursor, Read, Seek, SeekFrom};
use std::ops::ControlFlow;

/// Read `N` bytes, or fail with the position where the data ran out
fn read_array<const N: usize>(cursor: &mut Cursor<&[u8]>) -> Result<[u8; N], BitvueError> {
    let mut buf = [0u8; N];
    cursor
        .read_exact(&mut buf)
        .map_err(|_| BitvueError::UnexpectedEof(cursor.position()))?;
    Ok(buf)
}

/// Read a single byte
pub(super) fn read_u8(cursor: &mut Cursor<&[u8]>) -> Result<u8, BitvueError> {
    Ok(read_array::<1>(cursor)?[0])
}

/// Read a 32-bit big-endian integer
pub(super) fn read_u32(cursor: &mut Cursor<&[u8]>) -> Result<u32, BitvueError> {
    read_array(cursor).map(u32::from_be_bytes)
}

/// Read a 64-bit big-endian integer
pub(super) fn read_u64(cursor: &mut Cursor<&[u8]>) -> Result<u64, BitvueError> {
    read_array(cursor).map(u64::from_be_bytes)
}

/// Read a 4-character box type
pub(super) fn read_box_type(cursor: &mut Cursor<&[u8]>) -> Result<[u8; 4], BitvueError> {
    read_array(cursor)
}

/// ISO BMFF Box header
#[derive(Debug, Clone)]
pub struct BoxHeader {
    /// Box type (4-character code)
    pub box_type: [u8; 4],
    /// Box size including header
    pub size: u64,
    /// Offset where box data starts (after header)
    pub data_offset: u64,
    /// Length of the header as written: 8, or 16 when the 64-bit `largesize` form was used
    pub header_size: u64,
}

impl BoxHeader {
    /// Parse a box header
    pub fn parse(cursor: &mut Cursor<&[u8]>) -> Result<Self, BitvueError> {
        let start_pos = cursor.position();

        let size32 = read_u32(cursor)?;
        let box_type = read_box_type(cursor)?;

        let size = if size32 == 1 {
            // 64-bit size
            read_u64(cursor)?
        } else if size32 == 0 {
            // Box extends to end of file
            let file_size = cursor.get_ref().len() as u64;
            file_size - start_pos
        } else {
            size32 as u64
        };

        let data_offset = cursor.position();
        let header_size = data_offset - start_pos;

        // Validate box size to prevent infinite loops
        if size < header_size {
            return Err(BitvueError::Parse {
                offset: start_pos,
                message: format!("Invalid box size: {} < header size {}", size, header_size),
            });
        }

        Ok(BoxHeader {
            box_type,
            size,
            data_offset,
            header_size,
        })
    }

    /// Get box type as string
    pub fn box_type_str(&self) -> String {
        // PERFORMANCE: Use cached string for common ASCII box types
        // This avoids allocation for the majority of cases
        if self.box_type.iter().all(|&b| b.is_ascii()) {
            // Safe to unwrap since we verified all bytes are ASCII
            unsafe { std::str::from_utf8_unchecked(&self.box_type) }.to_string()
        } else {
            // Fallback for non-ASCII box types (rare)
            String::from_utf8_lossy(&self.box_type).to_string()
        }
    }

    /// Get data size (excluding header)
    pub fn data_size(&self) -> u64 {
        self.size.saturating_sub(self.header_size)
    }

    /// Offset just past the box (`data_offset + data_size()`); an error when that overflows `u64`
    /// (a 64-bit `largesize` near `u64::MAX`).
    pub(super) fn end(&self) -> Result<u64, BitvueError> {
        self.data_offset
            .checked_add(self.data_size())
            .ok_or_else(|| {
                BitvueError::InvalidData("MP4 child box end offset overflow".to_string())
            })
    }
}

/// The depth of the children of a container box at `depth`; an error at [`MAX_BOX_DEPTH`] and
/// beyond, so that nesting cannot exhaust the stack.
pub(super) fn check_depth(depth: u8) -> Result<u8, BitvueError> {
    if depth >= MAX_BOX_DEPTH {
        return Err(BitvueError::InvalidData(format!(
            "MP4 box depth {} exceeds maximum {}",
            depth, MAX_BOX_DEPTH
        )));
    }
    Ok(depth + 1)
}

/// Walks the child boxes of a container box that ends at `end`: reads each child's header, checks
/// its end offset, calls `visit` with the cursor just past that header, then moves to the child's
/// end. A `Break` from `visit` stops the walk where it is and is returned.
pub(super) fn walk_children(
    cursor: &mut Cursor<&[u8]>,
    end: u64,
    mut visit: impl FnMut(&mut Cursor<&[u8]>, &BoxHeader) -> Result<ControlFlow<()>, BitvueError>,
) -> Result<ControlFlow<()>, BitvueError> {
    while cursor.position() < end {
        let child = BoxHeader::parse(cursor)?;
        let child_end = child.end()?;
        if visit(cursor, &child)?.is_break() {
            return Ok(ControlFlow::Break(()));
        }
        cursor.seek(SeekFrom::Start(child_end))?;
    }
    Ok(ControlFlow::Continue(()))
}

/// [`walk_children`] for a `visit` that never stops the walk.
pub(super) fn for_each_child(
    cursor: &mut Cursor<&[u8]>,
    end: u64,
    mut visit: impl FnMut(&mut Cursor<&[u8]>, &BoxHeader) -> Result<(), BitvueError>,
) -> Result<(), BitvueError> {
    walk_children(cursor, end, |cursor, child| {
        visit(cursor, child).map(|()| ControlFlow::Continue(()))
    })
    .map(|_| ())
}
