//! Container/bitstream walking: turns raw file bytes into per-frame `FrameRecord`s
//! (type, size, pts, offset, optional md5) for each supported codec.

use super::{codec_name, Codec};
use anyhow::Result;
use bitvue_av1_codec::{ObuIterator, ObuType};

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
    /// Which POC period the record is in: POC restarts at every IDR (and at an HEVC picture with
    /// NoRaslOutputFlag 1, an AVC `memory_management_control_operation` 5), so display order is
    /// (period, POC), not POC alone (#856, #925). 0 for codecs without POC.
    pub(super) poc_period: u32,
    pub(super) offset: u64,
    pub(super) key_frame: bool,
    /// Raw compressed data — populated only when --md5 is requested.
    pub(super) md5_hex: Option<String>,
    /// The byte ranges (start, end) the frame is made of when it is not the one range
    /// `offset..offset + size`: the NAL units of an H.264 picture of several slices, which
    /// non-VCL units may separate. `size` is their total.
    pub(super) parts: Vec<(usize, usize)>,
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

/// MD5 of the bytes of `parts` one after the other.
pub(super) fn md5_hex<'a>(parts: impl IntoIterator<Item = &'a [u8]>) -> String {
    let mut ctx = md5::Context::new();
    for part in parts {
        ctx.consume(part);
    }
    format!("{:x}", ctx.finalize())
}

