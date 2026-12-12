//! The production branches no other test took (#577), one synthesized input each, plus the
//! error-injection cases: resource budget limits, giant declared sizes, nesting.
//!
//! Left uncovered because no input reaches them:
//! - `container.rs` `buffer.len() >= 5` false: files under 8 bytes return `Unknown` before it.
//! - `ts.rs` `parse_pmt` `offset < payload.len()` false / `offset + 5 > payload.len()` true:
//!   `end` is clamped to `payload.len()`, so `offset + 5 <= end` already implies both.
//! - `ts.rs` `flush_pes` `nal.is_empty()`: `find_nal_ranges` never returns an empty unit.
//! - `ts.rs` `checked_add` failures in `parse_ts_packet` / `parse_pmt`: the offsets are bounded by
//!   the 188-byte packet plus 12-bit lengths, nowhere near `usize::MAX`.
//! - `mp4.rs` `usize::try_from` failures (sample offset/size, box end): 32-bit targets only.
//! - `mp4.rs` `parse_traf`'s own end-offset overflow: `parse_moof` computes the same sum first.
//! - `mkv.rs` `parse_simple_block` frame `read_exact` failure: the frame size was checked against
//!   the bytes left just before.

mod common;

use bitvue_formats::container::{detect_from_magic_bytes, ContainerFormat};
use bitvue_formats::resource_budget::{AllocationError, ResourceBudget};
use bitvue_formats::{mkv, mp4, ts};
use common::*;

// ---------------------------------------------------------------------------------------------
// container.rs
// ---------------------------------------------------------------------------------------------

fn detect(bytes: &[u8]) -> ContainerFormat {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("probe.bin");
    std::fs::write(&path, bytes).unwrap();
    detect_from_magic_bytes(&path).unwrap()
}

/// Unreachable branch: `buffer.len() >= 5` is only evaluated with at least 8 bytes read. The
/// boundary on either side of that early return: 7 bytes of a valid start code + SPS are not
/// looked at, 8 are.
#[test]
fn annex_b_start_code_needs_eight_bytes_to_be_detected() {
    let sps = [0, 0, 0, 1, 0x67, 0x42, 0x00, 0x1E];
    for n in 0..8 {
        assert_eq!(detect(&sps[..n]), ContainerFormat::Unknown, "{n} bytes");
    }
    assert_eq!(detect(&sps), ContainerFormat::AnnexB);
    // 3-byte start code at the boundary too
    assert_eq!(
        detect(&[0, 0, 1, 0x65, 1, 2, 3, 4]),
        ContainerFormat::AnnexB
    );
    // a start code followed by a NAL type outside every accepted range
    assert_eq!(
        detect(&[0, 0, 0, 1, 0x00, 1, 2, 3]),
        ContainerFormat::Unknown
    );
}

// ---------------------------------------------------------------------------------------------
// mkv.rs
// ---------------------------------------------------------------------------------------------

/// `mkv.rs` `length > max_length`: an element ID whose VINT marker says 5..=8 bytes.
#[test]
fn mkv_element_id_longer_than_four_bytes_is_rejected() {
    for first in [0x08u8, 0x04, 0x02, 0x01] {
        let err = mkv::parse_mkv(&[first, 0, 0, 0, 0, 0, 0, 0]).unwrap_err();
        assert!(
            err.to_string().contains("exceeds maximum allowed 4"),
            "0x{first:02X}: {err}"
        );
    }
    // 0x10 is a 4-byte ID: allowed, and just not the EBML ID
    let err = mkv::parse_mkv(&[0x10, 0, 0, 0, 0x80]).unwrap_err();
    assert!(err.to_string().contains("Not a valid EBML file"), "{err}");
}

