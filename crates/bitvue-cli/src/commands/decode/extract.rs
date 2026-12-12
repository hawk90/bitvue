//! Container/bitstream walking: turns raw file bytes into per-frame `FrameRecord`s
//! (type, size, pts, offset, optional md5) for each supported codec.

use super::{codec_name, Codec};
use anyhow::Result;
use bitvue_av1_codec::{parse_ivf_frames, ObuIterator, ObuType};

// ─── Unified frame record ─────────────────────────────────────────────────────

#[derive(Debug)]
pub(super) struct FrameRecord {
    pub(super) index: usize,
    pub(super) frame_type: String,
    pub(super) size: usize,
    /// IVF packet timestamp (AV1, VP9) or picture order count (HEVC, AVC). Signed: POC is
    /// negative for a leading picture shown before its IDR (#840), and IVF's 64-bit pts is a
    /// signed field to libaom (`aom_codec_pts_t`) and FFmpeg.
    pub(super) pts: Option<i64>,
    pub(super) offset: u64,
    pub(super) key_frame: bool,
    /// Raw compressed data — populated only when --md5 is requested.
    pub(super) md5_hex: Option<String>,
}

// ─── Frame extraction ─────────────────────────────────────────────────────────

/// Returns (frames, parse_error_count).
pub(super) fn extract_frames(
    codec: Codec,
    data: &[u8],
    limit: usize,
    want_md5: bool,
) -> Result<(Vec<FrameRecord>, usize)> {
    match codec {
        Codec::Av1 => extract_av1_frames(data, limit, want_md5),
        Codec::Hevc => extract_hevc_frames(data, limit, want_md5),
        Codec::Avc => extract_avc_frames(data, limit, want_md5),
        Codec::Vp9 => extract_vp9_frames(data, limit, want_md5),
        Codec::Avs3 => extract_avs3_frames(data, limit, want_md5),
        Codec::JpegXs => extract_jpegxs_frames(data, limit, want_md5),
        Codec::Vc3 => extract_vc3_frames_cli(data, limit, want_md5),
        _ => {
            eprintln!(
                "Note: Frame extraction not yet implemented for {}.",
                codec_name(codec)
            );
            Ok((Vec::new(), 0))
        }
    }
}

pub(super) fn md5_hex(data: &[u8]) -> String {
    let digest = md5::compute(data);
    format!("{:x}", digest)
}

fn maybe_md5(data: &[u8], want: bool) -> Option<String> {
    if want {
        Some(md5_hex(data))
    } else {
        None
    }
}

// AV1 ──────────────────────────────────────────────────────────────────────────

fn extract_av1_frames(
    data: &[u8],
    limit: usize,
    want_md5: bool,
) -> Result<(Vec<FrameRecord>, usize)> {
    let (_header, frames) =
        parse_ivf_frames(data).map_err(|e| anyhow::anyhow!("IVF parse error: {}", e))?;

    let mut records = Vec::with_capacity(frames.len().min(limit));
    let mut errors = 0usize;
    let mut offset: u64 = 32; // IVF file header

    for (idx, frame) in frames.iter().enumerate() {
        if records.len() >= limit {
            break;
        }

        let frame_offset = offset + 12;
        let (frame_type, had_error) = av1_frame_type(&frame.data);
        if had_error {
            errors += 1;
        }

        records.push(FrameRecord {
            index: idx,
            frame_type,
            size: frame.size as usize,
            pts: Some(frame.timestamp as i64),
            offset: frame_offset,
            key_frame: false, // filled from frame_type
            md5_hex: maybe_md5(&frame.data, want_md5),
        });
        // Fix key_frame
        let last = records.last_mut().unwrap();
        last.key_frame = last.frame_type == "I" || last.frame_type == "KEY";

        offset += 12 + frame.size as u64;
    }

    Ok((records, errors))
}

fn av1_frame_type(data: &[u8]) -> (String, bool) {
    let mut error = false;
    for obu in ObuIterator::new(data) {
        match obu {
            Ok(obu) if matches!(obu.header.obu_type, ObuType::Frame | ObuType::FrameHeader) => {
                if let Some(ft) = obu.frame_type {
                    return (ft.as_str().to_string(), error);
                }
            }
            Err(_) => {
                error = true;
            }
            _ => {}
        }
    }
    ("?".to_string(), error)
}

// HEVC ─────────────────────────────────────────────────────────────────────────

