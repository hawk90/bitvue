use super::*;
use crate::frame_header::unparsed_header;
use proptest::prelude::*;

fn key(order_hint: u32) -> FrameHeader {
    FrameHeader {
        frame_type: FrameType::Key,
        show_frame: true,
        order_hint,
        refresh_frame_flags: Some(0xFF),
        ..unparsed_header()
    }
}

fn inter(order_hint: u32, shown: bool, refresh: u8, refs: [u8; 7]) -> FrameHeader {
    FrameHeader {
        frame_type: FrameType::Inter,
        show_frame: shown,
        order_hint,
        refresh_frame_flags: Some(refresh),
        ref_frame_idx: Some(refs),
        ..unparsed_header()
    }
}

fn show_existing(slot: u8) -> FrameHeader {
    FrameHeader {
        show_existing_frame: true,
        frame_to_show_map_idx: Some(slot),
        ..unparsed_header()
    }
}

/// The display frame of every reference of `refs`, `None` for an empty slot.
fn frames(tracker: &PictureTracker, refs: &ShownReferences) -> [Option<usize>; 7] {
    let display = tracker.display_frames();
    refs.pictures.map(|p| p.map(|p| display.frame_of(p)))
}

/// The shape of `av1_aomenc_testsrc2.ivf`'s first four packets: three hidden frames and the shown
/// one in packet 1, a repeat of slot 3 in packet 2.
fn aomenc_prefix() -> (PictureTracker, Vec<Option<ShownReferences>>) {
    let mut t = PictureTracker::new(true);
    let mut refs = vec![t.packet(&[key(0)])];
    refs.push(t.packet(&[
        inter(11, false, 1 << 1, [0; 7]),
        inter(5, false, 1 << 2, [0, 0, 0, 0, 1, 0, 0]),
        inter(2, false, 1 << 3, [0, 0, 0, 0, 2, 0, 1]),
        inter(1, true, 1 << 4, [0, 0, 0, 0, 3, 2, 1]),
    ]));
    refs.push(t.packet(&[show_existing(3)]));
    refs.push(t.packet(&[inter(3, true, 1 << 5, [3, 4, 0, 0, 2, 0, 1])]));
    (t, refs)
}

#[test]
fn a_hidden_picture_is_the_frame_that_shows_it_not_the_packet_that_decoded_it() {
    let (mut t, refs) = aomenc_prefix();
    // Packet 5 shows order hint 5 (slot 2); packet 11 is an overlay of order hint 11.
    t.packet(&[inter(4, true, 1 << 6, [5, 3, 4, 0, 2, 0, 1])]);
    t.packet(&[show_existing(2)]);
    for oh in 6..11 {
        t.packet(&[inter(oh, true, 0, [0; 7])]);
    }
    t.packet(&[inter(11, true, 0, [0; 7])]);
    let frame3 = refs[3].unwrap();
    assert_eq!(frame3.slots, [3, 4, 0, 0, 2, 0, 1]);
    assert_eq!(
        frames(&t, &frame3),
        [2, 1, 0, 0, 5, 0, 11].map(Some),
        "LAST shows in packet 2, BWDREF in packet 5, ALTREF is overlaid in packet 11"
    );
    assert_eq!(
        frames(&t, &refs[1].unwrap()),
        [0, 0, 0, 0, 2, 5, 11].map(Some)
    );
    assert_eq!(refs[0], None, "a key frame references nothing");
    assert_eq!(refs[2], None, "a repeated frame codes no references");
}

#[test]
fn a_picture_not_shown_yet_falls_back_to_the_packet_that_decoded_it() {
    // Only the first four packets are known: order hints 5 and 11 are shown later, if ever.
    let (t, refs) = aomenc_prefix();
    assert_eq!(
        frames(&t, &refs[3].unwrap()),
        [2, 1, 0, 0, 1, 0, 1].map(Some)
    );
    assert_eq!(t.shown(), [Some(0), Some(4), Some(3), Some(5)]);
}

