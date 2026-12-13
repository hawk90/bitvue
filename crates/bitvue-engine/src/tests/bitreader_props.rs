//! BitReader error paths, truncation and property tests (#574).
//!
//! Model tests compare against a plain `Vec<bool>` of the input bits; round trips encode values
//! with a reference encoder written here and read them back; truncation tests cut a valid
//! encoding at every bit position.

use crate::bitreader::{
    remove_emulation_prevention_bytes, BitReader, BlanketBitReaderError,
    EngineMappedBitReaderError, ExpGolombReader, Leb128Reader, LsbBitReader, UvlcReader,
    WrappedBitReader,
};
use crate::BitvueError;
use proptest::prelude::*;

// ---------------------------------------------------------------------------
// Reference encoders and models
// ---------------------------------------------------------------------------

fn msb_bits(data: &[u8]) -> Vec<bool> {
    data.iter()
        .flat_map(|&b| (0..8).rev().map(move |i| (b >> i) & 1 == 1))
        .collect()
}

fn lsb_bits(data: &[u8]) -> Vec<bool> {
    data.iter()
        .flat_map(|&b| (0..8).map(move |i| (b >> i) & 1 == 1))
        .collect()
}

/// Packs bits MSB-first, padding the last byte with `pad`.
fn pack(bits: &[bool], pad: bool) -> Vec<u8> {
    bits.chunks(8)
        .map(|c| {
            (0..8).fold(0u8, |acc, i| {
                (acc << 1) | u8::from(c.get(i).copied().unwrap_or(pad))
            })
        })
        .collect()
}

/// ue(v): `M` zeros, a one, then the low `M` bits of `v + 1`.
fn push_ue(bits: &mut Vec<bool>, v: u32) {
    let x = v as u64 + 1;
    let m = 63 - x.leading_zeros();
    bits.extend(std::iter::repeat_n(false, m as usize));
    for i in (0..=m).rev() {
        bits.push((x >> i) & 1 == 1);
    }
}

fn se_to_ue(v: i32) -> u32 {
    if v > 0 {
        (v as u32) * 2 - 1
    } else {
        v.unsigned_abs() * 2
    }
}

fn leb128(mut v: u64) -> Vec<u8> {
    let mut out = Vec::new();
    loop {
        let byte = (v & 0x7F) as u8;
        v >>= 7;
        if v == 0 {
            out.push(byte);
            return out;
        }
        out.push(byte | 0x80);
    }
}

/// Reference signed LEB128 encoder (two's complement, sign bit is bit 6 of the last byte).
fn sleb128(mut v: i64) -> Vec<u8> {
    let mut out = Vec::new();
    loop {
        let byte = (v & 0x7F) as u8;
        v >>= 7;
        let done = (v == 0 && byte & 0x40 == 0) || (v == -1 && byte & 0x40 != 0);
        if done {
            out.push(byte);
            return out;
        }
        out.push(byte | 0x80);
    }
}

fn eof_at(r: Result<impl std::fmt::Debug, BitvueError>) -> u64 {
    match r {
        Err(BitvueError::UnexpectedEof(at)) => at,
        other => panic!("expected UnexpectedEof, got {other:?}"),
    }
}

fn is_parse(r: Result<impl std::fmt::Debug, BitvueError>) -> bool {
    matches!(r, Err(BitvueError::Parse { .. }))
}

// ---------------------------------------------------------------------------
// MSB reader: boundaries and error paths
// ---------------------------------------------------------------------------

#[test]
fn remaining_bytes_and_data_are_empty_after_the_last_byte() {
    let data = [0xAB, 0xCD];
    let mut r = BitReader::new(&data);
    assert_eq!(r.remaining_bytes(), 2);
    r.read_bits(12).unwrap();
    // A partly read byte still counts as one byte.
    assert_eq!(r.remaining_bytes(), 1);
    assert_eq!(r.remaining_data(), &[0xCD]);
    r.read_bits(4).unwrap();
    assert_eq!(r.remaining_bytes(), 0);
    assert!(r.remaining_data().is_empty());
    assert_eq!(r.remaining_bits(), 0);
    assert!(!r.has_more());
}

#[test]
fn read_bits_u64_eof_leaves_the_position_unchanged() {
    let data = [0xFF];
    let mut r = BitReader::new(&data);
    r.read_bit().unwrap();
    assert_eq!(eof_at(r.read_bits_u64(8)), 1);
    assert_eq!(r.position(), 1);
    // 7 bits still fit.
    assert_eq!(r.read_bits_u64(7).unwrap(), 0x7F);
}

#[test]
fn read_bits_u64_across_unaligned_bytes() {
    // 0b1010_1100 0b0101_0011 0b1111_0000: read 3, then 13 (5 + 8 split), then the rest.
    let data = [0b1010_1100, 0b0101_0011, 0b1111_0000];
    let mut r = BitReader::new(&data);
    assert_eq!(r.read_bits_u64(3).unwrap(), 0b101);
    assert_eq!(r.read_bits_u64(13).unwrap(), 0b0_1100_0101_0011);
    // A read that stops mid-byte.
    assert_eq!(r.read_bits_u64(3).unwrap(), 0b111);
    assert_eq!(r.position(), 19);
    assert_eq!(r.read_bits_u64(5).unwrap(), 0b1_0000);
    assert!(r.read_bits_u64(1).is_err());
}

#[test]
fn read_bits_u64_full_width_and_over_width() {
    let data = [0x80, 0, 0, 0, 0, 0, 0, 1, 0xFF];
    let mut r = BitReader::new(&data);
    assert!(is_parse(r.read_bits_u64(65)));
    assert_eq!(r.position(), 0);
    assert_eq!(r.read_bits_u64(64).unwrap(), 0x8000_0000_0000_0001);
    assert_eq!(r.read_bits_u64(0).unwrap(), 0);
}

