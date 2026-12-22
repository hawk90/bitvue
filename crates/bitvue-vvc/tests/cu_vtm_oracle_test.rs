//! Coding units of real H.266 clips against the VTM 24.0 reference decoder's block
//! statistics (#986): every CU the CTU parser reports must be one of VTM's, with the same
//! position, size, prediction mode, skip and merge flag; a CTU it reports as complete must
//! hold exactly VTM's luma CUs of that CTU, in decoding order.
//!
//! Fixtures `tests/fixtures/<clip>.cus` come from `scripts/vvc_cu_fixture.py` (see
//! `test_data/README.md`): `poc x y w h mode skip merge`, mode as VTM's `PredMode` (0 inter,
//! 1 intra, 2 IBC, 3 palette), merge -1 where VTM does not print it.

bitvue_test_alloc::install!();

use bitvue_vvc::overlay_extraction::{picture_slices, CodingTreeUnit, PredMode};
use bitvue_vvc::slice::ParameterSets;
use bitvue_vvc::{parse_nal_units, NalUnit, NalUnitType};
use std::collections::BTreeMap;
use std::sync::Mutex;

/// Why parses stopped, by clip, for the log.
static STOPS: Mutex<BTreeMap<String, usize>> = Mutex::new(BTreeMap::new());

/// `(x, y, w, h, mode, skip, merge)`.
type Cu = (u32, u32, u32, u32, i32, i32, i32);

/// `InterDir` and the MVDs of L0 and L1 in quarter samples, for inter AMVP CUs.
type Amvp = (i32, [i32; 4]);

fn read_fixture(name: &str) -> BTreeMap<u32, Vec<(Cu, Amvp)>> {
    let path = format!("{}/tests/fixtures/{name}.cus", env!("CARGO_MANIFEST_DIR"));
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    let mut out: BTreeMap<u32, Vec<(Cu, Amvp)>> = BTreeMap::new();
    for line in text.lines() {
        let v: Vec<i64> = line.split(' ').map(|t| t.parse().unwrap()).collect();
        let cu = (
            v[1] as u32,
            v[2] as u32,
            v[3] as u32,
            v[4] as u32,
            v[5] as i32,
            v[6] as i32,
            v[7] as i32,
        );
        let amvp = (
            v[8] as i32,
            [v[9] as i32, v[10] as i32, v[11] as i32, v[12] as i32],
        );
        out.entry(v[0] as u32).or_default().push((cu, amvp));
    }
    out
}

/// The CTUs of every picture of a stream, by POC (`ph_pic_order_cnt_lsb`; the clips do not
/// wrap), with the parameter sets received before each picture.
pub fn pictures(data: &[u8]) -> Vec<(u32, Vec<CodingTreeUnit>)> {
    let units = parse_nal_units(data).unwrap();
    let mut out = Vec::new();
    let ps = ParameterSets::default();
    let mut i = 0;
    while i < units.len() {
        // A picture starts at a picture header NAL unit or a slice with its own header;
        // `picture_slices` reads the SPS/PPS/APS NAL units from the start of the stream.
        let starts_picture = match units[i].nal_type() {
            NalUnitType::PhNut => true,
            t if t.is_vcl() => {
                i == 0
                    || !matches!(units[i - 1].nal_type(), NalUnitType::PhNut)
                        && starts_with_ph_in_sh(&units[i])
            }
            _ => false,
        };
        if starts_picture {
            let mut window: Vec<NalUnit> = units[..i]
                .iter()
                .filter(|u| {
                    matches!(
                        u.nal_type(),
                        NalUnitType::SpsNut
                            | NalUnitType::PpsNut
                            | NalUnitType::PrefixApsNut
                            | NalUnitType::SuffixApsNut
                    )
                })
                .cloned()
                .collect();
            window.extend(units[i..].iter().cloned());
            if let Some(pic) = picture_slices(&window, &ps) {
                let poc = pic.slices[0]
                    .1
                    .picture_header(pic.ph.as_ref())
                    .map(|h| h.ph_pic_order_cnt_lsb)
                    .unwrap();
                let ctus = pic
                    .slices
                    .iter()
                    .flat_map(|(nal, sh)| pic.ctus(nal, sh))
                    .collect();
                out.push((poc, ctus));
            }
        }
        i += 1;
    }
    out
}

/// `sh_picture_header_in_slice_header_flag` is the first bit of the slice RBSP.
fn starts_with_ph_in_sh(u: &NalUnit) -> bool {
    u.payload.first().is_some_and(|b| b & 0x80 != 0)
}

fn mode_code(m: PredMode) -> i32 {
    match m {
        PredMode::Inter | PredMode::Skip => 0,
        PredMode::Intra => 1,
        PredMode::Ibc => 2,
        PredMode::Palette => 3,
    }
}

