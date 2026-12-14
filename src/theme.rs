//! Colour themes for the contribution graph.
//!
//! The built-in palettes are taken from GitHub's Primer design tokens
//! (`@primer/primitives` 11.10, `contribution-*-bgColor-{0..4}` and
//! `contribution-default-borderColor-0`), so the output uses the same colours
//! as the real graph.

use anyhow::{Context, Result, bail};

use crate::clip::{luminance, tone_of_luminance};

pub const LEVELS: usize = 5;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Theme {
    pub name: String,
    /// Fill colour for contribution levels 0 (none) to 4 (most).
    pub levels: [[u8; 3]; LEVELS],
    /// The translucent 1px border GitHub draws inside every cell.
    pub border: [u8; 4],
}

const LIGHT_BORDER: [u8; 4] = [0x1f, 0x23, 0x28, 0x0d];
const DARK_BORDER: [u8; 4] = [0x01, 0x04, 0x09, 0x0d];

/// (name, level colours, border)
const BUILTIN: &[(&str, [&str; LEVELS], [u8; 4])] = &[
    ("light", ["#eff2f5", "#aceebb", "#4ac26b", "#2da44e", "#116329"], LIGHT_BORDER),
    ("dark", ["#151b23", "#033a16", "#196c2e", "#2ea043", "#56d364"], DARK_BORDER),
    ("halloween-light", ["#eff2f5", "#f0db3d", "#ffd642", "#f68c41", "#1f2328"], LIGHT_BORDER),
    ("halloween-dark", ["#151b23", "#fac68f", "#c46212", "#984b10", "#e3d04f"], DARK_BORDER),
    ("winter-light", ["#eff2f5", "#b6e3ff", "#54aeff", "#0969da", "#0a3069"], LIGHT_BORDER),
    ("winter-dark", ["#151b23", "#0c2d6b", "#1158c7", "#58a6ff", "#cae8ff"], DARK_BORDER),
];

/// Names that expand to a light and dark pair.
const FAMILIES: &[(&str, [&str; 2])] = &[
    ("github", ["light", "dark"]),
    ("halloween", ["halloween-light", "halloween-dark"]),
    ("winter", ["winter-light", "winter-dark"]),
];

/// Names used by the original Python version.
const ALIASES: &[(&str, &str)] = &[("halloweenlight", "halloween-light"), ("halloweendark", "halloween-dark")];

impl Theme {
    pub fn builtin_names() -> impl Iterator<Item = &'static str> {
        BUILTIN.iter().map(|(n, _, _)| *n)
    }

    pub fn family_names() -> impl Iterator<Item = &'static str> {
        FAMILIES.iter().map(|(n, _)| *n)
    }

    /// Resolve a theme or family name (case-insensitive) to one or more themes.
    pub fn resolve(name: &str) -> Result<Vec<Theme>> {
        let name = name.trim().to_ascii_lowercase();
        let name = ALIASES.iter().find(|(alias, _)| *alias == name).map_or(name.as_str(), |(_, real)| real);
        if let Some((_, members)) = FAMILIES.iter().find(|(n, _)| *n == name) {
            return members.iter().map(|m| Self::builtin(m)).collect();
        }
        Ok(vec![Self::builtin(name)?])
    }

    pub fn builtin(name: &str) -> Result<Theme> {
        let Some((name, colors, border)) = BUILTIN.iter().find(|(n, _, _)| *n == name) else {
            let known: Vec<_> = Self::builtin_names().chain(Self::family_names()).collect();
            bail!("unknown theme '{name}' (available: {})", known.join(", "));
        };
        let mut levels = [[0; 3]; LEVELS];
        for (level, hex) in levels.iter_mut().zip(colors) {
            let c = parse_hex(hex)?;
            *level = [c[0], c[1], c[2]];
        }
        Ok(Theme { name: name.to_string(), levels, border: *border })
    }

    /// A custom theme from five comma-separated colours, optionally followed by
    /// a sixth colour for the cell border (with alpha, e.g. `#1f23280d`).
    pub fn custom(spec: &str) -> Result<Theme> {
        let parts: Vec<_> = spec.split(',').map(str::trim).collect();
        if parts.len() != LEVELS && parts.len() != LEVELS + 1 {
            bail!("--colors needs {LEVELS} colours (levels 0-4), plus an optional border colour");
        }
        let mut levels = [[0; 3]; LEVELS];
        for (level, hex) in levels.iter_mut().zip(&parts) {
            let c = parse_hex(hex)?;
            *level = [c[0], c[1], c[2]];
        }
        let border = match parts.get(LEVELS) {
            Some(hex) => parse_hex(hex)?,
            None if luminance(levels[0]) > 0.5 => LIGHT_BORDER,
            None => DARK_BORDER,
        };
        Ok(Theme { name: "custom".into(), levels, border })
    }

    /// Where each level's colour sits on the theme's lightness scale, from 0
    /// (its darkest colour) to 1 (its brightest), in perceived lightness (CIE L*).
    ///
    /// Cell tones are matched to these, so the output looks like the source
    /// in every theme: bright areas become bright cells, which means level 4
    /// on dark themes but level 0 on light ones. The levels are not evenly
    /// spaced, which is why matching beats splitting brightness into 5 bands.
    pub fn tone_positions(&self) -> [f32; LEVELS] {
        let l = self.levels.map(|c| tone_of_luminance(luminance(c)) as f32);
        let (lo, hi) = l.iter().fold((f32::MAX, f32::MIN), |(lo, hi), &v| (lo.min(v), hi.max(v)));
        if hi - lo < 1.0 {
            // All the same lightness: fall back to the level order.
            return std::array::from_fn(|i| i as f32 / (LEVELS - 1) as f32);
        }
        l.map(|v| (v - lo) / (hi - lo))
    }

    /// The border colour composited over a level's fill (for raster output,
    /// where every pixel has to be opaque).
    pub fn border_over(&self, level: usize) -> [u8; 3] {
        let a = self.border[3] as f32 / 255.0;
        let fill = self.levels[level];
        std::array::from_fn(|i| (self.border[i] as f32 * a + fill[i] as f32 * (1.0 - a)).round() as u8)
    }

    /// Whether this is the light or dark member of a pair, for README snippets.
    pub fn mode(&self) -> Option<&'static str> {
        if self.name == "light" || self.name.ends_with("-light") {
            Some("light")
        } else if self.name == "dark" || self.name.ends_with("-dark") {
            Some("dark")
        } else {
            None
        }
    }
}

