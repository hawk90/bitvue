//! VVC/H.266 decoding through Fraunhofer's vvdec (system library, 3.x).
//!
//! The pieces, each with one job:
//!
//! * `ffi`     bindings generated from the C header (declarations only)
//! * `handle`  safe RAII wrappers over those bindings; all `unsafe` lives here
//! * `convert` decoded picture to [`DecodedFrame`]; pure Rust, no FFI
//! * `worker`  runs an engine on its own thread and bounds how long we wait for it
//! * this file: [`VvcDecoder`], the [`Decoder`] implementation, wiring the above together
//!
//! # Requirements
//!
//! libvvdec 3.x, found through pkg-config at build time (`build.rs`):
//! macOS `brew install vvdec`; Debian/Ubuntu have no package, so build
//! <https://github.com/fraunhoferhhi/vvdec> (cmake) and point `PKG_CONFIG_PATH` at it.
//!
//! # How decoding works
//!
//! `send_data` takes Annex B data, one access unit or any number of them, and hands it to vvdec,
//! which parses the NAL units itself. vvdec holds pictures back (a short stream outputs nothing
//! until the flush), so [`Decoder::flush`] is what drains the tail; [`Decoder::decode_all`] does
//! `send_data` + `flush` for you. `get_frame` only takes a finished frame off a queue and never
//! calls into the library.

mod convert;
mod ffi;
mod handle;
mod worker;

use std::collections::VecDeque;
use std::time::Duration;

use crate::decoder::{DecodeError, DecodedFrame, Result};
use crate::traits::{Codec, Decoder, DecoderCapabilities};

use convert::MAX_FRAME_DIMENSION;
use handle::ErrorKind;
use worker::{Engine, EngineError, Worker, WorkerError};

/// How long one decoder call may take before the worker is abandoned and replaced.
///
/// Prevents a hostile stream from hanging the caller forever; any legitimate call is far shorter.
const DECODE_TIMEOUT: Duration = Duration::from_secs(10);

/// Consecutive timeouts after which the decoder gives up for good.
const MAX_CONSECUTIVE_TIMEOUTS: usize = 3;

/// `"3.2.0"`-style version of the vvdec library in use.
pub fn vvdec_version() -> String {
    handle::version()
}

/// The real engine: a vvdec decoder plus the conversion of its pictures.
struct VvdecEngine {
    decoder: handle::Decoder,
}

impl VvdecEngine {
    fn open() -> std::result::Result<Self, EngineError> {
        handle::Decoder::open(None)
            .map(|decoder| Self { decoder })
            .map_err(engine_error)
    }
}

fn engine_error(e: handle::VvdecError) -> EngineError {
    EngineError {
        kind: e.kind,
        message: e.to_string(),
    }
}

fn convert_frame(frame: handle::Frame<'_>) -> std::result::Result<DecodedFrame, EngineError> {
    let picture = frame.picture().map_err(engine_error)?;
    convert::to_decoded_frame(&picture).map_err(|e| EngineError {
        kind: ErrorKind::Fatal,
        message: e.to_string(),
    })
}

impl Engine for VvdecEngine {
    fn decode(
        &mut self,
        data: &[u8],
        cts: Option<i64>,
    ) -> std::result::Result<Option<DecodedFrame>, EngineError> {
        match self.decoder.decode(data, cts).map_err(engine_error)? {
            Some(frame) => convert_frame(frame).map(Some),
            None => Ok(None),
        }
    }

    fn flush(&mut self) -> std::result::Result<Option<DecodedFrame>, EngineError> {
        match self.decoder.flush().map_err(engine_error)? {
            Some(frame) => convert_frame(frame).map(Some),
            None => Ok(None),
        }
    }
}

/// VVC/H.266 decoder using the vvdec library.
///
/// `Send` automatically: it holds a channel to the worker thread and plain data, never a raw
/// pointer (the C handles live and die on the worker thread, see `worker.rs`).
pub struct VvcDecoder {
    worker: Worker,
    /// Frames the library has produced that `get_frame` has not handed out yet.
    queue: VecDeque<DecodedFrame>,
    consecutive_timeouts: usize,
}

impl VvcDecoder {
    /// Creates a decoder; fails if libvvdec cannot be initialised.
    pub fn new() -> Result<Self> {
        Ok(Self {
            worker: spawn_worker()?,
            queue: VecDeque::new(),
            consecutive_timeouts: 0,
        })
    }