/// Our CUs against VTM's; returns (CUs reported, inter AMVP CUs among them, complete CTUs,
/// CTUs).
fn check(name: &str, data: &[u8]) -> (usize, usize, usize, usize) {
    let want = read_fixture(name);
    let pics = pictures(data);
    assert_eq!(pics.len(), want.len(), "{name}: pictures");
    let (mut n_cu, mut n_amvp, mut n_complete, mut n_ctu) = (0, 0, 0, 0);
    for (poc, ctus) in &pics {
        let vtm = &want[poc];
        for c in ctus {
            n_ctu += 1;
            if let Some(r) = &c.stop {
                *STOPS
                    .lock()
                    .unwrap()
                    .entry(format!("{name}: {r}"))
                    .or_default() += 1;
            }
            let in_ctu = |cu: &&(Cu, Amvp)| {
                let cu = cu.0;
                cu.0 >= c.x && cu.0 < c.x + c.size && cu.1 >= c.y && cu.1 < c.y + c.size
            };
            let vtm_ctu: Vec<(Cu, Amvp)> = vtm.iter().filter(in_ctu).copied().collect();
            let luma: Vec<_> = c
                .coding_units
                .iter()
                .filter(|cu| cu.tree_type != 2)
                .collect();
            let ours: Vec<Cu> = luma
                .iter()
                .map(|cu| {
                    (
                        cu.x,
                        cu.y,
                        cu.width,
                        cu.height,
                        mode_code(cu.pred_mode),
                        i32::from(cu.skip_flag),
                        i32::from(cu.merge_flag),
                    )
                })
                .collect();
            for (k, o) in ours.iter().enumerate() {
                let (v, amvp) = vtm_ctu.get(k).copied().unwrap_or_else(|| {
                    panic!("{name} POC {poc} CTU ({}, {}): extra CU {o:?}", c.x, c.y)
                });
                // VTM prints no merge flag for intra/IBC-AMVP CUs.
                let v_merge = if v.6 < 0 { o.6 } else { v.6 };
                assert_eq!(
                    (o.0, o.1, o.2, o.3, o.4, o.5, o.6),
                    (v.0, v.1, v.2, v.3, v.4, v.5, v_merge),
                    "{name} POC {poc} CTU ({}, {}) CU {k}",
                    c.x,
                    c.y
                );
                let cu = luma[k];
                if v.4 == 0 && v.6 == 0 {
                    // MvdLX after AmvrShift (1/16) against VTM's quarter samples.
                    let q = |m: Option<bitvue_vvc::MotionVector>| {
                        m.map_or([0, 0], |m| {
                            assert!(m.x % 4 == 0 && m.y % 4 == 0, "{name}: 1/16 MVD {m:?}");
                            [m.x / 4, m.y / 4]
                        })
                    };
                    let dir = i32::from(cu.mvd_l0.is_some()) + 2 * i32::from(cu.mvd_l1.is_some());
                    let (l0, l1) = (q(cu.mvd_l0), q(cu.mvd_l1));
                    assert_eq!(
                        (dir, [l0[0], l0[1], l1[0], l1[1]]),
                        amvp,
                        "{name} POC {poc} AMVP CU {:?}",
                        o
                    );
                    n_amvp += 1;
                } else if v.4 != 2 {
                    // (IBC CUs: VTM prints no merge flag; their MVDs are compared by
                    // `ctu::vtm_oracle_tests`.)
                    assert_eq!(
                        (cu.mvd_l0, cu.mvd_l1),
                        (None, None),
                        "{name}: merge/intra MVD"
                    );
                }
            }
            if c.complete {
                assert_eq!(
                    ours.len(),
                    vtm_ctu.len(),
                    "{name} POC {poc} complete CTU {c:?} {vtm_ctu:?}"
                );
                n_complete += 1;
            }
            n_cu += ours.len();
        }
    }
    (n_cu, n_amvp, n_complete, n_ctu)
}

#[test]
fn clips_match_vtm() {
    let clips: [(&str, &[u8]); 10] = [
        (
            "vvc_vvenc_64x64_lowdelay",
            include_bytes!("../../../test_data/vvc_vvenc_64x64_lowdelay.266"),
        ),
        (
            "vvc_vvenc_64x64_cra_rasl",
            include_bytes!("../../../test_data/vvc_vvenc_64x64_cra_rasl.266"),
        ),
        (
            "vvc_vvenc_64x64_mono8_ctu32_lmcs",
            include_bytes!("../../../test_data/vvc_vvenc_64x64_mono8_ctu32_lmcs.266"),
        ),
        (
            "vvc_vvenc_128x64_tiles_wpp",
            include_bytes!("../../../test_data/vvc_vvenc_128x64_tiles_wpp.266"),
        ),
        (
            "vvc_vvenc_70x38_confwin_hrd_vui_ctu128",
            include_bytes!("../../../test_data/vvc_vvenc_70x38_confwin_hrd_vui_ctu128.266"),
        ),
        (
            "vvc_vvenc_64x48_static_ra",
            include_bytes!("../../../test_data/vvc_vvenc_64x48_static_ra.266"),
        ),
        (
            "vvc_vvenc_96x64_tiles_wpp_noep",
            include_bytes!("../../../test_data/vvc_vvenc_96x64_tiles_wpp_noep.266"),
        ),
        (
            "vvc_vvenc_64x64_pan_slow",
            include_bytes!("../../../test_data/vvc_vvenc_64x64_pan_slow.266"),
        ),
        (
            "vvc_vvenc_128x64_pan_wpp_sao",
            include_bytes!("../../../test_data/vvc_vvenc_128x64_pan_wpp_sao.266"),
        ),
        (
            "sample_176x144_9f_10bit",
            include_bytes!("../../bitvue-decode/tests/fixtures/vvc/sample_176x144_9f_10bit.266"),
        ),
    ];
    for (name, data) in clips {
        let r = check(name, data);
        eprintln!("{name}: {r:?}");
    }
    for (k, v) in STOPS.lock().unwrap().iter() {
        eprintln!("  {k}: {v}");
    }
}
