import init, { Clip, version, isImage, themeNames, mappingNames } from './pkg/gif_to_contribution_web.js';

const $ = (id) => document.getElementById(id);
const el = {
  file: $('file'), drop: $('drop'), fileRow: $('file-row'), fileName: $('file-name'), change: $('change'),
  example: $('example'), theme: $('theme'), colorsField: $('colors-field'), colors: $('colors'),
  mapping: $('mapping'), mappingHint: $('mapping-hint'), invert: $('invert'), dither: $('dither'),
  format: $('format'), hidpi: $('hidpi'), cols: $('cols'), rows: $('rows'), start: $('start'),
  end: $('end'), fps: $('fps'), status: $('status'), progress: $('progress'), cancel: $('cancel'),
  summary: $('summary'), previews: $('previews'), readme: $('readme'), dir: $('dir'), stem: $('stem'),
  markdown: $('markdown'), copy: $('copy'), version: $('version'), settings: $('settings'),
};

const CUSTOM = '__custom__';
const VIDEO_FPS = 30;
const GIF_MAX_FPS = 50;
const SVG_BUDGET_KIB = 1024;
const MAPPING_HINTS = {
  classic: 'The original look: five equal bands of grey, black is empty. Crisp on high-contrast footage.',
  stretch: 'Matches perceived lightness to the theme and stretches the clip’s range. More detail in dim footage, softer edges.',
  fixed: 'Matches perceived lightness to the theme, unstretched: black is the darkest colour, white the lightest.',
  equalize: 'Spreads cells evenly over all levels. Shows the most detail but changes the overall look.',
};

let source = null;   // { name, bytes, video: bool }
let clip = null;     // decoded Clip for the current source and decode settings
let output = null;   // last Output
let urls = [];       // object URLs to revoke
let job = 0;         // increments to cancel stale work
let reveal = false;  // scroll to the results once a new file is shown (narrow screens)

const nice = (s) => s.split('-').map((w) => (w === 'github' ? 'GitHub' : w[0].toUpperCase() + w.slice(1))).join(' ');
const kib = (n) => (n < 1024 ? `${n} B` : `${(n / 1024).toFixed(n < 10240 ? 1 : 0)} KiB`);
const num = (input) => (input.value.trim() === '' ? undefined : Number(input.value));
const nextFrame = () => new Promise((r) => requestAnimationFrame(() => setTimeout(r, 0)));

function status(text, error = false) {
  el.status.textContent = text;
  el.status.classList.toggle('error', error);
}

function progress(fraction) {
  el.progress.hidden = fraction === null;
  if (fraction !== null) el.progress.querySelector('.bar').style.setProperty('--p', `${(fraction * 100).toFixed(1)}%`);
}

function populate() {
  const names = themeNames();
  const families = new Set(['github', 'halloween', 'winter']);
  for (const name of names) {
    const option = new Option(families.has(name) ? `${nice(name)} (light and dark)` : nice(name), name);
    el.theme.add(option);
  }
  el.theme.add(new Option('Custom colours…', CUSTOM));
  el.theme.value = 'github';
  for (const name of mappingNames()) el.mapping.add(new Option(nice(name), name));
  el.mapping.value = 'classic';
  el.mappingHint.textContent = MAPPING_HINTS.classic;
  el.version.textContent = `Version ${version()}`;
}

async function load(name, bytes) {
  source = { name, bytes, video: !isImage(bytes) };
  reveal = true;
  el.fileName.textContent = name;
  el.fileRow.hidden = false;
  el.drop.hidden = true;
  await decode();
}

async function decode() {
  if (!source) return;
  const id = ++job;
  clip?.free();
  clip = null;
  const cols = Math.max(1, Math.round(num(el.cols) ?? 53));
  const rows = num(el.rows) ? Math.max(1, Math.round(num(el.rows))) : undefined;
  const start = num(el.start);
  const end = num(el.end);
  try {
    status(`Reading ${source.name}…`);
    await nextFrame();
    let decoded;
    if (source.video) {
      decoded = await decodeVideo(id, cols, rows, num(el.fps) ?? VIDEO_FPS, start, end);
    } else {
      decoded = Clip.decode(source.bytes, source.name, cols, rows, num(el.fps) ?? GIF_MAX_FPS, start, end);
    }
    if (id !== job) { decoded?.free(); return; }
    clip = decoded;
    await render();
  } catch (e) {
    if (id !== job) return;
    progress(null);
    fail(e);
  }
}

class Cancelled extends Error {}

