//! The qindex-independent default CDFs (block modes, references, motion vectors, palette,
//! filters, transform type and size, delta Q/LF, loop restoration), one builder per
//! `CdfContext` field.

use super::*;

/// Real spec/rav1d default CDFs for `partition`, per `[block_size_log2-2][context 0..=3]`.
/// Source: rav1d `Default_Partition_W8/16/32/64/128_Cdf` (`src/cdf.rs`, `memorysafety/rav1d`,
/// BSD-2-Clause). Each row's raw numbers are real spec probabilities needing the same
/// `32768 - p` per-element conversion as `kfym` (not `to_descending`'s ascending-array
/// transform -- these aren't cumulative ascending arrays, just a list of raw probs), with
/// the last real symbol's implicit-0 entry and the adaptation-count slot appended
/// explicitly. Context derivation: `crate::tile::TileContext::partition_context` (real
/// above/left 8x8-unit partition bitmask, mirrors rav1d's `get_partition_ctx`).
pub(super) fn partition_cdfs() -> [[Vec<u16>; 4]; 6] {
    [
        // 4x4: no partition symbol is ever read at this size (spec: 4x4 blocks cannot be
        // split further); kept as a structurally-valid trivial 1-symbol placeholder.
        [vec![0, 0], vec![0, 0], vec![0, 0], vec![0, 0]],
        // 8x8 (rav1d BlockLevel 4)
        [
            vec![13636, 7258, 2376, 0, 0],
            vec![18840, 12913, 4228, 0, 0],
            vec![20246, 9089, 4139, 0, 0],
            vec![22872, 13985, 6915, 0, 0],
        ],
        // 16x16 (rav1d BlockLevel 3)
        [
            vec![17171, 11839, 8197, 6062, 5104, 3947, 3167, 2197, 866, 0, 0],
            vec![
                24843, 21725, 15983, 10298, 8797, 7725, 6117, 4067, 2934, 0, 0,
            ],
            vec![
                27354, 19499, 17657, 12280, 10408, 8268, 7231, 6432, 651, 0, 0,
            ],
            vec![
                30106, 26406, 24154, 11908, 9715, 7990, 6332, 4939, 1597, 0, 0,
            ],
        ],
        // 32x32 (rav1d BlockLevel 2)
        [
            vec![14306, 11848, 9644, 5121, 4541, 3719, 3249, 2590, 1224, 0, 0],
            vec![
                25079, 23708, 20712, 7776, 7108, 6586, 5817, 4727, 3716, 0, 0,
            ],
            vec![26753, 23759, 22706, 8224, 7359, 6223, 5697, 5242, 721, 0, 0],
            vec![31374, 30560, 29972, 4154, 3707, 3302, 2928, 2583, 869, 0, 0],
        ],
        // 64x64 (rav1d BlockLevel 1)
        [
            vec![12631, 11221, 9690, 3202, 2931, 2507, 2244, 1876, 1044, 0, 0],
            vec![
                26036, 25278, 23271, 4824, 4518, 4253, 3799, 3138, 2664, 0, 0,
            ],
            vec![26823, 25105, 24420, 4085, 3651, 3019, 2704, 2470, 530, 0, 0],
            vec![31898, 31556, 31281, 1570, 1374, 1194, 1025, 887, 436, 0, 0],
        ],
        // 128x128 (rav1d BlockLevel 0) -- only 8 real symbols (no HORZ_4/VERT_4)
        [
            vec![4869, 4549, 4239, 284, 229, 149, 129, 0, 0],
            vec![26161, 25778, 24500, 708, 549, 430, 397, 0, 0],
            vec![27339, 26092, 25646, 741, 541, 237, 186, 0, 0],
            vec![32057, 31802, 31596, 320, 230, 151, 104, 0, 0],
        ],
    ]
}

/// Skip flag CDFs, per context (0..=2 above/left-skip-neighbor count). Real spec/rav1d
/// default probabilities (`Default_Skip_Cdf`, `src/cdf.rs:4605`): raw probs 31671/16515/
/// 4576 for contexts 0/1/2 respectively. rav1d's own `cdf0d` helper computes the
/// descending threshold as `32768 - raw_prob` -- the same transform `to_descending` uses,
/// just applied directly here since these are already the final real spec values (not
/// hand-picked placeholders needing the ascending-literal round trip).
pub(super) fn skip_cdf() -> [Vec<u16>; 3] {
    [
        vec![32768 - 31671, 0, 0], // context 0 (no skip neighbors): mostly not-skip
        vec![32768 - 16515, 0, 0], // context 1 (one skip neighbor)
        vec![32768 - 4576, 0, 0],  // context 2 (both neighbors skip): mostly skip
    ]
}

/// `skip_mode` (spec 5.11.5, per-CU gate before `skip`) -- real spec/rav1d default CDFs
/// (`default_cdf.m.skip_mode`, `src/cdf.c`), context 0..=2 (`skip_mode_context`'s doc, same
/// above+left-neighbor-count shape as `skip`). Raw probs 32621/20708/8127.
pub(super) fn skip_mode_cdf() -> [Vec<u16>; 3] {
    [32621, 20708, 8127].map(binary_ctx_cdf)
}

/// `is_inter` (spec 5.11.5's `read_is_inter`, per-CU intra/inter dispatch in non-intra
/// frames) -- real spec/rav1d default CDFs
/// (`default_cdf.m.intra`, `src/cdf.c`), context 0..=3 (`TileContext::intra_ctx`'s doc).
/// Raw probs 806/16662/20186/26538. Previously never read at all (see
/// `SymbolDecoder::read_is_inter`'s doc for the desync this closes).
pub(super) fn intra_cdf() -> [Vec<u16>; 4] {
    [806, 16662, 20186, 26538].map(binary_ctx_cdf)
}

/// `y_mode` (spec 5.11.7's non-key-frame `intra_block_mode_info()` Y-mode read -- distinct
/// from `kfym`, key-frame-only) -- real spec/rav1d default CDFs (`default_cdf.m.y_mode`,
/// `src/cdf.c`), context 0..=3 from `crate::tile::coding_unit::y_mode_size_context` (a
/// block-size class, NOT an above/left neighbor lookup like `kfym`). 13-symbol alphabet
/// (`N_INTRA_PRED_MODES`), same `multi_ctx_cdf` shape as every other real multi-symbol
/// table here.
pub(super) fn y_mode_cdf() -> [Vec<u16>; 4] {
    [
        multi_ctx_cdf(&[
            22801, 23489, 24293, 24756, 25601, 26123, 26606, 27418, 27945, 29228, 29685, 30349,
        ]),
        multi_ctx_cdf(&[
            18673, 19845, 22631, 23318, 23950, 24649, 25527, 27364, 28152, 29701, 29984, 30852,
        ]),
        multi_ctx_cdf(&[
            19770, 20979, 23396, 23939, 24241, 24654, 25136, 27073, 27830, 29360, 29730, 30659,
        ]),
        multi_ctx_cdf(&[
            20155, 21301, 22838, 23178, 23261, 23533, 23703, 24804, 25352, 26575, 27016, 28049,
        ]),
    ]
}