/// `mkv.rs` `cursor.position() < data.len()` false: a Segment that declares more bytes than the
/// file holds. Parsing stops at the end of the data and keeps what it read.
#[test]
fn mkv_segment_running_past_the_end_of_the_file_keeps_its_blocks() {
    let body = [
        mkv_video_tracks("V_AV1"),
        cluster(10, &[simple_block(0, b"one"), simple_block(5, b"two")]),
    ]
    .concat();
    let mut data = el(&EBML, &[]);
    data.extend_from_slice(&SEGMENT);
    data.push(0x01);
    data.extend_from_slice(&((body.len() as u64) * 1000).to_be_bytes()[1..]);
    data.extend_from_slice(&body);

    let info = mkv::parse_mkv(&data).unwrap();
    assert_eq!(info.samples, vec![b"one".to_vec(), b"two".to_vec()]);
    assert_eq!(info.timestamps, vec![10, 15]);
    assert_eq!(mkv::extract_av1_samples(&data).unwrap().len(), 2);
}

/// A `SimpleBlock` declaring far more bytes than the file holds (up to the 8-byte VINT maximum) is
/// an EOF error before anything is allocated for it.
#[test]
fn mkv_block_declaring_a_giant_size_is_eof_without_allocating() {
    for declared in [1u64 << 28, 1 << 40, (1 << 56) - 2] {
        let mut block = vec![0xA3, 0x01];
        block.extend_from_slice(&declared.to_be_bytes()[1..]);
        block.extend_from_slice(&[0x81, 0, 0, 0x80, 1, 2, 3]);
        let data = mkv_file(&[mkv_video_tracks("V_AV1"), el(&CLUSTER, &block)]);
        let err = mkv::parse_mkv(&data).unwrap_err();
        assert!(err.to_string().contains("end of"), "{declared}: {err}");
    }
}

/// The reserved "unknown size" (every data bit set) is only allowed on Segment and Cluster: on a
/// TrackEntry, on a child of one, or on a block inside a Cluster it is an error.
#[test]
fn mkv_unknown_size_below_segment_level_is_rejected() {
    let unknown = |id: &[u8], payload: &[u8]| [id, &[0xFF], payload].concat();
    let entry = unknown(&[0xAE], &el(&[0xD7], &[1]));
    let in_entry = el(&[0xAE], &unknown(&[0xD7], &[1]));
    let in_cluster = el(&CLUSTER, &unknown(&[0xA3], &[0x81, 0, 0, 0x80]));
    for (what, body) in [
        ("TrackEntry", el(&TRACKS, &entry)),
        ("TrackNumber", el(&TRACKS, &in_entry)),
        (
            "SimpleBlock",
            [mkv_video_tracks("V_AV1"), in_cluster].concat(),
        ),
    ] {
        let err = mkv::parse_mkv(&mkv_file(&[body])).unwrap_err();
        assert!(err.to_string().contains("unknown size"), "{what}: {err}");
    }
    // the same on a Segment child other than Cluster
    let err = mkv::parse_mkv(&mkv_file(&[unknown(&TRACKS, &[])])).unwrap_err();
    assert!(err.to_string().contains("unknown size"), "{err}");
}

// ---------------------------------------------------------------------------------------------
// mp4.rs
// ---------------------------------------------------------------------------------------------

/// `mp4.rs` `budget.check_allocation` failing: a file one byte over the single-allocation limit.
/// Exactly at the limit is accepted (one size-0 box running to the end of the file).
#[test]
fn mp4_file_over_the_single_allocation_limit_is_rejected() {
    let limit = ResourceBudget::max_single_allocation() as usize;
    let mut data = vec![0u8; limit + 1];
    let err = mp4::parse_mp4(&data).unwrap_err();
    assert!(err.to_string().contains("MP4 file too large"), "{err}");
    data.pop();
    let info = mp4::parse_mp4(&data).expect("at the limit");
    assert_eq!(info.sample_count, 0);
}

/// `mp4.rs` `tkhd` version 1: creation/modification times are 64-bit, so `track_ID` sits 8 bytes
/// later than in version 0.
#[test]
fn mp4_tkhd_version_1_reads_track_id_after_64_bit_times() {
    for (version, times) in [(0u8, 8usize), (1, 16)] {
        let mut payload = vec![0xEE; times];
        payload.extend_from_slice(&be32(&[42]));
        payload.extend_from_slice(&[0xEE; 64]);
        let moov = bx(b"moov", &bx(b"trak", &full(b"tkhd", version, &payload)));
        let info = mp4::parse_mp4(&moov).unwrap();
        assert_eq!(info.track_id, Some(42), "tkhd version {version}");
    }
}

