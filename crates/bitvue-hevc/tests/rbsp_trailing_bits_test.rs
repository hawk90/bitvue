//! `parse_vps` / `parse_sps` / `parse_pps` end exactly at the rbsp_stop_one_bit
//! (rbsp_trailing_bits(), 7.3.2.11), and `more_rbsp_data()` is the 7.2 definition (#1129).
//!
//! A parser that skips or over-reads one element ends somewhere else than the stop bit; the end
//! check turns that into an error naming the structure and both bit positions instead of
//! misaligned values. Corpus: every VPS, SPS and PPS of every H.265 Annex B clip in `test_data/`
//! (the clips the FFmpeg header oracle covers and `sample_hevc.265`) parses, and moving its stop
//! bit one bit later is reported at exactly the parsed end (or read as one more
//! *_extension_data_flag where the syntax has them). Synthetic: one bit too few / too many,
//! extension data flags up to the stop bit, trailing cabac_zero_words and zero bytes, all-zero
//! RBSPs. The H.265 parameter sets in containers (MP4 hvcC, MPEG-TS) are in `bitvue-formats`'
//! `parameter_set_rbsp_end_test.rs`.

bitvue_test_alloc::install!();

mod common;

use bitvue_hevc::vps::{parse_vps, Vps};
use bitvue_hevc::{parse_nal_units, parse_pps, parse_sps, BitReader, NalUnitType, Pps, Sps};
use common::hl::write_pps;
use common::{write_sps, write_vps, W};

fn test_data() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test_data")
}

/// Every H.265 Annex B clip of `test_data/` (`.hevc`, `.265`), by name.
fn annex_b_clips() -> Vec<(String, Vec<u8>)> {
    let mut clips: Vec<(String, Vec<u8>)> = std::fs::read_dir(test_data())
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "hevc" || e == "265"))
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
    format!("Invalid data: {what}: syntax ends at bit {end} but rbsp_stop_one_bit is at bit {stop}")
}

fn err<T: std::fmt::Debug>(r: bitvue_hevc::Result<T>) -> String {
    r.unwrap_err().to_string()
}

#[test]
fn every_corpus_parameter_set_ends_at_its_stop_bit() {
    let clips = annex_b_clips();
    let mut counts = [0usize; 3];
    for (name, data) in &clips {
        for (i, nal) in parse_nal_units(data).unwrap().iter().enumerate() {
            let ctx = format!("{name} NAL {i}");
            let rbsp = &nal.payload;
            let late = || delay_stop_bit(rbsp, 1);
            let stop = || stop_bit(rbsp);
            match nal.nal_type() {
                NalUnitType::VpsNut => {
                    counts[0] += 1;
                    let v = parse_vps(rbsp).unwrap_or_else(|e| panic!("{ctx}: {e}"));
                    if v.vps_extension_flag {
                        let l = parse_vps(&late()).unwrap();
                        assert_eq!(
                            l.vps_extension_data_flag.len(),
                            v.vps_extension_data_flag.len() + 1
                        );
                    } else {
                        assert_eq!(
                            err(parse_vps(&late())),
                            misaligned("VPS", stop(), stop() + 1),
                            "{ctx}"
                        );
                    }
                }
                NalUnitType::SpsNut => {
                    counts[1] += 1;
                    let s = parse_sps(rbsp).unwrap_or_else(|e| panic!("{ctx}: {e}"));
                    let e = &s.sps_extension;
                    if e.sps_extension_4bits != 0 {
                        let l = parse_sps(&late()).unwrap();
                        assert_eq!(
                            l.sps_extension.sps_extension_data_flag.len(),
                            e.sps_extension_data_flag.len() + 1
                        );
                    } else {
                        assert_eq!(
                            err(parse_sps(&late())),
                            misaligned("SPS", stop(), stop() + 1),
                            "{ctx}"
                        );
                    }
                }
                NalUnitType::PpsNut => {
                    counts[2] += 1;
                    let p = parse_pps(rbsp).unwrap_or_else(|e| panic!("{ctx}: {e}"));
                    if p.pps_extension_4bits != 0 {
                        let l = parse_pps(&late()).unwrap();
                        assert_eq!(
                            l.pps_extension_data_flag.len(),
                            p.pps_extension_data_flag.len() + 1
                        );
                    } else {
                        assert_eq!(
                            err(parse_pps(&late())),
                            misaligned("PPS", stop(), stop() + 1),
                            "{ctx}"
                        );
                    }
                }
                _ => {}
            }
        }
    }
    // 17 clips of the FFmpeg header oracle + sample_hevc.265, one VPS, SPS and PPS each at least.
    assert!(clips.len() >= 18, "{} clips", clips.len());
    assert!(counts.iter().all(|&c| c >= 18), "{counts:?}");
}

