//! The one decode loop every pixel-decoding command shares: feed IVF packets to a decoder in
//! order and hand out each picture with its decode-order index (#822).
//!
//! `get_decoded_frame_yuv` (from scratch and through a session), `get_thumbnails` and the
//! debug-YUV scan used to each run their own loop, and three of them read `get_frame` with
//! `while let Ok(..)`: a real decode error looked like "no picture yet", so a stream with a
//! broken frame was reported as "decoder produced only N frame(s)" or lost a thumbnail without
//! an error. Here one rule holds for all of them: `NoFrame` ends a packet's output, any other
//! `get_frame` error is returned with its cause.
//!
//! [`FrameDecoder`] is the seam to `Av1Decoder`: only the three calls the loop makes, so the
//! loop's paths dav1d never takes with `max_frame_delay = 1` (pictures left for the
//! end-of-stream drain, a failing drain) are tested with a scripted decoder.

use bitvue_av1_codec::ivf::{parse_ivf_frames, IvfFrame};
use bitvue_decode::decoder::DecodeError;
use bitvue_decode::{Av1Decoder, DecodedFrame};
use std::collections::VecDeque;
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};

/// The decoder calls [`FrameFeed`] makes.
pub(crate) trait FrameDecoder {
    /// Hands the decoder one packet.
    fn send_packet(&mut self, packet: &IvfFrame) -> Result<(), DecodeError>;
    /// The next picture the decoder has ready; `Err(DecodeError::NoFrame)` when there is none.
    fn get_frame(&mut self) -> Result<DecodedFrame, DecodeError>;
    /// Every picture still buffered once all input is sent.
    fn drain_at_end(&mut self) -> Result<Vec<DecodedFrame>, DecodeError>;
}

#[cfg(test)]
thread_local! {
    static PACKETS_SENT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Packets handed to a real `Av1Decoder` on the calling thread so far: the decode work a
/// command did, for tests that bound it (#832). Thread-local, so parallel tests do not see each
/// other's decodes; every command decodes on the thread that runs it.
#[cfg(test)]
pub(crate) fn packets_sent_on_this_thread() -> usize {
    PACKETS_SENT.with(std::cell::Cell::get)
}

impl FrameDecoder for Av1Decoder {
    fn send_packet(&mut self, packet: &IvfFrame) -> Result<(), DecodeError> {
        #[cfg(test)]
        PACKETS_SENT.with(|sent| sent.set(sent.get() + 1));
        self.send_data_owned(packet.data.clone(), packet.timestamp as i64)
    }

    fn get_frame(&mut self) -> Result<DecodedFrame, DecodeError> {
        Av1Decoder::get_frame(self)
    }

    /// `drain_decoder_frames`, not `flush()`: `flush()` wraps `dav1d_flush()`, which clears the
    /// decoder for a seek and drops every picture still buffered (see its doc).
    fn drain_at_end(&mut self) -> Result<Vec<DecodedFrame>, DecodeError> {
        let mut frames = Vec::new();
        self.drain_decoder_frames(&mut frames)?;
        Ok(frames)
    }
}

/// Why [`FrameFeed::next_frame`] stopped without a picture.
#[derive(Debug)]
pub(crate) enum FeedError {
    /// The cancel flag was set before the next packet or the end-of-stream drain.
    Cancelled,
    /// The decoder refused a packet.
    Send(DecodeError),
    /// `get_frame` failed with something other than "no picture ready".
    Decode(DecodeError),
    /// The end-of-stream drain failed.
    Drain(DecodeError),
}

impl fmt::Display for FeedError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FeedError::Cancelled => f.write_str("cancelled"),
            FeedError::Send(e) => write!(f, "decode send: {e}"),
            FeedError::Decode(e) => write!(f, "decode: {e}"),
            FeedError::Drain(e) => write!(f, "decode drain: {e}"),
        }
    }
}