fn three_sample_movie(chunks: &[u32], runs: &[(u32, u32)]) -> mp4::Mp4Info {
    mp4::parse_mp4(&movie_with_stbl(&[
        stsd(b"av01"),
        stsz(&[10, 20, 30]),
        stco(chunks),
        stsc(runs),
    ]))
    .unwrap()
}

/// `mp4.rs` outer `sample == total`: more chunks than the samples need; the extra ones are ignored.
#[test]
fn mp4_chunks_left_over_after_the_last_sample_are_ignored() {
    let info = three_sample_movie(&[100, 500, 900], &[(1, 3)]);
    assert_eq!(info.sample_offsets, vec![100, 110, 130]);
}

/// `mp4.rs` inner `sample == total`: the last chunk claims more samples than are left.
#[test]
fn mp4_last_chunk_claiming_extra_samples_stops_at_the_sample_count() {
    let info = three_sample_movie(&[100, 500], &[(1, 2)]);
    assert_eq!(info.sample_offsets, vec![100, 110, 500]);
    let info = three_sample_movie(&[100], &[(1, 1000)]);
    assert_eq!(info.sample_offsets, vec![100, 110, 130]);
    // ...and too few samples per chunk is still an error
    let err = mp4::parse_mp4(&movie_with_stbl(&[
        stsz(&[10, 20, 30]),
        stco(&[100]),
        stsc(&[(1, 2)]),
    ]))
    .unwrap_err();
    assert!(err.to_string().contains("describe 2 samples"), "{err}");
}

/// `mp4.rs` `traf` without any `tfhd`: no track ID is taken from it and no sample is added.
#[test]
fn mp4_traf_without_tfhd_leaves_the_track_unset() {
    let traf = bx(b"traf", &full(b"tfdt", 1, &90_000u64.to_be_bytes()));
    let data = bx(b"moof", &[full(b"mfhd", 0, &be32(&[1])), traf].concat());
    let info = mp4::parse_mp4(&data).unwrap();
    assert_eq!(info.track_id, None);
    assert_eq!(info.sample_count, 0);
    // a trun with no tfhd before it is the error case
    let traf = bx(b"traf", &full(b"trun", 0, &be32(&[0])));
    let err = mp4::parse_mp4(&bx(b"moof", &traf)).unwrap_err();
    assert!(err.to_string().contains("trun before tfhd"), "{err}");
}

/// Declared box sizes far larger than the file: 32-bit `u32::MAX`, 64-bit `u64::MAX` (whose end
/// offset does not overflow) and `u64::MAX` at a nonzero offset (whose end does).
#[test]
fn mp4_giant_declared_box_sizes_are_errors() {
    let mut huge32 = u32::MAX.to_be_bytes().to_vec();
    huge32.extend_from_slice(b"moov");
    huge32.extend_from_slice(&[0; 32]);
    assert!(mp4::parse_mp4(&huge32)
        .unwrap_err()
        .to_string()
        .contains("beyond file"));

    let mut huge64 = be32(&[1]);
    huge64.extend_from_slice(b"free");
    huge64.extend_from_slice(&u64::MAX.to_be_bytes());
    huge64.extend_from_slice(&[0; 16]);
    assert!(mp4::parse_mp4(&huge64)
        .unwrap_err()
        .to_string()
        .contains("beyond file"));

    let mut later = bx(b"free", &[0; 4]);
    later.extend_from_slice(&huge64);
    assert!(mp4::parse_mp4(&later)
        .unwrap_err()
        .to_string()
        .contains("overflow"));

    // the same 64-bit size on a child of moov: its end offset overflows, an error before any read
    let mut child = be32(&[1]);
    child.extend_from_slice(b"trak");
    child.extend_from_slice(&u64::MAX.to_be_bytes());
    child.extend_from_slice(&bx(b"mdia", &[]));
    assert!(mp4::parse_mp4(&bx(b"moov", &child))
        .unwrap_err()
        .to_string()
        .contains("overflow"));
}

