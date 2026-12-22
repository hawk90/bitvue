#![allow(hidden_glob_reexports)]
#![allow(unreachable_code)]
#![allow(non_camel_case_types)]
#![allow(unused_assignments)]
#![allow(unused_parens)]
#![allow(unused_imports)]
#![allow(dead_code)]
#![allow(unused_variables)]
#![allow(unused_mut)]
#![allow(unused_comparisons)]
#![allow(unused_doc_comments)]
//! Comprehensive tests for VVC bitreader module
//!
//! Tests BitReader, Exp-Golomb coding, emulation prevention

use bitvue_vvc::bitreader::{remove_emulation_prevention_bytes, BitReader};

// Basic reading tests
#[test]
fn test_read_bit_single_byte() {
    let data = vec![0b10110100];
    let mut reader = BitReader::new(&data);
    assert!(reader.read_bit().unwrap());
    assert!(!reader.read_bit().unwrap());
    assert!(reader.read_bit().unwrap());
}

#[test]
fn test_read_bits_single_byte() {
    let data = vec![0b10110010];
    let mut reader = BitReader::new(&data);
    assert_eq!(reader.read_bits(4).unwrap(), 0b1011);
    assert_eq!(reader.read_bits(4).unwrap(), 0b0010);
}

#[test]
fn test_read_byte_basic() {
    let data = vec![0xAB, 0xCD];
    let mut reader = BitReader::new(&data);
    assert_eq!(reader.read_byte().unwrap(), 0xAB);
    assert_eq!(reader.read_byte().unwrap(), 0xCD);
}

#[test]
fn test_skip_bits_basic() {
    let data = vec![0xFF, 0xAA];
    let mut reader = BitReader::new(&data);
    reader.skip_bits(8).unwrap();
    assert_eq!(reader.position(), 8);
    assert_eq!(reader.read_bits(8).unwrap(), 0xAA);
}

#[test]
fn test_byte_align_mid_byte() {
    let data = vec![0b10101010, 0xFF];
    let mut reader = BitReader::new(&data);
    reader.read_bit().unwrap();
    reader.byte_align();
    assert_eq!(reader.position(), 8);
    assert!(reader.is_byte_aligned());
}

#[test]
fn test_remove_emulation_prevention_single() {
    let data = vec![0x00, 0x00, 0x03, 0x01];
    let result = remove_emulation_prevention_bytes(&data);
    assert_eq!(result, vec![0x00, 0x00, 0x01]);
}

#[test]
fn test_remove_emulation_prevention_none() {
    let data = vec![0x00, 0x00, 0x01, 0x00];
    let result = remove_emulation_prevention_bytes(&data);
    assert_eq!(result, vec![0x00, 0x00, 0x01, 0x00]);
}

#[test]
fn test_remove_emulation_prevention_multiple() {
    let data = vec![
        0x00, 0x00, 0x03, 0x01, 0x00, 0x00, 0x03, 0x02, 0x00, 0x00, 0x03, 0x03,
    ];
    let result = remove_emulation_prevention_bytes(&data);
    assert_eq!(
        result,
        vec![0x00, 0x00, 0x01, 0x00, 0x00, 0x02, 0x00, 0x00, 0x03,]
    );
}

#[test]
fn test_read_ue_zero() {
    let data = vec![0b10000000];
    let mut reader = BitReader::new(&data);
    assert_eq!(reader.read_ue().unwrap(), 0);
}

#[test]
fn test_read_se_zero() {
    let data = vec![0b10000000];
    let mut reader = BitReader::new(&data);
    assert_eq!(reader.read_se().unwrap(), 0);
}

#[test]
fn test_read_rbsp_trailing_bits_valid() {
    let data = vec![0b10000000];
    let mut reader = BitReader::new(&data);
    assert!(reader.read_rbsp_trailing_bits().is_ok());
    assert!(reader.is_byte_aligned());
}

#[test]
fn test_read_rbsp_trailing_bits_invalid_stop() {
    let data = vec![0b00000000];
    let mut reader = BitReader::new(&data);
    assert!(reader.read_rbsp_trailing_bits().is_err());
}

#[test]
fn test_more_rbsp_data_true() {
    let data = vec![0xFF];
    let reader = BitReader::new(&data);
    assert!(reader.more_rbsp_data());
}

#[test]
fn test_more_rbsp_data_empty() {
    let data: &[u8] = &[];
    let reader = BitReader::new(data);
    assert!(!reader.more_rbsp_data());
}