#[test]
fn skip_bits_to_the_exact_end_succeeds_and_one_past_fails() {
    let data = [0u8; 3];
    let mut r = BitReader::new(&data);
    r.skip_bits(3).unwrap();
    // One bit past the end: rejected, position kept.
    assert_eq!(eof_at(r.skip_bits(22)), 3);
    assert_eq!(r.position(), 3);
    // A whole byte past the end.
    assert!(r.skip_bits(29).is_err());
    r.skip_bits(21).unwrap();
    assert_eq!(r.position(), 24);
    assert_eq!(r.remaining_bits(), 0);
    r.skip_bits(0).unwrap();
    assert!(r.skip_bits(1).is_err());
}

#[test]
fn skip_bits_overflowing_the_position_is_a_decode_error() {
    let data = [0u8; 2];
    let mut r = BitReader::new(&data);
    r.read_bit().unwrap();
    assert!(matches!(r.skip_bits(u64::MAX), Err(BitvueError::Decode(_))));
    assert_eq!(r.position(), 1);
}

#[test]
fn peek_bits_rejects_zero_and_over_32() {
    let data = [0xFF; 8];
    let r = BitReader::new(&data);
    assert!(is_parse(r.peek_bits(0)));
    assert!(is_parse(r.peek_bits(33)));
    assert_eq!(r.peek_bits(32).unwrap(), u32::MAX);
    assert_eq!(r.position(), 0);
}

#[test]
fn read_byte_aligned_and_unaligned_eof() {
    let data = [0x12, 0x34];
    let mut r = BitReader::new(&data);
    assert_eq!(r.read_byte().unwrap(), 0x12);
    r.read_bits(4).unwrap();
    // Unaligned with only 4 bits left.
    assert!(r.read_byte().is_err());
    r.read_bits(4).unwrap();
    assert_eq!(eof_at(r.read_byte()), 16);
}

// ---------------------------------------------------------------------------
// LSB reader
// ---------------------------------------------------------------------------

#[test]
fn lsb_read_bits_zero_and_over_32() {
    let data = [0xFF; 5];
    let mut r = LsbBitReader::new(&data);
    assert_eq!(r.read_bits(0).unwrap(), 0);
    assert_eq!(r.position(), 0);
    assert!(is_parse(r.read_bits(33)));
    assert_eq!(r.position(), 0);
    assert_eq!(r.read_bits(32).unwrap(), u32::MAX);
}

#[test]
fn lsb_byte_align_only_moves_when_unaligned() {
    let data = [0b0000_0101, 0b1000_0000];
    let mut r = LsbBitReader::new(&data);
    r.byte_align();
    assert_eq!(r.position(), 0);
    assert!(r.is_byte_aligned());
    assert!(r.read_bit().unwrap());
    assert!(!r.is_byte_aligned());
    r.byte_align();
    assert_eq!(r.position(), 8);
    assert!(r.is_byte_aligned());
    assert_eq!(r.remaining_bits(), 8);
    assert_eq!(r.read_bits(8).unwrap(), 0x80);
    assert!(!r.has_more());
    assert_eq!(eof_at(r.read_bit()), 16);
}

#[test]
fn lsb_skip_bits_boundaries() {
    let data = [0u8; 2];
    let mut r = LsbBitReader::new(&data);
    r.skip_bits(16).unwrap();
    assert_eq!(r.remaining_bits(), 0);
    assert!(r.skip_bits(1).is_err());
    let mut r = LsbBitReader::new(&data);
    r.read_bit().unwrap();
    assert!(matches!(r.skip_bits(u64::MAX), Err(BitvueError::Decode(_))));
}

// ---------------------------------------------------------------------------
// Exp-Golomb / UVLC
// ---------------------------------------------------------------------------

#[test]
fn ue_zero_on_the_fast_path() {
    // 32+ bits available and a leading one: ue(v) = 0 via the leading_zeros() path.
    let data = [0x80, 0, 0, 0, 0];
    let mut r = BitReader::new(&data);
    assert_eq!(r.read_ue().unwrap(), 0);
    assert_eq!(r.position(), 1);
}

#[test]
fn ue_largest_value_on_both_paths() {
    // 31 zeros, a one, then 31 ones: 2^32 - 2, the largest ue(v) that fits a u32.
    let mut bits = Vec::new();
    push_ue(&mut bits, u32::MAX - 1);
    assert_eq!(bits.len(), 63);
    let data = pack(&bits, false);
    let mut r = BitReader::new(&data);
    assert_eq!(r.read_ue().unwrap(), u32::MAX - 1);
    assert_eq!(r.position(), 63);
}

#[test]
fn ue_32_zero_bits_is_rejected_without_consuming() {
    let data = [0u8; 5];
    let mut r = BitReader::new(&data);
    assert!(is_parse(r.read_ue()));
    assert_eq!(r.position(), 0);
}

#[test]
fn ue_short_input_of_zeros_is_eof() {
    // Fewer than 32 bits: the bit-by-bit path runs out before 32 zeros.
    let data = [0u8; 3];
    let mut r = BitReader::new(&data);
    assert_eq!(eof_at(r.read_ue()), 24);
}

#[test]
fn se_extremes() {
    for v in [0, 1, -1, i32::MAX, -i32::MAX] {
        let mut bits = Vec::new();
        push_ue(&mut bits, se_to_ue(v));
        let data = pack(&bits, false);
        let mut r = BitReader::new(&data);
        assert_eq!(r.read_se().unwrap(), v, "se({v})");
    }
}

#[test]
fn uvlc_32_zeros_is_rejected() {
    let data = [0u8, 0, 0, 0, 0x80];
    let mut r = BitReader::new(&data);
    assert!(is_parse(r.read_uvlc()));
}

