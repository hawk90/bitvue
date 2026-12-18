//! `parse_sps` / `parse_pps` end exactly at the rbsp_stop_one_bit (rbsp_trailing_bits(),
//! 7.3.2.11), and `more_rbsp_data()` is the 7.2 definition (#1129).
//!
//! A parser that skips or over-reads one element ends somewhere else than the stop bit; the end
//! check turns that into an error naming the structure and both bit positions instead of
//! misaligned values. Corpus: every SPS and PPS of every H.264 Annex B clip in `test_data/`
//! (the clips the FFmpeg trace oracle covers and `sample_h264.264`) parses, and moving its stop
//! bit one bit later is reported at exactly the parsed end. Synthetic: one bit too few / too
//! many, PPS with and without the transform_8x8_mode_flag part, trailing cabac_zero_words and
//! zero bytes, all-zero RBSPs. The H.264 parameter sets in containers (MP4 avcC, Matroska
//! CodecPrivate, MPEG-TS) are in `bitvue-formats`' `parameter_set_rbsp_end_test.rs`.

bitvue_test_alloc::install!();

mod common;

use bitvue_avc::sps::VuiParameters;
use bitvue_avc::{
    parse_nal_units, parse_pps, parse_sps, AvcError, BitReader, ChromaFormat, NalUnitType, Pps, Sps,
};
use common::{write_pps, write_sps, W};

fn test_data() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test_data")
}

/// Every H.264 Annex B clip of `test_data/` (`.h264`, `.264`), by name.
fn annex_b_clips() -> Vec<(String, Vec<u8>)> {
    let mut clips: Vec<(String, Vec<u8>)> = std::fs::read_dir(test_data())
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "h264" || e == "264"))
        .map(|p| {
            (
                p.file_name().unwrap().to_string_lossy().into_owned(),
                std::fs::read(&p).unwrap(),
            )
        })
        .collect();
    clips.sort();
    clips
}

/// Bit position of the last 1 bit (the rbsp_stop_one_bit).
fn stop_bit(rbsp: &[u8]) -> u64 {
    bitvue_engine::rbsp_stop_bit_position(rbsp).expect("a stop bit")
}

/// `rbsp` with `extra` zero bits inserted before its rbsp_stop_one_bit, realigned.
fn delay_stop_bit(rbsp: &[u8], extra: u64) -> Vec<u8> {
    let stop = stop_bit(rbsp);
    let mut bits: Vec<bool> = (0..stop)
        .map(|i| (rbsp[(i / 8) as usize] >> (7 - i % 8)) & 1 == 1)
        .collect();
    bits.extend(std::iter::repeat_n(false, extra as usize));
    bits.push(true);
    while !bits.len().is_multiple_of(8) {
        bits.push(false);
    }
    bits.chunks(8)
        .map(|c| c.iter().fold(0u8, |a, &b| (a << 1) | u8::from(b)))
        .collect()
}

/// `rbsp` with its rbsp_stop_one_bit cleared: the last data bit equal to 1 becomes the stop bit.
fn drop_stop_bit(rbsp: &[u8]) -> Vec<u8> {
    let stop = stop_bit(rbsp);
    let mut v = rbsp.to_vec();
    v[(stop / 8) as usize] &= !(0x80 >> (stop % 8));
    v
}

fn misaligned(what: &str, end: u64, stop: u64) -> String {
    format!("{what}: syntax ends at bit {end} but rbsp_stop_one_bit is at bit {stop}")
}

/// The parameter sets of the corpus as (clip, NAL index, type, RBSP).
fn corpus_parameter_sets() -> Vec<(String, usize, NalUnitType, Vec<u8>)> {
    let mut out = Vec::new();
    for (name, data) in annex_b_clips() {
        for (i, nal) in parse_nal_units(&data).unwrap().into_iter().enumerate() {
            let t = nal.header.nal_unit_type;
            if matches!(t, NalUnitType::Sps | NalUnitType::Pps) {
                out.push((name.clone(), i, t, nal.payload));
            }
        }
    }
    out
}