fn extract_hevc_frames(
    data: &[u8],
    limit: usize,
    want_md5: bool,
) -> Result<(Vec<FrameRecord>, usize)> {
    use bitvue_hevc::parse_hevc;

    let stream = parse_hevc(data).map_err(|e| anyhow::anyhow!("HEVC parse error: {}", e))?;
    let mut records = Vec::new();

    // Use slice records to associate NAL offset/size/type
    for (idx, slice) in stream.slices.iter().enumerate() {
        if records.len() >= limit {
            break;
        }

        let nal = &stream.nal_units[slice.nal_index];
        let nal_type = nal.header.nal_unit_type;
        let key_frame = nal_type.is_idr();
        let frame_type = if key_frame {
            "IDR".to_string()
        } else if nal_type.is_irap() {
            "CRA".to_string()
        } else {
            format!("{:?}", nal_type)
        };
        let offset = nal.offset;
        let size = nal.size as usize;
        let end = (offset as usize + size).min(data.len());
        let frame_data = &data[offset as usize..end];

        records.push(FrameRecord {
            index: idx,
            frame_type,
            size,
            pts: Some(i64::from(slice.poc)),
            offset,
            key_frame,
            md5_hex: maybe_md5(frame_data, want_md5),
        });
    }

    Ok((records, 0))
}

// AVC ──────────────────────────────────────────────────────────────────────────

fn extract_avc_frames(
    data: &[u8],
    limit: usize,
    want_md5: bool,
) -> Result<(Vec<FrameRecord>, usize)> {
    use bitvue_avc::{parse_avc, NalUnitType};

    let stream = parse_avc(data).map_err(|e| anyhow::anyhow!("AVC parse error: {}", e))?;
    let mut records = Vec::new();

    for (idx, slice) in stream.slices.iter().enumerate() {
        if records.len() >= limit {
            break;
        }

        let nal = &stream.nal_units[slice.nal_index];
        let is_idr = nal.header.nal_unit_type == NalUnitType::IdrSlice;
        let frame_type = format!("{:?}", slice.header.slice_type);
        let offset = nal.offset;
        let size = nal.size;
        let end = (offset + size).min(data.len());
        let frame_data = &data[offset..end];

        records.push(FrameRecord {
            index: idx,
            frame_type,
            size,
            pts: Some(i64::from(slice.poc)),
            offset: offset as u64,
            key_frame: is_idr,
            md5_hex: maybe_md5(frame_data, want_md5),
        });
    }

    Ok((records, 0))
}

// VP9 ──────────────────────────────────────────────────────────────────────────

fn extract_vp9_frames(
    data: &[u8],
    limit: usize,
    want_md5: bool,
) -> Result<(Vec<FrameRecord>, usize)> {
    use bitvue_vp9::{parse_frame_header, FrameType as Vp9FrameType2};

    // VP9 is commonly carried in IVF.  When the file starts with "DKIF" we strip
    // the IVF container and process each IVF packet as one VP9 frame payload.
    // For raw VP9 bitstream (no IVF wrapper) we pass the whole slice.
    let is_ivf = data.len() >= 4 && &data[0..4] == b"DKIF";

    let _owned: Vec<u8>; // keep allocations alive

    let payloads: Vec<(i64, u64, &[u8])> = if is_ivf {
        // (pts, file_offset, vp9_payload)
        let (hdr, ivf_frames) =
            parse_ivf_frames(data).map_err(|e| anyhow::anyhow!("VP9 IVF parse error: {}", e))?;
        let header_size = hdr.header_size as usize;
        ivf_frames
            .iter()
            .scan(header_size, |off, f| {
                // IVF frame header = 12 bytes (4 size + 8 pts)
                let payload_off = *off + 12;
                let payload_end = (payload_off + f.data.len()).min(data.len());
                let pts = f.timestamp as i64;
                let file_off = payload_off as u64;
                *off = payload_end;
                Some((pts, file_off, &data[payload_off..payload_end]))
            })
            .collect()
    } else {
        // Raw VP9 — treat whole slice as one payload
        vec![(0, 0, data)]
    };

    let mut records: Vec<FrameRecord> = Vec::new();

    for (frame_idx, (pts, file_offset, payload)) in payloads.iter().enumerate() {
        if records.len() >= limit {
            break;
        }
        if payload.is_empty() {
            continue;
        }

        // Parse VP9 uncompressed frame header to get frame type
        let key_frame = match parse_frame_header(payload) {
            Ok(hdr) => matches!(hdr.frame_type, Vp9FrameType2::Key),
            // If header parse fails, assume INTER (non-key) — don't crash
            Err(_) => false,
        };
        let frame_type = if key_frame { "KEY" } else { "INTER" }.to_string();

        records.push(FrameRecord {
            index: frame_idx,
            frame_type,
            size: payload.len(),
            pts: Some(*pts),
            offset: *file_offset,
            key_frame,
            md5_hex: maybe_md5(payload, want_md5),
        });
    }

    Ok((records, 0))
}