// ---------------------------------------------------------------------------
// LEB128
// ---------------------------------------------------------------------------

#[test]
fn leb128_eight_continuation_bytes_is_the_longest_accepted() {
    // 8 continuation bytes + a final byte: shift reaches 56, which is still allowed.
    // AV1's leb128() would reject this 9-byte encoding (#1044).
    let mut data = vec![0xFF; 8];
    data.push(0x7F);
    let mut r = BitReader::new(&data);
    assert_eq!(r.read_leb128().unwrap(), (1u64 << 63) - 1);
    // A ninth continuation byte goes past 56 bits of shift.
    let data = [0x80u8; 10];
    let mut r = BitReader::new(&data);
    assert!(is_parse(r.read_leb128()));
    assert_eq!(r.position(), 72);
}

#[test]
fn leb128_i64_non_negative_values() {
    for (bytes, want) in [
        (&[0x00][..], 0i64),
        (&[0x3F][..], 63),
        (&[0xC0, 0x00][..], 64),
        (&[0xE5, 0x8E, 0x26][..], 624_485),
    ] {
        let mut r = BitReader::new(bytes);
        assert_eq!(r.read_leb128_i64().unwrap(), want, "{bytes:02X?}");
        assert_eq!(r.position(), bytes.len() as u64 * 8);
    }
}

#[test]
fn leb128_i64_sign_bit_with_all_ones_payload() {
    // Encodings whose last payload byte is all ones decode to the right negative value.
    for (bytes, want) in [
        (&[0x7F][..], -1i64),
        (&[0xFF, 0x7F][..], -1),
        (&[0x80, 0x7F][..], -128),
    ] {
        let mut r = BitReader::new(bytes);
        assert_eq!(r.read_leb128_i64().unwrap(), want, "{bytes:02X?}");
    }
}

#[test]
fn leb128_i64_sign_extends_from_the_last_payload_bit() {
    // #874: the sign bit is bit 6 of the last byte, so the extension starts after its 7 bits.
    for (bytes, want) in [
        (&[0x40][..], -64i64),
        (&[0x7E][..], -2),
        (&[0x80, 0x40][..], -8192),
        (&[0xC0, 0xBB, 0x78][..], -123_456),
    ] {
        let mut r = BitReader::new(bytes);
        assert_eq!(r.read_leb128_i64().unwrap(), want, "{bytes:02X?}");
        assert_eq!(r.position(), bytes.len() as u64 * 8);
    }
}

#[test]
fn lsb_read_bits_eof_leaves_the_position_unchanged() {
    // #874: a read that runs out of data fails before consuming the bits that do exist.
    let data = [0xA5u8];
    let mut r = LsbBitReader::new(&data);
    r.read_bits(3).unwrap();
    assert!(matches!(r.read_bits(6), Err(BitvueError::UnexpectedEof(3))));
    assert_eq!(r.position(), 3);
    assert_eq!(r.read_bits(5).unwrap(), 0xA5 >> 3);
}

#[test]
fn leb128_i64_truncated_and_overlong() {
    let mut r = BitReader::new(&[0x80, 0x80]);
    assert_eq!(eof_at(r.read_leb128_i64()), 16);
    let data = [0x80u8; 12];
    let mut r = BitReader::new(&data);
    assert!(is_parse(r.read_leb128_i64()));
    assert_eq!(r.position(), 72);
}

// ---------------------------------------------------------------------------
// Emulation prevention
// ---------------------------------------------------------------------------

#[test]
fn emulation_prevention_input_over_the_cap_is_copied_unchanged() {
    const CAP: usize = 50 * 1024 * 1024;
    let mut data = vec![0u8; CAP + 1];
    data[2] = 0x03; // 00 00 03 would be stripped under the cap.
    let out = remove_emulation_prevention_bytes(&data);
    assert_eq!(out.len(), CAP + 1);
    assert_eq!(out[2], 0x03);
}

#[test]
fn emulation_prevention_input_of_exactly_the_cap_is_still_processed() {
    // The cap is "more than 50 MiB": an input of exactly 50 MiB is still unescaped.
    const CAP: usize = 50 * 1024 * 1024;
    let mut data = vec![0u8; CAP];
    data[CAP - 1] = 0x03; // 00 00 03 at the very end
    let out = remove_emulation_prevention_bytes(&data);
    assert_eq!(out.len(), CAP - 1);
    assert!(out.iter().all(|&b| b == 0));
}

#[test]
fn emulation_prevention_back_to_back_and_trailing() {
    // Two escapes in a row, then 00 00 03 at the very end.
    let raw = [0, 0, 3, 0, 0, 3, 1, 0, 0, 3];
    assert_eq!(
        remove_emulation_prevention_bytes(&raw),
        vec![0, 0, 0, 0, 1, 0, 0]
    );
    // 00 03 (one zero) is not an escape.
    assert_eq!(remove_emulation_prevention_bytes(&[0, 3, 0]), vec![0, 3, 0]);
}

// ---------------------------------------------------------------------------
// WrappedBitReader error mapping
// ---------------------------------------------------------------------------

#[derive(Debug, PartialEq)]
enum Blanket {
    NotEnough(usize),
}

impl BlanketBitReaderError for Blanket {
    fn not_enough_data(expected: usize) -> Self {
        Blanket::NotEnough(expected)
    }
}

#[derive(Debug, PartialEq)]
enum Mapped {
    Eof(u64),
    Invalid(String),
}

impl EngineMappedBitReaderError for Mapped {
    fn from_engine_error(e: BitvueError) -> Self {
        match e {
            BitvueError::UnexpectedEof(at) => Mapped::Eof(at),
            other => Mapped::Invalid(other.to_string()),
        }
    }
}