/// A 64-bit chunk offset near `u64::MAX`: the sample offsets after it would wrap, which is an error
/// with or without an `stsc` box.
#[test]
fn mp4_sample_offsets_past_u64_max_are_errors() {
    let mut co = be32(&[1]);
    co.extend_from_slice(&(u64::MAX - 5).to_be_bytes());
    let co64 = full(b"co64", 0, &co);
    for children in [
        vec![stsz(&[10, 10]), co64.clone(), stsc(&[(1, 2)])],
        vec![stsz(&[10, 10]), co64.clone()],
    ] {
        let err = mp4::parse_mp4(&movie_with_stbl(&children)).unwrap_err();
        assert!(err.to_string().contains("overflows"), "{err}");
    }
    // the same offset with one sample that ends exactly at u64::MAX - 5 + 5 is fine
    let info = mp4::parse_mp4(&movie_with_stbl(&[stsz(&[5]), co64, stsc(&[(1, 1)])])).unwrap();
    assert_eq!(info.sample_offsets, vec![u64::MAX - 5]);
}

/// One sample per chunk without `stsc` takes the chunk offsets as they are; an offset whose end
/// passes `u64::MAX` is caught when the samples are extracted.
#[test]
fn mp4_sample_end_past_u64_max_is_an_extraction_error() {
    let mut co = be32(&[1]);
    co.extend_from_slice(&(u64::MAX - 5).to_be_bytes());
    let file = movie_with_stbl(&[stsd(b"av01"), stsz(&[10]), full(b"co64", 0, &co)]);
    assert_eq!(
        mp4::parse_mp4(&file).unwrap().sample_offsets,
        vec![u64::MAX - 5]
    );
    let err = mp4::extract_av1_samples(&file).unwrap_err();
    assert!(err.to_string().contains("would overflow"), "{err}");
}

/// A child of `traf` with a 64-bit size of `u64::MAX`: its end offset overflows.
#[test]
fn mp4_traf_child_with_giant_largesize_is_an_error() {
    let mut child = be32(&[1]);
    child.extend_from_slice(b"tfdt");
    child.extend_from_slice(&u64::MAX.to_be_bytes());
    child.extend_from_slice(&[0; 8]);
    let err = mp4::parse_mp4(&bx(b"moof", &bx(b"traf", &child))).unwrap_err();
    assert!(err.to_string().contains("overflow"), "{err}");
}

/// Fragments without a `moov`: the first `tfhd` names the track, and a later fragment of another
/// track is skipped.
#[test]
fn mp4_fragments_without_moov_follow_the_first_tfhd_track() {
    // tfhd flags 0x10 (default-sample-size), trun flags 0 with 2 samples
    let traf = |track: u32| {
        let tfhd = bx(b"tfhd", &[be32(&[0x10, track]), be32(&[100])].concat());
        let trun = bx(b"trun", &be32(&[0, 2]));
        bx(b"traf", &[tfhd, trun].concat())
    };
    let data = [bx(b"moof", &traf(7)), bx(b"moof", &traf(8))].concat();
    let info = mp4::parse_mp4(&data).unwrap();
    assert_eq!(info.track_id, Some(7));
    assert_eq!(info.sample_sizes, vec![100, 100]);
    // the second sample follows the first, from the start of the first moof
    assert_eq!(info.sample_offsets, vec![0, 100]);
}

/// Box size 0 (to the end of the file), 1 (64-bit size follows) and 2..=7 (smaller than its own
/// header).
#[test]
fn mp4_special_and_undersized_box_sizes() {
    let mut to_end = be32(&[0]);
    to_end.extend_from_slice(b"ftyp");
    to_end.extend_from_slice(b"isom\0\0\0\0mp41");
    assert_eq!(mp4::parse_mp4(&to_end).unwrap().compatible_brands, ["mp41"]);

    let mut large = be32(&[1]);
    large.extend_from_slice(b"ftyp");
    large.extend_from_slice(&28u64.to_be_bytes());
    large.extend_from_slice(b"isom\0\0\0\0av01");
    let info = mp4::parse_mp4(&large).unwrap();
    assert_eq!(info.brand.as_deref(), Some("isom"));
    assert_eq!(info.compatible_brands, ["av01"]);

    for size in 2u32..8 {
        let mut b = be32(&[size]);
        b.extend_from_slice(b"free");
        assert!(
            mp4::parse_mp4(&b)
                .unwrap_err()
                .to_string()
                .contains("Invalid box size"),
            "size {size}"
        );
    }
    // a 64-bit size below its 16-byte header
    let mut b = be32(&[1]);
    b.extend_from_slice(b"free");
    b.extend_from_slice(&15u64.to_be_bytes());
    assert!(mp4::parse_mp4(&b).is_err());
    // 1..=7 bytes: not even a box header
    for n in 1..8 {
        assert!(mp4::parse_mp4(&to_end[..n]).is_err(), "{n} bytes");
    }
}

