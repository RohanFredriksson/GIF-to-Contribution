//! How a clip's brightness becomes contribution levels.
//!
//! A [`Mapping`] is three independent choices, applied in order:
//!
//! 1. [`Measure`]: what a cell's value is. Decoding records every measure
//!    for every cell (see [`CellFrame`]), so this only picks one.
//! 2. [`Fit`]: how values are adjusted, once for the whole clip, so the
//!    result cannot drift between frames. [`normalize`] applies the measure
//!    and the fit and gives a theme-independent [`Animation`].
//! 3. [`Assign`]: how values become levels, per theme, with optional
//!    hysteresis, gap snapping and dithering. [`quantize`] gives the
//!    [`Levels`] an encoder draws.
//!
//! The `--mapping` names on the command line are [`Preset`]s: fixed
//! combinations of the three. To add a look, add a preset (and, if it needs
//! one, a new variant of a stage). Never change what an existing preset
//! produces: users rely on it staying the same within a major version, and
//! `tests/golden` fails if it changes.

use crate::clip::{Animation, CellClip, CellFrame, Frame, OPAQUE_ALPHA, TONE_MAX, TRANSPARENT};
use crate::render::{LevelFrame, Levels};
use crate::theme::{LEVELS, Theme};

/// What a cell's value is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Measure {
    /// Rec. 601 grey, averaged as stored (gamma-encoded), as the original
    /// tool measured it. Keeps edges crisp.
    Grey,
    /// Perceived lightness (CIE L*) of the cell's pixels averaged as light.
    /// True to how the cell looks, so better for shading, but bright shapes
    /// spread into their neighbours.
    Lightness,
}

/// How values are adjusted over the whole clip before levels are assigned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fit {
    /// Keep values as measured.
    None,
    /// Stretch the clip's range (0.1th to 99.9th percentile) to the full
    /// scale, by at most about 3x.
    Stretch,
    /// Histogram equalization: spread values evenly over the scale.
    Equalize,
}

/// How values become levels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Assign {
    /// Five equal bands, the nearest of grey values 0, 64, 128, 192 and 255,
    /// used as levels 0-4 in every theme.
    Bands,
    /// The level whose colour in the theme is nearest in perceived lightness.
    ThemeLightness,
}

/// A complete recipe for turning a clip into levels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mapping {
    pub measure: Measure,
    pub fit: Fit,
    pub assign: Assign,
    /// Swap bright and dark (applied after the fit).
    pub invert: bool,
    /// How far (on the 0-1 scale) a value must move past a boundary before
    /// a cell switches level; 0 for none. Not used when dithering, which has
    /// its own (see `DITHER_HYSTERESIS`).
    pub hysteresis: f32,
    /// Move boundaries into empty gaps in the clip's values, so flat colours
    /// that vary a little do not speckle across two levels. Only for
    /// [`Assign::ThemeLightness`].
    pub snap_gaps: bool,
    /// Draw values between two levels as an ordered (Bayer) pattern of both.
    pub dither: bool,
}

/// The mappings offered on the command line (`--mapping`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum Preset {
    /// The original look: grey value split into five equal bands, black is
    /// empty and white the top level in every theme. Crisp on high-contrast
    /// footage, which is what the tool is made for.
    Classic,
    /// Match perceived lightness to the theme's colours, stretching the
    /// clip's own range to use every level (at most 3x). Keeps more detail
    /// in dim, washed-out or photographic footage, but edges look softer.
    Stretch,
    /// Match perceived lightness to the theme's colours, unstretched: black
    /// is always the darkest colour and white the lightest.
    Fixed,
    /// Spread cells evenly over all levels (histogram equalization). Shows
    /// the most detail, but changes the overall look.
    Equalize,
}

impl Preset {
    pub fn mapping(self) -> Mapping {
        let perceptual = |fit| Mapping {
            measure: Measure::Lightness,
            fit,
            assign: Assign::ThemeLightness,
            invert: false,
            hysteresis: HYSTERESIS,
            snap_gaps: true,
            dither: false,
        };
        match self {
            Preset::Classic => Mapping {
                measure: Measure::Grey,
                fit: Fit::None,
                assign: Assign::Bands,
                invert: false,
                hysteresis: 0.0,
                snap_gaps: false,
                dither: false,
            },
            Preset::Stretch => perceptual(Fit::Stretch),
            Preset::Fixed => perceptual(Fit::None),
            Preset::Equalize => perceptual(Fit::Equalize),
        }
    }
}

