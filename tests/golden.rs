//! Reference tests: the levels each mapping gives for a few small clips are
//! stored in `tests/golden` (gzipped text: a `COLSxROWS` line, then for
//! each frame a `frame MS` line and one line of levels per row), so no change can alter an existing look by
//! accident. Changing a stored result is a breaking change for users (see
//! "Compatibility" in the README) and belongs in a new major version.
//!
//! The classic mapping is also checked against the Python version's own
//! output (`*.original.txt`, made by running the old `generate.py`).
//!
//! To rewrite the stored results after a deliberate change:
//! `GOLDEN_UPDATE=1 cargo test --test golden`.

use std::path::{Path, PathBuf};
use std::process::Command;

use std::io::{Read, Write};

use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use image::AnimationDecoder;
use image::codecs::gif::GifDecoder;

const FIXTURES: [&str; 3] = ["spiral", "shapes", "life"];

/// Mode name (as used in file names), theme, extra arguments, and whether
/// results must match exactly on every platform. The perceptual mappings go
/// through `powf`/`cbrt`, which can differ in the last bit between platforms'
/// maths libraries, so a few cells right on a boundary may differ there.
const MODES: [(&str, &str, &[&str], bool); 8] = [
    ("classic", "dark", &[], true),
    ("classic-invert", "dark", &["--invert"], true),
    ("classic-dither", "dark", &["--dither"], true),
    ("stretch-dark", "dark", &["--mapping", "stretch"], false),
    ("stretch-light", "light", &["--mapping", "stretch"], false),
    ("fixed-dark", "dark", &["--mapping", "fixed"], false),
    ("equalize-dark", "dark", &["--mapping", "equalize"], false),
    ("stretch-dither-dark", "dark", &["--mapping", "stretch", "--dither"], false),
];

/// Share of cells that may differ for non-exact modes.
const TOLERANCE: f64 = 0.002;

const DARK: [[u8; 3]; 5] =
    [[0x15, 0x1b, 0x23], [0x03, 0x3a, 0x16], [0x19, 0x6c, 0x2e], [0x2e, 0xa0, 0x43], [0x56, 0xd3, 0x64]];
const LIGHT: [[u8; 3]; 5] =
    [[0xef, 0xf2, 0xf5], [0xac, 0xee, 0xbb], [0x4a, 0xc2, 0x6b], [0x2d, 0xa4, 0x4e], [0x11, 0x63, 0x29]];

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests")
}

/// An animation as levels: grid size, then (duration in ms, levels per row).
#[derive(Debug, PartialEq)]
struct Levels {
    cols: usize,
    rows: usize,
    frames: Vec<(u32, Vec<Vec<u8>>)>,
}

impl Levels {
    fn to_text(&self) -> String {
        let mut s = format!("{}x{}\n", self.cols, self.rows);
        for (ms, grid) in &self.frames {
            s += &format!("frame {ms}\n");
            for row in grid {
                s.extend(row.iter().map(|&l| char::from(b'0' + l)));
                s.push('\n');
            }
        }
        s
    }

    fn parse(text: &str) -> Levels {
        let mut lines = text.lines();
        let (c, r) = lines.next().unwrap().split_once('x').unwrap();
        let (cols, rows) = (c.parse().unwrap(), r.parse().unwrap());
        let mut frames = Vec::new();
        while let Some(head) = lines.next() {
            let ms = head.strip_prefix("frame ").unwrap().parse().unwrap();
            let grid = (0..rows).map(|_| lines.next().unwrap().bytes().map(|b| b - b'0').collect()).collect();
            frames.push((ms, grid));
        }
        Levels { cols, rows, frames }
    }

    /// The levels showing at `t` ms into the animation.
    fn at(&self, t: u32) -> &Vec<Vec<u8>> {
        let mut end = 0;
        for (ms, grid) in &self.frames {
            end += ms;
            if t < end {
                return grid;
            }
        }
        &self.frames.last().unwrap().1
    }

    fn duration(&self) -> u32 {
        self.frames.iter().map(|f| f.0).sum()
    }
}

