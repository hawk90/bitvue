use super::*;

/// A fair coin costs one bit per read, and a one-symbol alphabet costs nothing.
#[test]
fn bit_position_charges_one_bit_per_fair_bool() {
    let data: Vec<u8> = (0..64u32).map(|i| (i * 37 + 11) as u8).collect();
    let mut d = ArithmeticDecoder::new(&data).unwrap();
    let start = d.bit_position();
    for _ in 0..200 {
        d.read_bool(16384).unwrap();
    }
    let spent = d.bit_position() - start;
    assert!(
        (spent - 200.0).abs() < 2.0,
        "200 fair bools cost {spent} bits"
    );

    let before = d.bit_position();
    d.read_symbol(&[0, 0]).unwrap();
    assert_eq!(d.bit_position(), before, "a one-symbol alphabet is free");
}

/// An unlikely symbol costs more than a likely one: the cost follows `-log2(p)`.
#[test]
fn bit_position_charges_rare_symbols_more() {
    let data: Vec<u8> = (0..64u32).map(|i| (i * 37 + 11) as u8).collect();
    // P(symbol 0) = 1/16 with the descending CDF convention: cdf[0] = 32768 * (1 - 1/16).
    let cdf = [30720u16, 0, 0];
    let mut d = ArithmeticDecoder::new(&data).unwrap();
    let (mut rare, mut common) = (Vec::new(), Vec::new());
    for _ in 0..300 {
        let before = d.bit_position();
        let sym = d.read_symbol(&cdf).unwrap();
        let cost = d.bit_position() - before;
        if sym == 0 {
            rare.push(cost)
        } else {
            common.push(cost)
        }
    }
    let mean = |v: &Vec<f64>| v.iter().sum::<f64>() / v.len() as f64;
    assert!(!rare.is_empty() && !common.is_empty());
    assert!(
        mean(&rare) > 3.0 * mean(&common),
        "{} vs {}",
        mean(&rare),
        mean(&common)
    );
    assert!(rare.iter().chain(&common).all(|&c| c >= 0.0));
}

#[test]
fn test_decoder_creation() {
    let data = vec![0x80, 0x00, 0x12, 0x34];
    let decoder = ArithmeticDecoder::new(&data);
    assert!(decoder.is_ok());

    let decoder = decoder.unwrap();
    eprintln!(
        "value = 0x{:08X}, range = 0x{:04X}, cnt = {}",
        decoder.value, decoder.range, decoder.cnt
    );
    assert_eq!(decoder.range, INITIAL_RANGE);
    // After refill with EC_WIN_SIZE=64, cnt starts at -15 so c=55. Each byte is XORed with
    // 0xFF before shifting in (per rav1d's ctx_refill -- see refill()'s doc):
    // (0x80^0xFF)<<55 = 0x7F<<55, (0x00^0xFF)<<47 = 0xFF<<47, (0x12^0xFF)<<39 = 0xED<<39,
    // (0x34^0xFF)<<31 = 0xCB<<31, then exhausted-buffer fill of the low (c=23)+8=31 bits.
    // Exact value cross-checked with a standalone Python trace of the same algorithm.
    // cnt = 64 - 23 - 24 = 17
    assert_eq!(decoder.value, 0x3FFF_F6E5_FFFF_FFFF_usize);
    assert_eq!(decoder.cnt, 17);
}

#[test]
fn test_decoder_needs_at_least_one_byte() {
    assert!(ArithmeticDecoder::new(&[]).is_err());
}

/// A one-byte tile (a tile of skip blocks) is legal (spec 8.2.2 reads `min(8 * sz, 15)`
/// bits): the decoder starts on it and reads symbols from the byte and the ones after it.
#[test]
fn test_one_byte_tile_decodes() {
    let data = [0x80u8];
    let mut decoder = ArithmeticDecoder::new(&data).unwrap();
    let mut cdf = vec![16384u16, 0, 0];
    for _ in 0..8 {
        decoder.read_symbol_adaptive(&mut cdf).unwrap();
    }
}

