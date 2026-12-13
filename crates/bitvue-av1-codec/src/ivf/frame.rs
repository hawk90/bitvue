//! One IVF packet (frame entry) and its builder.

use bitvue_engine::BitvueError;

/// IVF frame entry
#[derive(Debug, Clone)]
pub struct IvfFrame {
    /// Frame size in bytes
    pub size: u32,
    /// Presentation timestamp
    pub timestamp: u64,
    /// Frame data (raw OBU bytes)
    pub data: Vec<u8>,
    /// Temporal layer ID (from frame header OBU)
    pub temporal_id: u8,
}

impl IvfFrame {
    /// Creates a new IvfFrameBuilder for constructing IvfFrame instances
    pub fn builder() -> IvfFrameBuilder {
        IvfFrameBuilder::default()
    }

    /// Get timestamp as TimestampPts for type-safe access
    ///
    /// Provides validation and type safety for timestamp operations.
    /// Returns an error if timestamp is negative (shouldn't happen with u64).
    #[inline]
    pub fn timestamp_pts(&self) -> Result<crate::TimestampPts, BitvueError> {
        // u64 should always be non-negative, but we validate anyway
        crate::TimestampPts::new(self.timestamp as i64)
    }
}

/// Builder for constructing IvfFrame instances
///
/// # Example
///
/// ```
/// use bitvue_av1_codec::ivf::IvfFrame;
///
/// let frame = IvfFrame::builder()
///     .size(1024)
///     .timestamp(0)
///     .data(vec![0x00, 0x00, 0x01])
///     .temporal_id(0)
///     .build()
///     .expect("required fields not set");
/// ```
#[derive(Debug, Default)]
pub struct IvfFrameBuilder {
    size: Option<u32>,
    timestamp: Option<u64>,
    data: Option<Vec<u8>>,
    temporal_id: Option<u8>,
}

impl IvfFrameBuilder {
    /// Set the frame size
    pub fn size(mut self, value: u32) -> Self {
        self.size = Some(value);
        self
    }

    /// Set the timestamp
    ///
    /// Note: Timestamps must be non-negative per media specification.
    /// For type-safe timestamp handling, consider using timestamp_pts() instead.
    pub fn timestamp(mut self, value: u64) -> Self {
        self.timestamp = Some(value);
        self
    }

    /// Set the timestamp from TimestampPts for type safety
    ///
    /// Provides validation that timestamp is non-negative.
    /// This is the preferred method for setting timestamps.
    pub fn timestamp_pts(mut self, pts: crate::TimestampPts) -> Self {
        self.timestamp = Some(pts.value() as u64);
        self
    }

    /// Set the frame data
    pub fn data(mut self, value: Vec<u8>) -> Self {
        self.data = Some(value);
        self
    }

    /// Set the temporal ID
    pub fn temporal_id(mut self, value: u8) -> Self {
        self.temporal_id = Some(value);
        self
    }

    /// Build the IvfFrame
    ///
    /// Returns an error if required fields (size, timestamp, temporal_id) are not set.
    pub fn build(self) -> Result<IvfFrame, BitvueError> {
        Ok(IvfFrame {
            size: self.size.ok_or_else(|| {
                BitvueError::InvalidData("IvfFrame: size is required".to_string())
            })?,
            timestamp: self.timestamp.ok_or_else(|| {
                BitvueError::InvalidData("IvfFrame: timestamp is required".to_string())
            })?,
            data: self.data.unwrap_or_default(),
            temporal_id: self.temporal_id.ok_or_else(|| {
                BitvueError::InvalidData("IvfFrame: temporal_id is required".to_string())
            })?,
        })
    }
}
