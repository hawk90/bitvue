//! NAL unit types of real H.266 streams against FFmpeg (#968).
//!
//! The expected lists are FFmpeg 9.1's `trace_headers` output, one `type/temporal_id_plus1` pair
//! per NAL unit in stream order (every clip has `nuh_layer_id` 0 throughout):
//!
//! ```text
//! ffmpeg -v info -f vvc -i <clip> -c copy -bsf:v trace_headers -f null - 2>&1
//!   # the nal_unit_type / nuh_temporal_id_plus1 lines after each "Packet:" line
//! ffprobe -v error -show_frames -show_entries frame=pict_type,key_frame -of csv=p=0 <clip>
//! ```
//!
//! Frame and key frame counts are ffprobe's; PPS sizes are trace_headers'
//! `pps_pic_width_in_luma_samples` / `pps_pic_height_in_luma_samples`. The clips are
//! self-encoded with vvenc 1.14 (`test_data/README.md`).

use bitvue_vvc::{parse_nal_units, parse_pps, parse_sps, parse_vvc, parse_vvc_quick, NalUnitType};

struct Clip {
    name: &'static str,
    data: &'static [u8],
    /// FFmpeg trace_headers: `nal_unit_type/nuh_temporal_id_plus1` per NAL unit.
    nal_units: &'static str,
    /// ffprobe -show_frames: frames, key frames.
    frames: usize,
    key_frames: usize,
    /// trace_headers: PPS luma size.
    pps_size: (u32, u32),
}

const CLIPS: [Clip; 3] = [
    Clip {
        name: "vvc_vvenc_64x64_cra_rasl.266",
        data: include_bytes!("../../../test_data/vvc_vvenc_64x64_cra_rasl.266"),
        nal_units:
            "20/1 15/1 16/1 7/1 24/1 20/3 2/3 24/3 20/4 2/4 24/4 20/5 2/5 24/5 20/6 2/6 24/6 \
            20/6 2/6 24/6 20/5 2/5 24/5 20/6 2/6 24/6 20/6 2/6 24/6 20/4 2/4 24/4 20/5 2/5 24/5 \
            20/6 2/6 24/6 20/6 2/6 24/6 20/5 2/5 24/5 20/6 2/6 24/6 20/6 2/6 24/6 20/1 15/1 16/1 \
            9/1 24/1 20/3 3/3 24/3 20/4 3/4 24/4 20/5 3/5 24/5 20/6 3/6 24/6 20/6 3/6 24/6 20/5 \
            3/5 24/5 20/6 3/6 24/6 20/6 3/6 24/6 20/4 3/4 24/4 20/5 3/5 24/5 20/6 3/6 24/6 20/6 \
            3/6 24/6 20/5 3/5 24/5 20/6 3/6 24/6 20/6 3/6 24/6 20/5 1/5 24/5 20/6 1/6 24/6",
        frames: 34,
        key_frames: 2,
        pps_size: (64, 64),
    },
    Clip {
        name: "vvc_vvenc_64x64_lowdelay.266",
        data: include_bytes!("../../../test_data/vvc_vvenc_64x64_lowdelay.266"),
        nal_units: "15/1 16/1 8/1 0/1 0/1 0/1 0/1 0/1 0/1 0/1 0/1 0/1",
        frames: 10,
        key_frames: 1,
        pps_size: (64, 64),
    },
    Clip {
        name: "sample_176x144_9f_10bit.266",
        data: include_bytes!("../../bitvue-decode/tests/fixtures/vvc/sample_176x144_9f_10bit.266"),
        nal_units: "15/1 16/1 17/1 7/1 2/4 2/5 2/6 2/6 2/5 2/6 2/6 1/6",
        frames: 9,
        key_frames: 1,
        pps_size: (176, 144),
    },
];

fn expected(clip: &Clip) -> Vec<(u8, u8)> {
    clip.nal_units
        .split_whitespace()
        .map(|pair| {
            let (ty, tid) = pair.split_once('/').unwrap();
            (ty.parse().unwrap(), tid.parse().unwrap())
        })
        .collect()
}