#[test]
fn test_read_symbol_uniform() {
    // Uniform distribution: 4 symbols, each 25% probability, in the real spec/rav1d
    // descending convention (see `update_cdf`'s doc) -- equivalent to the old ascending
    // [0, 8192, 16384, 24576, 32768] via `d[i] = 32768 - ascending[i+1]`:
    //   d[0] = 32768-8192=24576, d[1]=32768-16384=16384, d[2]=32768-24576=8192, d[3]=0 (last
    //   real entry), d[4]=0 (adaptation count).
    let cdf = vec![24576u16, 16384, 8192, 0, 0];

    // After refill with EC_WIN_SIZE=64, each byte is XORed with 0xFF before shifting in (see
    // refill()'s doc) -- for this data the top 16 bits of value come out as c = 16383 (cross-
    // checked with a standalone Python trace of the same refill algorithm).
    let data = vec![0x80, 0x00, 0x00, 0x00];
    let mut decoder = ArithmeticDecoder::new(&data).unwrap();

    // Hand-worked trace (r = range>>8 = 32768>>8 = 128, c = 16383, EC_PROB_SHIFT=6,
    // EC_MIN_PROB=4):
    //   val=0: v = 128*(24576>>6)>>1 + 4*4 = 128*384>>1 + 16 = 24576+16 = 24592; c<v, continue
    //   val=1: v = 128*(16384>>6)>>1 + 4*3 = 128*256>>1 + 12 = 16384+12 = 16396; c<v, continue
    //   val=2: v = 128*(8192>>6)>>1  + 4*2 = 128*128>>1  + 8  = 8192+8   = 8200;  c>=v, accept
    let symbol = decoder.read_symbol(&cdf);
    assert!(symbol.is_ok());
    assert_eq!(symbol.unwrap(), 2);
}

/// Pseudo-random bytes whose first bit is 0, like every encoder's output.
fn noise(seed: u32, len: usize) -> Vec<u8> {
    let mut v: Vec<u8> = (0..len as u32)
        .map(|i| {
            (i.wrapping_mul(2_654_435_761) ^ seed.wrapping_mul(40_503)).rotate_left(i % 29) as u8
        })
        .collect();
    v[0] &= 0x7f;
    v
}

/// `read_bool(prob)` is the binary `read_symbol` over `[32768 - prob, 0, 0]`, returning
/// whether symbol 1 came up: the same value and the same decoder state afterwards.
#[test]
fn read_bool_is_a_binary_symbol_read_over_the_inverted_probability() {
    for seed in 0..50 {
        let data = noise(seed, 64);
        let mut a = ArithmeticDecoder::new(&data).unwrap();
        let mut b = ArithmeticDecoder::new(&data).unwrap();
        for (i, prob) in [1u16, 100, 4096, 16384, 30000, 32767]
            .iter()
            .cycle()
            .take(120)
            .enumerate()
        {
            let got = a.read_bool(*prob).unwrap();
            let want = b.read_symbol(&[32768 - prob, 0, 0]).unwrap() == 1;
            assert_eq!(got, want, "seed {seed} read {i} prob {prob}");
            assert_eq!((a.range, a.value, a.cnt), (b.range, b.value, b.cnt));
        }
    }
}

/// `prob` is the probability of `false`: a bool read with `prob` comes up `true` about
/// `1 - prob / 32768` of the time.
#[test]
fn read_bool_prob_is_the_probability_of_false() {
    for (prob, want_true) in [(4096u16, 0.875), (16384, 0.5), (28672, 0.125)] {
        let (mut trues, mut total) = (0u32, 0u32);
        for seed in 0..40 {
            let data = noise(seed, 256);
            let mut d = ArithmeticDecoder::new(&data).unwrap();
            for _ in 0..1000 {
                trues += u32::from(d.read_bool(prob).unwrap());
                total += 1;
            }
        }
        let got = f64::from(trues) / f64::from(total);
        assert!((got - want_true).abs() < 0.03, "prob {prob}: true {got}");
    }
}

/// A well-formed CDF (descending, last real entry 0) never errors, whatever the data, and
/// every symbol of it can come up -- the last one included.
#[test]
fn a_well_formed_cdf_never_errors_and_reaches_every_symbol() {
    let cdf = [24576u16, 16384, 8192, 0, 0];
    let mut seen = [false; 4];
    for seed in 0..40 {
        let data = noise(seed, 32);
        let mut d = ArithmeticDecoder::new(&data).unwrap();
        for _ in 0..100 {
            seen[usize::from(d.read_symbol(&cdf).unwrap())] = true;
        }
    }
    assert_eq!(seen, [true; 4]);
}

/// A CDF slice without symbols (one entry or none) is left alone rather than indexed.
#[test]
fn update_cdf_leaves_a_cdf_without_symbols_alone() {
    let mut one = [7u16];
    update_cdf(&mut one, 0);
    assert_eq!(one, [7]);
    let mut none: [u16; 0] = [];
    update_cdf(&mut none, 0);
}

#[test]
fn test_read_symbol_errors_instead_of_panicking_on_alphabet_overrun() {
    // A malformed CDF -- its last real entry is non-zero, so the decode loop has no
    // guaranteed terminating symbol. Every byte XORs to 0x00 during refill (0xFF ^ 0xFF), so
    // the decoder's top 16 bits (c) are 0, smaller than the non-zero floor at every step and
    // forcing the loop past the end. Verifies read_symbol returns a real error instead of
    // panicking/indexing out of bounds. (A *well-formed* CDF with c == 0 is not an error: it
    // selects the last symbol; see `decoder_reads_back_what_a_libaom_style_encoder_wrote`.)
    let cdf = vec![24576u16, 16384, 8192, 5000, 0];
    let data = vec![0xFF; 8];
    let mut decoder = ArithmeticDecoder::new(&data).unwrap();

    let result = decoder.read_symbol(&cdf);
    assert!(
        result.is_err(),
        "Should error rather than panic when the decode loop would overrun the alphabet"
    );
    match result {
        Err(BitvueError::InvalidData(message)) => {
            assert!(
                message.contains("overran"),
                "Error should describe the overrun: {message}"
            );
        }
        _ => panic!("Expected InvalidData error"),
    }
}

