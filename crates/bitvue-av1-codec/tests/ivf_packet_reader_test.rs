//! `IvfPacketReader` (#939): the packets and the cut do not depend on how the reads are split.
//!
//! The inputs are built here: a crafted packet list whose cut at every byte has a known answer
//! (an independent model below), and the aomenc clip cut at every byte. Readers that return 1 byte
//! per call, a random number of bytes per call, `Interrupted` between reads, or fail, stand in
//! for a `BufReader` at the end of its buffer, a pipe and a broken disk.

use bitvue_av1_codec::ivf::{IVF_FRAME_HEADER_SIZE, IVF_MAX_FRAME_SIZE};
use bitvue_av1_codec::{parse_ivf_packets, IvfFrame, IvfPacketReader, IvfTruncation};
use proptest::prelude::*;
use std::io::{self, Read};

/// Gives at most the next `chunks` sizes' worth of bytes per call (cycling), and `Interrupted`
/// before every read when `interrupt` is set.
struct Chunked<'a> {
    data: &'a [u8],
    chunks: Vec<usize>,
    call: usize,
    interrupt: bool,
    interrupted: bool,
}

impl<'a> Chunked<'a> {
    fn new(data: &'a [u8], chunks: Vec<usize>) -> Self {
        Self {
            data,
            chunks,
            call: 0,
            interrupt: false,
            interrupted: false,
        }
    }
}

impl Read for Chunked<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.interrupt && !self.interrupted {
            self.interrupted = true;
            return Err(io::ErrorKind::Interrupted.into());
        }
        self.interrupted = false;
        let chunk = self.chunks[self.call % self.chunks.len()].max(1);
        self.call += 1;
        let n = chunk.min(buf.len()).min(self.data.len());
        buf[..n].copy_from_slice(&self.data[..n]);
        self.data = &self.data[n..];
        Ok(n)
    }
}

/// Reads every packet; panics on a read error.
fn read_all<R: Read>(reader: R, offset: usize) -> (Vec<IvfFrame>, Option<IvfTruncation>) {
    let mut packets = IvfPacketReader::new(reader, offset);
    let mut frames = Vec::new();
    while let Some(frame) = packets.next_packet().unwrap() {
        frames.push(frame);
    }
    // The end is sticky.
    assert!(packets.next_packet().unwrap().is_none());
    let cut = packets.truncation().cloned();
    assert_eq!(packets.into_truncation(), cut);
    (frames, cut)
}

/// `(size, timestamp, data)` of each frame: what a decode uses.
type Summary = Vec<(u32, u64, Vec<u8>)>;

fn summary(frames: &[IvfFrame]) -> Summary {
    frames
        .iter()
        .map(|f| (f.size, f.timestamp, f.data.clone()))
        .collect()
}

fn ivf_header(header_size: u16) -> Vec<u8> {
    let mut h = b"DKIF".to_vec();
    h.extend(0u16.to_le_bytes());
    h.extend(header_size.to_le_bytes());
    h.extend(b"AV01");
    h.extend([0; 20]);
    h
}

/// A file of `payloads` (packet `i` has timestamp `i * 1000 + 7`) after a header of
/// `header_size` bytes.
fn file(header_size: u16, payloads: &[Vec<u8>]) -> Vec<u8> {
    let mut data = ivf_header(header_size);
    data.resize(usize::from(header_size).max(32), 0xEE);
    for (i, p) in payloads.iter().enumerate() {
        data.extend((p.len() as u32).to_le_bytes());
        data.extend((i as u64 * 1000 + 7).to_le_bytes());
        data.extend(p);
    }
    data
}

/// Independent model of a cut at `len` bytes: walks the known layout.
fn model(header_size: usize, payloads: &[Vec<u8>], len: usize) -> (Summary, Option<IvfTruncation>) {
    let mut frames = Vec::new();
    let mut at = header_size;
    for (i, p) in payloads.iter().enumerate() {
        if len <= at {
            return (frames, None);
        }
        if len < at + IVF_FRAME_HEADER_SIZE {
            let cut = IvfTruncation::PartialFrameHeader {
                index: i,
                offset: at,
                available: len - at,
            };
            return (frames, Some(cut));
        }
        if len < at + IVF_FRAME_HEADER_SIZE + p.len() {
            let cut = IvfTruncation::PayloadCutShort {
                index: i,
                offset: at,
                declared: p.len() as u32,
                available: len - at - IVF_FRAME_HEADER_SIZE,
            };
            return (frames, Some(cut));
        }
        frames.push((p.len() as u32, i as u64 * 1000 + 7, p.clone()));
        at += IVF_FRAME_HEADER_SIZE + p.len();
    }
    (frames, None)
}