#[test]
fn every_corpus_parameter_set_ends_at_its_stop_bit() {
    let sets = corpus_parameter_sets();
    let clips = annex_b_clips().len();
    let sps = sets.iter().filter(|s| s.2 == NalUnitType::Sps).count();
    let pps = sets.len() - sps;
    // 9 clips of the FFmpeg trace oracle + sample_h264.264; two of them carry 2 SPS + 2 PPS.
    assert!(clips >= 10, "{clips} clips");
    assert!(sps >= 12 && pps >= 12, "{sps} SPS, {pps} PPS");

    for (name, i, t, rbsp) in &sets {
        let ctx = format!("{name} NAL {i}");
        let stop = stop_bit(rbsp);
        let late = delay_stop_bit(rbsp, 1);
        if *t == NalUnitType::Sps {
            parse_sps(rbsp).unwrap_or_else(|e| panic!("{ctx}: {e}"));
            // The parse ended at `stop`: one more zero bit before the stop bit is reported there.
            match parse_sps(&late) {
                Err(AvcError::InvalidSps(m)) => assert_eq!(m, misaligned("SPS", stop, stop + 1)),
                r => panic!("{ctx}: {r:?}"),
            }
        } else {
            let pps = parse_pps(rbsp).unwrap_or_else(|e| panic!("{ctx}: {e}"));
            let has_tail = pps.transform_8x8_mode_flag
                || pps.pic_scaling_matrix_present_flag
                || pps.second_chroma_qp_index_offset != pps.chroma_qp_index_offset;
            match parse_pps(&late) {
                Err(AvcError::InvalidPps(m)) if has_tail => {
                    assert_eq!(m, misaligned("PPS", stop, stop + 1), "{ctx}")
                }
                // Without the tail, the new zero bit makes more_rbsp_data() true and the tail is
                // read from the stop bit and zero bits: an error either way.
                r => assert!(r.is_err() && !has_tail, "{ctx}: {r:?}"),
            }
        }
    }
}

/// The SPS and PPS of a corpus clip, for the synthetic cases.
fn base() -> (Sps, Pps) {
    let data = std::fs::read(test_data().join("avc_x264_34x18_422.h264")).unwrap();
    let units = parse_nal_units(&data).unwrap();
    let find = |t| {
        &units
            .iter()
            .find(|n| n.header.nal_unit_type == t)
            .unwrap()
            .payload
    };
    (
        parse_sps(find(NalUnitType::Sps)).unwrap(),
        parse_pps(find(NalUnitType::Pps)).unwrap(),
    )
}

/// The RBSP the test-side writer gives (NAL header byte dropped).
fn sps_rbsp(sps: &Sps) -> Vec<u8> {
    let mut w = W::new();
    write_sps(&mut w, 3, sps);
    w.bytes()[1..].to_vec()
}

fn pps_rbsp(pps: &Pps) -> Vec<u8> {
    let mut w = W::new();
    write_pps(&mut w, 3, pps, ChromaFormat::Yuv420);
    w.bytes()[1..].to_vec()
}

/// A PPS without the transform_8x8_mode_flag part and one with it, second_chroma_qp_index_offset
/// 0 (se(v) "1") as its last element.
fn pps_pair() -> (Pps, Pps) {
    let (_, mut pps) = base();
    pps.chroma_qp_index_offset = 0;
    pps.pic_scaling_matrix_present_flag = false;
    pps.pic_scaling_lists.clear();
    let mut short = pps.clone();
    short.transform_8x8_mode_flag = false;
    short.second_chroma_qp_index_offset = 0;
    let mut long = pps;
    long.transform_8x8_mode_flag = true;
    long.second_chroma_qp_index_offset = 0;
    (short, long)
}

#[test]
fn pps_with_and_without_the_transform_8x8_part() {
    let (short, long) = pps_pair();
    let short_rbsp = pps_rbsp(&short);
    let long_rbsp = pps_rbsp(&long);
    // The tail is the three bits transform_8x8_mode_flag, pic_scaling_matrix_present_flag and
    // second_chroma_qp_index_offset se(0): "101".
    assert_eq!(stop_bit(&long_rbsp), stop_bit(&short_rbsp) + 3);

    let p = parse_pps(&short_rbsp).unwrap();
    assert!(!p.transform_8x8_mode_flag && !p.pic_scaling_matrix_present_flag);
    assert_eq!(p.second_chroma_qp_index_offset, p.chroma_qp_index_offset);

    let p = parse_pps(&long_rbsp).unwrap();
    assert!(p.transform_8x8_mode_flag && !p.pic_scaling_matrix_present_flag);
    assert_eq!(p.second_chroma_qp_index_offset, 0);

    // A tail with a non-default second_chroma_qp_index_offset and no 8x8 transform.
    let mut odd = short.clone();
    odd.second_chroma_qp_index_offset = -3;
    let p = parse_pps(&pps_rbsp(&odd)).unwrap();
    assert!(!p.transform_8x8_mode_flag);
    assert_eq!(p.second_chroma_qp_index_offset, -3);
}