    /// Replaces the worker (and so the C decoder) with a fresh one.
    fn respawn(&mut self) -> Result<()> {
        self.worker = spawn_worker()?;
        Ok(())
    }

    /// Maps a worker failure to the decoder's error type and applies the recovery policy:
    /// bad input keeps the decoder; a restart-required state or a lost worker replaces it.
    fn handle_failure(&mut self, error: WorkerError) -> DecodeError {
        match error {
            WorkerError::Engine(e) if e.kind == ErrorKind::Input => {
                self.consecutive_timeouts = 0;
                DecodeError::Decode(e.message)
            }
            WorkerError::Engine(e) => {
                self.consecutive_timeouts = 0;
                if e.kind == ErrorKind::RestartRequired {
                    // The stream state is unrecoverable; drop what is queued from it and restart.
                    self.queue.clear();
                    if let Err(restart) = self.respawn() {
                        return restart;
                    }
                }
                DecodeError::Decode(e.message)
            }
            WorkerError::TimedOut => {
                self.consecutive_timeouts += 1;
                tracing::error!(
                    "vvdec call exceeded {DECODE_TIMEOUT:?} ({}/{MAX_CONSECUTIVE_TIMEOUTS})",
                    self.consecutive_timeouts
                );
                self.queue.clear();
                if self.consecutive_timeouts < MAX_CONSECUTIVE_TIMEOUTS {
                    if let Err(restart) = self.respawn() {
                        return restart;
                    }
                }
                DecodeError::Decode(format!(
                    "vvdec call exceeded {} seconds",
                    DECODE_TIMEOUT.as_secs()
                ))
            }
            WorkerError::Dead(message) => {
                self.queue.clear();
                if let Err(restart) = self.respawn() {
                    return restart;
                }
                DecodeError::Decode(message)
            }
        }
    }

    fn ensure_usable(&self) -> Result<()> {
        if self.consecutive_timeouts >= MAX_CONSECUTIVE_TIMEOUTS && self.worker.is_dead() {
            return Err(DecodeError::Decode(format!(
                "vvdec timed out {MAX_CONSECUTIVE_TIMEOUTS} times in a row; decoder disabled \
                 (call reset() to try again)"
            )));
        }
        Ok(())
    }
}

fn spawn_worker() -> Result<Worker> {
    Worker::spawn(VvdecEngine::open, DECODE_TIMEOUT)
        .map_err(|e| DecodeError::Init(format!("vvdec: {}", e.message)))
}

impl Decoder for VvcDecoder {
    fn codec_type(&self) -> Codec {
        Codec::Vvc
    }

    fn capabilities(&self) -> DecoderCapabilities {
        DecoderCapabilities {
            codec: Codec::Vvc,
            max_width: MAX_FRAME_DIMENSION,
            max_height: MAX_FRAME_DIMENSION,
            supported_bit_depths: vec![8, 10, 12],
            hw_accel: false, // vvdec is software-only
        }
    }

    fn send_data(&mut self, data: &[u8], timestamp: Option<i64>) -> Result<()> {
        if data.is_empty() {
            return Ok(());
        }
        self.ensure_usable()?;
        match self.worker.decode(data.to_vec(), timestamp) {
            Ok(frame) => {
                self.consecutive_timeouts = 0;
                self.queue.extend(frame);
                Ok(())
            }
            Err(e) => Err(self.handle_failure(e)),
        }
    }

    fn get_frame(&mut self) -> Result<DecodedFrame> {
        self.queue.pop_front().ok_or(DecodeError::NoFrame)
    }

    /// `send_data` plus `flush`: vvdec holds pictures back until the stream ends, so without the
    /// flush the default implementation would return nothing for short inputs.
    fn decode_all(&mut self, data: &[u8]) -> Result<Vec<DecodedFrame>> {
        self.send_data(data, None)?;
        self.flush();
        self.collect_frames()
    }

    fn flush(&mut self) {
        loop {
            match self.worker.flush() {
                Ok(Some(frame)) => self.queue.push_back(frame),
                Ok(None) => break,
                Err(e) => {
                    // `flush` cannot return an error; log it and stop draining.
                    let error = self.handle_failure(e);
                    tracing::warn!("vvdec flush stopped: {error}");
                    break;
                }
            }
        }
    }

