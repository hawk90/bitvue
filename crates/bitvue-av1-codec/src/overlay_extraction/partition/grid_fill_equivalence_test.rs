//! #621: the overlay grids filled their cells with two mechanisms, `CuSpatialIndex` (via `map_cells`,
//! QP/MV/energy) and `map_cells_by_superblock` (prediction mode/transform; until #557 part 2
//! `partition/grid_build.rs::build_grid_from_coding_units_spatial`, `grid_build` below). #557
//! decision 3 moved prediction mode/transform to `map_cells`; the superblock fill lives on below
//! as the reference, and this file pins where the two differ: nowhere on real clips, only on the
//! synthetic inputs a partition never produces.
//!
//! Both answer "which coding unit covers this cell" (the value taken from that unit differs per
//! grid, the unit choice is the same question), so they are compared by the *index* of the unit
//! they pick for each cell.
//!
//! * Real clips: every frame of every AV1 clip in `test_data/`, at every cell size a production
//!   grid uses (16: prediction mode/transform, 64: QP/MV/energy) plus 8 and 32.
//! * Synthetic: the edge inputs the issue lists. `tests::synthetic_edge_cases_...` pins the
//!   differences that exist, so a change to either mechanism shows up here.

use crate::overlay_extraction::cu_spatial_index::CuSpatialIndex;
use crate::overlay_extraction::grid_spec::GridSpec;
use crate::overlay_extraction::{parse_all_coding_units, ParsedFrame};
use crate::tile::CodingUnit;

/// The prediction mode/transform cell fill before #557 decision 3 (kept here as the reference the
/// real clips are compared against): one value per cell (row-major), from the first unit in decode
/// order *of the cell's superblock* (`sb_size` pixels square) that overlaps the cell; `None` where
/// none does.
///
/// On real decoder output this picks the same unit as `map_cells` for every cell
/// (`partition/grid_fill_equivalence_test.rs`, #621). It differs only on inputs a partition never
/// produces: a unit starting outside the frame (not clamped in here), a unit overlapping a cell of
/// another superblock (not seen from there), a zero-sized unit (overlaps nothing). Production now uses
/// `map_cells` (#557): an output change on those inputs only.
///
/// O(cells + units): units are bucketed by superblock first, so a cell only tests the units of
/// its own superblock (typically 1-4) instead of all of them.
fn map_cells_by_superblock<T>(
    spec: &GridSpec,
    sb_size: u32,
    units: &[CodingUnit],
    cell_value: impl Fn(&CodingUnit) -> T,
) -> Vec<Option<T>> {
    let GridSpec {
        grid_w,
        grid_h,
        block_w,
        block_h,
        total,
    } = *spec;

    let mut sb_index: std::collections::HashMap<(u32, u32), Vec<usize>> =
        std::collections::HashMap::new();
    for (cu_idx, cu) in units.iter().enumerate() {
        sb_index
            .entry((cu.x / sb_size, cu.y / sb_size))
            .or_default()
            .push(cu_idx);
    }

    let mut cells: Vec<Option<T>> = Vec::with_capacity(total);
    cells.resize_with(total, || None);
    for grid_y in 0..grid_h {
        for grid_x in 0..grid_w {
            let block_x = grid_x * block_w;
            let block_y = grid_y * block_h;
            let Some(cu_indices) = sb_index.get(&(block_x / sb_size, block_y / sb_size)) else {
                continue;
            };
            for &cu_idx in cu_indices {
                let cu = &units[cu_idx];
                if cu.x < block_x + block_w
                    && cu.x + cu.width > block_x
                    && cu.y < block_y + block_h
                    && cu.y + cu.height > block_y
                {
                    cells[(grid_y * grid_w + grid_x) as usize] = Some(cell_value(cu));
                    break;
                }
            }
        }
    }
    cells
}

/// Index of the unit each cell takes, by `map_cells_by_superblock` (formerly
/// `build_grid_from_coding_units_spatial`).
fn grid_build_cells(parsed: &ParsedFrame, units: &[CodingUnit], block: u32) -> Vec<Option<usize>> {
    let base = units.as_ptr() as usize;
    let spec = GridSpec::for_frame(parsed, block).unwrap();
    map_cells_by_superblock(&spec, parsed.dimensions.sb_size, units, |cu| {
        (cu as *const CodingUnit as usize - base) / std::mem::size_of::<CodingUnit>()
    })
}

/// Index of the unit each cell takes, by `CuSpatialIndex`.
fn spatial_index_cells(
    parsed: &ParsedFrame,
    units: &[CodingUnit],
    block: u32,
) -> Vec<Option<usize>> {
    let spec = GridSpec::new(
        parsed.dimensions.width,
        parsed.dimensions.height,
        block,
        block,
    )
    .unwrap();
    let index = CuSpatialIndex::new(units, spec.grid_w, spec.grid_h, block, block);
    (0..spec.grid_h)
        .flat_map(|y| (0..spec.grid_w).map(move |x| (x, y)))
        .map(|(x, y)| index.get_cu_index(x, y))
        .collect()
}

