//! Reading input into a [`CellClip`].
//!
//! Two decoders:
//! - **builtin**: pure Rust, no dependencies. Animated GIF, APNG and WebP, plus
//!   still PNG/JPEG images. Uses each frame's own delay.
//! - **ffmpeg**: any format ffmpeg reads (MP4, MOV, WebM, MKV, ...). ffmpeg
//!   decodes, resamples to the frame rate and scales to grid size itself, so
//!   only a few kilobytes per frame are piped back.

use std::io::{BufReader, Cursor, Read};
use std::path::Path;
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};
use image::codecs::{gif::GifDecoder, png::PngDecoder, webp::WebPDecoder};
use image::{AnimationDecoder, Frames, ImageFormat, ImageReader};

use crate::clip::{CellClip, CellFrame, downsample_rgba, grid_size, limit_fps};

#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum Decoder {
    /// Built-in decoder for GIF/PNG/WebP/JPEG, ffmpeg for anything else.
    Auto,
    Builtin,
    Ffmpeg,
}

#[derive(Clone, Debug)]
pub struct DecodeOptions {
    pub cols: u32,
    pub rows: Option<u32>,
    pub max_fps: f64,
    pub start: Option<f64>,
    pub end: Option<f64>,
    pub decoder: Decoder,
}

/// Decode `path`, returning the clip and the name of the decoder used.
pub fn decode(path: &Path, opts: &DecodeOptions) -> Result<(CellClip, &'static str)> {
    if !path.is_file() {
        bail!("input '{}' not found", path.display());
    }
    let data = match opts.decoder {
        Decoder::Ffmpeg => None,
        _ => Some(std::fs::read(path).with_context(|| format!("failed to read '{}'", path.display()))?),
    };
    let builtin_format = data.as_deref().and_then(builtin_format);
    let use_builtin = match opts.decoder {
        Decoder::Builtin => {
            if builtin_format.is_none() {
                bail!("the built-in decoder reads GIF, PNG, WebP and JPEG; use ffmpeg for '{}'", path.display());
            }
            true
        }
        Decoder::Ffmpeg => false,
        Decoder::Auto => builtin_format.is_some(),
    };

    if use_builtin {
        let name = path.display().to_string();
        return Ok((decode_bytes(data.as_deref().unwrap_or_default(), &name, opts)?, "built-in"));
    }
    let clip = {
        if !ffmpeg_available() {
            bail!(
                "'{}' needs ffmpeg to decode, and ffmpeg was not found on PATH.\n\
                 Install it (https://ffmpeg.org/download.html), or convert the video to a GIF first.",
                path.display()
            );
        }
        decode_ffmpeg(path, opts)?
    };
    if clip.frames.is_empty() {
        bail!("no frames decoded from '{}' (check --start/--end)", path.display());
    }
    Ok((clip, "ffmpeg"))
}

/// Whether the built-in decoder reads this data (GIF, PNG, WebP or JPEG).
pub fn is_builtin_format(data: &[u8]) -> bool {
    builtin_format(data).is_some()
}

/// Decode an image or animation held in memory with the built-in decoder,
/// applying `opts` (grid size, frame rate cap, trimming). `name` is used in
/// error messages.
pub fn decode_bytes(data: &[u8], name: &str, opts: &DecodeOptions) -> Result<CellClip> {
    let Some(format) = builtin_format(data) else {
        bail!("'{name}' is not a GIF, PNG, WebP or JPEG image");
    };
    let mut clip = decode_builtin(data, name, format, opts)?;
    if clip.frames.is_empty() {
        bail!("no frames decoded from '{name}'");
    }
    trim(&mut clip, opts.start, opts.end);
    if clip.frames.is_empty() {
        bail!("--start/--end leave no frames");
    }
    Ok(clip)
}

fn builtin_format(data: &[u8]) -> Option<ImageFormat> {
    image::guess_format(data)
        .ok()
        .filter(|f| matches!(f, ImageFormat::Gif | ImageFormat::Png | ImageFormat::WebP | ImageFormat::Jpeg))
}

