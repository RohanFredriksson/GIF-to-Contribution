//! From a decoded clip to finished files: the steps the command line and the
//! web page share, so both give the same result for the same settings.

use anyhow::{Result, bail};

use crate::clip::CellClip;
use crate::encode::{self, Format, Options, SvgBudget};
use crate::mapping::{Mapping, normalize, quantize};
use crate::render::Levels;
use crate::theme::Theme;

/// SVGs bigger than this are slow for browsers regardless of compression.
pub const SVG_RAW_LIMIT: usize = 8 << 20;

/// Default `--svg-budget`: largest gzipped SVG, in KiB, that
/// [`Format::Auto`] keeps before switching to WebP.
pub const DEFAULT_SVG_BUDGET_KIB: usize = 1024;

pub struct Settings {
    pub themes: Vec<Theme>,
    pub mapping: Mapping,
    pub format: Format,
    /// Largest gzipped SVG, in bytes, that [`Format::Auto`] keeps.
    pub svg_budget: usize,
    pub options: Options,
}

/// Why [`Format::Auto`] chose what it did.
pub struct AutoReport {
    pub svg_gzipped: usize,
    pub svg_raw: usize,
}

pub struct Rendered {
    /// The format written (never [`Format::Auto`]).
    pub format: Format,
    /// Set when the format was chosen automatically.
    pub auto: Option<AutoReport>,
    /// Frames after merging identical ones, and running time.
    pub frames: usize,
    pub duration_ms: f64,
    pub cols: u32,
    pub rows: u32,
    /// One file per theme, in the order of [`Settings::themes`].
    pub files: Vec<(Theme, Vec<u8>)>,
}

/// Resolve theme names (a theme, or a light/dark pair such as `github`)
/// without repeats, or a custom palette from `--colors`.
pub fn themes(names: &[String], colors: Option<&str>) -> Result<Vec<Theme>> {
    if let Some(spec) = colors {
        return Ok(vec![Theme::custom(spec)?]);
    }
    let mut themes: Vec<Theme> = Vec::new();
    for name in names {
        for t in Theme::resolve(name.trim())? {
            if !themes.iter().any(|x| x.name == t.name) {
                themes.push(t);
            }
        }
    }
    if themes.is_empty() {
        bail!("no theme given");
    }
    Ok(themes)
}

/// Map and encode a clip for every theme.
pub fn render(clip: &CellClip, settings: &Settings) -> Result<Rendered> {
    if clip.frames.is_empty() {
        bail!("the clip has no frames");
    }
    let anim = normalize(clip, &settings.mapping);
    let levels: Vec<Levels> = settings.themes.iter().map(|t| quantize(&anim, t, &settings.mapping)).collect();

    // Pick the format once, from the first theme, so every theme matches.
    let mut format = settings.format;
    let mut first_svg = None;
    let mut auto = None;
    if format == Format::Auto {
        let budget = SvgBudget { gzipped: settings.svg_budget, raw: SVG_RAW_LIMIT };
        let choice = encode::choose(&levels[0], &settings.themes[0], &settings.options.geometry, &budget);
        format = choice.format;
        auto = Some(AutoReport { svg_gzipped: choice.svg_gzipped, svg_raw: choice.svg.len() });
        if format == Format::Svg {
            first_svg = Some(choice.svg);
        }
    }

    let jobs: Vec<(&Theme, &Levels, Option<Vec<u8>>)> = settings
        .themes
        .iter()
        .zip(&levels)
        .enumerate()
        .map(|(i, (t, l))| (t, l, if i == 0 { first_svg.take() } else { None }))
        .collect();
    let encode_one = |(theme, levels, reuse): (&Theme, &Levels, Option<Vec<u8>>)| -> Result<Vec<u8>> {
        match reuse {
            Some(svg) => Ok(svg),
            None => encode::encode(format, levels, theme, &settings.options),
        }
    };
    let data: Vec<Result<Vec<u8>>> = encode_all(jobs, encode_one);

    let mut files = Vec::with_capacity(data.len());
    for (theme, data) in settings.themes.iter().zip(data) {
        files.push((theme.clone(), data?));
    }
    Ok(Rendered {
        format,
        auto,
        frames: anim.frames.len(),
        duration_ms: anim.duration_ms(),
        cols: anim.cols,
        rows: anim.rows,
        files,
    })
}