// AVS3 ─────────────────────────────────────────────────────────────────────────

fn extract_avs3_frames(
    data: &[u8],
    limit: usize,
    want_md5: bool,
) -> Result<(Vec<FrameRecord>, usize)> {
    use bitvue_avs3::extract_avs3_frames as avs3_extract;

    let result =
        avs3_extract(data, limit).map_err(|e| anyhow::anyhow!("AVS3 parse error: {}", e))?;

    let mut records = Vec::new();
    for frame in &result.frames {
        let end = (frame.offset + frame.size).min(data.len());
        let frame_data = &data[frame.offset..end];
        records.push(FrameRecord {
            index: frame.frame_index,
            frame_type: frame.frame_type_str().to_string(),
            size: frame.size,
            pts: None,
            offset: frame.offset as u64,
            key_frame: frame.is_key_frame(),
            md5_hex: maybe_md5(frame_data, want_md5),
        });
    }

    Ok((records, result.parse_errors))
}

fn extract_jpegxs_frames(
    data: &[u8],
    limit: usize,
    want_md5: bool,
) -> Result<(Vec<FrameRecord>, usize)> {
    use bitvue_jpegxs::extract_jpegxs_frames as jxs_extract;

    let result =
        jxs_extract(data, limit).map_err(|e| anyhow::anyhow!("JPEG XS parse error: {}", e))?;

    let mut records = Vec::new();
    for frame in &result.frames {
        let end = (frame.offset + frame.size).min(data.len());
        let frame_data = &data[frame.offset..end];
        records.push(FrameRecord {
            index: frame.frame_index,
            frame_type: "JXS".to_string(),
            size: frame.size,
            pts: None,
            offset: frame.offset as u64,
            key_frame: true, // JPEG XS is intra-only
            md5_hex: maybe_md5(frame_data, want_md5),
        });
    }

    Ok((records, result.parse_errors))
}