/// A decoder and the packets it is fed, handing out pictures one at a time in decode order.
///
/// No packet is sent while the previous one's output has not been read to `NoFrame`, so a
/// caller may stop between any two pictures and continue later (a decode session does) without
/// ever interleaving input with unread output. The end-of-stream drain runs at most once, after
/// the last packet's output.
pub(crate) struct FrameFeed<D> {
    decoder: D,
    packets: Vec<IvfFrame>,
    /// Packets sent so far.
    fed: usize,
    /// Pictures handed out so far: the next one's index.
    decoded: usize,
    /// A packet was sent and `get_frame` has not yet said `NoFrame` for it.
    reading_packet: bool,
    /// The end-of-stream drain's pictures not handed out yet; `None` until it ran.
    tail: Option<VecDeque<DecodedFrame>>,
}

impl FrameFeed<Av1Decoder> {
    /// Splits `data` into IVF packets and opens a decoder for them.
    pub(crate) fn open(data: &[u8]) -> Result<Self, String> {
        let (_hdr, packets) =
            parse_ivf_frames(data).map_err(|e| format!("IVF parse error: {e}"))?;
        let decoder = Av1Decoder::new().map_err(|e| format!("decoder init: {e}"))?;
        Ok(Self::new(decoder, packets))
    }
}

impl<D: FrameDecoder> FrameFeed<D> {
    pub(crate) fn new(decoder: D, packets: Vec<IvfFrame>) -> Self {
        Self {
            decoder,
            packets,
            fed: 0,
            decoded: 0,
            reading_packet: false,
            tail: None,
        }
    }

    pub(crate) fn packet_count(&self) -> usize {
        self.packets.len()
    }

    #[cfg(test)]
    pub(crate) fn fed(&self) -> usize {
        self.fed
    }

    pub(crate) fn decoded(&self) -> usize {
        self.decoded
    }

    /// Whether the end-of-stream drain has run.
    #[cfg(test)]
    pub(crate) fn drained(&self) -> bool {
        self.tail.is_some()
    }

    /// The next picture and its index, or `None` once every packet is fed and the end-of-stream
    /// drain is empty. `cancel` is checked before each packet is sent and before the drain,
    /// each a real decode step; a cancel leaves the feed where it was, so a later call carries
    /// on. After an error the feed is not meant to be used again.
    pub(crate) fn next_frame(
        &mut self,
        cancel: Option<&AtomicBool>,
    ) -> Result<Option<(usize, DecodedFrame)>, FeedError> {
        loop {
            if self.reading_packet {
                match self.decoder.get_frame() {
                    Ok(frame) => return Ok(Some(self.hand_out(frame))),
                    Err(DecodeError::NoFrame) => self.reading_packet = false,
                    Err(e) => return Err(FeedError::Decode(e)),
                }
            } else if self.fed < self.packets.len() {
                check_cancel(cancel)?;
                self.decoder
                    .send_packet(&self.packets[self.fed])
                    .map_err(FeedError::Send)?;
                self.fed += 1;
                self.reading_packet = true;
            } else {
                let tail = match &mut self.tail {
                    Some(tail) => tail,
                    None => {
                        check_cancel(cancel)?;
                        let frames = self.decoder.drain_at_end().map_err(FeedError::Drain)?;
                        self.tail.insert(frames.into())
                    }
                };
                let next = tail.pop_front();
                return Ok(next.map(|frame| self.hand_out(frame)));
            }
        }
    }

    fn hand_out(&mut self, frame: DecodedFrame) -> (usize, DecodedFrame) {
        let index = self.decoded;
        self.decoded += 1;
        (index, frame)
    }

    /// Test-only white-box mark: the session tests use "the drain already ran" to tell a reused
    /// session from a restarted one.
    #[cfg(test)]
    pub(crate) fn mark_drained(&mut self) {
        self.tail.get_or_insert_with(VecDeque::new);
    }
}

