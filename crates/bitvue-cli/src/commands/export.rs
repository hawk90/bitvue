//! Export analysis results to file

use anyhow::{Context, Result};
use bitvue_av1_codec::{ObuIterator, ObuType};
use bitvue_engine::Codec;
use bitvue_formats::container::{detect_container_format, ContainerFormat};
use bitvue_formats::mkv::parse_mkv;
use bitvue_formats::mp4::parse_mp4;
use serde::Serialize;
use std::path::PathBuf;

/// Serializable frame record exported to file
#[derive(Debug, Serialize)]
struct ExportFrame {
    index: usize,
    frame_type: String,
    size: usize,
    pts: Option<u64>,
    offset: u64,
    key_frame: bool,
    temporal_id: Option<u8>,
}

/// Top-level export document
#[derive(Debug, Serialize)]
struct ExportDocument {
    file: String,
    container: String,
    frame_count: usize,
    frames: Vec<ExportFrame>,
}

pub fn run(file_path: PathBuf, output: PathBuf, format: &str) -> Result<()> {
    if !file_path.exists() {
        anyhow::bail!("File not found: {}", file_path.display());
    }

    let file_data = std::fs::read(&file_path)
        .with_context(|| format!("Failed to read file: {}", file_path.display()))?;

    let container = detect_container_format(&file_path).unwrap_or(ContainerFormat::Unknown);

    let frames = match container {
        ContainerFormat::IVF => collect_ivf_frames(&file_data)?,
        ContainerFormat::MP4 => collect_mp4_frames(&file_data)?,
        ContainerFormat::Matroska => collect_mkv_frames(&file_data)?,
        ContainerFormat::AnnexB => {
            let codec = super::annex_b_codec(&file_path, &file_data).ok_or_else(|| {
                anyhow::anyhow!("Cannot tell the codec of {}", file_path.display())
            })?;
            collect_annex_b_frames(codec, &file_data)?
        }
        _ => {
            anyhow::bail!(
                "Export is not yet supported for container format {:?}",
                container
            );
        }
    };

    let doc = ExportDocument {
        file: file_path.display().to_string(),
        container: format!("{:?}", container),
        frame_count: frames.len(),
        frames,
    };

    let output_str = match format {
        "csv" => render_csv(&doc),
        "markdown" | "md" => render_markdown(&doc),
        _ => {
            // Default: JSON
            serde_json::to_string_pretty(&doc).context("JSON serialization failed")?
        }
    };

    std::fs::write(&output, &output_str)
        .with_context(|| format!("Failed to write output: {}", output.display()))?;

    println!(
        "Exported {} frames to {} (format: {})",
        doc.frame_count,
        output.display(),
        format
    );

    Ok(())
}

fn collect_ivf_frames(data: &[u8]) -> Result<Vec<ExportFrame>> {
    let (header, frames, _) = super::read_ivf_packets(data, "IVF")?;

    let mut offset = u64::from(header.header_size); // file header (32 in practice)
    let mut records = Vec::with_capacity(frames.len());

    for (idx, frame) in frames.iter().enumerate() {
        let frame_offset = offset + 12; // past per-frame header
        let (frame_type, temporal_id) = resolve_av1_frame_type(&frame.data);
        let key_frame = frame_type == "I";

        records.push(ExportFrame {
            index: idx,
            frame_type,
            size: frame.size as usize,
            pts: Some(frame.timestamp),
            offset: frame_offset,
            key_frame,
            temporal_id,
        });

        offset += 12 + frame.size as u64;
    }

    Ok(records)
}

fn collect_mp4_frames(data: &[u8]) -> Result<Vec<ExportFrame>> {
    let info = parse_mp4(data).map_err(|e| anyhow::anyhow!("MP4 parse error: {}", e))?;

    let key_frame_set: std::collections::HashSet<u32> = info.key_frames.iter().copied().collect();
    let mut records = Vec::with_capacity(info.sample_count);

    for idx in 0..info.sample_count {
        let size = info.sample_sizes.get(idx).copied().unwrap_or(0) as usize;
        let pts = info.presentation_timestamps.get(idx).copied();
        let offset = info.sample_offsets.get(idx).copied().unwrap_or(0);
        let key_frame = key_frame_set.contains(&((idx as u32) + 1));
        let frame_type = if key_frame { "I" } else { "P" }.to_string();

        records.push(ExportFrame {
            index: idx,
            frame_type,
            size,
            pts,
            offset,
            key_frame,
            temporal_id: None,
        });
    }

    Ok(records)
}