/// `Fit::Stretch` stretches the range between these percentiles of all
/// cells...
const STRETCH_LOW: f64 = 0.001;
const STRETCH_HIGH: f64 = 0.999;
/// ...but by no more than 1 / STRETCH_MIN_RANGE.
const STRETCH_MIN_RANGE: f64 = 0.35;

/// Measure and fit: one value per cell (0..=TONE_MAX, or [`TRANSPARENT`]),
/// fitted once for the whole clip, with identical frames merged.
pub fn normalize(clip: &CellClip, mapping: &Mapping) -> Animation {
    let opaque = |f: &CellFrame, i: usize| f.alpha[i] >= OPAQUE_ALPHA;
    fn measured(f: &CellFrame, measure: Measure) -> &[u16] {
        match measure {
            Measure::Grey => &f.luma,
            Measure::Lightness => &f.tone,
        }
    }
    let mut hist = vec![0u64; TONE_MAX as usize + 1];
    for f in &clip.frames {
        for (i, &t) in measured(f, mapping.measure).iter().enumerate() {
            if opaque(f, i) {
                hist[t as usize] += 1;
            }
        }
    }
    let total: u64 = hist.iter().sum();
    let percentile = |p: f64| -> f64 {
        let target = ((total as f64 * p).ceil() as u64).max(1);
        let mut acc = 0;
        for (v, &n) in hist.iter().enumerate() {
            acc += n;
            if acc >= target {
                return v as f64;
            }
        }
        TONE_MAX as f64
    };

    let max = TONE_MAX as f64;
    let lut: Vec<u16> = match mapping.fit {
        Fit::None => (0..=TONE_MAX).collect(),
        Fit::Stretch => {
            let (mut lo, mut hi) = (percentile(STRETCH_LOW), percentile(STRETCH_HIGH));
            let min_range = STRETCH_MIN_RANGE * max;
            if hi - lo < min_range {
                // Too little contrast to stretch fully: widen around the middle.
                lo = ((lo + hi - min_range) / 2.0).clamp(0.0, max - min_range);
                hi = lo + min_range;
            }
            (0..=TONE_MAX).map(|v| ((v as f64 - lo) / (hi - lo) * max).round().clamp(0.0, max) as u16).collect()
        }
        Fit::Equalize => {
            // Each tone maps to the middle of its share of the distribution.
            let mut below = 0u64;
            hist.iter()
                .map(|&n| {
                    let v = if total == 0 { 0.0 } else { (below as f64 + n as f64 / 2.0) / total as f64 };
                    below += n;
                    (v * max).round() as u16
                })
                .collect()
        }
    };

    let mut frames: Vec<Frame> = Vec::with_capacity(clip.frames.len());
    for f in &clip.frames {
        let source = measured(f, mapping.measure);
        let tones: Vec<u16> = (0..source.len())
            .map(|i| match (opaque(f, i), mapping.invert) {
                (false, _) => TRANSPARENT,
                (true, false) => lut[source[i] as usize],
                (true, true) => TONE_MAX - lut[source[i] as usize],
            })
            .collect();
        match frames.last_mut() {
            Some(prev) if prev.tones == tones => prev.duration_ms += f.duration_ms,
            _ => frames.push(Frame { tones, duration_ms: f.duration_ms }),
        }
    }
    Animation { cols: clip.cols, rows: clip.rows, frames }
}

/// Hysteresis of the perceptual presets: how far (on the 0-1 scale) a cell
/// must move past the boundary between two levels before it switches. Stops cells near a boundary from
/// flickering with noise, and makes files smaller; it costs almost nothing in
/// accuracy (measured on test clips: tone error +1%, level changes -45%).
const HYSTERESIS: f32 = 0.025;
/// How far a boundary may move from the midpoint between two levels to sit
/// in a gap of the clip's tone histogram, as a fraction of the distance
/// between the levels.
const SNAP_RANGE: f32 = 0.4;
/// A gap must be nearly empty to move the boundary into: at most this share
/// of the cells found at the midpoint and at the peaks on either side of it.
/// Distinct flat colours leave gaps far emptier than this (under 2% on test
/// clips); the dips in real gradients and shading do not (7% and up), and
/// moving the boundary there would flatten real detail.
const SNAP_GAP: f32 = 0.05;
const BINS: usize = 1000;
/// Grey values (0-255) of the five levels for [`Assign::Bands`].
const BANDS: [f32; LEVELS] = [0.0, 64.0, 128.0, 192.0, 255.0];
const SMOOTH: usize = 10;
/// The same for dithering, as a fraction of the dither threshold range.
const DITHER_HYSTERESIS: f32 = 0.15;
/// 4x4 Bayer matrix, as thresholds in (0, 1).
const BAYER: [[f32; 4]; 4] = {
    const M: [[u8; 4]; 4] = [[0, 8, 2, 10], [12, 4, 14, 6], [3, 11, 1, 9], [15, 7, 13, 5]];
    let mut out = [[0.0; 4]; 4];
    let mut i = 0;
    while i < 16 {
        out[i / 4][i % 4] = (M[i / 4][i % 4] as f32 + 0.5) / 16.0;
        i += 1;
    }
    out
};

