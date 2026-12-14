//! Cell geometry and the raster renderer shared by the GIF and WebP encoders.

use crate::clip::{Animation, TRANSPARENT};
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

/// Map a brightness bin to a theme level.
pub fn level_lut(theme: &Theme) -> impl Fn(u8) -> u8 {
    let order = theme.brightness_order();
    move |bin| if bin == TRANSPARENT { 0 } else { order[bin as usize] }
}

/// A frame mapped to one theme: a level (0-4) per cell.
pub struct LevelFrame {
    pub levels: Vec<u8>,
    pub duration_ms: f64,
}

/// Map an animation to a theme's levels, merging frames that end up identical.
pub fn level_frames(anim: &Animation, theme: &Theme) -> Vec<LevelFrame> {
    let lut = level_lut(theme);
    let mut out: Vec<LevelFrame> = Vec::with_capacity(anim.frames.len());
    for f in &anim.frames {
        let levels: Vec<u8> = f.bins.iter().map(|&b| lut(b)).collect();
        match out.last_mut() {
            Some(prev) if prev.levels == levels => prev.duration_ms += f.duration_ms,
            _ => out.push(LevelFrame { levels, duration_ms: f.duration_ms }),
        }
    }
    out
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
    pub fn new(anim: &Animation, geom: &Geometry, scale: u32, align: u32) -> Self {
        let s = scale as f64;
        let cell_px = (geom.cell * s).round().max(1.0) as u32;
        let pitch_px = ((geom.cell + geom.gap) * s).round() as u32;
        let width = pitch_px * anim.cols - (pitch_px - cell_px);
        let height = pitch_px * anim.rows - (pitch_px - cell_px);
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
        Rasterizer { width, height, cell_px, pitch_px, tile, cols: anim.cols, align: align.max(1), prev: None }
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

    fn anim(cols: u32, rows: u32) -> Animation {
        Animation { cols, rows, frames: vec![Frame { bins: vec![0; (cols * rows) as usize], duration_ms: 100.0 }] }
    }

    #[test]
    fn defaults_match_github() {
        let g = Geometry::default();
        assert_eq!((g.cell, g.gap, g.radius, g.border), (10.0, 3.0, 2.0, 1.0));
        assert_eq!(g.pitch(), 13.0);
    }

    #[test]
    fn github_geometry() {
        let r = Rasterizer::new(&anim(53, 7), &Geometry::default(), 1, 1);
        // 53 columns of 10px cells with 3px gaps.
        assert_eq!((r.width, r.height), (53 * 13 - 3, 7 * 13 - 3));
        // Corners are cut, edges are border, the middle is fill.
        assert_eq!(r.tile[0], 0);
        assert_eq!(r.tile[5], 2);
        assert_eq!(r.tile[5 * 10 + 5], 1);
    }

    #[test]
    fn patches_cover_only_changes() {
        let a = anim(3, 2);
        let mut r = Rasterizer::new(&a, &Geometry::default(), 1, 2);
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
