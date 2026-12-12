use super::*;

fn clip_dir() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test_data")
}

/// The codec of every raw Annex B clip in test_data, by extension. `ffprobe -show_entries
/// stream=codec_name` names the same codec for each of them (h264 for the 10 `.h264`/`.264`
/// files, hevc for the 18 `.hevc`/`.265` ones).
fn annex_b_clips() -> Vec<(String, Vec<u8>, Codec)> {
    let mut clips: Vec<_> = std::fs::read_dir(clip_dir())
        .unwrap()
        .filter_map(|entry| {
            let path = entry.unwrap().path();
            let ext = path.extension()?.to_str()?.to_ascii_lowercase();
            let codec = match ext.as_str() {
                "h264" | "264" => Codec::Avc,
                "hevc" | "h265" | "265" => Codec::Hevc,
                "vvc" | "h266" | "266" => Codec::Vvc,
                _ => return None,
            };
            let name = path.file_name()?.to_str()?.to_string();
            Some((name, std::fs::read(&path).unwrap(), codec))
        })
        .collect();
    clips.sort_by(|a, b| a.0.cmp(&b.0));
    clips
}

fn nal(start_code: &[u8], unit: &[u8]) -> Vec<u8> {
    [start_code, unit].concat()
}

fn stream(units: &[&[u8]]) -> Vec<u8> {
    units.iter().flat_map(|u| nal(&[0, 0, 0, 1], u)).collect()
}

#[test]
fn every_annex_b_clip_is_its_codec() {
    let clips = annex_b_clips();
    let count = |c| clips.iter().filter(|(_, _, codec)| *codec == c).count();
    // every clip, not a sample: a new clip that fails shows up here
    assert!(
        count(Codec::Avc) >= 10 && count(Codec::Hevc) >= 18,
        "{}",
        clips.len()
    );
    for (name, data, codec) in &clips {
        assert_eq!(
            detect_codec(data),
            Some(*codec),
            "{name}: {:?}",
            score(data)
        );
    }
}

/// Cutting a clip short never names the wrong codec: a prefix is either told right or not told.
/// Once the parameter sets are in, it is told right.
#[test]
fn a_cut_clip_is_its_codec_or_untold_never_the_other() {
    for (name, data, codec) in annex_b_clips() {
        let units = find_nal_ranges(&data);
        let after_parameter_sets = units[2].end;
        for len in (0..data.len().min(600)).chain((600..data.len()).step_by(997)) {
            let got = detect_codec(&data[..len]);
            assert!(
                got.is_none() || got == Some(codec),
                "{name}[..{len}]: {got:?}"
            );
            if len >= after_parameter_sets {
                assert_eq!(
                    got,
                    Some(codec),
                    "{name}[..{len}]: {:?}",
                    score(&data[..len])
                );
            }
        }
    }
}

/// A stream cut out of the middle has no parameter sets; its slices still tell the codec when
/// there are enough of them.
#[test]
fn a_clip_without_its_parameter_sets_is_still_told_by_its_slices() {
    for (name, data, codec) in annex_b_clips() {
        let units = find_nal_ranges(&data);
        // past every parameter set and SEI at the start
        let Some(first_slice) = units.iter().position(|u| match codec {
            Codec::Avc => matches!(data[u.start] & 0x1F, 1 | 5),
            _ => (data[u.start] >> 1) & 0x3F < 32,
        }) else {
            continue;
        };
        let rest = &units[first_slice..];
        // a run of 16 units or more: the synthetic HEVC clips have three slices
        if rest.len() < 16 {
            continue;
        }
        let body = &data[rest[0].start_code..];
        assert_eq!(detect_codec(body), Some(codec), "{name}: {:?}", score(body));
    }
}

