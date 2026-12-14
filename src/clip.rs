//! The video reduced to one tone per cell per frame.
//!
//! Decoding produces a [`CellClip`]: for each cell, its plain grey value,
//! its perceived lightness (CIE L*, from a linear-light average of the
//! pixels it covers) and its opacity. `mapping::normalize` turns it into an
//! [`Animation`]: one value per cell, as the chosen mapping says.

use std::sync::LazyLock;

/// Tones are stored as integers from 0 (black) to `TONE_MAX` (white).
pub const TONE_MAX: u16 = 10_000;

/// Tone for cells that are mostly transparent in the source. Always drawn as
/// level 0 (no contributions), whatever the theme.
///
/// A cell counts as transparent below 25% average opacity rather than 50%, so
/// sources with transparent gaps between shapes (such as contribution-graph
/// GIFs themselves) still read as solid.
pub const TRANSPARENT: u16 = u16::MAX;
pub(crate) const OPAQUE_ALPHA: u8 = 64;

#[derive(Clone, Debug)]
pub struct CellFrame {
    /// Perceived lightness per cell (0..=TONE_MAX), row-major.
    pub tone: Vec<u16>,
    /// Grey value per cell (0..=TONE_MAX): Rec. 601 luma averaged as stored,
    /// without converting to light first, as the original tool measured it.
    pub luma: Vec<u16>,
    /// Average opacity per cell (0-255).
    pub alpha: Vec<u8>,
    pub duration_ms: f64,
}

#[derive(Clone, Debug)]
pub struct CellClip {
    pub cols: u32,
    pub rows: u32,
    pub frames: Vec<CellFrame>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    /// Normalized value per cell (0..=TONE_MAX), or [`TRANSPARENT`].
    pub tones: Vec<u16>,
    pub duration_ms: f64,
}

#[derive(Clone, Debug)]
pub struct Animation {
    pub cols: u32,
    pub rows: u32,
    pub frames: Vec<Frame>,
}

impl CellClip {
    /// An empty clip; its grid size is set by the first frame pushed.
    pub fn new() -> Self {
        CellClip { cols: 0, rows: 0, frames: Vec::new() }
    }

    /// Add an RGBA frame (`width` x `height`), reducing it to cells right
    /// away. The first frame sets the grid size from `cols` and `rows` (None
    /// keeps the frame's aspect ratio); later frames are fitted to it.
    pub fn push_rgba(&mut self, rgba: &[u8], width: u32, height: u32, duration_ms: f64, cols: u32, rows: Option<u32>) {
        if self.frames.is_empty() {
            (self.cols, self.rows) = grid_size(width, height, cols, rows);
        }
        let c = downsample_rgba(rgba, width, height, self.cols, self.rows);
        self.frames.push(CellFrame { tone: c.tone, luma: c.luma, alpha: c.alpha, duration_ms });
    }

    pub fn duration_ms(&self) -> f64 {
        self.frames.iter().map(|f| f.duration_ms).sum()
    }
}

impl Default for CellClip {
    fn default() -> Self {
        Self::new()
    }
}

impl Animation {
    pub fn duration_ms(&self) -> f64 {
        self.frames.iter().map(|f| f.duration_ms).sum()
    }
}

/// Compute the grid size for a source of `width` x `height` display pixels.
pub fn grid_size(width: u32, height: u32, cols: u32, rows: Option<u32>) -> (u32, u32) {
    let rows = rows.unwrap_or_else(|| ((cols as f64 * height as f64 / width.max(1) as f64).round() as u32).max(1));
    (cols.max(1), rows.max(1))
}

static SRGB_TO_LINEAR: LazyLock<[f32; 256]> = LazyLock::new(|| {
    std::array::from_fn(|i| {
        let c = i as f32 / 255.0;
        if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    })
});

/// CIE L* of a relative luminance, as a tone (0..=TONE_MAX).
pub fn tone_of_luminance(y: f32) -> u16 {
    let l = if y > 216.0 / 24389.0 { 116.0 * y.cbrt() - 16.0 } else { y * 24389.0 / 27.0 };
    (l / 100.0 * TONE_MAX as f32).round().clamp(0.0, TONE_MAX as f32) as u16
}

/// Relative luminance (Rec. 709) of an sRGB colour.
pub fn luminance(rgb: [u8; 3]) -> f32 {
    let lin = &*SRGB_TO_LINEAR;
    0.2126 * lin[rgb[0] as usize] + 0.7152 * lin[rgb[1] as usize] + 0.0722 * lin[rgb[2] as usize]
}

/// Per-cell values from [`downsample_rgba`].
pub struct Cells {
    pub tone: Vec<u16>,
    pub luma: Vec<u16>,
    pub alpha: Vec<u8>,
}

