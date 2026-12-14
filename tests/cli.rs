//! End-to-end tests of the command-line tool.

use std::path::{Path, PathBuf};
use std::process::Command;

fn bin() -> Command {
    Command::new(env!("CARGO_BIN_EXE_gif-to-contribution"))
}

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("g2c-test-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A 40x30 GIF of a white square moving across black, 6 frames at 50ms.
fn sample_gif(dir: &Path) -> PathBuf {
    let path = dir.join("input.gif");
    let mut out = Vec::new();
    {
        let mut enc = gif::Encoder::new(&mut out, 40, 30, &[0, 0, 0, 255, 255, 255]).unwrap();
        enc.set_repeat(gif::Repeat::Infinite).unwrap();
        for i in 0..6u16 {
            let mut px = vec![0u8; 40 * 30];
            for y in 10..20 {
                for x in (i * 5)..(i * 5 + 10) {
                    px[y * 40 + x as usize] = 1;
                }
            }
            let mut frame = gif::Frame::from_indexed_pixels(40, 30, px, None);
            frame.delay = 5;
            enc.write_frame(&frame).unwrap();
        }
    }
    std::fs::write(&path, out).unwrap();
    path
}

fn run(args: &[&str]) -> (bool, String, String) {
    let out = bin().args(args).output().unwrap();
    (out.status.success(), String::from_utf8_lossy(&out.stdout).into(), String::from_utf8_lossy(&out.stderr).into())
}

#[test]
fn default_writes_light_and_dark_svg_with_markdown() {
    let dir = temp_dir("default");
    let input = sample_gif(&dir);
    let out = dir.join("graph");
    let (ok, stdout, stderr) = run(&[input.to_str().unwrap(), "-o", out.to_str().unwrap()]);
    assert!(ok, "{stderr}");
    for theme in ["light", "dark"] {
        let svg = std::fs::read_to_string(dir.join(format!("graph-{theme}.svg"))).unwrap();
        assert!(svg.contains("@keyframes"));
        // 40x30 input at 53 columns -> 40 rows.
        assert_eq!(svg.matches("<rect").count(), 53 * 40);
    }
    assert!(stdout.contains("graph-dark.svg#gh-dark-mode-only"));
    assert!(stdout.contains("graph-light.svg#gh-light-mode-only"));
}

#[test]
fn explicit_formats() {
    let dir = temp_dir("formats");
    let input = sample_gif(&dir);
    for ext in ["svg", "webp", "gif"] {
        let out = dir.join(format!("out.{ext}"));
        let (ok, _, stderr) = run(&[input.to_str().unwrap(), "-t", "dark", "--rows", "7", "-o", out.to_str().unwrap()]);
        assert!(ok, "{ext}: {stderr}");
        let data = std::fs::read(&out).unwrap();
        match ext {
            "webp" => assert_eq!(&data[8..12], b"WEBP"),
            "gif" => assert_eq!(&data[..6], b"GIF89a"),
            _ => assert!(data.starts_with(b"<svg")),
        }
    }
}

#[test]
fn auto_switches_to_webp_over_budget() {
    let dir = temp_dir("auto");
    let input = sample_gif(&dir);
    let out = dir.join("graph");
    let (ok, _, stderr) =
        run(&[input.to_str().unwrap(), "-t", "dark", "--svg-budget", "0", "-o", out.to_str().unwrap()]);
    assert!(ok, "{stderr}");
    assert!(stderr.contains("Format: WebP"), "{stderr}");
    assert!(dir.join("graph.webp").exists());
}

#[test]
fn ffmpeg_input() {
    if Command::new("ffmpeg").arg("-version").output().is_err() {
        eprintln!("ffmpeg not installed; skipping");
        return;
    }
    let dir = temp_dir("ffmpeg");
    let input = dir.join("input.mp4");
    let status = Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-f", "lavfi", "-i", "testsrc=s=320x180:r=25:d=1", "-pix_fmt", "yuv420p"])
        .arg(&input)
        .status()
        .unwrap();
    assert!(status.success());
    let out = dir.join("out.svg");
    let (ok, _, stderr) = run(&[input.to_str().unwrap(), "-t", "dark", "-o", out.to_str().unwrap()]);
    assert!(ok, "{stderr}");
    assert!(stderr.contains("25 frames"), "{stderr}");
    // 320x180 at 53 columns -> 30 rows.
    assert_eq!(std::fs::read_to_string(out).unwrap().matches("<rect").count(), 53 * 30);
}

#[test]
fn ffmpeg_ignores_colour_under_transparent_pixels() {
    if Command::new("ffmpeg").arg("-version").output().is_err() {
        eprintln!("ffmpeg not installed; skipping");
        return;
    }
    // Dark stripes in a transparent field whose hidden colour is white, as
    // in a GIF of a contribution graph: 8x8 pixels per cell, so ffmpeg has to
    // shrink it and mix clear pixels with dark ones. Both decoders must see
    // dark cells at half coverage, with no white bleeding in.
    let dir = temp_dir("alpha");
    let input = dir.join("input.gif");
    let mut data = Vec::new();
    {
        let palette = [0x16, 0x1b, 0x22, 255, 255, 255];
        let mut enc = gif::Encoder::new(&mut data, 424, 320, &palette).unwrap();
        let px: Vec<u8> = (0..424 * 320).map(|i| (i % 424 % 2) as u8).collect();
        let mut frame = gif::Frame::from_indexed_pixels(424, 320, px, Some(1));
        frame.delay = 10;
        enc.write_frame(&frame).unwrap();
    }
    std::fs::write(&input, data).unwrap();
    let svg = |decoder: &str| {
        let out = dir.join(format!("{decoder}.svg"));
        let args = [input.to_str().unwrap(), "-t", "dark", "--mapping", "fixed", "--decoder", decoder];
        let (ok, _, stderr) = run(&[&args[..], &["-o", out.to_str().unwrap()]].concat());
        assert!(ok, "{decoder}: {stderr}");
        std::fs::read_to_string(out).unwrap()
    };
    let builtin = svg("builtin");
    assert!(builtin.contains("fill:#033a16") && !builtin.contains("#196c2e"), "{builtin:.300}");
    assert_eq!(svg("ffmpeg"), builtin);
}

#[test]
fn helpful_errors() {
    let (ok, _, stderr) = run(&["missing.gif"]);
    assert!(!ok && stderr.contains("not found"), "{stderr}");
    let (ok, _, stderr) = run(&["missing.gif", "-t", "purple"]);
    assert!(!ok && stderr.contains("unknown theme 'purple'"), "{stderr}");
}

#[test]
fn mapping_options() {
    let dir = temp_dir("mapping");
    let input = sample_gif(&dir);
    for extra in [
        &["--mapping", "stretch"][..],
        &["--mapping", "fixed"],
        &["--mapping", "equalize"],
        &["--dither"],
        &["--invert"],
    ] {
        let out = dir.join("out.svg");
        let mut args = vec![input.to_str().unwrap(), "-t", "dark", "-o", out.to_str().unwrap()];
        args.extend_from_slice(extra);
        let (ok, _, stderr) = run(&args);
        assert!(ok, "{extra:?}: {stderr}");
        assert!(std::fs::read_to_string(&out).unwrap().contains("@keyframes"), "{extra:?}");
    }
}