#[test]
fn wrapped_blanket_reports_the_requested_size_for_every_failure() {
    let data = [0b1000_0000];
    let mut r: WrappedBitReader<'_, Blanket> = WrappedBitReader::new(&data);
    assert!(r.read_bit_blanket().unwrap());
    assert_eq!(r.read_bits_blanket(7).unwrap(), 0);
    assert_eq!(r.position(), 8);
    assert_eq!(r.byte_position(), 1);
    assert_eq!(r.remaining_bits(), 0);
    assert_eq!(r.remaining_bytes(), 0);
    assert!(r.remaining_data().is_empty());
    assert!(!r.has_more());
    assert!(r.is_byte_aligned());
    assert_eq!(r.read_bit_blanket(), Err(Blanket::NotEnough(1)));
    assert_eq!(r.read_bits_blanket(5), Err(Blanket::NotEnough(5)));
    // A malformed request (n > 32) is folded into the same error.
    assert_eq!(r.read_bits_blanket(40), Err(Blanket::NotEnough(40)));
    assert_eq!(r.read_bits_u64_blanket(9), Err(Blanket::NotEnough(9)));
    assert_eq!(r.skip_bits_blanket(3), Err(Blanket::NotEnough(3)));
    assert_eq!(r.read_ue_blanket(), Err(Blanket::NotEnough(1)));
    assert_eq!(r.read_se_blanket(), Err(Blanket::NotEnough(1)));
    assert_eq!(r.read_leb128_blanket(), Err(Blanket::NotEnough(1)));
    assert_eq!(r.read_leb128_i64_blanket(), Err(Blanket::NotEnough(1)));
}

#[test]
fn wrapped_blanket_successful_reads() {
    // ue=2 (011), se(-1)=ue 2 (011), then 2 padding bits; LEB128 0x05, i64 0x01, 16 bits.
    let data = [0b0110_1100, 0x05, 0x01, 0xAB, 0xCD];
    let mut r: WrappedBitReader<'_, Blanket> = WrappedBitReader::new(&data);
    assert_eq!(r.read_ue_blanket().unwrap(), 2);
    assert_eq!(r.read_se_blanket().unwrap(), -1);
    r.byte_align();
    assert_eq!(r.read_leb128_blanket().unwrap(), 5);
    assert_eq!(r.read_leb128_i64_blanket().unwrap(), 1);
    assert_eq!(r.read_bits_u64_blanket(4).unwrap(), 0xA);
    r.skip_bits_blanket(4).unwrap();
    assert_eq!(r.inner().position(), 32);
    assert_eq!(r.inner_mut().read_byte().unwrap(), 0xCD);
}

#[test]
fn wrapped_mapped_keeps_eof_offset_and_stringifies_the_rest() {
    let data = [0x12, 0b0100_0000];
    let mut r: WrappedBitReader<'_, Mapped> = WrappedBitReader::new(&data);
    assert_eq!(r.peek_bits_mapped(8).unwrap(), 0x12);
    assert_eq!(r.read_byte_mapped().unwrap(), 0x12);
    assert_eq!(r.read_ue_mapped().unwrap(), 1);
    assert_eq!(r.position(), 11);
    assert!(matches!(r.peek_bits_mapped(0), Err(Mapped::Invalid(_))));
    assert!(matches!(r.read_bits_mapped(33), Err(Mapped::Invalid(_))));
    assert!(matches!(
        r.read_bits_u64_mapped(65),
        Err(Mapped::Invalid(_))
    ));
    assert_eq!(r.read_bits_mapped(6), Err(Mapped::Eof(11)));
    assert_eq!(r.read_bits_u64_mapped(6), Err(Mapped::Eof(11)));
    assert_eq!(r.skip_bits_mapped(6), Err(Mapped::Eof(11)));
    assert_eq!(r.peek_bits_mapped(6), Err(Mapped::Eof(11)));
    assert_eq!(r.read_bits_mapped(5).unwrap(), 0);
    assert_eq!(r.read_bit_mapped(), Err(Mapped::Eof(16)));
    assert_eq!(r.read_byte_mapped(), Err(Mapped::Eof(16)));
    assert_eq!(r.read_ue_mapped(), Err(Mapped::Eof(16)));
    assert_eq!(r.read_se_mapped(), Err(Mapped::Eof(16)));
}

#[test]
fn wrapped_mapped_successful_reads() {
    let data = [0b1010_0000, 0xFF, 0x00];
    let mut r: WrappedBitReader<'_, Mapped> = WrappedBitReader::new(&data);
    assert!(r.read_bit_mapped().unwrap());
    // se: ue 1 (010) -> +1
    assert_eq!(r.read_se_mapped().unwrap(), 1);
    r.skip_bits_mapped(4).unwrap();
    assert_eq!(r.read_bits_u64_mapped(16).unwrap(), 0xFF00);
}

// ---------------------------------------------------------------------------
// Truncation: every cut position of a valid encoding
// ---------------------------------------------------------------------------

#[test]
fn ue_sequence_cut_at_every_bit_decodes_a_prefix_or_eof() {
    let values = [0u32, 1, 7, 255, 65_535, 1 << 20, u32::MAX - 1];
    let mut bits = Vec::new();
    let mut ends = Vec::new();
    for &v in &values {
        push_ue(&mut bits, v);
        ends.push(bits.len());
    }
    for cut in 0..=bits.len() {
        // Pad with ones so the tail of the last byte cannot read as more zeros.
        let data = pack(&bits[..cut], true);
        let mut r = BitReader::new(&data);
        let whole = ends.iter().filter(|&&e| e <= cut).count();
        for &v in &values[..whole] {
            assert_eq!(r.read_ue().unwrap(), v, "cut {cut}");
        }
    }
}