/// Nesting: the parser only descends along `moov/trak/mdia/minf/stbl` (depth 5 at most, below
/// `MAX_BOX_DEPTH` 16; the guard itself is unit-tested in `mp4.rs`). Boxes nested 10 000 deep
/// anywhere else are skipped, not recursed into.
#[test]
fn mp4_deeply_nested_boxes_do_not_recurse() {
    let mut inner = stsd(b"av01");
    for _ in 0..10_000 {
        inner = bx(b"moov", &inner);
    }
    let info = mp4::parse_mp4(&inner).unwrap();
    assert_eq!(info.codec, None);
}

// ---------------------------------------------------------------------------------------------
// resource_budget.rs
// ---------------------------------------------------------------------------------------------

/// `resource_budget.rs` `new > MAX_CUMULATIVE_ALLOCATION`: `record_allocation` drops an update
/// that would cross the cumulative limit instead of wrapping or saturating past it.
#[test]
fn recording_past_the_cumulative_limit_is_dropped() {
    let max = ResourceBudget::max_cumulative_allocation();
    let budget = ResourceBudget::new();
    budget.record_allocation(max + 1);
    assert_eq!(budget.current_allocation(), 0);
    budget.record_allocation(u64::MAX);
    assert_eq!(budget.current_allocation(), 0);

    budget.record_allocation(max); // exactly at the limit: kept
    assert_eq!(budget.current_allocation(), max);
    budget.record_allocation(1);
    assert_eq!(budget.current_allocation(), max);
    assert_eq!(
        budget.check_allocation(1),
        Err(AllocationError::CumulativeAllocationExceeded {
            current: max,
            requested: 1,
            max_allowed: max,
        })
    );
    assert!(budget.check_allocation(0).is_ok());
}

#[test]
fn budget_single_and_vector_limits_at_their_boundaries() {
    let single = ResourceBudget::max_single_allocation();
    let budget = ResourceBudget::default();
    assert!(budget.check_allocation(single).is_ok());
    assert!(matches!(
        budget.check_allocation(single + 1),
        Err(AllocationError::SingleAllocationTooLarge { requested, .. }) if requested == single + 1
    ));
    // u64 element count overflow in `count * size_of::<T>()`
    assert_eq!(
        budget.check_vec_allocation::<u64>(usize::MAX),
        Err(AllocationError::SingleAllocationTooLarge {
            requested: u64::MAX,
            max_allowed: single,
        })
    );
    assert!(budget
        .check_vec_allocation::<u32>(single as usize / 4)
        .is_ok());
    assert!(budget
        .check_vec_allocation::<u32>(single as usize / 4 + 1)
        .is_err());
    // record_vec_allocation saturates the byte count, then is dropped as over the limit
    budget.record_vec_allocation::<u64>(usize::MAX);
    assert_eq!(budget.current_allocation(), 0);
    let v: Vec<u16> = budget.allocate_vec(8).unwrap();
    assert!(v.capacity() >= 8);
    assert_eq!(budget.current_allocation(), 16);
    // clones share the counter
    let other = budget.clone();
    other.allocate(4).unwrap();
    assert_eq!(budget.current_allocation(), 20);
    // the messages name both numbers
    let msg = budget.check_allocation(single + 1).unwrap_err().to_string();
    assert!(msg.contains(&(single + 1).to_string()) && msg.contains(&single.to_string()));
}

// ---------------------------------------------------------------------------------------------
// ts.rs
// ---------------------------------------------------------------------------------------------

