//! End of an RBSP (H.264 / H.265 / H.266 7.2, 7.3.2.11 / 7.3.2.11 / 7.3.2.21): the
//! rbsp_stop_one_bit is the last bit equal to 1 of the RBSP. After it come rbsp_alignment_zero_bits
//! and, in a NAL unit, possibly cabac_zero_words or trailing zero bytes; all of them are 0, so the
//! stop bit is found from the end of the data.

/// Bit position of the last bit equal to 1 in `data` (the rbsp_stop_one_bit of an RBSP whose
/// trailing zero bytes are ignored), or `None` when every bit is 0.
pub fn rbsp_stop_bit_position(data: &[u8]) -> Option<u64> {
    let (i, byte) = data.iter().enumerate().rev().find(|(_, b)| **b != 0)?;
    Some(i as u64 * 8 + 7 - u64::from(byte.trailing_zeros()))
}

/// `more_rbsp_data()` (7.2) of a reader at bit `position` of the RBSP `data`: a bit other than
/// the rbsp_stop_one_bit is left before it.
pub fn more_rbsp_data(data: &[u8], position: u64) -> bool {
    rbsp_stop_bit_position(data).is_some_and(|stop| position < stop)
}

/// `rbsp_trailing_bits()` at bit `position` of the RBSP `data` and nothing but zero bits after
/// it: the syntax structure `what` was read to its last bit. The error names `what` and both bit
/// positions (or says there is no rbsp_stop_one_bit).
pub fn check_rbsp_trailing_bits(
    data: &[u8],
    position: u64,
    what: &str,
) -> std::result::Result<(), String> {
    match rbsp_stop_bit_position(data) {
        Some(stop) if stop == position => Ok(()),
        Some(stop) => Err(format!(
            "{what}: syntax ends at bit {position} but rbsp_stop_one_bit is at bit {stop}"
        )),
        None => Err(format!("{what}: no rbsp_stop_one_bit")),
    }
}

impl super::BitReader<'_> {
    /// [`more_rbsp_data`] at the current position of this reader's data (the RBSP).
    pub fn more_rbsp_data(&self) -> bool {
        more_rbsp_data(self.data, self.position())
    }

    /// [`check_rbsp_trailing_bits`] at the current position of this reader's data (the RBSP).
    pub fn check_rbsp_trailing_bits(&self, what: &str) -> std::result::Result<(), String> {
        check_rbsp_trailing_bits(self.data, self.position(), what)
    }

    /// [`rbsp_stop_bit_position`] of this reader's data.
    pub fn rbsp_stop_bit_position(&self) -> Option<u64> {
        rbsp_stop_bit_position(self.data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::BitReader;

    #[test]
    fn stop_bit_is_the_last_one_bit_ignoring_zero_bytes() {
        assert_eq!(rbsp_stop_bit_position(&[]), None);
        assert_eq!(rbsp_stop_bit_position(&[0, 0, 0]), None);
        assert_eq!(rbsp_stop_bit_position(&[0x80]), Some(0));
        assert_eq!(rbsp_stop_bit_position(&[0x01]), Some(7));
        assert_eq!(rbsp_stop_bit_position(&[0xFF, 0x10, 0, 0]), Some(11));
        // cabac_zero_words after the RBSP (0x0000 once emulation prevention is removed)
        assert_eq!(rbsp_stop_bit_position(&[0xA4, 0x80, 0, 0, 0, 0]), Some(8));
    }

    #[test]
    fn more_rbsp_data_is_false_at_and_after_the_stop_bit() {
        let data = [0b1010_0000, 0, 0];
        assert!(more_rbsp_data(&data, 0));
        assert!(more_rbsp_data(&data, 1));
        assert!(!more_rbsp_data(&data, 2));
        assert!(!more_rbsp_data(&data, 3));
        assert!(!more_rbsp_data(&data, 24));
        assert!(!more_rbsp_data(&[0, 0], 0));
    }

    #[test]
    fn trailing_bits_check_names_structure_and_positions() {
        let data = [0b1010_0000, 0, 0];
        assert_eq!(check_rbsp_trailing_bits(&data, 2, "SPS"), Ok(()));
        assert_eq!(
            check_rbsp_trailing_bits(&data, 1, "SPS"),
            Err("SPS: syntax ends at bit 1 but rbsp_stop_one_bit is at bit 2".to_string())
        );
        assert_eq!(
            check_rbsp_trailing_bits(&data, 3, "PPS"),
            Err("PPS: syntax ends at bit 3 but rbsp_stop_one_bit is at bit 2".to_string())
        );
        assert_eq!(
            check_rbsp_trailing_bits(&[0, 0], 0, "VPS"),
            Err("VPS: no rbsp_stop_one_bit".to_string())
        );
    }

    #[test]
    fn reader_methods_use_the_readers_data() {
        let data = [0b1101_1000, 0];
        let mut r = BitReader::new(&data);
        assert_eq!(r.rbsp_stop_bit_position(), Some(4));
        r.skip_bits(3).unwrap();
        assert!(r.more_rbsp_data());
        assert!(r.check_rbsp_trailing_bits("x").is_err());
        r.skip_bits(1).unwrap();
        assert!(!r.more_rbsp_data());
        assert_eq!(r.check_rbsp_trailing_bits("x"), Ok(()));
    }
}