fn collect_mkv_frames(data: &[u8]) -> Result<Vec<ExportFrame>> {
    let info = parse_mkv(data).map_err(|e| anyhow::anyhow!("MKV parse error: {}", e))?;

    let key_frame_set: std::collections::HashSet<u32> = info.key_frames.iter().copied().collect();

    // Determine frame types based on codec and key-frame flag
    let codec = info.codec_id.as_deref().unwrap_or("unknown");
    let mut offset: u64 = 0;
    let mut records = Vec::with_capacity(info.sample_count);

    for (idx, sample) in info.samples.iter().enumerate() {
        // key_frames are 1-based, as in the MP4 path (0-based lookup marked the frame before)
        let key_frame = key_frame_set.contains(&((idx as u32) + 1));
        let frame_type = resolve_mkv_frame_type(sample, codec, key_frame);
        let pts = info.timestamps.get(idx).copied().flatten();

        records.push(ExportFrame {
            index: idx,
            frame_type,
            size: sample.len(),
            pts,
            offset,
            key_frame,
            temporal_id: None,
        });

        offset += sample.len() as u64;
    }

    Ok(records)
}

fn resolve_mkv_frame_type(data: &[u8], codec: &str, key_frame: bool) -> String {
    // For AV1, inspect OBU frame type
    if codec == "V_AV1" {
        let (ft, _) = resolve_av1_frame_type(data);
        return ft;
    }

    // For H.264 / HEVC: first byte after any length prefix contains NAL type
    // MKV stores in AVCC/HVCC (length-prefixed) format with 4-byte length field
    if (codec.contains("AVC") || codec.contains("H264")) && data.len() >= 5 {
        let nal_type = data[4] & 0x1F; // H.264 NAL type (5 bits)
        return match nal_type {
            5 => "I".to_string(), // IDR
            1 => "P".to_string(), // Non-IDR
            _ => {
                if key_frame {
                    "I".to_string()
                } else {
                    "P".to_string()
                }
            }
        };
    }
    if (codec.contains("HEVC") || codec.contains("H265")) && data.len() >= 6 {
        let nal_type = (data[4] >> 1) & 0x3F; // HEVC NAL type (6 bits)
        return match nal_type {
            19..=21 => "I".to_string(), // IDR
            1..=3 => "P".to_string(),
            _ => {
                if key_frame {
                    "I".to_string()
                } else {
                    "P".to_string()
                }
            }
        };
    }

    if key_frame {
        "I".to_string()
    } else {
        "P".to_string()
    }
}

/// Collect frames from an Annex B byte-stream of `codec` (H.264 or HEVC raw bitstream).
///
/// The NAL unit header is read the way `codec` lays it out, never both ways at once (an H.264
/// byte can read as an HEVC slice type and the other way round, #965). `offset` is where the
/// frame's first start code begins.
///
/// - H.264: one frame per picture of [`bitvue_avc::frames::pictures`] (#966: it was one per
///   slice NAL unit, and data partitions were no frame), typed by its first parsed slice (`?`
///   when none parses); `size` is the bytes of its VCL NAL units, start codes included.
/// - HEVC: one frame per slice NAL unit of type TRAIL_R or IDR (the other slice types are
///   #515); `size` runs to the end of the unit (without the zero bytes in front of the next
///   start code).
fn collect_annex_b_frames(codec: Codec, data: &[u8]) -> Result<Vec<ExportFrame>> {
    let records = match codec {
        Codec::Avc => collect_avc_pictures(data)?,
        Codec::Hevc => collect_hevc_slices(data),
        other => anyhow::bail!("Export is not yet supported for {other} Annex B streams"),
    };
    if records.is_empty() {
        anyhow::bail!("No slice NAL units found in Annex B stream");
    }
    Ok(records)
}

fn collect_avc_pictures(data: &[u8]) -> Result<Vec<ExportFrame>> {
    use bitvue_avc::frames::{pictures, AvcFrameType};
    let stream =
        bitvue_avc::parse_avc(data).map_err(|e| anyhow::anyhow!("AVC parse error: {e}"))?;
    Ok(pictures(&stream)
        .iter()
        .enumerate()
        .map(|(index, picture)| ExportFrame {
            index,
            frame_type: picture
                .first_slice(&stream)
                .map_or("?", |s| {
                    AvcFrameType::from_slice_type(s.header.slice_type).as_str()
                })
                .to_string(),
            size: picture.size(&stream),
            pts: None, // Annex B has no PTS
            offset: picture.offset(&stream) as u64,
            key_frame: picture.is_idr,
            temporal_id: None,
        })
        .collect())
}

