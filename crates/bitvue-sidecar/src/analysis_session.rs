//! Shared per-stream [`StreamAnalyzer`] sessions behind the AV1 frame analysis commands
//! (`get_frame_analysis`, `get_residual_analysis`, `get_deblocking_analysis`,
//! `get_coding_flow_analysis`, `get_codec_extended_info`).
//!
//! The coding units of a frame can only be decoded with the state of the frames before it, so each
//! command used to either decode the frame on its own (wrong for almost every inter frame of a
//! real stream) or would have to decode the whole stream up to it on every call. A session keeps
//! that work: the five commands share one analyzer per open stream, so stepping through frames
//! decodes each frame once.
//!
//! **Identity.** A session is found by a fingerprint of the file's content (length plus a 64-bit
//! hash of every byte), not by the address of the buffer or the path: the commands receive a fresh
//! copy of the bytes on every call, and a reopened file of different content must never be served
//! by an old session. At most [`MAX_SESSIONS`] streams are kept (stream A and B); the least
//! recently used one is dropped.
//!
//! **Thread safety.** Requests run on separate threads. Requests for the same stream serialize on
//! that stream's analyzer; different streams do not contend.

use bitvue_av1_codec::overlay_extraction::{ParsedFrame, StreamAnalyzer};
use std::sync::{Arc, Mutex, OnceLock};

/// Streams kept at once.
const MAX_SESSIONS: usize = 2;

/// Why a frame could not be analyzed.
#[derive(Debug)]
pub enum AnalysisError {
    /// No sequence header in the stream's first packets: nothing can be decoded.
    NoSequenceHeader,
    Other(String),
}

impl std::fmt::Display for AnalysisError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AnalysisError::NoSequenceHeader => {
                write!(f, "no sequence header found in the first few frames")
            }
            AnalysisError::Other(message) => f.write_str(message),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Fingerprint {
    len: usize,
    hash: u64,
}

/// Length and a hash of every byte, eight at a time.
fn fingerprint(data: &[u8]) -> Fingerprint {
    const K: u64 = 0x9e37_79b9_7f4a_7c15;
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    let (words, remainder) = data.as_chunks::<8>();
    for chunk in words {
        let word = u64::from_le_bytes(*chunk);
        hash = (hash ^ word).wrapping_mul(K).rotate_left(29);
    }
    for &byte in remainder {
        hash = (hash ^ u64::from(byte)).wrapping_mul(K).rotate_left(29);
    }
    Fingerprint {
        len: data.len(),
        hash,
    }
}

struct Entry<T> {
    key: Fingerprint,
    session: Arc<Mutex<T>>,
}

/// At most [`MAX_SESSIONS`] values by key, most recently used last. Generic over the value only so
/// the tests can drive the cache with a value they control (creation order, failures, drops); the
/// commands use it with [`StreamAnalyzer`].
struct SessionCache<T> {
    entries: Mutex<Vec<Entry<T>>>,
}

impl<T> Default for SessionCache<T> {
    fn default() -> Self {
        Self {
            entries: Mutex::new(Vec::new()),
        }
    }
}

impl<T> SessionCache<T> {
    /// The value for `key`, built with `create` if there is none. `create` runs outside the lock:
    /// building one stream's value must not block other streams.
    fn get_or_create<E>(
        &self,
        key: Fingerprint,
        create: impl FnOnce() -> Result<T, E>,
    ) -> Result<Arc<Mutex<T>>, E> {
        if let Some(found) = self.touch(key) {
            return Ok(found);
        }
        let session = Arc::new(Mutex::new(create()?));
        let mut entries = self.entries.lock().unwrap_or_else(|p| p.into_inner());
        // Another thread may have created it in the meantime: keep that one.
        if let Some(position) = entries.iter().position(|e| e.key == key) {
            let entry = entries.remove(position);
            let found = Arc::clone(&entry.session);
            entries.push(entry);
            return Ok(found);
        }
        entries.push(Entry {
            key,
            session: Arc::clone(&session),
        });
        while entries.len() > MAX_SESSIONS {
            entries.remove(0);
        }
        Ok(session)
    }

    /// The value for `key`, marked most recently used.
    fn touch(&self, key: Fingerprint) -> Option<Arc<Mutex<T>>> {
        let mut entries = self.entries.lock().unwrap_or_else(|p| p.into_inner());
        let position = entries.iter().position(|e| e.key == key)?;
        let entry = entries.remove(position);
        let found = Arc::clone(&entry.session);
        entries.push(entry);
        Some(found)
    }
}

