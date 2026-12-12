//! The syntax tree shows, under each SPS/PPS NAL unit, the parameter set that NAL unit carries
//! (#976): not an arbitrary entry of the stream's id maps, and nothing when it does not parse.

bitvue_test_alloc::install!();

mod common;

use bitvue_vvc::parse_vvc;
use bitvue_vvc::pps::Pps;
use bitvue_vvc::syntax::{build_syntax_tree, SyntaxNode};
use common::hl::write_pps;
use common::{annex_b, base_sps, write_sps, W};

fn sps_nal(id: u8, w: u32, h: u32) -> Vec<u8> {
    let mut s = base_sps();
    s.sps_seq_parameter_set_id = id;
    s.sps_pic_width_max_in_luma_samples = w;
    s.sps_pic_height_max_in_luma_samples = h;
    let mut wr = W::new();
    write_sps(&mut wr, &s);
    wr.bytes()
}

fn pps_nal(id: u8, sps_id: u8, init_qp_minus26: i8) -> Vec<u8> {
    let p = Pps {
        pps_pic_parameter_set_id: id,
        pps_seq_parameter_set_id: sps_id,
        pps_pic_width_in_luma_samples: 64,
        pps_pic_height_in_luma_samples: 64,
        pps_init_qp_minus26: init_qp_minus26,
        ..Pps::default()
    };
    let mut wr = W::new();
    write_pps(&mut wr, &p);
    wr.bytes()
}

fn field<'a>(n: &'a SyntaxNode, name: &str) -> &'a str {
    n.children
        .iter()
        .find(|c| c.name == name)
        .and_then(|c| c.value.as_deref())
        .unwrap_or_else(|| panic!("no {name} in {}", n.name))
}

/// The parameter set child of every NAL unit node (None when it has none).
fn parameter_sets(data: &[u8]) -> Vec<Option<SyntaxNode>> {
    let stream = parse_vvc(data).unwrap();
    let tree = build_syntax_tree(&stream);
    let nals = tree
        .children
        .iter()
        .find(|c| c.name == "NAL Units")
        .unwrap();
    nals.children
        .iter()
        .map(|n| {
            n.children
                .iter()
                .find(|c| c.name.ends_with("Parameter Set"))
                .cloned()
        })
        .collect()
}

#[test]
fn each_parameter_set_nal_shows_its_own_set() {
    let mut bad_sps = sps_nal(2, 64, 64);
    bad_sps.truncate(6);
    let mut bad_pps = pps_nal(9, 0, 0);
    bad_pps.truncate(3);
    let nals = vec![
        sps_nal(0, 64, 64),
        sps_nal(1, 128, 64),
        pps_nal(0, 0, -3),
        pps_nal(5, 1, 7),
        bad_sps,
        bad_pps,
        // The same ids again with other values: the maps keep only these.
        sps_nal(0, 192, 128),
        pps_nal(0, 0, 11),
    ];
    let sets = parameter_sets(&annex_b(&nals));
    assert_eq!(sets.len(), nals.len());
    let set = |i: usize| sets[i].as_ref().unwrap();
    assert_eq!(set(0).name, "Sequence Parameter Set");
    assert_eq!(
        (
            field(set(0), "sps_seq_parameter_set_id"),
            field(set(0), "resolution")
        ),
        ("0", "64x64")
    );
    assert_eq!(
        (
            field(set(1), "sps_seq_parameter_set_id"),
            field(set(1), "resolution")
        ),
        ("1", "128x64")
    );
    assert_eq!(set(2).name, "Picture Parameter Set");
    assert_eq!(
        (
            field(set(2), "pps_pic_parameter_set_id"),
            field(set(2), "pps_seq_parameter_set_id"),
            field(set(2), "init_qp")
        ),
        ("0", "0", "23")
    );
    assert_eq!(
        (
            field(set(3), "pps_pic_parameter_set_id"),
            field(set(3), "pps_seq_parameter_set_id"),
            field(set(3), "init_qp")
        ),
        ("5", "1", "33")
    );
    // Not parsable: no parameter set node at all (not another set's values).
    assert!(sets[4].is_none());
    assert!(sets[5].is_none());
    assert_eq!(field(set(6), "resolution"), "192x128");
    assert_eq!(field(set(7), "init_qp"), "37");
}
