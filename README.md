# GIF-to-Contribution

Turn any video or GIF into an animation that looks exactly like the GitHub contribution graph, ready to drop into your profile README. Want to see a really cool example? Check out my [profile](https://github.com/RohanFredriksson).

![Spiral](examples/spiral-dark.svg#gh-dark-mode-only)
![Spiral](examples/spiral-light.svg#gh-light-mode-only)

- **Matches GitHub:** 10px cells, 3px gaps, 2px rounded corners, the faint 1px cell border, and the current contribution colours from GitHub's own design tokens, checked against a live profile page.
- **Small files:** animated SVG by default. A 10 second clip that used to be a 3 MB GIF is now a 620 KB SVG, and only 65 KB to download because GitHub serves SVG gzipped. Long or busy clips switch to WebP automatically.
- **Fast:** a 10 second 30 fps clip takes about half a second (the old Python version took 8 seconds).
- **One binary:** no Python, no virtual environment. Install ffmpeg as well if you want to read MP4 and other video files.

**[Try it in your browser](https://rohanfredriksson.github.io/GIF-to-Contribution/)** without installing anything. The page runs the same engine (compiled to WebAssembly) and makes the same files, and your video never leaves your computer.

## Install

**macOS and Linux:**

```bash
curl -fsSL https://raw.githubusercontent.com/RohanFredriksson/GIF-to-Contribution/master/install.sh | sh
```

**Windows** (PowerShell):

```powershell
irm https://raw.githubusercontent.com/RohanFredriksson/GIF-to-Contribution/master/install.ps1 | iex
```

Both download the right binary for your computer from the [latest release](https://github.com/RohanFredriksson/GIF-to-Contribution/releases/latest), check its checksum, and put it on your `PATH`. You can also download an archive from the releases page yourself. Builds are available for:

| | x86_64 (Intel/AMD) | ARM64 |
|---|---|---|
| Linux (any distribution, static binary) | yes | yes |
| macOS 11+ | yes | yes (Apple Silicon) |
| Windows 10+ | yes | yes |

With Rust installed, `cargo binstall --git https://github.com/RohanFredriksson/GIF-to-Contribution gif-to-contribution` fetches the same binaries, and `cargo install --git https://github.com/RohanFredriksson/GIF-to-Contribution` builds from source.

GIF, APNG, WebP, PNG and JPEG input works on its own. To convert MP4, MOV, WebM or any other video format, also install [ffmpeg](https://ffmpeg.org/download.html) (`brew install ffmpeg`, `winget install ffmpeg`, or your Linux package manager).

## Usage

```bash
gif-to-contribution video.mp4
```

This writes `contribution-light.svg` and `contribution-dark.svg`, and prints the Markdown to put in your README:

```markdown
![Contribution graph](contribution-dark.svg#gh-dark-mode-only)
![Contribution graph](contribution-light.svg#gh-light-mode-only)
```

GitHub shows whichever one matches the viewer's theme.

More examples:

```bash
# Halloween colours, written to assets/spooky-halloween-{light,dark}.svg
gif-to-contribution clip.gif -t halloween -o assets/spooky

# Only the dark theme, as a GIF, from seconds 2 to 8 of the video
gif-to-contribution clip.mp4 -t dark -o graph.gif --start 2 --end 8

# A real contribution-graph strip: 53 weeks x 7 days
gif-to-contribution clip.mp4 --rows 7

# Your own colours (levels 0-4)
gif-to-contribution clip.mp4 --colors "#ebedf0,#9be9a8,#40c463,#30a14e,#216e39"
```

Run `gif-to-contribution --help` for every option.

### Output formats

| Format | When to use it |
|---|---|
| `auto` (default) | SVG, unless the SVG would be over 1 MiB gzipped (`--svg-budget`); then WebP. |
| `svg` | Vector, so it stays sharp at any zoom, and usually the smallest. GitHub serves it gzipped. |
| `webp` | Lossless animated WebP. Compresses long or busy clips better than SVG. |
| `gif` | Largest, but plays absolutely everywhere. |

Choose with `-f`/`--format`, or give the output file an extension (`-o graph.webp`).

### Themes

`light`, `dark`, `halloween-light`, `halloween-dark`, `winter-light`, `winter-dark`, or a pair at once: `github` (the default), `halloween`, `winter`. Combine them with commas: `-t dark,halloween-dark`.

Bright areas of the video become the most active (greenest) cells and black stays empty, in every theme, just like the Python version. Use `--invert` to swap this.

### Getting a good result

- Clear shapes and strong contrast work best (black-and-white footage is ideal); colour is fine, only brightness is used.
- The default (`--mapping classic`) is the original look: brightness split into five equal bands, so edges stay crisp. For dim, washed-out or photographic footage, try the perceptual mappings, which match each cell's perceived lightness to the theme's colours and keep more shading at the cost of softer edges: `--mapping stretch` stretches the clip's brightness range so every level gets used, `--mapping fixed` keeps absolute brightness, and `--mapping equalize` spreads cells evenly across all five levels.
- `--dither` draws in-between shades as a fixed pattern of the two nearest levels. Gradients come out smoother, but the result looks busier and less like a real contribution graph.
- If the output is too large, lower `--fps` (default 50) or `--cols` (default 53), or trim the clip with `--start`/`--end`.
- `--cell`, `--gap` and `--radius` change the cell geometry, and `--scale 2` makes GIF/WebP output sharp on high-DPI screens.

## Use it in a GitHub Action

Skip installing anything: commit your video to your profile repository and let a workflow make the graph. Save this as `.github/workflows/contribution-graph.yml`:

```yaml
name: Contribution graph

on:
  push:
    paths: [media/clip.mp4]   # regenerate when the video changes
  workflow_dispatch:          # or run it by hand from the Actions tab

permissions:
  contents: write             # to commit the generated files

jobs:
  generate:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - uses: RohanFredriksson/GIF-to-Contribution@v2
        with:
          input: media/clip.mp4
          output: assets/contribution
          commit: true
```

It writes `assets/contribution-dark.svg` and `assets/contribution-light.svg`, commits them, and shows the Markdown for your README in the run's summary.

| Input | Default | |
|---|---|---|
| `input` | (required) | Video or animation in your repository. |
| `output` | `contribution` | Output path; the theme name is added when there are several themes. |
| `theme` | `github` | Themes or pairs, comma-separated (see [Themes](#themes)). |
| `format` | `auto` | `auto`, `svg`, `webp` or `gif`. |
| `args` | | Any other options, e.g. `--fps 24 --invert --start 2 --end 8`. |
| `commit` | `false` | Commit and push the generated files. |
| `commit-message` | `Update contribution graph animation` | |
| `version` | release matching the action tag, else latest | A release such as `v2.0.0`, or `source` to build from the action's code. |

Outputs: `files` (one path per line), `markdown` and `format`. The action works on Linux, macOS and Windows runners, and installs ffmpeg itself when the input is a video.

## How it works

1. Each frame is decoded and shrunk to the grid size (53 columns by default) straight away: ffmpeg does most of this for video, and a built-in decoder handles GIF, PNG and WebP. From then on a frame is only a few kilobytes, whatever the input resolution.
2. With the default `classic` mapping, each cell's grey value is its pixels' plain average, and the nearest of five equal bands (0, 64, 128, 192, 255) gives its level, exactly as the Python version did.
3. The perceptual mappings (`stretch`, `fixed`, `equalize`) work differently. They average each cell's pixels as light (in linear colour) and convert the result to perceived lightness. `stretch` then stretches the clip's range to use every level, once for the whole clip so it never pumps between frames. Each cell takes the theme colour closest to it in perceived lightness. The five colours of a theme are not evenly spaced (in the dark theme, the darker levels are close together), so this keeps the picture's tones far better than splitting brightness into five equal bands. A cell only changes level when the video clearly crosses the boundary, so noise does not make cells flicker. Where the video has distinct flat colours with an empty gap in brightness between them, the boundary moves into that gap, so a colour that varies slightly (from compression, or a grid that does not line up with ours) lands on one level instead of speckling across two.
4. Consecutive identical frames are merged.
5. The encoder writes only what changes. In the SVG, each cell is a `<rect>` with a CSS keyframe animation, and cells with the same timeline share one animation. GIF and WebP frames contain only the area that changed since the previous frame.

GIF and WebP frame delays are rounded so the total running time stays exact, and are never under 20 ms (browsers slow shorter frames down to 100 ms).

## Upgrading from the Python version

`generate.py` has been replaced by the `gif-to-contribution` command. The `-t` and `-o` options still work, and the old theme names (`halloweenlight`, `halloweendark`) are still accepted. Differences:

- Both a light and a dark version are written by default.
- The output is SVG unless you ask for another format (`-o contribution.gif` gives you a GIF as before).
- Cells use GitHub's real size and spacing (10px cells, 3px gaps) instead of 11px cells with 8px gaps, so the output is about 70% as wide as before (686px for 53 columns).
- The colours follow GitHub's current palette.
- Brightness maps to levels exactly as before (`--mapping classic`, the default). GIF input is now always read by its real colours (the Python version could read GIF frames by palette index instead), so results from GIFs can differ.

## Compatibility

Version numbers follow [semantic versioning](https://semver.org), and what counts as the interface is the command line, the Action's inputs and outputs, and **what the output looks like**:

- Within a major version, the same input and options give the same picture in every release (v2.0, v2.1, ...). A mapping's results only change in a new major version. (Video read through ffmpeg can still differ slightly between ffmpeg versions.)
- New looks arrive as new `--mapping` names or new options, in minor versions. Their defaults never change the result for people who don't use them.
- Fixes that change output (for example a decoding bug) are listed in the [changelog](CHANGELOG.md) so you can decide whether to regenerate.
- The Rust library inside the crate is not part of the interface and can change in any release.

`tests/golden` holds reference results for every mapping and fails if any of them changes. A change there is a breaking change.

## Building from source

```bash
cargo build --release
cargo test
```

The mappings live in `src/mapping.rs` as three stages (measure, fit, assign); a `--mapping` name is a preset that combines them. To add a look, add a preset rather than changing an existing one, then record its reference results with `GOLDEN_UPDATE=1 cargo test --test golden` and add it to `tests/golden.rs`.

WebP output uses libwebp, which is compiled from bundled C source (a C compiler is needed). Build with `--no-default-features` for a pure-Rust binary; its WebP files are several times larger.

### The web page

`web/` is the [in-browser version](https://rohanfredriksson.github.io/GIF-to-Contribution/): the library compiled to WebAssembly with a small page around it. GIF, PNG, WebP and JPEG go through the same decoder as the command line; other videos are decoded by the browser and their frames passed in. SVG and GIF output is byte-for-byte the same as the command line's. WebP is larger, because libwebp is not available there.

```bash
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.130   # must match web/Cargo.toml
web/build.sh                                       # writes web/dist
cargo build --release && node web/test.mjs         # compares it with the command line
python3 -m http.server -d web/dist                 # then open http://localhost:8000
```

The "Web page" workflow checks it on every push and publishes `master` to GitHub Pages (Settings > Pages > Source must be set to "GitHub Actions").

### Releasing

1. Set the new `version` in `Cargo.toml`. In `CHANGELOG.md`, give that version its own section with today's date (moving the entries from "Unreleased" into it), and merge to `master`.
2. Publish a GitHub release tagged `v<version>` (for example `v2.0.0`), with that changelog section as the notes.

The Release workflow checks that the tag matches `Cargo.toml`, builds and tests binaries for every platform, attaches them with their checksums to the release, and moves the major version tag (`v2`) to it so workflows using the action `@v2` pick it up. The web page is republished from `master` when step 1 is merged, and shows the new version number.

## Questions

Have a question about using it? Ask in [Discussions](https://github.com/RohanFredriksson/GIF-to-Contribution/discussions/categories/q-a).
