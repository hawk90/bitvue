//! `transform_skip_flag`, `residual_coding()` and `residual_ts_coding()` (H.266 7.3.11.11,
//! 9.3.4.2.4-9.3.4.2.10, 9.3.3.11) of one transform block: the last position, the subblock
//! flags, the context coded pass with dependent quantization's state machine (7.4.12.11), the
//! Rice coded remainders (with the range extension's Rice derivation and persistent Rice
//! adaptation), sign data hiding, and the transform skip residual coding's four passes.

use super::{CuInfo, Parser, Stop, R};
use crate::cabac_tables as ct;
use crate::slice::SliceType;
use std::fmt::Write as _;

/// `log2SbW`, `log2SbH` by `log2TbWidth`, `log2TbHeight` (7.3.11.11).
const LOG2_SB_SIZE: [[(u32, u32); 8]; 8] = [
    [
        (0, 0),
        (0, 1),
        (0, 2),
        (0, 3),
        (0, 4),
        (0, 4),
        (0, 4),
        (0, 4),
    ],
    [
        (1, 0),
        (1, 1),
        (1, 1),
        (1, 3),
        (1, 3),
        (1, 3),
        (1, 3),
        (1, 3),
    ],
    [
        (2, 0),
        (1, 1),
        (2, 2),
        (2, 2),
        (2, 2),
        (2, 2),
        (2, 2),
        (2, 2),
    ],
    [
        (3, 0),
        (3, 1),
        (2, 2),
        (2, 2),
        (2, 2),
        (2, 2),
        (2, 2),
        (2, 2),
    ],
    [
        (4, 0),
        (3, 1),
        (2, 2),
        (2, 2),
        (2, 2),
        (2, 2),
        (2, 2),
        (2, 2),
    ],
    [
        (4, 0),
        (3, 1),
        (2, 2),
        (2, 2),
        (2, 2),
        (2, 2),
        (2, 2),
        (2, 2),
    ],
    [
        (4, 0),
        (3, 1),
        (2, 2),
        (2, 2),
        (2, 2),
        (2, 2),
        (2, 2),
        (2, 2),
    ],
    [
        (4, 0),
        (3, 1),
        (2, 2),
        (2, 2),
        (2, 2),
        (2, 2),
        (2, 2),
        (2, 2),
    ],
];

/// The last significant coefficient prefix's group of a position (Table 9.3.4.2.4 binarization).
const GROUP_IDX: [u32; 32] = [
    0, 1, 2, 3, 4, 4, 5, 5, 6, 6, 6, 6, 7, 7, 7, 7, 8, 8, 8, 8, 8, 8, 8, 8, 9, 9, 9, 9, 9, 9, 9, 9,
];
/// The smallest position of a last significant coefficient prefix (9.3.3.? suffix).
const MIN_IN_GROUP: [u32; 10] = [0, 1, 2, 3, 4, 6, 8, 12, 16, 24];
/// `ctxOffset` of the luma last position prefix by `log2TbSize` (9.3.4.2.4).
const LAST_PREFIX_CTX: [usize; 8] = [0, 0, 0, 3, 6, 10, 15, 21];
/// `cRiceParam` by `locSumAbs` (Table 128).
const RICE_BY_SUM: [u32; 32] = [
    0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 1, 1, 1, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 3, 3, 3, 3,
];

/// A residual block: colour component and size in that component's samples.
#[derive(Debug, Clone, Copy)]
pub(super) struct Block {
    pub c: usize,
    pub w: u32,
    pub h: u32,
}

/// What the residual blocks of a CU leave for `lfnst_idx` and `mts_idx` (VTM's CUCtx): a
/// non-transform-skip block of 4x4 or larger whose last position lies past the LFNST region
/// (per channel type), one whose last position is not the DC one, a luma block with a coded
/// subblock outside the top-left 16x16, a luma block whose last position is not the DC one.
#[derive(Debug, Default)]
pub(super) struct ResidualStats {
    pub violates_lfnst: [bool; 2],
    pub lfnst_last_scan_pos: bool,
    pub violates_mts: bool,
    pub mts_last_scan_pos: bool,
}

