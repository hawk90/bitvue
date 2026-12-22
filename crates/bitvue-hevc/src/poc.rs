//! Picture order count, PicOrderCntVal (ITU-T H.265 8.3.1).

use crate::nal::{NalUnitHeader, NalUnitType};

/// Decoding-order state for 8.3.1: prevTid0Pic and whether the next IRAP picture has
/// NoRaslOutputFlag 1.
#[derive(Debug, Default)]
pub(crate) struct PocState {
    /// (PicOrderCntMsb, slice_pic_order_cnt_lsb) of prevTid0Pic: the previous picture with
    /// TemporalId 0 that is not a RASL, RADL or sub-layer non-reference picture.
    prev_tid0: Option<(i32, i32)>,
    /// A picture has been seen: the next IRAP is not the first picture in the bitstream.
    pictures_seen: bool,
    /// An end of sequence NAL unit came after the last picture (8.1.3).
    after_end_of_sequence: bool,
}

impl PocState {
    /// An end of sequence NAL unit: the next picture (an IRAP) has NoRaslOutputFlag 1.
    pub(crate) fn end_of_sequence(&mut self) {
        self.after_end_of_sequence = true;
    }

    /// PicOrderCntVal of a picture and its NoRaslOutputFlag, from its first slice segment.
    pub(crate) fn picture(
        &mut self,
        nal: &NalUnitHeader,
        poc_lsb: u32,
        max_poc_lsb: i32,
    ) -> (i32, bool) {
        let nal_type = nal.nal_unit_type;
        // NoRaslOutputFlag (8.1.3): IDR, BLA, the first picture in the bitstream, the first
        // picture after an end of sequence NAL unit. HandleCraAsBlaFlag (external) is 0.
        let no_rasl_output = nal_type.is_irap()
            && (nal_type.is_idr()
                || nal_type.is_bla()
                || !self.pictures_seen
                || self.after_end_of_sequence);
        self.pictures_seen = true;
        self.after_end_of_sequence = false;

        let lsb = poc_lsb as i32;
        let msb = if no_rasl_output {
            0
        } else {
            // Without a prevTid0Pic (a stream that does not start with an IRAP picture) the
            // previous POC is taken as 0.
            let (prev_msb, prev_lsb) = self.prev_tid0.unwrap_or((0, 0));
            if lsb < prev_lsb && prev_lsb - lsb >= max_poc_lsb / 2 {
                prev_msb + max_poc_lsb
            } else if lsb > prev_lsb && lsb - prev_lsb > max_poc_lsb / 2 {
                prev_msb - max_poc_lsb
            } else {
                prev_msb
            }
        };

        if nal.temporal_id() == 0
            && !nal_type.is_rasl()
            && !nal_type.is_radl()
            && !nal_type.is_sub_layer_non_reference()
        {
            self.prev_tid0 = Some((msb, lsb));
        }
        (msb + lsb, no_rasl_output)
    }
}

impl NalUnitType {
    /// Sub-layer non-reference picture (SLNR): TRAIL_N, TSA_N, STSA_N, RADL_N, RASL_N,
    /// RSV_VCL_N10/12/14 (Table 7-1).
    pub fn is_sub_layer_non_reference(&self) -> bool {
        matches!(
            self,
            Self::TrailN
                | Self::TsaN
                | Self::StsaN
                | Self::RadlN
                | Self::RaslN
                | Self::RsvVclN10
                | Self::RsvVclN12
                | Self::RsvVclN14
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nal(nal_unit_type: NalUnitType) -> NalUnitHeader {
        NalUnitHeader {
            nal_unit_type,
            nuh_layer_id: 0,
            nuh_temporal_id_plus1: 1,
        }
    }

    /// PicOrderCntVal of a TRAIL_R picture with `lsb` after a prevTid0Pic of (msb, prev_lsb),
    /// MaxPicOrderCntLsb 16.
    fn poc(prev: (i32, i32), lsb: u32) -> i32 {
        let mut state = PocState {
            prev_tid0: Some(prev),
            pictures_seen: true,
            after_end_of_sequence: false,
        };
        state.picture(&nal(NalUnitType::TrailR), lsb, 16).0
    }

    /// The two wrap conditions of 8-1 at their boundaries (half of 16 is 8): MSB + Max when
    /// prevPicOrderCntLsb - lsb >= Max / 2, MSB - Max when lsb - prevPicOrderCntLsb > Max / 2.
    #[test]
    fn poc_msb_wraps_at_exactly_half_forward_and_past_half_backward() {
        // forward: differences 7, 8, 9
        assert_eq!(poc((0, 9), 2), 2);
        assert_eq!(poc((0, 10), 2), 18);
        assert_eq!(poc((0, 11), 2), 18);
        assert_eq!(poc((32, 10), 2), 50);
        // backward: differences 7, 8, 9
        assert_eq!(poc((0, 2), 9), 9);
        assert_eq!(poc((0, 2), 10), 10);
        assert_eq!(poc((0, 2), 11), -5);
        assert_eq!(poc((32, 2), 10), 42);
        assert_eq!(poc((32, 2), 11), 27);
        // equal LSBs
        assert_eq!(poc((32, 2), 2), 34);
    }

    /// An IRAP picture with NoRaslOutputFlag 1 (IDR, BLA, first picture, after an end of
    /// sequence) has MSB 0 at any difference; a CRA in the middle of the stream does not.
    #[test]
    fn no_rasl_output_irap_pictures_restart_the_msb() {
        for t in [NalUnitType::IdrWRadl, NalUnitType::BlaWLp] {
            let mut state = PocState {
                prev_tid0: Some((32, 2)),
                pictures_seen: true,
                after_end_of_sequence: false,
            };
            assert_eq!(state.picture(&nal(t), 11, 16), (11, true), "{t:?}");
        }
        let mut state = PocState {
            prev_tid0: Some((32, 2)),
            pictures_seen: true,
            after_end_of_sequence: false,
        };
        assert_eq!(
            state.picture(&nal(NalUnitType::CraNut), 11, 16),
            (27, false)
        );
        state.end_of_sequence();
        assert_eq!(state.picture(&nal(NalUnitType::CraNut), 11, 16), (11, true));
        let mut first = PocState::default();
        assert_eq!(first.picture(&nal(NalUnitType::CraNut), 11, 16), (11, true));
    }
}
