//! The CTU walk (#1137) against the H.265 reference decoder's (HM) syntax-element trace: every
//! CTU of every slice segment of the clips in test_data, element by element.
//!
//! `tests/fixtures/<stem>.hm` is `scripts/hevc_hm_trace_fixture.py trace <TAppDecoder> <clip>`
//! output (HM 20.0 built with the trace patch of the same script; HM is not in the repository
//! and CI needs none). The walk writes its trace in the same form ([`super::walk_picture`] with
//! `trace`) and the two are compared line by line: a slice segment line, a line per CTU with the
//! arithmetic decoder state (bit position in the substream, ivlCurrRange, ivlOffset) and its
//! sao() elements, and a line per coding unit with its state and every syntax element through
//! the coefficients of each residual block and QpY. A bin decoded with another context or a
//! wrong context state changes the decoder state at the next line even when the elements agree.
//! The first difference of each clip names the segment, CTU, coding unit and element.

use crate::nal::{NalUnit, NalUnitType};
use crate::overlay_extraction::walk_nal_units;
use crate::{parse_nal_units, parse_pps, parse_sps};
use std::collections::HashMap;

/// The clips with an HM trace fixture (`tests/fixtures/<stem>.hm`).
pub(super) const CLIPS: &[&str] = &[
    "hevc_hm_422_10bit_pcm_64x32.hevc",
    "hevc_hm_444_16bit_extprec_64x32.hevc",
    "hevc_hm_444_16bit_tiles_wpp_512x64.hevc",
    "hevc_hm_444_lossless_rdpcm_64x64.hevc",
    "hevc_hm_444_rext_64x64.hevc",
    "hevc_hm_444_rext_p_ctu64_64x64.hevc",
    "hevc_hm_dep_slices_wpp_128x64.hevc",
    "hevc_hm_tiles_pcm_512x128.hevc",
    "hevc_test.hevc",
    "hevc_x265_12bit_qp1_48x32.hevc",
    "hevc_x265_400_64x64.hevc",
    "hevc_x265_444_cu32_tu4_64x64.hevc",
    "hevc_x265_amp_tskip_dqp_96x64.hevc",
    "hevc_x265_main10_wpp_cu_lossless_64x64.hevc",
    "hevc_x265_skip_wpp_sao_64x64.hevc",
    "hevc_x265_slices_64x64.hevc",
    "sample_hevc.265",
];

pub(super) fn read(path: &str) -> Vec<u8> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    std::fs::read(root.join(path)).unwrap_or_else(|e| panic!("{path}: {e}"))
}

pub(super) fn stem(clip: &str) -> &str {
    clip.rsplit_once('.').map_or(clip, |(s, _)| s)
}

/// The walk of every picture of `clip` in decoding order (with `only`, of the pictures with
/// those indices; each picture is walked on its own): trace lines, and per picture walked whether
/// every segment was walked to its end with every CTU parsed.
pub(super) fn walk_clip(
    clip: &str,
    trace: bool,
    only: Option<&[usize]>,
) -> (Vec<String>, Vec<bool>) {
    let data = read(&format!("../../test_data/{clip}"));
    let nals = parse_nal_units(&data).unwrap();
    let mut params: Vec<NalUnit> = Vec::new();
    let mut sps_map = HashMap::new();
    let mut pps_sps = HashMap::new();
    let mut lines = Vec::new();
    let mut complete = Vec::new();
    let mut index = 0;
    let mut flush = |pic: &mut Vec<NalUnit>,
                     params: &[NalUnit],
                     sps_map: &HashMap<u8, crate::Sps>,
                     pps_sps: &HashMap<u8, u8>| {
        if pic.is_empty() {
            return;
        }
        index += 1;
        if only.is_some_and(|o| !o.contains(&(index - 1))) {
            pic.clear();
            return;
        }
        let pps_id = pps_id(&pic[0]);
        let sps = pps_id
            .and_then(|id| pps_sps.get(&id))
            .and_then(|id| sps_map.get(id));
        let Some(sps) = sps else {
            complete.push(false);
            pic.clear();
            return;
        };
        let mut all: Vec<NalUnit> = params.to_vec();
        all.append(pic);
        let (walk, headers_ok) = walk_nal_units(&all, sps, trace);
        lines.extend(walk.trace);
        complete.push(
            headers_ok
                && walk.segments.iter().all(|s| s.result.is_ok())
                && walk.decoded.iter().all(|&d| d),
        );
    };
    let mut pic: Vec<NalUnit> = Vec::new();
    for nal in nals {
        let t = nal.header.nal_unit_type;
        if t.is_vcl() {
            if nal.payload.first().is_some_and(|b| b & 0x80 != 0) {
                flush(&mut pic, &params, &sps_map, &pps_sps);
            }
            pic.push(nal);
            continue;
        }
        if matches!(
            t,
            NalUnitType::SpsNut | NalUnitType::PpsNut | NalUnitType::VpsNut
        ) {
            flush(&mut pic, &params, &sps_map, &pps_sps);
            if t == NalUnitType::SpsNut {
                if let Ok(s) = parse_sps(&nal.payload) {
                    sps_map.insert(s.sps_seq_parameter_set_id, s);
                }
            }
            if t == NalUnitType::PpsNut {
                if let Ok(p) = parse_pps(&nal.payload) {
                    pps_sps.insert(p.pps_pic_parameter_set_id, p.pps_seq_parameter_set_id);
                }
            }
            params.push(nal);
        }
    }
    flush(&mut pic, &params, &sps_map, &pps_sps);
    (lines, complete)
}

