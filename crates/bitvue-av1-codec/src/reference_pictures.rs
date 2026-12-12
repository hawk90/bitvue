//! Which displayed frame each reference of a frame points to (#953).
//!
//! `ref_frame_idx[i]` (spec 5.9.2) names a DPB slot; the slot holds a decoded *picture*, and the
//! frame a viewer calls it is the packet (IVF frame, 0-based) that *shows* that picture -- not the
//! packet that decoded it. The two differ whenever a packet carries hidden frames: aomenc's
//! `av1_aomenc_testsrc2.ivf` decodes the pictures of order hints 11, 5, 2 and 1 in packet 1, then
//! shows order hint 2 in packet 2 (`show_existing_frame`), 5 in packet 5, and codes an overlay of
//! order hint 11 in packet 11. Frame 3's LAST therefore points to frame 2, BWDREF to frame 5 and
//! ALTREF to frame 11 -- the frames a viewer sees those pictures as.
//!
//! A picture's frame is, in order of preference:
//! 1. the first packet that shows it (its own shown header, or a later `show_existing_frame`);
//! 2. when the sequence codes order hints, the first packet from its decode on that shows a
//!    picture with the same order hint (an overlay frame re-codes a hidden ALTREF at the same
//!    output position, spec 7.20's `OrderHint` is "expected output order");
//! 3. the packet that decoded it (a picture that is never output, with no overlay).
//!
//! Showing a key frame again (`show_existing_frame`) refreshes every slot with it (spec 7.21).

use std::collections::HashMap;

use crate::FrameHeader;
use bitvue_engine::FrameType;

/// Index of a decoded picture in [`PictureTracker::pictures`].
pub type PictureId = usize;

/// One decoded picture: a frame header that was not `show_existing_frame`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Picture {
    pub order_hint: u32,
    pub frame_type: FrameType,
    /// The packet (0-based) whose frame header coded it.
    pub decoded_in: usize,
    /// The picture each DPB slot held when it was decoded (what its `ref_frame_idx` names);
    /// `None` for a slot nothing known was put in.
    pub slots_at_decode: [Option<PictureId>; 8],
    /// Its `ref_frame_idx`; `None` for an intra frame.
    pub ref_frame_idx: Option<[u8; 7]>,
}

impl Picture {
    /// The references it was decoded against, LAST..ALTREF.
    pub fn references(&self) -> Option<ShownReferences> {
        self.ref_frame_idx.map(|slots| ShownReferences {
            slots,
            // A slot number past 7 cannot come from 3 bits; it reads as empty.
            pictures: slots.map(|slot| {
                self.slots_at_decode
                    .get(usize::from(slot))
                    .copied()
                    .flatten()
            }),
        })
    }
}

/// The references of the frame a packet shows, as they stood when that frame was decoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShownReferences {
    /// `ref_frame_idx`: the slot each of LAST..ALTREF reads.
    pub slots: [u8; 7],
    /// The picture each slot held; `None` for a slot nothing known was put in.
    pub pictures: [Option<PictureId>; 7],
}

/// Follows the DPB slots packet by packet; see the module doc. Feed every packet in order, one
/// [`PictureTracker::packet`] or [`PictureTracker::lose_packet`] call each.
#[derive(Debug, Clone)]
pub struct PictureTracker {
    enable_order_hint: bool,
    slots: [Option<PictureId>; 8],
    pictures: Vec<Picture>,
    /// The picture each packet shows; `None` when unknown (unreadable, shows none or several).
    shown: Vec<Option<PictureId>>,
    /// The picture of each packet's last header (a coded frame, or the one a
    /// `show_existing_frame` repeats); `None` for no header, an unreadable packet or a repeat of
    /// an empty slot.
    last: Vec<Option<PictureId>>,
}

impl PictureTracker {
    /// `enable_order_hint` from the sequence header: without it every order hint is 0 and must not
    /// be used to match pictures.
    pub fn new(enable_order_hint: bool) -> Self {
        Self {
            enable_order_hint,
            slots: [None; 8],
            pictures: Vec::new(),
            shown: Vec::new(),
            last: Vec::new(),
        }
    }