/// Unreachable branches in `parse_pmt` (see the module doc). The boundary they guard: a stream
/// entry needs 5 bytes before the section end (CRC excluded); with 4 it is not read.
#[test]
fn pmt_stream_entry_needs_five_bytes_before_the_section_end() {
    // one full entry
    let ts_ok = [pat_packet(), pmt_packet(&[(0x06, VIDEO_PID)])].concat();
    assert_eq!(ts::parse_ts(&ts_ok).unwrap().video_pid, Some(VIDEO_PID));

    // section_length one short: the entry's last byte would be CRC
    let mut short = pmt_packet(&[(0x06, VIDEO_PID)]);
    let len_at = 4 + 1 + 2; // header, pointer field, table_id + first length byte
    short[len_at] -= 1;
    let ts_short = [pat_packet(), short].concat();
    assert_eq!(ts::parse_ts(&ts_short).unwrap().video_pid, None);
}

/// `ts.rs` `parse_pes` start code check, second and third byte: a PES of the AV1 PID that starts
/// `00 xx 01` or `00 00 xx` is dropped; the valid ones around it are kept.
#[test]
fn ts_pes_with_a_bad_start_code_is_dropped() {
    let mut data = [pat_packet(), pmt_packet(&[(0x06, VIDEO_PID)])].concat();
    data.extend_from_slice(&pes_packets(VIDEO_PID, 0, b"first"));
    // a one-packet PES of 14 header bytes + 5 sits at the end of its packet, after the stuffing
    let pes_at = TS - (14 + 5);
    let mut bad1 = pes_packets(VIDEO_PID, 3000, b"bad-1");
    assert_eq!(bad1[pes_at..pes_at + 3], [0, 0, 1]);
    bad1[pes_at + 1] = 0x05;
    let mut bad2 = pes_packets(VIDEO_PID, 6000, b"bad-2");
    bad2[pes_at + 2] = 0x02;
    data.extend_from_slice(&bad1);
    data.extend_from_slice(&bad2);
    data.extend_from_slice(&pes_packets(VIDEO_PID, 9000, b"last"));

    let info = ts::parse_ts(&data).unwrap();
    assert_eq!(info.samples, vec![b"first".to_vec(), b"last".to_vec()]);
    assert_eq!(info.timestamps, vec![0, 9000]);
    assert_eq!(info.sample_count, 2);
}

/// A PES cut short in its first packet, at every length from nothing to just before the PTS:
/// no panic and no sample, on both the AV1 and the H.264 path.
#[test]
fn ts_pes_shorter_than_its_header_gives_no_sample() {
    let full_header = [0, 0, 1, 0xE0, 0, 0, 0x80, 0xC0, 10, 0x31, 0, 1, 0, 1];
    for n in 0..full_header.len() {
        for stream_type in [0x06, 0x1B] {
            let mut data = [pat_packet(), pmt_packet(&[(stream_type, VIDEO_PID)])].concat();
            data.extend_from_slice(&ts_packet(VIDEO_PID, true, &full_header[..n]));
            let info = ts::parse_ts(&data).unwrap();
            assert!(info.samples.iter().all(Vec::is_empty), "{n} bytes");
            assert!(
                ts::extract_avc_samples(&data).unwrap().is_empty(),
                "{n} bytes"
            );
        }
    }
}

/// A PES whose first packet ends inside the PTS: no panic, and the NAL unit in the following
/// packet still comes out whole.
#[test]
fn ts_pes_header_cut_inside_the_pts_keeps_the_nal() {
    let mut data = [pat_packet(), pmt_packet(&[(0x1B, VIDEO_PID)])].concat();
    // PES header up to and including the first PTS byte, then the rest in the next packet
    let head = [0, 0, 1, 0xE0, 0, 0, 0x80, 0x80, 5, 0x21];
    data.extend_from_slice(&ts_packet(VIDEO_PID, true, &head));
    let rest = [&[0, 1, 0, 1][..], &[0, 0, 0, 1, 0x65, 0x88, 0x84]].concat();
    data.extend_from_slice(&ts_packet(VIDEO_PID, false, &rest));
    assert_eq!(
        ts::extract_avc_samples(&data).unwrap(),
        vec![vec![0x65, 0x88, 0x84]]
    );
    // the AV1 path on the same packets
    let mut av1 = data.clone();
    av1[TS..2 * TS].copy_from_slice(&pmt_packet(&[(0x06, VIDEO_PID)]));
    let info = ts::parse_ts(&av1).unwrap();
    assert_eq!(info.video_pid, Some(VIDEO_PID));
}