/// Every NAL unit of every clip has FFmpeg's type, layer and temporal id.
#[test]
fn nal_unit_types_match_ffmpeg_trace_headers() {
    for clip in &CLIPS {
        let units = parse_nal_units(clip.data).unwrap();
        let got: Vec<(u8, u8)> = units
            .iter()
            .map(|n| (n.header.nal_unit_type as u8, n.header.nuh_temporal_id_plus1))
            .collect();
        assert_eq!(got, expected(clip), "{}", clip.name);
        assert!(
            units.iter().all(|n| n.header.nuh_layer_id == 0),
            "{}",
            clip.name
        );
    }
}

/// Frame counts and random access points against ffprobe; the parameter sets reach their
/// parsers (before #968 the SPS went nowhere, VPS_NUT, and the PPS to the SPS parser).
#[test]
fn stream_summary_matches_ffprobe() {
    for clip in &CLIPS {
        let want = expected(clip);
        let count = |ty: NalUnitType| want.iter().filter(|(t, _)| *t == ty as u8).count();

        let stream = parse_vvc(clip.data).unwrap();
        assert_eq!(stream.frame_count(), clip.frames, "{}", clip.name);
        assert_eq!(stream.irap_frames().len(), clip.key_frames, "{}", clip.name);
        assert_eq!(stream.gdr_frames().len(), 0, "{}", clip.name);
        assert_eq!(
            stream.idr_frames().len(),
            count(NalUnitType::IdrWRadl) + count(NalUnitType::IdrNLp),
            "{}",
            clip.name
        );
        let pps = stream.get_pps(0).expect(clip.name);
        assert_eq!(pps.pps_seq_parameter_set_id, 0, "{}", clip.name);
        assert_eq!(
            (
                pps.pps_pic_width_in_luma_samples,
                pps.pps_pic_height_in_luma_samples
            ),
            clip.pps_size,
            "{}",
            clip.name
        );
        assert_eq!(stream.pps_map.len(), 1, "{}", clip.name);

        let quick = parse_vvc_quick(clip.data).unwrap();
        assert_eq!(quick.nal_count, want.len(), "{}", clip.name);
        assert_eq!(quick.sps_count, count(NalUnitType::SpsNut), "{}", clip.name);
        assert_eq!(quick.pps_count, count(NalUnitType::PpsNut), "{}", clip.name);
        assert_eq!(quick.frame_count, clip.frames, "{}", clip.name);
        assert_eq!(quick.idr_count, stream.idr_frames().len(), "{}", clip.name);
        assert_eq!(quick.gdr_count, 0, "{}", clip.name);
    }
}

/// The clip cut at every byte up to the end of its first VCL NAL unit (all the parameter sets
/// before it): no panic, every NAL unit whose 2-byte header is inside the cut keeps its type
/// and offset, and none past the cut appears.
#[test]
fn truncated_at_every_byte_of_the_parameter_sets() {
    for clip in &CLIPS {
        let full = parse_nal_units(clip.data).unwrap();
        let first_vcl = full.iter().position(|n| n.is_vcl()).unwrap();
        let end = (full[first_vcl].offset + full[first_vcl].size) as usize;
        for cut in 0..=end {
            let data = &clip.data[..cut];
            let units = parse_nal_units(data).unwrap();
            let want: Vec<(u64, NalUnitType)> = full
                .iter()
                .filter(|n| n.offset as usize + 2 <= cut)
                .map(|n| (n.offset, n.nal_type()))
                .collect();
            let got: Vec<(u64, NalUnitType)> =
                units.iter().map(|n| (n.offset, n.nal_type())).collect();
            assert_eq!(got, want, "{} cut at {cut}", clip.name);
            assert!(units.iter().all(|n| (n.offset + n.size) as usize <= cut));
            let stream = parse_vvc(data).unwrap();
            let quick = parse_vvc_quick(data).unwrap();
            assert_eq!(quick.nal_count, stream.nal_units.len());
            assert_eq!(quick.frame_count, stream.frame_count());
        }
    }
}