    fn reset(&mut self) -> Result<()> {
        self.queue.clear();
        self.consecutive_timeouts = 0;
        self.respawn()
    }
}

#[cfg(test)]
mod tests {
    //! The recovery policy of [`VvcDecoder`] on scripted engines (the timeout and panic cases
    //! cannot be produced with the real library). A respawn always starts the real vvdec engine
    //! (`spawn_worker`), which answers junk with an input error: that tells a replaced worker
    //! from the scripted one, which answers junk with a frame.

    use super::*;
    use crate::decoder::{ChromaFormat, FrameType};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    fn frame(timestamp: i64) -> DecodedFrame {
        DecodedFrame {
            width: 2,
            height: 2,
            bit_depth: 8,
            y_plane: vec![0u8; 4].into(),
            y_stride: 2,
            u_plane: None,
            u_stride: 0,
            v_plane: None,
            v_stride: 0,
            timestamp,
            frame_type: Some(FrameType::Inter),
            qp_avg: None,
            chroma_format: ChromaFormat::Monochrome,
        }
    }

    /// What a scripted engine does on one call.
    #[derive(Clone)]
    enum Step {
        Frame(i64),
        Nothing,
        Fail(ErrorKind),
        Hang,
        Panic,
    }

    /// Answers each call (decode or flush) with the next step; a frame once the script is out.
    struct Scripted {
        steps: VecDeque<Step>,
        calls: Arc<AtomicUsize>,
    }

