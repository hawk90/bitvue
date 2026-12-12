//! `Av1Decoder` on real clips: packet-by-packet decoding, flushing, bad input, film grain and the
//! file entry point. (This file used to hold ten tests that defined their own structs and asserted
//! on literals they had just written, #386.)

use bitvue_decode::decoder::{validate_frame, DecodeError, DecodedFrame, FrameType};
use bitvue_decode::Av1Decoder;
use tempfile::TempDir;

fn ivf(name: &str) -> Vec<u8> {
    std::fs::read(format!(
        "{}/../../test_data/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap_or_else(|e| panic!("test_data/{name}: {e}"))
}

/// The packets of an IVF file (12-byte frame headers after the 32-byte file header).
fn packets(data: &[u8]) -> Vec<Vec<u8>> {
    let (mut pos, mut out) = (32usize, Vec::new());
    while pos + 12 <= data.len() {
        let size = u32::from_le_bytes(data[pos..pos + 4].try_into().unwrap()) as usize;
        out.push(data[pos + 12..pos + 12 + size].to_vec());
        pos += 12 + size;
    }
    out
}

fn drain(decoder: &mut Av1Decoder, into: &mut Vec<DecodedFrame>) {
    while let Ok(frame) = decoder.get_frame() {
        into.push(frame);
    }
}

#[test]
fn a_decoder_with_nothing_sent_has_no_frame() {
    let mut decoder = Av1Decoder::new().unwrap();
    assert!(matches!(decoder.get_frame(), Err(DecodeError::NoFrame)));
    // and empty input is refused rather than treated as zero frames
    assert!(matches!(
        decoder.decode_all(&[]),
        Err(DecodeError::Decode(_))
    ));
}

#[test]
fn packets_sent_one_by_one_come_back_with_their_timestamps() {
    let data = ivf("av1_aomenc_testsrc2.ivf");
    let mut decoder = Av1Decoder::new().unwrap();
    let mut frames = Vec::new();
    for (i, packet) in packets(&data).iter().enumerate() {
        decoder.send_data(packet, 100 + i as i64).unwrap();
        drain(&mut decoder, &mut frames);
    }
    decoder.flush();
    drain(&mut decoder, &mut frames);
    assert_eq!(frames.len(), 12);
    assert_eq!(
        frames.iter().map(|f| f.timestamp).collect::<Vec<_>>(),
        (100..112).collect::<Vec<_>>()
    );
    for (i, f) in frames.iter().enumerate() {
        assert_eq!((f.width, f.height, f.bit_depth), (320, 240, 8), "frame {i}");
        validate_frame(f).unwrap_or_else(|e| panic!("frame {i}: {e}"));
    }
}

/// `av1_aomenc_testsrc2.ivf` as dav1d itself types its pictures (`ffprobe -c:v libdav1d`: `I` for
/// the first, `P` for the other eleven). Packets 1 and 6 hold hidden frames before the shown one;
/// packets 2, 5 and 8 only repeat an earlier frame (`show_existing_frame`), which the decoder types
/// by the reference slot the repeated frame sits in.
const TESTSRC2_SHOWN_TYPES: [Option<FrameType>; 12] = {
    let mut types = [Some(FrameType::Inter); 12];
    types[0] = Some(FrameType::Key);
    types
};

#[test]
fn the_frame_type_is_the_shown_pictures_even_when_a_packet_only_repeats_a_frame() {
    let data = ivf("av1_aomenc_testsrc2.ivf");
    let mut decoder = Av1Decoder::new().unwrap();
    let mut frames = Vec::new();
    for (i, packet) in packets(&data).iter().enumerate() {
        decoder.send_data(packet, i as i64).unwrap();
        drain(&mut decoder, &mut frames);
    }
    decoder.flush();
    drain(&mut decoder, &mut frames);
    let types: Vec<_> = frames.iter().map(|f| f.frame_type).collect();
    assert_eq!(types, TESTSRC2_SHOWN_TYPES);

    // the file entry point goes packet by packet too
    let whole = Av1Decoder::new().unwrap().decode_all(&data).unwrap();
    let types: Vec<_> = whole.iter().map(|f| f.frame_type).collect();
    assert_eq!(types, TESTSRC2_SHOWN_TYPES);
}

/// `base_q_idx` of the shown frame of each packet of `av1_aomenc_testsrc2.ivf`, as FFmpeg's
/// `trace_headers` bitstream filter prints it (`ffmpeg -i clip.ivf -c copy -bsf:v trace_headers
/// -f null -`; an AV1 parser written independently of this repository's). Packets 1 and 6 start
/// with hidden frames (base_q_idx 52, 69, 77 and 78) that must not be reported; packets 2, 5 and
/// 8 repeat a frame and carry no quantiser.
const TESTSRC2_SHOWN_QPS: [Option<u8>; 12] = [
    Some(14),
    Some(85),
    None,
    Some(85),
    Some(86),
    None,
    Some(88),
    Some(89),
    None,
    Some(90),
    Some(91),
    Some(92),
];

/// Clips with hidden and repeated frames, all typed by dav1d as one `I` and the rest `P`
/// (`ffprobe -c:v libdav1d -show_entries frame=pict_type,key_frame`), so every picture is known.
#[test]
fn every_picture_of_clips_with_hidden_and_repeated_frames_is_typed_as_dav1d_types_it() {
    for (name, frames) in [
        ("av1_aomenc_testsrc2.ivf", 12),
        ("av1_rav1e_testsrc2.ivf", 12),
        ("av1_svtav1_testsrc2.ivf", 12),
        ("sample_av1.ivf", 60),
        ("av1_aomenc_superres.ivf", 30),
        ("av1_aomenc_194x72.ivf", 10),
        ("av1_aomenc_filmgrain.ivf", 10),
    ] {
        let decoded = Av1Decoder::new().unwrap().decode_all(&ivf(name)).unwrap();
        let types: Vec<_> = decoded.iter().map(|f| f.frame_type).collect();
        let mut want = vec![Some(FrameType::Inter); frames];
        want[0] = Some(FrameType::Key);
        assert_eq!(types, want, "{name}");
    }
}

#[test]
fn qp_avg_is_the_shown_frames_not_a_hidden_frame_sent_before_it() {
    let data = ivf("av1_aomenc_testsrc2.ivf");
    let mut decoder = Av1Decoder::new().unwrap();
    let mut frames = Vec::new();
    for (i, packet) in packets(&data).iter().enumerate() {
        decoder.send_data(packet, i as i64).unwrap();
        drain(&mut decoder, &mut frames);
    }
    decoder.flush();
    drain(&mut decoder, &mut frames);
    let qps: Vec<_> = frames.iter().map(|f| f.qp_avg).collect();
    assert_eq!(qps, TESTSRC2_SHOWN_QPS);

    let whole = Av1Decoder::new().unwrap().decode_all(&data).unwrap();
    let qps: Vec<_> = whole.iter().map(|f| f.qp_avg).collect();
    assert_eq!(qps, TESTSRC2_SHOWN_QPS);
}

#[test]
fn packet_by_packet_and_whole_file_decoding_give_the_same_pixels() {
    let data = ivf("av1_aomenc_testsrc2.ivf");
    let whole = Av1Decoder::new().unwrap().decode_all(&data).unwrap();
    let mut decoder = Av1Decoder::new().unwrap();
    let mut by_packet = Vec::new();
    for (i, packet) in packets(&data).iter().enumerate() {
        decoder.send_data_owned(packet.clone(), i as i64).unwrap();
        drain(&mut decoder, &mut by_packet);
    }
    assert_eq!(whole.len(), by_packet.len());
    for (i, (a, b)) in whole.iter().zip(&by_packet).enumerate() {
        assert_eq!(a.y_plane, b.y_plane, "frame {i} luma");
        assert_eq!(a.u_plane, b.u_plane, "frame {i} U");
    }
}

#[test]
fn bad_input_is_an_error_and_the_decoder_keeps_working() {
    let mut decoder = Av1Decoder::new().unwrap();
    assert!(matches!(
        decoder.send_data(&[0xde, 0xad, 0xbe, 0xef, 1, 2, 3], 5),
        Err(DecodeError::Decode(_))
    ));
    assert!(matches!(decoder.get_frame(), Err(DecodeError::NoFrame)));
    // the same decoder decodes a real clip afterwards
    let frames = decoder.decode_all(&ivf("av1_aomenc_testsrc2.ivf")).unwrap();
    assert_eq!(frames.len(), 12);
}

#[test]
fn a_truncated_clip_is_an_error() {
    let data = ivf("av1_aomenc_testsrc2.ivf");
    let mut decoder = Av1Decoder::new().unwrap();
    assert!(decoder.decode_all(&data[..data.len() / 2]).is_err());
}

#[test]
fn film_grain_is_applied_or_left_out_as_asked() {
    // a clip with film grain: the two settings give different luma on every shown frame
    let grain = ivf("av1_aomenc_filmgrain.ivf");
    let with = Av1Decoder::new_with_apply_grain(true)
        .unwrap()
        .decode_all(&grain)
        .unwrap();
    let without = Av1Decoder::new_with_apply_grain(false)
        .unwrap()
        .decode_all(&grain)
        .unwrap();
    assert_eq!((with.len(), without.len()), (10, 10));
    assert!(with
        .iter()
        .zip(&without)
        .all(|(a, b)| a.y_plane != b.y_plane));
    // and a clip without grain is not touched by the setting
    let plain = ivf("av1_aomenc_testsrc2.ivf");
    let a = Av1Decoder::new_with_apply_grain(true)
        .unwrap()
        .decode_all(&plain)
        .unwrap();
    let b = Av1Decoder::new_with_apply_grain(false)
        .unwrap()
        .decode_all(&plain)
        .unwrap();
    assert!(a.iter().zip(&b).all(|(x, y)| x.y_plane == y.y_plane));
}

/// #666: a clip cut inside a frame is an error on the streaming path too, as it is for
/// `decode_all` -- it used to come back `Ok` with just the frames before the cut.
#[test]
fn decode_from_file_reports_a_clip_cut_inside_a_frame_as_an_error() {
    let full = ivf("av1_aomenc_testsrc2.ivf");
    let dir = TempDir::new_in(".").unwrap();
    for cut in [33, 100, 9000, full.len() / 2, full.len() - 1] {
        let path = dir.path().join(format!("cut{cut}.ivf"));
        std::fs::write(&path, &full[..cut]).unwrap();
        let result = Av1Decoder::new().unwrap().decode_from_file(&path);
        assert!(
            result.is_err(),
            "a {cut}-byte prefix of {} decoded to {} frames",
            full.len(),
            result.map(|f| f.len()).unwrap_or(0)
        );
    }
}

/// The aomenc clip with a padding OBU of `pad` bytes (header and size field included, 3 to 129)
/// at the end of packet 0, so every later packet header moves by `pad`.
fn padded_clip(pad: usize) -> Vec<u8> {
    let full = ivf("av1_aomenc_testsrc2.ivf");
    let mut packets = packets(&full);
    // OBU_PADDING (type 15) with a size field, then `pad - 2` payload bytes.
    packets[0].extend([15 << 3 | 0b010, (pad - 2) as u8]);
    packets[0].extend(vec![0xAB; pad - 2]);
    let mut data = full[..32].to_vec();
    for (i, p) in packets.iter().enumerate() {
        data.extend((p.len() as u32).to_le_bytes());
        data.extend((i as u64).to_le_bytes());
        data.extend(p);
    }
    data
}

/// #939: `decode_from_file` reads through a 16 KB `BufReader`; a packet header that straddles
/// the end of its buffer came back as a short read, which was taken for the end of the file, so
/// the decode stopped there and returned the frames before it as a complete success. Packet 10
/// of the padded clip starts 5 bytes before byte 16384 (pad 34) or 16416 (pad 66, the buffer
/// boundary once the reader seeks to the packets): all 12 frames decode, as `decode_all` gives.
#[test]
fn decode_from_file_reads_a_packet_header_across_the_read_buffer_boundary() {
    let dir = TempDir::new_in(".").unwrap();
    let clean = Av1Decoder::new()
        .unwrap()
        .decode_all(&ivf("av1_aomenc_testsrc2.ivf"))
        .unwrap();
    for pad in [3, 34, 37, 66, 69] {
        let data = padded_clip(pad);
        let path = dir.path().join(format!("pad{pad}.ivf"));
        std::fs::write(&path, &data).unwrap();
        let streamed = Av1Decoder::new().unwrap().decode_from_file(&path).unwrap();
        let in_memory = Av1Decoder::new().unwrap().decode_all(&data).unwrap();
        assert_eq!(streamed.len(), 12, "pad {pad}");
        for ((a, b), c) in streamed.iter().zip(&in_memory).zip(&clean) {
            assert_eq!(a.y_plane, b.y_plane, "pad {pad}");
            assert_eq!(a.y_plane, c.y_plane, "pad {pad}");
        }
    }
}

/// #939: `decode_from_file` and `decode_all` give the same result for the same bytes: cut at
/// every byte around each packet header and inside the last packets, a zero-size packet
/// (FFmpeg's demuxer reads past it; dav1d's `send_data` refuses the empty data, so it is the
/// failure of that packet instead of a silent end of the stream), and a garbage size.
#[test]
fn decode_from_file_and_decode_all_agree_on_cut_and_odd_files() {
    let full = ivf("av1_aomenc_testsrc2.ivf");
    let dir = TempDir::new_in(".").unwrap();
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    for cut in (17289 - 13..=17289 + 13).chain([full.len() - 1, 9957 + 3, 32 + 7]) {
        files.push((format!("cut{cut}"), full[..cut].to_vec()));
    }
    let zero = 0u32.to_le_bytes().into_iter().chain(5u64.to_le_bytes());
    let mut zero_mid = full[..9957].to_vec();
    zero_mid.extend(zero.clone());
    zero_mid.extend(&full[9957..]);
    files.push(("zero_mid".into(), zero_mid));
    let mut zero_end = full.clone();
    zero_end.extend(zero);
    files.push(("zero_end".into(), zero_end));
    let mut garbage = full.clone();
    garbage.extend(u32::MAX.to_le_bytes());
    garbage.extend([0; 8]);
    files.push(("garbage".into(), garbage));
    for (name, data) in &files {
        let path = dir.path().join(format!("{name}.ivf"));
        std::fs::write(&path, data).unwrap();
        let streamed = Av1Decoder::new().unwrap().decode_from_file(&path);
        let in_memory = Av1Decoder::new().unwrap().decode_all(data);
        let message = |r: &Result<Vec<DecodedFrame>, DecodeError>| match r {
            Ok(frames) => format!("ok {}", frames.len()),
            Err(e) => e.to_string(),
        };
        assert_eq!(message(&streamed), message(&in_memory), "{name}");
        // A cut exactly between two packets is a shorter clip; every other file here is reported,
        // none is a quiet success.
        if name == "cut17289" {
            assert_eq!(message(&streamed), "ok 11");
        } else {
            assert!(streamed.is_err(), "{name}: {}", message(&streamed));
        }
    }
    let zero_mid = &files.iter().find(|(n, _)| n == "zero_mid").unwrap().1;
    let report = Av1Decoder::new()
        .unwrap()
        .decode_ivf_report(zero_mid)
        .unwrap();
    assert_eq!(report.failures.len(), 1);
    assert_eq!(report.failures[0].packet, Some(2));
    assert_eq!(
        report.frames.len(),
        12,
        "the packets after the empty one decode"
    );
}

/// #843: a packet dav1d refuses is the error of `decode_from_file` and of `decode_all`, naming
/// the packet; it used to come back `Ok` with the pictures that happened to decode.
/// `decode_ivf_report` keeps those pictures, the three before the bad packet unchanged.
#[test]
fn a_refused_packet_is_the_error_of_a_whole_stream_decode() {
    let full = ivf("av1_aomenc_testsrc2.ivf");
    let packets = packets(&full);
    let start = 32 + packets[..3].iter().map(|p| 12 + p.len()).sum::<usize>() + 12;
    let mut corrupt = full.clone();
    for b in corrupt[start..start + packets[3].len()]
        .iter_mut()
        .skip(4)
        .step_by(3)
    {
        *b ^= 0xA5;
    }
    let dir = TempDir::new_in(".").unwrap();
    let path = dir.path().join("corrupt.ivf");
    std::fs::write(&path, &corrupt).unwrap();
    for result in [
        Av1Decoder::new().unwrap().decode_from_file(&path),
        Av1Decoder::new().unwrap().decode_all(&corrupt),
    ] {
        let err = result.map(|f| f.len()).unwrap_err().to_string();
        assert!(err.starts_with("Decode failed: packet 3 (ts="), "{err}");
    }
    let report = Av1Decoder::new()
        .unwrap()
        .decode_ivf_report(&corrupt)
        .unwrap();
    let clean = Av1Decoder::new().unwrap().decode_all(&full).unwrap();
    assert_eq!(report.failures[0].packet, Some(3));
    assert!(report.frames.len() >= 3);
    for (got, want) in report.frames.iter().zip(&clean).take(3) {
        assert_eq!(got.y_plane, want.y_plane);
    }
}

/// #928: the clip cut inside its last payload, and with a garbage packet size after its last
/// packet. `decode_ivf_report` decodes every whole packet (pictures identical to the clean
/// decode's) and lists the cut as one failure at its packet index, without a timestamp; it used
/// to fail the whole call. `decode_all` stays all-or-nothing and names the packet.
#[test]
fn a_cut_or_garbage_packet_size_is_one_failure_after_the_whole_packets() {
    let full = ivf("av1_aomenc_testsrc2.ivf");
    let n = packets(&full).len();
    let clean = Av1Decoder::new().unwrap().decode_all(&full).unwrap();
    let mut garbage = full.clone();
    garbage.extend(0xF000_0000u32.to_le_bytes());
    garbage.extend([0u8; 20]);
    for (what, data, cut_packet, needle) in [
        (
            "cut",
            &full[..full.len() - 1],
            n - 1,
            "payload bytes, packet dropped",
        ),
        ("garbage", &garbage[..], n, "exceeds the maximum"),
    ] {
        let report = Av1Decoder::new().unwrap().decode_ivf_report(data).unwrap();
        let [failure] = &report.failures[..] else {
            panic!("{what}: {:?}", report.failures);
        };
        assert_eq!(
            (failure.packet, failure.timestamp),
            (Some(cut_packet), None)
        );
        assert!(
            failure.error.to_string().contains(needle),
            "{what}: {}",
            failure.error
        );
        assert_eq!(
            report.frames.len(),
            cut_packet,
            "{what}: one picture per whole packet"
        );
        for (got, want) in report.frames.iter().zip(&clean) {
            assert_eq!(got.y_plane, want.y_plane, "{what}");
        }
        let err = Av1Decoder::new()
            .unwrap()
            .decode_all(data)
            .unwrap_err()
            .to_string();
        assert!(
            err.starts_with(&format!(
                "Decode failed: packet {cut_packet}: Decode failed: IVF packet {cut_packet} at byte "
            )),
            "{what}: {err}"
        );
        assert!(
            err.ends_with(&format!("({cut_packet} frame(s) decoded, 1 failure(s))")),
            "{what}: {err}"
        );
    }
}

#[test]
fn decode_from_file_reads_a_file_below_the_working_directory_and_refuses_others() {
    // tests run with the crate directory as working directory
    let dir = TempDir::new_in(".").unwrap();
    let path = dir.path().join("clip.ivf");
    std::fs::write(&path, ivf("av1_aomenc_testsrc2.ivf")).unwrap();
    let frames = Av1Decoder::new().unwrap().decode_from_file(&path).unwrap();
    assert_eq!(frames.len(), 12);

    // a file outside the working directory
    let outside = format!(
        "{}/../../test_data/av1_aomenc_testsrc2.ivf",
        env!("CARGO_MANIFEST_DIR")
    );
    match Av1Decoder::new().unwrap().decode_from_file(&outside) {
        Err(DecodeError::Decode(m)) => assert!(m.contains("outside working directory"), "{m}"),
        other => panic!("{:?}", other.map(|f| f.len())),
    }
    // a file that does not exist
    match Av1Decoder::new()
        .unwrap()
        .decode_from_file("no_such_clip.ivf")
    {
        Err(DecodeError::Decode(m)) => assert!(m.contains("Invalid path"), "{m}"),
        other => panic!("{:?}", other.map(|f| f.len())),
    }
}

#[test]
fn validate_frame_rejects_frames_that_cannot_be_right() {
    let good = Av1Decoder::new()
        .unwrap()
        .decode_all(&ivf("av1_aomenc_testsrc2.ivf"))
        .unwrap()
        .remove(0);
    assert!(validate_frame(&good).is_ok());

    let mut zero_width = good.clone();
    zero_width.width = 0;
    assert!(validate_frame(&zero_width).is_err());

    let mut zero_height = good.clone();
    zero_height.height = 0;
    assert!(validate_frame(&zero_height).is_err());

    let mut short_plane = good.clone();
    short_plane.y_plane = vec![0u8; 10].into_boxed_slice().into();
    assert!(validate_frame(&short_plane).is_err());
}

#[test]
fn validate_frame_sizes_planes_by_bit_depth() {
    let good = Av1Decoder::new()
        .unwrap()
        .decode_all(&ivf("av1_aomenc_testsrc2.ivf"))
        .unwrap()
        .remove(0);
    assert_eq!(good.bit_depth, 8);

    // 10-bit planes hold two bytes per sample: the same frame with doubled planes is valid.
    let double = |p: &[u8]| -> std::sync::Arc<[u8]> { vec![0u8; p.len() * 2].into() };
    let mut ten = good.clone();
    ten.bit_depth = 10;
    ten.y_plane = double(&good.y_plane);
    ten.u_plane = good.u_plane.as_deref().map(double);
    ten.v_plane = good.v_plane.as_deref().map(double);
    assert!(validate_frame(&ten).is_ok());

    // ... and 8-bit-sized planes labelled 10-bit are now the wrong size.
    let mut short = good.clone();
    short.bit_depth = 10;
    assert!(validate_frame(&short).is_err());

    // ... and 10-bit-sized planes labelled 8-bit are too long.
    let mut long = ten.clone();
    long.bit_depth = 8;
    assert!(validate_frame(&long).is_err());
}

bitvue_test_alloc::install!();

/// What dav1d reports at the end of a stream (measured, #657, #823): a clean clip drains to
/// EAGAIN only, so `drain_decoder_frames` is `Ok`; a corrupt packet is refused by `send_data`
/// (with `max_frame_delay = 1` the error does not wait for the drain), so the drain is `Ok` too,
/// keeping the frames of the good packets.
#[test]
fn draining_a_clean_clip_gives_every_frame_and_a_corrupt_packet_costs_only_its_own() {
    let data = ivf("av1_aomenc_testsrc2.ivf");
    let packets = packets(&data);

    let mut decoder = Av1Decoder::new().unwrap();
    let mut frames = Vec::new();
    for (i, packet) in packets.iter().enumerate() {
        decoder.send_data(packet, i as i64).unwrap();
        drain(&mut decoder, &mut frames);
    }
    decoder.drain_decoder_frames(&mut frames).unwrap();
    assert_eq!(frames.len(), 12);

    // garble the middle of packet 3: dav1d answers it with errors, not a frame
    let mut decoder = Av1Decoder::new().unwrap();
    let mut frames = Vec::new();
    for (i, packet) in packets.iter().enumerate() {
        let mut packet = packet.clone();
        if i == 3 {
            for b in packet.iter_mut().skip(4).step_by(3) {
                *b ^= 0xA5;
            }
        }
        let _ = decoder.send_data(&packet, i as i64);
        drain(&mut decoder, &mut frames);
    }
    decoder.drain_decoder_frames(&mut frames).unwrap();
    assert!(
        frames.len() >= 3 && frames.len() < 12,
        "{} frames",
        frames.len()
    );
}