/// Parse `#rgb`, `#rrggbb` or `#rrggbbaa`.
pub fn parse_hex(s: &str) -> Result<[u8; 4]> {
    let h = s.strip_prefix('#').unwrap_or(s);
    if !h.is_ascii() {
        bail!("invalid colour '{s}'");
    }
    let digit = |i: usize| u8::from_str_radix(&h[i..i + 1], 16);
    let byte = |i: usize| u8::from_str_radix(&h[i..i + 2], 16);
    let parsed = match h.len() {
        3 => (|| Ok::<_, std::num::ParseIntError>([digit(0)? * 17, digit(1)? * 17, digit(2)? * 17, 255]))(),
        6 => (|| Ok([byte(0)?, byte(2)?, byte(4)?, 255]))(),
        8 => (|| Ok([byte(0)?, byte(2)?, byte(4)?, byte(6)?]))(),
        _ => bail!("invalid colour '{s}' (expected #rgb, #rrggbb or #rrggbbaa)"),
    };
    parsed.with_context(|| format!("invalid colour '{s}'"))
}

pub fn hex(c: [u8; 3]) -> String {
    format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_builtins_parse() {
        for name in Theme::builtin_names() {
            Theme::builtin(name).unwrap();
        }
    }

    #[test]
    fn families_and_aliases() {
        let names = |n| Theme::resolve(n).unwrap().into_iter().map(|t| t.name).collect::<Vec<_>>();
        assert_eq!(names("github"), ["light", "dark"]);
        assert_eq!(names("HalloweenDark"), ["halloween-dark"]);
        assert!(Theme::resolve("nope").is_err());
    }

    #[test]
    fn dark_matches_github() {
        // Computed styles measured on a github.com profile in dark mode.
        let t = Theme::builtin("dark").unwrap();
        let measured = [[21, 27, 35], [3, 58, 22], [25, 108, 46], [46, 160, 67], [86, 211, 100]];
        assert_eq!(t.levels, measured);
        assert_eq!(t.border, [1, 4, 9, 0x0d]); // rgba(1, 4, 9, 0.05)
    }

    #[test]
    fn tone_positions_follow_theme() {
        let round = |p: [f32; LEVELS]| p.map(|v| (v * 100.0).round() / 100.0);
        // Dark theme: level 0 darkest, level 4 brightest, unevenly spaced.
        assert_eq!(round(Theme::builtin("dark").unwrap().tone_positions()), [0.0, 0.17, 0.46, 0.73, 1.0]);
        // Light theme: the reverse.
        assert_eq!(round(Theme::builtin("light").unwrap().tone_positions()), [1.0, 0.89, 0.57, 0.39, 0.0]);
        // Same-lightness colours fall back to level order.
        let flat = Theme::custom("#808080,#808080,#808080,#808080,#808080").unwrap();
        assert_eq!(flat.tone_positions(), [0.0, 0.25, 0.5, 0.75, 1.0]);
    }

    #[test]
    fn hex_formats() {
        assert_eq!(parse_hex("#fff").unwrap(), [255, 255, 255, 255]);
        assert_eq!(parse_hex("0d1117").unwrap(), [13, 17, 23, 255]);
        assert_eq!(parse_hex("#1f23280d").unwrap(), [31, 35, 40, 13]);
        assert!(parse_hex("#12").is_err());
        assert!(parse_hex("#zzzzzz").is_err());
    }
}