/// `motion_mode` (spec 5.11.27, 3-symbol: translation/OBMC/warp) -- real spec/rav1d default
/// CDFs (`default_cdf.m.motion_mode`, `src/cdf.c`), indexed by exact block size (17 real
/// entries -- `motion_mode` is never read for a block smaller than 8x8 in either dimension,
/// `min(bw4,bh4)>=2`'s real spec gate, see `read_motion_mode`'s doc). `obmc` (2-symbol) is
/// the same real per-size indexing, used instead of `motion_mode` when this position's
/// above/left neighbors don't have a real spec-eligible warp candidate
/// (`find_matching_ref`'s doc).
pub(super) fn motion_mode_cdf() -> [Vec<u16>; 17] {
    [
        multi_ctx_cdf(&[7651, 24760]),  // 8x8
        multi_ctx_cdf(&[4738, 24765]),  // 8x16
        multi_ctx_cdf(&[5391, 25528]),  // 16x8
        multi_ctx_cdf(&[19419, 26810]), // 16x16
        multi_ctx_cdf(&[5123, 23606]),  // 16x32
        multi_ctx_cdf(&[11606, 24308]), // 32x16
        multi_ctx_cdf(&[26260, 29116]), // 32x32
        multi_ctx_cdf(&[20360, 28062]), // 32x64
        multi_ctx_cdf(&[21679, 26830]), // 64x32
        multi_ctx_cdf(&[29516, 30701]), // 64x64
        multi_ctx_cdf(&[28898, 30397]), // 64x128
        multi_ctx_cdf(&[30878, 31335]), // 128x64
        multi_ctx_cdf(&[32507, 32558]), // 128x128
        multi_ctx_cdf(&[28799, 31390]), // 8x32
        multi_ctx_cdf(&[28973, 31594]), // 16x64
        multi_ctx_cdf(&[26431, 30774]), // 32x8
        multi_ctx_cdf(&[29742, 31203]), // 64x16
    ]
}

pub(super) fn obmc_cdf() -> [Vec<u16>; 17] {
    [
        10437, 9371, 9301, 17432, 14423, 15142, 25817, 22823, 22083, 30128, 31014, 31560, 32638,
        23664, 24008, 20901, 26879,
    ]
    .map(binary_ctx_cdf)
}

/// `interintra`/`interintra_mode`/`interintra_wedge` (spec 5.11.29) -- real spec/rav1d
/// default CDFs. `interintra`: 4 contexts (`y_mode_size_context`'s block-size class,
/// reused verbatim -- real dav1d indexes both by the SAME `dav1d_ymode_size_context[bs]`).
/// `interintra_mode`: 4-symbol, same 4 contexts. `interintra_wedge`: 7 contexts (a REAL
/// subset of the 9 compound-`wedge` contexts -- interintra is only allowed for 7 of the 9
/// wedge-eligible sizes, excluding 8x32/32x8, see `wedge_ctx`'s doc).
pub(super) fn interintra_cdf() -> [Vec<u16>; 4] {
    [16384, 26887, 27597, 30237].map(binary_ctx_cdf)
}

pub(super) fn interintra_mode_cdf() -> [Vec<u16>; 4] {
    [
        multi_ctx_cdf(&[8192, 16384, 24576]),
        multi_ctx_cdf(&[1875, 11082, 27332]),
        multi_ctx_cdf(&[2473, 9996, 26388]),
        multi_ctx_cdf(&[4238, 11537, 25926]),
    ]
}

pub(super) fn interintra_wedge_cdf() -> [Vec<u16>; 7] {
    [20036, 24957, 26704, 27530, 29564, 29444, 26872].map(binary_ctx_cdf)
}

/// `wedge_comp`/`wedge_idx` (spec 5.11.28, compound `wedge` selection) -- real spec/rav1d
/// default CDFs, 9 contexts (`wedge_ctx`'s doc). `wedge_idx` (16-symbol) is shared verbatim
/// between compound wedge and `interintra_wedge`'s own wedge-index read (real spec: same
/// `wedge_idx()` syntax element either way).
pub(super) fn wedge_comp_cdf() -> [Vec<u16>; 9] {
    [23431, 13171, 11470, 9770, 9100, 8233, 6172, 11820, 7701].map(binary_ctx_cdf)
}

pub(super) fn wedge_idx_cdf() -> [Vec<u16>; 9] {
    [
        multi_ctx_cdf(&[
            2438, 4440, 6599, 8663, 11005, 12874, 15751, 18094, 20359, 22362, 24127, 25702, 27752,
            29450, 31171,
        ]),
        multi_ctx_cdf(&[
            806, 3266, 6005, 6738, 7218, 7367, 7771, 14588, 16323, 17367, 18452, 19422, 22839,
            26127, 29629,
        ]),
        multi_ctx_cdf(&[
            2779, 3738, 4683, 7213, 7775, 8017, 8655, 14357, 17939, 21332, 24520, 27470, 29456,
            30529, 31656,
        ]),
        multi_ctx_cdf(&[
            1684, 3625, 5675, 7108, 9302, 11274, 14429, 17144, 19163, 20961, 22884, 24471, 26719,
            28714, 30877,
        ]),
        multi_ctx_cdf(&[
            1142, 3491, 6277, 7314, 8089, 8355, 9023, 13624, 15369, 16730, 18114, 19313, 22521,
            26012, 29550,
        ]),
        multi_ctx_cdf(&[
            2742, 4195, 5727, 8035, 8980, 9336, 10146, 14124, 17270, 20533, 23434, 25972, 27944,
            29570, 31416,
        ]),
        multi_ctx_cdf(&[
            1727, 3948, 6101, 7796, 9841, 12344, 15766, 18944, 20638, 22038, 23963, 25311, 26988,
            28766, 31012,
        ]),
        multi_ctx_cdf(&[
            154, 987, 1925, 2051, 2088, 2111, 2151, 23033, 23703, 24284, 24985, 25684, 27259,
            28883, 30911,
        ]),
        multi_ctx_cdf(&[
            1135, 1322, 1493, 2635, 2696, 2737, 2770, 21016, 22935, 25057, 27251, 29173, 30089,
            30960, 31933,
        ]),
    ]
}

/// `mask_comp`/`jnt_comp` (spec 5.11.28's jnt_comp-vs-seg/wedge selector and the
/// weighted-average bit within the jnt_comp branch) -- real spec/rav1d default CDFs, 6
/// contexts each (`TileContext::mask_comp_context`/`jnt_comp_context`'s doc).
pub(super) fn mask_comp_cdf() -> [Vec<u16>; 6] {
    [26607, 22891, 18840, 24594, 19934, 22674].map(binary_ctx_cdf)
}

pub(super) fn jnt_comp_cdf() -> [Vec<u16>; 6] {
    [18244, 12865, 7053, 13259, 9334, 4644].map(binary_ctx_cdf)
}