/// SPS and PPS payloads cut at every byte: no panic, and once a prefix parses it keeps
/// parsing to the same ids (no value read from past the end of the data).
#[test]
fn parameter_set_payloads_truncated_at_every_byte() {
    for clip in &CLIPS {
        let full = parse_nal_units(clip.data).unwrap();
        let sps = full
            .iter()
            .find(|n| n.nal_type() == NalUnitType::SpsNut)
            .unwrap();
        let pps = full
            .iter()
            .find(|n| n.nal_type() == NalUnitType::PpsNut)
            .unwrap();

        let whole = parse_pps(&pps.payload).unwrap();
        let mut parsed_before = false;
        for cut in 0..=pps.payload.len() {
            match parse_pps(&pps.payload[..cut]) {
                Ok(p) => {
                    parsed_before = true;
                    assert_eq!(p.pps_pic_parameter_set_id, whole.pps_pic_parameter_set_id);
                    assert_eq!(p.pps_seq_parameter_set_id, whole.pps_seq_parameter_set_id);
                    assert_eq!(p.pps_pic_width_in_luma_samples, clip.pps_size.0);
                    assert_eq!(p.pps_pic_height_in_luma_samples, clip.pps_size.1);
                }
                Err(_) => assert!(!parsed_before, "{} PPS cut at {cut}", clip.name),
            }
        }

        let whole = parse_sps(&sps.payload)
            .map(|s| s.sps_seq_parameter_set_id)
            .ok();
        let mut parsed_before = false;
        for cut in 0..=sps.payload.len() {
            match parse_sps(&sps.payload[..cut]) {
                Ok(s) => {
                    parsed_before = true;
                    assert_eq!(Some(s.sps_seq_parameter_set_id), whole, "{}", clip.name);
                }
                Err(_) => assert!(!parsed_before, "{} SPS cut at {cut}", clip.name),
            }
        }
    }
}

/// One NAL unit of each of the 32 types (`00 00 00 01 | 00 | type << 3 | 1 | 80`, the stream whose
/// FFmpeg names `nal.rs` checks): no vvenc clip has OPI, DCI, VPS, GDR, PH, EOS, EOB or the
/// reserved types, so the stream counts come from Table 5 (VCL 0..=11, IDR 7-8, CRA 9, GDR 10).
#[test]
fn one_nal_unit_of_every_type() {
    let mut data = Vec::new();
    for ty in 0..32u8 {
        data.extend_from_slice(&[0, 0, 0, 1, 0x00, (ty << 3) | 1, 0x80]);
    }
    let stream = parse_vvc(&data).unwrap();
    let types: Vec<u8> = stream
        .nal_units
        .iter()
        .map(|n| n.nal_type() as u8)
        .collect();
    assert_eq!(types, (0..32).collect::<Vec<u8>>());
    assert_eq!(stream.frame_count(), 12);
    assert_eq!(stream.idr_frames().len(), 2);
    assert_eq!(stream.irap_frames().len(), 3);
    assert_eq!(stream.gdr_frames().len(), 1);
    // the one-byte SPS / PPS bodies do not parse
    assert!(stream.sps_map.is_empty() && stream.pps_map.is_empty());

    let quick = parse_vvc_quick(&data).unwrap();
    assert_eq!(quick.nal_count, 32);
    assert_eq!(
        (
            quick.sps_count,
            quick.pps_count,
            quick.idr_count,
            quick.gdr_count
        ),
        (1, 1, 2, 1)
    );
    assert_eq!(quick.frame_count, 12);
    assert_eq!(quick.width, None);
}

/// MSB-first bit writer for hand-built RBSPs.
#[derive(Default)]
struct Bits(Vec<bool>);