/// Header bytes of hand-made H.266 units (layer 0, TemporalId 0): no H.266 clip is checked in and
/// none can be made here (ffmpeg has no H.266 encoder on this machine).
const VVC_VPS: &[u8] = &[0x00, 0x71, 0x10, 0x00]; // vps_video_parameter_set_id 1
const VVC_SPS: &[u8] = &[0x00, 0x79, 0x00, 0x0B, 0x00]; // max_sublayers 1, 4:2:0, CTU 128
const VVC_PPS: &[u8] = &[0x00, 0x81, 0x00];
const VVC_IDR: &[u8] = &[0x00, 0x41, 0x80]; // IDR_N_LP
const VVC_TRAIL: &[u8] = &[0x00, 0x01, 0x80];
const VVC_AUD: &[u8] = &[0x00, 0xA1, 0x10];

#[test]
fn hand_made_vvc_streams_are_vvc() {
    let with_vps = stream(&[VVC_AUD, VVC_VPS, VVC_SPS, VVC_PPS, VVC_IDR, VVC_TRAIL]);
    assert_eq!(
        detect_codec(&with_vps),
        Some(Codec::Vvc),
        "{:?}",
        score(&with_vps)
    );
    let without_vps = stream(&[VVC_SPS, VVC_PPS, VVC_IDR]);
    assert_eq!(detect_codec(&without_vps), Some(Codec::Vvc));
}

/// H.266 TRAIL `00 01` and H.265 TRAIL_N `00 01` (both layer 0, TemporalId 0) are the same two
/// bytes: a stream of only those is either codec.
#[test]
fn units_that_read_as_two_codecs_tell_neither() {
    let trails = stream(&[VVC_TRAIL; 20]);
    let scores = score(&trails);
    assert_eq!(scores[1], scores[2], "{scores:?}");
    assert_eq!(detect_codec(&trails), None);
    // one H.266 SPS among them settles it
    let mut with_sps = stream(&[VVC_SPS]);
    with_sps.extend(&trails);
    assert_eq!(detect_codec(&with_sps), Some(Codec::Vvc));
}

#[test]
fn garbage_tells_no_codec() {
    assert_eq!(detect_codec(&[]), None);
    assert_eq!(detect_codec(&[0, 0, 1]), None);
    assert_eq!(detect_codec(&[0, 0, 0, 1, 0, 0, 0, 1]), None);
    assert_eq!(detect_codec(b"DKIF\0\0\x20\0AV01"), None);
    // no start code: nothing to read
    let mut x = 0x9E37_79B9_7F4A_7C15u64;
    let noise: Vec<u8> = (0..100_000)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x as u8) | 1
        })
        .collect();
    assert_eq!(detect_codec(&noise), None);
    // a single unit is never enough, whatever it is
    for b0 in 0..=255u8 {
        for b1 in [0x00, 0x01, 0x42, 0x88, 0xFF] {
            let one = nal(&[0, 0, 1], &[b0, b1, 0x80]);
            let scores = score(&one);
            assert!(scores.iter().all(|&p| p <= MIN_LEAD), "{b0:02x} {b1:02x}");
        }
    }
}

/// Random units: whatever the scores, no panic, and the decision follows [`decide`].
#[test]
fn random_units_never_panic() {
    let mut x = 0x2545_F491_4F6C_DD1Du64;
    let mut next = || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    };
    for _ in 0..20_000 {
        let units: Vec<Vec<u8>> = (0..next() % 12)
            .map(|_| (0..1 + next() % 7).map(|_| next() as u8 | 1).collect())
            .collect();
        let refs: Vec<&[u8]> = units.iter().map(|u| u.as_slice()).collect();
        let data = stream(&refs);
        assert_eq!(detect_codec(&data), decide(score(&data)));
    }
}

#[test]
fn only_the_first_max_units_count() {
    let sps = [0x67, 0x42, 0xC0, 0x1E];
    let filler = [0x0C, 0xFF]; // H.264 filler data: fits H.264, nothing else
                               // unspecified in all three: H.264 type 0, H.265 layer 28, H.266 type 28
    let nothing = [0x00, 0xE1, 0x80];
    assert_eq!(score(&stream(&[&nothing])), [0, 0, 0]);
    // 63 units that say nothing, then the SPS as unit 64: counted
    let mut units: Vec<&[u8]> = vec![&nothing; MAX_UNITS - 1];
    units.push(&sps);
    assert_eq!(detect_codec(&stream(&units)), Some(Codec::Avc));
    // as unit 65: not counted
    units.insert(0, &nothing);
    assert_eq!(detect_codec(&stream(&units)), None);
    // filler alone, three of them: enough
    assert_eq!(
        detect_codec(&stream(&[&filler, &filler, &filler])),
        Some(Codec::Avc)
    );
    assert_eq!(detect_codec(&stream(&[&filler, &filler])), None);
}