#[test]
fn leb128_cut_at_every_byte_is_eof() {
    for v in [0u64, 127, 128, 16_383, 1 << 35, (1 << 56) - 1] {
        let enc = leb128(v);
        for cut in 0..enc.len() {
            let mut r = BitReader::new(&enc[..cut]);
            assert_eq!(eof_at(r.read_leb128()), cut as u64 * 8, "{v} cut {cut}");
            let mut r = BitReader::new(&enc[..cut]);
            assert!(r.read_leb128_i64().is_err());
        }
        let mut r = BitReader::new(&enc);
        assert_eq!(r.read_leb128().unwrap(), v);
    }
}

// ---------------------------------------------------------------------------
// Properties
// ---------------------------------------------------------------------------

proptest! {
    #![proptest_config(ProptestConfig {
        cases: 256,
        failure_persistence: None,
        ..ProptestConfig::default()
    })]

    /// read_bits / read_bits_u64 / read_bit agree with the bit-vector model, and a failed read
    /// never moves the position.
    #[test]
    fn prop_msb_reads_match_the_model(
        data in proptest::collection::vec(any::<u8>(), 0..24),
        ops in proptest::collection::vec((0u8..3, 0u8..70), 0..40),
    ) {
        let bits = msb_bits(&data);
        let mut r = BitReader::new(&data);
        let mut pos = 0usize;
        for (kind, n) in ops {
            let before = r.position();
            let limit = if kind == 1 { 64 } else { 32 };
            let width = if kind == 2 { 1 } else { n as usize };
            let res = match kind {
                0 => r.read_bits(n).map(u64::from),
                1 => r.read_bits_u64(n),
                _ => r.read_bit().map(u64::from),
            };
            if kind != 2 && width > limit {
                prop_assert!(is_parse(res));
                prop_assert_eq!(r.position(), before);
            } else if pos + width > bits.len() {
                prop_assert!(matches!(res, Err(BitvueError::UnexpectedEof(_))));
                prop_assert_eq!(r.position(), before);
            } else {
                let want = bits[pos..pos + width]
                    .iter()
                    .fold(0u64, |acc, &b| (acc << 1) | u64::from(b));
                prop_assert_eq!(res.unwrap(), want);
                pos += width;
                prop_assert_eq!(r.position(), pos as u64);
            }
            prop_assert_eq!(r.remaining_bits(), (bits.len() - pos) as u64);
        }
    }

    /// Same for the LSB-first reader.
    #[test]
    fn prop_lsb_reads_match_the_model(
        data in proptest::collection::vec(any::<u8>(), 0..16),
        widths in proptest::collection::vec(0u8..33, 0..30),
    ) {
        let bits = lsb_bits(&data);
        let mut r = LsbBitReader::new(&data);
        let mut pos = 0usize;
        for n in widths {
            let n = n as usize;
            match r.read_bits(n as u8) {
                Ok(v) => {
                    prop_assert!(pos + n <= bits.len());
                    let want = (0..n).fold(0u32, |acc, i| acc | (u32::from(bits[pos + i]) << i));
                    prop_assert_eq!(v, want);
                    pos += n;
                }
                Err(e) => {
                    prop_assert!(pos + n > bits.len());
                    prop_assert!(matches!(e, BitvueError::UnexpectedEof(at) if at == pos as u64));
                    prop_assert_eq!(r.position(), pos as u64);
                }
            }
        }
    }

    /// Metamorphic: skipping k bits then reading equals reading k bits then reading.
    #[test]
    fn prop_skip_then_read_equals_read_then_read(
        data in proptest::collection::vec(any::<u8>(), 1..16),
        k in 0u64..140,
        n in 1u8..33,
    ) {
        let mut a = BitReader::new(&data);
        let mut b = BitReader::new(&data);
        let skipped = a.skip_bits(k);
        let mut read_ok = true;
        let mut left = k;
        while left > 0 {
            let step = left.min(32) as u8;
            if b.read_bits(step).is_err() {
                read_ok = false;
                break;
            }
            left -= u64::from(step);
        }
        prop_assert_eq!(skipped.is_ok(), read_ok);
        if read_ok {
            prop_assert_eq!(a.position(), b.position());
            prop_assert_eq!(a.peek_bits(n).ok(), b.peek_bits(n).ok());
            prop_assert_eq!(a.read_bits(n).ok(), b.read_bits(n).ok());
        }
    }

    /// ue(v)/se(v) round trip through the reference encoder, with enough trailing bits to take
    /// the 32-bit fast path or few enough to take the bit-by-bit path.
    #[test]
    fn prop_exp_golomb_round_trip(
        values in proptest::collection::vec(any::<u32>(), 1..12),
        signed in proptest::collection::vec(any::<i32>(), 0..6),
        pad_bits in prop_oneof![Just(0usize), Just(40usize)],
    ) {
        let values: Vec<u32> = values.into_iter().map(|v| v.min(u32::MAX - 1)).collect();
        let signed: Vec<i32> = signed.into_iter().map(|v| v.max(-i32::MAX)).collect();
        let mut bits = Vec::new();
        for &v in &values {
            push_ue(&mut bits, v);
        }
        for &v in &signed {
            push_ue(&mut bits, se_to_ue(v));
        }
        bits.extend(std::iter::repeat_n(true, pad_bits));
        let data = pack(&bits, true);
        let mut r = BitReader::new(&data);
        for &v in &values {
            prop_assert_eq!(r.read_ue().unwrap(), v);
        }
        for &v in &signed {
            prop_assert_eq!(r.read_se().unwrap(), v);
        }
        // uvlc uses the same code for values that fit.
        let mut r = BitReader::new(&data);
        prop_assert_eq!(r.read_uvlc().unwrap(), values[0]);
    }

    /// LEB128 round trip for every value up to 63 bits (9 bytes).
    #[test]
    fn prop_leb128_round_trip(v in 0u64..(1u64 << 63), tail in any::<u8>()) {
        let mut enc = leb128(v);
        let len = enc.len();
        enc.push(tail);
        let mut r = BitReader::new(&enc);
        prop_assert_eq!(r.read_leb128().unwrap(), v);
        prop_assert_eq!(r.position(), len as u64 * 8);
        if v < 1 << 62 && (v >> (7 * (len as u32 - 1))) & 0x40 == 0 {
            // No sign bit in the last byte: the signed reader agrees.
            let mut r = BitReader::new(&enc);
            prop_assert_eq!(r.read_leb128_i64().unwrap(), v as i64);
        }
    }

    /// Signed LEB128 round trip against the reference encoder for every value whose encoding
    /// fits in 9 bytes (63 payload bits).
    #[test]
    fn prop_leb128_i64_round_trip(v in -(1i64 << 62)..(1i64 << 62), tail in any::<u8>()) {
        let mut enc = sleb128(v);
        let len = enc.len();
        prop_assert!(len <= 9);
        enc.push(tail);
        let mut r = BitReader::new(&enc);
        prop_assert_eq!(r.read_leb128_i64().unwrap(), v);
        prop_assert_eq!(r.position(), len as u64 * 8);
    }

    /// Arbitrary bytes never panic any reader and an error never moves past the data.
    #[test]
    fn prop_arbitrary_bytes_never_panic(data in proptest::collection::vec(any::<u8>(), 0..20)) {
        let total = data.len() as u64 * 8;
        let mut r = BitReader::new(&data);
        let _ = r.read_ue();
        prop_assert!(r.position() <= total);
        let mut r = BitReader::new(&data);
        let _ = r.read_se();
        prop_assert!(r.position() <= total);
        let mut r = BitReader::new(&data);
        let _ = r.read_uvlc();
        prop_assert!(r.position() <= total);
        let mut r = BitReader::new(&data);
        if r.read_leb128().is_err() {
            prop_assert!(r.position() <= total.min(72));
        }
        let mut r = BitReader::new(&data);
        let _ = r.read_leb128_i64();
        prop_assert!(r.position() <= total);
    }

    /// Inserting emulation-prevention bytes and removing them gives back the original.
    #[test]
    fn prop_emulation_prevention_round_trip(raw in proptest::collection::vec(0u8..5, 0..64)) {
        // Escape like an encoder: after two zeros, a byte <= 3 gets a 0x03 in front.
        let mut escaped = Vec::new();
        let mut zeros = 0;
        for &b in &raw {
            if zeros >= 2 && b <= 3 {
                escaped.push(3);
                zeros = 0;
            }
            escaped.push(b);
            zeros = if b == 0 { zeros + 1 } else { 0 };
        }
        prop_assert_eq!(remove_emulation_prevention_bytes(&escaped), raw);
    }
}