/// `LfnstZeroOutSigCoeffFlag` = 0 (7.3.11.11): the last significant scan position `last_pos`
/// of a `w` x `h` block (4x4 or larger, 4x4 subblocks) lies past the coefficients LFNST
/// keeps: the first 8 of a 4x4 or 8x8 block, the first 16 (the first subblock) otherwise.
pub(super) fn past_lfnst_region(w: u32, h: u32, last_pos: usize) -> bool {
    let max = if (w == 4 && h == 4) || (w == 8 && h == 8) {
        7
    } else {
        15
    };
    last_pos > max
}

/// `LfnstDcOnly` / `MtsDcOnly` stay 1 (7.3.11.11): the last significant position is the DC.
pub(super) fn dc_only(last_pos: usize) -> bool {
    last_pos == 0
}

/// `MtsZeroOutSigCoeffFlag` = 0 (7.3.11.11): a coded luma subblock at (`sx`, `sy`) (in 4x4
/// subblocks) outside the top-left 16x16 samples.
pub(super) fn outside_mts_region(sx: u32, sy: u32) -> bool {
    sx > 3 || sy > 3
}

/// The up-right diagonal scan (6.5.3) of a `w` x `h` array.
fn diag_scan(w: u32, h: u32) -> Vec<(u32, u32)> {
    let mut out = Vec::with_capacity((w * h) as usize);
    let (mut x, mut y) = (0i64, 0i64);
    while out.len() < (w * h) as usize {
        while y >= 0 {
            if x < i64::from(w) && y < i64::from(h) {
                out.push((x as u32, y as u32));
            }
            y -= 1;
            x += 1;
        }
        y = x;
        x = 0;
    }
    out
}

/// The scan of a block's coefficients: subblocks in diagonal order, each in diagonal order,
/// over the `zw` x `zh` region that can hold nonzero coefficients.
struct Scan {
    log2_sb: (u32, u32),
    /// Subblocks across and down.
    grid: (u32, u32),
    sb: Vec<(u32, u32)>,
    pos: Vec<(u32, u32)>,
}

impl Scan {
    fn new(w: u32, h: u32, zw: u32, zh: u32) -> Self {
        let (lw, lh) = (w.trailing_zeros().min(7), h.trailing_zeros().min(7));
        let log2_sb = LOG2_SB_SIZE[lw as usize][lh as usize];
        let grid = ((zw >> log2_sb.0).max(1), (zh >> log2_sb.1).max(1));
        Scan {
            log2_sb,
            grid,
            sb: diag_scan(grid.0, grid.1),
            pos: diag_scan(1 << log2_sb.0, 1 << log2_sb.1),
        }
    }

    fn sb_size_log2(&self) -> u32 {
        self.log2_sb.0 + self.log2_sb.1
    }

    /// The position of scan index `i`.
    fn xy(&self, i: usize) -> (u32, u32) {
        let s = self.sb_size_log2();
        let (sx, sy) = self.sb[i >> s];
        let (px, py) = self.pos[i & ((1 << s) - 1)];
        ((sx << self.log2_sb.0) + px, (sy << self.log2_sb.1) + py)
    }
}

/// The coefficient array of a block during its parse.
struct Coeffs {
    w: u32,
    h: u32,
    v: Vec<i64>,
}

impl Coeffs {
    fn new(w: u32, h: u32) -> Self {
        Coeffs {
            w,
            h,
            v: vec![0; (w * h) as usize], // fill-lint: allow (7.4.12.11: an absent TransCoeffLevel is 0)
        }
    }

    fn at(&self, x: u32, y: u32) -> i64 {
        self.v[(y * self.w + x) as usize]
    }

    fn set(&mut self, x: u32, y: u32, v: i64) {
        self.v[(y * self.w + x) as usize] = v;
    }

