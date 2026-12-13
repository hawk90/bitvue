//! The packet loops and drains every AV1 entry point shares, and the report they build.

use super::{Av1Decoder, DecodeError, DecodedFrame, Result};
use bitvue_av1_codec::IvfPacketReader;
use bitvue_engine::limits::MAX_FRAMES_PER_FILE;

/// A packet whose decode failed (#843).
#[derive(Debug)]
pub struct PacketFailure {
    /// Index of the packet in the stream; `None` for the end-of-stream drain.
    pub packet: Option<usize>,
    /// The packet's container timestamp; `None` for the end-of-stream drain and for an IVF
    /// packet cut short or with a garbage size (#928).
    pub timestamp: Option<i64>,
    /// Why: the decoder refused the packet, or reading its pictures failed.
    pub error: DecodeError,
}

/// What decoding a stream packet by packet gave: every picture that decoded, in output order,
/// and every packet that failed, in stream order.
#[derive(Debug, Default)]
pub struct DecodeReport {
    pub frames: Vec<DecodedFrame>,
    pub failures: Vec<PacketFailure>,
}

impl DecodeReport {
    /// The pictures if no packet failed. Otherwise the first failure is the error, with its
    /// packet, its cause and how much did decode; no picture at all is an error too.
    pub fn into_frames(self) -> Result<Vec<DecodedFrame>> {
        if let Some(first) = self.failures.first() {
            let at = match (first.packet, first.timestamp) {
                (Some(packet), Some(ts)) => format!("packet {packet} (ts={ts})"),
                (Some(packet), None) => format!("packet {packet}"),
                (None, _) => "end-of-stream drain".to_string(),
            };
            return Err(DecodeError::Decode(format!(
                "{at}: {} ({} frame(s) decoded, {} failure(s))",
                first.error,
                self.frames.len(),
                self.failures.len()
            )));
        }
        if self.frames.is_empty() {
            return Err(DecodeError::Decode(
                "Failed to decode any frames".to_string(),
            ));
        }
        Ok(self.frames)
    }
}

/// The two decoder calls [`decode_packets`] makes: the seam its tests script.
pub(super) trait PacketDecoder {
    fn send_packet(&mut self, data: Vec<u8>, timestamp: i64) -> Result<()>;
    fn next_frame(&mut self) -> Result<DecodedFrame>;
}

impl PacketDecoder for Av1Decoder {
    fn send_packet(&mut self, data: Vec<u8>, timestamp: i64) -> Result<()> {
        self.send_data_owned(data, timestamp)
    }

    fn next_frame(&mut self) -> Result<DecodedFrame> {
        self.get_frame()
    }
}

/// Decodes the packets `packets` reads (#939): the one IVF path of [`Av1Decoder::decode_ivf_report`]
/// and of the streaming [`Av1Decoder::decode_from_file`], so both give the same report for the
/// same bytes however the reads are cut. The packets before a cut are decoded and the cut is
/// one more failure, at its packet index, without a timestamp (#928). A read error, more than
/// `MAX_FRAMES_PER_FILE` packets or a timestamp past `i64::MAX` is the error of the whole call.
pub(super) fn decode_ivf_packets<D: PacketDecoder, R: std::io::Read>(
    decoder: &mut D,
    mut packets: IvfPacketReader<R>,
) -> Result<DecodeReport> {
    let mut count = 0usize;
    let stream = std::iter::from_fn(|| {
        let frame = match packets.next_packet() {
            Ok(frame) => frame?,
            Err(e) => {
                return Some(Err(DecodeError::Decode(format!(
                    "Failed to read IVF packet: {e}"
                ))))
            }
        };
        count += 1;
        if count > MAX_FRAMES_PER_FILE {
            return Some(Err(DecodeError::Decode(
                "IVF file contains too many frames".to_string(),
            )));
        }
        Some(match i64::try_from(frame.timestamp) {
            Ok(timestamp) => Ok((frame.data, timestamp)),
            Err(_) => Err(DecodeError::Decode(
                "IVF frame timestamp is out of valid range".to_string(),
            )),
        })
    });
    let mut report = decode_packets(decoder, stream)?;
    if let Some(cut) = packets.into_truncation() {
        // In stream order: after the packets, before the end-of-stream drain.
        let at = report
            .failures
            .iter()
            .position(|f| f.packet.is_none())
            .unwrap_or(report.failures.len());
        report.failures.insert(
            at,
            PacketFailure {
                packet: Some(cut.packet_index()),
                timestamp: None,
                error: DecodeError::Decode(cut.to_string()),
            },
        );
    }
    Ok(report)
}

/// Feeds `packets` to `decoder` in order and reads each packet's pictures up to `NoFrame`, then
/// drains the end of the stream (#843). A refused packet and any picture error other than
/// `NoFrame` are recorded against their packet and decoding goes on with the next one; a
/// packet the iterator cannot produce (a broken container) ends the call with that error.
pub(super) fn decode_packets<D: PacketDecoder>(
    decoder: &mut D,
    packets: impl Iterator<Item = Result<(Vec<u8>, i64)>>,
) -> Result<DecodeReport> {
    let mut report = DecodeReport::default();
    for (index, packet) in packets.enumerate() {
        let (data, timestamp) = packet?;
        let failure = |error| PacketFailure {
            packet: Some(index),
            timestamp: Some(timestamp),
            error,
        };
        if let Err(e) = decoder.send_packet(data, timestamp) {
            report.failures.push(failure(e));
        }
        // Also after a failed send: EAGAIN means "take the frames out first".
        if let Err(e) = drain_frames(|| decoder.next_frame(), &mut report.frames) {
            report.failures.push(failure(e));
        }
    }
    if let Err(error) = drain_frames(|| decoder.next_frame(), &mut report.frames) {
        report.failures.push(PacketFailure {
            packet: None,
            timestamp: None,
            error,
        });
    }
    Ok(report)
}

/// A raw OBU stream (#847): the whole buffer is one packet, decoded by [`decode_packets`] with
/// timestamp 0, so `NoFrame` alone means "no more" and any other error is the result, naming its
/// cause and how much did decode (it used to stop quietly at a decode error and return the
/// pictures before it).
pub(super) fn decode_raw<D: PacketDecoder>(
    decoder: &mut D,
    data: Vec<u8>,
) -> Result<Vec<DecodedFrame>> {
    decode_packets(decoder, std::iter::once(Ok((data, 0))))?.into_frames()
}

/// The end-of-stream drain over `next_frame` (#823): every picture up to the first
/// `NoFrame`, which is the end, and nothing past it. Any other error ends the drain as its
/// result, with its cause; the pictures before it stay in `decoded_frames`. The same rule as the
/// sidecar's `FrameFeed` (#822).
pub(crate) fn drain_frames(
    mut next_frame: impl FnMut() -> Result<DecodedFrame>,
    decoded_frames: &mut Vec<DecodedFrame>,
) -> Result<()> {
    loop {
        match next_frame() {
            Ok(frame) => decoded_frames.push(frame),
            Err(DecodeError::NoFrame) => return Ok(()),
            Err(e) => return Err(e),
        }
    }
}