/// Boundaries between neighbouring levels (at tone positions `p`, sorted),
/// on the 0-1 tone scale. Each starts at the midpoint and moves to the
/// emptiest point of the clip's tone histogram nearby, if there is a clear
/// gap. Flat colours that vary a little (compression noise, grids that do
/// not line up with ours, anti-aliasing) then land on one level instead of
/// splitting across two, which would look like speckle.
fn boundaries(anim: &Animation, p: &[f32]) -> Vec<f32> {
    let mut hist = vec![0f32; BINS];
    for f in &anim.frames {
        for &tone in &f.tones {
            if tone != TRANSPARENT {
                hist[(tone as usize * BINS / (TONE_MAX as usize + 1)).min(BINS - 1)] += 1.0;
            }
        }
    }
    let smooth: Vec<f32> =
        (0..BINS).map(|b| hist[b.saturating_sub(SMOOTH)..(b + SMOOTH + 1).min(BINS)].iter().sum::<f32>()).collect();
    let bin = |t: f32| ((t * BINS as f32) as usize).min(BINS - 1);
    p.windows(2)
        .map(|w| {
            let mid = (w[0] + w[1]) / 2.0;
            let reach = (w[1] - w[0]) * SNAP_RANGE;
            let (from, to, m) = (bin(mid - reach), bin(mid + reach), bin(mid));
            let best = (from..=to)
                .min_by(|&a, &b| smooth[a].total_cmp(&smooth[b]).then(a.abs_diff(m).cmp(&b.abs_diff(m))))
                .unwrap_or(m);
            // Only a real gap between two groups of tones counts: the
            // midpoint, and the busiest point on each side of the gap (within
            // one level spacing of the midpoint), must all hold clearly more
            // cells. A
            // single lump of tones (a gentle gradient) keeps the midpoint, so
            // its detail is not flattened onto one level.
            let peak = |r: std::ops::Range<usize>| r.map(|i| smooth[i]).fold(0.0, f32::max);
            let gap = smooth[best] / SNAP_GAP;
            let real = smooth[m] >= gap
                && peak(bin(mid - (w[1] - w[0]))..best) >= gap.max(f32::MIN_POSITIVE)
                && peak(best + 1..bin(mid + (w[1] - w[0])) + 1) >= gap.max(f32::MIN_POSITIVE);
            let to = (best as f32 + 0.5) / BINS as f32;
            if real { to } else { mid }
        })
        .collect()
}

