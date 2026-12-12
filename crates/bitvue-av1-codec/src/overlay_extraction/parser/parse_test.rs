//! `ParsedFrame::parse_with_ref_state` pinned over whole fixture clips: every packet is parsed
//! with the reference state threaded from the packets before it, and the complete `Debug` of the
//! result (every header value, OBU range, tile range and the tile bytes) goes into one hash.
//! Re-recorded when the OBU payload ranges were fixed (#232): with every range zeroed, the old and
//! the new code give identical hashes for all six clips, so only the ranges changed. Re-recorded
//! again for #233 (the reference order hints are taken per frame header): with `ref_frame_sign_bias`
//! and `ref_order_distance` zeroed, old and new code give identical hashes for all six clips.
//! Re-recorded for #591 (`delta_lf_res` kept): with `, delta_lf_res: 0` cut out of the `Debug`
//! text the old hashes came out again for all six clips. Re-recorded for #592 (`delta_q_res` kept):
//! with `, delta_q_res: 0` (`: 2` in the aomenc clips) cut out the old hashes came out again.
//! Re-recorded for #983 (`cdef_enabled`, and `CdefInfo::strengths` in the header): with
//! `, cdef_enabled: true|false` and `, strengths: [...]` cut out the old hashes came out again.
//! Re-recorded for #988 (`segment_lossless`, `segment_qidx_is_zero` added): with those two fields
//! cut out of the `Debug` text the old hashes came out again for all six clips.

use super::ParsedFrame;
use crate::frame_header_full::RefFrameState;
use crate::ObuType;

fn fnv(hash: &mut u64, bytes: &[u8]) {
    for b in bytes {
        *hash ^= u64::from(*b);
        *hash = hash.wrapping_mul(0x100000001b3);
    }
}

fn clip_hash(ivf: &[u8]) -> u64 {
    let (_header, packets) = crate::parse_ivf_frames(ivf).unwrap();
    let seq = packets
        .iter()
        .find_map(|p| {
            crate::parse_all_obus(&p.data)
                .ok()?
                .into_iter()
                .find_map(|o| {
                    (o.header.obu_type == ObuType::SequenceHeader).then(|| {
                        let mut out = vec![((ObuType::SequenceHeader as u8) << 3) | 0x02];
                        out.extend(crate::encode_uleb128(o.payload.len() as u64));
                        out.extend_from_slice(&o.payload);
                        out
                    })
                })
        })
        .expect("clip has a sequence header");
    let mut state = RefFrameState::new();
    let mut hash = 0xcbf29ce484222325u64;
    for packet in &packets {
        let data = [seq.as_slice(), packet.data.as_slice()].concat();
        let parsed = ParsedFrame::parse_with_ref_state(&data, &mut state).unwrap();
        fnv(&mut hash, format!("{parsed:?}").as_bytes());
        fnv(&mut hash, &parsed.tile_data);
    }
    hash
}

macro_rules! clip_case {
    ($name:ident, $file:literal, $hash:expr) => {
        #[test]
        fn $name() {
            let ivf = include_bytes!(concat!("../../../../../test_data/", $file));
            assert_eq!(clip_hash(ivf), $hash);
        }
    };
}

clip_case!(fixture_clip, "av1_test.ivf", 7457638593284318853);
clip_case!(aomenc_clip, "av1_aomenc_testsrc2.ivf", 5461155618352301350);
clip_case!(rav1e_clip, "av1_rav1e_testsrc2.ivf", 6510157269496709166);
clip_case!(svtav1_clip, "av1_svtav1_testsrc2.ivf", 9466428733020286276);
clip_case!(tiles5_clip, "av1_aomenc_tiles5.ivf", 10618731941889798383);
clip_case!(
    tile_groups_clip,
    "av1_aomenc_tilegroups.ivf",
    3190638217793393391
);

fn grid_of(width: u32, height: u32, sb_size: u32) -> (u32, u32) {
    let mut frame = ParsedFrame::scaffold(std::sync::Arc::from(&[][..]));
    frame.dimensions.width = width;
    frame.dimensions.height = height;
    frame.dimensions.sb_size = sb_size;
    frame.finish_superblock_grid();
    (frame.dimensions.sb_cols, frame.dimensions.sb_rows)
}

#[test]
fn superblock_grid_rounds_partial_superblocks_up() {
    assert_eq!(grid_of(64, 64, 64), (1, 1));
    assert_eq!(grid_of(65, 129, 64), (2, 3));
    assert_eq!(grid_of(352, 288, 128), (3, 3));
}

#[test]
fn superblock_grid_is_left_alone_until_both_size_and_superblock_size_are_known() {
    // The scaffold's own 30 x 17 grid stays when either input is missing.
    assert_eq!(grid_of(0, 1080, 64), (30, 17));
    assert_eq!(grid_of(1920, 1080, 0), (30, 17));
}