/// `filter` (spec 5.11.30 subpel interpolation filter) -- real spec/rav1d default CDFs,
/// `[dir 0..=1][ctx 0..=7]` (`TileContext::filter_context`'s doc), 3-symbol alphabet
/// (`DAV1D_N_SWITCHABLE_FILTERS`).
pub(super) fn filter_cdf() -> [[Vec<u16>; 8]; 2] {
    [
        [
            multi_ctx_cdf(&[31935, 32720]),
            multi_ctx_cdf(&[5568, 32719]),
            multi_ctx_cdf(&[422, 2938]),
            multi_ctx_cdf(&[28244, 32608]),
            multi_ctx_cdf(&[31206, 31953]),
            multi_ctx_cdf(&[4862, 32121]),
            multi_ctx_cdf(&[770, 1152]),
            multi_ctx_cdf(&[20889, 25637]),
        ],
        [
            multi_ctx_cdf(&[31910, 32724]),
            multi_ctx_cdf(&[4120, 32712]),
            multi_ctx_cdf(&[305, 2247]),
            multi_ctx_cdf(&[27403, 32636]),
            multi_ctx_cdf(&[31022, 32009]),
            multi_ctx_cdf(&[2963, 32093]),
            multi_ctx_cdf(&[601, 943]),
            multi_ctx_cdf(&[14969, 21398]),
        ],
    ]
}

/// `drl_bit` (spec 7.10.2.10's DRL index read, single-ref only -- `read_drl_bit`'s doc) --
/// real spec/rav1d default CDFs (`default_cdf.m.drl_bit`, `src/cdf.c`), 3 contexts
/// (`crate::tile::context::get_drl_context`'s doc). Raw probs 13104/24560/18945.
pub(super) fn drl_bit_cdf() -> [Vec<u16>; 3] {
    [13104, 24560, 18945].map(binary_ctx_cdf)
}

/// seg_pred/seg_id (spec 5.11.9/5.11.10 `segment_id()`): real spec/rav1d default CDFs
/// (`default_cdf.m.seg_pred`/`.seg_id`, `src/cdf.c`).
pub(super) fn seg_pred_cdf() -> [Vec<u16>; 3] {
    [16384, 16384, 16384].map(binary_ctx_cdf)
}

pub(super) fn seg_id_cdf() -> [Vec<u16>; 3] {
    [
        multi_ctx_cdf(&[5622, 7893, 16093, 18233, 27809, 28373, 32533]),
        multi_ctx_cdf(&[14274, 18230, 22557, 24935, 29980, 30851, 32344]),
        multi_ctx_cdf(&[27527, 28487, 28723, 28890, 32397, 32647, 32679]),
    ]
}

/// Palette (spec 5.11.46 `palette_mode_info()` + per-pixel color-index tokens): real
/// spec/rav1d default CDFs (`default_cdf.m.pal_y`/`.pal_uv`/`.pal_sz`/`.color_map`,
/// `src/cdf.c`); not qindex-bucketed.
pub(super) fn pal_y_cdf() -> [[Vec<u16>; 3]; 7] {
    [
        [31676, 3419, 1261].map(binary_ctx_cdf),
        [31912, 2859, 980].map(binary_ctx_cdf),
        [31823, 3400, 781].map(binary_ctx_cdf),
        [32030, 3561, 904].map(binary_ctx_cdf),
        [32309, 7337, 1462].map(binary_ctx_cdf),
        [32265, 4015, 1521].map(binary_ctx_cdf),
        [32450, 7946, 129].map(binary_ctx_cdf),
    ]
}

pub(super) fn pal_uv_cdf() -> [Vec<u16>; 2] {
    [32461, 21488].map(binary_ctx_cdf)
}

pub(super) fn pal_sz_cdf() -> [[Vec<u16>; 7]; 2] {
    [
        [
            multi_ctx_cdf(&[7952, 13000, 18149, 21478, 25527, 29241]),
            multi_ctx_cdf(&[7139, 11421, 16195, 19544, 23666, 28073]),
            multi_ctx_cdf(&[7788, 12741, 17325, 20500, 24315, 28530]),
            multi_ctx_cdf(&[8271, 14064, 18246, 21564, 25071, 28533]),
            multi_ctx_cdf(&[12725, 19180, 21863, 24839, 27535, 30120]),
            multi_ctx_cdf(&[9711, 14888, 16923, 21052, 25661, 27875]),
            multi_ctx_cdf(&[14940, 20797, 21678, 24186, 27033, 28999]),
        ],
        [
            multi_ctx_cdf(&[8713, 19979, 27128, 29609, 31331, 32272]),
            multi_ctx_cdf(&[5839, 15573, 23581, 26947, 29848, 31700]),
            multi_ctx_cdf(&[4426, 11260, 17999, 21483, 25863, 29430]),
            multi_ctx_cdf(&[3228, 9464, 14993, 18089, 22523, 27420]),
            multi_ctx_cdf(&[3768, 8886, 13091, 17852, 22495, 27207]),
            multi_ctx_cdf(&[2464, 8451, 12861, 21632, 25525, 28555]),
            multi_ctx_cdf(&[1269, 5435, 10433, 18963, 21700, 25865]),
        ],
    ]
}