fn extract_vc3_frames_cli(
    data: &[u8],
    limit: usize,
    want_md5: bool,
) -> Result<(Vec<FrameRecord>, usize)> {
    use bitvue_vc3::extract_vc3_frames;

    let result =
        extract_vc3_frames(data, limit).map_err(|e| anyhow::anyhow!("VC-3 parse error: {}", e))?;

    let mut records = Vec::new();
    for frame in &result.frames {
        let end = (frame.offset + frame.frame_size as usize).min(data.len());
        let frame_data = &data[frame.offset..end];
        records.push(FrameRecord {
            index: frame.frame_index,
            frame_type: frame.frame_type_str().to_string(),
            size: frame.frame_size as usize,
            pts: None,
            offset: frame.offset as u64,
            key_frame: true, // VC-3 frames are all intra
            md5_hex: maybe_md5(frame_data, want_md5),
        });
    }

    Ok((records, result.parse_errors))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clip(name: &str) -> Vec<u8> {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test_data");
        std::fs::read(root.join(name)).unwrap()
    }

    fn pts(records: &[FrameRecord]) -> Vec<Option<i64>> {
        records.iter().map(|r| r.pts).collect()
    }

    /// x265 `--radl 2`: the second IDR is followed in decode order by two RADL pictures shown
    /// before it, POC -1 and -2. They used to wrap to 2^64 - 1 and 2^64 - 2 (#840).
    #[test]
    fn a_leading_picture_keeps_its_negative_poc() {
        let (records, errors) =
            extract_frames(Codec::Hevc, &clip("hevc_x265_radl_64x32.hevc"), 100, false).unwrap();
        assert_eq!(errors, 0);
        let types: Vec<_> = records.iter().map(|r| r.frame_type.as_str()).collect();
        assert_eq!(
            types,
            ["IDR", "TrailR", "IDR", "RadlR", "RadlN", "TrailR", "TrailR"]
        );
        assert_eq!(pts(&records), [0, 1, 0, -1, -2, 1, 2].map(Some).to_vec());
    }

    /// MSB-first bit writer for hand-built H.264 headers.
    #[derive(Default)]
    struct Bits(Vec<bool>);

    impl Bits {
        fn u(&mut self, n: u32, v: u64) -> &mut Self {
            self.0.extend((0..n).rev().map(|i| (v >> i) & 1 == 1));
            self
        }
        fn ue(&mut self, v: u64) -> &mut Self {
            let len = 64 - (v + 1).leading_zeros();
            self.u(len - 1, 0).u(len, v + 1)
        }
        /// NAL header byte, payload, rbsp_trailing_bits, behind a 4-byte start code.
        fn nal(&mut self, header: u8) -> Vec<u8> {
            self.0.push(true);
            while !self.0.len().is_multiple_of(8) {
                self.0.push(false);
            }
            let mut out = vec![0, 0, 0, 1, header];
            out.extend(
                self.0
                    .chunks(8)
                    .map(|c| c.iter().fold(0u8, |b, &bit| b << 1 | u8::from(bit))),
            );
            out
        }
    }

    /// A 16x16 baseline stream, POC type 0 with `MaxPicOrderCntLsb` = 16: an IDR, then P slices
    /// with `pic_order_cnt_lsb` 15 (POC -1: the lsb jumps back past half the range, so
    /// `PicOrderCntMsb` = -16, H.264 8.2.1.1) and 1 (POC 1).
    fn avc_with_poc_lsbs(lsbs: &[u64]) -> Vec<u8> {
        let mut v = Bits::default();
        // profile 66, constraints 0, level 30, sps_id 0, log2_max_frame_num 4, poc type 0,
        // log2_max_poc_lsb 4, 1 ref frame, no gaps, 1x1 MB, frame_mbs_only, direct_8x8,
        // no cropping, no VUI.
        v.u(8, 66)
            .u(8, 0)
            .u(8, 30)
            .ue(0)
            .ue(0)
            .ue(0)
            .ue(0)
            .ue(1)
            .u(1, 0);
        v.ue(0).ue(0).u(1, 1).u(1, 1).u(1, 0).u(1, 0);
        let mut out = v.nal(0x67);
        // pps 0 -> sps 0, CAVLC, everything else off or zero.
        let mut p = Bits::default();
        p.ue(0)
            .ue(0)
            .u(1, 0)
            .u(1, 0)
            .ue(0)
            .ue(0)
            .ue(0)
            .u(1, 0)
            .u(2, 0);
        p.ue(0).ue(0).ue(0).u(1, 0).u(1, 0).u(1, 0);
        out.extend(p.nal(0x68));
        for (i, &lsb) in lsbs.iter().enumerate() {
            let mut sh = Bits::default();
            if i == 0 {
                // first_mb 0, I slice (7), pps 0, frame_num 0, idr_pic_id 0, lsb,
                // no_output_of_prior_pics 0, long_term_reference 0, slice_qp_delta 0.
                sh.ue(0)
                    .ue(7)
                    .ue(0)
                    .u(4, 0)
                    .ue(0)
                    .u(4, lsb)
                    .u(1, 0)
                    .u(1, 0)
                    .ue(0);
                out.extend(sh.nal(0x65));
            } else {
                // first_mb 0, P slice (5), pps 0, frame_num, lsb, no ref-idx override, no
                // list modification, no adaptive marking, slice_qp_delta 0.
                sh.ue(0).ue(5).ue(0).u(4, i as u64).u(4, lsb);
                sh.u(1, 0).u(1, 0).u(1, 0).ue(0);
                out.extend(sh.nal(0x41));
            }
        }
        out
    }

    /// AVC POC 0, -1 and 1 come out as 0, -1 and 1; -1 used to wrap to 2^64 - 1 (#840).
    #[test]
    fn an_avc_poc_below_zero_stays_negative() {
        let (records, _) =
            extract_frames(Codec::Avc, &avc_with_poc_lsbs(&[0, 15, 1]), 100, false).unwrap();
        assert_eq!(pts(&records), [Some(0), Some(-1), Some(1)]);
        assert!(records[0].key_frame);
    }

    /// An IVF pts is read as libaom and FFmpeg read it, a signed 64-bit field: `u64::MAX` is -1,
    /// and 0 and `i64::MAX` are unchanged.
    #[test]
    fn an_ivf_timestamp_is_a_signed_64_bit_field() {
        let mut ivf = clip("av1_aomenc_33x17_420.ivf");
        let ivf_header = usize::from(u16::from_le_bytes([ivf[6], ivf[7]]));
        let first_pts = ivf_header + 4;
        for (raw, expected) in [(0u64, 0i64), (i64::MAX as u64, i64::MAX), (u64::MAX, -1)] {
            ivf[first_pts..first_pts + 8].copy_from_slice(&raw.to_le_bytes());
            for codec in [Codec::Av1, Codec::Vp9] {
                let (records, _) = extract_frames(codec, &ivf, 1, false).unwrap();
                assert_eq!(records[0].pts, Some(expected), "{codec:?} {raw:#x}");
            }
        }
    }
}