/// Run the tool on a fixture and read the GIF it writes back as levels.
fn render(fixture: &str, theme: &str, extra: &[&str], out: &Path) -> Levels {
    let input = root().join("fixtures").join(format!("{fixture}.gif"));
    let status = Command::new(env!("CARGO_BIN_EXE_gif-to-contribution"))
        .arg(&input)
        .args(["-t", theme, "-f", "gif", "--decoder", "builtin", "-o"])
        .arg(out)
        .args(extra)
        .output()
        .unwrap();
    assert!(status.status.success(), "{}", String::from_utf8_lossy(&status.stderr));

    let palette = if theme == "light" { LIGHT } else { DARK };
    let file = std::io::BufReader::new(std::fs::File::open(out).unwrap());
    let frames = GifDecoder::new(file).unwrap().into_frames().collect_frames().unwrap();
    let (w, h) = frames[0].buffer().dimensions();
    let (cols, rows) = (((w + 3) / 13) as usize, ((h + 3) / 13) as usize);
    let frames = frames
        .iter()
        .map(|f| {
            let (num, den) = f.delay().numer_denom_ms();
            let grid = (0..rows)
                .map(|r| {
                    (0..cols)
                        .map(|c| {
                            // The middle of the cell, clear of its border.
                            let px = f.buffer().get_pixel(c as u32 * 13 + 5, r as u32 * 13 + 5).0;
                            let dist = |p: &[u8; 3]| (0..3).map(|i| (p[i] as i32 - px[i] as i32).pow(2)).sum::<i32>();
                            (0..5).min_by_key(|&l| dist(&palette[l])).unwrap() as u8
                        })
                        .collect()
                })
                .collect();
            (num / den, grid)
        })
        .collect();
    Levels { cols, rows, frames }
}

/// Share of cells that differ between two animations, sampled at the start
/// of every frame of either.
fn difference(a: &Levels, b: &Levels) -> f64 {
    assert_eq!((a.cols, a.rows), (b.cols, b.rows), "grid size");
    let mut times: Vec<u32> =
        [a, b].iter().flat_map(|l| l.frames.iter().scan(0, |t, f| Some(std::mem::replace(t, *t + f.0)))).collect();
    times.sort_unstable();
    times.dedup();
    let (mut differ, mut total) = (0usize, 0usize);
    for t in times {
        for (ra, rb) in a.at(t).iter().zip(b.at(t)) {
            differ += ra.iter().zip(rb).filter(|(x, y)| x != y).count();
            total += ra.len();
        }
    }
    differ as f64 / total as f64
}

/// Stored results are gzipped text (they compress about 30x).
fn read_golden(name: &str) -> Levels {
    let file = std::fs::File::open(root().join("golden").join(format!("{name}.txt.gz"))).unwrap();
    let mut text = String::new();
    GzDecoder::new(file).read_to_string(&mut text).unwrap();
    Levels::parse(&text)
}

fn write_golden(name: &str, levels: &Levels) {
    let file = std::fs::File::create(root().join("golden").join(format!("{name}.txt.gz"))).unwrap();
    let mut gz = GzEncoder::new(file, Compression::best());
    gz.write_all(levels.to_text().as_bytes()).unwrap();
    gz.finish().unwrap();
}

fn temp_dir() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("g2c-golden-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn mappings_match_stored_results() {
    let update = std::env::var_os("GOLDEN_UPDATE").is_some();
    let dir = temp_dir();
    let mut failures = Vec::new();
    for fixture in FIXTURES {
        for (mode, theme, extra, exact) in MODES {
            let got = render(fixture, theme, extra, &dir.join(format!("{fixture}-{mode}.gif")));
            let name = format!("{fixture}.{mode}");
            if update {
                write_golden(&name, &got);
                continue;
            }
            let want = read_golden(&name);
            let diff = difference(&got, &want);
            let ok = if exact { got == want } else { diff <= TOLERANCE };
            if !ok {
                failures.push(format!("{fixture}.{mode}: {:.2}% of cells differ", diff * 100.0));
            }
        }
    }
    assert!(failures.is_empty(), "results changed (see tests/golden.rs):\n{}", failures.join("\n"));
}

#[test]
fn classic_is_the_same_in_every_theme() {
    let dir = temp_dir();
    for fixture in FIXTURES {
        let dark = render(fixture, "dark", &[], &dir.join(format!("{fixture}-theme-dark.gif")));
        let light = render(fixture, "light", &[], &dir.join(format!("{fixture}-theme-light.gif")));
        assert_eq!(dark, light, "{fixture}");
    }
}

#[test]
fn classic_matches_the_python_version() {
    let dir = temp_dir();
    for fixture in FIXTURES {
        let got = render(fixture, "dark", &[], &dir.join(format!("{fixture}-python.gif")));
        let want = read_golden(&format!("{fixture}.original"));
        assert_eq!(got.duration(), want.duration(), "{fixture}: running time");
        // The Python version rounded each resize step to whole grey values,
        // so a cell right on a band edge can land one level apart.
        let diff = difference(&got, &want);
        assert!(diff < 0.01, "{fixture}: {:.2}% of cells differ from the Python version", diff * 100.0);
    }
}