pub(super) fn color_map_cdf() -> [[[Vec<u16>; 5]; 7]; 2] {
    [
        [
            // y, pal_sz 2..=8
            [28710, 16384, 10553, 27036, 31603].map(binary_ctx_cdf),
            [
                multi_ctx_cdf(&[27877, 30490]),
                multi_ctx_cdf(&[11532, 25697]),
                multi_ctx_cdf(&[6544, 30234]),
                multi_ctx_cdf(&[23018, 28072]),
                multi_ctx_cdf(&[31915, 32385]),
            ],
            [
                multi_ctx_cdf(&[25572, 28046, 30045]),
                multi_ctx_cdf(&[9478, 21590, 27256]),
                multi_ctx_cdf(&[7248, 26837, 29824]),
                multi_ctx_cdf(&[19167, 24486, 28349]),
                multi_ctx_cdf(&[31400, 31825, 32250]),
            ],
            [
                multi_ctx_cdf(&[24779, 26955, 28576, 30282]),
                multi_ctx_cdf(&[8669, 20364, 24073, 28093]),
                multi_ctx_cdf(&[4255, 27565, 29377, 31067]),
                multi_ctx_cdf(&[19864, 23674, 26716, 29530]),
                multi_ctx_cdf(&[31646, 31893, 32147, 32426]),
            ],
            [
                multi_ctx_cdf(&[23132, 25407, 26970, 28435, 30073]),
                multi_ctx_cdf(&[7443, 17242, 20717, 24762, 27982]),
                multi_ctx_cdf(&[6300, 24862, 26944, 28784, 30671]),
                multi_ctx_cdf(&[18916, 22895, 25267, 27435, 29652]),
                multi_ctx_cdf(&[31270, 31550, 31808, 32059, 32353]),
            ],
            [
                multi_ctx_cdf(&[23105, 25199, 26464, 27684, 28931, 30318]),
                multi_ctx_cdf(&[6950, 15447, 18952, 22681, 25567, 28563]),
                multi_ctx_cdf(&[7560, 23474, 25490, 27203, 28921, 30708]),
                multi_ctx_cdf(&[18544, 22373, 24457, 26195, 28119, 30045]),
                multi_ctx_cdf(&[31198, 31451, 31670, 31882, 32123, 32391]),
            ],
            [
                multi_ctx_cdf(&[21689, 23883, 25163, 26352, 27506, 28827, 30195]),
                multi_ctx_cdf(&[6892, 15385, 17840, 21606, 24287, 26753, 29204]),
                multi_ctx_cdf(&[5651, 23182, 25042, 26518, 27982, 29392, 30900]),
                multi_ctx_cdf(&[19349, 22578, 24418, 25994, 27524, 29031, 30448]),
                multi_ctx_cdf(&[31028, 31270, 31504, 31705, 31927, 32153, 32392]),
            ],
        ],
        [
            // uv, pal_sz 2..=8
            [29089, 16384, 8713, 29257, 31610].map(binary_ctx_cdf),
            [
                multi_ctx_cdf(&[25257, 29145]),
                multi_ctx_cdf(&[12287, 27293]),
                multi_ctx_cdf(&[7033, 27960]),
                multi_ctx_cdf(&[20145, 25405]),
                multi_ctx_cdf(&[30608, 31639]),
            ],
            [
                multi_ctx_cdf(&[24210, 27175, 29903]),
                multi_ctx_cdf(&[9888, 22386, 27214]),
                multi_ctx_cdf(&[5901, 26053, 29293]),
                multi_ctx_cdf(&[18318, 22152, 28333]),
                multi_ctx_cdf(&[30459, 31136, 31926]),
            ],
            [
                multi_ctx_cdf(&[22980, 25479, 27781, 29986]),
                multi_ctx_cdf(&[8413, 21408, 24859, 28874]),
                multi_ctx_cdf(&[2257, 29449, 30594, 31598]),
                multi_ctx_cdf(&[19189, 21202, 25915, 28620]),
                multi_ctx_cdf(&[31844, 32044, 32281, 32518]),
            ],
            [
                multi_ctx_cdf(&[22217, 24567, 26637, 28683, 30548]),
                multi_ctx_cdf(&[7307, 16406, 19636, 24632, 28424]),
                multi_ctx_cdf(&[4441, 25064, 26879, 28942, 30919]),
                multi_ctx_cdf(&[17210, 20528, 23319, 26750, 29582]),
                multi_ctx_cdf(&[30674, 30953, 31396, 31735, 32207]),
            ],
            [
                multi_ctx_cdf(&[21239, 23168, 25044, 26962, 28705, 30506]),
                multi_ctx_cdf(&[6545, 15012, 18004, 21817, 25503, 28701]),
                multi_ctx_cdf(&[3448, 26295, 27437, 28704, 30126, 31442]),
                multi_ctx_cdf(&[15889, 18323, 21704, 24698, 26976, 29690]),
                multi_ctx_cdf(&[30988, 31204, 31479, 31734, 31983, 32325]),
            ],
            [
                multi_ctx_cdf(&[21442, 23288, 24758, 26246, 27649, 28980, 30563]),
                multi_ctx_cdf(&[5863, 14933, 17552, 20668, 23683, 26411, 29273]),
                multi_ctx_cdf(&[3415, 25810, 26877, 27990, 29223, 30394, 31618]),
                multi_ctx_cdf(&[17965, 20084, 22232, 23974, 26274, 28402, 30390]),
                multi_ctx_cdf(&[31190, 31329, 31516, 31679, 31825, 32026, 32322]),
            ],
        ],
    ]
}

/// angle_delta_y/angle_delta_uv (spec `intra_angle_info_y`/`_uv`) CDFs, one per directional
/// mode: real spec/rav1d default values (`default_cdf.m.angle_delta`, `src/cdf.c`).
pub(super) fn angle_delta_cdf() -> [Vec<u16>; 8] {
    [
        multi_ctx_cdf(&[2180, 5032, 7567, 22776, 26989, 30217]),
        multi_ctx_cdf(&[2301, 5608, 8801, 23487, 26974, 30330]),
        multi_ctx_cdf(&[3780, 11018, 13699, 19354, 23083, 31286]),
        multi_ctx_cdf(&[4581, 11226, 15147, 17138, 21834, 28397]),
        multi_ctx_cdf(&[1737, 10927, 14509, 19588, 22745, 28823]),
        multi_ctx_cdf(&[2664, 10176, 12485, 17650, 21600, 30495]),
        multi_ctx_cdf(&[2240, 11096, 15453, 20341, 22561, 28917]),
        multi_ctx_cdf(&[3605, 10428, 12459, 17676, 21244, 30655]),
    ]
}

/// uv_mode CDFs, `[cfl_allowed][y_mode]` -- real spec/rav1d default values
/// (`default_cdf.m.uv_mode`, `src/cdf.c`). `[0]` (13-symbol, no CFL outcome) and `[1]`
/// (14-symbol, CFL_PRED as an extra outcome) are genuinely distinct default probability
/// sets, not the same values truncated.
pub(super) fn uv_mode_cdf() -> [[Vec<u16>; 13]; 2] {
    [
        [
            multi_ctx_cdf(&[
                22631, 24152, 25378, 25661, 25986, 26520, 27055, 27923, 28244, 30059, 30941, 31961,
            ]),
            multi_ctx_cdf(&[
                9513, 26881, 26973, 27046, 27118, 27664, 27739, 27824, 28359, 29505, 29800, 31796,
            ]),
            multi_ctx_cdf(&[
                9845, 9915, 28663, 28704, 28757, 28780, 29198, 29822, 29854, 30764, 31777, 32029,
            ]),
            multi_ctx_cdf(&[
                13639, 13897, 14171, 25331, 25606, 25727, 25953, 27148, 28577, 30612, 31355, 32493,
            ]),
            multi_ctx_cdf(&[
                9764, 9835, 9930, 9954, 25386, 27053, 27958, 28148, 28243, 31101, 31744, 32363,
            ]),
            multi_ctx_cdf(&[
                11825, 13589, 13677, 13720, 15048, 29213, 29301, 29458, 29711, 31161, 31441, 32550,
            ]),
            multi_ctx_cdf(&[
                14175, 14399, 16608, 16821, 17718, 17775, 28551, 30200, 30245, 31837, 32342, 32667,
            ]),
            multi_ctx_cdf(&[
                12885, 13038, 14978, 15590, 15673, 15748, 16176, 29128, 29267, 30643, 31961, 32461,
            ]),
            multi_ctx_cdf(&[
                12026, 13661, 13874, 15305, 15490, 15726, 15995, 16273, 28443, 30388, 30767, 32416,
            ]),
            multi_ctx_cdf(&[
                19052, 19840, 20579, 20916, 21150, 21467, 21885, 22719, 23174, 28861, 30379, 32175,
            ]),
            multi_ctx_cdf(&[
                18627, 19649, 20974, 21219, 21492, 21816, 22199, 23119, 23527, 27053, 31397, 32148,
            ]),
            multi_ctx_cdf(&[
                17026, 19004, 19997, 20339, 20586, 21103, 21349, 21907, 22482, 25896, 26541, 31819,
            ]),
            multi_ctx_cdf(&[
                12124, 13759, 14959, 14992, 15007, 15051, 15078, 15166, 15255, 15753, 16039, 16606,
            ]),
        ],
        [
            multi_ctx_cdf(&[
                10407, 11208, 12900, 13181, 13823, 14175, 14899, 15656, 15986, 20086, 20995, 22455,
                24212,
            ]),
            multi_ctx_cdf(&[
                4532, 19780, 20057, 20215, 20428, 21071, 21199, 21451, 22099, 24228, 24693, 27032,
                29472,
            ]),
            multi_ctx_cdf(&[
                5273, 5379, 20177, 20270, 20385, 20439, 20949, 21695, 21774, 23138, 24256, 24703,
                26679,
            ]),
            multi_ctx_cdf(&[
                6740, 7167, 7662, 14152, 14536, 14785, 15034, 16741, 18371, 21520, 22206, 23389,
                24182,
            ]),
            multi_ctx_cdf(&[
                4987, 5368, 5928, 6068, 19114, 20315, 21857, 22253, 22411, 24911, 25380, 26027,
                26376,
            ]),
            multi_ctx_cdf(&[
                5370, 6889, 7247, 7393, 9498, 21114, 21402, 21753, 21981, 24780, 25386, 26517,
                27176,
            ]),
            multi_ctx_cdf(&[
                4816, 4961, 7204, 7326, 8765, 8930, 20169, 20682, 20803, 23188, 23763, 24455, 24940,
            ]),
            multi_ctx_cdf(&[
                6608, 6740, 8529, 9049, 9257, 9356, 9735, 18827, 19059, 22336, 23204, 23964, 24793,
            ]),
            multi_ctx_cdf(&[
                5998, 7419, 7781, 8933, 9255, 9549, 9753, 10417, 18898, 22494, 23139, 24764, 25989,
            ]),
            multi_ctx_cdf(&[
                10660, 11298, 12550, 12957, 13322, 13624, 14040, 15004, 15534, 20714, 21789, 23443,
                24861,
            ]),
            multi_ctx_cdf(&[
                10522, 11530, 12552, 12963, 13378, 13779, 14245, 15235, 15902, 20102, 22696, 23774,
                25838,
            ]),
            multi_ctx_cdf(&[
                10099, 10691, 12639, 13049, 13386, 13665, 14125, 15163, 15636, 19676, 20474, 23519,
                25208,
            ]),
            multi_ctx_cdf(&[
                3144, 5087, 7382, 7504, 7593, 7690, 7801, 8064, 8232, 9248, 9875, 10521, 29048,
            ]),
        ],
    ]
}

