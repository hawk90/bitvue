//! `read_frames` on the committed decoder model clip with OBUs spliced in, and `in_operating_point`
//! against spec 7.1 `drop_obu` for every operating point and layer.

use super::*;
use crate::{Obu, ObuHeader};
use std::sync::Arc;

const WITH_MODEL: &[u8] = include_bytes!("../../../../test_data/av1_aomenc_decoder_model.ivf");

fn packets() -> Vec<Vec<u8>> {
    let (_hdr, frames) = crate::ivf::parse_ivf_frames(WITH_MODEL).unwrap();
    frames.iter().map(|f| f.data.to_vec()).collect()
}

fn read(packets: &[Vec<u8>]) -> Result<(SequenceHeader, Vec<FrameRecord>), String> {
    read_frames(packets.iter().map(Vec::as_slice))
}

/// An OBU with a size field: `obu_type`, an extension header when `layer` is `(temporal,
/// spatial)`, and `payload`.
fn obu_bytes(obu_type: u8, layer: Option<(u8, u8)>, payload: &[u8]) -> Vec<u8> {
    let mut out = vec![(obu_type << 3) | (u8::from(layer.is_some()) << 2) | 0b10];
    if let Some((temporal, spatial)) = layer {
        out.push((temporal << 5) | (spatial << 3));
    }
    out.extend(crate::encode_uleb128(payload.len() as u64));
    out.extend_from_slice(payload);
    out
}

const PADDING: u8 = 15;
const TILE_GROUP: u8 = 4;

fn bits(bytes: &[u8]) -> u64 {
    bytes.len() as u64 * 8
}

fn coded_bits(records: &[FrameRecord]) -> Vec<u64> {
    records.iter().map(|r| r.coded_bits).collect()
}

/// Spec 7.1: an OBU is dropped when the operating point has layers (`idc` != 0), the OBU has an
/// extension, it is neither a sequence header nor a temporal delimiter, and its temporal or spatial
/// layer is not in the point.
fn spec_drop_obu(idc: u16, obu_type: ObuType, extension: bool, temporal: u8, spatial: u8) -> bool {
    obu_type != ObuType::SequenceHeader
        && obu_type != ObuType::TemporalDelimiter
        && idc != 0
        && extension
        && ((idc >> temporal) & 1 == 0 || (idc >> (spatial + 8)) & 1 == 0)
}

#[test]
fn an_obu_is_in_the_operating_point_exactly_when_drop_obu_keeps_it() {
    let types: Vec<ObuType> = (0..16).map(|t| ObuType::from_u8(t).unwrap()).collect();
    let mut obu = Obu {
        header: ObuHeader {
            obu_type: ObuType::Padding,
            has_extension: false,
            has_size: true,
            temporal_id: 0,
            spatial_id: 0,
            header_size: 1,
        },
        payload_size: 0,
        total_size: 0,
        offset: 0,
        payload: Arc::from([]),
        frame_type: None,
        frame_header: None,
    };
    let mut dropped = 0usize;
    for idc in 0..(1u16 << 12) {
        for &obu_type in &types {
            for extension in [false, true] {
                for temporal in 0..8u8 {
                    for spatial in 0..4u8 {
                        obu.header.obu_type = obu_type;
                        obu.header.has_extension = extension;
                        obu.header.temporal_id = temporal;
                        obu.header.spatial_id = spatial;
                        let want = !spec_drop_obu(idc, obu_type, extension, temporal, spatial);
                        if in_operating_point(idc, &obu) != want {
                            panic!(
                                "idc {idc:#x} {obu_type:?} ext {extension} t{temporal} s{spatial}"
                            );
                        }
                        dropped += usize::from(!want);
                    }
                }
            }
        }
    }
    // both outcomes are exercised many times over
    assert!(dropped > 1_000_000, "{dropped}");
}

/// The committed clip: one frame per packet, every byte in some DFG.
#[test]
fn every_byte_of_the_clip_is_in_the_dfg_of_its_packet() {
    let packets = packets();
    let (_, records) = read(&packets).unwrap();
    assert_eq!(
        coded_bits(&records),
        packets.iter().map(|p| bits(p)).collect::<Vec<_>>()
    );
}

/// A tile group extends the DFG of the frame still open, even from the next packet (the frame ends
/// at its last tile group); one before the stream's first frame (no frame open) goes to that frame
/// like any other OBU; OBUs after the last frame belong to no DFG.
#[test]
fn tile_groups_extend_the_open_frame_and_trailing_obus_count_for_none() {
    let mut packets = packets();
    let clean = coded_bits(&read(&packets).unwrap().1);
    let tile_group = obu_bytes(TILE_GROUP, None, &[1, 2, 3]);
    let padding = obu_bytes(PADDING, None, &[0; 5]);
    // packet 0: a tile group in front of everything, before any frame is open
    let mut first = tile_group.clone();
    first.extend(&packets[0]);
    packets[0] = first;
    // packet 1: a tile group in front of its frame (frame 0 is still open) and one after it
    let mut second = tile_group.clone();
    second.extend(&packets[1]);
    second.extend(&tile_group);
    packets[1] = second;
    // packet 2: padding after the last frame of the stream
    packets[2].extend(&padding);
    let records = read(&packets).unwrap().1;
    assert_eq!(
        coded_bits(&records),
        vec![
            clean[0] + 2 * bits(&tile_group),
            clean[1] + bits(&tile_group),
            clean[2],
        ]
    );
    // a padding OBU in front of a packet's frame belongs to that frame, unlike a tile group
    let mut packets = self::packets();
    let mut second = padding.clone();
    second.extend(&packets[1]);
    packets[1] = second;
    let records = read(&packets).unwrap().1;
    assert_eq!(
        coded_bits(&records),
        vec![clean[0], clean[1] + bits(&padding), clean[2]]
    );
}

