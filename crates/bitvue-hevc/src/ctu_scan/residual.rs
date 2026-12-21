//! residual_coding( x0, y0, log2TrafoSize, cIdx ) (H.265 7.3.8.11) with the context
//! derivations of 9.3.4.2.4 - 9.3.4.2.7 and the binarization of coeff_abs_level_remaining
//! (9.3.3.11).

use std::sync::OnceLock;

use super::contexts as c;
use super::walk::{CuCtx, Walker};
use super::ScanError;

type R<T> = Result<T, ScanError>;

/// ctxIdxMap of 9.3.4.2.5 (4x4 blocks).
const CTX_IDX_MAP: [usize; 16] = [0, 1, 4, 5, 2, 3, 4, 5, 6, 6, 8, 8, 7, 7, 8, 8];

/// The (x, y) of each scan position of the diagonal, horizontal and vertical scans of a block.
type Scans = [Vec<(u8, u8)>; 3];

/// ScanOrder[log2BlockSize][scanIdx] (6.5.3 - 6.5.5) for block sizes 1, 2, 4 and 8: (x, y) of
/// each scan position.
fn scan_order(log2: u32, scan_idx: usize) -> &'static [(u8, u8)] {
    static SCANS: OnceLock<Vec<Scans>> = OnceLock::new();
    let scans = SCANS.get_or_init(|| {
        (0..4u32)
            .map(|l| {
                let n = 1i32 << l;
                // up-right diagonal (6.5.3)
                let mut diag = Vec::new();
                let (mut x, mut y) = (0i32, 0i32);
                while diag.len() < (n * n) as usize {
                    while y >= 0 {
                        if x < n && y < n {
                            diag.push((x as u8, y as u8));
                        }
                        y -= 1;
                        x += 1;
                    }
                    y = x;
                    x = 0;
                }
                let hor = (0..n * n).map(|i| ((i % n) as u8, (i / n) as u8)).collect();
                let ver = (0..n * n).map(|i| ((i / n) as u8, (i % n) as u8)).collect();
                [diag, hor, ver]
            })
            .collect()
    });
    &scans[log2 as usize][scan_idx]
}