/// cfl_alpha_signs (spec 5.11.45) CDF -- real spec/rav1d default values
/// (`default_cdf.m.cfl_sign`).
pub(super) fn cfl_sign_cdf() -> Vec<u16> {
    multi_ctx_cdf(&[1418, 2123, 13340, 18405, 26972, 28343, 32294])
}

/// cfl_alpha_u/cfl_alpha_v CDFs, one per context (0..=5) -- real spec/rav1d default values
/// (`default_cdf.m.cfl_alpha`).
pub(super) fn cfl_alpha_cdf() -> [Vec<u16>; 6] {
    [
        multi_ctx_cdf(&[
            7637, 20719, 31401, 32481, 32657, 32688, 32692, 32696, 32700, 32704, 32708, 32712,
            32716, 32720, 32724,
        ]),
        multi_ctx_cdf(&[
            14365, 23603, 28135, 31168, 32167, 32395, 32487, 32573, 32620, 32647, 32668, 32672,
            32676, 32680, 32684,
        ]),
        multi_ctx_cdf(&[
            11532, 22380, 28445, 31360, 32349, 32523, 32584, 32649, 32673, 32677, 32681, 32685,
            32689, 32693, 32697,
        ]),
        multi_ctx_cdf(&[
            26990, 31402, 32282, 32571, 32692, 32696, 32700, 32704, 32708, 32712, 32716, 32720,
            32724, 32728, 32732,
        ]),
        multi_ctx_cdf(&[
            17248, 26058, 28904, 30608, 31305, 31877, 32126, 32321, 32394, 32464, 32516, 32560,
            32576, 32593, 32622,
        ]),
        multi_ctx_cdf(&[
            14738, 21678, 25779, 27901, 29024, 30302, 30980, 31843, 32144, 32413, 32520, 32594,
            32622, 32656, 32660,
        ]),
    ]
}

/// use_filter_intra (spec `filter_intra_mode_info()`) CDFs -- real spec/rav1d default
/// values (`default_cdf.m.use_filter_intra`, `src/cdf.c`), reordered from dav1d's `BS_*`
/// array order into this crate's own `BlockSize` discriminant order (`Block4x4=0,
/// Block4x8=1, Block8x4=2, Block8x8=3, Block8x16=4, Block16x8=5, Block16x16=6, Block16x32=7,
/// Block32x16=8, Block32x32=9, Block32x64=10, Block64x32=11, Block64x64=12, Block64x128=13,
/// Block128x64=14, Block128x128=15, Block32x8=16, Block64x16=17, Block128x32=18,
/// Block8x32=19, Block16x64=20, Block32x128=21` -- see `tile::partition::BlockSize`).
/// `Block128x32`/`Block32x128` have no dav1d/spec counterpart (see field doc) -- given the
/// same harmless `16384` dav1d itself uses for every size the real gate can't select.
/// Indexed by `BlockSize`'s discriminant (declaration order: the 16 square/2:1 sizes, then
/// 16x4, 32x8, 64x16, 128x32, 4x16, 8x32, 16x64, 32x128). Values are dav1d's
/// `default_cdf.m.use_filter_intra`, which indexes by `BS_*` name; 128x32 and 32x128 do not
/// exist in dav1d (never coded) and keep the neutral 16384.
pub(super) fn use_filter_intra_cdf() -> [Vec<u16>; 24] {
    [
        binary_ctx_cdf(4621),  // Block4x4
        binary_ctx_cdf(6743),  // Block4x8
        binary_ctx_cdf(5893),  // Block8x4
        binary_ctx_cdf(7866),  // Block8x8
        binary_ctx_cdf(12551), // Block8x16
        binary_ctx_cdf(9394),  // Block16x8
        binary_ctx_cdf(12408), // Block16x16
        binary_ctx_cdf(14301), // Block16x32
        binary_ctx_cdf(12756), // Block32x16
        binary_ctx_cdf(22343), // Block32x32
        binary_ctx_cdf(16384), // Block32x64
        binary_ctx_cdf(16384), // Block64x32
        binary_ctx_cdf(16384), // Block64x64
        binary_ctx_cdf(16384), // Block64x128
        binary_ctx_cdf(16384), // Block128x64
        binary_ctx_cdf(16384), // Block128x128
        binary_ctx_cdf(10368), // Block16x4
        binary_ctx_cdf(18101), // Block32x8
        binary_ctx_cdf(16384), // Block64x16
        binary_ctx_cdf(16384), // Block128x32
        binary_ctx_cdf(12770), // Block4x16
        binary_ctx_cdf(20229), // Block8x32
        binary_ctx_cdf(16384), // Block16x64
        binary_ctx_cdf(16384), // Block32x128
    ]
}

/// filter_intra_mode (5-symbol) CDF -- real spec/rav1d default values
/// (`default_cdf.m.filter_intra`).
pub(super) fn filter_intra_mode_cdf() -> Vec<u16> {
    multi_ctx_cdf(&[8949, 12776, 17211, 29558])
}