/// Average an RGBA image down to a grid of cells, weighting pixels by
/// opacity. Gives each cell's lightness (averaged as light, in linear space,
/// so a cell half black and half white looks the grey it should), its grey
/// value (averaged as stored, as the original tool did) and its opacity.
pub fn downsample_rgba(rgba: &[u8], width: u32, height: u32, cols: u32, rows: u32) -> Cells {
    let (w, cols, rows) = (width as usize, cols as usize, rows as usize);
    // Area weights: each cell covers an exact fractional span of source
    // pixels, and pixels on its edges count for the part inside it (like
    // OpenCV's INTER_AREA, which the Python version used).
    let spans = |n: usize, len: u32| -> Vec<Vec<(usize, f32)>> {
        let step = len as f64 / n as f64;
        (0..n)
            .map(|i| {
                let (a, b) = (i as f64 * step, (i + 1) as f64 * step);
                (a.floor() as usize..(b.ceil() as usize).min(len as usize))
                    .map(|p| (p, ((p + 1) as f64).min(b) - (p as f64).max(a)))
                    .filter(|&(_, wt)| wt > 1e-9)
                    .map(|(p, wt)| (p, wt as f32))
                    .collect()
            })
            .collect()
    };
    let (xs, ys) = (spans(cols, width), spans(rows, height));
    let mut tone = vec![0; cols * rows];
    let mut luma = vec![0; cols * rows];
    let mut alpha = vec![0; cols * rows];
    for (r, ys) in ys.iter().enumerate() {
        for (c, xs) in xs.iter().enumerate() {
            let (mut ysum, mut gsum, mut asum, mut area) = (0f32, 0f32, 0f32, 0f32);
            for &(y, wy) in ys {
                for &(x, wx) in xs {
                    let px = &rgba[(y * w + x) * 4..][..4];
                    let wt = wx * wy;
                    area += wt;
                    let a = px[3] as f32 * wt;
                    if a > 0.0 {
                        ysum += luminance([px[0], px[1], px[2]]) * a;
                        gsum += (0.299 * px[0] as f32 + 0.587 * px[1] as f32 + 0.114 * px[2] as f32) * a;
                        asum += a;
                    }
                }
            }
            let i = r * cols + c;
            if asum > 0.0 {
                tone[i] = tone_of_luminance(ysum / asum);
                luma[i] = (gsum / asum / 255.0 * TONE_MAX as f32).round().min(TONE_MAX as f32) as u16;
            }
            alpha[i] = (asum / area + 1e-3).min(255.0) as u8;
        }
    }
    Cells { tone, luma, alpha }
}

/// Resample to at most `fps` frames per second, choosing whichever source frame
/// is showing at each tick. Clips that are already slower are left alone.
pub fn limit_fps(clip: &mut CellClip, fps: f64) {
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

    #[test]
    fn lightness_scale() {
        assert_eq!(tone_of_luminance(0.0), 0);
        assert_eq!(tone_of_luminance(1.0), TONE_MAX);
        // 18% grey is L* 50 (mid-grey to the eye).
        assert!((tone_of_luminance(0.18) as i32 - 4947).abs() < 5);
        assert!((luminance([255, 255, 255]) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn mixed_cells_average_as_light() {
        // Half black, half white: luminance 0.5, which looks like L* 76, not 50.
        // The classic grey value is the plain average: 50%.
        let rgba = [0, 0, 0, 255, 255, 255, 255, 255];
        let c = downsample_rgba(&rgba, 2, 1, 1, 1);
        assert_eq!(c.alpha[0], 255);
        assert!((c.tone[0] as i32 - 7607).abs() < 5, "{}", c.tone[0]);
        assert_eq!(c.luma[0], 5000);
        // Transparent pixels do not darken the cell, only lower its opacity.
        let rgba = [0, 0, 0, 0, 255, 255, 255, 255];
        let c = downsample_rgba(&rgba, 2, 1, 1, 1);
        assert_eq!((c.tone[0], c.luma[0], c.alpha[0]), (TONE_MAX, TONE_MAX, 127));
        // Upscaling a 1x1 source still works.
        let c = downsample_rgba(&rgba[4..], 1, 1, 3, 2);
        assert_eq!(c.tone, [TONE_MAX; 6]);
    }

    #[test]
    fn fps_limit_keeps_running_time() {
        let mut c = clip(&[&[0], &[50], &[100], &[150], &[200], &[250]], 1000.0 / 60.0);
        limit_fps(&mut c, 30.0);
        assert_eq!(c.frames.len(), 3);
        assert_eq!(c.frames.iter().map(|f| f.tone[0]).collect::<Vec<_>>(), [0, 100, 200]);
        let total: f64 = c.frames.iter().map(|f| f.duration_ms).sum();
        assert!((total - 100.0).abs() < 1e-6);
    }

    #[test]
    fn delays_carry_rounding_error() {
        // 33.3ms each in centiseconds: 3, 4, 3 rather than 3, 3, 3 (10% fast).
        assert_eq!(integer_delays(&[1000.0 / 30.0; 3], 10.0, 2), [3, 4, 3]);
        assert_eq!(integer_delays(&[5.0, 100.0], 10.0, 2), [2, 9]);
    }
}