/// `ts.rs` PMT-PID packet without payload (adaptation field only): skipped, whether it comes
/// before the real PMT or after it (where reading it would wipe the streams already found).
#[test]
fn ts_pmt_packet_without_payload_is_skipped() {
    let mut empty = pmt_packet(&[(0x06, 0x0200)]);
    empty[3] = 0x20; // adaptation field only
    empty[4] = 183;
    let real = pmt_packet(&[(0x06, VIDEO_PID)]);
    for order in [[&empty, &real], [&real, &empty]] {
        let data = [pat_packet(), order[0].clone(), order[1].clone()].concat();
        assert_eq!(ts::parse_ts(&data).unwrap().video_pid, Some(VIDEO_PID));
    }
}

/// `ts.rs` final flush with no PES buffer: the PMT names an AV1 PID that never appears.
#[test]
fn ts_video_pid_without_packets_gives_no_samples() {
    let mut data = [pat_packet(), pmt_packet(&[(0x06, VIDEO_PID)])].concat();
    data.extend_from_slice(&pes_packets(0x0300, 0, b"other pid"));
    let info = ts::parse_ts(&data).unwrap();
    assert_eq!(info.video_pid, Some(VIDEO_PID));
    assert!(info.samples.is_empty());
    assert_eq!(info.sample_count, 0);
}

/// Unreachable `flush_pes` `nal.is_empty()`: back-to-back start codes and a trailing start code
/// hold no NAL, and `find_nal_ranges` already leaves them out, so no empty sample comes back.
#[test]
fn ts_back_to_back_start_codes_give_no_empty_nal() {
    let es = [
        &[0, 0, 0, 1, 0, 0, 1][..],
        &[0x65, 0xAA, 0, 0, 1, 0, 0, 0, 1, 0x41, 0xBB, 0, 0, 1],
    ]
    .concat();
    let data = ts_stream(0x1B, &[es]);
    let nals = ts::extract_avc_samples(&data).unwrap();
    assert_eq!(nals, vec![vec![0x65, 0xAA], vec![0x41, 0xBB]]);
    let aus = ts::extract_avc_video_samples(&data).unwrap();
    assert_eq!(aus.len(), 1);
    assert!(aus[0].key_frame);
}

/// TS packets: not 188-byte aligned, sync byte off, adaptation field longer than the packet.
#[test]
fn ts_packet_framing_errors() {
    let good = [pat_packet(), pmt_packet(&[(0x1B, VIDEO_PID)])].concat();
    // a trailing partial packet is ignored
    let mut tail = good.clone();
    tail.extend_from_slice(&[0x47, 0, 0]);
    assert!(ts::extract_avc_samples(&tail).unwrap().is_empty());
    // sync byte lost on the second packet
    let mut lost = good.clone();
    lost[188] = 0x48;
    assert!(ts::extract_avc_samples(&lost)
        .unwrap_err()
        .to_string()
        .contains("sync byte"));
    assert!(!ts::is_ts(&lost));
    // one byte shifted: every packet boundary is wrong
    let mut shifted = vec![0u8];
    shifted.extend_from_slice(&good);
    assert!(ts::parse_ts(&shifted).is_err());
    // adaptation_field_length 184 in a 188-byte packet
    let mut af = good.clone();
    af[3] = 0x30;
    af[4] = 184;
    assert!(ts::parse_ts(&af)
        .unwrap_err()
        .to_string()
        .contains("exceeds remaining"));
    // 187 bytes: too short to be a packet, nothing parsed
    assert!(!ts::is_ts(&good[..187]));
    assert!(ts::parse_ts(&good[..187]).unwrap().video_pid.is_none());
}

bitvue_test_alloc::install!();