/// txfm_split (spec 5.11.18 `read_var_tx_size`'s `txfm_split` symbol) CDFs, per
/// `[cat 0..=6][ctx 0..=2]`. `cat` packs the candidate size class and recursion depth
/// (`2*(4-candidate_class)-depth`, `crate::tile::coding_unit::read_var_tx_size`'s doc);
/// `ctx` is `TileContext::var_tx_context`'s `a+l` sum. Source: rav1d `Default_Txpart_Cdf`
/// (`src/cdf.rs`, `memorysafety/rav1d`, BSD-2-Clause).
pub(super) fn txpart_cdf() -> [[Vec<u16>; 3]; 7] {
    [
        [
            binary_ctx_cdf(28581),
            binary_ctx_cdf(23846),
            binary_ctx_cdf(20847),
        ],
        [
            binary_ctx_cdf(24315),
            binary_ctx_cdf(18196),
            binary_ctx_cdf(12133),
        ],
        [
            binary_ctx_cdf(18791),
            binary_ctx_cdf(10887),
            binary_ctx_cdf(11005),
        ],
        [
            binary_ctx_cdf(27179),
            binary_ctx_cdf(20004),
            binary_ctx_cdf(11281),
        ],
        [
            binary_ctx_cdf(26549),
            binary_ctx_cdf(19308),
            binary_ctx_cdf(14224),
        ],
        [
            binary_ctx_cdf(28015),
            binary_ctx_cdf(21546),
            binary_ctx_cdf(14400),
        ],
        [
            binary_ctx_cdf(28165),
            binary_ctx_cdf(22401),
            binary_ctx_cdf(16088),
        ],
    ]
}

/// kfym: real spec/rav1d default CDFs for key-frame intra_mode (spec 5.11.10
/// `kf_y_mode`), indexed [above_mode_class][left_mode_class] (0..=4 each, from
/// `INTRA_MODE_CONTEXT`). Source: rav1d `src/cdf.rs` `kfym` (`memorysafety/rav1d`,
/// BSD-2-Clause). Each leaf already stores the real spec's raw cumulative-style
/// probabilities; converted to this decoder's descending convention via the same
/// `32768 - p` transform `to_descending`/rav1d's `cdf0d` both use, with the 13th
/// (always-0) real entry and the adaptation-count slot appended explicitly.
pub(super) fn kfym() -> [[Vec<u16>; 5]; 5] {
    [
        [
            vec![
                17180, 15741, 13430, 12550, 12086, 11658, 10943, 9524, 8579, 4603, 3675, 2302, 0, 0,
            ],
            vec![
                20752, 14702, 13252, 12465, 12049, 11324, 10880, 9736, 8334, 4110, 2596, 1359, 0, 0,
            ],
            vec![
                22716, 21997, 10472, 9980, 9713, 9529, 8635, 7148, 6608, 3432, 2839, 1201, 0, 0,
            ],
            vec![
                18677, 17362, 16326, 13960, 13632, 13222, 12770, 10672, 8022, 3183, 1810, 306, 0, 0,
            ],
            vec![
                20646, 19503, 17165, 16267, 14159, 12735, 10377, 7185, 6331, 2507, 1695, 293, 0, 0,
            ],
        ],
        [
            vec![
                22745, 13183, 11920, 11328, 10936, 10008, 9679, 8745, 7387, 3754, 2286, 1332, 0, 0,
            ],
            vec![
                26785, 8669, 8208, 7882, 7702, 6973, 6855, 6345, 5158, 2863, 1492, 974, 0, 0,
            ],
            vec![
                25324, 19987, 12591, 12040, 11691, 11161, 10598, 9363, 8299, 4853, 3678, 2276, 0, 0,
            ],
            vec![
                24231, 18079, 17336, 15681, 15360, 14596, 14360, 12943, 8119, 3615, 1672, 558, 0, 0,
            ],
            vec![
                25225, 18537, 17272, 16573, 14863, 12051, 10784, 8252, 6767, 3093, 1787, 774, 0, 0,
            ],
        ],
        [
            vec![
                20155, 19177, 11385, 10764, 10456, 10191, 9367, 7713, 7039, 3230, 2463, 691, 0, 0,
            ],
            vec![
                23081, 19298, 14262, 13538, 13164, 12621, 12073, 10706, 9549, 5025, 3557, 1861, 0,
                0,
            ],
            vec![
                26585, 26263, 6744, 6516, 6402, 6334, 5686, 4414, 4213, 2301, 1974, 682, 0, 0,
            ],
            vec![
                22050, 21034, 17814, 15544, 15203, 14844, 14207, 11245, 8890, 3793, 2481, 516, 0, 0,
            ],
            vec![
                23574, 22910, 16267, 15505, 14344, 13597, 11205, 6807, 6207, 2696, 2031, 305, 0, 0,
            ],
        ],
        [
            vec![
                20166, 18369, 17280, 14387, 13990, 13453, 13044, 11349, 7708, 3072, 1851, 359, 0, 0,
            ],
            vec![
                24565, 18947, 18244, 15663, 15329, 14637, 14364, 13300, 7543, 3283, 1610, 426, 0, 0,
            ],
            vec![
                24317, 23037, 17764, 15125, 14756, 14343, 13698, 11230, 8163, 3650, 2690, 750, 0, 0,
            ],
            vec![
                25054, 23720, 23252, 16101, 15951, 15774, 15615, 14001, 6025, 2379, 1232, 240, 0, 0,
            ],
            vec![
                23925, 22488, 21272, 17451, 16116, 14825, 13660, 10050, 6999, 2815, 1785, 283, 0, 0,
            ],
        ],
        [
            vec![
                20190, 19097, 16789, 15934, 13693, 11855, 9779, 7319, 6549, 2554, 1618, 291, 0, 0,
            ],
            vec![
                23205, 19142, 17688, 16876, 15012, 11905, 10561, 8532, 7388, 3115, 1625, 491, 0, 0,
            ],
            vec![
                24412, 23867, 15152, 14512, 13418, 12662, 10170, 6821, 6302, 2868, 2245, 507, 0, 0,
            ],
            vec![
                21933, 20953, 19644, 16726, 15750, 14729, 13821, 10015, 8153, 3279, 1885, 286, 0, 0,
            ],
            vec![
                25150, 24480, 22909, 22259, 17382, 14111, 9865, 3992, 3588, 1413, 966, 175, 0, 0,
            ],
        ],
    ]
}

/// `inter_mode()` (spec 5.11.23) -- real spec/rav1d default CDFs + real per-context
/// adaptation, one context each for the 3 cascaded booleans (`newmv`/`globalmv`/`refmv`,
/// see `SymbolDecoder::read_inter_mode`'s doc for the decision tree), context from
/// `crate::tile::TileContext::inter_mode_context` (mirrors rav1d's packed
/// `refmv_ctx<<4|globalmv_ctx<<3|newmv_ctx`, `src/refmvs.rs`). Source: rav1d
/// `newmv_mode`/`globalmv_mode`/`refmv_mode` (`memorysafety/rav1d`, BSD-2-Clause,
/// `src/cdf.rs`), same `32768-p` per-context transform as `skip_cdf`/ref_frame's CDFs.
pub(super) fn newmv_mode_cdf() -> [Vec<u16>; 6] {
    [24035, 16630, 15339, 8386, 12222, 4676].map(binary_ctx_cdf)
}

pub(super) fn globalmv_mode_cdf() -> [Vec<u16>; 2] {
    [2175, 1054].map(binary_ctx_cdf)
}

pub(super) fn refmv_mode_cdf() -> [Vec<u16>; 6] {
    [23974, 24188, 17848, 28622, 24312, 19923].map(binary_ctx_cdf)
}

