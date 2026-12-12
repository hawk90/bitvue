//! Validate bitstream syntax

use anyhow::{Context, Result};
use bitvue_av1_codec::{
    parse_all_obus_resilient, parse_ivf_header, parse_ivf_packets, IvfPackets, ObuType,
};
use bitvue_engine::StreamId;
use bitvue_formats::container::{detect_container_format, ContainerFormat};
use std::path::PathBuf;

pub fn run(file_path: PathBuf, strict: bool) -> Result<()> {
    if !file_path.exists() {
        anyhow::bail!("File not found: {}", file_path.display());
    }

    let file_data = std::fs::read(&file_path)
        .with_context(|| format!("Failed to read file: {}", file_path.display()))?;

    let container = detect_container_format(&file_path).unwrap_or(ContainerFormat::Unknown);

    println!("Validating: {}", file_path.display());
    println!("Container:  {:?}", container);

    let mut errors: Vec<String> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();

    match container {
        ContainerFormat::IVF => validate_ivf(&file_data, &mut errors, &mut warnings),
        ContainerFormat::MP4 => validate_mp4(&file_data, &mut errors, &mut warnings),
        ContainerFormat::Unknown => {
            warnings
                .push("Could not detect container format — performing raw OBU scan".to_string());
            validate_raw_obus(&file_data, &mut errors, &mut warnings);
        }
        _ => {
            warnings.push(format!(
                "Validation not fully implemented for {:?}; checking file accessibility only",
                container
            ));
        }
    }

    // Report
    if errors.is_empty() && warnings.is_empty() {
        println!("Status: OK — no errors or warnings found");
    } else {
        for w in &warnings {
            println!("WARNING: {}", w);
        }
        for e in &errors {
            println!("ERROR:   {}", e);
        }

        if !errors.is_empty() {
            println!(
                "\nValidation FAILED ({} error(s), {} warning(s))",
                errors.len(),
                warnings.len()
            );
            if strict {
                anyhow::bail!("Validation failed with {} error(s)", errors.len());
            }
        } else {
            println!("\nValidation PASSED with {} warning(s)", warnings.len());
        }
    }

    Ok(())
}

fn validate_ivf(data: &[u8], errors: &mut Vec<String>, warnings: &mut Vec<String>) {
    // Check IVF header
    match parse_ivf_header(data) {
        Err(e) => {
            errors.push(format!("IVF header parse error: {}", e));
            return;
        }
        Ok(header) => {
            if header.version != 0 {
                warnings.push(format!(
                    "IVF header version {} (expected 0)",
                    header.version
                ));
            }
            if header.header_size != 32 {
                warnings.push(format!(
                    "IVF header_size {} (expected 32)",
                    header.header_size
                ));
            }
            let fourcc = std::str::from_utf8(&header.fourcc).unwrap_or("????");
            if bitvue_engine::Codec::from_ivf_fourcc(&header.fourcc).is_none()
                && &header.fourcc != b"VP80"
            {
                warnings.push(format!("Unknown FourCC: {} — may not be decodable", fourcc));
            }
        }
    }

    // Parse frames
    match parse_ivf_packets(data) {
        Err(e) => {
            errors.push(format!("IVF frame parsing error: {}", e));
        }
        Ok(IvfPackets {
            header,
            frames,
            truncation,
        }) => {
            // A cut or garbage packet size: the packets before it are still checked (#928).
            if let Some(cut) = truncation {
                errors.push(cut.to_string());
            }
            if header.frame_count as usize != frames.len() {
                warnings.push(format!(
                    "IVF header declares {} frames but {} were parsed",
                    header.frame_count,
                    frames.len()
                ));
            }

            // For AV1, validate OBU structure in each frame
            if bitvue_engine::Codec::from_ivf_fourcc(&header.fourcc)
                == Some(bitvue_engine::Codec::Av1)
            {
                let mut seq_header_seen = false;
                for (idx, frame) in frames.iter().enumerate() {
                    let (parsed, diagnostics) = parse_all_obus_resilient(&frame.data, StreamId::A);
                    let failed = diagnostics.len();
                    if failed > 0 {
                        errors.push(format!("Frame {}: {} OBU(s) failed to parse", idx, failed));
                    }
                    for obu in &parsed {
                        if obu.header.obu_type == ObuType::SequenceHeader {
                            seq_header_seen = true;
                        }
                    }
                }
                if !seq_header_seen {
                    warnings.push("No AV1 sequence header OBU found in bitstream".to_string());
                }
            }
        }
    }
}

