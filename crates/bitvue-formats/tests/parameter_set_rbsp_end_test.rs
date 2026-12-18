//! The H.264 and H.265 parameter sets carried by the container clips of `test_data/` end at
//! their rbsp_stop_one_bit (#1129): `bitvue_avc::parse_sps` / `parse_pps` and
//! `bitvue_hevc`'s `parse_vps` / `parse_sps` / `parse_pps` (which check rbsp_trailing_bits()) all
//! succeed on them. The Annex B clips are covered by each codec crate's
//! `rbsp_trailing_bits_test.rs`.
//!
//! Where the parameter sets are: MP4 avcC / hvcC (AVCDecoderConfigurationRecord, ISO/IEC 14496-15
//! 5.3.3.1; HEVCDecoderConfigurationRecord, 8.3.3.1), Matroska CodecPrivate (element 0x63A2, an
//! AVCDecoderConfigurationRecord for V_MPEG4/ISO/AVC), and in-band in the PES of both programs of
//! the MPEG-TS clip (demultiplexed here by PID, since the crate's TS reader gives only the
//! selected program's stream).

bitvue_test_alloc::install!();

use bitvue_engine::remove_emulation_prevention_bytes;

fn clip(name: &str) -> Vec<u8> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../test_data")
        .join(name);
    std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

fn u16_at(d: &[u8], at: usize) -> usize {
    usize::from(u16::from_be_bytes([d[at], d[at + 1]]))
}

/// The NAL units (header included) of an AVCDecoderConfigurationRecord: SPS then PPS.
fn avcc_nal_units(rec: &[u8]) -> Option<Vec<Vec<u8>>> {
    if rec.len() < 7 || rec[0] != 1 {
        return None;
    }
    let mut out = Vec::new();
    let mut at = 5;
    for count_mask in [0x1f, 0xff] {
        let count = usize::from(*rec.get(at)? & count_mask);
        at += 1;
        for _ in 0..count {
            let len = u16_at(rec, at);
            out.push(rec.get(at + 2..at + 2 + len)?.to_vec());
            at += 2 + len;
        }
    }
    Some(out)
}

/// The NAL units (header included) of an HEVCDecoderConfigurationRecord.
fn hvcc_nal_units(rec: &[u8]) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    let mut at = 23;
    for _ in 0..rec[22] {
        let count = u16_at(rec, at + 1);
        at += 3;
        for _ in 0..count {
            let len = u16_at(rec, at);
            out.push(rec[at + 2..at + 2 + len].to_vec());
            at += 2 + len;
        }
    }
    out
}

/// The payload of the box with type `fourcc` (searched for in `data`).
fn mp4_box<'a>(data: &'a [u8], fourcc: &[u8; 4]) -> &'a [u8] {
    let at = data.windows(4).position(|w| w == fourcc).unwrap();
    let size = u32::from_be_bytes(data[at - 4..at].try_into().unwrap()) as usize;
    &data[at + 4..at - 4 + size]
}

/// The payloads of every Matroska CodecPrivate element that is an AVCDecoderConfigurationRecord.
fn mkv_avc_codec_privates(data: &[u8]) -> Vec<Vec<Vec<u8>>> {
    let mut out = Vec::new();
    for at in 0..data.len().saturating_sub(3) {
        if data[at..at + 2] != [0x63, 0xA2] {
            continue;
        }
        // EBML variable-size integer: the leading zero bits give the length.
        let first = data[at + 2];
        let len = first.leading_zeros() as usize + 1;
        if len > 8 || at + 2 + len > data.len() {
            continue;
        }
        let mut size = u64::from(first) & (0xff >> len);
        for &b in &data[at + 3..at + 2 + len] {
            size = (size << 8) | u64::from(b);
        }
        let start = at + 2 + len;
        let Some(rec) = data.get(start..start + size as usize) else {
            continue;
        };
        if let Some(nals) = avcc_nal_units(rec) {
            out.push(nals);
        }
    }
    out
}

/// The elementary stream of PID `pid` in an MPEG-TS: payloads concatenated, PES headers removed.
fn ts_elementary_stream(data: &[u8], pid: u16) -> Vec<u8> {
    let mut es = Vec::new();
    for p in data.as_chunks::<188>().0 {
        assert_eq!(p[0], 0x47);
        if (u16::from(p[1] & 0x1f) << 8 | u16::from(p[2])) != pid {
            continue;
        }
        let mut at = 4;
        let afc = (p[3] >> 4) & 3;
        if afc & 2 != 0 {
            at += 1 + usize::from(p[4]);
        }
        if afc & 1 == 0 || at >= 188 {
            continue;
        }
        let mut payload = &p[at..];
        if p[1] & 0x40 != 0 {
            assert_eq!(payload[..3], [0, 0, 1], "PES start code");
            payload = &payload[9 + usize::from(payload[8])..];
        }
        es.extend_from_slice(payload);
    }
    es
}