#[test]
fn order_hints_are_not_matched_when_the_sequence_does_not_code_them() {
    let mut t = PictureTracker::new(false);
    t.packet(&[key(0)]);
    let refs = t.packet(&[inter(0, false, 2, [0; 7]), inter(0, true, 4, [1; 7])]);
    t.packet(&[inter(0, true, 0, [0; 7])]);
    // The hidden picture (slot 1) is never shown; packet 0 and 2 show "order hint 0" too.
    assert_eq!(frames(&t, &refs.unwrap()), [Some(1); 7]);
}

#[test]
fn an_order_hint_shown_before_the_picture_was_decoded_is_not_its_frame() {
    // Order hints wrap: packet 1 shows order hint 3; a much later hidden picture reuses it.
    let mut t = PictureTracker::new(true);
    t.packet(&[key(0)]);
    t.packet(&[inter(3, true, 0, [0; 7])]);
    let refs = t.packet(&[inter(3, false, 2, [0; 7]), inter(4, true, 0, [1; 7])]);
    assert_eq!(frames(&t, &refs.unwrap()), [Some(2); 7]);
    t.packet(&[inter(3, true, 0, [0; 7])]);
    assert_eq!(frames(&t, &refs.unwrap()), [Some(3); 7]);
}

#[test]
fn the_first_packet_showing_the_exact_picture_wins_over_an_order_hint_match() {
    let mut t = PictureTracker::new(true);
    t.packet(&[key(0)]);
    let refs = t.packet(&[inter(2, false, 2, [0; 7]), inter(1, true, 0, [1; 7])]);
    t.packet(&[inter(2, true, 0, [0; 7])]); // same order hint, different picture
    t.packet(&[show_existing(1)]); // the picture itself
    t.packet(&[show_existing(1)]); // and again
    assert_eq!(frames(&t, &refs.unwrap()), [Some(3); 7]);
}

#[test]
fn showing_a_key_frame_again_refreshes_every_slot_with_it() {
    let mut t = PictureTracker::new(true);
    t.packet(&[key(0)]);
    t.packet(&[FrameHeader {
        show_frame: false,
        order_hint: 7,
        refresh_frame_flags: Some(1 << 6),
        ..key(7)
    }]);
    t.packet(&[inter(1, true, 1, [0; 7])]);
    t.packet(&[show_existing(6)]);
    let refs = t
        .packet(&[inter(8, true, 0, [0, 1, 2, 3, 4, 5, 6])])
        .unwrap();
    assert_eq!(refs.pictures, [Some(1); 7]);
    assert_eq!(frames(&t, &refs), [Some(3); 7]);
}

#[test]
fn showing_an_inter_frame_again_leaves_the_slots_alone() {
    let mut t = PictureTracker::new(true);
    t.packet(&[key(0)]);
    t.packet(&[inter(2, false, 1 << 6, [0; 7])]);
    t.packet(&[show_existing(6)]);
    let refs = t
        .packet(&[inter(3, true, 0, [0, 6, 0, 0, 0, 0, 0])])
        .unwrap();
    assert_eq!(refs.pictures[0], Some(0));
    assert_eq!(refs.pictures[1], Some(1));
}

#[test]
fn a_repeat_of_an_empty_slot_shows_nothing_known() {
    let mut t = PictureTracker::new(true);
    t.lose_packet();
    assert_eq!(t.packet(&[show_existing(4)]), None);
    assert_eq!(t.shown(), [None, None]);
    // A repeat with no slot number at all (cannot come from the full parser, still handled).
    t.packet(&[FrameHeader {
        frame_to_show_map_idx: None,
        ..show_existing(0)
    }]);
    assert_eq!(t.shown(), [None, None, None]);
}

#[test]
fn a_slot_number_past_seven_reads_as_empty() {
    let mut t = PictureTracker::new(true);
    t.packet(&[key(0)]);
    let refs = t
        .packet(&[inter(1, true, 0, [8, 0, 255, 0, 0, 0, 7])])
        .unwrap();
    assert_eq!(
        refs.pictures,
        [None, Some(0), None, Some(0), Some(0), Some(0), Some(0)]
    );
}

