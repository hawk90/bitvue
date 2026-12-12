//! Recursive partition parsing (spec 5.11.4).

use super::tree::*;
use super::types::{BlockSize, PartitionType};
use crate::tile::TileState;
use bitvue_engine::{BitvueError, Result};

/// The partition decision that produced a leaf block, as dav1d's `decode_b(bl, bs, bp)` reports
/// it: the `partition` of the `decode_partition` call (spec 5.11.4) whose square the leaf is part
/// of, and that call's depth.
///
/// One case differs from a literal reading of the spec: the four 4x4 blocks of an 8x8 `Split`.
/// The spec recurses into `decode_partition` for each and infers `PARTITION_NONE` there
/// (`bSize < BLOCK_8X8`, no symbol); dav1d decodes them from the 8x8 level with `bp = SPLIT`.
/// This takes dav1d's view, so every leaf names a partition that was read (or forced by the frame
/// edge), never an inferred one: those blocks are `(Split, depth of the 8x8)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LeafOrigin {
    /// `None` when the leaf is the call's whole square, `Split` for the 4x4 blocks above, and
    /// otherwise the terminal partition (`Horz`..`Vert4`) whose sub-block the leaf is.
    pub partition: PartitionType,
    /// The number of `Split`s between the superblock and that call (0 = the superblock's own).
    pub depth: u8,
}

impl LeafOrigin {
    /// The origin of a `None` leaf of `block_size` found at recursion depth `depth`. A 4x4 one is
    /// a quadrant of an 8x8 `Split` (the only way the recursion reaches 4x4), so it reports that
    /// split, one level up.
    fn of_none_leaf(block_size: BlockSize, depth: u8) -> Self {
        if block_size.width() < 8 && depth > 0 {
            Self {
                partition: PartitionType::Split,
                depth: depth - 1,
            }
        } else {
            Self {
                partition: PartitionType::None,
                depth,
            }
        }
    }
}

