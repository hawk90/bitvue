//! Where each indexed frame's coded data is in the file, without its container framing. A unit
//! covers the bytes the frame list shows for it (an IVF unit starts at its packet's 12-byte frame
//! header); a tool that reports or reads the frame itself needs the coded data, and only the
//! adapter knows where it is:
//!
//! | adapter | coded data of unit `i` |
//! |---|---|
//! | IVF / AV1 | the packet after its 12-byte IVF frame header (one unit per packet) |
//! | IVF / VP9 | the frame's own bytes: a packet's only frame, or the frame the superframe index gives (the 2nd and later frames of a superframe start inside the packet, and the last one ends before the index) |
//! | Annex B (H.264 / H.265 / H.266) | the unit itself (the picture's NAL units, start codes included) |

use crate::adapter::CodecAdapter;
use bitvue_engine::{Core, StreamId};

/// `(offset, size)` in the file of the coded data of every unit of an indexed stream, in unit
/// order (the unit's `frame_index`). `Err` when the stream is not indexed.
pub fn coded_frame_spans(core: &Core, stream: StreamId) -> Result<Vec<(u64, usize)>, String> {
    let (adapter, units, byte_cache) = {
        let stream_state = core.get_stream(stream);
        let state = stream_state.read();
        let adapter = state
            .container
            .as_ref()
            .and_then(CodecAdapter::of_indexed)
            .ok_or_else(|| "The stream is not indexed".to_string())?;
        let units: Vec<(u64, usize)> = state
            .units
            .as_ref()
            .map(|m| m.units.iter().map(|u| (u.offset, u.size)).collect())
            .ok_or_else(|| "The stream is not indexed".to_string())?;
        (adapter, units, state.byte_cache.clone())
    };
    match adapter {
        CodecAdapter::IvfAv1 => Ok(units
            .into_iter()
            .map(|(offset, size)| {
                let header = crate::ivf_vp9::IVF_FRAME_HEADER;
                (offset + header as u64, size.saturating_sub(header))
            })
            .collect()),
        CodecAdapter::IvfVp9 => {
            let byte_cache =
                byte_cache.ok_or_else(|| "No file open for this stream".to_string())?;
            let data = byte_cache
                .read_range(0, byte_cache.len() as usize)
                .map_err(|e| format!("Failed to read file: {e}"))?;
            let walk =
                crate::ivf_vp9::read_stream(data, &std::sync::atomic::AtomicBool::new(false))?
                    .ok_or_else(|| "Cancelled".to_string())?;
            if walk.frames.len() != units.len() {
                return Err(format!(
                    "The file has {} VP9 frames, the index {} units: it changed since it was indexed",
                    walk.frames.len(),
                    units.len()
                ));
            }
            Ok(walk
                .frames
                .iter()
                .map(|f| (f.offset as u64, f.size))
                .collect())
        }
        CodecAdapter::AnnexBAvc | CodecAdapter::AnnexBHevc | CodecAdapter::AnnexBVvc => Ok(units),
    }
}