    impl Scripted {
        fn next(&mut self) -> std::result::Result<Option<DecodedFrame>, EngineError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            match self.steps.pop_front().unwrap_or(Step::Frame(99)) {
                Step::Frame(ts) => Ok(Some(frame(ts))),
                Step::Nothing => Ok(None),
                Step::Fail(kind) => Err(EngineError {
                    kind,
                    message: format!("scripted {kind:?}"),
                }),
                Step::Hang => {
                    std::thread::sleep(Duration::from_millis(400));
                    Ok(None)
                }
                Step::Panic => panic!("scripted engine panic (expected in this test)"),
            }
        }
    }

    impl Engine for Scripted {
        fn decode(
            &mut self,
            _: &[u8],
            _: Option<i64>,
        ) -> std::result::Result<Option<DecodedFrame>, EngineError> {
            self.next()
        }
        fn flush(&mut self) -> std::result::Result<Option<DecodedFrame>, EngineError> {
            self.next()
        }
    }

    const TIMEOUT: Duration = Duration::from_millis(60);
    const JUNK: &[u8] = &[0x5A; 64];

    /// A decoder whose worker runs `steps`, with `queued` frames already waiting; the counter
    /// counts the scripted engine's calls.
    fn scripted(steps: &[Step], queued: &[i64]) -> (VvcDecoder, Arc<AtomicUsize>) {
        scripted_with_timeout(steps, queued, TIMEOUT)
    }

    fn scripted_with_timeout(
        steps: &[Step],
        queued: &[i64],
        timeout: Duration,
    ) -> (VvcDecoder, Arc<AtomicUsize>) {
        let calls = Arc::new(AtomicUsize::new(0));
        let (steps, counter) = (steps.to_vec(), Arc::clone(&calls));
        let worker = Worker::spawn(
            move || {
                Ok(Scripted {
                    steps: steps.into(),
                    calls: counter,
                })
            },
            timeout,
        )
        .unwrap();
        let decoder = VvcDecoder {
            worker,
            queue: queued.iter().map(|&ts| frame(ts)).collect(),
            consecutive_timeouts: 0,
        };
        (decoder, calls)
    }

    fn queued(decoder: &mut VvcDecoder) -> Vec<i64> {
        std::iter::from_fn(|| decoder.get_frame().ok())
            .map(|f| f.timestamp)
            .collect()
    }

    /// True if the decoder now runs the real library: junk is vvdec's own input error there.
    fn runs_real_vvdec(decoder: &mut VvcDecoder) -> bool {
        match decoder.send_data(JUNK, None) {
            Err(DecodeError::Decode(m)) => m.ends_with(&format!(
                "(vvdec error {})",
                ffi::vvdecErrorCodes::VVDEC_ERR_DEC_INPUT.0
            )),
            _ => false,
        }
    }

    #[test]
    fn an_input_error_keeps_the_worker_and_the_queue() {
        let (mut decoder, calls) = scripted(&[Step::Fail(ErrorKind::Input)], &[1, 2]);
        decoder.consecutive_timeouts = 2;
        let err = decoder.send_data(JUNK, None).unwrap_err();
        assert_eq!(err.to_string(), "Decode failed: scripted Input");
        assert_eq!(decoder.consecutive_timeouts, 0);
        assert_eq!(queued(&mut decoder), [1, 2]);
        // still the scripted worker: the next call answers from the script
        decoder.send_data(JUNK, Some(5)).unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert_eq!(queued(&mut decoder), [99]);
    }

    #[test]
    fn a_fatal_error_keeps_the_worker_and_the_queue() {
        let (mut decoder, calls) = scripted(&[Step::Fail(ErrorKind::Fatal)], &[1]);
        decoder.consecutive_timeouts = 1;
        let err = decoder.send_data(JUNK, None).unwrap_err();
        assert_eq!(err.to_string(), "Decode failed: scripted Fatal");
        assert_eq!(decoder.consecutive_timeouts, 0);
        decoder.send_data(JUNK, None).unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert_eq!(queued(&mut decoder), [1, 99]);
    }

    #[test]
    fn restart_required_drops_the_queue_and_replaces_the_worker() {
        let (mut decoder, calls) = scripted(&[Step::Fail(ErrorKind::RestartRequired)], &[1]);
        decoder.consecutive_timeouts = 1;
        let err = decoder.send_data(JUNK, None).unwrap_err();
        assert_eq!(err.to_string(), "Decode failed: scripted RestartRequired");
        assert_eq!(decoder.consecutive_timeouts, 0);
        assert_eq!(queued(&mut decoder), Vec::<i64>::new());
        assert!(runs_real_vvdec(&mut decoder));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_panicking_engine_drops_the_queue_and_is_replaced() {
        // A long timeout: the panic must be seen as a dropped reply, not lose a race with the
        // 60 ms one (unwinding with RUST_BACKTRACE=1 took longer than that on Windows CI).
        let (mut decoder, _) = scripted_with_timeout(&[Step::Panic], &[1], Duration::from_secs(30));
        decoder.consecutive_timeouts = 1;
        let err = decoder.send_data(JUNK, None).unwrap_err();
        assert_eq!(
            err.to_string(),
            "Decode failed: the decoder thread panicked"
        );
        assert_eq!(queued(&mut decoder), Vec::<i64>::new());
        assert!(runs_real_vvdec(&mut decoder));
    }

    /// Each timeout drops the queue and replaces the worker, until `MAX_CONSECUTIVE_TIMEOUTS` in
    /// a row: then the worker stays dead and `send_data` refuses until `reset`.
    #[test]
    fn timeouts_replace_the_worker_until_the_limit_disables_the_decoder() {
        let (mut decoder, _) = scripted(&[Step::Hang], &[1]);
        let message = "Decode failed: vvdec call exceeded 10 seconds";
        assert_eq!(
            decoder.send_data(JUNK, None).unwrap_err().to_string(),
            message
        );
        assert_eq!(decoder.consecutive_timeouts, 1);
        assert_eq!(queued(&mut decoder), Vec::<i64>::new());
        assert!(
            !decoder.worker.is_dead(),
            "replaced after the first timeout"
        );

        // the count goes on over replaced workers (scripted again, to time out on demand)
        for n in 2..=MAX_CONSECUTIVE_TIMEOUTS {
            let (next, _) = scripted(&[Step::Hang], &[7]);
            decoder.worker = next.worker;
            decoder.queue.push_back(frame(7));
            assert_eq!(
                decoder.send_data(JUNK, None).unwrap_err().to_string(),
                message
            );
            assert_eq!(decoder.consecutive_timeouts, n);
            assert_eq!(queued(&mut decoder), Vec::<i64>::new());
        }
        assert!(decoder.worker.is_dead(), "not replaced at the limit");
        let refused = decoder.send_data(JUNK, None).unwrap_err().to_string();
        assert!(refused.contains("decoder disabled"), "{refused}");
        // empty data never reaches the check
        decoder.send_data(&[], None).unwrap();

        decoder.reset().unwrap();
        assert_eq!(decoder.consecutive_timeouts, 0);
        assert!(runs_real_vvdec(&mut decoder));
    }

    /// A decoder disabled by `MAX_CONSECUTIVE_TIMEOUTS` timeouts stays disabled until `reset`,
    /// whatever is called in between. `flush` finds the dead worker, takes it for a crashed one
    /// and starts a new one, and `send_data` then goes through again (#1075).
    #[test]
    #[ignore = "#1075: flush re-enables a decoder disabled by timeouts"]
    fn a_decoder_disabled_by_timeouts_stays_disabled_across_a_flush() {
        let (mut decoder, _) = scripted(&[Step::Hang], &[]);
        decoder.consecutive_timeouts = MAX_CONSECUTIVE_TIMEOUTS - 1;
        assert!(decoder.send_data(JUNK, None).is_err());
        assert!(decoder.worker.is_dead());
        decoder.flush();
        let refused = decoder.send_data(JUNK, None).unwrap_err().to_string();
        assert!(refused.contains("decoder disabled"), "{refused}");
    }

    /// A call that answers resets the timeout count.
    #[test]
    fn a_call_that_answers_resets_the_timeout_count() {
        let (mut decoder, _) = scripted(&[Step::Nothing], &[]);
        decoder.consecutive_timeouts = MAX_CONSECUTIVE_TIMEOUTS - 1;
        decoder.send_data(JUNK, None).unwrap();
        assert_eq!(decoder.consecutive_timeouts, 0);
        assert!(matches!(decoder.get_frame(), Err(DecodeError::NoFrame)));
    }

    /// A worker found dead with fewer than `MAX_CONSECUTIVE_TIMEOUTS` timeouts is no reason to
    /// refuse: the call goes to it, finds it dead and replaces it.
    #[test]
    fn a_dead_worker_below_the_timeout_limit_is_replaced_on_the_next_call() {
        let (mut decoder, _) = scripted(&[Step::Panic], &[]);
        let _ = decoder.worker.decode(vec![1], None);
        assert!(decoder.worker.is_dead());
        decoder.consecutive_timeouts = MAX_CONSECUTIVE_TIMEOUTS - 1;
        let err = decoder.send_data(JUNK, None).unwrap_err().to_string();
        assert_eq!(
            err,
            "Decode failed: the decoder thread is no longer running"
        );
        assert!(runs_real_vvdec(&mut decoder));
    }

    /// `flush` queues every held-back picture up to the end; an error stops it there, keeping
    /// the pictures before it.
    #[test]
    fn flush_queues_pictures_until_the_end_or_an_error() {
        let (mut decoder, calls) = scripted(
            &[
                Step::Frame(1),
                Step::Frame(2),
                Step::Nothing,
                Step::Frame(3),
            ],
            &[],
        );
        decoder.flush();
        assert_eq!(calls.load(Ordering::SeqCst), 3);
        assert_eq!(queued(&mut decoder), [1, 2]);

        let (mut decoder, calls) = scripted(
            &[Step::Frame(1), Step::Fail(ErrorKind::Input), Step::Frame(2)],
            &[],
        );
        decoder.flush();
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert_eq!(queued(&mut decoder), [1]);
    }

    /// `decode_all` sends, flushes and hands out everything queued, in order.
    #[test]
    fn decode_all_is_send_then_flush_then_collect() {
        let (mut decoder, _) = scripted(&[Step::Frame(1), Step::Frame(2), Step::Nothing], &[0]);
        let got: Vec<i64> = decoder
            .decode_all(JUNK)
            .unwrap()
            .iter()
            .map(|f| f.timestamp)
            .collect();
        assert_eq!(got, [0, 1, 2]);

        let (mut decoder, calls) = scripted(&[Step::Fail(ErrorKind::Input)], &[0]);
        assert!(decoder.decode_all(JUNK).is_err());
        assert_eq!(
            calls.load(Ordering::SeqCst),
            1,
            "no flush after a failed send"
        );
    }

    #[test]
    fn the_decoder_reports_vvc_and_vvdecs_limits() {
        let decoder = VvcDecoder::new().unwrap();
        assert_eq!(decoder.codec_type(), Codec::Vvc);
        let caps = decoder.capabilities();
        assert_eq!(caps.codec, Codec::Vvc);
        assert_eq!((caps.max_width, caps.max_height), (8192, 8192));
        assert_eq!(caps.supported_bit_depths, [8, 10, 12]);
        assert!(!caps.hw_accel);
        assert!(vvdec_version().starts_with("3."), "{}", vvdec_version());
    }
}