/// Packets of every awkward size: empty ones (first, middle, consecutive, last), 1 byte, one
/// as long as a packet header, and a longer one.
fn awkward_payloads() -> Vec<Vec<u8>> {
    [0usize, 1, 0, 0, 12, 5, 40, 0]
        .iter()
        .enumerate()
        .map(|(i, &n)| (0..n).map(|b| (b * 7 + i) as u8).collect())
        .collect()
}

#[test]
fn every_cut_of_a_crafted_file_matches_the_model_whatever_the_read_size() {
    for header_size in [32u16, 40] {
        let payloads = awkward_payloads();
        let whole = file(header_size, &payloads);
        let start = usize::from(header_size);
        for len in start..=whole.len() {
            let data = &whole[..len];
            let want = model(start, &payloads, len);
            for chunks in [vec![1], vec![2, 1], vec![5], vec![11, 13], vec![4096]] {
                let (frames, cut) = read_all(Chunked::new(&data[start..], chunks.clone()), start);
                assert_eq!((summary(&frames), cut), want, "len {len} chunks {chunks:?}");
            }
            let mut interrupted = Chunked::new(&data[start..], vec![3]);
            interrupted.interrupt = true;
            let (frames, cut) = read_all(interrupted, start);
            assert_eq!((summary(&frames), cut), want, "len {len} interrupted");
            let p = parse_ivf_packets(data).unwrap();
            assert_eq!((summary(&p.frames), p.truncation), want, "len {len} slice");
        }
    }
}

/// The real clip cut at every byte around every packet header (13 bytes either side of each
/// packet start, and the end) and at every 31st byte between: 1-byte reads give what the slice
/// parser gives, and only whole packets.
#[test]
fn cuts_of_a_real_clip_read_the_same_one_byte_at_a_time() {
    let clip = std::fs::read(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../test_data/av1_aomenc_testsrc2.ivf"),
    )
    .unwrap();
    let whole = parse_ivf_packets(&clip).unwrap();
    assert_eq!((whole.frames.len(), whole.truncation), (12, None));
    let mut starts = vec![32];
    for f in &whole.frames {
        starts.push(starts.last().unwrap() + IVF_FRAME_HEADER_SIZE + f.data.len());
    }
    let near_a_header = |len: usize| starts.iter().any(|&s| len.abs_diff(s) <= 13);
    for len in (32..=clip.len()).filter(|&l| l % 31 == 0 || near_a_header(l)) {
        let slice = parse_ivf_packets(&clip[..len]).unwrap();
        let (frames, cut) = read_all(Chunked::new(&clip[32..len], vec![1]), 32);
        assert_eq!(summary(&frames), summary(&slice.frames), "len {len}");
        assert_eq!(cut, slice.truncation, "len {len}");
        assert_eq!(
            summary(&frames),
            summary(&whole.frames[..frames.len()]),
            "len {len}"
        );
        // Temporal ids come from the same bytes.
        for (a, b) in frames.iter().zip(&whole.frames) {
            assert_eq!(a.temporal_id, b.temporal_id);
        }
    }
}

/// #939: the streaming path used to treat a short read as the end of the file. A `BufReader`
/// whose buffer ends inside a packet header gives a short read; the packet must still be read.
#[test]
fn a_packet_header_across_a_bufreader_boundary_is_read() {
    let payloads: Vec<Vec<u8>> = vec![vec![1; 100], vec![2; 30], vec![3; 7]];
    let whole = file(32, &payloads);
    for capacity in 1..whole.len() {
        let reader = io::BufReader::with_capacity(capacity, &whole[32..]);
        let (frames, cut) = read_all(reader, 32);
        assert_eq!(
            (summary(&frames), cut),
            model(32, &payloads, whole.len()),
            "capacity {capacity}"
        );
    }
}