// ---------------------------------------------------------------------------
// Differential: every reader operation against a naive reader (#775)
// ---------------------------------------------------------------------------

/// The obvious reader: a bit vector and an index. Everything is computed from those two, so it
/// shares no arithmetic with `BitReader` (byte/bit offsets, masks, shifts).
struct NaiveReader {
    bits: Vec<bool>,
    len_bytes: usize,
    pos: usize,
}

impl NaiveReader {
    fn take(&mut self, n: usize) -> Option<u64> {
        let v = self.peek(n)?;
        self.pos += n;
        Some(v)
    }
    fn peek(&self, n: usize) -> Option<u64> {
        let bits = self.bits.get(self.pos..self.pos + n)?;
        Some(bits.iter().fold(0u64, |acc, &b| (acc << 1) | u64::from(b)))
    }
    fn remaining_bytes(&self) -> usize {
        self.len_bytes - (self.pos / 8).min(self.len_bytes)
    }
}

#[derive(Debug, Clone)]
enum Op {
    Bit,
    Bits(u8),
    Bits64(u8),
    Byte,
    Bytes(usize),
    Peek(u8),
    Skip(u64),
    Align,
}

fn op() -> impl Strategy<Value = Op> {
    prop_oneof![
        Just(Op::Bit),
        (0u8..36).prop_map(Op::Bits),
        (0u8..68).prop_map(Op::Bits64),
        Just(Op::Byte),
        (0usize..4).prop_map(Op::Bytes),
        (0u8..36).prop_map(Op::Peek),
        (0u64..40).prop_map(Op::Skip),
        Just(Op::Align),
    ]
}

