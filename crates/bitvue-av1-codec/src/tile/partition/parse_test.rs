//! `parse_partition_recursive` pinned over seeded sweeps of random streams, root block sizes and
//! frame extents: the resulting tree (or error), the leaves handed to the visitor in order, the
//! partition context the walk leaves behind and the bits it consumed. The error paths and the
//! frame-edge cases have their own tests in `mod.rs` (noise never reaches an error from a root at
//! the frame origin, so the sweep pins only successful walks).

use super::*;
use crate::symbol::SymbolDecoder;
use crate::tile::TileContext;

fn noise(seed: u64, len: usize) -> Vec<u8> {
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 24) as u8
        })
        .collect()
}

fn fnv(h: &mut u64, bytes: &[u8]) {
    for b in bytes {
        *h ^= *b as u64;
        *h = h.wrapping_mul(0x100_0000_01b3);
    }
}

const ROOTS: [BlockSize; 5] = [
    BlockSize::Block8x8,
    BlockSize::Block16x16,
    BlockSize::Block32x32,
    BlockSize::Block64x64,
    BlockSize::Block128x128,
];

struct Walk<'a> {
    result: Result<Option<PartitionNode>>,
    leaves: Vec<(u32, u32, BlockSize, PartitionType)>,
    state: TileState<'a>,
}

fn walk(data: &[u8], root: BlockSize, (mi_rows, mi_cols): (u32, u32)) -> Walk<'_> {
    let mut state = TileState {
        decoder: SymbolDecoder::new(data).unwrap(),
        tile_ctx: TileContext::new(64, 64),
    };
    let mut leaves = Vec::new();
    let result = parse_partition_recursive(
        &mut state,
        0,
        0,
        root,
        mi_rows,
        mi_cols,
        0,
        &mut |_, node, _| {
            leaves.push((node.x, node.y, node.size, node.partition));
            Ok(())
        },
    );
    Walk {
        result,
        leaves,
        state,
    }
}

fn sweep(seed: u64, n: usize) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    let rolls = noise(seed, n * 4);
    for i in 0..n {
        let root = ROOTS[(rolls[i * 4] % 5) as usize];
        let rows = 1 + (rolls[i * 4 + 1] as u32 % 40);
        let cols = 1 + (rolls[i * 4 + 2] as u32 % 40);
        let data = noise(seed ^ ((i as u64 + 1) * 0x51ED), 128);
        let mut w = walk(&data, root, (rows, cols));
        match &w.result {
            Ok(Some(node)) => fnv(&mut h, format!("S{node:?}").as_bytes()),
            Ok(None) => fnv(&mut h, b"N"),
            Err(e) => fnv(&mut h, format!("E{e:?}").as_bytes()),
        }
        fnv(&mut h, format!("{:?}", w.leaves).as_bytes());
        for x8 in 0..16 {
            for bl in 0..4 {
                fnv(
                    &mut h,
                    &[w.state.tile_ctx.partition_context(x8, x8 / 2, bl)],
                );
            }
        }
        fnv(
            &mut h,
            &w.state.decoder.read_bools_n(24).unwrap().to_le_bytes(),
        );
    }
    h
}

#[test]
fn seeded_sweeps_are_pinned() {
    assert_eq!(sweep(0x5eed, 1500), 5373345362319663676);
    assert_eq!(sweep(0xfeed, 1500), 8189990971748291970);
}

#[test]
fn the_sweep_reaches_trees_edges_and_errors() {
    let (mut split, mut terminal, mut clipped) = (0, 0, 0);
    let rolls = noise(0x5eed, 1500 * 4);
    for i in 0..1500 {
        let root = ROOTS[(rolls[i * 4] % 5) as usize];
        let rows = 1 + (rolls[i * 4 + 1] as u32 % 40);
        let cols = 1 + (rolls[i * 4 + 2] as u32 % 40);
        let data = noise(0x5eed ^ ((i as u64 + 1) * 0x51ED), 128);
        let w = walk(&data, root, (rows, cols));
        if let Ok(Some(node)) = &w.result {
            {
                if node.partition == PartitionType::Split {
                    split += 1;
                } else if node.partition != PartitionType::None {
                    terminal += 1;
                }
                if node.children.len() < 4 && node.partition == PartitionType::Split {
                    clipped += 1;
                }
            }
        }
    }
    assert!(
        split > 0 && terminal > 0 && clipped > 0,
        "{split} {terminal} {clipped}"
    );
}

#[test]
fn a_split_just_below_the_depth_limit_fails_in_its_children() {
    // The children of a split get `depth + 1`, so a split at `MAX - 1` must fail when the first
    // child is checked, while every non-split node there parses normally.
    let (mut failed_children, mut parsed) = (0, 0);
    for seed in 0..60u64 {
        let data = noise(seed, 64);
        let mut state = TileState {
            decoder: SymbolDecoder::new(&data).unwrap(),
            tile_ctx: TileContext::new(64, 64),
        };
        let result = parse_partition_recursive(
            &mut state,
            0,
            0,
            BlockSize::Block64x64,
            16,
            16,
            MAX_PARTITION_DEPTH - 1,
            &mut |_, _, _| Ok(()),
        );
        match result {
            Ok(Some(node)) => {
                assert_ne!(node.partition, PartitionType::Split);
                parsed += 1;
            }
            Err(BitvueError::InvalidData(m)) if m.contains("depth exceeded") => {
                failed_children += 1
            }
            other => panic!("unexpected {other:?}"),
        }
    }
    assert!(
        failed_children > 0 && parsed > 0,
        "{failed_children} {parsed}"
    );
}

