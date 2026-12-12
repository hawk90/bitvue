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