/// `compound_mode` (spec 5.11.24, 8 symbols) -- real spec/rav1d default CDFs + real
/// per-context adaptation, context from
/// `crate::tile::TileContext::compound_mode_context` (mirrors rav1d's compound remap of
/// `refmv_ctx`/`newmv_ctx`, `src/refmvs.rs`). Source: rav1d `comp_inter_mode`
/// (`memorysafety/rav1d`, BSD-2-Clause, `src/cdf.rs`), same per-element `32768-p` + trailing
/// implicit-0 + adaptation-count-slot transform as `kfym`/`partition_cdfs`.
pub(super) fn compound_mode_cdf() -> [Vec<u16>; 8] {
    [
        multi_ctx_cdf(&[7760, 13823, 15808, 17641, 19156, 20666, 26891]),
        multi_ctx_cdf(&[10730, 19452, 21145, 22749, 24039, 25131, 28724]),
        multi_ctx_cdf(&[10664, 20221, 21588, 22906, 24295, 25387, 28436]),
        multi_ctx_cdf(&[13298, 16984, 20471, 24182, 25067, 25736, 26422]),
        multi_ctx_cdf(&[18904, 23325, 25242, 27432, 27898, 28258, 30758]),
        multi_ctx_cdf(&[10725, 17454, 20124, 22820, 24195, 25168, 26046]),
        multi_ctx_cdf(&[17125, 24273, 25814, 27492, 28214, 28704, 30592]),
        multi_ctx_cdf(&[13046, 23214, 24505, 25942, 27435, 28442, 29330]),
    ]
}

/// MV joint CDF (4 symbols: ZERO, HNZVZ, HZVNZ, HNZVNZ), the spec's ascending
/// `Default_Mv_Joint_Cdf` (dav1d `default_mv_cdf.joint`).
pub(super) fn mv_joint_cdf() -> Vec<u16> {
    to_descending(&[0, 4096, 11264, 19328, CDF_SCALE])
}

/// delta_q (spec 5.11.38 `read_delta_qindex`) CDF -- real spec/rav1d default value
/// (`default_cdf.m.delta_q`, `src/cdf.c`, `CDF3(28160, 32120, 32677)`). Real 4-symbol
/// alphabet (`0..=2` used directly, `3` triggers `SymbolDecoder::read_delta_q`'s real
/// golomb extension) -- this crate's previous 5-symbol hand-fabricated version collapsed
/// a nonexistent "4+" outcome into the alphabet, a real shape mismatch (see that method's
/// doc for the desync this caused).
pub(super) fn delta_q_cdf() -> Vec<u16> {
    multi_ctx_cdf(&[28160, 32120, 32677])
}

/// delta_lf (spec 5.11.38 `read_delta_lf`) CDFs, one per real spec index (`0` for the
/// single-component case, `1..=4` for `delta_lf_multi`'s per-plane components -- see
/// `SymbolDecoder::read_delta_lf`'s doc) -- real spec/rav1d default value
/// (`default_cdf.m.delta_lf`, all 5 entries share the identical default,
/// `CDF3(28160, 32120, 32677)`, same as `delta_q`'s).
pub(super) fn delta_lf_cdf() -> [Vec<u16>; 5] {
    std::array::from_fn(|_| multi_ctx_cdf(&[28160, 32120, 32677]))
}

/// transform_type(): real spec/rav1d default CDFs, indexed [tx_size_class][...]. Source:
/// rav1d `txtp_intra1`/`txtp_intra2`/`txtp_inter1`/`txtp_inter2`/`txtp_inter3`, first
/// qindex-bucket variant.
pub(super) fn txtp_intra1_cdf() -> [[Vec<u16>; 13]; 2] {
    [
        [
            multi_ctx_cdf(&[1535, 8035, 9461, 12751, 23467, 27825]),
            multi_ctx_cdf(&[564, 3335, 9709, 10870, 18143, 28094]),
            multi_ctx_cdf(&[672, 3247, 3676, 11982, 19415, 23127]),
            multi_ctx_cdf(&[5279, 13885, 15487, 18044, 23527, 30252]),
            multi_ctx_cdf(&[4423, 6074, 7985, 10416, 25693, 29298]),
            multi_ctx_cdf(&[1486, 4241, 9460, 10662, 16456, 27694]),
            multi_ctx_cdf(&[439, 2838, 3522, 6737, 18058, 23754]),
            multi_ctx_cdf(&[1190, 4233, 4855, 11670, 20281, 24377]),
            multi_ctx_cdf(&[1045, 4312, 8647, 10159, 18644, 29335]),
            multi_ctx_cdf(&[202, 3734, 4747, 7298, 17127, 24016]),
            multi_ctx_cdf(&[447, 4312, 6819, 8884, 16010, 23858]),
            multi_ctx_cdf(&[277, 4369, 5255, 8905, 16465, 22271]),
            multi_ctx_cdf(&[3409, 5436, 10599, 15599, 19687, 24040]),
        ],
        [
            multi_ctx_cdf(&[1870, 13742, 14530, 16498, 23770, 27698]),
            multi_ctx_cdf(&[326, 8796, 14632, 15079, 19272, 27486]),
            multi_ctx_cdf(&[484, 7576, 7712, 14443, 19159, 22591]),
            multi_ctx_cdf(&[1126, 15340, 15895, 17023, 20896, 30279]),
            multi_ctx_cdf(&[655, 4854, 5249, 5913, 22099, 27138]),
            multi_ctx_cdf(&[1299, 6458, 8885, 9290, 14851, 25497]),
            multi_ctx_cdf(&[311, 5295, 5552, 6885, 16107, 22672]),
            multi_ctx_cdf(&[883, 8059, 8270, 11258, 17289, 21549]),
            multi_ctx_cdf(&[741, 7580, 9318, 10345, 16688, 29046]),
            multi_ctx_cdf(&[110, 7406, 7915, 9195, 16041, 23329]),
            multi_ctx_cdf(&[363, 7974, 9357, 10673, 15629, 24474]),
            multi_ctx_cdf(&[153, 7647, 8112, 9936, 15307, 19996]),
            multi_ctx_cdf(&[3511, 6332, 11165, 15335, 19323, 23594]),
        ],
    ]
}

pub(super) fn txtp_intra2_cdf() -> [[Vec<u16>; 13]; 3] {
    let txtp_intra2_uniform =
        || std::array::from_fn::<_, 13, _>(|_| multi_ctx_cdf(&[6554, 13107, 19661, 26214]));
    [
        txtp_intra2_uniform(),
        txtp_intra2_uniform(),
        [
            multi_ctx_cdf(&[1127, 12814, 22772, 27483]),
            multi_ctx_cdf(&[145, 6761, 11980, 26667]),
            multi_ctx_cdf(&[362, 5887, 11678, 16725]),
            multi_ctx_cdf(&[385, 15213, 18587, 30693]),
            multi_ctx_cdf(&[25, 2914, 23134, 27903]),
            multi_ctx_cdf(&[60, 4470, 11749, 23991]),
            multi_ctx_cdf(&[37, 3332, 14511, 21448]),
            multi_ctx_cdf(&[157, 6320, 13036, 17439]),
            multi_ctx_cdf(&[119, 6719, 12906, 29396]),
            multi_ctx_cdf(&[47, 5537, 12576, 21499]),
            multi_ctx_cdf(&[269, 6076, 11258, 23115]),
            multi_ctx_cdf(&[83, 5615, 12001, 17228]),
            multi_ctx_cdf(&[1968, 5556, 12023, 18547]),
        ],
    ]
}

