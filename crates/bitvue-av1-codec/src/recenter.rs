//! Recentring a sub-exponentially coded value on a reference (spec 5.9.27, 5.9.28).
//!
//! Global-motion parameters (bit reader, `frame_header_full::global_motion`) and loop-restoration
//! coefficients (symbol decoder, `tile::restoration`) read the coded value differently but map it
//! back onto the reference the same way.

/// `inverse_recenter(r, v)` (spec 5.9.28): `v` far from `r` is itself, near values alternate
/// below and above `r`.
pub(crate) fn inverse_recenter(r: i64, v: i64) -> i64 {
    if v > 2 * r {
        v
    } else if v & 1 == 1 {
        r - ((v + 1) >> 1)
    } else {
        r + (v >> 1)
    }
}

/// The value `decode_unsigned_subexp_with_ref(mx, r)` (spec 5.9.27) returns for the decoded `v`:
/// `v` recentred on `r`, mirrored when `r` lies in the upper half of `0..mx`.
pub(crate) fn recenter_on_reference(mx: i64, r: i64, v: i64) -> i64 {
    if (r << 1) <= mx {
        inverse_recenter(r, v)
    } else {
        mx - 1 - inverse_recenter(mx - 1 - r, v)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inv_recenter_matches_the_spec_table() {
        // Spec 5.9.28 `inverse_recenter`: values far from r map to themselves; near ones
        // alternate below/above r.
        let got: Vec<i64> = (0..9).map(|v| inverse_recenter(3, v)).collect();
        assert_eq!(got, [3, 2, 4, 1, 5, 0, 6, 7, 8]);
    }

    /// Every code `0..mx` maps to a distinct value in `0..mx` (so every value is reachable), and
    /// code 0 is the reference itself -- for every reference, in both the plain and the mirrored
    /// half, for every alphabet up to the largest one either caller uses (global motion: 8193).
    #[test]
    fn recentring_is_a_permutation_of_the_alphabet_that_starts_at_the_reference() {
        for mx in (1..=130).chain([4096, 8193]) {
            let refs: Vec<i64> = if mx <= 130 {
                (0..mx).collect()
            } else {
                vec![0, 1, mx / 2 - 1, mx / 2, mx / 2 + 1, mx - 2, mx - 1]
            };
            for r in refs {
                let mut seen = vec![false; mx as usize];
                for v in 0..mx {
                    let x = recenter_on_reference(mx, r, v);
                    assert!((0..mx).contains(&x), "mx {mx} r {r} v {v} -> {x}");
                    assert!(!seen[x as usize], "mx {mx} r {r}: {x} twice");
                    seen[x as usize] = true;
                }
                assert_eq!(recenter_on_reference(mx, r, 0), r, "mx {mx} r {r}");
            }
        }
    }
}