impl Walker<'_> {
    /// residual_coding() (7.3.8.11) of the block at luma position (x0, y0) of colour component
    /// `c_idx`.
    pub(super) fn residual_coding(
        &mut self,
        cu: &CuCtx,
        x0: u32,
        y0: u32,
        log2: u32,
        c_idx: u32,
    ) -> R<()> {
        let chroma_block = c_idx > 0;
        let ch = usize::from(chroma_block);
        let (ts_enabled, log2_max_ts, sign_hiding) = {
            let p = self.p();
            (p.ts_enabled, p.log2_max_ts, p.sign_hiding)
        };
        let mut ts = false;
        if ts_enabled && !cu.bypass && log2 <= log2_max_ts {
            ts = self.d(c::TRANSFORM_SKIP + ch)?;
            self.tok(|| format!("tk{c_idx}={}", u8::from(ts)));
        }
        let mut explicit_rdpcm = false;
        if !cu.intra && self.seq.explicit_rdpcm && (ts || cu.bypass) {
            explicit_rdpcm = self.d(c::EXPLICIT_RDPCM + ch)?;
            let mode = if explicit_rdpcm {
                1 + u8::from(self.d(c::EXPLICIT_RDPCM_DIR + ch)?)
            } else {
                0
            };
            self.tok(|| format!("rd{c_idx}={mode}"));
        }
        let cell = self.cell(x0, y0);
        let pred_mode_intra = if c_idx == 0 {
            self.ipm[cell]
        } else {
            self.cpm[cell]
        };
        let chroma = self.seq.chroma;
        let scan_idx = if cu.intra && (log2 == 2 || (log2 == 3 && (c_idx == 0 || chroma == 3))) {
            match pred_mode_intra {
                6..=14 => 2,
                22..=30 => 1,
                _ => 0,
            }
        } else {
            0
        };

        // last_sig_coeff_x/y_prefix and _suffix (9.3.4.2.3)
        let (offset, shift) = if chroma_block {
            (15, log2 - 2)
        } else {
            (3 * (log2 - 2) + ((log2 - 1) >> 2), (log2 + 1) >> 2)
        };
        let c_max = (log2 << 1) - 1;
        let mut prefix = [0u32; 2];
        for (k, base) in [c::LAST_X_PREFIX, c::LAST_Y_PREFIX].into_iter().enumerate() {
            while prefix[k] < c_max && self.d(base + (offset + (prefix[k] >> shift)) as usize)? {
                prefix[k] += 1;
            }
        }
        let mut last = [0u32; 2];
        for k in 0..2 {
            last[k] = if prefix[k] > 3 {
                let len = (prefix[k] >> 1) - 1;
                (1 << len) * (2 + (prefix[k] & 1)) + self.e().bypass_bits(len)?
            } else {
                prefix[k]
            };
        }
        if scan_idx == 2 {
            last.swap(0, 1);
        }
        let (last_x, last_y) = (last[0], last[1]);
        let size = 1u32 << log2;
        if last_x >= size || last_y >= size {
            return Err(ScanError::Desync(format!(
                "last significant position ({last_x}, {last_y}) outside a {size}x{size} block"
            )));
        }

        let sb_log2 = log2 - 2;
        let sb_w = 1usize << sb_log2;
        let sb_scan = scan_order(sb_log2, scan_idx);
        let pos_scan = scan_order(2, scan_idx);
        // the last position is inside the block (checked above), so both scans hold it
        let find = |scan: &[(u8, u8)], x: u32, y: u32| {
            scan.iter()
                .position(|&(a, b)| u32::from(a) == x && u32::from(b) == y)
                .ok_or_else(|| ScanError::Desync(format!("({x}, {y}) not in the scan")))
        };
        let last_sb = find(sb_scan, last_x >> 2, last_y >> 2)?;
        let last_pos = find(pos_scan, last_x & 3, last_y & 3)?;

        let ts_or_bypass = ts || cu.bypass;
        let ts_ctx = self.seq.ts_context && ts_or_bypass;
        let implicit = cu.intra
            && self.seq.implicit_rdpcm
            && ts_or_bypass
            && (pred_mode_intra == 10 || pred_mode_intra == 26);
        let hide_allowed = sign_hiding && !cu.bypass && !(implicit && ts) && !explicit_rdpcm;
        let sb_type = if chroma_block { 0 } else { 2 } + usize::from(ts_or_bypass);
        let bit_depth = if chroma_block {
            self.seq.bit_depth_c
        } else {
            self.seq.bit_depth_y
        };
        let max_log2_range = if self.seq.extended_precision {
            15.max(bit_depth + 6)
        } else {
            15
        };

        let mut csbf = [false; 64];
        let mut c1 = 1u32; // greater1Ctx carried between sub-blocks (lastGreater1Ctx)
        let mut levels: Vec<(u32, i64)> = Vec::new();
        for i in (0..=last_sb).rev() {
            let (xs, ys) = (usize::from(sb_scan[i].0), usize::from(sb_scan[i].1));
            let right = xs + 1 < sb_w && csbf[ys * sb_w + xs + 1];
            let below = ys + 1 < sb_w && csbf[(ys + 1) * sb_w + xs];
            let mut infer_dc = false;
            let coded = if i < last_sb && i > 0 {
                let inc = usize::from(right || below) + 2 * ch;
                infer_dc = true;
                self.d(c::CODED_SUB_BLOCK + inc)?
            } else {
                true
            };
            csbf[ys * sb_w + xs] = coded;
            let prev_csbf = usize::from(right) | (usize::from(below) << 1);

            let mut sig = [false; 16];
            let start: i32 = if i == last_sb {
                sig[last_pos] = true;
                last_pos as i32 - 1
            } else {
                15
            };
            let mut n = start;
            while n >= 0 {
                let nu = n as usize;
                let (xp, yp) = (u32::from(pos_scan[nu].0), u32::from(pos_scan[nu].1));
                let (xc, yc) = (((xs as u32) << 2) + xp, ((ys as u32) << 2) + yp);
                if coded && (nu > 0 || !infer_dc) {
                    let sig_ctx = if ts_ctx {
                        if chroma_block {
                            16
                        } else {
                            42
                        }
                    } else if log2 == 2 {
                        CTX_IDX_MAP[((yc << 2) + xc) as usize]
                    } else if xc + yc == 0 {
                        0
                    } else {
                        let s = match prev_csbf {
                            0 => match xp + yp {
                                0 => 2,
                                1 | 2 => 1,
                                _ => 0,
                            },
                            1 => match yp {
                                0 => 2,
                                1 => 1,
                                _ => 0,
                            },
                            2 => match xp {
                                0 => 2,
                                1 => 1,
                                _ => 0,
                            },
                            _ => 2,
                        };
                        if chroma_block {
                            s + if log2 == 3 { 9 } else { 12 }
                        } else {
                            let first = if xs + ys > 0 { 3 } else { 0 };
                            s + first
                                + match (log2, scan_idx) {
                                    (3, 0) => 9,
                                    (3, _) => 15,
                                    _ => 21,
                                }
                        }
                    };
                    let inc = if chroma_block { 27 + sig_ctx } else { sig_ctx };
                    sig[nu] = self.d(c::SIG_COEFF + inc)?;
                    if sig[nu] {
                        infer_dc = false;
                    }
                } else {
                    sig[nu] = nu == 0 && infer_dc && coded;
                }
                n -= 1;
            }

            // the significant positions in decoding order (scan position descending)
            let ns: Vec<usize> = (0..16).rev().filter(|&k| sig[k]).collect();
            if ns.is_empty() {
                continue;
            }
            let ctx_set = if i == 0 || chroma_block { 0 } else { 2 } + usize::from(c1 == 0);
            c1 = 1;
            // a significant coefficient is at least 1 (sig_coeff_flag 1, 7.4.9.11)
            let mut abs = vec![1i64; ns.len()]; // fill-lint: allow (7.4.9.11)
            let mut first_gt1: Option<usize> = None;
            let mut escape = ns.len() > 8;
            for (k, a) in abs.iter_mut().enumerate().take(8) {
                let inc = 4 * ctx_set + c1 as usize + 16 * ch;
                let g = self.d(c::GREATER1 + inc)?;
                if g {
                    c1 = 0;
                    if first_gt1.is_none() {
                        first_gt1 = Some(k);
                    } else {
                        escape = true;
                    }
                } else if c1 > 0 && c1 < 3 {
                    c1 += 1;
                }
                *a = 1 + i64::from(g);
            }
            if let Some(k) = first_gt1 {
                let g2 = self.d(c::GREATER2 + ctx_set + 4 * ch)?;
                abs[k] = 2 + i64::from(g2);
                escape |= g2;
            }
            let hidden = hide_allowed && ns[0] - ns[ns.len() - 1] > 3;
            if self.seq.bypass_alignment && escape {
                self.e().align();
            }
            let n_signs = if hidden { ns.len() - 1 } else { ns.len() };
            let mut signs = Vec::with_capacity(n_signs);
            for _ in 0..n_signs {
                signs.push(self.bypass()?);
            }
            if escape {
                let mut rice = if self.seq.persistent_rice {
                    self.stat[sb_type] / 4
                } else {
                    0
                };
                let mut update = self.seq.persistent_rice;
                let mut first_coeff2 = 1i64;
                for (k, a) in abs.iter_mut().enumerate() {
                    let base = if k < 8 { 2 + first_coeff2 } else { 1 };
                    if *a == base {
                        let rem = self.coeff_abs_level_remaining(rice, max_log2_range)?;
                        *a = i64::from(rem) + base;
                        if *a > (3i64 << rice) {
                            rice = if self.seq.persistent_rice {
                                rice + 1
                            } else {
                                (rice + 1).min(4)
                            };
                        }
                        if update {
                            let init = self.stat[sb_type] / 4;
                            if u64::from(rem) >= (3u64 << init) {
                                self.stat[sb_type] += 1;
                            } else if 2 * u64::from(rem) < (1u64 << init) && self.stat[sb_type] > 0
                            {
                                self.stat[sb_type] -= 1;
                            }
                            update = false;
                        }
                    }
                    if *a >= 2 {
                        first_coeff2 = 0;
                    }
                }
            }
            let mut sum = 0i64;
            for (k, &nn) in ns.iter().enumerate() {
                sum += abs[k];
                let negative = if k == ns.len() - 1 && hidden {
                    sum % 2 == 1
                } else {
                    signs[k]
                };
                let (xp, yp) = (u32::from(pos_scan[nn].0), u32::from(pos_scan[nn].1));
                let (xc, yc) = (((xs as u32) << 2) + xp, ((ys as u32) << 2) + yp);
                levels.push(((yc << log2) + xc, if negative { -abs[k] } else { abs[k] }));
            }
        }
        if self.trace.is_some() {
            levels.sort_unstable();
            let list: Vec<String> = levels.iter().map(|(p, v)| format!("{p}:{v}")).collect();
            self.tok(|| format!("r{c_idx}={}", list.join(",")));
        }
        Ok(())
    }

    /// coeff_abs_level_remaining (9.3.3.11), as the reference decoder reads it: a unary prefix
    /// of bypass bins (limited with extended_precision_processing_flag) and a suffix of
    /// cRiceParam or Exp-Golomb bits.
    fn coeff_abs_level_remaining(&mut self, rice: u32, max_log2_range: u32) -> R<u32> {
        const REDUCTION: u32 = 3;
        let limited = self.seq.extended_precision;
        let longest = 32 - max_log2_range;
        let mut prefix = 0u32;
        let mut bin;
        loop {
            prefix += 1;
            bin = self.bypass()?;
            if !bin || (limited && prefix >= longest) {
                break;
            }
            if prefix > 32 {
                return Err(ScanError::Desync(
                    "coeff_abs_level_remaining prefix too long".to_string(),
                ));
            }
        }
        if !bin {
            prefix -= 1;
        }
        let value: u64 = if prefix < REDUCTION {
            (u64::from(prefix) << rice) + u64::from(self.e().bypass_bits(rice)?)
        } else if limited {
            let max_prefix = 32 - (REDUCTION + max_log2_range);
            let prefix_len = prefix - REDUCTION;
            let suffix_len = if prefix_len == max_prefix {
                max_log2_range - rice
            } else {
                prefix_len
            };
            let bits = suffix_len + rice;
            if bits > 32 {
                return Err(ScanError::Desync(
                    "coeff_abs_level_remaining too long".to_string(),
                ));
            }
            u64::from(self.e().bypass_bits(bits)?)
                + ((((1u64 << prefix_len) - 1) + u64::from(REDUCTION)) << rice)
        } else {
            let bits = prefix - REDUCTION + rice;
            if bits > 32 {
                return Err(ScanError::Desync(
                    "coeff_abs_level_remaining too long".to_string(),
                ));
            }
            (((1u64 << (prefix - REDUCTION)) + u64::from(REDUCTION) - 1) << rice)
                + u64::from(self.e().bypass_bits(bits)?)
        };
        u32::try_from(value)
            .ok()
            .filter(|&v| v < 1 << 31)
            .ok_or_else(|| ScanError::Desync(format!("coeff_abs_level_remaining {value}")))
    }
}
