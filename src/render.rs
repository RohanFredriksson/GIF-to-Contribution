//! Mapping tones to a theme's levels, cell geometry, and the raster renderer
//! shared by the GIF and WebP encoders.

use crate::clip::{Animation, TONE_MAX, TRANSPARENT};
use crate::theme::{LEVELS, Theme};

/// Cell layout in CSS pixels. The defaults match the contribution graph on
/// github.com: 10px cells, 3px apart, 2px corner radius, and a 1px
/// translucent border inside the cell. (Measured from a live profile page:
/// `width/height: 10px`, `border-spacing: 3px`, `border-radius: 2px`,
/// `border: 1px solid` with box-sizing that keeps it inside the 10px.)
#[derive(Clone, Copy, Debug)]
pub struct Geometry {
    pub cell: f64,
    pub gap: f64,
    pub radius: f64,
    pub border: f64,
}

impl Default for Geometry {
    fn default() -> Self {
        Geometry { cell: 10.0, gap: 3.0, radius: 2.0, border: 1.0 }
    }
}

impl Geometry {
    pub fn pitch(&self) -> f64 {
        self.cell + self.gap
    }

    pub fn size(&self, cols: u32, rows: u32) -> (f64, f64) {
        (cols as f64 * self.pitch() - self.gap, rows as f64 * self.pitch() - self.gap)
    }
}

/// A frame mapped to one theme: a level (0-4) per cell.
#[derive(Clone, Debug, PartialEq)]
pub struct LevelFrame {
    pub levels: Vec<u8>,
    pub duration_ms: f64,
}

/// An animation in one theme's levels, ready to encode.
#[derive(Clone, Debug)]
pub struct Levels {
    pub cols: u32,
    pub rows: u32,
    pub frames: Vec<LevelFrame>,
}

/// How far (on the 0-1 tone scale) a cell must move past the boundary
/// between two levels before it switches. Stops cells near a boundary from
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
/// Grey values (0-255) of the five levels in the classic mapping.
const CLASSIC_BANDS: [f32; LEVELS] = [0.0, 64.0, 128.0, 192.0, 255.0];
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

