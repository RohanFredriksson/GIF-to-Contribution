//! The gif-to-contribution engine for the browser. The page decodes GIF,
//! PNG, WebP and JPEG here with the same decoder as the command line, or
//! pushes video frames it decoded itself, then renders through the same
//! pipeline, so a given clip and settings give the same files as the CLI.

use clap::ValueEnum;
use gif_to_contribution::clip::CellClip;
use gif_to_contribution::encode::{self, Format, Options};
use gif_to_contribution::mapping::{Mapping, Preset};
use gif_to_contribution::pipeline::{self, Rendered, Settings};
use gif_to_contribution::source::{self, DecodeOptions, Decoder};
use gif_to_contribution::theme::Theme;
use wasm_bindgen::prelude::*;

fn js_error(e: anyhow::Error) -> JsError {
    JsError::new(&format!("{e:#}"))
}

/// The tool's version.
#[wasm_bindgen]
pub fn version() -> String {
    gif_to_contribution::VERSION.to_string()
}

/// Whether `data` is an image the built-in decoder reads (GIF, PNG, WebP or
/// JPEG). Anything else has to be decoded by the browser as video.
#[wasm_bindgen(js_name = isImage)]
pub fn is_image(data: &[u8]) -> bool {
    source::is_builtin_format(data)
}

/// Theme names: light/dark pairs first, then single themes.
#[wasm_bindgen(js_name = themeNames)]
pub fn theme_names() -> Vec<String> {
    Theme::family_names().chain(Theme::builtin_names()).map(String::from).collect()
}

/// `--mapping` names, the default first.
#[wasm_bindgen(js_name = mappingNames)]
pub fn mapping_names() -> Vec<String> {
    Preset::value_variants().iter().filter_map(|p| p.to_possible_value()).map(|v| v.get_name().to_string()).collect()
}

/// A clip reduced to cells, ready to render with any settings.
#[wasm_bindgen]
pub struct Clip {
    inner: CellClip,
    cols: u32,
    rows: Option<u32>,
}

#[wasm_bindgen]
impl Clip {
    /// Decode an image or animation (GIF, PNG, WebP, JPEG), like the command
    /// line's built-in decoder with the same options.
    pub fn decode(
        data: &[u8],
        name: &str,
        cols: u32,
        rows: Option<u32>,
        max_fps: f64,
        start: Option<f64>,
        end: Option<f64>,
    ) -> Result<Clip, JsError> {
        let opts = DecodeOptions { cols, rows, max_fps, start, end, decoder: Decoder::Builtin };
        let inner = source::decode_bytes(data, name, &opts).map_err(js_error)?;
        Ok(Clip { inner, cols, rows })
    }

    /// An empty clip to push video frames into.
    #[wasm_bindgen(constructor)]
    pub fn new(cols: u32, rows: Option<u32>) -> Clip {
        Clip { inner: CellClip::new(), cols, rows }
    }

    /// Add an RGBA frame (as from a canvas), reduced to cells right away.
    #[wasm_bindgen(js_name = pushFrame)]
    pub fn push_frame(&mut self, rgba: &[u8], width: u32, height: u32, duration_ms: f64) -> Result<(), JsError> {
        if rgba.len() != width as usize * height as usize * 4 {
            return Err(JsError::new("frame size does not match its width and height"));
        }
        self.inner.push_rgba(rgba, width, height, duration_ms, self.cols, self.rows);
        Ok(())
    }

    #[wasm_bindgen(getter)]
    pub fn frames(&self) -> usize {
        self.inner.frames.len()
    }

    #[wasm_bindgen(getter)]
    pub fn cols(&self) -> u32 {
        self.inner.cols
    }

    #[wasm_bindgen(getter)]
    pub fn rows(&self) -> u32 {
        self.inner.rows
    }

    #[wasm_bindgen(getter, js_name = durationMs)]
    pub fn duration_ms(&self) -> f64 {
        self.inner.duration_ms()
    }