#[test]
fn a_lost_packet_forgets_every_slot() {
    let mut t = PictureTracker::new(true);
    t.packet(&[key(0)]);
    t.lose_packet();
    let refs = t.packet(&[inter(2, true, 0, [0; 7])]).unwrap();
    assert_eq!(refs.pictures, [None; 7]);
    assert_eq!(t.shown(), [Some(0), None, Some(1)]);
}

#[test]
fn a_frame_with_no_refresh_flags_forgets_every_slot() {
    let mut t = PictureTracker::new(true);
    t.packet(&[key(0)]);
    t.packet(&[FrameHeader {
        refresh_frame_flags: None,
        ..inter(1, true, 0, [0; 7])
    }]);
    let refs = t.packet(&[inter(2, true, 0, [0; 7])]).unwrap();
    assert_eq!(refs.pictures, [None; 7]);
}

#[test]
fn references_are_read_before_the_frame_refreshes_its_own_slots() {
    let mut t = PictureTracker::new(true);
    t.packet(&[key(0)]);
    let refs = t.packet(&[inter(1, true, 0xFF, [0; 7])]).unwrap();
    assert_eq!(refs.pictures, [Some(0); 7]);
}

#[test]
fn a_packet_showing_two_frames_reports_no_references_and_no_picture() {
    let mut t = PictureTracker::new(true);
    t.packet(&[key(0)]);
    let refs = t.packet(&[inter(1, true, 2, [0; 7]), inter(1, true, 4, [0; 7])]);
    assert_eq!(refs, None);
    assert_eq!(t.shown()[1], None);
    // A coded frame together with a repeat is two shown pictures as well.
    let refs = t.packet(&[inter(2, true, 0, [0; 7]), show_existing(1)]);
    assert_eq!(refs, None);
    assert_eq!(t.shown()[2], None);
}

#[test]
fn an_intra_only_frame_has_no_references_but_is_a_picture() {
    let mut t = PictureTracker::new(true);
    t.packet(&[key(0)]);
    let intra_only = FrameHeader {
        frame_type: FrameType::IntraOnly,
        ref_frame_idx: None,
        ..inter(1, true, 2, [0; 7])
    };
    assert_eq!(t.packet(&[intra_only]), None);
    assert_eq!(
        t.pictures()[1],
        Picture {
            order_hint: 1,
            frame_type: FrameType::IntraOnly,
            decoded_in: 1,
            slots_at_decode: [Some(0); 8],
            ref_frame_idx: None,
        }
    );
    assert_eq!(t.pictures()[1].references(), None);
}

#[test]
fn a_packet_with_no_frame_header_shows_nothing() {
    let mut t = PictureTracker::new(true);
    assert_eq!(t.packet(&[]), None);
    assert_eq!(t.shown(), [None]);
    assert!(t.display_frames().frames.is_empty());
}

/// One packet of a random stream: hidden frames, then a shown coded frame or a repeat.
#[derive(Debug, Clone)]
enum Packet {
    Lost,
    Coded {
        hidden: Vec<(u32, u8)>,
        shown: (u32, u8, [u8; 7]),
    },
    Repeat(u8),
}

fn packet_strategy() -> impl Strategy<Value = Packet> {
    let refs = proptest::array::uniform7(0u8..8);
    prop_oneof![
        1 => Just(Packet::Lost),
        6 => (
            proptest::collection::vec((0u32..8, any::<u8>()), 0..3),
            (0u32..8, any::<u8>(), refs)
        )
            .prop_map(|(hidden, shown)| Packet::Coded { hidden, shown }),
        2 => (0u8..8).prop_map(Packet::Repeat),
    ]
}