/// slice_pic_parameter_set_id of a slice segment NAL unit (7.3.6.1).
fn pps_id(nal: &NalUnit) -> Option<u8> {
    let bit = |i: usize| nal.payload.get(i / 8).map(|b| (b >> (7 - i % 8)) & 1);
    let mut i = 1 + usize::from(nal.header.nal_unit_type.is_irap());
    let mut zeros = 0;
    while bit(i)? == 0 {
        zeros += 1;
        i += 1;
    }
    i += 1;
    let mut v = 1u32;
    for _ in 0..zeros {
        v = (v << 1) | u32::from(bit(i)?);
        i += 1;
    }
    u8::try_from(v - 1).ok()
}

/// A fixture: its lines (comments left out, the POC of slice segment lines dropped: it is not
/// something the walk derives), whether the reference decoder stopped (`# stopped`: then its
/// last line was cut where it stopped and is left out too), and the pictures it keeps
/// (`# pictures 0,52`; all when absent).
pub(super) struct Fixture {
    pub(super) lines: Vec<String>,
    pub(super) stopped: bool,
    pub(super) pictures: Option<Vec<usize>>,
}

pub(super) fn fixture(stem: &str) -> Fixture {
    let text = String::from_utf8(read(&format!("tests/fixtures/{stem}.hm"))).unwrap();
    let stopped = text.lines().any(|l| l.starts_with("# stopped"));
    let pictures = text
        .lines()
        .find_map(|l| l.strip_prefix("# pictures "))
        .map(|p| p.split(',').map(|k| k.parse().unwrap()).collect());
    let mut lines: Vec<String> = text
        .lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
        .map(normalize)
        .collect();
    if stopped {
        lines.pop();
    }
    Fixture {
        lines,
        stopped,
        pictures,
    }
}

fn normalize(line: &str) -> String {
    match line.strip_prefix("S ") {
        Some(rest) => {
            let mut f = rest.split(' ');
            f.next();
            format!("S - {}", f.collect::<Vec<_>>().join(" "))
        }
        None => line.to_string(),
    }
}

/// The first difference between the walk's trace and the reference decoder's, with the slice
/// segment, CTU and coding unit it is in, or `None` when they are the same.
pub(super) fn first_difference(ours: &[String], hm: &[String]) -> Option<String> {
    let k = (0..ours.len().max(hm.len())).find(|&k| ours.get(k) != hm.get(k))?;
    let last = |prefix: &str| {
        hm[..k.min(hm.len())]
            .iter()
            .rev()
            .find(|l| l.starts_with(prefix))
            .cloned()
            .unwrap_or_default()
    };
    let (a, b) = (
        ours.get(k).map_or("<end>", String::as_str),
        hm.get(k).map_or("<end>", String::as_str),
    );
    let (ta, tb): (Vec<&str>, Vec<&str>) = (a.split(' ').collect(), b.split(' ').collect());
    let j = (0..ta.len().max(tb.len()))
        .find(|&j| ta.get(j) != tb.get(j))
        .unwrap_or(0);
    let what = if j < 4 && (a.starts_with("U ") || a.starts_with("T ")) {
        "position / decoder state".to_string()
    } else {
        format!(
            "element {j}: ours {:?}, HM {:?}",
            ta.get(j).copied().unwrap_or("<none>"),
            tb.get(j).copied().unwrap_or("<none>")
        )
    };
    Some(format!(
        "line {k}: {what}\n  segment {:?}, CTU {:?}\n  ours {a}\n  HM   {b}",
        last("S "),
        last("T ").split(" @").next().unwrap_or("")
    ))
}

