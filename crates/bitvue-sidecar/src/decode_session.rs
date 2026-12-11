//! Persistent per-stream `Av1Decoder` session backing `get_decoded_frame_yuv`, avoiding a
//! from-frame-0 redecode on every single call (the previous behavior -- see `decode_bridge`'s
//! `get_decoded_frame_yuv`, still used as the correctness-preserving fallback below). Confirmed
//! by real measurement before this existed: on a 320x240/250-frame fixture, `frame_index=249`
//! took 45ms vs `frame_index=0`'s 3ms (roughly O(n) in frame index) -- a real 4K/longer clip
//! would be substantially worse, and this is the hot path for every filmstrip scrub / Prev-Next
//! click / initial playback frame.
//!
//! **Forward-continuation only, bounded memory.** A session keeps the live `Av1Decoder` plus a
//! single most-recently-produced frame (`Clone` is cheap -- `DecodedFrame`'s planes are
//! `Arc<[u8]>`), not a growing cache of every frame ever decoded -- unbounded caching would mean
//! O(stream length) memory (a 250-frame 4K clip alone would be ~3GB of YUV planes). If the
//! requested `frame_index` is at or ahead of the session's current position, keep feeding from
//! where the decoder left off. A backward seek past what the session can serve, or a request
//! against a different underlying file (detected via the `ByteCache` `Arc`'s pointer identity,
//! not `StreamState::file_path` -- a close+reopen of the *same* path still gets a fresh
//! `ByteCache`, and `Core::handle_open_file` mutates `StreamState` in place rather than
//! replacing it, so nothing else naturally invalidates a stale session on reopen), discards the
//! session and restarts from scratch -- byte-for-byte the same decode sequence
//! `decode_bridge::get_decoded_frame_yuv` already used, so that path's correctness is unchanged,
//! just no longer the *only* path.
//!
//! **Thread safety.** `bitvue-sidecar`'s request-handling threads run fully unlocked/parallel by
//! default (see `main.rs`'s "Concurrency model" doc) -- this is a deliberate exception, since a
//! decode session's internal decoder state can't be mutated from two threads at once. Concurrent
//! requests for the *same* stream now serialize on that stream's mutex (they didn't before, each
//! got its own throwaway decoder); concurrent requests for *different* streams (A vs B) still
//! don't contend, each has its own slot.

use crate::decode_bridge::{to_wire, DecodedYuvFrame};
use bitvue_av1_codec::ivf::{parse_ivf_frames, IvfFrame};
use bitvue_decode::{Av1Decoder, DecodedFrame};
use bitvue_engine::StreamId;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

/// Mirrors `debug_yuv::FindFirstDiffError` -- distinguishes a genuine failure from a cooperative
/// mid-decode cancellation (see `main.rs`'s "Concurrency model" doc), so the caller can report
/// `WireErrorCode::Cancelled` instead of a generic `FrameNotFound`/`Internal`.
#[derive(Debug)]
pub enum DecodeSessionError {
    Cancelled,
    Other(String),
}

impl From<String> for DecodeSessionError {
    fn from(message: String) -> Self {
        DecodeSessionError::Other(message)
    }
}

struct Session {
    byte_cache_identity: usize,
    decoder: Av1Decoder,
    frames: Vec<IvfFrame>,
    /// How many IVF frames have been fed to the decoder so far.
    fed_count: usize,
    /// How many decoded output frames have been produced so far (<= fed_count -- dav1d buffers
    /// internally, output can lag input).
    decoded_count: usize,
    /// Every decoded frame produced but not yet "settled" (see `advance_to`'s pruning), i.e.
    /// indices `[decoded_count - pending.len(), decoded_count)`. NOT just the single most recent
    /// frame: a single `send_data_owned` + drain batch can yield more than one output frame at
    /// once (dav1d's internal pipeline catching up), and the caller's *next* sequential request
    /// is very likely to land on one of those "bonus" frames rather than the one that was
    /// actually asked for this call -- discarding everything but the last one silently returned
    /// stale data for that case (caught by `forward_sequential_matches_from_scratch_decode`
    /// during development: frame_index=3 came back as a byte-for-byte duplicate of frame 2).
    /// Pruned after every successful lookup to whatever's still >= the served index, so this
    /// stays bounded by dav1d's pipeline depth (small, bounded), not stream length.
    pending: Vec<(usize, DecodedFrame)>,
    /// Whether the end-of-stream flush (`drain_decoder_frames`) has already run -- only ever
    /// needed once, for streams shorter than dav1d's internal pipeline depth (see
    /// `decode_bridge`'s doc on why this is a real fallback, not a rare edge case: some real AOM
    /// conformance vectors are as short as 2 frames).
    flushed: bool,
}

