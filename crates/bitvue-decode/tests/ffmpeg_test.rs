//! The FFmpeg-backed decoders (H.264, H.265, VP9) on real clips. Only built with
//! `--features ffmpeg`, which needs FFmpeg's libraries; CI does not build that feature today.
//! (This file used to hold ten tests that defined their own structs and asserted on literals they
//! had just written, and ran in every build, #386.)

#![cfg(feature = "ffmpeg")]

use bitvue_decode::annex_b::{split_access_units, AnnexBCodec};
use bitvue_decode::decoder::{validate_frame, ChromaFormat};
use bitvue_decode::traits::{Codec, Decoder, DecoderFactory};
use bitvue_decode::{H264Decoder, HevcDecoder, Vp9Decoder};

fn clip(name: &str) -> Vec<u8> {
    std::fs::read(format!(
        "{}/../../test_data/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap_or_else(|e| panic!("test_data/{name}: {e}"))
}

#[test]
fn each_decoder_reports_its_codec_and_capabilities() {
    let decoders: [(Box<dyn Decoder>, Codec); 3] = [
        (Box::new(H264Decoder::new().unwrap()), Codec::Avc),
        (Box::new(HevcDecoder::new().unwrap()), Codec::Hevc),
        (Box::new(Vp9Decoder::new().unwrap()), Codec::Vp9),
    ];
    for (decoder, codec) in decoders {
        assert_eq!(decoder.codec_type(), codec);
        let caps = decoder.capabilities();
        assert_eq!(caps.codec, codec);
        assert!(caps.supported_bit_depths.contains(&8), "{codec}");
        assert!(caps.max_width >= 1920 && caps.max_height >= 1080, "{codec}");
    }
}

#[test]
fn the_factory_builds_the_ffmpeg_decoders() {
    for codec in [Codec::Avc, Codec::Hevc, Codec::Vp9] {
        assert_eq!(DecoderFactory::create(codec).unwrap().codec_type(), codec);
        assert!(DecoderFactory::available_codecs().contains(&codec));
    }
}

#[test]
fn vp9_packets_decode_to_every_frame_of_the_clip() {
    // ffprobe: 60 frames, 352x288
    let data = clip("sample_vp9.ivf");
    let mut decoder = Vp9Decoder::new().unwrap();
    let (mut pos, mut frames) = (32usize, Vec::new());
    while pos + 12 <= data.len() {
        let size = u32::from_le_bytes(data[pos..pos + 4].try_into().unwrap()) as usize;
        decoder
            .send_data(&data[pos + 12..pos + 12 + size], None)
            .unwrap();
        while let Ok(f) = decoder.get_frame() {
            frames.push(f);
        }
        pos += 12 + size;
    }
    decoder.flush();
    while let Ok(f) = decoder.get_frame() {
        frames.push(f);
    }
    assert_eq!(frames.len(), 60);
    for (i, f) in frames.iter().enumerate() {
        assert_eq!((f.width, f.height, f.bit_depth), (352, 288, 8), "frame {i}");
        assert_eq!(f.chroma_format, ChromaFormat::Yuv420, "frame {i}");
        validate_frame(f).unwrap_or_else(|e| panic!("frame {i}: {e}"));
    }
}

/// A raw Annex B stream sent whole decodes every picture, in order (#402): the decoders split it
/// into access units, because libavcodec takes one packet to be one picture.
#[test]
fn h264_and_hevc_streams_decode_every_picture() {
    let cases: [(&str, usize, Box<dyn Decoder>); 3] = [
        ("avc_test.h264", 30, Box::new(H264Decoder::new().unwrap())),
        ("hevc_test.hevc", 30, Box::new(HevcDecoder::new().unwrap())),
        ("sample_h264.264", 60, Box::new(H264Decoder::new().unwrap())),
    ];
    for (file, pictures, mut decoder) in cases {
        let mut frames = decoder.decode_all(&clip(file)).unwrap();
        decoder.flush();
        frames.extend(decoder.collect_frames().unwrap());
        assert_eq!(frames.len(), pictures, "{file}");
        let (w, h) = (frames[0].width, frames[0].height);
        for (i, frame) in frames.iter().enumerate() {
            assert_eq!(
                (frame.width, frame.height, frame.bit_depth),
                (w, h, 8),
                "{file} #{i}"
            );
            assert_eq!(frame.chroma_format, ChromaFormat::Yuv420, "{file} #{i}");
            validate_frame(frame).unwrap_or_else(|e| panic!("{file} #{i}: {e}"));
        }
        // A bare Annex B stream carries no times: frames are numbered in display order (#415).
        let stamps: Vec<i64> = frames.iter().map(|f| f.timestamp).collect();
        assert_eq!(stamps, (0..pictures as i64).collect::<Vec<_>>(), "{file}");
    }
}

#[test]
fn timestamps_sent_with_the_data_each_come_back_once() {
    // sample_h264.264 has B-frames, so frames leave in a different order than they were sent and
    // each keeps the time of the packet it was decoded from, as a container's times would.
    let data = clip("sample_h264.264");
    let mut decoder = H264Decoder::new().unwrap();
    let mut frames = Vec::new();
    for (i, unit) in split_access_units(AnnexBCodec::H264, &data)
        .into_iter()
        .enumerate()
    {
        decoder.send_data(unit, Some(1000 + 10 * i as i64)).unwrap();
        frames.extend(decoder.collect_frames().unwrap());
    }
    decoder.flush();
    frames.extend(decoder.collect_frames().unwrap());
    let mut stamps: Vec<i64> = frames.iter().map(|f| f.timestamp).collect();
    assert_ne!(
        stamps,
        stamps
            .iter()
            .copied()
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>(),
        "the clip reorders pictures, so output order is not send order"
    );
    stamps.sort_unstable();
    assert_eq!(stamps, (0..60).map(|i| 1000 + 10 * i).collect::<Vec<i64>>());
}

#[test]
fn garbage_is_not_a_panic_and_a_reset_decoder_works_again() {
    let mut decoder = Vp9Decoder::new().unwrap();
    let _ = decoder.send_data(&[0xde, 0xad, 0xbe, 0xef, 1, 2, 3, 4, 5, 6], None);
    decoder.reset().unwrap();
    let data = clip("sample_vp9.ivf");
    let size = u32::from_le_bytes(data[32..36].try_into().unwrap()) as usize;
    decoder.send_data(&data[44..44 + size], None).unwrap();
    decoder.flush();
    assert!(
        decoder.get_frame().is_ok(),
        "the first key frame decodes after a reset"
    );
}

bitvue_test_alloc::install!();

fn fnv1a(bytes: impl IntoIterator<Item = u8>) -> u64 {
    bytes.into_iter().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

/// A picture FFmpeg hands out in another format than 4:2:0 8-bit goes through the converter
/// (#844), whose planes have rows padded to a 32-byte multiple: they come out packed, `width`
/// luma and `ceil(width / 2)` chroma samples a row and `ceil(height / 2)` chroma rows, as the
/// 4:2:0 path does; they used to keep the padding (34x18: a 1152-byte luma plane of 64-byte
/// rows, no frame passed `validate_frame`). Self-encoded with x264 (4:2:2, an odd-sized 4:4:4
/// and a 10-bit 4:2:0). The luma of the 8-bit clips is FFmpeg's own decode, the FNV-1a 64 of the
/// three Y planes of `ffmpeg -i <clip> -f rawvideo -pix_fmt <source format>`.
#[test]
fn converted_pictures_have_packed_planes() {
    let cases = [
        (
            "avc_x264_34x18_422.h264",
            34usize,
            18usize,
            Some(0x3f90_dc38_ba22_61c1u64),
        ),
        (
            "avc_x264_33x17_444.h264",
            33,
            17,
            Some(0xda81_cb27_abca_0c48),
        ),
        ("avc_x264_34x18_420_10bit.h264", 34, 18, None),
    ];
    for (file, w, h, luma_hash) in cases {
        let mut decoder = H264Decoder::new().unwrap();
        let mut frames = decoder.decode_all(&clip(file)).unwrap();
        decoder.flush();
        frames.extend(decoder.collect_frames().unwrap());
        assert_eq!(frames.len(), 3, "{file}");
        let (cw, ch) = ChromaFormat::Yuv420.plane_dims(w, h);
        for (i, f) in frames.iter().enumerate() {
            let case = format!("{file} #{i}");
            assert_eq!(
                (f.width, f.height, f.bit_depth),
                (w as u32, h as u32, 8),
                "{case}"
            );
            assert_eq!(f.chroma_format, ChromaFormat::Yuv420, "{case}");
            assert_eq!(f.y_plane.len(), w * h, "{case}");
            assert_eq!(f.u_plane.as_ref().unwrap().len(), cw * ch, "{case}");
            assert_eq!(f.v_plane.as_ref().unwrap().len(), cw * ch, "{case}");
            validate_frame(f).unwrap_or_else(|e| panic!("{case}: {e}"));
            assert_eq!(bitvue_decode::yuv_to_rgb(f).len(), w * h * 3, "{case}");
        }
        if let Some(hash) = luma_hash {
            let luma = frames.iter().flat_map(|f| f.y_plane.iter().copied());
            assert_eq!(fnv1a(luma), hash, "{file}");
        }
    }
}

/// The clips the converter handles, with x264's display order I B P (decode order I P B).
const CONVERTED: [&str; 3] = [
    "avc_x264_34x18_422.h264",
    "avc_x264_33x17_444.h264",
    "avc_x264_34x18_420_10bit.h264",
];

/// A converted picture keeps the source picture's type and time (#873): they used to be read
/// from the converter's output, which carries neither, so every picture was `Inter` and a caller's
/// timestamps came back as the last one sent. Types as ffprobe reports them (`key_frame`,
/// `pict_type`), the same as the native 4:2:0 path gives; times both as numbered by the decoder
/// (no times sent) and as sent with each access unit, which the B picture comes out of order.
#[test]
fn converted_pictures_keep_the_source_type_and_time() {
    use bitvue_decode::decoder::FrameType::{Inter, Key};
    for file in CONVERTED {
        let mut decoder = H264Decoder::new().unwrap();
        let mut frames = decoder.decode_all(&clip(file)).unwrap();
        decoder.flush();
        frames.extend(decoder.collect_frames().unwrap());
        let types: Vec<_> = frames.iter().map(|f| f.frame_type).collect();
        assert_eq!(types, vec![Some(Key), Some(Inter), Some(Inter)], "{file}");
        let stamps: Vec<i64> = frames.iter().map(|f| f.timestamp).collect();
        assert_eq!(stamps, vec![0, 1, 2], "{file}: numbered in display order");

        let mut decoder = H264Decoder::new().unwrap();
        let mut frames = Vec::new();
        for (i, unit) in split_access_units(AnnexBCodec::H264, &clip(file))
            .into_iter()
            .enumerate()
        {
            decoder.send_data(unit, Some(1000 + 10 * i as i64)).unwrap();
            while let Ok(f) = decoder.get_frame() {
                frames.push(f);
            }
        }
        decoder.flush();
        while let Ok(f) = decoder.get_frame() {
            frames.push(f);
        }
        let stamps: Vec<i64> = frames.iter().map(|f| f.timestamp).collect();
        // display order I B P: the B picture was the third access unit sent
        assert_eq!(stamps, vec![1000, 1020, 1010], "{file}: the times sent");
        let types: Vec<_> = frames.iter().map(|f| f.frame_type).collect();
        assert_eq!(types, vec![Some(Key), Some(Inter), Some(Inter)], "{file}");
    }
}