async function decodeVideo(id, cols, rows, fps, start = 0, end) {
  const url = URL.createObjectURL(new Blob([source.bytes]));
  const video = document.createElement('video');
  video.muted = true;
  video.playsInline = true;
  video.preload = 'auto';
  try {
    await new Promise((resolve, reject) => {
      video.onloadeddata = resolve;
      video.onerror = () => reject(new Error(`your browser cannot play ${source.name}; try converting it to MP4 or WebM, or to a GIF`));
      video.src = url;
    });
    const duration = video.duration;
    if (!Number.isFinite(duration) || duration <= 0) throw new Error('the video has no known length; try converting it to MP4 or WebM');
    const from = Math.min(Math.max(0, start), duration);
    const to = Math.min(end ?? duration, duration);
    if (to <= from) throw new Error('the start time is at or after the end of the clip');
    const count = Math.max(1, Math.floor((to - from) * fps + 1e-6));
    const vw = video.videoWidth, vh = video.videoHeight;
    if (!vw || !vh) throw new Error(`${source.name} has no video track`);
    // Draw at 8 pixels per cell (or the video's own size, if smaller); the
    // engine averages each cell's area from there.
    const width = Math.min(vw, cols * 8);
    const height = Math.max(1, Math.round((width * vh) / vw));
    const canvas = document.createElement('canvas');
    canvas.width = width;
    canvas.height = height;
    const ctx = canvas.getContext('2d', { willReadFrequently: true });
    ctx.imageSmoothingEnabled = true;
    ctx.imageSmoothingQuality = 'high';
    const out = new Clip(cols, rows);
    try {
      progress(0);
      for (let i = 0; i < count; i++) {
        if (id !== job) throw new Cancelled();
        const t = from + (i + 0.5) / fps;
        await new Promise((resolve, reject) => {
          video.onseeked = resolve;
          video.onerror = () => reject(new Error(`could not read ${source.name} at ${t.toFixed(2)} s`));
          video.currentTime = t;
        });
        ctx.clearRect(0, 0, width, height);
        ctx.drawImage(video, 0, 0, width, height);
        out.pushFrame(ctx.getImageData(0, 0, width, height).data, width, height, 1000 / fps);
        if (i % 4 === 0 || i === count - 1) {
          progress((i + 1) / count);
          status(`Reading ${source.name}: frame ${i + 1} of ${count}`);
        }
      }
    } catch (e) {
      out.free();
      throw e;
    }
    progress(null);
    return out;
  } finally {
    video.removeAttribute('src');
    video.load();
    URL.revokeObjectURL(url);
  }
}

function settings() {
  const custom = el.theme.value === CUSTOM;
  return {
    theme: custom ? 'github' : el.theme.value,
    colors: custom ? el.colors.value : undefined,
    mapping: el.mapping.value,
    invert: el.invert.checked,
    dither: el.dither.checked,
    format: el.format.value,
    scale: el.hidpi.checked ? 2 : 1,
  };
}

async function render() {
  if (!clip) return;
  const id = ++job;
  const s = settings();
  if (el.theme.value === CUSTOM && !s.colors.trim()) {
    status('Enter five colours, darkest level first, separated by commas.');
    return;
  }
  status('Rendering…');
  await nextFrame();
  if (id !== job) return;
  let out;
  try {
    out = clip.render(s.theme, s.colors, s.mapping, s.invert, s.dither, s.format, SVG_BUDGET_KIB, s.scale);
  } catch (e) {
    fail(e);
    return;
  }
  output?.free();
  output = out;
  show();
}

