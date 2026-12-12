//! H.264 picture boundaries from NAL unit bytes alone, for the paths that do not parse slice
//! headers (index scans, quick counts).
//!
//! The full rule is `bitvue_avc`'s (`ParsedSlice::first_in_picture`, which `bitvue_avc::frames`
//! groups pictures by): 7.4.1.2.4 compares the slice header fields frame_num, pic_parameter_set_id,
//! field_pic_flag, bottom_field_flag, the POC fields and idr_pic_id with the first slice of the
//! current picture, and a slice at macroblock 0 of a colour plane that already had one starts a
//! new picture. Without parameter sets only the first bytes of a unit can be read, which gives
//! the parts of that rule that need no parameter set:
//!
//! | starts a new picture | 7.4.1.2.4 / bitvue_avc |
//! |---|---|
//! | the first slice of the stream, or the first after an access unit delimiter | same |
//! | IdrPicFlag (nal_unit_type 5 or not) differs from the current picture's | same |
//! | nal_ref_idc differs with one of the two 0 | same |
//! | first_mb_in_slice 0 when the current picture already had a slice at 0 | same, per colour plane |
//!
//! Slices (1, 5) and slice data partitions A (2) start with first_mb_in_slice, ue(v): it is 0
//! exactly when the first payload bit is 1 (emulation prevention cannot touch a first byte of
//! `1xxxxxxx`). Partitions B and C (3, 4) join the current picture.
//!
//! Where it differs from the full rule (counts and boundaries both):
//! - two pictures that differ only in fields the rule compares and whose first slices are not
//!   at macroblock 0 (arbitrary slice order with no slice at 0 in one picture: never in a
//!   conforming stream, every picture covers macroblock 0) merge;
//! - with separate colour planes (4:4:4, separate_colour_plane_flag) each plane's slice at 0
//!   starts a picture: three per picture;
//! - a redundant slice (redundant_pic_cnt > 0) at macroblock 0 starts a picture;
//! - with arbitrary slice order the picture is counted right but starts at its slice at
//!   macroblock 0, so slices of it before that one go to the picture before.

/// Picture boundaries of an H.264 byte stream from each NAL unit's first two bytes.
#[derive(Debug, Default, Clone)]
pub struct AvcPictureBoundary {
    current: Option<CurrentPicture>,
}

#[derive(Debug, Clone, Copy)]
struct CurrentPicture {
    idr: bool,
    reference: bool,
    had_mb0: bool,
}

impl AvcPictureBoundary {
    /// Feed the next NAL unit of the stream, from its header byte (two bytes are enough).
    /// `Some(true)`: a VCL NAL unit (nal_unit_type 1..=5) that starts a new picture;
    /// `Some(false)`: one of the current picture; `None`: not a VCL NAL unit.
    pub fn push(&mut self, nal: &[u8]) -> Option<bool> {
        let &b0 = nal.first()?;
        let reference = b0 & 0x60 != 0;
        match b0 & 0x1F {
            // An access unit delimiter starts an access unit (7.4.1.2.3)
            9 => {
                self.current = None;
                None
            }
            // Partitions B and C belong to the slice of their partition A
            3 | 4 => match self.current {
                Some(_) => Some(false),
                None => {
                    self.current = Some(CurrentPicture {
                        idr: false,
                        reference,
                        had_mb0: false,
                    });
                    Some(true)
                }
            },
            t @ (1 | 2 | 5) => {
                let idr = t == 5;
                let mb0 = nal.get(1).is_some_and(|b| b & 0x80 != 0);
                let new = match self.current {
                    None => true,
                    Some(cur) => {
                        cur.idr != idr || cur.reference != reference || (mb0 && cur.had_mb0)
                    }
                };
                match (&mut self.current, new) {
                    (Some(cur), false) => cur.had_mb0 |= mb0,
                    (current, _) => {
                        *current = Some(CurrentPicture {
                            idr,
                            reference,
                            had_mb0: mb0,
                        })
                    }
                }
                Some(new)
            }
            _ => None,
        }
    }
}

/// The pictures of an H.264 byte stream by [`AvcPictureBoundary`].
pub fn count_avc_pictures(data: &[u8]) -> usize {
    let mut boundary = AvcPictureBoundary::default();
    super::find_nal_ranges(data)
        .into_iter()
        .filter(|unit| boundary.push(&data[unit.start..unit.end]) == Some(true))
        .count()
}

#[cfg(test)]
#[path = "avc_picture_test.rs"]
pub(crate) mod tests;