#[test]
fn test_cdf_validation_too_short() {
    // CDF with only 1 entry (minimum is 2)
    let cdf = vec![0u16];
    let data = vec![0x80, 0x00, 0x00, 0x00];
    let mut decoder = ArithmeticDecoder::new(&data).unwrap();

    let result = decoder.read_symbol(&cdf);
    assert!(result.is_err(), "Should reject CDF that's too short");
}

#[test]
fn test_allow_update_cdf_field_accessible() {
    // Verify that allow_update_cdf is a public field, not dead code
    let data = vec![0x80, 0x00, 0x00, 0x00];
    let mut decoder = ArithmeticDecoder::new(&data).unwrap();

    // Default should be true (adaptive CDFs enabled)
    assert!(decoder.allow_update_cdf);

    // Can be disabled via set_allow_update_cdf
    decoder.set_allow_update_cdf(false);
    assert!(!decoder.allow_update_cdf);

    // Can be re-enabled
    decoder.set_allow_update_cdf(true);
    assert!(decoder.allow_update_cdf);
}

#[test]
fn test_update_cdf_shifts_probability() {
    // Descending-convention uniform 2-symbol CDF: [16384, 0, 0] (see `update_cdf`'s doc).
    // Decoding symbol 0 should DECREASE cdf[0] -- a smaller descending threshold means a
    // wider interval (higher probability) for symbol 0 on the next decode.
    //
    // Hand-worked: n_symbols=2, count=cdf[2]=0, rate=4+(0>>4)+(2>2?1:0)=4.
    // val=0 -> entries[..0] empty (nothing pushed up); entries[0..2] pushed down:
    //   cdf[0] -= cdf[0]>>4 = 16384 - 1024 = 15360
    //   cdf[1] -= cdf[1]>>4 = 0 - 0 = 0
    // cdf[2] (count) = 0 + 1 = 1
    let mut cdf = vec![16384u16, 0u16, 0u16];

    update_cdf(&mut cdf, 0);

    assert_eq!(cdf, vec![15360, 0, 1]);
}

#[test]
fn test_update_cdf_shifts_probability_other_symbol() {
    // Same starting CDF, but decoding symbol 1 this time: entries[..1] = [cdf[0]] pushed UP
    // toward 32768 instead (symbol 0 becomes *less* likely, symbol 1 more likely).
    //   cdf[0] += (32768-16384)>>4 = 16384 + 1024 = 17408
    //   cdf[1] -= cdf[1]>>4 = 0 - 0 = 0   (still in entries[val..n_symbols] = entries[1..2])
    let mut cdf = vec![16384u16, 0u16, 0u16];

    update_cdf(&mut cdf, 1);

    assert_eq!(cdf, vec![17408, 0, 1]);
}

#[test]
fn test_update_cdf_no_op_when_disabled() {
    // When allow_update_cdf is false, read_symbol_adaptive should not modify the CDF
    let data = vec![0x80, 0x00, 0x00, 0x00];
    let mut decoder = ArithmeticDecoder::new(&data).unwrap();
    decoder.set_allow_update_cdf(false);

    let mut cdf = vec![16384u16, 0u16, 0u16];
    let original = cdf.clone();

    let result = decoder.read_symbol_adaptive(&mut cdf);
    assert!(result.is_ok());

    // CDF should be unchanged since allow_update_cdf is false
    assert_eq!(
        cdf, original,
        "CDF should not be modified when allow_update_cdf is false"
    );
}

#[test]
fn test_update_cdf_applied_when_enabled() {
    // When allow_update_cdf is true, read_symbol_adaptive should modify the CDF
    let data = vec![0x80, 0x00, 0x00, 0x00];
    let mut decoder = ArithmeticDecoder::new(&data).unwrap();
    // allow_update_cdf defaults to true

    let mut cdf = vec![16384u16, 0u16, 0u16];
    let original = cdf.clone();

    let result = decoder.read_symbol_adaptive(&mut cdf);
    assert!(result.is_ok());

    // CDF should have changed since allow_update_cdf is true
    assert_ne!(
        cdf, original,
        "CDF should be modified when allow_update_cdf is true"
    );
    // The count slot must have incremented, and the last real entry stays 0.
    assert_eq!(cdf[1], 0, "last real entry must stay 0");
    assert_eq!(cdf[2], 1, "adaptation count should increment from 0 to 1");
}