fn decode_builtin(data: &[u8], name: &str, format: ImageFormat, opts: &DecodeOptions) -> Result<CellClip> {
    let open = || -> Result<Cursor<&[u8]>> { Ok(Cursor::new(data)) };
    let ctx = || format!("failed to decode '{name}'");

    let frames: Option<Frames> = match format {
        ImageFormat::Gif => Some(GifDecoder::new(open()?).with_context(ctx)?.into_frames()),
        ImageFormat::Png => {
            let dec = PngDecoder::new(open()?).with_context(ctx)?;
            if dec.is_apng().with_context(ctx)? { Some(dec.apng().with_context(ctx)?.into_frames()) } else { None }
        }
        ImageFormat::WebP => {
            let dec = WebPDecoder::new(open()?).with_context(ctx)?;
            if dec.has_animation() { Some(dec.into_frames()) } else { None }
        }
        _ => None,
    };

    let mut clip = CellClip::new();
    let mut push = |img: &image::RgbaImage, duration_ms: f64| {
        clip.push_rgba(img.as_raw(), img.width(), img.height(), duration_ms, opts.cols, opts.rows);
    };

    match frames {
        Some(frames) => {
            for frame in frames {
                let frame = frame.with_context(ctx)?;
                let (num, den) = frame.delay().numer_denom_ms();
                let mut ms = num as f64 / den.max(1) as f64;
                // Browsers play GIF delays of 0-10ms at 100ms; match what people see.
                if format == ImageFormat::Gif && ms <= 10.0 {
                    ms = 100.0;
                }
                push(frame.buffer(), ms);
            }
        }
        None => {
            let img = ImageReader::with_format(open()?, format).decode().with_context(ctx)?.to_rgba8();
            push(&img, 1000.0);
        }
    }
    limit_fps(&mut clip, opts.max_fps);
    Ok(clip)
}

fn trim(clip: &mut CellClip, start: Option<f64>, end: Option<f64>) {
    if start.is_none() && end.is_none() {
        return;
    }
    let (s, e) = (start.unwrap_or(0.0) * 1000.0, end.map_or(f64::INFINITY, |e| e * 1000.0));
    let mut t = 0.0;
    let mut kept = Vec::new();
    for mut f in std::mem::take(&mut clip.frames) {
        let (fs, fe) = (t, t + f.duration_ms);
        t = fe;
        let d = fe.min(e) - fs.max(s);
        if d > 1e-6 {
            f.duration_ms = d;
            kept.push(f);
        }
    }
    clip.frames = kept;
}

