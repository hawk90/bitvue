//! The frame an AV1 packet displays, for the sidecar commands that answer per packet from frame
//! header values: `av1_features`, `deblocking` and `codec_extended_info`.
//!
//! A packet (temporal unit) can carry hidden frames before the one it shows (spec 7.5: one shown
//! frame per temporal unit), so it stands for its last header (#773). When that header is a
//! `show_existing_frame`, the packet shows the frame held in reference slot
//! `frame_to_show_map_idx` (spec 7.21), so the values are that frame's (#830, #942) -- the same
//! frame `analysis_session::analyzed_frame` decodes for the packet. Every header is parsed with
//! the state every earlier header left, the earlier frames of the same packet included.
//!
//! The slots are followed by `bitvue_av1_codec::PictureTracker`, the one slot tracker the indexer
//! uses too (#953): showing a key frame again refreshes every slot with it (spec 7.21,
//! `refresh_frame_flags = allFrames`), as the parser does to its reference state (#943), and a
//! picture's frame is the frame that *shows* it ([`displayed_frame_in_stream`]).

use bitvue_av1_codec::frame_header::FrameHeader;
use bitvue_av1_codec::frame_header_full::{
    find_frame_header_payloads, parse_frame_header_full, RefFrameState,
};
use bitvue_av1_codec::ivf::IvfFrame;
use bitvue_av1_codec::sequence::SequenceHeader;
use bitvue_av1_codec::{DisplayFrames, Picture, PictureId, PictureTracker};
use bitvue_engine::FrameType;

/// What one reference slot holds: the frame a header wrote there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SlotFrame {
    /// The packet whose header coded the frame.
    pub(crate) packet_index: usize,
    pub(crate) order_hint: u32,
    pub(crate) frame_type: FrameType,
}

impl From<&Picture> for SlotFrame {
    fn from(picture: &Picture) -> Self {
        Self {
            packet_index: picture.decoded_in,
            order_hint: picture.order_hint,
            frame_type: picture.frame_type,
        }
    }
}

/// A coded frame (never a `show_existing_frame` header).
#[derive(Debug)]
pub(crate) struct DecodedFrame {
    pub(crate) header: FrameHeader,
    /// The packet whose header coded it (what the FFmpeg oracle tests below check; the commands
    /// name frames by the packet that shows them).
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) packet_index: usize,
    /// The slots as they stood when the frame was decoded, which its `ref_frame_idx` names;
    /// `None` for a slot no earlier frame wrote.
    pub(crate) slots_at_decode: [Option<SlotFrame>; 8],
    /// The same slots as `PictureTracker` pictures, to find the frame that shows each.
    pub(crate) slot_pictures: [Option<PictureId>; 8],
}

/// The frame packet `frame_index` displays (see the module doc). Errors: a packet up to
/// `frame_index` without a frame header, a header that does not parse, or a
/// `show_existing_frame` of the target packet that shows a slot no earlier frame wrote.
pub(crate) fn displayed_frame(
    frames: &[IvfFrame],
    seq: &SequenceHeader,
    frame_index: usize,
) -> Result<DecodedFrame, String> {
    walk(frames, seq, frame_index, false).map(|(frame, _)| frame)
}

/// [`displayed_frame`], and the frame each picture is shown as. The packets after `frame_index`
/// are read too (a hidden picture is shown by a later packet), up to the first that does not
/// read: the pictures it would show fall back to the packet that decoded them.
pub(crate) fn displayed_frame_in_stream(
    frames: &[IvfFrame],
    seq: &SequenceHeader,
    frame_index: usize,
) -> Result<(DecodedFrame, DisplayFrames), String> {
    walk(frames, seq, frame_index, true).map(|(frame, tracker)| (frame, tracker.display_frames()))
}

/// The header of the frame packet `frame_index` displays (see [`displayed_frame`]).
pub(crate) fn displayed_header(
    frames: &[IvfFrame],
    seq: &SequenceHeader,
    frame_index: usize,
) -> Result<FrameHeader, String> {
    displayed_frame(frames, seq, frame_index).map(|frame| frame.header)
}