impl Session {
    fn start(byte_cache_identity: usize, data: &[u8]) -> Result<Self, String> {
        let (_hdr, frames) = parse_ivf_frames(data).map_err(|e| format!("IVF parse error: {e}"))?;
        let decoder = Av1Decoder::new().map_err(|e| format!("decoder init: {e}"))?;
        Ok(Self {
            byte_cache_identity,
            decoder,
            frames,
            fed_count: 0,
            decoded_count: 0,
            pending: Vec::new(),
            flushed: false,
        })
    }

    /// True when this session can serve `frame_index` without restarting -- either it's already
    /// been produced (including "the exact frame we just returned", the common repeat-request
    /// case), or it's ahead of the current position and reachable by continuing to feed forward.
    fn can_serve(&self, frame_index: usize) -> bool {
        // `frame_index` comes off the wire, so `usize::MAX` is possible: saturate rather than
        // overflow (a panic in debug, a needless restart in release -- #750).
        frame_index.saturating_add(1) >= self.decoded_count
    }

    /// Decodes forward (if needed) until `frame_index` has been produced, returning it. Fully
    /// drains every `send_data_owned` batch before feeding the next frame (matching
    /// `decode_bridge::get_decoded_frame_yuv`'s established feed-then-fully-drain pattern)
    /// rather than stopping mid-batch the instant the target appears -- leaving dav1d's output
    /// queue partially drained across calls isn't a documented-safe way to interleave more
    /// `send_data_owned` calls, so this always finishes a batch once started.
    ///
    /// `cancel_flag` is checked once per fed IVF packet (mirroring `debug_yuv::find_first_diff`'s
    /// per-packet/per-decoded-frame checkpoints) -- a fast-scrub session's stream mutex (see this
    /// module's "Thread safety" doc) means a request the user already scrubbed past can otherwise
    /// sit there decoding to completion before the next request even gets a chance to run.
    fn advance_to(
        &mut self,
        frame_index: usize,
        cancel_flag: &AtomicBool,
    ) -> Result<DecodedFrame, DecodeSessionError> {
        if frame_index >= self.frames.len() {
            return Err(DecodeSessionError::Other(format!(
                "frame_index {frame_index} out of range (stream has {} frames)",
                self.frames.len()
            )));
        }

        while self.fed_count < self.frames.len() && self.decoded_count <= frame_index {
            if cancel_flag.load(Ordering::SeqCst) {
                return Err(DecodeSessionError::Cancelled);
            }
            let f = &self.frames[self.fed_count];
            self.decoder
                .send_data_owned(f.data.clone(), f.timestamp as i64)
                .map_err(|e| format!("decode send: {e}"))?;
            self.fed_count += 1;
            while let Ok(frame) = self.decoder.get_frame() {
                self.pending.push((self.decoded_count, frame));
                self.decoded_count += 1;
            }
        }

        // Deliberately not dec.flush() -- see Av1Decoder::drain_decoder_frames' doc: flush()
        // clears dav1d's internal state (for seeking) rather than draining it, discarding every
        // still-buffered frame on streams shorter than dav1d's thread-pipeline depth.
        if self.decoded_count <= frame_index && self.fed_count >= self.frames.len() && !self.flushed
        {
            if cancel_flag.load(Ordering::SeqCst) {
                return Err(DecodeSessionError::Cancelled);
            }
            self.flushed = true;
            let mut extra = Vec::new();
            self.decoder
                .drain_decoder_frames(&mut extra)
                .map_err(|e| format!("decode drain: {e}"))?;
            for frame in extra {
                self.pending.push((self.decoded_count, frame));
                self.decoded_count += 1;
            }
        }

        if self.decoded_count <= frame_index {
            return Err(DecodeSessionError::Other(format!(
                "decoder produced only {} frame(s), needed index {frame_index}",
                self.decoded_count
            )));
        }

        let result = self
            .pending
            .iter()
            .find(|(idx, _)| *idx == frame_index)
            .map(|(_, frame)| frame.clone())
            .ok_or_else(|| {
                DecodeSessionError::Other(
                    "internal error: session advanced past frame_index without capturing it (please report)"
                        .to_string(),
                )
            })?;
        // Bound memory: drop everything strictly before the index we just served -- but keep
        // frame_index itself, since `can_serve` explicitly allows an immediate repeat request
        // for the exact same index (decoded_count == frame_index + 1) to be served from here
        // again with no further decoding.
        self.pending.retain(|(idx, _)| *idx >= frame_index);
        Ok(result)
    }
}