/// Every CTU of every clip with a fixture walks as the reference decoder parses it.
#[test]
fn ctu_walk_matches_the_reference_decoder_trace() {
    let mut failures = Vec::new();
    for clip in CLIPS {
        let Fixture {
            lines: hm,
            stopped,
            pictures,
        } = fixture(stem(clip));
        let (ours, complete) = walk_clip(clip, true, pictures.as_deref());
        if let Ok(dir) = std::env::var("BITVUE_HEVC_TRACE_OUT") {
            let path = std::path::Path::new(&dir).join(format!("{}.ours", stem(clip)));
            std::fs::write(path, ours.join("\n") + "\n").unwrap();
        }
        let compared = if stopped {
            // the walk must stop too, in the picture the reference decoder stopped in
            let pictures = hm.iter().filter(|l| l.starts_with("S - 0 ")).count();
            if complete.get(pictures.saturating_sub(1)) != Some(&false) {
                failures.push(format!(
                    "{clip}: the reference decoder stopped in picture {}, the walk did not",
                    pictures.saturating_sub(1)
                ));
            }
            &ours[..hm.len().min(ours.len())]
        } else {
            &ours[..]
        };
        if let Some(d) = first_difference(compared, &hm) {
            failures.push(format!("{clip}: {d}"));
        } else if !stopped && !complete.iter().all(|&c| c) {
            failures.push(format!(
                "{clip}: a picture was not walked to its end: {complete:?}"
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// The (context variable, initType) pairs no clip with a fixture decodes a bin with, as
/// "<syntax element> <ctxInc> <initType>". Each needs a stream the encoders used here do not
/// write (see the reasons in the list).
const UNEXERCISED: &[&str] = &[
    // initType 1 of a B slice needs cabac_init_flag 1 (9.3.2.2): the reference encoder only
    // sets it adaptively and did not, and the other encoder never sets it
    "inter_pred_idc 0 1",
    "inter_pred_idc 1 1",
    "inter_pred_idc 2 1",
    "inter_pred_idc 3 1",
    "inter_pred_idc 4 1",
    // trafoDepth 4 of a chroma cbf: a 64x64 coding unit split down to 4x4 transform blocks
    // in 4:4:4, which neither encoder chose
    "cbf_chroma 4 0",
    "cbf_chroma 4 1",
    "cbf_chroma 4 2",
    // needs chroma_qp_offset_list_len_minus1 > 0: the reference encoder writes a one-entry
    // list, the other encoder none
    "cu_chroma_qp_offset_idx 0 0",
    "cu_chroma_qp_offset_idx 0 1",
    "cu_chroma_qp_offset_idx 0 2",
];

/// Every (context variable, initType) pair the walk of the clips decodes a bin with, and the
/// clip that decodes each first.
fn coverage() -> Vec<(&'static str, std::collections::BTreeSet<(usize, u8)>)> {
    CLIPS
        .iter()
        .map(|&clip| {
            let only = fixture(stem(clip)).pictures;
            let walk = || walk_clip(clip, false, only.as_deref());
            (clip, super::contexts::recording(walk).1)
        })
        .collect()
}

fn name((idx, init_type): (usize, u8)) -> String {
    let (element, inc) = super::contexts::element_of(idx);
    format!("{element} {inc} {init_type}")
}

/// The clips decode a bin with every context variable of every initType but the pinned ones, so
/// the HM comparison above covers each context's initialization and updates. With
/// `BITVUE_HEVC_COVER=1` it prints the clips a greedy set cover picks, with their fixture sizes.
#[test]
fn clips_decode_every_context_but_the_pinned_ones() {
    use super::contexts::{INIT_VALUE, NUM_CTX};
    let per_clip = coverage();
    let all: std::collections::BTreeSet<(usize, u8)> = (0..NUM_CTX)
        .flat_map(|i| (0..3u8).map(move |t| (i, t)))
        .filter(|&(i, t)| INIT_VALUE[i][usize::from(t)] != 0)
        .collect();
    let covered: std::collections::BTreeSet<(usize, u8)> = per_clip
        .iter()
        .flat_map(|(_, s)| s.iter().copied())
        .collect();
    if std::env::var_os("BITVUE_HEVC_COVER").is_some() {
        let mut left = covered.clone();
        let mut picked = Vec::new();
        while !left.is_empty() {
            let (clip, set) = per_clip
                .iter()
                .max_by_key(|(c, s)| (s.intersection(&left).count(), std::cmp::Reverse(*c)))
                .unwrap();
            let size = read(&format!("tests/fixtures/{}.hm", stem(clip))).len();
            picked.push(format!(
                "{clip} +{} ({size} bytes)",
                set.intersection(&left).count()
            ));
            left = &left - set;
        }
        println!("set cover:\n  {}", picked.join("\n  "));
        for (clip, set) in &per_clip {
            println!("{clip}: {}", set.len());
        }
    }
    let missing: Vec<String> = all.difference(&covered).map(|&p| name(p)).collect();
    let extra: Vec<String> = covered.difference(&all).map(|&p| name(p)).collect();
    assert!(
        extra.is_empty(),
        "bins of contexts with no initValue: {extra:?}"
    );
    let pinned: Vec<String> = UNEXERCISED.iter().map(|s| s.to_string()).collect();
    assert_eq!(missing, pinned, "update UNEXERCISED");
}
