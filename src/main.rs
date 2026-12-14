use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

use anyhow::{Result, bail};
use clap::Parser;

use gif_to_contribution::encode::{self, Format, Options, SvgBudget};
use gif_to_contribution::mapping::{Mapping, Preset, normalize, quantize};
use gif_to_contribution::render::{Geometry, Levels};
use gif_to_contribution::source::{self, DecodeOptions, Decoder};
use gif_to_contribution::theme::Theme;

/// Turn a video or GIF into an animation that looks like a GitHub contribution graph.
///
/// By default this writes a light and a dark version as animated SVG, plus the
/// Markdown to show the right one in your README.
#[derive(Parser, Debug)]
#[command(version, after_help = AFTER_HELP)]
struct Cli {
    /// Input video or animation. GIF, APNG, WebP, PNG and JPEG are read
    /// directly; anything else (MP4, MOV, WebM, ...) needs ffmpeg installed.
    input: PathBuf,

    /// Output file. With an extension (.svg, .webp, .gif) that format is used.
    /// With several themes the theme name is added: contribution-dark.svg.
    #[arg(short, long, default_value = "contribution")]
    output: PathBuf,

    /// Output format. `auto` writes SVG unless it would be larger than
    /// --svg-budget, then WebP.
    #[arg(short, long, value_enum)]
    format: Option<Format>,

    /// Themes to render, comma-separated: light, dark, halloween-light,
    /// halloween-dark, winter-light, winter-dark; or a pair: github,
    /// halloween, winter.
    #[arg(short, long, value_delimiter = ',', default_value = "github")]
    theme: Vec<String>,

    /// Custom colours instead of a theme: five colours for levels 0-4, and
    /// optionally a sixth for the cell border, e.g.
    /// "#eff2f5,#aceebb,#4ac26b,#2da44e,#116329".
    #[arg(long, conflicts_with = "theme")]
    colors: Option<String>,

    /// Number of columns. GitHub's graph is 53 weeks wide.
    #[arg(long, default_value_t = 53, value_parser = clap::value_parser!(u32).range(1..=1000))]
    cols: u32,

    /// Number of rows. Default: whatever keeps the input's aspect ratio.
    /// Use 7 for a real contribution-graph strip.
    #[arg(long, value_parser = clap::value_parser!(u32).range(1..=1000))]
    rows: Option<u32>,

    /// Maximum frame rate. Faster input is resampled; browsers cannot show GIF
    /// or WebP frames faster than 50 fps.
    #[arg(long, default_value_t = 50.0)]
    fps: f64,

    /// Start time in seconds.
    #[arg(long)]
    start: Option<f64>,

    /// End time in seconds.
    #[arg(long)]
    end: Option<f64>,

    /// How the video's brightness is fitted to the five contribution levels.
    #[arg(long, value_enum, default_value_t = Preset::Classic)]
    mapping: Preset,

    /// Swap bright and dark: bright areas become empty cells.
    #[arg(long)]
    invert: bool,

    /// Draw in-between shades as a fixed pattern of the two nearest levels.
    /// Smoother gradients, but a busier, less graph-like look.
    #[arg(long)]
    dither: bool,

    /// Pixel density for GIF and WebP output (2 for sharp high-DPI output).
    #[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u32).range(1..=8))]
    scale: u32,

    /// Largest gzipped SVG, in KiB, that `--format auto` will keep before
    /// switching to WebP.
    #[arg(long, default_value_t = 1024)]
    svg_budget: usize,

    /// Which decoder reads the input.
    #[arg(long, value_enum, default_value_t = Decoder::Auto)]
    decoder: Decoder,

    /// Cell size in pixels.
    #[arg(long, default_value_t = 10.0, help_heading = "Geometry")]
    cell: f64,

    /// Space between cells in pixels.
    #[arg(long, default_value_t = 3.0, help_heading = "Geometry")]
    gap: f64,

    /// Cell corner radius in pixels.
    #[arg(long, default_value_t = 2.0, help_heading = "Geometry")]
    radius: f64,
}