/// Remaining-data accessors, checked after every step.
fn check_state(r: &BitReader<'_>, m: &NaiveReader, data: &[u8]) -> Result<(), TestCaseError> {
    prop_assert_eq!(r.position(), m.pos as u64);
    prop_assert_eq!(r.byte_position(), m.pos / 8);
    prop_assert_eq!(r.remaining_bits(), (m.bits.len() - m.pos) as u64);
    prop_assert_eq!(r.remaining_bytes(), m.remaining_bytes());
    prop_assert_eq!(r.remaining_data(), &data[(m.pos / 8).min(data.len())..]);
    prop_assert_eq!(r.has_more(), m.pos < m.bits.len());
    prop_assert_eq!(r.is_byte_aligned(), m.pos.is_multiple_of(8));
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig {
        cases: 512,
        failure_persistence: None,
        ..ProptestConfig::default()
    })]

    /// Any sequence of MSB reader operations gives the naive reader's values, errors where the
    /// naive reader runs out (or the width is out of range), and never moves on an error.
    #[test]
    fn prop_msb_every_operation_matches_the_naive_reader(
        data in proptest::collection::vec(any::<u8>(), 0..12),
        ops in proptest::collection::vec(op(), 0..40),
    ) {
        let mut r = BitReader::new(&data);
        let mut m = NaiveReader { bits: msb_bits(&data), len_bytes: data.len(), pos: 0 };
        check_state(&r, &m, &data)?;
        for op in ops {
            let before = m.pos;
            match op {
                Op::Bit => prop_assert_eq!(r.read_bit().ok(), m.take(1).map(|v| v == 1)),
                Op::Bits(n) => {
                    let got = r.read_bits(n);
                    if n > 32 {
                        prop_assert!(is_parse(got));
                    } else {
                        prop_assert_eq!(got.ok().map(u64::from), m.take(n as usize));
                    }
                }
                Op::Bits64(n) => {
                    let got = r.read_bits_u64(n);
                    if n > 64 {
                        prop_assert!(is_parse(got));
                    } else {
                        prop_assert_eq!(got.ok(), m.take(n as usize));
                    }
                }
                Op::Byte => prop_assert_eq!(r.read_byte().ok().map(u64::from), m.take(8)),
                Op::Bytes(n) => {
                    let mut buf = vec![0u8; n];
                    let got = r.read_bytes(&mut buf);
                    let want: Option<Vec<u8>> = (0..n).map(|_| m.take(8).map(|v| v as u8)).collect();
                    match want {
                        Some(w) => {
                            prop_assert!(got.is_ok());
                            prop_assert_eq!(buf, w);
                        }
                        // read_bytes is not atomic: the whole bytes before the short one stay read.
                        None => {
                            prop_assert!(got.is_err());
                            m.pos = before + (m.bits.len() - before) / 8 * 8;
                        }
                    }
                }
                Op::Peek(n) => {
                    let got = r.peek_bits(n);
                    if n == 0 || n > 32 {
                        prop_assert!(is_parse(got));
                    } else {
                        prop_assert_eq!(got.ok().map(u64::from), m.peek(n as usize));
                    }
                }
                Op::Skip(n) => {
                    let fits = m.pos + n as usize <= m.bits.len();
                    prop_assert_eq!(r.skip_bits(n).is_ok(), fits);
                    if fits {
                        m.pos += n as usize;
                    }
                }
                Op::Align => {
                    r.byte_align();
                    m.pos = m.pos.div_ceil(8) * 8;
                }
            }
            check_state(&r, &m, &data)?;
        }
    }

    /// The LSB reader against a naive LSB-first bit vector: read_bit, skip, align and the
    /// remaining-data accessors.
    #[test]
    fn prop_lsb_every_operation_matches_the_naive_reader(
        data in proptest::collection::vec(any::<u8>(), 0..10),
        ops in proptest::collection::vec((0u8..4, 0u64..36), 0..40),
    ) {
        let bits = lsb_bits(&data);
        let mut r = LsbBitReader::new(&data);
        let mut pos = 0usize;
        for (kind, n) in ops {
            match kind {
                0 => prop_assert_eq!(r.read_bit().ok(), bits.get(pos).copied().inspect(|_| pos += 1)),
                1 => {
                    let fits = pos + n as usize <= bits.len();
                    prop_assert_eq!(r.skip_bits(n).is_ok(), fits);
                    if fits {
                        pos += n as usize;
                    }
                }
                2 => {
                    r.byte_align();
                    pos = pos.div_ceil(8) * 8;
                }
                _ => {
                    let n = (n % 33) as usize;
                    let want = bits
                        .get(pos..pos + n)
                        .map(|b| b.iter().rev().fold(0u32, |acc, &x| (acc << 1) | u32::from(x)));
                    prop_assert_eq!(r.read_bits(n as u8).ok(), want);
                    if want.is_some() {
                        pos += n;
                    }
                }
            }
            prop_assert_eq!(r.position(), pos as u64);
            prop_assert_eq!(r.remaining_bits(), (bits.len() - pos) as u64);
            prop_assert_eq!(r.has_more(), pos < bits.len());
            prop_assert_eq!(r.is_byte_aligned(), pos.is_multiple_of(8));
        }
    }

    /// `WrappedBitReader` forwards every accessor to its inner reader unchanged.
    #[test]
    fn prop_wrapped_accessors_forward_to_the_inner_reader(
        data in proptest::collection::vec(any::<u8>(), 0..8),
        steps in proptest::collection::vec(0u8..12, 0..10),
    ) {
        let mut w: WrappedBitReader<'_, Mapped> = WrappedBitReader::new(&data);
        let mut plain = BitReader::new(&data);
        for n in steps {
            if n == 11 {
                w.byte_align();
                plain.byte_align();
            } else {
                prop_assert_eq!(w.read_bits_mapped(n).ok(), plain.read_bits(n).ok());
            }
            prop_assert_eq!(w.position(), plain.position());
            prop_assert_eq!(w.byte_position(), plain.byte_position());
            prop_assert_eq!(w.remaining_bits(), plain.remaining_bits());
            prop_assert_eq!(w.remaining_bytes(), plain.remaining_bytes());
            prop_assert_eq!(w.remaining_data(), plain.remaining_data());
            prop_assert_eq!(w.has_more(), plain.has_more());
            prop_assert_eq!(w.is_byte_aligned(), plain.is_byte_aligned());
            prop_assert_eq!(w.inner().position(), plain.position());
        }
    }
}

// ---------------------------------------------------------------------------
// Exp-Golomb / LEB128 limits (#775)
// ---------------------------------------------------------------------------

#[test]
fn ue_truncated_suffix_on_the_fast_path_has_consumed_the_prefix() {
    // 31 zeros and the stop bit fit in the 32 bits the fast path peeks at, but the 31 suffix
    // bits are not there. The prefix is skipped before the suffix read fails, so the reader
    // stops after the stop bit: read_ue is not atomic on EOF (unlike read_bits). Current
    // behaviour, kept; callers stop parsing on the error.
    let data = [0x00, 0x00, 0x00, 0x01, 0xFF];
    let mut r = BitReader::new(&data);
    assert_eq!(eof_at(r.read_ue()), 32);
    assert_eq!(r.position(), 32);
}

