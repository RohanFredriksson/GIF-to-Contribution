//! Output encoders: animated SVG, GIF and WebP, and automatic format choice.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::io::Write as _;

use anyhow::Result;

use crate::clip::{Animation, integer_delays};
use crate::render::{Geometry, Rasterizer, level_frames, palette};
use crate::theme::{Theme, hex};

#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum Format {
    /// SVG unless it would be too large, then WebP.
    Auto,
    /// Animated SVG (CSS keyframes). Vector, sharp at any zoom, usually smallest.
    Svg,
    /// Animated lossless WebP.
    Webp,
    /// Animated GIF. Largest, but plays everywhere.
    Gif,
}

impl Format {
    pub fn extension(self) -> &'static str {
        match self {
            Format::Auto | Format::Svg => "svg",
            Format::Webp => "webp",
            Format::Gif => "gif",
        }
    }

    pub fn from_extension(ext: &str) -> Option<Format> {
        match ext.to_ascii_lowercase().as_str() {
            "svg" => Some(Format::Svg),
            "webp" => Some(Format::Webp),
            "gif" => Some(Format::Gif),
            _ => None,
        }
    }
}

/// Browsers play GIF and WebP frames shorter than 20ms at 100ms, so raster
/// formats never go below this.
const MIN_RASTER_FRAME_MS: f64 = 20.0;

pub struct Options {
    pub geometry: Geometry,
    /// Pixel density for raster output (2 = sharp on high-DPI screens).
    pub scale: u32,
}

pub fn encode(format: Format, anim: &Animation, theme: &Theme, opts: &Options) -> Result<Vec<u8>> {
    match format {
        Format::Auto | Format::Svg => Ok(svg(anim, theme, &opts.geometry).into_bytes()),
        Format::Gif => gif(anim, theme, opts),
        Format::Webp => webp(anim, theme, opts),
    }
}

/// Above either limit, `auto` picks WebP instead of SVG: past this the SVG
/// becomes slow for browsers to load and animate, and WebP compresses better.
pub struct SvgBudget {
    pub gzipped: usize,
    pub raw: usize,
}

pub struct AutoChoice {
    pub format: Format,
    pub svg: Vec<u8>,
    pub svg_gzipped: usize,
}

/// Build the SVG and measure it (GitHub serves SVG gzipped); keep it unless
/// it is over budget.
pub fn choose(anim: &Animation, theme: &Theme, geom: &Geometry, budget: &SvgBudget) -> AutoChoice {
    let svg = svg(anim, theme, geom).into_bytes();
    let svg_gzipped = gzipped_len(&svg);
    let format = if svg_gzipped <= budget.gzipped && svg.len() <= budget.raw { Format::Svg } else { Format::Webp };
    AutoChoice { format, svg, svg_gzipped }
}

pub fn gzipped_len(data: &[u8]) -> usize {
    let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    enc.write_all(data).expect("writing to memory");
    enc.finish().expect("writing to memory").len()
}

// ---------------------------------------------------------------------------
// SVG