#[test]
fn only_the_first_max_bytes_count() {
    let sps = stream(&[&[0x67, 0x42, 0xC0, 0x1E]]);
    // one huge unit first, the SPS after the window
    let mut late = stream(&[&vec![0x0C; MAX_BYTES]]);
    late.extend(&sps);
    assert_eq!(detect_codec(&late), None);
    // the SPS first, then a unit that the window cuts: the cut unit is not read
    let mut early = sps.clone();
    early.extend(stream(&[&[0x0C; 16], &[0x0C; 16]]));
    let mut cut_tail = vec![0, 0, 1, 0x80]; // forbidden bit everywhere: would contradict all
    cut_tail.resize(MAX_BYTES, 0x11);
    early.extend(&cut_tail);
    early.extend([0, 0, 1, 0x0C, 0xFF]);
    assert_eq!(detect_codec(&early), Some(Codec::Avc));
    // the same unit inside the window counts against every codec
    let mut inside = sps.clone();
    inside.extend(stream(&[&[0x0C; 16], &[0x0C; 16], &[0x80, 0x11]]));
    assert_eq!(score(&inside), [3 + 2 - 3, -3, -3 - 3]);
}

#[test]
fn decide_wants_a_clear_lead() {
    assert_eq!(decide([3, 0, 0]), Some(Codec::Avc));
    assert_eq!(decide([0, 3, 0]), Some(Codec::Hevc));
    assert_eq!(decide([-9, -1, 2 + MIN_LEAD]), Some(Codec::Vvc));
    assert_eq!(decide([2, -5, -5]), None, "too few points");
    assert_eq!(decide([5, 3, 0]), None, "lead of 2");
    assert_eq!(decide([5, 0, 3]), None, "lead of 2 over the third");
    assert_eq!(decide([6, 3, 3]), Some(Codec::Avc), "lead of exactly 3");
    assert_eq!(decide([4, 4, 0]), None, "tie");
    assert_eq!(decide([0, 0, 0]), None);
    assert_eq!(decide([-3, -3, -3]), None);
}

#[test]
fn avc_header_rules() {
    use Fit::*;
    assert_eq!(avc_fit(&[]), Contradicts);
    assert_eq!(avc_fit(&[0x80 | 0x67]), Contradicts, "forbidden_zero_bit");
    // SPS: nal_ref_idc 0 is not allowed; 1..3 is; profile_idc and reserved_zero_2bits
    assert_eq!(avc_fit(&[0x07, 66, 0xC0]), Contradicts);
    assert_eq!(avc_fit(&[0x27, 66, 0xC0]), Defines);
    assert_eq!(avc_fit(&[0x67, 244, 0x00]), Defines);
    assert_eq!(
        avc_fit(&[0x67, 67, 0xC0]),
        Fits,
        "profile_idc 67 is no profile"
    );
    assert_eq!(avc_fit(&[0x67, 66, 0xC1]), Fits, "reserved_zero_2bits set");
    assert_eq!(avc_fit(&[0x67, 66]), Fits, "too short to check");
    for profile in AVC_PROFILES {
        assert_eq!(avc_fit(&[0x67, profile, 0]), Defines, "{profile}");
    }
    // PPS and IDR need nal_ref_idc != 0
    assert_eq!(avc_fit(&[0x08, 0xCE]), Contradicts);
    assert_eq!(avc_fit(&[0x28, 0xCE]), Fits);
    assert_eq!(avc_fit(&[0x05, 0x88]), Contradicts);
    assert_eq!(avc_fit(&[0x25, 0x88]), Fits);
    assert_eq!(avc_fit(&[0x01, 0x9A]), Fits);
    assert_eq!(avc_fit(&[0x61, 0x9A]), Fits);
    // SEI, AUD, end of sequence / stream, filler need nal_ref_idc 0
    for t in [6u8, 9, 10, 11, 12] {
        assert_eq!(avc_fit(&[t, 0x05]), Fits, "{t}");
        assert_eq!(avc_fit(&[0x20 | t, 0x05]), Contradicts, "{t}");
    }
    // AUD: exactly primary_pic_type and the stop bit
    assert_eq!(avc_fit(&[0x09, 0xF0]), Defines);
    assert_eq!(avc_fit(&[0x09, 0x10]), Defines);
    assert_eq!(avc_fit(&[0x09, 0xF0, 0x00]), Fits, "one byte too many");
    assert_eq!(avc_fit(&[0x09, 0xF8]), Fits, "bits after the stop bit");
    for t in [17u8, 18, 22, 23] {
        assert_eq!(avc_fit(&[0x60 | t, 0]), Contradicts, "reserved {t}");
    }
    for t in [0u8, 2, 3, 4, 13, 14, 15, 16, 19, 20, 21, 24, 31] {
        assert_eq!(avc_fit(&[0x60 | t, 0]), Unknown, "{t}");
    }
}

