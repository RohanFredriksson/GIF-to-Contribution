// Checks that the browser build gives the same files as the command line.
//
//   node web/test.mjs [path/to/gif-to-contribution]
//
// Needs web/dist (from web/build.sh) and a release build of the CLI
// (default: target/release/gif-to-contribution). SVG and GIF must match byte
// for byte. WebP is encoded by libwebp in the CLI and by a pure-Rust encoder
// in the browser, so those are only checked to be valid animated WebP.

import { execFileSync } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const web = dirname(fileURLToPath(import.meta.url));
const root = dirname(web);
const cli = process.argv[2] ?? join(root, 'target/release/gif-to-contribution');
const { initSync, Clip, version, isImage, themeNames, mappingNames } = await import(join(web, 'dist/pkg/gif_to_contribution_web.js'));
initSync({ module: readFileSync(join(web, 'dist/pkg/gif_to_contribution_web_bg.wasm')) });

const out = mkdtempSync(join(tmpdir(), 'g2c-web-'));
let failures = 0;
let checks = 0;
function check(ok, what) {
  checks++;
  if (!ok) {
    failures++;
    console.error(`FAIL ${what}`);
  }
}

const cliVersion = execFileSync(cli, ['--version']).toString().trim().split(' ').pop();
check(version() === cliVersion, `version ${version()} matches the CLI's ${cliVersion}`);
check(themeNames().includes('github') && themeNames().includes('dark'), 'theme names');
check(mappingNames()[0] === 'classic', 'classic is the first (default) mapping');

const cases = [
  { fixture: 'spiral.gif', format: 'svg', theme: 'github', mapping: 'classic' },
  { fixture: 'spiral.gif', format: 'gif', theme: 'github', mapping: 'classic' },
  { fixture: 'shapes.gif', format: 'svg', theme: 'halloween', mapping: 'stretch', invert: true },
  { fixture: 'shapes.gif', format: 'gif', theme: 'winter-dark', mapping: 'fixed', dither: true, scale: 2 },
  { fixture: 'life.gif', format: 'svg', theme: 'dark', mapping: 'equalize', cols: 30, rows: 7, fps: 10 },
  { fixture: 'life.gif', format: 'svg', theme: 'light', colors: '#000000,#333333,#666666,#999999,#cccccc', mapping: 'classic', start: 0.5, end: 2 },
  { fixture: 'spiral.gif', format: 'auto', theme: 'github', mapping: 'classic', svgBudget: 1 },
  { fixture: 'spiral.gif', format: 'webp', theme: 'github', mapping: 'classic' },
];

for (const c of cases) {
  const name = `${c.fixture} ${JSON.stringify(c)}`;
  const input = join(root, 'tests/fixtures', c.fixture);
  const bytes = readFileSync(input);
  check(isImage(bytes), `${c.fixture} is read as an image`);
  const cols = c.cols ?? 53;
  const fps = c.fps ?? 50;
  const svgBudget = c.svgBudget ?? 1024;

  const args = [input, '-o', join(out, `${checks}`), '-f', c.format, '--mapping', c.mapping,
    '--cols', `${cols}`, '--fps', `${fps}`, '--svg-budget', `${svgBudget}`, '--scale', `${c.scale ?? 1}`];
  if (c.rows) args.push('--rows', `${c.rows}`);
  if (c.start !== undefined) args.push('--start', `${c.start}`);
  if (c.end !== undefined) args.push('--end', `${c.end}`);
  if (c.colors) args.push('--colors', c.colors);
  else args.push('-t', c.theme);
  if (c.invert) args.push('--invert');
  if (c.dither) args.push('--dither');
  execFileSync(cli, args, { stdio: 'pipe' });

  const clip = Clip.decode(bytes, c.fixture, cols, c.rows, fps, c.start, c.end);
  const result = clip.render(c.theme, c.colors, c.mapping, !!c.invert, !!c.dither, c.format, svgBudget, c.scale ?? 1);
  if (c.format === 'auto') check(result.automatic && result.format === 'webp', `${name}: auto falls back to WebP`);
  check(result.count === (c.colors ? 1 : c.theme.includes('-') || c.theme === 'light' || c.theme === 'dark' ? 1 : 2), `${name}: file count`);
  const stem = `${checks - 1}`;
  for (let i = 0; i < result.count; i++) {
    const file = result.fileName(i, stem);
    const ours = result.data(i);
    if (result.format === 'webp') {
      const text = Buffer.from(ours.subarray(0, 16)).toString('latin1');
      check(text.startsWith('RIFF') && text.slice(8, 12) === 'WEBP', `${name}: ${file} is WebP`);
      continue;
    }
    let theirs;
    try {
      theirs = readFileSync(join(out, file));
    } catch {
      check(false, `${name}: the CLI did not write ${file}`);
      continue;
    }
    check(Buffer.compare(Buffer.from(ours), theirs) === 0, `${name}: ${file} matches the CLI (${ours.length} vs ${theirs.length} bytes)`);
  }
  const markdown = result.markdown('assets', stem);
  check(markdown.includes(`assets/${result.fileName(0, stem)}`), `${name}: Markdown names the file`);
  result.free();
  clip.free();
}

// Video frames pushed one by one, as the page does: a moving bar.
{
  const clip = new Clip(20, 5);
  const w = 160, h = 40;
  for (let f = 0; f < 10; f++) {
    const rgba = new Uint8Array(w * h * 4);
    for (let y = 0; y < h; y++) {
      for (let x = 0; x < w; x++) {
        const v = Math.abs(x - f * 16) < 16 ? 255 : 0;
        rgba.set([v, v, v, 255], (y * w + x) * 4);
      }
    }
    clip.pushFrame(rgba, w, h, 1000 / 30);
  }
  check(clip.frames === 10 && clip.cols === 20 && clip.rows === 5, 'pushed frames make a 20x5 clip of 10 frames');
  check(Math.abs(clip.durationMs - 10000 / 30) < 1, 'pushed frames keep their timing');
  const result = clip.render('github', undefined, 'classic', false, false, 'svg', 1024, 1);
  check(result.count === 2 && result.format === 'svg', 'pushed frames render');
  let threw = false;
  try {
    clip.pushFrame(new Uint8Array(10), w, h, 33);
  } catch {
    threw = true;
  }
  check(threw, 'a frame of the wrong size is refused');
}

{
  let message = '';
  try {
    Clip.decode(new Uint8Array([1, 2, 3]), 'junk.bin', 53, undefined, 50);
  } catch (e) {
    message = e.message;
  }
  check(message.length > 0, `bad input gives an error (${message})`);
}

rmSync(out, { recursive: true, force: true });
console.log(`${checks - failures}/${checks} checks passed`);
process.exit(failures ? 1 : 0);