/// The parameter sets of a corpus clip, for the synthetic cases.
fn base() -> (Vps, Sps, Pps) {
    let data = std::fs::read(test_data().join("hevc_x265_sps_rps_interpred_64x64.hevc")).unwrap();
    let units = parse_nal_units(&data).unwrap();
    let find = |t| &units.iter().find(|n| n.nal_type() == t).unwrap().payload;
    (
        parse_vps(find(NalUnitType::VpsNut)).unwrap(),
        parse_sps(find(NalUnitType::SpsNut)).unwrap(),
        parse_pps(find(NalUnitType::PpsNut)).unwrap(),
    )
}

fn vps_rbsp(v: &Vps) -> Vec<u8> {
    let mut w = W::new();
    write_vps(&mut w, v);
    w.bytes()
}

fn sps_rbsp(s: &Sps) -> Vec<u8> {
    let mut w = W::new();
    write_sps(&mut w, s);
    w.bytes()
}

fn pps_rbsp(p: &Pps) -> Vec<u8> {
    let mut w = W::new();
    write_pps(&mut w, p);
    w.bytes()
}

#[test]
fn one_bit_too_few_or_too_many_is_an_error_naming_both_positions() {
    let (mut vps, mut sps, pps) = base();

    // Too few: the syntax ends before the stop bit.
    for (rbsp, what) in [
        (vps_rbsp(&vps), "VPS"),
        (sps_rbsp(&sps), "SPS"),
        (pps_rbsp(&pps), "PPS"),
    ] {
        let stop = stop_bit(&rbsp);
        for extra in [1, 7, 8] {
            let late = delay_stop_bit(&rbsp, extra);
            let got = match what {
                "VPS" => err(parse_vps(&late)),
                "SPS" => err(parse_sps(&late)),
                _ => err(parse_pps(&late)),
            };
            assert_eq!(got, misaligned(what, stop, stop + extra));
        }
    }

    // Too many by one bit: vps_extension_flag 1 with no vps_extension_data_flag is the last bit
    // before the stop bit; without the stop bit it is the last 1 bit, and the syntax ends after it.
    vps.vps_extension_flag = true;
    vps.vps_extension_data_flag.clear();
    let rbsp = vps_rbsp(&vps);
    let stop = stop_bit(&rbsp);
    assert!(parse_vps(&rbsp).unwrap().vps_extension_data_flag.is_empty());
    assert_eq!(
        err(parse_vps(&drop_stop_bit(&rbsp))),
        misaligned("VPS", stop, stop - 1)
    );

    // The same with sps_extension_4bits 0b0001.
    sps.sps_extension.sps_extension_present_flag = true;
    sps.sps_extension.sps_extension_4bits = 1;
    sps.sps_extension.sps_extension_data_flag.clear();
    let rbsp = sps_rbsp(&sps);
    let stop = stop_bit(&rbsp);
    assert_eq!(
        err(parse_sps(&drop_stop_bit(&rbsp))),
        misaligned("SPS", stop, stop - 1)
    );

    // A PPS whose last bit is a 0 flag: without its stop bit the last 1 bit is further back.
    let rbsp = pps_rbsp(&pps);
    let stop = stop_bit(&rbsp);
    let dropped = drop_stop_bit(&rbsp);
    assert_eq!(
        err(parse_pps(&dropped)),
        misaligned("PPS", stop, stop_bit(&dropped))
    );
}