#[test]
fn test_peek_bits_basic() {
    let data = vec![0b10110100];
    let reader = BitReader::new(&data);
    assert_eq!(reader.peek_bits(4).unwrap(), 0b1011);
    assert_eq!(reader.position(), 0);
}

#[test]
fn test_peek_bits_eof() {
    let data = vec![0x00];
    let reader = BitReader::new(&data);
    assert!(reader.peek_bits(9).is_err());
}

#[test]
fn test_read_u_basic() {
    let data = vec![0b10101010];
    let mut reader = BitReader::new(&data);
    assert_eq!(reader.read_u(4).unwrap(), 0b1010);
    assert_eq!(reader.read_u(4).unwrap(), 0b1010);
}

#[test]
fn test_read_f_basic() {
    let data = vec![0b11001100];
    let mut reader = BitReader::new(&data);
    assert_eq!(reader.read_f(8).unwrap(), 0b11001100);
}

bitvue_test_alloc::install!();

/// The accessors of the wrapper: the inner reader and its position, remaining bits, more
/// data, reads of more than 32 bits, and errors for reads past the end.
#[test]
fn wrapper_accessors_and_wide_reads() {
    let data = [0x12, 0x34, 0x56, 0x78, 0x9a, 0xbc];
    let mut r = BitReader::new(&data);
    assert_eq!((r.remaining_bits(), r.has_more_data()), (48, true));
    assert_eq!(r.read_bits_u64(40).unwrap(), 0x12_3456_789a);
    assert_eq!((r.position(), r.remaining_bits()), (40, 8));
    assert_eq!(r.inner().position(), 40);
    r.inner_mut().skip_bits(4).unwrap();
    assert_eq!(r.position(), 44);
    assert_eq!(r.read_bits(4).unwrap(), 0xc);
    assert_eq!((r.remaining_bits(), r.has_more_data()), (0, false));
    assert!(matches!(
        r.read_bits_u64(1),
        Err(bitvue_vvc::VvcError::UnexpectedEof(_))
    ));
}

/// The range-checked reads: the value at each end of the range is read, one past it is an
/// error naming the element.
#[test]
fn range_checked_reads_at_their_limits() {
    // ue(v) 2 = 011, se(v) -1 = 011, u(3) 3 = 011.
    let data = [0b0110_0000];
    fn e<T: std::fmt::Debug>(r: bitvue_vvc::Result<T>) -> String {
        r.unwrap_err().to_string()
    }
    assert_eq!(BitReader::new(&data).read_ue_in("a", 2, 2).unwrap(), 2);
    assert!(e(BitReader::new(&data).read_ue_in("a", 0, 1)).contains("a 2 out of range 0..=1"));
    assert!(e(BitReader::new(&data).read_ue_in("a", 3, 9)).contains("a 2 out of range 3..=9"));
    assert_eq!(BitReader::new(&data).read_se_in("b", -1, -1).unwrap(), -1);
    assert!(e(BitReader::new(&data).read_se_in("b", 0, 5)).contains("b -1 out of range 0..=5"));
    assert_eq!(BitReader::new(&data).read_u_in("c", 3, 3, 3).unwrap(), 3);
    assert!(e(BitReader::new(&data).read_u_in("c", 3, 4, 7)).contains("c 3 out of range 4..=7"));
}

proptest::proptest! {
    /// rbsp_trailing_bits() / byte_alignment() against a model: from any bit position, a 1
    /// bit then 0 bits up to the byte boundary is accepted and ends byte aligned; any other
    /// pattern is an error.
    #[test]
    fn trailing_and_alignment_bits_match_the_model(
        byte in proptest::prelude::any::<u8>(),
        skip in 0u64..8,
    ) {
        let data = [byte, 0];
        let tail = byte & (0xff >> skip);
        let want = tail == 0x80 >> skip;
        let mut r = BitReader::new(&data);
        r.skip_bits(skip).unwrap();
        let got = r.read_rbsp_trailing_bits();
        proptest::prop_assert_eq!(got.is_ok(), want, "{:08b} from bit {}", byte, skip);
        if want {
            proptest::prop_assert_eq!(r.position(), 8);
        }
        let mut r = BitReader::new(&data);
        r.skip_bits(skip).unwrap();
        proptest::prop_assert_eq!(r.read_byte_alignment().is_ok(), want);
    }
}
