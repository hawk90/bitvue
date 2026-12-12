//! CLI command implementations

pub mod analyze;
pub mod batch;
pub mod bd_rate;
pub mod decode;
pub mod evidence_diff;
pub mod export;
pub mod frames;
pub mod info;
pub mod quality;
pub mod validate;

/// The codec of a raw Annex B file: what its NAL unit headers say
/// ([`bitvue_engine::annex_b::detect_codec`]), else what its extension says, else `None`.
pub(crate) fn annex_b_codec(path: &std::path::Path, data: &[u8]) -> Option<bitvue_engine::Codec> {
    bitvue_engine::annex_b::detect_codec(data).or_else(|| {
        path.extension()
            .and_then(|ext| ext.to_str())
            .and_then(bitvue_engine::Codec::from_annex_b_extension)
    })
}

/// The data starts like an Annex B byte stream: zero bytes (`leading_zero_8bits`, `zero_byte`)
/// and then `00 00 01` (B.2).
pub(crate) fn starts_with_start_code(data: &[u8]) -> bool {
    let zeros = data.iter().take_while(|&&b| b == 0).count();
    zeros >= 2 && data.get(zeros) == Some(&1)
}

/// The packets of an IVF file, for the commands that list or decode them. Only a missing or
/// foreign file header is an error (`<what> parse error: ...`). A packet cut short or a garbage
/// packet size ends the list there, keeping the packets before it (as the dav1d CLI does), and is
/// printed as a warning on stderr (#928). Returns whether there was such a cut.
pub(crate) fn read_ivf_packets(
    data: &[u8],
    what: &str,
) -> anyhow::Result<(
    bitvue_av1_codec::IvfHeader,
    Vec<bitvue_av1_codec::IvfFrame>,
    bool,
)> {
    let packets = bitvue_av1_codec::parse_ivf_packets(data)
        .map_err(|e| anyhow::anyhow!("{what} parse error: {e}"))?;
    if let Some(cut) = &packets.truncation {
        eprintln!("Warning: {cut}");
    }
    Ok((packets.header, packets.frames, packets.truncation.is_some()))
}