    /// `locSumAbs` of 9.3.3.11 before its clipping: the absolute values of the right, second
    /// right, lower right, lower and second lower neighbours, `hist` for each outside the
    /// block.
    fn template_sum(&self, x: u32, y: u32, hist: i64) -> i64 {
        let (w, h) = (self.w, self.h);
        let a = |dx: u32, dy: u32| self.at(x + dx, y + dy).abs();
        let mut sum = 0;
        if x + 1 < w {
            sum += a(1, 0);
            sum += if x + 2 < w { a(2, 0) } else { hist };
            sum += if y + 1 < h { a(1, 1) } else { hist };
        } else {
            sum += 2 * hist;
        }
        if y + 1 < h {
            sum += a(0, 1);
            sum += if y + 2 < h { a(0, 2) } else { hist };
        } else {
            sum += hist;
        }
        sum
    }
}

impl Parser<'_> {
    /// `transform_skip_flag` and the residual coding of block `b` of `cu`; returns whether
    /// it is transform-skipped (or BDPCM).
    pub(super) fn residual_block(
        &mut self,
        cu: &CuInfo,
        res: &mut super::transform::CuResidual,
        b: Block,
    ) -> R<bool> {
        let sps = self.sps();
        let bdpcm = cu.bdpcm[usize::from(b.c > 0)];
        let max_ts = self.d.max_ts;
        let ts_allowed = sps.sps_transform_skip_enabled_flag
            && (cu.isp == 0 || b.c > 0)
            && bdpcm == 0
            && b.w <= max_ts
            && b.h <= max_ts
            && cu.sbt.is_none();
        let ts = if ts_allowed {
            let t = self.bin(ct::TRANSFORM_SKIP_FLAG + usize::from(b.c > 0))?;
            self.tr(&format!("ts{}", b.c), u8::from(t));
            t
        } else {
            bdpcm != 0
        };
        res.any_ts |= ts;
        let coeffs = if ts && !self.sh().sh_ts_residual_coding_disabled_flag {
            self.residual_ts_coding(b, bdpcm)?
        } else {
            self.residual_coding(cu, &mut res.stats, b, ts)?
        };
        if let Some(t) = self.trace.as_mut() {
            let _ = write!(t, " r{}=", b.c);
            let mut first = true;
            for (i, v) in coeffs.v.iter().enumerate().filter(|(_, v)| **v != 0) {
                let _ = write!(t, "{}{i}:{v}", if first { "" } else { "," });
                first = false;
            }
        }
        Ok(ts)
    }

    /// `MaxLog2TrDynamicRange`, also the escape length limit of `abs_remainder`.
    fn max_log2_tr_range(&self) -> u32 {
        let sps = self.sps();
        if sps.sps_extended_precision_flag {
            (u32::from(sps.bit_depth()) + 6).max(15)
        } else {
            15
        }
    }

    /// `abs_remainder` / `dec_abs_level` (9.3.3.11): a Rice prefix of at most
    /// 32 - `MaxLog2TrDynamicRange` bins, unary up to 5, then an Exp-Golomb style escape.
    fn abs_remainder(&mut self, rice: u32) -> R<i64> {
        let max_log2 = self.max_log2_tr_range();
        let max_prefix = 32 - max_log2;
        let mut prefix = 0;
        loop {
            prefix += 1;
            let b = self.bypass()?;
            if !b {
                prefix -= 1;
                break;
            }
            if prefix >= max_prefix {
                break;
            }
        }
        let rice = rice.min(31);
        let (offset, len) = if prefix < 5 {
            (i64::from(prefix) << rice, rice)
        } else {
            let off = ((1i64 << (prefix - 5)) + 4) << rice;
            let extra = if prefix == max_prefix {
                max_log2.saturating_sub(rice)
            } else {
                prefix - 5
            };
            (off, rice + extra)
        };
        let mut suffix = 0i64;
        for _ in 0..len {
            suffix = (suffix << 1) | i64::from(self.bypass()?);
        }
        Ok(offset + suffix)
    }

    /// `cRiceParam` (9.3.3.11) at (`x`, `y`) with base level `base` (0 for `dec_abs_level`),
    /// with or without the range extension's derivation.
    fn rice_param(&self, co: &Coeffs, x: u32, y: u32, base: i64, hist: i64) -> u32 {
        let sum = co.template_sum(x, y, hist);
        if self.sps().sps_rrc_rice_extension_flag {
            let shift = match sum {
                s if s < 32 => 0,
                s if s < 128 => 2,
                s if s < 512 => 4,
                s if s < 2048 => 6,
                _ => 8,
            };
            let s = sum >> shift;
            let idx = if base == 0 {
                s.min(31)
            } else {
                (s - base).clamp(0, 31)
            };
            RICE_BY_SUM[idx as usize] + shift
        } else {
            RICE_BY_SUM[(sum - 5 * base).clamp(0, 31) as usize]
        }
    }

    /// `residual_coding()` (7.3.11.11) of a block that is not transform-skipped (or is, with
    /// `sh_ts_residual_coding_disabled_flag`).
    fn residual_coding(
        &mut self,
        cu: &CuInfo,
        stats: &mut ResidualStats,
        b: Block,
        ts: bool,
    ) -> R<Coeffs> {
        let sps = self.sps();
        let sh = self.sh();
        let luma = b.c == 0;
        let (w, h) = (b.w, b.h);
        let (lw, lh) = (w.trailing_zeros(), h.trailing_zeros());
        let (mut zw, mut zh) = (w.min(32), h.min(32));
        if sps.sps_mts_enabled_flag && cu.sbt.is_some() && luma && w <= 32 && h <= 32 {
            if w == 32 {
                zw = 16;
            }
            if h == 32 {
                zh = 16;
            }
        }
        // last_sig_coeff_x/y_prefix and _suffix.
        let (base_x, base_y, shift_x, shift_y) = if luma {
            (
                ct::LAST_SIG_COEFF_X_PREFIX + LAST_PREFIX_CTX[lw.min(7) as usize],
                ct::LAST_SIG_COEFF_Y_PREFIX + LAST_PREFIX_CTX[lh.min(7) as usize],
                (lw + 1) >> 2,
                (lh + 1) >> 2,
            )
        } else {
            (
                ct::LAST_SIG_COEFF_X_PREFIX + 20,
                ct::LAST_SIG_COEFF_Y_PREFIX + 20,
                (w >> 3).min(2),
                (h >> 3).min(2),
            )
        };
        let mut prefix = [0u32; 2];
        for (k, (base, shift, z)) in [(base_x, shift_x, zw), (base_y, shift_y, zh)]
            .into_iter()
            .enumerate()
        {
            let max = GROUP_IDX[(z - 1) as usize];
            while prefix[k] < max && self.bin(base + (prefix[k] >> shift) as usize)? {
                prefix[k] += 1;
            }
        }
        let mut last = [0u32; 2];
        for k in 0..2 {
            let p = prefix[k];
            last[k] = if p > 3 {
                MIN_IN_GROUP[p as usize] + self.bypass_bits((p - 2) >> 1)?
            } else {
                p
            };
        }
        if sh.sh_reverse_last_sig_coeff_flag {
            last = [zw - 1 - last[0].min(zw - 1), zh - 1 - last[1].min(zh - 1)];
        }
        let scan = Scan::new(w, h, zw, zh);
        let n_pos = scan.sb.len() << scan.sb_size_log2();
        let last_pos = (0..n_pos)
            .find(|&i| scan.xy(i) == (last[0], last[1]))
            .ok_or(Stop::Invalid(
                "last significant coefficient outside the block",
            ))?;
        if !ts && w >= 4 && h >= 4 {
            stats.violates_lfnst[usize::from(!luma)] |= past_lfnst_region(w, h, last_pos);
            stats.lfnst_last_scan_pos |= !dc_only(last_pos);
        }
        if luma && !ts {
            stats.mts_last_scan_pos |= !dc_only(last_pos);
        }
        let trans: u32 = if sh.sh_dep_quant_used_flag { 32040 } else { 0 };
        let mut state = 0u32;
        let mut rem_bins = ((zw * zh * 28) >> 4) as i64;
        let rrc_ext = sps.sps_rrc_rice_extension_flag;
        let base_level: i64 = if rrc_ext {
            let intra = sh.sh_slice_type == SliceType::I;
            match (sps.bit_depth() > 12, intra) {
                (true, true) => 5,
                (true, false) => 10,
                (false, true) => 10,
                (false, false) => 15,
            }
        } else {
            4
        };
        let persistent = sps.sps_persistent_rice_adaptation_enabled_flag;
        let hist = if persistent {
            1i64 << self.stat_coeff[b.c].min(31)
        } else {
            0
        };
        let mut update_hist = persistent;
        let sdh = sh.sh_sign_data_hiding_used_flag;
        let mut co = Coeffs::new(w, h);
        let s_log2 = scan.sb_size_log2();
        let mut sb_coded = vec![false; (scan.grid.0 * scan.grid.1) as usize];
        let last_sb = last_pos >> s_log2;
        let ch = usize::from(!luma);
        // The template of the last sig_coeff_flag context derived (VTM keeps it across
        // subblocks): none before the first.
        let mut tmpl: Option<(u32, i64)> = None;
        for i in (0..=last_sb).rev() {
            let (sx, sy) = scan.sb[i];
            let min_sub = i << s_log2;
            let max_sub = min_sub + (1 << s_log2) - 1;
            let is_last = i == last_sb;
            let first = if is_last { last_pos } else { max_sub };
            let coded = if is_last || i == 0 {
                true
            } else {
                let g = |dx: u32, dy: u32| {
                    let (x, y) = (sx + dx, sy + dy);
                    x < scan.grid.0 && y < scan.grid.1 && sb_coded[(y * scan.grid.0 + x) as usize]
                };
                let inc = 2 * ch + usize::from(g(1, 0) || g(0, 1));
                self.bin(ct::SB_CODED_FLAG + inc)?
            };
            sb_coded[(sy * scan.grid.0 + sx) as usize] = coded;
            if luma && coded && outside_mts_region(sx, sy) {
                stats.violates_mts = true;
            }
            if !coded {
                continue;
            }
            let infer = if first != last_pos {
                (i != 0).then_some(min_sub)
            } else {
                Some(first)
            };
            // Pass 1: sig_coeff_flag, abs_level_gtx_flag[0], par_level_flag,
            // abs_level_gtx_flag[1].
            let mut sig_pos: Vec<usize> = Vec::with_capacity(16);
            let mut first_nz = first as i64;
            let mut last_nz = -1i64;
            let mut next = first as i64;
            while next >= min_sub as i64 && rem_bins >= 4 {
                let p = next as usize;
                let (x, y) = scan.xy(p);
                let mut sig = sig_pos.is_empty() && infer == Some(p);
                if !sig {
                    let inc = self.sig_ctx(&co, x, y, luma, state, &mut tmpl);
                    sig = self.bin(ct::SIG_COEFF_FLAG + inc)?;
                    rem_bins -= 1;
                } else if p != last_pos {
                    self.sig_ctx(&co, x, y, luma, state, &mut tmpl);
                }
                if sig {
                    let off = match tmpl {
                        None => 0,
                        Some((diag, sum1)) => {
                            sum1.min(4) as usize
                                + 1
                                + if diag == 0 {
                                    if luma {
                                        15
                                    } else {
                                        5
                                    }
                                } else if luma {
                                    if diag < 3 {
                                        10
                                    } else if diag < 10 {
                                        5
                                    } else {
                                        0
                                    }
                                } else {
                                    0
                                }
                        }
                    };
                    sig_pos.push(p);
                    first_nz = p as i64;
                    last_nz = last_nz.max(p as i64);
                    let gt1 = self.bin(ct::ABS_LEVEL_GTX_FLAG + if luma { 0 } else { 21 } + off)?;
                    rem_bins -= 1;
                    let (mut par, mut gt3) = (false, false);
                    if gt1 {
                        par = self.bin(ct::PAR_LEVEL_FLAG + if luma { 0 } else { 21 } + off)?;
                        gt3 =
                            self.bin(ct::ABS_LEVEL_GTX_FLAG + if luma { 32 } else { 53 } + off)?;
                        rem_bins -= 2;
                    }
                    let v = 1 + i64::from(par) + i64::from(gt1) + 2 * i64::from(gt3);
                    co.set(x, y, v);
                }
                let parity = (co.at(x, y) & 1) as u32;
                state = (trans >> ((state << 2) + (parity << 1))) & 3;
                next -= 1;
            }
            let first_mode2 = next;
            // Pass 2: abs_remainder of the coefficients that reached abs_level_gtx_flag[1].
            let mut p = first as i64;
            while p > first_mode2 {
                let (x, y) = scan.xy(p as usize);
                if co.at(x, y) >= 4 {
                    let rice = self.rice_param(&co, x, y, base_level, hist);
                    let rem = self.abs_remainder(rice)?;
                    co.set(x, y, co.at(x, y) + (rem << 1));
                    if update_hist && rem > 0 {
                        let s = &mut self.stat_coeff[b.c];
                        *s = (*s + floor_log2(rem) + 2) >> 1;
                        update_hist = false;
                    }
                }
                p -= 1;
            }
            // Pass 3: dec_abs_level of the coefficients the context coded pass did not reach.
            let mut p = first_mode2;
            while p >= min_sub as i64 {
                let (x, y) = scan.xy(p as usize);
                let rice = self.rice_param(&co, x, y, 0, hist);
                let pos0 = (if state < 2 { 1i64 } else { 2 }) << rice;
                let rem = self.abs_remainder(rice)?;
                let v = if rem == pos0 {
                    0
                } else if rem < pos0 {
                    rem + 1
                } else {
                    rem
                };
                state = (trans >> ((state << 2) + (((v & 1) as u32) << 1))) & 3;
                if update_hist && rem > 0 {
                    let s = &mut self.stat_coeff[b.c];
                    *s = (*s + floor_log2(rem)) >> 1;
                    update_hist = false;
                }
                if v != 0 {
                    sig_pos.push(p as usize);
                    first_nz = p;
                    last_nz = last_nz.max(p);
                    co.set(x, y, v);
                }
                p -= 1;
            }
            // coeff_sign_flag, with sign data hiding.
            let hide = sdh && last_nz - first_nz >= 4;
            let n_signs = if hide {
                sig_pos.len() - 1
            } else {
                sig_pos.len()
            };
            let mut sum_abs = 0i64;
            for (k, &p) in sig_pos.iter().enumerate() {
                let (x, y) = scan.xy(p);
                let a = co.at(x, y);
                sum_abs += a;
                let neg = if k < n_signs {
                    self.bypass()?
                } else {
                    sum_abs & 1 == 1
                };
                if neg {
                    co.set(x, y, -a);
                }
            }
        }
        self.check_range(&co)?;
        Ok(co)
    }

    /// ctxInc of `sig_coeff_flag` (9.3.4.2.8) at (`x`, `y`) of a block not transform-skipped,
    /// and the template values the gtx and parity contexts of the position use.
    fn sig_ctx(
        &self,
        co: &Coeffs,
        x: u32,
        y: u32,
        luma: bool,
        state: u32,
        tmpl: &mut Option<(u32, i64)>,
    ) -> usize {
        let (w, h) = (co.w, co.h);
        let mut sum = 0i64;
        let mut num = 0i64;
        let mut add = |v: i64| {
            let a = v.abs();
            sum += a.min(4 + (a & 1));
            num += i64::from(a != 0);
        };
        if x + 1 < w {
            add(co.at(x + 1, y));
            if x + 2 < w {
                add(co.at(x + 2, y));
            }
            if y + 1 < h {
                add(co.at(x + 1, y + 1));
            }
        }
        if y + 1 < h {
            add(co.at(x, y + 1));
            if y + 2 < h {
                add(co.at(x, y + 2));
            }
        }
        let diag = x + y;
        let mut ofs = ((sum + 1) >> 1).min(3) as usize + if diag < 2 { 4 } else { 0 };
        if luma {
            ofs += if diag < 5 { 4 } else { 0 };
        }
        *tmpl = Some((diag, sum - num));
        let set = state.saturating_sub(1) as usize;
        if luma {
            12 * set + ofs
        } else {
            36 + 8 * set + ofs
        }
    }

    /// `residual_ts_coding()` (7.3.11.11) of a transform-skipped block with BDPCM mode `bdpcm`.
    fn residual_ts_coding(&mut self, b: Block, bdpcm: u8) -> R<Coeffs> {
        let (w, h) = (b.w, b.h);
        let scan = Scan::new(w, h, w, h);
        let s_log2 = scan.sb_size_log2();
        let n_sb = scan.sb.len();
        let mut bins = ((w * h * 7) >> 2) as i64;
        let sps = self.sps();
        let rice = 1 + if sps.sps_ts_residual_coding_rice_present_in_sh_flag {
            self.sh().sh_ts_residual_coding_rice_idx_minus1
        } else {
            0
        };
        let mut co = Coeffs::new(w, h);
        let mut sb_coded = vec![false; n_sb];
        let mut any_coded = false;
        for i in 0..n_sb {
            let (sx, sy) = scan.sb[i];
            let min_sub = i << s_log2;
            let max_sub = min_sub + (1 << s_log2) - 1;
            let coded = if i + 1 == n_sb && !any_coded {
                true
            } else {
                let g = |dx: i64, dy: i64| {
                    let (x, y) = (i64::from(sx) + dx, i64::from(sy) + dy);
                    x >= 0 && y >= 0 && sb_coded[(y as u32 * scan.grid.0 + x as u32) as usize]
                };
                let inc = 4 + usize::from(g(-1, 0)) + usize::from(g(0, -1));
                self.bin(ct::SB_CODED_FLAG + inc)?
            };
            sb_coded[(sy * scan.grid.0 + sx) as usize] = coded;
            any_coded |= coded;
            if !coded {
                continue;
            }
            // Pass 1: sig_coeff_flag, coeff_sign_flag, abs_level_gtx_flag[0], par_level_flag.
            let mut signs: Vec<(usize, bool)> = Vec::with_capacity(16);
            let mut last_pass1: i64 = min_sub as i64 - 1;
            let mut p = min_sub;
            while p <= max_sub && bins >= 4 {
                let (x, y) = scan.xy(p);
                let left = if x > 0 { co.at(x - 1, y) } else { 0 };
                let above = if y > 0 { co.at(x, y - 1) } else { 0 };
                let mut sig = signs.is_empty() && p == max_sub;
                if !sig {
                    let inc = 60 + usize::from(left != 0) + usize::from(above != 0);
                    sig = self.bin(ct::SIG_COEFF_FLAG + inc)?;
                    bins -= 1;
                }
                if sig {
                    let (r, b2) = (left.signum(), above.signum());
                    let mut inc = if (r == 0 && b2 == 0) || r * b2 < 0 {
                        0
                    } else if r >= 0 && b2 >= 0 {
                        1
                    } else {
                        2
                    };
                    if bdpcm != 0 {
                        inc += 3;
                    }
                    let neg = self.bin(ct::COEFF_SIGN_FLAG + inc)?;
                    bins -= 1;
                    signs.push((p, neg));
                    let lrg1 = if bdpcm != 0 {
                        3
                    } else {
                        usize::from(left != 0) + usize::from(above != 0)
                    };
                    let gt1 = self.bin(ct::ABS_LEVEL_GTX_FLAG + 64 + lrg1)?;
                    bins -= 1;
                    let mut par = false;
                    if gt1 {
                        par = self.bin(ct::PAR_LEVEL_FLAG + 32)?;
                        bins -= 1;
                    }
                    let v = 1 + i64::from(par) + i64::from(gt1);
                    co.set(x, y, if neg { -v } else { v });
                }
                last_pass1 = p as i64;
                p += 1;
            }
            // Pass 2: abs_level_gtx_flag[1..4].
            let mut last_pass2: i64 = min_sub as i64 - 1;
            let mut p = min_sub;
            while p <= max_sub && bins >= 4 {
                let (x, y) = scan.xy(p);
                let mut t = co.at(x, y).abs();
                for j in 1..5i64 {
                    if t >= 2 * j {
                        let g = self.bin(ct::ABS_LEVEL_GTX_FLAG + 67 + j as usize)?;
                        t += 2 * i64::from(g);
                        bins -= 1;
                    }
                }
                co.set(x, y, t);
                last_pass2 = p as i64;
                p += 1;
            }
            // Pass 3: abs_remainder, the signs of the coefficients pass 1 did not reach, and
            // the level mapping of 9.3.? (without BDPCM).
            for p in min_sub..=max_sub {
                let (x, y) = scan.xy(p);
                let pi = p as i64;
                let mut t = co.at(x, y).abs();
                let cutoff = if pi <= last_pass2 {
                    10
                } else if pi <= last_pass1 {
                    2
                } else {
                    0
                };
                if t >= cutoff {
                    let rem = self.abs_remainder(rice)?;
                    t += if pi <= last_pass1 { rem << 1 } else { rem };
                    if t != 0 && pi > last_pass1 {
                        let neg = self.bypass()?;
                        signs.push((p, neg));
                    }
                }
                if bdpcm == 0 && cutoff != 0 && t > 0 {
                    let left = if x > 0 { co.at(x - 1, y).abs() } else { 0 };
                    let above = if y > 0 { co.at(x, y - 1).abs() } else { 0 };
                    let pred = left.max(above);
                    t = if t == 1 && pred > 0 {
                        pred
                    } else {
                        t - i64::from(t <= pred)
                    };
                }
                co.set(x, y, t);
            }
            for (p, neg) in signs {
                let (x, y) = scan.xy(p);
                if neg {
                    co.set(x, y, -co.at(x, y));
                }
            }
        }
        self.check_range(&co)?;
        Ok(co)
    }

    /// `TransCoeffLevel` lies in -(1 << MaxLog2TrDynamicRange) .. (1 << ..) - 1 (7.4.12.11).
    fn check_range(&self, co: &Coeffs) -> R<()> {
        let lim = 1i64 << self.max_log2_tr_range();
        if co.v.iter().all(|&v| (-lim..lim).contains(&v)) {
            Ok(())
        } else {
            Err(Stop::Invalid("transform coefficient level out of range"))
        }
    }
}