    pub fn pictures(&self) -> &[Picture] {
        &self.pictures
    }

    /// The picture every packet so far shows.
    pub fn shown(&self) -> &[Option<PictureId>] {
        &self.shown
    }

    /// The picture of every packet's last header so far: what a packet stands for when it is
    /// asked about by its header values (a temporal unit has one shown frame, last).
    pub fn last(&self) -> &[Option<PictureId>] {
        &self.last
    }

    /// A packet whose headers could not be read: what it refreshed is unknown, so every slot is
    /// forgotten.
    pub fn lose_packet(&mut self) {
        self.slots = [None; 8];
        self.shown.push(None);
        self.last.push(None);
    }

    /// Advances past one packet's frame headers (all of them, in order). Returns the references of
    /// the frame the packet shows, when it shows exactly one coded inter frame.
    pub fn packet(&mut self, headers: &[FrameHeader]) -> Option<ShownReferences> {
        let packet = self.shown.len();
        let shown_count = headers
            .iter()
            .filter(|h| h.show_existing_frame || h.show_frame)
            .count();
        let mut shown = None;
        let mut last = None;
        let mut references = None;
        for header in headers {
            if header.show_existing_frame {
                let held = header
                    .frame_to_show_map_idx
                    .and_then(|slot| self.slots.get(slot as usize).copied().flatten());
                if let Some(id) = held {
                    if self.pictures[id].frame_type == FrameType::Key {
                        self.slots = [Some(id); 8];
                    }
                }
                shown = held;
                last = held;
                continue;
            }
            let id = self.pictures.len();
            let picture = Picture {
                order_hint: header.order_hint,
                frame_type: header.frame_type,
                decoded_in: packet,
                slots_at_decode: self.slots,
                ref_frame_idx: header.ref_frame_idx,
            };
            if header.show_frame {
                shown = Some(id);
                if shown_count == 1 {
                    references = picture.references();
                }
            }
            self.pictures.push(picture);
            last = Some(id);
            match header.refresh_frame_flags {
                Some(flags) => {
                    for (i, slot) in self.slots.iter_mut().enumerate() {
                        if (flags >> i) & 1 == 1 {
                            *slot = Some(id);
                        }
                    }
                }
                None => self.slots = [None; 8],
            }
        }
        self.shown.push(if shown_count == 1 { shown } else { None });
        self.last.push(last);
        references
    }

    /// The frame each picture is shown as, for the packets fed so far.
    pub fn display_frames(&self) -> DisplayFrames {
        let mut first_shown = vec![None; self.pictures.len()];
        let mut by_order_hint: HashMap<u32, Vec<usize>> = HashMap::new();
        for (packet, shown) in self.shown.iter().enumerate() {
            let Some(id) = *shown else { continue };
            first_shown[id].get_or_insert(packet);
            by_order_hint
                .entry(self.pictures[id].order_hint)
                .or_default()
                .push(packet);
        }
        let frames = self
            .pictures
            .iter()
            .zip(first_shown)
            .map(|(picture, first)| {
                first
                    .or_else(|| {
                        if !self.enable_order_hint {
                            return None;
                        }
                        let packets = by_order_hint.get(&picture.order_hint)?;
                        let at = packets.partition_point(|&p| p < picture.decoded_in);
                        packets.get(at).copied()
                    })
                    .unwrap_or(picture.decoded_in)
            })
            .collect();
        DisplayFrames { frames }
    }
}

/// Picture -> the frame (packet) it is shown as; see the module doc.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisplayFrames {
    frames: Vec<usize>,
}

impl DisplayFrames {
    pub fn frame_of(&self, picture: PictureId) -> usize {
        self.frames[picture]
    }
}

#[cfg(test)]
#[path = "reference_pictures_test.rs"]
mod tests;