fn validate_mp4(data: &[u8], errors: &mut Vec<String>, warnings: &mut Vec<String>) {
    use bitvue_formats::mp4::parse_mp4;
    match parse_mp4(data) {
        Err(e) => {
            errors.push(format!("MP4 parse error: {}", e));
        }
        Ok(info) => {
            if info.codec.is_none() {
                warnings.push("No codec information found in MP4 file".to_string());
            }
            if info.sample_count == 0 {
                warnings.push("MP4 file contains no samples".to_string());
            }
            if info.timescale == 0 {
                warnings.push("MP4 timescale is zero — timestamps will be invalid".to_string());
            }
            if info.sample_offsets.len() != info.sample_sizes.len() && info.sample_offsets.len() > 1
            {
                warnings.push(format!(
                    "Offset count ({}) does not match size count ({})",
                    info.sample_offsets.len(),
                    info.sample_sizes.len()
                ));
            }
        }
    }
}

fn validate_raw_obus(data: &[u8], errors: &mut Vec<String>, warnings: &mut Vec<String>) {
    let (parsed, diagnostics) = parse_all_obus_resilient(data, StreamId::A);
    let failed = diagnostics.len();

    if parsed.is_empty() {
        errors.push("No valid OBUs found in file".to_string());
        return;
    }
    if failed > 0 {
        errors.push(format!("{} OBU(s) failed to parse", failed));
    }
    let has_seq = parsed
        .iter()
        .any(|o| o.header.obu_type == ObuType::SequenceHeader);
    if !has_seq {
        warnings.push("No sequence header OBU found".to_string());
    }
    println!("OBUs parsed: {} ok, {} diagnostics", parsed.len(), failed);
}

#[cfg(test)]
mod tests {
    use super::validate_ivf;

    const CLIP: &[u8] = include_bytes!("../../../../test_data/av1_aomenc_33x17_420.ivf");

    fn validate(data: &[u8]) -> (Vec<String>, Vec<String>) {
        let (mut errors, mut warnings) = (Vec::new(), Vec::new());
        validate_ivf(data, &mut errors, &mut warnings);
        (errors, warnings)
    }

    /// #928: a clip cut inside its last payload, or with a garbage packet size after its last
    /// packet, is one error naming the cut; the whole packets before it are still checked (no
    /// OBU errors) instead of the file being one "IVF frame parsing error".
    #[test]
    fn a_cut_or_a_garbage_packet_size_is_one_error_and_the_earlier_packets_are_checked() {
        assert_eq!(validate(CLIP), (vec![], vec![]));

        let (errors, warnings) = validate(&CLIP[..CLIP.len() - 1]);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(errors[0].starts_with("IVF packet 2 at byte "), "{errors:?}");
        assert!(
            errors[0].ends_with("payload bytes, packet dropped"),
            "{errors:?}"
        );
        assert_eq!(
            warnings,
            ["IVF header declares 3 frames but 2 were parsed".to_string()]
        );

        let mut garbage = CLIP.to_vec();
        garbage.extend(u32::MAX.to_le_bytes());
        let (errors, warnings) = validate(&garbage);
        assert_eq!(
            errors,
            [format!(
                "IVF packet 3 at byte {}: 4 of the 12 header bytes, packet dropped",
                CLIP.len()
            )]
        );
        assert!(warnings.is_empty(), "{warnings:?}");
        garbage.extend([0; 8]);
        let (errors, _) = validate(&garbage);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(
            errors[0].contains("size 4294967295 exceeds the maximum"),
            "{errors:?}"
        );
    }
}