fn check_cancel(cancel: Option<&AtomicBool>) -> Result<(), FeedError> {
    if cancel.is_some_and(|flag| flag.load(Ordering::SeqCst)) {
        Err(FeedError::Cancelled)
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bitvue_decode::decoder::ChromaFormat;
    use std::sync::Arc;

    /// What a scripted `get_frame` gives: a picture (told apart by its width) or a decode error.
    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Out {
        Frame(u32),
        Fail(&'static str),
    }

    /// One packet's script: whether the decoder takes it, then what `get_frame` gives after it
    /// (followed by `NoFrame`).
    #[derive(Debug, Clone)]
    struct Packet {
        refuse: Option<&'static str>,
        outputs: Vec<Out>,
    }

    fn takes(outputs: &[Out]) -> Packet {
        Packet {
            refuse: None,
            outputs: outputs.to_vec(),
        }
    }

    #[derive(Debug, Clone, PartialEq)]
    enum Call {
        Send(u8),
        Get,
        Drain,
    }

    /// A decoder that plays a script and holds the loop to dav1d's contract: no packet while the
    /// previous one's output is unread, the end-of-stream drain once and only after the last
    /// packet's output.
    struct Scripted {
        packets: Vec<Packet>,
        end: Result<Vec<u32>, &'static str>,
        ready: std::collections::VecDeque<Out>,
        /// `get_frame` has said `NoFrame` since the last packet (or none was sent yet).
        read_out: bool,
        calls: Vec<Call>,
    }

    impl Scripted {
        fn new(packets: Vec<Packet>, end: Result<Vec<u32>, &'static str>) -> Self {
            Self {
                packets,
                end,
                ready: Default::default(),
                read_out: true,
                calls: Vec::new(),
            }
        }
    }

    fn frame(id: u32) -> DecodedFrame {
        DecodedFrame {
            width: id,
            height: 1,
            bit_depth: 8,
            y_plane: Arc::from(vec![0u8; 1]),
            y_stride: 1,
            u_plane: None,
            u_stride: 0,
            v_plane: None,
            v_stride: 0,
            timestamp: 0,
            frame_type: None,
            qp_avg: None,
            chroma_format: ChromaFormat::Monochrome,
        }
    }

    impl FrameDecoder for Scripted {
        fn send_packet(&mut self, packet: &IvfFrame) -> Result<(), DecodeError> {
            let n = packet.data[0];
            self.calls.push(Call::Send(n));
            assert!(
                self.read_out,
                "packet {n} sent before the previous output was read"
            );
            assert!(
                !self.calls.contains(&Call::Drain),
                "packet {n} sent after the drain"
            );
            let script = self.packets[n as usize].clone();
            if let Some(cause) = script.refuse {
                return Err(DecodeError::Decode(cause.to_string()));
            }
            self.ready = script.outputs.into();
            self.read_out = false;
            Ok(())
        }

        fn get_frame(&mut self) -> Result<DecodedFrame, DecodeError> {
            self.calls.push(Call::Get);
            match self.ready.pop_front() {
                Some(Out::Frame(id)) => Ok(frame(id)),
                Some(Out::Fail(cause)) => Err(DecodeError::Decode(cause.to_string())),
                None => {
                    self.read_out = true;
                    Err(DecodeError::NoFrame)
                }
            }
        }

        fn drain_at_end(&mut self) -> Result<Vec<DecodedFrame>, DecodeError> {
            assert!(self.read_out, "drained before the last output was read");
            assert!(!self.calls.contains(&Call::Drain), "drained twice");
            self.calls.push(Call::Drain);
            match &self.end {
                Ok(ids) => Ok(ids.iter().map(|&id| frame(id)).collect()),
                Err(cause) => Err(DecodeError::Decode(cause.to_string())),
            }
        }
    }

    fn packets(n: usize) -> Vec<IvfFrame> {
        (0..n)
            .map(|i| IvfFrame {
                size: 1,
                timestamp: i as u64,
                data: vec![i as u8],
                temporal_id: 0,
            })
            .collect()
    }

    fn feed(script: Vec<Packet>, end: Result<Vec<u32>, &'static str>) -> FrameFeed<Scripted> {
        let n = script.len();
        FrameFeed::new(Scripted::new(script, end), packets(n))
    }

    /// Pulls until the feed ends or fails: the (index, id) pairs and the error, if any.
    fn pull_all(
        feed: &mut FrameFeed<Scripted>,
        cancel: Option<&AtomicBool>,
    ) -> (Vec<(usize, u32)>, Option<FeedError>) {
        let mut got = Vec::new();
        loop {
            match feed.next_frame(cancel) {
                Ok(Some((index, f))) => got.push((index, f.width)),
                Ok(None) => return (got, None),
                Err(e) => return (got, Some(e)),
            }
        }
    }

    use Out::{Fail, Frame};

    /// Packets with no, one and several pictures, then pictures the end-of-stream drain finds
    /// (what dav1d does with frame threading on): every picture comes out once, in order, with
    /// consecutive indices, and an exhausted feed keeps answering `None` without draining again.
    #[test]
    fn every_picture_comes_out_in_order_including_the_drains() {
        let mut feed = feed(
            vec![
                takes(&[]),
                takes(&[Frame(10)]),
                takes(&[Frame(11), Frame(12)]),
                takes(&[]),
            ],
            Ok(vec![13, 14]),
        );
        let (got, err) = pull_all(&mut feed, None);
        assert!(err.is_none(), "{err:?}");
        assert_eq!(got, [(0, 10), (1, 11), (2, 12), (3, 13), (4, 14)]);
        assert_eq!((feed.fed(), feed.decoded(), feed.drained()), (4, 5, true));
        for _ in 0..3 {
            assert!(feed.next_frame(None).unwrap().is_none());
        }
        let drains = feed.decoder.calls.iter().filter(|c| **c == Call::Drain);
        assert_eq!(drains.count(), 1);
    }

    /// The exact call sequence: each packet's output is read to `NoFrame` before the next
    /// packet, and a caller that stops right after a picture leaves the rest of that packet
    /// unread until its next call -- no packet is sent in between.
    #[test]
    fn a_packet_is_read_to_no_frame_before_the_next_one_even_across_calls() {
        let mut feed = feed(
            vec![takes(&[Frame(1), Frame(2)]), takes(&[Frame(3)])],
            Ok(vec![]),
        );
        assert_eq!(feed.next_frame(None).unwrap().unwrap().0, 0);
        assert_eq!(feed.decoder.calls, [Call::Send(0), Call::Get]);
        assert_eq!(feed.next_frame(None).unwrap().unwrap().0, 1);
        assert_eq!(feed.next_frame(None).unwrap().unwrap().1.width, 3);
        assert!(feed.next_frame(None).unwrap().is_none());
        use Call::{Drain, Get, Send};
        assert_eq!(
            feed.decoder.calls,
            [Send(0), Get, Get, Get, Send(1), Get, Get, Drain]
        );
    }

    /// Error injection, the #822 rule: a `get_frame` error other than `NoFrame` is returned with
    /// its cause, after the pictures before it and before anything behind it -- even when the
    /// decoder would hand out more pictures after the error, which a loop treating every error
    /// as "no picture yet" would have taken as the next indices.
    #[test]
    fn a_decode_error_is_returned_after_the_pictures_before_it() {
        for (script, want) in [
            (
                vec![takes(&[Frame(1), Fail("bad"), Frame(2)])],
                vec![(0, 1)],
            ),
            (vec![takes(&[Fail("bad")])], vec![]),
            (
                vec![
                    takes(&[Frame(1)]),
                    takes(&[Fail("bad")]),
                    takes(&[Frame(3)]),
                ],
                vec![(0, 1)],
            ),
        ] {
            let mut feed = feed(script.clone(), Ok(vec![99]));
            let (got, err) = pull_all(&mut feed, None);
            assert_eq!(got, want, "{script:?}");
            let err = err.expect("an error");
            assert!(matches!(err, FeedError::Decode(_)), "{err:?}");
            assert_eq!(err.to_string(), "decode: Decode failed: bad");
            assert!(!feed.decoder.calls.contains(&Call::Drain), "{script:?}");
        }
    }

    /// A refused packet and a failing end-of-stream drain are errors of their own kind, each
    /// with its cause: the packet is not counted as fed, and nothing is invented after them.
    #[test]
    fn a_refused_packet_and_a_failing_drain_are_reported_with_their_cause() {
        let mut refused = feed(
            vec![
                takes(&[Frame(1)]),
                Packet {
                    refuse: Some("no"),
                    outputs: vec![Frame(2)],
                },
            ],
            Ok(vec![]),
        );
        let (got, err) = pull_all(&mut refused, None);
        assert_eq!(got, [(0, 1)]);
        let err = err.unwrap();
        assert!(matches!(err, FeedError::Send(_)), "{err:?}");
        assert_eq!(err.to_string(), "decode send: Decode failed: no");
        assert_eq!(refused.fed(), 1);

        let mut failing = feed(vec![takes(&[Frame(1)])], Err("gone"));
        let (got, err) = pull_all(&mut failing, None);
        assert_eq!(got, [(0, 1)]);
        let err = err.unwrap();
        assert!(matches!(err, FeedError::Drain(_)), "{err:?}");
        assert_eq!(err.to_string(), "decode drain: Decode failed: gone");
        assert!(!failing.drained(), "a failed drain left nothing behind");
        assert_eq!(FeedError::Cancelled.to_string(), "cancelled");
    }

    /// Cancel checkpoints: before every packet and before the end-of-stream drain, never between
    /// pictures already decoded. A cancel leaves the feed where it was: clearing the flag
    /// carries on with no picture lost or repeated, and once the drain ran, its pictures are
    /// handed out regardless of the flag.
    #[test]
    fn a_cancel_stops_before_the_next_decode_step_and_loses_nothing() {
        let flag = AtomicBool::new(true);
        let mut feed = feed(
            vec![takes(&[Frame(1), Frame(2)]), takes(&[Frame(3)])],
            Ok(vec![4, 5]),
        );
        // Before the first packet.
        assert!(matches!(
            feed.next_frame(Some(&flag)),
            Err(FeedError::Cancelled)
        ));
        assert!(feed.decoder.calls.is_empty());
        // Not between pictures of a packet already sent ...
        flag.store(false, Ordering::SeqCst);
        assert_eq!(feed.next_frame(Some(&flag)).unwrap().unwrap().0, 0);
        flag.store(true, Ordering::SeqCst);
        assert_eq!(feed.next_frame(Some(&flag)).unwrap().unwrap().0, 1);
        // ... but before the next packet.
        assert!(matches!(
            feed.next_frame(Some(&flag)),
            Err(FeedError::Cancelled)
        ));
        assert_eq!(feed.fed(), 1);
        flag.store(false, Ordering::SeqCst);
        let (index, third) = feed.next_frame(Some(&flag)).unwrap().unwrap();
        assert_eq!((index, third.width), (2, 3));
        // Before the drain.
        flag.store(true, Ordering::SeqCst);
        assert!(matches!(
            feed.next_frame(Some(&flag)),
            Err(FeedError::Cancelled)
        ));
        assert!(!feed.drained());
        flag.store(false, Ordering::SeqCst);
        assert_eq!(feed.next_frame(Some(&flag)).unwrap().unwrap().1.width, 4);
        // The drain ran: the rest of its pictures do not wait for the flag.
        flag.store(true, Ordering::SeqCst);
        assert_eq!(feed.next_frame(Some(&flag)).unwrap().unwrap().1.width, 5);
        assert!(feed.next_frame(Some(&flag)).unwrap().is_none());
        // No flag at all never cancels.
        let mut uncancellable = super::tests::feed(vec![takes(&[Frame(1)])], Ok(vec![2]));
        let (got, err) = pull_all(&mut uncancellable, None);
        assert!(err.is_none());
        assert_eq!(got, [(0, 1), (1, 2)]);
    }

    /// Boundary: no packets at all goes straight to the drain (cancel-checked), and an empty
    /// drain ends the feed.
    #[test]
    fn a_stream_without_packets_is_just_the_drain() {
        let mut empty = feed(vec![], Ok(vec![]));
        assert_eq!(empty.packet_count(), 0);
        assert!(matches!(
            empty.next_frame(Some(&AtomicBool::new(true))),
            Err(FeedError::Cancelled)
        ));
        assert!(empty.next_frame(None).unwrap().is_none());
        assert!(empty.drained());
        let mut buffered = feed(vec![], Ok(vec![7]));
        assert_eq!(pull_all(&mut buffered, None).0, [(0, 7)]);
    }

    fn script(
    ) -> impl proptest::strategy::Strategy<Value = (Vec<Packet>, Result<Vec<u32>, &'static str>)>
    {
        use proptest::prelude::*;
        let out = prop_oneof![
            8 => (0u32..1000).prop_map(Out::Frame),
            1 => Just(Out::Fail("bad")),
        ];
        let packet = (
            proptest::bool::weighted(0.05),
            proptest::collection::vec(out, 0..4),
        )
            .prop_map(|(refused, outputs)| Packet {
                refuse: refused.then_some("no"),
                outputs,
            });
        let end = prop_oneof![
            6 => proptest::collection::vec(0u32..1000, 0..3).prop_map(Ok),
            1 => Just(Err("gone")),
        ];
        (proptest::collection::vec(packet, 0..8), end)
    }

    /// What the feed must hand out for a script: every picture up to the first error, the
    /// drain's after the last packet, and that error's kind.
    fn model(
        packets: &[Packet],
        end: &Result<Vec<u32>, &'static str>,
    ) -> (Vec<u32>, Option<&'static str>) {
        let mut ids = Vec::new();
        for p in packets {
            if p.refuse.is_some() {
                return (ids, Some("send"));
            }
            for out in &p.outputs {
                match out {
                    Out::Frame(id) => ids.push(*id),
                    Out::Fail(_) => return (ids, Some("decode")),
                }
            }
        }
        match end {
            Ok(tail) => {
                ids.extend(tail);
                (ids, None)
            }
            Err(_) => (ids, Some("drain")),
        }
    }

    proptest::proptest! {
        #![proptest_config(proptest::prelude::ProptestConfig::with_cases(512))]

        /// Model-based, with the cancel flag flipped at random between calls: the pictures and
        /// the error match the script's model (indices consecutive from 0), a `Cancelled` only
        /// ever answers a set flag and costs nothing, and the scripted decoder's contract
        /// asserts (no packet before the previous output is read, one drain) hold throughout.
        #[test]
        fn any_script_gives_the_model_answer_whatever_the_cancels(
            (packets, end) in script(),
            cancels in proptest::collection::vec(proptest::bool::weighted(0.3), 64),
        ) {
            let (want_ids, want_err) = model(&packets, &end);
            let mut feed = feed(packets, end);
            let flag = AtomicBool::new(false);
            let mut got = Vec::new();
            let mut cancels = cancels.into_iter();
            let err = loop {
                let cancel = cancels.next().unwrap_or(false);
                flag.store(cancel, Ordering::SeqCst);
                match feed.next_frame(Some(&flag)) {
                    Ok(Some((index, f))) => {
                        proptest::prop_assert_eq!(index, got.len());
                        got.push(f.width);
                    }
                    Ok(None) => break None,
                    Err(FeedError::Cancelled) => proptest::prop_assert!(cancel),
                    Err(FeedError::Send(_)) => break Some("send"),
                    Err(FeedError::Decode(_)) => break Some("decode"),
                    Err(FeedError::Drain(_)) => break Some("drain"),
                }
            };
            proptest::prop_assert_eq!(got, want_ids);
            proptest::prop_assert_eq!(err, want_err);
        }
    }
}