/// Encode every theme, in parallel where threads exist (not in a browser).
fn encode_all<J: Send, F>(jobs: Vec<J>, f: F) -> Vec<Result<Vec<u8>>>
where
    F: Fn(J) -> Result<Vec<u8>> + Sync,
{
    #[cfg(not(target_family = "wasm"))]
    {
        std::thread::scope(|scope| {
            let f = &f;
            let handles: Vec<_> = jobs.into_iter().map(|j| scope.spawn(move || f(j))).collect();
            handles.into_iter().map(|h| h.join().expect("encoder thread panicked")).collect()
        })
    }
    #[cfg(target_family = "wasm")]
    {
        jobs.into_iter().map(f).collect()
    }
}

/// README Markdown for the files written, given each theme and the URL or
/// path of its file. With a light and a dark theme, each is shown only to
/// viewers using that GitHub theme.
pub struct Markdown {
    /// Whether the dark/light pair form was used.
    pub paired: bool,
    pub text: String,
}

pub fn markdown(files: &[(&Theme, String)]) -> Markdown {
    let dark = files.iter().find(|(t, _)| t.mode() == Some("dark"));
    let light = files.iter().find(|(t, _)| t.mode() == Some("light"));
    match (dark, light) {
        (Some((_, d)), Some((_, l))) => Markdown {
            paired: true,
            text: format!(
                "![Contribution graph]({d}#gh-dark-mode-only)\n![Contribution graph]({l}#gh-light-mode-only)\n"
            ),
        },
        _ => Markdown {
            paired: false,
            text: files.iter().map(|(_, p)| format!("![Contribution graph]({p})\n")).collect(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mapping::Preset;

    fn clip() -> CellClip {
        let mut c = CellClip::new();
        for i in 0..4u8 {
            let rgba: Vec<u8> =
                (0..16 * 8).flat_map(|p| if p % 16 == i as usize * 4 { [255; 4] } else { [0, 0, 0, 255] }).collect();
            c.push_rgba(&rgba, 16, 8, 100.0, 8, None);
        }
        c
    }

    fn settings(format: Format) -> Settings {
        Settings {
            themes: themes(&["github".into()], None).unwrap(),
            mapping: Preset::Classic.mapping(),
            format,
            svg_budget: DEFAULT_SVG_BUDGET_KIB * 1024,
            options: Options { geometry: Default::default(), scale: 1 },
        }
    }

    #[test]
    fn renders_every_theme_in_one_format() {
        let r = render(&clip(), &settings(Format::Auto)).unwrap();
        assert_eq!(r.format, Format::Svg);
        assert!(r.auto.is_some());
        assert_eq!((r.cols, r.rows), (8, 4));
        let names: Vec<&str> = r.files.iter().map(|(t, _)| t.name.as_str()).collect();
        assert_eq!(names, ["light", "dark"]);
        let gif = render(&clip(), &settings(Format::Gif)).unwrap();
        assert!(gif.auto.is_none() && gif.files.iter().all(|(_, d)| d.starts_with(b"GIF89a")));
    }

    #[test]
    fn theme_lists_and_markdown() {
        let t = themes(&["dark".into(), "github".into()], None).unwrap();
        assert_eq!(t.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(), ["dark", "light"]);
        let md = markdown(&[(&t[0], "g-dark.svg".into()), (&t[1], "g-light.svg".into())]);
        assert!(md.paired && md.text.contains("g-dark.svg#gh-dark-mode-only"));
        assert!(!markdown(&[(&t[0], "g.svg".into())]).paired);
    }
}