/// Animated SVG: one `<rect>` per cell, coloured by a CSS `step-end` keyframe
/// animation. Cells with the same colour timeline share one animation; cells
/// that never change are not animated. GitHub shows SVGs in READMEs as `<img>`,
/// where CSS animation works but scripts do not, so this needs no JavaScript.
pub fn svg(anim: &Animation, theme: &Theme, geom: &Geometry) -> String {
    let frames = level_frames(anim, theme);
    let cells = (anim.cols * anim.rows) as usize;
    let total_ms: f64 = frames.iter().map(|f| f.duration_ms).sum();

    // Start time of each frame as a percentage of the loop.
    let mut starts = Vec::with_capacity(frames.len());
    let mut t = 0.0;
    for f in &frames {
        starts.push(t / total_ms * 100.0);
        t += f.duration_ms;
    }

    // Each cell's timeline as (frame index, level) at every change.
    let mut classes: HashMap<Vec<(u32, u8)>, usize> = HashMap::new();
    let mut order: Vec<Vec<(u32, u8)>> = Vec::new();
    let mut cell_class = Vec::with_capacity(cells);
    for i in 0..cells {
        let mut changes: Vec<(u32, u8)> = Vec::new();
        for (fi, f) in frames.iter().enumerate() {
            let l = f.levels[i];
            if changes.last().is_none_or(|&(_, last)| last != l) {
                changes.push((fi as u32, l));
            }
        }
        let id = *classes.entry(changes.clone()).or_insert_with(|| {
            order.push(changes);
            order.len() - 1
        });
        cell_class.push(id);
    }

    let (w, h) = geom.size(anim.cols, anim.rows);
    let mut s = String::with_capacity(cells * 60 + order.len() * 80);
    let _ = write!(
        s,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 {w} {h}"><style>"#,
        w = num(w),
        h = num(h)
    );
    for (id, changes) in order.iter().enumerate() {
        let first = theme.levels[changes[0].1 as usize];
        if changes.len() == 1 {
            let _ = write!(s, ".{}{{fill:{}}}", class_name(id), hex(first));
            continue;
        }
        let _ = write!(s, "@keyframes {}{{", class_name(id));
        for &(fi, l) in changes {
            let _ = write!(s, "{}%{{fill:{}}}", num(starts[fi as usize]), hex(theme.levels[l as usize]));
        }
        let _ = write!(
            s,
            "}}.{c}{{fill:{f};animation:{c} {d}ms step-end infinite}}",
            c = class_name(id),
            f = hex(first),
            d = total_ms.round()
        );
    }
    s.push_str("</style>");

    // The outline is a stroke centred on a rect inset by half its width, so it
    // lands exactly inside the cell like GitHub's `outline-offset: -1px`.
    let o = geom.outline;
    let _ = write!(
        s,
        r#"<g stroke="{}" stroke-opacity="{}" stroke-width="{}">"#,
        hex([theme.border[0], theme.border[1], theme.border[2]]),
        num(theme.border[3] as f64 / 255.0),
        num(o)
    );
    let size = num(geom.cell - o);
    let rx = num((geom.radius - o / 2.0).max(0.0));
    let pitch = geom.pitch();
    for (i, id) in cell_class.iter().enumerate() {
        let (c, r) = (i as u32 % anim.cols, i as u32 / anim.cols);
        let _ = write!(
            s,
            r#"<rect x="{}" y="{}" width="{size}" height="{size}" rx="{rx}" class="{}"/>"#,
            num(c as f64 * pitch + o / 2.0),
            num(r as f64 * pitch + o / 2.0),
            class_name(*id)
        );
    }
    s.push_str("</g></svg>\n");
    s
}

/// Short CSS identifier: a letter followed by base-36 digits.
fn class_name(mut id: usize) -> String {
    const DIGITS: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let mut out = vec![b'c'];
    let start = out.len();
    loop {
        out.push(DIGITS[id % 36]);
        id /= 36;
        if id == 0 {
            break;
        }
    }
    out[start..].reverse();
    String::from_utf8(out).unwrap()
}

/// Compact number formatting: at most 3 decimals, no trailing zeros.
fn num(v: f64) -> String {
    let s = format!("{v:.3}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    match s {
        "" | "-0" => "0".into(),
        _ => s.strip_prefix("0.").map_or_else(|| s.to_string(), |rest| format!(".{rest}")),
    }
}

// ---------------------------------------------------------------------------
// GIF