#[test]
fn ue_fast_and_slow_paths_agree_at_the_32_bit_boundary() {
    // The same code in a 3-byte input (24 bits: the bit-by-bit path) and in a 4-byte input
    // (32 bits: the leading_zeros() path). Codes up to 23 bits fit both.
    for v in [0u32, 1, 2, 3, 6, 14, 254, 4_094] {
        let mut bits = Vec::new();
        push_ue(&mut bits, v);
        assert!(bits.len() <= 24);
        for bytes in [3usize, 4] {
            let mut padded = bits.clone();
            padded.resize(bytes * 8, true);
            let data = pack(&padded, true);
            let mut r = BitReader::new(&data);
            assert_eq!(r.read_ue().unwrap(), v, "ue({v}) in {bytes} bytes");
            assert_eq!(r.position(), bits.len() as u64);
        }
    }
}

#[test]
fn ue_and_uvlc_leading_zero_counts_31_and_32() {
    // 31 zeros: accepted on both readers (largest suffix), 32 zeros: rejected by both.
    let mut bits = vec![false; 31];
    bits.push(true);
    bits.extend(std::iter::repeat_n(true, 31));
    let data = pack(&bits, false);
    assert_eq!(BitReader::new(&data).read_ue().unwrap(), u32::MAX - 1);
    assert_eq!(BitReader::new(&data).read_uvlc().unwrap(), u32::MAX - 1);

    let mut bits = vec![false; 32];
    bits.push(true);
    bits.extend(std::iter::repeat_n(true, 32));
    let data = pack(&bits, false);
    assert!(is_parse(BitReader::new(&data).read_ue()));
    let mut r = BitReader::new(&data);
    match r.read_uvlc() {
        Err(BitvueError::Parse { offset, message }) => {
            assert_eq!(offset, 32);
            assert_eq!(message, "UVLC exceeded maximum zeros (31)");
        }
        other => panic!("expected Parse, got {other:?}"),
    }
}

#[test]
fn ue_exactly_32_zero_bits_take_the_fast_path() {
    // Exactly 32 bits left is enough for the leading_zeros() path: 32 zeros are rejected there,
    // with its message and nothing consumed (the bit-by-bit path would have read all 32).
    let data = [0u8; 4];
    let mut r = BitReader::new(&data);
    match r.read_ue() {
        Err(BitvueError::Parse { offset, message }) => {
            assert_eq!(offset, 0);
            assert_eq!(message, "Exp-Golomb leading zeros exceeded maximum (31)");
        }
        other => panic!("expected Parse, got {other:?}"),
    }
    assert_eq!(r.position(), 0);
}

#[test]
fn ue_rejection_message_and_offset() {
    let data = [0u8; 8];
    match BitReader::new(&data).read_ue() {
        Err(BitvueError::Parse { offset, message }) => {
            assert_eq!(offset, 0);
            assert_eq!(message, "Exp-Golomb leading zeros exceeded maximum (31)");
        }
        other => panic!("expected Parse, got {other:?}"),
    }
}

#[test]
fn leb128_nine_bytes_is_the_effective_limit_not_ten() {
    // The decoder declares a 10-byte limit, but its 56-bit shift check fires first: a ninth
    // continuation byte is rejected (offset 72), so the 10-byte check can never trigger. The
    // longest accepted encoding is 9 bytes carrying 63 bits, one byte more than AV1's leb128()
    // (8 bytes, av1-codec `leb128::MAX_LEB128_BYTES`). Current behaviour, pinned until #1044 decides.
    for read in [
        |r: &mut BitReader<'_>| r.read_leb128().map(|_| ()),
        |r: &mut BitReader<'_>| r.read_leb128_i64().map(|_| ()),
    ] {
        let mut nine = vec![0x80u8; 8];
        nine.push(0x01);
        let mut r = BitReader::new(&nine);
        read(&mut r).unwrap();
        assert_eq!(r.position(), 72);

        let data = [0x80u8; 16];
        let mut r = BitReader::new(&data);
        match read(&mut r) {
            Err(BitvueError::Parse { offset, message }) => {
                assert_eq!(offset, 72);
                assert_eq!(message, "LEB128 exceeded 56 bits");
            }
            other => panic!("expected Parse, got {other:?}"),
        }
    }
    let mut nine = vec![0x80u8; 8];
    nine.push(0x01);
    assert_eq!(BitReader::new(&nine).read_leb128().unwrap(), 1 << 56);
    assert_eq!(BitReader::new(&nine).read_leb128_i64().unwrap(), 1 << 56);
}

#[test]
fn leb128_i64_sign_bit_in_the_ninth_byte() {
    // Ninth byte 0x40: bit 62 is the sign bit, extended into bit 63: -2^63 + 2^62 = -2^62.
    let mut data = vec![0x80u8; 8];
    data.push(0x40);
    assert_eq!(BitReader::new(&data).read_leb128_i64().unwrap(), -(1 << 62));
    // Unsigned reader: the same bytes are 2^62.
    assert_eq!(BitReader::new(&data).read_leb128().unwrap(), 1 << 62);
}

#[test]
fn leb128_reads_from_an_unaligned_position() {
    // LEB128 bytes are read with read_bits(8), so they need not start on a byte boundary.
    // 1 junk bit, then 0x81 0x01 (= 129) shifted right by one bit.
    let data = [0b1100_0000, 0b1000_0000, 0b1000_0000];
    let mut r = BitReader::new(&data);
    r.read_bit().unwrap();
    assert_eq!(r.read_leb128().unwrap(), 129);
    assert_eq!(r.position(), 17);
}