const AFTER_HELP: &str = "Examples:
  gif-to-contribution clip.mp4
  gif-to-contribution clip.gif -t halloween -o assets/spooky
  gif-to-contribution clip.mp4 -t dark -o graph.webp --start 2 --end 8";

/// SVGs bigger than this are slow for browsers regardless of compression.
const SVG_RAW_LIMIT: usize = 8 << 20;

fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e:#}");
            ExitCode::FAILURE
        }
    }
}

fn run(cli: Cli) -> Result<()> {
    if !(cli.fps > 0.0 && cli.fps.is_finite()) {
        bail!("--fps must be positive");
    }
    if let (Some(s), Some(e)) = (cli.start, cli.end)
        && e <= s
    {
        bail!("--end must be after --start");
    }
    if cli.cell <= 0.0 || cli.gap < 0.0 || cli.radius < 0.0 {
        bail!("--cell must be positive and --gap/--radius not negative");
    }

    let themes = match &cli.colors {
        Some(spec) => vec![Theme::custom(spec)?],
        None => {
            let mut themes: Vec<Theme> = Vec::new();
            for name in &cli.theme {
                for t in Theme::resolve(name)? {
                    if !themes.iter().any(|x| x.name == t.name) {
                        themes.push(t);
                    }
                }
            }
            themes
        }
    };

    let (stem, mut format) = output_format(&cli.output, cli.format)?;

    // Decode and reduce to the level grid.
    let t0 = Instant::now();
    let (clip, decoder) = source::decode(
        &cli.input,
        &DecodeOptions {
            cols: cli.cols,
            rows: cli.rows,
            max_fps: cli.fps,
            start: cli.start,
            end: cli.end,
            decoder: cli.decoder,
        },
    )?;
    let decoded_frames = clip.frames.len();
    let mapping = Mapping { invert: cli.invert, dither: cli.dither, ..cli.mapping.mapping() };
    let anim = normalize(&clip, &mapping);
    eprintln!(
        "Read {} ({} after merging repeats) with the {decoder} decoder: {}x{} grid, {:.1}s long, took {:.2}s",
        plural(decoded_frames, "frame"),
        anim.frames.len(),
        anim.cols,
        anim.rows,
        anim.duration_ms() / 1000.0,
        t0.elapsed().as_secs_f64()
    );

    let geometry =
        Geometry { cell: cli.cell, gap: cli.gap, radius: cli.radius.min(cli.cell / 2.0), ..Geometry::default() };
    let opts = Options { geometry, scale: cli.scale };

    // Fit the tones to each theme's colours.
    let levels: Vec<Levels> = themes.iter().map(|t| quantize(&anim, t, &mapping)).collect();

    // Pick the format once, from the first theme, so every theme matches.
    let mut first_svg = None;
    if format == Format::Auto {
        let budget = SvgBudget { gzipped: cli.svg_budget * 1024, raw: SVG_RAW_LIMIT };
        let choice = encode::choose(&levels[0], &themes[0], &geometry, &budget);
        format = choice.format;
        if format == Format::Svg {
            eprintln!("Format: SVG ({} gzipped, within the {} KiB budget)", human(choice.svg_gzipped), cli.svg_budget);
            first_svg = Some(choice.svg);
        } else {
            eprintln!(
                "Format: WebP (the SVG would be {} gzipped / {} raw, over the {} KiB budget; \
                 lower --fps or --cols, or pass --format svg to keep SVG)",
                human(choice.svg_gzipped),
                human(choice.svg.len()),
                cli.svg_budget
            );
        }
    }

    // Encode every theme in parallel.
    let t = Instant::now();
    let encoded: Vec<Result<Vec<u8>>> = std::thread::scope(|scope| {
        let handles: Vec<_> = themes
            .iter()
            .zip(&levels)
            .enumerate()
            .map(|(i, (theme, levels))| {
                let reuse = if i == 0 { first_svg.take() } else { None };
                let opts = &opts;
                scope.spawn(move || match reuse {
                    Some(svg) => Ok(svg),
                    None => encode::encode(format, levels, theme, opts),
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().expect("encoder thread panicked")).collect()
    });

    let mut written = Vec::new();
    for (theme, data) in themes.iter().zip(encoded) {
        let data = data?;
        let path = output_path(&stem, theme, themes.len(), format);
        if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(&path, &data)?;
        let gz = if format == Format::Svg {
            format!(", {} gzipped", human(encode::gzipped_len(&data)))
        } else {
            String::new()
        };
        eprintln!("Wrote {} ({}{gz})", path.display(), human(data.len()));
        written.push((theme.clone(), path));
    }
    eprintln!("Encoded in {:.2}s", t.elapsed().as_secs_f64());

    print_markdown(&written);
    Ok(())
}

/// Split the output into a path without extension and the requested format.
fn output_format(output: &Path, flag: Option<Format>) -> Result<(PathBuf, Format)> {
    let from_ext = match output.extension().and_then(|e| e.to_str()) {
        None => None,
        Some(ext) => match Format::from_extension(ext) {
            Some(f) => Some(f),
            None => bail!("unsupported output extension '.{ext}' (use .svg, .webp or .gif, or no extension)"),
        },
    };
    let format = match (flag, from_ext) {
        (Some(f), Some(e)) if f != e && f != Format::Auto => {
            bail!("--format {} does not match the output extension '.{}'", e.extension(), f.extension())
        }
        (_, Some(e)) => e,
        (Some(f), None) => f,
        (None, None) => Format::Auto,
    };
    let stem = if from_ext.is_some() { output.with_extension("") } else { output.to_path_buf() };
    Ok((stem, format))
}

fn output_path(stem: &Path, theme: &Theme, theme_count: usize, format: Format) -> PathBuf {
    let mut name = stem.as_os_str().to_owned();
    if theme_count > 1 {
        name.push(format!("-{}", theme.name));
    }
    name.push(format!(".{}", format.extension()));
    PathBuf::from(name)
}

fn print_markdown(written: &[(Theme, PathBuf)]) {
    let url = |p: &Path| p.to_string_lossy().replace('\\', "/");
    let dark = written.iter().find(|(t, _)| t.mode() == Some("dark"));
    let light = written.iter().find(|(t, _)| t.mode() == Some("light"));
    println!();
    match (dark, light) {
        (Some((_, d)), Some((_, l))) => {
            println!("Add this to your README to show the version matching the viewer's GitHub theme:\n");
            println!("![Contribution graph]({}#gh-dark-mode-only)", url(d));
            println!("![Contribution graph]({}#gh-light-mode-only)", url(l));
        }
        _ => {
            println!("Add this to your README:\n");
            for (_, p) in written {
                println!("![Contribution graph]({})", url(p));
            }
        }
    }
}

fn plural(n: usize, word: &str) -> String {
    if n == 1 { format!("1 {word}") } else { format!("{n} {word}s") }
}

fn human(bytes: usize) -> String {
    if bytes >= 1 << 20 {
        format!("{:.1} MiB", bytes as f64 / (1 << 20) as f64)
    } else if bytes >= 1024 {
        format!("{:.1} KiB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_naming() {
        let (stem, f) = output_format(Path::new("out/graph"), None).unwrap();
        assert_eq!((stem.as_path(), f), (Path::new("out/graph"), Format::Auto));
        let (stem, f) = output_format(Path::new("graph.GIF"), None).unwrap();
        assert_eq!((stem.as_path(), f), (Path::new("graph"), Format::Gif));
        assert!(output_format(Path::new("graph.gif"), Some(Format::Svg)).is_err());
        assert!(output_format(Path::new("graph.png"), None).is_err());
        assert_eq!(output_format(Path::new("graph.webp"), Some(Format::Auto)).unwrap().1, Format::Webp);

        let dark = Theme::builtin("dark").unwrap();
        assert_eq!(output_path(Path::new("g"), &dark, 2, Format::Svg), Path::new("g-dark.svg"));
        assert_eq!(output_path(Path::new("g"), &dark, 1, Format::Gif), Path::new("g.gif"));
    }
}