fn collect_hevc_slices(data: &[u8]) -> Vec<ExportFrame> {
    let mut records = Vec::new();
    for unit in bitvue_engine::annex_b::find_nal_ranges(data) {
        let key_frame = match (data[unit.start] >> 1) & 0x3F {
            1 => false,
            19..=21 => true,
            _ => continue,
        };
        records.push(ExportFrame {
            index: records.len(),
            frame_type: if key_frame { "I" } else { "P" }.to_string(),
            size: unit.end - unit.start_code,
            pts: None, // Annex B has no PTS
            offset: unit.start_code as u64,
            key_frame,
            temporal_id: None,
        });
    }
    records
}

fn resolve_av1_frame_type(frame_data: &[u8]) -> (String, Option<u8>) {
    let mut frame_type = "?".to_string();
    let mut temporal_id: Option<u8> = None;

    for obu in ObuIterator::new(frame_data).flatten() {
        if matches!(obu.header.obu_type, ObuType::Frame | ObuType::FrameHeader) {
            if let Some(ft) = obu.frame_type {
                frame_type = ft.as_str().to_string();
            }
            // temporal_id is in the OBU extension header (0 means no extension / base layer)
            temporal_id = Some(obu.header.temporal_id);
        }
    }

    (frame_type, temporal_id)
}

fn render_csv(doc: &ExportDocument) -> String {
    let mut out = String::from("index,frame_type,size,pts,offset,key_frame,temporal_id\n");
    for f in &doc.frames {
        out.push_str(&format!(
            "{},{},{},{},{},{},{}\n",
            f.index,
            f.frame_type,
            f.size,
            f.pts.map(|v| v.to_string()).unwrap_or_default(),
            f.offset,
            f.key_frame,
            f.temporal_id.map(|v| v.to_string()).unwrap_or_default(),
        ));
    }
    out
}