/// The first sequence header is the one the model uses; a repeated one is only bits.
#[test]
fn a_repeated_sequence_header_counts_towards_the_next_frame() {
    let mut packets = packets();
    let clean = read(&packets).unwrap();
    let seq_obu = crate::parse_all_obus(&packets[0])
        .unwrap()
        .into_iter()
        .find(|o| o.header.obu_type == ObuType::SequenceHeader)
        .unwrap();
    assert!(!seq_obu.payload.is_empty());
    // a repeat that does not even parse: it would be an error if it were read
    let repeat = obu_bytes(1, None, &[0xFF; 4]);
    assert!(crate::parse_sequence_header(&[0xFF; 4]).is_err());
    let mut second = repeat.clone();
    second.extend(&packets[1]);
    packets[1] = second;
    let (seq, records) = read(&packets).unwrap();
    assert_eq!(seq.operating_points.len(), clean.0.operating_points.len());
    assert_eq!(seq.max_frame_width, clean.0.max_frame_width);
    assert_eq!(
        coded_bits(&records),
        vec![
            clean.1[0].coded_bits,
            clean.1[1].coded_bits + bits(&repeat),
            clean.1[2].coded_bits
        ]
    );
}

/// Bit offset of `operating_point_idc[ 0 ]` in packet 0, from the syntax tree of its sequence
/// header.
fn idc_bit_offset(packet: &[u8]) -> u64 {
    let models = crate::parse_bitstream_syntax(packet).unwrap();
    models
        .iter()
        .flat_map(|m| m.nodes.values())
        .find(|n| {
            n.node_id
                .ends_with("operating_points[0].operating_point_idc")
        })
        .unwrap()
        .bit_range
        .start_bit
}

fn write_bits(bytes: &mut [u8], start: u64, len: u32, value: u32) {
    for i in 0..len {
        let bit = (value >> (len - 1 - i)) & 1;
        let at = start + u64::from(i);
        let (byte, shift) = ((at / 8) as usize, 7 - (at % 8) as u32);
        bytes[byte] = (bytes[byte] & !(1 << shift)) | ((bit as u8) << shift);
    }
}

/// With an operating point that holds temporal layer 0 and spatial layer 0 only, OBUs of other
/// layers are not read at all: not even their bits count; OBUs of its own layers and OBUs without
/// an extension are kept.
#[test]
fn obus_outside_operating_point_0_are_dropped_with_their_bits() {
    let mut packets = packets();
    let clean = coded_bits(&read(&packets).unwrap().1);
    let at = idc_bit_offset(&packets[0]);
    write_bits(&mut packets[0], at, 12, 0x101);
    let (seq, records) = read(&packets).unwrap();
    assert_eq!(seq.operating_points[0].idc, 0x101);
    assert_eq!(coded_bits(&records), clean, "the idc changes no frame");

    let kept = obu_bytes(PADDING, Some((0, 0)), &[0; 3]);
    let other_temporal = obu_bytes(PADDING, Some((1, 0)), &[0; 4]);
    let other_spatial = obu_bytes(PADDING, Some((0, 1)), &[0; 6]);
    let mut second = Vec::new();
    for obu in [&kept, &other_temporal, &other_spatial] {
        second.extend(obu);
    }
    second.extend(&packets[1]);
    packets[1] = second;
    let records = read(&packets).unwrap().1;
    assert_eq!(
        coded_bits(&records),
        vec![clean[0], clean[1] + bits(&kept), clean[2]]
    );

    // the same OBUs with the clip's own idc 0: all three count
    let mut packets = self::packets();
    let mut second = Vec::new();
    for obu in [&kept, &other_temporal, &other_spatial] {
        second.extend(obu);
    }
    second.extend(&packets[1]);
    packets[1] = second;
    let records = read(&packets).unwrap().1;
    assert_eq!(
        coded_bits(&records)[1],
        clean[1] + bits(&kept) + bits(&other_temporal) + bits(&other_spatial)
    );
}

#[test]
fn a_stream_that_cannot_be_read_says_where() {
    let packets = packets();
    // no sequence header before the first frame
    let without_seq: Vec<Vec<u8>> = {
        let mut p = packets.clone();
        let obus = crate::parse_all_obus(&p[0]).unwrap();
        let seq_end = obus
            .iter()
            .find(|o| o.header.obu_type == ObuType::SequenceHeader)
            .map(|o| (o.offset + o.total_size) as usize)
            .unwrap();
        let seq_start = obus
            .iter()
            .find(|o| o.header.obu_type == ObuType::SequenceHeader)
            .unwrap()
            .offset as usize;
        p[0].drain(seq_start..seq_end);
        p
    };
    assert_eq!(
        read(&without_seq).unwrap_err(),
        "packet 0: a frame before the sequence header"
    );
    // nothing at all
    assert_eq!(read(&[]).unwrap_err(), "no sequence header");
    // a packet that is not OBUs
    let mut broken = packets.clone();
    broken[2] = vec![0x80];
    assert!(read(&broken).unwrap_err().starts_with("packet 2: "));
    // a sequence header whose payload does not parse
    let mut bad_seq = packets.clone();
    bad_seq[0] = obu_bytes(1, None, &[]);
    assert!(read(&bad_seq).unwrap_err().starts_with("packet 0: "));
    // a frame header that does not parse
    let mut bad_frame = packets;
    bad_frame[1] = obu_bytes(6, None, &[]);
    assert!(read(&bad_frame).unwrap_err().starts_with("packet 1: "));
}