proptest! {
    /// Any stream: every reference names a picture decoded before the referencing frame, and
    /// every picture's frame is what a linear-search model of the module doc's three rules gives
    /// (a real packet, never before the one that decoded it).
    #[test]
    fn display_frames_are_consistent(
        packets in proptest::collection::vec(packet_strategy(), 1..40),
        order_hints in any::<bool>(),
    ) {
        let mut t = PictureTracker::new(order_hints);
        t.packet(&[key(0)]);
        for packet in &packets {
            match packet {
                Packet::Lost => t.lose_packet(),
                Packet::Coded { hidden, shown } => {
                    let mut headers: Vec<_> = hidden
                        .iter()
                        .map(|&(oh, refresh)| inter(oh, false, refresh, [0; 7]))
                        .collect();
                    headers.push(inter(shown.0, true, shown.1, shown.2));
                    let before = t.pictures().len() + hidden.len();
                    if let Some(refs) = t.packet(&headers) {
                        for p in refs.pictures.iter().flatten() {
                            prop_assert!(*p < before, "a reference to a picture not yet decoded");
                        }
                    }
                }
                Packet::Repeat(slot) => {
                    prop_assert_eq!(t.packet(&[show_existing(*slot)]), None);
                }
            }
        }
        // A linear-search model of the module doc's three rules (the code uses a first-shown table
        // and a binary search per order hint).
        let display = t.display_frames();
        let shown = t.shown();
        for (id, picture) in t.pictures().iter().enumerate() {
            let model = shown
                .iter()
                .position(|&s| s == Some(id))
                .or_else(|| {
                    (picture.decoded_in..shown.len()).find(|&j| {
                        order_hints
                            && shown[j].is_some_and(|s| {
                                t.pictures()[s].order_hint == picture.order_hint
                            })
                    })
                })
                .unwrap_or(picture.decoded_in);
            prop_assert_eq!(display.frame_of(id), model, "picture {}", id);
            prop_assert!(model >= picture.decoded_in && model < shown.len());
        }
        prop_assert_eq!(shown.len(), packets.len() + 1);
    }
}

/// What a packet stands for by its header values is its last header's picture: the repeated
/// picture of a `show_existing_frame`, the last coded one of a packet that shows none, nothing
/// for a repeat of an empty slot. A hidden picture keeps the references it was decoded against,
/// which is what a later repeat of it reports.
#[test]
fn every_packet_stands_for_its_last_header_and_every_picture_keeps_its_references() {
    let (mut t, _) = aomenc_prefix();
    t.packet(&[inter(9, false, 1 << 7, [1, 2, 3, 4, 0, 0, 0])]); // hidden only
    t.lose_packet();
    t.packet(&[show_existing(6)]); // empty slot, after the loss
    assert_eq!(
        t.last(),
        [Some(0), Some(4), Some(3), Some(5), Some(6), None, None]
    );
    assert_eq!(
        t.shown()[4],
        None,
        "a packet showing nothing shows no picture"
    );
    // Packet 2 repeats order hint 2, decoded in packet 1 against slots 0..: LAST3 key, BWDREF
    // order hint 5, ALTREF order hint 11.
    let repeated = t.pictures()[t.last()[2].unwrap()];
    assert_eq!(repeated.order_hint, 2);
    let refs = repeated.references().unwrap();
    assert_eq!(refs.slots, [0, 0, 0, 0, 2, 0, 1]);
    assert_eq!(refs.pictures, [0, 0, 0, 0, 2, 0, 1].map(Some));
    // The hidden-only packet's picture was decoded after packet 3 refreshed slot 5.
    let hidden = t.pictures()[6];
    assert_eq!(hidden.slots_at_decode[5], Some(5));
    assert_eq!(
        hidden.references().unwrap().pictures,
        [
            Some(1),
            Some(2),
            Some(3),
            Some(4),
            Some(0),
            Some(0),
            Some(0)
        ]
    );
    // A slot number past 7 reads as empty here too.
    let odd = Picture {
        ref_frame_idx: Some([9, 0, 0, 0, 0, 0, 0]),
        ..hidden
    };
    assert_eq!(odd.references().unwrap().pictures[0], None);
}