#[test]
fn one_bit_too_few_or_too_many_is_an_error_naming_both_positions() {
    let (_, long) = pps_pair();
    let rbsp = pps_rbsp(&long);
    let stop = stop_bit(&rbsp);

    // Too few: the syntax ends one bit before the stop bit.
    assert_eq!(
        parse_pps(&delay_stop_bit(&rbsp, 1))
            .unwrap_err()
            .to_string(),
        AvcError::InvalidPps(misaligned("PPS", stop, stop + 1)).to_string()
    );
    // Too many: without its stop bit, the PPS's last bit (se(0) "1") is the last 1 bit, and the
    // syntax ends one bit after it.
    assert_eq!(
        parse_pps(&drop_stop_bit(&rbsp)).unwrap_err().to_string(),
        AvcError::InvalidPps(misaligned("PPS", stop, stop - 1)).to_string()
    );

    // SPS whose last element, max_dec_frame_buffering ue(2) = "011", ends in a 1 bit.
    let (mut sps, _) = base();
    sps.frame_cropping_flag = false;
    sps.vui_parameters_present_flag = true;
    sps.vui_parameters = Some(VuiParameters {
        bitstream_restriction_flag: true,
        motion_vectors_over_pic_boundaries_flag: true,
        max_bytes_per_pic_denom: 2,
        max_bits_per_mb_denom: 1,
        log2_max_mv_length_horizontal: 16,
        log2_max_mv_length_vertical: 16,
        max_num_reorder_frames: 0,
        max_dec_frame_buffering: 2,
        ..VuiParameters::default()
    });
    let rbsp = sps_rbsp(&sps);
    let stop = stop_bit(&rbsp);
    let parsed = parse_sps(&rbsp).unwrap();
    assert_eq!(
        parsed
            .vui_parameters
            .as_ref()
            .unwrap()
            .max_dec_frame_buffering,
        2
    );
    for (bytes, end, at) in [
        (delay_stop_bit(&rbsp, 1), stop, stop + 1),
        (delay_stop_bit(&rbsp, 9), stop, stop + 9),
        (drop_stop_bit(&rbsp), stop, stop - 1),
    ] {
        match parse_sps(&bytes) {
            Err(AvcError::InvalidSps(m)) => assert_eq!(m, misaligned("SPS", end, at)),
            r => panic!("{r:?}"),
        }
    }
}

#[test]
fn zero_bytes_and_cabac_zero_words_after_the_stop_bit_are_accepted() {
    let (sps, _) = base();
    let (short, long) = pps_pair();
    let sps_rbsp = sps_rbsp(&sps);
    for pad in [1, 2, 4, 9] {
        let mut s = sps_rbsp.clone();
        s.resize(s.len() + pad, 0);
        assert_eq!(
            format!("{:?}", parse_sps(&s).unwrap()),
            format!("{:?}", parse_sps(&sps_rbsp).unwrap())
        );
        for pps in [&short, &long] {
            let rbsp = pps_rbsp(pps);
            let mut p = rbsp.clone();
            p.resize(p.len() + pad, 0);
            assert_eq!(
                format!("{:?}", parse_pps(&p).unwrap()),
                format!("{:?}", parse_pps(&rbsp).unwrap())
            );
        }
    }

    // Through the Annex B path: cabac_zero_words (0x0000 03) after the PPS, whose emulation
    // prevention bytes parse_nal_units removes, and trailing_zero_8bits before the next start
    // code.
    let mut stream = vec![0, 0, 0, 1, 0x68];
    stream.extend(pps_rbsp(&long));
    stream.extend([0, 0, 3, 0, 0, 3, 0, 0]);
    stream.extend([0, 0, 0, 1, 0x68]);
    stream.extend(pps_rbsp(&short));
    stream.extend([0, 0, 3, 0, 0]);
    let units = parse_nal_units(&stream).unwrap();
    assert_eq!(units.len(), 2);
    assert!(
        parse_pps(&units[0].payload)
            .unwrap()
            .transform_8x8_mode_flag
    );
    assert!(
        !parse_pps(&units[1].payload)
            .unwrap()
            .transform_8x8_mode_flag
    );
}

#[test]
fn all_zero_rbsp_is_an_error() {
    for n in [0, 1, 4, 32] {
        let zeros = vec![0u8; n];
        assert!(parse_sps(&zeros).is_err(), "SPS {n}");
        assert!(parse_pps(&zeros).is_err(), "PPS {n}");
    }
}

/// more_rbsp_data() before, at and after the stop bit, with zero bytes after it (7.2).
#[test]
fn more_rbsp_data_is_true_only_before_the_stop_bit() {
    let data = [0b0110_0100, 0b1000_0000, 0, 0];
    for pos in 0..32 {
        let mut r = BitReader::new(&data);
        r.skip_bits(pos).unwrap();
        assert_eq!(r.more_rbsp_data(), pos < 8, "pos {pos}");
    }
}
