//! The level grid: the whole video reduced to a few bytes per frame.
//!
//! Decoding produces a [`LumaClip`] (average brightness and coverage per cell).
//! [`quantize`] turns that into an [`Animation`] of brightness bins 0-4, which
//! is theme-independent; each encoder maps bins to a theme's levels at the end.

use crate::theme::LEVELS;

/// Bin for cells that are mostly transparent in the source. Always drawn as
/// level 0 (no contributions), whatever the theme.
///
/// A cell counts as transparent below 25% average opacity rather than 50%, so
/// sources with transparent gaps between shapes (such as contribution-graph
/// GIFs themselves) still read as solid.
pub const TRANSPARENT: u8 = u8::MAX;

#[derive(Clone, Debug)]
pub struct LumaFrame {
    /// Average brightness per cell (0-255), row-major.
    pub luma: Vec<u8>,
    /// Average opacity per cell (0-255).
    pub alpha: Vec<u8>,
    pub duration_ms: f64,
}

#[derive(Clone, Debug)]
pub struct LumaClip {
    pub cols: u32,
    pub rows: u32,
    pub frames: Vec<LumaFrame>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    /// Brightness bin per cell: 0 (darkest) to 4 (brightest), or [`TRANSPARENT`].
    pub bins: Vec<u8>,
    pub duration_ms: f64,
}

#[derive(Clone, Debug)]
pub struct Animation {
    pub cols: u32,
    pub rows: u32,
    pub frames: Vec<Frame>,
}

impl Animation {
    pub fn duration_ms(&self) -> f64 {
        self.frames.iter().map(|f| f.duration_ms).sum()
    }
}

/// How cell brightness is split into the five levels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum Mapping {
    /// Equal brightness ranges (0-51, 52-102, ...). Predictable; best for
    /// high-contrast, black-and-white sources.
    Linear,
    /// Stretch the clip's own brightness range (1st-99th percentile) to full
    /// range first. Good for dim or washed-out footage.
    Stretch,
    /// Put roughly the same number of cells in each level. Shows the most
    /// detail, but changes the overall look.
    Quantile,
}

/// Compute the grid size for a source of `width` x `height` display pixels.
pub fn grid_size(width: u32, height: u32, cols: u32, rows: Option<u32>) -> (u32, u32) {
    let rows = rows.unwrap_or_else(|| ((cols as f64 * height as f64 / width.max(1) as f64).round() as u32).max(1));
    (cols.max(1), rows.max(1))
}

/// Box-filter an RGBA image down to a luma/alpha grid.
pub fn downsample_rgba(rgba: &[u8], width: u32, height: u32, cols: u32, rows: u32) -> (Vec<u8>, Vec<u8>) {
    let (w, h) = (width as usize, height as usize);
    let (cols, rows) = (cols as usize, rows as usize);
    let span = |i: usize, n: usize, len: usize| {
        let start = i * len / n;
        let end = ((i + 1) * len / n).max(start + 1).min(len);
        (start.min(len - 1), end)
    };
    let mut luma = vec![0; cols * rows];
    let mut alpha = vec![0; cols * rows];
    for r in 0..rows {
        let (y0, y1) = span(r, rows, h);
        for c in 0..cols {
            let (x0, x1) = span(c, cols, w);
            // Alpha-weighted mean luma, plus mean alpha.
            let (mut lsum, mut asum) = (0u64, 0u64);
            for y in y0..y1 {
                let row = &rgba[(y * w + x0) * 4..(y * w + x1) * 4];
                for px in row.as_chunks::<4>().0 {
                    let a = px[3] as u64;
                    let l = (299 * px[0] as u64 + 587 * px[1] as u64 + 114 * px[2] as u64) / 1000;
                    lsum += l * a;
                    asum += a;
                }
            }
            let n = ((y1 - y0) * (x1 - x0)) as u64;
            luma[r * cols + c] = lsum.checked_div(asum).unwrap_or(0) as u8;
            alpha[r * cols + c] = (asum / n) as u8;
        }
    }
    (luma, alpha)
}

/// Resample to at most `fps` frames per second, choosing whichever source frame
/// is showing at each tick. Clips that are already slower are left alone.
pub fn limit_fps(clip: &mut LumaClip, fps: f64) {
    let period = 1000.0 / fps;
    if clip.frames.iter().all(|f| f.duration_ms >= period - 1e-6) {
        return;
    }
    let total: f64 = clip.frames.iter().map(|f| f.duration_ms).sum();
    let frames = std::mem::take(&mut clip.frames);
    let (mut idx, mut frame_end, mut t) = (0, frames[0].duration_ms, 0.0);
    while t < total - 1e-6 {
        while t >= frame_end - 1e-6 && idx + 1 < frames.len() {
            idx += 1;
            frame_end += frames[idx].duration_ms;
        }
        let mut f = frames[idx].clone();
        f.duration_ms = period.min(total - t);
        clip.frames.push(f);
        t += period;
    }
}

