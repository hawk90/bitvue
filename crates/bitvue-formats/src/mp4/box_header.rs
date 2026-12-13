//! Box header and the big-endian field readers every box parser uses.

use bitvue_engine::BitvueError;
use std::io::{Cursor, Read};

/// Read a single byte
pub(super) fn read_u8(cursor: &mut Cursor<&[u8]>) -> Result<u8, BitvueError> {
    let mut buf = [0u8; 1];
    cursor
        .read_exact(&mut buf)
        .map_err(|_| BitvueError::UnexpectedEof(cursor.position()))?;
    Ok(buf[0])
}

/// Read a 32-bit big-endian integer
pub(super) fn read_u32(cursor: &mut Cursor<&[u8]>) -> Result<u32, BitvueError> {
    let mut buf = [0u8; 4];
    cursor
        .read_exact(&mut buf)
        .map_err(|_| BitvueError::UnexpectedEof(cursor.position()))?;
    Ok(u32::from_be_bytes(buf))
}

/// Read a 64-bit big-endian integer
pub(super) fn read_u64(cursor: &mut Cursor<&[u8]>) -> Result<u64, BitvueError> {
    let mut buf = [0u8; 8];
    cursor
        .read_exact(&mut buf)
        .map_err(|_| BitvueError::UnexpectedEof(cursor.position()))?;
    Ok(u64::from_be_bytes(buf))
}

/// Read a 4-character box type
pub(super) fn read_box_type(cursor: &mut Cursor<&[u8]>) -> Result<[u8; 4], BitvueError> {
    let mut buf = [0u8; 4];
    cursor
        .read_exact(&mut buf)
        .map_err(|_| BitvueError::UnexpectedEof(cursor.position()))?;
    Ok(buf)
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
}