pub fn ffmpeg_available() -> bool {
    Command::new("ffmpeg")
        .arg("-version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

struct Probe {
    width: u32,
    height: u32,
    fps: Option<f64>,
    /// Whether the pixel format can hold transparency.
    alpha: bool,
}

/// Whether an ffmpeg pixel format name has an alpha channel (or, for `pal8`
/// as used by GIF, may have transparent palette entries).
fn has_alpha(pix_fmt: &str) -> bool {
    pix_fmt == "pal8"
        || ["yuva", "gbrap", "ya8", "ya16"].iter().any(|p| pix_fmt.starts_with(p))
        || ["rgba", "bgra", "argb", "abgr"].iter().any(|p| pix_fmt.contains(p))
}

fn probe(path: &Path) -> Result<Probe> {
    let out = Command::new("ffprobe")
        .args(["-v", "error", "-select_streams", "v:0", "-show_entries"])
        .arg("stream=width,height,pix_fmt,avg_frame_rate,r_frame_rate,sample_aspect_ratio:stream_tags=rotate:stream_side_data=rotation")
        .args(["-of", "default=nw=1"])
        .arg(path)
        .output()
        .context("failed to run ffprobe (it ships with ffmpeg)")?;
    if !out.status.success() {
        bail!("ffprobe could not read '{}': {}", path.display(), String::from_utf8_lossy(&out.stderr).trim());
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let get = |key: &str| text.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix('=')).map(str::trim);
    let ratio = |s: Option<&str>| -> Option<f64> {
        let (a, b) = s?.split_once(['/', ':'])?;
        let (a, b) = (a.parse::<f64>().ok()?, b.parse::<f64>().ok()?);
        (a > 0.0 && b > 0.0).then_some(a / b)
    };

    let (Some(w), Some(h)) =
        (get("width").and_then(|v| v.parse::<u32>().ok()), get("height").and_then(|v| v.parse::<u32>().ok()))
    else {
        bail!("'{}' has no video stream", path.display());
    };
    let sar = ratio(get("sample_aspect_ratio")).unwrap_or(1.0);
    let mut width = (w as f64 * sar).round() as u32;
    let mut height = h;
    let rotation = get("rotation").or(get("TAG:rotate")).and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0);
    if (rotation.abs() as i64 / 90) % 2 == 1 {
        std::mem::swap(&mut width, &mut height);
    }
    let fps = ratio(get("avg_frame_rate")).or(ratio(get("r_frame_rate")));
    let alpha = get("pix_fmt").is_some_and(has_alpha);
    Ok(Probe { width, height, fps, alpha })
}

/// Pixels per cell (in each direction) that ffmpeg hands over.
const SUBSAMPLE: u32 = 4;

fn decode_ffmpeg(path: &Path, opts: &DecodeOptions) -> Result<CellClip> {
    let info = probe(path)?;
    let (cols, rows) = grid_size(info.width, info.height, opts.cols, opts.rows);
    let fps = info.fps.unwrap_or(30.0).min(opts.max_fps);

    // ffmpeg shrinks frames to 4x the grid in RGBA (keeping transparency);
    // the last step to one value per cell happens here, averaging in linear
    // light, which ffmpeg's scaler does not do. The scaler does not weight
    // by alpha either, so with transparency the colour hidden under clear
    // pixels would bleed into the cells: premultiply first, undo it after.
    // (Only then: the extra full-size RGBA step triples the decode time.)
    let (w, h) = (cols * SUBSAMPLE, rows * SUBSAMPLE);
    let filter = if info.alpha {
        format!("fps={fps},format=rgba,premultiply=inplace=1,scale={w}:{h}:flags=area,unpremultiply=inplace=1")
    } else {
        format!("fps={fps},scale={w}:{h}:flags=area,format=rgba")
    };
    let mut cmd = Command::new("ffmpeg");
    cmd.args(["-v", "error", "-nostdin"]);
    if let Some(start) = opts.start {
        cmd.args(["-ss", &start.to_string()]);
    }
    cmd.arg("-i").arg(path);
    if let Some(end) = opts.end {
        cmd.args(["-t", &(end - opts.start.unwrap_or(0.0)).max(0.0).to_string()]);
    }
    let mut child = cmd
        .args(["-map", "0:v:0", "-an", "-sn", "-vf", &filter, "-f", "rawvideo", "-pix_fmt", "rgba", "-"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("failed to start ffmpeg")?;

    let mut stderr = child.stderr.take().unwrap();
    let errors = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = stderr.read_to_string(&mut s);
        s
    });

    let mut buf = vec![0u8; (w * h * 4) as usize];
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut frames = Vec::new();
    loop {
        match stdout.read_exact(&mut buf) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(e) => return Err(e).context("reading frames from ffmpeg"),
        }
        let c = downsample_rgba(&buf, w, h, cols, rows);
        frames.push(CellFrame { tone: c.tone, luma: c.luma, alpha: c.alpha, duration_ms: 1000.0 / fps });
    }
    let status = child.wait()?;
    let errors = errors.join().unwrap_or_default();
    if !status.success() {
        bail!("ffmpeg failed to decode '{}': {}", path.display(), errors.trim());
    }
    Ok(CellClip { cols, rows, frames })
}