/// Sessions, most recently used last.
#[derive(Default)]
pub struct AnalysisSessions {
    cache: SessionCache<StreamAnalyzer>,
}

impl AnalysisSessions {
    pub fn new() -> Self {
        Self::default()
    }

    /// The analysis of packet `frame_index` of the IVF file `data`.
    pub fn analyze(
        &self,
        data: &[u8],
        frame_index: usize,
    ) -> Result<Arc<ParsedFrame>, AnalysisError> {
        let key = fingerprint(data);
        let analyzer = self.analyzer_for(key, data)?;
        let mut analyzer = analyzer
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        analyzer
            .analyze(frame_index)
            .map_err(|e| AnalysisError::Other(e.to_string()))
    }

    fn analyzer_for(
        &self,
        key: Fingerprint,
        data: &[u8],
    ) -> Result<Arc<Mutex<StreamAnalyzer>>, AnalysisError> {
        self.cache.get_or_create(key, || {
            StreamAnalyzer::new(data).map_err(|e| {
                let message = e.to_string();
                if message.contains("no sequence header") {
                    AnalysisError::NoSequenceHeader
                } else {
                    AnalysisError::Other(message)
                }
            })
        })
    }
}

/// The process-wide sessions the commands use.
pub fn sessions() -> &'static AnalysisSessions {
    static SESSIONS: OnceLock<AnalysisSessions> = OnceLock::new();
    SESSIONS.get_or_init(AnalysisSessions::new)
}

/// The analysis of packet `frame_index` of `data`, from the shared sessions.
pub fn analyzed_frame(data: &[u8], frame_index: usize) -> Result<Arc<ParsedFrame>, AnalysisError> {
    sessions().analyze(data, frame_index)
}

#[cfg(test)]
mod tests {
    use super::*;
    use bitvue_av1_codec::overlay_extraction::{frame_provenance, Provenance};

    const RAV1E: &[u8] = include_bytes!("../../../test_data/av1_rav1e_testsrc2.ivf");
    const SVT: &[u8] = include_bytes!("../../../test_data/av1_svtav1_testsrc2.ivf");

    #[test]
    fn the_fingerprint_follows_the_content() {
        let copy = RAV1E.to_vec();
        assert_eq!(fingerprint(RAV1E), fingerprint(&copy));
        assert_ne!(fingerprint(RAV1E), fingerprint(SVT));
        let mut changed = RAV1E.to_vec();
        let middle = changed.len() / 2;
        changed[middle] ^= 1;
        assert_ne!(fingerprint(RAV1E), fingerprint(&changed));
        // A change in the tail that is not a multiple of eight bytes.
        let mut tail = RAV1E.to_vec();
        *tail.last_mut().unwrap() ^= 1;
        assert_ne!(fingerprint(RAV1E), fingerprint(&tail));
    }

    #[test]
    fn frames_of_a_stream_are_analyzed_with_the_state_of_the_frames_before_them() {
        let sessions = AnalysisSessions::new();
        // Out of order on purpose: the state must come from decoding forward, not from the order of
        // the requests.
        for index in [7, 2, 11, 0, 5] {
            let frame = sessions.analyze(RAV1E, index).unwrap();
            assert_eq!(
                frame_provenance(&frame),
                Provenance::Verified,
                "packet {index}"
            );
        }
    }

    #[test]
    fn a_reopened_file_of_different_content_gets_its_own_session() {
        let sessions = AnalysisSessions::new();
        let a = sessions.analyze(RAV1E, 3).unwrap();
        let b = sessions.analyze(SVT, 3).unwrap();
        assert_ne!(a.dimensions.sb_size, 0);
        assert_ne!(
            (a.tile_data.len(), a.order_hint),
            (b.tile_data.len(), b.order_hint),
            "two different streams must not share a session"
        );
        // Asking for the first stream again is served by its own (still cached) session.
        let again = sessions.analyze(RAV1E, 3).unwrap();
        assert!(Arc::ptr_eq(&a, &again));
    }

    #[test]
    fn at_most_two_streams_are_kept() {
        let sessions = AnalysisSessions::new();
        let first = sessions.analyze(RAV1E, 1).unwrap();
        sessions.analyze(SVT, 1).unwrap();
        let mut other = RAV1E.to_vec();
        let last = other.len() - 1;
        other[last] ^= 1; // a third stream (a different hash), still valid for the first packets
        sessions.analyze(&other, 1).unwrap();
        // The first stream was the least recently used: it is decoded again, not served.
        let again = sessions.analyze(RAV1E, 1).unwrap();
        assert!(!Arc::ptr_eq(&first, &again));
    }