fn maybe_md5(data: &[u8], want: bool) -> Option<String> {
    if want {
        Some(md5_hex([data]))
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
    let (header, frames, cut) = crate::commands::read_ivf_packets(data, "IVF")?;

    let mut records = Vec::with_capacity(frames.len().min(limit));
    // A cut or garbage packet after the last whole one is one error of the stream.
    let mut errors = usize::from(cut);
    let mut offset = u64::from(header.header_size); // packets start after the file header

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
            poc_period: 0,
            offset: frame_offset,
            key_frame: false, // filled from frame_type
            md5_hex: maybe_md5(&frame.data, want_md5),
            parts: Vec::new(),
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

/// One row per picture of [`bitvue_hevc::HevcStream::pictures`]: its slice segments, grouped
/// by first_slice_segment_in_pic_flag (#971: it was one row per segment). Type, POC, period and
/// key flag are its first segment's; size and MD5 are over all its segments' NAL units.
fn extract_hevc_frames(
    data: &[u8],
    limit: usize,
    want_md5: bool,
) -> Result<(Vec<FrameRecord>, usize)> {
    use bitvue_hevc::parse_hevc;

    let stream = parse_hevc(data).map_err(|e| anyhow::anyhow!("HEVC parse error: {}", e))?;
    let mut records = Vec::new();
    let mut period = 0;

    for (idx, picture) in stream.pictures().into_iter().enumerate().take(limit) {
        let segments = &stream.slices[picture];
        let slice = &segments[0];
        let nal = &stream.nal_units[slice.nal_index];
        let nal_type = nal.header.nal_unit_type;
        // A picture with NoRaslOutputFlag 1 (IDR, BLA, and a CRA that is the first picture or
        // follows an end of sequence NAL unit, H.265 8.1.3) sets PicOrderCntMsb to 0 (8.3.1),
        // so it opens a POC period.
        if slice.no_rasl_output_flag {
            period += 1;
        }
        let key_frame = nal_type.is_idr();
        let frame_type = if key_frame {
            "IDR".to_string()
        } else if nal_type.is_cra() {
            // BLA and reserved IRAP types fall through to their own names.
            "CRA".to_string()
        } else {
            format!("{:?}", nal_type)
        };
        let parts: Vec<(usize, usize)> = segments
            .iter()
            .map(|s| {
                let nal = &stream.nal_units[s.nal_index];
                let start = nal.offset as usize;
                (start, (start + nal.size as usize).min(data.len()))
            })
            .collect();
        let md5_hex = want_md5.then(|| md5_hex(parts.iter().map(|&(s, e)| &data[s..e])));

        records.push(FrameRecord {
            index: idx,
            frame_type,
            size: parts.iter().map(|(s, e)| e - s).sum(),
            pts: Some(i64::from(slice.poc)),
            poc_period: period,
            offset: nal.offset,
            key_frame,
            md5_hex,
            parts: if parts.len() > 1 { parts } else { Vec::new() },
        });
    }

    Ok((records, 0))
}

// AVC ──────────────────────────────────────────────────────────────────────────

/// One row per picture (frame or field) of [`bitvue_avc::frames::pictures`], the 7.4.1.2.4
/// grouping: a picture of several slices is one row (#966: it was one row per slice). Type,
/// POC and period are its first parsed slice's; a picture none of whose slice headers parse
/// (no parameter sets) is a row of type `?` with no POC.
fn extract_avc_frames(
    data: &[u8],
    limit: usize,
    want_md5: bool,
) -> Result<(Vec<FrameRecord>, usize)> {
    use bitvue_avc::{frames::pictures, parse_avc};

    let stream = parse_avc(data).map_err(|e| anyhow::anyhow!("AVC parse error: {}", e))?;
    let mut records = Vec::new();
    let mut period = 0;

    for (idx, picture) in pictures(&stream).iter().enumerate().take(limit) {
        let slice = picture.first_slice(&stream);
        // An IDR picture, or one with memory_management_control_operation 5, restarts POC
        // (H.264 8.2.1) and opens a period. dec_ref_pic_marking is the same in every slice of
        // a picture (7.4.3.3), so the first parsed slice tells.
        let resets_poc = picture.is_idr
            || slice.is_some_and(|s| {
                s.header
                    .dec_ref_pic_marking
                    .mmco_operations
                    .iter()
                    .any(|&(op, _, _)| op == 5)
            });
        if resets_poc {
            period += 1;
        }
        let parts: Vec<(usize, usize)> = picture
            .nal_units
            .iter()
            .map(|&i| {
                let nal = &stream.nal_units[i];
                (nal.offset, nal.offset + nal.size)
            })
            .collect();
        let md5_hex = want_md5.then(|| md5_hex(parts.iter().map(|&(s, e)| &data[s..e])));

        records.push(FrameRecord {
            index: idx,
            frame_type: slice.map_or("?".to_string(), |s| format!("{:?}", s.header.slice_type)),
            size: picture.size(&stream),
            pts: slice.map(|s| i64::from(s.poc)),
            poc_period: period,
            offset: picture.offset(&stream) as u64,
            key_frame: picture.is_idr,
            md5_hex,
            parts: if parts.len() > 1 { parts } else { Vec::new() },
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
                         // A cut or garbage packet after the last whole one is one error of the stream.
    let mut ivf_cut = false;

    let payloads: Vec<(i64, u64, &[u8])> = if is_ivf {
        // (pts, file_offset, vp9_payload)
        let (hdr, ivf_frames, cut) = crate::commands::read_ivf_packets(data, "VP9 IVF")?;
        ivf_cut = cut;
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
            poc_period: 0,
            offset: *file_offset,
            key_frame,
            md5_hex: maybe_md5(payload, want_md5),
            parts: Vec::new(),
        });
    }

    Ok((records, usize::from(ivf_cut)))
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
            poc_period: 0,
            offset: frame.offset as u64,
            key_frame: frame.is_key_frame(),
            md5_hex: maybe_md5(frame_data, want_md5),
            parts: Vec::new(),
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
            poc_period: 0,
            offset: frame.offset as u64,
            key_frame: true, // JPEG XS is intra-only
            md5_hex: maybe_md5(frame_data, want_md5),
            parts: Vec::new(),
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
            poc_period: 0,
            offset: frame.offset as u64,
            key_frame: true, // VC-3 frames are all intra
            md5_hex: maybe_md5(frame_data, want_md5),
            parts: Vec::new(),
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

    /// One slice of a hand-built AVC stream: an IDR, or a P slice, optionally with
    /// `memory_management_control_operation` 5; `first_mb` 0 starts a picture.
    #[derive(Clone, Copy)]
    enum Slice {
        Idr {
            first_mb: u64,
            lsb: u64,
        },
        P {
            first_mb: u64,
            lsb: u64,
            mmco5: bool,
        },
    }

    use Slice::{Idr, P};

    const fn p(lsb: u64) -> Slice {
        P {
            first_mb: 0,
            lsb,
            mmco5: false,
        }
    }

    const IDR: Slice = Idr {
        first_mb: 0,
        lsb: 0,
    };

    /// A 32x16 (2x1 MB) baseline stream, POC type 0 with `MaxPicOrderCntLsb` = 16. After an IDR,
    /// `pic_order_cnt_lsb` 15 is POC -1 (the lsb jumps back past half the range, so
    /// `PicOrderCntMsb` = -16, H.264 8.2.1.1).
    fn avc_stream(slices: &[Slice]) -> Vec<u8> {
        let mut v = Bits::default();
        // profile 66, constraints 0, level 30, sps_id 0, log2_max_frame_num 4, poc type 0,
        // log2_max_poc_lsb 4, 1 ref frame, no gaps, 2x1 MB, frame_mbs_only, direct_8x8,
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
        v.ue(1).ue(0).u(1, 1).u(1, 1).u(1, 0).u(1, 0);
        let mut out = v.nal(0x67);
        // pps 0 -> sps 0, CAVLC, everything else off or zero.
        let mut pps = Bits::default();
        pps.ue(0)
            .ue(0)
            .u(1, 0)
            .u(1, 0)
            .ue(0)
            .ue(0)
            .ue(0)
            .u(1, 0)
            .u(2, 0);
        pps.ue(0).ue(0).ue(0).u(1, 0).u(1, 0).u(1, 0);
        out.extend(pps.nal(0x68));
        let mut frame_num = 0;
        for &slice in slices {
            let mut sh = Bits::default();
            match slice {
                Idr { first_mb, lsb } => {
                    frame_num = 0;
                    // I slice (7), pps 0, frame_num 0, idr_pic_id 0, lsb,
                    // no_output_of_prior_pics 0, long_term_reference 0, slice_qp_delta 0.
                    sh.ue(first_mb)
                        .ue(7)
                        .ue(0)
                        .u(4, 0)
                        .ue(0)
                        .u(4, lsb)
                        .u(1, 0)
                        .u(1, 0)
                        .ue(0);
                    out.extend(sh.nal(0x65));
                }
                P {
                    first_mb,
                    lsb,
                    mmco5,
                } => {
                    if first_mb == 0 {
                        frame_num = (frame_num + 1) % 16;
                    }
                    // P slice (5), pps 0, frame_num, lsb, no ref-idx override, no list
                    // modification, adaptive marking (mmco 5 then 0) or not, slice_qp_delta 0.
                    sh.ue(first_mb).ue(5).ue(0).u(4, frame_num).u(4, lsb);
                    sh.u(1, 0).u(1, 0);
                    if mmco5 {
                        sh.u(1, 1).ue(5).ue(0);
                    } else {
                        sh.u(1, 0);
                    }
                    sh.ue(0);
                    out.extend(sh.nal(0x41));
                }
            }
        }
        out
    }

    fn avc(slices: &[Slice]) -> Vec<FrameRecord> {
        extract_frames(Codec::Avc, &avc_stream(slices), 100, false)
            .unwrap()
            .0
    }

    fn periods(records: &[FrameRecord]) -> Vec<u32> {
        records.iter().map(|r| r.poc_period).collect()
    }

    /// (period, POC) of each record after the `--display-order` sort.
    fn display_order(mut records: Vec<FrameRecord>) -> Vec<(u32, Option<i64>)> {
        super::super::sort_display_order(&mut records);
        assert!(records.iter().enumerate().all(|(i, r)| r.index == i));
        records.iter().map(|r| (r.poc_period, r.pts)).collect()
    }

    /// AVC POC 0, -1 and 1 come out as 0, -1 and 1; -1 used to wrap to 2^64 - 1 (#840).
    #[test]
    fn an_avc_poc_below_zero_stays_negative() {
        let records = avc(&[IDR, p(15), p(1)]);
        assert_eq!(pts(&records), [Some(0), Some(-1), Some(1)]);
        assert!(records[0].key_frame);
    }

    /// Each IDR opens a POC period, so display order keeps GOPs apart: the second GOP's POC -1
    /// and 0 come after the first GOP's 2, not before it (#856).
    #[test]
    fn avc_display_order_keeps_each_idr_period_apart() {
        let records = avc(&[IDR, p(4), p(2), IDR, p(15), p(2)]);
        assert_eq!(periods(&records), [1, 1, 1, 2, 2, 2]);
        assert_eq!(
            display_order(records),
            [
                (1, Some(0)),
                (1, Some(2)),
                (1, Some(4)),
                (2, Some(-1)),
                (2, Some(0)),
                (2, Some(2)),
            ]
        );
    }

    /// `memory_management_control_operation` 5 restarts POC like an IDR (H.264 8.2.1), so it
    /// opens a period too; slices before the first IDR are period 0.
    #[test]
    fn avc_mmco5_opens_a_period() {
        let mmco5 = P {
            first_mb: 0,
            lsb: 6,
            mmco5: true,
        };
        let records = avc(&[p(3), IDR, p(4), mmco5, p(8)]);
        assert_eq!(periods(&records), [0, 1, 1, 2, 2]);
    }

    /// The second slice of a picture (first_mb_in_slice 1) is part of its picture's row, not a
    /// row of its own (#966), and so stays in the period its first slice opened.
    #[test]
    fn a_later_slice_of_a_picture_is_in_the_picture_s_row() {
        let idr1 = Idr {
            first_mb: 1,
            lsb: 0,
        };
        let p1 = P {
            first_mb: 1,
            lsb: 2,
            mmco5: false,
        };
        let data = avc_stream(&[IDR, idr1, p(2), p1]);
        let records = extract_frames(Codec::Avc, &data, 100, false).unwrap().0;
        assert_eq!(periods(&records), [1, 1]);
        assert_eq!(pts(&records), [Some(0), Some(2)]);
        let units = bitvue_engine::annex_b::find_nal_ranges(&data);
        // SPS, PPS, then two NAL units per picture
        for (record, pair) in records.iter().zip(units[2..].chunks(2)) {
            assert_eq!(record.offset as usize, pair[0].start_code);
            let ranges: Vec<_> = pair.iter().map(|u| (u.start_code, u.end)).collect();
            assert_eq!(record.parts, ranges);
            assert_eq!(
                record.size,
                ranges.iter().map(|(s, e)| e - s).sum::<usize>()
            );
        }
    }

    /// One row per picture, whatever its slice count; `--frames` limits pictures, not slices.
    #[test]
    fn rows_are_pictures_and_the_limit_counts_pictures() {
        let slice = |first_mb, lsb| P {
            first_mb,
            lsb,
            mmco5: false,
        };
        let data = avc_stream(&[IDR, slice(0, 2), slice(1, 2), slice(0, 4), slice(1, 4)]);
        let all = extract_frames(Codec::Avc, &data, 100, false).unwrap().0;
        assert_eq!(pts(&all), [Some(0), Some(2), Some(4)]);
        assert_eq!(all.iter().map(|r| r.index).collect::<Vec<_>>(), [0, 1, 2]);
        assert!(
            all[0].parts.is_empty(),
            "one NAL unit: offset and size say it"
        );
        for limit in 0..=4 {
            let some = extract_frames(Codec::Avc, &data, limit, false).unwrap().0;
            assert_eq!(some.len(), limit.min(3), "limit {limit}");
        }
    }

    /// The MD5 and size of a picture are over its slice NAL units only: an SEI between two of
    /// its slices is not part of it.
    #[test]
    fn a_picture_s_md5_and_size_skip_units_between_its_slices() {
        let slice = |first_mb| P {
            first_mb,
            lsb: 2,
            mmco5: false,
        };
        let clean = avc_stream(&[IDR, slice(0), slice(1)]);
        let units = bitvue_engine::annex_b::find_nal_ranges(&clean);
        // SPS, PPS, IDR, then the picture's two slices: put an SEI between them
        let (first, second) = (units[3], units[4]);
        let sei = [0u8, 0, 0, 1, 0x06, 0x05, 0x01, 0xAA, 0x80];
        let mut data = clean[..second.start_code].to_vec();
        data.extend_from_slice(&sei);
        data.extend_from_slice(&clean[second.start_code..]);
        let (first_start, first_end) = (first.start_code, first.end);
        let second_slice = &clean[second.start_code..];
        let (records, _) = extract_frames(Codec::Avc, &data, 100, true).unwrap();
        assert_eq!(records.len(), 2);
        let picture = &records[1];
        let vcl = [&data[first_start..first_end], second_slice].concat();
        assert_eq!(picture.size, vcl.len());
        assert_eq!(
            picture.md5_hex.as_deref(),
            Some(md5_hex([&vcl[..]]).as_str())
        );
        let gap = second.start_code - first_end; // zero bytes before the next start code
        assert_eq!(
            picture.parts,
            [
                (first_start, first_end),
                (first_end + gap + sei.len(), data.len())
            ]
        );
    }

    /// Slices without a PPS do not parse: their picture is a row of unknown type and POC, one
    /// row for both slices of one IdrPicFlag.
    #[test]
    fn a_picture_whose_slices_do_not_parse_is_one_row() {
        let data = [
            0, 0, 1, 0x65, 0x88, 0x80, // IDR slice, no parameter sets
            0, 0, 1, 0x65, 0x28, 0x80, // another
            0, 0, 1, 0x41, 0x88, 0x80, // P slice
        ];
        let (records, _) = extract_frames(Codec::Avc, &data, 100, false).unwrap();
        let rows: Vec<_> = records
            .iter()
            .map(|r| (r.frame_type.as_str(), r.pts, r.key_frame, r.size))
            .collect();
        assert_eq!(rows, [("?", None, true, 12), ("?", None, false, 6)]);
        assert_eq!(periods(&records), [1, 1]);
    }

    /// The MD5 of the parts is the MD5 of their bytes back to back.
    #[test]
    fn md5_of_parts_is_md5_of_the_concatenation() {
        assert_eq!(md5_hex([&b"ab"[..], b"", b"cd"]), md5_hex([&b"abcd"[..]]));
        assert_eq!(md5_hex([]), format!("{:x}", md5::compute(b"")));
    }

    /// x265 `--radl 2`: the RADL pictures (POC -1, -2) belong to the second IDR's period and are
    /// shown after the first GOP, before their IDR (#856).
    #[test]
    fn hevc_radl_pictures_sort_into_their_idr_s_period() {
        let (records, _) =
            extract_frames(Codec::Hevc, &clip("hevc_x265_radl_64x32.hevc"), 100, false).unwrap();
        assert_eq!(periods(&records), [1, 1, 2, 2, 2, 2, 2]);
        assert_eq!(
            display_order(records),
            [
                (1, Some(0)),
                (1, Some(1)),
                (2, Some(-2)),
                (2, Some(-1)),
                (2, Some(0)),
                (2, Some(1)),
                (2, Some(2)),
            ]
        );
    }

    /// x265 `--open-gop`: a CRA (POC 6) followed by RASL pictures 5 and 4. POC runs on through a
    /// CRA, so it opens no period and display order is 0..=8.
    #[test]
    fn hevc_a_cra_does_not_open_a_period() {
        let (records, _) = extract_frames(
            Codec::Hevc,
            &clip("hevc_x265_cra_rasl_64x32.hevc"),
            100,
            false,
        )
        .unwrap();
        let types: Vec<_> = records.iter().map(|r| r.frame_type.as_str()).collect();
        assert_eq!(
            types,
            ["IDR", "TrailR", "TrailR", "TrailN", "CRA", "RaslR", "RaslN", "TrailR", "TrailN"]
        );
        assert_eq!(periods(&records), [1; 9]);
        let order: Vec<_> = display_order(records).into_iter().map(|(_, p)| p).collect();
        assert_eq!(order, (0..=8).map(Some).collect::<Vec<_>>());
    }

    /// The same clip with the CRA's NAL type rewritten to BLA_W_LP (21 -> 16): a BLA sets
    /// PicOrderCntMsb to 0 (H.265 8.3.1), so it opens a period.
    #[test]
    fn hevc_a_bla_opens_a_period() {
        let mut data = clip("hevc_x265_cra_rasl_64x32.hevc");
        let cra = data
            .windows(4)
            .position(|w| w == [0, 0, 1, 21 << 1])
            .unwrap();
        data[cra + 3] = 16 << 1;
        let (records, _) = extract_frames(Codec::Hevc, &data, 100, false).unwrap();
        assert_eq!(periods(&records), [1, 1, 1, 1, 2, 2, 2, 2, 2]);
        // A BLA is listed by its own NAL type, not as a CRA.
        assert_eq!(records[4].frame_type, "BlaWLp");
    }

    /// `hevc_x265_cra_poc100_64x32.hevc` (CRA at POC 100, lsb 36, MaxPicOrderCntLsb 64) with
    /// `insert` spliced in before the CRA's start code.
    fn cra_poc100_with(insert: &[u8]) -> Vec<u8> {
        let data = clip("hevc_x265_cra_poc100_64x32.hevc");
        let cra = data
            .windows(4)
            .position(|w| w == [0, 0, 1, 21 << 1])
            .unwrap();
        let mut out = data[..cra].to_vec();
        out.extend_from_slice(insert);
        out.extend_from_slice(&data[cra..]);
        out
    }

    const EOS: [u8; 5] = [0, 0, 1, 36 << 1, 1];

    /// A CRA after an end of sequence NAL unit has NoRaslOutputFlag 1 (H.265 8.1.3), so its POC
    /// restarts at its lsb 36 and it opens a period: display order is the first 100 pictures,
    /// then 36..=39, not 36 interleaved with the first period's 36 (#925).
    #[test]
    fn hevc_a_cra_after_end_of_sequence_opens_a_period() {
        for eos in [&EOS[..], &[EOS, EOS].concat()] {
            let (records, _) =
                extract_frames(Codec::Hevc, &cra_poc100_with(eos), 200, false).unwrap();
            assert_eq!(records.len(), 104);
            let mut want = vec![1; 100];
            want.extend([2; 4]);
            assert_eq!(periods(&records), want);
            assert_eq!(records[100].frame_type, "CRA");
            assert!(!records[100].key_frame);
            let mut order: Vec<_> = (0..100).map(|p| (1, Some(p))).collect();
            order.extend((36..=39).map(|p| (2, Some(p))));
            assert_eq!(display_order(records), order);
        }
    }

    /// Without the EOS the same CRA continues the POC (100..=103) and stays in the IDR's period.
    #[test]
    fn hevc_a_mid_stream_cra_stays_in_its_period() {
        let (records, _) = extract_frames(Codec::Hevc, &cra_poc100_with(&[]), 200, false).unwrap();
        assert_eq!(periods(&records), [1; 104]);
        assert_eq!(
            pts(&records[100..]),
            [Some(100), Some(103), Some(102), Some(101)]
        );
    }

    /// The stream cut to its parameter sets and the CRA onward: the CRA is the first picture in
    /// the bitstream (NoRaslOutputFlag 1), so it opens period 1 just as a first IDR does.
    #[test]
    fn hevc_a_first_picture_cra_opens_a_period() {
        let data = clip("hevc_x265_cra_poc100_64x32.hevc");
        let idr = data
            .windows(4)
            .position(|w| w == [0, 0, 1, 20 << 1])
            .unwrap();
        let cra = data
            .windows(4)
            .position(|w| w == [0, 0, 1, 21 << 1])
            .unwrap();
        let mut cut = data[..idr].to_vec();
        cut.extend_from_slice(&data[cra..]);
        let (records, _) = extract_frames(Codec::Hevc, &cut, 100, false).unwrap();
        assert_eq!(periods(&records), [1; 4]);
        assert_eq!(pts(&records), [Some(36), Some(39), Some(38), Some(37)]);
        // Truncated inside the CRA's slice data: the header still parses, the period still opens.
        let (records, _) = extract_frames(Codec::Hevc, &cut[..idr + 40], 100, false).unwrap();
        assert_eq!(periods(&records), [1]);
    }

    /// `--frames` stops at the limit: the period count only covers the records kept.
    #[test]
    fn hevc_frame_limit_stops_before_the_period_after_eos() {
        let data = cra_poc100_with(&EOS);
        for (limit, last) in [(100, 1), (101, 2), (0, 0)] {
            let (records, _) = extract_frames(Codec::Hevc, &data, limit, false).unwrap();
            assert_eq!(records.len(), limit);
            assert_eq!(records.last().map_or(0, |r| r.poc_period), last);
        }
    }

    /// x265 `--slices 2`: 8 pictures of two segments each, one row each (#971), with FFmpeg's
    /// POC ("Decoded frame with POC", `bitvue-hevc` `x265_clip_oracle_test.rs`); the CRA is
    /// not the first picture, so all 8 are in the IDR's period.
    #[test]
    fn hevc_two_segment_pictures_are_one_row_each() {
        let (records, _) = extract_frames(
            Codec::Hevc,
            &clip("hevc_x265_slices_64x64.hevc"),
            100,
            false,
        )
        .unwrap();
        assert_eq!(pts(&records), [0, 3, 2, 1, 4, 7, 6, 5].map(Some));
        assert_eq!(periods(&records), [1; 8]);
        assert!(records.iter().all(|r| r.parts.len() == 2));
        let types: Vec<_> = records.iter().map(|r| r.frame_type.as_str()).collect();
        assert_eq!(types[..5], ["IDR", "TrailR", "TrailR", "TrailN", "CRA"]);
        // --frames counts pictures
        let (some, _) =
            extract_frames(Codec::Hevc, &clip("hevc_x265_slices_64x64.hevc"), 3, false).unwrap();
        assert_eq!(pts(&some), [Some(0), Some(3), Some(2)]);
    }

    /// A second slice segment of an IDR picture is part of its picture's row (#971), which keeps
    /// the period it opened: the RADL clip with the second IDR's NAL repeated,
    /// `first_slice_segment_in_pic_flag` cleared (a 64x32 picture is one CTB, so no
    /// `slice_segment_address` bits follow).
    #[test]
    fn hevc_a_later_slice_segment_is_in_its_picture_s_row() {
        let mut data = clip("hevc_x265_radl_64x32.hevc");
        let idr = data
            .windows(4)
            .position(|w| w == [0, 0, 1, 19 << 1])
            .unwrap()
            + 3;
        let end = idr + data[idr..].windows(3).position(|w| w == [0, 0, 1]).unwrap();
        let mut segment = vec![0, 0, 1];
        segment.extend_from_slice(&data[idr..end]);
        segment[5] &= 0x7f;
        let segment_len = segment.len();
        data.splice(end..end, segment);
        let (records, _) = extract_frames(Codec::Hevc, &data, 100, true).unwrap();
        assert_eq!(periods(&records), [1, 1, 2, 2, 2, 2, 2]);
        // the IDR row: both segments' NAL units (no start codes), back to back here
        let row = &records[2];
        assert_eq!(row.frame_type, "IDR");
        assert_eq!(row.offset as usize, idr);
        // the zero_byte of the next 4-byte start code is in `data[idr..end]`, not in the unit
        let zeros = data[idr..end].iter().rev().take_while(|&&b| b == 0).count();
        let first = (idr, end - zeros);
        let second = (end + 3, end + segment_len - zeros);
        assert_eq!(row.parts, [first, second]);
        assert_eq!(row.size, 2 * (end - zeros - idr));
        let bytes = [&data[first.0..first.1], &data[second.0..second.1]];
        assert_eq!(row.md5_hex.as_deref(), Some(md5_hex(bytes).as_str()));
    }

    /// Records with equal keys (the slices of one picture) keep their decode order, past the
    /// size where an unstable sort stops being an insertion sort.
    #[test]
    fn display_order_is_stable() {
        let mut records: Vec<_> = (0..100)
            .map(|i| FrameRecord {
                index: i,
                frame_type: String::new(),
                size: 0,
                pts: Some((i % 2) as i64),
                poc_period: 1,
                offset: i as u64,
                key_frame: false,
                md5_hex: None,
                parts: Vec::new(),
            })
            .collect();
        super::super::sort_display_order(&mut records);
        let offsets: Vec<_> = records.iter().map(|r| r.offset).collect();
        let expected: Vec<u64> = (0..100).step_by(2).chain((1..100).step_by(2)).collect();
        assert_eq!(offsets, expected);
    }

    /// Codecs without POC stay in period 0 and sort by timestamp alone.
    #[test]
    fn ivf_codecs_have_no_poc_period() {
        let (records, _) =
            extract_frames(Codec::Av1, &clip("av1_aomenc_33x17_420.ivf"), 100, false).unwrap();
        assert!(records.iter().all(|r| r.poc_period == 0));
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