/// Parse an H.264 parameter set NAL unit (header byte first, emulation prevention bytes in).
fn check_avc(ctx: &str, nal: &[u8], counts: &mut [usize; 2]) {
    let rbsp = remove_emulation_prevention_bytes(&nal[1..]);
    match nal[0] & 0x1f {
        7 => {
            bitvue_avc::parse_sps(&rbsp).unwrap_or_else(|e| panic!("{ctx} SPS: {e}"));
            counts[0] += 1;
        }
        8 => {
            bitvue_avc::parse_pps(&rbsp).unwrap_or_else(|e| panic!("{ctx} PPS: {e}"));
            counts[1] += 1;
        }
        _ => {}
    }
}

/// Parse an H.265 parameter set NAL unit (2-byte header first, emulation prevention bytes in).
fn check_hevc(ctx: &str, nal: &[u8], counts: &mut [usize; 3]) {
    let rbsp = remove_emulation_prevention_bytes(&nal[2..]);
    match (nal[0] >> 1) & 0x3f {
        32 => {
            bitvue_hevc::vps::parse_vps(&rbsp).unwrap_or_else(|e| panic!("{ctx} VPS: {e}"));
            counts[0] += 1;
        }
        33 => {
            bitvue_hevc::parse_sps(&rbsp).unwrap_or_else(|e| panic!("{ctx} SPS: {e}"));
            counts[1] += 1;
        }
        34 => {
            bitvue_hevc::parse_pps(&rbsp).unwrap_or_else(|e| panic!("{ctx} PPS: {e}"));
            counts[2] += 1;
        }
        _ => {}
    }
}

#[test]
fn mp4_parameter_sets_end_at_their_stop_bit() {
    let mut avc = [0; 2];
    for nal in avcc_nal_units(mp4_box(&clip("sample_h264.mp4"), b"avcC")).unwrap() {
        check_avc("sample_h264.mp4", &nal, &mut avc);
    }
    assert_eq!(avc, [1, 1]);

    let mut hevc = [0; 3];
    for nal in hvcc_nal_units(mp4_box(&clip("sample_hevc.mp4"), b"hvcC")) {
        check_hevc("sample_hevc.mp4", &nal, &mut hevc);
    }
    assert_eq!(hevc, [1, 1, 1]);
}

#[test]
fn mkv_parameter_sets_end_at_their_stop_bit() {
    // mkv_h264_laced*: H.264 tracks 2 and 3; the 30000/1001 clip has one H.264 track.
    for (name, tracks) in [
        ("mkv_h264_laced.mkv", 2),
        ("mkv_h264_laced_no_default_duration.mkv", 2),
        ("mkv_h264_laced_30000_1001.mkv", 1),
    ] {
        let records = mkv_avc_codec_privates(&clip(name));
        assert_eq!(records.len(), tracks, "{name}");
        let mut counts = [0; 2];
        for nal in records.iter().flatten() {
            check_avc(name, nal, &mut counts);
        }
        assert_eq!(counts, [tracks, tracks], "{name}");
    }
}

#[test]
fn ts_parameter_sets_end_at_their_stop_bit() {
    // Program 1: H.264 on PID 0x101, program 2: HEVC on PID 0x102 (see container_formats_test).
    let data = clip("ts_h264_hevc_two_programs.ts");
    let mut avc = [0; 2];
    let es = ts_elementary_stream(&data, 0x101);
    for nal in bitvue_avc::parse_nal_units(&es).unwrap() {
        let mut bytes = vec![(nal.header.nal_ref_idc << 5) | nal.header.nal_unit_type as u8];
        bytes.extend_from_slice(&nal.raw_payload);
        check_avc("ts PID 0x101", &bytes, &mut avc);
    }
    assert_eq!(avc, [2, 2]);

    let mut hevc = [0; 3];
    let es = ts_elementary_stream(&data, 0x102);
    for nal in bitvue_hevc::parse_nal_units(&es).unwrap() {
        let mut bytes = vec![(nal.header.nal_unit_type as u8) << 1, 1];
        bytes.extend_from_slice(&nal.raw_payload);
        check_hevc("ts PID 0x102", &bytes, &mut hevc);
    }
    assert_eq!(hevc, [2, 2, 2]);
}