    /// A cached value that records its own drop.
    struct Tagged {
        tag: &'static str,
        dropped: Arc<Mutex<Vec<&'static str>>>,
    }

    impl Drop for Tagged {
        fn drop(&mut self) {
            self.dropped.lock().unwrap().push(self.tag);
        }
    }

    fn key(n: usize) -> Fingerprint {
        Fingerprint { len: n, hash: 0 }
    }

    fn keys(cache: &SessionCache<Tagged>) -> Vec<usize> {
        cache
            .entries
            .lock()
            .unwrap()
            .iter()
            .map(|e| e.key.len)
            .collect()
    }

    fn tag(session: &Arc<Mutex<Tagged>>) -> &'static str {
        session.lock().unwrap().tag
    }

    fn create_ok(
        tag: &'static str,
        dropped: &Arc<Mutex<Vec<&'static str>>>,
    ) -> Result<Tagged, String> {
        Ok(Tagged {
            tag,
            dropped: Arc::clone(dropped),
        })
    }

    /// Both threads miss the cache and both build a value (the barrier is inside `create`, so
    /// neither can pass it before the other has missed); the one that loses the insert takes the
    /// other's value and drops its own.
    #[test]
    fn two_threads_creating_the_same_session_at_once_share_one() {
        let cache = SessionCache::<Tagged>::default();
        let dropped = Arc::new(Mutex::new(Vec::new()));
        let barrier = std::sync::Barrier::new(2);
        let run = |tag| {
            cache.get_or_create(key(1), || {
                barrier.wait();
                create_ok(tag, &dropped)
            })
        };
        let (a, b) = std::thread::scope(|s| {
            let a = s.spawn(|| run("a"));
            let b = s.spawn(|| run("b"));
            (a.join().unwrap().unwrap(), b.join().unwrap().unwrap())
        });
        assert!(
            Arc::ptr_eq(&a, &b),
            "both threads must get the same session"
        );
        assert_eq!(keys(&cache), [1], "one entry for the key");
        let kept = tag(&a);
        let discarded = if kept == "a" { "b" } else { "a" };
        assert_eq!(
            *dropped.lock().unwrap(),
            [discarded],
            "the loser's value is dropped"
        );
        drop((a, b));
        drop(cache);
        assert_eq!(*dropped.lock().unwrap(), [discarded, kept]);
    }

    /// The same race with a fixed order: `late` misses the cache, `early` inserts, then `late`
    /// builds its value. `late` must get `early`'s value, and its own is dropped before it returns.
    #[test]
    fn the_session_inserted_first_wins_the_race() {
        let cache = SessionCache::<Tagged>::default();
        let dropped = Arc::new(Mutex::new(Vec::new()));
        let barrier = std::sync::Barrier::new(2);
        let (inserted_tx, inserted_rx) = std::sync::mpsc::channel();
        std::thread::scope(|s| {
            let (cache, dropped, barrier) = (&cache, &dropped, &barrier);
            let late = s.spawn(move || {
                cache.get_or_create(key(1), || {
                    barrier.wait(); // `late` has missed the cache
                    inserted_rx.recv().unwrap(); // `early` has inserted
                    create_ok("late", dropped)
                })
            });
            let early = s.spawn(move || {
                let session = cache.get_or_create(key(1), || {
                    barrier.wait();
                    create_ok("early", dropped)
                });
                inserted_tx.send(()).unwrap();
                session
            });
            let early = early.join().unwrap().unwrap();
            let late = late.join().unwrap().unwrap();
            assert!(Arc::ptr_eq(&early, &late));
            assert_eq!(tag(&late), "early");
            assert_eq!(*dropped.lock().unwrap(), ["late"]);
            assert_eq!(keys(cache), [1]);
        });
    }

    /// The value found by the race branch is marked most recently used, so the next new stream
    /// evicts the other one.
    #[test]
    fn the_raced_session_becomes_the_most_recently_used() {
        let cache = SessionCache::<Tagged>::default();
        let dropped = Arc::new(Mutex::new(Vec::new()));
        let (missed_tx, missed_rx) = std::sync::mpsc::channel();
        let (go_tx, go_rx) = std::sync::mpsc::channel();
        std::thread::scope(|s| {
            let (cache, dropped) = (&cache, &dropped);
            let late = s.spawn(move || {
                cache.get_or_create(key(1), || {
                    missed_tx.send(()).unwrap();
                    go_rx.recv().unwrap();
                    create_ok("late", dropped)
                })
            });
            missed_rx.recv().unwrap();
            drop(cache.get_or_create(key(1), || create_ok("one", dropped)));
            drop(cache.get_or_create(key(2), || create_ok("two", dropped)));
            assert_eq!(keys(cache), [1, 2]);
            go_tx.send(()).unwrap();
            let late = late.join().unwrap().unwrap();
            assert_eq!(tag(&late), "one");
        });
        assert_eq!(keys(&cache), [2, 1], "the raced key moves to the end");
        drop(cache.get_or_create(key(3), || create_ok("three", &dropped)));
        assert_eq!(keys(&cache), [1, 3], "key 2 is now the least recently used");
        assert_eq!(*dropped.lock().unwrap(), ["late", "two"]);
    }

    #[test]
    fn different_keys_created_at_once_get_their_own_sessions() {
        let cache = SessionCache::<Tagged>::default();
        let dropped = Arc::new(Mutex::new(Vec::new()));
        let barrier = std::sync::Barrier::new(2);
        let run = |n, tag| {
            cache.get_or_create(key(n), || {
                barrier.wait();
                create_ok(tag, &dropped)
            })
        };
        let (a, b) = std::thread::scope(|s| {
            let a = s.spawn(|| run(1, "a"));
            let b = s.spawn(|| run(2, "b"));
            (a.join().unwrap().unwrap(), b.join().unwrap().unwrap())
        });
        assert!(!Arc::ptr_eq(&a, &b));
        assert_eq!((tag(&a), tag(&b)), ("a", "b"));
        let mut cached = keys(&cache);
        cached.sort_unstable();
        assert_eq!(cached, [1, 2]);
        assert!(dropped.lock().unwrap().is_empty());
        // Both are served from the cache now.
        let again = cache.get_or_create(key(1), || -> Result<Tagged, String> {
            panic!("key 1 must be cached")
        });
        assert!(Arc::ptr_eq(&a, &again.unwrap()));
    }

    #[test]
    fn a_failed_creation_is_not_cached_and_leaves_the_others_alone() {
        let cache = SessionCache::<Tagged>::default();
        let dropped = Arc::new(Mutex::new(Vec::new()));
        let one = cache
            .get_or_create(key(1), || create_ok("one", &dropped))
            .unwrap();
        drop(cache.get_or_create(key(2), || create_ok("two", &dropped)));
        let failed = cache.get_or_create(key(3), || Err::<Tagged, _>("broken".to_string()));
        assert_eq!(failed.err().as_deref(), Some("broken"));
        assert_eq!(
            keys(&cache),
            [1, 2],
            "nothing inserted, nothing evicted, order kept"
        );
        // The next request for the failed key tries again.
        let retried = cache
            .get_or_create(key(3), || create_ok("three", &dropped))
            .unwrap();
        assert_eq!(tag(&retried), "three");
        assert_eq!(keys(&cache), [2, 3]);
        // Key 1 was evicted but its caller still holds it: dropped only when the caller lets go.
        assert_eq!(tag(&one), "one");
        assert!(dropped.lock().unwrap().is_empty());
        drop(one);
        assert_eq!(*dropped.lock().unwrap(), ["one"]);
    }

    #[test]
    fn a_creation_failing_while_another_thread_succeeds_does_not_disturb_it() {
        let cache = SessionCache::<Tagged>::default();
        let dropped = Arc::new(Mutex::new(Vec::new()));
        let barrier = std::sync::Barrier::new(2);
        let (ok, failed) = std::thread::scope(|s| {
            let ok = s.spawn(|| {
                cache.get_or_create(key(1), || {
                    barrier.wait();
                    create_ok("ok", &dropped)
                })
            });
            let failed = s.spawn(|| {
                cache.get_or_create(key(1), || {
                    barrier.wait();
                    Err::<Tagged, _>("broken".to_string())
                })
            });
            (ok.join().unwrap(), failed.join().unwrap())
        });
        assert_eq!(tag(&ok.unwrap()), "ok");
        assert_eq!(failed.err().as_deref(), Some("broken"));
        assert_eq!(keys(&cache), [1]);
        assert!(dropped.lock().unwrap().is_empty());
    }

    #[test]
    fn a_stream_without_a_sequence_header_says_so() {
        let sessions = AnalysisSessions::new();
        let no_header = sessions.analyze(&[0u8; 64], 0);
        assert!(no_header.is_err());
    }
}