#[test]
fn hevc_header_rules() {
    use Fit::*;
    let h = |t: u8, layer: u8, tid_plus1: u8| [t << 1 | layer >> 5, (layer & 31) << 3 | tid_plus1];
    assert_eq!(hevc_fit(&[0x40]), Contradicts, "one byte");
    assert_eq!(hevc_fit(&[0xC0, 0x01]), Contradicts, "forbidden_zero_bit");
    assert_eq!(
        hevc_fit(&h(1, 0, 0)),
        Contradicts,
        "nuh_temporal_id_plus1 0"
    );
    // VPS: layer 0, TemporalId 0, the 0xffff bits
    let vps =
        |layer, tid_plus1, b4, b5| [&h(32, layer, tid_plus1)[..], &[0x0C, 0x01, b4, b5]].concat();
    assert_eq!(hevc_fit(&vps(0, 1, 0xFF, 0xFF)), Defines);
    assert_eq!(hevc_fit(&vps(0, 1, 0xFF, 0xFE)), Fits);
    assert_eq!(hevc_fit(&h(32, 0, 1)), Fits, "too short to check");
    assert_eq!(hevc_fit(&vps(1, 1, 0xFF, 0xFF)), Contradicts, "layer 1");
    assert_eq!(hevc_fit(&vps(32, 1, 0xFF, 0xFF)), Contradicts, "layer 32");
    assert_eq!(
        hevc_fit(&vps(0, 2, 0xFF, 0xFF)),
        Contradicts,
        "TemporalId 1"
    );
    // SPS: sub-layers, profile space, profile idc
    let sps = |layer, b2, b3| [&h(33, layer, 1)[..], &[b2, b3]].concat();
    assert_eq!(hevc_fit(&sps(0, 0x01, 0x01)), Defines);
    assert_eq!(
        hevc_fit(&sps(0, 0x0D, 0x0B)),
        Defines,
        "6 sub-layers, profile 11"
    );
    assert_eq!(
        hevc_fit(&sps(0, 0x0F, 0x01)),
        Fits,
        "sps_max_sub_layers_minus1 7"
    );
    assert_eq!(hevc_fit(&sps(0, 0x01, 0x00)), Fits, "profile 0");
    assert_eq!(hevc_fit(&sps(0, 0x01, 0x0C)), Fits, "profile 12");
    assert_eq!(hevc_fit(&sps(0, 0x01, 0x41)), Fits, "profile space 1");
    assert_eq!(
        hevc_fit(&sps(1, 0x01, 0x01)),
        Unknown,
        "layer 1: another syntax"
    );
    assert_eq!(hevc_fit(&[&h(33, 0, 2)[..], &[1, 1]].concat()), Contradicts);
    // IRAP 16..=21: TemporalId 0
    for t in 16..=21 {
        assert_eq!(hevc_fit(&h(t, 0, 1)), Fits, "{t}");
        assert_eq!(hevc_fit(&h(t, 0, 2)), Contradicts, "{t}");
        assert_eq!(hevc_fit(&h(t, 3, 1)), Unknown, "{t} on layer 3");
    }
    for t in [36, 37] {
        assert_eq!(hevc_fit(&h(t, 0, 1)), Fits, "{t}");
        assert_eq!(hevc_fit(&h(t, 0, 7)), Contradicts, "{t}");
    }
    for t in (10..=15).chain(22..=31).chain(41..=47) {
        assert_eq!(hevc_fit(&h(t, 0, 1)), Contradicts, "reserved {t}");
    }
    for t in 48..=63 {
        assert_eq!(hevc_fit(&h(t, 0, 1)), Unknown, "unspecified {t}");
    }
    for t in (0..=9).chain([34, 35, 38, 39, 40]) {
        assert_eq!(hevc_fit(&h(t, 0, 3)), Fits, "{t}");
        assert_eq!(hevc_fit(&h(t, 1, 3)), Unknown, "{t} on layer 1");
        assert_eq!(hevc_fit(&h(t, 32, 3)), Unknown, "{t} on layer 32");
    }
}