/// Animated GIF with a fixed 11-colour palette. Each frame stores only the
/// bounding box of the cells that changed; everything else in that box is the
/// transparent index, which (with "keep" disposal) leaves the previous frame
/// showing through.
pub fn gif(anim: &Animation, theme: &Theme, opts: &Options) -> Result<Vec<u8>> {
    let frames = level_frames(anim, theme);
    let mut raster = Rasterizer::new(anim, &opts.geometry, opts.scale, 1);
    let mut pal: Vec<u8> = palette(theme).into_iter().flatten().collect();
    pal.resize(16 * 3, 0); // 16 entries -> 4-bit codes

    let mut out = Vec::new();
    {
        let mut enc = gif::Encoder::new(&mut out, raster.width as u16, raster.height as u16, &pal)?;
        enc.set_repeat(gif::Repeat::Infinite)?;
        let durations: Vec<f64> = frames.iter().map(|f| f.duration_ms.max(MIN_RASTER_FRAME_MS)).collect();
        let delays = integer_delays(&durations, 10.0, (MIN_RASTER_FRAME_MS / 10.0) as u32);
        for (f, delay) in frames.iter().zip(delays) {
            let Some(patch) = raster.next(&f.levels) else { continue };
            let frame = gif::Frame {
                left: patch.x as u16,
                top: patch.y as u16,
                width: patch.width as u16,
                height: patch.height as u16,
                delay: delay.min(u16::MAX as u32) as u16,
                dispose: gif::DisposalMethod::Keep,
                transparent: Some(0),
                buffer: patch.pixels.into(),
                ..gif::Frame::default()
            };
            enc.write_frame(&frame)?;
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// WebP

/// Animated lossless WebP.
pub fn webp(anim: &Animation, theme: &Theme, opts: &Options) -> Result<Vec<u8>> {
    #[cfg(feature = "libwebp")]
    return webp_libwebp(anim, theme, opts);
    #[cfg(not(feature = "libwebp"))]
    return webp_pure(anim, theme, opts);
}

fn raster_delays_ms(frames: &[crate::render::LevelFrame]) -> Vec<u32> {
    let durations: Vec<f64> = frames.iter().map(|f| f.duration_ms.max(MIN_RASTER_FRAME_MS)).collect();
    integer_delays(&durations, 1.0, MIN_RASTER_FRAME_MS as u32)
}

/// libwebp's animation encoder, which picks the best sub-rectangle, blending
/// and palette packing for each frame itself.
#[cfg(feature = "libwebp")]
fn webp_libwebp(anim: &Animation, theme: &Theme, opts: &Options) -> Result<Vec<u8>> {
    use webp_animation::{Encoder, EncoderOptions, EncodingConfig};

    let frames = level_frames(anim, theme);
    let mut raster = Rasterizer::new(anim, &opts.geometry, opts.scale, 1);
    let colors = palette(theme);
    let (w, h) = (raster.width, raster.height);
    let options = EncoderOptions {
        // Lossless "quality" is compression effort; the output is identical.
        encoding_config: Some(EncodingConfig { quality: 75.0, ..EncodingConfig::default() }),
        ..EncoderOptions::default()
    };
    let mut enc = Encoder::new_with_options((w, h), options).map_err(|e| anyhow::anyhow!("libwebp: {e:?}"))?;
    let mut canvas = vec![0u8; (w * h * 4) as usize];
    let mut timestamp = 0i32;
    for (f, delay) in frames.iter().zip(raster_delays_ms(&frames)) {
        let Some(patch) = raster.next(&f.levels) else { continue };
        for y in 0..patch.height {
            for x in 0..patch.width {
                let p = patch.pixels[(y * patch.width + x) as usize];
                if p != 0 {
                    let c = colors[p as usize];
                    let i = (((patch.y + y) * w + patch.x + x) * 4) as usize;
                    canvas[i..i + 4].copy_from_slice(&[c[0], c[1], c[2], 255]);
                }
            }
        }
        enc.add_frame(&canvas, timestamp).map_err(|e| anyhow::anyhow!("libwebp: {e:?}"))?;
        timestamp += delay as i32;
    }
    let data = enc.finalize(timestamp).map_err(|e| anyhow::anyhow!("libwebp: {e:?}"))?;
    Ok(data.to_vec())
}

/// Pure-Rust fallback. Like the GIF, each frame is only the changed region,
/// alpha-blended over the previous frame. The frames are compressed with the
/// `image-webp` encoder and wrapped in the animation container here.
#[cfg_attr(feature = "libwebp", allow(dead_code))]
fn webp_pure(anim: &Animation, theme: &Theme, opts: &Options) -> Result<Vec<u8>> {
    let frames = level_frames(anim, theme);
    // WebP frame offsets are stored divided by two.
    let mut raster = Rasterizer::new(anim, &opts.geometry, opts.scale, 2);
    let colors = palette(theme);
    let delays = raster_delays_ms(&frames);

    let mut body = Vec::new();
    // VP8X: animation + alpha flags, canvas size.
    let mut vp8x = vec![0b0001_0010, 0, 0, 0];
    vp8x.extend(&u24(raster.width - 1));
    vp8x.extend(&u24(raster.height - 1));
    chunk(&mut body, b"VP8X", &vp8x);
    // ANIM: transparent background, loop forever.
    chunk(&mut body, b"ANIM", &[0, 0, 0, 0, 0, 0]);

    for (f, delay) in frames.iter().zip(delays) {
        let Some(patch) = raster.next(&f.levels) else { continue };
        let mut rgba = Vec::with_capacity(patch.pixels.len() * 4);
        for &p in &patch.pixels {
            if p == 0 {
                rgba.extend([0, 0, 0, 0]);
            } else {
                let c = colors[p as usize];
                rgba.extend([c[0], c[1], c[2], 255]);
            }
        }
        let mut still = Vec::new();
        image_webp::WebPEncoder::new(&mut still).encode(
            &rgba,
            patch.width,
            patch.height,
            image_webp::ColorType::Rgba8,
        )?;
        // A simple-format WebP is RIFF header (12 bytes) + one VP8L chunk.
        let vp8l = &still[12..];

        let mut anmf = Vec::with_capacity(16 + vp8l.len());
        anmf.extend(&u24(patch.x / 2));
        anmf.extend(&u24(patch.y / 2));
        anmf.extend(&u24(patch.width - 1));
        anmf.extend(&u24(patch.height - 1));
        anmf.extend(&u24(delay.min(0xFF_FFFF)));
        anmf.push(0); // alpha-blend, no disposal
        anmf.extend(vp8l);
        chunk(&mut body, b"ANMF", &anmf);
    }

    let mut out = Vec::with_capacity(body.len() + 12);
    out.extend(b"RIFF");
    out.extend(&(body.len() as u32 + 4).to_le_bytes());
    out.extend(b"WEBP");
    out.extend(body);
    Ok(out)
}

fn u24(v: u32) -> [u8; 3] {
    let b = v.to_le_bytes();
    [b[0], b[1], b[2]]
}

fn chunk(out: &mut Vec<u8>, id: &[u8; 4], data: &[u8]) {
    out.extend(id);
    out.extend(&(data.len() as u32).to_le_bytes());
    out.extend(data);
    if data.len() % 2 == 1 {
        out.push(0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clip::Frame;
    use image::AnimationDecoder;

    /// A 4x3 animation: a bright cell moving along the top row, 3 frames.
    fn sample() -> Animation {
        let frame = |lit: usize, ms| {
            let mut bins = vec![0; 12];
            bins[lit] = 4;
            Frame { bins, duration_ms: ms }
        };
        Animation { cols: 4, rows: 3, frames: vec![frame(0, 100.0), frame(1, 50.0), frame(2, 1000.0 / 30.0)] }
    }

    fn opts() -> Options {
        Options { geometry: Geometry::default(), scale: 1 }
    }

    #[test]
    fn svg_structure() {
        let theme = Theme::builtin("dark").unwrap();
        let s = svg(&sample(), &theme, &Geometry::default());
        assert!(s.starts_with(r#"<svg xmlns="http://www.w3.org/2000/svg" width="49" height="36""#));
        assert_eq!(s.matches("<rect").count(), 12);
        // Cells 0-2 each have their own timeline; the other 9 share one static class.
        assert_eq!(s.matches("@keyframes").count(), 3);
        assert!(s.contains("animation:c0 183ms step-end infinite"));
        assert!(s.contains("0%{fill:#56d364}54.545%{fill:#151b23}"));
        assert!(s.contains(".c3{fill:#151b23}"));
    }

    #[test]
    fn number_format() {
        assert_eq!(num(0.0), "0");
        assert_eq!(num(0.5), ".5");
        assert_eq!(num(54.54545), "54.545");
        assert_eq!(num(13.0), "13");
        assert_eq!(class_name(0), "c0");
        assert_eq!(class_name(36), "c10");
    }

    #[test]
    fn gif_decodes_to_same_frames() {
        let theme = Theme::builtin("light").unwrap();
        let data = gif(&sample(), &theme, &opts()).unwrap();
        let dec = image::codecs::gif::GifDecoder::new(std::io::Cursor::new(data)).unwrap();
        let frames = dec.into_frames().collect_frames().unwrap();
        assert_eq!(frames.len(), 3);
        assert_eq!(frames[0].buffer().dimensions(), (49, 36));
        let delays: Vec<_> = frames.iter().map(|f| f.delay().numer_denom_ms()).map(|(n, d)| n / d).collect();
        assert_eq!(delays, [100, 50, 30]);
        // Brightest light-theme colour is level 0; the lit cell's centre is that.
        let lit = theme.levels[0];
        assert_eq!(frames[1].buffer().get_pixel(13 + 5, 5).0, [lit[0], lit[1], lit[2], 255]);
        // Cell 0 went back to the dark level.
        let dark = theme.levels[4];
        assert_eq!(frames[1].buffer().get_pixel(5, 5).0, [dark[0], dark[1], dark[2], 255]);
        // Gaps stay transparent.
        assert_eq!(frames[2].buffer().get_pixel(11, 5).0[3], 0);
    }

    #[test]
    fn webp_decodes_to_same_frames() {
        check_webp(webp);
        check_webp(webp_pure);
    }

    fn check_webp(encoder: fn(&Animation, &Theme, &Options) -> Result<Vec<u8>>) {
        let theme = Theme::builtin("dark").unwrap();
        let data = encoder(&sample(), &theme, &opts()).unwrap();
        let dec = image::codecs::webp::WebPDecoder::new(std::io::Cursor::new(data)).unwrap();
        assert!(dec.has_animation());
        let frames = dec.into_frames().collect_frames().unwrap();
        assert_eq!(frames.len(), 3);
        let bright = theme.levels[4];
        let off = theme.levels[0];
        let px = |f: usize, x, y| frames[f].buffer().get_pixel(x, y).0;
        assert_eq!(px(2, 26 + 5, 5), [bright[0], bright[1], bright[2], 255]);
        assert_eq!(px(2, 5, 5), [off[0], off[1], off[2], 255]);
        assert_eq!(px(2, 11, 5)[3], 0);
        let delays: Vec<_> = frames.iter().map(|f| f.delay().numer_denom_ms()).map(|(n, d)| n / d).collect();
        assert_eq!(delays, [100, 50, 33]);
    }

    #[test]
    fn auto_falls_back_when_over_budget() {
        let theme = Theme::builtin("dark").unwrap();
        let g = Geometry::default();
        let roomy = SvgBudget { gzipped: 1 << 20, raw: 1 << 24 };
        assert_eq!(choose(&sample(), &theme, &g, &roomy).format, Format::Svg);
        let tight = SvgBudget { gzipped: 10, raw: 1 << 24 };
        assert_eq!(choose(&sample(), &theme, &g, &tight).format, Format::Webp);
    }
}