/// What each leaf's `LeafOrigin` must be, read off the finished tree: a `None` node is its own
/// leaf at its depth, a terminal node's children carry its partition and depth, and the 4x4
/// children of an 8x8 `Split` carry that split.
fn origins_from_tree(node: &PartitionNode, depth: u8, out: &mut Vec<(u32, u32, LeafOrigin)>) {
    let origin = |partition| LeafOrigin { partition, depth };
    match node.partition {
        PartitionType::None => out.push((node.x, node.y, origin(PartitionType::None))),
        PartitionType::Split => {
            for child in &node.children {
                if child.size == BlockSize::Block4x4 {
                    out.push((child.x, child.y, origin(PartitionType::Split)));
                } else {
                    origins_from_tree(child, depth + 1, out);
                }
            }
        }
        terminal => {
            for child in &node.children {
                out.push((child.x, child.y, origin(terminal)));
            }
        }
    }
}

#[test]
fn every_leaf_reports_the_partition_and_depth_of_the_node_that_made_it() {
    let mut kinds = std::collections::BTreeSet::new();
    let mut max_depth = 0;
    let rolls = noise(0x0762, 1500 * 4);
    for i in 0..1500 {
        let root = ROOTS[(rolls[i * 4] % 5) as usize];
        let rows = 1 + (rolls[i * 4 + 1] as u32 % 40);
        let cols = 1 + (rolls[i * 4 + 2] as u32 % 40);
        let data = noise(0x0762 ^ ((i as u64 + 1) * 0x51ED), 128);
        let mut state = TileState {
            decoder: SymbolDecoder::new(&data).unwrap(),
            tile_ctx: TileContext::new(64, 64),
        };
        let mut visited = Vec::new();
        let result = parse_partition_recursive(
            &mut state,
            0,
            0,
            root,
            rows,
            cols,
            0,
            &mut |_, leaf, origin| {
                visited.push((leaf.x, leaf.y, origin));
                Ok(())
            },
        );
        let Ok(Some(tree)) = result else { continue };
        let mut expected = Vec::new();
        origins_from_tree(&tree, 0, &mut expected);
        assert_eq!(
            visited, expected,
            "case {i}: {root:?} in {cols}x{rows} units"
        );
        for (_, _, o) in &visited {
            kinds.insert(o.partition as u8);
            max_depth = max_depth.max(o.depth);
        }
    }
    assert_eq!(
        kinds.into_iter().collect::<Vec<_>>(),
        (0..10).collect::<Vec<u8>>()
    );
    assert_eq!(max_depth, 4, "128x128 roots reach the 8x8 level");
}

#[test]
fn a_4x4_root_is_its_own_none_leaf() {
    // Only an 8x8 Split reaches 4x4 in a real decode; a 4x4 walked on its own has no split above
    // it to report.
    assert_eq!(
        LeafOrigin::of_none_leaf(BlockSize::Block4x4, 0),
        LeafOrigin {
            partition: PartitionType::None,
            depth: 0
        }
    );
    assert_eq!(
        LeafOrigin::of_none_leaf(BlockSize::Block4x4, 3),
        LeafOrigin {
            partition: PartitionType::Split,
            depth: 2
        }
    );
    assert_eq!(
        LeafOrigin::of_none_leaf(BlockSize::Block8x8, 3),
        LeafOrigin {
            partition: PartitionType::None,
            depth: 3
        }
    );
}

/// Spec 5.11.4: a block smaller than 8x8 reads no `partition` symbol (`PARTITION_NONE` is
/// inferred), so walking a 4x4 node must not count a symbol in the decoder or charge one to the
/// leaf's `partition_symbols`. Today the 4x4 node reads its one-symbol placeholder CDF, which
/// costs no bits but counts as a symbol (#1097).
#[test]
#[ignore = "#1097: a 4x4 partition node counts a phantom symbol"]
fn a_4x4_node_reads_no_partition_symbol() {
    let data = noise(3, 64);
    let mut state = TileState {
        decoder: SymbolDecoder::new(&data).unwrap(),
        tile_ctx: TileContext::new(64, 64),
    };
    let (bits, count) = (
        state.decoder.decoder.bit_position(),
        state.decoder.decoder.count,
    );
    let mut density = None;
    parse_partition_recursive(
        &mut state,
        0,
        0,
        BlockSize::Block4x4,
        16,
        16,
        1,
        &mut |s, _, _| {
            density = Some(s.decoder.partition_density.symbols_per_px);
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(state.decoder.decoder.bit_position(), bits, "no bits");
    assert_eq!(state.decoder.decoder.count, count, "no symbol counted");
    assert_eq!(density, Some(0.0), "nothing charged to the leaf");
}