function show() {
  for (const url of urls) URL.revokeObjectURL(url);
  urls = [];
  el.previews.replaceChildren();
  const out = output;
  const stem = el.stem.value.trim() || 'contribution';
  const type = { svg: 'image/svg+xml', webp: 'image/webp', gif: 'image/gif' }[out.format];
  for (let i = 0; i < out.count; i++) {
    const data = out.data(i);
    const url = URL.createObjectURL(new Blob([data], { type }));
    urls.push(url);
    const name = out.fileName(i, stem);
    const card = document.createElement('figure');
    card.className = 'card';
    card.style.margin = '0';
    const stage = document.createElement('div');
    stage.className = 'stage';
    stage.style.background = out.background(i);
    const img = document.createElement('img');
    img.src = url;
    img.alt = `Preview of ${name}`;
    stage.append(img);
    const foot = document.createElement('figcaption');
    foot.className = 'card-foot';
    const label = document.createElement('div');
    const mode = out.mode(i);
    label.innerHTML = '<div class="name"></div><div class="size"></div>';
    label.querySelector('.name').textContent = name;
    const gz = out.format === 'svg' ? `, ${kib(out.gzippedSize(i))} as GitHub serves it` : '';
    label.querySelector('.size').textContent = `${mode ? `${nice(mode)} theme · ` : ''}${kib(data.length)}${gz}`;
    const link = document.createElement('a');
    link.className = 'btn';
    link.href = url;
    link.download = name;
    link.textContent = 'Download';
    foot.append(label, link);
    card.append(stage, foot);
    el.previews.append(card);
  }

  const seconds = (clip.durationMs / 1000).toFixed(2);
  let text = `${clip.cols}×${clip.rows} cells, ${out.frames} frame${out.frames === 1 ? '' : 's'}, ${seconds} s. `;
  if (out.automatic && out.format !== 'svg') {
    text += `The SVG would be ${kib(out.svgGzipped)} gzipped, over the ${SVG_BUDGET_KIB} KiB budget, so it is ${out.format.toUpperCase()}.`;
  } else if (out.automatic) {
    text += 'SVG: sharp at any size and small for README use.';
  } else {
    text += `${out.format.toUpperCase()}.`;
  }
  el.summary.textContent = text;
  el.summary.hidden = false;
  status(`Done: ${source.name}`);
  el.readme.hidden = false;
  updateMarkdown();
  if (reveal && matchMedia('(max-width: 860px)').matches) el.status.scrollIntoView({ behavior: 'smooth' });
  reveal = false;
}

function updateMarkdown() {
  if (!output) return;
  const stem = el.stem.value.trim() || 'contribution';
  el.markdown.textContent = output.markdown(el.dir.value, stem);
}

function fail(e) {
  // Engine errors are worded for the command line; name the page's fields.
  const message = (e instanceof Error ? e.message : String(e)).replace('--colors needs', 'Custom colours need');
  status(`Could not convert: ${message}`, true);
  progress(null);
}

function debounce(fn, ms) {
  let t;
  return () => { clearTimeout(t); t = setTimeout(fn, ms); };
}

async function openFile(file) {
  if (!file) return;
  try {
    await load(file.name, new Uint8Array(await file.arrayBuffer()));
  } catch (e) {
    fail(e);
  }
}

function wire() {
  el.file.addEventListener('change', () => openFile(el.file.files[0]));
  el.change.addEventListener('click', () => el.file.click());
  for (const target of [el.drop, document.body]) {
    target.addEventListener('dragover', (e) => { e.preventDefault(); el.drop.classList.add('over'); });
    target.addEventListener('dragleave', () => el.drop.classList.remove('over'));
    target.addEventListener('drop', (e) => {
      e.preventDefault();
      el.drop.classList.remove('over');
      openFile(e.dataTransfer.files[0]);
    });
  }
  el.example.addEventListener('click', async () => {
    try {
      status('Loading the example…');
      const response = await fetch('example.gif');
      if (!response.ok) throw new Error(`example.gif: ${response.status}`);
      await load('spiral.gif', new Uint8Array(await response.arrayBuffer()));
    } catch (e) {
      fail(e);
    }
  });
  el.cancel.addEventListener('click', () => {
    job++;
    progress(null);
    status('Cancelled.');
  });

  const redecode = debounce(decode, 400);
  const rerender = debounce(render, 150);
  el.settings.addEventListener('input', (e) => {
    if (e.target === el.file) return;
    if (e.target === el.theme) el.colorsField.hidden = el.theme.value !== CUSTOM;
    if (e.target === el.mapping) el.mappingHint.textContent = MAPPING_HINTS[el.mapping.value] ?? '';
    if (e.target.hasAttribute('data-decode')) redecode();
    else rerender();
  });
  el.dir.addEventListener('input', updateMarkdown);
  el.stem.addEventListener('input', () => { if (output) show(); });
  el.copy.addEventListener('click', async () => {
    try {
      await navigator.clipboard.writeText(el.markdown.textContent);
      el.copy.textContent = 'Copied';
    } catch {
      getSelection().selectAllChildren(el.markdown);
      el.copy.textContent = 'Press Ctrl+C';
    }
    setTimeout(() => { el.copy.textContent = 'Copy'; }, 1500);
  });
}

try {
  await init();
  populate();
  wire();
} catch (e) {
  status(`This page could not start: ${e.message}. It needs a browser with WebAssembly.`, true);
}