/// Split brightness into bins and merge consecutive identical frames.
pub fn quantize(clip: &LumaClip, mapping: Mapping, invert: bool) -> Animation {
    let opaque = |f: &LumaFrame, i: usize| f.alpha[i] >= 64;

    let mut hist = [0u64; 256];
    for f in &clip.frames {
        for (i, &l) in f.luma.iter().enumerate() {
            if opaque(f, i) {
                hist[l as usize] += 1;
            }
        }
    }
    let total: u64 = hist.iter().sum();
    let percentile = |p: f64| -> u8 {
        let target = (total as f64 * p).ceil().max(1.0) as u64;
        let mut acc = 0;
        for (v, &n) in hist.iter().enumerate() {
            acc += n;
            if acc >= target {
                return v as u8;
            }
        }
        255
    };

    // Lookup table from luma to bin.
    let lut: [u8; 256] = match mapping {
        Mapping::Linear => std::array::from_fn(|v| (v * LEVELS / 256) as u8),
        Mapping::Stretch => {
            let (lo, hi) = (percentile(0.01) as f64, percentile(0.99) as f64);
            std::array::from_fn(|v| {
                let s = if hi > lo { ((v as f64 - lo) / (hi - lo)).clamp(0.0, 1.0) } else { v as f64 / 255.0 };
                ((s * LEVELS as f64) as usize).min(LEVELS - 1) as u8
            })
        }
        Mapping::Quantile => {
            let t: Vec<u8> = (1..LEVELS).map(|k| percentile(k as f64 / LEVELS as f64)).collect();
            std::array::from_fn(|v| t.iter().filter(|&&t| v as u8 > t).count() as u8)
        }
    };

    let mut frames: Vec<Frame> = Vec::with_capacity(clip.frames.len());
    for f in &clip.frames {
        let bins: Vec<u8> = (0..f.luma.len())
            .map(|i| {
                if !opaque(f, i) {
                    TRANSPARENT
                } else if invert {
                    (LEVELS - 1) as u8 - lut[f.luma[i] as usize]
                } else {
                    lut[f.luma[i] as usize]
                }
            })
            .collect();
        match frames.last_mut() {
            Some(prev) if prev.bins == bins => prev.duration_ms += f.duration_ms,
            _ => frames.push(Frame { bins, duration_ms: f.duration_ms }),
        }
    }
    Animation { cols: clip.cols, rows: clip.rows, frames }
}

/// Integer frame delays in `unit_ms` units that add up to the true running
/// time (rounding error is carried forward), with a floor of `min_units`.
pub fn integer_delays(durations_ms: &[f64], unit_ms: f64, min_units: u32) -> Vec<u32> {
    let (mut acc, mut emitted) = (0.0, 0u64);
    durations_ms
        .iter()
        .map(|d| {
            acc += d;
            let target = (acc / unit_ms).round() as u64;
            let d = target.saturating_sub(emitted).max(min_units as u64) as u32;
            emitted += d as u64;
            d
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clip(lumas: &[&[u8]], ms: f64) -> LumaClip {
        LumaClip {
            cols: lumas[0].len() as u32,
            rows: 1,
            frames: lumas
                .iter()
                .map(|l| LumaFrame { luma: l.to_vec(), alpha: vec![255; l.len()], duration_ms: ms })
                .collect(),
        }
    }

    #[test]
    fn linear_bins_and_invert() {
        let c = clip(&[&[0, 51, 52, 255]], 100.0);
        assert_eq!(quantize(&c, Mapping::Linear, false).frames[0].bins, [0, 0, 1, 4]);
        assert_eq!(quantize(&c, Mapping::Linear, true).frames[0].bins, [4, 4, 3, 0]);
    }

    #[test]
    fn stretch_uses_full_range() {
        let c = clip(&[&[100, 110, 120, 130, 140]], 100.0);
        let bins = &quantize(&c, Mapping::Stretch, false).frames[0].bins;
        assert_eq!(bins.first(), Some(&0));
        assert_eq!(bins.last(), Some(&4));
    }

    #[test]
    fn quantile_with_heavy_ties_keeps_background_empty() {
        let mut l = vec![0u8; 70];
        l.extend((0..30).map(|i| 100 + i as u8 * 5));
        let bins = &quantize(&clip(&[&l], 100.0), Mapping::Quantile, false).frames[0].bins;
        assert!(bins[..70].iter().all(|&b| b == 0));
        assert!(bins[70..].iter().all(|&b| b > 0));
    }

    #[test]
    fn transparent_cells() {
        let mut c = clip(&[&[255, 255, 255]], 100.0);
        c.frames[0].alpha = vec![0, 63, 90];
        assert_eq!(quantize(&c, Mapping::Linear, false).frames[0].bins, [TRANSPARENT, TRANSPARENT, 4]);
    }

    #[test]
    fn identical_frames_merge() {
        let c = clip(&[&[0], &[10], &[200], &[0]], 40.0);
        let a = quantize(&c, Mapping::Linear, false);
        assert_eq!(a.frames.len(), 3);
        assert_eq!(a.frames[0].duration_ms, 80.0);
    }

    #[test]
    fn fps_limit_keeps_running_time() {
        let mut c = clip(&[&[0], &[50], &[100], &[150], &[200], &[250]], 1000.0 / 60.0);
        limit_fps(&mut c, 30.0);
        assert_eq!(c.frames.len(), 3);
        assert_eq!(c.frames.iter().map(|f| f.luma[0]).collect::<Vec<_>>(), [0, 100, 200]);
        let total: f64 = c.frames.iter().map(|f| f.duration_ms).sum();
        assert!((total - 100.0).abs() < 1e-6);
    }

    #[test]
    fn delays_carry_rounding_error() {
        // 33.3ms each in centiseconds: 3, 4, 3 rather than 3, 3, 3 (10% fast).
        assert_eq!(integer_delays(&[1000.0 / 30.0; 3], 10.0, 2), [3, 4, 3]);
        assert_eq!(integer_delays(&[5.0, 100.0], 10.0, 2), [2, 9]);
    }

    #[test]
    fn downsample_averages() {
        // 2x1 image: black and white pixel -> one cell of mid grey.
        let rgba = [0, 0, 0, 255, 255, 255, 255, 255];
        let (l, a) = downsample_rgba(&rgba, 2, 1, 1, 1);
        assert_eq!((l[0], a[0]), (127, 255));
        // Upscaling a 1x1 source still works.
        let (l, _) = downsample_rgba(&rgba[4..], 1, 1, 3, 2);
        assert_eq!(l, [255; 6]);
    }
}