fn floor_log2(v: i64) -> u32 {
    63 - (v.max(1) as u64).leading_zeros()
}

#[cfg(test)]
mod zero_out_tests {
    //! The conditions on the residual blocks that decide whether `lfnst_idx` and `mts_idx`
    //! are present (7.3.11.5, 7.3.11.11), at their boundaries.
    use super::{dc_only, outside_mts_region, past_lfnst_region};

    #[test]
    fn mts_region_is_the_top_left_4x4_subblocks() {
        for s in 0..=3 {
            for t in 0..=3 {
                assert!(!outside_mts_region(s, t), "({s}, {t})");
            }
            assert!(outside_mts_region(4, s), "(4, {s})");
            assert!(outside_mts_region(s, 4), "({s}, 4)");
        }
        assert!(outside_mts_region(4, 4));
        assert!(outside_mts_region(7, 0));
        assert!(outside_mts_region(0, 7));
    }

    #[test]
    fn lfnst_region_is_8_positions_of_4x4_and_8x8_else_16() {
        for (w, h) in [(4, 4), (8, 8)] {
            assert!(!past_lfnst_region(w, h, 7), "{w}x{h}");
            assert!(past_lfnst_region(w, h, 8), "{w}x{h}");
        }
        for (w, h) in [
            (4, 8),
            (8, 4),
            (4, 16),
            (16, 4),
            (8, 16),
            (16, 16),
            (32, 32),
            (64, 64),
        ] {
            assert!(!past_lfnst_region(w, h, 8), "{w}x{h}");
            assert!(!past_lfnst_region(w, h, 15), "{w}x{h}");
            assert!(past_lfnst_region(w, h, 16), "{w}x{h}");
        }
    }

    #[test]
    fn dc_only_is_last_position_0() {
        assert!(dc_only(0));
        assert!(!dc_only(1));
        assert!(!dc_only(15));
    }
}
