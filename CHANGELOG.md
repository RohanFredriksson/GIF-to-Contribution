# Changelog

All notable changes to this project. Versions follow [semantic versioning](https://semver.org), where a change to what a mapping draws is a breaking change (see "Compatibility" in the README).

## Unreleased

### Added

- A [web page](https://rohanfredriksson.github.io/GIF-to-Contribution/) that converts in the browser, with no install and no upload. It runs the same engine compiled to WebAssembly, so its SVG and GIF files are identical to the command line's. Videos are decoded by the browser, so any format it plays works without ffmpeg. It shares the look of [rohanfredriksson.github.io](https://rohanfredriksson.github.io/) and links back to it.

## 2.0.0 - 2026-12-14

A rewrite of the Python script in Rust: much faster, smaller output, cells that match GitHub's graph, prebuilt binaries and a GitHub Action.

### Breaking changes

- `python3 generate.py` is replaced by the `gif-to-contribution` command. `-t` and `-o` work as before, and the old theme names (`halloweenlight`, `halloweendark`) are still accepted.
- The default output is animated SVG, in a light and a dark version. `-o contribution.gif` still gives a single GIF.
- Cells use GitHub's real size and spacing (10px cells, 3px gaps) instead of 11px cells with 8px gaps, so the output is about 70% as wide (686px for 53 columns). Colours follow GitHub's current palette.
- GIF input is read by its real colours. The Python version could read GIF frames by palette index instead, so results from some GIFs differ.

### Added

- Output formats: animated SVG (CSS only, so it plays in a README), WebP and GIF. `--format auto` (the default) writes SVG unless its gzipped size is over `--svg-budget` (1 MiB), then WebP. An output extension such as `-o graph.gif` picks the format.
- Input: GIF, APNG, WebP, PNG and JPEG are read directly; any video format through ffmpeg if it is installed. `--start` and `--end` trim the clip.
- `--mapping` chooses how brightness becomes levels. `classic` (the default) is the Python version's five equal brightness bands. `stretch`, `fixed` and `equalize` match perceived lightness to the theme's colours instead, for dim or photographic footage.
- `--invert`, `--dither`, `--colors` (custom palettes), `--cols` and `--rows` (`--rows 7` for a one-year strip), `--fps`, `--scale` for high-DPI GIF/WebP, and `--cell`, `--gap` and `--radius` for the geometry.
- `winter-light` and `winter-dark` themes, and `github`, `halloween` and `winter` to render a light and dark pair at once. The README Markdown for the pair is printed after each run.
- Prebuilt binaries for Linux (x86_64, ARM64), macOS (Intel, Apple Silicon) and Windows (x86_64, ARM64), with checksums, one-line installers (`install.sh`, `install.ps1`) and `cargo binstall --git` support.
- A GitHub Action (`uses: RohanFredriksson/GIF-to-Contribution@v2`) that generates the graph in a workflow and can commit it.

### Changed

- About 20x faster: a 10 s, 30 fps, 640×480 clip takes 0.4 s for light and dark, against 8 s for one theme before. Each frame is shrunk to the cell grid as soon as it is decoded.
- Much smaller output: the same clip is a 556 KB SVG (58 KB as GitHub serves it, gzipped), against a 3.0 MB GIF. GIF and WebP frames store only the area that changed.
- Frame timing is exact (30 fps clips used to play about 10% fast), and no GIF/WebP frame is shorter than 20 ms, which browsers would slow down.
