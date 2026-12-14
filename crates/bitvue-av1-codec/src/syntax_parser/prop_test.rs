//! The syntax tree readers against the crate's own readers on random input (differential), and
//! the shape of every tree the builder can make (properties).

use super::*;
use bitvue_engine::types::BitRange;
use proptest::prelude::*;

fn builder() -> SyntaxBuilder {
    SyntaxBuilder::new("obu[0]".to_string(), "obu_0".to_string())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2000))]

    /// `obu_size`: the value, the bytes it takes and where it fails are those of
    /// `decode_uleb128`, from any bit offset in the file; one node per byte plus the value.
    #[test]
    fn obu_size_reads_like_decode_uleb128(
        bytes in proptest::collection::vec(any::<u8>(), 0..12),
        offset in 0u64..1_000_000,
    ) {
        let mut reader = TrackedBitReader::new(&bytes, offset);
        let mut b = builder();
        let tracked = parse_leb128_size_syntax(&mut reader, &mut b);
        match crate::leb128::decode_uleb128(&bytes) {
            Ok((value, used)) => {
                prop_assert_eq!(tracked.unwrap(), value);
                prop_assert_eq!(reader.position(), offset + used as u64 * 8);
                let model = b.build();
                let size = model.get_node("obu[0].obu_size").unwrap();
                prop_assert_eq!(size.bit_range, BitRange::new(offset, offset + used as u64 * 8));
                for i in 0..used {
                    let node = model.get_node(&format!("obu[0].obu_size.size_byte[{i}]")).unwrap();
                    let at = offset + i as u64 * 8;
                    prop_assert_eq!(node.bit_range, BitRange::new(at, at + 8));
                    let suffix = format!("continue: {})", u8::from(i + 1 < used));
                    let ends = node.value.as_deref().unwrap().ends_with(&suffix);
                    prop_assert!(ends);
                }
                let past = format!("obu[0].obu_size.size_byte[{used}]");
                prop_assert!(model.get_node(&past).is_none());
                let summary = model.get_node("obu[0].obu_size_value").unwrap();
                prop_assert_eq!(summary.value.clone().unwrap(), format!("{value} bytes"));
            }
            Err(_) => prop_assert!(tracked.is_err()),
        }
    }

    /// `obu_header`: type, flags and extension ids are those of `obu::parse_obu_header`, and so
    /// is the number of bits read.
    #[test]
    fn obu_header_reads_like_parse_obu_header(first in any::<u8>(), second in any::<u8>()) {
        let bytes = [first, second];
        let mut reader = TrackedBitReader::new(&bytes, 0);
        let mut b = builder();
        let tracked = parse_obu_header_syntax(&mut reader, &mut b);
        let mut plain = crate::bitreader::BitReader::new(&bytes);
        match crate::obu::parse_obu_header(&mut plain) {
            Ok(header) => {
                let (obu_type, has_size) = tracked.unwrap();
                prop_assert_eq!(obu_type, header.obu_type);
                prop_assert_eq!(has_size, header.has_size);
                prop_assert_eq!(reader.position(), plain.position());
                let model = b.build();
                let value = |name: &str| {
                    model
                        .get_node(&format!("obu[0].obu_header.{name}"))
                        .and_then(|n| n.value.clone())
                };
                prop_assert_eq!(value("obu_extension_flag").unwrap(), u8::from(header.has_extension).to_string());
                if header.has_extension {
                    let ext = |name: &str| {
                        model
                            .get_node(&format!("obu[0].obu_header.obu_extension_header.{name}"))
                            .and_then(|n| n.value.clone())
                            .unwrap()
                    };
                    prop_assert_eq!(ext("temporal_id"), header.temporal_id.to_string());
                    prop_assert_eq!(ext("spatial_id"), header.spatial_id.to_string());
                } else {
                    prop_assert!(model.get_node("obu[0].obu_header.obu_extension_header").is_none());
                }
            }
            // The tree shows a header the OBU reader refuses only when the reader refuses
            // something the tree does not check (#1068: reserved extension bits).
            Err(_) => {
                if tracked.is_ok() {
                    prop_assert!(first & 0x04 != 0 && second & 0x07 != 0, "{first:#x} {second:#x}");
                }
            }
        }
    }

    /// Any sequence of containers and fields makes a tree: every node's parent exists and is one
    /// level up, containers span from their push to their pop, and the root spans to the largest
    /// end bit.
    #[test]
    fn every_builder_sequence_makes_a_consistent_tree(
        ops in proptest::collection::vec((0u8..3, 0u64..64), 0..40),
    ) {
        let mut b = builder();
        let mut open: Vec<(String, u64)> = Vec::new();
        let mut path = vec!["obu[0]".to_string()];
        let mut max_end = 0;
        let mut pops: Vec<(String, u64, u64)> = Vec::new();
        for (step, (op, at)) in ops.into_iter().enumerate() {
            match op {
                0 => {
                    let name = format!("c{step}");
                    let id = b.push_container(&name, at);
                    prop_assert_eq!(&id, &format!("{}.{name}", path.last().unwrap()));
                    path.push(id.clone());
                    open.push((id, at));
                }
                1 => {
                    let name = format!("f{step}");
                    let id = b.add_field(&name, BitRange::new(at, at + 3), "v".to_string());
                    prop_assert_eq!(&id, &format!("{}.{name}", path.last().unwrap()));
                    max_end = max_end.max(at + 3);
                }
                _ => {
                    if let Some((id, start)) = open.pop() {
                        b.pop_container(at + 5);
                        path.pop();
                        pops.push((id, start, at + 5));
                        max_end = max_end.max(at + 5);
                    }
                }
            }
        }
        for (_, start) in &open {
            max_end = max_end.max(*start);
        }
        let model = b.build();
        for node in model.nodes.values() {
            match &node.parent {
                None => prop_assert_eq!(&node.node_id, &model.root_id),
                Some(parent) => {
                    let parent = model.get_node(parent).unwrap();
                    prop_assert_eq!(node.depth, parent.depth + 1);
                    let prefix = format!("{}.", parent.node_id);
                    let nested = node.node_id.starts_with(&prefix);
                    prop_assert!(nested);
                }
            }
        }
        for (id, start, end) in pops {
            prop_assert_eq!(model.get_node(&id).unwrap().bit_range, BitRange::new(start, end));
        }
        prop_assert_eq!(model.get_node(&model.root_id).unwrap().bit_range, BitRange::new(0, max_end));
    }
}

/// Popping more containers than were pushed pops the root and then nothing: the fields after it
/// still hang from the root.
#[test]
fn popping_past_the_root_keeps_adding_to_the_root() {
    let mut b = builder();
    b.pop_container(1);
    b.pop_container(10);
    let id = b.add_field("late", BitRange::new(1, 2), "1".to_string());
    assert_eq!(id, "obu[0].late");
    let model = b.build();
    let late = model.get_node(&id).unwrap();
    assert_eq!(late.parent.as_deref(), Some("obu[0]"));
    assert_eq!(late.depth, 0);
    // the root's own end follows its nodes, not the pop
    assert_eq!(
        model.get_node("obu[0]").unwrap().bit_range,
        BitRange::new(0, 2)
    );
}