/// Map normalized tones to a theme's levels.
///
/// Each cell gets the level whose colour is closest in perceived lightness
/// (with boundaries moved into gaps in the clip's tones, see [`boundaries`]),
/// so the picture keeps its tones even though the theme's colours are not
/// evenly spaced. A cell keeps its previous level unless the source has
/// clearly moved past the boundary (hysteresis). With `dither`, tones between
/// two levels are drawn as a fixed pattern of both (ordered dithering), which
/// shows smooth gradients at the cost of a busier look.
pub fn quantize(anim: &Animation, theme: &Theme, dither: bool) -> Levels {
    // Levels sorted by tone position, darkest first. Classic bands are grey
    // values 0, 64, 128, 192 and 255 for levels 0-4 in every theme.
    let pos = if anim.bands { CLASSIC_BANDS.map(|v| v / 255.0) } else { theme.tone_positions() };
    let mut sorted: Vec<(f32, u8)> = (0..LEVELS).map(|l| (pos[l], l as u8)).collect();
    sorted.sort_by(|a, b| a.0.total_cmp(&b.0));
    let p: Vec<f32> = sorted.iter().map(|s| s.0).collect();
    // Classic keeps the original's plain nearest-band rule: whole grey values
    // up to 32 are level 0, up to 96 level 1, up to 160 level 2, up to 223
    // level 3. No boundary moves and no hysteresis.
    let b = if anim.bands {
        p.windows(2).map(|w| (((w[0] + w[1]) * 255.0 / 2.0).floor() + 0.5) / 255.0).collect()
    } else {
        boundaries(anim, &p)
    };
    let hysteresis = if anim.bands { 0.0 } else { HYSTERESIS };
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
            let choice = if dither {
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

/// Palette index layout: 0 = transparent, 1..=5 = cell fill, 6..=10 = border.
pub fn palette(theme: &Theme) -> Vec<[u8; 3]> {
    let mut p = vec![[0, 0, 0]];
    p.extend(theme.levels);
    p.extend((0..LEVELS).map(|l| theme.border_over(l)));
    p
}

/// One changed region of the canvas, as palette indices (0 = unchanged).
pub struct Patch {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

pub struct Rasterizer {
    pub width: u32,
    pub height: u32,
    cell_px: u32,
    pitch_px: u32,
    /// Per pixel of one cell: 0 outside, 1 fill, 2 border.
    tile: Vec<u8>,
    cols: u32,
    /// Coordinates of patches are rounded down to a multiple of this.
    align: u32,
    prev: Option<Vec<u8>>,
}

impl Rasterizer {
    pub fn new(cols: u32, rows: u32, geom: &Geometry, scale: u32, align: u32) -> Self {
        let s = scale as f64;
        let cell_px = (geom.cell * s).round().max(1.0) as u32;
        let pitch_px = ((geom.cell + geom.gap) * s).round() as u32;
        let width = pitch_px * cols - (pitch_px - cell_px);
        let height = pitch_px * rows - (pitch_px - cell_px);
        let (r, o) = (geom.radius * s, geom.border * s);

        // Is the centre of pixel (x, y) inside the rounded square inset by `inset`?
        let inside = |x: u32, y: u32, inset: f64| {
            let (px, py) = (x as f64 + 0.5, y as f64 + 0.5);
            let (lo, hi) = (inset, cell_px as f64 - inset);
            if px < lo || px > hi || py < lo || py > hi {
                return false;
            }
            let rr = (r - inset).max(0.0);
            let cx = px.clamp(lo + rr, hi - rr);
            let cy = py.clamp(lo + rr, hi - rr);
            (px - cx).powi(2) + (py - cy).powi(2) <= rr * rr + 1e-9
        };
        let tile = (0..cell_px * cell_px)
            .map(|i| {
                let (x, y) = (i % cell_px, i / cell_px);
                match (inside(x, y, 0.0), inside(x, y, o)) {
                    (false, _) => 0,
                    (true, true) => 1,
                    (true, false) => 2,
                }
            })
            .collect();
        Rasterizer { width, height, cell_px, pitch_px, tile, cols, align: align.max(1), prev: None }
    }

    /// Draw the next frame (theme levels per cell). The first frame covers the
    /// whole canvas; later ones only the bounding box of the cells that changed.
    /// Returns `None` if nothing changed.
    pub fn next(&mut self, levels: &[u8]) -> Option<Patch> {
        let changed: Vec<usize> = match &self.prev {
            None => (0..levels.len()).collect(),
            Some(prev) => (0..levels.len()).filter(|&i| prev[i] != levels[i]).collect(),
        };
        if changed.is_empty() {
            return None;
        }
        let full = self.prev.is_none();
        self.prev = Some(levels.to_vec());

        let cell_xy = |i: usize| ((i as u32 % self.cols) * self.pitch_px, (i as u32 / self.cols) * self.pitch_px);
        let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0, 0);
        if full {
            (x0, y0, x1, y1) = (0, 0, self.width, self.height);
        } else {
            for &i in &changed {
                let (x, y) = cell_xy(i);
                (x0, y0) = (x0.min(x), y0.min(y));
                (x1, y1) = (x1.max(x + self.cell_px), y1.max(y + self.cell_px));
            }
            x0 -= x0 % self.align;
            y0 -= y0 % self.align;
        }
        let (w, h) = (x1 - x0, y1 - y0);
        let mut pixels = vec![0u8; (w * h) as usize];
        for &i in &changed {
            let (cx, cy) = cell_xy(i);
            let level = levels[i];
            let (fill, border) = (1 + level, 1 + LEVELS as u8 + level);
            for ty in 0..self.cell_px {
                let row = ((cy + ty - y0) * w + (cx - x0)) as usize;
                let tile_row = (ty * self.cell_px) as usize;
                for tx in 0..self.cell_px as usize {
                    match self.tile[tile_row + tx] {
                        1 => pixels[row + tx] = fill,
                        2 => pixels[row + tx] = border,
                        _ => {}
                    }
                }
            }
        }
        Some(Patch { x: x0, y: y0, width: w, height: h, pixels })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clip::Frame;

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
            bands: false,
        }
    }

    fn levels_of(l: &Levels) -> Vec<Vec<u8>> {
        l.frames.iter().map(|f| f.levels.clone()).collect()
    }

    #[test]
    fn nearest_lightness_per_theme() {
        // Dark positions: 0, .17, .46, .73, 1. Light: the same idea, reversed.
        let a = tones(&[&[0.0, 0.1, 0.3, 0.5, 0.8, 1.0, -1.0]]);
        let dark = quantize(&a, &Theme::builtin("dark").unwrap(), false);
        assert_eq!(levels_of(&dark), [vec![0, 1, 1, 2, 3, 4, 0]]);
        let light = quantize(&a, &Theme::builtin("light").unwrap(), false);
        assert_eq!(levels_of(&light), [vec![4, 4, 3, 2, 1, 0, 0]]);
    }

    #[test]
    fn classic_bands_match_the_original_tool() {
        // Whole grey values at each side of every band edge, the same level
        // in both themes: 32 | 33, 96 | 97, 160 | 161, 223 | 224.
        let grey = |v: f32| v / 255.0 + 1e-5;
        let row: Vec<f32> = [0.0, 32.0, 33.0, 96.0, 97.0, 160.0, 161.0, 223.0, 224.0, 255.0].map(grey).to_vec();
        let mut a = tones(&[&row]);
        a.bands = true;
        for theme in ["dark", "light"] {
            let l = quantize(&a, &Theme::builtin(theme).unwrap(), false);
            assert_eq!(levels_of(&l), [vec![0, 0, 1, 1, 2, 2, 3, 3, 4, 4]], "{theme}");
        }
    }

    #[test]
    fn hysteresis_ignores_small_wobbles() {
        // Dark levels 2 (.46) and 3 (.73) meet at .595.
        let dark = Theme::builtin("dark").unwrap();
        let wobble = tones(&[&[0.55], &[0.61], &[0.57], &[0.62]]);
        assert_eq!(levels_of(&quantize(&wobble, &dark, false)), [vec![2]]);
        // A clear move still switches straight away.
        let jump = tones(&[&[0.55], &[0.70], &[0.50]]);
        assert_eq!(levels_of(&quantize(&jump, &dark, false)), [vec![2], vec![3], vec![2]]);
    }

    #[test]
    fn boundaries_move_into_gaps_between_flat_colours() {
        let dark = Theme::builtin("dark").unwrap();
        // Dark levels 3 (.73) and 4 (1) meet at .865. A flat bright colour
        // whose cells scatter across .865 (specks, not a region), and a
        // darker one at .65: one gap at .76.
        let mut row: Vec<f32> = (0..200).map(|i| 0.82 + 0.18 * (i * 7 % 10) as f32 / 9.0).collect();
        row.extend(std::iter::repeat_n(0.65, 100));
        let l = quantize(&tones(&[&row]), &dark, false);
        assert!(l.frames[0].levels[..200].iter().all(|&v| v == 4), "the bright colour stays one level");
        assert!(l.frames[0].levels[200..].iter().all(|&v| v == 3));
    }

    #[test]
    fn a_single_lump_of_tones_keeps_its_detail() {
        let dark = Theme::builtin("dark").unwrap();
        // A gentle gradient around .865 with nothing else: no gap to move to.
        let row: Vec<f32> = (0..300).map(|i| 0.80 + 0.13 * i as f32 / 299.0).collect();
        let l = quantize(&tones(&[&row]), &dark, false);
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
        let l = quantize(&a, &dark, true);
        assert_eq!(l.frames.len(), 1, "a static picture stays static");
        let threes = l.frames[0].levels.iter().filter(|&&v| v == 3).count();
        assert!(l.frames[0].levels.iter().all(|&v| v == 2 || v == 3));
        assert_eq!(threes, 8);
    }

    #[test]
    fn defaults_match_github() {
        let g = Geometry::default();
        assert_eq!((g.cell, g.gap, g.radius, g.border), (10.0, 3.0, 2.0, 1.0));
        assert_eq!(g.pitch(), 13.0);
    }

    #[test]
    fn github_geometry() {
        let r = Rasterizer::new(53, 7, &Geometry::default(), 1, 1);
        // 53 columns of 10px cells with 3px gaps.
        assert_eq!((r.width, r.height), (53 * 13 - 3, 7 * 13 - 3));
        // Corners are cut, edges are border, the middle is fill.
        assert_eq!(r.tile[0], 0);
        assert_eq!(r.tile[5], 2);
        assert_eq!(r.tile[5 * 10 + 5], 1);
    }

    #[test]
    fn patches_cover_only_changes() {
        let mut r = Rasterizer::new(3, 2, &Geometry::default(), 1, 2);
        let first = r.next(&[0; 6]).unwrap();
        assert_eq!((first.width, first.height), (r.width, r.height));
        assert!(r.next(&[0; 6]).is_none());
        let p = r.next(&[0, 0, 0, 0, 3, 0]).unwrap();
        // Cell (1, 1) is at x=13, y=13; aligned down to even.
        assert_eq!((p.x, p.y, p.width, p.height), (12, 12, 11, 11));
        assert!(p.pixels.contains(&(1 + 3)));
        assert!(!p.pixels.contains(&1));
    }
}