#[test]
fn extension_data_flags_are_every_bit_up_to_the_stop_bit() {
    let (_, sps, mut pps) = base();
    pps.pps_extension_present_flag = true;
    pps.pps_extension_4bits = 0b1000;
    for flags in [
        vec![],
        vec![true],
        vec![false, true, true, false, false, false, false, true, false],
    ] {
        pps.pps_extension_data_flag = flags.clone();
        let rbsp = pps_rbsp(&pps);
        assert_eq!(parse_pps(&rbsp).unwrap().pps_extension_data_flag, flags);
        let mut sps = sps.clone();
        sps.sps_extension.sps_extension_present_flag = true;
        sps.sps_extension.sps_extension_4bits = 0b0100;
        sps.sps_extension.sps_extension_data_flag = flags.clone();
        assert_eq!(
            parse_sps(&sps_rbsp(&sps))
                .unwrap()
                .sps_extension
                .sps_extension_data_flag,
            flags
        );
    }
}

#[test]
fn zero_bytes_and_cabac_zero_words_after_the_stop_bit_are_accepted() {
    let (vps, sps, pps) = base();
    let (v, s, p) = (vps_rbsp(&vps), sps_rbsp(&sps), pps_rbsp(&pps));
    for pad in [1, 2, 3, 8] {
        let padded = |r: &[u8]| {
            let mut r = r.to_vec();
            r.resize(r.len() + pad, 0);
            r
        };
        assert_eq!(
            format!("{:?}", parse_vps(&padded(&v))),
            format!("{:?}", parse_vps(&v))
        );
        assert_eq!(
            format!("{:?}", parse_sps(&padded(&s))),
            format!("{:?}", parse_sps(&s))
        );
        assert_eq!(
            format!("{:?}", parse_pps(&padded(&p))),
            format!("{:?}", parse_pps(&p))
        );
    }

    // Through the Annex B path: cabac_zero_words (0x0000 03) after each parameter set, whose
    // emulation prevention bytes parse_nal_units removes, and trailing_zero_8bits.
    let mut stream = Vec::new();
    for (t, rbsp) in [(32u8, &v), (33, &s), (34, &p)] {
        stream.extend([0, 0, 0, 1, t << 1, 1]);
        stream.extend(rbsp.iter());
        stream.extend([0, 0, 3, 0, 0, 3, 0, 0]);
    }
    let units = parse_nal_units(&stream).unwrap();
    assert_eq!(units.len(), 3);
    parse_vps(&units[0].payload).unwrap();
    parse_sps(&units[1].payload).unwrap();
    parse_pps(&units[2].payload).unwrap();
}

#[test]
fn all_zero_rbsp_is_an_error() {
    for n in [0, 1, 4, 64] {
        let zeros = vec![0u8; n];
        assert!(parse_vps(&zeros).is_err(), "VPS {n}");
        assert!(parse_sps(&zeros).is_err(), "SPS {n}");
        assert!(parse_pps(&zeros).is_err(), "PPS {n}");
    }
}

/// more_rbsp_data() before, at and after the stop bit, with zero bytes after it (7.2).
#[test]
fn more_rbsp_data_is_true_only_before_the_stop_bit() {
    let data = [0b0110_0100, 0b1000_0000, 0, 0];
    for pos in 0..32u8 {
        let mut r = BitReader::new(&data);
        for _ in 0..pos {
            r.read_bit().unwrap();
        }
        assert_eq!(r.more_rbsp_data(), pos < 8, "pos {pos}");
    }
}