/// The frame headers of one packet, in order.
fn read_packet(
    frame: &IvfFrame,
    seq: &SequenceHeader,
    ref_state: &mut RefFrameState,
    is_target: bool,
) -> Result<Vec<FrameHeader>, String> {
    let payloads = find_frame_header_payloads(&frame.data);
    if payloads.is_empty() {
        return Err(if is_target {
            "frame has no Frame/FrameHeader OBU".to_string()
        } else {
            "Invalid data: frame has no Frame/FrameHeader OBU".to_string()
        });
    }
    payloads
        .iter()
        .map(|payload| parse_frame_header_full(payload, seq, ref_state).map_err(|e| e.to_string()))
        .collect()
}

/// Reads the packets up to `frame_index` (all of them with `to_end`) into a `PictureTracker` and
/// gives the frame packet `frame_index` displays: its last header's picture.
fn walk(
    frames: &[IvfFrame],
    seq: &SequenceHeader,
    frame_index: usize,
    to_end: bool,
) -> Result<(DecodedFrame, PictureTracker), String> {
    let mut ref_state = RefFrameState::new();
    let mut tracker = PictureTracker::new(seq.enable_order_hint);
    // The header of each picture up to the target (later ones are not asked for).
    let mut headers: Vec<FrameHeader> = Vec::new();
    let mut target = None;
    for (index, frame) in frames.iter().enumerate() {
        if index > frame_index && !to_end {
            break;
        }
        let packet = match read_packet(frame, seq, &mut ref_state, index == frame_index) {
            Ok(packet) => packet,
            Err(_) if index > frame_index => break,
            Err(e) => return Err(e),
        };
        tracker.packet(&packet);
        let last = packet.last().expect("a packet read has a header");
        if index == frame_index {
            target = Some(tracker.last()[index].ok_or_else(|| {
                let slot = last.frame_to_show_map_idx.unwrap_or(0) & 7;
                format!("show_existing_frame shows reference slot {slot}, which no earlier frame filled")
            })?);
        }
        if index <= frame_index {
            headers.extend(packet.into_iter().filter(|h| !h.show_existing_frame));
        }
    }
    let id = target.expect("frame_index is below frames.len(), so the target packet was read");
    let picture = tracker.pictures()[id];
    let frame = DecodedFrame {
        header: headers.swap_remove(id),
        packet_index: picture.decoded_in,
        slots_at_decode: picture
            .slots_at_decode
            .map(|slot| slot.map(|p| SlotFrame::from(&tracker.pictures()[p]))),
        slot_pictures: picture.slots_at_decode,
    };
    Ok((frame, tracker))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{ivf_of_chunks, show_existing_packet};

    const FILMGRAIN: &[u8] = include_bytes!("../../../test_data/av1_aomenc_filmgrain.ivf");
    /// Clips with hidden frames and `show_existing_frame` packets, from four encoders.
    const CLIPS: [(&str, &[u8]); 8] = [
        ("filmgrain", FILMGRAIN),
        (
            "superres_random",
            include_bytes!("../../../test_data/av1_aomenc_superres_random.ivf"),
        ),
        (
            "194x72",
            include_bytes!("../../../test_data/av1_aomenc_194x72.ivf"),
        ),
        (
            "76x44_screen",
            include_bytes!("../../../test_data/av1_aomenc_76x44_screen.ivf"),
        ),
        (
            "aomenc",
            include_bytes!("../../../test_data/av1_aomenc_testsrc2.ivf"),
        ),
        (
            "rav1e",
            include_bytes!("../../../test_data/av1_rav1e_testsrc2.ivf"),
        ),
        (
            "svtav1",
            include_bytes!("../../../test_data/av1_svtav1_testsrc2.ivf"),
        ),
        (
            "obmc_warp",
            include_bytes!("../../../test_data/av1_aomenc_136x72_obmc_warp.ivf"),
        ),
    ];

    fn packets(data: &[u8]) -> Vec<IvfFrame> {
        bitvue_av1_codec::ivf::parse_ivf_frames(data).unwrap().1
    }

    fn sequence(frames: &[IvfFrame]) -> SequenceHeader {
        bitvue_av1_codec::overlay_extraction::find_sequence_header(frames)
            .unwrap()
            .1
    }

    fn displayed(data: &[u8], index: usize) -> Result<DecodedFrame, String> {
        let frames = packets(data);
        displayed_frame(&frames, &sequence(&frames), index)
    }

    fn slot_frame(packet_index: usize, order_hint: u32, frame_type: FrameType) -> SlotFrame {
        SlotFrame {
            packet_index,
            order_hint,
            frame_type,
        }
    }

    /// `(slot, packet, order hint)` of each `ref_frame_idx` entry of the frame `frame` shows, as
    /// the slots stood when it was decoded.
    fn refs(frame: &DecodedFrame) -> Option<Vec<(u8, usize, u32)>> {
        frame.header.ref_frame_idx.map(|idx| {
            idx.iter()
                .map(|&slot| {
                    let held = frame.slots_at_decode[usize::from(slot)].unwrap();
                    (slot, held.packet_index, held.order_hint)
                })
                .collect()
        })
    }

    /// Oracle (#942): FFmpeg's own AV1 header reader. `ffmpeg -i <clip> -c copy -bsf:v
    /// trace_headers -f null -` prints every header's syntax elements; replaying the slots
    /// (`refresh_frame_flags`, spec 7.20; `frame_to_show_map_idx`, spec 7.21) gives, for every
    /// packet of `filmgrain`: the packet that coded the frame it displays, that frame's order
    /// hint and `loop_filter_level[0..4]`, and `(slot, packet, order hint)` for each of its
    /// `ref_frame_idx`. Packets 2, 4 and 6 are `show_existing_frame`s (2 and 4 show hidden frames
    /// of packet 1); packet 1 codes three hidden frames before its shown one. The same replay
    /// matched `deblocking` and `codec_extended_info` on all 606 packets of the 43 multi-frame
    /// AV1 clips of test_data/ (77 `show_existing_frame` packets).
    #[test]
    fn oracle_filmgrain_matches_ffmpegs_header_reader() {
        type Refs = Option<[(u8, usize, u32); 7]>;
        let expected: [(usize, usize, u32, [u8; 4], Refs); 10] = [
            (0, 0, 0, [10, 10, 7, 8], None),
            (
                1,
                1,
                1,
                [6, 6, 3, 8],
                Some([
                    (0, 0, 0),
                    (0, 0, 0),
                    (0, 0, 0),
                    (0, 0, 0),
                    (3, 1, 2),
                    (2, 1, 4),
                    (1, 1, 8),
                ]),
            ),
            (
                2,
                1,
                2,
                [2, 2, 7, 16],
                Some([
                    (0, 0, 0),
                    (0, 0, 0),
                    (0, 0, 0),
                    (0, 0, 0),
                    (2, 1, 4),
                    (0, 0, 0),
                    (1, 1, 8),
                ]),
            ),
            (
                3,
                3,
                3,
                [6, 6, 7, 20],
                Some([
                    (3, 1, 2),
                    (4, 1, 1),
                    (0, 0, 0),
                    (0, 0, 0),
                    (2, 1, 4),
                    (0, 0, 0),
                    (1, 1, 8),
                ]),
            ),
            (
                4,
                1,
                4,
                [2, 2, 7, 8],
                Some([
                    (0, 0, 0),
                    (0, 0, 0),
                    (0, 0, 0),
                    (0, 0, 0),
                    (1, 1, 8),
                    (0, 0, 0),
                    (0, 0, 0),
                ]),
            ),
            (
                5,
                5,
                5,
                [6, 6, 3, 10],
                Some([
                    (2, 1, 4),
                    (5, 3, 3),
                    (3, 1, 2),
                    (0, 0, 0),
                    (6, 5, 6),
                    (4, 1, 1),
                    (1, 1, 8),
                ]),
            ),
            (
                6,
                5,
                6,
                [6, 6, 7, 10],
                Some([
                    (2, 1, 4),
                    (5, 3, 3),
                    (3, 1, 2),
                    (0, 0, 0),
                    (4, 1, 1),
                    (0, 0, 0),
                    (1, 1, 8),
                ]),
            ),
            (
                7,
                7,
                7,
                [2, 2, 3, 10],
                Some([
                    (6, 5, 6),
                    (7, 5, 5),
                    (2, 1, 4),
                    (0, 0, 0),
                    (5, 3, 3),
                    (3, 1, 2),
                    (1, 1, 8),
                ]),
            ),
            (
                8,
                8,
                8,
                [2, 2, 7, 10],
                Some([
                    (4, 7, 7),
                    (6, 5, 6),
                    (7, 5, 5),
                    (0, 0, 0),
                    (2, 1, 4),
                    (5, 3, 3),
                    (1, 1, 8),
                ]),
            ),
            (
                9,
                9,
                9,
                [6, 6, 7, 10],
                Some([
                    (4, 7, 7),
                    (6, 5, 6),
                    (7, 5, 5),
                    (1, 1, 8),
                    (2, 1, 4),
                    (5, 3, 3),
                    (0, 0, 0),
                ]),
            ),
        ];
        for (index, packet, order_hint, level, ref_slots) in expected {
            let frame = displayed(FILMGRAIN, index).unwrap();
            assert_eq!(frame.packet_index, packet, "#{index}");
            assert_eq!(frame.header.order_hint, order_hint, "#{index}");
            assert!(!frame.header.show_existing_frame, "#{index}");
            assert_eq!(frame.header.loop_filter.level, level, "#{index}");
            assert_eq!(refs(&frame), ref_slots.map(|r| r.to_vec()), "#{index}");
        }
    }

    // ---- differential: an independent backward scan -----------------------------------------

    /// Every header of the packets `..=last`, in decode order, with its packet.
    fn all_headers(data: &[u8], last: usize) -> Vec<(usize, FrameHeader)> {
        let frames = packets(data);
        let seq = sequence(&frames);
        let mut state = RefFrameState::new();
        frames[..=last]
            .iter()
            .enumerate()
            .flat_map(|(i, f)| {
                find_frame_header_payloads(&f.data)
                    .into_iter()
                    .map(move |p| (i, p))
            })
            .map(|(i, p)| (i, parse_frame_header_full(&p, &seq, &mut state).unwrap()))
            .collect()
    }

    /// The coded header that header `at` displays: itself, or for a `show_existing_frame` the
    /// last one that wrote its slot before it.
    fn oracle_shown(headers: &[(usize, FrameHeader)], at: usize) -> Option<usize> {
        let header = &headers[at].1;
        if !header.show_existing_frame {
            return Some(at);
        }
        oracle_writer(headers, at, header.frame_to_show_map_idx.unwrap())
    }

    /// The coded header whose frame slot `slot` holds just before header `before`: the last coded
    /// header that refreshed it, or a key frame shown again (which writes every slot).
    fn oracle_writer(headers: &[(usize, FrameHeader)], before: usize, slot: u8) -> Option<usize> {
        (0..before).rev().find_map(|j| {
            let h = &headers[j].1;
            if !h.show_existing_frame {
                return (h.refresh_frame_flags.unwrap() >> slot & 1 == 1).then_some(j);
            }
            oracle_shown(headers, j).filter(|&k| headers[k].1.frame_type == FrameType::Key)
        })
    }

    /// Differential: on every packet of eight clips from four encoders, the forward scan gives
    /// the frame and slots that a backward scan over the same headers finds.
    #[test]
    fn differential_every_packet_matches_a_backward_scan() {
        let mut show_existing = 0;
        for (name, data) in CLIPS {
            for index in 0..packets(data).len() {
                let frame = displayed(data, index).unwrap();
                let headers = all_headers(data, index);
                let last = headers.len() - 1;
                show_existing += usize::from(headers[last].1.show_existing_frame);
                let shown = oracle_shown(&headers, last).unwrap();
                assert_eq!(frame.packet_index, headers[shown].0, "{name} #{index}");
                assert_eq!(
                    format!("{:?}", frame.header),
                    format!("{:?}", headers[shown].1),
                    "{name} #{index}"
                );
                for slot in 0..8u8 {
                    let expected = oracle_writer(&headers, shown, slot).map(|k| {
                        let (packet, h) = &headers[k];
                        slot_frame(*packet, h.order_hint, h.frame_type)
                    });
                    assert_eq!(
                        frame.slots_at_decode[usize::from(slot)],
                        expected,
                        "{name} #{index} slot {slot}"
                    );
                }
            }
        }
        assert_eq!(show_existing, 36);
    }

    // ---- boundaries, key frames shown again, errors -----------------------------------------

    /// Boundary: a `show_existing_frame` of slot 0 or 7 (the ends of `frame_to_show_map_idx`)
    /// after a key frame, which wrote every slot, displays the key frame itself: same packet, same
    /// header, and no slot it was decoded against.
    #[test]
    fn showing_slot_0_or_7_after_a_key_frame_displays_the_key_frame() {
        let key = &packets(FILMGRAIN)[0].data;
        let alone = displayed(FILMGRAIN, 0).unwrap();
        assert_eq!(alone.slots_at_decode, [None; 8]);
        for slot in [0, 7] {
            let stream = ivf_of_chunks(&[key, &show_existing_packet(slot)]);
            let shown = displayed(&stream, 1).unwrap();
            assert_eq!(shown.packet_index, 0, "slot {slot}");
            assert_eq!(
                format!("{:?}", shown.header),
                format!("{:?}", alone.header),
                "slot {slot}"
            );
            assert_eq!(shown.slots_at_decode, [None; 8], "slot {slot}");
        }
    }

    /// Spec 7.21: showing a key frame again writes it into every slot. `filmgrain` packet 1 writes
    /// slots 1-4 (three hidden frames and the shown one); after a `show_existing_frame` of slot 0
    /// (still the key frame), slot 3 shows the key frame again, not packet 1's hidden frame, and
    /// the inter frame of packet 3 decoded after it finds the key frame in every slot.
    /// Synthetic (a decoder rejects it: a shown key frame is not showable again), since aomenc's
    /// forward key frames gave streams that aomdec and dav1d both reject.
    #[test]
    fn showing_a_key_frame_again_writes_it_into_every_slot() {
        let all = packets(FILMGRAIN);
        let (se0, se3) = (show_existing_packet(0), show_existing_packet(3));
        let key = slot_frame(0, 0, FrameType::Key);
        // Without the key frame shown again, slot 3 holds packet 1's hidden frame.
        let plain = ivf_of_chunks(&[&all[0].data, &all[1].data, &se3]);
        let hidden = displayed(&plain, 2).unwrap();
        assert_eq!((hidden.packet_index, hidden.header.order_hint), (1, 2));

        let stream = ivf_of_chunks(&[&all[0].data, &all[1].data, &se0, &se3, &all[3].data]);
        for index in [2, 3] {
            let shown = displayed(&stream, index).unwrap();
            assert_eq!(shown.packet_index, 0, "#{index}");
            assert_eq!(shown.header.frame_type, FrameType::Key, "#{index}");
        }
        let after = displayed(&stream, 4).unwrap();
        assert_eq!(after.packet_index, 4);
        assert_eq!(after.slots_at_decode, [Some(key); 8]);
        // A slot showing a non-key frame writes nothing: packet 1's shown frame stays in slot 4.
        let se4 = show_existing_packet(4);
        let stream = ivf_of_chunks(&[&all[0].data, &all[1].data, &se4, &all[3].data]);
        let after = displayed(&stream, 3).unwrap();
        assert_eq!(
            after.slots_at_decode[4],
            Some(slot_frame(1, 1, FrameType::Inter))
        );
        assert_eq!(after.slots_at_decode[0], Some(key));
    }

    /// Metamorphic (spec 7.21): once the key frame is shown again, every slot holds it, so what
    /// came between the key frame and the repeat no longer matters to the parser either: packet 3
    /// of `filmgrain` reads the same after `[key, packet 1, repeat of slot 0]` as right after the
    /// key frame (whose own refresh wrote every slot), its film grain and order hints included.
    #[test]
    fn metamorphic_a_key_frame_shown_again_erases_the_frames_before_it() {
        let all = packets(FILMGRAIN);
        let se0 = show_existing_packet(0);
        let repeated = ivf_of_chunks(&[&all[0].data, &all[1].data, &se0, &all[3].data]);
        let direct = ivf_of_chunks(&[&all[0].data, &all[3].data]);
        let (after_repeat, after_key) = (
            displayed(&repeated, 3).unwrap(),
            displayed(&direct, 1).unwrap(),
        );
        assert_eq!(
            format!("{:?}", after_repeat.header),
            format!("{:?}", after_key.header)
        );
        assert_eq!(after_repeat.slots_at_decode, after_key.slots_at_decode);
        // Without the repeat, packet 1's frames change how packet 3 reads.
        let plain = ivf_of_chunks(&[&all[0].data, &all[1].data, &all[3].data]);
        assert_ne!(
            format!("{:?}", displayed(&plain, 2).unwrap().header),
            format!("{:?}", after_key.header)
        );
    }

    /// Error injection: a `show_existing_frame` of a slot no earlier frame wrote -- here the first
    /// packet, so every slot is empty -- fails that packet only; the key frame after it and a
    /// later `show_existing_frame` of the same slot display the key frame.
    #[test]
    fn error_injection_showing_an_empty_slot_fails_only_that_packet() {
        let key = &packets(FILMGRAIN)[0].data;
        for slot in [0, 7] {
            let se = show_existing_packet(slot);
            let stream = ivf_of_chunks(&[&se, key, &se]);
            assert_eq!(
                displayed(&stream, 0).unwrap_err(),
                format!(
                    "show_existing_frame shows reference slot {slot}, which no earlier frame filled"
                )
            );
            assert_eq!(displayed(&stream, 1).unwrap().packet_index, 1);
            assert_eq!(displayed(&stream, 2).unwrap().packet_index, 1);
        }
    }

    /// Error injection: a packet without a frame header is an invalid-data error for every packet
    /// after it, and the plain message for itself; a truncated header fails to parse.
    #[test]
    fn error_injection_packets_without_a_readable_header() {
        let all = packets(FILMGRAIN);
        let empty: &[u8] = &[0x12, 0x00]; // a temporal delimiter only
        let stream = ivf_of_chunks(&[&all[0].data, empty, &show_existing_packet(0)]);
        assert_eq!(displayed(&stream, 0).unwrap().packet_index, 0);
        assert_eq!(
            displayed(&stream, 1).unwrap_err(),
            "frame has no Frame/FrameHeader OBU"
        );
        assert_eq!(
            displayed(&stream, 2).unwrap_err(),
            "Invalid data: frame has no Frame/FrameHeader OBU"
        );
        // A FrameHeader OBU with an empty payload: not even the show_existing_frame bit.
        let truncated: &[u8] = &[0x12, 0x00, 0x1A, 0x00];
        let stream = ivf_of_chunks(&[&all[0].data, truncated]);
        assert!(displayed(&stream, 1).is_err());
    }

    /// `displayed_header` hands back the shown frame's header.
    #[test]
    fn displayed_header_is_the_frames_header() {
        let frames = packets(FILMGRAIN);
        let seq = sequence(&frames);
        for index in 0..frames.len() {
            assert_eq!(
                format!("{:?}", displayed_header(&frames, &seq, index).unwrap()),
                format!("{:?}", displayed(FILMGRAIN, index).unwrap().header),
                "#{index}"
            );
        }
    }
}