pub(super) fn txtp_inter1_cdf() -> [Vec<u16>; 2] {
    [
        multi_ctx_cdf(&[
            4458, 5560, 7695, 9709, 13330, 14789, 17537, 20266, 21504, 22848, 23934, 25474, 27727,
            28915, 30631,
        ]),
        multi_ctx_cdf(&[
            1645, 2573, 4778, 5711, 7807, 8622, 10522, 15357, 17674, 20408, 22517, 25010, 27116,
            28856, 30749,
        ]),
    ]
}

pub(super) fn txtp_inter2_cdf() -> Vec<u16> {
    multi_ctx_cdf(&[
        770, 2421, 5225, 12907, 15819, 18927, 21561, 24089, 26595, 28526, 30529,
    ])
}

pub(super) fn txtp_inter3_cdf() -> [Vec<u16>; 4] {
    [16384, 4167, 1998, 748].map(binary_ctx_cdf)
}

/// tx_size(): real spec/rav1d default CDFs, indexed [max_tx_class-1][ctx]. Source: rav1d
/// `m.txsz`.
pub(super) fn txsz_cdf() -> [[Vec<u16>; 3]; 4] {
    [
        [
            multi_ctx_cdf(&[19968]),
            multi_ctx_cdf(&[19968]),
            multi_ctx_cdf(&[24320]),
        ],
        [
            multi_ctx_cdf(&[12272, 30172]),
            multi_ctx_cdf(&[12272, 30172]),
            multi_ctx_cdf(&[18677, 30848]),
        ],
        [
            multi_ctx_cdf(&[12986, 15180]),
            multi_ctx_cdf(&[12986, 15180]),
            multi_ctx_cdf(&[24302, 25602]),
        ],
        [
            multi_ctx_cdf(&[5782, 11475]),
            multi_ctx_cdf(&[5782, 11475]),
            multi_ctx_cdf(&[16803, 22759]),
        ],
    ]
}

/// Reference-frame selection: real spec/rav1d default probabilities (`memorysafety/rav1d`,
/// BSD-2-Clause, `src/cdf.rs`'s `comp`/`comp_dir`/`r#ref`/`comp_fwd_ref`/`comp_bwd_ref`/
/// `comp_uni_ref` fields), one raw prob per context -- same `32768 - p` transform as
/// `skip_cdf` (see that field's doc), applied per-context via `binary_ctx_cdf`. Context
/// derivation: `crate::tile::TileContext`'s `comp_mode_context`/`comp_ref_type_context`/
/// `single_ref_p*_context`/`uni_comp_ref_p1_context` (mirrors rav1d's `get_comp_ctx`/
/// `get_comp_dir_ctx`/`av1_get_*_ctx`/`av1_get_uni_p1_ctx`, `src/env.rs`).
pub(super) fn comp_mode_cdf() -> [Vec<u16>; 5] {
    [26828, 24035, 12031, 10640, 2901].map(binary_ctx_cdf)
}

pub(super) fn comp_ref_type_cdf() -> [Vec<u16>; 5] {
    [1198, 2070, 9166, 7499, 22475].map(binary_ctx_cdf)
}

pub(super) fn single_ref_p1_cdf() -> [Vec<u16>; 3] {
    [4897, 16973, 29744].map(binary_ctx_cdf)
}

pub(super) fn single_ref_p2_cdf() -> [Vec<u16>; 3] {
    [1555, 16751, 30279].map(binary_ctx_cdf)
}

pub(super) fn single_ref_p3_cdf() -> [Vec<u16>; 3] {
    [4236, 19647, 31194].map(binary_ctx_cdf)
}

pub(super) fn single_ref_p4_cdf() -> [Vec<u16>; 3] {
    [8650, 24773, 31895].map(binary_ctx_cdf)
}

pub(super) fn single_ref_p5_cdf() -> [Vec<u16>; 3] {
    [904, 11014, 26875].map(binary_ctx_cdf)
}

pub(super) fn single_ref_p6_cdf() -> [Vec<u16>; 3] {
    [1444, 15087, 30304].map(binary_ctx_cdf)
}

pub(super) fn comp_ref_cdf() -> [Vec<u16>; 3] {
    [4946, 19891, 30731].map(binary_ctx_cdf)
}

pub(super) fn comp_ref_p1_cdf() -> [Vec<u16>; 3] {
    [9468, 22441, 31059].map(binary_ctx_cdf)
}

pub(super) fn comp_ref_p2_cdf() -> [Vec<u16>; 3] {
    [1503, 15160, 27544].map(binary_ctx_cdf)
}

pub(super) fn comp_bwdref_cdf() -> [Vec<u16>; 3] {
    [2235, 17182, 30606].map(binary_ctx_cdf)
}

pub(super) fn comp_bwdref_p1_cdf() -> [Vec<u16>; 3] {
    [1423, 15175, 30489].map(binary_ctx_cdf)
}

pub(super) fn uni_comp_ref_cdf() -> [Vec<u16>; 3] {
    [5284, 23152, 31774].map(binary_ctx_cdf)
}

pub(super) fn uni_comp_ref_p1_cdf() -> [Vec<u16>; 3] {
    [3865, 14173, 25120].map(binary_ctx_cdf)
}

pub(super) fn uni_comp_ref_p2_cdf() -> [Vec<u16>; 3] {
    [3128, 15270, 26710].map(binary_ctx_cdf)
}

/// use_intrabc (screen-content coding only): dav1d `m.intrabc` default. It was a
/// hand-picked 0.97 placeholder before.
pub(super) fn use_intrabc_cdf() -> Vec<u16> {
    binary_ctx_cdf(30531)
}

/// Loop restoration: dav1d `m.restore_switchable`/`restore_wiener`/`restore_sgrproj`.
pub(super) fn restore_switchable_cdf() -> Vec<u16> {
    multi_ctx_cdf(&[9413, 22581])
}

pub(super) fn restore_wiener_cdf() -> Vec<u16> {
    binary_ctx_cdf(11570)
}

pub(super) fn restore_sgrproj_cdf() -> Vec<u16> {
    binary_ctx_cdf(16855)
}

/// Both motion vector components' CDFs (dav1d `default_mv_cdf.comp`): the spec gives the two
/// components the same defaults.
pub(super) fn mv_comp() -> [MvComponentCdfs; 2] {
    [mv_component(), mv_component()]
}

fn mv_component() -> MvComponentCdfs {
    MvComponentCdfs {
        sign: binary_ctx_cdf(16384),
        classes: multi_ctx_cdf(&[
            28672, 30976, 31858, 32320, 32551, 32656, 32740, 32757, 32762, 32767,
        ]),
        class0: binary_ctx_cdf(27648),
        class0_fp: [
            multi_ctx_cdf(&[16384, 24576, 26624]),
            multi_ctx_cdf(&[12288, 21248, 24128]),
        ],
        class_n: [
            17408, 17920, 18944, 20480, 22528, 24576, 28672, 29952, 29952, 30720,
        ]
        .map(binary_ctx_cdf),
        class_n_fp: multi_ctx_cdf(&[8192, 17408, 21248]),
        class0_hp: binary_ctx_cdf(20480),
        class_n_hp: binary_ctx_cdf(16384),
    }
}