/// Assign: map normalized values to a theme's levels, as `mapping.assign`
/// says, with the mapping's hysteresis, gap snapping and dithering.
///
/// With [`Assign::ThemeLightness`] each cell gets the level whose colour is
/// closest in perceived lightness, so the picture keeps its tones even
/// though the theme's colours are not evenly spaced. With `dither`, values
/// between two levels are drawn as a fixed pattern of both (ordered
/// dithering), which shows smooth gradients at the cost of a busier look.
pub fn quantize(anim: &Animation, theme: &Theme, mapping: &Mapping) -> Levels {
    // Levels sorted by position on the 0-1 scale, darkest first.
    let pos = match mapping.assign {
        Assign::Bands => BANDS.map(|v| v / 255.0),
        Assign::ThemeLightness => theme.tone_positions(),
    };
    let mut sorted: Vec<(f32, u8)> = (0..LEVELS).map(|l| (pos[l], l as u8)).collect();
    sorted.sort_by(|a, b| a.0.total_cmp(&b.0));
    let p: Vec<f32> = sorted.iter().map(|s| s.0).collect();
    let b: Vec<f32> = match (mapping.assign, mapping.snap_gaps) {
        // The original tool's nearest-band rule on whole grey values: up to
        // 32 is level 0, up to 96 level 1, up to 160 level 2, up to 223
        // level 3.
        (Assign::Bands, _) => p.windows(2).map(|w| (((w[0] + w[1]) * 255.0 / 2.0).floor() + 0.5) / 255.0).collect(),
        (Assign::ThemeLightness, true) => boundaries(anim, &p),
        (Assign::ThemeLightness, false) => p.windows(2).map(|w| (w[0] + w[1]) / 2.0).collect(),
    };
    let hysteresis = mapping.hysteresis;
    let nearest = |t: f32| -> usize { b.iter().filter(|&&v| t >= v).count() };
    // Whether `t` is still within level `l`'s range, widened by the hysteresis.
    let holds = |l: usize, t: f32| -> bool {
        (l == 0 || t >= b[l - 1] - hysteresis) && (l == b.len() || t < b[l] + hysteresis)
    };
    let bracket = |t: f32| -> (usize, usize, f32) {
        let hi = p.iter().position(|&v| v > t).unwrap_or(p.len() - 1).max(1);
        let lo = hi - 1;
        let frac = ((t - p[lo]) / (p[hi] - p[lo]).max(1e-6)).clamp(0.0, 1.0);
        (lo, hi, frac)
    };

    let cells = (anim.cols * anim.rows) as usize;
    // Previous choice per cell, as an index into `sorted`.
    let mut state: Vec<Option<usize>> = vec![None; cells];
    let mut out: Vec<LevelFrame> = Vec::with_capacity(anim.frames.len());
    for f in &anim.frames {
        let mut levels = Vec::with_capacity(cells);
        for (i, &tone) in f.tones.iter().enumerate() {
            if tone == TRANSPARENT {
                state[i] = None;
                levels.push(0);
                continue;
            }
            let t = tone as f32 / TONE_MAX as f32;
            let prev = state[i];
            let choice = if mapping.dither {
                let (lo, hi, frac) = bracket(t);
                let (r, c) = (i / anim.cols as usize, i % anim.cols as usize);
                let thr = BAYER[r % 4][c % 4];
                let cand = if frac > thr { hi } else { lo };
                match prev {
                    Some(prev) if (prev == lo || prev == hi) && (frac - thr).abs() < DITHER_HYSTERESIS => prev,
                    _ => cand,
                }
            } else {
                let n = nearest(t);
                match prev {
                    Some(prev) if holds(prev, t) => prev,
                    _ => n,
                }
            };
            state[i] = Some(choice);
            levels.push(sorted[choice].1);
        }
        match out.last_mut() {
            Some(last) if last.levels == levels => last.duration_ms += f.duration_ms,
            _ => out.push(LevelFrame { levels, duration_ms: f.duration_ms }),
        }
    }
    Levels { cols: anim.cols, rows: anim.rows, frames: out }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clip(tones: &[&[u16]], ms: f64) -> CellClip {
        CellClip {
            cols: tones[0].len() as u32,
            rows: 1,
            frames: tones
                .iter()
                .map(|t| CellFrame { tone: t.to_vec(), luma: t.to_vec(), alpha: vec![255; t.len()], duration_ms: ms })
                .collect(),
        }
    }

    fn with(preset: Preset, invert: bool) -> Mapping {
        Mapping { invert, ..preset.mapping() }
    }

    /// The perceptual assignment (as in `fixed`), with and without dither.
    fn perceptual() -> Mapping {
        Preset::Fixed.mapping()
    }

    fn dithered() -> Mapping {
        Mapping { dither: true, ..perceptual() }
    }

    /// One frame per entry of `frames`, each a row of tones (0-1).
    fn tones(frames: &[&[f32]]) -> Animation {
        Animation {
            cols: frames[0].len() as u32,
            rows: 1,
            frames: frames
                .iter()
                .map(|f| Frame {
                    tones: f
                        .iter()
                        .map(|&t| if t < 0.0 { TRANSPARENT } else { (t * TONE_MAX as f32) as u16 })
                        .collect(),
                    duration_ms: 100.0,
                })
                .collect(),
        }
    }

    fn levels_of(l: &Levels) -> Vec<Vec<u8>> {
        l.frames.iter().map(|f| f.levels.clone()).collect()
    }

    #[test]
    fn nearest_lightness_per_theme() {
        // Dark positions: 0, .17, .46, .73, 1. Light: the same idea, reversed.
        let a = tones(&[&[0.0, 0.1, 0.3, 0.5, 0.8, 1.0, -1.0]]);
        let dark = quantize(&a, &Theme::builtin("dark").unwrap(), &perceptual());
        assert_eq!(levels_of(&dark), [vec![0, 1, 1, 2, 3, 4, 0]]);
        let light = quantize(&a, &Theme::builtin("light").unwrap(), &perceptual());
        assert_eq!(levels_of(&light), [vec![4, 4, 3, 2, 1, 0, 0]]);
    }

    #[test]
    fn classic_bands_match_the_original_tool() {
        // Whole grey values at each side of every band edge, the same level
        // in both themes: 32 | 33, 96 | 97, 160 | 161, 223 | 224.
        let grey = |v: f32| v / 255.0 + 1e-5;
        let row: Vec<f32> = [0.0, 32.0, 33.0, 96.0, 97.0, 160.0, 161.0, 223.0, 224.0, 255.0].map(grey).to_vec();
        let a = tones(&[&row]);
        for theme in ["dark", "light"] {
            let l = quantize(&a, &Theme::builtin(theme).unwrap(), &Preset::Classic.mapping());
            assert_eq!(levels_of(&l), [vec![0, 0, 1, 1, 2, 2, 3, 3, 4, 4]], "{theme}");
        }
    }

    #[test]
    fn hysteresis_ignores_small_wobbles() {
        // Dark levels 2 (.46) and 3 (.73) meet at .595.
        let dark = Theme::builtin("dark").unwrap();
        let wobble = tones(&[&[0.55], &[0.61], &[0.57], &[0.62]]);
        assert_eq!(levels_of(&quantize(&wobble, &dark, &perceptual())), [vec![2]]);
        // A clear move still switches straight away.
        let jump = tones(&[&[0.55], &[0.70], &[0.50]]);
        assert_eq!(levels_of(&quantize(&jump, &dark, &perceptual())), [vec![2], vec![3], vec![2]]);
    }

    #[test]
    fn boundaries_move_into_gaps_between_flat_colours() {
        let dark = Theme::builtin("dark").unwrap();
        // Dark levels 3 (.73) and 4 (1) meet at .865. A flat bright colour
        // whose cells scatter across .865 (specks, not a region), and a
        // darker one at .65: one gap at .76.
        let mut row: Vec<f32> = (0..200).map(|i| 0.82 + 0.18 * (i * 7 % 10) as f32 / 9.0).collect();
        row.extend(std::iter::repeat_n(0.65, 100));
        let l = quantize(&tones(&[&row]), &dark, &perceptual());
        assert!(l.frames[0].levels[..200].iter().all(|&v| v == 4), "the bright colour stays one level");
        assert!(l.frames[0].levels[200..].iter().all(|&v| v == 3));
    }

    #[test]
    fn a_single_lump_of_tones_keeps_its_detail() {
        let dark = Theme::builtin("dark").unwrap();
        // A gentle gradient around .865 with nothing else: no gap to move to.
        let row: Vec<f32> = (0..300).map(|i| 0.80 + 0.13 * i as f32 / 299.0).collect();
        let l = quantize(&tones(&[&row]), &dark, &perceptual());
        let lv = &l.frames[0].levels;
        assert_eq!(lv[0], 3);
        assert_eq!(lv[299], 4);
        let edge = lv.iter().position(|&v| v == 4).unwrap() as f32 / 299.0 * 0.13 + 0.80;
        assert!((edge - 0.865).abs() < 0.01, "boundary stays at the midpoint, found {edge}");
    }

    #[test]
    fn dithering_mixes_neighbouring_levels_stably() {
        let dark = Theme::builtin("dark").unwrap();
        // Halfway between levels 2 and 3, over a 4x4 patch, twice.
        let mid = vec![0.595f32; 16];
        let mut a = tones(&[&mid, &mid]);
        a.cols = 4;
        a.rows = 4;
        let l = quantize(&a, &dark, &dithered());
        assert_eq!(l.frames.len(), 1, "a static picture stays static");
        let threes = l.frames[0].levels.iter().filter(|&&v| v == 3).count();
        assert!(l.frames[0].levels.iter().all(|&v| v == 2 || v == 3));
        assert_eq!(threes, 8);
    }

    #[test]
    fn classic_uses_grey_values_as_they_are() {
        let mut c = clip(&[&[0, 0, 0]], 100.0);
        c.frames[0].luma = vec![0, 5000, TONE_MAX];
        assert_eq!(normalize(&c, &with(Preset::Classic, false)).frames[0].tones, [0, 5000, TONE_MAX]);
        assert_eq!(normalize(&c, &with(Preset::Classic, true)).frames[0].tones, [TONE_MAX, 5000, 0]);
        // The perceptual presets read the lightness instead (all 0 here).
        assert_eq!(normalize(&c, &with(Preset::Fixed, false)).frames[0].tones, [0, 0, 0]);
    }

    #[test]
    fn fixed_keeps_tones_and_invert_flips() {
        let c = clip(&[&[0, 2500, TONE_MAX]], 100.0);
        assert_eq!(normalize(&c, &with(Preset::Fixed, false)).frames[0].tones, [0, 2500, TONE_MAX]);
        assert_eq!(normalize(&c, &with(Preset::Fixed, true)).frames[0].tones, [TONE_MAX, 7500, 0]);
    }

    #[test]
    fn stretch_uses_full_range() {
        let c = clip(&[&[3000, 4000, 5000, 6000, 7000]], 100.0);
        let t = &normalize(&c, &with(Preset::Stretch, false)).frames[0].tones;
        assert_eq!(t.first(), Some(&0));
        assert_eq!(t[2], 5000);
        assert_eq!(t.last(), Some(&TONE_MAX));
    }

    #[test]
    fn stretch_is_limited_on_flat_footage() {
        // A 10% range is widened to 35% around its middle, not blown up to 100%.
        let c = clip(&[&[4500, 5000, 5500]], 100.0);
        let t = &normalize(&c, &with(Preset::Stretch, false)).frames[0].tones;
        assert_eq!(t[1], 5000);
        assert!(t[0] > 3000 && t[2] < 7000, "{t:?}");
    }

    #[test]
    fn stretch_keeps_small_bright_objects() {
        // A bright object covering 1% of cells is not treated as an outlier.
        let mut tones = vec![0u16; 99];
        tones.push(TONE_MAX);
        let t = &normalize(&clip(&[&tones], 100.0), &with(Preset::Stretch, false)).frames[0].tones;
        assert_eq!(t[99], TONE_MAX);
    }

    #[test]
    fn equalize_spreads_levels() {
        let mut tones = vec![0u16; 70];
        tones.extend((0..30).map(|i| 5000 + i * 10));
        let t = &normalize(&clip(&[&tones], 100.0), &with(Preset::Equalize, false)).frames[0].tones;
        assert!(t[..70].iter().all(|&v| v == 3500));
        assert!(t[70] > 7000 && t[99] > 9900);
    }

    #[test]
    fn transparent_cells() {
        let mut c = clip(&[&[TONE_MAX, TONE_MAX, TONE_MAX]], 100.0);
        c.frames[0].alpha = vec![0, 63, 90];
        assert_eq!(normalize(&c, &with(Preset::Fixed, false)).frames[0].tones, [TRANSPARENT, TRANSPARENT, TONE_MAX]);
    }

    #[test]
    fn identical_frames_merge() {
        let c = clip(&[&[0], &[0], &[TONE_MAX], &[0]], 40.0);
        let a = normalize(&c, &with(Preset::Fixed, false));
        assert_eq!(a.frames.len(), 3);
        assert_eq!(a.frames[0].duration_ms, 80.0);
    }

    #[test]
    fn presets_are_combinations_of_stages() {
        let classic = Preset::Classic.mapping();
        assert_eq!((classic.measure, classic.fit, classic.assign), (Measure::Grey, Fit::None, Assign::Bands));
        assert_eq!((classic.hysteresis, classic.snap_gaps, classic.dither), (0.0, false, false));
        for (preset, fit) in
            [(Preset::Stretch, Fit::Stretch), (Preset::Fixed, Fit::None), (Preset::Equalize, Fit::Equalize)]
        {
            let m = preset.mapping();
            assert_eq!((m.measure, m.fit, m.assign), (Measure::Lightness, fit, Assign::ThemeLightness));
            assert!(m.hysteresis > 0.0 && m.snap_gaps);
        }
    }
}