#[test]
fn a_size_past_the_limit_is_a_garbage_size_and_ends_the_packets() {
    for declared in [IVF_MAX_FRAME_SIZE as u32 + 1, u32::MAX] {
        let mut data = file(32, &[vec![9; 3]]);
        data.extend(declared.to_le_bytes());
        data.extend(5u64.to_le_bytes());
        data.extend([0; 64]);
        let (frames, cut) = read_all(Chunked::new(&data[32..], vec![1]), 32);
        assert_eq!(frames.len(), 1);
        assert_eq!(
            cut,
            Some(IvfTruncation::OversizedFrame {
                index: 1,
                offset: 32 + 12 + 3,
                declared
            })
        );
    }
}

/// The largest allowed size with only a few bytes behind it is a cut payload, read as far as it
/// goes (the buffer grows with the data: no 100 MB allocation for an 80-byte file).
#[test]
fn the_largest_size_with_little_data_is_a_cut_payload() {
    let mut data = ivf_header(32);
    data.extend((IVF_MAX_FRAME_SIZE as u32).to_le_bytes());
    data.extend(0u64.to_le_bytes());
    data.extend([0; 36]);
    let (frames, cut) = read_all(Chunked::new(&data[32..], vec![7]), 32);
    assert!(frames.is_empty());
    assert_eq!(
        cut,
        Some(IvfTruncation::PayloadCutShort {
            index: 0,
            offset: 32,
            declared: IVF_MAX_FRAME_SIZE as u32,
            available: 36
        })
    );
}

/// A size-0 packet is a whole packet: kept with no data, and the packets after it are read.
#[test]
fn a_zero_size_packet_is_kept_and_reading_goes_on() {
    let payloads = vec![vec![], vec![4; 4], vec![], vec![]];
    let data = file(32, &payloads);
    let (frames, cut) = read_all(Chunked::new(&data[32..], vec![1]), 32);
    assert_eq!(cut, None);
    assert_eq!(
        frames.iter().map(|f| f.data.len()).collect::<Vec<_>>(),
        [0, 4, 0, 0]
    );
    assert_eq!(frames[0].temporal_id, 0);
}

/// A read error is returned as it is, not taken for the end; nothing is reported as a cut.
#[test]
fn a_read_error_is_returned() {
    struct Broken(usize);
    impl Read for Broken {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if self.0 == 0 {
                return Err(io::Error::other("disk on fire"));
            }
            let n = self.0.min(buf.len());
            buf[..n].fill(0);
            self.0 -= n;
            Ok(n)
        }
    }
    // In the first packet header, and in the second (the first is 12 zero bytes: an empty packet).
    for good in [5, 12 + 3] {
        let mut packets = IvfPacketReader::new(Broken(good), 32);
        let mut result = packets.next_packet();
        while let Ok(Some(_)) = result {
            result = packets.next_packet();
        }
        assert_eq!(result.unwrap_err().to_string(), "disk on fire", "{good}");
        assert_eq!(packets.truncation(), None);
    }
    // A payload cut by an error: header says 10 bytes, 3 arrive, then the error.
    let mut header = 10u32.to_le_bytes().to_vec();
    header.extend(0u64.to_le_bytes());
    header.extend([1, 2, 3]);
    let reader = Chunked::new(&header, vec![100]).chain(Broken(0));
    let err = IvfPacketReader::new(reader, 32).next_packet().unwrap_err();
    assert_eq!(err.to_string(), "disk on fire");
}

proptest! {
    #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::default() })]
    /// Any packet sizes, any cut, any split of the reads: the model's packets and cut.
    #[test]
    fn the_read_size_never_changes_the_result(
        sizes in proptest::collection::vec(prop_oneof![Just(0usize), 0usize..40], 0..12),
        cut in any::<prop::sample::Index>(),
        chunks in proptest::collection::vec(1usize..20, 1..6),
        interrupt in any::<bool>(),
    ) {
        let payloads: Vec<Vec<u8>> = sizes
            .iter()
            .enumerate()
            .map(|(i, &n)| vec![i as u8; n])
            .collect();
        let whole = file(32, &payloads);
        let len = 32 + cut.index(whole.len() - 32 + 1);
        let mut reader = Chunked::new(&whole[32..len], chunks);
        reader.interrupt = interrupt;
        let (frames, truncation) = read_all(reader, 32);
        prop_assert_eq!((summary(&frames), truncation), model(32, &payloads, len));
    }
}

bitvue_test_alloc::install!();