/// Recursively parse partition tree using symbol decoder.
///
/// This is the sole partition-tree walker in the crate (a duplicate, weaker copy used to live in
/// `tile/superblock.rs` -- no depth guard, no partition-legality validation, and a `child_position`
/// that silently returned the parent's own position for 6 of the 10 partition types (`HorzA`/
/// `HorzB`/`VertA`/`VertB`/`Horz4`/`Vert4`) instead of erroring or computing real child offsets --
/// consolidated onto this implementation instead of fixing the weaker one in place).
///
/// Returns `Ok(None)` when `(x, y)` (converted to MI units) falls entirely outside the frame
/// (`r >= mi_rows || c >= mi_cols`, spec 5.11.4's very first check) -- per spec this position
/// contributes nothing at all (no symbol read, no coded block), so the caller must drop it rather
/// than emit a placeholder leaf (a placeholder would desync `parse_coding_unit`, which expects
/// every leaf it's handed to have real bitstream-coded syntax). Reached whenever a `SPLIT` at a
/// frame-edge superblock recurses into a quadrant that's now fully beyond `MiRows`/`MiCols` (a
/// straddling-but-not-fully-outside quadrant instead gets `has_rows`/`has_cols`'s reduced
/// alphabet -- see `SymbolDecoder::read_partition`'s doc -- which still reads a real symbol).
///
/// `mi_rows`/`mi_cols` (`mi_units`'s output for the frame's real pixel width/height) are
/// frame-global constants threaded down unchanged through the recursion; `has_rows`/`has_cols`
/// are recomputed at every call from the CURRENT `(x, y, block_size)`, per spec -- they are not
/// inherited from the parent (a block can straddle the edge while its parent didn't, or vice
/// versa, depending on which quadrant of a `SPLIT` it is).
///
/// Per spec, only `PARTITION_SPLIT` recurses into another `decode_partition` call -- `HORZ`/
/// `VERT`/the `_A`/`_B`/`_4` variants are terminal (their sub-blocks go straight to
/// `decode_block`, no further partition symbol read); this function's children loop branches on
/// exactly that distinction (see its body). This was NOT always true here: until this change, the
/// loop recursed into `parse_partition_recursive` again for every non-`None` type, including
/// terminal ones -- which are often non-square (e.g. a `HORZ`-split 64x64's two 64x32 halves) --
/// and `block_size_log2` still resolved a real CDF bucket for them via their larger dimension, so
/// that read a second, spec-nonexistent `partition` symbol at that position. Dormant for most of
/// this crate's history (the spurious symbol usually decoded to `None`, terminating recursion
/// there with a plausible-but-wrong leaf size) until real `has_rows`/`has_cols` (this same change)
/// started actually forcing HORZ/VERT choices at frame edges, where the spurious read's bucket
/// mismatch surfaced as outright decode errors -- found and fixed in the same pass rather than
/// worked around, since real `has_rows`/`has_cols` is what makes these terminal choices reachable
/// at all.
pub(crate) fn parse_partition_recursive<V>(
    state: &mut TileState<'_>,
    x: u32,
    y: u32,
    block_size: BlockSize,
    mi_rows: u32,
    mi_cols: u32,
    depth: u8,
    visit_leaf: &mut V,
) -> Result<Option<PartitionNode>>
where
    V: FnMut(&mut TileState<'_>, &PartitionNode, LeafOrigin) -> Result<()>,
{
    // Prevent infinite recursion from malformed bitstreams
    if depth >= MAX_PARTITION_DEPTH {
        return Err(BitvueError::InvalidData(format!(
            "Partition recursion depth exceeded maximum ({}), possible infinite loop in bitstream",
            MAX_PARTITION_DEPTH
        )));
    }

    let r = y / 4;
    let c = x / 4;
    if r >= mi_rows || c >= mi_cols {
        return Ok(None);
    }

    let (bits_before, symbols_before) = (
        state.decoder.decoder.bit_position(),
        state.decoder.decoder.count,
    );
    let partition = read_partition_type(state, x, y, block_size, (mi_rows, mi_cols))?;
    // This node's symbol covers the part of it that lies inside the frame; hand the cost down to
    // the leaves as a per-pixel density (restored below for the node's siblings).
    let outer_density = state.decoder.partition_density;
    let area = clipped_area(
        x,
        y,
        block_size.width(),
        block_size.height(),
        mi_rows,
        mi_cols,
    );
    state.decoder.partition_density.bits_per_px +=
        (state.decoder.decoder.bit_position() - bits_before) / area;
    state.decoder.partition_density.symbols_per_px +=
        (state.decoder.decoder.count - symbols_before) as f64 / area;
    record_partition_context(state, x, y, block_size, partition);

    let mut node = PartitionNode::new(x, y, block_size, partition);
    if partition == PartitionType::Split {
        parse_split_children(state, &mut node, (mi_rows, mi_cols), depth, visit_leaf)?;
    } else if partition != PartitionType::None {
        visit_terminal_children(state, &mut node, (mi_rows, mi_cols), depth, visit_leaf)?;
    } else {
        visit_leaf(state, &node, LeafOrigin::of_none_leaf(block_size, depth))?;
    }
    state.decoder.partition_density = outer_density;

    Ok(Some(node))
}

/// Pixels of the `width` x `height` block at `(x, y)` that lie inside the frame (`mi_rows`/
/// `mi_cols` are in 4x4 units). At least one pixel: a block is only parsed when its origin is
/// inside the frame.
pub(crate) fn clipped_area(
    x: u32,
    y: u32,
    width: u32,
    height: u32,
    mi_rows: u32,
    mi_cols: u32,
) -> f64 {
    let w = (x + width).min(mi_cols * 4).saturating_sub(x).max(1);
    let h = (y + height).min(mi_rows * 4).saturating_sub(y).max(1);
    f64::from(w) * f64::from(h)
}

/// Reads and validates the `partition` symbol for the block at `(x, y)`.
fn read_partition_type(
    state: &mut TileState<'_>,
    x: u32,
    y: u32,
    block_size: BlockSize,
    (mi_rows, mi_cols): (u32, u32),
) -> Result<PartitionType> {
    // spec 5.11.4: hasRows/hasCols from the CURRENT block's own extent -- num4x4 uses `width()`
    // since decode_partition is only ever spec-invoked on square blocks (this fn's one known
    // exception, terminal-partition children, is documented above; width()==height() for every
    // other caller).
    let num4x4 = block_size.width() / 4;
    let half_block4x4 = num4x4 >> 1;
    let has_rows = y / 4 + half_block4x4 < mi_rows;
    let has_cols = x / 4 + half_block4x4 < mi_cols;

    // Get block size log2 for CDF lookup
    let bsize_log2 = block_size_log2(block_size);

    // Real context (spec 9.3, `crate::tile::TileContext::partition_context`) only exists for
    // block sizes >= 8x8 (log2 >= 3) -- 4x4 blocks (log2 == 2) never read a real `partition`
    // symbol at all (see `partition_cdfs`' doc), so `ctx` is a don't-care 0 there.
    let ctx = if bsize_log2 >= 3 {
        state.tile_ctx.partition_context(
            x / 8,
            y / 8,
            crate::tile::context::partition_bl(bsize_log2),
        )
    } else {
        0
    };

    // Read partition symbol from bitstream
    let partition_symbol = state
        .decoder
        .read_partition(bsize_log2, ctx, has_rows, has_cols)?;

    // Convert symbol to partition type
    let partition = PartitionType::from_u8(partition_symbol).ok_or_else(|| {
        BitvueError::InvalidData(format!("Invalid partition symbol: {}", partition_symbol))
    })?;

    // Validate partition is allowed for this block size
    if !partition.is_allowed(block_size) {
        return Err(BitvueError::InvalidData(format!(
            "Partition {:?} not allowed for block size {:?}",
            partition, block_size
        )));
    }

    // Validate sub_block_size doesn't return same size (prevents infinite recursion)
    if partition != PartitionType::None {
        // Check that at least one sub-block is smaller than parent
        let has_smaller = block_size
            .sub_block_size(partition)
            .iter()
            .any(|&s| s.width() < block_size.width() || s.height() < block_size.height());
        if !has_smaller {
            return Err(BitvueError::InvalidData(format!(
                "Partition {:?} on block size {:?} produces sub-blocks of same size - not supported",
                partition, block_size
            )));
        }
    }
    Ok(partition)
}

/// Record this node's own context footprint for future above/left lookups -- per spec/rav1d,
/// skipped only for `Split` above 8x8, since in that case each recursively-parsed child (which
/// exists at real `BlockLevel`s down to 8x8) writes its own footprint instead; at 8x8 `Split`
/// the children are 4x4 (no context tracked there per `partition_cdfs`' doc), so the 8x8 level
/// itself must still write. See `crate::tile::context::PARTITION_CTX_TABLE`'s doc.
fn record_partition_context(
    state: &mut TileState<'_>,
    x: u32,
    y: u32,
    block_size: BlockSize,
    partition: PartitionType,
) {
    let bsize_log2 = block_size_log2(block_size);
    if bsize_log2 >= 3 && (partition != PartitionType::Split || bsize_log2 == 3) {
        let bl = crate::tile::context::partition_bl(bsize_log2);
        let hsz8 = 1u32 << (bsize_log2 - 3);
        state
            .tile_ctx
            .set_partition(x / 8, y / 8, hsz8, bl, partition as u8);
    }
}

/// spec 5.11.4: only SPLIT recurses into another decode_partition call -- its children are
/// always half-size squares, so `block_size_log2`/`read_partition`'s bucket lookup stays
/// meaningful for them too. `mi_rows`/`mi_cols` pass through unchanged (frame-global); a child
/// that is fully outside the frame contributes no node at all (see this fn's doc).
fn parse_split_children<V>(
    state: &mut TileState<'_>,
    node: &mut PartitionNode,
    extent: (u32, u32),
    depth: u8,
    visit_leaf: &mut V,
) -> Result<()>
where
    V: FnMut(&mut TileState<'_>, &PartitionNode, LeafOrigin) -> Result<()>,
{
    let (x, y, block_size) = (node.x, node.y, node.size);
    let sub_sizes = block_size.sub_block_size(PartitionType::Split);
    for (i, sub_size) in sub_sizes.iter().enumerate() {
        let (child_x, child_y) = child_position(x, y, i, PartitionType::Split, block_size);
        let child = parse_partition_recursive(
            state,
            child_x,
            child_y,
            *sub_size,
            extent.0,
            extent.1,
            depth + 1,
            visit_leaf,
        )?;
        if let Some(child) = child {
            node.children.push(child);
        }
    }
    Ok(())
}

/// spec 5.11.4: HORZ/VERT/the `_A`/`_B`/`_4` variants are terminal -- their sub-blocks go
/// straight to `decode_block` (a `parse_coding_unit` leaf here), with NO further `partition`
/// symbol read (see this module's `parse_partition_recursive` doc for the bug this replaced).
/// Sub-blocks starting outside the frame are dropped.
fn visit_terminal_children<V>(
    state: &mut TileState<'_>,
    node: &mut PartitionNode,
    (mi_rows, mi_cols): (u32, u32),
    depth: u8,
    visit_leaf: &mut V,
) -> Result<()>
where
    V: FnMut(&mut TileState<'_>, &PartitionNode, LeafOrigin) -> Result<()>,
{
    let (x, y, block_size, partition) = (node.x, node.y, node.size, node.partition);
    let sub_sizes = block_size.sub_block_size(partition);
    let origin = LeafOrigin { partition, depth };
    for (i, sub_size) in sub_sizes.iter().enumerate() {
        let (child_x, child_y) = child_position(x, y, i, partition, block_size);
        if child_y / 4 < mi_rows && child_x / 4 < mi_cols {
            let leaf = PartitionNode::new(child_x, child_y, *sub_size, PartitionType::None);
            visit_leaf(state, &leaf, origin)?;
            node.children.push(leaf);
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "parse_test.rs"]
mod parse_test;