#[test]
fn vvc_header_rules() {
    use Fit::*;
    let h = |t: u8, layer: u8, tid_plus1: u8| [layer, t << 3 | tid_plus1];
    assert_eq!(vvc_fit(&[0x00]), Contradicts, "one byte");
    assert_eq!(vvc_fit(&[0x80, 0x01]), Contradicts, "forbidden_zero_bit");
    assert_eq!(vvc_fit(&[0x40, 0x01]), Contradicts, "nuh_reserved_zero_bit");
    assert_eq!(vvc_fit(&h(0, 0, 0)), Contradicts, "nuh_temporal_id_plus1 0");
    // VPS: vps_video_parameter_set_id > 0
    assert_eq!(vvc_fit(&[&h(14, 0, 1)[..], &[0x10]].concat()), Defines);
    assert_eq!(
        vvc_fit(&[&h(14, 5, 1)[..], &[0xF0]].concat()),
        Defines,
        "any layer"
    );
    assert_eq!(vvc_fit(&[&h(14, 0, 1)[..], &[0x0F]].concat()), Fits, "id 0");
    assert_eq!(vvc_fit(&h(14, 0, 1)), Fits, "too short to check");
    // SPS: max sub-layers and CTU size
    let sps = |layer, b3| [&h(15, layer, 1)[..], &[0x00, b3]].concat();
    assert_eq!(vvc_fit(&sps(0, 0x0B)), Defines);
    assert_eq!(vvc_fit(&sps(0, 0xC5)), Defines, "7 sub-layers, CTU 128");
    assert_eq!(vvc_fit(&sps(0, 0xE0)), Fits, "sps_max_sublayers_minus1 7");
    assert_eq!(vvc_fit(&sps(0, 0x06)), Fits, "sps_log2_ctu_size_minus5 3");
    assert_eq!(vvc_fit(&sps(2, 0x0B)), Unknown, "layer 2");
    for t in (7..=9).chain(12..=15).chain([21, 22]) {
        assert_eq!(vvc_fit(&h(t, 0, 2)), Contradicts, "{t} with TemporalId 1");
    }
    for t in [4, 5, 6, 11, 26, 27] {
        assert_eq!(vvc_fit(&h(t, 0, 1)), Contradicts, "reserved {t}");
    }
    for t in 28..=31 {
        assert_eq!(vvc_fit(&h(t, 0, 1)), Unknown, "unspecified {t}");
    }
    for t in (0..=3).chain([10]).chain(16..=20).chain(23..=25) {
        assert_eq!(vvc_fit(&h(t, 0, 3)), Fits, "{t}");
        assert_eq!(vvc_fit(&h(t, 1, 3)), Unknown, "{t} on layer 1");
    }
}