impl Bits {
    fn u(&mut self, n: u32, v: u64) -> &mut Self {
        for i in (0..n).rev() {
            self.0.push((v >> i) & 1 == 1);
        }
        self
    }
    fn ue(&mut self, v: u64) -> &mut Self {
        let len = 64 - (v + 1).leading_zeros();
        self.u(len - 1, 0).u(len, v + 1)
    }
    fn se(&mut self, v: i64) -> &mut Self {
        self.ue(if v > 0 {
            2 * v as u64 - 1
        } else {
            (-2 * v) as u64
        })
    }
    fn rbsp(&mut self) -> Vec<u8> {
        self.u(1, 1);
        while !self.0.len().is_multiple_of(8) {
            self.0.push(false);
        }
        self.0
            .chunks(8)
            .map(|c| c.iter().fold(0u8, |b, &bit| (b << 1) | bit as u8))
            .collect()
    }
}

/// PPS (H.266 7.3.2.5) with a conformance window and an explicit scaling window: the four
/// ue(v) and four se(v) offsets are consumed, so the flags after them read right and the PPS
/// ends at its rbsp_stop_one_bit (#975: parsed to the end).
#[test]
fn pps_with_conformance_and_scaling_windows() {
    for (output, no_partition) in [(false, true), (true, false)] {
        let mut b = Bits::default();
        b.u(6, 63) // pps_pic_parameter_set_id (largest)
            .u(4, 15) // pps_seq_parameter_set_id (largest)
            .u(1, 1) // pps_mixed_nalu_types_in_pic_flag
            .ue(72)
            .ue(40)
            .u(1, 1) // pps_conformance_window_flag
            .ue(0)
            .ue(4)
            .ue(0)
            .ue(2)
            .u(1, 1) // pps_scaling_window_explicit_signalling_flag
            .se(-1)
            .se(1)
            .se(0)
            .se(-2)
            .u(1, output as u64)
            .u(1, no_partition as u64)
            .u(1, 0); // pps_subpic_id_mapping_present_flag
        if !no_partition {
            // CTU 32 (3x2 CTBs), one 3x2 tile, one slice per subpicture.
            b.u(2, 0).ue(0).ue(0).ue(2).ue(1).u(1, 1).u(1, 0);
        }
        // cabac_init, two default active refs, rpl1_idx, weighted pred/bipred, wraparound,
        // init_qp, cu_qp_delta, chroma tool offsets, deblocking control.
        b.u(1, 0).ue(0).ue(0).u(4, 0).se(0).u(3, 0);
        if !no_partition {
            b.u(4, 0); // rpl/sao/alf/qp_delta info in PH (no weighted prediction)
        }
        let rbsp = b.u(3, 0).rbsp(); // header/slice extensions, pps_extension_flag
        let pps = parse_pps(&rbsp).unwrap();
        assert_eq!(pps.pps_pic_parameter_set_id, 63);
        assert_eq!(pps.pps_seq_parameter_set_id, 15);
        assert!(pps.pps_mixed_nalu_types_in_pic_flag);
        assert_eq!(
            (
                pps.pps_pic_width_in_luma_samples,
                pps.pps_pic_height_in_luma_samples
            ),
            (72, 40)
        );
        assert!(pps.pps_conformance_window_flag);
        assert!(pps.pps_scaling_window_explicit_signalling_flag);
        assert_eq!(pps.pps_output_flag_present_flag, output);
        assert_eq!(pps.pps_no_pic_partition_flag, no_partition);
        // cut anywhere inside the windows: an error, never a value read past the end
        let bits_before_flags = 6 + 4 + 1 + 13 + 11 + 1 + 1 + 5 + 1 + 3 + 1 + 3 + 3 + 1 + 5;
        for cut in 0..bits_before_flags / 8 {
            assert!(parse_pps(&rbsp[..cut]).is_err(), "cut at {cut}");
        }
    }
}

bitvue_test_alloc::install!();