    /// Render one file per theme. `theme` is a name or pair (as for `-t`;
    /// commas allowed); `colors` replaces it with a custom palette.
    #[allow(clippy::too_many_arguments)]
    pub fn render(
        &self,
        theme: &str,
        colors: Option<String>,
        mapping: &str,
        invert: bool,
        dither: bool,
        format: &str,
        svg_budget_kib: usize,
        scale: u32,
    ) -> Result<Output, JsError> {
        let names: Vec<String> = theme.split(',').map(String::from).collect();
        let themes = pipeline::themes(&names, colors.as_deref().filter(|c| !c.trim().is_empty())).map_err(js_error)?;
        let preset =
            Preset::from_str(mapping, true).map_err(|_| JsError::new(&format!("unknown mapping '{mapping}'")))?;
        let format = match format {
            "auto" => Format::Auto,
            f => Format::from_extension(f).ok_or_else(|| JsError::new(&format!("unknown format '{f}'")))?,
        };
        let settings = Settings {
            themes,
            mapping: Mapping { invert, dither, ..preset.mapping() },
            format,
            svg_budget: svg_budget_kib * 1024,
            options: Options { geometry: Default::default(), scale: scale.clamp(1, 8) },
        };
        Ok(Output(pipeline::render(&self.inner, &settings).map_err(js_error)?))
    }
}

/// The files rendered for each theme.
#[wasm_bindgen]
pub struct Output(Rendered);

#[wasm_bindgen]
impl Output {
    /// File extension of the format written: svg, webp or gif.
    #[wasm_bindgen(getter)]
    pub fn format(&self) -> String {
        self.0.format.extension().to_string()
    }

    /// Whether the format was picked automatically.
    #[wasm_bindgen(getter)]
    pub fn automatic(&self) -> bool {
        self.0.auto.is_some()
    }

    /// Gzipped size of the SVG that `auto` measured.
    #[wasm_bindgen(getter, js_name = svgGzipped)]
    pub fn svg_gzipped(&self) -> Option<usize> {
        self.0.auto.as_ref().map(|a| a.svg_gzipped)
    }

    /// Frames after merging identical ones.
    #[wasm_bindgen(getter)]
    pub fn frames(&self) -> usize {
        self.0.frames
    }

    #[wasm_bindgen(getter)]
    pub fn count(&self) -> usize {
        self.0.files.len()
    }

    /// Theme name of file `i`.
    pub fn theme(&self, i: usize) -> String {
        self.0.files[i].0.name.clone()
    }

    /// "light", "dark", or undefined for a custom palette.
    pub fn mode(&self, i: usize) -> Option<String> {
        self.0.files[i].0.mode().map(String::from)
    }

    /// Page background behind the graph for file `i`, as #rrggbb.
    pub fn background(&self, i: usize) -> String {
        match self.0.files[i].0.mode() {
            Some("light") => "#ffffff".into(),
            _ => "#0d1117".into(),
        }
    }

    pub fn data(&self, i: usize) -> Vec<u8> {
        self.0.files[i].1.clone()
    }

    #[wasm_bindgen(js_name = gzippedSize)]
    pub fn gzipped_size(&self, i: usize) -> usize {
        encode::gzipped_len(&self.0.files[i].1)
    }

    /// File name for file `i`, as the command line names it from `stem`.
    #[wasm_bindgen(js_name = fileName)]
    pub fn file_name(&self, i: usize, stem: &str) -> String {
        let theme = &self.0.files[i].0;
        if self.0.files.len() > 1 {
            format!("{stem}-{}.{}", theme.name, self.0.format.extension())
        } else {
            format!("{stem}.{}", self.0.format.extension())
        }
    }

    /// README Markdown for the files, at `dir` (a path in the repository,
    /// may be empty) with names from `stem`.
    pub fn markdown(&self, dir: &str, stem: &str) -> String {
        let dir = dir.trim().trim_matches('/');
        let files: Vec<(&Theme, String)> = (0..self.0.files.len())
            .map(|i| {
                let name = self.file_name(i, stem);
                (&self.0.files[i].0, if dir.is_empty() { name } else { format!("{dir}/{name}") })
            })
            .collect();
        pipeline::markdown(&files).text
    }
}