fn render_markdown(doc: &ExportDocument) -> String {
    let mut out = format!(
        "# Bitvue Export\n\n**File:** {}\n**Container:** {}\n**Frames:** {}\n\n",
        doc.file, doc.container, doc.frame_count
    );
    out.push_str("| Index | Type | Size | PTS | Offset | KeyFrame |\n");
    out.push_str("|-------|------|------|-----|--------|----------|\n");
    for f in &doc.frames {
        out.push_str(&format!(
            "| {} | {} | {} | {} | {} | {} |\n",
            f.index,
            f.frame_type,
            f.size,
            f.pts
                .map(|v| v.to_string())
                .unwrap_or_else(|| "-".to_string()),
            f.offset,
            f.key_frame,
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frames(data: &[u8]) -> Vec<(String, usize, u64)> {
        collect_annex_b_frames(Codec::Avc, data)
            .unwrap()
            .into_iter()
            .map(|f| (f.frame_type, f.size, f.offset))
            .collect()
    }

    #[test]
    fn annex_b_frames_report_the_start_code_offset_and_exact_size() {
        let data = [
            0, 0, 0, 1, 0x67, 0x42, // SPS: not a frame
            0, 0, 0, 1, 0x65, 0x88, 0x84, // IDR (4-byte code)
            0, 0, 0, 1, 0x41, 0x9A, 0,
            0, // P: the 0 before `00 00 01` is its zero_byte, 2 trailing
        ];
        // no parameter sets: the slices do not parse, so their type is unknown; IdrPicFlag
        // differs, so they are two pictures
        assert_eq!(
            frames(&data),
            vec![("?".to_string(), 7, 6), ("?".to_string(), 6, 13)]
        );
    }

    #[test]
    fn annex_b_frame_after_back_to_back_start_codes_is_not_lost() {
        let data = [0, 0, 1, 0, 0, 1, 0x65, 0x88];
        assert_eq!(frames(&data), vec![("?".to_string(), 5, 3)]);
    }

    fn clip_frames(name: &str) -> Vec<ExportFrame> {
        let path = format!("{}/../../test_data/{name}", env!("CARGO_MANIFEST_DIR"));
        collect_annex_b_frames(Codec::Avc, &std::fs::read(path).unwrap()).unwrap()
    }

    /// #966: one frame per picture. The clip's 8 pictures of 4 slices each used to be 32 frames.
    /// Sizes of the P pictures are FFmpeg's packet sizes (`ffprobe -show_entries packet=size`:
    /// 1843 260 241 180 1342 272 247 168; the I packets also hold the SPS, PPS and SEI).
    #[test]
    fn h264_frames_are_pictures() {
        let frames = clip_frames("avc_x264_baseline_slices4_64x64.h264");
        let rows: Vec<_> = frames
            .iter()
            .map(|f| (f.frame_type.as_str(), f.size, f.key_frame))
            .collect();
        assert_eq!(
            rows,
            [
                ("I", 1175, true),
                ("P", 260, false),
                ("P", 241, false),
                ("P", 180, false),
                ("I", 1306, true),
                ("P", 272, false),
                ("P", 247, false),
                ("P", 168, false),
            ]
        );
        assert!(frames.iter().enumerate().all(|(i, f)| f.index == i));
        // the same pictures with their slices reordered: same frames, other offsets
        let aso = clip_frames("avc_x264_baseline_aso_64x64.h264");
        let sizes = |f: &[ExportFrame]| f.iter().map(|f| f.size).collect::<Vec<_>>();
        assert_eq!(sizes(&aso), sizes(&frames));
    }

    /// Oracle: `ffprobe -select_streams v -show_entries packet=pts,flags,size -of csv` on
    /// `sample_vp9.mkv`: one key frame, the first (6975 bytes at pts 0); then 3029 at 33. The
    /// 1-based key frame numbers used to be looked up 0-based, marking frame 0 as a delta frame
    /// and frame 1 (the second) as the key frame.
    #[test]
    fn mkv_key_frame_is_the_frame_ffprobe_flags() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../test_data/sample_vp9.mkv"
        );
        let records = collect_mkv_frames(&std::fs::read(path).unwrap()).unwrap();
        assert_eq!(records.len(), 60);
        let keys: Vec<usize> = records
            .iter()
            .filter(|r| r.key_frame)
            .map(|r| r.index)
            .collect();
        assert_eq!(keys, [0]);
        let first: Vec<(usize, Option<u64>)> =
            records[..2].iter().map(|r| (r.size, r.pts)).collect();
        assert_eq!(first, [(6975, Some(0)), (3029, Some(33))]);
    }

    /// The first packet starts after the IVF header's header_size (here 40), not at 32.
    #[test]
    fn ivf_offsets_start_after_the_declared_header_size() {
        let mut ivf = b"DKIF".to_vec();
        ivf.extend(0u16.to_le_bytes());
        ivf.extend(40u16.to_le_bytes());
        ivf.extend(b"AV01");
        ivf.extend([0; 20]);
        ivf.extend([0xEE; 8]); // header bytes past the 32 the format names
        for payload in [&[0x12, 0x00][..], &[0x12, 0x00, 0x00]] {
            ivf.extend((payload.len() as u32).to_le_bytes());
            ivf.extend(0u64.to_le_bytes());
            ivf.extend(payload);
        }
        let offsets: Vec<u64> = collect_ivf_frames(&ivf)
            .unwrap()
            .iter()
            .map(|r| r.offset)
            .collect();
        assert_eq!(offsets, [40 + 12, 40 + 12 + 2 + 12]);
    }

    #[test]
    fn annex_b_without_slices_is_an_error() {
        assert!(collect_annex_b_frames(Codec::Avc, &[0, 0, 0, 1, 0x67, 0x42]).is_err());
        assert!(collect_annex_b_frames(Codec::Avc, &[]).is_err());
        assert!(collect_annex_b_frames(Codec::Hevc, &[]).is_err());
    }

    /// #965: each codec's header is read only its own way. `02 01` is an HEVC TRAIL_R slice and,
    /// read as H.264, a slice data partition A (2); `26 01` is an HEVC IDR_W_RADL and an H.264
    /// SEI (6); `41 9A` is an H.264 P slice and an HEVC VPS (32).
    #[test]
    fn annex_b_nal_headers_are_read_as_the_stream_codec_only() {
        let data = [
            0, 0, 1, 0x26, 0x01, 0xAF, // HEVC IDR / H.264 SEI
            0, 0, 1, 0x02, 0x01, 0xD0, // HEVC TRAIL_R / H.264 partition A
            0, 0, 1, 0x41, 0x9A, 0x01, // H.264 P / HEVC VPS
            0, 0, 1, 0x65, 0x88, 0x84, // H.264 IDR / HEVC unspecified 50
        ];
        let types = |codec| -> Vec<(String, u64)> {
            collect_annex_b_frames(codec, &data)
                .unwrap()
                .into_iter()
                .map(|f| (f.frame_type, f.offset))
                .collect()
        };
        assert_eq!(
            types(Codec::Hevc),
            [("I".to_string(), 0), ("P".to_string(), 6)]
        );
        // H.264: the partition A and the P slice (neither parses: no parameter sets) are one
        // non-IDR picture, the IDR slice another
        assert_eq!(
            types(Codec::Avc),
            [("?".to_string(), 6), ("?".to_string(), 18)]
        );
        let e = collect_annex_b_frames(Codec::Vvc, &data).unwrap_err();
        assert!(e.to_string().contains("H.266"), "{e}");
    }
}