/// Per-stream decode session slots (A and B independent, so concurrent requests against
/// different streams never contend on each other's lock).
#[derive(Default)]
pub struct DecodeSessions {
    a: Mutex<Option<Session>>,
    b: Mutex<Option<Session>>,
}

impl DecodeSessions {
    pub fn new() -> Self {
        Self::default()
    }

    /// `byte_cache_identity` should be `Arc::as_ptr(&byte_cache) as usize` -- see this module's
    /// doc for why that's the right staleness signal instead of `StreamState::file_path`.
    pub fn get_decoded_frame_yuv(
        &self,
        stream: StreamId,
        byte_cache_identity: usize,
        data: &[u8],
        frame_index: usize,
        cancel_flag: &AtomicBool,
    ) -> Result<DecodedYuvFrame, DecodeSessionError> {
        let slot = match stream {
            StreamId::A => &self.a,
            StreamId::B => &self.b,
        };
        let mut guard = slot.lock().unwrap();

        // Checked immediately after acquiring the lock (before touching a possibly-stale
        // session, and before a fresh `Session::start`'s IVF parse) -- the point is to bail as
        // soon as possible once a request another thread already superseded finally gets its
        // turn, not just mid-decode.
        if cancel_flag.load(Ordering::SeqCst) {
            return Err(DecodeSessionError::Cancelled);
        }

        let reusable = guard.as_ref().is_some_and(|s| {
            s.byte_cache_identity == byte_cache_identity && s.can_serve(frame_index)
        });
        if !reusable {
            *guard = Some(Session::start(byte_cache_identity, data)?);
        }

        let session = guard.as_mut().expect("just ensured Some above");
        let frame = session.advance_to(frame_index, cancel_flag)?;
        Ok(to_wire(&frame))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode_bridge;
    use crate::test_support::AV1_IVF_FIXTURE;

    fn identity() -> usize {
        1 // fixed fake ByteCache identity for tests -- data is passed directly, not via Core
    }

    fn no_cancel() -> AtomicBool {
        AtomicBool::new(false)
    }

    #[test]
    fn forward_sequential_matches_from_scratch_decode() {
        let sessions = DecodeSessions::new();
        for i in 0..10 {
            let via_session = sessions
                .get_decoded_frame_yuv(StreamId::A, identity(), AV1_IVF_FIXTURE, i, &no_cancel())
                .unwrap();
            let via_scratch = decode_bridge::get_decoded_frame_yuv(AV1_IVF_FIXTURE, i).unwrap();
            assert_eq!(
                via_session.bytes, via_scratch.bytes,
                "frame {i}: session-continued decode should byte-for-byte match a from-scratch decode"
            );
            assert_eq!(via_session.descriptor.width, via_scratch.descriptor.width);
            assert_eq!(via_session.descriptor.height, via_scratch.descriptor.height);
        }
    }

    #[test]
    fn repeat_request_for_same_frame_is_served_without_redecoding() {
        let sessions = DecodeSessions::new();
        let first = sessions
            .get_decoded_frame_yuv(StreamId::A, identity(), AV1_IVF_FIXTURE, 5, &no_cancel())
            .unwrap();
        let second = sessions
            .get_decoded_frame_yuv(StreamId::A, identity(), AV1_IVF_FIXTURE, 5, &no_cancel())
            .unwrap();
        assert_eq!(first.bytes, second.bytes);
    }

    #[test]
    fn non_monotonic_scrub_still_matches_from_scratch_decode() {
        // Real usage isn't strictly sequential -- filmstrip clicks jump around. Every result
        // (whether served by continuing forward or by a full restart on backward seeks) must
        // still be correct.
        let sessions = DecodeSessions::new();
        for i in [0usize, 20, 5, 15, 3, 3, 25] {
            let via_session = sessions
                .get_decoded_frame_yuv(StreamId::A, identity(), AV1_IVF_FIXTURE, i, &no_cancel())
                .unwrap();
            let via_scratch = decode_bridge::get_decoded_frame_yuv(AV1_IVF_FIXTURE, i).unwrap();
            assert_eq!(
                via_session.bytes, via_scratch.bytes,
                "frame {i} (non-monotonic scrub) should match a from-scratch decode"
            );
        }
    }

    #[test]
    fn different_byte_cache_identity_starts_a_fresh_session() {
        let sessions = DecodeSessions::new();
        sessions
            .get_decoded_frame_yuv(StreamId::A, 111, AV1_IVF_FIXTURE, 20, &no_cancel())
            .unwrap();
        // A different identity (simulating the stream being closed and a different file opened)
        // must not reuse the old session's decoder position -- frame 0 must still be servable
        // (it would fail/misdecode if we tried to "continue forward" using a session that had
        // already fed 21 frames of a stream this call doesn't know about).
        let result = sessions
            .get_decoded_frame_yuv(StreamId::A, 222, AV1_IVF_FIXTURE, 0, &no_cancel())
            .unwrap();
        let reference = decode_bridge::get_decoded_frame_yuv(AV1_IVF_FIXTURE, 0).unwrap();
        assert_eq!(result.bytes, reference.bytes);
    }

    #[test]
    fn streams_a_and_b_have_independent_sessions() {
        let sessions = DecodeSessions::new();
        sessions
            .get_decoded_frame_yuv(StreamId::A, identity(), AV1_IVF_FIXTURE, 20, &no_cancel())
            .unwrap();
        // Stream B's first request (frame 0) must not be affected by A's session having already
        // advanced past frame 0.
        let result = sessions
            .get_decoded_frame_yuv(StreamId::B, identity(), AV1_IVF_FIXTURE, 0, &no_cancel())
            .unwrap();
        let reference = decode_bridge::get_decoded_frame_yuv(AV1_IVF_FIXTURE, 0).unwrap();
        assert_eq!(result.bytes, reference.bytes);
    }

    #[test]
    fn out_of_range_frame_index_is_a_real_error() {
        let sessions = DecodeSessions::new();
        let err = sessions
            .get_decoded_frame_yuv(
                StreamId::A,
                identity(),
                AV1_IVF_FIXTURE,
                999_999,
                &no_cancel(),
            )
            .unwrap_err();
        match err {
            DecodeSessionError::Other(message) => {
                assert!(
                    message.contains("out of range"),
                    "unexpected error: {message}"
                )
            }
            DecodeSessionError::Cancelled => panic!("expected Other, got Cancelled"),
        }
    }

    fn expect_other(err: DecodeSessionError) -> String {
        match err {
            DecodeSessionError::Other(message) => message,
            DecodeSessionError::Cancelled => panic!("expected Other, got Cancelled"),
        }
    }

    #[test]
    fn bytes_that_are_not_ivf_are_an_error_not_a_panic() {
        let sessions = DecodeSessions::new();
        let err = sessions
            .get_decoded_frame_yuv(StreamId::A, identity(), b"not an ivf file", 0, &no_cancel())
            .unwrap_err();
        let message = expect_other(err);
        assert!(message.contains("IVF parse error"), "{message}");
    }

    /// The pre-cancelled test above stops at `get_decoded_frame_yuv`'s own check and never reaches
    /// `advance_to`'s per-packet checkpoint, which is what stops a superseded scrub mid-decode.
    #[test]
    fn cancel_inside_advance_to_stops_before_feeding_a_packet() {
        let mut session = Session::start(identity(), AV1_IVF_FIXTURE).unwrap();
        session.advance_to(2, &no_cancel()).unwrap();
        let fed = session.fed_count;
        let err = session.advance_to(10, &AtomicBool::new(true)).unwrap_err();
        assert!(matches!(err, DecodeSessionError::Cancelled));
        assert_eq!(session.fed_count, fed, "no packet fed after the cancel");
        // The session stays usable: the next request continues from where it stopped.
        let frame = session.advance_to(10, &no_cancel()).unwrap();
        let reference = decode_bridge::get_decoded_frame_yuv(AV1_IVF_FIXTURE, 10).unwrap();
        assert_eq!(to_wire(&frame).bytes, reference.bytes);
    }

    /// More IVF packets than pictures: a packet holding only a temporal delimiter produces no
    /// output, so the last index is never decoded. The session must fall through to the
    /// end-of-stream drain and then report it, not hang or return a neighbouring frame.
    #[test]
    fn packet_without_a_picture_drains_then_reports_the_missing_frame() {
        let (_hdr, frames) = parse_ivf_frames(AV1_IVF_FIXTURE).unwrap();
        let td_only: &[u8] = &[0x12, 0x00];
        let stream = crate::test_support::ivf_of_chunks(&[
            &frames[0].data,
            &frames[1].data,
            &frames[2].data,
            td_only,
        ]);
        let mut session = Session::start(identity(), &stream).unwrap();

        let message = expect_other(session.advance_to(3, &no_cancel()).unwrap_err());
        assert_eq!(message, "decoder produced only 3 frame(s), needed index 3");
        assert!(session.flushed, "the end-of-stream drain ran");
        assert_eq!(session.fed_count, 4);

        // Earlier frames are still served correctly, by a restart since the session is past them.
        let sessions = DecodeSessions::new();
        let frame2 = sessions
            .get_decoded_frame_yuv(StreamId::A, identity(), &stream, 2, &no_cancel())
            .unwrap();
        let reference = decode_bridge::get_decoded_frame_yuv(AV1_IVF_FIXTURE, 2).unwrap();
        assert_eq!(frame2.bytes, reference.bytes);
    }

    /// A packet the decoder rejects is an error for that frame (as for a from-scratch decode),
    /// and the frame before it is still served.
    #[test]
    fn packet_the_decoder_rejects_is_an_error() {
        let stream = crate::test_support::stream_with_an_undecodable_frame();
        let sessions = DecodeSessions::new();
        let frame0 = sessions
            .get_decoded_frame_yuv(StreamId::A, identity(), &stream, 0, &no_cancel())
            .unwrap();
        let reference = decode_bridge::get_decoded_frame_yuv(&stream, 0).unwrap();
        assert_eq!(frame0.bytes, reference.bytes);

        let err = sessions
            .get_decoded_frame_yuv(StreamId::A, identity(), &stream, 1, &no_cancel())
            .unwrap_err();
        let message = expect_other(err);
        assert!(message.starts_with("decode send:"), "{message}");
        assert!(decode_bridge::get_decoded_frame_yuv(&stream, 1).is_err());
    }

    /// Real regression coverage for the axis-6 cancellation wiring: a flag already set before the
    /// call starts must stop `advance_to` before it decodes anything, not just theoretically be
    /// checked somewhere in the loop. Pre-setting the flag (rather than flipping it mid-decode
    /// from another thread) keeps this deterministic while still exercising the real
    /// `Ordering::SeqCst` load path `get_decoded_frame_yuv`/`advance_to` use.
    #[test]
    fn pre_cancelled_request_returns_cancelled_not_a_partial_decode() {
        let sessions = DecodeSessions::new();
        let cancel_flag = AtomicBool::new(true);
        let err = sessions
            .get_decoded_frame_yuv(StreamId::A, identity(), AV1_IVF_FIXTURE, 5, &cancel_flag)
            .unwrap_err();
        assert!(matches!(err, DecodeSessionError::Cancelled));
    }

    /// The fixture's first `n` frames as a stream of their own -- enough to exercise every path
    /// while keeping each from-scratch reference decode cheap.
    fn first_frames(n: usize) -> Vec<u8> {
        let (_hdr, frames) = parse_ivf_frames(AV1_IVF_FIXTURE).unwrap();
        let chunks: Vec<&[u8]> = frames[..n].iter().map(|f| &f.data[..]).collect();
        crate::test_support::ivf_of_chunks(&chunks)
    }

    /// Every frame of `stream` decoded from scratch, the oracle the session must match.
    fn references(stream: &[u8], n: usize) -> Vec<Vec<u8>> {
        (0..n)
            .map(|i| {
                decode_bridge::get_decoded_frame_yuv(stream, i)
                    .unwrap()
                    .bytes
            })
            .collect()
    }

    /// (fed_count, decoded_count) of a stream's live session.
    fn position(sessions: &DecodeSessions, stream: StreamId) -> (usize, usize) {
        let slot = match stream {
            StreamId::A => &sessions.a,
            StreamId::B => &sessions.b,
        };
        let guard = slot.lock().unwrap();
        let session = guard.as_ref().expect("a session exists");
        (session.fed_count, session.decoded_count)
    }

    /// Boundary values for the index: the last frame is served, one past it and `usize::MAX`
    /// are refused with the frame count, and a stream with no frames refuses index 0.
    #[test]
    fn frame_index_boundaries_are_served_or_refused_with_the_frame_count() {
        let stream = first_frames(4);
        let refs = references(&stream, 4);
        let sessions = DecodeSessions::new();
        let last = sessions
            .get_decoded_frame_yuv(StreamId::A, identity(), &stream, 3, &no_cancel())
            .unwrap();
        assert_eq!(last.bytes, refs[3]);
        for index in [4, 5, usize::MAX] {
            let fresh = DecodeSessions::new();
            let err = fresh
                .get_decoded_frame_yuv(StreamId::B, identity(), &stream, index, &no_cancel())
                .unwrap_err();
            assert_eq!(
                expect_other(err),
                format!("frame_index {index} out of range (stream has 4 frames)")
            );
        }
        let header_only = crate::test_support::ivf_of_chunks(&[]);
        let err = DecodeSessions::new()
            .get_decoded_frame_yuv(StreamId::A, identity(), &header_only, 0, &no_cancel())
            .unwrap_err();
        assert_eq!(
            expect_other(err),
            "frame_index 0 out of range (stream has 0 frames)"
        );
    }

    /// `usize::MAX` on a stream that already has a session is refused with the frame count, and
    /// the session is kept where it was rather than restarted (#750).
    #[test]
    fn the_largest_index_on_a_live_session_is_refused_without_a_restart() {
        let stream = first_frames(4);
        let sessions = DecodeSessions::new();
        sessions
            .get_decoded_frame_yuv(StreamId::A, identity(), &stream, 0, &no_cancel())
            .unwrap();
        let before = position(&sessions, StreamId::A);
        // White-box mark: a restarted session starts with `flushed` false.
        sessions.a.lock().unwrap().as_mut().unwrap().flushed = true;
        let err = sessions
            .get_decoded_frame_yuv(StreamId::A, identity(), &stream, usize::MAX, &no_cancel())
            .unwrap_err();
        assert_eq!(
            expect_other(err),
            format!(
                "frame_index {} out of range (stream has 4 frames)",
                usize::MAX
            )
        );
        assert_eq!(position(&sessions, StreamId::A), before);
        assert!(
            sessions.a.lock().unwrap().as_ref().unwrap().flushed,
            "not restarted"
        );
    }

    /// The reuse rule's boundary: after serving `k`, any index from `decoded_count - 1` on is
    /// served by the same decoder (its position only moves forward), and `decoded_count - 2` is
    /// a backward seek that restarts it from the first packet. Every answer is the from-scratch
    /// frame either way.
    #[test]
    fn a_backward_seek_restarts_and_anything_else_continues() {
        let stream = first_frames(6);
        let refs = references(&stream, 6);
        let sessions = DecodeSessions::new();
        let get = |index| {
            sessions
                .get_decoded_frame_yuv(StreamId::A, identity(), &stream, index, &no_cancel())
                .unwrap()
                .bytes
        };
        assert_eq!(get(3), refs[3]);
        let (fed, decoded) = position(&sessions, StreamId::A);
        assert!(
            decoded >= 4 && fed >= decoded,
            "fed {fed} decoded {decoded}"
        );

        // The newest decoded frame: served again by the same session. A restart would land on
        // the same position, so mark the session first (white-box: a fresh session starts with
        // `flushed` false) and check the mark survives.
        sessions.a.lock().unwrap().as_mut().unwrap().flushed = true;
        assert_eq!(get(decoded - 1), refs[decoded - 1]);
        assert_eq!(position(&sessions, StreamId::A), (fed, decoded));
        assert!(
            sessions.a.lock().unwrap().as_ref().unwrap().flushed,
            "not restarted"
        );
        sessions.a.lock().unwrap().as_mut().unwrap().flushed = false;

        // One further back: the session restarts, so it has fed fewer packets than before.
        assert_eq!(get(decoded - 2), refs[decoded - 2]);
        let (fed_after, decoded_after) = position(&sessions, StreamId::A);
        assert!(fed_after < fed, "restarted: fed {fed_after} < {fed}");
        assert_eq!(decoded_after, decoded - 1);
    }

    /// A request the session refuses (out of range) leaves its position alone, and the next
    /// request continues forward from there instead of restarting.
    #[test]
    fn a_refused_request_keeps_the_session_where_it_was() {
        let stream = first_frames(6);
        let refs = references(&stream, 6);
        let sessions = DecodeSessions::new();
        let get = |index| {
            sessions.get_decoded_frame_yuv(StreamId::A, identity(), &stream, index, &no_cancel())
        };
        assert_eq!(get(2).unwrap().bytes, refs[2]);
        let before = position(&sessions, StreamId::A);
        assert!(get(6).is_err());
        assert_eq!(position(&sessions, StreamId::A), before);
        assert_eq!(get(4).unwrap().bytes, refs[4]);
        let (fed, _) = position(&sessions, StreamId::A);
        assert!(fed > before.0, "continued forward from {before:?}");
    }

    /// White-box guard: `advance_to` asked for an index the session already served past and
    /// pruned (`can_serve` keeps `get_decoded_frame_yuv` from ever asking) refuses with the
    /// internal-error message instead of answering with a neighbouring frame, and leaves the
    /// session untouched: the index it last served and the ones after it are still correct.
    #[test]
    fn an_index_already_pruned_is_refused_not_answered_with_another_frame() {
        let stream = first_frames(6);
        let refs = references(&stream, 6);
        let mut session = Session::start(identity(), &stream).unwrap();
        let served = session.advance_to(3, &no_cancel()).unwrap();
        assert_eq!(to_wire(&served).bytes, refs[3]);
        let state = |s: &Session| {
            let held: Vec<usize> = s.pending.iter().map(|(i, _)| *i).collect();
            (s.fed_count, s.decoded_count, held, s.flushed)
        };
        let before = state(&session);
        assert_eq!(before.2, [3], "only the served frame is kept");
        for index in [0, 1, 2] {
            assert!(!session.can_serve(index), "index {index}");
            let message = expect_other(session.advance_to(index, &no_cancel()).unwrap_err());
            assert_eq!(
                message,
                "internal error: session advanced past frame_index without capturing it \
                 (please report)",
                "index {index}"
            );
            assert_eq!(state(&session), before, "index {index}: nothing changed");
        }
        assert_eq!(
            to_wire(&session.advance_to(3, &no_cancel()).unwrap()).bytes,
            refs[3]
        );
        assert_eq!(
            to_wire(&session.advance_to(5, &no_cancel()).unwrap()).bytes,
            refs[5]
        );
    }

    /// The end-of-stream drain has its own cancel checkpoint and runs at most once. Stream
    /// `[f0, temporal delimiter, f1]` has 3 packets and 2 pictures: serving index 1 feeds every
    /// packet without draining, so asking for index 2 goes straight to the drain. A cancel there
    /// stops before draining (and leaves it to the next request); the next request drains and
    /// reports the missing picture; a third does not drain again.
    #[test]
    fn the_end_of_stream_drain_can_be_cancelled_and_runs_once() {
        let (_hdr, frames) = parse_ivf_frames(AV1_IVF_FIXTURE).unwrap();
        let td_only: &[u8] = &[0x12, 0x00];
        let stream =
            crate::test_support::ivf_of_chunks(&[&frames[0].data, td_only, &frames[1].data]);
        let mut session = Session::start(identity(), &stream).unwrap();
        let frame1 = session.advance_to(1, &no_cancel()).unwrap();
        let reference = decode_bridge::get_decoded_frame_yuv(AV1_IVF_FIXTURE, 1).unwrap();
        assert_eq!(to_wire(&frame1).bytes, reference.bytes);
        assert_eq!((session.fed_count, session.decoded_count), (3, 2));
        assert!(!session.flushed);

        let err = session.advance_to(2, &AtomicBool::new(true)).unwrap_err();
        assert!(matches!(err, DecodeSessionError::Cancelled));
        assert!(
            !session.flushed,
            "a cancelled drain is left for the next request"
        );

        for _ in 0..2 {
            let message = expect_other(session.advance_to(2, &no_cancel()).unwrap_err());
            assert_eq!(message, "decoder produced only 2 frame(s), needed index 2");
            assert!(session.flushed);
            assert_eq!(session.decoded_count, 2);
        }
        // Once drained, a cancel no longer matters at the end of the stream: there is nothing
        // left to do, so the answer is the missing picture, not `Cancelled`.
        let message = expect_other(session.advance_to(2, &AtomicBool::new(true)).unwrap_err());
        assert_eq!(message, "decoder produced only 2 frame(s), needed index 2");
        // Frame 1 is still the one served for its index after all that.
        let again = session.advance_to(1, &no_cancel()).unwrap();
        assert_eq!(to_wire(&again).bytes, reference.bytes);
    }

    /// Requests from several threads at once: the same stream's requests take turns on its lock
    /// and the two streams run side by side; every answer is still the from-scratch frame.
    #[test]
    fn concurrent_requests_on_both_streams_get_the_right_frames() {
        let stream = first_frames(5);
        let refs = references(&stream, 5);
        let sessions = DecodeSessions::new();
        std::thread::scope(|scope| {
            for (t, order) in [[0, 4, 2], [4, 1, 3], [3, 3, 0], [2, 0, 4]]
                .iter()
                .enumerate()
            {
                let (sessions, stream, refs) = (&sessions, &stream, &refs);
                scope.spawn(move || {
                    let id = if t % 2 == 0 { StreamId::A } else { StreamId::B };
                    for &index in order {
                        let frame = sessions
                            .get_decoded_frame_yuv(id, identity(), stream, index, &no_cancel())
                            .unwrap();
                        assert_eq!(frame.bytes, refs[index], "thread {t} frame {index}");
                    }
                });
            }
        });
    }

    #[derive(Debug, Clone, Copy)]
    struct Request {
        on_b: bool,
        identity: usize,
        index: usize,
    }

    fn requests() -> impl proptest::strategy::Strategy<Value = Vec<Request>> {
        use proptest::prelude::*;
        proptest::collection::vec(
            (any::<bool>(), 1usize..=2, 0usize..6).prop_map(|(on_b, identity, index)| Request {
                on_b,
                identity,
                index,
            }),
            1..10,
        )
    }

    proptest::proptest! {
        #![proptest_config(proptest::prelude::ProptestConfig::with_cases(24))]

        /// Model-based: any sequence of requests -- either stream, a changing file identity,
        /// indices in any order, repeats -- gets exactly the from-scratch frame each time, and
        /// after every answer the session holds only the frames from the one it served up to
        /// the newest decoded, in order (bounded memory, nothing stale).
        #[test]
        fn any_request_sequence_gets_the_from_scratch_frames(sequence in requests()) {
            thread_local! {
                static ORACLE: (Vec<u8>, Vec<Vec<u8>>) = {
                    let stream = first_frames(6);
                    let refs = references(&stream, 6);
                    (stream, refs)
                };
            }
            ORACLE.with(|(stream, refs)| {
                let sessions = DecodeSessions::new();
                for r in &sequence {
                    let id = if r.on_b { StreamId::B } else { StreamId::A };
                    let frame = sessions
                        .get_decoded_frame_yuv(id, r.identity, stream, r.index, &no_cancel())
                        .unwrap();
                    proptest::prop_assert_eq!(&frame.bytes, &refs[r.index], "{:?}", r);

                    let slot = if r.on_b { &sessions.b } else { &sessions.a };
                    let guard = slot.lock().unwrap();
                    let s = guard.as_ref().unwrap();
                    proptest::prop_assert_eq!(s.byte_cache_identity, r.identity);
                    proptest::prop_assert!(s.decoded_count <= s.fed_count);
                    let held: Vec<usize> = s.pending.iter().map(|(i, _)| *i).collect();
                    let want: Vec<usize> = (r.index..s.decoded_count).collect();
                    proptest::prop_assert_eq!(held, want);
                }
                Ok(())
            })?;
        }
    }
}