/// `(cell, grid_build, spatial_index)` for every cell on which the two disagree.
fn differences(
    parsed: &ParsedFrame,
    units: &[CodingUnit],
    block: u32,
) -> Vec<(usize, Option<usize>, Option<usize>)> {
    let a = grid_build_cells(parsed, units, block);
    let b = spatial_index_cells(parsed, units, block);
    assert_eq!(a.len(), b.len(), "grids differ in size");
    a.iter()
        .zip(&b)
        .enumerate()
        .filter(|(_, (x, y))| x != y)
        .map(|(i, (x, y))| (i, *x, *y))
        .collect()
}

fn frame(width: u32, height: u32, sb_size: u32) -> ParsedFrame {
    let mut parsed = ParsedFrame::parse(&[]).unwrap();
    parsed.dimensions.width = width;
    parsed.dimensions.height = height;
    parsed.dimensions.sb_size = sb_size;
    parsed
}

/// Every AV1 clip in `test_data/` (the repo's own copies, nothing is added), every frame.
mod real_clips {
    use super::*;
    use crate::frame_header_full::RefFrameState;
    use crate::obu::{ObuIterator, ObuType};

    fn clip_paths() -> Vec<std::path::PathBuf> {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test_data");
        let mut paths: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| {
                let name = p.file_name().unwrap().to_string_lossy();
                name.ends_with(".ivf") && (name.starts_with("av1_") || name == "sample_av1.ivf")
            })
            .collect();
        paths.sort();
        paths
    }

    /// Frames of one clip, parsed in order with the reference state carried (as production does).
    /// A packet that does not parse is skipped and counted.
    pub(super) fn frames(ivf: &[u8]) -> (Vec<ParsedFrame>, usize) {
        let Ok((_h, packets)) = crate::parse_ivf_frames(ivf) else {
            return (Vec::new(), 0);
        };
        let seq = packets.iter().find_map(|p| {
            let mut obus = ObuIterator::new(&p.data);
            while let Some(Ok(f)) = obus.next_obu_with_offset() {
                if f.obu.header.obu_type == ObuType::SequenceHeader {
                    return Some(p.data[f.offset..f.offset + f.consumed].to_vec());
                }
            }
            None
        });
        let Some(seq) = seq else {
            return (Vec::new(), packets.len());
        };
        let mut state = RefFrameState::new();
        let mut skipped = 0;
        let mut out = Vec::new();
        for p in &packets {
            let bytes = [seq.as_slice(), p.data.as_slice()].concat();
            match ParsedFrame::parse_with_ref_state(&bytes, &mut state) {
                Ok(f) => out.push(f),
                Err(_) => skipped += 1,
            }
        }
        (out, skipped)
    }

    /// Whole-corpus comparison (about 1 s in a debug build). `--nocapture` prints the per-clip
    /// counts.
    #[test]
    fn grid_fill_real_clips_both_mechanisms_pick_the_same_unit_for_every_cell() {
        let (mut clips, mut frames_n, mut decoded, mut cells, mut cus) = (0, 0, 0, 0usize, 0usize);
        let mut mismatches: Vec<String> = Vec::new();
        let mut no_units = std::collections::BTreeMap::new();
        for path in clip_paths() {
            let ivf = std::fs::read(&path).unwrap();
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            let (parsed_frames, skipped) = frames(&ivf);
            clips += 1;
            let mut clip_cells = 0usize;
            for (i, parsed) in parsed_frames.iter().enumerate() {
                frames_n += 1;
                // Frames without decodable tile data (or too big) have no units to compare.
                let units = match parse_all_coding_units(parsed) {
                    Ok(units) => units,
                    Err(e) => {
                        *no_units.entry(e.to_string()).or_insert(0usize) += 1;
                        continue;
                    }
                };
                decoded += 1;
                cus += units.len();
                for block in [8u32, 16, 32, 64] {
                    let diff = differences(parsed, &units, block);
                    let n = (parsed.dimensions.width.div_ceil(block)
                        * parsed.dimensions.height.div_ceil(block))
                        as usize;
                    cells += n;
                    clip_cells += n;
                    if !diff.is_empty() {
                        mismatches.push(format!(
                            "{name}#{i} block {block}: {} cells differ, first {:?}",
                            diff.len(),
                            diff[0]
                        ));
                    }
                }
            }
            println!(
                "{name}: {} frames parsed ({skipped} skipped), {clip_cells} cells compared",
                parsed_frames.len()
            );
        }
        println!(
            "TOTAL clips {clips} packets-parsed {frames_n} with-units {decoded} cus {cus} cells {cells} mismatching frame/size pairs {}",
            mismatches.len()
        );
        println!("frames without decodable units: {no_units:?}");
        assert!(
            clips >= 20,
            "expected the AV1 clips of test_data/, found {clips}"
        );
        assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cu(x: u32, y: u32, w: u32, h: u32) -> CodingUnit {
        CodingUnit::new(x, y, w, h)
    }

    /// A small, fast slice of the corpus (a clip with an odd frame size, a few frames) so the
    /// equivalence is checked on every run, not only by the `--ignored` full sweep above.
    #[test]
    fn grid_fill_odd_sized_clip_frames_pick_the_same_unit_for_every_cell() {
        let ivf = include_bytes!("../../../../../test_data/av1_aomenc_194x72.ivf");
        let (parsed_frames, _) = super::real_clips::frames(ivf);
        assert!(!parsed_frames.is_empty());
        let mut compared = 0;
        for parsed in parsed_frames.iter().take(4) {
            let Ok(units) = parse_all_coding_units(parsed) else {
                continue;
            };
            for block in [8u32, 16, 32, 64] {
                assert_eq!(differences(parsed, &units, block), vec![], "block {block}");
                compared += 1;
            }
        }
        assert!(compared > 0, "no frame had decodable units");
    }

    /// Prints and pins the differences on the inputs the issue lists. `grid_build` is A, the
    /// spatial index is B.
    #[test]
    fn synthetic_edge_cases_show_where_the_two_mechanisms_differ() {
        // 1. A unit that starts below the frame's last cell row: the index clamps it into the last
        //    row (fills an otherwise empty cell), grid_build leaves the cell empty.
        let p = frame(64, 64, 64);
        let d = differences(&p, &[cu(0, 128, 64, 64)], 16);
        assert_eq!(
            d,
            vec![
                (12, None, Some(0)),
                (13, None, Some(0)),
                (14, None, Some(0)),
                (15, None, Some(0))
            ]
        );
        // ... and one starting right of the last column.
        let d = differences(&p, &[cu(128, 0, 64, 64)], 16);
        assert_eq!(d.len(), 4);
        assert!(d.iter().all(|&(_, a, b)| a.is_none() && b == Some(0)));

        // 2. Unit starting inside the last cell row but past the frame (66-high frame, unit at
        //    y = 68): both put it in row 4 -> no difference.
        let p = frame(64, 66, 64);
        assert_eq!(differences(&p, &[cu(0, 68, 64, 4)], 16), vec![]);

        // 3. Frame size not a multiple of the cell: partial cells are filled the same.
        let p = frame(70, 70, 64);
        assert_eq!(
            differences(
                &p,
                &[cu(0, 0, 64, 64), cu(64, 0, 8, 8), cu(0, 64, 8, 8)],
                16
            ),
            vec![]
        );

        // 4. Overlapping units in one superblock: first in decode order wins in both.
        let p = frame(64, 64, 64);
        let units = [cu(0, 0, 32, 32), cu(0, 0, 64, 64), cu(16, 16, 16, 16)];
        assert_eq!(differences(&p, &units, 16), vec![]);

        // 5. Overlap across superblocks: a unit that starts in superblock 0 but covers a cell of
        //    superblock 1 (never produced by a real partition) is invisible to grid_build there.
        let p = frame(128, 64, 64);
        let units = [cu(0, 0, 128, 64)];
        let d = differences(&p, &units, 16);
        assert_eq!(d.len(), 16, "the 4x4 cells of the second superblock");
        assert!(d.iter().all(|&(_, a, b)| a.is_none() && b == Some(0)));
        // ... and a later unit that sits in superblock 1 and an earlier one that overlaps it from
        // superblock 0: the index prefers the earlier unit, grid_build the one in its superblock.
        let units = [cu(0, 0, 128, 64), cu(64, 0, 64, 64)];
        let d = differences(&p, &units, 16);
        assert!(d.iter().all(|&(_, a, b)| a == Some(1) && b == Some(0)));
        assert_eq!(d.len(), 16);

        // 6. Empty input: both empty.
        assert_eq!(differences(&frame(64, 64, 64), &[], 16), vec![]);

        // 7. A zero-sized unit: index covers its start cell (end saturates to start), grid_build's
        //    overlap test is false everywhere.
        let d = differences(&frame(64, 64, 64), &[cu(0, 0, 0, 0)], 16);
        assert_eq!(d, vec![(0, None, Some(0))]);
    }

    /// `CuSpatialIndex` does not look at `sb_size`, so it still answers when `sb_size == 0`.
    ///
    /// `build_grid_from_coding_units_spatial` divides by `sb_size` (`cu.x / sb_size`), so a
    /// hand-built `ParsedFrame` with `sb_size == 0` panics there. That is deliberately *not*
    /// asserted: no real stream reaches it (`parse.rs` sets the size to 128 or 64 and defaults to
    /// 64), and pinning a panic would make a later `sb_size.max(1)` guard fail this file.
    #[test]
    fn synthetic_zero_superblock_size_is_ignored_by_the_spatial_index() {
        let p = frame(64, 64, 0);
        let units = [cu(0, 0, 16, 16)];
        let spatial = spatial_index_cells(&p, &units, 16);
        assert_eq!(spatial[0], Some(0));
    }
}
